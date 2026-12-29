#!/usr/bin/env python3
"""Prepare and measure one held magnetic live run per variant on a selected DEV API."""
from __future__ import annotations

import argparse
import ast
import hashlib
import json
import math
import re
from pathlib import Path, PurePosixPath
import time
from urllib.error import HTTPError, URLError
from urllib.parse import quote, urlencode
from urllib.request import ProxyHandler, Request, build_opener
from uuid import uuid4

from export_magnetic_texture_project import monitor_declarations
from verify_magnetic_array_session import matching_monitor
from verify_magnetic_texture_session import release_prepared_run

LIVE = "/sessions/current/analysis/textures"
STATUS = "/sessions/current/simulation/solver/status"
COMMAND = "/sessions/current/simulation/commands"
SCHEMA = "fullmag.magnetic_live_performance.v1"
VARIANTS = ("off", "preview", "tracks")


def digest(data: bytes) -> str:
    return hashlib.sha256(data).hexdigest()


def write_new(path: Path, data: str) -> None:
    with path.open("x", encoding="utf-8") as out:
        out.write(data)


def require_held_model(source: bytes) -> str:
    """Return the explicitly requested FDM device after checking the held model."""
    tree = ast.parse(source.decode("utf-8"))
    expected = {"study.engine": ["fdm"], "study.mode": ["strict"], "study.wait_for_solve": [True]}
    found = {name: [] for name in (*expected, "study.device")}
    for node in tree.body:
        if isinstance(node, ast.Expr) and isinstance(node.value, ast.Call):
            call = node.value
            if isinstance(call.func, ast.Attribute):
                name = ast.unparse(call.func)
                if name in found:
                    found[name].append(call)
    for name, args in expected.items():
        if len(found[name]) != 1 or [ast.literal_eval(a) for a in found[name][0].args] != args:
            raise ValueError(f"Expected one explicit {name}{tuple(args)}")
    if len(found["study.device"]) != 1:
        raise ValueError("Expected one explicit study.device")
    device = found["study.device"][0]
    args = [ast.literal_eval(a) for a in device.args]
    if args not in (["cpu"], ["gpu"]) or [(kw.arg, ast.literal_eval(kw.value)) for kw in device.keywords] != [("precision", "double")]:
        raise ValueError("The benchmark requires explicit CPU or GPU double precision")
    return args[0]


def workload_contract(source: bytes) -> dict | None:
    """Optional declared workload bounds for the 512-cell qualification model."""
    tree = ast.parse(source.decode("utf-8"))
    names = {"BENCHMARK_GRID_SHAPE", "EXPECTED_CORES"}
    values = {}
    for node in tree.body:
        if isinstance(node, ast.Assign) and len(node.targets) == 1 and isinstance(node.targets[0], ast.Name):
            name = node.targets[0].id
            if name in names:
                if name in values:
                    raise ValueError("Duplicate benchmark workload declaration")
                values[name] = ast.literal_eval(node.value)
    if not values:
        return None
    if set(values) != names:
        raise ValueError("Incomplete benchmark workload declaration")
    shape, cores = values["BENCHMARK_GRID_SHAPE"], values["EXPECTED_CORES"]
    if (not isinstance(shape, (tuple, list)) or len(shape) != 3
            or any(type(n) is not int or n < 1 for n in shape)
            or type(cores) is not int or cores < 1):
        raise ValueError("Invalid benchmark workload declaration")
    return {"grid_shape": list(shape), "expected_cores": cores}


def check_workload_schedule(source: bytes, steps: int, sample_steps: int) -> dict | None:
    workload = workload_contract(source)
    if workload:
        if steps < sample_steps or sample_steps < 1 or steps % sample_steps:
            raise ValueError("Invalid workload sample schedule")
        frames = steps // sample_steps + 1
        raw_bytes = math.prod(workload["grid_shape"]) * 24 * frames
        # Count both the live spool and the independently saved magnetization.
        # This is a raw-payload estimate, excluding metadata and temporary files.
        if frames > 9 or 2 * raw_bytes > 100_000_000:
            raise ValueError("Workload exceeds the 100 MB combined raw field estimate")
        workload.update(expected_frames=frames, raw_spool_bytes=raw_bytes,
                        raw_spool_and_saved_m_bytes=2 * raw_bytes)
    return workload


