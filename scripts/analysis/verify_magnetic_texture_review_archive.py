"""Verify Magnetic Textures scene records through a real isolated FMS round trip.

Requires an explicitly scoped, completed source session with a saved
workspace, track selection and analysis recipe. Creates one non-current slot,
copies the authored scene, syncs its Python source, exports compact FMS
and imports it into that same slot. The default session stays pinned even
when the source is another tab.
No Solve, activation, deletion or import into the source is performed.

Compact FMS deliberately omits solver fields. This verifies scene registry
retention, not measured data restoration or UI selection/rebinding.
"""
from __future__ import annotations

import argparse
import base64
import hashlib
import io
import json
import os
from pathlib import Path, PurePosixPath
import re
import sys
from urllib.parse import parse_qsl
from uuid import uuid4
import zipfile

from verify_magnetic_texture_project import (
    API, CURRENT, LIVE, MAX_ARCHIVE_BYTES, MAX_EXPANDED_BYTES, MAX_MEMBER_BYTES,
    checked_status, identity, scope_header, sha,
)

MODULE = "analysis.magnetic-textures"
SETTINGS = MODULE + ".workspace-settings.v1"
REVIEW = MODULE + ".track-corrections.v1"
RECIPE = MODULE + ".analysis-recipe.v1"
HEX = re.compile(r"[a-f0-9]{64}")
ID = re.compile(r"[A-Za-z0-9_.:-]{1,160}")
MAX_SCENE_BYTES = 8 * 1024**2


def canonical(value):
    return json.dumps(value, sort_keys=True, ensure_ascii=False, separators=(",", ":"), allow_nan=False).encode()


def require(condition, message):
    if not condition:
        raise ValueError(message)


def parse_scope(scope, confirmed):
    pairs = parse_qsl(scope, strict_parsing=True)
    require([k for k, _ in pairs] == ["session", "epoch", "request_scope_epoch"], "Invalid scope")
    require(pairs[0][1] == confirmed and re.fullmatch(r"[A-Za-z0-9_-]+", confirmed or ""),
            "Explicit source session does not match scope")
    require(all(v for _, v in pairs), "Incomplete scope")
    owner = dict(zip(("session_id", "session_epoch", "request_scope_epoch"), (v for _, v in pairs)))
    require(scope_header(owner) == scope, "Scope is not canonical")
    return owner


def valid_proof(proof):
    return (isinstance(proof, dict) and proof.get("kind") == "active_session"
            and proof.get("discretization") in ("fdm", "fem")
            and all(isinstance(proof.get(k), str) and HEX.fullmatch(proof[k])
                    for k in ("sha256", "scopeSha256", "execution")))


def same_proof(a, b):
    return valid_proof(a) and valid_proof(b) and all(
        a[k] == b[k] for k in ("kind", "sha256", "scopeSha256", "discretization", "execution"))


def definitions(scene):
    require(isinstance(scene, dict), "Scene is absent")
    defs = (scene.get("analysis") or {}).get("postprocessing_definitions", [])
    require(isinstance(defs, list), "Invalid scene definition registry")
    result = {}
    for d in defs:
        require(isinstance(d, dict) and isinstance(d.get("definition_id"), str), "Invalid definition")
        require(d["definition_id"] not in result, "Duplicate definition ID")
        result[d["definition_id"]] = d
    return result


def texture_records(scene, require_source=False):
    selected = {k: {} for k in (SETTINGS, REVIEW, RECIPE)}
    for ident, d in definitions(scene).items():
        schema = d.get("definition_schema")
        if d.get("module_id") != MODULE or schema not in selected:
            continue
        settings = d.get("settings")
        require(isinstance(settings, dict), "Invalid texture settings")
        if schema == SETTINGS:
            require(isinstance(settings.get("settings"), dict), "Workspace settings missing")
        elif schema == REVIEW:
            binding = settings.get("sceneBinding") or {}
            require(valid_proof(binding.get("sourceProof")) and isinstance(binding.get("digest"), str)
                    and HEX.fullmatch(binding["digest"]), "Review source proof missing")
            tracks = settings.get("selectedTrackIds")
            require(isinstance(tracks, list) and tracks and all(
                isinstance(t, str) and ID.fullmatch(t) and t in (binding.get("tracks") or {})
                for t in tracks), "A bound track selection is required")
        elif schema == RECIPE:
            recipe = settings.get("recipe") or {}
            require(valid_proof(recipe.get("sourceProof")) and isinstance(recipe.get("resultId"), str)
                    and ID.fullmatch(recipe["resultId"]), "Analysis recipe proof missing")
        selected[schema][ident] = d
    if require_source:
        require(all(selected.values()), "Source must contain saved workspace, bound selection and analysis recipe")
    return selected


