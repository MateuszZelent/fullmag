"""Parameter sweeps across running Fullmag groups and MicroLab worker pools (ADR 0068 D5, spec §8).

Supports both static local/remote groups (``groups=["http://...", ...]`` or
per-worker authenticated :class:`SweepTarget` entries) and dynamic headless
MicroLab Slurm pools (``pool=fm.microlab_pool(...)``). Each worker runs in its
own DSL ``ExecutionContext``, stages shared once-per-worker assets and per-point
relaxed-state inputs verified via SHA-256, pulls points dynamically via
work-stealing, verifies execution provenance (forbidding silent forced-GPU to
CPU fallback), downloads output artifacts, and retries transient tunnel/proxy
drops while failing closed immediately on deterministic scientific errors.
"""
from __future__ import annotations

import hashlib
import http.client
import inspect
import json
import queue
import socket
import ssl
import threading
import time
import traceback
import urllib.parse
import uuid
from dataclasses import dataclass, field
from pathlib import Path, PurePosixPath
from typing import Any, Callable, Mapping, Optional, Sequence, Union

from fullmag.client.client import SESSION_SCOPE_HEADER
from fullmag.client._transport import HttpResponse, normalize_base_url, validate_transport_security
from fullmag.client.errors import (
    ApiError, CommandFailedError, DevelopmentRestartError, FullmagConnectionError,
    NotFoundError, UnsupportedCapabilityError, ValidationError, error_from_response,
)
from .microlab_pool import (
    ExecutionLaneViolationError, MicroLabPoolError, MicroLabWorkerTerminatedError,
)

__all__ = ["ArtifactIntegrityError", "SweepError", "SweepResult", "SweepTarget", "sweep"]

FileSource = Union[str, Path, bytes, bytearray, memoryview]
FileSpec = Union[Mapping[str, FileSource], Sequence[Union[str, Path]]]
PointFilesSpec = Union[Callable[..., Optional[FileSpec]], Sequence[Optional[FileSpec]]]
CollectFilesSpec = Union[Sequence[str], Callable[..., Sequence[str]]]

_TRANSIENT_HTTP_STATUSES = frozenset({429, 502, 503, 504})
_DETERMINISTIC_ERROR_TOKENS = (
    "relaxhandoffbudgetexhausted",
    "relax_stage_handoff_completion_not_accepted",
    "out_of_memory",
    "execution_lane_violation",
    "unsupported_capability",
)
_MAX_MULTIPART_BATCH_BYTES = 16 * 1024 * 1024
_MAX_MULTIPART_BATCH_FILES = 32


class ArtifactIntegrityError(RuntimeError):
    """Staged input upload failed SHA-256 verification against the server receipt."""


@dataclass(frozen=True)
class SweepTarget:
    """Authenticated worker endpoint slot for :func:`sweep`.

    Parameters
    ----------
    url:
        Worker Fullmag HTTP(S) base URL.
    token:
        Per-worker Bearer token (overrides shared ``token=...`` when set).
    worker_id:
        Stable human/diagnostic identifier for the worker slot.
    task_id:
        Optional MicroLab Slurm task ID backing this worker.
    requested_device:
        Optional execution device lane requested for this worker (``"auto"``, ``"gpu"``, ``"cpu"``).
    refresh:
        Optional callback returning an updated :class:`SweepTarget` (e.g. refreshed
        MicroLab proxy URL/JWT after a transient ``502/503/504`` or rotated token).
    """

    url: str
    token: Optional[str] = None
    worker_id: Optional[str] = None
    task_id: Optional[int] = None
    requested_device: Optional[str] = None
    refresh: Optional[Callable[[], "SweepTarget"]] = field(
        default=None,
        repr=False,
        compare=False,
    )


@dataclass(frozen=True)
class SweepResult:
    """Outcome and provenance of one evaluated sweep point."""

    index: int
    point: Mapping[str, Any]
    group: str
    value: Any = None
    run_id: Optional[str] = None
    error: Optional[BaseException] = field(default=None, compare=False)
    traceback: Optional[str] = field(default=None, repr=False, compare=False)
    worker_id: Optional[str] = None
    attempts: int = 1
    provenance: Optional[Mapping[str, Any]] = None
    staged_files: tuple[str, ...] = ()
    downloaded_files: Mapping[str, Path] = field(default_factory=dict)

    @property
    def ok(self) -> bool:
        return self.error is None


