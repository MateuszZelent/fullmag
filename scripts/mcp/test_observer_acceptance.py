#!/usr/bin/env python3
"""Unit tests for scripts/mcp/observer_acceptance.py against a local stub HTTP server.

Pure stdlib unittest (zero external deps, loopback-only ephemeral port 127.0.0.1:0).
Covers all 6 subcommands + default --cases P09 gate mode, MCP 2026-07-28 headers,
Cache-Control: no-store & 64 KiB wire budget enforcement, token file 0600/no-symlink
checks, grant rotation, and zero-secret-leak redaction.
"""
from __future__ import annotations

import contextlib
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
import io
import json
import os
from pathlib import Path
import sys
import tempfile
import threading
import time
import unittest


MCP_DIR = Path(__file__).resolve().parent
SCRIPTS_DIR = MCP_DIR.parent
for _p in (str(MCP_DIR), str(SCRIPTS_DIR)):
    if _p not in sys.path:
        sys.path.insert(0, _p)

import observer_acceptance as oa  # noqa: E402
from docker_mcp_catalog import parse_test_counts  # noqa: E402


MCP_TOKEN = "fmmcp_obs1_stub_secret_token_9f8e7d6c5b4a3210"
ROTATED_MCP_TOKEN = "fmmcp_obs1_rotated_secret_token_0123456789abcdef"
REST_TOKEN = "rest_secret_token_a1b2c3d4e5f60718293a4b5c"

SAMPLE_REF = {
    "api_instance_id": "api-stub-1",
    "session_id": "sess-alpha",
    "session_epoch": "sci-epoch-1",
    "request_scope_epoch": "scope-inst:1",
    "scene_revision": "7",
    "script_revision": "3",
    "run_id": "run-42",
    "attempt_id": "att-1",
    "ownership_epoch": "2",
}


class _StubState:
    def __init__(self) -> None:
        self.lock = threading.Lock()
        self.valid_mcp_tokens: set[str] = {MCP_TOKEN}
        self.rest_token: str = REST_TOKEN
        self.profile_off: bool = False
        self.profile_off_html: bool = False
        self.omit_no_store: bool = False
        self.oversized_response: bool = False
        self.mismatch_text_content: bool = False
        self.corrupt_max_steps_converged: bool = False
        self.in_flight: int = 0
        self.peak_in_flight: int = 0
        self.max_concurrent: int = 2
        self.hold_seconds: float = 0.0
        self.recorded_headers: list[dict[str, str]] = []
        self.solver_throughput_seq: list[float] = []
        self.throughput_idx: int = 0


def _make_tool_result(
    rpc_id: str,
    structured: dict,
    *,
    is_error: bool = False,
    mismatch_text: bool = False,
) -> dict:
    text_obj = dict(structured)
    if mismatch_text:
        text_obj["request_id"] = "tampered-text-id"
    return {
        "jsonrpc": "2.0",
        "id": rpc_id,
        "result": {
            "content": [{"type": "text", "text": json.dumps(text_obj, separators=(",", ":"))}],
            "structuredContent": structured,
            "isError": is_error,
        },
    }


def _envelope(source: str, revision: str, availability: str, data: dict | None, warnings: list[str] | None = None) -> dict:
    return {
        "schema": oa.OBSERVER_SCHEMA,
        "request_id": "req-stub-1",
        "ref": SAMPLE_REF,
        "source": source,
        "revision": revision,
        "availability": availability,
        "data": data,
        "warnings": list(warnings or []),
        "truncated": False,
        "next_cursor": None,
    }


