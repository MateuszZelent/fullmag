"""Contract tests for scripts/worktree_lifecycle.py (close, gc, trim-cache)."""

from __future__ import annotations

import os
from pathlib import Path
import subprocess
import sys
import tempfile
import unittest
from unittest.mock import patch

SCRIPT_DIR = Path(__file__).resolve().parent
if str(SCRIPT_DIR) not in sys.path:
    sys.path.insert(0, str(SCRIPT_DIR))

import fullmag_storage as storage
import worktree_lifecycle as lifecycle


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
                    f"cid-run\trunning\t{compose_project}-backend-1\n"
                    f"cid-exit\texited\t{compose_project}-frontend-1\n",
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

    def test_gc_protects_running_dirty_unmerged_and_user_data_while_reclaiming_merged_and_orphans(self):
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
                    f"fullmag-build-control-{merged_proj}-1111\n"
                    f"fullmag-build-control-{running_proj}-2222\n"
                    f"fullmag-build-control-{orphan_proj}-3333\n",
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
            f"fullmag-build-control-{merged_proj}-1111",
            f"fullmag-build-control-{orphan_proj}-3333",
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


if __name__ == "__main__":
    unittest.main()
