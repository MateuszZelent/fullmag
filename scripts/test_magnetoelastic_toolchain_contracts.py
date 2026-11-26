#!/usr/bin/env python3
"""Contract tests for the magnetoelastic/phonon HPC Docker/CMake/MPI toolchain."""
from __future__ import annotations

import importlib.util
from pathlib import Path
import re
import sys
import tempfile
import types
import unittest
from unittest import mock

REPO_ROOT = Path(__file__).resolve().parents[1]


def _read(relative: str) -> str:
    return (REPO_ROOT / relative).read_text(encoding="utf-8")


class MagnetoelasticToolchainContractTests(unittest.TestCase):
    def test_fem_cudss_is_decoupled_from_slepc_while_modal_cudss_stays_slepc_guarded(self) -> None:
        fem_cmake = _read("backends/fem/CMakeLists.txt")
        fdm_build = _read("crates/fullmag-fdm-sys/build.rs")
        fem_build = _read("crates/fullmag-fem-sys/build.rs")
        self.assertIn("FULLMAG_FEM_CUDSS_ENABLED", fem_cmake)
        self.assertIn("-DFULLMAG_CUDSS_ROOT=", fdm_build)
        self.assertIn("-DFULLMAG_CUDSS_ROOT=", fem_build)
        self.assertIn("-DMKLROOT=", fdm_build)
        self.assertIn("-DMKLROOT=", fem_build)
        self.assertIn("FindFullmagMkl.cmake", fdm_build)
        self.assertIn("FindFullmagMkl.cmake", fem_build)
        self.assertIn("cargo:rerun-if-env-changed=FULLMAG_CUDSS_ROOT", fdm_build)
        self.assertIn("cargo:rerun-if-env-changed=MKLROOT", fdm_build)
        self.assertIn("cargo:rerun-if-env-changed=FULLMAG_CUDSS_ROOT", fem_build)
        self.assertIn("cargo:rerun-if-env-changed=MKLROOT", fem_build)

        # Verify cuDSS detection itself is NOT gated on FULLMAG_FEM_WITH_SLEPC,
        # while modal_cudss_* sources stay guarded by if(FULLMAG_FEM_WITH_SLEPC).
        cudss_if_match = re.search(
            r"if\([^)]*FULLMAG_CUDSS_ROOT[^)]*\)", fem_cmake, flags=re.DOTALL
        )
        self.assertIsNotNone(cudss_if_match, "Expected cuDSS detection block in FEM CMakeLists")
        self.assertNotIn("FULLMAG_FEM_WITH_SLEPC", cudss_if_match.group(0))

        modal_guard_match = re.search(
            r"if\s*\(\s*FULLMAG_FEM_WITH_SLEPC\s*\).*?gpu/frequency_domain/modal_cudss_shift\.cpp.*?endif\s*\(\s*\)",
            fem_cmake,
            flags=re.DOTALL,
        )
        self.assertIsNotNone(
            modal_guard_match,
            "modal_cudss_* sources must remain guarded by if(FULLMAG_FEM_WITH_SLEPC)",
        )
        self.assertIn("FULLMAG_FEM_WITH_MKL", fem_cmake)
        self.assertIn("Fullmag::MklGnuThread", fem_cmake)
        self.assertIn("MPI::MPI_CXX", fem_cmake)

    def test_fdm_cmake_exposes_cublas_cusparse_openmp_mkl_mpi_and_avx512(self) -> None:
        fdm_cmake = _read("backends/fdm/CMakeLists.txt")
        self.assertIn("CUDA::cublas", fdm_cmake)
        self.assertIn("CUDA::cusparse", fdm_cmake)
        self.assertIn("OpenMP::OpenMP_CXX", fdm_cmake)
        self.assertIn("FULLMAG_FDM_ENABLE_MKL", fdm_cmake)
        self.assertIn("Fullmag::MklGnuThread", fdm_cmake)
        self.assertIn("FULLMAG_FDM_ENABLE_MPI", fdm_cmake)
        self.assertIn("MPI::MPI_CXX", fdm_cmake)
        for flag in ("-mavx512f", "-mavx512vl", "-mavx512bw", "-mfma"):
            self.assertIn(flag, fdm_cmake)
        self.assertIn("_avx512", fdm_cmake)
        self.assertIn("AVX2", fdm_cmake)

    def test_both_dockerfiles_use_isolated_metis_prefix_and_mkl_never_links_iomp5(self) -> None:
        gpu_df = _read("docker/fem-gpu/Dockerfile")
        cpu_df = _read("docker/fem-cpu/Dockerfile")
        mkl_cmake = _read("native/cmake/FindFullmagMkl.cmake")
        just_txt = _read("justfile")
        deps_doc = _read("docker/DEPENDENCIES.md")

        self.assertNotIn("-DMFEM_USE_METIS=NO", gpu_df)
        self.assertNotIn("-DMFEM_USE_METIS=NO", cpu_df)
        # Both GPU and CPU MFEM builds in fem-gpu must enable METIS 5 from /opt/fullmag-metis.
        self.assertGreaterEqual(gpu_df.count("-DMFEM_USE_METIS=YES"), 2)
        self.assertGreaterEqual(gpu_df.count("-DMFEM_USE_METIS_5=YES"), 2)
        self.assertGreaterEqual(gpu_df.count("-DMETIS_DIR=/opt/fullmag-metis"), 2)
        self.assertIn("-DMFEM_USE_METIS=YES", cpu_df)
        self.assertIn("-DMFEM_USE_METIS_5=YES", cpu_df)
        self.assertIn("-DMETIS_DIR=/opt/fullmag-metis", cpu_df)

        # Keep CPU MFEM prefix strictly isolated from /opt/fullmag-deps.
        self.assertIn("-DCMAKE_PREFIX_PATH=/opt/fullmag-mfem-cpu", gpu_df)
        self.assertIn("COPY --from=deps /opt/fullmag-metis /opt/fullmag-metis", gpu_df)
        self.assertIn("COPY --from=deps /opt/fullmag-metis /opt/fullmag-metis", cpu_df)

        # PETSc uses prebuilt METIS + ParMETIS in /opt/fullmag-metis (never re-downloads them).
        self.assertIn("--with-metis-dir=/opt/fullmag-metis", gpu_df)
        self.assertIn("--with-parmetis-dir=/opt/fullmag-metis", gpu_df)
        self.assertNotIn("--download-metis", gpu_df)
        self.assertIn("--with-metis-dir=/opt/fullmag-metis", cpu_df)
        self.assertIn("--with-parmetis-dir=/opt/fullmag-metis", cpu_df)
        self.assertNotIn("--download-metis", cpu_df)
        self.assertNotIn("--download-parmetis", cpu_df)

        # Both PETSc metadata validations in fem-gpu must require PARMETIS.
        require_matches = re.findall(r"--require[^\n]*\bPARMETIS\b", gpu_df)
        self.assertGreaterEqual(len(require_matches), 2)

        # Both Dockerfiles install pinned intel-oneapi-mkl-devel on amd64.
        self.assertIn("intel-oneapi-mkl-devel", gpu_df)
        self.assertIn("intel-oneapi-mkl-devel", cpu_df)

        # FindFullmagMkl.cmake defines Fullmag::MklGnuThread with GNU OpenMP and never links iomp5.
        self.assertIn("Fullmag::MklGnuThread", mkl_cmake)
        self.assertIn("-Wl,--no-as-needed", mkl_cmake)
        self.assertIn("-Wl,--as-needed", mkl_cmake)
        self.assertIn("mkl_intel_lp64", mkl_cmake)
        self.assertIn("mkl_gnu_thread", mkl_cmake)
        self.assertIn("mkl_core", mkl_cmake)
        self.assertIn("OpenMP::OpenMP_CXX", mkl_cmake)
        self.assertIn("FULLMAG_WITH_MKL", mkl_cmake)
        self.assertNotIn("iomp5", mkl_cmake)

        # Documentation and justfile contracts.
        self.assertIn("docker-dev-mpi-script", just_txt)
        self.assertRegex(
            just_txt,
            r'docker-dev-mpi-script\s+np\s+script\s+source_root=""\s+port=""',
        )
        self.assertIn("/opt/fullmag-metis", deps_doc)
        self.assertIn("ParMETIS", deps_doc)
        self.assertIn("intel-oneapi-mkl-devel", deps_doc)

    def test_docker_dev_mpi_script_builds_validated_mpirun_command_without_ledger_mutation(self) -> None:
        script_path = REPO_ROOT / "scripts" / "docker_dev_mpi.py"
        self.assertTrue(script_path.is_file(), "scripts/docker_dev_mpi.py must exist")

        spec = importlib.util.spec_from_file_location("fullmag_docker_dev_mpi", script_path)
        assert spec is not None and spec.loader is not None
        module = importlib.util.module_from_spec(spec)
        sys.modules[spec.name] = module
        spec.loader.exec_module(module)

        with tempfile.TemporaryDirectory(prefix="fullmag-mpi-contract-") as tmp:
            source_root = Path(tmp) / "worktree"
            example_script = source_root / "examples" / "demo_mpi.py"
            example_script.parent.mkdir(parents=True)
            example_script.write_text("# demo\n", encoding="utf-8")

            outside_script = Path(tmp) / "outside.py"
            outside_script.write_text("# outside\n", encoding="utf-8")

            with self.assertRaises(ValueError):
                module.validate_np(0)
            with self.assertRaises(ValueError):
                module.validate_np(-2)
            with self.assertRaises(ValueError):
                module.resolve_container_script_path(source_root, outside_script)

            container_script = module.resolve_container_script_path(
                source_root, Path("examples/demo_mpi.py")
            )
            self.assertEqual(container_script, "/opt/fullmag/source/examples/demo_mpi.py")

            exec_args = module.build_docker_exec_mpi_args(
                backend_container_id="a" * 64,
                np=4,
                container_script=container_script,
                bind_to="core",
                omp_threads=2,
            )
            self.assertIn("exec", exec_args)
            self.assertIn("a" * 64, exec_args)
            self.assertIn("mpirun", exec_args)
            self.assertIn("--allow-run-as-root", exec_args)
            self.assertIn("--bind-to", exec_args)
            bind_idx = exec_args.index("--bind-to")
            self.assertEqual(exec_args[bind_idx + 1], "core")
            np_idx = exec_args.index("-np")
            self.assertEqual(exec_args[np_idx + 1], "4")
            self.assertIn("/opt/fullmag/package/bin/fullmag-bin", exec_args)
            self.assertIn(container_script, exec_args)
            self.assertIn("OMP_NUM_THREADS=2", exec_args)

            # Verify dry-run uses group discovery cleanly without calling docker exec.
            fake_pins = types.SimpleNamespace(
                attempt="b" * 32,
                config_sha256="c" * 64,
                source_root=source_root.resolve(),
                port=3371,
                backend_container_id="a" * 64,
                frontend_container_id="d" * 64,
            )
            with mock.patch.object(module, "discover_backend_pins", return_value=fake_pins):
                plan = module.run_mpi_script(
                    repo_root=source_root,
                    np=2,
                    script=Path("examples/demo_mpi.py"),
                    source_root=source_root,
                    port=3371,
                    dry_run=True,
                )
            self.assertEqual(plan["exit_code"], 0)
            self.assertEqual(plan["np"], 2)
            self.assertEqual(plan["backend_container_id"], "a" * 64)
            self.assertEqual(plan["container_script"], "/opt/fullmag/source/examples/demo_mpi.py")


if __name__ == "__main__":
    unittest.main()
