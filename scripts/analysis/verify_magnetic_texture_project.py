"""Verify an exported magnetic-texture project in a separate Fullmag DEV session.

The run command creates a new, non-current slot and submits one Solve. It never
replaces or deletes a session. The output root must be the WSL directory mapped
to the server's script-output root. Results and the new slot are retained.
The export commands download a new archive without writing to the source session.
"""
from __future__ import annotations

import argparse
import base64
import hashlib
import io
import json
import math
import os
from pathlib import Path, PurePosixPath
import re
import sys
import time
from urllib.error import HTTPError, URLError
from urllib.parse import parse_qsl, quote, urlencode
from urllib.request import ProxyHandler, Request, build_opener
from uuid import uuid4
import zipfile

from export_magnetic_texture_project import (
    decode_archive, inspect_project, monitor_declarations, portable_scene, scene_monitors,
    scope_header, verify_monitors, verify_portable_source, write_new_file,
)
from verify_magnetic_texture_session import compare_samples

MONITOR = "two-cores-cpu-live-textures"
STAGE = "drive_opposing"
OBJECT = "nanotrack"
LIVE = "/sessions/current/analysis/textures"
CURRENT = "/sessions/current"
MAX_ARCHIVE_BYTES = 96 * 1024**2
MAX_EXPANDED_BYTES = 256 * 1024**2
MAX_MEMBER_BYTES = 96 * 1024**2


class ApiError(RuntimeError):
    def __init__(self, path, status, detail):
        super().__init__(f"{path}: HTTP {status}: {detail}")
        self.status = status


def scoped_path(path, scope):
    """Route non-current sessions explicitly, retaining the server scope fence."""
    if not scope or not path.startswith(CURRENT + "/"):
        return path
    pairs = parse_qsl(scope, strict_parsing=True)
    if [key for key, _ in pairs] != ["session", "epoch", "request_scope_epoch"]:
        raise ValueError("Invalid canonical session scope")
    session_id = pairs[0][1]
    if not re.fullmatch(r"[A-Za-z0-9_-]+", session_id) or not all(value for _, value in pairs):
        raise ValueError("Invalid session identity in scope")
    return "/sessions/" + quote(session_id, safe="") + path[len(CURRENT):]


class API:
    def __init__(self, port):
        if not 1 <= port <= 65535:
            raise ValueError("Invalid API port")
        self.base = f"http://127.0.0.1:{port}/v2"
        self.opener = build_opener(ProxyHandler({}))

    def request(self, path, *, body=None, scope=None, key=None, method=None):
        headers = {"Accept": "application/json", "Cache-Control": "no-store"}
        if scope:
            headers["x-fullmag-session-scope"] = scope
        if key:
            headers["Idempotency-Key"] = key
        data = None
        if body is not None:
            data = json.dumps(body, allow_nan=False).encode()
            headers["Content-Type"] = "application/json"
        try:
            with self.opener.open(Request(self.base + scoped_path(path, scope), data=data, headers=headers,
                                          method=method), timeout=120) as response:
                limit = MAX_ARCHIVE_BYTES * 4 // 3 + 8 * 1024**2
                raw = response.read(limit + 1)
                if len(raw) > limit:
                    raise ValueError("API response exceeds the transport limit")
                return json.loads(raw)
        except HTTPError as error:
            raise ApiError(path, error.code, error.read(2048).decode(errors="replace")) from error
        except URLError as error:
            raise RuntimeError(f"{path}: {error}") from error


def sha(raw):
    return hashlib.sha256(raw).hexdigest()


def identity(status):
    session = status["session"]
    result = {k: session[k] for k in ("session_id", "session_epoch", "request_scope_epoch")}
    if not all(isinstance(v, str) and v for v in result.values()):
        raise ValueError("Session identity is incomplete")
    return result


def checked_status(api, owner):
    status = api.request(CURRENT + "/status", scope=scope_header(owner))
    if identity(status) != owner:
        raise ValueError("Scoped session identity changed")
    return status


def baseline(api):
    status = api.request(CURRENT + "/status")
    owner = identity(status)
    scope = scope_header(owner)
    script = api.request(CURRENT + "/model/script", scope=scope)
    if script.get("source_sha256") != sha(script["source"].encode()):
        raise ValueError("Baseline script hash mismatch")
    scene = api.request(CURRENT + "/model/scene", scope=scope)
    return owner, script["source_sha256"], script.get("script_revision"), scene.get("revision")


