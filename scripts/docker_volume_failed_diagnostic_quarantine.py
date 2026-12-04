"""Cold quarantine of a stopped failed-diagnostic DEV namespace with an empty store.

No native ownership is recovered, drained, or transferred. Historical control
records, native owner/process receipts, the retained ledger, host admission
certificates, and user data remain untouched; an exclusive locked CAS publishes
a fresh technical namespace and retires only the exact stopped container pair.
"""
from __future__ import annotations

from collections.abc import Mapping
import copy
import hashlib
import json
import os
from pathlib import Path
import re
import shlex
import stat
import subprocess

from docker_build_control import BuildControlError, bounded_capture, canonical, compose_capture, docker_capture
from docker_control_namespace import REGISTRY_PATH, REGISTRY_SCHEMA
from docker_volume_failed_bootstrap_quarantine import (
    OWNER,
    PROCESS,
    _documents,
    _inventory,
    _root,
)
from docker_volume_offline_reconcile import (
    _control_raw,
    _line,
    _read_only_control_args,
    _relative,
    _strict_json,
    _validate_container,
)


SCHEMA = "fullmag.docker-failed-diagnostic-quarantine.v1"
STATE = "failed-diagnostic-quarantined-not-drained"
SCOPE = "stopped-failed-diagnostic-empty-store"
DIAGNOSTIC_ERROR_PREFIX = "Runtime startup failed; diagnostic API retained:"
RESUME_DIAGNOSTIC_ERROR_PREFIX = (
    "Runtime admission failed; services retained: runtime service ownership was not confirmed:"
)
ALLOWED_EMPTY_STORE_BOOTSTRAP_FILES = frozenset({
    "WRITER.lock",
    "WRITER.owner.json",
    "scheduler_pools/docker-all.compute.resources.json",
    "scheduler_pools/docker-all.preparation.preparation-resources.json",
})
HEX = re.compile(r"[0-9a-f]{32}\Z")
SHA = re.compile(r"[0-9a-f]{64}\Z")
CONTAINER_ID = re.compile(r"[0-9a-f]{64}\Z")
IMAGE_ID = re.compile(r"sha256:[0-9a-f]{64}\Z")
# Graceful SIGTERM of the startup-fenced failed-diagnostic backend returns 1 (entrypoint.py).
ALLOWED_STOPPED_EXIT_CODES = frozenset({0, 1, 143, 255})
ALLOWED_EMPTY_STORE_DIRS = frozenset({
    "runtime-services",
    "temp",
    "runs",
    "scheduler_pools",
    "live_command_journals",
    "objects",
    "recovery",
    "manifests",
    "objects/sha256",
    "objects/pins",
})
HISTORICAL_RUNTIME_PINS = (
    OWNER,
    PROCESS,
    "runtime-control/runtime-services/LAUNCH.json",
    "runtime-control/runtime-service/docker-all.json",
    "backend/runtime-provenance.json",
    "development/verified.json",
)
HISTORICAL_LOCKS = (
    "runtime-control/runtime-services/OWNER.lock",
    "runtime-control/runtime-services/LAUNCH.lock",
    "runtime-control/runtime-services/STARTUP-GATE.lock",
)
LEDGER_LOCKS = (
    "ledger/WRITER.lock",
    "ledger/HOST_INVENTORY_OWNER.lock",
)


def require(value, message: str) -> None:
    if not value:
        raise BuildControlError("Failed-diagnostic cold quarantine: " + message)


def digest(raw: bytes) -> str:
    return hashlib.sha256(raw).hexdigest()


def require_plan(expected, plan: Mapping[str, object]) -> None:
    require(
        isinstance(expected, str)
        and SHA.fullmatch(expected) is not None
        and expected == digest(canonical(plan)),
        "reviewed plan SHA-256 differs or is absent",
    )


def assert_no_replay(receipt: Mapping[str, object], request_id: str) -> None:
    retired = set(receipt.get("retired_request_ids") or ())
    old = receipt.get("old_request_id")
    if isinstance(old, str) and old:
        retired.add(old)
    require(request_id not in retired, "a quarantined request cannot be replayed")


def _validate_empty_store_snapshot(snapshot: object) -> dict[str, object]:
    """Require an empty session store: zero runs and only approved empty dirs/bootstrap metadata."""
    require(
        isinstance(snapshot, dict) and set(snapshot) == {"directories", "files"},
        "retained session store snapshot is malformed",
    )
    directories, files = snapshot["directories"], snapshot["files"]
    require(
        isinstance(directories, list)
        and directories == sorted(set(directories))
        and set(directories) <= ALLOWED_EMPTY_STORE_DIRS,
        "retained session store has an unapproved directory",
    )
    require(
        isinstance(files, dict)
        and all(
            isinstance(key, str)
            and key in ALLOWED_EMPTY_STORE_BOOTSTRAP_FILES
            and isinstance(value, str)
            and SHA.fullmatch(value) is not None
            for key, value in files.items()
        ),
        "retained session store is not empty; files or accepted runs exist",
    )
    return {"directories": directories, "files": dict(sorted(files.items()))}


def _inspect_empty_store(root: Path, *, allow_bootstrap_metadata: bool = False) -> dict[str, object]:
    require(
        not root.is_symlink() and root.is_dir() and root.resolve(strict=True) == root,
        "retained session store root is linked or missing",
    )
    directories: set[str] = set()
    files: dict[str, str] = {}
    for parent, dirnames, filenames in os.walk(root, followlinks=False):
        parent_path = Path(parent)
        for name in dirnames:
            child = parent_path / name
            require(
                not child.is_symlink() and child.is_dir(),
                "retained session store contains a linked or non-directory entry",
            )
            rel = child.relative_to(root).as_posix()
            require(
                rel in ALLOWED_EMPTY_STORE_DIRS,
                "retained session store contains an unapproved directory: " + rel,
            )
            directories.add(rel)
        if filenames:
            if not allow_bootstrap_metadata:
                first = (parent_path / sorted(filenames)[0]).relative_to(root).as_posix()
                require(
                    False,
                    "retained session store is not empty; found file: " + first,
                )
            for name in sorted(filenames):
                child = parent_path / name
                require(
                    not child.is_symlink() and child.is_file(),
                    "retained session store contains a linked or non-regular file",
                )
                rel = child.relative_to(root).as_posix()
                require(
                    rel in ALLOWED_EMPTY_STORE_BOOTSTRAP_FILES,
                    "retained session store is not empty; found file: " + rel,
                )
                info = child.stat(follow_symlinks=False)
                require(
                    info.st_nlink == 1 and info.st_size <= 1024 * 1024,
                    "retained session store bootstrap metadata is unbounded or linked: " + rel,
                )
                raw = child.read_bytes()
                if rel == "WRITER.owner.json":
                    owner = _strict_json(raw, "retained store writer owner")
                    require(
                        owner.get("schema") == "fullmag.writer.v1" and owner.get("released") is True,
                        "retained session store writer owner is still active",
                    )
                elif rel.startswith("scheduler_pools/"):
                    pool = _strict_json(raw, "retained scheduler pool metadata")
                    require(
                        pool.get("schema_version")
                        in {"scheduler_resource_pool.v1", "preparation_resource_pool.v1"},
                        "retained scheduler pool metadata is invalid",
                    )
                files[rel] = digest(raw)
    return _validate_empty_store_snapshot({"directories": sorted(directories), "files": files})


