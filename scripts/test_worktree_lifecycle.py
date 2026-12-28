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
from unittest.mock import Mock, patch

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
            "def finish(*args, **kwargs): return {'state': 'succeeded'}\n", encoding="utf-8"
        )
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

    def test_close_checks_task_ownership_before_touching_services(self):
        wt = self._add_worktree("protected")
        layout = storage.resolve_layout(wt)
        storage.register(layout, "protected", "codex", "active")
        for task, owner in (("other", "codex"), ("protected", "antigravity")):
            with self.subTest(task=task, owner=owner), patch.object(lifecycle, "_stop_and_remove_group_containers") as stop, \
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
        with patch.object(lifecycle, "_stop_and_remove_group_containers") as stop, \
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

    def test_close_refuses_main_checkout(self):
        with self.assertRaisesRegex(lifecycle.LifecycleError, "main checkout"):
            lifecycle.close_worktree(self.main, "task", "antigravity", "done")

    def test_close_stops_and_removes_only_target_group_containers_and_removes_clean_merged_worktree(self):
        wt = self._add_worktree("task-close")
        wt_layout = storage.resolve_layout(wt)
        storage.register(wt_layout, "task-close", "antigravity", "test close")
        compose_project = f"fullmag-worktree-{wt_layout['worktree_id']}"

        docker_calls: list[tuple[str, ...]] = []

        def fake_docker(*args: str, allow_failure: bool = False, timeout: int = 120):
            docker_calls.append(args)
            if args[:2] == ("ps", "-a"):
                return subprocess.CompletedProcess(
                    ["docker", *args], 0,
                    f"cid-run\trunning\t{compose_project}-backend-1\tbackend\n"
                    f"cid-exit\texited\t{compose_project}-frontend-1\tfrontend\n",
                    "",
                )
            if args[:2] == ("network", "ls"):
                return subprocess.CompletedProcess(["docker", *args], 0, f"{'f' * 64}\t{compose_project}_default\n", "")
            return subprocess.CompletedProcess(["docker", *args], 0, "", "")

        with patch.object(lifecycle, "_docker", side_effect=fake_docker), \
                patch("docker_worktree_finish.finish", return_value={"state": "succeeded", "mode": "no-docker-state"}):
            result = lifecycle.close_worktree(
                wt,
                "task-close",
                "antigravity",
                "merged PR",
                remove_containers=True,
                remove_worktree=True,
            )

        self.assertEqual(result["container_cleanup"]["stopped_containers"], [f"{compose_project}-backend-1"])
        self.assertEqual(
            result["container_cleanup"]["removed_containers"],
            [f"{compose_project}-backend-1", f"{compose_project}-frontend-1"],
        )
        self.assertEqual(result["container_cleanup"]["removed_networks"], [f"{compose_project}_default"])
        self.assertTrue(result["worktree_removed"])
        self.assertEqual(result["branch_deleted"], "codex/task-close")
        self.assertFalse(wt.exists())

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
                    with self.assertRaisesRegex(lifecycle.LifecycleError, "build-control"):
                        lifecycle._stop_and_remove_group_containers(project)
                self.assertEqual(docker.call_count, 1)
                self.assertIn('com.docker.compose.service', docker.call_args.args[-1])

    def test_close_refuses_truncated_container_listing(self):
        rows = "backend-id\trunning\tbackend-1\tbackend\nhelper-id\trunning\n"
        with patch.object(lifecycle, "_docker", return_value=subprocess.CompletedProcess(
                ["docker"], 0, rows, "")) as docker:
            with self.assertRaisesRegex(lifecycle.LifecycleError, "Incomplete"):
                lifecycle._stop_and_remove_group_containers("fullmag-worktree-truncated")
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
                    result = lifecycle._stop_and_remove_group_containers(project)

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
                with patch.object(subprocess, "run", side_effect=[empty, listing, busy]) as run:
                    with self.assertRaisesRegex(lifecycle.LifecycleError, reason):
                        lifecycle._stop_and_remove_group_containers(project)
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

    def _patch_lease_reader(self, **active_lease_error):
        """Replace every Docker access of the marker reader; the reader has its own tests."""
        for target, options in (
            ("docker_worktree_finish.control_helper_image", {"return_value": "sha256:" + "a" * 64}),
            ("docker_build_control.BuildControl", {"side_effect": lambda identity, image: identity}),
            ("docker_orphaned_lease.active_lease_error", active_lease_error),
        ):
            patcher = patch(target, **options)
            patcher.start()
            self.addCleanup(patcher.stop)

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
        path.mkdir(parents=True)
        (path / "old.o").write_bytes(b"x")
        return path

    def _branches(self) -> set[str]:
        return set(lifecycle._git(self.main, "branch", "--format", "%(refname:short)").stdout.split())

    def test_gc_keeps_a_group_whose_lease_is_active_or_unreadable_and_continues(self):
        cases = {
            "active-control-lease": {"return_value": BuildControlError("attempt abc, phase toolchain. Use: just x")},
            "control-lease-unreadable": {"side_effect": KeyError("fem-gpu-toolchain")},
        }
        for reason, outcome in cases.items():
            with self.subTest(reason=reason):
                leased, free = self._add_worktree(f"leased-{reason}"), self._add_worktree(f"free-{reason}")
                leased_id, free_id = (storage.identifier(path) for path in (leased, free))
                leased_project, free_project = (f"fullmag-worktree-{key}" for key in (leased_id, free_id))
                leased_ephemera, free_ephemera = self._ephemera(leased_id), self._ephemera(free_id)
                reader = Mock(**outcome)
                self._patch_lease_reader(side_effect=lambda identity, reader=reader, project=leased_project: (
                    reader() if identity["project_name"] == project else None))
                docker = {
                    "containers": [(f"{leased_project}-backend-1", leased_project),
                                   (f"{leased_project}-unlabelled", ""),
                                   (f"{free_project}-backend-1", free_project)],
                    "volumes": [control_volume_name(leased_project), f"fullmag-legacy-{leased_project}",
                                control_volume_name(free_project)],
                    "images": [f"fullmag/{leased_project}-base:x", f"fullmag/{free_project}-base:x"],
                }
                dry, mutations, _ = self._gc(**docker)
                self.assertEqual(mutations, [])
                applied, mutations, archives = self._gc(**docker, apply=True)

                self.assertEqual(dry["retained"], applied["retained"])
                (item,) = applied["retained"]
                self.assertEqual((item["reason"], item["compose_project"]), (reason, leased_project))
                self.assertEqual(item["volumes"], sorted(docker["volumes"][:2]))
                self.assertEqual(len(item["containers"]), 2)
                self.assertIn("phase toolchain" if reason.startswith("active") else "fem-gpu-toolchain", item["detail"])
                self.assertTrue(item["next_step"])
                self.assertFalse(any(leased_project in str(call) for call in mutations), mutations)
                self.assertNotIn(leased_project, archives)
                self.assertTrue(leased.exists() and leased_ephemera.exists())
                self.assertIn(f"codex/leased-{reason}", self._branches())

                self.assertEqual(applied["applied"]["removed_volumes"], [control_volume_name(free_project)])
                self.assertFalse(free.exists() or free_ephemera.exists())
                self.assertNotIn(f"codex/free-{reason}", self._branches())
                _git(self.main, "worktree", "remove", str(leased))

    def test_gc_keeps_control_volumes_without_a_checkout(self):
        self._patch_lease_reader(side_effect=AssertionError("a missing checkout has no Compose identity"))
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

        self.assertEqual((mutations, archives), ([], [f"fullmag-worktree-{storage.identifier(prunable)}"]))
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
        self.assertEqual(registered, {"fullmag", "lost"})

    def test_gc_uses_the_compose_project_of_a_dotted_worktree_name(self):
        wt = self._add_worktree("release-1.2")
        project = lifecycle.compose_source_identity(wt)["project_name"]
        self.assertNotIn(".", project)
        self._patch_lease_reader(return_value=BuildControlError("attempt abc, phase resume"))
        applied, mutations, _ = self._gc(volumes=[control_volume_name(project)],
                                         containers=[(f"{project}-backend-1", project)], apply=True)
        self.assertEqual([item["reason"] for item in applied["retained"]], ["active-control-lease"])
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

    def test_gc_protects_running_dirty_unmerged_and_user_data_while_reclaiming_merged_and_orphans(self):
        self._patch_lease_reader(return_value=None)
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
                return subprocess.CompletedProcess(["docker", *args], 0, "[]", "")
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
        self.assertEqual(dry["counts"]["safe_to_reclaim_worktrees"], 1)
        self.assertEqual(dry["counts"]["needs_decision_worktrees"], 2)
        self.assertEqual(dry["counts"]["orphaned_exited_containers"], 1)
        self.assertEqual(dry["counts"]["orphaned_volumes"], 1)
        self.assertTrue(wt_merged.exists())
        self.assertTrue(orphan_ephem.exists())

        # Apply reclaims only merged + orphaned; preserves running, dirty, unmerged, user-data, shared volumes, and bankcook.
        docker_ops.clear()
        with (
            patch.object(lifecycle, "_docker", side_effect=fake_docker),
            patch.object(lifecycle, "_list_group_containers", return_value=[]) as after_container_removal,
            patch("docker_result_archive.stop_workspace_archive") as stop_archive,
        ):
            applied = lifecycle.gc_worktrees(self.main, apply=True)
        expected_archive_groups = {merged_proj, orphan_proj}
        self.assertEqual({call.args[0] for call in after_container_removal.call_args_list}, expected_archive_groups)
        self.assertEqual({call.args[0] for call in stop_archive.call_args_list}, expected_archive_groups)
        self.assertFalse(applied["dry_run"])
        self.assertFalse(wt_merged.exists())
        self.assertFalse(merged_ephem.exists())
        self.assertFalse(orphan_ephem.exists())
        self.assertTrue(wt_dirty.exists())
        self.assertTrue(wt_unmerged.exists())
        self.assertTrue(wt_running.exists())
        self.assertTrue(user_data.exists())

        # Verify shared volumes and foreign containers were never touched.
        rm_vols = [op[2] for op in docker_ops if op[:2] == ("volume", "rm")]
        self.assertEqual(sorted(rm_vols), sorted([
            control_volume_name(merged_proj),
            f"fullmag-legacy-cache-{orphan_proj}",
        ]))
        rm_containers = [op[1] for op in docker_ops if op[:1] == ("rm",)]
        self.assertEqual(sorted(rm_containers), ["c1", "c3"])

    def test_trim_docker_cache_keeps_newest_and_in_use_and_never_runs_system_prune(self):
        docker_ops: list[tuple[str, ...]] = []

        def fake_docker(*args: str, allow_failure: bool = False, timeout: int = 120):
            docker_ops.append(args)
            if args[:2] == ("ps", "-aq"):
                return subprocess.CompletedProcess(["docker", *args], 0, "c1\n", "")
            if args[:1] == ("inspect",):
                return subprocess.CompletedProcess(["docker", *args], 0, "sha256:inuse\n", "")
            if args[:2] == ("image", "ls") and args[-1] == "fullmag/development-backend":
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
        self.assertEqual(res["removed_dev_tags"], ["fullmag/development-backend:inputs-dddd4444"])
        self.assertIn(("builder", "prune", "--force", "--keep-storage=25GB"), docker_ops)
        self.assertFalse(any(op[:2] == ("system", "prune") for op in docker_ops))

        with self.assertRaises(lifecycle.LifecycleError):
            lifecycle.trim_docker_cache(self.main, keep_buildkit="not-a-size")
        with self.assertRaises(lifecycle.LifecycleError):
            lifecycle.trim_docker_cache(self.main, keep_images=0)

    def test_gc_apply_records_ephemera_errors_and_still_removes_merged_clean_worktree(self):
        wt_merged = self._add_worktree("merged-with-locked-ephem")
        merged_layout = storage.resolve_layout(wt_merged)
        storage_root = Path(merged_layout["storage_root"])
        storage.initialize(merged_layout)
        locked_dir = storage_root / "runtimes" / merged_layout["worktree_id"]
        locked_dir.mkdir(parents=True, exist_ok=True)
        (locked_dir / "locked.bin").write_bytes(b"z" * 16)
        real_rmtree = storage.shutil.rmtree

        def lock_only_runtime(path, *args, **kwargs):
            if Path(path).resolve() == locked_dir.resolve():
                raise PermissionError(13, "Permission denied", str(path))
            return real_rmtree(path, *args, **kwargs)

        def fake_docker(*args: str, allow_failure: bool = False, timeout: int = 120):
            if args[:1] == ("inspect",):
                return subprocess.CompletedProcess(["docker", *args], 0, "[]", "")
            return subprocess.CompletedProcess(["docker", *args], 0, "", "")

        with patch.object(lifecycle, "_docker", side_effect=fake_docker), \
                patch.object(storage.shutil, "rmtree", side_effect=lock_only_runtime):
            result = lifecycle.gc_worktrees(self.main, apply=True)

        self.assertFalse(wt_merged.exists())
        self.assertFalse((storage_root / "builds" / merged_layout["worktree_id"]).exists())
        self.assertEqual(result["applied"]["removed_worktrees"], [str(wt_merged)])
        self.assertEqual(result["applied"]["deleted_branches"], ["codex/merged-with-locked-ephem"])
        self.assertEqual(len(result["applied"]["errors"]), 1)
        self.assertIn("permission denied", result["applied"]["errors"][0].lower())

    @unittest.skipIf(os.name == "nt", "POSIX container UID fallback")
    def test_gc_apply_uses_scoped_docker_helper_for_container_uid_ephemera(self):
        wt_merged = self._add_worktree("merged-container-uid-ephem")
        merged_layout = storage.resolve_layout(wt_merged)
        storage_root = Path(merged_layout["storage_root"])
        storage.initialize(merged_layout)
        locked_dir = storage_root / "runtimes" / merged_layout["worktree_id"]
        (locked_dir / "docker-volume-dev").mkdir(parents=True, exist_ok=True)
        (locked_dir / "docker-volume-dev" / "run.bin").write_bytes(b"q" * 24)
        real_rmtree = storage.shutil.rmtree
        locked_attempts = {"count": 0}
        docker_ops: list[tuple[str, ...]] = []

        def flaky_rmtree(path, *args, **kwargs):
            if Path(path).resolve() == locked_dir.resolve():
                locked_attempts["count"] += 1
                if locked_attempts["count"] <= 2:
                    raise PermissionError(13, "Permission denied", str(path))
            return real_rmtree(path, *args, **kwargs)

        def fake_docker(*args: str, allow_failure: bool = False, timeout: int = 120):
            docker_ops.append(args)
            if args[:1] == ("inspect",):
                return subprocess.CompletedProcess(["docker", *args], 0, "[]", "")
            if args[:2] == ("image", "ls") and args[-1] == "fullmag/development-backend":
                return subprocess.CompletedProcess(
                    ["docker", *args], 0, "fullmag/development-backend:inputs-abc123\n", ""
                )
            return subprocess.CompletedProcess(["docker", *args], 0, "", "")

        with patch.object(lifecycle, "_docker", side_effect=fake_docker), \
                patch.object(storage.shutil, "rmtree", side_effect=flaky_rmtree):
            result = lifecycle.gc_worktrees(self.main, apply=True)

        self.assertEqual(result["applied"]["errors"], [])
        self.assertFalse(locked_dir.exists())
        self.assertFalse(wt_merged.exists())
        run_calls = [op for op in docker_ops if op[:1] == ("run",)]
        self.assertEqual(len(run_calls), 1)
        self.assertIn("--pull=never", run_calls[0])
        self.assertIn("--read-only", run_calls[0])
        self.assertIn(f"{locked_dir.resolve()}:/cleanup/d0:rw", run_calls[0])

    def test_gc_reports_stray_in_tree_targets_and_removes_only_safe_reclaim_target(self):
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
        self.assertEqual(applied["applied"]["errors"], [])
        self.assertFalse(wt_merged.exists())
        self.assertTrue((wt_dirty / "target" / "debug" / "keep.rlib").exists())

    def _canonical_control_volume_doc(self, control_vol: str, compose_project: str, **overrides) -> dict:
        doc = {
            "Name": control_vol,
            "Driver": "local",
            "Scope": "local",
            "Mountpoint": f"/var/lib/docker/volumes/{control_vol}/_data",
            "Options": None,
            "Labels": {
                "com.fullmag.compose.project": compose_project,
                "com.fullmag.toolchain.control.project": compose_project,
                "com.fullmag.toolchain.control.schema": "fullmag.docker-toolchain-control.v1",
                "com.fullmag.toolchain.control.mount": "/opt/fullmag/control",
            },
        }
        doc.update(overrides)
        return doc

    def test_close_remove_retired_control_volume_removes_only_verified_retired_volume(self):
        from bootstrap_docker_toolchain import control_volume_name

        wt = self._add_worktree("valid-slot-1")
        wt_layout = storage.resolve_layout(wt)
        storage.register(wt_layout, "valid-slot-1", "fullmagvalid", "fullmagvalid-valid-slot-1")
        compose_project = f"fullmag-worktree-{wt_layout['worktree_id']}"
        control_vol = control_volume_name(compose_project)
        docker_calls: list[tuple[str, ...]] = []
        ps_count = 0

        def fake_docker(*args: str, allow_failure: bool = False, timeout: int = 120):
            nonlocal ps_count
            docker_calls.append(args)
            if args == ("ps", "-a", "-q"):
                ps_count += 1
                return subprocess.CompletedProcess(["docker", *args], 0, "vanished1\n" if ps_count == 1 else "", "")
            if args == ("inspect", "vanished1"):
                return subprocess.CompletedProcess(
                    ["docker", *args], 1, "", "Error response from daemon: No such container: vanished1\n"
                )
            if args[:2] == ("volume", "inspect") and args[2:] == (control_vol,):
                doc = [self._canonical_control_volume_doc(control_vol, compose_project)]
                return subprocess.CompletedProcess(["docker", *args], 0, json.dumps(doc), "")
            if args[:2] == ("volume", "rm"):
                return subprocess.CompletedProcess(["docker", *args], 0, f"{control_vol}\n", "")
            return subprocess.CompletedProcess(["docker", *args], 0, "", "")

        with patch.object(lifecycle, "_docker", side_effect=fake_docker), \
                patch("docker_result_archive.stop_workspace_archive"), \
                patch("docker_worktree_finish.finish", return_value={
                    "state": "succeeded",
                    "compose_project": compose_project,
                    "receipt": f"docker-volume://{control_vol}/cache-retirement/result.json",
                }):
            result = lifecycle.close_worktree(
                wt,
                "valid-slot-1",
                "fullmagvalid",
                "fullmagvalid-valid-slot-1",
                remove_containers=True,
                remove_worktree=True,
                allow_unmerged=True,
                remove_retired_control_volume=True,
            )

        self.assertTrue(result["worktree_removed"])
        self.assertFalse(wt.exists())
        self.assertTrue(result["retired_control_volume_removed"])
        self.assertEqual(result["removed_control_volume"], control_vol)
        self.assertIn(("ps", "-a", "-q"), docker_calls)
        self.assertIn(("volume", "rm", control_vol), docker_calls)
        self.assertFalse(any("-f" in call or "--force" in call for call in docker_calls if call[:2] == ("volume", "rm")))

    def test_close_remove_retired_control_volume_fails_closed_on_invalid_preconditions_or_mismatch(self):
        from bootstrap_docker_toolchain import control_volume_name

        wt = self._add_worktree("valid-slot-guard")
        wt_layout = storage.resolve_layout(wt)
        storage.register(wt_layout, "valid-slot-guard", "fullmagvalid", "guard")
        compose_project = f"fullmag-worktree-{wt_layout['worktree_id']}"
        control_vol = control_volume_name(compose_project)
        valid_retirement = {
            "state": "succeeded",
            "compose_project": compose_project,
            "receipt": f"docker-volume://{control_vol}/ns-1/cache-retirement/result.json",
        }

        with patch.object(lifecycle, "_stop_and_remove_group_containers") as stop:
            with self.assertRaisesRegex(lifecycle.LifecycleError, "--remove-worktree"):
                lifecycle.close_worktree(
                    wt, "valid-slot-guard", "fullmagvalid", "guard",
                    remove_containers=True, remove_worktree=False,
                    remove_retired_control_volume=True,
                )
            with self.assertRaisesRegex(lifecycle.LifecycleError, "container removal"):
                lifecycle.close_worktree(
                    wt, "valid-slot-guard", "fullmagvalid", "guard",
                    remove_containers=False, remove_worktree=True,
                    remove_retired_control_volume=True,
                )
            stop.assert_not_called()

        # Mismatched volume labels must refuse deletion and MUST keep worktree intact for retry.
        docker_calls: list[tuple[str, ...]] = []

        def mismatched_docker(*args: str, allow_failure: bool = False, timeout: int = 120):
            docker_calls.append(args)
            if args[:2] == ("volume", "inspect") and args[2:] == (control_vol,):
                doc = [self._canonical_control_volume_doc(
                    control_vol,
                    compose_project,
                    Labels={
                        "com.fullmag.compose.project": "fullmag-worktree-other",
                        "com.fullmag.toolchain.control.project": "fullmag-worktree-other",
                        "com.fullmag.toolchain.control.schema": "fullmag.docker-toolchain-control.v1",
                        "com.fullmag.toolchain.control.mount": "/opt/fullmag/control",
                    },
                )]
                return subprocess.CompletedProcess(["docker", *args], 0, json.dumps(doc), "")
            return subprocess.CompletedProcess(["docker", *args], 0, "", "")

        with patch.object(lifecycle, "_docker", side_effect=mismatched_docker), \
                patch("docker_result_archive.stop_workspace_archive"), \
                patch("docker_worktree_finish.finish", return_value=valid_retirement):
            with self.assertRaisesRegex(lifecycle.LifecycleError, "ownership|labels|project"):
                lifecycle.close_worktree(
                    wt, "valid-slot-guard", "fullmagvalid", "guard",
                    remove_containers=True, remove_worktree=True, allow_unmerged=True,
                    remove_retired_control_volume=True,
                )
        self.assertFalse(any(call[:2] == ("volume", "rm") for call in docker_calls))
        self.assertTrue(wt.exists(), "Worktree must stay intact when control volume removal fails")

        # Missing schema/mount labels or unsafe Mountpoint must fail closed.
        for bad_name, bad_doc in (
            ("missing-schema", self._canonical_control_volume_doc(
                control_vol, compose_project,
                Labels={
                    "com.fullmag.compose.project": compose_project,
                    "com.fullmag.toolchain.control.project": compose_project,
                    "com.fullmag.toolchain.control.mount": "/opt/fullmag/control",
                },
            )),
            ("unsafe-mountpoint", self._canonical_control_volume_doc(
                control_vol, compose_project, Mountpoint="/mnt/c/escape"
            )),
        ):
            bad_calls: list[tuple[str, ...]] = []

            def bad_doc_docker(*args: str, allow_failure: bool = False, timeout: int = 120, _doc=bad_doc):
                bad_calls.append(args)
                if args[:2] == ("volume", "inspect") and args[2:] == (control_vol,):
                    return subprocess.CompletedProcess(["docker", *args], 0, json.dumps([_doc]), "")
                return subprocess.CompletedProcess(["docker", *args], 0, "", "")

            with self.subTest(bad_name):
                with patch.object(lifecycle, "_docker", side_effect=bad_doc_docker), \
                        patch("docker_result_archive.stop_workspace_archive"), \
                        patch("docker_worktree_finish.finish", return_value=valid_retirement):
                    with self.assertRaises(lifecycle.LifecycleError):
                        lifecycle.close_worktree(
                            wt, "valid-slot-guard", "fullmagvalid", "guard",
                            remove_containers=True, remove_worktree=True, allow_unmerged=True,
                            remove_retired_control_volume=True,
                        )
                self.assertFalse(any(call[:2] == ("volume", "rm") for call in bad_calls))
                self.assertTrue(wt.exists())

        # no-docker-state contradiction: if control volume unexpectedly exists without a retirement receipt, fail closed.
        no_state_calls: list[tuple[str, ...]] = []

        def unexpected_existing_docker(*args: str, allow_failure: bool = False, timeout: int = 120):
            no_state_calls.append(args)
            if args[:2] == ("volume", "inspect") and args[2:] == (control_vol,):
                return subprocess.CompletedProcess(
                    ["docker", *args], 0, json.dumps([self._canonical_control_volume_doc(control_vol, compose_project)]), ""
                )
            return subprocess.CompletedProcess(["docker", *args], 0, "", "")

        with patch.object(lifecycle, "_docker", side_effect=unexpected_existing_docker), \
                patch("docker_result_archive.stop_workspace_archive"), \
                patch("docker_worktree_finish.finish", return_value={
                    "state": "succeeded",
                    "mode": "no-docker-state",
                    "compose_project": compose_project,
                    "receipt": None,
                }):
            with self.assertRaisesRegex(lifecycle.LifecycleError, "no-docker-state|receipt"):
                lifecycle.close_worktree(
                    wt, "valid-slot-guard", "fullmagvalid", "guard",
                    remove_containers=True, remove_worktree=True, allow_unmerged=True,
                    remove_retired_control_volume=True,
                )
        self.assertFalse(any(call[:2] == ("volume", "rm") for call in no_state_calls))
        self.assertTrue(wt.exists())

        # Stopped container mounting control_vol OR Docker inspect error must fail closed (never fail open!).
        for case_name, inspect_result in (
            (
                "stopped-container-mounts-control-vol",
                subprocess.CompletedProcess(
                    ["docker", "inspect", "stopped1"], 0,
                    json.dumps([{"Id": "stopped1", "Mounts": [{"Type": "volume", "Name": control_vol}]}]), "",
                ),
            ),
            (
                "inspect-daemon-error-fails-closed",
                subprocess.CompletedProcess(
                    ["docker", "inspect", "stopped1"], 1, "", "Cannot connect to the Docker daemon\n",
                ),
            ),
        ):
            mount_calls: list[tuple[str, ...]] = []

            def mount_docker(*args: str, allow_failure: bool = False, timeout: int = 120, _res=inspect_result):
                mount_calls.append(args)
                if args[:2] == ("volume", "inspect") and args[2:] == (control_vol,):
                    return subprocess.CompletedProcess(
                        ["docker", *args], 0, json.dumps([self._canonical_control_volume_doc(control_vol, compose_project)]), ""
                    )
                if args == ("ps", "-a", "-q"):
                    return subprocess.CompletedProcess(["docker", *args], 0, "stopped1\n", "")
                if args == ("inspect", "stopped1"):
                    return _res
                return subprocess.CompletedProcess(["docker", *args], 0, "", "")

            with self.subTest(case_name):
                with patch.object(lifecycle, "_docker", side_effect=mount_docker), \
                        patch("docker_result_archive.stop_workspace_archive"), \
                        patch("docker_worktree_finish.finish", return_value=valid_retirement):
                    with self.assertRaises(lifecycle.LifecycleError):
                        lifecycle.close_worktree(
                            wt, "valid-slot-guard", "fullmagvalid", "guard",
                            remove_containers=True, remove_worktree=True, allow_unmerged=True,
                            remove_retired_control_volume=True,
                        )
                self.assertFalse(any(call[:2] == ("volume", "rm") for call in mount_calls))
                self.assertTrue(wt.exists())

        # Absent control volume (no-docker-state) succeeds cleanly without calling volume rm.
        wt_absent = self._add_worktree("valid-slot-absent")
        wt_absent_layout = storage.resolve_layout(wt_absent)
        storage.register(wt_absent_layout, "valid-slot-absent", "fullmagvalid", "absent")
        absent_project = f"fullmag-worktree-{wt_absent_layout['worktree_id']}"
        absent_calls: list[tuple[str, ...]] = []

        def absent_docker(*args: str, allow_failure: bool = False, timeout: int = 120):
            absent_calls.append(args)
            if args[:2] == ("volume", "inspect"):
                return subprocess.CompletedProcess(["docker", *args], 1, "", "Error: No such volume")
            return subprocess.CompletedProcess(["docker", *args], 0, "", "")

        with patch.object(lifecycle, "_docker", side_effect=absent_docker), \
                patch("docker_result_archive.stop_workspace_archive"), \
                patch("docker_worktree_finish.finish", return_value={
                    "state": "succeeded",
                    "mode": "no-docker-state",
                    "compose_project": absent_project,
                    "receipt": None,
                }):
            res = lifecycle.close_worktree(
                wt_absent, "valid-slot-absent", "fullmagvalid", "absent",
                remove_containers=True, remove_worktree=True, allow_unmerged=True,
                remove_retired_control_volume=True,
            )
        self.assertFalse(res["retired_control_volume_removed"])
        self.assertIsNone(res["removed_control_volume"])
        self.assertFalse(wt_absent.exists())
        self.assertFalse(any(call[:2] == ("volume", "rm") for call in absent_calls))


if __name__ == "__main__":
    unittest.main()
