#!/usr/bin/env python3
"""Command-line entry point for the Loom validation harness.

Run from the repository root:

    python3 -m validation.harness.cli manifest
    python3 -m validation.harness.cli fingerprint --machine A --out /tmp/fp.json
    python3 -m validation.harness.cli verify-binary --binary target/debug/niri ...
    python3 -m validation.harness.cli run-suite --case-dir validation/cases/smoke --out /tmp/report
"""

from __future__ import annotations

import argparse
import json
import re
import sys
import tempfile
import tomllib
from pathlib import Path

if __package__ in (None, ""):
    sys.path.insert(0, str(Path(__file__).resolve().parents[2]))
    __package__ = "validation.harness"

from . import cases, fingerprint, guards, report, runner  # noqa: E402

REPO = Path(__file__).resolve().parents[2]
VALIDATION = REPO / "validation"
MANIFEST = VALIDATION / "inventory" / "features.toml"
ACCEPTANCE = VALIDATION / "inventory" / "acceptance-criteria.md"
VERIFICATION_LEVELS = {
    "COMPILED",
    "STATICALLY VALIDATED",
    "UNIT TESTED",
    "INTEGRATION VERIFIED",
    "END-TO-END VERIFIED",
    "HARDWARE VERIFIED",
    "PERFORMANCE VERIFIED",
    "REGRESSION VERIFIED",
    "FULLY VERIFIED",
}
STATUSES = {
    "NOT_INVESTIGATED",
    "TESTS_IDENTIFIED",
    "IMPLEMENTATION_READY",
    "TESTING",
    "PASSED",
    "FAILED",
    "BLOCKED",
    "REQUIRES_MANUAL_VALIDATION",
}


def load_manifest() -> dict:
    with MANIFEST.open("rb") as handle:
        return tomllib.load(handle)


def acceptance_ids() -> set[str]:
    text = ACCEPTANCE.read_text()
    return set(re.findall(r"^\|\s*(A\d+)\s*\|", text, re.MULTILINE))


def validate_manifest(data: dict) -> tuple[list[str], dict]:
    errors: list[str] = []
    features = data.get("features")
    if not isinstance(features, list):
        return ["features.toml: missing [[features]] array"], {}
    known_acceptance = acceptance_ids()
    seen = set()
    by_status = {}
    for feature in features:
        fid = feature.get("id")
        if not fid or not isinstance(fid, str):
            errors.append("feature without a string id")
            continue
        if fid in seen:
            errors.append(f"{fid}: duplicate id")
        seen.add(fid)
        if feature.get("status") not in STATUSES:
            errors.append(f"{fid}: invalid status {feature.get('status')!r}")
        for key in ("name", "source", "implementation", "local_tests", "layers", "acceptance"):
            if key not in feature:
                errors.append(f"{fid}: missing {key}")
        for acceptance in feature.get("acceptance", []):
            if acceptance not in known_acceptance:
                errors.append(f"{fid}: unknown acceptance criterion {acceptance!r}")
        verified = feature.get("verified", [])
        if not isinstance(verified, list):
            errors.append(f"{fid}: verified must be a list")
        else:
            for level in verified:
                if level not in VERIFICATION_LEVELS:
                    errors.append(f"{fid}: unknown verification level {level!r}")
            if len(set(verified)) != len(verified):
                errors.append(f"{fid}: duplicate verification level")
        for report in feature.get("reports", []):
            if not isinstance(report, str) or not (VALIDATION / "reports" / report).is_file():
                errors.append(f"{fid}: missing report {report!r}")
        by_status[feature.get("status")] = by_status.get(feature.get("status"), 0) + 1
    return errors, by_status


def cmd_manifest(args: argparse.Namespace) -> int:
    data = load_manifest()
    errors, by_status = validate_manifest(data)
    if errors:
        for error in errors:
            print(f"ERROR {error}", file=sys.stderr)
        return 1
    print(f"features: {len(data['features'])}")
    for status, count in sorted(by_status.items()):
        print(f"  {status}: {count}")
    levels = {}
    for feature in data["features"]:
        for level in feature.get("verified", []):
            levels[level] = levels.get(level, 0) + 1
    for level, count in sorted(levels.items()):
        print(f"  verified {level}: {count}")
    return 0


def cmd_fingerprint(args: argparse.Namespace) -> int:
    data = fingerprint.collect(args.repo, args.machine, args.binary, args.light)
    encoded = json.dumps(data, indent=2, sort_keys=True) + "\n"
    if args.out:
        out = Path(args.out)
        out.parent.mkdir(parents=True, exist_ok=True)
        out.write_text(encoded)
        print(out)
    else:
        sys.stdout.write(encoded)
    return 0


def cmd_verify_binary(args: argparse.Namespace) -> int:
    try:
        result = guards.verify_binary(
            args.binary,
            identity=args.identity,
            expected_commit=args.expect_commit,
            expected_profile=args.profile,
            allow_system=args.allow_system,
            allow_dirty=args.allow_dirty,
            features=args.features,
        )
    except guards.GuardError as exc:
        print(f"REFUSED: {exc}", file=sys.stderr)
        return 2
    print(json.dumps(result, indent=2, sort_keys=True))
    return 0


