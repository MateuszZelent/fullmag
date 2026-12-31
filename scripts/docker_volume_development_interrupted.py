"""Confirm a pinned interrupted DEV start or resume; never start services."""
from __future__ import annotations
import argparse
import copy
import hashlib
import json
import io
import os
import re
import tarfile
import uuid
import time
import threading
from contextlib import contextmanager
from pathlib import Path
import shlex
import subprocess
from docker_build_control import (MAX_LOG_BYTES, BuildControl, BuildControlError, bounded_capture,
                                  canonical, docker_capture, toolchain_configuration)
from docker_volume_reconcile import SHA, TOKEN, digest, fingerprint, read_raw, require, write_immutable
from docker_volume_activation_reconcile import (
    _probe_helper_absence,
    _validate_helper,
    _validate_helper_logged,
)
from docker_volume_toolchain_reconcile import host_clients, potential_build_client
from docker_dev_host import docker_argv
from docker_engine_inventory import current_engine, managed_engine

SCHEMA = "fullmag.docker-development-interrupted.v1"
STARTING_SERVICES_SCHEMA = "fullmag.docker-development-starting-services-interrupted.v1"
RESUME_SCHEMA = "fullmag.docker-resume-interrupted.v1"
PUBLICATION_SCHEMA = "fullmag.docker-resume-publication-observation-interrupted.v1"
PUBLICATION_ERROR = "Docker observation exceeded its time/output budget during docker_capture (timeout=90s); daemon resources retained"
RESUME_SCHEMAS = {RESUME_SCHEMA, PUBLICATION_SCHEMA}
PUBLICATION_FILES = {
    "owner": "/state/runs/docker-all/session-store/runtime-services/OWNER.json",
    "process": "/opt/fullmag/runtime-control/runtime-service/process-tree.json",
    "config": "/opt/fullmag/runtime-control/runtime-service/docker-all.json",
    "request": "/opt/fullmag/runtime-control/worker-cgroup/request.json",
    "ready": "/opt/fullmag/runtime-control/worker-cgroup/ready.json",
}
PUBLICATION_CONTROL_FILES = {
    "owner": "runtime-control/runtime-services/OWNER.json",
    "process": "runtime-control/runtime-service/process-tree.json",
    "config": "runtime-control/runtime-service/docker-all.json",
    "request": "runtime-control/worker-cgroup/request.json",
    "ready": "runtime-control/worker-cgroup/ready.json",
}
STORAGE_FILES = (".fullmag-linux-native-owner.json", ".linux-native-sentinel", ".linux-native-restart", ".linux-native-probe.json")
GATE_FAILURE_SCHEMA = "fullmag.docker-development-gate-failed.v1"
GATE_ACTIVE_HELPER_SCHEMA = "fullmag.docker-development-gate-active-helper-interrupted.v1"
GATE_FAILURE_SCHEMAS = {GATE_FAILURE_SCHEMA, GATE_ACTIVE_HELPER_SCHEMA}
GATE_FAILURE_MESSAGE = "Linux native host admission did not become ready"
GATE_RUNTIME_ABSENT_PATHS = (
    "runtime-control/runtime-services/OWNER.json",
    "runtime-control/runtime-services/LAUNCH.json",
    "runtime-control/runtime-services/OWNER.lock",
    "runtime-control/runtime-service/process-tree.json",
    "runtime-control/runtime-service/docker-all.json",
)
CONTROLLERS = ("docker_build_control.py", "docker_volume_dev.py", "docker_volume_reconcile.py",
               "docker_volume_activation_reconcile.py", "docker_volume_toolchain_reconcile.py",
               "docker_volume_prestart_recovery.py")
GATE_ACTIVE_HELPER_CONTROLLERS = CONTROLLERS + ("docker_dev_up.py",)


def _phase(r):
    return "resume" if r["schema"] in RESUME_SCHEMAS else "development"


def _compose_relative(r):
    attempt = r["base_attempt"] if r["schema"] in RESUME_SCHEMAS else r["attempt"]
    return "development/attempts/" + attempt + "/compose.json"


def _compose_mount(document, service, target):
    services = document.get("services") if isinstance(document, dict) else None
    definition = services.get(service) if isinstance(services, dict) else None
    mounts = definition.get("volumes") if isinstance(definition, dict) else None
    matches = [mount for mount in mounts or ()
               if isinstance(mount, dict) and mount.get("target") == target]
    require(len(matches) == 1, "Retained Compose mount is missing or ambiguous: " + service + target)
    return matches[0]


def _compose_state_root(document):
    mount = _compose_mount(document, "backend", "/state")
    source = mount.get("source")
    require(mount.get("type") == "bind" and isinstance(source, str)
            and Path(source).is_absolute() and "\x00" not in source,
            "Initial Linux state bind is not an absolute host directory")
    return Path(source)


def _compose_volume_name(document, service, target):
    mount = _compose_mount(document, service, target)
    volumes = document.get("volumes")
    source = mount.get("source")
    definition = volumes.get(source) if isinstance(volumes, dict) and isinstance(source, str) else None
    name = definition.get("name") if isinstance(definition, dict) else None
    require(mount.get("type") == "volume" and isinstance(name, str) and bool(name),
            "Retained Compose named volume is incomplete: " + service + target)
    return name


def validate_gate_container_mounts(actual, service, document, state_root):
    """Tie the stopped container's package/session mounts to retained Compose."""
    actual_mounts = actual.get("Mounts")
    require(isinstance(actual_mounts, list), "Initial-gate container has no mount inventory")
    by_target = {mount.get("Destination"): mount for mount in actual_mounts if isinstance(mount, dict)}
    require(len(by_target) == len(actual_mounts), "Initial-gate container mount inventory is ambiguous")
    if service == "backend":
        expected = {
            "/build": ("volume", _compose_volume_name(document, service, "/build"), True),
            "/opt/fullmag/package": ("volume", _compose_volume_name(document, service, "/opt/fullmag/package"), True),
            "/opt/fullmag/control": ("volume", _compose_volume_name(document, service, "/opt/fullmag/control"), True),
            "/opt/fullmag/runtime-control": ("volume", _compose_volume_name(document, service, "/opt/fullmag/runtime-control"), True),
            "/state/runs/docker-all/session-store/runtime-services": (
                "volume", _compose_volume_name(document, service,
                    "/state/runs/docker-all/session-store/runtime-services"), True),
        }
        state_compose = _compose_mount(document, service, "/state")
        expected["/state"] = ("bind", str(Path(state_compose["source"]).resolve(strict=True)), True)
    elif service == "frontend":
        expected = {
            "/state/development": ("volume", _compose_volume_name(document, service, "/state/development"), True),
            "/opt/fullmag/control": ("volume", _compose_volume_name(document, service, "/opt/fullmag/control"), False),
        }
    else:
        require(False, "Unexpected initial-gate service")
    for target, (kind, source, writable) in expected.items():
        mount = by_target.get(target)
        require(isinstance(mount, dict) and mount.get("Type") == kind and mount.get("RW") is writable,
                "Initial-gate retained mount mode differs: " + service + target)
        observed = mount.get("Source") if kind == "bind" else mount.get("Name")
        daemon_pin = document["services"][service].get("x-fullmag-daemon-binds", {}).get(target)
        pinned_wsl_alias = (kind == "bind" and isinstance(observed, str)
            and observed.startswith("/run/desktop/mnt/host/wsl/") and observed == daemon_pin)
        require(observed == source or pinned_wsl_alias,
                "Initial-gate retained mount source differs: " + service + target)
    if service == "backend":
        require(str(_compose_state_root(document).resolve(strict=True)) == str(Path(state_root).resolve(strict=True)),
                "Initial-gate state root differs from the pinned Compose bind")


def validate_gate_log(raw):
    """Accept only the bounded initial Linux admission failure, before API handoff."""
    require(isinstance(raw, bytes) and 0 < len(raw) <= MAX_LOG_BYTES,
            "Pinned backend log is outside its 32 MiB bound")
    required = (
        b"backend-dev: phase=make state=complete exit_code=0",
        b"backend-dev: phase=start state=handoff",
        b"backend-dev: phase=package state=verify-complete",
        b"backend-dev: phase=gate state=start profile=linux-native-v1",
    )
    lines = raw.splitlines()
    positions = []
    for marker in required:
        matches = [index for index, line in enumerate(lines) if line.startswith(marker)]
        positions.append(matches[0] if matches else -1)
    require(all(position >= 0 for position in positions) and positions == sorted(positions),
            "Backend log does not prove completed Make/package verification and Linux gate start")
    terminal = ("backend-dev: " + GATE_FAILURE_MESSAGE).encode()
    nonempty_lines = raw.rstrip(b"\r\n").splitlines()
    require(bool(nonempty_lines) and nonempty_lines[-1] == terminal,
            "Backend log does not end at the pinned Linux admission failure")
    require(not any(line.startswith(b"backend-dev: phase=gate state=complete") for line in lines)
            and not any(line.startswith(b"backend-dev: phase=api state=exec") for line in lines),
            "Backend log proves gate completion or API execution")


def validate_gate_package_documents(receipt_raw, provenance_raw, r, backend_image):
    """Bind the retained successful package receipt to provenance and its image."""
    gate = r["gate_failure"]
    require(0 < len(receipt_raw) <= 8 * 1024 * 1024
            and 0 < len(provenance_raw) <= 8 * 1024 * 1024,
            "Stopped package document exceeds its 8 MiB bound")
    receipt_sha256, provenance_sha256 = digest(receipt_raw), digest(provenance_raw)
    require(receipt_sha256 == gate["package_receipt_sha256"]
            and provenance_sha256 == gate["provenance_sha256"],
            "Stopped package receipt/provenance CAS differs")
    try:
        receipt, provenance = json.loads(receipt_raw), json.loads(provenance_raw)
    except (UnicodeDecodeError, json.JSONDecodeError, TypeError) as error:
        raise BuildControlError("Stopped package receipt/provenance is not valid JSON") from error
    require(isinstance(receipt, dict) and receipt.get("schema") == "fullmag.direct-compose.backend-build-receipt.v1"
            and receipt.get("state") == "succeeded"
            and receipt.get("operation") in {"direct-compose-build", "direct-compose-cache-reuse"}
            and isinstance(receipt.get("source"), dict)
            and receipt["source"].get("resolved_commit") == gate["build_source_commit"],
            "Stopped package receipt is not the pinned successful build")
    require(isinstance(provenance, dict)
            and provenance.get("schema") == "fullmag.docker-all-image.v1"
            and provenance.get("state") == "succeeded"
            and provenance.get("image_id") == backend_image
            and provenance.get("commit") == gate["build_source_commit"]
            and provenance.get("package_root") == "/opt/fullmag/package"
            and provenance.get("backend_build_receipt") == "/opt/fullmag/package/backend-build-receipt.json"
            and provenance.get("backend_build_receipt_schema") == receipt["schema"]
            and provenance.get("build_receipt_sha256") == receipt_sha256,
            "Stopped runtime provenance does not bind the pinned image and build receipt")
    return {"receipt_sha256": receipt_sha256, "provenance_sha256": provenance_sha256}


def validate_gate_host_documents(certificate_raw, owner_raw, sentinel_raw, r, backend_image,
                                 engine_id, local_identity):
    """Validate the unchanged, pre-probe Linux storage certificate/owner/sentinel."""
    gate = r["gate_failure"]
    require(certificate_raw == owner_raw
            and digest(certificate_raw) == r["storage_certificate_sha256"]
            == gate["owner_marker_sha256"]
            and digest(sentinel_raw) == gate["sentinel_sha256"],
            "Linux host certificate, owner marker, or sentinel CAS differs")
    try:
        certificate = json.loads(certificate_raw)
    except (UnicodeDecodeError, json.JSONDecodeError, TypeError) as error:
        raise BuildControlError("Linux host certificate is not valid JSON") from error
    identity = gate["storage_identity"]
    token = certificate.get("owner_token") if isinstance(certificate, dict) else None
    require(isinstance(certificate, dict)
            and certificate.get("schema") == "fullmag.linux-native-host.v1"
            and certificate.get("storage_profile") == "linux-native-v1"
            and certificate.get("role") == "session"
            and certificate.get("owner_scope") == "docker-linux"
            and certificate.get("restart_verified") is False
            and isinstance(token, str) and len(token) == 32
            and all(character in "0123456789abcdef" for character in token)
            and certificate.get("image_id") == backend_image
            and certificate.get("engine_id") == engine_id
            and certificate.get("host_inode") == identity["root_inode"]
            and certificate.get("host_device") == identity["retained_device"]
            and identity["observed_device"] == identity["retained_device"]
            and isinstance(local_identity, dict)
            and all(certificate.get(key) == value for key, value in local_identity.items()),
            "Linux host certificate scope, image, storage identity, or restart state differs")
    payload = (token + ":" + backend_image).encode("ascii")
    require(sentinel_raw == payload
            and certificate.get("restart_expected_sha256") == digest(payload),
            "Linux native sentinel does not match the pending host owner")
    return certificate


def _require_empty_run_store(store):
    """Reject all session/run files while allowing the launcher's empty directories."""
    require(store.is_dir() and not store.is_symlink(), "Initial Linux session store is missing or unsafe")
    pending, visited = [store], 0
    while pending:
        parent = pending.pop()
        try:
            entries = list(parent.iterdir())
        except OSError as error:
            raise BuildControlError("Cannot inspect the initial Linux session store") from error
        visited += len(entries)
        require(visited <= 4096 and len(parent.relative_to(store).parts) <= 32,
                "Initial Linux session store exceeds its inspection bound")
        for entry in entries:
            require(not entry.is_symlink(), "Initial Linux session store contains a symlink")
            if entry.is_dir():
                pending.append(entry)
            else:
                require(False, "Initial Linux session store contains runtime/run-intent data")


def validate_gate_runtime_absence(state, runtime_records):
    """Prove there is no runtime owner, process receipt, probe, or nonempty run store."""
    require(isinstance(runtime_records, dict) and set(runtime_records) == set(GATE_RUNTIME_ABSENT_PATHS)
            and all(value is None for value in runtime_records.values()),
            "Linux runtime OWNER/LAUNCH/process/configuration records are present")
    state = Path(state)
    require(state.is_dir() and not state.is_symlink() and state.resolve(strict=True) == state,
            "Initial Linux state root is missing or noncanonical")
    for path in (state / "runs", state / "runs" / "docker-all",
                 state / "runs" / "docker-all" / "session-store"):
        require(path.is_dir() and not path.is_symlink() and path.resolve(strict=True) == path,
                "Initial Linux run-store path is missing or noncanonical")
    for name in (".linux-native-restart", ".linux-native-probe.json"):
        require(not (state / name).exists() and not (state / name).is_symlink(),
                "Linux restart/probe evidence already exists")
    require(not any(state.glob(".linux-native-probe-*")), "Linux native probe scratch already exists")
    _require_empty_run_store(state / "runs" / "docker-all")


