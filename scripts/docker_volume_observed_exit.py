"""Verify or settle a single observed, failed worker in its original DEV backend.

Neither phase runs a scheduler or changes the application package. An apply
consumes the exact successful read-only operation and rechecks every pin.
"""
from __future__ import annotations

import hashlib
import inspect
import json
from pathlib import Path
import re

from docker_build_control import BuildControl, BuildControlError, docker_capture
import docker_dev_recovery_build as repair
from docker_dev_recovery_build import require
from docker_dev_host import require_host


def receipt_name(identity):
    text = ":".join(str(identity[key]) for key in
                    ("task_id", "attempt_id", "ownership_epoch", "resource_id", "lease_token"))
    return "worker-process-exit-" + hashlib.sha256(text.encode()).hexdigest()


def native_command(request, executable, config_path, config_sha, config):
    pin = request["claimed_interruption_build"]
    identity = pin["identity"]
    require(pin["schema_version"] == "fullmag.observed-worker-build-pin.v1"
            and request["run_id"] == identity["run_id"] and request["task_id"] == identity["task_id"],
            "Observed exit has another authority")
    command = [str(executable), "--settle-observed-exit", "--store-root", config["store_root"],
               "--host-service-config", str(config_path), "--host-config-sha256", config_sha,
               "--pool-id", config["compute_pool_id"],
               "--max-concurrency", str(config["host_execution"]["compute_max_concurrency"]),
               "--owner-sha256", request["owner_sha256"],
               "--process-receipt-sha256", request["process_receipt_sha256"],
               "--consumed-launch-token", pin["consumed_launch_token"]]
    for key in ("run_id", "task_id", "attempt_id", "resource_id", "ownership_epoch", "lease_token",
                "reservation_request_sha256"):
        command.extend(["--" + key.replace("_", "-"), str(identity[key])])
    for flag, role in (("slot-owner", "supervisor_slot"), ("worker-identity", "worker_identity"),
                       ("observation", "observation"), ("cleanup", "cleanup")):
        command.extend(["--" + flag + "-sha256", pin["files"][role]["sha256"]])
    if request["verify_only"]:
        command.append("--verify-only")
    return command


def validate_ack(request, value, code):
    identity = request["claimed_interruption_build"]["identity"]
    require(isinstance(value, dict) and value.get("retry_scheduled") is False
            and type(code) is int and 1 <= code <= 255 and type(value.get("exit_code")) is int
            and value == dict(status="verified" if request["verify_only"] else "settled",
                              run_id=request["run_id"], task_id=request["task_id"],
                              attempt_id=identity["attempt_id"], receipt_id=receipt_name(identity),
                              exit_code=code, retry_scheduled=False),
            "Native result is not the exact non-retried worker failure")


def public_inputs(request):
    # The immutable control file already pins the lease and consumed gate.
    return {key: request[key] for key in (
        "compose_project", "source_root", "image_id", "backend_container_id", "backend_started_at",
        "owner_sha256", "process_receipt_sha256", "package_receipt_sha256", "claimed_build_pin_sha256",
        "controller_sha256", "run_id", "task_id", "verify_only")}


def request_digest(request):
    raw = json.dumps(request, sort_keys=True, separators=(",", ":"), ensure_ascii=False).encode()
    return hashlib.sha256(raw).hexdigest()


def verified_effects(request, terminal, attempt, volume, verify_path):
    expected = dict(public_inputs(request), verify_only=True)
    inputs = terminal.get("inputs", {})
    result = terminal.get("observed_exit", {})
    require(terminal.get("schema") == "fullmag.docker-build-operation.v1"
            and terminal.get("phase") == "observed-exit-verify"
            and terminal.get("state") == "succeeded" and terminal.get("attempt") == attempt
            and terminal.get("control_volume") == volume
            and terminal.get("compose_project") == request["compose_project"]
            and all(inputs.get(k) == v for k, v in expected.items()) and inputs.get("verify_only") is True
            and result.get("state") == "verified",
            "The verification receipt is not for this exact diagnostic backend and claim")
    prior = dict(request, verify_only=True, result_path=verify_path)
    phase_result(prior, result, request_digest(prior))
    return result["effects_sha256"]


