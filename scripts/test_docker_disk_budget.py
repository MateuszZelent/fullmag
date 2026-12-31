"""Synthetic filesystem and process tests. Never fill a device or run a container."""
import dataclasses
import errno
import multiprocessing as mp
import os
from pathlib import Path
import tempfile
import unittest
from unittest.mock import patch

import docker_disk_budget as disk

GIB = 1024**3


def policy():
    return disk.Policy(capacity_limit_bytes=200 * GIB, package_limit_bytes=100 * GIB,
                       evictable_cache_limit_bytes=60 * GIB, private_test_limit_bytes=40 * GIB,
                       min_free_bytes=32 * GIB, recovery_reserve_bytes=4 * 1024**2,
                       maintenance_parallelism=1, maintenance_io_bytes=GIB)


def capacity(free=100):
    return disk.Capacity(free_bytes=free * GIB, free_inodes=1000, used=disk.PeakBytes(0),
                         coverage="single-domain", managed_mount=True, helper_ready=True)


def attempt(name, phase="cargo", **extra):
    return disk.Attempt(name, "group-" + name, "holder-" + name, phase, **extra)


def racer(root, name, barrier, all_granted, results):
    disk.SHARED_ROOT = Path(root)
    domain = disk.Domain("engine", "store", "device", policy(), capacity)
    barrier.wait(timeout=10)
    result = disk.reserve(domain, attempt(name), "gen", disk.PeakBytes(30 * GIB))
    results.put((result.status, getattr(result, "deficit_bytes", 0)))
    # Neither a waiting client nor an active operation may hold the global lock.
    all_granted.wait(timeout=10)


class PeakTests(unittest.TestCase):
    def test_measured_cold_floor_high_percentile_and_proven_nonoverlap(self):
        cold = {"cargo": disk.PeakBytes(300), "native": disk.PeakBytes(100)}
        history = {"cargo": [disk.PeakBytes(1)], "native": [disk.PeakBytes(i) for i in range(1, 201)]}
        cargo = disk.estimate_peak("cargo", cold, history, margin_percent=10)
        native = disk.estimate_peak("native", cold, history, margin_percent=10)
        self.assertEqual(cargo.total_bytes, 300)
        self.assertEqual(native.total_bytes, 209)
        self.assertEqual(disk.combine_peaks([cargo, native]).total_bytes, 509)
        self.assertEqual(disk.combine_peaks([cargo, native], serial_proof="e" * 64).total_bytes, 300)
        with self.assertRaises(disk.BudgetError):
            disk.estimate_peak("absent", cold, history)
        with self.assertRaises(disk.BudgetError):
            disk.combine_peaks([cargo, native], serial_proof="assumed")

    def test_capacity_pressure_no_double_counting_and_pinned_floor(self):
        for usage, target, suppressed in ((139, 0, False), (159, 0, False), (160, 20, False), (180, 40, True)):
            result = disk.pressure(policy(), usage * GIB)
            self.assertEqual(result["target_recovery_bytes"], target * GIB)
            self.assertEqual(result["suppress_optional_warming"], suppressed)
        result = disk.package_floor(policy(), {"current": 50 * GIB, "rollback": 30 * GIB}, 3, 10 * GIB, GIB)
        self.assertEqual(result["deficit_bytes"], 11 * GIB)
        self.assertEqual(result["largest_protected"][0]["id"], "current")
        with self.assertRaises(disk.BudgetError):
            dataclasses.replace(policy(), min_free_bytes=31 * GIB)
        with self.assertRaises(disk.BudgetError):
            dataclasses.replace(policy(), recovery_reserve_bytes=33 * GIB)

    def test_mount_aliases_never_add_free_space_for_the_same_device(self):
        measurements = [
            disk.Location("images", "A", 111, 32),
            disk.Location("builder", "A", 110, 30),
            disk.Location("packages", "A", 110, 31),
            disk.Location("private", "B", 222, 42),
        ]
        groups = disk.group_locations(measurements)
        self.assertEqual(set(groups), {"A", "B"})
        self.assertEqual(groups["A"]["free_bytes"], 110)
        self.assertEqual(groups["A"]["free_inodes"], 30)
        with self.assertRaises(disk.BudgetError):
            disk.group_locations(measurements[:3])


