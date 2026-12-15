"""Headless MicroLab worker pool orchestration for distributed Python DSL sweeps.

Allocates and manages up to ``N`` parallel ``remote-controlled`` Fullmag workers
through the local Fullmag host's trusted ``/v2/platform/microlab/*`` bridge.
MicroLab integration is strictly opt-in: when MicroLab is disabled or signed out,
or when forced GPU execution cannot be satisfied by a GPU-capable partition,
``MicroLabPool`` fails closed immediately and never silently falls back to local
CPU/GPU execution.
"""
from __future__ import annotations

import os
import re
import threading
import time
import urllib.parse
import uuid
from dataclasses import dataclass, field
from typing import TYPE_CHECKING, Any, Callable, Iterator, Mapping, Optional

from fullmag.client import DEFAULT_URL, resolve_url
from fullmag.client._transport import HttpTransport, is_loopback_host, normalize_base_url
from fullmag.client.errors import ApiError, DevelopmentRestartError, FullmagConnectionError

if TYPE_CHECKING:
    from .sweep import SweepTarget

__all__ = [
    "ExecutionLaneViolationError",
    "MicroLabAuthenticationError",
    "MicroLabDisabledError",
    "MicroLabPool",
    "MicroLabPoolError",
    "MicroLabWorkerTerminatedError",
    "microlab_pool",
]

SESSION_HEADER = "x-fullmag-microlab-session"
MICROLAB_SESSION_ENV = "FULLMAG_MICROLAB_SESSION"
MICROLAB_CLI_TOKEN_ENV = "FULLMAG_MICROLAB_CLI_TOKEN"

VALID_PARTITIONS = frozenset({"proxima", "proxima-cpu", "standard"})
CPU_ONLY_PARTITIONS = frozenset({"proxima-cpu", "standard"})
GPU_PARTITIONS = frozenset({"proxima"})
VALID_DEVICES = frozenset({"auto", "gpu", "cpu"})
TERMINAL_TASK_STATUSES = frozenset(
    {
        "FAILED",
        "CANCELLED",
        "CANCELED",
        "TIMEOUT",
        "OUT_OF_MEMORY",
        "NODE_FAIL",
        "BOOT_FAIL",
        "PREEMPTED",
        "COMPLETED",
    }
)
_TIME_LIMIT_RE = re.compile(r"^(\d{1,3}):([0-5]\d):([0-5]\d)$")
_TRANSIENT_HTTP_STATUSES = frozenset({429, 502, 503, 504})


class MicroLabPoolError(RuntimeError):
    """Base domain error for MicroLab headless pool lifecycle and execution gates."""


class MicroLabDisabledError(MicroLabPoolError):
    """MicroLab remote execution is disabled or not opted in on the Fullmag host."""


class MicroLabAuthenticationError(MicroLabPoolError):
    """No authenticated MicroLab session is available on the local Fullmag host."""


class ExecutionLaneViolationError(MicroLabPoolError):
    """Forced execution lane (e.g. ``device='gpu'``) conflicts with partition or resolved runtime."""


class MicroLabWorkerTerminatedError(MicroLabPoolError):
    """An allocated MicroLab worker entered a terminal Slurm state (e.g. ``OUT_OF_MEMORY``)."""

    def __init__(
        self,
        task_id: int,
        status: str,
        *,
        state_reason: Optional[str] = None,
        error_summary: Optional[str] = None,
    ) -> None:
        parts = [f"MicroLab worker task {task_id} terminated with status {status}"]
        if state_reason:
            parts.append(f"reason={state_reason}")
        if error_summary:
            parts.append(error_summary)
        super().__init__(": ".join(parts))
        self.task_id = task_id
        self.status = status
        self.state_reason = state_reason
        self.error_summary = error_summary


def _validate_positive_int(name: str, value: Any) -> int:
    if isinstance(value, bool) or not isinstance(value, int) or value < 1:
        raise ValueError(f"{name} must be an integer >= 1, got {value!r}")
    return value


