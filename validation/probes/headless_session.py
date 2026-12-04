#!/usr/bin/env python3
"""Drive a real Loom headless compositor and assert observable IPC state.

This is a probe, not a mock: the compositor is the verified Loom binary, the
clients are real Wayland clients (foot), and observations come from the public
IPC socket and agent capture.
"""

from __future__ import annotations

import argparse
import hashlib
import json
import os
import re
import shutil
import signal
import subprocess
import sys
import tempfile
import time
from pathlib import Path


class ProbeError(RuntimeError):
    pass


def check(condition: bool, message: str) -> None:
    if not condition:
        raise ProbeError(message)


def wait_until(fn, timeout: float = 15.0, interval: float = 0.1):
    deadline = time.monotonic() + timeout
    last = None
    while time.monotonic() < deadline:
        try:
            value = fn()
            if value:
                return value
        except Exception as exc:  # polling is expected to race startup
            last = exc
        time.sleep(interval)
    raise ProbeError(f"timed out after {timeout}s" + (f": {last}" if last else ""))


class Session:
    def __init__(self, binary: Path, config: Path, work: Path):
        self.binary = binary
        self.config = config
        self.work = work
        self.log = work / "compositor.log"
        self.proc: subprocess.Popen | None = None
        self.clients: list[subprocess.Popen] = []
        self.env = self._base_env()

    def _base_env(self) -> dict[str, str]:
        env = dict(os.environ)
        env.update(
            {
                "HOME": str(self.work / "home"),
                "XDG_CONFIG_HOME": str(self.work / "config"),
                "XDG_CACHE_HOME": str(self.work / "cache"),
                "XDG_DATA_HOME": str(self.work / "data"),
                "XDG_STATE_HOME": str(self.work / "state"),
                "XDG_RUNTIME_DIR": str(self.work / "run"),
                "TMPDIR": str(self.work / "tmp"),
                "NIRI_BACKEND": "headless",
            }
        )
        for d in ("home", "config", "cache", "data", "state", "run", "tmp"):
            (self.work / d).mkdir(parents=True, exist_ok=True)
        # Never inherit a production socket or display.
        for key in ("NIRI_SOCKET", "LOOM_NIRI_SOCKET", "WAYLAND_DISPLAY", "DISPLAY", "DBUS_SESSION_BUS_ADDRESS"):
            env.pop(key, None)
        return env

    def start(self) -> None:
        handle = self.log.open("wb")
        self.proc = subprocess.Popen(
            [str(self.binary), "--config", str(self.config)],
            env=self.env,
            stdout=handle,
            stderr=subprocess.STDOUT,
            start_new_session=True,
        )
        self._log_handle = handle
        wait_until(
            lambda: any(
                p.name.startswith(("loom-niri.", "niri.")) and p.suffix == ".sock"
                for p in (self.work / "run").iterdir()
            ),
            20,
        )
        self.socket_path = next(
            p
            for p in (self.work / "run").iterdir()
            if p.name.startswith(("loom-niri.", "niri.")) and p.suffix == ".sock"
        )
        self.env["LOOM_NIRI_SOCKET"] = str(self.socket_path)
        self.env["NIRI_SOCKET"] = str(self.socket_path)
        wait_until(lambda: self.outputs(), 20)

    def _log_text(self) -> str:
        try:
            return self.log.read_text(errors="replace")
        except FileNotFoundError:
            return ""

    @property
    def wayland_display(self) -> str:
        m = re.search(r"listening on Wayland socket: (wayland-\S+)", self._log_text())
        if m:
            return m.group(1)
        for entry in (self.work / "run").iterdir():
            name = entry.name
            if name.startswith("wayland-") and not name.endswith((".lock", "-agent")) and entry.is_socket():
                return name
        raise ProbeError("Wayland socket not found")

    def client_env(self) -> dict[str, str]:
        env = dict(self.env)
        env["WAYLAND_DISPLAY"] = self.wayland_display
        return env

    def ipc(self, *args: str, json_output: bool = True, timeout: float = 20):
        cmd = [str(self.binary), "msg"] + (["--json"] if json_output else []) + list(args)
        proc = subprocess.run(cmd, env=self.env, capture_output=True, text=True, timeout=timeout)
        if proc.returncode != 0:
            raise ProbeError(f"IPC {' '.join(args)} failed ({proc.returncode}): {proc.stderr.strip()}")
        output = proc.stdout.strip()
        if json_output:
            if not output:
                raise ProbeError(f"IPC {' '.join(args)} returned no JSON")
            return json.loads(output)
        return output

    def outputs(self):
        return self.ipc("outputs")

    def workspaces(self):
        return self.ipc("workspaces")

    def windows(self):
        return self.ipc("windows")

    def focused_window(self):
        return self.ipc("focused-window")

    def wait_windows(self, count: int, timeout: float = 15.0):
        return wait_until(lambda: (w if len(w := self.windows()) == count else None), timeout)

    def wait_title(self, title: str, timeout: float = 15.0):
        return wait_until(
            lambda: next((w for w in self.windows() if w.get("title") == title), None), timeout
        )

    def launch(self, title: str, command: list[str] | None = None) -> dict:
        cmd = command or ["foot", "-T", title, "-e", "sh", "-c", "sleep 120"]
        proc = subprocess.Popen(cmd, env=self.client_env(), stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
        self.clients.append(proc)
        window = self.wait_title(title)
        return window

    def screenshot(self, path: Path, window_id: int | None = None) -> None:
        args = ["action", "screenshot-window" if window_id is not None else "screenshot-screen"]
        if window_id is not None:
            args += ["--id", str(window_id)]
        args += ["--path", str(path)]
        self.ipc(*args, json_output=False)
        wait_until(lambda: path.exists() and path.stat().st_size > 0, 10)
        check(path.read_bytes().startswith(b"\x89PNG\r\n\x1a\n"), "screenshot is not PNG")

    def agent(self, *args: str, timeout: float = 30):
        cmd = [str(self.binary), "msg", "agent", *args]
        proc = subprocess.run(cmd, env=self.env, capture_output=True, text=True, timeout=timeout)
        if proc.returncode != 0:
            raise ProbeError(f"agent {' '.join(args)} failed ({proc.returncode}): {proc.stderr.strip()}")
        return proc.stdout.strip()

    def stop(self) -> None:
        for client in self.clients:
            try:
                client.terminate()
            except ProcessLookupError:
                pass
        for client in self.clients:
            try:
                client.wait(timeout=3)
            except subprocess.TimeoutExpired:
                client.kill()
        if self.proc is not None and self.proc.poll() is None:
            try:
                os.killpg(self.proc.pid, signal.SIGTERM)
            except ProcessLookupError:
                pass
            try:
                self.proc.wait(timeout=5)
            except subprocess.TimeoutExpired:
                os.killpg(self.proc.pid, signal.SIGKILL)
                self.proc.wait(timeout=5)
        if getattr(self, "_log_handle", None):
            self._log_handle.close()

    def __enter__(self):
        self.start()
        return self

    def __exit__(self, *exc):
        self.stop()


def verify_binary(binary: Path) -> dict:
    check(binary.is_file(), f"binary missing: {binary}")
    digest = hashlib.sha256(binary.read_bytes()).hexdigest()
    expected = os.environ.get("LOOM_TEST_BINARY_SHA256")
    if expected:
        check(digest == expected, f"binary hash {digest} != recorded {expected}")
    version = subprocess.run([str(binary), "--version"], capture_output=True, text=True, check=True).stdout.strip()
    commit = os.environ.get("LOOM_TEST_BINARY_COMMIT")
    if commit:
        check(f"({commit}" in version or f"({commit[:7]}" in version, f"binary version {version} does not contain commit {commit}")
    return {"path": str(binary), "sha256": digest, "version": version}


def write_config(work: Path, text: str) -> Path:
    path = work / "config.kdl"
    path.write_text(text)
    return path


def basic_config() -> str:
    return '''
input { keyboard { xkb { layout "us" } } }
layout { gaps 16 }
'''


def scenario_layout(binary: Path, work: Path) -> dict:
    config = write_config(work, basic_config())
    observations = {}
    with Session(binary, config, work) as s:
        outputs = s.outputs()
        check("HEADLESS-1" in outputs, f"missing default output: {list(outputs)}")
        mode = outputs["HEADLESS-1"]["modes"][0]
        check(mode["width"] == 1920 and mode["height"] == 1080, f"unexpected mode: {mode}")
        ws = s.workspaces()
        check(len(ws) >= 1 and ws[0]["is_focused"], f"unexpected workspaces: {ws}")
        observations["outputs"] = outputs
        observations["workspaces_initial"] = ws

        a = s.launch("loom-a")
        b = s.launch("loom-b")
        check(a["app_id"] == "foot" and b["app_id"] == "foot", f"unexpected clients: {a}, {b}")
        windows = s.wait_windows(2)
        check(b["id"] in [w["id"] for w in windows], "launched window missing")
        check(any(w["active_window_id"] == b["id"] for w in s.workspaces()), "window not active")

        s.ipc("action", "focus-column-left", json_output=False)
        focused = wait_until(
            lambda: (focused if (focused := s.focused_window())["title"] == "loom-a" else None),
            10,
        )
        check(focused["title"] == "loom-a", f"focus-column-left selected {focused['title']}")

        s.ipc("action", "toggle-window-floating", json_output=False)
        floating = wait_until(lambda: next((w for w in s.windows() if w["id"] == a["id"] and w["is_floating"]), None), 10)
        check(floating["is_floating"], "toggle-window-floating did not make the window floating")

        s.ipc("action", "minimize-window", json_output=False)
        minimized = wait_until(lambda: next((w for w in s.windows() if w["id"] == a["id"] and w["is_minimized"]), None), 10)
        check(minimized["is_minimized"], "minimize-window did not minimize")
        s.ipc("action", "unminimize-window", json_output=False)
        wait_until(lambda: next((w for w in s.windows() if w["id"] == a["id"] and not w["is_minimized"]), None), 10)

        s.ipc("create-virtual-output", "--name", "PROBE-1", "--width", "800", "--height", "600", json_output=False)
        waited = wait_until(lambda: s.outputs().get("PROBE-1"), 10)
        check(waited["modes"][0]["width"] == 800, f"virtual output mode: {waited}")
        s.ipc("remove-virtual-output", "PROBE-1", json_output=False)
        wait_until(lambda: "PROBE-1" not in s.outputs(), 10)

        s.ipc("action", "close-window", json_output=False)
        s.wait_windows(1)
        observations["windows_final"] = s.windows()
        observations["workspaces_final"] = s.workspaces()
        observations["version"] = s.ipc("version", json_output=False)
        observations["capabilities"] = s.ipc("capabilities")
    return observations


def scenario_agent(binary: Path, work: Path) -> dict:
    marker = work / "agent-marker.txt"
    config = write_config(work, basic_config())
    observations = {}
    with Session(binary, config, work) as s:
        command = [
            "foot", "-T", "agent-probe", "-e", "sh", "-c",
            f'read line; printf "%s" "$line" > "{marker}"; sleep 60',
        ]
        out = s.agent("launch", "--", *command)
        window = wait_until(lambda: next((w for w in s.windows() if w.get("is_agent")), None), 20)
        check(window["title"] == "agent-probe", f"agent window: {window}")
        s.agent("type", "--id", str(window["id"]), "hello-loom")
        s.agent("key", "--id", str(window["id"]), "Return")
        content = wait_until(lambda: marker.read_text() if marker.exists() else None, 15)
        check(content == "hello-loom", f"agent typed {content!r}")
        png = work / "agent-capture.png"
        s.agent("capture", "--id", str(window["id"]), "--path", str(png))
        check(png.exists() and png.read_bytes().startswith(b"\x89PNG\r\n\x1a\n"), "agent capture is not PNG")
        observations.update(
            {
                "launch": out,
                "window": window,
                "marker": content,
                "capture_sha256": hashlib.sha256(png.read_bytes()).hexdigest(),
                "info": s.agent("info", "--id", str(window["id"])),
            }
        )
        s.ipc("action", "close-window", json_output=False)
    return observations


def scenario_shader(binary: Path, work: Path) -> dict:
    shader = work / "probe.frag"
    shader.write_text("vec4 global_color(vec3 c) { return vec4(0.0, 0.0, 1.0, 1.0); }\n")
    config = write_config(
        work,
        '''
input { keyboard { xkb { layout "us" } } }
layout { gaps 16 }
window-rule {
    match app-id="foot"
    shader { path "probe.frag" }
}
''',
    )
    observations = {}
    with Session(binary, config, work) as s:
        window = s.launch("shader-probe")
        png1 = work / "shader-before.png"
        s.screenshot(png1)
        before = hashlib.sha256(png1.read_bytes()).hexdigest()
        time.sleep(0.3)
        shader.write_text("vec4 global_color(vec3 c) { return vec4(1.0, 0.0, 0.0, 1.0); }\n")
        # The config watcher also watches resolved .frag paths; poll until the
        # captured window changes instead of assuming a fixed reload delay.
        png2 = work / "shader-after.png"
        changed = wait_until(
            lambda: (
                s.screenshot(png2),
                hashlib.sha256(png2.read_bytes()).hexdigest() != before,
            )[1],
            20,
        )
        check(changed, "shader reload did not change the captured window")
        observations.update(
            {
                "window_id": window["id"],
                "before_sha256": before,
                "after_sha256": hashlib.sha256(png2.read_bytes()).hexdigest(),
                "config_sha256": hashlib.sha256(config.read_bytes()).hexdigest(),
                "shader_sha256": hashlib.sha256(shader.read_bytes()).hexdigest(),
            }
        )
        s.ipc("action", "close-window", json_output=False)
    return observations



def scenario_virtual(binary: Path, work: Path) -> dict:
    config = write_config(work, basic_config())
    observations = {}
    with Session(binary, config, work) as s:
        initial = s.outputs()
        check("PROBE-V" not in initial, "virtual output already exists")
        s.ipc("create-virtual-output", "--name", "PROBE-V", "--width", "800", "--height", "600", json_output=False)
        output = wait_until(lambda: s.outputs().get("PROBE-V"), 10)
        check(output["modes"][0]["width"] == 800 and output["modes"][0]["height"] == 600, f"mode: {output['modes']}")
        check(output["logical"]["width"] == 800 and output["logical"]["height"] == 600, f"logical: {output['logical']}")
        s.ipc("action", "focus-monitor-right", json_output=False)
        focused_right = wait_until(
            lambda: next((w for w in s.workspaces() if w["is_focused"] and w["output"] == "PROBE-V"), None),
            10,
        )
        check(focused_right is not None, "focus-monitor-right did not focus PROBE-V")
        s.ipc("action", "focus-monitor-left", json_output=False)
        wait_until(lambda: next((w for w in s.workspaces() if w["is_focused"] and w["output"] == "HEADLESS-1"), None), 10)
        s.ipc("remove-virtual-output", "PROBE-V", json_output=False)
        wait_until(lambda: "PROBE-V" not in s.outputs(), 10)
        observations.update({"initial_outputs": list(initial), "virtual": output, "focused_right": focused_right, "final_outputs": list(s.outputs())})
    return observations


def scenario_identity(binary: Path, work: Path) -> dict:
    config = write_config(work, basic_config())
    with Session(binary, config, work) as s:
        expected = "niri." if binary.name == "niri" else "loom-niri."
        check(s.socket_path.name.startswith(expected), f"socket {s.socket_path.name} lacks {expected}")
        version = s.ipc("version", json_output=False)
        outputs = s.outputs()
        check("HEADLESS-1" in outputs, f"missing output: {list(outputs)}")
        return {"socket": s.socket_path.name, "version": version, "outputs": list(outputs)}


def scenario_overview(binary: Path, work: Path) -> dict:
    config = write_config(work, basic_config())
    observations = {}
    with Session(binary, config, work) as s:
        s.launch("overview-a")
        s.launch("overview-b")
        s.wait_windows(2)
        before = s.ipc("overview-state")
        s.ipc("action", "open-overview", json_output=False)
        opened = wait_until(lambda: s.ipc("overview-state") if s.ipc("overview-state").get("is_open") else None, 10)
        check(opened.get("is_open") is True, f"overview did not open: {opened}")
        s.ipc("action", "close-overview", json_output=False)
        closed = wait_until(lambda: s.ipc("overview-state") if not s.ipc("overview-state").get("is_open") else None, 10)
        check(closed.get("is_open") is False, f"overview did not close: {closed}")
        base = work / "overview-base.png"
        s.screenshot(base)
        base_hash = hashlib.sha256(base.read_bytes()).hexdigest()
        s.ipc("action", "open-grid-overview", json_output=False)
        grid = work / "overview-grid.png"
        changed = wait_until(
            lambda: (
                s.screenshot(grid),
                hashlib.sha256(grid.read_bytes()).hexdigest() != base_hash,
            )[1],
            15,
        )
        check(changed, "grid overview did not change the rendered screen")
        s.ipc("action", "close-grid-overview", json_output=False)
        observations.update(
            {
                "before": before,
                "opened": opened,
                "grid_sha256": hashlib.sha256(grid.read_bytes()).hexdigest(),
                "base_sha256": base_hash,
                "windows": s.windows(),
            }
        )
    return observations


def scenario_sticky(binary: Path, work: Path) -> dict:
    config = write_config(work, basic_config())
    with Session(binary, config, work) as s:
        s.launch("sticky-a")
        s.launch("sticky-b")
        s.wait_windows(2)
        focused = s.focused_window()
        s.ipc("action", "toggle-window-sticky", json_output=False)
        sticky = wait_until(
            lambda: next((w for w in s.windows() if w["id"] == focused["id"] and w["is_sticky"]), None),
            10,
        )
        check(sticky is not None, "sticky toggle did not set is_sticky")
        s.ipc("action", "toggle-window-sticky", json_output=False)
        wait_until(lambda: not any(w.get("is_sticky") for w in s.windows()), 10)
        return {"focused": focused, "sticky": sticky, "windows": s.windows()}


def scenario_companion(binary: Path, work: Path) -> dict:
    companion_daemon = shutil.which("loom-companion-daemon")
    companion_cli = shutil.which("loom-companion")
    check(companion_daemon is not None, "loom-companion-daemon not on PATH")
    check(companion_cli is not None, "loom-companion not on PATH")
    config = write_config(work, basic_config())
    socket = work / "companion.sock"
    observations = {}
    with Session(binary, config, work) as s:
        s.launch("companion-probe")
        log = (work / "companion.log").open("wb")
        proc = subprocess.Popen(
            [companion_daemon, "--socket", str(socket)],
            env=s.env,
            stdout=log,
            stderr=subprocess.STDOUT,
        )
        try:
            wait_until(lambda: socket.exists(), 15)
            ctl = [companion_cli, "--socket", str(socket)]
            status = json.loads(subprocess.run(ctl + ["status"], env=s.env, capture_output=True, text=True, timeout=15).stdout)
            check(status["kind"] == "status", f"status: {status}")
            windows = json.loads(subprocess.run(ctl + ["call", "compositor", "windows"], env=s.env, capture_output=True, text=True, timeout=15).stdout)
            check(windows["kind"] == "value" and any(w["title"] == "companion-probe" for w in windows["value"]), "companion did not track the window")
            found = json.loads(subprocess.run(ctl + ["call", "windows", "find", '{"title":"companion-probe"}'], env=s.env, capture_output=True, text=True, timeout=15).stdout)
            check(found["value"]["count"] == 1, f"find: {found}")
            toggled = json.loads(subprocess.run(ctl + ["call", "windows", "toggle-sticky", "{}"], env=s.env, capture_output=True, text=True, timeout=15).stdout)
            check(toggled["value"]["sticky"] is True, f"toggle: {toggled}")
            check(any(w["is_sticky"] for w in s.windows()), "compositor did not apply sticky")
            observations.update(
                {
                    "status": status,
                    "windows": windows["value"],
                    "find": found["value"],
                    "toggle": toggled["value"],
                    "companion_daemon_sha256": hashlib.sha256(Path(companion_daemon).read_bytes()).hexdigest(),
                    "companion_cli_sha256": hashlib.sha256(Path(companion_cli).read_bytes()).hexdigest(),
                }
            )
        finally:
            proc.terminate()
            proc.wait(timeout=5)
            log.close()
    return observations


def scenario_tools(binary: Path, work: Path) -> dict:
    monitor = shutil.which("loom-monitor")
    session = shutil.which("loom-session")
    tui = shutil.which("loom-tui")
    check(monitor is not None, "loom-monitor not on PATH")
    check(session is not None, "loom-session not on PATH")
    check(tui is not None, "loom-tui not on PATH")
    config = write_config(work, basic_config())
    observations = {}
    with Session(binary, config, work) as s:
        s.launch("tools-probe")
        monitor_state = work / "monitor-state.json"
        menv = dict(s.env)
        menv["LOOM_MONITOR_STATE"] = str(monitor_state)

        def run_json(argv: list[str], env: dict[str, str]):
            proc = subprocess.run(argv, env=env, capture_output=True, text=True, timeout=20)
            check(proc.returncode == 0, f"{' '.join(argv)} failed: {proc.stderr.strip()}")
            return json.loads(proc.stdout)

        base = [monitor, "--socket", str(s.socket_path), "--state", str(monitor_state), "--json"]
        position = run_json(base + ["position"], menv)
        check(position["data"]["positions"][0]["width"] == 1920, f"position: {position}")
        saved = run_json(base + ["save", "phase3"], menv)
        check(saved["data"]["profile"]["version"] == 2, f"save: {saved}")
        shown = run_json(base + ["show", "phase3"], menv)
        check(shown["data"]["profile"] == saved["data"]["profile"], "monitor show differs from save")
        applied = run_json(base + ["apply", "phase3", "--dry-run"], menv)
        check(applied["data"]["actions"], f"dry-run had no actions: {applied}")

        senv = dict(s.env)
        senv["LOOM_SESSION_STATE"] = str(work / "session-state")
        session_base = [session, "--socket", str(s.socket_path)]
        captured = run_json(session_base + ["capture", "phase3"], senv)
        check(any(w["title"] == "tools-probe" for w in captured["windows"]), f"capture: {captured}")
        shown_session = run_json(session_base + ["show", "phase3"], senv)
        check(shown_session["windows"] == captured["windows"], "session show differs from capture")
        explained = run_json(session_base + ["explain", "phase3"], senv)
        check(explained["ok"] is True, f"explain: {explained}")
        tui_version = subprocess.run([tui, "--version"], capture_output=True, text=True, timeout=10)
        check(tui_version.returncode == 0 and "loom-tui" in tui_version.stdout, f"tui: {tui_version}")
        observations.update(
            {
                "position": position,
                "monitor_saved": saved,
                "monitor_applied_dry_run": applied,
                "session_captured": captured,
                "session_explained": explained,
                "tui_version": tui_version.stdout.strip(),
                "monitor_sha256": hashlib.sha256(Path(monitor).read_bytes()).hexdigest(),
                "session_sha256": hashlib.sha256(Path(session).read_bytes()).hexdigest(),
                "tui_sha256": hashlib.sha256(Path(tui).read_bytes()).hexdigest(),
            }
        )
    return observations


def scenario_hidden(binary: Path, work: Path) -> dict:
    config = write_config(
        work,
        """
input {
  keyboard {
    xkb {
      layout "us"
    }
  }
}
workspace "visible"
workspace "hidden" {
  hidden true
}
""",
    )
    with Session(binary, config, work) as s:
        normal = s.workspaces()
        all_ws = s.ipc("workspaces-with-hidden")
        hidden = [w for w in all_ws if w["is_hidden"]]
        check(len(normal) == 2 and all(not w["is_hidden"] for w in normal), f"normal: {normal}")
        check(len(hidden) == 1 and hidden[0]["name"] == "hidden", f"hidden: {hidden}")
        check(any(w["name"] == "visible" and w["is_focused"] for w in normal), f"visible: {normal}")
        return {"normal": normal, "all": all_ws, "hidden": hidden}


def scenario_input(binary: Path, work: Path) -> dict:
    config = write_config(
        work,
        """
input {
  keyboard {
    xkb {
      layout "us,de"
    }
  }
}
""",
    )
    with Session(binary, config, work) as s:
        layouts = s.ipc("keyboard-layouts")
        check(layouts["names"] == ["English (US)", "German"], f"layouts: {layouts}")
        check(layouts["current_idx"] == 0, f"current layout: {layouts}")
        caps = s.ipc("capabilities")
        check(caps.get("agent_seat") is True, f"agent seat unavailable: {caps}")
        return {"layouts": layouts, "capabilities": caps}


def scenario_sidepanels(binary: Path, work: Path) -> dict:
    side = shutil.which("loom-sidepanels")
    check(side is not None, "loom-sidepanels not on PATH")
    config = write_config(work, basic_config())
    with Session(binary, config, work) as s:
        init = subprocess.run([side, "--init"], env=s.env, capture_output=True, text=True, timeout=15)
        check(init.returncode == 0, f"sidepanels --init failed: {init.stderr.strip()}")
        check_run = subprocess.run([side, "--check"], env=s.env, capture_output=True, text=True, timeout=15)
        check(check_run.returncode == 0, f"sidepanels --check failed: {check_run.stderr.strip()}")
        parsed_config = json.loads(check_run.stdout)
        check(parsed_config.get("panels"), f"sidepanels config has no panels: {parsed_config}")
        log = (work / "sidepanels.log").open("wb")
        proc = subprocess.Popen([side], env=s.client_env(), stdout=log, stderr=subprocess.STDOUT)
        try:
            layer = wait_until(
                lambda: next((x for x in s.ipc("layers") if x.get("namespace") == "loom-sidepanels"), None),
                15,
            )
            check(layer["output"] == "HEADLESS-1", f"layer output: {layer}")
            check(layer["layer"] == "Top", f"layer kind: {layer}")
            png = work / "sidepanels.png"
            s.screenshot(png)
            return {
                "layer": layer,
                "init": init.stdout.strip(),
                "config": parsed_config,
                "capture_sha256": hashlib.sha256(png.read_bytes()).hexdigest(),
                "sidepanels_sha256": hashlib.sha256(Path(side).read_bytes()).hexdigest(),
            }
        finally:
            proc.terminate()
            proc.wait(timeout=5)
            log.close()


def scenario_picker(binary: Path, work: Path) -> dict:
    picker = shutil.which("loom-portal-picker")
    check(picker is not None, "loom-portal-picker not on PATH")
    config = write_config(work, basic_config())
    with Session(binary, config, work) as s:
        base = work / "picker-base.png"
        s.screenshot(base)
        base_hash = hashlib.sha256(base.read_bytes()).hexdigest()
        log = (work / "picker.log").open("wb")
        proc = subprocess.Popen([picker], env=s.client_env(), stdout=log, stderr=subprocess.STDOUT)
        try:
            layer = wait_until(
                lambda: next((x for x in s.ipc("layers") if x.get("namespace") == "loom-portal-picker"), None),
                15,
            )
            check(layer["layer"] == "Overlay", f"picker layer: {layer}")
            check(layer["keyboard_interactivity"] == "Exclusive", f"picker keyboard: {layer}")
            shot = work / "picker-overlay.png"
            changed = wait_until(
                lambda: (
                    s.screenshot(shot),
                    hashlib.sha256(shot.read_bytes()).hexdigest() != base_hash,
                )[1],
                10,
            )
            check(changed, "picker overlay did not change the rendered screen")
            return {
                "layer": layer,
                "base_sha256": base_hash,
                "overlay_sha256": hashlib.sha256(shot.read_bytes()).hexdigest(),
                "picker_sha256": hashlib.sha256(Path(picker).read_bytes()).hexdigest(),
            }
        finally:
            proc.terminate()
            proc.wait(timeout=5)
            log.close()


def scenario_animation(binary: Path, work: Path) -> dict:
    config = write_config(
        work,
        """
input {
  keyboard {
    xkb {
      layout "us"
    }
  }
}
animations {
  window-open {
    duration-ms 1000
    curve "ease-out-quad"
  }
}
""",
    )
    with Session(binary, config, work) as s:
        window = s.launch("animation-probe")
        first = work / "animation-first.png"
        s.screenshot(first)
        time.sleep(0.2)
        second = work / "animation-second.png"
        s.screenshot(second)
        h1 = hashlib.sha256(first.read_bytes()).hexdigest()
        h2 = hashlib.sha256(second.read_bytes()).hexdigest()
        check(h1 != h2, "window-open animation did not change the rendered frame")
        return {"window": window, "first_sha256": h1, "second_sha256": h2}


def scenario_maximize(binary: Path, work: Path) -> dict:
    config = write_config(
        work,
        """
input {
  keyboard {
    xkb {
      layout "us"
    }
  }
}
animations {
  window-resize {
    duration-ms 1000
    curve "ease-out-quad"
  }
}
""",
    )
    with Session(binary, config, work) as s:
        window = s.launch("maximize-probe")
        s.ipc("action", "maximize-column", json_output=False)
        time.sleep(0.05)
        first = work / "maximize-050.png"
        s.screenshot(first)
        time.sleep(0.25)
        second = work / "maximize-300.png"
        s.screenshot(second)
        h1 = hashlib.sha256(first.read_bytes()).hexdigest()
        h2 = hashlib.sha256(second.read_bytes()).hexdigest()
        check(h1 != h2, "maximize-column did not animate between 50 ms and 300 ms")
        return {"window": window, "first_sha256": h1, "second_sha256": h2, "animated": True}

SCENARIOS = {
    "layout": scenario_layout,
    "agent": scenario_agent,
    "shader": scenario_shader,
    "virtual": scenario_virtual,
    "identity": scenario_identity,
    "overview": scenario_overview,
    "sticky": scenario_sticky,
    "hidden": scenario_hidden,
    "input": scenario_input,
    "companion": scenario_companion,
    "tools": scenario_tools,
    "sidepanels": scenario_sidepanels,
    "picker": scenario_picker,
    "animation": scenario_animation,
    "maximize": scenario_maximize,
}


def main(argv: list[str] | None = None) -> int:
    parser = argparse.ArgumentParser()
    parser.add_argument("scenario", choices=sorted(SCENARIOS))
    parser.add_argument("--binary", default=os.environ.get("LOOM_TEST_BINARY"))
    parser.add_argument("--work", default=os.environ.get("TMPDIR"))
    args = parser.parse_args(argv)
    if not args.binary or not args.work:
        print("ERROR: --binary and --work (or LOOM_TEST_BINARY/TMPDIR) are required", file=sys.stderr)
        return 2
    binary = Path(args.binary).absolute()
    work = Path(args.work).resolve()
    check(work.is_dir(), f"work dir missing: {work}")
    try:
        identity = verify_binary(binary)
        observations = SCENARIOS[args.scenario](binary, work)
    except Exception as exc:
        print(f"PROBE FAILED: {type(exc).__name__}: {exc}", file=sys.stderr)
        log = work / "compositor.log"
        if log.exists():
            print("--- compositor log (tail) ---", file=sys.stderr)
            print("\n".join(log.read_text(errors="replace").splitlines()[-40:]), file=sys.stderr)
        return 1
    print(json.dumps({"status": "passed", "scenario": args.scenario, "binary": identity, "observations": observations}, indent=2, sort_keys=True))
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
