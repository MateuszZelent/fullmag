"""Reconcile a timed-out or interrupted MicroLab check while the original lease is live."""
from __future__ import annotations

import argparse
import base64
import hashlib
import http.client
import inspect
import json
import os
from pathlib import Path
import re
import stat
import time

import docker_authoring_contract_checks as checks
import docker_dev_codegen as codegen
from docker_build_control import canonical, docker_capture
from docker_claimed_checks_reconcile import wait_original_helper
from docker_volume_activation_reconcile import _validate_helper_logged
from docker_volume_development_interrupted import _docker_timestamp_ns
from docker_volume_network_failure_reconcile import _identity_and_control
from docker_volume_reconcile import SHA, TOKEN, require
from docker_volume_verification_interrupted import (
    _publish, _read_regular, _sync_directory, _temporary_name, sha,
)

# Only the observation timeout changed between these two audited harness versions.
HARNESS = "scripts/docker_authoring_contract_checks.py"
ORIGINAL = "7d4a8c1ad2eb0daf4b627e6e9422a1b7fe8c49fba6297cbdd5f6e4f492ea2b27"
UPDATED = "03af044d586ed7b7f50fb8a882127081b8037d8f2281d1b8d862fafd1777dd8b"
# The recipe dispatcher gained only the dedicated, typed reconciliation branch.
DISPATCH = "scripts/just_storage_shell.sh"
PREVIOUS_DISPATCH = "c2114bf7cd71f75d70f558a9742fec0ca383b6d4e142323194baa3739a1a2aa5"
CURRENT_DISPATCH = "d8866bf1d561a2556372abb40f3f7465c548352fdcd3f3f92e3af2dd040f59c6"
TIMEOUT = ("Docker observation exceeded its time/output budget during docker_capture "
           "(timeout=1800s); daemon resources retained")
COMMAND = ["/usr/bin/env", "-u", "FULLMAG_SESSION_STORAGE_PROFILE", "CARGO_INCREMENTAL=0",
           "CARGO_PROFILE_BACKEND_DEV_DEBUG=0", "/root/.cargo/bin/cargo", "test", "--locked",
           "--profile", "backend-dev", "-p", "fullmag-api", "--bin", "fullmag-api",
           "microlab::", "--", "--test-threads=1"]


def validate_receipt(record, attempt, project, volume, backend, image, hashes):
    require(hashes.get(HARNESS) in (ORIGINAL, UPDATED), "Unrecognized check harness revision")
    require(hashes.get(DISPATCH) == CURRENT_DISPATCH, "Unrecognized recipe dispatcher revision")
    inputs = dict(scope="microlab-runner-contracts", commands=[COMMAND], container_id=backend[:12],
                  image_id=image, diagnostic_source_admission=None, runtime_qualification="NOT VERIFIED",
                  source_hashes={**hashes, HARNESS: ORIGINAL, DISPATCH: PREVIOUS_DISPATCH})
    expected = dict(schema="fullmag.docker-build-operation.v1", phase="verification", attempt=attempt,
                    state="outcome-unknown-resources-retained", error=TIMEOUT, compose_project=project,
                    control_volume=volume, helper_container="fullmag-control-" + attempt,
                    qualification="source tests only", build_data_qualification="NOT VERIFIED",
                    inputs=inputs, **inputs)
    require(expected.items() <= record.items() and not (set(record) & {
        "exit_code", "outputs", "reconciliation", "blocked_command_index", "control_namespace",
    }), "Expected the exact interrupted MicroLab API check and its original inputs")
    require(0 < record["started_at"] <= record["finished_at"] - 1800 and record["finished_at"] <= time.time(),
            "Invalid observation interval")


