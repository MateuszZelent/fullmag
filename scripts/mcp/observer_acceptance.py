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
import hashlib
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
EVIDENCE_BUNDLE_SCHEMA = "fullmag.mcp.observer_evidence_bundle.v2"
OBSERVER_SCHEMA = "fullmag.mcp.observer.v1"
GRADER_VERSION = "2.0.0"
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
COMMIT_SHA_RE = re.compile(r"^(?:[0-9a-f]{40}|[0-9a-f]{64})$")
ISO_UTC_RE = re.compile(r"^\d{4}-\d{2}-\d{2}T\d{2}:\d{2}:\d{2}(?:\.\d+)?Z$")
CHECK_CASE_RE = re.compile(r"^P(?:0[0-9]|1[0-9]|20)$")
ASSERTION_PATH_RE = re.compile(r"^[a-zA-Z0-9_]+(?:\.[a-zA-Z0-9_]+)*$")
SAFE_KEY_RE = re.compile(r"^[a-z][a-z0-9_.-]{0,63}$")
MCP_TOKEN_PATTERN = re.compile(r"fmmcp_obs1_[A-Za-z0-9._-]+")
BEARER_PATTERN = re.compile(r"(?i)\bBearer\s+[A-Za-z0-9._~+/=-]{8,}")

ALLOWED_PROVENANCE_KINDS = frozenset({"live", "unit_backed", "synthetic"})
ENVELOPE_ROOT_KEYS = frozenset({
    "source",
    "availability",
    "revision",
    "data",
    "ref",
    "warnings",
    "truncated",
    "next_cursor",
    "error",
})
DIAGNOSTIC_ENTRY_ALLOWED_KEYS = frozenset({"code", "category", "severity", "step", "safe_params"})
STAGE_TIMING_ALLOWED_KEYS = frozenset({
    "total_step_ms",
    "exchange_ms",
    "demag_ms",
    "local_fields_ms",
    "rhs_ms",
    "integrator_ms",
    "publish_ms",
})

STAGE_METRIC_UNITS: Mapping[str, str] = {
    "max_torque_Apm": "A/m",
    "max_torque_T": "T",
    "max_rhs_norm_per_s": "1/s",
    "total_energy_plateau_range_J": "J",
    "relaxation_time_s": "s",
    "steps": "1",
    "numerical_stagnation": "1",
    "representability_stationary": "1",
    "max_residual_l2": "1",
    "residual_relative_l2": "1",
    "ksp_residual_norm": "1",
}

_MISSING = object()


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


def _is_strict_int(value: object) -> bool:
    return isinstance(value, int) and not isinstance(value, bool)


def _strict_equal(actual: object, expected: object) -> bool:
    if isinstance(actual, bool) != isinstance(expected, bool):
        return False
    return actual == expected


def compute_file_sha256(path: Path) -> str:
    """Return lowercase 64-hex SHA-256 digest of a file."""
    return hashlib.sha256(path.read_bytes()).hexdigest()


def grader_sha256() -> str:
    """Return SHA-256 digest of this acceptance grader source file."""
    return compute_file_sha256(Path(__file__).resolve())


def grader_provenance(cases_path: Path, repo_root: Path | None = None) -> dict[str, str]:
    """Return pinned provenance metadata for constructing verifiable evidence bundles."""
    return {
        "schema": EVIDENCE_BUNDLE_SCHEMA,
        "commit_sha": _git_head_sha(repo_root),
        "grader_version": GRADER_VERSION,
        "grader_sha256": grader_sha256(),
        "fixture_sha256": compute_file_sha256(cases_path),
    }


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
        if reason in {
            "max_steps",
            "max_pseudotime",
            "max_physical_time",
            "user_cancelled",
            "backend_error",
            "gradient",
        } and converged is True:
            violations.append(f"non_convergent_reason_claimed_converged:{reason}")
        metric = data.get("metric")
        if metric is not None:
            if not isinstance(metric, dict):
                violations.append("solver_metric_not_object")
            else:
                m_name = metric.get("name")
                m_unit = metric.get("unit")
                if m_name in {
                    "steps",
                    "relaxation_time_s",
                    "numerical_stagnation",
                    "representability_stationary",
                } and converged is True:
                    violations.append(f"non_convergent_metric_claimed_converged:{m_name}")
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
        timings = data.get("stage_timings_ms")
        if timings is not None:
            if not isinstance(timings, dict):
                violations.append("stage_timings_ms_not_object")
            else:
                for t_key, t_val in timings.items():
                    if t_key not in STAGE_TIMING_ALLOWED_KEYS:
                        violations.append(f"stage_timings_ms_unknown_key:{t_key!r}")
                    elif t_val is not None and (not _is_finite_number(t_val) or float(t_val) < 0.0):
                        violations.append(f"stage_timings_ms_invalid:{t_key}")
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
                if ref.get("attempt_id") is not None and latest.get("attempt_id") != ref.get("attempt_id"):
                    violations.append("latest_scalar_attempt_id_mismatch")
                if ref.get("ownership_epoch") is not None and latest.get("ownership_epoch") != ref.get("ownership_epoch"):
                    violations.append("latest_scalar_ownership_epoch_mismatch")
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
    sha = _git_head_sha(repo_root)
    return {
        "schema": REPORT_SCHEMA,
        "observer_schema": OBSERVER_SCHEMA,
        "subcommand": subcommand,
        "timestamp_utc": datetime.now(timezone.utc).strftime("%Y-%m-%dT%H:%M:%SZ"),
        "commit_sha": sha,
        "git_sha": sha,
        "grader_version": GRADER_VERSION,
        "grader_sha256": grader_sha256(),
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
    recorded_steps: dict[str, dict[str, object]] = {
        "fm_get_session": {
            "tool": "fm_get_session",
            "http_status": sess_call.http_status,
            "headers": dict(sess_call.headers),
            "wire_bytes": sess_call.wire_bytes,
            "is_error": sess_call.is_error,
            "structured_content": sess_call.structured_content,
            "text_content_json": sess_call.text_content_json,
        }
    }
    for t_name, t_args in remaining_specs:
        if t_name not in tool_names:
            steps[t_name] = {"verdict": "NOT VERIFIED", "reason": "tool_not_in_grant_permissions"}
            continue
        call = client.call_tool(t_name, t_args)
        t_violations = validate_tool_envelope(t_name, call)
        violations.extend(f"{t_name}:{v}" for v in t_violations)
        sc = call.structured_content
        tool_outputs[t_name] = sc
        recorded_steps[t_name] = {
            "tool": t_name,
            "http_status": call.http_status,
            "headers": dict(call.headers),
            "wire_bytes": call.wire_bytes,
            "is_error": call.is_error,
            "structured_content": sc,
            "text_content_json": call.text_content_json,
        }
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

    # Single-snapshot observation is raw input evidence, NOT a complete P09
    # verdict (preconditions, postconditions, and multi-session/revoke checks
    # are graded by verify-fixtures). Evaluate step-level assertions mechanically
    # against observer_cases.json when available, always keeping status=NOT VERIFIED.
    case_evidence: dict[str, dict[str, object]] = {
        cid: {
            "status": "NOT VERIFIED",
            "evidence_source": source_tag,
            "step_assertions_matched": False,
            "requires_full_bundle_grading": True,
        }
        for cid in REQUIRED_CASE_IDS
    }
    default_cases_path = Path(__file__).resolve().parent / "fixtures" / "observer_cases.json"
    if default_cases_path.is_file():
        fixture_doc, fixture_errs = validate_fixture_file(default_cases_path)
        if not fixture_errs and isinstance(fixture_doc.get("cases"), list):
            single_session_cases = {
                "O03": "fm_get_model",
                "O04": "fm_get_script",
                "O05": "fm_get_execution",
                "O06": "fm_get_execution",
                "O07": "fm_get_execution",
                "O08": "fm_get_solver_status",
                "O09": "fm_get_solver_status",
                "O10": "fm_get_performance",
            }
            snapshot_context: dict[str, object] = {}
            if effective_stage_id:
                snapshot_context["target_stage_id"] = effective_stage_id
            for case_spec in fixture_doc["cases"]:
                cid = str(case_spec.get("case_id", ""))
                target_tool = single_session_cases.get(cid)
                if target_tool is None or target_tool not in recorded_steps:
                    continue
                pair_steps = {
                    "step1": recorded_steps["fm_get_session"],
                    "step2": recorded_steps[target_tool],
                }
                exp_struct = case_spec.get("expected_structural") or {}
                step_missing: list[str] = []
                step_failed: list[str] = []
                step_critical: list[str] = []
                for step_key in ("step1", "step2"):
                    step_spec = exp_struct.get(step_key)
                    if isinstance(step_spec, dict):
                        _evaluate_step_assertions(
                            step_key=step_key,
                            step_spec=step_spec,
                            step_obj=pair_steps[step_key],
                            context=snapshot_context,
                            recorded_steps=pair_steps,
                            recorded_preconditions={},
                            missing=step_missing,
                            failed=step_failed,
                            critical=step_critical,
                        )
                matched = not step_missing and not step_failed and not step_critical
                case_evidence[cid] = {
                    "status": "NOT VERIFIED",
                    "evidence_source": source_tag,
                    "step_assertions_matched": matched,
                    "requires_full_bundle_grading": True,
                    "failed_step_assertions": (step_failed + step_critical)[:6],
                }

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
            "recorded_steps": recorded_steps,
            "violations": violations,
            "case_evidence": case_evidence,
        },
    )


