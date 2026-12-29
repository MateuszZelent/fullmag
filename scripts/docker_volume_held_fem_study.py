"""Verify the frozen two-step FEM study before archiving an unreleased activation."""

import hashlib
import json
import re
from datetime import datetime
from pathlib import Path

from docker_build_control import BuildControlError, canonical


def original_control(control, token):
    """Keep control I/O in the existing lease helper until it releases its own marker."""
    from copy import copy
    from docker_dev_host import docker_argv
    from docker_volume_activation_reconcile import _probe_helper_absence, _validate_helper, _validate_helper_logged
    if not isinstance(token, str) or not re.fullmatch(r"[a-f0-9]{32}", token):
        raise BuildControlError("Held FEM study requires its original activation token")
    name = "fullmag-control-" + token
    if _probe_helper_absence(name) is not None:
        # A previously completed operation is authenticated again using its cold records.
        return control
    _, helper = _validate_helper(control, name, token)
    control._inspect_operation_helper({"receipt": {"attempt": token, "helper_container": name,
                                      "phase": "activation"}}, expected_id=helper)
    _validate_helper_logged(helper)
    held = copy(control)
    def helper_args(script, *, name=None, initialize=False):
        if name is not None:
            # The existing helper validator regenerates the canonical lease process command.
            return control.helper_args(script, name=name, initialize=initialize)
        if initialize:
            raise BuildControlError("Held FEM study cannot initialize a new control volume")
        fence = ("test ! -L /control/active; test -f /control/active; "
                 "test \"$(stat -c %h /control/active)\" = 1; "
                 "test \"$(cat /control/active)\" = '" + token + "'; ")
        return [*docker_argv("exec"), "-i", "--user", "65532:65532", helper, "/bin/bash",
                "-euo", "pipefail", "-c", control._namespace_guard(fence + script)]
    held.helper_args = helper_args
    held.cold_held_control = control
    return held


def pending_reader_pin(control, development, identifier, original, row):
    """Authenticate a never-started disposable read of this development's ledger profile."""
    from docker_build_control import MAX_DOCUMENT_BYTES, control_read_script
    def require(ok):
        if not ok:
            raise BuildControlError("Unexpected pending control-volume reader")
    require(isinstance(identifier, str) and re.fullmatch(r"[a-f0-9]{64}", identifier)
            and isinstance(development, str) and re.fullmatch(r"[a-f0-9]{32}", development))
    relative = "development/attempts/" + development + "/group-ledger.json"
    template = getattr(control, "cold_held_control", control)
    argv = template.helper_args(control_read_script(control.path(relative), MAX_DOCUMENT_BYTES))
    cmd = argv[argv.index("--entrypoint") + 3:]
    config, host = row["Config"], row["HostConfig"]
    def without(document, *keys):
        return {key: value for key, value in document.items() if key not in keys}
    zero = "0001-01-01T00:00:00Z"
    require(row.get("Id") == identifier and row.get("Image") == original["Image"]
            and row.get("Mounts") == original["Mounts"] and row.get("RestartCount") == 0
            and row.get("ExecIDs") in (None, []) and isinstance(row.get("Created"), str)
            and re.fullmatch(r"[0-9]{4}-[0-9]{2}-[0-9]{2}T[0-9:.]+Z", row["Created"])
            and row["State"] == {"Status": "created", "Running": False, "Paused": False,
                "Restarting": False, "OOMKilled": False, "Dead": False, "Pid": 0, "ExitCode": 0,
                "Error": "", "StartedAt": zero, "FinishedAt": zero}
            and config.get("Hostname") == identifier[:12] and config.get("Cmd") == cmd
            and without(config, "Hostname", "Cmd") == without(original["Config"], "Hostname", "Cmd")
            and host.get("AutoRemove") is True and host.get("ReadonlyRootfs") is True
            and host.get("NetworkMode") == "none" and host.get("OomKillDisable") in (False, None)
            and host.get("RestartPolicy") == {"Name": "no", "MaximumRetryCount": 0}
            and without(host, "OomKillDisable") == without(original["HostConfig"], "OomKillDisable"))
    return {"container_id": identifier, "created_at": row["Created"], "image_id": row["Image"],
            "control_record": relative, "command_sha256": hashlib.sha256(canonical(cmd)).hexdigest()}


