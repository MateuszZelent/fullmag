#!/usr/bin/env python3
"""Close one initial DEV attempt after Compose exhausted every network pool.

Preview is read-only. Apply publishes only a failure receipt after the source
identity, exact Compose failure, and absent resources have been re-observed.
Normally the original BuildControl helper releases its active marker. Explicit
absent-helper recovery instead requires a free operation lock and lets an
image-owned failure transaction release only that exact orphaned marker.
"""
from __future__ import annotations

import argparse
import base64
from copy import deepcopy
import json
from pathlib import Path, PurePosixPath
import re
import time
import uuid

from docker_build_control import (
    BuildControl,
    BuildControlError,
    bounded_capture,
    canonical,
    docker_capture,
    toolchain_configuration,
)
from docker_compose_identity import source_labels
from docker_volume_activation_reconcile import (
    _probe_helper_absence,
    _validate_helper,
    _validate_helper_logged,
)
from docker_volume_reconcile import digest, fingerprint, read_raw, require

SCHEMA = "fullmag.docker-development-network-failure-reconciliation.v1"
NVML_PRESTART_SCHEMA = "fullmag.docker-development-nvml-prestart.v1"
PUBLICATION_TIMEOUT_SCHEMA = "fullmag.docker-development-publication-timeout.v1"
RECREATED_WRITE_SCHEMA = "fullmag.docker-development-recreated-service-pin-timeout.v1"
TOKEN = re.compile(r"[0-9a-f]{32}\Z")
SHA = re.compile(r"[0-9a-f]{64}\Z")
MAX_CONTAINERS = 4096
MAX_INSPECT_BATCH = 64
POOL_ERROR = "all predefined address pools have been fully subnetted"


def _require_sha(value: object, label: str) -> str:
    require(isinstance(value, str) and SHA.fullmatch(value) is not None,
            label + " must be a lowercase SHA-256")
    return value


def _json(raw: bytes, label: str) -> dict[str, object]:
    try:
        value = json.loads(raw.decode("utf-8"))
    except (UnicodeDecodeError, json.JSONDecodeError) as error:
        raise BuildControlError(label + " is not valid UTF-8 JSON") from error
    require(isinstance(value, dict), label + " is not an object")
    return value


def validate_pool_failure(error: object, network_name: str, project: str) -> str:
    """Accept only the exact recorded Compose pool-exhaustion output."""
    require(isinstance(error, str) and error and len(error) <= 8192,
            "Original Compose error is absent or exceeds its bound")
    lines = [line.strip() for line in error.splitlines() if line.strip()]
    require(lines, "Original Compose error has no diagnostic lines")
    failure = "Error response from daemon: " + POOL_ERROR
    terminal = f"failed to create network {network_name}: {failure}"
    expected = [
        f"Network {network_name} Creating",
        f"Network {network_name} Creating",
        f"Network {network_name} Error {failure}",
        f"network:fullmag failed to create network {network_name}: {failure}",
        f"Container {project}-backend-1 Creating",
        terminal,
    ]
    # Compose may retire this same private network before retrying creation.
    # Keep the removal prefix exact; resource absence is independently fenced
    # by _observe before any failure-only reconciliation is published.
    removed = [f"Network {network_name} Removing", f"Network {network_name} Removed"]
    if lines[:2] == removed:
        lines = lines[2:]
    # Compose may reject the network before announcing backend creation. Both
    # exact sequences are fenced by independent service/network absence checks.
    before_container_creation = expected[:4] + expected[5:]
    # Compose 5.7.1 can print the failed resource in a compact progress line.
    compact = [f"Network {network_name} Creating", f"Network {network_name} {terminal}", terminal]
    require(lines in (expected, before_container_creation, compact),
            "Original Compose output differs from the exact observed address-pool failure")
    require(not re.search(r"\b(?:Created|Started|Running|Done)\b", error, re.IGNORECASE),
            "Compose output includes a successful creation or start")
    return terminal


def validate_network_absence(returncode: int, stdout: bytes, stderr: bytes, network_name: str) -> str:
    """Authenticate only Docker's exact network-not-found responses."""
    require(returncode == 1, "Network inspect did not return the canonical absent status")
    try:
        standard_output = json.loads(stdout.decode("utf-8", "strict"))
        text = stderr.decode("utf-8", "strict").strip()
    except UnicodeDecodeError as error:
        raise BuildControlError("Network inspect error is not UTF-8") from error
    except json.JSONDecodeError as error:
        raise BuildControlError("Network inspect stdout is not authoritative JSON") from error
    require(standard_output == [], "Docker returned a network despite its not-found error")
    accepted = {
        f"Error response from daemon: network {network_name} not found",
        f"Error: No such network: {network_name}",
    }
    require(text in accepted, "Network absence is not an exact daemon not-found response")
    return text


def validate_initial_receipt(
    receipt: object,
    *,
    attempt: str,
    project: str,
    volume: str,
    identity: dict[str, str],
    network_name: str,
) -> str:
    require(isinstance(receipt, dict), "Original development receipt is malformed")
    require(receipt.get("schema") == "fullmag.docker-build-operation.v1"
            and receipt.get("phase") == "development"
            and receipt.get("state") == "outcome-unknown-resources-retained"
            and receipt.get("attempt") == attempt
            and receipt.get("compose_project") == project
            and receipt.get("control_volume") == volume
            and receipt.get("helper_container") == "fullmag-control-" + attempt,
            "Only the exact unknown initial development operation is admissible")
    inputs = receipt.get("inputs")
    require(isinstance(inputs, dict)
            and inputs.get("source_root") == identity["source_root"]
            and inputs.get("source_project_id") == identity["project_id"]
            and inputs.get("source_worktree_id") == identity["worktree_id"]
            and inputs.get("source_checkout_kind") == identity["checkout_kind"],
            "Original development source identity differs from the selected checkout")
    # These fields are only written after Compose has returned both services and
    # package publication has progressed. The deterministic up failure cannot
    # be reconciled if any such success evidence exists.
    forbidden = {
        "backend_container_id", "frontend_container_id", "backend_started_at",
        "backend_build_receipt_sha256", "backend_package_cache_hit", "startup",
        "url", "config_sha256", "backend_build_receipt", "provenance",
    }
    require(not (forbidden & set(receipt)),
            "Original receipt crossed a backend/frontend creation or publication boundary")
    return validate_pool_failure(receipt.get("error"), network_name, project)


