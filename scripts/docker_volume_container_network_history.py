"""Validate the preserved same-store chain after a recovery network failure."""
from __future__ import annotations

from collections.abc import Mapping
from pathlib import PurePosixPath
import re
import uuid

from docker_build_control import canonical
from docker_volume_reconcile import digest, read_raw, require


SCHEMA = "fullmag.docker-container-recovery-network-failure-history.v1"
RAW_RECORDS = {
    "owner": "runtime-control/runtime-services/OWNER.json",
    "process_receipt": "runtime-control/runtime-service/process-tree.json",
    "launch": "runtime-control/runtime-services/LAUNCH.json",
    "config": "runtime-control/runtime-service/docker-all.json",
}
PUBLICATIONS = {"development/current.json", "development/verified.json",
                "backend/runtime-provenance.json", *RAW_RECORDS.values()}


def _object(raw, label):
    import json
    from docker_build_control import BuildControlError
    def unique(pairs):
        value = {}
        for key, item in pairs:
            if key in value:
                raise ValueError("duplicate JSON key " + repr(key))
            value[key] = item
        return value
    try:
        value = json.loads(raw.decode("utf-8", "strict"), object_pairs_hook=unique)
    except (AttributeError, UnicodeDecodeError, ValueError) as error:
        raise BuildControlError(label + " is not valid JSON: " + str(error)) from error
    require(isinstance(value, dict), label + " is not a JSON object")
    return value


