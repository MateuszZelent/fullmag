"""Read-only proof of an early cache write timeout following a completed scheduler retirement."""
from __future__ import annotations

from contextlib import ExitStack, contextmanager
import hashlib
import json
import os
from pathlib import Path, PurePosixPath
import re
import stat
import sys
from types import SimpleNamespace


SCHEMA = "fullmag.retired-cache-timeout-observation.v1"
PROOF = "retired-cache-timeout-proof.json"
ATTEMPT_FILES = {"receipt.json", "build.log", "backend-cache.json", "private-group-storage.json",
                 "shared-storage.json", "cache-maintenance-compose.json"}
ERROR = "Docker observation exceeded its time/output budget during write_bytes (timeout=90s); daemon resources retained"
TOKEN = re.compile(r"[a-f0-9]{32}\Z")
SHA = re.compile(r"[a-f0-9]{64}\Z")
LIMIT = 1024 * 1024
ATTEMPT_KEYS = {
    "attempt", "attempt_limit", "build_data_qualification", "compose_project", "control_volume", "error",
    "filesystem_before", "finished_at", "helper_container", "inputs", "linux_runtime_directories",
    "log_byte_limit", "minimum_free_bytes", "operator_probe_environment", "operator_probe_environment_schema",
    "operator_probe_environment_sha256", "phase", "private_group_storage", "schema", "started_at",
    "state", "state_root", "ui_mode",
}


def require(condition, reason):
    if not condition:
        raise ValueError("Retired cache timeout: " + reason)


def sha(raw):
    return hashlib.sha256(raw).hexdigest()


def token(value):
    require(isinstance(value, str) and TOKEN.fullmatch(value), "invalid attempt token")
    return value


def attempt_entries(names):
    visible = [name for name in names if name != PROOF]
    require(sorted(visible) == sorted(ATTEMPT_FILES), "attempt crossed the cache-only boundary")
    return sorted(visible)


def match_historical_cache(old, fresh, registry, helper):
    require(registry == {"schema": "fullmag.private-group-cache-registry.v1", "state": "ready", "profile": old}
            and isinstance(old.get("group_helper_id"), str) and SHA.fullmatch(old["group_helper_id"])
            and old["group_helper_id"] != helper and fresh == dict(old, group_helper_id=helper),
            "cache registry was replaced or the new cache differs beyond the original helper ID")


def historical_network(pair, name):
    require(set(pair) == {"backend", "frontend"}, "retired pair is incomplete")
    ids = set()
    for service in pair.values():
        networks = service["NetworkSettings"]["Networks"]
        require(service["HostConfig"]["NetworkMode"] == name and set(networks) == {name}
                and networks[name].get("EndpointID") == "" and isinstance(networks[name].get("NetworkID"), str)
                and SHA.fullmatch(networks[name]["NetworkID"]), "retired service network or endpoint differs")
        ids.add(networks[name]["NetworkID"])
    require(len(ids) == 1, "retired services did not share the same network incarnation")
    return ids.pop()


def _json(raw):
    def unique(pairs):
        values = {}
        for key, value in pairs:
            require(key not in values, "duplicate JSON key")
            values[key] = value
        return values
    obj = json.loads(raw, object_pairs_hook=unique,
                     parse_constant=lambda value: require(False, "nonfinite JSON value"))
    require(isinstance(obj, dict), "expected a JSON object")
    return obj


