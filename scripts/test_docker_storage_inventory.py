"""Physical allocation, alias and consistency checks on bounded synthetic volumes."""
import json
import os
from pathlib import Path
import subprocess
import sys
import tempfile
from types import SimpleNamespace
import unittest
from unittest.mock import patch

sys.path.insert(0, str(Path(__file__).resolve().parents[1] / "docker/all-in-one"))
import backend_storage_inventory as inv

A, B = "a" * 64, "b" * 64


def _managed_reader():
    import docker_storage_inventory as host
    from docker_shared_build_storage import shared_volume_names, shared_volume_labels
    from bootstrap_docker_toolchain import control_volume_name
    project = "fullmag-master"
    name = shared_volume_names("myproject")["packages"]
    volume = dict(Name=name, Mountpoint="/volume", Driver="local",
                  Labels=shared_volume_labels("myproject", "packages"))
    doc = {"Id": A, "State": {"Running": True, "StartedAt": "initial"}, "Config": {"Labels": {
        "com.docker.compose.service": "backend", "com.docker.compose.project": project,
        "org.fullmag.source.worktree-id": "master-id", "org.fullmag.source.project-id": "source",
        "com.fullmag.backend-cache.unit-key": B}}, "Mounts": [
        {"Type": "bind", "Source": "/source", "Destination": "/opt/fullmag/source", "RW": False},
        {"Type": "volume", "Source": "/volume", "Destination": host.TARGETS["packages"],
         "Name": name, "RW": True},
        {"Type": "volume", "Source": "/control", "Destination": host.CONTROL,
         "Name": control_volume_name(project), "RW": True},
        {"Type": "volume", "Source": "/volume/groups/" + B, "Destination": "/opt/fullmag/package",
         "Name": name, "RW": True, "SubPath": "groups/" + B}]}
    identities = {project: {"source_root": "/source", "worktree_id": "master-id", "project_id": "source"}}
    return volume, doc, identities


