"""Zero-leak MCP secret provisioning, ephemeral tmpfs validation, and Compose env overlay."""
from __future__ import annotations

from collections.abc import Callable, Mapping, Sequence
import hashlib
import os
from pathlib import Path, PurePosixPath
import re
import secrets
import stat
import sys
import tempfile


MCP_PROFILE_OFF = "off"
MCP_PROFILE_OBSERVER_V1 = "observer.v1"
ALLOWED_MCP_PROFILES = frozenset({MCP_PROFILE_OFF, MCP_PROFILE_OBSERVER_V1})
MCP_WIRE_PROFILE_MODERN_2026 = "modern-2026"
MCP_WIRE_PROFILE_DUAL_LEGACY_2025 = "dual-legacy-2025"
ALLOWED_MCP_WIRE_PROFILES = frozenset({
    MCP_WIRE_PROFILE_MODERN_2026,
    MCP_WIRE_PROFILE_DUAL_LEGACY_2025,
})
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

_HEX64_RE = re.compile(r"^[0-9a-f]{64}$")
_EPHEMERAL_TMPFS_TYPES = frozenset({"tmpfs", "ramfs"})

_BACKEND_MCP_ENV_KEYS = (
    "FULLMAG_MCP_WIRE_PROFILE",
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


def validate_mcp_wire_profile(raw: object) -> str:
    """Validate optional MCP wire protocol profile; omitted/empty defaults to modern-2026."""
    if raw is None or raw == "":
        return MCP_WIRE_PROFILE_MODERN_2026
    if not isinstance(raw, str) or raw not in ALLOWED_MCP_WIRE_PROFILES:
        raise McpGrantError(
            f"Unsupported MCP wire profile {raw!r}; expected one of: modern-2026, dual-legacy-2025"
        )
    return raw


def retained_mcp_wire_profile(document: Mapping[str, object]) -> str:
    """Read and validate the retained MCP wire profile from a Compose document."""
    services = document.get("services") if isinstance(document, Mapping) else None
    backend = services.get("backend") if isinstance(services, Mapping) else None
    env = backend.get("environment") if isinstance(backend, Mapping) else None
    if not isinstance(env, Mapping):
        return MCP_WIRE_PROFILE_MODERN_2026
    raw = env.get("FULLMAG_MCP_WIRE_PROFILE")
    if raw is None or raw == "":
        return MCP_WIRE_PROFILE_MODERN_2026
    return validate_mcp_wire_profile(raw)


def apply_mcp_compose_environment(
    document: dict,
    *,
    mcp_profile: str,
    port: int,
    mcp_wire_profile: str | None = None,
) -> None:
    """Apply ONLY non-secret MCP config paths/flags to rendered Compose services."""
    profile = validate_mcp_profile(mcp_profile)
    wire_profile = validate_mcp_wire_profile(mcp_wire_profile)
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
            "FULLMAG_MCP_WIRE_PROFILE": wire_profile,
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


def _unescape_mountinfo_path(raw: str) -> str:
    return (
        raw.replace("\\040", " ")
        .replace("\\011", "\t")
        .replace("\\012", "\n")
        .replace("\\134", "\\")
    )


def _filesystem_type_for_path(path: Path) -> str | None:
    """Resolve the Linux mount filesystem type for path (or its nearest existing ancestor)."""
    if sys.platform != "linux":
        return None
    anchor = path
    while not anchor.exists() and anchor != anchor.parent:
        anchor = anchor.parent
    try:
        resolved = str(anchor.resolve(strict=True))
    except OSError:
        resolved = str(anchor)
    try:
        lines = Path("/proc/self/mountinfo").read_text(encoding="utf-8", errors="replace").splitlines()
    except OSError:
        return None
    best_len = -1
    best_fs: str | None = None
    for line in lines:
        before, sep, after = line.partition(" - ")
        if not sep:
            continue
        before_parts = before.split()
        after_parts = after.split()
        if len(before_parts) < 5 or not after_parts:
            continue
        mountpoint = _unescape_mountinfo_path(before_parts[4])
        fstype = after_parts[0]
        if mountpoint == "/":
            matches = resolved.startswith("/")
        else:
            matches = resolved == mountpoint or resolved.startswith(mountpoint + "/")
        if matches and len(mountpoint) >= best_len:
            best_len = len(mountpoint)
            best_fs = fstype
    return best_fs


def _assert_ephemeral_tmpfs(
    path: Path,
    *,
    allow_non_tmpfs_for_tests: bool = False,
    fs_type_fn: Callable[[Path], str | None] | None = None,
) -> None:
    if allow_non_tmpfs_for_tests or sys.platform != "linux":
        return
    probe = _filesystem_type_for_path if fs_type_fn is None else fs_type_fn
    fstype = probe(path)
    if fstype not in _EPHEMERAL_TMPFS_TYPES:
        raise McpGrantError(
            f"Host MCP secret directory {path} must reside on an ephemeral tmpfs/ramfs mount "
            f"(observed filesystem type {fstype!r}); set XDG_RUNTIME_DIR to a tmpfs mount"
        )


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
    allow_non_tmpfs_for_tests: bool = False,
    require_tmpfs: bool = True,
    fs_type_fn: Callable[[Path], str | None] | None = None,
) -> Path:
    """Resolve the host-only ephemeral tmpfs runtime directory for one Compose group."""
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
    if require_tmpfs:
        _assert_ephemeral_tmpfs(
            base,
            allow_non_tmpfs_for_tests=allow_non_tmpfs_for_tests,
            fs_type_fn=fs_type_fn,
        )
    return target


