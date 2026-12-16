"""The local Docker relay never publishes a network port or logs its payload."""
from pathlib import Path
import errno
import json
import os
import socket
import select
import subprocess
import sys
import tempfile
import unittest
from unittest import mock

sys.path.insert(0, str(Path(__file__).resolve().parent))
import microlab_device as device


class BridgeTest(unittest.TestCase):
    def test_wsl_retries_only_an_unrecognized_executable_with_the_same_pipes(self):
        import microlab_profile_bridge as bridge

        shell = Path("/mnt/c/Windows/System32/WindowsPowerShell/v1.0/powershell.exe")
        start = mock.Mock(side_effect=[OSError(errno.ENOEXEC, "not recognized"), "started"])
        pipes = {"stdin": subprocess.PIPE, "stdout": subprocess.PIPE, "close_fds": True}
        with mock.patch.object(bridge, "_wsl_interop_available", return_value=True):
            self.assertEqual(bridge.launch_profile(start, shell, **pipes), "started")
        direct, retry = start.call_args_list
        self.assertEqual(direct.kwargs, pipes)
        self.assertEqual(retry.kwargs, {**pipes, "executable": "/init"})
        self.assertEqual(retry.args[0], [str(shell), str(shell), shell.name, *direct.args[0][1:]])

    def test_does_not_retry_on_denied_access_or_without_wsl_interop(self):
        import microlab_profile_bridge as bridge

        for code, available in [(errno.EACCES, True), (errno.ENOEXEC, False)]:
            start = mock.Mock(side_effect=OSError(code, "unavailable"))
            with mock.patch.object(bridge, "_wsl_interop_available", return_value=available):
                with self.assertRaises(OSError):
                    bridge.launch_profile(start, device._powershell())
            start.assert_called_once()

    def test_selects_verified_gui_before_opening_any_profile(self):
        with mock.patch.object(device, "_powershell", return_value=Path(sys.executable)), \
             mock.patch.object(device, "_verified_group", side_effect=device.DeviceError), \
             mock.patch.object(subprocess, "Popen") as start:
            with self.assertRaises(device.DeviceError):
                device._connect_profile(object())
            start.assert_not_called()

    @unittest.skipUnless(sys.platform.startswith("linux"), "the backend runs Linux")
    def test_only_the_pinned_api_process_can_read_the_pipe(self):
        from microlab_profile_bridge import serve
        import inspect
        import time

        with tempfile.TemporaryDirectory() as root:
            script = inspect.getsource(serve) + f"\nraise SystemExit(serve({root!r}, {os.getpid()}, 3281))"
            p = subprocess.Popen([sys.executable, "-I", "-B", "-c", script, "3281"],
                                 stdin=subprocess.PIPE, stdout=subprocess.PIPE, stderr=subprocess.PIPE)
            try:
                endpoint = Path(root) / "fullmag-profile.sock"
                for _ in range(100):
                    if endpoint.exists() or p.poll() is not None:
                        break
                    time.sleep(.025)
                self.assertTrue(endpoint.is_socket())
                self.assertEqual(endpoint.stat().st_mode & 0o777, 0o600)
                foreign = subprocess.run([sys.executable, "-c",
                    "import socket, sys; s=socket.socket(socket.AF_UNIX); s.connect(sys.argv[1]); "
                    "s.sendall(b'{}\\n'); assert not s.recv(64)", str(endpoint)],
                    capture_output=True, timeout=4)
                self.assertEqual(foreign.stdout, b"")
                with socket.socket(socket.AF_UNIX) as s:
                    s.settimeout(4)
                    s.connect(str(endpoint))
                    s.sendall(b'{"op":"configure","port":3282}\n')
                    self.assertEqual(json.loads(s.recv(512)), {"error": "unavailable"})
                self.assertFalse(select.select([p.stdout], [], [], .1)[0])
                with socket.socket(socket.AF_UNIX) as s:
                    s.settimeout(4)
                    s.connect(str(endpoint))
                    s.sendall(b'{"op":"status"}\n')
                    self.assertTrue(select.select([p.stdout], [], [], 4)[0])
                    self.assertEqual(json.loads(p.stdout.readline()), {"op": "status"})
                    p.stdin.write(b'{"enabled":true}\n')
                    p.stdin.flush()
                    self.assertEqual(json.loads(s.recv(512)), {"enabled": True})
                p.stdin.close()
                self.assertEqual(p.wait(timeout=4), 0)
                self.assertEqual(p.stderr.read(), b"")
            finally:
                if p.poll() is None:
                    p.terminate()
                p.wait(timeout=3)
                for stream in (p.stdin, p.stdout, p.stderr):
                    stream.close()