def _ledger_binding(compose: Mapping[str, object], control) -> tuple[str, str]:
    backend = compose["services"]["backend"]
    mounts = [m for m in backend.get("volumes", []) if isinstance(m, Mapping) and m.get("target") == "/host-ledger"]
    require(len(mounts) == 1 and mounts[0].get("type") == "volume", "missing exact ledger mount")
    mount = mounts[0]
    volume = compose["volumes"][mount["source"]]["name"]
    subpath = (mount.get("volume") or {}).get("subpath", "")
    expected_subpath = (control.namespace + "/private/ledger") if control.namespace else "private/ledger"
    require(isinstance(volume, str) and volume.startswith("fullmag-"), "foreign ledger volume")
    require(not subpath or subpath == expected_subpath, "foreign private ledger subpath")
    spec = "type=volume,src=" + volume + ",dst=/ledger,readonly,volume-nocopy"
    if subpath:
        spec += ",volume-subpath=" + subpath
    return volume, spec


def _read_ledger_evidence(control, mount: str) -> dict[str, object]:
    """Read and pin the historical ledger and writer owner without mutating them."""
    import base64

    script = (
        "for rel in ledger/HOST_RESOURCE_LEDGER.json ledger/WRITER.owner.json; do "
        "p=\"/ledger/$rel\"; "
        "if [ ! -e \"$p\" ] && [ ! -L \"$p\" ]; then "
        "printf '%s\\t-\\n' \"$rel\"; "
        "else test ! -L \"$p\"; test -f \"$p\"; "
        "test \"$(readlink -f \"$p\")\" = \"$p\"; "
        "test \"$(stat -c %h \"$p\")\" = 1; "
        "test \"$(stat -c %s \"$p\")\" -le 8388608; "
        "printf '%s\\t' \"$rel\"; base64 -w0 -- \"$p\"; printf '\\n'; fi; "
        "done"
    )
    command = _read_only_control_args(control, script)
    index = command.index("--entrypoint")
    command[index:index] = ["--mount", mount]
    result = bounded_capture(command, data=b"", timeout=60)
    require(
        result.returncode == 0,
        "cannot read retained group ledger: " + result.stderr.decode("utf-8", "replace")[-1000:],
    )
    records: dict[str, bytes | None] = {}
    for line in result.stdout.decode("ascii").splitlines():
        rel, payload = line.split("\t", 1)
        records[rel] = None if payload == "-" else base64.b64decode(payload, validate=True)
    ledger_raw = records.get("ledger/HOST_RESOURCE_LEDGER.json")
    writer_raw = records.get("ledger/WRITER.owner.json")
    if ledger_raw is None:
        require(writer_raw is None, "retained ledger is absent while WRITER.owner.json exists")
        return {
            "present": False,
            "ledger_sha256": None,
            "writer_owner_sha256": None,
            "reservation_count": 0,
            "reservation_states": [],
        }
    ledger = _strict_json(ledger_raw, "retained group ledger")
    reservations = ledger.get("reservations")
    require(
        ledger.get("schema_version") == "host_resource_ledger.v4"
        and isinstance(reservations, list)
        and all(isinstance(row, dict) and isinstance(row.get("state"), str) for row in reservations),
        "retained group ledger is not a valid host_resource_ledger.v4 document",
    )
    if writer_raw is not None:
        writer = _strict_json(writer_raw, "retained ledger writer owner")
        require(
            writer.get("schema") == "fullmag.writer.v1" and writer.get("released") is True,
            "retained group ledger writer owner is not released",
        )
    return {
        "present": True,
        "ledger_sha256": digest(ledger_raw),
        "writer_owner_sha256": None if writer_raw is None else digest(writer_raw),
        "reservation_count": len(reservations),
        "reservation_states": [row["state"] for row in reservations],
    }


def _user_data_root(compose: Mapping[str, object], layout: Mapping[str, object], project: str) -> Path:
    backend = compose["services"]["backend"]
    mounts = [
        item for item in backend.get("volumes", [])
        if isinstance(item, Mapping) and item.get("target") == "/user-data"
    ]
    require(
        len(mounts) == 1 and mounts[0].get("type") == "bind"
        and isinstance(mounts[0].get("source"), str) and mounts[0]["source"],
        "retained Compose has no unique /user-data bind mount",
    )
    source = Path(mounts[0]["source"]).resolve(strict=True)
    expected = (Path(layout["storage_root"]) / "user-data" / project).resolve(strict=True)
    require(source == expected and source.is_dir(), "retained /user-data bind differs from selected storage")
    return source


def _single_compose_id(document: Mapping[str, object], service: str) -> str:
    output = compose_capture(document, "ps", "--all", "--quiet", service)
    ids = [line.strip() for line in output.decode("utf-8", "strict").splitlines() if line.strip()]
    require(
        len(ids) == 1 and CONTAINER_ID.fullmatch(ids[0]) is not None,
        "retained Compose does not identify exactly one " + service + " container",
    )
    return ids[0]


def _validate_stopped_diagnostic_container(
    row: Mapping[str, object],
    *,
    container_id: str,
    service: str,
    project: str,
    image_id: str,
) -> None:
    _validate_container(row, container_id=container_id, service=service, project=project, image_id=image_id)
    state = row["State"]
    host = row["HostConfig"]
    require(
        state.get("ExitCode") in ALLOWED_STOPPED_EXIT_CODES
        and row.get("RestartCount") == 0
        and host.get("PidMode") in (None, "")
        and host.get("Privileged") is False,
        "only a non-restarted private-PID stopped container may be quarantined",
    )


