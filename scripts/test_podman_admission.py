"""Run against private fixtures, with no live engine dependency."""
import dataclasses
import os
from pathlib import Path
import tempfile
import unittest
from unittest.mock import Mock, patch

import docker_disk_budget as disk
import podman_admission as admission

GIB = 1024**3


def _wait_without_helper(domain):
    admission._admit(domain, disk.Attempt("a" * 32, "cold-pull", "holder", "helper-pull", "pull"),
                     disk.PeakBytes(24 * GIB), 60, "store")


class AdmissionFixture(unittest.TestCase):
    def setUp(self):
        tmp = tempfile.TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        self.root = Path(tmp.name)
        self.binding = Mock(engine="podman", store_sha256="b" * 64)
        self.terminals = {}
        self.free = 110
        self.domain = disk.Domain(
            "podman", "store", "device", disk.Policy(*[200 * GIB] * 4, 32 * GIB, 2 * GIB, 1, GIB),
            lambda: disk.Capacity(self.free * GIB, 2000000, disk.PeakBytes(0),
                                  "single-domain", True, True, terminals=self.terminals),
            journal_root=self.root, journal_identity=admission.identity(self.root))
        patcher = patch.object(admission, "coordinator", return_value=(self.domain, self.terminals))
        patcher.start()
        self.addCleanup(patcher.stop)

    def start(self, name="a", phase="development"):
        op = dict(receipt=dict(phase=phase, attempt=name * 32, compose_project="project-" + name,
                               disk_dispatch_confirmed=True),
                  helper_container_id=name * 64, daemon_pending=False)
        admission.begin(self.binding, op, timeout=0)
        return op


