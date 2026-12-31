"""DEV shadow evidence never changes the package, its v1 key or its provenance."""
from contextlib import ExitStack, redirect_stderr, redirect_stdout
import copy
import hashlib
import io
import json
import os
from pathlib import Path
import subprocess
import sys
import tempfile
import unittest
from unittest.mock import patch

ROOT = Path(__file__).resolve().parents[1]
sys.path.insert(0, str(ROOT / "docker/all-in-one"))
import backend_dev as backend
import backend_dev_inputs as shadow
import backend_source as source
import backend_shared_store as shared
import test_docker_backend_dev as fixtures


def digest(data):
    return hashlib.sha256(data).hexdigest()


class ShadowTests(unittest.TestCase):
    def setUp(self):
        stack = ExitStack()
        self.addCleanup(stack.close)
        self.root = Path(stack.enter_context(tempfile.TemporaryDirectory()))
        self.source = self.root / "source"
        self.package = self.root / "package"
        self.control = self.root / "control/backend"
        for path in (self.source, self.package, self.control):
            path.mkdir(parents=True)
        for key, value in (("BACKEND_CONTROL_ROOT", self.control), ("PACKAGE_ROOT", self.package),
                           ("PROVENANCE_PATH", self.control / "runtime-provenance.json")):
            stack.enter_context(patch.object(backend, key, value))
        stack.enter_context(patch.dict(os.environ, {
            "FULLMAG_PRIVATE_GROUP_STORAGE": "group-volume-v1",
            "FULLMAG_BACKEND_CACHE_UNIT_KEY": "a" * 64, "FULLMAG_DEV_CUDA_ARCHITECTURES": "86-real",
            "FULLMAG_RUNTIME_IMAGE_ID": "sha256:" + "6" * 64,
            "FULLMAG_SHARED_BACKEND_STORE": str(shared.ROOT),
        }, clear=True))
        self.fixture = fixtures.BackendPackageTests()
        self.toolchain = self.fixture._toolchain_fixture()
        self.relative = "crates/fullmag-api/src/main.rs"
        (self.source / self.relative).parent.mkdir(parents=True)
        self.report = self.control / shadow.REPORT
        self.provenance = self.control / "runtime-provenance.json"
        self.provenance.write_bytes(b"existing bound runtime evidence\n")

    def capture(self, *, status=None, commit="1", content=b"rust", extra=None, executable=False,
                deleted=None, excluded=None, unknown=False, untracked=False):
        path, document = self.fixture._live_manifest(self.root, commit=commit * 40, capture_id="selected")
        entry = self.source / self.relative
        entry.write_bytes(content)
        entry.chmod(0o755 if executable else 0o644)
        files = {self.relative: content, **(extra or {})}
        inventory = [{"path": name, "size": len(data), "sha256": digest(data), "type": "file",
                      "mode": "100755" if name == self.relative and executable else "100644"}
                     for name, data in sorted(files.items())]
        capsule = document["source_manifest"]
        capsule.update({"files": inventory, "deleted": deleted or [], "excluded": excluded or [],
                        "included_untracked": [self.relative] if untracked else []})
        if unknown:
            capsule["new_generator"] = "unknown"
        capsule["source_digest"] = backend._source_manifest_digest(capsule)
        index = [{"stage": 0, "mode": "100644", "object_id": ("a" if status == " M" else "b") * 40}]
        native = source._live_native_identity(
            self.source, self.root / "git", commit * 40, commit.encode(),
            [{"status": status, "paths": [self.relative]}] if status else [],
            {} if untracked else {self.relative: index}, set())
        document.update({"source_digest": capsule["source_digest"], "native_source_identity": native,
                         "source_snapshot_sha256": native["source_snapshot_sha256"],
                         "source_manifest_sha256": digest(backend._canonical(capsule))})
        del document["live_manifest_sha256"]
        document["live_manifest_sha256"] = digest(backend._canonical(document))
        backend._write_json(path, document, "source fixture")
        identity = backend._shared_package_identity(path, self.toolchain, "86-real")
        records = [{"path": "bin/fullmag-api", "mode": "100755", "size": 6, "sha256": digest(b"binary")}]
        receipt = self.fixture._receipt_for_manifest(records, document, self.toolchain)
        receipt["source"].update({"manifest_sha256": digest(path.read_bytes()),
                                  "runtime_source_digest": identity["runtime_source_digest"]})
        receipt["operation"] = "direct-compose-build"
        receipt["build"] = identity["build"]
        receipt["shared_package"] = {"schema": shared.SCHEMA, "key": shared.key_for(identity),
                                     "inputs": identity, "reuse": "publisher"}
        return path, receipt, backend._canonical(receipt)

    def launch(self, selected, previous=None, action="published", contracts=()):
        manifest, receipt, raw = selected
        receipt_path = self.package / "backend-build-receipt.json"
        receipt_path.write_bytes(raw)
        old = None if previous is None else (previous[1], previous[2], {})
        backend._record_dev_inputs_shadow(manifest, self.toolchain, old, (receipt, raw), action, contracts)
        self.assertEqual(self.provenance.read_bytes(), b"existing bound runtime evidence\n")
        self.assertEqual(receipt_path.read_bytes(), raw)
        result = json.loads(self.report.read_bytes())
        self.assertFalse(result["authorizes_reuse"])
        self.assertEqual(result["mode"], "shadow-only")
        self.assertEqual(result["launch_binding"]["v1_decision"], action)
        return result

    def test_index_only_change_matches_effective_sources_without_becoming_a_real_cache_hit(self):
        first = self.capture(status=" M")
        original = self.launch(first)
        self.assertIsNone(original["comparison"]["projected_match"])
        staged = self.capture(status="M ")
        self.assertFalse(backend._package_matches_fresh_live_manifest(
            first[1], staged[0], self.toolchain, "backend-dev"))
        self.assertNotEqual(first[1]["shared_package"]["key"], staged[1]["shared_package"]["key"])
        report = self.launch(staged, first)
        self.assertTrue(report["comparison"]["projected_match"])
        self.assertTrue(report["comparison"]["index_changed"])
        self.assertEqual(report["comparison"]["previous_build_origin"], original["build_origin"])
        self.assertNotEqual(original["build_origin"]["snapshot"], report["build_origin"]["snapshot"])
        self.assertNotEqual(original["dev_inputs_v2"]["index_sha256"], report["dev_inputs_v2"]["index_sha256"])
        self.assertEqual(original["dev_inputs_v2"]["effective_sha256"], report["dev_inputs_v2"]["effective_sha256"])
        self.assertEqual(report["qualification"], "NOT VERIFIED")

    def test_matching_untracked_then_staged_file_has_identical_effective_input(self):
        first = self.capture(status="??", untracked=True)
        self.launch(first)
        selected = self.capture(status="A ")
        self.assertTrue(self.launch(selected, first)["comparison"]["projected_match"])

    def test_narrow_presentation_change_keeps_actual_build_origin_and_raw_hashes_distinct(self):
        ui = "apps/control-room/src/modules/chart/Chart.tsx"
        first = self.capture(extra={ui: b"old", "docs/guides/usage.md": b"old"})
        original = self.launch(first)
        self.assertEqual(original["build_origin"]["raw_receipt_sha256"], digest(first[2]))
        self.assertEqual(original["build_origin"]["shared_canonical_sha256"], digest(shared.canonical(first[1])))
        self.assertNotEqual(original["build_origin"]["raw_receipt_sha256"],
                            original["build_origin"]["shared_canonical_sha256"])
        second = self.capture(commit="2", extra={ui: b"new", "docs/guides/usage.md": b"new"})
        report = self.launch(second, first)
        self.assertTrue(report["comparison"]["projected_match"])
        self.assertTrue(report["comparison"]["presentation_changed"])
        self.assertEqual(report["comparison"]["previous_build_origin"]["commit"], "1" * 40)
        self.assertEqual(report["launch_binding"]["checkout_commit"], "2" * 40)
        self.assertEqual(report["build_origin"]["commit"], "2" * 40)
        self.assertEqual(report["build_origin"]["codec"]["shared"], "json-ascii-sorted-compact-no-lf-v1")

    def test_runtime_changes_modes_removals_gitlinks_unknowns_and_dirty_transition_do_not_match(self):
        for mutation in (
                {"content": b"different rust"}, {"executable": True}, {"deleted": ["crates/removed.rs"]},
                {"excluded": [{"path": "external_solvers/3", "type": "gitlink", "pinned_commit": "a" * 40}]},
                {"status": " M"}, {"unknown": True},
                *({"extra": {path: b"source"}} for path in (
                    "Makefile", "scripts/resolve_llg_rk45_build_binding.py", "crates/generated/build.rs",
                    "examples/model.py", "examples/output/fixture.zarr/0", "docs/diagram.png",
                    "docs/physics/method.md", "apps/control-room/schema.json", "Cargo.lock",
                    "backends/fdm/CMakeLists.txt", "benchmarks/fem-llg/qualification-registry-v1.json"))):
            with self.subTest(mutation=mutation):
                first = self.capture()
                self.launch(first)
                self.assertFalse(self.launch(self.capture(**mutation), first)["comparison"]["projected_match"])

    def strict_hit(self, path, receipt):
        return backend._package_matches_fresh_live_manifest(receipt, path, self.toolchain, "backend-dev")

    def test_strict_package_hit_requires_compiled_version_and_native_environment(self):
        for name, old, new in (
            ("SOURCE_DATE_EPOCH", "1767225600", "1798761600"),
            ("FULLMAG_BUILD_VERSION", "build-a", "build-b"),
            ("FULLMAG_LLG_RK45_CONFIGURATION_SHA256", "2" * 64, "3" * 64),
            ("CUDACXX", "/private/toolchain/old/nvcc", "/private/toolchain/new/nvcc"),
            ("FULLMAG_FDM_ENABLE_MPI", "ON", "OFF"),
            ("FULLMAG_FDM_ENABLE_MKL", "OFF", "ON"),
            ("CFLAGS", "-O1", "-O2"),
            ("PKG_CONFIG_PATH", "/deps/one", "/deps/two"),
            ("PETSC_DIR", "/petsc/one", "/petsc/two"),
            ("FULLMAG_ENABLE_NVTX", "0", "1"),
            ("CARGO_BUILD_TARGET", "target-a", "target-b"),
            ("CARGO_PROFILE_BACKEND_DEV_OPT_LEVEL", "0", "2"),
            ("CARGO_TARGET_X86_64_UNKNOWN_LINUX_GNU_LINKER", "clang", "cc"),
            ("CARGO_TARGET_X86_64_UNKNOWN_LINUX_GNU_RUSTFLAGS", "-Clto", "-Cdebuginfo=0"),
        ):
            with self.subTest(name=name), patch.dict(os.environ, {name: old}):
                path, receipt, raw = self.capture()
                self.assertTrue(self.strict_hit(path, receipt))
                if name == "CUDACXX":
                    self.assertNotIn(old.encode(), raw)
                with patch.dict(os.environ, {name: new}):
                    self.assertFalse(self.strict_hit(path, receipt))
                    self.assertNotEqual(receipt["shared_package"]["key"],
                                        self.capture()[1]["shared_package"]["key"])
                    with patch.dict(os.environ, {"FULLMAG_SHARED_BACKEND_STORE": ""}):
                        self.assertFalse(self.strict_hit(path, receipt))
                self.assertTrue(self.strict_hit(path, receipt))

    def test_no_proof_or_empty_epoch_does_not_match_an_unset_epoch(self):
        path, receipt, _ = self.capture()
        with patch.dict(os.environ, {"FULLMAG_SHARED_BACKEND_STORE": ""}):
            self.assertTrue(self.strict_hit(path, receipt))
            with patch.dict(os.environ, {"SOURCE_DATE_EPOCH": ""}):
                self.assertFalse(self.strict_hit(path, receipt))
            receipt["build"].pop("dev_environment_sha256", None)
            self.assertFalse(self.strict_hit(path, receipt))

    def test_dev_does_not_build_or_reuse_external_libraries_based_on_a_directory_name(self):
        for name in ("FULLMAG_FDM_LIB_DIR", "FULLMAG_FEM_LIB_DIR", "FULLMAG_POSTPROCESS_LIB_DIR"):
            with self.subTest(name=name), patch.dict(os.environ, {name: "/unverified/lib"}):
                path, receipt, _ = self.capture()
                native = receipt["native_source_identity"]
                self.assertFalse(self.strict_hit(path, receipt))
                with self.assertRaisesRegex(backend.BackendBuildError, name):
                    backend._build_environment(self.root, self.root, native, 1)
                release = backend._build_environment(self.root, self.root, native, 1, "release")
                self.assertEqual(release[name], "/unverified/lib")

    def test_build_inputs_and_strict_qualifications_never_relax(self):
        for name, value in (("CFLAGS", "-O1"), ("RUSTFLAGS", "-Cdebuginfo=0"), ("CUDACXX", "other"),
                            ("FULLMAG_LLG_RK45_CONFIGURATION_SHA256", "9" * 64),
                            ("FULLMAG_SOURCE_GIT_COMMIT", "1" * 40), ("SOURCE_DATE_EPOCH", "1234"),
                            ("FULLMAG_RUNTIME_IMAGE_ID", "sha256:" + "3" * 64)):
            with self.subTest(name=name):
                first = self.capture()
                self.launch(first)
                with patch.dict(os.environ, {name: value}):
                    self.assertFalse(self.launch(self.capture(), first)["comparison"]["projected_match"])
        first = self.capture()
        self.launch(first)
        self.assertFalse(self.launch(self.capture(), first, action="recovery")["comparison"]["projected_match"])
        self.assertFalse(self.launch(self.capture(), first, contracts=("fem-cpu-threads",))[
            "comparison"]["projected_match"])

    def test_legacy_or_restored_consumer_cannot_invent_producer_inputs_from_launch(self):
        first = self.capture()
        result = self.launch(first, first, action="cache-hit")
        self.assertIsNone(result["dev_inputs_v2"])
        self.assertIsNone(result["comparison"]["projected_match"])
        self.launch(first)
        same = self.launch(first, first, action="cache-hit")
        self.assertTrue(same["comparison"]["projected_match"])
        restored = copy.deepcopy(first[1])
        restored["operation"] = "direct-compose-cache-reuse"
        restored["shared_package"].update({"reuse": "verified-hardlinks",
                                            "producer_receipt_sha256": "c" * 64})
        observed = self.launch((first[0], restored, backend._canonical(restored)), first)
        self.assertIsNone(observed["dev_inputs_v2"])
        self.assertEqual(observed["build_origin"]["kind"], "producer-reference")
        self.assertEqual(observed["build_origin"]["producer_receipt_sha256"], "c" * 64)
        self.assertNotIn("commit", observed["build_origin"])

    def test_stale_sidecar_changed_manifest_and_unknown_control_state_fail_without_poisoning_v1(self):
        first = self.capture()
        self.launch(first)
        report = json.loads(self.report.read_bytes())
        report["dev_inputs_v2"]["effective_sha256"] = "d" * 64
        self.report.write_text(json.dumps(report))
        result = self.launch(self.capture(status=" M"), first)
        self.assertIsNone(result["comparison"]["projected_match"])
        self.report.unlink()
        self.report.symlink_to(self.provenance)
        backend._record_dev_inputs_shadow(first[0], self.toolchain, None, first[1:], "published", ())
        self.assertTrue(self.report.is_symlink())
        self.assertEqual(self.provenance.read_bytes(), b"existing bound runtime evidence\n")

    def test_manifest_drift_after_first_read_leaves_no_fresh_comparison(self):
        manifest, receipt, raw = self.capture()
        (self.package / "backend-build-receipt.json").write_bytes(raw)
        original = backend._shared_package_identity
        def drift(*args, **kwargs):
            result = original(*args, **kwargs)
            manifest.write_bytes(manifest.read_bytes() + b" ")
            return result
        with patch.object(backend, "_shared_package_identity", side_effect=drift):
            backend._record_dev_inputs_shadow(manifest, self.toolchain, None, (receipt, raw), "published", ())
        self.assertFalse(self.report.exists())

    def test_only_generated_untracked_output_is_filtered_and_tracked_results_remain_bound(self):
        output = "examples/output/fixture.zarr/0"
        with patch.dict(os.environ, {"FULLMAG_SCRIPT_OUTPUT_ROOT": "/opt/fullmag/script-output",
                                     "FULLMAG_SCRIPT_OUTPUT_SOURCE_DIR": "/opt/fullmag/source/examples/output"}):
            files, _ = source._live_untracked_records((output + "\0examples/output/source.py\0").encode())
            self.assertEqual(files, ["examples/output/source.py"])
            previous = self.capture(extra={output: b"old"})
            self.launch(previous)
            report = self.launch(self.capture(extra={output: b"updated"}), previous)
            self.assertFalse(report["comparison"]["projected_match"])

    def test_start_keeps_strict_cache_hit_when_shadow_storage_fails(self):
        workspace = self.fixture._package_workspace(self.root)
        records = backend._copy_package(workspace, self.package)
        manifest, receipt, _ = self.capture()
        receipt["artifacts"] = records
        raw = backend._canonical(receipt)
        (self.package / "backend-build-receipt.json").write_bytes(raw)
        store = self.root / "shared"
        store.mkdir()
        events = []
        def publish(output, *, recovering, previous):
            self.assertEqual(output, self.package)
            self.assertTrue(recovering)
            self.assertEqual(previous, b"existing bound runtime evidence\n")
            events.append("publish")
        def comparison(*args):
            events.append("compare")
            raise OSError("no space")
        with (patch.dict(os.environ, {"FULLMAG_SHARED_BACKEND_STORE": str(store)}),
              patch.object(shared, "ROOT", store),
              patch.object(backend, "_capture_start_manifest", return_value=manifest),
              patch.object(backend, "_toolchain_identity", return_value=("image", self.toolchain)),
              patch.object(backend, "_backend_cache_receipt"),
              patch.object(backend, "_prepare_locked", side_effect=AssertionError("unexpected build")),
              patch.object(backend, "_publish_runtime_provenance", autospec=True, side_effect=publish),
              patch.object(backend, "_serve", side_effect=lambda *a: events.append("serve") or 0),
              patch.object(shadow, "record", side_effect=comparison)):
            result = backend.main(["start", "--output", str(self.package), "--build-root", str(self.root / "build")])
        self.assertEqual(result, 0)
        self.assertEqual(events, ["publish", "compare", "serve"])
        self.assertEqual(self.provenance.read_bytes(), b"existing bound runtime evidence\n")
        self.assertEqual((self.package / "backend-build-receipt.json").read_bytes(), raw)

    def test_changed_cuda_and_unknown_producer_are_strict_even_on_identical_files(self):
        first = self.capture()
        self.launch(first)
        with patch.dict(os.environ, {"FULLMAG_DEV_CUDA_ARCHITECTURES": "75-real"}):
            self.assertFalse(self.launch(self.capture(), first)["comparison"]["projected_match"])
        self.launch(first)
        receipt = copy.deepcopy(first[1])
        receipt["operation"] = "unknown"
        result = self.launch((first[0], receipt, backend._canonical(receipt)), first)
        self.assertFalse(result["comparison"]["projected_match"])
        self.assertIsNone(result["dev_inputs_v2"])

    def test_image_delivery_and_observer_failure_are_independent_of_serving(self):
        from docker_dev import RUNTIME_IMAGE_CONTEXT_FILES
        from docker_dev_up import IMAGE_HELPER_SOURCES
        name = "backend_dev_inputs.py"
        pair = (name, "docker/all-in-one/" + name)
        self.assertIn(pair, RUNTIME_IMAGE_CONTEXT_FILES)
        self.assertIn(pair, IMAGE_HELPER_SOURCES)
        docker = ROOT / "docker/all-in-one"
        self.assertIn(" /opt/fullmag/" + name, (docker / "Dockerfile.backend").read_text())
        self.assertIn("!" + pair[1], (docker / "Dockerfile.backend.dockerignore").read_text().splitlines())
        first = self.capture()
        with patch.object(shadow, "record", side_effect=OSError("disk full")):
            backend._record_dev_inputs_shadow(first[0], self.toolchain, None, first[1:], "published", ())
        self.assertFalse(self.report.exists())


