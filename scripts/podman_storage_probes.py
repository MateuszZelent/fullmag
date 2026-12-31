"""Interpreted qualification probes, only on disposable, isolated Podman mounts."""
from __future__ import annotations

import hashlib
import io
import json
import os
from pathlib import Path
import socketserver
import statistics
import sys
import tempfile
import time
import unittest

POOL = Path("/pool")
PRIVATE = Path("/scratch")
SOURCE = Path("/qa")
sys.path.insert(0, str(SOURCE / "docker/all-in-one"))


def require(condition, detail):
    if not condition:
        raise RuntimeError(detail)


def rendezvous(directory, index):
    directory.mkdir(exist_ok=True)
    (directory / index).touch(exist_ok=False)
    deadline = time.monotonic() + 40
    while len(list(directory.iterdir())) != 3:
        require(time.monotonic() < deadline, "probe peers absent")
        time.sleep(0.01)


def publication(index, same):
    import backend_shared_store as shared
    from test_backend_shared_store import payload
    prefix = "same" if same else "different"
    root = POOL / prefix
    root.mkdir(exist_ok=True)
    identity = {"source": prefix if same else index}
    target = PRIVATE / prefix
    target.mkdir()
    store = shared.Store(root)
    rendezvous(POOL / (prefix + "-ready"), index)
    with store.claim(identity, timeout=30) as entry:
        started = time.monotonic_ns()
        cached = entry.lookup_exact()
        candidate = root / "groups" / hashlib.sha256(index.encode()).hexdigest()
        if cached is None:
            data = hashlib.sha256(identity["source"].encode()).digest() * 32768
            receipt = payload(candidate, data)
            receipt["shared_package"] = {"schema": shared.SCHEMA, "key": entry.key,
                                         "inputs": identity, "reuse": "publisher"}
            if not same:
                rendezvous(POOL / "holding-distinct-claims", index)
            time.sleep(0.3)
            entry.publish(candidate, receipt)
        else:
            candidate.mkdir(parents=True)
            entry.restore(candidate, cached)
        artifact = candidate / "bin/worker"
        result = dict(index=index, writer=cached is None, start=started, end=time.monotonic_ns(),
                      sha256=hashlib.sha256(artifact.read_bytes()).hexdigest(),
                      inode=artifact.stat().st_ino, target=target.stat().st_ino)
        (target / "proof.json").write_text(json.dumps(result))
        return result


def rotate():
    import backend_dev as backend
    import test_docker_backend_dev as cases
    from unittest.mock import patch
    case = cases.BackendPackageTests("test_retention_keeps_direct_rollback_and_archives_verified_obsolete_chain")
    with tempfile.TemporaryDirectory() as temp:
        root = Path(temp)
        package, control, toolchain = case._rotated_package_fixture(root, versions=3)
        current = backend._validated_package(package, "D", exclude_development_control=True)
        old = case._direct_backup_for_current(control, current[1])
        direct = old / "bin/fullmag-bin"
        active = package / "bin/fullmag-bin"
        require(active.read_bytes() == b"retention-version-3\n" and
                direct.read_bytes() == b"retention-version-2\n", "invalid D/C")
        build_root = root / "build-E"
        build_root.mkdir()
        candidate = control / backend.PACKAGE_CANDIDATES_DIRNAME / ".backend-package-candidate-E"
        case._populate_direct_candidate(package, build_root, candidate)
        records = backend._copy_package(root / "workspace-E", candidate, direct_install=True,
                                        package_root=package, build_root=build_root)
        manifest_path, manifest = case._live_manifest(root, commit="e" * 40, capture_id="interrupted-e")
        path = candidate / "backend-build-receipt.json"
        receipt = case._receipt_for_manifest(records, manifest, toolchain)
        receipt["source"]["manifest_sha256"] = backend._sha256_bytes(manifest_path.read_bytes())
        backend._write_json(path, receipt, "E")
        from backend_source import LIVE_MANIFEST_DIRNAME, LIVE_MANIFEST_FILENAME
        live = build_root / LIVE_MANIFEST_DIRNAME / LIVE_MANIFEST_FILENAME
        live.parent.mkdir()
        live.write_bytes(manifest_path.read_bytes())
        log = backend._begin_failed_make_attempt(build_root, candidate, "install-cli-dev")
        log.write_bytes(b"fixture E\n")
        (candidate / backend.FAILED_MAKE_LOG_NAME).write_bytes(log.read_bytes())
        backend._finish_failed_make_attempt(build_root, candidate, 0)
        # Kill only our child after the journal is durable, before the first rename.
        pid = os.fork()
        if pid == 0:
            with patch.object(backend, "_rename_package_child", side_effect=lambda *a: os._exit(73)):
                backend._rotate_package(package, candidate, control, current[2], current[1], path.read_bytes())
            os._exit(74)
        require(os.waitpid(pid, 0)[1] == (73 << 8), "fault not reached")
        backend._recover_pending_package_rotation(package, control, build_root)
        # A rollback hands a complete E to the normal archival path. Abort
        # if a second interruption lost its witness or changed either payload.
        fresh, _ = case._live_manifest(root, commit=f"{4:040x}", capture_id="fresh-d")
        with patch.object(backend, "BACKEND_CONTROL_ROOT", root / "proof"), \
                patch.object(backend, "PROVENANCE_PATH", root / "proof/runtime-provenance.json"), \
                patch.dict(os.environ, {"FULLMAG_RUNTIME_IMAGE_ID": "sha256:" + "e" * 64}):
            (root / "proof").mkdir()
            backend._publish_runtime_provenance(package)
            ready = backend._qualify_ready_candidate_retirements(package, control, build_root, current)
            require(len(ready) == 1 and ready[0].candidate == candidate, "missing ready E")
            promotion = backend._classify_ready_candidate_retirements(
                ready, fresh, toolchain, "backend-dev", current)
            require(promotion is None, "stale E promoted")
        require(not candidate.exists() and not (control / backend.PACKAGE_ROTATION_JOURNAL_NAME).exists(),
                "E still pending")
        backend._retain_package_backups(package, control, current[0], current[1])
        require(active.read_bytes() == b"retention-version-3\n" and
                direct.read_bytes() == b"retention-version-2\n", "D/C changed during retirement")
        require(len(list((control / backend.PACKAGE_BACKUPS_DIRNAME).glob(".backend-package-backup-*"))) == 1,
                "unexpected backup count")
        return {"current": "D", "rollback": "C", "removed": ["A", "B"], "E": "retired"}