def validate_container_inventory(
    documents: list[dict[str, object]],
    *,
    helper_id: str | None,
    helper_name: str,
    project: str,
    network_name: str,
    identity: dict[str, str],
    control_volume: str,
    control_mountpoint: str,
) -> list[dict[str, object]]:
    """Exclude consumers of the group metadata changed by this failure-only CAS."""
    control_path = _control_mountpoint(control_mountpoint)
    labels_expected = source_labels(identity)
    observed: list[dict[str, object]] = []
    helper_matches = 0
    for document in documents:
        identifier = document.get("Id")
        name = str(document.get("Name") or "").removeprefix("/")
        config = document.get("Config")
        labels = config.get("Labels") if isinstance(config, dict) else None
        labels = labels if isinstance(labels, dict) else {}
        host = document.get("HostConfig")
        host = host if isinstance(host, dict) else {}
        state = document.get("State")
        state = state if isinstance(state, dict) else {}
        network_settings = document.get("NetworkSettings")
        networks = network_settings.get("Networks") if isinstance(network_settings, dict) else None
        require(isinstance(identifier, str) and re.fullmatch(r"[0-9a-f]{64}", identifier),
                "Container inventory contains an invalid identity")
        require(isinstance(networks, dict), "Container network attachments are incomplete")
        require(network_name not in networks,
                "A container still references the expected private network")

        is_helper = identifier == helper_id or name == helper_name
        is_selected = (
            labels.get("com.docker.compose.project") == project
            or labels.get("org.fullmag.compose.project") == project
            or all(labels.get(key) == value for key, value in labels_expected.items())
            or name.startswith(project + "-")
            or name.startswith(project + "_")
        )
        if is_helper:
            require(helper_id is not None and identifier == helper_id and name == helper_name
                    and labels.get("com.docker.compose.project") == project
                    and labels.get("com.docker.compose.service") == "build-control"
                    and all(labels.get(key) == value for key, value in labels_expected.items())
                    and state.get("Running") is True and host.get("NetworkMode") == "none",
                    "The selected BuildControl helper differs from its authenticated identity")
            helper_matches += 1
            observed.append({"id": identifier, "name": name, "service": "build-control"})
        elif is_selected:
            raise BuildControlError("A selected-group service or application consumer remains present")
        else:
            mounts = document.get("Mounts")
            require(isinstance(mounts, list) and all(isinstance(m, dict) for m in mounts),
                    "Foreign container mount inventory is incomplete")
            for mount in mounts:
                require(mount.get("Name") != control_volume,
                        "A foreign container consumes this group's control volume")
                if mount.get("Type") != "bind":
                    continue
                source = mount.get("Source")
                require(isinstance(source, str) and source and len(source) <= 32768
                        and not any(ord(char) < 32 or ord(char) == 127 for char in source),
                        "Foreign bind source metadata is incomplete")
                # Only literal daemon paths can directly expose this local
                # Docker volume. Other source binds are outside the records
                # mutated here; checkout retirement has its own admission.
                if source.startswith("/") and not source.startswith("//"):
                    path = PurePosixPath(source)
                    require(str(path) == source and ".." not in path.parts,
                            "Foreign daemon bind source is not canonical")
                    require(path != control_path and path not in control_path.parents
                            and control_path not in path.parents,
                            "A foreign daemon bind exposes this group's control volume")
    require(helper_matches == (0 if helper_id is None else 1),
            "The exact BuildControl helper is not the sole selected-group container")
    return sorted(observed, key=canonical)


def validate_initial_artifacts(attempts: list[tuple[str, str]], attempt: str) -> None:
    require(attempts == [(attempt, "d")],
            "Initial-only proof failed: development attempt inventory is not exactly the target attempt")


def validate_absent_publications(values: dict[str, bytes | None], attempt: str) -> None:
    required = {
        "development/current.json",
        "development/verified.json",
        "development/attempts/" + attempt + "/terminal.json",
        "backend/runtime-provenance.json",
        "runtime-control/runtime-services/OWNER.json",
        "runtime-control/runtime-service/process-tree.json",
    }
    require(set(values) == required, "Initial publication inventory is incomplete")
    require(all(value is None for value in values.values()),
            "A current, terminal, runtime provenance, or prior-owner publication exists")


def _attempt_inventory_script(control: BuildControl, *, phase: str = "development") -> str:
    require(phase in ("development", "image-backend"), "Unsupported attempt inventory")
    path = control.path(phase + "/attempts")
    return (
        f"test ! -L '{path}'; test -d '{path}'; test \"$(readlink -f '{path}')\" = '{path}'; "
        f"find '{path}' -mindepth 1 -maxdepth 1 -printf '%f\\t%y\\n' | LC_ALL=C sort"
    )


def _container_inventory() -> list[dict[str, object]]:
    for retry in range(3):
        try:
            return _inspect_inventory_snapshot()
        except BuildControlError as error:
            # A short-lived foreign helper may disappear between ps and inspect.
            # Retry the full snapshot, including previously inspected batches.
            if retry == 2 or not re.fullmatch(r"error: no such object: [0-9a-f]{64}", str(error)):
                raise
    raise AssertionError("Container inventory retry exhausted")


def _inspect_inventory_snapshot() -> list[dict[str, object]]:
    listed = docker_capture("ps", "--all", "--no-trunc", "--format", "{{.ID}} {{.Names}}")
    rows = listed.stdout.decode("utf-8", "strict").splitlines()
    require(len(rows) <= MAX_CONTAINERS, "Full Docker container inventory exceeded its bound")
    ordered: list[str] = []
    for row in rows:
        parts = row.split(maxsplit=1)
        require(len(parts) == 2 and re.fullmatch(r"[0-9a-f]{64}", parts[0]),
                "Full Docker container inventory is malformed")
        ordered.append(parts[0])
    require(len(set(ordered)) == len(ordered), "Full Docker container inventory contains duplicates")
    documents: list[dict[str, object]] = []
    for index in range(0, len(ordered), MAX_INSPECT_BATCH):
        batch = ordered[index:index + MAX_INSPECT_BATCH]
        result = docker_capture("inspect", *batch)
        try:
            rows = json.loads(result.stdout)
        except (UnicodeDecodeError, json.JSONDecodeError) as error:
            raise BuildControlError("Full Docker container inspection is invalid JSON") from error
        require(isinstance(rows, list) and len(rows) == len(batch)
                and all(isinstance(item, dict) for item in rows),
                "Full Docker container inspection is incomplete")
        require(sorted(str(item.get("Id")) for item in rows) == sorted(batch),
                "Full Docker inspection returned different container IDs")
        documents.extend(rows)
    return documents


