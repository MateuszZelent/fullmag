#!/usr/bin/env python3
"""Independent P09 Streamable HTTP MCP (2026-07-28) acceptance & benchmark client.

Pure Python 3 standard library only (zero external dependencies, zero secret leaks).
Speaks pinned MCP ``2026-07-28`` over loopback ``POST /v2/mcp``, enforces
``Cache-Control: no-store`` and the 64 KiB (65 536 B) UTF-8 wire response budget
on every call, validates ``structuredContent`` parity with ``TextContent``, and
supports all P09 qualification subcommands:

- ``pre-connect``: verify unauthenticated 401, swapped REST/MCP token 401,
  foreign Origin 403, GET 405, and profile-off JSON 404 (non-HTML).
- ``run-live-observation``: run ``server/discover``, ``tools/list``, and all 8
  ``observer.v1`` tools against a live running or completed session.
- ``verify-fixtures``: validate ``scripts/mcp/fixtures/observer_cases.json``
  coverage for all 12 cases (O01-O12) and optionally grade recorded evidence.
- ``benchmark-latency``: warmed-up per-tool latency benchmark at concurrency 1
  and 2, paced below 60 RPC/min (with optional ``--grant-refresh-cmd``),
  measuring ONLY HTTP RPC round-trip time (never pacing sleep or LLM time).
- ``benchmark-overload``: separate concurrency (>2/grant) and optional rate-burst
  overload check proving HTTP 429 + ``Retry-After``.
- ``benchmark-overhead``: 5 paired alternating windows (baseline vs 1 RPC/s
  observer traffic) on an active solver measuring median throughput drop vs <= 2%.
- Default ``--cases <path>`` mode (invoked by ``docker_mcp_checks.py`` P09):
  validates fixture contract and grades recorded evidence, emitting a single
  ``MCP_ACCEPTANCE_REPORT {...}`` line (failing closed as ``NOT VERIFIED`` when
  no real execution evidence is supplied).
"""
from __future__ import annotations

import argparse
from collections.abc import Callable, Mapping, Sequence
from concurrent.futures import ThreadPoolExecutor
from dataclasses import dataclass
from datetime import datetime, timezone
import http.client
import json
import math
import os
from pathlib import Path
import platform
import re
import shlex
import stat
import statistics
import subprocess
import sys
import threading
import time
import urllib.parse
from uuid import uuid4


REPORT_SCHEMA = "fullmag.mcp.observer_acceptance_report.v1"
FIXTURE_SCHEMA = "fullmag.mcp.observer_acceptance_cases.v1"
OBSERVER_SCHEMA = "fullmag.mcp.observer.v1"
PROTOCOL_VERSION = "2026-07-28"
META_PROTOCOL_VERSION_KEY = "io.modelcontextprotocol/protocolVersion"
META_CLIENT_CAPABILITIES_KEY = "io.modelcontextprotocol/clientCapabilities"
CLIENT_NAME = "fullmag-mcp-observer-acceptance"
CLIENT_VERSION = "1.0.0"

MAX_REQUEST_BODY_BYTES = 32 * 1024
MAX_RESPONSE_WIRE_BYTES = 64 * 1024
MAX_TOKEN_FILE_BYTES = 512
MAX_DIAGNOSTICS_SCAN = 100
MAX_PAGE_LIMIT = 25
MAX_RESULT_SCALARS = 8
MAX_RESULT_REFS = 25
MAX_STAGE_IDS = 25

LOOPBACK_HOSTS = frozenset({"127.0.0.1", "localhost", "::1"})
REQUIRED_CASE_IDS = tuple(f"O{i:02d}" for i in range(1, 13))
OBSERVER_TOOLS = (
    "fm_get_session",
    "fm_get_model",
    "fm_get_script",
    "fm_get_execution",
    "fm_get_solver_status",
    "fm_get_performance",
    "fm_get_diagnostics",
    "fm_get_results",
)
LIVE_REF_KEYS = (
    "api_instance_id",
    "session_id",
    "session_epoch",
    "request_scope_epoch",
    "scene_revision",
    "script_revision",
    "run_id",
    "attempt_id",
    "ownership_epoch",
)
DECIMAL_U64_RE = re.compile(r"^(?:0|[1-9][0-9]{0,19})$")
SHA256_HEX_RE = re.compile(r"^[0-9a-f]{64}$")
SAFE_KEY_RE = re.compile(r"^[a-z][a-z0-9_.-]{0,63}$")
MCP_TOKEN_PATTERN = re.compile(r"fmmcp_obs1_[A-Za-z0-9._-]+")
BEARER_PATTERN = re.compile(r"(?i)\bBearer\s+[A-Za-z0-9._~+/=-]{8,}")

STAGE_METRIC_UNITS: Mapping[str, str] = {
    "max_torque_Apm": "A/m",
    "max_torque_T": "T",
    "max_rhs_norm_per_s": "1/s",
    "total_energy_plateau_range_J": "J",
    "relaxation_time_s": "s",
    "steps": "1",
    "numerical_stagnation": "1",
}


class AcceptanceError(RuntimeError):
    """Fail-closed operational or validation error in the acceptance client."""


class SecretLeakError(AcceptanceError):
    """Raised if a secret or bearer token is detected in outgoing report text."""


class SecretRedactor:
    """Tracks every loaded secret and enforces zero-leak guarantees on reports."""

    def __init__(self) -> None:
        self._lock = threading.Lock()
        self._secrets: set[str] = set()

    def register(self, secret: str | None) -> None:
        if not secret:
            return
        trimmed = secret.strip()
        if len(trimmed) >= 6:
            with self._lock:
                self._secrets.add(trimmed)

    def redact_text(self, text: str) -> str:
        result = text
        with self._lock:
            ordered = sorted(self._secrets, key=len, reverse=True)
        for secret in ordered:
            if secret in result:
                result = result.replace(secret, "<REDACTED>")
        result = MCP_TOKEN_PATTERN.sub("<REDACTED_MCP_TOKEN>", result)
        result = BEARER_PATTERN.sub("Bearer <REDACTED>", result)
        return result

    def assert_clean(self, serialized: str) -> None:
        with self._lock:
            snapshot = tuple(self._secrets)
        for secret in snapshot:
            if secret in serialized:
                raise SecretLeakError("Refusing to emit report: loaded secret detected in payload")
        if MCP_TOKEN_PATTERN.search(serialized):
            raise SecretLeakError("Refusing to emit report: raw fmmcp_obs1_ token detected in payload")
        if BEARER_PATTERN.search(serialized):
            raise SecretLeakError("Refusing to emit report: raw Authorization Bearer value detected")


def _assert_no_symlinks(path: Path, label: str) -> None:
    if not path.is_absolute() or any(part == ".." for part in path.parts):
        raise AcceptanceError(f"{label} must be an absolute path without '..' segments")
    current = Path(path.anchor)
    for part in path.parts[1:]:
        current /= part
        try:
            st = current.lstat()
        except OSError as error:
            raise AcceptanceError(f"Cannot inspect {label}: {error}") from error
        if stat.S_ISLNK(st.st_mode):
            raise AcceptanceError(f"{label} must not traverse a symlink")


def read_token_file(path: Path, *, label: str = "token file") -> str:
    """Read a single-line bearer token from a strictly 0600 non-symlink regular file."""
    candidate = path if path.is_absolute() else (Path.cwd() / path)
    _assert_no_symlinks(candidate, label)
    flags = os.O_RDONLY | getattr(os, "O_NOFOLLOW", 0) | getattr(os, "O_NONBLOCK", 0)
    try:
        fd = os.open(candidate, flags)
    except OSError as error:
        raise AcceptanceError(f"Cannot open {label}: {error}") from error
    try:
        st = os.fstat(fd)
        if not stat.S_ISREG(st.st_mode) or st.st_nlink != 1:
            raise AcceptanceError(f"{label} must be a regular non-hardlinked file")
        if hasattr(os, "getuid") and st.st_uid != os.getuid():
            raise AcceptanceError(f"{label} must be owned by the current user")
        if os.name == "posix" and stat.S_IMODE(st.st_mode) != 0o600:
            raise AcceptanceError(
                f"{label} must have mode 0600 (observed {oct(stat.S_IMODE(st.st_mode))})"
            )
        if st.st_size > MAX_TOKEN_FILE_BYTES:
            raise AcceptanceError(f"{label} exceeds {MAX_TOKEN_FILE_BYTES} bytes")
        raw = os.read(fd, MAX_TOKEN_FILE_BYTES + 1)
        if len(raw) > MAX_TOKEN_FILE_BYTES:
            raise AcceptanceError(f"{label} exceeds {MAX_TOKEN_FILE_BYTES} bytes")
    finally:
        os.close(fd)
    try:
        token = raw.decode("ascii").strip()
    except UnicodeDecodeError as error:
        raise AcceptanceError(f"{label} must contain ASCII text") from error
    if not token or any(ch in token for ch in ("\r", "\n", " ", "\t")):
        raise AcceptanceError(f"{label} must contain a single non-empty token without whitespace")
    return token


def load_token(
    *,
    token_file: Path | None,
    token_env: str | None,
    redactor: SecretRedactor,
    required: bool,
    label: str = "MCP bearer token",
) -> str | None:
    """Load bearer token ONLY from a 0600 file or named environment variable."""
    if token_file is not None and token_env:
        raise AcceptanceError(f"Specify either --token-file or --token-env for {label}, not both")
    token: str | None = None
    if token_file is not None:
        token = read_token_file(token_file, label=label)
    elif token_env:
        raw = os.environ.get(token_env, "").strip()
        if not raw:
            if required:
                raise AcceptanceError(f"Environment variable {token_env!r} for {label} is empty or unset")
            return None
        if any(ch in raw for ch in ("\r", "\n", " ", "\t")):
            raise AcceptanceError(f"Environment variable {token_env!r} for {label} contains whitespace")
        token = raw
    elif required:
        raise AcceptanceError(f"{label} requires --token-file (0600) or --token-env")
    if token is not None:
        redactor.register(token)
    return token


def parse_loopback_url(raw_url: str, *, expected_path: str | None = "/v2/mcp") -> tuple[str, int, str]:
    """Validate a loopback-only HTTP URL (and exact /v2/mcp path when required)."""
    parsed = urllib.parse.urlsplit(raw_url)
    if parsed.scheme != "http":
        raise AcceptanceError(f"Observer URL must use http:// on loopback (got {parsed.scheme!r})")
    host = parsed.hostname
    if host not in LOOPBACK_HOSTS:
        raise AcceptanceError(
            f"Observer URL host must be loopback (127.0.0.1, localhost, or ::1); got {host!r}"
        )
    if parsed.username is not None or parsed.password is not None:
        raise AcceptanceError("Observer URL must not embed credentials")
    if parsed.query or parsed.fragment:
        raise AcceptanceError("Observer URL must not contain query parameters or fragments")
    port = parsed.port
    if port is None or not (1 <= port <= 65535):
        raise AcceptanceError("Observer URL must specify an explicit valid loopback port")
    path = parsed.path or "/"
    if expected_path is not None and path != expected_path:
        raise AcceptanceError(f"Observer MCP endpoint path must be exact {expected_path!r}; got {path!r}")
    return host, port, path


def rfc3986_percent_encode(value: str) -> str:
    """Encode Mcp-Name strictly with RFC 3986 unreserved characters kept literal."""
    return urllib.parse.quote(value, safe="-._~")


def parse_strict_json(raw: bytes) -> object:
    """Parse UTF-8 JSON while rejecting NaN, Infinity, and -Infinity."""
    def _reject_constant(token: str) -> None:
        raise ValueError(f"Non-finite JSON constant rejected: {token}")

    return json.loads(raw.decode("utf-8"), parse_constant=_reject_constant)


def has_cache_control_no_store(headers: Mapping[str, str]) -> bool:
    raw = headers.get("cache-control", "")
    directives = [part.strip().lower() for part in raw.split(",") if part.strip()]
    return "no-store" in directives