def _stopped_package_documents(backend, r=None):
    documents = {}
    for name, path in (("receipt", "/opt/fullmag/package/backend-build-receipt.json"),
                       ("provenance", "/opt/fullmag/control/backend/runtime-provenance.json")):
        result = docker_capture("cp", backend["Id"] + ":" + path, "-")
        require(len(result.stdout) <= 8 * 1024 * 1024, "Stopped package document is unbounded")
        with tarfile.open(fileobj=io.BytesIO(result.stdout), mode="r:*") as archive:
            members = archive.getmembers()
            require(len(members) == 1 and members[0].isfile()
                    and 0 < members[0].size <= 8 * 1024 * 1024,
                    "Stopped package document is not one bounded regular file")
            raw = archive.extractfile(members[0]).read()
        documents[name] = (raw, json.loads(raw))
    receipt_raw, receipt = documents["receipt"]
    provenance_raw, provenance = documents["provenance"]
    if r is not None and r["schema"] in GATE_FAILURE_SCHEMAS:
        return validate_gate_package_documents(receipt_raw, provenance_raw, r, backend["Image"])
    require(receipt.get("state") == provenance.get("state") == "succeeded"
            and provenance.get("build_receipt_sha256") == digest(receipt_raw)
            and provenance.get("image_id") == backend["Image"],
            "Stopped package/provenance does not bind the retained image")
    return {"receipt_sha256": digest(receipt_raw), "provenance_sha256": digest(provenance_raw)}


def _interrupted_resume_certificate(state, document, r):
    """Observe a prior-boot certificate for failure publication, never admit storage."""
    import docker_volume_dev as dev
    host = dev._session_host()
    raw = host.read_owned_regular(dev._certificate_path(state))
    certificate = json.loads(raw)
    identity = r["storage_identity"]
    require(digest(raw) == r["storage_certificate_sha256"]
            and certificate.get("schema") == host.HOST_SCHEMA
            and certificate.get("storage_profile") == "linux-native-v1"
            == document["services"]["backend"]["environment"]["FULLMAG_SESSION_STORAGE_PROFILE"]
            and certificate == json.loads(host.read_owned_regular(Path(state) / host.OWNER_NAME)),
            "Retained prior-boot certificate ownership differs")
    current = dev.local_volume(state)
    require(certificate.get("host_inode") == Path(state).stat().st_ino == identity["root_inode"]
            and certificate.get("host_device") == identity["retained_device"]
            and current.get("host_device") == identity["observed_device"]
            and certificate.get("engine_id") == r["engine_id"]
            == dev.docker_text("info", "--format", "{{.ID}}").strip()
            and all(certificate.get(key) == value for key, value in current.items() if key != "host_device"),
            "Prior-boot storage identity differs beyond its explicitly pinned device")
    # The original certificate/owner stay unchanged. Ordinary runtime admission
    # still calls _retained_certificate and must perform its separate readmission.
    return certificate


def _resume_documents(control, original, document, r, source):
    from docker_volume_frontend_frozen_recovery import validate_base, _frontend_volumes
    base = "development/attempts/" + r["base_attempt"]
    previous = json.loads(read_raw(control, base + "/terminal.json"))
    require(original.get("inputs", {}).get("attempt") == r["base_attempt"]
            and digest(canonical(document)) == original.get("inputs", {}).get("config_sha256")
            == original.get("config_sha256"), "Resume base configuration differs")
    validate_base(control, r, original, previous, document, source)
    volumes = _frontend_volumes(control, r, original, document)
    require(original.get("backend_volumes") == previous.get("backend_volumes")
            and original["backend_volumes"].get("control") == control.volume,
            "Resume backend volumes differ")
    return volumes


def stopped_file(identifier, path, *, maximum=8 * 1024 * 1024, hash_only=False):
    """Read one bounded regular Docker-cp member without extracting to the host."""
    proc = subprocess.Popen(docker_argv("cp", identifier + ":" + path, "-"),
                            stdout=subprocess.PIPE, stderr=subprocess.DEVNULL)
    expired = threading.Event()
    def stop():
        expired.set()
        proc.kill()
    timer = threading.Timer(90, stop)
    timer.start()
    try:
        digestor, payload, count, members = hashlib.sha256(), [], 0, 0
        with tarfile.open(fileobj=proc.stdout, mode="r|*") as archive:
            for member in archive:
                members += 1
                require(members == 1 and member.isfile() and 0 < member.size <= maximum,
                        "Stopped evidence is not one bounded regular file: " + path)
                with archive.extractfile(member) as stream:
                    while block := stream.read(1024 * 1024):
                        count += len(block)
                        require(count <= maximum, "Stopped evidence exceeded its bound")
                        digestor.update(block)
                        if not hash_only:
                            payload.append(block)
                require(count == member.size, "Stopped evidence was truncated")
        require(proc.wait(timeout=5) == 0 and members == 1 and not expired.is_set(),
                "Cannot read stopped evidence: " + path)
        return digestor.hexdigest() if hash_only else b"".join(payload)
    except (tarfile.TarError, OSError, EOFError, subprocess.TimeoutExpired) as error:
        raise BuildControlError("Cannot read stopped evidence: " + path) from error
    finally:
        timer.cancel()
        if proc.poll() is None:
            proc.kill()
        proc.wait()
        proc.stdout.close()


def _docker_timestamp_ns(value):
    """Parse Docker's nanosecond UTC timestamps on supported Python 3.10 hosts."""
    import calendar
    from datetime import datetime
    match = re.fullmatch(r"(\d{4}-\d{2}-\d{2}T\d{2}:\d{2}:\d{2})(?:\.(\d{1,9}))?Z", value)
    require(match is not None, "Invalid Docker UTC timestamp")
    try:
        seconds = calendar.timegm(datetime.strptime(match[1], "%Y-%m-%dT%H:%M:%S").timetuple())
    except ValueError as error:
        raise BuildControlError("Invalid Docker UTC timestamp") from error
    return seconds * 10**9 + int((match[2] or "0").ljust(9, "0"))


def validate_publication_pins(r):
    failure = r["observation_failure"]
    require(isinstance(failure, dict) and set(failure) == {
        "source_commit", "source_digest", "source_snapshot_sha256", "binary_sha256",
        "runtime_documents", "storage_documents", "service_times"},
        "Exact publication-observation evidence required")
    require(isinstance(failure["source_commit"], str)
            and re.fullmatch(r"[0-9a-f]{40}", failure["source_commit"]), "Invalid package commit")
    for key in ("source_digest", "source_snapshot_sha256", "binary_sha256"):
        require(isinstance(failure[key], str) and SHA.fullmatch(failure[key]), "Invalid publication pin: " + key)
    for key, expected in (("runtime_documents", set(PUBLICATION_FILES)), ("storage_documents", set(STORAGE_FILES))):
        require(isinstance(failure[key], dict) and set(failure[key]) == expected
                and all(isinstance(value, str) and SHA.fullmatch(value) for value in failure[key].values()),
                "Exact evidence digests required: " + key)
    require(isinstance(failure["service_times"], dict) and set(failure["service_times"]) == {"backend", "frontend"},
            "Both incarnation times required")
    for pin in failure["service_times"].values():
        require(isinstance(pin, dict) and set(pin) == {"StartedAt", "FinishedAt"}
                and all(isinstance(value, str) and re.fullmatch(
                    r"\d{4}-\d{2}-\d{2}T\d{2}:\d{2}:\d{2}(?:\.\d{1,9})?Z", value)
                        for value in pin.values()), "Invalid Docker incarnation times")
    times = failure["service_times"]
    finish = [_docker_timestamp_ns(pin["FinishedAt"]) for pin in times.values()]
    require(abs(finish[0] - finish[1]) <= 10**6,
            "Services did not stop in the same pinned event")
    for pin in times.values():
        require(_docker_timestamp_ns(pin["StartedAt"]) < _docker_timestamp_ns(pin["FinishedAt"]),
                "Invalid stop ordering")


def validate_publication_original(original, document, r, control, source):
    require(original.get("schema") == "fullmag.docker-build-operation.v1"
            and original.get("phase") == "resume"
            and original.get("state") == "outcome-unknown-resources-retained"
            and original.get("attempt") == r["attempt"]
            and original.get("compose_project") == control.project == r["compose_project"]
            and original.get("control_volume") == control.volume
            and original.get("helper_container") == "fullmag-control-" + r["attempt"]
            and original.get("error") == PUBLICATION_ERROR
            and r["source_root"] == str(source), "Original publication-observation timeout differs")
    require(original.get("worker_cgroup") is None and original.get("worker_cgroup_helper") is None
            and original.get("backend_started_at") == r["observation_failure"]["service_times"]["backend"]["StartedAt"],
            "Resume passed the pre-admission boundary or backend incarnation differs")
    require(original.get("inputs", {}).get("attempt") == r["base_attempt"]
            and original.get("inputs", {}).get("config_sha256") == digest(canonical(document))
            and original.get("config_sha256") is None, "Resume base/configuration differs")
    require(document.get("name") == control.project and set(document.get("services", {})) == {"backend", "frontend"}
            and document["services"]["backend"].get("environment", {}).get("FULLMAG_STARTUP_ENABLED") != "1"
            and document["services"]["backend"].get("environment", {}).get("FULLMAG_SESSION_STORAGE_PROFILE") == "linux-native-v1"
            and all(document["services"][service].get("image") == pin["image"] for service, pin in r["containers"].items())
            and r["containers"]["backend"]["image"] == r["containers"]["frontend"]["image"],
            "Retained Linux resume configuration/image/startup differs")


def validate_publication_base(control, original, document, r):
    raw = read_raw(control, "development/attempts/" + r["base_attempt"] + "/terminal.json")
    previous = json.loads(raw)
    require(digest(raw) == r["failure"]["previous_receipt_sha256"]
            and previous.get("state") in {"succeeded", "failed-confirmed"}
            and previous.get("attempt") == r["base_attempt"]
            and previous.get("inputs", {}).get("source_root") == r["source_root"]
            and all(previous.get(key) == original.get(key) for key in ("state_root", "backend_volumes", "frontend_volume")),
            "Retained base resources differ")
    require(digest(read_raw(control, "frontend/development-inputs.json")) == r["failure"]["inputs_sha256"],
            "Frozen frontend inputs changed")
    root = "resume/attempts/" + r["attempt"]
    for filename in ("backend-build-receipt.json", "provenance.json", "storage-probe-log.json",
                     "worker-cgroup-compose.json", "worker-cgroup-log.json", "docker_worker_cgroup.py"):
        require(read_raw(control, root + "/" + filename, optional=True) is None,
                "Resume publication/admission was already observed: " + filename)


def validate_publication_service(actual, service, original, r):
    require(all(actual["State"].get(key) == value for key, value in
                r["observation_failure"]["service_times"][service].items()), "Stopped incarnation times changed")
    require(actual["State"].get("ExitCode") == 255, "Publication timeout requires stopped exit-255 services")


def validate_publication_runtime(documents, r):
    require(set(documents) == set(PUBLICATION_FILES), "Runtime evidence inventory differs")
    pins = r["observation_failure"]["runtime_documents"]
    require(all(digest(raw) == pins[name] for name, raw in documents.items()), "Runtime evidence CAS differs")
    owner, process, config, request, ready = [json.loads(documents[key]) for key in PUBLICATION_FILES]
    require(owner.get("schema_version") == "runtime_service_owner.v1" and owner.get("state") == "drained"
            and owner.get("target_id") == "docker-all" and type(owner.get("pid")) is int and owner["pid"] > 0
            and isinstance(owner.get("children"), list) and len(owner["children"]) == 2
            and {child.get("role") for child in owner["children"]} == {"compute", "preparation"}
            and all(child.get("status") == "exited_success" and type(child.get("pid")) is int and child["pid"] > 0
                    for child in owner["children"]), "Historical OWNER is not successful DRAINED state")
    require(process.get("schema") == "fullmag.docker-process-tree.v1" and process.get("state") == "drained"
            and process.get("runtime_pid") is None and process.get("pid") is None
            and process.get("children", []) == [] and process.get("terminal_service_owner") == owner,
            "Historical process tree/terminal OWNER differs")
    require(config.get("schema_version") == "runtime_service_config.v2" and config.get("target_id") == "docker-all"
            and config.get("store_root") == "/state/runs/docker-all/session-store", "Runtime configuration differs")
    require(request.get("schema") == "fullmag.worker-cgroup-request.v1"
            and request.get("container_id") == r["containers"]["backend"]["id"]
            and request.get("compose_project") == r["compose_project"]
            and ready.get("schema") == "fullmag.worker-cgroup-ready.v1"
            and ready.get("container_id") == request.get("container_id")
            and ready.get("compose_project") == request.get("compose_project")
            and ready.get("image_id") == r["containers"]["backend"]["image"]
            and ready.get("state") == "ready"
            and type(request.get("pid")) is int and request["pid"] > 0
            and isinstance(ready.get("nonce"), str) and TOKEN.fullmatch(ready["nonce"])
            and isinstance(ready.get("process_start_token"), str) and ready["process_start_token"].isdigit()
            and isinstance(request.get("boot_id"), str)
            and re.fullmatch(r"[0-9a-f]{8}(?:-[0-9a-f]{4}){3}-[0-9a-f]{12}", request["boot_id"])
            and ready.get("boot_id") == request["boot_id"]
            and isinstance(request.get("nonce"), str) and TOKEN.fullmatch(request["nonce"])
            and isinstance(request.get("process_start_token"), str) and request["process_start_token"].isdigit()
            and ready.get("nonce") != request["nonce"]
            and ready.get("process_start_token") != request["process_start_token"],
            "Worker evidence admits this incarnation or has ambiguous identity")


def validate_publication_evidence(actual, r, state):
    import docker_volume_dev as dev
    documents = {key: stopped_file(actual["Id"], path) for key, path in PUBLICATION_FILES.items()}
    validate_publication_runtime(documents, r)
    # Runtime mounts are the control volume root, not a copied host namespace.
    host = dev._session_host()
    require(all(digest(host.read_owned_regular(state / name)) == value for name, value in
                r["observation_failure"]["storage_documents"].items()), "Storage probe/history evidence changed")
    receipt_raw = stopped_file(actual["Id"], "/opt/fullmag/package/backend-build-receipt.json")
    provenance_raw = stopped_file(actual["Id"], "/opt/fullmag/control/backend/runtime-provenance.json")
    require(digest(receipt_raw) == r["failure"]["receipt_sha256"]
            and digest(provenance_raw) == r["failure"]["provenance_sha256"], "Publication CAS differs")
    receipt, provenance = json.loads(receipt_raw), json.loads(provenance_raw)
    failure = r["observation_failure"]
    expected = dev._recovery_build_source(receipt, provenance, failure)
    require(expected["binary_sha256"] == failure["binary_sha256"]
            and expected["receipt_sha256"] == digest(receipt_raw)
            and provenance.get("image_id") == actual["Image"]
            and stopped_file(actual["Id"], "/opt/fullmag/package/bin/fullmag-bin", maximum=2 * 1024**3,
                             hash_only=True) == failure["binary_sha256"], "Retained binary/image differs")


def _service_inspect(ids):
    binding = current_engine()
    if binding is not None and binding.engine == "podman":
        from docker_engine_inventory import inspect_consumers
        return inspect_consumers(binding, ids).documents
    return json.loads(docker_capture("inspect", *ids).stdout)