def _control_mountpoint(value: object) -> PurePosixPath:
    require(isinstance(value, str) and 1 < len(value) <= 4096
            and value.startswith("/") and not value.startswith("//")
            and chr(92) not in value
            and not any(ord(char) < 32 or ord(char) == 127 for char in value),
            "Control volume daemon mountpoint is invalid")
    path = PurePosixPath(value)
    require(str(path) == value and ".." not in path.parts,
            "Control volume daemon mountpoint is not canonical")
    return path


def _control_volume_evidence(control: BuildControl) -> dict[str, object]:
    inspected = docker_capture("volume", "inspect", control.volume)
    try:
        volumes = json.loads(inspected.stdout)
    except (UnicodeDecodeError, json.JSONDecodeError) as error:
        raise BuildControlError("Control volume inspection is not valid JSON") from error
    require(isinstance(volumes, list) and len(volumes) == 1 and isinstance(volumes[0], dict),
            "Control volume identity is ambiguous")
    volume = volumes[0]
    require(volume.get("Name") == control.volume and volume.get("Driver") == "local"
            and not volume.get("Options") and isinstance(volume.get("Labels"), dict)
            and all(volume["Labels"].get(key) == value for key, value in control.shared_labels.items()),
            "Control volume ownership or driver differs")
    mountpoint = str(_control_mountpoint(volume.get("Mountpoint")))
    return {"control_volume_fingerprint": digest(canonical(volume)),
            "control_volume_mountpoint": mountpoint}


def _absent_helper_evidence(control: BuildControl, helper_name: str) -> dict[str, object]:
    """Authenticate an orphan without replacing its owner or changing the volume."""
    absence_sha = _probe_helper_absence(helper_name)
    require(absence_sha is not None,
            "Absent-helper recovery requires the original helper to be absent, including stopped containers")
    volume_evidence = _control_volume_evidence(control)
    operation_lock = control.path("operation.lock")
    lock_probe = (
        f"test ! -L '{operation_lock}'; test -f '{operation_lock}'; "
        f"test $(stat -c %h '{operation_lock}') = 1; "
        f"exec 8<'{operation_lock}'; flock -n 8; "
        f"test \"$(stat -Lc '%d:%i' /proc/self/fd/8)\" = \"$(stat -Lc '%d:%i' '{operation_lock}')\"; "
        f"stat -Lc '%d:%i' '{operation_lock}'"
    )
    locked = bounded_capture(control.helper_args(lock_probe), data=b"", timeout=60)
    require(locked.returncode == 0,
            "Orphaned operation lock is occupied or cannot be authenticated; preserve the active marker")
    lock_identity = locked.stdout.decode("utf-8", "strict").strip()
    require(re.fullmatch(r"[0-9]+:[0-9]+", lock_identity) is not None,
            "Orphaned operation lock identity is invalid")
    return {
        "helper_state": "absent-confirmed",
        "helper_absence_probe_sha256": absence_sha,
        **volume_evidence,
        "operation_lock_identity": lock_identity,
    }


def _observe(control: BuildControl, identity: dict[str, str], args: argparse.Namespace,
             *, allowed_archive: bytes | None = None) -> dict[str, object]:
    require(docker_capture("info", "--format", "{{.ID}}").stdout.decode().strip() == args.engine_id,
            "Docker engine identity differs from the operator pin")
    helper_name = "fullmag-control-" + args.attempt
    absent_evidence = (_absent_helper_evidence(control, helper_name)
                       if getattr(args, "recover_absent_helper", False)
                       else _control_volume_evidence(control))
    root = "development/attempts/" + args.attempt
    original_raw = read_raw(control, root + "/receipt.json")
    require(digest(original_raw) == args.receipt_sha256, "Original receipt digest differs from the operator pin")
    original = _json(original_raw, "Original development receipt")
    network_name = identity["network_name"]
    pool_error = validate_initial_receipt(
        original, attempt=args.attempt, project=control.project, volume=control.volume,
        identity=identity, network_name=network_name,
    )
    require(original.get("compose_preflight") == "PASS",
            "Original Compose preflight did not reach the known network-creation boundary")
    compose_raw = read_raw(control, root + "/compose.json")
    require(digest(compose_raw) == args.compose_sha256, "Original Compose document differs from the operator pin")
    compose = _json(compose_raw, "Original Compose document")
    networks = compose.get("networks")
    services = compose.get("services")
    require(compose.get("name") == control.project and isinstance(services, dict)
            and set(services) == {"backend", "frontend"}
            and isinstance(networks, dict) and set(networks) == {"fullmag"}
            and networks["fullmag"].get("name") == network_name,
            "Original Compose identity/services/private network differ")
    for service_name in ("backend", "frontend"):
        service = services[service_name]
        require(isinstance(service, dict), "Original Compose service is malformed")
        service_networks = service.get("networks")
        require(service_networks == ["fullmag"] or service_networks == {"fullmag": None}
                or service_networks == {"fullmag": {}},
                "Application service is not attached only to the expected private network")
        labels = service.get("labels")
        require(isinstance(labels, dict) and all(labels.get(key) == value
                for key, value in source_labels(identity).items()),
                "Compose source labels differ from the selected checkout")

    if getattr(args, "recover_absent_helper", False):
        helper_id = None
        helper_fingerprint = None
        helper_log_sha = None
    else:
        helper, helper_id = _validate_helper(control, helper_name, args.attempt, phase="development")
        log_tail = _validate_helper_logged(helper_id)
        require("READY\n" in log_tail and "LOGGED\n" in log_tail,
                "Original helper has not durably acknowledged its log")
        helper_fingerprint = fingerprint(helper)
        helper_log_sha = digest(log_tail.encode("utf-8"))
    active = read_raw(control, "active")
    require(active == (args.attempt + "\n").encode(), "Original helper no longer owns the active marker")

    publications = {
        "development/current.json": read_raw(control, "development/current.json", optional=True),
        "development/verified.json": read_raw(control, "development/verified.json", optional=True),
        root + "/terminal.json": read_raw(control, root + "/terminal.json", optional=True),
        root + "/unknown-receipt.json": read_raw(control, root + "/unknown-receipt.json", optional=True),
        "backend/runtime-provenance.json": read_raw(control, "backend/runtime-provenance.json", optional=True),
        "runtime-control/runtime-services/OWNER.json": read_raw(
            control, "runtime-control/runtime-services/OWNER.json", optional=True),
        "runtime-control/runtime-service/process-tree.json": read_raw(
            control, "runtime-control/runtime-service/process-tree.json", optional=True),
    }
    require(publications[root + "/unknown-receipt.json"] == allowed_archive,
            "Original unknown receipt archive is absent or differs from its immutable pin")
    absent = dict(publications)
    absent.pop(root + "/unknown-receipt.json")
    if getattr(args, "container_recovery_id", None):
        for path in ("runtime-control/runtime-services/LAUNCH.json",
                     "runtime-control/runtime-service/docker-all.json"):
            absent[path] = read_raw(control, path, optional=True)
    attempts_result = bounded_capture(control.helper_args(_attempt_inventory_script(control)), data=b"", timeout=60)
    require(attempts_result.returncode == 0, "Development attempt inventory could not be read")
    try:
        attempts = [tuple(line.split("\t", 1)) for line in
                    attempts_result.stdout.decode("utf-8", "strict").splitlines()]
    except UnicodeDecodeError as error:
        raise BuildControlError("Development attempt inventory is not UTF-8") from error
    require(all(len(item) == 2 for item in attempts), "Development attempt inventory is malformed")
    retained_history = None
    if getattr(args, "recreation_attempt", None):
        from docker_volume_recreated_network_history import validate_recreated_history
        retained_history = validate_recreated_history(
            control, recreation_attempt=args.recreation_attempt,
            recreation_sha256=args.recreation_sha256, failed_attempt=args.attempt,
            original=original, publications=absent, attempts=attempts,
        )
    elif getattr(args, "container_recovery_id", None):
        from docker_volume_container_network_history import validate_container_recovery_history
        retained_history = validate_container_recovery_history(
            control, request_id=args.container_recovery_id, failed_attempt=args.attempt,
            original=original, publications=absent, attempts=attempts, engine_id=args.engine_id,
            compose=compose, network_name=network_name,
        )
    else:
        validate_absent_publications(absent, args.attempt)
        validate_initial_artifacts(attempts, args.attempt)

    network_result = docker_capture("network", "inspect", network_name, allow_failure=True)
    network_error = validate_network_absence(
        network_result.returncode, network_result.stdout, network_result.stderr, network_name)
    containers = _container_inventory()
    inventory = validate_container_inventory(
        containers, helper_id=helper_id, helper_name=helper_name, project=control.project,
        network_name=network_name, identity=identity, control_volume=control.volume,
        control_mountpoint=absent_evidence["control_volume_mountpoint"],
    )
    # This failure-only transaction is group-local (ADR 0067). The original
    # helper holds operation.lock, or the absent-helper CAS must acquire it
    # before any mutation. Active remains pinned until terminal publication.
    # Global process liveness would incorrectly block independent DEV groups.
    active_again = read_raw(control, "active")
    require(active_again == active, "Active helper ownership changed during observation")
    require(digest(read_raw(control, root + "/receipt.json")) == args.receipt_sha256,
            "Original receipt changed during observation")
    require(digest(read_raw(control, root + "/compose.json")) == args.compose_sha256,
            "Original Compose document changed during observation")
    return {
        "schema": "fullmag.docker-development-network-failure-observation.v1",
        "attempt": args.attempt,
        "engine_id": args.engine_id,
        "source_root": identity["source_root"],
        "source_project_id": identity["project_id"],
        "source_worktree_id": identity["worktree_id"],
        "compose_project": control.project,
        "control_volume": control.volume,
        "receipt_sha256": args.receipt_sha256,
        "compose_sha256": args.compose_sha256,
        "pool_error": pool_error,
        "network_absence_error": network_error,
        "network_name": network_name,
        "helper_id": helper_id,
        "helper_fingerprint": helper_fingerprint,
        "helper_log_sha256": helper_log_sha,
        **absent_evidence,
        "container_inventory": inventory,
        "development_attempts": attempts,
        "admission_scope": ("container-recovery-failure-only-group-local"
                            if getattr(args, "container_recovery_id", None)
                            else "recreated-failure-only-group-local" if retained_history
                            else "initial-failure-only-group-local"),
        **({"retained_history": retained_history} if retained_history else {}),
    }


