"""Drain one exact DEV backend after its Ready API exited with SIGABRT.

This stop-only route preserves the accepted store and requires the image-owned
supervisor to authenticate the native runtime drain. It does not restart a
service, release a claim, clear a lease, archive state, or remove a container.
"""
from __future__ import annotations

import argparse
import hashlib
import inspect
import json
from collections.abc import Mapping
from pathlib import Path
import re
import sys
import time

import fullmag_storage as storage
from docker_build_control import (
    BuildControl,
    BuildControlError,
    canonical,
    docker_capture,
    toolchain_configuration,
)
from docker_dev import _compose_identity, _select_source
from docker_dev_host import require_host


ATTEMPT_RE = re.compile(r"[0-9a-f]{32}\Z")
CONTAINER_RE = re.compile(r"[0-9a-f]{64}\Z")
IMAGE_RE = re.compile(r"sha256:[0-9a-f]{64}\Z")
SHA256_RE = re.compile(r"[0-9a-f]{64}\Z")
PLAN_SCHEMA = "fullmag.docker-api-exit-stop-plan.v1"
PROCESS_RECEIPT_SCHEMA = "fullmag.docker-process-tree.v1"
API_FAILURE = "Fullmag API exited unexpectedly (-6)"
ACCEPTED_STORE = "/state/runs/docker-all/session-store"
MAX_RECORD_BYTES = 8 * 1024 * 1024
MAX_PROBE_BYTES = 8 * 1024 * 1024
OWNER_IDENTITY_FIELDS = (
    "owner_token", "process_start_token", "pid", "host", "target_id",
    "control_address", "build_commit", "build_snapshot", "compute_pool_id",
    "preparation_pool_id", "compute_pool_generation", "preparation_pool_generation",
)


class ApiExitStopError(BuildControlError):
    """The exact API-exit stop proof is absent, stale, or contradictory."""


def _fail(message: str) -> ApiExitStopError:
    return ApiExitStopError(message)


def _sha256(raw: bytes) -> str:
    return hashlib.sha256(raw).hexdigest()


def _json(raw: bytes, label: str) -> dict[str, object]:
    if len(raw) > MAX_RECORD_BYTES:
        raise _fail(label + " exceeds its byte bound")

    def unique(pairs):
        result = {}
        for key, value in pairs:
            if key in result:
                raise _fail(label + " contains a duplicate JSON key")
            result[key] = value
        return result

    try:
        value = json.loads(raw.decode("utf-8"), object_pairs_hook=unique)
    except (UnicodeDecodeError, json.JSONDecodeError) as error:
        raise _fail(label + " is not valid UTF-8 JSON") from error
    if not isinstance(value, dict):
        raise _fail(label + " is not an object")
    return value


def _valid_sha(value: object, label: str) -> str:
    if not isinstance(value, str) or SHA256_RE.fullmatch(value) is None:
        raise _fail(label + " is not a complete SHA-256")
    return value


def _owner_pids(owner: Mapping[str, object], *, state: str) -> tuple[tuple[object, ...], tuple[tuple[object, object], ...]]:
    if (owner.get("schema_version") != "runtime_service_owner.v1"
            or owner.get("state") != state or owner.get("target_id") != "docker-all"):
        raise _fail("native service owner is not the expected " + state + " owner")
    children = owner.get("children")
    if not isinstance(children, list) or len(children) != 2:
        raise _fail("native owner does not have exactly two scheduler children")
    child_identity = []
    roles = set()
    for child in children:
        if not isinstance(child, Mapping):
            raise _fail("native owner has an invalid scheduler child")
        role, pid = child.get("role"), child.get("pid")
        expected_status = "running" if state == "ready" else "exited_success"
        if (role not in {"compute", "preparation"} or role in roles
                or type(pid) is not int or pid <= 0 or child.get("status") != expected_status):
            raise _fail("native owner scheduler child status or identity differs")
        roles.add(role)
        child_identity.append((role, pid))
    if roles != {"compute", "preparation"}:
        raise _fail("native owner scheduler roles are incomplete")
    if type(owner.get("pid")) is not int or owner["pid"] <= 0:
        raise _fail("native owner process identity is invalid")
    if not isinstance(owner.get("owner_token"), str) or not re.fullmatch(
        r"[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}",
        owner["owner_token"],
    ):
        raise _fail("native owner token is invalid")
    if not isinstance(owner.get("process_start_token"), str) or not owner["process_start_token"]:
        raise _fail("native owner start token is missing")
    return tuple(owner.get(field) for field in OWNER_IDENTITY_FIELDS), tuple(sorted(child_identity))


def validate_pre_stop_receipt(
    receipt: Mapping[str, object], expected_sha256: str, actual_sha256: str,
) -> str:
    """Require the exact retained post-Ready API abort, before any signal."""
    expected_sha256 = _valid_sha(expected_sha256, "requested process receipt pin")
    actual_sha256 = _valid_sha(actual_sha256, "observed process receipt digest")
    if actual_sha256 != expected_sha256:
        raise _fail("canonical process receipt differs from the explicit operator pin")
    owner = receipt.get("service_owner")
    if (receipt.get("schema") != PROCESS_RECEIPT_SCHEMA
            or receipt.get("state") != "failed_outcome_retained"
            or receipt.get("error") != API_FAILURE
            or receipt.get("api_exit_code") != -6
            or type(receipt.get("api_pid")) is not int or receipt["api_pid"] <= 0
            or receipt.get("api_diagnostic_only") is not False
            or receipt.get("runtime_pid") is not None
            or receipt.get("accepted_store") != ACCEPTED_STORE
            or "terminal_service_owner" in receipt
            or not isinstance(owner, Mapping)):
        raise _fail("process receipt is not the exact Ready API SIGABRT outcome")
    _owner_pids(owner, state="ready")
    return actual_sha256