class SweepError(RuntimeError):
    """One or more sweep points failed; ``results`` holds every point in order."""

    def __init__(self, results: list[SweepResult]) -> None:
        failed = [result for result in results if not result.ok]
        detail = "; ".join(
            f"#{r.index} on {r.worker_id or r.group}: {type(r.error).__name__}: {r.error}"
            for r in failed[:5]
        )
        super().__init__(f"{len(failed)} of {len(results)} sweep point(s) failed: {detail}")
        self.results = results


@dataclass(frozen=True)
class _StagedFileItem:
    remote_path: str
    target_dir: str
    leaf_name: str
    content: bytes
    sha256: str


def sweep(
    function: Callable[..., Any],
    *,
    groups: Optional[Any] = None,
    pool: Optional[Any] = None,
    points: Optional[Sequence[Mapping[str, Any]]] = None,
    new_session: bool = False,
    raise_on_error: bool = True,
    token: Optional[str] = None,
    device: Optional[str] = None,
    shared_files: Optional[FileSpec] = None,
    point_files: Optional[PointFilesSpec] = None,
    output_dir: Optional[Union[str, Path]] = None,
    collect_files: Optional[CollectFilesSpec] = None,
    max_retries: int = 2,
    retry_backoff_s: float = 0.25,
    command_timeout: Optional[float] = None,
    connect_retry_s: float = 5.0,
    **parameters: Sequence[Any],
) -> list[SweepResult]:
    """Evaluate ``function(**point)`` for every point across ``groups`` or a ``MicroLabPool``.

    Points come from ``points=[{...}, ...]`` or from equal-length keyword lists
    (``H=[...], T=[...]``). Before each point the worker's authored world is
    reset, optional ``shared_files`` (once per worker session) and ``point_files``
    (such as relaxed equilibrium ``.zarr`` directories or archives) are staged
    and verified via SHA-256, and any ``collect_files`` are downloaded to
    ``output_dir / f"point_{index:04d}"``.
    """
    import fullmag as fm

    if isinstance(max_retries, bool) or not isinstance(max_retries, int) or max_retries < 0:
        raise ValueError(f"max_retries must be an integer >= 0, got {max_retries!r}")
    if isinstance(retry_backoff_s, bool) or not isinstance(retry_backoff_s, (int, float)) or retry_backoff_s < 0:
        raise ValueError(f"retry_backoff_s must be >= 0, got {retry_backoff_s!r}")

    if groups is not None and hasattr(groups, "iter_ready_workers"):
        if pool is not None:
            raise ValueError("pass either groups=[...] or pool=..., not both")
        pool = groups
        groups = None
    elif groups is not None and pool is not None:
        raise ValueError("pass either groups=[...] or pool=..., not both")

    resolved = _points(points, parameters)
    static_targets: list[SweepTarget] = []
    if pool is None:
        if not groups:
            raise ValueError("fm.sweep() needs at least one group URL")
        static_targets = [_coerce_target(item, default_token=token, default_device=device) for item in groups]
        normalized_urls = [normalize_base_url(t.url) for t in static_targets]
        if len(set(normalized_urls)) != len(normalized_urls):
            raise ValueError("fm.sweep() groups must be distinct: one group owns one current session")

    if not resolved:
        return []

    if isinstance(point_files, Sequence) and not callable(point_files):
        if len(point_files) != len(resolved):
            raise ValueError(
                f"point_files sequence length ({len(point_files)}) must match number of sweep points ({len(resolved)})"
            )

    prepared_shared = _expand_file_spec(shared_files) if shared_files is not None else []
    resolved_output_dir = Path(output_dir) if output_dir is not None else None

    work: "queue.Queue[tuple[int, Mapping[str, Any]]]" = queue.Queue()
    for item in enumerate(resolved):
        work.put(item)

    results: list[Optional[SweepResult]] = [None] * len(resolved)
    state_lock = threading.Lock()
    remaining_points = len(resolved)
    active_workers = 0
    all_done = threading.Event()
    connect_errors: dict[str, BaseException] = {}
    pool_errors: list[BaseException] = []

    def record_point_result(index: int, result: SweepResult) -> None:
        nonlocal remaining_points
        with state_lock:
            results[index] = result
            remaining_points -= 1
            if remaining_points <= 0:
                all_done.set()

    def fail_point(
        index: int,
        point: Mapping[str, Any],
        target: SweepTarget,
        attempts: int,
        error: BaseException,
        run_id: Optional[str] = None,
    ) -> None:
        record_point_result(
            index,
            SweepResult(
                index=index,
                point=dict(point),
                group=target.url,
                value=None,
                run_id=run_id,
                error=error,
                traceback=traceback.format_exc(),
                worker_id=target.worker_id,
                attempts=attempts,
            ),
        )

    def connect_worker_session(target: SweepTarget) -> Any:
        effective_token = target.token if target.token is not None else token
        effective_device = device or target.requested_device
        connect_device = effective_device if effective_device in {"gpu", "cpu"} else None
        session = fm.connect(
            target.url,
            new_session=new_session,
            device=connect_device,
            token=effective_token,
            command_timeout=command_timeout,
            events=False,
            retry_budget_s=connect_retry_s,
        )
        # Keep short per-request transport retry on refreshable tunnel targets so
        # proxy token rotation / tunnel drops escalate promptly to target.refresh().
        session.client.transport.retry_budget_s = (
            min(max(connect_retry_s, 0.5), 2.0) if target.refresh is not None else 60.0
        )
        return session

    def run_worker(initial_target: SweepTarget) -> None:
        nonlocal active_workers
        target = initial_target
        target_label = target.worker_id or target.url
        staged_session_id: Optional[str] = None

        with fm.ExecutionContext():
            try:
                session = connect_worker_session(target)
            except BaseException as error:
                with state_lock:
                    connect_errors[target_label] = error
                return

            with state_lock:
                active_workers += 1

            try:
                while not all_done.is_set():
                    try:
                        index, point = work.get_nowait()
                    except queue.Empty:
                        return

                    max_attempts = max_retries + 1
                    attempt = 0
                    while True:
                        attempt += 1
                        try:
                            current_sid = _current_session_id(session)
                            if prepared_shared and (
                                staged_session_id is None or current_sid != staged_session_id
                            ):
                                _upload_staged_items(session, prepared_shared)
                                staged_session_id = current_sid or "__staged__"

                            point_items = _resolve_point_items(point_files, index, point)
                            if point_items:
                                _upload_staged_items(session, point_items)
                            staged_rel_paths = tuple(item.remote_path for item in point_items)

                            fm.reset()
                            value = function(**point)

                            run_id, provenance = _capture_provenance_and_verify_lane(
                                session=session,
                                target=target,
                                explicit_device=device,
                                world_state=fm.world._state.current(),
                            )
                            downloaded = _collect_point_outputs(
                                session=session,
                                index=index,
                                point=point,
                                value=value,
                                output_dir=resolved_output_dir,
                                collect_files=collect_files,
                                excluded_inputs={
                                    *(item.remote_path for item in prepared_shared),
                                    *staged_rel_paths,
                                },
                            )
                            record_point_result(
                                index,
                                SweepResult(
                                    index=index,
                                    point=dict(point),
                                    group=target.url,
                                    value=value,
                                    run_id=run_id,
                                    worker_id=target.worker_id,
                                    attempts=attempt,
                                    provenance=provenance,
                                    staged_files=staged_rel_paths,
                                    downloaded_files=downloaded,
                                ),
                            )
                            break
                        except BaseException as error:
                            if attempt < max_attempts and _is_transient_error(error, target):
                                if retry_backoff_s > 0:
                                    time.sleep(retry_backoff_s * (2 ** (attempt - 1)))
                                fm.disconnect()
                                try:
                                    if target.refresh is not None:
                                        refreshed = target.refresh()
                                        target = _coerce_target(
                                            refreshed,
                                            default_token=token,
                                            default_device=device or target.requested_device,
                                        )
                                    session = connect_worker_session(target)
                                    continue
                                except BaseException as reconnect_err:
                                    if _is_deterministic_error(reconnect_err):
                                        fail_point(index, point, target, attempt, reconnect_err)
                                        return
                                    # Re-queue for healthy sibling workers if any remain active.
                                    with state_lock:
                                        siblings_alive = active_workers > 1
                                    if siblings_alive:
                                        work.put((index, point))
                                    else:
                                        fail_point(index, point, target, attempt, reconnect_err)
                                    return

                            fail_point(index, point, target, attempt, error, _run_id_safe(session))
                            break
            finally:
                with state_lock:
                    active_workers -= 1
                fm.disconnect()

    threads: list[threading.Thread] = []
    if pool is not None:
        try:
            for idx, ready_target in enumerate(pool.iter_ready_workers(stop_event=all_done)):
                coerced = _coerce_target(ready_target, default_token=token, default_device=device)
                thread = threading.Thread(
                    target=run_worker,
                    args=(coerced,),
                    name=f"fullmag-sweep-pool-{idx}",
                    daemon=True,
                )
                threads.append(thread)
                thread.start()
                if all_done.is_set():
                    break
        except BaseException as exc:
            pool_errors.append(exc)
            all_done.set()
    else:
        for idx, static_target in enumerate(static_targets):
            thread = threading.Thread(
                target=run_worker,
                args=(static_target,),
                name=f"fullmag-sweep-{idx}",
                daemon=True,
            )
            threads.append(thread)
            thread.start()

    for thread in threads:
        thread.join()

    if pool_errors and not any(r is not None for r in results):
        raise pool_errors[0]

    final = [result for result in results if result is not None]
    if len(final) != len(resolved):
        if pool_errors:
            raise pool_errors[0]
        missing = [index for index, result in enumerate(results) if result is None]
        reasons = "; ".join(
            f"{label}: {type(error).__name__}: {error}"
            for label, error in connect_errors.items()
        )
        raise RuntimeError(
            f"fm.sweep() could not evaluate points {missing}; no group accepted them ({reasons})"
        )
    if raise_on_error and any(not result.ok for result in final):
        raise SweepError(final)
    return final


