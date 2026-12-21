#!/usr/bin/env python3
"""Generate bash, fish and zsh completions for the Loom CLIs.

The companion CLIs parse their arguments by hand, so the completion trees are
declared instead of being derived from clap. Each binary is described by one
JSON spec under packaging/completions/specs/<bin>.json, named after the
binary (the file stem must equal "bin"):

    {
      "bin": "loomctl",
      "about": "One entry point for the Loom tools",
      "options": [Option],              # global options of the root
      "commands": [Command]
    }

    Option  = {"name": str, "value": str|null, "choices": [str]|null,
               "optional": bool, "about": str}
    Command = {"name": str, "about": str, "options": [Option],
               "commands": [Command], "files": bool}

"name" is the long option without its leading dashes. "value" names the
argument (--path PATH); a non-empty "choices" list lists the accepted words and
implies a value when none is given. "optional" (default false) marks a value
that may be omitted (--opt[=VALUE]): the option never consumes the next word,
but --opt=<TAB> still completes the value. "files" (default false) marks a
command whose positional argument is a path, so the shell offers file names.
Options and commands are deduped by name, and nothing is inherited: repeat an
option on every command that accepts it.

To add a command or option, edit only that binary's JSON spec, then run
--bin <bin> to regenerate its three files (or no flag for every binary).
--check renders everything in memory and exits non-zero on a stale file; with
no --bin it also reports orphaned completion files, so it is the CI gate. The
generated files are committed under packaging/completions and installed by the
split packages.

Usage: python3 packaging/scripts/generate-completions.py [--bin NAME] [--check]
"""

from __future__ import annotations

import json
import pathlib
import shlex
import sys

ROOT = pathlib.Path(__file__).resolve().parents[2]
OUT = ROOT / "packaging" / "completions"
SPECS = OUT / "specs"

def _dedupe(items: list, key) -> list:
    seen = set()
    kept = []
    for item in items:
        marker = key(item)
        if marker in seen:
            continue
        seen.add(marker)
        kept.append(item)
    return kept


def _normalize_option(raw, where: str) -> dict:
    if not isinstance(raw, dict):
        raise SystemExit(f"{where}: option must be an object, got {type(raw).__name__}")
    name = str(raw.get("name", "")).lstrip("-")
    if not name:
        raise SystemExit(f"{where}: option needs a name")
    choices = raw.get("choices")
    value = raw.get("value")
    if choices:
        if not isinstance(choices, list):
            raise SystemExit(f"{where}: --{name} choices must be a list")
        choices = _dedupe([str(choice) for choice in choices], lambda choice: choice)
        if value is None:
            value = name.upper().replace("-", "_")
    else:
        choices = None
    optional = raw.get("optional", False)
    if not isinstance(optional, bool):
        raise SystemExit(f"{where}: --{name} optional must be a boolean")
    if optional and value is None:
        raise SystemExit(f"{where}: --{name} optional needs a value")
    return {
        "name": name,
        "value": None if value is None else str(value),
        "choices": choices,
        "optional": optional,
        "about": str(raw.get("about", "")),
    }


def _normalize_command(raw, where: str) -> dict:
    if not isinstance(raw, dict):
        raise SystemExit(f"{where}: command must be an object, got {type(raw).__name__}")
    name = str(raw.get("name", "")).strip()
    if not name:
        raise SystemExit(f"{where}: command needs a name")
    files = raw.get("files", False)
    if not isinstance(files, bool):
        raise SystemExit(f"{where}: command `{name}` files must be a boolean")
    commands = [
        _normalize_command(child, f"{where} {name}")
        for child in raw.get("commands", [])
    ]
    options = [
        _normalize_option(option, f"{where} {name}")
        for option in raw.get("options", [])
    ]
    return {
        "name": name,
        "about": str(raw.get("about", "")),
        "files": files,
        "options": _dedupe(options, lambda option: option["name"]),
        "commands": _dedupe(commands, lambda command: command["name"]),
    }


def _normalize_spec(raw, where: str) -> dict:
    if not isinstance(raw, dict):
        raise SystemExit(f"{where}: spec must be a JSON object")
    binary = raw.get("bin")
    if not isinstance(binary, str) or not binary:
        raise SystemExit(f"{where}: spec needs a non-empty string 'bin'")
    commands = [_normalize_command(command, where) for command in raw.get("commands", [])]
    options = [_normalize_option(option, where) for option in raw.get("options", [])]
    return {
        "bin": binary,
        "about": str(raw.get("about", "")),
        "options": _dedupe(options, lambda option: option["name"]),
        "commands": _dedupe(commands, lambda command: command["name"]),
    }


