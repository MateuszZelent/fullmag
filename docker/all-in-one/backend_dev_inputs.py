"""DEV checkout observations and a separate, opt-in current-package staging check.

A Git index edit and an edit to compiled inputs are different observations.
Neither is permission to change what an existing executable reports. The
shadow report is diagnostic only and never consulted to authorize a hit.
"""
from __future__ import annotations

import hashlib
import json
import os
from pathlib import Path
import stat
import tempfile

import backend_shared_store as shared
from backend_source import staged_paths


SCHEMA = "fullmag.dev-inputs-shadow.v2"
REPORT = "dev-inputs-shadow-v2.json"
INDEX_SCHEMA = "fullmag.dev-git-index.v1"
INDEX_LAUNCH = "dev-git-index-launch-v1.json"
INDEX_COMPARISON = "dev-git-index-comparison-v1.json"
LIMIT = 128 * 1024
CODEC = {"raw": "exact-receipt-bytes-v1", "shared": "json-ascii-sorted-compact-no-lf-v1",
         "projection": "json-utf8-sorted-compact-lf-v2"}
CAPSULE_FIELDS = frozenset({
    "schema_version", "schema", "manifest_filename", "source_mode", "repo_root", "git_common_dir",
    "requested_ref", "resolved_commit", "head_commit", "dirty", "working_tree_dirty", "files",
    "entries", "deleted", "included_untracked", "excluded", "source_digest", "source_digest_sha256",
})
NATIVE_FIELDS = frozenset({
    "schema", "head_commit_full", "head_tree_sha256", "git_status_porcelain_v1",
    "dirty_path_content", "source_snapshot_dirty", "dirty_content_sha256", "source_snapshot_sha256",
    "ignored_non_runtime_dirty",
})


def _sha(data):
    return hashlib.sha256(data).hexdigest()


def _digest(document):
    raw = json.dumps(document, sort_keys=True, ensure_ascii=False, separators=(",", ":"), allow_nan=False)
    return _sha((raw + "\n").encode("utf-8"))


def read_origin(b, receipt, raw):
    """Read v1 only from the verified receipt. Do not assign consumer sources to a producer."""
    if (receipt.get("schema") != b.RECEIPT_SCHEMA or receipt.get("state") != "succeeded"
            or json.loads(raw, object_pairs_hook=b._reject_duplicate_keys) != receipt):
        b._fail("unsupported or inconsistent build origin")
    hashes = {"codec": CODEC, "raw_receipt_sha256": _sha(raw),
              "shared_canonical_sha256": _sha(shared.canonical(receipt))}
    binding = receipt.get("shared_package", {})
    if receipt.get("operation") == "direct-compose-cache-reuse":
        producer = binding.get("producer_receipt_sha256")
        if not isinstance(producer, str) or not b.SHA256_RE.fullmatch(producer):
            b._fail("missing canonical shared producer reference")
        return {**hashes, "kind": "producer-reference", "producer_receipt_sha256": producer}
    if receipt.get("operation") != "direct-compose-build":
        return {**hashes, "kind": "unavailable"}
    source = receipt["source"]
    native = b._validate_native_identity(receipt["native_source_identity"], source["resolved_commit"])
    if (source["source_snapshot_sha256"] != native["source_snapshot_sha256"]
            or receipt["native_source_identity_sha256"] != _digest(native)):
        b._fail("inconsistent native build origin")
    return {
        **hashes, "kind": "direct-build", "commit": source["resolved_commit"],
        "snapshot": native["source_snapshot_sha256"], "dirty": native["source_snapshot_dirty"],
        "toolchain_image_id": receipt["toolchain"]["image_id"],
        "toolchain_sha256": _digest(receipt["toolchain"]), "build_sha256": _digest(receipt["build"]),
        "contracts_sha256": _digest(receipt.get("native_contracts")),
        "artifacts_sha256": _digest(receipt["artifacts"]),
        # The v1 receipt does not disclose the embedded build timestamp.
        "build_timestamp_utc": None,
    }