# ---- target & point normalization ----------------------------------------


def _coerce_target(
    entry: Any,
    *,
    default_token: Optional[str],
    default_device: Optional[str],
) -> SweepTarget:
    if isinstance(entry, SweepTarget):
        return SweepTarget(
            url=entry.url,
            token=entry.token if entry.token is not None else default_token,
            worker_id=entry.worker_id,
            task_id=entry.task_id,
            requested_device=default_device or entry.requested_device,
            refresh=entry.refresh,
        )
    if isinstance(entry, str):
        return SweepTarget(url=entry, token=default_token, requested_device=default_device)
    if isinstance(entry, (tuple, list)):
        if len(entry) not in {2, 3}:
            raise ValueError(
                f"tuple worker target must be (base_url, token) or (base_url, token, worker_id), got {entry!r}"
            )
        url = str(entry[0])
        tok = str(entry[1]) if entry[1] is not None else default_token
        wid = str(entry[2]) if len(entry) == 3 and entry[2] is not None else None
        return SweepTarget(url=url, token=tok, worker_id=wid, requested_device=default_device)
    if isinstance(entry, Mapping):
        raw_url = entry.get("url") or entry.get("base_url")
        if not isinstance(raw_url, str) or not raw_url.strip():
            raise ValueError(f"mapping worker target requires 'url' or 'base_url', got {entry!r}")
        raw_tok = entry.get("token") if "token" in entry else entry.get("bearer_token")
        tok = str(raw_tok) if raw_tok is not None else default_token
        wid = str(entry["worker_id"]) if entry.get("worker_id") is not None else None
        tid = int(entry["task_id"]) if entry.get("task_id") is not None else None
        req_dev = default_device or (
            str(entry["requested_device"]) if entry.get("requested_device") is not None else None
        )
        refresh = entry.get("refresh") if callable(entry.get("refresh")) else None
        return SweepTarget(
            url=raw_url,
            token=tok,
            worker_id=wid,
            task_id=tid,
            requested_device=req_dev,
            refresh=refresh,
        )
    raise TypeError(f"unsupported sweep target {entry!r}")