def selected_project(path, expected_hash):
    if not re.fullmatch(r"[a-f0-9]{64}", expected_hash):
        raise ValueError("A lowercase SHA-256 from the project export is required")
    if not path.is_file() or path.is_symlink() or path.stat().st_size > MAX_ARCHIVE_BYTES:
        raise ValueError("Project must be a regular, bounded .fms file")
    raw = path.read_bytes()
    if sha(raw) != expected_hash:
        raise ValueError("Project SHA-256 does not match the export receipt")
    source, scene, manifest = inspect_project(raw)
    verify_portable_source(source)
    monitors = scene_monitors(scene)
    verify_monitors(source, monitors, {MONITOR})
    matches = [m for m in monitors if m["monitor_id"] == MONITOR]
    monitor = matches[0]
    study = scene["study"]
    if (len(matches) != 1 or monitor.get("stage_id") != STAGE or monitor.get("object_id") != OBJECT
        or monitor.get("texture_family") != "skyrmion" or monitor.get("storage_policy") != "tracks"
        or not math.isclose(monitor["every_s"], 2e-11, rel_tol=1e-9)
        or study.get("requested_backend") != "fdm" or study.get("requested_device") != "cpu"
        or study.get("requested_precision") != "double" or study.get("wait_for_solve") is not True):
        raise ValueError("This verifier requires the authored two-core CPU FDM smoke project")
    return raw, source, scene, monitor, manifest


def read_resume_journal(path, project_hash, baseline_owner):
    if (not path.is_absolute() or path.is_symlink() or not path.is_file()
        or path.stat().st_size > 1024**2):
        raise ValueError("Resume journal must be a bounded absolute regular file")
    entries = [json.loads(line) for line in path.read_text(encoding="utf-8").splitlines()]
    if [entry.get("event") for entry in entries] != ["baseline", "planned_output", "session_created"]:
        raise ValueError("Only a journal stopped immediately after session creation can be resumed")
    if entries[0].get("project_sha256") != project_hash or entries[0].get("session") != baseline_owner:
        raise ValueError("Resume journal belongs to another project or baseline")
    server = entries[1].get("server", "")
    match = re.search(r"/project-verify-([0-9a-f]{32})\.zarr$", server)
    session_id = entries[2].get("session_id", "")
    if not match or not re.fullmatch(r"[A-Za-z0-9_-]+", session_id):
        raise ValueError("Resume journal lacks a valid slot or output identity")
    return {"nonce": match.group(1), "server": server, "local": entries[1]["local"], "session_id": session_id}


def check_output_descendants(root, target):
    """Reject links below the explicitly selected WSL output root."""
    root = root.resolve(strict=True)
    try:
        relative = target.relative_to(root)
    except ValueError as error:
        raise ValueError("Output escaped the selected WSL root") from error
    current = root
    for part in relative.parts:
        if part in (".", ".."):
            raise ValueError("Invalid WSL output path")
        current /= part
        if current.is_symlink():
            raise ValueError(f"Linked WSL output path: {current}")
    if not target.resolve(strict=False).is_relative_to(root):
        raise ValueError("Output escaped the selected WSL root")


def mapped_storage(local_root, server_root, nonce, temp_parent):
    if not local_root.is_absolute() or not local_root.is_dir() or local_root.is_symlink():
        raise ValueError("The WSL output root must be an existing absolute directory")
    server = PurePosixPath(server_root)
    temp = PurePosixPath(temp_parent)
    if not server.is_absolute() or ".." in server.parts or not temp.is_absolute() or ".." in temp.parts:
        raise ValueError("Server output and temporary roots must be absolute POSIX paths")
    if not re.fullmatch(r"[0-9a-f]{32}", nonce):
        raise ValueError("Invalid output nonce")
    rel = PurePosixPath("magnetic_textures/qualification") / ("project-verify-" + nonce + ".zarr")
    local = local_root.resolve() / Path(*rel.parts)
    check_output_descendants(local_root, local)
    if local.exists() or local.is_symlink():
        raise FileExistsError(local)
    output = str(server / rel)
    if str(temp) == output or str(temp).startswith(output + "/") or output.startswith(str(temp).rstrip("/") + "/"):
        raise ValueError("Output and temporary directories must be separate")
    storage = dict(output_dir=output, temp_dir=str(temp), data_format="zarr",
                   cleanup="on_success", existing_output="error")
    return storage, local