class VolumeTree:
    """Open bounded regular files without following a link in any path component."""
    def __init__(self, base):
        self.base = base

    @contextmanager
    def parent(self, relative):
        path = PurePosixPath(relative)
        require(not path.is_absolute() and bool(path.parts) and str(path) == relative
                and all(part not in (".", "..") and re.fullmatch(r"[a-zA-Z0-9._-]{1,255}", part)
                        for part in path.parts), "invalid volume-relative path")
        flags = os.O_DIRECTORY | os.O_NOFOLLOW | os.O_RDONLY
        with ExitStack() as stack:
            fd = os.open(self.base, flags)
            stack.callback(os.close, fd)
            for part in path.parts[:-1]:
                fd = os.open(part, flags, dir_fd=fd)
                stack.callback(os.close, fd)
            yield fd, path.name

    def read(self, relative):
        with self.parent(relative) as (parent, name):
            fd = os.open(name, os.O_RDONLY | os.O_NOFOLLOW | os.O_NONBLOCK, dir_fd=parent)
            with os.fdopen(fd, "rb") as stream:
                before = os.fstat(fd)
                require(stat.S_ISREG(before.st_mode) and before.st_nlink == 1 and before.st_size <= LIMIT,
                        "unbounded or non-regular file " + relative)
                data = stream.read(LIMIT + 1)
                after = os.stat(name, dir_fd=parent, follow_symlinks=False)
                require((before.st_dev, before.st_ino, before.st_ctime_ns, before.st_mtime_ns, before.st_size)
                        == (after.st_dev, after.st_ino, after.st_ctime_ns, after.st_mtime_ns, len(data))
                        and len(data) <= LIMIT, "record changed while reading " + relative)
                return data

    def directory(self, relative):
        with self.parent(relative) as (parent, name):
            fd = os.open(name, os.O_DIRECTORY | os.O_RDONLY | os.O_NOFOLLOW, dir_fd=parent)
            try:
                info = os.fstat(fd)
                names = []
                with os.scandir(fd) as entries:
                    for entry in entries:
                        require(len(names) < 128, "directory exceeds its evidence budget")
                        mode = entry.stat(follow_symlinks=False).st_mode
                        require(stat.S_ISDIR(mode) or stat.S_ISREG(mode), "unexpected entry type in " + relative)
                        names.append(entry.name)
                return sorted(names), f"{info.st_dev}:{info.st_ino}"
            finally:
                os.close(fd)

    def absent(self, relative):
        try:
            with self.parent(relative) as (parent, name):
                os.stat(name, dir_fd=parent, follow_symlinks=False)
        except FileNotFoundError:
            return
        raise ValueError("Unexpected publication or activation: " + relative)


