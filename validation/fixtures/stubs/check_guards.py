#!/usr/bin/env python3
"""Exercise a guard and print whether it refused. Used by smoke cases only."""
import sys
from pathlib import Path
from validation.harness import guards

mode = sys.argv[1]
try:
    if mode == "socket":
        guards.assert_no_production_session({"NIRI_SOCKET": "/run/user/1000/niri.xyz.sock"})
    elif mode == "config":
        guards.assert_safe_config(str(Path.home() / ".config" / "niri" / "config.kdl"))
    elif mode == "missing":
        guards.verify_binary("/nonexistent/niri", identity="niri")
    else:
        raise SystemExit(f"unknown mode {mode}")
except guards.GuardError as exc:
    print(f"refused: {exc}")
    raise SystemExit(0)
print("NOT REFUSED")
raise SystemExit(3)