def _podman_reboot(original):
    """Prove a different host boot and the exact durable grant, never a successful exit."""
    import podman_admission
    binding = current_engine()
    prior = original.get("engine_binding")
    require(binding is not None and binding.engine == "podman" and isinstance(prior, dict)
            and original.get("state") == "starting-services", "Expected a Podman start checkpoint")
    live = binding.to_record()
    require(isinstance(prior.get("session_sha256"), str) and SHA.fullmatch(prior["session_sha256"])
            and prior["session_sha256"] != live["session_sha256"]
            and {**prior, "session_sha256": live["session_sha256"]} == live,
            "Interrupted operation requires the same store and a new Podman session")
    boot, = (int(line.split()[1]) for line in Path("/proc/stat").read_text().splitlines()
             if line.startswith("btime "))
    require(0 < original["started_at"] < boot <= time.time(), "Development did not precede this boot")
    podman_admission.validate_reservation(binding, original, running=True)
    require(original["disk_helper_id"] not in podman_admission._helpers(binding),
            "Original Podman helper ID still present")
    binding.recheck()
    return dict(boot_id=Path("/proc/sys/kernel/random/boot_id").read_text().strip(),
                boot_time=boot, session_sha256=live["session_sha256"])


def validate_request(r):
    resume = isinstance(r, dict) and r.get("schema") in RESUME_SCHEMAS
    gate_failure = isinstance(r, dict) and r.get("schema") == GATE_FAILURE_SCHEMA
    active_helper_gate = isinstance(r, dict) and r.get("schema") == GATE_ACTIVE_HELPER_SCHEMA
    starting_services = isinstance(r, dict) and r.get("schema") == STARTING_SERVICES_SCHEMA
    fields = {"schema", "attempt", "source_root", "source_revision", "compose_project", "engine_id",
        "observed_at", "receipt_sha256", "compose_sha256", "active_sha256", "current_sha256",
        "verified_sha256", "backend_log_sha256", "containers", "controller_inputs", "controller_sha256",
        "attempt_documents", "storage_certificate_sha256"}
    if not active_helper_gate:
        fields.add("helper_absence_sha256")
    expected = fields
    if resume:
        expected |= {"base_attempt", "host_boot_id", "failure", "storage_identity"}
    if gate_failure or active_helper_gate:
        expected.add("gate_failure")
    if starting_services:
        expected.add("storage_identity")
        if "podman_reboot" in r:
            expected.add("podman_reboot")
            boot = r["podman_reboot"]
            require(isinstance(boot, dict) and set(boot) == {"boot_id", "boot_time", "session_sha256"}
                    and isinstance(boot["boot_id"], str)
                    and re.fullmatch(r"[a-f0-9]{8}(?:-[a-f0-9]{4}){3}-[a-f0-9]{12}", boot["boot_id"])
                    and uuid.UUID(boot["boot_id"]).int and type(boot["boot_time"]) is int
                    and type(r.get("observed_at")) in (float, int)
                    and 0 < boot["boot_time"] <= r["observed_at"]
                    and isinstance(boot["session_sha256"], str) and SHA.fullmatch(boot["session_sha256"]),
                    "Invalid Podman reboot evidence")
    if isinstance(r, dict) and r.get("schema") == PUBLICATION_SCHEMA:
        expected.add("observation_failure")
    if active_helper_gate:
        expected |= {"lease_helper", "target", "service_started_at"}
    require(isinstance(r, dict) and set(r) == expected, "Exact interrupted-operation request required")
    require(r["schema"] in {SCHEMA, STARTING_SERVICES_SCHEMA, RESUME_SCHEMA, PUBLICATION_SCHEMA,
                             GATE_FAILURE_SCHEMA, GATE_ACTIVE_HELPER_SCHEMA}
            and isinstance(r["attempt"], str) and TOKEN.fullmatch(r["attempt"]),
            "Invalid schema or attempt")
    digest_fields = {"receipt_sha256", "compose_sha256", "active_sha256", "backend_log_sha256",
                     "controller_sha256", "storage_certificate_sha256"}
    if not active_helper_gate:
        digest_fields.add("helper_absence_sha256")
    for key in digest_fields:
        require(isinstance(r[key], str) and SHA.fullmatch(r[key]), "Invalid digest: " + key)
    for key in ("current_sha256", "verified_sha256"):
        require(r[key] is None or isinstance(r[key], str) and SHA.fullmatch(r[key]), "Invalid pointer: " + key)
    require(isinstance(r["observed_at"], (int, float)) and not isinstance(r["observed_at"], bool)
            and 0 < r["observed_at"] < 10**11, "Pinned observation time required")
    require(isinstance(r["containers"], dict) and set(r["containers"]) == {"backend", "frontend"},
            "Both service pins required")
    for pin in r["containers"].values():
        require(isinstance(pin, dict) and set(pin) == {"id", "image", "fingerprint", "state_sha256"},
                "Exact service pin required")
        require(all(isinstance(pin[key], str) and SHA.fullmatch(pin[key])
                    for key in ("id", "fingerprint", "state_sha256"))
                and isinstance(pin["image"], str) and pin["image"].startswith("sha256:")
                and SHA.fullmatch(pin["image"][7:]), "Invalid service pin")
    require(r["containers"]["backend"]["id"] != r["containers"]["frontend"]["id"],
            "Distinct services required")
    require(isinstance(r["source_revision"], str) and len(r["source_revision"]) == 40
            and all(value in "0123456789abcdef" for value in r["source_revision"])
            and isinstance(r["engine_id"], str) and bool(r["engine_id"]), "Source/engine pins required")
    require(isinstance(r["storage_certificate_sha256"], str)
            and SHA.fullmatch(r["storage_certificate_sha256"]), "Storage certificate pin required")
    require(isinstance(r["attempt_documents"], dict) and set(r["attempt_documents"]) == {
        "backend-cache.json", "group-ledger.json", "frontend-seed.json", "cache-maintenance-compose.json"}
        and all(isinstance(value, str) and SHA.fullmatch(value) for value in r["attempt_documents"].values()),
        "Attempt documents required")
    controller_names = (GATE_ACTIVE_HELPER_CONTROLLERS if active_helper_gate else
        CONTROLLERS + (("docker_volume_development_interrupted.py", "docker_volume_frontend_frozen_recovery.py",
                        "docker_development_inputs.py") if resume else ()))
    require(isinstance(r["controller_inputs"], dict) and set(r["controller_inputs"]) == set(controller_names)
            and all(isinstance(value, str) and SHA.fullmatch(value) for value in r["controller_inputs"].values()),
            "Controller pin set differs")
    if resume or starting_services:
        require(isinstance(r["storage_identity"], dict) and set(r["storage_identity"]) == {
            "root_inode", "retained_device", "observed_device"}
            and all(type(value) is int and value > 0 for value in r["storage_identity"].values()),
            "Exact prior-boot storage identity required")
    if resume:
        require(isinstance(r["base_attempt"], str) and TOKEN.fullmatch(r["base_attempt"])
                and r["base_attempt"] != r["attempt"], "Resume base attempt differs")
        require(isinstance(r["host_boot_id"], str) and len(r["host_boot_id"]) == 36,
                "Canonical WSL boot pin required")
        try:
            boot = uuid.UUID(r["host_boot_id"])
        except ValueError as error:
            raise BuildControlError("Invalid WSL boot pin") from error
        require(boot.int != 0 and str(boot) == r["host_boot_id"], "Invalid WSL boot pin")
        require(isinstance(r["failure"], dict) and set(r["failure"]) == {
            "inputs_sha256", "previous_receipt_sha256", "receipt_sha256", "provenance_sha256"}
            and all(isinstance(value, str) and SHA.fullmatch(value) for value in r["failure"].values()),
            "Exact retained publication pins required")
    if r["schema"] == PUBLICATION_SCHEMA:
        validate_publication_pins(r)
    if gate_failure:
        failure = r["gate_failure"]
        require(isinstance(failure, dict) and set(failure) == {
            "backend_started_at", "backend_exit_code", "frontend_exit_code", "build_source_commit",
            "package_receipt_sha256", "provenance_sha256", "owner_marker_sha256", "sentinel_sha256",
            "storage_identity"}, "Exact initial Linux gate-failure pins required")
        require(isinstance(failure["backend_started_at"], str) and bool(failure["backend_started_at"])
                and len(failure["backend_started_at"]) <= 64
                and failure["backend_exit_code"] == 2 and type(failure["backend_exit_code"]) is int
                and failure["frontend_exit_code"] == 255 and type(failure["frontend_exit_code"]) is int,
                "Initial Linux gate-failure exit/time pins differ")
        require(isinstance(failure["build_source_commit"], str)
                and re.fullmatch(r"[0-9a-f]{40}", failure["build_source_commit"])
                and all(isinstance(failure[key], str) and SHA.fullmatch(failure[key]) for key in (
                    "package_receipt_sha256", "provenance_sha256", "owner_marker_sha256", "sentinel_sha256")),
                "Initial Linux package/owner evidence pins are invalid")
        require(failure["owner_marker_sha256"] == r["storage_certificate_sha256"],
                "Linux owner marker must pin the same bytes as its host certificate")
        identity = failure["storage_identity"]
        require(isinstance(identity, dict) and set(identity) == {
            "root_inode", "retained_device", "observed_device"}
            and all(type(value) is int and value > 0 for value in identity.values())
            and identity["retained_device"] == identity["observed_device"],
            "Exact initial Linux storage identity required")
    if active_helper_gate:
        failure = r["gate_failure"]
        require(isinstance(failure, dict) and set(failure) == {
            "backend_started_at", "backend_exit_code", "build_source_commit", "package_receipt_sha256",
            "provenance_sha256", "owner_marker_sha256", "sentinel_sha256", "storage_identity"},
            "Exact active-helper Linux gate-failure pins required")
        require(isinstance(failure["backend_started_at"], str) and bool(failure["backend_started_at"])
                and len(failure["backend_started_at"]) <= 64
                and failure["backend_exit_code"] == 2 and type(failure["backend_exit_code"]) is int,
                "Active-helper backend gate-failure exit/time pins differ")
        require(isinstance(failure["build_source_commit"], str)
                and re.fullmatch(r"[0-9a-f]{40}", failure["build_source_commit"])
                and all(isinstance(failure[key], str) and SHA.fullmatch(failure[key]) for key in (
                    "package_receipt_sha256", "provenance_sha256", "owner_marker_sha256", "sentinel_sha256")),
                "Active-helper package/owner evidence pins are invalid")
        require(failure["owner_marker_sha256"] == r["storage_certificate_sha256"],
                "Active-helper owner marker must pin the host certificate")
        identity = failure["storage_identity"]
        require(isinstance(identity, dict) and set(identity) == {
            "root_inode", "retained_device", "observed_device"}
            and all(type(value) is int and value > 0 for value in identity.values())
            and identity["retained_device"] == identity["observed_device"],
            "Exact active-helper Linux storage identity required")
        helper = r["lease_helper"]
        require(isinstance(helper, dict) and set(helper) == {"id", "image", "fingerprint", "state_sha256"}
                and all(isinstance(helper[key], str) and SHA.fullmatch(helper[key])
                        for key in ("id", "fingerprint", "state_sha256"))
                and isinstance(helper["image"], str) and helper["image"].startswith("sha256:")
                and SHA.fullmatch(helper["image"][7:]), "Exact live lease-helper pin required")
        validate_active_gate_target_shape(r["target"])
        starts = r["service_started_at"]
        require(isinstance(starts, dict) and set(starts) == {"backend", "frontend"}
                and all(isinstance(value, str) and value and len(value) <= 64
                        for value in starts.values()), "Exact service start-time pins required")


def validate_active_gate_target_shape(target):
    require(isinstance(target, dict) and set(target) == {"frontend_port", "network_subnet"}
            and type(target["frontend_port"]) is int and 1 <= target["frontend_port"] <= 65535
            and isinstance(target["network_subnet"], str), "Exact active-gate target pins required")
    from docker_dev_network import parse_requested_subnet
    require(parse_requested_subnet(target["network_subnet"]) == target["network_subnet"],
            "Active-gate subnet must be canonical IPv4 CIDR")


def validate_active_gate_target(document, target):
    validate_active_gate_target_shape(target)
    environment = document.get("services", {}).get("frontend", {}).get("environment", {})
    require(isinstance(environment, dict)
            and environment.get("FULLMAG_FRONTEND_HOST_PORT") == str(target["frontend_port"]),
            "Retained frontend port differs from the requested recovery target")
    from docker_dev_network import validate_retained_subnet
    validate_retained_subnet(document, target["network_subnet"])


def validate_active_gate_group_volume_subpaths(actual, service, document, control_volume):
    """Authenticate every named-volume mount and role subpath from retained Compose."""
    service_document = document.get("services", {}).get(service, {})
    declared = service_document.get("volumes")
    host_config = actual.get("HostConfig")
    host_mounts = host_config.get("Mounts") if isinstance(host_config, dict) else None
    require(isinstance(declared, list) and isinstance(host_mounts, list),
            "Active-gate volume declarations are not explicit")
    require(service in {"backend", "frontend"}, "Unexpected active-gate service")
    declared_volumes = [mount for mount in declared
                        if isinstance(mount, dict) and mount.get("type") == "volume"]
    expected_role_subpaths = {
        "backend": {
            "/build": "private/backend",
            "/host-ledger": "private/ledger",
            "/opt/fullmag/control": "",
            "/opt/fullmag/runtime-control": "runtime-control",
            "/state/runs/docker-all/session-store/runtime-services": "runtime-control/runtime-services",
        },
        "frontend": {
            "/state/development": "private/frontend",
            "/opt/fullmag/control": "frontend",
        },
    }
    for target, expected_subpath in expected_role_subpaths[service].items():
        mount = next((item for item in declared_volumes if item.get("target") == target), None)
        require(isinstance(mount, dict)
                and mount.get("volume", {}).get("subpath", "") == expected_subpath,
                "Active-gate private role subpath differs: " + service + target)
    observed_volumes = [mount for mount in host_mounts
                        if isinstance(mount, dict) and mount.get("Type") == "volume"]
    expected_targets = {mount.get("target") for mount in declared_volumes}
    observed_targets = {mount.get("Target") for mount in observed_volumes}
    require(len(expected_targets) == len(declared_volumes)
            and len(observed_targets) == len(observed_volumes)
            and observed_targets == expected_targets,
            "Active-gate named-volume target inventory differs")
    volume_definitions = document.get("volumes", {})
    for mount in declared_volumes:
        target = mount["target"]
        source = mount.get("source")
        definition = volume_definitions.get(source) if isinstance(source, str) else None
        name = definition.get("name") if isinstance(definition, dict) else None
        subpath = mount.get("volume", {}).get("subpath", "")
        expected_read_only = mount.get("read_only") is True
        observed = next(item for item in observed_volumes if item.get("Target") == target)
        options = observed.get("VolumeOptions")
        require(isinstance(name, str) and isinstance(options, dict)
                and options.get("NoCopy") is True and options.get("Subpath", "") == subpath
                and observed.get("Source") == name,
                "Active-gate volume subpath or identity differs: " + service + target)
        actual_mount = next((item for item in actual.get("Mounts", [])
                             if isinstance(item, dict) and item.get("Destination") == target), None)
        require(isinstance(actual_mount, dict) and actual_mount.get("Type") == "volume"
                and actual_mount.get("Name") == name
                and actual_mount.get("RW") is (not expected_read_only),
                "Active-gate effective volume mount differs: " + service + target)
        if service == "frontend" and target in {"/state/development", "/opt/fullmag/control"}:
            require(name == control_volume, "Frontend group volume identity differs: " + target)
    if service == "frontend":
        by_target = {mount["target"]: mount for mount in declared_volumes}
        control = by_target.get("/opt/fullmag/control")
        require(control is not None and control.get("volume", {}).get("subpath") == "frontend",
                "Frontend must receive only the private/frontend control subpath")