def render(source: bytes, variant: str, server_dir: str, steps: int, sample_steps: int) -> str:
    if variant not in VARIANTS or steps < sample_steps or sample_steps < 1 or steps % sample_steps:
        raise ValueError("Invalid variant or step counts")
    root = PurePosixPath(server_dir)
    if not root.is_absolute() or ".." in root.parts or not root.is_relative_to("/opt/fullmag/script-output"):
        raise ValueError("Server output must be under /opt/fullmag/script-output")
    require_held_model(source)
    check_workload_schedule(source, steps, sample_steps)
    text = source.decode("utf-8")
    tree = ast.parse(text)
    lines = source.splitlines(keepends=True)
    offsets = [0]
    for line in lines:
        offsets.append(offsets[-1] + len(line))
    edits = []

    def replace(node, value):
        edits.append((offsets[node.lineno - 1] + node.col_offset,
                      offsets[node.end_lineno - 1] + node.end_col_offset, value.encode("utf-8")))

    if (tree.body and isinstance(tree.body[0], ast.Expr)
            and isinstance(tree.body[0].value, ast.Constant)
            and isinstance(tree.body[0].value.value, str)):
        replace(tree.body[0], repr(f"Generated {variant} live benchmark, {steps} steps, sample every {sample_steps} steps."))
    assignments = {}
    calls = {}
    for node in tree.body:
        if isinstance(node, ast.Assign) and len(node.targets) == 1 and isinstance(node.targets[0], ast.Name):
            assignments.setdefault(node.targets[0].id, []).append(node)
        if isinstance(node, ast.Expr) and isinstance(node.value, ast.Call):
            call = node.value
            if isinstance(call.func, ast.Attribute):
                calls.setdefault(ast.unparse(call.func), []).append((node, call))
    def one(name):
        found = calls.get(name, [])
        if len(found) != 1:
            raise ValueError(f"Expected one top-level {name} call")
        return found[0]

    for name in ("RUN_DURATION_S", "SAMPLE_PERIOD_S"):
        if len(assignments.get(name, [])) != 1:
            raise ValueError(f"Expected one {name} assignment")
    _, solver = one("study.solver")
    dt_nodes = [kw.value for kw in solver.keywords if kw.arg == "fix_dt"]
    if len(dt_nodes) != 1:
        raise ValueError("A fixed solver timestep is required")
    dt = ast.literal_eval(dt_nodes[0])
    if not isinstance(dt, (int, float)) or not math.isfinite(dt) or dt <= 0:
        raise ValueError("Invalid solver timestep")
    replace(assignments["RUN_DURATION_S"][0].value, repr(steps * dt))
    replace(assignments["SAMPLE_PERIOD_S"][0].value, repr(sample_steps * dt))
    storage, _ = one("study.storage")
    replace(storage, f'study.storage(output_dir={str(root / ("magnetic_live_" + variant + ".zarr"))!r}, '
                     'data_format="zarr", existing_output="error")')
    monitor, call = one("study.monitors.add_textures")
    if len(monitor_declarations(source)) != 1:
        raise ValueError("Expected exactly one authored texture monitor")
    if variant == "off":
        replace(monitor, "pass")
    else:
        policies = [kw.value for kw in call.keywords if kw.arg == "storage"]
        if len(policies) != 1:
            raise ValueError("Expected an explicit monitor storage policy")
        replace(policies[0], repr(variant))
    if "study.wait_for_solve" not in calls:
        raise ValueError("The source must hold for Solve")
    result = source
    for start, end, value in sorted(edits, reverse=True):
        result = result[:start] + value + result[end:]
    ast.parse(result.decode("utf-8"))
    return result.decode("utf-8")


def prepare(source: Path, output: Path, server_dir: str, steps: int, sample_steps: int) -> dict:
    raw = source.read_bytes()
    variants = {v: render(raw, v, server_dir, steps, sample_steps) for v in VARIANTS}
    output.mkdir(parents=True, exist_ok=True)
    manifest_path = output / "magnetic_live_benchmark.json"
    files = {v: output / f"magnetic_live_{v}.py" for v in VARIANTS}
    if any(p.exists() for p in [manifest_path, *files.values()]):
        raise ValueError("Choose a new output directory or remove the previous outputs explicitly")
    manifest = dict(schema=SCHEMA, source_sha256=digest(raw), steps=steps, sample_steps=sample_steps,
                    variants={v: dict(file=files[v].name, sha256=digest(variants[v].encode()),
                                      output=str(PurePosixPath(server_dir) / f"magnetic_live_{v}.zarr"))
                              for v in VARIANTS})
    manifest["requested_device"] = require_held_model(raw)
    manifest["workload"] = check_workload_schedule(raw, steps, sample_steps)
    for v in VARIANTS:
        write_new(files[v], variants[v])
    write_new(manifest_path, json.dumps(manifest, indent=2, allow_nan=False) + "\n")
    return manifest


class ApiError(RuntimeError):
    def __init__(self, status, message):
        super().__init__(message)
        self.status = status


