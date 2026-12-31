"""Cross-group dependency exports. No live container commands or builds."""
from __future__ import annotations

import copy
import hashlib
import json
from pathlib import Path
import subprocess
import sys
import tempfile
from types import SimpleNamespace
import unittest
from unittest.mock import Mock, patch

sys.path.insert(0, str(Path(__file__).resolve().parent))
import docker_build_control as build
from bootstrap_docker_toolchain import control_volume_name
import docker_toolchain_catalog as catalog


PRODUCER = "fullmag-worktree-producer"
BASE_ID = "sha256:" + "7" * 64
BASE_DIGEST = "8" * 64
BASE = "nvidia/cuda@sha256:" + BASE_DIGEST
IMAGE = "sha256:" + "3" * 64
MANIFEST = "5" * 64
SOURCE = {"build_args": {"FULLMAG_CUDA_BASE_IMAGE": BASE,
                         "FULLMAG_CUDA_BASE_IMAGE_DIGEST": BASE_DIGEST,
                         **build._dev_cuda_build_args("86-real")},
          "source_inputs": [{"path": "docker/fem-gpu/Dockerfile", "sha256": "e" * 64}],
          "target": "fem-gpu-dev"}


def control(project):
    return SimpleNamespace(project=project, identity={"project_id": "fullmag-project"},
                           namespace="", volume=control_volume_name(project),
                           namespace_registry_sha256=None, write=Mock(),
                           _assert_live_operation_helper=Mock(return_value="f" * 64))


def operation(owner, attempt):
    return {"receipt": {"schema": "fullmag.docker-build-operation.v1", "phase": "toolchain",
                        "attempt": attempt, "source_digest": build.build_input_digest(SOURCE),
                        "control_volume": owner.volume, "compose_project": owner.project,
                        "state": "building", "inputs": copy.deepcopy(SOURCE)},
            "root": "toolchain/attempts/" + attempt, "daemon_pending": False}