def wipe_host_secrets(
    compose_project: str,
    *,
    runtime_root: Path | None = None,
    allow_non_tmpfs_for_tests: bool = False,
    fs_type_fn: Callable[[Path], str | None] | None = None,
) -> None:
    """Remove host-only ephemeral MCP secrets and fail loudly on any cleanup error."""
    secret_dir = host_secret_dir(
        compose_project,
        runtime_root=runtime_root,
        allow_non_tmpfs_for_tests=allow_non_tmpfs_for_tests,
        require_tmpfs=False,
        fs_type_fn=fs_type_fn,
    )
    if not secret_dir.exists() and not secret_dir.is_symlink():
        return
    if secret_dir.is_symlink():
        raise McpGrantError(f"Refusing to wipe symlinked host MCP secret directory: {secret_dir}")
    errors: list[str] = []
    for name in ("control.token", "api-auth.token"):
        candidate = secret_dir / name
        if candidate.exists() or candidate.is_symlink():
            try:
                candidate.unlink()
            except FileNotFoundError:
                pass
            except OSError as error:
                errors.append(f"{name}: {error}")
    if errors:
        raise McpGrantError("Failed to wipe host MCP secrets: " + "; ".join(errors))
    try:
        secret_dir.rmdir()
    except FileNotFoundError:
        pass
    except OSError as error:
        raise McpGrantError(f"Failed to wipe host MCP secret directory {secret_dir}: {error}") from error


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
        lines.append(
            f"if test -d '{path}' && test ! -L '{path}'; then rmdir -- '{path}' 2>/dev/null || true; fi"
        )
    script = "; ".join(lines)
    result = bounded_capture(control.helper_args(script), data=b"", timeout=90)
    if result.returncode != 0:
        raise McpGrantError("Failed to clear MCP secret files from BuildControl volume")