def _start_stub_server(state: _StubState) -> tuple[ThreadingHTTPServer, threading.Thread, str]:
    class Handler(BaseHTTPRequestHandler):
        protocol_version = "HTTP/1.1"

        def log_message(self, format: str, *args: object) -> None:  # noqa: A002
            return

        def _send(self, status: int, body: bytes, content_type: str = "application/json", extra: dict[str, str] | None = None) -> None:
            self.send_response(status)
            self.send_header("Content-Type", content_type)
            self.send_header("Content-Length", str(len(body)))
            if not state.omit_no_store:
                self.send_header("Cache-Control", "no-store")
            for k, v in (extra or {}).items():
                self.send_header(k, v)
            self.end_headers()
            self.wfile.write(body)

        def do_GET(self) -> None:  # noqa: N802
            auth = self.headers.get("Authorization", "")
            if self.path == "/v2/mcp":
                if not any(auth == f"Bearer {t}" for t in state.valid_mcp_tokens):
                    self._send(401, b'{"error":"unauthorized"}', extra={"WWW-Authenticate": "Bearer"})
                    return
                self._send(405, b'{"error":"method_not_allowed"}', extra={"Allow": "POST"})
                return
            if self.path == "/v2/sessions/current/status":
                if auth != f"Bearer {state.rest_token}":
                    self._send(401, b'{"error":"rest_unauthorized"}', extra={"WWW-Authenticate": "Bearer"})
                    return
                self._send(200, b'{"status":"running"}')
                return
            if self.path == "/v2/sessions/current/diagnostics/solver-profile":
                if auth != f"Bearer {state.rest_token}":
                    self._send(401, b'{"error":"rest_unauthorized"}', extra={"WWW-Authenticate": "Bearer"})
                    return
                with state.lock:
                    if state.solver_throughput_seq:
                        val = state.solver_throughput_seq[state.throughput_idx % len(state.solver_throughput_seq)]
                        state.throughput_idx += 1
                    else:
                        val = 1000.0
                # Real SolverProfileResource shape (`rates.solver_steps_per_second` is RateMetricResource object).
                body = json.dumps({
                    "rates": {
                        "solver_steps_per_second": {
                            "value": val,
                            "window_step_count": 20,
                            "window_wall_time_ns": 20_000_000,
                            "source_revision": 10,
                        },
                        "end_to_end_steps_per_second": None,
                    }
                }).encode("utf-8")
                self._send(200, body)
                return
            self._send(404, b'{"error":"not_found"}')

        def do_POST(self) -> None:  # noqa: N802
            length = int(self.headers.get("Content-Length", "0"))
            raw_req = self.rfile.read(length) if length > 0 else b""

            if self.path != "/v2/mcp":
                self._send(404, b'{"error":"not_found"}')
                return
            if state.profile_off:
                if state.profile_off_html:
                    self._send(404, b"<!DOCTYPE html><html><body>404</body></html>", content_type="text/html")
                else:
                    self._send(404, b'{"error":"mcp_disabled"}')
                return

            origin = self.headers.get("Origin")
            if origin is not None and not (origin.startswith("http://127.0.0.1:") or origin.startswith("http://localhost:")):
                self._send(403, b'{"error":"forbidden_origin"}')
                return

            auth = self.headers.get("Authorization", "")
            with state.lock:
                authorized = any(auth == f"Bearer {t}" for t in state.valid_mcp_tokens)
            if not authorized:
                self._send(401, b'{"error":"unauthorized"}', extra={"WWW-Authenticate": "Bearer"})
                return

            with state.lock:
                if state.in_flight >= state.max_concurrent:
                    self._send(429, b'{"error":"too_many_requests"}', extra={"Retry-After": "1"})
                    return
                state.in_flight += 1
                if state.in_flight > state.peak_in_flight:
                    state.peak_in_flight = state.in_flight
                hold = state.hold_seconds
            try:
                if hold > 0.0:
                    time.sleep(hold)

                hdr_copy = {k.lower(): v for k, v in self.headers.items()}
                with state.lock:
                    state.recorded_headers.append(hdr_copy)

                req = json.loads(raw_req.decode("utf-8"))
                rpc_id = req.get("id")
                method = req.get("method")
                params = req.get("params") or {}
                meta = params.get("_meta") or {}
                meta_ver = meta.get(oa.META_PROTOCOL_VERSION_KEY)

                if hdr_copy.get("mcp-protocol-version") != oa.PROTOCOL_VERSION or meta_ver != oa.PROTOCOL_VERSION:
                    self._send(400, json.dumps({"jsonrpc": "2.0", "id": rpc_id, "error": {"code": -32020, "message": "HeaderMismatch"}}).encode("utf-8"))
                    return
                if not isinstance(meta.get(oa.META_CLIENT_CAPABILITIES_KEY), dict):
                    self._send(400, json.dumps({"jsonrpc": "2.0", "id": rpc_id, "error": {"code": -32602, "message": "Missing clientCapabilities in _meta"}}).encode("utf-8"))
                    return
                if hdr_copy.get("mcp-method") != method:
                    self._send(400, json.dumps({"jsonrpc": "2.0", "id": rpc_id, "error": {"code": -32020, "message": "MethodMismatch"}}).encode("utf-8"))
                    return
                if method == "tools/call":
                    if hdr_copy.get("mcp-name") != oa.rfc3986_percent_encode(str(params.get("name", ""))):
                        self._send(400, json.dumps({"jsonrpc": "2.0", "id": rpc_id, "error": {"code": -32020, "message": "NameMismatch"}}).encode("utf-8"))
                        return
                elif "mcp-name" in hdr_copy:
                    self._send(400, json.dumps({"jsonrpc": "2.0", "id": rpc_id, "error": {"code": -32020, "message": "UnexpectedName"}}).encode("utf-8"))
                    return

                if method == "server/discover":
                    reply = {
                        "jsonrpc": "2.0",
                        "id": rpc_id,
                        "result": {
                            "protocolVersion": oa.PROTOCOL_VERSION,
                            "capabilities": {"tools": {}},
                            "serverInfo": {"name": "fullmag-mcp-observer", "version": "0.1.0"},
                        },
                    }
                    self._send(200, json.dumps(reply).encode("utf-8"))
                    return

                if method == "tools/list":
                    tools = [
                        {
                            "name": name,
                            "description": f"stub {name}",
                            "inputSchema": {"type": "object", "additionalProperties": False},
                            "annotations": {
                                "readOnlyHint": True,
                                "destructiveHint": False,
                                "idempotentHint": True,
                                "openWorldHint": False,
                            },
                        }
                        for name in oa.OBSERVER_TOOLS
                    ]
                    reply = {"jsonrpc": "2.0", "id": rpc_id, "result": {"tools": tools}}
                    self._send(200, json.dumps(reply).encode("utf-8"))
                    return

                if method == "tools/call":
                    tool = params.get("name")
                    if state.oversized_response:
                        huge = {"pad": "x" * 70000}
                        self._send(200, json.dumps(huge).encode("utf-8"))
                        return
                    if tool == "fm_get_session":
                        sc = _envelope(
                            "live_session",
                            "12",
                            "available",
                            {
                                "session_status": "running",
                                "runtime_status": "running",
                                "connectivity_status": "connected",
                                "active_stage_id": "relax-1",
                                "stage_ids": ["relax-1"],
                                "stage_ids_truncated": False,
                                "sources": {
                                    "scene_loaded": True,
                                    "script_applied": True,
                                    "run_present": True,
                                    "stage_execution_present": True,
                                    "solver_profile_present": False,
                                    "scalars_present": True,
                                },
                                "api_version": "1.0.0",
                                "catalog_version": oa.OBSERVER_SCHEMA,
                                "active_lane": {
                                    "authored_backend": "auto",
                                    "requested_backend": "fdm",
                                    "resolved_backend": "fdm",
                                    "operations": {"solve": {"available": True, "reason_code": "capability_supported"}},
                                },
                            },
                        )
                    elif tool == "fm_get_model":
                        sc = _envelope(
                            "scene_document",
                            "7",
                            "available",
                            {
                                "total_objects": "1",
                                "objects": [
                                    {
                                        "object_id": "obj-1",
                                        "role": "magnetic",
                                        "geometry_kind": "box",
                                        "material_ref": None,
                                        "physics_modules": ["exchange", "demag"],
                                    }
                                ],
                            },
                        )
                    elif tool == "fm_get_script":
                        sc = _envelope(
                            "applied_script",
                            "3",
                            "available",
                            {
                                "source_kind": "user_applied",
                                "content_sha256": "a" * 64,
                                "script_revision": "3",
                                "linked_scene_revision": "5",
                                "current_scene_revision": "7",
                                "scene_sync_state": "diverged",
                                "divergence_reason": "scene_revision_changed",
                                "disk_state": "unknown",
                            },
                        )
                    elif tool == "fm_get_execution":
                        sc = _envelope(
                            "execution_identity",
                            "12",
                            "partial",
                            {
                                "authored": {"backend": "auto", "discretization": "auto", "device": "auto", "precision": "double", "mode": "strict"},
                                "requested": {"backend": "fdm", "discretization": "fdm", "device": "gpu", "precision": "double", "mode": "strict", "launcher_override": True},
                                "resolved": {"backend": "fdm", "discretization": "fdm", "device": "gpu", "precision": "double", "mode": "strict"},
                                "executed": None,
                                "evidence": {
                                    "worker_lifecycle_state": "running",
                                    "solve_started_proof": False,
                                    "attempt_bound_proof": False,
                                    "missing_evidence": ["execution_unverified"],
                                },
                                "fallback": None,
                                "qualification": {"status": "unknown"},
                            },
                            warnings=["execution_unverified"],
                        )
                    elif tool == "fm_get_solver_status":
                        sc = _envelope(
                            "stage_execution",
                            "15",
                            "available",
                            {
                                "stage_id": "relax-1",
                                "stage_kind": "relax",
                                "status": "completed",
                                "step": "500",
                                "solver_time_seconds": 1.2e-10,
                                "converged": True if state.corrupt_max_steps_converged else False,
                                "reason": "max_steps",
                                "metric": {
                                    "name": "max_torque_Apm",
                                    "value": 0.0007,
                                    "unit": "A/m",
                                    "threshold": 0.0001,
                                },
                                "available_stage_ids": ["relax-1"],
                            },
                        )
                    elif tool == "fm_get_performance":
                        sc = _envelope(
                            "profiler_window",
                            "9",
                            "partial",
                            {
                                "profiler_enabled": False,
                                "publish_rate": {
                                    "value": 12.5,
                                    "unit": "steps/s",
                                    "source_revision": "9",
                                    "window_step_count": "25",
                                    "window_wall_time_ns": "2000000000",
                                    "window_scope": "publish_window",
                                },
                                "solver_rate": None,
                                "end_to_end_rate": None,
                                "stage_timings_ms": None,
                            },
                            warnings=["profile_disabled"],
                        )
                    elif tool == "fm_get_diagnostics":
                        sc = _envelope(
                            "session_diagnostics",
                            "12",
                            "available",
                            {
                                "scanned_records": 4,
                                "unclassified_count": 1,
                                "entries": [
                                    {
                                        "code": "stage_step_limit_reached",
                                        "category": "solver",
                                        "severity": "warning",
                                        "step": "500",
                                        "safe_params": {"limit_steps": {"kind": "uint", "value": "500"}},
                                    }
                                ],
                            },
                        )
                    elif tool == "fm_get_results":
                        sc = _envelope(
                            "scalar_and_stage_results",
                            "15",
                            "available",
                            {
                                "stage_id": "relax-1",
                                "latest_scalar": {
                                    "run_id": "run-42",
                                    "attempt_id": "att-1",
                                    "ownership_epoch": "2",
                                    "step": "500",
                                    "time_seconds": 1.2e-10,
                                    "scalar_revision": "15",
                                    "quantities": [
                                        {"quantity_id": "E_total", "unit": "J", "status": "verified", "value": -1.5e-18},
                                        {"quantity_id": "e_rotated_dmi", "unit": "J", "status": "missing", "value": None},
                                    ],
                                },
                                "stage_result_refs": [],
                            },
                        )
                    else:
                        self._send(400, b'{"jsonrpc":"2.0","error":{"code":-32601,"message":"unknown_tool"}}')
                        return

                    reply = _make_tool_result(
                        rpc_id,
                        sc,
                        mismatch_text=state.mismatch_text_content,
                    )
                    self._send(200, json.dumps(reply, separators=(",", ":")).encode("utf-8"))
                    return

                self._send(400, b'{"jsonrpc":"2.0","error":{"code":-32601,"message":"unknown_method"}}')
            finally:
                with state.lock:
                    state.in_flight -= 1

    server = ThreadingHTTPServer(("127.0.0.1", 0), Handler)
    thread = threading.Thread(target=server.serve_forever, daemon=True)
    thread.start()
    host, port = server.server_address
    return server, thread, f"http://{host}:{port}/v2/mcp"