def resolve_result(local_root, server_root, run_id):
    """Resolve the actual completed output and verify the host/server mapping."""
    if local_root.is_symlink() or not re.fullmatch(r"[A-Za-z0-9_-]+", run_id or ""):
        raise ValueError("Invalid run output identity")
    store = local_root.resolve(strict=True)
    run = store / run_id
    if run.is_symlink() or not run.is_dir():
        raise ValueError("The completed run directory is absent or linked")
    matches = []
    for attempt in run.iterdir():
        index = re.fullmatch(r"[A-Za-z0-9_-]+-attempt-([1-9][0-9]*)", attempt.name)
        if not index or attempt.is_symlink() or not (attempt / "main.zarr").is_dir():
            continue
        paths = [attempt / n for n in ("run.json", "fullmag-run.json", "output-storage.json")]
        if not all(p.is_file() and not p.is_symlink() for p in paths):
            continue
        execution, fullmag, storage = [json.loads(p.read_text(encoding="utf-8")) for p in paths]
        resolved = execution.get("resolved_output_storage") or {}
        saved = storage.get("resolved") or {}
        expected_run = f"{run_id}-{index.group(1)}"
        if (resolved.get("run_id") != expected_run or saved.get("run_id") != expected_run
            or fullmag.get("run_id") != expected_run or fullmag.get("status") != "completed"
            or storage.get("state") != "succeeded" or resolved.get("output_dir") != saved.get("output_dir")):
            continue
        expected = PurePosixPath(server_root) / PurePosixPath(attempt.relative_to(store).as_posix())
        if saved.get("output_dir") != str(expected):
            raise ValueError("Server output mapping differs from the WSL receipt")
        main = (attempt / "main.zarr").resolve(strict=True)
        if not main.is_relative_to(store):
            raise ValueError("Result escaped the selected WSL output")
        manifests = list(main.glob("stages/stage_*_" + STAGE + "/manifest.json"))
        if len(manifests) != 1:
            continue
        stage = json.loads(manifests[0].read_text(encoding="utf-8"))
        if (stage.get("stage_id") == STAGE and stage.get("complete") is True
            and stage.get("field_sample_count") == 17):
            matches.append((main, stage))
    if len(matches) != 1:
        raise ValueError("Expected one completed, identity-bound 17-frame stage")
    main, stage = matches[0]
    return main, str(PurePosixPath(server_root) / PurePosixPath(main.relative_to(store).as_posix())), stage



def inspect_session_archive(raw, *, expected_session=None, expected_run=None, expected_profile=None, accepted=None):
    """Inspect bounded archive metadata and actual persisted scalar history."""
    if len(raw) > MAX_ARCHIVE_BYTES:
        raise ValueError("Archive exceeds the local verification limit")
    with zipfile.ZipFile(io.BytesIO(raw)) as archive:
        infos = archive.infolist()
        names = {i.filename for i in infos}
        if len(names) != len(infos) or sum(i.file_size for i in infos) > MAX_EXPANDED_BYTES:
            raise ValueError("Duplicate or oversized archive")
        for info in infos:
            p = PurePosixPath(info.filename)
            if p.is_absolute() or ".." in p.parts or "\\" in info.filename or info.file_size > MAX_MEMBER_BYTES:
                raise ValueError("Unsafe archive member")
        if archive.testzip() is not None:
            raise ValueError("Corrupt archive")
        manifest = json.loads(archive.read("manifest/session.json"))
        if manifest.get("format") not in ("fullmag.session.v1", "fullmag.session.v2"):
            raise ValueError("Unexpected session archive format")
        if expected_session and manifest.get("session_id") != expected_session:
            raise ValueError("Archive session identity differs")
        if expected_profile and manifest.get("profile") != expected_profile:
            raise ValueError("Archive profile differs")
        snapshot = json.loads(archive.read("project/current_live_snapshot.json"))
        session = snapshot.get("session") or {}
        if session.get("session_id") != manifest.get("session_id"):
            raise ValueError("Archive snapshot and manifest session differ")
        run_id = expected_run or session.get("run_id")
        if not run_id or session.get("run_id") != run_id:
            raise ValueError("Archive snapshot run differs")
        run_ref = f"runs/{run_id}/run_manifest.json"
        if run_ref not in (manifest.get("run_refs") or []) or run_ref not in names:
            raise ValueError("Archive does not reference the requested run")
        run = json.loads(archive.read(run_ref))
        if run.get("run_id") != run_id or run.get("status") not in ("completed", "succeeded"):
            raise ValueError("Archive run is not successfully completed")
        rows = snapshot.get("scalar_rows") or []
        source = archive.read("project/main.py")
        if not source or not isinstance(rows, list):
            raise ValueError("Archive lacks source or valid scalar history")
        if accepted:
            ref = manifest.get("accepted_provenance_ref") or {}
            if (manifest.get("format") != "fullmag.session.v2" or
                ref.get("manifest_ref") != "manifest/accepted_provenance.json" or
                ref.get("accepted_run_id") != run_id):
                raise ValueError("Historical archive lacks the pinned accepted provenance")
            provenance = json.loads(archive.read(ref["manifest_ref"]))
            unsigned = {**provenance, "closure_sha256": ""}
            digest = sha(json.dumps(unsigned, sort_keys=True, separators=(",", ":"), ensure_ascii=False).encode())
            if (provenance.get("accepted_run_id") != run_id or
                provenance.get("closure_sha256") != "sha256:" + digest or
                ref.get("closure_sha256") != "sha256:" + digest):
                raise ValueError("Historical provenance closure digest differs")
            records = provenance.get("records") or []
            for record in records:
                data = archive.read(record["archive_path"])
                if len(data) != record["byte_count"] or sha(data) != record["content_sha256"]:
                    raise ValueError("Historical provenance record digest differs")
            for obj in provenance.get("cas_objects") or []:
                data = archive.read("objects/sha256/" + obj["object_ref"])
                if len(data) != obj["byte_count"] or sha(data) != obj["object_ref"]:
                    raise ValueError("Historical provenance object digest differs")
            for kind, field in (("run_catalog", "run_catalog_revision"),
                                ("artifact_catalog", "artifact_catalog_revision")):
                matches = [r for r in records if r["kind"] == kind]
                if len(matches) != 1 or json.loads(archive.read(matches[0]["archive_path"]))["revision"] != accepted[field]:
                    raise ValueError("Historical catalog revision differs")
            historical = (snapshot.get("metadata") or {}).get("historical_export") or {}
            if historical.get("project_id") != accepted["project_id"] or historical.get("run_id") != run_id:
                raise ValueError("Historical project identity differs")
        elif len(rows) < 2:
            raise ValueError("Archive lacks a multi-row scalar history")
        fields = snapshot.get("latest_fields") or {}
        return {"session_id": manifest["session_id"], "run_id": run_id, "profile": manifest.get("profile"),
                "scalar_rows": len(rows), "source_sha256": sha(source),
                "latest_field_keys": sorted(fields) if isinstance(fields, dict) else [],
                "archive_sha256": sha(raw), "bytes": len(raw), "run_refs": manifest["run_refs"]}