def clear_group_secrets(
    control,
    *,
    compose_project: str,
    runtime_root: Path | None = None,
    volume_cleaner: Callable[..., None] | None = None,
    allow_non_tmpfs_for_tests: bool = False,
    fs_type_fn: Callable[[Path], str | None] | None = None,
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
    errors: list[str] = []
    try:
        cleaner(control, relatives, directories)
    except Exception as error:
        errors.append(f"volume cleanup failed: {error}")
    try:
        wipe_host_secrets(
            compose_project,
            runtime_root=runtime_root,
            allow_non_tmpfs_for_tests=allow_non_tmpfs_for_tests,
            fs_type_fn=fs_type_fn,
        )
    except Exception as error:
        errors.append(f"host cleanup failed: {error}")
    if errors:
        raise McpGrantError("; ".join(errors))


def provision_group_secrets(
    control,
    *,
    compose_project: str,
    runtime_root: Path | None = None,
    forbidden_roots: Sequence[Path] = (),
    volume_writer: Callable[..., None] | None = None,
    volume_cleaner: Callable[..., None] | None = None,
    allow_non_tmpfs_for_tests: bool = False,
    fs_type_fn: Callable[[Path], str | None] | None = None,
) -> dict[str, object]:
    """Mint per-start 256-bit MCP secrets and deliver hash-only digests to backend.

    On any partial provisioning error, compensates immediately by wiping host
    files and cleaning any written BuildControl volume files before re-raising.
    """
    writer = _default_control_private_writer if volume_writer is None else volume_writer
    secret_dir = host_secret_dir(
        compose_project,
        runtime_root=runtime_root,
        forbidden_roots=forbidden_roots,
        allow_non_tmpfs_for_tests=allow_non_tmpfs_for_tests,
        fs_type_fn=fs_type_fn,
    )

    control_token = secrets.token_hex(32)
    api_auth_token = secrets.token_hex(32)
    gateway_token = secrets.token_hex(32)

    control_sha256 = hashlib.sha256(control_token.encode("ascii")).hexdigest()
    gateway_sha256 = hashlib.sha256(gateway_token.encode("ascii")).hexdigest()
    api_auth_sha256 = hashlib.sha256(api_auth_token.encode("ascii")).hexdigest()

    wrote_volume = False
    try:
        _ensure_private_dir(secret_dir.parent, "host MCP runtime parent")
        _ensure_private_dir(secret_dir, "host MCP secret directory")

        # Host-only plaintext files (0600 on ephemeral tmpfs, never mounted into containers).
        _write_private_file(
            secret_dir / "control.token",
            (control_token + "\n").encode("ascii"),
            "control.token",
        )
        _write_private_file(
            secret_dir / "api-auth.token",
            (api_auth_token + "\n").encode("ascii"),
            "api-auth.token",
        )

        # Container control-volume files (backend gets SHA-256 digests for control & gateway!).
        wrote_volume = True
        writer(
            control,
            BACKEND_API_AUTH_RELATIVE,
            (api_auth_token + "\n").encode("ascii"),
            dir_mode=0o700,
            file_mode=0o600,
        )
        writer(
            control,
            BACKEND_CONTROL_SHA256_RELATIVE,
            (control_sha256 + "\n").encode("ascii"),
            dir_mode=0o700,
            file_mode=0o600,
        )
        writer(
            control,
            BACKEND_GATEWAY_SHA256_RELATIVE,
            (gateway_sha256 + "\n").encode("ascii"),
            dir_mode=0o700,
            file_mode=0o600,
        )
        writer(
            control,
            FRONTEND_GATEWAY_RELATIVE,
            (gateway_token + "\n").encode("ascii"),
            dir_mode=0o750,
            file_mode=0o600,
        )
    except Exception as original_error:
        rollback_errors: list[str] = []
        if wrote_volume and (volume_cleaner is not None or volume_writer is None):
            cleaner = _default_control_private_cleaner if volume_cleaner is None else volume_cleaner
            try:
                cleaner(
                    control,
                    (
                        BACKEND_API_AUTH_RELATIVE,
                        BACKEND_CONTROL_SHA256_RELATIVE,
                        BACKEND_GATEWAY_SHA256_RELATIVE,
                        FRONTEND_GATEWAY_RELATIVE,
                    ),
                    (BACKEND_MCP_DIR_RELATIVE,),
                )
            except Exception as rb_err:
                rollback_errors.append(f"volume rollback failed: {rb_err}")
        try:
            wipe_host_secrets(
                compose_project,
                runtime_root=runtime_root,
                allow_non_tmpfs_for_tests=allow_non_tmpfs_for_tests,
                fs_type_fn=fs_type_fn,
            )
        except Exception as rb_err:
            rollback_errors.append(f"host rollback failed: {rb_err}")
        if rollback_errors:
            raise McpGrantError(
                f"MCP secret provisioning failed ({original_error}); "
                + "; ".join(rollback_errors)
            ) from original_error
        raise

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


def reconcile_off_secrets(
    control,
    *,
    compose_project: str,
    prior_mcp_profile: str = MCP_PROFILE_OFF,
    runtime_root: Path | None = None,
    volume_cleaner: Callable[..., None] | None = None,
    allow_non_tmpfs_for_tests: bool = False,
    fs_type_fn: Callable[[Path], str | None] | None = None,
) -> bool:
    """Ensure off mode wipes host tmpfs AND any stale BuildControl volume secrets.

    Clears BuildControl volume files even if host tmpfs disappeared across a
    reboot whenever prior config used observer.v1, a custom cleaner is supplied,
    host tmpfs still existed, or control is a real live BuildControl volume.
    """
    had_host = host_secret_dir(
        compose_project,
        runtime_root=runtime_root,
        allow_non_tmpfs_for_tests=allow_non_tmpfs_for_tests,
        require_tmpfs=False,
        fs_type_fn=fs_type_fn,
    ).exists()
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
            allow_non_tmpfs_for_tests=allow_non_tmpfs_for_tests,
            fs_type_fn=fs_type_fn,
        )
        return True
    wipe_host_secrets(
        compose_project,
        runtime_root=runtime_root,
        allow_non_tmpfs_for_tests=allow_non_tmpfs_for_tests,
        fs_type_fn=fs_type_fn,
    )
    return False