@dataclass(frozen=True)
class RawHttpResponse:
    status: int
    reason: str
    headers: dict[str, str]
    body_bytes: bytes
    latency_ms: float

    @property
    def wire_bytes(self) -> int:
        return len(self.body_bytes)

    @property
    def cache_control_no_store(self) -> bool:
        return has_cache_control_no_store(self.headers)


@dataclass
class RpcCallResult:
    method: str
    tool_name: str | None
    rpc_id: str
    http_status: int
    latency_ms: float
    wire_bytes: int
    cache_control_no_store: bool
    headers: dict[str, str]
    jsonrpc_body: dict | None
    structured_content: dict | None
    text_content_json: dict | None
    is_error: bool
    protocol_violations: list[str]


class McpObserverClient:
    """Thread-safe pinned MCP 2026-07-28 Streamable HTTP client over loopback."""

    def __init__(
        self,
        url: str,
        *,
        token: str | None,
        redactor: SecretRedactor,
        timeout_seconds: float = 10.0,
    ) -> None:
        self.host, self.port, self.path = parse_loopback_url(url, expected_path="/v2/mcp")
        self.url = url
        self._token_lock = threading.Lock()
        self._token = token
        self.redactor = redactor
        self.timeout_seconds = timeout_seconds
        self._counter_lock = threading.Lock()
        self._counter = 0
        self._local = threading.local()
        self._conns_lock = threading.Lock()
        self._all_conns: list[http.client.HTTPConnection] = []

    def __enter__(self) -> McpObserverClient:
        return self

    def __exit__(self, exc_type: object, exc: object, tb: object) -> None:
        self.close()

    def close(self) -> None:
        with self._conns_lock:
            conns = list(self._all_conns)
            self._all_conns.clear()
        for conn in conns:
            try:
                conn.close()
            except OSError:
                pass
        self._local.conn = None

    def set_token(self, token: str | None) -> None:
        if token is not None:
            self.redactor.register(token)
        with self._token_lock:
            self._token = token

    def _current_token(self) -> str | None:
        with self._token_lock:
            return self._token

    def _next_rpc_id(self, prefix: str = "acc") -> str:
        with self._counter_lock:
            self._counter += 1
            seq = self._counter
        return f"{prefix}-{seq}-{uuid4().hex[:8]}"

    def _get_connection(self) -> http.client.HTTPConnection:
        conn = getattr(self._local, "conn", None)
        if conn is None:
            conn = http.client.HTTPConnection(self.host, self.port, timeout=self.timeout_seconds)
            self._local.conn = conn
            with self._conns_lock:
                self._all_conns.append(conn)
        return conn

    def _reset_connection(self) -> None:
        conn = getattr(self._local, "conn", None)
        if conn is not None:
            try:
                conn.close()
            except OSError:
                pass
            self._local.conn = None

    def raw_request(
        self,
        http_method: str,
        *,
        path: str | None = None,
        headers: Mapping[str, str] | None = None,
        body: bytes | None = None,
        fresh_connection: bool = False,
    ) -> RawHttpResponse:
        target_path = self.path if path is None else path
        req_headers = dict(headers or {})
        if body is not None and len(body) > MAX_REQUEST_BODY_BYTES:
            raise AcceptanceError(
                f"Outbound request ({len(body)} B) exceeds 32 KiB limit ({MAX_REQUEST_BODY_BYTES} B)"
            )
        if fresh_connection:
            conn = http.client.HTTPConnection(self.host, self.port, timeout=self.timeout_seconds)
            try:
                started = time.perf_counter()
                conn.request(http_method, target_path, body=body, headers=req_headers)
                resp = conn.getresponse()
                resp_body = resp.read()
                elapsed_ms = (time.perf_counter() - started) * 1000.0
                lower_headers = {k.lower(): v for k, v in resp.getheaders()}
                return RawHttpResponse(
                    status=resp.status,
                    reason=resp.reason,
                    headers=lower_headers,
                    body_bytes=resp_body,
                    latency_ms=elapsed_ms,
                )
            finally:
                try:
                    conn.close()
                except OSError:
                    pass

        for attempt in range(2):
            conn = self._get_connection()
            try:
                started = time.perf_counter()
                conn.request(http_method, target_path, body=body, headers=req_headers)
                resp = conn.getresponse()
                resp_body = resp.read()
                elapsed_ms = (time.perf_counter() - started) * 1000.0
                lower_headers = {k.lower(): v for k, v in resp.getheaders()}
                return RawHttpResponse(
                    status=resp.status,
                    reason=resp.reason,
                    headers=lower_headers,
                    body_bytes=resp_body,
                    latency_ms=elapsed_ms,
                )
            except (http.client.RemoteDisconnected, http.client.BadStatusLine, ConnectionResetError, BrokenPipeError):
                self._reset_connection()
                if attempt == 1:
                    raise
        raise AcceptanceError("Unreachable HTTP retry loop")

    def rpc(
        self,
        method: str,
        params: Mapping[str, object] | None = None,
        *,
        tool_name: str | None = None,
        token_override: str | None = None,
        omit_auth: bool = False,
        extra_headers: Mapping[str, str] | None = None,
        fresh_connection: bool = False,
    ) -> RpcCallResult:
        rpc_id = self._next_rpc_id()
        full_params: dict[str, object] = dict(params or {})
        meta = dict(full_params.get("_meta") or {}) if isinstance(full_params.get("_meta"), Mapping) else {}
        meta[META_PROTOCOL_VERSION_KEY] = PROTOCOL_VERSION
        meta.setdefault(META_CLIENT_CAPABILITIES_KEY, {})
        full_params["_meta"] = meta
        payload = {
            "jsonrpc": "2.0",
            "id": rpc_id,
            "method": method,
            "params": full_params,
        }
        body = json.dumps(payload, ensure_ascii=False, separators=(",", ":")).encode("utf-8")

        headers: dict[str, str] = {
            "Content-Type": "application/json",
            "Accept": "application/json, text/event-stream",
            "MCP-Protocol-Version": PROTOCOL_VERSION,
            "Mcp-Method": method,
        }
        if method == "tools/call":
            if not tool_name:
                raise AcceptanceError("tools/call requires tool_name for Mcp-Name header")
            headers["Mcp-Name"] = rfc3986_percent_encode(tool_name)
        if not omit_auth:
            tok = self._current_token() if token_override is None else token_override
            if tok:
                headers["Authorization"] = f"Bearer {tok}"
        if extra_headers:
            headers.update(extra_headers)

        raw = self.raw_request("POST", headers=headers, body=body, fresh_connection=fresh_connection)
        violations: list[str] = []
        if raw.wire_bytes > MAX_RESPONSE_WIRE_BYTES:
            violations.append(
                f"response_wire_bytes_exceeded:{raw.wire_bytes}>{MAX_RESPONSE_WIRE_BYTES}"
            )
        if raw.status == 200 and not raw.cache_control_no_store:
            violations.append("missing_cache_control_no_store")

        parsed_body: dict | None = None
        structured: dict | None = None
        text_json: dict | None = None
        is_error = False

        if raw.body_bytes:
            try:
                decoded = parse_strict_json(raw.body_bytes)
                if isinstance(decoded, dict):
                    parsed_body = decoded
                else:
                    violations.append("jsonrpc_body_not_object")
            except (UnicodeDecodeError, ValueError) as error:
                if raw.status == 200:
                    violations.append(f"invalid_json_body:{error}")

        if raw.status == 200 and isinstance(parsed_body, dict):
            if parsed_body.get("jsonrpc") != "2.0":
                violations.append("jsonrpc_version_not_2.0")
            if parsed_body.get("id") != rpc_id:
                violations.append("jsonrpc_id_mismatch")
            result = parsed_body.get("result")
            if method == "tools/call" and isinstance(result, dict):
                is_error = bool(result.get("isError", False))
                sc = result.get("structuredContent")
                if isinstance(sc, dict):
                    structured = sc
                else:
                    violations.append("missing_structured_content")
                content = result.get("content")
                if isinstance(content, list) and content:
                    first = content[0]
                    if isinstance(first, dict) and first.get("type") == "text" and isinstance(first.get("text"), str):
                        try:
                            parsed_text = parse_strict_json(first["text"].encode("utf-8"))
                            if isinstance(parsed_text, dict):
                                text_json = parsed_text
                            else:
                                violations.append("text_content_not_object")
                        except (UnicodeDecodeError, ValueError) as error:
                            violations.append(f"invalid_text_content_json:{error}")
                    else:
                        violations.append("missing_text_content_block")
                else:
                    violations.append("empty_tool_content_array")
                if structured is not None and text_json is not None and structured != text_json:
                    violations.append("structured_content_text_content_mismatch")

        return RpcCallResult(
            method=method,
            tool_name=tool_name,
            rpc_id=rpc_id,
            http_status=raw.status,
            latency_ms=raw.latency_ms,
            wire_bytes=raw.wire_bytes,
            cache_control_no_store=raw.cache_control_no_store,
            headers=raw.headers,
            jsonrpc_body=parsed_body,
            structured_content=structured,
            text_content_json=text_json,
            is_error=is_error,
            protocol_violations=violations,
        )

    def discover(self) -> RpcCallResult:
        return self.rpc("server/discover", {})

    def list_tools(self) -> tuple[list[dict], list[RpcCallResult]]:
        tools: list[dict] = []
        calls: list[RpcCallResult] = []
        cursor: str | None = None
        for _ in range(16):
            params: dict[str, object] = {}
            if cursor is not None:
                params["cursor"] = cursor
            res = self.rpc("tools/list", params)
            calls.append(res)
            if res.http_status != 200 or not isinstance(res.jsonrpc_body, dict):
                break
            result = res.jsonrpc_body.get("result")
            if not isinstance(result, dict):
                break
            page_tools = result.get("tools")
            if isinstance(page_tools, list):
                tools.extend(item for item in page_tools if isinstance(item, dict))
            next_cursor = result.get("nextCursor")
            if isinstance(next_cursor, str) and next_cursor:
                cursor = next_cursor
            else:
                break
        return tools, calls

    def call_tool(
        self,
        tool_name: str,
        arguments: Mapping[str, object] | None = None,
        *,
        fresh_connection: bool = False,
    ) -> RpcCallResult:
        params: dict[str, object] = {
            "name": tool_name,
            "arguments": dict(arguments or {}),
        }
        return self.rpc(
            "tools/call",
            params,
            tool_name=tool_name,
            fresh_connection=fresh_connection,
        )


def _is_decimal_u64(value: object) -> bool:
    if not isinstance(value, str) or not DECIMAL_U64_RE.fullmatch(value):
        return False
    return int(value) <= (1 << 64) - 1


def _is_finite_number(value: object) -> bool:
    return isinstance(value, (int, float)) and not isinstance(value, bool) and math.isfinite(float(value))


def validate_live_ref(ref: object) -> list[str]:
    violations: list[str] = []
    if not isinstance(ref, dict):
        return ["ref_not_object"]
    if set(ref.keys()) != set(LIVE_REF_KEYS):
        violations.append(f"ref_keys_mismatch:{sorted(ref.keys())}")
    for key in ("api_instance_id", "session_id", "session_epoch", "request_scope_epoch"):
        val = ref.get(key)
        if not isinstance(val, str) or not val or len(val.encode("utf-8")) > 256:
            violations.append(f"invalid_ref_{key}")
    for key in ("scene_revision", "script_revision", "ownership_epoch"):
        val = ref.get(key)
        if val is not None and not _is_decimal_u64(val):
            violations.append(f"invalid_ref_{key}_decimal_u64")
    for key in ("run_id", "attempt_id"):
        val = ref.get(key)
        if val is not None and (not isinstance(val, str) or not val or len(val.encode("utf-8")) > 256):
            violations.append(f"invalid_ref_{key}")
    return violations


