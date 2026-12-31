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

    def interceptor(module, name):
        real = getattr(module, name)

        def run(*args, **kwargs):
            count = len(calls)
            existing = module is Path and name == "mkdir" and args[0].exists()
            result = real(*args, **kwargs)
            # Some Python versions cache os calls inside pathlib. On newer
            # versions the os wrapper has already recorded the same boundary.
            if not existing and len(calls) == count:
                calls.append(name)
                if point and len(calls) == point[0]:
                    os._exit(INJECTED if name == point[1] else 75)
            return result
        return run

    with contextlib.ExitStack() as stack:
        for module, methods in ((os, ("rename", "replace", "fsync", "unlink", "rmdir", "link", "mkdir")),
                                (Path, ("mkdir", "rename", "replace", "unlink", "rmdir"))):
            for name in methods:
                stack.enter_context(patch.object(module, name, interceptor(module, name)))
        action()
    return calls


def publication(root):
    store = shared.Store(root)
    manifest = payload(root / "group")
    second = root / "group/lib/kernel"
    second.parent.mkdir()
    second.write_bytes(b"binary")
    second.chmod(0o755)
    manifest["artifacts"].append(dict(manifest["artifacts"][0], path="lib/kernel"))

    def operation():
        with store.claim({"source": "unique"}) as entry:
            if entry.read() is None:
                entry.publish(root / "group", manifest)

    def check():
        for _ in range(2):
            operation()
            with store.claim({"source": "unique"}) as entry:
                require(entry.read()["receipt"] == manifest, "publisher receipt changed")
                for row in manifest["artifacts"]:
                    source = root / "group" / row["path"]
                    require(source.samefile(entry.path / row["path"]), "publisher inode changed")
            require(not any((root / "staging").iterdir()), "publisher leaked staging")
        require(len(store.collect(max_entries=0, bounded=True)["evicted"]) == 1, "GC blocked after replay")
        require(second.read_bytes() == b"binary", "published group damaged")
    return operation, check


def close(root):
    import backend_group_retirement as retirement
    from test_backend_group_retirement import GroupRetirementTests
    store, archive, group, key = GroupRetirementTests().fixture(root)
    neighbor = store / "groups" / ("b" * 64)
    neighbor.mkdir()
    link = neighbor / "current"
    os.link(group / "payload", link)
    inode = link.stat().st_ino
    plan = "f" * 64

    def operation():
        return retirement.retire(store, [key], "packages", archive, plan_sha256=plan)

    def check():
        require(operation()["state"] == "succeeded", "retirement did not finish")
        evidence = archive / (key + ".json")
        before = evidence.read_bytes()
        require(operation()["groups"][0]["state"] == "absent", "retirement replay was not idempotent")
        require(not group.exists() and list(archive.iterdir()) == [evidence], "retirement leaked staging")
        require(evidence.read_bytes() == before and plan.encode() in before, "retirement evidence changed")
        require(link.stat().st_ino == inode and link.read_bytes() == b"disposable build", "neighbor changed")
    return operation, check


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


def rollback(root):
    return _interrupted_rotation(root, None)


def rollback_old(root):
    return _interrupted_rotation(root, "old package backup")


def rollback_new(root):
    return _interrupted_rotation(root, "candidate package")


def _interrupted_rotation(root, interrupt):
    case = BackendPackageTests("test_rotation_journal_recovers_crash_before_first_rename")
    pkg, build, ctrl, cand, old, ready = case._ready_rotation_fixture(
        root, ".backend-package-candidate-replay-boundaries")
    rename = bd._rename_package_child

    def stop(source, target, name, label):
        if interrupt is None:
            raise KeyboardInterrupt("before transfer")
        rename(source, target, name, label)
        if label == interrupt:
            raise KeyboardInterrupt("partial transfer")

    with patch.object(bd, "_rename_package_child", stop):
        try:
            bd._rotate_package(pkg, cand, ctrl, old[2], old[1], ready)
        except KeyboardInterrupt:
            pass
        else:
            raise AssertionError("rotation did not stop")

    def operation():
        bd._recover_package_start(pkg, build)

    def check():
        for _ in range(2):
            operation()
            require(not (ctrl / bd.PACKAGE_ROTATION_JOURNAL_NAME).exists(), "journal remains")
            bd._validate_candidate_marker(cand, pkg, build, state="ready")
            current = bd._validated_package(pkg, "current", exclude_development_control=True)
            candidate = bd._validated_package(cand, "candidate", exclude_candidate_marker=True)
            require(current[1] == old[1] and candidate[1] == ready, "a generation was lost")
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
            require(bd._recover_package_start(pkg, build) == ctrl, "preflight changed")
            result = bd._validated_package(pkg, "replay", exclude_development_control=True)
            require(result[1] in (old, ready), "unexpected package")
            if result[1] == ready:
                folder, = (ctrl / bd.PACKAGE_BACKUPS_DIRNAME).iterdir()
                require((folder / "backend-build-receipt.json").read_bytes() == old
                        and (folder / "bin/fullmag-bin").read_bytes() == b"package\n", "rollback changed")
            require(not (ctrl / bd.PACKAGE_ROTATION_JOURNAL_NAME).exists(), "pending journal")
    return operation, check


