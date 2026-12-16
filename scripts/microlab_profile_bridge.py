"""Connect the verified local API to the current Windows user's DPAPI profile.

Two anonymous pipes, no TCP endpoint, host filesystem mount or Docker socket.
The helper exits on the API's exit or on either end of the pipe closing.
"""
from __future__ import annotations

import errno
import inspect
import os
from pathlib import Path
import subprocess

from docker_dev_host import docker_argv


def serve(directory="/dev/shm", pid=None, port=None):
    """Run inside the selected backend. Only its already-running API is a peer."""
    import fcntl
    import json
    import os
    from pathlib import Path
    import select
    import socket
    import struct
    import sys

    if type(port) is not int or not 1 <= port <= 65535:
        return 1

    if pid is None:
        candidates = [int(p.parent.name) for p in Path("/proc").glob("[0-9]*/exe")
                      if p.exists() and p.resolve().name == "fullmag-api"]
        if len(candidates) != 1:
            return 1
        pid = candidates[0]
    api = Path("/proc") / str(pid)
    identity = api.stat().st_ino
    endpoint = Path(directory) / "fullmag-profile.sock"
    os.umask(0o177)
    lock = os.open(str(endpoint) + ".lock", os.O_CREAT | os.O_RDWR | os.O_NOFOLLOW, 0o600)
    try:
        try:
            fcntl.flock(lock, fcntl.LOCK_NB | fcntl.LOCK_EX)
        except BlockingIOError:
            return 0  # Idempotent docker-dev on an already connected backend.
        endpoint.unlink(missing_ok=True)
        with socket.socket(socket.AF_UNIX) as server:
            server.bind(str(endpoint))
            server.listen(8)
            while api.exists() and api.stat().st_ino == identity:
                readable, _, _ = select.select([server, sys.stdin], [], [], 3)
                if sys.stdin in readable:
                    break
                if server not in readable:
                    continue
                client, _ = server.accept()
                with client:
                    peer, uid, _ = struct.unpack("3i", client.getsockopt(socket.SOL_SOCKET, socket.SO_PEERCRED, 12))
                    if peer != pid or uid != os.getuid() or api.stat().st_ino != identity:
                        continue
                    client.settimeout(4)
                    try:
                        with client.makefile("rb") as stream:
                            line = stream.readline(2049)
                        if not line.endswith(b"\n") or len(line) > 2048:
                            continue
                        try:
                            request = json.loads(line)
                        except (UnicodeDecodeError, json.JSONDecodeError):
                            client.sendall(b'{"error":"unavailable"}\n')
                            continue
                        if not isinstance(request, dict):
                            client.sendall(b'{"error":"unavailable"}\n')
                            continue
                        supplied_port = request.get("port")
                        if supplied_port is None:
                            if request.get("op") != "status":
                                client.sendall(b'{"error":"unavailable"}\n')
                                continue
                        elif type(supplied_port) is not int or supplied_port != port:
                            client.sendall(b'{"error":"unavailable"}\n')
                            continue
                        sys.stdout.buffer.write(line)
                        sys.stdout.buffer.flush()
                        if not select.select([sys.stdin], [], [], 8)[0]:
                            break
                        response = sys.stdin.buffer.readline(2049)
                        if not response.endswith(b"\n") or len(response) > 2048:
                            break
                        client.sendall(response)
                    except (TimeoutError, ConnectionError):
                        continue
    finally:
        os.close(lock)
    return 0


def _wsl_interop_available(shell):
    endpoint = os.environ.get("WSL_INTEROP")
    init = Path("/init")
    return (os.name == "posix" and bool(endpoint) and Path(endpoint).is_socket()
            and Path(shell) == Path("/mnt/c/Windows/System32/WindowsPowerShell/v1.0/powershell.exe")
            and init.is_file() and not init.is_symlink() and os.access(init, os.X_OK))


def launch_profile(launch, shell, *, script=None, **options):
    if script is None:
        script = Path(__file__).with_name("microlab_profile.ps1").read_text(encoding="utf-8")
    args = ["-NoLogo", "-NoProfile", "-NonInteractive", "-Command", script]
    try:
        return launch([str(shell), *args], **options)
    except OSError as error:
        if error.errno != errno.ENOEXEC or not _wsl_interop_available(shell):
            raise
    # A WSL session can keep its interop socket after losing the binfmt
    # registration. Supply the original argv to WSL's interpreter directly.
    return launch([str(shell), str(shell), Path(shell).name, *args], executable="/init", **options)


def connect(group, shell):
    # No worktree cwd or inherited terminal. The OS closes the streams with the
    # container. Repeated launches leave the original pair in charge.
    options = dict(stderr=subprocess.DEVNULL, close_fds=True, cwd=Path.home())
    if os.name == "nt":
        options["creationflags"] = subprocess.CREATE_NO_WINDOW
    else:
        options["start_new_session"] = True
    if type(group.port) is not int or not 1 <= group.port <= 65535:
        raise RuntimeError("The local API profile port is unavailable")
    program = inspect.getsource(serve) + f"\nraise SystemExit(serve(port={group.port}))\n"
    host = launch_profile(subprocess.Popen, shell, stdin=subprocess.PIPE, stdout=subprocess.PIPE, **options)
    try:
        relay = subprocess.Popen(
            docker_argv("exec", "-i", group.backend_id, "/usr/local/bin/python3", "-I", "-B", "-c", program),
            stdin=host.stdout, stdout=host.stdin, **options,
        )
    finally:
        host.stdin.close()
        host.stdout.close()
    try:
        code = relay.wait(timeout=1.5)
    except subprocess.TimeoutExpired:
        if host.poll() is not None:
            raise RuntimeError("The user profile helper exited unexpectedly")
    else:
        if code:
            raise RuntimeError("The local API profile connection failed")