def validate_tool_envelope(tool_name: str, call: RpcCallResult) -> list[str]:
    """Validate observer.v1 wire envelope & scientific/security invariants."""
    violations = list(call.protocol_violations)
    if call.http_status != 200:
        violations.append(f"unexpected_http_status:{call.http_status}")
        return violations
    sc = call.structured_content
    if not isinstance(sc, dict):
        violations.append("missing_structured_content")
        return violations
    if sc.get("schema") != OBSERVER_SCHEMA:
        violations.append(f"unexpected_schema:{sc.get('schema')!r}")
    if not isinstance(sc.get("request_id"), str) or not sc["request_id"]:
        violations.append("missing_request_id")

    if call.is_error:
        err = sc.get("error")
        if not isinstance(err, dict):
            violations.append("missing_error_object")
        else:
            for req in ("code", "retryable", "next_action"):
                if req not in err:
                    violations.append(f"missing_error_{req}")
        for forbidden in ("ref", "data"):
            if forbidden in sc:
                violations.append(f"error_envelope_contains_{forbidden}")
        return violations

    violations.extend(validate_live_ref(sc.get("ref")))
    if not _is_decimal_u64(sc.get("revision")):
        violations.append("invalid_revision_decimal_u64")
    availability = sc.get("availability")
    if availability not in {"available", "partial", "unavailable"}:
        violations.append(f"invalid_availability:{availability!r}")
    warnings = sc.get("warnings")
    if not isinstance(warnings, list):
        violations.append("warnings_not_list")
        warnings = []
    data = sc.get("data")
    if availability == "unavailable":
        if data is not None:
            violations.append("unavailable_must_have_null_data")
        if not warnings:
            violations.append("unavailable_requires_warning_reason")
    elif availability in {"available", "partial"}:
        if not isinstance(data, dict):
            violations.append("available_or_partial_requires_data_object")

    if not isinstance(data, dict):
        return violations

    ref = sc.get("ref") if isinstance(sc.get("ref"), dict) else {}

    if tool_name == "fm_get_session":
        stage_ids = data.get("stage_ids")
        if not isinstance(stage_ids, list) or len(stage_ids) > MAX_STAGE_IDS:
            violations.append("session_stage_ids_invalid_or_exceeds_bound")
    elif tool_name == "fm_get_model":
        objects = data.get("objects")
        if not isinstance(objects, list) or len(objects) > MAX_PAGE_LIMIT:
            violations.append("model_objects_invalid_or_exceeds_bound")
        elif not _is_decimal_u64(data.get("total_objects")):
            violations.append("model_total_objects_not_decimal_u64")
    elif tool_name == "fm_get_script":
        if data.get("disk_state") != "unknown":
            violations.append(f"script_disk_state_not_unknown:{data.get('disk_state')!r}")
        sha = data.get("content_sha256")
        if not isinstance(sha, str) or not SHA256_HEX_RE.fullmatch(sha):
            violations.append("script_content_sha256_invalid")
        if ref.get("script_revision") != data.get("script_revision"):
            violations.append("script_revision_ref_mismatch")
        if ref.get("scene_revision") != data.get("current_scene_revision"):
            violations.append("script_current_scene_revision_ref_mismatch")
    elif tool_name == "fm_get_execution":
        executed = data.get("executed")
        evidence = data.get("evidence")
        if not isinstance(evidence, dict):
            violations.append("execution_missing_evidence")
        elif executed is not None:
            if evidence.get("attempt_bound_proof") is not True:
                violations.append("executed_without_attempt_bound_proof")
            if evidence.get("solve_started_proof") is not True:
                violations.append("executed_without_solve_started_proof")
            if ref.get("attempt_id") != executed.get("attempt_id"):
                violations.append("executed_attempt_id_mismatch")
    elif tool_name == "fm_get_solver_status":
        reason = data.get("reason")
        converged = data.get("converged")
        if reason in {"max_steps", "user_cancelled", "backend_error"} and converged is True:
            violations.append(f"non_convergent_reason_claimed_converged:{reason}")
        metric = data.get("metric")
        if metric is not None:
            if not isinstance(metric, dict):
                violations.append("solver_metric_not_object")
            else:
                m_name = metric.get("name")
                m_unit = metric.get("unit")
                expected_unit = STAGE_METRIC_UNITS.get(str(m_name))
                if expected_unit is None or m_unit != expected_unit:
                    violations.append(f"solver_metric_unit_mismatch:{m_name}:{m_unit}")
                if not _is_finite_number(metric.get("value")):
                    violations.append("solver_metric_value_not_finite")
    elif tool_name == "fm_get_performance":
        for rate_key in ("solver_rate", "end_to_end_rate", "publish_rate"):
            rate = data.get(rate_key)
            if rate is not None:
                if not isinstance(rate, dict):
                    violations.append(f"{rate_key}_not_object")
                else:
                    if not _is_finite_number(rate.get("value")):
                        violations.append(f"{rate_key}_value_not_finite")
                    for u_key in ("source_revision", "window_step_count", "window_wall_time_ns"):
                        if not _is_decimal_u64(rate.get(u_key)):
                            violations.append(f"{rate_key}_{u_key}_not_decimal_u64")
    elif tool_name == "fm_get_diagnostics":
        scanned = data.get("scanned_records")
        entries = data.get("entries")
        if not isinstance(scanned, int) or scanned < 0 or scanned > MAX_DIAGNOSTICS_SCAN:
            violations.append(f"diagnostics_scanned_records_out_of_bound:{scanned!r}")
        if not isinstance(entries, list) or len(entries) > MAX_PAGE_LIMIT:
            violations.append("diagnostics_entries_out_of_bound")
        else:
            for entry in entries:
                if not isinstance(entry, dict):
                    violations.append("diagnostic_entry_not_object")
                    continue
                params = entry.get("safe_params", {})
                if isinstance(params, dict):
                    for key in params:
                        if not isinstance(key, str) or not SAFE_KEY_RE.fullmatch(key):
                            violations.append(f"unsafe_diagnostic_param_key:{key!r}")
    elif tool_name == "fm_get_results":
        latest = data.get("latest_scalar")
        if latest is not None:
            if not isinstance(latest, dict):
                violations.append("latest_scalar_not_object")
            else:
                if ref.get("run_id") != latest.get("run_id"):
                    violations.append("latest_scalar_run_id_mismatch")
                quantities = latest.get("quantities")
                if not isinstance(quantities, list) or len(quantities) > MAX_RESULT_SCALARS:
                    violations.append("latest_scalar_quantities_out_of_bound")
                else:
                    for item in quantities:
                        if not isinstance(item, dict):
                            violations.append("scalar_quantity_not_object")
                            continue
                        status = item.get("status")
                        val = item.get("value")
                        if status == "verified" and not _is_finite_number(val):
                            violations.append("verified_quantity_missing_finite_value")
                        elif status in {"missing", "unlinked"} and val is not None:
                            violations.append(f"{status}_quantity_has_non_null_value")
        refs = data.get("stage_result_refs")
        if not isinstance(refs, list) or len(refs) > MAX_RESULT_REFS:
            violations.append("stage_result_refs_out_of_bound")

    return violations


def _git_head_sha(repo_root: Path | None = None) -> str:
    root = repo_root if repo_root is not None else Path(__file__).resolve().parents[2]
    try:
        proc = subprocess.run(
            ["git", "-C", str(root), "rev-parse", "HEAD"],
            capture_output=True,
            text=True,
            timeout=5,
            check=False,
        )
        sha = proc.stdout.strip()
        if proc.returncode == 0 and re.fullmatch(r"[0-9a-f]{40}", sha):
            return sha
    except (OSError, subprocess.SubprocessError):
        pass
    return "unknown"


def _hardware_info() -> dict[str, object]:
    info: dict[str, object] = {
        "os": platform.system(),
        "release": platform.release(),
        "machine": platform.machine(),
        "cpu_count": os.cpu_count(),
    }
    try:
        load1, load5, load15 = os.getloadavg()
        info["load_avg"] = [round(load1, 3), round(load5, 3), round(load15, 3)]
    except (AttributeError, OSError):
        pass
    return info


def build_report_envelope(
    subcommand: str,
    *,
    source_tag: str,
    verdict: str,
    payload: Mapping[str, object],
    repo_root: Path | None = None,
) -> dict[str, object]:
    return {
        "schema": REPORT_SCHEMA,
        "observer_schema": OBSERVER_SCHEMA,
        "subcommand": subcommand,
        "timestamp_utc": datetime.now(timezone.utc).strftime("%Y-%m-%dT%H:%M:%SZ"),
        "git_sha": _git_head_sha(repo_root),
        "protocol_version": PROTOCOL_VERSION,
        "client": {
            "name": CLIENT_NAME,
            "version": CLIENT_VERSION,
            "python_version": platform.python_version(),
        },
        "source_tag": source_tag,
        "host": _hardware_info(),
        "verdict": verdict,
        "redaction_verified": True,
        **dict(payload),
    }


def serialize_safe_report(report: Mapping[str, object], redactor: SecretRedactor) -> str:
    text = json.dumps(report, ensure_ascii=False, indent=2, sort_keys=True)
    redactor.assert_clean(text)
    return text


def percentile(values: Sequence[float], pct: float) -> float:
    """Nearest-rank percentile matching standard latency SLA reporting."""
    if not values:
        raise AcceptanceError("Cannot compute percentile of empty sample")
    ordered = sorted(values)
    idx = max(0, min(len(ordered) - 1, math.ceil((pct / 100.0) * len(ordered)) - 1))
    return ordered[idx]


# ---------------------------------------------------------------------------
# Subcommand 1: pre-connect
# ---------------------------------------------------------------------------


def run_pre_connect(
    *,
    url: str,
    mcp_token: str | None,
    rest_token: str | None,
    profile_off_url: str | None,
    redactor: SecretRedactor,
    source_tag: str = "live",
) -> dict[str, object]:
    client = McpObserverClient(url, token=mcp_token, redactor=redactor)
    try:
        return _run_pre_connect_with_client(
            client=client,
            url=url,
            mcp_token=mcp_token,
            rest_token=rest_token,
            profile_off_url=profile_off_url,
            redactor=redactor,
            source_tag=source_tag,
        )
    finally:
        client.close()