def lookup():
    import backend_shared_store as shared
    root = POOL / "same"
    store = shared.Store(root)
    active = next((root / "groups").glob("*/bin/worker"))
    pinned = active.stat().st_ino
    rollback = root / "rollback"
    rollback.mkdir()
    with store.claim({"source": "same"}) as entry:
        entry.restore(rollback, entry.lookup_exact())
    gc = store.collect(max_entries=0, bounded=True)
    require(len(gc["indexed"]) == 1, "index did not hand off the pinned publisher")
    return {"rollback": pinned}


def restore():
    import backend_shared_store as shared
    root = POOL / "same"
    dest = root / "new-consumer"
    dest.mkdir()
    identity = {"source": "same"}
    store = shared.Store(root)
    reference = root / "maintenance-v1" / "references" / shared.key_for(identity)
    held = root / "missing-reference"
    rollback = root / "rollback/bin/worker"
    before = rollback.stat()
    digest = hashlib.sha256(rollback.read_bytes()).hexdigest()
    with store.claim(identity) as entry:
        # Simulate loss of the secondary index without discarding its only
        # publisher evidence. Payload hardlinks alone must not grant a hit.
        reference.rename(held)
        try:
            require(entry.lookup_exact() is None, "payload without proof was accepted")
        finally:
            held.rename(reference)
        manifest = entry.lookup_exact()
        require(manifest is not None, "publisher recovery missed the sealed reference")
        entry.restore(dest, manifest)
    require((dest / "bin/worker").samefile(rollback) and os.path.samestat(before, rollback.stat())
            and hashlib.sha256(rollback.read_bytes()).hexdigest() == digest, "rollback changed during restore")
    return {"restored": (dest / "bin/worker").stat().st_ino, "without_publisher": "miss",
            "rollback_sha256": digest}


def control_readback(export):
    """Only synthetic content. The two private scratch mounts cannot see each other."""
    import fcntl
    import docker_group_preservation as preservation

    nonce = os.environ["PROBE_NONCE"]
    attempt = hashlib.sha256(nonce.encode()).hexdigest()[:32]
    group = "fullmag-qualification-" + nonce + "-0"
    volume = group + "-scratch"
    names = preservation.critical_records(attempt)
    archive = POOL / "control-readback"
    local = PRIVATE / "synthetic-control"

    def write(root, records):
        root.mkdir()
        for name, data in records.items():
            dest = root / name
            dest.parent.mkdir(parents=True, exist_ok=True)
            with dest.open("xb") as file:
                file.write(data)
                file.flush()
                os.fsync(file.fileno())

    def read(root):
        return {name: (root / name).read_bytes() for name in names}

    if export:
        terminal = json.dumps(dict(schema="fullmag.docker-build-operation.v1", phase="development",
                                   state="succeeded", attempt=attempt, compose_project=group,
                                   control_volume=volume)).encode()
        record = json.dumps(dict(schema_version="host_resource_ledger.v4",
                                 reservations=[dict(state="released", attempt=attempt)])).encode()
        write(local, dict(zip(names, (b"", b"", record, terminal, terminal), strict=True)))
        with (local / names[0]).open("rb") as control, (local / names[1]).open("rb") as ledger:
            for file in (control, ledger):
                fcntl.flock(file, fcntl.LOCK_EX | fcntl.LOCK_NB)
            records = read(local)
            pin = preservation.readback_digest(records)
            write(archive, records)
            require(read(local) == records, "source changed during export")
        return {"sha256": pin}
    require(not local.exists(), "restore must use an independent scratch volume")
    pin = sys.argv[2]
    restored = read(archive)
    preservation.verify_readback(restored, pin, group, volume, attempt)
    write(local, restored)
    return preservation.verify_readback(read(local), pin, group, volume, attempt)