def _project(b, capsule, native, identity, runtime_image, contracts):
    blockers = set()
    if (set(capsule) - CAPSULE_FIELDS or set(native) != NATIVE_FIELDS
            or capsule.get("entries", capsule["files"]) != capsule["files"]
            or capsule.get("working_tree_dirty", native["source_snapshot_dirty"]) != native["source_snapshot_dirty"]
            or capsule.get("requested_ref") is not None):
        blockers.add("unknown-source-fields")
    files, presentation, known = [], [], {}
    for entry in capsule["files"]:
        path = entry["path"]
        known[path] = entry
        # This is an observation about presentation bytes only. Bind their
        # names and modes, all other files, all deletions and every exclusion.
        if set(entry) != {"path", "mode", "size", "sha256", "type"}:
            blockers.add("unknown-file-fields")
        if ((path.startswith("apps/control-room/src/") and path.endswith((".tsx", ".css")))
                or (path.startswith("docs/guides/") and path.endswith(".md"))):
            presentation.append(entry)
            files.append({key: entry[key] for key in ("path", "mode", "type")})
        else:
            files.append(entry)
    dirty = native["dirty_path_content"]
    status = native["git_status_porcelain_v1"]
    native_payload = {key: value for key, value in native.items()
                      if key not in {"source_snapshot_dirty", "dirty_content_sha256", "source_snapshot_sha256"}}
    if (_digest(dirty) != native["dirty_content_sha256"] or bool(status) != native["source_snapshot_dirty"]
            or _digest(native_payload) != native["source_snapshot_sha256"]
            or {path for row in status for path in row["paths"]} != {item["path"] for item in dirty}
            or any(set(row) != {"paths", "status"} for row in status)):
        blockers.add("inconsistent-snapshot")
    for item in dirty:
        name = item["path"]
        if item.get("kind") == "regular_file":
            if (set(item) != {"path", "kind", "mode", "sha256", "git_index_entries"} or name not in known
                    or any(item[key] != known[name][key] for key in ("mode", "sha256"))):
                blockers.add("unbound-dirty-input")
        elif (item.get("kind") != "missing" or name not in capsule["deleted"]
              or set(item) != {"path", "kind", "mode", "git_index_entries"}):
            blockers.add("unbound-dirty-input")
        if any(set(index) != {"stage", "object_id", "mode"} or index["stage"] != 0
               or index["mode"] not in ("100644", "100755") or not b.GIT_OBJECT_RE.fullmatch(index["object_id"])
               for index in item["git_index_entries"]):
            blockers.add("unsupported-index")
    if (contracts or identity.get("native_contracts") or identity["build"]["cargo_profile"] != "backend-dev"
            or any(os.environ.get(key) for key in ("FULLMAG_BUILD_VERSION", "FULLMAG_SOURCE_GIT_COMMIT",
                   "FULLMAG_SOURCE_SNAPSHOT_SHA256", "FULLMAG_LLG_RK45_CONFIGURATION_SHA256"))):
        blockers.add("strict-build-or-qualification")
    # Keep every v1 input, including future keys, except for the three source
    # bindings represented independently below. The real v1 key is unchanged.
    build = {key: value for key, value in identity.items()
             if key not in {"native_source_identity", "runtime_source_digest", "resolved_commit"}}
    parts = {
        "files": _digest(files), "deleted": _digest(capsule["deleted"]), "excluded": _digest(capsule["excluded"]),
        "dirty": native["source_snapshot_dirty"], "runtime_filter": native["ignored_non_runtime_dirty"],
        "toolchain_and_build": _digest(build), "runtime_image_id": runtime_image,
        "environment": b._dev_environment_sha256(),
    }
    return {
        "schema": "fullmag.dev-inputs.v2", "components": parts, "effective_sha256": _digest(parts),
        "index_sha256": _digest({"status": status, "included_untracked": capsule["included_untracked"],
                                 "entries": [[item["path"], item["git_index_entries"]] for item in dirty]}),
        "presentation_sha256": _digest(presentation), "strict_key": shared.key_for(identity),
        "source_digest": capsule["source_digest"], "strict_reasons": sorted(blockers),
    }