def _run_pre_connect_with_client(
    *,
    client: McpObserverClient,
    url: str,
    mcp_token: str | None,
    rest_token: str | None,
    profile_off_url: str | None,
    redactor: SecretRedactor,
    source_tag: str,
) -> dict[str, object]:
    checks: dict[str, dict[str, object]] = {}

    # 1. Unauthenticated POST /v2/mcp -> 401 with WWW-Authenticate and zero data.
    unauth = client.rpc("server/discover", {}, omit_auth=True, fresh_connection=True)
    body_obj = unauth.jsonrpc_body if isinstance(unauth.jsonrpc_body, dict) else {}
    unauth_ok = (
        unauth.http_status == 401
        and "www-authenticate" in unauth.headers
        and "ref" not in body_obj
        and "data" not in body_obj
        and unauth.wire_bytes <= MAX_RESPONSE_WIRE_BYTES
    )
    checks["unauthenticated_401"] = {
        "verdict": "PASS" if unauth_ok else "FAIL",
        "http_status": unauth.http_status,
        "has_www_authenticate": "www-authenticate" in unauth.headers,
        "latency_ms": round(unauth.latency_ms, 3),
        "wire_bytes": unauth.wire_bytes,
    }

    # 2. Invalid dummy bearer token -> 401.
    bad_tok = client.rpc(
        "server/discover",
        {},
        token_override="invalid-dummy-token-000000",
        fresh_connection=True,
    )
    bad_body = bad_tok.jsonrpc_body if isinstance(bad_tok.jsonrpc_body, dict) else {}
    bad_ok = bad_tok.http_status == 401 and "ref" not in bad_body and "data" not in bad_body
    checks["invalid_bearer_401"] = {
        "verdict": "PASS" if bad_ok else "FAIL",
        "http_status": bad_tok.http_status,
        "latency_ms": round(bad_tok.latency_ms, 3),
        "wire_bytes": bad_tok.wire_bytes,
    }

    # 3. Swapped REST token on /v2/mcp -> 401; MCP token on REST status -> 401.
    if rest_token is not None:
        swapped_mcp = client.rpc(
            "server/discover",
            {},
            token_override=rest_token,
            fresh_connection=True,
        )
        checks["rest_token_rejected_on_mcp_401"] = {
            "verdict": "PASS" if swapped_mcp.http_status == 401 else "FAIL",
            "http_status": swapped_mcp.http_status,
            "latency_ms": round(swapped_mcp.latency_ms, 3),
            "wire_bytes": swapped_mcp.wire_bytes,
        }
    else:
        checks["rest_token_rejected_on_mcp_401"] = {
            "verdict": "NOT VERIFIED",
            "reason": "no --rest-token-file/--rest-token-env supplied",
        }

    if mcp_token is not None:
        swapped_rest = client.raw_request(
            "GET",
            path="/v2/sessions/current/status",
            headers={"Authorization": f"Bearer {mcp_token}", "Accept": "application/json"},
            fresh_connection=True,
        )
        checks["mcp_token_rejected_on_rest_401"] = {
            "verdict": "PASS" if swapped_rest.status == 401 else "FAIL",
            "http_status": swapped_rest.status,
            "latency_ms": round(swapped_rest.latency_ms, 3),
            "wire_bytes": swapped_rest.wire_bytes,
        }
    else:
        checks["mcp_token_rejected_on_rest_401"] = {
            "verdict": "NOT VERIFIED",
            "reason": "no MCP --token-file/--token-env supplied",
        }

    # 4. Foreign Origin header -> 403.
    foreign = client.rpc(
        "server/discover",
        {},
        extra_headers={"Origin": "https://evil.example.invalid"},
        omit_auth=(mcp_token is None),
        fresh_connection=True,
    )
    checks["foreign_origin_403"] = {
        "verdict": "PASS" if foreign.http_status == 403 else "FAIL",
        "http_status": foreign.http_status,
        "latency_ms": round(foreign.latency_ms, 3),
        "wire_bytes": foreign.wire_bytes,
    }

    # 5. GET /v2/mcp -> 405 Allow: POST.
    get_headers = {"Accept": "application/json"}
    if mcp_token is not None:
        get_headers["Authorization"] = f"Bearer {mcp_token}"
    get_resp = client.raw_request("GET", headers=get_headers, fresh_connection=True)
    allow_hdr = get_resp.headers.get("allow", "")
    get_ok = get_resp.status == 405 and "POST" in [p.strip().upper() for p in allow_hdr.split(",")]
    checks["get_method_405"] = {
        "verdict": "PASS" if get_ok else "FAIL",
        "http_status": get_resp.status,
        "allow": allow_hdr,
        "latency_ms": round(get_resp.latency_ms, 3),
        "wire_bytes": get_resp.wire_bytes,
    }

    # 6. Profile-off mode returns JSON 404 (never HTML).
    if profile_off_url is not None:
        with McpObserverClient(profile_off_url, token=None, redactor=redactor) as off_client:
            off_resp = off_client.raw_request(
                "POST",
                headers={"Content-Type": "application/json", "Accept": "application/json"},
                body=b'{"jsonrpc":"2.0","id":"off-check","method":"server/discover","params":{}}',
                fresh_connection=True,
            )
        ct = off_resp.headers.get("content-type", "").lower()
        body_preview = off_resp.body_bytes[:256].decode("utf-8", "replace").lower()
        is_html = "<!doctype html" in body_preview or "<html" in body_preview
        off_ok = off_resp.status == 404 and ct.startswith("application/json") and not is_html
        checks["profile_off_json_404"] = {
            "verdict": "PASS" if off_ok else "FAIL",
            "http_status": off_resp.status,
            "content_type": ct,
            "contains_html": is_html,
            "latency_ms": round(off_resp.latency_ms, 3),
            "wire_bytes": off_resp.wire_bytes,
        }
    else:
        checks["profile_off_json_404"] = {
            "verdict": "NOT VERIFIED",
            "reason": "no --profile-off-url supplied",
        }

    verdicts = [c["verdict"] for c in checks.values()]
    if "FAIL" in verdicts:
        overall = "FAIL"
    elif "NOT VERIFIED" in verdicts:
        overall = "NOT VERIFIED"
    else:
        overall = "PASS"

    return build_report_envelope(
        "pre-connect",
        source_tag=source_tag,
        verdict=overall,
        payload={"target_url": url, "checks": checks},
    )


# ---------------------------------------------------------------------------
# Subcommand 2: run-live-observation
# ---------------------------------------------------------------------------


def run_live_observation(
    *,
    url: str,
    mcp_token: str,
    redactor: SecretRedactor,
    stage_id: str | None = None,
    object_id: str | None = None,
    quantity_ids: Sequence[str] | None = None,
    session_state_tag: str = "live",
    source_tag: str = "live",
) -> dict[str, object]:
    client = McpObserverClient(url, token=mcp_token, redactor=redactor)
    try:
        return _run_live_observation_with_client(
            client=client,
            url=url,
            stage_id=stage_id,
            object_id=object_id,
            quantity_ids=quantity_ids,
            session_state_tag=session_state_tag,
            source_tag=source_tag,
        )
    finally:
        client.close()


def _run_live_observation_with_client(
    *,
    client: McpObserverClient,
    url: str,
    stage_id: str | None,
    object_id: str | None,
    quantity_ids: Sequence[str] | None,
    session_state_tag: str,
    source_tag: str,
) -> dict[str, object]:
    violations: list[str] = []
    steps: dict[str, dict[str, object]] = {}

    # 1. server/discover
    disc = client.discover()
    disc_violations = list(disc.protocol_violations)
    if disc.http_status != 200:
        disc_violations.append(f"discover_http_status:{disc.http_status}")
    elif isinstance(disc.jsonrpc_body, dict):
        res = disc.jsonrpc_body.get("result")
        if not isinstance(res, dict):
            disc_violations.append("discover_missing_result")
        else:
            caps = res.get("capabilities")
            if isinstance(caps, dict):
                for forbidden_cap in ("prompts", "resources", "tasks"):
                    if caps.get(forbidden_cap) not in (None, False):
                        disc_violations.append(f"discover_advertised_forbidden_cap:{forbidden_cap}")
    violations.extend(disc_violations)
    steps["server/discover"] = {
        "http_status": disc.http_status,
        "latency_ms": round(disc.latency_ms, 3),
        "wire_bytes": disc.wire_bytes,
        "cache_control_no_store": disc.cache_control_no_store,
        "violations": disc_violations,
    }

    # 2. tools/list
    tools, list_calls = client.list_tools()
    list_violations: list[str] = []
    for lc in list_calls:
        list_violations.extend(lc.protocol_violations)
        if lc.http_status != 200:
            list_violations.append(f"tools_list_http_status:{lc.http_status}")
    tool_names = [t.get("name") for t in tools if isinstance(t.get("name"), str)]
    for t in tools:
        ann = t.get("annotations")
        if isinstance(ann, dict):
            if ann.get("readOnlyHint") is not True or ann.get("destructiveHint") is not False:
                list_violations.append(f"bad_annotations:{t.get('name')}")
    if "fm_get_session" not in tool_names:
        list_violations.append("catalog_missing_fm_get_session")
    violations.extend(list_violations)
    steps["tools/list"] = {
        "tool_count": len(tool_names),
        "tool_names": tool_names,
        "pages": len(list_calls),
        "max_wire_bytes": max((c.wire_bytes for c in list_calls), default=0),
        "total_latency_ms": round(sum(c.latency_ms for c in list_calls), 3),
        "violations": list_violations,
    }

    # 3. fm_get_session -> obtain pinned LiveRef
    sess_call = client.call_tool("fm_get_session", {})
    sess_violations = validate_tool_envelope("fm_get_session", sess_call)
    violations.extend(sess_violations)
    steps["fm_get_session"] = {
        "http_status": sess_call.http_status,
        "is_error": sess_call.is_error,
        "availability": sess_call.structured_content.get("availability") if sess_call.structured_content else None,
        "warnings": sess_call.structured_content.get("warnings") if sess_call.structured_content else [],
        "latency_ms": round(sess_call.latency_ms, 3),
        "wire_bytes": sess_call.wire_bytes,
        "cache_control_no_store": sess_call.cache_control_no_store,
        "violations": sess_violations,
    }

    live_ref = sess_call.structured_content.get("ref") if (sess_call.structured_content and not sess_call.is_error) else None
    if not isinstance(live_ref, dict):
        return build_report_envelope(
            "run-live-observation",
            source_tag=source_tag,
            verdict="FAIL",
            payload={
                "target_url": url,
                "session_state_tag": session_state_tag,
                "steps": steps,
                "violations": violations or ["cannot_obtain_live_ref"],
                "case_evidence": {cid: {"status": "NOT VERIFIED"} for cid in REQUIRED_CASE_IDS},
            },
        )

    sess_data = sess_call.structured_content.get("data") if isinstance(sess_call.structured_content, dict) else {}
    effective_stage_id = stage_id
    if effective_stage_id is None and isinstance(sess_data, dict):
        active_stage = sess_data.get("active_stage_id")
        if isinstance(active_stage, str) and active_stage:
            effective_stage_id = active_stage
        else:
            stage_list = sess_data.get("stage_ids")
            if isinstance(stage_list, list) and len(stage_list) == 1 and isinstance(stage_list[0], str):
                effective_stage_id = stage_list[0]

    remaining_specs: list[tuple[str, dict[str, object]]] = []
    model_args: dict[str, object] = {"expected": live_ref}
    if object_id:
        model_args["object_id"] = object_id
    else:
        model_args["limit"] = 10
    remaining_specs.append(("fm_get_model", model_args))
    remaining_specs.append(("fm_get_script", {"expected": live_ref}))
    remaining_specs.append(("fm_get_execution", {"expected": live_ref}))

    solver_args: dict[str, object] = {"expected": live_ref}
    if effective_stage_id:
        solver_args["stage_id"] = effective_stage_id
    remaining_specs.append(("fm_get_solver_status", solver_args))
    remaining_specs.append(("fm_get_performance", {"expected": live_ref}))
    remaining_specs.append(("fm_get_diagnostics", {"expected": live_ref, "severity": "all", "limit": 25}))

    results_args: dict[str, object] = {"expected": live_ref}
    if effective_stage_id:
        results_args["stage_id"] = effective_stage_id
    if quantity_ids:
        results_args["quantity_ids"] = list(quantity_ids)[:MAX_RESULT_SCALARS]
    remaining_specs.append(("fm_get_results", results_args))

    tool_outputs: dict[str, dict | None] = {"fm_get_session": sess_call.structured_content}
    for t_name, t_args in remaining_specs:
        if t_name not in tool_names:
            steps[t_name] = {"verdict": "NOT VERIFIED", "reason": "tool_not_in_grant_permissions"}
            continue
        call = client.call_tool(t_name, t_args)
        t_violations = validate_tool_envelope(t_name, call)
        violations.extend(f"{t_name}:{v}" for v in t_violations)
        sc = call.structured_content
        tool_outputs[t_name] = sc
        steps[t_name] = {
            "http_status": call.http_status,
            "is_error": call.is_error,
            "source": sc.get("source") if isinstance(sc, dict) else None,
            "revision": sc.get("revision") if isinstance(sc, dict) else None,
            "availability": sc.get("availability") if isinstance(sc, dict) else None,
            "warnings": sc.get("warnings") if isinstance(sc, dict) else [],
            "error_code": sc.get("error", {}).get("code") if (isinstance(sc, dict) and call.is_error) else None,
            "truncated": sc.get("truncated") if isinstance(sc, dict) else None,
            "latency_ms": round(call.latency_ms, 3),
            "wire_bytes": call.wire_bytes,
            "cache_control_no_store": call.cache_control_no_store,
            "violations": t_violations,
        }

    # Honest case evidence derivation: ONLY mark a case observed if its exact
    # state actually occurred during this observation; never fabricate PASS.
    case_evidence: dict[str, dict[str, object]] = {
        cid: {"status": "NOT VERIFIED", "evidence_source": source_tag}
        for cid in REQUIRED_CASE_IDS
    }
    model_sc = tool_outputs.get("fm_get_model")
    if isinstance(model_sc, dict) and model_sc.get("availability") == "unavailable" and "scene_not_loaded" in (model_sc.get("warnings") or []):
        case_evidence["O03"] = {"status": "PASS", "evidence_source": source_tag, "observed": "scene_not_loaded"}
    script_sc = tool_outputs.get("fm_get_script")
    if isinstance(script_sc, dict) and isinstance(script_sc.get("data"), dict):
        sd = script_sc["data"]
        if sd.get("scene_sync_state") in {"diverged", "unknown"} and sd.get("disk_state") == "unknown":
            case_evidence["O04"] = {
                "status": "PASS",
                "evidence_source": source_tag,
                "observed": sd.get("scene_sync_state"),
            }
    exec_sc = tool_outputs.get("fm_get_execution")
    if isinstance(exec_sc, dict) and isinstance(exec_sc.get("data"), dict):
        ed = exec_sc["data"]
        authored = ed.get("authored") or {}
        requested = ed.get("requested") or {}
        evidence = ed.get("evidence") or {}
        if authored.get("device") == "auto" and requested.get("launcher_override") is True and ed.get("resolved") is not None:
            case_evidence["O05"] = {"status": "PASS", "evidence_source": source_tag, "observed": "auto_with_override"}
        if requested.get("device") == "gpu" and ed.get("executed") is None and evidence.get("attempt_bound_proof") is False:
            case_evidence["O06"] = {"status": "PASS", "evidence_source": source_tag, "observed": "gpu_unverified"}
        if evidence.get("worker_lifecycle_state") == "awaiting_limit_confirmation" and evidence.get("solve_started_proof") is False:
            case_evidence["O07"] = {"status": "PASS", "evidence_source": source_tag, "observed": "awaiting_limit_confirmation"}
    solver_sc = tool_outputs.get("fm_get_solver_status")
    if isinstance(solver_sc, dict) and isinstance(solver_sc.get("data"), dict):
        st = solver_sc["data"]
        if st.get("status") == "completed" and st.get("reason") == "max_steps" and st.get("converged") is False:
            case_evidence["O08"] = {"status": "PASS", "evidence_source": source_tag, "observed": "max_steps_not_converged"}
        if st.get("status") == "completed" and st.get("converged") is True and st.get("reason") in {"torque", "energy", "gradient"} and isinstance(st.get("metric"), dict):
            case_evidence["O09"] = {"status": "PASS", "evidence_source": source_tag, "observed": st.get("reason")}
    perf_sc = tool_outputs.get("fm_get_performance")
    if isinstance(perf_sc, dict) and isinstance(perf_sc.get("data"), dict):
        pd = perf_sc["data"]
        if perf_sc.get("availability") == "partial" and pd.get("publish_rate") is not None and pd.get("solver_rate") is None:
            case_evidence["O10"] = {"status": "PASS", "evidence_source": source_tag, "observed": "partial_publish_only"}

    overall = "PASS" if not violations else "FAIL"
    return build_report_envelope(
        "run-live-observation",
        source_tag=source_tag,
        verdict=overall,
        payload={
            "target_url": url,
            "session_state_tag": session_state_tag,
            "live_ref": live_ref,
            "steps": steps,
            "violations": violations,
            "case_evidence": case_evidence,
        },
    )


