"""Reconcile a first DEV build whose launcher timed out before Linux storage admission.

The explicit NVML prestart path handles headless GPU containers that never
started. This is failure-only. The original helper must own the operation lock through
publication. Neither a running build nor a backend that reached the API can
qualify. A subsequent managed resume performs all normal runtime checks.
"""
from __future__ import annotations

import argparse
from copy import deepcopy
from pathlib import Path
import json
import re
import time

from docker_build_control import (
    BuildControlError, MAX_LOG_BYTES, bounded_capture, canonical, control_read_script, docker_capture,
)
from docker_dev_host import _DESKTOP_WSL_BIND_ALIAS_RE, _LOCAL_WSL_BIND_MOUNT_ROOT, docker_argv
import docker_volume_dev as dev
import docker_volume_development_interrupted as gate
import docker_volume_network_failure_reconcile as journal
from docker_volume_activation_reconcile import _validate_helper, _validate_helper_logged
from docker_volume_reconcile import digest, fingerprint, require

SCHEMA = journal.PUBLICATION_TIMEOUT_SCHEMA
NEVER_STARTED = "0001-01-01T00:00:00Z"
ERROR = "Backend publication observation timed out; services and volumes retained"


NVML_ERROR = (
    "failed to create task for container: failed to create shim task: OCI runtime create failed: "
    "runc create failed: unable to start container process: error during container init: "
    "error running prestart hook #0: exit status 1, stdout: , stderr: Auto-detected mode as 'legacy'\n"
    "nvidia-container-cli: initialization error: nvml error: driver not loaded"
)


def validate_receipt(receipt, document, control, identity, attempt, *, nvml_prestart=False):
    error = ERROR
    if nvml_prestart:
        backend = "Container " + control.project + "-backend-1"
        rejection = "Error response from daemon: " + NVML_ERROR
        error = f"{backend} Starting \n {backend} {rejection} \n{rejection}"
        require(receipt.get("ui_mode") == "headless" and receipt.get("ledger_profile") == "group-ledger-v1"
                and receipt.get("backend_started_at") == receipt.get("frontend_started_at") == NEVER_STARTED
                and receipt["inputs"].get("gpu_access_requested") == "required"
                and receipt["inputs"].get("device_access") == "gpu"
                and not {"backend_build_receipt", "url", "startup", "provenance"} & receipt.keys(),
                "Expected an initial headless GPU rejection before either service started")
    require(receipt.get("schema") == "fullmag.docker-build-operation.v1"
            and receipt.get("phase") == "development"
            and receipt.get("state") == "outcome-unknown-resources-retained"
            and receipt.get("error") == error and receipt.get("attempt") == attempt
            and receipt.get("compose_project") == document.get("name") == control.project
            and receipt.get("control_volume") == control.volume
            and receipt.get("private_group_storage") == "group-volume-v1"
            and receipt.get("helper_container") == "fullmag-control-" + attempt
            and not {"worker_cgroup", "worker_cgroup_helper", "backend_build_receipt_sha256",
                     "source_snapshot_sha256", "config_sha256"} & receipt.keys(),
            "Not the original pre-admission development timeout")
    inputs = receipt["inputs"]
    require(inputs["source_root"] == identity["source_root"]
            and all(inputs["source_" + k] == identity[k] for k in ("project_id", "worktree_id", "checkout_kind"))
            and set(document["services"]) == {"backend", "frontend"}
            and inputs["image_id"] == document["services"]["backend"]["image"],
            "Development source, services or image changed")
    env = document["services"]["backend"]["environment"]
    require(env.get("FULLMAG_SESSION_STORAGE_PROFILE") == "linux-native-v1"
            and env.get("FULLMAG_STARTUP_ENABLED") != "1" and receipt.get("ui_mode") in ("gui", "headless"),
            "A plain initial Linux DEV startup is required")
    for role in ("backend", "frontend"):
        journal._require_sha(receipt.get(role + "_container"), role + " ID")
        require(bool(receipt.get(role + "_started_at")), "Missing service incarnation")
    require(receipt["backend_container"] != receipt["frontend_container"], "Repeated container ID")
    require((receipt["frontend_started_at"] == NEVER_STARTED) == (receipt["ui_mode"] == "headless"),
            "Frontend start pin differs from the original UI mode")


