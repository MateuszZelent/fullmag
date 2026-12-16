"""Unit tests for MicroLabPool headless worker orchestration and hard gates."""
from __future__ import annotations

import hashlib
import threading
import time
import uuid
from dataclasses import dataclass, field
from pathlib import Path
from typing import Any, Optional

from urllib.parse import quote

import pytest

from live_api_fake import FakeFullmagApi, RecordedRequest, api_error
from live_session_fake import BASE, FakeLiveSession

import fullmag as fm
from fullmag.live.microlab_pool import (
    ExecutionLaneViolationError,
    MicroLabAuthenticationError,
    MicroLabDisabledError,
    MicroLabPool,
    MicroLabPoolError,
    microlab_pool,
)
from fullmag.live.sweep import SweepError


class AuthFakeWorkerSession(FakeLiveSession):
    """Fake worker session enforcing a per-worker Bearer token and file uploads."""

    def __init__(
        self,
        *,
        expected_token: str,
        session_id: str = "s1",
        resolved_device: str = "gpu",
    ) -> None:
        super().__init__()
        self.expected_token = expected_token
        self.session_id = session_id
        self.resolved_device = resolved_device
        self.transient_502_remaining = 0
        self.uploaded_files: dict[str, bytes] = {}
        self._wrap_routes_with_auth()

    def _check_auth(self, request: RecordedRequest) -> Optional[ tuple[int, Any, dict[str, str]] ]:
        if self.transient_502_remaining > 0:
            self.transient_502_remaining -= 1
            return api_error(502, "bad_gateway", "upstream worker tunnel temporarily unreachable")
        auth = request.headers.get("authorization", "")
        if auth != f"Bearer {self.expected_token}":
            return api_error(401, "unauthorized", "invalid or expired worker tunnel token")
        return None

    def _wrap_routes_with_auth(self) -> None:
        self.api.route(
            "GET",
            f"{BASE}/status",
            lambda _r: (
                200,
                {
                    "session": {
                        "session_id": self.session_id,
                        "session_epoch": f"{self.session_id}@1",
                        "request_scope_epoch": "fake:1",
                        "device": self.resolved_device,
                        "backend": "fdm",
                        "precision": "double",
                    },
                    "execution": {
                        "requested": {"device": "auto", "backend": "fdm", "precision": "double"},
                        "resolved": {
                            "device": self.resolved_device,
                            "backend": "fdm",
                            "precision": "double",
                        },
                    },
                },
                {},
            ),
        )
        self.api.route("POST", f"{BASE}/files/upload", self._upload_files)
        original_routes = dict(self.api.routes)
        for (method, path), handler in original_routes.items():
            def guarded(req: RecordedRequest, _h=handler):
                denied = self._check_auth(req)
                if denied is not None:
                    return denied
                return _h(req)

            self.api.route(method, path, guarded)

    def _current(self, _request: RecordedRequest):
        if not self.session_exists:
            return api_error(404, "not_found", "no current session")
        return 200, {"session_id": self.session_id, "status": self.session_status}, {}

    def _transaction(self, request: RecordedRequest):
        expected_scope = (
            f"session={quote(self.session_id, safe='-_.!~*()')}&"
            f"epoch={quote(f'{self.session_id}@1', safe='-_.!~*()')}&"
            "request_scope_epoch=fake%3A1"
        )
        normalized_headers = dict(request.headers)
        if normalized_headers.get("x-fullmag-session-scope") == expected_scope:
            normalized_headers["x-fullmag-session-scope"] = (
                "session=s1&epoch=s1%401&request_scope_epoch=fake%3A1"
            )
        patched = RecordedRequest(
            method=request.method,
            path=request.path,
            query=request.query,
            headers=normalized_headers,
            body=request.body,
            connection_id=request.connection_id,
        )
        return super()._transaction(patched)

    def _upload_files(self, request: RecordedRequest):
        target_dir, _policy, files = parse_multipart_upload(request)
        uploaded = []
        for filename, content in files:
            rel = f"{target_dir}/{filename}" if target_dir else filename
            self.uploaded_files[rel] = content
            uploaded.append(
                {
                    "relative_path": rel,
                    "absolute_path": f"/tmp/{self.session_id}/{rel}",
                    "name": filename,
                    "size_bytes": len(content),
                    "sha256": hashlib.sha256(content).hexdigest(),
                }
            )
        return (
            201,
            {
                "session_id": self.session_id,
                "session_dir": f"/tmp/{self.session_id}",
                "uploaded": uploaded,
                "session_files_revision": len(self.uploaded_files),
            },
            {},
        )