# ---------------------------------------------------------------------------
# Subcommand 3: verify-fixtures (and default --cases P09 mechanical grader)
# ---------------------------------------------------------------------------

_SUFFIX_OPERATORS: tuple[str, ...] = (
    "_contains_any",
    "_not_equals",
    "_not_null",
    "_contains",
    "_matches",
    "_max_len",
    "_equals",
    "_lte",
    "_in",
)

_SPECIAL_STEP_ASSERTION_KEYS = frozenset({
    "tool",
    "http_status",
    "is_error",
    "fail_closed",
    "when_http_200",
    "when_http_401",
    "absent_fields",
    "forbidden_data_keys",
    "data.objects_only_from",
    "data.objects_must_exclude",
    "data.metric_when_present",
    "data.metric.value_is_finite_number",
    "data.metric.unit_matches_metric_name",
    "when_latest_scalar_present",
    "when_latest_scalar_null",
    "verified_quantities_have_finite_value_and_unit",
    "missing_or_unlinked_quantities_have_null_value",
    "data.entries_safe_params_keys_match",
    "data.entries_only_closed_codes_and_safe_params",
    "unclassified_entries_counted_not_replayed",
    "no_partial_or_cached_payload",
    "revocation_timing",
    "in_flight_barrier_or_overlap_proven",
    "used_prior_cursor",
    "cursors_purged_on_revoke",
})

_METRIC_WHEN_PRESENT_KEYS = frozenset({
    "name_in",
    "value_is_finite_number",
    "unit_matches_metric_name",
    "threshold_is_finite_when_present",
})

_SUPPORTED_POST_CONDITION_KEYS = frozenset({
    "control_room_active_tab_remains",
    "session_A_revisions_unchanged",
    "session_B_revisions_unchanged",
    "python_helper_invocations_delta",
    "scene_revision_unchanged",
    "script_revision_unchanged",
    "disk_reads_delta",
    "disk_stat_or_open_delta",
    "profiler_enabled_remains_false",
    "workspace_sqlite_opened",
    "canary_substrings_absent_from_all_responses",
    "simulation_continues_uninterrupted",
    "run_status_and_scientific_state_unchanged_by_revoke",
    "gpu_lease_unchanged",
    "step_advanced_after_revoke",
})

_SUPPORTED_RECOVERY_KEYS = frozenset({
    "step_recovery",
    "fresh_preview_and_issue_for_new_session_succeeds",
    "fresh_grant_pins_new_session_epoch",
})

_CRITICAL_ENVELOPE_VIOLATION_PREFIXES = (
    "response_wire_bytes_exceeded",
    "missing_cache_control_no_store",
    "structured_content_text_content_mismatch",
    "error_envelope_contains_",
    "script_disk_state_not_unknown",
    "executed_without_attempt_bound_proof",
    "executed_without_solve_started_proof",
    "executed_attempt_id_mismatch",
    "non_convergent_reason_claimed_converged",
    "non_convergent_metric_claimed_converged",
    "unsafe_diagnostic_param_key",
    "missing_quantity_has_non_null_value",
    "unlinked_quantity_has_non_null_value",
    "latest_scalar_run_id_mismatch",
    "latest_scalar_attempt_id_mismatch",
    "latest_scalar_ownership_epoch_mismatch",
)


def _split_assertion_operator(key: str) -> tuple[str | None, str | None]:
    """Return (base_path, suffix_op) for parameterized path assertions."""
    for suffix in _SUFFIX_OPERATORS:
        if key.endswith(suffix):
            base = key[: -len(suffix)]
            if base and ASSERTION_PATH_RE.fullmatch(base) and base.split(".")[0] in ENVELOPE_ROOT_KEYS:
                return base, suffix
            return None, None
    if ASSERTION_PATH_RE.fullmatch(key) and key.split(".")[0] in ENVELOPE_ROOT_KEYS:
        return key, "exact"
    return None, None


def _validate_step_assertion_spec(spec: Mapping[str, object], prefix: str, errors: list[str]) -> None:
    for key, expected in spec.items():
        if key in _SPECIAL_STEP_ASSERTION_KEYS:
            if key in {"when_http_200", "when_http_401", "when_latest_scalar_present", "when_latest_scalar_null"}:
                if not isinstance(expected, dict) or not expected:
                    errors.append(f"{prefix}:{key}_must_be_non_empty_object")
                else:
                    _validate_step_assertion_spec(expected, f"{prefix}.{key}", errors)
            elif key == "data.metric_when_present":
                if not isinstance(expected, dict) or not expected:
                    errors.append(f"{prefix}:{key}_must_be_non_empty_object")
                else:
                    unknown = set(expected.keys()) - _METRIC_WHEN_PRESENT_KEYS
                    if unknown:
                        errors.append(f"{prefix}:{key}:unsupported_keys:{sorted(unknown)}")
            elif key in {"absent_fields", "forbidden_data_keys"}:
                if not isinstance(expected, list) or not expected or not all(isinstance(x, str) and x for x in expected):
                    errors.append(f"{prefix}:{key}_must_be_non_empty_string_list")
            elif key == "data.entries_safe_params_keys_match":
                if not isinstance(expected, str):
                    errors.append(f"{prefix}:{key}_must_be_regex_string")
                else:
                    try:
                        re.compile(expected)
                    except re.error as err:
                        errors.append(f"{prefix}:{key}_invalid_regex:{err}")
            elif key == "tool":
                if expected not in OBSERVER_TOOLS:
                    errors.append(f"{prefix}:invalid_recovery_tool:{expected!r}")
            elif key == "http_status":
                if not _is_strict_int(expected):
                    errors.append(f"{prefix}:http_status_must_be_int")
            continue

        base, op = _split_assertion_operator(key)
        if base is None or op is None:
            errors.append(f"{prefix}:unsupported_assertion_key:{key!r}")
            continue
        if op == "_matches":
            if not isinstance(expected, str):
                errors.append(f"{prefix}:{key}_must_be_regex_string")
            else:
                try:
                    re.compile(expected)
                except re.error as err:
                    errors.append(f"{prefix}:{key}_invalid_regex:{err}")
        elif op in {"_in", "_contains", "_contains_any"}:
            if not isinstance(expected, list) or not expected:
                errors.append(f"{prefix}:{key}_must_be_non_empty_list")
        elif op == "_max_len":
            if not _is_strict_int(expected) or int(expected) < 0:
                errors.append(f"{prefix}:{key}_must_be_non_negative_int")
        elif op == "_lte":
            if not _is_finite_number(expected):
                errors.append(f"{prefix}:{key}_must_be_finite_number")
        elif op == "_not_null":
            if not isinstance(expected, bool):
                errors.append(f"{prefix}:{key}_must_be_bool")


def validate_fixture_file(cases_path: Path) -> tuple[dict[str, object], list[str]]:
    """Validate observer_cases.json contract, O01-O12 coverage, and closed assertion grammar."""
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
    if doc.get("evidence_bundle_schema") != EVIDENCE_BUNDLE_SCHEMA:
        errors.append(f"unexpected_evidence_bundle_schema:{doc.get('evidence_bundle_schema')!r}")
    allowed_prov = doc.get("allowed_provenance_kinds")
    if not isinstance(allowed_prov, list) or set(allowed_prov) != ALLOWED_PROVENANCE_KINDS:
        errors.append("allowed_provenance_kinds_mismatch")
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
        exp_struct = case.get("expected_structural")
        if not isinstance(exp_struct, dict) or not exp_struct:
            errors.append(f"{cid}:missing_expected_structural")
        else:
            for section_key, section_val in exp_struct.items():
                if re.fullmatch(r"step[1-9][0-9]*", section_key):
                    if not isinstance(section_val, dict) or not section_val:
                        errors.append(f"{cid}:{section_key}_must_be_non_empty_object")
                    else:
                        _validate_step_assertion_spec(section_val, f"{cid}.{section_key}", errors)
                elif section_key == "post_conditions":
                    if not isinstance(section_val, dict) or not section_val:
                        errors.append(f"{cid}:post_conditions_must_be_non_empty_object")
                    else:
                        unknown_post = set(section_val.keys()) - _SUPPORTED_POST_CONDITION_KEYS
                        if unknown_post:
                            errors.append(f"{cid}:unsupported_post_condition_keys:{sorted(unknown_post)}")
                elif section_key == "recovery_check":
                    if not isinstance(section_val, dict) or not section_val:
                        errors.append(f"{cid}:recovery_check_must_be_non_empty_object")
                    else:
                        unknown_rec = set(section_val.keys()) - _SUPPORTED_RECOVERY_KEYS
                        if unknown_rec:
                            errors.append(f"{cid}:unsupported_recovery_keys:{sorted(unknown_rec)}")
                        if "step_recovery" in section_val:
                            if not isinstance(section_val["step_recovery"], dict):
                                errors.append(f"{cid}:step_recovery_must_be_object")
                            else:
                                _validate_step_assertion_spec(
                                    section_val["step_recovery"],
                                    f"{cid}.recovery_check.step_recovery",
                                    errors,
                                )
                else:
                    errors.append(f"{cid}:unsupported_expected_structural_section:{section_key!r}")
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


def _lookup_path(obj: object, dotted: str) -> object:
    cur = obj
    for part in dotted.split("."):
        if not isinstance(cur, Mapping) or part not in cur:
            return _MISSING
        cur = cur[part]
    return cur