def _context(args):
    # Recovery inspection must not call _select_source/_selected_context:
    # those initialize host storage even when no build is requested.
    import fullmag_storage as storage
    from docker_build_control import BuildControl, toolchain_configuration
    from docker_dev import _compose_identity
    from docker_development_inputs import select_checkout

    selected = select_checkout(Path(args.repo_root), args.source_root).resolve(strict=True)
    layout = storage.resolve_layout(selected, "docker-all-gpu")
    identity = _compose_identity(layout)
    configured = toolchain_configuration(selected, identity)
    helper = configured["services"]["fem-gpu-toolchain"]["build"]["args"]["FULLMAG_CUDA_BASE_IMAGE"]
    control = BuildControl(identity, helper)
    retirement = (control.namespace_registry or {}).get("retirement", {})
    if retirement.get("schema") == SCHEMA:
        control.image = retirement["helper_image_id"]
        return selected, layout, identity, control
    require(
        not control.namespace,
        "another namespace is already active; only a root namespace or resuming this exact recovery is eligible",
    )
    toolchain = control.read("toolchain/verified.json")
    require(
        isinstance(toolchain, dict)
        and toolchain.get("schema") == "fullmag.docker-build-operation.v1"
        and toolchain.get("phase") == "toolchain"
        and toolchain.get("state") == "succeeded"
        and IMAGE_ID.fullmatch(toolchain.get("image_id", "")) is not None,
        "no pinned existing Python-capable toolchain image",
    )
    control.image = toolchain["image_id"]
    return selected, layout, identity, control


def _observe_survivors(plan: Mapping[str, object], *, allow_absent: bool) -> dict[str, dict]:
    from docker_volume_fresh_runtime import _ABSENT_CONTAINER, _assert_exact_absence

    survivors: dict[str, dict] = {}
    for service, pin in plan["containers"].items():
        identifier = pin["id"]
        result = docker_capture("inspect", identifier, allow_failure=True)
        if result.returncode:
            text = result.stderr.decode("utf-8", "replace")
            match = _ABSENT_CONTAINER.search(text)
            require(
                allow_absent
                and result.returncode == 1
                and result.stdout.strip() in (b"", b"[]")
                and len([line for line in text.splitlines() if line.strip()]) == 1
                and match is not None
                and match.group(1).lower() == identifier,
                "container absence is not authenticated: " + identifier,
            )
            _assert_exact_absence(identifier, service)
            continue
        rows = json.loads(result.stdout)
        require(len(rows) == 1 and rows[0].get("Id") == identifier, "ambiguous survivor identity")
        row = rows[0]
        require(digest(canonical(row)) == pin["inspect_sha256"], "survivor incarnation/inspection drift")
        _validate_stopped_diagnostic_container(
            row,
            container_id=identifier,
            service=service,
            project=plan["compose_project"],
            image_id=pin["image_id"],
        )
        survivors[service] = row
    return survivors


def _resume_collect(args, control):
    import linux_native_host as host

    plan = control.namespace_registry["retirement"]
    require(
        plan.get("recovery_id") == args.recovery_id
        and plan.get("development_attempt") == args.attempt
        and plan.get("config_sha256") == args.config_sha256,
        "published recovery differs; no new quarantine is admitted",
    )
    require(
        plan.get("controller_sha256") == digest(Path(__file__).read_bytes())
        and plan.get("transaction_sha256") == digest(TRANSACTION.encode()),
        "published recovery controller or transaction code differs",
    )
    engine = docker_capture("info", "--format", "{{.ID}}").stdout.decode("utf-8", "strict").strip()
    require(engine == plan["engine_id"], "published recovery Docker engine differs")
    state = Path(plan["previous_state_root"])
    store = state / "runs/docker-all/session-store"
    require(
        digest(host.read_owned_regular(state / host.CERTIFICATE_NAME)) == plan["host_certificate_sha256"]
        and digest(host.read_owned_regular(state / host.OWNER_NAME)) == plan["host_owner_sha256"],
        "published recovery host certificate drift",
    )
    require(
        _inspect_empty_store(store, allow_bootstrap_metadata=(plan.get("resume_attempt") is not None))
        == plan["retained_store_snapshot"],
        "published recovery store drift",
    )
    raw = _root(control)
    pair = _observe_survivors(plan, allow_absent=True)
    inventory = _inventory(
        raw,
        pair,
        state,
        plan["ledger_volume"],
        allowed_helpers=getattr(args, "_allowed_helpers", ()),
        state_sources=plan["protected_bind_sources"],
    )
    ledger_evidence = _read_ledger_evidence(raw, plan["ledger_mount"])
    require(ledger_evidence == plan["ledger_evidence"], "published recovery ledger drift")
    compose = _strict_json(
        _control_raw(raw, "development/attempts/" + plan["development_attempt"] + "/compose.json"),
        "retained Compose",
    )
    return {
        "plan": plan,
        "plan_sha256": digest(canonical(plan)),
        "control": raw,
        "selected_control": control,
        "compose": compose,
        "pair": pair,
        "store_root": store,
        "state_root": state,
        "inventory": inventory,
        "resume": True,
    }


