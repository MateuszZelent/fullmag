"""Detach only the pair proven idle by the managed stop-only transaction.

The caller owns the group gate and the current cache-retirement lease. There is
no nested stop, lease reset, forced removal or recovery of an active session.
"""
from __future__ import annotations

import hashlib
import json
import re
from typing import TypedDict

from docker_build_control import ControlOutcomeUnknown, canonical
import docker_cache_retirement as retirement
from docker_compose_identity import validate_source_labels
import docker_volume_drained_successor as drained
from docker_volume_reconcile import fingerprint
from docker_volume_stop_unadmitted import _owner_identity_key


_SERVICES = ("frontend", "backend")
_STOP = ("Only a confirmed idle, drained DEV pair can be detached. Save the project and run "
         "just docker-dev-stop-idle <development_attempt> <config_sha256> <source_root> <port> "
         "under separate authorization before retrying close.")


class ClosePlanV2(TypedDict):
    schema: str
    compose_project: str
    services: dict[str, dict]
    evidence: dict[str, str]


class CloseReceiptV2(TypedDict):
    compose_project: str
    stopped_containers: list[str]
    removed_containers: list[str]
    removed_container_ids: list[str]


def _require(ok, message):
    if not ok:
        raise retirement.CacheRetirementError(message)


def _records(control, evidence):
    def read(path):
        from docker_completed_cache_reconcile import _json
        data = control.read_bytes(path)
        evidence[path] = hashlib.sha256(data).hexdigest()
        return _json(data, path)
    return read


def _terminal(control, read, phase):
    row = read(phase + "/current.json")
    attempt = row.get("attempt")
    _require(row.get("schema") == "fullmag.docker-build-operation.v1"
             and row.get("phase") == phase and row.get("state") == "succeeded"
             and isinstance(attempt, str) and re.fullmatch("[a-f0-9]{32}", attempt)
             and row.get("compose_project") == control.project
             and row.get("control_volume") == control.volume
             and row.get("control_namespace", "") == control.namespace
             and row.get("namespace_registry_sha256") == getattr(control, "namespace_registry_sha256", None),
             _STOP)
    base = phase + "/attempts/" + attempt
    for path in (phase + "/verified.json", base + "/terminal.json", base + "/receipt.json"):
        _require(read(path) == row, "Managed " + phase + " terminal differs from its current record")
    return base, row