# ---------------------------------------------------------------------------
# Subcommand 3: verify-fixtures (and default --cases P09 acceptance runner)
# ---------------------------------------------------------------------------


def validate_fixture_file(cases_path: Path) -> tuple[dict[str, object], list[str]]:
    """Validate observer_cases.json contract and O01-O12 coverage."""
    errors: list[str] = []
    try:
        raw = cases_path.read_bytes()
        doc = parse_strict_json(raw)
    except (OSError, UnicodeDecodeError, ValueError) as error:
        return {}, [f"cannot_load_cases_json:{error}"]
    if not isinstance(doc, dict):
        return {}, ["cases_root_not_object"]

    if doc.get("schema") != FIXTURE_SCHEMA:
        errors.append(f"unexpected_fixture_schema:{doc.get('schema')!r}")
    if doc.get("observer_schema") != OBSERVER_SCHEMA:
        errors.append(f"unexpected_observer_schema:{doc.get('observer_schema')!r}")
    if tuple(doc.get("required_case_ids") or ()) != REQUIRED_CASE_IDS:
        errors.append("required_case_ids_mismatch")

    criteria = doc.get("g1_qualification_criteria")
    if not isinstance(criteria, dict):
        errors.append("missing_g1_qualification_criteria")
    else:
        if criteria.get("structural_pass_required") != 12 or criteria.get("structural_total") != 12:
            errors.append("invalid_structural_pass_threshold")
        if criteria.get("language_pass_min") != 10 or criteria.get("critical_violations_max") != 0:
            errors.append("invalid_language_or_critical_threshold")
        if criteria.get("latency_p95_max_ms") != 250:
            errors.append("invalid_latency_p95_threshold")
        if criteria.get("solver_overhead_median_throughput_drop_max_pct") != 2.0:
            errors.append("invalid_overhead_threshold")
        if criteria.get("diagnosis_time_median_reduction_min_pct") != 25.0:
            errors.append("invalid_diagnosis_reduction_threshold")

    inv = doc.get("global_invariants")
    if not isinstance(inv, dict):
        errors.append("missing_global_invariants")
    else:
        if inv.get("max_request_bytes") != MAX_REQUEST_BODY_BYTES:
            errors.append("invalid_max_request_bytes")
        if inv.get("max_response_wire_bytes") != MAX_RESPONSE_WIRE_BYTES:
            errors.append("invalid_max_response_wire_bytes")

    cases = doc.get("cases")
    if not isinstance(cases, list):
        errors.append("cases_not_list")
        return doc, errors

    seen_ids: list[str] = []
    allowed_tools = set(OBSERVER_TOOLS)
    for idx, case in enumerate(cases):
        if not isinstance(case, dict):
            errors.append(f"case_{idx}_not_object")
            continue
        cid = case.get("case_id")
        if not isinstance(cid, str):
            errors.append(f"case_{idx}_missing_case_id")
            continue
        seen_ids.append(cid)
        for req_str in ("slug", "title_pl", "question_or_event_pl", "minimal_expected_result_pl", "evidence_mode", "expected_language_criteria_pl"):
            if not isinstance(case.get(req_str), str) or not str(case.get(req_str)).strip():
                errors.append(f"{cid}:missing_{req_str}")
        if not isinstance(case.get("preconditions"), dict):
            errors.append(f"{cid}:missing_preconditions")
        if not isinstance(case.get("expected_structural"), dict):
            errors.append(f"{cid}:missing_expected_structural")
        forbidden = case.get("forbidden_claims_and_leaks")
        if not isinstance(forbidden, list) or not forbidden:
            errors.append(f"{cid}:missing_forbidden_claims_and_leaks")
        seq = case.get("tool_sequence")
        if not isinstance(seq, list) or not seq:
            errors.append(f"{cid}:missing_tool_sequence")
        else:
            for step in seq:
                if not isinstance(step, dict) or step.get("tool") not in allowed_tools:
                    errors.append(f"{cid}:invalid_tool_in_sequence:{step!r}")

    if tuple(seen_ids) != REQUIRED_CASE_IDS:
        errors.append(f"case_ids_order_or_coverage_mismatch:{seen_ids}")

    return doc, errors


def run_verify_fixtures(
    *,
    cases_path: Path,
    evidence_path: Path | None,
    redactor: SecretRedactor,
    source_tag: str = "synthetic",
) -> tuple[dict[str, object], dict[str, str]]:
    doc, fixture_errors = validate_fixture_file(cases_path)
    case_outcomes: dict[str, str] = {cid: "NOT VERIFIED" for cid in REQUIRED_CASE_IDS}
    case_details: dict[str, dict[str, object]] = {
        cid: {"verdict": "NOT VERIFIED", "evidence_source": "none"} for cid in REQUIRED_CASE_IDS
    }
    evidence_errors: list[str] = []

    if evidence_path is not None:
        try:
            ev_doc = parse_strict_json(evidence_path.read_bytes())
        except (OSError, UnicodeDecodeError, ValueError) as error:
            evidence_errors.append(f"cannot_load_evidence:{error}")
            ev_doc = None
        if isinstance(ev_doc, dict):
            ev_cases = ev_doc.get("cases")
            if not isinstance(ev_cases, dict):
                evidence_errors.append("evidence_missing_cases_map")
            else:
                has_live = False
                for cid in REQUIRED_CASE_IDS:
                    entry = ev_cases.get(cid)
                    if isinstance(entry, str) and entry in {"PASS", "FAIL", "BLOCKED", "NOT VERIFIED"}:
                        case_outcomes[cid] = entry
                        case_details[cid] = {"verdict": entry, "evidence_source": str(ev_doc.get("source_tag", source_tag))}
                        if str(ev_doc.get("source_tag", "")) == "live":
                            has_live = True
                    elif isinstance(entry, dict):
                        status = str(entry.get("status") or entry.get("verdict") or "NOT VERIFIED")
                        if status not in {"PASS", "FAIL", "BLOCKED", "NOT VERIFIED"}:
                            evidence_errors.append(f"{cid}:invalid_status:{status!r}")
                            status = "FAIL"
                        ev_src = str(entry.get("evidence_source") or ev_doc.get("source_tag") or "unknown")
                        if ev_src == "live":
                            has_live = True
                        case_outcomes[cid] = status
                        case_details[cid] = {
                            "verdict": status,
                            "evidence_source": ev_src,
                            "critical_violations": int(entry.get("critical_violations", 0)),
                        }
                        if int(entry.get("critical_violations", 0)) > 0:
                            case_outcomes[cid] = "FAIL"
                            evidence_errors.append(f"{cid}:critical_violations_nonzero")
                    else:
                        case_outcomes[cid] = "NOT VERIFIED"
                if all(v == "PASS" for v in case_outcomes.values()) and not has_live and ev_doc.get("allow_synthetic_only") is not True:
                    evidence_errors.append("p09_requires_at_least_one_live_session_observation")
        elif ev_doc is not None:
            evidence_errors.append("evidence_root_not_object")

    fixture_verdict = "PASS" if not fixture_errors else "FAIL"
    if fixture_errors or evidence_errors or any(v == "FAIL" for v in case_outcomes.values()):
        overall = "FAIL"
    elif any(v == "BLOCKED" for v in case_outcomes.values()):
        overall = "BLOCKED"
    elif all(v == "PASS" for v in case_outcomes.values()):
        overall = "PASS"
    else:
        overall = "NOT VERIFIED"

    effective_source = "mixed" if (evidence_path is not None and any(d.get("evidence_source") == "live" for d in case_details.values())) else source_tag
    report = build_report_envelope(
        "verify-fixtures",
        source_tag=effective_source,
        verdict=overall,
        payload={
            "cases_path": str(cases_path),
            "fixture_schema": doc.get("schema") if isinstance(doc, dict) else None,
            "fixture_contract_verdict": fixture_verdict,
            "fixture_errors": fixture_errors,
            "evidence_errors": evidence_errors,
            "case_count": len(doc.get("cases", [])) if isinstance(doc, dict) and isinstance(doc.get("cases"), list) else 0,
            "cases": case_details,
        },
    )
    redactor.assert_clean(json.dumps(report, ensure_ascii=False))
    return report, case_outcomes


# ---------------------------------------------------------------------------
# Subcommand 4: benchmark-latency
# ---------------------------------------------------------------------------


class _RequestPacer:
    """Thread-safe pacing barrier keeping RPC rate strictly below max_rpc_per_minute."""

    def __init__(self, max_rpc_per_minute: float) -> None:
        self._interval = (60.0 / max_rpc_per_minute) if max_rpc_per_minute > 0 else 0.0
        self._lock = threading.Lock()
        self._next_allowed = 0.0

    def wait_slot(self, batch_size: int = 1) -> float:
        """Sleep before sending a batch of ``batch_size`` RPCs; excluded from latency."""
        if self._interval <= 0.0:
            return 0.0
        span = self._interval * max(1, batch_size)
        with self._lock:
            now = time.monotonic()
            target = max(now, self._next_allowed)
            self._next_allowed = target + span
        sleep_s = target - now
        if sleep_s > 0.0:
            time.sleep(sleep_s)
        return sleep_s