def active_gate_state_digest(actual, service):
    """Digest stable service state while excluding Docker's rolling health log."""
    state = actual.get("State")
    require(isinstance(state, dict), "Active-gate service state is missing")
    stable_state = copy.deepcopy(state)
    if service == "frontend":
        health = stable_state.get("Health")
        require(isinstance(health, dict), "Active-gate frontend health state is missing")
        health.pop("Log", None)
    return digest(canonical(stable_state))


def validate_active_gate_frontend(actual, pin, original, project):
    state = actual.get("State", {})
    health = state.get("Health") if isinstance(state, dict) else None
    require(actual.get("Id") == pin["id"] and actual.get("Image") == pin["image"]
            and fingerprint(actual) == pin["fingerprint"]
            and active_gate_state_digest(actual, "frontend") == pin["state_sha256"],
            "Frontend service incarnation changed")
    require(actual.get("Config", {}).get("Labels", {}).get("com.docker.compose.project") == project
            and actual["Config"]["Labels"].get("com.docker.compose.service") == "frontend",
            "Frontend ownership differs")
    require(state.get("Status") == "running" and state.get("Running") is True
            and type(state.get("Pid")) is int and state["Pid"] > 0
            and all(state.get(key) is False for key in ("Paused", "Restarting", "Dead", "OOMKilled"))
            and not state.get("Error") and isinstance(health, dict) and health.get("Status") == "healthy"
            and type(health.get("FailingStreak")) is int and health["FailingStreak"] == 0
            and actual.get("Id") == original.get("frontend_container")
            and state.get("StartedAt") == original.get("frontend_started_at"),
            "Frontend is not the exact healthy running service from the starting-services checkpoint")


def validate_active_helper_pin(actual, pin, project):
    state = actual.get("State", {})
    require(actual.get("Id") == pin["id"] and actual.get("Image") == pin["image"]
            and fingerprint(actual) == pin["fingerprint"]
            and digest(canonical(state)) == pin["state_sha256"],
            "Live development lease-helper incarnation changed")
    require(actual.get("Config", {}).get("Labels", {}).get("com.docker.compose.project") == project
            and actual["Config"]["Labels"].get("com.docker.compose.service") == "build-control"
            and state.get("Status") == "running" and state.get("Running") is True
            and type(state.get("Pid")) is int and state["Pid"] > 0
            and all(state.get(key) is False for key in ("Paused", "Restarting", "Dead", "OOMKilled"))
            and not state.get("Error"), "Original development lease helper is not running exactly")


def validate_original(original, document, r, control, source):
    if r["schema"] == PUBLICATION_SCHEMA:
        return validate_publication_original(original, document, r, control, source)
    if r["schema"] == RESUME_SCHEMA:
        require(original.get("schema") == "fullmag.docker-build-operation.v1"
                and original.get("phase") == "resume"
                and original.get("state") == "outcome-unknown-resources-retained"
                and original.get("attempt") == r["attempt"]
                and original.get("compose_project") == control.project == r["compose_project"]
                and original.get("control_volume") == control.volume
                and original.get("helper_container") == "fullmag-control-" + r["attempt"]
                and original.get("error") == "DEV service exited before readiness: frontend"
                and r["source_root"] == str(source), "Original retained frontend failure differs")
        require(document.get("name") == control.project and set(document.get("services", {})) == {"backend", "frontend"}
                and document["services"]["backend"].get("environment", {}).get("FULLMAG_STARTUP_ENABLED") != "1",
                "Retained resume configuration differs or enables startup Solve")
        require(all(document["services"][service]["image"] == pin["image"]
                    for service, pin in r["containers"].items()), "Retained resume images differ")
        worker = original.get("worker_cgroup", {})
        require(worker.get("state") == "ready" and worker.get("container_id") == r["containers"]["backend"]["id"]
                and worker.get("image_id") == r["containers"]["backend"]["image"]
                and worker.get("compose_project") == control.project
                and isinstance(worker.get("boot_id"), str) and worker["boot_id"] != r["host_boot_id"]
                and isinstance(original.get("backend_started_at"), str),
                "Historical worker namespace is absent or not from a previous boot")
        return
    if r["schema"] == GATE_ACTIVE_HELPER_SCHEMA:
        require(original.get("schema") == "fullmag.docker-build-operation.v1"
                and original.get("phase") == "development"
                and original.get("state") == "starting-services"
                and original.get("attempt") == r["attempt"]
                and original.get("compose_project") == control.project == r["compose_project"]
                and original.get("control_volume") == control.volume
                and original.get("helper_container") == "fullmag-control-" + r["attempt"]
                and original.get("error") in (None, ""),
                "Original active-helper development operation differs")
        require(original.get("inputs", {}).get("source_root") == str(source)
                and r["source_root"] == str(source)
                and original.get("inputs", {}).get("image_id") == r["containers"]["backend"]["image"]
                and original.get("private_group_storage") == "group-volume-v1"
                and original.get("config_sha256") is None
                and original.get("worker_cgroup") is None
                and original.get("worker_cgroup_helper") is None,
                "Active-helper source, image, publication or runtime-admission state differs")
        state_root = _compose_state_root(document)
        require(original.get("state_root") == str(state_root), "Active-helper Linux state root differs")
        volumes = {role: _compose_volume_name(document, "backend", target) for role, target in (
            ("build", "/build"), ("package", "/opt/fullmag/package"), ("control", "/opt/fullmag/control"))}
        frontend_volume = _compose_volume_name(document, "frontend", "/state/development")
        require(volumes["build"] == volumes["control"] == control.volume
                and frontend_volume == control.volume and volumes["package"] != control.volume
                and original.get("backend_volumes") == volumes
                and original.get("frontend_volume") == frontend_volume,
                "Active-helper control/cache/session volume identity differs")
        require(document.get("name") == control.project
                and set(document.get("services", {})) == {"backend", "frontend"}
                and document["services"]["backend"].get("environment", {}).get(
                    "FULLMAG_SESSION_STORAGE_PROFILE") == "linux-native-v1"
                and document["services"]["backend"].get("environment", {}).get(
                    "FULLMAG_STARTUP_ENABLED") != "1",
                "Active-helper Linux Compose storage/startup contract differs")
        require(all(document["services"][service].get("image") == pin["image"]
                    for service, pin in r["containers"].items()),
                "Active-helper Linux runtime images differ")
        validate_active_gate_target(document, r["target"])
        for service in ("backend", "frontend"):
            require(original.get(service + "_container") == r["containers"][service]["id"]
                    and original.get(service + "_started_at") == r["service_started_at"][service],
                    "Starting-services checkpoint identity differs: " + service)
        require(r["service_started_at"]["backend"] == r["gate_failure"]["backend_started_at"],
                "Active-helper backend gate timestamp differs")
        return
    if r["schema"] == GATE_FAILURE_SCHEMA:
        require(original.get("schema") == "fullmag.docker-build-operation.v1"
                and original.get("phase") == "development" and original.get("state") == "starting"
                and original.get("attempt") == r["attempt"] and original.get("compose_project") == control.project
                and original.get("control_volume") == control.volume
                and original.get("helper_container") == "fullmag-control-" + r["attempt"]
                and original.get("error") in (None, ""), "Original initial-gate operation differs")
        require(original.get("inputs", {}).get("source_root") == str(source)
                and r["source_root"] == str(source) and r["compose_project"] == control.project
                and original.get("inputs", {}).get("image_id") == r["containers"]["backend"]["image"],
                "Initial-gate source or runtime image differs")
        require(original.get("config_sha256") is None
                and original.get("backend_started_at") in (None, r["gate_failure"]["backend_started_at"]),
                "Initial-gate publication/readiness state differs")
        state_root = _compose_state_root(document)
        require(original.get("state_root") in (None, str(state_root)),
                "Initial Linux state root differs from its Compose bind")
        volumes = {role: _compose_volume_name(document, "backend", target) for role, target in (
            ("build", "/build"), ("package", "/opt/fullmag/package"), ("control", "/opt/fullmag/control"))}
        require(volumes["control"] == control.volume and len(set(volumes.values())) == 3,
                "Initial-gate package/cache volumes differ")
        frontend_volume = _compose_volume_name(document, "frontend", "/state/development")
        require(original.get("backend_volumes") in (None, volumes)
                and original.get("frontend_volume") in (None, frontend_volume),
                "Initial-gate receipt/Compose volume identity differs")
        require(document.get("name") == control.project
                and set(document.get("services", {})) == {"backend", "frontend"}
                and document["services"]["backend"].get("environment", {}).get(
                    "FULLMAG_SESSION_STORAGE_PROFILE") == "linux-native-v1"
                and document["services"]["backend"].get("environment", {}).get(
                    "FULLMAG_STARTUP_ENABLED") != "1",
                "Initial Linux Compose storage/startup contract differs")
        require(r["containers"]["backend"]["image"] == r["containers"]["frontend"]["image"]
                and all(document["services"][service].get("image") == pin["image"]
                        for service, pin in r["containers"].items()),
                "Initial Linux runtime images differ")
        return
    starting_services = r["schema"] == STARTING_SERVICES_SCHEMA
    expected_state = "starting-services" if starting_services else "starting"
    require(original.get("schema") == "fullmag.docker-build-operation.v1"
        and original.get("phase") == "development"
        and original.get("state") in {"starting", "starting-services"}
        and (not starting_services or original.get("state") == expected_state)
        and original.get("attempt") == r["attempt"] and original.get("compose_project") == control.project
        and original.get("control_volume") == control.volume
        and original.get("helper_container") == "fullmag-control-" + r["attempt"], "Original operation differs")
    require(original.get("inputs", {}).get("source_root") == str(source)
        and r["source_root"] == str(source) and r["compose_project"] == control.project,
        "Source or project differs")
    require(original.get("config_sha256") is None, "Publication was already observed")
    if original["state"] == "starting":
        require("backend_started_at" not in original, "Publication was already observed")
    else:
        for service in ("backend", "frontend"):
            require(original.get(service + "_container") == r["containers"][service]["id"],
                    "Service checkpoint container differs: " + service)
            started_at = original.get(service + "_started_at")
            require(isinstance(started_at, str) and bool(started_at) and len(started_at) <= 64,
                    "Service checkpoint start time is invalid: " + service)
    if starting_services:
        require(original.get("state_root") == str(_compose_state_root(document))
                and original.get("worker_cgroup") is None
                and all(original.get(service + "_container") == pin["id"]
                        and isinstance(original.get(service + "_started_at"), str)
                        for service, pin in r["containers"].items()),
                "Starting services receipt does not bind the pre-runtime incarnations")
    require(document.get("name") == control.project and set(document.get("services", {})) == {"backend", "frontend"},
        "Retained Compose differs")
    require(document["services"]["backend"].get("environment", {}).get("FULLMAG_STARTUP_ENABLED") != "1",
        "Startup activation is outside this recovery")
    require(original["inputs"]["image_id"] == r["containers"]["backend"]["image"], "Backend image differs")
    for service, pin in r["containers"].items():
        require(document["services"][service]["image"] == pin["image"], "Service image differs")


def validate_service_started_at(actual, service, original):
    """Bind a started-services checkpoint to the exact retained container starts."""
    if original.get("state") != "starting-services":
        return
    require(service in ("backend", "frontend"), "Unknown service in startup checkpoint")
    require(actual.get("Id") == original.get(service + "_container"),
            "Service checkpoint container differs: " + service)
    require(actual.get("State", {}).get("StartedAt") == original.get(service + "_started_at"),
            "Service checkpoint start time differs: " + service)


def validate_no_handoff_or_api(raw_logs):
    require(b"phase=start state=handoff" not in raw_logs
            and b"phase=api state=exec" not in raw_logs,
            "Package handoff or API execution was observed")

def validate_starting_service(actual, service, original):
    require(actual["State"].get("StartedAt") == original[service + "_started_at"],
            "Start time changed for interrupted " + service)


def validate_starting_storage(state, document, r, original):
    """Authenticate an unadmitted directory for archival, leaving its certificate intact."""
    import docker_volume_dev as dev
    from docker_volume_host_device import bind_host_path

    require(state.resolve(strict=True) == state and state == _compose_state_root(document),
            "Interrupted state directory differs from retained Compose")
    bind = document["services"]["backend"].get("x-fullmag-daemon-binds", {}).get("/state")
    require(isinstance(bind, str) and bind_host_path(bind, state) == state,
            "Interrupted state bind cannot be resolved to its retained directory")
    certificate = _interrupted_resume_certificate(state, document, r)
    host = dev._session_host()
    image = original["inputs"]["image_id"]
    token = certificate.get("owner_token")
    require(certificate.get("restart_verified") is False and certificate.get("role") == "session"
            and certificate.get("owner_scope") == "docker-linux" and certificate.get("image_id") == image
            and isinstance(token, str) and TOKEN.fullmatch(token),
            "Interrupted storage is not the pinned provisional owner")
    sentinel = (token + ":" + image).encode("ascii")
    require(host.read_owned_regular(state / ".linux-native-sentinel") == sentinel
            and digest(sentinel) == certificate.get("restart_expected_sha256")
            and not (state / ".linux-native-restart").exists()
            and not (state / ".linux-native-restart").is_symlink()
            and not any(state.glob(".linux-native-probe*")),
            "Interrupted storage has different sentinel or completed probe evidence")
    _require_empty_run_store(state / "runs" / "docker-all")
    return certificate


def _interrupted_request_path(attempt, sha):
    require(isinstance(attempt, str) and TOKEN.fullmatch(attempt)
            and isinstance(sha, str) and SHA.fullmatch(sha), "Invalid interruption request pin")
    return f"verification/development-interrupted/{attempt}/{sha}/request.json"


