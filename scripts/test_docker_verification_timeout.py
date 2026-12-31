"""Only an expired, quiescent MicroLab source check can be closed as failed."""
import copy
import json
import os
import shlex
import subprocess
import sys
import tempfile
import unittest
from pathlib import Path
from types import SimpleNamespace
from unittest.mock import patch

if os.name == 'posix':
    import fcntl

import docker_verification_timeout as recovery
from docker_build_control import BuildControlError, canonical
from docker_volume_verification_interrupted import sha


@unittest.skipUnless(sys.platform.startswith("linux"), "Linux backend transaction")
class InterruptedCheck(unittest.TestCase):
    def setUp(self):
        tmp = tempfile.TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        self.root = Path(tmp.name).resolve()
        self.build = self.root / "private/backend"
        self.build.mkdir(parents=True)
        self.token = "a" * 32
        self.attempt = self.root / "verification/attempts" / self.token
        self.attempt.mkdir(parents=True)
        self.lock = (self.root / "operation.lock").open("wb")
        self.addCleanup(self.lock.close)
        fcntl.flock(self.lock, fcntl.LOCK_EX)
        (self.build / ".fullmag-backend-runtime.lock").touch()
        (self.root / "active").write_text(self.token + "\n")
        (self.attempt / "build.log").touch()
        self.iteration = self.root / "iteration/current.json"
        self.iteration.parent.mkdir()
        self.iteration.write_bytes(b"iteration")
        hashes = {recovery.HARNESS: recovery.ORIGINAL, recovery.DISPATCH: recovery.PREVIOUS_DISPATCH,
                  "Cargo.lock": "2" * 64}
        inputs = dict(container_id="b" * 12, image_id="sha256:" + "5" * 64,
                      source_hashes=hashes, commands=[recovery.COMMAND],
                      scope="microlab-runner-contracts", diagnostic_source_admission=None,
                      runtime_qualification="NOT VERIFIED")
        self.receipt = dict(schema="fullmag.docker-build-operation.v1", phase="verification",
                            attempt=self.token, state="outcome-unknown-resources-retained",
                            error=recovery.TIMEOUT, helper_container="fullmag-control-" + self.token,
                            compose_project="project", control_volume="volume", started_at=2000,
                            finished_at=3805, qualification="source tests only",
                            build_data_qualification="NOT VERIFIED", inputs=inputs, **inputs)
        self.raw = canonical(self.receipt)
        (self.attempt / "receipt.json").write_bytes(self.raw)
        lock = self.lock.fileno()
        self.pin = dict(attempt=self.token, original_sha256=sha(self.raw),
                        iteration_sha256=sha(b"iteration"), started_at=2000,
                        lease_inode=recovery.inode(lock))
        self.witness = patch.object(recovery, "idle_witness", return_value={"service": "first"})
        self.idle = self.witness.start()
        self.addCleanup(self.witness.stop)

    def verify(self, receipt):
        recovery.validate_receipt(receipt, self.token, "project", "volume", "b" * 64,
                                  "sha256:" + "5" * 64, {recovery.HARNESS: recovery.UPDATED,
                                                       recovery.DISPATCH: recovery.CURRENT_DISPATCH,
                                                       "Cargo.lock": "2" * 64})

    def test_exact_inputs_only(self):
        self.verify(self.receipt)
        for key, value in (("scope", "other"), ("phase", "iteration"), ("error", "timeout"),
                           ("helper_container", "other"), ("state", "running"), ("exit_code", 0),
                           ("attempt", "f" * 32), ("finished_at", 2222), ("commands", [["true"]]),
                           ("diagnostic_source_admission", {}), ("image_id", "other"),
                           ("source_hashes", {recovery.HARNESS: recovery.ORIGINAL})):
            with self.subTest(key=key), self.assertRaises(BuildControlError):
                record = copy.deepcopy(self.receipt)
                record[key] = value
                if key in record["inputs"]:
                    record["inputs"][key] = value
                self.verify(record)
        record = copy.deepcopy(self.receipt)
        record["inputs"]["commands"] = [["true"]]
        with self.assertRaises(BuildControlError):
            self.verify(record)

    def run_check(self, expected=None):
        return recovery.transaction(self.root, self.build, self.pin, self.raw, expected)

    def test_preview_no_writes_and_apply_never_releases_owner_or_qualifies(self):
        before = list(self.root.rglob("*"))
        preview = self.run_check()
        self.assertEqual(list(self.root.rglob("*")), before)
        self.assertEqual((self.attempt / "receipt.json").read_bytes(), self.raw)
        result = self.run_check(preview["plan_sha256"])
        self.assertEqual(preview, result)
        terminal = (self.attempt / "terminal.json").read_bytes()
        self.assertEqual((self.attempt / "receipt.json").read_bytes(), terminal)
        self.assertEqual((self.root / "verification/current.json").read_bytes(), terminal)
        value = json.loads(terminal)
        self.assertEqual(value["state"], "failed-confirmed")
        self.assertEqual(value["runtime_qualification"], "NOT VERIFIED")
        self.assertEqual(value["reconciliation"]["command_result"], "unknown")
        self.assertNotIn("exit_code", value)
        self.assertFalse((self.root / "verification/verified.json").exists())
        self.assertEqual((self.root / "active").read_text(), self.token + "\n")
        self.assertEqual((self.attempt / "interrupted/original.json").read_bytes(), self.raw)
        with self.assertRaises(RuntimeError):
            self.run_check(preview["plan_sha256"])

    def test_observer_must_share_guest_kernel_boot(self):
        self.pin["observer"] = {"boot": "not-the-guest-boot"}
        with self.assertRaises(RuntimeError):
            self.run_check()
        self.assertEqual((self.attempt / "receipt.json").read_bytes(), self.raw)

    def test_busy_or_absent_lock_and_foreign_marker_rejected(self):
        with (self.build / ".fullmag-backend-runtime.lock").open("rb") as stream:
            fcntl.flock(stream, fcntl.LOCK_EX)
            with self.assertRaises(BlockingIOError):
                self.run_check()
        fcntl.flock(self.lock, fcntl.LOCK_UN)
        with self.assertRaises(RuntimeError):
            self.run_check()
        fcntl.flock(self.lock, fcntl.LOCK_EX)
        (self.root / "active").write_text("another\n")
        with self.assertRaises(RuntimeError):
            self.run_check()

    def test_changed_evidence_aborts_before_terminal(self):
        preview = self.run_check()
        with self.assertRaises(RuntimeError):
            self.run_check("d" * 64)
        self.idle.side_effect = [{"service": "first"}, {"service": "second"}]
        with self.assertRaises(RuntimeError):
            self.run_check(preview["plan_sha256"])
        self.assertFalse((self.attempt / "terminal.json").exists())
        self.assertEqual((self.attempt / "receipt.json").read_bytes(), self.raw)

    def test_no_extra_files_links_or_changed_records(self):
        for path in (self.iteration, self.attempt / "receipt.json", self.attempt / "build.log",
                     self.attempt / "stdout.log", self.root / "verification/current.json"):
            with self.subTest(path=path):
                previous = path.read_bytes() if path.exists() else None
                path.write_bytes(b"changed")
                with self.assertRaises(RuntimeError):
                    self.run_check()
                if previous is None:
                    path.unlink()
                else:
                    path.write_bytes(previous)
        (self.attempt / "terminal.json").symlink_to(self.root / "missing")
        with self.assertRaises(RuntimeError):
            self.run_check()

    @patch.object(os, "getpid", return_value=42)
    def test_every_process_must_predate_verification(self, _pid):
        proc = self.root / "proc"
        (proc / "3").mkdir(parents=True)
        (proc / "stat").write_text("btime 100\n")
        for tick, accepted in ((2, True), (9999999999, False)):
            (proc / "3/stat").write_text("3 (daemon ) io) S " + "0 " * 18 + str(tick))
            if accepted:
                self.assertEqual(recovery.processes(proc, 2000), [[3, 2]])
            else:
                with self.assertRaises(RuntimeError):
                    recovery.processes(proc, 2000)

    @patch.object(os, "getpid", return_value=42)
    def test_wait_for_transient_process_without_exempting_any_pid(self, _pid):
        proc = self.root / "proc"
        (proc / "stat").parent.mkdir()
        (proc / "stat").write_text("btime 100\n")
        for pid, tick in ((1, 2), (7, 9999999999)):
            (proc / str(pid)).mkdir()
            (proc / str(pid) / "stat").write_text(f"{pid} (python3) S " + "0 " * 18 + str(tick))
        stat_file = proc / "7/stat"
        stat_file.unlink()
        with patch("time.sleep", side_effect=lambda delay: (proc / "7").rmdir()):
            self.assertEqual(recovery.processes(proc, 2000), [[1, 2]])

    def test_resume_only_own_partial_publication(self):
        plan = self.run_check()["plan_sha256"]
        publish = recovery._publish
        for fail_before in ("current.json", "terminal.json"):
            def interrupt(path, *args):
                if path.name == fail_before:
                    raise RuntimeError("interrupted")
                publish(path, *args)

            with patch.object(recovery, "_publish", interrupt), self.assertRaisesRegex(RuntimeError, "interrupted"):
                self.run_check(plan)
            self.assertFalse((self.attempt / "terminal.json").exists())
            self.assertEqual(self.run_check()["plan_sha256"], plan)
            self.assertEqual((self.root / "active").read_text(), self.token + "\n")
        self.run_check(plan)
        self.assertTrue((self.attempt / "terminal.json").is_file())

    def test_disconnect_after_terminal_checks_evidence_read_only(self):
        self.pin.update(owner={"Id": "c" * 64, "StartedAt": "2026-01-01T10:00:00Z"},
                        services={"backend": {"Id": "b" * 64}}, compose_project="project",
                        control_volume="volume")
        digest = self.run_check()["plan_sha256"]
        self.run_check(digest)
        args = SimpleNamespace(attempt=self.token, helper_id="c" * 64, backend_id="b" * 64,
                               expected_plan_sha256=digest, receipt_sha256=sha(self.raw))
        control = SimpleNamespace(volume="volume", project="project",
                                  read_bytes=lambda name: (self.root / name).read_bytes())
        with patch.object(recovery, "wait_original_helper") as wait:
            result = recovery.confirm_completion(control, args, self.raw)
            self.assertEqual(result["plan_sha256"], digest)
            wait.assert_called_once_with(control, self.pin["owner"])
            args.helper_id = "e" * 64
            with self.assertRaises(BuildControlError):
                recovery.confirm_completion(control, args, self.raw)
            args.helper_id = "c" * 64
            (self.root / "verification/current.json").write_bytes(b"other")
            with self.assertRaises(BuildControlError):
                recovery.confirm_completion(control, args, self.raw)
            self.assertEqual((self.root / "verification/current.json").read_bytes(), b"other")

    def test_guest_and_nanosecond_service_start(self):
        self.witness.stop()
        compile(recovery.guest_code(), "<verification-transaction>", "exec")
        self.assertAlmostEqual(recovery.timestamp({"StartedAt": "2026-12-30T20:07:06.406547473Z"}),
                               1798661226.4065475, places=5)