def load_specs() -> dict[str, dict]:
    specs: dict[str, dict] = {}
    if SPECS.is_dir():
        for path in sorted(SPECS.glob("*.json")):
            try:
                raw = json.loads(path.read_text())
            except json.JSONDecodeError as error:
                raise SystemExit(f"{path}: invalid JSON: {error}")
            spec = _normalize_spec(raw, str(path))
            if spec["bin"] != path.stem:
                raise SystemExit(
                    f"{path}: bin is {spec['bin']!r}, expected {path.stem!r}"
                )
            if spec["bin"] in specs:
                raise SystemExit(f"duplicate spec for {spec['bin']}")
            specs[spec["bin"]] = spec
    return specs


def _root(spec: dict) -> dict:
    return {
        "name": "",
        "about": spec["about"],
        "files": False,
        "options": spec["options"],
        "commands": spec["commands"],
    }


def _walk(node: dict, path: tuple[str, ...] = ()):
    here = path if not node["name"] else path + (node["name"],)
    yield here, node
    for child in node["commands"]:
        yield from _walk(child, here)


def _ancestor_declares_files(path: tuple[str, ...], nodes: dict[tuple[str, ...], dict]) -> bool:
    """Whether a parent command already claimed a positional as a path.

    `files` describes a command's own positional arguments; once a subcommand
    is selected the parent's positional slot is gone, so the legacy leaf file
    fallback does not apply below it.
    """
    return any(nodes.get(path[:length], {}).get("files") for length in range(len(path)))


def _value_options(root: dict) -> list[str]:
    """Options that always consume the next word.

    An optional value may be omitted, so the next word is never skipped: it can
    still be a command or another option.
    """
    names = []
    for _, node in _walk(root):
        for option in node["options"]:
            if option["value"] and not option["optional"] and option["name"] not in names:
                names.append(option["name"])
    return names


def _transitions(root: dict) -> list[tuple[str, str]]:
    pairs = []
    for path, node in _walk(root):
        parent = " ".join(path)
        for child in node["commands"]:
            pairs.append((f"{parent}|{child['name']}", " ".join(path + (child["name"],))))
    return pairs


def _bash_words(words: list[str]) -> str:
    text = " ".join(words)
    return "'" + text.replace("'", "'\\''") + "'"


