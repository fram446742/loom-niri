#!/usr/bin/env python3
"""Generate bash, fish and zsh completions for the Loom CLIs.

The companion CLIs parse their arguments by hand, so the completion trees are
declared instead of being derived from clap. Each binary is described by one
JSON spec under packaging/completions/specs/<bin>.json: a nested command tree
where every command carries its own options, optional value names and choices.
The legacy CLIS table below still describes the binaries that have not been
moved to a spec yet. Run this script after adding a command or option; the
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

# bin: (commands, options (name, takes_value), nested {group: [subcommands]})
# Legacy declaration for binaries without a spec yet. Entries of `nested` that
# start with a dash are options of the group, the rest are subcommands.
CLIS: dict[str, tuple[list[str], list[tuple[str, bool]], dict[str, list[str]]]] = {
    "loom-tui": (
        [],
        [("help", False), ("version", False)],
        {},
    ),
    "loom-companion-daemon": (
        [],
        [
            ("socket", True),
            ("once", False),
            ("config", True),
            ("no-track", False),
            ("help", False),
            ("version", False),
        ],
        {},
    ),
    "loom-companion": (
        ["list", "describe", "status", "call", "explain", "history", "config", "subscribe"],
        [("socket", True), ("id", True), ("dry-run", False), ("help", False), ("version", False)],
        {
            "config": ["show", "validate", "reload"],
            "history": ["list", "clear"],
            "explain": ["rules", "windows"],
        },
    ),
    "loom-portal": (
        [],
        [("help", False), ("version", False)],
        {},
    ),
    "loom-portal-picker": (
        [],
        [("screencast", False), ("screencast-window", False), ("help", False), ("version", False)],
        {},
    ),
    "loom-monitor": (
        [
            "list",
            "show",
            "save",
            "apply",
            "confirm",
            "cancel",
            "restore",
            "delete",
            "migrate",
            "position",
            "arrange",
            "mirror",
            "rules",
            "watch",
        ],
        [
            ("socket", True),
            ("state", True),
            ("rules-file", True),
            ("plan", True),
            ("json", False),
            ("dry-run", False),
            ("once", False),
            ("confirm-timeout", True),
            ("pending", True),
            ("profile", True),
            ("priority", True),
            ("match-name", True),
            ("make", True),
            ("model", True),
            ("serial", True),
            ("output", True),
            ("mirror-of", True),
            ("debounce-ms", True),
            ("poll-ms", True),
            ("cooldown-ms", True),
            ("help", False),
            ("version", False),
        ],
        {"rules": ["list", "add", "remove", "explain", "apply"], "mirror": ["set", "clear"]},
    ),
    "loom-session": (
        [
            "list",
            "show",
            "capture",
            "save",
            "restore",
            "explain",
            "deactivate",
            "rename",
            "delete",
            "history",
            "snapshot",
            "export",
            "import",
            "template",
        ],
        [
            ("socket", True),
            ("dry-run", False),
            ("explain", False),
            ("wait-ms", True),
            ("poll-ms", True),
            ("retry", True),
            ("force", False),
            ("snapshot-before", False),
            ("launch", True),
            ("hook-pre", True),
            ("hook-activate", True),
            ("hook-post", True),
            ("hook-deactivate", True),
            ("template", True),
            ("set", True),
            ("monitor-profile", True),
            ("monitor-via", True),
            ("monitor-command", True),
            ("audio-profile", True),
            ("audio-config", True),
            ("audio-command", True),
            ("wallpaper-scene", True),
            ("wallpaper-command", True),
            ("companion-rule", True),
            ("companion-call", True),
            ("companion-mark", True),
            ("companion-command", True),
            ("profile-activate", True),
            ("profile-deactivate", True),
            ("file", True),
            ("merge", False),
            ("replace", False),
            ("keep", True),
            ("max-age-days", True),
            ("auto", False),
            ("name", True),
            ("interval-ms", True),
            ("count", True),
            ("help", False),
            ("version", False),
        ],
        {
            "history": ["list", "show", "restore", "prune"],
            "template": ["list", "show", "apply"],
        },
    ),
    "loom-shot": (
        ["ui", "screen", "window", "record", "annotate", "history", "pin", "ocr"],
        [
            ("socket", True),
            ("path", True),
            ("id", True),
            ("no-pointer", False),
            ("pointer", False),
            ("copy", False),
            ("annotate", True),
            ("hdr", True),
            ("format", True),
            ("quality", True),
            ("metadata", False),
            ("dry-run", False),
            ("json", False),
            ("stop", False),
            ("duration", True),
            ("fps", True),
            ("codec", True),
            ("region", True),
            ("window", True),
            ("output", True),
            ("audio", True),
            ("stitch", True),
            ("stitch-path", True),
            ("no-history", False),
            ("ocr", False),
            ("ocr-sidecar", False),
            ("preview", False),
            ("op", True),
            ("annotations", True),
            ("clear-log", False),
            ("history", False),
            ("list-ops", False),
            ("help", False),
            ("version", False),
        ],
        {},
    ),
    "loom-wallpaper": (
        ["scene", "enable", "disable", "fallback", "apply", "stop", "watch", "status"],
        [("socket", True), ("backend", True), ("dry-run", False), ("session", True), ("help", False), ("version", False)],
        {"scene": ["set", "unset", "use", "disable", "session", "fit", "backdrop", "color", "icc", "playlist", "rule", "transition", "random", "list", "show", "export", "import", "delete"]},
    ),
    "loom-audio": (
        [
            "sinks",
            "sources",
            "streams",
            "links",
            "volume",
            "mute",
            "rules",
            "default",
            "default-source",
            "profile",
            "apply",
            "restore",
            "watch",
            "diagnose",
            "status",
        ],
        [
            ("config", True),
            ("backend", True),
            ("pactl", True),
            ("wpctl", True),
            ("pw-dump", True),
            ("pw-cli", True),
            ("focus-command", True),
            ("json", False),
            ("dry-run", False),
            ("priority", True),
            ("volume", True),
            ("mute", True),
            ("interval-ms", True),
            ("help", False),
            ("version", False),
        ],
        {
            "rules": ["add", "remove"],
            "profile": ["list", "show", "apply", "restore"],
        },
    ),
    "loom-settings": (
        [],
        [("help", False), ("version", False)],
        {},
    ),
    "loom-settingsctl": (
        [
            "get",
            "set",
            "unset",
            "add-bind",
            "remove-bind",
            "add-window-rule",
            "remove-window-rule",
            "add-layer-rule",
            "remove-layer-rule",
            "add-startup",
            "remove-startup",
            "add-preset-width",
            "remove-preset-width",
            "list",
            "validate",
            "export",
            "import",
            "diff",
            "integrations",
            "overview",
            "compositor",
            "portal",
            "noctalia",
            "displays",
            "sessions",
            "wallpaper",
            "audio",
            "sidepanels",
            "companion",
        ],
        [("config", True), ("dry-run", False), ("raw", False), ("apply", False), ("help", False), ("version", False)],
        {
            "compositor": ["status", "reload"],
            "displays": [
                "list",
                "show",
                "preview",
                "apply",
                "restore",
                "positions",
                "arrange",
                "confirm",
                "cancel",
            ],
            "sessions": ["list", "show", "explain", "history", "capture", "activate"],
            "wallpaper": ["status", "scenes", "use", "apply"],
            "audio": [
                "status",
                "sinks",
                "rules",
                "devices",
                "volume",
                "mute",
                "default",
                "apply",
                "restore",
            ],
            "sidepanels": ["status", "layouts", "check", "path", "validate", "open"],
            "companion": [
                "describe",
                "status",
                "list",
                "history",
                "explain",
                "rules",
                "idle",
                "rotate",
                "marks",
                "run",
            ],
            "portal": ["status"],
            "noctalia": ["status"],
        },
    ),
    "loom-sidepanels": (
        ["tray-list", "tray-click"],
        [
            ("config", True),
            ("profile", True),
            ("layout", True),
            ("check", False),
            ("validate", False),
            ("init", False),
            ("help", False),
            ("version", False),
        ],
        {},
    ),
    "loom-sidepanels-stack": (
        [
            "toggle-window",
            "send",
            "toggle-visibility",
            "flip",
            "reorder",
            "close",
            "focus",
            "move-from",
            "init",
            "listen",
        ],
        [("help", False), ("version", False)],
        {},
    ),
}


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
    return {
        "name": name,
        "value": None if value is None else str(value),
        "choices": choices,
        "about": str(raw.get("about", "")),
    }


def _normalize_command(raw, where: str) -> dict:
    if not isinstance(raw, dict):
        raise SystemExit(f"{where}: command must be an object, got {type(raw).__name__}")
    name = str(raw.get("name", "")).strip()
    if not name:
        raise SystemExit(f"{where}: command needs a name")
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


def _legacy_spec(binary: str, commands, options, nested) -> dict:
    tree = [
        {"name": name, "about": "", "options": [], "commands": []}
        for name in commands
    ]
    by_name = {command["name"]: command for command in tree}
    for group, entries in nested.items():
        command = by_name.get(group)
        if command is None:
            command = {"name": group, "about": "", "options": [], "commands": []}
            tree.append(command)
            by_name[group] = command
        for entry in entries:
            if entry.startswith("-"):
                command["options"].append(
                    {"name": entry.lstrip("-"), "about": "", "value": None, "choices": None}
                )
            else:
                command["commands"].append(
                    {"name": entry, "about": "", "options": [], "commands": []}
                )
    return _normalize_spec(
        {
            "bin": binary,
            "about": "",
            "options": [
                {
                    "name": name,
                    "value": name.upper().replace("-", "_") if takes_value else None,
                    "choices": None,
                    "about": "",
                }
                for name, takes_value in options
            ],
            "commands": tree,
        },
        binary,
    ) | {"legacy": True}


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
    for binary, legacy in CLIS.items():
        if binary in specs:
            raise SystemExit(
                f"{binary} is declared both in {SPECS / (binary + '.json')} and in "
                "the legacy CLIS table; remove the CLIS entry"
            )
        specs[binary] = _legacy_spec(binary, *legacy)
    return specs


def _root(spec: dict) -> dict:
    return {
        "name": "",
        "about": spec["about"],
        "options": spec["options"],
        "commands": spec["commands"],
    }


def _walk(node: dict, path: tuple[str, ...] = ()):
    here = path if not node["name"] else path + (node["name"],)
    yield here, node
    for child in node["commands"]:
        yield from _walk(child, here)


def _value_options(root: dict) -> list[str]:
    names = []
    for _, node in _walk(root):
        for option in node["options"]:
            if option["value"] and option["name"] not in names:
                names.append(option["name"])
    return names


def _transitions(root: dict) -> list[tuple[str, str]]:
    pairs = []
    for path, node in _walk(root):
        parent = " ".join(path)
        for child in node["commands"]:
            pairs.append((f"{parent}|{child['name']}", " ".join(path + (child["name"],))))
    return pairs


def _node_options(spec: dict, node: dict) -> list[dict]:
    """Options offered at a command.

    A legacy binary (one still declared in CLIS) keeps the old behaviour where
    every option was offered at every command level, so its root options are
    merged into each node. Spec-backed binaries are strictly contextual.
    """
    if not spec.get("legacy"):
        return node["options"]
    return _dedupe(
        list(spec["options"]) + list(node["options"]),
        lambda option: option["name"],
    )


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
        "    local cur prev path word skip i",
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
        if option["choices"]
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
            if option["value"] and not option["choices"]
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

    lines += ["    if [[ $cur == -* ]]; then", '        case "$path" in']
    for path, node in nodes:
        options = _node_options(spec, node)
        if not options:
            continue
        flags = ["--" + option["name"] for option in options]
        lines += [
            f"            {shlex.quote(' '.join(path))})",
            f"                COMPREPLY=($(compgen -W {_bash_words(flags)} -- \"$cur\"))",
            "                ;;",
        ]
    lines += ["        esac", "        return 0", "    fi", "", '    case "$path" in']
    for path, node in nodes:
        lines.append(f"        {shlex.quote(' '.join(path))})")
        if node["commands"]:
            names = [child["name"] for child in node["commands"]]
            lines.append(f"            COMPREPLY=($(compgen -W {_bash_words(names)} -- \"$cur\"))")
        else:
            lines.append('            COMPREPLY=($(compgen -f -- "$cur"))')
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

    for path, node in _walk(root):
        condition = " and ".join(
            f"__fish_seen_subcommand_from {name}" for name in path
        )
        root_names = {option["name"] for option in spec["options"]}
        for option in node["options"]:
            if spec.get("legacy") and path and option["name"] in root_names:
                # Root options are emitted once, unconditionally, below.
                continue
            parts = [f"complete -c {binary}"]
            if condition:
                parts.append(f"-n {_fish_quote(condition)}")
            parts.append(f"-l {option['name']}")
            if option["choices"]:
                parts.append("-x")
                parts.append(f"-a {_fish_quote(' '.join(option['choices']))}")
            elif option["value"]:
                parts.append("-r")
            if option["about"]:
                parts.append(f"-d {_fish_quote(option['about'])}")
            emit(" ".join(parts))
        for child in node["commands"]:
            if path:
                siblings = " ".join(c["name"] for c in node["commands"])
                child_condition = f"{condition} and not __fish_seen_subcommand_from {siblings}"
            else:
                child_condition = "__fish_use_subcommand"
            parts = [
                f"complete -c {binary}",
                f"-n {_fish_quote(child_condition)}",
                f"-a {_fish_quote(child['name'])}",
            ]
            if child["about"]:
                parts.append(f"-d {_fish_quote(child['about'])}")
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
        "    local path word skip i",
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
    for path, node in nodes:
        lines.append(f"        {shlex.quote(' '.join(path))})")
        options = _node_options(spec, node)
        for option in options:
            if option["choices"]:
                choices = " ".join(shlex.quote(choice) for choice in option["choices"])
                lines += [
                    f"            if [[ ${{words[CURRENT-1]}} == --{option['name']} ]]; then",
                    f"                values=({choices})",
                    "                _describe 'value' values",
                    "                return",
                    "            fi",
                ]
        for option in options:
            if option["value"] and not option["choices"]:
                lines += [
                    f"            if [[ ${{words[CURRENT-1]}} == --{option['name']} ]]; then",
                    "                _files",
                    "                return",
                    "            fi",
                ]
        if not options and not node["commands"]:
            lines += ["            _files", "            ;;"]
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
        else:
            lines.append("                _files")
        lines.append("            else")
        if node["commands"]:
            lines.append("                commands=(")
            for child in node["commands"]:
                entry = child["name"]
                if child["about"]:
                    entry += ":" + _zsh_description(child["about"])
                lines.append(f"                    {shlex.quote(entry)}")
            lines += ["                )", "                _describe 'command' commands"]
        else:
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


def _committed_completion_files() -> list[pathlib.Path]:
    files = []
    for shell in ("bash", "fish", "zsh"):
        directory = OUT / shell
        if not directory.is_dir():
            continue
        files.extend(path for path in sorted(directory.iterdir()) if path.is_file())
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
