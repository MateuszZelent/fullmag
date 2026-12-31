"""Resume the host observation of one Linux GUI development build, without replay."""
from __future__ import annotations

import copy
import json
import os
from pathlib import Path
import subprocess
import time
import uuid

import docker_backend_volume_cache as cache_adapter
from docker_build_control import BuildControl, canonical, docker_capture, toolchain_configuration
from docker_dev_host import require_host, validate_compose_binds
from docker_engine_inventory import current_engine, managed_engine
import docker_volume_dev as dev
from docker_volume_reconcile import (SHA, TOKEN, claim_script, digest, fingerprint,
                                     require, validate_original_owner, write_immutable)
import fullmag_storage as storage

SCHEMA = "fullmag.docker-development-observe-pending.v1"


def check_pending(control, args, selected, receipt, document, log):
    binding = current_engine()
    if binding is not None and (binding.engine == "podman" or "engine_binding" in receipt):
        require(receipt.get("engine_binding") == binding.to_record(),
                "The pending development engine binding has changed")
    require(log == b"READY\nLOGGED\n", "Original launcher has not closed its logging channel")
    require(receipt.get("schema") == "fullmag.docker-build-operation.v1"
            and receipt.get("phase") == "development"
            and receipt.get("state") == "starting-services"
            and receipt.get("ui_mode") == "gui" and receipt.get("compose_preflight") == "PASS"
            and receipt.get("attempt") == args.attempt
            and receipt.get("helper_container") == "fullmag-control-" + args.attempt
            and receipt.get("control_volume") == control.volume
            and receipt.get("compose_project") == document.get("name") == control.project
            and receipt.get("ledger_profile") == "group-ledger-v1"
            and receipt.get("inputs", {}).get("source_root") == str(selected)
            and all(SHA.fullmatch(receipt.get(name + "_container", ""))
                    and receipt.get(name + "_started_at") for name in ("backend", "frontend")),
            "Only the exact interrupted GUI service start can be observed")
    services = document["services"]
    ports = services["frontend"].get("ports", [])
    require(set(services) == {"backend", "frontend"} and len(ports) == 1
            and str(ports[0].get("published")) == str(args.port)
            and ports[0].get("host_ip") == "127.0.0.1"
            and receipt["inputs"].get("image_id") == services["backend"]["image"]
            and services["backend"]["environment"].get("FULLMAG_STARTUP_ENABLED") != "1"
            and not any(k in receipt for k in ("unclaimed_cancellation", "post_build_start",
                                               "accepted_reattach", "terminal_observation", "reconciliation")),
            "Start has a different port, image or a separate activation/recovery obligation")


def finish_verified(finish, receipt, claim):
    require(claim.poll() is None, "Observation lease disappeared before admission")
    finish()
    require(receipt.get("state") == "succeeded" and claim.poll() is None,
            "Completion gates or observation lease unconfirmed")


def _owner_control(control, development_image):
    """Match the original launch image independently of the observer."""
    owner = copy.copy(control)
    # Mirror docker_volume_dev.start: only an archived ledger generation
    # requires the Python-capable lease helper at first admission.
    generation = control.read("group-ledger-generation.json", optional=True)
    if generation is not None:
        from docker_volume_fresh_runtime import pinned_group_archive
        pinned_group_archive(control, generation)
        owner.image = development_image
    return owner


def _services(control, args, receipt, document, cache):
    control._inspect_operation_helper({"receipt": receipt}, expected_id=args.helper_container_id)
    ids = {s: receipt[s + "_container"] for s in ("backend", "frontend")}
    actual = {}
    for service, identifier in ids.items():
        row, = json.loads(dev.docker_text("inspect", identifier))
        image = document["services"][service]["image"]
        require(row["Id"] == identifier and row["Image"] == image and row["State"]["Running"],
                "Original service is no longer running")
        config = json.loads(dev.docker_text("image", "inspect", image))[0]["Config"]
        dev._validate_retained_service(document, row, service, config,
                                       expected_started_at=receipt[service + "_started_at"])
        actual[service] = row
    dev._assert_private_restart_network(actual, ids, control.project)
    cache_adapter.validate_container(actual["backend"], cache)
    return {key: fingerprint(row) for key, row in actual.items()}