@unittest.skipUnless(os.name == "posix", "Linux recipe boundary")
class RecipeDispatch(unittest.TestCase):
    def test_exact_pins_for_preview_and_apply(self):
        with tempfile.TemporaryDirectory() as directory:
            scripts = Path(directory) / "scripts"
            scripts.mkdir()
            (scripts / "fullmag_storage.py").write_text("raise AssertionError('unexpected fallback')\n")
            shell = scripts / "just_storage_shell.sh"
            shell.write_bytes(Path(__file__).with_name(shell.name).read_bytes())
            entry = scripts / "docker_volume_verification_interrupted.py"
            entry.write_text("import json,sys\nprint(json.dumps(sys.argv[1:]))\n")
            recipe = (f'python3 "{entry}" --timed-out-microlab --source-root \'/work tree\' '
                      f"--attempt '{'1'*32}' --receipt-sha256 '{'2'*64}' "
                      f"--helper-id '{'3'*64}' --backend-id '{'4'*64}'")
            apply = f" --apply --expected-plan-sha256 '{'5'*64}'"

            def dispatch(command):
                return subprocess.run(["bash", str(shell), command], text=True, timeout=10,
                                      env={**os.environ, "FULLMAG_STORAGE_PYTHON": sys.executable},
                                      capture_output=True)

            for text in (recipe, recipe + apply):
                result = dispatch(text)
                self.assertEqual(result.returncode, 0, result.stderr)
                self.assertEqual(json.loads(result.stdout), shlex.split(text)[2:])
            interrupted = recipe.replace("--timed-out-microlab", "--interrupted-microlab")
            for text in (interrupted, interrupted + apply):
                result = dispatch(text)
                self.assertEqual(result.returncode, 0, result.stderr)
                self.assertEqual(json.loads(result.stdout), shlex.split(text)[2:])
            for bad in (recipe + " --apply", recipe.replace("3"*64, "3"*12),
                        recipe + apply + " extra", recipe.replace("--backend-id", "--helper-id")):
                self.assertEqual(dispatch(bad).returncode, 2)