def parse_multipart_upload(
    request: RecordedRequest,
) -> tuple[str, str, list[tuple[str, bytes]]]:
    """Parse multipart/form-data strictly verifying metadata precedes file parts."""
    content_type = request.headers.get("content-type", "")
    assert "multipart/form-data" in content_type
    boundary = ""
    for segment in content_type.split(";"):
        segment = segment.strip()
        if segment.startswith("boundary="):
            boundary = segment.split("=", 1)[1].strip('"')
    assert boundary, f"missing multipart boundary in {content_type!r}"
    delimiter = f"--{boundary}".encode("ascii")
    raw_parts = request.body.split(delimiter)
    target_dir = ""
    conflict_policy = "fail"
    seen_file = False
    files: list[tuple[str, bytes]] = []
    for raw_part in raw_parts[1:]:
        if raw_part.startswith(b"--"):
            break
        part = raw_part.lstrip(b"\r\n")
        if part.endswith(b"\r\n"):
            part = part[:-2]
        header_blob, body = part.split(b"\r\n\r\n", 1)
        header_text = header_blob.decode("utf-8")
        if 'name="target_dir"' in header_text:
            assert not seen_file, "target_dir must be streamed before file parts"
            target_dir = body.decode("utf-8").strip("/")
        elif 'name="conflict_policy"' in header_text:
            assert not seen_file, "conflict_policy must be streamed before file parts"
            conflict_policy = body.decode("utf-8")
        elif 'name="file"' in header_text:
            seen_file = True
            marker = 'filename="'
            start = header_text.index(marker) + len(marker)
            end = header_text.index('"', start)
            files.append((header_text[start:end], body))
    return target_dir, conflict_policy, files


@dataclass
class FakeTaskRecord:
    task_id: int
    project_id: int
    name: str
    partition: Optional[str]
    request_id: str
    status: str = "PENDING"
    ready: bool = False
    base_url: str = ""
    token: str = ""
    state_reason: Optional[str] = None
    error_summary: Optional[str] = None
    cancelled: bool = False
    connect_calls: int = 0
    ready_after_connects: int = 0