def _owner_identity(owner: Mapping[str, object]) -> tuple[tuple[object, ...], tuple[tuple[object, object], ...]]:
    # Validate state separately because original and terminal owners differ only
    # in lifecycle and child statuses; their durable process identities match.
    children = owner.get("children")
    if not isinstance(children, list):
        raise _fail("native owner has no scheduler children")
    child_identity = []
    for child in children:
        if not isinstance(child, Mapping):
            raise _fail("native owner has an invalid scheduler child")
        child_identity.append((child.get("role"), child.get("pid")))
    return tuple(owner.get(field) for field in OWNER_IDENTITY_FIELDS), tuple(sorted(child_identity))


def validate_terminal_drain(
    before: Mapping[str, object], after: Mapping[str, object], stopped: Mapping[str, object],
    *, backend_id: str, image_id: str, started_at: str,
) -> dict[str, object]:
    """Require the canonical image-supervisor drain and the same stopped actor."""
    ready = before.get("service_owner")
    terminal = after.get("terminal_service_owner")
    state = stopped.get("State")
    if (after.get("schema") != PROCESS_RECEIPT_SCHEMA
            or after.get("state") != "drained"
            or after.get("error") != API_FAILURE
            or after.get("api_exit_code") != -6
            or after.get("api_diagnostic_only") is not False
            or after.get("runtime_pid") is not None
            or after.get("accepted_store") != ACCEPTED_STORE
            or not isinstance(ready, Mapping) or not isinstance(terminal, Mapping)
            or not isinstance(state, Mapping)
            or stopped.get("Id") != backend_id or stopped.get("Image") != image_id
            or state.get("Running") is not False or state.get("Pid") != 0
            or state.get("OOMKilled") is not False or state.get("ExitCode") != 1
            or state.get("StartedAt") != started_at
            or not isinstance(state.get("FinishedAt"), str) or not state["FinishedAt"]):
        raise _fail("backend did not finish as the exact drained API-abort incarnation")
    if (_owner_pids(ready, state="ready") != _owner_identity(ready)
            or _owner_pids(terminal, state="drained") != _owner_identity(terminal)
            or _owner_identity(ready) != _owner_identity(terminal)):
        raise _fail("terminal native owner differs from the authenticated Ready owner")
    if after.get("service_owner") != ready:
        raise _fail("supervisor changed its original Ready owner pin")
    return dict(after)


def plan_sha256(plan: Mapping[str, object]) -> str:
    return _sha256(canonical(dict(plan)))


def require_unchanged_plan(
    preview: Mapping[str, object], current: Mapping[str, object], expected_sha256: str,
) -> str:
    expected_sha256 = _valid_sha(expected_sha256, "reviewed plan digest")
    if (preview.get("schema") != PLAN_SCHEMA or current.get("schema") != PLAN_SCHEMA
            or dict(preview) != dict(current)
            or plan_sha256(preview) != expected_sha256
            or plan_sha256(current) != expected_sha256):
        raise _fail("apply preflight differs from the exact reviewed stop plan")
    return expected_sha256


def _stable_ledger_projection(value):
    """Keep every v4 ledger field except its volatile compute-snapshot pointer."""
    import re

    if not isinstance(value, dict):
        raise ValueError("group resource ledger is not an object")
    runtime_state = value.get("runtime_state")
    if not isinstance(runtime_state, dict):
        raise ValueError("group resource ledger has no v4 runtime state")
    observed_snapshot = runtime_state.get("snapshot_sha256")
    if (observed_snapshot is not None
            and (not isinstance(observed_snapshot, str)
                 or re.fullmatch(r"[0-9a-f]{64}", observed_snapshot) is None)):
        raise ValueError("group resource ledger snapshot pointer is malformed")
    stable = dict(value)
    stable_runtime_state = dict(runtime_state)
    stable_runtime_state.pop("snapshot_sha256", None)
    stable["runtime_state"] = stable_runtime_state
    return stable, observed_snapshot


def _read_raw(control: BuildControl, relative: str, *, optional: bool = False) -> bytes | None:
    from docker_volume_unclaimed_cancellation import _control_raw

    return _control_raw(control, relative, optional=optional, maximum=MAX_RECORD_BYTES)


def _validate_control_volume(control: BuildControl) -> None:
    rows = json.loads(docker_capture("volume", "inspect", control.volume).stdout)
    if len(rows) != 1:
        raise _fail("selected private BuildControl volume inspection is ambiguous")
    volume = rows[0]
    labels = volume.get("Labels")
    if (volume.get("Name") != control.volume or volume.get("Driver") != "local"
            or volume.get("Options") or not isinstance(labels, Mapping)
            or any(labels.get(key) != value for key, value in control.shared_labels.items())):
        raise _fail("selected BuildControl volume identity differs; no volume was created or repaired")


