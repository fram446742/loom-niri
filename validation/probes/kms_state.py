#!/usr/bin/env python3
"""Read-only KMS/EDID and (optional) Loom output state for Phase 4 evidence.

This probe never opens DRM, never sets a mode and never connects to a socket it
was not explicitly given. It is safe to run beside a live session.
"""

from __future__ import annotations

import argparse
import hashlib
import json
import os
import subprocess
import sys
from pathlib import Path

if __package__ in (None, ""):
    sys.path.insert(0, str(Path(__file__).resolve().parents[2]))

from validation.harness import fingerprint


def main(argv: list[str] | None = None) -> int:
    parser = argparse.ArgumentParser()
    parser.add_argument("--binary", help="Loom binary used to query a test session")
    parser.add_argument("--socket", help="explicit test NIRI_SOCKET/LOOM_NIRI_SOCKET")
    parser.add_argument("--out")
    args = parser.parse_args(argv)
    data = {
        "drm": fingerprint.collect_drm(),
        "gpus": fingerprint.collect_gpus(),
    }
    if args.socket:
        if not args.binary:
            parser.error("--socket requires --binary")
        env = dict(os.environ)
        env["NIRI_SOCKET"] = args.socket
        env["LOOM_NIRI_SOCKET"] = args.socket
        proc = subprocess.run(
            [args.binary, "msg", "--json", "outputs"],
            env=env,
            capture_output=True,
            text=True,
            timeout=20,
        )
        if proc.returncode != 0:
            print(f"output query failed: {proc.stderr.strip()}", file=sys.stderr)
            return 1
        data["outputs"] = json.loads(proc.stdout)
    encoded = json.dumps(data, indent=2, sort_keys=True) + "\n"
    if args.out:
        Path(args.out).write_text(encoded)
        print(args.out)
    else:
        sys.stdout.write(encoded)
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