def project():
    """Re-open a synthetic, self-contained result via the repository FEM readers."""
    import struct
    import verify_fem_disconnected_mixed_p1_operators as verify

    root = POOL / "project"
    store = root / "fields" / "H_ex.zarr"
    if not root.exists():
        store.mkdir(parents=True)
        (root / "example.py").write_text("# Synthetic storage fixture. No Solve.\n")
        digest = "sha256:" + hashlib.sha256((root / "example.py").read_bytes()).hexdigest()
        attrs = dict(observable="H_ex", unit="A/m", axes=["sample", "component", "cell"],
                     component_order=["x", "y", "z"], synthetic=True, provenance=dict(
                         problem_name=verify.EXPECTED_PROBLEM_NAME, source_hash=digest,
                         execution_engine="fem_cpu_native", precision="double"))
        (store / ".zattrs").write_text(json.dumps(attrs))
        (store / ".zarray").write_text(json.dumps(dict(zarr_format=2, shape=[1, 3, 2], chunks=[1, 3, 2],
            dtype="<f8", order="C", dimension_separator=".", compressor=None, filters=None, fill_value=0)))
        (store / "samples.csv").write_text("sample,step,time,solver_dt,chunk_key,dtype,scalar_bytes,cell_count\n"
                                           "0,0,0,0,0.0.0,<f8,8,2\n")
        (store / "0.0.0").write_bytes(struct.pack("<6d", 1, 2, 10, 20, 100, 200))
        (root / "scalars.csv").write_text("step,E_ex,E_ext,E_ani,E_total,E_demag\n0,1,2,3,10,4\n")
    digest = "sha256:" + hashlib.sha256((root / "example.py").read_bytes()).hexdigest()
    vectors, meta = verify._read_zarr_step0(root, "H_ex", digest, "fem_cpu_native", 2)
    values = verify._read_step0_scalars(root)
    require(vectors == [(1, 10, 100), (2, 20, 200)] and values["E_total"] == 10, "FEM data changed")
    return dict(zarr=meta["sha256"], scalars=values, source=digest)


def cycle():
    import subprocess
    from unittest.mock import patch
    import backend_group_retirement as retirement
    import backend_storage_inventory as inventory
    import backend_shared_store as shared
    from test_backend_shared_store import payload

    n = int(os.environ["PROBE_INDEX"])
    require(1 <= n <= 50, "invalid qualification cycle")
    repo, checkout = POOL / "source", PRIVATE / "checkout"
    root, archive = POOL / "packages", POOL / "archive"

    def git(*args):
        return subprocess.check_output(["git", "-C", str(repo), "-c", "user.name=Fullmag fixture",
                                        "-c", "user.email=fixture@example.invalid", *args], text=True)

    if n == 1:
        repo.mkdir()
        git("init", "-q")
        (repo / "source.txt").write_text("fixture")
        git("add", "source.txt")
        git("commit", "-qm", "Synthetic storage fixture")
        root.mkdir()
        archive.mkdir()
    git("worktree", "add", "--detach", "-q", str(checkout), "HEAD")
    require((checkout / "source.txt").read_text() == "fixture", "worktree source changed")
    store = shared.Store(root)
    pinned = {"source": "active"}
    neighbor = root / "groups" / ("a" * 64)

    def publish(path, key):
        with store.claim(key) as entry:
            cached = entry.lookup_exact()
            if cached:
                entry.restore(path, cached)
                return "restore"
            receipt = payload(path, key["source"].encode() * 2048)
            receipt["shared_package"] = {"schema": shared.SCHEMA, "key": entry.key,
                                         "inputs": key, "reuse": "publisher"}
            entry.publish(path, receipt)
            return "publisher"

    if n == 1:
        publish(neighbor, pinned)
        store.collect(max_entries=0, bounded=True)
    before = inventory.scan_tree(root)
    key = f"{n:064x}"
    group = root / "groups" / key
    marker = group / retirement.MARKER
    marker.parent.mkdir(parents=True)
    marker.write_text(json.dumps(dict(schema="fullmag.backend-build-cache-owner.v2", state="owned",
                          unit_key=key, owner_id=key, role="package", volume_name="packages",
                          uid=65532, gid=65532)))
    reuse = publish(group, pinned if n <= 15 else {"source": str(n)})
    if n <= 15:
        require(reuse == "restore", "pinned source was rebuilt")
    if 31 <= n <= 40:
        (PRIVATE / "qa.log").write_bytes(b"synthetic QA output\n" * 32768)
        require(timing_checks(), "QA control failed")
    store.collect(max_entries=0, bounded=True)
    if 41 <= n <= 45:
        pid = os.fork()
        if pid == 0:
            with patch.object(os, "unlink", side_effect=lambda *a, **k: os._exit(73)):
                retirement.retire(root, [key], "packages", archive)
            os._exit(74)
        require(os.waitpid(pid, 0)[1] == (73 << 8), "fault not reached")
    retirement.retire(root, [key], "packages", archive)
    store.collect(max_entries=0, bounded=True)
    repeated = store.collect(max_entries=0, bounded=True)
    scan = inventory.scan_tree(root)
    require(scan["quality"] == "stable" and not scan["unknown_bytes"]
            and scan["allocated_unique_bytes"] == before["allocated_unique_bytes"]
            and set(scan["groups"]) == {neighbor.name} and not repeated["evicted"]
            and not repeated["released_references"] and not repeated["staging_retained"]
            and (neighbor / "bin/worker").read_bytes() == b"active" * 2048,
            "unaccounted payload after closing fixture")
    git("worktree", "remove", str(checkout))
    require(git("worktree", "list", "--porcelain").count("worktree ") == 1, "checkout left behind")
    return dict(cycle=n, reuse=reuse, pinned_bytes=scan["allocated_unique_bytes"],
                unknown_bytes=scan["unknown_bytes"], lock_and_file_inodes=scan["inode_count"],
                archive_bytes=sum(p.stat().st_blocks * 512 for p in archive.iterdir()),
                project=project())


