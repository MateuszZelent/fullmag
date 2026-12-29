#!/usr/bin/env python3
"""Prepare and measure one held magnetic live run per variant on a selected DEV API."""
from __future__ import annotations

import argparse
import ast
import hashlib
import json
import math
from pathlib import Path, PurePosixPath
import time
from urllib.error import HTTPError, URLError
from urllib.parse import quote, urlencode
from urllib.request import ProxyHandler, Request, build_opener
from uuid import uuid4

from export_magnetic_texture_project import monitor_declarations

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


def require_held_cpu_model(source: bytes) -> None:
    tree = ast.parse(source.decode("utf-8"))
    expected = {"study.engine": ["fdm"], "study.device": ["cpu"],
                "study.mode": ["strict"], "study.wait_for_solve": [True]}
    found = {name: [] for name in expected}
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
    device = found["study.device"][0]
    if [(kw.arg, ast.literal_eval(kw.value)) for kw in device.keywords] != [("precision", "double")]:
        raise ValueError("The benchmark requires explicit double precision")


def render(source: bytes, variant: str, server_dir: str, steps: int, sample_steps: int) -> str:
    if variant not in VARIANTS or steps < sample_steps or sample_steps < 1 or steps % sample_steps:
        raise ValueError("Invalid variant or step counts")
    root = PurePosixPath(server_dir)
    if not root.is_absolute() or ".." in root.parts or not root.is_relative_to("/opt/fullmag/script-output"):
        raise ValueError("Server output must be under /opt/fullmag/script-output")
    require_held_cpu_model(source)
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
            raise ApiError(exc.code, f"{method} {path}: {detail}") from exc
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


def checked_frame(frame, monitor, owner, session, sequence, previous):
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
    if (execution.get("backend"), execution.get("device"), execution.get("lossy_fallback_used")) != ("fdm", "cpu", False):
        raise ValueError(f"Unexpected execution: {execution}")
    return {"time_s": t, "step": step}


def measure(api, source: bytes, variant: str, timeout: float, poll: float, telemetry: bool,
            clock=time.monotonic, sleep=time.sleep, report=None, expected_steps=None, sample_steps=None):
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
    require_held_cpu_model(source)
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
    live = api.request(LIVE)[0]
    if live.get("session_id") != session["session_id"] or type(live.get("session_epoch")) is not int:
        raise ValueError("Invalid live owner")
    if live.get("subscriptions"):
        raise ValueError("Existing subscriptions would contaminate the benchmark")
    owner = {k: live[k] for k in ("session_id", "session_epoch")}
    sub = None
    request_times, discovery_times = [], []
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
        command, _ = api.request(COMMAND, "POST", {
            "client_intent_id": "magnetic-live-performance-" + uuid4().hex, "kind": "solve",
            "requested_at_unix_ms": int(time.time() * 1000), "reason": "magnetic_live_performance",
            "target": {"kind": "study"},
        })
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
                current = next((m for m in live.get("monitors", [])
                                if m.get("monitor_id") == monitor["monitor_id"]), None)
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
                        clock_info = checked_frame(frame, monitor, owner, session, seq, last_frame)
                        # Recheck the session fence before accepting a fetched frame.
                        if api.identity() != session:
                            raise ValueError("Session changed while fetching frames")
                        after = clock()
                        last_frame = clock_info
                        request_times.append((response_received - before) * 1000)
                        discovery_times.append((after - discovered) * 1000)
                        result["frames"].append(dict(sequence=seq, **clock_info, json_bytes=size,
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
                    result["coverage_complete"] = (not result["missing_sequences"] and not missing_steps
                        and not result["monitor_warnings"] and not result.get("reported_gaps", 0)
                        and not result.get("reported_dropped_frames", 0))
                    result["status"] = "complete" if result["coverage_complete"] else "partial"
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
    args = parser.parse_args()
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
    result = {"manifest": str(args.manifest), "expected_steps": manifest["steps"],
              "sample_steps": manifest["sample_steps"], "server_output": item["output"]}
    try:
        measure(SessionAPI(args.port), source, args.variant, args.timeout, args.poll, args.telemetry,
                report=result, expected_steps=manifest["steps"], sample_steps=manifest["sample_steps"])
        if args.result_dir:
            result["result_directory_bytes"] = directory_bytes(args.result_dir)
    except (RuntimeError, ValueError, TimeoutError, OSError) as exc:
        result["status"] = "failed"
        result["error"] = str(exc)
    write_new(args.report, json.dumps(result, indent=2, allow_nan=False) + "\n")
    print(json.dumps({key: result.get(key) for key in (
        "status", "variant", "observed_max_step", "end_to_end_steps_per_s",
        "elapsed_wall_s", "drain_wall_s", "worker_observed_steps_per_s", "frame_request_latency",
        "discovery_to_response_latency", "missing_sequences", "missing_expected_sample_steps",
        "frame_json_bytes", "result_directory_bytes")}, allow_nan=False))
    print("Report:", args.report)
    return 0 if result["status"] == "complete" else 1


if __name__ == "__main__":
    raise SystemExit(main())