def validate_exit(state, started_at):
    require(state.get("Status") == "exited" and state.get("Running") is False
            and state.get("StartedAt") == started_at and state.get("FinishedAt")
            and state.get("ExitCode") == 2 and state.get("Pid") == 0
            and state.get("Paused") is False and state.get("Restarting") is False
            and state.get("OOMKilled") is False and not state.get("Error"),
            "The original backend is not stopped after an admission failure")


def validate_frontend(record, ui_mode):
    state = record["State"]
    if ui_mode == "headless":
        # Compose creates both services but only starts the backend.
        require(state.get("Status") == "created" and state.get("Running") is False
                and state.get("StartedAt") == state.get("FinishedAt") == NEVER_STARTED
                and state.get("Pid") == state.get("ExitCode") == record.get("RestartCount") == 0
                and state.get("Paused") is False and state.get("Restarting") is False
                and state.get("OOMKilled") is False and state.get("Dead") is False
                and state.get("Error") == "",
                "Headless recovery requires the original never-started frontend")
    else:
        require(ui_mode == "gui" and state.get("Running") is True
                and state.get("Health", {}).get("Status") == "healthy",
                "The retained frontend must still be healthy")


def validate_nvml_prestart(record):
    state = record["State"]
    require(state.get("Status") == "created" and state.get("Running") is False
            and state.get("StartedAt") == state.get("FinishedAt") == NEVER_STARTED
            and state.get("Pid") == record.get("RestartCount") == 0 and state.get("ExitCode") == 128
            and state.get("Paused") is False and state.get("Restarting") is False
            and state.get("OOMKilled") is False and state.get("Dead") is False
            and state.get("Error") == NVML_ERROR,
            "The original backend is not an unstarted NVIDIA prestart rejection")


def prestart_aliases(service, record, *, alias_root=_LOCAL_WSL_BIND_MOUNT_ROOT):
    # The launcher normally pins Desktop translations after startup. Here the
    # hook failed earlier, so require a live inode match for every translation.
    require("x-fullmag-daemon-binds" not in service, "Unexpected post-start daemon pins")
    observed = {m["Destination"]: m["Source"] for m in record["Mounts"] if m["Type"] == "bind"}
    pins = {}
    for mount in service.get("volumes", ()):
        if mount["type"] != "bind":
            continue
        target = mount["target"]
        daemon = observed.get(target, "")
        if daemon == mount["source"]:
            continue
        match = _DESKTOP_WSL_BIND_ALIAS_RE.fullmatch(daemon)
        require(match, "Unknown prestart mount translation: " + target)
        source = Path(mount["source"])
        alias = alias_root.joinpath(*match.groups())
        try:
            require(source.resolve(strict=True) == source and alias.resolve(strict=True) == alias
                    and alias.samefile(source), "Unverified prestart mount: " + target)
        except (OSError, RuntimeError) as error:
            raise BuildControlError("Cannot verify prestart mount: " + target) from error
        pins[target] = daemon
    return pins


def service_evidence(control, identity, receipt, document, helper_id, *, nvml_prestart=False):
    if nvml_prestart:
        document = deepcopy(document)
    ids = {role: receipt[role + "_container"] for role in ("backend", "frontend")}
    expected = {*ids.values(), helper_id}
    for key in ("label=com.docker.compose.project=" + control.project, "volume=" + control.volume):
        found = docker_capture("ps", "--all", "--no-trunc", "--filter", key, "--format", "{{.ID}}")
        require(set(found.stdout.decode().split()) == expected, "Unexpected group or private volume consumer")
    actual = {}
    for role, identifier in ids.items():
        record, = json.loads(docker_capture("inspect", identifier).stdout)
        actual[role] = record
        labels = record["Config"]["Labels"]
        require(record["Id"] == identifier and record["Image"] == document["services"][role]["image"]
                and labels["com.docker.compose.project"] == control.project
                and labels["com.docker.compose.service"] == role
                and labels["org.fullmag.source.worktree-id"] == identity["worktree_id"],
                "Service no longer belongs to the original checkout")
        image, = json.loads(docker_capture("image", "inspect", record["Image"]).stdout)
        require(image["Id"] == record["Image"], "Service image changed")
        if nvml_prestart:
            service = document["services"][role]
            service["x-fullmag-daemon-binds"] = prestart_aliases(service, record)
        dev._validate_retained_service(document, record, role, image["Config"],
                                       expected_started_at=receipt[role + "_started_at"])
    if nvml_prestart:
        validate_nvml_prestart(actual["backend"])
    else:
        validate_exit(actual["backend"]["State"], receipt["backend_started_at"])
    validate_frontend(actual["frontend"], receipt["ui_mode"])
    dev._assert_private_restart_network(actual, ids, control.project)
    return {role: fingerprint(doc) for role, doc in actual.items()}, actual["backend"]["State"]["FinishedAt"]