def _proof_bytes(observation: dict[str, object], original: dict[str, object]) -> bytes:
    return canonical({
        "schema": SCHEMA,
        "state": "failed-confirmed",
        "attempt": observation["attempt"],
        "original_receipt_sha256": observation["receipt_sha256"],
        "compose_sha256": observation["compose_sha256"],
        "engine_id": observation["engine_id"],
        "compose_project": observation["compose_project"],
        "network_name": observation["network_name"],
        "network_absence_error": observation["network_absence_error"],
        "pool_error": observation["pool_error"],
        "helper_id": observation["helper_id"],
        "helper_fingerprint": observation["helper_fingerprint"],
        "helper_log_sha256": observation["helper_log_sha256"],
        "container_inventory": observation["container_inventory"],
        "development_attempts": observation["development_attempts"],
        "admission_scope": observation["admission_scope"],
        **({"retained_history": observation["retained_history"]}
           if observation.get("retained_history") else {}),
        "original_error_sha256": digest(str(original["error"]).encode("utf-8")),
        **{key: observation[key] for key in (
            "helper_state", "helper_absence_probe_sha256", "control_volume_fingerprint",
            "operation_lock_identity", "control_volume_mountpoint",
        ) if key in observation},
    }) + b"\n"


def _failure_result(original_raw: bytes, proof_raw: bytes, observation: dict[str, object]) -> bytes:
    result = deepcopy(_json(original_raw, "Original development receipt"))
    result.update(
        state="failed-confirmed",
        finished_at=time.time(),
        reconciliation={
            "schema": SCHEMA,
            "state": "failed-confirmed",
            "original_receipt_sha256": observation["receipt_sha256"],
            "compose_sha256": observation["compose_sha256"],
            "proof_sha256": digest(proof_raw),
            "observation_sha256": digest(canonical(observation)),
            "resource_policy": "retained",
        },
        build_data_qualification="NOT VERIFIED",
    )
    return canonical(result) + b"\n"


def _publication_paths(attempt: str, recovery_id: str | None = None, *, schema=SCHEMA) -> dict[str, str]:
    require(isinstance(attempt, str) and TOKEN.fullmatch(attempt) is not None,
            "Invalid publication attempt")
    root = "development/attempts/" + attempt + "/reconciliation"
    if recovery_id is not None:
        require(isinstance(recovery_id, str) and TOKEN.fullmatch(recovery_id) is not None,
                "Recovery identity must be a complete lowercase token")
        root += "/recoveries/" + recovery_id
    names = {SCHEMA: "network-failure", PUBLICATION_TIMEOUT_SCHEMA: "publication-timeout",
             NVML_PRESTART_SCHEMA: "nvml-prestart", RECREATED_WRITE_SCHEMA: "recreated-service-pin-timeout"}
    require(schema in names, "Unknown failure publication")
    name = names[schema]
    return {"proof": root + "/" + name + "-proof.json",
            "result": root + "/result.json", "prepared": root + "/prepared.json"}