def timing_checks():
    from test_docker_disk_budget import PeakTests
    result = unittest.TestResult()
    unittest.defaultTestLoader.loadTestsFromTestCase(PeakTests).run(result)
    return result.wasSuccessful() and result.testsRun > 0


def pulse():
    import backend_shared_store as shared
    store = shared.Store(POOL / "different")
    deadline = time.monotonic() + 30
    while not (POOL / "qa-start").exists():
        require(time.monotonic() < deadline, "QA did not start")
        time.sleep(0.01)
    before = time.monotonic_ns()
    report = store.collect(max_entries=0, bounded=True)
    require(not (POOL / "qa-end").exists(), "QA ended before collection")
    return dict(start=before, end=time.monotonic_ns(), evicted=len(report["evicted"]))


def timing(*, paced=False):
    import backend_shared_store as shared
    store = shared.Store(POOL / "same")
    values = []
    for iteration in range(30):
        # Identical think time outside timed calls in both branches permits
        # real scans between bursts, like the gaps between consecutive requests.
        if paced and iteration and iteration % 5 == 0:
            time.sleep(0.006)
        start = time.monotonic_ns()
        with store.claim({"source": "same"}) as entry:
            require(entry.lookup_exact() is not None, "lost active binary")
        values.append(time.monotonic_ns() - start)
    return {"n": len(values), "p50_ns": statistics.median(values), "max_ns": max(values)}


def image_reader():
    # Use the image-owned reader for this check, including on the previous tag.
    sys.path.insert(0, "/opt/fullmag")
    import backend_shared_store as shared
    path = Path(shared.__file__)
    require(path == Path("/opt/fullmag/backend_shared_store.py"), "reader came from checkout")
    root = POOL / "same"
    store = shared.Store(root)
    with store.claim({"source": "same"}) as entry:
        manifest = entry.lookup_exact() if hasattr(entry, "lookup_exact") else entry.read()
        if manifest is not None:
            dest = root / ("reader-" + os.environ["PROBE_INDEX"])
            dest.mkdir()
            entry.restore(dest, manifest)
            require((dest / "bin/worker").samefile(root / "rollback/bin/worker"), "reader lost reference")
    return dict(module=hashlib.sha256(path.read_bytes()).hexdigest(),
                outcome="verified-restore" if manifest else "miss")


def history():
    from docker_backend_volume_cache import private_group_key
    from docker_completed_cache_reconcile import qualify_package_namespaces
    project = "fixture"
    identity = dict(worktree_id="lost", source_root="/scratch/removed")
    group = private_group_key(project, identity["worktree_id"], identity["source_root"])
    directory = POOL / "orphan" / "groups" / group
    directory.mkdir(parents=True)
    (directory / "retained").write_bytes(b"keep")
    keys = [p.name for p in directory.parent.iterdir()]
    present = qualify_package_namespaces(identity, project, keys, {})
    unknown = qualify_package_namespaces(dict(identity, worktree_id="other"), project, keys, {})
    require(not (PRIVATE / "removed").exists() and present["state"] == "namespace-present"
            and unknown["state"] == "unresolved-history" and not present["deletion_approved"]
            and not unknown["deletion_approved"] and (directory / "retained").read_bytes() == b"keep",
            "orphan safety violated")
    return dict(missing=present["state"], other=unknown["state"])


def _preview_process(link):
    import backend_shared_store as shared
    os.nice(19)
    store = shared.Store(POOL / "same")
    scans = []
    link.send("ready")
    while True:
        start = time.monotonic_ns()
        try:
            store.collect(max_entries=0, bounded=True, preview=True)
            completed = True
        except shared.StoreBusy:
            completed = False
        scans.append((start, time.monotonic_ns(), completed))
        if link.poll(0.01):
            link.send(scans)
            return


def paired():
    """Run the same stress cadence as the thread probe, with the DEV worker priority."""
    import multiprocessing as mp
    ctx = mp.get_context("fork")
    result = {"idle": [], "with_gc": []}
    attempts = completed = completed_overlap = 0
    # Predefined extended sample after the 30-pair pilot approached the
    # non-regression threshold. Always retain both samples in the report.
    for index in range(120):
        for active in (bool(index % 2), not index % 2):
            if active:
                link, child = ctx.Pipe()
                worker = ctx.Process(target=_preview_process, args=(child,), daemon=True)
                worker.start()
                child.close()
                require(link.poll(5) and link.recv() == "ready", "worker did not start")
            try:
                begin = time.monotonic_ns()
                metrics = timing(paced=True)
                end = time.monotonic_ns()
            finally:
                if active:
                    link.send("stop")
                    require(link.poll(10), "worker did not report progress")
                    scans = link.recv()
                    link.close()
                    worker.join(5)
                    require(worker.exitcode == 0, "worker did not finish")
            result["with_gc" if active else "idle"].append(metrics["p50_ns"])
            if active:
                require(any(a < end and b > begin for a, b, _ in scans), "missing GC overlap")
                attempts += len(scans)
                completed += sum(ok for _, _, ok in scans)
                completed_overlap += any(a >= begin and b <= end and ok for a, b, ok in scans)
    require(completed_overlap, "all scans deferred or outside the measured pairs")
    ratios = [b / a for a, b in zip(result["idle"], result["with_gc"])]
    return dict(medians_ns=result, pairs=len(ratios), attempts=attempts, completed=completed,
                pairs_with_completed_scan=completed_overlap, deferred=attempts - completed,
                worker="process-nice19", median_ratio=statistics.median(ratios))