def _load_bindings(args: argparse.Namespace) -> dict[str, object]:
    for value, pattern, label in (
        (args.attempt, ATTEMPT_RE, "development attempt"),
        (args.config_sha256, SHA256_RE, "Compose configuration SHA-256"),
        (args.process_receipt_sha256, SHA256_RE, "process receipt SHA-256"),
        (args.backend_container_id, CONTAINER_RE, "backend container ID"),
        (args.frontend_container_id, CONTAINER_RE, "frontend container ID"),
        (args.image_id, IMAGE_RE, "development image ID"),
    ):
        if not isinstance(value, str) or pattern.fullmatch(value) is None:
            raise _fail(label + " is not a complete immutable identity")
    if args.backend_container_id == args.frontend_container_id:
        raise _fail("backend and frontend container IDs must be distinct")
    if type(args.port) is not int or not 1 <= args.port <= 65535:
        raise _fail("frontend port is outside the valid range")

    require_host()
    selected, layout = _select_source(Path(args.repo_root).resolve(strict=True), args.source_root)
    identity = _compose_identity(layout)
    configured = toolchain_configuration(selected, identity)
    helper_image = configured["services"]["fem-gpu-toolchain"]["build"]["args"]["FULLMAG_CUDA_BASE_IMAGE"]
    control = BuildControl(identity, helper_image)
    _validate_control_volume(control)

    root = "development/attempts/" + args.attempt
    terminal_raw = _read_raw(control, root + "/terminal.json")
    current_raw = _read_raw(control, "development/current.json")
    verified_raw = _read_raw(control, "development/verified.json")
    assert terminal_raw is not None and current_raw is not None and verified_raw is not None
    terminal = _json(terminal_raw, "retained development terminal")
    current = _json(current_raw, "current development receipt")
    verified = _json(verified_raw, "verified development receipt")
    if (terminal.get("schema") != "fullmag.docker-build-operation.v1"
            or terminal.get("phase") != "development"
            or terminal.get("state") != "succeeded"
            or terminal.get("attempt") != args.attempt
            or terminal.get("compose_project") != control.project
            or terminal.get("control_volume") != control.volume
            or current != terminal or verified != terminal):
        raise _fail("API-exit stop requires the exact current successful development receipt")
    namespace = terminal.get("control_namespace")
    if (control.namespace and namespace != control.namespace) or (not control.namespace and namespace is not None):
        raise _fail("successful development receipt belongs to a different control namespace")
    inputs = terminal.get("inputs")
    if (not isinstance(inputs, Mapping) or inputs.get("source_root") != str(selected)
            or inputs.get("image_id") != args.image_id
            or terminal.get("backend_container") != args.backend_container_id
            or terminal.get("frontend_container") != args.frontend_container_id
            or terminal.get("config_sha256") not in (None, args.config_sha256)):
        raise _fail("explicit source, image, container, or development-attempt pin differs")
    backend_started_at = terminal.get("backend_started_at")
    frontend_started_at = terminal.get("frontend_started_at")
    if (not isinstance(backend_started_at, str) or not backend_started_at
            or not isinstance(frontend_started_at, str) or not frontend_started_at):
        raise _fail("successful development receipt does not pin both service incarnations")

    compose_raw = _read_raw(control, root + "/compose.json")
    assert compose_raw is not None
    compose = _json(compose_raw, "retained Compose document")
    if (_sha256(canonical(compose)) != args.config_sha256 or compose.get("name") != control.project):
        raise _fail("retained Compose document differs from the explicit configuration pin")
    from docker_volume_stop_diagnostic import _port_matches
    _port_matches(compose, args.port)

    from docker_volume_dev import _retained_certificate, _retained_ledger_profile
    import docker_group_ledger as group_ledger

    ledger_profile = _retained_ledger_profile(control, root, compose, args.image_id)
    if ledger_profile.get("profile") != group_ledger.PROFILE:
        raise _fail("stop scope requires the exact isolated DEV group-ledger profile")
    ledger_environment = ledger_profile.get("environment")
    expected_host_id = ledger_environment.get(group_ledger.HOST_ID_ENV) if isinstance(
        ledger_environment, Mapping
    ) else None
    if not isinstance(expected_host_id, str) or not expected_host_id:
        raise _fail("retained group-ledger receipt has no host identity")

    state_root_value = terminal.get("state_root")
    if not isinstance(state_root_value, str) or not state_root_value:
        raise _fail("successful development receipt has no retained state root")
    state_root = Path(state_root_value).resolve(strict=True)
    storage.validate_path(state_root, Path(str(layout["runtime_root"])), "retained DEV state")
    certificate = _retained_certificate(state_root, compose)
    if certificate.get("image_id") != args.image_id:
        raise _fail("retained session certificate belongs to a different development image")

    return {
        "selected": selected,
        "layout": layout,
        "identity": identity,
        "control": control,
        "previous_root": root,
        "terminal_raw": terminal_raw,
        "terminal": terminal,
        "compose_raw": compose_raw,
        "compose": compose,
        "image_config": None,
        "state_root": state_root,
        "certificate": certificate,
        "expected_host_id": expected_host_id,
    }


def _container_snapshot(args: argparse.Namespace, bindings: Mapping[str, object]):
    from docker_compose_identity import validate_source_labels
    from docker_volume_dev import _validate_retained_service
    from docker_volume_stop_unadmitted import _validate_network

    control = bindings["control"]
    identity = bindings["identity"]
    compose = bindings["compose"]
    terminal = bindings["terminal"]
    ids = {"backend": args.backend_container_id, "frontend": args.frontend_container_id}
    backend_volumes = compose.get("services", {}).get("backend", {}).get("volumes", [])
    source_specs = [item for item in backend_volumes if isinstance(item, Mapping)
                    and item.get("target") == "/opt/fullmag/source"]
    if (len(source_specs) != 1 or source_specs[0].get("type") != "bind"
            or not isinstance(source_specs[0].get("source"), str)
            or Path(source_specs[0]["source"]).resolve(strict=True)
                != bindings["selected"].resolve(strict=True)):
        raise _fail("retained Compose source bind does not name the explicitly selected checkout")
    rows = json.loads(docker_capture("inspect", ids["backend"], ids["frontend"]).stdout)
    by_id = {row.get("Id"): row for row in rows if isinstance(row, Mapping)}
    if set(by_id) != set(ids.values()):
        raise _fail("exact backend/frontend inspection is incomplete or ambiguous")
    actual = {service: by_id[identifier] for service, identifier in ids.items()}
    image = args.image_id
    image_rows = json.loads(docker_capture("image", "inspect", image).stdout)
    if len(image_rows) != 1 or not isinstance(image_rows[0].get("Config"), Mapping):
        raise _fail("pinned development image inspection is incomplete")
    image_config = image_rows[0]["Config"]
    if (terminal.get("backend_container") != ids["backend"]
            or terminal.get("frontend_container") != ids["frontend"]):
        raise _fail("service IDs differ from the successful development receipt")
    for service, identifier in ids.items():
        row = actual[service]
        labels = row.get("Config", {}).get("Labels", {})
        state = row.get("State")
        expected_started = terminal.get(service + "_started_at")
        if (row.get("Id") != identifier or row.get("Image") != image
                or labels.get("com.docker.compose.project") != control.project
                or labels.get("com.docker.compose.service") != service
                or not isinstance(state, Mapping) or state.get("Running") is not True
                or type(state.get("Pid")) is not int or state["Pid"] <= 0
                or state.get("OOMKilled") is not False
                or state.get("StartedAt") != expected_started):
            raise _fail("pinned " + service + " is not the same running retained incarnation")
        validate_source_labels(row, identity)
        _validate_retained_service(
            compose, row, service, image_config, expected_started_at=expected_started,
        )
    _validate_network(actual, ids, control.project)
    return ids, actual, image_config