class SessionAPI:
    def __init__(self, port: int):
        if not 1 <= port <= 65535:
            raise ValueError("Invalid API port")
        self.base = f"http://127.0.0.1:{port}/v2"
        self.opener = build_opener(ProxyHandler({}))
        self.scope = None

    def request(self, path, method="GET", body=None):
        headers = {"Accept": "application/json", "Cache-Control": "no-store"}
        if self.scope:
            headers["x-fullmag-session-scope"] = self.scope
        data = None
        if body is not None:
            data = json.dumps(body, allow_nan=False).encode()
            headers["Content-Type"] = "application/json"
        try:
            with self.opener.open(Request(self.base + path, data=data, method=method, headers=headers),
                                  timeout=30) as response:
                raw = response.read()
                return json.loads(raw), len(raw)
        except HTTPError as exc:
            detail = exc.read(2048).decode(errors="replace")
            error = ApiError(exc.code, f"{method} {path}: {detail}")
            try:
                payload = json.loads(detail)
            except ValueError:
                payload = None
            if isinstance(payload, dict):
                error.api_code = payload.get("code")
            raise error from exc
        except URLError as exc:
            raise RuntimeError(f"{method} {path}: {exc}") from exc

    def identity(self):
        session = self.request("/sessions/current/status")[0]["session"]
        return {k: session[k] for k in ("session_id", "session_epoch", "request_scope_epoch")}

    def bind(self, session):
        self.scope = urlencode(dict(session=session["session_id"], epoch=session["session_epoch"],
                                    request_scope_epoch=session["request_scope_epoch"]), quote_via=quote)


def percentiles(values):
    if not values:
        return {"count": 0, "p50_ms": None, "p95_ms": None}
    values = sorted(values)
    def percentile(p):
        index = (len(values) - 1) * p
        lo, hi = math.floor(index), math.ceil(index)
        return values[lo] + (values[hi] - values[lo]) * (index - lo)
    return {"count": len(values), "p50_ms": percentile(.5), "p95_ms": percentile(.95)}


def checked_frame(frame, monitor, owner, session, sequence, previous, device="cpu"):
    if (frame.get("session_id") != session["session_id"]
            or frame.get("session_epoch") != owner["session_epoch"]
            or frame.get("monitor_id") != monitor["monitor_id"]
            or (frame.get("support") or {}).get("object_id") != monitor["object_id"]
            or frame.get("sequence") != sequence or frame.get("time_kind") != "physical_time"):
        raise ValueError("Frame identity or physical clock mismatch")
    t, step = frame.get("source_time_s"), frame.get("source_step")
    if not isinstance(t, (int, float)) or not math.isfinite(t) or t < 0 or type(step) is not int or step < 0:
        raise ValueError("Invalid frame clock")
    if previous and (t <= previous["time_s"] or step <= previous["step"]):
        raise ValueError("Nonmonotonic frame clock")
    execution = (frame.get("provenance") or {}).get("resolved_execution") or {}
    if (execution.get("backend"), execution.get("device"), execution.get("lossy_fallback_used")) != ("fdm", device, False):
        raise ValueError(f"Unexpected execution: {execution}")
    if execution.get("precision") not in (None, "double") or execution.get("mode") not in (None, "strict"):
        raise ValueError(f"Unexpected precision or mode: {execution}")
    return {"time_s": t, "step": step}


def handoff_latency(frame):
    """Milliseconds on the common host clock, or None when unavailable or invalid."""
    start, end = frame.get("handoff_unix_ms"), frame.get("published_at_unix_ms")
    return end - start if type(start) is int and type(end) is int and 0 < start <= end else None


def source_rate(frames):
    """Source-time rate over observed handoffs, excluding an unmeasurable interval."""
    if len(frames) < 2:
        return None
    first, last = frames[0], frames[-1]
    a, b = first.get("handoff_unix_ms"), last.get("handoff_unix_ms")
    if type(a) is not int or type(b) is not int or a <= 0 or b <= a:
        return None
    elapsed = (b - a) / 1000
    return {"wall_s": elapsed, "physical_ps_per_wall_s": (last["time_s"] - first["time_s"]) * 1e12 / elapsed,
            "source_steps_per_wall_s": (last["step"] - first["step"]) / elapsed,
            "handoff_frames_per_wall_s": (len(frames) - 1) / elapsed}