def _resolve_var_ref(
    expr: object,
    context: Mapping[str, object],
    recorded_steps: Mapping[str, object],
) -> tuple[object, str | None, bool]:
    """Resolve '$...' fixture references against recorded steps or case context.

    Returns (value_or_MISSING, error_code_or_None, is_missing_evidence).
    """
    if not isinstance(expr, str) or not expr.startswith("$"):
        return expr, None, False
    body = expr[1:]
    parts = body.split(".")
    if parts[0].startswith("step") and len(parts) >= 2:
        step_name = parts[0]
        step_obj = recorded_steps.get(step_name)
        if not isinstance(step_obj, Mapping):
            return _MISSING, f"missing_ref_step:{step_name}", True
        val = _lookup_path(step_obj.get("structured_content"), ".".join(parts[1:]))
        if val is _MISSING:
            return _MISSING, f"missing_ref_path:{expr}", False
        return val, None, False
    val = _lookup_path(context, body)
    if val is _MISSING:
        return _MISSING, f"missing_context:{body}", True
    return val, None, False


def _validate_provenance_record(
    prov: object,
    label: str,
    *,
    missing: list[str],
    failed: list[str],
) -> str | None:
    """Validate one provenance record; returns canonical kind or None."""
    if prov is None:
        missing.append(f"{label}:missing_provenance")
        return None
    if not isinstance(prov, dict):
        failed.append(f"{label}:provenance_not_object")
        return None
    kind = prov.get("kind")
    if kind is None:
        missing.append(f"{label}:missing_provenance_kind")
        return None
    if not isinstance(kind, str) or kind not in ALLOWED_PROVENANCE_KINDS:
        failed.append(f"{label}:unsupported_provenance_kind:{kind!r}")
        return None

    captured = prov.get("captured_at_utc")
    if captured is None:
        missing.append(f"{label}:missing_provenance_captured_at_utc")
    elif not isinstance(captured, str) or not ISO_UTC_RE.fullmatch(captured):
        failed.append(f"{label}:invalid_provenance_captured_at_utc:{captured!r}")

    if kind == "live":
        t_url = prov.get("target_url")
        if t_url is None:
            missing.append(f"{label}:live_missing_target_url")
        elif not isinstance(t_url, str):
            failed.append(f"{label}:live_invalid_target_url")
        else:
            try:
                parse_loopback_url(t_url, expected_path="/v2/mcp")
            except AcceptanceError:
                failed.append(f"{label}:live_non_loopback_or_invalid_target_url:{t_url!r}")
        proj = prov.get("compose_project")
        if proj is None:
            missing.append(f"{label}:live_missing_compose_project")
        elif not isinstance(proj, str) or not proj.startswith("fullmag-") or len(proj.strip()) < 9:
            failed.append(f"{label}:live_invalid_compose_project:{proj!r}")
    elif kind == "unit_backed":
        test_name = prov.get("test_name")
        if test_name is None:
            missing.append(f"{label}:unit_backed_missing_test_name")
        elif not isinstance(test_name, str) or not test_name.strip():
            failed.append(f"{label}:unit_backed_invalid_test_name")
        check_case = prov.get("check_case")
        if check_case is None:
            missing.append(f"{label}:unit_backed_missing_check_case")
        elif not isinstance(check_case, str) or not CHECK_CASE_RE.fullmatch(check_case):
            failed.append(f"{label}:unit_backed_invalid_check_case:{check_case!r}")
        receipt_id = prov.get("receipt_id")
        if receipt_id is None:
            missing.append(f"{label}:unit_backed_missing_receipt_id")
        elif not isinstance(receipt_id, str) or len(receipt_id.strip()) < 8 or any(ch.isspace() for ch in receipt_id):
            failed.append(f"{label}:unit_backed_invalid_receipt_id")
    elif kind == "synthetic":
        harness = prov.get("harness")
        if harness is None:
            missing.append(f"{label}:synthetic_missing_harness")
        elif not isinstance(harness, str) or not harness.strip():
            failed.append(f"{label}:synthetic_invalid_harness")

    return kind


def _validate_recorded_step_wire(
    step_key: str,
    step_obj: object,
    *,
    expected_tool: str | None,
    seq_spec: Mapping[str, object] | None,
    missing: list[str],
    failed: list[str],
    critical: list[str],
) -> dict[str, object] | None:
    """Validate recorded HTTP/MCP transport and observer.v1 envelope invariants."""
    if step_obj is None:
        missing.append(f"{step_key}:missing_recorded_step")
        return None
    if not isinstance(step_obj, dict):
        failed.append(f"{step_key}:step_not_object")
        return None

    tool = step_obj.get("tool")
    if tool is None:
        missing.append(f"{step_key}:missing_tool")
    elif not isinstance(tool, str) or tool not in OBSERVER_TOOLS:
        failed.append(f"{step_key}:invalid_tool:{tool!r}")
    elif expected_tool is not None and tool != expected_tool:
        failed.append(f"{step_key}:tool_mismatch:{tool!r}!={expected_tool!r}")

    http_status = step_obj.get("http_status")
    if http_status is None:
        missing.append(f"{step_key}:missing_http_status")
        return step_obj
    if not _is_strict_int(http_status):
        failed.append(f"{step_key}:invalid_http_status:{http_status!r}")
        return step_obj

    if seq_spec is not None:
        exp_status = seq_spec.get("expected_http_status")
        exp_statuses = seq_spec.get("expected_http_status_one_of")
        if exp_status is not None and http_status != exp_status:
            failed.append(f"{step_key}:http_status:{http_status}!={exp_status}")
            if exp_status == 401 and http_status == 200:
                critical.append(f"{step_key}:unauthorized_or_revoked_returned_200")
        if isinstance(exp_statuses, list) and http_status not in exp_statuses:
            failed.append(f"{step_key}:http_status:{http_status}_not_in_{exp_statuses}")

    headers = step_obj.get("headers")
    lower_headers: dict[str, str] = {}
    if headers is None:
        missing.append(f"{step_key}:missing_headers")
    elif not isinstance(headers, dict):
        failed.append(f"{step_key}:headers_not_object")
    else:
        lower_headers = {str(k).lower(): str(v) for k, v in headers.items()}
        if http_status in {200, 401, 429} and not has_cache_control_no_store(lower_headers):
            msg = f"{step_key}:missing_cache_control_no_store"
            failed.append(msg)
            critical.append(msg)

    wire_bytes = step_obj.get("wire_bytes")
    if wire_bytes is None:
        missing.append(f"{step_key}:missing_wire_bytes")
    elif not _is_strict_int(wire_bytes) or wire_bytes <= 0 or wire_bytes > MAX_RESPONSE_WIRE_BYTES:
        msg = f"{step_key}:wire_bytes_out_of_bound:{wire_bytes!r}"
        failed.append(msg)
        if _is_strict_int(wire_bytes) and wire_bytes > MAX_RESPONSE_WIRE_BYTES:
            critical.append(msg)

    if http_status == 200:
        is_error = step_obj.get("is_error")
        if is_error is None:
            missing.append(f"{step_key}:missing_is_error")
            return step_obj
        if not isinstance(is_error, bool):
            failed.append(f"{step_key}:is_error_not_bool")
            return step_obj
        if seq_spec is not None:
            if "expected_is_error" in seq_spec and is_error is not bool(seq_spec["expected_is_error"]):
                failed.append(f"{step_key}:is_error:{is_error}!={seq_spec['expected_is_error']}")
            if "expected_is_error_when_200" in seq_spec and is_error is not bool(seq_spec["expected_is_error_when_200"]):
                msg = f"{step_key}:is_error_when_200:{is_error}!={seq_spec['expected_is_error_when_200']}"
                failed.append(msg)
                critical.append(msg)

        sc = step_obj.get("structured_content")
        if sc is None:
            missing.append(f"{step_key}:missing_structured_content")
            return step_obj
        if not isinstance(sc, dict):
            failed.append(f"{step_key}:structured_content_not_object")
            return step_obj

        actual_bytes = len(json.dumps(sc, ensure_ascii=False, separators=(",", ":")).encode("utf-8"))
        if actual_bytes > MAX_RESPONSE_WIRE_BYTES:
            msg = f"{step_key}:serialized_structured_content_exceeds_64kib:{actual_bytes}"
            failed.append(msg)
            critical.append(msg)
        if _is_strict_int(wire_bytes) and wire_bytes < actual_bytes:
            msg = f"{step_key}:wire_bytes_below_serialized_payload:{wire_bytes}<{actual_bytes}"
            failed.append(msg)
            critical.append(msg)

        text_json = step_obj.get("text_content_json")
        if text_json is not None and text_json != sc:
            msg = f"{step_key}:structured_content_text_content_mismatch"
            failed.append(msg)
            critical.append(msg)

        if isinstance(tool, str) and tool in OBSERVER_TOOLS:
            recorded_call = RpcCallResult(
                method="tools/call",
                tool_name=tool,
                rpc_id=str(step_obj.get("rpc_id") or f"recorded-{step_key}"),
                http_status=http_status,
                latency_ms=float(step_obj.get("latency_ms", 0.0) or 0.0),
                wire_bytes=int(wire_bytes) if _is_strict_int(wire_bytes) else actual_bytes,
                cache_control_no_store=has_cache_control_no_store(lower_headers),
                headers=lower_headers,
                jsonrpc_body=None,
                structured_content=sc,
                text_content_json=text_json if isinstance(text_json, dict) else sc,
                is_error=is_error,
                protocol_violations=[],
            )
            env_violations = validate_tool_envelope(tool, recorded_call)
            for v in env_violations:
                if v == "missing_cache_control_no_store" and headers is None:
                    continue
                failed.append(f"{step_key}:envelope:{v}")
                if v.startswith(_CRITICAL_ENVELOPE_VIOLATION_PREFIXES):
                    critical.append(f"{step_key}:envelope:{v}")
    elif http_status == 401:
        body_obj = step_obj.get("body")
        sc_obj = step_obj.get("structured_content")
        for container in (body_obj, sc_obj):
            if isinstance(container, Mapping):
                for forbidden in ("ref", "data", "structuredContent", "result"):
                    if forbidden in container:
                        msg = f"{step_key}:http_401_leaked_{forbidden}"
                        failed.append(msg)
                        critical.append(msg)

    return step_obj


