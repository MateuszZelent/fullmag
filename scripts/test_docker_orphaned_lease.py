"""Contracts for reporting and releasing an orphaned control lease; Docker is faked."""
from __future__ import annotations

import hashlib
import json
import os
from pathlib import Path
import shutil
import subprocess
import sys
import tempfile
import unittest
from unittest import mock

try:
    import fcntl
except ImportError:  # Windows skips this suite below.
    fcntl = None

import docker_build_control as build
import docker_orphaned_lease as lease

ATTEMPT = "a" * 32
OTHER = "b" * 32
VOLUME = "fullmag-build-control-fullmag-worktree-test"
PROJECT = "fullmag-worktree-test"
HELPER_ID = "c" * 64


class LocalControl(build.BuildControl):
    """Run the image-owned scripts in local Bash on a temporary control root."""

    def __init__(self, root):
        self.root = Path(root)
        self.project, self.volume, self.namespace = PROJECT, VOLUME, ""
        self.identity = {"source_root": "/work/closed tree", "worktree_id": "test"}
        self.namespace_registry_sha256 = None
        self._active_operation = None

    def helper_args(self, script, *, name=None, initialize=False):
        return ["bash", "-euo", "pipefail", "-c", script.replace("/control", str(self.root)),
                "helper", "--mount", f"type=volume,src={VOLUME},dst=/control,volume-nocopy"]

    def space(self):
        return {"available_bytes": 1024 ** 4}


class FakeDocker:
    """Answer only the read-only queries that the lease code may ask."""

    def __init__(self):
        self.containers = {}
        self.names = set()
        self.running_builds = b""
        self.repair_visible = True
        self.calls = []

    def __call__(self, *args, allow_failure=False, timeout=90, **_):
        self.calls.append(args)
        code, out, err = 0, b"", b""
        if args[0] == "inspect" and args[1].startswith("fullmag-orphaned-lease-"):
            out = json.dumps([{"Id": HELPER_ID}]).encode()
            if self.repair_visible:
                self.containers[HELPER_ID] = args[1]
        elif args[0] == "inspect":
            if args[1] not in self.names:
                code, err = 1, f"Error: No such object: {args[1]}\n".encode()
        elif args[0] == "ps" and "name=^/" in " ".join(args):
            pass
        elif args[0] == "ps":
            out = "".join(f"{key}\t{name}\n" for key, name in self.containers.items()).encode()
        elif args[:3] == ("buildx", "history", "ls"):
            out = self.running_builds
        elif args[0] == "info":
            out = b"engine-1\n"
        else:
            raise AssertionError(f"unexpected Docker command: {args}")
        return subprocess.CompletedProcess(args, code, out, err)