def measure(api, source: bytes, variant: str, timeout: float, poll: float, telemetry: bool,
            clock=time.monotonic, sleep=time.sleep, report=None, expected_steps=None, sample_steps=None,
            *, script_path: Path, result_dir=None, accepted_runs_dir=None):
    if variant not in VARIANTS or not all(math.isfinite(x) and x > 0 for x in (timeout, poll)):
        raise ValueError("Invalid measurement parameters")
    if (expected_steps is None) != (sample_steps is None) or (
            expected_steps is not None and (sample_steps < 1 or expected_steps < sample_steps
                                            or expected_steps % sample_steps)):
        raise ValueError("Invalid expected step schedule")
    result = report if report is not None else {}
    result.update(schema=SCHEMA, variant=variant, source_sha256=digest(source), frames=[], telemetry=[],
                  missing_sequences=[], monitor_warnings=[], status="incomplete")
    declared = monitor_declarations(source)
    if (variant == "off" and declared) or (variant != "off" and len(declared) != 1):
        raise ValueError("Variant does not match the source monitor declaration")
    device = require_held_model(source)
    workload = (check_workload_schedule(source, expected_steps, sample_steps)
                if expected_steps is not None else workload_contract(source))
    result["requested_device"] = device
    result["workload"] = workload
    monitor = None
    if declared:
        d = declared[0]
        if d.get("storage") != variant:
            raise ValueError("Monitor storage policy does not match variant")
        support = dict(d.get("support") or {})
        obj = support.pop("object_id", None)
        if not obj or not d.get("stage_id"):
            raise ValueError("An explicit object and stage are required")
        monitor = dict(monitor_id=d["monitor_id"], stage_id=d["stage_id"], object_id=obj,
                       support=support, every_s=d["every_s"],
                       texture_family=(d.get("config") or {}).get("texture_family", "auto"))
    session = api.identity()
    api.bind(session)
    result["session"] = session
    stored = api.request("/sessions/current/model/script")[0]
    if stored.get("source_sha256") != digest(source) or stored.get("source", "").encode() != source:
        raise ValueError("The active model differs from the selected script")
    status = api.request(STATUS)[0]
    if status.get("is_busy") or not status.get("can_accept_commands") or status.get("step_index", 0) not in (0, None):
        raise ValueError("The active model must be waiting for its first Solve")
    initial_run_id = status.get("run_id")
    live = api.request(LIVE)[0]
    if live.get("session_id") != session["session_id"] or type(live.get("session_epoch")) is not int:
        raise ValueError("Invalid live owner")
    if live.get("subscriptions"):
        raise ValueError("Existing subscriptions would contaminate the benchmark")
    owner = {k: live[k] for k in ("session_id", "session_epoch")}
    sub = None
    request_times, discovery_times, handoff_times = [], [], []
    last_frame = None
    busy_seen = False
    run_id = None
    max_step = 0
    last_telemetry = -math.inf
    started = None
    solver_finished = None
    try:
        if monitor:
            sub, _ = api.request(LIVE + "/subscriptions", "POST", {
                **{k: monitor[k] for k in ("monitor_id", "object_id", "stage_id", "support", "texture_family")},
                "analysis_device": "cpu", "storage_policy": variant, "config": {"every_s": monitor["every_s"]},
                "idempotency_key": uuid4().hex,
            })
            if any(sub.get(k) != v for k, v in owner.items()) or sub.get("monitor_id") != monitor["monitor_id"]:
                raise ValueError("Subscription ownership changed")
        if api.identity() != session:
            raise ValueError("Session changed before Solve")
        started = clock()
        def request(*args):
            return api.request(*args)[0]

        command = release_prepared_run(request, api.identity, session, initial_run_id, script_path,
                                       digest(source), time.monotonic() + timeout)
        result["command"] = command
        if not command.get("accepted"):
            raise RuntimeError(f"Solve rejected: {command}")
        while True:
            if clock() - started > timeout:
                raise TimeoutError("Solve or frame collection exceeded timeout; the solver may still be running")
            if api.identity() != session:
                raise ValueError("Session changed during measurement")
            status = api.request(STATUS)[0]
            current_run = status.get("run_id")
            if (device == "gpu" and not busy_seen and not status.get("is_busy")
                    and current_run and (current_run != initial_run_id
                        or (status.get("runtime_state") in ("completed", "awaiting_command")
                            and command.get("command_id")))):
                # A short GPU solve can finish between two polls. Require the
                # new run's terminal record before treating it as observed.
                record = api.request("/sessions/current/simulation/runs/" + quote(current_run, safe=""))[0]
                if (record.get("run_id") == current_run and record.get("session_id") == session["session_id"]
                        and record.get("status") == "completed" and type(record.get("total_steps")) is int
                        and record["total_steps"] > 0):
                    busy_seen, run_id = True, current_run
                    # The run resource counts authored stages. Accepted solver steps
                    # must come from the stage telemetry or the worker's step clock.
            if status.get("is_busy"):
                if not current_run:
                    raise ValueError("Busy solver has no run identity")
                if run_id is not None and current_run != run_id:
                    raise ValueError("Solver run changed")
                busy_seen, run_id = True, current_run
            if run_id is not None and current_run != run_id:
                raise ValueError("Solver run changed or disappeared")
            if run_id is not None:
                step = status.get("step_index")
                if type(step) is int:
                    max_step = max(max_step, step)
            if telemetry and clock() - last_telemetry >= 1:
                last_telemetry = clock()
                for kind in ("cpu", "gpu"):
                    try:
                        value, _ = api.request("/sessions/current/diagnostics/" + kind)
                        result["telemetry"].append(dict(kind=kind, elapsed_s=clock() - started, data=value))
                    except (RuntimeError, ValueError) as exc:
                        result["telemetry"].append(dict(kind=kind, elapsed_s=clock() - started, error=str(exc)))
            latest = None
            if monitor:
                live = api.request(LIVE)[0]
                discovered = clock()
                if any(live.get(k) != v for k, v in owner.items()):
                    raise ValueError("Live owner changed")
                current = matching_monitor(live.get("monitors", []), monitor)
                if current:
                    if current.get("warnings"):
                        result["monitor_warnings"].extend(current["warnings"])
                    latest = current.get("latest_sequence")
                    result["reported_dropped_frames"] = max(result.get("reported_dropped_frames", 0),
                                                             current.get("dropped_frame_count", 0))
                    result["reported_gaps"] = max(result.get("reported_gaps", 0), current.get("gap_count", 0))
                next_seq = result.get("next_sequence", 0)
                if type(latest) is int and latest >= next_seq:
                    # Only the last 256 computed frames remain addressable.
                    first = max(next_seq, latest - 255)
                    result["missing_sequences"].extend(range(next_seq, first))
                    for seq in range(first, latest + 1):
                        key = quote(monitor["monitor_id"], safe="")
                        before = clock()
                        try:
                            frame, size = api.request(f"{LIVE}/{key}/frames/{key}-f{seq:06d}")
                        except ApiError as exc:
                            if exc.status != 404:
                                raise
                            result["missing_sequences"].append(seq)
                            continue
                        response_received = clock()
                        clock_info = checked_frame(frame, monitor, owner, session, seq, last_frame, device)
                        # Recheck the session fence before accepting a fetched frame.
                        if api.identity() != session:
                            raise ValueError("Session changed while fetching frames")
                        after = clock()
                        last_frame = clock_info
                        request_times.append((response_received - before) * 1000)
                        discovery_times.append((after - discovered) * 1000)
                        latency = handoff_latency(frame)
                        if latency is not None:
                            handoff_times.append(latency)
                        detections = frame.get("detections")
                        count = len(detections) if isinstance(detections, list) else None
                        result["frames"].append(dict(sequence=seq, **clock_info, json_bytes=size,
                            handoff_unix_ms=frame.get("handoff_unix_ms"),
                            published_at_unix_ms=frame.get("published_at_unix_ms"),
                            handoff_to_publication_ms=latency, detected_cores=count,
                            request_ms=request_times[-1], discovery_to_response_ms=discovery_times[-1]))
                    result["next_sequence"] = latest + 1
            if busy_seen and not status.get("is_busy"):
                if status.get("runtime_status_code") in ("error", "failed", "cancelled", "canceling"):
                    raise ValueError(f"Solver did not complete successfully: {status}")
                if solver_finished is None:
                    solver_finished = clock()
                    result["solver_final_status"] = status
                # A completed solver may still have frames queued for analysis.
                drained = (not monitor or expected_steps is None or
                           (last_frame is not None and last_frame["step"] >= expected_steps - 1))
                if drained:
                    if device == "gpu":
                        actual = api.request("/sessions/current/simulation/runs/" + quote(run_id, safe=""))[0]
                        if (actual.get("run_id") != run_id or actual.get("session_id") != session["session_id"]
                                or actual.get("status") != "completed" or type(actual.get("total_steps")) is not int):
                            raise ValueError("Completed run record is unavailable or belongs to another session")
                        if workload and result_dir is not None:
                            from prepare_magnetic_waveguide_smoke import resolve_run
                            store = resolve_run(result_dir, {"run_id": run_id})
                            result["saved_workload"] = verify_saved_workload(
                                store.parent, workload, source_sha256=digest(source),
                                accepted_runs_dir=accepted_runs_dir, run_id=run_id, owner=session)
                            max_step = result["saved_workload"]["accepted_steps"]
                        else:
                            perf = api.request("/sessions/current/diagnostics/performance")[0]
                            if perf.get("run_id") != run_id or type(perf.get("step_index")) is not int:
                                raise ValueError("Solver step telemetry belongs to another run or is unavailable")
                            max_step = perf["step_index"]
                    result["elapsed_wall_s"] = solver_finished - started
                    result["drain_wall_s"] = clock() - solver_finished
                    result["run_id"] = run_id
                    result["observed_max_step"] = max_step
                    result["end_to_end_steps_per_s"] = (max_step / (solver_finished - started)
                                                       if solver_finished > started else None)
                    if max_step <= 0:
                        raise ValueError("No completed solver steps were observed")
                    if monitor and not result["frames"]:
                        raise ValueError("No live frames were acquired")
                    if expected_steps is not None and abs(max_step - expected_steps) > 1:
                        raise ValueError(f"Expected {expected_steps} steps, observed {max_step}")
                    missing_steps = []
                    if monitor and expected_steps is not None:
                        observed = [f["step"] for f in result["frames"]]
                        missing_steps = [step for step in range(0, expected_steps + 1, sample_steps)
                                         if not any(abs(actual - step) <= 1 for actual in observed)]
                    result["missing_expected_sample_steps"] = missing_steps
                    if workload and monitor:
                        result["core_count_mismatches"] = [
                            {"sequence": f["sequence"], "detected": f["detected_cores"]}
                            for f in result["frames"] if f["detected_cores"] != workload["expected_cores"]
                        ]
                    result["coverage_complete"] = (not result["missing_sequences"] and not missing_steps
                        and not result.get("core_count_mismatches")
                        and (not workload or not monitor or len(handoff_times) == len(result["frames"]))
                        and not result["monitor_warnings"] and not result.get("reported_gaps", 0)
                        and not result.get("reported_dropped_frames", 0))
                    result["status"] = "complete" if result["coverage_complete"] else "partial"
                    if device == "gpu":
                        lane = {k: actual.get(k) for k in ("resolved_backend", "resolved_device",
                                "resolved_precision", "resolved_mode", "resolved_fallback")}
                        result["resolved_execution"] = lane
                        if (lane["resolved_backend"], lane["resolved_device"], lane["resolved_precision"],
                            lane["resolved_mode"], lane["resolved_fallback"]) != ("fdm", "gpu", "double", "strict", None):
                            raise ValueError(f"GPU execution not proven: {lane}")
                    try:
                        performance, _ = api.request("/sessions/current/diagnostics/performance")
                        if performance.get("run_id") != run_id:
                            raise ValueError("Performance telemetry belongs to another run or is unavailable")
                        result["run_performance"] = performance
                        first, last = performance.get("first_step_index"), performance.get("step_index")
                        elapsed = performance.get("elapsed_monotonic_ns")
                        result["worker_observed_steps_per_s"] = (
                            (last - first) * 1e9 / elapsed
                            if type(first) is int and type(last) is int and last >= first
                            and isinstance(elapsed, (int, float)) and elapsed > 0 else None)
                    except (RuntimeError, ValueError) as exc:
                        result["run_performance_unavailable"] = str(exc)
                    if api.identity() != session:
                        raise ValueError("Session changed while reading performance telemetry")
                    break
            sleep(poll)
    finally:
        if sub is not None:
            try:
                if api.identity() == session:
                    api.request(LIVE + "/subscriptions/" + quote(sub["subscription_id"], safe=""), "DELETE")
                else:
                    result["cleanup_warning"] = "Session changed; subscription was not deleted"
            except (RuntimeError, ValueError) as exc:
                result["cleanup_warning"] = str(exc)
        result["handoff_to_publication_latency"] = percentiles(handoff_times)
        result["frames_without_handoff_latency"] = len(result["frames"]) - len(handoff_times)
        result["observed_source_rate"] = source_rate(result["frames"])
        result["frame_request_latency"] = percentiles(request_times)
        result["discovery_to_response_latency"] = percentiles(discovery_times)
        result["frame_json_bytes"] = sum(f["json_bytes"] for f in result["frames"])
    return result


