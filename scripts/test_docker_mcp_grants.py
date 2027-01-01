"""Unit tests for P03 MCP grant control, zero-leak secret delivery, and container auth readers."""
from __future__ import annotations

import hashlib
import importlib.util
import io
import json
import os
from pathlib import Path
import shutil
import socket
import stat
import subprocess
import sys
import tempfile
import threading
from types import SimpleNamespace
import unittest
from unittest import mock

SCRIPTS_DIR = Path(__file__).resolve().parent
REPO_ROOT = SCRIPTS_DIR.parent
if str(SCRIPTS_DIR) not in sys.path:
    sys.path.insert(0, str(SCRIPTS_DIR))


def _load_module(name: str, path: Path):
    spec = importlib.util.spec_from_file_location(name, path)
    assert spec is not None and spec.loader is not None
    module = importlib.util.module_from_spec(spec)
    sys.modules[name] = module
    spec.loader.exec_module(module)
    return module


def _fake_identity(
    project: str = "fullmag-worktree-fullmag-mcp-observer-ad9570eec15b0730",
    source_root: str = "/home/mateuszz/git/worktrees/fullmag-mcp-observer",
) -> dict[str, str]:
    return {
        "project_name": project,
        "project_id": "proj-1234",
        "worktree_id": "fullmag-mcp-observer-ad9570eec15b0730",
        "checkout_kind": "worktree",
        "source_root": source_root,
    }


def _fake_backend_container(
    identity: dict[str, str],
    *,
    running: bool = True,
    mcp_profile: str | None = "observer.v1",
    api_auth_file: str | None = "/opt/fullmag/control/backend/mcp/api-auth.token",
    control_socket: str = "/tmp/fullmag-mcp/ctl.sock",
) -> dict[str, object]:
    env = [
        f"FULLMAG_SOURCE_HOST_ROOT={identity['source_root']}",
        f"FULLMAG_COMPOSE_PROJECT={identity['project_name']}",
    ]
    if mcp_profile is not None:
        env.append(f"FULLMAG_MCP_PROFILE={mcp_profile}")
    if api_auth_file is not None:
        env.append(f"FULLMAG_API_AUTH_TOKEN_FILE={api_auth_file}")
    if control_socket:
        env.append(f"FULLMAG_MCP_CONTROL_SOCKET={control_socket}")
    return {
        "Id": "a" * 64,
        "Config": {
            "Env": env,
            "Labels": {
                "com.docker.compose.project": identity["project_name"],
                "com.docker.compose.service": "backend",
                "org.fullmag.compose.project": identity["project_name"],
                "org.fullmag.source.project-id": identity["project_id"],
                "org.fullmag.source.worktree-id": identity["worktree_id"],
                "org.fullmag.source.checkout-kind": identity["checkout_kind"],
            },
        },
        "Mounts": [
            {
                "Type": "bind",
                "Source": identity["source_root"],
                "Destination": "/opt/fullmag/source",
                "RW": False,
            }
        ],
        "State": {
            "Running": running,
            "Status": "running" if running else "exited",
            "ExitCode": 0,
            "Paused": False,
            "Restarting": False,
            "Dead": False,
            "OOMKilled": False,
        },
    }


def _fake_registry(identity: dict[str, str]) -> dict[str, object]:
    return {
        "worktree_id": identity["worktree_id"],
        "repo_root": identity["source_root"],
        "state": "active",
    }


