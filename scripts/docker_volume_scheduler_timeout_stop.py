"""Bind a first scheduler startup failure to its original development and private ledger."""
from __future__ import annotations

import re

import docker_group_ledger as ledger
import docker_group_storage as storage
from docker_build_control import BuildControlError, canonical
from docker_volume_empty_api_abort import SHA, _read, decode, sha


def require(condition, reason):
    if not condition:
        raise BuildControlError("Scheduler timeout: " + reason)


def archive_contracts(previous, document):
    """Pin opaque historical contract names for archive only. Never invoke them."""
    command = document["services"]["backend"].get("command")
    names = previous["inputs"].get("native_contracts", [])
    require(isinstance(command, list) and command[:1] == ["start"]
            and all(isinstance(arg, str) for arg in command)
            and isinstance(names, list) and len(names) <= 1
            and all(isinstance(name, str) and re.fullmatch(r"[a-z0-9][a-z0-9-]{0,95}", name)
                    for name in names), "original contract name or backend command is malformed")
    flags = [i for i, arg in enumerate(command) if arg.split("=", 1)[0] == "--native-contract"]
    require(len(flags) == len(names) and all(command[i] == "--native-contract" and i + 1 < len(command)
            and command[i + 1] == name for i, name in zip(flags, names)),
            "recorded contract and historical Compose invocation differ")
    return tuple(names)


def development_records(control, selected, root, previous, document, process):
    from docker_volume_scheduler_timeout_probe import process_contract
    pins = process_contract(process)
    inputs = previous["inputs"]
    backend, frontend = previous.get("backend_container"), previous.get("frontend_container")
    environment = document["services"]["backend"]["environment"]
    require(all(isinstance(cid, str) and SHA.fullmatch(cid) for cid in (backend, frontend))
            and backend != frontend and previous.get("private_group_storage") == "group-volume-v1"
            and previous.get("ledger_profile") == ledger.PROFILE
            and previous.get("ui_mode") == "gui" and environment.get("FULLMAG_STARTUP_ENABLED", "0") == "0"
            and not any(key.startswith(("FULLMAG_CONTAINER_RECOVERY_", "FULLMAG_ACCEPTED_REATTACH_",
                    "FULLMAG_TERMINAL_OBSERVATION_", "FULLMAG_POST_BUILD_RECOVERY_")) for key in environment),
            "attempt is not the initial fixed-pair development group")
    archive_contracts(previous, document)
    ready_raw = _read(control, root + "/readiness-failure.json")
    error = "Runtime admission failed; services retained: " + process["error"][:4096]
    require(previous.get("error") == error and decode(ready_raw) == {
        "backend_container_id": backend, "backend_started_at": previous["backend_started_at"],
        "error": error}, "readiness failure did not originate from this backend and process")
    cgroup = previous.get("worker_cgroup", {})
    require(cgroup.get("schema") == "fullmag.worker-cgroup-ready.v1" and cgroup.get("state") == "ready"
            and cgroup.get("container_id") == backend and cgroup.get("image_id") == inputs.get("image_id")
            and cgroup.get("compose_project") == control.project, "development worker cgroup differs")
    private = _read(control, root + "/private-group-storage.json")
    require(decode(private) == storage.owner_manifest(control, selected), "private group owner differs")
    try:
        profile = ledger.retained_profile(document, inputs["image_id"])
    except (ledger.GroupLedgerError, KeyError) as error:
        raise BuildControlError("Scheduler timeout: retained ledger binding is invalid") from error
    require(profile.get("volume_name") == control.volume
            and profile.get("ledger_subpath") == storage.role_subpath(control, "ledger"),
            "ledger must be on the selected private group subpath")
    identity = {"profile": ledger.PROFILE, "volume_name": control.volume, "compose_project": control.project,
                "daemon_id_sha256": profile["environment"]["FULLMAG_DOCKER_HOST_ID"],
                "host_id": profile["environment"][ledger.HOST_ID_ENV]}
    ledger_raw = _read(control, root + "/group-ledger.json")
    proof_raw = _read(control, root + "/group-ledger-attestation.json")
    require(decode(ledger_raw) == {**identity, "schema": "fullmag.docker-group-ledger.v1"}
            and decode(proof_raw) == {**identity, "schema": ledger.ATTESTATION_SCHEMA,
                "backend_container_id": backend, "mount_target": ledger.MOUNT_TARGET,
                "ledger_root": ledger.LEDGER_ROOT, "ledger_subpath": profile["ledger_subpath"],
                "backend_verification": "PASS"}, "recorded ledger attestation differs")
    runtime_config = _read(control, "runtime-control/runtime-service/docker-all.json")
    require(not any(_read(control, name, optional=True) is not None for name in
                    ("activation/active", "activation/unresolved.json")), "pending activation exists")
    return {"readiness_failure_sha256": sha(ready_raw), "private_group_storage_sha256": sha(private),
            "group_ledger_sha256": sha(ledger_raw), "ledger_attestation_sha256": sha(proof_raw),
            "runtime_config_sha256": sha(runtime_config), "startup_failure_pins": pins}