@unittest.skipUnless(sys.platform.startswith("linux"), "Linux guest scanner")
class InventoryTests(unittest.TestCase):
    def setUp(self):
        fixture = tempfile.TemporaryDirectory()
        self.addCleanup(fixture.cleanup)
        self.root = Path(fixture.name)
        self.paths = [self.root / folder / "binary" for folder in
                      ("artifacts/hash", "groups/" + A, "groups/" + B + "/.development/backups/old")]
        for path in self.paths:
            path.parent.mkdir(parents=True)
        self.paths[0].write_bytes(b"one")
        for path in self.paths[1:]:
            os.link(self.paths[0], path)
        self.blocks = self.paths[0].stat().st_blocks * 512

    def scan(self, names=()):
        return inv.scan_tree(self.root, candidates={str(p.relative_to(self.root)) for p in names})

    def test_private_qa_costs_and_history_have_distinct_retention_reasons(self):
        backend = self.root / "private/backend"
        qa = backend / "verification/authoring-contracts"
        for leaf in (qa / "target", qa / "tmp", backend / "test-target", backend / "verification/offline"):
            leaf.mkdir(parents=True)
            (leaf / "sample").write_bytes(b"fixture")
        os.link(qa / "target/sample", qa / "target/alias")
        item = inv.scan_tree(self.root, role="control", candidates={"private/backend/test-target/sample"})
        budget = item["qa_retention"]
        self.assertEqual(budget["allocated_unique_bytes"], 2 * self.blocks)
        self.assertEqual(budget["growth_envelope_bytes"], 32 * 1024**3)
        self.assertEqual(item["categories"]["backend/qa-target"]["files"], 2)
        self.assertEqual(item["categories"]["backend/qa-scratch"]["files"], 1)
        self.assertEqual(item["categories"]["backend/verification"]["files"], 1)
        self.assertEqual(item["categories"]["backend/test-target"]["files"], 1)
        self.assertIn("agents", budget["retained_reason"])
        self.assertFalse(budget["authorizes_deletion"])
        self.assertEqual(item["estimated_reclaimable_bytes"], 0)
        self.assertNotIn("qa_retention", inv.scan_tree(self.root, role="control", mode="fast"))

    def test_fast_status_exposes_failed_and_deferred_retention_without_diagnostic_contents(self):
        path = self.root / "runtime-control/runtime-service/cache-maintenance.json"
        def status():
            return inv.scan_tree(self.root, role="control", mode="fast")["automatic_maintenance"]
        self.assertEqual(status()["state"], "unobserved")
        self.assertFalse(path.parent.exists())
        path.parent.mkdir(parents=True)
        proof = dict(schema="fullmag.automatic-cache-maintenance.v1", unit_key=A, attempt="b" * 32,
                     state="failed", diagnostic="sensitive", exit_code=2, retries=1)
        path.write_text(json.dumps(proof))
        result = status()
        self.assertEqual((result["state"], result["exit_code"]), ("failed", 2))
        self.assertNotIn("sensitive", json.dumps(result))
        proof.update(state="succeeded", exit_code=0,
                     result=dict(schema="fullmag.package-maintenance.v1", state="succeeded",
                                 shared_cache={"state": "deferred-busy"}))
        path.write_text(json.dumps(proof))
        self.assertEqual(status()["state"], "deferred-busy")
        proof["result"]["shared_cache"] = {"evicted": []}
        path.write_text(json.dumps(proof))
        self.assertEqual(status()["state"], "succeeded")
        proof["result"]["shared_cache"] = {"state": "no-op", "preview": {"evictions": ["hidden"]}}
        path.write_text(json.dumps(proof))
        self.assertTrue(status()["shared_preview"])
        self.assertNotIn("hidden", json.dumps(status()))
        proof["result"]["shared_cache"] = {"state": "no-op", "gc_action": "coalesced", "preview_only": True}
        path.write_text(json.dumps(proof))
        self.assertTrue(status()["shared_preview"])
        self.assertEqual(status()["shared_gc_action"], "coalesced")
        os.link(path, self.root / "extra")
        self.assertEqual(status()["state"], "unknown")
        path.unlink()
        path.symlink_to(self.root / "extra")
        self.assertEqual(status()["state"], "unknown")
        path.unlink()
        path.write_text(json.dumps(dict(proof, unit_key="other")))
        self.assertEqual(status()["state"], "unknown")

    def test_fast_capacity_uses_open_volume_descriptor_and_does_not_scan_or_initialize(self):
        before = set(self.root.rglob("*"))
        fs = os.statvfs(self.root)
        with patch.object(inv, "_pass", side_effect=AssertionError("fast traversed the volume")), \
                patch.object(inv.os, "fstatvfs", return_value=fs) as sample:
            report = inv.scan_tree(self.root, mode="fast")
        self.assertTrue(sample.called)
        self.assertEqual(set(self.root.rglob("*")), before)
        self.assertNotIn("allocated_unique_bytes", report)
        self.assertEqual(report["capacity"]["device"], self.root.stat().st_dev)
        self.assertEqual(report["capacity"]["free_bytes"], fs.f_bavail * fs.f_frsize)
        self.assertEqual(report["capacity"]["free_inodes"], fs.f_favail)
        self.assertEqual(report["capacity"]["total_bytes"], fs.f_blocks * fs.f_frsize)
        self.assertEqual(report["capacity"]["mount_namespace"], os.stat("/proc/self/ns/mnt").st_ino)
        with self.assertRaises(FileNotFoundError):
            inv.scan_tree(self.root / "missing", mode="fast")
        self.assertFalse((self.root / "missing").exists())

    def test_unavailable_inode_counters_or_invalid_block_sizes_remain_unknown(self):
        for size, available in ((4096, -1), (4096, 11), (0, 5)):
            sample = SimpleNamespace(f_frsize=size, f_blocks=1024, f_files=10, f_bavail=10, f_favail=available)
            with patch.object(inv.os, "fstatvfs", return_value=sample), self.assertRaises(ValueError):
                inv.scan_tree(self.root, mode="fast")

    def test_capacity_changes_during_metadata_scan_are_reported_separately(self):
        samples = [SimpleNamespace(f_frsize=4096, f_blocks=1024, f_files=1024,
                                   f_bavail=free, f_favail=inodes) for free, inodes in [(10, 8), (9, 0)]]
        with patch.object(inv.os, "fstatvfs", side_effect=samples):
            report = self.scan()
        self.assertEqual(report["quality"], "stable")
        self.assertEqual(report["allocated_unique_bytes"], self.blocks)
        self.assertTrue(report["capacity"]["changed_during_scan"])
        self.assertEqual(report["capacity"]["free_bytes"], 9 * 4096)
        self.assertEqual(report["capacity"]["free_inodes"], 0)

    def test_capacity_report_keeps_shared_inodes_in_one_view_and_never_admits(self):
        import docker_storage_inventory as host
        volume, doc, identities = _managed_reader()
        binding = SimpleNamespace(to_record=lambda: {}, recheck=lambda: None, main_checkout=Path.cwd())

        def observe(binding, *args, data, timeout):
            self.assertEqual(args[:-1], ("exec", "-i", A, "python3", "-IBS", "-", host.TARGETS["packages"],
                                          "packages"))
            self.assertEqual(data, Path(inv.__file__).read_bytes())
            return subprocess.run([sys.executable, "-IBS", "-", str(self.root), "packages", args[-1]],
                                  input=data, capture_output=True, timeout=timeout, check=True).stdout

        for mode, restarted in [("fast", False), ("deep", False), ("deep", True)]:
            after = dict(doc, State={"Running": True, "StartedAt": "restarted"}) if restarted else doc
            with patch.object(host, "inspect_consumers",
                              side_effect=[SimpleNamespace(documents=[d]) for d in (doc, after)]), \
                    patch.object(host, "volumes", return_value=[volume]), \
                    patch.object(host, "_registered", return_value=identities), \
                    patch.object(host, "_command", side_effect=observe):
                report = host.scan_storage(binding, "packages", mode)
            diagnosis = report["disk_budget"]
            self.assertTrue(diagnosis["read_only"])
            self.assertFalse(diagnosis["authorizes_writes"])
            self.assertIn("legacy-writer-coverage", diagnosis["unverified"])
            self.assertIn("parent-filesystem-if-virtualized", diagnosis["unverified"])
            if restarted:
                self.assertEqual(diagnosis["views"], [])
                self.assertEqual(report["volumes"][0]["classification"], "unknown")
                stale = report["volumes"][0]["measurement"]
                self.assertIsNone(stale["group_allocations"])
                self.assertEqual(stale["groups"][B]["classification"], "unknown")
                self.assertEqual(stale["groups"][B]["reason"], "changed-during-scan")
                self.assertEqual(stale["unknown_bytes"], stale["allocated_unique_bytes"])
                continue
            view, = diagnosis["views"]
            self.assertEqual(view["roles"], ["packages"])
            self.assertEqual(view["volumes"][0]["allocated_unique_bytes"], self.blocks if mode == "deep" else None)
            self.assertEqual(report["volumes"][0]["measurement"] is None, mode == "fast")
        self.assertFalse((self.root / "maintenance-v1").exists())

    def test_logical_and_last_link_estimate_are_different(self):
        for count in range(4):
            result = self.scan(self.paths[:count])
            self.assertEqual(result["quality"], "stable")
            self.assertEqual(result["logical_bytes"], 9)
            self.assertEqual(result["allocated_unique_bytes"], self.blocks)
            self.assertEqual(result["shared_link_bytes"], self.blocks)
            self.assertEqual(result["estimated_reclaimable_bytes"], self.blocks if count == 3 else 0)
            self.assertEqual(result["groups"][A]["current"]["logical_bytes"], 3)
            self.assertEqual(result["groups"][B]["backups"]["logical_bytes"], 3)
            self.assertEqual(result["groups"][B]["backups"]["versions"], 1)

    def test_empty_namespace_does_not_disappear_or_look_reclaimable(self):
        path = self.root / "groups" / ("c" * 64)
        path.mkdir()
        result = self.scan()
        self.assertIn(path.name, result["groups"])
        self.assertEqual(result["group_allocations"][path.name]["allocated_unique_bytes"], 0)
        self.assertEqual(result["estimated_reclaimable_bytes"], 0)
        path.rename(self.root / "groups" / "not-a-key")
        result = self.scan()
        self.assertEqual(result["quality"], "unstable")
        self.assertIn("invalid-group-namespace", result["issues"])

    def test_usage_charges_cache_links_once_and_explains_fewer_names_with_more_blocks(self):
        # One inode under many long logical paths, then a smaller dense file.
        with self.paths[0].open("wb") as stream:
            stream.truncate(128 * 1024)
        left = self.scan()
        self.assertEqual(left["accounting"]["by_owner"], {"multiple-groups": left["allocated_unique_bytes"]})
        self.assertEqual(left["accounting"]["duplicate_logical_bytes"], 256 * 1024)
        self.paths[2].unlink()
        self.paths[0].unlink()
        self.paths[1].write_bytes(b"z" * 32768)
        right = self.scan()
        self.assertLess(right["logical_bytes"], left["logical_bytes"])
        self.assertGreater(right["allocated_unique_bytes"], left["allocated_unique_bytes"])
        self.assertEqual(right["accounting"]["by_owner"], {"group/" + A: right["allocated_unique_bytes"]})
        for result in (left, right):
            rec = result["accounting"]
            self.assertEqual(result["allocated_unique_bytes"],
                             result["logical_bytes"] - rec["duplicate_logical_bytes"] + rec["allocation_delta_bytes"])

    def test_accounting_preserves_the_shared_cache_key_without_counting_it_as_free(self):
        self.paths[2].unlink()
        directory = self.root / "artifacts" / B
        directory.mkdir()
        self.paths[0].rename(directory / "binary")
        manifest = directory / "manifest.json"
        manifest.write_bytes(b"record")
        info = self.scan()["accounting"]
        meta = manifest.stat().st_blocks * 512
        self.assertEqual(info["by_owner"], {"group/" + A: self.blocks, "cache-only": meta})
        self.assertEqual(info["cache"][B], {"logical": 9, "group_linked": self.blocks, "cache_only": meta})
        self.paths[1].unlink()
        self.assertEqual(self.scan()["accounting"]["by_owner"], {"cache-only": self.blocks + meta})
        os.symlink(self.paths[1], self.root / "bad")
        self.assertIsNone(self.scan()["accounting"])

    def test_group_cost_separates_shared_blocks_from_files_owned_by_one_group(self):
        isolated = self.root / "groups" / A / "isolated"
        isolated.write_bytes(b"payload")
        os.link(isolated, isolated.with_name("same-group"))
        local = isolated.stat().st_blocks * 512
        ledger = self.scan()["group_allocations"]
        self.assertEqual(ledger[A], {"allocated_unique_bytes": self.blocks + local,
                                     "exclusive_bytes": local, "shared_outside_group_bytes": self.blocks,
                                     "unknown_bytes": 0})
        self.assertEqual(ledger[B]["exclusive_bytes"], 0)
        self.assertEqual(ledger[B]["shared_outside_group_bytes"], self.blocks)
        with tempfile.TemporaryDirectory(dir=self.root.parent) as temp:
            os.link(isolated, Path(temp) / "outside")
            ledger = self.scan()["group_allocations"]
            self.assertEqual(ledger[A]["unknown_bytes"], local)
            self.assertEqual(ledger[A]["exclusive_bytes"], 0)
        (self.root / "foreign").symlink_to(self.root)
        self.assertIsNone(self.scan()["group_allocations"])

    def test_unobserved_fourth_link_is_never_reclaimable(self):
        os.link(self.paths[0], self.root.parent / (self.root.name + ".link"))
        self.addCleanup((self.root.parent / (self.root.name + ".link")).unlink)
        result = self.scan(self.paths)
        self.assertEqual(result["estimated_reclaimable_bytes"], 0)
        self.assertEqual(result["unknown_bytes"], self.blocks)

    def test_sparse_file_and_unlinked_open_file(self):
        sparse = self.root / "staging"
        with sparse.open("wb") as stream:
            stream.truncate(128 * 1024 ** 2)
            result = self.scan()
            self.assertEqual(result["allocated_unique_bytes"], self.blocks + sparse.stat().st_blocks * 512)
            self.assertEqual(result["logical_bytes"], 9 + 128 * 1024 ** 2)
            sparse.unlink()
            result = self.scan()
            self.assertEqual(result["logical_bytes"], 9)
            self.assertEqual(result["physical_recovery"], "unverified")

    def test_symlink_not_followed_and_changed_tree_is_diagnostic(self):
        alias = self.root / "symlink"
        alias.symlink_to(self.root)
        self.assertEqual(self.scan(self.paths)["estimated_reclaimable_bytes"], 0)
        alias.unlink()
        original = inv._pass
        def race(*args, **kwargs):
            result = original(*args, **kwargs)
            self.paths[0].write_bytes(b"different")
            return result
        with patch.object(inv, "_pass", side_effect=race):
            result = self.scan(self.paths)
        self.assertEqual(result["quality"], "unstable")
        self.assertEqual(result["estimated_reclaimable_bytes"], 0)

    def test_read_only_no_initializer(self):
        before = set(self.root.rglob("*"))
        self.scan()
        self.assertEqual(before, set(self.root.rglob("*")))
        with self.assertRaises(FileNotFoundError):
            inv.scan_tree(self.root / "absent")
        self.assertFalse((self.root / "absent").exists())

    def test_another_device_same_inode_and_duplicate_view(self):
        ledger = inv.Allocation()
        def add(device, name, size, links):
            ledger.add(name, SimpleNamespace(st_dev=device, st_ino=12, st_blocks=size // 512,
                                             st_size=size, st_nlink=links), True)
        add(1, "artifacts/x", 38_460_000_256, 2)
        add(1, "groups/x", 38_460_000_256, 2)
        add(1, "groups/x", 38_460_000_256, 2)
        add(2, "groups/y", 25_587_095_552, 1)
        result = ledger.result()
        self.assertEqual(result["allocated_unique_bytes"], 64_047_095_808)
        self.assertEqual(result["logical_bytes"], 102_507_096_064)
        self.assertEqual(result["estimated_reclaimable_bytes"], 64_047_095_808)


