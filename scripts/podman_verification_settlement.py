"""Settle only a failed storage-integrity observer with an archived intervention.

The original helper must already have released its own lease. A terminal
receipt alone is insufficient. Verify both free locks and the complete guest
process set inside the original backend while committing to the disk journal.
No changes to control documents, no process termination, no test success.
"""
from __future__ import annotations

import argparse
import inspect
import json
import os
from pathlib import Path
import subprocess
import time

from docker_build_control import docker_capture
import docker_disk_budget as disk
from docker_engine_inventory import engine_scope
import docker_dev_codegen as codegen
from docker_volume_network_failure_reconcile import _identity_and_control
from docker_verification_timeout import (
    _read_regular, ensure, failed_receipt, inode, live_identity,
    processes, sha, timestamp,
)
from docker_volume_reconcile import SHA, TOKEN, require
import podman_admission as admission


def witness(root, build, attempt, plan_digest, terminal_digest, acknowledge):
    import fcntl

    folder = root / "verification/attempts" / attempt
    archive = folder / "interrupted"
    owner = root / "operation.lock"
    runner = build / ".fullmag-backend-runtime.lock"
    ensure(build.samefile(root / "private/backend") and folder.resolve() == folder
           and archive.resolve() == archive, "Unexpected verification mount")
    raw = _read_regular(archive / "plan.json")
    ensure(raw and sha(raw) == plan_digest, "Changed plan")
    plan = json.loads(raw)
    pin, snapshot = plan["pin"], plan["witness"]
    ensure(pin["attempt"] == attempt and snapshot["boot"] == Path(
        "/proc/sys/kernel/random/boot_id").read_text().strip(), "Boot or attempt changed")

    def locked(path, expected):
        fd = os.open(path, os.O_RDONLY | os.O_NONBLOCK | os.O_NOFOLLOW)
        try:
            ensure(inode(fd) == expected, "Lock replaced")
            fcntl.flock(fd, fcntl.LOCK_EX | fcntl.LOCK_NB)
            return os.fdopen(fd, "rb")
        except BaseException:
            os.close(fd)
            raise

    with locked(owner, pin["lease_inode"]) as lease, locked(runner, plan["runtime_lock"]) as check:
        ensure(os.path.samestat(owner.lstat(), os.fstat(lease.fileno()))
               and os.path.samestat(runner.lstat(), os.fstat(check.fileno()))
               and _read_regular(root / "active") is None
               and _read_regular(root / "cache-retirement/closing.json") is None
               and _read_regular(folder / "build.log") == b"", "Concurrent operation")
        for path, digest in (
            (root / "iteration/current.json", pin["iteration_sha256"]),
            (root / "verification/current.json", terminal_digest),
            (root / "verification/verified.json", pin["verified"]),
            (folder / "terminal.json", terminal_digest), (folder / "receipt.json", terminal_digest),
            (archive / "plan.json", plan_digest), (archive / "original.json", pin["original_sha256"]),
            (archive / "previous-current.json", pin["verified"]),
        ):
            data = _read_regular(path)
            ensure(data and sha(data) == digest, "Changed verification evidence")
        def stable():
            ensure(processes(Path("/proc"), pin["started_at"]) == snapshot["processes"],
                   "Backend process set changed")
            ensure(os.path.samestat(owner.lstat(), os.fstat(lease.fileno()))
                   and os.path.samestat(runner.lstat(), os.fstat(check.fileno()))
                   and _read_regular(root / "active") is None, "Lock evidence changed")

        stable()
        acknowledge(stable)


def guest_code():
    functions = (sha, _read_regular, ensure, inode, processes, witness)
    # A lost observer must not leave the runtime and control lease held indefinitely.
    return ("import hashlib, json, os, signal, stat, sys\nfrom pathlib import Path\nsignal.alarm(180)\n"
            + "\n".join(inspect.getsource(f) for f in functions)
            + '\ndef hold(stable):\n    print("LOCKED", flush=True)\n'
              '    ensure(sys.stdin.buffer.read(1) == b"?", "Missing challenge")\n'
              '    stable()\n    print("STABLE", flush=True)\n    sys.stdin.buffer.read(1)\n'
              'witness(Path("/opt/fullmag/control"), Path("/build"), *sys.argv[1:], hold)\n')