def bash(binary: str, spec: dict) -> str:
    function = "_" + binary.replace("-", "_")
    root = _root(spec)
    nodes = list(_walk(root))
    lines = [
        f"# bash completion for {binary} (generated by packaging/scripts/generate-completions.py)",
        f"{function}() {{",
        "    local cur prev path word skip i name prefix index",
        "    COMPREPLY=()",
        '    cur="${COMP_WORDS[COMP_CWORD]}"',
        '    prev="${COMP_WORDS[COMP_CWORD-1]}"',
        '    path=""',
        "    skip=0",
        "",
        "    # A word consumed as an option value is never a command.",
        "    for ((i = 1; i < COMP_CWORD; i++)); do",
        '        word="${COMP_WORDS[i]}"',
        "        if [[ $skip == 1 ]]; then",
        "            skip=0",
        "            continue",
        "        fi",
    ]
    values = _value_options(root)
    if values:
        lines += [
            '        case "$word" in',
            f"            {'|'.join('--' + name for name in values)}) skip=1; continue ;;",
            "        esac",
        ]
    lines.append('        case "$path|$word" in')
    for pattern, target in _transitions(root):
        lines.append(f"            {shlex.quote(pattern)}) path={shlex.quote(target)} ;;")
    lines += ["        esac", "    done", ""]

    choices = [
        (f"{' '.join(path)}|--{option['name']}", option["choices"])
        for path, node in nodes
        for option in node["options"]
        if option["choices"] and not option["optional"]
    ]
    if choices:
        lines.append('    case "$path|$prev" in')
        for pattern, options in choices:
            lines += [
                f"        {shlex.quote(pattern)})",
                f"            COMPREPLY=($(compgen -W {_bash_words(options)} -- \"$cur\"))",
                "            return 0",
                "            ;;",
            ]
        lines.append("    esac")

    plain_values = _dedupe(
        [
            option["name"]
            for _, node in nodes
            for option in node["options"]
            if option["value"] and not option["choices"] and not option["optional"]
        ],
        lambda name: name,
    )
    if plain_values:
        lines += [
            '    case "$prev" in',
            f"        {'|'.join('--' + name for name in plain_values)})",
            '            COMPREPLY=($(compgen -f -- "$cur"))',
            "            return 0",
            "            ;;",
            "    esac",
        ]

    # Inline values (--opt=value) replace the whole word, so each candidate
    # gets the option name back as its prefix.
    inline_choices = [
        (f"{' '.join(path)}|--{option['name']}", option["choices"])
        for path, node in nodes
        for option in node["options"]
        if option["choices"]
    ]
    inline_values = _dedupe(
        [
            option["name"]
            for _, node in nodes
            for option in node["options"]
            if option["value"] and not option["choices"] and not option["optional"]
        ],
        lambda name: name,
    )
    if inline_choices or inline_values:
        lines += [
            '    if [[ $cur == --*=* ]]; then',
            '        name="${cur%%=*}"',
            '        prefix="${cur#*=}"',
        ]
        if inline_choices:
            lines.append('        case "$path|$name" in')
            for pattern, options in inline_choices:
                lines += [
                    f"            {shlex.quote(pattern)})",
                    f"                COMPREPLY=($(compgen -W {_bash_words(options)} -- \"$prefix\"))",
                    '                for index in "${!COMPREPLY[@]}"; do',
                    '                    COMPREPLY[index]="$name=${COMPREPLY[index]}"',
                    "                done",
                    "                return 0",
                    "                ;;",
                ]
            lines.append("        esac")
        if inline_values:
            lines += [
                '        case "$name" in',
                f"            {'|'.join('--' + name for name in inline_values)})",
                '                COMPREPLY=($(compgen -f -- "$prefix"))',
                '                for index in "${!COMPREPLY[@]}"; do',
                '                    COMPREPLY[index]="$name=${COMPREPLY[index]}"',
                "                done",
                "                return 0",
                "                ;;",
                "        esac",
            ]
        lines += ["        return 0", "    fi", ""]

    lines += ["    if [[ $cur == -* ]]; then", '        case "$path" in']
    for path, node in nodes:
        options = node["options"]
        if not options:
            continue
        flags = ["--" + option["name"] for option in options]
        lines += [
            f"            {shlex.quote(' '.join(path))})",
            f"                COMPREPLY=($(compgen -W {_bash_words(flags)} -- \"$cur\"))",
            "                ;;",
        ]
    lines += ["        esac", "        return 0", "    fi", "", '    case "$path" in']
    by_path = dict(nodes)
    for path, node in nodes:
        lines.append(f"        {shlex.quote(' '.join(path))})")
        if node["commands"]:
            names = [child["name"] for child in node["commands"]]
            lines.append(f"            COMPREPLY=($(compgen -W {_bash_words(names)} -- \"$cur\"))")
            if node["files"]:
                lines.append('            COMPREPLY+=($(compgen -f -- "$cur"))')
        elif node["files"] or not _ancestor_declares_files(path, by_path):
            lines.append('            COMPREPLY=($(compgen -f -- "$cur"))')
        else:
            lines.append("            COMPREPLY=()")
        lines.append("            ;;")
    lines += ["    esac", "}", f"complete -F {function} {binary}", ""]
    return "\n".join(lines)


def _fish_quote(text: str) -> str:
    return "'" + text.replace("\\", "\\\\").replace("'", "\\'") + "'"