def _load_prepared_recovery(control, args, original_raw) -> dict[str, object] | None:
    previous_sha = getattr(args, "resume_prepared_sha256", None)
    recovery_id = getattr(args, "recovery_id", None)
    if previous_sha is None and recovery_id is None:
        return None
    _require_sha(previous_sha, "resume-prepared-sha256")
    require(recovery_id is not None, "Prepared recovery requires an explicit recovery-id")
    new_paths = _publication_paths(args.attempt, recovery_id)
    root = "development/attempts/" + args.attempt
    for relative in (root + "/network-failure-reconcile.lock", root + "/terminal.json",
                     "development/current.json", "development/verified.json", *new_paths.values()):
        require(read_raw(control, relative, optional=True) is None,
                "Prepared recovery has a partial publication or occupied generation")
    require(digest(original_raw) == args.receipt_sha256
            and read_raw(control, root + "/unknown-receipt.json") == original_raw,
            "Prepared recovery lost its exact original receipt archive")
    old_paths = _publication_paths(args.attempt)
    raw = {key: read_raw(control, path) for key, path in old_paths.items()}
    require(all(isinstance(value, bytes) for value in raw.values()),
            "Prepared recovery is incomplete")
    require(digest(raw["prepared"]) == previous_sha, "Prepared recovery digest changed")
    prepared = _json(raw["prepared"], "Previous preparation")
    require(prepared == {"schema": SCHEMA, "attempt": args.attempt,
            "original_receipt_sha256": args.receipt_sha256, "compose_sha256": args.compose_sha256,
            "proof_sha256": digest(raw["proof"]), "result_sha256": digest(raw["result"])},
            "Previous preparation does not bind its complete proof and result")
    proof = _json(raw["proof"], "Previous proof")
    original = _json(original_raw, "Original development receipt")
    require(all(proof.get(key) == value for key, value in {
            "schema": SCHEMA, "state": "failed-confirmed", "attempt": args.attempt,
            "original_receipt_sha256": args.receipt_sha256, "compose_sha256": args.compose_sha256,
            "engine_id": args.engine_id, "compose_project": control.project,
            "original_error_sha256": digest(str(original["error"]).encode("utf-8")),
            "admission_scope": "initial-failure-only-group-local"}.items()),
            "Previous proof belongs to another attempt, engine or group")
    require(isinstance(proof.get("helper_id"), str) and SHA.fullmatch(proof["helper_id"]) is not None
            and isinstance(proof.get("helper_fingerprint"), str)
            and SHA.fullmatch(proof["helper_fingerprint"]) is not None,
            "Previous proof does not pin its original helper")
    result = _json(raw["result"], "Previous result")
    reconciliation = result.get("reconciliation")
    require(isinstance(reconciliation, dict), "Previous result has no reconciliation")
    observation_sha = _require_sha(reconciliation.get("observation_sha256"), "previous observation digest")
    expected = deepcopy(original)
    expected.update(state="failed-confirmed", finished_at=result.get("finished_at"),
        reconciliation={"schema": SCHEMA, "state": "failed-confirmed",
            "original_receipt_sha256": args.receipt_sha256, "compose_sha256": args.compose_sha256,
            "proof_sha256": digest(raw["proof"]), "observation_sha256": observation_sha,
            "resource_policy": "retained"}, build_data_qualification="NOT VERIFIED")
    require(result == expected and type(result.get("finished_at")) in (int, float)
            and 0 < result["finished_at"] < float("inf"),
            "Previous result changed original evidence or its failure-only semantics")
    return {"prepared_sha256": previous_sha, "recovery_id": recovery_id,
            "helper_id": proof["helper_id"], "helper_fingerprint": proof["helper_fingerprint"],
            "previous_files": {old_paths[key]: digest(value) for key, value in raw.items()}}



def _prepared_input(documents: dict[str, bytes] | None) -> bytes:
    return b"" if documents is None else b"".join(
        base64.b64encode(payload) + b"\n" for payload in documents.values()
    )


def _retained_record_checks(control, records):
    require(isinstance(records, dict) and 2 <= len(records) <= 32,
            "Retained history record inventory is malformed")
    require(all(path in records and isinstance(records[path], str)
                for path in ("development/current.json", "development/verified.json")),
            "Retained history must pin both prior pointers")
    script = "history_record() { local p=\"$1\" h=\"$2\" q; q=$(dirname \"$p\"); "
    script += "while test \"$q\" != /; do test ! -L \"$q\"; "
    script += "if test -e \"$q\"; then test -d \"$q\"; else test \"$h\" = absent; fi; "
    script += "q=$(dirname \"$q\"); done; "
    script += "test ! -L \"$p\"; if test \"$h\" = absent; then test ! -e \"$p\"; else "
    script += "test -f \"$p\"; test $(stat -c %h \"$p\") = 1; "
    script += "test \"$(sha256sum \"$p\" | cut -d' ' -f1)\" = \"$h\"; fi; }; "
    for path, value in sorted(records.items()):
        require(isinstance(path, str) and re.fullmatch(r"[A-Za-z0-9_./-]+", path)
                and str(PurePosixPath(path)) == path and not path.startswith("/")
                and ".." not in PurePosixPath(path).parts,
                "Retained history record path is not portable")
        require(value is None or (isinstance(value, str) and SHA.fullmatch(value)),
                "Retained history record digest is malformed")
        script += f"history_record '{control.path(path)}' '{value if value is not None else 'absent'}'; "
    return script


