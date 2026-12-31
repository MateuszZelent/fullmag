"""Retain packages in one exact healthy DEV backend, under its control lease."""
from pathlib import Path
import hashlib
import json
import re
import subprocess
from uuid import uuid4

from docker_qa_target import EXIT_WITNESS

from docker_build_control import (BuildControl, BuildControlError, ControlOutcomeUnknown, MIN_FREE_CONTROL_BYTES,
                                  bounded_capture, canonical, docker_capture, toolchain_configuration)
from docker_dev_host import docker_argv, require_host
from docker_engine_inventory import engine_scope, inspect_consumers, managed_engine


PROBE_MODULES = ("backend_package_metrics", "backend_package_profile", "backend_package_trial")


def probe_hashes(selected):
    """Only these QA modules can be changed without building a new image."""
    pins = {}
    for name in PROBE_MODULES:
        path = selected / "docker/all-in-one" / (name + ".py")
        if not path.is_file() or path.resolve() != path or not 0 < path.stat().st_size <= 256 * 1024:
            raise BuildControlError("Missing or redirected checkout measurement module")
        pins[name] = hashlib.sha256(path.read_bytes()).hexdigest()
    return pins


# Keep the driver's package validation, locking and command parser image-owned.
# Read the exact RO checkout modules once and check all pins before executing any.
CHECKOUT_PROBE = r"""
import hashlib, json, pathlib, sys, types
sys.path.insert(0, "/opt/fullmag")
import backend_dev
pins = json.loads(sys.argv[1])
sources = {}
for name in ("backend_package_metrics", "backend_package_profile", "backend_package_trial"):
    path = pathlib.Path("/opt/fullmag/source/docker/all-in-one") / (name + ".py")
    if path.resolve(strict=True) != path or not path.is_file():
        raise ValueError("unsafe measurement module")
    with path.open("rb") as stream:
        raw = stream.read(256 * 1024 + 1)
    if len(raw) > 256 * 1024 or hashlib.sha256(raw).hexdigest() != pins[name]:
        raise ValueError("measurement module changed")
    sources[name] = compile(raw, str(path), "exec")
if set(pins) != set(sources):
    raise ValueError("unknown measurement module")
for name, code in sources.items():
    module = types.ModuleType(name)
    sys.modules[name] = module
    exec(code, module.__dict__)
sys.exit(backend_dev.main(["measure-package", "--profile", sys.argv[2]]))
"""


def prepare_metadata(control, document, project):
    """Backfill one directory for a running group without launching GC or touching dependencies."""
    import docker_shared_build_storage as shared

    backend = document["services"]["backend"]
    env = backend["environment"]
    key = env.get("FULLMAG_SHARED_BACKEND_UNIT_KEY")
    descriptor = shared.volume_descriptors(project)[shared.PACKAGE_ROLE]
    name = descriptor["name"]
    if (not re.fullmatch(r"[a-f0-9]{64}", str(key))
            or env.get("FULLMAG_SHARED_BACKEND_VOLUME") != name
            or env.get("FULLMAG_SHARED_BACKEND_GROUP") != shared.shared_group(key)
            or env.get("FULLMAG_SHARED_BACKEND_STORE") != descriptor["target"]
            or not re.fullmatch(r"sha256:[a-f0-9]{64}", str(backend.get("image")))):
        raise BuildControlError("Shared package metadata requires the pinned group and image")
    rows = json.loads(docker_capture("volume", "inspect", name).stdout)
    if not isinstance(rows, list) or len(rows) != 1 or not isinstance(rows[0], dict):
        raise BuildControlError("Existing shared package volume is ambiguous")
    try:
        shared.validate_volume_document(rows[0], project, shared.PACKAGE_ROLE)
    except shared.SharedBuildStorageError as error:
        raise BuildControlError("Existing shared package volume differs") from error
    command = control.helper_args(shared.INITIALIZER_SCRIPT + " --maintenance-only", initialize=True)
    extra = ["--mount", f"type=volume,src={name},dst={descriptor['target']},volume-nocopy"]
    for k, v in shared.initializer_environment(key).items():
        extra.extend(["--env", k + "=" + v])
    for k, v in shared.initializer_labels(project, key).items():
        extra.extend(["--label", k + "=" + v])
    command[command.index("--entrypoint"):command.index("--entrypoint")] = extra
    command[command.index(control.image)] = backend["image"]
    result = bounded_capture(command, data=b"", timeout=180)
    expected = {"schema": "fullmag.shared-maintenance-initializer.v1", "state": "ready", "unit_key": key,
                "owner_uid": shared.OWNER_UID, "owner_gid": shared.OWNER_GID}
    if result.returncode or json.loads(result.stdout) != expected:
        raise BuildControlError("Could not verify the maintenance directory")
    return expected