def _assert_group_consumers(control: BuildControl, operation, ids: Mapping[str, str]) -> str:
    from docker_compose_identity import validate_source_labels
    from docker_volume_unclaimed_cancellation import _project_container_ids, _volume_consumer_ids

    receipt = operation.get("receipt")
    attempt = receipt.get("attempt") if isinstance(receipt, Mapping) else None
    name = receipt.get("helper_container") if isinstance(receipt, Mapping) else None
    if not isinstance(attempt, str) or ATTEMPT_RE.fullmatch(attempt) is None or name != "fullmag-control-" + attempt:
        raise _fail("API-exit stop has no exact BuildControl helper identity")
    rows = json.loads(docker_capture("inspect", name).stdout)
    if len(rows) != 1:
        raise _fail("API-exit stop BuildControl helper inspection is ambiguous")
    helper = rows[0]
    config = helper.get("Config", {})
    labels = config.get("Labels", {})
    state = helper.get("State", {})
    if (not isinstance(helper.get("Id"), str) or CONTAINER_RE.fullmatch(helper["Id"]) is None
            or config.get("Image") != control.image
            or labels.get("com.docker.compose.project") != control.project
            or labels.get("com.docker.compose.service") != "build-control"
            or helper.get("HostConfig", {}).get("NetworkMode") != "none"
            or state.get("Running") is not True):
        raise _fail("BuildControl helper does not match the selected group and lease")
    validate_source_labels(helper, control.identity)
    mounts = helper.get("Mounts")
    control_mounts = [row for row in mounts if isinstance(row, Mapping)
                      and row.get("Destination") == "/control"] if isinstance(mounts, list) else []
    if (len(control_mounts) != 1 or control_mounts[0].get("Type") != "volume"
            or control_mounts[0].get("Name") != control.volume):
        raise _fail("BuildControl helper does not use the selected private volume")
    command = config.get("Cmd")
    command_text = " ".join(command) if isinstance(command, list) and all(
        isinstance(item, str) for item in command
    ) else ""
    expected_phase = receipt.get("phase")
    if (expected_phase not in {"api-exit-stop-preview", "api-exit-stop"}
            or "/control/" + expected_phase + "/attempts/" + attempt not in command_text
            or "/control/active" not in command_text):
        raise _fail("BuildControl helper does not hold this exact stop operation")
    expected = set(ids.values()) | {helper["Id"]}
    if (_project_container_ids(control.project) != expected
            or _volume_consumer_ids(control.volume) != expected):
        raise _fail("selected Compose project or private volume has an unknown consumer")
    return helper["Id"]