def _points(
    points: Optional[Sequence[Mapping[str, Any]]],
    parameters: Mapping[str, Sequence[Any]],
) -> list[Mapping[str, Any]]:
    if points is not None and parameters:
        raise ValueError("pass either points=[...] or keyword parameter lists, not both")
    if points is not None:
        return [dict(point) for point in points]
    if not parameters:
        raise ValueError("fm.sweep() needs points=[...] or keyword parameter lists")
    lengths = {name: len(values) for name, values in parameters.items()}
    if len(set(lengths.values())) != 1:
        raise ValueError(f"all parameter lists must have equal length, got {lengths}")
    count = next(iter(lengths.values()))
    return [{name: values[index] for name, values in parameters.items()} for index in range(count)]


# ---- error classification & provenance -----------------------------------


def _is_deterministic_error(error: BaseException) -> bool:
    if isinstance(
        error,
        (
            ExecutionLaneViolationError,
            ArtifactIntegrityError,
            MicroLabWorkerTerminatedError,
            ValidationError,
            UnsupportedCapabilityError,
            NotFoundError,
            CommandFailedError,
        ),
    ):
        return True
    text = f"{getattr(error, 'code', '')} {error}".lower()
    return any(token in text for token in _DETERMINISTIC_ERROR_TOKENS)