@dataclass
class FakeMicroLabBridge:
    """In-process fake of local Fullmag `/v2/platform/microlab/*` bridge endpoints."""

    enabled: bool = True
    device_login_available: bool = True
    valid_cli_token: str = "ml_cli_valid_token_123456"
    projects: list[dict[str, Any]] = field(
        default_factory=lambda: [{"id": 77, "name": "spinwave-proj"}]
    )
    partitions: Optional[list[str]] = field(
        default_factory=lambda: ["proxima", "proxima-cpu", "standard"]
    )
    api: FakeFullmagApi = field(default_factory=FakeFullmagApi)
    sessions: set[str] = field(default_factory=set)
    tasks: dict[int, FakeTaskRecord] = field(default_factory=dict)
    enqueue_by_request_id: dict[str, int] = field(default_factory=dict)
    enqueue_calls: list[dict[str, Any]] = field(default_factory=list)
    cancel_calls: list[int] = field(default_factory=list)
    fail_next_enqueue_503: int = 0
    catalog_status_override: Optional[int] = None
    on_enqueue: Optional[Any] = None
    _lock: threading.Lock = field(default_factory=threading.Lock)
    _next_task_id: int = 1000

    def __post_init__(self) -> None:
        self.api.route("POST", "/v2/platform/microlab/session", self._create_session)
        self.api.route("GET", "/v2/platform/microlab/session", self._get_session)
        self.api.route("POST", "/v2/platform/microlab/queue", self._queue)

    @property
    def url(self) -> str:
        return self.api.url

    def issue_session_handle(self) -> str:
        handle = str(uuid.uuid4())
        self.sessions.add(handle)
        return handle

    def __enter__(self) -> "FakeMicroLabBridge":
        self.api.start()
        return self

    def __exit__(self, *exc: object) -> None:
        self.api.stop()

    def _require_session(self, request: RecordedRequest) -> Optional[tuple[int, Any, dict[str, str]]]:
        handle = request.headers.get("x-fullmag-microlab-session", "")
        if not handle or handle not in self.sessions:
            return api_error(
                401,
                "microlab_session_required",
                "A valid Fullmag MicroLab session handle is required.",
            )
        return None

    def _create_session(self, request: RecordedRequest):
        body = request.json() or {}
        if body.get("device_login") is True:
            # Mirror `device::loopback_origin_port` in `crates/fullmag-api`.
            origin = request.headers.get("origin", "")
            sec_site = request.headers.get("sec-fetch-site", "")
            if not self.device_login_available or origin != self.url or sec_site != "same-origin":
                return 204, None, {}
            handle = self.issue_session_handle()
            return (
                200,
                {
                    "user_id": 42,
                    "username": "maguser",
                    "expires_at_ms": int((time.time() + 3600) * 1000),
                    "session_handle": handle,
                    "host_token_saved": True,
                },
                {},
            )
        cli_token = body.get("cli_token")
        if isinstance(cli_token, str) and cli_token == self.valid_cli_token:
            handle = self.issue_session_handle()
            return (
                200,
                {
                    "user_id": 42,
                    "username": "maguser",
                    "expires_at_ms": int((time.time() + 3600) * 1000),
                    "session_handle": handle,
                    "host_token_saved": False,
                },
                {},
            )
        return api_error(401, "microlab_cli_token_invalid", "The MicroLab CLI token is invalid.")

    def _get_session(self, request: RecordedRequest):
        denied = self._require_session(request)
        if denied is not None:
            return denied
        return (
            200,
            {
                "user_id": 42,
                "username": "maguser",
                "expires_at_ms": int((time.time() + 3600) * 1000),
                "host_token_saved": True,
            },
            {},
        )

    def _queue(self, request: RecordedRequest):
        denied = self._require_session(request)
        if denied is not None:
            return denied
        body = request.json() or {}
        op = body.get("operation")
        if op == "catalog":
            if self.catalog_status_override is not None:
                return api_error(
                    self.catalog_status_override,
                    "microlab_disabled",
                    "MicroLab integration is disabled.",
                )
            with self._lock:
                workers = [
                    {
                        "id": t.task_id,
                        "name": t.name,
                        "status": t.status,
                        "project_id": t.project_id,
                    }
                    for t in self.tasks.values()
                ]
            payload: dict[str, Any] = {
                "operation": "catalog",
                "projects": self.projects,
                "workers": workers,
                "enabled": self.enabled,
            }
            if self.partitions is not None:
                payload["partitions"] = self.partitions
            return 200, payload, {}

        if op == "enqueue":
            allowed_keys = {
                "operation",
                "project_id",
                "name",
                "mode",
                "scripts",
                "partition",
                "num_cpus",
                "memory_gb",
                "time_limit",
                "request_id",
            }
            unknown = set(body) - allowed_keys
            if unknown:
                return api_error(400, "bad_request", f"unknown enqueue fields: {sorted(unknown)}")
            with self._lock:
                self.enqueue_calls.append(dict(body))
                if self.fail_next_enqueue_503 > 0:
                    self.fail_next_enqueue_503 -= 1
                    return api_error(503, "microlab_queue_error", "MicroLab temporarily unavailable")
                req_id = str(body["request_id"])
                if req_id in self.enqueue_by_request_id:
                    existing_id = self.enqueue_by_request_id[req_id]
                    return 200, {"operation": "enqueue", "ids": [existing_id]}, {}
                self._next_task_id += 1
                task_id = self._next_task_id
                record = FakeTaskRecord(
                    task_id=task_id,
                    project_id=int(body["project_id"]),
                    name=str(body["name"]),
                    partition=body.get("partition"),
                    request_id=req_id,
                )
                if self.on_enqueue is not None:
                    self.on_enqueue(len(self.tasks), record)
                self.tasks[task_id] = record
                self.enqueue_by_request_id[req_id] = task_id
            return 200, {"operation": "enqueue", "ids": [task_id]}, {}

        if op == "connect":
            task_id = int(body["task_id"])
            with self._lock:
                record = self.tasks[task_id]
                record.connect_calls += 1
                if (
                    not record.ready
                    and record.base_url
                    and record.ready_after_connects > 0
                    and record.connect_calls >= record.ready_after_connects
                ):
                    record.ready = True
                    record.status = "RUNNING"
                return (
                    200,
                    {
                        "operation": "connect",
                        "ready": record.ready,
                        "base_url": record.base_url if record.ready else "",
                        "token": record.token if record.ready else "",
                    },
                    {},
                )

        if op == "details":
            task_id = int(body["task_id"])
            with self._lock:
                record = self.tasks[task_id]
                return (
                    200,
                    {
                        "operation": "details",
                        "task_id": task_id,
                        "status": record.status,
                        "state_reason": record.state_reason,
                        "error_summary": record.error_summary,
                    },
                    {},
                )

        if op == "cancel":
            task_id = int(body["task_id"])
            with self._lock:
                self.cancel_calls.append(task_id)
                record = self.tasks[task_id]
                record.cancelled = True
                record.ready = False
                record.status = "CANCELLED"
            return (
                200,
                {"operation": "cancel", "cancelled": True, "status": "CANCELLED"},
                {},
            )

        return api_error(400, "bad_request", f"unsupported operation {op!r}")


