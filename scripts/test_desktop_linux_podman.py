"""Contract tests for the Podman Linux Tauri desktop build, test, and GUI diagnostic scripts.

Uses Python standard library `unittest` only (no pytest dependency) so it runs
cleanly on bare WSL/Linux hosts.
"""
from __future__ import annotations

import http.server
import json
import os
from pathlib import Path
import re
import shutil
import socket
import stat
import subprocess
import tempfile
import threading
import unittest


ROOT = Path(__file__).resolve().parents[1]
SCRIPTS_DIR = ROOT / "scripts"
DOCKERFILE = ROOT / "docker/linux-desktop/Dockerfile"
JUSTFILE = ROOT / "justfile"
PACKAGE_JSON = ROOT / "package.json"
RUST_TOOLCHAIN = ROOT / "rust-toolchain.toml"

PODMAN_SCRIPTS = (
    SCRIPTS_DIR / "podman_desktop_common.sh",
    SCRIPTS_DIR / "build_desktop_linux_podman.sh",
    SCRIPTS_DIR / "test_desktop_linux_podman.sh",
    SCRIPTS_DIR / "build_installer_linux_podman.sh",
    SCRIPTS_DIR / "run_desktop_linux_podman.sh",
)

ENTRYPOINT_SCRIPTS = (
    SCRIPTS_DIR / "build_desktop_linux_podman.sh",
    SCRIPTS_DIR / "test_desktop_linux_podman.sh",
    SCRIPTS_DIR / "build_installer_linux_podman.sh",
    SCRIPTS_DIR / "run_desktop_linux_podman.sh",
)


def _create_podman_only_bin_dir(parent: Path, *, podman_exit: int = 0) -> tuple[Path, Path]:
    """Create a temp bin dir with a fake `podman` and a failing `docker` trap."""
    bin_dir = parent / "bin"
    bin_dir.mkdir(parents=True, exist_ok=True)
    log_file = parent / "podman.log"

    podman_shim = bin_dir / "podman"
    podman_shim.write_text(
        "#!/usr/bin/env bash\n"
        f"printf '%s\\n' \"$*\" >> {str(log_file)!r}\n"
        f"exit {podman_exit}\n",
        encoding="utf-8",
    )
    podman_shim.chmod(0o755)

    docker_trap = bin_dir / "docker"
    docker_trap.write_text(
        "#!/usr/bin/env bash\n"
        "echo 'FORBIDDEN: docker CLI must never be invoked by Podman desktop scripts' >&2\n"
        "exit 99\n",
        encoding="utf-8",
    )
    docker_trap.chmod(0o755)

    return bin_dir, log_file


def _clean_env(bin_dir: Path, **overrides: str) -> dict[str, str]:
    env = {
        k: v
        for k, v in os.environ.items()
        if not k.startswith(
            (
                "FULLMAG_PODMAN",
                "FULLMAG_LINUX_DESKTOP",
                "FULLMAG_FRONTEND_PORT",
                "FULLMAG_API_BASE",
                "FULLMAG_LAUNCH_INTENT",
                "FULLMAG_SOURCE_",
                "DOCKER_",
                "CONTAINER_HOST",
            )
        )
    }
    env["PATH"] = f"{bin_dir}:{env.get('PATH', '/usr/bin:/bin')}"
    env.update(overrides)
    return env


def _create_fake_source_repo(parent: Path) -> Path:
    """Create a minimal fake checkout so symlink containment tests never touch ROOT."""
    repo = parent / "fake-repo"
    (repo / "apps/desktop/src-tauri").mkdir(parents=True)
    (repo / "docker/linux-desktop").mkdir(parents=True)
    (repo / "Cargo.toml").write_text("[workspace]\n", encoding="utf-8")
    (repo / "apps/desktop/src-tauri/Cargo.toml").write_text("[package]\nname='fullmag-desktop'\n", encoding="utf-8")
    (repo / "docker/linux-desktop/Dockerfile").write_text("FROM ubuntu:24.04 AS builder\n", encoding="utf-8")
    return repo


