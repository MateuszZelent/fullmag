"""Exercise the generated guest admission code against a synthetic procfs only."""
import ast
import hashlib
import json
from pathlib import PurePosixPath
import re
import stat
from types import SimpleNamespace
import unittest
from unittest.mock import patch

import docker_volume_stop_diagnostic as stop
from docker_build_control import BuildControlError
import microlab_profile_bridge as bridge


PORT, API, RELAY, PROBE = 3397, 99, 110, 125
PYTHON = "/usr/local/bin/python3.13"
SOCKET = "/dev/shm/fullmag-profile.sock"
LOCK = SOCKET + ".lock"


def relay_argv():
    # Obtain the actual launcher's bytes, including -I and the final NUL.
    group = SimpleNamespace(backend_id="b" * 64, port=PORT)
    with patch.object(bridge, "docker_argv", side_effect=lambda *v: list(v)), \
            patch.object(bridge, "launch_profile"), patch.object(bridge.subprocess, "Popen") as launch:
        launch.return_value.wait.return_value = 0
        bridge.connect(group, "unused")
    return [v.encode() for v in launch.call_args.args[0][3:]] + [b""]


def node(kind, inode, mode=0o600):
    return SimpleNamespace(st_mode=kind | mode, st_dev=42, st_ino=inode, st_uid=65532, st_nlink=1)


