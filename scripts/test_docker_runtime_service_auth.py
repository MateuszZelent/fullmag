"""Regression tests for Docker runtime_service and entrypoint keep-alive Bearer auth."""
from __future__ import annotations

from contextlib import nullcontext
import copy
import http.server
import importlib.util
import json
import os
from pathlib import Path
import sys
import tempfile
import threading
from types import SimpleNamespace
import unittest
from unittest import mock
import uuid


DOCKER_DIR = Path(__file__).resolve().parents[1] / "docker" / "all-in-one"


def _load_module(name: str, filename: str):
    spec = importlib.util.spec_from_file_location(name, DOCKER_DIR / filename)
    assert spec is not None and spec.loader is not None
    module = importlib.util.module_from_spec(spec)
    sys.modules[spec.name] = module
    spec.loader.exec_module(module)
    return module


class RuntimeServiceKeepAliveAuthTests(unittest.TestCase):
    def setUp(self) -> None:
        self.service = _load_module("fullmag_test_rs_auth", "runtime_service.py")
        self.entrypoint = _load_module("fullmag_test_ep_auth", "entrypoint.py")

    def _make_paths(self, root: Path, commit: str, snapshot: str):
        provenance = root / "runtime-provenance.json"
        provenance.write_text(
            json.dumps({
                "commit": commit,
                "native_source_identity": {"source_snapshot_sha256": snapshot},
            }),
            encoding="utf-8",
        )
        control = root / "runtime-control"
        (control / "runtime-service").mkdir(parents=True, exist_ok=True)
        return self.service.RuntimePaths(
            state=root / "state",
            storage=root / "state",
            runs=root / "state" / "runs" / "docker-all",
            store=root / "state" / "runs" / "docker-all" / "session-store",
            state_root=control,
            provenance=provenance,
            config=control / "runtime-service" / "docker-all.json",
        )

    def test_probe_api_identity_verifies_expected_instance_on_same_keepalive_socket(self) -> None:
        commit = "a" * 40
        snapshot = "b" * 64
        binding = "c" * 64
        expected_instance = "11111111-2222-4333-8444-555555555555"
        captured: list[tuple[int, str, str | None, str | None]] = []

        openapi_doc = json.dumps({
            "x-fullmag-build-identity": {
                "git_commit": commit,
                "source_snapshot_sha256": snapshot,
            },
            "paths": {"/v2/sessions/current/model/scene": {}},
            "x-fullmag-runtime-store-binding": {
                "schema_version": "runtime_store_binding.v1",
                "kind": "accepted_runs",
                "binding": binding,
            },
        }).encode("utf-8")
        profiles_doc = json.dumps({"profiles": []}).encode("utf-8")

        class KeepAliveApiHandler(http.server.BaseHTTPRequestHandler):
            protocol_version = "HTTP/1.1"

            def do_GET(self) -> None:
                captured.append((
                    id(self.connection),
                    self.path,
                    self.headers.get("Authorization"),
                    self.headers.get("x-fullmag-api-instance"),
                ))
                if self.path == "/healthz":
                    body = b'{"status":"ok","service":"fullmag-api"}'
                    conn_header = "keep-alive"
                elif self.path == "/v2/platform/openapi.json":
                    if self.headers.get("Authorization") != "Bearer rs-keepalive-token":
                        self.send_response(401)
                        self.send_header("Content-Length", "2")
                        self.send_header("Connection", "close")
                        self.end_headers()
                        self.wfile.write(b"{}")
                        return
                    body = openapi_doc
                    conn_header = "close"
                elif self.path == "/v2/platform/compute/profiles?limit=100":
                    if self.headers.get("Authorization") != "Bearer rs-keepalive-token":
                        self.send_response(401)
                        self.send_header("Content-Length", "2")
                        self.send_header("Connection", "close")
                        self.end_headers()
                        self.wfile.write(b"{}")
                        return
                    body = profiles_doc
                    conn_header = "close"
                else:
                    body = b"{}"
                    conn_header = "close"
                self.send_response(200)
                self.send_header("Content-Type", "application/json")
                self.send_header("x-api-contract-version", "1.0.0")
                self.send_header("x-fullmag-api-instance", expected_instance)
                self.send_header("Content-Length", str(len(body)))
                self.send_header("Connection", conn_header)
                self.end_headers()
                self.wfile.write(body)

            def log_message(self, fmt: str, *args: object) -> None:
                pass

        server = http.server.ThreadingHTTPServer(("127.0.0.1", 0), KeepAliveApiHandler)
        port = server.server_address[1]
        thread = threading.Thread(target=server.serve_forever, daemon=True)
        thread.start()
        try:
            with tempfile.TemporaryDirectory(prefix="fullmag-rs-auth-") as raw:
                paths = self._make_paths(Path(raw), commit, snapshot)
                with mock.patch.dict(
                    os.environ,
                    {
                        "FULLMAG_API_AUTH_TOKEN": "rs-keepalive-token",
                        "FULLMAG_API_INSTANCE_ID": expected_instance,
                    },
                    clear=False,
                ):
                    identity, profiles = self.service._probe_api_identity(
                        paths, port, binding, timeout=5.0
                    )
        finally:
            server.shutdown()
            server.server_close()
            thread.join(timeout=2)

        self.assertEqual(identity["api_instance_id"], expected_instance)
        self.assertEqual(profiles, {"profiles": []})
        # Two verified keep-alive pairs:
        #   (/healthz -> /v2/platform/openapi.json) on socket 1
        #   (/healthz -> /v2/platform/compute/profiles?limit=100) on socket 2
        self.assertEqual(len(captured), 4, f"unexpected requests: {captured!r}")
        self.assertEqual(captured[0][0], captured[1][0])
        self.assertEqual(captured[0][1:], ("/healthz", None, None))
        self.assertEqual(
            captured[1][1:],
            ("/v2/platform/openapi.json", "Bearer rs-keepalive-token", expected_instance),
        )
        self.assertEqual(captured[2][0], captured[3][0])
        self.assertEqual(captured[2][1:], ("/healthz", None, None))
        self.assertEqual(
            captured[3][1:],
            ("/v2/platform/compute/profiles?limit=100", "Bearer rs-keepalive-token", expected_instance),
        )

    def test_runtime_service_never_sends_bearer_on_missing_mismatch_close_or_invalid_uuid(self) -> None:
        commit = "a" * 40
        snapshot = "b" * 64
        binding = "c" * 64
        expected_instance = "aaaaaaaa-bbbb-4ccc-8ddd-eeeeeeeeeeee"
        wrong_instance = "99999999-8888-4777-8666-555555555555"

        cases = [
            ("missing_env_instance", None, expected_instance, "keep-alive", b'{"status":"ok","service":"fullmag-api"}', 0),
            ("invalid_env_uuid", "not-a-uuid", expected_instance, "keep-alive", b'{"status":"ok","service":"fullmag-api"}', 0),
            ("nil_env_uuid", "00000000-0000-0000-0000-000000000000", expected_instance, "keep-alive", b'{"status":"ok","service":"fullmag-api"}', 0),
            ("wrong_healthz_instance", expected_instance, wrong_instance, "keep-alive", b'{"status":"ok","service":"fullmag-api"}', 2),
            ("healthz_connection_close", expected_instance, expected_instance, "close", b'{"status":"ok","service":"fullmag-api"}', 2),
            ("foreign_healthz_body", expected_instance, expected_instance, "keep-alive", b'{"status":"ok","service":"other"}', 2),
        ]

        for label, env_inst, healthz_inst, conn_header, healthz_body, expected_reqs in cases:
            received: list[tuple[str, str | None]] = []

            class GuardHandler(http.server.BaseHTTPRequestHandler):
                protocol_version = "HTTP/1.1"

                def do_GET(self) -> None:
                    received.append((self.path, self.headers.get("Authorization")))
                    self.send_response(200)
                    self.send_header("Content-Type", "application/json")
                    self.send_header("x-api-contract-version", "1.0.0")
                    self.send_header("x-fullmag-api-instance", healthz_inst)
                    self.send_header("Content-Length", str(len(healthz_body)))
                    self.send_header("Connection", conn_header)
                    self.end_headers()
                    self.wfile.write(healthz_body)

                def log_message(self, fmt: str, *args: object) -> None:
                    pass

            server = http.server.ThreadingHTTPServer(("127.0.0.1", 0), GuardHandler)
            port = server.server_address[1]
            thread = threading.Thread(target=server.serve_forever, daemon=True)
            thread.start()
            try:
                with tempfile.TemporaryDirectory(prefix=f"fullmag-rs-{label}-") as raw:
                    paths = self._make_paths(Path(raw), commit, snapshot)
                    env = {"FULLMAG_API_AUTH_TOKEN": "rs-secret-must-not-leak"}
                    if env_inst is not None:
                        env["FULLMAG_API_INSTANCE_ID"] = env_inst
                    with self.subTest(case=label), mock.patch.dict(os.environ, env, clear=False):
                        if env_inst is None:
                            os.environ.pop("FULLMAG_API_INSTANCE_ID", None)
                        with self.assertRaises(self.service.RuntimeServiceError):
                            self.service._http_json(port, "/v2/platform/openapi.json")
                        with self.assertRaises(self.service.RuntimeServiceError):
                            self.service._probe_api_identity(paths, port, binding, timeout=5.0)
            finally:
                server.shutdown()
                server.server_close()
                thread.join(timeout=2)

            self.assertEqual(len(received), expected_reqs, f"{label}: {received!r}")
            for path, auth in received:
                self.assertEqual(path, "/healthz", f"{label}: unexpected request {path}")
                self.assertIsNone(auth, f"{label}: Bearer must never be sent")

    def test_entrypoint_propagates_canonical_api_instance_to_api_receipt_and_runtime_service(self) -> None:
        owner = {"owner_token": "known", "state": "ready"}
        terminal = {"owner_token": "known", "state": "drained"}
        handle = self.service.RuntimeHandle(self.service.RuntimePaths(), {}, owner, 8081)
        paths = SimpleNamespace(
            state_root=Path("/state/.fullmag"),
            store=Path("/state/runs/docker-all/session-store"),
        )
        receipts: list[dict] = []
        observed_env: dict[str, str | None] = {}
        spawned_api_env: dict[str, str] = {}

        api = mock.Mock(pid=456)
        api.poll.return_value = None
        api.wait.return_value = 0

        def fake_popen(_cmd, *, env, stdin):
            spawned_api_env.update(env)
            return api

        def fake_start(_paths, **_kwargs):
            observed_env["start"] = os.environ.get("FULLMAG_API_INSTANCE_ID")
            return handle

        def fake_activate():
            observed_env["activate"] = os.environ.get("FULLMAG_API_INSTANCE_ID")
            return None

        def fake_check(_handle, *, full_api_probe):
            observed_env["check"] = os.environ.get("FULLMAG_API_INSTANCE_ID")

        fake_service = SimpleNamespace(
            POST_BUILD_START_ENV=self.service.POST_BUILD_START_ENV,
            POST_BUILD_START_SHA_ENV=self.service.POST_BUILD_START_SHA_ENV,
            RuntimeHandle=self.service.RuntimeHandle,
            RuntimeServiceTransient=self.service.RuntimeServiceTransient,
            SUPERVISION_FULL_API_PROBE_SECONDS=self.service.SUPERVISION_FULL_API_PROBE_SECONDS,
            prepare_storage=mock.Mock(return_value=paths),
            initialize_accepted_store=mock.Mock(return_value={"binding": "a" * 64}),
            recover_container_namespace=mock.Mock(return_value=None),
            container_recovery_configuration_override=mock.Mock(
                side_effect=lambda _paths, _recovery: nullcontext()
            ),
            recover_idle_failure=mock.Mock(return_value=None),
            ensure_configuration=mock.Mock(return_value={}),
            process_environment=mock.Mock(return_value={}),
            terminal_observation_preflight=mock.Mock(return_value=None),
            accepted_reattach_preflight=lambda _paths: None,
            terminal_observation_api_input=mock.Mock(
                side_effect=lambda _paths, **_kwargs: nullcontext(({}, None, None))
            ),
            process_receipt_path=self.service.process_receipt_path,
            start=fake_start,
            check=fake_check,
            stop=mock.Mock(return_value=terminal),
            _atomic_json=lambda _path, value, _label: receipts.append(copy.deepcopy(value)),
        )
        event = mock.Mock()
        event.wait.side_effect = [False, True]
        cancellation = SimpleNamespace(run=lambda *_args, **_kwargs: None)

        with mock.patch.dict(os.environ, {}, clear=False), \
                mock.patch.dict(sys.modules, {
                    "runtime_service": fake_service,
                    "runtime_service_unclaimed_cancellation": cancellation,
                }), \
                mock.patch.object(self.entrypoint.threading, "Event", return_value=event), \
                mock.patch.object(self.entrypoint.signal, "signal"), \
                mock.patch.object(self.entrypoint.subprocess, "Popen", side_effect=fake_popen), \
                mock.patch.object(self.entrypoint, "activate_startup_script", side_effect=fake_activate):
            os.environ.pop("FULLMAG_API_INSTANCE_ID", None)
            self.assertEqual(self.entrypoint.serve(), 0)
            after_serve = os.environ.get("FULLMAG_API_INSTANCE_ID")

        expected_uuid = spawned_api_env["FULLMAG_API_INSTANCE_ID"]
        parsed = uuid.UUID(expected_uuid)
        self.assertNotEqual(parsed.int, 0)
        self.assertEqual(str(parsed), expected_uuid)
        self.assertEqual(observed_env["start"], expected_uuid)
        self.assertEqual(observed_env["activate"], expected_uuid)
        self.assertEqual(observed_env["check"], expected_uuid)
        self.assertIsNone(after_serve)
        self.assertTrue(receipts)
        for receipt in receipts:
            self.assertEqual(receipt.get("api_instance_id"), expected_uuid)

    def test_probe_api_liveness_forwards_expected_instance_without_env_var(self) -> None:
        expected_instance = "44444444-5555-4666-8777-888888888888"
        captured: list[tuple[int, str, str | None, str | None]] = []
        liveness_doc = json.dumps({
            "schema_version": "application_service_status.v1",
            "configured": True,
            "state": "ready",
            "reason": {"code": "service_ready", "message": "ready"},
        }).encode("utf-8")

        class LivenessHandler(http.server.BaseHTTPRequestHandler):
            protocol_version = "HTTP/1.1"

            def do_GET(self) -> None:
                captured.append((
                    id(self.connection),
                    self.path,
                    self.headers.get("Authorization"),
                    self.headers.get("x-fullmag-api-instance"),
                ))
                if self.path == "/healthz":
                    body = b'{"status":"ok","service":"fullmag-api"}'
                    self.send_response(200)
                    self.send_header("Content-Type", "application/json")
                    self.send_header("x-api-contract-version", "1.0.0")
                    self.send_header("x-fullmag-api-instance", expected_instance)
                    self.send_header("Content-Length", str(len(body)))
                    self.send_header("Connection", "keep-alive")
                    self.end_headers()
                    self.wfile.write(body)
                elif self.path == "/v2/platform/runtime-service":
                    self.send_response(200)
                    self.send_header("Content-Type", "application/json")
                    self.send_header("x-api-contract-version", "1.0.0")
                    self.send_header("x-fullmag-api-instance", expected_instance)
                    self.send_header("Content-Length", str(len(liveness_doc)))
                    self.send_header("Connection", "close")
                    self.end_headers()
                    self.wfile.write(liveness_doc)
                else:
                    self.send_response(404)
                    self.send_header("Content-Length", "0")
                    self.end_headers()

            def log_message(self, fmt: str, *args: object) -> None:
                pass

        server = http.server.ThreadingHTTPServer(("127.0.0.1", 0), LivenessHandler)
        port = server.server_address[1]
        thread = threading.Thread(target=server.serve_forever, daemon=True)
        thread.start()
        try:
            with mock.patch.dict(
                os.environ,
                {"FULLMAG_API_AUTH_TOKEN": "liveness-secret"},
                clear=False,
            ):
                os.environ.pop("FULLMAG_API_INSTANCE_ID", None)
                self.service._probe_api_liveness(
                    port,
                    {
                        "api_instance_id": expected_instance,
                        "api_contract_version": "1.0.0",
                    },
                    timeout=5.0,
                )
        finally:
            server.shutdown()
            server.server_close()
            thread.join(timeout=2)

        self.assertEqual(len(captured), 2, f"expected 2 requests on 1 keep-alive socket: {captured!r}")
        self.assertEqual(captured[0][0], captured[1][0], "liveness probe must reuse keep-alive socket")
        self.assertEqual(captured[0][1:], ("/healthz", None, None))
        self.assertEqual(
            captured[1][1:],
            ("/v2/platform/runtime-service", "Bearer liveness-secret", expected_instance),
        )

    def test_terminal_observation_runtime_receipt_forwards_expected_instance_without_env_var(self) -> None:
        expected_instance = "55555555-6666-4777-8888-999999999999"
        captured: list[tuple[int, str, str | None, str | None]] = []
        run_doc = json.dumps({
            "run_id": "run-term-1",
            "session_id": "session-term-1",
            "status": "completed",
        }).encode("utf-8")

        class TerminalReadbackHandler(http.server.BaseHTTPRequestHandler):
            protocol_version = "HTTP/1.1"

            def do_GET(self) -> None:
                captured.append((
                    id(self.connection),
                    self.path,
                    self.headers.get("Authorization"),
                    self.headers.get("x-fullmag-api-instance"),
                ))
                if self.path == "/healthz":
                    body = b'{"status":"ok","service":"fullmag-api"}'
                    self.send_response(200)
                    self.send_header("Content-Type", "application/json")
                    self.send_header("x-api-contract-version", "1.0.0")
                    self.send_header("x-fullmag-api-instance", expected_instance)
                    self.send_header("Content-Length", str(len(body)))
                    self.send_header("Connection", "keep-alive")
                    self.end_headers()
                    self.wfile.write(body)
                elif self.path == "/v2/sessions/current/simulation/runs/current":
                    self.send_response(200)
                    self.send_header("Content-Type", "application/json")
                    self.send_header("x-api-contract-version", "1.0.0")
                    self.send_header("x-fullmag-api-instance", expected_instance)
                    self.send_header("Content-Length", str(len(run_doc)))
                    self.send_header("Connection", "close")
                    self.end_headers()
                    self.wfile.write(run_doc)
                else:
                    self.send_response(404)
                    self.send_header("Content-Length", "0")
                    self.end_headers()

            def log_message(self, fmt: str, *args: object) -> None:
                pass

        server = http.server.ThreadingHTTPServer(("127.0.0.1", 0), TerminalReadbackHandler)
        port = server.server_address[1]
        thread = threading.Thread(target=server.serve_forever, daemon=True)
        thread.start()
        try:
            with tempfile.TemporaryDirectory(prefix="fullmag-term-auth-") as raw:
                root = Path(raw)
                control_root = root / "control"
                state_root = root / "state"
                original_iter = "0" * 32
                source_preflight_path = (
                    control_root
                    / "iteration"
                    / "attempts"
                    / original_iter
                    / "terminal-session-preflight.json"
                )
                source_preflight_path.parent.mkdir(parents=True)
                source_preflight_bytes = json.dumps({
                    "session_id": "session-term-1",
                    "run": {"run_id": "run-term-1", "status": "completed"},
                }).encode("utf-8")
                source_preflight_path.write_bytes(source_preflight_bytes)
                source_preflight_sha = self.service._sha256_bytes(source_preflight_bytes)

                proof_dir = state_root / "terminal-observation" / ("a" * 64)
                proof_dir.mkdir(parents=True)
                launch_rel = f"terminal-observation/{'a' * 64}/launch.json"
                launch_bytes = b'{"launch":true}\n'
                (state_root / launch_rel).write_bytes(launch_bytes)
                launch_sha = self.service._sha256_bytes(launch_bytes)

                proof = {
                    "original_iteration": original_iter,
                    "preflight_raw_sha256": source_preflight_sha,
                    "run_id": "run-term-1",
                    "session_id": "session-term-1",
                    "session_epoch": "session-term-1@epoch-1",
                    "scene_revision": 1,
                    "image_id": "sha256:" + "1" * 64,
                    "config_sha256": "2" * 64,
                    "terminal_evidence_sha256": "3" * 64,
                }
                binding = {
                    "target_build_id": "build-1",
                    "target_source_sha256": "4" * 64,
                    "target_image_id": "sha256:" + "5" * 64,
                    "native_config_sha256": "6" * 64,
                }
                preflight = {
                    "proof": proof,
                    "proof_relative": f"terminal-observation/{'a' * 64}/proof.json",
                    "proof_sha256": "7" * 64,
                }
                launch = {
                    "relative": launch_rel,
                    "sha256": launch_sha,
                    "binding": binding,
                }
                installed_receipt = {
                    "schema": "fullmag.terminal-observation-restored.v1",
                    "api_instance_id": expected_instance,
                    "run_id": proof["run_id"],
                    "session_id": proof["session_id"],
                    "session_epoch": proof["session_epoch"],
                    "scene_revision": proof["scene_revision"],
                    "terminal_outcome": "completed",
                    "proof_sha256": preflight["proof_sha256"],
                    "launch_sha256": launch["sha256"],
                    "source_image_id": proof["image_id"],
                    "source_config_sha256": proof["config_sha256"],
                    "target_build_id": binding["target_build_id"],
                    "target_source_sha256": binding["target_source_sha256"],
                    "target_image_id": binding["target_image_id"],
                    "native_config_sha256": binding["native_config_sha256"],
                    "terminal_evidence_sha256": proof["terminal_evidence_sha256"],
                }
                (proof_dir / f"installed-{expected_instance}.json").write_bytes(
                    json.dumps(installed_receipt).encode("utf-8")
                )

                paths = SimpleNamespace(state_root=state_root)
                handle = SimpleNamespace(api_identity={"api_instance_id": expected_instance})
                real_http_json = self.service._DEFAULT_HTTP_JSON

                def redirect_port(req_port: int, path: str, **kwargs):
                    self.assertEqual(req_port, 8081)
                    return real_http_json(port, path, **kwargs)

                with mock.patch.dict(
                    os.environ,
                    {"FULLMAG_API_AUTH_TOKEN": "terminal-readback-secret"},
                    clear=False,
                ), mock.patch.object(
                    self.service, "BUILD_CONTROL_ROOT", control_root
                ), mock.patch.object(
                    self.service, "_terminal_observation_documents", return_value=(None, preflight)
                ), mock.patch.object(
                    self.service, "_http_json", side_effect=redirect_port
                ):
                    os.environ.pop("FULLMAG_API_INSTANCE_ID", None)
                    result = self.service.terminal_observation_runtime_receipt(
                        paths, preflight=preflight, launch=launch, handle=handle
                    )
                self.assertEqual(result["schema"], "fullmag.terminal-observation-runtime.v1")
                self.assertEqual(result["api_instance_id"], expected_instance)
        finally:
            server.shutdown()
            server.server_close()
            thread.join(timeout=2)

        self.assertEqual(len(captured), 2, f"expected 2 requests on 1 keep-alive socket: {captured!r}")
        self.assertEqual(captured[0][0], captured[1][0], "terminal readback must reuse keep-alive socket")
        self.assertEqual(captured[0][1:], ("/healthz", None, None))
        self.assertEqual(
            captured[1][1:],
            (
                "/v2/sessions/current/simulation/runs/current",
                "Bearer terminal-readback-secret",
                expected_instance,
            ),
        )


if __name__ == "__main__":
    unittest.main()
