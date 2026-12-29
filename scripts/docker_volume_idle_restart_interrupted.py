"""Confirm a failed DEV idle restart without replaying it or starting a service."""
from __future__ import annotations

import argparse
import json
from pathlib import Path
import subprocess
import time
import uuid

from docker_build_control import BuildControl, BuildControlError, canonical, docker_capture, toolchain_configuration
from docker_volume_reconcile import (
    INTERRUPTED_IDLE_RESTART_SCHEMA as SCHEMA, SHA, TOKEN, claim_script, digest, fingerprint,
    require, write_immutable,
)


def _verified_resume(control, previous, inputs, source):
    """Authenticate the immutable resume chain without promoting the failed development."""
    from docker_volume_offline_reconcile import _control_json, _load_authenticated_development

    require(control is not None, "Failed development requires a verified resume")
    parent = inputs.get("attempt")
    require(isinstance(parent, str) and TOKEN.fullmatch(parent), "Invalid development attempt")
    _, _, image, pins, attempt = _load_authenticated_development(
        control, development_attempt=parent, selected=Path(source), identity=control.identity,
        config_sha256=inputs.get("config_sha256"),
    )
    require(attempt is not None and image == inputs.get("image_id")
            and pins["development/attempts/" + parent + "/terminal.json"] == digest(canonical(previous) + b"\n"),
            "Restart development or image differs from verified resume")
    resume, raw = _control_json(control, "resume/attempts/" + attempt + "/terminal.json")
    require(digest(raw) == pins["resume/verified.json"], "Resume changed during restart validation")
    return resume, pins["resume/verified.json"]


def validate_restart(receipt, previous, drain, *, token, project, volume, source, control=None):
    inputs = receipt.get("inputs", {})
    require(receipt.get("schema") == "fullmag.docker-build-operation.v1"
            and receipt.get("phase") == "iteration"
            and receipt.get("state") == "restarting-idle-backend"
            and receipt.get("attempt") == token
            and receipt.get("compose_project") == project
            and receipt.get("control_volume") == volume
            and receipt.get("helper_container") == "fullmag-control-" + token
            and not receipt.get("saved_authoring_restore_required")
            and not receipt.get("api_quiescence_intent_sha256")
            and inputs.get("source_root") == source,
            "Only a pinned, ordinary idle restart can be closed")
    resume_sha = None
    baseline = previous
    if previous.get("state") == "failed-confirmed":
        baseline, resume_sha = _verified_resume(control, previous, inputs, source)
    require(baseline.get("state") == "succeeded"
            and previous.get("attempt") == inputs.get("attempt")
            and previous.get("compose_project") == project
            and previous.get("control_volume") == volume
            and baseline.get("config_sha256") == inputs.get("config_sha256")
            and previous.get("state_root") == receipt.get("state_root")
            and previous.get("ledger_profile") == "group-ledger-v1",
            "Original successful Linux development receipt differs")
    for service in ("backend", "frontend"):
        identifier = receipt.get(service + "_container", "")
        started = receipt.get(service + "_started_at")
        original_start = previous.get(service + "_started_at")
        verified_start = baseline.get(service + "_started_at")
        require(SHA.fullmatch(identifier) and previous.get(service + "_container") == identifier
                and baseline.get(service + "_container") == identifier
                and isinstance(started, str) and isinstance(original_start, str)
                and isinstance(verified_start, str) and started > verified_start >= original_start,
                "Both restarted service incarnations must be durably pinned")
    process = drain.get("process_receipt", {})
    # The native runtime writes sorted compact JSON with ASCII escapes and a trailing newline.
    process_raw = (json.dumps(process, sort_keys=True, separators=(",", ":")) + "\n").encode()
    require(drain.get("schema") == "fullmag.docker-idle-restart-drain.v1"
            and drain.get("backend_container_id") == receipt["backend_container"]
            and drain.get("process_receipt_sha256") == digest(process_raw)
            and process.get("schema") == "fullmag.docker-process-tree.v1"
            and process.get("state") == "drained" and process.get("api_exit_code") in (0, -15)
            and process.get("terminal_service_owner", {}).get("state") == "drained",
            "Original graceful native drain proof is incomplete")
    return resume_sha


