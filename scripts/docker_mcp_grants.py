#!/usr/bin/env python3
"""Host and trusted container-client MCP grant control and zero-leak secret delivery.

Secrets never enter Compose YAML, compose.json, build receipts, argv, logs,
host storage, or NEXT_PUBLIC_* variables:
- Host-only tmpfs ($XDG_RUNTIME_DIR/fullmag-mcp/<project_sha[:16]>/, 0700/0600)
  stores plaintext control.token and an operator copy of api-auth.token.
- Backend receives ONLY SHA-256 digests for control_token and gateway_token
  under /opt/fullmag/control/backend/mcp/ (0700 dir, 0600 files), plus
  api-auth.token (invisible to frontend, which mounts only subpath frontend/).
- Frontend receives ONLY /opt/fullmag/control/mcp-gateway.token (0600).
- Grant IPC runs over backend's ephemeral tmpfs Unix socket
  /tmp/fullmag-mcp/ctl.sock via `docker exec -i ... --container-client` stdin.
"""
from __future__ import annotations

import argparse
from collections.abc import Callable, Mapping, Sequence
import hashlib
import json
import os
from pathlib import Path, PurePosixPath
import re
import secrets
import shutil
import socket
import stat
import subprocess
import sys
import tempfile

MCP_PROFILE_OFF = "off"
MCP_PROFILE_OBSERVER_V1 = "observer.v1"
ALLOWED_MCP_PROFILES = frozenset({MCP_PROFILE_OFF, MCP_PROFILE_OBSERVER_V1})
DEFAULT_CONTROL_SOCKET = "/tmp/fullmag-mcp/ctl.sock"

BACKEND_MCP_DIR_RELATIVE = "backend/mcp"
BACKEND_API_AUTH_RELATIVE = "backend/mcp/api-auth.token"
BACKEND_CONTROL_SHA256_RELATIVE = "backend/mcp/control-token.sha256"
BACKEND_GATEWAY_SHA256_RELATIVE = "backend/mcp/gateway-token.sha256"
FRONTEND_GATEWAY_RELATIVE = "frontend/mcp-gateway.token"

BACKEND_API_AUTH_CONTAINER_PATH = "/opt/fullmag/control/backend/mcp/api-auth.token"
BACKEND_CONTROL_SHA256_CONTAINER_PATH = "/opt/fullmag/control/backend/mcp/control-token.sha256"
BACKEND_GATEWAY_SHA256_CONTAINER_PATH = "/opt/fullmag/control/backend/mcp/gateway-token.sha256"
FRONTEND_GATEWAY_CONTAINER_PATH = "/opt/fullmag/control/mcp-gateway.token"

CONTROL_WIRE_VERSION = 1
MAX_CONTROL_REQUEST_BYTES = 8 * 1024
MAX_CONTROL_RESPONSE_BYTES = 64 * 1024
CONTROL_SOCKET_TIMEOUT_SECONDS = 2.0

OBSERVER_PERMISSIONS = (
    "session.read",
    "model.summary",
    "script.metadata",
    "execution.read",
    "solver.read",
    "performance.read",
    "diagnostics.summary",
    "results.summary",
)
OBSERVER_PERMISSION_SET = frozenset(OBSERVER_PERMISSIONS)
MIN_TTL_SECONDS = 30
DEFAULT_TTL_SECONDS = 900
MAX_TTL_SECONDS = 3600

_HEX64_RE = re.compile(r"^[0-9a-f]{64}$")
_BACKEND_MCP_ENV_KEYS = (
    "FULLMAG_MCP_PUBLIC_PORT",
    "FULLMAG_MCP_CONTROL_SOCKET",
    "FULLMAG_API_AUTH_TOKEN",
    "FULLMAG_API_AUTH_TOKEN_FILE",
    "FULLMAG_MCP_CONTROL_TOKEN",
    "FULLMAG_MCP_CONTROL_TOKEN_SHA256_FILE",
    "FULLMAG_MCP_GATEWAY_TOKEN",
    "FULLMAG_MCP_GATEWAY_TOKEN_SHA256_FILE",
)
_FRONTEND_MCP_ENV_KEYS = (
    "FULLMAG_MCP_PUBLIC_PORT",
    "FULLMAG_MCP_GATEWAY_TOKEN",
    "FULLMAG_MCP_GATEWAY_TOKEN_FILE",
    "FULLMAG_API_AUTH_TOKEN",
    "FULLMAG_API_AUTH_TOKEN_FILE",
)