def inspect_compact(raw, owner_id, expected, script):
    require(len(raw) <= MAX_ARCHIVE_BYTES, "Archive exceeds verification limit")
    with zipfile.ZipFile(io.BytesIO(raw)) as z:
        infos = z.infolist()
        require(len({i.filename for i in infos}) == len(infos)
                and sum(i.file_size for i in infos) <= MAX_EXPANDED_BYTES, "Duplicate or oversized archive")
        for i in infos:
            p = PurePosixPath(i.filename)
            require(not p.is_absolute() and ".." not in p.parts and "\\" not in i.filename
                    and i.file_size <= MAX_MEMBER_BYTES, "Unsafe archive member")
        require(z.testzip() is None, "Corrupt archive")
        manifest = json.loads(z.read("manifest/session.json"))
        require(manifest.get("format") in ("fullmag.session.v1", "fullmag.session.v2")
                and manifest.get("session_id") == owner_id and manifest.get("profile") == "compact",
                "Archive identity or profile differs")
        snapshot = json.loads(z.read("project/current_live_snapshot.json"))
        require((snapshot.get("session") or {}).get("session_id") == owner_id, "Snapshot identity differs")
        require(snapshot.get("live_state") is None and not snapshot.get("scalar_rows")
                and not snapshot.get("latest_fields"), "Compact archive unexpectedly contains solver data")
        scene = json.loads(z.read("project/scene_document.json"))
        require(scene == snapshot.get("scene_document"), "Archived scene and snapshot differ")
        require(texture_records(scene, True) == expected, "Archived texture registry differs")
        require("project/main.py" in z.namelist() and z.read("project/main.py") == script,
                "Archived script differs from the synchronized scene")
        return {"sha256": sha(raw), "bytes": len(raw), "session_id": owner_id, "script_sha256": sha(script)}


def safe_output(path):
    require(path.is_absolute() and path.parent.is_dir() and path.parent.resolve() == path.parent
            and not path.exists() and not path.is_symlink(), "Output must be a new absolute file in an unlinked directory")


def write_new(path, data):
    safe_output(path)
    fd = os.open(path, os.O_WRONLY | os.O_CREAT | os.O_EXCL | getattr(os, "O_NOFOLLOW", 0), 0o600)
    with os.fdopen(fd, "wb") as stream:
        stream.write(data)
        stream.flush()
        os.fsync(stream.fileno())


class Journal:
    def __init__(self, path):
        safe_output(path)
        fd = os.open(path, os.O_WRONLY | os.O_CREAT | os.O_EXCL | getattr(os, "O_NOFOLLOW", 0), 0o600)
        self.stream = os.fdopen(fd, "wb")

    def __call__(self, event, **values):
        self.stream.write(canonical({"event": event, **values}) + b"\n")
        self.stream.flush()
        os.fsync(self.stream.fileno())

    def close(self):
        self.stream.close()


def self_contained_magnetization(scene):
    """Distinguish scene presets from file-backed magnetization in an isolated copy."""
    def embedded(value):
        if isinstance(value, dict):
            return all(not (key in {"source", "dataset", "source_format", "sample_index", "file",
                                    "path", "uri", "url", "source_asset"} or key.endswith(("_path", "_uri")))
                       or field is None for key, field in value.items()) and all(map(embedded, value.values()))
        return not isinstance(value, list) or all(map(embedded, value))

    assets = scene.get("magnetization_assets", [])
    return isinstance(assets, list) and all(
        isinstance(asset, dict) and asset.get("kind") == "preset_texture"
        and isinstance(asset.get("preset_kind"), str) and asset["preset_kind"]
        and embedded(asset) for asset in assets
    )