def bind_guest(control, records, guest):
    require(all(guest.get(key) == value for key, value in records["startup_failure_pins"].items())
            and guest.get("config_sha256") == records["runtime_config_sha256"]
            and guest.get("process_sha256") == sha(_read(control, "runtime-control/runtime-service/process-tree.json")),
            "guest and development differ in scheduler, publication, configuration, or process")


def frontend_resume(control, token, previous, sidecar, readiness_sha):
    """Bind a frontend-only restart to the exact failed backend and its original diagnostic."""
    require(isinstance(token, str) and re.fullmatch(r"[a-f0-9]{32}", token), "invalid frontend resume attempt")
    root = "resume/attempts/" + token + "/"
    raw = _read(control, root + "terminal.json")
    resumed = decode(raw)
    require(raw == _read(control, "resume/current.json") == _read(control, root + "receipt.json")
            and _read(control, root + "process-failure.json") == sidecar
            and sha(_read(control, root + "readiness-failure.json")) == readiness_sha,
            "current resume or failure sidecars differ from the selected frontend resume")
    unchanged = ("schema", "compose_project", "control_volume", "state_root", "config_sha256", "backend_container",
                 "backend_started_at", "frontend_container", "worker_cgroup", "error", "private_group_storage",
                 "storage_profile", "ui_mode")
    inputs = resumed.get("inputs")
    require(resumed.get("phase") == "resume" and resumed.get("attempt") == token
            and resumed.get("state") == "failed-confirmed" and token != previous["attempt"]
            and all(key in previous and resumed.get(key) == previous[key] for key in unchanged)
            and not {"control_namespace", "namespace_registry_sha256", "startup"}.intersection(resumed)
            and resumed.get("worker_cgroup_helper") == {"state": "reused-live-incarnation"}
            and resumed.get("storage_delegation_reused") is True
            and isinstance(inputs, dict) and inputs.get("attempt") == previous["attempt"]
            and inputs.get("config_sha256") == previous["config_sha256"]
            and all(inputs.get(key) == previous["inputs"][key] for key in ("image_id", "source_root", "ui_mode"))
            and not {"script", "restart_backend", "recovery_authorization"}.intersection(inputs)
            and isinstance(resumed.get("frontend_started_at"), str) and resumed["frontend_started_at"]
            and resumed["frontend_started_at"] != previous["frontend_started_at"],
            "resume did not preserve the exact failed backend while restarting only the frontend")
    return {"resume_attempt": token, "resume_terminal_sha256": sha(raw),
            "frontend_started_at": resumed["frontend_started_at"]}


def stop_intent(scope, stop_attempt, helper_id, plan_sha256, image, services):
    return {"schema": "fullmag.scheduler-timeout-stop-intent.v1", "scope": scope,
            "stop_attempt": stop_attempt, "helper_container_id": helper_id,
            "plan_sha256": plan_sha256, "image_id": image, "services": services}


def record_intent(control, operation, plan, ids):
    from docker_volume_unclaimed_cancellation import _publish_immutable
    receipt = operation["receipt"]
    intent = stop_intent(plan["scope"], receipt["attempt"], operation["helper_container_id"],
                         plan["plan_sha256"], plan["image_id"], ids)
    raw = canonical(intent) + b"\n"
    _publish_immutable(control, operation["root"] + "/stop-intent.json", raw)
    receipt.update(state="stopping-exact-services", stop_intent_sha256=sha(raw),
                   helper_container_id=operation["helper_container_id"])
    control.write(operation["root"] + "/receipt.json", receipt)
