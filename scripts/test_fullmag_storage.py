"""Behavioral regression checks for the project storage boundary (stdlib only)."""

import json
import errno
import hashlib
import io
import os
from contextlib import contextmanager
from pathlib import Path
import shutil
import stat
import subprocess
import sys
import tempfile
import unittest
from unittest.mock import patch

import fullmag_storage as storage


class StorageTests(unittest.TestCase):
    def test_logged_command_preserves_unicode_log_with_legacy_console(self):
        payload = "\u2009WARN\u2009 dependencies\n".encode("utf-8")
        log_path = self.project / "compiler.log"
        console_bytes = io.BytesIO()
        console = io.TextIOWrapper(console_bytes, encoding="cp1252", errors="strict")
        command = [sys.executable, "-B", "-c",
                   f"import sys; sys.stdout.buffer.write({payload!r}); sys.stdout.buffer.flush()"]
        with patch.object(sys, "stdout", console):
            result = storage._run_logged_command(command, self.repo, dict(os.environ), log_path)
        console.flush()
        self.assertEqual(result.returncode, 0)
        self.assertEqual(log_path.read_bytes(), payload)
        self.assertIn(b"\\u2009WARN\\u2009", console_bytes.getvalue())

    def setUp(self):
        isolated_env = {key: value for key, value in os.environ.items() if key not in storage.MANAGED_VARIABLES}
        environment = patch.dict(os.environ, isolated_env, clear=True)
        environment.start()
        self.addCleanup(environment.stop)
        self.temp = tempfile.TemporaryDirectory()
        self.addCleanup(self.temp.cleanup)
        # Windows runners may expose TEMP through an 8.3 short-name alias.
        # Author fixture paths canonically, as required by the storage guard.
        self.project = Path(self.temp.name).resolve() / "project"
        self.repo = self.project / "fullmag"
        self.repo.mkdir(parents=True)
        subprocess.run(["git", "init", "--quiet", str(self.repo)], check=True)
        self.env = {}

    def resolve(self, **kwargs):
        profile = kwargs.pop("profile", "test")
        return storage.resolve_layout(self.repo, profile=profile, environ=self.env, **kwargs)

    def test_storage_uses_canonical_project_root_and_is_stable(self):
        layout = self.resolve()
        expected_root = self.project / "storage"
        self.assertEqual(Path(layout["storage_root"]), expected_root)
        self.assertEqual(Path(layout["project_root"]), self.project)
        self.assertEqual(Path(layout["worktrees_root"]), self.project / "worktrees")
        self.assertEqual(layout, self.resolve())
        self.assertFalse(expected_root.exists())

    def test_frontend_container_target_is_linux_safe_on_windows(self):
        layout = self.resolve()
        expected_target = "/fullmag-frontend" if os.name == "nt" else layout["frontend_root"]
        self.assertEqual(layout["env"]["FULLMAG_FRONTEND_CONTAINER_ROOT"], expected_target)

    def test_windows_checkout_storage_override_is_rejected(self):
        if os.name != "nt":
            self.skipTest("Windows checkout storage boundary")
        self.env["FULLMAG_PROJECT_STORAGE_ROOT"] = str(self.repo / "storage")
        with self.assertRaises(storage.StorageError):
            self.resolve(profile="windows-native")
        self.assertFalse((self.repo / "storage").exists())

    def test_registered_main_checkout_storage_is_explicit_and_shared(self):
        custom = self.repo / "storage"
        custom.mkdir()
        (custom / ".fullmag-storage.json").write_text(json.dumps({
            "schema": storage.SCHEMA, "project_root": str(self.project)}))
        self.assertEqual(Path(self.resolve()["storage_root"]), self.project / "storage")
        (self.repo / ".env").write_text(f'FULLMAG_PROJECT_STORAGE_ROOT="{custom}"\n')
        main = self.resolve()
        self.assertEqual(Path(main["storage_root"]), custom)
        subprocess.run(["git", "-C", str(self.repo), "-c", "user.name=Test", "-c",
                        "user.email=test@example.invalid", "commit", "--quiet", "--allow-empty", "-m", "fixture"], check=True)
        worktree = self.project / "worktrees" / "task"
        subprocess.run(["git", "-C", str(self.repo), "worktree", "add", "--quiet", "--detach", str(worktree)], check=True)
        other = storage.resolve_layout(worktree, profile="test", environ={})
        self.assertEqual(other["storage_root"], main["storage_root"])
        self.assertNotEqual(other["build_root"], main["build_root"])

    def test_main_checkout_storage_rejects_foreign_marker(self):
        custom = self.repo / "storage"
        custom.mkdir()
        (custom / ".fullmag-storage.json").write_text(json.dumps({
            "schema": storage.SCHEMA, "project_root": str(self.project / "foreign")}))
        self.env["FULLMAG_PROJECT_STORAGE_ROOT"] = str(custom)
        with self.assertRaises(storage.StorageError):
            self.resolve()

    def test_registered_other_checkout_descendant_is_rejected(self):
        for relative in ("other-storage", "nested/storage", "storage/nested"):
            custom = self.repo / relative
            custom.mkdir(parents=True, exist_ok=True)
            (custom / ".fullmag-storage.json").write_text(json.dumps({
                "schema": storage.SCHEMA, "project_root": str(self.project)}))
            self.env["FULLMAG_PROJECT_STORAGE_ROOT"] = str(custom)
            with self.subTest(path=relative), self.assertRaises(storage.StorageError):
                self.resolve()

    def test_registered_main_storage_cannot_contain_additional_worktree(self):
        custom = self.repo / "storage"
        custom.mkdir()
        (custom / ".fullmag-storage.json").write_text(json.dumps({
            "schema": storage.SCHEMA, "project_root": str(self.project)}))
        self.env["FULLMAG_PROJECT_STORAGE_ROOT"] = str(custom)
        records = [{"worktree": str(self.repo)}, {"worktree": str(custom / "task")}]
        with patch.object(storage, "worktree_records", return_value=records):
            with self.assertRaises(storage.StorageError):
                self.resolve()

    def test_inventory_ignores_non_registration_json_arrays(self):
        layout = self.resolve()
        index = Path(layout["storage_root"]) / "index"
        index.mkdir(parents=True)
        (index / "metrics-history.json").write_text("[]", encoding="utf-8")
        result = storage.inventory(layout)
        self.assertEqual(result["records"], [])
        self.assertEqual(result["worktree_count"], 1)

    def test_dotenv_storage_root_and_process_precedence(self):
        project_root = self.project
        custom = self.project / "configured-storage"
        custom.mkdir()
        (custom / ".fullmag-storage.json").write_text(json.dumps({
            "schema": storage.SCHEMA, "project_root": str(project_root)}))
        (self.repo / ".env").write_text(
            f'FULLMAG_PROJECT_STORAGE_ROOT="{custom}"\nUNRELATED_SECRET=ignored\n')
        self.assertEqual(Path(self.resolve()["storage_root"]), custom)
        self.assertNotIn("UNRELATED_SECRET", storage.storage_dotenv(self.repo))
        self.env["FULLMAG_PROJECT_STORAGE_ROOT"] = str(project_root / "storage")
        self.assertEqual(Path(self.resolve()["storage_root"]), project_root / "storage")

    def test_dotenv_invalid_path_is_not_silently_replaced(self):
        (self.repo / ".env").write_text("FULLMAG_PROJECT_STORAGE_ROOT=relative/path\n")
        with self.assertRaises(storage.StorageError):
            self.resolve()

    def test_dotenv_rejects_duplicate_managed_keys_and_reparse_points(self):
        dotenv = self.repo / ".env"
        dotenv.write_text(
            "FULLMAG_PROJECT_STORAGE_ROOT=/one\n"
            "FULLMAG_PROJECT_STORAGE_ROOT=/two\n",
            encoding="utf-8",
        )
        with self.assertRaises(storage.StorageError):
            storage.storage_dotenv(self.repo)

        dotenv.unlink()
        external = self.project / "external.env"
        external.write_text("FULLMAG_PROJECT_STORAGE_ROOT=/outside\n", encoding="utf-8")
        try:
            dotenv.symlink_to(external)
        except OSError as error:
            if os.name == "nt":
                self.skipTest(f"Host cannot create a symlink: {error}")
            raise
        with self.assertRaises(storage.StorageError):
            storage.storage_dotenv(self.repo)

    def test_nested_worktree_uses_common_project_and_isolated_build(self):
        subprocess.run(["git", "-C", str(self.repo), "-c", "user.name=Test", "-c",
                        "user.email=test@example.invalid", "commit", "--quiet", "--allow-empty", "-m", "fixture"], check=True)
        worktree = self.project / "worktrees" / "nested" / "task"
        subprocess.run(["git", "-C", str(self.repo), "worktree", "add", "--quiet", "--detach", str(worktree)], check=True)
        main = self.resolve()
        other = storage.resolve_layout(worktree, profile="test", environ={})
        self.assertEqual(main["storage_root"], other["storage_root"])
        self.assertNotEqual(main["build_root"], other["build_root"])

    def test_worktree_reads_main_dotenv_without_local_copy(self):
        project_root = self.project
        subprocess.run(["git", "-C", str(self.repo), "-c", "user.name=Test", "-c",
                        "user.email=test@example.invalid", "commit", "--quiet", "--allow-empty", "-m", "fixture"], check=True)
        worktree = self.project / "worktrees" / "task"
        subprocess.run(["git", "-C", str(self.repo), "worktree", "add", "--quiet", "--detach", str(worktree)], check=True)
        custom = self.project / "host-storage"
        custom.mkdir()
        (custom / ".fullmag-storage.json").write_text(json.dumps({
            "schema": storage.SCHEMA, "project_root": str(project_root)}))
        (self.repo / ".env").write_text(f'FULLMAG_PROJECT_STORAGE_ROOT="{custom}"\n')
        self.assertFalse((worktree / ".env").exists())
        layout = storage.resolve_layout(worktree, profile="test", environ={})
        self.assertEqual(Path(layout["storage_root"]), custom)
        self.assertNotEqual(layout["build_root"], self.resolve()["build_root"])

    def test_cargo_intermediate_override_cannot_escape_profile(self):
        self.env["CARGO_BUILD_BUILD_DIR"] = str(self.project / "outside")
        with self.assertRaises(storage.StorageError):
            self.resolve(profile="windows-native-fdm-cpu-dev")
        self.assertFalse((self.project / "storage").exists())

    def test_windows_intermediates_are_short_isolated_and_keep_final_target(self):
        for profile in storage.WINDOWS_WORKSPACE_STORAGE_PROFILES.values():
            layout = self.resolve(profile=profile)
            with self.subTest(profile=profile):
                self.assertEqual(Path(layout["env"]["CARGO_BUILD_BUILD_DIR"]), Path(layout["build_root"]) / "b")
                self.assertEqual(Path(layout["env"]["CARGO_TARGET_DIR"]), Path(layout["build_root"]) / "cargo-target")
        self.assertNotIn("CARGO_BUILD_BUILD_DIR", self.resolve()["env"])
        self.env["CARGO_BUILD_BUILD_DIR"] = str(Path(layout["build_root"]) / "custom")
        self.assertEqual(self.resolve(profile=profile)["env"]["CARGO_BUILD_BUILD_DIR"], self.env["CARGO_BUILD_BUILD_DIR"])

    def test_cargo_default_intermediates_reject_redirect_before_and_after_resolve(self):
        layout = self.resolve(profile="windows-native-fdm-cpu-dev")
        intermediate = Path(layout["env"]["CARGO_BUILD_BUILD_DIR"])
        outside = self.project / "outside"
        outside.mkdir()
        intermediate.parent.mkdir(parents=True)
        try:
            intermediate.symlink_to(outside, target_is_directory=True)
        except OSError as error:
            if os.name != "nt":
                raise
            result = subprocess.run(["cmd", "/c", "mklink", "/J", str(intermediate), str(outside)], capture_output=True)
            if result.returncode:
                self.skipTest(f"Host cannot create a symlink/junction: {error}")
        with self.assertRaises(storage.StorageError):
            self.resolve(profile="windows-native-fdm-cpu-dev")
        with self.assertRaises(storage.StorageError):
            storage.initialize(layout)
        self.assertEqual(list(outside.iterdir()), [])

    def test_override_outside_storage_is_rejected_before_creation(self):
        self.env["CARGO_TARGET_DIR"] = str(self.project / "random-target")
        with self.assertRaises(storage.StorageError):
            self.resolve()
        self.assertFalse((self.project / "storage").exists())

    def test_windows_child_storage_overrides_are_rejected_before_creation(self):
        for variable in (
            "FULLMAG_WINDOWS_STATE_ROOT",
            "FULLMAG_WINDOWS_FRONTEND_ROOT",
            "FULLMAG_WINDOWS_NODE_MODULES_ROOT",
            "FULLMAG_WINDOWS_CONTROL_ROOM_NODE_MODULES_ROOT",
            "FULLMAG_WINDOWS_CARGO_HOME",
            "FULLMAG_WINDOWS_RUSTUP_HOME",
            "FULLMAG_WINDOWS_PNPM_ROOT",
        ):
            self.env[variable] = str(self.project / f"{variable.lower()}-outside")
            with self.subTest(variable=variable), self.assertRaises(storage.StorageError):
                self.resolve(profile="windows-fem-cpu")
            self.assertFalse((self.project / "storage").exists())
            self.env.pop(variable)

    def test_storage_must_not_be_checkout_or_drive_root(self):
        for path in (self.repo, self.project, Path(self.repo.anchor)):
            self.env["FULLMAG_PROJECT_STORAGE_ROOT"] = str(path)
            with self.subTest(path=path), self.assertRaises(storage.StorageError):
                self.resolve()

    def test_relative_override_rejected(self):
        self.env["FULLMAG_WINDOWS_BUILD_ROOT"] = "../build"
        with self.assertRaises(storage.StorageError):
            self.resolve()

    def test_arbitrary_storage_root_cannot_initialize_itself(self):
        alternate = self.project.parent / "random-storage"
        self.env["FULLMAG_PROJECT_STORAGE_ROOT"] = str(alternate)
        with self.assertRaises(storage.StorageError):
            self.resolve()
        self.assertFalse(alternate.exists())

    def test_profile_cannot_escape(self):
        with self.assertRaises(storage.StorageError):
            storage.resolve_layout(self.repo, profile="../elsewhere", environ={})

    def test_marker_and_foreign_marker(self):
        layout = self.resolve()
        storage.initialize(layout)
        storage.initialize(layout)
        self.assertTrue(Path(layout["frontend_root"]).is_dir())
        marker = Path(layout["storage_root"]) / ".fullmag-storage.json"
        data = json.loads(marker.read_text())
        data["project_root"] = str(self.project / "another")
        marker.write_text(json.dumps(data))
        with self.assertRaises(storage.StorageError):
            storage.initialize(layout)

    def test_docker_runtime_initialization_omits_host_build_roots(self):
        layout = self.resolve(profile="docker-all-gpu")

        storage.initialize_runtime(layout)

        root = Path(layout["storage_root"])
        self.assertTrue((root / "index").is_dir())
        self.assertTrue((root / "locks").is_dir())
        self.assertTrue(Path(layout["runs_root"]).is_dir())
        for field in ("build_root", "cache_root", "temp_root", "runtime_root", "frontend_root"):
            with self.subTest(field=field):
                self.assertFalse(Path(layout[field]).exists())

    def test_complete_initialization_still_creates_managed_build_roots(self):
        layout = self.resolve(profile="windows-native-fdm-cpu-dev")

        storage.initialize(layout)

        for field in ("build_root", "cache_root", "temp_root", "runtime_root", "frontend_root", "runs_root"):
            with self.subTest(field=field):
                self.assertTrue(Path(layout[field]).is_dir())

    def test_same_build_lock_rejects_concurrent_writer(self):
        layout = self.resolve()
        storage.initialize(layout)
        with storage.build_lock(layout):
            command = [sys.executable, "-B", str(Path(storage.__file__)), "run",
                       "--repo-root", str(self.repo), "--profile", "test", "--",
                       sys.executable, "-c", "raise SystemExit(93)"]
            env = {key: value for key, value in os.environ.items()
                   if key not in storage.MANAGED_VARIABLES}
            result = subprocess.run(command, capture_output=True, text=True, env=env)
            self.assertEqual(result.returncode, 2, result.stderr)
            self.assertIn("busy", result.stderr.lower())

    def test_bounded_lock_wait_acquires_after_contention_without_restarting_work(self):
        layout = self.resolve()
        storage.initialize(layout)
        path = Path(layout["storage_root"]) / "locks/wait-fixture.lock"
        if os.name == "nt":
            import msvcrt as locking
            method = "locking"
        else:
            import fcntl as locking
            method = "flock"
        body = []
        with patch.object(locking, method, side_effect=[BlockingIOError(errno.EAGAIN, "busy"), None, None]) as calls, \
                patch.object(storage.time, "monotonic", return_value=0), \
                patch.object(storage.time, "sleep") as sleep:
            with storage.file_lock(path, "fixture", wait_timeout_seconds=1):
                body.append("one admitted operation")
        self.assertEqual(body, ["one admitted operation"])
        self.assertEqual(calls.call_count, 3)
        sleep.assert_called_once_with(0.25)

    def test_bounded_lock_wait_timeout_never_admits_work(self):
        layout = self.resolve()
        storage.initialize(layout)
        path = Path(layout["storage_root"]) / "locks/wait-fixture.lock"
        if os.name == "nt":
            import msvcrt as locking
            method = "locking"
        else:
            import fcntl as locking
            method = "flock"
        with patch.object(locking, method, side_effect=BlockingIOError(errno.EAGAIN, "busy")), \
                patch.object(storage.time, "monotonic", side_effect=[0, 1]), \
                patch.object(storage.time, "sleep") as sleep:
            with self.assertRaisesRegex(storage.StorageError, "busy"):
                with storage.file_lock(path, "fixture", wait_timeout_seconds=1):
                    self.fail("A timed-out lock must not admit any work")
        sleep.assert_not_called()

    def test_lock_becoming_free_after_deadline_is_not_admitted(self):
        layout = self.resolve()
        storage.initialize(layout)
        path = Path(layout["storage_root"]) / "locks/wait-fixture.lock"
        if os.name == "nt":
            import msvcrt as locking
            method = "locking"
        else:
            import fcntl as locking
            method = "flock"
        with patch.object(locking, method, side_effect=[BlockingIOError(errno.EAGAIN, "busy"), None]) as calls, \
                patch.object(storage.time, "monotonic", side_effect=[0, 0, 0, 1]), \
                patch.object(storage.time, "sleep"):
            with self.assertRaisesRegex(storage.StorageError, "wait expired"):
                with storage.file_lock(path, "fixture", wait_timeout_seconds=1):
                    self.fail("A late free lock must not admit work")
        self.assertEqual(calls.call_count, 1)

    def test_native_owner_stop_during_wait_never_admits_work(self):
        layout = self.resolve()
        storage.initialize(layout)
        runtime = Path(layout["runtime_root"])
        runtime.mkdir(parents=True, exist_ok=True)
        active = dict(state="running", manager_pid=os.getpid(), launch_nonce="a" * 32,
                      worktree_id=layout["worktree_id"], repo_root=layout["repo_root"])
        storage.atomic_json(runtime / "native-workspace-status.json", active)
        cancelled = storage._native_build_cancellation(layout, active)
        path = Path(layout["storage_root"]) / "locks/wait-fixture.lock"
        if os.name == "nt":
            import msvcrt as locking
            method = "locking"
        else:
            import fcntl as locking
            method = "flock"
        def stop_during_sleep(_seconds):
            (runtime / ("native-watch-stop-" + "a" * 32 + ".json")).write_text("{}")
        with patch.object(locking, method, side_effect=[BlockingIOError(errno.EAGAIN, "busy"), None]) as calls, \
                patch.object(storage, "process_alive", return_value=True), \
                patch.object(storage.time, "monotonic", return_value=0), \
                patch.object(storage.time, "sleep", side_effect=stop_during_sleep):
            with self.assertRaisesRegex(storage.StorageError, "cancelled"):
                with storage.file_lock(path, "fixture", wait_timeout_seconds=1, cancelled=cancelled):
                    self.fail("Stopped UI owner must not start another build")
        self.assertEqual(calls.call_count, 1)

    def test_child_failure_is_recorded_and_releases_lock(self):
        subprocess.run(["git", "-C", str(self.repo), "-c", "user.name=Test", "-c",
                        "user.email=test@example.invalid", "commit", "--quiet", "--allow-empty", "-m", "fixture"], check=True)
        layout = self.resolve()
        result = storage.run(layout, [sys.executable, "-c", "raise SystemExit(7)"])
        self.assertEqual(result, 7)
        record = json.loads((Path(layout["build_root"]) / "build-status.json").read_text())
        self.assertEqual(record["state"], "failed")
        self.assertEqual(record["exit_code"], 7)
        with storage.build_lock(layout):
            pass

    def test_windows_workspace_uses_runtime_lane_while_generic_run_keeps_heavy_guard(self):
        layout = self.resolve(profile="windows-native-fdm-cpu")
        storage.initialize(layout)
        storage.prepare_links(layout, compat=True)
        launcher = self.repo / "scripts" / "windows" / "run_fullmag.ps1"
        launcher.parent.mkdir(parents=True)
        launcher.write_text("# workspace fixture\n", encoding="utf-8")
        runner_marker = Path(layout["storage_root"]) / "index" / "local-runner-container.json"
        runner_marker.write_text(json.dumps({"container_id": "fixture"}), encoding="utf-8")

        with self.assertRaises(storage.StorageError):
            storage.run(layout, [sys.executable, "-c", "raise SystemExit(99)"])

        @contextmanager
        def unlocked(*_args, **_kwargs):
            yield

        calls = []

        def fake_git(_repo, *args):
            if args == ("rev-parse", "HEAD"):
                return "0" * 40
            if args == ("status", "--porcelain", "--untracked-files=normal"):
                return ""
            raise AssertionError(args)

        def fake_run(command, *_args, **_kwargs):
            calls.append(command)
            return subprocess.CompletedProcess(command, 0)

        def fake_runtime(runtime_layout, command, env, profile):
            self.assertEqual(profile, "release")
            self.assertEqual(runtime_layout["runtime_root"], layout["runtime_root"])
            calls.append(command)
            storage.atomic_json(Path(layout["runtime_root"]) / "native-workspace-status.json", {
                "schema": storage.SCHEMA, "execution_mode": "windows-workspace",
                "worktree_id": layout["worktree_id"], "repo_root": layout["repo_root"],
                "state": "completed", "manager_pid": os.getpid(), "launcher_pid": 12,
                "launcher_waited": True, "watcher_waited": True,
                "exit_code": 0, "finished_at": storage.now(),
            })
            return 0

        with patch.object(storage, "_is_native_windows", return_value=True), \
             patch.object(storage, "file_lock", unlocked), \
             patch.object(storage, "git", side_effect=fake_git), \
             patch.object(storage.subprocess, "run", side_effect=fake_run), \
             patch.object(storage, "_run_logged_command", side_effect=fake_run), \
             patch("windows.runtime_lease.run_sealed_runtime", side_effect=fake_runtime):
            result = storage.run_windows_workspace(layout, "static", 3197, build_mode="false")

        self.assertEqual(result, 0)
        self.assertEqual(len(calls), 1)
        self.assertEqual(calls[0][0:6], [
            "powershell.exe", "-NoLogo", "-NoProfile", "-NonInteractive",
            "-ExecutionPolicy", "Bypass",
        ])
        self.assertEqual(calls[0][calls[0].index("-RunMode") + 1], "workspace")
        self.assertEqual(calls[0][calls[0].index("-WebPort") + 1], "3197")
        self.assertEqual(calls[0][calls[0].index("-BackendProfile") + 1], "release")
        receipt = json.loads((Path(layout["runtime_root"]) / "native-workspace-status.json").read_text(encoding="utf-8"))
        self.assertEqual(receipt["execution_mode"], "windows-workspace")

        calls.clear()
        with patch.object(storage, "_is_native_windows", return_value=True), \
             patch.object(storage, "file_lock", unlocked), \
             patch.object(storage, "git", side_effect=fake_git), \
             patch.object(storage.subprocess, "run", side_effect=fake_run), \
             patch.object(storage, "_run_logged_command", side_effect=fake_run), \
             patch("windows.runtime_lease.run_sealed_runtime", side_effect=fake_runtime):
            result = storage.run_windows_workspace(layout, "static", 3197, build_mode="auto")

        self.assertEqual(result, 0)
        self.assertEqual(len(calls), 2)
        self.assertIn("-BuildOnly", calls[0])
        self.assertEqual(calls[0][calls[0].index("-BuildMode") + 1], "auto")
        self.assertEqual(calls[0][calls[0].index("-BackendProfile") + 1], "release")
        self.assertNotIn("-BuildOnly", calls[1])
        self.assertEqual(calls[1][calls[1].index("-BuildMode") + 1], "false")
        self.assertEqual(calls[1][calls[1].index("-RunMode") + 1], "workspace")

    def test_workspace_auto_profile_and_canonical_storage_are_separate(self):
        self.assertEqual(storage.resolve_windows_workspace_backend_profile("dev", "auto"), "dev")
        self.assertEqual(storage.resolve_windows_workspace_backend_profile("static", "auto"), "release")
        self.assertEqual(storage.resolve_windows_workspace_backend_profile("dev", "release"), "release")
        with self.assertRaises(storage.StorageError):
            storage.resolve_windows_workspace_backend_profile("invalid", "auto")
        with self.assertRaises(storage.StorageError):
            storage.resolve_windows_workspace_backend_profile("dev", "custom")

        release = self.resolve(profile="windows-native-fdm-cpu")
        dev = self.resolve(profile="windows-native-fdm-cpu-dev")
        self.assertNotEqual(release["build_root"], dev["build_root"])
        self.assertNotEqual(release["env"]["CARGO_TARGET_DIR"], dev["env"]["CARGO_TARGET_DIR"])
        self.assertTrue(release["build_root"].endswith("windows-native-fdm-cpu"))
        self.assertTrue(dev["build_root"].endswith("windows-native-fdm-cpu-dev"))

    def test_workspace_build_only_uses_closed_profile_lock_and_terminal_receipt(self):
        layout = self.resolve(profile="windows-native-fdm-cpu-dev")
        launcher = self.repo / "scripts" / "windows" / "run_fullmag.ps1"
        launcher.parent.mkdir(parents=True)
        launcher.write_text("# workspace fixture\n", encoding="utf-8")

        @contextmanager
        def unlocked(*_args, **_kwargs):
            yield

        calls = []

        def fake_git(_repo, *args):
            if args == ("rev-parse", "HEAD"):
                return "0" * 40
            if args == ("status", "--porcelain", "--untracked-files=normal"):
                return ""
            raise AssertionError(args)

        def fake_run(command, *_args, **_kwargs):
            calls.append(command)
            return subprocess.CompletedProcess(command, 0)

        with patch.object(storage, "_is_native_windows", return_value=True), \
             patch.object(storage, "file_lock", unlocked), \
             patch.object(storage, "git", side_effect=fake_git), \
             patch.object(storage, "_run_logged_command", side_effect=fake_run), \
             patch.object(storage.subprocess, "run", side_effect=fake_run):
            result = storage.run_windows_workspace_build(
                layout, "dev", 3197, "dev", build_mode="auto"
            )

        self.assertEqual(result, 0)
        self.assertEqual(len(calls), 1)
        self.assertIn("-BuildOnly", calls[0])
        self.assertEqual(calls[0][calls[0].index("-BuildMode") + 1], "auto")
        self.assertEqual(calls[0][calls[0].index("-BackendProfile") + 1], "dev")
        self.assertNotIn("-RunMode", calls[0][calls[0].index("-BuildOnly") + 1:])
        receipt = json.loads((Path(layout["build_root"]) / "build-status.json").read_text(encoding="utf-8"))
        self.assertEqual(receipt["execution_mode"], "windows-workspace-build")
        self.assertEqual(receipt["profile"], "windows-native-fdm-cpu-dev")
        self.assertEqual(receipt["state"], "completed")

    def test_workspace_build_request_receipt_pins_its_terminal_manifest_and_cannot_replay(self):
        layout = self.resolve(profile="windows-native-fdm-cpu-dev")
        launcher = self.repo / "scripts" / "windows" / "run_fullmag.ps1"
        launcher.parent.mkdir(parents=True)
        launcher.write_text("# workspace fixture\n", encoding="utf-8")
        request_id = "32345678-1234-4234-8234-123456789abc"
        manifest = Path(layout["build_root"]) / "windows-runtime" / "build-manifest.json"
        manifest_raw = b'{"build":"request-a"}\n'
        calls = []

        @contextmanager
        def unlocked(*_args, **_kwargs):
            yield

        def fake_git(_repo, *args):
            if args == ("rev-parse", "HEAD"):
                return "0" * 40
            if args == ("status", "--porcelain", "--untracked-files=normal"):
                return ""
            raise AssertionError(args)

        def fake_build(command, *_args, **_kwargs):
            calls.append(command)
            manifest.parent.mkdir(parents=True, exist_ok=True)
            manifest.write_bytes(manifest_raw)
            return subprocess.CompletedProcess(command, 0)

        with patch.object(storage, "_is_native_windows", return_value=True), \
             patch.object(storage, "file_lock", unlocked), \
             patch.object(storage, "git", side_effect=fake_git), \
             patch.object(storage, "_run_logged_command", side_effect=fake_build):
            result = storage.run_windows_workspace_build(
                layout, "dev", 3197, "dev", build_mode="true",
                workspace_request_id=request_id,
            )
            receipt = storage.read_workspace_build_request_receipt(layout, request_id)
            self.assertEqual(result, 0)
            self.assertEqual(receipt["request_id"], request_id)
            self.assertEqual(receipt["worktree_id"], layout["worktree_id"])
            self.assertEqual(receipt["profile"], layout["profile"])
            self.assertEqual(receipt["execution_mode"], "windows-workspace-build")
            self.assertEqual(receipt["state"], "completed")
            self.assertEqual(receipt["exit_code"], 0)
            self.assertEqual(
                receipt["build_manifest_sha256"],
                hashlib.sha256(manifest_raw).hexdigest(),
            )
            self.assertTrue(receipt["started_at"])
            self.assertTrue(receipt["finished_at"])
            receipt_path = Path(layout["build_root"]) / "build-requests" / f"{request_id}.json"
            original_receipt = receipt_path.read_bytes()
            with self.assertRaisesRegex(storage.StorageError, "cannot be replayed"):
                storage.run_windows_workspace_build(
                    layout, "dev", 3197, "dev", build_mode="true",
                    workspace_request_id=request_id,
                )

        self.assertEqual(len(calls), 1)
        self.assertEqual(receipt_path.read_bytes(), original_receipt)

    def test_workspace_request_id_is_canonical_and_only_admitted_for_build_route(self):
        layout = self.resolve(profile="windows-native-fdm-cpu-dev")
        with self.assertRaises(storage.StorageError):
            storage._run_managed_command(
                layout, ["arbitrary-command"], workspace_request_id="00000000-0000-0000-0000-000000000000"
            )
        with self.assertRaises(storage.StorageError):
            storage._run_managed_command(
                layout, ["arbitrary-command"], workspace_request_id="32345678-1234-4234-8234-123456789ABC"
            )
        self.assertFalse(Path(layout["storage_root"]).exists())

    def test_native_stop_during_log_setup_prevents_process_launch(self):
        log = self.project / "cancelled-compiler.log"
        # Opening the log is the final setup operation before process launch.
        with patch.object(storage.subprocess, "Popen") as spawn:
            with self.assertRaisesRegex(storage.StorageError, "cancelled before command launch"):
                storage._run_logged_command(
                    ["compiler"], str(self.repo), dict(os.environ), log,
                    cancelled=lambda: log.exists(),
                )
        spawn.assert_not_called()
        self.assertEqual(log.read_bytes(), b"")

    def test_native_log_preserves_primary_stderr_diagnostic_and_exit(self):
        log = self.project / "compiler.log"
        result = storage._run_logged_command(
            [sys.executable, "-B", "-c",
             "import sys; print('build started', flush=True); print('error[E0505]: borrowed value', file=sys.stderr); sys.exit(101)"],
            str(self.repo), dict(os.environ), log,
        )
        self.assertEqual(result.returncode, 101)
        self.assertIn(b"build started", log.read_bytes())
        self.assertIn(b"error[E0505]: borrowed value", log.read_bytes())

    def test_workspace_build_admission_rejects_wrong_profile_and_generic_bypass_before_write(self):
        release = self.resolve(profile="windows-native-fdm-cpu")
        with patch.object(storage, "_is_native_windows", return_value=True):
            with self.assertRaises(storage.StorageError):
                storage.run_windows_workspace_build(release, "dev", 3197, "dev")
            with self.assertRaises(storage.StorageError):
                storage._run_managed_command(
                    release,
                    ["arbitrary-command"],
                    native_user_build=True,
                    workspace_backend_profile="release",
                    execution_mode="windows-workspace-build",
                )
        self.assertFalse(Path(release["storage_root"]).exists())

    def test_initialize_rechecks_redirected_build_path(self):
        layout = self.resolve()
        outside = self.project / "outside"
        outside.mkdir()
        build = Path(layout["build_root"])
        build.parent.mkdir(parents=True)
        try:
            build.symlink_to(outside, target_is_directory=True)
        except OSError as error:
            if os.name != "nt":
                raise
            # Junctions exercise the actual Windows escape even without the
            # developer-mode privilege required for symbolic links.
            result = subprocess.run(["cmd", "/c", "mklink", "/J", str(build), str(outside)], capture_output=True)
            if result.returncode:
                self.skipTest(f"Host cannot create a symlink/junction: {error}")
        with self.assertRaises(storage.StorageError):
            storage.initialize(layout)
        self.assertEqual(list(outside.iterdir()), [])

    def test_nested_managed_command_inherits_live_lock(self):
        subprocess.run(["git", "-C", str(self.repo), "-c", "user.name=Test", "-c",
                        "user.email=test@example.invalid", "commit", "--quiet", "--allow-empty", "-m", "fixture"], check=True)
        layout = self.resolve()
        storage.initialize(layout)
        with storage.build_lock(layout):
            command = [sys.executable, "-B", str(Path(storage.__file__)), "run",
                       "--repo-root", str(self.repo), "--profile", "test", "--",
                       sys.executable, "-c", "raise SystemExit(0)"]
            result = subprocess.run(command, capture_output=True, text=True)
            self.assertEqual(result.returncode, 0, result.stderr)

    def test_frontend_links_preserve_pnpm_layout_and_refuse_existing_data(self):
        app = self.repo / "apps/control-room"
        app.mkdir(parents=True)
        existing = app / "out"
        existing.mkdir()
        (existing / "result.txt").write_text("keep")
        layout = self.resolve()
        with self.assertRaises(storage.StorageError):
            storage.prepare_links(layout, frontend=True)
        self.assertFalse((self.project / "storage").exists())
        self.assertEqual((existing / "result.txt").read_text(), "keep")

    def test_prepare_compat_is_idempotent_and_does_not_change_link(self):
        layout = self.resolve()
        storage.prepare_links(layout, compat=True)
        storage.prepare_links(layout, compat=True)
        self.assertTrue(storage.is_link(self.repo / ".fullmag"))
        self.assertEqual((self.repo / ".fullmag").resolve(), Path(layout["runtime_root"]))

    def test_prepare_compat_rebinds_indexed_target_when_switching_profiles(self):
        cpu = self.resolve(profile="windows-native-fdm-cpu")
        gpu = self.resolve(profile="windows-native-fdm-gpu")

        storage.prepare_links(cpu, compat=True)
        target = self.repo / "target"
        cpu_target = target.resolve()
        self.assertEqual(cpu_target, Path(cpu["env"]["CARGO_TARGET_DIR"]))

        storage.prepare_links(gpu, compat=True)
        self.assertTrue(storage.is_link(target))
        self.assertEqual(target.resolve(), Path(gpu["env"]["CARGO_TARGET_DIR"]))
        self.assertNotEqual(cpu_target, target.resolve())

    def test_prepare_compat_requires_indexed_target_for_rebind(self):
        cpu = self.resolve(profile="windows-native-fdm-cpu")
        gpu = self.resolve(profile="windows-native-fdm-gpu")
        storage.prepare_links(cpu, compat=True)
        target = self.repo / "target"
        cpu_target = target.resolve()
        registry = Path(cpu["storage_root"]) / "index" / f"{cpu['worktree_id']}.links.json"
        registry.unlink()

        with self.assertRaises(storage.StorageError):
            storage.prepare_links(gpu, compat=True)
        self.assertTrue(storage.is_link(target))
        self.assertEqual(target.resolve(), cpu_target)

    def test_run_refuses_stale_profile_link_before_command(self):
        cpu = self.resolve(profile="windows-native-fdm-cpu")
        gpu = self.resolve(profile="windows-native-fdm-gpu")
        storage.prepare_links(cpu, compat=True)
        marker = self.project / "command-ran.txt"

        with self.assertRaises(storage.StorageError):
            storage.run(
                gpu,
                [
                    sys.executable,
                    "-c",
                    f"from pathlib import Path; Path({str(marker)!r}).write_text('ran')",
                ],
            )
        self.assertFalse(marker.exists())

    def test_run_refuses_foreign_build_status_before_command(self):
        layout = self.resolve(profile="windows-native-fdm-cpu")
        storage.initialize(layout)
        status = Path(layout["build_root"]) / "build-status.json"
        foreign = {
            "schema": storage.SCHEMA,
            "worktree_id": "another-worktree",
            "profile": layout["profile"],
            "repo_root": layout["repo_root"],
            "state": "completed",
        }
        status.write_text(json.dumps(foreign), encoding="utf-8")
        marker = self.project / "command-ran.txt"

        with self.assertRaises(storage.StorageError):
            storage.run(
                layout,
                [
                    sys.executable,
                    "-c",
                    f"from pathlib import Path; Path({str(marker)!r}).write_text('ran')",
                ],
            )
        self.assertFalse(marker.exists())
        self.assertEqual(json.loads(status.read_text(encoding="utf-8")), foreign)

    def test_export_removes_external_child_not_parent_link(self):
        (self.repo / "apps/control-room").mkdir(parents=True)
        layout = self.resolve()
        storage.prepare_links(layout, frontend=True)
        app = self.repo / "apps/control-room"
        # Next exports by recursively removing outdir first. A parent link
        # survives that operation, unlike making outdir itself the only link.
        export = app / ".fullmag-frontend/out"
        (export / "old.html").write_text("old")
        shutil.rmtree(export)
        export.mkdir()
        (export / "index.html").write_text("new")
        self.assertTrue(storage.is_link(app / ".fullmag-frontend"))
        self.assertTrue(storage.is_link(app / "out"))
        self.assertEqual((Path(layout["frontend_root"]) / "out/index.html").read_text(), "new")

    def test_assert_lock_cannot_be_enabled_with_only_entry_sentinel(self):
        result = subprocess.run([sys.executable, "-B", str(Path(storage.__file__)), "assert-lock",
                                 "--repo-root", str(self.repo)], capture_output=True, text=True,
                                env={**os.environ, "FULLMAG_STORAGE_MANAGED_ENTRY": "1"})
        self.assertEqual(result.returncode, 2)
        self.assertIn("No inherited managed lock", result.stderr)

    def test_uncertain_native_owner_blocks_before_storage_initialization(self):
        layout = self.resolve(profile="windows-native-fdm-cpu-dev")
        with patch.object(storage, "_is_native_windows", return_value=True), \
             patch.object(storage, "initialize", side_effect=AssertionError("Must not write")), \
             patch("windows.runtime_lease.active_runtime", side_effect=storage.StorageError("uncertain owner")):
            with self.assertRaisesRegex(storage.StorageError, "uncertain owner"):
                storage._run_managed_command(
                    layout, ["fixed-launcher"], native_user_build=True,
                    native_workspace_paths=True, workspace_backend_profile="dev",
                    execution_mode="windows-workspace-build",
                )

    def test_independent_service_blocks_native_start_and_build_before_initialization(self):
        layout = self.resolve(profile="windows-native-fdm-cpu-dev")
        owner = Path(layout["runs_root"]) / "session-store" / "runtime-services" / "OWNER.json"
        owner.parent.mkdir(parents=True)
        owner.write_text('{"state":"ready"}', encoding="utf-8")
        for mode in ("windows-workspace", "windows-workspace-build"):
            with self.subTest(mode=mode), \
                 patch.object(storage, "_is_native_windows", return_value=True), \
                 patch.object(storage, "initialize", side_effect=AssertionError("Must not write")), \
                 patch("windows.runtime_lease.active_runtime", return_value=None), \
                 patch.dict(os.environ, {}, clear=True):
                with self.assertRaisesRegex(storage.StorageError, "owner/launch state is present"):
                    storage._run_managed_command(
                        layout, ["fixed-launcher"],
                        native_user_build=mode == "windows-workspace-build",
                        native_workspace_paths=True, workspace_backend_profile="dev",
                        execution_mode=mode,
                    )
        self.assertEqual(owner.read_text(encoding="utf-8"), '{"state":"ready"}')

    @unittest.skipIf(os.name == "nt", "Linux mount contract")
    def test_cifs_selects_managed_ext4_and_unmounted_view_fails(self):
        with patch.object(storage, "filesystem_type", return_value="cifs"):
            layout = self.resolve()
        self.assertTrue(layout["managed_ext4"])
        self.assertTrue(layout["build_root"].startswith("/mnt/fullmag-zfn2-native/storage/"))
        failed = subprocess.CompletedProcess([], 1, "", "unmounted")
        with patch.object(storage.subprocess, "run", return_value=failed), self.assertRaises(storage.StorageError):
            storage.initialize(layout)
        self.assertFalse((self.project / "storage").exists())

    def test_inventory_reports_disk_headroom(self):
        layout = self.resolve()
        result = storage.inventory(layout)
        self.assertIn("disk", result)
        for key in ("total_bytes", "used_bytes", "free_bytes", "free_gib", "used_percent", "low_disk_warning"):
            self.assertIn(key, result["disk"])

    def test_legacy_scientific_evidence_blocks_cleanup_before_any_ephemera_change(self):
        subprocess.run(["git", "-C", str(self.repo), "-c", "user.name=Test", "-c",
                        "user.email=test@example.invalid", "commit", "--quiet", "--allow-empty", "-m", "fixture"], check=True)
        wt_path = self.project / "worktrees" / "task-results"
        subprocess.run(["git", "-C", str(self.repo), "worktree", "add", "--quiet", "-b",
                        "codex/task-results", str(wt_path)], check=True)
        layout = storage.resolve_layout(wt_path, profile="test", environ={})
        storage.initialize(layout)
        scratch = Path(layout["temp_root"])/"transient"
        scratch.write_bytes(b"keep until preflight passes")
        for namespace in (Path("a"*32)/"nf-common-volume", Path("boris-runtime")):
            root = Path(layout["runs_root"])/namespace
            root.mkdir(parents=True)
            report = root/"unfinished.json"
            report.write_bytes(b'{"only-copy":true}')
            for dry_run in (True, False):
                with self.subTest(namespace=namespace, dry_run=dry_run), \
                        self.assertRaisesRegex(storage.StorageError, "scientific"):
                    storage.cleanup_worktree_ephemera(layout, dry_run=dry_run)
                self.assertEqual(report.read_bytes(), b'{"only-copy":true}')
                self.assertTrue(scratch.exists())
            root.rename(self.project/namespace.name)
        receipt = Path(layout["storage_root"])/"results"/layout["worktree_id"]/("b"*32)/"nf-common-volume"/"receipt.json"
        receipt.parent.mkdir(parents=True)
        receipt.write_bytes(b"retained")
        storage.cleanup_worktree_ephemera(layout)
        self.assertEqual(receipt.read_bytes(), b"retained")
        self.assertFalse(scratch.exists())

    def test_worktree_start_and_close_are_serialized_across_generations(self):
        from docker_compose_identity import compose_project_identity
        from docker_build_control import BuildControlError, _startup_gate
        from types import SimpleNamespace
        subprocess.run(["git", "-C", str(self.repo), "-c", "user.name=Test", "-c",
                        "user.email=test@example.invalid", "commit", "--quiet", "--allow-empty", "-m", "fixture"], check=True)
        wt = self.project / "worktrees" / "task-gate"
        subprocess.run(["git", "-C", str(self.repo), "worktree", "add", "--quiet",
                        "-b", "codex/task-gate", str(wt)], check=True)
        layout = storage.resolve_layout(wt, "test", environ={})
        instance = SimpleNamespace(identity=compose_project_identity(layout))
        record = storage.register(layout, "task-gate", "codex", "start")
        close = dict(state="succeeded", mode="no-docker-state")
        with patch.object(storage, "resolve_layout", return_value=layout), patch(
                "docker_worktree_finish.finish", return_value=close):
            with _startup_gate(instance):
                with self.assertRaisesRegex(storage.StorageError, "busy"):
                    storage.register(layout, "task-gate", "codex", "close", state="completed")
            storage.register(layout, "task-gate", "codex", "close", state="completed")
            with self.assertRaisesRegex(BuildControlError, "registry"):
                with _startup_gate(instance):
                    self.fail("completed worktree started")
            next_record = storage.register(layout, "task-gate", "codex", "reopen")
            self.assertNotEqual(record["generation"], next_record["generation"])
            with self.assertRaisesRegex(BuildControlError, "generation"):
                with _startup_gate(instance):
                    self.fail("old control instance reused")
            with _startup_gate(SimpleNamespace(identity=instance.identity)):
                pass

    @unittest.skipUnless(sys.platform.startswith("linux"), "rootless Podman startup")
    def test_frontend_cli_allows_backend_preparation_but_excludes_close(self):
        import docker_volume_checks as checks
        import docker_build_control as ctl
        import docker_engine_inventory as engine
        from types import SimpleNamespace
        subprocess.run(["git", "-C", str(self.repo), "-c", "user.name=Test", "-c",
                        "user.email=test@example.invalid", "commit", "--quiet", "--allow-empty", "-m", "fixture"], check=True)
        wt = self.project / "worktrees" / "task-frontend"
        subprocess.run(["git", "-C", str(self.repo), "worktree", "add", "--quiet",
                        "-b", "codex/task-frontend", str(wt)], check=True)
        layout = storage.resolve_layout(wt, "test", environ={})
        storage.register(layout, "task-frontend", "codex", "start")
        helper = "sha256:" + "a" * 64
        spec = {"services": {"fem-gpu-toolchain": {"build": {"args": {"FULLMAG_CUDA_BASE_IMAGE": helper}}}}}

        def verify(control, selected, identity, scope):
            other = ctl.BuildControl(identity, helper)
            other.prepare()
            self.assertEqual(other._worktree_generation, control._worktree_generation)
            with self.assertRaisesRegex(storage.StorageError, "busy"):
                storage.register(layout, "task-frontend", "codex", "end", state="completed")
            return 0

        with patch.object(storage, "resolve_layout", return_value=layout), \
                patch.object(engine, "resolve_engine", return_value=SimpleNamespace(engine="podman")), \
                patch("docker_control_namespace.resolve_namespace"), \
                patch.object(ctl, "toolchain_configuration", return_value=spec), \
                patch.object(ctl.BuildControl, "_prepare_volume", return_value={}) as prepare, \
                patch.object(checks, "frontend_import_checks", side_effect=verify), \
                patch.object(sys, "argv", ["checks", "--source-root", str(wt), "--scope", "frontend-antenna"]):
            self.assertEqual(checks.main(), 0)
            self.assertEqual(prepare.call_count, 2)
            with storage.build_lock(layout):
                with self.assertRaisesRegex(storage.StorageError, "busy"):
                    ctl.BuildControl(checks.compose_project_identity(layout), helper).prepare()
            self.assertEqual(prepare.call_count, 2)

    def test_cleanup_worktree_ephemera_removes_only_target_worktree_artifacts(self):
        subprocess.run(["git", "-C", str(self.repo), "-c", "user.name=Test", "-c",
                        "user.email=test@example.invalid", "commit", "--quiet", "--allow-empty", "-m", "fixture"], check=True)
        wt_path = self.project / "worktrees" / "task-ephemera"
        subprocess.run(["git", "-C", str(self.repo), "worktree", "add", "--quiet", "-b", "codex/task-ephemera", str(wt_path)], check=True)
        wt_layout = storage.resolve_layout(wt_path, profile="test", environ={})
        main_layout = self.resolve()
        storage.initialize(wt_layout)

        # Refuses main checkout strictly.
        with self.assertRaisesRegex(storage.StorageError, "main checkout"):
            storage.cleanup_worktree_ephemera(main_layout)

        storage_root = Path(wt_layout["storage_root"])
        wt_id = wt_layout["worktree_id"]
        sibling_id = "other-worktree-keep"
        # Populate target ephemera, protected user-data/results, sibling ephemera, and .next outputs.
        for category in ("builds", "runtimes", "runs", "tmp"):
            target_dir = storage_root / category / wt_id
            target_dir.mkdir(parents=True, exist_ok=True)
            (target_dir / "artifact.bin").write_bytes(b"x" * 128)
            sibling_dir = storage_root / category / sibling_id
            sibling_dir.mkdir(parents=True, exist_ok=True)
            (sibling_dir / "keep.bin").write_bytes(b"y" * 64)
        user_data = storage_root / "user-data" / "session.zarr"
        user_data.parent.mkdir(parents=True, exist_ok=True)
        user_data.write_text("keep-user", encoding="utf-8")
        results_file = storage_root / "results" / "run.json"
        results_file.parent.mkdir(parents=True, exist_ok=True)
        results_file.write_text("{}", encoding="utf-8")
        next_dir = wt_path / "apps" / "control-room" / ".next-qa"
        next_dir.mkdir(parents=True, exist_ok=True)
        (next_dir / "trace").write_bytes(b"z" * 32)
        next_env = wt_path / "apps" / "control-room" / "next-env.d.ts"
        next_env.write_text("// keep\n", encoding="utf-8")
        stray_target = wt_path / "target" / "debug"
        stray_target.mkdir(parents=True, exist_ok=True)
        (stray_target / "blob.rlib").write_bytes(b"t" * 64)

        dry = storage.cleanup_worktree_ephemera(wt_layout, dry_run=True)
        self.assertTrue(dry["dry_run"])
        self.assertEqual(dry["reclaimed_bytes"], 128 * 4 + 32 + 64)
        self.assertTrue((storage_root / "builds" / wt_id).exists())
        self.assertTrue((wt_path / "target").exists())

        with self.assertRaisesRegex(storage.StorageError, "Cargo target requires"):
            storage.cleanup_worktree_ephemera(wt_layout, dry_run=False)
        self.assertTrue((storage_root / "builds" / wt_id).exists())
        self.assertEqual((stray_target / "blob.rlib").read_bytes(), b"t" * 64)
        (wt_path / "target").rename(wt_path / "owner-retained-target")
        actual = storage.cleanup_worktree_ephemera(wt_layout, dry_run=False)
        self.assertFalse(actual["dry_run"])
        self.assertEqual(actual["reclaimed_bytes"], 128 * 4 + 32)
        for category in ("builds", "runtimes", "runs", "tmp"):
            self.assertFalse((storage_root / category / wt_id).exists())
            self.assertTrue((storage_root / category / sibling_id / "keep.bin").exists())
        self.assertFalse(next_dir.exists())
        self.assertFalse((wt_path / "target").exists())
        self.assertTrue(next_env.exists())
        self.assertTrue(user_data.exists())
        self.assertTrue(results_file.exists())

        if os.name == "posix":
            outside = self.project / "outside-target-keep"
            outside.mkdir(parents=True, exist_ok=True)
            (wt_path / "target").symlink_to(outside)
            with self.assertRaisesRegex(storage.StorageError, "symlinked Cargo target"):
                storage.cleanup_worktree_ephemera(wt_layout, dry_run=False)
            self.assertTrue(outside.exists())
            (wt_path / "target").unlink()

    def test_remove_ephemeral_paths_recovers_host_readonly_without_docker(self):
        storage_root = self.project / "storage"
        target = storage_root / "runtimes" / "wt-readonly"
        nested = target / "nested"
        nested.mkdir(parents=True)
        ro_file = nested / "locked.dat"
        ro_file.write_bytes(b"x" * 16)
        os.chmod(ro_file, stat.S_IRUSR)
        if os.name == "posix":
            os.chmod(nested, stat.S_IRUSR | stat.S_IXUSR)

        docker_calls = []

        def fake_docker(args, timeout=120):
            docker_calls.append(args)
            return subprocess.CompletedProcess(["docker", *args], 0, "", "")

        try:
            removed, errors = storage.remove_ephemeral_paths(
                [(target, storage_root)], docker_runner=fake_docker
            )
        finally:
            if nested.exists():
                os.chmod(nested, stat.S_IRWXU)
            if ro_file.exists():
                os.chmod(ro_file, stat.S_IRUSR | stat.S_IWUSR)

        self.assertEqual(errors, [])
        self.assertEqual(removed, [target])
        self.assertFalse(target.exists())
        self.assertEqual(docker_calls, [])

    @unittest.skipIf(os.name == "nt", "POSIX container UID fallback")
    def test_remove_ephemeral_paths_uses_scoped_local_fullmag_helper_on_container_uid_permission_error(self):
        storage_root = self.project / "storage"
        target = storage_root / "runtimes" / "wt-container-uid"
        (target / ".fullmag-tmp").mkdir(parents=True)
        (target / ".fullmag-tmp" / "run.bin").write_bytes(b"y" * 32)
        user_data = storage_root / "user-data" / "keep.zarr"
        user_data.parent.mkdir(parents=True)
        user_data.write_text("keep\n", encoding="utf-8")

        real_rmtree = storage.shutil.rmtree
        calls = {"rmtree": 0}
        docker_calls = []

        def flaky_rmtree(path, *args, **kwargs):
            calls["rmtree"] += 1
            if calls["rmtree"] <= 2:
                raise PermissionError(13, "Permission denied", str(path))
            return real_rmtree(path, *args, **kwargs)

        def fake_docker(args, timeout=120):
            docker_calls.append(args)
            if args[:2] == ["image", "ls"]:
                if args[-1] == "fullmag/development-backend":
                    return subprocess.CompletedProcess(
                        ["docker", *args], 0, "fullmag/development-backend:inputs-abc123\n", ""
                    )
                return subprocess.CompletedProcess(["docker", *args], 0, "", "")
            if args[:1] == ["run"]:
                return subprocess.CompletedProcess(["docker", *args], 0, "", "")
            return subprocess.CompletedProcess(["docker", *args], 0, "", "")

        with patch.object(storage.shutil, "rmtree", side_effect=flaky_rmtree):
            removed, errors = storage.remove_ephemeral_paths(
                [(target, storage_root)], docker_runner=fake_docker
            )

        self.assertEqual(errors, [])
        self.assertEqual(removed, [target.resolve()])
        self.assertFalse(target.exists())
        self.assertTrue(user_data.exists())

        run_calls = [cmd for cmd in docker_calls if cmd[:1] == ["run"]]
        self.assertEqual(len(run_calls), 1)
        run_cmd = run_calls[0]
        self.assertIn("--pull=never", run_cmd)
        self.assertIn("--network", run_cmd)
        self.assertIn("none", run_cmd)
        self.assertIn("--read-only", run_cmd)
        self.assertIn(f"{target.resolve()}:/cleanup/d0:rw", run_cmd)
        self.assertIn("fullmag/development-backend:inputs-abc123", run_cmd)
        self.assertNotIn(str(storage_root.resolve()) + ":", " ".join(run_cmd))
        self.assertNotIn("user-data", " ".join(run_cmd))

    @unittest.skipIf(os.name == "nt", "POSIX container UID fallback")
    def test_purge_container_owned_dirs_rejects_foreign_images_and_root_or_symlink(self):
        storage_root = self.project / "storage"
        target = storage_root / "runtimes" / "wt-no-helper"
        target.mkdir(parents=True)

        def foreign_only_docker(args, timeout=120):
            if args[:2] == ["image", "ls"]:
                return subprocess.CompletedProcess(["docker", *args], 0, "bankcook-events:local\n", "")
            raise AssertionError(f"Unexpected docker run call: {args}")

        removed, errors = storage.purge_container_owned_dirs(
            [(target, storage_root)], docker_runner=foreign_only_docker
        )
        self.assertEqual(removed, [])
        self.assertEqual(len(errors), 1)
        self.assertIn("no local Fullmag helper image", errors[0])

        with self.assertRaises(storage.StorageError):
            storage.purge_container_owned_dirs([(storage_root, storage_root)], docker_runner=foreign_only_docker)

        link = storage_root / "runtimes" / "wt-link"
        link.symlink_to(target)
        with self.assertRaises(storage.StorageError):
            storage.purge_container_owned_dirs([(link, storage_root)], docker_runner=foreign_only_docker)

    def test_purge_container_owned_dirs_non_posix_returns_permission_error_without_docker(self):
        storage_root = self.project / "storage"
        # Include a colon on POSIX to prove non-POSIX paths (like C:\...) are not rejected by the Docker -v check.
        dirname = "wt:non-posix" if os.name == "posix" else "wt-non-posix"
        target = storage_root / "runtimes" / dirname
        target.mkdir(parents=True)

        def fail_if_called(args, timeout=120):
            raise AssertionError(f"Docker should not run on non-POSIX: {args}")

        with patch.object(storage, "_is_posix_host", return_value=False):
            removed, errors = storage.purge_container_owned_dirs(
                [(target, storage_root)], docker_runner=fail_if_called
            )
        self.assertEqual(removed, [])
        self.assertEqual(len(errors), 1)
        self.assertIn("permission denied", errors[0].lower())

        if os.name == "posix":
            with self.assertRaisesRegex(storage.StorageError, "unsafe path"):
                storage.purge_container_owned_dirs([(target, storage_root)], docker_runner=fail_if_called)

    @unittest.skipIf(os.name == "nt", "Linux mount contract")
    def test_wrong_ext4_image_is_rejected(self):
        with patch.object(storage, "filesystem_type", return_value="cifs"):
            layout = self.resolve()
        found = subprocess.CompletedProcess([], 0, "ext4 /dev/loop7\n", "")
        with patch.object(storage.subprocess, "run", return_value=found), \
             patch.object(Path, "read_text", return_value="/wrong/image.ext4\n"), \
             self.assertRaises(storage.StorageError):
            storage.validate_managed_view(layout)


if __name__ == "__main__":
    unittest.main()
