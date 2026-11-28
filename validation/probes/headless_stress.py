#!/usr/bin/env python3
"""Repeated real-client stress for the Loom headless compositor.

Opens and closes two batches of ten real foot clients, samples compositor RSS
and CPU, and verifies the compositor still answers IPC afterwards.
"""

from __future__ import annotations

import argparse
import hashlib
import json
import os
import sys
import time
from pathlib import Path

if __package__ in (None, ""):
    sys.path.insert(0, str(Path(__file__).resolve().parents[2]))

from validation.probes.headless_perf import proc_stat, rss_kib
from validation.probes.headless_session import Session, basic_config, write_config, check


def main(argv: list[str] | None = None) -> int:
    parser = argparse.ArgumentParser()
    parser.add_argument("--binary", default=os.environ.get("LOOM_TEST_BINARY"))
    parser.add_argument("--work", default=os.environ.get("TMPDIR"))
    parser.add_argument("--batches", type=int, default=2)
    parser.add_argument("--windows", type=int, default=10)
    args = parser.parse_args(argv)
    check(bool(args.binary and args.work), "--binary and --work are required")
    binary = Path(args.binary).absolute()
    work = Path(args.work).absolute()
    check(binary.is_file(), f"binary missing: {binary}")
    digest = hashlib.sha256(binary.read_bytes()).hexdigest()
    expected = os.environ.get("LOOM_TEST_BINARY_SHA256")
    if expected:
        check(digest == expected, f"binary hash {digest} != {expected}")
    config = write_config(work, basic_config())
    session = Session(binary, config, work)
    session.start()
    peak_rss = 0
    samples = []
    try:
        pid = session.proc.pid
        for batch in range(args.batches):
            for i in range(args.windows):
                session.launch(f"stress-{batch}-{i}")
            session.wait_windows(args.windows)
            u0, s0, _ = proc_stat(pid)
            rss0 = rss_kib(pid)
            time.sleep(1.0)
            u1, s1, _ = proc_stat(pid)
            rss1 = rss_kib(pid)
            peak_rss = max(peak_rss, rss0, rss1)
            hz = os.sysconf("SC_CLK_TCK")
            samples.append(
                {
                    "batch": batch,
                    "rss_kib": rss1,
                    "cpu_percent": round((u1 + s1 - u0 - s0) / hz * 100.0, 3),
                }
            )
            for _ in range(args.windows):
                session.ipc("action", "close-window", json_output=False)
            from validation.probes.headless_session import wait_until
            wait_until(lambda: not session.windows(), 15)
        # A final real client and IPC round-trip proves the event loop survived.
        session.launch("stress-final")
        final = session.windows()
        check(len(final) == 1, f"final windows: {final}")
        result = {
            "status": "passed",
            "binary_sha256": digest,
            "batches": args.batches,
            "windows_per_batch": args.windows,
            "peak_rss_kib": peak_rss,
            "samples": samples,
            "final_windows": len(final),
            "compositor_alive": True,
            "note": "Headless stress only; no physical display or presentation metrics.",
        }
        print(json.dumps(result, indent=2, sort_keys=True))
        return 0
    finally:
        session.stop()


if __name__ == "__main__":
    raise SystemExit(main())