def fresh_starting_services_certificate(control, previous, document, actual, state):
    """Authorize archival only from the exact failure-only terminal and its request."""
    proof = previous.get("reconciliation", {})
    sha = proof.get("request_sha256")
    require(previous.get("state") == "failed-confirmed"
            and proof.get("schema") == STARTING_SERVICES_SCHEMA
            and isinstance(sha, str) and SHA.fullmatch(sha),
            "Fresh recovery requires a reconciled interrupted development")
    root = "development/attempts/" + previous["attempt"]
    request_raw = read_raw(control, _interrupted_request_path(previous["attempt"], sha), optional=True)
    if request_raw is None:
        # Legacy requests were addressed by digest alone. Never retry a malformed scoped record.
        request_raw = read_raw(control, "verification/development-interrupted/" + sha + "/request.json")
    original_raw = read_raw(control, root + "/unknown-receipt.json")
    require(digest(request_raw) == sha, "Interrupted development request changed")
    r = json.loads(request_raw)
    validate_request(r)
    require(r["schema"] == STARTING_SERVICES_SCHEMA and r["attempt"] == previous["attempt"]
            and digest(original_raw) == r["receipt_sha256"]
            and digest(read_raw(control, root + "/compose.json")) == r["compose_sha256"]
            and read_raw(control, root + "/terminal.json") == failure_result(original_raw, document, r, sha)
            and previous == json.loads(failure_result(original_raw, document, r, sha)),
            "Interrupted development terminal or Compose changed")
    original = json.loads(original_raw)
    require(set(actual) == set(r["containers"]), "Interrupted service inventory differs")
    for service, observed in actual.items():
        validate_container(observed, r["containers"][service], service, control.project,
                           podman_reboot=r.get("podman_reboot"))
        validate_starting_service(observed, service, original)
    return validate_starting_storage(state, document, r, original)


def validate_container(actual, pin, service, project, *, interrupted_resume=False, gate_failure=False,
                       podman_reboot=None):
    state = actual.get("State", {})
    require(actual.get("Id") == pin["id"] and actual.get("Image") == pin["image"]
        and fingerprint(actual) == pin["fingerprint"] and digest(canonical(state)) == pin["state_sha256"],
        "Service incarnation changed: " + service)
    require(actual.get("Config", {}).get("Labels", {}).get("com.docker.compose.project") == project
        and actual["Config"]["Labels"].get("com.docker.compose.service") == service,
        "Service ownership differs")
    expected_exit = ({"backend": {2}, "frontend": {255}}[service] if gate_failure
                     else ({1, 255} if interrupted_resume and service == "frontend" else {255}))
    if podman_reboot is not None:
        # Podman clears transient boot state and can report the zero time and
        # default zero code. Neither is evidence of a clean shutdown.
        require(state.get("FinishedAt") == "0001-01-01T00:00:00Z"
                and isinstance(state.get("StartedAt"), str)
                and 0 < _docker_timestamp_ns(state["StartedAt"]) < podman_reboot["boot_time"] * 10**9
                and type(state.get("ExitCode")) is int, "No prior-boot Podman interruption")
        expected_exit = {0}
    require(state.get("Status") == "exited" and state.get("Pid") == 0 and state.get("ExitCode") in expected_exit
        and all(state.get(k) is False for k in ("Running", "Paused", "Restarting", "Dead", "OOMKilled"))
        and not state.get("Error"), "Only stopped interrupted services are supported")


def failure_result(raw, document, r, request_sha):
    result = copy.deepcopy(json.loads(raw))
    result.pop("exit_code", None)
    gate_failure = r["schema"] in GATE_FAILURE_SCHEMAS
    active_helper_gate = r["schema"] == GATE_ACTIVE_HELPER_SCHEMA
    service_exit_codes = ({"backend": 2} if active_helper_gate else
                          {"backend": 2, "frontend": 255} if gate_failure else
                          None if r["schema"] in RESUME_SCHEMAS else {"backend": 255, "frontend": 255})
    result.update(state="failed-confirmed", finished_at=r["observed_at"],
        config_sha256=digest(canonical(document)), build_data_qualification="NOT VERIFIED",
        backend_container=r["containers"]["backend"]["id"], frontend_container=r["containers"]["frontend"]["id"],
        error=("Resume failed at frontend readiness; backend namespace later stopped after host restart"
               if r["schema"] in RESUME_SCHEMAS else GATE_FAILURE_MESSAGE if gate_failure else
               "Development interrupted before package handoff; producer exit status unavailable"),
        reconciliation={"schema": r["schema"], "request_sha256": request_sha,
            "original_receipt_sha256": r["receipt_sha256"],
            "compose_binding": "retained-configuration-not-package-qualification",
            "service_exit_codes": service_exit_codes,
            "producer_exit_code": None, "observation_time_not_build_completion": True,
            "containers": r["containers"]})
    if r["schema"] == PUBLICATION_SCHEMA:
        result["error"] = "Przerwano obserwację publikacji przed admission runtime; potwierdzono zatrzymanie usług i brak helpera"
        result["reconciliation"].update(
            observation_failure=r["observation_failure"], retained_publication=r["failure"],
            native_state_changed=False, owner_changed=False, solve_replayed=False, services_started=False,
            native_storage_readmission_required=True, native_runtime_recovery_required=True)
    elif r["schema"] == RESUME_SCHEMA:
        result["frontend_volume"] = document["volumes"]["frontend-build"]["name"]
        result["reconciliation"].update(
            seeded_frontend_volume=json.loads(raw)["frontend_volume"],
            service_state_digests={key: value["state_sha256"] for key, value in r["containers"].items()},
            retained_publication=r["failure"], native_runtime_recovery_required=True,
            native_state_changed=False, solve_replayed=False,
            storage_identity=r["storage_identity"], native_storage_readmission_required=True)
    elif r["schema"] == STARTING_SERVICES_SCHEMA:
        result["reconciliation"]["storage_identity"] = r["storage_identity"]
        if "podman_reboot" in r:
            result["reconciliation"].update(podman_reboot=r["podman_reboot"], service_exit_codes=None)
            result["disk_dispatch_confirmed"] = True
    elif gate_failure:
        state_root = _compose_state_root(document)
        backend_volumes = {role: _compose_volume_name(document, "backend", target) for role, target in (
            ("build", "/build"), ("package", "/opt/fullmag/package"), ("control", "/opt/fullmag/control"))}
        result.update(
            state_root=str(state_root), backend_volumes=backend_volumes,
            frontend_volume=_compose_volume_name(document, "frontend", "/state/development"),
            backend_started_at=r["gate_failure"]["backend_started_at"])
        result["reconciliation"].update(
            gate_failure=r["gate_failure"], package_source_commit=r["gate_failure"]["build_source_commit"],
            native_state_changed=False, session_state_changed=False, owner_changed=False,
            run_intent_created=False, services_started=False, solve_replayed=False,
            storage_identity=r["gate_failure"]["storage_identity"])
        if active_helper_gate:
            result["frontend_started_at"] = r["service_started_at"]["frontend"]
            result["reconciliation"].update(
                target=r["target"], lease_helper=r["lease_helper"],
                service_started_at=r["service_started_at"],
                recovery_started_services=False, frontend_retained_running=True,
                original_helper_released_active=True)
    return canonical(result) + b"\n"

def _protected_retained_mounts(original, document, r, volumes=None, *, state_root=None):
    if r["schema"] in GATE_FAILURE_SCHEMAS:
        protected = {
            _compose_volume_name(document, "backend", "/build"),
            _compose_volume_name(document, "backend", "/opt/fullmag/control"),
            _compose_volume_name(document, "frontend", "/state/development"),
        }
        protected_state_root = str(state_root if state_root is not None else _compose_state_root(document))
    else:
        protected = set(original["backend_volumes"].values()) | {original["frontend_volume"]}
        protected_state_root = original["state_root"]
    if volumes is not None:
        protected.add(volumes["retained"])
    return protected, protected_state_root


def _live_mount_consumes(actual, protected_volumes, protected_state_root, *, state_alias=None):
    return any((mount.get("Name") in protected_volumes or mount.get("Source") == protected_state_root
                or (state_alias is not None and mount.get("Source") == state_alias))
               and mount.get("RW") is True for mount in actual.get("Mounts", []))


def _publication_cache_profile(control, r, original, backend):
    """Read and attest the stopped backend's pinned shared-package namespace."""
    import docker_backend_volume_cache as cache
    attempt = r.get("base_attempt") or r["attempt"]
    raw = read_raw(control, "development/attempts/" + attempt + "/backend-cache.json")
    require(digest(raw) == r["attempt_documents"]["backend-cache.json"], "Backend cache profile CAS differs")
    profile = json.loads(raw)
    require(profile.get("schema") == cache.SCHEMA and profile.get("state") == "ready"
            and profile.get("shared_packages") is True
            and profile.get("volume_names") == original.get("backend_volumes")
            and profile.get("control_project") == control.project
            and isinstance(profile.get("volume_documents"), dict), "Shared package profile is not this group's ready cache")
    try:
        retained = cache._validate_volume_documents(profile["volume_documents"], profile)
        fresh = cache.inspect_volume_pair(lambda *args: docker_capture(*args).stdout.decode("utf-8"), profile)
        require(fresh == retained, "Backend cache volume identity or mountpoint changed")
        checked = {**profile, "volume_documents": fresh}
        cache.validate_container(backend, checked)
    except cache.BackendVolumeCacheError as error:
        raise BuildControlError("Cannot attest retained backend cache: " + str(error)) from error
    return checked


def _publication_shared_consumer(actual, profile, retained_volumes, state_root, *, state_alias=None):
    """Allow only a registered foreign backend using a different package unit."""
    import docker_backend_volume_cache as cache
    package = profile["volume_names"][cache.PACKAGE_VOLUME_ROLE]
    private = retained_volumes - {package}
    require(not _live_mount_consumes(actual, private, state_root, state_alias=state_alias),
            "A live container consumes private retained volumes or state")
    labels = actual.get("Config", {}).get("Labels", {})
    require(labels.get("com.docker.compose.service") == "backend"
            and isinstance(labels.get("com.docker.compose.project"), str)
            and labels["com.docker.compose.project"] != profile["control_project"],
            "Shared package consumer is not a foreign backend service")
    try:
        cache._assert_no_active_consumers(profile, [actual])
    except cache.BackendVolumeCacheError as error:
        raise BuildControlError("Unsafe shared package consumer: " + str(error)) from error


def source_scoped_build_clients(source, proc_root=Path("/proc")):
    """Find only mutating Fullmag clients whose argv or cwd binds this checkout."""
    source = Path(source).resolve(strict=True)
    require(proc_root.is_dir(), "Linux process namespace is unavailable")
    conflicts = []
    scanned = 0
    for entry in proc_root.iterdir():
        if not entry.name.isdigit() or int(entry.name) == os.getpid():
            continue
        scanned += 1
        require(scanned <= 32768, "Source-scoped process enumeration exceeded its bound")
        try:
            raw = (entry / "cmdline").read_bytes()
            require(len(raw) <= 1024 * 1024, "Source-scoped command line exceeds its bound")
            argv = [value.decode("utf-8", "strict") for value in raw.split(b"\0") if value]
            if not argv:
                continue
            mentions_source = False
            source_prefix = str(source).rstrip("/")
            for value in argv:
                normalized = value.replace("\\", "/")
                if normalized == source_prefix or normalized.startswith(source_prefix + "/"):
                    mentions_source = True
                    break
            opaque_python = ("python" in Path(argv[0].replace("\\", "/")).name.lower()
                             and ("-" in argv[1:] or "-c" in argv[1:]))
            potential = potential_build_client(argv)
            if not potential and not opaque_python:
                continue
            explicit_root = None
            for index, value in enumerate(argv):
                for option in ("--source-root", "--repo-root"):
                    if value == option and index + 1 < len(argv):
                        if option == "--source-root" or explicit_root is None:
                            explicit_root = argv[index + 1]
                    elif value.startswith(option + "="):
                        if option == "--source-root" or explicit_root is None:
                            explicit_root = value.split("=", 1)[1]
            command_index = next((index for index, value in enumerate(argv)
                                  if Path(value.replace("\\", "/")).name in {
                                      "docker-dev", "docker-dev-toolchain"}), None)
            positional_root = None
            if command_index is not None and command_index + 1 < len(argv):
                candidate = argv[command_index + 1]
                if not candidate.startswith("-"):
                    positional_root = candidate
            target_value = explicit_root if explicit_root is not None else positional_root
            if target_value is not None:
                target = Path(target_value)
                if not target.is_absolute():
                    cwd = (entry / "cwd").resolve(strict=True)
                    target = cwd / target
                if target.resolve(strict=False) == source:
                    conflicts.append(int(entry.name))
                continue
            if mentions_source:
                conflicts.append(int(entry.name))
                continue
            cwd = (entry / "cwd").resolve(strict=True)
            if cwd == source or source in cwd.parents:
                conflicts.append(int(entry.name))
        except FileNotFoundError:
            continue
        except (OSError, UnicodeDecodeError) as error:
            raise BuildControlError("Source-scoped host process absence cannot be established") from error
    return tuple(conflicts)


def _observe_host_clients(source, request, helper_name, lease_processes=()):
    # Failure-only reconciliation changes only this group's failure receipt.
    # Preserve fail-closed exclusion of a concurrent launcher for this checkout
    # without blocking unrelated worktrees or their active build clients.
    if helper_name is None and request["schema"] == GATE_ACTIVE_HELPER_SCHEMA:
        clients = set(source_scoped_build_clients(source))
        # During apply, our own open docker exec pipes appear as mutating
        # clients. Only exempt live children we started in this pinned helper.
        # Poll after the census so a reused process ID cannot qualify.
        for child in lease_processes:
            prefix = [*docker_argv("exec"), "--user", "65532:65532", "-i",
                      request["lease_helper"]["id"], "/bin/bash", "-euo", "pipefail", "-c"]
            require(child.args[:-1] == prefix and child.poll() is None,
                    "Retained helper observer or transaction is no longer live")
            clients.discard(child.pid)
        require(not clients, "A mutating Fullmag client for this checkout is still running: " + repr(clients))
    elif helper_name is None and request["schema"] not in {GATE_FAILURE_SCHEMA, STARTING_SERVICES_SCHEMA}:
        host_clients(source)


