"""Interpreted native qualification integration; no native or Docker execution."""
import contextlib
import hashlib
import io
import os
from pathlib import Path
import sys
import tempfile
from types import SimpleNamespace
import unittest
from unittest.mock import patch

sys.path.insert(0, str(Path(__file__).resolve().parent))
import test_docker_backend_dev as fixtures
import backend_dev as backend
import backend_native_contracts as native_contracts
import docker_dev
import docker_volume_dev as volume

GATES = ("fem-demag-poisson",)


class NativeContractIntegrationTests(unittest.TestCase):
    def setUp(self):
        self.fixture = fixtures.BackendPackageTests(methodName="runTest")
        self.fixture.setUp()
        self.addCleanup(self.fixture.doCleanups)

    def test_shared_preview_requires_both_image_support_and_compose_environment(self):
        service = {"command": ["start"], "environment": {"FULLMAG_AUTO_CACHE_MAINTENANCE": "1"}}
        with patch.dict(os.environ, {"FULLMAG_DEV_SHARED_GC_PREVIEW": "1"}):
            volume._pin_shared_gc_preview(service, volume.shared_gc_preview())
            self.assertEqual(service["environment"]["FULLMAG_DEV_SHARED_GC_PREVIEW"], "1")
            self.assertEqual(service["command"], ["start", "--preview-shared-gc"])
            with patch.object(backend, "_start", return_value=0) as start:
                self.assertEqual(backend.main(["start"]), 2)
                start.assert_not_called()
                self.assertEqual(backend.main(service["command"]), 0)
                start.assert_called_once()
                os.environ.pop("FULLMAG_DEV_SHARED_GC_PREVIEW")
                self.assertEqual(backend.main(service["command"]), 2)
                start.assert_called_once()
        with patch.dict(os.environ, {"FULLMAG_DEV_SHARED_GC_PREVIEW": "typo"}):
            with self.assertRaises(volume.BuildControlError):
                volume.shared_gc_preview()
        with self.assertRaises(volume.BuildControlError):
            volume._pin_shared_gc_preview(service, False)

    def test_recovery_freezes_cache_modes_before_replacing_services(self):
        backend_service = {"command": ["start"], "environment": {"FULLMAG_AUTO_CACHE_MAINTENANCE": "1"}}
        document = {"services": {"backend": backend_service}}
        args = SimpleNamespace()
        both = {"package_references": True, "shared_gc_preview": True}
        with patch.dict(os.environ, {}, clear=True):
            self.assertEqual(volume._recovery_cache_inputs(args, document), {})
            os.environ[volume.PACKAGE_REFERENCES_ENV] = "1"
            os.environ[volume.SHARED_PREVIEW_ENV] = "1"
            inputs = volume._recovery_cache_inputs(args, document)
            self.assertEqual(inputs, both)
            volume._validate_existing_operation_inputs({"inputs": inputs}, both)
            volume._pin_shared_gc_preview(backend_service, True)
            volume._pin_package_references(backend_service, True)
            os.environ.clear()
            self.assertEqual(volume._recovery_cache_inputs(args, document), both)
            self.assertTrue(volume.package_references(args.retained_package_references))
            self.assertTrue(volume.shared_gc_preview(args.retained_shared_preview))
            os.environ[volume.PACKAGE_REFERENCES_ENV] = "0"
            self.assertEqual(volume._recovery_cache_inputs(args, document), {"shared_gc_preview": True})
            backend_service["command"].remove("--package-references")
            with self.assertRaises(volume.BuildControlError):
                volume._recovery_cache_inputs(args, document)

    def test_fresh_podman_defaults_to_references_without_migrating_retained_groups(self):
        with patch.dict(os.environ, {}, clear=True), patch.object(volume, "container_engine", return_value="podman"):
            self.assertTrue(volume.package_references(None))
            self.assertFalse(volume.package_references(False))
            self.assertTrue(volume.package_references(True))
            os.environ[volume.PACKAGE_REFERENCES_ENV] = "0"
            self.assertFalse(volume.package_references(None))

    def test_reference_index_is_opt_in_independently_of_preview(self):
        name = "FULLMAG_DEV_PACKAGE_REFERENCES"
        service = {"command": ["start"], "environment": {"FULLMAG_AUTO_CACHE_MAINTENANCE": "1"}}
        document = {"services": {"backend": service}}
        with patch.dict(os.environ, {}, clear=True), patch.object(backend, "_start", return_value=0) as start:
            self.assertFalse(volume.package_references())
            self.assertFalse(backend._package_references())
            self.assertFalse(volume.retained_package_references(document))
            os.environ[name] = "typo"
            with self.assertRaises(volume.BuildControlError):
                volume.package_references()
            os.environ[name] = "1"
            self.assertEqual(backend.main(["start"]), 2)
            start.assert_not_called()
            volume._pin_package_references(service, volume.package_references())
            self.assertTrue(volume.retained_package_references(document))
            self.assertEqual(service["environment"][name], "1")
            self.assertEqual(backend.main(service["command"]), 0)
            start.assert_called_once()
            os.environ.pop(name)
            self.assertTrue(volume.package_references(volume.retained_package_references(document)))
            self.assertEqual(backend.main(service["command"]), 2)
            service["environment"].pop(name)
            with self.assertRaises(volume.BuildControlError):
                volume.retained_package_references(document)

    def test_git_index_reuse_requires_an_explicit_matching_group_pin(self):
        service = {"command": ["start"], "environment": {"FULLMAG_AUTO_CACHE_MAINTENANCE": "1"}}
        document = {"services": {"backend": service}}
        name = "FULLMAG_DEV_GIT_INDEX_REUSE"
        with patch.dict(os.environ, {}, clear=True), patch.object(backend, "_start", return_value=0) as start:
            self.assertFalse(volume.git_index_reuse())
            self.assertFalse(volume.retained_git_index_reuse(document))
            os.environ[name] = "typo"
            with self.assertRaises(volume.BuildControlError):
                volume.git_index_reuse()
            os.environ[name] = "1"
            self.assertEqual(backend.main(["start"]), 2)
            start.assert_not_called()
            volume._pin_git_index_reuse(service, volume.git_index_reuse())
            self.assertTrue(volume.retained_git_index_reuse(document))
            self.assertEqual(service["environment"][name], "1")
            self.assertEqual(backend.main(service["command"]), 0)
            start.assert_called_once()
            os.environ.clear()
            self.assertEqual(backend.main(service["command"]), 2)
            self.assertTrue(volume.git_index_reuse(volume.retained_git_index_reuse(document)))
            self.assertEqual(volume._recovery_cache_inputs(SimpleNamespace(), document), {"git_index_reuse": True})
            service["environment"].pop(name)
            with self.assertRaises(volume.BuildControlError):
                volume.retained_git_index_reuse(document)

    def test_current_ungated_package_cannot_bypass_requested_gate(self):
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            build_root = root / "build"
            build_root.mkdir()
            package, records = self.fixture._published_package(root)
            manifest_path, manifest = self.fixture._live_manifest(root)
            toolchain = self.fixture._toolchain_fixture()
            backend._write_json(package / "backend-build-receipt.json",
                self.fixture._receipt_for_manifest(records, manifest, toolchain), "fixture receipt")
            before = (package / "lib/libfullmag_fem.so.1").read_bytes()
            errors = io.StringIO()
            with (patch.dict(os.environ, {"FULLMAG_BACKEND_CARGO_PROFILE": "backend-dev",
                                          "FULLMAG_SHARED_BACKEND_STORE": "", "FULLMAG_PRIVATE_GROUP_STORAGE": ""}),
                  patch.object(backend, "PACKAGE_ROOT", package),
                  patch.object(backend, "_toolchain_identity", return_value=(toolchain["image_id"], toolchain)),
                  patch.object(backend, "_capture_start_manifest", return_value=manifest_path),
                  patch.object(backend, "_preflight_candidate_storage"),
                  patch.object(backend, "_prepare_locked", side_effect=backend.BackendBuildError("qualification build required")) as prepare,
                  patch.object(backend, "_rotate_package") as rotate,
                  patch.object(backend, "_serve") as serve,
                  contextlib.redirect_stderr(errors), contextlib.redirect_stdout(io.StringIO())):
                self.assertEqual(backend.main(["start", "--build-root", str(build_root),
                                               "--native-contract", GATES[0]]), 2)
            self.assertIn("qualification build required", errors.getvalue())
            prepare.assert_called_once()
            self.assertEqual(backend._requested_native_contracts(prepare.call_args.args[0]), GATES)
            rotate.assert_not_called()
            serve.assert_not_called()
            self.assertEqual((package / "lib/libfullmag_fem.so.1").read_bytes(), before)

    def test_ready_candidate_classification_carries_required_gate(self):
        spec = SimpleNamespace(receipt={"fixture": True}, artifacts=[{"path": "library"}], candidate=Path("/candidate"))
        result = SimpleNamespace(action="promote", candidate=spec.candidate)
        with (patch.object(backend, "_package_matches_fresh_live_manifest", return_value=True) as matches,
              patch.object(backend.candidate_retirement, "retire_candidate", return_value=result) as retire):
            selected = backend._classify_ready_candidate_retirements(
                [spec], Path("/manifest"), {}, "backend-dev", None, required_native_contracts=GATES)
        self.assertIs(selected, spec)
        self.assertEqual(matches.call_args.kwargs["required_native_contracts"], GATES)
        self.assertEqual(retire.call_args.kwargs["required_native_contracts"], GATES)

    def test_fresh_candidate_without_native_proof_cannot_publish(self):
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            build_root = root / "build"
            build_root.mkdir()
            package, records = self.fixture._published_package(root)
            manifest_path, manifest = self.fixture._live_manifest(root)
            toolchain = self.fixture._toolchain_fixture()
            backend._write_json(package / "backend-build-receipt.json",
                self.fixture._receipt_for_manifest(records, manifest, toolchain), "fixture receipt")

            def prepare(*args):
                candidate = args[2]
                workspace = self.fixture._package_workspace(root / "fresh")
                fresh_records = self.fixture._copy_into_marked_candidate(workspace, candidate, package, args[1])
                backend._write_json(candidate / "backend-build-receipt.json",
                    self.fixture._receipt_for_manifest(fresh_records, manifest, toolchain), "unqualified fixture candidate")
                return 0

            errors = io.StringIO()
            with (patch.dict(os.environ, {"FULLMAG_BACKEND_CARGO_PROFILE": "backend-dev",
                                          "FULLMAG_SHARED_BACKEND_STORE": "", "FULLMAG_PRIVATE_GROUP_STORAGE": ""}),
                  patch.object(backend, "PACKAGE_ROOT", package),
                  patch.object(backend, "_toolchain_identity", return_value=(toolchain["image_id"], toolchain)),
                  patch.object(backend, "_capture_start_manifest", return_value=manifest_path),
                  patch.object(backend, "_preflight_candidate_storage"),
                  patch.object(backend, "_prepare_locked", side_effect=prepare),
                  patch.object(backend, "_rotate_package") as rotate,
                  patch.object(backend, "_serve") as serve,
                  contextlib.redirect_stderr(errors), contextlib.redirect_stdout(io.StringIO())):
                self.assertEqual(backend.main(["start", "--build-root", str(build_root),
                                               "--native-contract", GATES[0]]), 2)
            self.assertIn("candidate does not satisfy requested native contract", errors.getvalue())
            rotate.assert_not_called()
            serve.assert_not_called()

    def test_native_contract_success_reaches_publication_with_valid_report(self):
        self._assert_native_contract_publication("fem-demag-poisson")

    def test_cuda_activity_contract_reaches_publication_with_its_exact_target(self):
        self._assert_native_contract_publication("fem-cuda-activity-trace")

    def test_nonlinear_gpu_contract_publishes_only_the_selected_suite(self):
        self._assert_native_contract_publication("fem-gpu-nonlinear")

    def test_cpu_mpi_fem_inputs_bind_nested_snapshot_and_binaries(self):
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            cpu = root / "cpu-mpi"
            (cpu / "backends/fem").mkdir(parents=True)
            snapshot = "a" * 64
            (cpu / "CMakeCache.txt").write_text(f"FULLMAG_FEM_SOURCE_SNAPSHOT_SHA256:STRING={snapshot}\n")
            (cpu / "cpu_mpi_runtime_contract").write_bytes(b"runtime")
            solve = cpu / "fullmag_cpu_mpi_solve"
            solve.write_bytes(b"solve")
            exchange = cpu / "backends/fem/fem_mpi_exchange_contract"
            exchange.write_bytes(b"exchange")
            first = native_contracts._cpu_mpi_fem_inputs(root, snapshot)
            self.assertTrue(native_contracts._valid_cpu_mpi_fem_inputs(first))
            incomplete = dict(first)
            del incomplete["solve_binary_sha256"]
            self.assertFalse(native_contracts._valid_cpu_mpi_fem_inputs(incomplete))
            solve.write_bytes(b"changed")
            self.assertNotEqual(first, native_contracts._cpu_mpi_fem_inputs(root, snapshot))
            solve.unlink()
            with self.assertRaises(native_contracts.NativeContractError):
                native_contracts._cpu_mpi_fem_inputs(root, snapshot)
            solve.write_bytes(b"solve")
            exchange.write_bytes(b"changed")
            self.assertNotEqual(first, native_contracts._cpu_mpi_fem_inputs(root, snapshot))
            with self.assertRaises(native_contracts.NativeContractError):
                native_contracts._cpu_mpi_fem_inputs(root, "b" * 64)

    def test_cpu_mpi_contract_is_explicit_and_retained(self):
        for parser, action in ((docker_dev._parser(), "up"), (backend._parser(), "start")):
            args = parser.parse_args([action, "--native-contract", "cpu-mpi"])
            self.assertEqual(volume._native_contracts(args.native_contract), ("cpu-mpi",))
        service = {"command": ["start", "--source-root", "/opt/fullmag/source"]}
        volume._pin_native_contract_command(service, ("cpu-mpi",))
        self.assertEqual(volume._retained_native_contracts(
            {"inputs": {"native_contracts": ["cpu-mpi"]}}, {"services": {"backend": service}}), ("cpu-mpi",))
        self.assertEqual(native_contracts.CONTRACT_TARGETS["cpu-mpi"], "cpu_mpi_dev_contract")

    def test_llg_contract_is_explicit_and_survives_publication(self):
        for parser, action in ((docker_dev._parser(), "up"), (backend._parser(), "start")):
            args = parser.parse_args([action, "--native-contract", "llg-cpu-cuda"])
            self.assertEqual(volume._native_contracts(args.native_contract), ("llg-cpu-cuda",))
        self._assert_native_contract_publication("llg-cpu-cuda")

    def test_distributed_demag_publishes_only_the_fdm_contract(self):
        self._assert_native_contract_publication("fdm-distributed-demag-fft")

    def _assert_native_contract_publication(self, gate):
        gates = (gate,)
        solver = "fdm" if gate == "fdm-distributed-demag-fft" else "fem"
        binary_path = Path("backends") / solver / native_contracts.CONTRACT_TARGETS[gate]
        library = f"libfullmag_{solver}.so"
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            package = root / "package"
            package.mkdir()
            build_root = root / "build"
            build_root.mkdir()
            control = backend._ensure_package_development_root(package)
            candidate = control / backend.PACKAGE_CANDIDATES_DIRNAME / ".backend-package-candidate-native-contract"
            candidate.mkdir()
            backend._write_candidate_marker(candidate, package, build_root, state="building")
            workspace = root / "workspace"
            workspace.mkdir()
            manifest = root / "manifest.json"
            manifest.write_bytes(b"native contract integration fixture")
            source_snapshot = "a" * 64
            native = {
                "source_snapshot_sha256": source_snapshot,
                "head_commit_full": "b" * 40,
                "source_snapshot_dirty": False,
            }
            capsule = {
                "source_digest": "c" * 64,
                "resolved_commit": "b" * 40,
                "files": [],
                "deleted": [],
            }
            native_root = root / "native-build"
            inherited_preparation_root = root / "spoofed-preparation"
            environment = {
                f"FULLMAG_{solver.upper()}_NATIVE_BUILD_ROOT": str(native_root),
                "FULLMAG_INTERNAL_NATIVE_CONTRACTS": "spoofed-selector",
                "FULLMAG_INTERNAL_NATIVE_CONTRACT_HELPER": "/spoofed/helper.py",
                "FULLMAG_INTERNAL_NATIVE_CONTRACT_PREPARATION_ROOT": str(inherited_preparation_root),
            }
            package_library = candidate / f"lib/{library}"
            make_log_bytes = b"mocked canonical Make success\n"
            reports = []
            make_environments = []

            def fake_make(_command, _workspace, make_environment, log_path):
                make_environments.append(dict(make_environment))
                self.assertEqual(
                    make_environment["FULLMAG_INTERNAL_NATIVE_CONTRACTS"],
                    gate,
                )
                self.assertEqual(
                    Path(make_environment["FULLMAG_INTERNAL_NATIVE_CONTRACT_HELPER"]),
                    Path(backend.__file__).resolve().with_name("backend_native_contracts.py"),
                )
                preparation_root = Path(
                    make_environment["FULLMAG_INTERNAL_NATIVE_CONTRACT_PREPARATION_ROOT"]
                )
                self.assertTrue(preparation_root.is_absolute())
                self.assertNotEqual(preparation_root, inherited_preparation_root)
                self.assertTrue(preparation_root.name.startswith("preparation-"))
                install_root = Path(make_environment["FULLMAG_INTERNAL_INSTALL_ROOT"])
                for relative in backend.REQUIRED_PACKAGE_PATHS:
                    if relative in backend.RUNTIME_MANIFEST_PATHS:
                        continue
                    path = install_root.joinpath(*relative.split("/"))
                    path.parent.mkdir(parents=True, exist_ok=True)
                    content = b"cuda-fem-gpu\n" if relative == "launcher-build-mode" else b"package fixture\n"
                    path.write_bytes(content)
                    if relative.startswith("bin/"):
                        path.chmod(0o755)
                library_root = install_root / "lib"
                library_root.mkdir(parents=True, exist_ok=True)
                (library_root / "libfullmag_fdm.so.0").write_bytes(b"FDM package library fixture")
                (library_root / "libfullmag_fdm.so").symlink_to("libfullmag_fdm.so.0")
                (library_root / "libfullmag_postprocess.so").write_bytes(b"postprocess package library fixture")
                (library_root / "libfullmag_fem.so.0").write_bytes(b"FEM package library fixture")
                (library_root / "libfullmag_fem.so").symlink_to("libfullmag_fem.so.0")
                log_path.write_bytes(make_log_bytes)
                return 0

            def fake_run_contracts(**kwargs):
                self.assertEqual(kwargs["requested"], gates)
                self.assertEqual(kwargs["native_build_root"], native_root)
                self.assertEqual(kwargs["package_root"], candidate)
                self.assertEqual(
                    kwargs["preparation_root"],
                    Path(make_environments[0]["FULLMAG_INTERNAL_NATIVE_CONTRACT_PREPARATION_ROOT"]),
                )
                library_sha256 = hashlib.sha256(package_library.read_bytes()).hexdigest()
                attempt_id = "d" * 32
                test_binary_sha256 = "e" * 64
                report = {
                    "schema": native_contracts.SCHEMA,
                    "contract_revision": native_contracts.CONTRACT_REVISION,
                    "state": "succeeded",
                    "source_snapshot_sha256": source_snapshot,
                    "requested": list(gates),
                    "attempt_id": attempt_id,
                    "evidence": {
                        "log_sha256": "f" * 64,
                        "log_size_bytes": 1,
                        "log_path": f"attempt-{attempt_id}/native-contract.log",
                        "report_path": f"attempt-{attempt_id}/report.json",
                    },
                    "contracts": {
                        gates[0]: {
                            "contract_revision": native_contracts.CONTRACT_REVISION,
                            "state": "passed",
                            "compile": {
                                "state": "succeeded",
                                "exit_code": 0,
                                "argv": [
                                    "cmake", "--build", str(native_root), "--target",
                                    binary_path.name,
                                    "--parallel", "2",
                                ],
                                "duration_seconds": 0.001,
                            },
                            "test": {
                                "state": "succeeded",
                                "exit_code": 0,
                                "argv": [str(native_root / binary_path)],
                                "duration_seconds": 0.001,
                            },
                            "test_binary": {
                                "path": binary_path.as_posix(),
                                "sha256_before": test_binary_sha256,
                                "sha256_after": test_binary_sha256,
                            },
                            "libraries": {
                                "build": {
                                    "path": f"backends/{solver}/{library}",
                                    "sha256": library_sha256,
                                },
                                "package": {
                                    "path": f"lib/{library}",
                                    "sha256": library_sha256,
                                },
                            },
                        }
                    },
                }
                reports.append(report)
                return report

            args = backend.argparse.Namespace(
                source_tar=None,
                manifest=manifest,
                source_root=root / "source",
                git_common_root=root / "git-common",
                native_contract=list(gates),
            )
            errors = io.StringIO()
            publish_completed_build = backend._publish_completed_build

            def publish(*publish_args, **kwargs):
                self.assertEqual(kwargs["native_contract_report"], reports[0])
                self.assertIn(
                    "backend-dev: phase=native-contract state=complete",
                    errors.getvalue(),
                )
                return publish_completed_build(*publish_args, **kwargs)

            with (
                patch.object(backend, "PACKAGE_ROOT", package),
                patch.object(backend, "BACKEND_CONTROL_ROOT", root / "control" / "backend"),
                patch.dict(
                    os.environ,
                    {
                        "FULLMAG_BACKEND_CARGO_PROFILE": "backend-dev",
                        "FULLMAG_PRIVATE_GROUP_STORAGE": "",
                        "FULLMAG_INTERNAL_NATIVE_CONTRACTS": "inherited-shell-selector",
                        "FULLMAG_INTERNAL_NATIVE_CONTRACT_HELPER": "/inherited/shell-helper.py",
                        "FULLMAG_INTERNAL_NATIVE_CONTRACT_PREPARATION_ROOT": "/inherited/preparation",
                    },
                    clear=False,
                ),
                patch.object(
                    backend,
                    "_materialize_source",
                    return_value=(workspace, capsule, native, "1" * 64, None, "snapshot"),
                ),
                patch.object(backend, "_build_environment", return_value=environment),
                patch.object(backend, "_run_canonical_make", side_effect=fake_make),
                patch.object(native_contracts, "run_contracts", side_effect=fake_run_contracts),
                patch.object(backend, "_publish_completed_build", side_effect=publish),
                contextlib.redirect_stderr(errors),
            ):
                self.assertEqual(
                    backend._prepare_locked(
                        args, build_root, candidate, 2, {}, candidate
                    ),
                    0,
                )

            self.assertEqual(len(reports), 1)
            self.assertEqual(
                make_environments[0]["FULLMAG_INTERNAL_NATIVE_CONTRACTS"],
                gate,
            )
            self.assertTrue(
                native_contracts.receipt_satisfies(
                    reports[0],
                    requested=gates,
                    source_snapshot_sha256=source_snapshot,
                    package_root=candidate,
                )
            )
            receipt, _ = backend._read_json(
                candidate / "backend-build-receipt.json",
                "native contract integration build receipt",
            )
            self.assertEqual(receipt["state"], "succeeded")
            self.assertEqual(receipt["native_contracts"], reports[0])

    def test_legacy_native_contract_request_fails_before_source_materialization_or_make(self):
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            args = backend.argparse.Namespace(
                source_tar=None,
                manifest=root / "manifest.json",
                source_root=root / "source",
                git_common_root=root / "git-common",
                native_contract=list(GATES),
            )
            with (
                patch.dict(
                    os.environ,
                    {
                        "FULLMAG_BACKEND_CARGO_PROFILE": "backend-dev",
                        "FULLMAG_PRIVATE_GROUP_STORAGE": "",
                    },
                    clear=False,
                ),
                patch.object(backend, "_materialize_source") as materialize,
                patch.object(backend, "_run_canonical_make") as make,
            ):
                with self.assertRaises(backend.BackendBuildError):
                    backend._prepare_locked(
                        args, root / "build", root / "output", 2, {}, None
                    )
            materialize.assert_not_called()
            make.assert_not_called()

    def test_prepare_locked_removes_inherited_internal_contract_environment_without_opt_in(self):
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            workspace = root / "workspace"
            workspace.mkdir()
            build_root = root / "build"
            build_root.mkdir()
            native = {
                "source_snapshot_sha256": "a" * 64,
                "head_commit_full": "b" * 40,
                "source_snapshot_dirty": False,
            }
            capsule = {"source_digest": "c" * 64, "resolved_commit": "b" * 40, "files": [], "deleted": []}
            args = backend.argparse.Namespace(
                source_tar=None,
                manifest=root / "manifest.json",
                source_root=root / "source",
                git_common_root=root / "git-common",
                native_contract=None,
            )
            inherited = {
                "FULLMAG_INTERNAL_NATIVE_CONTRACTS": "spoofed-selector",
                "FULLMAG_INTERNAL_NATIVE_CONTRACT_HELPER": "/spoofed/helper.py",
                "FULLMAG_INTERNAL_NATIVE_CONTRACT_PREPARATION_ROOT": "/spoofed/preparation",
                "FULLMAG_FEM_NATIVE_BUILD_ROOT": "/native-build",
            }
            observed = {}

            def fake_make(_command, _workspace, environment, _log_path):
                observed.update(environment)
                return 1

            with (
                patch.dict(
                    os.environ,
                    {
                        "FULLMAG_BACKEND_CARGO_PROFILE": "backend-dev",
                        "FULLMAG_PRIVATE_GROUP_STORAGE": "",
                    },
                    clear=False,
                ),
                patch.object(
                    backend,
                    "_materialize_source",
                    return_value=(workspace, capsule, native, "1" * 64, None, "snapshot"),
                ),
                patch.object(backend, "_build_environment", return_value=inherited),
                patch.object(backend, "_run_canonical_make", side_effect=fake_make),
            ):
                with self.assertRaises(backend.BackendBuildError):
                    backend._prepare_locked(args, build_root, root / "output", 2, {})
            self.assertNotIn("FULLMAG_INTERNAL_NATIVE_CONTRACTS", observed)
            self.assertNotIn("FULLMAG_INTERNAL_NATIVE_CONTRACT_HELPER", observed)
            self.assertNotIn("FULLMAG_INTERNAL_NATIVE_CONTRACT_PREPARATION_ROOT", observed)

    def test_shared_cache_identity_separates_required_native_contracts(self):
        capsule = {"resolved_commit": "a" * 40}
        with (patch.object(backend, "_read_json", return_value=({}, b"{}")),
              patch.object(backend, "_validate_live_manifest", return_value=(capsule, {}, None, None)),
              patch.object(backend, "_runtime_source_digest", return_value="b" * 64),
              patch.object(backend, "_sha256_file", return_value=("c" * 64, None))):
            legacy = backend._shared_package_identity(Path("/manifest"), {}, None)
            qualified = backend._shared_package_identity(Path("/manifest"), {}, None, required_native_contracts=GATES)
        self.assertNotIn("native_contracts", legacy)
        self.assertEqual(qualified["native_contracts"], list(GATES))
        self.assertIn("backend_native_contracts.py", qualified["builder_helpers"])
        self.assertNotEqual(legacy, qualified)

    def test_missing_native_attestation_short_circuits_cache_match(self):
        with patch.object(backend, "_read_json") as read:
            self.assertFalse(backend._package_matches_fresh_live_manifest(
                {"source": {}, "artifacts": []}, Path("/manifest"), {}, "backend-dev", required_native_contracts=GATES))
        read.assert_not_called()

    def test_command_and_retained_inputs_pin_exact_gate(self):
        service = {"command": ["start", "--source-root", "/opt/fullmag/source"]}
        volume._pin_native_contract_command(service, GATES)
        document = {"services": {"backend": service}}
        previous = {"inputs": {"native_contracts": list(GATES)}}
        self.assertEqual(volume._retained_native_contracts(previous, document), GATES)
        with self.assertRaises(volume.BuildControlError):
            volume._retained_native_contracts({"inputs": {}}, document)
        with self.assertRaises(volume.BuildControlError):
            volume._pin_native_contract_command(service, GATES)

    def test_empty_request_preserves_legacy_command_and_inputs(self):
        service = {"command": ["start", "--source-root", "/opt/fullmag/source"]}
        before = list(service["command"])
        volume._pin_native_contract_command(service, ())
        self.assertEqual(service["command"], before)
        self.assertEqual(volume._retained_native_contracts({"inputs": {}}, {"services": {"backend": service}}), ())
        self.assertTrue(backend._native_contract_receipt_matches({}, ()))

    def test_unknown_duplicate_and_noncanonical_contracts_are_rejected(self):
        for values in (["arbitrary-target"], [GATES[0], GATES[0]], "fem-demag-poisson", [None]):
            with self.subTest(values=values), self.assertRaises(volume.BuildControlError):
                volume._native_contracts(values)
        document = {"services": {"backend": {"command": ["start", "--native-contract=" + GATES[0]]}}}
        with self.assertRaises(volume.BuildControlError):
            volume._retained_native_contracts({"inputs": {"native_contracts": list(GATES)}}, document)

    def test_launcher_and_backend_only_accept_allowlisted_contract(self):
        args = docker_dev._parser().parse_args(["up", "--native-contract", GATES[0]])
        self.assertEqual(tuple(args.native_contract), GATES)
        args = backend._parser().parse_args(["start", "--native-contract", GATES[0]])
        self.assertEqual(backend._requested_native_contracts(args), GATES)
        for parser, action in ((docker_dev._parser(), "up"), (backend._parser(), "start")):
            with contextlib.redirect_stderr(io.StringIO()), self.assertRaises(SystemExit):
                parser.parse_args([action, "--native-contract", "arbitrary-target"])


if __name__ == "__main__":
    unittest.main()