def download_session(api, output, owner=None, run_id=None, accepted=None, expected_source_sha256=None):
    if output.exists() or output.is_symlink():
        raise FileExistsError(output)
    if accepted:
        body = {"profile": "solved", "accepted_run": accepted}
        scope = None
    else:
        if not owner or not run_id:
            raise ValueError("A scoped completed session and run ID are required")
        checked_status(api, owner)
        run = api.request(CURRENT + "/simulation/runs/current", scope=scope_header(owner))
        if run.get("run_id") != run_id or run.get("status") not in ("completed", "succeeded"):
            raise ValueError("The selected session run is not completed")
        body = {"profile": "archive"}
        scope = scope_header(owner)
    response = api.request(CURRENT + "/persistence/exports", body=body, scope=scope)
    raw = decode_archive(response["fms_base64"])
    if response.get("size_bytes") != len(raw):
        raise ValueError("Archive transport size mismatch")
    result = inspect_session_archive(raw, expected_session=owner["session_id"] if owner else None,
                                     expected_run=run_id or accepted["run_id"],
                                     expected_profile=body["profile"], accepted=accepted)
    if expected_source_sha256 and result["source_sha256"] != expected_source_sha256:
        raise ValueError("Archived source differs from the verified committed source")
    if response.get("session_id") != result["session_id"]:
        raise ValueError("Archive response session differs")
    if owner:
        checked_status(api, owner)
    write_new_file(output, raw)
    return {**result, "path": str(output), "history_scope":
            "registered archive fields; full time-series remains in the verified Zarr"
            if not accepted else "solved profile, primary field and selected artifacts only"}


def verify_sample_clock(frames):
    times = [frame["source_time_s"] for frame in frames]
    if (len(times) != 17 or not all(isinstance(t, (int, float)) and math.isfinite(t) for t in times)
        or any(not math.isclose(t, i * 2e-11, rel_tol=1e-9, abs_tol=1e-20)
               for i, t in enumerate(times))):
        raise ValueError("Live frames do not cover the 17 authored times from 0 to 320 ps")


def wait_for(deadline, read, ready, description):
    last = None
    while time.monotonic() < deadline:
        last = read()
        if ready(last):
            return last
        time.sleep(0.25)
    raise TimeoutError(f"{description} timed out; last observation {str(last)[:500]}")


def checked_run(run, owner, binding):
    expected = {
        "session_id": owner["session_id"], "run_id": binding,
        "requested_backend": "fdm", "requested_device": "cpu",
        "requested_precision": "double", "requested_mode": "strict",
        "resolved_backend": "fdm", "resolved_device": "cpu",
        "resolved_precision": "double", "resolved_mode": "strict",
    }
    if not binding or any(run.get(key) != value for key, value in expected.items()):
        raise ValueError(f"Run identity or strict double CPU FDM execution differs: {run}")
    if run.get("resolved_fallback") is not None:
        raise ValueError("The run used an execution fallback")