def fish(binary: str, spec: dict) -> str:
    root = _root(spec)
    lines = [
        f"# fish completion for {binary} (generated by packaging/scripts/generate-completions.py)",
        f"complete -c {binary} -f",
    ]
    seen = set()

    def emit(line: str) -> None:
        if line not in seen:
            seen.add(line)
            lines.append(line)

    root_commands = " ".join(child["name"] for child in root["commands"])
    for path, node in _walk(root):
        # `and` is a keyword only at the start of a fish job: conditions must be
        # joined with `; and`, otherwise fish passes the rest as arguments.
        condition = "; and ".join(
            f"__fish_seen_subcommand_from {name}" for name in path
        )
        # A node's options apply only while it is the deepest command seen:
        # root options stop at the first root command, and a parent's options
        # stop once one of its subcommands is selected.
        child_names = " ".join(child["name"] for child in node["commands"])
        option_condition = condition
        if not path:
            option_condition = (
                f"not __fish_seen_subcommand_from {root_commands}"
                if root_commands
                else ""
            )
        elif child_names:
            option_condition = "; and ".join(
                (condition, f"not __fish_seen_subcommand_from {child_names}")
            )
        for option in node["options"]:
            parts = [f"complete -c {binary}"]
            if option_condition:
                parts.append(f"-n {_fish_quote(option_condition)}")
            parts.append(f"-l {option['name']}")
            if option["choices"]:
                # Without -x fish still completes --opt=choices (it only stops
                # offering them after a space), which is what an optional value
                # wants; -x would require the value.
                if not option["optional"]:
                    parts.append("-x")
                parts.append(f"-a {_fish_quote(' '.join(option['choices']))}")
            elif option["value"] and not option["optional"]:
                parts.append("-r")
            if option["about"]:
                parts.append(f"-d {_fish_quote(option['about'])}")
            emit(" ".join(parts))
        for child in node["commands"]:
            if path:
                siblings = " ".join(c["name"] for c in node["commands"])
                child_condition = f"{condition}; and not __fish_seen_subcommand_from {siblings}"
            else:
                # __fish_use_subcommand treats an option value as a positional
                # (e.g. `--socket /tmp/x`), so check the command names directly.
                child_condition = f"not __fish_seen_subcommand_from {root_commands}"
            parts = [
                f"complete -c {binary}",
                f"-n {_fish_quote(child_condition)}",
                f"-a {_fish_quote(child['name'])}",
            ]
            if child["about"]:
                parts.append(f"-d {_fish_quote(child['about'])}")
            emit(" ".join(parts))
        if node["files"]:
            # -F forces file completion even though the command is declared -f.
            conditions = [option_condition] if option_condition else []
            conditions.append("not string match -q -- '-*' (commandline -ct)")
            parts = [
                f"complete -c {binary}",
                f"-n {_fish_quote('; and '.join(conditions))}",
                "-F",
            ]
            emit(" ".join(parts))
    lines.append("")
    return "\n".join(lines)


def _zsh_description(text: str) -> str:
    return text.replace("\\", "\\\\").replace(":", "\\:")


def zsh(binary: str, spec: dict) -> str:
    function = "_" + binary.replace("-", "_")
    root = _root(spec)
    nodes = list(_walk(root))
    lines = [
        f"#compdef {binary}",
        f"# zsh completion for {binary} (generated by packaging/scripts/generate-completions.py)",
        f"{function}() {{",
        "    local path word skip i name",
        "    local -a commands options values",
        '    path=""',
        "    skip=0",
        "    for (( i = 2; i < CURRENT; i++ )); do",
        '        word="${words[i]}"',
        "        if (( skip )); then",
        "            skip=0",
        "            continue",
        "        fi",
    ]
    values = _value_options(root)
    if values:
        lines += [
            '        case "$word" in',
            f"            {'|'.join('--' + name for name in values)}) skip=1; continue ;;",
            "        esac",
        ]
    lines.append('        case "$path|$word" in')
    for pattern, target in _transitions(root):
        lines.append(f"            {shlex.quote(pattern)}) path={shlex.quote(target)} ;;")
    lines += ["        esac", "    done", "", '    case "$path" in']
    by_path = dict(nodes)
    for path, node in nodes:
        lines.append(f"        {shlex.quote(' '.join(path))})")
        options = node["options"]
        fallback_files = node["files"] or not _ancestor_declares_files(path, by_path)
        inline = [
            option
            for option in options
            if option["choices"] or (option["value"] and not option["optional"])
        ]
        if options:
            # compset -P keeps the --opt= prefix while matching the value part.
            # An unknown --opt= gets no matches instead of option names.
            lines += [
                "            if [[ ${words[CURRENT]} == --*=* ]]; then",
                '                name="${words[CURRENT]%%=*}"',
            ]
            if inline:
                lines.append("                case $name in")
                for option in inline:
                    lines.append(f"                    --{option['name']})")
                    lines.append("                        compset -P '*='")
                    if option["choices"]:
                        choices = " ".join(
                            shlex.quote(choice) for choice in option["choices"]
                        )
                        lines.append(f"                        values=({choices})")
                        lines.append("                        _describe 'value' values")
                    else:
                        lines.append("                        _files")
                    lines += ["                        return", "                        ;;"]
                lines.append("                esac")
            lines.append("                return")
            lines.append("            fi")
        for option in options:
            if option["choices"] and not option["optional"]:
                choices = " ".join(shlex.quote(choice) for choice in option["choices"])
                lines += [
                    f"            if [[ ${{words[CURRENT-1]}} == --{option['name']} ]]; then",
                    f"                values=({choices})",
                    "                _describe 'value' values",
                    "                return",
                    "            fi",
                ]
        for option in options:
            if option["value"] and not option["choices"] and not option["optional"]:
                lines += [
                    f"            if [[ ${{words[CURRENT-1]}} == --{option['name']} ]]; then",
                    "                _files",
                    "                return",
                    "            fi",
                ]
        if not options and not node["commands"]:
            if fallback_files:
                lines.append("            _files")
            lines += ["            ;;"]
            continue
        lines.append('            if [[ ${words[CURRENT]} == -* ]]; then')
        if options:
            lines.append("                options=(")
            for option in options:
                entry = "--" + option["name"]
                if option["about"]:
                    entry += ":" + _zsh_description(option["about"])
                lines.append(f"                    {shlex.quote(entry)}")
            lines += ["                )", "                _describe 'option' options"]
        lines.append("            else")
        if node["commands"]:
            lines.append("                commands=(")
            for child in node["commands"]:
                entry = child["name"]
                if child["about"]:
                    entry += ":" + _zsh_description(child["about"])
                lines.append(f"                    {shlex.quote(entry)}")
            lines += ["                )", "                _describe 'command' commands"]
            if node["files"]:
                lines.append("                _files")
        elif fallback_files:
            lines.append("                _files")
        lines += ["            fi", "            ;;"]
    lines += ["    esac", "}", f'{function} "$@"', ""]
    return "\n".join(lines)