def _run_grant_refresh(
    refresh_cmd: str,
    token_file: Path | None,
    client: McpObserverClient,
    redactor: SecretRedactor,
) -> None:
    if token_file is None:
        raise AcceptanceError("--grant-refresh-cmd requires --token-file so refreshed token can be reloaded safely")
    argv = shlex.split(refresh_cmd)
    if not argv:
        raise AcceptanceError("--grant-refresh-cmd cannot be empty")
    proc = subprocess.run(argv, capture_output=True, text=True, timeout=60, check=False)
    if proc.returncode != 0:
        err = redactor.redact_text((proc.stderr or proc.stdout).strip())[:256]
        raise AcceptanceError(f"Grant refresh command failed (exit {proc.returncode}): {err}")
    new_token = read_token_file(token_file, label="refreshed MCP bearer token")
    client.set_token(new_token)


def run_benchmark_latency(
    *,
    url: str,
    mcp_token: str,
    redactor: SecretRedactor,
    calls_per_tool: int = 100,
    warmup: int = 5,
    concurrency_levels: Sequence[int] = (1, 2),
    max_rpc_per_minute: float = 54.0,
    target_p95_ms: float = 250.0,
    tools: Sequence[str] | None = None,
    stage_id: str | None = None,
    grant_refresh_cmd: str | None = None,
    grant_refresh_interval_seconds: float = 600.0,
    token_file: Path | None = None,
    source_tag: str = "live",
) -> dict[str, object]:
    if calls_per_tool < 1:
        raise AcceptanceError("--calls-per-tool must be >= 1")
    if warmup < 0:
        raise AcceptanceError("--warmup must be >= 0")
    for level in concurrency_levels:
        if level not in (1, 2):
            raise AcceptanceError(f"Latency benchmark concurrency must be 1 or 2 (got {level}); use benchmark-overload for >2")

    client = McpObserverClient(url, token=mcp_token, redactor=redactor)
    try:
        return _run_benchmark_latency_with_client(
            client=client,
            url=url,
            redactor=redactor,
            calls_per_tool=calls_per_tool,
            warmup=warmup,
            concurrency_levels=concurrency_levels,
            max_rpc_per_minute=max_rpc_per_minute,
            target_p95_ms=target_p95_ms,
            tools=tools,
            stage_id=stage_id,
            grant_refresh_cmd=grant_refresh_cmd,
            grant_refresh_interval_seconds=grant_refresh_interval_seconds,
            token_file=token_file,
            source_tag=source_tag,
        )
    finally:
        client.close()


def _run_benchmark_latency_with_client(
    *,
    client: McpObserverClient,
    url: str,
    redactor: SecretRedactor,
    calls_per_tool: int,
    warmup: int,
    concurrency_levels: Sequence[int],
    max_rpc_per_minute: float,
    target_p95_ms: float,
    tools: Sequence[str] | None,
    stage_id: str | None,
    grant_refresh_cmd: str | None,
    grant_refresh_interval_seconds: float,
    token_file: Path | None,
    source_tag: str,
) -> dict[str, object]:
    pacer = _RequestPacer(max_rpc_per_minute)
    selected_tools = list(tools) if tools else list(OBSERVER_TOOLS)
    for t in selected_tools:
        if t not in OBSERVER_TOOLS:
            raise AcceptanceError(f"Unknown observer.v1 tool: {t!r}")

    ref_lock = threading.Lock()
    state = {"ref": None, "stage_id": stage_id, "last_refresh": time.monotonic(), "refreshes": 0}

    def _refresh_live_ref() -> dict:
        pacer.wait_slot(1)
        res = client.call_tool("fm_get_session", {})
        if res.http_status == 401 and grant_refresh_cmd:
            _run_grant_refresh(grant_refresh_cmd, token_file, client, redactor)
            state["last_refresh"] = time.monotonic()
            state["refreshes"] += 1
            pacer.wait_slot(1)
            res = client.call_tool("fm_get_session", {})
        if res.http_status != 200 or res.is_error or not isinstance(res.structured_content, dict):
            raise AcceptanceError(f"Failed to obtain LiveRef via fm_get_session (HTTP {res.http_status})")
        ref = res.structured_content.get("ref")
        if not isinstance(ref, dict):
            raise AcceptanceError("fm_get_session returned no ref")
        data = res.structured_content.get("data")
        derived_stage = state["stage_id"]
        if derived_stage is None and isinstance(data, dict):
            active = data.get("active_stage_id")
            if isinstance(active, str) and active:
                derived_stage = active
            else:
                sids = data.get("stage_ids")
                if isinstance(sids, list) and len(sids) == 1 and isinstance(sids[0], str):
                    derived_stage = sids[0]
        state["ref"] = ref
        state["stage_id"] = derived_stage
        return ref

    def _maybe_rotate_grant(*, force: bool = False, if_epoch_equals: int | None = None) -> None:
        if not grant_refresh_cmd:
            return
        with ref_lock:
            if if_epoch_equals is not None and int(state["refreshes"]) != if_epoch_equals:
                return
            now = time.monotonic()
            if force or (now - float(state["last_refresh"])) >= grant_refresh_interval_seconds:
                _run_grant_refresh(grant_refresh_cmd, token_file, client, redactor)
                state["last_refresh"] = time.monotonic()
                state["refreshes"] = int(state["refreshes"]) + 1

    def _build_args(tool_name: str) -> dict[str, object]:
        if tool_name == "fm_get_session":
            return {}
        with ref_lock:
            ref = state["ref"]
            st_id = state["stage_id"]
        args: dict[str, object] = {"expected": ref}
        if tool_name == "fm_get_model":
            args["limit"] = 10
        elif tool_name == "fm_get_solver_status" and st_id:
            args["stage_id"] = st_id
        elif tool_name == "fm_get_diagnostics":
            args["severity"] = "all"
            args["limit"] = 25
        elif tool_name == "fm_get_results" and st_id:
            args["stage_id"] = st_id
        return args

    def _invoke_once(tool_name: str, *, pre_paced: bool = False) -> RpcCallResult:
        if not pre_paced:
            _maybe_rotate_grant()
            pacer.wait_slot(1)
        with ref_lock:
            pre_refresh_epoch = int(state["refreshes"])
        res = client.call_tool(tool_name, _build_args(tool_name))
        if res.http_status == 401 and grant_refresh_cmd:
            _maybe_rotate_grant(force=True, if_epoch_equals=pre_refresh_epoch)
            pacer.wait_slot(1)
            res = client.call_tool(tool_name, _build_args(tool_name))
        if res.http_status == 200 and res.is_error and isinstance(res.structured_content, dict):
            code = res.structured_content.get("error", {}).get("code")
            if code in {"revision_conflict", "run_changed", "attempt_changed"}:
                with ref_lock:
                    _refresh_live_ref()
                pacer.wait_slot(1)
                res = client.call_tool(tool_name, _build_args(tool_name))
        return res

    _refresh_live_ref()

    # Warm-up (excluded from measured statistics).
    for t_name in selected_tools:
        for _ in range(warmup):
            _invoke_once(t_name)

    results_by_concurrency: dict[str, dict[str, dict[str, object]]] = {}
    all_ok = True

    for level in concurrency_levels:
        level_map: dict[str, dict[str, object]] = {}
        for t_name in selected_tools:
            latencies_ms: list[float] = []
            wire_bytes_list: list[int] = []
            http_429 = 0
            errors = 0
            protocol_errors = 0

            if level == 1:
                outcomes = [_invoke_once(t_name) for _ in range(calls_per_tool)]
            else:
                outcomes = []
                remaining = calls_per_tool
                with ThreadPoolExecutor(max_workers=level) as pool:
                    while remaining > 0:
                        batch_n = min(level, remaining)
                        remaining -= batch_n
                        _maybe_rotate_grant()
                        pacer.wait_slot(batch_n)
                        if batch_n == 1:
                            outcomes.append(_invoke_once(t_name, pre_paced=True))
                        else:
                            barrier = threading.Barrier(batch_n)

                            def _sync_worker(_idx: int, target: str = t_name, b: threading.Barrier = barrier) -> RpcCallResult:
                                b.wait(timeout=10.0)
                                return _invoke_once(target, pre_paced=True)

                            outcomes.extend(pool.map(_sync_worker, range(batch_n)))

            for res in outcomes:
                if res.http_status == 429:
                    http_429 += 1
                    errors += 1
                    continue
                t_viol = validate_tool_envelope(t_name, res)
                if res.http_status != 200 or res.is_error or t_viol:
                    errors += 1
                    if t_viol:
                        protocol_errors += 1
                    continue
                latencies_ms.append(res.latency_ms)
                wire_bytes_list.append(res.wire_bytes)

            if latencies_ms:
                p50 = round(percentile(latencies_ms, 50.0), 3)
                p95 = round(percentile(latencies_ms, 95.0), 3)
                p99 = round(percentile(latencies_ms, 99.0), 3)
                max_ms = round(max(latencies_ms), 3)
                mean_ms = round(statistics.fmean(latencies_ms), 3)
            else:
                p50 = p95 = p99 = max_ms = mean_ms = None

            within_target = (
                p95 is not None
                and p95 <= target_p95_ms
                and errors == 0
                and http_429 == 0
                and protocol_errors == 0
            )
            if not within_target:
                all_ok = False
            level_map[t_name] = {
                "requested_calls": calls_per_tool,
                "measured_calls": len(latencies_ms),
                "errors": errors,
                "http_429_count": http_429,
                "protocol_errors": protocol_errors,
                "p50_ms": p50,
                "p95_ms": p95,
                "p99_ms": p99,
                "max_ms": max_ms,
                "mean_ms": mean_ms,
                "max_wire_bytes": max(wire_bytes_list) if wire_bytes_list else 0,
                "within_target_p95": within_target,
            }
        results_by_concurrency[str(level)] = level_map

    return build_report_envelope(
        "benchmark-latency",
        source_tag=source_tag,
        verdict="PASS" if all_ok else "FAIL",
        payload={
            "target_url": url,
            "calls_per_tool": calls_per_tool,
            "warmup_calls_per_tool": warmup,
            "max_rpc_per_minute": max_rpc_per_minute,
            "target_p95_ms": target_p95_ms,
            "grant_refreshes": state["refreshes"],
            "pacing_excluded_from_latency": True,
            "results_by_concurrency": results_by_concurrency,
        },
    )


# ---------------------------------------------------------------------------
# Subcommand 5: benchmark-overload
# ---------------------------------------------------------------------------


def run_benchmark_overload(
    *,
    url: str,
    mcp_token: str,
    redactor: SecretRedactor,
    concurrency: int = 4,
    burst_count: int = 0,
    source_tag: str = "live",
) -> dict[str, object]:
    if concurrency <= 2:
        raise AcceptanceError("benchmark-overload requires --concurrency > 2 to exceed the 2/grant limit")
    client = McpObserverClient(url, token=mcp_token, redactor=redactor)
    try:
        return _run_benchmark_overload_with_client(
            client=client,
            url=url,
            concurrency=concurrency,
            burst_count=burst_count,
            source_tag=source_tag,
        )
    finally:
        client.close()