def observe(control, source, r, result=None, helper_name=None, *, lease_control=None, lease_processes=()):
    require(not control.namespace, "Namespaced control volumes need their dedicated recovery")
    gate_failure = r["schema"] in GATE_FAILURE_SCHEMAS
    active_helper_gate = r["schema"] == GATE_ACTIVE_HELPER_SCHEMA
    require(docker_capture("info", "--format", "{{.ID}}").stdout.decode().strip() == r["engine_id"], "Engine changed")
    revision = subprocess.run(["git", "-C", str(source), "rev-parse", "HEAD"], check=True, capture_output=True).stdout.decode().strip()
    require(revision == r["source_revision"], "Source revision changed")
    for name, sha in r["controller_inputs"].items():
        require(digest((source / "scripts" / name).read_bytes()) == sha, "Controller changed: " + name)
    root = _phase(r) + "/attempts/" + r["attempt"]
    raw = read_raw(control, root + "/unknown-receipt.json", optional=True)
    if raw is None:
        raw = read_raw(control, root + "/receipt.json")
    require(digest(raw) == r["receipt_sha256"], "Original receipt changed")
    document_raw = read_raw(control, _compose_relative(r))
    require(digest(document_raw) == r["compose_sha256"], "Compose changed")
    original, document = json.loads(raw), json.loads(document_raw)
    validate_original(original, document, r, control, source)
    if "podman_reboot" in r:
        require(_podman_reboot(original) == r["podman_reboot"], "Podman reboot proof changed")
    attempt_root = "development/attempts/" + (r["base_attempt"] if r["schema"] in RESUME_SCHEMAS else r["attempt"])
    for name, sha in r["attempt_documents"].items():
        require(digest(read_raw(control, attempt_root + "/" + name)) == sha, "Attempt document changed: " + name)
    volumes = None
    if r["schema"] in RESUME_SCHEMAS:
        require(Path("/proc/sys/kernel/random/boot_id").read_text().strip() == r["host_boot_id"], "WSL boot changed")
        if r["schema"] == RESUME_SCHEMA:
            volumes = _resume_documents(control, original, document, r, source)
        else:
            validate_publication_base(control, original, document, r)

    import docker_volume_dev as dev
    state = (_compose_state_root(document) if gate_failure else Path(original["state_root"]))
    if r["schema"] in RESUME_SCHEMAS:
        _interrupted_resume_certificate(state, document, r)
    elif r["schema"] == STARTING_SERVICES_SCHEMA:
        validate_starting_storage(state, document, r, original)
    else:
        dev._retained_certificate(state, document)
    require(digest(dev._certificate_path(state).read_bytes()) == r["storage_certificate_sha256"], "Storage certificate changed")
    if gate_failure:
        host = dev._session_host()
        certificate_raw = host.read_owned_regular(dev._certificate_path(state))
        owner_raw = host.read_owned_regular(state / host.OWNER_NAME)
        sentinel_raw = host.read_owned_regular(state / ".linux-native-sentinel")
        identity = r["gate_failure"]["storage_identity"]
        state_stat = state.stat()
        require(state_stat.st_ino == identity["root_inode"]
                and state_stat.st_dev == identity["retained_device"] == identity["observed_device"],
                "Initial Linux state root device/inode changed")
        validate_gate_host_documents(
            certificate_raw, owner_raw, sentinel_raw, r, r["containers"]["backend"]["image"],
            r["engine_id"], dev.local_volume(state),
        )
        gate_runtime_records = {path: read_raw(control, path, optional=True)
                                for path in GATE_RUNTIME_ABSENT_PATHS}
        validate_gate_runtime_absence(state, gate_runtime_records)

    result_sha = digest(result) if result is not None else None
    for path, expected in ((root + "/receipt.json", r["receipt_sha256"]),
                           (_phase(r) + "/current.json", r["current_sha256"]),
                           (_phase(r) + "/verified.json", r["verified_sha256"])):
        current = read_raw(control, path, optional=True)
        allowed = {expected} | ({result_sha} if result_sha and not path.endswith("verified.json") else set())
        require((digest(current) if current is not None else None) in allowed, "Durable pointer changed: " + path)
    terminal = read_raw(control, root + "/terminal.json", optional=True)
    require(terminal is None or result is not None and terminal == result, "A different terminal exists")
    active = read_raw(control, "active")
    require(active == (r["attempt"] + "\n").encode() and digest(active) == r["active_sha256"], "Active owner changed")
    if active_helper_gate:
        # The retained reader can only exec in the existing helper. Reconstruct
        # its original docker run command with the launcher's unmodified control.
        helper_document, helper_id = _validate_helper(
            control if lease_control is None else lease_control,
            original["helper_container"], r["attempt"], phase="development")
        validate_active_helper_pin(helper_document, r["lease_helper"], control.project)
        _validate_helper_logged(helper_id)
    else:
        require(_probe_helper_absence(original["helper_container"]) == r["helper_absence_sha256"],
                "Original helper is present")
    group_ids = docker_capture("ps", "--all", "--no-trunc", "--filter",
                               "label=com.docker.compose.project=" + control.project,
                               "--format", "{{.ID}}").stdout.decode().split()
    if active_helper_gate:
        require(len(group_ids) == 3 and len(set(group_ids)) == 3,
                "Active-helper gate recovery requires exactly both services and the original helper")
    actuals = _service_inspect(group_ids) if group_ids else []
    app_ids = set()
    lease_helper_ids = set()
    publication_cache = None
    for actual in actuals:
        if helper_name and actual.get("Name") == "/" + helper_name:
            continue
        service = actual.get("Config", {}).get("Labels", {}).get("com.docker.compose.service")
        if active_helper_gate and service == "build-control":
            validate_active_helper_pin(actual, r["lease_helper"], control.project)
            require(actual.get("Name") == "/" + original["helper_container"],
                    "Active development helper name differs")
            lease_helper_ids.add(actual["Id"])
            continue
        require(service in r["containers"], "Unexpected group resource retained")
        if active_helper_gate and service == "frontend":
            validate_active_gate_frontend(actual, r["containers"][service], original, control.project)
        else:
            validate_container(actual, r["containers"][service], service, control.project,
                               interrupted_resume=r["schema"] == RESUME_SCHEMA,
                               gate_failure=gate_failure, podman_reboot=r.get("podman_reboot"))
        if r["schema"] == SCHEMA:
            validate_service_started_at(actual, service, original)
        if r["schema"] == STARTING_SERVICES_SCHEMA:
            validate_starting_service(actual, service, original)
            config = json.loads(docker_capture("image", "inspect", actual["Image"]).stdout)[0]["Config"]
            dev._validate_retained_service(document, actual, service, config, allow_legacy_frontend=True)
            if service == "backend":
                publication_cache = _publication_cache_profile(control, r, original, actual)
        if active_helper_gate:
            config = json.loads(docker_capture("image", "inspect", actual["Image"]).stdout)[0]["Config"]
            dev._validate_retained_service(
                document, actual, service, config, allow_legacy_frontend=True)
            validate_gate_container_mounts(actual, service, document, state)
            validate_active_gate_group_volume_subpaths(actual, service, document, control.volume)
            if service == "backend":
                publication_cache = _publication_cache_profile(control, r, original, actual)
        elif gate_failure or r["schema"] == PUBLICATION_SCHEMA:
            validate_gate_container_mounts(actual, service, document, state)
        if gate_failure and service == "backend":
            require(actual["State"].get("StartedAt") == r["gate_failure"]["backend_started_at"],
                    "Backend initial-gate incarnation start time differs")
            package = _stopped_package_documents(actual, r)
            require(package == {"receipt_sha256": r["gate_failure"]["package_receipt_sha256"],
                                "provenance_sha256": r["gate_failure"]["provenance_sha256"]},
                    "Initial-gate package publication CAS changed")
        if r["schema"] == PUBLICATION_SCHEMA:
            validate_publication_service(actual, service, original, r)
            if service == "backend":
                validate_publication_evidence(actual, r, state)
                publication_cache = _publication_cache_profile(control, r, original, actual)
        if volumes is not None:
            mounts = {mount.get("Destination"): mount for mount in actual.get("Mounts", [])}
            if service == "backend":
                require(actual["State"].get("StartedAt") == original["backend_started_at"], "Backend namespace start differs")
                for destination, role in (("/build", "build"), ("/opt/fullmag/package", "package"), ("/opt/fullmag/control", "control")):
                    mount = mounts.get(destination, {})
                    require(mount.get("Type") == "volume" and mount.get("RW") is True
                            and mount.get("Name") == original["backend_volumes"][role], "Backend volume differs: " + role)
                publication = _stopped_package_documents(actual)
                require(publication == {key: r["failure"][key] for key in publication}, "Retained publication CAS changed")
            else:
                mount = mounts.get("/state/development", {})
                require(mount.get("Type") == "volume" and mount.get("RW") is True
                        and mount.get("Name") == volumes["retained"], "Retained frontend mount differs")
        app_ids.add(actual["Id"])
    require(app_ids == {pin["id"] for pin in r["containers"].values()}, "Service inventory differs")
    if active_helper_gate:
        require(lease_helper_ids == {r["lease_helper"]["id"]}, "Original active helper inventory differs")
    if r["schema"] in {SCHEMA, STARTING_SERVICES_SCHEMA}:
        for filename in ("backend-build-receipt.json", "provenance.json", "handoff-log.json"):
            require(read_raw(control, root + "/" + filename, optional=True) is None, "Package handoff was observed")
    if active_helper_gate or "podman_reboot" in r:
        for filename in ("backend-build-receipt.json", "provenance.json", "handoff-log.json",
                         "storage-probe-log.json", "worker-cgroup-compose.json", "worker-cgroup-log.json"):
            require(read_raw(control, root + "/" + filename, optional=True) is None,
                    "Active-helper attempt crossed a runtime publication boundary")
    if gate_failure:
        logs = bounded_capture(docker_argv("logs", r["containers"]["backend"]["id"]),
                               timeout=90, maximum=MAX_LOG_BYTES)
        require(logs.returncode == 0, "Pinned stopped backend log could not be read")
    else:
        logs = docker_capture("logs", r["containers"]["backend"]["id"])
    raw_logs = logs.stdout + logs.stderr
    require(len(raw_logs) <= (MAX_LOG_BYTES if gate_failure else 33554432)
            and digest(raw_logs) == r["backend_log_sha256"], "Backend log changed or exceeds its pin")
    if gate_failure:
        validate_gate_log(raw_logs)
    elif r["schema"] not in RESUME_SCHEMAS:
        validate_no_handoff_or_api(raw_logs)
        if "podman_reboot" in r:
            require(b"phase=make state=start" in raw_logs, "Missing pre-runtime build log")
    running = docker_capture("ps", "--no-trunc", "--format", "{{.ID}}").stdout.decode().split()
    retained_volumes, retained_state_root = _protected_retained_mounts(
        original, document, r, volumes, state_root=state if gate_failure else None)
    state_alias = (document["services"]["backend"].get("x-fullmag-daemon-binds", {}).get("/state")
                   if r["schema"] in {GATE_FAILURE_SCHEMA, GATE_ACTIVE_HELPER_SCHEMA,
                                       PUBLICATION_SCHEMA, STARTING_SERVICES_SCHEMA} else None)
    known_live_ids = ({r["containers"]["frontend"]["id"], r["lease_helper"]["id"]}
                      if active_helper_gate else set())
    for actual in (_service_inspect(running) if running else []):
        if helper_name and actual.get("Name") == "/" + helper_name:
            continue
        if active_helper_gate and actual.get("Id") in known_live_ids:
            continue
        if _live_mount_consumes(actual, retained_volumes, retained_state_root, state_alias=state_alias):
            require(r["schema"] in {PUBLICATION_SCHEMA, STARTING_SERVICES_SCHEMA} and publication_cache is not None,
                    "A live container consumes retained volumes")
            _publication_shared_consumer(actual, publication_cache, retained_volumes, retained_state_root,
                                         state_alias=state_alias)
    _observe_host_clients(source, r, helper_name, lease_processes)
    return raw, document

def transaction_script(control, r, request_path, request_sha, result_path, result_sha):
    phase = _phase(r)
    root = phase + "/attempts/" + r["attempt"]
    q = shlex.quote
    checks = []
    for path, allowed in (("active", [r["active_sha256"]]), (request_path, [request_sha]),
        (result_path, [result_sha]), (_compose_relative(r), [r["compose_sha256"]]),
        (root + "/receipt.json", [r["receipt_sha256"], result_sha]),
        (phase + "/current.json", [r["current_sha256"], result_sha]),
        (phase + "/verified.json", [r["verified_sha256"]]),
        (root + "/terminal.json", [None, result_sha]), (root + "/unknown-receipt.json", [None, r["receipt_sha256"]])):
        path = control.path(path)
        alternatives = ["test \"$observed\" = " + q(x) for x in allowed if x is not None]
        if None in allowed:
            alternatives.append("test \"$observed\" = absent")
        checks.append("observe " + q(path) + "; { " + " || ".join(alternatives) + "; }")
    documents = {"development/attempts/" + (r["base_attempt"] if r["schema"] in RESUME_SCHEMAS else r["attempt"]) + "/" + name: sha
                 for name, sha in r["attempt_documents"].items()}
    if r["schema"] in RESUME_SCHEMAS:
        documents.update({"frontend/development-inputs.json": r["failure"]["inputs_sha256"],
            "development/attempts/" + r["base_attempt"] + "/terminal.json": r["failure"]["previous_receipt_sha256"],
            "backend/runtime-provenance.json": r["failure"]["provenance_sha256"]})
    if r["schema"] == PUBLICATION_SCHEMA:
        documents.update({path: r["observation_failure"]["runtime_documents"][key]
                          for key, path in PUBLICATION_CONTROL_FILES.items()})
    if r["schema"] == PUBLICATION_SCHEMA or "podman_reboot" in r:
        for filename in ("backend-build-receipt.json", "provenance.json", "storage-probe-log.json",
                         "worker-cgroup-compose.json", "worker-cgroup-log.json", "docker_worker_cgroup.py"):
            checks.append("observe " + q(control.path(root + "/" + filename)) + "; test \"$observed\" = absent")
    for path, sha in documents.items():
        checks.append("observe " + q(control.path(path)) + "; test \"$observed\" = " + q(sha))
    verification = "\n".join(checks)
    return """umask 027
regular() { test -f "$1"; test ! -L "$1"; test "$(readlink -f "$1")" = "$1"; test "$(stat -c %h "$1")" = 1; }
observe() { if test -e "$1"; then regular "$1"; observed=$(sha256sum "$1" | cut -d' ' -f1); else test ! -L "$1"; observed=absent; fi; }
regular /control/operation.lock
exec 9<>/control/operation.lock
flock -n 9
""" + verification + "\nprintf 'READY\\n'\nIFS= read -r decision\ntest \"$decision\" = APPLY\n" + verification + "\nregular " + q(control.path(root + "/unknown-receipt.json")) + "; test \"$(sha256sum " + q(control.path(root + "/unknown-receipt.json")) + " | cut -d\' \' -f1)\" = " + q(r["receipt_sha256"]) + "\n" + """publish() { local path="$1" payload="$2" parent temp; parent="${path%/*}"; test "$(readlink -f "$parent")" = "$parent"; temp=$(mktemp "$parent/.interrupt.XXXXXXXX"); cat "$payload" > "$temp"; sync "$temp"; mv -T "$temp" "$path"; sync "$parent"; }
""" + "\n".join("publish " + q(control.path(path)) + " " + q(control.path(result_path)) for path in
        (root + "/receipt.json", phase + "/current.json", root + "/terminal.json")) + "\n" + \
        "rm -- /control/active\nsync /control\nprintf 'COMMITTED\\n'\n"