@unittest.skipUnless(os.name == "posix", "guest Git capture requires Linux pipes")
class GitIndexReuseTests(unittest.TestCase):
    """Run the real capture, store, startup and provenance paths with a tiny package."""

    def git(self, *args):
        subprocess.run(["git", "-C", str(self.repo), *args], check=True, capture_output=True)

    def capture(self):
        return source.capture_live_source_manifest(self.repo, self.repo / ".git", self.build)

    def setUp(self):
        stack = ExitStack()
        self.addCleanup(stack.close)
        self.trace = io.StringIO()
        stack.enter_context(redirect_stdout(self.trace))
        stack.enter_context(redirect_stderr(self.trace))
        self.root = Path(stack.enter_context(tempfile.TemporaryDirectory()))
        unit = "a" * 64
        store = self.root / "shared"
        self.package = store / "groups" / unit
        self.build = self.root / "build"
        self.repo = self.root / "source"
        self.control = self.root / "control/backend"
        for path in (self.repo, self.build, self.package, self.control):
            path.mkdir(parents=True)
        self.receipt = self.package / "backend-build-receipt.json"
        self.provenance = self.control / "runtime-provenance.json"
        self.args = ["start", "--git-index-reuse", "--source-root", str(self.repo),
                     "--git-common-root", str(self.repo / ".git"), "--build-root", str(self.build)]
        fixture = fixtures.BackendPackageTests()
        self.toolchain = fixture._toolchain_fixture()
        stack.enter_context(patch.dict(os.environ, {
            "PATH": os.environ["PATH"], "FULLMAG_DEV_GIT_INDEX_REUSE": "1",
            "FULLMAG_PRIVATE_GROUP_STORAGE": "group-volume-v1",
            "FULLMAG_SESSION_STORAGE_PROFILE": "linux-native-v1",
            "FULLMAG_DOCKER_ROLE": "backend", "FULLMAG_BACKEND_CARGO_PROFILE": "backend-dev",
            "FULLMAG_BACKEND_CACHE_UNIT_KEY": unit, "FULLMAG_DEV_CUDA_ARCHITECTURES": "86-real",
            "FULLMAG_RUNTIME_IMAGE_ID": "sha256:" + "6" * 64,
            "FULLMAG_TOOLCHAIN_IMAGE_ID": self.toolchain["image_id"],
            "FULLMAG_SHARED_BACKEND_STORE": str(store), "FULLMAG_SHARED_BACKEND_GROUP": "groups/" + unit,
        }, clear=True))
        stack.enter_context(patch.object(shared, "ROOT", store))
        stack.enter_context(patch.object(backend, "PACKAGE_ROOT", self.package))
        stack.enter_context(patch.object(backend, "BACKEND_CONTROL_ROOT", self.control))
        stack.enter_context(patch.object(backend, "PROVENANCE_PATH", self.provenance))
        stack.enter_context(patch.object(backend, "_toolchain_identity",
                                         return_value=(self.toolchain["image_id"], self.toolchain)))
        self.serve = stack.enter_context(patch.object(backend, "_serve", return_value=0))
        self.git("init", "-q")
        self.git("config", "user.email", "dev@example.invalid")
        self.git("config", "user.name", "DEV")
        self.main = self.repo / "main.rs"
        self.main.write_bytes(b"fn main() {}\n")
        (self.repo / "Cargo.toml").write_text('[workspace]\n[workspace.package]\nversion = "1.2.3"\n')
        self.git("add", ".")
        self.git("commit", "-qm", "base")
        self.main.write_bytes(b"fn main() { run() }\n")
        (self.repo / "run.rs").write_bytes(b"fn run() {}\n")

        def assemble(args, build, candidate, jobs, toolchain, direct, **kwargs):
            workspace = fixture._package_workspace(self.root)
            records = fixture._copy_into_marked_candidate(workspace, candidate, self.package, build)
            doc, raw = backend._read_json(args.manifest, "test capture")
            capsule, native, _, live = backend._validate_live_manifest(doc)
            with patch.object(backend, "_copy_package", return_value=records):
                return backend._publish_completed_build(
                    workspace, candidate, {**capsule, "_live_manifest_sha256": live}, native, digest(raw), None,
                    backend.LIVE_SOURCE_MODE, toolchain, ["/usr/bin/make", "install-cli-dev"], "backend-dev",
                    cuda_architectures="86-real")

        with patch.object(backend, "_prepare_locked", side_effect=assemble):
            self.assertEqual(backend.main(self.args), 0, self.trace.getvalue())
        self.before = self.receipt.read_bytes()
        self.original_provenance = self.provenance.read_bytes()
        self.publisher = json.loads(self.before)
        self.git("add", ".")
        self.manifest = self.capture()
        self.document = json.loads(self.manifest.read_bytes())
        self.assertFalse(backend._package_matches_fresh_live_manifest(
            self.publisher, self.manifest, self.toolchain, "backend-dev"))

    def proof(self):
        return shadow.index_proof(backend, self.manifest, self.toolchain, self.publisher, self.before)

    def test_git_add_preserves_verified_publisher_and_records_both_snapshot_identities(self):
        inode = (self.package / "bin/fullmag-api").stat().st_ino
        with patch.object(backend, "_prepare_with_shared_package", side_effect=AssertionError("unexpected build")), \
                patch.object(backend, "_rotate_package", side_effect=AssertionError("unexpected generation")):
            self.assertEqual(backend.main(self.args), 0, self.trace.getvalue())
        self.assertEqual(self.serve.call_count, 2)
        self.assertEqual((self.package / "bin/fullmag-api").stat().st_ino, inode)
        self.assertEqual(self.receipt.read_bytes(), self.before)
        self.assertEqual(self.provenance.read_bytes(), self.original_provenance)
        report = json.loads((self.control / "dev-git-index-launch-v1.json").read_bytes())
        self.assertEqual(report["build_origin"]["raw_receipt_sha256"], digest(self.before))
        self.assertEqual(report["build_origin"]["shared_canonical_sha256"], digest(shared.canonical(self.publisher)))
        self.assertEqual(report["build_origin"]["snapshot"], self.publisher["source"]["source_snapshot_sha256"])
        self.assertEqual(report["launch_binding"]["checkout_snapshot"], self.document["source_snapshot_sha256"])
        self.assertNotEqual(report["launch_binding"]["checkout_snapshot"], report["build_origin"]["snapshot"])
        self.assertNotEqual(report["launch_binding"]["consumer"]["strict_key"],
                            self.publisher["shared_package"]["key"])
        self.assertEqual(report["dev_inputs_v2"]["effective_sha256"],
                         report["launch_binding"]["consumer"]["effective_sha256"])
        self.assertEqual(report["staged_files"], 2)

    def test_incomplete_provenance_never_authorizes_index_reuse(self):
        self.assertIsNotNone(self.proof())
        for data in (None, b"{", b'{"a":1,"a":2}', b'[]'):
            with self.subTest(data=data):
                if data is None:
                    self.provenance.unlink()
                else:
                    self.provenance.write_bytes(data)
                self.assertIsNone(self.proof())

    def test_index_hit_is_local_opt_in_and_requires_exact_build_and_runtime_qualifiers(self):
        self.assertIsNotNone(self.proof())
        for key, value in (("FULLMAG_DEV_GIT_INDEX_REUSE", "0"), ("FULLMAG_BACKEND_CACHE_UNIT_KEY", "b" * 64),
                           ("FULLMAG_RUNTIME_IMAGE_ID", "sha256:" + "3" * 64), ("RUSTFLAGS", "-Clto"),
                           ("FULLMAG_DEV_CUDA_ARCHITECTURES", "89-real"), ("FULLMAG_BACKEND_CARGO_PROFILE", "release"),
                           ("FULLMAG_SOURCE_SNAPSHOT_SHA256", self.document["source_snapshot_sha256"]),
                           ("FULLMAG_LLG_RK45_CONFIGURATION_SHA256", "9" * 64), ("FULLMAG_BUILD_VERSION", "pinned"),
                           ("FULLMAG_DOCKER_PREVIOUS_CONFIG_SHA256", "9" * 64),
                           ("FULLMAG_ACCEPTED_REATTACH_REQUEST", "request"), ("FULLMAG_CONTAINER_RECOVERY_TEST", "1")):
            with self.subTest(key=key), patch.dict(os.environ, {key: value}):
                self.assertIsNone(self.proof())
        with patch.dict(self.toolchain, {"dependency_manifest_sha256": "1" * 64}):
            self.assertIsNone(self.proof())
        for name in ("dev_git_index_origin", "unknown", "native_contracts", "operation"):
            altered = dict(self.publisher)
            if name == "dev_git_index_origin":
                del altered[name]
            else:
                altered[name] = "unknown"
            self.assertIsNone(shadow.index_proof(backend, self.manifest, self.toolchain,
                                                 altered, backend._canonical(altered)))

    def test_running_comparison_keeps_bound_evidence_and_does_not_replace_launch_reports(self):
        import docker_dev_up as up
        probe = up._SOURCE_PROBE.replace(repr(up.IMAGE_HELPER_SOURCES), "()")
        probe = probe.replace("/opt/fullmag/source-git", str(self.repo / ".git"))
        probe = probe.replace("/opt/fullmag/source", str(self.repo))
        output = io.StringIO()
        with patch.object(backend, "BUILD_ROOT", self.build), patch.object(sys, "path", list(sys.path)), \
                redirect_stdout(output):
            exec(compile(probe, "<running-source-probe>", "exec"), {})
        self.assertTrue(json.loads(output.getvalue().split("FULLMAG_SOURCE_MATCH_V1:")[1])["matches"])
        self.assertFalse((self.control / "dev-git-index-launch-v1.json").exists())
        report = json.loads((self.control / "dev-git-index-comparison-v1.json").read_bytes())
        self.assertEqual(report["launch_binding"]["phase"], "running-comparison")
        self.assertIn("probe_pid", report["launch_binding"])
        self.assertIn("capture_id", report["launch_binding"])
        self.assertEqual(self.provenance.read_bytes(), self.original_provenance)
        self.assertEqual(self.receipt.read_bytes(), self.before)

    def test_codegen_and_build_version_keep_the_compiled_source_identity(self):
        try:
            import build_version
        except ModuleNotFoundError as error:
            if error.name != "tomli":
                raise
            # The offline Python 3.10 probe has pip's copy of the TOML parser,
            # without the wheel builder's isolated build-system dependencies.
            from pip._vendor import tomli
            with patch.dict(sys.modules, {"tomli": tomli}):
                import build_version
        import docker_dev_codegen as codegen
        def execute(container, arguments, **options):
            probe = arguments[2].replace("/build/codegen-source-probe", str(self.build / "probe"))
            probe = probe.replace("/opt/fullmag/source-git", str(self.repo / ".git"))
            probe = probe.replace("/opt/fullmag/source", str(self.repo))
            output = io.TextIOWrapper(io.BytesIO())
            with patch.object(sys, "argv", ["-c", *arguments[3:]]), patch.object(sys, "path", list(sys.path)), \
                    redirect_stdout(output):
                exec(compile(probe, "<codegen-probe>", "exec"), {})
            return output.buffer.getvalue(), b""

        with patch.object(codegen, "_exec", side_effect=execute):
            source_probe, _ = codegen._probe_source("backend", "1" * 32, dev_index=True)
            strict_probe, _ = codegen._probe_source("backend", "2" * 32)
        provenance = json.loads(self.original_provenance)
        binary = provenance["binary_hashes"]["fullmag-api"]
        build, _, _ = codegen._validate_backend(self.publisher, provenance, digest(self.before),
                                                digest(self.original_provenance) + ":" + binary)
        self.assertFalse(codegen._source_matches(strict_probe, build))
        self.assertTrue(codegen._dev_source_matches(source_probe, build, digest(self.before)))
        self.assertEqual(source_probe["git_index"]["build_snapshot"], build["snapshot"])
        self.assertEqual(source_probe["git_index"]["checkout_snapshot"], self.document["source_snapshot_sha256"])
        def version(native):
            path = self.root / "source-identity.json"
            path.write_bytes(backend._canonical(native))
            return build_version.build_version_record(self.repo, path, source_date_epoch="1800000000")
        compiled = version(self.publisher["native_source_identity"])
        staged = version(source_probe["native_source_identity"])
        self.assertEqual(compiled["git_commit"], staged["git_commit"])
        self.assertNotEqual(compiled["version"], staged["version"])
        self.assertEqual(compiled["source_snapshot_sha256"], build["snapshot"])
        self.assertEqual(self.provenance.read_bytes(), self.original_provenance)

    def test_damaged_projection_and_recovery_profiles_never_permit_a_hit(self):
        with patch.dict(os.environ, {"FULLMAG_ISOLATED_SNAPSHOT_START": "/state"}):
            self.assertIsNone(self.proof())
        with patch.dict(os.environ, {"FULLMAG_DEVELOPMENT_TERMINAL_OBSERVATION_STDIN": "1"}):
            self.assertIsNone(self.proof())
        for value in (None, {}, {"dev_inputs_v2": "unknown"}):
            bad = {**self.publisher, "dev_git_index_origin": value}
            self.assertIsNone(shadow.index_proof(backend, self.manifest, self.toolchain, bad, backend._canonical(bad)))
        for field in ("unknown", "cargo_profile", "qualification", "binary_hashes", "execution_lanes"):
            with self.subTest(field=field):
                provenance = {**json.loads(self.original_provenance), field: "foreign"}
                self.provenance.write_bytes(backend._canonical(provenance))
                self.assertIsNone(self.proof())

    def test_source_drift_during_second_capture_aborts_before_handoff(self):
        capture = backend._capture_start_manifest
        count = 0
        def edit(*args):
            nonlocal count
            count += 1
            if count == 2:
                self.main.write_bytes(b"fn main() { changed() }\n")
            return capture(*args)
        with patch.object(backend, "_capture_start_manifest", side_effect=edit), \
                patch.object(backend, "_prepare_with_shared_package", side_effect=AssertionError("unexpected build")):
            self.assertEqual(backend.main(self.args), 2)
        self.assertEqual(count, 2)
        self.assertEqual(self.serve.call_count, 1)
        self.assertEqual(self.provenance.read_bytes(), self.original_provenance)
        self.assertEqual(self.receipt.read_bytes(), self.before)


if __name__ == "__main__":
    unittest.main()