@managed_engine
def maintain(args):
    from docker_dev import _select_source, _compose_identity
    from docker_volume_dev import _validate_retained_service
    require_host()
    selected, layout = _select_source(Path(args.repo_root).resolve(strict=True), args.source_root)
    identity = _compose_identity(layout)
    configured = toolchain_configuration(selected, identity)
    control = BuildControl(identity, configured["services"]["fem-gpu-toolchain"]["build"]["args"]["FULLMAG_CUDA_BASE_IMAGE"])
    control.prepare(minimum_free_bytes=MIN_FREE_CONTROL_BYTES)
    if not re.fullmatch(r"[a-f0-9]{32}", args.attempt) or not re.fullmatch(r"[a-f0-9]{64}", args.config_sha256):
        raise BuildControlError("Cache maintenance requires exact attempt/configuration pins")
    root = "development/attempts/" + args.attempt
    previous = control.read(root + "/terminal.json")
    document = control.read(root + "/compose.json")
    if (previous.get("state") != "succeeded" or previous.get("compose_project") != control.project
            or previous.get("inputs", {}).get("source_root") != str(selected)
            or document.get("name") != control.project
            or hashlib.sha256(canonical(document)).hexdigest() != args.config_sha256):
        raise BuildControlError("Cache maintenance source or retained configuration differs")
    backend_id = previous.get("backend_container", "")
    if re.fullmatch(r"[a-f0-9]{64}", backend_id) is None:
        raise BuildControlError("Cache maintenance requires the recorded backend incarnation")

    def attest():
        with engine_scope() as binding:
            actual, = inspect_consumers(binding, ids=[backend_id]).documents
        labels = actual.get("Config", {}).get("Labels", {})
        if (actual.get("Id") != backend_id or actual.get("Image") != previous["inputs"]["image_id"]
                or actual.get("State", {}).get("Running") is not True
                or actual["State"].get("Health", {}).get("Status") != "healthy"
                or labels.get("com.docker.compose.project") != control.project
                or labels.get("com.docker.compose.service") != "backend"
                or labels.get("org.fullmag.source.worktree-id") != identity["worktree_id"]):
            raise BuildControlError("Cache maintenance requires the exact healthy owned backend")
        image = json.loads(docker_capture("image", "inspect", actual["Image"]).stdout)
        if len(image) != 1:
            raise BuildControlError("Backend image inspection is ambiguous")
        _validate_retained_service(document, actual, "backend", image[0]["Config"])

    trial = args.profile if getattr(args, "action", "") == "measure-package" else None
    initialize = getattr(args, "initialize_only", False)
    probe = probe_hashes(selected) if trial and getattr(args, "checkout_probe", False) else None
    with control.operation("cache-maintenance", {"attempt": args.attempt, "trial_profile": trial,
            "initialize_only": initialize, "checkout_probe_sha256": probe,
            "config_sha256": args.config_sha256, "backend_container": backend_id},
            minimum_free_bytes=MIN_FREE_CONTROL_BYTES) as operation:
        attest()
        if initialize:
            from docker_backend_volume_cache import _safe_project_id
            result = prepare_metadata(control, document, _safe_project_id(layout))
            attest()
            print(json.dumps(result, sort_keys=True))
        elif trial:
            result = run_guest_maintenance(operation, backend_id, trial=trial, probe=probe)
            if result["state"] == "measured":
                if result.get("source_receipt_sha256") != previous.get("backend_build_receipt_sha256"):
                    raise BuildControlError("Measured package differs from the pinned development receipt")
                if probe is not None:
                    if probe != probe_hashes(selected):
                        raise BuildControlError("Checkout measurement modules changed during trial")
                    result["checkout_probe_sha256"] = probe
                attest()
                print(json.dumps(result, sort_keys=True))
        else:
            result = run_guest_maintenance(operation, backend_id,
                max_shared_entries=args.max_shared_entries, max_shared_bytes=args.max_shared_bytes)
        control.write(operation["root"] + "/result.json", result)
        deferred = result["state"] == "deferred-busy"
        operation["receipt"].update(state="failed-confirmed" if deferred else "succeeded", result=result)
    return 75 if deferred else 0


