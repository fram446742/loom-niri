"""Safety guards for Loom validation runs.

Every guard raises GuardError. Callers must treat that as a refusal, never as a
soft warning. The module is deliberately dependency-free so it can run on either
machine and inside the smoke tests.
"""

from __future__ import annotations

import hashlib
import os
import re
import subprocess
from pathlib import Path

SYSTEM_PREFIXES = ("/usr/bin/", "/usr/local/bin/", "/bin/", "/sbin/", "/usr/sbin/")
IDENTITIES = ("niri", "loom-niri")
VERSION_RE = re.compile(r"\((?P<commit>[0-9a-fA-F]{7,40})(?P<dirty>-modified)?\)")


class GuardError(RuntimeError):
    """A test refused to run because a safety precondition was not met."""


def sha256_file(path: str | os.PathLike[str]) -> str:
    digest = hashlib.sha256()
    with open(path, "rb") as handle:
        for chunk in iter(lambda: handle.read(1024 * 1024), b""):
            digest.update(chunk)
    return digest.hexdigest()


def _run_version(binary: Path) -> str:
    try:
        proc = subprocess.run(
            [str(binary), "--version"],
            capture_output=True,
            text=True,
            timeout=20,
            check=False,
        )
    except (OSError, subprocess.TimeoutExpired) as exc:
        raise GuardError(f"cannot execute --version for {binary}: {exc}") from exc
    output = (proc.stdout or "") + (proc.stderr or "")
    if proc.returncode != 0:
        raise GuardError(
            f"{binary} --version exited {proc.returncode}: {output.strip()[:300]}"
        )
    return output.strip()


def verify_binary(
    binary: str,
    *,
    identity: str | None = None,
    expected_commit: str | None = None,
    expected_profile: str | None = None,
    allow_system: bool = False,
    allow_dirty: bool = False,
    features: list[str] | None = None,
) -> dict:
    """Verify the exact executable Loom/Niri binary a test is about to run.

    The executable identity is taken from the *invoked* path (argv[0] basename),
    because Loom selects its identity from argv[0]. A symlink named loom-niri
    pointing at niri is still the Loom identity.
    """
    invoked = Path(binary)
    if not invoked.is_absolute():
        invoked = invoked.resolve()
    if not invoked.exists():
        raise GuardError(f"binary does not exist: {invoked}")
    if not invoked.is_file():
        raise GuardError(f"binary is not a regular file: {invoked}")
    if not os.access(invoked, os.X_OK):
        raise GuardError(f"binary is not executable: {invoked}")

    resolved = invoked.resolve()
    invoked_name = invoked.name
    if identity is not None:
        if identity not in IDENTITIES:
            raise GuardError(f"unknown identity {identity!r}; expected one of {IDENTITIES}")
        if invoked_name != identity:
            raise GuardError(
                f"executable identity mismatch: invoked as {invoked_name!r}, "
                f"expected {identity!r}; argv[0] controls Loom's identity"
            )
    elif invoked_name not in IDENTITIES:
        raise GuardError(
            f"cannot determine executable identity from {invoked_name!r}; "
            f"expected one of {IDENTITIES}"
        )

    if not allow_system:
        for prefix in SYSTEM_PREFIXES:
            if str(invoked).startswith(prefix) or str(resolved).startswith(prefix):
                raise GuardError(
                    f"refusing system-installed binary {invoked} (resolved {resolved}); "
                    "point the test at a build from this tree or pass --allow-system"
                )

    version_output = _run_version(invoked)
    match = VERSION_RE.search(version_output)
    if match is None:
        raise GuardError(
            f"cannot find a commit in {invoked} --version output: {version_output[:300]}"
        )
    commit = match.group("commit").lower()
    dirty = bool(match.group("dirty"))

    if expected_commit:
        wanted = expected_commit.lower()
        if not (commit.startswith(wanted) or wanted.startswith(commit)):
            raise GuardError(
                f"binary commit {commit} does not match expected {wanted}"
            )
        if dirty and not allow_dirty:
            raise GuardError(
                f"binary reports dirty tree ({commit}-modified); "
                "refusing unless --allow-dirty is explicit"
            )

    profile = "unknown"
    if "/release/" in str(resolved):
        profile = "release"
    elif "/debug/" in str(resolved):
        profile = "debug"
    if expected_profile and profile != expected_profile:
        raise GuardError(
            f"binary profile {profile!r} does not match expected {expected_profile!r}"
        )

    return {
        "path": str(invoked),
        "realpath": str(resolved),
        "identity": invoked_name,
        "sha256": sha256_file(resolved),
        "version": version_output,
        "commit": commit,
        "dirty": dirty,
        "profile": profile,
        "features": list(features or []),
        "features_source": "declared" if features else "unknown",
    }