def collect(args) -> dict[str, object]:
    import fullmag_storage as storage
    import linux_native_host as host
    from docker_compose_identity import validate_source_labels
    from docker_volume_dev import _validate_retained_service

    selected, layout, identity, control = _context(args)
    image_rows = json.loads(docker_capture("image", "inspect", control.image).stdout)
    require(
        len(image_rows) == 1 and IMAGE_ID.fullmatch(image_rows[0].get("Id", "")) is not None,
        "helper image is not locally immutable",
    )
    control.image = image_rows[0]["Id"]
    require(
        HEX.fullmatch(args.recovery_id or "") is not None
        and HEX.fullmatch(args.attempt or "") is not None
        and SHA.fullmatch(args.config_sha256 or "") is not None,
        "recovery-id, attempt, and config-sha256 must be valid lowercase hex digests",
    )
    resume_attempt = getattr(args, "resume_attempt", None)
    if resume_attempt is not None:
        require(
            HEX.fullmatch(resume_attempt) is not None,
            "resume-attempt must be a valid lowercase hex digest",
        )
    retirement = (control.namespace_registry or {}).get("retirement", {})
    if retirement.get("schema") == SCHEMA:
        return _resume_collect(args, control)
    require(not control.namespace, "cannot quarantine an already namespaced group")

    dev = "development/attempts/" + args.attempt
    paths = [
        REGISTRY_PATH,
        "active",
        "activation/unresolved.json",
        "development/current.json",
        dev + "/terminal.json",
        dev + "/compose.json",
        "toolchain/verified.json",
        *HISTORICAL_RUNTIME_PINS,
    ]
    if resume_attempt is not None:
        paths.extend([
            "resume/current.json",
            "resume/attempts/" + resume_attempt + "/terminal.json",
        ])
    documents = _documents(control, paths)
    require(documents[REGISTRY_PATH] is None, "a namespace registry already exists for this group")
    require(documents["active"] is None, "an active operation lease exists; reconcile it first")
    require(documents["activation/unresolved.json"] is None, "an unresolved activation exists")
    require(
        documents["development/current.json"] is not None
        and documents[dev + "/terminal.json"] is not None
        and documents["development/current.json"] == documents[dev + "/terminal.json"],
        "selected failed development attempt is not development/current.json",
    )
    terminal = _strict_json(documents[dev + "/terminal.json"], "failed development terminal")
    compose = _strict_json(documents[dev + "/compose.json"], "retained Compose configuration")
    if resume_attempt is None:
        require(
            terminal.get("schema") == "fullmag.docker-build-operation.v1"
            and terminal.get("phase") == "development"
            and terminal.get("state") == "failed-confirmed"
            and terminal.get("attempt") == args.attempt
            and terminal.get("compose_project") == control.project
            and terminal.get("control_volume") == control.volume
            and terminal.get("config_sha256") == args.config_sha256
            and terminal.get("inputs", {}).get("source_root") == str(selected)
            and isinstance(terminal.get("error"), str)
            and terminal["error"].startswith(DIAGNOSTIC_ERROR_PREFIX),
            "selected development attempt is not a failed-confirmed diagnostic API retention",
        )
        diagnostic_receipt = terminal
        expected_ids = {
            "backend": terminal.get("backend_container"),
            "frontend": terminal.get("frontend_container"),
        }
    else:
        require(
            terminal.get("schema") == "fullmag.docker-build-operation.v1"
            and terminal.get("phase") == "development"
            and terminal.get("state") in {"succeeded", "failed-confirmed"}
            and terminal.get("attempt") == args.attempt
            and terminal.get("compose_project") == control.project
            and terminal.get("control_volume") == control.volume
            and terminal.get("config_sha256") in (None, args.config_sha256)
            and terminal.get("inputs", {}).get("source_root") == str(selected),
            "selected development attempt differs from failed-resume parent",
        )
        resume_rel = "resume/attempts/" + resume_attempt + "/terminal.json"
        require(documents[resume_rel] is not None, "failed resume terminal.json is missing")
        diagnostic_receipt = _strict_json(documents[resume_rel], "failed resume terminal")
        require(
            diagnostic_receipt.get("schema") == "fullmag.docker-build-operation.v1"
            and diagnostic_receipt.get("phase") == "resume"
            and diagnostic_receipt.get("state") == "failed-confirmed"
            and diagnostic_receipt.get("attempt") == resume_attempt
            and diagnostic_receipt.get("inputs", {}).get("attempt") == args.attempt
            and diagnostic_receipt.get("inputs", {}).get("source_root") == str(selected)
            and diagnostic_receipt.get("config_sha256") == args.config_sha256
            and diagnostic_receipt.get("compose_project") == control.project
            and diagnostic_receipt.get("control_volume") == control.volume
            and diagnostic_receipt.get("state_root") == terminal.get("state_root")
            and isinstance(diagnostic_receipt.get("error"), str)
            and diagnostic_receipt["error"].startswith(RESUME_DIAGNOSTIC_ERROR_PREFIX),
            "selected resume attempt is not a failed-confirmed runtime-admission diagnostic retention",
        )
        expected_ids = {
            "backend": diagnostic_receipt.get("backend_container"),
            "frontend": diagnostic_receipt.get("frontend_container"),
        }
        for service in ("backend", "frontend"):
            recorded = terminal.get(service + "_container")
            if recorded is not None:
                require(recorded == expected_ids[service], "parent development container differs: " + service)
    require(
        compose.get("name") == control.project
        and isinstance(compose.get("services"), Mapping)
        and set(compose["services"]) == {"backend", "frontend"}
        and digest(canonical(compose)) == args.config_sha256,
        "retained Compose project, services, or config SHA-256 differs",
    )

    require(
        all(isinstance(value, str) and CONTAINER_ID.fullmatch(value) is not None for value in expected_ids.values())
        and expected_ids["backend"] != expected_ids["frontend"],
        "failed development terminal does not pin two distinct container IDs",
    )
    if resume_attempt is not None:
        stop_rel = "verification/stop-failed-resume-diagnostic-" + expected_ids["backend"] + ".json"
        stop_docs = _documents(control, [stop_rel])
        require(stop_docs[stop_rel] is not None, "failed-resume diagnostic stop journal is missing")
        stop_doc = _strict_json(stop_docs[stop_rel], "failed-resume diagnostic stop journal")
        require(
            stop_doc.get("state") == "stopped-confirmed"
            and stop_doc.get("backend_container_id") == expected_ids["backend"]
            and stop_doc.get("frontend_container_id") == expected_ids["frontend"]
            and stop_doc.get("attempt") == args.attempt
            and stop_doc.get("resume_attempt") == resume_attempt
            and stop_doc.get("compose_project") == control.project
            and stop_doc.get("stopped_backend") is True
            and stop_doc.get("stopped_frontend") is True
            and stop_doc.get("native_owner_drained") is False,
            "failed-resume diagnostic stop journal does not prove stopped containers",
        )
        documents.update(stop_docs)
    actual_ids = {service: _single_compose_id(compose, service) for service in ("backend", "frontend")}
    require(actual_ids == expected_ids, "Compose container IDs differ from failed development terminal")
    rows = json.loads(docker_capture("inspect", *actual_ids.values()).stdout)
    by_id = {row.get("Id"): row for row in rows if isinstance(row, dict)}
    require(set(by_id) == set(actual_ids.values()), "retained container inspection is incomplete")
    pair = {service: by_id[identifier] for service, identifier in actual_ids.items()}
    for service, row in pair.items():
        image_ref = compose["services"][service].get("image")
        require(isinstance(image_ref, str) and bool(image_ref), "missing Compose image for " + service)
        img_rows = json.loads(docker_capture("image", "inspect", image_ref).stdout)
        require(
            len(img_rows) == 1
            and IMAGE_ID.fullmatch(img_rows[0].get("Id", "")) is not None
            and isinstance(img_rows[0].get("Config"), Mapping),
            "retained image inspection is incomplete for " + service,
        )
        image_id = img_rows[0]["Id"]
        _validate_stopped_diagnostic_container(
            row,
            container_id=actual_ids[service],
            service=service,
            project=control.project,
            image_id=image_id,
        )
        validate_source_labels(row, identity)
        _validate_retained_service(
            compose,
            row,
            service,
            img_rows[0]["Config"],
            expected_started_at=diagnostic_receipt.get("backend_started_at") if service == "backend" else None,
            allow_legacy_frontend=True,
        )
    backend_image = diagnostic_receipt.get("inputs", {}).get("image_id")
    require(
        pair["backend"]["Image"] == backend_image
        and pair["backend"]["State"]["StartedAt"] == diagnostic_receipt.get("backend_started_at"),
        "backend incarnation differs from failed development receipt",
    )

    state = storage.validate_path(Path(terminal["state_root"]), layout["runtime_root"], "retained state root")
    require(
        state.resolve(strict=True) == state
        and state.parent == Path(layout["runtime_root"]) / "docker-volume-dev",
        "retained state root is outside managed docker-volume-dev storage",
    )
    store = state / "runs/docker-all/session-store"
    store_snapshot = _inspect_empty_store(store, allow_bootstrap_metadata=(resume_attempt is not None))

    engine = docker_capture("info", "--format", "{{.ID}}").stdout.decode("utf-8", "strict").strip()
    require(bool(engine), "Docker engine identity is unavailable")
    certificate_raw = host.read_owned_regular(state / host.CERTIFICATE_NAME)
    host_owner_raw = host.read_owned_regular(state / host.OWNER_NAME)
    certificate = _strict_json(certificate_raw, "host admission certificate")
    native = host.local_volume(state)
    require(
        certificate.get("schema") == host.HOST_SCHEMA
        and certificate.get("storage_profile") == host.PROFILE
        and certificate.get("role") == "session"
        and certificate.get("owner_scope") == "docker-linux"
        and certificate.get("engine_id") == engine
        and certificate.get("image_id") == backend_image
        and certificate.get("host_inode") == state.stat().st_ino
        and certificate.get("host_filesystem") == native.get("host_filesystem")
        and certificate.get("host_platform") == native.get("host_platform")
        and type(certificate.get("host_device")) is int
        and type(native.get("host_device")) is int,
        "retained host certificate ownership, inode, filesystem, image, or engine differs",
    )

    ledger_volume, ledger_mount = _ledger_binding(compose, control)
    ledger_subpath = ledger_mount.split(",volume-subpath=", 1)[1] if ",volume-subpath=" in ledger_mount else ""
    ledger_evidence = _read_ledger_evidence(control, ledger_mount)
    user_data = _user_data_root(compose, layout, control.project)
    protected_bind_sources = sorted({
        str(state),
        str(user_data),
        *[
            mount["Source"]
            for row in pair.values()
            for mount in [*row.get("Mounts", []), *row.get("HostConfig", {}).get("Mounts", [])]
            if mount.get("Type") == "bind"
            and mount.get("Source")
            and mount.get("Destination", mount.get("Target"))
            in {"/state", "/user-data", "/opt/fullmag/source", "/opt/fullmag/script-output"}
        ],
    })
    inventory = _inventory(
        control,
        pair,
        state,
        ledger_volume,
        allowed_helpers=getattr(args, "_allowed_helpers", ()),
        state_sources=protected_bind_sources,
    )

    pins = {path: None if value is None else digest(value) for path, value in documents.items()}
    plan = {
        "schema": SCHEMA,
        "state": STATE,
        "scope": SCOPE,
        "controller_sha256": digest(Path(__file__).read_bytes()),
        "transaction_sha256": digest(TRANSACTION.encode()),
        "helper_image_id": control.image,
        "recovery_id": args.recovery_id,
        "namespace": "namespaces/" + args.recovery_id,
        "previous_namespace": "",
        "compose_project": control.project,
        "control_volume": control.volume,
        "source_project_id": identity["project_id"],
        "source_worktree_id": identity["worktree_id"],
        "source_root": str(selected),
        "user_data_root": str(user_data),
        "development_attempt": args.attempt,
        "config_sha256": args.config_sha256,
        "previous_state_root": str(state),
        "protected_bind_sources": protected_bind_sources,
        "retained_store_snapshot": store_snapshot,
        "containers": {
            service: {
                "id": row["Id"],
                "image_id": row["Image"],
                "started_at": row["State"]["StartedAt"],
                "finished_at": row["State"]["FinishedAt"],
                "exit_code": row["State"]["ExitCode"],
                "inspect_sha256": digest(canonical(row)),
            }
            for service, row in pair.items()
        },
        "host_certificate_sha256": digest(certificate_raw),
        "host_owner_sha256": digest(host_owner_raw),
        "host_inode": state.stat().st_ino,
        "host_filesystem": native["host_filesystem"],
        "retained_host_device": certificate["host_device"],
        "observed_host_device": native["host_device"],
        "engine_id": engine,
        "ledger_volume": ledger_volume,
        "ledger_mount": ledger_mount,
        "ledger_subpath": ledger_subpath,
        "ledger_evidence": ledger_evidence,
        "control_pins": pins,
        "native_owner_drained": False,
        "data_preserved": True,
        "allow_old_request_replay": False,
        "allow_new_requests": True,
        "old_request_id": None,
        "retired_request_ids": [],
    }
    if resume_attempt is not None:
        plan["resume_attempt"] = resume_attempt
    return {
        "plan": plan,
        "plan_sha256": digest(canonical(plan)),
        "control": control,
        "compose": compose,
        "pair": pair,
        "store_root": store,
        "state_root": state,
        "inventory": inventory,
        "resume": False,
    }