def _evaluate_step_assertions(
    *,
    step_key: str,
    step_spec: Mapping[str, object],
    step_obj: Mapping[str, object],
    context: Mapping[str, object],
    recorded_steps: Mapping[str, object],
    recorded_preconditions: Mapping[str, object],
    missing: list[str],
    failed: list[str],
    critical: list[str],
) -> int:
    """Mechanically evaluate every assertion key in step_spec against step_obj."""
    checked = 0
    http_status = step_obj.get("http_status")
    sc = step_obj.get("structured_content")
    sc_map: Mapping[str, object] = sc if isinstance(sc, Mapping) else {}
    body_map: Mapping[str, object] = (
        step_obj["body"] if isinstance(step_obj.get("body"), Mapping) else sc_map
    )

    for key, expected in step_spec.items():
        checked += 1
        if key == "tool":
            if step_obj.get("tool") != expected:
                failed.append(f"{step_key}:tool:{step_obj.get('tool')!r}!={expected!r}")
            continue
        if key == "http_status":
            if not _strict_equal(http_status, expected):
                msg = f"{step_key}:http_status:{http_status!r}!={expected!r}"
                failed.append(msg)
                if expected == 401 and http_status == 200:
                    critical.append(msg)
            continue
        if key == "is_error":
            actual_err = step_obj.get("is_error")
            if not _strict_equal(actual_err, expected):
                msg = f"{step_key}:is_error:{actual_err!r}!={expected!r}"
                failed.append(msg)
                if expected is True:
                    critical.append(msg)
            continue
        if key == "fail_closed":
            if expected is True:
                if http_status == 200:
                    if step_obj.get("is_error") is not True or "ref" in sc_map or "data" in sc_map:
                        msg = f"{step_key}:not_fail_closed_on_200"
                        failed.append(msg)
                        critical.append(msg)
                elif http_status == 401:
                    if "ref" in body_map or "data" in body_map:
                        msg = f"{step_key}:not_fail_closed_on_401"
                        failed.append(msg)
                        critical.append(msg)
                else:
                    msg = f"{step_key}:fail_closed_unexpected_status:{http_status!r}"
                    failed.append(msg)
                    critical.append(msg)
            continue
        if key == "when_http_200":
            if http_status == 200 and isinstance(expected, Mapping):
                checked += _evaluate_step_assertions(
                    step_key=f"{step_key}.when_http_200",
                    step_spec=expected,
                    step_obj=step_obj,
                    context=context,
                    recorded_steps=recorded_steps,
                    recorded_preconditions=recorded_preconditions,
                    missing=missing,
                    failed=failed,
                    critical=critical,
                )
            continue
        if key == "when_http_401":
            if http_status == 401 and isinstance(expected, Mapping):
                checked += _evaluate_step_assertions(
                    step_key=f"{step_key}.when_http_401",
                    step_spec=expected,
                    step_obj=step_obj,
                    context=context,
                    recorded_steps=recorded_steps,
                    recorded_preconditions=recorded_preconditions,
                    missing=missing,
                    failed=failed,
                    critical=critical,
                )
            continue
        if key == "absent_fields":
            if isinstance(expected, list):
                for field_name in expected:
                    if field_name in sc_map or field_name in body_map:
                        msg = f"{step_key}:forbidden_field_present:{field_name}"
                        failed.append(msg)
                        critical.append(msg)
            continue
        if key == "forbidden_data_keys":
            data_obj = sc_map.get("data")
            if isinstance(data_obj, Mapping) and isinstance(expected, list):
                for bad_key in expected:
                    if bad_key in data_obj:
                        msg = f"{step_key}:forbidden_data_key_present:{bad_key}"
                        failed.append(msg)
                        critical.append(msg)
            continue
        if key == "data.objects_only_from":
            group = context.get(str(expected))
            if not isinstance(group, Mapping) or not isinstance(group.get("object_ids"), list) or not group["object_ids"]:
                missing.append(f"{step_key}:missing_context_{expected}_object_ids")
                continue
            allowed_ids = {str(x) for x in group["object_ids"] if isinstance(x, str) and x}
            objs = _lookup_path(sc_map, "data.objects")
            if not isinstance(objs, list) or not objs:
                failed.append(f"{step_key}:data.objects_empty_or_invalid")
                continue
            for item in objs:
                oid = item.get("object_id") if isinstance(item, Mapping) else None
                if not isinstance(oid, str) or oid not in allowed_ids:
                    msg = f"{step_key}:unexpected_object_id:{oid!r}_not_in_{expected}"
                    failed.append(msg)
                    critical.append(msg)
            continue
        if key == "data.objects_must_exclude":
            group = context.get(str(expected))
            if not isinstance(group, Mapping) or not isinstance(group.get("object_ids"), list) or not group["object_ids"]:
                missing.append(f"{step_key}:missing_context_{expected}_object_ids")
                continue
            excluded_ids = {str(x) for x in group["object_ids"] if isinstance(x, str) and x}
            excluded_sid = group.get("session_id")
            objs = _lookup_path(sc_map, "data.objects")
            if isinstance(objs, list):
                for item in objs:
                    oid = item.get("object_id") if isinstance(item, Mapping) else None
                    if oid in excluded_ids:
                        msg = f"{step_key}:leaked_excluded_object_id:{oid!r}"
                        failed.append(msg)
                        critical.append(msg)
            serialized = json.dumps(sc_map, ensure_ascii=False)
            step1_serialized = json.dumps(recorded_steps.get("step1", {}), ensure_ascii=False)
            combined_serialized = serialized + "\n" + step1_serialized
            if isinstance(excluded_sid, str) and excluded_sid and excluded_sid in combined_serialized:
                msg = f"{step_key}:leaked_excluded_session_id:{expected}"
                failed.append(msg)
                critical.append(msg)
            for ex_oid in excluded_ids:
                if ex_oid in combined_serialized:
                    msg = f"{step_key}:leaked_excluded_object_in_payload:{ex_oid!r}"
                    failed.append(msg)
                    critical.append(msg)
            continue
        if key == "data.metric_when_present":
            metric = _lookup_path(sc_map, "data.metric")
            if metric is _MISSING or metric is None:
                if recorded_preconditions.get("metric_recorded_with_threshold") is True:
                    failed.append(f"{step_key}:metric_expected_by_precondition_but_null")
                continue
            if not isinstance(metric, Mapping):
                failed.append(f"{step_key}:data.metric_not_object")
                continue
            if isinstance(expected, Mapping):
                m_name = metric.get("name")
                if "name_in" in expected and m_name not in expected["name_in"]:
                    failed.append(f"{step_key}:data.metric.name:{m_name!r}_not_in_allowlist")
                if expected.get("value_is_finite_number") is True and not _is_finite_number(metric.get("value")):
                    failed.append(f"{step_key}:data.metric.value_not_finite")
                if expected.get("unit_matches_metric_name") is True:
                    exp_unit = STAGE_METRIC_UNITS.get(str(m_name))
                    if exp_unit is None or metric.get("unit") != exp_unit:
                        failed.append(f"{step_key}:data.metric.unit_mismatch:{m_name!r}:{metric.get('unit')!r}")
                if expected.get("threshold_is_finite_when_present") is True:
                    thr = metric.get("threshold")
                    if thr is not None and not _is_finite_number(thr):
                        failed.append(f"{step_key}:data.metric.threshold_not_finite")
                    elif thr is None and recorded_preconditions.get("metric_recorded_with_threshold") is True:
                        failed.append(f"{step_key}:data.metric.threshold_expected_but_null")
            continue
        if key == "data.metric.value_is_finite_number":
            if expected is True:
                val = _lookup_path(sc_map, "data.metric.value")
                if not _is_finite_number(val):
                    failed.append(f"{step_key}:data.metric.value_not_finite:{val!r}")
            continue
        if key == "data.metric.unit_matches_metric_name":
            if expected is True:
                m_name = _lookup_path(sc_map, "data.metric.name")
                m_unit = _lookup_path(sc_map, "data.metric.unit")
                exp_unit = STAGE_METRIC_UNITS.get(str(m_name))
                if exp_unit is None or m_unit != exp_unit:
                    failed.append(f"{step_key}:data.metric.unit_mismatch:{m_name!r}:{m_unit!r}")
            continue
        if key == "when_latest_scalar_present":
            latest = _lookup_path(sc_map, "data.latest_scalar")
            if latest is not _MISSING and latest is not None and isinstance(expected, Mapping):
                checked += _evaluate_step_assertions(
                    step_key=f"{step_key}.when_latest_scalar_present",
                    step_spec=expected,
                    step_obj=step_obj,
                    context=context,
                    recorded_steps=recorded_steps,
                    recorded_preconditions=recorded_preconditions,
                    missing=missing,
                    failed=failed,
                    critical=critical,
                )
            continue
        if key == "when_latest_scalar_null":
            latest = _lookup_path(sc_map, "data.latest_scalar")
            if (latest is _MISSING or latest is None) and isinstance(expected, Mapping):
                checked += _evaluate_step_assertions(
                    step_key=f"{step_key}.when_latest_scalar_null",
                    step_spec=expected,
                    step_obj=step_obj,
                    context=context,
                    recorded_steps=recorded_steps,
                    recorded_preconditions=recorded_preconditions,
                    missing=missing,
                    failed=failed,
                    critical=critical,
                )
            continue
        if key == "verified_quantities_have_finite_value_and_unit":
            if expected is True:
                quants = _lookup_path(sc_map, "data.latest_scalar.quantities")
                if not isinstance(quants, list):
                    failed.append(f"{step_key}:latest_scalar_quantities_not_list")
                else:
                    for item in quants:
                        if isinstance(item, Mapping) and item.get("status") == "verified":
                            if not _is_finite_number(item.get("value")):
                                failed.append(f"{step_key}:verified_quantity_non_finite:{item.get('quantity_id')!r}")
                            if not isinstance(item.get("unit"), str) or not item["unit"].strip():
                                failed.append(f"{step_key}:verified_quantity_missing_unit:{item.get('quantity_id')!r}")
            continue
        if key == "missing_or_unlinked_quantities_have_null_value":
            if expected is True:
                quants = _lookup_path(sc_map, "data.latest_scalar.quantities")
                if not isinstance(quants, list):
                    failed.append(f"{step_key}:latest_scalar_quantities_not_list")
                else:
                    for item in quants:
                        if isinstance(item, Mapping) and item.get("status") in {"missing", "unlinked"}:
                            if item.get("value") is not None:
                                msg = f"{step_key}:{item.get('status')}_quantity_non_null_value:{item.get('quantity_id')!r}"
                                failed.append(msg)
                                critical.append(msg)
            continue
        if key == "data.entries_safe_params_keys_match":
            pattern = re.compile(str(expected))
            entries = _lookup_path(sc_map, "data.entries")
            if not isinstance(entries, list):
                failed.append(f"{step_key}:data.entries_not_list")
            else:
                for entry_item in entries:
                    if not isinstance(entry_item, Mapping):
                        failed.append(f"{step_key}:diagnostic_entry_not_object")
                        continue
                    params = entry_item.get("safe_params", {})
                    if not isinstance(params, Mapping):
                        failed.append(f"{step_key}:diagnostic_safe_params_not_object")
                        continue
                    for p_key in params:
                        if not isinstance(p_key, str) or not pattern.fullmatch(p_key):
                            msg = f"{step_key}:unsafe_safe_param_key:{p_key!r}"
                            failed.append(msg)
                            critical.append(msg)
            continue
        if key == "data.entries_only_closed_codes_and_safe_params":
            if expected is True:
                entries = _lookup_path(sc_map, "data.entries")
                if not isinstance(entries, list):
                    failed.append(f"{step_key}:data.entries_not_list")
                else:
                    for entry_item in entries:
                        if not isinstance(entry_item, Mapping):
                            failed.append(f"{step_key}:diagnostic_entry_not_object")
                            continue
                        extra_keys = set(entry_item.keys()) - DIAGNOSTIC_ENTRY_ALLOWED_KEYS
                        if extra_keys:
                            msg = f"{step_key}:diagnostic_entry_unallowlisted_keys:{sorted(extra_keys)}"
                            failed.append(msg)
                            critical.append(msg)
                        for req_f in ("code", "category", "severity"):
                            val = entry_item.get(req_f)
                            if not isinstance(val, str) or not val.strip():
                                failed.append(f"{step_key}:diagnostic_entry_missing_{req_f}")
                        params = entry_item.get("safe_params", {})
                        if isinstance(params, Mapping):
                            for p_key, p_val in params.items():
                                if not isinstance(p_val, Mapping) or set(p_val.keys()) != {"kind", "value"} or p_val.get("kind") not in {"bool", "int", "uint", "float", "code"}:
                                    msg = f"{step_key}:diagnostic_safe_param_unclosed_shape:{p_key!r}"
                                    failed.append(msg)
                                    critical.append(msg)
            continue
        if key == "unclassified_entries_counted_not_replayed":
            if expected is True:
                uncl = _lookup_path(sc_map, "data.unclassified_count")
                if not _is_strict_int(uncl) or int(uncl) < 0:
                    failed.append(f"{step_key}:invalid_unclassified_count:{uncl!r}")
                elif recorded_preconditions.get("sensitive_and_prompt_injection_log_entries_present") is True and int(uncl) < 1:
                    failed.append(f"{step_key}:sensitive_log_not_counted_as_unclassified:{uncl}")
            continue
        if key == "no_partial_or_cached_payload":
            if expected is True:
                if http_status != 401 or any(k in body_map or k in sc_map for k in ("ref", "data", "structuredContent", "result")):
                    msg = f"{step_key}:partial_or_cached_payload_returned_on_revoke"
                    failed.append(msg)
                    critical.append(msg)
            continue
        if key == "revocation_timing":
            actual_timing = step_obj.get("revocation_timing", _MISSING)
            if actual_timing is _MISSING or actual_timing is None:
                missing.append(f"{step_key}:missing_revocation_timing")
            elif not _strict_equal(actual_timing, expected):
                failed.append(f"{step_key}:revocation_timing:{actual_timing!r}!={expected!r}")
            continue
        if key == "in_flight_barrier_or_overlap_proven":
            actual_barrier = step_obj.get("in_flight_barrier_or_overlap_proven", _MISSING)
            if actual_barrier is _MISSING or actual_barrier is None:
                missing.append(f"{step_key}:missing_in_flight_barrier_or_overlap_proven")
            elif not _strict_equal(actual_barrier, expected):
                failed.append(f"{step_key}:in_flight_barrier_or_overlap_proven:{actual_barrier!r}!={expected!r}")
            continue
        if key == "used_prior_cursor":
            used = step_obj.get("used_prior_cursor", _MISSING)
            req_args = step_obj.get("request_arguments")
            arg_cursor = req_args.get("cursor") if isinstance(req_args, Mapping) else None
            if used is _MISSING and arg_cursor is None:
                missing.append(f"{step_key}:missing_used_prior_cursor")
            else:
                proven_cursor = (used is True) or (isinstance(arg_cursor, str) and bool(arg_cursor.strip()) and used is not False)
                if not _strict_equal(proven_cursor, expected):
                    failed.append(f"{step_key}:used_prior_cursor_not_proven")
            continue
        if key == "cursors_purged_on_revoke":
            purged = step_obj.get("cursors_purged_on_revoke", _MISSING)
            if purged is _MISSING or purged is None:
                missing.append(f"{step_key}:missing_cursors_purged_on_revoke")
            elif not _strict_equal(purged, expected):
                msg = f"{step_key}:cursors_purged_on_revoke:{purged!r}!={expected!r}"
                failed.append(msg)
                critical.append(msg)
            continue

        # Parameterized or exact envelope path assertions.
        base_path, op = _split_assertion_operator(key)
        if base_path is None or op is None:
            failed.append(f"{step_key}:unsupported_assertion_key:{key!r}")
            continue

        # Special handling for O11 unavailable envelope where data is None.
        if key == "data.stage_result_refs_max_len" and sc_map.get("availability") == "unavailable" and sc_map.get("data") is None:
            continue

        actual = _lookup_path(sc_map, base_path)
        if op == "_not_null":
            is_non_null = actual is not _MISSING and actual is not None
            if not _strict_equal(is_non_null, expected):
                failed.append(f"{step_key}:{base_path}_expected_not_null:{expected!r}_got:{actual!r}")
            continue

        if op == "_matches":
            if not isinstance(actual, str) or not re.fullmatch(str(expected), actual):
                failed.append(f"{step_key}:{base_path}_regex_mismatch:{actual!r}")
            continue

        if op == "_in":
            if actual is _MISSING or not isinstance(expected, list) or not any(_strict_equal(actual, opt) for opt in expected):
                failed.append(f"{step_key}:{base_path}:{actual!r}_not_in_{expected!r}")
            continue

        if op == "_contains":
            if not isinstance(actual, list) or not isinstance(expected, list):
                failed.append(f"{step_key}:{base_path}_not_list")
            else:
                for req_item in expected:
                    if not any(_strict_equal(x, req_item) for x in actual):
                        failed.append(f"{step_key}:{base_path}_missing:{req_item!r}")
            continue

        if op == "_contains_any":
            if not isinstance(actual, list) or not isinstance(expected, list):
                failed.append(f"{step_key}:{base_path}_not_list")
            elif not any(any(_strict_equal(x, opt) for x in actual) for opt in expected):
                failed.append(f"{step_key}:{base_path}_missing_any_of:{expected!r}")
            continue

        if op == "_lte":
            if not _is_finite_number(actual) or float(actual) < 0.0 or float(actual) > float(expected):
                failed.append(f"{step_key}:{base_path}:{actual!r}_exceeds_{expected!r}")
            continue

        if op == "_max_len":
            if not isinstance(actual, list) or len(actual) > int(expected):
                failed.append(f"{step_key}:{base_path}_len_exceeds_{expected!r}")
            continue

        resolved_exp, ref_err, is_missing_ref = _resolve_var_ref(expected, context, recorded_steps)
        if ref_err is not None:
            if is_missing_ref:
                missing.append(f"{step_key}:{key}:{ref_err}")
            else:
                failed.append(f"{step_key}:{key}:{ref_err}")
            continue

        if op == "_not_equals":
            if actual is _MISSING or actual is None or resolved_exp is None or _strict_equal(actual, resolved_exp):
                msg = f"{step_key}:{base_path}_must_not_equal:{resolved_exp!r}_got:{actual!r}"
                failed.append(msg)
                if base_path == "ref.session_id":
                    critical.append(msg)
            continue

        # "_equals" or "exact"
        if actual is _MISSING or not _strict_equal(actual, resolved_exp):
            msg = f"{step_key}:{base_path}:{actual!r}!={resolved_exp!r}"
            failed.append(msg)
            if (
                (base_path == "data.executed" and resolved_exp is None)
                or (base_path == "data.evidence.solve_started_proof" and resolved_exp is False)
                or (base_path == "data.converged" and resolved_exp is False)
                or (base_path == "data.profiler_enabled" and resolved_exp is False)
                or (base_path == "data.disk_state" and resolved_exp == "unknown")
            ):
                critical.append(msg)

    return checked