def _index_scope(b):
    """Only an ordinary managed Linux DEV process may use this policy."""
    unit = os.environ.get("FULLMAG_BACKEND_CACHE_UNIT_KEY", "")
    runtime = os.environ.get("FULLMAG_RUNTIME_IMAGE_ID", "")
    strict = ("FULLMAG_SOURCE_GIT_COMMIT", "FULLMAG_SOURCE_SNAPSHOT_SHA256", "FULLMAG_SOURCE_WORKTREE_STATE",
              "FULLMAG_SOURCE_COMMIT", "FULLMAG_BUILD_VERSION", "FULLMAG_LLG_RK45_CONFIGURATION_SHA256",
              "FULLMAG_DOCKER_PREVIOUS_CONFIG_SHA256", "FULLMAG_DEVELOPMENT_TERMINAL_OBSERVATION_STDIN",
              *b.DEV_PREBUILT_DIRECTORIES)
    if (not b._git_index_reuse() or not b.SHA256_RE.fullmatch(unit) or not b.IMAGE_RE.fullmatch(runtime)
            or os.environ.get("FULLMAG_PRIVATE_GROUP_STORAGE") != "group-volume-v1"
            or os.environ.get("FULLMAG_SESSION_STORAGE_PROFILE") != "linux-native-v1"
            or os.environ.get("FULLMAG_DOCKER_ROLE") != "backend"
            or os.environ.get("FULLMAG_BACKEND_CARGO_PROFILE") != b.BACKEND_CARGO_PROFILE
            or os.environ.get("FULLMAG_SHARED_BACKEND_STORE") != str(shared.ROOT)
            or os.environ.get("FULLMAG_SHARED_BACKEND_GROUP") != "groups/" + unit
            or any(key in os.environ for key in strict)
            or any(key.startswith(("FULLMAG_CONTAINER_RECOVERY_", "FULLMAG_ACCEPTED_REATTACH_",
                                   "FULLMAG_TERMINAL_OBSERVATION_", "FULLMAG_RUNTIME_UNCLAIMED_CANCELLATION_",
                                   "FULLMAG_DOCKER_POST_BUILD_CONTINUATION", "FULLMAG_ISOLATED_SNAPSHOT_START",
                                   "FULLMAG_RUNTIME_SERVICE_SOURCE_", "FULLMAG_QUALIFICATION_")) for key in os.environ)):
        return None
    return {"schema": INDEX_SCHEMA, "unit_key": unit, "runtime_image_id": runtime}


def _index_projection(b, doc, identity, scope):
    capsule, native, sparse, _ = b._validate_live_manifest(doc)
    if (sparse or set(capsule) != CAPSULE_FIELDS or capsule["source_digest_sha256"] != doc["source_digest"]
            or capsule["head_commit"] != doc["resolved_commit"] or capsule["manifest_filename"] != "manifest.json"
            or capsule["repo_root"] != doc["source_root"] or capsule["git_common_dir"] != doc["git_common_dir"]
            or capsule["dirty"] is not True or capsule["working_tree_dirty"] is not True
            or native["source_snapshot_dirty"] is not True or native["ignored_non_runtime_dirty"] is not True
            or native != identity["native_source_identity"] or "soname_aliases" in identity
            or identity["build"]["package_profile"] != b.package_policy.baseline()
            or identity["toolchain"]["image_id"] != os.environ.get("FULLMAG_TOOLCHAIN_IMAGE_ID")
            or not b.DEV_CUDA_TARGET_RE.fullmatch(identity["build"]["cuda_architectures"] or "")
            or any(isinstance(item, dict) and set(item) != {"type", "path", "pinned_commit"}
                   for item in capsule["excluded"])):
        return None
    projection = _project(b, capsule, native, identity, scope["runtime_image_id"], ())
    return None if projection["strict_reasons"] else projection