def _guest_probe_script(image_id: str, expected_host_id: str) -> str:
    """Embed the existing image-side store observer and add Ready-owner proof."""
    observer = Path(__file__).with_name("docker_volume_linux_supervision_stop.py").read_text(
        encoding="utf-8"
    )
    suffix = r'''
import fcntl, hashlib, json, os, pathlib, stat, sys
sys.path.insert(0, '/opt/fullmag')
import runtime_service
IMAGE_ID, EXPECTED_HOST_ID = sys.argv[1:3]

def need(condition, message):
    require(bool(condition), message)

paths = runtime_service.canonical_paths()
state = pathlib.Path('/state')
control = pathlib.Path('/opt/fullmag/runtime-control')
ledger = pathlib.Path('/host-ledger/ledger')
store = state / 'runs/docker-all/session-store'
owners = control / 'runtime-services'
need(paths.store == store, 'native process receipt selects a different accepted store')
live = runtime_service._service_status(paths)
runtime_service._validate_terminal_owner(live, state='ready', name='authenticated live service status')

# The native Ready owner holds OWNER.lock for its lifetime. Authenticate its
# existing lock inode and live service fingerprint without trying to acquire
# a competing exclusive lock. Ledger and store writers are separately fenced.
with ExitStack() as stack:
    lock_pins = []
    for path in (owners / 'STARTUP-GATE.lock', owners / 'LAUNCH.lock', owners / 'OWNER.lock'):
        fd = open_existing(path, os.O_RDONLY)
        stack.callback(os.close, fd)
        info = os.fstat(fd)
        need(stat.S_ISREG(info.st_mode) and info.st_nlink == 1, 'runtime owner lock inode is invalid')
        lock_pins.append((path, fd, (info.st_dev, info.st_ino)))
    descriptors = []
    for path in (ledger / 'WRITER.lock', store / 'WRITER.lock'):
        fd = open_existing(path, os.O_RDONLY)
        stack.callback(os.close, fd)
        info = os.fstat(fd)
        need(stat.S_ISREG(info.st_mode) and info.st_nlink == 1, 'accepted-store/ledger writer lock is invalid')
        fcntl.flock(fd, fcntl.LOCK_EX | fcntl.LOCK_NB)
        descriptors.append((path, fd, (info.st_dev, info.st_ino)))

    process_raw = read(control / 'runtime-service/process-tree.json')
    process = decode(process_raw)
    need(process.get('schema') == 'fullmag.docker-process-tree.v1'
         and process.get('state') == 'failed_outcome_retained'
         and process.get('error') == 'Fullmag API exited unexpectedly (-6)'
         and process.get('api_exit_code') == -6
         and process.get('api_diagnostic_only') is False
         and process.get('runtime_pid') is None
         and process.get('accepted_store') == str(store)
         and 'terminal_service_owner' not in process,
         'process tree is not the exact post-Ready API SIGABRT receipt')
    api_pid = process.get('api_pid')
    need(type(api_pid) is int and api_pid > 0, 'API exit receipt has no process identity')
    ready_pin = process.get('service_owner')
    need(isinstance(ready_pin, dict) and ready_pin.get('state') == 'ready',
         'failed process receipt omitted its original Ready owner pin')
    runtime_service._validate_terminal_owner(ready_pin, state='ready', name='process receipt Ready pin')
    owner_raw = read(owners / 'OWNER.json')
    owner = decode(owner_raw)
    runtime_service._validate_terminal_owner(owner, state='ready', name='persisted Ready owner')
    owner_pin_path = runtime_service._owner_pin_path(paths, owner)
    pin_raw = read(owner_pin_path)
    owner_pin = decode(pin_raw)
    runtime_service._validate_terminal_owner(owner_pin, state='ready', name='durable Ready owner pin')
    need(runtime_service._owner_fingerprint(live) == runtime_service._owner_fingerprint(owner)
         == runtime_service._owner_fingerprint(owner_pin)
         == runtime_service._owner_fingerprint(ready_pin),
         'live native service, OWNER, durable pin, and failed receipt differ')
    runtime_service._accepted_store_owner_pin_path(paths, owner_pin_path)

    launch_raw = read(owners / 'LAUNCH.json')
    launch = decode(launch_raw)
    need(set(launch) == {'schema_version', 'launch_id', 'state', 'pid'}
         and launch.get('schema_version') == 'runtime_service_launch.v1'
         and launch.get('state') == 'ready' and launch.get('pid') == owner.get('pid')
         and isinstance(launch.get('launch_id'), str)
         and re.fullmatch('[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}', launch['launch_id']),
         'runtime service launch record is not the exact Ready owner')

    expected_processes = {owner['pid']} | {child['pid'] for child in owner['children']}
    live_native = set()
    proc = pathlib.Path('/proc')
    for entry in proc.iterdir():
        if not entry.name.isdigit():
            continue
        try:
            executable = os.readlink(entry / 'exe')
        except (FileNotFoundError, PermissionError, ProcessLookupError):
            continue
        candidate = pathlib.Path(executable)
        if candidate.parent == pathlib.Path('/opt/fullmag/package/bin') and candidate.name.startswith('fullmag'):
            live_native.add(int(entry.name))
    need(not (proc / str(api_pid)).exists(), 'API process PID is still present or has been reused')
    need(live_native == expected_processes, 'unexpected native package process or missing Ready owner process')

    certificate_raw = read(state / 'linux-native-host.json')
    certificate = decode(certificate_raw)
    need(certificate == decode(read(state / '.fullmag-linux-native-owner.json'))
         and certificate.get('schema') == 'fullmag.linux-native-host.v1'
         and certificate.get('storage_profile') == 'linux-native-v1'
         and certificate.get('role') == 'session' and certificate.get('owner_scope') == 'docker-linux'
         and certificate.get('restart_verified') is True
         and certificate.get('image_id') == IMAGE_ID
         and certificate.get('host_inode') == state.stat().st_ino
         and certificate.get('host_device') == state.stat().st_dev,
         'Linux session storage certificate or image binding differs')
    owner_token, engine_id = certificate.get('owner_token'), certificate.get('engine_id')
    need(isinstance(owner_token, str) and re.fullmatch('[0-9a-f]{32}', owner_token)
         and isinstance(engine_id, str) and engine_id,
         'Linux session store identity is incomplete')
    sentinel = (owner_token + ':' + IMAGE_ID).encode()
    need(read(state / '.linux-native-sentinel') == sentinel
         and read(state / '.linux-native-restart') == sentinel
         and certificate.get('restart_expected_sha256') == sha(sentinel),
         'Linux restart sentinel differs')
    store_identity = {'schema': 'fullmag.linux-native-store-identity.v1',
                      'engine_id': engine_id, 'owner_token': owner_token,
                      'relative_state_path': 'runs/docker-all/session-store'}
    store_id = 'sha256:' + sha(canonical(store_identity))
    store_proof = observe_store(store, ledger, store_id, terminal_only=True)
    need(store_proof.get('store_id') == store_id
         and store_proof.get('terminal_runs') == sorted(store_proof.get('catalogs', {}))
         and not store_proof.get('held_manual_runs')
         and not store_proof.get('leases')
         and all(row.get('state') == 'released' for row in store_proof.get('reservations', [])),
         'accepted catalogs are not terminal or an active lease/reservation remains')

    ledger_raw = read(ledger / 'HOST_RESOURCE_LEDGER.json')
    ledger_doc = decode(ledger_raw)
    policy = ledger_doc.get('policy')
    node_policy = ledger_doc.get('node_policy')
    reservations = ledger_doc.get('reservations')
    pending = ledger_doc.get('pending_transactions', [])
    need(os.environ.get('FULLMAG_GROUP_LEDGER_HOST_ID') == EXPECTED_HOST_ID
         and ledger_doc.get('schema_version') == 'host_resource_ledger.v4'
         and isinstance(policy, dict) and policy.get('host_id') == EXPECTED_HOST_ID
         and isinstance(node_policy, dict) and node_policy.get('host_id') == EXPECTED_HOST_ID
         and isinstance(reservations, list)
         and all(row.get('state') == 'released' for row in reservations)
         and isinstance(pending, list) and pending == [],
         'group ledger host, schema, or pending transaction state differs')
    stable_ledger, observed_snapshot_sha256 = _stable_ledger_projection(ledger_doc)
    stable_ledger_sha256 = sha(canonical(stable_ledger))
    stable_store_proof = dict(store_proof)
    stable_store_proof['ledger_sha256'] = stable_ledger_sha256
    config_raw = read(paths.config)
    config = decode(config_raw)
    need(config.get('store_root') == str(store), 'native runtime config selects a different accepted store')
    native_sha = binary_sha('/opt/fullmag/package/bin/fullmag-runtime-service')
    for path, fd, identity in [*lock_pins, *descriptors]:
        now = os.fstat(fd)
        current = os.stat(path, follow_symlinks=False)
        need((now.st_dev, now.st_ino) == identity == (current.st_dev, current.st_ino),
             'runtime/store/ledger lock inode changed during observation')

    summaries = {}
    for run_id, tasks in store_proof['catalogs'].items():
        summaries[run_id] = [
            {'task_id': task.get('task_id'), 'lifecycle': task.get('lifecycle')}
            for task in tasks
        ]
    result = {
        'schema': 'fullmag.docker-api-exit-stop-guest-proof.v1',
        'process_receipt_sha256': sha(process_raw),
        'owner_fingerprint': runtime_service._owner_fingerprint(owner),
        'owner_pin_sha256': sha(pin_raw),
        'launch_sha256': sha(launch_raw),
        'runtime_config_sha256': sha(config_raw),
        'native_binary_sha256': native_sha,
        'certificate_sha256': sha(certificate_raw),
        'api_pid': api_pid,
        'native_process_ids': sorted(live_native),
        'store_id': store_id,
        'store_proof_sha256': sha(canonical(stable_store_proof)),
        'store_proof': stable_store_proof,
        'terminal_runs': store_proof['terminal_runs'],
        'catalogs': summaries,
        'held_manual_runs': store_proof['held_manual_runs'],
        'active_lease_count': len(store_proof['leases']),
        'active_reservation_count': sum(row.get('state') != 'released' for row in store_proof['reservations']),
        'ledger_stable_sha256': stable_ledger_sha256,
        'ledger_stable_document': stable_ledger,
        'ledger_observation_sha256': sha(ledger_raw),
        'ledger_snapshot_sha256_observed': observed_snapshot_sha256,
        'ledger_host_id': EXPECTED_HOST_ID,
        'pending_transactions': ledger_doc.get('pending_transactions', []),
        'writer_locks': [str(path) for path, _, _ in descriptors],
        'owner_lock_inodes': [[str(path), identity[0], identity[1]] for path, _, identity in lock_pins],
    }
    result_raw = json.dumps(result, sort_keys=True, separators=(',', ':')).encode()
    need(len(result_raw) <= 8 * 1024 * 1024, 'guest proof exceeds the BuildControl document bound')
    sys.stdout.buffer.write(result_raw)
'''
    return observer + "\n" + inspect.getsource(_stable_ledger_projection) + "\n" + suffix


