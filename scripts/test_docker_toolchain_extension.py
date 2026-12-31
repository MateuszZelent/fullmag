"""A private extension must be the exact final layer of the selected recipe."""
import copy
import hashlib
from pathlib import Path
import unittest
from unittest.mock import Mock, patch

from docker_build_control import BuildControlError, build_input_digest
import docker_toolchain_extension as ext


class ExtensionTests(unittest.TestCase):
    def setUp(self):
        self.repo = Path(__file__).resolve().parents[1]
        self.control = Mock(project="own", volume="control")
        self.attempt = "a" * 32
        self.parent = "sha256:" + "1" * 64
        self.layers = ["sha256:" + "2" * 64, "sha256:" + "3" * 64]
        self.alias = "fullmag/own-base:sha-" + "1" * 64
        self.image = dict(Id=self.parent, Os="linux", Architecture="amd64",
                          Config=dict(Labels={"com.docker.compose.project": "own"}),
                          RootFS={"Layers": self.layers})
        raw = (self.repo / ext.FULL).read_bytes()
        manifest = [{"path": ext.FULL, "sha256": hashlib.sha256(raw).hexdigest()},
                    {"path": "compose.toolchain.yaml", "sha256": "8" * 64}]
        self.source = dict(source_inputs=manifest, build_args={"CUDA": "89-real"}, target="fem-gpu-dev")
        old = copy.deepcopy(self.source)
        prefix, _ = raw.split(b"# The CPU MPI contract ", 1)
        old["source_inputs"][0]["sha256"] = hashlib.sha256(prefix + b'CMD ["sleep", "infinity"]\n').hexdigest()
        self.previous = dict(schema="fullmag.docker-build-operation.v1", phase="toolchain", state="succeeded",
                             attempt=self.attempt, compose_project="own", control_volume="control",
                             inputs=old, source_digest=build_input_digest(old), image_id=self.parent,
                             installed_manifest_sha256="7" * 64)
        self.control.read.return_value = copy.deepcopy(self.previous)
        self.config = {"name": "own", "services": {"fem-gpu-toolchain": {"platform": "linux/amd64",
                       "build": {"dockerfile": ext.FULL, "args": self.source["build_args"],
                                 "target": "fem-gpu-dev", "context": str(self.repo)}}}}
        self.inspect = patch.object(ext, "_image", return_value=self.image).start()
        self.addCleanup(patch.stopall)

    def plan(self):
        return ext.prepare(self.repo, self.control, self.source, self.previous, self.attempt, self.config)

    def test_exact_upgrade_is_pinned_and_requires_the_actual_new_layer(self):
        config, proof = self.plan()
        build = config["services"]["fem-gpu-toolchain"]["build"]
        self.assertEqual(self.config["services"]["fem-gpu-toolchain"]["build"]["dockerfile"], ext.FULL)
        self.assertEqual(build["args"], {"FULLMAG_DEPENDENCY_PARENT": self.alias})
        self.assertEqual(build["dockerfile"], ext.EXTENSION)
        self.assertEqual(proof["image_id"], self.parent)
        child = copy.deepcopy(self.image)
        child["Id"] = "sha256:" + "4" * 64
        child["Config"]["Labels"].update(build["labels"])
        child["RootFS"]["Layers"].append("sha256:" + "5" * 64)
        installed = {"actual": {"system_packages": dict.fromkeys(ext.PACKAGES, "1.0")}}
        ext.verify(proof, child, installed)
        for layers in (self.layers, list(reversed(child["RootFS"]["Layers"])), []):
            with self.assertRaises(BuildControlError):
                ext.verify(proof, dict(child, RootFS={"Layers": layers}), installed)
        with self.assertRaises(BuildControlError):
            ext.verify(proof, child, {"actual": {}})
        child["Config"]["Labels"]["com.docker.compose.project"] = "foreign"
        with self.assertRaises(BuildControlError):
            ext.verify(proof, child, installed)

    def test_refuses_different_inputs_or_receipt_or_unverified_catalog_ownership(self):
        original = copy.deepcopy(self.previous)
        for key, value in (("image_id", "x"), ("attempt", "b" * 32), ("control_volume", "foreign"),
                           ("compose_project", "other"), ("toolchain_pin", {}), ("source_digest", "a" * 64)):
            self.previous = dict(original, **{key: value})
            self.control.read.return_value = self.previous
            with self.assertRaises(BuildControlError, msg=key):
                self.plan()
        self.previous = original
        self.control.read.return_value = original
        with self.assertRaises(BuildControlError):
            with patch.object(ext, "read_input", return_value=b"changed"):
                self.plan()
        for key in ("build_args", "target", "source_inputs"):
            with patch.dict(self.source, {key: []}), self.assertRaises(BuildControlError):
                self.plan()

    def test_private_parent_without_a_runtime_alias_is_bound_before_build(self):
        import json
        from types import SimpleNamespace

        patch.stopall()
        tagged = False

        def engine(*args, **kwargs):
            nonlocal tagged
            if args[:2] == ("image", "tag"):
                self.assertEqual(args[2:], (self.parent, self.alias))
                tagged = True
                return SimpleNamespace(returncode=0, stdout=b"", stderr=b"")
            self.assertEqual(args[:2], ("image", "inspect"))
            if args[2] == self.parent or args[2] == self.alias and tagged:
                return SimpleNamespace(returncode=0, stdout=json.dumps([self.image]).encode(), stderr=b"")
            return SimpleNamespace(returncode=1, stdout=b"", stderr=("Error: no such image: " + args[2]).encode())

        with patch.object(ext, "docker_capture", side_effect=engine):
            _, proof = self.plan()
            self.assertTrue(tagged)
            self.assertEqual(proof["image_id"], self.parent)
            self.plan()
            tagged = False
            with self.assertRaisesRegex(BuildControlError, "alias disappeared"):
                ext.prepare(self.repo, self.control, self.source, self.previous, self.attempt,
                            self.config, create_alias=False)
            self.assertFalse(tagged)

    def test_existing_foreign_alias_is_never_retagged(self):
        patch.stopall()
        foreign = dict(self.image, Id="sha256:" + "9" * 64)
        with patch.object(ext, "_image", side_effect=[self.image, foreign]), \
                patch.object(ext, "docker_capture", side_effect=AssertionError):
            with self.assertRaisesRegex(BuildControlError, "parent alias changed"):
                self.plan()

    def test_refuses_alias_retargeting_and_changed_attempt(self):
        self.control.read.return_value = dict(self.previous, state="failed-confirmed")
        with self.assertRaises(BuildControlError):
            self.plan()
        self.control.read.return_value = self.previous
        self.image["Id"] = "sha256:" + "0" * 64
        with self.assertRaises(BuildControlError):
            self.plan()
