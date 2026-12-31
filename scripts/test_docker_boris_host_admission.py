"""Interpreted BORIS host admission regressions; no Docker or solver execution."""
import hashlib
import json
import os
from pathlib import Path
import subprocess
import sys
import tempfile
from contextlib import ExitStack
from types import SimpleNamespace
import unittest
from unittest.mock import patch

import docker_boris_volume as producer
import docker_boris_reference as worker
import docker_dev
import docker_dev_host as host
import docker_nf_common_volume as scientific


class BorisHostAdmissionTests(unittest.TestCase):
    def exercise(self, controller, os_name, platform, exception, message):
        args = SimpleNamespace(profile="comparison", attempt="invalid", config_sha256="invalid",
            producer_attempt="invalid", producer_receipt_sha256="invalid", report_id="invalid")
        with ExitStack() as stack:
            stack.enter_context(patch.object(host, "os", SimpleNamespace(name=os_name)))
            stack.enter_context(patch.object(host.sys, "platform", platform))
            stack.enter_context(patch.object(docker_dev, "os", SimpleNamespace(name=os_name)))
            checkout = stack.enter_context(patch.object(docker_dev, "_select_source"))
            docker = stack.enter_context(patch.object(controller, "docker_capture"))
            control = stack.enter_context(patch.object(controller, "BuildControl"))
            with self.assertRaisesRegex(exception, message):
                controller.run(args)
            checkout.assert_not_called()
            docker.assert_not_called()
            control.assert_not_called()

    def test_linux_reaches_existing_pin_rejection_before_checkout_or_docker(self):
        for controller in (producer, scientific):
            with self.subTest(controller=controller.__name__):
                self.exercise(controller, "posix", "linux", producer.BuildControlError, "exact .*pins required")

    def test_windows_retains_pin_rejection_before_checkout_or_docker(self):
        for controller in (producer, scientific):
            with self.subTest(controller=controller.__name__):
                self.exercise(controller, "nt", "win32", producer.BuildControlError, "exact .*pins required")

    def test_unsupported_host_is_rejected_before_pin_validation_or_docker(self):
        for controller in (producer, scientific):
            with self.subTest(controller=controller.__name__):
                self.exercise(controller, "posix", "darwin", ValueError, "Windows and Linux/WSL hosts")


class BorisPrivateCacheTests(unittest.TestCase):
    @unittest.skipUnless(os.name == "posix", "guest receipt uses Linux descriptors")
    def test_worker_wire_bytes_match_file_and_refuse_redirected_attempt(self):
        with tempfile.TemporaryDirectory() as temporary:
            root = Path(temporary).resolve()
            token = "b"*32
            attempt = root/token
            attempt.mkdir()
            raw = b'{"state":"done"}\n'
            (attempt/"build-receipt.json").write_bytes(raw)
            script = producer.READ_RECEIPT.replace("/build/external-reference-boris", str(root))
            def read():
                return subprocess.run([sys.executable, "-B", "-c", script, token], capture_output=True, timeout=5)
            result = read()
            self.assertEqual(result.returncode, 0, result.stderr)
            self.assertEqual(result.stdout, raw)
            target = root/"outside"
            attempt.rename(target)
            attempt.symlink_to(target)
            self.assertNotEqual(read().returncode, 0)

    def test_attempt_cannot_overwrite_prior_boris_evidence(self):
        with tempfile.TemporaryDirectory() as temporary, patch.object(worker, "CONTROL", Path(temporary)):
            attempt = "a"*32
            path = worker.CONTROL/(attempt+".json")
            worker.publish_pointer(attempt, {"state":"prior"})
            with self.assertRaises((FileExistsError, ValueError)):
                worker.publish_pointer(attempt, {"state":"new"})
            self.assertEqual(json.loads(path.read_bytes()), {"state":"prior"})

    def test_control_and_private_receipt_pins_must_match_the_worker(self):
        attempt = "a"*32
        operation = {"root":"boris-reference/attempts/"+attempt, "receipt":{"attempt":attempt}}
        build = "/build/external-reference-boris/"+attempt
        value = {"state":"failed_resources_retained", "attempt_id":attempt}
        raw = producer.canonical(value)+b"\n"
        sha = hashlib.sha256(raw).hexdigest()
        pointer = {"schema":"fullmag.boris.volume-build-pointer.v2", "compose_project":"project",
                   "state":value["state"], "build_root":build, "build_receipt_sha256":sha,
                   "benchmark_executed":False, "physics_qualified":False}
        path = "verification/boris-volume-reference/"+attempt+".json"
        files = {path:producer.canonical(pointer)+b"\n"}
        cache = {"group_volume":"owned", "build_subpath":"private/backend", "volume_names":{"build":"owned"}}
        control = SimpleNamespace(project="project", read_bytes=lambda name, **_: files.get(name),
                                  write_bytes=files.__setitem__)
        producer.retain_worker_evidence(control, operation, cache, raw)
        receipt = operation["receipt"]
        self.assertEqual(receipt["worker_receipt_sha256"], sha)
        self.assertEqual(receipt["retained_control_sha256"][path], hashlib.sha256(files[path]).hexdigest())
        self.assertEqual(receipt["retained_control_sha256"][operation["root"]+"/producer-receipt.json"], sha)
        self.assertEqual(receipt["retained_build_receipt"], {
            "volume":"owned", "path":"private/backend/external-reference-boris/"+attempt+"/build-receipt.json",
            "sha256":sha})
        for key in ("state", "build_receipt_sha256", "compose_project", "build_root"):
            files[path] = producer.canonical({**pointer, key:"foreign"})
            with self.subTest(key=key), self.assertRaises(producer.BuildControlError):
                producer.retain_worker_evidence(control, operation, cache, raw)

    def test_copy_uses_the_same_build_subpath_as_backend(self):
        control = SimpleNamespace(helper_args=lambda *args, **kwargs:
            ["docker", "run", "--entrypoint", "sh", "helper"])
        for subpath in ("", "private/backend", "task/private/backend"):
            with self.subTest(subpath=subpath):
                cache = dict(volume_names=dict(build="selected-build"))
                if subpath:
                    cache.update(group_volume="selected-build", build_subpath=subpath)
                argv = producer.copy_args(control, "a"*32, cache)
                mount = argv[argv.index("--mount")+1]
                self.assertEqual(mount, "type=volume,src=selected-build,dst=/build,volume-nocopy" +
                    (",volume-subpath="+subpath if subpath else ""))
                self.assertEqual(argv[argv.index("--entrypoint")+1], "/usr/bin/python3")
                self.assertIn(producer.ASSET, argv)
                self.assertNotIn("--privileged", argv)

    def test_group_cache_never_falls_back_to_volume_root(self):
        control = SimpleNamespace(helper_args=lambda *args, **kwargs: [])
        for value in (None, "", "../backend", "/private/backend", "private//backend", "x,readonly"):
            with self.subTest(subpath=value), self.assertRaises(producer.BuildControlError):
                producer.copy_args(control, "a"*32, dict(group_volume="selected-build",
                    volume_names=dict(build="selected-build"), build_subpath=value))


if __name__ == "__main__":
    unittest.main()