@unittest.skipUnless(sys.platform == "linux", "The image-owned scripts need Linux Bash, flock and stat")
class OrphanedLeaseTests(unittest.TestCase):
    def setUp(self):
        temporary = tempfile.TemporaryDirectory()
        self.addCleanup(temporary.cleanup)
        self.root = Path(temporary.name).resolve() / "volume"
        self.root.mkdir()
        (self.root / "operation.lock").touch()
        self.control = LocalControl(self.root)
        self.docker = FakeDocker()
        for target in ("docker_orphaned_lease.docker_capture",
                       "docker_volume_activation_reconcile.docker_capture"):
            patcher = mock.patch(target, self.docker)
            patcher.start()
            self.addCleanup(patcher.stop)

    def interrupt(self, phase="toolchain", *, receipt=True, **changes):
        directory = self.root / phase / "attempts" / ATTEMPT
        directory.mkdir(parents=True)
        (directory / "build.log").write_bytes(b"partial log\n")
        if receipt:
            (directory / "receipt.json").write_text(json.dumps({
                "schema": lease.OPERATION_SCHEMA, "phase": phase, "state": "building", "attempt": ATTEMPT,
                "compose_project": PROJECT, "control_volume": VOLUME,
                "helper_container": "fullmag-control-" + ATTEMPT, **changes}))
        (self.root / "active").write_text(ATTEMPT + "\n")
        return directory

    def files(self):
        return {str(path.relative_to(self.root)): path.read_bytes()
                for path in self.root.rglob("*") if path.is_file()}

    def preview(self):
        plan = lease.build_plan(self.control, ATTEMPT)
        return plan, hashlib.sha256(build.canonical(plan)).hexdigest()

    def test_release_removes_only_the_marker_and_keeps_logs_and_receipts(self):
        for phase, receipt in (("toolchain", True), ("development", True), ("resume", False)):
            with self.subTest(phase=phase):
                self.interrupt(phase, receipt=receipt)
                before = self.files()
                plan, plan_sha = self.preview()
                self.assertEqual(self.files(), before)  # The preview is read-only.
                self.assertEqual(plan["phase"], phase)
                result = lease.release(self.control, ATTEMPT, plan_sha)
                self.docker.containers.clear()
                after = self.files()
                before.pop("active")
                self.assertEqual({name: after.pop(name) for name in before}, before)
                journal = f"orphaned-lease/{ATTEMPT}/{plan_sha}/"
                self.assertEqual(set(after), {journal + "plan.json", journal + "receipt.json"})
                self.assertEqual(json.loads(after[journal + "receipt.json"])["original_outcome"], "unknown-retained")
                self.assertTrue(result["receipt"].endswith(journal + "receipt.json"))
                # A repeated apply confirms the same release instead of failing.
                self.assertEqual(lease.release(self.control, ATTEMPT, plan_sha), result)
                self.docker.containers.clear()
                shutil.rmtree(self.root / phase)
                shutil.rmtree(self.root / "orphaned-lease")

    def test_apply_completes_the_receipt_after_an_interruption_behind_the_unlink(self):
        self.interrupt()
        plan, plan_sha = self.preview()
        lease.release(self.control, ATTEMPT, plan_sha)
        self.docker.containers.clear()
        receipt = self.root / f"orphaned-lease/{ATTEMPT}/{plan_sha}/receipt.json"
        expected = receipt.read_bytes()
        receipt.unlink()
        lease.release(self.control, ATTEMPT, plan_sha)
        self.assertEqual(receipt.read_bytes(), expected)

    def test_plan_refuses_live_or_unrecognized_state_without_writing(self):
        def helper():
            self.docker.names.add("fullmag-control-" + ATTEMPT)

        def service():
            self.docker.containers["d" * 64] = PROJECT + "-backend-1"

        def building():
            self.docker.running_builds = b'{"ref":"x"}\n'

        def second_phase():
            (self.root / "resume/attempts" / ATTEMPT).mkdir(parents=True)

        def other_marker():
            (self.root / "active").write_text(OTHER + "\n")

        def malformed_marker():
            (self.root / "active").write_text("not a token\n")

        def linked_log():
            os.link(self.root / "toolchain/attempts" / ATTEMPT / "build.log", self.root / "alias")

        for change, message in ((helper, "still exists"), (service, "backend-1"), (building, "BuildKit"),
                                (second_phase, "exactly one"), (other_marker, "different attempt"),
                                (malformed_marker, "different attempt"), (linked_log, "authenticate")):
            with self.subTest(change=change.__name__):
                self.setUp()
                self.interrupt()
                change()
                before = self.files()
                with self.assertRaisesRegex(build.BuildControlError, message):
                    self.preview()
                self.assertEqual(self.files(), before)

    def test_phases_with_their_own_recovery_and_foreign_receipts_are_refused(self):
        for phase in ("activation", "cache-retirement", "unheard-of"):
            with self.subTest(phase=phase):
                self.setUp()
                self.interrupt(phase)
                with self.assertRaisesRegex(build.BuildControlError, "no orphaned-lease release"):
                    self.preview()
        self.setUp()
        self.interrupt(compose_project="fullmag-worktree-other")
        with self.assertRaisesRegex(build.BuildControlError, "does not belong"):
            self.preview()

    def test_apply_rejects_a_stale_plan_a_busy_lock_and_a_late_consumer(self):
        directory = self.interrupt()
        _, plan_sha = self.preview()
        with self.assertRaisesRegex(build.BuildControlError, "reviewed plan"):
            lease.release(self.control, ATTEMPT, "0" * 63 + "1")

        with (self.root / "operation.lock").open() as held:
            fcntl.flock(held, fcntl.LOCK_EX)
            before = self.files()
            with self.assertRaisesRegex(build.BuildControlError, "LOCK-BUSY"):
                lease.release(self.control, ATTEMPT, plan_sha)
            self.assertEqual(self.files(), before)

        real = lease._external_proof

        def late(control, attempt, phase, *, allowed_container=None):
            if allowed_container is not None:
                self.docker.containers["d" * 64] = PROJECT + "-frontend-1"
            return real(control, attempt, phase, allowed_container=allowed_container)

        with mock.patch.object(lease, "_external_proof", late), \
                self.assertRaisesRegex(build.BuildControlError, "frontend-1"):
            lease.release(self.control, ATTEMPT, plan_sha)
        self.assertEqual(self.files(), before)

        self.docker.containers.clear()
        with (directory / "build.log").open("ab") as log:
            log.write(b"late write\n")
        with self.assertRaisesRegex(build.BuildControlError, "reviewed plan"):
            lease.release(self.control, ATTEMPT, plan_sha)
        self.assertTrue((self.root / "active").exists())

    def test_locked_helper_rechecks_pins_and_does_nothing_without_commit(self):
        directory = self.interrupt()
        plan, _ = self.preview()
        script = lease._release_script(plan, root=str(self.root))
        before = self.files()
        run = subprocess.run(["bash", "-c", script], input=b"", capture_output=True, timeout=20)
        self.assertEqual((run.returncode, run.stdout), (71, b"LOCKED\n"))
        self.assertEqual(self.files(), before)
        (directory / "terminal.json").write_text("{}")
        run = subprocess.run(["bash", "-c", script], input=b"COMMIT\n", capture_output=True, timeout=20)
        self.assertNotEqual(run.returncode, 0)
        self.assertNotIn(b"LOCKED", run.stdout)
        self.assertTrue((self.root / "active").exists())

    def test_namespace_alias_of_the_operation_lock_is_accepted(self):
        self.interrupt()
        plan, _ = self.preview()
        registry_lock = self.root.parent / "operation.lock"
        os.link(self.root / "operation.lock", registry_lock)
        script = lease._release_script(plan, root=str(self.root), lock=str(registry_lock))
        run = subprocess.run(["bash", "-c", script], input=b"COMMIT\n", capture_output=True, timeout=20)
        self.assertEqual((run.returncode, run.stdout), (0, b"LOCKED\nRELEASED\n"), run.stderr)
        self.assertFalse((self.root / "active").exists())

    def test_report_names_attempt_phase_and_the_matching_repair(self):
        release = f"docker-dev-reconcile-orphaned-lease '/work/closed tree' {ATTEMPT}"
        pair = {"d" * 64: PROJECT + "-backend-1", "e" * 64: PROJECT + "-frontend-1"}
        for phase, helper, containers, expected in (
                ("toolchain", False, {}, release), ("development", False, {}, release),
                ("toolchain", False, pair, release),
                ("toolchain", True, {}, "docker-dev-reconcile-toolchain"),
                ("development", False, pair, "docker-dev-reconcile-development"),
                ("resume", False, pair, "docker-dev-reconcile-resume"),
                ("iteration", False, pair, "docker-dev-reconcile-offline"),
                ("activation", False, pair, "docker-dev-reconcile-offline"),
                ("activation", False, {}, "No supported repair"),
                ("resume", True, {}, "docker-volume-development.md"),
                ("cache-retirement", True, {}, f"completed {ATTEMPT}@<receipt-sha256>")):
            with self.subTest(phase=phase, helper=helper, containers=len(containers)):
                self.setUp()
                self.interrupt(phase)
                self.docker.containers.update(containers)
                if helper:
                    self.docker.names.add("fullmag-control-" + ATTEMPT)
                message = str(lease.active_lease_error(self.control))
                self.assertIn(f"attempt {ATTEMPT}, phase {phase}, receipt state building", message)
                self.assertIn(expected, message)
                self.assertIsNone(lease.active_lease_error(self.control, allowed_attempt=ATTEMPT))

    def test_printed_and_dispatched_recipes_exist(self):
        justfile = (Path(__file__).resolve().parents[1] / "justfile").read_text(encoding="utf-8")
        routes = {*lease._LIVE_HELPER_ROUTES.values(), *lease._STOPPED_PAIR_ROUTES.values(),
                  "docker-dev-reconcile-orphaned-lease"}
        for route in routes:
            self.assertRegex(justfile, rf"(?m)^{route.split()[0]} ")

    def test_lease_helper_error_names_the_marker_and_keeps_the_generic_case(self):
        self.interrupt()
        before = self.files()
        with self.assertRaisesRegex(lease.ActiveLeaseError, f"attempt {ATTEMPT}, phase toolchain"):
            with self.control.operation("cache-retirement", {}, minimum_free_bytes=build.MIN_FREE_CONTROL_BYTES):
                self.fail("a blocked operation must not start")
        self.assertEqual(self.files(), before)
        (self.root / "active").unlink()
        with (self.root / "operation.lock").open() as held:
            fcntl.flock(held, fcntl.LOCK_EX)
            with self.assertRaisesRegex(build.ControlHelperExited, "before acknowledging"):
                with self.control.operation("toolchain", {}):
                    self.fail("a busy operation lock must not admit an operation")

    @unittest.skipUnless(shutil.which("just"), "requires just")
    def test_recipe_previews_by_default_and_requires_the_plan_for_apply(self):
        root = Path(__file__).resolve().parents[1]
        with tempfile.TemporaryDirectory() as directory:
            probe = Path(directory) / "python-probe"
            probe.write_text(f"#!{sys.executable}\nimport json, sys\n"
                             "if sys.argv[1:2] != ['-c']: print(json.dumps(sys.argv[1:]))\n")
            probe.chmod(0o700)

            def run(*args):
                return subprocess.run(["just", "docker-dev-reconcile-orphaned-lease", *args], cwd=root,
                                      env={**os.environ, "FULLMAG_STORAGE_PYTHON": str(probe)},
                                      capture_output=True, text=True, timeout=15)

            plan, image = "3" * 64, "sha256:" + "4" * 64
            base = ["-B", str(root / "scripts/docker_orphaned_lease.py"),
                    "--source-root", "/work/closed tree", "--attempt", ATTEMPT]
            apply = ["--apply", "--expected-plan-sha256", plan]
            for args, tail in (((), []), (("true", plan), apply),
                               (("true", plan, image), ["--helper-image", image, *apply])):
                result = run("/work/closed tree", ATTEMPT, *args)
                self.assertEqual(result.returncode, 0, result.stderr)
                self.assertEqual(json.loads(result.stdout), base + tail)
            for args in ((ATTEMPT, "true"), (ATTEMPT, "false", plan), (ATTEMPT, "yes", plan),
                         (ATTEMPT + "; echo extra",), (ATTEMPT, "true", plan[:-1])):
                with self.subTest(args=args):
                    result = run("/work/closed tree", *args)
                    self.assertNotEqual(result.returncode, 0)
                    self.assertEqual(result.stdout, "")


if __name__ == "__main__":
    unittest.main()
