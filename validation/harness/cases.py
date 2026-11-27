"""Load and validate TOML test cases, then evaluate their assertions."""

from __future__ import annotations

import hashlib
import json
import re
import tomllib
from pathlib import Path
from typing import Any

REQUIRED_FIELDS = (
    "id",
    "feature",
    "layer",
    "machine",
    "description",
    "command",
    "assertions",
)

LAYERS = ("static", "unit", "integration", "e2e", "graphics", "hardware", "performance")
MACHINES = ("A", "B", "any")
STATUSES = ("passed", "failed", "error", "skipped")


class CaseError(ValueError):
    pass


def load_case(path: Path) -> dict:
    with path.open("rb") as handle:
        case = tomllib.load(handle)
    case["__path__"] = str(path)
    validate_case(case)
    return case


def load_suite(directory: Path) -> list[dict]:
    cases = []
    for path in sorted(directory.rglob("*.toml")):
        cases.append(load_case(path))
    if not cases:
        raise CaseError(f"no .toml cases under {directory}")
    return cases


def validate_case(case: dict) -> None:
    missing = [field for field in REQUIRED_FIELDS if field not in case]
    if missing:
        raise CaseError(f"{case.get('__path__', '<case>')}: missing {missing}")
    if not re.fullmatch(r"[A-Z][A-Z0-9-]{2,64}", str(case["id"])):
        raise CaseError(f"{case['id']!r}: id must be uppercase letters/digits/hyphen")
    if case["layer"] not in LAYERS:
        raise CaseError(f"{case['id']}: layer must be one of {LAYERS}")
    if case["machine"] not in MACHINES:
        raise CaseError(f"{case['id']}: machine must be one of {MACHINES}")
    if not isinstance(case["command"], list) or not all(
        isinstance(item, str) for item in case["command"]
    ):
        raise CaseError(f"{case['id']}: command must be a list of strings")
    if not isinstance(case["assertions"], list):
        raise CaseError(f"{case['id']}: assertions must be a list")
    requires = case.get("requires", {})
    if not isinstance(requires, dict):
        raise CaseError(f"{case['id']}: requires must be a table")
    for key in requires:
        if key not in {
            "graphical",
            "drm",
            "compositor",
            "production",
            "private_bus",
            "hardware",
        }:
            raise CaseError(f"{case['id']}: unknown requires key {key!r}")
    if "hardware" in requires and not (
        isinstance(requires["hardware"], list)
        and all(isinstance(item, str) for item in requires["hardware"])
    ):
        raise CaseError(f"{case['id']}: requires.hardware must be a list of strings")
    dependencies = case.get("dependencies", [])
    if not isinstance(dependencies, list) or not all(
        isinstance(item, str) for item in dependencies
    ):
        raise CaseError(f"{case['id']}: dependencies must be a list of strings")
    for assertion in case["assertions"]:
        if "kind" not in assertion:
            raise CaseError(f"{case['id']}: assertion missing kind")
        if assertion["kind"] not in ASSERTION_KINDS:
            raise CaseError(f"{case['id']}: unknown assertion {assertion['kind']!r}")


def expand(value: str, *, repo: Path, temp: Path, python: str) -> str:
    return (
        value.replace("${REPO}", str(repo))
        .replace("${TMP}", str(temp))
        .replace("${PYTHON}", python)
    )


def expand_list(values: list[str], *, repo: Path, temp: Path, python: str) -> list[str]:
    return [expand(value, repo=repo, temp=temp, python=python) for value in values]


def _get_path(document: Any, expression: str) -> Any:
    current = document
    for part in expression.split("."):
        if isinstance(current, dict) and part in current:
            current = current[part]
        elif isinstance(current, list) and part.isdigit() and int(part) < len(current):
            current = current[int(part)]
        else:
            raise KeyError(f"path {expression!r} not found at {part!r}")
    return current


def check_assertion(
    assertion: dict,
    *,
    exit_code: int | None,
    stdout: str,
    stderr: str,
    temp: Path,
    repo: Path,
) -> tuple[bool, str]:
    kind = assertion["kind"]
    if kind == "exit_code":
        expected = assertion.get("equals", 0)
        return exit_code == expected, f"exit_code={exit_code}, expected {expected}"
    if kind == "stdout_contains":
        text = assertion["text"]
        return text in stdout, f"stdout {'contains' if text in stdout else 'does not contain'} {text!r}"
    if kind == "stderr_contains":
        text = assertion["text"]
        return text in stderr, f"stderr {'contains' if text in stderr else 'does not contain'} {text!r}"
    if kind == "stdout_matches":
        pattern = assertion["pattern"]
        return re.search(pattern, stdout) is not None, f"stdout match {pattern!r}"
    if kind == "file_exists":
        path = Path(expand(assertion["path"], repo=repo, temp=temp, python=""))
        return path.exists(), f"file {path} exists={path.exists()}"
    if kind == "file_sha256":
        path = Path(expand(assertion["path"], repo=repo, temp=temp, python=""))
        if not path.exists():
            return False, f"file {path} missing"
        digest = hashlib.sha256(path.read_bytes()).hexdigest()
        return digest == assertion["equals"], f"sha256 {digest}"
    if kind == "json_path_equals":
        source = assertion.get("source", "stdout")
        if source == "stdout":
            document = json.loads(stdout)
        else:
            path = Path(expand(source, repo=repo, temp=temp, python=""))
            document = json.loads(path.read_text())
        try:
            actual = _get_path(document, assertion["path"])
        except KeyError as exc:
            return False, str(exc)
        expected = assertion["equals"]
        return actual == expected, f"{assertion['path']}={actual!r}, expected {expected!r}"
    raise ValueError(f"unhandled assertion {kind!r}")


ASSERTION_KINDS = {
    "exit_code",
    "stdout_contains",
    "stderr_contains",
    "stdout_matches",
    "file_exists",
    "file_sha256",
    "json_path_equals",
}