def _run_config(args: argparse.Namespace, out: Path) -> runner.RunConfig:
    env = fingerprint.collect(str(REPO), args.machine, [], light=True)
    return runner.RunConfig(
        repo_root=REPO,
        out_dir=out,
        machine=args.machine,
        allow_drm=args.allow_drm,
        allow_production=args.allow_production,
        allow_system_binary=args.allow_system_binary,
        allow_dirty_binary=args.allow_dirty_binary,
        binary_override=Path(args.binary).absolute() if args.binary else None,
        binary_commit=args.binary_commit,
        cleanup=args.cleanup,
        environment=env,
    )


def _out_dir(args: argparse.Namespace) -> Path:
    if args.out:
        return Path(args.out)
    return Path(tempfile.mkdtemp(prefix="loom-validation-report-"))


def cmd_run(args: argparse.Namespace) -> int:
    case = cases.load_case(Path(args.case))
    data = load_manifest()
    ids = {feature.get("id") for feature in data.get("features", [])}
    if case["feature"] not in ids:
        print(f"ERROR {case['id']}: feature {case['feature']!r} is not in features.toml", file=sys.stderr)
        return 2
    out = _out_dir(args)
    result = runner.run_case(case, _run_config(args, out))
    print(json.dumps(result, indent=2, sort_keys=True))
    print(f"report: {out}", file=sys.stderr)
    if result["status"] in ("passed", "skipped"):
        return 0
    return 1


def cmd_run_suite(args: argparse.Namespace) -> int:
    suite = Path(args.case_dir)
    loaded = cases.load_suite(suite)
    data = load_manifest()
    ids = {feature.get("id") for feature in data.get("features", [])}
    unknown = sorted({case["feature"] for case in loaded if case["feature"] not in ids})
    if unknown:
        print(f"ERROR unknown feature ids in cases: {unknown}", file=sys.stderr)
        return 2
    out = _out_dir(args)
    results = runner.run_suite(loaded, _run_config(args, out))
    print(f"report: {out}", file=sys.stderr)
    return 0 if all(result["status"] in ("passed", "skipped") for result in results) else 1


def cmd_list(args: argparse.Namespace) -> int:
    data = load_manifest()
    for feature in data.get("features", []):
        print(f"{feature.get('id'):44} {feature.get('status'):32} {feature.get('name')}")
    return 0


def cmd_schema_check(args: argparse.Namespace) -> int:
    payload = json.loads(Path(args.result).read_text())
    if isinstance(payload, list):
        errors = report.validate_results(payload)
        count = len(payload)
    else:
        errors = report.validate_result(payload)
        count = 1
    if errors:
        for error in errors:
            print(f"ERROR {error}", file=sys.stderr)
        return 1
    print(f"schema: ok ({count} result{'s' if count != 1 else ''})")
    return 0


def build_parser() -> argparse.ArgumentParser:
    parser = argparse.ArgumentParser(description=__doc__)
    sub = parser.add_subparsers(dest="command", required=True)

    p = sub.add_parser("manifest", help="parse and validate features.toml")
    p.set_defaults(func=cmd_manifest)

    p = sub.add_parser("fingerprint", help="record a machine fingerprint")
    p.add_argument("--repo", default=str(REPO))
    p.add_argument("--machine", default="A")
    p.add_argument("--binary", action="append", default=[])
    p.add_argument("--light", action="store_true")
    p.add_argument("--out")
    p.set_defaults(func=cmd_fingerprint)

    p = sub.add_parser("verify-binary", help="verify the exact test binary")
    p.add_argument("--binary", required=True)
    p.add_argument("--identity", choices=guards.IDENTITIES)
    p.add_argument("--expect-commit")
    p.add_argument("--profile", choices=("debug", "release", "unknown"))
    p.add_argument("--allow-system", action="store_true")
    p.add_argument("--allow-dirty", action="store_true")
    p.add_argument("--features", nargs="*", default=[])
    p.set_defaults(func=cmd_verify_binary)

    p = sub.add_parser("run", help="run one case")
    p.add_argument("--case", required=True)
    p.add_argument("--out")
    p.add_argument("--machine", default="A")
    p.add_argument("--allow-drm", action="store_true")
    p.add_argument("--allow-production", action="store_true")
    p.add_argument("--allow-system-binary", action="store_true")
    p.add_argument("--allow-dirty-binary", action="store_true")
    p.add_argument("--binary", help="verified test binary; overrides each case's binary path")
    p.add_argument("--binary-commit", help="expected binary commit; defaults to case or git HEAD")
    p.add_argument("--cleanup", action="store_true")
    p.set_defaults(func=cmd_run)

    p = sub.add_parser("run-suite", help="run a directory of cases")
    p.add_argument("--case-dir", required=True)
    p.add_argument("--out")
    p.add_argument("--machine", default="A")
    p.add_argument("--allow-drm", action="store_true")
    p.add_argument("--allow-production", action="store_true")
    p.add_argument("--allow-system-binary", action="store_true")
    p.add_argument("--allow-dirty-binary", action="store_true")
    p.add_argument("--binary", help="verified test binary; overrides each case's binary path")
    p.add_argument("--binary-commit", help="expected binary commit; defaults to case or git HEAD")
    p.add_argument("--cleanup", action="store_true")
    p.set_defaults(func=cmd_run_suite)

    p = sub.add_parser("list", help="list manifest features")
    p.set_defaults(func=cmd_list)

    p = sub.add_parser("schema-check", help="validate one result JSON")
    p.add_argument("result")
    p.set_defaults(func=cmd_schema_check)

    return parser


def main(argv: list[str] | None = None) -> int:
    parser = build_parser()
    args = parser.parse_args(argv)
    return args.func(args)


if __name__ == "__main__":
    raise SystemExit(main())