def _parse_args(argv: list[str]) -> tuple[str | None, bool]:
    only = None
    check = False
    index = 0
    while index < len(argv):
        argument = argv[index]
        if argument == "--check":
            check = True
        elif argument == "--bin":
            index += 1
            if index >= len(argv):
                raise SystemExit("--bin needs a binary name")
            only = argv[index]
        elif argument in ("-h", "--help"):
            print(__doc__.strip())
            raise SystemExit(0)
        else:
            raise SystemExit(f"unknown argument: {argument}")
        index += 1
    return only, check


def _looks_like_completion(shell: str, path: pathlib.Path) -> bool:
    """Whether a file in a shell directory is a completion, not e.g. a README."""
    if shell == "fish":
        return path.suffix == ".fish"
    if shell == "zsh":
        return path.name.startswith("_")
    return path.suffix == "" and not path.name.startswith(".")


def _committed_completion_files() -> list[pathlib.Path]:
    files = []
    for shell in ("bash", "fish", "zsh"):
        directory = OUT / shell
        if not directory.is_dir():
            continue
        files.extend(
            path
            for path in sorted(directory.iterdir())
            if path.is_file() and _looks_like_completion(shell, path)
        )
    return files


def main(argv: list[str]) -> int:
    only, check = _parse_args(argv)
    specs = load_specs()
    if only is not None and only not in specs:
        known = ", ".join(sorted(specs))
        raise SystemExit(f"unknown binary: {only} (known: {known})")
    binaries = [only] if only else sorted(specs)

    rendered: dict[pathlib.Path, str] = {}
    for binary in binaries:
        spec = specs[binary]
        rendered[OUT / "bash" / binary] = bash(binary, spec)
        rendered[OUT / "fish" / f"{binary}.fish"] = fish(binary, spec)
        rendered[OUT / "zsh" / f"_{binary}"] = zsh(binary, spec)

    orphans = []
    if check and only is None:
        orphans = [
            path for path in _committed_completion_files() if path not in rendered
        ]

    stale = []
    for path, content in rendered.items():
        if check:
            if not path.exists() or path.read_text() != content:
                stale.append(path)
        else:
            path.parent.mkdir(parents=True, exist_ok=True)
            path.write_text(content)
    if check:
        if stale or orphans:
            for path in stale:
                print(f"stale: {path.relative_to(ROOT)}", file=sys.stderr)
            for path in orphans:
                print(f"orphan: {path.relative_to(ROOT)}", file=sys.stderr)
            return 1
        print(f"completions up to date ({len(rendered)} files)")
        return 0
    print(f"wrote {len(rendered)} completion files")
    return 0


if __name__ == "__main__":
    raise SystemExit(main(sys.argv[1:]))
