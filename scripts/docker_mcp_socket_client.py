"""Trusted backend Unix control socket client and REST auth connectivity probe."""
from __future__ import annotations

import argparse
from collections.abc import Callable, Mapping, Sequence
import json
import os
from pathlib import Path
import socket
import stat
import subprocess
import sys

from docker_mcp_secrets import (
    DEFAULT_CONTROL_SOCKET,
    McpGrantError,
    _assert_no_symlinks,
)


CONTROL_WIRE_VERSION = 1
MAX_CONTROL_REQUEST_BYTES = 8 * 1024
MAX_CONTROL_RESPONSE_BYTES = 64 * 1024
CONTROL_SOCKET_TIMEOUT_SECONDS = 2.0

# Read-only REST auth connectivity probe executed inside backend before grant ops.
_REST_AUTH_PROBE_SCRIPT = r"""
import json, os, pathlib, stat, urllib.error, urllib.request

def emit(ok, reason, *, healthz_status=None, unauth_status=None, auth_status=None):
    print(json.dumps({
        "ok": ok,
        "reason": reason,
        "healthz_status": healthz_status,
        "unauth_status": unauth_status,
        "auth_status": auth_status,
    }))

def read_auth_token():
    raw_env = os.environ.get("FULLMAG_API_AUTH_TOKEN", "").strip()
    if raw_env:
        if "\r" in raw_env or "\n" in raw_env:
            return None, "invalid_env_token"
        return raw_env, None
    raw_path = os.environ.get("FULLMAG_API_AUTH_TOKEN_FILE", "").strip()
    if not raw_path:
        return None, "missing_auth_token_config"
    path = pathlib.Path(raw_path)
    if not path.is_absolute() or any(part == ".." for part in path.parts):
        return None, "invalid_auth_token_path"
    cur = pathlib.Path(path.anchor)
    for part in path.parts[1:]:
        cur /= part
        try:
            st = cur.lstat()
        except OSError:
            return None, "missing_auth_token_file"
        if stat.S_ISLNK(st.st_mode):
            return None, "symlink_auth_token_file"
    fd = None
    try:
        fd = os.open(path, os.O_RDONLY | getattr(os, "O_NOFOLLOW", 0) | getattr(os, "O_NONBLOCK", 0))
        st = os.fstat(fd)
        if (not stat.S_ISREG(st.st_mode) or st.st_nlink != 1
                or st.st_uid != os.getuid() or stat.S_IMODE(st.st_mode) != 0o600
                or st.st_size > 256):
            return None, "unsafe_auth_token_file"
        raw = os.read(fd, 257)
        if len(raw) > 256:
            return None, "oversized_auth_token_file"
        token = raw.decode("ascii").strip()
    except (OSError, UnicodeDecodeError):
        return None, "unreadable_auth_token_file"
    finally:
        if fd is not None:
            os.close(fd)
    if not token or "\r" in token or "\n" in token:
        return None, "invalid_auth_token_content"
    return token, None

def get_status(url_path, token=None):
    headers = {"Accept": "application/json", "Host": "127.0.0.1:8081"}
    if token:
        headers["Authorization"] = "Bearer " + token
    req = urllib.request.Request("http://127.0.0.1:8081" + url_path, headers=headers)
    try:
        with urllib.request.urlopen(req, timeout=3) as resp:
            resp.read(65536)
            return resp.status
    except urllib.error.HTTPError as err:
        return err.code
    except OSError:
        return None

hz = get_status("/healthz")
if hz != 200:
    emit(False, "healthz_unavailable", healthz_status=hz)
    raise SystemExit(0)

token, err = read_auth_token()
if err is not None:
    emit(False, err, healthz_status=hz)
    raise SystemExit(0)

unauth = get_status("/v2/platform/health")
if unauth != 401:
    emit(False, "rest_auth_not_enforced", healthz_status=hz, unauth_status=unauth)
    raise SystemExit(0)

auth = get_status("/v2/platform/health", token=token)
if auth != 200:
    emit(False, "rest_auth_rejected", healthz_status=hz, unauth_status=unauth, auth_status=auth)
    raise SystemExit(0)

emit(True, "ok", healthz_status=hz, unauth_status=unauth, auth_status=auth)
"""