def collect_live_frames(api, owner, scope, sub, command_id, intent, deadline, journal,
                        clock=time.monotonic, sleep=time.sleep):
    """Persist each received frame before polling again, including on partial failure."""
    frames = []
    observed_run_ids = set()
    completed_at = None
    last_progress = clock()
    run = None
    binding = None
    try:
        while clock() < deadline:
            status = checked_status(api, owner)
            queue = api.request(CURRENT + "/simulation/commands", scope=scope)
            commands = queue["commands"]
            if any(c.get("command_id") != command_id for c in commands):
                raise ValueError("Another command entered the verification session")
            if len(commands) != 1:
                raise ValueError("Solve command is missing or ambiguous in its session ledger")
            record = commands[0]
            if record.get("kind") != "solve" or record.get("client_intent_id") != intent:
                raise ValueError("Solve command identity differs")
            if record.get("status") in ("failed", "rejected") or record.get("completion_status") in (
                    "failed", "rejected", "cancelled"):
                raise RuntimeError(f"Solve failed: {record}")
            if record.get("status") == "completed" and record.get("completion_status") == "completed":
                detail = api.request(CURRENT + "/simulation/commands/" + quote(command_id, safe=""), scope=scope)
                execution = detail.get("execution_binding") or {}
                binding = execution.get("run_id")
                if (detail.get("command_id") != command_id or detail.get("client_intent_id") != intent
                    or not binding or detail.get("run_id") != binding):
                    raise ValueError("Completed solve has no matching execution binding")
                try:
                    candidate = api.request(CURRENT + "/simulation/runs/current", scope=scope)
                except ApiError as error:
                    if error.status != 404:
                        raise
                    candidate = {}
                if candidate.get("status") in ("completed", "succeeded"):
                    checked_run(candidate, owner, binding)
                    run = candidate
                    if completed_at is None:
                        completed_at = clock()
            resource = api.request(LIVE, scope=scope)
            if resource.get("session_id") != owner["session_id"]:
                raise ValueError("Live resource changed session")
            monitors = [m for m in resource["monitors"] if m["monitor_id"] == MONITOR]
            if len(monitors) != 1:
                raise ValueError("Live monitor is missing or ambiguous")
            latest = monitors[0]
            if latest.get("gap_count") or latest.get("dropped_frame_count"):
                raise ValueError("Live monitor lost samples")
            seq = latest.get("latest_sequence")
            if seq is not None:
                if type(seq) is not int or not 0 <= seq < 17 or seq < len(frames) - 1:
                    raise ValueError("Unexpected live frame sequence")
                while len(frames) <= seq:
                    frame_id = f"{MONITOR}-f{len(frames):06d}"
                    frame = api.request(LIVE + "/" + quote(MONITOR, safe="") + "/frames/" + quote(frame_id, safe=""),
                                        scope=scope)
                    if (frame.get("frame_id") != frame_id or frame.get("sequence") != len(frames)
                        or frame.get("session_id") != owner["session_id"]
                        or frame.get("session_epoch") != sub.get("session_epoch")
                        or (frame.get("support") or {}).get("object_id") != OBJECT):
                        raise ValueError("Live frame identity mismatch")
                    solver_state = (status.get("solver") or {}).get("state")
                    observed_run = (status.get("run") or {}).get("run_id") if solver_state == "running" else None
                    if observed_run:
                        observed_run_ids.add(observed_run)
                    journal("live_frame", command_id=command_id, frame_id=frame_id,
                            sequence=frame["sequence"], source_step=frame["source_step"],
                            source_time_s=frame["source_time_s"], segment_id=frame.get("segment_id"),
                            segment_break=frame.get("segment_break"), q_total=frame.get("q_total"),
                            track_samples=frame["track_samples"], solver_state=solver_state,
                            observed_run_id=observed_run)
                    frames.append(frame)
                    last_progress = clock()
            if run and len(frames) == 17:
                active = binding in observed_run_ids
                journal("solve_completed", run_id=binding, live_frames=len(frames), observed_during_solve=active)
                return frames, run, active
            if (completed_at is not None and len(frames) < 17
                and clock() - max(completed_at, last_progress) >= 12):
                raise TimeoutError("Completed solve produced no further live frames for 12 seconds")
            sleep(0.25)
        raise TimeoutError("Solve or monitor exceeded the verification deadline")
    except (ValueError, RuntimeError, OSError, KeyError) as error:
        journal("partial", command_id=command_id, run_id=binding, live_frames=len(frames),
                expected_frames=17, solve_completed=completed_at is not None, diagnosis=str(error))
        raise


