"""Confirm an ambiguous scheduler stop under the lease that issued its durable intent."""
from __future__ import annotations

from copy import copy
from datetime import datetime, timezone
from functools import partial
from pathlib import Path
import math
import re

import docker_volume_empty_api_abort as lifecycle
import docker_volume_scheduler_timeout_probe as probe
import docker_volume_scheduler_timeout_stop as scheduler
from docker_build_control import canonical, docker_capture
from docker_volume_activation_reconcile import _validate_helper_logged, _wait_for_helper_exit
from docker_volume_offline_reconcile import _control_raw
from docker_volume_stop_diagnostic import _publish_helper_reconciliation, _read_from_original_helper
from docker_volume_unclaimed_cancellation import _project_container_ids, _volume_consumer_ids

PROFILE = lifecycle.StopProfile.SCHEDULER_TIMEOUT
PROOF_NAME = "startup-stop-reconciliation-proof.json"
ROLES = ("backend", "frontend")
TIME = re.compile(r"[0-9]{4}-[0-9]{2}-[0-9]{2}T[0-9]{2}:[0-9]{2}:[0-9]{2}(?:\.[0-9]{1,9})?Z")
require = scheduler.require


def _raw(value):
    return canonical(value) + b"\n"


def _original(control, root, receipt_raw, plan, scope, token, helper, digest):
    receipt = lifecycle.decode(receipt_raw)
    require(root == f"{PROFILE.phase}/attempts/{token}" and isinstance(token, str) and lifecycle.TOKEN.fullmatch(token)
            and isinstance(helper, str) and lifecycle.SHA.fullmatch(helper), "invalid original attempt/helper")
    inputs = receipt.get("inputs")
    require(receipt.get("schema") == "fullmag.docker-build-operation.v1" and receipt.get("phase") == PROFILE.phase
            and receipt.get("state") in ("stopping-exact-services", "outcome-unknown-resources-retained", "succeeded")
            and receipt.get("attempt") == token and receipt.get("helper_container") == "fullmag-control-" + token
            and receipt.get("helper_container_id") == helper and receipt.get("compose_project") == control.project
            and receipt.get("control_volume") == control.volume and receipt.get("control_namespace", "") == control.namespace
            and receipt.get("namespace_registry_sha256") == control.namespace_registry_sha256
            and isinstance(inputs, dict) and inputs.get("attempt") == scope["development_attempt"]
            and inputs.get("config_sha256") == receipt.get("config_sha256") == scope["config_sha256"]
            and inputs.get("source_root") == scope["source_root"] and inputs.get("scheduler_timeout") is True
            and inputs.get("preview_only") is False
            and not set(inputs).difference({"source_root", "attempt", "config_sha256", "scheduler_timeout",
                                            "preview_only", "console_session_id"}),
            "retained receipt is not the selected scheduler stop apply")
    body = {key: value for key, value in plan.items() if key != "plan_sha256"}
    require(plan.get("schema") == PROFILE.plan_schema and plan.get("scope") == scope
            and lifecycle.sha(canonical(body)) == plan.get("plan_sha256") == receipt.get("plan_sha256") == digest
            and isinstance(plan.get("image_id"), str) and re.fullmatch("sha256:[0-9a-f]{64}", plan["image_id"])
            and plan["image_id"] == receipt.get("image_id") and isinstance(plan.get("guest"), dict)
            and plan["guest"].get("process_sha256") == receipt.get("process_receipt_sha256")
            and plan.get("process_failure_sha256") == receipt.get("process_receipt_sha256"),
            "original plan, source or development digest differs")
    rows = plan.get("services")
    require(isinstance(rows, dict) and set(rows) == set(ROLES)
            and all(isinstance(row, dict) and isinstance(row.get("Id"), str) and lifecycle.SHA.fullmatch(row["Id"])
                    and row.get("Image") == plan["image_id"] for row in rows.values()),
            "original service/image bindings differ")
    ids = {role: rows[role]["Id"] for role in ROLES}
    require(len({*ids.values(), helper}) == 3, "service and helper identities coincide")
    intent = scheduler.stop_intent(scope, token, helper, digest, plan["image_id"], ids)
    intent_raw = lifecycle._read(control, root + "/stop-intent.json")
    require(intent_raw == _raw(intent) and lifecycle.sha(intent_raw) == receipt.get("stop_intent_sha256"),
            "durable stop intent or its receipt digest differs")
    return receipt, ids