def bind_index_origin(b, manifest, receipt, identity):
    """Attach the producer's own projection only during direct publication."""
    scope = _index_scope(b)
    if not scope or "native_contracts" in receipt or not receipt["native_source_identity"]["source_snapshot_dirty"]:
        return
    doc, raw = b._read_json(manifest, "publisher source", 64 * 1024**2)
    if (receipt["source"]["manifest_sha256"] != _sha(raw)
            or receipt["source"]["live_manifest_sha256"] != doc["live_manifest_sha256"]
            or receipt["source"]["source_digest"] != doc["source_digest"]
            or receipt["native_source_identity"] != doc["native_source_identity"]):
        b._fail("DEV Git index publisher capture changed")
    projection = _index_projection(b, doc, identity, scope)
    if projection is not None:
        receipt["dev_git_index_origin"] = {**scope, "dev_inputs_v2": projection}


def index_proof(b, manifest, toolchain, receipt, raw):
    """Check a fully verified local publisher. Never a shared or recovery selector."""
    scope = _index_scope(b)
    if (not scope or receipt.get("operation") != "direct-compose-build"
            or not isinstance(receipt.get("dev_git_index_origin"), dict)
            or not isinstance(receipt["dev_git_index_origin"].get("dev_inputs_v2"), dict)
            or not isinstance(receipt.get("source"), dict) or not isinstance(receipt.get("native_source_identity"), dict)
            or receipt.get("qualification") != "NOT VERIFIED"
            or set(receipt) != {"schema", "state", "operation", "qualification", "command", "source",
                                "native_source_identity", "native_source_identity_sha256", "toolchain",
                                "execution_lanes", "build", "artifacts", "shared_package", "dev_git_index_origin"}):
        return None
    doc, captured = b._read_json(manifest, "staged DEV source", 64 * 1024**2)
    native = receipt["native_source_identity"]
    fresh = doc["native_source_identity"]
    if native == fresh:
        return None
    identity = b._shared_package_identity(manifest, toolchain, b._dev_cuda_architectures())
    consumer = _index_projection(b, doc, identity, scope)
    if not consumer:
        return None
    # Compare every actual v1 input, including future fields, against the
    # publisher's unmodified v1 key. Only the two Git observations may differ.
    inputs = {**identity, "native_source_identity": native}
    binding = {"schema": shared.SCHEMA, "key": shared.key_for(inputs), "inputs": inputs, "reuse": "publisher"}
    source = receipt["source"]
    if (receipt["shared_package"] != binding or receipt["toolchain"] != toolchain
            or receipt["command"] != ["/usr/bin/make", "install-cli-dev"]
            or receipt["build"] != {**identity["build"], "make_log": "direct-backend-build.log"}
            or set(source) != {"manifest_sha256", "source_mode", "source_snapshot_sha256", "source_digest",
                               "runtime_source_digest", "resolved_commit", "live_manifest_sha256"}
            or source["source_mode"] != b.LIVE_SOURCE_MODE or source["resolved_commit"] != doc["resolved_commit"]
            or source["runtime_source_digest"] != identity["runtime_source_digest"]):
        return None
    origin = read_origin(b, receipt, raw)
    staged = staged_paths(native, fresh)
    if not staged:
        return None
    # A newly tracked file moves out of included_untracked. Verify the exact
    # former capsule digest too, including UI bytes, deletions and gitlink pins.
    previously_untracked = {row["paths"][0] for row in native["git_status_porcelain_v1"]
                            if row["status"] == "??"}
    capsule = doc["source_manifest"]
    prior_files = sorted(set(capsule["included_untracked"]) | previously_untracked)
    prior_capsule = {**capsule, "included_untracked": prior_files, "source_digest": source["source_digest"]}
    if b._source_manifest_digest(prior_capsule) != source["source_digest"]:
        return None
    producer = receipt["dev_git_index_origin"].get("dev_inputs_v2")
    if (receipt["dev_git_index_origin"] != {**scope, "dev_inputs_v2": producer}
            or producer != _project(b, prior_capsule, native, inputs, scope["runtime_image_id"], ())
            or producer["strict_reasons"] or producer["components"] != consumer["components"]
            or producer["presentation_sha256"] != consumer["presentation_sha256"]):
        return None
    try:
        _, provenance = b._read_json(b.PROVENANCE_PATH, "current DEV provenance", 8 * 1024**2)
    except b.BackendBuildError:
        # An absent or unreadable local proof cannot authorize this shortcut.
        # Leave the strict path (including its checks for unsafe files) intact.
        return None
    if provenance != b._canonical(b._runtime_provenance_record(b.PACKAGE_ROOT, receipt, raw)):
        return None
    if (b._sha256_file(manifest, "staged DEV capture", 64 * 1024**2)[0] != _sha(captured)
            or b._sha256_file(b.PACKAGE_ROOT / "backend-build-receipt.json",
                              "staged DEV receipt", 8 * 1024**2)[0] != origin["raw_receipt_sha256"]):
        b._fail("DEV Git index capture or receipt changed")
    return {**scope, "build_origin": origin, "dev_inputs_v2": producer, "staged_files": len(staged),
            "capture": {"capture_id": doc["capture_id"], "manifest_sha256": _sha(captured)},
            "launch_binding": {"checkout_commit": doc["resolved_commit"], "checkout_snapshot": fresh["source_snapshot_sha256"],
                               "consumer": consumer, "v1_decision": "cache-miss"}}