def _guest_probe(backend_id: str, image_id: str, expected_host_id: str) -> dict[str, object]:
    script = _guest_probe_script(image_id, expected_host_id)
    result = docker_capture(
        "exec", backend_id, "/usr/local/bin/python3", "-B", "-c", script,
        image_id, expected_host_id, timeout=120,
    )
    if result.returncode:
        raise _fail("locked image-side stop preflight failed: "
                    + result.stderr.decode("utf-8", "replace")[-2048:])
    return _json(result.stdout, "image-side API-exit stop proof")


def _operation_helper_id(operation) -> str:
    receipt = operation.get("receipt")
    value = receipt.get("helper_container_id") if isinstance(receipt, Mapping) else None
    if not isinstance(value, str) or CONTAINER_RE.fullmatch(value) is None:
        raise _fail("BuildControl operation helper container ID is not pinned")
    return value


def _snapshot_plan(args: argparse.Namespace, bindings: Mapping[str, object], operation) -> dict[str, object]:
    from docker_volume_stop_unadmitted import _preflight_terminal_process_receipt

    control = bindings["control"]
    ids, actual, _ = _container_snapshot(args, bindings)
    _assert_group_consumers(control, operation, ids)
    backend = actual["backend"]
    _preflight_terminal_process_receipt(backend, control)
    before_root = "runtime-control/runtime-service/process-tree.json"
    process_raw = _read_raw(control, before_root)
    assert process_raw is not None
    process = _json(process_raw, "canonical process receipt")
    process_sha = validate_pre_stop_receipt(
        process, args.process_receipt_sha256, _sha256(process_raw)
    )
    guest = _guest_probe(args.backend_container_id, args.image_id, bindings["expected_host_id"])
    if guest.get("process_receipt_sha256") != process_sha:
        raise _fail("image-side process receipt changed during the host preflight")
    ledger_observation_sha256 = guest.pop("ledger_observation_sha256", None)
    ledger_snapshot_sha256_observed = guest.pop("ledger_snapshot_sha256_observed", None)
    operation["receipt"].update(
        ledger_observation_sha256=ledger_observation_sha256,
        ledger_snapshot_sha256_observed=ledger_snapshot_sha256_observed,
        ledger_stable_sha256=guest.get("ledger_stable_sha256"),
        store_proof_sha256=guest.get("store_proof_sha256"),
    )
    state_snapshots = {}
    for service, row in actual.items():
        state = row["State"]
        state_snapshots[service] = {
            "id": row["Id"], "image_id": row["Image"], "started_at": state["StartedAt"],
            "running": state["Running"], "pid": state["Pid"], "restart_count": row.get("RestartCount"),
        }
    source_mount = next(
        mount for mount in backend["Mounts"] if mount.get("Destination") == "/opt/fullmag/source"
    )
    return {
        "schema": PLAN_SCHEMA,
        "attempt": args.attempt,
        "config_sha256": args.config_sha256,
        "source_root": str(bindings["selected"]),
        "source_identity": {
            key: bindings["identity"].get(key)
            for key in ("project_id", "worktree_id", "checkout_kind")
        },
        "frontend_port": args.port,
        "backend_container_id": ids["backend"],
        "frontend_container_id": ids["frontend"],
        "image_id": args.image_id,
        "backend_started_at": bindings["terminal"]["backend_started_at"],
        "frontend_started_at": bindings["terminal"]["frontend_started_at"],
        "development_terminal_sha256": _sha256(bindings["terminal_raw"]),
        "compose_document_sha256": _sha256(bindings["compose_raw"]),
        "service_states": state_snapshots,
        "source_mount": {key: source_mount.get(key) for key in ("Type", "Source", "Destination", "RW")},
        "process_receipt_sha256": process_sha,
        "api_exit_code": process["api_exit_code"],
        "runtime_owner_and_store_proof": guest,
    }


