"""Private reference accounting must include stopped consumers and aliases."""
from __future__ import annotations

import hashlib
from pathlib import Path
import sys
import unittest

sys.path.insert(0, str(Path(__file__).resolve().parent))
import docker_worktree_images as images
from docker_build_control import _volume_build_tag


PROJECT = "fullmag-worktree-demo"
IMAGE = "sha256:" + "1" * 64
KEY = "a" * 64
REF = "fullmag/" + PROJECT + "-base:sha-" + IMAGE[7:]
ANCHOR = "fullmag/toolchain-catalog-v1:sha256-" + KEY


class ImageFamilies(unittest.TestCase):
    def test_real_exports_compose_aliases_and_legacy_prefixes(self):
        for project in ("fullmag-master", PROJECT, "fullmag-worktree-" + "x" * 116):
            for family in ("development-backend", "development-dev", "fem-gpu-toolchain"):
                reference = _volume_build_tag(project, family, KEY)
                self.assertEqual(images.tag_family(reference), family)
                self.assertEqual(images.tag_family("localhost/" + reference, project), family)
            digest = hashlib.sha256(project.encode()).hexdigest()[:16]
            for length, suffix, family in ((80, "development-base:live-shadow-v1", "legacy-base"),
                                           (80, "dev:live-shadow-v1", "legacy-dev"),
                                           (96, "fem-gpu-toolchain:cuda12.6.3", "legacy-toolchain")):
                ref = "fullmag/" + project[:length].rstrip("-_") + "-" + digest + "-" + suffix
                self.assertEqual(images.tag_family(ref, project), family)
                self.assertEqual(images.tag_family(ref), family)
        self.assertEqual(images.tag_family(REF, PROJECT), "base")
        self.assertEqual(images.tag_family(ANCHOR), "toolchain-catalog")
        self.assertIsNone(images.tag_family(ANCHOR, PROJECT))

    def test_group_prefix_is_never_an_ownership_proof(self):
        for ref in (REF.replace(PROJECT, PROJECT + "-fix"), REF[:-1], REF + "-extra",
                    _volume_build_tag(PROJECT + "-test", "development-backend", KEY),
                    "fullmag/" + PROJECT + "-dev:latest", "registry.invalid/" + REF):
            with self.subTest(reference=ref):
                self.assertIsNone(images.tag_family(ref, PROJECT))


class ImageRetirement(unittest.TestCase):
    def setUp(self):
        self.row = {"Id": IMAGE, "RepoTags": [REF, ANCHOR], "RepoDigests": [],
                    "Config": {"Labels": {"org.fullmag.toolchain.catalog-key": KEY}}}
        self.pin = {"image_id": IMAGE, "key": KEY, "anchor": ANCHOR,
                    "consumer_project": PROJECT}
        self.containers = []

    def result(self):
        return images.classify_reference(PROJECT, REF, self.row, self.containers, self.pin)

    def test_proven_secondary_alias_is_not_physical_layer_recovery(self):
        result = self.result()
        self.assertEqual(result["state"], "eligible-alias")
        self.assertEqual(result["estimated_reclaimable_bytes"], 0)

    def test_exit_does_not_release_either_an_id_or_a_tag_reference(self):
        for image, ref in ((IMAGE, "different:tag"), ("sha256:" + "b" * 64, REF)):
            self.containers = [{"Id": "c" * 64, "Image": image, "Config": {"Image": ref},
                                "State": {"Running": False}}]
            self.assertEqual(self.result()["reason"], "container-pin")

    def test_missing_anchor_manifest_other_tags_and_unknown_producer_are_retained(self):
        for key, value in (("RepoTags", [REF]), ("RepoTags", [REF, ANCHOR, "foreign:latest"]),
                           ("RepoDigests", ["docker.io/foreign@" + IMAGE]),
                           ("Manifests", [{"digest": IMAGE}]), ("Id", "sha256:" + "d" * 64)):
            with self.subTest(key=key):
                before = self.row.get(key)
                self.row[key] = value
                self.assertEqual(self.result()["state"], "retained")
                self.row[key] = before
        self.pin = None
        self.assertEqual(self.result()["state"], "retained")


