"""Interpreted concurrency and storage tests; never compiles native tests."""
import hashlib
import json
import multiprocessing as mp
import os
from pathlib import Path
import sys
import tempfile
import time
import unittest
from unittest.mock import patch

sys.path.insert(0, str(Path(__file__).resolve().parents[1] / "docker" / "all-in-one"))
import backend_shared_store as shared


def payload(root, data=b"binary"):
    root.mkdir(parents=True, exist_ok=True)
    (root / "bin").mkdir()
    path = root / "bin" / "worker"
    path.write_bytes(data)
    path.chmod(0o755)
    return {"state": "succeeded", "operation": "direct-compose-build", "artifacts": [{"path": "bin/worker",
        "size": len(data), "mode": "100755", "sha256": hashlib.sha256(data).hexdigest()}]}


def concurrent_builder(root, identity, candidate, counter):
    store = shared.Store(root)
    with store.claim(identity, timeout=5) as entry:
        cached = entry.read()
        if cached is None:
            receipt = payload(Path(candidate))
            with open(counter, "a") as stream:
                stream.write("build\n")
            time.sleep(0.15)
            entry.publish(Path(candidate), receipt)
        else:
            Path(candidate).mkdir()
            entry.restore(Path(candidate), cached)


def hold_claim(root, ready):
    with shared.Store(root).claim({"source": "same"}):
        ready.set()
        time.sleep(30)


def gc_client(root, barrier, results):
    store = shared.Store(root, existing_only=True)
    barrier.wait(timeout=10)
    deadline = time.monotonic() + 10
    while True:
        try:
            result = store.collect(bounded=True, automatic=True, preview=True, max_entries=0)
            results.put(result["gc_action"])
            return
        except shared.StoreBusy:
            if time.monotonic() > deadline:
                raise
            time.sleep(.005)


