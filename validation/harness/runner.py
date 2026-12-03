"""Run one test case in a private, tracked temporary environment."""

from __future__ import annotations

import json
import os
import shutil
import signal
import subprocess
import sys
import tempfile
import time
from dataclasses import dataclass, field
from datetime import datetime, timezone
from pathlib import Path

from . import cases, fingerprint, guards, report


@dataclass
class RunConfig:
    repo_root: Path
    out_dir: Path
    machine: str
    allow_drm: bool = False
    allow_production: bool = False
    allow_system_binary: bool = False
    allow_dirty_binary: bool = False
    binary_override: Path | None = None
    binary_commit: str | None = None
    cleanup: bool = False
    environment: dict = field(default_factory=dict)


def _git_head(repo: Path) -> str | None:
    try:
        proc = subprocess.run(
            ["git", "-C", str(repo), "rev-parse", "--short=12", "HEAD"],
            capture_output=True,
            text=True,
            timeout=15,
            check=False,
        )
        if proc.returncode == 0:
            return proc.stdout.strip()
    except (OSError, subprocess.TimeoutExpired):
        pass
    return None


def _expand_path(value: str, repo: Path, temp: Path) -> Path:
    expanded = cases.expand(value, repo=repo, temp=temp, python=sys.executable)
    path = Path(expanded)
    return path if path.is_absolute() else (repo / path)


def _prepare_env(case: dict, temp: Path) -> dict[str, str]:
    env = {
        "PATH": os.environ.get("PATH", "/usr/bin:/bin"),
        "LANG": os.environ.get("LANG", "C.UTF-8"),
        "TERM": os.environ.get("TERM", "xterm-256color"),
        "TZ": os.environ.get("TZ", "UTC"),
        "RUST_BACKTRACE": "1",
        "HOME": str(temp / "home"),
        "XDG_CONFIG_HOME": str(temp / "config"),
        "XDG_CACHE_HOME": str(temp / "cache"),
        "XDG_STATE_HOME": str(temp / "state"),
        "XDG_DATA_HOME": str(temp / "data"),
        "XDG_RUNTIME_DIR": str(temp / "run"),
        "TMPDIR": str(temp / "tmp"),
        "PYTHONDONTWRITEBYTECODE": "1",
    }
    for directory in ("home", "config", "cache", "state", "data", "run", "tmp"):
        (temp / directory).mkdir(parents=True, exist_ok=True)
    for key, value in (case.get("env") or {}).items():
        env[key] = cases.expand(str(value), repo=Path(case["__repo__"]), temp=temp, python=sys.executable)
    return env


def _guard_case(case: dict, config: RunConfig) -> None:
    requires = case.get("requires", {})
    guards.assert_drm_allowed(bool(requires.get("drm")), allow_drm=config.allow_drm)
    if requires.get("production") and not config.allow_production:
        raise guards.GuardError(
            "case requires the production session; pass --allow-production only after approval"
        )
    if requires.get("production"):
        guards.assert_no_production_session(allow_production=config.allow_production)


def _verify_case_binary(case: dict, config: RunConfig, repo: Path) -> dict | None:
    raw = config.binary_override or case.get("binary")
    if not raw:
        return None
    path = Path(raw).absolute() if config.binary_override else _expand_path(raw, repo, Path("/nonexistent"))
    identity = case.get("binary_identity")
    expected_commit = config.binary_commit or case.get("binary_commit") or _git_head(repo)
    expected_profile = case.get("binary_profile")
    return guards.verify_binary(
        str(path),
        identity=identity,
        expected_commit=expected_commit,
        expected_profile=expected_profile,
        allow_system=config.allow_system_binary,
        allow_dirty=config.allow_dirty_binary,
        features=case.get("binary_features"),
    )


def _artifact_copy(source: Path, destination: Path) -> str:
    if source.is_dir():
        shutil.copytree(source, destination, dirs_exist_ok=True)
    else:
        destination.parent.mkdir(parents=True, exist_ok=True)
        shutil.copy2(source, destination)
    return str(destination)