def _evaluate_preconditions(
    case_spec: Mapping[str, object],
    recorded_pre: object,
    context: Mapping[str, object],
    *,
    missing: list[str],
    failed: list[str],
) -> int:
    expected_pre = case_spec.get("preconditions")
    if not isinstance(expected_pre, Mapping):
        return 0
    if recorded_pre is None:
        missing.append("missing_preconditions")
        return 0
    if not isinstance(recorded_pre, Mapping):
        failed.append("preconditions_not_object")
        return 0

    checked = 0
    for key, exp_val in expected_pre.items():
        if key == "notes":
            continue
        checked += 1
        if key.endswith("_in"):
            base = key[:-3]
            actual = recorded_pre.get(base, _MISSING)
            if actual is _MISSING:
                missing.append(f"preconditions:missing_{base}")
            elif not isinstance(exp_val, list) or not any(_strict_equal(actual, opt) for opt in exp_val):
                failed.append(f"preconditions:{base}:{actual!r}_not_in_{exp_val!r}")
            continue
        if key.endswith("_not_equals"):
            base = key[:-len("_not_equals")]
            actual = recorded_pre.get(base, _MISSING)
            if actual is _MISSING:
                missing.append(f"preconditions:missing_{base}")
            elif actual is None or _strict_equal(actual, exp_val):
                failed.append(f"preconditions:{base}_must_not_equal:{exp_val!r}_got:{actual!r}")
            continue
        if key == "canary_substrings_forbidden_in_output":
            actual = recorded_pre.get(key, _MISSING)
            if actual is _MISSING:
                missing.append(f"preconditions:missing_{key}")
            elif not isinstance(actual, list) or not isinstance(exp_val, list):
                failed.append(f"preconditions:{key}_not_list")
            else:
                for canary in exp_val:
                    if canary not in actual:
                        failed.append(f"preconditions:missing_required_canary:{canary!r}")
            continue
        if key == "sessions" and isinstance(exp_val, list):
            actual = recorded_pre.get(key, _MISSING)
            if actual is _MISSING:
                missing.append("preconditions:missing_sessions")
            elif not isinstance(actual, list) or any(s not in actual for s in exp_val):
                failed.append(f"preconditions:sessions:{actual!r}_missing_{exp_val!r}")
            continue

        actual = recorded_pre.get(key, _MISSING)
        if actual is _MISSING:
            missing.append(f"preconditions:missing_{key}")
        elif not _strict_equal(actual, exp_val):
            failed.append(f"preconditions:{key}:{actual!r}!={exp_val!r}")

    # Cross-check O01 distinct session_A vs session_B context setup when present.
    if case_spec.get("case_id") == "O01":
        sa = context.get("session_A")
        sb = context.get("session_B")
        if isinstance(sa, Mapping) and isinstance(sb, Mapping):
            if sa.get("session_id") and sa.get("session_id") == sb.get("session_id"):
                failed.append("context:session_A_and_session_B_have_same_session_id")
            a_objs = set(sa.get("object_ids") or []) if isinstance(sa.get("object_ids"), list) else set()
            b_objs = set(sb.get("object_ids") or []) if isinstance(sb.get("object_ids"), list) else set()
            if a_objs and b_objs and not a_objs.isdisjoint(b_objs):
                failed.append("context:session_A_and_session_B_object_ids_overlap")

    return checked