class AdmissionPolicyTests(AdmissionFixture):
    def test_each_control_writer_has_an_explicit_growth_decision(self):
        from docker_storage_writers import CONTROL_WRITERS
        classified = (set(admission.PROFILES) - {"helper-pull", "frontend-checks"})
        self.assertTrue(classified.isdisjoint(admission.IMAGES | admission.CONTROL_ONLY))
        self.assertTrue(admission.IMAGES.isdisjoint(admission.CONTROL_ONLY))
        self.assertEqual(classified | admission.IMAGES | admission.CONTROL_ONLY, set(CONTROL_WRITERS))
        with self.assertRaisesRegex(disk.BudgetError, "unclassified"):
            self.start(phase="new-heavy-writer")

    def test_no_build_envelope_on_hit_or_stop(self):
        for phase in ("toolchain", "image-dev", "image-backend", "stop-bootstrap"):
            self.assertNotIn("disk_reservation", self.start(phase=phase)["receipt"])
        self.assertFalse((self.root / "maintenance-v1").exists())

    def test_inventory_before_initialization_limits_disk_without_creating_a_journal(self):
        graph = {"available_bytes": 100 * GIB, "authorizes_writes": False}
        tiny = Mock(f_frsize=4096, f_bavail=5 * GIB // 4096)
        parent = self.root, admission.identity(self.root)
        with patch.object(admission, "coordinator", return_value=(None, None)) as observe, \
                patch.object(admission, "_store", return_value=([], Path("/"), self.binding.store_sha256)), \
                patch.object(admission, "_parent", return_value=parent), \
                patch.object(admission.os, "statvfs", return_value=tiny, create=True):
            report = admission.effective_capacity(self.binding, graph)
            observe.assert_called_once_with(self.binding, create=False)
            self.assertEqual(report["available_bytes"], 5 * GIB)
            self.assertEqual(graph["available_bytes"], 100 * GIB)
            self.assertNotIn("reservations", report)
            with patch.object(admission, "identity", return_value=(0, 0)):
                with self.assertRaises(disk.BudgetError):
                    admission.effective_capacity(self.binding, graph)
        domain = dataclasses.replace(self.domain, observe=lambda: dataclasses.replace(
            self.domain.observe(), parent_required=True, parent_free_bytes=7 * GIB))
        with patch.object(admission, "coordinator", return_value=(domain, self.terminals)):
            self.assertEqual(admission.effective_capacity(self.binding, graph)["available_bytes"], 7 * GIB)
        self.assertEqual(list(self.root.iterdir()), [])

    def test_inventory_before_initialization_keeps_native_disk_and_refuses_unverified_wsl(self):
        graph = {"available_bytes": 100 * GIB}
        with patch.object(admission, "coordinator", return_value=(None, None)), \
                patch.object(admission, "_parent", return_value=None):
            self.assertEqual(admission.effective_capacity(self.binding, graph), graph)
            with patch.object(admission, "_parent", side_effect=disk.BudgetError("unknown drive")):
                with self.assertRaises(disk.BudgetError):
                    admission.effective_capacity(self.binding, graph)


@unittest.skipUnless(os.name == "posix", "Podman journal reservations require POSIX ownership and flock")
class AdmissionTests(AdmissionFixture):
    def test_missing_coordinator_checks_both_stores_before_return_or_create(self):
        self.binding.endpoint = "unix://" + str(self.root / "other.sock")
        self.binding.recheck.side_effect = disk.BudgetError("selection changed")
        primary = self.root / "primary.sock"
        for create in (False, True):
            with patch.object(admission, "storage_dotenv", return_value={}), \
                    patch.object(admission, "podman_socket", return_value=primary), \
                    patch.object(admission, "_socket_identity", return_value=(1, 2)), \
                    patch.object(admission, "_store", return_value=(["podman"], self.root, self.binding.store_sha256)), \
                    patch.object(admission, "_capture", side_effect=["12345678-9abc-4def-8012-3456789abcde", "", AssertionError]) as capture:
                with self.assertRaisesRegex(disk.BudgetError, "selection changed"):
                    admission.metadata_volume(self.binding, "disk-budget", create=create)
                self.assertEqual(capture.call_count, 2)

    def test_two_parallel_graph_reads_reject_a_changed_store_before_any_volume_operation(self):
        import threading
        primary = self.root / "primary.sock"
        self.binding.endpoint = "unix://" + str(self.root / "other.sock")
        barrier = threading.Barrier(2, timeout=3)

        def read(endpoint):
            barrier.wait()
            return ["podman"], self.root, ("0" if endpoint == self.binding.endpoint else "1") * 64

        with patch.object(admission, "storage_dotenv", return_value={}), \
                patch.object(admission, "podman_socket", return_value=primary), \
                patch.object(admission, "_socket_identity", return_value=(1, 2)), \
                patch.object(admission, "_store", side_effect=read) as lookup, \
                patch.object(admission, "_capture", side_effect=AssertionError):
            with self.assertRaisesRegex(disk.BudgetError, "outside the coordinator"):
                admission.metadata_volume(self.binding, "disk-budget", create=True)
            self.assertCountEqual([c.args[0] for c in lookup.call_args_list],
                                  ["unix://" + str(primary), self.binding.endpoint])

    def test_interrupted_verification_must_match_live_reservation_revision(self):
        op = self.start(phase="verification")
        receipt = op["receipt"]
        receipt.pop("disk_dispatch_confirmed")
        receipt["helper_container"] = "fullmag-control-" + receipt["attempt"]
        admission.validate_reservation(self.binding, receipt, running=True)
        stale = dict(receipt)
        admission.recheck(op)
        with self.assertRaisesRegex(disk.BudgetError, "not active"):
            admission.validate_reservation(self.binding, stale, running=True)
        admission.validate_reservation(self.binding, receipt, running=True)
        self.assertEqual(disk.inspect_budget(self.domain)["outstanding_bytes"], 32 * GIB)

    def test_cold_pull_process_loss_before_dispatch_releases_only_at_next_locked_admission(self):
        import docker_build_control as control
        import multiprocessing as mp
        import os
        helper = "registry.invalid/fixture@sha256:" + "1" * 64

        def child():
            with patch.object(admission, "recheck", side_effect=lambda op: os._exit(73)), \
                    patch.object(control, "docker_capture", return_value=Mock(returncode=1)):
                admission.pull(self.binding, "project", helper, {})

        process = mp.get_context("fork").Process(target=child)
        process.start()
        process.join(10)
        self.assertEqual(process.exitcode, 73)
        self.assertEqual(disk.inspect_budget(self.domain)["outstanding_bytes"], 24 * GIB)
        with patch.object(control, "docker_capture", return_value=Mock(returncode=1)):
            admission.recover_pull(self.binding, "project", helper)
        self.assertEqual(disk.inspect_budget(self.domain)["active"], 0)

    def test_dispatched_pull_requires_exact_installed_digest_and_exclusive_lock(self):
        import docker_build_control as control
        import json
        helper = "registry.invalid/fixture@sha256:" + "1" * 64
        present = Mock(returncode=0, stdout=json.dumps([dict(Id="sha256:" + "2" * 64, RepoDigests=[helper])]))
        missing = Mock(returncode=1)
        with patch.object(control, "docker_capture", return_value=missing), \
                patch.object(control, "compose_capture", side_effect=OSError("lost socket")):
            with self.assertRaises(control.BuildControlError):
                admission.pull(self.binding, "project", helper, {})
            with self.assertRaisesRegex(disk.BudgetError, "unconfirmed"):
                admission.recover_pull(self.binding, "project", helper)
        self.assertEqual(disk.inspect_budget(self.domain)["active"], 1)
        with patch.object(control, "docker_capture", return_value=present):
            with admission._pull_lock(self.domain):
                with self.assertRaisesRegex(disk.BudgetError, "active"):
                    admission.recover_pull(self.binding, "project", helper)
            admission.recover_pull(self.binding, "other", helper)
            self.assertEqual(disk.inspect_budget(self.domain)["active"], 1)
            admission.recover_pull(self.binding, "project", helper)
        self.assertEqual(disk.inspect_budget(self.domain)["active"], 0)

    def test_sibling_store_shares_capacity_and_timeout_withdraws_only_waiter(self):
        op = self.start()
        self.binding.store_sha256 = "c" * 64
        with self.assertRaisesRegex(disk.BudgetError, "insufficient-capacity"):
            self.start("b")
        self.assertEqual(disk.inspect_budget(self.domain)["waiting"], 0)
        self.assertEqual(disk.inspect_budget(self.domain)["active"], 1)
        self.binding.store_sha256 = "b" * 64
        op["receipt"]["state"] = "succeeded"
        admission.finish(self.binding, op, op["receipt"].copy())
        self.start("b")

    def test_ambiguous_termination_and_stale_receipt_keep_commitment(self):
        op = self.start()
        op["receipt"]["state"] = "succeeded"
        op["daemon_pending"] = True
        with self.assertRaises(disk.BudgetError):
            admission.finish(self.binding, op, op["receipt"])
        op["daemon_pending"] = False
        with self.assertRaises(disk.BudgetError):
            admission.finish(self.binding, op, dict(op["receipt"], attempt="c" * 32))
        self.assertEqual(disk.inspect_budget(self.domain)["active"], 1)

    def test_snapshot_reserves_pinned_tree_sizes_and_rejects_missing_inventory(self):
        op = dict(receipt=dict(phase="isolated-session-snapshot", attempt="a" * 32,
                               compose_project="project"), helper_container_id="b" * 64, daemon_pending=False)
        for size in (None, True, -1):
            with self.subTest(size=size), self.assertRaises(disk.BudgetError):
                op["receipt"]["inputs"] = {"copy_bytes": size}
                admission.begin(self.binding, op, timeout=0)
        op["receipt"]["inputs"] = {"copy_bytes": 75 * GIB + 45}
        self.free = 108
        with self.assertRaisesRegex(disk.BudgetError, "insufficient-capacity"):
            admission.begin(self.binding, op, timeout=0)
        self.free = 150
        admission.begin(self.binding, op, timeout=0)
        self.assertEqual(disk.inspect_budget(self.domain)["outstanding_bytes"], 76 * GIB + 45)

    def test_replacement_and_low_space_at_checkpoint_block_dispatch(self):
        op = self.start()
        self.free = 33
        with self.assertRaisesRegex(disk.BudgetError, "insufficient-capacity"):
            admission.recheck(op)
        self.free = 110
        with self.assertRaises(disk.BudgetError):
            disk.inspect_budget(dataclasses.replace(self.domain, journal_identity=(0, 0)))
        self.assertEqual(disk.inspect_budget(self.domain)["active"], 1)

    def test_settlement_after_failure_requires_same_engine(self):
        op = self.start()
        op["receipt"]["state"] = "failed-confirmed"
        self.binding.store_sha256 = "c" * 64
        with self.assertRaises(disk.BudgetError):
            admission.finish(self.binding, op, op["receipt"])
        self.binding.store_sha256 = "b" * 64
        admission.finish(self.binding, op, op["receipt"])
        self.assertEqual(disk.inspect_budget(self.domain)["active"], 0)

    def test_testlab_subtracts_the_previous_commitment_without_a_new_lease(self):
        op = self.start()
        report = admission.effective_capacity(self.binding, {"available_bytes": 120 * GIB})
        self.assertEqual(report["available_bytes"], 110 * GIB - op["disk_grant"].peak.total_bytes)
        self.assertEqual(report["reservations"]["active"], 1)

    def test_inventory_exposes_the_smaller_disk_and_promises_from_the_same_revision(self):
        self.start(phase="verification")
        parent = 80 * GIB
        domain = dataclasses.replace(self.domain, observe=lambda: dataclasses.replace(
            self.domain.observe(), parent_required=True, parent_free_bytes=parent))
        with patch.object(admission, "coordinator", return_value=(domain, self.terminals)):
            view = admission.effective_capacity(self.binding, {"available_bytes": 100 * GIB})
        self.assertEqual(view["available_bytes"], 48 * GIB)
        self.assertEqual(view["reservations"]["parent_free_bytes"], parent)
        self.assertEqual(view["reservations"]["min_free_bytes"], 32 * GIB)
        self.assertEqual(view["reservations"]["outstanding_by_phase"], {"verification": 32 * GIB})
        self.assertNotIn("project-a", str(view))

    def test_miss_gets_an_image_envelope_only_at_dispatch(self):
        self.free = 120
        op = self.start(phase="toolchain")
        admission.begin(self.binding, op, image_miss=True)
        admission.recheck(op)
        self.assertEqual(op["receipt"]["disk_reservation"]["revision"], 2)
        self.assertEqual(disk.inspect_budget(self.domain)["outstanding_bytes"], 80 * GIB)

    def test_image_recovery_authenticates_the_dispatched_grant_before_settlement(self):
        self.free = 120
        op = self.start(phase="toolchain")
        admission.begin(self.binding, op, image_miss=True)
        admission.recheck(op)
        receipt = op["receipt"]
        receipt.pop("disk_dispatch_confirmed")
        receipt.update(helper_container="fullmag-control-" + receipt["attempt"], cache_hit=False)
        admission.validate_reservation(self.binding, receipt, running=True)
        for override in (dict(cache_hit=True), dict(disk_helper_id="e" * 64), dict(phase="image-dev"),
                         dict(phase="unrecognized")):
            with self.subTest(override=override), self.assertRaises(disk.BudgetError):
                admission.validate_reservation(self.binding, dict(receipt, **override), running=True)
        self.assertEqual(disk.inspect_budget(self.domain)["outstanding_bytes"], 80 * GIB)

    def test_next_writer_recovers_only_a_durable_matching_confirmed_receipt(self):
        op = self.start()
        item = op["receipt"]
        item.update(state="succeeded", control_volume="control", helper_container="fullmag-control-" + item["attempt"],
                    schema="fullmag.docker-build-operation.v1", disk_dispatch_confirmed=True)
        control = Mock(project=item["compose_project"], volume="control")
        control.read.return_value = item
        next_op = dict(receipt={"attempt": "c" * 32}, lease_ready=True, writer_lease=object())
        control._active_operation = next_op
        with patch.object(admission, "_helpers", return_value={op["helper_container_id"]}):
            admission.recover(self.binding, self.domain, self.terminals, control, next_op)
        self.assertEqual(disk.inspect_budget(self.domain)["active"], 1)
        with patch.object(admission, "_helpers", return_value=set()):
            for bad in (dict(item, control_volume="other"), dict(item, disk_dispatch_confirmed=False),
                        dict(item, state="outcome-unknown-resources-retained"), None):
                control.read.return_value = bad
                admission.recover(self.binding, self.domain, self.terminals, control, next_op)
                self.assertEqual(disk.inspect_budget(self.domain)["active"], 1)
            control.read.return_value = item
            admission.recover(self.binding, self.domain, self.terminals, control, next_op)
        self.assertEqual(disk.inspect_budget(self.domain)["active"], 0)

    def test_same_project_on_another_graph_cannot_consume_recovery(self):
        self.start()
        self.binding.store_sha256 = "d" * 64
        self.assertEqual(disk.pending_for(self.domain, "project-a", self.binding.store_sha256), ([], []))

    def test_service_dispatch_never_creates_before_confirming_latest_grant(self):
        import docker_volume_dev as dev
        control = Mock(project="project-a")
        op = self.start()
        op.update(root="development/attempts/" + "a" * 32)
        self.free = 35
        import json
        service = dict(user="65532:65532", userns_mode="host")
        rendered = dict(name=control.project, services=dict(backend=service, frontend=service))
        with patch.object(dev, "current_engine", return_value=self.binding), \
                patch.object(dev, "container_engine", return_value=self.binding.engine), \
                patch.object(dev, "compose_capture", return_value=json.dumps(rendered).encode()) as compose:
            with self.assertRaisesRegex(dev.BuildControlError, "insufficient-capacity"):
                dev._start_compose_services(control, op, {})
            self.assertEqual(compose.call_count, 1)
            self.assertFalse(op["daemon_pending"])
            self.assertEqual(disk.inspect_budget(self.domain)["active"], 1)

    def test_large_package_trial_is_not_a_small_metadata_sweep(self):
        op = dict(receipt=dict(phase="cache-maintenance", attempt="a" * 32,
                               compose_project="project-a", inputs={"trial_profile": "baseline-v1"}),
                  helper_container_id="a" * 64, daemon_pending=False)
        admission.begin(self.binding, op, timeout=0)
        self.assertGreaterEqual(op["disk_grant"].peak.total_bytes, 2 * 6426660864)
        self.assertEqual(op["disk_grant"].attempt.kind, "test")

    def test_metadata_recovery_can_run_below_build_floor(self):
        self.free = 3
        op = self.start(phase="cache-maintenance")
        self.assertEqual(op["disk_grant"].attempt.kind, "recovery")
        with self.assertRaises(disk.BudgetError):
            self.start("b", "verification")

    def test_dead_pull_waiter_does_not_hold_other_projects_or_release_grants(self):
        import multiprocessing as mp
        import time

        self.start("b")
        process = mp.get_context("fork").Process(target=_wait_without_helper, args=(self.domain,))
        process.start()
        try:
            deadline = time.monotonic() + 10
            while not disk.inspect_budget(self.domain)["waiting"]:
                self.assertLess(time.monotonic(), deadline)
                time.sleep(0.01)
            with self.assertRaisesRegex(disk.BudgetError, "older-waiter"):
                self.start("c", "frontend-recovery")
        finally:
            process.kill()
            process.join(5)
        self.start("d", "frontend-recovery")
        self.assertEqual(disk.inspect_budget(self.domain)["waiting"], 0)
        self.assertEqual(disk.inspect_budget(self.domain)["active"], 2)

    def test_a_detached_build_cannot_settle_on_client_or_inspection_failure(self):
        op = self.start()
        op["disk_producer_pending"] = True
        op["receipt"]["state"] = "failed-confirmed"
        with self.assertRaisesRegex(disk.BudgetError, "retaining"):
            admission.finish(self.binding, op, op["receipt"])
        self.assertEqual(disk.inspect_budget(self.domain)["active"], 1)

    def _failed_start(self, *, change=None, log_end=None, health=True, diagnostic=False, drift=False):
        import copy
        import json
        import docker_volume_dev as dev
        import docker_volume_resources as resources

        self.binding.to_record.return_value = {"engine": "podman", "store_sha256": self.binding.store_sha256}
        control = Mock(project="project-a")
        op = self.start()
        op.update(disk_producer_pending=True, root="development/attempts/" + "a" * 32)
        receipt = op["receipt"]
        del receipt["disk_dispatch_confirmed"]
        start = "2026-12-30T21:23:31.504767394Z"
        receipt.update(state="starting-services", ui_mode="gui", control_volume="control",
                       backend_container="b" * 64, frontend_container="c" * 64,
                       backend_started_at=start, frontend_started_at=start, engine_binding=self.binding.to_record())
        control.volume = "control"
        control._assert_live_operation_helper.return_value = op["helper_container_id"]
        doc = {"name": control.project, "services": {}}
        rows = []
        for name in ("backend", "frontend"):
            image = "sha256:" + "d" * 64
            doc["services"][name] = {"image": image}
            state = dict(StartedAt=start, Running=False, Status="exited", ExitCode=2, Pid=0, Dead=False,
                         OOMKilled=True, Paused=False, Restarting=False, FinishedAt="2026-12-30T22:05:19.717031308Z")
            if name == "frontend":
                state.update(Running=True, Status="running", Health={"Status": "healthy"}, OOMKilled=False, Pid=12)
            labels = {"com.docker.compose.project": control.project, "com.docker.compose.service": name}
            rows.append(dict(Id=receipt[name + "_container"], State=state, Config=dict(Labels=labels), Image=image,
                             RestartCount=0, HostConfig=dict(RestartPolicy=dict(Name="no", MaximumRetryCount=0))))
        if diagnostic:
            receipt.update(inputs={"terminal_observation": {"proof_sha256": "e" * 64}},
                           worker_cgroup={"state": "ready", "container_id": "b" * 64},
                           ledger_profile="group-ledger-v1")
            rows[0]["State"].update(Running=True, Status="running", Pid=21, ExitCode=0, OOMKilled=False)
        original = copy.deepcopy(rows[0])
        if change:
            change(rows)
        log = ("backend-dev: phase=make state=complete exit_code=2 duration_ms=2477221\n"
               + (log_end or "backend-dev: canonical Make target failed with exit code 2\n"))
        control.read.return_value = doc
        with patch.object(dev, "current_engine", return_value=self.binding), \
                patch.object(dev, "docker_text", side_effect=[json.dumps([original]), log]), \
                patch.object(resources, "_podman_start"), patch.object(resources, "_resource_lock"), \
                patch.object(resources, "_assert_no_unresolved_increases"), \
                patch.object(dev, "inspect_consumers", return_value=Mock(documents=tuple(rows))), \
                patch.object(dev, "_validate_retained_service"), patch.object(dev, "_run_podman_healthcheck", return_value=health), \
                patch.object(dev, "docker_capture", return_value=Mock(stdout=b'[{"Config":{}}]')):
            if diagnostic:
                import docker_volume_preowner_drained as preowner
                process = {"error": preowner.OWNERLESS_STARTUP_ERROR, "state": "failed_outcome_retained"}
                logs = "Startup or runtime failed; admission closed:"
                probe = {"process_receipt": process, "active_session": False, "process_tree_sha256": "1" * 64,
                         "processes_sha256": "2" * 64, "api_instance_sha256": "3" * 64}
                handoff = {"started_at": start, "log": "phase=start state=handoff"}
                control.read.side_effect = lambda path: handoff if path.endswith("/handoff-log.json") else doc
                second = dict(probe, processes_sha256="4" * 64) if drift else probe
                with patch.object(preowner, "_ownerless_api_probe", side_effect=[probe, second]):
                    dev._confirm_failed_producer(control, op, original, logs, diagnostic=process)
            else:
                with self.assertRaisesRegex(dev.BuildControlError, "Backend exited during build"):
                    dev._wait_for_publication(control, op, original["Id"], timeout=10)
        return op

    def test_terminal_restore_diagnostic_does_not_hold_a_completed_build_forever(self):
        op = self._failed_start(diagnostic=True)
        self.assertNotIn("disk_producer_pending", op)
        self.assertEqual(op["receipt"]["diagnostic_handoff"]["process_tree_sha256"], "1" * 64)
        self.assertEqual(disk.inspect_budget(self.domain)["active"], 1)
        op["receipt"].update(state="failed-confirmed", disk_dispatch_confirmed=True)
        admission.finish(self.binding, op, op["receipt"])
        self.assertEqual(disk.inspect_budget(self.domain)["active"], 0)

    def test_changed_diagnostic_process_holds_the_claim(self):
        self.assertTrue(self._failed_start(diagnostic=True, drift=True)["disk_producer_pending"])

    def test_unhealthy_frontend_during_diagnostic_holds_the_claim(self):
        self.assertTrue(self._failed_start(diagnostic=True, health=False)["disk_producer_pending"])

    def test_pinned_make_oom_can_finish_only_after_control_publishes_failure(self):
        op = self._failed_start()
        self.assertFalse(op.get("disk_producer_pending"))
        self.assertTrue(op["receipt"]["builder_exit"]["oom_killed"])
        self.assertEqual(disk.inspect_budget(self.domain)["active"], 1)
        op["receipt"].update(state="failed-confirmed", disk_dispatch_confirmed=True)
        admission.finish(self.binding, op, op["receipt"])
        self.assertEqual(disk.inspect_budget(self.domain)["active"], 0)

    def test_failed_build_with_drift_keeps_its_claim(self):
        op = self._failed_start(change=lambda rows: rows[0]["State"].update(StartedAt="new"))
        self.assertTrue(op["disk_producer_pending"])
        self.assertNotIn("builder_exit", op["receipt"])

    def test_restarted_frontend_keeps_its_claim(self):
        op = self._failed_start(change=lambda rows: rows[1]["State"].update(StartedAt="other"))
        self.assertTrue(op["disk_producer_pending"])

    def test_backend_with_live_pid_keeps_its_claim(self):
        op = self._failed_start(change=lambda rows: rows[0]["State"].update(Pid=7))
        self.assertTrue(op["disk_producer_pending"])

    def test_stale_healthy_frontend_does_not_override_a_failed_probe(self):
        op = self._failed_start(health=False)
        self.assertTrue(op["disk_producer_pending"])

    def test_restart_policy_keeps_its_claim(self):
        op = self._failed_start(change=lambda rows: rows[0]["HostConfig"]["RestartPolicy"].update(Name="always"))
        self.assertTrue(op["disk_producer_pending"])

    def test_incomplete_make_tail_keeps_its_claim(self):
        op = self._failed_start(log_end="backend-dev: phase=start state=handoff\n")
        self.assertTrue(op["disk_producer_pending"])

    def test_claimed_checks_reserve_cargo_test_target(self):
        op = self.start(phase="claimed-runtime-checks")
        self.assertGreaterEqual(op["disk_grant"].peak.private_test_bytes, 32 * GIB)

    def test_direct_control_pins_engine_and_keeps_unobserved_detached_writer(self):
        import docker_build_control as control
        import docker_engine_inventory as engine

        with patch("docker_control_namespace.resolve_namespace"):
            instance = control.BuildControl({"project_name": "project-a", "worktree_id": "test"},
                                            "sha256:" + "a" * 64)
        written = {}
        def space():
            engine.current_engine(for_command=True)
            return {"available_bytes": 110 * GIB}
        with patch.object(engine, "resolve_engine", return_value=self.binding), \
                patch.object(instance, "space", side_effect=space), \
                patch.object(instance, "_pin_operation_helper", return_value="a" * 64), \
                patch.object(instance, "helper_args", return_value=["fixture"]), \
                patch.object(instance, "_line", side_effect=["READY", "LOGGED"]), \
                patch.object(instance, "write", side_effect=lambda path, value: written.update({path: value})), \
                patch.object(control.subprocess, "Popen") as process:
            process.return_value.wait.return_value = 0
            with self.assertRaisesRegex(control.BuildControlError, "lost inspect"):
                with instance.operation("development", {}) as op:
                    self.assertIs(engine.current_engine(), self.binding)
                    op.update(disk_producer_pending=True, daemon_pending=False)
                    raise control.BuildControlError("lost inspect")
            self.assertIsNone(engine.current_engine())
            self.assertEqual(op["receipt"]["state"], "outcome-unknown-resources-retained")
            self.assertFalse(any(name.endswith("/terminal.json") for name in written))
            self.assertEqual(disk.inspect_budget(self.domain)["active"], 1)