def validate_container_recovery_history(
    control, *, request_id, failed_attempt, original, publications, attempts,
    engine_id, compose, network_name,
):
    """Authenticate one failed recovery against the immutable old runtime chain.

    The caller independently checks the live helper, exact network absence,
    full container inventory and the lock. The resulting retained records are
    checked again by the existing publication transaction.
    """
    from docker_volume_container_recovery import (
        _assert_request_matches_abrupt_retained_pins, validate_abrupt_stop_proof,
        validate_operator_authorization, validate_request, validate_runtime_authorization,
    )
    try:
        canonical_id = str(uuid.UUID(request_id))
    except (TypeError, ValueError, AttributeError) as error:
        from docker_build_control import BuildControlError
        raise BuildControlError("Invalid container recovery UUID") from error
    require(request_id == canonical_id, "Container recovery UUID is not canonical")
    error = original.get("error")
    require(isinstance(error, str) and [line.strip() for line in error.splitlines() if line.strip()][:2]
            == [f"Network {network_name} Removing", f"Network {network_name} Removed"],
            "Compose did not confirm removal of the exact previously empty network")
    require(isinstance(failed_attempt, str) and re.fullmatch(r"[0-9a-f]{32}", failed_attempt),
            "Invalid failed development attempt")
    target_terminal = "development/attempts/" + failed_attempt + "/terminal.json"
    require(isinstance(publications, dict) and set(publications) == PUBLICATIONS | {target_terminal}
            and publications[target_terminal] is None
            and all(isinstance(publications[p], bytes) for p in PUBLICATIONS),
            "Same-store recovery publication inventory differs")
    retained = {path: digest(raw) for path, raw in publications.items() if raw is not None}

    def read(path):
        require(isinstance(path, str) and re.fullmatch(r"[A-Za-z0-9_./-]+", path)
                and not path.startswith("/") and ".." not in PurePosixPath(path).parts
                and str(PurePosixPath(path)) == path, "Unsafe recovery history path")
        raw = read_raw(control, path)
        require(isinstance(raw, bytes), "Missing recovery history record: " + path)
        retained[path] = digest(raw)
        return raw, _object(raw, path)

    root = "runtime-services/container-recovery/" + request_id + "/"
    names = ("operator", "authorization", "manifest", "prepared", "absence", "request",
             "attestation", "abrupt-stop-proof")
    records = {name: read(root + name + ".json") for name in names}
    raw = {name: pair[0] for name, pair in records.items()}
    obj = {name: pair[1] for name, pair in records.items()}
    sha = {name: digest(value) for name, value in raw.items()}
    operator = obj["operator"]
    auth = validate_operator_authorization(operator)
    require(operator.get("schema_version") == "fullmag.docker-container-recovery-operator-authorization.v2"
            and auth["request_id"] == request_id and auth["source_root"] == control.identity["source_root"]
            and auth["compose_project"] == control.project
            and auth["abrupt_stop_proof"] == root + "abrupt-stop-proof.json"
            and auth["abrupt_stop_proof_sha256"] == sha["abrupt-stop-proof"],
            "Container recovery operator differs from the selected source or proof")
    proof = obj["abrupt-stop-proof"]
    validate_abrupt_stop_proof(proof, auth)
    require(proof.get("docker_engine_id_sha256") == digest(engine_id.encode()),
            "Container recovery proof belongs to another Docker engine")
    request = validate_request(obj["request"])
    _assert_request_matches_abrupt_retained_pins(request, proof)
    manifest, native, att, prepared, absent = (obj[k] for k in (
        "manifest", "authorization", "attestation", "prepared", "absence"))
    ids = [auth["backend_container_id"], auth["frontend_container_id"]]
    validate_runtime_authorization(native)
    require(manifest.get("schema") == "fullmag.docker-container-recovery-manifest.v1"
            and manifest.get("request_id") == request_id and manifest.get("compose_project") == control.project
            and manifest.get("source_root") == auth["source_root"]
            and manifest.get("docker_engine_id_sha256") == digest(engine_id.encode())
            and manifest.get("prior_ready_owner_proof_sha256") == sha["abrupt-stop-proof"]
            and request.get("request_id") == request_id and request.get("docker_manifest_sha256") == sha["manifest"],
            "Container recovery manifest or request differs")
    require(native.get("schema_version") == "fullmag.docker-container-recovery-authorization.v1"
            and native.get("request_id") == request_id and native.get("compose_project") == control.project
            and native.get("source_root") == auth["source_root"]
            and native.get("manifest_sha256") == sha["manifest"]
            and native.get("native_request_sha256") == sha["request"]
            and native.get("attestation_sha256") == sha["attestation"]
            and native.get("operator_authorization_sha256") == sha["operator"]
            and native.get("backend_container_id") == ids[0] and native.get("frontend_container_id") == ids[1]
            and native.get("old_image_id") == auth["old_image_id"]
            and native.get("prior_stop_journal_sha256") == sha["abrupt-stop-proof"]
            and all(native.get(key + "_sha256") == auth[key + "_sha256"] for key in ("config", "owner", "launch"))
            and native.get("native_request_path") == "/opt/fullmag/control/" + root + "request.json"
            and native.get("attestation_path") == "/opt/fullmag/control/" + root + "attestation.json"
            and native.get("manifest_path") == "/opt/fullmag/control/" + root + "manifest.json"
            and att.get("schema_version") == "docker_namespace_teardown_attestation.v1"
            and att.get("result") == "authoritative_teardown"
            and att.get("manifest_sha256") == sha["manifest"]
            and att.get("request_sha256") == sha["request"]
            and att.get("docker_engine_id_sha256") == digest(engine_id.encode()),
            "Container recovery authorization or teardown attestation differs")
    for record, state in ((prepared, "prepared-before-removal"), (absent, "old-containers-absent")):
        require(record.get("schema") == "fullmag.docker-container-recovery-transition.v1"
                and record.get("state") == state and record.get("request_id") == request_id
                and record.get("manifest_sha256") == sha["manifest"]
                and record.get("request_sha256") == sha["request"]
                and record.get("old_container_ids") == ids and record.get("network_name") == network_name,
                "Container recovery transition differs")
    require(prepared.get("old_image_id") == auth["old_image_id"]
            and prepared.get("stop_journal_sha256") == sha["abrupt-stop-proof"]
            and prepared.get("process_receipt_sha256") == auth["process_receipt_sha256"]
            and all(prepared.get(key + "_sha256") == auth[key + "_sha256"] for key in ("config", "owner", "launch"))
            and absent.get("prepared_sha256") == sha["prepared"] and absent.get("network_state") == "empty"
            and original.get("recovery_prepared_sha256") == sha["prepared"]
            and original.get("recovery_manifest_sha256") == sha["manifest"]
            and original.get("recovery_request_sha256") == sha["request"],
            "The historical private network was not proven empty")
    recovery = original.get("container_recovery")
    require(isinstance(recovery, Mapping) and recovery == {
        "schema": "fullmag.container-recovery.v1", "request_id": request_id,
        "authorization_sha256": sha["authorization"], "attestation_sha256": sha["attestation"],
        "manifest_sha256": sha["manifest"], "request_sha256": sha["request"],
        "stop_journal_sha256": sha["abrupt-stop-proof"], "removed_container_ids": ids,
    }, "Failed development does not bind the exact recovery")
    inputs = original.get("inputs")
    require(isinstance(inputs, Mapping) and inputs.get("source_root") == auth["source_root"]
            and inputs.get("image_id") == auth["old_image_id"]
            and inputs.get("container_recovery") == {
                "authorization_sha256": sha["operator"], "old_container_ids": ids,
                "old_image_id": auth["old_image_id"], "prior_ready_owner_proof_sha256": sha["abrupt-stop-proof"],
                "stop_journal_sha256": sha["abrupt-stop-proof"],
            } and original.get("recovery_absence_sha256") == sha["absence"]
            and original.get("compose_project") == control.project and original.get("control_volume") == control.volume
            and original.get("attempt") == failed_attempt and original.get("state") == "outcome-unknown-resources-retained",
            "Failed development inputs or absence pin differ")
    old = auth["development_attempt"]
    require(isinstance(old, str) and re.fullmatch(r"[0-9a-f]{32}", old) and old != failed_attempt
            and sorted(attempts) == sorted([(old, "d"), (failed_attempt, "d")]),
            "Unexpected same-store development attempt inventory")
    oldroot = "development/attempts/" + old + "/"
    oldraw, previous = read(oldroot + "terminal.json")
    require(oldraw == publications["development/current.json"] == publications["development/verified.json"]
            and previous.get("schema") == "fullmag.docker-build-operation.v1"
            and previous.get("phase") == "development" and previous.get("state") == "succeeded"
            and previous.get("attempt") == old and previous.get("compose_project") == control.project
            and previous.get("control_volume") == control.volume
            and previous.get("backend_container") == ids[0] and previous.get("frontend_container") == ids[1]
            and previous.get("state_root") == original.get("state_root")
            and previous.get("inputs", {}).get("source_root") == auth["source_root"]
            and previous.get("inputs", {}).get("image_id") == auth["old_image_id"]
            and previous.get("config_sha256") == auth["compose_config_sha256"],
            "Retained successful development pointer differs")
    _, old_compose = read(oldroot + "compose.json")
    require(digest(canonical(old_compose)) == auth["compose_config_sha256"]
            and old_compose.get("name") == control.project
            and old_compose.get("networks", {}).get("fullmag", {}).get("name") == network_name
            and compose.get("networks", {}).get("fullmag", {}).get("name") == network_name,
            "Retained Compose network identity differs")
    for key, path in RAW_RECORDS.items():
        pin = proof.get("raw_records", {}).get(key, {})
        require(pin.get("path") == path and pin.get("sha256") == auth[key + "_sha256"]
                and retained[path] == auth[key + "_sha256"],
                "Retained runtime owner evidence differs: " + key)
    provenance = _object(publications["backend/runtime-provenance.json"], "Runtime provenance")
    require(provenance.get("schema") == "fullmag.docker-all-image.v1" and provenance.get("state") == "succeeded",
            "Retained runtime provenance is not successful")
    require(len(retained) <= 32, "Recovery history exceeds the retained record bound")
    return {
        "schema": SCHEMA, "request_id": request_id, "failed_attempt": failed_attempt,
        "previous_attempt": old, "network_name": network_name,
        "historical_network_state": "empty", "network_absence_confirmed": True,
        "retained_records": retained,
    }