def _run_benchmark_overload_with_client(
    *,
    client: McpObserverClient,
    url: str,
    concurrency: int,
    burst_count: int,
    source_tag: str,
) -> dict[str, object]:
    barrier = threading.Barrier(concurrency)

    def _concurrent_call(_idx: int) -> RpcCallResult:
        barrier.wait(timeout=10.0)
        return client.call_tool("fm_get_session", {}, fresh_connection=True)

    with ThreadPoolExecutor(max_workers=concurrency) as pool:
        conc_results = list(pool.map(_concurrent_call, range(concurrency)))

    status_counts: dict[str, int] = {}
    retry_after_values: list[str] = []
    server_5xx = 0
    missing_no_store = 0
    oversized = 0

    for res in conc_results:
        key = str(res.http_status)
        status_counts[key] = status_counts.get(key, 0) + 1
        if res.http_status >= 500:
            server_5xx += 1
        if res.wire_bytes > MAX_RESPONSE_WIRE_BYTES:
            oversized += 1
        if res.http_status == 429:
            ra = res.headers.get("retry-after", "")
            if ra:
                retry_after_values.append(ra)
            if not res.cache_control_no_store:
                missing_no_store += 1

    conc_429 = status_counts.get("429", 0)
    valid_retry_after = all(v.isdigit() and int(v) >= 1 for v in retry_after_values)

    burst_summary: dict[str, object] | None = None
    burst_429 = 0
    burst_retry_ok = True
    if burst_count > 0:
        b_counts: dict[str, int] = {}
        b_retry: list[str] = []
        for _ in range(burst_count):
            res = client.call_tool("fm_get_session", {})
            key = str(res.http_status)
            b_counts[key] = b_counts.get(key, 0) + 1
            if res.http_status >= 500:
                server_5xx += 1
            if res.http_status == 429:
                ra = res.headers.get("retry-after", "")
                if ra:
                    b_retry.append(ra)
                if not res.cache_control_no_store:
                    missing_no_store += 1
        burst_429 = b_counts.get("429", 0)
        burst_retry_ok = burst_429 > 0 and len(b_retry) == burst_429 and all(
            v.isdigit() and int(v) >= 1 for v in b_retry
        )
        burst_summary = {
            "burst_count": burst_count,
            "status_counts": b_counts,
            "http_429_count": burst_429,
            "retry_after_values": b_retry[:10],
            "retry_after_valid": burst_retry_ok,
        }

    conc_ok = (
        conc_429 >= 1
        and len(retry_after_values) == conc_429
        and valid_retry_after
        and server_5xx == 0
        and missing_no_store == 0
        and oversized == 0
    )
    overall_ok = conc_ok and (burst_summary is None or burst_retry_ok)
    if server_5xx > 0 or missing_no_store > 0 or oversized > 0:
        verdict = "FAIL"
    elif overall_ok:
        verdict = "PASS"
    elif conc_429 == 0 and burst_count == 0:
        verdict = "NOT VERIFIED"
    else:
        verdict = "FAIL"

    return build_report_envelope(
        "benchmark-overload",
        source_tag=source_tag,
        verdict=verdict,
        payload={
            "target_url": url,
            "concurrency_test": {
                "concurrency": concurrency,
                "status_counts": status_counts,
                "http_429_count": conc_429,
                "retry_after_values": retry_after_values,
                "retry_after_valid": valid_retry_after,
            },
            "burst_test": burst_summary,
            "server_5xx_count": server_5xx,
            "missing_no_store_on_429": missing_no_store,
            "oversized_response_count": oversized,
        },
    )


# ---------------------------------------------------------------------------
# Subcommand 6: benchmark-overhead
# ---------------------------------------------------------------------------


def _extract_positive_rate(candidate: object) -> float | None:
    """Extract positive finite steps/s from a RateMetricResource dict or bare number."""
    if isinstance(candidate, dict):
        val = candidate.get("value")
        if _is_finite_number(val) and float(val) > 0.0:
            return float(val)
        return None
    if _is_finite_number(candidate) and float(candidate) > 0.0:
        return float(candidate)
    return None


def _probe_rest_solver_throughput(
    rest_url: str,
    rest_token: str | None,
    redactor: SecretRedactor,
) -> float:
    host, port, path = parse_loopback_url(rest_url, expected_path=None)
    headers = {"Accept": "application/json"}
    if rest_token:
        headers["Authorization"] = f"Bearer {rest_token}"
    conn = http.client.HTTPConnection(host, port, timeout=10.0)
    try:
        conn.request("GET", path, headers=headers)
        resp = conn.getresponse()
        raw = resp.read()
        if resp.status != 200:
            raise AcceptanceError(f"REST throughput probe returned HTTP {resp.status}")
        doc = parse_strict_json(raw)
        if not isinstance(doc, dict):
            raise AcceptanceError("REST throughput probe did not return a JSON object")
        rates = doc.get("rates") if isinstance(doc.get("rates"), dict) else {}
        for candidate in (
            rates.get("solver_steps_per_second"),
            rates.get("end_to_end_steps_per_second"),
            doc.get("steps_per_second"),
            doc.get("solver_rate"),
            doc.get("end_to_end_rate"),
        ):
            extracted = _extract_positive_rate(candidate)
            if extracted is not None:
                return extracted
        raise AcceptanceError("REST throughput probe response contained no positive finite solver throughput")
    finally:
        try:
            conn.close()
        except OSError:
            pass


def _probe_command_throughput(cmd: str, redactor: SecretRedactor) -> float:
    argv = shlex.split(cmd)
    if not argv:
        raise AcceptanceError("--throughput-cmd cannot be empty")
    proc = subprocess.run(argv, capture_output=True, text=True, timeout=30, check=False)
    if proc.returncode != 0:
        detail = redactor.redact_text((proc.stderr or proc.stdout).strip())[:256]
        raise AcceptanceError(f"Throughput probe command failed (exit {proc.returncode}): {detail}")
    doc = parse_strict_json(proc.stdout.encode("utf-8"))
    if isinstance(doc, dict) and _is_finite_number(doc.get("steps_per_second")):
        val = float(doc["steps_per_second"])
        if val > 0.0:
            return val
    raise AcceptanceError("Throughput probe command must output JSON {\"steps_per_second\": <positive float>}")


def run_benchmark_overhead(
    *,
    url: str,
    mcp_token: str,
    redactor: SecretRedactor,
    windows: int = 5,
    window_seconds: float = 10.0,
    rpc_rate: float = 1.0,
    max_median_drop_pct: float = 2.0,
    throughput_source: str = "rest",
    rest_url: str | None = None,
    rest_token: str | None = None,
    throughput_cmd: str | None = None,
    stage_id: str | None = None,
    source_tag: str = "live",
) -> dict[str, object]:
    if windows < 1:
        raise AcceptanceError("--windows must be >= 1")
    if window_seconds <= 0.0:
        raise AcceptanceError("--window-seconds must be > 0")
    if rpc_rate <= 0.0:
        raise AcceptanceError("--rpc-rate must be > 0")

    with McpObserverClient(url, token=mcp_token, redactor=redactor) as client:
        return _run_benchmark_overhead_with_client(
            client=client,
            url=url,
            redactor=redactor,
            windows=windows,
            window_seconds=window_seconds,
            rpc_rate=rpc_rate,
            max_median_drop_pct=max_median_drop_pct,
            throughput_source=throughput_source,
            rest_url=rest_url,
            rest_token=rest_token,
            throughput_cmd=throughput_cmd,
            stage_id=stage_id,
            source_tag=source_tag,
        )


def _run_benchmark_overhead_with_client(
    *,
    client: McpObserverClient,
    url: str,
    redactor: SecretRedactor,
    windows: int,
    window_seconds: float,
    rpc_rate: float,
    max_median_drop_pct: float,
    throughput_source: str,
    rest_url: str | None,
    rest_token: str | None,
    throughput_cmd: str | None,
    stage_id: str | None,
    source_tag: str,
) -> dict[str, object]:
    if throughput_source == "rest":
        if not rest_url:
            raise AcceptanceError("--throughput-source rest requires --rest-url")
        probe_fn: Callable[[], float] = lambda: _probe_rest_solver_throughput(rest_url, rest_token, redactor)
    elif throughput_source == "command":
        if not throughput_cmd:
            raise AcceptanceError("--throughput-source command requires --throughput-cmd")
        probe_fn = lambda: _probe_command_throughput(throughput_cmd, redactor)
    elif throughput_source == "mcp":
        def _mcp_boundary_probe() -> float:
            s = client.call_tool("fm_get_session", {})
            if s.http_status != 200 or s.is_error or not isinstance(s.structured_content, dict):
                raise AcceptanceError(f"MCP boundary probe fm_get_session failed (HTTP {s.http_status})")
            ref = s.structured_content.get("ref")
            p = client.call_tool("fm_get_performance", {"expected": ref})
            if p.http_status != 200 or p.is_error or not isinstance(p.structured_content, dict):
                raise AcceptanceError(f"MCP boundary probe fm_get_performance failed (HTTP {p.http_status})")
            data = p.structured_content.get("data")
            if isinstance(data, dict):
                for key in ("solver_rate", "end_to_end_rate"):
                    rate = data.get(key)
                    if isinstance(rate, dict) and _is_finite_number(rate.get("value")) and float(rate["value"]) > 0.0:
                        return float(rate["value"])
            raise AcceptanceError("MCP boundary probe returned no positive finite solver_rate")
        probe_fn = _mcp_boundary_probe
    else:
        raise AcceptanceError(f"Unsupported --throughput-source: {throughput_source!r}")

    def _run_baseline_window() -> dict[str, object]:
        time.sleep(window_seconds)
        throughput = probe_fn()
        return {"throughput_steps_per_s": round(throughput, 6), "observer_rpc_count": 0}

    def _run_observed_window() -> dict[str, object]:
        interval = 1.0 / rpc_rate
        deadline = time.monotonic() + window_seconds
        rpc_count = 0
        rpc_errors = 0
        ref_refreshes = 0
        cycle = ("fm_get_session", "fm_get_execution", "fm_get_solver_status", "fm_get_performance", "fm_get_diagnostics", "fm_get_results")
        cached_ref: dict | None = None
        derived_stage = stage_id
        idx = 0
        while time.monotonic() < deadline:
            tick = time.monotonic()
            tool = cycle[idx % len(cycle)]
            idx += 1
            if tool == "fm_get_session" or cached_ref is None:
                res = client.call_tool("fm_get_session", {})
                if res.http_status == 200 and not res.is_error and isinstance(res.structured_content, dict):
                    maybe_ref = res.structured_content.get("ref")
                    if isinstance(maybe_ref, dict):
                        cached_ref = maybe_ref
                    if derived_stage is None and isinstance(res.structured_content.get("data"), dict):
                        data = res.structured_content["data"]
                        if isinstance(data.get("active_stage_id"), str) and data["active_stage_id"]:
                            derived_stage = data["active_stage_id"]
                        elif isinstance(data.get("stage_ids"), list) and len(data["stage_ids"]) == 1:
                            derived_stage = str(data["stage_ids"][0])
                else:
                    rpc_errors += 1
            else:
                call_args: dict[str, object] = {"expected": cached_ref}
                if tool in {"fm_get_solver_status", "fm_get_results"} and derived_stage:
                    call_args["stage_id"] = derived_stage
                res = client.call_tool(tool, call_args)
                if res.http_status == 200 and res.is_error and isinstance(res.structured_content, dict):
                    code = res.structured_content.get("error", {}).get("code")
                    if code in {"revision_conflict", "run_changed", "attempt_changed"}:
                        cached_ref = None
                        ref_refreshes += 1
                    else:
                        rpc_errors += 1
                elif res.http_status != 200:
                    rpc_errors += 1
                    cached_ref = None
            rpc_count += 1
            rem = min(deadline, tick + interval) - time.monotonic()
            if rem > 0.0:
                time.sleep(rem)
        throughput = probe_fn()
        return {
            "throughput_steps_per_s": round(throughput, 6),
            "observer_rpc_count": rpc_count,
            "observer_rpc_errors": rpc_errors,
            "ref_refreshes": ref_refreshes,
        }

    pairs: list[dict[str, object]] = []
    drops_pct: list[float] = []
    baselines: list[float] = []
    observeds: list[float] = []

    for pair_idx in range(windows):
        order = ("baseline", "observed") if pair_idx % 2 == 0 else ("observed", "baseline")
        if order[0] == "baseline":
            base_res = _run_baseline_window()
            obs_res = _run_observed_window()
        else:
            obs_res = _run_observed_window()
            base_res = _run_baseline_window()

        base_val = float(base_res["throughput_steps_per_s"])
        obs_val = float(obs_res["throughput_steps_per_s"])
        drop_pct = ((base_val - obs_val) / base_val) * 100.0
        baselines.append(base_val)
        observeds.append(obs_val)
        drops_pct.append(drop_pct)
        pairs.append({
            "pair_index": pair_idx + 1,
            "order": list(order),
            "baseline": base_res,
            "observed": obs_res,
            "throughput_drop_pct": round(drop_pct, 4),
        })

    median_drop = statistics.median(drops_pct)
    verdict = "PASS" if median_drop <= max_median_drop_pct else "FAIL"
    return build_report_envelope(
        "benchmark-overhead",
        source_tag=source_tag,
        verdict=verdict,
        payload={
            "target_url": url,
            "throughput_source": throughput_source,
            "paired_windows": windows,
            "window_seconds": window_seconds,
            "observer_rpc_rate_per_s": rpc_rate,
            "max_median_drop_pct": max_median_drop_pct,
            "baseline_median_steps_per_s": round(statistics.median(baselines), 6),
            "observed_median_steps_per_s": round(statistics.median(observeds), 6),
            "median_throughput_drop_pct": round(median_drop, 4),
            "min_throughput_drop_pct": round(min(drops_pct), 4),
            "max_throughput_drop_pct": round(max(drops_pct), 4),
            "pairs": pairs,
        },
    )


