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

    def test_powershell_uses_current_user_and_stdin_only(self):
        with mock.patch.object(device, "_powershell", return_value="powershell.exe"), \
             mock.patch.object(subprocess, "run", return_value=SimpleNamespace(stdout=b"encrypted\n", returncode=0)) as run:
            self.assertEqual(device._vault("save", self.token), b"encrypted")
            self.assertNotIn(self.token.decode(), str(run.call_args.args))
            self.assertNotIn(self.token.decode(), str(run.call_args.kwargs.get("env")))
            self.assertEqual(run.call_args.kwargs["input"], self.token)
            self.assertIn("CurrentUser", run.call_args.args[0][-1])
            self.assertIn("Protect", run.call_args.args[0][-1])

    def test_explicit_enrollment_verifies_before_persisting(self):
        with mock.patch.object(device, "_grant", side_effect=device.DeviceError), \
             mock.patch.object(device, "_vault") as vault:
            with self.assertRaises(device.DeviceError):
                device.enroll(mock.Mock(), self.token)
            vault.assert_not_called()
        with mock.patch.object(device, "_grant") as grant, mock.patch.object(device, "_vault") as vault:
            device.enroll(mock.Mock(), self.token)
            grant.assert_called_once()
            vault.assert_called_once_with("save", self.token)

    def test_malformed_token_never_touches_docker_or_vault(self):
        with mock.patch.object(device, "_grant") as grant, mock.patch.object(device, "_vault") as vault:
            for bad in (b"", b"short", b"?" * 20, b"x" * 513, self.token + b"\n"):
                with self.assertRaises(device.DeviceError):
                    device.enroll(mock.Mock(), bad)
            grant.assert_not_called()
            vault.assert_not_called()

    def test_automatic_activation_is_optional_and_silent_without_enrollment(self):
        with mock.patch.object(device, "_vault", return_value=b"") as vault, \
             mock.patch.object(device, "_grant") as grant:
            device.activate_if_enrolled(SimpleNamespace())
            vault.assert_called_once_with("load")
            grant.assert_not_called()

    def test_errors_cannot_echo_token_or_break_dev(self):
        with mock.patch.object(device, "_vault", return_value=self.token), \
             mock.patch.object(device, "_grant", side_effect=ValueError(self.token)), \
             contextlib.redirect_stderr(io.StringIO()) as err:
            device.activate_if_enrolled(SimpleNamespace())
            self.assertNotIn(self.token.decode(), err.getvalue())
            self.assertIn("MicroLab", err.getvalue())

    def test_docker_exec_is_port_bound_and_uses_stdin_only(self):
        group = SimpleNamespace(backend_healthy=True, frontend_running=True, terminal={"state": "succeeded",
                                "backend_container": "a" * 64, "frontend_container": "b" * 64}, frontend_id="b" * 64,
                                backend_id="a" * 64, port=3281, source_root=Path.cwd())
        with mock.patch.object(device, "_local_docker", return_value=True), \
             mock.patch("docker_dev_up._discover_group", return_value=group), \
             mock.patch.object(subprocess, "run", return_value=SimpleNamespace(returncode=0)) as run:
            device._grant(SimpleNamespace(source_root=Path.cwd()), self.token)
            command = run.call_args.args[0]
            self.assertIn(group.backend_id, command)
            self.assertIn("3281", command)
            self.assertNotIn(self.token.decode(), str(command))
            self.assertEqual(run.call_args.kwargs["input"], self.token)
            self.assertIs(run.call_args.kwargs["stderr"], subprocess.DEVNULL)
            group.backend_healthy = False
            with self.assertRaises(device.DeviceError):
                device._grant(SimpleNamespace(source_root=Path.cwd()), self.token)
            self.assertEqual(run.call_count, 1)

    def test_refuses_remote_docker_before_secret_handoff(self):
        with mock.patch.dict(os.environ, {"DOCKER_HOST": "ssh://example.invalid"}), \
             mock.patch.object(subprocess, "run") as run:
            with self.assertRaises(device.DeviceError):
                device._grant(SimpleNamespace(), self.token)
            run.assert_not_called()

    def test_helper_retains_only_handle_in_memory_filesystem(self):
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
            (receipt,) = Path(tmp).iterdir()
            self.assertEqual(json.loads(receipt.read_bytes()), {"port": 3281, "handle": handle})
            if os.name != "nt":
                self.assertEqual(receipt.stat().st_mode & 0o777, 0o600)