def verify_cancelled_permit(row, lease, task, stop, proof):
    # This function is also embedded in the probe, under the ledger and store writers.
    import re
    expected = {"schema_version": "host_resource_release_proof.v1", "kind": "preparation_no_spawn",
                "host_id": row["host_id"], "store_id": row["identity"]["store_id"],
                "request_sha256": row["request_sha256"], "released_preparation_lease": lease,
                "unadmitted_task": task}
    if (row.get("state") != "released" or row.get("preparation_launch_gate") != {"state": "closed"}
            or row.get("preparation_launch_owner") is not None or row.get("worker_launch_gate") is not None
            or lease.get("state") != "released" or not lease.get("released_at")
            or type(lease.get("heartbeat_sequence")) is not int or lease["heartbeat_sequence"] != 0
            or lease.get("heartbeat_at") != lease.get("acquired_at") or task["lifecycle"] != "cancelled"
            or lease["task_id"] != task["task_id"] or proof != expected):
        raise ValueError("Released permit lacks an exact preparation_no_spawn proof")
    if (stop.get("schema_version") != "task_cancellation_intent.v1"
            or stop.get("run_id") != lease["run_id"] or stop.get("expected_catalog_revision") != 1
            or stop.get("task") != {**task, "lifecycle": "accepted"}
            or not re.fullmatch("cancel-live-[a-f0-9]{64}", str(stop.get("cancellation_id")))
            or not re.fullmatch("[a-f0-9]{64}", str(stop.get("request_sha256")))):
        raise ValueError("Cancellation intent does not bind the exact prelaunch task")


def failure_log_pin(owner, raw, *, cancelled=False):
    """Require the final cause recorded by the failed preparation child in this generation."""
    children = owner.get("children", [])
    if (owner.get("state") != "failed" or len(children) != 2 or
            {child["role"]: child["status"] for child in children}
            != {"compute": "exited_success", "preparation": "exited_failure"}):
        raise BuildControlError("Held FEM study does not have the exact failed preparation owner")
    lines = raw.decode("utf-8").splitlines()
    if cancelled:
        if not lines or lines[-1] != (
                "accepted FEM preparation scheduler failed: supervise scheduled FEM preparation: "
                "preparation supervisor found a released lease without a durable process exit"):
            raise BuildControlError("Missing cancelled-before-spawn supervisor failure")
        return {"preparation_stderr_sha256": hashlib.sha256(raw).hexdigest(),
                "cause": "released_without_process_exit"}
    stamp = r"(\d{4}-\d{2}-\d{2}T\d{2}:\d{2}:\d{2})(?:\.(\d{1,9}))?\+00:00"
    match = re.fullmatch(
        r"accepted FEM preparation scheduler failed: supervise scheduled FEM preparation: preflight: "
        r"verify host preparation lease commitment: compute-node sample is not current for admission: "
        + "collected_at=" + stamp + ", evaluated_at=" + stamp
        + r", freshness=Stale, schema_matches=true, node_matches=true, runtime_owner_matches=true, "
        r"policy_epoch_matches=true, host_owner_matches=true, host_owner_epoch_matches=true: "
        r"host admission requires a current sample for the active compute-node owner", lines[-1] if lines else "")
    if not match:
        raise BuildControlError("Held FEM study has no matching age-only prelaunch failure")
    def nanos(second, fraction):
        instant = datetime.fromisoformat(second + "+00:00")
        return int(instant.timestamp()) * 1_000_000_000 + int((fraction or "").ljust(9, "0"))
    age = nanos(*match.group(3, 4)) - nanos(*match.group(1, 2))
    if age <= 30_000_000_000:
        raise BuildControlError("Held FEM study failure does not cross the compute-node freshness boundary")
    return {"preparation_stderr_sha256": hashlib.sha256(raw).hexdigest(), "sample_age_ns": age}


def held_plan(*, control, inputs, ids, actual, helper_id, activation, receipt_raw, marker_raw, before, store):
    """Use only persistent evidence and service stamps so independent observations agree."""
    return {"schema": "fullmag.docker-held-fem-study-archive-plan.v1", "project": control.project,
            "volume": control.volume, "namespace": control.namespace, "inputs": inputs,
            "services": {name: {"id": identifier, "started_at": actual[name]["State"]["StartedAt"]}
                         for name, identifier in ids.items()},
            "activation_attempt": activation, "helper_id": helper_id,
            "activation_receipt_sha256": hashlib.sha256(receipt_raw).hexdigest(),
            "marker_sha256": hashlib.sha256(marker_raw).hexdigest(),
            "runtime": {name: before[name] for name in ("runtime_config_sha256", "failed_owner_sha256",
                "process_receipt_sha256", "api_failure_fence_sha256")},
            "api_instance_id": before["probe"]["api_instance_id"], "store": store}


