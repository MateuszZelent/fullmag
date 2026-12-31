"""SONAME transaction tests on local disposable files, with no compiler or engine."""
import argparse
from contextlib import contextmanager, ExitStack
import hashlib
import json
import os
from pathlib import Path
import sys
import tempfile
import unittest
from unittest.mock import patch

ROOT = Path(__file__).resolve().parents[1]
sys.path.insert(0, str(ROOT / "docker/all-in-one"))
import backend_candidate_retirement as retirement
import backend_dev as backend
import backend_package_aliases as aliases
import backend_shared_recovery as recovery
import backend_shared_store as shared
import test_docker_backend_dev as fixtures


class PowerLoss(BaseException):
    pass


@contextmanager
def candidate(*, approved=True, mutation=None):
    """Fully bound direct publisher with the two current CMake library families."""
    with ExitStack() as stack:
        root = Path(stack.enter_context(tempfile.TemporaryDirectory()))
        store_root = root / "store"
        group = "groups/" + "a" * 64
        package = store_root / group
        package.mkdir(parents=True)
        build = root / "build"
        build.mkdir()
        archive = root / "control/backend"
        archive.mkdir(parents=True)
        stack.enter_context(patch.dict(os.environ, {
            "FULLMAG_PRIVATE_GROUP_STORAGE": "group-volume-v1",
            "FULLMAG_SHARED_BACKEND_STORE": str(store_root),
            "FULLMAG_SHARED_BACKEND_GROUP": group,
            "FULLMAG_BACKEND_CACHE_UNIT_KEY": "a" * 64,
            "FULLMAG_DEV_CUDA_ARCHITECTURES": "86-real",
        }, clear=True))
        stack.enter_context(patch.object(shared, "ROOT", store_root))
        stack.enter_context(patch.object(backend, "PACKAGE_ROOT", package))
        stack.enter_context(patch.object(backend, "BACKEND_CONTROL_ROOT", archive))
        fixture = fixtures.BackendPackageTests()
        manifest_path, manifest = fixture._live_manifest(root)
        toolchain = fixture._toolchain_fixture()
        control = backend._ensure_package_development_root(package)
        new = control / backend.PACKAGE_CANDIDATES_DIRNAME / ".backend-package-candidate-fixture"
        fixture._populate_direct_candidate(package, build, new)
        for family in ("fdm", "fem"):
            soname = new / f"lib/libfullmag_{family}.so"
            soname.unlink()
            soname.with_name(soname.name + ".1").unlink()
            leaf = soname.with_name(soname.name + ".0.1.0")
            leaf.write_bytes(b"native")
            middle = soname.with_name(soname.name + ".0")
            middle.symlink_to(leaf.name)
            soname.symlink_to(middle.name)
        records = backend._copy_package(root, new, direct_install=True, package_root=package, build_root=build)
        target = new / "lib/libfullmag_fem.so"
        if mutation == "content":
            target.write_bytes(b"changed")
        elif mutation == "mode":
            target.chmod(0o755)
        elif mutation == "foreign-link":
            os.link(target, root / "foreign")
        if mutation:
            records = backend._hash_package(new)
            backend._write_candidate_marker(new, package, build, state="ready", records=records)
        receipt = fixture._receipt_for_manifest(records, manifest, toolchain)
        receipt["operation"] = "direct-compose-build"
        receipt["source"]["runtime_source_digest"] = backend._runtime_source_digest(manifest["source_manifest"])
        receipt["build"]["cuda_architectures"] = "86-real"
        backend._write_json(new / "backend-build-receipt.json", receipt, "publisher receipt")
        stack.enter_context(patch.object(backend, "_prepare_locked", return_value=0))
        registry = stack.enter_context(patch.dict(aliases.REVIEWED_QUALIFICATIONS, {}, clear=True))
        baseline = backend._shared_package_identity(manifest_path, toolchain, "86-real")
        if approved:
            proof = {item: hashlib.sha256(item.encode()).hexdigest() for item in aliases.REQUIRED_CHECKS}
            if mutation == "missing-proof":
                del proof["legacy-consumer-fence"]
            registry[aliases.subject(baseline)] = proof
        identity = backend._shared_package_identity(manifest_path, toolchain, "86-real")
        def publish():
            return backend._prepare_with_shared_package(
                argparse.Namespace(manifest=manifest_path), build, new, 1, toolchain, new)
        def recover():
            recovery.recover_ready(backend, package, control, build)
        yield argparse.Namespace(root=root, control=control, stage=new, package=package, build=build,
                                 store=shared.Store(store_root), archive=archive,
                                 proof=archive / aliases.RECORD, baseline=baseline, identity=identity,
                                 publish=publish, recover=recover, records=records)


def crash_on(number, operation, proof):
    original = getattr(os, operation)
    count = 0
    def interrupt(first, second, *args, **kwargs):
        nonlocal count
        alias = Path(second if operation == "link" else first).name == aliases.TEMPORARY
        if alias and json.loads(proof.read_bytes())["state"] != "prepared":
            raise AssertionError("link before durable intent")
        result = original(first, second, *args, **kwargs)
        if alias:
            count += 1
            if count == number:
                raise PowerLoss()
        return result
    return patch.object(os, operation, side_effect=interrupt)


