"""DEV linker policy, diagnostics and publication without running a compiler."""
import argparse
from contextlib import ExitStack
import hashlib
import json
import os
from pathlib import Path
import shutil
import subprocess
import sys
import tempfile
import unittest
from unittest.mock import patch

ROOT = Path(__file__).resolve().parents[1]
sys.path.insert(0, str(ROOT / "docker/all-in-one"))
import backend_dev as backend
import backend_package_profile as policy
import backend_shared_store as shared
import test_docker_backend_dev as fixtures
from test_backend_package_metrics import elf


class PackageProfileTests(unittest.TestCase):
    def setUp(self):
        stack = ExitStack()
        self.addCleanup(stack.close)
        self.root = Path(stack.enter_context(tempfile.TemporaryDirectory()))
        stack.enter_context(patch.dict(os.environ, {"FULLMAG_DEV_CUDA_ARCHITECTURES": "86-real",
                                                    "FULLMAG_BACKEND_CARGO_PROFILE": "backend-dev"},
                                       clear=True))
        self.fixture = fixtures.BackendPackageTests()
        self.manifest_path, self.manifest = self.fixture._live_manifest(self.root)
        self.toolchain = self.fixture._toolchain_fixture()
        self.versions = {name: name + " version 1" for name in policy.TOOLS}
        self.probe = stack.enter_context(patch.object(policy, "tool_versions", return_value=self.versions))
        self.proofs = stack.enter_context(patch.dict(policy.REVIEWED_QUALIFICATIONS, {}, clear=True))

    def identity(self):
        return backend._shared_package_identity(self.manifest_path, self.toolchain, "86-real")

    def approve_fixture(self):
        os.environ[policy.PROFILE_ENV] = "link-zlib-v1"
        key = policy.qualification_key(self.toolchain, "86-real", self.versions)
        self.proofs[key] = {check: hashlib.sha256(check.encode()).hexdigest() for check in policy.CHECKS}
        return self.proofs[key]

    def test_address_probe_uses_small_batches_stops_after_first_real_source_line(self):
        elf_info = {"loadable_sections": [{"name": ".text", "address": 256, "bytes": 3200}]}
        with patch.object(policy, "_run", side_effect=["??\n??:0", "function\nworker.rs:14"]) as run:
            policy._check_symbols(7, elf_info, "bin/fullmag-api")
        self.assertEqual(run.call_count, 2)
        addresses = [call.args[1][4:] for call in run.call_args_list]
        self.assertEqual([len(batch) for batch in addresses], [4, 4])
        self.assertEqual(len(set(sum(addresses, []))), 8)

    def test_symbol_probe_timeouts_have_a_distinct_bounded_diagnostic(self):
        with patch.object(policy.subprocess, "run", side_effect=subprocess.TimeoutExpired("addr2line", 120)) as run:
            with self.assertRaisesRegex(policy.PackageProfileError, "timed out.*addr2line"):
                policy._run("addr2line", ["-e", "test"])
            self.assertEqual(run.call_args.kwargs["timeout"], 120)

    def test_baseline_requires_no_tools_and_old_receipts_are_still_admitted(self):
        self.assertEqual(self.identity()["build"]["package_profile"]["name"], "baseline-v1")
        old = self.fixture._receipt_for_manifest([], self.manifest, self.toolchain)
        old["build"].pop("package_profile", None)
        self.assertTrue(backend._package_matches_source_identity(
            old, self.manifest_path, self.toolchain, "backend-dev"))
        self.probe.assert_not_called()
        self.approve_fixture()
        self.assertFalse(backend._package_matches_source_identity(
            old, self.manifest_path, self.toolchain, "backend-dev"))

    def test_key_and_receipt_change_with_profile_without_relaxing_rotation_rules(self):
        baseline = self.identity()
        self.approve_fixture()
        compact = self.identity()
        self.assertNotEqual(shared.key_for(baseline), shared.key_for(compact))
        profile = compact["build"]["package_profile"]
        self.assertEqual(profile["tools"], self.versions)
        self.assertIn("-Clink-arg=-Wl,--compress-debug-sections=zlib", profile["rustflags"])
        self.assertIn("qualification_sha256", profile)
        self.assertNotIn("package_profile", backend.BACKEND_BUILD_IDENTITY_FIELDS)
        changed = dict(self.versions, gcc="other")
        self.probe.return_value = changed
        with self.assertRaisesRegex(backend.BackendBuildError, "qualification"):
            self.identity()

    def test_unknown_profile_partial_proof_and_ambient_bypass_are_rejected(self):
        for name in ("strip", "link-zlib-v1"):
            os.environ[policy.PROFILE_ENV] = name
            os.environ["FULLMAG_PACKAGE_QUALIFIED"] = "1"
            with self.assertRaises(backend.BackendBuildError):
                self.identity()
        for missing in ("T08", "T15", "offline-symbols", "fem-gpu", "performance"):
            proof = self.approve_fixture()
            del proof[missing]
            with self.assertRaises(backend.BackendBuildError):
                self.identity()
        self.approve_fixture()
        with patch.dict(os.environ, {"CARGO_ENCODED_RUSTFLAGS": "-Cstrip=symbols"}), \
                self.assertRaises(backend.BackendBuildError):
            self.identity()
        with patch.object(policy, "tool_versions", side_effect=policy.PackageProfileError("tool missing")), \
                self.assertRaisesRegex(backend.BackendBuildError, "tool missing"):
            self.identity()

    def prepare(self, *, compression="zlib", symbol="function\nworker.rs:14\n",
                rpath="$ORIGIN/../lib", hardlink=False):
        self.approve_fixture()
        package = self.root / "package"
        package.mkdir()
        build = self.root / "build"
        build.mkdir()
        control = backend._ensure_package_development_root(package)
        candidate = control / backend.PACKAGE_CANDIDATES_DIRNAME / ".backend-package-candidate-fixture"
        candidate.mkdir()
        backend._write_candidate_marker(candidate, package, build, state="building")
        fixture = self.fixture._package_workspace(self.root)
        workspace = build / "workspace"
        workspace.mkdir()
        args = argparse.Namespace(source_tar=None, manifest=self.manifest_path,
                                  source_root=self.root, git_common_root=self.root)
        capsule = self.manifest["source_manifest"]
        native = self.manifest["native_source_identity"]
        materialized = workspace, capsule, native, "b" * 64, None, backend.LIVE_SOURCE_MODE

        def fake_make(command, target, env, log):
            self.assertEqual(command[-1], "install-cli-dev")
            self.assertEqual(env["FULLMAG_INTERNAL_PACKAGE_PROFILE"], "link-zlib-v1")
            self.assertIn("-Clink-arg=-Wl,--compress-debug-sections=zlib", env["CARGO_ENCODED_RUSTFLAGS"])
            source = fixture / ".fullmag/local"
            (source / "direct-backend-build.log").unlink()
            shutil.copytree(source, candidate, dirs_exist_ok=True)
            for relative in backend.REQUIRED_PACKAGE_PATHS:
                if relative.startswith("bin/") or relative == "_fullmag_core.so":
                    (candidate / relative).write_bytes(elf(compressed=compression))
            if hardlink:
                os.link(candidate / "bin/fullmag-api", package / "old")
            log.write_bytes(b"fixture\n")
            return 0

        def fake_tool(name, arguments, **options):
            self.assertIn("/proc/self/fd/", " ".join(arguments))
            if name == "patchelf":
                return rpath
            self.assertEqual(name, "addr2line")
            return symbol

        with (patch.object(backend, "PACKAGE_ROOT", package),
              patch.object(backend, "_materialize_source", return_value=materialized),
              patch.object(backend, "_verify_shadow_source"),
              patch.object(backend, "_run_canonical_make", side_effect=fake_make),
              patch.object(policy, "_run", side_effect=fake_tool)):
            backend._prepare_locked(args, build, candidate, 1, self.toolchain, candidate)
        return candidate

    def test_linked_candidate_verified_before_receipt_with_original_source_and_final_hashes(self):
        candidate = self.prepare()
        receipt, _, _ = backend._validated_package(candidate, "fixture", exclude_candidate_marker=True)
        self.assertEqual(receipt["build"]["package_profile"], self.identity()["build"]["package_profile"])
        self.assertEqual(receipt["source"]["resolved_commit"], self.manifest["resolved_commit"])
        self.assertEqual(receipt["artifacts"], backend._hash_package(candidate))
        self.assertTrue(backend._package_matches_source_identity(
            receipt, self.manifest_path, self.toolchain, "backend-dev"))
        receipt["build"]["package_profile"]["tools"]["gcc"] = "drift"
        self.assertFalse(backend._package_matches_source_identity(
            receipt, self.manifest_path, self.toolchain, "backend-dev"))

    def test_bad_line_table_missing_symbol_or_rpath_and_prelinked_output_stop_before_sealing(self):
        for changes in (dict(compression="plain"), dict(symbol="??\n??:0\n"),
                        dict(rpath="/build/workspace"), dict(hardlink=True)):
            with self.subTest(changes=changes), tempfile.TemporaryDirectory() as d:
                self.root = Path(d)
                with self.assertRaisesRegex(backend.BackendBuildError, "debug information|lookup failed|RPATH|private"):
                    self.prepare(**changes)
                self.assertFalse(list(self.root.rglob("backend-build-receipt.json")))
                marker = next(self.root.rglob(backend.PACKAGE_CANDIDATE_MARKER))
                self.assertEqual(json.loads(marker.read_text())["state"], "building")

    def test_release_and_baseline_never_inherit_an_internal_selector(self):
        for profile in (None, policy.baseline()):
            environment = {"FULLMAG_INTERNAL_PACKAGE_PROFILE": "link-zlib-v1", "RUSTFLAGS": "-Copt-level=1"}
            policy.configure_make(environment, profile)
            self.assertEqual(environment, {"RUSTFLAGS": "-Copt-level=1"})

    def test_make_guard_rejects_bad_profile_release_and_unmanaged_builds(self):
        source = (ROOT / "Makefile").read_text()
        start = source.index("install-cli install-cli-dev install-cli-static:\n")
        guard = source[start:].split("\n", 1)[1].split("\n\t@set -e;", 1)[0].lstrip("\t@")
        for profile, target, direct, code in (("bad", "install-cli-dev", "1", 2),
                                               ("link-zlib-v1", "install-cli", "1", 2),
                                               ("link-zlib-v1", "install-cli-dev", "0", 2),
                                               ("baseline-v1", "install-cli", "0", 0)):
            environment = {"FULLMAG_INTERNAL_PACKAGE_PROFILE": profile, "FULLMAG_DIRECT_COMPOSE": direct,
                           "FULLMAG_BACKEND_CARGO_PROFILE": "backend-dev"}
            result = subprocess.run(["bash", "-c", guard.replace("$$", "$").replace("$@", target)],
                                    env=environment, capture_output=True)
            self.assertEqual(result.returncode, code, result.stderr)

    def test_profile_helper_is_in_image_and_make_guard_protects_release(self):
        from docker_dev import RUNTIME_IMAGE_CONTEXT_FILES
        from docker_dev_up import IMAGE_HELPER_SOURCES
        name = "backend_package_profile.py"
        pair = (name, "docker/all-in-one/" + name)
        self.assertIn(pair, RUNTIME_IMAGE_CONTEXT_FILES)
        self.assertIn(pair, IMAGE_HELPER_SOURCES)
        docker = ROOT / "docker/all-in-one"
        self.assertIn(" /opt/fullmag/" + name, (docker / "Dockerfile.backend").read_text())
        ignore = (docker / "Dockerfile.backend.dockerignore").read_text().splitlines()
        self.assertIn("!" + name, ignore)
        self.assertIn("!" + pair[1], ignore)
        makefile = (ROOT / "Makefile").read_text()
        self.assertIn("FULLMAG_INTERNAL_PACKAGE_PROFILE", makefile)
        self.assertLess(makefile.index("FULLMAG_INTERNAL_PACKAGE_PROFILE"), makefile.index("cargo_cli_api_build()"))


if __name__ == "__main__":
    unittest.main()
