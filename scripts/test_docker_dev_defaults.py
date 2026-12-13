"""Interpreted regressions for automatic running-group script defaults."""
from __future__ import annotations

import argparse
import json
import os
import subprocess
import sys
from types import SimpleNamespace
from pathlib import Path
import tempfile
import unittest
from unittest.mock import Mock, call, patch

import docker_dev_defaults as defaults


class DockerDevDefaultsTests(unittest.TestCase):
    def setUp(self) -> None:
        self.temp = tempfile.TemporaryDirectory()
        root = Path(self.temp.name).resolve(strict=True)
        self.main = root / "fullmag"
        self.worktree = root / "worktrees" / "demo"
        self.main.mkdir(parents=True)
        self.worktree.mkdir(parents=True)
        self.known = (self.main, self.worktree)

    def tearDown(self) -> None:
        self.temp.cleanup()

    def _defaults(self, repo, *, source=None, port=None, environment=None, cwd=None,
                  dotenv=None, settings=None):
        with patch.object(defaults, "_known_checkouts", return_value=self.known), \
                patch.object(defaults, "_read_dotenv", return_value=dotenv or {}), \
                patch.object(defaults, "_read_host_settings", return_value=settings or {}):
            return defaults.resolve_defaults(
                repo, source_root=source, port=port,
                environ=environment or {}, cwd=cwd or self.main,
            )

    def test_source_priority_is_explicit_then_current_then_configured(self) -> None:
        explicit = self._defaults(
            self.main, source=self.worktree, environment={"FULLMAG_SOURCE_ROOT": str(self.main)},
            settings={"source_root": str(self.main)},
        )
        self.assertEqual(explicit.source_root, self.worktree)
        process = self._defaults(
            self.main, environment={"FULLMAG_SOURCE_ROOT": str(self.worktree)},
            settings={"source_root": str(self.main)},
        )
        self.assertEqual(process.source_root, self.worktree)
        current = self._defaults(
            self.worktree, environment={}, settings={"source_root": str(self.main)},
        )
        self.assertEqual(current.source_root, self.worktree)
        configured = self._defaults(
            self.main, environment={}, settings={"source_root": str(self.worktree)},
        )
        self.assertEqual(configured.source_root, self.worktree)
        dotenv_overrides_saved = self._defaults(
            self.main,
            dotenv={"FULLMAG_SOURCE_ROOT": str(self.main)},
            settings={"source_root": str(self.worktree)},
        )
        self.assertEqual(dotenv_overrides_saved.source_root, self.main)
        fallback = self._defaults(self.main, environment={})
        self.assertEqual(fallback.source_root, self.main)

    def test_worktree_toolchain_uses_main_dotenv_and_bounded_keys(self) -> None:
        (self.main / ".env").write_text(
            "FULLMAG_CUDA_ARCHITECTURES='86-real;86-virtual'\n"
            "FULLMAG_MFEM_BUILD_JOBS=2\nUNRELATED_SECRET=private\n")
        (self.worktree / ".env").write_text("FULLMAG_MFEM_BUILD_JOBS=99\n")
        with patch.object(defaults, "_known_checkouts", return_value=self.known):
            values = defaults.configured_toolchain_environment(self.worktree, {})
        self.assertEqual(values, {"FULLMAG_CUDA_ARCHITECTURES": "86-real;86-virtual",
                                  "FULLMAG_MFEM_BUILD_JOBS": "2"})

    def test_toolchain_process_override_preserves_other_main_settings(self) -> None:
        (self.main / ".env").write_text(
            "FULLMAG_MFEM_BUILD_JOBS=2\nFULLMAG_HYPRE_GPU_ARCHITECTURES=86\n")
        with patch.object(defaults, "_known_checkouts", return_value=self.known):
            values = defaults.configured_toolchain_environment(
                self.worktree, {"FULLMAG_MFEM_BUILD_JOBS": "4",
                                "FULLMAG_HYPRE_GPU_ARCHITECTURES": ""})
        self.assertEqual(values, {"FULLMAG_MFEM_BUILD_JOBS": "4",
                                  "FULLMAG_HYPRE_GPU_ARCHITECTURES": "86"})

    def test_absent_toolchain_settings_leave_compose_defaults(self) -> None:
        with patch.object(defaults, "_known_checkouts", return_value=self.known):
            self.assertEqual(defaults.configured_toolchain_environment(self.worktree, {}), {})

    def test_port_priority_and_conflicts_fail_closed(self) -> None:
        self.assertEqual(self._defaults(self.main, port=3210).port, 3210)
        self.assertEqual(
            self._defaults(self.main, environment={"FULLMAG_HTTP_PORT": "3211"},
                           settings={"http_port": 3212}).port,
            3211,
        )
        self.assertEqual(
            self._defaults(self.main, environment={}, dotenv={"FULLMAG_HTTP_PORT": "3213"},
                           settings={"http_port": 3212}).port,
            3213,
        )
        self.assertEqual(self._defaults(self.main, settings={"http_port": 3214}).port, 3214)
        self.assertEqual(self._defaults(self.main, environment={}).port, defaults.DEFAULT_PORT)
        with self.assertRaisesRegex(defaults.DiscoveryError, "ambiguous process port"):
            self._defaults(
                self.main,
                environment={"FULLMAG_HTTP_PORT": "3210", "FULLMAG_FRONTEND_HOST_PORT": "3211"},
            )

    def test_bounded_host_defaults_reader_rejects_links_and_large_files(self) -> None:
        path = Path(self.temp.name).resolve(strict=True) / "settings.json"
        path.write_bytes(b"1234")
        self.assertEqual(defaults._bounded_regular(path, 4, "settings"), b"1234")
        path.write_bytes(b"12345")
        with self.assertRaisesRegex(defaults.DiscoveryError, "exceeds"):
            defaults._bounded_regular(path, 4, "settings")
        hardlink = path.with_name("settings-hardlink.json")
        try:
            os.link(path, hardlink)
        except OSError:
            pass
        else:
            with self.assertRaisesRegex(defaults.DiscoveryError, "private regular"):
                defaults._bounded_regular(hardlink, 64, "settings")
        symlink = path.with_name("settings-symlink.json")
        try:
            symlink.symlink_to(path)
        except (OSError, NotImplementedError):
            pass
        else:
            with self.assertRaises(defaults.DiscoveryError):
                defaults._bounded_regular(symlink, 64, "settings")

    def test_current_attempt_is_a_freshness_fence_for_verified_receipts(self) -> None:
        current_attempt = "a" * 32
        old_attempt = "b" * 32
        documents = {
            "development/current.json": {"state": "failed-confirmed", "attempt": current_attempt},
            "development/verified.json": {"state": "succeeded", "attempt": old_attempt},
            "resume/verified.json": {
                "state": "succeeded", "inputs": {"attempt": old_attempt},
            },
            "iteration/verified.json": None,
        }

        class Control:
            def read(self, relative, *, optional=False):
                value = documents.get(relative)
                if value is None and optional:
                    return None
                return value

        self.assertEqual(
            defaults._verified_original_attempts(Control(), documents["development/current.json"]),
            [],
        )
        with self.assertRaisesRegex(defaults.DiscoveryError, "current development attempt"):
            defaults._verified_original_attempts(Control(), {"state": "outcome_unknown", "attempt": current_attempt})

        documents["development/verified.json"] = {
            "state": "succeeded", "attempt": current_attempt,
        }
        self.assertEqual(
            defaults._verified_original_attempts(Control(), documents["development/current.json"]),
            [current_attempt],
        )

    def test_running_frontend_port_and_backend_network_are_strict(self) -> None:
        backend_id, frontend_id = "b" * 64, "f" * 64
        inspect = {
            backend_id: {
                "State": {"Running": True, "Health": {"Status": "healthy"}},
                "HostConfig": {"PortBindings": {}, "NetworkMode": "fullmag-net"},
                "NetworkSettings": {"Networks": {"fullmag-net": {}}},
            },
            frontend_id: {
                "State": {"Running": True, "Health": {"Status": "healthy"}},
                "HostConfig": {
                    "PortBindings": {"8080/tcp": [{"HostIp": "127.0.0.1", "HostPort": "3197"}]},
                },
                "NetworkSettings": {"Networks": {"fullmag-net": {}}},
            },
        }

        def docker_text(*args, **_kwargs):
            if args[0] == "inspect":
                return json.dumps([inspect[args[1]]])
            if args[:2] == ("network", "inspect"):
                return json.dumps([{
                    "Driver": "bridge",
                    "Labels": {"com.docker.compose.project": "fullmag-master"},
                    "Containers": {backend_id: {}, frontend_id: {}},
                }])
            raise AssertionError(args)

        with patch("docker_volume_activate._docker_text", side_effect=docker_text):
            defaults._validate_live_network(backend_id, frontend_id, "fullmag-master", 3197)
        for status in ("starting", "unhealthy"):
            with self.subTest(frontend_health=status):
                inspect[frontend_id]["State"]["Health"]["Status"] = status
                with patch("docker_volume_activate._docker_text", side_effect=docker_text), \
                        self.assertRaisesRegex(defaults.DiscoveryError, "frontend health is not healthy"):
                    defaults._validate_live_network(backend_id, frontend_id, "fullmag-master", 3197)
        inspect[frontend_id]["State"].pop("Health")
        with patch("docker_volume_activate._docker_text", side_effect=docker_text), \
                self.assertRaisesRegex(defaults.DiscoveryError, "frontend health is not healthy"):
            defaults._validate_live_network(backend_id, frontend_id, "fullmag-master", 3197)
        inspect[frontend_id]["State"]["Health"] = {"Status": "healthy"}
        inspect[frontend_id]["HostConfig"]["PortBindings"]["8080/tcp"][0]["HostIp"] = "0.0.0.0"
        with patch("docker_volume_activate._docker_text", side_effect=docker_text), \
                self.assertRaisesRegex(defaults.DiscoveryError, "loopback"):
            defaults._validate_live_network(backend_id, frontend_id, "fullmag-master", 3197)

    def test_headless_network_requires_healthy_backend_and_exact_stopped_frontend(self) -> None:
        backend_id, frontend_id = "b" * 64, "f" * 64
        inspect = {
            backend_id: {
                "State": {"Running": True, "Health": {"Status": "healthy"}},
                "HostConfig": {"PortBindings": {}, "NetworkMode": "fullmag-net"},
                "NetworkSettings": {"Networks": {"fullmag-master_fullmag": {}}},
            },
            frontend_id: {
                "State": {"Running": False, "Status": "created"},
                "HostConfig": {
                    "PortBindings": {"8080/tcp": [{"HostIp": "127.0.0.1", "HostPort": "3197"}]},
                },
                "NetworkSettings": {"Networks": {"fullmag-master_fullmag": {}}},
            },
        }

        def docker_text(*args, **_kwargs):
            if args[0] == "inspect":
                return json.dumps([inspect[args[1]]])
            if args[:2] == ("network", "inspect"):
                return json.dumps([{
                    "Name": "fullmag-master_fullmag",
                    "Driver": "bridge",
                    "Labels": {
                        "com.docker.compose.project": "fullmag-master",
                        "com.docker.compose.network": "fullmag",
                    },
                    "Containers": {backend_id: {}},
                }])
            raise AssertionError(args)

        with patch("docker_volume_activate._docker_text", side_effect=docker_text):
            defaults._validate_live_network(
                backend_id, frontend_id, "fullmag-master", 3197,
                frontend_required=False, expected_network="fullmag-master_fullmag",
            )
        inspect[frontend_id]["State"] = {"Running": True, "Health": {"Status": "healthy"}}
        with patch("docker_volume_activate._docker_text", side_effect=docker_text), \
                self.assertRaisesRegex(defaults.DiscoveryError, "frontend.*stopped"):
            defaults._validate_live_network(
                backend_id, frontend_id, "fullmag-master", 3197,
                frontend_required=False, expected_network="fullmag-master_fullmag",
            )
        for failed_state in (
            {"Running": False, "Status": "exited", "ExitCode": 137, "OOMKilled": False},
            {"Running": False, "Status": "exited", "ExitCode": 0, "OOMKilled": True},
        ):
            with self.subTest(frontend_state=failed_state):
                inspect[frontend_id]["State"] = failed_state
                with patch("docker_volume_activate._docker_text", side_effect=docker_text), \
                        self.assertRaisesRegex(defaults.DiscoveryError, "unexpected exit or OOM"):
                    defaults._validate_live_network(
                        backend_id, frontend_id, "fullmag-master", 3197,
                        frontend_required=False, expected_network="fullmag-master_fullmag",
                    )

    def test_discovered_activation_preserves_request_fence(self) -> None:
        pins = defaults.ScriptPins("a" * 32, "b" * 64, self.worktree, 3197)
        args = argparse.Namespace(
            repo_root=self.main, source_root=None, port=None,
            script=Path("examples/model.py"), request_id="stable-request",
        )
        with patch.object(defaults, "resolve_defaults", return_value=defaults.ScriptDefaults(self.worktree, 3197)), \
                patch.object(defaults, "_discover_pins", return_value=pins), \
                patch("docker_dev._require_native_windows", side_effect=AssertionError("legacy Windows gate")), \
                patch("docker_volume_activate.activate") as activate:
            defaults.activate_discovered(args)
        forwarded = activate.call_args.args[0]
        self.assertEqual(forwarded.attempt, "a" * 32)
        self.assertEqual(forwarded.config_sha256, "b" * 64)
        self.assertEqual(forwarded.request_id, "stable-request")
        self.assertEqual(forwarded.script, Path("examples/model.py"))

    def test_discovered_activation_forwards_cuda_trace_only_when_requested(self) -> None:
        pins = defaults.ScriptPins("a" * 32, "b" * 64, self.worktree, 3197)
        args = argparse.Namespace(
            repo_root=self.main, source_root=None, port=None,
            script=Path("examples/model.py"), request_id="stable-trace-request",
            cuda_trace=True,
        )
        with patch.object(defaults, "resolve_defaults", return_value=defaults.ScriptDefaults(self.worktree, 3197)), \
                patch.object(defaults, "_discover_pins", return_value=pins), \
                patch("docker_dev._require_native_windows", side_effect=AssertionError("legacy Windows gate")), \
                patch("docker_volume_activate.activate") as activate:
            defaults.activate_discovered(args)
        self.assertTrue(activate.call_args.args[0].cuda_trace)

        args = argparse.Namespace(
            repo_root=self.main, source_root=None, port=None,
            script=Path("examples/model.py"), request_id="stable-trace-request",
        )
        with patch.object(defaults, "resolve_defaults", return_value=defaults.ScriptDefaults(self.worktree, 3197)), \
                patch.object(defaults, "_discover_pins", return_value=pins), \
                patch("docker_dev._require_native_windows", side_effect=AssertionError("legacy Windows gate")), \
                patch("docker_volume_activate.activate") as activate:
            defaults.activate_discovered(args)
        self.assertFalse(activate.call_args.args[0].cuda_trace)

    def test_just_keeps_discovery_and_pinned_activation_as_distinct_routes(self) -> None:
        root = Path(__file__).resolve().parents[1]
        justfile = (root / "justfile").read_text(encoding="utf-8")
        shell = (root / "scripts" / "just_storage_shell.sh").read_text(encoding="utf-8")
        self.assertIn("docker-dev-script script source_root=\"\" port=\"\"", justfile)
        self.assertIn("docker-dev-script-pinned attempt config_sha256 source_root script", justfile)
        self.assertIn("script --script", shell)
        self.assertIn("activate-script --attempt", shell)


    def test_image_bootstrap_keeps_source_defaults_without_reading_host_storage(self):
        import bootstrap_docker_toolchain as bootstrap
        with patch.object(defaults, "_known_checkouts", return_value=self.known), \
                patch.object(defaults, "_read_dotenv", return_value={
                    "FULLMAG_SOURCE_ROOT": str(self.worktree),
                    "FULLMAG_PROJECT_STORAGE_ROOT": str(self.main / "missing-storage"),
                }), \
                patch.object(defaults, "_read_host_settings", side_effect=AssertionError("host storage read")) as host_settings, \
                patch.dict(os.environ, {}, clear=True), \
                patch("docker_dev_host.require_host"), \
                patch.object(bootstrap, "build", return_value={}) as build:
            self.assertEqual(bootstrap.main(["--repo-root", str(self.main), "--direct-development"]), 0)
        host_settings.assert_not_called()
        self.assertEqual(build.call_args.args[0], self.worktree)

    def test_up_and_toolchain_choose_the_same_configured_checkout(self):
        import docker_dev
        import bootstrap_docker_toolchain as bootstrap
        selected = defaults.ScriptDefaults(self.worktree, 32900)
        calls = Mock()
        with patch.object(defaults, "resolve_defaults", return_value=selected), \
                patch.object(docker_dev, "_require_native_windows"), \
                patch.object(docker_dev, "up", calls.up), \
                patch.object(docker_dev, "_refresh_workspace_archive", calls.archive):
            self.assertEqual(docker_dev.main(["--repo-root", str(self.main), "up"]), 0)
        args = calls.up.call_args.args[0]
        self.assertEqual((args.source_root, args.port), (self.worktree, 32900))
        self.assertEqual(calls.mock_calls, [
            call.up(args),
            call.archive(self.main, self.worktree),
        ])
        with patch.object(defaults, "resolve_defaults", return_value=selected) as source_defaults, \
                patch.object(docker_dev, "_require_native_windows"), \
                patch.object(bootstrap, "build", return_value={}) as build:
            self.assertEqual(bootstrap.main(["--repo-root", str(self.main), "--direct-development"]), 0)
        self.assertEqual(build.call_args.args[0], self.worktree)
        source_defaults.assert_called_once_with(self.main, include_host_settings=False)

    @unittest.skipUnless(os.name == "posix", "POSIX executable shell fixture")
    def test_shell_forwards_default_and_explicit_arguments_without_storage_writer(self):
        root = Path(__file__).resolve().parents[1]
        probe = Path(self.temp.name) / "python-probe"
        probe.write_text(f"#!{sys.executable}\nimport json, sys\n"
                         "if sys.argv[1:2] != ['-c']: print(json.dumps(sys.argv[1:]))\n")
        probe.chmod(0o700)
        prefix = f'python3 "{root}/scripts/docker_dev.py" --repo-root "{root}" '
        for body, expected in (
            ("up  --gpu-access 'auto'", ["up", "--gpu-access", "auto"]),
            ("up --port '32900' --gpu-access 'required' --source-root '/selected source' --script 'examples/a.py'",
             ["up", "--port", "32900", "--gpu-access", "required", "--source-root", "/selected source", "--script", "examples/a.py"]),
            ("script --script 'examples/a.py'", ["script", "--script", "examples/a.py"]),
            ("resume-volume --attempt '" + "a"*32 + "' --config-sha256 '" + "b"*64 + "' --source-root '/selected source' --port '3203'",
             ["resume-volume", "--attempt", "a"*32, "--config-sha256", "b"*64, "--source-root", "/selected source", "--port", "3203"]),
            ("resume-volume --attempt '" + "a"*32 + "' --config-sha256 '" + "b"*64 + "' --source-root '/selected source' --port '3203' --restart-backend --prestart-reconciliation '" + "c"*32 + "' --prestart-reconciliation-sha256 '" + "d"*64 + "'",
             ["resume-volume", "--attempt", "a"*32, "--config-sha256", "b"*64, "--source-root", "/selected source", "--port", "3203", "--restart-backend", "--prestart-reconciliation", "c"*32, "--prestart-reconciliation-sha256", "d"*64]),
        ):
            result = subprocess.run(["bash", str(root / "scripts/just_storage_shell.sh"), prefix + body],
                                    env={**os.environ, "FULLMAG_STORAGE_PYTHON": str(probe)},
                                    capture_output=True, text=True)
            self.assertEqual(result.returncode, 0, result.stderr)
            actual = json.loads(result.stdout)
            self.assertEqual(actual[3:], expected)
            self.assertNotIn("fullmag_storage.py", actual[0])

    @unittest.skipUnless(os.name == "posix", "POSIX executable shell fixture")
    def test_shell_refuses_partial_or_unpinned_prestart_continuations(self):
        root = Path(__file__).resolve().parents[1]
        probe = Path(self.temp.name) / "python-prestart-probe"
        probe.write_text(f"#!{sys.executable}\nimport sys\n"
                         "if sys.argv[1:2] != ['-c']: print('unexpected dispatch')\n")
        probe.chmod(0o700)
        prefix = (f'python3 "{root}/scripts/docker_dev.py" --repo-root "{root}" '
                  + "resume-volume --attempt '" + "a"*32 + "' --config-sha256 '" + "b"*64
                  + "' --source-root '/selected source' --port '3203'")
        pair = " --prestart-reconciliation '" + "c"*32 + "' --prestart-reconciliation-sha256 '" + "d"*64 + "'"
        for suffix in (pair, " --restart-backend --prestart-reconciliation '" + "c"*32 + "'",
                       " --restart-backend --prestart-reconciliation-sha256 '" + "d"*64 + "'",
                       " --restart-backend" + pair.replace("c"*32, "C"*32),
                       " --restart-backend" + pair + " --unknown",
                       " --restart-backend" + pair + "; echo bypass"):
            with self.subTest(suffix=suffix):
                result = subprocess.run(["bash", str(root / "scripts/just_storage_shell.sh"), prefix + suffix],
                                        env={**os.environ, "FULLMAG_STORAGE_PYTHON": str(probe)},
                                        capture_output=True, text=True)
                self.assertEqual(result.returncode, 2, result.stderr)
                self.assertEqual(result.stdout, "")

    def test_discovery_deduplicates_one_live_pair_and_uses_its_overridden_port(self):
        attempt = "a" * 32
        project = "fullmag-worktree-demo"
        image = "sha256:" + "c" * 64
        document = {"name": project, "services": {"frontend": {"ports": [{"published": "32900"}]}}}
        terminal = {"compose_project": project, "inputs": {
            "source_root": str(self.worktree), "image_id": image}}
        docs = {"development/current.json": {"attempt": attempt},
                "development/attempts/" + attempt + "/terminal.json": terminal,
                "development/attempts/" + attempt + "/compose.json": document}
        control = SimpleNamespace(project=project, volume="owned-control", shared_labels={"owner": "selected"}, read=Mock(side_effect=lambda path, **kw: docs[path]))
        config = {"services": {"fem-gpu-toolchain": {"build": {"args": {"FULLMAG_CUDA_BASE_IMAGE": image}}}}}
        with patch("docker_dev._require_native_windows", side_effect=AssertionError("legacy Windows gate")), \
                patch("docker_development_inputs.select_checkout", return_value=self.worktree), \
                patch("fullmag_storage.resolve_layout", return_value={}), \
                patch("docker_dev._compose_identity", return_value={"worktree_id": "demo"}), \
                patch.object(defaults, "toolchain_configuration", return_value=config), \
                patch.object(defaults, "BuildControl", return_value=control), \
                patch("docker_volume_activate._docker_text", return_value=json.dumps([{"Name": "owned-control", "Driver": "local", "Options": None, "Labels": {"owner": "selected"}}])), \
                patch.object(defaults, "_verified_original_attempts", return_value=[attempt]), \
                patch("docker_volume_activate._linked_runtime_terminals", return_value=[{}, {}]), \
                patch("docker_volume_activate._validate_running_group", return_value=("b" * 64, "f" * 64)), \
                patch.object(defaults, "_validate_live_network") as network:
            result = defaults._discover_pins(self.main, defaults.ScriptDefaults(self.worktree, 3197))
            self.assertEqual(result.port, 32900)
            self.assertEqual(result.attempt, attempt)
            self.assertEqual(network.call_args.args[-1], 32900)
            # The activation key belongs to the retained DEV group. A linked
            # iteration can replace the package without changing either service ID.
            live = {"phase": "iteration", "attempt": "e" * 32, "source_commit": "7" * 40,
                    "source_snapshot_sha256": "8" * 64, "backend_build_receipt_sha256": "9" * 64}
            with patch("docker_volume_activate._linked_runtime_terminals", return_value=[live]):
                linked = defaults._discover_pins(self.main, defaults.ScriptDefaults(self.worktree, 3197))
            self.assertEqual(linked.attempt, attempt)
            self.assertEqual(linked.backend_container_id, result.backend_container_id)
            self.assertEqual(linked.runtime.attempt, live["attempt"])
            self.assertEqual(linked.runtime.phase, "iteration")
            self.assertEqual(linked.runtime.source_commit, live["source_commit"])
            self.assertEqual(linked.runtime.source_snapshot_sha256, live["source_snapshot_sha256"])
            self.assertEqual(linked.runtime.backend_build_receipt_sha256, live["backend_build_receipt_sha256"])
            ambiguous = [live, dict(live, attempt="6" * 32)]
            with patch("docker_volume_activate._linked_runtime_terminals", return_value=ambiguous):
                old = defaults._discover_pins(self.main, defaults.ScriptDefaults(self.worktree, 3197))
            self.assertEqual(old.attempt, attempt)
            self.assertIsNone(old.runtime)
            digest = defaults.hashlib.sha256(defaults.canonical(document)).hexdigest()
            with patch.object(defaults, "_verified_original_attempts", side_effect=AssertionError("explicit pins must not rediscover another attempt")):
                pinned = defaults._discover_pins(
                    self.main, defaults.ScriptDefaults(self.worktree, 3197),
                    expected_attempt=attempt, expected_config_sha256=digest,
                )
                self.assertEqual(pinned, result)
                with self.assertRaises(defaults.DiscoveryError):
                    defaults._discover_pins(
                        self.main, defaults.ScriptDefaults(self.worktree, 3197),
                        expected_attempt=attempt, expected_config_sha256="0" * 64,
                    )
            with self.assertRaises(defaults.DiscoveryError):
                defaults._discover_pins(self.main, defaults.ScriptDefaults(self.worktree, 3197), requested_port=3197)
            control.read.reset_mock()
            with patch("docker_volume_activate._docker_text", side_effect=defaults.DiscoveryError("missing volume")):
                with self.assertRaisesRegex(defaults.DiscoveryError, "missing volume"):
                    defaults._discover_pins(self.main, defaults.ScriptDefaults(self.worktree, 3197))
            control.read.assert_not_called()


if __name__ == "__main__":
    unittest.main()