CASES = {
    "T04": ["test_backend_dev_inputs"],
    "T05": ["test_docker_backend_dev.BackendPackageTests.test_make_default_and_direct_install_roots_are_distinct",
            "test_docker_backend_dev.BackendPackageTests.test_retention_keeps_direct_rollback_and_archives_verified_obsolete_chain"],
    "T06": ["test_backend_shared_store.SharedStoreTests.test_disabling_reference_index_preserves_v1_limits_and_existing_proofs",
            "test_backend_shared_integration.SharedBackendIntegrationTests.test_shared_hit_validates_real_package_and_keeps_consumer_receipt_private",
            "test_docker_native_contract_integration.NativeContractIntegrationTests.test_reference_index_is_opt_in_independently_of_preview",
            "test_docker_dev_up.DockerDevUpReconciliationTests.test_reference_index_requires_explicit_recreation_even_on_warm_resume"],
    "T07": ["test_docker_group_close", "test_docker_engine_inventory"],
    "T08": ["test_docker_retirement_crash_boundary", "test_backend_package_backup_retirement", "test_backend_group_retirement",
            "test_docker_candidate_retirement",
            "test_worktree_lifecycle.WorktreeLifecycleTests.test_interrupted_close_preserves_git_and_registry_evidence",
            "test_backend_shared_recovery", "test_docker_group_preservation",
            "test_docker_worktree_finish.WorktreeFinishTests.test_preflight_validates_installed_modules_without_storage_before_binding_plan",
            "test_docker_build_control_cache_admission.ComposeBuilderTests",
            "test_docker_backend_dev.BackendPackageTests.test_rotation_recovers_only_a_journal_bound_metadata_temporary",
            "test_docker_backend_dev.BackendPackageTests.test_write_json_cannot_unlink_a_preexisting_temporary",
            "test_docker_backend_dev.BackendPackageTests.test_rotation_journal_recovers_crash_before_first_rename",
            "test_docker_backend_dev.BackendPackageTests.test_rotation_journal_recovers_after_first_old_backup_rename",
            "test_docker_backend_dev.BackendPackageTests.test_rotation_journal_recovers_after_first_new_publish_rename"],
    "T09": ["test_docker_disk_budget", "test_podman_admission", "test_docker_volume_checks.InterpretedAdmissionTests",
            "test_docker_volume_checks.FrontendImportCheckTests.test_podman_frontend_checks_reserve_before_exec_and_keep_unknown_grant",
            "test_docker_prestart_resume.PreStartResumeTests.test_prestart_accepts_only_the_bound_confirmed_podman_grant"],
    "T11": ["test_docker_worktree_finish.WorktreeFinishTests." + name for name in (
        "test_no_docker_state_fast_path_skips_control_volume_when_empty",
        "test_no_docker_state_requires_independent_namespace_proof_before_prepare",
        "test_no_docker_state_fails_closed_when_control_volume_or_probe_error_exists")],
    "T12": ["test_docker_backend_dev.BackendPackageTests.test_retention_accepts_legacy_launcher_in_verified_rollback"],
    "T13": ["test_verify_fem_disconnected_mixed_p1_operators"],
    "T14": ["test_backend_shared_store"],
    "T16": ["test_docker_worktree_images"],
}


def _compile_fixture(work, stamp, *, index=None, native=None):
    """Build only a tiny, dependency-free qualification program in scratch."""
    import subprocess
    work.mkdir()
    program = work / "main.rs"
    # Keep code generation in flight long enough to observe competing children.
    count = 512 if index is not None else 1
    prefix = native.read_text() if native else ""
    assertion = 'assert_eq!(SOURCE.to_string(), env!("CODE_VALUE"));\n' if native else ""
    program.write_text(prefix + "fn main() {\n" + assertion + "".join(
        "std::hint::black_box(" + str(i) + ");\n" for i in range(count))
        + 'println!("{}", env!("FIXTURE_ORIGIN"));\n}\n')
    compiler = "/root/.cargo/bin/rustc"
    env = dict(os.environ, RUSTUP_HOME="/root/.rustup", RUSTUP_TOOLCHAIN="nightly",
               RUSTUP_AUTO_INSTALL="0", FIXTURE_ORIGIN=stamp,
               CODE_VALUE=str(json.loads(stamp)["code"]) if native else "", CARGO_HOME=str(work / "cargo"))
    version = subprocess.check_output([compiler, "--version"], env=env, text=True, timeout=20).strip()
    if index is not None:
        rendezvous(POOL / "compiler-ready", index)
    worker = work / "worker"
    with subprocess.Popen([compiler, "--edition=2021", "-C", "codegen-units=1", "-o", worker, program],
                          cwd=work, env=env) as process:
        start = alive = time.monotonic_ns()
        try:
            while True:
                instant = time.monotonic_ns()
                if process.poll() is not None:
                    break
                alive = instant
                require(instant - start < 90_000_000_000, "compiler exceeded its time budget")
                time.sleep(0.005)
        finally:
            if process.poll() is None:
                process.kill()
        require(process.wait() == 0, "compiler failed")
    return worker.read_bytes(), dict(start=start, last_alive=alive, compiler=version)


def _binary_origin(path):
    import subprocess
    return subprocess.check_output([path], timeout=10, text=True).strip()


