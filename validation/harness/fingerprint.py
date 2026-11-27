#!/usr/bin/env python3
"""Record a reproducible machine fingerprint.

This file is deliberately standalone (stdlib only) so it can be piped over SSH
and run on Machine B without installing the validation tree there.

It only reads system files and runs read-only commands. It never starts a
compositor, changes a device or writes outside --out.
"""

from __future__ import annotations

import argparse
import hashlib
import json
import os
import platform
import re
import shutil
import subprocess
import sys
from datetime import datetime, timezone
from pathlib import Path

SESSION_KEYS = (
    "XDG_SESSION_TYPE",
    "XDG_SESSION_DESKTOP",
    "XDG_CURRENT_DESKTOP",
    "WAYLAND_DISPLAY",
    "NIRI_SOCKET",
    "LOOM_NIRI_SOCKET",
)


def run(args: list[str], timeout: int = 15) -> dict:
    try:
        proc = subprocess.run(
            args,
            capture_output=True,
            text=True,
            timeout=timeout,
            check=False,
        )
        return {
            "command": args,
            "returncode": proc.returncode,
            "stdout": proc.stdout.strip(),
            "stderr": proc.stderr.strip(),
        }
    except (OSError, subprocess.TimeoutExpired) as exc:
        return {"command": args, "returncode": None, "stdout": "", "stderr": str(exc)}


def read_text(path: str) -> str | None:
    try:
        return Path(path).read_text(errors="replace").strip()
    except OSError:
        return None


def sha256_bytes(data: bytes) -> str:
    return hashlib.sha256(data).hexdigest()


def parse_edid(path: Path) -> dict:
    result = {
        "path": str(path),
        "sha256": None,
        "bytes": None,
        "hdr_static_metadata": False,
        "colorimetry": False,
        "cta861": False,
    }
    try:
        data = path.read_bytes()
    except OSError as exc:
        result["error"] = str(exc)
        return result
    result["bytes"] = len(data)
    result["sha256"] = sha256_bytes(data)
    for offset in range(0, len(data) - 127, 128):
        block = data[offset : offset + 128]
        if block[0] != 0x02:
            continue
        result["cta861"] = True
        payload = block[4:127]
        pos = 0
        while pos < len(payload):
            header = payload[pos]
            length = header & 0x1F
            tag = header >> 5
            if length == 0 or pos + 1 + length > len(payload):
                break
            if tag == 7:
                extended = payload[pos + 1]
                if extended == 5:
                    result["colorimetry"] = True
                elif extended == 6:
                    result["hdr_static_metadata"] = True
            pos += 1 + length
    return result


def collect_drm() -> dict:
    cards = []
    for card in sorted(Path("/sys/class/drm").glob("card[0-9]")):
        try:
            cards.append(
                {
                    "name": card.name,
                    "vendor": read_text(str(card / "device" / "vendor")),
                    "device": read_text(str(card / "device" / "device")),
                    "driver": Path(os.path.realpath(card / "device" / "driver")).name,
                }
            )
        except OSError:
            cards.append({"name": card.name})
    render_nodes = []
    for node in sorted(Path("/sys/class/drm").glob("renderD*")):
        try:
            render_nodes.append(
                {"name": node.name, "device": Path(os.path.realpath(node / "device")).name}
            )
        except OSError:
            render_nodes.append({"name": node.name})
    connectors = []
    for connector in sorted(Path("/sys/class/drm").glob("card*-*")):
        if not (connector / "status").exists():
            continue
        entry = {
            "name": connector.name,
            "status": read_text(str(connector / "status")),
            "enabled": read_text(str(connector / "enabled")),
            "edid": parse_edid(connector / "edid") if (connector / "edid").exists() else None,
        }
        connectors.append(entry)
    return {"cards": cards, "render_nodes": render_nodes, "connectors": connectors}


def collect_gpus() -> dict:
    lspci = shutil.which("lspci")
    gpus = []
    if lspci:
        out = run([lspci, "-nn"])
        for line in out["stdout"].splitlines():
            if re.search(r"(VGA compatible|3D controller|Display controller)", line, re.I):
                gpus.append(line.strip())
    nvidia = None
    if shutil.which("nvidia-smi"):
        nvidia = run(
            [
                "nvidia-smi",
                "--query-gpu=name,driver_version,memory.total,pstate",
                "--format=csv,noheader",
            ]
        )
    return {
        "lspci": gpus,
        "nvidia_smi": nvidia,
        "vulkan_devices": collect_vulkan_devices(),
    }