class McpProfileAndComposeTests(unittest.TestCase):
    def test_mcp_profile_validation_rejects_unknown_and_defaults_off(self):
        import docker_mcp_grants as grants

        self.assertEqual(grants.validate_mcp_profile(None), "off")
        self.assertEqual(grants.validate_mcp_profile(""), "off")
        self.assertEqual(grants.validate_mcp_profile("off"), "off")
        self.assertEqual(grants.validate_mcp_profile("observer.v1"), "observer.v1")
        for bad in ("admin", "observer.v2", "observer.v1 ", "OFF", "off;id"):
            with self.subTest(bad=bad), self.assertRaises(grants.McpGrantError):
                grants.validate_mcp_profile(bad)
        self.assertEqual(
            grants.OBSERVER_PERMISSIONS,
            (
                "session.read",
                "model.summary",
                "script.metadata",
                "execution.read",
                "solver.read",
                "performance.read",
                "diagnostics.summary",
                "results.summary",
            ),
        )
        self.assertEqual(
            grants._parse_permissions("session.read,model.summary,script.metadata,diagnostics.summary,results.summary"),
            ["session.read", "model.summary", "script.metadata", "diagnostics.summary", "results.summary"],
        )
        with self.assertRaisesRegex(grants.McpGrantError, "Unknown observer permissions"):
            grants._parse_permissions("session.read,model.read")

    def test_compose_environment_has_zero_secrets_and_isolates_frontend(self):
        import docker_mcp_grants as grants

        doc = {
            "services": {
                "backend": {"environment": {"FULLMAG_DOCKER_ROLE": "backend"}},
                "frontend": {"environment": {"FULLMAG_DOCKER_ROLE": "frontend"}},
            }
        }
        grants.apply_mcp_compose_environment(doc, mcp_profile="observer.v1", port=3271)
        backend_env = doc["services"]["backend"]["environment"]
        frontend_env = doc["services"]["frontend"]["environment"]

        self.assertEqual(backend_env["FULLMAG_MCP_PROFILE"], "observer.v1")
        self.assertEqual(backend_env["FULLMAG_MCP_PUBLIC_PORT"], "3271")
        self.assertEqual(backend_env["FULLMAG_MCP_CONTROL_SOCKET"], "/tmp/fullmag-mcp/ctl.sock")
        self.assertEqual(
            backend_env["FULLMAG_API_AUTH_TOKEN_FILE"],
            "/opt/fullmag/control/backend/mcp/api-auth.token",
        )
        self.assertEqual(
            backend_env["FULLMAG_MCP_CONTROL_TOKEN_SHA256_FILE"],
            "/opt/fullmag/control/backend/mcp/control-token.sha256",
        )
        self.assertEqual(
            backend_env["FULLMAG_MCP_GATEWAY_TOKEN_SHA256_FILE"],
            "/opt/fullmag/control/backend/mcp/gateway-token.sha256",
        )
        self.assertEqual(frontend_env["FULLMAG_MCP_PROFILE"], "observer.v1")
        self.assertEqual(frontend_env["FULLMAG_MCP_PUBLIC_PORT"], "3271")
        self.assertEqual(
            frontend_env["FULLMAG_MCP_GATEWAY_TOKEN_FILE"],
            "/opt/fullmag/control/mcp-gateway.token",
        )
        self.assertNotIn("FULLMAG_API_AUTH_TOKEN_FILE", frontend_env)
        self.assertNotIn("FULLMAG_API_AUTH_TOKEN", frontend_env)
        self.assertNotIn("FULLMAG_API_AUTH_TOKEN", backend_env)
        self.assertNotIn("FULLMAG_MCP_CONTROL_TOKEN", backend_env)
        self.assertNotIn("FULLMAG_MCP_GATEWAY_TOKEN", backend_env)
        self.assertNotIn("FULLMAG_MCP_GATEWAY_TOKEN", frontend_env)
        for env in (backend_env, frontend_env):
            self.assertFalse(any(k.startswith("NEXT_PUBLIC_") for k in env))

        self.assertEqual(grants.retained_mcp_profile(doc), "observer.v1")

        # Rolling back to off strips all MCP paths and keeps off inert.
        grants.apply_mcp_compose_environment(doc, mcp_profile="off", port=3271)
        self.assertEqual(backend_env["FULLMAG_MCP_PROFILE"], "off")
        self.assertEqual(frontend_env["FULLMAG_MCP_PROFILE"], "off")
        self.assertNotIn("FULLMAG_API_AUTH_TOKEN_FILE", backend_env)
        self.assertNotIn("FULLMAG_MCP_CONTROL_SOCKET", backend_env)
        self.assertNotIn("FULLMAG_MCP_CONTROL_TOKEN_SHA256_FILE", backend_env)
        self.assertNotIn("FULLMAG_MCP_GATEWAY_TOKEN_SHA256_FILE", backend_env)
        self.assertNotIn("FULLMAG_MCP_GATEWAY_TOKEN_FILE", frontend_env)
        self.assertEqual(grants.retained_mcp_profile(doc), "off")


class SecretProvisioningTests(unittest.TestCase):
    def test_host_secret_store_permissions_and_hash_only_backend_provisioning(self):
        import docker_mcp_grants as grants

        written_volume_files: dict[str, bytes] = {}
        written_modes: dict[str, tuple[int, int]] = {}
        removed_paths: list[str] = []

        def fake_writer(control, relative: str, data: bytes, *, dir_mode: int, file_mode: int):
            written_volume_files[relative] = data
            written_modes[relative] = (dir_mode, file_mode)

        def fake_cleaner(control, relatives: tuple[str, ...], directories: tuple[str, ...]):
            removed_paths.extend(relatives)
            removed_paths.extend(directories)

        with tempfile.TemporaryDirectory(prefix="fullmag-xdg-") as tmpdir:
            runtime_root = Path(tmpdir)
            project = "fullmag-worktree-fullmag-mcp-observer-ad9570eec15b0730"
            fake_control = SimpleNamespace(project=project, volume="vol-test")

            meta = grants.provision_group_secrets(
                fake_control,
                compose_project=project,
                runtime_root=runtime_root,
                volume_writer=fake_writer,
            )

            secret_dir = grants.host_secret_dir(project, runtime_root=runtime_root)
            self.assertEqual(stat.S_IMODE(secret_dir.lstat().st_mode), 0o700)
            control_path = secret_dir / "control.token"
            api_auth_path = secret_dir / "api-auth.token"
            self.assertEqual(stat.S_IMODE(control_path.lstat().st_mode), 0o600)
            self.assertEqual(stat.S_IMODE(api_auth_path.lstat().st_mode), 0o600)

            control_token = control_path.read_text(encoding="ascii").strip()
            api_auth_token = api_auth_path.read_text(encoding="ascii").strip()
            self.assertEqual(len(control_token), 64)
            self.assertEqual(len(api_auth_token), 64)
            self.assertNotEqual(control_token, api_auth_token)

            self.assertEqual(
                set(written_volume_files),
                {
                    "backend/mcp/api-auth.token",
                    "backend/mcp/control-token.sha256",
                    "backend/mcp/gateway-token.sha256",
                    "frontend/mcp-gateway.token",
                },
            )
            gateway_token = written_volume_files["frontend/mcp-gateway.token"].decode("ascii").strip()
            self.assertEqual(len(gateway_token), 64)
            self.assertNotIn(gateway_token, {control_token, api_auth_token})

            # Backend receives ONLY SHA-256 digests for control and gateway tokens.
            self.assertEqual(
                written_volume_files["backend/mcp/control-token.sha256"].decode("ascii").strip(),
                hashlib.sha256(control_token.encode("ascii")).hexdigest(),
            )
            self.assertEqual(
                written_volume_files["backend/mcp/gateway-token.sha256"].decode("ascii").strip(),
                hashlib.sha256(gateway_token.encode("ascii")).hexdigest(),
            )
            self.assertEqual(
                written_volume_files["backend/mcp/api-auth.token"].decode("ascii").strip(),
                api_auth_token,
            )
            self.assertEqual(written_modes["backend/mcp/api-auth.token"], (0o700, 0o600))
            self.assertEqual(written_modes["backend/mcp/control-token.sha256"], (0o700, 0o600))
            self.assertEqual(written_modes["backend/mcp/gateway-token.sha256"], (0o700, 0o600))
            self.assertEqual(written_modes["frontend/mcp-gateway.token"], (0o750, 0o600))

            # Provisioning metadata must NEVER leak any plaintext secret.
            meta_json = json.dumps(meta, sort_keys=True)
            for secret in (control_token, api_auth_token, gateway_token):
                self.assertNotIn(secret, meta_json)

            # Clear removes both volume entries and host runtime secret dir.
            grants.clear_group_secrets(
                fake_control,
                compose_project=project,
                runtime_root=runtime_root,
                volume_cleaner=fake_cleaner,
            )
            self.assertFalse(secret_dir.exists())
            self.assertIn("backend/mcp/api-auth.token", removed_paths)
            self.assertIn("frontend/mcp-gateway.token", removed_paths)

            # Post-reboot off rollback: even when host tmpfs dir is already gone,
            # reconcile_off_secrets still clears stale BuildControl volume files.
            reboot_removed: list[str] = []
            cleaned = grants.reconcile_off_secrets(
                fake_control,
                compose_project=project,
                prior_mcp_profile="observer.v1",
                runtime_root=runtime_root,
                volume_cleaner=lambda _c, rels, dirs: reboot_removed.extend([*rels, *dirs]),
            )
            self.assertTrue(cleaned)
            self.assertIn("backend/mcp/api-auth.token", reboot_removed)
            self.assertIn("frontend/mcp-gateway.token", reboot_removed)

            # Forbidden repo root rejected for host secret dir.
            with self.assertRaisesRegex(grants.McpGrantError, "outside"):
                grants.host_secret_dir(
                    project,
                    runtime_root=REPO_ROOT,
                    forbidden_roots=(REPO_ROOT,),
                )