def _is_transient_error(error: BaseException, target: SweepTarget) -> bool:
    if _is_deterministic_error(error):
        return False
    if isinstance(error, (FullmagConnectionError, DevelopmentRestartError, socket.timeout)):
        return True
    if isinstance(error, ApiError):
        if error.status in _TRANSIENT_HTTP_STATUSES:
            return True
        if error.status == 401 and target.refresh is not None:
            return True
    if isinstance(error, MicroLabPoolError):
        return False
    return False


def _current_session_id(session: Any) -> Optional[str]:
    try:
        current = session.client.sessions.current()
    except Exception:
        return None
    if isinstance(current, Mapping) and current.get("session_id") is not None:
        return str(current["session_id"])
    return None


def _run_id_safe(session: Any) -> Optional[str]:
    try:
        run = session.client.simulation.current_run()
    except Exception:
        return None
    if isinstance(run, Mapping):
        value = run.get("run_id")
        return None if value is None else str(value)
    return None


def _capture_provenance_and_verify_lane(
    *,
    session: Any,
    target: SweepTarget,
    explicit_device: Optional[str],
    world_state: Any,
) -> tuple[Optional[str], dict[str, Any]]:
    run_payload: Mapping[str, Any] = {}
    status_payload: Mapping[str, Any] = {}
    try:
        raw_run = session.client.simulation.current_run()
        if isinstance(raw_run, Mapping):
            run_payload = raw_run
    except Exception:
        pass
    try:
        raw_status = session.client.sessions.status()
        if isinstance(raw_status, Mapping):
            status_payload = raw_status
    except Exception:
        pass

    run_id_raw = run_payload.get("run_id")
    run_id = None if run_id_raw is None else str(run_id_raw)

    status_exec = status_payload.get("execution")
    status_exec_map = status_exec if isinstance(status_exec, Mapping) else {}
    status_session = status_payload.get("session")
    status_session_map = status_session if isinstance(status_session, Mapping) else {}

    server_req = (
        run_payload.get("requested_execution")
        if isinstance(run_payload.get("requested_execution"), Mapping)
        else (
            status_exec_map.get("requested")
            if isinstance(status_exec_map.get("requested"), Mapping)
            else {}
        )
    )
    server_res = (
        run_payload.get("resolved_execution")
        if isinstance(run_payload.get("resolved_execution"), Mapping)
        else (
            status_exec_map.get("resolved")
            if isinstance(status_exec_map.get("resolved"), Mapping)
            else {}
        )
    )

    world_device = str(getattr(world_state, "_device", "auto") or "auto").lower()
    world_backend = str(getattr(world_state, "_backend", "auto") or "auto").lower()
    world_precision = str(getattr(world_state, "_precision", "auto") or "auto").lower()

    if explicit_device is not None:
        req_device = explicit_device.strip().lower()
    elif target.requested_device is not None:
        req_device = target.requested_device.strip().lower()
    elif world_device != "auto":
        req_device = world_device
    else:
        req_device = str(server_req.get("device") or "auto").strip().lower()

    req_backend = str(server_req.get("backend") or world_backend)
    req_precision = str(server_req.get("precision") or world_precision)

    resolved_device_raw = server_res.get("device") or status_session_map.get("device")
    resolved_backend_raw = server_res.get("backend") or status_session_map.get("backend")
    resolved_precision_raw = server_res.get("precision") or status_session_map.get("precision")

    requested_execution: dict[str, Any] = {
        "backend": req_backend,
        "device": req_device,
        "precision": req_precision,
    }
    resolved_execution: dict[str, Any] = {
        "backend": str(resolved_backend_raw) if resolved_backend_raw is not None else None,
        "device": str(resolved_device_raw).lower() if resolved_device_raw is not None else None,
        "precision": str(resolved_precision_raw) if resolved_precision_raw is not None else None,
    }

    forced_gpu = (
        req_device in {"gpu", "cuda"}
        or req_device.startswith("cuda:")
        or world_device in {"gpu", "cuda"}
        or str(server_req.get("device") or "").strip().lower() in {"gpu", "cuda"}
    )
    if forced_gpu and resolved_execution.get("device") == "cpu":
        raise ExecutionLaneViolationError(
            f"Execution lane violation on {target.worker_id or target.url}: "
            f"requested forced GPU execution ({req_device!r}), "
            "but worker resolved to CPU ('cpu'). Silent GPU->CPU fallback is forbidden."
        )

    provenance: dict[str, Any] = {
        "group": target.url,
        "worker_id": target.worker_id,
        "task_id": target.task_id,
        "run_id": run_id,
        "requested_execution": requested_execution,
        "resolved_execution": resolved_execution,
    }
    return run_id, provenance