def validate_interrupted_receipt(record, attempt, project, volume, backend, image, hashes, *, replay=False):
    """Admit only the original running MicroLab check with its exact source inputs."""
    inputs = dict(scope="microlab-runner-contracts", commands=[COMMAND], container_id=backend[:12],
                  image_id=image, diagnostic_source_admission=None, runtime_qualification="NOT VERIFIED",
                  source_hashes=hashes)
    # A previous terminal may predate QA target metadata. Only acknowledge it
    # after checking the archived plan and the exact published bytes.
    if not replay or "cargo_home" in record:
        home = record.get("cargo_home")
        require(home in ("/build/cargo", "/opt/fullmag/shared-cargo"), "Unexpected Cargo home for MicroLab QA")
        inputs.update(backend_container_id=backend, cargo_home=home, qa_target=checks.QA_TARGET,
                      controller_sha256=sha(checks.CHECK_SCRIPT.encode()))
    expected = dict(schema="fullmag.docker-build-operation.v1", phase="verification", attempt=attempt,
                    state="running", compose_project=project, control_volume=volume,
                    helper_container="fullmag-control-" + attempt, qualification="source tests only",
                    build_data_qualification="NOT VERIFIED", attempt_limit=256,
                    log_byte_limit=33554432, minimum_free_bytes=34359738368, inputs=inputs, **inputs)
    if "host_observer" in record:
        expected["host_observer"] = record["host_observer"]
    if not replay:
        observer = record.get("host_observer")
        pid = observer.get("pid") if isinstance(observer, dict) else None
        require(type(pid) is int and 0 < pid <= 2147483647
                and observer == {**checks.microlab_observer(), "pid": pid}
                and hashes.get(HARNESS) == sha(Path(checks.__file__).read_bytes()),
                "Cannot prove original MicroLab observer namespace or guest admission check")
    require(set(record) == set(expected) | {"started_at", "filesystem_before"}
            and all(record[key] == value for key, value in expected.items()),
            "Expected the exact running MicroLab API check and its original inputs")
    started = record["started_at"]
    space = record["filesystem_before"]
    require(type(started) in (float, int) and 0 < started < time.time()
            and isinstance(space, dict) and type(space.get("available_bytes")) is int
            and space["available_bytes"] >= 34359738368, "Invalid original admission evidence")


def require_observer_exit(observer):
    """Only ESRCH proves absence, even when /proc hides a live process."""
    from docker_build_control import BuildControlError

    try:
        fd = os.pidfd_open(observer["pid"])
    except ProcessLookupError:
        return
    except (AttributeError, OSError) as exc:
        raise BuildControlError("Cannot establish original host observer exit") from exc
    os.close(fd)
    raise BuildControlError("Original host observer PID is still present or has been reused")


def host_inactive(source, *, proc=Path("/proc")):
    """Also check the original host namespace for a new observer of this checkout."""
    from docker_build_control import BuildControlError

    source = source.resolve(strict=True)
    try:
        for row in proc.iterdir():
            if not row.name.isdigit() or int(row.name) == os.getpid():
                continue
            try:
                raw = (row / "cmdline").read_bytes()
                if not raw:
                    continue
                argv = [os.fsdecode(token) for token in raw.rstrip(b"\0").split(b"\0")]
                if not any(Path(token).name == "docker_volume_checks.py" for token in argv):
                    continue
                roots = [argv[i + 1] for i, token in enumerate(argv[:-1]) if token == "--source-root"]
                roots.extend(token.split("=", 1)[1] for token in argv if token.startswith("--source-root="))
                if not roots:
                    raise BuildControlError("A verification observer has no source identity")
                for value in roots:
                    candidate = Path(value)
                    if not candidate.is_absolute():
                        candidate = (row / "cwd").resolve(strict=True) / candidate
                    require(candidate.resolve() != source, "Original or new host verification observer is alive")
            except FileNotFoundError:
                require(not row.exists(), "Live host process evidence disappeared")
    except OSError as error:
        raise BuildControlError("Host observer inactivity cannot be proven: " + str(error)) from error
    return {"state": "no-exact-manager"}


def ensure(condition, reason):
    if not condition:
        raise RuntimeError(reason)


def inode(fd):
    entry = os.fstat(fd)
    ensure(stat.S_ISREG(entry.st_mode) and entry.st_nlink == 1, "Invalid lock file")
    return f"{entry.st_dev}:{entry.st_ino}"


def processes(proc, started):
    # The check's parent could have been killed while cargo or a test child survived.
    # Require the *entire* remaining process set to predate admission, without exposing argv.
    boot, = (int(line.split()[1]) for line in (proc / "stat").read_text().splitlines()
             if line.startswith("btime "))
    ticks = os.sysconf("SC_CLK_TCK")
    # Docker's periodic health probe may be running or disappearing during a read.
    # Retry a complete sample, never exempt a process based on its name or arguments.
    import time
    for sample in range(6):
        rows = []
        try:
            for path in proc.iterdir():
                if path.name.isdigit() and int(path.name) != os.getpid():
                    start = int((path / "stat").read_text().rsplit(")", 1)[1].split()[19])
                    if boot + start / ticks + 2 >= started:
                        break
                    rows.append([int(path.name), start])
            else:
                ensure(rows, "Missing process evidence")
                return sorted(rows)
        except FileNotFoundError:
            pass
        if sample < 5:
            time.sleep(0.2)
    raise RuntimeError("Cannot rule out a surviving verification process")


