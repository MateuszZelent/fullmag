"""Optional Windows/WSL device login for registered, local Docker DEV checkouts."""
from __future__ import annotations

import argparse
import getpass
import json
import os
from pathlib import Path
import re
import subprocess
import sys
import warnings

from docker_dev_host import docker_argv


class DeviceError(Exception):
    """No secrets, upstream messages, environment or subprocess output in errors."""


def _powershell():
    if os.name == "nt":
        return Path(os.environ["SystemRoot"]) / "System32/WindowsPowerShell/v1.0/powershell.exe"
    return Path("/mnt/c/Windows/System32/WindowsPowerShell/v1.0/powershell.exe")


def _forget_profile(shell):
    from microlab_profile_bridge import launch_profile
    result = launch_profile(
        subprocess.run, shell, input=b'{"op":"forget"}\n', stdout=subprocess.PIPE,
        stderr=subprocess.DEVNULL, timeout=12,
    )
    if result.returncode or json.loads(result.stdout).get("saved") is not False:
        raise DeviceError()


def _forget_host_vault(args) -> None:
    import fullmag_storage

    try:
        layout = fullmag_storage.resolve_layout(args.repo_root)
        storage_root = Path(layout["env"]["FULLMAG_PROJECT_STORAGE_ROOT"])
    except Exception:
        storage_root = None

    if storage_root is not None and storage_root.is_absolute():
        user_data_dir = storage_root / "user-data"
        microlab_dir = user_data_dir / "microlab"
        enc_file = microlab_dir / "cli-token-v1.enc"
        if not any(p.is_symlink() for p in (storage_root, user_data_dir, microlab_dir, enc_file)):
            try:
                enc_file.unlink()
            except FileNotFoundError:
                pass

    try:
        from docker_dev_up import _discover_group

        if not _local_docker():
            return
        group = _discover_group(args)
        if (group and group.backend_healthy
                and group.source_root == Path(args.source_root).resolve(strict=True)
                and re.fullmatch(r"[a-f0-9]{64}", group.backend_id)):
            subprocess.run(
                docker_argv(
                    "exec",
                    group.backend_id,
                    "/usr/local/bin/python3",
                    "-I",
                    "-B",
                    "-c",
                    "import os; p='/dev/shm/fullmag-microlab-v1.json'; "
                    "os.path.lexists(p) and not os.path.islink(p) and os.unlink(p)",
                ),
                stdout=subprocess.DEVNULL,
                stderr=subprocess.DEVNULL,
                timeout=10,
            )
    except Exception:
        pass


# Exchange the credential through the existing API inside the pinned backend.
# Only an expiring local handle is staged, in this container's tmpfs. Docker
# does not persist exec stdin in the Compose configuration or the launch log.
_INSTALL = r"""
import http.client
import json
import sys
import uuid

port = int(sys.argv[1])
connection = http.client.HTTPConnection("127.0.0.1", 8081, timeout=20)
connection.request("POST", "/v2/platform/microlab/session",
                   json.dumps({"cli_token": sys.stdin.buffer.read(513).decode("ascii"),
                               "remember_on_host": True}),
                   {"Content-Type": "application/json",
                    "Origin": f"http://127.0.0.1:{port}",
                    "Sec-Fetch-Site": "same-origin"})
response = connection.getresponse()
if response.status != 200:
    raise SystemExit(1)
handle = uuid.UUID(json.loads(response.read(4096))["session_handle"])
if handle.version != 4:
    raise SystemExit(1)
"""


def _local_docker():
    if os.environ.get("DOCKER_HOST") not in (None, "", "unix:///var/run/docker.sock"):
        return False
    result = subprocess.run(
        docker_argv("context", "inspect", "--format", "{{.Endpoints.docker.Host}}"),
        capture_output=True, timeout=8, text=True,
    )
    endpoint = result.stdout.strip().lower()
    return result.returncode == 0 and endpoint in {
        "unix:///var/run/docker.sock", "npipe:////./pipe/dockerdesktoplinuxengine",
    }


def _verified_group(args):
    from docker_dev_up import _discover_group, _qualify_running_runtime

    if not _local_docker():
        raise DeviceError()
    group = _discover_group(args)
    if (not group or not group.backend_healthy or not group.frontend_running
            or group.source_root != Path(args.source_root).resolve(strict=True)
            or not re.fullmatch(r"[a-f0-9]{64}", group.backend_id)
            or not re.fullmatch(r"[a-f0-9]{64}", group.frontend_id)):
        raise DeviceError()
    # A failed initial launch stays recorded after a successful resume. The
    # launcher verifies either the original success or a linked successful
    # operation for this exact backend/frontend pair before profile access.
    _qualify_running_runtime(group)
    return group


def _connect_profile(args):
    from microlab_profile_bridge import connect

    group = _verified_group(args)
    connect(group, _powershell())
    return group


def _grant(args, token):
    if not re.fullmatch(rb"[A-Za-z0-9_-]{16,512}", token):
        raise DeviceError()
    group = _connect_profile(args) if _powershell().is_file() else _verified_group(args)
    result = subprocess.run(
        docker_argv("exec", "-i", group.backend_id, "/usr/local/bin/python3",
                    "-I", "-B", "-c", _INSTALL, str(group.port)),
        input=token, stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL, timeout=26,
    )
    if result.returncode:
        raise DeviceError()


def enroll(args, token):
    # The validated local API persists the token once, only after authenticating.
    _grant(args, token)


def activate_if_enrolled(args):
    try:
        if _powershell().is_file():
            _connect_profile(args)
    except Exception:
        # A missing optional integration must not invalidate a healthy DEV receipt.
        print("MicroLab automatic sign-in unavailable. Check access in Settings.", file=sys.stderr)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("action", choices=("login", "forget"))
    args = parser.parse_args()
    args.source_root = args.repo_root = Path(__file__).resolve().parents[1]
    args.port_explicit = False
    try:
        if args.action == "forget":
            if _powershell().is_file():
                _forget_profile(_powershell())
            else:
                _forget_host_vault(args)
            print("Saved MicroLab token removed.")
            return 0
        if not sys.stdin.isatty():
            raise DeviceError()
        print("All local Fullmag builds run by this user on this host will be able to use this token.")
        with warnings.catch_warnings():
            warnings.simplefilter("error", getpass.GetPassWarning)
            enroll(args, getpass.getpass("MicroLab CLI token (hidden): ").encode("ascii"))
        print("Saved for this local user.")
        return 0
    except (Exception, KeyboardInterrupt):
        print("MicroLab device login unavailable. Check local Docker DEV and the CLI token.",
              file=sys.stderr)
        return 1


if __name__ == "__main__":
    raise SystemExit(main())
