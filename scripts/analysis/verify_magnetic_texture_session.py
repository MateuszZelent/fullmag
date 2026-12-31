"""Compare the active solver's authored monitor with an independent file job.

The caller selects a running DEV group. A solve requires --start-held-run
and the exact source of a waiting model. This probe only releases the
private subscription it creates. All positions, charges and times come from the public v2 resources.
"""
from __future__ import annotations

import argparse
import hashlib
import json
import math
from pathlib import Path
import time
from urllib.error import HTTPError
from urllib.parse import quote, urlencode
from urllib.request import ProxyHandler, Request, build_opener
from uuid import uuid4

LIVE = "/sessions/current/analysis/textures"
JOBS = "/analysis/textures/jobs"
RESULTS = "/analysis/textures/results/"


def compare_samples(frames, samples, count, position_atol_m, charge_atol):
    if len(frames) < 2:
        raise ValueError("At least two independent solver frames are required")
    if (count < 1 or not all(math.isfinite(x) and x >= 0 for x in (position_atol_m, charge_atol))):
        raise ValueError("Invalid core count or tolerance")
    times = sorted({s["source_time_s"] for s in samples})
    if len(times) != len(frames):
        raise ValueError(f"Different time coverage: {len(times)} file, {len(frames)} live")
    mapping = {}
    max_dr = max_dq = 0.0
    previous_step = -1
    for frame, t in zip(frames, times):
        if (not math.isclose(t, frame["source_time_s"], abs_tol=1e-20, rel_tol=1e-9)
                or frame["source_step"] <= previous_step or frame["segment_break"] and previous_step >= 0):
            raise ValueError(f"Time, step or continuity mismatch at source time {t}")
        previous_step = frame["source_step"]
        live = frame["track_samples"]
        file = [s for s in samples if s["source_time_s"] == t]
        if len(file) != count or len(live) != count:
            raise ValueError(f"Expected {count} cores at {t}, found live={len(live)}, file={len(file)}")
        if any(len({s["track_id"] for s in group}) != count for group in (live, file)):
            raise ValueError("Repeated track IDs in the same frame")
        for a in live:
            tid = a["track_id"]
            if tid not in mapping:
                b = min(file, key=lambda x: math.dist(a["wrapped_m"], x["wrapped_m"]))
                if b["track_id"] in mapping.values() or len(mapping) == count:
                    raise ValueError("Track identity changed or correspondence is ambiguous")
                mapping[tid] = b["track_id"]
            b = next((s for s in file if s["track_id"] == mapping[tid]), None)
            if b is None:
                raise ValueError("Replay lost the track assigned at the initial frame")
            distances = [math.dist(a[key], b[key]) for key in ("wrapped_m", "unwrapped_m")]
            if a["q_local"] is None or b["q_local"] is None:
                raise ValueError("Local topological charge is missing")
            dq = abs(a["q_local"] - b["q_local"])
            if not all(math.isfinite(x) for x in [*distances, dq]):
                raise ValueError("Non-finite measurement")
            max_dr = max(max_dr, *distances)
            max_dq = max(max_dq, dq)
    if max_dr > position_atol_m or max_dq > charge_atol:
        raise ValueError(f"Live versus file mismatch: position={max_dr} m, Q={max_dq}")
    return dict(paired_track_ids=mapping, max_position_error_m=max_dr, max_charge_error=max_dq,
                frames=len(times), first_time_s=times[0], last_time_s=times[-1])


def completed_stage(root: Path, run_id: str | None, stage_id: str) -> Path:
    """Return one completed, session-owned store relative to the script output."""
    if not run_id or Path(run_id).name != run_id or run_id in (".", ".."):
        raise ValueError("Missing or invalid accepted run ID")
    run = root / run_id
    if run.is_symlink() or root.is_symlink():
        raise ValueError("Linked run directories cannot establish ownership")
    candidates = []
    for store in run.glob("*/main.zarr"):
        for manifest in store.glob("stages/*/manifest.json"):
            manifest.resolve().relative_to(run.resolve())
            data = json.loads(manifest.read_bytes())
            if data.get("stage_id") == stage_id and data.get("complete") is True:
                candidates.append(store)
    if len(candidates) != 1:
        raise ValueError(f"No unique completed stage under {run}")
    return candidates[0].resolve().relative_to(root.resolve())