def volume_snapshot(base, attempt):
    """Run inside the original control container. Keep guest dependencies in the standard library."""
    tree = VolumeTree(base)
    docs, hashes, dirs, inodes = {}, {}, {}, {}
    total = 0

    def record(path, *, document=True):
        nonlocal total
        raw = tree.read(path)
        total += len(raw)
        require(total <= 4 * LIMIT and len(hashes) < 150, "snapshot exceeds its evidence budget")
        hashes[path] = sha(raw)
        if document:
            docs[path] = _json(raw)
        return raw

    def listing(path, expected=None):
        names, inode = tree.directory(path)
        if expected is not None:
            require(names == sorted(expected), "unexpected contents of " + path)
        dirs[path], inodes[path] = names, inode
        return names

    root = "development/attempts/" + token(attempt)
    require(record("active", document=False) == (attempt + "\n").encode(), "original active marker differs")
    for path in ("development/current.json", "group-ledger-generation.json", "backend/group-storage.json",
                 "backend/runtime-provenance.json", "recreate-services/current.json", "recreate-services/verified.json",
                 "stop-scheduler-timeout/current.json", "stop-scheduler-timeout/verified.json", "image-dev/verified.json",
                 "image-backend/verified.json", "toolchain/verified.json"):
        record(path)
    old = token(docs["development/current.json"]["attempt"])
    retire = token(docs["group-ledger-generation.json"]["generation"])
    stop = token(docs["recreate-services/current.json"]["scheduler_timeout_fresh_archive"]["stop_attempt"])
    require(len({old, stop, retire, attempt}) == 4, "operation tokens overlap")
    old_root = "development/attempts/" + old
    retire_root = "recreate-services/attempts/" + retire
    stop_root = "stop-scheduler-timeout/attempts/" + stop
    archive_root = "runtime-archives/" + retire
    require(not any(name.startswith(".publish.") for name in listing("backend")), "unfinished cache publication exists")
    listing("development", ["attempts", "current.json"])
    listing("development/attempts", [old, attempt])
    contents = listing(root)
    if PROOF in contents:
        tree.read(root + "/" + PROOF)  # The publisher separately authenticates these exact bytes.
    dirs[root] = attempt_entries(contents)
    for name in dirs[root]:
        record(root + "/" + name, document=name != "build.log")
    for name in ("receipt.json", "terminal.json", "backend-cache.json", "provenance.json", "backend-build-receipt.json",
                 "cache-maintenance-compose.json", "shared-storage.json", "private-group-storage.json", "compose.json",
                 "readiness-failure.json", "process-failure.json", "group-ledger.json", "group-ledger-attestation.json"):
        record(old_root + "/" + name)
    for name in ("receipt.json", "terminal.json", "runtime-control-archive-intent.json",
                 "runtime-control-archive-terminal.json", "retained-containers.json"):
        record(retire_root + "/" + name)
    for name in ("receipt.json", "terminal.json", "plan.json", "stop-intent.json", "after.json", "stopped-services.json"):
        record(stop_root + "/" + name)
    listing("runtime-archives", [retire])
    listing(archive_root)
    listing("runtime-control", [".fullmag-backend-cache-readback", ".fullmag-toolchain-control-owner.json", "runtime-services"])
    listing("runtime-control/runtime-services", [])
    listing("private/ledger", ["ledger"])
    listing("private/ledger/ledger", [])
    cold = docs[stop_root + "/after.json"]
    owner = archive_root + "/runtime-services/OWNER.json"
    record(owner)
    owner_token = docs[owner]["owner_token"]
    require(isinstance(owner_token, str) and re.fullmatch(r"[a-f0-9]{8}(?:-[a-f0-9]{4}){3}-[a-f0-9]{12}", owner_token),
            "invalid archived service owner token")
    for suffix in ("runtime-service/process-tree.json", "runtime-service/docker-all.json"):
        record(archive_root + "/" + suffix)
    logs = cold["scheduler_log_hashes"]
    role_logs = {role + side + suffix for role in ("compute", "preparation") for side in ("", "-publisher")
                 for suffix in (".stderr.log", ".stdout.jsonl")}
    require(set(logs) == role_logs,
            "unexpected scheduler logs")
    listing(archive_root + "/runtime-services/" + owner_token, role_logs)
    for name in logs:
        record(archive_root + "/runtime-services/" + owner_token + "/" + name, document=False)
    ledger = cold["ledger"]
    ledger_root = archive_root + "/group-ledger"
    require(isinstance(ledger["directories"], list) and len(ledger["directories"]) <= 25
            and isinstance(ledger["files"], dict) and len(ledger["files"]) <= 40, "unbounded ledger")
    paths = [*ledger["directories"], *ledger["files"]]
    require(len(paths) == len(set(paths)), "ambiguous historical ledger entries")
    for directory in ["", *ledger["directories"]]:
        children = [PurePosixPath(path).name for path in paths
                    if str(PurePosixPath(path).parent) == (directory or ".")]
        listing(ledger_root + ("/" + directory if directory else ""), children)
    for name in ledger["files"]:
        record(ledger_root + "/" + name, document=False)
    absent = ["activation", "activation/active", "activation/unresolved.json", "development/verified.json",
              "runtime-control/runtime-service", "runtime-control/runtime-services/OWNER.json",
              *[root + "/" + name for name in ("compose.json", "terminal.json", "group-ledger.json",
                                                "frontend-seed.json", "unknown-receipt.json")]]
    for path in absent:
        tree.absent(path)
    return {"documents": docs, "files_sha256": hashes, "directory_entries": dirs, "directory_inodes": inodes,
            "absent_paths": sorted(absent), "previous": old, "retire": retire, "stop": stop}