# Shared, self-contained helper embedded in backend-internal loopback /v2/*
# probe scripts so lifecycle checks authenticate cleanly under observer.v1
# without ever logging or exposing Bearer secrets.
BACKEND_API_AUTH_HELPER_SNIPPET = r"""
def _fm_api_auth_headers(extra=None):
    import os as _os, stat as _stat
    from pathlib import Path as _Path
    headers = dict(extra) if extra else {}
    tok = _os.environ.get('FULLMAG_API_AUTH_TOKEN', '').strip()
    if not tok:
        p_raw = _os.environ.get('FULLMAG_API_AUTH_TOKEN_FILE', '').strip()
        if p_raw:
            p = _Path(p_raw)
            if not p.is_absolute() or any(part == '..' for part in p.parts):
                raise RuntimeError('invalid FULLMAG_API_AUTH_TOKEN_FILE path')
            cur = _Path(p.anchor)
            for part in p.parts[1:]:
                cur /= part
                if _stat.S_ISLNK(cur.lstat().st_mode):
                    raise RuntimeError('symlink in FULLMAG_API_AUTH_TOKEN_FILE')
            fd = _os.open(p, _os.O_RDONLY | getattr(_os, 'O_NOFOLLOW', 0) | getattr(_os, 'O_NONBLOCK', 0))
            try:
                st = _os.fstat(fd)
                if (not _stat.S_ISREG(st.st_mode) or st.st_nlink != 1
                        or st.st_uid != _os.getuid() or _stat.S_IMODE(st.st_mode) != 0o600
                        or st.st_size > 256):
                    raise RuntimeError('unsafe FULLMAG_API_AUTH_TOKEN_FILE')
                raw = _os.read(fd, 257)
                if len(raw) > 256:
                    raise RuntimeError('oversized FULLMAG_API_AUTH_TOKEN_FILE')
                tok = raw.decode('ascii').strip()
            finally:
                _os.close(fd)
    if tok:
        if '\r' in tok or '\n' in tok:
            raise RuntimeError('invalid api auth token')
        headers['Authorization'] = 'Bearer ' + tok
    return headers
"""