def plan_digest(plan):
    return hashlib.sha256(canonical(plan)).hexdigest()


def archive_pin(record, digest, *, retire_only):
    plan = record.get("held_study_plan") if isinstance(record, dict) else None
    if plan is None and digest is None:
        return None
    if (not retire_only or not isinstance(digest, str) or not re.fullmatch(r"[a-f0-9]{64}", digest)
            or not isinstance(plan, dict) or plan.get("schema") != "fullmag.docker-held-fem-study-archive-plan.v1"
            or record.get("held_study_plan_sha256") != digest or plan_digest(plan) != digest
            or plan.get("store") != record.get("store")):
        raise BuildControlError("Held FEM study archive requires its exact stop plan and fresh retirement")
    return digest


def validate_archive_options(args, *, retire_only):
    digest = getattr(args, "held_fem_study_plan_sha256", None)
    if digest is None:
        return
    intrinsic = {"action", "repo_root", "profile", "attempt", "config_sha256", "source_root", "port",
                 "fresh_state", "retire_only", "held_fem_study_plan_sha256", "pending_namespace_read"}
    extra = sorted(key for key, value in vars(args).items() if key not in intrinsic and value)
    if (not retire_only or not getattr(args, "fresh_state", False) or getattr(args, "profile", "dev") != "dev"
            or not isinstance(digest, str) or not re.fullmatch(r"[a-f0-9]{64}", digest) or extra):
        raise BuildControlError("Held FEM study requires a plain pinned fresh retirement; extra options: " + ", ".join(extra))


def verify_stopped_study(control, record, previous, actual, *, archive=None):
    from docker_volume_stop_diagnostic import _read_raw
    plan, store = record["held_study_plan"], record["store"]
    def require(value):
        if not value:
            raise BuildControlError("Held FEM study evidence changed before archiving the stopped generation")
    def pin(relative, expected):
        require(hashlib.sha256(_read_raw(control, relative)).hexdigest() == expected)
    require(plan["project"] == control.project and plan["volume"] == control.volume
            and plan["namespace"] == control.namespace and set(actual) == set(plan["services"]))
    for role, expected in plan["services"].items():
        state = actual[role]["State"]
        require(actual[role]["Id"] == expected["id"] and actual[role]["Image"] == record["image_id"]
                and state["StartedAt"] == expected["started_at"] and state["OOMKilled"] is False)
    require(actual["backend"]["State"]["Running"] is False
            and actual["backend"]["State"]["FinishedAt"] == record["stop"]["backend_finished_at"])
    runtime = "runtime-control"
    ledger = "private/ledger/ledger"
    if archive is not None:
        require(archive["removed_containers"] == {role: row["id"] for role, row in plan["services"].items()})
        runtime = archive["mapping"]["archived_runtime_control"]
        ledger = archive["mapping"]["archived_group_ledger"]
    pin(runtime + "/runtime-service/process-tree.json", record["stop"]["terminal_process_receipt_sha256"])
    pin(runtime + "/runtime-services/OWNER.json", record["failed_owner_sha256"])
    fence = record["diagnostic_evidence"]["api_failure_fence_relative"]
    require(fence.startswith("runtime-control/runtime-service/"))
    pin(runtime + fence[len("runtime-control"):], plan["runtime"]["api_failure_fence_sha256"])
    owner_token = record["diagnostic_evidence"]["failed_owner"]["owner_token"]
    pin(runtime + "/runtime-services/" + owner_token + "/preparation.stderr.log",
        store["failure"]["preparation_stderr_sha256"])
    pin(ledger + "/HOST_RESOURCE_LEDGER.json", store["ledger_sha256"])
    if store.get("mode") == "cancelled_before_spawn":
        digest = store["release_proof_sha256"]
        require(re.fullmatch(r"[a-f0-9]{64}", digest))
        pin(ledger + "/proofs/" + digest + ".json", digest)
    verify_frozen_store(Path(previous["state_root"]), store)
    return {"stop_plan_sha256": record["held_study_plan_sha256"], "run_id": store["run_id"],
            "lease_task": store["lease_task"], "ledger_sha256": store["ledger_sha256"],
            "original_activation": record["activation_attempt"]}