class ToolchainCatalog(unittest.TestCase):
    def setUp(self):
        self.binding = SimpleNamespace(engine="podman", store_sha256="b" * 64, recheck=Mock())
        self.base = {"Id": BASE_ID, "RepoDigests": [BASE], "Architecture": "amd64", "Os": "linux",
                     "RootFS": {"Layers": [BASE_ID]}}
        self.builder = {"name": "podman", "version": "6.1.0", "compose": "v2"}
        self.source = copy.deepcopy(SOURCE)
        self.service = {"platform": "linux/amd64", "build": {"dockerfile": "docker/fem-gpu/Dockerfile",
                        "args": self.source["build_args"], "target": self.source["target"]}}
        self.inputs = self.identity()
        self.producer = control(PRODUCER)
        self.documents = {}
        self.exports = []
        self.proofs = {}
        for name, effect in (("_lookup", lambda ref: copy.deepcopy(self.documents.get(ref))),
                             ("_producer_terminal", self.terminal), ("_tag", self.tag)):
            hook = patch.object(catalog, name, side_effect=effect)
            hook.start()
            self.addCleanup(hook.stop)
        self.gate = Mock()
        self.gate.check.return_value = None

    def identity(self):
        return catalog.catalog_inputs(self.binding, "fullmag-project", self.source, self.service,
                                      self.base, self.builder)

    def terminal(self, owner, producer, attempt, namespace):
        return copy.deepcopy(self.proofs.get((producer, attempt)))

    def tag(self, identifier, ref):
        image = self.documents[identifier]
        self.assertNotIn(ref, self.documents)
        image["RepoTags"].append(ref)
        self.documents[ref] = image

    def arrive(self, name, attempt="a" * 32, *, manifest=MANIFEST):
        owner = control(name)
        op = operation(owner, attempt)
        claim = catalog.ToolchainSession(self.binding, owner, self.inputs, gate=self.gate)
        hit = claim.select(op)
        if isinstance(hit, catalog.Miss):
            self.exports.append(name)
            image = {"Id": IMAGE, "RepoTags": [claim.reference], "Os": "linux",
                     "RootFS": {"Layers": [BASE_ID, IMAGE]}, "Architecture": "amd64", "Config": {"Labels": claim.labels(op)}}
            self.documents[IMAGE] = self.documents[claim.reference] = image
        else:
            self.assertEqual(hit.image_id, IMAGE)
            image = self.documents[IMAGE]
            self.assertEqual(owner.write.call_args.args[0], op["root"] + "/receipt.json")
            self.assertEqual(owner.write.call_args.args[1]["toolchain_pin"]["image_id"], IMAGE)
        claim.confirm(op, image, manifest)
        op["receipt"].update(state="succeeded", image_id=IMAGE, installed_manifest_sha256=manifest)
        self.proofs[name, attempt] = copy.deepcopy(op["receipt"])
        return op["receipt"]["toolchain_pin"]

    def test_three_worktrees_share_one_export_and_keep_the_original_image_labels(self):
        pins = [self.arrive(name) for name in (PRODUCER, "fullmag-worktree-next", "fullmag-master")]
        self.assertEqual(self.exports, [PRODUCER])
        self.assertEqual({row["image_id"] for row in pins}, {IMAGE})
        self.assertEqual({row["producer_project"] for row in pins}, {PRODUCER})
        self.assertEqual(len({row["consumer_project"] for row in pins}), 3)
        self.assertEqual(self.documents[IMAGE]["Config"]["Labels"]["org.fullmag.toolchain.producer"], PRODUCER)
        self.assertTrue(self.gate.check.called)

    def test_producer_export_tag_can_disappear_but_anchor_must_remain_exact(self):
        pin = self.arrive(PRODUCER)
        del self.documents[pin["producer_reference"]]
        self.documents[IMAGE]["RepoTags"].remove(pin["producer_reference"])
        self.assertEqual(self.arrive("fullmag-master")["image_id"], IMAGE)
        self.documents[pin["anchor"]] = {**self.documents[IMAGE], "Id": BASE_ID}
        with self.assertRaises(build.BuildControlError):
            self.arrive("fullmag-worktree-consumer")

    def test_unverified_producer_incomplete_terminal_or_manifest_never_becomes_a_hit(self):
        self.arrive(PRODUCER)
        key = (PRODUCER, "a" * 32)
        before = self.proofs[key]
        for field in ("control_volume", "attempt", "compose_project", "image_id", "state",
                      "source_digest", "inputs", "installed_manifest_sha256", "toolchain_pin"):
            with self.subTest(field=field):
                self.proofs[key] = {**before, field: None}
                with self.assertRaises(build.BuildControlError):
                    self.arrive("fullmag-worktree-consumer")
        self.proofs[key] = before
        with self.assertRaises(build.BuildControlError):
            self.arrive("fullmag-master", manifest="0" * 64)
        self.assertEqual(self.exports, [PRODUCER])

    def test_new_platform_base_builder_do_not_reuse_the_same_identity(self):
        for obj, key, value in ((self.base, "Id", IMAGE), (self.builder, "version", "6.2.0"),
                                (self.source["build_args"], "FULLMAG_MFEM_BUILD_JOBS", "17"),
                                (self.source["source_inputs"][0], "sha256", "0" * 64)):
            with self.subTest(key=key):
                before = dict(obj)
                obj[key] = value
                self.assertNotEqual(catalog.input_key(self.inputs), catalog.input_key(self.identity()))
                obj.clear()
                obj.update(before)
        self.binding.store_sha256 = "9" * 64
        self.assertNotEqual(catalog.input_key(self.inputs), catalog.input_key(self.identity()))
        self.service["platform"] = "linux/arm64"
        with self.assertRaises(build.BuildControlError):
            self.identity()

    def test_candidate_must_descend_from_the_concrete_cuda_base_layers(self):
        image = {"Id": IMAGE, "RepoTags": [], "Os": "linux", "Architecture": "amd64",
                 "Config": {"Labels": {}}, "RootFS": {"Layers": [IMAGE, BASE_ID]}}
        claim = catalog.ToolchainSession(self.binding, self.producer, self.inputs, gate=self.gate)
        op = operation(self.producer, "a" * 32)
        claim.select(op)
        image["Config"]["Labels"] = claim.labels(op)
        with self.assertRaises(build.BuildControlError):
            claim.preflight(op, image)
        image["RootFS"]["Layers"] = [BASE_ID, IMAGE]
        claim.preflight(op, image)

    def test_docker_builder_must_correspond_to_the_active_store(self):
        self.binding.engine = "docker"
        self.binding.endpoint = "unix:///var/run/docker.sock"
        node = {"Endpoint": "default", "Name": "default", "IDs": ["local"],
                "Version": "v0.34.2", "Status": "running"}
        def capture(*args):
            if args[0] == "version":
                return SimpleNamespace(stdout=b'{"Version":"29","Components":[]}')
            if args[0] == "compose":
                return SimpleNamespace(stdout=b"v2.39.0")
            if args[0] == "info":
                return SimpleNamespace(stdout=b"local")
            if args[:2] == ("buildx", "ls"):
                return SimpleNamespace(stdout=json.dumps(
                    {"Name": "default", "Nodes": [node], "Driver": "docker"}).encode())
            self.fail(str(args))
        with patch.object(build, "docker_capture", side_effect=capture), \
                patch.dict(catalog.os.environ, {}, clear=True):
            self.assertEqual(catalog._builder(self.binding)["buildkit"], "v0.34.2")
            node["IDs"] = ["remote"]
            with self.assertRaises(build.BuildControlError):
                catalog._builder(self.binding)

    def test_conflicting_base_digest_or_host_platform_cannot_issue_a_grant(self):
        for obj, key, value in ((self.base, "Os", "windows"), (self.base, "Architecture", "arm64"),
                                (self.base, "RepoDigests", []),
                                (self.source["build_args"], "FULLMAG_CUDA_BASE_IMAGE_DIGEST", "d" * 64)):
            with self.subTest(key=key):
                old = obj[key]
                obj[key] = value
                with self.assertRaises(build.BuildControlError):
                    self.identity()
                obj[key] = old

    def test_unverified_gate_denies_export_and_readers(self):
        self.gate.check.side_effect = build.ControlOutcomeUnknown("helper gone")
        with self.assertRaises(build.ControlOutcomeUnknown):
            self.arrive(PRODUCER)
        self.assertFalse(self.exports)

    def test_bootstrap_uses_verified_id_and_existing_low_space_admission_without_build(self):
        from test_docker_build_control_cache_admission import BuildSpaceAdmissionTests, FakeControl, IMAGE
        from contextlib import nullcontext
        fake = FakeControl()
        claim = Mock()
        claim.select.return_value = catalog.VerifiedImage(
            IMAGE, PRODUCER, "a" * 32, "", "0" * 64)
        with patch.object(catalog, "catalog_session", return_value=nullcontext(claim)):
            result, _ = BuildSpaceAdmissionTests()._run_toolchain(fake)
        self.assertTrue(result["cache_hit"])
        self.assertEqual(result["image"], IMAGE)
        self.assertFalse(fake.build_calls)
        self.assertFalse(fake.require_calls)
        self.assertEqual(result["toolchain_source"], "catalog")
        claim.confirm.assert_called_once()

    def test_cold_producer_applies_labels_before_the_controlled_compose_export(self):
        from test_docker_build_control_cache_admission import BuildSpaceAdmissionTests, FakeControl
        from contextlib import nullcontext
        fake = FakeControl(require_error=False)
        claim = Mock()
        claim.select.return_value = catalog.Miss("catalog-absent")
        claim.labels.return_value = {"org.fullmag.toolchain.catalog-key": "a" * 64}
        with patch.object(catalog, "catalog_session", return_value=nullcontext(claim)):
            result, _ = BuildSpaceAdmissionTests()._run_toolchain(fake)
        self.assertEqual(result["toolchain_source"], "producer")
        self.assertFalse(result["cache_hit"])
        self.assertEqual(len(fake.require_calls), 1)
        self.assertEqual(fake.build_calls[0][1]["services"]["fem-gpu-toolchain"]["build"]["labels"],
                         claim.labels.return_value)
        claim.confirm.assert_called_once()

    def test_consumer_pin_rechecked_against_verified_receipt_before_runtime(self):
        self.arrive(PRODUCER)
        receipt = self.proofs[PRODUCER, "a" * 32]
        self.producer.read = Mock(return_value=copy.deepcopy(receipt))
        with patch.object(catalog, "_builder", return_value=self.builder):
            catalog.verify_consumer(self.binding, self.producer, receipt)
            receipt["toolchain_pin"]["consumer_project"] = "fullmag-worktree-wrong"
            with self.assertRaises(build.BuildControlError):
                catalog.verify_consumer(self.binding, self.producer, receipt)

    def test_gate_cannot_exit_before_the_producer_control_transaction_is_terminal(self):
        with tempfile.TemporaryDirectory() as root:
            directory = Path(root)
            active, token = directory / "active", "a" * 32
            active.write_text(token + "\n")
            script = catalog.gate_script(token).replace("/control/", root + "/")
            process = subprocess.Popen(["bash", "-euo", "pipefail", "-c", script],
                                       stdin=subprocess.PIPE, stdout=subprocess.PIPE)
            try:
                self.assertEqual(process.stdout.readline().strip(), b"READY")
                process.stdin.close()
                with self.assertRaises(subprocess.TimeoutExpired):
                    process.wait(timeout=0.1)
                active.unlink()
                self.assertEqual(process.wait(timeout=4), 0)
            finally:
                if process.poll() is None:
                    process.terminate()
                    process.wait(timeout=5)
                process.stdout.close()