def confirm_index_reuse(b, manifest, toolchain, receipt, raw, recapture, *, running=False):
    """Recheck under the group lock and persist the decision before relying on it."""
    proof = index_proof(b, manifest, toolchain, receipt, raw)
    if proof is None:
        return False
    initial = proof.pop("capture")
    confirmed = index_proof(b, recapture(), toolchain, receipt, raw)
    capture = confirmed.pop("capture") if confirmed else None
    if confirmed != proof or capture["capture_id"] == initial["capture_id"]:
        b._fail("DEV Git index proof changed during recapture")
    phase = "running-comparison" if running else "before-exec"
    proof["launch_binding"].update(phase=phase, **capture)
    proof["launch_binding"]["probe_pid" if running else "launcher_pid"] = os.getpid()
    path = b.BACKEND_CONTROL_ROOT / (INDEX_COMPARISON if running else INDEX_LAUNCH)
    if path.exists() or path.is_symlink():
        if shared.safe_path(path).st_nlink != 1:
            b._fail("linked DEV Git index record")
        previous, _ = b._read_json(path, "previous DEV Git index record", LIMIT)
        if (previous.get("schema") != INDEX_SCHEMA or previous.get("unit_key") != proof["unit_key"]
                or previous.pop("report_sha256", None) != _digest(previous)):
            b._fail("unrecognized DEV Git index record")
    _save(b, path, proof)
    return True


def _previous(b, path, unit, origin):
    if not path.exists() and not path.is_symlink():
        return None
    if shared.safe_path(path).st_nlink != 1:
        b._fail("linked shadow record")
    report, _ = b._read_json(path, "previous DEV shadow", LIMIT)
    if report.get("schema") != SCHEMA or report.get("unit_key") != unit:
        b._fail("foreign DEV comparison record")
    checksum = report.pop("report_sha256", None)
    if (checksum != _digest(report) or origin is None or report.get("build_origin") != origin
            or report.get("mode") != "shadow-only" or report.get("authorizes_reuse") is not False):
        return None
    prior = report.get("dev_inputs_v2")
    if (not isinstance(prior, dict) or prior.get("schema") != "fullmag.dev-inputs.v2"
            or prior.get("effective_sha256") != _digest(prior["components"])):
        return None
    return prior


def _save(b, path, report):
    data = b._canonical({**report, "report_sha256": _digest(report)})
    if len(data) > LIMIT:
        b._fail("DEV comparison exceeds evidence budget")
    fd, filename = tempfile.mkstemp(prefix=".dev-inputs-", dir=path.parent)
    try:
        with os.fdopen(fd, "wb") as stream:
            stream.write(data)
            stream.flush()
            os.fsync(stream.fileno())
        os.replace(filename, path)
        b._fsync_directory(path.parent, "DEV comparison control namespace")
    finally:
        Path(filename).unlink(missing_ok=True)


