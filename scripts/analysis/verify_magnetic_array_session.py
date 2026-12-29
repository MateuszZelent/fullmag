#!/usr/bin/env python3
"""Capture all authored texture monitors before starting one held array solve.

Run against an explicitly selected, already running Fullmag DEV group.
Evidence is written once per object for measure_magnetic_array_smoke.py.
"""
from __future__ import annotations

import argparse
import hashlib
import json
import math
import re
from pathlib import Path
import time
from urllib.error import HTTPError, URLError
from urllib.parse import quote, urlencode
from urllib.request import ProxyHandler, Request, build_opener
from uuid import uuid4

from export_magnetic_texture_project import monitor_declarations
from verify_magnetic_texture_session import release_prepared_run

LIVE = "/sessions/current/analysis/textures"


class SessionAPI:
    def __init__(self, port: int):
        if not 1 <= port <= 65535:
            raise ValueError("Invalid API port")
        self.base = f"http://127.0.0.1:{port}/v2"
        self.opener = build_opener(ProxyHandler({}))
        self.scope = None

    def request(self, path: str, method: str = "GET", body=None):
        headers = {"Accept": "application/json", "Cache-Control": "no-store"}
        if self.scope:
            headers["x-fullmag-session-scope"] = self.scope
        data = None
        if body is not None:
            data = json.dumps(body, allow_nan=False).encode()
            headers["Content-Type"] = "application/json"
        request = Request(self.base + path, data=data, method=method, headers=headers)
        try:
            with self.opener.open(request, timeout=30) as response:
                return json.load(response)
        except (HTTPError, URLError) as exc:
            detail = exc.read(2048).decode(errors="replace") if isinstance(exc, HTTPError) else str(exc)
            error = RuntimeError(f"{method} {path}: {detail}")
            if isinstance(exc, HTTPError):
                try:
                    payload = json.loads(detail)
                except ValueError:
                    payload = None
                if isinstance(payload, dict):
                    error.api_code = payload.get("code")
            raise error from exc

    def identity(self):
        session = self.request("/sessions/current/status")["session"]
        return {key: session[key] for key in ("session_id", "session_epoch", "request_scope_epoch")}

    def bind(self, session):
        self.scope = urlencode(dict(session=session["session_id"], epoch=session["session_epoch"],
                                    request_scope_epoch=session["request_scope_epoch"]), quote_via=quote)


def declared_monitors(source: bytes) -> list[dict]:
    declarations = monitor_declarations(source)
    if not declarations:
        raise ValueError("The held script declares no texture monitors")
    monitors = []
    ids, objects = set(), set()
    for declaration in declarations:
        support = dict(declaration.get("support") or {})
        object_id = support.pop("object_id", None)
        monitor_id = declaration.get("monitor_id")
        if not object_id or not monitor_id or object_id in objects or monitor_id in ids:
            raise ValueError("Each monitor must have a distinct object and monitor ID")
        if not isinstance(object_id, str) or not re.fullmatch(r"[a-zA-Z0-9_][a-zA-Z0-9_.-]*", object_id):
            raise ValueError("An object ID must be a safe evidence filename")
        every = declaration.get("every_s")
        if not isinstance(every, (float, int)) or not math.isfinite(every) or every <= 0:
            raise ValueError("Each monitor needs a positive physical interval")
        family = (declaration.get("config") or {}).get("texture_family")
        if not family or not declaration.get("stage_id"):
            raise ValueError("Each monitor needs a stage and texture family")
        monitors.append(dict(monitor_id=monitor_id, object_id=object_id, stage_id=declaration["stage_id"],
                             every_s=every, support=support, texture_family=family,
                             config=dict(declaration["config"]), source_sha256=hashlib.sha256(source).hexdigest(),
                             storage_policy=declaration.get("storage", "tracks")))
        ids.add(monitor_id)
        objects.add(object_id)
    return monitors


def validate_frame(frame: dict, monitor: dict, session: dict, previous: dict | None) -> None:
    if (frame.get("session_id") != session["session_id"]
            or frame.get("session_epoch") != session["session_epoch"]
            or frame.get("monitor_id") != monitor["monitor_id"]
            or (frame.get("support") or {}).get("object_id") != monitor["object_id"]):
        raise ValueError("Live frame belongs to another session or object")
    if frame.get("time_kind") != "physical_time" or frame.get("warnings"):
        raise ValueError("Live frame lacks physical time or reports warnings")
    t, step = frame.get("source_time_s"), frame.get("source_step")
    if t is None or not math.isfinite(t) or not isinstance(step, int):
        raise ValueError("Live frame lacks a physical time or solver step")
    if previous and (t <= previous["source_time_s"] or step <= previous["source_step"]
                     or frame.get("segment_break")):
        raise ValueError("Live frame is discontinuous")
    execution = (frame.get("provenance") or {}).get("resolved_execution") or {}
    if (execution.get("backend") != "fdm" or execution.get("device") != "cpu"
            or execution.get("lossy_fallback_used") is not False):
        raise ValueError(f"Unexpected solver execution {execution}")


def matching_monitor(rows: list[dict], monitor: dict) -> dict | None:
    """Bind the frame cursor to this authored stage, even on older dual-row APIs."""
    matches = [row for row in rows
               if all(row.get(k) == monitor[k] for k in ("monitor_id", "stage_id", "object_id"))]
    if len(matches) > 1:
        raise ValueError("Ambiguous live monitor for this stage and object")
    return matches[0] if matches else None