def run_case(case: dict, config: RunConfig) -> dict:
    case = dict(case)
    case["__repo__"] = str(config.repo_root)
    started = datetime.now(timezone.utc)
    started_monotonic = time.monotonic()
    result = {
        "schema_version": 1,
        "id": case["id"],
        "feature": case["feature"],
        "layer": case["layer"],
        "machine": config.machine,
        "commit": _git_head(config.repo_root),
        "binary_sha256": None,
        "binary": None,
        "config_sha256": None,
        "requires": dict(case.get("requires", {})),
        "environment": report.environment_summary(config.environment),
        "command": list(case.get("command", [])),
        "exit_code": None,
        "assertions": [],
        "artifacts": [],
        "status": "error",
        "duration_seconds": 0.0,
        "message": "",
        "stdout_tail": "",
        "stderr_tail": "",
        "case_path": case.get("__path__"),
        "temp_dir": None,
        "started_at": started.isoformat(),
        "finished_at": None,
    }

    try:
        _guard_case(case, config)
    except guards.GuardError as exc:
        result["status"] = "skipped"
        result["message"] = f"guard: {exc}"
        result["duration_seconds"] = round(time.monotonic() - started_monotonic, 3)
        result["finished_at"] = datetime.now(timezone.utc).isoformat()
        report.write_result(result, config.out_dir / "results" / f"{case['id']}.json")
        return result

    if case.get("machine") not in ("any", config.machine):
        result["status"] = "skipped"
        result["message"] = f"case targets machine {case['machine']}, running on {config.machine}"
        result["duration_seconds"] = round(time.monotonic() - started_monotonic, 3)
        result["finished_at"] = datetime.now(timezone.utc).isoformat()
        report.write_result(result, config.out_dir / "results" / f"{case['id']}.json")
        return result

    missing = [name for name in case.get("dependencies", []) if shutil.which(name) is None]
    if missing:
        result["status"] = "skipped"
        result["message"] = "missing dependency: " + ", ".join(missing)
        result["duration_seconds"] = round(time.monotonic() - started_monotonic, 3)
        result["finished_at"] = datetime.now(timezone.utc).isoformat()
        report.write_result(result, config.out_dir / "results" / f"{case['id']}.json")
        return result

    # Keep the private tree under a short path: compositor IPC sockets have a
    # 108-byte sun_path limit and a deep TMPDIR can make the bind fail.
    temp_root = Path("/tmp") if Path("/tmp").is_dir() else None
    temp = Path(tempfile.mkdtemp(prefix=f"loom-validation-{case['id']}-", dir=temp_root)).resolve()
    (temp / ".loom-validation-owner").write_text(f"{case['id']}\n")
    result["temp_dir"] = str(temp)
    timed_out = False
    env = _prepare_env(case, temp)
    # A production case is still isolated unless --allow-production was given;
    # then the explicitly requested live session variables are inherited.
    if case.get("requires", {}).get("production") and config.allow_production:
        for key in (
            "NIRI_SOCKET",
            "LOOM_NIRI_SOCKET",
            "WAYLAND_DISPLAY",
            "DISPLAY",
            "DBUS_SESSION_BUS_ADDRESS",
            "XDG_RUNTIME_DIR",
        ):
            if key in os.environ:
                env[key] = os.environ[key]
    env["PYTHONPATH"] = str(config.repo_root)

    try:
        binary = _verify_case_binary(case, config, config.repo_root)
        if binary:
            result["binary_sha256"] = binary["sha256"]
            result["binary"] = binary
            env["LOOM_TEST_BINARY"] = binary["path"]
            env["LOOM_TEST_BINARY_SHA256"] = binary["sha256"]
            env["LOOM_TEST_BINARY_IDENTITY"] = binary["identity"]
            env["LOOM_TEST_BINARY_COMMIT"] = binary["commit"]

        config_path = case.get("config")
        if config_path:
            path = _expand_path(config_path, config.repo_root, temp)
            allowed = [config.repo_root / "validation" / "fixtures", temp]
            resolved = guards.assert_safe_config(path, allowed_roots=allowed)
            result["config_sha256"] = guards.sha256_file(resolved)
            env["LOOM_TEST_CONFIG"] = str(resolved)

        binary_token = binary["path"] if binary else (config.repo_root / "target" / "debug" / "niri").as_posix()
        command = [
            item.replace("${BINARY}", binary_token)
            for item in cases.expand_list(
                case["command"], repo=config.repo_root, temp=temp, python=sys.executable
            )
        ]
        result["command"] = command

        cwd = case.get("cwd", "repo")
        workdir = config.repo_root if cwd == "repo" else temp if cwd == "temp" else Path(cwd)
        timeout = float(case.get("timeout_s", 120))
        proc = subprocess.Popen(
            command,
            cwd=str(workdir),
            env=env,
            stdout=subprocess.PIPE,
            stderr=subprocess.PIPE,
            text=True,
            start_new_session=True,
        )
        try:
            stdout, stderr = proc.communicate(timeout=timeout)
        except subprocess.TimeoutExpired:
            os.killpg(proc.pid, signal.SIGKILL)
            stdout, stderr = proc.communicate()
            result["status"] = "error"
            result["message"] = f"timeout after {timeout:.0f}s"
            timed_out = True
        result["exit_code"] = proc.returncode

        (temp / "stdout.txt").write_text(stdout or "")
        (temp / "stderr.txt").write_text(stderr or "")
        result["stdout_tail"] = (stdout or "")[-8000:]
        result["stderr_tail"] = (stderr or "")[-8000:]
        result["artifacts"].append(_artifact_copy(temp / "stdout.txt", config.out_dir / "artifacts" / case["id"] / "stdout.txt"))
        result["artifacts"].append(_artifact_copy(temp / "stderr.txt", config.out_dir / "artifacts" / case["id"] / "stderr.txt"))

        if not timed_out:
            failures = []
            for assertion in case["assertions"]:
                try:
                    passed, detail = cases.check_assertion(
                        assertion,
                        exit_code=proc.returncode,
                        stdout=stdout or "",
                        stderr=stderr or "",
                        temp=temp,
                        repo=config.repo_root,
                    )
                except Exception as exc:  # assertion/parse failure is a failed case
                    passed, detail = False, f"assertion error: {exc}"
                result["assertions"].append(
                    {"name": assertion.get("name") or assertion["kind"], "passed": passed, "details": detail}
                )
                if not passed:
                    failures.append(detail)
            if failures:
                result["status"] = "failed"
                result["message"] = "; ".join(failures)
            else:
                result["status"] = "passed"
                result["message"] = "all assertions passed"

        for artifact in case.get("artifacts", []):
            path = _expand_path(artifact, config.repo_root, temp)
            if path.exists():
                destination = config.out_dir / "artifacts" / case["id"] / path.name
                result["artifacts"].append(_artifact_copy(path, destination))
            else:
                result["message"] = (result["message"] + f"; missing artifact {path}").strip("; ")

    except (guards.GuardError, ValueError, OSError) as exc:
        result["status"] = "error"
        result["message"] = f"{type(exc).__name__}: {exc}"
    except Exception as exc:  # keep the report even for unexpected harness errors
        result["status"] = "error"
        result["message"] = f"{type(exc).__name__}: {exc}"
    finally:
        result["duration_seconds"] = round(time.monotonic() - started_monotonic, 3)
        result["finished_at"] = datetime.now(timezone.utc).isoformat()
        report.write_result(result, config.out_dir / "results" / f"{case['id']}.json")
        if config.cleanup:
            try:
                safe = guards.assert_temp_root(temp)
                shutil.rmtree(safe)
            except guards.GuardError as exc:
                result["message"] = (result["message"] + f"; cleanup refused: {exc}").strip("; ")
                report.write_result(result, config.out_dir / "results" / f"{case['id']}.json")

    return result


def run_suite(cases_list: list[dict], config: RunConfig) -> list[dict]:
    config.out_dir.mkdir(parents=True, exist_ok=True)
    results = []
    for case in cases_list:
        result = run_case(case, config)
        results.append(result)
        print(
            f"{result['status'].upper():7} {result['id']:28} {result['duration_seconds']:6.2f}s "
            f"{result.get('message', '')}",
            flush=True,
        )
    (config.out_dir / "results.json").write_text(json.dumps(results, indent=2, sort_keys=True) + "\n")
    report.write_junit(results, config.out_dir / "junit.xml")
    (config.out_dir / "summary.txt").write_text(report.summarize(results))
    print(report.summarize(results), flush=True)
    return results