def validate_stopped_drain(receipt, previous, verified, actual, preflight, process, *, token, project, volume, source):
    """Classify a withheld restart. An OOM flag cannot establish which process died."""
    from datetime import datetime

    def instant(stamp):
        try:
            value = datetime.fromisoformat(stamp.replace("Z", "+00:00"))
            require(value.tzinfo is not None, "A UTC offset is required")
            return value.timestamp()
        except (AttributeError, TypeError, ValueError) as error:
            raise BuildControlError("Invalid stopped service timestamp") from error

    inputs = receipt["inputs"]
    require(receipt.get("state") == "outcome-unknown-resources-retained"
            and receipt.get("error") == "Backend termination is not confirmed graceful; restart withheld"
            and receipt.get("attempt") == token and receipt.get("helper_container") == "fullmag-control-" + token
            and not any(receipt.get(k) for k in ("saved_authoring_restore_required", "api_quiescence_intent_sha256",
                                                "accepted_then_cancelled_proof_sha256", "backend_build_receipt_sha256"))
            and inputs.get("source_root") == source and inputs.get("attempt") == previous.get("attempt")
            and previous.get("ledger_profile") == "group-ledger-v1"
            and previous.get("state") == verified.get("state") == "succeeded"
            and previous.get("config_sha256") == inputs.get("config_sha256") == verified.get("config_sha256")
            and all(inputs.get(k) == verified["inputs"].get(k) for k in
                    ("attempt", "config_sha256", "source_root", "image_id"))
            and verified.get("attempt") != token and verified["finished_at"] <= receipt["started_at"],
            "Not a withheld restart of the last verified iteration")
    for record, phase in ((previous, "development"), (verified, "iteration"), (receipt, "iteration")):
        require(record.get("schema") == "fullmag.docker-build-operation.v1" and record.get("phase") == phase
                and record.get("compose_project") == project and record.get("control_volume") == volume
                and all(record.get(k) and record[k] == receipt.get(k) for k in
                        ("state_root", "backend_volumes", "frontend_volume", "backend_container", "frontend_container")),
                "Different development, volume or service identity")
    for service in ("backend", "frontend"):
        row = actual[service]
        state = row["State"]
        require(row["Id"] == receipt[service + "_container"] and row["Image"] == inputs["image_id"]
                and state["StartedAt"] == receipt[service + "_started_at"] == verified[service + "_started_at"]
                and state.get("Status") == "exited" and state.get("Pid") == 0
                and state.get("ExitCode") == 0 and state.get("Error") == ""
                and state.get("OOMKilled") is (service == "backend")
                and all(state.get(k) is False for k in ("Running", "Paused", "Dead", "Restarting")),
                "Stopped service identity or exit status changed: " + service)
    owner = process.get("terminal_service_owner", {})
    children = owner.get("children", [])
    require(process.get("schema") == "fullmag.docker-process-tree.v1"
            and process.get("state") == owner.get("state") == "drained" and process.get("api_exit_code") in (0, -15)
            and owner.get("build_commit") and owner["build_commit"] == verified.get("source_commit")
            and owner.get("build_snapshot") and owner["build_snapshot"] == verified.get("source_snapshot_sha256")
            and len(children) == 2 and {c["role"] for c in children} == {"compute", "preparation"}
            and all(c["status"] == "exited_success" for c in children)
            and receipt["started_at"] <= instant(actual["frontend"]["State"]["FinishedAt"])
            <= instant(owner["heartbeat_at"]) <= instant(actual["backend"]["State"]["FinishedAt"])
            <= receipt["finished_at"], "Incomplete, stale or mismatched native drain")
    run = preflight.get("run", {})
    require(digest(canonical(preflight)) == receipt.get("terminal_session_preflight_sha256")
            and preflight.get("schema") == "fullmag.docker-terminal-session-drain-preflight.v1"
            and preflight.get("api_instance_id") and preflight["api_instance_id"] == process.get("api_instance_id")
            and preflight.get("session_id") and preflight["session_id"] == run.get("session_id")
            and run.get("run_id") and run.get("status") in ("completed", "failed", "cancelled")
            and preflight.get("compute_queue", {}).get("items") == []
            and preflight.get("runtime_service", {}).get("state") == "ready",
            "Terminal session preflight does not match the drained API")