def _stopped_services(plan, actual):
    require(isinstance(actual, dict) and set(actual) == set(ROLES), "both stopped services are required")
    result = {}
    for role, row in actual.items():
        require(isinstance(row, dict) and isinstance(row.get("State"), dict), "invalid stopped service record")
        state = row["State"]
        pin = lifecycle.service_pin(row)
        finished = state.get("FinishedAt")
        require(pin == plan["services"][role] and type(row.get("RestartCount")) is int and row["RestartCount"] == 0
                and state.get("Status") == "exited" and state.get("Running") is False
                and type(state.get("Pid")) is int and state["Pid"] == 0
                and type(state.get("ExitCode")) is int and state["ExitCode"] == (1 if role == "backend" else 0)
                and all(state.get(key) is False for key in ("OOMKilled", "Paused", "Dead", "Restarting"))
                and state.get("Error") == "" and isinstance(finished, str) and TIME.fullmatch(finished)
                and not finished.startswith("0001-"), "original " + role + " stop and exit are not confirmed")
        result[role] = {"id": pin["Id"], "service_pin_sha256": lifecycle.sha(canonical(pin)),
                        "started_at": pin["StartedAt"], "finished_at": finished, "exit_code": state["ExitCode"]}
    return result


def _proof(control, root, receipt, receipt_raw, plan, actual):
    services = _stopped_services(plan, actual)
    initial_writer = "initial_sample_writer_resume" in plan["scope"]
    after = PROFILE.observe(control, actual["backend"], stopped=True, initial_writer=initial_writer)
    PROFILE.verify_transition(plan["guest"], after, plan["image_id"], initial_writer=initial_writer)
    after_digest = lifecycle.sha(_raw(after))
    partial_after = lifecycle._read(control, root + "/after.json", optional=True)
    partial_services = lifecycle._read(control, root + "/stopped-services.json", optional=True)
    if receipt["state"] == "succeeded":
        # BuildControl can lose its client after persisting success but before publishing the terminal.
        # Only the two original, byte-for-byte sidecars authorize finishing that publication.
        finished = receipt.get("finished_at")
        require(receipt_raw == _raw(receipt) and receipt.get("error") is None
                and receipt.get("stop_applied") is True and receipt.get("scheduler_timeout_stopped") is True
                and receipt.get("owner_state") == PROFILE.owner_state and receipt.get("process_outcome") == "shutdown_unknown"
                and receipt.get("data_deleted") is False and receipt.get("solve_replayed") is False
                and not {"reconciled_without_signal", "original_receipt_sha256", "reconciliation_proof_sha256"}.intersection(receipt)
                and type(finished) in (float, int) and math.isfinite(finished) and finished > 0
                and isinstance(receipt.get("filesystem_after"), dict),
                "retained successful receipt lacks ordinary completed apply evidence")
        require(partial_after is not None and partial_services is not None
                and lifecycle.sha(partial_after) == receipt.get("after_sha256")
                and lifecycle.sha(partial_services) == receipt.get("stopped_services_sha256"),
                "ordinary success requires both original sidecars and their exact byte digests")
    require(partial_after is None or lifecycle.sha(partial_after) == after_digest,
            "original partial cold proof differs")
    require(partial_services is None or _stopped_services(plan, lifecycle.decode(partial_services)) == services,
            "original partial service evidence differs")
    return {"schema": "fullmag.scheduler-timeout-stop-confirmation.v1", "signals_sent": 0,
            "original_receipt_sha256": lifecycle.sha(receipt_raw), "plan_sha256": plan["plan_sha256"],
            "stop_intent_sha256": receipt["stop_intent_sha256"], "helper_container_id": receipt["helper_container_id"],
            "after_sha256": after_digest, "services": services}


