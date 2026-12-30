"""Interpreted host admission and Docker command regressions; no builds."""
import hashlib
import os
from pathlib import Path
import subprocess
import tempfile
from types import SimpleNamespace
import unittest
from unittest import mock

import docker_dev_host as host
import docker_build_control as control
import bootstrap_docker_toolchain as bootstrap


class DockerDevHostTests(unittest.TestCase):
    def setUp(self):
        isolated = mock.patch.object(host, "container_settings", return_value={"FULLMAG_CONTAINER_ENGINE": "docker"})
        isolated.start()
        self.addCleanup(isolated.stop)

    def test_linux_keeps_configured_docker_endpoint(self):
        with mock.patch.object(host, "os", SimpleNamespace(name="posix")), \
                mock.patch.object(host.sys, "platform", "linux"):
            self.assertEqual(host.docker_argv("info"), ["docker", "info"])

    def test_windows_keeps_desktop_linux_context(self):
        with mock.patch.object(host, "os", SimpleNamespace(name="nt")):
            self.assertEqual(host.docker_argv("info"),
                             ["docker", "--context", "desktop-linux", "info"])

    def test_unsupported_host_is_rejected(self):
        with mock.patch.object(host, "os", SimpleNamespace(name="posix")), \
                mock.patch.object(host.sys, "platform", "darwin"):
            with self.assertRaisesRegex(ValueError, "Windows and Linux"):
                host.require_host()

    def test_linux_local_filesystems_are_admitted(self):
        for filesystem in ("ext4", "xfs", "btrfs"):
            with self.subTest(filesystem=filesystem), \
                    mock.patch.object(host.storage, "filesystem_type", return_value=filesystem):
                self.assertEqual(host.validate_host_path(Path("/home/fullmag")),
                                 Path("/home/fullmag"))

    def test_linux_remote_windows_and_unknown_filesystems_are_rejected(self):
        for filesystem in ("cifs", "nfs", "9p", "drvfs", "tmpfs", "overlay", ""):
            with self.subTest(filesystem=filesystem), \
                    mock.patch.object(host.storage, "filesystem_type", return_value=filesystem):
                with self.assertRaisesRegex(ValueError, "local ext4"):
                    host.validate_host_path(Path("/home/fullmag"))

    def test_ephemeral_paths_are_rejected_even_on_ext4(self):
        with mock.patch.object(host.storage, "filesystem_type", return_value="ext4"):
            for root in ("/tmp/test", "/var/tmp/test", "/run/test", "/dev/test", "/proc/test", "/sys/test"):
                with self.subTest(root=root), self.assertRaisesRegex(ValueError, "durable"):
                    host.validate_host_path(Path(root))

    def test_symlink_cannot_disappear_during_path_resolution(self):
        with tempfile.TemporaryDirectory() as directory:
            link = Path(directory) / "link"
            link.symlink_to(Path.cwd(), target_is_directory=True)
            with self.assertRaisesRegex(ValueError, "symlink"):
                host.validate_host_path(link / "scripts")

    def test_linux_bind_rejects_nonlocal_mount_nested_under_ext4(self):
        records = (
            "1 0 8:1 / / rw - ext4 /dev/sda rw\n"
            "2 1 0:42 / /home/fullmag/apps/Windows\\040data rw - 9p E:\\134 rw\n"
        )
        with mock.patch.object(host.Path, "read_text", return_value=records):
            with self.assertRaisesRegex(ValueError, r"9p.*Windows data"):
                host.validate_linux_mounts({Path("/home/fullmag"): "source checkout"})

    def test_linux_bind_allows_native_submount_and_ignores_siblings(self):
        records = (
            "1 0 8:1 / / rw - ext4 /dev/sda rw\n"
            "2 1 8:2 / /home/fullmag/data rw - ext4 /dev/sdb rw\n"
            "3 1 0:42 / /home/fullmag-old/windows rw - drvfs H:\\134 rw\n"
            "4 1 0:43 / /home/fullmag/.codex rw - tmpfs none rw\n"
        )
        with mock.patch.object(host.Path, "read_text", return_value=records):
            host.validate_linux_mounts({Path("/home/fullmag"): "source checkout"})

    def test_linux_compose_bind_rejects_windows_filesystem_above_source(self):
        records = (
            "1 0 8:1 / / rw - ext4 /dev/sda rw\n"
            "2 1 0:42 / /mnt/e rw - 9p E:\\134 rw\n"
        )
        document = {"services": {"frontend": {"volumes": [
            {"type": "bind", "source": "/mnt/e/project/src", "target": "/workspace/src"},
            {"type": "volume", "source": "cache", "target": "/cache"},
        ]}}}
        with mock.patch.object(host.Path, "read_text", return_value=records):
            with self.assertRaisesRegex(ValueError, r"frontend.*/workspace/src.*9p.*\/mnt/e"):
                host.validate_compose_binds(document)

    def test_native_windows_does_not_read_linux_mount_table(self):
        with mock.patch.object(host, "os", SimpleNamespace(name="nt")), \
                mock.patch.object(host.Path, "read_text", side_effect=AssertionError("Linux mount table read")):
            host.validate_compose_binds({})

    def test_linux_storage_description_is_not_windows_attestation(self):
        with mock.patch.object(host.storage, "filesystem_type", return_value="ext4"):
            description = host.local_volume(Path(__file__).resolve().parent)
        self.assertEqual(description["host_platform"], "linux")
        self.assertNotIn("host_volume_serial", description)
        self.assertNotIn("host_drive_type", description)

    def test_control_and_bootstrap_commands_use_host_adapter(self):
        with mock.patch.object(control, "bounded_capture", return_value=subprocess.CompletedProcess([], 0, b"", b"")) as capture:
            control.docker_capture("info")
            self.assertEqual(capture.call_args.args[0], host.docker_argv("info"))
        with mock.patch.object(bootstrap, "bounded_command", return_value="") as command:
            bootstrap.docker("info")
            self.assertEqual(command.call_args.args[0], host.docker_argv("info"))

    def test_control_helpers_use_host_adapter_and_keep_project(self):
        with mock.patch("docker_control_namespace.resolve_namespace") as namespace:
            instance = control.BuildControl({"project_name": "fullmag-master", "worktree_id": "main",
                                             "project_id": "fullmag", "checkout_kind": "main"}, "sha256:" + "a" * 64)
            namespace.assert_called_once_with(instance)
        args = instance.helper_args("true")
        self.assertEqual(args[:len(host.docker_argv("run"))], host.docker_argv("run"))
        self.assertIn("com.docker.compose.project=fullmag-master", args)

    def test_linux_toolchain_reaches_compose_validation(self):
        repo = Path(__file__).resolve().parents[1]
        with mock.patch.object(host.storage,
                               "resolve_layout", return_value={}), \
                mock.patch("docker_compose_identity.compose_project_identity", return_value={"project_name": "fullmag-master"}), \
                mock.patch.object(control, "local_volume"), \
                mock.patch.object(control, "toolchain_configuration", side_effect=RuntimeError("compose reached")), \
                mock.patch.object(host.storage, "filesystem_type", return_value="ext4"):
            with self.assertRaisesRegex(RuntimeError, "compose reached"):
                control.build_volume_toolchain(repo)

    def test_daily_cli_and_toolchain_resolve_defaults_on_linux(self):
        import docker_dev
        selected = SimpleNamespace(source_root=Path("/home/fullmag"), port=3197)
        with mock.patch("docker_dev_defaults.resolve_defaults", return_value=selected) as defaults, \
                mock.patch.object(docker_dev, "_require_native_windows", side_effect=AssertionError("legacy Windows gate")), \
                mock.patch.object(docker_dev, "up") as start:
            self.assertEqual(docker_dev.main(["up"]), 0)
            self.assertEqual(start.call_args.args[0].source_root, selected.source_root)
            self.assertEqual(start.call_args.args[0].port, selected.port)
            defaults.assert_called_once()
        with mock.patch("docker_dev_defaults.resolve_defaults", return_value=selected) as defaults, \
                mock.patch.object(docker_dev, "_require_native_windows", side_effect=AssertionError("legacy Windows gate")), \
                mock.patch.object(bootstrap, "build") as build:
            self.assertEqual(bootstrap.main(["--direct-development"]), 0)
            build.assert_called_once_with(selected.source_root, direct_development=True)
            defaults.assert_called_once()

    def test_recreate_cli_retains_opaque_recovery_authorization(self):
        import docker_dev
        authorization = "/control/recovery/token.json"
        args = docker_dev._parser().parse_args([
            "recreate-volume", "--attempt", "a" * 32, "--config-sha256", "b" * 64,
            "--source-root", "/home/fullmag", "--port", "3197",
            "--recovery-authorization", authorization])
        self.assertEqual(args.recovery_authorization, authorization)

    def test_linux_bind_rejects_stale_wsl_docker_desktop_cache_on_shadowed_device(self):
        user_data = "/mnt/fullmag-test-data/sp4-user-storage/data/user-data/fullmag-master"
        alias_hash = hashlib.sha256(user_data.encode()).hexdigest()
        records = (
            "1 0 8:96 / / rw - ext4 /dev/sdg rw\n"
            f"5039 1 8:96 {user_data} /mnt/wsl/docker-desktop-bind-mounts/Ubuntu2/{alias_hash} rw - ext4 /dev/sdg rw\n"
            "801 1 8:112 / /mnt/fullmag-test-data rw - ext4 /dev/sdh rw\n"
        )
        with mock.patch.dict(os.environ, {"WSL_DISTRO_NAME": "Ubuntu2"}), \
                mock.patch.object(host.Path, "read_text", return_value=records):
            with self.assertRaisesRegex(
                ValueError,
                r"stale Docker Desktop WSL bind-mount cache.*8:96.*expected 8:112",
            ):
                host.validate_linux_mounts({Path(user_data): "DEV backend bind /user-data"})

    def test_linux_bind_allows_matching_wsl_docker_desktop_cache_and_ignores_other_distro(self):
        user_data = "/mnt/fullmag-test-data/sp4-user-storage/data/user-data/fullmag-master"
        alias_hash = hashlib.sha256(user_data.encode()).hexdigest()
        records = (
            "1 0 8:96 / / rw - ext4 /dev/sdg rw\n"
            f"5039 1 8:96 {user_data} /mnt/wsl/docker-desktop-bind-mounts/OtherDistro/{alias_hash} rw - ext4 /dev/sdg rw\n"
            "801 1 8:112 / /mnt/fullmag-test-data rw - ext4 /dev/sdh rw\n"
            f"1232 1 8:112 /sp4-user-storage/data/user-data/fullmag-master /mnt/wsl/docker-desktop-bind-mounts/Ubuntu2/{alias_hash} rw - ext4 /dev/sdh rw\n"
        )
        with mock.patch.dict(os.environ, {"WSL_DISTRO_NAME": "Ubuntu2"}), \
                mock.patch.object(host.Path, "read_text", return_value=records):
            host.validate_linux_mounts({Path(user_data): "DEV backend bind /user-data"})

    def test_linux_bind_rejects_stale_wsl_cache_with_different_inode_on_same_device(self):
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory) / "user-data"
            root.mkdir()
            alias_hash = hashlib.sha256(str(root).encode()).hexdigest()
            alias_path = Path("/mnt/wsl/docker-desktop-bind-mounts/Ubuntu2") / alias_hash
            records = (
                "1 0 8:96 / / rw - ext4 /dev/sdg rw\n"
                f"5039 1 8:96 {root} {alias_path} rw - ext4 /dev/sdg rw\n"
            )
            fake_root_stat = SimpleNamespace(st_mode=0o40755, st_dev=2144, st_ino=1001)
            fake_alias_stat = SimpleNamespace(st_mode=0o40755, st_dev=2144, st_ino=9999)

            def fake_lstat(path):
                if Path(path) == alias_path:
                    return fake_alias_stat
                return fake_root_stat

            with mock.patch.dict(os.environ, {"WSL_DISTRO_NAME": "Ubuntu2"}), \
                    mock.patch.object(host.Path, "read_text", return_value=records), \
                    mock.patch.object(host.os, "lstat", side_effect=fake_lstat):
                with self.assertRaisesRegex(ValueError, r"stale Docker Desktop WSL bind-mount cache.*inode"):
                    host.validate_linux_mounts({root: "workspace user-data root"})

    def test_validate_daemon_bind_aliases_checks_host_and_alias_inodes(self):
        with tempfile.TemporaryDirectory() as directory:
            base = Path(directory)
            host_dir = base / "user-data"
            stale_dir = base / "stale"
            host_dir.mkdir()
            stale_dir.mkdir()
            alias_hash = hashlib.sha256(str(host_dir).encode()).hexdigest()
            distro_dir = base / "bind-mounts" / "Ubuntu2"
            distro_dir.mkdir(parents=True)
            stale_alias = distro_dir / alias_hash
            stale_alias.mkdir()
            daemon_source = f"/run/desktop/mnt/host/wsl/docker-desktop-bind-mounts/Ubuntu2/{alias_hash}"
            volumes = [{"type": "bind", "source": str(host_dir), "target": "/user-data"}]
            daemon_binds = {"/user-data": daemon_source}

            with self.assertRaisesRegex(ValueError, r"stale Docker Desktop WSL bind alias"):
                host.validate_daemon_bind_aliases(
                    "backend", volumes, daemon_binds, local_alias_root=base / "bind-mounts"
                )

            host_file = host_dir / "marker"
            host_file.write_text("ok", encoding="utf-8")
            matching_hash = "b" * 64
            matching_alias = distro_dir / matching_hash
            os.link(host_file, matching_alias)
            matching_daemon = f"/run/desktop/mnt/host/wsl/docker-desktop-bind-mounts/Ubuntu2/{matching_hash}"
            host.validate_daemon_bind_aliases(
                "backend",
                [{"type": "bind", "source": str(host_file), "target": "/run/marker"}],
                {"/run/marker": matching_daemon},
                local_alias_root=base / "bind-mounts",
            )


if __name__ == "__main__":
    unittest.main()