def stopped_evidence(control, root, receipt, previous, document_raw, actual, verified_raw, drain_sha, token, selected):
    from docker_volume_stop_unadmitted import _read_terminal_process_receipt

    verified = json.loads(verified_raw)
    require(TOKEN.fullmatch(verified["attempt"]), "Invalid verified iteration identity")
    prior = "iteration/attempts/" + verified["attempt"]
    require(control.read_bytes(prior + "/terminal.json") == verified_raw
            and control.read_bytes(prior + "/compose.json") == document_raw
            and digest(control.read_bytes(prior + "/backend-build-receipt.json")) == verified["backend_build_receipt_sha256"],
            "Previous verified package changed")
    require(control.read_bytes(root + "/backend-drain.json", optional=True) is None
            and control.read_bytes(root + "/build.log") == b"", "Restart already progressed beyond backend stop")
    process_raw, process = _read_terminal_process_receipt(actual["backend"], control)
    require(digest(process_raw) == drain_sha, "Authenticated terminal process digest differs")
    preflight = control.read_bytes(root + "/terminal-session-preflight.json")
    validate_stopped_drain(receipt, previous, verified, actual, json.loads(preflight), process,
                           token=token, project=control.project, volume=control.volume,
                           source=str(selected))
    return {"process_sha256": drain_sha, "preflight_sha256": digest(preflight),
            "exit_states_sha256": digest(canonical({k: row["State"] for k, row in actual.items()})),
            "backend_oom_killed": True, "backend_exit_code": 0, "native_state": "drained"}


def prepare_stopped_failure(original, proof):
    # Keep the original finish time so a crash between atomic publications is replayable.
    return canonical({**json.loads(original), "state": "failed-confirmed",
                      "reconciliation": {**proof, "plan_sha256": digest(canonical(proof)),
                                         "restart_replayed": False}}) + b"\n"


def validate_stop_journal(receipt, pointer, original, result, proof, journal):
    require(digest(original) == proof["receipt_sha256"] and
            ((receipt == original and digest(pointer) == proof["verified_sha256"]) or
             (receipt == journal == result and (pointer == result or digest(pointer) == proof["verified_sha256"]))),
            "Stopped restart has a different current publication or partial failure journal")


def diagnostic_binding(control, root, receipt, process_sha):
    """Pin the partial _finish publication. This cannot qualify a runtime."""
    require(isinstance(process_sha, str) and SHA.fullmatch(process_sha),
            "A diagnostic restart needs an exact process receipt digest")
    raw = control.read_bytes(root + "/process-failure.json")
    require(digest(raw) == process_sha, "Restart process failure changed")
    process = json.loads(raw)
    failure = control.read_bytes(root + "/readiness-failure.json")
    require(isinstance(process, dict) and process.get("state") == "failed_outcome_retained"
            and process.get("api_diagnostic_only") is True and isinstance(process.get("error"), str)
            and process["error"] and json.loads(failure) == {
                "backend_container_id": receipt["backend_container"],
                "backend_started_at": receipt["backend_started_at"],
                "error": "Runtime admission failed; services retained: " + process["error"],
            }, "Restart failure is not bound to this diagnostic backend")
    return {"process_sha256": process_sha, "failure_sha256": digest(failure),
            **{name: digest(control.read_bytes(root + "/" + name)) for name in
               ("backend-build-receipt.json", "provenance.json", "handoff-log.json")}}


