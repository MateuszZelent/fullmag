"""Non-authoritative checkout comparison after a completed strict DEV v1 decision.

A Git index edit and an edit to compiled inputs are different observations.
Neither is permission to change what an existing executable reports. Keep one
bounded group-local record, outside the package, store and runtime provenance.
"""
from __future__ import annotations

import hashlib
import json
import os
from pathlib import Path
import stat
import tempfile

import backend_shared_store as shared


SCHEMA = "fullmag.dev-inputs-shadow.v2"
REPORT = "dev-inputs-shadow-v2.json"
LIMIT = 128 * 1024
CODEC = {"raw": "exact-receipt-bytes-v1", "shared": "json-ascii-sorted-compact-no-lf-v1",
         "projection": "json-utf8-sorted-compact-lf-v2"}
# Include build.rs, Make, native dependency selectors and explicit version pins in
# addition to the v1 key. Never persist the environment or its paths in evidence.
ENVIRONMENT = (
    "SOURCE_DATE_EPOCH", "FULLMAG_BUILD_VERSION", "FULLMAG_LLG_RK45_CONFIGURATION_SHA256",
    "FULLMAG_SOURCE_GIT_COMMIT", "FULLMAG_SOURCE_SNAPSHOT_SHA256", "FULLMAG_SOURCE_WORKTREE_STATE",
    "FULLMAG_CMAKE", "FULLMAG_FDM_ENABLE_MPI", "FULLMAG_FDM_ENABLE_MKL",
    "FULLMAG_FEM_WITH_MKL", "FULLMAG_FEM_DEPENDENCY_PREFIX", "FULLMAG_CUDSS_ROOT",
    "FULLMAG_FDM_LIB_DIR", "FULLMAG_FEM_LIB_DIR", "FULLMAG_POSTPROCESS_LIB_DIR",
    "FULLMAG_DOCKER_DEVICE_ACCESS", "CUDACXX", "MKLROOT", "CC", "CXX", "AR", "PATH",
    "CMAKE_PREFIX_PATH", "CMAKE_TOOLCHAIN_FILE", "CUDA_HOME", "CUDA_PATH", "CUDAFLAGS",
    "RUSTC", "RUSTC_WRAPPER", "RUSTC_WORKSPACE_WRAPPER", "RUSTUP_TOOLCHAIN",
)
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
        "environment": _digest({key: os.environ.get(key) for key in ENVIRONMENT}),
    }
    return {
        "schema": "fullmag.dev-inputs.v2", "components": parts, "effective_sha256": _digest(parts),
        "index_sha256": _digest({"status": status, "included_untracked": capsule["included_untracked"],
                                 "entries": [[item["path"], item["git_index_entries"]] for item in dirty]}),
        "presentation_sha256": _digest(presentation), "strict_key": shared.key_for(identity),
        "source_digest": capsule["source_digest"], "strict_reasons": sorted(blockers),
    }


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
