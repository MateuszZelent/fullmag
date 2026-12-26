import copy
import hashlib
import json
import shutil
import tempfile
import unittest
from pathlib import Path
from types import SimpleNamespace
from unittest.mock import patch

from docker_build_control import BuildControlError
from docker_volume_held_fem_study import (
    archive_pin, confirm_helper_release, failure_log_pin, inspect_held_study, plan_digest,
    validate_archive_options, verify_frozen_store,
)


class HeldStudyTests(unittest.TestCase):
    def setUp(self):
        temp = tempfile.TemporaryDirectory()
        self.addCleanup(temp.cleanup)
        self.root = Path(temp.name)
        self.objects = self.root / "objects" / "sha256"
        self.objects.mkdir(parents=True)
        self.run_id = "run-live-" + "7" * 64
        self.relax, self.eigen = ["script-execution-" + x * 64 for x in ("a", "b")]
        self.plan = {
            "schema_version": "study_plan.v4", "study_id": "original-study", "revision": 1,
            "steps": [
                {"step_id": self.relax, "enabled": True, "kind": {"kind": "primitive", "stage_kind": "relax"},
                 "completion_dependencies": [], "inputs": [],
                 "outputs": [{"data_kind": "artifact", "port_id": "relax_handoff"}]},
                {"step_id": self.eigen, "enabled": True, "kind": {"kind": "primitive", "stage_kind": "eigenmodes"},
                 "completion_dependencies": [self.relax], "inputs": [{"data_kind": "artifact",
                     "port_id": "relax_handoff", "required": True, "source": {"kind": "step_output",
                     "case_id": "default", "port": "relax_handoff", "step_id": self.relax}}]},
            ],
        }
        self.intent = {"run_id": self.run_id, "specification": {
            "requested_execution": {"backend": "fem", "device": "gpu", "mode": "strict", "precision": "double"},
            "study": {"study_id": "original-study", "plan_version": "study_plan.v4"}}}
        self.repin_plan()
        catalog_ref = self.put(b'{"schema_version":"study_catalog.v1"}')
        self.intent["study_catalog_object_ref"] = self.intent["specification"]["study_catalog_sha256"] = catalog_ref
        self.tasks = []
        for step in (self.eigen, self.relax):
            task_id = "task-" + hashlib.sha256((self.run_id + "\0" + step).encode()).hexdigest()
            self.tasks.append({"task_id": task_id, "input_fingerprint": "c" * 64, "lifecycle": "accepted",
                               "readiness": {"state": "blocked", "reason": "accepted_task_awaiting_preparation"},
                               "artifact_ids": []})
        self.catalog = {"schema_version": "run_catalog.v1", "run_id": self.run_id, "revision": 1, "tasks": self.tasks}

    def put(self, raw):
        digest = hashlib.sha256(raw).hexdigest()
        (self.objects / digest).write_bytes(raw)
        return digest

    def repin_plan(self):
        digest = self.put(json.dumps(self.plan).encode())
        self.intent["study_object_ref"] = self.intent["specification"]["study"]["plan_sha256"] = digest

    def test_graph_joins_both_immutable_steps_to_catalog_and_lease(self):
        proof = inspect_held_study(self.root, self.intent, self.catalog, self.tasks[0]["task_id"])
        self.assertEqual(proof["eigenmodes_task"], self.tasks[0]["task_id"])
        self.assertEqual(proof["relax_task"], self.tasks[1]["task_id"])
        self.assertEqual(proof["plan_sha256"], self.intent["study_object_ref"])
        self.assertEqual(proof["catalog_sha256"], self.intent["study_catalog_object_ref"])

    def test_refuses_foreign_or_missing_task_and_activity_on_either_task(self):
        variants = [dict(task_id="task-foreign"), dict(artifact_ids=["result"]),
                    dict(lifecycle="running"), dict(readiness={"state": "ready"}), dict(extra=True)]
        for change in variants:
            for index in (0, 1):
                with self.subTest(change=change, index=index), self.assertRaises(ValueError):
                    catalog = copy.deepcopy(self.catalog)
                    catalog["tasks"][index].update(change)
                    inspect_held_study(self.root, self.intent, catalog, self.tasks[0]["task_id"])
        with self.assertRaises(ValueError):
            inspect_held_study(self.root, self.intent, self.catalog, self.tasks[1]["task_id"])
        with self.assertRaises(ValueError):
            inspect_held_study(self.root, self.intent, dict(self.catalog, revision=2), self.tasks[0]["task_id"])

    def test_refuses_wrong_dependency_even_when_new_study_object_hash_is_valid(self):
        for field in ("completion_dependencies", "inputs"):
            original = self.plan["steps"][1][field]
            self.plan["steps"][1][field] = []
            self.repin_plan()
            with self.subTest(field=field), self.assertRaises(ValueError):
                inspect_held_study(self.root, self.intent, self.catalog, self.tasks[0]["task_id"])
            self.plan["steps"][1][field] = original

    def test_refuses_changed_referenced_object_and_linked_cas_parent(self):
        catalog_file = self.objects / self.intent["study_catalog_object_ref"]
        catalog_file.write_bytes(b"changed")
        with self.assertRaises(ValueError):
            inspect_held_study(self.root, self.intent, self.catalog, self.tasks[0]["task_id"])
        real_objects = self.root / "renamed"
        self.objects.rename(real_objects)
        self.objects.symlink_to(real_objects, target_is_directory=True)
        with self.assertRaisesRegex(ValueError, "linked object path"):
            inspect_held_study(self.root, self.intent, self.catalog, self.tasks[0]["task_id"])

    def test_exact_failure_and_nanosecond_age(self):
        owner = {"state": "failed", "children": [{"role": "compute", "status": "exited_success"},
                                                  {"role": "preparation", "status": "exited_failure"}]}
        raw = (b"accepted FEM preparation scheduler failed: supervise scheduled FEM preparation: preflight: "
               b"verify host preparation lease commitment: compute-node sample is not current for admission: "
               b"collected_at=2026-12-09T17:36:44.790083475+00:00, evaluated_at=2026-12-09T17:37:15.597554802+00:00, "
               b"freshness=Stale, schema_matches=true, node_matches=true, runtime_owner_matches=true, "
               b"policy_epoch_matches=true, host_owner_matches=true, host_owner_epoch_matches=true: "
               b"host admission requires a current sample for the active compute-node owner\n")
        self.assertEqual(failure_log_pin(owner, raw)["sample_age_ns"], 30_807_471_327)
        for unsafe in (raw.replace(b"17:37:15.597554802", b"17:37:14.790083475"),
                       raw.replace(b"schema_matches=true", b"schema_matches=false"), raw + b"second failure"):
            with self.assertRaises(BuildControlError):
                failure_log_pin(owner, unsafe)
        with self.assertRaises(BuildControlError):
            failure_log_pin(dict(owner, state="unknown"), raw)

    def test_archive_requires_reviewed_archive_only_plan_and_identical_lease(self):
        plan = {"schema": "fullmag.docker-held-fem-study-archive-plan.v1", "store": {"lease_task": "task-eigen"}}
        digest = plan_digest(plan)
        record = {"store": plan["store"], "held_study_plan": plan, "held_study_plan_sha256": digest}
        self.assertEqual(archive_pin(record, digest, retire_only=True), digest)
        self.assertIsNone(archive_pin({}, None, retire_only=False))
        for changed, reviewed, retire in [(record, None, True), (record, "1" * 64, True), (None, digest, True),
                                         (record, digest, False), (dict(record, store={}), digest, True)]:
            with self.assertRaises(BuildControlError):
                archive_pin(changed, reviewed, retire_only=retire)

    def test_only_the_unstarted_generated_ledger_reader_can_be_retired(self):
        from docker_build_control import MAX_DOCUMENT_BYTES, control_read_script
        from docker_volume_held_fem_study import pending_reader_pin
        token, helper_id = "1" * 32, "2" * 64
        relative = "development/attempts/" + token + "/group-ledger.json"
        script = control_read_script("/control/" + relative, MAX_DOCUMENT_BYTES)
        helper_args = lambda body: ["run", "--entrypoint", "/bin/bash", "image", "-euo", "pipefail", "-c", body]
        control = SimpleNamespace(path=lambda path: "/control/" + path, helper_args=helper_args)
        zero = "0001-01-01T00:00:00Z"
        config = {"Image": "image", "Cmd": ["lease"], "Entrypoint": ["/bin/bash"], "Hostname": "original",
                  "User": "65532:65532", "Labels": {"com.docker.compose.service": "build-control"}}
        host = {"AutoRemove": True, "ReadonlyRootfs": True, "NetworkMode": "none",
                "RestartPolicy": {"Name": "no", "MaximumRetryCount": 0}, "OomKillDisable": False}
        original = {"Image": "sha256:" + "3" * 64, "Mounts": [{"Name": "private", "Destination": "/control"}],
                    "HostConfig": host, "Config": config}
        reader = {**original, "Id": helper_id, "Created": "2026-12-09T18:30:33.272156643Z", "ExecIDs": None,
                  "RestartCount": 0, "State": {"Status": "created", "Running": False, "Paused": False,
                      "Restarting": False, "OOMKilled": False, "Dead": False, "Pid": 0, "ExitCode": 0,
                      "Error": "", "StartedAt": zero, "FinishedAt": zero},
                  "Config": dict(config, Cmd=helper_args(script)[4:], Hostname=helper_id[:12]),
                  "HostConfig": dict(host, OomKillDisable=None)}
        proof = pending_reader_pin(control, token, helper_id, original, reader)
        self.assertEqual((proof["container_id"], proof["control_record"]), (helper_id, relative))
        invalid = [{"State": dict(reader["State"], StartedAt=reader["Created"])}, {"ExecIDs": ["active"]},
                   {"Id": "4" * 64}, {"Mounts": [{"Destination": "/state"}]}, {"RestartCount": 1},
                   {"Config": dict(reader["Config"], Cmd=helper_args(script + "; arbitrary command")[4:])},
                   {"HostConfig": dict(host, NetworkMode="host")}, {"HostConfig": dict(host, AutoRemove=False)}]
        for change in invalid:
            with self.subTest(change=change), self.assertRaises(BuildControlError):
                pending_reader_pin(control, token, helper_id, original, dict(reader, **change))

    def test_control_reads_and_publications_use_the_existing_activation_helper(self):
        from docker_volume_held_fem_study import original_control
        token, identifier = "a" * 32, "b" * 64
        control = SimpleNamespace(_namespace_guard=lambda script: "namespace; " + script,
                                  _inspect_operation_helper=lambda *args, **kwargs: identifier,
                                  helper_args=lambda *args, **kwargs: ["original-template"])
        with patch("docker_volume_activation_reconcile._probe_helper_absence", return_value=None), \
                patch("docker_volume_activation_reconcile._validate_helper", return_value=({}, identifier)), \
                patch("docker_volume_activation_reconcile._validate_helper_logged"):
            held = original_control(control, token)
            cmd = held.helper_args("read-or-publish")
            self.assertIn("exec", cmd)
            self.assertNotIn("run", cmd)
            self.assertIn(identifier, cmd)
            self.assertIn(token, cmd[-1])
            self.assertTrue(cmd[-1].startswith("namespace; "))
            self.assertTrue(cmd[-1].endswith("read-or-publish"))
            self.assertEqual(held.helper_args("lease-protocol", name="check-template"), ["original-template"])
            with self.assertRaises(BuildControlError):
                held.helper_args("initialize", initialize=True)
        with patch("docker_volume_activation_reconcile._probe_helper_absence", return_value="verified-absent"):
            self.assertIs(original_control(control, token), control)

    def test_guest_observation_retries_brief_contention_but_requires_the_writer_lock(self):
        import ast
        from unittest.mock import Mock
        from docker_volume_preparation_abort import _store_probe
        with patch("docker_volume_preparation_abort.docker_capture", return_value=SimpleNamespace(stdout=b"{}")) as run:
            _store_probe("backend", {}, held_fem_study=True)
        program = ast.parse(run.call_args.args[-1])
        lock = next(node for node in program.body if isinstance(node, ast.FunctionDef) and node.name == "lock_for_probe")
        for times, attempts, succeeds in [([0, .1], [BlockingIOError(), None], True), ([0, 3], [BlockingIOError()], False)]:
            flock = Mock(side_effect=attempts)
            clock = SimpleNamespace(monotonic=Mock(side_effect=times), sleep=Mock())
            variables = dict(time=clock, fcntl=SimpleNamespace(flock=flock, LOCK_EX=2, LOCK_NB=4),
                             CATALOG_FAILURE=False, HELD_FEM_STUDY=True)
            exec(compile(ast.Module(body=[lock], type_ignores=[]), "<actual store probe>", "exec"), variables)
            if succeeds:
                variables["lock_for_probe"](17)
                self.assertEqual(flock.call_count, 2)
            else:
                with self.assertRaises(BlockingIOError):
                    variables["lock_for_probe"](17)

    def test_refuses_unrelated_archive_options_and_ambiguous_stop(self):
        from docker_volume_stop_diagnostic import stop_diagnostic
        args = SimpleNamespace(held_fem_study_plan_sha256="f" * 64, fresh_state=True)
        validate_archive_options(args, retire_only=True)
        args.native_contract = ["other-contract"]
        with self.assertRaises(BuildControlError):
            validate_archive_options(args, retire_only=True)
        for preview, apply, digest in [(False, False, None), (True, True, None),
                                      (False, True, None), (True, False, "f" * 64)]:
            with self.subTest(preview=preview, apply=apply), self.assertRaises(BuildControlError):
                stop_diagnostic(SimpleNamespace(held_fem_study=True, pending_activation="a" * 32,
                                                preview=preview, apply=apply, expected_plan_sha256=digest))

    def test_cold_host_proof_detects_a_changed_lease_and_new_release(self):
        state = self.root / "state"
        root = state / "runs/docker-all/session-store"
        shutil.copytree(self.objects, root / "objects" / "sha256")
        run = root / "runs" / self.run_id
        lease = "preparation_resource_leases/resource/token.json"
        (run / lease).parent.mkdir(parents=True)
        documents = {"run_intent.json": self.intent, "run_catalog.json": self.catalog, lease: {"state": "active"}}
        pins = {}
        for name, value in documents.items():
            path = run / name
            raw = json.dumps(value).encode()
            path.write_bytes(raw)
            pins[str(path.relative_to(root))] = hashlib.sha256(raw).hexdigest()
        graph = inspect_held_study(root, self.intent, self.catalog, self.tasks[0]["task_id"])
        store = {"run_id": run.name, "run_ids": [run.name], "lease_task": self.tasks[0]["task_id"],
                 "study": graph, "store_pins": pins, "run_inventory": {
                     "directories": ["preparation_resource_leases", "preparation_resource_leases/resource"],
                     "files": sorted(documents)}}
        verify_frozen_store(state, store)
        (run / lease).write_bytes(b'{"state": "released"}')
        with self.assertRaises(BuildControlError):
            verify_frozen_store(state, store)
        (run / lease).write_bytes(json.dumps(documents[lease]).encode())
        (run / "start_release.json").write_bytes(b"{}")
        with self.assertRaises(BuildControlError):
            verify_frozen_store(state, store)

    def test_completed_helper_requires_its_terminal_marker_and_lease_release(self):
        digest = lambda raw: hashlib.sha256(raw).hexdigest()
        marker, receipt = b"original marker", b"original unknown receipt"
        record = {"activation_attempt": "a" * 32, "request_id": "original", "activation_outcome": "accepted-preparation-failed",
                  "held_study_plan": {"helper_id": "c" * 64, "activation_receipt_sha256": digest(receipt),
                                      "marker_sha256": digest(marker)}}
        root = "activation/attempts/" + record["activation_attempt"]
        marker_path = "backend/script-activation-" + digest(b"original") + "/activation.json"
        raw = json.dumps(record).encode()
        files = {root + "/preparation-abort/terminal.json": raw, root + "/receipt.json": receipt, marker_path: marker,
                 root + "/terminal.json": json.dumps({"state": "failed-confirmed", "activation_state": record["activation_outcome"],
                                                      "preparation_abort_sha256": digest(raw)}).encode(),
                 "preparation-abort/current.json": raw}
        control = SimpleNamespace(read=lambda name: json.loads(files[name]),
                                  read_bytes=lambda name, **_: files.get(name))
        with patch("docker_volume_fresh_runtime._assert_exact_absence") as absent:
            confirm_helper_release(control, record)
            absent.assert_called_once_with("c" * 64, "original activation helper")
            for name in ("active", marker_path, root + "/receipt.json"):
                with self.subTest(name=name), patch.dict(files, {name: b"changed"}), self.assertRaises(BuildControlError):
                    confirm_helper_release(control, record)

    def test_cancelled_before_spawn_needs_exact_evidence(self):
        from docker_volume_held_fem_study import verify_cancelled_permit
        task = {**self.tasks[0], "lifecycle": "cancelled"}
        stop = dict(schema_version="task_cancellation_intent.v1", task=self.tasks[0],
                    expected_catalog_revision=1, run_id=self.run_id, request_sha256="b" * 64,
                    cancellation_id="cancel-live-" + "c" * 64, reason="Interrupted", created_at="2026-01-02T03:04:05Z")
        lease = dict(heartbeat_sequence=0, acquired_at="a", heartbeat_at="a", released_at="b",
                     run_id=self.run_id, task_id=task["task_id"], state="released")
        row = dict(state="released", preparation_launch_gate={"state": "closed"},
                   host_id="host", request_sha256="d" * 64, identity={"store_id": "store"})
        proof = dict(schema_version="host_resource_release_proof.v1", kind="preparation_no_spawn",
                     host_id="host", store_id="store", request_sha256=row["request_sha256"],
                     released_preparation_lease=lease, unadmitted_task=task)
        def check(row=row, stop=stop, lease=lease, proof=proof):
            verify_cancelled_permit(row, lease, task, stop, proof)
        check()
        for change in (dict(lease={**lease, "heartbeat_sequence": 1}),
                       dict(proof={**proof, "kind": "preparation_admission_absent"}),
                       dict(proof={**proof, "store_id": "another"}),
                       dict(proof={**proof, "preparation_receipt": {}}),
                       dict(row={**row, "preparation_launch_gate": {"state": "pending"}}),
                       dict(stop={**stop, "task": self.tasks[1]})):
            with self.subTest(change=change), self.assertRaises(ValueError):
                check(**change)

    def test_cancelled_graph_needs_exact_task_and_no_outputs(self):
        self.intent["specification"]["requested_execution"]["device"] = "cpu"
        self.plan["schema_version"] = self.intent["specification"]["study"]["plan_version"] = "study_plan.v2"
        self.plan["steps"] = [dict(step_id="relax", enabled=True,
                                   kind={"kind": "primitive", "stage_kind": "relax"})]
        self.repin_plan()
        task_id = "task-" + hashlib.sha256((self.run_id + "\0relax").encode()).hexdigest()
        self.catalog.update(revision=3, tasks=[{**self.tasks[0], "task_id": task_id, "lifecycle": "cancelled"}])
        def verify():
            return inspect_held_study(self.root, self.intent, self.catalog, task_id, cancelled=True)
        self.assertEqual(verify()["relax_task"], task_id)
        self.catalog["tasks"][0]["artifact_ids"] = ["started"]
        with self.assertRaises(ValueError):
            verify()