class ImageJournal(unittest.TestCase):
    def setUp(self):
        import docker_worktree_finish as finish
        from types import SimpleNamespace
        from unittest.mock import Mock, patch
        self.finish = finish
        self.digest = "d" * 64
        self.records = {
            "cache-retirement/closing.json": {"plan_sha256": self.digest, "compose_project": PROJECT},
            "toolchain/verified.json": {"toolchain_pin": {"image_id": IMAGE, "key": KEY, "anchor": ANCHOR,
                                                           "consumer_project": PROJECT}},
        }
        self.owner = SimpleNamespace(project=PROJECT, read=lambda k, **kwargs: self.records.get(k),
                                     write=lambda k, v: self.records.update({k: v}),
                                     _assert_live_operation_helper=Mock())
        self.op = {"daemon_pending": False, "receipt": {"inputs": {"plan_sha256": self.digest}}}
        self.row = {"Id": IMAGE, "RepoTags": [REF, ANCHOR], "RepoDigests": [],
                    "Config": {"Labels": {"org.fullmag.toolchain.catalog-key": KEY}}}
        self.removed = []
        self.after_list = None
        self.binding = Mock(engine="docker")
        self.binding.to_record.return_value = {"engine": "docker", "store_sha256": "f" * 64}
        for target, options in (("docker_worktree_finish.current_engine", {"return_value": self.binding}),
                                ("docker_worktree_finish.docker_capture", {"side_effect": self.capture}),
                                ("docker_toolchain_catalog.verify_consumer", {}),
                                ("docker_engine_inventory.inspect_consumers",
                                 {"return_value": SimpleNamespace(documents=[])})):
            handler = patch(target, **options)
            handler.start()
            self.addCleanup(handler.stop)

    def capture(self, *args, **kwargs):
        from types import SimpleNamespace
        import json
        if args[:2] == ("image", "ls"):
            value = "\n".join(self.row["RepoTags"])
            if self.after_list:
                self.after_list()
        elif args[:2] == ("image", "inspect"):
            self.assertIn(args[-1], self.row["RepoTags"])
            value = json.dumps([self.row])
        elif args[:2] == ("image", "rm"):
            self.assertTrue(self.op["daemon_pending"])
            self.assertIn("cache-retirement/image-plan.json", self.records)
            self.assertEqual(args[2:], ("--no-prune", REF))
            self.row["RepoTags"].remove(REF)
            self.removed.append(REF)
            value = "Untagged"
        else:
            raise AssertionError(str(args))
        return SimpleNamespace(stdout=value.encode())

    def test_only_confirmed_catalog_alias_is_removed_and_no_freed_bytes_are_invented(self):
        proof = self.finish._prune_worktree_images(self.owner, self.op)
        self.assertEqual(proof["removed_tags"], [REF])
        self.assertIsNone(proof["reclaimed_layer_bytes"])
        self.assertEqual(self.row["RepoTags"], [ANCHOR])
        self.assertFalse(self.op["daemon_pending"])
        self.assertEqual(self.finish._prune_worktree_images(self.owner, self.op), proof)
        self.assertEqual(self.removed, [REF])

    def test_uncatalogued_or_shared_export_is_retained_and_reported(self):
        self.row["RepoTags"].append("another/consumer:prod")
        proof = self.finish._prune_worktree_images(self.owner, self.op)
        self.assertFalse(proof["removed_tags"])
        self.assertEqual(proof["retained"][0]["reference"], REF)
        self.assertFalse(self.removed)

    def test_retarget_between_intent_and_removal_refuses_mutation(self):
        def drift():
            if "cache-retirement/image-plan.json" in self.records:
                self.row["Id"] = "sha256:" + "0" * 64
        self.after_list = drift
        with self.assertRaises(RuntimeError):
            self.finish._prune_worktree_images(self.owner, self.op)
        self.assertFalse(self.removed)

    def test_podman_untag_targets_native_id_and_one_local_reference(self):
        from unittest.mock import patch
        from types import SimpleNamespace
        self.binding.engine = "podman"
        self.row["RepoTags"] = ["localhost/" + REF, "localhost/" + ANCHOR]
        def untag(args, **kwargs):
            self.row["RepoTags"].remove("localhost/" + REF)
            return SimpleNamespace(returncode=0)
        def podman_capture(*args):
            if args[:2] == ("image", "inspect"):
                args = (*args[:-1], "localhost/" + args[-1].removeprefix("localhost/"))
            return self.capture(*args)
        with patch.object(self.finish, "docker_capture", side_effect=podman_capture), \
                patch.object(self.finish, "bounded_capture", side_effect=untag):
            proof = self.finish._prune_worktree_images(self.owner, self.op)
        self.binding.native_argv.assert_called_once_with("untag", IMAGE, "localhost/" + REF)
        self.assertEqual(proof["removed_tags"], ["localhost/" + REF])
        self.assertEqual(self.row["RepoTags"], ["localhost/" + ANCHOR])

    def test_prepared_untag_can_resume_after_fence_refusal_without_replaying_dispatch(self):
        def refuse_after_intent():
            if any(k.startswith("cache-retirement/untag-") for k in self.records):
                raise RuntimeError("engine changed")
        self.binding.recheck.side_effect = refuse_after_intent
        with self.assertRaisesRegex(RuntimeError, "engine changed"):
            self.finish._prune_worktree_images(self.owner, self.op)
        self.assertFalse(self.op["daemon_pending"])
        self.assertFalse(self.removed)
        self.binding.recheck.side_effect = None
        self.finish._prune_worktree_images(self.owner, self.op)
        self.assertEqual(self.removed, [REF])

    def test_untag_failure_retains_the_lease_and_the_original_intent(self):
        from unittest.mock import patch
        def failed(*args):
            if args[:2] == ("image", "rm"):
                raise RuntimeError("unconfirmed image command")
            return self.capture(*args)
        with patch.object(self.finish, "docker_capture", side_effect=failed):
            with self.assertRaisesRegex(RuntimeError, "unconfirmed image command"):
                self.finish._prune_worktree_images(self.owner, self.op)
        self.assertTrue(self.op["daemon_pending"])
        self.assertTrue(any(k.startswith("cache-retirement/untag-") for k in self.records))
        self.assertNotIn("cache-retirement/image-result.json", self.records)
        with self.assertRaisesRegex(RuntimeError, "changed"):
            self.finish._prune_worktree_images(self.owner, self.op)
        self.assertFalse(self.removed)