def directory_bytes(path: Path) -> int:
    if path.is_symlink() or not path.is_dir():
        raise ValueError("Result directory must be a real directory")
    total = 0
    for item in path.rglob("*"):
        if not item.is_symlink() and item.is_file():
            total += item.stat().st_size
    return total


def check_result_target(script: Path, directory: Path, output: str) -> None:
    """Bind the host path to the sibling archive generated by this variant."""
    expected = script.with_suffix(".zarr")
    target = PurePosixPath(output)
    if (directory.is_symlink() or directory.resolve() != expected.resolve()
            or target.name != expected.name or ".." in target.parts
            or not target.is_relative_to("/opt/fullmag/script-output")):
        raise ValueError("The result must be the prepared script's sibling Zarr archive")
    if directory.exists():
        raise ValueError("Result directory already exists. Prepare a new run instead.")


def check_accepted_source(directory: Path, attempt: Path, run_id: str, owner: dict, expected: str) -> dict:
    """Bind the startup script to the same API epoch, accepted run and saved project."""
    if (not isinstance(run_id, str) or not re.fullmatch(r"run-live-[0-9a-f]+", run_id)
            or not isinstance(expected, str) or not re.fullmatch(r"[a-f0-9]{64}", expected)
            or attempt.parent.name != run_id or attempt.is_symlink() or attempt.parent.is_symlink()
            or directory.is_symlink() or (directory / run_id).is_symlink()):
        raise ValueError("Invalid accepted run identity or path")
    index = re.fullmatch(r"propagate-attempt-([1-9][0-9]*)", attempt.name)
    if not index:
        raise ValueError("Expected the accepted propagation attempt")

    def read_small(path):
        if path.is_symlink() or not path.is_file() or path.stat().st_size > 16 * 1024**2:
            raise ValueError("Missing or oversized accepted run metadata")
        return path.read_bytes()

    raw = read_small(directory / run_id / "run_intent.json")
    saved_raw = read_small(attempt / "fullmag-run.json")
    try:
        intent, saved = json.loads(raw), json.loads(saved_raw)
        spec = intent["specification"]
        workspace = spec["parameters"]["live_workspace"]
        command = workspace["command"]
        definition = spec["snapshot"]["definition_sha256"]
        resolved = saved["resolved"]
        valid = (
            intent["schema_version"] == "run_intent.v1"
            and intent["run_id"] == spec["run_id"] == run_id
            and workspace["session_id"] == owner["session_id"]
            and type(workspace["session_epoch"]) is int
            and owner["request_scope_epoch"] == f"{workspace['api_instance_id']}:{workspace['session_epoch']}"
            and command["kind"] == "startup_script"
            and workspace["startup_source_sha256"] == command["source_sha256"] == expected
            and saved["schema"] == "fullmag.run_manifest.v1" and saved["status"] == "completed"
            and saved["run_id"] == f"{run_id}-{index.group(1)}"
            and saved["source"]["kind"] == "project" and re.fullmatch(r"[0-9a-f]{64}", definition)
            and saved["source"]["sha256"] == intent["definition_object_ref"] == definition
            and (resolved["backend"], resolved["device"], resolved["mode"], resolved["precision"])
            == ("fdm", "gpu", "strict", "double"))
    except (KeyError, TypeError) as exc:
        raise ValueError("Incomplete accepted GPU run identity") from exc
    if not valid:
        raise ValueError("Accepted GPU run differs from the measured script, session or project")
    return {"script_sha256": expected, "definition_sha256": definition,
            "run_intent_sha256": digest(raw), "run_manifest_sha256": digest(saved_raw)}