def gate_evidence(receipt, document, engine_id, read):
    identifier = receipt["backend_container"]
    logs = bounded_capture(docker_argv("logs", identifier), maximum=MAX_LOG_BYTES)
    require(logs.returncode == 0, "Cannot read stopped backend log")
    log = logs.stdout + logs.stderr
    gate.validate_gate_log(log)
    package = gate.stopped_file(identifier, "/opt/fullmag/package/backend-build-receipt.json")
    provenance = read("backend/runtime-provenance.json")
    commit = json.loads(provenance)["commit"]
    require(re.fullmatch(r"[a-f0-9]{40}", commit), "Expected an exact package commit")
    state = gate._compose_state_root(document)
    require(str(state) == receipt["state_root"], "State root differs from the original Compose mount")
    gate.validate_gate_runtime_absence(state, {p: read(p, optional=True) for p in gate.GATE_RUNTIME_ABSENT_PATHS})
    host = dev._session_host()
    cert = host.read_owned_regular(dev._certificate_path(state))
    owner = host.read_owned_regular(state / host.OWNER_NAME)
    sentinel = host.read_owned_regular(state / ".linux-native-sentinel")
    stat = state.stat()
    pins = {
        "storage_certificate_sha256": digest(cert),
        "gate_failure": {
            "build_source_commit": commit, "package_receipt_sha256": digest(package),
            "provenance_sha256": digest(provenance), "owner_marker_sha256": digest(owner),
            "sentinel_sha256": digest(sentinel), "storage_identity": {
                "root_inode": stat.st_ino, "retained_device": stat.st_dev, "observed_device": stat.st_dev,
            },
        },
    }
    image = receipt["inputs"]["image_id"]
    gate.validate_gate_host_documents(cert, owner, sentinel, pins, image, engine_id, dev.local_volume(state))
    gate.validate_gate_package_documents(package, provenance, pins, image)
    return {**pins, "backend_log_sha256": digest(log), "package_commit": commit}


def observe(control, identity, args):
    engine = docker_capture("info", "--format", "{{.ID}}", timeout=240).stdout.decode().strip()
    require(engine == args.engine_id, "Docker engine changed")
    helper, helper_id = _validate_helper(control, "fullmag-control-" + args.attempt,
                                         args.attempt, phase="development")
    helper_log = _validate_helper_logged(helper_id)

    def probe(script, optional=False):
        result = docker_capture("exec", "--user", "65532:65532", helper_id,
                                "/bin/bash", "-euo", "pipefail", "-c", script, allow_failure=optional)
        if optional and result.returncode == 44:
            return None
        require(result.returncode == 0, "Retained control read failed")
        return result.stdout

    def read(path, optional=False):
        return probe(control_read_script(control.path(path)), optional)

    root = "development/attempts/" + args.attempt
    marker = (args.attempt + "\n").encode()
    require(read("active") == marker, "The original helper no longer owns this operation")
    inventory = probe(journal._attempt_inventory_script(control))
    require(inventory == (args.attempt + "\td\n").encode(), "Expected the first development attempt only")
    for path in ("development/current.json", "development/verified.json", root + "/terminal.json",
                 root + "/unknown-receipt.json", root + "/handoff-log.json", root + "/provenance.json",
                 root + "/backend-build-receipt.json"):
        require(read(path, optional=True) is None, "A later observation exists: " + path)
    original, compose = read(root + "/receipt.json"), read(root + "/compose.json")
    require(digest(original) == args.receipt_sha256 and digest(compose) == args.compose_sha256,
            "Receipt or Compose bytes differ from the operator pins")
    receipt, document = json.loads(original), json.loads(compose)
    prestart = getattr(args, "nvml_prestart", False)
    validate_receipt(receipt, document, control, identity, args.attempt, nvml_prestart=prestart)
    services, finished = service_evidence(control, identity, receipt, document, helper_id, nvml_prestart=prestart)
    if prestart:
        for path in (*gate.GATE_RUNTIME_ABSENT_PATHS, "backend/runtime-provenance.json"):
            require(read(path, optional=True) is None, "Runtime evidence before container start: " + path)
        require(read(root + "/build.log") == b"", "Initial startup log is not empty")
        evidence = {"prestart_error_sha256": digest(NVML_ERROR.encode()),
                    "group_ledger_sha256": digest(read(root + "/group-ledger.json"))}
    else:
        evidence = gate_evidence(receipt, document, engine, read)
    require(read("active") == marker, "Original owner changed during observation")
    return original, {
        "schema": journal.NVML_PRESTART_SCHEMA if prestart else SCHEMA,
        "attempt": args.attempt, "engine_id": engine, "compose_project": control.project,
        "receipt_sha256": args.receipt_sha256, "compose_sha256": args.compose_sha256,
        "config_sha256": digest(canonical(document)), "helper_fingerprint": fingerprint(helper),
        "helper_log_sha256": digest(helper_log.encode()), "service_fingerprints": services,
        "backend_finished_at": finished, **journal._control_volume_evidence(control), **evidence,
    }