TRANSACTION = r'''
import fcntl, hashlib, json, os, pathlib, stat, sys
P = pathlib.Path
root = P('/control')
store = P('/store')
ledger = P('/ledger')
request = json.loads(sys.stdin.buffer.readline(8 * 1024 * 1024 + 1))
p = request.get('plan', request)
resume = bool(request.get('resume', False))
fds = []

def read(path):
    if path.resolve() != path:
        raise RuntimeError('noncanonical record: ' + str(path))
    s = path.lstat()
    if not stat.S_ISREG(s.st_mode) or s.st_nlink != 1 or s.st_size > 8388608:
        raise RuntimeError('unsafe record: ' + str(path))
    return path.read_bytes()

def sha(path):
    return hashlib.sha256(read(path)).hexdigest()

def lock(path, *, required=False):
    if not os.path.lexists(path):
        if required:
            raise RuntimeError('missing required lock: ' + str(path))
        return
    if path.resolve() != path or not stat.S_ISREG(path.lstat().st_mode):
        raise RuntimeError('unsafe existing lock: ' + str(path))
    fd = os.open(path, os.O_RDONLY | os.O_NOFOLLOW | os.O_NONBLOCK)
    try:
        fcntl.flock(fd, fcntl.LOCK_EX | fcntl.LOCK_NB)
    except BaseException:
        os.close(fd)
        raise
    if (os.fstat(fd).st_dev, os.fstat(fd).st_ino) != (path.stat().st_dev, path.stat().st_ino):
        os.close(fd)
        raise RuntimeError('lock inode changed: ' + str(path))
    fds.append((fd, path))

lock(root / 'operation.lock', required=True)
for rel in ('runtime-control/runtime-services/OWNER.lock',
            'runtime-control/runtime-services/LAUNCH.lock',
            'runtime-control/runtime-services/STARTUP-GATE.lock'):
    lock(root / rel, required=False)
for rel in ('ledger/WRITER.lock', 'ledger/HOST_INVENTORY_OWNER.lock'):
    lock(ledger / rel, required=False)
lock(store / 'WRITER.lock', required=False)

def verify_store():
    if store.is_symlink() or not store.is_dir() or store.resolve() != store:
        raise RuntimeError('unsafe retained store root')
    dirs = []
    expected_files = p['retained_store_snapshot']['files']
    observed_files = {}
    for parent, dirnames, filenames in os.walk(store, followlinks=False):
        for name in dirnames:
            child = P(parent) / name
            if child.is_symlink() or not child.is_dir():
                raise RuntimeError('linked store directory')
            dirs.append(child.relative_to(store).as_posix())
        for name in filenames:
            if not expected_files:
                raise RuntimeError('retained store is no longer empty')
            child = P(parent) / name
            if child.is_symlink() or not child.is_file():
                raise RuntimeError('unsafe retained store metadata entry')
            rel = child.relative_to(store).as_posix()
            if rel not in expected_files:
                raise RuntimeError('retained store contains unexpected file: ' + rel)
            raw_bytes = read(child)
            observed_files[rel] = hashlib.sha256(raw_bytes).hexdigest()
            if rel == 'WRITER.owner.json' and json.loads(raw_bytes).get('released') is not True:
                raise RuntimeError('retained store writer is active')
    if sorted(dirs) != p['retained_store_snapshot']['directories']:
        raise RuntimeError('retained store directories changed')
    if observed_files != expected_files:
        raise RuntimeError('retained store metadata drift')

def verify_ledger():
    ev = p['ledger_evidence']
    ledger_file = ledger / 'ledger/HOST_RESOURCE_LEDGER.json'
    writer_file = ledger / 'ledger/WRITER.owner.json'
    if not ev['present']:
        if os.path.lexists(ledger_file) or os.path.lexists(writer_file):
            raise RuntimeError('retained ledger appeared')
        return
    if sha(ledger_file) != ev['ledger_sha256']:
        raise RuntimeError('retained ledger digest drift')
    if ev['writer_owner_sha256'] is None:
        if os.path.lexists(writer_file):
            raise RuntimeError('retained ledger writer appeared')
    else:
        if sha(writer_file) != ev['writer_owner_sha256']:
            raise RuntimeError('retained ledger writer digest drift')
        if json.loads(read(writer_file)).get('released') is not True:
            raise RuntimeError('retained ledger writer is active')

def verify():
    for relative, expected in p['control_pins'].items():
        path = root / relative
        if resume and relative == 'namespaces/current.json':
            if sha(path) != request['registry_sha256']:
                raise RuntimeError('published registry CAS drift')
            continue
        if expected is None:
            if os.path.lexists(path):
                raise RuntimeError('absent control pin appeared: ' + relative)
        elif sha(path) != expected:
            raise RuntimeError('control pin drift: ' + relative)
    for fd, path in fds:
        if (os.fstat(fd).st_dev, os.fstat(fd).st_ino) != (path.stat().st_dev, path.stat().st_ino):
            raise RuntimeError('lock inode drift: ' + str(path))
    verify_store()
    verify_ledger()

verify()
if resume:
    archive = root / 'namespace-recovery' / p['recovery_id']
    receipt = (json.dumps(p, sort_keys=True, separators=(',', ':'), ensure_ascii=False) + '\n').encode()
    if read(archive / 'terminal.json') != receipt:
        raise RuntimeError('published immutable receipt drift')
    registry = json.loads(read(root / 'namespaces/current.json'))
    if registry.get('namespace') != p['namespace'] or registry.get('receipt_sha256') != hashlib.sha256(receipt).hexdigest():
        raise RuntimeError('not the exact published recovery')
    if not os.path.samefile(root / 'operation.lock', root / p['namespace'] / 'operation.lock'):
        raise RuntimeError('published namespace lock differs')

print('LOCKED', flush=True)
command = sys.stdin.buffer.readline(32)
if command == b'ABORT\n':
    sys.exit(0)
if command != b'PUBLISH\n':
    raise RuntimeError('missing explicit publish')
verify()

def directory(path):
    if os.path.lexists(path):
        if path.is_symlink() or not path.is_dir() or path.resolve() != path:
            raise RuntimeError('unsafe destination directory: ' + str(path))
    else:
        path.mkdir(mode=0o750)

def immutable(path, data):
    if os.path.lexists(path):
        if read(path) != data:
            raise RuntimeError('immutable destination differs: ' + str(path))
        return
    fd = os.open(path, os.O_WRONLY | os.O_CREAT | os.O_EXCL | os.O_NOFOLLOW, 0o640)
    with os.fdopen(fd, 'wb') as out:
        out.write(data)
        out.flush()
        os.fsync(out.fileno())
    dfd = os.open(path.parent, os.O_RDONLY | os.O_DIRECTORY)
    os.fsync(dfd)
    os.close(dfd)

archive = root / 'namespace-recovery' / p['recovery_id']
if not resume:
    namespace = root / p['namespace']
    if os.path.lexists(namespace):
        raise RuntimeError('destination namespace already exists')
    directory(root / 'namespace-recovery')
    directory(archive)
    directory(root / 'namespaces')
    directory(namespace)
    os.link(root / 'operation.lock', namespace / 'operation.lock')
    receipt = (json.dumps(p, sort_keys=True, separators=(',', ':'), ensure_ascii=False) + '\n').encode()
    immutable(archive / 'terminal.json', receipt)
    immutable(namespace / 'namespace.json', receipt)
    registry = {
        'schema': 'fullmag.docker-control-namespace-registry.v1',
        'recovery_id': p['recovery_id'],
        'namespace': p['namespace'],
        'receipt_path': 'namespace-recovery/' + p['recovery_id'] + '/terminal.json',
        'receipt_sha256': hashlib.sha256(receipt).hexdigest(),
        'compose_project': p['compose_project'],
        'control_volume': p['control_volume'],
        'source_project_id': p['source_project_id'],
        'source_worktree_id': p['source_worktree_id'],
    }
    verify()
    registry_bytes = json.dumps(registry, sort_keys=True, separators=(',', ':')).encode()
    if os.path.lexists(root / 'namespaces/current.json'):
        raise RuntimeError('namespaces/current.json appeared before publish')
    immutable(root / 'namespaces/current.json', registry_bytes)

print('PUBLISHED', flush=True)
if sys.stdin.buffer.readline(32) != b'RELEASE\n':
    raise RuntimeError('publication retained; removal outcome unknown')
removed = {
    'schema': 'fullmag.cold-quarantine-container-retirement.v1',
    'state': 'removed-confirmed',
    'container_ids': {k: v['id'] for k, v in p['containers'].items()},
    'native_owner_drained': False,
    'data_preserved': True,
}
immutable(archive / 'removed-containers.json',
          (json.dumps(removed, sort_keys=True, separators=(',', ':')) + '\n').encode())
print('RELEASED', flush=True)
'''