def _drain(control, identity, evidence):
    read = _records(control, evidence)
    _, development = _terminal(control, read, "development")
    base, stop = _terminal(control, read, "iteration")
    document = read(base + "/compose.json")
    config = hashlib.sha256(canonical(document)).hexdigest()
    request = stop["inputs"]
    _require(stop.get("idle_backend_stopped") is True
             and document["name"] == control.project
             and request["source_root"] == development["inputs"]["source_root"] == identity["source_root"]
             and request["attempt"] == development["attempt"]
             and request["config_sha256"] == stop["config_sha256"] == development["config_sha256"] == config
             and "saved_authoring_restore_required" not in stop
             and "saved_authoring_checkpoint_sha256" not in request,
             _STOP)
    idle = read(base + "/idle-preflight.json")
    _require(idle.get("status") == "ok" and idle.get("active_session") is False, _STOP)
    path = base + "/idle-stop-containers.json"
    snapshot = read(path)
    _require(set(snapshot) == set(_SERVICES)
             and stop.get("idle_stop_containers_sha256") == evidence[path], _STOP)
    for service, row in snapshot.items():
        state = row["State"]
        labels = row["Config"]["Labels"]
        validate_source_labels(row, control.identity)
        _require(row["Id"] == stop[service + "_container"] == development[service + "_container"]
                 and re.fullmatch("[a-f0-9]{64}", row["Id"])
                 and row["Image"] == document["services"][service]["image"]
                 and re.fullmatch("sha256:[a-f0-9]{64}", row["Image"])
                 and labels["com.docker.compose.project"] == control.project
                 and labels["com.docker.compose.service"] == service
                 and state["StartedAt"] and state["StartedAt"] == stop[service + "_started_at"]
                 and state["FinishedAt"] and state["Status"] == "exited"
                 and state["Running"] is False and state["OOMKilled"] is False
                 and type(state["Pid"]) is int and state["Pid"] == 0
                 and type(state["ExitCode"]) is int and state["ExitCode"] == 0
                 and all(state.get(key, False) is False for key in ("Paused", "Restarting", "Dead"))
                 and not state.get("Error") and re.fullmatch("/?[A-Za-z0-9][A-Za-z0-9._-]*", row["Name"]),
                 _STOP)
    _require(snapshot["frontend"]["Id"] != snapshot["backend"]["Id"], _STOP)
    proof = read(base + "/backend-drain.json")
    path = "runtime-control/runtime-service/process-tree.json"
    tree = read(path)
    _require(proof.get("schema") == "fullmag.docker-idle-restart-drain.v1"
             and proof["backend_container_id"] == snapshot["backend"]["Id"]
             and proof["process_receipt_sha256"] == evidence[path] and proof["process_receipt"] == tree
             and tree["schema"] == "fullmag.docker-process-tree.v1" and tree["state"] == "drained", _STOP)
    owner = read("runtime-control/runtime-services/OWNER.json")
    ready = tree["service_owner"]
    native = drained._validate_native_owners(ready, owner)
    ready_pin = read("runtime-control/runtime-services/docker-client-" + ready["owner_token"] + ".json")
    native._validate_terminal_owner(ready_pin, state="ready", name="durable ready owner")
    terminal = tree["terminal_service_owner"]
    native._validate_terminal_owner(terminal, state="drained", name="drained owner")
    _require(native._owner_fingerprint(ready_pin) == native._owner_fingerprint(ready)
             and native._owner_fingerprint(terminal) == native._owner_fingerprint(owner)
             and _owner_identity_key(ready, "ready owner") == _owner_identity_key(owner, "drained owner"),
             "Native drain does not match the retained owner")
    evidence["ledger_sha256"] = drained._ledger_observation(control, document, snapshot)
    return snapshot, document


def _compare(actual, pin, document, service):
    # The adapter augments raw inspect mounts with independently observed
    # subpaths. Validate these first, then compare the original raw fields.
    volumes = {v["target"]: v for v in document["services"][service]["volumes"] if v["type"] == "volume"}
    expected = {m["Destination"]: m for m in pin["Mounts"]}
    mounts = []
    for raw in actual["Mounts"]:
        mount = dict(raw)
        target = mount["Destination"]
        if mount["Type"] == "volume":
            spec = volumes.pop(target)
            subpath = spec.get("volume", {}).get("subpath", "")
            _require(mount.get("SubPath", "") == subpath
                     and mount["Name"] == document["volumes"][spec["source"]]["name"]
                     and mount["RW"] is (not spec.get("read_only", False)),
                     "Effective stopped volume role changed")
            if "SubPath" not in expected[target]:
                mount.pop("SubPath", None)
                if subpath and mount["Source"] == expected[target]["Source"] + "/" + subpath:
                    mount["Source"] = expected[target]["Source"]
        mounts.append(mount)
    _require(not volumes and fingerprint({**actual, "Mounts": mounts}) == fingerprint(pin)
             and all(actual.get(k) == pin.get(k) for k in ("Name", "State", "Created", "RestartCount")),
             "Service incarnation or mounts changed after the managed drain. " + _STOP)


