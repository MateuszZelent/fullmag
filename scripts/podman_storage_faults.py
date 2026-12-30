"""Crash/replay tests for synthetic packages in the isolated Podman probe."""
from __future__ import annotations

import collections
import contextlib
import os
from pathlib import Path
import tempfile
import traceback
from unittest.mock import patch

import backend_dev as bd
import backend_shared_store as shared
from test_backend_shared_store import payload
from test_docker_backend_dev import BackendPackageTests

INJECTED = 73


def require(condition, detail):
    if not condition:
        raise AssertionError(detail)


def trace(action, point):
    calls = []

    def interceptor(name):
        real = getattr(os, name)

        def run(*args, **kwargs):
            result = real(*args, **kwargs)
            calls.append(name)
            if point and len(calls) == point[0]:
                os._exit(INJECTED if name == point[1] else 75)
            return result
        return run

    with contextlib.ExitStack() as stack:
        for name in ("rename", "replace", "fsync", "unlink", "rmdir", "link"):
            stack.enter_context(patch.object(os, name, interceptor(name)))
        action()
    return calls


def eviction(root):
    store = shared.Store(root)
    manifest = payload(root / "group")
    current = root / "group/bin/worker"
    with store.claim({"source": "unique"}) as entry:
        entry.publish(root / "group", manifest)

    def operation():
        return store.collect(max_entries=0, bounded=True)

    def check():
        require(current.read_bytes() == b"binary", "group lost")
        result = operation()
        require(not result["staging_retained"] and not operation()["evicted"]
                and not any((root / "artifacts").iterdir()), "staged or unrecovered")
        require(current.read_bytes() == b"binary", "group damaged")
    return operation, check


def retention(root):
    case = BackendPackageTests("test_retention_keeps_direct_rollback_and_archives_verified_obsolete_chain")
    package, control, _ = case._rotated_package_fixture(root, versions=3)
    current = bd._validated_package(package, "D", exclude_development_control=True)
    old = case._direct_backup_for_current(control, current[1])
    direct = old / "bin/fullmag-bin"
    active = package / "bin/fullmag-bin"

    def operation():
        bd._retain_package_backups(package, control, current[0], current[1])

    def check():
        for _ in range(2):
            operation()
            require(active.read_bytes() == b"retention-version-3\n"
                    and direct.read_bytes() == b"retention-version-2\n", "current or rollback changed")
            backups = control / bd.PACKAGE_BACKUPS_DIRNAME
            require(len(list(backups.glob(".backend-package-backup-*"))) == 1, "backup count drift")
    return operation, check


def rotation(root):
    case = BackendPackageTests("test_rotation_journal_recovers_crash_before_first_rename")
    pkg, build, ctrl, cand, previous, ready = case._ready_rotation_fixture(
        root, ".backend-package-candidate-rotation-boundaries")
    old = previous[1]
    require(old != ready, "duplicate fixture")

    def operation():
        transaction = bd._rotate_package(pkg, cand, ctrl, previous[2], old, ready)
        bd._finalize_published_candidate(cand, transaction)
        bd._clear_rotation_journal(transaction)

    def check():
        for _ in range(2):
            bd._recover_pending_package_rotation(pkg, ctrl, build)
            result = bd._validated_package(pkg, "replay", exclude_development_control=True)
            require(result[1] in (old, ready), "unexpected package")
            if result[1] == ready:
                folder, = (ctrl / bd.PACKAGE_BACKUPS_DIRNAME).iterdir()
                require((folder / "backend-build-receipt.json").read_bytes() == old
                        and (folder / "bin/fullmag-bin").read_bytes() == b"package\n", "rollback changed")
            require(not (ctrl / bd.PACKAGE_ROTATION_JOURNAL_NAME).exists(), "pending journal")
    return operation, check


def probe(scratch, factory, point=None):
    with tempfile.TemporaryDirectory(dir=scratch) as run:
        action, check = factory(Path(run))
        if not point:
            calls = trace(action, None)
            check()
            return calls
        pid = os.fork()
        if pid == 0:
            try:
                trace(action, point)
            except BaseException:
                traceback.print_exc()
            finally:
                # The child must never unwind the parent's fixture manager.
                os._exit(74)
        status = os.waitstatus_to_exitcode(os.waitpid(pid, 0)[1])
        require(status == INJECTED, f"fault boundary not reached, child status {status}")
        check()


def run_matrix(scratch):
    os.nice(19)
    report = {}
    for factory in (rotation, eviction, retention):
        steps = probe(scratch, factory)
        require(steps, "no instrumented calls")
        errors = []
        for point in enumerate(steps, 1):
            try:
                probe(scratch, factory, point)
            except Exception as exc:
                errors.append((*point, type(exc).__name__, str(exc).replace("\n", " ")[:132]))
        report[factory.__name__] = dict(calls=collections.Counter(steps), total=len(steps),
                                        passed=len(steps) - len(errors), errors=errors[:8])
    return report