def verify_saved_workload(path: Path, workload: dict, *, source_sha256=None,
                          accepted_runs_dir=None, run_id=None, owner=None) -> dict:
    """Check the actual saved FDM grid and frame count using only Zarr metadata."""
    if path.is_symlink() or not path.is_dir():
        raise ValueError("Result directory must be a real directory")
    stage = path / "main.zarr/stages/stage_0000_propagate"
    def read_metadata(file):
        if file.is_symlink() or not file.is_file() or file.stat().st_size > 16 * 1024**2:
            raise ValueError(f"Missing or oversized result metadata: {file}")
        return json.loads(file.read_bytes())
    manifest = read_metadata(stage / "manifest.json")
    layout = (manifest.get("provenance") or {}).get("layout") or {}
    if (manifest.get("complete") is not True or layout.get("backend") != "fdm"
            or layout.get("grid_cells") != workload["grid_shape"]):
        raise ValueError("Saved stage is incomplete or its FDM grid differs from the workload")
    array = read_metadata(stage / "fields/m/.zarray")
    # Stage autosave Zarr stores each sample as one flattened component-major row.
    expected = [workload["expected_frames"], 3 * math.prod(workload["grid_shape"])]
    if array.get("shape") != expected or array.get("dtype") not in ("<f8", "=f8"):
        raise ValueError(f"Unexpected saved magnetization layout: {array.get('shape')}, {array.get('dtype')}")
    observed = {"grid_shape": layout["grid_cells"], "magnetization_shape": array["shape"], "dtype": array["dtype"]}
    if source_sha256 is not None:
        provenance = manifest["provenance"]
        counters = provenance.get("fdm_gpu_step_transaction_telemetry") or {}
        steps = counters.get("accepted_step_index")
        # A startup script resolved through a project may carry the script digest
        # only in run_intent.json. Never substitute it for a conflicting digest.
        bound = provenance.get("source_hash") == source_sha256
        if provenance.get("source_hash") is None and accepted_runs_dir is not None:
            observed["accepted_source"] = check_accepted_source(
                accepted_runs_dir, path, run_id, owner, source_sha256)
            bound = True
        if (not bound
                or provenance.get("execution_engine") not in ("fdm_cuda", "cuda_fdm")
                or counters.get("accounting_valid") is not True
                or type(steps) is not int or steps < 1):
            raise ValueError("Missing or mismatched GPU script and accepted step counters")
        observed.update(accepted_steps=steps, transfer_counts=(
            provenance.get("fdm_gpu_execution_receipt") or {}).get("transfer_counts"))
    return observed


