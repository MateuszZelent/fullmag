"""Transactional removal of an authenticated, already drained DEV pair."""
from __future__ import annotations

from copy import deepcopy
import hashlib
import json
import os
import tempfile
from pathlib import Path
import sys
import unittest
from unittest import mock

sys.path.insert(0, str(Path(__file__).resolve().parent))
import docker_cache_retirement as retirement
from docker_build_control import canonical
from docker_compose_identity import source_labels
from test_docker_cache_retirement import Completed, HELPER_ID
import test_docker_cache_retirement as fixtures
from test_docker_volume_stop_failed import owner, ready_owner


def _digest(document):
    return hashlib.sha256(canonical(document) + b"\n").hexdigest()


class CloseTests(unittest.TestCase):
    def setUp(self):
        cache = fixtures.RetirementTests()
        cache.setUp()
        self.addCleanup(cache.tearDown)
        self.control, self.docker, self.layout = cache.control, cache.docker, cache.layout
        self.control._assert_live_operation_helper = mock.Mock(return_value=HELPER_ID)
        self.removed = []
        self.after_remove = None
        self.records = self.control.records
        self.base = "iteration/attempts/" + "f" * 32
        self.pair = {}
        project = self.control.project
        compose = {"name": project, "services": {}}
        labels = {**source_labels(self.control.identity), "com.docker.compose.project": project}
        self.helper = {"Id": HELPER_ID, "Config": {"Labels": labels}, "Mounts": []}
        for role, token in (("backend", "a"), ("frontend", "b")):
            service = {
                "Id": token * 64, "Name": "/" + project + "-" + role + "-1",
                "Image": "sha256:" + token * 64,
                "Config": {"Labels": {**labels, "com.docker.compose.service": role}},
                "State": {"Status": "exited", "Running": False, "ExitCode": 0, "Pid": 0,
                          "StartedAt": "2026-01-01T10:00:00Z", "FinishedAt": "2026-01-01T11:00:00Z",
                          "OOMKilled": False, "Dead": False, "Restarting": False, "Paused": False},
                "HostConfig": {},
                "Mounts": [{"Type": "bind", "Source": str(cache.source), "RW": False,
                            "Destination": "/opt/fullmag/source"}],
            }
            self.pair[role] = service
            self.docker.containers[service["Id"]] = service
            compose["services"][role] = {"image": service["Image"], "volumes": []}
        config = hashlib.sha256(canonical(compose)).hexdigest()
        dev = {"schema": "fullmag.docker-build-operation.v1", "phase": "development",
               "attempt": "c" * 32, "state": "succeeded", "compose_project": project,
               "control_volume": self.control.volume, "config_sha256": config,
               "inputs": {"source_root": str(cache.source)},
               "backend_container": "a" * 64, "frontend_container": "b" * 64}
        stop = {**dev, "phase": "iteration", "attempt": "f" * 32, "idle_backend_stopped": True,
                "idle_stop_containers_sha256": _digest(self.pair),
                "backend_started_at": self.pair["backend"]["State"]["StartedAt"],
                "frontend_started_at": self.pair["frontend"]["State"]["StartedAt"],
                "inputs": {"attempt": dev["attempt"], "config_sha256": config, "source_root": str(cache.source)}}
        for row in (stop, dev):
            phase, token = row["phase"], row["attempt"]
            for path in ("verified", "current", f"attempts/{token}/receipt", f"attempts/{token}/terminal"):
                self.control.write(f"{phase}/{path}.json", row)
        self.control.write(self.base + "/idle-stop-containers.json", self.pair)
        self.control.write(self.base + "/idle-preflight.json", {"status": "ok", "active_session": False})
        self.control.write(self.base + "/compose.json", compose)
        ready, drained = ready_owner(), {**owner(), "state": "drained"}
        for row in (ready, drained):
            row.update(owner_token="11111111-1111-4111-8111-111111111111",
                       process_start_token="22222222-2222-4222-8222-222222222222")
        terminal = {"schema": "fullmag.docker-process-tree.v1", "state": "drained",
                    "service_owner": ready, "terminal_service_owner": drained}
        self.control.write(self.base + "/backend-drain.json", {
            "schema": "fullmag.docker-idle-restart-drain.v1", "backend_container_id": "a" * 64,
            "process_receipt_sha256": _digest(terminal), "process_receipt": terminal})
        self.control.write("runtime-control/runtime-service/process-tree.json", terminal)
        self.control.write("runtime-control/runtime-services/OWNER.json", drained)
        self.control.write("runtime-control/runtime-services/docker-client-" + ready["owner_token"] + ".json", ready)
        self.ledger = mock.patch("docker_volume_drained_successor._ledger_observation", return_value="9" * 64)
        self.ledger_probe = self.ledger.start()
        self.addCleanup(self.ledger.stop)
        self.control.on_operation = lambda: self.docker.containers.update({HELPER_ID: self.helper})

    def engine(self, *args):
        if args[0] != "rm":
            return self.docker(*args)
        self.assertEqual(len(args), 2)
        self.assertTrue(self.control.last_operation["daemon_pending"])
        self.assertIn(retirement.PLAN_PATH, self.records)
        self.assertIn(retirement.CLOSING_PATH, self.records)
        self.assertIn("cache-retirement/detach-" + args[1] + ".json", self.records)
        self.assertNotEqual(args[1], HELPER_ID)
        self.removed.append(args[1])
        del self.docker.containers[args[1]]
        if self.after_remove:
            self.after_remove()
        return Completed(stdout=args[1])

    def close(self):
        try:
            return retirement.retire(self.control, self.layout, "task", "owner", docker=self.engine,
                retire_namespaces=lambda keys, op: {"state": "succeeded", "unit_keys": keys},
                close_stopped=True)
        finally:
            self.docker.containers.pop(HELPER_ID, None)

    @unittest.skipUnless(hasattr(os, "fork"), "Linux retirement crash test")
    def test_interruption_after_every_persisted_close_step(self):
        def execute(cut=None):
            pair = CloseTests()
            pair.setUp()
            self.addCleanup(pair.doCleanups)
            original = deepcopy(pair.records)
            shared = {k: v for k, v in pair.docker.volumes.items() if k.startswith("fullmag-shared-")}
            steps = []

            def boundary(*value):
                steps.append(value)
                if cut == len(steps):
                    # Persist only the fake daemon and control, never Python
                    # execution state. An abrupt exit bypasses all finalizers.
                    snapshot.write(json.dumps((steps, pair.records, pair.docker.volumes,
                                               pair.docker.containers, pair.docker.removed,
                                               pair.removed)).encode())
                    snapshot.flush()
                    os.fsync(snapshot.fileno())
                    os._exit(73)

            write, engine = pair.control.write, pair.engine

            def checkpoint(path, value):
                write(path, value)
                boundary("write", path, value.get("state"))

            def command(*args):
                result = engine(*args)
                if args[0] == "rm" or args[:2] == ("volume", "rm"):
                    boundary(*args)
                return result

            with mock.patch.object(pair.control, "write", checkpoint), mock.patch.object(pair, "engine", command):
                if cut is None:
                    pair.close()
                    return steps
                with tempfile.TemporaryFile() as snapshot:
                    pid = os.fork()
                    if pid == 0:
                        try:
                            pair.close()
                        except BaseException:
                            sys.excepthook(*sys.exc_info())
                        finally:
                            os._exit(74)
                    self.assertEqual(os.waitstatus_to_exitcode(os.waitpid(pid, 0)[1]), 73)
                    snapshot.seek(0)
                    (steps, records, pair.docker.volumes, pair.docker.containers,
                     pair.docker.removed, pair.removed) = json.load(snapshot)
                    pair.records.clear()
                    pair.records.update(records)
                    # The old operation's helper is gone with the child. The
                    # next admission must independently verify a new helper.
                    pair.docker.containers.pop(HELPER_ID, None)

            if steps[-1][-1] == "started":
                # We cannot know if the daemon saw the request. Never repeat it.
                before = list(pair.removed)
                for _ in range(2):
                    with self.assertRaisesRegex(retirement.CacheRetirementError, "Unconfirmed previous"):
                        pair.close()
                self.assertEqual(pair.removed, before)
                self.assertFalse(pair.docker.removed)
                self.assertNotIn(retirement.RESULT_PATH, pair.records)
            else:
                result = pair.close()
                self.assertEqual(pair.close(), result)
                self.assertEqual(pair.removed, ["b" * 64, "a" * 64])
                self.assertEqual(len(set(pair.docker.removed)), len(pair.docker.removed))
                self.assertNotIn(pair.control.volume, pair.docker.removed)
                self.assertEqual(pair.docker.volumes, shared)
            for path, value in original.items():
                self.assertEqual(pair.records[path], value)
            return steps

        steps = execute()
        self.assertTrue(any(step[:2] == ("volume", "rm") for step in steps))
        self.assertEqual(sum(step[-1] == "started" for step in steps), 2)
        for index, step in enumerate(steps, 1):
            with self.subTest(step=step):
                self.assertEqual(tuple(execute(index)[-1][:2]), step[:2])

    def test_exact_stopped_pair_fenced_before_detach_helper_kept_and_retry_read_only(self):
        first = self.close()
        self.assertEqual(self.removed, ["b" * 64, "a" * 64])
        self.assertEqual(first["container_cleanup"]["removed_container_ids"], self.removed)
        self.assertEqual(first["container_cleanup"]["stopped_containers"], [])
        self.assertEqual(self.close(), first)
        self.assertEqual(self.control.operations, 1)
        self.assertEqual(len(self.removed), 2)
        self.assertTrue(self.control._assert_live_operation_helper.called)

    def test_unmanaged_or_active_stop_blocks_all_deletions(self):
        before = deepcopy(self.records)
        for key, field, value in (
            ("iteration/current.json", "state", "starting"),
            (self.base + "/idle-preflight.json", "active_session", True),
            (self.base + "/backend-drain.json", "process_receipt_sha256", "d" * 64),
            ("runtime-control/runtime-service/process-tree.json", "state", "starting"),
            ("runtime-control/runtime-services/OWNER.json", "pid", 710),
            ("development/current.json", "backend_container", "1" * 64),
        ):
            with self.subTest(key=key):
                self.records.update(deepcopy(before))
                self.records[key][field] = value
                with self.assertRaises(retirement.CacheRetirementError):
                    self.close()
                self.assertEqual(self.removed, [])
                self.assertEqual(self.docker.removed, [])
                self.assertNotIn(retirement.CLOSING_PATH, self.records)

    def test_start_races_admission(self):
        self.control.on_operation = lambda: self.pair["backend"]["State"].update(Running=True)
        with self.assertRaises(retirement.CacheRetirementError):
            self.close()
        self.assertFalse(self.removed)
        self.assertNotIn(retirement.CLOSING_PATH, self.records)

    def test_retirement_started_by_another_caller_during_admission(self):
        self.control.on_operation = lambda: self.records.update({retirement.PLAN_PATH: {"owner": "other"}})
        with self.assertRaises(retirement.CacheRetirementError):
            self.close()
        self.assertEqual(self.records[retirement.PLAN_PATH], {"owner": "other"})
        self.assertNotIn(retirement.CLOSING_PATH, self.records)

    def test_remaining_service_mount_drift_after_first_detach_blocks_cache_and_backend(self):
        self.after_remove = lambda: self.pair["backend"]["Mounts"][0].update(RW=True)
        with self.assertRaises(retirement.CacheRetirementError):
            self.close()
        self.assertEqual(self.removed, ["b" * 64])
        self.assertEqual(self.docker.removed, [])
        self.assertIn(retirement.CLOSING_PATH, self.records)
        self.pair["backend"]["Mounts"][0].update(RW=False)
        self.after_remove = None
        self.close()
        self.assertEqual(self.removed, ["b" * 64, "a" * 64])

    @unittest.skipUnless(sys.platform.startswith("linux"), "Linux session mount")
    def test_release_probe_uses_pinned_readonly_bind_after_container_is_gone(self):
        import docker_group_close as close
        backend = deepcopy(self.pair["backend"])
        backend["Mounts"] = [{"Type": "bind", "Destination": "/state",
                              "Source": "/verified/state", "RW": True}]
        digest = "d" * 64
        result = mock.Mock(returncode=0, stdout=(digest + "\n").encode())
        with mock.patch("docker_engine_inventory.current_engine", return_value=mock.Mock(engine="podman")), \
                mock.patch("docker_engine_inventory.inspect_consumers", side_effect=AssertionError("detached")), \
                mock.patch("docker_volume_preowner_drained._python_helper_args", return_value=["--entrypoint"]), \
                mock.patch("docker_build_control.bounded_capture", return_value=result) as capture:
            close._released_session(self.control, backend, digest)
            self.assertIn("type=bind,src=/verified/state,dst=/state,readonly", capture.call_args.args[0])
            result.stdout = b"changed\n"
            with self.assertRaises(retirement.CacheRetirementError):
                close._released_session(self.control, backend, digest)

    def test_only_exact_failed_successor_can_follow_a_verified_idle_drain(self):
        from docker_group_close import _diagnostic_successor
        verified = self.records["development/verified.json"]
        verified["state_root"] = "/state-root"
        for role, row in self.pair.items():
            verified[role + "_container"] = row["Id"]
        diagnostic = deepcopy(self.pair)
        for role, row in diagnostic.items():
            row["Id"] = ("d" if role == "backend" else "e") * 64
        diagnostic["backend"]["State"]["ExitCode"] = 1
        diagnostic["backend"]["Mounts"].append({"Destination": "/state", "Type": "bind", "Source": "/state-root"})
        attempt = "1" * 32
        common = dict(verified, attempt=attempt, disk_dispatch_confirmed=True,
                      **{role + "_container": row["Id"] for role, row in diagnostic.items()},
                      **{role + "_started_at": row["State"]["StartedAt"] for role, row in diagnostic.items()})
        before = dict(common, state="outcome-unknown-resources-retained")
        before.pop("disk_dispatch_confirmed")
        proc = dict(state="failed_outcome_retained", api_diagnostic_only=True, api_pid=42,
                    schema="fullmag.docker-process-tree.v1", bootstrap={"created": False})
        shutdown = dict(proc, state="shutdown_unknown", api_exit_code=-15,
                        shutdown_error="no pinned runtime service owner was available for authenticated drain")
        guest = dict(process_receipt=proc, active_session=False, health_state="degraded", current_status=404)
        owner = "runtime-control/runtime-services/OWNER.json"
        writer = "/state/runs/docker-all/session-store/WRITER.owner.json"
        post = dict(attempt=attempt, guest=guest, receipt_sha256=_digest(before),
                    pins={owner: "1" * 64}, locks={"hashes": {writer: "b" * 64}},
                    ids={k: v["Id"] for k, v in diagnostic.items()})
        reconciliation = dict(schema="fullmag.podman-session-release.v1", solve_replayed=False,
                              services_started=False, original_receipt_sha256=_digest(before),
                              request_sha256=_digest(post), release_sha256="b" * 64)
        failed = dict(common, state="failed-confirmed", reconciliation=reconciliation)
        doc = self.records[self.base + "/compose.json"]
        docs = {"development/current.json": failed, "runtime-control/runtime-service/process-tree.json": shutdown}
        for name, value in (("terminal", failed), ("receipt", failed), ("unknown-receipt", before),
                            ("compose", doc), ("process-failure", proc)):
            docs[f"development/attempts/{attempt}/{name}.json"] = value
        for name, value in (("stopped", diagnostic), ("shutdown", shutdown), ("post", post)):
            docs[f"verification/session-writer-release/{attempt}/{name}.json"] = value
        def verify():
            evidence = {owner: "1" * 64}

            def read(path):
                evidence[path] = _digest(docs[path])
                return docs[path]
            return _diagnostic_successor(self.control, verified, read, evidence, _digest(failed))
        with mock.patch("docker_group_close._released_session") as probe:
            self.assertEqual(verify(), (diagnostic, doc))
            probe.assert_called_once()
            for row, key, value in ((shutdown, "api_exit_code", 0), (proc, "service_owner", {}),
                                    (diagnostic["backend"]["State"], "Running", True),
                                    (diagnostic["frontend"]["State"], "ExitCode", 137),
                                    (diagnostic["backend"]["Mounts"][-1], "Source", "/foreign"),
                                    (guest, "active_session", True), (before, "state_root", "/other"),
                                    (reconciliation, "solve_replayed", True)):
                with self.subTest(key=key), mock.patch.dict(row, {key: value}):
                    with self.assertRaises(retirement.CacheRetirementError):
                        verify()

    def test_mount_or_ledger_changed_between_plan_and_fence(self):
        self.ledger_probe.side_effect = ["a" * 64, "b" * 64]
        with self.assertRaises(retirement.CacheRetirementError):
            self.close()
        self.assertFalse(self.removed)
        self.assertNotIn(retirement.CLOSING_PATH, self.records)

    def test_active_backend_requires_operator_stop_before_admission(self):
        self.pair["backend"]["State"].update(Running=True)
        with self.assertRaisesRegex(retirement.CacheRetirementError, "docker-dev-stop-idle"):
            self.close()
        self.assertEqual(self.control.operations, 0)
        self.assertFalse(self.removed)

    def test_foreign_helper_never_excluded_by_labels(self):
        self.control.on_operation = lambda: self.docker.containers.update(
            {"6" * 64: {**self.helper, "Id": "6" * 64}})
        with self.assertRaises(retirement.CacheRetirementError):
            self.close()
        self.assertFalse(self.removed)
        self.assertNotIn(retirement.PLAN_PATH, self.records)

    def test_vanished_service_before_fence_does_not_consume_the_remaining_service(self):
        self.control.on_operation = lambda: self.docker.containers.pop("a" * 64)
        with self.assertRaises(retirement.CacheRetirementError):
            self.close()
        self.assertFalse(self.removed)
        self.assertNotIn(retirement.CLOSING_PATH, self.records)

    def test_prior_intent_without_absence_blocks_replay_and_new_cleanup(self):
        def unknown(*args):
            if args[0] == "rm":
                return Completed(1, stderr="timeout")
            return self.engine(*args)
        with self.assertRaisesRegex(retirement.CacheRetirementError, "timeout"):
            retirement.retire(self.control, self.layout, "task", "owner", docker=unknown,
                              retire_namespaces=lambda keys, op: {}, close_stopped=True)
        self.assertTrue(self.control.last_operation["daemon_pending"])
        self.docker.containers.pop(HELPER_ID, None)
        with self.assertRaisesRegex(retirement.CacheRetirementError, "Unconfirmed previous"):
            self.close()
        self.assertFalse(self.removed)
        self.assertFalse(self.docker.removed)

    def test_preexisting_development_without_either_container_does_not_prove_drain(self):
        self.docker.containers.clear()
        with self.assertRaisesRegex(retirement.CacheRetirementError, "absent|missing"):
            self.close()
        self.assertFalse(self.docker.removed)

    def test_empty_registry_confirmed_against_live_inventory_even_with_control(self):
        self.docker.containers.clear()
        self.records.clear()
        for name in list(self.docker.volumes):
            if not name.startswith("fullmag-shared-"):
                del self.docker.volumes[name]
        with mock.patch.object(retirement, "current_engine", return_value=object()), \
                mock.patch("docker_completed_cache_reconcile.require_namespace_absence",
                           side_effect=retirement.CacheRetirementError("namespace-present")):
            with self.assertRaisesRegex(retirement.CacheRetirementError, "namespace-present"):
                self.close()
        self.assertNotIn(retirement.PLAN_PATH, self.records)
        self.assertFalse(self.docker.removed)

    def test_detach_receipt_must_cover_both_ids(self):
        self.close()
        del self.records["cache-retirement/detach-" + "a" * 64 + ".json"]
        with self.assertRaisesRegex(retirement.CacheRetirementError, "detachment receipt"):
            self.close()
        self.assertEqual(self.control.operations, 1)


class PrivateLedger(unittest.TestCase):
    def test_ledger_reader_mounts_only_the_authenticated_private_subpath(self):
        from docker_volume_drained_successor import _ledger_observation
        from types import SimpleNamespace
        expected = {"volume_name": "control", "environment": {}, "ledger_subpath": "private/ledger"}
        control = SimpleNamespace(volume="control", subpath=lambda s: s,
                                  helper_args=lambda script: ["docker", "run", "--entrypoint", "bash"])
        backend = {"Config": {"Env": []}, "Image": "sha256:" + "a" * 64,
                   "Mounts": [{"Type": "volume", "Driver": "local", "Name": "control",
                               "Destination": "/host-ledger", "RW": True}]}
        result = SimpleNamespace(returncode=0, stdout=b'{"schema_version":"host_resource_ledger.v4","reservations":[]}')
        with mock.patch("docker_group_ledger.retained_profile", return_value=expected), \
                mock.patch("docker_volume_drained_successor.bounded_capture", return_value=result) as capture:
            _ledger_observation(control, {}, {"backend": backend})
            self.assertIn("type=volume,src=control,dst=/ledger,readonly,volume-nocopy,volume-subpath=private/ledger",
                          capture.call_args.args[0])
