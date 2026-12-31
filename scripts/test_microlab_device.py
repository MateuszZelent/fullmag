"""Device enrollment never exposes CLI credentials via cmdline, disk, or diagnostics."""
import contextlib
import io
import os
from pathlib import Path
import subprocess
import sys
import tempfile
import unittest
from unittest import mock
from types import SimpleNamespace

sys.path.insert(0, str(Path(__file__).resolve().parent))
import microlab_device as device


class DeviceLoginTest(unittest.TestCase):
    token = b"synthetic-token-for-testing-only"

    def test_only_gui_launch_attempts_device_sign_in(self):
        import docker_dev

        with mock.patch("docker_dev_defaults.resolve_defaults", return_value=SimpleNamespace(
                source_root=Path.cwd(), port=3281)), \
             mock.patch.object(docker_dev, "up"), \
             mock.patch.object(docker_dev, "_refresh_workspace_archive"), \
             mock.patch.object(device, "activate_if_enrolled") as activate:
            base = ["--repo-root", str(Path.cwd()), "up"]
            self.assertEqual(docker_dev.main([*base, "--headless"]), 0)
            activate.assert_not_called()
            self.assertEqual(docker_dev.main(base), 0)
            self.assertEqual(docker_dev.main([*base, "--script", "examples/demo.py"]), 0)
            self.assertEqual(activate.call_count, 2)

    def test_verified_idle_restart_reattaches_profile_only_for_a_running_gui(self):
        import docker_dev

        with mock.patch("docker_volume_dev.restart_idle") as restart, \
             mock.patch.object(device, "activate_if_enrolled") as activate:
            base = ["--repo-root", str(Path.cwd()), "restart-idle-volume",
                    "--source-root", str(Path.cwd()), "--port", "3468",
                    "--attempt", "a" * 32, "--config-sha256", "b" * 64]
            self.assertEqual(docker_dev.main([*base, "--stop-only"]), 0)
            restart.return_value = {"state": "preview"}
            with contextlib.redirect_stdout(io.StringIO()):
                self.assertEqual(docker_dev.main([*base, "--preview-fenced-idle"]), 0)
            activate.assert_not_called()
            restart.return_value = None
            self.assertEqual(docker_dev.main(base), 0)
            activate.assert_called_once_with(restart.call_args.args[0])

    def test_only_local_profile_forget_is_sent_to_the_host(self):
        with mock.patch.object(subprocess, "run", return_value=SimpleNamespace(
                stdout=b'{"saved":false}', returncode=0)) as run:
            device._forget_profile("powershell.exe")
            self.assertEqual(run.call_args.kwargs["input"], b'{"op":"forget"}\n')
            self.assertIn("CurrentUser", run.call_args.args[0][-1])
            self.assertIn("Protect", run.call_args.args[0][-1])

    def test_explicit_enrollment_delegates_to_api_once(self):
        with mock.patch.object(device, "_grant") as grant:
            device.enroll(mock.Mock(), self.token)
            grant.assert_called_once()

    def test_malformed_token_never_touches_docker_or_vault(self):
        with mock.patch.object(device, "_verified_group") as verify:
            for bad in (b"", b"short", b"?" * 20, b"x" * 513, self.token + b"\n"):
                with self.assertRaises(device.DeviceError):
                    device.enroll(mock.Mock(), bad)
            verify.assert_not_called()

    def test_automatic_activation_never_reads_the_token_itself(self):
        with mock.patch.object(device, "_powershell", return_value=Path(sys.executable)), \
             mock.patch.object(device, "_connect_profile") as connect, mock.patch.object(device, "_grant") as grant:
            device.activate_if_enrolled(SimpleNamespace())
            connect.assert_called_once()
            grant.assert_not_called()

    def test_errors_cannot_echo_token_or_break_dev(self):
        with mock.patch.object(device, "_powershell", return_value=Path(sys.executable)), \
             mock.patch.object(device, "_connect_profile", side_effect=ValueError(self.token)), \
             contextlib.redirect_stderr(io.StringIO()) as err:
            device.activate_if_enrolled(SimpleNamespace())
            self.assertNotIn(self.token.decode(), err.getvalue())
            self.assertIn("MicroLab", err.getvalue())

    def test_docker_exec_is_port_bound_and_uses_stdin_only(self):
        group = SimpleNamespace(backend_healthy=True, frontend_running=True, terminal={"state": "succeeded",
                                "backend_container": "a" * 64, "frontend_container": "b" * 64}, frontend_id="b" * 64,
                                backend_id="a" * 64, port=3281, source_root=Path.cwd())
        # Only intercept the grant process. The host resolver may also run Git.
        routes = [("docker", ["docker", "--context", "desktop-linux"] if os.name == "nt" else ["docker"])]
        if sys.platform.startswith("linux"):
            routes.append(("podman", ["docker", "--host", f"unix:///run/user/{os.getuid()}/podman/podman.sock"]))
        for engine, prefix in routes:
            settings = {"FULLMAG_CONTAINER_ENGINE": engine}
            group.backend_healthy = True
            run = mock.Mock(return_value=SimpleNamespace(returncode=0))
            with self.subTest(engine=engine), mock.patch.dict(os.environ):
                os.environ.pop("DOCKER_CONTEXT", None)
                os.environ.pop("DOCKER_HOST", None)
                with mock.patch("microlab_profile_bridge.connect"), \
                     mock.patch.object(device, "_local_docker", return_value=True), \
                     mock.patch("docker_dev_up._discover_group", return_value=group), \
                     mock.patch("docker_dev_host.container_settings", return_value=settings), \
                     mock.patch.object(device, "subprocess", SimpleNamespace(run=run, DEVNULL=subprocess.DEVNULL)):
                    device._grant(SimpleNamespace(source_root=Path.cwd()), self.token)
                    command = run.call_args.args[0]
                    self.assertEqual(command[:command.index("exec")], prefix)
                    self.assertIn(group.backend_id, command)
                    self.assertIn("3281", command)
                    self.assertNotIn(self.token.decode(), str(command))
                    self.assertEqual(run.call_args.kwargs["input"], self.token)
                    self.assertIs(run.call_args.kwargs["stderr"], subprocess.DEVNULL)
                    group.backend_healthy = False
                    with self.assertRaises(device.DeviceError):
                        device._grant(SimpleNamespace(source_root=Path.cwd()), self.token)
                    self.assertEqual(run.call_count, 1)

    def test_automatic_profile_requires_a_verified_running_pair_after_a_failed_start(self):
        from docker_dev_up import DockerDevUpError

        original = {"state": "failed-confirmed"}
        group = SimpleNamespace(
            backend_healthy=True, frontend_running=True, terminal=original,
            backend_id="a" * 64, frontend_id="b" * 64, attempt="c" * 32,
            source_root=Path.cwd(), backend={"Image": "sha256:" + "d" * 64},
            config_sha256="e" * 64, control=object(),
        )
        linked = {"state": "succeeded", "backend_container": group.backend_id,
                  "frontend_container": group.frontend_id}
        args = SimpleNamespace(source_root=Path.cwd())
        with mock.patch.object(device, "_local_docker", return_value=True), \
                mock.patch("docker_dev_up._discover_group", return_value=group), \
                mock.patch("docker_volume_activate._linked_runtime_terminals") as verified, \
                mock.patch("microlab_profile_bridge.connect") as connect:
            verified.return_value = [linked]
            self.assertIs(device._connect_profile(args), group)
            verified.assert_called_once_with(
                group.control, group.attempt, original, source_root=str(group.source_root),
                image=group.backend["Image"], config_sha256=group.config_sha256)
            connect.assert_called_once_with(group, device._powershell())
            connect.reset_mock()
            for receipts in ([], [{**linked, "frontend_container": "f" * 64}],
                             [{**linked, "backend_container": "f" * 64}]):
                verified.return_value = receipts
                with self.assertRaises((DockerDevUpError, device.DeviceError)):
                    device._connect_profile(args)
            verified.return_value = [linked]
            with self.assertRaises(device.DeviceError):
                device._connect_profile(SimpleNamespace(source_root=Path.cwd().parent))
            group.terminal = {"state": "starting-services"}
            with self.assertRaises((DockerDevUpError, device.DeviceError)):
                device._connect_profile(args)
            connect.assert_not_called()

    def test_refuses_remote_docker_before_secret_handoff(self):
        with mock.patch.dict(os.environ, {"DOCKER_HOST": "ssh://example.invalid"}), \
             mock.patch.object(subprocess, "run") as run:
            with self.assertRaises(device.DeviceError):
                device._grant(SimpleNamespace(), self.token)
            run.assert_not_called()

    def test_helper_leaves_grant_storage_to_the_api(self):
        import http.client
        import json

        handle = "deadbeef-0000-4000-8000-0123456789ab"
        with tempfile.TemporaryDirectory() as tmp, \
             mock.patch.object(http.client, "HTTPConnection") as connect, \
             mock.patch.object(sys, "argv", ["-c", "3281"]), \
             mock.patch.object(sys, "stdin", io.TextIOWrapper(io.BytesIO(self.token))):
            response = connect.return_value.getresponse.return_value
            response.status = 200
            response.read.return_value = json.dumps({"session_handle": handle, "access_token": "must-not-persist"}).encode()
            exec(device._INSTALL.replace("/dev/shm/", tmp + "/"), {})
            self.assertEqual(connect.call_args.args, ("127.0.0.1", 8081))
            self.assertEqual(list(Path(tmp).iterdir()), [])
            body = json.loads(connect.return_value.request.call_args.args[2])
            self.assertEqual(body["remember_on_host"], True)
            self.assertNotEqual(body.get("cli_token"), "must-not-persist")
