"""Private post-link trials without a compiler, engine, installed ELF tools or live packages."""

import contextlib
import io
import json
import os
from pathlib import Path
import sys
import tempfile
import unittest
from unittest.mock import patch

ROOT = Path(__file__).resolve().parents[1]
sys.path.insert(0, str(ROOT / "docker/all-in-one"))
import backend_dev as backend
import backend_package_profile as policy
import test_docker_backend_dev as fixtures
from test_backend_package_metrics import elf


CANDIDATE = "candidate-zlib-v1"


@unittest.skipUnless(sys.platform == "linux", "DEV trials require Linux descriptors")
class PackageTrialTests(unittest.TestCase):
    def setUp(self):
        stack = contextlib.ExitStack()
        self.addCleanup(stack.close)
        self.root = Path(stack.enter_context(tempfile.TemporaryDirectory()))
        stack.enter_context(patch.dict(os.environ, {
            "FULLMAG_PRIVATE_GROUP_STORAGE": "group-volume-v1",
            "FULLMAG_BACKEND_CARGO_PROFILE": "backend-dev",
            "FULLMAG_DEV_CUDA_ARCHITECTURES": "86-real",
        }, clear=True))
        fixture = fixtures.BackendPackageTests()
        _, manifest = fixture._live_manifest(self.root)
        self.toolchain = fixture._toolchain_fixture()
        self.package, _ = fixture._published_package(self.root)
        for relative in backend.REQUIRED_PACKAGE_PATHS:
            if relative.startswith("bin/") or relative == "_fullmag_core.so":
                (self.package / relative).write_bytes(elf())
        self.receipt = fixture._receipt_for_manifest(backend._hash_package(self.package), manifest, self.toolchain)
        self.receipt["build"]["cuda_architectures"] = "86-real"
        backend._write_json(self.package / "backend-build-receipt.json", self.receipt, "trial fixture")
        self.before = self.inventory()
        self.build = self.root / "build"
        self.trial_root = self.build / "package-trial-v1"
        self.control = self.root / "control/backend"
        self.build.mkdir()
        self.control.mkdir(parents=True)
        for name, value in (("BUILD_ROOT", self.build), ("PACKAGE_ROOT", self.package),
                            ("BACKEND_CONTROL_ROOT", self.control)):
            stack.enter_context(patch.object(backend, name, value))
        self.versions = {name: name + " version 1" for name in ("addr2line", "readelf", "objcopy")}
        self.probe = stack.enter_context(patch.object(policy, "tool_versions", return_value=self.versions))
        self.tools = stack.enter_context(patch.object(policy, "_run", side_effect=lambda name, *a, **k:
            {"readelf": "Dynamic section at offset 0x230 contains 1 entries:\n 0x0000 (NULL) 0x0", "addr2line": "function\nworker.rs:14\n",
             "objcopy": "objcopy fixture v1"}[name]))
        self.guard = stack.enter_context(patch.dict(policy.REVIEWED_QUALIFICATIONS, {}, clear=True))
        stack.enter_context(patch.object(backend, "_toolchain_identity", return_value=("image", self.toolchain)))
        self.cache = {"schema": backend.BACKEND_CACHE_RECEIPT_SCHEMA, "unit_key": "test-key",
                      "runtime_image_id": "sha256:" + "f" * 64, "cargo_profile": "backend-dev"}
        backend._write_json(self.control / "cache.json", self.cache, "fixture")
        stack.enter_context(patch.object(backend, "CACHE_RECEIPT_PATH", self.control / "cache.json"))
        for key, value in {"FULLMAG_BACKEND_CACHE_UNIT_KEY": "test-key",
                           "FULLMAG_BACKEND_RUNTIME_IMAGE_ID": self.cache["runtime_image_id"]}.items():
            os.environ[key] = value
        for call in ("_publish_completed_build", "_publish_runtime_provenance", "_backend_cache_receipt",
                     "_prepare_with_shared_package", "_serve", "_start", "_run_canonical_make",
                     "_prepare_locked", "_cleanup_group_build_outputs"):
            stack.enter_context(patch.object(backend, call, side_effect=AssertionError(call)))
        self.transform = stack.enter_context(patch("backend_package_trial._compress", side_effect=self.compress))

    def inventory(self):
        return {p.relative_to(self.package): (p.lstat().st_ino, p.lstat().st_mode, p.read_bytes())
                for p in self.package.rglob("*") if p.is_file()}

    def compress(self, source, target):
        self.assertEqual(os.fstat(source).st_nlink, 0)
        self.assertEqual(os.pread(source, len(elf()), 0), elf())
        self.assertEqual(os.fstat(target).st_nlink, 1)
        self.assertEqual(os.fstat(target).st_size, 0)
        self.assertTrue(Path(os.readlink(f"/proc/self/fd/{target}")).is_relative_to(self.trial_root))
        os.write(target, elf(compressed="zlib"))

    def trial(self, profile=CANDIDATE, *, expected=0, changed=False):
        stream, errors = io.StringIO(), io.StringIO()
        with contextlib.redirect_stdout(stream), contextlib.redirect_stderr(errors):
            code = backend.main(["measure-package", "--profile", profile])
        self.assertEqual(code, expected, errors.getvalue())
        if not changed:
            self.assertEqual(self.before, self.inventory())
        self.assertEqual(self.guard, {})
        if not expected:
            return json.loads(stream.getvalue())
        self.assertFalse(stream.getvalue())

    def test_private_trial_checks_dynamic_paths_without_patchelf(self):
        def probe(name, args, **kwargs):
            self.assertNotEqual(name, "patchelf")
            if args == ["--version"]:
                return name + " version 1"
            if name == "readelf":
                return "Dynamic section at offset 0x230 contains 1 entries:\n 0x0000 (NULL) 0x0"
            self.assertEqual(name, "addr2line")
            return "function\nworker.rs:14\n"
        self.tools.side_effect = probe
        report = self.trial()
        self.assertIn("readelf", report["metrics"]["profile"]["package_profile"]["tools"])
        self.assertEqual(report["search_paths"]["bin/fullmag-api"], [])
        self.assertFalse(report["published"])
        for bad in ("Malformed", " 0x0000 (RPATH) Library rpath: [/untrusted]"):
            def mismatch(name, args, **kwargs):
                raw = probe(name, args, **kwargs)
                if name == "readelf" and args != ["--version"]:
                    return bad if bad == "Malformed" else raw + "\n" + bad
                return raw
            self.tools.side_effect = mismatch
            self.trial(expected=2)

    def test_trial_never_publishes_or_approves_and_binds_the_same_inputs(self):
        baseline = self.trial(policy.BASELINE)
        self.transform.assert_not_called()
        trial = self.trial()
        self.assertEqual(trial["schema"], "fullmag.dev-package-trial.v1")
        self.assertEqual(trial["state"], "measured")
        self.assertEqual(trial["strategy"], "candidate-zlib")
        self.assertFalse(trial["published"])
        self.assertEqual(trial["qualification"], "NOT VERIFIED")
        self.assertEqual(trial["metrics"]["profile"]["package_profile"]["name"], CANDIDATE)
        self.assertEqual(trial["build_inputs_sha256"], baseline["build_inputs_sha256"])
        self.assertLess(trial["metrics"]["dwarf_bytes"], baseline["metrics"]["dwarf_bytes"])
        for name in ("cpu_ns", "written_bytes", "peak_staged_payload_bytes", "hash_ns", "validation_ns"):
            self.assertGreaterEqual(trial["observations"][name], 0)
        self.assertGreater(self.transform.call_count, 0)
        self.assertFalse(self.trial_root.exists())
        report = self.control / "package-trials" / (CANDIDATE + ".json")
        self.assertEqual(trial, json.loads(report.read_bytes()))
        self.assertFalse(list(self.build.rglob("backend-build-receipt.json")))
        with patch.dict(os.environ, {policy.PROFILE_ENV: CANDIDATE}):
            with self.assertRaises(policy.PackageProfileError):
                policy.resolve(self.toolchain, "86-real")

    def test_unmanaged_unavailable_or_busy_refuses_before_copy(self):
        for key, value in (("FULLMAG_PRIVATE_GROUP_STORAGE", ""), ("FULLMAG_BACKEND_CARGO_PROFILE", "release"),
                           ("FULLMAG_BACKEND_CACHE_UNIT_KEY", "another"), ("FULLMAG_DEV_CUDA_ARCHITECTURES", "all")):
            with self.subTest(key=key), patch.dict(os.environ, {key: value}):
                self.trial(expected=2)
        with patch.object(backend, "_preflight_candidate_storage", side_effect=backend.BackendBuildError("full")):
            self.trial(expected=2)
        with backend._runtime_build_lock(self.build):
            self.trial(expected=75)
        self.probe.side_effect = policy.PackageProfileError("missing tool")
        self.trial(expected=2)
        self.transform.assert_not_called()
        self.assertFalse(self.trial_root.exists())

    def test_measurement_proves_lossless_debug_sections_without_claiming_stack_qualification(self):
        import zlib
        with patch.object(policy, "_check_symbols", side_effect=AssertionError("runtime qualification")):
            result = self.trial()
        self.assertEqual(result["debug_evidence"], "decoded-sections-sha256")
        self.assertEqual(result["stack_qualification"], "NOT VERIFIED")
        plain = zlib.compress(b"l" * 4096)
        alien = zlib.compress(b"m" * 4096)
        self.assertEqual(len(plain), len(alien))
        original = elf(compressed="zlib")
        self.assertIn(plain, original)
        for data in (alien, plain[:-1]+b"!", bytes(len(plain))):
            self.transform.side_effect = lambda _, out: os.write(out, original.replace(plain, data))
            self.trial(expected=2)
            self.assertFalse(self.trial_root.exists())

    def test_no_space_missing_symbols_or_different_build_id_fail_closed(self):
        for action in (OSError("ENOSPC"),
                       lambda _, out: os.write(out, elf(compressed="zlib").replace(b"ABCD", b"XXXX")),
                       lambda _, out: os.write(out, elf(stripped=True))):
            self.transform.side_effect = action
            self.trial(expected=2)
            self.assertFalse(self.trial_root.exists())
        self.assertFalse((self.control / "package-trials" / (CANDIDATE + ".json")).exists())

    def test_changed_current_receipt_rejects_trial_without_restoring_over_it(self):
        receipt = self.package / "backend-build-receipt.json"
        def change(source, target):
            self.compress(source, target)
            receipt.write_bytes(receipt.read_bytes() + b"\n")
        self.transform.side_effect = change
        self.trial(expected=2, changed=True)
        self.assertTrue(receipt.read_bytes().endswith(b"\n\n"))
        self.assertFalse(self.trial_root.exists())

    def test_preexisting_stage_or_symlink_blocks_resume(self):
        self.trial_root.symlink_to(self.package)
        self.trial(expected=2)
        self.trial_root.unlink()
        self.trial_root.mkdir()
        unknown = self.trial_root / "owner.json"
        unknown.write_text("foreign")
        self.trial(expected=2)
        self.assertEqual(unknown.read_text(), "foreign")
        self.transform.assert_not_called()

    def test_replaced_output_is_never_chmodded_or_cleaned(self):
        replaced = []
        def substitute(source, target):
            self.compress(source, target)
            name = Path(os.readlink(f"/proc/self/fd/{target}"))
            replacement = self.root / "replacement"
            replacement.write_bytes(b"foreign")
            replacement.chmod(0o400)
            os.replace(replacement, name)
            replaced.append(name)
        self.transform.side_effect = substitute
        self.trial(expected=2)
        self.assertEqual(replaced[0].read_bytes(), b"foreign")
        self.assertEqual(replaced[0].stat().st_mode & 0o777, 0o400)

    def test_guest_image_contains_trial_helper(self):
        from docker_dev import RUNTIME_IMAGE_CONTEXT_FILES
        from docker_dev_up import IMAGE_HELPER_SOURCES
        name = "backend_package_trial.py"
        pair = (name, "docker/all-in-one/" + name)
        self.assertIn(pair, RUNTIME_IMAGE_CONTEXT_FILES)
        self.assertIn(pair, IMAGE_HELPER_SOURCES)
        docker = ROOT / "docker/all-in-one"
        self.assertIn(" /opt/fullmag/" + name, (docker / "Dockerfile.backend").read_text())
        ignore = (docker / "Dockerfile.backend.dockerignore").read_text().splitlines()
        for filename in pair:
            self.assertIn("!" + filename, ignore)

    def test_unexpected_hardlink_blocks_cleanup_and_next_attempt(self):
        def link(source, target):
            self.compress(source, target)
            os.link(os.readlink(f"/proc/self/fd/{target}"), self.root / "other")
        self.transform.side_effect = link
        self.trial(expected=2)
        self.trial(expected=2)
        self.assertEqual((self.root / "other").stat().st_nlink, 2)
        self.assertEqual(self.transform.call_count, 1)


if __name__ == "__main__":
    unittest.main()