def compiler_publication():
    import backend_shared_store as shared
    from test_backend_shared_store import payload
    index = os.environ["PROBE_INDEX"]
    pool = POOL / "compiled"
    pool.mkdir(exist_ok=True)
    identity = {"source": index, "fixture": "compiler-v1"}
    work = PRIVATE / "compile"
    with shared.Store(pool).claim(identity, timeout=120) as entry:
        require(entry.lookup_exact() is None, "compiler fixture must start cold")
        data, times = _compile_fixture(work, entry.key, index=index)
        candidate = pool / "groups" / hashlib.sha256(index.encode()).hexdigest()
        receipt = payload(candidate, data)
        receipt["shared_package"] = {"schema": shared.SCHEMA, "key": entry.key,
                                     "inputs": identity, "reuse": "publisher"}
        entry.publish(candidate, receipt)
        result = pool / ("readback-" + index)
        result.mkdir()
        entry.restore(result, entry.lookup_exact())
        worker = result / "bin/worker"
        require(_binary_origin(worker) == entry.key and worker.read_bytes() == data,
                "restored executable differs")
        return dict(index=index, writer=True, target=work.stat().st_ino, key=entry.key,
                    inode=worker.stat().st_ino, sha256=hashlib.sha256(data).hexdigest(), **times)


def _check_fixture_identity(work, inputs, label, expected, native):
    import backend_shared_store as shared
    from test_backend_shared_store import payload
    pool = POOL / "compiled-inputs"
    pool.mkdir(exist_ok=True)
    stamp = json.dumps(expected, sort_keys=True, separators=(",", ":"))
    with shared.Store(pool).claim(inputs, timeout=120) as entry:
        cached = entry.lookup_exact()
        if cached is None:
            data, compiled = _compile_fixture(work / ("build-" + label), stamp, native=native)
            root = pool / "groups" / hashlib.sha256(label.encode()).hexdigest()
            receipt = payload(root, data)
            receipt["shared_package"] = {"schema": shared.SCHEMA, "key": entry.key,
                                         "inputs": inputs, "reuse": "publisher"}
            entry.publish(root, receipt)
        result = pool / ("readback-" + label)
        result.mkdir()
        entry.restore(result, entry.lookup_exact())
        worker = result / "bin/worker"
        require(_binary_origin(worker) == stamp, "restored version or build identity is stale")
        report = dict(hit=cached is not None, sha256=hashlib.sha256(worker.read_bytes()).hexdigest())
        if label.startswith("paired-"):
            report["compiler"] = compiled["compiler"] if cached is None else None
        return report


def image_compiler(image, leg):
    """Run the actual compiler from this mounted image, including a warm readback."""
    import subprocess
    sys.path.insert(0, "/opt/fullmag")
    import backend_dev as bd
    import backend_shared_store as shared
    require(Path(bd.__file__) == Path("/opt/fullmag/backend_dev.py"), "unexpected backend reader")
    require(leg in ("current", "previous", "repeat"), "unknown image comparison")
    source, work = PRIVATE / "paired-repo", PRIVATE / "paired-capture"
    env = dict(os.environ, GIT_AUTHOR_DATE="2000-01-01T00:00:00Z",
               GIT_COMMITTER_DATE="2000-01-01T00:00:00Z")
    def git(*args):
        return subprocess.check_output(["git", "-C", source, *args], env=env, text=True).strip()

    native = source / "main.rs"
    if leg != "repeat":
        source.mkdir()
        work.mkdir()
        git("init", "-q")
        git("config", "user.name", "Fullmag QA")
        git("config", "user.email", "qualification@example.invalid")
        native.write_text("pub const SOURCE: u32 = 204;\n")
        git("add", "main.rs")
        git("commit", "-qm", "identical fixture")
    require(not git("status", "--porcelain"), "unexpected changes in image comparison")
    manifest = bd.capture_live_source_manifest(source, source / ".git", work)
    inputs = bd._shared_package_identity(manifest, dict(image_id=image), "89-real")
    require(inputs["resolved_commit"] == git("rev-parse", "HEAD"), "stale image fixture commit")
    origin = dict(image=image, commit=inputs["resolved_commit"], runtime=inputs["runtime_source_digest"], code=204)
    result = _check_fixture_identity(work, inputs, "paired-" + leg, origin, native)
    return dict(image=image, commit=origin["commit"], runtime=origin["runtime"], key=shared.key_for(inputs), **result)