# ---- input file staging & SHA-256 verification ---------------------------


def _normalize_remote_rel_path(raw: str) -> PurePosixPath:
    cleaned = raw.replace("\\", "/").strip().strip("/")
    if not cleaned:
        raise ValueError("staged remote relative path must not be empty")
    rel = PurePosixPath(cleaned)
    if any(part in {"", ".", ".."} for part in rel.parts):
        raise ValueError(f"staged remote relative path must not contain '..' or '.': {raw!r}")
    return rel


def _make_staged_item(remote_rel: PurePosixPath, content: bytes) -> _StagedFileItem:
    parent = remote_rel.parent.as_posix()
    target_dir = "" if parent == "." else parent
    return _StagedFileItem(
        remote_path=remote_rel.as_posix(),
        target_dir=target_dir,
        leaf_name=remote_rel.name,
        content=content,
        sha256=hashlib.sha256(content).hexdigest(),
    )


def _expand_source_entry(remote_rel: PurePosixPath, source: FileSource) -> list[_StagedFileItem]:
    if isinstance(source, (bytes, bytearray, memoryview)):
        return [_make_staged_item(remote_rel, bytes(source))]
    local_path = Path(source)
    if not local_path.exists():
        raise FileNotFoundError(f"staged input path does not exist: {local_path}")
    if local_path.is_dir():
        items: list[_StagedFileItem] = []
        for child in sorted(p for p in local_path.rglob("*") if p.is_file()):
            child_rel = child.relative_to(local_path).as_posix()
            full_rel = _normalize_remote_rel_path(f"{remote_rel.as_posix()}/{child_rel}")
            items.append(_make_staged_item(full_rel, child.read_bytes()))
        return items
    return [_make_staged_item(remote_rel, local_path.read_bytes())]


def _expand_file_spec(spec: Optional[FileSpec]) -> list[_StagedFileItem]:
    if spec is None:
        return []
    items: list[_StagedFileItem] = []
    if isinstance(spec, Mapping):
        for remote_key, source in spec.items():
            remote_rel = _normalize_remote_rel_path(str(remote_key))
            items.extend(_expand_source_entry(remote_rel, source))
        return items
    if isinstance(spec, Sequence) and not isinstance(spec, (str, bytes, bytearray)):
        for entry in spec:
            local_path = Path(entry)
            remote_rel = _normalize_remote_rel_path(local_path.name)
            items.extend(_expand_source_entry(remote_rel, local_path))
        return items
    raise TypeError(f"unsupported file staging specification: {spec!r}")


def _resolve_point_items(
    point_files: Optional[PointFilesSpec],
    index: int,
    point: Mapping[str, Any],
) -> list[_StagedFileItem]:
    if point_files is None:
        return []
    if callable(point_files):
        arity = _callable_positional_arity(point_files)
        spec = point_files(point) if arity == 1 else point_files(index, point)
        return _expand_file_spec(spec)
    return _expand_file_spec(point_files[index])


def _callable_positional_arity(fn: Callable[..., Any]) -> int:
    try:
        sig = inspect.signature(fn)
    except (TypeError, ValueError):
        return 2
    for param in sig.parameters.values():
        if param.kind == inspect.Parameter.VAR_POSITIONAL:
            return 3
    positional = [
        p
        for p in sig.parameters.values()
        if p.kind in (inspect.Parameter.POSITIONAL_ONLY, inspect.Parameter.POSITIONAL_OR_KEYWORD)
    ]
    return len(positional)