@unittest.skipUnless(os.name == "posix", "guest budget decisions use flock")
class ReservationTests(unittest.TestCase):
    def setUp(self):
        temp = tempfile.TemporaryDirectory()
        self.addCleanup(temp.cleanup)
        self.root = Path(temp.name)
        patched = patch.object(disk, "SHARED_ROOT", self.root)
        patched.start()
        self.addCleanup(patched.stop)
        self.capacity = capacity()
        self.domain = disk.Domain("engine", "store", "device", policy(), lambda: self.capacity)

    def update(self, **fields):
        self.capacity = dataclasses.replace(self.capacity, **fields)

    def reserve(self, name, gib=30, **kwargs):
        return disk.reserve(self.domain, attempt(name, **kwargs), "gen", disk.PeakBytes(gib * GIB))

    def terminal(self, grant, **kwargs):
        proof = disk.TerminalProof(grant.token, grant.revision, "succeeded", "b" * 64, True, True, True)
        actual = dataclasses.replace(proof, **kwargs)
        self.update(terminals={grant.token: actual})
        return actual

    def test_capacity_probe_uses_open_directory_and_accounts_for_the_ledger_device(self):
        descriptor = os.open(self.root, os.O_DIRECTORY | os.O_RDONLY)
        try:
            measurement = disk.measure_location("private", descriptor)
            self.assertEqual(measurement.filesystem_id, f"device-{os.fstat(descriptor).st_dev}")
            self.assertGreaterEqual(measurement.free_bytes, 0)
            self.assertGreaterEqual(measurement.free_inodes, 0)
        finally:
            os.close(descriptor)
        # Builder and package volume may be on distinct physical filesystems.
        with patch.object(disk.os, "statvfs") as vfs:
            vfs.return_value.f_favail = 0
            vfs.return_value.f_frsize = 4096
            vfs.return_value.f_bavail = 0
            self.assertEqual(self.reserve("A").reason, "journal-unavailable")
        self.assertEqual(list(self.root.iterdir()), [])

    def test_uuid_bound_restart_keeps_inflight_reservations_and_waiters(self):
        grant = self.reserve("A")
        waiting = self.reserve("B", 45)
        self.assertIsInstance(waiting, disk.Wait)
        path, = (self.root / "maintenance-v1").glob("*.json")
        lock = path.with_suffix(".lock")
        state = disk._read(path)
        state["lock"][0] += 16  # WSL assigned the disk a different minor number.
        disk._write(path, state)
        before = path.read_bytes()
        with self.assertRaises(disk.BudgetError):
            disk.inspect_budget(self.domain)
        domain = dataclasses.replace(self.domain, journal_root=self.root,
                                     journal_identity=(self.root.stat().st_dev, self.root.stat().st_ino),
                                     uuid_bound=True)
        self.assertEqual(disk.inspect_budget(domain)["outstanding_bytes"], 30 * GIB)
        self.assertEqual(path.read_bytes(), before)
        self.update(active_holders={grant.token: grant.attempt.holder})
        self.assertEqual(disk.restore_grant(domain, grant.to_record()).token, grant.token)
        with disk._transaction(domain) as current:
            self.assertEqual(current["waiting"], state["waiting"])
            self.assertTrue(current["waiting"])
            self.assertEqual(current["active"], state["active"])
            self.assertEqual(current["closed"], state["closed"])
        self.assertEqual(path.read_bytes(), before)
        disk.withdraw(domain, attempt("B"), "gen")
        self.assertEqual(disk._read(path)["lock"], [lock.stat().st_dev, lock.stat().st_ino])
        state["lock"][1] += 1
        disk._write(path, state)
        with self.assertRaises(disk.BudgetError):
            disk.inspect_budget(domain)

    def test_renumbering_does_not_evict_a_locked_fifo_owner(self):
        grant = self.reserve("A")
        domain = dataclasses.replace(self.domain, journal_root=self.root,
                                     journal_identity=(self.root.stat().st_dev, self.root.stat().st_ino),
                                     uuid_bound=True)
        with disk.queue_owner() as owner:
            waiting = disk.reserve(domain, attempt("B"), "gen", disk.PeakBytes(45 * GIB), owner=owner)
            self.assertIsInstance(waiting, disk.Wait)
            path, = (self.root / "maintenance-v1").glob("*.json")
            state = disk._read(path)
            state["lock"][0] += 16
            ticket, = state["waiting"].values()
            ticket["owner"][1] += 16
            disk._write(path, state)
            self.assertEqual(disk.reserve(domain, attempt("C"), "gen", disk.PeakBytes(GIB)).reason,
                             "older-waiter")
            self.assertEqual(disk.inspect_budget(domain)["waiting"], 2)
        self.assertIsInstance(disk.reserve(domain, attempt("C"), "gen", disk.PeakBytes(GIB)), disk.Grant)
        self.assertIn(grant.to_record(), disk.pending_for(domain, "group-A", "gen")[0])

    def test_journal_has_one_stable_lock_and_bounded_receipts(self):
        for number in range(disk.MAX_HISTORY + 4):
            grant = self.reserve(f"A{number}", 1)
            lock = next((self.root / "maintenance-v1").glob("*.lock"))
            if not number:
                inode = lock.stat().st_ino
            self.assertEqual(inode, lock.stat().st_ino)
            disk.settle(grant, self.terminal(grant))
        self.assertEqual(disk.inspect_budget(self.domain)["closed"], disk.MAX_HISTORY)
        files = list((self.root / "maintenance-v1").iterdir())
        self.assertEqual(len(files), 2)
        self.assertLess(max(path.stat().st_size for path in files), disk.JOURNAL_BYTES)

    def test_changed_coverage_inside_lock_refuses_even_when_preflight_was_clear(self):
        observations = iter((capacity(), dataclasses.replace(capacity(), legacy_writers=True)))
        domain = dataclasses.replace(self.domain, observe=lambda: next(observations))
        self.assertEqual(disk.reserve(domain, attempt("A"), "gen", disk.PeakBytes(GIB)).reason,
                         "uncovered-writers")

    def test_arithmetic_after_confirmed_growth_and_disconnect(self):
        first = self.reserve("A")
        second = self.reserve("B")
        self.assertEqual(first.status, second.status)
        self.assertIsInstance(first, disk.Grant)
        self.assertEqual(self.reserve("C").deficit_bytes, 22 * GIB)
        self.update(free_bytes=88 * GIB, used=disk.PeakBytes(12 * GIB))
        unknown = disk.checkpoint(first, disk.PeakBytes(12 * GIB))
        # No verified attribution leaves the original 60 GiB outstanding.
        # With 88 GiB available even continuation is now short by 4 GiB.
        self.assertEqual(unknown.deficit_bytes, 4 * GIB)
        self.assertEqual(self.reserve("C").deficit_bytes, 34 * GIB)
        self.update(attributed={first.token: disk.PeakBytes(12 * GIB)})
        confirmed = disk.checkpoint(first, disk.PeakBytes(12 * GIB))
        self.assertEqual(confirmed.remaining.total_bytes, 18 * GIB)
        self.assertEqual(self.reserve("C").deficit_bytes, 22 * GIB)
        self.assertEqual(disk.inspect_budget(self.domain)["outstanding_bytes"], 48 * GIB)
        with self.assertRaises(disk.BudgetError):
            disk.restore_grant(self.domain, confirmed.to_record())
        self.update(active_holders={confirmed.token: confirmed.attempt.holder})
        self.assertEqual(disk.restore_grant(self.domain, confirmed.to_record()), confirmed)
        self.assertEqual(self.reserve("C").deficit_bytes, 22 * GIB)
        self.update(attributed={})
        self.assertEqual(self.reserve("C").deficit_bytes, 34 * GIB)

    def test_three_processes_serialize_only_the_short_admission_window(self):
        ctx = mp.get_context("fork")
        barrier, ready, results = ctx.Barrier(3), ctx.Barrier(3), ctx.Queue()
        children = [ctx.Process(target=racer, args=(self.root, name, barrier, ready, results)) for name in "ABC"]
        for process in children:
            process.start()
        for process in children:
            process.join(12)
            self.assertEqual(process.exitcode, 0)
        self.assertEqual(sorted(results.get(timeout=1) for _ in children),
                         [("granted", 0), ("granted", 0), ("wait", 22 * GIB)])
        self.assertEqual(disk.inspect_budget(self.domain)["outstanding_bytes"], 60 * GIB)
        self.assertEqual(len(list((self.root / "maintenance-v1").glob("*.lock"))), 1)
        self.assertEqual(len(list((self.root / "maintenance-v1").glob("*.json"))), 1)

    def test_stale_generation_revision_or_wrong_holder_cannot_release_another_grant(self):
        grant = self.reserve("A")
        current = disk.checkpoint(grant, disk.PeakBytes(0))
        for stale in (grant, dataclasses.replace(current, generation="bad"),
                      dataclasses.replace(current, attempt=attempt("other")),
                      dataclasses.replace(current, token="d" * 64)):
            with self.assertRaises(disk.BudgetError):
                disk.settle(stale, self.terminal(current))
            with self.assertRaises(disk.BudgetError):
                disk.checkpoint(stale, disk.PeakBytes(0))
        self.assertEqual(disk.inspect_budget(self.domain)["outstanding_bytes"], 30 * GIB)

    def test_settlement_needs_current_engine_build_and_lease_proof_and_is_idempotent(self):
        grant = self.reserve("A", phase="image-pull")
        for missing in ("engine_terminal", "builder_terminal", "leases_rechecked"):
            invalid = self.terminal(grant, **{missing: False})
            with self.assertRaises(disk.BudgetError):
                disk.settle(grant, invalid)
        proof = self.terminal(grant)
        self.update(terminals={})
        with self.assertRaises(disk.BudgetError):
            disk.settle(grant, proof)
        self.update(terminals={grant.token: proof})
        first = disk.settle(grant, proof)
        self.assertEqual(disk.settle(grant, proof), first)
        self.assertEqual(disk.inspect_budget(self.domain)["outstanding_bytes"], 0)
        with self.assertRaises(disk.BudgetError):
            disk.settle(grant, dataclasses.replace(proof, receipt_sha256="d" * 64))

    def test_older_large_request_cannot_be_starved_and_new_generation_does_not_cancel_it(self):
        active = self.reserve("A", 60)
        wait = self.reserve("B", 40)
        self.assertEqual(wait.deficit_bytes, 32 * GIB)
        self.assertEqual(self.reserve("C", 1).reason, "older-waiter")
        disk.settle(active, self.terminal(active))
        self.assertEqual(self.reserve("C", 1).reason, "older-waiter")
        self.assertEqual(self.reserve("B", 40).status, "granted")
        self.assertEqual(self.reserve("C", 1).status, "granted")

    def test_unrelated_device_limits_and_shared_build_ownership(self):
        key = "a" * 64
        grant = self.reserve("A", 60, shared_key=key)
        self.assertEqual(self.reserve("B", 60, shared_key=key).reason, "producer-in-flight")
        other = dataclasses.replace(self.domain, filesystem_id="device-2")
        self.assertEqual(disk.reserve(other, attempt("D"), "gen", disk.PeakBytes(60 * GIB)).status, "granted")
        self.assertEqual(disk.inspect_budget(self.domain)["outstanding_bytes"], 60 * GIB)
        disk.settle(grant, self.terminal(grant))
        restored = self.reserve("B", 1, kind="restore", shared_key=key)
        self.assertEqual(restored.remaining.total_bytes, GIB)
        self.assertEqual(disk.inspect_budget(other)["outstanding_bytes"], 60 * GIB)

    def test_limits_for_packages_tests_cache_and_maintenance(self):
        for field in ("package_bytes", "private_test_bytes", "evictable_cache_bytes"):
            amount = 101 * GIB
            peak = disk.PeakBytes(amount, **{field: amount})
            self.update(free_bytes=200 * GIB)
            with self.subTest(field=field):
                result = disk.reserve(self.domain, attempt("limit-" + field), "gen", peak)
                self.assertEqual(result.status, "wait")
                self.assertGreater(result.deficit_bytes, 0)
        maintenance = disk.PeakBytes(4096, io_bytes=GIB)
        first = disk.reserve(self.domain, attempt("trim-A", kind="maintenance"), "gen", maintenance)
        self.assertEqual(first.status, "granted")
        second = disk.reserve(self.domain, attempt("trim-B", kind="maintenance"), "gen", maintenance)
        self.assertEqual(second.reason, "maintenance-budget")

    def test_missing_coverage_legacy_client_or_vm_parent_blocks_heavy_writes_only(self):
        for fields in ({"coverage": "unknown"}, {"legacy_writers": True}, {"parent_required": True},
                       {"helper_ready": False}, {"managed_mount": False}):
            self.capacity = dataclasses.replace(capacity(), **fields)
            with self.subTest(fields=fields):
                self.assertEqual(self.reserve("A").status, "wait")
                self.assertTrue(disk.diagnose(self.capacity, policy())["read_only"])
        self.assertEqual(list(self.root.iterdir()), [])
        self.capacity = dataclasses.replace(capacity(), parent_required=True, parent_free_bytes=50 * GIB)
        self.assertEqual(self.reserve("A").deficit_bytes, 12 * GIB)

    def test_no_inode_or_journal_headroom_stays_read_only_but_stop_can_use_reserve(self):
        for free, inodes in ((100 * GIB, 0), (0, 1000), (1024, 100)):
            self.update(free_bytes=free, free_inodes=inodes)
            self.assertEqual(self.reserve("A", 0, kind="stop").status, "wait")
        self.assertEqual(list(self.root.iterdir()), [])
        self.update(free_bytes=8 * 1024**2, free_inodes=100, coverage="unknown", legacy_writers=True)
        self.assertEqual(self.reserve("A", 1).status, "wait")
        for kind in ("stop", "drain", "recovery"):
            grant = disk.reserve(self.domain, attempt(kind, kind=kind), "gen", disk.PeakBytes(4096))
            self.assertEqual(grant.status, "granted")
        self.assertEqual(self.reserve("large", 1, kind="recovery").status, "wait")

    def test_full_or_interrupted_write_does_not_forget_previous_obligation(self):
        grant = self.reserve("A")
        self.update(active_holders={grant.token: grant.attempt.holder})
        for error in (OSError(errno.ENOSPC, "full"), InterruptedError("power loss")):
            with patch.object(disk.os, "replace", side_effect=error):
                with self.assertRaises(disk.BudgetError):
                    self.reserve("B")
            self.assertEqual(disk.inspect_budget(self.domain)["outstanding_bytes"], 30 * GIB)
            self.assertEqual(disk.restore_grant(self.domain, grant.to_record()), grant)

    def test_changed_domain_policy_unsafe_lock_or_missing_ledger_fail_closed(self):
        self.reserve("A")
        for domain in (dataclasses.replace(self.domain, engine_id="elsewhere"),
                       dataclasses.replace(self.domain, store_id="elsewhere"),
                       dataclasses.replace(self.domain, policy=dataclasses.replace(
                           policy(), capacity_limit_bytes=400 * GIB))):
            with self.assertRaises(disk.BudgetError):
                disk.reserve(domain, attempt("B"), "gen", disk.PeakBytes(GIB))
        root = self.root / "maintenance-v1"
        lock = next(root.glob("*.lock"))
        alias = self.root / "unsafe"
        os.link(lock, alias)
        with self.assertRaises(disk.BudgetError):
            self.reserve("B")
        alias.unlink()
        ledger = next(root.glob("*.json"))
        ledger.unlink()
        with self.assertRaises(disk.BudgetError):
            self.reserve("B")

    def test_impossible_request_does_not_starve_queue_and_only_matching_waiter_can_withdraw(self):
        too_large = disk.reserve(self.domain, attempt("A"), "gen", disk.PeakBytes(240 * GIB))
        self.assertEqual(too_large.reason, "exceeds-policy")
        self.assertEqual(too_large.deficit_bytes, 40 * GIB)
        self.reserve("B", 60)
        first = self.reserve("C", 10)
        self.assertEqual(first.queued_since_ns, self.reserve("C", 10).queued_since_ns)
        self.assertEqual(self.reserve("D", 1).reason, "older-waiter")
        with self.assertRaises(disk.BudgetError):
            disk.withdraw(self.domain, dataclasses.replace(attempt("C"), holder="someone-else"), "gen")
        disk.withdraw(self.domain, attempt("C"), "gen")
        self.assertEqual(self.reserve("D", 1).status, "granted")

    def test_peak_overrun_needs_new_estimate_and_optional_warmup_stops_at_ninety_percent(self):
        grant = self.reserve("A", 10)
        observed = disk.PeakBytes(12 * GIB)
        self.update(used=observed, attributed={grant.token: observed})
        self.assertEqual(disk.checkpoint(grant, observed).reason, "peak-exceeded")
        updated = disk.checkpoint(grant, observed, peak=disk.PeakBytes(20 * GIB))
        self.assertEqual(updated.remaining.total_bytes, 8 * GIB)
        self.update(used=disk.PeakBytes(171 * GIB))
        self.assertEqual(self.reserve("B", 1, kind="warm").reason, "warming-suppressed")

    def test_changed_lock_inode_and_orphan_write_are_never_adopted(self):
        self.reserve("A")
        directory = self.root / "maintenance-v1"
        lock = next(directory.glob("*.lock"))
        pending = lock.with_suffix(".pending")
        pending.write_bytes(b"partial")
        with self.assertRaises(disk.BudgetError):
            self.reserve("B")
        self.assertEqual(pending.read_bytes(), b"partial")
        pending.unlink()
        os.rename(lock, self.root / "previous")
        lock.write_bytes(b"1")
        with self.assertRaises(disk.BudgetError):
            self.reserve("B")

    def test_foreign_growth_and_peak_increase_require_recheck_without_releasing_old_grant(self):
        grant = self.reserve("A")
        self.update(free_bytes=70 * GIB)
        result = disk.checkpoint(grant, disk.PeakBytes(0), peak=disk.PeakBytes(50 * GIB))
        self.assertEqual(result.deficit_bytes, 12 * GIB)
        self.assertEqual(disk.inspect_budget(self.domain)["outstanding_bytes"], 30 * GIB)
        self.update(free_bytes=59 * GIB)
        self.assertEqual(disk.checkpoint(grant, disk.PeakBytes(0)).deficit_bytes, 3 * GIB)
        self.assertEqual(disk.inspect_budget(self.domain)["outstanding_bytes"], 30 * GIB)


if __name__ == "__main__":
    unittest.main()