def capture(api, source: bytes, monitors: list[dict], timeout: float, min_frames: int,
            *, script_path: Path) -> dict:
    if b".wait_for_solve(True)" not in source:
        raise ValueError("The selected script must explicitly hold the solve")
    session = api.identity()
    api.bind(session)
    stored = api.request("/sessions/current/model/script")
    if (stored.get("source_sha256") != hashlib.sha256(source).hexdigest()
            or stored.get("source", "").encode() != source):
        raise ValueError("Selected script is not the active held model")
    held = api.request("/sessions/current/simulation/solver/status")
    if held.get("is_busy") or not held.get("run_id"):
        raise ValueError("Refusing to start a second solve")
    summary = api.request(LIVE)
    # LiveStatus owns the scientific epoch. Monitor ownership uses a separate numeric fence.
    if summary["session_id"] != session["session_id"] or type(summary.get("session_epoch")) is not int:
        raise ValueError("Invalid live subscription owner")
    owner = {key: summary[key] for key in ("session_id", "session_epoch")}
    existing = summary.get("subscriptions", [])
    if any(s.get("monitor_id") in {m["monitor_id"] for m in monitors} for s in existing):
        raise ValueError("A requested monitor is already subscribed")
    deadline = time.monotonic() + timeout
    subscriptions, evidence = [], {}
    command = None
    observed_busy = set()
    try:
        # All subscriptions must exist before the single solve command.
        for monitor in monitors:
            sub = api.request(LIVE + "/subscriptions", "POST", {
                **{k: monitor[k] for k in ("monitor_id", "object_id", "stage_id", "support", "texture_family")},
                "analysis_device": "cpu", "storage_policy": monitor["storage_policy"],
                "config": {"every_s": monitor["every_s"]},
                "idempotency_key": uuid4().hex,
            })
            if any(sub.get(k) != v for k, v in owner.items()) or sub.get("monitor_id") != monitor["monitor_id"]:
                raise ValueError("Subscription ownership changed")
            subscriptions.append(sub)
            evidence[monitor["object_id"]] = dict(session=session, monitor=monitor, frames=[], observations=[])
        command = release_prepared_run(
            api.request, api.identity, session, held["run_id"], script_path,
            stored["source_sha256"], deadline,
        )
        if not command.get("accepted"):
            raise RuntimeError(f"Solve was rejected {command}")
        while True:
            if time.monotonic() > deadline:
                raise TimeoutError("Timed out collecting live array frames")
            status = api.request("/sessions/current/simulation/solver/status")
            live = api.request(LIVE)
            if (live.get("session_id") != session["session_id"]
                    or live.get("session_epoch") != owner["session_epoch"]):
                raise ValueError("Live session changed")
            total_new = 0
            for monitor in monitors:
                current = matching_monitor(live.get("monitors", []), monitor)
                if not current:
                    continue
                if current.get("warnings") or current.get("gap_count") or current.get("dropped_frame_count"):
                    raise ValueError(f"Monitor reports incomplete coverage {current}")
                seq = current.get("latest_sequence")
                if seq is None:
                    continue
                record = evidence[monitor["object_id"]]
                frames = record["frames"]
                key = quote(monitor["monitor_id"], safe="")
                while len(frames) <= seq:
                    frame = api.request(f"{LIVE}/{key}/frames/{key}-f{len(frames):06d}")
                    if frame.get("sequence") != len(frames):
                        raise ValueError("Live frame sequence is incomplete")
                    validate_frame(frame, monitor, owner, frames[-1] if frames else None)
                    frames.append(frame)
                    record["observations"].append({k: status.get(k) for k in
                        ("run_id", "is_busy", "runtime_state", "runtime_status_code", "step_index", "sim_time_seconds")})
                    if status.get("is_busy"):
                        observed_busy.add(monitor["object_id"])
                    total_new += 1
            if (not status.get("is_busy") and all(len(e["frames"]) >= min_frames for e in evidence.values())):
                break
            if not total_new:
                time.sleep(0.1)
        if observed_busy != set(evidence):
            raise ValueError("Each monitor must be observed while the solver is busy")
        if api.identity() != session:
            raise ValueError("Session changed during capture")
        for record in evidence.values():
            record["command"] = command
            record["solver_final_status"] = status
        return evidence
    finally:
        if api.identity() == session:
            for sub in reversed(subscriptions):
                api.request(LIVE + "/subscriptions/" + quote(sub["subscription_id"], safe=""), "DELETE")


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--port", type=int, required=True)
    parser.add_argument("--start-held-run", type=Path, required=True,
                        help="Exact active held script; starts one solve after all subscriptions")
    parser.add_argument("--evidence-dir", type=Path, required=True, help="New per-object JSON files are written here")
    parser.add_argument("--timeout", type=float, default=180)
    parser.add_argument("--min-frames", type=int, default=2)
    args = parser.parse_args()
    if not math.isfinite(args.timeout) or args.timeout <= 0 or args.min_frames < 2:
        parser.error("Use a positive timeout and at least two frames")
    source = args.start_held_run.read_bytes()
    monitors = declared_monitors(source)
    args.evidence_dir.mkdir(parents=True, exist_ok=True)
    paths = {m["object_id"]: args.evidence_dir / (m["object_id"] + ".live.json") for m in monitors}
    if any(p.exists() for p in paths.values()):
        parser.error("Evidence files already exist; select a new directory")
    records = capture(SessionAPI(args.port), source, monitors, args.timeout, args.min_frames,
                      script_path=args.start_held_run)
    for object_id, record in records.items():
        with paths[object_id].open("x", encoding="utf-8") as handle:
            json.dump(record, handle, indent=2, allow_nan=False)
            handle.write("\n")
        print(object_id, len(record["frames"]), paths[object_id], flush=True)


if __name__ == "__main__":
    main()
