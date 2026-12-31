"""Shared-cache integration with the real package/receipt validators."""
import argparse
from contextlib import redirect_stdout
import io
import json
import os
from pathlib import Path
import sys
import tempfile
import unittest
from unittest.mock import patch

sys.path.insert(0, str(Path(__file__).resolve().parents[1] / "docker/all-in-one"))
import backend_dev as backend
import backend_shared_store as shared
import test_docker_backend_dev as fixtures


class SharedBackendIntegrationTests(unittest.TestCase):
    def test_shared_publisher_refuses_recapture_or_receipt_identity_drift(self):
        fixture = fixtures.BackendPackageTests()
        for drift in ("recapture", "receipt", "none"):
            with self.subTest(drift=drift), tempfile.TemporaryDirectory() as temporary:
                root = Path(temporary)
                store_root = root / "shared"
                store_root.mkdir()
                package = store_root / "groups" / ("a" * 64)
                package.mkdir(parents=True)
                candidate, records = fixture._published_package(package / "candidate")
                manifest_path, manifest = fixture._live_manifest(root)
                toolchain = fixture._toolchain_fixture()
                build_root = root / "build"
                build_root.mkdir()

                def prepare(*args, **kwargs):
                    built_manifest = manifest
                    if drift != "none":
                        changed_path, built_manifest = fixture._live_manifest(
                            root, commit="b" * 40, capture_id="recaptured")
                        if drift == "recapture":
                            manifest_path.write_bytes(changed_path.read_bytes())
                    receipt = fixture._receipt_for_manifest(records, built_manifest, toolchain)
                    receipt["build"]["cuda_architectures"] = None
                    backend._write_json(candidate / "backend-build-receipt.json", receipt, "test receipt")
                    return 0

                with patch.object(shared, "ROOT", store_root), \
                        patch.object(backend, "PACKAGE_ROOT", package), \
                        patch.object(backend, "_dev_cuda_architectures", return_value=None), \
                        patch.dict(os.environ, {"FULLMAG_SHARED_BACKEND_STORE": str(store_root),
                            "FULLMAG_SHARED_BACKEND_GROUP": "groups/" + "a" * 64}), \
                        patch.object(backend, "_prepare_locked", side_effect=prepare), \
                        patch.object(shared.Entry, "publish") as publish:
                    args = argparse.Namespace(manifest=manifest_path)
                    if drift == "none":
                        self.assertEqual(backend._prepare_with_shared_package(
                            args, build_root, candidate, 2, toolchain, candidate), 0)
                        publish.assert_called_once()
                    else:
                        with self.assertRaisesRegex(backend.BackendBuildError, "shared package.*identity"):
                            backend._prepare_with_shared_package(
                                args, build_root, candidate, 2, toolchain, candidate)
                        publish.assert_not_called()
                        receipt = json.loads((candidate / "backend-build-receipt.json").read_text())
                        self.assertNotIn("shared_package", receipt)

    def test_shared_hit_validates_real_package_and_keeps_consumer_receipt_private(self):
        fixture = fixtures.BackendPackageTests()
        with tempfile.TemporaryDirectory() as temporary:
            root = Path(temporary)
            store_root = root / "shared"
            store_root.mkdir()
            store = shared.Store(store_root)
            producer, records = fixture._published_package(root / "producer")
            manifest_path, manifest = fixture._live_manifest(root)
            toolchain = fixture._toolchain_fixture()
            receipt = fixture._receipt_for_manifest(records, manifest, toolchain)
            receipt["operation"] = "direct-compose-build"
            group = "groups/" + "a" * 64
            package = store_root / group
            package.mkdir(parents=True)
            build_root = root / "build"
            build_root.mkdir()
            with patch.object(shared, "ROOT", store_root), patch.object(backend, "PACKAGE_ROOT", package), \
                    patch.object(backend, "_dev_cuda_architectures", return_value=None), \
                    patch.dict(os.environ, {"FULLMAG_SHARED_BACKEND_STORE": str(store_root), "FULLMAG_SHARED_BACKEND_GROUP": group}), \
                    patch.object(backend, "_prepare_locked", side_effect=AssertionError("must not compile")):
                identity = backend._shared_package_identity(manifest_path, toolchain, None)
                receipt["shared_package"] = {"schema": shared.SCHEMA, "key": shared.key_for(identity), "inputs": identity, "reuse": "publisher"}
                with store.claim(identity) as entry:
                    entry.publish(producer, receipt)
                control = backend._ensure_package_development_root(package)
                candidate = Path(tempfile.mkdtemp(prefix=".backend-package-candidate-", dir=control / backend.PACKAGE_CANDIDATES_DIRNAME))
                backend._write_candidate_marker(candidate, package, build_root, state="building")
                result = backend._prepare_with_shared_package(argparse.Namespace(manifest=manifest_path), build_root,
                    candidate, 2, toolchain, candidate)
                self.assertEqual(result, 0)
                current, _, _ = backend._validated_package(candidate, "shared consumer", exclude_candidate_marker=True)
                self.assertEqual(current["operation"], "direct-compose-cache-reuse")
                self.assertEqual(current["shared_package"]["reuse"], "verified-hardlinks")
                self.assertEqual((candidate / "bin/fullmag-api").stat().st_ino, (producer / "bin/fullmag-api").stat().st_ino)
                self.assertEqual((candidate / "backend-build-receipt.json").stat().st_nlink, 1)
                backend._validate_candidate_marker(candidate, package, build_root, state="ready")
                # The same sealed payload may be found outside artifacts only
                # by an opted-in reader. No change of the immutable key.
                self.assertEqual(store.collect(max_entries=0, bounded=True)["indexed"], [shared.key_for(identity)])
                trial = Path(tempfile.mkdtemp(prefix=".backend-package-candidate-",
                                               dir=control / backend.PACKAGE_CANDIDATES_DIRNAME))
                backend._write_candidate_marker(trial, package, build_root, state="building")
                with patch.dict(os.environ, {"FULLMAG_DEV_PACKAGE_REFERENCES": "0"}), \
                        self.assertRaisesRegex(AssertionError, "must not compile"):
                    backend._prepare_with_shared_package(argparse.Namespace(manifest=manifest_path), build_root,
                                                         trial, 2, toolchain, trial)
                with patch.dict(os.environ, {"FULLMAG_DEV_PACKAGE_REFERENCES": "1"}):
                    result = backend._prepare_with_shared_package(argparse.Namespace(manifest=manifest_path), build_root,
                                                                  trial, 2, toolchain, trial)
                self.assertEqual(result, 0)
                self.assertTrue((trial / "bin/fullmag-api").samefile(producer / "bin/fullmag-api"))

    def test_shared_key_changes_with_compiled_commit_cuda_and_compiler_flags(self):
        fixture = fixtures.BackendPackageTests()
        with tempfile.TemporaryDirectory() as temporary:
            root = Path(temporary)
            first, _ = fixture._live_manifest(root, capture_id="one")
            second, _ = fixture._live_manifest(root, commit="b" * 40, capture_id="two")
            toolchain = fixture._toolchain_fixture()
            key = lambda path, cuda: shared.key_for(backend._shared_package_identity(path, toolchain, cuda))
            keys = {key(first, "89-real"), key(second, "89-real"), key(first, "90-real")}
            with patch.dict(os.environ, {"RUSTFLAGS": "-C target-cpu=native"}):
                keys.add(key(first, "89-real"))
            self.assertEqual(len(keys), 4)

    def test_explicit_maintenance_preserves_current_and_direct_rollback(self):
        fixture = fixtures.BackendPackageTests()
        with tempfile.TemporaryDirectory() as temporary:
            root = Path(temporary)
            package, control, current = fixture._rotated_package_fixture(root, versions=3)
            build = root / "build"
            build.mkdir(exist_ok=True)
            before = (package / "backend-build-receipt.json").read_bytes()
            with patch.object(backend, "PACKAGE_ROOT", package), patch.object(backend, "BUILD_ROOT", build), \
                    patch.dict(os.environ, {"FULLMAG_SHARED_BACKEND_STORE": ""}), redirect_stdout(io.StringIO()) as output:
                self.assertEqual(backend.main(["maintain-packages"]), 0)
            result = json.loads(output.getvalue().splitlines()[-1])
            self.assertEqual(result["retained"], ["current", "direct-rollback"])
            self.assertEqual((package / "backend-build-receipt.json").read_bytes(), before)
            self.assertEqual(len(list((control / backend.PACKAGE_BACKUPS_DIRNAME).iterdir())), 1)

    def test_ready_after_backup_release_requests_one_global_scan(self):
        fixture = fixtures.BackendPackageTests()
        with tempfile.TemporaryDirectory() as temporary:
            root = Path(temporary)
            package, control, _ = fixture._rotated_package_fixture(root, versions=3)
            build = root / "build"
            build.mkdir(exist_ok=True)
            store = shared.Store(root, reference_index=False)
            (root / ".gc.lock").touch()
            initial = store.collect(bounded=True, automatic=True, preview=True)
            self.assertTrue(initial["gc_recorded"])
            before = (package / "backend-build-receipt.json").read_bytes()
            with patch.object(backend, "PACKAGE_ROOT", package), patch.object(backend, "BUILD_ROOT", build), \
                    patch.dict(os.environ, {"FULLMAG_SHARED_BACKEND_STORE": str(root),
                                            "FULLMAG_DEV_PACKAGE_REFERENCES": "0",
                                            "FULLMAG_DEV_SHARED_GC_PREVIEW": "1"}), \
                    patch.object(shared, "ROOT", root), redirect_stdout(io.StringIO()) as output:
                for expected in ("scanned", "coalesced"):
                    self.assertEqual(backend.main(["maintain-packages", "--automatic"]), 0)
                    result = json.loads(output.getvalue().splitlines()[-1])
                    self.assertTrue(result["local_rechecked"])
                    self.assertEqual(result["shared_cache"]["gc_action"], expected)
                    self.assertEqual((package / "backend-build-receipt.json").read_bytes(), before)
                    self.assertEqual(len(list((control / backend.PACKAGE_BACKUPS_DIRNAME).iterdir())), 1)
                digest = result["current_receipt_sha256"]
                retry = ["maintain-packages", "--automatic", "--retry-current", digest]
                with patch.object(backend, "_validated_package", side_effect=AssertionError("duplicate hash")):
                    with shared._gc_leader(root):
                        self.assertEqual(backend.main(retry), 75)
                    self.assertEqual(backend.main(retry), 0)
                    repeated = json.loads(output.getvalue().splitlines()[-1])
                    self.assertFalse(repeated["local_rechecked"])
                    self.assertEqual(repeated["shared_cache"]["gc_action"], "coalesced")
                shared.links_changed(root)
                with patch.object(backend, "_validated_package", wraps=backend._validated_package) as verify:
                    self.assertEqual(backend.main(retry), 0)
                    self.assertTrue(verify.called)
                    verify.reset_mock()
                    self.assertEqual(backend.main([*retry[:-1], "0" * 64]), 0)
                    self.assertTrue(verify.called)

    def test_shared_preview_keeps_group_retention_and_fails_closed_on_ambiguous_mode(self):
        fixture = fixtures.BackendPackageTests()
        with tempfile.TemporaryDirectory() as temporary:
            root = Path(temporary)
            package, control, _ = fixture._rotated_package_fixture(root, versions=3)
            build = root / "build"
            build.mkdir(exist_ok=True)
            shared.Store(root)
            (root / ".gc.lock").touch()
            with patch.object(backend, "PACKAGE_ROOT", package), patch.object(backend, "BUILD_ROOT", build), \
                    patch.dict(os.environ, {"FULLMAG_SHARED_BACKEND_STORE": str(root),
                                            "FULLMAG_DEV_SHARED_GC_PREVIEW": "invalid"}), \
                    patch.object(shared, "ROOT", root), patch.object(shared.Store, "collect",
                        return_value={"state": "no-op", "preview": {}}) as collect, redirect_stdout(io.StringIO()):
                backups = control / backend.PACKAGE_BACKUPS_DIRNAME
                before = set(backups.iterdir())
                self.assertGreater(len(before), 1)
                self.assertEqual(backend.main(["maintain-packages"]), 2)
                collect.assert_not_called()
                self.assertEqual(set(backups.iterdir()), before)
                os.environ["FULLMAG_DEV_SHARED_GC_PREVIEW"] = "1"
                self.assertEqual(backend.main(["maintain-packages"]), 0)
                collect.assert_called_once_with(max_entries=8, max_bytes=64 * 1024**3, bounded=True, preview=True, automatic=False)
                self.assertEqual(len(list((control / backend.PACKAGE_BACKUPS_DIRNAME).iterdir())), 1)

    def test_shared_contention_is_deferred_without_repeating_retention(self):
        fixture = fixtures.BackendPackageTests()
        with tempfile.TemporaryDirectory() as temporary:
            root = Path(temporary)
            package, _, _ = fixture._rotated_package_fixture(root, versions=3)
            build = root / "build"
            build.mkdir(exist_ok=True)
            shared.Store(root)
            (root / ".gc.lock").touch()
            with patch.object(backend, "PACKAGE_ROOT", package), patch.object(backend, "BUILD_ROOT", build), \
                    patch.dict(os.environ, {"FULLMAG_SHARED_BACKEND_STORE": str(root)}), \
                    patch.object(shared, "ROOT", root), patch.object(shared.Store, "collect",
                        side_effect=[shared.StoreBusy("busy"), {"evicted": []}, {"evicted": []}]), \
                    patch.object(backend, "_retain_package_backups", wraps=backend._retain_package_backups) as retain, \
                    redirect_stdout(io.StringIO()) as output:
                self.assertEqual(backend.main(["maintain-packages"]), 75)
                partial = json.loads(output.getvalue().splitlines()[-1])
                self.assertEqual(partial["state"], "deferred-busy")
                digest = partial["current_receipt_sha256"]
                self.assertEqual(backend.main(["maintain-packages", "--retry-current", digest]), 0)
                self.assertEqual(retain.call_count, 1)
                self.assertEqual(backend.main(["maintain-packages", "--retry-current", "e"*64]), 0)
                self.assertEqual(retain.call_count, 2)

    def test_retention_accepts_cuda_target_changes_in_the_verified_rotation_chain(self):
        fixture = fixtures.BackendPackageTests()
        original = fixture._receipt_for_manifest
        targets = iter(['89-real', '90-real', '89-real', '90-real'])
        def receipt(*args, **kwargs):
            value = original(*args, **kwargs)
            value['build']['cuda_architectures'] = next(targets)
            return value
        with tempfile.TemporaryDirectory() as temporary:
            root = Path(temporary)
            with patch.object(fixture, '_receipt_for_manifest', receipt):
                package, control, _ = fixture._rotated_package_fixture(root, versions=3)
            current, raw, _ = backend._validated_package(package, 'current', exclude_development_control=True)
            backend._retain_package_backups(package, control, current, raw)
            self.assertEqual(len(list((control / backend.PACKAGE_BACKUPS_DIRNAME).iterdir())), 1)

    def test_shared_cargo_changes_only_package_cache_home(self):
        with tempfile.TemporaryDirectory() as temporary:
            build = Path(temporary)
            with patch.dict(os.environ, {"FULLMAG_SHARED_CARGO_HOME": ""}):
                self.assertEqual(backend._cargo_home(build), str(build / "cargo"))
            with patch.dict(os.environ, {"FULLMAG_SHARED_CARGO_HOME": "/tmp/foreign"}):
                with self.assertRaises(backend.BackendBuildError):
                    backend._cargo_home(build)


if __name__ == "__main__":
    unittest.main()
