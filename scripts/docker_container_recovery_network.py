"""Verify the journaled loss of an empty DEV bridge during a pinned recovery."""
from __future__ import annotations

from collections.abc import Mapping

from docker_build_control import BuildControlError
from docker_dev_network import retained_requested_subnet
import docker_volume_container_recovery as recovery


def pins(args):
    attempt = getattr(args, "recovery_network_failure_attempt", None)
    sha = getattr(args, "recovery_network_failure_sha256", None)
    if attempt is None and sha is None:
        return None
    if not isinstance(attempt, str) or not recovery.ATTEMPT_RE.fullmatch(attempt):
        recovery._fail("Network retry requires an exact failed development attempt")
    return {"attempt": attempt, "terminal_sha256": recovery._require_sha(sha, "network failure terminal")}


def verify(control, authorization, compose, network, absence, absence_raw, current, pin):
    """Only Compose's confirmed removal after the old pair's teardown can qualify."""
    import docker_volume_network_failure_reconcile as journal
    fail = recovery._fail
    if (not recovery._is_abrupt(authorization) or absence.get("network_state") != "empty"
            or current != "absent" or not isinstance(absence_raw, bytes)
            or not retained_requested_subnet(compose)
            or compose["networks"]["fullmag"].get("name") != network):
        fail("Network retry requires a removed, previously empty bridge with a retained subnet")
    attempt = pin["attempt"]
    if not recovery.ATTEMPT_RE.fullmatch(attempt) or attempt == authorization["development_attempt"]:
        fail("Network retry must identify the failed successor")
    root = "development/attempts/" + attempt
    raw = recovery._control_bytes(control, root + "/terminal.json")
    if (recovery._sha256(raw) != pin["terminal_sha256"]
            or recovery._control_bytes(control, root + "/receipt.json") != raw
            or recovery._control_bytes(control, root + "/reconciliation/result.json") != raw):
        fail("Network failure terminal or publication changed")
    result = recovery._parse_json(raw, "network retry terminal")
    record = recovery._require_mapping(result.get("reconciliation"), "network failure reconciliation")
    metadata = recovery._require_mapping(result.get("container_recovery"), "previous recovery metadata")
    absence_sha = recovery._sha256(absence_raw)
    if (result.get("schema") != "fullmag.docker-build-operation.v1" or result.get("phase") != "development"
            or result.get("attempt") != attempt or result.get("state") != "failed-confirmed"
            or result.get("compose_project") != control.project or result.get("control_volume") != control.volume
            or result.get("recovery_absence_sha256") != absence_sha
            or metadata.get("request_id") != authorization["request_id"]
            or record.get("schema") != journal.SCHEMA or record.get("state") != "failed-confirmed"
            or record.get("resource_policy") != "retained"):
        fail("Network failure terminal does not confirm the retained recovery")
    proof_raw = recovery._control_bytes(control, root + "/reconciliation/network-failure-proof.json")
    original_raw = recovery._control_bytes(control, root + "/unknown-receipt.json")
    if (recovery._sha256(proof_raw) != record.get("proof_sha256")
            or recovery._sha256(original_raw) != record.get("original_receipt_sha256")):
        fail("Network failure evidence no longer matches the terminal")
    proof = recovery._parse_json(proof_raw, "network failure proof")
    original = recovery._parse_json(original_raw, "original failed Compose receipt")
    error = original.get("error")
    try:
        journal.validate_pool_failure(error, network, control.project)
    except BuildControlError as cause:
        fail("Unconfirmed Compose network failure: " + str(cause))
    lines = [line.strip() for line in error.splitlines() if line.strip()]
    if lines[:2] != [f"Network {network} Removing", f"Network {network} Removed"]:
        fail("Compose did not confirm removal of the selected empty bridge")
    history = recovery._require_mapping(proof.get("retained_history"), "retained network history")
    records = history.get("retained_records")
    absence_path = recovery.RECOVERY_RELATIVE_ROOT + "/" + authorization["request_id"] + "/absence.json"
    if (proof.get("schema") != journal.SCHEMA or proof.get("state") != "failed-confirmed"
            or proof.get("attempt") != attempt or proof.get("network_name") != network
            or proof.get("engine_id") != recovery._docker_engine_id()
            or proof.get("compose_project") != control.project
            or proof.get("compose_sha256") != record.get("compose_sha256")
            or proof.get("original_receipt_sha256") != record.get("original_receipt_sha256")
            or history.get("schema") != "fullmag.docker-container-recovery-network-failure-history.v1"
            or history.get("request_id") != authorization["request_id"]
            or history.get("failed_attempt") != attempt
            or history.get("previous_attempt") != authorization["development_attempt"]
            or history.get("network_name") != network or history.get("historical_network_state") != "empty"
            or history.get("network_absence_confirmed") is not True
            or not isinstance(records, Mapping) or records.get(absence_path) != absence_sha):
        fail("Network failure proof does not bind this exact recovery and bridge")