@contextlib.contextmanager
def retire_candidate(root):
    from test_docker_candidate_retirement import CandidateRetirementTests, retirement

    case = CandidateRetirementTests()
    with patch.object(tempfile, "tempdir", str(root)), case._fixture("stale") as f:
        spec = case._qualify(f)
        archive = retirement._archive_target(bd, spec)
        before = case._current_snapshot(f)
        provenance = f["provenance_path"].read_bytes()

        def operation():
            retirement.retire_candidate(bd, spec, f["current_manifest"], f["toolchain"],
                                        bd.BACKEND_CARGO_PROFILE, f["current"])

        def check():
            for _ in range(2):
                retirement.recover_pending_retirements(
                    bd, f["package"], f["control_root"], f["build_root"], f["current"])
                record, _ = retirement._read_archive_manifest(bd, archive)
                if record["state"] == "prepared":
                    operation()
                    record, _ = retirement._read_archive_manifest(bd, archive)
                retirement._validate_archive_contents(bd, archive, record)
                require(record["state"] == "succeeded" and not f["candidate"].exists(),
                        "unfinished candidate retirement")
                require(case._current_snapshot(f) == before and f["provenance_path"].read_bytes() == provenance,
                        "candidate retirement changed current")
                retirement._scan_staging(bd, retirement._retirement_staging_root(bd))
        yield operation, check


@contextlib.contextmanager
def promote_candidate(root):
    from test_docker_candidate_retirement import CandidateRetirementTests, retirement

    case = CandidateRetirementTests()
    with patch.object(tempfile, "tempdir", str(root)), case._fixture("fresh") as f:
        spec = case._qualify(f)
        archive = retirement._archive_target(bd, spec)
        pkg, control, build = f["package"], f["control_root"], f["build_root"]
        bd._rotate_package(pkg, f["candidate"], control, f["current"][2], f["current"][1], spec.receipt_bytes)

        publisher_pid = os.getpid()

        def operation():
            # A container restart can assign the same PID. Exercise a leftover
            # named temporary as well as an already replaced provenance file.
            with patch.object(os, "getpid", return_value=publisher_pid):
                bd._recover_package_start(pkg, build, recover_provenance=True)
            current = bd._validated_package(pkg, "promotion replay", exclude_development_control=True)
            retirement.recover_pending_retirements(bd, pkg, control, build, current)

        def check():
            for _ in range(2):
                operation()
                current = bd._validated_package(pkg, "promoted", exclude_development_control=True)
                require(current[1] == spec.receipt_bytes, "promoted receipt differs")
                retirement._current_provenance_hash(bd, pkg, current[0], bd._sha256_bytes(current[1]))
                old, = (control / bd.PACKAGE_BACKUPS_DIRNAME).iterdir()
                require((old / "backend-build-receipt.json").read_bytes() == f["current"][1], "rollback lost")
                record, _ = retirement._read_archive_manifest(bd, archive)
                retirement._validate_archive_contents(bd, archive, record)
                require(record["state"] == "historical" and not f["candidate"].exists(), "unfinished promotion")
        yield operation, check


def probe(scratch, factory, point=None):
    with tempfile.TemporaryDirectory(dir=scratch) as run, contextlib.ExitStack() as stack:
        fixture = factory(Path(run))
        action, check = fixture if isinstance(fixture, tuple) else stack.enter_context(fixture)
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
    for factory in (close, publication, rotation, rollback, rollback_old, rollback_new, eviction, retention,
                    retire_candidate, promote_candidate):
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