def _simple_point(H: float) -> float:
    fm.engine("fdm")
    fm.cell(5e-9, 5e-9, 10e-9)
    layer = fm.geometry(fm.Box(100e-9, 50e-9, 10e-9), name="layer")
    layer.Ms, layer.Aex, layer.alpha = 800e3, 13e-12, 0.5
    layer.m = fm.texture.uniform(1, 0, 0)
    fm.b_ext(H, 0, 0)
    fm.relax(dt=1e-13, max_steps=50)
    return round(H * 10.0, 6)


def test_microlab_pool_fails_closed_when_disabled(monkeypatch) -> None:
    monkeypatch.delenv("FULLMAG_URL", raising=False)
    monkeypatch.delenv("FULLMAG_MICROLAB_SESSION", raising=False)
    with FakeMicroLabBridge(enabled=False, device_login_available=True) as bridge:
        with pytest.raises(MicroLabDisabledError, match="(?i)disabled|opt"):
            with microlab_pool(max_workers=2, local_api_url=bridge.url):
                pass
        assert bridge.enqueue_calls == []

    with FakeMicroLabBridge(enabled=True, catalog_status_override=403) as bridge_403:
        with pytest.raises(MicroLabDisabledError):
            with microlab_pool(max_workers=1, local_api_url=bridge_403.url):
                pass
        assert bridge_403.enqueue_calls == []


def test_microlab_pool_fails_closed_when_signed_out(monkeypatch) -> None:
    monkeypatch.delenv("FULLMAG_URL", raising=False)
    monkeypatch.delenv("FULLMAG_MICROLAB_SESSION", raising=False)
    with FakeMicroLabBridge(enabled=True, device_login_available=False) as bridge:
        with pytest.raises(MicroLabAuthenticationError, match="(?i)sign|session|auth"):
            with microlab_pool(max_workers=2, local_api_url=bridge.url):
                pass
        assert bridge.enqueue_calls == []

        with pytest.raises(MicroLabAuthenticationError):
            with microlab_pool(
                max_workers=1,
                local_api_url=bridge.url,
                session_handle=str(uuid.uuid4()),
            ):
                pass
        assert bridge.enqueue_calls == []