def settle(binding, repo, identity, control, attempt, plan_digest, terminal_digest, *, apply=False):
    require(binding.engine == "podman" and identity["checkout_kind"] == "worktree"
            and TOKEN.fullmatch(attempt) and SHA.fullmatch(plan_digest) and SHA.fullmatch(terminal_digest),
            "An isolated Podman worktree and exact evidence pins are required")
    base = f"verification/attempts/{attempt}/"
    archived = control.read_bytes(base + "interrupted/plan.json")
    raw = control.read_bytes(base + "interrupted/original.json")
    final = control.read_bytes(base + "terminal.json")
    require(sha(archived) == plan_digest and sha(final) == terminal_digest
            and final == failed_receipt(raw, plan_digest), "Wrong plan or timeout terminal")
    plan, receipt = json.loads(archived), json.loads(raw)
    pin = plan["pin"]
    require(plan["action"] == "close-failed-source-verification" and plan["command_result"] == "unknown"
            and sha(raw) == pin["original_sha256"] and pin["store"] == binding.store_sha256
            and pin["control_volume"] == receipt["control_volume"] == control.volume
            and pin["compose_project"] == receipt["compose_project"] == control.project
            and pin["attempt"] == receipt["attempt"] == attempt and pin["owner"]["Id"] == receipt["disk_helper_id"]
            and pin["started_at"] == receipt["started_at"] < receipt["finished_at"] <= time.time()
            and receipt["schema"] == "fullmag.docker-build-operation.v1" and receipt["phase"] == "verification"
            and receipt["scope"] == receipt["inputs"]["scope"] == "storage-integrity"
            and receipt["state"] == "outcome-unknown-resources-retained"
            and receipt["runtime_qualification"] == "NOT VERIFIED" and "exit_code" not in receipt
            and "observation exceeded its time/output budget" in receipt["error"],
            "Not the original interrupted storage integrity operation")
    admission.validate_reservation(binding, receipt, running=True)
    domain, terminals = admission.coordinator(binding, create=False)
    grant = disk.parse_record(domain, receipt["disk_reservation"])
    backend = receipt["backend_container_id"]
    require(set(pin["services"]) == {"backend", "frontend"}
            and pin["services"]["backend"]["Id"] == backend
            and pin["services"]["backend"]["Image"] == receipt["image_id"], "Wrong backend")

    def live():
        binding.recheck()
        helpers = admission._helpers(binding)
        require(not helpers.intersection({receipt["helper_container"], receipt["disk_helper_id"]}),
                "Original writer still exists")
        ids = set()
        for service, original in pin["services"].items():
            _, row = codegen._running_service(control.project, service, identity, repo)
            require(live_identity(row) == original and timestamp(original) < pin["started_at"]
                    and row["State"]["Health"]["Status"] == "healthy", "Service identity or health changed")
            ids.add(row["Id"])
        consumers = docker_capture("ps", "--all", "--quiet", "--no-trunc", "--filter",
                                   "volume=" + control.volume).stdout.decode().split()
        require(len(ids) == 2 and ids == set(consumers), "Unexpected volume user")

    live()
    cmd = binding.argv("exec", "-i", backend, "/usr/local/bin/python3", "-I", "-B", "-c",
                       guest_code(), attempt, plan_digest, terminal_digest)
    with subprocess.Popen(cmd, stdin=subprocess.PIPE, stdout=subprocess.PIPE) as guard:
        try:
            require(control._line(guard, timeout=30) == "LOCKED", "Missing lock witness")
            live()
            guard.stdin.write(b"?")
            guard.stdin.flush()
            require(control._line(guard, timeout=30) == "STABLE" and guard.poll() is None, "Lock witness lost")
            binding.recheck()
            if apply:
                proof = disk.TerminalProof(grant.token, grant.revision, "failed", terminal_digest,
                                           engine_terminal=True, builder_terminal=True, leases_rechecked=True)
                terminals[grant.token] = proof
                disk.settle(grant, proof)
        finally:
            guard.stdin.close()
        require(guard.wait(timeout=30) == 0, "Lock witness exit unknown")
    return dict(applied=apply, attempt=attempt, command_result="unknown", terminal_sha256=terminal_digest,
                outstanding_bytes=disk.inspect_budget(domain)["outstanding_bytes"])


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    for name in ("source-root", "store", "attempt", "plan-sha256", "terminal-sha256"):
        parser.add_argument("--" + name, required=True)
    parser.add_argument("--apply", action="store_true")
    args = parser.parse_args()
    with engine_scope() as binding:
        require(binding.engine == "podman" and binding.store_sha256 == args.store, "Unexpected Podman store")
        selected, identity, control = _identity_and_control(args.source_root)
        result = settle(binding, selected, identity, control, args.attempt, args.plan_sha256,
                        args.terminal_sha256, apply=args.apply)
        print(json.dumps(result, sort_keys=True))


if __name__ == "__main__":
    main()