def read_state(api, owner):
    # The scene and Results registry are distinct public resources.
    scope = scope_header(owner)
    scene = api.request(CURRENT + "/model/scene", scope=scope)
    registry = api.request(CURRENT + "/analysis/postprocessing/definitions", scope=scope)
    require(type(scene.get("revision")) is int and registry.get("scene_revision") == scene["revision"],
            "Scene and registry revisions differ")
    defs = registry.get("definitions")
    require(isinstance(defs, list), "Scene registry unavailable")
    return scene, {"analysis": {"postprocessing_definitions": defs}}


def without_revisions(records):
    return {schema: {ident: {k: v for k, v in d.items() if k != "revision"}
                     for ident, d in group.items()}
            for schema, group in records.items()}


def copy_records(api, target, records):
    scope = scope_header(target)
    pending = {ident: d for group in records.values() for ident, d in group.items()}
    while pending:
        scene, registry = read_state(api, target)
        present = definitions(registry)
        ready = [d for d in pending.values() if not d.get("parent_definition_id")
                 or d["parent_definition_id"] in present]
        require(ready, "A texture definition depends on an unavailable parent")
        d = ready[0]
        response = api.request(CURRENT + "/analysis/postprocessing/definitions", scope=scope,
                               body={"expected_scene_revision": scene["revision"], "definition": d})
        copied = response.get("definition") or {}
        require({k:v for k,v in copied.items() if k != "revision"} ==
                {k:v for k,v in d.items() if k != "revision"}, "Copied definition differs")
        del pending[d["definition_id"]]


def sessions(api):
    values = api.request("/sessions").get("sessions")
    require(isinstance(values, list), "Session registry unavailable")
    return values


def default_session(rows):
    current = [r for r in rows if r.get("current")]
    require(len(current) == 1, "Expected one default session")
    return parse_scope(current[0].get("session_scope") or "", current[0].get("session_id"))


def require_pinned(rows, source, baseline):
    require(default_session(rows) == baseline, "Default session changed")
    matches = [r for r in rows if r.get("session_id") == source["session_id"]]
    require(len(matches) == 1 and matches[0].get("session_scope") == scope_header(source),
            "Source session changed")


def target_owner(api, target_id, source, name, baseline):
    source_id = source["session_id"]
    require(target_id != source_id and re.fullmatch(r"[A-Za-z0-9_-]+", target_id or ""), "Invalid target ID")
    rows = sessions(api)
    require_pinned(rows, source, baseline)
    matches = [r for r in rows if r.get("session_id") == target_id]
    require(len(matches) == 1 and not matches[0].get("current") and matches[0].get("name") == name
            and isinstance(matches[0].get("session_scope"), str), "Target is not the isolated named slot")
    status = api.request(CURRENT + "/status", scope=matches[0]["session_scope"])
    owner = identity(status)
    require(owner["session_id"] == target_id and scope_header(owner) == matches[0]["session_scope"],
            "Target scope differs")
    checked_status(api, owner)
    return owner


def check_source(api, owner, run_id, baseline):
    require_pinned(sessions(api), owner, baseline)
    checked_status(api, owner)
    run = api.request(CURRENT + "/simulation/runs/current", scope=scope_header(owner))
    require(run.get("session_id") == owner["session_id"] and run.get("run_id") == run_id
            and run.get("status") in ("completed", "succeeded"), "Source run is not confirmed complete")