def observe(control, selected, layout, token, receipt_sha, *, observer=None,
            diagnostic_process_sha256=None, stopped_drain_sha256=None):
    import docker_volume_dev as dev
    import fullmag_storage as storage

    root = f"iteration/attempts/{token}"
    current = raw = control.read_bytes(root + "/receipt.json")
    if stopped_drain_sha256 is not None and digest(raw) != receipt_sha:
        raw = control.read_bytes(root + "/unknown-receipt.json")
    require(digest(raw) == receipt_sha, "Interrupted restart receipt CAS differs")
    require(control.read_bytes("active") == (token + "\n").encode(), "Different operation owns the active marker")
    require(control.read_bytes(root + "/terminal.json", optional=True) is None, "Restart is already terminal")
    receipt = json.loads(raw)
    parent = receipt.get("inputs", {}).get("attempt", "")
    require(TOKEN.fullmatch(parent), "Original development UUID is missing")
    parent_root = f"development/attempts/{parent}"
    previous_raw = control.read_bytes(parent_root + "/terminal.json")
    stopped = stopped_drain_sha256 is not None
    if stopped:
        require(diagnostic_process_sha256 is None and SHA.fullmatch(stopped_drain_sha256)
                and receipt.get("inputs", {}).get("source_root") == str(selected)
                and receipt.get("attempt") == token and receipt.get("helper_container") == "fullmag-control-" + token
                and receipt.get("compose_project") == control.project and receipt.get("control_volume") == control.volume
                and receipt.get("phase") == "iteration" and receipt.get("state") == "outcome-unknown-resources-retained"
                and all(SHA.fullmatch(receipt.get(k + "_container", "")) for k in ("backend", "frontend")),
                "Stopped restart requires exact source, service and drain pins")
        resume_sha = None
    else:
        drain_raw = control.read_bytes(root + "/backend-drain.json")
        resume_sha = validate_restart(receipt, json.loads(previous_raw), json.loads(drain_raw), token=token,
                                      project=control.project, volume=control.volume, source=str(selected), control=control)
    document_raw = control.read_bytes(root + "/compose.json")
    document = json.loads(document_raw)
    require(document.get("name") == control.project and set(document.get("services", {})) == {"backend", "frontend"}
            and digest(canonical(document)) == receipt["inputs"]["config_sha256"],
            "Restart Compose identity differs")
    require(not any(name.startswith("FULLMAG_STARTUP_") for name in document["services"]["backend"]["environment"]),
            "Automatic script startup is outside idle restart recovery")
    state = storage.validate_path(Path(receipt["state_root"]), layout["runtime_root"], "retained restart state")
    certificate = dev._retained_certificate(state, document)
    require(certificate.get("storage_profile") == "linux-native-v1"
            and certificate.get("restart_verified") is True, "Retained Linux storage has not passed admission")
    diagnostic = None
    if diagnostic_process_sha256 is not None:
        diagnostic = diagnostic_binding(control, root, receipt, diagnostic_process_sha256)
    else:
        require(control.read_bytes(root + "/handoff-log.json", optional=True) is None,
                "Restart finalization has already started publishing evidence")
        require(control.read_bytes(root + "/backend-build-receipt.json", optional=True) is None,
                "Restart has already published a backend build receipt")

    helper = control._inspect_operation_helper({"receipt": receipt})
    log = docker_capture("logs", "--tail", "3", helper, timeout=10).stdout
    require(log.splitlines() == [b"READY", b"LOGGED"], "Original launcher has not closed the operation log")
    ids = {service: receipt[service + "_container"] for service in ("backend", "frontend")}
    group = docker_capture("ps", "-a", "--no-trunc", "--filter",
                           "label=com.docker.compose.project=" + control.project,
                           "--format", "{{.ID}}", timeout=10).stdout.decode().splitlines()
    expected = {*ids.values(), helper}
    if observer is not None:
        expected.add(observer)
    require(len(group) == len(expected) and set(group) == expected, "Additional DEV operation or container found")
    if stopped:
        consumers = docker_capture("ps", "-a", "--no-trunc", "--filter", "volume=" + control.volume,
                                   "--format", "{{.ID}}", timeout=10).stdout.decode().splitlines()
        require(len(expected) == len(consumers) and set(consumers) == expected, "Unexpected private volume consumer")
    actual = {}
    for service, identifier in ids.items():
        row, = json.loads(docker_capture("inspect", identifier, timeout=10).stdout)
        image = document["services"][service]["image"]
        image_row, = json.loads(docker_capture("image", "inspect", image, timeout=10).stdout)
        if stopped:
            require(row.get("Image") == image, "Stopped service image differs")
            dev._validate_retained_service(document, row, service, image_row["Config"],
                                           expected_started_at=receipt[service + "_started_at"])
            actual[service] = row
            continue
        ready = dev._service_readiness_satisfied(
            document, row, service, image_row["Config"], expected_image=image,
            expected_started_at=receipt[service + "_started_at"], headless=False,
        )
        if diagnostic and service == "backend":
            from docker_volume_stop_diagnostic import _probe_backend, _probe_evidence
            require(not ready and row["State"].get("Health", {}).get("Status") == "unhealthy",
                    "Expected the exact unhealthy diagnostic backend")
            evidence = _probe_evidence(control, parent_root, _probe_backend(identifier))
            require(evidence["process_receipt_sha256"] == diagnostic_process_sha256,
                    "Live diagnostic API differs from restart failure")
        else:
            require(ready, "Restarted service is not ready")
        actual[service] = row
    dev._assert_private_restart_network(actual, ids, control.project)
    verified = control.read_bytes("iteration/verified.json", optional=True)
    if stopped:
        require(verified is not None, "A previously verified iteration is required")
        evidence = stopped_evidence(control, root, receipt, json.loads(previous_raw), document_raw, actual,
                                    verified, stopped_drain_sha256, token, selected)
    proof = {
        "schema": SCHEMA, "attempt": token, "receipt_sha256": receipt_sha, "helper_id": helper,
        **({"diagnostic": diagnostic} if diagnostic else {}),
        "compose_sha256": digest(document_raw), "development_terminal_sha256": digest(previous_raw),
        **({"verified_resume_sha256": resume_sha} if resume_sha else {}),
        **({"stopped_before_restart": evidence} if stopped else {"previous_native_drain_sha256": digest(drain_raw)}),
        "verified_sha256": None if verified is None else digest(verified),
        "containers": {name: {"id": entry["Id"], "started_at": entry["State"]["StartedAt"],
                              "fingerprint": fingerprint(entry)} for name, entry in actual.items()},
    }

    if stopped:
        result = prepare_stopped_failure(raw, proof)
        journal = None if current == raw else control.read_bytes(root + "/reconciliation/" + digest(result) + "/result.json")
        validate_stop_journal(current, control.read_bytes("iteration/current.json"), raw, result, proof, journal)
    return raw, receipt, proof