def plan_close(identity, inventory, *, control, previous=None) -> ClosePlanV2:
    """Authenticate the original snapshots even when one service is already absent."""
    evidence = {}
    services = {}
    if not inventory and not (previous and previous.get("services")):
        current = control.read("development/current.json", optional=True)
        for row in (current, control.read("development/verified.json", optional=True)):
            if row is not None and (not isinstance(row, dict) or row.get("state") == "succeeded"
                                    or any(row.get(role + "_container") for role in _SERVICES)):
                raise retirement.CacheRetirementError(
                    "Both service containers are missing without a registered detachment proof")
    if inventory or previous and previous.get("services"):
        _require(all(d.get("State", {}).get("Running") is False for d in inventory), _STOP)
        try:
            snapshot, document = _drain(control, identity, evidence)
            actual = {d["Id"]: d for d in inventory}
            _require(len(actual) == len(inventory), "Ambiguous group service inventory")
            for role in _SERVICES:
                pin = snapshot[role]
                services[role] = {"id": pin["Id"], "name": pin["Name"].lstrip("/")}
                if pin["Id"] not in actual:
                    _require(previous is not None, "A stopped service is missing before fencing")
                else:
                    _compare(actual.pop(pin["Id"]), pin, document, role)
            _require(not actual, "Foreign helper or unexpected service within the closing group")
        except (retirement.CacheRetirementError, ControlOutcomeUnknown):
            raise
        except (KeyError, OSError, TypeError, AttributeError, ValueError, RuntimeError) as error:
            raise retirement.CacheRetirementError("Unverified stop evidence. " + _STOP) from error
    result = ClosePlanV2(schema="fullmag.group-close.v2", compose_project=identity["compose_project"],
                         services=services, evidence=evidence)
    _require(previous is None or result == previous, "Managed stop evidence changed since the durable plan")
    return result


def cleanup_receipt(project, close=None) -> CloseReceiptV2:
    services = close["services"] if close else {}
    return CloseReceiptV2(compose_project=project, stopped_containers=[],
                          removed_containers=[services[s]["name"] for s in _SERVICES if s in services],
                          removed_container_ids=[services[s]["id"] for s in _SERVICES if s in services])


def _intent(expected_sha256, service, pin):
    return {"schema": "fullmag.group-detach.v2", "plan_sha256": expected_sha256,
            "service": service, **pin}


def check_detach_intents(close, expected_sha256, control, remaining):
    """Do not detach a sibling when an original service vanished before intent."""
    for service, pin in close["services"].items():
        prior = control.read("cache-retirement/detach-" + pin["id"] + ".json", optional=True)
        intent = _intent(expected_sha256, service, pin)
        if pin["id"] in remaining:
            _require(prior is None, "Unconfirmed previous removal. Refusing to repeat it")
        else:
            _require(prior in (dict(intent, state="started"), dict(intent, state="absent")),
                     "Service disappeared without a matching durable intent")


def verify_detached(close, expected_sha256, control):
    for service, pin in close["services"].items():
        path = "cache-retirement/detach-" + pin["id"] + ".json"
        proof = control.read(path, optional=True)
        _require(proof == dict(_intent(expected_sha256, service, pin), state="absent"),
                 "Missing exact service detachment receipt")


def execute_close(plan, expected_sha256, *, control, operation, check, docker=None):
    """Check all consumers under the lease before each non-forced removal."""
    _require(hashlib.sha256(retirement._canonical(plan)).hexdigest() == expected_sha256,
             "Detachment plan differs from its approval")
    close = plan["group_close"]
    for service in _SERVICES:
        if service not in close["services"]:
            continue
        pin = close["services"][service]
        identifier = pin["id"]
        path = "cache-retirement/detach-" + identifier + ".json"
        intent = _intent(expected_sha256, service, pin)
        started, absent = (dict(intent, state=value) for value in ("started", "absent"))
        prior = control.read(path, optional=True)
        remaining = check()
        if identifier in remaining:
            _require(prior is None, "Unconfirmed previous removal. Refusing to repeat it")
            control.write(path, started)
            _require(control.read(path) == started, "Detach intent was not durable")
            control._assert_live_operation_helper(operation)
            operation["daemon_pending"] = True
            retirement._run(("rm", identifier), docker)
        else:
            _require(prior == started or prior == absent,
                     "Service disappeared without a matching durable intent")
        if docker is None:
            from docker_volume_fresh_runtime import _assert_exact_absence
            _assert_exact_absence(identifier, service)
        _require(not any(d["Id"] == identifier for d in retirement._container_inventory(docker)),
                 "Removed service is still present")
        operation["daemon_pending"] = False
        if prior != absent:
            control.write(path, absent)
    _require(not check(), "Stopped services remain attached")
    verify_detached(close, expected_sha256, control)
    return cleanup_receipt(control.project, close)