class PackageAliasesTests(unittest.TestCase):
    def assert_families(self, root, *, merged):
        families = []
        for family in ("fdm", "fem"):
            paths = [root / f"lib/libfullmag_{family}.so{suffix}" for suffix in ("", ".0", ".0.1.0")]
            inodes = {path.stat().st_ino for path in paths}
            self.assertEqual(len(inodes), 1 if merged else 3)
            self.assertTrue(all(path.stat().st_mode & 0o777 == 0o444 for path in paths))
            families.append(inodes)
        self.assertFalse(families[0] & families[1])

    def test_baseline_and_incomplete_approval_preserve_regular_copies(self):
        for approved in (False, True):
            with candidate(approved=approved, mutation="missing-proof") as c:
                self.assertEqual(c.identity, c.baseline)
                self.assertEqual(c.publish(), 0)
                self.assert_families(c.stage, merged=False)
                self.assertFalse(c.proof.exists())

    def test_verified_families_share_only_sealed_identical_payloads_and_retain_receipts(self):
        with candidate() as c:
            self.assertNotEqual(shared.key_for(c.identity), shared.key_for(c.baseline))
            self.assertEqual(c.publish(), 0)
            self.assert_families(c.stage, merged=True)
            self.assertEqual(backend._hash_package(c.stage), c.records)
            proof = json.loads(c.proof.read_bytes())
            self.assertEqual(proof["state"], "completed")
            self.assertEqual(set(proof["inventory"]), {r["path"] for r in c.records})
            with c.store.claim(c.identity) as entry:
                self.assert_families(entry.path, merged=True)
                self.assertEqual(entry.read()["receipt"]["artifacts"], c.records)
            with self.assertRaises(backend.BackendBuildError):
                retirement._candidate_file_records(backend, c.stage)
            self.assertFalse(backend._failed_candidate_inventory_is_known(c.stage))

    def test_recovery_after_each_link_and_each_atomic_replace(self):
        for operation in ("link", "replace"):
            for number in range(1, 5):
                with self.subTest(operation=operation, number=number), candidate() as c:
                    with crash_on(number, operation, c.proof), self.assertRaises(PowerLoss):
                        c.publish()
                    self.assertEqual(json.loads(c.proof.read_bytes())["state"], "prepared")
                    with patch.object(os, "fchmod", side_effect=AssertionError("resealed already sealed inode")):
                        c.recover()
                    self.assertFalse(c.stage.exists())
                    self.assertEqual(json.loads(c.proof.read_bytes())["state"], "completed")
                    with c.store.claim(c.identity) as entry:
                        self.assert_families(entry.path, merged=True)
                        self.assertEqual(entry.read()["receipt"]["artifacts"], c.records)
                    c.recover()

    def test_recovery_rechecks_completed_inventory_even_if_store_already_has_this_key(self):
        for tamper in (False, True):
            with self.subTest(tamper=tamper), candidate() as c:
                c.publish()
                if tamper:
                    proof = json.loads(c.proof.read_bytes())
                    proof["inventory"]["lib/libfullmag_fem.so"]["identity"][1] += 1
                    backend._write_json(c.proof, proof, "tampered SONAME inventory")
                    with self.assertRaises(backend.BackendBuildError):
                        c.recover()
                    self.assertTrue(c.stage.exists())
                else:
                    c.recover()
                    self.assertFalse(c.stage.exists())

    def test_recovery_refuses_changed_owner_or_unknown_links(self):
        for change in ("group", "metadata", "extra", "temporary", "linked"):
            with self.subTest(change=change), candidate() as c:
                with crash_on(2, "link", c.proof), self.assertRaises(PowerLoss):
                    c.publish()
                path = c.stage / "lib/libfullmag_fdm.so.0"
                if change == "group":
                    proof = json.loads(c.proof.read_bytes())
                    proof["group"] = "groups/" + "c" * 64
                    backend._write_json(c.proof, proof, "foreign owner")
                elif change == "metadata":
                    path.chmod(0o400)
                elif change == "temporary":
                    tmp = path.parent / aliases.TEMPORARY
                    tmp.unlink()
                    tmp.write_bytes(b"unknown")
                elif change == "extra":
                    (c.stage / "unknown").write_bytes(b"retain")
                else:
                    os.link(path, c.root / "foreign")
                with self.assertRaises(backend.BackendBuildError):
                    c.recover()
                self.assertTrue(c.stage.exists())
                self.assertEqual(json.loads(c.proof.read_bytes())["state"], "prepared")

    def test_different_modes_bytes_or_external_links_refuse_before_linking(self):
        for mutation in ("content", "mode", "foreign-link"):
            with self.subTest(mutation=mutation), candidate(mutation=mutation) as c:
                with self.assertRaises(backend.BackendBuildError):
                    c.publish()
                self.assertFalse(c.proof.exists())
                if mutation == "foreign-link":
                    self.assertEqual((c.root / "foreign").stat().st_mode & 0o777, 0o644)

    def test_only_approved_sibling_sonames_are_accepted_by_make_and_retirement(self):
        for alias, target in (
            ("libfullmag_fem.so.extra", "libfullmag_fem.so.0"),
            ("libfullmag_fem.so", "libfullmag_fdm.so.0"),
            ("libfullmag_fem.so", "../lib/libfullmag_fem.so.0"),
            ("libfullmag_fem.so", "libfullmag_fem.so.0.unexpected"),
            ("libfullmag_postprocess.so", "libfullmag_fem.so.0"),
        ):
            with self.subTest(alias=alias, target=target), tempfile.TemporaryDirectory() as d:
                stage = Path(d)
                lib = stage / "lib"
                lib.mkdir()
                (lib / target).write_bytes(b"native")
                (lib / alias).symlink_to(target)
                with self.assertRaises(backend.BackendBuildError):
                    backend._flatten_package_library_aliases(stage)
        with candidate(approved=False) as c:
            unexpected = c.stage / "lib/libfullmag_fdm.so.obsolete"
            unexpected.write_bytes(b"foreign")
            self.assertFalse(backend._failed_candidate_inventory_is_known(c.stage))
            with self.assertRaises(backend.BackendBuildError):
                retirement._candidate_file_records(backend, c.stage)


if __name__ == "__main__":
    unittest.main()
