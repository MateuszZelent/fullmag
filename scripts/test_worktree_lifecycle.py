"""Contract tests for scripts/worktree_lifecycle.py (close, gc, trim-cache)."""

from __future__ import annotations

import json
import os
from pathlib import Path
import shutil
import subprocess
import sys
import tempfile
import unittest
from unittest.mock import patch

SCRIPT_DIR = Path(__file__).resolve().parent
if str(SCRIPT_DIR) not in sys.path:
    sys.path.insert(0, str(SCRIPT_DIR))

from bootstrap_docker_toolchain import control_volume_name
from docker_build_control import BuildControlError
import fullmag_storage as storage
import worktree_lifecycle as lifecycle

REAL_RUN = subprocess.run


def _git(repo: Path, *args: str) -> None:
    subprocess.run(["git", "-C", str(repo), *args], check=True, capture_output=True, text=True)


class WorktreeLifecycleTests(unittest.TestCase):
    def setUp(self):
        isolated_env = {k: v for k, v in os.environ.items() if k not in storage.MANAGED_VARIABLES}
        env_patch = patch.dict(os.environ, isolated_env, clear=True)
        env_patch.start()
        self.addCleanup(env_patch.stop)
        scope = patch("docker_engine_inventory.engine_scope")
        self.binding = scope.start().return_value.__enter__.return_value
        self.binding.to_record.return_value = {"engine": "test"}
        self.addCleanup(scope.stop)
        self.temp = tempfile.TemporaryDirectory()
        self.addCleanup(self.temp.cleanup)
        self.project = Path(self.temp.name).resolve() / "project"
        self.main = self.project / "fullmag"
        self.main.mkdir(parents=True)
        _git(self.main, "init", "-b", "master")
        _git(self.main, "config", "user.name", "Test")
        _git(self.main, "config", "user.email", "test@example.invalid")
        (self.main / "README.md").write_text("base\n", encoding="utf-8")
        _git(self.main, "add", "README.md")
        _git(self.main, "commit", "-m", "initial")

    def _add_worktree(self, name: str) -> Path:
        wt = self.project / "worktrees" / name
        _git(self.main, "worktree", "add", "-b", f"codex/{name}", str(wt))
        return wt

    def _recipe_fixture(self):
        wt = self._add_worktree("recipe")
        scripts = wt / "scripts"
        scripts.mkdir()
        shutil.copyfile(SCRIPT_DIR.parent / "justfile", wt / "justfile")
        for name in ("fullmag_storage.py", "worktree_lifecycle.py", "just_storage_shell.sh",
                     "just_worktree.py"):
            shutil.copyfile(SCRIPT_DIR / name, scripts / name)
        # Exercise the actual recipe, Git identity, resolver, locks and registry.
        # The fixture has no Docker daemon or archive service.
        (scripts / "docker_result_archive.py").write_text(
            "def stop_workspace_archive(project): pass\n", encoding="utf-8"
        )
        (scripts / "docker_worktree_finish.py").write_text(
            "def finish(layout,*args,**kwargs): return {'state':'succeeded','mode':'no-docker-state',"
            "'control_preserved':False,'retired_control_volume_removed':False,'control_reason':'no-docker-state',"
            "'control_preservation':{'state':'absent','allocated_bytes':0},'container_cleanup':"
            "{'compose_project': 'fullmag-worktree-'+layout['worktree_id'], 'stopped_containers':[], "
            "'removed_containers':[], 'removed_container_ids':[]}}\n", encoding="utf-8"
        )
        (scripts / "docker_engine_inventory.py").write_text(
            (SCRIPT_DIR / "docker_engine_inventory.py").read_text() +
            "\nfrom contextlib import nullcontext\n"
            "from unittest.mock import Mock\n"
            "def engine_scope(*args): return nullcontext(Mock(to_record=lambda: {'engine': 'test'}))\n"
        )
        shutil.copyfile(SCRIPT_DIR / "docker_dev_host.py", scripts / "docker_dev_host.py")
        os.environ["FULLMAG_CONTAINER_ENGINE"] = "docker"
        tools = self.project / "tools"
        tools.mkdir()
        python = tools / "python3"
        python.symlink_to(sys.executable)
        (tools / "docker").write_text(
            '#!/bin/sh\n'
            'test -n "$FULLMAG_STORAGE_LOCK_TOKEN" || exit 3\n'
            'echo "$@" >> "$WORKTREE_PROBE"\n', encoding="utf-8",
        )
        (tools / "docker").chmod(0o755)
        _git(wt, "add", "scripts", "justfile")
        _git(wt, "commit", "-m", "recipe fixture")
        _git(self.main, "merge", "--ff-only", "codex/recipe")
        self.probe = tools / "calls"
        os.environ.update(
            PYTHONPATH=str(SCRIPT_DIR), FULLMAG_STORAGE_PYTHON=str(python),
            PATH=str(tools) + os.pathsep + os.environ["PATH"], WORKTREE_PROBE=str(self.probe),
        )
        return wt

    @unittest.skipUnless(os.name == "posix" and shutil.which("just"), "requires just and Bash")
    def test_registration_review_and_close_do_not_run_a_build(self):
        wt = self._recipe_fixture()
        layout = storage.resolve_layout(wt)
        reason = "Ready for 'review' with $HOME and $(touch marker)"
        for recipe, extra in (("register", []), ("finish", ["review"]), ("close", [])):
            with self.subTest(recipe=recipe):
                run = subprocess.run(
                    ["just", f"worktree-{recipe}", "recipe", "codex", reason, *extra],
                    cwd=wt, capture_output=True, text=True,
                )
                self.assertEqual(run.returncode, 0, run.stderr)
                result = json.loads(run.stdout)
                record = result.get("registry_record", result)
                self.assertEqual(record["purpose"], reason)
                self.assertFalse((wt / "marker").exists())
                for path in (wt / "target", wt / ".fullmag", Path(layout["build_root"]) / "build-status.json"):
                    self.assertFalse(os.path.lexists(path), path)
        self.assertIn("network ls", self.probe.read_text(encoding="utf-8"))
        self.assertFalse(result["control_preserved"])
        self.assertEqual(result["control_reason"], "no-docker-state")
        self.assertEqual(record["state"], "completed")
        self.assertFalse(Path(layout["build_root"]).exists())

    @unittest.skipUnless(os.name == "posix", "requires Bash")
    def test_shell_finish_forwards_retirement_resume_without_creating_links(self):
        wt = self._recipe_fixture()
        layout = storage.resolve_layout(wt)
        pin = "a" * 32 + "@" + "b" * 64
        (wt / "scripts/docker_worktree_finish.py").write_text(
            "def finish(layout, task, owner, *, resume, **kw):\n"
            "    return {'state': 'succeeded', 'resume': resume}\n", encoding="utf-8"
        )
        for operation, options in (
            ("register", ""),
            ("finish", f" --state 'completed' --retirement-resume '{pin}' --cleanup-ephemera"),
        ):
            body = (
                f'python3 "{wt}/scripts/fullmag_storage.py" {operation} --repo-root "{wt}" '
                f"--task-id 'recipe' --owner 'codex' --purpose 'test $PWD'{options}"
            )
            r = subprocess.run(
                ["bash", "scripts/just_storage_shell.sh", body], cwd=wt, capture_output=True, text=True,
            )
            self.assertEqual(r.returncode, 0, r.stderr)
            self.assertFalse(os.path.lexists(wt / "target"))
        result = json.loads(r.stdout)
        self.assertEqual(result["purpose"], "test $PWD")
        self.assertEqual(result["docker_cache_retirement"]["resume"], pin)
        self.assertFalse(result["ephemera_cleanup"]["dry_run"])
        self.assertFalse(Path(layout["build_root"]).exists())

    def test_registry_preserves_generation_receipt_and_blocks_takeover(self):
        wt = self._add_worktree("history")
        layout = storage.resolve_layout(wt)
        initial = storage.register(layout, "one", "codex", "start")
        for change in ("review", "blocked", "wip"):
            storage.register(layout, "one", "codex", "wait", change)
            for task, owner in (("two", "codex"), ("one", "foreign")):
                with self.assertRaises(storage.StorageError):
                    storage.register(layout, task, owner, "new")
        with patch("docker_worktree_finish.finish", return_value={"state": "succeeded", "mode": "no-docker-state"}):
            first = storage.register(layout, "one", "codex", "complete", "completed")
        preserved = storage.register(layout, "one", "codex", "pending git", "blocked")
        self.assertEqual(preserved["generation"], initial["generation"])
        self.assertEqual(preserved["docker_cache_retirement"], first["docker_cache_retirement"])
        with self.assertRaises(storage.StorageError):
            storage.register(layout, "two", "codex", "not closed")
        with patch("docker_worktree_finish.finish", return_value=first["docker_cache_retirement"]):
            storage.register(layout, "one", "codex", "complete", "completed")
        _git(wt, "commit", "--allow-empty", "-m", "fresh")
        second = storage.register(layout, "two", "codex", "start")
        self.assertNotEqual(second["generation"], first["generation"])
        self.assertNotEqual(second["created_at"], first["created_at"])
        self.assertNotEqual(second["base_commit"], first["base_commit"])
        self.assertNotIn("docker_cache_retirement", second)
        old = Path(layout["storage_root"]) / "index" / second["previous_generation"]
        self.assertEqual(json.loads(old.read_text())["docker_cache_retirement"], first["docker_cache_retirement"])

    def test_cleanup_error_does_not_complete_or_unlock_a_generation(self):
        wt = self._add_worktree("partially-retired")
        layout = storage.resolve_layout(wt)
        storage.register(layout, "task", "codex", "start")
        proof = {"state": "succeeded", "mode": "no-docker-state"}
        with patch("docker_worktree_finish.finish", return_value=proof), \
                patch.object(storage, "cleanup_worktree_ephemera", side_effect=storage.StorageError("locked")):
            with self.assertRaisesRegex(storage.StorageError, "locked"):
                storage.register(layout, "task", "codex", "finish", "completed", cleanup_ephemera=True)
        record = json.loads((Path(layout["storage_root"]) / "index" / (layout["worktree_id"] + ".json")).read_text())
        self.assertEqual(record["state"], "blocked")
        self.assertEqual(record["docker_cache_retirement"], proof)
        self.assertTrue(wt.exists())
        self.assertIn("codex/partially-retired", self._branches())

    def test_close_checks_task_ownership_before_touching_services(self):
        wt = self._add_worktree("protected")
        layout = storage.resolve_layout(wt)
        storage.register(layout, "protected", "codex", "active")
        for task, owner in (("other", "codex"), ("protected", "antigravity")):
            with self.subTest(task=task, owner=owner), patch.object(lifecycle, "_retire_network") as stop, \
                    patch("docker_result_archive.stop_workspace_archive"):
                with self.assertRaises((storage.StorageError, lifecycle.LifecycleError)):
                    lifecycle.close_worktree(wt, task, owner, "done")
                stop.assert_not_called()

    @unittest.skipUnless(os.name == "posix", "POSIX symlink fixture")
    def test_close_refuses_foreign_target_before_touching_services(self):
        wt = self._add_worktree("link-guard")
        storage.register(storage.resolve_layout(wt), "link-guard", "codex", "active")
        outside = self.project / "foreign"
        outside.mkdir()
        (wt / "target").symlink_to(outside)
        with patch.object(lifecycle, "_retire_network") as stop, \
                patch("docker_result_archive.stop_workspace_archive"), \
                patch("docker_worktree_finish.finish", return_value={"state": "succeeded"}) as finish:
            with self.assertRaisesRegex(storage.StorageError, "symlinked Cargo target"):
                lifecycle.close_worktree(wt, "link-guard", "codex", "done")
            stop.assert_not_called()
            finish.assert_not_called()
        self.assertTrue((wt / "target").samefile(outside))

    @unittest.skipUnless(os.name == "posix", "requires Bash")
    def test_close_rejects_retargeting_and_unmanaged_flags(self):
        wt = self._recipe_fixture()
        storage.register(storage.resolve_layout(wt), "recipe", "codex", "active")
        command = (
            f'python3 "{wt}/scripts/worktree_lifecycle.py" close --repo-root "{wt}" '
            "--task-id 'recipe' --owner 'codex' --purpose 'done'"
        )
        for invalid in (
            command + " --allow-unmerged",
            command + " --no-cleanup-ephemera",
            command + " --remove-retired-control-volume",
            command + " && touch marker",
            command.replace(f'--repo-root "{wt}"', f'--repo-root "{self.main}"'),
        ):
            with self.subTest(command=invalid):
                r = subprocess.run(["bash", "scripts/just_storage_shell.sh", invalid], cwd=wt, capture_output=True)
                self.assertNotEqual(r.returncode, 0)
                self.assertFalse(self.probe.exists())
                self.assertFalse(os.path.lexists(wt / "target"))
                self.assertFalse((wt / "marker").exists())

    @unittest.skipUnless(os.name == "posix", "requires Bash")
    def test_close_leaves_busy_checkout_untouched(self):
        wt = self._recipe_fixture()
        layout = storage.resolve_layout(wt)
        storage.register(layout, "recipe", "codex", "active")
        command = (
            f'python3 "{wt}/scripts/worktree_lifecycle.py" close --repo-root "{wt}" '
            "--task-id 'recipe' --owner 'codex' --purpose 'done'"
        )
        independent = os.environ.copy()
        with storage.build_lock(layout):
            r = subprocess.run(
                ["bash", "scripts/just_storage_shell.sh", command],
                cwd=wt, env=independent, capture_output=True, text=True,
            )
        self.assertNotEqual(r.returncode, 0)
        self.assertIn("Storage is busy", r.stderr)
        self.assertFalse(self.probe.exists())

    def test_diagnostic_close_requires_preserving_host_evidence(self):
        with patch.dict(os.environ, {"FULLMAG_CLOSE_DIAGNOSTIC_TERMINAL_SHA256": "a" * 64}):
            with self.assertRaisesRegex(lifecycle.LifecycleError, "no-cleanup-ephemera"):
                lifecycle.close_worktree(self.main, "task", "codex", "incident")

    def test_close_refuses_main_checkout(self):
        with self.assertRaisesRegex(lifecycle.LifecycleError, "main checkout"):
            lifecycle.close_worktree(self.main, "task", "antigravity", "done")

    def test_close_uses_fenced_retirement_and_only_then_retires_network(self):
        wt = self._add_worktree("task-close")
        layout = storage.resolve_layout(wt)
        storage.register(layout, "task-close", "antigravity", "test close")
        project = f"fullmag-worktree-{layout['worktree_id']}"
        calls = []
        def finish(*args, **kwargs):
            self.assertTrue(kwargs["close_stopped"])
            calls.append("retired")
            return {"state": "succeeded", "control_preserved": True,
                "control_reason": "control-and-ledger-require-independent-archive",
                "retired_control_volume_removed": False, "control_preservation": {
                    "state": "control_preserved", "allocated_bytes": 321,
                    "pin": {"control_volume": control_volume_name(project)},
                    "external_archive_verified": False, "removal_authorized": False},
                "container_cleanup": {
                "compose_project": project, "removed_containers": ["backend", "frontend"],
                "removed_container_ids": ["b" * 64, "f" * 64], "stopped_containers": []}}
        def docker(*args, **kwargs):
            self.assertNotIn(args[0], ("rm", "stop"))
            if args[0] != "volume":
                self.assertIn("retired", calls)
            calls.append(args[:2])
            listing = "a" * 64 + "\t" + project + "_default\n" if args[:2] == ("network", "ls") else ""
            return subprocess.CompletedProcess(args, 0, listing, "")
        with patch.object(lifecycle, "_docker", side_effect=docker), \
                patch("docker_result_archive.stop_workspace_archive"), \
                patch("docker_worktree_finish.finish", side_effect=finish):
            result = lifecycle.close_worktree(wt, "task-close", "antigravity", "merged PR", remove_worktree=True)
        self.assertIn(("network", "rm"), calls)
        self.assertTrue(result["control_preserved"])
        self.assertEqual(result["control_preservation"]["allocated_bytes"], 321)
        self.assertFalse(result["retired_control_volume_removed"])
        self.assertEqual(result["container_cleanup"]["removed_containers"], ["backend", "frontend"])
        self.assertEqual(result["container_cleanup"]["removed_networks"], [project + "_default"])
        self.assertTrue(result["worktree_removed"])
        self.assertEqual(result["branch_deleted"], "codex/task-close")
        self.assertFalse(wt.exists())

    @unittest.skipUnless(hasattr(os, "fork"), "Linux worktree crash test")
    def test_interrupted_close_preserves_git_and_registry_evidence(self):
        for index, boundary in enumerate(("fenced", "network", "archive", "cleanup-intent",
                                          "cleanup", "completed", "checkout", "branch")):
            with self.subTest(boundary=boundary):
                task = f"interrupt-{index}"
                wt = self._add_worktree(task)
                layout = storage.resolve_layout(wt)
                root = Path(layout["storage_root"])
                self.assertTrue(root.resolve().is_relative_to(self.project))
                record = storage.register(layout, task, "codex", "start")
                key = layout["worktree_id"]
                project = f"fullmag-worktree-{key}"
                history = root / "index" / f"{key}.json"
                ephemera = self._ephemera(key)
                protected = root / "results" / task
                protected.parent.mkdir(exist_ok=True, parents=True)
                protected.write_bytes(b"independent output")
                proof = {"state": "succeeded", "mode": "no-docker-state", "control_preserved": False,
                         "retired_control_volume_removed": False, "control_reason": "no-docker-state",
                         "control_preservation": {"state": "absent", "allocated_bytes": 0},
                         "container_cleanup": {"compose_project": project,
                         "removed_containers": [], "removed_container_ids": [], "stopped_containers": []}}
                save, clean, git = storage.atomic_json, storage.cleanup_worktree_ephemera, lifecycle._git
                network = self.project / f"{task}.network"
                network.touch()

                def step(event):
                    if event == boundary:
                        os._exit(73)

                def docker(*args, **kwargs):
                    listing = ""
                    if args[:2] == ("network", "ls") and network.exists():
                        listing = "a" * 64 + "\t" + project + "_default\n"
                    if args[:2] == ("network", "rm"):
                        self.assertEqual(args[2:], ("a" * 64,))
                        network.unlink()
                        step("network")
                    return subprocess.CompletedProcess(args, 0, listing, "")

                def checkpoint(path, data):
                    save(path, data)
                    if Path(path) == history:
                        if data["state"] == "completed":
                            step("completed")
                        elif data.get("ephemera_cleanup", {}).get("state") == "pending":
                            step("cleanup-intent")
                        elif data.get("group_close", {}).get("state") == "pending":
                            step("fenced")

                def cleanup(*args, **kwargs):
                    result = clean(*args, **kwargs)
                    if not kwargs.get("dry_run"):
                        step("cleanup")
                    return result

                def observed_git(repo, *args, **kwargs):
                    result = git(repo, *args, **kwargs)
                    if args[:2] == ("worktree", "remove"):
                        step("checkout")
                    if args[:2] == ("branch", "-d"):
                        step("branch")
                    return result

                def close():
                    return lifecycle.close_worktree(wt, task, "codex", "merged", remove_worktree=True)

                with patch.object(lifecycle, "_docker", side_effect=docker), \
                        patch("docker_result_archive.stop_workspace_archive"), \
                        patch("docker_worktree_finish.finish", return_value=proof):
                    pid = os.fork()
                    if pid == 0:
                        try:
                            with patch.object(storage, "atomic_json", checkpoint), \
                                    patch.object(storage, "cleanup_worktree_ephemera", cleanup), \
                                    patch.object(lifecycle, "_git", observed_git), \
                                    patch("docker_result_archive.stop_workspace_archive",
                                          side_effect=lambda _: step("archive")):
                                close()
                        except BaseException:
                            sys.excepthook(*sys.exc_info())
                        finally:
                            os._exit(74)
                    self.assertEqual(os.waitstatus_to_exitcode(os.waitpid(pid, 0)[1]), 73)
                    observed = json.loads(history.read_bytes())
                    self.assertEqual(observed["generation"], record["generation"])
                    self.assertEqual(observed["docker_cache_retirement"], proof)
                    self.assertEqual(observed["state"], "blocked" if index < 5 else "completed")
                    self.assertEqual(network.exists(), boundary == "fenced")
                    self.assertEqual(ephemera.exists(), index < 4)
                    self.assertEqual(wt.exists(), index < 6)
                    self.assertEqual(f"codex/{task}" in self._branches(), index < 7)
                    if wt.exists():
                        boundary = None
                        result = close()
                        self.assertTrue(result["worktree_removed"])
                    elif boundary == "checkout":
                        # Only the branch remains. Pin it to the original, already merged commit.
                        ref = "codex/" + task
                        head = git(self.main, "rev-parse", "refs/heads/" + ref).stdout.strip()
                        self.assertEqual(head, observed["head"])
                        _git(self.main, "merge-base", "--is-ancestor", head, "master")
                        _git(self.main, "branch", "-d", "--", ref)
                final = json.loads(history.read_bytes())
                self.assertEqual(final["state"], "completed")
                self.assertEqual(final["generation"], record["generation"])
                self.assertEqual(final["docker_cache_retirement"], proof)
                self.assertFalse(network.exists())
                self.assertEqual(protected.read_bytes(), b"independent output")
                self.assertNotIn(f"codex/{task}", self._branches())

    def test_close_does_not_remove_git_or_ephemera_after_network_failure(self):
        wt = self._add_worktree("network-busy")
        layout = storage.resolve_layout(wt)
        storage.register(layout, "network-busy", "codex", "start")
        ephemera = self._ephemera(layout["worktree_id"])
        project = f"fullmag-worktree-{layout['worktree_id']}"
        proof = {"state": "succeeded", "mode": "no-docker-state", "control_preserved": False,
                 "retired_control_volume_removed": False, "control_reason": "no-docker-state",
                 "control_preservation": {"state": "absent", "allocated_bytes": 0},
                 "container_cleanup": {"compose_project": project,
                 "removed_containers": [], "removed_container_ids": [], "stopped_containers": []}}
        with patch.object(lifecycle, "_docker", return_value=subprocess.CompletedProcess([], 0, "", "")), \
                patch("docker_worktree_finish.finish", return_value=proof), \
                patch.object(lifecycle, "_retire_network", side_effect=lifecycle.LifecycleError("network busy")):
            with self.assertRaisesRegex(lifecycle.LifecycleError, "network busy"):
                lifecycle.close_worktree(wt, "network-busy", "codex", "finish", remove_worktree=True)
        self.assertTrue(wt.exists() and ephemera.exists())
        self.assertIn("codex/network-busy", self._branches())
        record = json.loads((Path(layout["storage_root"]) / "index" / (layout["worktree_id"] + ".json")).read_text())
        self.assertEqual(record["state"], "blocked")
        self.assertEqual(record["docker_cache_retirement"], proof)

    def test_close_never_infers_control_preservation_from_cache_retirement(self):
        wt = self._add_worktree("control-pin")
        layout = storage.resolve_layout(wt)
        storage.register(layout, "control-pin", "codex", "start")
        project = "fullmag-worktree-" + layout["worktree_id"]
        proof = {"state": "succeeded", "control_preserved": True,
                 "retired_control_volume_removed": False, "control_preservation": {
                    "state": "control_preserved", "allocated_bytes": 10,
                    "pin": {"control_volume": "foreign"}, "removal_authorized": False,
                    "external_archive_verified": False},
                 "container_cleanup": {"compose_project": project, "removed_containers": [],
                                       "removed_container_ids": [], "stopped_containers": []}}
        with patch.object(lifecycle, "_docker", return_value=subprocess.CompletedProcess([], 0, "", "")), \
                patch("docker_worktree_finish.finish", return_value=proof), \
                patch.object(lifecycle, "_retire_network") as network:
            with self.assertRaisesRegex(lifecycle.LifecycleError, "control"):
                lifecycle.close_worktree(wt, "control-pin", "codex", "finish", remove_worktree=True)
        network.assert_not_called()
        self.assertTrue(wt.exists())

    def test_close_reports_an_existing_lease_before_touching_containers(self):
        wt = self._add_worktree("stale-lease")
        layout = storage.resolve_layout(wt)
        storage.register(layout, "stale-lease", "codex", "active")
        project = f"fullmag-worktree-{layout['worktree_id']}"
        volumes = subprocess.CompletedProcess(["docker"], 0, control_volume_name(project) + "\n", "")
        registry = Path(layout["storage_root"]) / "index" / f"{layout['worktree_id']}.json"
        before = registry.read_bytes()
        resume = "a" * 32 + "@" + "b" * 64
        for keep in (False, True):
            with self.subTest(keep_containers=keep), \
                    patch.object(lifecycle, "_docker", return_value=volumes) as docker, \
                    patch("docker_orphaned_lease.require_no_active_lease",
                          side_effect=BuildControlError("attempt abc, phase toolchain")) as check, \
                    patch.object(storage, "cleanup_worktree_ephemera") as ephemera, \
                    patch("docker_worktree_finish.finish") as finish:
                with self.assertRaisesRegex(lifecycle.LifecycleError, "changed nothing. attempt abc, phase toolchain"):
                    lifecycle.close_worktree(wt, "stale-lease", "codex", "merged", remove_containers=not keep,
                                             retirement_resume=resume)
                docker.assert_called_once_with("volume", "ls", "--format", "{{.Name}}")
                self.assertEqual(check.call_args.kwargs, {"helper_image": None, "retirement_resume": resume})
                self.assertTrue(all(call.kwargs == {"dry_run": True} for call in ephemera.call_args_list))
                finish.assert_not_called()
        self.assertEqual(registry.read_bytes(), before)

    def test_close_checks_every_service_before_stopping_any_container(self):
        project = "fullmag-worktree-lease"
        for state in ("running", "paused", "restarting"):
            with self.subTest(state=state):
                rows = (f"backend-id\trunning\t{project}-backend-1\tbackend\n"
                        f"helper-id\t{state}\tretirement-helper\tbuild-control\n")
                with patch.object(lifecycle, "_docker", return_value=subprocess.CompletedProcess(
                        ["docker"], 0, rows, "")) as docker:
                    with self.assertRaisesRegex(lifecycle.LifecycleError, "remain"):
                        lifecycle._retire_network(project)
                self.assertEqual(docker.call_count, 1)
                self.assertIn('com.docker.compose.service', docker.call_args.args[-1])

    def test_close_refuses_truncated_container_listing(self):
        rows = "backend-id\trunning\tbackend-1\tbackend\nhelper-id\trunning\n"
        with patch.object(lifecycle, "_docker", return_value=subprocess.CompletedProcess(
                ["docker"], 0, rows, "")) as docker:
            with self.assertRaisesRegex(lifecycle.LifecycleError, "Incomplete"):
                lifecycle._retire_network("fullmag-worktree-truncated")
        self.assertEqual(docker.call_count, 1)

    def test_close_removes_only_the_exact_labelled_network_by_id(self):
        for project, expected in (
            ("fullmag-worktree-tiny", "fullmag-worktree-tiny_fullmag"),
            ("fullmag-worktree-" + "x" * 52, "fullmag-net-1c7bc52ddbb6a43f"),
        ):
            with self.subTest(project=project):
                net_id = "a" * 64
                lines = (
                    f"{net_id}\t{expected}\n"
                    f"{'b' * 64}\t{project}-other_fullmag\n"
                    f"{'c' * 64}\tfullmag-net-0000000000000000\n"
                )
                empty = subprocess.CompletedProcess(["docker"], 0, "", "")
                listing = subprocess.CompletedProcess(["docker"], 0, lines, "")
                with patch.object(lifecycle, "_docker", side_effect=[empty, listing, empty]) as docker:
                    result = lifecycle._retire_network(project)

                _, query, removal = docker.call_args_list
                self.assertEqual(query.args[:2], ("network", "ls"))
                self.assertIn(f"label=com.docker.compose.project={project}", query.args)
                self.assertIn("--no-trunc", query.args)
                self.assertEqual(removal.args, ("network", "rm", net_id))
                self.assertEqual(result["removed_networks"], [expected])

    def test_close_does_not_confirm_a_busy_or_unidentified_network(self):
        project = "fullmag-worktree-test"
        empty = subprocess.CompletedProcess(["docker"], 0, "", "")
        busy = subprocess.CompletedProcess(["docker"], 1, "", "active endpoints")
        for net_id, reason in (("abc123", "network ID"), ("d" * 64, "active endpoints")):
            with self.subTest(net_id=net_id):
                listing = subprocess.CompletedProcess(["docker"], 0, f"{net_id}\t{project}_fullmag\n", "")
                with patch("docker_dev_host.container_settings", return_value={}), \
                        patch.object(subprocess, "run", side_effect=[empty, listing, busy]) as run:
                    with self.assertRaisesRegex(lifecycle.LifecycleError, reason):
                        lifecycle._retire_network(project)
                self.assertEqual(run.call_count, 2 if net_id == "abc123" else 3)

    def test_close_refuses_remove_worktree_when_unmerged_commits_exist(self):
        wt = self._add_worktree("task-unmerged")
        wt_layout = storage.resolve_layout(wt)
        storage.register(wt_layout, "task-unmerged", "antigravity", "wip")
        (wt / "feature.txt").write_text("unmerged\n", encoding="utf-8")
        _git(wt, "add", "feature.txt")
        _git(wt, "commit", "-m", "unmerged change")

        empty = subprocess.CompletedProcess(["docker"], 0, "", "")
        with patch.object(lifecycle, "_docker", return_value=empty), \
                patch("docker_worktree_finish.finish", return_value={"state": "succeeded", "mode": "no-docker-state"}):
            with self.assertRaisesRegex(lifecycle.LifecycleError, "not merged"):
                lifecycle.close_worktree(wt, "task-unmerged", "antigravity", "done", remove_worktree=True)
        self.assertTrue(wt.exists())

    def _gc(self, *, containers=(), volumes=(), images=(), apply=False):
        """Run gc against fixed Docker listings and return its report and mutations."""
        mutations: list[tuple[str, ...]] = []

        def fake_docker(*args: str, allow_failure: bool = False, timeout: int = 120):
            listing = {
                ("ps", "-a"): [f"id-{name}\texited\t{name}\t{project}" for name, project in containers],
                ("volume", "ls"): volumes,
                ("image", "ls"): images,
                ("ps", "-q"): (),
            }.get(args[:2])
            if listing is None:
                mutations.append(args)
                listing = ()
            return subprocess.CompletedProcess(["docker", *args], 0, "".join(f"{row}\n" for row in listing), "")

        with patch.object(lifecycle, "_docker", side_effect=fake_docker), \
                patch.object(lifecycle, "_list_group_containers", return_value=[]), \
                patch("docker_result_archive.stop_workspace_archive") as stop_archive:
            report = lifecycle.gc_worktrees(self.main, apply=apply)
        return report, mutations, [call.args[0] for call in stop_archive.call_args_list]

    def _ephemera(self, worktree_id: str) -> Path:
        path = Path(storage.resolve_layout(self.main)["storage_root"]) / "builds" / worktree_id
        path.mkdir(parents=True, exist_ok=True)
        (path / "old.o").write_bytes(b"x")
        return path

    def _branches(self) -> set[str]:
        return set(lifecycle._git(self.main, "branch", "--format", "%(refname:short)").stdout.split())

    def test_lifecycle_rejects_drift_and_binds_the_cleanup_runner(self):
        from docker_engine_inventory import EngineError
        self.binding.recheck.side_effect = EngineError("engine changed")
        with self.assertRaisesRegex(EngineError, "engine changed"):
            self._gc()
        with patch("docker_dev_host.docker_argv", return_value=["pinned", "ps"]), \
                patch("subprocess.run") as run:
            lifecycle._docker("ps", allow_failure=True)
            self.assertEqual(run.call_args.args[0], ["pinned", "ps"])
            storage._default_docker_runner(["ps"])
            self.assertEqual(run.call_args.args[0], ["pinned", "ps"])

    def test_gc_never_bootstraps_a_helper_or_removes_control_even_when_no_lease_is_known(self):
        wt = self._add_worktree("closed")
        project = lifecycle.compose_source_identity(wt)["project_name"]
        volume = control_volume_name(project)
        ephemera = self._ephemera(storage.identifier(wt))
        for apply in (False, True):
            with self.subTest(apply=apply), patch("docker_build_control.BuildControl") as helper:
                report, mutations, stops = self._gc(
                    containers=[(project+"-backend-1", project)], volumes=[volume], apply=apply)
                helper.assert_not_called()
                self.assertEqual((mutations, stops), ([], []))
                self.assertEqual(report["retained"][0]["volumes"], [volume])
                self.assertEqual(report["eligible"], [])
                self.assertTrue(report["blocked"])
                self.assertTrue(wt.exists() and ephemera.exists())
                self.assertIn("codex/closed", self._branches())
                if apply:
                    self.assertTrue(report["applied"]["errors"])
                    self.assertEqual(report["applied"]["removed_volumes"], [])

    def test_gc_keeps_control_volumes_without_a_checkout(self):
        lost, prunable = self._add_worktree("lost"), self._add_worktree("prunable")
        lost_project = f"fullmag-worktree-{storage.identifier(lost)}"
        lost_ephemera = self._ephemera(storage.identifier(lost))
        for path in (lost, prunable):
            shutil.rmtree(path)
        ids = {name: f"{name}-0123456789abcdef" for name in ("unknown", "known", "retired")}
        orphans = {name: f"fullmag-worktree-{key}" for name, key in ids.items()}
        index = Path(storage.resolve_layout(self.main)["storage_root"]) / "index"
        index.mkdir(parents=True)
        (index / f"{ids['known']}.json").write_text(json.dumps({"repo_root": "/old/known"}), encoding="utf-8")
        (index / f"{ids['retired']}.json").write_text(json.dumps({
            "repo_root": "/old/retired", "state": "completed",
            "docker_cache_retirement": {"state": "succeeded", "compose_project": orphans["retired"]},
        }), encoding="utf-8")
        orphan_ephemera = self._ephemera(ids["unknown"])
        projects = [lost_project, *orphans.values()]
        docker = {
            "containers": [(f"{project}-backend-1", project) for project in projects],
            "volumes": [name for project in projects
                        for name in (control_volume_name(project), f"fullmag-legacy-{project}")],
            "images": [f"fullmag/{project}-base:x" for project in projects],
        }
        dry, mutations, _ = self._gc(**docker)
        self.assertEqual(mutations, [])
        applied, mutations, archives = self._gc(**docker, apply=True)

        self.assertEqual((mutations, archives), ([], []))
        self.assertEqual(dry["retained"], applied["retained"])
        retained = {item["compose_project"]: item for item in applied["retained"]}
        self.assertEqual(set(retained), set(projects))
        self.assertEqual({item["reason"] for item in retained.values()}, {"control-volume-without-checkout"})
        self.assertIn("/old/known", retained[orphans["known"]]["next_step"])
        self.assertIn("no registry record", retained[orphans["unknown"]]["next_step"])
        self.assertIn("None required", retained[orphans["retired"]]["next_step"])
        self.assertTrue(lost_ephemera.exists() and orphan_ephemera.exists())
        self.assertIn("codex/lost", self._branches())
        registered = {Path(record["worktree"]).name for record in storage.worktree_records(self.main)}
        self.assertEqual(registered, {"fullmag", "lost", prunable.name})

    def test_gc_uses_the_compose_project_of_a_dotted_worktree_name(self):
        wt = self._add_worktree("release-1.2")
        project = lifecycle.compose_source_identity(wt)["project_name"]
        self.assertNotIn(".", project)
        applied, mutations, _ = self._gc(volumes=[control_volume_name(project)],
                                         containers=[(f"{project}-backend-1", project)], apply=True)
        self.assertEqual([item["reason"] for item in applied["retained"]], ["control-requires-managed-close"])
        self.assertEqual(mutations, [])
        self.assertTrue(wt.exists())

    def test_gc_stops_when_the_volume_list_is_unavailable(self):
        wt = self._add_worktree("merged")
        failed = subprocess.CompletedProcess(["docker"], 1, "", "daemon unavailable")
        with patch.object(lifecycle.subprocess, "run", side_effect=lambda argv, **options: (
                failed if argv[0] == "docker" else REAL_RUN(argv, **options))):
            with self.assertRaisesRegex(lifecycle.LifecycleError, "daemon unavailable"):
                lifecycle.gc_worktrees(self.main, apply=True)
        self.assertTrue(wt.exists())

    def test_gc_protects_running_dirty_unmerged_and_user_data_and_unqualified_merged_and_orphans(self):
        wt_merged = self._add_worktree("merged-clean")
        wt_dirty = self._add_worktree("dirty-wip")
        wt_unmerged = self._add_worktree("unmerged-wip")
        wt_running = self._add_worktree("running-active")

        (wt_dirty / "untracked.txt").write_text("wip\n", encoding="utf-8")
        (wt_unmerged / "ahead.txt").write_text("ahead\n", encoding="utf-8")
        _git(wt_unmerged, "add", "ahead.txt")
        _git(wt_unmerged, "commit", "-m", "ahead")

        merged_layout = storage.resolve_layout(wt_merged)
        running_layout = storage.resolve_layout(wt_running)
        storage_root = Path(merged_layout["storage_root"])
        storage.initialize(merged_layout)

        # Populate ephemeral dirs for merged worktree, an orphan worktree ID, and protected user-data.
        merged_ephem = storage_root / "runtimes" / merged_layout["worktree_id"]
        merged_ephem.mkdir(parents=True, exist_ok=True)
        (merged_ephem / "bin.dat").write_bytes(b"a" * 64)
        orphan_ephem = storage_root / "builds" / "deleted-old-wt-deadbeef01234567"
        orphan_ephem.mkdir(parents=True, exist_ok=True)
        (orphan_ephem / "old.o").write_bytes(b"b" * 128)
        user_data = storage_root / "user-data" / "keep.zarr"
        user_data.parent.mkdir(parents=True, exist_ok=True)
        user_data.write_text("precious\n", encoding="utf-8")

        merged_proj = f"fullmag-worktree-{merged_layout['worktree_id']}"
        running_proj = f"fullmag-worktree-{running_layout['worktree_id']}"
        orphan_proj = "fullmag-worktree-deleted-old-wt-deadbeef01234567"

        docker_ops: list[tuple[str, ...]] = []

        def fake_docker(*args: str, allow_failure: bool = False, timeout: int = 120):
            docker_ops.append(args)
            if args[:2] == ("ps", "-a"):
                return subprocess.CompletedProcess(
                    ["docker", *args], 0,
                    f"c1\texited\t{merged_proj}-frontend-1\t{merged_proj}\n"
                    f"c2\trunning\t{running_proj}-backend-1\t{running_proj}\n"
                    f"c3\texited\t{orphan_proj}-backend-1\t{orphan_proj}\n"
                    f"c4\trunning\tbankcook-events-events-1\tbankcook-events\n",
                    "",
                )
            if args[:2] == ("ps", "-q"):
                return subprocess.CompletedProcess(["docker", *args], 0, "c2\nc4\n", "")
            if args[:1] == ("inspect",):
                return subprocess.CompletedProcess(["docker", *args], 0, "[{}, {}]", "")
            if args[:2] == ("volume", "ls"):
                return subprocess.CompletedProcess(
                    ["docker", *args], 0,
                    f"fullmag-shared-cargo-v1-proj\n"
                    f"fullmag-shared-packages-v1-proj\n"
                    f"{control_volume_name(merged_proj)}\n"
                    f"{control_volume_name(running_proj)}\n"
                    f"fullmag-legacy-cache-{orphan_proj}\n",
                    "",
                )
            if args[:2] == ("image", "ls"):
                return subprocess.CompletedProcess(
                    ["docker", *args], 0,
                    f"fullmag/{merged_proj}-base:sha-1\n"
                    f"fullmag/{orphan_proj}-base:sha-2\n"
                    f"fullmag/{running_proj}-base:sha-3\n",
                    "",
                )
            return subprocess.CompletedProcess(["docker", *args], 0, "", "")

        # Dry-run mutates nothing.
        with patch.object(lifecycle, "_docker", side_effect=fake_docker):
            dry = lifecycle.gc_worktrees(self.main, apply=False)
        self.assertTrue(dry["dry_run"])
        self.assertEqual(dry["counts"]["safe_to_reclaim_worktrees"], 0)
        self.assertEqual(dry["counts"]["needs_decision_worktrees"], 2)
        self.assertEqual(dry["counts"]["orphaned_exited_containers"], 1)
        self.assertEqual(dry["counts"]["orphaned_volumes"], 1)
        self.assertTrue(wt_merged.exists())
        self.assertTrue(orphan_ephem.exists())

        docker_ops.clear()
        with patch.object(lifecycle, "_docker", side_effect=fake_docker):
            applied = lifecycle.gc_worktrees(self.main, apply=True)
        self.assertTrue(applied["applied"]["errors"])
        self.assertTrue(applied["unknown"])
        self.assertTrue(applied["blocked"])
        for path in (wt_merged, merged_ephem, orphan_ephem, wt_dirty, wt_unmerged, wt_running, user_data):
            self.assertTrue(path.exists())
        self.assertFalse(any("rm" in op or "prune" in op or "run" in op for op in docker_ops))

    def test_read_only_inventory_groups_podman_and_docker_scoped_tags_and_keeps_stopped_pins(self):
        repo = "fullmag/fullmag-worktree-sample-development-backend:inputs-"
        refs = [prefix + repo + key * 24 for key, prefix in zip("abc", ["docker.io/", "localhost/", ""])]
        foreign = "registry.invalid/" + refs[2]
        listing = "".join(
            f"sha256:{key * 64}\t{ref}\t2026-12-0{4 - pos} 08:00:00 +0000 UTC\n"
            for pos, (key, ref) in enumerate(zip("abcd", [*refs, foreign])))
        with patch.object(lifecycle, "_in_use_image_ids", return_value={"c"*64}), \
                patch.object(lifecycle, "_docker", return_value=subprocess.CompletedProcess([], 0, listing, "")) as call:
            dry = lifecycle.trim_docker_cache(self.main, keep_images=1)
        self.assertEqual(call.call_count, 1)
        self.assertEqual(dry["kept_dev_tags"], [refs[0], refs[2]])
        self.assertEqual(dry["candidate_dev_tags"], [refs[1]])
        self.assertEqual(dry["eligible"], [])
        self.assertEqual(dry["removed_dev_tags"], [])
        with patch.object(lifecycle, "_docker", return_value=subprocess.CompletedProcess(
                [], 0, "\n".join([*refs, foreign]), "")):
            self.assertEqual(lifecycle._docker_all_worktree_images(), sorted(refs))

    def test_trim_docker_cache_keeps_newest_and_in_use_and_never_runs_system_prune(self):
        docker_ops: list[tuple[str, ...]] = []

        def fake_docker(*args: str, allow_failure: bool = False, timeout: int = 120):
            docker_ops.append(args)
            if args[:2] == ("ps", "-aq"):
                return subprocess.CompletedProcess(["docker", *args], 0, "c1\n", "")
            if args[:1] == ("inspect",):
                return subprocess.CompletedProcess(["docker", *args], 0, "sha256:inuse\n", "")
            if args[:2] == ("image", "ls"):
                return subprocess.CompletedProcess(
                    ["docker", *args], 0,
                    "sha256:newest\tfullmag/development-backend:inputs-aaaa1111\t2026-12-06 08:00:00 +0000 UTC\n"
                    "sha256:second\tfullmag/development-backend:inputs-bbbb2222\t2026-12-05 08:00:00 +0000 UTC\n"
                    "sha256:inuse\tfullmag/development-backend:inputs-cccc3333\t2026-12-04 08:00:00 +0000 UTC\n"
                    "sha256:old1\tfullmag/development-backend:inputs-dddd4444\t2026-12-03 08:00:00 +0000 UTC\n",
                    "",
                )
            return subprocess.CompletedProcess(["docker", *args], 0, "Total: 10GB\n", "")

        with patch.object(lifecycle, "_docker", side_effect=fake_docker):
            dry = lifecycle.trim_docker_cache(self.main, apply=False, keep_images=2, keep_buildkit="25GB")
        self.assertEqual(dry["candidate_dev_tags"], ["fullmag/development-backend:inputs-dddd4444"])
        self.assertIn("fullmag/development-backend:inputs-cccc3333", dry["kept_dev_tags"])
        self.assertEqual(dry["removed_dev_tags"], [])

        docker_ops.clear()
        with patch.object(lifecycle, "_docker", side_effect=fake_docker):
            res = lifecycle.trim_docker_cache(self.main, apply=True, keep_images=2, keep_buildkit="25GB")
        self.assertEqual(res["removed_dev_tags"], [])
        self.assertTrue(res["errors"])
        self.assertFalse(any("prune" in op or "rm" in op for op in docker_ops))
        self.assertFalse(any(op[:2] == ("system", "prune") for op in docker_ops))

        with self.assertRaises(lifecycle.LifecycleError):
            lifecycle.trim_docker_cache(self.main, keep_buildkit="not-a-size")
        with self.assertRaises(lifecycle.LifecycleError):
            lifecycle.trim_docker_cache(self.main, keep_images=0)

    def test_failed_apply_returns_error_and_preserves_checkout_branch_and_ephemera(self):
        wt = self._add_worktree("undecided")
        path = self._ephemera(storage.identifier(wt))
        with patch.object(lifecycle, "_docker", return_value=subprocess.CompletedProcess([], 0, "", "")), \
                patch("builtins.print") as output:
            result = lifecycle.main(["gc", "--repo-root", str(self.main), "--apply"])
        self.assertNotEqual(result, 0)
        report = json.loads(output.call_args.args[0])
        self.assertTrue(report["applied"]["errors"])
        self.assertTrue(wt.exists() and path.exists())
        self.assertIn("codex/undecided", self._branches())

    def test_close_rechecks_head_after_retirement_before_git_removal(self):
        wt = self._add_worktree("moving")
        storage.register(storage.resolve_layout(wt), "moving", "codex", "close")
        def changed(*args, **kwargs):
            _git(wt, "commit", "--allow-empty", "-m", "changed")
            return {"state": "succeeded", "mode": "no-docker-state"}
        with patch.object(lifecycle, "_docker", return_value=subprocess.CompletedProcess([], 0, "", "")), \
                patch("docker_worktree_finish.finish", side_effect=changed), \
                patch("docker_result_archive.stop_workspace_archive"):
            with self.assertRaisesRegex(lifecycle.LifecycleError, "changed"):
                lifecycle.close_worktree(wt, "moving", "codex", "close", remove_worktree=True)
        self.assertTrue(wt.exists())
        self.assertIn("codex/moving", self._branches())

    def test_gc_reports_stray_in_tree_targets_without_removing_them(self):
        wt_merged = self._add_worktree("merged-with-target")
        wt_dirty = self._add_worktree("dirty-with-target")
        (wt_dirty / "wip.txt").write_text("wip\n", encoding="utf-8")
        # Git ignores target/ in real repo; add .gitignore in test repo so merged worktree stays git-clean.
        (wt_merged / ".gitignore").write_text("target/\n", encoding="utf-8")
        _git(wt_merged, "add", ".gitignore")
        _git(wt_merged, "commit", "-m", "ignore target")
        _git(self.main, "merge", "--ff-only", "codex/merged-with-target")

        merged_target = wt_merged / "target" / "debug"
        merged_target.mkdir(parents=True)
        (merged_target / "big.rlib").write_bytes(b"m" * 100)
        dirty_target = wt_dirty / "target" / "debug"
        dirty_target.mkdir(parents=True)
        (dirty_target / "keep.rlib").write_bytes(b"d" * 200)

        def fake_docker(*args: str, allow_failure: bool = False, timeout: int = 120):
            if args[:1] == ("inspect",):
                return subprocess.CompletedProcess(["docker", *args], 0, "[]", "")
            return subprocess.CompletedProcess(["docker", *args], 0, "", "")

        with patch.object(lifecycle, "_docker", side_effect=fake_docker):
            dry = lifecycle.gc_worktrees(self.main, apply=False)
        self.assertEqual(dry["counts"]["stray_in_tree_targets"], 2)
        self.assertEqual(dry["counts"]["stray_in_tree_target_bytes"], 300)

        with patch.object(lifecycle, "_docker", side_effect=fake_docker):
            applied = lifecycle.gc_worktrees(self.main, apply=True)
        self.assertTrue(applied["applied"]["errors"])
        self.assertTrue((merged_target / "big.rlib").exists())
        self.assertTrue((dirty_target / "keep.rlib").exists())

    def test_close_cannot_remove_control_or_ledger_even_with_retirement_receipt(self):
        wt = self._add_worktree("valid-slot")
        layout = storage.resolve_layout(wt)
        storage.register(layout, "valid-slot", "fullmagvalid", "slot")
        project = lifecycle.compose_source_identity(wt)["project_name"]
        receipt = {"state": "succeeded", "compose_project": project,
                   "receipt": f"docker-volume://{control_volume_name(project)}/cache-retirement/result.json"}
        for remove_worktree, remove_containers in ((True, True), (True, False), (False, True)):
            with self.subTest(remove_worktree=remove_worktree, remove_containers=remove_containers), \
                    patch.object(lifecycle, "_docker") as daemon, \
                    patch("docker_worktree_finish.finish", return_value=receipt) as finish:
                with self.assertRaisesRegex(lifecycle.LifecycleError, "control"):
                    lifecycle.close_worktree(
                        wt, "valid-slot", "fullmagvalid", "slot", remove_containers=remove_containers,
                        remove_worktree=remove_worktree, allow_unmerged=True, remove_retired_control_volume=True)
                daemon.assert_not_called()
                finish.assert_not_called()
                self.assertTrue(wt.exists())

    @unittest.skipUnless(os.name == "posix" and shutil.which("just"), "requires just and Bash")
    def test_audit_recipes_bypass_builds_links_and_registry_initialization(self):
        wt = self._recipe_fixture()
        (self.project / "tools" / "docker").write_text("#!/bin/sh\nexit 0\n")
        for recipe in ("worktree-gc", "docker-cache-trim"):
            result = subprocess.run(["just", recipe], cwd=wt, capture_output=True, text=True)
            self.assertEqual(result.returncode, 0, result.stderr)
            self.assertTrue(json.loads(result.stdout)["dry_run"])
            self.assertFalse((wt / "target").exists())
            self.assertFalse((self.project / "storage").exists())


if __name__ == "__main__":
    unittest.main()