def _forbidden_config_roots() -> list[Path]:
    home = Path.home()
    roots = [home / ".config" / "niri", home / ".config" / "loom-niri"]
    return [root.resolve() for root in roots]


def assert_safe_config(
    path: str,
    *,
    allowed_roots: list[str | os.PathLike[str]] | None = None,
) -> Path:
    """Refuse a config that is a user configuration or outside approved roots."""
    candidate = Path(path)
    if not candidate.is_absolute():
        candidate = candidate.resolve()
    resolved = candidate.resolve()

    for root in _forbidden_config_roots():
        if resolved == root or root in resolved.parents:
            raise GuardError(
                f"refusing user configuration {resolved}; "
                "use an explicitly authored fixture under validation/fixtures"
            )

    if not candidate.exists():
        raise GuardError(f"config does not exist: {resolved}")
    if not candidate.is_file():
        raise GuardError(f"config is not a regular file: {resolved}")

    if allowed_roots:
        roots = [Path(root).resolve() for root in allowed_roots]
        if not any(resolved == root or root in resolved.parents for root in roots):
            raise GuardError(
                f"config {resolved} is outside the allowed roots: "
                + ", ".join(str(root) for root in roots)
            )
    return resolved


def assert_no_production_session(
    env: dict[str, str] | None = None,
    *,
    allow_production: bool = False,
) -> None:
    """Refuse to inherit a live desktop socket/runtime unless explicitly allowed."""
    if allow_production:
        return
    env = os.environ if env is None else env
    socket = env.get("NIRI_SOCKET") or env.get("LOOM_NIRI_SOCKET")
    if socket:
        resolved = str(Path(socket))
        if resolved.startswith("/run/user/"):
            raise GuardError(
                f"refusing production compositor socket {resolved}; "
                "use a private XDG_RUNTIME_DIR/socket or pass --allow-production"
            )
    runtime = env.get("XDG_RUNTIME_DIR", "")
    if runtime.startswith("/run/user/"):
        raise GuardError(
            f"refusing production XDG_RUNTIME_DIR {runtime}; "
            "set a private runtime directory for the test"
        )
    if env.get("WAYLAND_DISPLAY") and runtime.startswith("/run/user/"):
        raise GuardError(
            "refusing production Wayland display; use a private runtime directory"
        )


def assert_drm_allowed(requires_drm: bool, *, allow_drm: bool) -> None:
    if requires_drm and not allow_drm:
        raise GuardError(
            "this case requires DRM/KMS ownership; pass --allow-drm only after "
            "the user has authorized taking the physical display"
        )


def assert_temp_root(path: str | os.PathLike[str]) -> Path:
    """Confirm a temp path is one this harness created, before any cleanup."""
    resolved = Path(path).resolve()
    temp = Path(tempfile_root()).resolve()
    if temp not in resolved.parents:
        raise GuardError(f"refusing to clean {resolved}: not under {temp}")
    if not resolved.name.startswith("loom-validation-"):
        raise GuardError(
            f"refusing to clean {resolved}: basename does not start with loom-validation-"
        )
    if not (resolved / ".loom-validation-owner").is_file():
        raise GuardError(
            f"refusing to clean {resolved}: missing .loom-validation-owner marker"
        )
    return resolved


def tempfile_root() -> str:
    import tempfile

    return tempfile.gettempdir()