def test_microlab_pool_enforces_gpu_partition_gate(monkeypatch) -> None:
    monkeypatch.delenv("FULLMAG_URL", raising=False)
    # Eager fail-closed before any network activity when CPU partition is paired with forced GPU.
    for cpu_partition in ("proxima-cpu", "standard"):
        with pytest.raises(ExecutionLaneViolationError, match=cpu_partition):
            microlab_pool(max_workers=2, device="gpu", partition=cpu_partition)

    # Fails closed if catalog does not expose 'proxima' GPU partition.
    with FakeMicroLabBridge(
        enabled=True,
        partitions=["proxima-cpu", "standard"],
    ) as bridge_no_gpu:
        with pytest.raises(ExecutionLaneViolationError, match="proxima"):
            with microlab_pool(max_workers=1, device="gpu", local_api_url=bridge_no_gpu.url):
                pass
        assert bridge_no_gpu.enqueue_calls == []


def test_microlab_pool_idempotent_enqueue_and_clean_cancel_teardown(monkeypatch) -> None:
    monkeypatch.delenv("FULLMAG_URL", raising=False)
    monkeypatch.delenv("FULLMAG_MICROLAB_SESSION", raising=False)
    with (
        AuthFakeWorkerSession(expected_token="tok-w1") as w1,
        AuthFakeWorkerSession(expected_token="tok-w2") as w2,
    ):
        workers = [(w1.url, "tok-w1"), (w2.url, "tok-w2")]

        def configure_task(slot: int, record: FakeTaskRecord) -> None:
            record.base_url, record.token = workers[slot]
            record.ready = True
            record.status = "RUNNING"

        with FakeMicroLabBridge(
            fail_next_enqueue_503=1,
            on_enqueue=configure_task,
        ) as bridge:
            with pytest.raises(RuntimeError, match="caller body abort"):
                with microlab_pool(
                    max_workers=2,
                    device="gpu",
                    num_cpus=8,
                    memory_gb=32,
                    time_limit="01:30:00",
                    local_api_url=bridge.url,
                    poll_interval_s=0.02,
                ) as pool:
                    assert len(pool.task_ids) == 2
                    # First enqueue failed with 503 and retried with the EXACT same request_id!
                    assert len(bridge.enqueue_calls) == 3
                    assert bridge.enqueue_calls[0]["request_id"] == bridge.enqueue_calls[1]["request_id"]
                    assert bridge.enqueue_calls[0]["partition"] == "proxima"
                    assert bridge.enqueue_calls[0]["mode"] == "remote-controlled"
                    assert bridge.enqueue_calls[0]["scripts"] == []
                    raise RuntimeError("caller body abort")

            # Clean cancel sent for every allocated worker even on exception exit.
            assert set(bridge.cancel_calls) == set(bridge.tasks.keys())
            assert len(bridge.cancel_calls) == 2


def test_microlab_pool_streams_staggered_workers_and_cancels_pending_on_finish(monkeypatch) -> None:
    monkeypatch.delenv("FULLMAG_URL", raising=False)
    monkeypatch.delenv("FULLMAG_MICROLAB_SESSION", raising=False)
    with (
        AuthFakeWorkerSession(expected_token="tok-fast-1", session_id="s-w1") as w1,
        AuthFakeWorkerSession(expected_token="tok-delayed-2", session_id="s-w2") as w2,
    ):
        def configure_task(slot: int, record: FakeTaskRecord) -> None:
            if slot == 0:
                # Worker 1 is warm immediately.
                record.base_url = w1.url
                record.token = "tok-fast-1"
                record.ready = True
                record.status = "RUNNING"
            elif slot == 1:
                # Worker 2 becomes ready after 2 connect polls (staggered start).
                record.base_url = w2.url
                record.token = "tok-delayed-2"
                record.ready = False
                record.ready_after_connects = 2
            else:
                # Worker 3 stays PENDING in Slurm forever and must NOT block sweep start or exit!
                record.ready = False
                record.status = "PENDING"

        def slow_point(H: float) -> float:
            time.sleep(0.03)
            return _simple_point(H)

        with FakeMicroLabBridge(on_enqueue=configure_task) as bridge:
            fields = [0.01 * i for i in range(1, 9)]
            with fm.microlab_pool(
                max_workers=3,
                project_id=77,
                device="gpu",
                local_api_url=bridge.url,
                poll_interval_s=0.02,
            ) as pool:
                results = fm.sweep(slow_point, pool=pool, H=fields)

            assert [r.value for r in results] == [round(h * 10.0, 6) for h in fields]
            used_urls = {r.group for r in results}
            # Both Worker 1 (immediate) and Worker 2 (staggered) participated; Worker 3 stayed pending.
            assert w1.url in used_urls
            assert w2.url in used_urls
            assert all(r.worker_id is not None for r in results)
            # All 3 allocated Slurm tasks (including still-PENDING task 3) were cancelled on exit.
            assert len(bridge.tasks) == 3
            assert set(bridge.cancel_calls) == set(bridge.tasks.keys())