class PodmanDesktopScriptsTests(unittest.TestCase):
    def setUp(self):
        tmp = tempfile.TemporaryDirectory(prefix="fm-podman-desktop-test-")
        self.addCleanup(tmp.cleanup)
        self.tmp = Path(tmp.name)
        self.bin_dir, self.podman_log = _create_podman_only_bin_dir(self.tmp)

    def test_scripts_exist_are_executable_and_pass_bash_syntax_check(self):
        for script in (*PODMAN_SCRIPTS, SCRIPTS_DIR / "just_storage_shell.sh"):
            with self.subTest(script=script.name):
                self.assertTrue(script.is_file(), f"Missing script: {script}")
                if script in PODMAN_SCRIPTS:
                    mode = script.stat().st_mode
                    self.assertTrue(
                        bool(mode & stat.S_IXUSR),
                        f"Script must be executable (chmod +x): {script}",
                    )
                result = subprocess.run(
                    ["bash", "-n", str(script)],
                    capture_output=True,
                    text=True,
                )
                self.assertEqual(result.returncode, 0, result.stderr)

    def _invoke(self, script, *args, **env):
        return subprocess.run(
            [str(script), *map(str, args)], capture_output=True, text=True,
            env=_clean_env(self.bin_dir, FULLMAG_PODMAN_MODE="local", **env),
        )

    def test_output_must_be_disjoint_and_publish_into_a_fresh_directory(self):
        repo = _create_fake_source_repo(self.tmp)
        out = self.tmp / "existing data"
        out.mkdir()
        (out / "web").symlink_to(repo)
        for script in ENTRYPOINT_SCRIPTS:
            extra = ["--gui-diag"] if script == ENTRYPOINT_SCRIPTS[1] else []
            args = ["--source-root", repo, *extra, "--output-dir"]
            for bad in (self.tmp, "/", str(out) + ":rw"):
                result = self._invoke(script, *args, bad, "--dry-run")
                self.assertNotEqual(result.returncode, 0, bad)
            self.assertFalse(self.podman_log.exists())
            result = self._invoke(script, *args, out, "--dry-run")
            self.assertEqual(result.returncode, 0, result.stderr)
            self.assertNotIn(f"{out}:/out:rw", result.stdout.replace("\\ ", " "))
            self.assertEqual(list(out.iterdir()), [out / "web"])
        reserve = 'source "$1"; podman_desktop_resolve_output_dir "$2" "$3" "" 0'
        reserved = []
        for _ in range(2):
            proc = subprocess.run(
                ["bash", "-ec", reserve, "reserve", PODMAN_SCRIPTS[0], out, repo],
                capture_output=True, text=True, check=True,
            )
            target = Path(proc.stdout.strip())
            self.assertEqual(target.parent, out)
            self.assertEqual(list(target.iterdir()), [])
            self.assertNotIn(target, reserved)
            reserved.append(target)
        self.assertTrue((out / "web").is_symlink())

    def test_target_identity_lock_image_inputs_and_volume_ownership(self):
        repo = _create_fake_source_repo(self.tmp)
        other = _create_fake_source_repo(self.tmp / "other")
        script = ENTRYPOINT_SCRIPTS[0]

        def plan(source):
            result = self._invoke(script, "--source-root", source, "--dry-run")
            self.assertEqual(result.returncode, 0, result.stderr)
            self.assertIn("flock -n", result.stdout)
            target = re.search(r"(\S+):/opt/fullmag-podman/cargo-target:rw", result.stdout)
            image = re.search(r"image=(\S+)", result.stdout)
            return target[1], image[1]

        first = plan(repo)
        second = plan(other)
        self.assertNotEqual(first[0], second[0])
        self.assertEqual(first[1], second[1])
        (repo / "docker/linux-desktop/Dockerfile").write_text("FROM scratch\n")
        self.assertNotEqual(first[1], plan(repo)[1])
        args = ["--source-root", repo, "--output-dir", self.tmp / "out"]
        result = self._invoke(script, *args, FULLMAG_PODMAN_DESKTOP_TARGET_VOLUME="fullmag-shared-cargo")
        self.assertNotEqual(result.returncode, 0)
        self.assertFalse(self.podman_log.exists())
        # The stand-in reports a volume exists but returns no ownership label.
        result = self._invoke(script, *args)
        self.assertNotEqual(result.returncode, 0)
        self.assertIn("ownership", result.stderr)
        self.assertNotIn("run --rm", self.podman_log.read_text())

    def test_desktop_export_lock_covers_the_entire_container_script(self):
        import fcntl

        snippet = subprocess.check_output(
            ["bash", "-ec", 'source "$1"; podman_desktop_shadow_workspace_snippet',
             "snippet", PODMAN_SCRIPTS[0]], text=True,
        )
        guard, separator, _ = snippet.partition("rm -rf /workspace/fullmag")
        self.assertTrue(separator)
        fd = os.open(self.tmp, os.O_RDONLY)
        self.addCleanup(os.close, fd)
        command = ["bash", "-c", guard + 'echo "acquired"']
        env = _clean_env(self.bin_dir, CARGO_TARGET_DIR=str(self.tmp))
        fcntl.flock(fd, fcntl.LOCK_EX)
        blocked = subprocess.run(command, env=env, text=True, capture_output=True)
        self.assertNotEqual(blocked.returncode, 0)
        self.assertIn("owns this target", blocked.stderr)
        fcntl.flock(fd, fcntl.LOCK_UN)
        self.assertEqual(subprocess.check_output(command, env=env, text=True).strip(), "acquired")

    def test_just_does_not_allow_a_second_source_root(self):
        if not shutil.which("just"):
            self.skipTest("just is not installed")
        fake = _create_fake_source_repo(self.tmp)
        result = subprocess.run(
            ["just", "-f", JUSTFILE, "-d", ROOT, "build-desktop-linux-podman",
             "--source-root", fake, "--dry-run"],
            capture_output=True, text=True, env=_clean_env(self.bin_dir, FULLMAG_PODMAN_MODE="local"),
        )
        self.assertNotEqual(result.returncode, 0)
        self.assertIn("--source-root", result.stderr)
        self.assertFalse(self.podman_log.exists())

    def test_entrypoint_help_flags_exit_zero_and_document_podman_usage(self):
        for script in ENTRYPOINT_SCRIPTS:
            with self.subTest(script=script.name):
                result = subprocess.run(
                    [str(script), "--help"],
                    env=_clean_env(self.bin_dir),
                    capture_output=True,
                    text=True,
                )
                self.assertEqual(result.returncode, 0, result.stderr)
                self.assertIn("Podman", result.stdout)
                self.assertIn("--source-root", result.stdout)
                self.assertIn("--dry-run", result.stdout)

    def test_build_script_dry_run_skip_frontend_enforces_ro_mount_and_external_target(self):
        out_dir = self.tmp / "out-build"
        result = subprocess.run(
            [
                str(SCRIPTS_DIR / "build_desktop_linux_podman.sh"),
                "--source-root",
                str(ROOT),
                "--profile",
                "debug",
                "--skip-frontend",
                "--test",
                "--output-dir",
                str(out_dir),
                "--dry-run",
            ],
            env=_clean_env(self.bin_dir, FULLMAG_PODMAN_MODE="local"),
            capture_output=True,
            text=True,
        )
        self.assertEqual(result.returncode, 0, result.stderr)
        combined = result.stdout + result.stderr
        self.assertIn(str(self.bin_dir / "podman"), combined)
        self.assertNotIn("FORBIDDEN: docker CLI", combined)
        self.assertIn(f"{ROOT.resolve()}:/src-ro:ro", combined)
        self.assertIn("CARGO_TARGET_DIR=/opt/fullmag-podman/cargo-target", combined)
        self.assertIn("fullmag-podman-desktop-target-v2", combined)
        self.assertIn("fullmag-podman-desktop-cargo-v2", combined)
        self.assertNotIn("fullmag-shared-", combined)
        self.assertNotIn(f"{ROOT.resolve()}/target", combined)
        self.assertIn("--target builder", combined)
        self.assertFalse(self.podman_log.exists(), "--dry-run must not execute podman")
        self.assertFalse(out_dir.exists(), "--dry-run must not create output directory")

    def test_build_script_dry_run_full_frontend_includes_pnpm_store_static_export_and_filter(self):
        out_dir = self.tmp / "out-full-fe"
        result = subprocess.run(
            [
                str(SCRIPTS_DIR / "build_desktop_linux_podman.sh"),
                "--source-root",
                str(ROOT),
                "--output-dir",
                str(out_dir),
                "--dry-run",
            ],
            env=_clean_env(self.bin_dir, FULLMAG_PODMAN_MODE="local"),
            capture_output=True,
            text=True,
        )
        self.assertEqual(result.returncode, 0, result.stderr)
        combined = result.stdout + result.stderr
        self.assertIn("fullmag-podman-desktop-pnpm-v2", combined)
        self.assertIn("PNPM_STORE_DIR=/opt/fullmag-podman/pnpm-store", combined)
        self.assertIn("FULLMAG_CONTROL_ROOM_STATIC_EXPORT=1", combined)
        self.assertIn("--filter @fullmag/control-room...", combined)
        self.assertIn("stage_control_room_static_runtime.py", combined)
        self.assertIn(f"{ROOT.resolve()}:/src-ro:ro", combined)
        self.assertFalse(self.podman_log.exists())

    def test_test_script_dry_run_supports_gui_diag_dmabuf_init_and_explicit_screenshots(self):
        out_dir = self.tmp / "out-diag"
        # Without --screenshots, FM_DIAG_SCREENSHOTS must remain 0 even with --output-dir.
        no_shots = subprocess.run(
            [
                str(SCRIPTS_DIR / "test_desktop_linux_podman.sh"),
                "--source-root",
                str(ROOT),
                "--gui-diag",
                "http://127.0.0.1:3297/workspace/",
                "--disable-dmabuf",
                "--software-gl",
                "--output-dir",
                str(out_dir),
                "--dry-run",
            ],
            env=_clean_env(self.bin_dir, FULLMAG_PODMAN_MODE="local"),
            capture_output=True,
            text=True,
        )
        self.assertEqual(no_shots.returncode, 0, no_shots.stderr)
        self.assertIn("--target gui-diag", no_shots.stdout)
        self.assertIn("--network host", no_shots.stdout)
        self.assertIn("--init", no_shots.stdout)
        self.assertIn("FM_DIAG_UI_URL=http://127.0.0.1:3297/workspace/", no_shots.stdout)
        self.assertIn("FM_DIAG_DISABLE_DMABUF=1", no_shots.stdout)
        self.assertIn("FM_DIAG_SOFTWARE_GL=1", no_shots.stdout)
        self.assertIn("FM_DIAG_SCREENSHOTS=0", no_shots.stdout)

        with_shots = subprocess.run(
            [
                str(SCRIPTS_DIR / "test_desktop_linux_podman.sh"),
                "--source-root",
                str(ROOT),
                "--gui-diag",
                "--ui-url",
                "http://127.0.0.1:3297/workspace/",
                "--screenshots",
                "--output-dir",
                str(out_dir),
                "--dry-run",
            ],
            env=_clean_env(self.bin_dir, FULLMAG_PODMAN_MODE="local"),
            capture_output=True,
            text=True,
        )
        self.assertEqual(with_shots.returncode, 0, with_shots.stderr)
        self.assertIn("FM_DIAG_SCREENSHOTS=1", with_shots.stdout)
        self.assertNotIn("FORBIDDEN: docker CLI", with_shots.stdout + with_shots.stderr)
        self.assertFalse(self.podman_log.exists())

    def test_test_script_rejects_gui_only_flags_without_gui_diag(self):
        for flag_args in (
            ["--output-dir", str(self.tmp / "unused")],
            ["--screenshots"],
            ["--ui-url", "http://127.0.0.1:3297/"],
        ):
            with self.subTest(flag_args=flag_args):
                result = subprocess.run(
                    [
                        str(SCRIPTS_DIR / "test_desktop_linux_podman.sh"),
                        "--source-root",
                        str(ROOT),
                        *flag_args,
                        "--dry-run",
                    ],
                    env=_clean_env(self.bin_dir, FULLMAG_PODMAN_MODE="local"),
                    capture_output=True,
                    text=True,
                )
                self.assertNotEqual(result.returncode, 0)
                self.assertIn("requires --gui-diag", result.stderr)

    def _installer(self):
        payload = self.tmp / "payload"
        for name in ("bin", "share", "web", ".fullmag/local"):
            (payload / name).mkdir(parents=True)
        (payload / "bin/fullmag-ui").write_bytes(b"ui")
        (payload / "share/version.json").write_text('{"external_ui_required": false}')
        (payload / "share/fullmag.desktop").write_text('Exec="__INSTALL_PREFIX__/bin/fullmag-ui"\n')
        (payload / "web/index.html").write_text("page")
        (payload / ".fullmag/local/web").symlink_to("../../web")
        installer = payload / "install.sh"
        shutil.copyfile(SCRIPTS_DIR / "install_podman_desktop.sh", installer)

        def install(prefix):
            return subprocess.run(
                ["bash", installer], cwd=self.tmp, input=f"{prefix}\n",
                capture_output=True, text=True, env=_clean_env(self.bin_dir, HOME=str(self.tmp)),
            )
        return install

    def test_installer_refuses_existing_prefix_and_preserves_user_files(self):
        install = self._installer()
        data = self.tmp / "data"
        data.mkdir()
        (data / "notes").write_text("mine")
        link = self.tmp / "link"
        link.symlink_to(data)
        for prefix in (data, link, Path("relative")):
            result = install(prefix)
            self.assertNotEqual(result.returncode, 0)
        self.assertEqual(list(data.iterdir()), [data / "notes"])
        target = self.tmp / "local apps" / "Fullmag"
        result = install(target)
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertIn(f'"{target}/bin/fullmag-ui"', (target / "share/fullmag.desktop").read_text())
        self.assertEqual((target / ".fullmag/local/web/index.html").read_text(), "page")
        self.assertNotEqual(install(target).returncode, 0)
        (target / ".fullmag/user.session").write_text("session")
        (target / "web/index.html").write_text("customized")
        (target / "bin").rename(data / "copy")
        (target / "bin").symlink_to(data / "copy")
        subprocess.run(["bash", target / "uninstall.sh"], cwd=self.tmp, check=True, capture_output=True)
        self.assertEqual((target / "web/index.html").read_text(), "customized")
        self.assertEqual((target / ".fullmag/user.session").read_text(), "session")
        self.assertEqual((data / "copy/fullmag-ui").read_bytes(), b"ui")
        self.assertTrue((target / "bin").is_symlink())
        self.assertFalse((target / "share/version.json").exists())
        self.assertFalse((target / ".fullmag/local/web").is_symlink())

    def test_uninstaller_removes_only_a_matching_installation(self):
        install = self._installer()
        prefix = self.tmp / "clean"
        self.assertEqual(install(prefix).returncode, 0)
        other = self.tmp / "copy"
        shutil.copytree(prefix, other, symlinks=True)
        result = subprocess.run(["bash", other / "uninstall.sh"], capture_output=True)
        self.assertNotEqual(result.returncode, 0)
        self.assertTrue((other / "bin/fullmag-ui").exists())
        subprocess.run(["bash", prefix / "uninstall.sh"], check=True, capture_output=True)
        self.assertFalse(prefix.exists())

    def test_installable_bundle_stages_cpu_runtime_and_marks_diagnostic_variants(self):
        script = ENTRYPOINT_SCRIPTS[2]
        for extra in ([], ["--ui-only"], ["--skip-frontend"], ["--skip-frontend", "--ui-only"]):
            result = self._invoke(script, "--dry-run", *extra)
            self.assertEqual(result.returncode, 0, result.stderr)
            self.assertIn("install_podman_desktop.sh", result.stdout)
            self.assertIn("stage_release_runtime.py", result.stdout)
            self.assertIn("--packs-only", result.stdout)
            self.assertIn(f"external_ui_required={int(bool(extra))}", result.stdout)
            self.assertNotIn('rm -rf "', result.stdout.split("install_podman_desktop.sh")[-1])

    def test_only_the_local_reference_pack_is_staged_with_the_cli(self):
        bundle = self.tmp / "bundle"
        (bundle / "bin").mkdir(parents=True)
        cli = bundle / "bin/fullmag"
        cli.write_text("test binary")
        subprocess.run(
            ["python3", "-B", SCRIPTS_DIR / "ci/stage_release_runtime.py", bundle, "local-abc123", "--packs-only"],
            env=_clean_env(self.bin_dir, DESKTOP_MPI="0"), check=True,
        )
        manifest = bundle / "runtimes/cpu-reference/manifest.json"
        pack = json.loads(manifest.read_text())
        self.assertEqual((manifest.parent / pack["worker"]).resolve(strict=True), cli)
        self.assertEqual([(e["backend"], e["device"]) for e in pack["engines"]], [("fdm", "cpu")])
        self.assertFalse((bundle / "readme.md").exists())
        self.assertFalse((bundle / "examples").exists())

    def test_installer_script_dry_run_builds_three_named_bins_and_excludes_install_sh_from_tarball(self):
        out_dir = self.tmp / "out-installer"
        result = subprocess.run(
            [
                str(SCRIPTS_DIR / "build_installer_linux_podman.sh"),
                "--source-root",
                str(ROOT),
                "--output-dir",
                str(out_dir),
                "--dry-run",
            ],
            env=_clean_env(self.bin_dir, FULLMAG_PODMAN_MODE="local"),
            capture_output=True,
            text=True,
        )
        self.assertEqual(result.returncode, 0, result.stderr)
        combined = result.stdout + result.stderr
        self.assertIn(str(self.bin_dir / "podman"), combined)
        self.assertIn("--target builder", combined)
        self.assertIn(f"{ROOT.resolve()}:/src-ro:ro", combined)
        self.assertIn("CARGO_TARGET_DIR=/opt/fullmag-podman/cargo-target", combined)
        self.assertIn("fullmag-podman-desktop-pnpm-v2", combined)
        self.assertIn("--bin fullmag --bin fullmag-api --bin fullmag-ui", combined)
        self.assertIn("--filter @fullmag/control-room...", combined)
        self.assertIn("--exclude=", combined)
        self.assertIn("install.sh", combined)
        self.assertIn(f"{out_dir.resolve()}/run.XXXXXXXX:/out:rw", combined)
        self.assertNotIn("fullmag-shared-", combined)
        self.assertNotIn(f"{ROOT.resolve()}/target", combined)
        self.assertFalse(self.podman_log.exists())

    def test_output_dir_inside_repo_is_rejected_including_outbound_and_inbound_symlinks(self):
        fake_repo = _create_fake_source_repo(self.tmp)
        outside_dir = self.tmp / "outside-target"
        outside_dir.mkdir()
        # Outbound symlink `<repo>/target -> /tmp/.../outside-target`
        (fake_repo / "target").symlink_to(outside_dir)
        # Inbound symlink `/tmp/.../link-into-repo -> <repo>`
        inbound_link = self.tmp / "link-into-repo"
        inbound_link.symlink_to(fake_repo)

        bad_outputs = [
            fake_repo,
            fake_repo / "target/release",
            fake_repo / "apps/../target/release",
            inbound_link / "nested-out",
        ]
        for script in ENTRYPOINT_SCRIPTS:
            extra = ["--gui-diag"] if script.name == "test_desktop_linux_podman.sh" else []
            for bad_out in bad_outputs:
                with self.subTest(script=script.name, bad_out=str(bad_out)):
                    result = subprocess.run(
                        [
                            str(script),
                            "--source-root",
                            str(fake_repo),
                            *extra,
                            "--output-dir",
                            str(bad_out),
                            "--dry-run",
                        ],
                        env=_clean_env(self.bin_dir, FULLMAG_PODMAN_MODE="local"),
                        capture_output=True,
                        text=True,
                    )
                    self.assertNotEqual(result.returncode, 0, f"Expected rejection for {bad_out}")
                    self.assertIn("outside the source checkout", result.stderr)

    def test_podman_socket_override_switches_to_remote_url_without_docker(self):
        fake_sock = "/run/user/1000/test-fullmag-podman.sock"
        out_dir = self.tmp / "out-remote"
        result = subprocess.run(
            [
                str(SCRIPTS_DIR / "build_desktop_linux_podman.sh"),
                "--source-root",
                str(ROOT),
                "--skip-frontend",
                "--output-dir",
                str(out_dir),
                "--dry-run",
            ],
            env=_clean_env(self.bin_dir, FULLMAG_PODMAN_SOCKET=fake_sock),
            capture_output=True,
            text=True,
        )
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertIn(f"--remote --url unix://{fake_sock}", result.stdout)
        self.assertNotIn("FORBIDDEN: docker CLI", result.stdout + result.stderr)

    def test_local_mounts_reject_remote_hosts_and_stale_sockets(self):
        script = ENTRYPOINT_SCRIPTS[1]
        for url in ("ssh://some-host/run/podman.sock", f"unix://{self.tmp}/missing.sock"):
            result = self._invoke(script, FULLMAG_PODMAN_URL=url)
            self.assertNotEqual(result.returncode, 0)
            self.assertIn("Unix socket", result.stderr)
        local = self._invoke(script, "--dry-run", CONTAINER_HOST="ssh://wrong-host/")
        self.assertEqual(local.returncode, 0, local.stderr)
        self.assertIn("--remote=false", local.stdout)
        self.assertNotIn("wrong-host", local.stdout)
        self.assertFalse(self.podman_log.exists())

    def test_failed_image_build_does_not_leak_temp_context_directory(self):
        fail_bin, _ = _create_podman_only_bin_dir(self.tmp / "fail", podman_exit=1)
        scratch_tmp = self.tmp / "ctx-tmp"
        scratch_tmp.mkdir()
        out_dir = self.tmp / "out-fail"
        result = subprocess.run(
            [
                str(SCRIPTS_DIR / "build_desktop_linux_podman.sh"),
                "--source-root",
                str(ROOT),
                "--skip-frontend",
                "--rebuild-image",
                "--output-dir",
                str(out_dir),
            ],
            env=_clean_env(fail_bin, FULLMAG_PODMAN_MODE="local", TMPDIR=str(scratch_tmp)),
            capture_output=True,
            text=True,
        )
        self.assertNotEqual(result.returncode, 0)
        leaked = list(scratch_tmp.glob("fm-podman-ctx.*"))
        self.assertEqual(leaked, [], f"Leaked temp build context dirs: {leaked}")

    def test_gui_diag_window_poll_handles_empty_net_client_list_under_pipefail(self):
        script_text = (SCRIPTS_DIR / "test_desktop_linux_podman.sh").read_text(encoding="utf-8")
        # Ensure we no longer pipe `grep -oE` directly into `while` under pipefail.
        self.assertNotIn("grep -oE '0x[0-9a-f]+' | while", script_text)
        # Execute the exact polling pattern with empty xprop output under `set -euo pipefail`.
        probe = subprocess.run(
            [
                "bash",
                "-c",
                "set -euo pipefail\n"
                "client_list='_NET_CLIENT_LIST:  not found.'\n"
                "win_ids=\"$(printf '%s\\n' \"${client_list}\" | grep -oE '0x[0-9a-f]+' || true)\"\n"
                "WIN_ID=''\n"
                "for wid in ${win_ids}; do WIN_ID=\"${wid}\"; break; done\n"
                "echo \"ok:${WIN_ID}\"\n",
            ],
            capture_output=True,
            text=True,
        )
        self.assertEqual(probe.returncode, 0, probe.stderr)
        self.assertEqual(probe.stdout.strip(), "ok:")

    def test_dockerfile_matches_node_pnpm_rust_toolchain_and_default_stage_is_builder(self):
        dockerfile = DOCKERFILE.read_text(encoding="utf-8")
        pkg = json.loads(PACKAGE_JSON.read_text(encoding="utf-8"))
        toolchain = RUST_TOOLCHAIN.read_text(encoding="utf-8")

        node_match = re.search(r"^ARG NODE_VERSION=([0-9]+\.[0-9]+\.[0-9]+)$", dockerfile, re.M)
        self.assertIsNotNone(node_match, "Dockerfile must pin ARG NODE_VERSION")
        node_version = node_match.group(1)
        self.assertTrue(
            node_version.startswith("24.18."),
            f"Expected Node 24.18.x matching {pkg['engines']['node']}, got {node_version}",
        )
        self.assertIn("sha256sum -c -", dockerfile)

        expected_pnpm = pkg["packageManager"].removeprefix("pnpm@")
        self.assertIn(f"ARG PNPM_VERSION={expected_pnpm}", dockerfile)

        self.assertNotRegex(dockerfile, r"(?m)^\s+nodejs\s+\\$")
        self.assertNotRegex(dockerfile, r"(?m)^\s+npm\s+\\$")

        for component in ("clippy", "rustfmt"):
            self.assertIn(component, toolchain)
            self.assertIn(f"--component {component}", dockerfile)

        from_lines = re.findall(r"(?m)^FROM\s+.+$", dockerfile)
        self.assertGreaterEqual(len(from_lines), 3)
        self.assertEqual(from_lines[0], "FROM ubuntu:24.04 AS builder")
        self.assertEqual(from_lines[1], "FROM builder AS gui-diag")
        # Final default stage must inherit lean `builder`, not `gui-diag`.
        self.assertRegex(from_lines[-1], r"^FROM builder(?:\s+AS\s+\S+)?$")
        for gui_pkg in ("xvfb", "fluxbox", "dbus-x11", "x11-utils", "imagemagick", "python3-xlib", "python3-psutil"):
            self.assertIn(gui_pkg, dockerfile)

    def test_justfile_exposes_podman_desktop_recipes_and_preserves_docker_ones(self):
        justfile = JUSTFILE.read_text(encoding="utf-8")
        for recipe, script in (
            ("build-desktop-linux-podman", "./scripts/build_desktop_linux_podman.sh"),
            ("test-desktop-linux-podman", "./scripts/test_desktop_linux_podman.sh"),
            ("diag-desktop-linux-podman", "./scripts/test_desktop_linux_podman.sh"),
            ("run-desktop-linux-podman", "./scripts/run_desktop_linux_podman.sh"),
            ("build-installer-linux-podman", "./scripts/build_installer_linux_podman.sh"),
        ):
            self.assertRegex(justfile, rf"(?m)^\[positional-arguments\]\n{re.escape(recipe)}\b")
            self.assertIn(script, justfile)
        self.assertIn("build-desktop-linux-docker:", justfile)
        self.assertIn("package-installer-linux-docker:", justfile)

    @unittest.skipUnless(shutil.which("just"), "just is not installed on this runner")
    def test_just_podman_recipes_preserve_flags_spaces_and_never_create_repo_links(self):
        had_target = (ROOT / "target").exists() or (ROOT / "target").is_symlink()
        had_fullmag = (ROOT / ".fullmag").exists() or (ROOT / ".fullmag").is_symlink()
        env = _clean_env(self.bin_dir, FULLMAG_PODMAN_MODE="local")

        # 1. `just diag-desktop-linux-podman --dry-run` must NOT swallow `--dry-run` as `--ui-url`.
        diag_dry = subprocess.run(
            ["just", "-f", str(JUSTFILE), "-d", str(ROOT), "diag-desktop-linux-podman", "--dry-run"],
            env=env,
            capture_output=True,
            text=True,
        )
        self.assertEqual(diag_dry.returncode, 0, diag_dry.stderr)
        self.assertIn("--target gui-diag", diag_dry.stdout)
        self.assertNotIn("FM_DIAG_UI_URL=--dry-run", diag_dry.stdout)

        # 2. `just diag-desktop-linux-podman http://... --screenshots --dry-run` forwards bare URL.
        diag_url = subprocess.run(
            [
                "just",
                "-f",
                str(JUSTFILE),
                "-d",
                str(ROOT),
                "diag-desktop-linux-podman",
                "http://127.0.0.1:3297/workspace/",
                "--screenshots",
                "--dry-run",
            ],
            env=env,
            capture_output=True,
            text=True,
        )
        self.assertEqual(diag_url.returncode, 0, diag_url.stderr)
        self.assertIn("FM_DIAG_UI_URL=http://127.0.0.1:3297/workspace/", diag_url.stdout)
        self.assertIn("FM_DIAG_SCREENSHOTS=1", diag_url.stdout)

        # 3. Arguments with spaces survive intact without word splitting.
        spaced_out = self.tmp / "my output dir"
        spaced_build = subprocess.run(
            [
                "just",
                "-f",
                str(JUSTFILE),
                "-d",
                str(ROOT),
                "build-desktop-linux-podman",
                "--skip-frontend",
                "--output-dir",
                str(spaced_out),
                "--dry-run",
            ],
            env=env,
            capture_output=True,
            text=True,
        )
        self.assertEqual(spaced_build.returncode, 0, spaced_build.stderr)
        self.assertIn(f"output_dir={spaced_out.resolve()}", spaced_build.stdout)

        # 4. `just run-desktop-linux-podman` forwards flags and spaces cleanly without creating repo links.
        spaced_run = subprocess.run(
            [
                "just",
                "-f",
                str(JUSTFILE),
                "-d",
                str(ROOT),
                "run-desktop-linux-podman",
                "--standalone",
                "--detach",
                "--output-dir",
                str(spaced_out),
                "--dry-run",
            ],
            env=env,
            capture_output=True,
            text=True,
        )
        self.assertEqual(spaced_run.returncode, 0, spaced_run.stderr)
        self.assertIn(f"run_dir={spaced_out.resolve()}", spaced_run.stdout)
        self.assertIn("--target gui-diag", spaced_run.stdout)
        self.assertIn("dbus-run-session", spaced_run.stdout)

        # 5. `just run-desktop-linux-podman` rejects duplicate `--source-root`.
        fake = _create_fake_source_repo(self.tmp / "just-dup-src")
        dup_src = subprocess.run(
            [
                "just",
                "-f",
                str(JUSTFILE),
                "-d",
                str(ROOT),
                "run-desktop-linux-podman",
                "--source-root",
                str(fake),
                "--dry-run",
            ],
            env=env,
            capture_output=True,
            text=True,
        )
        self.assertNotEqual(dup_src.returncode, 0)
        self.assertIn("--source-root", dup_src.stderr)

        # 6. Neither `<repo>/target` nor `<repo>/.fullmag` may be created by Podman desktop recipes.
        if not had_target:
            self.assertFalse((ROOT / "target").exists() or (ROOT / "target").is_symlink())
        if not had_fullmag:
            self.assertFalse((ROOT / ".fullmag").exists() or (ROOT / ".fullmag").is_symlink())
        self.assertFalse(self.podman_log.exists())

    def _split_run_dry_run_sections(self, stdout: str) -> tuple[str, str]:
        build_marker = "[dry-run] build container command:\n"
        gui_marker = "[dry-run] gui container command:\n"
        self.assertIn(gui_marker, stdout)
        before_gui, gui_cmd = stdout.split(gui_marker, 1)
        if build_marker in before_gui:
            _, build_cmd = before_gui.split(build_marker, 1)
        else:
            build_cmd = ""
        return build_cmd, gui_cmd

    def test_run_script_dry_run_ui_url_mode_splash_preview_and_container_isolation(self):
        script = SCRIPTS_DIR / "run_desktop_linux_podman.sh"
        out_dir = self.tmp / "run-ui-url"
        # Positional URL + default splash preview (3500ms) + WSLg defaults (X11 fallback when WAYLAND_DISPLAY unset).
        result = self._invoke(
            script,
            "--source-root",
            ROOT,
            "http://127.0.0.1:3297/workspace/",
            "--output-dir",
            out_dir,
            "--dry-run",
            WSL_DISTRO_NAME="Ubuntu",
            DISPLAY=":0",
            WAYLAND_DISPLAY="",
        )
        self.assertEqual(result.returncode, 0, result.stderr)
        build_cmd, gui_cmd = self._split_run_dry_run_sections(result.stdout)
        # Build step: fast Rust-only build without pnpm volume.
        self.assertIn(f"{ROOT.resolve()}:/src-ro:ro", build_cmd)
        self.assertIn("cargo build --locked", build_cmd)
        self.assertIn("-p fullmag-desktop --bin fullmag-ui", build_cmd)
        self.assertNotIn("fullmag-podman-desktop-pnpm-v2", build_cmd)
        # GUI container: NEVER mounts git checkout or cargo volumes.
        self.assertNotIn("/src-ro", gui_cmd)
        self.assertNotIn(str(ROOT.resolve()), gui_cmd)
        self.assertNotIn("fullmag-podman-desktop-", gui_cmd)
        self.assertIn("--rm --init --network host", gui_cmd)
        self.assertIn("FULLMAG_UI_URL=http://127.0.0.1:3297/workspace/", gui_cmd)
        self.assertIn("FULLMAG_DESKTOP_SPLASH_PREVIEW=1", gui_cmd)
        self.assertIn("FULLMAG_SPLASH_PREVIEW_MS=3500", gui_cmd)
        self.assertIn("WEBKIT_DISABLE_DMABUF_RENDERER=1", gui_cmd)
        self.assertIn("WSL_DISTRO_NAME=Ubuntu", gui_cmd)
        self.assertIn("LIBGL_ALWAYS_SOFTWARE=1", gui_cmd)
        self.assertIn("GDK_BACKEND=x11", gui_cmd)
        self.assertIn("DISPLAY=:0", gui_cmd)
        self.assertIn("/tmp/.X11-unix:/tmp/.X11-unix:ro", gui_cmd)
        self.assertIn("dbus-run-session -- /app/bin/fullmag-ui", gui_cmd)
        self.assertFalse(self.podman_log.exists())

        # Custom --splash-ms, --enable-dmabuf, --no-software-gl, --transparent.
        custom = self._invoke(
            script,
            "--source-root",
            ROOT,
            "--ui-url",
            "http://127.0.0.1:3297/workspace/",
            "--splash-ms",
            "4800",
            "--enable-dmabuf",
            "--no-software-gl",
            "--transparent",
            "--output-dir",
            out_dir,
            "--dry-run",
            WSL_DISTRO_NAME="Ubuntu",
            DISPLAY=":0",
        )
        self.assertEqual(custom.returncode, 0, custom.stderr)
        _, custom_gui = self._split_run_dry_run_sections(custom.stdout)
        self.assertIn("FULLMAG_SPLASH_PREVIEW_MS=4800", custom_gui)
        self.assertIn("FULLMAG_SPLASH_TRANSPARENT=1", custom_gui)
        self.assertNotIn("WEBKIT_DISABLE_DMABUF_RENDERER=1", custom_gui)
        self.assertNotIn("LIBGL_ALWAYS_SOFTWARE=1", custom_gui)

        # --no-splash-preview + --opaque.
        no_preview = self._invoke(
            script,
            "--source-root",
            ROOT,
            "--ui-url",
            "http://127.0.0.1:3297/workspace/",
            "--no-splash-preview",
            "--opaque",
            "--output-dir",
            out_dir,
            "--dry-run",
            DISPLAY=":0",
        )
        self.assertEqual(no_preview.returncode, 0, no_preview.stderr)
        _, np_gui = self._split_run_dry_run_sections(no_preview.stdout)
        self.assertIn("FULLMAG_DESKTOP_SPLASH_PREVIEW=0", np_gui)
        self.assertNotIn("FULLMAG_SPLASH_PREVIEW_MS=", np_gui)
        self.assertIn("FULLMAG_SPLASH_TRANSPARENT=0", np_gui)

    def test_run_script_dry_run_standalone_detach_stages_bundle_and_isolates_gui_mounts(self):
        script = SCRIPTS_DIR / "run_desktop_linux_podman.sh"
        out_dir = self.tmp / "run-standalone"
        result = self._invoke(
            script,
            "--source-root",
            ROOT,
            "--standalone",
            "--detach",
            "--profile",
            "release",
            "--output-dir",
            out_dir,
            "--dry-run",
            DISPLAY=":0",
        )
        self.assertEqual(result.returncode, 0, result.stderr)
        build_cmd, gui_cmd = self._split_run_dry_run_sections(result.stdout)
        # Build step stages fullmag, fullmag-api, fullmag-ui, static web, and CPU reference pack,
        # and injects valid 40-hex commit + 64-hex source snapshot identity for worktree sidecar attach.
        self.assertIn("--bin fullmag --bin fullmag-api --bin fullmag-ui", build_cmd)
        self.assertRegex(build_cmd, r"FULLMAG_SOURCE_GIT_COMMIT=[0-9a-f]{40}\b")
        self.assertRegex(build_cmd, r"FULLMAG_SOURCE_WORKTREE_STATE=(clean|dirty)\b")
        self.assertRegex(build_cmd, r"FULLMAG_SOURCE_SNAPSHOT_SHA256=[0-9a-f]{64}\b")
        self.assertNotIn("FULLMAG_SOURCE_GIT_COMMIT=", gui_cmd)
        self.assertIn("--release", build_cmd)
        self.assertIn("fullmag-podman-desktop-pnpm-v2", build_cmd)
        self.assertIn("FULLMAG_CONTROL_ROOM_STATIC_EXPORT=1", build_cmd)
        self.assertIn("stage_control_room_static_runtime.py", build_cmd)
        self.assertIn("stage_release_runtime.py", build_cmd)
        self.assertIn("--packs-only", build_cmd)
        # GUI step: detached, named, mounts ONLY bundle RO + state RW, NEVER repo checkout.
        self.assertIn("-d --name fullmag-tauri-desktop-", gui_cmd)
        self.assertNotIn("/src-ro", gui_cmd)
        self.assertNotIn(str(ROOT.resolve()), gui_cmd)
        self.assertIn(f"{out_dir.resolve()}/run.XXXXXXXX/bundle:/app:ro", gui_cmd)
        self.assertIn(f"{out_dir.resolve()}/run.XXXXXXXX/state:/state:rw", gui_cmd)
        self.assertIn("XDG_DATA_HOME=/state/data", gui_cmd)
        self.assertIn("XDG_CONFIG_HOME=/state/config", gui_cmd)
        self.assertIn("XDG_STATE_HOME=/state/state", gui_cmd)
        self.assertIn("FULLMAG_STATE_ROOT=/state/fullmag", gui_cmd)
        self.assertIn("FULLMAG_PROJECT_STORAGE_ROOT=/state/storage", gui_cmd)
        self.assertNotIn("FULLMAG_UI_URL=", gui_cmd)
        self.assertIn("dbus-run-session -- /app/bin/fullmag-ui", gui_cmd)
        self.assertFalse(self.podman_log.exists())

    def test_run_script_display_forwarding_wayland_xauthority_and_headless_failure(self):
        script = SCRIPTS_DIR / "run_desktop_linux_podman.sh"
        out_dir = self.tmp / "run-display"

        # 1. Wayland mounts ONLY the single socket file, never exposing sibling runtime sockets,
        # and WSLg auto mode prefers Wayland even when DISPLAY=:0 is also present.
        rt_dir = self.tmp / "xdg-rt"
        rt_dir.mkdir()
        wayland_sock = rt_dir / "wayland-9"
        podman_secret = rt_dir / "fullmag-podman.sock"
        podman_secret.write_text("decoy", encoding="utf-8")
        srv = socket.socket(socket.AF_UNIX, socket.SOCK_STREAM)
        self.addCleanup(srv.close)
        srv.bind(str(wayland_sock))

        wslg_auto = self._invoke(
            script,
            "--source-root",
            ROOT,
            "--standalone",
            "--output-dir",
            out_dir,
            "--dry-run",
            WSL_DISTRO_NAME="Ubuntu",
            XDG_RUNTIME_DIR=str(rt_dir),
            WAYLAND_DISPLAY="wayland-9",
            DISPLAY=":0",
        )
        self.assertEqual(wslg_auto.returncode, 0, wslg_auto.stderr)
        _, wslg_auto_gui = self._split_run_dry_run_sections(wslg_auto.stdout)
        self.assertIn(f"{wayland_sock}:/tmp/fullmag-wayland/wayland-9", wslg_auto_gui)
        self.assertNotIn(f"{rt_dir}:", wslg_auto_gui)
        self.assertIn("GDK_BACKEND=wayland", wslg_auto_gui)
        self.assertIn("WAYLAND_DISPLAY=wayland-9", wslg_auto_gui)
        self.assertIn("XDG_RUNTIME_DIR=/tmp/fullmag-wayland", wslg_auto_gui)

        wl = self._invoke(
            script,
            "--source-root",
            ROOT,
            "--standalone",
            "--wayland",
            "--output-dir",
            out_dir,
            "--dry-run",
            XDG_RUNTIME_DIR=str(rt_dir),
            WAYLAND_DISPLAY="wayland-9",
            DISPLAY="",
        )
        self.assertEqual(wl.returncode, 0, wl.stderr)
        _, wl_gui = self._split_run_dry_run_sections(wl.stdout)
        self.assertIn(f"{wayland_sock}:/tmp/fullmag-wayland/wayland-9", wl_gui)
        self.assertNotIn(f"{rt_dir}:", wl_gui)
        self.assertIn("GDK_BACKEND=wayland", wl_gui)
        self.assertIn("WAYLAND_DISPLAY=wayland-9", wl_gui)
        self.assertIn("XDG_RUNTIME_DIR=/tmp/fullmag-wayland", wl_gui)

        # 2. Readable XAUTHORITY file is mounted read-only in X11 mode, while a directory is ignored.
        xauth = self.tmp / "test.Xauthority"
        xauth.write_bytes(b"cookie")
        x11 = self._invoke(
            script,
            "--source-root",
            ROOT,
            "--standalone",
            "--x11",
            "--output-dir",
            out_dir,
            "--dry-run",
            DISPLAY=":0",
            XAUTHORITY=str(xauth),
        )
        self.assertEqual(x11.returncode, 0, x11.stderr)
        _, x11_gui = self._split_run_dry_run_sections(x11.stdout)
        if Path("/tmp/.X11-unix").is_dir():
            self.assertIn(f"{xauth}:/tmp/.fullmag-Xauthority:ro", x11_gui)
            self.assertIn("XAUTHORITY=/tmp/.fullmag-Xauthority", x11_gui)

        xauth_dir = self.tmp / "xauth-dir"
        xauth_dir.mkdir()
        x11_dir = self._invoke(
            script,
            "--source-root",
            ROOT,
            "--standalone",
            "--x11",
            "--output-dir",
            out_dir,
            "--dry-run",
            DISPLAY=":0",
            XAUTHORITY=str(xauth_dir),
        )
        self.assertEqual(x11_dir.returncode, 0, x11_dir.stderr)
        _, x11_dir_gui = self._split_run_dry_run_sections(x11_dir.stdout)
        self.assertNotIn("/tmp/.fullmag-Xauthority", x11_dir_gui)

        # 3. Non-dry-run with NO live display fails cleanly before running Podman or creating output.
        headless_out = self.tmp / "headless-out"
        headless = self._invoke(
            script,
            "--source-root",
            ROOT,
            "--standalone",
            "--output-dir",
            headless_out,
            DISPLAY="",
            WAYLAND_DISPLAY="",
            XDG_RUNTIME_DIR=str(self.tmp / "missing-rt"),
        )
        self.assertNotEqual(headless.returncode, 0)
        self.assertRegex(headless.stderr, r"No live (X11 or Wayland|Wayland or X11) display socket")
        self.assertFalse(headless_out.exists())
        self.assertFalse(self.podman_log.exists())

    def test_run_script_auto_mode_probes_frontend_port_and_falls_back_to_standalone(self):
        script = SCRIPTS_DIR / "run_desktop_linux_podman.sh"
        out_dir = self.tmp / "run-auto"

        # Bind an ephemeral port with a real HTTP server serving /workspace/.
        class _Handler(http.server.BaseHTTPRequestHandler):
            def do_GET(self):
                self.send_response(200 if self.path == "/workspace/" else 404)
                self.end_headers()

            def log_message(self, format, *args):
                return

        httpd = http.server.ThreadingHTTPServer(("127.0.0.1", 0), _Handler)
        port = httpd.server_address[1]
        thread = threading.Thread(target=httpd.serve_forever, daemon=True)
        thread.start()
        self.addCleanup(httpd.shutdown)
        self.addCleanup(httpd.server_close)

        live = self._invoke(
            script,
            "--source-root",
            ROOT,
            "--output-dir",
            out_dir,
            "--dry-run",
            FULLMAG_FRONTEND_PORT=str(port),
            DISPLAY=":0",
        )
        self.assertEqual(live.returncode, 0, live.stderr)
        self.assertIn("mode=ui-url", live.stdout)
        self.assertIn(f"FULLMAG_UI_URL=http://127.0.0.1:{port}/workspace/", live.stdout)

        # Now shut down server so the same port is unreachable -> falls back to standalone.
        httpd.shutdown()
        fallback = self._invoke(
            script,
            "--source-root",
            ROOT,
            "--output-dir",
            out_dir,
            "--dry-run",
            FULLMAG_FRONTEND_PORT=str(port),
            DISPLAY=":0",
        )
        self.assertEqual(fallback.returncode, 0, fallback.stderr)
        self.assertIn("mode=standalone", fallback.stdout)
        self.assertNotIn("FULLMAG_UI_URL=", fallback.stdout)

    def test_run_script_skip_build_and_conflicting_flags_validation(self):
        script = SCRIPTS_DIR / "run_desktop_linux_podman.sh"
        # Conflicting flag pairs fail closed without invoking podman.
        for bad_args in (
            ["--transparent", "--opaque"],
            ["--x11", "--wayland"],
            ["--disable-dmabuf", "--enable-dmabuf"],
            ["--software-gl", "--no-software-gl"],
            ["--standalone", "--ui-url", "http://127.0.0.1:3297/workspace/"],
            ["--standalone", "--no-splash-preview"],
            ["--standalone", "--splash-ms", "2000"],
            ["--skip-image-build", "--rebuild-image"],
            ["--ui-url", "not-a-url"],
            ["--name", "bad/name"],
        ):
            with self.subTest(bad_args=bad_args):
                res = self._invoke(script, "--source-root", ROOT, *bad_args, "--dry-run")
                self.assertNotEqual(res.returncode, 0)
        self.assertFalse(self.podman_log.exists())

        # --skip-build resolves an existing staged bundle and skips the build container.
        staged = self.tmp / "staged-standalone"
        (staged / "bundle/bin").mkdir(parents=True)
        (staged / "bundle/web").mkdir(parents=True)
        (staged / "bundle/bin/fullmag-ui").write_text("ui", encoding="utf-8")
        (staged / "bundle/bin/fullmag-api").write_text("api", encoding="utf-8")
        (staged / "bundle/web/index.html").write_text("<html></html>", encoding="utf-8")
        skip_res = self._invoke(
            script,
            "--source-root",
            ROOT,
            "--standalone",
            "--skip-build",
            "--output-dir",
            staged,
            "--dry-run",
            DISPLAY=":0",
        )
        self.assertEqual(skip_res.returncode, 0, skip_res.stderr)
        build_cmd, gui_cmd = self._split_run_dry_run_sections(skip_res.stdout)
        self.assertEqual(build_cmd, "")
        self.assertIn(f"{staged.resolve()}/bundle:/app:ro", gui_cmd)
        self.assertIn(f"{staged.resolve()}/state:/state:rw", gui_cmd)

        # --skip-build rejects in-repo output directory too.
        fake_repo = _create_fake_source_repo(self.tmp / "skip-in-repo")
        bad_skip = self._invoke(
            script,
            "--source-root",
            fake_repo,
            "--standalone",
            "--skip-build",
            "--output-dir",
            fake_repo / "out",
            "--dry-run",
        )
        self.assertNotEqual(bad_skip.returncode, 0)
        self.assertIn("outside the source checkout", bad_skip.stderr)

        # --skip-build rejects symlinked `<output-dir>/bundle -> <source_root>` (both standalone & ui-url, dry & live).
        (fake_repo / "bin").mkdir(parents=True)
        (fake_repo / "web").mkdir(parents=True)
        (fake_repo / "bin/fullmag-ui").write_text("ui", encoding="utf-8")
        (fake_repo / "bin/fullmag-api").write_text("api", encoding="utf-8")
        (fake_repo / "web/index.html").write_text("<html></html>", encoding="utf-8")
        symlink_out = self.tmp / "skip-symlink-bundle"
        symlink_out.mkdir()
        (symlink_out / "bundle").symlink_to(fake_repo)
        rt_dir = self.tmp / "skip-rt"
        rt_dir.mkdir()
        wayland_sock = rt_dir / "wayland-8"
        srv = socket.socket(socket.AF_UNIX, socket.SOCK_STREAM)
        self.addCleanup(srv.close)
        srv.bind(str(wayland_sock))
        for mode_args in (
            ["--standalone", "--dry-run"],
            ["--standalone"],
            ["--ui-url", "http://127.0.0.1:3297/workspace/", "--dry-run"],
            ["--ui-url", "http://127.0.0.1:3297/workspace/"],
        ):
            with self.subTest(mode_args=mode_args):
                bad_link = self._invoke(
                    script,
                    "--source-root",
                    fake_repo,
                    *mode_args,
                    "--skip-build",
                    "--wayland",
                    "--output-dir",
                    symlink_out,
                    XDG_RUNTIME_DIR=str(rt_dir),
                    WAYLAND_DISPLAY="wayland-8",
                    DISPLAY="",
                )
                self.assertNotEqual(bad_link.returncode, 0)
                self.assertIn("must not be a symlink", bad_link.stderr)
        self.assertFalse(self.podman_log.exists())

    def test_run_script_cleans_up_run_dir_on_failed_build_and_fails_fast_on_existing_detached_container(self):
        script = SCRIPTS_DIR / "run_desktop_linux_podman.sh"
        fake_repo = _create_fake_source_repo(self.tmp / "run-lifecycle-repo")
        rt_dir = self.tmp / "lifecycle-rt"
        rt_dir.mkdir()
        wayland_sock = rt_dir / "wayland-7"
        srv = socket.socket(socket.AF_UNIX, socket.SOCK_STREAM)
        self.addCleanup(srv.close)
        srv.bind(str(wayland_sock))

        # 1. Detached container collision must fail fast BEFORE image/volume/build and without creating run.*.
        conflict_bin = self.tmp / "conflict-bin"
        conflict_bin.mkdir()
        conflict_log = self.tmp / "conflict-podman.log"
        conflict_podman = conflict_bin / "podman"
        conflict_podman.write_text(
            "#!/usr/bin/env bash\n"
            f"printf '%s\\n' \"$*\" >> {str(conflict_log)!r}\n"
            "if [[ \"$*\" == *'container exists'* ]]; then exit 0; fi\n"
            "exit 1\n",
            encoding="utf-8",
        )
        conflict_podman.chmod(0o755)
        conflict_out = self.tmp / "conflict-out"
        conflict_res = subprocess.run(
            [
                str(script),
                "--source-root",
                str(fake_repo),
                "--standalone",
                "--detach",
                "--wayland",
                "--output-dir",
                str(conflict_out),
            ],
            env=_clean_env(
                conflict_bin,
                FULLMAG_PODMAN_MODE="local",
                XDG_RUNTIME_DIR=str(rt_dir),
                WAYLAND_DISPLAY="wayland-7",
                DISPLAY="",
            ),
            capture_output=True,
            text=True,
        )
        self.assertNotEqual(conflict_res.returncode, 0)
        self.assertIn("already exists", conflict_res.stderr)
        self.assertFalse(conflict_out.exists(), "fail-fast container collision must not create output dir")
        logged = conflict_log.read_text(encoding="utf-8")
        self.assertIn("container exists", logged)
        self.assertNotIn("image exists", logged)
        self.assertNotIn("volume create", logged)
        self.assertNotIn("run --rm", logged)

        # 2. Failed Step 1 build must remove the newly allocated run.* dir (no leaked temp dirs).
        fail_build_bin = self.tmp / "fail-build-bin"
        fail_build_bin.mkdir()
        fail_build_log = self.tmp / "fail-build-podman.log"
        fail_build_podman = fail_build_bin / "podman"
        fail_build_podman.write_text(
            "#!/usr/bin/env bash\n"
            f"printf '%s\\n' \"$*\" >> {str(fail_build_log)!r}\n"
            "case \"$*\" in\n"
            "  *'container exists'*) exit 1 ;;\n"
            "  *'image exists'*) exit 0 ;;\n"
            "  *'volume exists'*) exit 0 ;;\n"
            "  *'volume inspect'*fullmag-podman-desktop-cargo-*) echo cargo; exit 0 ;;\n"
            "  *'volume inspect'*fullmag-podman-desktop-pnpm-*) echo pnpm; exit 0 ;;\n"
            "  *'volume inspect'*fullmag-podman-desktop-target-*) "
            "    vol=\"${@: -1}\"; key=\"${vol#fullmag-podman-desktop-target-v2-}\"; echo \"target-${key}\"; exit 0 ;;\n"
            "  *'run --rm'*) exit 42 ;;\n"
            "esac\n"
            "exit 0\n",
            encoding="utf-8",
        )
        fail_build_podman.chmod(0o755)
        fail_out = self.tmp / "fail-build-out"
        fail_out.mkdir()
        fail_res = subprocess.run(
            [
                str(script),
                "--source-root",
                str(fake_repo),
                "--standalone",
                "--wayland",
                "--output-dir",
                str(fail_out),
            ],
            env=_clean_env(
                fail_build_bin,
                FULLMAG_PODMAN_MODE="local",
                XDG_RUNTIME_DIR=str(rt_dir),
                WAYLAND_DISPLAY="wayland-7",
                DISPLAY="",
            ),
            capture_output=True,
            text=True,
        )
        self.assertEqual(fail_res.returncode, 42, fail_res.stderr)
        self.assertEqual(
            list(fail_out.glob("run.*")),
            [],
            f"Failed build leaked run.* dir under {fail_out}: {list(fail_out.iterdir())}",
        )


if __name__ == "__main__":
    unittest.main()