def _check_attempt(control, selected, snap, attempt, helper, expected):
    import docker_backend_volume_cache as cache
    import docker_group_storage as storage
    from docker_build_control import canonical
    import docker_shared_build_storage as shared

    docs, hashes = snap["documents"], snap["files_sha256"]
    root = "development/attempts/" + attempt + "/"
    old = "development/attempts/" + snap["previous"] + "/"
    receipt = docs[root + "receipt.json"]
    identity = control.identity
    inputs = receipt["inputs"]
    require(hashes[root + "receipt.json"] == expected and set(receipt) == ATTEMPT_KEYS
            and receipt["schema"] == "fullmag.docker-build-operation.v1" and receipt["phase"] == "development"
            and receipt["state"] == "outcome-unknown-resources-retained" and receipt["error"] == ERROR
            and receipt["attempt"] == attempt and receipt["helper_container"] == "fullmag-control-" + attempt
            and receipt["compose_project"] == control.project and receipt["control_volume"] == control.volume
            and receipt["ui_mode"] == "gui" and receipt["private_group_storage"] == "group-volume-v1"
            and set(inputs) == {"source_root", "source_project_id", "source_worktree_id", "source_checkout_kind", "device_access",
                                "gpu_access_requested", "gpu_preflight", "image_id", "native_contracts", "ui_mode",
                                "operator_probe_environment", "operator_probe_environment_schema", "operator_probe_environment_sha256"}
            and inputs.get("source_root") == identity["source_root"] == str(selected)
            and inputs.get("source_project_id") == identity["project_id"]
            and inputs.get("source_worktree_id") == identity["worktree_id"]
            and inputs.get("source_checkout_kind") == identity["checkout_kind"] == "worktree"
            and docs["recreate-services/current.json"]["finished_at"] <= receipt["started_at"] <= receipt["finished_at"]
            and receipt["build_data_qualification"] == "NOT VERIFIED"
            and hashes[root + "build.log"] == sha(b""), "wrong receipt, scope, lease, or failure boundary")
    require(docs[root + "private-group-storage.json"] == storage.owner_manifest(control, selected),
            "private storage owner differs from selected group")
    fresh, previous = docs[root + "backend-cache.json"], docs[old + "backend-cache.json"]
    registry = docs["backend/group-storage.json"]
    match_historical_cache(previous, fresh, registry, helper)
    require(hashes["backend/group-storage.json"] == sha(canonical(registry) + b"\n"),
            "historical cache registry lost its exact writer representation")
    for name in ("private-group-storage.json", "shared-storage.json", "cache-maintenance-compose.json"):
        require(hashes[old + name] == hashes[root + name], "historical cache inputs differ: " + name)
    require(fresh.get("schema") == cache.SCHEMA and fresh.get("state") == "ready" and fresh.get("group_volume") is True
            and fresh.get("control_namespace") == control.namespace == "" and fresh.get("control_project") == control.project
            and fresh.get("worktree_id") == identity["worktree_id"]
            and fresh["volume_names"]["control"] == fresh["volume_names"]["build"] == control.volume
            and fresh["volume_names"]["package"] != control.volume and fresh.get("build_subpath") == "private/backend"
            and fresh.get("runtime_image_id") == inputs["image_id"], "wrong cache profile or private volume")
    require(fresh == cache.validate(fresh, fresh["volume_documents"], fresh["maintenance_receipt"], [])
            and docs[root + "cache-maintenance-compose.json"] == dict(cache.maintenance_overlay(fresh), name=control.project),
            "backend maintenance evidence or overlay differs")
    shared_proof = docs[root + "shared-storage.json"]
    require(shared_proof == {"schema": shared.SCHEMA, "project_id": fresh["project_id"],
            "volumes": shared.volume_descriptors(fresh["project_id"]),
            "initialization": shared.validate_initializer_receipt(shared_proof["initialization"], fresh["unit_key"])},
            "shared initializer differs")
    for phase, image in (("image-dev", control.image), ("image-backend", inputs["image_id"]),
                         ("toolchain", fresh["toolchain_image_id"])):
        image_receipt = docs[phase + "/verified.json"]
        require(image_receipt.get("phase") == phase and image_receipt.get("state") == "succeeded"
                and image_receipt.get("compose_project") == control.project and image_receipt.get("control_volume") == control.volume
                and image_receipt.get("image_id") == image, "unverified operation image for " + phase)
    return inputs["image_id"]