def _authenticate_helper(control, name: str, script: str, store: Path, ledger_mount: str) -> str:
    rows = json.loads(docker_capture("inspect", name).stdout)
    require(len(rows) == 1, "ambiguous transaction helper")
    row = rows[0]
    config, host = row["Config"], row["HostConfig"]
    require(
        row["Name"] == "/" + name
        and row["Image"] == control.image
        and config.get("User") == "65532:65532"
        and config.get("Entrypoint") == ["/bin/bash"]
        and config.get("Cmd") == ["-euo", "pipefail", "-c", script]
        and row["State"]["Running"] is True
        and host.get("NetworkMode") == "none"
        and host.get("ReadonlyRootfs") is True
        and host.get("Privileged") is False
        and "ALL" in host.get("CapDrop", [])
        and not host.get("CapAdd"),
        "helper identity/isolation differs",
    )
    mounts = host.get("Mounts", [])
    actual_mounts = row.get("Mounts", [])
    ledger_volume = ledger_mount.split("src=", 1)[1].split(",", 1)[0]
    expected = {
        "/control": ("volume", control.volume, False),
        "/store": ("bind", str(store), True),
        "/ledger": ("volume", ledger_volume, True),
    }
    require(len(mounts) == 3 and len(actual_mounts) == 3, "helper mount set differs")
    for target, (kind, source, readonly) in expected.items():
        found = [m for m in mounts if m.get("Target") == target]
        actual = [m for m in actual_mounts if m.get("Destination") == target]
        require(len(found) == 1 and len(actual) == 1, "helper missing mount at " + target)
        host_mount, runtime_mount = found[0], actual[0]
        source_matches = host_mount.get("Source") == source
        if target == "/store" and not source_matches:
            from docker_isolated_sqlite_fence import _require_posix_bind_source
            from docker_linux_host_readmission import _WSL_ALIAS_PREFIXES

            alias = host_mount.get("Source")
            _require_posix_bind_source(alias)
            source_matches = (
                isinstance(alias, str)
                and alias.startswith(_WSL_ALIAS_PREFIXES)
                and runtime_mount.get("Source") == alias
            )
        require(
            host_mount.get("Type") == kind
            and source_matches
            and bool(host_mount.get("ReadOnly", False)) == readonly
            and runtime_mount.get("Type") == kind
            and runtime_mount.get("RW") is (not readonly),
            "helper mount identity differs at " + target,
        )
        if kind == "volume":
            require(runtime_mount.get("Name") == source, "helper runtime volume differs at " + target)
    root_mount = [m for m in mounts if m.get("Target") == "/control"][0]
    root_options = root_mount.get("VolumeOptions") or {}
    require(
        root_options.get("NoCopy") is True and root_options.get("Subpath") in (None, ""),
        "helper /control must mount raw root without a namespace subpath",
    )
    ledger = [m for m in mounts if m.get("Target") == "/ledger"][0]
    expected_subpath = ledger_mount.split(",volume-subpath=", 1)[1] if ",volume-subpath=" in ledger_mount else ""
    require(
        (ledger.get("VolumeOptions") or {}).get("NoCopy") is True
        and (ledger.get("VolumeOptions") or {}).get("Subpath", "") == expected_subpath,
        "helper ledger options differ",
    )
    return row["Id"]


