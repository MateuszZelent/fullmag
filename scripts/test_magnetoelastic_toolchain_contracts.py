#!/usr/bin/env python3
"""Contract tests for the magnetoelastic/phonon HPC Docker/CMake/MPI toolchain."""
from __future__ import annotations

import importlib.util
import json
import os
from pathlib import Path
import re
import shutil
import subprocess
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

        # MKL/MPI toggles must always be forwarded to CMake (defaulting to ON)
        # so clearing an env var resets any previously cached OFF in CMakeCache.txt.
        self.assertRegex(
            fdm_build,
            r'(?s)unwrap_or_else\(\|\|\s*"ON"\.to_string\(\)\).*?-DFULLMAG_FDM_ENABLE_MKL=',
        )
        self.assertRegex(
            fdm_build,
            r'(?s)unwrap_or_else\(\|\|\s*"ON"\.to_string\(\)\).*?-DFULLMAG_FDM_ENABLE_MPI=',
        )
        self.assertRegex(
            fem_build,
            r'(?s)unwrap_or_else\(\|\|\s*"ON"\.to_string\(\)\).*?-DFULLMAG_FEM_WITH_MKL=',
        )
        self.assertNotIn('if let Ok(enable_mkl) = std::env::var("FULLMAG_FDM_ENABLE_MKL")', fdm_build)
        self.assertNotIn('if let Ok(enable_mpi) = std::env::var("FULLMAG_FDM_ENABLE_MPI")', fdm_build)
        self.assertNotIn('if let Ok(with_mkl) = std::env::var("FULLMAG_FEM_WITH_MKL")', fem_build)

        # Verify cuDSS detection itself is NOT gated on FULLMAG_FEM_WITH_SLEPC,
        # while modal_cudss_* sources stay guarded by if(FULLMAG_FEM_WITH_SLEPC).
        cudss_if_match = re.search(
            r"if\([^)]*FULLMAG_CUDSS_ROOT[^)]*\)", fem_cmake, flags=re.DOTALL
        )
        self.assertIsNotNone(cudss_if_match, "Expected cuDSS detection block in FEM CMakeLists")
        self.assertNotIn("FULLMAG_FEM_WITH_SLEPC", cudss_if_match.group(0))

        # A guard in a previous, unrelated block cannot protect these sources.
        cudss = fem_cmake[cudss_if_match.end():].split("set(FULLMAG_FEM_CUDSS_SUPPORTED TRUE)", 1)[0]
        modal = re.search(r"if\(FULLMAG_FEM_WITH_SLEPC\)(.*?)endif\(\)", cudss, flags=re.DOTALL)
        self.assertIsNotNone(modal, "The modal and magnon-polaron solvers depend on SLEPc")
        for token in ("modal_cudss_shift.cpp", "modal_augmented_ritz.cu", "magnon_polaron_gpu_ritz.cu",
                      "FULLMAG_FEM_CUDSS_SHIFT_ENABLED=1"):
            self.assertIn(token, modal.group(1))
            self.assertEqual(cudss.count(token), 1)
        for token in ("cudss_refinement.cu", "driven_response_cudss_kernels.cu",
                      "FULLMAG_FEM_CUDSS_POISSON_ENABLED=1", "FULLMAG_FEM_CUDSS_DRIVEN_ENABLED=1"):
            self.assertIn(token, cudss)
            self.assertNotIn(token, modal.group(1))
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

        # METIS/ParMETIS isolation RUN block must fail fast on any command or empty ldd output.
        metis_run_match = re.search(
            r"RUN\s+set\s+-eu;[^\n]*\n(?:[^\n]*\n)*?.*pkg-metis\.git.*pkg-parmetis\.git.*?"
            r'test\s+-n\s+"\$\{ldd_out\}".*?"not found"',
            gpu_df,
            flags=re.DOTALL,
        )
        self.assertIsNotNone(
            metis_run_match,
            "fem-gpu METIS/ParMETIS RUN block must start with 'RUN set -eu;' and verify test -n \"${ldd_out}\"",
        )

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
                scratch_root="/tmp/fullmag-mpi-testrun",
            )
            self.assertIn("exec", exec_args)
            self.assertIn("a" * 64, exec_args)
            self.assertIn("--workdir", exec_args)
            self.assertEqual(exec_args[exec_args.index("--workdir") + 1], "/tmp")
            self.assertIn("HOME=/tmp", exec_args)
            self.assertIn("FULLMAG_API_PORT=0", exec_args)
            self.assertIn("FULLMAG_STATE_ROOT=/tmp/fullmag-mpi-testrun/state", exec_args)
            self.assertIn("FULLMAG_STATE_DIR=/tmp/fullmag-mpi-testrun/state", exec_args)
            self.assertIn(
                "FULLMAG_RUNTIME_CONTROL_ROOT=/tmp/fullmag-mpi-testrun/runtime-control",
                exec_args,
            )
            self.assertIn(
                "FULLMAG_RUNTIME_SERVICES_ROOT=/tmp/fullmag-mpi-testrun/runtime-control/runtime-services",
                exec_args,
            )
            self.assertIn(
                "FULLMAG_WORKSPACE_STATE_DIR=/tmp/fullmag-mpi-testrun/workspace-state",
                exec_args,
            )
            self.assertIn(
                "FULLMAG_PROJECT_STORAGE_ROOT=/tmp/fullmag-mpi-testrun/storage",
                exec_args,
            )
            self.assertIn("FULLMAG_RUNS_ROOT=/tmp/fullmag-mpi-testrun/runs", exec_args)
            self.assertIn(
                "FULLMAG_FEM_MESH_CACHE_DIR=/tmp/fullmag-mpi-testrun/fem-mesh-cache",
                exec_args,
            )
            self.assertIn("CUDA_CACHE_PATH=/tmp/fullmag-mpi-testrun/cuda-cache", exec_args)
            self.assertIn("mpirun", exec_args)
            self.assertIn("--allow-run-as-root", exec_args)
            self.assertIn("--bind-to", exec_args)
            bind_idx = exec_args.index("--bind-to")
            self.assertEqual(exec_args[bind_idx + 1], "core")
            np_idx = exec_args.index("-np")
            self.assertEqual(exec_args[np_idx + 1], "4")
            cli_idx = exec_args.index("/opt/fullmag/package/bin/fullmag-bin")
            script_idx = exec_args.index(container_script)
            self.assertGreater(script_idx, cli_idx)
            # Writable CLI storage flags appear after script path (preserving is_script_mode)
            # and keep output_dir and temp_dir disjoint under the isolated /tmp scratch root.
            ws_idx = exec_args.index("--workspace-root")
            out_idx = exec_args.index("--output-dir")
            tmp_idx = exec_args.index("--temp-dir")
            self.assertGreater(ws_idx, script_idx)
            self.assertGreater(out_idx, script_idx)
            self.assertGreater(tmp_idx, script_idx)
            self.assertEqual(exec_args[ws_idx + 1], "/tmp/fullmag-mpi-testrun/workspace")
            self.assertEqual(exec_args[out_idx + 1], "/tmp/fullmag-mpi-testrun/output/demo_mpi.zarr")
            self.assertEqual(exec_args[tmp_idx + 1], "/tmp/fullmag-mpi-testrun/temp")
            self.assertIn("--existing-output", exec_args)
            self.assertEqual(exec_args[exec_args.index("--existing-output") + 1], "timestamp")
            self.assertIn("OMP_NUM_THREADS=2", exec_args)

            self.assertNotIn("FULLMAG_FEM_NONLINEAR_CUDA_TRACE=1", exec_args)
            single_rank = dict(backend_container_id="a" * 64, np=1, container_script=container_script)
            self.assertNotIn("FULLMAG_DISABLE_PREVIEW_3D=1", exec_args)
            no_preview = module.build_docker_exec_mpi_args(
                **single_rank, output_group="loop", disable_preview_3d=True,
            )
            flag = no_preview.index("FULLMAG_DISABLE_PREVIEW_3D=1")
            self.assertEqual(no_preview[flag - 1], "--env")
            self.assertLess(flag, no_preview.index("mpirun"))
            self.assertEqual(no_preview[no_preview.index("--output-dir") + 1], "/user-data/loop/demo_mpi.zarr")
            traced = module.build_docker_exec_mpi_args(
                **single_rank, output_group="gpu.2a-01", nonlinear_cuda_trace=True,
            )
            self.assertIn("FULLMAG_FEM_NONLINEAR_CUDA_TRACE=1", traced)
            self.assertEqual(traced[traced.index("--output-dir") + 1], "/user-data/gpu.2a-01/demo_mpi.zarr")
            self.assertEqual(traced[traced.index("--existing-output") + 1], "error")
            for bad in ("..", "/outside", "group/child", ".hidden", "a" * 97):
                with self.assertRaises(ValueError):
                    module.build_docker_exec_mpi_args(**single_rank, output_group=bad)
            with self.assertRaises(ValueError):
                module.build_docker_exec_mpi_args(**single_rank, nonlinear_cuda_trace=True)
            with self.assertRaises(ValueError):
                module.build_docker_exec_mpi_args(
                    **single_rank, output_group="guarded", extra_cli_args=("--output-dir=/tmp",))
            with self.assertRaises(ValueError):
                module.build_docker_exec_mpi_args(
                    **{**single_rank, "np": 2}, output_group="guarded")

            # Respect explicit caller overrides in extra_cli_args without duplicating flags.
            custom_args = module.build_docker_exec_mpi_args(
                backend_container_id="a" * 64,
                np=1,
                container_script=container_script,
                scratch_root="/tmp/fullmag-mpi-custom",
                extra_cli_args=("--output-dir", "/opt/fullmag/script-output/custom.zarr"),
            )
            self.assertEqual(custom_args.count("--output-dir"), 1)
            self.assertEqual(
                custom_args[custom_args.index("--output-dir") + 1],
                "/opt/fullmag/script-output/custom.zarr",
            )
            self.assertNotIn("--existing-output", custom_args)

            # Reject unsafe scratch roots pointing into build, control, or read-only source trees.
            for forbidden in ("/build/mpi", "/opt/fullmag/runtime-control/mpi", "/opt/fullmag/source/mpi"):
                with self.assertRaises(ValueError):
                    module.build_docker_exec_mpi_args(
                        backend_container_id="a" * 64,
                        np=1,
                        container_script=container_script,
                        scratch_root=forbidden,
                    )

            # Dry-run verifies group and loader preflights without starting MPI.
            fake_pins = types.SimpleNamespace(
                attempt="b" * 32,
                config_sha256="c" * 64,
                source_root=source_root.resolve(),
                port=3371,
                backend_container_id="a" * 64,
                frontend_container_id="d" * 64,
            )
            with (mock.patch.object(module, "discover_backend_pins", return_value=fake_pins),
                  mock.patch.object(module, "cpu_cuda_compatibility_path",
                                    return_value="/system/lib:/usr/local/cuda/compat")):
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
            self.assertTrue(plan["scratch_root"].startswith("/tmp/fullmag-mpi-"))
            self.assertIn("LD_LIBRARY_PATH=/system/lib:/usr/local/cuda/compat", plan["command"])
            with mock.patch.object(module.subprocess, "run") as probe:
                probe.return_value = types.SimpleNamespace(returncode=0, stdout="")
                self.assertIsNone(module.cpu_cuda_compatibility_path("a" * 64))
                self.assertIn("test -f /usr/local/cuda/compat/libcuda.so.1", probe.call_args.args[0][-1])
                probe.return_value = types.SimpleNamespace(
                    returncode=0, stdout="/system/lib::/system/lib:/usr/local/cuda/compat",
                )
                self.assertEqual(module.cpu_cuda_compatibility_path("a" * 64),
                                 "/system/lib:/usr/local/cuda/compat")
                probe.return_value = types.SimpleNamespace(returncode=1, stdout="")
                with self.assertRaisesRegex(module.DiscoveryError, "CPU CUDA compatibility library"):
                    module.cpu_cuda_compatibility_path("a" * 64)

            user_data = Path(tmp) / "user-data"
            user_data.mkdir()
            with (mock.patch.object(module, "discover_backend_pins", return_value=fake_pins),
                  mock.patch.object(module, "resolve_container_cli_binary", return_value=module.CONTAINER_CLI_BINARY),
                  mock.patch.object(module, "cpu_cuda_compatibility_path", return_value=None),
                  mock.patch.object(module, "_session_root", return_value=user_data),
                  mock.patch.object(module, "_verified_package", return_value={"attempt": "e" * 32}) as verify,
                  mock.patch.object(module.subprocess, "run", return_value=types.SimpleNamespace(returncode=0)) as run):
                case = dict(repo_root=source_root, np=1, script=example_script, output_group="gpu.2a-01")
                module.run_mpi_script(**case, dry_run=True)
                self.assertFalse(any(user_data.iterdir()))
                self.assertEqual(run.call_count, 0)
                attempt = module.run_mpi_script(**case, nonlinear_cuda_trace=True)
                session = user_data / "gpu.2a-01"
                self.assertEqual((session / "demo_mpi.py").read_bytes(), example_script.read_bytes())
                record = module.json.loads((session / "demo_mpi.cli.json").read_text())
                self.assertEqual(record, attempt)
                self.assertEqual(record["script_sha256"], module.hashlib.sha256(example_script.read_bytes()).hexdigest())
                self.assertEqual(record["script_sha256_after"], record["script_sha256"])
                self.assertEqual(record["config_sha256"], fake_pins.config_sha256)
                self.assertEqual(record["runtime"]["attempt"], "e" * 32)
                self.assertIs(record["runtime_verified_after"], True)
                self.assertEqual(verify.call_count, 2)
                self.assertTrue(record["nonlinear_cuda_trace"])
                self.assertFalse(any(arg.startswith("LD_LIBRARY_PATH=") for arg in record["command"]))
                with self.assertRaises(FileExistsError):
                    module.run_mpi_script(**case)
                self.assertEqual(run.call_count, 1)

                def mutate_source(*args, **kwargs):
                    example_script.write_text("# changed during solve\n")
                    return types.SimpleNamespace(returncode=0)

                run.side_effect = mutate_source
                with self.assertRaisesRegex(ValueError, "script changed"):
                    module.run_mpi_script(**{**case, "output_group": "mutated"})
                run.side_effect = None
                verify.side_effect = [{"attempt": "e" * 32}, {"attempt": "f" * 32}]
                with self.assertRaisesRegex(module.DiscoveryError, "package changed"):
                    module.run_mpi_script(**{**case, "output_group": "switched"})
                rejected = module.json.loads((user_data / "switched/demo_mpi.cli.json").read_text())
                self.assertIs(rejected["runtime_verified_after"], False)

    @unittest.skipUnless(sys.platform.startswith("linux") and shutil.which("setfacl"),
                         "requires Linux POSIX ACLs")
    def test_persistent_session_keeps_inherited_backend_acl_mask(self) -> None:
        import docker_dev_mpi as module

        with tempfile.TemporaryDirectory(prefix="fullmag-mpi-acl-") as tmp:
            root = Path(tmp).resolve()
            data = root / "user-data"
            data.mkdir(mode=0o700)
            source = root / "case.py"
            source.write_bytes(b"pass\n")
            # A named ACL entry can only grant the bits in the mask.
            subprocess.run(
                ["setfacl", "-m", f"d:u:{os.getuid()}:rwx,d:g::---,d:o::---", str(data)],
                check=True,
            )
            with mock.patch.object(module, "_session_root", return_value=data):
                case, _, _ = module._save_session_input(
                    root, "/opt/fullmag/source/case.py", "own-case"
                )
            self.assertEqual(case.stat().st_mode & 0o777, 0o770)

    @unittest.skipUnless(os.name == "posix", "POSIX executable shell fixture")
    def test_persistent_session_checks_the_linked_publication_and_live_package(self) -> None:
        from dataclasses import replace

        import docker_dev_mpi as module
        from docker_dev_defaults import RuntimePins, ScriptPins

        root = "/opt/fullmag/package/"
        cli = module.CONTAINER_CLI_BINARY
        fem = root + "lib/libfullmag_fem.so"
        receipt = root + "backend-build-receipt.json"
        source = {"resolved_commit": "c" * 40, "source_snapshot_sha256": "d" * 64}
        artifacts = [{"path": p.removeprefix(root), "sha256": digest}
                     for p, digest in [(cli, "e" * 64), (fem, "f" * 64)]]
        raw = json.dumps(dict(state="succeeded", artifacts=artifacts, source=source)).encode()
        digest = module.hashlib.sha256(raw).hexdigest()
        runtime = RuntimePins("iteration", "8" * 32, "c" * 40, "d" * 64, digest)
        pins = ScriptPins("1" * 32, "2" * 64, REPO_ROOT, 3379, "a" * 64, "b" * 64, runtime)
        checksums = {receipt: digest, cli: "e" * 64, fem: "f" * 64}

        def read_only(command, **kwargs):
            self.assertIn(pins.backend_container_id, command)
            tail = command[command.index(pins.backend_container_id) + 1:]
            if tail == ["cat", receipt]:
                return subprocess.CompletedProcess(command, 0, raw, b"")
            self.assertEqual(tail[0], "sha256sum")
            self.assertEqual(set(tail[1:]), set(checksums))
            output = "".join(f"{checksums[p]}  {p}\n" for p in tail[1:])
            return subprocess.CompletedProcess(command, 0, output.encode(), b"")

        with (mock.patch.object(module, "bounded_capture", side_effect=read_only),
              mock.patch.object(module, "docker_argv", side_effect=lambda *args: list(args))):
            record = module._verified_package(pins, cli, require_fem=True)
            self.assertEqual(record["attempt"], runtime.attempt)
            self.assertNotEqual(record["attempt"], pins.attempt)
            self.assertEqual(record["cli_sha256"], "e" * 64)
            self.assertEqual(record["fem_sha256"], "f" * 64)
            for path in checksums:
                previous = checksums[path]
                checksums[path] = "0" * 64
                with self.subTest(path=path), self.assertRaises(module.DiscoveryError):
                    module._verified_package(pins, cli, require_fem=True)
                checksums[path] = previous
            for key, value in [("source_commit", "9" * 40), ("source_snapshot_sha256", "9" * 64),
                               ("backend_build_receipt_sha256", "9" * 64)]:
                wrong = replace(pins, runtime=replace(runtime, **{key: value}))
                with self.subTest(key=key), self.assertRaises(module.DiscoveryError):
                    module._verified_package(wrong, cli, require_fem=True)
            with self.assertRaises(module.DiscoveryError):
                module._verified_package(replace(pins, runtime=None), cli, require_fem=True)
            raw = b"[]"
            bad = replace(runtime, backend_build_receipt_sha256=module.hashlib.sha256(raw).hexdigest())
            with self.assertRaises(module.DiscoveryError):
                module._verified_package(replace(pins, runtime=bad), cli, require_fem=True)

    def test_just_storage_shell_dispatches_docker_dev_mpi_script_directly_and_fails_closed(self) -> None:
        shell = REPO_ROOT / "scripts" / "just_storage_shell.sh"
        with tempfile.TemporaryDirectory(prefix="fullmag-mpi-shell-") as tmp:
            probe = Path(tmp) / "python-probe"
            probe_log = Path(tmp) / "probe.jsonl"
            probe.write_text(
                f"#!{sys.executable}\n"
                "import json, os, sys\n"
                "with open(os.environ['FULLMAG_STORAGE_PROBE_LOG'], 'a', encoding='utf-8') as stream:\n"
                "    stream.write(json.dumps(sys.argv[1:]) + '\\n')\n"
                "if sys.argv[1:2] == ['-c']:\n"
                "    raise SystemExit(0)\n"
                "print(json.dumps(sys.argv[1:]))\n",
                encoding="utf-8",
            )
            probe.chmod(0o700)

            def dispatch(recipe: str) -> subprocess.CompletedProcess[str]:
                probe_log.write_text("", encoding="utf-8")
                return subprocess.run(
                    ["bash", str(shell), recipe],
                    env={
                        **os.environ,
                        "FULLMAG_STORAGE_PYTHON": str(probe),
                        "FULLMAG_STORAGE_PROBE_LOG": str(probe_log),
                    },
                    capture_output=True,
                    text=True,
                    timeout=15,
                    check=False,
                )

            prefix = f'python "{REPO_ROOT}/scripts/docker_dev_mpi.py" --repo-root "{REPO_ROOT}" '
            cases = (
                (
                    "--np '2' --script 'examples/fdm_cpu_relax_smoke.py'  ",
                    ["-B", str(REPO_ROOT / "scripts" / "docker_dev_mpi.py"), "--repo-root", str(REPO_ROOT), "--np", "2", "--script", "examples/fdm_cpu_relax_smoke.py"],
                ),
                (
                    "--np '2' --script 'examples/fdm_cpu_relax_smoke.py' --source-root '/selected/worktree' ",
                    ["-B", str(REPO_ROOT / "scripts" / "docker_dev_mpi.py"), "--repo-root", str(REPO_ROOT), "--np", "2", "--script", "examples/fdm_cpu_relax_smoke.py", "--source-root", "/selected/worktree"],
                ),
                (
                    "--np '2' --script 'examples/fdm_cpu_relax_smoke.py'  --port '3371'",
                    ["-B", str(REPO_ROOT / "scripts" / "docker_dev_mpi.py"), "--repo-root", str(REPO_ROOT), "--np", "2", "--script", "examples/fdm_cpu_relax_smoke.py", "--port", "3371"],
                ),
                (
                    "--np '4' --script 'examples/fdm_cpu_relax_smoke.py' --source-root '/selected/worktree' --port '3371'",
                    ["-B", str(REPO_ROOT / "scripts" / "docker_dev_mpi.py"), "--repo-root", str(REPO_ROOT), "--np", "4", "--script", "examples/fdm_cpu_relax_smoke.py", "--source-root", "/selected/worktree", "--port", "3371"],
                ),
            )
            cases += ((
                "--np '1' --script 'examples/demo.py' --output-group 'gpu_2a' --bind-to 'none' --nonlinear-cuda-trace",
                ["-B", str(REPO_ROOT / "scripts" / "docker_dev_mpi.py"), "--repo-root", str(REPO_ROOT),
                 "--np", "1", "--script", "examples/demo.py", "--output-group", "gpu_2a",
                 "--bind-to", "none", "--nonlinear-cuda-trace"],
            ),)
            for suffix, expected in cases:
                with self.subTest(suffix=suffix):
                    result = dispatch(prefix + suffix)
                    self.assertEqual(result.returncode, 0, result.stderr)
                    self.assertEqual(json.loads(result.stdout), expected)
                    calls = [json.loads(line) for line in probe_log.read_text(encoding="utf-8").splitlines()]
                    self.assertEqual(len(calls), 2)
                    self.assertEqual(calls[1], expected)

            # Malformed or smuggled recipes must fail closed with exit code 2 without invoking the runner.
            for bad_suffix in (
                "--np '1' --script 'examples/demo.py' --output-group '../test' --bind-to 'none'",
                "--np '1' --script 'examples/demo.py' --nonlinear-cuda-trace",
                "--np '2' --script 'examples/fdm_cpu_relax_smoke.py'; true",
                "--np 'abc' --script 'examples/fdm_cpu_relax_smoke.py'",
                "--np '2' --script 'examples/fdm_cpu_relax_smoke.py' --port 'notaport'",
            ):
                with self.subTest(bad_suffix=bad_suffix):
                    result = dispatch(prefix + bad_suffix)
                    self.assertEqual(result.returncode, 2, f"Expected exit 2 for {bad_suffix!r}, got {result.returncode}: {result.stderr}")


if __name__ == "__main__":
    unittest.main()