class LayerTests(unittest.TestCase):
    def setUp(self):
        import docker_storage_inventory as host
        from docker_compose_identity import source_labels

        _, self.doc, self.identities = _managed_reader()
        self.image = "sha256:" + B
        self.project = "fullmag-master"
        source = self.identities[self.project]
        source.update(project_name=self.project, checkout_kind="main-checkout")
        self.doc["Config"]["Labels"].update(source_labels(source))
        self.doc["Image"] = self.image
        self.doc["State"]["Running"] = False
        self.other = "sha256:" + "c" * 64
        self.layer = "sha256:" + "d" * 64
        tag = "localhost/fullmag/development-dev:inputs-"
        self.tags = {tag + "a" * 24: self.image, tag + "b" * 24: self.image, tag + "c" * 24: self.other}
        self.sizes = [{"Id": A, "Image": self.image, "State": self.doc["State"], "SizeRw": 1024}]
        self.images = [{"Id": i, "RepoTags": [ref for ref, key in self.tags.items() if key == i],
                        "Size": 8192, "RootFS": {"Layers": [self.layer, i]}} for i in [self.other, self.image]]
        self.host = host
        self.calls = []
        self.after = self.doc

    def observe(self, binding, *args, **kwargs):
        self.calls.append(args)
        if args[:2] == ("image", "ls"):
            return "".join(i + "\t" + tag + "\n" for tag, i in self.tags.items()) + A + "\tforeign/tool:dev\n"
        if args[:2] == ("image", "inspect"):
            self.assertEqual(set(args[2:]), {self.image, self.other})
            return json.dumps(self.images)
        if args == ("container", "inspect", "--size", A):
            return json.dumps(self.sizes)
        self.fail("unexpected command " + str(args))

    def test_provisioner_probe_rechecks_engine_without_service_or_artifact_inspection(self):
        from unittest.mock import Mock
        binding = Mock(engine="podman", store_sha256=A, session_sha256=B, endpoint="unix:///podman.sock")
        with patch("podman_admission.effective_capacity", side_effect=lambda _, graph: graph), \
                patch("docker_engine_inventory.podman_graph_capacity", return_value={"store_sha256": A}) as probe, \
                patch.object(self.host, "inspect_consumers", side_effect=AssertionError("service probe")), \
                patch.object(self.host, "volumes", side_effect=AssertionError("volume traversal")):
            snapshot = self.host.engine_capacity(binding)
            binding.recheck.assert_called_once_with()
            self.assertEqual(snapshot["graph"]["store_sha256"], snapshot["store_sha256"])
            self.assertEqual((snapshot["session_sha256"], snapshot["endpoint"]), (B, "unix:///podman.sock"))
            self.assertEqual(snapshot["minimum_bytes"], 32 * 1024**3)
            self.assertGreaterEqual(snapshot["minimum_inodes"], 256)
            self.assertFalse(snapshot["authorizes_writes"])
            binding.engine = "docker"
            self.assertEqual(self.host.engine_capacity(binding)["graph"], "deferred-to-launcher")
            probe.assert_called_once_with(binding)
            binding.engine = "podman"
            binding.recheck.side_effect = self.host.EngineError("changed")
            with self.assertRaises(self.host.EngineError):
                self.host.engine_capacity(binding)

    def test_builder_never_attributes_store_totals_or_reclaimable_bytes_to_a_group(self):
        from unittest.mock import Mock
        binding = Mock(engine="podman")
        external = [{"Id": A, "ImageID": B, "State": "storage", "Command": ["buildah"], "Names": ["private"]},
                    {"Id": B, "State": "running", "Command": ["buildah"], "Names": ["foreign"]}]
        images = [{"Type": "Images", "RawSize": 900, "RawReclaimable": 899, "Total": 2, "Active": 1}]
        with patch("docker_engine_inventory._json", side_effect=[external, images, external]):
            result = self.host.layers.builder(binding, "deep")
        self.assertEqual(result["quality"], "observed")
        self.assertEqual(result["buildah_containers"], 1)
        self.assertEqual(result["store_images"]["reported_size_bytes"], 900)
        self.assertFalse(result["additive"])
        self.assertFalse(result["deletion_approved"])
        self.assertIsNone(result["builder_cache_bytes"])
        for secret in ("899", "private", "foreign", A, B):
            self.assertNotIn(secret, json.dumps(result))
        with patch("docker_engine_inventory._json", return_value=external) as capture:
            self.assertEqual(self.host.layers.builder(binding, "fast")["store_images"], "unmeasured")
            capture.assert_called_once()
        for bad in ([external, images, []], [external, images * 2, external],
                    [external, [dict(images[0], RawSize=True)], external], [external * 2]):
            with patch("docker_engine_inventory._json", side_effect=bad):
                self.assertEqual(self.host.layers.builder(binding, "deep")["quality"], "unknown")

    def test_graph_observation_never_adds_space_or_grants_an_admission(self):
        sample = dict(quality="observed", available_bytes=1024, available_inodes=500)
        with patch("docker_engine_inventory.podman_graph_capacity", return_value=sample) as read:
            self.assertEqual(self.scan("fast")["disk_budget"]["podman_graph_root"], "unmeasured")
            read.assert_not_called()
            observed = self.scan("fast", "podman")["disk_budget"]
            self.assertEqual(observed["podman_graph_root"], sample)
            self.assertEqual(observed["views"], [])
            self.assertFalse(observed["authorizes_writes"])
            read.side_effect = self.host.EngineError("missing")
            partial = self.scan("deep", "podman")
            self.assertEqual(partial["disk_budget"]["podman_graph_root"]["quality"], "unknown")
            self.assertEqual(partial["images"]["quality"], "observed")

    def scan(self, mode="deep", engine="docker"):
        binding = SimpleNamespace(to_record=lambda: {}, recheck=lambda: None, main_checkout=Path.cwd(),
                                  engine=engine)
        foreign = dict(self.doc, Id="e" * 64, Config={"Labels": {}})
        with patch.object(self.host, "inspect_consumers",
                          side_effect=[SimpleNamespace(documents=[d, foreign]) for d in (self.doc, self.after)]), \
                patch.object(self.host, "volumes", side_effect=AssertionError("volume traversal")), \
                patch.object(self.host, "_registered", return_value=self.identities), \
                patch.object(self.host, "_command", side_effect=self.observe):
            return self.host.scan_storage(binding, "layers", mode)

    def test_layers_distinguish_tags_images_shared_layers_and_stopped_containers(self):
        report = self.scan()
        self.assertFalse(report["deletion_approved"])
        self.assertFalse(report["disk_budget"]["authorizes_writes"])
        self.assertEqual(report["images"]["quality"], "observed")
        self.assertEqual(report["images"]["tag_count"], 3)
        self.assertEqual(len(report["images"]["records"]), 2)
        self.assertEqual(report["images"]["distinct_layer_digests"], 3)
        self.assertEqual(report["images"]["shared_layer_digests"], 1)
        self.assertNotIn("allocated_unique_bytes", report["images"])
        self.assertEqual(report["writable_layers"]["records"][0]["size_rw_bytes"], 1024)
        self.assertNotIn("foreign/tool", json.dumps(report))
        self.assertEqual(report["builder"], "unmeasured")

    def test_podman_reports_docker_io_only_on_inspect_and_keeps_other_registries_distinct(self):
        self.tags = {tag.removeprefix("localhost/"): image for tag, image in self.tags.items()}
        for image in self.images:
            image["RepoTags"] = [ref.replace("localhost/", "docker.io/") for ref in image["RepoTags"]]
        self.assertEqual(self.scan()["images"]["quality"], "observed")
        self.images[0]["RepoTags"] = [ref.replace("docker.io/", "other.example/") for ref in self.images[0]["RepoTags"]]
        self.assertEqual(self.scan()["images"]["quality"], "unknown")

    def test_fast_never_requests_size_walk(self):
        self.assertEqual(self.scan("fast")["writable_layers"], "unmeasured")
        self.assertFalse(any("--size" in call for call in self.calls))

    def test_image_or_container_drift_and_missing_size_remain_unknown(self):
        with patch.dict(self.images[0], RepoTags=[]):
            self.assertEqual(self.scan()["images"]["quality"], "unknown")
        with patch.dict(self.images[0], Id=self.image):
            self.assertEqual(self.scan()["images"]["quality"], "unknown")
        for value in (None, True, -1):
            with self.subTest(value=value), patch.dict(self.sizes[0], SizeRw=value):
                self.assertEqual(self.scan()["writable_layers"]["quality"], "unknown")
        self.after = dict(self.doc, State={"Running": True, "StartedAt": "changed"})
        self.assertEqual(self.scan()["writable_layers"]["quality"], "unknown")

    def test_unknown_roles_or_replaced_checkout_cannot_authorize_size_walk(self):
        self.doc["Mounts"][0]["Source"] = "/foreign"
        report = self.scan()
        self.assertEqual(report["writable_layers"]["quality"], "unknown")
        self.assertFalse(any("--size" in call for call in self.calls))


