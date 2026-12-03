#!/usr/bin/env python3
"""Non-disruptive self-tests for the validation harness.

Run from the repository root:

    python3 -m validation.harness.selftest

These tests never start a compositor, touch DRM, read a user config or write
outside a temporary directory.
"""

from __future__ import annotations

import json
import os
import sys
import tempfile
import unittest
import xml.etree.ElementTree as ET
from pathlib import Path

if __package__ in (None, ""):
    sys.path.insert(0, str(Path(__file__).resolve().parents[2]))
    __package__ = "validation.harness"

from . import cases, fingerprint, guards, report, runner  # noqa: E402

REPO = Path(__file__).resolve().parents[2]
PYTHON = sys.executable


def make_stub(path: Path, commit: str = "0123456789ab", dirty: bool = False) -> Path:
    suffix = "-modified" if dirty else ""
    path.write_text(
        "#!/usr/bin/env python3\n"
        f"print('niri 26.4.0+loom.1 ({commit}{suffix})')\n"
    )
    path.chmod(0o755)
    return path


def valid_result(case_id: str = "SELFTEST-ONE") -> dict:
    return {
        "schema_version": 1,
        "id": case_id,
        "feature": "infra.reporting",
        "layer": "static",
        "machine": "test",
        "commit": "0123456789ab",
        "binary_sha256": None,
        "binary": None,
        "config_sha256": None,
        "requires": {},
        "environment": {"machine": "test", "kernel": "test-kernel"},
        "command": [PYTHON, "-c", "pass"],
        "exit_code": 0,
        "assertions": [{"name": "exit_code", "passed": True, "details": "exit_code=0"}],
        "artifacts": [],
        "status": "passed",
        "duration_seconds": 0.01,
        "message": "all assertions passed",
        "stdout_tail": "",
        "stderr_tail": "",
        "case_path": None,
        "temp_dir": None,
        "started_at": "2026-11-27T00:00:00+00:00",
        "finished_at": "2026-11-27T00:00:00+00:00",
    }