def run_guest_maintenance(operation, backend_id, *, max_shared_entries=8, max_shared_bytes=64 * 1024**3,
                          trial=None, probe=None):
    """Run after API readiness under the existing group lease, without stopping it."""
    if probe is not None and (not trial or set(probe) != set(PROBE_MODULES)
                              or any(not re.fullmatch("[0-9a-f]{64}", v) for v in probe.values())):
        raise BuildControlError("Only a pinned private trial may use checkout probes")
    nonce = uuid4().hex
    command = [*docker_argv("exec"), backend_id, "/bin/sh", "-c", EXIT_WITNESS, "qa", nonce,
               "/usr/local/bin/python3", "-B",
               "/opt/fullmag/backend_dev.py", "maintain-packages",
               "--max-shared-entries", str(max_shared_entries),
               "--max-shared-bytes", str(max_shared_bytes)]
    if trial is not None:
        if trial not in ("baseline-v1", "candidate-zlib-v1"):
            raise BuildControlError("Unknown private package trial profile")
        command = command[:command.index("maintain-packages")] + ["measure-package", "--profile", trial]
        if probe is not None:
            command = command[:command.index("-B")] + [
                "-IB", "-c", CHECKOUT_PROBE, json.dumps(probe, sort_keys=True), trial]
    # No client timeout: killing Docker exec would not prove the guest
    # stopped. Interruptions retain the durable unknown-outcome lease.
    operation["daemon_pending"] = True
    process = subprocess.Popen(command, stdout=subprocess.PIPE, stderr=subprocess.STDOUT)
    tail = bytearray()
    while chunk := process.stdout.read1(65536):
        tail.extend(chunk)
        if len(tail) > 256 * 1024:
            del tail[:-256 * 1024]
        operation["logger"].stdin.write(chunk)
        operation["logger"].stdin.flush()
    code = process.wait()
    marker = f"\nFULLMAG_QA_EXIT={nonce}:{code}\n".encode()
    if not tail.endswith(marker):
        raise ControlOutcomeUnknown("Package maintenance lost its guest completion record")
    del tail[-len(marker):]
    operation["daemon_pending"] = False
    operation["receipt"]["exit_code"] = code
    if code not in (0, 75):
        raise BuildControlError("Package maintenance failed; inspect the retained operation log")
    try:
        result = json.loads(bytes(tail).splitlines()[-1])
    except (ValueError, IndexError):
        result = None
    if trial:
        if code == 75:
            return {"schema": "fullmag.dev-package-trial.v1", "state": "deferred-busy"}
        if (not isinstance(result, dict) or result.get("schema") != "fullmag.dev-package-trial.v1"
                or result.get("strategy") != trial.removesuffix("-v1") or result.get("state") != "measured"
                or result.get("published") is not False or result.get("qualification") != "NOT VERIFIED"
                or not re.fullmatch("[a-f0-9]{64}", str(result.get("source_receipt_sha256")))):
            raise BuildControlError("Package trial result is invalid")
        return result
    valid = isinstance(result, dict) and result.get("schema") == "fullmag.package-maintenance.v1"
    if code == 75 and not valid:
        return {"schema": "fullmag.package-maintenance.v1", "state": "deferred-busy",
                "reason": "group build lock is held"}
    if not valid:
        raise BuildControlError("Package maintenance returned no result receipt")
    shared = result.get("shared_cache")
    if shared is not None and not isinstance(shared, dict):
        raise BuildControlError("Invalid shared-cache result")
    scope = (shared or {}).get("state")
    if code == 75 or result.get("state") == "deferred-busy" or scope == "deferred-busy":
        # Older images report outer success despite deferring the shared store.
        operation["receipt"]["exit_code"] = 75
        return {**result, "state": "deferred-busy"}
    if result.get("state") != "succeeded" or scope not in (None, "succeeded", "no-op"):
        raise BuildControlError("Package maintenance result is invalid")
    return result