def phase_result(request, result, request_sha):
    require(result.get("request_sha256") == request_sha, "Unbound observed exit acknowledgement")
    state = result.get("state")
    if state == "refused":
        require(result.get("native_invoked") is False and "native_exit_code" not in result,
                "Preflight refusal after native invocation")
        return state
    before = result.get("effects_sha256")
    require(result.get("native_invoked") is True and type(result.get("native_exit_code")) is int
            and isinstance(before, str) and re.fullmatch(r"[a-f0-9]{64}", before)
            and (request["verify_only"] or before == request["expected_effects_sha256"]),
            "Native attempt is not bound to the verified preimage")
    if state == "rejected":
        require(result["native_exit_code"] != 0 and result.get("after_sha256") == before,
                "Rejection without unchanged durable evidence")
        return state
    require(state == ("verified" if request["verify_only"] else "settled") and result["native_exit_code"] == 0,
            "Unconfirmed worker settlement. Preserve operation and inspect exact evidence")
    validate_ack(request, result.get("native"), result.get("exit_code"))
    if request["verify_only"]:
        require(result.get("after_sha256") == before, "Verification changed durable state")
    else:
        proof = result.get("postcondition", {})
        require(all(isinstance(proof.get(key), str) and re.fullmatch(r"[a-f0-9]{64}", proof[key])
                    for key in ("release_sha256", "catalog_sha256", "lease_sha256", "receipt_sha256")),
                "Missing durable release, catalog, lease or process receipt")
    return state


# Embedded only into the authenticated service of this Compose group.
def observe(request):
    with runtime_locks() as paths, claimed_build_locks(request, paths):
        evidence = pinned_evidence(request, paths)
        pin = request["claimed_interruption_build"]
        files = pin["files"]
        config_raw = read(paths.config)
        config = json.loads(config_raw)
        require(config["store_root"] == str(paths.store)
                and config["target_id"] == "docker-all"
                and config["schema_version"] == "runtime_service_config.v2",
                "Configuration no longer identifies the accepted store")
        require(os.environ.get("FULLMAG_SESSION_STORAGE_PROFILE") == "linux-native-v1",
                "Observed worker settlement requires the original Linux storage profile")
        package = backend.PACKAGE_ROOT
        receipt, raw, _ = backend._validated_package(
            package, "installed settlement package", exclude_development_control=True)
        executable = package / "bin" / "fullmag-api-accepted-supervisor"
        program = executable.relative_to(package).as_posix()
        hashes = [item["sha256"] for item in receipt["artifacts"] if item["path"] == program]
        provenance = json.loads(read(backend.PROVENANCE_PATH))
        require(hashlib.sha256(raw).hexdigest() == request["package_receipt_sha256"]
                and provenance["build_receipt_sha256"] == request["package_receipt_sha256"]
                and provenance["package_root"] == str(package)
                and hashes == [provenance["binary_hashes"][executable.name]],
                "Only the installed supervisor attested by this package can settle a worker")
        evidence[str(executable)] = hashes[0]
        require(not os.path.lexists(package / backend.PACKAGE_DEVELOPMENT_DIRNAME /
                                    backend.PACKAGE_ROTATION_JOURNAL_NAME),
                "A pending package rotation prevents native verification")
        wait = json.loads(read(Path(files["observation"]["path"])))
        code = wait["unix_wait_status"] >> 8
        command = native_command(request, executable, paths.config, hashlib.sha256(config_raw).hexdigest(), config)
        return evidence, command, code


