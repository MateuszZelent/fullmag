"""One test process may itself run a Rust test in a child process."""

import unittest
from pathlib import Path
import subprocess
from unittest.mock import Mock, patch

from run_rkky_qualification import single_target_summary


class SummaryTests(unittest.TestCase):
    def test_only_binaries_in_the_exact_qa_target_are_selected(self):
        import docker_qualification as qa

        binary = qa.QA_TARGET + "/release/deps/mtj-1"
        self.assertEqual(qa.qualified_binary(binary), binary)
        for path in (qa.QA_TARGET + "-other/test", qa.QA_TARGET + "/../test", qa.QA_TARGET + "//test",
                     "/workspace/.fullmag-build/cargo-targets/rkky/test", "/opt/fullmag/package/bin/fullmag-api"):
            with self.subTest(path=path), self.assertRaises(qa.BuildControlError):
                qa.qualified_binary(path)

    def test_selected_package_and_snapshot_are_verified_before_a_pass_can_be_published(self):
        import docker_qualification as qa

        root = Path(__file__).resolve().parents[1]
        identity = {"project_name": "fullmag-worktree-x", "checkout_kind": "worktree",
                    "source_root": str(root)}
        actual = {"Name": "/fullmag-worktree-x-backend-1", "Id": "a" * 64, "Image": "sha256:" + "b" * 64,
                  "State": {"StartedAt": "start", "Health": {"Status": "healthy"}}}
        source = {"source": {"git_sha": "c" * 40}, "source_snapshot_id": "sha256:" + "d" * 64}
        for drift in (False, True):
            with self.subTest(drift=drift), patch.object(qa, "compose_source_identity", return_value=identity), \
                    patch.object(qa, "capture", side_effect=[source, {} if drift else source]), \
                    patch.object(qa, "engine_scope"), patch.object(qa, "admit_backend_mounts"), \
                    patch.object(qa, "resolve_layout", return_value={"project_id":"cache"}), \
                    patch.object(qa, "admit_cargo_home", return_value="/build/cargo") as admit, \
                    patch.object(qa.codegen, "_running_service", return_value=(actual["Id"], actual)), \
                    patch.object(qa.codegen, "_backend_documents", return_value=({}, {}, "e" * 64, "hashes")), \
                    patch.object(qa.codegen, "_validate_backend", return_value=({"commit": "c" * 40}, "", "")), \
                    patch.object(qa.codegen, "_probe_source", return_value=({}, "digest")), \
                    patch.object(qa.codegen, "_source_matches", return_value=True), \
                    patch.object(qa, "BuildControl") as controller:
                operation = {"receipt": {}, "daemon_pending": False}
                controller.return_value.operation.return_value.__enter__.return_value = operation
                def check():
                    with qa.qualification(root, source, "rkky", None) as session:
                        admit.assert_called_once_with(actual, {"project_id":"cache"})
                        self.assertEqual(session.backend, actual["Id"])
                        self.assertEqual(operation["receipt"]["state"], "running")
                        session.finish(0)
                        if drift:
                            self.fail("source drift escaped the pre-publication check")
                if drift:
                    with self.assertRaisesRegex(qa.BuildControlError, "snapshot"):
                        check()
                else:
                    check()
                    self.assertEqual(operation["receipt"]["state"], "succeeded")

    def test_backend_names_are_checked_before_preparing_or_writing(self):
        import docker_qualification as qa

        selected = Path(__file__).resolve().parents[1]
        identity = {"project_name": "fullmag-worktree-x", "checkout_kind": "worktree",
                    "source_root": str(selected)}
        actual = {"Name": "/fullmag-worktree-x-backend-1", "Id": "a" * 64, "Image": "sha256:" + "b" * 64,
                  "State": {"StartedAt": "start", "Health": {"Status": "healthy"}}}
        with patch.object(qa, "compose_source_identity", return_value=identity), \
                patch.object(qa, "capture", return_value={}), patch.object(qa, "engine_scope"), \
                patch.object(qa.codegen, "_running_service", return_value=(actual["Id"], actual)), \
                patch.object(qa, "BuildControl") as controller:
            with self.assertRaisesRegex(qa.BuildControlError, "selected backend"):
                with qa.qualification(selected, {}, "rkky", "another-backend") as _:
                    self.fail("foreign service was admitted")
            controller.assert_not_called()

    def test_lost_qa_client_retains_durable_lease_until_reconciled(self):
        import docker_qualification as qa

        state = {"daemon_pending": False, "receipt": {}}
        session = qa.Qualification(state, "a" * 64, None, "/build/cargo")
        disconnected = subprocess.CompletedProcess([], 1, "", "client disconnected")
        with patch.object(qa, "docker_argv", side_effect=lambda *args: ["fixture", *args]), \
                patch.object(qa.subprocess, "run", return_value=disconnected):
            with self.assertRaises(qa.ControlOutcomeUnknown):
                session.execute(session.backend, ["cargo", "test", "--locked"])
        self.assertTrue(state["daemon_pending"])

    def test_exclusive_guest_wrapper_preserves_known_nonzero_results(self):
        import docker_qualification as qa

        state = {"daemon_pending": False, "receipt": {}}
        session = qa.Qualification(state, "a" * 64, "b" * 64, "/build/cargo")
        def finish(argv, **kwargs):
            self.assertTrue(state["daemon_pending"])
            self.assertIn(session.backend, argv)
            self.assertIn(qa.CHECK_SCRIPT, argv)
            self.assertIn("CARGO_HOME=/build/cargo", argv)
            return subprocess.CompletedProcess(argv, 75, "", "busy\nFULLMAG_QA_EXIT=" + "f" * 32 + ":75\n")
        with patch.object(qa, "docker_argv", side_effect=lambda *args: ["fixture", *args]), \
                patch.object(qa, "uuid4", return_value=Mock(hex="f" * 32)), \
                patch.object(qa.subprocess, "run", side_effect=finish):
            proc = session.execute(session.backend, ["cargo", "test", "--locked"])
            self.assertEqual(proc.returncode, 75)
            self.assertEqual(proc.stderr, "busy")
            self.assertFalse(state["daemon_pending"])
            with self.assertRaises(qa.BuildControlError):
                session.execute("other", ["cargo", "test", "--locked"])

    def test_only_outer_harness_is_counted(self):
        child = "test result: ok. 1 passed; 0 failed; 0 ignored;"
        self.assertEqual(single_target_summary(child + "\n" + child), (1, 0, 0))
        self.assertEqual(
            single_target_summary(child + "\ntest result: ok. 12 passed; 0 failed; 0 ignored;"),
            (12, 0, 0),
        )

    def test_failures_and_ignored_tests_reject_a_group(self):
        good = "test result: ok. 1 passed; 0 failed; 0 ignored;"
        for bad in ["test result: FAILED.", "test result: ok. 2 passed; 0 failed; 1 ignored;"]:
            with self.assertRaises(RuntimeError):
                single_target_summary(bad + "\n" + good)
        with self.assertRaises(RuntimeError):
            single_target_summary("no test was run")