def reconcile(args):
    from docker_dev import _compose_identity, _select_source

    require(TOKEN.fullmatch(args.attempt) and SHA.fullmatch(args.receipt_sha256), "Invalid restart pins")
    selected, layout = _select_source(args.source_root, args.source_root)
    identity = _compose_identity(layout)
    config = toolchain_configuration(selected, identity)
    control = BuildControl(identity, config["services"]["fem-gpu-toolchain"]["build"]["args"]["FULLMAG_CUDA_BASE_IMAGE"])
    args_tuple = control, selected, layout, args.attempt, args.receipt_sha256
    options = {"diagnostic_process_sha256": getattr(args, "diagnostic_process_sha256", None),
               "stopped_drain_sha256": getattr(args, "stopped_drain_sha256", None)}
    original, receipt, proof = observe(*args_tuple, **options)
    plan_sha = digest(canonical(proof))
    if not args.apply:
        print(json.dumps({"state": "validated-only", "plan_sha256": plan_sha, **proof}, indent=2))
        return
    require(args.expected_plan_sha256 == plan_sha, "Interrupted restart recovery plan CAS differs")
    root = "iteration/attempts/" + args.attempt
    request = {"schema": SCHEMA, "attempt": args.attempt, "unknown_receipt_sha256": args.receipt_sha256}
    claim_sha = args.receipt_sha256
    result = None
    if "stopped_before_restart" in proof:
        result = prepare_stopped_failure(original, proof)
        claim_sha = digest(control.read_bytes(root + "/receipt.json"))
        require(claim_sha in (args.receipt_sha256, digest(result)), "Restart publication changed before claim")
    script = claim_script(control, root, request, claim_sha, publish_verified=False)
    name = "fullmag-idle-restart-observer-" + uuid.uuid4().hex
    claim = subprocess.Popen(control.helper_args(script, name=name), stdin=subprocess.PIPE,
                             stdout=subprocess.PIPE, stderr=subprocess.STDOUT)
    try:
        require(control._line(claim, timeout=30) == "READY", "Restart recovery observer lock was not admitted")
        observer, = json.loads(docker_capture("inspect", name, timeout=10).stdout)
        require(observe(*args_tuple, observer=observer["Id"], **options)[2] == proof, "Restart proof changed under the observer lock")
        write_immutable(control, root + "/unknown-receipt.json", original)
        if result is None:
            failed = {**receipt, "state": "failed-confirmed", "finished_at": time.time(),
                      "error": "Idle restart finalization interrupted after the fixed services started",
                      "reconciliation": {**proof, "plan_sha256": plan_sha, "restart_replayed": False}}
            result = canonical(failed) + b"\n"
        journal = root + "/reconciliation/" + digest(result)
        write_immutable(control, journal + "/result.json", result)
        claim.stdin.write(b"BEGIN\nCOMMIT " + digest(result).encode() + b"\n")
        claim.stdin.flush()
        require(control._line(claim, timeout=30) == "OBSERVING", "Observer BEGIN outcome is unknown")
        require(control._line(claim, timeout=30) == "COMMITTED", "Observer terminal publication outcome is unknown")
    finally:
        claim.stdin.close()
    require(claim.wait(timeout=30) == 0, "Restart observer did not terminate cleanly")
    require(control.read_bytes(root + "/terminal.json") == result, "Restart terminal differs from the journal")
    for _ in range(30):
        if control.read_bytes("active", optional=True) is None:
            break
        time.sleep(0.25)
    else:
        raise BuildControlError("Terminal published but original helper has not released the operation marker")
    verified = control.read_bytes("iteration/verified.json", optional=True)
    require((None if verified is None else digest(verified)) == proof["verified_sha256"],
            "Last verified iteration changed during failure-only reconciliation")
    print(json.dumps({"state": "failed-confirmed", "attempt": args.attempt, "plan_sha256": plan_sha,
                      "released": True, "restart_replayed": False}))


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--source-root", type=Path, required=True)
    parser.add_argument("--attempt", required=True)
    parser.add_argument("--receipt-sha256", required=True)
    parser.add_argument("--diagnostic-process-sha256",
                        help="Pin a fenced diagnostic API after partial publication. Never marks it ready.")
    parser.add_argument("--stopped-drain-sha256",
                        help="Pin the authenticated drain when a zero-exit OOM flag withheld the restart.")
    parser.add_argument("--apply", action="store_true")
    parser.add_argument("--expected-plan-sha256")
    try:
        reconcile(parser.parse_args())
    except (BuildControlError, ValueError, OSError) as error:
        parser.exit(1, f"idle-restart-reconcile: {error}\n")


if __name__ == "__main__":
    main()
