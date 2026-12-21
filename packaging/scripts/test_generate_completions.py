#!/usr/bin/env python3
"""Unit tests for generate-completions.py (stdlib unittest).

Run directly or from scripts/test-all.sh:

    python3 packaging/scripts/test_generate_completions.py
"""

from __future__ import annotations

import contextlib
import importlib.util
import io
import json
import pathlib
import shutil
import subprocess
import sys
import tempfile
import unittest
from unittest import mock

sys.dont_write_bytecode = True
SCRIPT = pathlib.Path(__file__).resolve().with_name("generate-completions.py")
_LOADER = importlib.util.spec_from_file_location("generate_completions", SCRIPT)
generator = importlib.util.module_from_spec(_LOADER)
_LOADER.loader.exec_module(generator)


def raw_option(name: str, **fields) -> dict:
    return {"name": name, **fields}


def normalized_spec(**overrides) -> dict:
    raw = {
        "bin": "demo",
        "about": "Demo tool",
        "options": [
            raw_option("socket", value="PATH", about="Socket path"),
            raw_option(
                "format",
                value="FORMAT",
                choices=["png", "jpeg"],
                about="Output format",
            ),
            raw_option(
                "color",
                value="WHEN",
                choices=["auto", "always"],
                optional=True,
                about="Color mode",
            ),
            raw_option("quote", about="It's a \"quoted\" help"),
        ],
        "commands": [
            {
                "name": "shot",
                "about": "Take a shot",
                "commands": [
                    {
                        "name": "record",
                        "about": "Record",
                        "options": [
                            raw_option(
                                "codec",
                                value="CODEC",
                                choices=["h264", "hevc"],
                                about="Codec",
                            )
                        ],
                    }
                ],
            }
        ],
    }
    raw.update(overrides)
    return generator._normalize_spec(raw, "test")


def make_command(name, *, options=None, commands=None, files=False, about=""):
    return {
        "name": name,
        "about": about,
        "files": files,
        "options": options or [],
        "commands": commands or [],
    }


def make_spec(*, options=None, commands=None) -> dict:
    return generator._normalize_spec(
        {
            "bin": "demo",
            "about": "Demo CLI",
            "options": options or [],
            "commands": commands or [],
        },
        "test",
    )


class NormalizeOptionTests(unittest.TestCase):
    def test_strips_dashes_and_defaults(self):
        option = generator._normalize_option(
            {"name": "--no-color", "about": "Disable color"}, "test"
        )
        self.assertEqual(option["name"], "no-color")
        self.assertIsNone(option["value"])
        self.assertIsNone(option["choices"])
        self.assertFalse(option["optional"])
        self.assertEqual(option["about"], "Disable color")

    def test_choices_imply_a_value_name(self):
        option = generator._normalize_option(
            {"name": "log-level", "choices": ["debug", "info"]}, "test"
        )
        self.assertEqual(option["value"], "LOG_LEVEL")
        self.assertEqual(option["choices"], ["debug", "info"])

    def test_explicit_value_wins_over_choices(self):
        option = generator._normalize_option(
            {"name": "mode", "value": "MODE", "choices": ["a"]}, "test"
        )
        self.assertEqual(option["value"], "MODE")

    def test_choices_are_deduped_in_order(self):
        option = generator._normalize_option(
            {"name": "mode", "choices": ["b", "a", "b"]}, "test"
        )
        self.assertEqual(option["choices"], ["b", "a"])

    def test_optional_keeps_the_value(self):
        option = generator._normalize_option(
            {"name": "stitch", "value": "LAYOUT", "optional": True}, "test"
        )
        self.assertTrue(option["optional"])
        self.assertEqual(option["value"], "LAYOUT")

    def test_rejects_bad_input(self):
        cases = [
            "not an object",
            {},
            {"name": "x", "choices": "png"},
            {"name": "x", "optional": "yes", "value": "V"},
            {"name": "x", "optional": True},
        ]
        for raw in cases:
            with self.subTest(raw=raw), self.assertRaises(SystemExit):
                generator._normalize_option(raw, "test")


class NormalizeCommandTests(unittest.TestCase):
    def test_nested_tree_and_defaults(self):
        command = generator._normalize_command(
            {
                "name": " shot ",
                "about": "Shoot",
                "files": True,
                "options": [{"name": "json"}, {"name": "json"}],
                "commands": [{"name": "record"}, {"name": "record"}],
            },
            "test",
        )
        self.assertEqual(command["name"], "shot")
        self.assertTrue(command["files"])
        self.assertEqual([option["name"] for option in command["options"]], ["json"])
        self.assertEqual([child["name"] for child in command["commands"]], ["record"])
        self.assertEqual(command["commands"][0]["commands"], [])

    def test_rejects_bad_input(self):
        cases = [
            [],
            {},
            {"name": "x", "files": "yes"},
        ]
        for raw in cases:
            with self.subTest(raw=raw), self.assertRaises(SystemExit):
                generator._normalize_command(raw, "test")


