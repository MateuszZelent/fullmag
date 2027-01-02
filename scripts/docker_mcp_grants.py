#!/usr/bin/env python3
"""Host MCP grant control operator commands, token delivery, and CLI entrypoint.

Cohesively split across:
- `docker_mcp_secrets.py`: ephemeral tmpfs secret store, hash-only backend
  provisioning/compensation, and zero-secret Compose env overlay.
- `docker_mcp_socket_client.py`: trusted backend Unix socket client and REST
  auth connectivity preflight.
- `docker_mcp_grants.py`: operator actions (`preview`, `issue` with auto-revoke
  on delivery failure, `list`, `revoke`), opaque base64url UTF-8 decoding, and
  `--container-client` executable entrypoint.
"""
from __future__ import annotations

import base64
from collections.abc import Callable, Mapping, Sequence
import os
from pathlib import Path, PurePosixPath
import re
import sys

# Re-exported cohesive helpers (S01 decomposition) for caller/test compatibility.
from docker_mcp_secrets import (
    ALLOWED_MCP_PROFILES,
    ALLOWED_MCP_WIRE_PROFILES,
    BACKEND_API_AUTH_CONTAINER_PATH,
    BACKEND_API_AUTH_HELPER_SNIPPET,
    BACKEND_API_AUTH_RELATIVE,
    BACKEND_CONTROL_SHA256_CONTAINER_PATH,
    BACKEND_CONTROL_SHA256_RELATIVE,
    BACKEND_GATEWAY_SHA256_CONTAINER_PATH,
    BACKEND_GATEWAY_SHA256_RELATIVE,
    BACKEND_MCP_DIR_RELATIVE,
    DEFAULT_CONTROL_SOCKET,
    FRONTEND_GATEWAY_CONTAINER_PATH,
    FRONTEND_GATEWAY_RELATIVE,
    MCP_PROFILE_OBSERVER_V1,
    MCP_PROFILE_OFF,
    MCP_WIRE_PROFILE_DUAL_LEGACY_2025,
    MCP_WIRE_PROFILE_MODERN_2026,
    McpGrantError,
    _assert_no_symlinks,
    _assert_outside_roots,
    _filesystem_type_for_path,
    _read_private_hex_token,
    _write_private_file,
    apply_mcp_compose_environment,
    clear_group_secrets as _clear_group_secrets_impl,
    host_secret_dir as _host_secret_dir_impl,
    provision_group_secrets as _provision_group_secrets_impl,
    reconcile_off_secrets as _reconcile_off_secrets_impl,
    retained_mcp_profile,
    retained_mcp_wire_profile,
    validate_mcp_profile,
    validate_mcp_wire_profile,
    wipe_host_secrets as _wipe_host_secrets_impl,
)
from docker_mcp_socket_client import (
    CONTROL_SOCKET_TIMEOUT_SECONDS,
    CONTROL_WIRE_VERSION,
    MAX_CONTROL_REQUEST_BYTES,
    MAX_CONTROL_RESPONSE_BYTES,
    _REST_AUTH_PROBE_SCRIPT,
    _container_client_main,
    _docker_exec_transport,
    container_client_roundtrip,
    execute_grant_op as _execute_grant_op_impl,
    probe_rest_auth_connectivity,
    validate_rest_auth_probe_result,
)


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

_B64URL_RE = re.compile(r"^[A-Za-z0-9_-]{1,512}$")


def host_secret_dir(
    compose_project: str,
    *,
    runtime_root: Path | None = None,
    forbidden_roots: Sequence[Path] = (),
    allow_non_tmpfs_for_tests: bool = False,
    require_tmpfs: bool = True,
) -> Path:
    return _host_secret_dir_impl(
        compose_project,
        runtime_root=runtime_root,
        forbidden_roots=forbidden_roots,
        allow_non_tmpfs_for_tests=allow_non_tmpfs_for_tests,
        require_tmpfs=require_tmpfs,
        fs_type_fn=_filesystem_type_for_path,
    )


def wipe_host_secrets(
    compose_project: str,
    *,
    runtime_root: Path | None = None,
    allow_non_tmpfs_for_tests: bool = False,
) -> None:
    _wipe_host_secrets_impl(
        compose_project,
        runtime_root=runtime_root,
        allow_non_tmpfs_for_tests=allow_non_tmpfs_for_tests,
        fs_type_fn=_filesystem_type_for_path,
    )


def clear_group_secrets(
    control,
    *,
    compose_project: str,
    runtime_root: Path | None = None,
    volume_cleaner: Callable[..., None] | None = None,
    allow_non_tmpfs_for_tests: bool = False,
) -> None:
    _clear_group_secrets_impl(
        control,
        compose_project=compose_project,
        runtime_root=runtime_root,
        volume_cleaner=volume_cleaner,
        allow_non_tmpfs_for_tests=allow_non_tmpfs_for_tests,
        fs_type_fn=_filesystem_type_for_path,
    )


def provision_group_secrets(
    control,
    *,
    compose_project: str,
    runtime_root: Path | None = None,
    forbidden_roots: Sequence[Path] = (),
    volume_writer: Callable[..., None] | None = None,
    volume_cleaner: Callable[..., None] | None = None,
    allow_non_tmpfs_for_tests: bool = False,
) -> dict[str, object]:
    return _provision_group_secrets_impl(
        control,
        compose_project=compose_project,
        runtime_root=runtime_root,
        forbidden_roots=forbidden_roots,
        volume_writer=volume_writer,
        volume_cleaner=volume_cleaner,
        allow_non_tmpfs_for_tests=allow_non_tmpfs_for_tests,
        fs_type_fn=_filesystem_type_for_path,
    )