def verify_source_recipe(api, owner, run_id, records):
    # At least one saved recipe must point to a real result owned by this slot.
    # An evicted result is insufficient evidence and stops the check.
    for d in records[RECIPE].values():
        # Do not dereference a result from another run in a saved scene.
        if (d.get("data_ref") or {}).get("run_id") not in (run_id, "current"):
            continue
        recipe = d["settings"]["recipe"]
        proof = recipe["sourceProof"]
        rid = recipe["resultId"]
        manifest = api.request(CURRENT + "/analysis/textures/results/" + rid, scope=scope_header(owner))
        source = manifest.get("source") or {}
        provenance = manifest.get("provenance") or {}
        if (manifest.get("result_id") == rid and source.get("source_kind") == "active_session"
            and source.get("session_id") == owner["session_id"]
            and source.get("run_id") == run_id and manifest.get("operation") == recipe.get("operation")
            and source.get("portable_content_sha256") == proof["sha256"]
            and ({"fdm": "fdm", "fem": "fem", "fem_tet4_p1": "fem", "fem_p1": "fem"}
                 .get(provenance.get("discretization"))) == proof["discretization"]):
            if any(same_proof((r["settings"].get("sceneBinding") or {}).get("sourceProof"), proof)
                   for r in records[REVIEW].values()):
                return proof, rid
    raise ValueError("No matching source-owned result and saved track review")