def _project_sqlite_helpers(control, before: list[str]) -> list[str]:
    """Identify only this project's active SQLite OFD owner fence helper."""
    from docker_isolated_sqlite_fence import _owner_script

    raw_ids = docker_capture(
        "ps", "-aq", "--no-trunc",
        "--filter", "label=com.docker.compose.project=" + control.project,
    ).stdout.decode("utf-8", "strict").splitlines()
    new_ids = sorted(set(value.strip() for value in raw_ids if value.strip()) - set(before))
    if not new_ids:
        return []
    rows = json.loads(docker_capture("inspect", *new_ids).stdout)
    expected = control._namespace_guard(_owner_script())
    active_ids = []
    for row in rows:
        require(
            re.fullmatch(r"/fullmag-sqlite-fence-[0-9a-f]{32}", row.get("Name", "")) is not None,
            "unexpected project container appeared during SQLite fencing: " + str(row.get("Name")),
        )
        if row.get("State", {}).get("Running") is True:
            require(
                row.get("Config", {}).get("Cmd") == ["-euo", "pipefail", "-c", expected],
                "foreign running SQLite fence helper appeared",
            )
            active_ids.append(row["Id"])
        else:
            # A finished read-only probe helper may briefly linger during Docker --rm cleanup.
            active_ids.append(row["Id"])
    require(len(active_ids) <= 2, "unexpected number of SQLite fence helpers for this project")
    return active_ids