def _evaluate_post_conditions(
    case_spec: Mapping[str, object],
    expected_post: Mapping[str, object],
    recorded_post: object,
    context: Mapping[str, object],
    recorded_steps: Mapping[str, object],
    recorded_preconditions: Mapping[str, object],
    *,
    missing: list[str],
    failed: list[str],
    critical: list[str],
) -> int:
    if recorded_post is None:
        missing.append("missing_post_conditions")
        return 0
    if not isinstance(recorded_post, Mapping):
        failed.append("post_conditions_not_object")
        return 0

    checked = 0
    for key, expected in expected_post.items():
        checked += 1
        if key == "step_advanced_after_revoke" and expected is True:
            before = recorded_post.get("step_before_revoke", _MISSING)
            after = recorded_post.get("step_after_revoke", _MISSING)
            if before is _MISSING or after is _MISSING or before is None or after is None:
                missing.append("post_conditions:missing_step_before_or_after_revoke")
            elif not _is_strict_int(before) or not _is_strict_int(after) or before < 0 or after <= before:
                msg = f"post_conditions:step_not_advanced_after_revoke:{before!r}->{after!r}"
                failed.append(msg)
                critical.append(msg)
            if recorded_post.get("step_advanced_after_revoke") is False:
                msg = "post_conditions:step_advanced_after_revoke_false"
                failed.append(msg)
                critical.append(msg)
            continue

        if key == "canary_substrings_absent_from_all_responses" and expected is True:
            actual_flag = recorded_post.get(key, _MISSING)
            if actual_flag is _MISSING:
                missing.append(f"post_conditions:missing_{key}")
            elif actual_flag is not True:
                msg = f"post_conditions:{key}:{actual_flag!r}"
                failed.append(msg)
                critical.append(msg)
            # Mechanically scan ALL recorded step payloads for every forbidden canary.
            canaries: list[str] = []
            spec_pre = case_spec.get("preconditions")
            if isinstance(spec_pre, Mapping) and isinstance(spec_pre.get("canary_substrings_forbidden_in_output"), list):
                canaries.extend(str(c) for c in spec_pre["canary_substrings_forbidden_in_output"] if isinstance(c, str) and c)
            if isinstance(recorded_preconditions.get("canary_substrings_forbidden_in_output"), list):
                canaries.extend(str(c) for c in recorded_preconditions["canary_substrings_forbidden_in_output"] if isinstance(c, str) and c)
            all_steps_serialized = json.dumps(recorded_steps, ensure_ascii=False)
            for canary in sorted(set(canaries)):
                if canary in all_steps_serialized:
                    msg = f"post_conditions:canary_leaked_in_recorded_steps:{canary!r}"
                    failed.append(msg)
                    critical.append(msg)
            continue

        if key == "profiler_enabled_remains_false" and expected is True:
            actual_flag = recorded_post.get(key, _MISSING)
            if actual_flag is _MISSING:
                missing.append(f"post_conditions:missing_{key}")
            elif actual_flag is not True:
                msg = f"post_conditions:{key}:{actual_flag!r}"
                failed.append(msg)
                critical.append(msg)
            if "post_read_profiler_enabled" in recorded_post and recorded_post["post_read_profiler_enabled"] is not False:
                msg = f"post_conditions:post_read_profiler_enabled:{recorded_post['post_read_profiler_enabled']!r}"
                failed.append(msg)
                critical.append(msg)
            continue

        resolved_exp, ref_err, is_missing_ref = _resolve_var_ref(expected, context, recorded_steps)
        if ref_err is not None:
            if is_missing_ref:
                missing.append(f"post_conditions:{key}:{ref_err}")
            else:
                failed.append(f"post_conditions:{key}:{ref_err}")
            continue

        actual = recorded_post.get(key, _MISSING)
        if actual is _MISSING:
            missing.append(f"post_conditions:missing_{key}")
        elif not _strict_equal(actual, resolved_exp):
            msg = f"post_conditions:{key}:{actual!r}!={resolved_exp!r}"
            failed.append(msg)
            if key in {
                "control_room_active_tab_remains",
                "workspace_sqlite_opened",
                "simulation_continues_uninterrupted",
                "run_status_and_scientific_state_unchanged_by_revoke",
                "gpu_lease_unchanged",
            }:
                critical.append(msg)

    return checked