class NormalizeSpecTests(unittest.TestCase):
    def test_root_options_and_commands_are_deduped(self):
        spec = generator._normalize_spec(
            {
                "bin": "demo",
                "options": [{"name": "json"}, {"name": "json"}],
                "commands": [{"name": "run"}, {"name": "run"}],
            },
            "test",
        )
        self.assertEqual(spec["about"], "")
        self.assertEqual([option["name"] for option in spec["options"]], ["json"])
        self.assertEqual([command["name"] for command in spec["commands"]], ["run"])

    def test_rejects_bad_input(self):
        cases = [[], {}, {"bin": ""}, {"bin": 3}]
        for raw in cases:
            with self.subTest(raw=raw), self.assertRaises(SystemExit):
                generator._normalize_spec(raw, "test")


class LoadSpecsTests(unittest.TestCase):
    def setUp(self):
        self._tmp = tempfile.TemporaryDirectory()
        self.addCleanup(self._tmp.cleanup)
        self.specs = pathlib.Path(self._tmp.name)
        patcher = mock.patch.object(generator, "SPECS", self.specs)
        patcher.start()
        self.addCleanup(patcher.stop)

    def write(self, name: str, payload) -> None:
        path = self.specs / name
        if isinstance(payload, str):
            path.write_text(payload)
        else:
            path.write_text(json.dumps(payload))

    def test_loads_every_json_spec_by_stem(self):
        self.write("demo.json", {"bin": "demo"})
        self.write("other.json", {"bin": "other"})
        self.write("README.md", "not a spec")
        specs = generator.load_specs()
        self.assertEqual(sorted(specs), ["demo", "other"])
        self.assertEqual(specs["demo"]["commands"], [])

    def test_missing_directory_is_empty(self):
        with mock.patch.object(generator, "SPECS", self.specs / "nope"):
            self.assertEqual(generator.load_specs(), {})

    def test_bin_must_match_the_file_stem(self):
        self.write("demo.json", {"bin": "other"})
        with self.assertRaises(SystemExit):
            generator.load_specs()

    def test_duplicate_bin_is_rejected(self):
        self.write("a.json", {"bin": "demo"})
        self.write("b.json", {"bin": "demo"})
        with self.assertRaises(SystemExit):
            generator.load_specs()

    def test_invalid_json_is_rejected(self):
        self.write("demo.json", "{not json")
        with self.assertRaises(SystemExit):
            generator.load_specs()


class HelperTests(unittest.TestCase):
    def test_walk_paths(self):
        spec = normalized_spec()
        paths = [path for path, _ in generator._walk(generator._root(spec))]
        self.assertEqual(paths, [(), ("shot",), ("shot", "record")])

    def test_value_options_skip_only_required_values(self):
        spec = normalized_spec()
        names = generator._value_options(generator._root(spec))
        self.assertIn("socket", names)
        self.assertIn("format", names)  # choices are still a value
        self.assertIn("codec", names)
        self.assertNotIn("color", names)  # optional: never consumes the next word
        self.assertNotIn("quote", names)

    def test_looks_like_completion(self):
        self.assertTrue(generator._looks_like_completion("fish", pathlib.Path("x.fish")))
        self.assertFalse(generator._looks_like_completion("fish", pathlib.Path("x.md")))
        self.assertTrue(generator._looks_like_completion("zsh", pathlib.Path("_x")))
        self.assertFalse(generator._looks_like_completion("zsh", pathlib.Path("x")))
        self.assertTrue(generator._looks_like_completion("bash", pathlib.Path("x")))
        self.assertFalse(generator._looks_like_completion("bash", pathlib.Path("x.sh")))
        self.assertFalse(generator._looks_like_completion("bash", pathlib.Path(".hidden")))

    def test_parse_args(self):
        self.assertEqual(generator._parse_args([]), (None, False))
        self.assertEqual(generator._parse_args(["--check"]), (None, True))
        self.assertEqual(generator._parse_args(["--bin", "demo"]), ("demo", False))
        with self.assertRaises(SystemExit):
            generator._parse_args(["--bin"])
        with self.assertRaises(SystemExit):
            generator._parse_args(["--nope"])