class GrantControlPreflightAndIpcTests(unittest.TestCase):
    def test_rejects_foreign_group_and_off_group_before_secret_access(self):
        import docker_mcp_grants as grants

        identity = _fake_identity()
        registry = _fake_registry(identity)
        off_container = _fake_backend_container(identity, mcp_profile="off")
        no_auth_container = _fake_backend_container(identity, mcp_profile="observer.v1", api_auth_file=None)
        stopped_container = _fake_backend_container(identity, running=False)
        foreign_container = _fake_backend_container(
            _fake_identity(project="fullmag-worktree-foreign-0000000000000000")
        )

        # Foreign expected project rejected before container/secret access.
        with self.assertRaisesRegex(grants.McpGrantError, "Foreign Compose group"):
            grants.validate_grant_target(
                identity,
                off_container,
                expected_project="fullmag-master",
                registry_record=registry,
            )
        # Foreign container rejected.
        with self.assertRaisesRegex(grants.McpGrantError, "Foreign Compose group"):
            grants.validate_grant_target(identity, foreign_container, registry_record=registry)
        # Unenabled (off) group rejected without changing its mode.
        with self.assertRaisesRegex(grants.McpGrantError, "observer.v1"):
            grants.validate_grant_target(identity, off_container, registry_record=registry)
        # Missing REST auth rejected.
        with self.assertRaisesRegex(grants.McpGrantError, "REST authentication"):
            grants.validate_grant_target(identity, no_auth_container, registry_record=registry)
        # Stopped backend rejected (no autonomous start/restart).
        with self.assertRaisesRegex(grants.McpGrantError, "running"):
            grants.validate_grant_target(identity, stopped_container, registry_record=registry)

    def test_rest_auth_connectivity_preflight_requires_401_unauth_and_200_auth(self):
        import docker_mcp_grants as grants

        # Unprotected API (returns 200 without Bearer token) must fail closed.
        with self.assertRaisesRegex(grants.McpGrantError, "unauthenticated"):
            grants.validate_rest_auth_probe_result(
                {"ok": False, "healthz_status": 200, "unauth_status": 200, "auth_status": 200, "reason": "rest_auth_not_enforced"}
            )
        # Auth failure (401 even with token) must fail closed.
        with self.assertRaisesRegex(grants.McpGrantError, "authenticated"):
            grants.validate_rest_auth_probe_result(
                {"ok": False, "healthz_status": 200, "unauth_status": 401, "auth_status": 401, "reason": "rest_auth_rejected"}
            )
        # Valid 401 unauth + 200 auth passes.
        grants.validate_rest_auth_probe_result(
            {"ok": True, "healthz_status": 200, "unauth_status": 401, "auth_status": 200, "reason": "ok"}
        )

    def test_container_client_over_unix_socket_and_zero_secret_leak_on_issue(self):
        import docker_mcp_grants as grants

        control_token = "c" * 64
        expected_sha = hashlib.sha256(control_token.encode("ascii")).hexdigest()
        issued_bearer = "fmmcp_obs1_" + ("B" * 43)
        received_requests: list[dict] = []

        with tempfile.TemporaryDirectory(prefix="fmmcp-sock-") as short_tmp:
            sock_dir = Path(short_tmp) / "mcp"
            sock_dir.mkdir(mode=0o700)
            os.chmod(sock_dir, 0o700)
            sock_path = sock_dir / "ctl.sock"

            server = socket.socket(socket.AF_UNIX, socket.SOCK_STREAM)
            server.bind(str(sock_path))
            os.chmod(sock_path, 0o600)
            server.listen(4)

            def serve(count: int):
                try:
                    for _ in range(count):
                        conn, _ = server.accept()
                        with conn:
                            raw = conn.recv(8192)
                            req = json.loads(raw.decode("utf-8"))
                            received_requests.append(req)
                            got_sha = hashlib.sha256(req["control_token"].encode("ascii")).hexdigest()
                            if got_sha != expected_sha:
                                resp = {"ok": False, "code": "unauthorized", "message": "bad token"}
                            elif req["op"] == "preview":
                                resp = {
                                    "ok": True,
                                    "preview": {
                                        "preview_id": "prev-1",
                                        "api_instance_id": "inst-1",
                                        "session_id": req["session_id"],
                                        "session_epoch": "7",
                                        "request_scope_epoch": "3",
                                        "profile": "observer.v1",
                                        "audience": "fullmag-mcp-observer",
                                        "policy_revision": "1",
                                        "principal_id": req.get("principal_id", "codex"),
                                        "permissions": ["session.read", "solver.read"],
                                        "ttl_seconds": 900,
                                        "session_status": "idle",
                                        "run_id": None,
                                    },
                                }
                            elif req["op"] == "issue":
                                resp = {
                                    "ok": True,
                                    "grant": {
                                        "grant_id": "grant-1",
                                        "principal_id": req["principal_id"],
                                        "audience": "fullmag-mcp-observer",
                                        "profile": "observer.v1",
                                        "policy_revision": "1",
                                        "api_instance_id": req["expected_api_instance_id"],
                                        "session_id": req["session_id"],
                                        "session_epoch": req["expected_session_epoch"],
                                        "request_scope_epoch": req["expected_request_scope_epoch"],
                                        "permissions": ["session.read"],
                                        "issued_at_unix_ms": "1700000000000",
                                        "expires_at_unix_ms": "1700000900000",
                                        "revoked": False,
                                    },
                                    "bearer_token": issued_bearer,
                                }
                            elif req["op"] == "list":
                                resp = {
                                    "ok": True,
                                    "api_instance_id": "inst-1",
                                    "profile": "observer.v1",
                                    "grants": [],
                                }
                            elif req["op"] == "revoke":
                                resp = {"ok": True, "revoked_grant_ids": ["grant-1"]}
                            else:
                                resp = {"ok": False, "code": "invalid_request", "message": "unknown op"}
                            conn.sendall((json.dumps(resp) + "\n").encode("utf-8"))
                finally:
                    server.close()

            thread = threading.Thread(target=serve, args=(4,), daemon=True)
            thread.start()

            # Transport function mimics `docker exec -i ... --container-client` via local client call.
            captured_argv_and_stdin: list[tuple[list[str], bytes]] = []

            def local_transport(backend_id: str, socket_path: str, payload: bytes) -> bytes:
                # Assert control_token is sent strictly via payload bytes, never in argv/socket_path.
                self.assertNotIn(control_token, backend_id)
                self.assertNotIn(control_token, socket_path)
                captured_argv_and_stdin.append(([backend_id, socket_path], payload))
                return grants.container_client_roundtrip(payload, socket_path=sock_path)

            preview_resp = grants.execute_grant_op(
                {"v": 1, "control_token": control_token, "op": "preview", "session_id": "sess-A"},
                backend_id="a" * 64,
                control_socket=str(sock_path),
                transport=local_transport,
            )
            self.assertTrue(preview_resp["ok"])
            self.assertEqual(preview_resp["preview"]["session_id"], "sess-A")

            # Issue writes bearer_token ONLY to 0600 file and strips it from public output.
            token_out = Path(short_tmp) / "issued.token"
            issue_raw = grants.execute_grant_op(
                {
                    "v": 1,
                    "control_token": control_token,
                    "op": "issue",
                    "preview_id": "prev-1",
                    "principal_id": "codex",
                    "session_id": "sess-A",
                    "expected_api_instance_id": "inst-1",
                    "expected_session_epoch": "7",
                    "expected_request_scope_epoch": "3",
                },
                backend_id="a" * 64,
                control_socket=str(sock_path),
                transport=local_transport,
            )
            sanitized = grants.deliver_issued_token(
                issue_raw,
                token_out_file=token_out,
                forbidden_roots=(REPO_ROOT,),
            )
            self.assertEqual(stat.S_IMODE(token_out.lstat().st_mode), 0o600)
            self.assertEqual(token_out.read_text(encoding="ascii").strip(), issued_bearer)
            serialized = json.dumps(sanitized, sort_keys=True)
            self.assertNotIn(issued_bearer, serialized)
            self.assertNotIn(control_token, serialized)
            self.assertNotIn("bearer_token", sanitized)

            # Reject token-out-file inside repo checkout.
            with self.assertRaisesRegex(grants.McpGrantError, "outside"):
                grants.deliver_issued_token(
                    issue_raw,
                    token_out_file=REPO_ROOT / "leaked.token",
                    forbidden_roots=(REPO_ROOT,),
                )

            # List & revoke work cleanly.
            list_resp = grants.execute_grant_op(
                {"v": 1, "control_token": control_token, "op": "list"},
                backend_id="a" * 64,
                control_socket=str(sock_path),
                transport=local_transport,
            )
            self.assertTrue(list_resp["ok"])
            revoke_resp = grants.execute_grant_op(
                {"v": 1, "control_token": control_token, "op": "revoke", "grant_id": "grant-1"},
                backend_id="a" * 64,
                control_socket=str(sock_path),
                transport=local_transport,
            )
            self.assertEqual(revoke_resp["revoked_grant_ids"], ["grant-1"])
            thread.join(timeout=5)
            self.assertEqual(len(received_requests), 4)

    def test_container_client_rejects_world_readable_or_symlinked_socket(self):
        import docker_mcp_grants as grants

        with tempfile.TemporaryDirectory(prefix="fmmcp-bad-") as short_tmp:
            sock_dir = Path(short_tmp) / "mcp"
            sock_dir.mkdir(mode=0o700)
            os.chmod(sock_dir, 0o700)
            sock_path = sock_dir / "ctl.sock"
            server = socket.socket(socket.AF_UNIX, socket.SOCK_STREAM)
            try:
                server.bind(str(sock_path))
                os.chmod(sock_path, 0o644)  # Too permissive!
                with self.assertRaisesRegex(grants.McpGrantError, "0600"):
                    grants.container_client_roundtrip(b'{"v":1}\n', socket_path=sock_path)
                os.chmod(sock_path, 0o600)
                link_path = sock_dir / "link.sock"
                link_path.symlink_to(sock_path)
                with self.assertRaisesRegex(grants.McpGrantError, "symlink"):
                    grants.container_client_roundtrip(b'{"v":1}\n', socket_path=link_path)
            finally:
                server.close()

    def test_deliver_issued_token_supports_token_out_fd_and_rejects_stdio_fds(self):
        import docker_mcp_grants as grants

        issued_bearer = "fmmcp_obs1_" + ("C" * 43)
        raw = {"ok": True, "grant": {"grant_id": "g-fd"}, "bearer_token": issued_bearer}
        for bad_fd in (0, 1, 2):
            with self.subTest(bad_fd=bad_fd), self.assertRaisesRegex(grants.McpGrantError, "fd"):
                grants.deliver_issued_token(raw, token_out_fd=bad_fd)
        r_fd, w_fd = os.pipe()
        try:
            sanitized = grants.deliver_issued_token(raw, token_out_fd=w_fd)
            os.close(w_fd)
            w_fd = -1
            data = os.read(r_fd, 4096).decode("ascii").strip()
            self.assertEqual(data, issued_bearer)
            self.assertNotIn(issued_bearer, json.dumps(sanitized))
        finally:
            os.close(r_fd)
            if w_fd >= 0:
                os.close(w_fd)