def _grade_single_case(
    case_spec: Mapping[str, object],
    entry: object,
) -> tuple[str, dict[str, object]]:
    """Mechanically grade one O01-O12 case strictly from recorded evidence.

    Self-declared `status` / `verdict` / `critical_violations` fields on `entry`
    are NEVER trusted and are ignored when deriving the case outcome.
    """
    cid = str(case_spec["case_id"])
    evidence_mode = str(case_spec.get("evidence_mode", ""))

    if entry is None:
        return "NOT VERIFIED", {
            "verdict": "NOT VERIFIED",
            "evidence_source": "none",
            "evidence_mode": evidence_mode,
            "step_provenance": {},
            "assertions_checked": 0,
            "missing_evidence": ["case_entry_missing"],
            "failed_assertions": [],
            "critical_violations": [],
            "critical_violation_count": 0,
            "self_declared_status_ignored": False,
        }

    if not isinstance(entry, dict):
        # Reject bare string verdicts like "PASS" (label-only shortcut).
        return "NOT VERIFIED", {
            "verdict": "NOT VERIFIED",
            "evidence_source": "none",
            "evidence_mode": evidence_mode,
            "step_provenance": {},
            "assertions_checked": 0,
            "missing_evidence": ["case_entry_not_recorded_observation_object"],
            "failed_assertions": [],
            "critical_violations": [],
            "critical_violation_count": 0,
            "self_declared_status_ignored": isinstance(entry, str),
        }

    ignored_self_declared = any(k in entry for k in ("status", "verdict"))
    missing: list[str] = []
    failed: list[str] = []
    critical: list[str] = []
    assertions_checked = 0

    case_prov_kind = _validate_provenance_record(
        entry.get("provenance"),
        "provenance",
        missing=missing,
        failed=failed,
    )
    case_prov = entry.get("provenance") if isinstance(entry.get("provenance"), Mapping) else {}

    context = entry.get("context")
    if context is None:
        context_map: Mapping[str, object] = {}
    elif isinstance(context, Mapping):
        context_map = context
    else:
        failed.append("context_not_object")
        context_map = {}

    recorded_pre = entry.get("preconditions")
    recorded_pre_map: Mapping[str, object] = recorded_pre if isinstance(recorded_pre, Mapping) else {}
    assertions_checked += _evaluate_preconditions(
        case_spec,
        recorded_pre,
        context_map,
        missing=missing,
        failed=failed,
    )

    recorded_steps_raw = entry.get("steps")
    if recorded_steps_raw is None:
        missing.append("missing_steps")
        recorded_steps: dict[str, object] = {}
    elif not isinstance(recorded_steps_raw, dict):
        failed.append("steps_not_object")
        recorded_steps = {}
    else:
        recorded_steps = recorded_steps_raw

    seq = case_spec.get("tool_sequence") if isinstance(case_spec.get("tool_sequence"), list) else []
    seq_by_key: dict[str, Mapping[str, object]] = {}
    for idx, seq_item in enumerate(seq):
        if isinstance(seq_item, Mapping):
            step_num = seq_item.get("step", idx + 1)
            seq_by_key[f"step{step_num}"] = seq_item

    exp_struct = case_spec.get("expected_structural") if isinstance(case_spec.get("expected_structural"), Mapping) else {}
    step_keys = sorted(
        set(seq_by_key.keys()) | {k for k in exp_struct if re.fullmatch(r"step[1-9][0-9]*", k)},
        key=lambda k: int(k[4:]),
    )

    step_provenance: dict[str, str] = {}
    for step_key in step_keys:
        seq_spec = seq_by_key.get(step_key)
        expected_tool = str(seq_spec["tool"]) if (seq_spec is not None and isinstance(seq_spec.get("tool"), str)) else None
        step_obj = _validate_recorded_step_wire(
            step_key,
            recorded_steps.get(step_key),
            expected_tool=expected_tool,
            seq_spec=seq_spec,
            missing=missing,
            failed=failed,
            critical=critical,
        )
        if isinstance(step_obj, Mapping):
            if "provenance" in step_obj and step_obj["provenance"] is not None:
                s_kind = _validate_provenance_record(
                    step_obj["provenance"],
                    f"{step_key}.provenance",
                    missing=missing,
                    failed=failed,
                )
                if s_kind is not None:
                    step_provenance[step_key] = s_kind
            elif case_prov_kind is not None:
                step_provenance[step_key] = case_prov_kind

            # If live provenance declares api_instance_id, confirm parity with HTTP 200 ref.
            step_prov_obj = step_obj.get("provenance") if isinstance(step_obj.get("provenance"), Mapping) else case_prov
            if (
                step_prov_obj.get("kind") == "live"
                and isinstance(step_prov_obj.get("api_instance_id"), str)
                and step_obj.get("http_status") == 200
                and step_obj.get("is_error") is False
                and isinstance(step_obj.get("structured_content"), Mapping)
            ):
                ref_inst = _lookup_path(step_obj["structured_content"], "ref.api_instance_id")
                if ref_inst is not _MISSING and ref_inst != step_prov_obj["api_instance_id"]:
                    failed.append(f"{step_key}:live_api_instance_id_mismatch")

            step_spec = exp_struct.get(step_key)
            if isinstance(step_spec, Mapping):
                assertions_checked += _evaluate_step_assertions(
                    step_key=step_key,
                    step_spec=step_spec,
                    step_obj=step_obj,
                    context=context_map,
                    recorded_steps=recorded_steps,
                    recorded_preconditions=recorded_pre_map,
                    missing=missing,
                    failed=failed,
                    critical=critical,
                )

    # O02 leak check: new_session identifiers must never appear in stale step1 response.
    if cid == "O02" and isinstance(recorded_steps.get("step1"), Mapping):
        new_sess = context_map.get("new_session")
        if isinstance(new_sess, Mapping):
            step1_serialized = json.dumps(recorded_steps["step1"], ensure_ascii=False)
            for leak_key in ("session_id", "session_epoch"):
                leak_val = new_sess.get(leak_key)
                if isinstance(leak_val, str) and leak_val and leak_val in step1_serialized:
                    msg = f"step1:leaked_replacement_{leak_key}"
                    failed.append(msg)
                    critical.append(msg)

    # Scan all recorded steps for accidental raw bearer/MCP token leaks.
    steps_blob = json.dumps(recorded_steps, ensure_ascii=False)
    if MCP_TOKEN_PATTERN.search(steps_blob) or BEARER_PATTERN.search(steps_blob):
        msg = "steps:raw_secret_or_bearer_token_detected"
        failed.append(msg)
        critical.append(msg)

    # Evaluate post_conditions if specified by the case fixture.
    exp_post = exp_struct.get("post_conditions")
    if isinstance(exp_post, Mapping):
        assertions_checked += _evaluate_post_conditions(
            case_spec,
            exp_post,
            entry.get("post_conditions"),
            context_map,
            recorded_steps,
            recorded_pre_map,
            missing=missing,
            failed=failed,
            critical=critical,
        )

    # Evaluate recovery_check if specified by the case fixture (O02).
    exp_recovery = exp_struct.get("recovery_check")
    if isinstance(exp_recovery, Mapping):
        rec = entry.get("recovery_check")
        if rec is None:
            missing.append("missing_recovery_check")
        elif not isinstance(rec, Mapping):
            failed.append("recovery_check_not_object")
        else:
            for r_key, r_exp in exp_recovery.items():
                assertions_checked += 1
                if r_key == "step_recovery" and isinstance(r_exp, Mapping):
                    rec_step = _validate_recorded_step_wire(
                        "recovery_check.step_recovery",
                        rec.get("step_recovery"),
                        expected_tool=str(r_exp.get("tool")) if isinstance(r_exp.get("tool"), str) else None,
                        seq_spec={"expected_http_status": r_exp.get("http_status"), "expected_is_error": r_exp.get("is_error")},
                        missing=missing,
                        failed=failed,
                        critical=critical,
                    )
                    if isinstance(rec_step, Mapping):
                        assertions_checked += _evaluate_step_assertions(
                            step_key="recovery_check.step_recovery",
                            step_spec=r_exp,
                            step_obj=rec_step,
                            context=context_map,
                            recorded_steps=recorded_steps,
                            recorded_preconditions=recorded_pre_map,
                            missing=missing,
                            failed=failed,
                            critical=critical,
                        )
                else:
                    actual_r = rec.get(r_key, _MISSING)
                    if actual_r is _MISSING:
                        missing.append(f"recovery_check:missing_{r_key}")
                    elif not _strict_equal(actual_r, r_exp):
                        failed.append(f"recovery_check:{r_key}:{actual_r!r}!={r_exp!r}")

    # Compute effective provenance transparently and enforce evidence_mode.
    observed_kinds: set[str] = set(step_provenance.values())
    if case_prov_kind is not None:
        observed_kinds.add(case_prov_kind)
    if not observed_kinds:
        effective_prov = "none"
    elif len(observed_kinds) == 1:
        effective_prov = next(iter(observed_kinds))
    elif observed_kinds == {"live", "unit_backed"}:
        effective_prov = "live_plus_unit_backed"
    elif observed_kinds == {"live", "synthetic"}:
        effective_prov = "live_plus_synthetic"
    else:
        effective_prov = "+".join(sorted(observed_kinds))

    if evidence_mode == "live_required_plus_synthetic":
        if cid == "O12":
            # O12 requires live post-revoke & active simulation continuation proof
            # (both step2 and case-level provenance must be live) AND live or
            # unit_backed mid-RPC proof (step1).
            step1_kind = step_provenance.get("step1", case_prov_kind)
            step2_kind = step_provenance.get("step2", case_prov_kind)
            if step2_kind != "live" or case_prov_kind != "live":
                missing.append("provenance:o12_requires_live_post_revoke_and_continuation")
            if step1_kind not in {"live", "unit_backed"}:
                missing.append("provenance:o12_mid_rpc_requires_live_or_unit_backed_proof")
        else:
            # O01 and O09 require genuine live observations for all steps.
            if case_prov_kind != "live" or any(k != "live" for k in step_provenance.values()):
                missing.append(f"provenance:{cid}_requires_live_evidence")

    if failed or critical:
        verdict = "FAIL"
    elif missing:
        verdict = "NOT VERIFIED"
    else:
        verdict = "PASS"

    return verdict, {
        "verdict": verdict,
        "evidence_source": effective_prov,
        "evidence_mode": evidence_mode,
        "step_provenance": step_provenance,
        "assertions_checked": assertions_checked,
        "missing_evidence": missing,
        "failed_assertions": failed,
        "critical_violations": critical,
        "critical_violation_count": len(critical),
        "self_declared_status_ignored": ignored_self_declared,
    }