class EventGcTests(unittest.TestCase):
    def setUp(self):
        tmp = tempfile.TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        self.root = Path(tmp.name)
        self.store = shared.Store(self.root)
        self.publish(0)

    def publish(self, index):
        candidate = self.root / str(index)
        with self.store.claim({"n": index}) as entry:
            receipt = payload(candidate)
            receipt["shared_package"] = dict(schema=shared.SCHEMA, key=entry.key,
                                             inputs={"n": index}, reuse="publisher")
            entry.publish(candidate, receipt)
        return candidate / "bin/worker"

    def run_gc(self, **args):
        return self.store.collect(bounded=True, automatic=True, **args)

    def test_automatic_budget_counts_only_exclusive_payload_and_keeps_two_newest(self):
        pinned = self.root / "0/bin/worker"
        keys = []
        for i in range(1, 6):
            self.publish(i).unlink()
            key = shared.key_for({"n": i})
            os.utime(self.root / "artifacts" / key, (i, i))
            keys.append(key)
        with patch.object(shared, "EXCLUSIVE_BUDGET", 0):
            preview = self.run_gc(preview=True)
            self.assertEqual(preview["preview"]["evictions"], keys[:2])
            self.assertTrue(preview["preview"]["more"])
            self.assertEqual(len(list((self.root / "artifacts").iterdir())), 6)
            first = self.run_gc()
            self.assertEqual(first["evicted"], keys[:2])
            self.assertEqual(first["state"], "deferred-busy")
            second = self.run_gc()
            self.assertEqual(second["evicted"], keys[2:3])
            self.assertEqual(second["exclusive_payload_bytes"], 2 * pinned.stat().st_blocks * 512)
            self.assertEqual(self.run_gc()["gc_action"], "coalesced")
            self.assertEqual(pinned.stat().st_nlink, 2)
            for key in keys[-2:]:
                self.assertTrue(shared.Entry(self.store, key).read())
        self.assertEqual(self.run_gc()["gc_action"], "scanned")

    def test_group_growth_preserves_exact_reuse_and_warm_slots(self):
        for i in (1, 2):
            self.publish(i).unlink()
        result = self.run_gc(max_entries=2)
        self.assertEqual(result["indexed"], [shared.key_for({"n": 0})])
        for i in range(3):
            with self.store.claim({"n": i}) as entry:
                self.assertIsNotNone(entry.lookup_exact())
        self.assertEqual((self.root / "0/bin/worker").stat().st_nlink, 2)

    def test_legacy_and_manual_limits_do_not_enable_exclusive_budget(self):
        for i in range(1, 5):
            self.publish(i).unlink()
        with patch.object(shared, "EXCLUSIVE_BUDGET", 0):
            legacy = shared.Store(self.root, reference_index=False)
            self.assertFalse(legacy.collect(automatic=True, bounded=True)["evicted"])
            self.assertFalse(self.store.collect(bounded=True)["evicted"])

    def test_only_one_inventory_for_a_wave_of_processes(self):
        ctx = mp.get_context("fork")
        barrier, results = ctx.Barrier(8), ctx.Queue()
        workers = [ctx.Process(target=gc_client, args=(self.root, barrier, results)) for _ in range(8)]
        for child in workers:
            child.start()
        for child in workers:
            child.join(15)
            self.assertEqual(child.exitcode, 0)
        actions = [results.get(timeout=2) for _ in workers]
        self.assertEqual(actions.count("scanned"), 1)
        self.assertEqual(actions.count("coalesced"), 7)
        self.assertEqual((self.root / "0/bin/worker").read_bytes(), b"binary")

    def test_new_publication_pressure_audit_and_policy_have_independent_events(self):
        self.assertEqual(self.run_gc()["gc_action"], "scanned")
        with patch.object(shared, "_gc_stamp", side_effect=AssertionError("duplicate inventory")):
            self.assertEqual(self.run_gc()["gc_action"], "coalesced")
        self.publish(1)
        self.assertEqual(self.run_gc()["gc_action"], "scanned")
        self.assertEqual(self.run_gc(max_entries=3)["gc_action"], "scanned")
        with patch.object(shared, "_gc_pressure", return_value=False):
            self.run_gc()
        with patch.object(shared, "_gc_pressure", return_value=True):
            self.assertEqual(self.run_gc()["gc_action"], "scanned")
            self.assertEqual(self.run_gc()["gc_action"], "coalesced")
            with patch.object(shared.time, "time_ns", return_value=time.time_ns()+86401*10**9):
                self.assertEqual(self.run_gc()["gc_action"], "scanned")

    def test_new_consumers_do_not_invalidate_the_scan_but_link_releases_do(self):
        self.run_gc()
        (self.root / "groups" / ("a" * 64)).mkdir(parents=True)
        self.assertEqual(self.run_gc()["gc_action"], "coalesced")
        shared.links_changed(self.root)
        self.assertEqual(self.run_gc()["gc_action"], "scanned")

    def test_link_release_generation_is_synced_before_unlink(self):
        with patch.object(shared.os, "fsync", wraps=os.fsync) as sync:
            shared.links_changed(self.root)
        self.assertEqual(sync.call_count, 1)

    def test_removing_shared_candidate_invalidates_indexed_reference(self):
        import backend_dev as backend

        identity = {"n": "candidate-release"}
        publisher = self.root / "publisher"
        candidate = self.root / "restored"
        with self.store.claim(identity) as entry:
            receipt = payload(publisher)
            receipt["shared_package"] = {"schema": shared.SCHEMA, "key": entry.key,
                                         "inputs": identity, "reuse": "publisher"}
            entry.publish(publisher, receipt)
            key = entry.key
            candidate.mkdir()
            entry.restore(candidate, entry.lookup_exact())
        (publisher / "bin/worker").unlink()
        (candidate / backend.PACKAGE_CANDIDATE_MARKER).write_text("fixture")
        result = self.run_gc(max_entries=0)
        self.assertIn(key, result["indexed"])
        reference = shared._index(self.root) / key / "bin/worker"
        self.assertEqual(reference.stat().st_nlink, 2)
        with patch.object(shared, "ROOT", self.root), patch.dict(
                os.environ, {"FULLMAG_SHARED_BACKEND_STORE": str(self.root)}):
            backend._remove_shared_candidate(candidate)
        self.assertEqual(reference.stat().st_nlink, 1)
        result = self.run_gc(max_entries=0)
        self.assertEqual(result["gc_action"], "scanned")
        self.assertIn(key, result["released_references"])
        self.assertFalse(reference.exists())

    def test_interrupted_shared_candidate_removal_still_invalidates_gc(self):
        import backend_dev as backend

        candidate = self.root / "interrupted"
        payload(candidate)
        (candidate / backend.PACKAGE_CANDIDATE_MARKER).write_text("fixture")
        self.assertEqual(self.run_gc()["gc_action"], "scanned")
        unlink = Path.unlink

        def interrupt(path, *args, **kwargs):
            if path == candidate / "bin/worker":
                # A collector cannot acknowledge the signal while unlink is in progress.
                with self.assertRaises(shared.StoreBusy):
                    with shared.locked(self.root / ".gc.lock", timeout=0):
                        pass
                unlink(path, *args, **kwargs)
                raise OSError("simulated interruption")
            return unlink(path, *args, **kwargs)

        with patch.object(shared, "ROOT", self.root), patch.dict(
                os.environ, {"FULLMAG_SHARED_BACKEND_STORE": str(self.root)}), patch.object(Path, "unlink", interrupt):
            with self.assertRaisesRegex(OSError, "simulated interruption"):
                backend._remove_shared_candidate(candidate)
        self.assertFalse((candidate / "bin/worker").exists())
        self.assertTrue((candidate / backend.PACKAGE_CANDIDATE_MARKER).exists())
        self.assertEqual(self.run_gc()["gc_action"], "scanned")

    def test_interrupted_backup_retirement_still_invalidates_gc(self):
        import backend_dev as backend

        control = self.root / "control"
        name = ".backend-package-backup-fixture"
        _, tombstone, _ = backend._retirement_target_paths(control, "backup", name)
        tombstone.mkdir(parents=True)
        link = tombstone / "payload"
        os.link(self.root / "0/bin/worker", link)
        self.assertEqual(self.run_gc()["gc_action"], "scanned")

        def interrupt(*args, **kwargs):
            with self.assertRaises(shared.StoreBusy):
                with shared.locked(self.root / ".gc.lock", timeout=0):
                    pass
            link.unlink()
            raise OSError("simulated interruption")

        document = {"backup_name": name, "target_kind": "backup", "state": "retiring"}
        with patch.object(shared, "ROOT", self.root), patch.dict(
                os.environ, {"FULLMAG_SHARED_BACKEND_STORE": str(self.root)}), patch.object(
                    backend, "_validate_retirement_archive"), patch.object(
                    backend, "_retire_tombstone_payload", interrupt):
            with self.assertRaisesRegex(OSError, "simulated interruption"):
                backend._resume_retirement_intent(self.root / "output", control, document)
        self.assertFalse(link.exists())
        self.assertEqual(self.run_gc()["gc_action"], "scanned")

    def test_failed_or_untrusted_marker_never_skips_verification(self):
        with patch.object(shared.os, "setxattr", side_effect=OSError):
            self.assertFalse(self.run_gc()["gc_recorded"])
        self.assertEqual(self.run_gc()["gc_action"], "scanned")
        with patch.object(shared.os, "getxattr", return_value=b"invalid"):
            self.assertEqual(self.run_gc()["gc_action"], "scanned")
        with patch.object(shared.os, "getxattr", side_effect=OSError):
            self.assertEqual(self.run_gc()["gc_action"], "scanned")
        other = shared.Store(self.root, reference_index=False)
        self.assertEqual(other.collect(automatic=True, bounded=True)["gc_action"], "scanned")

    def test_preview_cannot_ack_apply_and_manual_always_checks(self):
        self.assertEqual(self.run_gc(preview=True, max_entries=0)["gc_action"], "scanned")
        self.assertEqual(self.run_gc(preview=True, max_entries=0)["gc_action"], "coalesced")
        self.assertEqual(len(self.run_gc(max_entries=0)["evicted"]), 1)
        self.assertEqual((self.root / "0/bin/worker").read_bytes(), b"binary")
        self.assertEqual(self.run_gc(max_entries=0)["gc_action"], "coalesced")
        with patch.object(shared, "_gc_stamp", wraps=shared._gc_stamp) as stamp:
            self.store.collect(bounded=True, max_entries=0)
            self.assertEqual(stamp.call_count, 2)

    def test_event_paths_still_reject_links_at_every_depth(self):
        nested = self.root / "one" / "two" / "three"
        nested.mkdir(parents=True)
        for directory in (nested, nested.parent, nested.parent.parent):
            alias = directory.with_name("alias")
            alias.symlink_to(directory, target_is_directory=True)
            with self.assertRaises(shared.StoreError):
                shared.safe_path(alias / nested.relative_to(directory), directory=True)
        (self.root / "maintenance-v1").symlink_to(nested, target_is_directory=True)
        with self.assertRaises(shared.StoreError):
            self.run_gc(preview=True)

    def test_completed_retry_probe_cannot_replay_or_overlook_a_journal(self):
        self.assertTrue(self.run_gc()["gc_recorded"])
        def probe():
            return self.store.completed_automatic(max_entries=8, max_bytes=64 * 1024**3, preview=False)
        self.assertEqual(probe()["gc_action"], "coalesced")
        journal = shared._intent_path(self.root)
        for path in (journal, journal.with_suffix(".pending"), self.root / "staging" / "unknown"):
            path.write_bytes(b"evidence")
            self.assertIsNone(probe())
            self.assertEqual(path.read_bytes(), b"evidence")
            path.unlink()

    def test_partial_batch_and_busy_claim_do_not_complete_the_event(self):
        self.publish(1)
        self.publish(2)
        with self.store.claim({"n": 0}):
            with self.assertRaises(shared.StoreBusy):
                self.run_gc(max_entries=0)
        self.assertEqual(self.run_gc(max_entries=0)["state"], "deferred-busy")
        self.assertEqual(len(self.run_gc(max_entries=0)["evicted"]), 1)
        self.assertEqual(self.run_gc(max_entries=0)["gc_action"], "coalesced")
        self.assertEqual([(self.root / str(i) / "bin/worker").read_bytes() for i in range(3)], [b"binary"]*3)

    def test_unchanged_requests_do_not_read_any_payload_or_walk_the_tree(self):
        for index in range(1, 4):
            candidate = self.root / str(index)
            with self.store.claim({"n": index}) as entry:
                entry.publish(candidate, payload(candidate, bytes([index]) * 1024**2))
        options = dict(preview=True, max_entries=0)
        before = shared._gc_stamp(self.root)
        with patch.object(shared, "_gc_stamp", wraps=shared._gc_stamp) as stamp:
            for index in range(32):
                result = self.run_gc(**options)
                self.assertEqual(result["gc_action"], "scanned" if index == 0 else "coalesced")
            self.assertEqual(stamp.call_count, 2)
        with patch.object(shared.Entry, "read", side_effect=AssertionError("unexpected package read")):
            self.assertEqual(self.run_gc(**options)["gc_action"], "coalesced")
        self.assertEqual(shared._gc_stamp(self.root), before)
        for index in range(1, 4):
            self.assertEqual((self.root / str(index) / "bin/worker").read_bytes(), bytes([index]) * 1024**2)

    def test_release_during_scan_is_not_acknowledged(self):
        original = shared._gc_stamp
        def release(*args, **kwargs):
            shared.links_changed(self.root)
            return original(*args, **kwargs)
        with patch.object(shared, "_gc_stamp", release):
            self.assertFalse(self.run_gc()["gc_recorded"])
        self.assertEqual(self.run_gc()["gc_action"], "scanned")

    def test_death_during_leader_scan_releases_lock_without_ack(self):
        ctx = mp.get_context("fork")
        ready = ctx.Event()
        def block():
            def stop(*args, **kwargs):
                ready.set()
                time.sleep(30)
            with patch.object(shared, "_gc_stamp", stop):
                self.run_gc()
        child = ctx.Process(target=block)
        child.start()
        try:
            self.assertTrue(ready.wait(5))
            with patch.object(shared, "_gc_stamp", side_effect=AssertionError("second leader")):
                with self.assertRaises(shared.StoreBusy):
                    self.run_gc()
        finally:
            child.kill()
            child.join(5)
        self.assertEqual(self.run_gc()["gc_action"], "scanned")
        self.assertEqual(self.run_gc()["gc_action"], "coalesced")


