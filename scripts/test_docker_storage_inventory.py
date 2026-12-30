"""Physical allocation, alias and consistency checks on bounded synthetic volumes."""
import os
from pathlib import Path
import sys
import tempfile
from types import SimpleNamespace
import unittest
from unittest.mock import patch

sys.path.insert(0, str(Path(__file__).resolve().parents[1] / "docker/all-in-one"))
import backend_storage_inventory as inv

A, B = "a" * 64, "b" * 64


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


class HostTests(unittest.TestCase):
    def test_scanner_needs_the_entire_pair_and_one_registered_group(self):
        import docker_storage_inventory as host
        from docker_shared_build_storage import shared_volume_names
        from bootstrap_docker_toolchain import control_volume_name
        root = "/opt/fullmag/shared-backend"
        project = "fullmag-master"
        volume = shared_volume_names("myproject")["packages"]
        doc = {"Id": A, "State": {"Running": True}, "Config": {"Labels": {
            "com.docker.compose.service": "backend", "com.docker.compose.project": project,
            "org.fullmag.source.worktree-id": "master-id", "org.fullmag.source.project-id": "source",
            "com.fullmag.backend-cache.unit-key": B}}, "Mounts": [
            {"Type": "bind", "Source": "/source", "Destination": "/opt/fullmag/source", "RW": False},
            {"Type": "volume", "Source": "/volume", "Destination": root, "Name": volume, "RW": True},
            {"Type": "volume", "Source": "/control", "Destination": "/opt/fullmag/control",
             "Name": control_volume_name(project), "RW": True},
            {"Type": "volume", "Source": "/volume/groups/" + B, "Destination": "/opt/fullmag/package",
             "Name": volume, "RW": True, "SubPath": "groups/" + B}]}
        identities = {project: {"source_root": "/source", "worktree_id": "master-id", "project_id": "source"}}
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