def _cas_script(control: BuildControl, attempt: str, original_sha: str, compose_sha: str,
                proof_sha: str, result_sha: str, prepared_sha: str, *,
                schema=SCHEMA,
                recover_absent_helper: bool = False, operation_lock_identity: str | None = None,
                prepared_documents: dict[str, bytes] | None = None,
                recovery: dict[str, object] | None = None,
                retained_records: dict[str, str | None] | None = None) -> str:
    history_checks = _retained_record_checks(control, retained_records) if retained_records is not None else ""
    root = control.path("development/attempts/" + attempt)
    current = control.path("development/current.json")
    verified = control.path("development/verified.json")
    receipt = root + "/receipt.json"
    terminal = root + "/terminal.json"
    archive = root + "/unknown-receipt.json"
    compose = root + "/compose.json"
    if schema == RECREATED_WRITE_SCHEMA:
        require(not recover_absent_helper and recovery is None and retained_records is not None
                and prepared_documents is not None, "Recreated startup needs the original helper and prior pointers")
    if schema in (PUBLICATION_TIMEOUT_SCHEMA, NVML_PRESTART_SCHEMA):
        require(not recover_absent_helper and recovery is None and retained_records is None
                and prepared_documents is not None, "Initial startup recovery requires the original live helper")
    paths = _publication_paths(attempt, recovery["recovery_id"] if recovery else None, schema=schema)
    proof, result, prepared = (control.path(paths[key]) for key in ("proof", "result", "prepared"))
    previous_files = recovery["previous_files"] if recovery else {}
    lock = root + "/network-failure-reconcile.lock"
    active = control.path("active")
    operation_lock = control.path("operation.lock")
    publish_targets = (receipt, terminal) if retained_records is not None else (receipt, current, terminal)
    pointer_checks = history_checks if retained_records is not None else (
        f"test ! -L '{current}'; test ! -e '{current}'; "
        f"test ! -L '{verified}'; test ! -e '{verified}'; "
    )
    inputs = (active, operation_lock, receipt, compose,
              archive, proof, result, prepared, *(control.path(path) for path in previous_files))
    parents = set("/".join(path.split("/")[:-1]) for path in (*inputs, current, verified, terminal, lock))
    parent_checks = " ".join(
        f"test ! -L '{parent}'; test -d '{parent}'; "
        f"test \"$(readlink -f '{parent}')\" = '{parent}';"
        for parent in sorted(parents)
    )
    input_checks = " ".join(
        f"test ! -L '{path}'; test -f '{path}'; test $(stat -c %h '{path}') = 1;"
        for path in inputs
    )
    # A missing owner is never impersonated. Its replacement acquires the
    # existing lock without creating/truncating it, before the first write.
    admission = (
        f"test ! -L '{compose}'; test -f '{compose}'; test $(stat -c %h '{compose}') = 1; "
        f"test \"$(sha256sum '{compose}' | cut -d' ' -f1)\" = '{compose_sha}'; "
        f"exec 6<'{compose}'; flock -n 6; "
        f"test \"$(stat -Lc '%d:%i' /proc/self/fd/6)\" = \"$(stat -Lc '%d:%i' '{compose}')\"; "
    )
    release = ""
    owner_check = (
        f"test ! -L '{operation_lock}'; test -f '{operation_lock}'; "
        f"test $(stat -c %h '{operation_lock}') = 1; exec 8<'{operation_lock}'; "
        f"test \"$(stat -Lc '%d:%i' /proc/self/fd/8)\" = \"$(stat -Lc '%d:%i' '{operation_lock}')\"; "
        'if flock -n -E 72 8; then exit 73; else test "$?" = 72; fi; '
    )
    if recover_absent_helper:
        admission += (
            f"test ! -L '{operation_lock}'; test -f '{operation_lock}'; "
            f"test $(stat -c %h '{operation_lock}') = 1; "
            f"exec 8<'{operation_lock}'; flock -n 8; "
            f"test \"$(stat -Lc '%d:%i' /proc/self/fd/8)\" = \"$(stat -Lc '%d:%i' '{operation_lock}')\"; "
        )
        if operation_lock_identity is not None:
            require(re.fullmatch(r"[0-9]+:[0-9]+", operation_lock_identity) is not None,
                    "Invalid pinned orphan operation lock identity")
            admission += f"test \"$(stat -Lc '%d:%i' '{operation_lock}')\" = '{operation_lock_identity}'; "
        active_sha = digest((attempt + "\n").encode())
        owner_check = f"test \"$(sha256sum '{active}' | cut -d' ' -f1)\" = '{active_sha}'; "
        release = (
            "; for p in " + " ".join("'" + p + "'" for p in publish_targets) + "; do "
            "test ! -L \"$p\"; test -f \"$p\"; test $(stat -c %h \"$p\") = 1; "
            f"test \"$(sha256sum \"$p\" | cut -d' ' -f1)\" = '{result_sha}'; done; "
            f"test ! -L '{active}'; test -f '{active}'; test $(stat -c %h '{active}') = 1; "
            f"test \"$(sha256sum '{active}' | cut -d' ' -f1)\" = '{active_sha}'; "
            f"rm -- '{active}'; sync '{control.path('active').rsplit('/', 1)[0]}'"
        )
    previous_checks = " ".join(
        f"test ! -L '{control.path(path)}'; test -f '{control.path(path)}'; "
        f"test $(stat -c %h '{control.path(path)}') = 1; "
        f"test \"$(sha256sum '{control.path(path)}' | cut -d' ' -f1)\" = '{value}';"
        for path, value in previous_files.items())
    if recovery:
        previous_checks += (
            f"test ! -L '{archive}'; test -f '{archive}'; test $(stat -c %h '{archive}') = 1; "
            f"test \"$(sha256sum '{archive}' | cut -d' ' -f1)\" = '{original_sha}'; "
        )
    preparation = ""
    if prepared_documents is not None:
        expected = {proof: proof_sha, result: result_sha, prepared: prepared_sha}
        if not recovery:
            expected = {archive: original_sha, **expected}
        require(set(prepared_documents) == set(expected)
                and all(digest(prepared_documents[path]) == sha for path, sha in expected.items()),
                "Prepared failure documents differ from their exact pins")
        # Both routes serialize all journal writes. A live-helper preparation
        # cannot overwrite the absent-helper transaction after losing its owner.
        preparation = (
            f"test ! -L '{root}'; test -d '{root}'; test \"$(readlink -f '{root}')\" = '{root}'; "
            + " ".join(f"test ! -L '{path}'; test -f '{path}'; test $(stat -c %h '{path}') = 1;"
                       for path in (active, receipt, compose)) + " "
            + owner_check + previous_checks + pointer_checks + " "
            + f"test \"$(sha256sum '{receipt}' | cut -d' ' -f1)\" = '{original_sha}'; "
            + f"test \"$(sha256sum '{compose}' | cut -d' ' -f1)\" = '{compose_sha}'; "
            + " ".join(f"test ! -L '{path}'; test ! -e '{path}';"
                       for path in (*expected, *((current, verified) if retained_records is None else ()), terminal, lock)) + " "
        )
        reconciliation = prepared.rsplit("/", 1)[0]
        preparation += (
            f"test ! -L '{lock}'; test ! -e '{lock}'; set -C; exec 7>'{lock}'; set +C; flock -n 7; "
            f"test ! -L '{reconciliation}'; "
            f"if test -e '{reconciliation}'; then test -d '{reconciliation}'; "
            f"test \"$(readlink -f '{reconciliation}')\" = '{reconciliation}'; fi; "
            f"mkdir -p '{reconciliation}'; "
        )
        for path, payload in prepared_documents.items():
            parent = path.rsplit("/", 1)[0]
            preparation += (
                "IFS= read -r payload; "
                f"t=$(mktemp '{parent}/.network-proof.XXXXXXXX'); "
                "printf '%s' \"$payload\" | base64 -d > \"$t\"; unset payload; "
                f"test \"$(sha256sum \"$t\" | cut -d' ' -f1)\" = '{expected[path]}'; "
                f"sync \"$t\"; ln -T -- \"$t\" '{path}'; rm -- \"$t\"; sync '{parent}'; "
            )
    transaction_lock = "" if prepared_documents is not None else (
        f"test ! -L '{lock}'; test ! -e '{lock}'; set -C; exec 7>'{lock}'; set +C; flock -n 7; "
    )
    script = (
        "umask 027; " + admission + preparation + parent_checks + " " + input_checks + " "
        + transaction_lock + previous_checks + " " +

        f"test \"$(cat '{active}')\" = '{attempt}'; "
        f"test \"$(sha256sum '{receipt}' | cut -d' ' -f1)\" = '{original_sha}'; "
        f"test \"$(sha256sum '{compose}' | cut -d' ' -f1)\" = '{compose_sha}'; "
        f"test \"$(sha256sum '{archive}' | cut -d' ' -f1)\" = '{original_sha}'; "
        f"test \"$(sha256sum '{proof}' | cut -d' ' -f1)\" = '{proof_sha}'; "
        f"test \"$(sha256sum '{result}' | cut -d' ' -f1)\" = '{result_sha}'; "
        f"test \"$(sha256sum '{prepared}' | cut -d' ' -f1)\" = '{prepared_sha}'; "
        + pointer_checks +
        f"test ! -L '{terminal}'; test ! -e '{terminal}'; "
        + owner_check + "for p in " + " ".join("'" + p + "'" for p in publish_targets) + "; do "
        "test ! -L \"$p\"; parent=$(dirname \"$p\"); "
        "test \"$(readlink -f \"$parent\")\" = \"$parent\"; "
        f"if test \"$p\" = '{receipt}'; then "
        f"test -f \"$p\"; test $(stat -c %h \"$p\") = 1; "
        f"test \"$(sha256sum \"$p\" | cut -d' ' -f1)\" = '{original_sha}'; "
        "else test ! -e \"$p\"; fi; "
        f"t=$(mktemp \"$parent/.network-failure.XXXXXXXX\"); "
        f"cat '{result}' > \"$t\"; sync \"$t\"; mv -T -- \"$t\" \"$p\"; sync \"$parent\"; "
        "done" + release
    )
    require(len(script.encode("utf-8")) <= 24 * 1024,
            "Failure transaction exceeds the bounded helper command size")
    return script