def idle_witness(started):
    client = http.client.HTTPConnection("127.0.0.1", 8081, timeout=5)
    instance = None
    status = []
    try:
        for path in ("health", "runtime-service", "compute/queue"):
            client.request("GET", "/v2/platform/" + path, headers={"Accept": "application/json"})
            response = client.getresponse()
            api = response.getheader("x-fullmag-api-instance")
            ensure(response.status == 200 and api and (instance is None or api == instance),
                   "API instance is inconsistent")
            instance = api
            raw = response.read(65537)
            ensure(len(raw) <= 65536, "Oversized API response")
            status.append(json.loads(raw))
    finally:
        client.close()
    health, runtime, queue = status
    ensure(health["status"] == "ok" and health["active_session"] is False
           and runtime["state"] == "ready" and runtime["configured"] is True
           and runtime["reason"]["code"] == "service_ready" and queue["items"] == [], "API is not idle")
    return dict(instance=instance, boot=Path("/proc/sys/kernel/random/boot_id").read_text().strip(),
                processes=processes(Path("/proc"), started))


def failed_receipt(raw, digest):
    record = json.loads(raw)
    return canonical(dict(record, state="failed-confirmed", reconciliation={
        "command_result": "unknown", "failure": ("verification-observer-interrupted"
            if record["state"] == "running" else "verification-observer-timeout"),
        "plan_sha256": digest, "original_sha256": sha(raw),
    }))


def transaction(root, build, pin, raw, expected):
    """Run inside the pinned backend, holding its existing check lock through terminal publication."""
    import fcntl

    observer = pin.get("observer")
    if observer is not None:
        ensure(observer["boot"] == Path("/proc/sys/kernel/random/boot_id").read_text().strip(),
               "Interrupted observer recovery requires the same host kernel")
    attempt = pin["attempt"]
    phase = root / "verification"
    folder = phase / "attempts" / attempt
    archive = folder / "interrupted"
    temporary = archive / "tmp"
    receipt = folder / "receipt.json"
    current = phase / "current.json"
    terminal = folder / "terminal.json"
    runner = build / ".fullmag-backend-runtime.lock"
    lease = root / "operation.lock"
    ensure(build.samefile(root / "private/backend") and folder.resolve() == folder
           and archive.resolve() == archive and temporary.resolve() == temporary, "Invalid control paths")
    ensure(sha(raw) == pin["original_sha256"], "Original receipt changed")

    def guard():
        ensure(os.path.samestat(os.fstat(check.fileno()), runner.lstat())
               and os.path.samestat(os.fstat(owner.fileno()), lease.lstat())
               and inode(owner.fileno()) == pin["lease_inode"], "Lock identity changed")
        try:
            fcntl.flock(owner, fcntl.LOCK_SH | fcntl.LOCK_NB)
        except BlockingIOError:
            pass
        else:
            raise RuntimeError("Original exclusive lease missing")
        ensure(_read_regular(root / "active") == (attempt + "\n").encode()
               and _read_regular(folder / "build.log") == b""
               and set(p.name for p in folder.iterdir()) <= {"build.log", "receipt.json", "interrupted"}
               and _read_regular(phase / "verified.json") is None
               and _read_regular(root / "cache-retirement/closing.json") is None
               and sha(_read_regular(root / "iteration/current.json") or b"") == pin["iteration_sha256"],
               "Lease, attempt files or iteration changed")
        return idle_witness(pin["started_at"])

    def existing(path):
        return os.fdopen(os.open(path, os.O_RDONLY | os.O_NOFOLLOW | os.O_NONBLOCK), "rb")

    with existing(runner) as check, existing(lease) as owner:
        # Keep concurrent publishers out, in the same order as the check and the control publisher.
        fcntl.flock(check, fcntl.LOCK_EX | fcntl.LOCK_NB)
        directory = os.open(folder, os.O_RDONLY | os.O_DIRECTORY | os.O_NOFOLLOW)
        try:
            fcntl.flock(directory, fcntl.LOCK_EX | fcntl.LOCK_NB)
            witness = guard()
            plan = dict(pin=pin, witness=witness, runtime_lock=inode(check.fileno()),
                        action="close-failed-source-verification", command_result="unknown")
            plan_raw = canonical(plan)
            digest = sha(plan_raw)
            final = failed_receipt(raw, digest)
            original = _read_regular(archive / "original.json")
            prior = _read_regular(archive / "plan.json")
            before = _read_regular(receipt), _read_regular(current)
            ensure(original in (None, raw) and prior in (None, plan_raw)
                   and (before == (raw, None) or
                        (original == raw and prior == plan_raw and before in ((final, None), (final, final)))),
                   "Unexpected receipt or partial publication")
            result = dict(plan_sha256=digest, terminal_sha256=sha(final), plan=plan)
            if expected is None:
                return result
            ensure(expected == digest, "Preview differs from current evidence")
            _publish(archive / "original.json", raw, True, temporary)
            _publish(archive / "plan.json", plan_raw, True, temporary)
            _sync_directory(folder)
            ensure(guard() == witness and (_read_regular(receipt), _read_regular(current)) == before,
                   "Evidence changed before publication")
            _publish(receipt, final, False, temporary)
            _publish(current, final, True, temporary)
            ensure(guard() == witness and _read_regular(receipt) == _read_regular(current) == final
                   and _read_regular(archive / "original.json") == raw
                   and _read_regular(archive / "plan.json") == plan_raw, "Publication changed")
            # Only PID 1 of the original helper observes this last write and releases its own lease.
            _publish(terminal, final, True, temporary)
            return result
        finally:
            os.close(directory)