@contextmanager
def retained_development_observer(control, r, original_raw):
    """Use the pinned original helper as a read/write bridge while it owns the lease."""
    import selectors
    from docker_dev_host import docker_argv
    original = json.loads(original_raw)
    helper_name = original["helper_container"]
    helper_document, helper_id = _validate_helper(
        control, helper_name, r["attempt"], phase="development")
    validate_active_helper_pin(helper_document, r["lease_helper"], control.project)
    _validate_helper_logged(helper_id)
    root = "development/attempts/" + r["attempt"]
    if (read_raw(control, root + "/receipt.json") != original_raw
            or read_raw(control, root + "/terminal.json", optional=True) is not None
            or read_raw(control, "active") != (r["attempt"] + "\n").encode()):
        raise BuildControlError("Original development receipt/terminal/active changed before retained observation")
    prefix = [*docker_argv("exec"), "--user", "65532:65532", "-i", helper_id,
              "/bin/bash", "-euo", "pipefail", "-c"]
    script = control._namespace_guard(active_helper_observer_lock_script(r["attempt"]) +
        "test -f /control/operation.lock; test ! -L /control/operation.lock; "
        "exec 8</control/operation.lock; "
        "if flock -n -E 51 8; then exit 52; else lock_status=$?; "
        "test \"$lock_status\" -eq 51; fi; "
        "printf 'OBSERVING\\n'; cat >/dev/null")
    process = subprocess.Popen([*prefix, script], stdin=subprocess.PIPE,
                               stdout=subprocess.PIPE, stderr=subprocess.PIPE)
    try:
        with selectors.DefaultSelector() as selector:
            selector.register(process.stdout, selectors.EVENT_READ)
            if not selector.select(30) or process.stdout.readline(32) != b"OBSERVING\n" or process.poll() is not None:
                raise BuildControlError("Original development helper did not retain its lock")
        retained = copy.copy(control)
        def helper_args(command, **options):
            if options:
                raise BuildControlError("Retained development observer cannot create a new helper")
            if process.poll() is not None:
                raise BuildControlError("Original development helper observer exited")
            return [*prefix, control._namespace_guard(command)]
        retained.helper_args = helper_args

        def check():
            if process.poll() is not None:
                raise BuildControlError("Original development helper observer exited")
            current_document, current_id = _validate_helper(
                control, helper_name, r["attempt"], phase="development")
            validate_active_helper_pin(current_document, r["lease_helper"], control.project)
            _validate_helper_logged(current_id)
            if current_id != helper_id:
                raise BuildControlError("Original development helper ID changed")
            current_receipt = read_raw(retained, root + "/receipt.json")
            unknown = read_raw(retained, root + "/unknown-receipt.json", optional=True)
            active = read_raw(retained, "active")
            if (current_receipt != original_raw or unknown not in (None, original_raw)
                    or active != (r["attempt"] + "\n").encode()
                    or read_raw(retained, root + "/terminal.json", optional=True) is not None):
                raise BuildControlError("Original development receipt or active lease changed")
        check()
        yield retained, process, check
    finally:
        if process.stdin is not None:
            process.stdin.close()
        try:
            process.wait(timeout=10)
        except subprocess.TimeoutExpired:
            process.terminate()
            process.wait(timeout=10)


def active_helper_observer_lock_script(attempt):
    """Lock the existing attempt directory to serialize concurrent applies."""
    require(isinstance(attempt, str) and TOKEN.fullmatch(attempt),
            "Canonical attempt required for recovery serialization")
    attempt_directory = shlex.quote("/control/development/attempts/" + attempt)
    return (
        f"test -d {attempt_directory}; test ! -L {attempt_directory}; "
        f"exec 7<{attempt_directory}; "
        f"test \"$(stat -Lc '%d:%i' /proc/$$/fd/7)\" = \"$(stat -Lc '%d:%i' {attempt_directory})\"; "
        "flock -n -E 51 7; "
    )


def active_helper_transaction_script(control, r, request_path, request_sha, result_path, result_sha):
    """Publish terminal last while the original exact helper retains operation.lock."""
    script = transaction_script(control, r, request_path, request_sha, result_path, result_sha)
    lock_acquisition = "exec 9<>/control/operation.lock\nflock -n 9"
    lock_probe = ("exec 8</control/operation.lock\n"
                  "if flock -n -E 51 8; then exit 52; else lock_status=$?; "
                  "test \"$lock_status\" -eq 51; fi")
    require(lock_acquisition in script, "Standard recovery transaction lost its operation lock gate")
    require("rm -- /control/active\nsync /control\n" in script,
            "Standard recovery transaction lost active-owner finalization")
    script = script.replace(lock_acquisition, lock_probe, 1)
    script = script.replace("rm -- /control/active\nsync /control\n", "sync /control\n", 1)
    require("rm -- /control/active" not in script and "flock -n 9" not in script,
            "Active-helper transaction must retain the original lease owner")
    return script

def _confirm_active_helper_release(control, r, result):
    root = "development/attempts/" + r["attempt"]
    helper_name = "fullmag-control-" + r["attempt"]
    deadline = time.monotonic() + 30
    while time.monotonic() < deadline:
        active = read_raw(control, "active", optional=True)
        terminal = read_raw(control, root + "/terminal.json", optional=True)
        receipt = read_raw(control, root + "/receipt.json", optional=True)
        if active is None and terminal == result and receipt == result:
            if _probe_helper_absence(helper_name) is not None:
                return
        require(active in ((r["attempt"] + "\n").encode(), None), "Active owner changed during helper release")
        time.sleep(0.25)
    raise BuildControlError("Original helper release was not confirmed; resources remain retained")


def reconcile_active_helper(args, control, source, r, original_raw, result):
    base = "development/attempts/" + r["attempt"]
    request_sha = args.request_sha256
    active = read_raw(control, "active", optional=True)
    if active is None:
        require(read_raw(control, base + "/terminal.json", optional=True) == result
                and read_raw(control, base + "/receipt.json") == result,
                "No matching completed active-helper recovery")
        print(json.dumps({"state": "failed-confirmed", "replay": True,
                          "services_started": False, "original_helper_released_active": True}))
        return
    observe(control, source, r, result)
    result_path = "verification/development-interrupted/" + request_sha + "/result.json"
    write_immutable(control, result_path, result)
    with retained_development_observer(control, r, original_raw) as (retained, observer, check):
        observe(retained, source, r, result, lease_control=control, lease_processes=(observer,))
        check()
        if args.preview:
            print(json.dumps({"state": "validated-only", "result_sha256": digest(result),
                              "native_state_changed": False, "active_lease_preserved": True,
                              "services_started": False}))
            return
        write_immutable(retained, base + "/unknown-receipt.json", original_raw)
        script = active_helper_transaction_script(
            retained, r, args.request, request_sha, result_path, digest(result))
        helper = subprocess.Popen(retained.helper_args(script), stdin=subprocess.PIPE,
                                  stdout=subprocess.PIPE, stderr=subprocess.PIPE)
        try:
            require(control._line(helper) == "READY", "Original helper lease was not verified")
            observe(retained, source, r, result, lease_control=control, lease_processes=(observer, helper))
            check()
            helper.stdin.write(b"APPLY\n"); helper.stdin.flush(); helper.stdin.close()
            require(control._line(helper) == "COMMITTED", "Recovery outcome unknown; replay exact request")
            require(helper.wait(timeout=30) == 0, "Active-helper recovery transaction failed")
        finally:
            if helper.stdin and not helper.stdin.closed:
                helper.stdin.close()
    _confirm_active_helper_release(control, r, result)
    require(read_raw(control, "development/current.json") == result
            and read_raw(control, base + "/terminal.json") == result
            and read_raw(control, "active", optional=True) is None,
            "Terminal failure was not confirmed after original helper release")
    print(json.dumps({"state": "failed-confirmed", "result_sha256": digest(result),
                      "services_started": False, "original_helper_released_active": True}))


def build_publication_request(control, source, attempt, base_attempt):
    """Build a pinned request in the control volume; never reconcile it."""
    import docker_volume_dev as dev
    require(TOKEN.fullmatch(attempt) and TOKEN.fullmatch(base_attempt) and attempt != base_attempt,
            "Distinct canonical attempt pins required")
    root, base = "resume/attempts/" + attempt, "development/attempts/" + base_attempt
    raw = read_raw(control, root + "/receipt.json")
    original = json.loads(raw)
    compose_raw = read_raw(control, base + "/compose.json")
    document = json.loads(compose_raw)
    ids = docker_capture("ps", "--all", "--no-trunc", "--filter",
                         "label=com.docker.compose.project=" + control.project, "--format", "{{.ID}}").stdout.decode().split()
    require(len(ids) == 2, "Exactly two stopped application services required")
    actuals = json.loads(docker_capture("inspect", *ids).stdout)
    actual = {value.get("Config", {}).get("Labels", {}).get("com.docker.compose.service"): value for value in actuals}
    require(set(actual) == {"backend", "frontend"}, "Unexpected group resources")
    state = Path(original["state_root"])
    certificate_raw = dev._session_host().read_owned_regular(dev._certificate_path(state))
    certificate = json.loads(certificate_raw)
    receipt_raw = stopped_file(actual["backend"]["Id"], "/opt/fullmag/package/backend-build-receipt.json")
    provenance_raw = stopped_file(actual["backend"]["Id"], "/opt/fullmag/control/backend/runtime-provenance.json")
    receipt, provenance = json.loads(receipt_raw), json.loads(provenance_raw)
    source_identity = receipt["source"]
    binary = [item["sha256"] for item in receipt["artifacts"] if item.get("path") == "bin/fullmag-bin"]
    require(len(binary) == 1, "One retained native binary required")
    runtime = {key: stopped_file(actual["backend"]["Id"], path) for key, path in PUBLICATION_FILES.items()}
    require(all(read_raw(control, path) == runtime[key] for key, path in PUBLICATION_CONTROL_FILES.items()),
            "Runtime mount/control-volume binding differs")
    def optional_digest(path):
        value = read_raw(control, path, optional=True)
        return digest(value) if value is not None else None
    r = {"schema": PUBLICATION_SCHEMA, "attempt": attempt, "base_attempt": base_attempt,
        "source_root": str(source), "source_revision": subprocess.run(
            ["git", "-C", str(source), "rev-parse", "HEAD"], check=True, capture_output=True).stdout.decode().strip(),
        "compose_project": control.project, "engine_id": docker_capture("info", "--format", "{{.ID}}").stdout.decode().strip(),
        "observed_at": time.time(), "receipt_sha256": digest(raw), "compose_sha256": digest(compose_raw),
        "active_sha256": digest(read_raw(control, "active")),
        "current_sha256": optional_digest("resume/current.json"), "verified_sha256": optional_digest("resume/verified.json"),
        "helper_absence_sha256": _probe_helper_absence(original["helper_container"]),
        "backend_log_sha256": "", "controller_sha256": digest(Path(__file__).read_bytes()),
        "storage_certificate_sha256": digest(certificate_raw),
        "host_boot_id": Path("/proc/sys/kernel/random/boot_id").read_text().strip(),
        "storage_identity": {"root_inode": state.stat().st_ino, "retained_device": certificate["host_device"],
                             "observed_device": dev.local_volume(state)["host_device"]},
        "containers": {key: {"id": value["Id"], "image": value["Image"], "fingerprint": fingerprint(value),
                              "state_sha256": digest(canonical(value["State"]))} for key, value in actual.items()},
        "controller_inputs": {name: digest((source / "scripts" / name).read_bytes()) for name in CONTROLLERS + (
            "docker_volume_development_interrupted.py", "docker_volume_frontend_frozen_recovery.py", "docker_development_inputs.py")},
        "attempt_documents": {name: digest(read_raw(control, base + "/" + name)) for name in (
            "backend-cache.json", "group-ledger.json", "frontend-seed.json", "cache-maintenance-compose.json")},
        "failure": {"inputs_sha256": digest(read_raw(control, "frontend/development-inputs.json")),
            "previous_receipt_sha256": digest(read_raw(control, base + "/terminal.json")),
            "receipt_sha256": digest(receipt_raw), "provenance_sha256": digest(provenance_raw)},
        "observation_failure": {"source_commit": source_identity["resolved_commit"],
            "source_digest": source_identity["source_digest"], "source_snapshot_sha256": source_identity["source_snapshot_sha256"],
            "binary_sha256": binary[0], "runtime_documents": {key: digest(value) for key, value in runtime.items()},
            "storage_documents": {name: digest(dev._session_host().read_owned_regular(state / name)) for name in STORAGE_FILES},
            "service_times": {key: {field: value["State"][field] for field in ("StartedAt", "FinishedAt")}
                              for key, value in actual.items()}}}
    logs = docker_capture("logs", actual["backend"]["Id"])
    r["backend_log_sha256"] = digest(logs.stdout + logs.stderr)
    validate_request(r)
    observe(control, source, r)
    payload = canonical(r) + b"\n"
    path = "verification/resume-publication-interrupted/" + attempt + "/" + digest(payload) + "/request.json"
    write_immutable(control, path, payload)
    return {"state": "request-pinned", "request": path, "request_sha256": digest(payload),
            "opis": "Zapisano żądanie w wolumenie control; nie zmieniono receiptów operacji ani runtime"}