def _terminal(receipt, proof):
    if receipt["state"] == "succeeded":
        return receipt
    # Docker's FinishedAt remains available even when the client died before writing an exception receipt.
    # Preserve the precision of both daemon timestamps in the proof. Derive a stable terminal on retries.
    stamp = max(row["finished_at"] for row in proof["services"].values())
    try:
        finished = datetime.strptime(stamp[:19], "%Y-%m-%dT%H:%M:%S").replace(tzinfo=timezone.utc)
    except ValueError:
        require(False, "invalid Docker FinishedAt")
    return {**receipt, "state": "succeeded", "error": None, "original_error": receipt.get("error"),
            "finished_at": finished.timestamp(), "reconciled_without_signal": True,
            "original_receipt_sha256": proof["original_receipt_sha256"],
            "reconciliation_proof_sha256": lifecycle.sha(_raw(proof)), "scheduler_timeout_stopped": True,
            "stop_applied": True, "owner_state": PROFILE.owner_state, "process_outcome": "shutdown_unknown",
            "data_deleted": False, "solve_replayed": False}


def validate_confirmed_archive(control, root, receipt_raw, stop, plan, actual):
    """Use the immutable confirmation and an independent cold observation for the selected archive."""
    receipt, _ = _original(control, root, receipt_raw, plan, plan["scope"], stop["attempt"],
                           stop["helper_container_id"], stop["plan_sha256"])
    proof = _proof(control, root, receipt, receipt_raw, plan, actual)
    require(lifecycle._read(control, root + "/" + PROOF_NAME) == _raw(proof) and stop == _terminal(receipt, proof),
            "reconciliation proof, original receipt, terminal, or cold observation changed")


def _inspect_services(ids):
    rows = lifecycle.decode_inspect(docker_capture("inspect", ids["backend"], ids["frontend"], timeout=60).stdout)
    require(set(rows) == set(ids.values()), "stopped service IDs changed")
    return {role: rows[cid] for role, cid in ids.items()}


def _result(token, plan, ids, terminal_raw):
    return {"state": "stopped-confirmed", "stop_applied": True, "stop_attempt": token,
            "stop_terminal_sha256": lifecycle.sha(terminal_raw), "plan_sha256": plan["plan_sha256"],
            "backend_container_id": ids["backend"], "frontend_container_id": ids["frontend"],
            "native_owner": PROFILE.owner_state, "process_outcome": "shutdown_unknown", "signals_sent": 0}


def _published_result(control, args, selected, root):
    """Observe a terminal after the original helper released its lease. Every helper mount is read-only."""
    token = args.confirm_stopped
    terminal_raw = lifecycle._read(control, root + "/terminal.json", optional=True)
    require(terminal_raw is not None, "no original stop terminal or retained lease")
    plan = lifecycle.decode(lifecycle._read(control, root + "/plan.json"))
    body = {key: value for key, value in plan.items() if key != "plan_sha256"}
    require(plan.get("schema") == PROFILE.plan_schema and plan.get("scope") == lifecycle._scope(control, args, selected)
            and lifecycle.sha(canonical(body)) == plan.get("plan_sha256") == args.expected_plan_sha256,
            "published stop plan, source or preview digest differs")
    rows = plan.get("services")
    require(isinstance(rows, dict) and set(rows) == set(ROLES)
            and all(isinstance(row, dict) and isinstance(row.get("Id"), str) and lifecycle.SHA.fullmatch(row["Id"])
                    for row in rows.values()), "published plan does not identify both services")
    ids = {role: row["Id"] for role, row in rows.items()}
    require(len(set(ids.values())) == 2, "published service identities coincide")

    def only_stopped_group():
        require(_project_container_ids(control.project) == set(ids.values())
                and _volume_consumer_ids(control.volume) == set(ids.values())
                and all(lifecycle._read(control, key, optional=True) is None for key in
                        ("activation/active", "activation/unresolved.json", "active")),
                "another consumer, control lease or activation exists")

    only_stopped_group()
    actual = _inspect_services(ids)
    stopped = _stopped_services(plan, actual)
    lifecycle.validate_fresh(control, args, selected, actual, (token, lifecycle.sha(terminal_raw)))
    require(_stopped_services(plan, _inspect_services(ids)) == stopped
            and lifecycle._read(control, root + "/terminal.json") == terminal_raw, "published stop changed during observation")
    only_stopped_group()
    return _result(token, plan, ids, terminal_raw)