class HostTests(unittest.TestCase):
    def test_legacy_registration_matches_the_full_key_but_cannot_grant_deletion(self):
        import docker_storage_inventory as host
        import docker_backend_volume_cache as cache
        import fullmag_storage as storage
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp).resolve()
            main = root / "main"
            source = root / "worktrees" / "retained"
            worktree = storage.identifier(source)
            registry = root / "storage" / "index" / (worktree + ".json")
            registry.parent.mkdir(parents=True)
            record = dict(schema="fullmag_storage_v1", worktree_id=worktree, repo_root=str(source),
                          owner="codex", task_id="retained", generation="a" * 32, state="completed",
                          purpose="do not disclose", env={"TOKEN": "unrelated"})
            registry.write_text(json.dumps(record))
            layout = {"storage_root": str(registry.parent.parent), "project_root": str(root)}
            key = cache._sha256({"schema": "fullmag.private-group-cache-unit.v1", "project_id": "cache-a",
                                 "worktree_id": worktree, "source_root": str(source)})
            with patch.object(storage, "resolve_layout", return_value=layout):
                before = host._owners(main, {}, {"cache-a", "cache-b"})
                self.assertNotIn(key, before["cache-b"])
                match = before["cache-a"][key]
                self.assertEqual(match["checkout"], "history-only")
                self.assertEqual(match["registration"]["generation"], "a" * 32)
                self.assertEqual(match["registration"]["owner"], "codex")
                self.assertNotIn("unrelated", json.dumps(match))
                self.assertNotIn("do not disclose", json.dumps(match))
                self.assertFalse(source.exists())
                group = {"consumers": [], "classification": "unknown"}
                host._annotate_group(group, match, match)
                self.assertFalse(group["deletion_approved"])
                self.assertEqual(group["classification"], "unknown")
                self.assertEqual(group["reason"], "historical-owner-needs-reconciliation")
                registry.write_text(json.dumps(dict(record, generation="b" * 32)))
                changed = host._owners(main, {}, {"cache-a"})["cache-a"][key]
                host._annotate_group(group, match, changed)
                self.assertEqual(group["reason"], "owner-changed-during-scan")
                self.assertIsNone(group["owner_evidence"])
                self.assertFalse(group["deletion_approved"])

    def test_control_only_helper_keeps_an_unmounted_package_group_protected(self):
        import docker_storage_inventory as host
        from bootstrap_docker_toolchain import control_volume_name
        project = "fullmag-worktree-blocked"
        owner = {"project": project, "checkout": "registered"}
        doc = {"Id": A, "State": {"Running": True}, "Config": {"Labels": {
            "com.docker.compose.project": project, "com.docker.compose.service": "build-control"}},
            "Mounts": [{"Name": control_volume_name(project), "Type": "volume",
                        "Source": "/vol", "Destination": "/control", "RW": True}]}
        group = {"consumers": [], "classification": "unknown"}
        controls = host._control_users([doc])
        host._annotate_group(group, owner, owner, controls, controls)
        self.assertEqual(group["reason"], "control-consumer-without-package")
        self.assertEqual(group["classification"], "unknown")
        self.assertEqual(group["control_consumers"], [{"id": A, "running": True, "service": "build-control"}])
        self.assertFalse(group["deletion_approved"])
        host._annotate_group(group, owner, owner, controls, {})
        self.assertEqual(group["reason"], "control-consumers-changed-during-scan")
        self.assertFalse(group["deletion_approved"])

    def test_attached_project_conflict_cannot_prove_ownership(self):
        import docker_storage_inventory as host
        group = {"consumers": [{"project": "another", "running": True}], "classification": "active"}
        owner = {"project": "fullmag-master", "checkout": "registered"}
        host._annotate_group(group, owner, owner)
        self.assertEqual(group["classification"], "unknown")
        self.assertEqual(group["reason"], "consumer-owner-mismatch")
        self.assertFalse(group["deletion_approved"])

    def test_capacity_aliases_use_lowest_reading_within_reader_only(self):
        import docker_storage_inventory as host
        import docker_disk_budget as disk

        def row(name, role, reader, free, inodes, namespace=5):
            return dict(name=name, role=role, classification="active", reader_id=reader, measurement=None,
                        capacity=dict(device=10, mount_namespace=namespace, free_bytes=free,
                                      free_inodes=inodes, changed_during_scan=False))

        rows = [row("P", "packages", A, 300000, 10), row("C", "control", A, 200000, 0),
                row("D", "control", B, 500000, 20), row("E", "cargo", A, 400000, 10, namespace=6)]
        diagnosis = host.diagnose_capacity(rows)
        self.assertEqual(len(diagnosis["views"]), 3)
        grouped, = [v for v in diagnosis["views"] if len(v["roles"]) == 2]
        self.assertEqual(grouped["free_bytes"], 200000)
        self.assertEqual(grouped["free_inodes"], 0)
        self.assertEqual(grouped["build_floor_deficit_bytes"], disk.MIN_FREE_BUILD_BYTES - 200000)
        self.assertIn("journal-inodes", grouped["shortfalls"])
        self.assertIn("journal-bytes", grouped["shortfalls"])
        self.assertNotIn("free_bytes", diagnosis)
        self.assertIn("multiple-reader-views", diagnosis["unverified"])

    def test_metrics_refuse_a_restarted_reader_even_if_mounts_and_id_are_identical(self):
        import docker_storage_inventory as host
        row, doc, identities = _managed_reader()
        binding = SimpleNamespace(to_record=lambda: {}, recheck=lambda: None, main_checkout=Path.cwd())
        after = dict(doc, State={"Running": True, "StartedAt": "restarted"})
        with patch.object(host, "inspect_consumers",
                          side_effect=[SimpleNamespace(documents=[d]) for d in (doc, after)]), \
                patch.object(host, "volumes", return_value=[row]), \
                patch.object(host, "_registered", return_value=identities), \
                patch.object(host, "_command", return_value='{"schema":"fullmag.package-metrics.v1"}'), \
                self.assertRaises(host.EngineError):
            host.measure_current(binding, "fullmag-master")

    def test_aliases_and_volume_wide_consumers_do_not_confer_group_ownership(self):
        import docker_storage_inventory as host
        prefix = "groups/" + A
        sources = [("/volume/" + prefix, ""), ("/volume", prefix + "/current"),
                   ("/volume", ""), ("/volume/groups", ""), ("/foreign", prefix),
                   ("/volume/groups/" + B, ""), ("/volume/" + prefix, "groups/" + B)]
        consumers = [dict(id=i, subpath=subpath) for i, (_, subpath) in enumerate(sources)]
        attached, wider = host._package_consumers(consumers, [p for p, _ in sources], "/volume", A)
        self.assertEqual([m["id"] for m in attached], [0, 1])
        self.assertEqual([m["id"] for m in wider], [2, 3, 4, 6])
        self.assertEqual(attached[0]["subpath"], prefix)
        self.assertEqual(consumers[0]["subpath"], "")

    @unittest.skipUnless(sys.platform.startswith("linux"), "Docker Desktop WSL")
    def test_reader_requires_the_same_registered_wsl_directory_and_desktop_engine(self):
        import hashlib
        import docker_dev_host as dev
        import docker_engine_inventory as engine
        import docker_storage_inventory as host

        row, doc, identities = _managed_reader()
        mount = doc["Mounts"][0]
        with tempfile.TemporaryDirectory() as tmp:
            source = Path(tmp).resolve() / "checkout"
            source.mkdir()
            identities["fullmag-master"]["source_root"] = str(source)
            token = hashlib.sha256(os.fsencode(source)).hexdigest()
            base = source.parent / "aliases"
            alias = base / "Ubuntu2" / token
            alias.parent.mkdir(parents=True)
            prefix = "/run/desktop/mnt/host/wsl/docker-desktop-bind-mounts/"
            mount["Source"] = original = prefix + "Ubuntu2/" + token
            binding = SimpleNamespace(engine="docker", windows_desktop_id="desktop-engine")
            real_lstat = os.lstat

            def observe(path, *args, **kwargs):
                # The alias is a bind mount of source, not a symlink.
                return real_lstat(source if Path(path) == alias else path, *args, **kwargs)

            def eligible():
                return host.reader(doc, identities, row["Name"], row["Mountpoint"], "packages")

            with (patch.dict(os.environ, WSL_DISTRO_NAME="Ubuntu2"),
                  patch.object(dev, "_LOCAL_WSL_BIND_MOUNT_ROOT", base),
                  patch.object(engine, "current_engine", return_value=binding)):
                self.assertFalse(eligible())  # missing
                alias.mkdir()
                self.assertFalse(eligible())  # stale inode
                with patch("os.lstat", side_effect=observe):
                    self.assertTrue(eligible())
                    for invalid in [prefix + "Ubuntu3/" + token, original + "/.", original + "/child",
                                    prefix + "Ubuntu2/" + A, prefix + "Ubuntu2/../Ubuntu2/" + token]:
                        with self.subTest(invalid=invalid):
                            mount["Source"] = invalid
                            self.assertFalse(eligible())
                    mount["Source"] = original
                    mount["RW"] = True
                    self.assertFalse(eligible())
                    mount["RW"] = False
                    binding.windows_desktop_id = None
                    self.assertFalse(eligible())
                    binding.windows_desktop_id = "desktop-engine"
                    binding.engine = "podman"
                    self.assertFalse(eligible())
                alias.rmdir()
                alias.symlink_to(source, target_is_directory=True)
                binding.engine = "docker"
                self.assertFalse(eligible())

    def test_docker_volume_root_needs_the_exact_effective_subpath(self):
        import docker_storage_inventory as host
        row, doc, identities = _managed_reader()
        package = doc["Mounts"][-1]
        package["Source"] = "/volume"
        self.assertTrue(host.reader(doc, identities, row["Name"], "/volume", "packages"))
        del package["SubPath"]
        self.assertFalse(host.reader(doc, identities, row["Name"], "/volume", "packages"))

    def test_shared_reader_binds_backend_namespace_to_the_compose_environment(self):
        import docker_storage_inventory as host
        row, doc, identities = _managed_reader()
        control = doc["Mounts"][2]
        prefix = "namespaces/" + "a" * 32
        control["SubPath"] = prefix
        def valid():
            return host.reader(doc, identities, row["Name"], "/volume", "packages")
        self.assertFalse(valid())
        doc["Config"]["Env"] = ["FULLMAG_CONTROL_NAMESPACE=" + prefix]
        self.assertTrue(valid())
        self.assertFalse(host.reader(doc, identities, control["Name"], "/control", "control"))
        for bad in ("", "namespaces/" + "b" * 32, prefix + "/private", "namespaces/invalid"):
            control["SubPath"] = bad
            self.assertFalse(valid())
        control["SubPath"] = prefix
        doc["Config"]["Env"] *= 2
        self.assertFalse(valid())

    def test_pnpm_accepts_only_the_existing_frontend_and_its_restricted_mounts(self):
        import docker_storage_inventory as host
        from docker_shared_build_storage import shared_volume_names
        _, doc, identities = _managed_reader()
        name = shared_volume_names("myproject")["pnpm"]
        source, _, control, _ = doc["Mounts"]
        doc["Config"]["Labels"]["com.docker.compose.service"] = "frontend"
        control.update(RW=False, SubPath="frontend")
        development = {**control, "Destination": "/state/development", "SubPath":"private/frontend", "RW":True}
        pnpm = {"Type":"volume", "Name":name, "RW":True, "Destination":"/opt/fullmag/shared-pnpm",
                "SubPath":"store", "Source":"/volume/store"}
        def valid():
            return host.reader(doc, identities, name, "/volume", "pnpm")
        doc["Mounts"] = [source, control, development, pnpm]
        self.assertTrue(valid())
        for index, replacements in ((0, {"RW":True}), (1, {"SubPath":""}), (1, {"RW":True}),
                                    (2, {"SubPath":"private/ledger"}), (3, {"Source":"/other"}),
                                    (3, {"SubPath":"foreign"}), (3, {"RW":False})):
            original = doc["Mounts"][index]
            doc["Mounts"][index] = {**original, **replacements}
            self.assertFalse(valid())
            doc["Mounts"][index] = original
        prefix = "namespaces/" + "a" * 32 + "/"
        control["SubPath"] = prefix + "frontend"
        self.assertFalse(valid())
        development["SubPath"] = prefix + "private/frontend"
        self.assertTrue(valid())
        for bad in ("namespaces/invalid/", prefix + "../", "namespaces/" + "b" * 32 + "/"):
            development["SubPath"] = bad + "private/frontend"
            self.assertFalse(valid())
        control["SubPath"] = "frontend"
        development["SubPath"] = "private/frontend"
        doc["Mounts"].append({**pnpm, "Destination": "/opt/fullmag/shared-pnpm/shadow"})
        self.assertFalse(valid())

    def test_control_status_must_match_the_observed_backend_unit(self):
        import docker_storage_inventory as host
        row, doc, identities = _managed_reader()
        row.update(Name=doc["Mounts"][2]["Name"], Mountpoint="/control",
                   Labels={"com.fullmag.toolchain.control.project": "fullmag-master"})
        for key, state in ((A, "unknown"), (B, "failed")):
            measurement = {"capacity": {}, "automatic_maintenance": {"state": "failed", "unit_key": key}}
            with patch.object(host, "_guest", return_value=measurement):
                observed = host._classify(row, identities, [doc], "fast", None)
                self.assertEqual(observed["automatic_maintenance"]["state"], state)
                self.assertFalse(observed["deletion_approved"])

    def test_scanner_needs_the_entire_pair_and_one_registered_group(self):
        import docker_storage_inventory as host
        row, doc, identities = _managed_reader()
        volume = row["Name"]
        self.assertTrue(host.reader(doc, identities, volume, "/volume", "packages"))
        self.assertFalse(host.reader(doc, {}, volume, "/volume", "packages"))
        doc["State"]["Running"] = False
        self.assertFalse(host.reader(doc, identities, volume, "/volume", "packages"))
        doc["State"]["Running"] = True
        doc["Mounts"][-1]["SubPath"] = "groups/" + A
        self.assertFalse(host.reader(doc, identities, volume, "/volume", "packages"))

    def test_stopped_or_missing_reader_never_bootstraps_a_volume_or_container(self):
        import docker_storage_inventory as host
        from docker_shared_build_storage import shared_volume_names, shared_volume_labels
        name = shared_volume_names("myproject")["packages"]
        volume = dict(Name=name, Mountpoint="/volume", Driver="local",
                      Labels=shared_volume_labels("myproject", "packages"))
        binding = SimpleNamespace(to_record=lambda: {}, recheck=lambda: None, main_checkout=Path.cwd())
        with patch.object(host, "inspect_consumers", return_value=SimpleNamespace(documents=[])), \
                patch.object(host, "volumes", return_value=[volume]), \
                patch.object(host, "_registered", return_value={}), \
                patch.object(host, "_guest") as guest:
            for mode in ("fast", "deep"):
                report = host.scan_storage(binding, "packages", mode)
                self.assertEqual(report["volumes"][0]["classification"], "unknown")
                self.assertEqual(report["volumes"][0]["measurement"], None)
                self.assertFalse(report["deletion_approved"])
            guest.assert_not_called()


if __name__ == "__main__":
    unittest.main()