def _upload_staged_items(session: Any, items: Sequence[_StagedFileItem]) -> None:
    if not items:
        return
    # Group items by target_dir into bounded multipart batches.
    by_dir: dict[str, list[_StagedFileItem]] = {}
    for item in items:
        by_dir.setdefault(item.target_dir, []).append(item)

    for target_dir, group_items in by_dir.items():
        batch: list[_StagedFileItem] = []
        batch_bytes = 0
        for item in group_items:
            if batch and (
                len(batch) >= _MAX_MULTIPART_BATCH_FILES
                or batch_bytes + len(item.content) > _MAX_MULTIPART_BATCH_BYTES
            ):
                _upload_multipart_batch(session, target_dir, batch)
                batch = []
                batch_bytes = 0
            batch.append(item)
            batch_bytes += len(item.content)
        if batch:
            _upload_multipart_batch(session, target_dir, batch)


def _upload_multipart_batch(
    session: Any,
    target_dir: str,
    batch: Sequence[_StagedFileItem],
) -> None:
    boundary = f"fullmag-stage-{uuid.uuid4().hex}"
    chunks: list[bytes] = []

    # `files.rs` streams parts sequentially, so `target_dir` and `conflict_policy`
    # MUST appear before any `"file"` parts in the multipart payload.
    if target_dir:
        chunks.append(
            f'--{boundary}\r\nContent-Disposition: form-data; name="target_dir"\r\n\r\n{target_dir}\r\n'.encode(
                "utf-8"
            )
        )
    chunks.append(
        f'--{boundary}\r\nContent-Disposition: form-data; name="conflict_policy"\r\n\r\noverwrite\r\n'.encode(
            "utf-8"
        )
    )
    for item in batch:
        safe_leaf = item.leaf_name.replace('"', "_")
        header = (
            f"--{boundary}\r\n"
            f'Content-Disposition: form-data; name="file"; filename="{safe_leaf}"\r\n'
            f"Content-Type: application/octet-stream\r\n\r\n"
        ).encode("utf-8")
        chunks.append(header)
        chunks.append(item.content)
        chunks.append(b"\r\n")
    chunks.append(f"--{boundary}--\r\n".encode("utf-8"))
    body = b"".join(chunks)

    response = _post_raw_multipart(
        session=session,
        path="/v2/sessions/current/files/upload",
        body=body,
        content_type=f"multipart/form-data; boundary={boundary}",
    )
    payload = response.json()
    uploaded = payload.get("uploaded") if isinstance(payload, Mapping) else None
    if not isinstance(uploaded, list) or len(uploaded) != len(batch):
        raise ArtifactIntegrityError(
            f"Incomplete upload receipt for target_dir={target_dir!r}: "
            f"expected {len(batch)} entries, got {payload!r}"
        )

    receipt_by_rel: dict[str, Mapping[str, Any]] = {}
    for entry in uploaded:
        if isinstance(entry, Mapping):
            rel = str(entry.get("relative_path") or "").strip("/")
            if rel:
                receipt_by_rel[rel] = entry

    for idx, item in enumerate(batch):
        entry = receipt_by_rel.get(item.remote_path)
        if entry is None and idx < len(uploaded) and isinstance(uploaded[idx], Mapping):
            entry = uploaded[idx]
        reported_sha = str(entry.get("sha256") or "").strip().lower() if entry else ""
        if reported_sha != item.sha256:
            raise ArtifactIntegrityError(
                f"SHA-256 verification failed for staged file {item.remote_path!r}: "
                f"expected {item.sha256}, server reported {reported_sha!r}"
            )


