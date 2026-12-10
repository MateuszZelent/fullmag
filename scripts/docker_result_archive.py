"""Manage the optional WSL archive reader beside one Docker DEV group."""

from __future__ import annotations

import hashlib
from pathlib import Path
import re
import shutil
import subprocess
import sys

from docker_dev_defaults import DiscoveryError, configured_results_archive_root


def _unit(project: str) -> tuple[str, str]:
    if not re.fullmatch(r"fullmag-(?:master|worktree-[a-z0-9._-]+)", project):
        raise ValueError(f"Invalid Fullmag archive service project {project!r}")
    return f"fullmag-results-archive-{project}.service", f"Fullmag results archive ({project})"


def _systemctl(*args: str) -> subprocess.CompletedProcess[str]:
    return subprocess.run(["systemctl", "--user", *args], capture_output=True, text=True, timeout=15)


def _description(unit: str) -> str:
    state = _systemctl("show", "--property=LoadState", "--value", unit)
    if state.stdout.strip() == "not-found":
        return ""
    info = _systemctl("show", "--property=Description", "--value", unit)
    if info.returncode or state.returncode:
        raise RuntimeError(info.stderr.strip() or state.stderr.strip() or f"Cannot inspect archive service {unit}")
    return info.stdout.strip()


def _stop(unit: str, prefix: str, description: str) -> None:
    if not description:
        return
    metadata = _systemctl("show", "--property=Transient", "--property=ExecStart", unit)
    properties = dict(line.split("=", 1) for line in metadata.stdout.splitlines() if "=" in line)
    command = properties.get("ExecStart", "")
    if (metadata.returncode or not description.startswith(prefix + " ")
            or properties.get("Transient") != "yes" or "/scripts/fullmag_results_archive.py" not in command
            or "--workspace-root " not in command):
        raise RuntimeError(f"Archive service name is already in use: {unit}")
    stopped = _systemctl("stop", unit)
    if stopped.returncode:
        raise RuntimeError(stopped.stderr.strip() or f"Cannot stop archive service {unit}")


def stop_workspace_archive(project: str) -> None:
    if sys.platform != "linux" or not shutil.which("systemctl"):
        return
    unit, prefix = _unit(project)
    # WSL without a user systemd instance never creates this optional service.
    if _systemctl("show-environment").returncode:
        return
    _stop(unit, prefix, _description(unit))


def ensure_workspace_archive(repo: Path, storage: Path, workspace: Path, project: str) -> None:
    """Use the already admitted group workspace directory for local IPC."""
    if sys.platform != "linux":
        return
    try:
        archive_root = configured_results_archive_root(repo)
    except (DiscoveryError, OSError, ValueError):
        stop_workspace_archive(project)
        raise
    if archive_root is None:
        stop_workspace_archive(project)
        return
    unit, prefix = _unit(project)
    worker = Path(__file__).with_name("fullmag_results_archive.py").resolve(strict=True)
    argv = [
        sys.executable, "-B", str(worker),
        "--storage-root", str(storage),
        "--archive-root", str(archive_root),
        "--workspace-root", str(workspace),
    ]
    # A user service survives the short-lived launcher. Its description binds
    # reuse to the exact checkout, reader code and configured directories.
    fingerprint = hashlib.sha256(worker.read_bytes() + b"\x00" + "\x00".join(argv).encode()).hexdigest()
    wanted = f"{prefix} {fingerprint}"
    current = _description(unit)
    if current == wanted and _systemctl("is-active", "--quiet", unit).returncode == 0:
        return
    _stop(unit, prefix, current)
    result = subprocess.run(
        ["systemd-run", "--user", f"--unit={unit}", f"--description={wanted}",
         "--property=Type=exec", "--property=Restart=on-failure", "--collect", "--", *argv],
        capture_output=True, text=True, timeout=15,
    )
    if result.returncode and not (
        _description(unit) == wanted and _systemctl("is-active", "--quiet", unit).returncode == 0
    ):
        raise RuntimeError(result.stderr.strip() or f"Cannot start archive service {unit}")