def _load_reviewed_plan(control: BuildControl, expected_sha256: str, inputs: Mapping[str, object]):
    expected_sha256 = _valid_sha(expected_sha256, "reviewed plan digest")
    preview_receipt = control.read("api-exit-stop-preview/verified.json", optional=True)
    if (not isinstance(preview_receipt, Mapping)
            or preview_receipt.get("phase") != "api-exit-stop-preview"
            or preview_receipt.get("state") != "succeeded"
            or preview_receipt.get("preview_plan_sha256") != expected_sha256
            or preview_receipt.get("inputs", {}).get("attempt") != inputs["attempt"]
            or preview_receipt.get("inputs", {}).get("config_sha256") != inputs["config_sha256"]
            or preview_receipt.get("inputs", {}).get("source_root") != inputs["source_root"]
            or preview_receipt.get("inputs", {}).get("image_id") != inputs["image_id"]
            or preview_receipt.get("inputs", {}).get("process_receipt_sha256") != inputs["process_receipt_sha256"]):
        raise _fail("apply requires the latest successful preview for these exact immutable pins")
    attempt = preview_receipt.get("attempt")
    if not isinstance(attempt, str) or ATTEMPT_RE.fullmatch(attempt) is None:
        raise _fail("successful preview receipt has no immutable attempt identity")
    raw = _read_raw(control, "api-exit-stop-preview/attempts/" + attempt + "/plan.json")
    assert raw is not None
    plan = _json(raw, "reviewed API-exit stop plan")
    if plan_sha256(plan) != expected_sha256:
        raise _fail("successful preview plan bytes differ from their receipt pin")
    return plan


def _stopped_backend(backend_id: str, *, timeout: float = 75.0) -> dict[str, object]:
    deadline = time.monotonic() + timeout
    while True:
        rows = json.loads(docker_capture("inspect", backend_id, timeout=60).stdout)
        if len(rows) != 1 or rows[0].get("Id") != backend_id:
            raise _fail("backend stopped inspection is ambiguous")
        row = rows[0]
        state = row.get("State")
        if not isinstance(state, Mapping):
            raise _fail("backend stopped state is unavailable")
        if state.get("Running") is False:
            return row
        if time.monotonic() >= deadline:
            raise _fail("TERM outcome is not confirmed; no escalation or repeated signal was sent")
        time.sleep(0.5)


def _verify_frontend(frontend_id: str, image_id: str, started_at: str) -> dict[str, object]:
    rows = json.loads(docker_capture("inspect", frontend_id, timeout=60).stdout)
    if len(rows) != 1:
        raise _fail("frontend inspection after backend drain is ambiguous")
    row = rows[0]
    state = row.get("State")
    if (row.get("Id") != frontend_id or row.get("Image") != image_id
            or not isinstance(state, Mapping) or state.get("Running") is not True
            or state.get("StartedAt") != started_at
            or type(state.get("Pid")) is not int or state["Pid"] <= 0):
        raise _fail("frontend changed while draining the exact backend")
    return row