def run(args) -> dict[str, object]:
    from contextlib import nullcontext
    from docker_isolated_sqlite_fence import hold_managed_workspace_database

    context = collect(args)
    plan = context["plan"]
    control = context["control"]
    if args.apply:
        require_plan(args.expected_plan_sha256, plan)
    else:
        require(args.expected_plan_sha256 is None, "plan confirmation requires --apply")

    raw = _root(control)
    name = "fullmag-failed-diag-quarantine-" + args.recovery_id
    script = "python3 -u -c " + shlex.quote(TRANSACTION)
    command = raw.helper_args(script, name=name)
    index = command.index("--entrypoint")
    command[index:index] = [
        "--mount", "type=bind,src=" + str(context["store_root"]) + ",dst=/store,readonly",
        "--mount", plan["ledger_mount"],
    ]
    registry_sha = (
        context["selected_control"].namespace_registry_sha256
        if context.get("resume")
        else None
    )
    process = None
    try:
        process = subprocess.Popen(
            command,
            stdin=subprocess.PIPE,
            stdout=subprocess.PIPE,
            stderr=subprocess.PIPE,
        )
        process.stdin.write(
            canonical({"plan": plan, "resume": bool(context.get("resume")), "registry_sha256": registry_sha})
            + b"\n"
        )
        process.stdin.flush()
        status = _line(process, timeout=60)
        if status != "LOCKED":
            stderr = process.stderr.read().decode("utf-8", "replace") if process.poll() is not None else ""
            require(False, f"transaction helper did not lock (got {status!r}): {stderr[-1000:]}")
        helper_id = _authenticate_helper(raw, name, script, context["store_root"], plan["ledger_mount"])
        before = docker_capture(
            "ps", "-aq", "--no-trunc",
            "--filter", "label=com.docker.compose.project=" + raw.project,
        ).stdout.decode("utf-8", "strict").splitlines()
        backend_row = context["pair"].get("backend")
        fence_ctx = (
            hold_managed_workspace_database(raw, backend_row, Path(plan["user_data_root"]))
            if backend_row is not None
            else nullcontext(None)
        )
        with fence_ctx as fence:
            sqlite_ids = _project_sqlite_helpers(raw, before) if fence is not None else []
            if fence is not None:
                fence.verify()
            args._allowed_helpers = [helper_id, *sqlite_ids]
            again = collect(args)
            require(again["plan"] == plan, "namespace, store, ledger, container, or engine drift under locks")
            if fence is not None:
                fence.verify()
            if not args.apply:
                process.stdin.write(b"ABORT\n")
                process.stdin.flush()
                require(process.wait(timeout=30) == 0, "preview lock release failed")
                return {
                    "state": "preview-no-mutation",
                    "plan": plan,
                    "plan_sha256": context["plan_sha256"],
                }
            process.stdin.write(b"PUBLISH\n")
            process.stdin.flush()
            require(
                _line(process, timeout=60) == "PUBLISHED",
                "registry publication outcome unknown; resources retained",
            )
            survivors = _observe_survivors(plan, allow_absent=True)
            _inventory(
                raw,
                survivors,
                context["state_root"],
                plan["ledger_volume"],
                allowed_helpers=[helper_id, *sqlite_ids],
                state_sources=plan["protected_bind_sources"],
            )
            if fence is not None:
                fence.verify()
            surviving_ids = [row["Id"] for row in survivors.values()]
            if surviving_ids:
                docker_capture("rm", *surviving_ids)
            require(not _observe_survivors(plan, allow_absent=True), "exact container removal not confirmed")
            process.stdin.write(b"RELEASE\n")
            process.stdin.flush()
            require(
                _line(process, timeout=30) == "RELEASED" and process.wait(timeout=30) == 0,
                "transaction release outcome unknown",
            )
        return {
            "state": STATE,
            "namespace": plan["namespace"],
            "native_owner_drained": False,
            "data_preserved": True,
            "removed_container_ids": [row["id"] for row in plan["containers"].values()],
            "plan_sha256": context["plan_sha256"],
        }
    finally:
        if process is not None and process.poll() is None:
            process.stdin.close()
            try:
                process.wait(timeout=30)
            except subprocess.TimeoutExpired as error:
                raise BuildControlError(
                    "Failed-diagnostic quarantine helper is still active; retain resources and inspect " + name
                ) from error
        if process is not None and process.poll() is not None:
            for stream in (process.stdin, process.stdout, process.stderr):
                if stream is not None:
                    stream.close()


def resolve_failed_diagnostic_namespace(control, registry, registry_raw: bytes, receipt: Mapping[str, object]) -> None:
    """Authenticate immutable failed-diagnostic quarantine evidence for fresh requests."""
    require(
        isinstance(receipt, Mapping)
        and receipt.get("schema") == SCHEMA
        and receipt.get("state") == STATE
        and receipt.get("scope") == SCOPE
        and receipt.get("namespace") == registry["namespace"]
        and receipt.get("previous_namespace") == ""
        and receipt.get("compose_project") == control.project
        and receipt.get("control_volume") == control.volume
        and receipt.get("source_project_id") == control.identity["project_id"]
        and receipt.get("source_worktree_id") == control.identity["worktree_id"]
        and receipt.get("native_owner_drained") is False
        and receipt.get("data_preserved") is True
        and receipt.get("allow_old_request_replay") is False
        and receipt.get("allow_new_requests") is True,
        "invalid failed-diagnostic quarantine authorization",
    )
    token = registry.get("recovery_id", "")
    attempt = receipt.get("development_attempt", "")
    require(
        isinstance(token, str)
        and HEX.fullmatch(token) is not None
        and registry["namespace"] == "namespaces/" + token
        and receipt.get("recovery_id") == token
        and isinstance(attempt, str)
        and HEX.fullmatch(attempt) is not None
        and SHA.fullmatch(receipt.get("config_sha256", "")) is not None
        and IMAGE_ID.fullmatch(receipt.get("helper_image_id", "")) is not None
        and isinstance(receipt.get("retired_request_ids"), list)
        and len(receipt["retired_request_ids"]) <= 512
        and all(isinstance(value, str) and value for value in receipt["retired_request_ids"]),
        "invalid failed-diagnostic quarantine tokens or pins",
    )
    _validate_empty_store_snapshot(receipt.get("retained_store_snapshot"))
    pins = receipt.get("control_pins")
    require(isinstance(pins, dict) and 1 <= len(pins) <= 128, "unbounded quarantine pins")
    require(
        all(
            _relative(path) == path and (sha is None or (isinstance(sha, str) and SHA.fullmatch(sha) is not None))
            for path, sha in pins.items()
        ),
        "malformed quarantine control pins",
    )
    required = {
        REGISTRY_PATH,
        "active",
        "activation/unresolved.json",
        "development/current.json",
        f"development/attempts/{attempt}/terminal.json",
        f"development/attempts/{attempt}/compose.json",
    }
    require(required <= set(pins), "incomplete quarantine root control closure")
    require(
        pins[REGISTRY_PATH] is None and pins["active"] is None and pins["activation/unresolved.json"] is None,
        "root predecessor had an active lease or prior registry",
    )
    expected = dict(pins)
    expected.pop(REGISTRY_PATH, None)
    observed = _documents(control, expected)
    require(
        all(
            (observed[path] is None if sha is None else observed[path] is not None and digest(observed[path]) == sha)
            for path, sha in expected.items()
        ),
        "preserved root failed-diagnostic evidence changed",
    )
    require(_control_raw(control, REGISTRY_PATH) == registry_raw, "registry changed during namespace resolution")
    control.namespace = registry["namespace"]
    control.namespace_registry = {**registry, "retirement": dict(receipt)}
    control.namespace_registry_sha256 = digest(registry_raw)