class SharedStoreTests(unittest.TestCase):
    @unittest.skipUnless(sys.platform.startswith("linux"), "Linux descriptor and mount contracts")
    def test_fifty_retirements_keep_one_pinned_publisher_and_no_unaccounted_payload(self):
        import backend_group_retirement as retirement
        import backend_storage_inventory as inventory

        with tempfile.TemporaryDirectory() as temporary:
            base = Path(temporary)
            archive, root = base / "control", base / "store"
            archive.mkdir()
            root.mkdir()
            store = shared.Store(root)

            def publish(group, identity):
                with store.claim(identity) as entry:
                    receipt = payload(group, identity["source"].encode() * 2048)
                    receipt["shared_package"] = {"schema": shared.SCHEMA, "key": entry.key,
                                                 "inputs": identity, "reuse": "publisher"}
                    entry.publish(group, receipt)

            pinned = {"source": "active"}
            neighbor = root / "groups" / ("a" * 64)
            publish(neighbor, pinned)
            original = neighbor / "bin/worker"
            inode = original.stat().st_ino
            store.collect(max_entries=0, bounded=True)
            stable = inventory.scan_tree(root)
            for cycle in range(50):
                key = f"{cycle:064x}"
                group = root / "groups" / key
                marker = group / retirement.MARKER
                marker.parent.mkdir(parents=True)
                marker.write_text(json.dumps(dict(schema="fullmag.backend-build-cache-owner.v2",
                    state="owned", unit_key=key, owner_id=key, role="package",
                    volume_name="packages", uid=65532, gid=65532)))
                publish(group, {"source": str(cycle)})
                rollback = group / ".development/backups/old"
                rollback.mkdir(parents=True)
                with store.claim(pinned) as entry:
                    entry.restore(rollback, entry.lookup_exact())
                    self.assertTrue(original.samefile(rollback / "bin/worker"))
                result = store.collect(max_entries=0, bounded=True, automatic=True)
                self.assertEqual(len(result["indexed"]), 1)
                with store.claim(pinned):
                    retired = retirement.retire(root, [key], "packages", archive)
                    self.assertEqual(retired["groups"][0]["state"], "removed")
                collected = store.collect(max_entries=0, bounded=True, automatic=True)
                self.assertEqual(store.collect(max_entries=0, bounded=True, automatic=True)["gc_action"], "coalesced")
                self.assertEqual(collected["released_references"], result["indexed"])
                self.assertEqual(collected["staging_retained"], [])
                self.assertEqual(original.stat().st_ino, inode)
                self.assertEqual(original.read_bytes(), b"active" * 2048)
                scan = inventory.scan_tree(root)
                self.assertEqual(scan["quality"], "stable")
                self.assertEqual(set(scan["groups"]), {neighbor.name})
                self.assertEqual(scan["unknown_bytes"], 0)
                # Empty v1 lock inodes and protected retirement records are
                # deliberately kept and must be counted separately.
                self.assertEqual(scan["allocated_unique_bytes"], stable["allocated_unique_bytes"])
                self.assertEqual(scan["inode_count"], stable["inode_count"] + cycle + 1)
                self.assertEqual(len(list(archive.iterdir())), cycle + 1)

    def test_equal_inputs_share_files_and_have_single_writer(self):
        with tempfile.TemporaryDirectory() as temporary:
            root = Path(temporary)
            store = root / "store"
            store.mkdir()
            shared.Store(store)
            counter = root / "builds"
            context = mp.get_context("fork")
            processes = [context.Process(target=concurrent_builder, args=(store, {"source": "same"}, root / f"group{i}", counter)) for i in range(3)]
            for process in processes:
                process.start()
            for process in processes:
                process.join(10)
                self.assertEqual(process.exitcode, 0)
            self.assertEqual(counter.read_text(), "build\n")
            self.assertEqual(len({(root / f"group{i}/bin/worker").stat().st_ino for i in range(3)}), 1)

    def test_different_inputs_do_not_serialize_builds(self):
        with tempfile.TemporaryDirectory() as temporary:
            store = shared.Store(temporary)
            with store.claim({"source": "a"}, timeout=0):
                with store.claim({"source": "b"}, timeout=0):
                    pass
                with self.assertRaises(shared.StoreError):
                    with store.claim({"source": "a"}, timeout=0):
                        pass

    def test_eviction_preserves_current_and_rollback_hardlinks(self):
        with tempfile.TemporaryDirectory() as temporary:
            root = Path(temporary)
            store = shared.Store(root)
            candidate = root / "group"
            receipt = payload(candidate)
            with store.claim({"source": "a"}) as entry:
                entry.publish(candidate, receipt)
                restored = root / "rollback"
                restored.mkdir()
                entry.restore(restored, entry.read())
            result = store.collect(max_entries=0)
            self.assertEqual(len(result["evicted"]), 1)
            self.assertEqual((candidate / "bin/worker").read_bytes(), b"binary")
            self.assertEqual((restored / "bin/worker").read_bytes(), b"binary")
            self.assertEqual((candidate / "bin/worker").stat().st_nlink, 2)

    def test_disabling_reference_index_preserves_v1_limits_and_existing_proofs(self):
        with tempfile.TemporaryDirectory() as temporary:
            root = Path(temporary)
            store = shared.Store(root)
            a, b = {"source": "a"}, {"source": "b"}
            for identity in (a, b):
                group = root / identity["source"]
                with store.claim(identity) as entry:
                    receipt = payload(group)
                    receipt["shared_package"] = {"schema": shared.SCHEMA, "key": entry.key,
                                                 "inputs": identity, "reuse": "publisher"}
                    entry.publish(group, receipt)
            self.assertEqual(store.collect(max_entries=1, bounded=True)["indexed"], [shared.key_for(a)])
            legacy = shared.Store(root, reference_index=False)
            with legacy.claim(a) as entry:
                self.assertIsNone(entry.lookup_exact())
            with legacy.claim(b) as entry:
                self.assertIsNotNone(entry.lookup_exact())
            result = legacy.collect(max_entries=0, bounded=True)
            self.assertEqual(result["evicted"], [shared.key_for(b)])
            self.assertEqual(result["indexed"], [])
            with store.claim(a) as entry:
                self.assertIsNotNone(entry.lookup_exact())
            for name in ("a", "b"):
                self.assertEqual((root / name / "bin/worker").read_bytes(), b"binary")

    def test_managed_eviction_preserves_exact_lookup_without_copy_or_group_access(self):
        with tempfile.TemporaryDirectory() as temporary:
            root = Path(temporary)
            store = shared.Store(root)
            a, b = {"source": "a"}, {"source": "b"}
            for identity in (a, b):
                group = root / identity["source"]
                with store.claim(identity) as entry:
                    receipt = payload(group)
                    receipt["shared_package"] = {"schema": shared.SCHEMA, "key": entry.key,
                                                 "inputs": identity, "reuse": "publisher"}
                    entry.publish(group, receipt)
            original = root / "a/bin/worker"
            links = original.stat().st_nlink
            result = store.collect(max_entries=1, bounded=True)
            self.assertEqual(result["indexed"], [shared.key_for(a)])
            self.assertEqual(original.stat().st_nlink, links)
            self.assertFalse((root / "artifacts" / shared.key_for(a)).exists())
            with store.claim(a) as entry:
                self.assertIsNone(entry.read())
                restored = root / "new"
                restored.mkdir()
                entry.restore(restored, entry.lookup_exact())
                self.assertTrue(original.samefile(restored / "bin/worker"))
                with self.assertRaises(shared.StoreBusy):
                    store.collect(bounded=True)
            original.unlink()
            self.assertFalse(store.collect(bounded=True)["released_references"])
            (restored / "bin/worker").unlink()
            self.assertEqual(store.collect(bounded=True)["released_references"], [shared.key_for(a)])
            with store.claim(a) as entry:
                self.assertIsNone(entry.lookup_exact())

    def test_bounded_gc_prefers_unlinked_payload_and_hashes_only_evictions(self):
        with tempfile.TemporaryDirectory() as temporary:
            root = Path(temporary)
            store = shared.Store(root)
            for name in ("pinned", "free"):
                with store.claim({"source": name}) as entry:
                    entry.publish(root / name, payload(root / name))
            (root / "free/bin/worker").unlink()
            with patch.object(shared, "_verify", wraps=shared._verify) as verify:
                store.collect(bounded=True)
                verify.assert_not_called()
                result = store.collect(max_entries=1, bounded=True)
                self.assertEqual(result["evicted"], [entry.key])
                self.assertEqual(verify.call_count, 1)
            self.assertEqual((root / "pinned/bin/worker").stat().st_nlink, 2)

    def test_preview_yields_to_an_active_reader_before_any_scan(self):
        with tempfile.TemporaryDirectory() as root:
            store = shared.Store(root)
            with store.claim({"source": "active"}), patch.object(shared, "_gc_stamp") as scan:
                with self.assertRaises(shared.StoreBusy):
                    store.collect(bounded=True, preview=True)
                scan.assert_not_called()

    def test_short_gc_fence_does_not_incur_a_full_backoff_on_first_contention(self):
        with tempfile.TemporaryDirectory() as root:
            store = shared.Store(root)
            fence = shared.locked(Path(root) / ".gc.lock", timeout=0)
            fence.__enter__()
            with patch.object(shared.time, "sleep", side_effect=lambda delay: fence.__exit__(None, None, None)) as sleep:
                with store.claim({"source": "same"}, timeout=2):
                    pass
                self.assertLessEqual(sleep.call_args.args[0], 0.005)

    def test_preview_verifies_candidates_without_creating_an_index_or_detaching(self):
        with tempfile.TemporaryDirectory() as temporary:
            root = Path(temporary)
            store = shared.Store(root)
            for i in range(3):
                with store.claim({"source": str(i)}) as entry:
                    entry.publish(root / str(i), payload(root / str(i)))
            def snapshot():
                return {p.relative_to(root): (p.stat().st_ino, p.stat().st_nlink, p.stat().st_ctime_ns)
                        for p in root.rglob("*")}
            before = snapshot()
            with patch.object(shared, "_verify", wraps=shared._verify) as verify:
                result = store.collect(max_entries=0, bounded=True, preview=True)
                self.assertEqual(verify.call_count, shared.GC_BATCH)
            self.assertEqual(snapshot(), before)
            self.assertEqual(result["state"], "no-op")
            self.assertEqual(result["evicted"], [])
            self.assertEqual(result["released_references"], [])
            self.assertEqual(result["cache_logical_bytes"], 3 * len(b"binary"))
            self.assertTrue(result["preview"]["more"])
            applied = store.collect(max_entries=0, bounded=True)
            self.assertEqual(result["preview"]["evictions"], applied["evicted"])
            self.assertEqual(result["preview"]["remaining_bytes"], applied["cache_logical_bytes"])

    def test_preview_never_initializes_an_absent_store_or_missing_lock(self):
        with tempfile.TemporaryDirectory() as temporary:
            root = Path(temporary)
            with self.assertRaises(FileNotFoundError):
                shared.Store(root, existing_only=True)
            self.assertEqual(list(root.iterdir()), [])
            shared.Store(root)
            with self.assertRaises(FileNotFoundError):
                shared.Store(root, existing_only=True).collect(bounded=True, preview=True)
            self.assertFalse((root / ".gc.lock").exists())
            self.assertFalse((root / "maintenance-v1").exists())

    def test_preview_preserves_a_releasable_reference(self):
        with tempfile.TemporaryDirectory() as temporary:
            root = Path(temporary)
            store = shared.Store(root)
            identity = {"source": "a"}
            with store.claim(identity) as entry:
                receipt = payload(root / "a")
                receipt["shared_package"] = {"schema": shared.SCHEMA, "key": entry.key,
                                             "inputs": identity, "reuse": "publisher"}
                entry.publish(root / "a", receipt)
            result = store.collect(max_entries=0, bounded=True, preview=True)
            self.assertEqual(result["preview"]["index"], [entry.key])
            self.assertEqual(result["indexed"], [])
            store.collect(max_entries=0, bounded=True)
            (root / "a/bin/worker").unlink()
            observed = store.collect(bounded=True, preview=True)
            self.assertEqual(observed["preview"]["releases"], [entry.key])
            self.assertEqual(observed["released_references"], [])
            with store.claim(identity) as claimed:
                self.assertIsNotNone(claimed.lookup_exact())

    def test_bounded_gc_defers_more_than_one_batch_and_checks_inventory(self):
        with tempfile.TemporaryDirectory() as temporary:
            root = Path(temporary)
            store = shared.Store(root)
            for i in range(3):
                with store.claim({"source": str(i)}) as entry:
                    entry.publish(root / str(i), payload(root / str(i)))
            result = store.collect(max_entries=0, bounded=True)
            self.assertEqual(result["state"], "deferred-busy")
            self.assertEqual(len(result["evicted"]), 2)
            result = store.collect(max_entries=0, bounded=True)
            self.assertEqual(len(result["evicted"]), 1)
            with store.claim({"source": "x"}) as entry:
                entry.publish(root / "final", payload(root / "final"))
                (entry.path / "foreign").touch()
            with self.assertRaises(shared.StoreError):
                store.collect(bounded=True)

    def test_gc_refuses_active_publishers_without_deleting(self):
        with tempfile.TemporaryDirectory() as temporary:
            store = shared.Store(temporary)
            with store.claim({"source": "a"}):
                with self.assertRaises(shared.StoreError):
                    store.collect(max_entries=0)

    def test_gc_allows_claims_while_hashing_but_fences_detach_and_unlink(self):
        with tempfile.TemporaryDirectory() as temporary:
            root = Path(temporary)
            store = shared.Store(root)
            with store.claim({"source": "a"}) as entry:
                entry.publish(root / "group", payload(root / "group"))
            original_verify = shared._verify
            original_rename = shared.os.rename
            original_purge = shared._purge_gc
            observations = []

            def verify(*args, **kwargs):
                with store.claim({"source": "other"}, timeout=0):
                    observations.append("hash")
                return original_verify(*args, **kwargs)

            def rename(*args):
                # An old image uses this same global SH fence before claiming a key.
                with self.assertRaises(shared.StoreBusy):
                    with shared.locked(root / ".gc.lock", exclusive=False, timeout=0):
                        pass
                observations.append("detach")
                return original_rename(*args)

            def remove(*args, **kwargs):
                with self.assertRaises(shared.StoreBusy):
                    with store.claim({"source": "a"}, timeout=0):
                        pass
                observations.append("unlink")
                return original_purge(*args, **kwargs)

            with patch.object(shared, "_verify", verify), patch.object(shared.os, "rename", rename), \
                    patch.object(shared, "_purge_gc", remove):
                self.assertEqual(store.collect()["evicted"], [])
                self.assertEqual(store.collect(max_entries=0)["evicted"], [entry.key])
            self.assertEqual(observations, ["hash", "hash", "detach", "unlink"])
            self.assertEqual((root / "group/bin/worker").read_bytes(), b"binary")

    def test_gc_defers_if_a_legacy_reader_remains_after_validation(self):
        from contextlib import ExitStack
        with tempfile.TemporaryDirectory() as temporary, ExitStack() as owners:
            root = Path(temporary)
            store = shared.Store(root)
            with store.claim({"source": "a"}) as entry:
                entry.publish(root / "group", payload(root / "group"))
            original = shared.Entry.read
            acquired = []

            def retain_read_lock(current):
                result = original(current)
                owners.enter_context(shared.locked(root / ".gc.lock", exclusive=False, timeout=0))
                acquired.append(current.key)
                return result

            with patch.object(shared.Entry, "read", retain_read_lock):
                with self.assertRaises(shared.StoreBusy):
                    store.collect(max_entries=0)
            self.assertEqual(acquired, [entry.key])
            self.assertIsNotNone(entry.read())
            self.assertEqual(list((root / "staging").iterdir()), [])

    def test_gc_invalidates_entire_eviction_plan_on_any_changed_input(self):
        for change in ("bytes", "metadata", "link", "restore_links", "manifest", "extra", "package"):
            with self.subTest(change=change), tempfile.TemporaryDirectory() as temporary:
                root = Path(temporary)
                store = shared.Store(root)
                for name in ("old", "new"):
                    with store.claim({"source": name}) as entry:
                        entry.publish(root / name, payload(root / name))
                originals = set((root / "artifacts").iterdir())
                original = shared.Entry.read
                changed = []

                def mutate_after_read(current):
                    result = original(current)
                    if current.key != entry.key or changed:
                        return result
                    changed.append(current.key)
                    target = entry.path / "bin/worker"
                    info = target.stat()
                    if change == "bytes":
                        time.sleep(0.01)
                        target.chmod(0o755)
                        target.write_bytes(b"edited")
                        target.chmod(0o555)
                        os.utime(target, ns=(info.st_atime_ns, info.st_mtime_ns))
                    elif change == "metadata":
                        target.chmod(0o511)
                    elif change in {"link", "restore_links"}:
                        time.sleep(0.01)
                        os.link(target, root / "extra-link")
                        if change == "restore_links":
                            (root / "extra-link").unlink()
                    elif change == "manifest":
                        manifest = entry.path / "manifest.json"
                        new_file = root / "replacement"
                        new_file.write_bytes(manifest.read_bytes())
                        os.replace(new_file, manifest)
                    elif change == "extra":
                        (entry.path / "foreign").write_bytes(b"retain")
                    else:
                        with store.claim({"source": "concurrent"}, timeout=0) as extra:
                            extra.publish(root / "extra", payload(root / "extra"))
                    return result

                with patch.object(shared.Entry, "read", mutate_after_read):
                    with self.assertRaises(shared.StoreBusy):
                        store.collect(max_entries=0)
                self.assertEqual(changed, [entry.key])
                if change == "package":
                    key = shared.key_for({"source": "concurrent"})
                    self.assertTrue((root / "artifacts" / key).exists())
                self.assertTrue(originals.issubset(set((root / "artifacts").iterdir())))
                self.assertEqual(list((root / "staging").iterdir()), [])

    def test_gc_expired_metadata_check_defers_before_first_rename(self):
        with tempfile.TemporaryDirectory() as temporary:
            root = Path(temporary)
            store = shared.Store(root)
            with store.claim({"source": "a"}) as entry:
                entry.publish(root / "group", payload(root / "group"))
            with patch.object(shared, "GC_RECHECK_SECONDS", 0, create=True):
                with self.assertRaises(shared.StoreBusy):
                    store.collect(max_entries=0)
            self.assertIsNotNone(entry.read())
            self.assertEqual(list((root / "staging").iterdir()), [])

    def test_gc_syncs_detach_and_fences_ready_package_republication_through_unlink(self):
        with tempfile.TemporaryDirectory() as temporary:
            root = Path(temporary)
            store = shared.Store(root)
            ready = root / "ready"
            receipt = payload(ready)
            with store.claim({"source": "a"}) as entry:
                entry.publish(ready, receipt)
            original_purge = shared._purge_gc
            original_sync = shared.fsync_dir
            synced = []

            def sync(directory):
                with self.assertRaises(shared.StoreBusy):
                    with shared.locked(root / ".gc.lock", exclusive=False, timeout=0):
                        pass
                synced.append(directory)
                return original_sync(directory)

            def remove(base, intent, **kwargs):
                retired = root / "staging" / intent["retired"]
                self.assertEqual(synced, [root / "maintenance-v1", root / "artifacts", root / "staging"])
                self.assertTrue((ready / "bin/worker").samefile(retired / "bin/worker"))
                # A legacy recovery hashes the same inode and checks ctime.
                # It must start after the last GC hardlink is unlinked.
                with self.assertRaises(shared.StoreBusy):
                    with store.claim({"source": "a"}, timeout=0):
                        pass
                return original_purge(base, intent, **kwargs)

            with patch.object(shared, "fsync_dir", sync), patch.object(shared, "_purge_gc", remove):
                self.assertEqual(store.collect(max_entries=0)["evicted"], [entry.key])
            self.assertEqual(synced[-1], root / "maintenance-v1")
            with store.claim({"source": "a"}, timeout=0) as replacement:
                self.assertIsNone(replacement.read())
                replacement.publish(ready, receipt)
                self.assertIsNotNone(replacement.read())
                self.assertTrue((ready / "bin/worker").samefile(replacement.path / "bin/worker"))
            self.assertEqual((ready / "bin/worker").read_bytes(), b"binary")
            self.assertEqual(list((root / "staging").iterdir()), [])

    def test_gc_detects_corrupt_payload_without_an_active_claim(self):
        with tempfile.TemporaryDirectory() as temporary:
            root = Path(temporary)
            store = shared.Store(root)
            for name in ("old", "new"):
                with store.claim({"source": name}) as entry:
                    entry.publish(root / name, payload(root / name))
            originals = set((root / "artifacts").iterdir())
            target = entry.path / "bin/worker"
            target.chmod(0o755)
            target.write_bytes(b"edited")
            target.chmod(0o555)
            with self.assertRaisesRegex(shared.StoreError, "content hash"):
                store.collect(max_entries=0)
            self.assertEqual(originals, set((root / "artifacts").iterdir()))
            self.assertEqual(list((root / "staging").iterdir()), [])

    def test_dead_publisher_releases_kernel_lock(self):
        with tempfile.TemporaryDirectory() as temporary:
            shared.Store(temporary)
            context = mp.get_context("fork")
            ready = context.Event()
            process = context.Process(target=hold_claim, args=(temporary, ready))
            process.start()
            self.assertTrue(ready.wait(5))
            process.terminate()
            process.join(5)
            with shared.Store(temporary).claim({"source": "same"}, timeout=0) as entry:
                self.assertIsNone(entry.read())

    def test_corruption_unrecorded_files_and_links_fail_closed(self):
        for corruption in ("bytes", "foreign", "symlink"):
            with self.subTest(corruption=corruption), tempfile.TemporaryDirectory() as temporary:
                root = Path(temporary)
                store = shared.Store(root)
                receipt = payload(root / "group")
                with store.claim({"source": "a"}) as entry:
                    entry.publish(root / "group", receipt)
                    target = entry.path / "bin/worker"
                    if corruption == "bytes":
                        target.chmod(0o755)
                        target.write_bytes(b"broken")
                        target.chmod(0o555)
                    elif corruption == "foreign":
                        (entry.path / "foreign").write_bytes(b"retain")
                    else:
                        target.unlink()
                        target.symlink_to(root / "group/bin/worker")
                    with self.assertRaises(shared.StoreError):
                        entry.read()
                    with self.assertRaises(shared.StoreError):
                        store.collect(max_entries=0)
                    self.assertTrue(entry.path.exists())

    def test_only_single_private_files_may_be_sealed(self):
        for mode in (0o755, 0o500, 0o4555):
            with self.subTest(mode=mode), tempfile.TemporaryDirectory() as temporary:
                root = Path(temporary)
                store = shared.Store(root)
                receipt = payload(root / "group")
                source = root / "group/bin/worker"
                source.chmod(mode)
                os.link(source, root / "foreign")
                with store.claim({"source": "a"}) as entry, self.assertRaises(shared.StoreError):
                    entry.publish(root / "group", receipt)
                self.assertEqual((root / "foreign").stat().st_mode & 0o7777, mode)
                self.assertIsNone(entry.read())

    def test_republication_never_chmods_a_sealed_inode(self):
        with tempfile.TemporaryDirectory() as temporary:
            root = Path(temporary)
            store = shared.Store(root)
            receipt = payload(root / "group")
            source = root / "group/bin/worker"
            source.chmod(0o555)
            os.link(source, root / "rollback")
            with store.claim({"source": "a"}) as entry, \
                    patch.object(os, "chmod", side_effect=AssertionError("chmod")), \
                    patch.object(os, "fchmod", side_effect=AssertionError("fchmod")):
                entry.publish(root / "group", receipt)
                self.assertTrue(source.samefile(entry.path / "bin/worker"))
                self.assertEqual(entry.read()["receipt"], receipt)

    def test_stable_descriptor_retry_rejects_replaced_or_continuously_changing_inode(self):
        for action in ("restore-gc", "replace", "mode", "churn"):
            with self.subTest(action=action), tempfile.TemporaryDirectory() as temporary:
                root = Path(temporary)
                record = payload(root)["artifacts"][0]
                source = root / "bin/worker"
                source.chmod(0o555)
                original = shared.hashlib.sha256
                calls = []
                def sha256():
                    calls.append(action)
                    if action == "churn":
                        os.link(source, root / f"link{len(calls)}")
                    elif action == "restore-gc":
                        if len(calls) == 1:
                            os.link(source, root / "restore")
                        elif len(calls) == 2:
                            (root / "restore").unlink()
                    elif action == "mode":
                        source.chmod(0o500)
                    else:
                        replacement = root / "replacement"
                        replacement.write_bytes(b"binary")
                        replacement.chmod(0o555)
                        os.replace(replacement, source)
                    return original()
                with patch.object(shared.hashlib, "sha256", side_effect=sha256):
                    if action == "restore-gc":
                        shared._verify(source, record, sealed=True)
                        self.assertEqual(len(calls), 3)
                    else:
                        with self.assertRaises(shared.StoreError):
                            shared._verify(source, record, sealed=True)
                        self.assertLessEqual(len(calls), 3)

    @unittest.skipUnless(hasattr(os, "fork"), "Linux publisher crash recovery")
    def test_interrupted_links_resume_only_the_pinned_generation(self):
        for fault in ("none", "foreign", "substituted", "other-group", "manifest", "same-stage-copy"):
            with self.subTest(fault=fault), tempfile.TemporaryDirectory() as temporary:
                root = Path(temporary)
                store = shared.Store(root)
                receipt = payload(root / "group")
                identity = {"source": "a"}
                link = os.link

                def interrupt(*args, **kwargs):
                    link(*args, **kwargs)
                    if "dst_dir_fd" not in kwargs:
                        os._exit(73)

                child = os.fork()
                if child == 0:
                    try:
                        with store.claim(identity) as entry, patch.object(os, "link", interrupt):
                            entry.publish(root / "group", receipt)
                    finally:
                        os._exit(74)
                self.assertEqual(os.waitstatus_to_exitcode(os.waitpid(child, 0)[1]), 73)
                stage, = (root / "staging").iterdir()
                worker = stage / "bin/worker"
                self.assertTrue(worker.samefile(root / "group/bin/worker"))
                with self.assertRaisesRegex(shared.StoreError, "staging"):
                    store.collect(max_entries=0, bounded=True)
                candidate = root / "group"
                if fault == "foreign":
                    (stage / "bin/foreign").write_bytes(b"keep")
                elif fault == "substituted":
                    worker.unlink()
                    worker.write_bytes(b"binary")
                    worker.chmod(0o555)
                elif fault == "other-group":
                    candidate = root / "other"
                    payload(candidate)
                elif fault == "manifest":
                    (stage / "manifest.json").write_bytes(b"{}")
                elif fault == "same-stage-copy":
                    stage.rename(root / "saved")
                    stage.mkdir(mode=0o700)
                    for item in (root / "saved").iterdir():
                        item.rename(stage / item.name)
                with store.claim(identity) as entry:
                    self.assertIsNone(entry.read())
                    if fault == "none":
                        entry.publish(candidate, receipt)
                        self.assertEqual(entry.read()["receipt"], receipt)
                        self.assertEqual(list((root / "staging").iterdir()), [])
                    else:
                        with self.assertRaises(shared.StoreError):
                            entry.publish(candidate, receipt)
                        self.assertTrue(stage.is_dir())
                        self.assertIsNone(entry.read())
                        self.assertEqual(worker.read_bytes(), b"binary")
                        if fault == "foreign":
                            self.assertEqual((stage / "bin/foreign").read_bytes(), b"keep")
                if fault == "none":
                    self.assertEqual(len(store.collect(max_entries=0, bounded=True)["evicted"]), 1)
                self.assertEqual((root / "group/bin/worker").read_bytes(), b"binary")

    def test_anonymous_manifest_retry_and_prebuild_rejection(self):
        with tempfile.TemporaryDirectory() as temporary:
            root = Path(temporary)
            store = shared.Store(root)
            receipt = payload(root / "group")
            with store.claim({"source": "a"}) as entry:
                with self.assertRaises(shared.StoreError):
                    entry.publish(root / "group", dict(receipt, huge="x" * 8 * 1024**2))
                self.assertEqual(list((root / "staging").iterdir()), [])
                with patch.object(os, "link", side_effect=OSError("disk full")), self.assertRaises(OSError):
                    entry.publish(root / "group", receipt)
                stage, = (root / "staging").iterdir()
                self.assertEqual(list(stage.iterdir()), [])
                with self.assertRaisesRegex(shared.StoreError, "original ready producer"):
                    entry.require_publication_slot()
                entry.publish(root / "group", receipt)
                self.assertEqual(entry.read()["receipt"], receipt)
                entry.require_publication_slot()

    def test_failed_publication_keeps_unknown_siblings(self):
        with tempfile.TemporaryDirectory() as temporary:
            root = Path(temporary)
            store = shared.Store(root)
            receipt = payload(root / "group")

            def reject(stage, target):
                (stage / "bin/keep").write_bytes(b"unowned")
                raise OSError("disk full")

            with store.claim({"source": "a"}) as entry, patch.object(os, "rename", reject):
                with self.assertRaises((OSError, shared.StoreError)):
                    entry.publish(root / "group", receipt)
                self.assertIsNone(entry.read())
                stage, = (root / "staging").iterdir()
                self.assertEqual((stage / "bin/keep").read_bytes(), b"unowned")

    def test_interrupted_publish_never_exposes_partial_entry(self):
        with tempfile.TemporaryDirectory() as temporary:
            root = Path(temporary)
            store = shared.Store(root)
            receipt = payload(root / "group")
            with store.claim({"source": "a"}) as entry:
                with patch.object(shared.os, "rename", side_effect=OSError("disk full")):
                    with self.assertRaises(OSError):
                        entry.publish(root / "group", receipt)
                self.assertIsNone(entry.read())
                self.assertEqual(list((root / "staging").iterdir()), [])
                self.assertEqual((root / "group/bin/worker").read_bytes(), b"binary")

    def test_interrupted_journal_publish_retries_only_verified_pending_intent(self):
        for fault in ("valid", "corrupt", "moved", "unknown-staging"):
            with self.subTest(fault=fault), tempfile.TemporaryDirectory() as temporary:
                root = Path(temporary)
                store = shared.Store(root)
                with store.claim({"source": "a"}) as entry:
                    entry.publish(root / "group", payload(root / "group"))
                pid = os.fork()
                if not pid:
                    with patch.object(os, "replace", side_effect=lambda *args: os._exit(73)):
                        store.collect(max_entries=0, bounded=True)
                    os._exit(74)
                self.assertEqual(os.waitpid(pid, 0)[1], 73 << 8)
                pending = shared._intent_path(root).with_suffix(".pending")
                self.assertTrue(pending.is_file())
                if fault == "corrupt":
                    pending.write_bytes(b"{}")
                elif fault == "moved":
                    entry.path.rename(root / "held")
                elif fault == "unknown-staging":
                    (root / "staging" / "unknown").touch()
                if fault == "valid":
                    with self.assertRaises(shared.StoreBusy):
                        store.collect(max_entries=0, bounded=True, preview=True)
                    self.assertTrue(pending.is_file())
                    self.assertEqual(store.collect(max_entries=0, bounded=True)["evicted"], [entry.key])
                    self.assertFalse(pending.exists())
                else:
                    with self.assertRaises(shared.StoreError):
                        store.collect(max_entries=0, bounded=True)
                    self.assertTrue(pending.exists())
                self.assertEqual((root / "group/bin/worker").read_bytes(), b"binary")

    def test_gc_reuses_only_live_verified_ctime_and_rejects_late_payload_changes(self):
        import backend_group_retirement as retirement
        for change in (False, True):
            with self.subTest(change=change), tempfile.TemporaryDirectory() as temporary:
                root = Path(temporary)
                store = shared.Store(root)
                with store.claim({"source": "a"}) as entry:
                    entry.publish(root / "group", payload(root / "group"))
                original = os.rename
                def rename(path, retired):
                    original(path, retired)
                    if change:
                        path = retired / "bin/worker"
                        before = path.stat()
                        path.chmod(0o755)
                        path.write_bytes(b"broken")
                        path.chmod(0o555)
                        os.utime(path, ns=(before.st_atime_ns, before.st_mtime_ns))
                with patch.object(os, "rename", side_effect=rename), patch.object(
                        retirement, "_file_digest", wraps=retirement._file_digest) as hashed:
                    if change:
                        with self.assertRaises(shared.StoreError):
                            store.collect(max_entries=0, bounded=True)
                        self.assertTrue(hashed.called)
                    else:
                        self.assertEqual(store.collect(max_entries=0, bounded=True)["evicted"], [entry.key])
                        hashed.assert_not_called()

    def test_explicit_producer_operation_is_required_for_shared_lookup(self):
        with tempfile.TemporaryDirectory() as temporary:
            root = Path(temporary)
            store = shared.Store(root)
            with store.claim({"source": "a"}) as entry:
                receipt = payload(root / "group")
                receipt.pop("operation", None)
                receipt["shared_package"] = {"schema": shared.SCHEMA, "key": entry.key,
                                             "inputs": entry.identity, "reuse": "publisher"}
                entry.publish(root / "group", receipt)
                with self.assertRaisesRegex(shared.StoreError, "publisher"):
                    entry.lookup_exact()

    def test_interrupted_gc_resumes_only_its_original_detached_entries(self):
        for fault in ("after-rename", "after-unlink", "new-file", "replacement", "tampered-intent"):
            with self.subTest(fault=fault), tempfile.TemporaryDirectory() as temporary:
                root = Path(temporary)
                store = shared.Store(root)
                receipt = payload(root / "group")
                with store.claim({"source": "a"}) as entry:
                    entry.publish(root / "group", receipt)
                pid = os.fork()
                if not pid:
                    unlink = os.unlink
                    rename = os.rename

                    def detach(*args, **kw):
                        rename(*args, **kw)
                        if fault == "after-rename":
                            os._exit(73)

                    def interrupt(*args, **kw):
                        unlink(*args, **kw)
                        os._exit(73)

                    with patch.object(os, "rename", detach), patch.object(os, "unlink", interrupt):
                        store.collect(max_entries=0, bounded=True)
                    os._exit(74)
                self.assertEqual(os.waitpid(pid, 0)[1], 73 << 8)
                retired, = (root / "staging").iterdir()
                if fault == "new-file":
                    (retired / "keep").write_text("unowned")
                if fault == "replacement":
                    retired.rename(root / "old")
                    retired.mkdir()
                if fault == "tampered-intent":
                    (root / "maintenance-v1/gc-detach-v1.json").write_text("{}")
                if fault in ("new-file", "replacement", "tampered-intent"):
                    with self.assertRaises(shared.StoreError):
                        store.collect(max_entries=0, bounded=True)
                    self.assertTrue(retired.exists())
                else:
                    with self.assertRaises(shared.StoreBusy):
                        store.collect(max_entries=0, bounded=True, preview=True)
                    self.assertTrue(retired.exists())
                    self.assertEqual(store.collect(max_entries=0, bounded=True)["staging_retained"], [])
                    self.assertEqual(store.collect(max_entries=0, bounded=True)["evicted"], [])
                self.assertEqual((root / "group/bin/worker").read_bytes(), b"binary")

    def test_unknown_staging_blocks_before_any_gc_mutation(self):
        with tempfile.TemporaryDirectory() as temporary:
            root = Path(temporary)
            store = shared.Store(root)
            foreign = root / "staging/evicted-unowned"
            foreign.mkdir()
            with self.assertRaises(shared.StoreError):
                store.collect(max_entries=0, bounded=True)
            self.assertTrue(foreign.is_dir())

    def test_interrupted_gc_never_exposes_a_partial_cache_key(self):
        with tempfile.TemporaryDirectory() as temporary:
            root = Path(temporary)
            store = shared.Store(root)
            receipt = payload(root / "group")
            with store.claim({"source": "a"}) as entry:
                entry.publish(root / "group", receipt)
            class SimulatedStop(BaseException):
                pass
            with patch.object(shared, "_purge_gc", side_effect=SimulatedStop()):
                with self.assertRaises(SimulatedStop):
                    store.collect(max_entries=0)
            self.assertFalse(entry.path.exists())
            self.assertEqual((root / "group/bin/worker").read_bytes(), b"binary")
            with store.claim({"source": "a"}) as entry:
                self.assertIsNone(entry.read())
                entry.publish(root / "group", receipt)
                self.assertIsNotNone(entry.read())

    def test_package_alias_must_prove_same_directory(self):
        with tempfile.TemporaryDirectory() as temporary:
            root = Path(temporary)
            store = shared.Store(root)
            group = "groups/" + "a" * 64
            package = root / group
            candidate = package / ".development/candidates/test"
            candidate.mkdir(parents=True)
            self.assertEqual(store.private_alias(package, candidate, group), candidate)
            foreign = root / "foreign"
            foreign.mkdir()
            with self.assertRaises(shared.StoreError):
                store.private_alias(foreign, foreign, group)
            with self.assertRaises(shared.StoreError):
                store.private_alias(package, candidate, "groups/../wrong")

    def test_symlink_or_hardlink_lock_is_rejected(self):
        for linked in ("symlink", "hardlink"):
            with self.subTest(linked=linked), tempfile.TemporaryDirectory() as temporary:
                root = Path(temporary)
                store = shared.Store(root)
                original = root / "original"
                original.write_text("")
                lock = root / "locks" / shared.key_for({"source": "a"})
                if linked == "symlink":
                    lock.symlink_to(original)
                else:
                    os.link(original, lock)
                with self.assertRaises((shared.StoreError, OSError)):
                    with store.claim({"source": "a"}, timeout=0):
                        pass

    def test_input_identity_separates_commit_toolchain_and_cuda(self):
        base = {"commit": "a", "toolchain": "x", "cuda": "89-real"}
        keys = {shared.key_for(base)}
        for field in base:
            keys.add(shared.key_for({**base, field: "changed"}))
        self.assertEqual(len(keys), 4)


if __name__ == "__main__":
    unittest.main()