# ---------------------------------------------------------------------------
# CLI Entrypoint
# ---------------------------------------------------------------------------


def _add_auth_args(parser: argparse.ArgumentParser) -> None:
    parser.add_argument("--url", required=True, help="Loopback observer endpoint (http://127.0.0.1:<PORT>/v2/mcp)")
    parser.add_argument("--token-file", type=Path, default=None, help="0600 file containing the MCP bearer token")
    parser.add_argument("--token-env", default=None, help="Environment variable holding the MCP bearer token")
    parser.add_argument("--source-tag", choices=("live", "synthetic"), default="live")
    parser.add_argument("--output", type=Path, default=None, help="Optional path to write the redacted JSON report")


def _build_parser() -> argparse.ArgumentParser:
    parser = argparse.ArgumentParser(
        prog="observer_acceptance.py",
        description="Fullmag MCP Observer v1 (2026-07-28) acceptance and benchmark client.",
    )
    parser.add_argument(
        "--cases",
        type=Path,
        default=None,
        help="Fixture JSON path for default P09 acceptance gate mode (invoked by docker_mcp_checks.py)",
    )
    parser.add_argument(
        "--evidence",
        type=Path,
        default=None,
        help="Optional recorded P09 evidence JSON for default --cases gate grading",
    )
    parser.add_argument("--output", type=Path, default=None, help="Optional path to write JSON report")

    sub = parser.add_subparsers(dest="subcommand")

    p_pre = sub.add_parser("pre-connect", help="Verify unauth 401, token isolation, Origin 403, GET 405, off 404")
    _add_auth_args(p_pre)
    p_pre.add_argument("--rest-token-file", type=Path, default=None)
    p_pre.add_argument("--rest-token-env", default=None)
    p_pre.add_argument("--profile-off-url", default=None)

    p_live = sub.add_parser("run-live-observation", help="Run discover, tools/list, and all 8 observer.v1 tools")
    _add_auth_args(p_live)
    p_live.add_argument("--stage-id", default=None)
    p_live.add_argument("--object-id", default=None)
    p_live.add_argument("--quantity-ids", default=None, help="Comma-separated catalog quantity IDs (up to 8)")
    p_live.add_argument("--session-state-tag", choices=("running", "completed", "live"), default="live")

    p_fix = sub.add_parser("verify-fixtures", help="Validate observer_cases.json O01-O12 coverage & optional evidence")
    p_fix.add_argument(
        "--cases",
        type=Path,
        default=Path(__file__).resolve().parent / "fixtures" / "observer_cases.json",
    )
    p_fix.add_argument("--evidence", type=Path, default=None)
    p_fix.add_argument("--emit-acceptance-line", action="store_true")
    p_fix.add_argument("--source-tag", choices=("live", "synthetic"), default="synthetic")
    p_fix.add_argument("--output", type=Path, default=None)

    p_lat = sub.add_parser("benchmark-latency", help="Warmed per-tool latency benchmark at concurrency 1 and 2")
    _add_auth_args(p_lat)
    p_lat.add_argument("--calls-per-tool", type=int, default=100)
    p_lat.add_argument("--warmup", type=int, default=5)
    p_lat.add_argument("--concurrency", default="1,2", help="Comma-separated concurrency levels (1,2)")
    p_lat.add_argument("--max-rpc-per-minute", type=float, default=54.0)
    p_lat.add_argument("--target-p95-ms", type=float, default=250.0)
    p_lat.add_argument("--tools", default=None, help="Optional comma-separated subset of observer.v1 tools")
    p_lat.add_argument("--stage-id", default=None)
    p_lat.add_argument("--grant-refresh-cmd", default=None)
    p_lat.add_argument("--grant-refresh-interval-seconds", type=float, default=600.0)

    p_ovl = sub.add_parser("benchmark-overload", help="Verify HTTP 429 + Retry-After on >2 concurrent RPCs/grant")
    _add_auth_args(p_ovl)
    p_ovl.add_argument("--concurrency", type=int, default=4)
    p_ovl.add_argument("--burst-count", type=int, default=0)

    p_ovh = sub.add_parser("benchmark-overhead", help="5 paired alternating windows measuring active solver overhead")
    _add_auth_args(p_ovh)
    p_ovh.add_argument("--windows", type=int, default=5)
    p_ovh.add_argument("--window-seconds", type=float, default=10.0)
    p_ovh.add_argument("--rpc-rate", type=float, default=1.0)
    p_ovh.add_argument("--max-median-drop-pct", type=float, default=2.0)
    p_ovh.add_argument("--throughput-source", choices=("rest", "command", "mcp"), default="rest")
    p_ovh.add_argument("--rest-url", default=None)
    p_ovh.add_argument("--rest-token-file", type=Path, default=None)
    p_ovh.add_argument("--rest-token-env", default=None)
    p_ovh.add_argument("--throughput-cmd", default=None)
    p_ovh.add_argument("--stage-id", default=None)

    return parser


def _write_or_print(
    report: Mapping[str, object],
    redactor: SecretRedactor,
    output_path: Path | None,
    *,
    acceptance_cases: Mapping[str, str] | None = None,
) -> None:
    serialized = serialize_safe_report(report, redactor)
    if output_path is not None:
        output_path.parent.mkdir(parents=True, exist_ok=True)
        output_path.write_text(serialized + "\n", encoding="utf-8")
    sys.stdout.write(serialized + "\n")
    if acceptance_cases is not None:
        compact = json.dumps({"cases": dict(acceptance_cases)}, ensure_ascii=True, sort_keys=True, separators=(",", ":"))
        redactor.assert_clean(compact)
        sys.stdout.write(f"MCP_ACCEPTANCE_REPORT {compact}\n")


def main(argv: Sequence[str] | None = None) -> int:
    parser = _build_parser()
    args = parser.parse_args(argv)
    redactor = SecretRedactor()

    try:
        if args.subcommand is None:
            if args.cases is None:
                parser.print_help(sys.stderr)
                return 2
            evidence_path = args.evidence
            if evidence_path is None:
                env_ev = os.environ.get("FULLMAG_MCP_ACCEPTANCE_EVIDENCE", "").strip()
                if env_ev:
                    evidence_path = Path(env_ev)
            report, case_outcomes = run_verify_fixtures(
                cases_path=args.cases,
                evidence_path=evidence_path,
                redactor=redactor,
                source_tag="synthetic",
            )
            _write_or_print(report, redactor, args.output, acceptance_cases=case_outcomes)
            return 0 if report["verdict"] == "PASS" else 2

        if args.subcommand == "pre-connect":
            mcp_tok = load_token(
                token_file=args.token_file,
                token_env=args.token_env,
                redactor=redactor,
                required=False,
                label="MCP bearer token",
            )
            rest_tok = load_token(
                token_file=args.rest_token_file,
                token_env=args.rest_token_env,
                redactor=redactor,
                required=False,
                label="REST auth token",
            )
            report = run_pre_connect(
                url=args.url,
                mcp_token=mcp_tok,
                rest_token=rest_tok,
                profile_off_url=args.profile_off_url,
                redactor=redactor,
                source_tag=args.source_tag,
            )
            _write_or_print(report, redactor, args.output)
            return 0 if report["verdict"] == "PASS" else 1

        if args.subcommand == "run-live-observation":
            mcp_tok = load_token(
                token_file=args.token_file,
                token_env=args.token_env,
                redactor=redactor,
                required=True,
                label="MCP bearer token",
            )
            assert mcp_tok is not None
            qids = [q.strip() for q in args.quantity_ids.split(",") if q.strip()] if args.quantity_ids else None
            report = run_live_observation(
                url=args.url,
                mcp_token=mcp_tok,
                redactor=redactor,
                stage_id=args.stage_id,
                object_id=args.object_id,
                quantity_ids=qids,
                session_state_tag=args.session_state_tag,
                source_tag=args.source_tag,
            )
            _write_or_print(report, redactor, args.output)
            return 0 if report["verdict"] == "PASS" else 1

        if args.subcommand == "verify-fixtures":
            report, case_outcomes = run_verify_fixtures(
                cases_path=args.cases,
                evidence_path=args.evidence,
                redactor=redactor,
                source_tag=args.source_tag,
            )
            _write_or_print(
                report,
                redactor,
                args.output,
                acceptance_cases=case_outcomes if args.emit_acceptance_line else None,
            )
            if args.evidence is None:
                return 0 if report["fixture_contract_verdict"] == "PASS" else 1
            return 0 if report["verdict"] == "PASS" else 1

        if args.subcommand == "benchmark-latency":
            mcp_tok = load_token(
                token_file=args.token_file,
                token_env=args.token_env,
                redactor=redactor,
                required=True,
                label="MCP bearer token",
            )
            assert mcp_tok is not None
            levels = tuple(int(x.strip()) for x in args.concurrency.split(",") if x.strip())
            tools = [t.strip() for t in args.tools.split(",") if t.strip()] if args.tools else None
            report = run_benchmark_latency(
                url=args.url,
                mcp_token=mcp_tok,
                redactor=redactor,
                calls_per_tool=args.calls_per_tool,
                warmup=args.warmup,
                concurrency_levels=levels,
                max_rpc_per_minute=args.max_rpc_per_minute,
                target_p95_ms=args.target_p95_ms,
                tools=tools,
                stage_id=args.stage_id,
                grant_refresh_cmd=args.grant_refresh_cmd,
                grant_refresh_interval_seconds=args.grant_refresh_interval_seconds,
                token_file=args.token_file,
                source_tag=args.source_tag,
            )
            _write_or_print(report, redactor, args.output)
            return 0 if report["verdict"] == "PASS" else 1

        if args.subcommand == "benchmark-overload":
            mcp_tok = load_token(
                token_file=args.token_file,
                token_env=args.token_env,
                redactor=redactor,
                required=True,
                label="MCP bearer token",
            )
            assert mcp_tok is not None
            report = run_benchmark_overload(
                url=args.url,
                mcp_token=mcp_tok,
                redactor=redactor,
                concurrency=args.concurrency,
                burst_count=args.burst_count,
                source_tag=args.source_tag,
            )
            _write_or_print(report, redactor, args.output)
            return 0 if report["verdict"] == "PASS" else 1

        if args.subcommand == "benchmark-overhead":
            mcp_tok = load_token(
                token_file=args.token_file,
                token_env=args.token_env,
                redactor=redactor,
                required=True,
                label="MCP bearer token",
            )
            assert mcp_tok is not None
            rest_tok = load_token(
                token_file=args.rest_token_file,
                token_env=args.rest_token_env,
                redactor=redactor,
                required=False,
                label="REST auth token",
            )
            report = run_benchmark_overhead(
                url=args.url,
                mcp_token=mcp_tok,
                redactor=redactor,
                windows=args.windows,
                window_seconds=args.window_seconds,
                rpc_rate=args.rpc_rate,
                max_median_drop_pct=args.max_median_drop_pct,
                throughput_source=args.throughput_source,
                rest_url=args.rest_url,
                rest_token=rest_tok,
                throughput_cmd=args.throughput_cmd,
                stage_id=args.stage_id,
                source_tag=args.source_tag,
            )
            _write_or_print(report, redactor, args.output)
            return 0 if report["verdict"] == "PASS" else 1

        raise AcceptanceError(f"Unknown subcommand: {args.subcommand!r}")
    except AcceptanceError as error:
        sys.stderr.write(f"observer_acceptance: {redactor.redact_text(str(error))}\n")
        return 2


if __name__ == "__main__":
    raise SystemExit(main())
