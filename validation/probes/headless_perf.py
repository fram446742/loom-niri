#!/usr/bin/env python3
"""Collect a small headless performance/stress baseline from real Loom.

This is not a physical-display frame-timing claim. It records startup, client
scaling, compositor RSS and CPU while five real foot windows are open, with
per-window client processes tracked by the shared session probe.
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

from validation.probes.headless_session import Session, basic_config, write_config, check


def proc_stat(pid: int) -> tuple[int, int, int]:
    text = Path(f"/proc/{pid}/stat").read_text().split()
    # fields 14/15 are utime/stime after comm in parentheses
    return int(text[13]), int(text[14]), int(text[23])


def rss_kib(pid: int) -> int:
    for line in Path(f"/proc/{pid}/status").read_text().splitlines():
        if line.startswith("VmRSS:"):
            return int(line.split()[1])
    return 0


def main(argv: list[str] | None = None) -> int:
    parser = argparse.ArgumentParser()
    parser.add_argument("--binary", default=os.environ.get("LOOM_TEST_BINARY"))
    parser.add_argument("--work", default=os.environ.get("TMPDIR"))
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
    started = time.monotonic()
    session = Session(binary, config, work)
    session.start()
    startup_s = time.monotonic() - started
    try:
        for i in range(5):
            session.launch(f"perf-{i}")
        windows = session.wait_windows(5)
        pid = session.proc.pid
        u0, s0, _ = proc_stat(pid)
        rss0 = rss_kib(pid)
        time.sleep(2.0)
        u1, s1, _ = proc_stat(pid)
        rss1 = rss_kib(pid)
        hz = os.sysconf("SC_CLK_TCK")
        cpu_percent = (u1 + s1 - u0 - s0) / hz / 2.0 * 100.0
        session.ipc("action", "close-window", json_output=False)
        session.wait_windows(4)
        return_data = {
            "status": "passed",
            "binary_sha256": digest,
            "startup_seconds": round(startup_s, 3),
            "window_count": len(windows),
            "rss_kib_after_5_windows": rss1,
            "rss_delta_kib_over_2s": rss1 - rss0,
            "cpu_percent_2s_idle": round(cpu_percent, 3),
            "windows_after_close": len(session.windows()),
            "note": "Headless baseline only; no physical frame intervals or presentation latency.",
        }
        print(json.dumps(return_data, indent=2, sort_keys=True))
        return 0
    finally:
        session.stop()


if __name__ == "__main__":
    raise SystemExit(main())