class EmitterTests(unittest.TestCase):
    def setUp(self):
        self.spec = normalized_spec()

    def test_bash_structure(self):
        output = generator.bash("demo", self.spec)
        self.assertIn("complete -F _demo demo", output)
        # Required values are skipped while scanning for commands...
        self.assertIn("--socket", output.split("case \"$word\" in")[1].split("esac")[0])
        # ...optional values are not.
        skip_case = output.split("case \"$word\" in")[1].split("esac")[0]
        self.assertNotIn("--color", skip_case)
        # Nested transitions and inline completion.
        self.assertIn("'shot|record'", output)
        self.assertIn("if [[ $cur == --*=* ]]; then", output)
        self.assertIn('COMPREPLY=($(compgen -W \'png jpeg\' -- "$prefix"))', output)
        self.assertIn('COMPREPLY[index]="$name=${COMPREPLY[index]}"', output)
        self.assertIn('case "$path|$name" in', output)
        self.assertIn('case "$name" in', output)

    def test_fish_structure(self):
        output = generator.fish("demo", self.spec)
        lines = output.splitlines()
        self.assertEqual(lines[1], "complete -c demo -f")
        format_line = next(line for line in lines if "-l format" in line)
        self.assertIn("-x", format_line)
        self.assertIn("-a 'png jpeg'", format_line)
        color_line = next(line for line in lines if "-l color" in line)
        self.assertNotIn(" -x", color_line)
        self.assertNotIn(" -r", color_line)
        socket_line = next(line for line in lines if "-l socket" in line)
        self.assertIn(" -r", socket_line)
        codec_line = next(line for line in lines if "-l codec" in line)
        self.assertIn("__fish_seen_subcommand_from shot", codec_line)
        self.assertIn("__fish_seen_subcommand_from record", codec_line)

    def test_fish_quotes_descriptions(self):
        output = generator.fish("demo", self.spec)
        quote_line = next(line for line in output.splitlines() if "-l quote" in line)
        self.assertIn("-d 'It\\'s a \"quoted\" help'", quote_line)

    def test_zsh_structure(self):
        output = generator.zsh("demo", self.spec)
        self.assertIn("#compdef demo", output)
        self.assertIn('_demo "$@"', output)
        self.assertIn("compset -P '*='", output)
        self.assertIn("--codec)", output)
        self.assertIn("_describe 'value' values", output)
        self.assertIn("_files", output)
        self.assertIn("'--color:Color mode'", output)
        # The optional value is not completed after a space.
        color_prev = (
            'if [[ ${words[CURRENT-1]} == --color ]]; then'
        )
        self.assertNotIn(color_prev, output)

    def test_outputs_are_deterministic(self):
        for emitter in (generator.bash, generator.fish, generator.zsh):
            with self.subTest(emitter=emitter.__name__):
                self.assertEqual(emitter("demo", self.spec), emitter("demo", self.spec))

    def test_empty_spec_still_renders(self):
        spec = generator._normalize_spec({"bin": "empty"}, "test")
        for emitter in (generator.bash, generator.fish, generator.zsh):
            with self.subTest(emitter=emitter.__name__):
                self.assertIn("empty", emitter("empty", spec))