def _check_history(control, selected, snap, expected_archive, image):
    from docker_build_control import canonical
    from docker_volume_empty_api_abort import service_pin
    from docker_volume_fresh_runtime import pinned_group_archive
    from docker_volume_scheduler_timeout_probe import validate_transition
    from docker_volume_scheduler_timeout_stop import stop_intent
    from docker_volume_stop_diagnostic import _port_matches

    docs, hashes = snap["documents"], snap["files_sha256"]
    previous, retirement, stopped = snap["previous"], snap["retire"], snap["stop"]
    old = "development/attempts/" + previous + "/"
    retire = "recreate-services/attempts/" + retirement + "/"
    stop = "stop-scheduler-timeout/attempts/" + stopped + "/"
    archive_root = "runtime-archives/" + retirement
    for phase, root, attempt, state in (("development", old, previous, "failed-confirmed"),
                                       ("recreate-services", retire, retirement, "succeeded"),
                                       ("stop-scheduler-timeout", stop, stopped, "succeeded")):
        row = docs[root + "terminal.json"]
        require(row.get("schema") == "fullmag.docker-build-operation.v1" and row.get("phase") == phase
                and row.get("state") == state and row.get("attempt") == attempt
                and row.get("compose_project") == control.project and row.get("control_volume") == control.volume
                and hashes[root + "receipt.json"] == hashes[root + "terminal.json"] == hashes[phase + "/current.json"]
                and (phase == "development" or hashes[phase + "/verified.json"] == hashes[phase + "/current.json"]),
                "retained original terminal or publication differs: " + phase)
    old_receipt, retirement_receipt, stop_receipt = (docs[path + "terminal.json"] for path in (old, retire, stop))
    archive = docs[retire + "runtime-control-archive-terminal.json"]
    archive_intent = docs[retire + "runtime-control-archive-intent.json"]
    plan = docs[stop + "plan.json"]
    cold = docs[stop + "after.json"]
    services = docs[stop + "stopped-services.json"]
    retained = docs[retire + "retained-containers.json"]
    ids = {role: row["Id"] for role, row in services.items()}
    require(set(ids) == {"backend", "frontend"} and len(set(ids.values())) == 2
            and all(isinstance(cid, str) and SHA.fullmatch(cid) for cid in ids.values()), "invalid retired service IDs")
    require(hashes[retire + "runtime-control-archive-terminal.json"] == expected_archive
            and archive.get("schema") == "fullmag.docker-fresh-runtime-archive-terminal.v1"
            and archive.get("control_volume") == control.volume and archive.get("control_namespace") == ""
            and archive.get("preserved_group_ledger_subpath") == "private/ledger"
            and archive.get("removed_containers") == archive_intent.get("removed_containers") == ids
            and archive_intent.get("operation_attempt") == retirement and archive_intent.get("source_root") == str(selected)
            and archive.get("intent_sha256") == hashes[retire + "runtime-control-archive-intent.json"]
            and retirement_receipt.get("runtime_control_archive") == archive and retirement_receipt.get("retire_only") is True
            and retirement_receipt.get("fresh_state") is True and sorted(retirement_receipt["removed_containers"]) == sorted(ids.values()),
            "archive is not the exact completed retire-only transition")
    view = SimpleNamespace(project=control.project, volume=control.volume, namespace="", read=docs.__getitem__)
    require(pinned_group_archive(view, docs["group-ledger-generation.json"]) == archive, "ledger generation differs")
    for path, key in ((archive_root, "archived_runtime_control"), (archive_root + "/group-ledger", "archived_group_ledger"),
                      ("runtime-control", "fresh_runtime_control"), ("runtime-control/runtime-services", "fresh_runtime_services"),
                      ("private/ledger", "fresh_group_ledger_role"), ("private/ledger/ledger", "fresh_group_ledger")):
        require(snap["directory_inodes"][path] == archive[key + "_device_inode"], "archive directory changed: " + path)
    proof = retirement_receipt["scheduler_timeout_fresh_archive"]
    require(proof == {"schema": "fullmag.scheduler-timeout-fresh-state.v1", "stop_attempt": stopped,
            "stop_terminal_sha256": hashes[stop + "terminal.json"], "plan_sha256": plan["plan_sha256"],
            "process_outcome": "shutdown_unknown", "native_owner": "failed"}
            and retirement_receipt["inputs"]["scheduler_timeout_stop"] == {"attempt": stopped, "sha256": proof["stop_terminal_sha256"]}
            and retirement_receipt["inputs"]["attempt"] == previous
            and retirement_receipt["inputs"]["config_sha256"] == old_receipt["config_sha256"]
            and old_receipt["backend_container"] == ids["backend"] and old_receipt["frontend_container"] == ids["frontend"],
            "retired development or scheduler stop differs")
    scope = plan["scope"]
    _port_matches(docs[old + "compose.json"], scope["frontend_port"])
    require(old_receipt["finished_at"] <= stop_receipt["started_at"] <= stop_receipt["finished_at"]
            <= retirement_receipt["started_at"] <= retirement_receipt["finished_at"],
            "retirement did not follow the original failed development and its stop")
    require(plan["schema"] == "fullmag.scheduler-timeout-stop-plan.v1" and plan["plan_sha256"] ==
            sha(canonical({k: v for k, v in plan.items() if k != "plan_sha256"})) == stop_receipt["plan_sha256"]
            and scope == {"compose_project": control.project, "control_volume": control.volume, "control_namespace": "",
                "namespace_registry_sha256": None, "source_root": str(selected), "development_attempt": previous,
                "frontend_port": scope["frontend_port"], "config_sha256": old_receipt["config_sha256"]}
            and old_receipt["inputs"]["source_root"] == str(selected)
            and sha(canonical(docs[old + "compose.json"])) == scope["config_sha256"] == stop_receipt["config_sha256"]
            and stop_receipt["owner_state"] == "failed" and stop_receipt["process_outcome"] == "shutdown_unknown"
            and stop_receipt["scheduler_timeout_stopped"] is True and stop_receipt["stop_applied"] is True
            and stop_receipt["inputs"]["preview_only"] is False and stop_receipt["inputs"]["scheduler_timeout"] is True
            and stop_receipt["inputs"]["attempt"] == previous and stop_receipt["inputs"]["source_root"] == str(selected)
            and stop_receipt.get("solve_replayed") is False and stop_receipt.get("data_deleted") is False
            and plan["image_id"] == stop_receipt["image_id"] == image, "invalid stop plan, provenance, or failure claim")
    for file, key in (("terminal.json", "development_terminal_sha256"), ("compose.json", "compose_raw_sha256"),
                      ("process-failure.json", "process_failure_sha256"), ("readiness-failure.json", "readiness_failure_sha256"),
                      ("private-group-storage.json", "private_group_storage_sha256"), ("group-ledger.json", "group_ledger_sha256"),
                      ("group-ledger-attestation.json", "ledger_attestation_sha256")):
        require(hashes[old + file] == plan[key], "old development evidence changed: " + file)
    original_helper = stop_receipt["helper_container_id"]
    intent = stop_intent(scope, stopped, original_helper, plan["plan_sha256"], image, ids)
    require(isinstance(original_helper, str) and SHA.fullmatch(original_helper) and docs[stop + "stop-intent.json"] == intent
            and hashes[stop + "stop-intent.json"] == sha(canonical(intent) + b"\n") == stop_receipt["stop_intent_sha256"]
            and hashes[stop + "stopped-services.json"] == stop_receipt["stopped_services_sha256"]
            and hashes[stop + "after.json"] == stop_receipt["after_sha256"], "after-state or stop intent differs")
    validate_transition(plan["guest"], cold, image)
    for role, row in services.items():
        state = row["State"]
        require(service_pin(row) == service_pin(retained[role]) == plan["services"][role] and row.get("RestartCount") == 0
                and state["Status"] == "exited" and state["Running"] is False and state["Pid"] == 0
                and state["ExitCode"] == (1 if role == "backend" else 0)
                and not any(state.get(k) for k in ("Paused", "Dead", "Restarting", "OOMKilled"))
                and state == retained[role]["State"] and row["Image"] == image,
                "retirement did not preserve the stopped " + role + " incarnation")
    network_name = control.identity["network_name"]
    network_id = historical_network(services, network_name)
    require(historical_network(retained, network_name) == network_id, "archive and stop network IDs differ")
    _check_archive_records(docs, hashes, archive_root, old, ids, cold)
    return ids, network_id