def build_gate_active_helper_request(control, source, attempt, frontend_port, network_subnet):
    """Pin a pre-admission gate failure while the original development helper is alive."""
    import docker_volume_dev as dev
    require(not control.namespace, "Namespaced control volumes need their dedicated recovery")
    require(TOKEN.fullmatch(attempt), "Canonical active-helper development attempt pin required")
    target = {"frontend_port": frontend_port, "network_subnet": network_subnet}
    validate_active_gate_target_shape(target)
    root = "development/attempts/" + attempt
    original_raw = read_raw(control, root + "/unknown-receipt.json", optional=True)
    if original_raw is None:
        original_raw = read_raw(control, root + "/receipt.json")
    original = json.loads(original_raw)
    compose_raw = read_raw(control, root + "/compose.json")
    document = json.loads(compose_raw)
    validate_active_gate_target(document, target)

    ids = docker_capture("ps", "--all", "--no-trunc", "--filter",
                         "label=com.docker.compose.project=" + control.project,
                         "--format", "{{.ID}}").stdout.decode().split()
    require(len(ids) == 3 and len(set(ids)) == 3,
            "Active-helper gate recovery requires both services and exactly one control helper")
    actuals = json.loads(docker_capture("inspect", *ids).stdout)
    actual = {}
    helper_rows = []
    for row in actuals:
        service = row.get("Config", {}).get("Labels", {}).get("com.docker.compose.service")
        if service == "build-control":
            helper_rows.append(row)
        else:
            require(service in ("backend", "frontend") and service not in actual,
                    "Unexpected or duplicate active-gate service")
            actual[service] = row
    require(set(actual) == {"backend", "frontend"} and len(helper_rows) == 1,
            "Exact active-gate service/helper inventory is required")
    helper_name = "fullmag-control-" + attempt
    helper_document, helper_id = _validate_helper(control, helper_name, attempt, phase="development")
    _validate_helper_logged(helper_id)
    require(helper_rows[0].get("Id") == helper_id,
            "Active development helper inspect ID differs from the group inventory")

    state = _compose_state_root(document)
    require(original.get("state_root") == str(state), "Original active-gate state root differs")
    dev._retained_certificate(state, document)
    host = dev._session_host()
    certificate_raw = host.read_owned_regular(dev._certificate_path(state))
    owner_raw = host.read_owned_regular(state / host.OWNER_NAME)
    sentinel_raw = host.read_owned_regular(state / ".linux-native-sentinel")
    local_identity = dev.local_volume(state)
    storage_identity = {"root_inode": state.stat().st_ino,
                        "retained_device": local_identity["host_device"],
                        "observed_device": local_identity["host_device"]}
    gate_host_request = {"gate_failure": {"storage_identity": storage_identity,
        "owner_marker_sha256": digest(owner_raw), "sentinel_sha256": digest(sentinel_raw)},
        "storage_certificate_sha256": digest(certificate_raw)}
    certificate = validate_gate_host_documents(
        certificate_raw, owner_raw, sentinel_raw, gate_host_request,
        actual["backend"]["Image"], docker_capture("info", "--format", "{{.ID}}").stdout.decode().strip(),
        local_identity,
    )
    storage_identity = {"root_inode": state.stat().st_ino,
                        "retained_device": certificate["host_device"],
                        "observed_device": local_identity["host_device"]}
    require(storage_identity["retained_device"] == storage_identity["observed_device"],
            "Initial Linux state device differs from its retained certificate")

    backend_state = actual["backend"].get("State", {})
    frontend_state = actual["frontend"].get("State", {})
    require(backend_state.get("Status") == "exited" and backend_state.get("ExitCode") == 2,
            "Backend did not stop at the pinned Linux native admission failure")
    require(frontend_state.get("Status") == "running"
            and frontend_state.get("Health", {}).get("Status") == "healthy",
            "Frontend is not the healthy running service required by this recovery")
    service_started_at = {service: original.get(service + "_started_at")
                          for service in ("backend", "frontend")}

    package_receipt_raw = stopped_file(
        actual["backend"]["Id"], "/opt/fullmag/package/backend-build-receipt.json")
    provenance_raw = stopped_file(
        actual["backend"]["Id"], "/opt/fullmag/control/backend/runtime-provenance.json")
    try:
        package_receipt = json.loads(package_receipt_raw)
        provenance = json.loads(provenance_raw)
    except (UnicodeDecodeError, json.JSONDecodeError, TypeError) as error:
        raise BuildControlError("Initial Linux gate package/provenance is not valid JSON") from error
    source_metadata = package_receipt.get("source") if isinstance(package_receipt, dict) else None
    source_commit = source_metadata.get("resolved_commit") if isinstance(source_metadata, dict) else None
    gate_failure = {
        "backend_started_at": backend_state.get("StartedAt"),
        "backend_exit_code": backend_state.get("ExitCode"),
        "build_source_commit": source_commit,
        "package_receipt_sha256": digest(package_receipt_raw),
        "provenance_sha256": digest(provenance_raw),
        "owner_marker_sha256": digest(owner_raw),
        "sentinel_sha256": digest(sentinel_raw),
        "storage_identity": storage_identity,
    }
    r = {
        "schema": GATE_ACTIVE_HELPER_SCHEMA,
        "attempt": attempt,
        "source_root": str(source),
        "source_revision": subprocess.run(
            ["git", "-C", str(source), "rev-parse", "HEAD"], check=True, capture_output=True
        ).stdout.decode().strip(),
        "compose_project": control.project,
        "engine_id": docker_capture("info", "--format", "{{.ID}}").stdout.decode().strip(),
        "observed_at": time.time(),
        "receipt_sha256": digest(original_raw),
        "compose_sha256": digest(compose_raw),
        "active_sha256": digest(read_raw(control, "active")),
        "current_sha256": (lambda raw: digest(raw) if raw is not None else None)(
            read_raw(control, "development/current.json", optional=True)),
        "verified_sha256": (lambda raw: digest(raw) if raw is not None else None)(
            read_raw(control, "development/verified.json", optional=True)),
        "backend_log_sha256": "",
        "controller_sha256": digest(Path(__file__).read_bytes()),
        "storage_certificate_sha256": digest(certificate_raw),
        "containers": {
            service: {"id": row["Id"], "image": row["Image"], "fingerprint": fingerprint(row),
                      "state_sha256": (active_gate_state_digest(row, service) if service == "frontend"
                                       else digest(canonical(row["State"]))) }
            for service, row in actual.items()
        },
        "lease_helper": {"id": helper_id, "image": helper_document["Image"],
                         "fingerprint": fingerprint(helper_document),
                         "state_sha256": digest(canonical(helper_document["State"]))},
        "service_started_at": service_started_at,
        "target": target,
        "gate_failure": gate_failure,
        "controller_inputs": {
            name: digest((source / "scripts" / name).read_bytes())
            for name in GATE_ACTIVE_HELPER_CONTROLLERS
        },
        "attempt_documents": {
            name: digest(read_raw(control, root + "/" + name)) for name in (
                "backend-cache.json", "group-ledger.json", "frontend-seed.json", "cache-maintenance-compose.json"
            )
        },
    }
    logs = bounded_capture(docker_argv("logs", actual["backend"]["Id"]),
                           timeout=90, maximum=MAX_LOG_BYTES)
    require(logs.returncode == 0, "Pinned backend gate log could not be read")
    r["backend_log_sha256"] = digest(logs.stdout + logs.stderr)
    validate_request(r)
    observe(control, source, r)

    payload = canonical(r) + b"\n"
    path = "verification/development-gate-active-helper-interrupted/" + attempt + "/" + digest(payload) + "/request.json"
    write_immutable(control, path, payload)
    return {"state": "request-pinned", "request": path, "request_sha256": digest(payload),
            "original_helper_preserved": True, "runtime_unchanged": True}


def build_interrupted_request(control, source, attempt):
    """Pin an initial pre-handoff development interruption; do not reconcile it."""
    import docker_volume_dev as dev
    require(TOKEN.fullmatch(attempt), "Canonical development attempt pin required")
    root = "development/attempts/" + attempt
    raw = read_raw(control, root + "/unknown-receipt.json", optional=True)
    if raw is None:
        raw = read_raw(control, root + "/receipt.json")
    original = json.loads(raw)
    compose_raw = read_raw(control, root + "/compose.json")
    document = json.loads(compose_raw)

    ids = docker_capture("ps", "--all", "--no-trunc", "--filter",
                         "label=com.docker.compose.project=" + control.project,
                         "--format", "{{.ID}}").stdout.decode().split()
    require(len(ids) == 2 and len(set(ids)) == 2,
            "Exactly two application service containers required")
    actuals = _service_inspect(ids)
    actual = {}
    for row in actuals:
        service = row.get("Config", {}).get("Labels", {}).get("com.docker.compose.service")
        require(service in ("backend", "frontend") and service not in actual,
                "Unexpected or duplicate service container")
        actual[service] = row
    require(set(actual) == {"backend", "frontend"}, "Both exact application services are required")

    state_value = original.get("state_root")
    require(isinstance(state_value, str) and bool(state_value), "Original storage root is missing")
    state = Path(state_value)
    dev._retained_certificate(state, document)
    certificate_raw = dev._session_host().read_owned_regular(dev._certificate_path(state))

    def optional_digest(path):
        value = read_raw(control, path, optional=True)
        return digest(value) if value is not None else None

    r = {
        "schema": SCHEMA,
        "attempt": attempt,
        "source_root": str(source),
        "source_revision": subprocess.run(
            ["git", "-C", str(source), "rev-parse", "HEAD"], check=True, capture_output=True
        ).stdout.decode().strip(),
        "compose_project": control.project,
        "engine_id": docker_capture("info", "--format", "{{.ID}}").stdout.decode().strip(),
        "observed_at": time.time(),
        "receipt_sha256": digest(raw),
        "compose_sha256": digest(compose_raw),
        "active_sha256": digest(read_raw(control, "active")),
        "current_sha256": optional_digest("development/current.json"),
        "verified_sha256": optional_digest("development/verified.json"),
        "helper_absence_sha256": _probe_helper_absence(original.get("helper_container")),
        "backend_log_sha256": "",
        "controller_sha256": digest(Path(__file__).read_bytes()),
        "storage_certificate_sha256": digest(certificate_raw),
        "containers": {
            service: {"id": row["Id"], "image": row["Image"], "fingerprint": fingerprint(row),
                      "state_sha256": digest(canonical(row["State"]))}
            for service, row in actual.items()
        },
        "controller_inputs": {
            name: digest((source / "scripts" / name).read_bytes()) for name in CONTROLLERS
        },
        "attempt_documents": {
            name: digest(read_raw(control, root + "/" + name)) for name in (
                "backend-cache.json", "group-ledger.json", "frontend-seed.json", "cache-maintenance-compose.json"
            )
        },
    }
    if original.get("engine_binding", {}).get("engine") == "podman":
        certificate = json.loads(certificate_raw)
        r.update(schema=STARTING_SERVICES_SCHEMA, podman_reboot=_podman_reboot(original),
                 storage_identity=dict(root_inode=state.stat().st_ino,
                                       retained_device=certificate["host_device"],
                                       observed_device=state.stat().st_dev))
    logs = docker_capture("logs", actual["backend"]["Id"])
    r["backend_log_sha256"] = digest(logs.stdout + logs.stderr)
    validate_request(r)
    observe(control, source, r)

    payload = canonical(r) + b"\n"
    path = _interrupted_request_path(attempt, digest(payload))
    write_immutable(control, path, payload)
    return {"state": "request-pinned", "request": path, "request_sha256": digest(payload),
            "opis": "Zapisano żądanie w wolumenie control; bez zmian receiptów, active, owner ani runtime"}


def reconcile(args):
    from docker_dev import _select_source, _compose_identity
    source, layout = _select_source(Path(args.source_root).resolve(strict=True), args.source_root)
    identity = _compose_identity(layout)
    cfg = toolchain_configuration(source, identity)
    control = BuildControl(identity, cfg["services"]["fem-gpu-toolchain"]["build"]["args"]["FULLMAG_CUDA_BASE_IMAGE"])
    request_raw = read_raw(control, args.request)
    require(digest(request_raw) == args.request_sha256, "Request CAS differs")
    r = json.loads(request_raw); validate_request(r)
    require(digest(Path(__file__).read_bytes()) == r["controller_sha256"], "Recovery controller differs")
    base = _phase(r) + "/attempts/" + r["attempt"]
    original_raw = read_raw(control, base + "/unknown-receipt.json", optional=True)
    if original_raw is None:
        original_raw = read_raw(control, base + "/receipt.json")
    require(digest(original_raw) == r["receipt_sha256"], "Original receipt CAS differs")
    document = json.loads(read_raw(control, _compose_relative(r)))
    result = failure_result(original_raw, document, r, args.request_sha256)
    if read_raw(control, "active", optional=True) is None:
        if r["schema"] == PUBLICATION_SCHEMA:
            verified = read_raw(control, "resume/verified.json", optional=True)
            require((digest(verified) if verified is not None else None) == r["verified_sha256"],
                    "Verified pointer changed after archived reconciliation")
        require(read_raw(control, base + "/terminal.json", optional=True) == result
            and read_raw(control, base + "/receipt.json") == result, "No matching completed recovery")
        print(json.dumps({"state": "failed-confirmed", "replay": True, "services_started": False, "archived_receipt_confirmation_only": True}))
        return
    if r["schema"] == GATE_ACTIVE_HELPER_SCHEMA:
        reconcile_active_helper(args, control, source, r, original_raw, result)
        return
    observe(control, source, r, result)
    result_path = "verification/" + _phase(r) + "-interrupted/" + args.request_sha256 + "/result.json"
    write_immutable(control, result_path, result)
    script = transaction_script(control, r, args.request, args.request_sha256, result_path, digest(result))
    helper_name = "fullmag-" + _phase(r) + "-reconcile-" + r["attempt"]
    helper = subprocess.Popen(control.helper_args(script, name=helper_name), stdin=subprocess.PIPE,
                              stdout=subprocess.PIPE, stderr=subprocess.PIPE)
    try:
        require(control._line(helper) == "READY", "Recovery lease was not acknowledged")
        observe(control, source, r, result, helper_name)
        if args.preview:
            helper.stdin.close()
            require(helper.wait(timeout=30) != 0, "Preview unexpectedly committed")
            print(json.dumps({"state": "validated-only", "result_sha256": digest(result), "native_state_changed": False}))
            return
        write_immutable(control, base + "/unknown-receipt.json", original_raw)
        helper.stdin.write(b"APPLY\n"); helper.stdin.flush(); helper.stdin.close()
        require(control._line(helper) == "COMMITTED", "Recovery outcome unknown; replay exact request")
        require(helper.wait(timeout=30) == 0, "Recovery helper failed")
    finally:
        if helper.stdin and not helper.stdin.closed:
            helper.stdin.close()
    require(read_raw(control, base + "/terminal.json") == result and read_raw(control, "active", optional=True) is None,
            "Recovery completion not confirmed")
    print(json.dumps({"state": "failed-confirmed", "result_sha256": digest(result), "services_started": False}))


@managed_engine
def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--source-root", required=True)
    mode = parser.add_mutually_exclusive_group(required=True)
    mode.add_argument("--request")
    parser.add_argument("--request-sha256")
    mode.add_argument("--build-publication-request", action="store_true")
    mode.add_argument("--build-interrupted-request", action="store_true")
    mode.add_argument("--build-gate-active-helper-request", action="store_true")
    parser.add_argument("--attempt")
    parser.add_argument("--base-attempt")
    parser.add_argument("--expected-port", type=int)
    parser.add_argument("--expected-network-subnet")
    parser.add_argument("--apply", action="store_true")
    args = parser.parse_args(); args.preview = not args.apply
    if args.build_publication_request:
        require(args.attempt is not None and args.base_attempt is not None
                and not args.apply and args.request_sha256 is None
                and args.expected_port is None and args.expected_network_subnet is None,
                "Request builder requires only source and two attempt pins")
        from docker_dev import _select_source, _compose_identity
        source, layout = _select_source(Path(args.source_root).resolve(strict=True), args.source_root)
        identity = _compose_identity(layout)
        cfg = toolchain_configuration(source, identity)
        control = BuildControl(identity, cfg["services"]["fem-gpu-toolchain"]["build"]["args"]["FULLMAG_CUDA_BASE_IMAGE"])
        print(json.dumps(build_publication_request(control, source, args.attempt, args.base_attempt)))
    elif args.build_interrupted_request:
        require(args.attempt is not None and args.base_attempt is None
                and not args.apply and args.request_sha256 is None
                and args.expected_port is None and args.expected_network_subnet is None,
                "Initial development request builder requires only source and one attempt pin")
        from docker_dev import _select_source, _compose_identity
        source, layout = _select_source(Path(args.source_root).resolve(strict=True), args.source_root)
        identity = _compose_identity(layout)
        cfg = toolchain_configuration(source, identity)
        control = BuildControl(identity, cfg["services"]["fem-gpu-toolchain"]["build"]["args"]["FULLMAG_CUDA_BASE_IMAGE"])
        print(json.dumps(build_interrupted_request(control, source, args.attempt)))
    elif args.build_gate_active_helper_request:
        require(args.attempt is not None and args.base_attempt is None
                and not args.apply and args.request_sha256 is None
                and args.expected_port is not None and args.expected_network_subnet is not None,
                "Active-helper gate request builder requires attempt, expected port, and expected subnet")
        from docker_dev import _select_source, _compose_identity
        source, layout = _select_source(Path(args.source_root).resolve(strict=True), args.source_root)
        identity = _compose_identity(layout)
        cfg = toolchain_configuration(source, identity)
        control = BuildControl(identity, cfg["services"]["fem-gpu-toolchain"]["build"]["args"]["FULLMAG_CUDA_BASE_IMAGE"])
        print(json.dumps(build_gate_active_helper_request(
            control, source, args.attempt, args.expected_port, args.expected_network_subnet)))
    else:
        require(args.request is not None and args.request_sha256 is not None
                and args.attempt is None and args.base_attempt is None
                and args.expected_port is None and args.expected_network_subnet is None,
                "Pinned request and digest required")
        reconcile(args)

if __name__ == "__main__":
    main()