def verify_roundtrip(api, owner, run_id, archive_path, journal):
    baseline = default_session(sessions(api))
    check_source(api, owner, run_id, baseline)
    scene, registry = read_state(api, owner)
    require(len(canonical([scene, registry])) <= MAX_SCENE_BYTES, "Source scene exceeds verification budget")
    require(self_contained_magnetization(scene) and all(
        not (obj.get("geometry") or {}).get("source_asset")
        and not ((obj.get("geometry") or {}).get("geometry_params") or {}).get("source")
        for obj in scene.get("objects", [])),
        "This isolated check does not copy external geometry or magnetization assets")
    expected = texture_records(registry, True)
    proof, result_id = verify_source_recipe(api, owner, run_id, expected)
    # Negative guard test changes only a local copy of the proof.
    changed = {**proof, "sha256": ("0" if proof["sha256"][0] != "0" else "1") + proof["sha256"][1:]}
    require(not same_proof(proof, changed), "Changed field proof was not rejected")
    journal("source_verified", source_session_id=owner["session_id"], run_id=run_id,
            default_session_id=baseline["session_id"],
            scene_sha256=sha(canonical([scene, registry])), result_id=result_id, changed_proof_rejected=True)
    nonce = uuid4().hex
    name = "Magnetic texture review verification " + nonce
    journal("creating_slot", name=name)
    # Do not retry if the outcome is uncertain.
    created = api.request("/sessions", body={"name": name, "backend": "fdm", "device": "cpu",
                         "precision": "double", "replace_current": False, "create_new_slot": True})
    target_id = created["session_id"]
    journal("slot_created", session_id=target_id)
    target = target_owner(api, target_id, owner, name, baseline)
    target_scope = scope_header(target)
    pristine, pristine_registry = read_state(api, target)
    solver = api.request(CURRENT + "/simulation/solver/status", scope=target_scope)
    commands = api.request(CURRENT + "/simulation/commands", scope=target_scope)
    monitors = api.request(LIVE, scope=target_scope)
    require(pristine.get("revision") == 0 and not pristine.get("objects") and not definitions(pristine_registry)
            and not solver.get("is_busy") and solver.get("can_accept_commands") and not solver.get("run_id")
            and not commands.get("commands") and not monitors.get("subscriptions") and not monitors.get("monitors"),
            "Target is not a pristine never-solved slot")
    checked_status(api, target)
    api.request(CURRENT + "/model/transactions", scope=target_scope, body={
        "kind": "replace_scene", "base_revision": 0, "scene": {k:v for k,v in scene.items() if k != "analysis"}})
    copy_records(api, target, expected)
    target_scene, target_registry = read_state(api, target)
    target_records = texture_records(target_registry, True)
    require(without_revisions(target_records) == without_revisions(expected), "Copied registry differs")
    checked_status(api, target)
    # A new scene-only slot has no Python file. Render the committed revision
    # after copying all definitions, exclusively in this never-solved slot.
    revision = target_scene["revision"]
    sync = api.request(CURRENT + "/model/syncs", scope=target_scope,
                       body={"expected_scene_revision": revision})
    script = sync.get("source")
    require(sync.get("written") is True and sync.get("written_to") == "script"
            and sync.get("scene_revision") == revision and isinstance(script, str) and script.strip()
            and sync.get("bytes_written") == len(script.encode()), "Invalid script sync for copied scene")
    require(read_state(api, target) == (target_scene, target_registry), "Scene changed during script sync")
    exported = api.request(CURRENT + "/persistence/exports", scope=target_scope,
                           body={"profile": "compact", "name": name, "save_to_source": False})
    require(exported.get("session_id") == target_id and exported.get("profile") == "compact",
            "Export belongs to another slot")
    raw = base64.b64decode(exported["fms_base64"], validate=True)
    require(exported.get("size_bytes") == len(raw), "Export size differs")
    archive = inspect_compact(raw, target_id, target_records, script.encode())
    write_new(archive_path, raw)
    journal("archive_verified", **archive)
    # Revalidate both ownership and target epoch immediately before import.
    check_source(api, owner, run_id, baseline)
    require(read_state(api, owner) == (scene, registry), "Source scene changed")
    require(target_owner(api, target_id, owner, name, baseline) == target, "Target scope changed")
    require(texture_records(read_state(api, target)[1], True) == target_records,
            "Target registry changed")
    journal("importing", target_session_id=target_id, archive_sha256=archive["sha256"])
    imported = api.request(CURRENT + "/persistence/imports", scope=target_scope, body={
        "fms_base64": base64.b64encode(raw).decode(), "restore_mode": "visualization_only"})
    require(imported.get("session_id") == target_id and imported.get("restore_mode") == "visualization_only",
            "Import did not confirm the intended slot")
    restored_owner = target_owner(api, target_id, owner, name, baseline)
    require(restored_owner["request_scope_epoch"] != target["request_scope_epoch"], "Import did not allocate a new request epoch")
    _, restored = read_state(api, restored_owner)
    require(texture_records(restored, True) == target_records, "Restored registry differs")
    check_source(api, owner, run_id, baseline)
    require(read_state(api, owner) == (scene, registry), "Source scene changed")
    journal("verified", source_session_id=owner["session_id"], target_session_id=target_id,
            old_epoch=target["request_scope_epoch"], new_epoch=restored_owner["request_scope_epoch"],
            record_counts={k: len(v) for k, v in expected.items()}, archive_sha256=archive["sha256"],
            registry_sha256=sha(canonical(expected)), changed_proof_rejected=True,
            field_restored=False, ui_rebound=False, solver_executed=False)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--port", type=int, required=True)
    parser.add_argument("--confirm-source-session", required=True)
    parser.add_argument("--session-scope", required=True, help="Canonical scope from the selected source")
    parser.add_argument("--run-id", required=True)
    parser.add_argument("--archive", type=Path, required=True, help="New absolute .fms output path on WSL")
    parser.add_argument("--receipt", type=Path, required=True, help="New absolute JSONL receipt path on WSL")
    args = parser.parse_args()
    journal = None
    try:
        owner = parse_scope(args.session_scope, args.confirm_source_session)
        require(re.fullmatch(r"[A-Za-z0-9_-]+", args.run_id or ""), "Invalid run ID")
        require(args.archive.suffix == ".fms" and args.archive != args.receipt, "Invalid archive output")
        safe_output(args.archive)
        api = API(args.port)
        journal = Journal(args.receipt)
        verify_roundtrip(api, owner, args.run_id, args.archive, journal)
    except (ValueError, RuntimeError, OSError, KeyError, zipfile.BadZipFile) as error:
        if journal:
            journal("partial", error_type=type(error).__name__)
        print("Verification incomplete: " + str(error), file=sys.stderr)
        return 1
    finally:
        if journal:
            journal.close()
    print("Scene registry FMS round trip verified; solver fields and UI rebinding were not tested.")
    return 0


if __name__ == "__main__":
    sys.exit(main())
