"""Contract tests for the Podman Linux Tauri desktop build, test, and GUI diagnostic scripts.

Uses Python standard library `unittest` only (no pytest dependency) so it runs
cleanly on bare WSL/Linux hosts.
"""
from __future__ import annotations

import json
import os
from pathlib import Path
import re
import shutil
import stat
import subprocess
import tempfile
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
)

ENTRYPOINT_SCRIPTS = (
    SCRIPTS_DIR / "build_desktop_linux_podman.sh",
    SCRIPTS_DIR / "test_desktop_linux_podman.sh",
    SCRIPTS_DIR / "build_installer_linux_podman.sh",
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
        if not k.startswith(("FULLMAG_PODMAN", "FULLMAG_LINUX_DESKTOP", "DOCKER_", "CONTAINER_HOST"))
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

        # 4. Neither `<repo>/target` nor `<repo>/.fullmag` may be created by Podman desktop recipes.
        if not had_target:
            self.assertFalse((ROOT / "target").exists() or (ROOT / "target").is_symlink())
        if not had_fullmag:
            self.assertFalse((ROOT / ".fullmag").exists() or (ROOT / ".fullmag").is_symlink())
        self.assertFalse(self.podman_log.exists())


if __name__ == "__main__":
    unittest.main()