def _write_0600(directory: Path, name: str, content: str) -> Path:
    path = directory / name
    path.write_text(content + "\n", encoding="utf-8")
    os.chmod(path, 0o600)
    return path


class ObserverAcceptanceTests(unittest.TestCase):
    def setUp(self) -> None:
        self.tmpdir = tempfile.TemporaryDirectory()
        self.root = Path(self.tmpdir.name)
        self.mcp_token_file = _write_0600(self.root, "mcp.token", MCP_TOKEN)
        self.rest_token_file = _write_0600(self.root, "rest.token", REST_TOKEN)
        self.state = _StubState()
        self.server, self.thread, self.url = _start_stub_server(self.state)

    def tearDown(self) -> None:
        self.server.shutdown()
        self.server.server_close()
        self.tmpdir.cleanup()

    def _assert_no_secrets(self, text: str) -> None:
        self.assertNotIn(MCP_TOKEN, text)
        self.assertNotIn(ROTATED_MCP_TOKEN, text)
        self.assertNotIn(REST_TOKEN, text)
        self.assertNotIn("fmmcp_obs1_", text)

    def test_token_file_permissions_symlinks_and_secret_redaction(self) -> None:
        redactor = oa.SecretRedactor()
        loaded = oa.load_token(token_file=self.mcp_token_file, token_env=None, redactor=redactor, required=True)
        self.assertEqual(loaded, MCP_TOKEN)

        bad_mode = self.root / "bad.token"
        bad_mode.write_text(MCP_TOKEN + "\n", encoding="utf-8")
        os.chmod(bad_mode, 0o644)
        with self.assertRaises(oa.AcceptanceError):
            oa.read_token_file(bad_mode)

        sym = self.root / "sym.token"
        os.symlink(self.mcp_token_file, sym)
        with self.assertRaises(oa.AcceptanceError):
            oa.read_token_file(sym)

        with self.assertRaises(oa.SecretLeakError):
            redactor.assert_clean(json.dumps({"oops": MCP_TOKEN}))
        with self.assertRaises(oa.SecretLeakError):
            redactor.assert_clean('{"token":"fmmcp_obs1_raw_value_12345"}')
        self.assertNotIn(MCP_TOKEN, redactor.redact_text(f"error with Authorization: Bearer {MCP_TOKEN}"))

        with self.assertRaises(oa.AcceptanceError):
            oa.parse_loopback_url("http://example.com:3197/v2/mcp")

    def test_pre_connect_and_off_mode_html_rejection(self) -> None:
        off_state = _StubState()
        off_state.profile_off = True
        off_srv, _, off_url = _start_stub_server(off_state)
        try:
            buf = io.StringIO()
            with contextlib.redirect_stdout(buf):
                rc = oa.main([
                    "pre-connect",
                    "--url", self.url,
                    "--token-file", str(self.mcp_token_file),
                    "--rest-token-file", str(self.rest_token_file),
                    "--profile-off-url", off_url,
                    "--source-tag", "synthetic",
                ])
            out = buf.getvalue()
            self.assertEqual(rc, 0, out)
            self._assert_no_secrets(out)
            doc = json.loads(out)
            self.assertEqual(doc["verdict"], "PASS")
            for key in (
                "unauthenticated_401",
                "invalid_bearer_401",
                "rest_token_rejected_on_mcp_401",
                "mcp_token_rejected_on_rest_401",
                "foreign_origin_403",
                "get_method_405",
                "profile_off_json_404",
            ):
                self.assertEqual(doc["checks"][key]["verdict"], "PASS")

            # HTML 404 fallback in off mode MUST fail closed.
            off_state.profile_off_html = True
            buf2 = io.StringIO()
            with contextlib.redirect_stdout(buf2):
                rc2 = oa.main([
                    "pre-connect",
                    "--url", self.url,
                    "--token-file", str(self.mcp_token_file),
                    "--rest-token-file", str(self.rest_token_file),
                    "--profile-off-url", off_url,
                    "--source-tag", "synthetic",
                ])
            self.assertEqual(rc2, 1)
            self.assertEqual(json.loads(buf2.getvalue())["checks"]["profile_off_json_404"]["verdict"], "FAIL")
        finally:
            off_srv.shutdown()
            off_srv.server_close()

    def test_run_live_observation_headers_and_semantic_guards(self) -> None:
        buf = io.StringIO()
        with contextlib.redirect_stdout(buf):
            rc = oa.main([
                "run-live-observation",
                "--url", self.url,
                "--token-file", str(self.mcp_token_file),
                "--source-tag", "synthetic",
            ])
        out = buf.getvalue()
        self.assertEqual(rc, 0, out)
        self._assert_no_secrets(out)
        doc = json.loads(out)
        self.assertEqual(doc["verdict"], "PASS")
        self.assertEqual(doc["protocol_version"], "2026-07-28")
        for tool in oa.OBSERVER_TOOLS:
            self.assertIn(tool, doc["steps"])
            self.assertEqual(doc["steps"][tool]["violations"], [])
        self.assertEqual(doc["case_evidence"]["O04"]["status"], "PASS")
        self.assertEqual(doc["case_evidence"]["O05"]["status"], "PASS")
        self.assertEqual(doc["case_evidence"]["O06"]["status"], "PASS")
        self.assertEqual(doc["case_evidence"]["O08"]["status"], "PASS")
        self.assertEqual(doc["case_evidence"]["O10"]["status"], "PASS")
        self.assertEqual(doc["case_evidence"]["O01"]["status"], "NOT VERIFIED")

        # Missing Cache-Control: no-store must fail.
        self.state.omit_no_store = True
        buf2 = io.StringIO()
        with contextlib.redirect_stdout(buf2):
            rc2 = oa.main(["run-live-observation", "--url", self.url, "--token-file", str(self.mcp_token_file), "--source-tag", "synthetic"])
        self.assertEqual(rc2, 1)
        self.state.omit_no_store = False

        # Oversized (>64 KiB) wire body must fail.
        self.state.oversized_response = True
        buf3 = io.StringIO()
        with contextlib.redirect_stdout(buf3):
            rc3 = oa.main(["run-live-observation", "--url", self.url, "--token-file", str(self.mcp_token_file), "--source-tag", "synthetic"])
        self.assertEqual(rc3, 1)
        self.state.oversized_response = False

        # Semantic violation (max_steps + converged=True) must fail.
        self.state.corrupt_max_steps_converged = True
        buf4 = io.StringIO()
        with contextlib.redirect_stdout(buf4):
            rc4 = oa.main(["run-live-observation", "--url", self.url, "--token-file", str(self.mcp_token_file), "--source-tag", "synthetic"])
        self.assertEqual(rc4, 1)
        self.assertIn("fm_get_solver_status:non_convergent_reason_claimed_converged:max_steps", json.loads(buf4.getvalue())["violations"])
        self.state.corrupt_max_steps_converged = False

        # structuredContent vs TextContent mismatch must fail.
        self.state.mismatch_text_content = True
        buf5 = io.StringIO()
        with contextlib.redirect_stdout(buf5):
            rc5 = oa.main(["run-live-observation", "--url", self.url, "--token-file", str(self.mcp_token_file), "--source-tag", "synthetic"])
        self.assertEqual(rc5, 1)
        self.state.mismatch_text_content = False

    def test_verify_fixtures_and_default_cases_gate_mode(self) -> None:
        cases_path = MCP_DIR / "fixtures" / "observer_cases.json"
        buf = io.StringIO()
        with contextlib.redirect_stdout(buf):
            rc = oa.main(["verify-fixtures", "--cases", str(cases_path)])
        out = buf.getvalue()
        self.assertEqual(rc, 0, out)
        doc = json.loads(out)
        self.assertEqual(doc["fixture_contract_verdict"], "PASS")
        self.assertEqual(doc["verdict"], "NOT VERIFIED")
        self.assertEqual(doc["case_count"], 12)

        # Default --cases mode WITHOUT evidence MUST fail closed (NOT VERIFIED)
        # and emit a single MCP_ACCEPTANCE_REPORT line that docker_mcp_catalog rejects.
        buf2 = io.StringIO()
        with contextlib.redirect_stdout(buf2):
            rc2 = oa.main(["--cases", str(cases_path)])
        out2 = buf2.getvalue()
        self.assertEqual(rc2, 2)
        parsed = parse_test_counts("python-script", out2, "", required_tests=oa.REQUIRED_CASE_IDS)
        self.assertFalse(parsed["ok"])

        # Default --cases mode WITH verified 12-case evidence (incl. live) passes cleanly.
        ev_file = self.root / "evidence.json"
        ev_file.write_text(
            json.dumps({
                "source_tag": "mixed",
                "cases": {
                    cid: {"status": "PASS", "evidence_source": "live" if cid in {"O01", "O09", "O12"} else "synthetic"}
                    for cid in oa.REQUIRED_CASE_IDS
                },
            }),
            encoding="utf-8",
        )
        buf3 = io.StringIO()
        with contextlib.redirect_stdout(buf3):
            rc3 = oa.main(["--cases", str(cases_path), "--evidence", str(ev_file)])
        out3 = buf3.getvalue()
        self.assertEqual(rc3, 0, out3)
        parsed3 = parse_test_counts("python-script", out3, "", required_tests=oa.REQUIRED_CASE_IDS)
        self.assertTrue(parsed3["ok"], parsed3)
        self.assertEqual(parsed3["passed"], 12)

    def test_benchmark_latency_excludes_pacing_and_supports_grant_refresh(self) -> None:
        self.state.valid_mcp_tokens.add(ROTATED_MCP_TOKEN)
        self.state.hold_seconds = 0.015
        rotate_script = self.root / "rotate.py"
        rotate_script.write_text(
            f"import os, pathlib\n"
            f"p = pathlib.Path({str(self.mcp_token_file)!r})\n"
            f"p.write_text({(ROTATED_MCP_TOKEN + chr(10))!r}, encoding='ascii')\n"
            f"os.chmod(p, 0o600)\n",
            encoding="utf-8",
        )
        buf = io.StringIO()
        with contextlib.redirect_stdout(buf):
            rc = oa.main([
                "benchmark-latency",
                "--url", self.url,
                "--token-file", str(self.mcp_token_file),
                "--calls-per-tool", "4",
                "--warmup", "1",
                "--concurrency", "1,2",
                "--max-rpc-per-minute", "600",
                "--tools", "fm_get_session,fm_get_execution",
                "--grant-refresh-cmd", f"{sys.executable} -B {rotate_script}",
                "--grant-refresh-interval-seconds", "0.01",
                "--source-tag", "synthetic",
            ])
        out = buf.getvalue()
        self.assertEqual(rc, 0, out)
        self._assert_no_secrets(out)
        doc = json.loads(out)
        self.assertEqual(doc["verdict"], "PASS")
        self.assertTrue(doc["pacing_excluded_from_latency"])
        self.assertGreaterEqual(doc["grant_refreshes"], 1)
        self.assertEqual(self.state.peak_in_flight, 2)
        for lvl in ("1", "2"):
            for tool in ("fm_get_session", "fm_get_execution"):
                stats = doc["results_by_concurrency"][lvl][tool]
                self.assertEqual(stats["measured_calls"], 4)
                self.assertEqual(stats["http_429_count"], 0)
                # Pacing interval is 100 ms (200 ms per pair at lvl=2), while actual stub HTTP RTT is ~15 ms.
                self.assertLess(stats["p95_ms"], 80.0)
                self.assertTrue(stats["within_target_p95"])

    def test_benchmark_overload_proves_429_and_retry_after(self) -> None:
        self.state.hold_seconds = 0.08
        self.state.max_concurrent = 2
        buf = io.StringIO()
        with contextlib.redirect_stdout(buf):
            rc = oa.main([
                "benchmark-overload",
                "--url", self.url,
                "--token-file", str(self.mcp_token_file),
                "--concurrency", "4",
                "--source-tag", "synthetic",
            ])
        out = buf.getvalue()
        self.assertEqual(rc, 0, out)
        self._assert_no_secrets(out)
        doc = json.loads(out)
        self.assertEqual(doc["verdict"], "PASS")
        self.assertGreaterEqual(doc["concurrency_test"]["http_429_count"], 1)
        self.assertTrue(doc["concurrency_test"]["retry_after_valid"])

    def test_benchmark_overhead_alternating_paired_windows(self) -> None:
        # 5 pairs: alternating order, < 2% drop -> PASS.
        self.state.solver_throughput_seq = [
            1000.0, 995.0,   # pair 1: baseline, observed (0.5% drop)
            990.0, 1000.0,   # pair 2: observed, baseline (1.0% drop)
            1000.0, 992.0,   # pair 3: baseline, observed (0.8% drop)
            988.0, 1000.0,   # pair 4: observed, baseline (1.2% drop)
            1000.0, 994.0,   # pair 5: baseline, observed (0.6% drop)
        ]
        rest_url = self.url.replace("/v2/mcp", "/v2/sessions/current/diagnostics/solver-profile")
        buf = io.StringIO()
        with contextlib.redirect_stdout(buf):
            rc = oa.main([
                "benchmark-overhead",
                "--url", self.url,
                "--token-file", str(self.mcp_token_file),
                "--windows", "5",
                "--window-seconds", "0.04",
                "--rpc-rate", "50.0",
                "--throughput-source", "rest",
                "--rest-url", rest_url,
                "--rest-token-file", str(self.rest_token_file),
                "--source-tag", "synthetic",
            ])
        out = buf.getvalue()
        self.assertEqual(rc, 0, out)
        self._assert_no_secrets(out)
        doc = json.loads(out)
        self.assertEqual(doc["verdict"], "PASS")
        self.assertEqual(len(doc["pairs"]), 5)
        self.assertEqual(doc["pairs"][0]["order"], ["baseline", "observed"])
        self.assertEqual(doc["pairs"][1]["order"], ["observed", "baseline"])
        self.assertAlmostEqual(doc["median_throughput_drop_pct"], 0.8, places=2)

        # > 2% drop MUST fail.
        self.state.throughput_idx = 0
        self.state.solver_throughput_seq = [1000.0, 950.0, 940.0, 1000.0]
        buf2 = io.StringIO()
        with contextlib.redirect_stdout(buf2):
            rc2 = oa.main([
                "benchmark-overhead",
                "--url", self.url,
                "--token-file", str(self.mcp_token_file),
                "--windows", "2",
                "--window-seconds", "0.02",
                "--rpc-rate", "50.0",
                "--throughput-source", "rest",
                "--rest-url", rest_url,
                "--rest-token-file", str(self.rest_token_file),
                "--source-tag", "synthetic",
            ])
        self.assertEqual(rc2, 1)
        self.assertEqual(json.loads(buf2.getvalue())["verdict"], "FAIL")


if __name__ == "__main__":
    unittest.main()