def confirm_settlement(request, before, native):
    pin = request["claimed_interruption_build"]
    identity = pin["identity"]
    files = pin["files"]
    with runtime_locks() as paths, claimed_build_locks(request, paths):
        run = paths.store / "runs" / identity["run_id"]
        receipt_id = receipt_name(identity)
        archive = paths.store / "worker-exit-observations" / receipt_id
        require(not os.path.lexists(Path(files["supervisor_slot"]["path"]).parent),
                "Unarchived supervisor slot remains")
        for role in ("supervisor_slot", "worker_identity", "observation", "cleanup"):
            binding = files[role]
            require(hashlib.sha256(read(archive / Path(binding["path"]).name)).hexdigest() == binding["sha256"],
                    "Archived supervisor evidence differs")
        for role in ("inbox", "started", "launch"):
            binding = files[role]
            require(hashlib.sha256(read(Path(binding["path"]))).hexdigest() == binding["sha256"],
                    "Settlement must preserve the execution and command receipts")
        for path in (runtime.process_receipt_path(paths), runtime.runtime_services_root(paths) / "OWNER.json",
                     paths.config, backend.PROVENANCE_PATH):
            require(hashlib.sha256(read(path)).hexdigest() == before[str(path)],
                    "Settlement changed the diagnostic service or package")
        journal = run / "coordinator_journal"
        existing = {path: digest for path, digest in before.items() if path.startswith(str(journal) + "/")}
        after = {str(path): hashlib.sha256(read(path)).hexdigest() for path in journal.glob("*/*.json")}
        require(existing and all(after.get(key) == value for key, value in existing.items())
                and len(after) == len(existing) + 1, "Settlement must append exactly one Failed event")
        extra, = set(after) - set(existing)
        event = json.loads(read(Path(extra)))
        message = event["payload"]["message"]
        failure = message["envelope"]["event"]
        require(event["direction"] == message["direction"] == "event" and event["terminal"] is True
                and failure["kind"] == "failed" and all(event[key] == identity[key] for key in (
                    "run_id", "task_id", "attempt_id", "ownership_epoch", "lease_token")),
                "New journal entry is not the expected terminal failure")
        catalog_raw = read(Path(files["catalog"]["path"]))
        task, = [item for item in json.loads(catalog_raw)["tasks"] if item["task_id"] == identity["task_id"]]
        lease_raw = read(Path(files["lease"]["path"]))
        lease = json.loads(lease_raw)
        receipt_raw = read(run / "worker_process_exit_receipts" / (receipt_id + ".json"))
        saved = json.loads(receipt_raw)
        wait = json.loads(read(archive / Path(files["observation"]["path"]).name))
        require(task["lifecycle"] == "failed"
                and saved["failure_reason"] == failure["reason"]
                and saved["timed_out"] is False and saved["stop_requested"] is False
                and saved["process_id"] == wait["process_id"]
                and saved["process_start_token"] == wait["process_start_token"]
                and all(task[key] == identity[key] for key in ("attempt_id", "ownership_epoch", "resource_id"))
                and lease["state"] == "released" and saved["receipt_id"] == native["receipt_id"] == receipt_id
                and saved["termination_evidence"] == {"kind": "wait_status"} and saved["status_success"] is False
                and saved["exit_code"] == native["exit_code"]
                and saved["lease_heartbeat_sequence"] == lease["heartbeat_sequence"]
                and all(saved[key] == lease[key] == identity[key] for key in (
                    "run_id", "task_id", "attempt_id", "ownership_epoch", "resource_id", "lease_token")),
                "Catalog, released lease or wait status differs")
        root = Path(os.environ["FULLMAG_HOST_LEDGER_ROOT"])
        reservations = json.loads(read(root / "HOST_RESOURCE_LEDGER.json"))["reservations"]
        row, = [item for item in reservations if item["request_sha256"] == identity["reservation_request_sha256"]]
        require(all(item["state"] == "released" for item in reservations)
                and row["identity"]["lease_token"] == identity["lease_token"]
                and row["identity"]["run_id"] == identity["run_id"]
                and row["identity"]["task_id"] == identity["task_id"]
                and row["identity"]["owner"]["attempt_id"] == identity["attempt_id"]
                and re.fullmatch(r"[a-f0-9]{64}", row["release_proof_sha256"]),
                "Host release is not durably confirmed")
        digest = row["release_proof_sha256"]
        proof_raw = read(root / "proofs" / (digest + ".json"))
        require(hashlib.sha256(proof_raw).hexdigest() == digest and json.loads(proof_raw) == dict(
                    schema_version="host_resource_release_proof.v1", kind="worker",
                    host_id=identity["host_id"], store_id=identity["store_id"],
                    request_sha256=identity["reservation_request_sha256"], worker_receipt=saved,
                    released_worker_lease=lease),
                "Release proof is not bound to the exact released lease and wait receipt")
        return dict(release_sha256=digest,
                    receipt_sha256=hashlib.sha256(receipt_raw).hexdigest(),
                    catalog_sha256=hashlib.sha256(catalog_raw).hexdigest(),
                    lease_sha256=hashlib.sha256(lease_raw).hexdigest())


def read_with_retry(operation, *args):
    """Retry only a bounded read of durable evidence, never the native action."""
    deadline = time.monotonic() + 30.0
    delay = 0.025
    while True:
        try:
            return operation(*args)
        except BlockingIOError:
            left = deadline - time.monotonic()
            if left <= 0:
                raise
            time.sleep(min(delay, left))
            delay = min(delay * 2, 0.5)


