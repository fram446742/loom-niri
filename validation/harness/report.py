"""Result records, schema validation and JUnit conversion."""

from __future__ import annotations

import json
import xml.etree.ElementTree as ET
from pathlib import Path
from typing import Any

from . import schema as schema_module

SCHEMA_PATH = Path(__file__).resolve().parents[1] / "schemas" / "result.schema.json"


def load_schema(path: Path = SCHEMA_PATH) -> dict:
    return json.loads(path.read_text())


def validate_result(result: dict, path: Path = SCHEMA_PATH) -> list[str]:
    return schema_module.validate(result, load_schema(path))


def validate_results(results: list[dict], path: Path = SCHEMA_PATH) -> list[str]:
    schema = load_schema(path)
    errors: list[str] = []
    for index, result in enumerate(results):
        errors.extend(f"[{index}] {error}" for error in schema_module.validate(result, schema))
    return errors


def environment_summary(fingerprint: dict) -> dict:
    return {
        "machine": fingerprint.get("machine"),
        "hostname": fingerprint.get("hostname"),
        "kernel": (fingerprint.get("kernel") or {}).get("release"),
        "gpus": [
            line
            for line in (fingerprint.get("gpus") or {}).get("lspci", [])
        ],
        "vulkan_devices": [
            {
                "deviceName": device.get("deviceName"),
                "driverName": device.get("driverName"),
                "driverInfo": device.get("driverInfo"),
            }
            for device in (fingerprint.get("gpus") or {}).get("vulkan_devices", [])
        ],
        "session": fingerprint.get("session"),
    }


def write_result(result: dict, path: Path) -> None:
    errors = validate_result(result)
    if errors:
        raise ValueError("result does not match schema: " + "; ".join(errors))
    path.parent.mkdir(parents=True, exist_ok=True)
    path.write_text(json.dumps(result, indent=2, sort_keys=True) + "\n")


def write_junit(results: list[dict], path: Path, suite_name: str = "loom-validation") -> None:
    testsuites = ET.Element("testsuites", name=suite_name)
    totals = {"tests": 0, "failures": 0, "errors": 0, "skipped": 0}
    for result in results:
        suite = ET.SubElement(
            testsuites,
            "testsuite",
            name=str(result.get("feature", "unknown")),
            tests="1",
            failures="1" if result.get("status") == "failed" else "0",
            errors="1" if result.get("status") == "error" else "0",
            skipped="1" if result.get("status") == "skipped" else "0",
            time=f"{float(result.get('duration_seconds') or 0):.3f}",
        )
        case = ET.SubElement(
            suite,
            "testcase",
            classname=str(result.get("feature", "unknown")),
            name=str(result.get("id", "unknown")),
            time=f"{float(result.get('duration_seconds') or 0):.3f}",
        )
        status = result.get("status")
        message = result.get("message") or ""
        if status == "failed":
            failure = ET.SubElement(case, "failure", message=message or "assertion failed")
            failure.text = message
            totals["failures"] += 1
        elif status == "error":
            error = ET.SubElement(case, "error", message=message or "test error")
            error.text = message
            totals["errors"] += 1
        elif status == "skipped":
            ET.SubElement(case, "skipped", message=message or "skipped")
            totals["skipped"] += 1
        stdout = result.get("stdout_tail")
        stderr = result.get("stderr_tail")
        if stdout:
            ET.SubElement(case, "system-out").text = stdout
        if stderr:
            ET.SubElement(case, "system-err").text = stderr
        totals["tests"] += 1

    testsuites.set("tests", str(totals["tests"]))
    testsuites.set("failures", str(totals["failures"]))
    testsuites.set("errors", str(totals["errors"]))
    testsuites.set("skipped", str(totals["skipped"]))
    path.parent.mkdir(parents=True, exist_ok=True)
    ET.ElementTree(testsuites).write(path, encoding="utf-8", xml_declaration=True)


def summarize(results: list[dict]) -> str:
    lines = []
    for result in results:
        lines.append(
            f"{result.get('status', 'unknown').upper():7} "
            f"{result.get('id', '?'):28} "
            f"{float(result.get('duration_seconds') or 0):7.2f}s  "
            f"{result.get('message') or ''}"
        )
    counts = {}
    for result in results:
        counts[result.get("status", "unknown")] = counts.get(result.get("status", "unknown"), 0) + 1
    lines.append("")
    lines.append(" ".join(f"{key}={value}" for key, value in sorted(counts.items())))
    return "\n".join(lines) + "\n"