def guest_code():
    functions = (canonical, sha, _read_regular, _sync_directory, _temporary_name, _publish,
                 ensure, inode, processes, idle_witness, failed_receipt, transaction)
    return ("import base64, hashlib, http.client, json, os, stat, sys\nfrom pathlib import Path\n"
            + "\n".join(inspect.getsource(function) for function in functions)
            + '\npin, source, expected = json.load(sys.stdin)\n'
              'print(json.dumps(transaction(Path("/opt/fullmag/control"), Path("/build"), '
              'pin, base64.b64decode(source, validate=True), expected)))\n')


def live_identity(row):
    state = row["State"]
    require(state["Status"] == "running" and not row["RestartCount"] and not state["OOMKilled"],
            "Service restarted or is not running")
    return dict(Id=row["Id"], StartedAt=state["StartedAt"], Pid=state["Pid"], Image=row["Image"])


def timestamp(identity):
    return _docker_timestamp_ns(identity["StartedAt"]) / 1e9


def owner_identity(control, record, helper):
    control._inspect_operation_helper({"receipt": record}, expected_id=helper)
    row, = json.loads(docker_capture("inspect", helper).stdout)
    owner = live_identity(row)
    observed_until = time.time() if record["state"] == "running" else record["finished_at"]
    require(owner["Id"] == helper and record["started_at"] <= timestamp(owner) <= observed_until
            and _validate_helper_logged(helper) == "READY\nLOGGED\n", "Owner start or log differs")
    proof = docker_capture(
        "exec", helper, "/bin/bash", "-euo", "pipefail", "-c",
        'test /proc/1/fd/9 -ef /control/operation.lock; '
        'grep -Eq "^lock:.*FLOCK.*WRITE" /proc/1/fdinfo/9; stat -Lc "%d:%i" /proc/1/fd/9',
    ).stdout.decode().strip()
    require(re.fullmatch(r"[0-9]+:[0-9]+", proof), "Owner lock missing")
    return owner, proof


def confirm_completion(control, args, raw):
    """A lost reply after terminal publication can only be acknowledged, never replayed."""
    root = f"verification/attempts/{args.attempt}/"
    archived = control.read_bytes(root + "interrupted/plan.json")
    digest = sha(archived)
    require(digest == args.expected_plan_sha256 and sha(raw) == args.receipt_sha256
            and control.read_bytes(root + "interrupted/original.json") == raw,
            "Archived plan or receipt differs")
    plan = json.loads(archived)
    pin = plan["pin"]
    require(plan["action"] == "close-failed-source-verification" and plan["command_result"] == "unknown"
            and pin["attempt"] == args.attempt and pin["original_sha256"] == args.receipt_sha256
            and pin["owner"]["Id"] == args.helper_id and pin["services"]["backend"]["Id"] == args.backend_id
            and pin["compose_project"] == control.project and pin["control_volume"] == control.volume,
            "Wrong archived operation identity")
    final = failed_receipt(raw, digest)
    wait_original_helper(control, pin["owner"])
    require(all(control.read_bytes(path) == final for path in
                (root + "terminal.json", root + "receipt.json", "verification/current.json")),
            "Terminal publication could not be verified or has been superseded")
    return dict(plan_sha256=digest, terminal_sha256=sha(final), plan=plan)