def invoke(request):
    result = dict(state="refused", request_sha256=request["request_sha256"], native_invoked=False)
    try:
        require(os.environ.get("FULLMAG_COMPOSE_PROJECT") == request["compose_project"]
                and os.environ.get("FULLMAG_SOURCE_HOST_ROOT") == request["source_root"],
                "Observed exit project or source changed")
        before, command, code = read_with_retry(observe, request)
        def digest(evidence):
            return hashlib.sha256(json.dumps(evidence, sort_keys=True, separators=(",", ":")).encode()).hexdigest()
        result.update(effects_sha256=digest(before), exit_code=code)
        require(request["verify_only"] or result["effects_sha256"] == request["expected_effects_sha256"],
                "Retained evidence changed since verification")
        # No Python writer or runtime lock may be held here. Rust takes the
        # service locks, then the host and local fences in that order.
        result.update(native_invoked=True, state="uncertain")
        child = subprocess.run(command, capture_output=True)
        result["native_exit_code"] = child.returncode
        require(len(child.stdout) <= 64 * 1024 and len(child.stderr) <= 1024 * 1024,
                "Bounded worker settlement output exceeded")
        if child.returncode == 0:
            native = json.loads(child.stdout)
            validate_ack(request, native, code)
            result["native"] = native
        if request["verify_only"] or child.returncode:
            after, checked, exit_code = read_with_retry(observe, request)
            result["after_sha256"] = digest(after)
            require(after == before and command == checked and exit_code == code,
                    "Retained execution evidence changed without confirmed settlement")
        if child.returncode:
            result.update(state="rejected", error=child.stderr.decode("utf8", "replace")[-4096:])
        else:
            if not request["verify_only"]:
                result["postcondition"] = read_with_retry(confirm_settlement, request, before, native)
            result["state"] = native["status"]
    except Exception as error:
        result["error"] = str(error)[-4096:]
    backend._write_json(Path(request["result_path"]), result, "observed worker exit acknowledgement")


def controller_code():
    # Use the same native package validator, non-following reads, physical
    # identity checks and writer guards as the development build collector.
    core, sep, _ = repair.inside_code().rpartition("\ninside(json.loads(sys.argv[1]))")
    require(bool(sep), "Unexpected recovery controller entrypoint")
    return (core + "\n" + "\n".join(inspect.getsource(fn) for fn in (
        receipt_name, native_command, validate_ack, observe, confirm_settlement, read_with_retry, invoke))
        + "\ninvoke(json.loads(sys.argv[1]))\n")