@managed_engine
def observe(args):
    from docker_dev import _select_source, _compose_identity

    require_host()
    require(os.name == "posix" and TOKEN.fullmatch(args.attempt)
            and all(SHA.fullmatch(value) for value in (args.receipt_sha256, args.config_sha256,
                                                       args.helper_container_id)), "Invalid Linux observation pins")
    selected, layout = _select_source(args.repo_root, args.source_root, admit_linux_mounts=True)
    identity = _compose_identity(layout)
    cfg = toolchain_configuration(selected, identity)
    control = BuildControl(identity, cfg["services"]["fem-gpu-toolchain"]["build"]["args"]["FULLMAG_CUDA_BASE_IMAGE"])
    control.prepare()
    require(not control.namespace, "Namespaced recovery needs its own registry admission")
    root = "development/attempts/" + args.attempt
    raw = control.read_bytes(root + "/receipt.json")
    document = control.read(root + "/compose.json")
    require(digest(raw) == args.receipt_sha256 and digest(canonical(document)) == args.config_sha256,
            "Receipt or Compose pins changed")
    receipt = json.loads(raw)
    helper = control.read("image-dev/verified.json")
    require(helper["state"] == "succeeded" and helper["compose_project"] == control.project
            and helper["image_id"].startswith("sha256:") and SHA.fullmatch(helper["image_id"][7:]),
            "Missing exact verified development helper")
    owner = _owner_control(control, helper["image_id"])
    control.image = helper["image_id"]
    check_pending(control, args, selected, receipt, document,
                  docker_capture("logs", args.helper_container_id).stdout)
    validate_compose_binds(document)
    dev._operator_probe_record_from_retained(receipt, document)
    image = receipt["inputs"]["image_id"]
    environment = document["services"]["backend"]["environment"]
    state = storage.validate_path(Path(receipt["state_root"]), layout["runtime_root"], "retained sessions")
    certificate = dev._retained_certificate(state, document)
    backend = document["services"]["backend"]
    binds = {m["target"]: Path(m["source"]) for m in backend["volumes"] if m["type"] == "bind"}
    require(binds["/opt/fullmag/source"] == selected and binds["/state"] == state
            and dev._session_host().HOST_SCHEMA == certificate["schema"], "Source or storage binding changed")
    cache = control.read(root + "/backend-cache.json")
    ledger = dev._retained_ledger_profile(control, root, document, image)
    require(ledger["profile"] == "group-ledger-v1" and receipt["backend_volumes"] == cache["volume_names"],
            "Retained group ledger or cache changed")
    pins = _services(owner, args, receipt, document, cache)
    request = dict(schema=SCHEMA, attempt=args.attempt, unknown_receipt_sha256=args.receipt_sha256,
                   config_sha256=args.config_sha256, helper_container_id=args.helper_container_id,
                   containers=pins)
    # No publisher is still reading stdin. Reject any other prior observation after
    # taking the observer flock, including a partial handoff from the first process.
    script = claim_script(control, root, request, args.receipt_sha256, phase="development")
    name = "fullmag-start-observer-" + uuid.uuid4().hex
    claim = subprocess.Popen(control.helper_args(script, name=name), stdin=subprocess.PIPE,
                             stdout=subprocess.PIPE, stderr=subprocess.STDOUT)
    try:
        require(control._line(claim) == "READY", "Observer exclusion failed")
        observer, = json.loads(dev.docker_text("inspect", name))
        validate_original_owner(observer, {"helper_container": name}, control, control.image)
        require(observer["State"]["Running"] and observer["Config"]["Cmd"][-1] == script,
                "Unexpected observation helper")
        require(_services(owner, args, receipt, document, cache) == pins
                and dev._retained_certificate(state, document) == certificate,
                "Service pins changed before observation")
        require(all(control.read_bytes(root + "/" + key + ".json", optional=True) is None
                    for key in ("handoff-log", "backend-build-receipt", "provenance", "process-failure",
                                "unknown-receipt")), "Previous publication or observation already exists")
        if not args.apply:
            print(json.dumps({"state": "validated-only", **request}), flush=True)
            return
        write_immutable(control, root + "/unknown-receipt.json", raw)
        evidence = {**request, "observer_container_id": observer["Id"], "restart_replayed": False}
        write_immutable(control, root + "/reconciliation/observer.json", canonical(evidence) + b"\n")
        result = {**receipt, "reconciliation": evidence}
        operation = {"receipt": result, "root": root, "daemon_pending": False}
        claim.stdin.write(b"BEGIN\n")
        claim.stdin.flush()
        require(control._line(claim) == "OBSERVING", "Observer admission outcome unknown")
        print(json.dumps({"state": "observing-existing-build", **evidence}), flush=True)
        finish_verified(lambda: dev._finish(
            control, operation, document, receipt["backend_container"], receipt["frontend_container"],
            selected, state, dev._certificate_path(state), certificate, cache,
            {"image_id": environment["FULLMAG_TOOLCHAIN_IMAGE_ID"]}, image,
            binds["/opt/fullmag/source-git"], ledger, args.port), result, claim)
        require(_services(owner, args, receipt, document, cache) == pins
                and result["config_sha256"] == args.config_sha256, "Service identity changed at publication")
        result.update(finished_at=time.time(), filesystem_after=control.space())
        data = canonical(result) + b"\n"
        write_immutable(control, root + "/reconciliation/" + digest(data) + "/result.json", data)
        claim.stdin.write(b"COMMIT " + digest(data).encode("ascii") + b"\n")
        claim.stdin.flush()
        require(control._line(claim) == "COMMITTED", "Outcome unknown, retain the original lease")
    finally:
        claim.stdin.close()
    require(claim.wait(timeout=45) == 0 and control.read_bytes(root + "/terminal.json") == data
            and control.read_bytes("development/verified.json") == data, "Publication not acknowledged")
    require(control.read_bytes("active", optional=True) is None, "Original lease release not confirmed")
    print(json.dumps({key: result[key] for key in ("state", "attempt", "config_sha256", "url")}))