def confirm_stopped(control, args, selected):
    token = args.confirm_stopped
    require(isinstance(token, str) and lifecycle.TOKEN.fullmatch(token), "invalid stop confirmation attempt")
    root = f"{PROFILE.phase}/attempts/{token}"
    observer = copy(control)
    observer.read_bytes = partial(_control_raw, control)
    active = lifecycle._read(observer, "active", optional=True)
    if active is None:
        return _published_result(observer, args, selected, root)
    require(active == (token + "\n").encode(), "another operation holds the control lease")
    seed = {"receipt": {"attempt": token, "phase": PROFILE.phase, "helper_container": "fullmag-control-" + token}, "root": root}
    helper = control._inspect_operation_helper(seed)
    _validate_helper_logged(helper)
    # All control reads, including the original development's records, use the same authenticated lease holder.
    held = copy(control)
    held.read_bytes = partial(_read_from_original_helper, control, helper)
    receipt_raw = lifecycle._read(held, root + "/receipt.json")
    plan_raw = lifecycle._read(held, root + "/plan.json")
    plan = lifecycle.decode(plan_raw)
    scope = lifecycle._scope(control, args, selected)
    receipt, ids = _original(held, root, receipt_raw, plan, scope, token, helper, args.expected_plan_sha256)
    require(plan.get("probe_sha256") == lifecycle.sha(Path(probe.__file__).read_bytes())
            and plan.get("controller_sha256") == lifecycle.sha(Path(lifecycle.__file__).read_bytes())
            and plan.get("development_validator_sha256") == lifecycle.sha(Path(scheduler.__file__).read_bytes()),
            "original probe/controller code differs")

    def lease():
        require(control._inspect_operation_helper({"receipt": receipt, "root": root}, expected_id=helper) == helper
                and lifecycle._read(held, "active") == (token + "\n").encode()
                and lifecycle._read(held, root + "/receipt.json") == receipt_raw
                and lifecycle._read(held, root + "/plan.json") == plan_raw
                and lifecycle.sha(lifecycle._read(held, root + "/stop-intent.json")) == receipt["stop_intent_sha256"],
                "original helper, lease, receipt, plan, or intent changed")
        expected = {*ids.values(), helper}
        require(_project_container_ids(control.project) == expected and _volume_consumer_ids(control.volume) == expected
                and all(lifecycle._read(held, path, optional=True) is None for path in
                        ("activation/active", "activation/unresolved.json")), "another consumer or activation exists")

    def observe():
        lease()
        _, _, records = lifecycle._development(held, args, selected)
        require(all(plan.get(key) == value for key, value in records.items()), "original development records changed")
        return _proof(held, root, receipt, receipt_raw, plan, _inspect_services(ids))

    proof = observe()
    require(observe() == proof, "cold evidence changed between observations")
    lease()
    proof_raw = _raw(proof)
    terminal_raw = _raw(_terminal(receipt, proof))
    previous_proof = lifecycle._read(held, root + "/" + PROOF_NAME, optional=True)
    require(previous_proof is None or previous_proof == proof_raw, "existing confirmation proof differs")
    existing = lifecycle._read(held, root + "/terminal.json", optional=True)
    if existing is None:
        _publish_helper_reconciliation(control, helper, root=root, active_sha256=lifecycle.sha((token + "\n").encode()),
            receipt_sha256=lifecycle.sha(receipt_raw), proof_raw=proof_raw, terminal_raw=terminal_raw, proof_name=PROOF_NAME)
    else:
        require(existing == terminal_raw and (receipt["state"] == "succeeded" or previous_proof == proof_raw),
                "previous terminal or confirmation differs")
    _wait_for_helper_exit(helper)
    return _result(token, plan, ids, terminal_raw)