def _check_archive_records(docs, hashes, archive_root, old, ids, cold):
    archived = archive_root + "/"
    require(hashes[archived + "runtime-services/OWNER.json"] == cold["owner_sha256"]
            and hashes[archived + "runtime-service/process-tree.json"] == cold["process_sha256"]
            and docs[archived + "runtime-service/process-tree.json"] == cold["process"]
            and hashes[archived + "runtime-service/docker-all.json"] == cold["config_sha256"]
            and cold["ledger"]["reservation_count"] == 0 and cold["backend_id"] == ids["backend"]
            and hashes[old + "provenance.json"] == hashes["backend/runtime-provenance.json"]
            and docs["backend/runtime-provenance.json"]["commit"] == cold["build_commit"]
            and docs["backend/runtime-provenance.json"]["source_snapshot_sha256"] == cold["source_snapshot_sha256"]
            and hashes[old + "provenance.json"] == cold["package"]["runtime_provenance_sha256"]
            and docs["backend/runtime-provenance.json"]["build_receipt_sha256"] == cold["package"]["build_receipt_sha256"]
            == hashes[old + "backend-build-receipt.json"],
            "historic owner, process, package or ledger differs")
    owner_log_path = archived + "runtime-services/" + docs[archived + "runtime-services/OWNER.json"]["owner_token"] + "/"
    for prefix, records in ((owner_log_path, cold["scheduler_log_hashes"]), (archived + "group-ledger/", cold["ledger"]["files"])):
        require(all(hashes[prefix + name] == expected for name, expected in records.items()), "archived file changed")