def collect_vulkan_devices() -> list[dict]:
    binary = shutil.which("vulkaninfo")
    if not binary:
        return []
    out = run([binary, "--summary"], timeout=30)
    devices = []
    current = None
    for line in out["stdout"].splitlines():
        stripped = line.strip()
        if re.fullmatch(r"GPU\d+:", stripped):
            if current is not None:
                devices.append(current)
            current = {"index": stripped[:-1]}
            continue
        if current is None or "=" not in stripped:
            continue
        key, value = stripped.split("=", 1)
        key = key.strip()
        if key in {"deviceName", "driverName", "driverInfo", "vendorID", "deviceID", "driverID"}:
            current[key] = value.strip()
    if current is not None:
        devices.append(current)
    return devices


def collect_packages() -> dict:
    pacman = shutil.which("pacman")
    names = [
        "mesa",
        "vulkan-radeon",
        "vulkan-intel",
        "nvidia-utils",
        "libdrm",
        "wayland",
        "gtk4",
        "libadwaita",
        "pipewire",
    ]
    packages = {}
    if pacman:
        out = run([pacman, "-Q", *names])
        for line in out["stdout"].splitlines():
            parts = line.split(maxsplit=1)
            if len(parts) == 2:
                packages[parts[0]] = parts[1]
    return packages


def collect_loom_packages() -> dict:
    pacman = shutil.which("pacman")
    packages = {}
    if pacman:
        out = run([pacman, "-Q"])
        for line in out["stdout"].splitlines():
            parts = line.split(maxsplit=1)
            if len(parts) == 2 and parts[0].startswith(("loom-", "niri")):
                packages[parts[0]] = parts[1]
    return packages


def collect_binaries(paths: list[str]) -> list[dict]:
    binaries = []
    for raw in paths:
        path = Path(raw).expanduser()
        entry = {"path": str(path), "exists": path.exists()}
        if path.exists() and path.is_file():
            try:
                data = path.read_bytes()
                entry["sha256"] = sha256_bytes(data)
                entry["size"] = len(data)
            except OSError as exc:
                entry["error"] = str(exc)
            out = run([str(path), "--version"])
            entry["version_returncode"] = out["returncode"]
            entry["version"] = (out["stdout"] + "\n" + out["stderr"]).strip()
        binaries.append(entry)
    return binaries


def collect(repo: str, machine: str, binaries: list[str], light: bool) -> dict:
    cpu_model = None
    cpu_count = os.cpu_count()
    if shutil.which("lscpu"):
        out = run(["lscpu"])
        for line in out["stdout"].splitlines():
            if line.startswith("Model name:"):
                cpu_model = line.split(":", 1)[1].strip()
    git = {
        "repo": str(Path(repo).resolve()),
        "head": run(["git", "-C", repo, "rev-parse", "HEAD"]),
        "branch": run(["git", "-C", repo, "rev-parse", "--abbrev-ref", "HEAD"]),
        "status": run(["git", "-C", repo, "status", "--porcelain"]),
    }
    fingerprint = {
        "schema_version": 1,
        "machine": machine,
        "generated_at": datetime.now(timezone.utc).isoformat(),
        "hostname": platform.node(),
        "os": {
            "name": read_text("/etc/os-release"),
            "platform": platform.platform(),
        },
        "kernel": {
            "release": platform.release(),
            "version": platform.version(),
            "uname": " ".join(platform.uname()),
        },
        "cpu": {"model": cpu_model, "count": cpu_count},
        "gpus": collect_gpus() if not light else {"lspci": [], "nvidia_smi": None, "vulkan_devices": []},
        "drm": collect_drm(),
        "packages": {} if light else collect_packages(),
        "loom_packages": {} if light else collect_loom_packages(),
        "rust": {
            "rustc": run(["rustc", "-V"]),
            "cargo": run(["cargo", "-V"]),
        },
        "git": {
            "head": git["head"]["stdout"] or None,
            "branch": git["branch"]["stdout"] or None,
            "dirty_count": len([line for line in git["status"]["stdout"].splitlines() if line.strip()]),
            "error": git["head"]["stderr"] or None,
        },
        "session": {key: os.environ.get(key) for key in SESSION_KEYS},
        "binaries": collect_binaries(binaries),
    }
    return fingerprint


def main(argv: list[str] | None = None) -> int:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--repo", default=".", help="repository to fingerprint")
    parser.add_argument("--machine", default=platform.node(), help="machine label, e.g. A or B")
    parser.add_argument("--binary", action="append", default=[], help="binary path to hash/version")
    parser.add_argument("--light", action="store_true", help="skip expensive probes")
    parser.add_argument("--out", help="write JSON here instead of stdout")
    args = parser.parse_args(argv)

    data = collect(args.repo, args.machine, args.binary, args.light)
    encoded = json.dumps(data, indent=2, sort_keys=True) + "\n"
    if args.out:
        out = Path(args.out)
        out.parent.mkdir(parents=True, exist_ok=True)
        out.write_text(encoded)
    else:
        sys.stdout.write(encoded)
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