class DiagnosticRelayTests(unittest.TestCase):
    def test_stop_refuses_unsettled_v4_before_destroying_original_namespaces(self):
        from pathlib import Path
        import tempfile

        with tempfile.TemporaryDirectory() as raw:
            root = Path(raw)
            slot = root / ("resource-" + "0" * 64)
            slot.mkdir()
            owner = slot / "owner.v2.json"
            def read(path, label):
                return Path(path).read_bytes()
            def parse(data, label):
                return json.loads(data)
            owner.write_text(json.dumps({"schema_version": "fullmag.accepted_worker_supervisor_slot.v3"}))
            stop._assert_no_retained_observed_exit(root, read, parse)
            evidence = slot / "worker-exit-observation.v1.json"
            evidence.touch()
            with self.assertRaisesRegex(RuntimeError, "observed worker exit"):
                stop._assert_no_retained_observed_exit(root, read, parse)
            evidence.unlink()
            owner.write_text(json.dumps({"schema_version": "fullmag.accepted_worker_supervisor_slot.v4"}))
            with self.assertRaisesRegex(RuntimeError, "observed worker exit"):
                stop._assert_no_retained_observed_exit(root, read, parse)
            owner.unlink()
            slot.rmdir()
            stop._assert_no_retained_observed_exit(root, read, parse)

    def setUp(self):
        self.rows = {1: {}, 7: {}, API: {"ppid": 7}, PROBE: {"exe": PYTHON},
                     RELAY: {"pid": RELAY, "exe": PYTHON, "ppid": 0, "argv": relay_argv()}}
        self.links = {"/proc/110/fd/3": LOCK, "/proc/110/fd/4": "socket:[12345]"}
        self.files = {
            "/proc/110/net/unix": b"Num RefCount Protocol Flags Type St Inode Path\n"
                b"0: 00000002 00000000 00010000 0001 01 12345 /dev/shm/fullmag-profile.sock\n",
            "/proc/110/fdinfo/3": b"ino:\t20\nlock:\t1: FLOCK  ADVISORY  WRITE 110 00:2a:20 0 EOF\n",
        }
        for pid, ppid, start in ((API, 7, 89), (RELAY, 0, 100)):
            self.files[f"/proc/{pid}/status"] = b"Uid:\t65532\t65532\t65532\t65532\n"
            self.files[f"/proc/{pid}/stat"] = (
                f"{pid} (python) S {ppid} " + "0 " * 17 + f"{start} 0\n"
            ).encode()
        self.stats = {
            PYTHON: node(stat.S_IFREG, 10, 0o755), "/proc/110/exe": node(stat.S_IFREG, 10, 0o755),
            SOCKET: node(stat.S_IFSOCK, 19), LOCK: node(stat.S_IFREG, 20),
            "/proc/110/fd/3": node(stat.S_IFREG, 20), "/proc/110/fd/4": node(stat.S_IFSOCK, 12345),
        }
        case = self

        class FakePath(PurePosixPath):
            def read_bytes(self):
                return case.files[str(self)]

            def stat(self):
                return case.stats[str(self)]

            lstat = stat

            def iterdir(self):
                case.assertEqual(str(self), "/proc/110/fd")
                return map(FakePath, case.links)

            def resolve(self, strict):
                case.assertTrue(strict)
                return FakePath({"/usr/local/bin/python3": PYTHON, "/dev/shm": "/dev/shm"}[str(self)])

        self.scope = dict(hashlib=hashlib, re=re, stat=stat, Path=FakePath,
                          os=SimpleNamespace(getuid=lambda: 65532, geteuid=lambda: 65532,
                                             major=lambda d: 0, minor=lambda d: d,
                                             readlink=lambda p: self.links[str(p)]))

    def run_check(self, port=PORT):
        guest = ast.parse(stop._probe_script(port=port))
        compile(guest, "diagnostic-probe", "exec")
        # Execute only the embedded admission helper, never the live probe.
        selected = [s for s in guest.body if
                    (isinstance(s, ast.FunctionDef) and s.name == "_profile_relay_identity") or
                    (isinstance(s, ast.Assign) and isinstance(s.targets[0], ast.Name)
                     and s.targets[0].id in {"PROFILE_PORT", "PROFILE_ARGV"})]
        exec(compile(ast.Module(body=selected, type_ignores=[]), "relay", "exec"), self.scope)
        return self.scope["_profile_relay_identity"](
            self.rows, 7, API, PROBE, self.scope["PROFILE_PORT"], self.scope["PROFILE_ARGV"])

    def test_exact_bridge_and_independent_vfs_and_listener_inodes(self):
        proof = self.run_check()
        self.assertEqual((proof["pid"], proof["port"], proof["start_ticks"]), (RELAY, PORT, 100))
        self.assertEqual((proof["socket_inode"], proof["listener_inode"], proof["lock_inode"]),
                         (19, 12345, 20))
        self.assertEqual(proof["argv_sha256"], hashlib.sha256(b"\0".join(relay_argv())).hexdigest())

    def test_no_relay_needs_no_socket_and_unpinned_callers_stay_strict(self):
        with self.assertRaises(RuntimeError):
            self.run_check(None)
        del self.rows[RELAY]
        self.stats.clear()
        self.assertIsNone(self.run_check())
        self.assertIsNone(self.run_check(None))
        del self.rows[API]
        with self.assertRaises(RuntimeError):
            self.run_check()

    def test_refuse_extra_process_or_wrong_command_parent_executable_and_port(self):
        for port in (None, PORT + 1):
            with self.subTest(port=port), self.assertRaises(RuntimeError):
                self.run_check(port)
        for port in (True, "3397", 0, 65536):
            with self.subTest(port=port), self.assertRaises(BuildControlError):
                stop._probe_script(port=port)
        with patch.dict(self.rows, {111: self.rows[RELAY]}), self.assertRaises(RuntimeError):
            self.run_check()
        argv = self.rows[RELAY]["argv"]
        for change in ({"ppid": 1}, {"exe": "/tmp/python3.13"}, {"argv": argv[:-1]},
                       {"argv": argv[:4] + [argv[4] + b" ", b""]}, {"argv": argv[:1] + argv[2:]}):
            with self.subTest(change=list(change)), patch.dict(self.rows[RELAY], change), \
                    self.assertRaises(RuntimeError):
                self.run_check()

    def test_refuse_unowned_or_unbound_socket_lock_and_reused_process(self):
        net, lock = "/proc/110/net/unix", "/proc/110/fdinfo/3"
        for path, value in (
            (net, self.files[net].replace(b"00010000", b"00000000")),
            (net, self.files[net] * 2), (net, self.files[net].replace(b"12345", b"11111")),
            (lock, b"ino: 20\n"), (lock, self.files[lock].replace(b"WRITE 110", b"WRITE 99")),
            (lock, self.files[lock].replace(b"2a:20", b"2a:19")),
            ("/proc/110/status", b"Uid: 65532 0 65532 65532\n"), ("/proc/99/status", b"Uid: 0 0 0 0\n"),
            ("/proc/110/stat", self.files["/proc/110/stat"].replace(b"100 ", b"88 ")),
        ):
            with self.subTest(path=path), patch.dict(self.files, {path: value}), self.assertRaises(RuntimeError):
                self.run_check()
        for path, value in ((SOCKET, node(stat.S_IFLNK, 19)), (LOCK, node(stat.S_IFREG, 20, 0o666)),
                            ("/proc/110/exe", node(stat.S_IFREG, 11)),
                            ("/proc/110/fd/3", node(stat.S_IFREG, 21)),
                            ("/proc/110/fd/4", node(stat.S_IFSOCK, 12346))):
            with self.subTest(path=path), patch.dict(self.stats, {path: value}), self.assertRaises(RuntimeError):
                self.run_check()

    def test_compare_every_relay_pin_but_not_the_transient_probe_pid(self):
        proof = self.run_check()
        first = {"profile_relay": proof, "process_ids": [1, 7, API, PROBE, RELAY]}
        stop._verify_same_profile_relay(first, {**first, "process_ids": [1, 7, API, PROBE + 1, RELAY]})
        stop._verify_same_profile_relay({}, {"profile_relay": None})
        with self.assertRaises(BuildControlError):
            stop._verify_same_profile_relay({}, first)
        with self.assertRaises(BuildControlError):
            stop._verify_same_profile_relay(first, {})
        for field in proof:
            with self.subTest(field=field), self.assertRaises(BuildControlError):
                stop._verify_same_profile_relay(first, {"profile_relay": {**proof, field: None}})

    def test_host_accepts_only_complete_proof_for_the_pinned_group_and_inventory(self):
        proof = self.run_check()
        original = {"schema": "fullmag.docker-api-diagnostic-stop-probe.v1", "api_pid": API,
                    "profile_relay": proof, "process_ids": [1, 7, API, PROBE, RELAY]}

        def capture(payload, port=PORT):
            output = SimpleNamespace(stdout=json.dumps(payload).encode())
            with patch.object(stop, "docker_capture", return_value=output):
                return stop._probe_backend("b" * 64, port=port)

        self.assertEqual(capture(original), original)
        without = {**original, "process_ids": [1, 7, API, PROBE], "profile_relay": None}
        self.assertEqual(capture(without, None), without)
        for port in (None, PORT + 1):
            with self.assertRaises(BuildControlError):
                capture(original, port)
        for invalid in ({"profile_relay": None}, {"process_ids": [1, 7, API, PROBE, PROBE]},
                        {"api_pid": 7}, {"profile_relay": {**proof, "uid": 0}},
                        {"profile_relay": {**proof, "argv_sha256": "a" * 64}},
                        {"profile_relay": {k: v for k, v in proof.items() if k != "lock_inode"}}):
            with self.subTest(field=next(iter(invalid))), self.assertRaises(BuildControlError):
                capture({**original, **invalid})

    def test_relay_cannot_impersonate_supervisor_for_pending_cgroup(self):
        backend = {"Id": "b" * 64, "Image": "i", "Config": {"Labels": {"com.docker.compose.project": "p"}}}
        before = {"failed_owner": {"state": "failed"}, "probe": {"process_ids": [1, 7, API, PROBE, RELAY]},
                  "process_receipt": {"api_pid": API}}
        pins = {"container_id": backend["Id"], "compose_project": "p"}
        for pid in (RELAY, PROBE):
            proof = {"request": {**pins, "pid": pid, "nonce": "a" * 32}, "cgroup_not_ready": True,
                     "stale_ready": {**pins, "image_id": "i"}}
            with patch.object(stop, "docker_capture", return_value=SimpleNamespace(stdout=json.dumps(proof).encode())), \
                    self.assertRaises(BuildControlError):
                stop._failed_iteration_runtime_probe(backend, before)