def run(args):
    from docker_dev import _select_source, _compose_identity
    from docker_volume_dev import _validate_retained_service
    from docker_volume_reconcile import fingerprint
    from docker_volume_unclaimed_cancellation import _json_object

    require_host()
    verify = args.phase == "verify-observed-exit"
    require(verify or args.phase == "settle-observed-exit", "Unknown observed exit phase")
    for value, pattern in (
        (args.backend_container_id, r"[a-f0-9]{64}"), (args.image_id, r"sha256:[a-f0-9]{64}"),
        (args.owner_sha256, r"[a-f0-9]{64}"), (args.process_receipt_sha256, r"[a-f0-9]{64}"),
        (args.package_receipt_sha256, r"[a-f0-9]{64}"), (args.claimed_build_pin_sha256, r"[a-f0-9]{64}"),
        (args.claimed_build_pin, r"verification/claimed-interruption/[a-f0-9]{32}/build-pin\.json"),
        (args.run_id, r"[A-Za-z0-9][A-Za-z0-9._-]{0,199}"), (args.task_id, r"[A-Za-z0-9][A-Za-z0-9._-]{0,199}"),
    ):
        require(isinstance(value, str) and re.fullmatch(pattern, value), "Missing or malformed worker pin")
    require(not any(getattr(args, name, None) for name in (
        "candidate_basename", "candidate_receipt_sha256", "request_id", "request_path", "request_sha256",
        "collection_id", "use_installed_package")), "Observed exit cannot use an interruption or candidate request")
    if verify:
        require(not args.verification_attempt and not args.verification_sha256, "Verification must be fresh")
    else:
        require(re.fullmatch(r"[a-f0-9]{32}", args.verification_attempt or "")
                and re.fullmatch(r"[a-f0-9]{64}", args.verification_sha256 or ""),
                "Settlement requires a successful pinned verification")
    selected, layout = _select_source(Path(args.source_root), str(args.source_root))
    identity = _compose_identity(layout)
    control = BuildControl(identity, args.image_id)
    repair.inspect_one("volume", control.volume)
    actual = repair.inspect_one("container", args.backend_container_id)
    repair.validate_backend(actual, identity, args.backend_container_id, args.image_id)
    previous, authority, document, _, _ = repair.recovery_authority(control, args, selected)
    require(authority["state"] == "succeeded" and previous["compose_project"] == control.project
            and previous["inputs"]["source_root"] == str(selected)
            and authority["backend_container"] == args.backend_container_id and document["name"] == control.project,
            "The original development group is no longer selected")
    image = repair.inspect_one("image", args.image_id)
    _validate_retained_service(document, actual, "backend", image["Config"])
    script = controller_code()
    fields = ("backend_container_id", "image_id", "process_receipt_sha256", "owner_sha256",
              "package_receipt_sha256", "claimed_build_pin_sha256", "run_id", "task_id")
    request = {name: getattr(args, name) for name in fields}
    request.update(compose_project=control.project, source_root=str(selected), verify_only=verify,
                   backend_started_at=actual["State"]["StartedAt"], diagnostic_api_only=True, observed_exit=True,
                   controller_sha256=hashlib.sha256(script.encode()).hexdigest())
    inputs = public_inputs(request)
    if not verify:
        inputs.update(verification_attempt=args.verification_attempt, verification_sha256=args.verification_sha256)
    phase = "observed-exit-verify" if verify else "observed-exit-settle"

    def current():
        fresh = repair.inspect_one("container", args.backend_container_id)
        require(fingerprint(fresh) == fingerprint(actual) and fresh["State"]["Running"] is True
                and fresh["State"]["StartedAt"] == request["backend_started_at"],
                "Backend identity changed during observed worker settlement")

    with control.operation(phase, inputs) as operation:
        def pinned(relative, digest):
            raw = control.read_bytes(relative, maximum=512 * 1024)
            require(hashlib.sha256(raw).hexdigest() == digest, "Observed exit control digest changed")
            return _json_object(raw, "observed exit evidence", maximum=512 * 1024)

        pin = pinned(args.claimed_build_pin, args.claimed_build_pin_sha256)
        require(pin.get("schema_version") == "fullmag.observed-worker-build-pin.v1"
                and pin["identity"]["run_id"] == args.run_id and pin["identity"]["task_id"] == args.task_id,
                "This evidence cannot authorize the requested v4 task")
        request["claimed_interruption_build"] = pin
        if not verify:
            terminal = pinned("observed-exit-verify/attempts/" + args.verification_attempt + "/terminal.json",
                              args.verification_sha256)
            verify_path = repair.backend_control_path(control.path(
                "observed-exit-verify/attempts/" + args.verification_attempt + "/phase-ack.json"))
            request["expected_effects_sha256"] = verified_effects(
                request, terminal, args.verification_attempt, control.volume, verify_path)
        relative = operation["root"] + "/phase-ack.json"
        request["result_path"] = repair.backend_control_path(control.path(relative))
        digest = request_digest(request)
        request["request_sha256"] = digest
        payload = json.dumps(request, sort_keys=True, separators=(",", ":"), ensure_ascii=False)
        require(max(len(script.encode()), len(payload.encode())) < 120 * 1024,
                "Observed worker control input exceeds bounded exec argument")
        current()
        operation["daemon_pending"] = True
        # Both independent observations rehash the installed native package.
        # A cold read of multi-GiB binaries can outlast the lock retry window.
        docker_capture("exec", args.backend_container_id, "/usr/local/bin/python3", "-B", "-c",
                       script, payload, timeout=1800, allow_failure=True)
        raw = control.read_bytes(relative, maximum=256 * 1024)
        result = _json_object(raw, "observed exit acknowledgement", maximum=256 * 1024)
        operation["receipt"]["observed_exit"] = result
        state = phase_result(request, result, digest)
        current()
        operation["daemon_pending"] = False
        if state not in {"verified", "settled"}:
            operation["receipt"]["state"] = "failed-confirmed"
            raise BuildControlError("Observed exit " + state + " before settlement: " + result.get("error", ""))
        operation["receipt"]["state"] = "succeeded"
    terminal_raw = control.read_bytes(operation["root"] + "/terminal.json", maximum=512 * 1024)
    return dict(result, attempt=operation["receipt"]["attempt"],
                terminal_sha256=hashlib.sha256(terminal_raw).hexdigest())