def run(args):
    require(TOKEN.fullmatch(args.attempt) and all(SHA.fullmatch(v) for v in (
        args.receipt_sha256, args.helper_id, args.backend_id)), "Full attempt, receipt and container pins required")
    require((args.apply and SHA.fullmatch(args.expected_plan_sha256 or ""))
            or (not args.apply and args.expected_plan_sha256 is None), "Apply requires a preview digest")
    selected, identity, control = _identity_and_control(args.source_root)
    require(identity["checkout_kind"] == "worktree", "Only an isolated worktree can be reconciled")
    relative = f"verification/attempts/{args.attempt}/"
    raw = control.read_bytes(relative + "receipt.json")
    if sha(raw) != args.receipt_sha256:
        raw = control.read_bytes(relative + "interrupted/original.json")
    require(sha(raw) == args.receipt_sha256, "Receipt digest differs")
    record = json.loads(raw)
    replay = args.apply and control.read_bytes(relative + "terminal.json", optional=True) is not None
    original = (record, args.attempt, control.project, control.volume, args.backend_id,
                record["image_id"], checks._source_hashes(selected))
    if args.interrupted_observer:
        validate_interrupted_receipt(*original, replay=replay)
        if not replay:
            require_observer_exit(record["host_observer"])
    else:
        validate_receipt(*original)
    if replay:
        print(json.dumps({"applied": True, **confirm_completion(control, args, raw)}, sort_keys=True))
        return
    iteration = control.read_bytes("iteration/current.json")
    active = json.loads(iteration)
    require(active["phase"] == "iteration" and active["state"] == "succeeded"
            and active["compose_project"] == control.project and active["control_volume"] == control.volume
            and TOKEN.fullmatch(active["attempt"]) and active["backend_container"] == args.backend_id
            and control.read_bytes("iteration/attempts/" + active["attempt"] + "/terminal.json") == iteration,
            "The original successful iteration is not current")
    services = {}
    for service in ("backend", "frontend"):
        _, row = codegen._running_service(control.project, service, identity, selected)
        instance = live_identity(row)
        require(instance["Id"] == active[service + "_container"] and timestamp(instance) < record["started_at"]
                and row["State"]["Health"]["Status"] == "healthy", "Service identity or health changed")
        if service == "backend":
            mounts = {m["Destination"]: m for m in row["Mounts"]}
            require(all(mounts[key]["Name"] == control.volume and mounts[key]["RW"] is True
                        for key in ("/build", "/opt/fullmag/control")), "Backend volume changed")
            require(instance["Image"] == record["image_id"], "Original backend image changed")
            if args.interrupted_observer:
                from docker_dev import STORAGE_PROFILE
                from fullmag_storage import resolve_layout

                checks.admit_backend_mounts(row, control)
                home = checks.admit_cargo_home(row, resolve_layout(selected, STORAGE_PROFILE))
                require(record["cargo_home"] == home, "Original QA Cargo mount changed")
        services[service] = instance
    consumers = docker_capture("ps", "--all", "--quiet", "--no-trunc", "--filter",
                               "volume=" + control.volume).stdout.decode().split()
    require(set(consumers) == {args.helper_id, args.backend_id, services["frontend"]["Id"]},
            "Unexpected control volume consumers")
    owner, lease = owner_identity(control, record, args.helper_id)
    observer = None
    if args.interrupted_observer:
        observer = dict(host=host_inactive(selected), source_root=str(selected),
                        boot=record["host_observer"]["boot_id"])
    code = guest_code()
    pin = dict(attempt=args.attempt, original_sha256=sha(raw), iteration_sha256=sha(iteration),
               started_at=record["started_at"], lease_inode=lease, services=services, owner=owner,
               guest_sha256=sha(code.encode()), control_volume=control.volume, compose_project=control.project)
    if observer is not None:
        pin["observer"] = observer
        require(host_inactive(selected) == observer["host"], "Host observer evidence changed")
    result = docker_capture("exec", "-i", args.backend_id, "/usr/local/bin/python3", "-I", "-B", "-c",
                            code, data=canonical([pin, base64.b64encode(raw).decode(), args.expected_plan_sha256]))
    preview = json.loads(result.stdout)
    require(preview["plan"]["pin"] == pin and preview["plan_sha256"] == sha(canonical(preview["plan"])),
            "Transaction returned incompatible evidence")
    if args.apply:
        require(preview["plan_sha256"] == args.expected_plan_sha256, "Applied digest differs")
        require(preview == confirm_completion(control, args, raw), "Terminal evidence changed")
    print(json.dumps({"applied": args.apply, **preview}, sort_keys=True))


def main(argv):
    parser = argparse.ArgumentParser(description=__doc__)
    for name in ("source-root", "attempt", "receipt-sha256", "helper-id", "backend-id"):
        parser.add_argument("--" + name, required=True)
    parser.add_argument("--interrupted-observer", action="store_true")
    parser.add_argument("--apply", action="store_true")
    parser.add_argument("--expected-plan-sha256")
    run(parser.parse_args(argv))