def input_keys(*, images=None):
    """Capture a real Git index and worktree with the image's own reader."""
    import subprocess
    sys.path.insert(0, "/opt/fullmag")
    import backend_dev as bd
    import backend_shared_store as shared
    require(Path(bd.__file__) == Path("/opt/fullmag/backend_dev.py"), "checkout input reader")
    root, build = PRIVATE / "inputs", PRIVATE / "capture"
    root.mkdir()
    build.mkdir()

    def git(*args):
        return subprocess.check_output(["git", "-C", root, *args]).decode().strip()

    git("init", "-q")
    git("config", "user.name", "Fullmag QA")
    git("config", "user.email", "qualification@example.invalid")
    native = root / "src/main.rs"
    front = root / "apps/control-room/app/page.tsx"
    doc = root / "docs/guide.md"
    for i, path in enumerate([native, front, doc]):
        path.parent.mkdir(exist_ok=True, parents=True)
        path.write_text(str(i) + "\n")
    native.write_text("pub const SOURCE: u32 = 0;\n")
    git("add", ".")
    git("commit", "-qm", "fixture")
    rows = {}

    def read(label, arch="89-real", tool="a"):
        path = bd.capture_live_source_manifest(root, root / ".git", build)
        document = json.loads(path.read_bytes())
        image = images[1 if tool == "b" else 0] if images else "sha256:" + tool * 64
        inputs = bd._shared_package_identity(path, dict(image_id=image), arch)
        require(inputs["resolved_commit"] == git("rev-parse", "HEAD"), "stale compiled identity")
        files = {f["path"]: f for f in document["source_manifest"]["files"]}
        for f in (native, front, doc):
            record = files[f.relative_to(root).as_posix()]
            require(record["sha256"] == hashlib.sha256(f.read_bytes()).hexdigest(), "stale worktree bytes")
        rows[label] = dict(key=shared.key_for(inputs), runtime=inputs["runtime_source_digest"],
                           commit=inputs["resolved_commit"], source=document["source_digest"])
        if images:
            import backend_dev_inputs as shadow
            require(Path(shadow.__file__) == Path("/opt/fullmag/backend_dev_inputs.py"), "checkout v2 reader")
            capsule, native_id, _, _ = bd._validate_live_manifest(document)
            v2 = shadow._project(bd, capsule, native_id, inputs, images[0], ())
            require(v2["strict_key"] == rows[label]["key"], "strict and comparison keys disagree")
            rows[label].update(projection=v2["effective_sha256"], index=v2["index_sha256"],
                               blockers=v2["strict_reasons"])
            expected = dict(commit=git("rev-parse", "HEAD"), runtime=inputs["runtime_source_digest"],
                            cuda=arch, image=image, code=0 if label in ("clean", "ui", "docs", "ui-index") else 1)
            rows[label].update(_check_fixture_identity(build, inputs, label, expected, native))
            require(rows[label]["hit"] == any(row["key"] == rows[label]["key"] for name, row in rows.items()
                                               if name != label), "unexpected fixture hit or repeat build")

    read("clean")
    front.write_text("changed\n")
    read("ui")
    doc.write_text("changed doc\n")
    read("docs")
    git("add", "apps", "docs")
    read("ui-index")
    native.write_text("pub const SOURCE: u32 = 1;\n")
    read("source")
    git("add", "src")
    read("stage")
    git("commit", "-qm", "new identity")
    read("commit")
    read("cuda", "90-real")
    read("toolchain", tool="b")
    read("repeat")
    if images:
        require(rows["repeat"]["hit"] and not rows["commit"]["hit"], "fresh commit and warm repeat required")
        require(rows["stage"]["projection"] == rows["source"]["projection"]
                and rows["stage"]["index"] != rows["source"]["index"]
                and all(rows[x]["projection"] != rows["commit"]["projection"] for x in ("cuda", "toolchain")),
                "staging or incompatible target was classified incorrectly")
    require({k: v for k, v in rows["commit"].items() if k != "hit"} ==
            {k: v for k, v in rows["repeat"].items() if k != "hit"}, "unstable build key")
    require(len({rows[x]["key"] for x in ("clean", "source", "commit", "cuda", "toolchain")}) == 5,
            "incompatible build keys matched")
    require(len({rows[x]["runtime"] for x in ("clean", "ui", "docs", "ui-index")}) == 1
            and rows["source"]["runtime"] == rows["stage"]["runtime"] == rows["commit"]["runtime"],
            "unexpected runtime digest change")
    return rows