def resolve_controller(args):
    """Only a preview may finish previously requested, never-started registry reads."""
    readers = getattr(args, "pending_namespace_read", None) or []
    if readers:
        require(not args.apply and len(set(readers)) == len(readers)
                and all(journal.SHA.fullmatch(reader) for reader in readers),
                "Only distinct full reader IDs can be provided for preview")
        engine = docker_capture("info", "--format", "{{.ID}}", timeout=240).stdout.decode().strip()
        require(engine == args.engine_id, "Docker engine changed before namespace read")
    for reader in readers or [None]:
        selected, identity, control = journal._identity_and_control(args.source_root, pending_reader=reader)
        require(identity["source_root"] == str(selected), "Selected checkout identity is not canonical")
    return identity, control


def reconcile(args):
    require(journal.TOKEN.fullmatch(args.attempt), "Invalid attempt")
    journal._require_sha(args.receipt_sha256, "receipt")
    journal._require_sha(args.compose_sha256, "compose")
    require(isinstance(args.engine_id, str) and 0 < len(args.engine_id) <= 256
            and "\x00" not in args.engine_id, "Expected a bounded Docker engine identity")
    if args.apply:
        journal._require_sha(args.expected_plan_sha256, "preview")
    identity, control = resolve_controller(args)
    raw, plan = observe(control, identity, args)
    plan_sha = digest(canonical(plan))
    require(not args.apply or args.expected_plan_sha256 == plan_sha, "Preview evidence changed")
    require(observe(control, identity, args) == (raw, plan), "Unstable admission evidence")
    proof = canonical(plan) + b"\n"
    result = json.loads(raw)
    result.update(state="failed-confirmed", finished_at=time.time(), build_data_qualification="NOT VERIFIED",
                  reconciliation={"schema": plan["schema"], "state": "failed-confirmed", "proof_sha256": digest(proof),
                                  "original_receipt_sha256": args.receipt_sha256, "resource_policy": "retained"})
    summary = journal.publish_failure(
        control, identity, args, plan, raw, proof, canonical(result) + b"\n",
        schema=plan["schema"], observe=lambda: observe(control, identity, args)[1],
    )
    return {**summary, "plan_sha256": plan_sha, "package_commit": plan.get("package_commit"),
            "config_sha256": plan["config_sha256"]}


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    for key in ("source-root", "attempt", "engine-id", "receipt-sha256", "compose-sha256"):
        parser.add_argument("--" + key, required=True)
    parser.add_argument("--expected-plan-sha256")
    parser.add_argument("--nvml-prestart", action="store_true",
                        help="only an initial headless GPU rejection before either service started")
    parser.add_argument("--pending-namespace-read", action="append", metavar="CONTAINER_ID",
                        help="preview only: finish an exact never-started namespace read from an earlier preview")
    parser.add_argument("--apply", action="store_true")
    try:
        print(json.dumps(reconcile(parser.parse_args()), indent=2))
    except (BuildControlError, KeyError, ValueError, OSError) as exc:
        parser.exit(2, f"Publication timeout recovery refused: {exc}\n")


if __name__ == "__main__":
    main()