def verify_run(api, args, journal):
    raw, source, scene, monitor, manifest = selected_project(args.project, args.project_sha256)
    if args.archive.exists() or args.archive.is_symlink():
        raise FileExistsError(args.archive)
    if not args.archive.is_absolute() or args.archive.suffix != ".fms" or not args.archive.parent.is_dir():
        raise ValueError("Archive must be a new absolute .fms path")
    original = baseline(api)
    journal("baseline", session=original[0], project_sha256=sha(raw))
    opened = api.request("/persistence/projects/open", body={
        "display_name": args.project.name, "archive_base64": base64.b64encode(raw).decode()})
    if ((opened.get("mode") or {}).get("kind") != "read_write"
        or not isinstance(opened.get("authoring_scene_document"), dict)):
        raise ValueError("The server did not open an editable authoring project")
    if opened["authoring_scene_document"] != scene:
        raise ValueError("The opened scene differs from the verified project")
    resume = read_resume_journal(args.resume_journal, args.project_sha256, original[0]) if args.resume_journal else None
    nonce = resume["nonce"] if resume else uuid4().hex
    defaults = api.request("/platform/output-storage")
    if "zarr" not in defaults.get("supported_formats", []):
        raise ValueError("The server does not support Zarr")
    temp = defaults.get("temp_parent")
    if not temp:
        temp = str(PurePosixPath(args.server_root) / ".fullmag-tmp")
    storage, local_store = mapped_storage(args.output_root, args.server_root, nonce, temp)
    if resume:
        if resume["server"] != storage["output_dir"] or resume["local"] != str(local_store):
            raise ValueError("Resume journal output mapping differs")
        session_id = resume["session_id"]
        journal("session_resumed", session_id=session_id, prior_journal=str(args.resume_journal))
    else:
        journal("planned_output", server=storage["output_dir"], local=str(local_store))
        # A transport failure here has unknown outcome. Never retry session creation.
        created = api.request("/sessions", body={"name": "Magnetic texture verification " + nonce,
            "backend": "fdm", "device": "cpu", "precision": "double", "replace_current": False,
            "create_new_slot": True, "output_storage": storage})
        session_id = created["session_id"]
        journal("session_created", session_id=session_id)
    if session_id == original[0]["session_id"]:
        raise ValueError("New slot reused the baseline session")
    sessions = api.request("/sessions")["sessions"]
    matches = [s for s in sessions if s["session_id"] == session_id]
    if (len(matches) != 1 or matches[0].get("current") or not matches[0].get("session_scope")
        or matches[0].get("name") != "Magnetic texture verification " + nonce
        or matches[0].get("status") != "awaiting_command"):
        raise ValueError("New non-current slot has no confirmed empty-session identity")
    scoped_status = api.request(CURRENT + "/status", scope=matches[0]["session_scope"])
    owner = identity(scoped_status)
    if owner["session_id"] != session_id:
        raise ValueError("Created slot identity mismatch")
    scope = scope_header(owner)
    journal("scope_confirmed", session=owner)
    current_scene = api.request(CURRENT + "/model/scene", scope=scope)
    revision = current_scene.get("revision")
    if type(revision) is not int:
        raise ValueError("New slot has no scene revision")
    solver = api.request(CURRENT + "/simulation/solver/status", scope=scope)
    commands = api.request(CURRENT + "/simulation/commands", scope=scope)
    monitors = api.request(LIVE, scope=scope)
    if (revision != 0 or current_scene.get("objects") or current_scene.get("monitors", {}).get("textures")
        or solver.get("is_busy") or not solver.get("can_accept_commands") or solver.get("run_id")
        or commands.get("commands") or monitors.get("subscriptions") or monitors.get("monitors")):
        raise ValueError("Only a pristine, never-solved verification slot may be prepared")
    authored = json.loads(json.dumps(scene))
    authored["study"]["output_storage"] = storage
    authored["study"]["wait_for_solve"] = True
    api.request(CURRENT + "/model/transactions", scope=scope, body={
        "kind": "replace_scene", "base_revision": revision, "scene": authored})
    checked_status(api, owner)
    committed = api.request(CURRENT + "/model/scene", scope=scope)
    expected = portable_scene(authored)
    actual = portable_scene(committed)
    for value in (expected, actual):
        value.pop("revision", None)
    if actual != expected:
        raise ValueError("Committed scene differs from the verified authored scene")
    script = api.request(CURRENT + "/model/script", scope=scope)
    script_bytes = script["source"].encode()
    if script.get("source_sha256") != sha(script_bytes):
        raise ValueError("Committed source SHA-256 mismatch")
    verify_monitors(script_bytes, scene_monitors(committed), {MONITOR})
    live = api.request(LIVE, scope=scope)
    if live.get("session_id") != session_id or live.get("scene_revision") != committed["revision"]:
        raise ValueError("Live monitor snapshot does not match the committed scene")
    if any(s["monitor_id"] == MONITOR for s in live["subscriptions"]):
        raise ValueError("Monitor is already subscribed by another consumer")
    sub = api.request(LIVE + "/subscriptions", scope=scope, body={
        "monitor_id": MONITOR, "stage_id": STAGE, "object_id": OBJECT, "support": monitor["support"],
        "texture_family": "skyrmion", "storage_policy": "tracks", "analysis_device": "cpu",
        "expected_scene_revision": committed["revision"], "config": {"every_s": monitor["every_s"]},
        "idempotency_key": uuid4().hex})
    if sub.get("session_id") != session_id or sub.get("monitor_id") != MONITOR:
        raise ValueError("Subscription identity mismatch")
    journal("subscribed", subscription_id=sub["subscription_id"], source_sha256=sha(script_bytes))
    deadline = time.monotonic() + args.timeout
    intent = "magnetic-verify-" + nonce
    try:
        # A failed or timed-out POST is never retried. The key permits manual inspection.
        journal("solve_intent", client_intent_id=intent)
        command = api.request(CURRENT + "/simulation/commands", scope=scope, key=intent, body={
            "kind": "solve", "target": {"kind": "study"}, "client_intent_id": intent,
            "reason": "magnetic_texture_project_verification",
            "precondition": {"scene_revision": committed["revision"], "current_run": {"kind": "none"}}})
        if not command.get("accepted") or not command.get("command_id"):
            raise RuntimeError(f"Solve was not accepted: {command}")
        journal("solve_accepted", command_id=command["command_id"])
        frames, run, active_observation = collect_live_frames(
            api, owner, scope, sub, command["command_id"], intent, deadline, journal)
        run_id = run["run_id"]
    finally:
        # Only the subscription created in this process is released.
        pending_error = sys.exc_info()[0] is not None
        try:
            api.request(LIVE + "/subscriptions/" + quote(sub["subscription_id"], safe=""), scope=scope, method="DELETE")
        except (ValueError, RuntimeError, OSError) as error:
            journal("subscription_release_failed", subscription_id=sub["subscription_id"], diagnosis=str(error))
            if not pending_error:
                raise
    verify_sample_clock(frames)
    check_output_descendants(args.output_root, local_store)
    main, server_source, stage = resolve_result(local_store, storage["output_dir"], run_id)
    declaration = next(d for d in monitor_declarations(script_bytes) if d["monitor_id"] == MONITOR)
    config = {"min_abs_mz": 0.5, "charge_threshold": 0.25, "power": 4.0, **declaration["config"]}
    request = {"operation": "track", "object_id": OBJECT, "analysis_device": "cpu",
               "support": monitor["support"], "source": {"kind": "artifact_path", "path": server_source,
               "stage_id": STAGE}, "parameters": {"config": config}}
    job = api.request(CURRENT + "/analysis/textures/jobs", scope=scope, body=request)
    job = wait_for(deadline, lambda: api.request(CURRENT + "/analysis/textures/jobs/" + quote(job["job_id"], safe=""),
                                                 scope=scope),
                   lambda j: j.get("status") in ("completed", "failed", "cancelled"), "Replay job")
    if job.get("status") != "completed" or not job.get("result_id"):
        raise RuntimeError(f"Replay failed: {job}")
    result_path = CURRENT + "/analysis/textures/results/" + quote(job["result_id"], safe="")
    result = api.request(result_path, scope=scope)
    if not (result.get("completeness") or {}).get("is_complete"):
        raise ValueError("Replay result is incomplete")
    samples, offset = [], 0
    while True:
        page = api.request(result_path + "/tracks?" + urlencode({"offset": offset, "limit": 1000}), scope=scope)
        if page.get("offset") != offset or page.get("result_id") != job["result_id"]:
            raise ValueError("Replay page identity mismatch")
        samples.extend(page["samples"])
        offset += len(page["samples"])
        if offset == page["total_samples"]:
            break
        if not page["samples"] or offset > page["total_samples"]:
            raise ValueError("Replay pagination is incomplete")
    comparison = compare_samples(frames, samples, 2, args.position_atol_m, args.charge_atol)
    checked_status(api, owner)
    archive = download_session(api, args.archive, owner, run_id, expected_source_sha256=sha(script_bytes))
    final = baseline(api)
    if final != original:
        raise ValueError("The original active session or authored model changed during verification")
    if not active_observation:
        journal("partial", session=owner, run_id=run_id, result_id=job["result_id"],
                source=str(main), comparison=comparison, archive=archive,
                observed_during_solve=False, baseline_preserved=True)
        raise ValueError("Replay and archive verified, but no frame was observed while Solve was running")
    journal("verified", session=owner, run_id=run_id, result_id=job["result_id"],
            source=str(main), stage_field_samples=stage["field_sample_count"], comparison=comparison,
            observed_during_solve=active_observation, archive=archive, baseline_preserved=True)
    return {"session": owner, "run_id": run_id, "result_id": job["result_id"], "source": str(main),
            "comparison": comparison, "observed_during_solve": active_observation,
            "archive": archive, "baseline_preserved": True}


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--port", type=int, required=True)
    sub = parser.add_subparsers(dest="action", required=True)
    run = sub.add_parser("run", help="Create one separate slot, solve and compare with Zarr replay")
    run.add_argument("--project", type=Path, required=True)
    run.add_argument("--project-sha256", required=True)
    run.add_argument("--output-root", type=Path, required=True, help="WSL directory mapped to --server-root")
    run.add_argument("--server-root", default="/opt/fullmag/script-output")
    run.add_argument("--archive", type=Path, required=True, help="New WSL session .fms file")
    run.add_argument("--journal", type=Path, required=True, help="New JSONL receipt, including IDs on failure")
    run.add_argument("--resume-journal", type=Path, help="Reuse a verified empty slot from a journal stopped after creation")
    run.add_argument("--timeout", type=int, default=300)
    run.add_argument("--position-atol-m", type=float, default=2e-15)
    run.add_argument("--charge-atol", type=float, default=1e-10)
    export = sub.add_parser("export", help="Download a completed scoped session or pinned project run")
    export.add_argument("--output", type=Path, required=True)
    export.add_argument("--session-scope", help="Canonical scope from the run journal")
    export.add_argument("--run-id", required=True)
    export.add_argument("--project-id")
    export.add_argument("--run-catalog-revision", type=int)
    export.add_argument("--artifact-catalog-revision", type=int)
    args = parser.parse_args()
    if os.name != "posix":
        parser.error("Use WSL for host-backed result and archive paths")
    try:
        api = API(args.port)
        if args.action == "run":
            if args.timeout <= 0 or not all(math.isfinite(x) and x >= 0 for x in
                                              (args.position_atol_m, args.charge_atol)):
                raise ValueError("Invalid timeout or measurement tolerances")
            if not args.journal.is_absolute() or not args.journal.parent.is_dir():
                raise ValueError("Journal must be a new absolute path in an existing directory")
            with args.journal.open("x", encoding="utf-8") as file:
                def journal(event, **values):
                    file.write(json.dumps({"event": event, **values}, allow_nan=False) + "\n")
                    file.flush()
                    os.fsync(file.fileno())
                result = verify_run(api, args, journal)
        else:
            if args.session_scope:
                if any(v is not None for v in (args.project_id, args.run_catalog_revision, args.artifact_catalog_revision)):
                    raise ValueError("Choose either a session scope or a pinned project run")
                status = api.request(CURRENT + "/status", scope=args.session_scope)
                owner = identity(status)
                if scope_header(owner) != args.session_scope:
                    raise ValueError("Session scope is not canonical or has changed")
                result = download_session(api, args.output, owner, args.run_id)
            else:
                if not args.project_id or any(v is None or v < 1 for v in
                    (args.run_catalog_revision, args.artifact_catalog_revision)):
                    raise ValueError("Project ID and both positive catalog revisions are required")
                project = quote(args.project_id, safe="")
                run_id = quote(args.run_id, safe="")
                run = api.request(f"/persistence/projects/{project}/runs/{run_id}")
                if (run.get("project_id") != args.project_id or run.get("run_id") != args.run_id
                    or run.get("catalog_revision") != args.run_catalog_revision or not run.get("tasks")
                    or any(t.get("lifecycle") != "succeeded" for t in run["tasks"])):
                    raise ValueError("Project run identity, revision or completion differs")
                accepted = dict(project_id=args.project_id, run_id=args.run_id,
                                run_catalog_revision=args.run_catalog_revision,
                                artifact_catalog_revision=args.artifact_catalog_revision)
                result = download_session(api, args.output, run_id=args.run_id, accepted=accepted)
    except (ValueError, RuntimeError, OSError, KeyError, TypeError, zipfile.BadZipFile) as error:
        parser.exit(1, f"Verification failed: {error}\n")
    print(json.dumps(result, indent=2, allow_nan=False))


if __name__ == "__main__":
    main()