def _host(control, attempt, helper, removed_ids=()):
    from docker_build_control import docker_capture
    from docker_compose_identity import source_labels
    from docker_volume_activation_reconcile import _validate_helper_logged
    from docker_volume_network_failure_reconcile import _container_inventory, _control_volume_evidence, validate_container_inventory
    from docker_volume_offline_reconcile import _validate_private_network

    name = "fullmag-control-" + attempt
    seed = {"receipt": {"attempt": attempt, "phase": "development", "helper_container": name}}
    require(control._inspect_operation_helper(seed, expected_id=helper) == helper, "original control-helper ID changed")
    logs = _validate_helper_logged(helper)
    require(logs == "READY\nLOGGED\n", "expected sole READY and LOGGED acknowledgements")
    volume = _control_volume_evidence(control)
    rows = _container_inventory()
    require(not set(removed_ids).intersection(row["Id"] for row in rows), "a retired container ID is present")
    selected_rows = validate_container_inventory(rows, helper_id=helper, helper_name=name, project=control.project,
        network_name=control.identity["network_name"], identity=control.identity, control_volume=control.volume,
        control_mountpoint=volume["control_volume_mountpoint"])
    active = next(row for row in rows if row["Id"] == helper)
    require(active.get("ExecIDs") in (None, []), "an active exec remains on the original helper")
    require(active["Image"] == control.image and active.get("RestartCount") == 0
            and not any(active["State"].get(k) for k in ("Paused", "Dead", "Restarting")), "helper was replaced or restarted")
    network_name = control.identity["network_name"]
    network_rows = json.loads(docker_capture("network", "inspect", network_name).stdout)
    require(isinstance(network_rows, list) and len(network_rows) == 1, "ambiguous group network")
    row = network_rows[0]
    require(isinstance(row.get("Containers"), dict) and not row["Containers"] and row.get("Scope") == "local"
            and all(row.get("Labels", {}).get(k) == v for k, v in source_labels(control.identity).items()),
            "network has an endpoint, a different source, or unsupported scope")
    network = _validate_private_network(row, project=control.project, network_name=network_name,
                                        expected_network_label="fullmag", allowed_ids=set())
    return {"network": network, "consumers": selected_rows, "helper_log_sha256": sha(logs.encode()),
            "volume_fingerprint": volume["control_volume_fingerprint"]}