def test_microlab_pool_refreshes_tunnel_on_502_and_fails_closed_on_slurm_oom(monkeypatch) -> None:
    monkeypatch.delenv("FULLMAG_URL", raising=False)
    monkeypatch.delenv("FULLMAG_MICROLAB_SESSION", raising=False)

    # Part A: transient 502 + rotated worker tunnel token recovers via `connect` refresh.
    with AuthFakeWorkerSession(expected_token="tok-initial", session_id="s-rot") as w1:
        task_holder: list[FakeTaskRecord] = []

        def configure_ok(_slot: int, record: FakeTaskRecord) -> None:
            record.base_url = w1.url
            record.token = "tok-initial"
            record.ready = True
            record.status = "RUNNING"
            task_holder.append(record)

        with FakeMicroLabBridge(on_enqueue=configure_ok) as bridge:
            calls = 0

            def point_with_tunnel_rotation(H: float) -> float:
                nonlocal calls
                calls += 1
                if calls == 2:
                    # Simulate worker tunnel blip + rotated proxy JWT mid-sweep.
                    w1.expected_token = "tok-rotated"
                    task_holder[0].token = "tok-rotated"
                    w1.transient_502_remaining = 2
                return _simple_point(H)

            with microlab_pool(
                max_workers=1,
                local_api_url=bridge.url,
                poll_interval_s=0.01,
            ) as pool:
                results = fm.sweep(
                    point_with_tunnel_rotation,
                    pool=pool,
                    H=[0.01, 0.02, 0.03],
                    max_retries=2,
                    retry_backoff_s=0.01,
                )
            assert [r.ok for r in results] == [True, True, True]
            assert results[1].attempts >= 2

    # Part B: Slurm worker terminates with OUT_OF_MEMORY before/during run -> immediate fail-closed.
    def configure_oom(_slot: int, record: FakeTaskRecord) -> None:
        record.ready = False
        record.status = "OUT_OF_MEMORY"
        record.state_reason = "oom-kill"
        record.error_summary = "Exceeded 16 GB cgroup memory limit"

    with FakeMicroLabBridge(on_enqueue=configure_oom) as bridge_oom:
        with pytest.raises(MicroLabPoolError, match="OUT_OF_MEMORY"):
            with microlab_pool(
                max_workers=1,
                local_api_url=bridge_oom.url,
                poll_interval_s=0.01,
                startup_timeout_s=0.5,
            ) as pool_oom:
                fm.sweep(_simple_point, pool=pool_oom, H=[0.01])


def test_microlab_pool_validates_parameters_and_serializes_config() -> None:
    with pytest.raises(ValueError, match="max_workers"):
        MicroLabPool(max_workers=0)
    with pytest.raises(ValueError, match="num_cpus"):
        MicroLabPool(max_workers=1, num_cpus=0)
    with pytest.raises(ValueError, match="memory_gb"):
        MicroLabPool(max_workers=1, memory_gb=-4)
    with pytest.raises(ValueError, match="time_limit"):
        MicroLabPool(max_workers=1, time_limit="2h")
    with pytest.raises(ValueError, match="device"):
        MicroLabPool(max_workers=1, device="tpu")

    pool = MicroLabPool(
        max_workers=4,
        project_id=12,
        device="gpu",
        num_cpus=8,
        memory_gb=32,
        time_limit="04:00:00",
    )
    ir = pool.to_ir()
    assert ir["max_workers"] == 4
    assert ir["project_id"] == 12
    assert ir["requested_device"] == "gpu"
    assert ir["effective_partition"] == "proxima"
    assert ir["num_cpus"] == 8
    assert ir["memory_gb"] == 32
    assert ir["time_limit"] == "04:00:00"