class ContainerAuthTokenFileReadersTests(unittest.TestCase):
    def test_healthcheck_runtime_startup_and_quiescence_support_auth_token_file(self):
        healthcheck = _load_module("test_p03_healthcheck", REPO_ROOT / "docker/all-in-one/healthcheck.py")
        runtime_service = _load_module("test_p03_runtime_service", REPO_ROOT / "docker/all-in-one/runtime_service.py")
        startup_script = _load_module("test_p03_startup_script", REPO_ROOT / "scripts/docker_startup_script.py")
        import docker_mcp_checks as mcp_checks

        with tempfile.TemporaryDirectory(prefix="fmmcp-authfile-") as tmpdir:
            auth_dir = Path(tmpdir) / "mcp"
            auth_dir.mkdir(mode=0o700)
            os.chmod(auth_dir, 0o700)
            token_file = auth_dir / "api-auth.token"
            token_value = "d" * 64
            token_file.write_text(token_value + "\n", encoding="ascii")
            os.chmod(token_file, 0o600)

            for mod in (healthcheck, runtime_service, startup_script):
                with self.subTest(module=mod.__name__):
                    with mock.patch.dict(
                        os.environ,
                        {"FULLMAG_API_AUTH_TOKEN_FILE": str(token_file)},
                        clear=False,
                    ):
                        os.environ.pop("FULLMAG_API_AUTH_TOKEN", None)
                        self.assertEqual(mod._api_auth_token(), token_value)

                    # Loose permissions (0644) must fail closed.
                    os.chmod(token_file, 0o644)
                    try:
                        with mock.patch.dict(
                            os.environ,
                            {"FULLMAG_API_AUTH_TOKEN_FILE": str(token_file)},
                            clear=False,
                        ):
                            os.environ.pop("FULLMAG_API_AUTH_TOKEN", None)
                            with self.assertRaises(Exception):
                                mod._api_auth_token()
                    finally:
                        os.chmod(token_file, 0o600)

            # Verify _QUIESCENCE_PROBE_SCRIPT references FULLMAG_API_AUTH_TOKEN_FILE.
            self.assertIn("FULLMAG_API_AUTH_TOKEN_FILE", mcp_checks._QUIESCENCE_PROBE_SCRIPT)

            # Verify runtime_service.process_environment(service=True) strips all API/MCP auth vars
            # while service=False keeps them for fullmag-api.
            paths = runtime_service.RuntimePaths()
            secret_env = {
                "FULLMAG_API_AUTH_TOKEN": "e" * 64,
                "FULLMAG_API_AUTH_TOKEN_FILE": str(token_file),
                "FULLMAG_MCP_CONTROL_TOKEN": "f" * 64,
                "FULLMAG_MCP_CONTROL_TOKEN_SHA256_FILE": "/opt/fullmag/control/backend/mcp/control-token.sha256",
                "FULLMAG_MCP_GATEWAY_TOKEN": "0" * 64,
                "FULLMAG_MCP_GATEWAY_TOKEN_SHA256_FILE": "/opt/fullmag/control/backend/mcp/gateway-token.sha256",
                "FULLMAG_MCP_CONTROL_SOCKET": "/tmp/fullmag-mcp/ctl.sock",
            }
            with mock.patch.dict(
                os.environ,
                {**secret_env, "FULLMAG_SESSION_STORAGE_PROFILE": "linux-native-v1"},
                clear=False,
            ):
                svc_env = runtime_service.process_environment(paths, service=True)
                api_env = runtime_service.process_environment(paths, service=False)
                for key in secret_env:
                    self.assertNotIn(key, svc_env, f"service=True leaked {key}")
                    self.assertIn(key, api_env, f"service=False dropped {key}")

    def test_backend_loopback_probes_and_run_observer_authenticate_via_token_file(self):
        from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
        import docker_mcp_grants as grants
        import docker_dev_run_script as run_script

        token_value = "a1b2c3d4" * 8
        api_id = "12345678-1234-1234-1234-123456789abc"
        seen_auth: list[str | None] = []

        class AuthHandler(BaseHTTPRequestHandler):
            def log_message(self, *args):
                pass

            def do_GET(self):
                auth = self.headers.get("Authorization")
                seen_auth.append(auth)
                if auth != f"Bearer {token_value}":
                    self.send_response(401)
                    self.end_headers()
                    return
                self.send_response(200)
                self.send_header("x-fullmag-api-instance", api_id)
                self.end_headers()
                if self.path.endswith("/health"):
                    body = {"status": "ok", "active_session": False}
                elif self.path.endswith("/status"):
                    body = {
                        "session": {
                            "session_id": "s1",
                            "session_epoch": "s1@1735689600000",
                            "request_scope_epoch": api_id + ":1",
                        },
                        "run": {"run_id": "r1", "solver_steps": 1, "solver_time": 0.1, "stage_label": "relax"},
                    }
                elif "/simulation/runs/" in self.path:
                    body = {"session_id": "s1", "run_id": "r1", "status": "completed", "status_reason": None}
                else:
                    body = {"entries": []}
                self.wfile.write(json.dumps(body).encode("utf-8"))

        server = ThreadingHTTPServer(("127.0.0.1", 0), AuthHandler)
        thread = threading.Thread(target=server.serve_forever, daemon=True)
        thread.start()
        try:
            with tempfile.TemporaryDirectory(prefix="fmmcp-probe-") as tmpdir:
                tok_path = Path(tmpdir) / "api-auth.token"
                tok_path.write_text(token_value + "\n", encoding="ascii")
                os.chmod(tok_path, 0o600)

                # 1. Shared BACKEND_API_AUTH_HELPER_SNIPPET authenticates stop_idle/refresh probes.
                probe_code = (
                    grants.BACKEND_API_AUTH_HELPER_SNIPPET
                    + f"\nimport json, urllib.request\n"
                    f"req = urllib.request.Request('http://127.0.0.1:{server.server_port}/v2/platform/health', "
                    f"headers=_fm_api_auth_headers({{'Accept': 'application/json', 'Host': 'localhost'}}))\n"
                    f"with urllib.request.urlopen(req, timeout=5) as r:\n"
                    f"    print(json.dumps(json.load(r)))\n"
                )
                env_with_file = {k: v for k, v in os.environ.items() if k != "FULLMAG_API_AUTH_TOKEN"}
                env_with_file["FULLMAG_API_AUTH_TOKEN_FILE"] = str(tok_path)
                res = subprocess.run(
                    [sys.executable, "-B", "-c", probe_code],
                    env=env_with_file,
                    capture_output=True,
                    text=True,
                    timeout=10,
                )
                self.assertEqual(res.returncode, 0, res.stderr)
                self.assertEqual(json.loads(res.stdout)["status"], "ok")
                self.assertNotIn(token_value, res.stdout)
                self.assertNotIn(token_value, res.stderr)

                # 2. API_OBSERVER_SCRIPT in docker_dev_run_script.py authenticates via FULLMAG_API_AUTH_TOKEN_FILE.
                seen_auth.clear()
                observer_code = run_script.API_OBSERVER_SCRIPT.replace(
                    "http://127.0.0.1:8081", f"http://127.0.0.1:{server.server_port}"
                )
                obs_env = {
                    **env_with_file,
                    "FULLMAG_RUN_OBSERVER_MODE": "run",
                    "FULLMAG_RUN_OBSERVER_LOG_OFFSET": "0",
                    "FULLMAG_RUN_OBSERVER_API_INSTANCE_ID": api_id,
                    "FULLMAG_RUN_OBSERVER_SESSION_ID": "s1",
                    "FULLMAG_RUN_OBSERVER_RUN_ID": "r1",
                    "FULLMAG_RUN_OBSERVER_SESSION_EPOCH": "s1@1735689600000",
                    "FULLMAG_RUN_OBSERVER_REQUEST_SCOPE_EPOCH": api_id + ":1",
                }
                obs_res = subprocess.run(
                    [sys.executable, "-B", "-c", observer_code],
                    env=obs_env,
                    capture_output=True,
                    text=True,
                    timeout=10,
                )
                self.assertEqual(obs_res.returncode, 0, obs_res.stderr)
                obs_doc = json.loads(obs_res.stdout)
                self.assertEqual(obs_doc["state"], "observed")
                self.assertNotIn(token_value, obs_res.stdout)
                self.assertNotIn(token_value, obs_res.stderr)
                self.assertTrue(len(seen_auth) >= 2)
                self.assertTrue(all(h == f"Bearer {token_value}" for h in seen_auth))

                # 3. Loose 0644 token file rejected fail-closed.
                os.chmod(tok_path, 0o644)
                bad_res = subprocess.run(
                    [sys.executable, "-B", "-c", probe_code],
                    env=env_with_file,
                    capture_output=True,
                    text=True,
                    timeout=10,
                )
                self.assertNotEqual(bad_res.returncode, 0)
        finally:
            server.shutdown()
            server.server_close()
            thread.join(timeout=5)

    def test_frontend_dev_sanitized_env_forwards_only_nonsecret_mcp_paths(self):
        frontend_dev = _load_module("test_p03_frontend_dev", REPO_ROOT / "docker/all-in-one/frontend_dev.py")
        inputs = SimpleNamespace(host_port=3271)

        with mock.patch.dict(
            os.environ,
            {
                "FULLMAG_MCP_PROFILE": "observer.v1",
                "FULLMAG_MCP_GATEWAY_TOKEN_FILE": "/opt/fullmag/control/mcp-gateway.token",
                "FULLMAG_MCP_PUBLIC_PORT": "3271",
            },
            clear=False,
        ):
            # pnpm install / tool probes (include_mcp=False default) do NOT receive FULLMAG_MCP_*.
            install_env = frontend_dev._safe_environment(inputs, watchpack_polling_ms=5000, watch_mode="polling")
            self.assertNotIn("FULLMAG_MCP_PROFILE", install_env)
            self.assertNotIn("FULLMAG_MCP_GATEWAY_TOKEN_FILE", install_env)

            # _start_next (include_mcp=True) receives only non-secret MCP paths.
            env = frontend_dev._safe_environment(
                inputs, watchpack_polling_ms=5000, watch_mode="polling", include_mcp=True
            )
            self.assertEqual(env.get("FULLMAG_MCP_PROFILE"), "observer.v1")
            self.assertEqual(env.get("FULLMAG_MCP_PUBLIC_PORT"), "3271")
            self.assertEqual(
                env.get("FULLMAG_MCP_GATEWAY_TOKEN_FILE"),
                "/opt/fullmag/control/mcp-gateway.token",
            )
            self.assertFalse(any(k.startswith("NEXT_PUBLIC_") for k in env))

        # Path outside /opt/fullmag/control/ must fail closed.
        with mock.patch.dict(
            os.environ,
            {
                "FULLMAG_MCP_PROFILE": "observer.v1",
                "FULLMAG_MCP_GATEWAY_TOKEN_FILE": "/etc/passwd",
            },
            clear=False,
        ):
            with self.assertRaises(Exception):
                frontend_dev._safe_environment(
                    inputs, watchpack_polling_ms=5000, watch_mode="polling", include_mcp=True
                )

        # Profile off omits gateway token file path.
        with mock.patch.dict(
            os.environ,
            {
                "FULLMAG_MCP_PROFILE": "off",
                "FULLMAG_MCP_GATEWAY_TOKEN_FILE": "/opt/fullmag/control/mcp-gateway.token",
            },
            clear=False,
        ):
            env_off = frontend_dev._safe_environment(
                inputs, watchpack_polling_ms=5000, watch_mode="polling", include_mcp=True
            )
            self.assertEqual(env_off.get("FULLMAG_MCP_PROFILE"), "off")
            self.assertNotIn("FULLMAG_MCP_GATEWAY_TOKEN_FILE", env_off)