def _source(control, selected):
    from fullmag_storage import git

    require(Path(selected).absolute() == Path(selected).resolve(strict=True)
            and str(selected) == control.identity["source_root"] and control.namespace == ""
            and not control.namespace_registry_sha256, "unsupported source, namespace, or ledger")
    commit = git(selected, "rev-parse", "HEAD")
    require(isinstance(commit, str) and re.fullmatch(r"[a-f0-9]{40}", commit)
            and not git(selected, "--no-optional-locks", "status", "--porcelain", "--untracked-files=normal"),
            "source HEAD is invalid or checkout changed")
    return commit


def observe(control, selected, attempt, helper_id, expected_receipt_sha256, expected_archive_sha256):
    """Observe the original leased, LOGGED helper. Return only immutable pins and the expected absences."""
    from docker_build_control import BuildControlError, canonical, docker_capture
    from docker_backend_volume_cache import BackendVolumeCacheError
    from docker_shared_build_storage import SharedBuildStorageError
    from fullmag_storage import StorageError

    try:
        token(attempt)
        require(all(isinstance(value, str) and SHA.fullmatch(value) for value in
                    (helper_id, expected_receipt_sha256, expected_archive_sha256)), "invalid operator digest or helper")
        head = _source(control, selected)
        host = _host(control, attempt, helper_id)
        code = Path(__file__).read_bytes()
        result = docker_capture("exec", "--user", "65532:65532", "-i", helper_id, "python3", "-I", "-B", "-", attempt,
                                data=code, timeout=60)
        snap = _json(result.stdout)
        image = _check_attempt(control, selected, snap, attempt, helper_id, expected_receipt_sha256)
        ids, network_id = _check_history(control, selected, snap, expected_archive_sha256, image)
        require(host["network"]["id"] == network_id and host == _host(control, attempt, helper_id, ids.values())
                and head == _source(control, selected), "live consumer, network or source changed across observation")
        body = {"schema": SCHEMA, "attempt": attempt, "compose_project": control.project,
                "control_volume": control.volume, "source_root": str(selected), "source_commit": head,
                "helper_container_id": helper_id, "helper_image": control.image, "receipt_sha256": expected_receipt_sha256,
                "archive_sha256": expected_archive_sha256, "archive_attempt": snap["retire"], "stop_attempt": snap["stop"],
                "previous_development_attempt": snap["previous"],
                "previous_source_commit": snap["documents"]["backend/runtime-provenance.json"]["commit"],
                "previous_source_snapshot_sha256": snap["documents"]["backend/runtime-provenance.json"]["source_snapshot_sha256"],
                "retired_services": ids, "probe_sha256": sha(code), **host,
                **{k: snap[k] for k in ("files_sha256", "directory_entries", "directory_inodes", "absent_paths")}}
        return {**body, "plan_sha256": sha(canonical(body))}
    except (ValueError, KeyError, TypeError, OSError, BackendVolumeCacheError, SharedBuildStorageError, StorageError) as exc:
        raise BuildControlError(str(exc)) from exc


if __name__ == "__main__":
    try:
        require(len(sys.argv) == 2, "expected the pinned development attempt")
        print(json.dumps(volume_snapshot(Path("/control"), sys.argv[1]), separators=(",", ":"), sort_keys=True))
    except (OSError, ValueError, TypeError, KeyError) as error:
        print(str(error), file=sys.stderr)
        sys.exit(1)