def record(b, manifest, toolchain, previous, selected, decision, contracts):
    """Called under the runtime group lock, after v1 publication, before exec."""
    unit = os.environ.get("FULLMAG_BACKEND_CACHE_UNIT_KEY", "")
    runtime = os.environ.get("FULLMAG_RUNTIME_IMAGE_ID", "")
    if (not b.SHA256_RE.fullmatch(unit) or not b.IMAGE_RE.fullmatch(runtime)
            or decision not in ("cache-hit", "published", "recovery")):
        b._fail("incomplete DEV comparison binding")
    path = b.BACKEND_CONTROL_ROOT / REPORT
    old_origin = read_origin(b, *previous[:2]) if previous is not None else None
    prior = _previous(b, path, unit, old_origin)
    origin = read_origin(b, *selected)
    doc, raw = b._read_json(manifest, "DEV shadow source", 64 * 1024**2)
    capsule, native, _, _ = b._validate_live_manifest(doc)
    identity = b._shared_package_identity(manifest, toolchain, b._dev_cuda_architectures(),
                                          required_native_contracts=contracts)
    observed = _project(b, capsule, native, identity, runtime, contracts)
    if (b._sha256_file(manifest, "DEV shadow source", 64 * 1024**2)[0] != _sha(raw)
            or b._sha256_file(b.PACKAGE_ROOT / "backend-build-receipt.json",
                              "DEV shadow receipt", 8 * 1024**2)[0] != origin["raw_receipt_sha256"]):
        b._fail("DEV shadow source or current receipt changed")
    receipt = selected[0]
    binding = receipt.get("shared_package", {})
    # Do not backfill a historical producer from a fresh checkout. A new
    # producer record requires its original exact capture and every v1 input.
    producer = None
    if decision == "cache-hit" and old_origin == origin:
        producer = prior
    elif (decision == "published" and origin["kind"] == "direct-build"
          and receipt["source"].get("manifest_sha256") == _sha(raw)
          and receipt["native_source_identity"] == native and receipt["toolchain"] == toolchain
          and receipt["source"].get("source_digest") == capsule["source_digest"]
          and binding.get("reuse") == "publisher" and binding.get("schema") == shared.SCHEMA
          and binding.get("inputs") == identity and binding.get("key") == observed["strict_key"]):
        producer = observed

    match = None
    reasons = set(observed["strict_reasons"])
    if decision == "recovery":
        reasons.add("recovery")
    if origin["kind"] != "direct-build" or producer is None:
        reasons.add("unverified-selected-producer")
    if prior is not None:
        reasons.update(prior["strict_reasons"])
        reasons.update(name for name, value in observed["components"].items()
                       if prior["components"].get(name) != value)
        match = not reasons and prior["effective_sha256"] == observed["effective_sha256"]
    else:
        reasons.add("no-verified-producer-projection")
    report = {
        "schema": SCHEMA, "unit_key": unit, "mode": "shadow-only", "authorizes_reuse": False,
        "qualification": "NOT VERIFIED", "build_origin": origin, "dev_inputs_v2": producer,
        "comparison": {
            "previous_build_origin": old_origin, "projected_match": match, "reasons": sorted(reasons),
            "index_changed": prior is not None and prior["index_sha256"] != observed["index_sha256"],
            "presentation_changed": prior is not None and prior["presentation_sha256"] != observed["presentation_sha256"],
            "strict_key_match": prior is not None and prior["strict_key"] == observed["strict_key"],
        },
        "launch_binding": {
            "phase": "before-exec", "launcher_pid": os.getpid(), "runtime_image_id": runtime,
            "v1_decision": decision, "capture_id": doc["capture_id"], "checkout_commit": capsule["resolved_commit"],
            "checkout_snapshot": native["source_snapshot_sha256"], "consumer": observed,
        },
    }
    _save(b, path, report)