class JustShellBoundaryMcpTests(unittest.TestCase):
    def _dispatch(self, recipe: str) -> subprocess.CompletedProcess[str]:
        shell = REPO_ROOT / "scripts/just_storage_shell.sh"
        source = shell.read_text(encoding="utf-8")
        marker = '  *"scripts/docker_dev.py"*)\n'
        start = source.index(marker) + len(marker)
        body = source[start:].split("\n    ;;", 1)[0]
        with tempfile.TemporaryDirectory(prefix="fullmag-mcp-shell-") as directory:
            script_dir = Path(directory) / "scripts"
            script_dir.mkdir()
            (script_dir / "docker_dev.py").write_text(
                "import json,sys; print(json.dumps(sys.argv[1:]))\n", encoding="utf-8"
            )
            program = (
                'set -euo pipefail\nrecipe="$RECIPE_LITERAL"\n'
                'python_cmd="$FIXED_PYTHON"\n'
                'repo_root="/registered/checkout"\n'
                f'script_dir="{script_dir}"\n' + body
            )
            bash = "/bin/bash" if os.name == "posix" else (shutil.which("bash") or "bash")
            return subprocess.run(
                [bash, "--noprofile", "--norc", "-c", program],
                env={**os.environ, "RECIPE_LITERAL": recipe, "FIXED_PYTHON": sys.executable},
                capture_output=True,
                text=True,
                timeout=15,
            )

    def test_docker_dev_up_and_grant_recipes_dispatch_fixed_argv_and_reject_injection(self):
        just_bin = shutil.which("just")
        if just_bin is not None:
            # 1. docker-dev with observer.v1 opt-in via real `just --dry-run`
            dry_up = subprocess.run(
                [
                    just_bin, "--justfile", str(REPO_ROOT / "justfile"), "--dry-run",
                    "docker-dev", "/selected/wt", "3271", "", "auto", "", "", "observer.v1",
                ],
                capture_output=True,
                text=True,
                timeout=15,
            )
            self.assertEqual(dry_up.returncode, 0, dry_up.stderr)
            up_recipe = dry_up.stderr.strip()

            dry_bad = subprocess.run(
                [
                    just_bin, "--justfile", str(REPO_ROOT / "justfile"), "--dry-run",
                    "docker-dev", "/selected/wt", "3271", "", "auto", "", "", "observer.v1;id",
                ],
                capture_output=True,
                text=True,
                timeout=15,
            )
            self.assertEqual(dry_bad.returncode, 0, dry_bad.stderr)
            bad_recipe = dry_bad.stderr.strip()
        else:
            up_recipe = (
                'python3 "/ignored/scripts/docker_dev.py" --repo-root "/ignored" '
                "up --port '3271' --gpu-access 'auto' --source-root '/selected/wt' --mcp-profile 'observer.v1'"
            )
            bad_recipe = (
                'python3 "/ignored/scripts/docker_dev.py" --repo-root "/ignored" '
                "up --port '3271' --gpu-access 'auto' --source-root '/selected/wt' --mcp-profile 'observer.v1;id'"
            )

        res_up = self._dispatch(up_recipe)
        self.assertEqual(res_up.returncode, 0, res_up.stderr)
        self.assertIn("--mcp-profile", json.loads(res_up.stdout))
        self.assertIn("observer.v1", json.loads(res_up.stdout))

        res_bad = self._dispatch(bad_recipe)
        self.assertEqual(res_bad.returncode, 2)

        # 3. mcp-grant-preview / issue / list / revoke dispatch
        grant_cases = (
            (
                ["mcp-grant-preview", "/selected/wt", "sess-1", "codex", "900", "session.read,solver.read"],
                'python3 "/ignored/scripts/docker_dev.py" --repo-root "/ignored" mcp-grant-preview --source-root \'/selected/wt\' --session-id \'sess-1\' --principal-id \'codex\' --ttl-seconds \'900\' --permissions \'session.read,solver.read\'',
                "mcp-grant-preview",
            ),
            (
                [
                    "mcp-grant-issue", "/selected/wt", "sess-1", "codex",
                    "550e8400-e29b-41d4-a716-446655440000",
                    "sess-1@1735689600000",
                    "550e8400-e29b-41d4-a716-446655440000:1",
                    "/tmp/tok", "prev-1", "900", "session.read,model.summary",
                ],
                'python3 "/ignored/scripts/docker_dev.py" --repo-root "/ignored" mcp-grant-issue --source-root \'/selected/wt\' --session-id \'sess-1\' --principal-id \'codex\' --expected-api-instance-id \'550e8400-e29b-41d4-a716-446655440000\' --expected-session-epoch \'sess-1@1735689600000\' --expected-request-scope-epoch \'550e8400-e29b-41d4-a716-446655440000:1\' --token-out-file \'/tmp/tok\' --preview-id \'prev-1\' --ttl-seconds \'900\' --permissions \'session.read,model.summary\'',
                "mcp-grant-issue",
            ),
            (
                [
                    "mcp-grant-issue", "/selected/wt", "sess-1", "codex",
                    "550e8400-e29b-41d4-a716-446655440000",
                    "sess-1@1735689600000:tombstone:1735689700000",
                    "550e8400-e29b-41d4-a716-446655440000:42",
                    "/tmp/tok",
                ],
                'python3 "/ignored/scripts/docker_dev.py" --repo-root "/ignored" mcp-grant-issue --source-root \'/selected/wt\' --session-id \'sess-1\' --principal-id \'codex\' --expected-api-instance-id \'550e8400-e29b-41d4-a716-446655440000\' --expected-session-epoch \'sess-1@1735689600000:tombstone:1735689700000\' --expected-request-scope-epoch \'550e8400-e29b-41d4-a716-446655440000:42\' --token-out-file \'/tmp/tok\'',
                "mcp-grant-issue",
            ),
            (
                ["mcp-grant-list", "/selected/wt"],
                'python3 "/ignored/scripts/docker_dev.py" --repo-root "/ignored" mcp-grant-list --source-root \'/selected/wt\'',
                "mcp-grant-list",
            ),
            (
                ["mcp-grant-revoke", "/selected/wt", "grant-1", "false"],
                'python3 "/ignored/scripts/docker_dev.py" --repo-root "/ignored" mcp-grant-revoke --source-root \'/selected/wt\' --grant-id \'grant-1\'',
                "mcp-grant-revoke",
            ),
            (
                ["mcp-grant-revoke", "/selected/wt", "", "true"],
                'python3 "/ignored/scripts/docker_dev.py" --repo-root "/ignored" mcp-grant-revoke --source-root \'/selected/wt\' --all',
                "mcp-grant-revoke",
            ),
        )
        for recipe_args, fallback_recipe, expected_action in grant_cases:
            with self.subTest(recipe_args=recipe_args):
                if just_bin is not None:
                    dry = subprocess.run(
                        [just_bin, "--justfile", str(REPO_ROOT / "justfile"), "--dry-run", *recipe_args],
                        capture_output=True,
                        text=True,
                        timeout=15,
                    )
                    self.assertEqual(dry.returncode, 0, dry.stderr)
                    recipe_line = dry.stderr.strip()
                else:
                    recipe_line = fallback_recipe
                res = self._dispatch(recipe_line)
                self.assertEqual(res.returncode, 0, res.stderr)
                argv = json.loads(res.stdout)
                self.assertEqual(argv[2], expected_action)

        # Injection attempts in grant recipes and epoch parameters must be rejected with exit code 2.
        for bad_cmd in (
            'python3 "/ignored/scripts/docker_dev.py" --repo-root "/ignored" '
            "mcp-grant-list --source-root '/selected/wt'; printf injected",
            'python3 "/ignored/scripts/docker_dev.py" --repo-root "/ignored" '
            "mcp-grant-issue --source-root '/selected/wt' --session-id 's1' --principal-id 'codex' "
            "--expected-api-instance-id 'inst-1' --expected-session-epoch 's1;id' "
            "--expected-request-scope-epoch 'inst-1:1' --token-out-file '/tmp/tok'",
            'python3 "/ignored/scripts/docker_dev.py" --repo-root "/ignored" '
            "mcp-grant-issue --source-root '/selected/wt' --session-id 's1' --principal-id 'codex' "
            "--expected-api-instance-id 'inst-1' --expected-session-epoch 's1@1' "
            "--expected-request-scope-epoch 'inst-1$(id)' --token-out-file '/tmp/tok'",
        ):
            with self.subTest(bad_cmd=bad_cmd):
                res_inj = self._dispatch(bad_cmd)
                self.assertEqual(res_inj.returncode, 2)
                self.assertNotIn("injected", res_inj.stdout)


if __name__ == "__main__":
    unittest.main()
