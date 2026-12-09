import copy
import json
import unittest
from types import SimpleNamespace
from unittest.mock import patch

from docker_build_control import BuildControl, BuildControlError, control_read_script
from docker_compose_identity import source_labels


class PendingNamespaceReadTests(unittest.TestCase):
    def setUp(self):
        self.identifier = "c" * 64
        image_id = "sha256:" + "d" * 64
        identity = {"project_name": "fullmag-worktree-test", "worktree_id": "test", "project_id": "project",
                    "checkout_kind": "worktree"}
        with patch("docker_control_namespace.resolve_namespace"):
            self.control = BuildControl(identity, image_id)
        self.image = {"Id": image_id, "Config": {"Env": ["PATH=/bin", "NVIDIA_VISIBLE_DEVICES=all"],
                                                 "Labels": {"image.label": "1"}}}
        labels = {**self.image["Config"]["Labels"], **self.control.labels, **source_labels(identity),
                  "com.docker.compose.project": self.control.project, "com.docker.compose.service": "build-control"}
        stamp = "0001-01-01T00:00:00Z"
        self.row = {"Id": self.identifier, "Image": image_id, "RestartCount": 0, "ExecIDs": None,
                    "Created": "2026-12-09T18:47:05.621387024Z", "State": {"Status": "created", "Running": False,
                    "Paused": False, "Restarting": False, "OOMKilled": False, "Dead": False, "Pid": 0, "ExitCode": 0,
                    "Error": "", "StartedAt": stamp, "FinishedAt": stamp},
                    "Config": {"Hostname": self.identifier[:12], "User": "65532:65532", "Image": image_id,
                        "Entrypoint": ["/bin/bash"], "Cmd": ["-euo", "pipefail", "-c",
                        control_read_script("/control/namespaces/current.json")], "Labels": labels,
                        "OpenStdin": True, "Tty": False, "Env": ["PATH=/bin", "NVIDIA_VISIBLE_DEVICES=void"]},
                    "HostConfig": {"Mounts": [{"Type": "volume", "Source": self.control.volume, "Target": "/control",
                        "VolumeOptions": {"NoCopy": True}}], "CapDrop": ["ALL"],
                        "SecurityOpt": ["no-new-privileges:true"], "NetworkMode": "none", "IpcMode": "private",
                        "Privileged": False, "Runtime": "runc", "PidsLimit": 32, "Memory": 64 * 1024**2,
                        "NanoCpus": 250000000, "ReadonlyRootfs": True, "AutoRemove": True,
                        "RestartPolicy": {"Name": "no", "MaximumRetryCount": 0}},
                    "Mounts": [{"Type": "volume", "Name": self.control.volume, "Driver": "local",
                                "RW": True, "Destination": "/control"}]}
        self.row.update(Path="/bin/bash", Args=self.row["Config"]["Cmd"])

    def test_explicit_read_is_not_a_standalone_archive_authority(self):
        from docker_control_namespace_reader import option
        args = SimpleNamespace(pending_namespace_read=self.identifier, fresh_state=True,
                               attempt="a" * 32, config_sha256="b" * 64)
        for field in ("held_fem_study_plan_sha256", "drained_writer_stop_sha256"):
            setattr(args, field, "9" * 64)
            self.assertEqual(option(args, retire_only=True), self.identifier)
            with self.assertRaises(BuildControlError):
                option(args, retire_only=False)
            delattr(args, field)
        with self.assertRaises(BuildControlError):
            option(args, retire_only=True)
        args.held_fem_study_plan_sha256 = args.drained_writer_stop_sha256 = "9" * 64
        with self.assertRaises(BuildControlError):
            option(args, retire_only=True)

    def test_resolution_consumes_original_bytes_without_launching_another_registry_read(self):
        from docker_control_namespace import resolve_namespace
        volume = {"Name": self.control.volume, "Driver": "local", "Options": None, "Labels": self.control.shared_labels}
        with patch("docker_control_namespace.docker_capture", return_value=SimpleNamespace(
                returncode=0, stdout=json.dumps([volume]).encode())), \
                patch("docker_control_namespace_reader.complete", return_value=None) as consume, \
                patch("docker_control_namespace._raw", side_effect=AssertionError("duplicate read")):
            resolve_namespace(self.control, pending_reader=self.identifier)
            consume.assert_called_once_with(self.control, self.identifier)

    def test_exact_original_command_and_local_private_role(self):
        from docker_control_namespace_reader import reader_plan
        proof = reader_plan(self.control, self.identifier, self.image, self.row)
        self.assertEqual(proof["container_id"], self.identifier)
        self.assertEqual(proof["volume"], self.control.volume)
        cases = [("Config", "Cmd", ["sh"]), ("Config", "Env", ["BASH_ENV=/control/arbitrary"]),
                 ("Config", "Entrypoint", ["/bin/sh"]), ("Config", "Healthcheck", {"Test": ["CMD", "sh"]}),
                 ("Config", "Labels", {}), ("HostConfig", "Mounts", []), ("HostConfig", "Binds", ["/:/host"]),
                 ("HostConfig", "AutoRemove", False), ("HostConfig", "CapAdd", ["SYS_ADMIN"]),
                 ("State", "StartedAt", self.row["Created"]), ("State", "Pid", 7)]
        for section, key, value in cases:
            row = copy.deepcopy(self.row)
            row[section][key] = value
            with self.subTest(section=section, key=key), self.assertRaises(BuildControlError):
                reader_plan(self.control, self.identifier, self.image, row)

    def test_two_matching_inspections_one_original_read_and_verified_absence(self):
        import docker_control_namespace_reader as reader
        def result(code=0, stdout=b"", stderr=b""):
            return SimpleNamespace(returncode=code, stdout=stdout, stderr=stderr)
        for code, body, expected in [(44, b"", None), (0, b'{"a":1}\n', b'{"a":1}\n')]:
            runs = [result(stdout=json.dumps([self.image]).encode()), result(stdout=json.dumps([self.row]).encode()),
                    result(stdout=json.dumps([self.row]).encode()), result(code, body)]
            with patch.object(reader, "docker_capture", side_effect=runs) as call, \
                    patch.object(reader, "_confirm_removed") as absent:
                self.assertEqual(reader.complete(self.control, self.identifier), expected)
                self.assertEqual([x.args[:1] for x in call.call_args_list], [("image",), ("inspect",), ("inspect",), ("start",)])
                self.assertEqual(call.call_args_list[-1].args, ("start", "--attach", self.identifier))
                absent.assert_called_once_with(self.identifier, code)
        other = dict(self.row, Id="e" * 64)
        runs = [result(stdout=json.dumps([value]).encode()) for value in (self.image, self.row, other)]
        with patch.object(reader, "docker_capture", side_effect=runs) as call, self.assertRaises(BuildControlError):
            reader.complete(self.control, self.identifier)
        self.assertNotIn(("start",), [x.args[:1] for x in call.call_args_list])

    def test_auto_remove_can_be_in_progress_after_the_attached_reader_exits(self):
        import docker_control_namespace_reader as reader
        row = dict(self.row, State={"Status": "removing", "Running": False, "ExitCode": 44})
        observed = SimpleNamespace(returncode=0, stdout=json.dumps([row]).encode())
        missing = SimpleNamespace(returncode=1, stdout=b"")
        with patch.object(reader, "docker_capture", side_effect=[observed, missing]), \
                patch.object(reader.time, "sleep"), patch("docker_volume_fresh_runtime._assert_exact_absence") as absent:
            reader._confirm_removed(self.identifier, 44)
            absent.assert_called_once_with(self.identifier, "original namespace reader")