def release_prepared_run(request, identity, session, run_id, script_path, source_sha, deadline):
    """Wait only for an explicit, pre-dispatch preparation rejection."""
    command = {
        "client_intent_id": "magnetic-live-" + uuid4().hex, "kind": "solve",
        "requested_at_unix_ms": int(time.time() * 1000), "reason": "magnetic_texture_verification",
        "target": {"kind": "study"},
    }
    while True:
        status = request("/sessions/current/simulation/solver/status")
        script = request("/sessions/current/model/script")
        if (identity() != session or status.get("run_id") != run_id or status["is_busy"]
                or not status.get("can_accept_commands") or script.get("source_sha256") != source_sha
                or script_path.with_suffix(".zarr").exists()):
            raise ValueError("Held model, session or run changed before Compute")
        try:
            return request("/sessions/current/simulation/commands", "POST", command)
        except RuntimeError as error:
            response = error.__cause__
            if not isinstance(response, HTTPError) or response.code != 503:
                raise
            if (getattr(error, "api_code", None) != "accepted_preparation_pending"
                    or time.monotonic() >= deadline):
                raise
            time.sleep(0.35)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--port", type=int, required=True)
    parser.add_argument("--start-held-run", type=Path,
                        help="Subscribe first, then solve only the identical, held script and require concurrent frames")
    parser.add_argument("--source", required=True, help="Server-side path of the finished raw field Zarr")
    parser.add_argument("--object-id", default="nanotrack")
    parser.add_argument("--monitor", default="two-cores-cpu-smoke-textures")
    parser.add_argument("--cores", type=int, default=2)
    parser.add_argument("--frames", type=int, default=17)
    parser.add_argument("--timeout", type=int, default=180)
    parser.add_argument("--backend", choices=("fdm", "fem"), required=True)
    parser.add_argument("--device", choices=("cpu", "gpu"), required=True)
    parser.add_argument("--evidence", type=Path, help="New JSON file on the host")
    parser.add_argument("--position-atol-m", type=float, default=2e-15)
    parser.add_argument("--charge-atol", type=float, default=1e-10)
    args = parser.parse_args()
    if args.evidence and args.evidence.exists():
        parser.error("Use a new evidence path for every attempt")
    if min(args.timeout, args.cores, args.frames) <= 0:
        parser.error("Timeout, cores and frames must be positive")
    base = f"http://127.0.0.1:{args.port}/v2"
    opener = build_opener(ProxyHandler({}))
    headers = {"Content-Type": "application/json", "Cache-Control": "no-store"}
    deadline = time.monotonic() + args.timeout

    def request(path, method="GET", body=None):
        data = json.dumps(body, allow_nan=False).encode() if body is not None else None
        try:
            with opener.open(Request(base + path, data=data, method=method, headers=headers), timeout=30) as resp:
                return json.load(resp)
        except HTTPError as exc:
            detail = exc.read(2048).decode(errors="replace")
            error = RuntimeError(f"{method} {path} returned {exc.code}: {detail}")
            try:
                payload = json.loads(detail)
            except ValueError:
                payload = None
            if isinstance(payload, dict):
                error.api_code = payload.get("code")
            raise error from exc

    def wait(read, ready, what):
        while True:
            result = read()
            if ready(result):
                return result
            if time.monotonic() > deadline:
                raise TimeoutError(f"{what}: {str(result)[:1800]}")
            time.sleep(0.35)

    def identity():
        resource = request("/sessions/current/status")["session"]
        return {key: resource[key] for key in ("session_id", "session_epoch", "request_scope_epoch")}

    session = identity()
    headers["x-fullmag-session-scope"] = urlencode(dict(
        session=session["session_id"], epoch=session["session_epoch"],
        request_scope_epoch=session["request_scope_epoch"]), quote_via=quote)

    def monitor():
        value = request(LIVE)
        if value["session_id"] != session["session_id"]:
            raise ValueError("Session changed")
        return next((m for m in value["monitors"] if m["monitor_id"] == args.monitor), None)

    from export_magnetic_texture_project import monitor_declarations

    stored = request("/sessions/current/model/script")
    expected = args.start_held_run.read_bytes() if args.start_held_run else stored["source"].encode("utf-8")
    if (stored.get("source_sha256") != hashlib.sha256(expected).hexdigest()
            or stored["source"].encode("utf-8") != expected
            or (args.start_held_run and b".wait_for_solve(True)" not in expected)):
        raise ValueError("Selected script is not the active model or is not waiting for Solve")
    candidates = [m for m in monitor_declarations(expected) if m["monitor_id"] == args.monitor]
    if len(candidates) != 1:
        raise ValueError("A unique monitor in the active script is required")
    d = candidates[0]
    detector = {"min_abs_mz": 0.5, "charge_threshold": 0.25, "power": 4.0, **d["config"]}
    # The monitor index can contain only active subscriptions. Use the
    # verified source declaration even when the solver has already completed.
    support = dict(d["support"])
    m = dict(monitor_id=d["monitor_id"], stage_id=d["stage_id"], every_s=d["every_s"],
             storage_policy=d["storage"], object_id=support.pop("object_id"), support=support,
             texture_family=d["config"]["texture_family"])
    if args.start_held_run:
        status = request("/sessions/current/simulation/solver/status")
        if (status["is_busy"] or not status.get("can_accept_commands")
                or args.start_held_run.with_suffix(".zarr").exists()):
            raise ValueError("The study must be ready for its first Solve with a new output directory")
    if m["object_id"] != args.object_id:
        raise ValueError("The monitor belongs to another object")
    if any(s["monitor_id"] == args.monitor for s in request(LIVE)["subscriptions"]):
        raise ValueError("Monitor is already subscribed by another consumer")
    sub = request(LIVE + "/subscriptions", "POST", {
        **{k: m[k] for k in ("monitor_id", "object_id", "stage_id", "support", "texture_family", "storage_policy")},
        "analysis_device": "cpu", "config": {"every_s": m["every_s"]}, "idempotency_key": uuid4().hex,
    })
    frames = []
    observed = []
    command = None
    try:
        if args.start_held_run:
            command = release_prepared_run(request, identity, session, status["run_id"], args.start_held_run,
                                           stored["source_sha256"], deadline)
            if not command.get("accepted"):
                raise RuntimeError(f"Solve was rejected: {command}")
            print("solve", command["command_id"], flush=True)

        def done(current):
            if current and current.get("warnings"):
                raise RuntimeError(str(current["warnings"]))
            seq = current.get("latest_sequence") if current else None
            if seq is None:
                return False
            while len(frames) <= seq:
                key = quote(args.monitor, safe="")
                frame = request(f"{LIVE}/{key}/frames/{key}-f{len(frames):06d}")
                if (frame["sequence"] != len(frames) or frame["session_epoch"] != sub["session_epoch"]
                        or frame["session_id"] != session["session_id"] or frame["support"]["object_id"] != args.object_id):
                    raise ValueError("Invalid live frame identity")
                lane = frame["provenance"]["resolved_execution"]
                if lane["backend"] != args.backend or lane["device"] != args.device or lane["lossy_fallback_used"]:
                    raise ValueError(f"Solver execution differs: {lane}")
                observation = request("/sessions/current/simulation/solver/status")
                observed.append({k: observation.get(k) for k in (
                    "run_id", "is_busy", "runtime_state", "runtime_status_code", "step_index", "sim_time_seconds")})
                frames.append(frame)
                print("live", frame["source_step"], frame["source_time_s"], len(frame["track_samples"]), flush=True)
            return len(frames) >= args.frames
        latest = wait(monitor, done, "No complete live coverage")
        if args.start_held_run:
            if not any(o["is_busy"] for o in observed):
                raise ValueError("No track frame was observed during an active solve")
            wait(lambda: request("/sessions/current/simulation/solver/status"),
                 lambda s: not s["is_busy"], "Solver did not finish")
        if latest["gap_count"] or latest["dropped_frame_count"]:
            raise ValueError("A gap or a dropped solver step invalidates this comparison")
    finally:
        if identity() == session:
            request(LIVE + "/subscriptions/" + quote(sub["subscription_id"], safe=""), "DELETE")
    if len(frames) != args.frames:
        raise ValueError(f"Expected {args.frames} frames, received {len(frames)}")
    replay_path = Path(args.source)
    if args.start_held_run:
        status = request("/sessions/current/simulation/solver/status")
        base_dir = args.start_held_run.resolve().with_suffix(".zarr")
        replay_path /= completed_stage(base_dir, status.get("run_id"), m["stage_id"])
    source = {"kind": "artifact_path", "path": str(replay_path), "stage_id": m["stage_id"]}
    spec = dict(operation="track", object_id=args.object_id, source=source,
                analysis_device="cpu", support=m["support"], parameters={"config": detector})
    submitted = request(JOBS, "POST", spec)
    job = wait(lambda: request(JOBS + "/" + submitted["job_id"]),
               lambda j: j["status"] in ("failed", "cancelled", "completed"), "Replay job timeout")
    if job["status"] != "completed":
        raise RuntimeError(str(job)[:1800])
    path = RESULTS + quote(job["result_id"], safe="")
    manifest = request(path)
    if not manifest["completeness"]["is_complete"]:
        raise ValueError(str(manifest["completeness"]))
    page = request(path + "/tracks?limit=10000")
    if len(page["samples"]) != page["total_samples"]:
        raise ValueError("Incomplete replay page")
    matched = compare_samples(frames, page["samples"], args.cores, args.position_atol_m, args.charge_atol)
    if identity() != session:
        raise ValueError("Session changed while reading file output")
    print(json.dumps(matched, indent=2))
    if args.evidence:
        with args.evidence.open("x", encoding="utf-8") as file:
            json.dump(dict(session=session, monitor=m, frames=frames, observations=observed,
                           command=command, request=spec, job=job,
                           manifest=manifest, page=page, comparison=matched), file, allow_nan=False, indent=2)


if __name__ == "__main__":
    main()