def stop_api_exit(args: argparse.Namespace) -> dict[str, object]:
    bindings = _load_bindings(args)
    control = bindings["control"]
    inputs = {
        "attempt": args.attempt,
        "config_sha256": args.config_sha256,
        "source_root": str(bindings["selected"]),
        "image_id": args.image_id,
        "backend_container_id": args.backend_container_id,
        "frontend_container_id": args.frontend_container_id,
        "process_receipt_sha256": args.process_receipt_sha256,
        "port": args.port,
    }
    preview = bool(args.preview)
    expected_plan_sha = args.plan_sha256
    if preview and expected_plan_sha is not None:
        raise _fail("preview does not accept an apply plan digest")
    if not preview and (not isinstance(expected_plan_sha, str)
                        or SHA256_RE.fullmatch(expected_plan_sha) is None):
        raise _fail("apply requires the reviewed preview plan digest")
    reviewed_plan = None if preview else _load_reviewed_plan(control, expected_plan_sha, inputs)
    phase = "api-exit-stop-preview" if preview else "api-exit-stop"
    with control.operation(phase, inputs) as operation:
        operation["receipt"].update(state="validating-api-exit-stop")
        # Re-read retained identities under the active BuildControl lease.
        fresh = _load_bindings(args)
        for key in ("terminal_raw", "compose_raw"):
            if fresh[key] != bindings[key]:
                raise _fail("successful development receipt or Compose document changed during stop setup")
        current_plan = _snapshot_plan(args, fresh, operation)
        digest = plan_sha256(current_plan)
        if preview:
            control.write(operation["root"] + "/plan.json", current_plan)
            operation["receipt"].update(
                state="succeeded", preview_plan_sha256=digest,
                process_receipt_sha256=current_plan["process_receipt_sha256"],
                runtime_owner_fingerprint=current_plan["runtime_owner_and_store_proof"]["owner_fingerprint"],
                stop_applied=False,
            )
            return {
                "state": "preview-passed", "stop_applied": False,
                "plan_sha256": digest, "plan": operation["root"] + "/plan.json",
                "backend_container_id": args.backend_container_id,
                "frontend_container_id": args.frontend_container_id,
                "api_exit_code": -6,
                "store_mutated": False,
            }
        require_unchanged_plan(reviewed_plan, current_plan, expected_plan_sha)
        # Recheck the process receipt one last time, then durably record intent.
        process_raw = _read_raw(control, "runtime-control/runtime-service/process-tree.json")
        assert process_raw is not None
        process = _json(process_raw, "canonical process receipt immediately before TERM")
        validate_pre_stop_receipt(process, args.process_receipt_sha256, _sha256(process_raw))
        stop_intent = {
            "schema": "fullmag.docker-api-exit-stop-intent.v1",
            "plan_sha256": digest,
            "backend_container_id": args.backend_container_id,
            "backend_started_at": fresh["terminal"]["backend_started_at"],
            "image_id": args.image_id,
            "process_receipt_sha256": args.process_receipt_sha256,
            "signal": "TERM",
            "signal_count": 1,
        }
        operation["receipt"].update(
            state="term-intent-durable", stop_plan_sha256=digest,
            stop_signal="TERM", stop_signal_count=1,
        )
        control.write(operation["root"] + "/preflight.json", current_plan)
        control.write(operation["root"] + "/stop-intent.json", stop_intent)
        control.write(operation["root"] + "/receipt.json", operation["receipt"])
        operation["daemon_pending"] = True

        # PID 1's image-owned SIGTERM handler calls runtime_service.stop(handle),
        # which authenticates the ready owner and the native service-drain CLI.
        docker_capture("kill", "--signal", "TERM", args.backend_container_id, timeout=60)
        stopped = _stopped_backend(args.backend_container_id)
        if (stopped.get("Image") != args.image_id
                or stopped.get("State", {}).get("StartedAt") != fresh["terminal"]["backend_started_at"]):
            raise _fail("Docker stopped a different backend incarnation")
        _verify_frontend(
            args.frontend_container_id, args.image_id, fresh["terminal"]["frontend_started_at"]
        )
        from docker_volume_stop_unadmitted import _read_terminal_process_receipt
        terminal_raw, terminal_process = _read_terminal_process_receipt(stopped, control)
        drained = validate_terminal_drain(
            process, terminal_process, stopped,
            backend_id=args.backend_container_id, image_id=args.image_id,
            started_at=fresh["terminal"]["backend_started_at"],
        )
        if terminal_raw != canonical(terminal_process) + b"\n":
            raise _fail("canonical terminal process receipt bytes are not normalized")
        terminal_receipt = {
            "schema": "fullmag.docker-api-exit-stop-terminal.v1",
            "plan_sha256": digest,
            "backend_container_id": args.backend_container_id,
            "frontend_container_id": args.frontend_container_id,
            "backend_exit_code": stopped["State"]["ExitCode"],
            "api_exit_code": -6,
            "process_receipt_sha256": _sha256(terminal_raw),
            "native_owner_state": drained["terminal_service_owner"]["state"],
            "store_mutated": False,
            "resource_leases": "untouched",
            "signal": "TERM",
            "signal_count": 1,
        }
        control.write(operation["root"] + "/authenticated-drain.json", terminal_receipt)
        operation["daemon_pending"] = False
        operation["receipt"].update(
            state="succeeded", stop_applied=True,
            terminal_receipt_sha256=_sha256(canonical(terminal_receipt)),
            process_receipt_sha256=_sha256(terminal_raw),
            native_owner_state="drained", resource_leases="untouched",
            store_mutated=False,
        )
        return terminal_receipt


def main(argv: list[str] | None = None) -> int:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--repo-root", type=Path, required=True)
    parser.add_argument("--source-root", type=Path, required=True)
    parser.add_argument("--attempt", required=True)
    parser.add_argument("--config-sha256", required=True)
    parser.add_argument("--port", type=int, required=True)
    parser.add_argument("--backend-container-id", required=True)
    parser.add_argument("--frontend-container-id", required=True)
    parser.add_argument("--image-id", required=True)
    parser.add_argument("--process-receipt-sha256", required=True)
    mode = parser.add_mutually_exclusive_group(required=True)
    mode.add_argument("--preview", action="store_true")
    mode.add_argument("--apply", action="store_true")
    parser.add_argument("--plan-sha256")
    args = parser.parse_args(argv)
    try:
        if args.preview and args.plan_sha256 is not None:
            raise _fail("preview does not accept --plan-sha256")
        result = stop_api_exit(args)
        print(json.dumps(result, ensure_ascii=False, sort_keys=True))
        return 0
    except (BuildControlError, ValueError, OSError, json.JSONDecodeError) as error:
        print("docker-volume-api-exit-stop: " + str(error), file=sys.stderr)
        return 2


if __name__ == "__main__":
    raise SystemExit(main())