def confirm_helper_release(control, record):
    """A --rm helper can disappear between its durable ACK and docker wait."""
    from docker_volume_fresh_runtime import _assert_exact_absence
    plan = record["held_study_plan"]
    root = "activation/attempts/" + record["activation_attempt"]
    terminal = control.read(root + "/terminal.json")
    raw = control.read_bytes(root + "/preparation-abort/terminal.json")
    receipt_raw = control.read_bytes(root + "/receipt.json")
    key = hashlib.sha256(record["request_id"].encode()).hexdigest()
    marker_raw = control.read_bytes("backend/script-activation-" + key + "/activation.json")
    if (json.loads(raw) != record or control.read("preparation-abort/current.json") != record
            or terminal.get("state") != "failed-confirmed" or terminal.get("activation_state") != record["activation_outcome"]
            or terminal.get("preparation_abort_sha256") != hashlib.sha256(raw).hexdigest()
            or hashlib.sha256(receipt_raw).hexdigest() != plan["activation_receipt_sha256"]
            or hashlib.sha256(marker_raw).hexdigest() != plan["marker_sha256"]
            or control.read_bytes("active", optional=True) is not None):
        raise BuildControlError("Held FEM study has no confirmed original helper handoff")
    _assert_exact_absence(plan["helper_id"], "original activation helper")


def verify_frozen_store(state_root, store):
    from docker_volume_dev import _session_host
    from docker_volume_preparation_abort import _run_inventory
    def require(value):
        if not value:
            raise BuildControlError("Frozen FEM study and host store evidence differ")
    root = state_root / "runs/docker-all/session-store"
    run = root / "runs" / store["run_id"]
    require(sorted(entry.name for entry in run.parent.iterdir()) == store["run_ids"] == [run.name]
            and run.resolve(strict=True) == run and _run_inventory(run) == store["run_inventory"])
    documents = {}
    for name in store["run_inventory"]["files"]:
        path = run / name
        raw = _session_host().read_owned_regular(path, maximum=16 * 1024 * 1024)
        require(hashlib.sha256(raw).hexdigest() == store["store_pins"].get(str(path.relative_to(root))))
        if name in ("run_intent.json", "run_catalog.json"):
            documents[name] = json.loads(raw)
    graph = inspect_held_study(root, documents["run_intent.json"], documents["run_catalog.json"], store["lease_task"],
                               cancelled=store.get("mode") == "cancelled_before_spawn")
    require(all(store["study"].get(key) == value for key, value in graph.items()))