def validate_rest_auth_probe_result(result: Mapping[str, object]) -> None:
    """Fail closed unless /healthz is 200, unauthenticated /v2 is 401, and authenticated /v2 is 200."""
    if not isinstance(result, Mapping):
        raise McpGrantError("Invalid REST authentication probe payload")
    if result.get("ok") is True and result.get("unauth_status") == 401 and result.get("auth_status") == 200:
        return
    reason = str(result.get("reason") or "unknown")
    unauth = result.get("unauth_status")
    auth = result.get("auth_status")
    if unauth != 401 and reason == "rest_auth_not_enforced":
        raise McpGrantError(
            f"Backend REST API accepted or mishandled unauthenticated request (status={unauth}); "
            "refusing MCP grant operation without active REST authentication"
        )
    if auth != 200 and reason == "rest_auth_rejected":
        raise McpGrantError(
            f"Backend REST API rejected authenticated probe (status={auth}); "
            "verify active REST authentication configuration"
        )
    raise McpGrantError(
        f"Backend REST authentication connectivity preflight failed: {reason} "
        f"(healthz={result.get('healthz_status')}, unauth={unauth}, auth={auth})"
    )


def probe_rest_auth_connectivity(backend_id: str) -> dict[str, object]:
    from docker_build_control import docker_capture

    proc = docker_capture(
        "exec",
        backend_id,
        "/usr/local/bin/python3",
        "-B",
        "-c",
        _REST_AUTH_PROBE_SCRIPT,
        timeout=15,
    )
    try:
        doc = json.loads(proc.stdout.decode("utf-8"))
    except (UnicodeDecodeError, ValueError) as error:
        raise McpGrantError("Malformed REST authentication connectivity probe output") from error
    validate_rest_auth_probe_result(doc)
    return doc


def container_client_roundtrip(
    payload: bytes,
    *,
    socket_path: Path = Path(DEFAULT_CONTROL_SOCKET),
    timeout: float = CONTROL_SOCKET_TIMEOUT_SECONDS,
) -> bytes:
    """Trusted guest client: validate Unix socket security and run one NDJSON RPC."""
    if not isinstance(payload, (bytes, bytearray)):
        raise McpGrantError("Control request payload must be bytes")
    raw = bytes(payload)
    if not raw.endswith(b"\n"):
        raw += b"\n"
    if len(raw) > MAX_CONTROL_REQUEST_BYTES:
        raise McpGrantError("Control request exceeds 8 KiB wire limit")

    path = Path(socket_path)
    _assert_no_symlinks(path, "MCP control socket")
    parent = path.parent
    try:
        parent_st = parent.lstat()
    except OSError as error:
        raise McpGrantError(f"MCP control socket directory unavailable: {error}") from error
    if not stat.S_ISDIR(parent_st.st_mode) or stat.S_ISLNK(parent_st.st_mode):
        raise McpGrantError("MCP control socket parent is not a directory")
    if hasattr(os, "geteuid") and parent_st.st_uid != os.geteuid():
        raise McpGrantError("MCP control socket directory has wrong owner")
    if stat.S_IMODE(parent_st.st_mode) != 0o700:
        raise McpGrantError("MCP control socket directory must have mode 0700")

    try:
        sock_st = path.lstat()
    except OSError as error:
        raise McpGrantError(f"MCP control socket unavailable: {error}") from error
    if stat.S_ISLNK(sock_st.st_mode):
        raise McpGrantError("MCP control socket must not be a symlink")
    if not stat.S_ISSOCK(sock_st.st_mode):
        raise McpGrantError("MCP control socket path is not a Unix domain socket")
    if hasattr(os, "geteuid") and sock_st.st_uid != os.geteuid():
        raise McpGrantError("MCP control socket has wrong owner")
    if stat.S_IMODE(sock_st.st_mode) != 0o600:
        raise McpGrantError("MCP control socket must have mode 0600")

    client = socket.socket(socket.AF_UNIX, socket.SOCK_STREAM)
    client.settimeout(timeout)
    try:
        client.connect(str(path))
        client.sendall(raw)
        buf = bytearray()
        while len(buf) <= MAX_CONTROL_RESPONSE_BYTES:
            chunk = client.recv(4096)
            if not chunk:
                break
            buf.extend(chunk)
            if b"\n" in chunk:
                break
    except OSError as error:
        raise McpGrantError(f"MCP control socket communication failed: {error}") from error
    finally:
        client.close()

    if not buf:
        raise McpGrantError("MCP control socket returned empty response")
    if len(buf) > MAX_CONTROL_RESPONSE_BYTES:
        raise McpGrantError("MCP control socket response exceeded 64 KiB wire limit")
    line = bytes(buf).split(b"\n", 1)[0]
    return line + b"\n"


