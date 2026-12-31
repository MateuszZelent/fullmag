"""Contract tests for the Podman Linux Tauri desktop build, test, and GUI diagnostic scripts.

Uses Python standard library `unittest` only (no pytest dependency) so it runs
cleanly on bare WSL/Linux hosts.
"""
from __future__ import annotations

import json
import os
from pathlib import Path
import re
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


def _create_podman_only_bin_dir(parent: Path) -> tuple[Path, Path]:
    """Create a temp bin dir with a fake `podman` and NO `docker` binary."""
    bin_dir = parent / "bin"
    bin_dir.mkdir(parents=True, exist_ok=True)
    log_file = parent / "podman.log"

    # Provide only essential POSIX utilities plus fake `podman` (deliberately
    # omitting `docker` to prove zero dependency on the docker CLI).
    podman_shim = bin_dir / "podman"
    podman_shim.write_text(
        "#!/usr/bin/env bash\n"
        f"printf '%s\\n' \"$*\" >> {str(log_file)!r}\n"
        "exit 0\n",
        encoding="utf-8",
    )
    podman_shim.chmod(0o755)

    # Also place a failing `docker` trap to guarantee nothing invokes `docker`.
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


class PodmanDesktopScriptsTests(unittest.TestCase):
    def setUp(self):
        tmp = tempfile.TemporaryDirectory(prefix="fm-podman-desktop-test-")
        self.addCleanup(tmp.cleanup)
        self.tmp = Path(tmp.name)
        self.bin_dir, self.podman_log = _create_podman_only_bin_dir(self.tmp)

    def test_scripts_exist_are_executable_and_pass_bash_syntax_check(self):
        for script in PODMAN_SCRIPTS:
            with self.subTest(script=script.name):
                self.assertTrue(script.is_file(), f"Missing script: {script}")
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

    def test_build_script_dry_run_enforces_podman_ro_mount_and_external_cargo_target(self):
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
        self.assertIn("fullmag-podman-desktop-target-v1", combined)
        self.assertIn("fullmag-podman-desktop-cargo-v1", combined)
        self.assertNotIn("fullmag-shared-", combined)
        self.assertNotIn(f"{ROOT.resolve()}/target", combined)
        self.assertIn("--target builder", combined)
        self.assertFalse(self.podman_log.exists(), "--dry-run must not execute podman")
        self.assertFalse(out_dir.exists(), "--dry-run must not create output directory")

    def test_test_script_dry_run_supports_gui_diag_dmabuf_and_loopback_host_net(self):
        out_dir = self.tmp / "out-diag"
        result = subprocess.run(
            [
                str(SCRIPTS_DIR / "test_desktop_linux_podman.sh"),
                "--source-root",
                str(ROOT),
                "--gui-diag",
                "--ui-url",
                "http://127.0.0.1:3297/workspace/",
                "--disable-dmabuf",
                "--software-gl",
                "--screenshots",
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
        self.assertIn("--target gui-diag", combined)
        self.assertIn("--network host", combined)
        self.assertIn("FM_DIAG_DISABLE_DMABUF=1", combined)
        self.assertIn("FM_DIAG_SOFTWARE_GL=1", combined)
        self.assertIn("FM_DIAG_SCREENSHOTS=1", combined)
        self.assertIn(f"{ROOT.resolve()}:/src-ro:ro", combined)
        self.assertIn("CARGO_TARGET_DIR=/opt/fullmag-podman/cargo-target", combined)
        self.assertNotIn("FORBIDDEN: docker CLI", combined)
        self.assertFalse(self.podman_log.exists())

    def test_installer_script_dry_run_uses_podman_and_external_output(self):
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
        self.assertIn("fullmag-podman-desktop-pnpm-v1", combined)
        self.assertIn(f"{out_dir.resolve()}:/out:rw", combined)
        self.assertNotIn("fullmag-shared-", combined)
        self.assertNotIn(f"{ROOT.resolve()}/target", combined)
        self.assertFalse(self.podman_log.exists())

    def test_output_dir_inside_repo_is_rejected_fail_closed(self):
        for script in ENTRYPOINT_SCRIPTS:
            with self.subTest(script=script.name):
                extra = ["--gui-diag"] if script.name == "test_desktop_linux_podman.sh" else []
                result = subprocess.run(
                    [
                        str(script),
                        "--source-root",
                        str(ROOT),
                        *extra,
                        "--output-dir",
                        str(ROOT / "target/release"),
                        "--dry-run",
                    ],
                    env=_clean_env(self.bin_dir, FULLMAG_PODMAN_MODE="local"),
                    capture_output=True,
                    text=True,
                )
                self.assertNotEqual(result.returncode, 0)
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

    def test_dockerfile_matches_node_pnpm_rust_toolchain_and_multistage_contract(self):
        dockerfile = DOCKERFILE.read_text(encoding="utf-8")
        pkg = json.loads(PACKAGE_JSON.read_text(encoding="utf-8"))
        toolchain = RUST_TOOLCHAIN.read_text(encoding="utf-8")

        # Node version matches root package.json engines.node (>=24.18.0 <25)
        node_match = re.search(r"^ARG NODE_VERSION=([0-9]+\.[0-9]+\.[0-9]+)$", dockerfile, re.M)
        self.assertIsNotNone(node_match, "Dockerfile must pin ARG NODE_VERSION")
        node_version = node_match.group(1)
        self.assertTrue(
            node_version.startswith("24.18."),
            f"Expected Node 24.18.x matching {pkg['engines']['node']}, got {node_version}",
        )
        self.assertIn("sha256sum -c -", dockerfile)

        # pnpm version matches root package.json packageManager
        expected_pnpm = pkg["packageManager"].removeprefix("pnpm@")
        self.assertIn(f"ARG PNPM_VERSION={expected_pnpm}", dockerfile)

        # Legacy Ubuntu apt nodejs/npm packages must not be installed
        self.assertNotRegex(dockerfile, r"(?m)^\s+nodejs\s+\\$")
        self.assertNotRegex(dockerfile, r"(?m)^\s+npm\s+\\$")

        # Rust toolchain components match rust-toolchain.toml
        for component in ("clippy", "rustfmt"):
            self.assertIn(component, toolchain)
            self.assertIn(f"--component {component}", dockerfile)

        # Multi-stage targets
        self.assertRegex(dockerfile, r"(?m)^FROM ubuntu:24\.04 AS builder$")
        self.assertRegex(dockerfile, r"(?m)^FROM builder AS gui-diag$")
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
            self.assertRegex(justfile, rf"(?m)^{re.escape(recipe)}\b")
            self.assertIn(script, justfile)
        # Preserve existing Docker recipes intact
        self.assertIn("build-desktop-linux-docker:", justfile)
        self.assertIn("package-installer-linux-docker:", justfile)


if __name__ == "__main__":
    unittest.main()