def compare_reports(reports):
    """Compare completed, distinct runs from the same prepared workload, offline."""
    if set(reports) != set(VARIANTS):
        raise ValueError("Provide one report per variant")
    base = reports["off"]
    for variant, report in reports.items():
        if (report.get("schema") != SCHEMA or report.get("variant") != variant
                or report.get("status") != "complete" or not report.get("run_id")
                or report.get("manifest") != base.get("manifest")
                or report.get("requested_device") != base.get("requested_device")
                or report.get("workload") != base.get("workload")
                or report.get("expected_steps") != base.get("expected_steps")
                or report.get("sample_steps") != base.get("sample_steps")):
            raise ValueError("Reports must be complete, distinct runs of the same manifest")
    if len({r["run_id"] for r in reports.values()}) != len(VARIANTS):
        raise ValueError("Reports reuse a run identity")
    baseline = base.get("worker_observed_steps_per_s")
    if not isinstance(baseline, (int, float)) or baseline <= 0:
        raise ValueError("Baseline worker throughput is unavailable")
    comparison = {}
    for variant in VARIANTS:
        report = reports[variant]
        rate = report.get("worker_observed_steps_per_s")
        if not isinstance(rate, (int, float)) or rate <= 0:
            raise ValueError(f"{variant} worker throughput is unavailable")
        comparison[variant] = {
            "worker_observed_steps_per_s": rate,
            "time_overhead_percent_at_equal_steps": (baseline / rate - 1) * 100,
            "handoff_to_publication_latency": report.get("handoff_to_publication_latency"),
            "observed_source_rate": report.get("observed_source_rate"),
            "result_directory_bytes": report.get("result_directory_bytes"),
        }
    return comparison


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    commands = parser.add_subparsers(dest="action", required=True)
    p = commands.add_parser("prepare", help="Create three standalone held scripts and a manifest")
    p.add_argument("--source", type=Path, required=True)
    p.add_argument("--output-dir", type=Path, required=True)
    p.add_argument("--server-output-dir", required=True)
    p.add_argument("--steps", type=int, default=600)
    p.add_argument("--sample-steps", type=int, default=100)
    r = commands.add_parser("run", help="Solve exactly one selected, already held script")
    r.add_argument("--manifest", type=Path, required=True)
    r.add_argument("--variant", choices=VARIANTS, required=True)
    r.add_argument("--port", type=int, required=True)
    r.add_argument("--report", type=Path, required=True)
    r.add_argument("--timeout", type=float, default=180)
    r.add_argument("--poll", type=float, default=.1)
    r.add_argument("--telemetry", action="store_true")
    r.add_argument("--result-dir", type=Path, help="Optional host-visible result directory for byte count")
    r.add_argument("--accepted-runs-dir", type=Path,
                   help="Selected session-store/runs directory for startup-script evidence")
    c = commands.add_parser("compare", help="Compare three completed reports offline")
    for variant in VARIANTS:
        c.add_argument("--" + variant, type=Path, required=True)
    args = parser.parse_args()
    if args.action == "compare":
        reports = {v: json.loads(getattr(args, v).read_bytes()) for v in VARIANTS}
        print(json.dumps(compare_reports(reports), indent=2, allow_nan=False))
        return 0
    if args.action == "prepare":
        prepare(args.source, args.output_dir, args.server_output_dir, args.steps, args.sample_steps)
        return 0
    if args.report.exists():
        parser.error("Use a new report path")
    manifest = json.loads(args.manifest.read_bytes())
    if manifest.get("schema") != SCHEMA:
        parser.error("Unsupported manifest")
    item = manifest["variants"][args.variant]
    if Path(item["file"]).name != item["file"]:
        parser.error("Invalid source filename")
    source = (args.manifest.parent / item["file"]).read_bytes()
    if digest(source) != item["sha256"]:
        parser.error("Prepared source has changed")
    if workload_contract(source) and not args.result_dir:
        parser.error("The bounded workload requires --result-dir to verify the saved grid")
    if args.result_dir:
        check_result_target(args.manifest.parent / item["file"], args.result_dir, item["output"])
    result = {"manifest": str(args.manifest), "expected_steps": manifest["steps"],
              "sample_steps": manifest["sample_steps"], "server_output": item["output"]}
    try:
        measure(SessionAPI(args.port), source, args.variant, args.timeout, args.poll, args.telemetry,
                report=result, expected_steps=manifest["steps"], sample_steps=manifest["sample_steps"],
                script_path=args.manifest.parent / item["file"], result_dir=args.result_dir,
                accepted_runs_dir=args.accepted_runs_dir)
        if args.result_dir:
            result["result_directory_bytes"] = directory_bytes(args.result_dir)
            if result.get("workload") and not result.get("saved_workload"):
                raise ValueError("No matching completed stage archive was verified")
    except (RuntimeError, ValueError, TimeoutError, OSError) as exc:
        result["status"] = "failed"
        result["error"] = str(exc)
    write_new(args.report, json.dumps(result, indent=2, allow_nan=False) + "\n")
    print(json.dumps({key: result.get(key) for key in (
        "status", "variant", "observed_max_step", "end_to_end_steps_per_s",
        "elapsed_wall_s", "drain_wall_s", "worker_observed_steps_per_s", "frame_request_latency",
        "discovery_to_response_latency", "handoff_to_publication_latency", "frames_without_handoff_latency",
        "observed_source_rate", "core_count_mismatches", "resolved_execution",
        "missing_sequences", "missing_expected_sample_steps",
        "frame_json_bytes", "result_directory_bytes")}, allow_nan=False))
    print("Report:", args.report)
    return 0 if result["status"] == "complete" else 1


if __name__ == "__main__":
    raise SystemExit(main())
