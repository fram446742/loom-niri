#!/usr/bin/env python3
"""Tests for generate-completions.py (stdlib unittest only).

Run with: python3 packaging/scripts/test_generate_completions.py
"""

from __future__ import annotations

import importlib.util
import json
import pathlib
import shutil
import subprocess
import tempfile
import unittest

HERE = pathlib.Path(__file__).resolve().parent
_LOADER = importlib.util.spec_from_file_location(
    "generate_completions", HERE / "generate-completions.py"
)
gen = importlib.util.module_from_spec(_LOADER)
_LOADER.loader.exec_module(gen)


def make_spec(*, options=None, commands=None) -> dict:
    return gen._normalize_spec(
        {
            "bin": "demo",
            "about": "Demo CLI",
            "options": options or [],
            "commands": commands or [],
        },
        "test",
    )


def make_command(name, *, options=None, commands=None, files=False, about=""):
    return {
        "name": name,
        "about": about,
        "files": files,
        "options": options or [],
        "commands": commands or [],
    }


class NormalizationTest(unittest.TestCase):
    def test_repeated_options_and_commands_are_kept_once(self):
        normalized = make_spec(
            options=[
                {"name": "--path", "value": "PATH"},
                {"name": "path", "value": "PATH"},
            ],
            commands=[make_command("status"), make_command("status")],
        )
        self.assertEqual(
            [option["name"] for option in normalized["options"]], ["path"]
        )
        self.assertEqual(
            [child["name"] for child in normalized["commands"]], ["status"]
        )

    def test_choices_imply_a_value_and_are_deduped(self):
        option = gen._normalize_option(
            {"name": "codec", "choices": ["a", "a", "b"]}, "test"
        )
        self.assertEqual(option["value"], "CODEC")
        self.assertEqual(option["choices"], ["a", "b"])


class ValueOptionTest(unittest.TestCase):
    """Review Focus 1: a value-taking option consumes the next word."""

    def setUp(self):
        self.spec = make_spec(
            options=[{"name": "socket", "value": "PATH"}],
            commands=[make_command("status")],
        )

    def test_bash_and_zsh_skip_the_word_after_a_value_option(self):
        for shell in (gen.bash, gen.zsh):
            text = shell("demo", self.spec)
            self.assertIn(
                "--socket) skip=1; continue ;;",
                text,
                f"{shell.__name__} does not skip the value word",
            )

    def test_fish_does_not_use_a_positional_shortcut_that_mistakes_a_value(self):
        text = gen.fish("demo", self.spec)
        self.assertNotIn("__fish_use_subcommand", text)
        self.assertIn("-l socket", text)
        self.assertIn("-r", text)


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
        text = gen.bash("demo", self.spec)
        self.assertIn("'shot record|--codec')", text)
        self.assertIn("compgen -W 'h264 av1'", text)

    def test_zsh_offers_the_deepest_commands_choices(self):
        text = gen.zsh("demo", self.spec)
        self.assertIn("'shot record')", text)
        self.assertIn("values=(h264 av1)", text)

    def test_fish_conditions_on_every_ancestor(self):
        text = gen.fish("demo", self.spec)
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
        fish = gen.fish("demo", spec)
        self.assertEqual(fish.count("-l path"), 1)
        self.assertEqual(fish.count("-a 'status'"), 1)

        bash = gen.bash("demo", spec)
        self.assertNotIn("--path --path", bash)
        self.assertNotIn("status status", bash)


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
            "-d 'It\\'s a \"quoted\" option with spaces'", gen.fish("demo", self.spec)
        )

    def test_every_rendered_shell_parses(self):
        for shell, interpreter in (
            (gen.bash, "bash"),
            (gen.fish, "fish"),
            (gen.zsh, "zsh"),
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


class CheckGateTest(unittest.TestCase):
    """The --check gate fails on stale or orphaned completion files."""

    def setUp(self):
        self.tmp = tempfile.TemporaryDirectory()
        self.addCleanup(self.tmp.cleanup)
        self.root = pathlib.Path(self.tmp.name)
        self.old_out, self.old_specs, self.old_root = gen.OUT, gen.SPECS, gen.ROOT
        gen.OUT = self.root / "completions"
        gen.SPECS = gen.OUT / "specs"
        gen.ROOT = self.root
        self.addCleanup(setattr, gen, "OUT", self.old_out)
        self.addCleanup(setattr, gen, "SPECS", self.old_specs)
        self.addCleanup(setattr, gen, "ROOT", self.old_root)
        gen.SPECS.mkdir(parents=True)
        (gen.SPECS / "demo.json").write_text(
            json.dumps({"bin": "demo", "commands": [{"name": "status"}]})
        )

    def test_check_fails_until_the_files_are_regenerated(self):
        self.assertEqual(gen.main(["--check"]), 1, "missing files must be stale")
        self.assertEqual(gen.main([]), 0)
        self.assertEqual(gen.main(["--check"]), 0)

    def test_check_fails_on_an_orphaned_completion_file(self):
        self.assertEqual(gen.main([]), 0)
        orphan = gen.OUT / "bash" / "gone"
        orphan.write_text("# stale\n")
        self.assertEqual(gen.main(["--check"]), 1)
        orphan.unlink()

    def test_bin_regenerates_one_binary(self):
        self.assertEqual(gen.main(["--bin", "demo"]), 0)
        for shell in ("bash", "fish", "zsh"):
            self.assertTrue((gen.OUT / shell).is_dir(), shell)
        self.assertEqual(gen.main(["--check"]), 0)


if __name__ == "__main__":
    unittest.main()