def budget_replay(step):
    """Use real shared locks and an injected 100 GiB capacity. Never fill the store."""
    import dataclasses
    import docker_disk_budget as disk
    from test_docker_disk_budget import GIB, attempt, capacity, policy

    pool = POOL / "pressure"
    pool.mkdir(exist_ok=True)
    metadata = pool.stat()
    proofs = {}
    domain = disk.Domain("podman", "fixture", os.environ["PROBE_NONCE"], policy(),
                         lambda: dataclasses.replace(capacity(), terminals=proofs),
                         journal_root=pool, journal_identity=(metadata.st_dev, metadata.st_ino))

    def grant(key, size):
        return disk.reserve(domain, attempt(key), "gen", disk.PeakBytes(size * GIB))

    def finish(record, state="succeeded"):
        raw = json.dumps(record.to_record(), sort_keys=True).encode()
        proof = disk.TerminalProof(record.token, record.revision, state, hashlib.sha256(raw).hexdigest(),
                                   True, True, True)
        proofs[record.token] = proof
        disk.settle(record, proof)

    def counters():
        info = disk.inspect_budget(domain)
        return [info["active"], info["waiting"], info["outstanding_bytes"] // GIB]

    claim = pool / "attempt.json"
    death = pool / "observed-death"
    if step == "crash":
        pid = os.fork()
        if pid == 0:
            try:
                record = grant("publisher", 55)
                with claim.open("xb") as stream:
                    stream.write(json.dumps(record.to_record()).encode())
                    stream.flush()
                    os.fsync(stream.fileno())
                os._exit(73)
            finally:
                os._exit(74)
        require(os.waitstatus_to_exitcode(os.waitpid(pid, 0)[1]) == 73, "missing producer death")
        death.write_text(hashlib.sha256(claim.read_bytes()).hexdigest() + ":73")
    elif step == "queue":
        row = grant("waiter", 30)
        require(isinstance(row, disk.Wait) and row.deficit_bytes >= 17 * GIB, "reservation overcommit")
    elif step == "overtake":
        row = grant("new", 1)
        require(isinstance(row, disk.Wait) and row.reason == "older-waiter", "FIFO violation")
    elif step == "reconcile":
        raw = claim.read_bytes()
        doc = json.loads(raw)
        try:
            disk.restore_grant(domain, doc)
        except disk.BudgetError as error:
            require("active writer lease has not been reverified" in str(error), "unexpected lease error")
        else:
            raise RuntimeError("dead grant restored")
        require(counters() == [1, 2, 55] and death.read_text() == hashlib.sha256(raw).hexdigest() + ":73",
                "lost reservation or death evidence")
        finish(disk.parse_record(domain, doc), "failed")
    elif step == "admit":
        record = grant("waiter", 30)
        require(counters() == [1, 1, 30], "wrong FIFO head")
        finish(record)
    elif step == "finish":
        record = grant("new", 1)
        require(counters() == [1, 0, 1], "small waiter lost")
        finish(record)
    else:
        raise RuntimeError("unknown replay step")
    return counters()


def cross_version(step):
    """Use only the image's own store implementation against a synthetic volume."""
    sys.path.insert(0, "/opt/fullmag")
    import backend_shared_store as shared
    from test_backend_shared_store import payload
    path = Path(shared.__file__)
    require(path == Path("/opt/fullmag/backend_shared_store.py"), "checkout reader")
    base = POOL / "migration"
    base.mkdir(exist_ok=True)
    store = shared.Store(base)

    def pin(name):
        worker = base / name / "bin/worker"
        metadata = worker.lstat()
        require(worker.read_bytes() == b"payload", "version payload differs")
        return [metadata.st_ino, metadata.st_size, metadata.st_mtime_ns, metadata.st_mode]

    if step in {"gc-old", "gc-new"}:
        return (store.collect(max_entries=5) if step == "gc-old" else store.collect(max_entries=0, bounded=True))["evicted"]
    if step == "check":
        return [pin(name) for name in ("old", "upgrade", "rollback", "new", "downgrade", "reopen")]
    kind = "old" if step in {"old", "upgrade", "rollback"} else "new"
    identity = {"source": kind}
    saved = base / (kind + ".original")
    with store.claim(identity) as entry:
        if step in {"old", "new"}:
            body = payload(base / step, b"payload")
            body["shared_package"] = dict(schema=shared.SCHEMA, key=entry.key, inputs=identity, reuse="publisher")
            entry.publish(base / step, body)
            saved.write_bytes((entry.path / "manifest.json").read_bytes())
            require(entry.read()["receipt"] == body, "producer receipt differs")
        else:
            manifest = entry.lookup_exact() if hasattr(entry, "lookup_exact") else entry.read()
            if manifest is None:
                return "miss"
            require((entry.path / "manifest.json").read_bytes() == saved.read_bytes(), "manifest changed")
            dest = base / step
            dest.mkdir()
            entry.restore(dest, manifest)
    return pin(step)


def fault_matrix():
    from podman_storage_faults import run_matrix
    return run_matrix(PRIVATE)


def contracts():
    (POOL / "qa-start").touch(exist_ok=False)
    reports = {}
    for case, names in CASES.items():
        suite = unittest.defaultTestLoader.loadTestsFromNames(names)
        stream = io.StringIO()
        out = unittest.TextTestRunner(stream=stream).run(suite)
        reports[case] = dict(tests=out.testsRun, skipped=len(out.skipped), passed=out.wasSuccessful(),
                             error=stream.getvalue()[-1100:] if not out.wasSuccessful() else None)
    (POOL / "qa-end").touch(exist_ok=False)
    return reports


class Ping(socketserver.BaseRequestHandler):
    def handle(self):
        self.request.sendall((os.environ["PROBE_NONCE"] + "\n").encode())


def main():
    require(os.environ.get("PROBE_NONCE") and os.path.ismount(PRIVATE) and os.path.ismount(POOL)
            and os.environ.get("TMPDIR") == str(PRIVATE)
            and not PRIVATE.samefile(POOL), "requires two isolated qualification volumes")
    mode = sys.argv[1]
    if mode == "serve":
        import signal
        signal.signal(signal.SIGTERM, lambda *_: sys.exit(0))
        with socketserver.TCPServer(("0.0.0.0", 8111), Ping) as server:
            server.serve_forever()
    else:
        action = {"export-control": lambda: control_readback(True),
                  "restore-control": lambda: control_readback(False), "project": project,
                  "image-reader": image_reader, "history": history, "paired": paired,
                  "cycle": cycle, "rotate": rotate, "lookup": lookup, "restore": restore, "pulse": pulse,
                  "contracts": contracts, "timing": timing, "fault-matrix": fault_matrix,
                  "compile": compiler_publication, "compile-keys": lambda: input_keys(images=sys.argv[2:4]),
                  "image-compiler": lambda: image_compiler(*sys.argv[2:4]),
                  "input-keys": input_keys, "pressure": lambda: budget_replay(sys.argv[2]),
                  "migration": lambda: cross_version(sys.argv[2])}
        result = (publication(os.environ["PROBE_INDEX"], mode == "same")
                  if mode in {"same", "different"} else action[mode]())
        print(json.dumps(result, sort_keys=True))


if __name__ == "__main__":
    main()