def _validate_positive_float(name: str, value: Any) -> float:
    if isinstance(value, bool) or not isinstance(value, (int, float)) or float(value) <= 0.0:
        raise ValueError(f"{name} must be a positive number > 0, got {value!r}")
    return float(value)


def _validate_time_limit(value: str) -> str:
    if not isinstance(value, str):
        raise ValueError(f"time_limit must be an 'HH:MM:SS' string, got {value!r}")
    stripped = value.strip()
    match = _TIME_LIMIT_RE.match(stripped)
    if match is None:
        raise ValueError(f"time_limit must match 'HH:MM:SS', got {value!r}")
    hours, minutes, seconds = (int(group) for group in match.groups())
    if hours == 0 and minutes == 0 and seconds == 0:
        raise ValueError("time_limit must be greater than 00:00:00")
    return f"{hours:02d}:{minutes:02d}:{seconds:02d}"


@dataclass
class MicroLabPool:
    """Context-managed pool of parallel ``remote-controlled`` MicroLab Fullmag workers.

    Parameters
    ----------
    max_workers:
        Maximum number of parallel headless Slurm workers to allocate (``>= 1``).
    project_id:
        MicroLab project identifier. When omitted, auto-selects the account's sole
        project or fails closed if zero or multiple projects exist.
    partition:
        Optional MicroLab Slurm partition (``"proxima"``, ``"proxima-cpu"``, or ``"standard"``).
        When ``device="gpu"`` and ``partition`` is omitted, defaults to ``"proxima"``.
    device:
        Requested execution device lane: ``"auto"`` (default), ``"gpu"``, or ``"cpu"``.
        Setting ``device="gpu"`` enforces a GPU-capable partition and forbids silent CPU fallback.
    num_cpus:
        CPUs requested per worker allocation (``>= 1``).
    memory_gb:
        RAM in GiB requested per worker allocation (``>= 1``).
    time_limit:
        Slurm wall-clock limit formatted as ``"HH:MM:SS"``.
    name_prefix:
        Job name prefix for allocated MicroLab tasks.
    local_api_url:
        Base URL of the local Fullmag host exposing ``/v2/platform/microlab/*``.
    local_api_token:
        Optional Bearer token for the local Fullmag host API.
    session_handle:
        Explicit ``x-fullmag-microlab-session`` UUIDv4 handle. When omitted, attempts
        loopback ``device_login`` resume on the local Fullmag host and fails closed if
        signed out.
    cli_token:
        Optional explicit MicroLab CLI token used to establish a session handle.
    poll_interval_s:
        Interval in seconds between queue readiness polls.
    startup_timeout_s:
        Maximum seconds to wait for at least the first worker to become ``ready``.
    request_timeout_s:
        Per-request HTTP timeout in seconds for local Fullmag bridge calls.
    """

    max_workers: int = 1
    project_id: Optional[int] = None
    partition: Optional[str] = None
    device: str = "auto"
    num_cpus: int = 4
    memory_gb: int = 16
    time_limit: str = "02:00:00"
    name_prefix: str = "fullmag-sweep"
    local_api_url: Optional[str] = None
    local_api_token: Optional[str] = None
    session_handle: Optional[str] = field(default=None, repr=False)
    cli_token: Optional[str] = field(default=None, repr=False)
    poll_interval_s: float = 1.0
    startup_timeout_s: float = 600.0
    request_timeout_s: float = 30.0

    effective_partition: Optional[str] = field(init=False)
    _resolved_api_url: str = field(init=False, repr=False)
    _transport: Optional[HttpTransport] = field(default=None, init=False, repr=False)
    _active_session_handle: Optional[str] = field(default=None, init=False, repr=False)
    _resolved_project_id: Optional[int] = field(default=None, init=False, repr=False)
    _task_ids: list[int] = field(default_factory=list, init=False, repr=False)
    _targets: dict[int, "SweepTarget"] = field(default_factory=dict, init=False, repr=False)
    _lock: threading.Lock = field(default_factory=threading.Lock, init=False, repr=False)
    _entered: bool = field(default=False, init=False, repr=False)
    _closed: bool = field(default=False, init=False, repr=False)

    def __post_init__(self) -> None:
        self.max_workers = _validate_positive_int("max_workers", self.max_workers)
        if self.project_id is not None:
            self.project_id = _validate_positive_int("project_id", self.project_id)
        self.num_cpus = _validate_positive_int("num_cpus", self.num_cpus)
        self.memory_gb = _validate_positive_int("memory_gb", self.memory_gb)
        self.time_limit = _validate_time_limit(self.time_limit)
        self.poll_interval_s = _validate_positive_float("poll_interval_s", self.poll_interval_s)
        self.startup_timeout_s = _validate_positive_float("startup_timeout_s", self.startup_timeout_s)
        self.request_timeout_s = _validate_positive_float("request_timeout_s", self.request_timeout_s)

        if not isinstance(self.name_prefix, str) or not self.name_prefix.strip():
            raise ValueError("name_prefix must be a non-empty string")
        self.name_prefix = self.name_prefix.strip()

        if not isinstance(self.device, str):
            raise ValueError(f"device must be one of {sorted(VALID_DEVICES)}, got {self.device!r}")
        normalized_device = self.device.strip().lower()
        if normalized_device not in VALID_DEVICES:
            raise ValueError(f"device must be one of {sorted(VALID_DEVICES)}, got {self.device!r}")
        self.device = normalized_device

        if self.partition is not None:
            if not isinstance(self.partition, str):
                raise ValueError(
                    f"partition must be one of {sorted(VALID_PARTITIONS)}, got {self.partition!r}"
                )
            normalized_partition = self.partition.strip().lower()
            if normalized_partition not in VALID_PARTITIONS:
                raise ValueError(
                    f"partition must be one of {sorted(VALID_PARTITIONS)}, got {self.partition!r}"
                )
            self.partition = normalized_partition

        if self.device == "gpu":
            if self.partition in CPU_ONLY_PARTITIONS:
                raise ExecutionLaneViolationError(
                    f"Forced GPU execution (device='gpu') cannot use CPU-only MicroLab partition "
                    f"{self.partition!r}; select partition='proxima'."
                )
            self.effective_partition = self.partition or "proxima"
        else:
            self.effective_partition = self.partition

        self._resolved_api_url = normalize_base_url(resolve_url(self.local_api_url))

    @property
    def task_ids(self) -> tuple[int, ...]:
        """Tuple of allocated MicroLab Slurm task IDs currently owned by this pool."""
        with self._lock:
            return tuple(self._task_ids)

    def to_dict(self) -> dict[str, Any]:
        """Return canonical serializable pool configuration and lane provenance."""
        return {
            "max_workers": self.max_workers,
            "project_id": self._resolved_project_id if self._resolved_project_id is not None else self.project_id,
            "requested_device": self.device,
            "requested_partition": self.partition,
            "effective_partition": self.effective_partition,
            "num_cpus": self.num_cpus,
            "memory_gb": self.memory_gb,
            "time_limit": self.time_limit,
            "name_prefix": self.name_prefix,
            "local_api_url": self._resolved_api_url,
        }

    def to_ir(self) -> dict[str, Any]:
        """Alias of :meth:`to_dict` matching Fullmag Python API class conventions."""
        return self.to_dict()

    # ---- context manager lifecycle ---------------------------------------

    def __enter__(self) -> "MicroLabPool":
        if self._entered and not self._closed:
            return self
        self._closed = False
        self._transport = HttpTransport(
            self._resolved_api_url,
            timeout=self.request_timeout_s,
            token=self.local_api_token,
            retry_budget_s=min(self.request_timeout_s, 5.0),
        )
        try:
            self._active_session_handle = self._resolve_authenticated_session()
            catalog = self._preflight_catalog()
            self._resolved_project_id = self._resolve_project_id(catalog)
            self._enqueue_workers(self._resolved_project_id)
            self._entered = True
            return self
        except BaseException:
            self.close()
            raise

    def __exit__(self, *_exc: object) -> None:
        self.close()

    def close(self) -> None:
        """Cancel all allocated MicroLab worker tasks and close the bridge transport."""
        with self._lock:
            if self._closed and not self._task_ids:
                return
            self._closed = True
            self._entered = False
            task_ids = list(self._task_ids)
            self._task_ids.clear()
            self._targets.clear()
            transport = self._transport
            self._transport = None
            handle = self._active_session_handle
            self._active_session_handle = None

        if transport is not None and handle:
            for task_id in task_ids:
                try:
                    self._send_queue_with_transport(
                        transport,
                        handle,
                        {"operation": "cancel", "task_id": task_id},
                        max_attempts=3,
                    )
                except Exception:
                    # Best-effort cancellation of remaining tasks so one transient error
                    # never orphans subsequent Slurm allocations.
                    pass
        if transport is not None:
            try:
                transport.close()
            except Exception:
                pass

    # ---- worker readiness streaming & tunnel refresh ---------------------

    def iter_ready_workers(
        self,
        *,
        stop_event: Optional[threading.Event] = None,
    ) -> Iterator["SweepTarget"]:
        """Yield warm :class:`SweepTarget` instances as soon as each worker becomes ``ready``.

        Starts yielding immediately when the first worker connects so ``fm.sweep()``
        can begin solving points while remaining Slurm allocations are still ``PENDING``.
        Stops polling immediately when ``stop_event`` is set (e.g. when earlier workers
        finish draining the entire sweep queue).
        """
        if not self._entered or self._closed:
            raise MicroLabPoolError(
                "MicroLabPool must be entered (`with fm.microlab_pool(...) as pool:`) before iterating workers."
            )
        pending = list(self.task_ids)
        if not pending:
            raise MicroLabPoolError("MicroLabPool has no allocated worker tasks.")

        yielded: set[int] = set()
        terminal_errors: dict[int, MicroLabWorkerTerminatedError] = {}
        deadline = time.monotonic() + self.startup_timeout_s

        while pending:
            if stop_event is not None and stop_event.is_set():
                return

            status_by_id = self._poll_worker_statuses_safe()
            for task_id in list(pending):
                if stop_event is not None and stop_event.is_set():
                    return
                known_status = status_by_id.get(task_id, "")
                if known_status in TERMINAL_TASK_STATUSES:
                    term_err = self._inspect_terminal_worker(task_id, fallback_status=known_status)
                    terminal_errors[task_id] = term_err
                    pending.remove(task_id)
                    continue

                reply = self._queue_command({"operation": "connect", "task_id": task_id})
                if (
                    isinstance(reply, Mapping)
                    and reply.get("ready") is True
                    and isinstance(reply.get("base_url"), str)
                    and reply["base_url"].strip()
                    and isinstance(reply.get("token"), str)
                    and reply["token"].strip()
                ):
                    target = self._make_target(
                        task_id,
                        reply["base_url"].strip(),
                        reply["token"].strip(),
                    )
                    with self._lock:
                        self._targets[task_id] = target
                    yielded.add(task_id)
                    pending.remove(task_id)
                    yield target

            if not pending:
                if not yielded:
                    if terminal_errors:
                        raise next(iter(terminal_errors.values()))
                    raise MicroLabPoolError("No MicroLab workers became ready.")
                return

            if not yielded and time.monotonic() >= deadline:
                if terminal_errors:
                    raise next(iter(terminal_errors.values()))
                raise MicroLabPoolError(
                    f"Timed out after {self.startup_timeout_s:g} s waiting for at least one "
                    f"MicroLab worker to become ready (task_ids={list(self.task_ids)})."
                )

            if stop_event is not None:
                if stop_event.wait(self.poll_interval_s):
                    return
            else:
                time.sleep(self.poll_interval_s)

    def refresh_worker(self, task_id: int) -> "SweepTarget":
        """Refresh tunnel URL and Bearer token for ``task_id`` via ``operation: 'connect'``.

        Raises :class:`MicroLabWorkerTerminatedError` immediately if the Slurm worker
        entered a terminal state (such as ``OUT_OF_MEMORY`` or ``FAILED``).
        """
        if self._closed:
            raise MicroLabPoolError(f"Cannot refresh worker {task_id}: MicroLabPool is closed.")

        details = self._fetch_details_safe(task_id)
        if isinstance(details, Mapping):
            status = str(details.get("status") or "").strip().upper()
            if status in TERMINAL_TASK_STATUSES:
                raise self._error_from_details(task_id, details, fallback_status=status)

        refresh_deadline = time.monotonic() + max(self.poll_interval_s * 4.0, 2.0)
        while True:
            reply = self._queue_command({"operation": "connect", "task_id": task_id})
            if (
                isinstance(reply, Mapping)
                and reply.get("ready") is True
                and isinstance(reply.get("base_url"), str)
                and reply["base_url"].strip()
                and isinstance(reply.get("token"), str)
                and reply["token"].strip()
            ):
                target = self._make_target(
                    task_id,
                    reply["base_url"].strip(),
                    reply["token"].strip(),
                )
                with self._lock:
                    self._targets[task_id] = target
                return target

            details = self._fetch_details_safe(task_id)
            if isinstance(details, Mapping):
                status = str(details.get("status") or "").strip().upper()
                if status in TERMINAL_TASK_STATUSES:
                    raise self._error_from_details(task_id, details, fallback_status=status)

            if time.monotonic() >= refresh_deadline:
                raise MicroLabPoolError(
                    f"MicroLab worker task {task_id} tunnel did not become ready during refresh."
                )
            time.sleep(min(self.poll_interval_s, 0.25))

    # ---- internal authentication & queue protocol ------------------------

    def _require_transport(self) -> HttpTransport:
        if self._transport is None:
            raise MicroLabPoolError("MicroLabPool transport is not active.")
        return self._transport

    def _resolve_authenticated_session(self) -> str:
        transport = self._require_transport()
        explicit_handle = (
            self.session_handle.strip()
            if isinstance(self.session_handle, str) and self.session_handle.strip()
            else (os.environ.get(MICROLAB_SESSION_ENV) or "").strip()
        )
        if explicit_handle:
            try:
                transport.request(
                    "GET",
                    "/v2/platform/microlab/session",
                    headers={SESSION_HEADER: explicit_handle},
                )
            except ApiError as error:
                if error.status in {401, 403}:
                    if "disabled" in error.code.lower():
                        raise MicroLabDisabledError(
                            f"MicroLab is disabled on {self._resolved_api_url}: {error.message}"
                        ) from error
                    raise MicroLabAuthenticationError(
                        f"MicroLab session handle was rejected ({error.status} {error.code}): "
                        f"{error.message}. Sign in to MicroLab first; refusing silent local fallback."
                    ) from error
                raise MicroLabPoolError(
                    f"Failed to verify MicroLab session on {self._resolved_api_url}: {error}"
                ) from error
            except FullmagConnectionError as error:
                raise MicroLabPoolError(
                    f"Cannot reach local Fullmag MicroLab bridge at {self._resolved_api_url}: {error}"
                ) from error
            return explicit_handle

        explicit_cli = (
            self.cli_token.strip()
            if isinstance(self.cli_token, str) and self.cli_token.strip()
            else (os.environ.get(MICROLAB_CLI_TOKEN_ENV) or "").strip()
        )
        if explicit_cli:
            try:
                response = transport.request(
                    "POST",
                    "/v2/platform/microlab/session",
                    json_body={"cli_token": explicit_cli},
                )
            except ApiError as error:
                if error.status in {401, 403}:
                    if "disabled" in error.code.lower():
                        raise MicroLabDisabledError(
                            f"MicroLab is disabled on {self._resolved_api_url}: {error.message}"
                        ) from error
                    raise MicroLabAuthenticationError(
                        f"MicroLab CLI token authentication failed ({error.status} {error.code}): "
                        f"{error.message}; refusing silent local fallback."
                    ) from error
                raise MicroLabPoolError(f"MicroLab login failed: {error}") from error
            except FullmagConnectionError as error:
                raise MicroLabPoolError(
                    f"Cannot reach local Fullmag MicroLab bridge at {self._resolved_api_url}: {error}"
                ) from error
            payload = response.json()
            handle = payload.get("session_handle") if isinstance(payload, Mapping) else None
            if not isinstance(handle, str) or not handle.strip():
                raise MicroLabAuthenticationError(
                    "Fullmag MicroLab bridge did not return a valid session_handle."
                )
            return handle.strip()

        parsed = urllib.parse.urlsplit(self._resolved_api_url)
        if not is_loopback_host(parsed.hostname):
            raise MicroLabAuthenticationError(
                f"MicroLabPool requires an explicit session_handle (or {MICROLAB_SESSION_ENV}) "
                f"when targeting non-loopback host {self._resolved_api_url!r}; "
                "refusing silent local fallback."
            )

        origin = f"{parsed.scheme}://{parsed.netloc}"
        try:
            response = transport.request(
                "POST",
                "/v2/platform/microlab/session",
                json_body={"device_login": True},
                headers={"Origin": origin, "Sec-Fetch-Site": "same-origin"},
                ok_statuses=(204,),
            )
        except ApiError as error:
            if error.status == 404 or "disabled" in error.code.lower():
                raise MicroLabDisabledError(
                    f"MicroLab integration is not enabled or available at {self._resolved_api_url} "
                    f"({error.status} {error.code}); refusing silent local fallback."
                ) from error
            if error.status in {401, 403}:
                raise MicroLabAuthenticationError(
                    f"MicroLab authentication is not active on {self._resolved_api_url} "
                    f"({error.status} {error.code}: {error.message}); refusing silent local fallback."
                ) from error
            raise MicroLabPoolError(
                f"Failed to resume MicroLab device session at {self._resolved_api_url}: {error}"
            ) from error
        except FullmagConnectionError as error:
            raise MicroLabPoolError(
                f"Cannot reach local Fullmag MicroLab bridge at {self._resolved_api_url}: {error}"
            ) from error

        if response.status == 204:
            raise MicroLabAuthenticationError(
                "No signed-in MicroLab session is saved on this Fullmag host. "
                "Sign in to MicroLab in Control Room Settings -> Integrations -> MicroLab "
                f"(or pass session_handle=... / {MICROLAB_SESSION_ENV}) before creating a "
                "MicroLabPool; refusing silent local fallback."
            )

        payload = response.json()
        handle = payload.get("session_handle") if isinstance(payload, Mapping) else None
        if not isinstance(handle, str) or not handle.strip():
            raise MicroLabAuthenticationError(
                "No valid MicroLab session_handle was returned by device_login resume; "
                "refusing silent local fallback."
            )
        return handle.strip()

    def _preflight_catalog(self) -> Mapping[str, Any]:
        try:
            catalog = self._queue_command({"operation": "catalog"})
        except ApiError as error:
            if error.status in {403, 404} or "disabled" in error.code.lower():
                raise MicroLabDisabledError(
                    f"MicroLab remote execution is disabled or unavailable ({error.status} {error.code}: "
                    f"{error.message}). Enable MicroLab in Settings first; refusing silent local fallback."
                ) from error
            if error.status == 401:
                raise MicroLabAuthenticationError(
                    f"MicroLab session is not authenticated ({error.code}: {error.message}); "
                    "refusing silent local fallback."
                ) from error
            raise MicroLabPoolError(f"MicroLab catalog preflight failed: {error}") from error

        if not isinstance(catalog, Mapping) or catalog.get("enabled") is not True:
            raise MicroLabDisabledError(
                "MicroLab integration is disabled on this Fullmag host (opt-in required). "
                "Enable MicroLab and sign in before requesting remote workers; "
                "refusing silent local fallback."
            )

        raw_partitions = catalog.get("partitions")
        if isinstance(raw_partitions, list):
            available = {str(item).strip().lower() for item in raw_partitions}
            if self.device == "gpu" and not (available & GPU_PARTITIONS):
                raise ExecutionLaneViolationError(
                    f"Forced GPU execution (device='gpu') requires the 'proxima' GPU partition, "
                    f"but the MicroLab catalog only exposes partitions {sorted(available)!r}."
                )
            if self.effective_partition is not None and self.effective_partition not in available:
                raise MicroLabPoolError(
                    f"Requested MicroLab partition {self.effective_partition!r} is not available "
                    f"in catalog partitions {sorted(available)!r}."
                )
        return catalog

    def _resolve_project_id(self, catalog: Mapping[str, Any]) -> int:
        raw_projects = catalog.get("projects")
        projects = [p for p in raw_projects if isinstance(p, Mapping)] if isinstance(raw_projects, list) else []
        available_ids = [int(p["id"]) for p in projects if isinstance(p.get("id"), int)]
        if self.project_id is not None:
            if available_ids and self.project_id not in available_ids:
                raise MicroLabPoolError(
                    f"Requested MicroLab project_id={self.project_id} is not in available "
                    f"projects {available_ids!r}."
                )
            return self.project_id
        if len(available_ids) == 1:
            return available_ids[0]
        if not available_ids:
            raise MicroLabPoolError(
                "No MicroLab projects are available for the signed-in account; "
                "create or join a MicroLab project first."
            )
        raise MicroLabPoolError(
            f"Multiple MicroLab projects are available ({available_ids!r}); "
            "pass project_id=... explicitly to microlab_pool()."
        )

    def _enqueue_workers(self, project_id: int) -> None:
        for slot in range(self.max_workers):
            request_uuid = str(uuid.uuid4())
            payload: dict[str, Any] = {
                "operation": "enqueue",
                "project_id": project_id,
                "name": f"{self.name_prefix}-{slot + 1}",
                "mode": "remote-controlled",
                "scripts": [],
                "num_cpus": self.num_cpus,
                "memory_gb": self.memory_gb,
                "time_limit": self.time_limit,
                "request_id": request_uuid,
            }
            if self.effective_partition is not None:
                payload["partition"] = self.effective_partition
            reply = self._queue_command(payload, max_attempts=3)
            ids = reply.get("ids") if isinstance(reply, Mapping) else None
            if not isinstance(ids, list) or not ids:
                raise MicroLabPoolError(
                    f"MicroLab enqueue for worker slot {slot + 1} returned no task ID: {reply!r}"
                )
            task_id = int(ids[0])
            with self._lock:
                self._task_ids.append(task_id)

    def _queue_command(self, payload: Mapping[str, Any], *, max_attempts: int = 3) -> Any:
        transport = self._require_transport()
        handle = self._active_session_handle
        if not handle:
            raise MicroLabAuthenticationError("MicroLabPool has no active session handle.")
        return self._send_queue_with_transport(transport, handle, payload, max_attempts=max_attempts)

    @staticmethod
    def _send_queue_with_transport(
        transport: HttpTransport,
        session_handle: str,
        payload: Mapping[str, Any],
        *,
        max_attempts: int = 3,
    ) -> Any:
        delay = 0.05
        for attempt in range(1, max_attempts + 1):
            try:
                response = transport.request(
                    "POST",
                    "/v2/platform/microlab/queue",
                    json_body=dict(payload),
                    headers={SESSION_HEADER: session_handle},
                )
                return response.json()
            except (FullmagConnectionError, DevelopmentRestartError):
                if attempt >= max_attempts:
                    raise
            except ApiError as error:
                if error.status in _TRANSIENT_HTTP_STATUSES and attempt < max_attempts:
                    pass
                else:
                    raise
            time.sleep(delay)
            delay = min(delay * 2.0, 0.5)
        raise AssertionError("unreachable")

    def _poll_worker_statuses_safe(self) -> dict[int, str]:
        try:
            catalog = self._queue_command({"operation": "catalog"}, max_attempts=2)
        except Exception:
            return {}
        workers = catalog.get("workers") if isinstance(catalog, Mapping) else None
        if not isinstance(workers, list):
            return {}
        statuses: dict[int, str] = {}
        for item in workers:
            if isinstance(item, Mapping) and isinstance(item.get("id"), int):
                statuses[int(item["id"])] = str(item.get("status") or "").strip().upper()
        return statuses

    def _fetch_details_safe(self, task_id: int) -> Optional[Mapping[str, Any]]:
        try:
            reply = self._queue_command({"operation": "details", "task_id": task_id}, max_attempts=2)
        except Exception:
            return None
        return reply if isinstance(reply, Mapping) else None

    def _inspect_terminal_worker(
        self,
        task_id: int,
        *,
        fallback_status: str,
    ) -> MicroLabWorkerTerminatedError:
        details = self._fetch_details_safe(task_id)
        return self._error_from_details(task_id, details, fallback_status=fallback_status)

    @staticmethod
    def _error_from_details(
        task_id: int,
        details: Optional[Mapping[str, Any]],
        *,
        fallback_status: str,
    ) -> MicroLabWorkerTerminatedError:
        if isinstance(details, Mapping):
            status = str(details.get("status") or fallback_status).strip().upper()
            reason = details.get("state_reason")
            summary = details.get("error_summary")
            return MicroLabWorkerTerminatedError(
                task_id,
                status,
                state_reason=str(reason) if reason else None,
                error_summary=str(summary) if summary else None,
            )
        return MicroLabWorkerTerminatedError(task_id, fallback_status)

    def _make_target(self, task_id: int, base_url: str, token: str) -> "SweepTarget":
        from .sweep import SweepTarget

        return SweepTarget(
            url=base_url,
            token=token,
            worker_id=f"microlab-{task_id}",
            task_id=task_id,
            requested_device=self.device,
            refresh=lambda tid=task_id: self.refresh_worker(tid),
        )


def microlab_pool(
    max_workers: int = 1,
    *,
    project_id: Optional[int] = None,
    partition: Optional[str] = None,
    device: str = "auto",
    num_cpus: int = 4,
    memory_gb: int = 16,
    time_limit: str = "02:00:00",
    name_prefix: str = "fullmag-sweep",
    local_api_url: Optional[str] = None,
    local_api_token: Optional[str] = None,
    session_handle: Optional[str] = None,
    cli_token: Optional[str] = None,
    poll_interval_s: float = 1.0,
    startup_timeout_s: float = 600.0,
    request_timeout_s: float = 30.0,
) -> MicroLabPool:
    """Create a context-managed :class:`MicroLabPool` for distributed ``fm.sweep()`` execution."""
    return MicroLabPool(
        max_workers=max_workers,
        project_id=project_id,
        partition=partition,
        device=device,
        num_cpus=num_cpus,
        memory_gb=memory_gb,
        time_limit=time_limit,
        name_prefix=name_prefix,
        local_api_url=local_api_url,
        local_api_token=local_api_token,
        session_handle=session_handle,
        cli_token=cli_token,
        poll_interval_s=poll_interval_s,
        startup_timeout_s=startup_timeout_s,
        request_timeout_s=request_timeout_s,
    )