def reconcile_off_secrets(
    control,
    *,
    compose_project: str,
    prior_mcp_profile: str = MCP_PROFILE_OFF,
    runtime_root: Path | None = None,
    volume_cleaner: Callable[..., None] | None = None,
    allow_non_tmpfs_for_tests: bool = False,
) -> bool:
    return _reconcile_off_secrets_impl(
        control,
        compose_project=compose_project,
        prior_mcp_profile=prior_mcp_profile,
        runtime_root=runtime_root,
        volume_cleaner=volume_cleaner,
        allow_non_tmpfs_for_tests=allow_non_tmpfs_for_tests,
        fs_type_fn=_filesystem_type_for_path,
    )


def execute_grant_op(
    request_doc: Mapping[str, object],
    *,
    backend_id: str,
    control_socket: str = DEFAULT_CONTROL_SOCKET,
    transport: Callable[[str, str, bytes], bytes] | None = None,
) -> dict[str, object]:
    send = _docker_exec_transport if transport is None else transport
    return _execute_grant_op_impl(
        request_doc,
        backend_id=backend_id,
        control_socket=control_socket,
        transport=send,
    )


def decode_opaque_b64url(raw: str, label: str) -> str:
    """Decode an unambiguous unpadded base64url UTF-8 opaque identifier."""
    if not isinstance(raw, str) or not _B64URL_RE.fullmatch(raw):
        raise McpGrantError(f"{label} base64url encoding is malformed or exceeds 512 chars")
    padded = raw + "=" * (-len(raw) % 4)
    try:
        decoded_bytes = base64.urlsafe_b64decode(padded.encode("ascii"))
        value = decoded_bytes.decode("utf-8")
    except (ValueError, UnicodeDecodeError) as error:
        raise McpGrantError(f"{label} base64url payload is not valid UTF-8") from error
    if not value or "\x00" in value or "\r" in value or "\n" in value:
        raise McpGrantError(f"{label} decoded value must be non-empty UTF-8 without NUL/CR/LF")
    return value


def _resolve_opaque_arg(args, plain_attr: str, b64_attr: str, label: str) -> str:
    plain = getattr(args, plain_attr, None)
    encoded = getattr(args, b64_attr, None)
    has_plain = isinstance(plain, str) and bool(plain)
    has_b64 = isinstance(encoded, str) and bool(encoded)
    if has_plain and has_b64:
        raise McpGrantError(f"Specify either --{label} or --{label}-b64, not both")
    if has_b64:
        return decode_opaque_b64url(encoded, label)
    if has_plain:
        value = plain.strip()
        if not value or "\x00" in value or "\r" in value or "\n" in value:
            raise McpGrantError(f"{label} must be non-empty without NUL/CR/LF")
        return value
    raise McpGrantError(f"--{label} (or --{label}-b64) is required")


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
    from docker_build_control import BuildControl, require_host, toolchain_configuration
    from docker_compose_identity import compose_project_identity

    require_host()
    selected = Path(args.source_root).resolve(strict=True)
    layout = storage.resolve_layout(selected, "docker-all-gpu")
    identity = compose_project_identity(layout)
    registry_record = mcp_checks._read_worktree_registry_record(layout)
    # B01: Construct real BuildControl(identity, base_helper_image) sharing P00's
    # pinned toolchain helper lookup (read-only selection, never calls prepare()).
    control = mcp_checks.resolve_existing_group_control(
        selected,
        identity,
        toolchain_config_fn=toolchain_configuration,
        build_control_cls=BuildControl,
    )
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
            session_id = _resolve_opaque_arg(args, "session_id", "session_id_b64", "session-id")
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
            session_id = _resolve_opaque_arg(args, "session_id", "session_id_b64", "session-id")
            session_epoch = _resolve_opaque_arg(
                args, "expected_session_epoch", "expected_session_epoch_b64", "expected-session-epoch"
            )
            scope_epoch = _resolve_opaque_arg(
                args, "expected_request_scope_epoch", "expected_request_scope_epoch_b64", "expected-request-scope-epoch"
            )
            req = {
                "v": CONTROL_WIRE_VERSION,
                "control_token": control_token,
                "op": "issue",
                "principal_id": str(args.principal_id).strip(),
                "session_id": session_id,
                "expected_api_instance_id": str(args.expected_api_instance_id).strip(),
                "expected_session_epoch": session_epoch,
                "expected_request_scope_epoch": scope_epoch,
            }
            for key in ("principal_id", "expected_api_instance_id"):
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
            try:
                return deliver_issued_token(
                    resp,
                    token_out_file=Path(token_out_file) if token_out_file is not None else None,
                    token_out_fd=token_out_fd,
                    forbidden_roots=forbidden,
                )
            except Exception as delivery_error:
                # R05: Auto-revoke a freshly minted grant if token delivery fails.
                grant_obj = resp.get("grant")
                grant_id = grant_obj.get("grant_id") if isinstance(grant_obj, Mapping) else None
                revoke_note = "grant_id unavailable for auto-revoke"
                if isinstance(grant_id, str) and grant_id:
                    try:
                        execute_grant_op(
                            {
                                "v": CONTROL_WIRE_VERSION,
                                "control_token": control_token,
                                "op": "revoke",
                                "grant_id": grant_id,
                            },
                            backend_id=target["backend_id"],
                            control_socket=target["control_socket"],
                        )
                        revoke_note = f"fresh grant {grant_id} automatically revoked"
                    except Exception as revoke_error:
                        revoke_note = f"WARNING: auto-revoke of grant {grant_id} failed ({revoke_error})"
                raise McpGrantError(
                    f"Bearer token delivery failed ({delivery_error}); {revoke_note}"
                ) from delivery_error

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


if __name__ == "__main__":
    raise SystemExit(_container_client_main(sys.argv[1:]))