def _identity_and_control(source_root: str, *, pending_reader=None) -> tuple[Path, dict[str, str], BuildControl]:
    from docker_development_inputs import select_checkout
    from docker_dev import STORAGE_PROFILE, _compose_identity
    from fullmag_storage import resolve_layout

    requested = Path(source_root).resolve(strict=True)
    selected = select_checkout(requested, requested).resolve(strict=True)
    require(selected.is_dir() and not selected.is_symlink(), "Selected source is not a registered checkout")
    layout = resolve_layout(selected, STORAGE_PROFILE)
    identity = _compose_identity(layout)
    require(identity["source_root"] == str(selected), "Selected checkout identity is not canonical")
    configured = toolchain_configuration(selected, identity)
    helper_image = configured["services"]["fem-gpu-toolchain"]["build"]["args"]["FULLMAG_CUDA_BASE_IMAGE"]
    control = BuildControl(identity, helper_image, **({"pending_namespace_read": pending_reader} if pending_reader else {}))
    require(not control.namespace, "Initial network recovery does not support retained namespaces")
    return selected, identity, control


def reconcile(args: argparse.Namespace) -> dict[str, object]:
    require(isinstance(args.attempt, str) and TOKEN.fullmatch(args.attempt) is not None,
            "A lowercase initial development attempt token is required")
    _require_sha(args.receipt_sha256, "receipt-sha256")
    _require_sha(args.compose_sha256, "compose-sha256")
    require(isinstance(args.engine_id, str) and args.engine_id and len(args.engine_id) <= 256
            and "\x00" not in args.engine_id,
            "engine-id is not a bounded Docker engine identity")
    container_recovery_id = getattr(args, "container_recovery_id", None)
    if container_recovery_id is not None:
        try:
            canonical_id = str(uuid.UUID(container_recovery_id))
        except (ValueError, TypeError, AttributeError) as error:
            raise BuildControlError("Invalid container recovery UUID") from error
        require(container_recovery_id == canonical_id, "Container recovery UUID is not canonical")
        require(not any(getattr(args, key, None) for key in (
            "recreation_attempt", "recreation_sha256", "recover_absent_helper",
            "resume_prepared_sha256", "recovery_id")),
            "Container recovery cannot combine with other recovery modes")
    recreated = getattr(args, "recreation_attempt", None)
    recreated_sha = getattr(args, "recreation_sha256", None)
    require(bool(recreated) == bool(recreated_sha), "Recreated recovery requires paired receipt pins")
    if recreated:
        require(isinstance(recreated, str) and TOKEN.fullmatch(recreated), "Invalid recreation attempt")
        _require_sha(recreated_sha, "recreation-sha256")
        require(not any(getattr(args, key, None) for key in (
            "recover_absent_helper", "resume_prepared_sha256", "recovery_id")),
            "Recreated recovery cannot combine with absent-owner or prepared recovery")
    selected, identity, control = _identity_and_control(args.source_root)
    require(identity["source_root"] == str(selected), "Selected checkout identity is not canonical")

    require(not (getattr(args, "recover_absent_helper", False)
                 and (getattr(args, "resume_prepared_sha256", None) is not None
                      or getattr(args, "recovery_id", None) is not None)),
            "Prepared recovery cannot replace an absent original owner")
    recovery = None
    observation_options = {}
    if getattr(args, "resume_prepared_sha256", None) is not None or getattr(args, "recovery_id", None) is not None:
        original_raw = read_raw(control, "development/attempts/" + args.attempt + "/receipt.json")
        recovery = _load_prepared_recovery(control, args, original_raw)
        observation_options = {"allowed_archive": original_raw}
    first = _observe(control, identity, args, **observation_options)
    if recovery:
        require(first["helper_id"] == recovery["helper_id"]
                and first["helper_fingerprint"] == recovery["helper_fingerprint"],
                "Prepared recovery no longer belongs to the original helper")
    time.sleep(0.5)
    second = _observe(control, identity, args, **observation_options)
    require(canonical(second) == canonical(first),
            "Full Docker/control observation changed during the stability window")
    root = "development/attempts/" + args.attempt
    original_raw = read_raw(control, root + "/receipt.json")
    require(digest(original_raw) == args.receipt_sha256, "Original receipt changed after stable observation")
    original = _json(original_raw, "Original development receipt")
    proof_raw = _proof_bytes(second, original)
    result_raw = _failure_result(original_raw, proof_raw, second)
    if recovery:
        result = _json(result_raw, "Fresh recovery result")
        result["reconciliation"].update(recovery_id=recovery["recovery_id"],
            previous_prepared_sha256=recovery["prepared_sha256"])
        result_raw = canonical(result) + b"\n"
    return publish_failure(
        control, identity, args, second, original_raw, proof_raw, result_raw,
        observe=lambda: _observe(control, identity, args, allowed_archive=original_raw if recovery else None),
        schema=SCHEMA, recovery=recovery, recreated=bool(recreated or container_recovery_id),
    )