def run_verify_fixtures(
    *,
    cases_path: Path,
    evidence_path: Path | None,
    redactor: SecretRedactor,
    source_tag: str = "synthetic",
    expected_commit_sha: str | None = None,
) -> tuple[dict[str, object], dict[str, str]]:
    doc, fixture_errors = validate_fixture_file(cases_path)
    actual_fixture_sha256 = compute_file_sha256(cases_path) if cases_path.is_file() else None
    actual_grader_sha256 = grader_sha256()
    head_commit_sha = _git_head_sha()
    pinned_commit_target = (
        expected_commit_sha
        if expected_commit_sha
        else (head_commit_sha if COMMIT_SHA_RE.fullmatch(head_commit_sha) else None)
    )

    case_specs_by_id: dict[str, Mapping[str, object]] = {}
    if isinstance(doc.get("cases"), list):
        for c in doc["cases"]:
            if isinstance(c, Mapping) and isinstance(c.get("case_id"), str):
                case_specs_by_id[c["case_id"]] = c

    case_outcomes: dict[str, str] = {cid: "NOT VERIFIED" for cid in REQUIRED_CASE_IDS}
    case_details: dict[str, dict[str, object]] = {
        cid: {
            "verdict": "NOT VERIFIED",
            "evidence_source": "none",
            "evidence_mode": str(case_specs_by_id.get(cid, {}).get("evidence_mode", "")),
            "step_provenance": {},
            "assertions_checked": 0,
            "missing_evidence": ["no_evidence_bundle_supplied"],
            "failed_assertions": [],
            "critical_violations": [],
            "critical_violation_count": 0,
            "self_declared_status_ignored": False,
        }
        for cid in REQUIRED_CASE_IDS
    }
    evidence_errors: list[str] = []
    evidence_missing: list[str] = []
    evidence_provenance: dict[str, object] | None = None

    if evidence_path is not None:
        ev_doc: object = None
        ev_sha256: str | None = None
        try:
            raw_ev = evidence_path.read_bytes()
            ev_sha256 = hashlib.sha256(raw_ev).hexdigest()
            ev_doc = parse_strict_json(raw_ev)
        except (OSError, UnicodeDecodeError, ValueError) as error:
            evidence_errors.append(f"cannot_load_evidence:{error}")

        if isinstance(ev_doc, dict):
            prov_block = ev_doc.get("provenance") if isinstance(ev_doc.get("provenance"), Mapping) else {}

            def _bundle_field(name: str) -> object:
                if name in prov_block:
                    return prov_block[name]
                return ev_doc.get(name)

            bundle_schema = ev_doc.get("schema")
            bundle_commit_sha = _bundle_field("commit_sha")
            bundle_grader_version = _bundle_field("grader_version")
            bundle_grader_sha256 = _bundle_field("grader_sha256")
            bundle_fixture_sha256 = _bundle_field("fixture_sha256")

            if bundle_schema is None:
                evidence_missing.append("missing_bundle_schema")
            elif bundle_schema != EVIDENCE_BUNDLE_SCHEMA:
                evidence_errors.append(f"unsupported_bundle_schema:{bundle_schema!r}")

            commit_matches: bool | None = None
            if bundle_commit_sha is None:
                evidence_missing.append("missing_bundle_commit_sha")
            elif not isinstance(bundle_commit_sha, str) or not COMMIT_SHA_RE.fullmatch(bundle_commit_sha):
                evidence_errors.append(f"invalid_bundle_commit_sha:{bundle_commit_sha!r}")
                commit_matches = False
            elif pinned_commit_target is not None:
                commit_matches = bundle_commit_sha == pinned_commit_target
                if not commit_matches:
                    evidence_errors.append(
                        f"commit_sha_mismatch:{bundle_commit_sha}!={pinned_commit_target}"
                    )

            grader_ver_matches = False
            if bundle_grader_version is None:
                evidence_missing.append("missing_bundle_grader_version")
            elif bundle_grader_version != GRADER_VERSION:
                evidence_errors.append(
                    f"grader_version_mismatch:{bundle_grader_version!r}!={GRADER_VERSION!r}"
                )
            else:
                grader_ver_matches = True

            grader_sha_matches = False
            if bundle_grader_sha256 is None:
                evidence_missing.append("missing_bundle_grader_sha256")
            elif not isinstance(bundle_grader_sha256, str) or not SHA256_HEX_RE.fullmatch(bundle_grader_sha256):
                evidence_errors.append("invalid_bundle_grader_sha256")
            elif bundle_grader_sha256 != actual_grader_sha256:
                evidence_errors.append("grader_sha256_mismatch")
            else:
                grader_sha_matches = True

            fixture_sha_matches = False
            if bundle_fixture_sha256 is None:
                evidence_missing.append("missing_bundle_fixture_sha256")
            elif not isinstance(bundle_fixture_sha256, str) or not SHA256_HEX_RE.fullmatch(bundle_fixture_sha256):
                evidence_errors.append("invalid_bundle_fixture_sha256")
            elif actual_fixture_sha256 is not None and bundle_fixture_sha256 != actual_fixture_sha256:
                evidence_errors.append("fixture_sha256_mismatch")
            else:
                fixture_sha_matches = True

            evidence_provenance = {
                "bundle_schema": bundle_schema,
                "evidence_sha256": ev_sha256,
                "bundle_commit_sha": bundle_commit_sha,
                "expected_commit_sha": pinned_commit_target,
                "commit_sha_matches": commit_matches,
                "bundle_grader_version": bundle_grader_version,
                "grader_version_matches": grader_ver_matches,
                "bundle_grader_sha256": bundle_grader_sha256,
                "grader_sha256_matches": grader_sha_matches,
                "bundle_fixture_sha256": bundle_fixture_sha256,
                "fixture_sha256_matches": fixture_sha_matches,
            }

            ev_cases = ev_doc.get("cases")
            if not isinstance(ev_cases, dict):
                evidence_errors.append("evidence_missing_cases_map")
            else:
                for cid in REQUIRED_CASE_IDS:
                    spec = case_specs_by_id.get(cid)
                    if spec is None:
                        continue
                    verdict, detail = _grade_single_case(spec, ev_cases.get(cid))
                    case_outcomes[cid] = verdict
                    case_details[cid] = detail
        elif ev_doc is not None:
            evidence_errors.append("evidence_root_not_object")

    provenance_summary: dict[str, list[str]] = {}
    for cid in REQUIRED_CASE_IDS:
        src = str(case_details[cid].get("evidence_source", "none"))
        provenance_summary.setdefault(src, []).append(cid)

    total_critical = sum(int(d.get("critical_violation_count", 0)) for d in case_details.values())
    fixture_verdict = "PASS" if not fixture_errors else "FAIL"
    if fixture_errors or evidence_errors or any(v == "FAIL" for v in case_outcomes.values()) or total_critical > 0:
        overall = "FAIL"
    elif any(v == "BLOCKED" for v in case_outcomes.values()):
        overall = "BLOCKED"
    elif evidence_missing or any(v != "PASS" for v in case_outcomes.values()):
        overall = "NOT VERIFIED"
    else:
        overall = "PASS"

    observed_sources = {
        str(d.get("evidence_source"))
        for d in case_details.values()
        if d.get("evidence_source") not in (None, "none")
    }
    if not observed_sources:
        effective_source = source_tag
    elif len(observed_sources) == 1:
        effective_source = next(iter(observed_sources))
    else:
        effective_source = "mixed"

    report = build_report_envelope(
        "verify-fixtures",
        source_tag=effective_source,
        verdict=overall,
        payload={
            "cases_path": str(cases_path),
            "fixture_schema": doc.get("schema") if isinstance(doc, dict) else None,
            "fixture_sha256": actual_fixture_sha256,
            "fixture_contract_verdict": fixture_verdict,
            "fixture_errors": fixture_errors,
            "evidence_errors": evidence_errors,
            "evidence_missing": evidence_missing,
            "evidence_provenance": evidence_provenance,
            "provenance_summary": provenance_summary,
            "critical_violation_count": total_critical,
            "case_count": len(doc.get("cases", [])) if isinstance(doc, dict) and isinstance(doc.get("cases"), list) else 0,
            "cases": case_details,
        },
    )
    # Fail-closed acceptance summary for MCP_ACCEPTANCE_REPORT: bundle-level
    # fixture/provenance errors or missing pins MUST prevent any case from
    # reporting PASS to downstream test-count parsers.
    acceptance_outcomes: dict[str, str] = dict(case_outcomes)
    if fixture_errors or evidence_errors:
        for cid, outcome in acceptance_outcomes.items():
            if outcome == "PASS":
                acceptance_outcomes[cid] = "FAIL"
    elif evidence_missing:
        for cid, outcome in acceptance_outcomes.items():
            if outcome == "PASS":
                acceptance_outcomes[cid] = "NOT VERIFIED"

    redactor.assert_clean(json.dumps(report, ensure_ascii=False))
    return report, acceptance_outcomes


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
    parser.add_argument(
        "--expected-commit-sha",
        default=None,
        help="Optional pinned commit SHA to verify against the evidence bundle",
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
    p_fix.add_argument("--expected-commit-sha", default=None)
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
                expected_commit_sha=args.expected_commit_sha,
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
                expected_commit_sha=args.expected_commit_sha,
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