@unittest.skipUnless(sys.platform.startswith("linux"), "Linux host observer")
class InterruptedObserver(unittest.TestCase):
    def setUp(self):
        self.token = "a" * 32
        self.hashes = {recovery.HARNESS: sha(Path(recovery.checks.__file__).read_bytes()),
                       recovery.DISPATCH: "2" * 64}
        inputs = dict(scope="microlab-runner-contracts", commands=[recovery.COMMAND],
                      container_id="b" * 12, image_id="sha256:" + "5" * 64,
                      diagnostic_source_admission=None, runtime_qualification="NOT VERIFIED",
                      backend_container_id="b" * 64, cargo_home="/build/cargo",
                      qa_target=recovery.checks.QA_TARGET,
                      controller_sha256=sha(recovery.checks.CHECK_SCRIPT.encode()),
                      source_hashes=self.hashes)
        self.receipt = dict(schema="fullmag.docker-build-operation.v1", phase="verification",
                            attempt=self.token, state="running", compose_project="project",
                            control_volume="volume", helper_container="fullmag-control-" + self.token,
                            qualification="source tests only", build_data_qualification="NOT VERIFIED",
                            inputs=inputs, host_observer=recovery.checks.microlab_observer(),
                            started_at=2000, attempt_limit=256,
                            log_byte_limit=33554432, minimum_free_bytes=34359738368,
                            filesystem_before={"available_bytes": 100000000000}, **inputs)

    def verify(self, receipt, *, replay=False):
        recovery.validate_interrupted_receipt(receipt, self.token, "project", "volume", "b" * 64,
                                              "sha256:" + "5" * 64, self.hashes, replay=replay)

    def test_running_receipt_is_only_an_unknown_result(self):
        self.verify(self.receipt)
        final = json.loads(recovery.failed_receipt(canonical(self.receipt), "d" * 64))
        self.assertEqual(final["state"], "failed-confirmed")
        self.assertEqual(final["reconciliation"]["command_result"], "unknown")
        self.assertEqual(final["reconciliation"]["failure"], "verification-observer-interrupted")
        self.assertNotIn("exit_code", final)

    def test_reject_other_states_inputs_and_terminal_fields(self):
        for key, value in (("state", "starting"), ("phase", "iteration"), ("scope", "other"),
                           ("attempt", "f" * 32), ("helper_container", "other"), ("exit_code", 0),
                           ("finished_at", 3000), ("source_hashes", {}), ("image_id", "other")):
            with self.subTest(key=key), self.assertRaises(BuildControlError):
                record = copy.deepcopy(self.receipt)
                record[key] = value
                self.verify(record)
        record = copy.deepcopy(self.receipt)
        record["inputs"]["commands"] = [["true"]]
        with self.assertRaises(BuildControlError):
            self.verify(record)

    def test_rejects_changed_qa_execution_even_with_matching_top_level_fields(self):
        for key, value in (("backend_container_id", "d" * 64), ("cargo_home", "/other"),
                           ("qa_target", "/other"), ("controller_sha256", "d" * 64)):
            with self.subTest(field=key), self.assertRaises(BuildControlError):
                record = copy.deepcopy(self.receipt)
                record[key] = record["inputs"][key] = value
                self.verify(record)

    def test_pre_qa_metadata_can_only_confirm_a_previously_published_terminal(self):
        old = copy.deepcopy(self.receipt)
        for key in ("backend_container_id", "cargo_home", "qa_target", "controller_sha256"):
            del old["inputs"][key], old[key]
        with self.assertRaises(BuildControlError):
            self.verify(old)
        self.verify(old, replay=True)

    def test_requires_original_boot_pid_namespace_and_verified_guest_script(self):
        for field in ("boot_id", "pid_namespace", "script_sha256", "pid"):
            with self.subTest(field=field), self.assertRaises(BuildControlError):
                record = copy.deepcopy(self.receipt)
                record["host_observer"][field] = "changed"
                self.verify(record)
        unbound = dict(self.receipt)
        del unbound["host_observer"]
        with self.assertRaises(BuildControlError):
            self.verify(unbound)
        self.verify(unbound, replay=True)  # Only an already published result can be acknowledged.
        self.hashes[recovery.HARNESS] = "0" * 64
        with self.assertRaises(BuildControlError):
            self.verify(self.receipt)

    def test_hidden_or_live_original_observer_blocks_recovery(self):
        observer = self.receipt["host_observer"]
        with self.assertRaises(BuildControlError):
            recovery.require_observer_exit(observer)
        with patch.object(os, "pidfd_open", side_effect=PermissionError, create=True):
            with self.assertRaises(BuildControlError):
                recovery.require_observer_exit(observer)
        with patch.object(os, "pidfd_open", side_effect=ProcessLookupError, create=True) as lookup:
            recovery.require_observer_exit(observer)
            lookup.assert_called_once_with(os.getpid())

    def test_late_exec_cannot_start_after_interrupted_publication(self):
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            attempt = root / "verification" / "attempts" / self.token
            attempt.mkdir(parents=True)
            active, receipt = root / "active", attempt / "receipt.json"
            active.write_text(self.token + "\n")
            receipt.write_bytes(canonical(self.receipt))
            check = recovery.checks.CHECK_SCRIPT.replace("pathlib.Path('/build')", f"pathlib.Path({directory!r})")
            check = check.replace("pathlib.Path('/opt/fullmag/control')", f"pathlib.Path({directory!r})")
            check = check.replace("cwd='/opt/fullmag/source'", "cwd=str(root)")

            def invoke():
                return subprocess.run(
                    [sys.executable, "-IB", "-c", check, "--microlab-attempt", self.token,
                     sys.executable, "-IB", "-c", "print('command ran')"],
                    env={"CARGO_HOME": "/build/cargo", "FULLMAG_TOOLCHAIN_IMAGE_ID": "sha256:" + "5" * 64},
                    text=True, capture_output=True, timeout=5)

            ok = invoke()
            self.assertEqual(ok.returncode, 0, ok.stderr)
            self.assertEqual(ok.stdout.strip(), "command ran")
            for marker, changed in ((active, b"different\n"), (receipt, recovery.failed_receipt(
                    canonical(self.receipt), "d" * 64)), (attempt / "terminal.json", b"{}")):
                with self.subTest(marker=marker.name):
                    marker.write_bytes(changed)
                    stopped = invoke()
                    self.assertNotEqual(stopped.returncode, 0)
                    self.assertIn("inactive MicroLab verification", stopped.stderr)
                    self.assertNotIn("command ran", stopped.stdout)
                    active.write_text(self.token + "\n")
                    receipt.write_bytes(canonical(self.receipt))

    def test_host_scan_resolves_nested_relative_source(self):
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory).resolve()
            source = root / "selected"
            source.mkdir()
            cwd = root / "nested" / "child"
            cwd.mkdir(parents=True)
            row = root / "proc" / "123"
            row.mkdir(parents=True)
            (row / "cwd").symlink_to(cwd, target_is_directory=True)
            (row / "cmdline").write_bytes(
                b"python3\0scripts/docker_volume_checks.py\0--source-root=../../selected\0")
            with self.assertRaises(BuildControlError):
                recovery.host_inactive(source, proc=row.parent)

    def test_running_receipt_authenticates_original_helper(self):
        helper = "c" * 64
        row = dict(Id=helper, Image="sha256:" + "5" * 64, RestartCount=0,
                   State=dict(Status="running", StartedAt="2026-01-01T10:00:00Z",
                              Pid=123, OOMKilled=False))
        replies = [SimpleNamespace(stdout=canonical([row])), SimpleNamespace(stdout=b"2128:123\n")]
        control = SimpleNamespace(_inspect_operation_helper=lambda *args, **kwargs: None)
        with patch.object(recovery, "docker_capture", side_effect=replies):
            with patch.object(recovery, "_validate_helper_logged", return_value="READY\nLOGGED\n"):
                with patch.object(recovery, "timestamp", return_value=2001):
                    owner, lease = recovery.owner_identity(control, self.receipt, helper)
        self.assertEqual(owner["Id"], helper)
        self.assertEqual(lease, "2128:123")

    def test_host_scan_rejects_live_selected_observer_only(self):
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory).resolve()
            source = root / "selected"
            source.mkdir()
            proc = root / "proc"
            row = proc / "123"
            row.mkdir(parents=True)
            (row / "cmdline").write_bytes(b"python3\0scripts/docker_volume_checks.py\0--source-root\0/other\0")
            self.assertEqual(recovery.host_inactive(source, proc=proc)["state"], "no-exact-manager")
            (row / "cmdline").write_bytes(
                b"python3\0scripts/docker_volume_checks.py\0--source-root\0" + os.fsencode(source) + b"\0")
            with self.assertRaises(BuildControlError):
                recovery.host_inactive(source, proc=proc)
            (row / "cmdline").unlink()
            with self.assertRaises(BuildControlError):
                recovery.host_inactive(source, proc=proc)