class HarnessSelfTests(unittest.TestCase):
    def setUp(self) -> None:
        self.tmp = Path(tempfile.mkdtemp(prefix="loom-validation-selftest-")).resolve()
        (self.tmp / ".loom-validation-owner").write_text("selftest\n")

    def tearDown(self) -> None:
        if str(self.tmp).startswith(tempfile.gettempdir()):
            import shutil

            shutil.rmtree(self.tmp, ignore_errors=True)

    def test_manifest_parses_and_validates(self) -> None:
        from . import cli

        data = cli.load_manifest()
        errors, by_status = cli.validate_manifest(data)
        self.assertEqual(errors, [])
        self.assertGreater(len(data["features"]), 50)
        self.assertIn("IMPLEMENTATION_READY", by_status)

    def test_manifest_rejects_unknown_verification_level(self) -> None:
        from . import cli

        feature = {
            "id": "x",
            "name": "x",
            "source": "x",
            "implementation": [],
            "local_tests": [],
            "layers": [],
            "acceptance": [],
            "status": "TESTS_IDENTIFIED",
            "verified": ["PROBABLY WORKS"],
        }
        errors = cli.validate_manifest({"features": [feature]})[0]
        self.assertTrue(
            any("unknown verification level" in error for error in errors),
            errors,
        )

    def test_manifest_rejects_missing_report(self) -> None:
        from . import cli

        data = cli.load_manifest()
        data["features"][0]["reports"] = ["does-not-exist.md"]
        errors, _ = cli.validate_manifest(data)
        self.assertTrue(
            any("does-not-exist.md" in error for error in errors),
            "missing report link must be rejected",
        )

    def test_smoke_cases_parse_and_reference_manifest(self) -> None:
        from . import cli

        manifest = {feature["id"] for feature in cli.load_manifest()["features"]}
        suite = cases.load_suite(REPO / "validation" / "cases" / "smoke")
        self.assertGreaterEqual(len(suite), 8)
        for case in suite:
            self.assertIn(case["feature"], manifest)

    def test_schema_accepts_valid_result(self) -> None:
        self.assertEqual(report.validate_result(valid_result()), [])

    def test_schema_rejects_missing_field(self) -> None:
        result = valid_result()
        del result["id"]
        self.assertTrue(report.validate_result(result))

    def test_schema_accepts_result_array(self) -> None:
        self.assertEqual(report.validate_results([valid_result(), valid_result("SELFTEST-TWO")]), [])
        bad = valid_result()
        del bad["status"]
        self.assertTrue(report.validate_results([bad]))

    def test_binary_accepts_matching_stub(self) -> None:
        stub = make_stub(self.tmp / "niri")
        info = guards.verify_binary(
            str(stub), identity="niri", expected_commit="0123456789ab"
        )
        self.assertEqual(info["identity"], "niri")
        self.assertEqual(len(info["sha256"]), 64)

    def test_binary_rejects_missing(self) -> None:
        with self.assertRaises(guards.GuardError):
            guards.verify_binary(str(self.tmp / "missing"), identity="niri")

    def test_binary_rejects_wrong_identity(self) -> None:
        stub = make_stub(self.tmp / "niri")
        with self.assertRaises(guards.GuardError):
            guards.verify_binary(str(stub), identity="loom-niri")

    def test_binary_rejects_wrong_commit(self) -> None:
        stub = make_stub(self.tmp / "niri")
        with self.assertRaises(guards.GuardError):
            guards.verify_binary(
                str(stub), identity="niri", expected_commit="deadbeef"
            )

    def test_binary_rejects_dirty_without_opt_in(self) -> None:
        stub = make_stub(self.tmp / "niri", dirty=True)
        with self.assertRaises(guards.GuardError):
            guards.verify_binary(
                str(stub), identity="niri", expected_commit="0123456789ab"
            )

    def test_binary_rejects_dirty_without_commit(self) -> None:
        stub = make_stub(self.tmp / "niri", dirty=True)
        with self.assertRaises(guards.GuardError):
            guards.verify_binary(str(stub), identity="niri")

    def test_binary_rejects_system_path(self) -> None:
        with self.assertRaises(guards.GuardError):
            guards.verify_binary("/usr/bin/true", identity="niri")

    def test_config_guard_rejects_user_config(self) -> None:
        with self.assertRaises(guards.GuardError):
            guards.assert_safe_config(str(Path.home() / ".config" / "niri" / "config.kdl"))

    def test_config_guard_accepts_fixture(self) -> None:
        fixture = REPO / "validation" / "fixtures" / "configs" / "minimal.kdl"
        resolved = guards.assert_safe_config(
            str(fixture), allowed_roots=[REPO / "validation" / "fixtures"]
        )
        self.assertEqual(resolved, fixture.resolve())

    def test_production_socket_guard(self) -> None:
        with self.assertRaises(guards.GuardError):
            guards.assert_no_production_session(
                {"NIRI_SOCKET": "/run/user/1000/niri.123.sock"}
            )
        guards.assert_no_production_session(
            {"XDG_RUNTIME_DIR": str(self.tmp / "run"), "WAYLAND_DISPLAY": "wayland-test"}
        )

    def test_temp_cleanup_guard(self) -> None:
        with self.assertRaises(guards.GuardError):
            guards.assert_temp_root("/tmp/definitely-not-ours")
        self.assertEqual(guards.assert_temp_root(self.tmp), self.tmp.resolve())

    def test_fingerprint_light(self) -> None:
        data = fingerprint.collect(str(REPO), "test", [], light=True)
        self.assertEqual(data["machine"], "test")
        self.assertIn("drm", data)
        self.assertIn("git", data)
        self.assertIn("connectors", data["drm"])

    def _config(self, out: Path, allow_drm: bool = False) -> runner.RunConfig:
        return runner.RunConfig(
            repo_root=REPO,
            out_dir=out,
            machine="test",
            allow_drm=allow_drm,
            environment=fingerprint.collect(str(REPO), "test", [], light=True),
        )

    def test_runner_passes_and_writes_valid_report(self) -> None:
        case = {
            "id": "SELFTEST-RUN",
            "feature": "infra.reporting",
            "layer": "static",
            "machine": "any",
            "description": "self test",
            "command": [PYTHON, "-c", "print('ok')"],
            "assertions": [
                {"kind": "exit_code", "equals": 0},
                {"kind": "stdout_contains", "text": "ok"},
            ],
        }
        out = self.tmp / "report"
        result = runner.run_case(case, self._config(out))
        self.assertEqual(result["status"], "passed")
        report_file = out / "results" / "SELFTEST-RUN.json"
        self.assertTrue(report_file.exists())
        self.assertEqual(report.validate_result(json.loads(report_file.read_text())), [])
        self.assertTrue(Path(result["temp_dir"]).is_dir())

    def test_runner_fails_on_wrong_exit(self) -> None:
        case = {
            "id": "SELFTEST-FAIL",
            "feature": "infra.reporting",
            "layer": "static",
            "machine": "any",
            "description": "self test failure",
            "command": [PYTHON, "-c", "raise SystemExit(1)"],
            "assertions": [{"kind": "exit_code", "equals": 0}],
        }
        result = runner.run_case(case, self._config(self.tmp / "fail"))
        self.assertEqual(result["status"], "failed")

    def test_runner_skips_missing_dependency(self) -> None:
        case = {
            "id": "SELFTEST-DEPENDENCY",
            "feature": "infra.execution-guards",
            "layer": "static",
            "machine": "any",
            "description": "self test dependency guard",
            "dependencies": ["loom-definitely-missing-tool"],
            "command": [PYTHON, "-c", "print('should not run')"],
            "assertions": [{"kind": "exit_code", "equals": 0}],
        }
        result = runner.run_case(case, self._config(self.tmp / "dependency"))
        self.assertEqual(result["status"], "skipped")
        self.assertIn("missing dependency", result["message"])

    def test_runner_records_verified_binary(self) -> None:
        stub = make_stub(self.tmp / "niri")
        case = {
            "id": "SELFTEST-BINARY",
            "feature": "infra.binary-identity",
            "layer": "static",
            "machine": "any",
            "description": "self test binary metadata",
            "binary": str(stub),
            "binary_identity": "niri",
            "binary_commit": "0123456789ab",
            "command": [PYTHON, "-c", "print('ok')"],
            "assertions": [{"kind": "exit_code", "equals": 0}],
        }
        result = runner.run_case(case, self._config(self.tmp / "binary"))
        self.assertEqual(result["status"], "passed")
        self.assertEqual(result["binary"]["identity"], "niri")
        self.assertEqual(result["binary"]["commit"], "0123456789ab")

    def test_runner_skips_drm_without_authorization(self) -> None:
        case = {
            "id": "SELFTEST-DRM",
            "feature": "infra.execution-guards",
            "layer": "hardware",
            "machine": "any",
            "description": "self test DRM guard",
            "requires": {"drm": True},
            "command": [PYTHON, "-c", "print('should not run')"],
            "assertions": [{"kind": "exit_code", "equals": 0}],
        }
        result = runner.run_case(case, self._config(self.tmp / "drm", allow_drm=False))
        self.assertEqual(result["status"], "skipped")
        self.assertIn("guard", result["message"])

    def test_runner_inherits_production_env_only_when_authorized(self) -> None:
        case = {
            "id": "SELFTEST-PRODUCTION",
            "feature": "infra.execution-guards",
            "layer": "static",
            "machine": "any",
            "description": "self test production opt-in",
            "requires": {"production": True},
            "command": [PYTHON, "-c", "import os; print(os.environ.get('NIRI_SOCKET'))"],
            "assertions": [{"kind": "exit_code", "equals": 0}],
        }
        saved = os.environ.get("NIRI_SOCKET")
        os.environ["NIRI_SOCKET"] = "/run/user/1000/loom-test.sock"
        try:
            config = self._config(self.tmp / "production")
            config.allow_production = True
            result = runner.run_case(dict(case), config)
            self.assertEqual(result["status"], "passed")
            self.assertIn("/run/user/1000/loom-test.sock", result["stdout_tail"])
        finally:
            if saved is None:
                del os.environ["NIRI_SOCKET"]
            else:
                os.environ["NIRI_SOCKET"] = saved

    def test_junit_is_well_formed(self) -> None:
        out = self.tmp / "junit.xml"
        report.write_junit([valid_result()], out)
        root = ET.parse(out).getroot()
        self.assertEqual(root.tag, "testsuites")
        self.assertEqual(root.get("tests"), "1")
        self.assertEqual(root.get("failures"), "0")

    def test_cleanup_refuses_foreign_directory(self) -> None:
        foreign = Path("/tmp/loom-validation-not-created-by-runner")
        with self.assertRaises(guards.GuardError):
            guards.assert_temp_root(foreign)


if __name__ == "__main__":
    unittest.main(verbosity=2)