def publish_failure(control, identity, args, second, original_raw, proof_raw, result_raw, *,
                    observe, schema, recovery=None, recreated=False):
    """Share the journal/terminal transaction. Admission is specific to each failure."""
    root = "development/attempts/" + args.attempt
    require(digest(original_raw) == args.receipt_sha256 and json.loads(result_raw)["state"] == "failed-confirmed",
            "Failure result or retained receipt differs")
    paths = _publication_paths(args.attempt, recovery["recovery_id"] if recovery else None, schema=schema)
    proof_relative, result_relative, prepared_relative = (paths[key] for key in ("proof", "result", "prepared"))
    prepared_raw = canonical({
        "schema": schema,
        "attempt": args.attempt,
        "original_receipt_sha256": args.receipt_sha256,
        "compose_sha256": args.compose_sha256,
        "proof_sha256": digest(proof_raw),
        "result_sha256": digest(result_raw),
    }) + b"\n"
    summary = {
        "state": "validated-only",
        "attempt": args.attempt,
        "compose_project": control.project,
        "network_name": identity["network_name"],
        "receipt_sha256": args.receipt_sha256,
        "compose_sha256": args.compose_sha256,
        "result_sha256": digest(result_raw),
        "proof_sha256": digest(proof_raw),
        "engine_id": args.engine_id,
        "apply": bool(args.apply),
        "helper_state": second.get("helper_state", "running"),
    }
    if not args.apply:
        return summary

    # All paths must be pristine before the first write. Any partial transaction
    # is intentionally non-replayable and requires operator inspection.
    archive_paths = () if recovery else (root + "/unknown-receipt.json",)
    for relative in (*archive_paths, proof_relative, result_relative,
                     prepared_relative, root + "/network-failure-reconcile.lock",
                     *(("development/current.json", "development/verified.json") if not recreated else ()),
                     root + "/terminal.json"):
        require(read_raw(control, relative, optional=True) is None,
                "An earlier or partial failure reconciliation publication exists")
    absent_helper = bool(getattr(args, "recover_absent_helper", False))
    publication_documents = [(proof_relative, proof_raw), (result_relative, result_raw),
                             (prepared_relative, prepared_raw)]
    if not recovery:
        publication_documents.insert(0, (root + "/unknown-receipt.json", original_raw))
    prepared_documents = {control.path(relative): payload for relative, payload in publication_documents}

    # Re-observe the exact group resources before the single journal/publication transaction.
    final_observation = observe()
    require(canonical(final_observation) == canonical(second),
            "Resources or ownership changed immediately before failure publication")
    committed = bounded_capture(control.helper_args(_cas_script(
        control, args.attempt, args.receipt_sha256, args.compose_sha256,
        digest(proof_raw), digest(result_raw), digest(prepared_raw),
        schema=schema,
        recover_absent_helper=absent_helper,
        operation_lock_identity=second.get("operation_lock_identity"),
        prepared_documents=prepared_documents,
        **({"recovery": recovery} if recovery else {}),
        **({"retained_records": second["retained_history"]["retained_records"]} if recreated else {}),
    )), data=_prepared_input(prepared_documents), timeout=90)
    require(committed.returncode == 0,
            "Failure publication outcome is unknown; preserve exact attempt and inspect its receipts")
    for relative in (root + "/receipt.json", *(("development/current.json",) if not recreated else ()), root + "/terminal.json"):
        require(read_raw(control, relative) == result_raw,
                "Failure terminal publication differs from its exact prepared result")
    if recreated:
        for relative, expected in second["retained_history"]["retained_records"].items():
            raw = read_raw(control, relative, optional=True)
            require((digest(raw) if raw is not None else None) == expected,
                    "Retained history changed during failure publication")
    else:
        require(read_raw(control, "development/verified.json", optional=True) is None,
                "Failure reconciliation unexpectedly published a verified pointer")
    deadline = time.monotonic() + 30
    helper_name = "fullmag-control-" + args.attempt
    while time.monotonic() < deadline:
        active = read_raw(control, "active", optional=True)
        if active is None:
            require(_probe_helper_absence(helper_name) is not None,
                    "Original helper remains present after releasing its active marker")
            summary["state"] = "failed-confirmed"
            return summary
        require(active == (args.attempt + "\n").encode(),
                "A different helper acquired the active marker during release")
        time.sleep(0.25)
    raise BuildControlError("Failure terminal is committed; original helper release is not yet confirmed")


def main(argv: list[str] | None = None) -> int:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--source-root", required=True)
    parser.add_argument("--attempt", required=True)
    parser.add_argument("--receipt-sha256", required=True)
    parser.add_argument("--compose-sha256", required=True)
    parser.add_argument("--engine-id", required=True)
    parser.add_argument("--recover-absent-helper", action="store_true",
                        help="explicitly recover an absent original helper under the existing operation lock")
    parser.add_argument("--resume-prepared-sha256")
    parser.add_argument("--recovery-id")
    parser.add_argument("--recreation-attempt", help="Exact successful fresh-state recreation operation")
    parser.add_argument("--recreation-sha256", help="SHA-256 of its raw terminal receipt")
    parser.add_argument("--container-recovery-id", help="Exact same-store container recovery UUID")
    parser.add_argument("--apply", action="store_true", help="publish failure-only terminal after full re-observation")
    args = parser.parse_args(argv)
    try:
        print(json.dumps(reconcile(args), sort_keys=True, separators=(",", ":")))
        return 0
    except BuildControlError as error:
        parser.exit(2, "docker-volume-network-failure-reconcile: " + str(error) + "\n")


if __name__ == "__main__":
    raise SystemExit(main())