# Read-only REST auth connectivity probe executed inside backend before grant ops.
_REST_AUTH_PROBE_SCRIPT = r"""
import json, os, stat, urllib.error, urllib.request
from pathlib import Path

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
    path = Path(raw_path)
    if not path.is_absolute() or any(part == ".." for part in path.parts):
        return None, "invalid_auth_token_path"
    cur = Path(path.anchor)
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


class McpGrantError(RuntimeError):
    """Fail-closed error for MCP profile, secret delivery, or grant control."""


def validate_mcp_profile(raw: object) -> str:
    """Validate optional MCP profile selection; omitted/empty defaults to off."""
    if raw is None or raw == "":
        return MCP_PROFILE_OFF
    if not isinstance(raw, str) or raw not in ALLOWED_MCP_PROFILES:
        raise McpGrantError(
            f"Unsupported MCP profile {raw!r}; expected one of: off, observer.v1"
        )
    return raw


def retained_mcp_profile(document: Mapping[str, object]) -> str:
    """Read and validate the retained MCP profile from a Compose document."""
    services = document.get("services") if isinstance(document, Mapping) else None
    backend = services.get("backend") if isinstance(services, Mapping) else None
    env = backend.get("environment") if isinstance(backend, Mapping) else None
    if not isinstance(env, Mapping):
        return MCP_PROFILE_OFF
    raw = env.get("FULLMAG_MCP_PROFILE")
    if raw is None or raw == "":
        return MCP_PROFILE_OFF
    return validate_mcp_profile(raw)


def apply_mcp_compose_environment(
    document: dict,
    *,
    mcp_profile: str,
    port: int,
) -> None:
    """Apply ONLY non-secret MCP config paths/flags to rendered Compose services."""
    profile = validate_mcp_profile(mcp_profile)
    if type(port) is not int or not (1 <= port <= 65535):
        raise McpGrantError(f"Invalid MCP public loopback port: {port!r}")
    services = document.get("services")
    if not isinstance(services, dict):
        raise McpGrantError("Compose document has no services map")
    backend_env = services.get("backend", {}).get("environment")
    frontend_env = services.get("frontend", {}).get("environment")
    if not isinstance(backend_env, dict) or not isinstance(frontend_env, dict):
        raise McpGrantError("Compose document backend/frontend environment maps are malformed")

    for key in _BACKEND_MCP_ENV_KEYS:
        backend_env.pop(key, None)
    for key in _FRONTEND_MCP_ENV_KEYS:
        frontend_env.pop(key, None)

    backend_env["FULLMAG_MCP_PROFILE"] = profile
    frontend_env["FULLMAG_MCP_PROFILE"] = profile
    if profile == MCP_PROFILE_OBSERVER_V1:
        backend_env.update({
            "FULLMAG_MCP_PUBLIC_PORT": str(port),
            "FULLMAG_MCP_CONTROL_SOCKET": DEFAULT_CONTROL_SOCKET,
            "FULLMAG_API_AUTH_TOKEN_FILE": BACKEND_API_AUTH_CONTAINER_PATH,
            "FULLMAG_MCP_CONTROL_TOKEN_SHA256_FILE": BACKEND_CONTROL_SHA256_CONTAINER_PATH,
            "FULLMAG_MCP_GATEWAY_TOKEN_SHA256_FILE": BACKEND_GATEWAY_SHA256_CONTAINER_PATH,
        })
        frontend_env.update({
            "FULLMAG_MCP_PUBLIC_PORT": str(port),
            "FULLMAG_MCP_GATEWAY_TOKEN_FILE": FRONTEND_GATEWAY_CONTAINER_PATH,
        })


def _assert_no_symlinks(path: Path, label: str) -> None:
    if not path.is_absolute() or any(part == ".." for part in path.parts):
        raise McpGrantError(f"{label} must be an absolute path without parent traversal")
    current = Path(path.anchor)
    for part in path.parts[1:]:
        current /= part
        try:
            st = current.lstat()
        except FileNotFoundError:
            continue
        except OSError as error:
            raise McpGrantError(f"Cannot inspect {label}: {error}") from error
        if stat.S_ISLNK(st.st_mode):
            raise McpGrantError(f"{label} must not traverse a symlink: {current}")


def _assert_outside_roots(path: Path, forbidden_roots: Sequence[Path], label: str) -> None:
    resolved_parent = path.parent.resolve(strict=False)
    candidate = resolved_parent / path.name
    for root in forbidden_roots:
        resolved_root = Path(root).resolve(strict=False)
        try:
            candidate.relative_to(resolved_root)
        except ValueError:
            continue
        raise McpGrantError(f"{label} must reside outside forbidden root {resolved_root}")


def _ensure_private_dir(path: Path, label: str) -> Path:
    _assert_no_symlinks(path, label)
    path.mkdir(parents=True, mode=0o700, exist_ok=True)
    os.chmod(path, 0o700)
    st = path.lstat()
    if not stat.S_ISDIR(st.st_mode) or stat.S_ISLNK(st.st_mode):
        raise McpGrantError(f"{label} is not a private directory")
    if hasattr(os, "getuid") and st.st_uid != os.getuid():
        raise McpGrantError(f"{label} is not owned by the current user")
    if stat.S_IMODE(st.st_mode) != 0o700:
        raise McpGrantError(f"{label} must have mode 0700")
    return path


def _write_private_file(path: Path, content: bytes, label: str) -> None:
    _assert_no_symlinks(path, label)
    parent = path.parent
    if not parent.is_dir() or parent.is_symlink():
        raise McpGrantError(f"{label} parent directory is missing or symlinked")
    if path.exists():
        st = path.lstat()
        if not stat.S_ISREG(st.st_mode) or stat.S_ISLNK(st.st_mode) or st.st_nlink != 1:
            raise McpGrantError(f"{label} target is not a regular non-linked file")
    tmp_name = f".{path.name}.tmp.{secrets.token_hex(8)}"
    tmp_path = parent / tmp_name
    flags = os.O_WRONLY | os.O_CREAT | os.O_EXCL | getattr(os, "O_NOFOLLOW", 0)
    fd = os.open(tmp_path, flags, 0o600)
    try:
        os.fchmod(fd, 0o600)
        view = memoryview(content)
        while view:
            written = os.write(fd, view)
            view = view[written:]
        os.fsync(fd)
    except Exception:
        try:
            os.unlink(tmp_path)
        except OSError:
            pass
        raise
    finally:
        os.close(fd)
    os.replace(tmp_path, path)
    os.chmod(path, 0o600)


def _read_private_hex_token(path: Path, label: str) -> str:
    _assert_no_symlinks(path, label)
    parent_st = path.parent.lstat()
    if (
        not stat.S_ISDIR(parent_st.st_mode)
        or (hasattr(os, "getuid") and parent_st.st_uid != os.getuid())
        or stat.S_IMODE(parent_st.st_mode) != 0o700
    ):
        raise McpGrantError(f"{label} parent directory must be private (0700)")
    flags = os.O_RDONLY | getattr(os, "O_NOFOLLOW", 0) | getattr(os, "O_NONBLOCK", 0)
    try:
        fd = os.open(path, flags)
    except OSError as error:
        raise McpGrantError(f"Cannot open {label}: {error}") from error
    try:
        st = os.fstat(fd)
        if (
            not stat.S_ISREG(st.st_mode)
            or st.st_nlink != 1
            or (hasattr(os, "getuid") and st.st_uid != os.getuid())
            or stat.S_IMODE(st.st_mode) != 0o600
            or st.st_size > 256
        ):
            raise McpGrantError(f"{label} must be a 0600 regular file owned by the current user")
        raw = os.read(fd, 257)
        if len(raw) > 256:
            raise McpGrantError(f"{label} exceeds size bound")
    finally:
        os.close(fd)
    try:
        token = raw.decode("ascii").strip()
    except UnicodeDecodeError as error:
        raise McpGrantError(f"{label} is not valid ASCII") from error
    if not _HEX64_RE.fullmatch(token):
        raise McpGrantError(f"{label} must contain a 64-character lowercase hex token")
    return token


def host_secret_dir(
    compose_project: str,
    *,
    runtime_root: Path | None = None,
    forbidden_roots: Sequence[Path] = (),
) -> Path:
    """Resolve the host-only ephemeral runtime directory for one Compose group."""
    if not isinstance(compose_project, str) or not compose_project.strip():
        raise McpGrantError("Compose project name is required for host secret directory")
    if runtime_root is not None:
        base = Path(runtime_root)
    else:
        xdg = os.environ.get("XDG_RUNTIME_DIR", "").strip()
        if xdg:
            base = Path(xdg)
        else:
            uid = os.getuid() if hasattr(os, "getuid") else 0
            base = Path(tempfile.gettempdir()) / f"fullmag-mcp-runtime-{uid}"
    project_hash = hashlib.sha256(compose_project.encode("utf-8")).hexdigest()[:16]
    target = base / "fullmag-mcp" / project_hash
    _assert_no_symlinks(target, "host MCP secret directory")
    if forbidden_roots:
        _assert_outside_roots(target, forbidden_roots, "host MCP secret directory")
    return target


def wipe_host_secrets(compose_project: str, *, runtime_root: Path | None = None) -> None:
    """Remove host-only ephemeral MCP secrets for one Compose group."""
    try:
        secret_dir = host_secret_dir(compose_project, runtime_root=runtime_root)
    except McpGrantError:
        return
    if secret_dir.exists() and not secret_dir.is_symlink():
        for name in ("control.token", "api-auth.token"):
            candidate = secret_dir / name
            if candidate.exists() or candidate.is_symlink():
                try:
                    candidate.unlink()
                except OSError:
                    pass
        try:
            secret_dir.rmdir()
        except OSError:
            pass


def _default_control_private_writer(
    control,
    relative: str,
    data: bytes,
    *,
    dir_mode: int,
    file_mode: int,
) -> None:
    from docker_build_control import bounded_capture

    path = control.path(relative)
    parent = str(PurePosixPath(path).parent)
    dir_oct = f"{dir_mode:04o}"
    file_oct = f"{file_mode:04o}"
    script = (
        f"umask 077; mkdir -p '{parent}'; "
        f"test \"$(readlink -f '{parent}')\" = '{parent}'; "
        f"chmod {dir_oct} '{parent}'; "
        f"test ! -L '{path}'; "
        f"if test -e '{path}'; then test -f '{path}'; test $(stat -c %h '{path}') = 1; fi; "
        f"t=$(mktemp '{parent}/.mcp.XXXXXXXX'); "
        f"trap 'rm -f -- \"$t\"' EXIT; "
        f"chmod {file_oct} \"$t\"; "
        f"cat > \"$t\"; sync \"$t\"; "
        f"mv -T -- \"$t\" '{path}'; chmod {file_oct} '{path}'; sync '{parent}'"
    )
    result = bounded_capture(control.helper_args(script), data=data, timeout=90)
    if result.returncode != 0:
        raise McpGrantError(
            "Failed to seed private MCP secret/digest file in BuildControl volume"
        )


def _default_control_private_cleaner(
    control,
    relatives: tuple[str, ...],
    directories: tuple[str, ...],
) -> None:
    from docker_build_control import bounded_capture

    lines = ["set -euo pipefail"]
    for rel in relatives:
        path = control.path(rel)
        lines.append(f"if test -e '{path}' -o -L '{path}'; then rm -f -- '{path}'; fi")
    for rel_dir in directories:
        path = control.path(rel_dir)
        lines.append(f"if test -d '{path}' && test ! -L '{path}'; then rmdir -- '{path}' 2>/dev/null || true; fi")
    script = "; ".join(lines)
    result = bounded_capture(control.helper_args(script), data=b"", timeout=90)
    if result.returncode != 0:
        raise McpGrantError("Failed to clear MCP secret files from BuildControl volume")


def provision_group_secrets(
    control,
    *,
    compose_project: str,
    runtime_root: Path | None = None,
    forbidden_roots: Sequence[Path] = (),
    volume_writer: Callable[..., None] | None = None,
) -> dict[str, object]:
    """Mint per-start 256-bit MCP secrets and deliver hash-only digests to backend."""
    writer = _default_control_private_writer if volume_writer is None else volume_writer
    secret_dir = host_secret_dir(
        compose_project, runtime_root=runtime_root, forbidden_roots=forbidden_roots
    )
    _ensure_private_dir(secret_dir.parent, "host MCP runtime parent")
    _ensure_private_dir(secret_dir, "host MCP secret directory")

    control_token = secrets.token_hex(32)
    api_auth_token = secrets.token_hex(32)
    gateway_token = secrets.token_hex(32)

    control_sha256 = hashlib.sha256(control_token.encode("ascii")).hexdigest()
    gateway_sha256 = hashlib.sha256(gateway_token.encode("ascii")).hexdigest()
    api_auth_sha256 = hashlib.sha256(api_auth_token.encode("ascii")).hexdigest()

    # Host-only plaintext files (0600, never mounted into containers).
    _write_private_file(secret_dir / "control.token", (control_token + "\n").encode("ascii"), "control.token")
    _write_private_file(secret_dir / "api-auth.token", (api_auth_token + "\n").encode("ascii"), "api-auth.token")

    # Container control-volume files (backend gets SHA-256 digests for control & gateway!).
    writer(control, BACKEND_API_AUTH_RELATIVE, (api_auth_token + "\n").encode("ascii"), dir_mode=0o700, file_mode=0o600)
    writer(control, BACKEND_CONTROL_SHA256_RELATIVE, (control_sha256 + "\n").encode("ascii"), dir_mode=0o700, file_mode=0o600)
    writer(control, BACKEND_GATEWAY_SHA256_RELATIVE, (gateway_sha256 + "\n").encode("ascii"), dir_mode=0o700, file_mode=0o600)
    writer(control, FRONTEND_GATEWAY_RELATIVE, (gateway_token + "\n").encode("ascii"), dir_mode=0o750, file_mode=0o600)

    # Return strictly non-secret metadata only.
    return {
        "schema": "fullmag.mcp-secret-delivery.v1",
        "compose_project": compose_project,
        "profile": MCP_PROFILE_OBSERVER_V1,
        "control_token_sha256": control_sha256,
        "gateway_token_sha256": gateway_sha256,
        "api_auth_token_sha256": api_auth_sha256,
        "backend_api_auth_file": BACKEND_API_AUTH_CONTAINER_PATH,
        "backend_control_sha256_file": BACKEND_CONTROL_SHA256_CONTAINER_PATH,
        "backend_gateway_sha256_file": BACKEND_GATEWAY_SHA256_CONTAINER_PATH,
        "frontend_gateway_file": FRONTEND_GATEWAY_CONTAINER_PATH,
    }


def clear_group_secrets(
    control,
    *,
    compose_project: str,
    runtime_root: Path | None = None,
    volume_cleaner: Callable[..., None] | None = None,
) -> None:
    """Clear MCP secret/digest files from BuildControl volume and host runtime tmpfs."""
    cleaner = _default_control_private_cleaner if volume_cleaner is None else volume_cleaner
    relatives = (
        BACKEND_API_AUTH_RELATIVE,
        BACKEND_CONTROL_SHA256_RELATIVE,
        BACKEND_GATEWAY_SHA256_RELATIVE,
        FRONTEND_GATEWAY_RELATIVE,
    )
    directories = (BACKEND_MCP_DIR_RELATIVE,)
    cleaner(control, relatives, directories)
    wipe_host_secrets(compose_project, runtime_root=runtime_root)


def reconcile_off_secrets(
    control,
    *,
    compose_project: str,
    prior_mcp_profile: str = MCP_PROFILE_OFF,
    runtime_root: Path | None = None,
    volume_cleaner: Callable[..., None] | None = None,
) -> bool:
    """Ensure off mode wipes host tmpfs AND any stale BuildControl volume secrets.

    Clears BuildControl volume files even if host tmpfs disappeared across a
    reboot whenever prior config used observer.v1, a custom cleaner is supplied,
    host tmpfs still existed, or control is a real live BuildControl volume.
    Returns True if volume cleanup ran.
    """
    had_host = host_secret_dir(compose_project, runtime_root=runtime_root).exists()
    is_real_control = type(control).__name__ == "BuildControl"
    should_clean_volume = (
        volume_cleaner is not None
        or had_host
        or prior_mcp_profile == MCP_PROFILE_OBSERVER_V1
        or is_real_control
    )
    if should_clean_volume:
        clear_group_secrets(
            control,
            compose_project=compose_project,
            runtime_root=runtime_root,
            volume_cleaner=volume_cleaner,
        )
        return True
    wipe_host_secrets(compose_project, runtime_root=runtime_root)
    return False


def _container_env_map(observed: Mapping[str, object]) -> dict[str, str]:
    config = observed.get("Config")
    env_list = config.get("Env") if isinstance(config, Mapping) else None
    result: dict[str, str] = {}
    if isinstance(env_list, list):
        for entry in env_list:
            if isinstance(entry, str) and "=" in entry:
                key, value = entry.split("=", 1)
                result[key] = value
    return result


def validate_grant_target(
    identity: Mapping[str, str],
    observed_container: Mapping[str, object] | None,
    *,
    expected_project: str | None = None,
    registry_record: Mapping[str, object] | None = None,
) -> dict[str, str]:
    """Validate ownership, running backend state, observer.v1 profile, and REST auth."""
    import docker_mcp_checks as mcp_checks
    from docker_build_control import BuildControlError

    try:
        mcp_checks.validate_group_ownership(
            identity,
            expected_project=expected_project,
            observed_container=observed_container,
            registry_record=registry_record,
        )
    except BuildControlError as error:
        raise McpGrantError(str(error)) from error

    if observed_container is None:
        raise McpGrantError(
            "Selected group has no running backend container; grant control never starts containers"
        )
    state = observed_container.get("State")
    if not isinstance(state, Mapping) or state.get("Running") is not True:
        raise McpGrantError(
            "Selected group backend container is not running; grant control requires an active backend"
        )
    if (
        state.get("Paused") is True
        or state.get("Restarting") is True
        or state.get("Dead") is True
        or state.get("OOMKilled") is True
    ):
        raise McpGrantError("Selected group backend container is in an unhealthy state")

    env_map = _container_env_map(observed_container)
    profile = env_map.get("FULLMAG_MCP_PROFILE", MCP_PROFILE_OFF)
    if profile != MCP_PROFILE_OBSERVER_V1:
        raise McpGrantError(
            f"Selected group does not have FULLMAG_MCP_PROFILE=observer.v1 enabled (observed {profile!r}); "
            "unenabled groups never receive observer grants or mode changes"
        )
    if not env_map.get("FULLMAG_API_AUTH_TOKEN_FILE") and not env_map.get("FULLMAG_API_AUTH_TOKEN"):
        raise McpGrantError(
            "Selected group lacks REST authentication configuration (FULLMAG_API_AUTH_TOKEN_FILE)"
        )
    control_socket = env_map.get("FULLMAG_MCP_CONTROL_SOCKET", DEFAULT_CONTROL_SOCKET).strip()
    if not control_socket.startswith("/") or ".." in PurePosixPath(control_socket).parts:
        raise McpGrantError("Selected group has an invalid FULLMAG_MCP_CONTROL_SOCKET path")

    backend_id = observed_container.get("Id")
    if not isinstance(backend_id, str) or len(backend_id) != 64:
        raise McpGrantError("Observed backend container lacks a valid full container ID")
    return {
        "backend_id": backend_id,
        "control_socket": control_socket,
        "compose_project": identity["project_name"],
    }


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


def deliver_issued_token(
    response_doc: Mapping[str, object],
    *,
    token_out_file: Path | None = None,
    token_out_fd: int | None = None,
    forbidden_roots: Sequence[Path] = (),
) -> dict[str, object]:
    """Write the one-shot bearer_token to 0600 file or private FD and strip it from output."""
    if (token_out_file is None) == (token_out_fd is None):
        raise McpGrantError("Specify exactly one of --token-out-file or --token-out-fd")
    bearer = response_doc.get("bearer_token")
    if not isinstance(bearer, str) or not bearer or "\r" in bearer or "\n" in bearer:
        raise McpGrantError("Control response did not include a valid one-shot bearer_token")

    sanitized = {k: v for k, v in response_doc.items() if k != "bearer_token"}
    if token_out_file is not None:
        out_path = Path(token_out_file)
        if not out_path.is_absolute():
            out_path = (Path.cwd() / out_path).resolve(strict=False)
        _assert_no_symlinks(out_path, "--token-out-file")
        if forbidden_roots:
            _assert_outside_roots(out_path, forbidden_roots, "--token-out-file")
        out_path.parent.mkdir(parents=True, mode=0o700, exist_ok=True)
        _write_private_file(out_path, (bearer + "\n").encode("ascii"), "--token-out-file")
        sanitized["token_delivered_to"] = {"kind": "file", "path": str(out_path), "mode": "0600"}
    else:
        assert token_out_fd is not None
        if type(token_out_fd) is not int or token_out_fd <= 2:
            raise McpGrantError("--token-out-fd must be an open file descriptor > 2 (never stdin/stdout/stderr)")
        raw = (bearer + "\n").encode("ascii")
        view = memoryview(raw)
        try:
            while view:
                written = os.write(token_out_fd, view)
                view = view[written:]
        except OSError as error:
            raise McpGrantError(f"Cannot write bearer token to fd {token_out_fd}: {error}") from error
        sanitized["token_delivered_to"] = {"kind": "fd", "fd": token_out_fd}
    return sanitized


def _parse_permissions(raw: str | Sequence[str] | None) -> list[str] | None:
    if raw is None or raw == "":
        return None
    if isinstance(raw, str):
        items = [part.strip() for part in raw.split(",") if part.strip()]
    else:
        items = [str(part).strip() for part in raw if str(part).strip()]
    if not items:
        return None
    invalid = [item for item in items if item not in OBSERVER_PERMISSION_SET]
    if invalid:
        raise McpGrantError(f"Unknown observer permissions: {', '.join(invalid)}")
    if "session.read" not in items:
        raise McpGrantError("Observer permissions must include 'session.read'")
    return list(dict.fromkeys(items))


def _parse_ttl(raw: int | str | None) -> int | None:
    if raw is None or raw == "":
        return None
    try:
        ttl = int(raw)
    except (TypeError, ValueError) as error:
        raise McpGrantError(f"Invalid ttl_seconds: {raw!r}") from error
    if not (MIN_TTL_SECONDS <= ttl <= MAX_TTL_SECONDS):
        raise McpGrantError(
            f"ttl_seconds must be between {MIN_TTL_SECONDS} and {MAX_TTL_SECONDS}"
        )
    return ttl


def _resolve_live_grant_context(args) -> tuple[dict[str, str], str, tuple[Path, ...]]:
    import fullmag_storage as storage
    import docker_mcp_checks as mcp_checks
    from docker_build_control import BuildControl, require_host
    from docker_compose_identity import compose_project_identity

    require_host()
    selected = Path(args.source_root).resolve(strict=True)
    layout = storage.resolve_layout(selected, "docker-all-gpu")
    identity = compose_project_identity(layout)
    registry_record = mcp_checks._read_worktree_registry_record(layout)
    control = BuildControl(identity["project_name"], identity=identity)
    observed = mcp_checks._select_backend_container(control)
    target = validate_grant_target(
        identity,
        observed,
        expected_project=getattr(args, "expected_project", None),
        registry_record=registry_record,
    )
    # Verify active REST authentication before sending control credentials.
    probe_rest_auth_connectivity(target["backend_id"])

    forbidden = [selected]
    if isinstance(layout.get("storage_root"), str) and layout["storage_root"]:
        forbidden.append(Path(layout["storage_root"]))
    if isinstance(layout.get("repo_root"), str) and layout["repo_root"]:
        forbidden.append(Path(layout["repo_root"]))

    secret_dir = host_secret_dir(target["compose_project"], forbidden_roots=forbidden)
    control_token = _read_private_hex_token(secret_dir / "control.token", "host control.token")
    return target, control_token, tuple(forbidden)


def run_grant_action(action: str, args) -> dict[str, object]:
    from docker_engine_inventory import managed_engine

    @managed_engine
    def _execute() -> dict[str, object]:
        target, control_token, forbidden = _resolve_live_grant_context(args)
        if action == "mcp-grant-preview":
            session_id = str(getattr(args, "session_id", "")).strip()
            if not session_id:
                raise McpGrantError("--session-id is required for mcp-grant-preview")
            req: dict[str, object] = {
                "v": CONTROL_WIRE_VERSION,
                "control_token": control_token,
                "op": "preview",
                "session_id": session_id,
            }
            principal_id = getattr(args, "principal_id", None)
            if isinstance(principal_id, str) and principal_id.strip():
                req["principal_id"] = principal_id.strip()
            ttl = _parse_ttl(getattr(args, "ttl_seconds", None))
            if ttl is not None:
                req["ttl_seconds"] = ttl
            perms = _parse_permissions(getattr(args, "permissions", None))
            if perms is not None:
                req["permissions"] = perms
            return execute_grant_op(
                req,
                backend_id=target["backend_id"],
                control_socket=target["control_socket"],
            )

        if action == "mcp-grant-issue":
            token_out_file = getattr(args, "token_out_file", None)
            token_out_fd = getattr(args, "token_out_fd", None)
            if (token_out_file is None) == (token_out_fd is None):
                raise McpGrantError("mcp-grant-issue requires exactly one of --token-out-file or --token-out-fd")
            req = {
                "v": CONTROL_WIRE_VERSION,
                "control_token": control_token,
                "op": "issue",
                "principal_id": str(args.principal_id).strip(),
                "session_id": str(args.session_id).strip(),
                "expected_api_instance_id": str(args.expected_api_instance_id).strip(),
                "expected_session_epoch": str(args.expected_session_epoch).strip(),
                "expected_request_scope_epoch": str(args.expected_request_scope_epoch).strip(),
            }
            for key in ("principal_id", "session_id", "expected_api_instance_id",
                        "expected_session_epoch", "expected_request_scope_epoch"):
                if not req[key]:
                    raise McpGrantError(f"{key} must be non-empty")
            preview_id = getattr(args, "preview_id", None)
            if isinstance(preview_id, str) and preview_id.strip():
                req["preview_id"] = preview_id.strip()
            ttl = _parse_ttl(getattr(args, "ttl_seconds", None))
            if ttl is not None:
                req["ttl_seconds"] = ttl
            perms = _parse_permissions(getattr(args, "permissions", None))
            if perms is not None:
                req["permissions"] = perms
            resp = execute_grant_op(
                req,
                backend_id=target["backend_id"],
                control_socket=target["control_socket"],
            )
            return deliver_issued_token(
                resp,
                token_out_file=Path(token_out_file) if token_out_file is not None else None,
                token_out_fd=token_out_fd,
                forbidden_roots=forbidden,
            )

        if action == "mcp-grant-list":
            req = {
                "v": CONTROL_WIRE_VERSION,
                "control_token": control_token,
                "op": "list",
            }
            return execute_grant_op(
                req,
                backend_id=target["backend_id"],
                control_socket=target["control_socket"],
            )

        if action == "mcp-grant-revoke":
            grant_id = getattr(args, "grant_id", None)
            revoke_all = bool(getattr(args, "all", False))
            has_id = isinstance(grant_id, str) and bool(grant_id.strip())
            if has_id == revoke_all:
                raise McpGrantError("mcp-grant-revoke requires exactly one of --grant-id or --all")
            req = {
                "v": CONTROL_WIRE_VERSION,
                "control_token": control_token,
                "op": "revoke",
            }
            if has_id:
                req["grant_id"] = grant_id.strip()
            else:
                req["all"] = True
            return execute_grant_op(
                req,
                backend_id=target["backend_id"],
                control_socket=target["control_socket"],
            )

        raise McpGrantError(f"Unsupported grant action: {action!r}")

    return _execute()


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


if __name__ == "__main__":
    raise SystemExit(_container_client_main(sys.argv[1:]))