def _docker_exec_transport(backend_id: str, control_socket: str, payload: bytes) -> bytes:
    from docker_dev_host import docker_argv

    argv = [
        *docker_argv("exec"),
        "-i",
        "--user",
        "65532:65532",
        backend_id,
        "/usr/local/bin/python3",
        "-B",
        "/opt/fullmag/source/scripts/docker_mcp_grants.py",
        "--container-client",
        "--socket",
        control_socket,
    ]
    proc = subprocess.run(
        argv,
        input=payload,
        stdout=subprocess.PIPE,
        stderr=subprocess.PIPE,
        timeout=15,
        check=False,
    )
    if proc.returncode != 0:
        detail = proc.stderr.decode("utf-8", "replace").strip()[-512:]
        raise McpGrantError(f"Container MCP grant client failed (rc={proc.returncode}): {detail}")
    return proc.stdout


def execute_grant_op(
    request_doc: Mapping[str, object],
    *,
    backend_id: str,
    control_socket: str = DEFAULT_CONTROL_SOCKET,
    transport: Callable[[str, str, bytes], bytes] | None = None,
) -> dict[str, object]:
    """Send one v1 NDJSON grant request over stdin to backend's Unix control socket."""
    payload = (
        json.dumps(request_doc, ensure_ascii=False, separators=(",", ":")) + "\n"
    ).encode("utf-8")
    if len(payload) > MAX_CONTROL_REQUEST_BYTES:
        raise McpGrantError("Control request exceeds 8 KiB wire limit")
    send = _docker_exec_transport if transport is None else transport
    raw_resp = send(backend_id, control_socket, payload)
    try:
        resp = json.loads(raw_resp.decode("utf-8"))
    except (UnicodeDecodeError, ValueError) as error:
        raise McpGrantError("MCP control socket returned malformed JSON") from error
    if not isinstance(resp, dict):
        raise McpGrantError("MCP control socket response must be a JSON object")
    if resp.get("ok") is not True:
        code = resp.get("code", "unknown")
        message = resp.get("message", "control request rejected")
        raise McpGrantError(f"MCP control error ({code}): {message}")
    return resp


def _container_client_main(argv: Sequence[str]) -> int:
    parser = argparse.ArgumentParser(description="Trusted container-side MCP Unix control client")
    parser.add_argument("--container-client", action="store_true", required=True)
    parser.add_argument("--socket", default=DEFAULT_CONTROL_SOCKET)
    args = parser.parse_args(argv)
    try:
        payload = sys.stdin.buffer.read(MAX_CONTROL_REQUEST_BYTES + 1)
        if len(payload) > MAX_CONTROL_REQUEST_BYTES:
            raise McpGrantError("stdin request exceeds 8 KiB wire limit")
        response = container_client_roundtrip(payload, socket_path=Path(args.socket))
        sys.stdout.buffer.write(response)
        sys.stdout.buffer.flush()
        return 0
    except McpGrantError as error:
        # Never echo stdin payload or secret tokens in stderr.
        print(f"mcp-control-client: {error}", file=sys.stderr)
        return 2