class MainTests(unittest.TestCase):
    def setUp(self):
        self._tmp = tempfile.TemporaryDirectory()
        self.addCleanup(self._tmp.cleanup)
        self.root = pathlib.Path(self._tmp.name)
        self.out = self.root / "completions"
        self.specs = self.out / "specs"
        self.specs.mkdir(parents=True)
        (self.specs / "demo.json").write_text(
            json.dumps(
                {
                    "bin": "demo",
                    "options": [{"name": "path", "value": "PATH"}],
                    "commands": [{"name": "run"}],
                }
            )
        )
        for target, value in (
            ("ROOT", self.root),
            ("OUT", self.out),
            ("SPECS", self.specs),
        ):
            patcher = mock.patch.object(generator, target, value)
            patcher.start()
            self.addCleanup(patcher.stop)

    def run_main(self, argv):
        stdout, stderr = io.StringIO(), io.StringIO()
        with contextlib.redirect_stdout(stdout), contextlib.redirect_stderr(stderr):
            code = generator.main(argv)
        return code, stdout.getvalue(), stderr.getvalue()

    def test_check_fails_before_generation_and_passes_after(self):
        code, _, stderr = self.run_main(["--check"])
        self.assertEqual(code, 1)
        self.assertIn("stale:", stderr)
        self.assertEqual(self.run_main([])[0], 0)
        code, stdout, _ = self.run_main(["--check"])
        self.assertEqual(code, 0)
        self.assertIn("completions up to date (3 files)", stdout)

    def test_bin_regenerates_only_that_binary(self):
        (self.specs / "other.json").write_text(json.dumps({"bin": "other"}))
        code, stdout, _ = self.run_main(["--bin", "demo"])
        self.assertEqual(code, 0)
        self.assertIn("wrote 3 completion files", stdout)
        self.assertTrue((self.out / "bash" / "demo").exists())
        self.assertFalse((self.out / "bash" / "other").exists())

    def test_unknown_bin_is_rejected(self):
        with self.assertRaises(SystemExit):
            self.run_main(["--bin", "nope"])

    def test_check_reports_orphans(self):
        orphan = self.out / "bash" / "orphan"
        orphan.parent.mkdir(parents=True)
        orphan.write_text("# orphan\n")
        self.run_main([])
        code, _, stderr = self.run_main(["--check"])
        self.assertEqual(code, 1)
        self.assertIn("orphan:", stderr)
        self.assertIn("bash/orphan", stderr)

    def test_non_completion_files_are_not_orphans(self):
        self.run_main([])
        readme = self.out / "bash" / "README.md"
        readme.write_text("docs\n")
        zsh_readme = self.out / "zsh" / "README"
        zsh_readme.write_text("docs\n")
        code, _, stderr = self.run_main(["--check"])
        self.assertEqual(code, 0, stderr)

class QuotingTest(unittest.TestCase):
    """Review Focus 5: quotes and spaces in descriptions stay valid shell."""

    ABOUT = "It's a \"quoted\" option with spaces"

    def setUp(self):
        self.spec = make_spec(
            options=[{"name": "path", "value": "PATH", "about": self.ABOUT}],
            commands=[make_command("status", about=self.ABOUT)],
        )

    def test_fish_escapes_the_single_quote(self):
        self.assertIn(
            "-d 'It\\'s a \"quoted\" option with spaces'", generator.fish("demo", self.spec)
        )

    def test_every_rendered_shell_parses(self):
        for shell, interpreter in (
            (generator.bash, "bash"),
            (generator.fish, "fish"),
            (generator.zsh, "zsh"),
        ):
            executable = shutil.which(interpreter)
            if executable is None:
                continue
            text = shell("demo", self.spec)
            with tempfile.NamedTemporaryFile(
                "w", suffix=f".{interpreter}", delete=False
            ) as handle:
                handle.write(text)
                path = pathlib.Path(handle.name)
            try:
                subprocess.run(
                    [executable, "-n", str(path)],
                    check=True,
                    capture_output=True,
                    text=True,
                )
            finally:
                path.unlink()



class NestedCommandTest(unittest.TestCase):
    """Review Focus 2: the deepest command's options are offered."""

    def setUp(self):
        self.spec = make_spec(
            commands=[
                make_command(
                    "shot",
                    commands=[
                        make_command(
                            "record",
                            options=[
                                {"name": "codec", "choices": ["h264", "av1"]}
                            ],
                        )
                    ],
                )
            ]
        )

    def test_bash_offers_the_deepest_commands_choices(self):
        text = generator.bash("demo", self.spec)
        self.assertIn("'shot record|--codec')", text)
        self.assertIn("compgen -W 'h264 av1'", text)

    def test_zsh_offers_the_deepest_commands_choices(self):
        text = generator.zsh("demo", self.spec)
        self.assertIn("'shot record')", text)
        self.assertIn("values=(h264 av1)", text)

    def test_fish_conditions_on_every_ancestor(self):
        text = generator.fish("demo", self.spec)
        codec = next(line for line in text.splitlines() if "-l codec" in line)
        self.assertIn("__fish_seen_subcommand_from shot", codec)
        self.assertIn("__fish_seen_subcommand_from record", codec)



class DeduplicationTest(unittest.TestCase):
    """Review Focus 3: an alias or repeated flag is completed once."""

    def test_rendered_shells_emit_each_option_and_command_once(self):
        spec = make_spec(
            commands=[
                make_command(
                    "status",
                    options=[
                        {"name": "path", "value": "PATH"},
                        {"name": "--path", "value": "PATH"},
                    ],
                )
            ]
        )
        fish = generator.fish("demo", spec)
        self.assertEqual(fish.count("-l path"), 1)
        self.assertEqual(fish.count("-a 'status'"), 1)

        bash = generator.bash("demo", spec)
        self.assertNotIn("--path --path", bash)
        self.assertNotIn("status status", bash)


if __name__ == "__main__":
    unittest.main(verbosity=2)