def inspect_held_study(root, intent, catalog, lease_task, *, cancelled=False):
    # Also embedded in the probe running inside the original mounted backend.
    import hashlib
    import json
    import os
    import re
    import stat

    def require(condition, message):
        if not condition:
            raise ValueError("Held FEM study: " + message)

    def check_object(digest, limit, *, keep=False):
        require(isinstance(digest, str) and re.fullmatch(r"[a-f0-9]{64}", digest),
                "invalid object digest")
        parent = root / "objects" / "sha256"
        require(parent.resolve(strict=True) == parent, "linked object path")
        descriptor = os.open(parent / digest, os.O_RDONLY | os.O_NOFOLLOW | os.O_NONBLOCK)
        with os.fdopen(descriptor, "rb") as stream:
            before = os.fstat(stream.fileno())
            require(stat.S_ISREG(before.st_mode) and before.st_nlink == 1 and 0 < before.st_size <= limit,
                    "invalid or oversized object")
            hasher = hashlib.sha256()
            payload = bytearray()
            size = 0
            for block in iter(lambda: stream.read(1024 * 1024), b""):
                size += len(block)
                require(size <= before.st_size, "object grew while reading")
                hasher.update(block)
                if keep:
                    payload.extend(block)
            require(size == before.st_size and hasher.hexdigest() == digest, "object digest changed")
            after = os.fstat(stream.fileno())
            current = (parent / digest).lstat()
            require(os.path.samestat(before, after) and os.path.samestat(after, current)
                    and before.st_ctime_ns == after.st_ctime_ns == current.st_ctime_ns
                    and before.st_size == current.st_size and current.st_nlink == 1,
                    "object was replaced while reading")
        return payload

    def unique(pairs):
        result = {}
        for key, value in pairs:
            require(key not in result, "duplicate study object key")
            result[key] = value
        return result

    spec = intent["specification"]
    execution = spec.get("requested_execution", {})
    require(all(execution.get(key) == value for key, value in
                {"backend": "fem", "device": "cpu" if cancelled else "gpu", "mode": "strict", "precision": "double"}.items()),
            "unexpected execution request")
    study_ref = spec.get("study", {})
    plan_sha, catalog_sha = intent.get("study_object_ref"), intent.get("study_catalog_object_ref")
    version = "study_plan.v2" if cancelled else "study_plan.v4"
    require(study_ref.get("plan_version") == version and plan_sha == study_ref.get("plan_sha256")
            and catalog_sha == spec.get("study_catalog_sha256"), "run and specification object references differ")
    plan = json.loads(check_object(plan_sha, 1024 * 1024, keep=True), object_pairs_hook=unique)
    check_object(catalog_sha, 128 * 1024 * 1024)
    require(plan.get("schema_version") == version and plan.get("study_id") == study_ref.get("study_id")
            and isinstance(plan.get("study_id"), str) and bool(plan["study_id"]), "wrong accepted study")
    steps = plan.get("steps")
    if cancelled:
        run_id = intent["run_id"]
        task_id = "task-" + hashlib.sha256((run_id + "\0relax").encode()).hexdigest()
        require(isinstance(steps, list) and len(steps) == 1 and steps[0].get("enabled") is True
                and steps[0].get("step_id") == "relax" and not steps[0].get("completion_dependencies")
                and not steps[0].get("inputs") and steps[0].get("kind") == {"kind": "primitive", "stage_kind": "relax"},
                "expected one manual relax step")
        tasks = catalog.get("tasks", [])
        require(catalog.get("run_id") == run_id and catalog.get("schema_version") == "run_catalog.v1"
                and catalog.get("revision") == 3 and len(tasks) == 1 and tasks[0].get("task_id") == lease_task == task_id
                and tasks[0].get("lifecycle") == "cancelled" and tasks[0].get("artifact_ids") == []
                and tasks[0].get("readiness") == {"state": "blocked", "reason": "accepted_task_awaiting_preparation"},
                "catalog does not identify a single cancelled unprepared task")
        return {"plan_sha256": plan_sha, "catalog_sha256": catalog_sha, "relax_task": task_id,
                "project_id": spec.get("snapshot", {}).get("project_id")}
    require(isinstance(steps, list) and len(steps) == 2, "expected two steps")
    relax, eigen = steps
    for step, kind in [(relax, "relax"), (eigen, "eigenmodes")]:
        require(step.get("enabled") is True and step.get("kind") == {"kind": "primitive", "stage_kind": kind}
                and re.fullmatch(r"script-execution-[0-9a-f]{64}", str(step.get("step_id"))),
                "unexpected step identity or stage")
    handoff = {"data_kind": "artifact", "port_id": "relax_handoff", "required": True,
               "source": {"kind": "step_output", "case_id": "default", "port": "relax_handoff",
                          "step_id": relax["step_id"]}}
    require(relax["step_id"] != eigen["step_id"] and relax.get("completion_dependencies") == []
            and relax.get("inputs") == [] and {"data_kind": "artifact", "port_id": "relax_handoff"} in relax["outputs"]
            and eigen.get("completion_dependencies") == [relax["step_id"]] and eigen.get("inputs") == [handoff],
            "study does not have the original relax to eigenmodes handoff")
    run_id = intent["run_id"]
    require(catalog.get("run_id") == run_id and catalog.get("schema_version") == "run_catalog.v1"
            and type(catalog.get("revision")) is int and catalog["revision"] == 1, "catalog has advanced")
    tasks = catalog.get("tasks")
    require(isinstance(tasks, list) and len(tasks) == 2, "wrong task count")
    for task in tasks:
        require(set(task) == {"task_id", "input_fingerprint", "lifecycle", "readiness", "artifact_ids"}
                and re.fullmatch(r"[0-9a-f]{64}", str(task["input_fingerprint"]))
                and task["lifecycle"] == "accepted" and task["artifact_ids"] == []
                and task["readiness"] == {"state": "blocked", "reason": "accepted_task_awaiting_preparation"},
                "catalog task has changed or acquired outputs")
    task_ids = ["task-" + hashlib.sha256((run_id + "\0" + step["step_id"]).encode()).hexdigest() for step in steps]
    require({task["task_id"] for task in tasks} == set(task_ids) and lease_task == task_ids[1],
            "preparation lease or catalog does not belong to the frozen eigenmodes task")
    return {"plan_sha256": plan_sha, "catalog_sha256": catalog_sha, "relax_task": task_ids[0],
            "eigenmodes_task": task_ids[1], "project_id": spec.get("snapshot", {}).get("project_id")}