def _post_raw_multipart(
    *,
    session: Any,
    path: str,
    body: bytes,
    content_type: str,
) -> HttpResponse:
    transport = session.client.transport
    validate_transport_security(transport.base_url, has_auth=bool(transport.token))
    parsed = urllib.parse.urlsplit(transport.base_url)
    scheme = parsed.scheme.lower()
    host = parsed.hostname or "127.0.0.1"
    port = parsed.port or (443 if scheme == "https" else 80)
    target = parsed.path.rstrip("/") + path

    headers: dict[str, str] = {
        "Accept": "application/json",
        "Content-Type": content_type,
        "Content-Length": str(len(body)),
        "User-Agent": "fullmag-python-live-client/1",
    }
    if transport.token:
        headers["Authorization"] = f"Bearer {transport.token}"
    if session.client.session_scope:
        headers[SESSION_SCOPE_HEADER] = session.client.session_scope

    conn: http.client.HTTPConnection
    if scheme == "https":
        conn = http.client.HTTPSConnection(
            host,
            port,
            timeout=transport.timeout,
            context=ssl.create_default_context(),
        )
    else:
        conn = http.client.HTTPConnection(host, port, timeout=transport.timeout)
    try:
        conn.request("POST", target, body=body, headers=headers)
        raw = conn.getresponse()
        payload = raw.read()
        resp_headers = {k.lower(): v for k, v in raw.getheaders()}
        response = HttpResponse(raw.status, resp_headers, payload, "POST", path)
    except (OSError, http.client.HTTPException) as error:
        raise FullmagConnectionError(transport.base_url, f"{type(error).__name__}: {error}") from error
    finally:
        conn.close()

    if response.status >= 400:
        try:
            err_body = response.json()
        except (ValueError, UnicodeDecodeError):
            err_body = response.text()
        raise error_from_response(response.status, err_body, method="POST", path=path)
    return response


# ---- output artifact download --------------------------------------------


def _collect_point_outputs(
    *,
    session: Any,
    index: int,
    point: Mapping[str, Any],
    value: Any,
    output_dir: Optional[Path],
    collect_files: Optional[CollectFilesSpec],
    excluded_inputs: set[str],
) -> dict[str, Path]:
    if output_dir is None and collect_files is None:
        return {}
    if output_dir is None:
        raise ValueError("fm.sweep(..., collect_files=...) requires output_dir=... to save artifacts")

    point_dir = output_dir / f"point_{index:04d}"
    downloaded: dict[str, Path] = {}

    if collect_files is not None:
        if callable(collect_files):
            arity = _callable_positional_arity(collect_files)
            if arity == 1:
                requested = list(collect_files(point))
            elif arity == 2:
                requested = list(collect_files(index, point))
            else:
                requested = list(collect_files(index, point, value))
        else:
            requested = list(collect_files)

        for raw_rel in requested:
            clean_rel = _normalize_remote_rel_path(str(raw_rel)).as_posix()
            leaf_files = _expand_remote_files(session, clean_rel)
            if leaf_files:
                for file_rel in leaf_files:
                    downloaded[file_rel] = _download_one_file(session, file_rel, point_dir)
            else:
                downloaded[clean_rel] = _download_one_file(session, clean_rel, point_dir)
        return downloaded

    # Auto-collect newly produced session files when output_dir is set and collect_files is omitted.
    discovered = _expand_remote_files(session, "", allow_missing_route=True)
    for file_rel in discovered:
        if file_rel not in excluded_inputs:
            downloaded[file_rel] = _download_one_file(session, file_rel, point_dir)
    return downloaded


def _expand_remote_files(
    session: Any,
    prefix: str,
    *,
    allow_missing_route: bool = False,
) -> list[str]:
    query = {"path": prefix} if prefix else None
    response = session.client.transport.request(
        "GET",
        "/v2/sessions/current/files",
        query=query,
        ok_statuses=(400, 404),
    )
    if response.status in {400, 404}:
        return [] if allow_missing_route or prefix else []
    payload = response.json()
    entries = payload.get("entries") if isinstance(payload, Mapping) else None
    if not isinstance(entries, list) or not entries:
        return []

    files: list[str] = []
    for entry in entries:
        if not isinstance(entry, Mapping):
            continue
        rel = str(entry.get("relative_path") or "").strip("/")
        if not rel:
            continue
        if entry.get("kind") == "dir":
            files.extend(_expand_remote_files(session, rel))
        else:
            files.append(rel)
    return files


def _download_one_file(session: Any, remote_rel: str, point_dir: Path) -> Path:
    normalized = _normalize_remote_rel_path(remote_rel)
    response = session.client.transport.request(
        "GET",
        "/v2/sessions/current/files/download",
        query={"path": normalized.as_posix()},
        accept="application/octet-stream, application/json",
    )
    dest = point_dir / Path(*normalized.parts)
    dest.parent.mkdir(parents=True, exist_ok=True)
    tmp_dest = dest.parent / f".{dest.name}.tmp-{uuid.uuid4().hex}"
    tmp_dest.write_bytes(response.body)
    tmp_dest.replace(dest)
    return dest
