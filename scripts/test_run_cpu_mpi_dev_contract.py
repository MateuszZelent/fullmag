"""Lightweight tests for the managed CPU MPI gate; no MPI or Docker required."""
import io
from pathlib import Path
import shutil
import subprocess
import sys
import tempfile
import unittest
from unittest.mock import patch

sys.path.insert(0, str(Path(__file__).resolve().parent))
import run_cpu_mpi_dev_contract as gate


class CpuMpiGateTests(unittest.TestCase):
    @unittest.skipUnless(shutil.which("cmake"), "CMake script interpreter is unavailable")
    def test_fftw_is_optional_for_exchange_but_required_for_cpu_mpi(self):
        # Script mode only. No project, compiler, host library lookup or build.
        module = Path(__file__).resolve().parents[1] / "native/mpi/fdm_exchange.cmake"
        with tempfile.TemporaryDirectory() as directory:
            script = Path(directory) / "probe.cmake"
            script.write_text(
                'cmake_minimum_required(VERSION 3.18)\n'
                'set(CMAKE_FIND_USE_CMAKE_PATH FALSE)\n'
                'set(CMAKE_FIND_USE_CMAKE_ENVIRONMENT_PATH FALSE)\n'
                'set(CMAKE_FIND_USE_SYSTEM_ENVIRONMENT_PATH FALSE)\n'
                'set(CMAKE_FIND_USE_CMAKE_SYSTEM_PATH FALSE)\n'
                f'include("{module.as_posix()}")\n'
                'fullmag_find_fdm_fftw_mpi(${mode})\n'
            )
            for mode in ("", "REQUIRED"):
                with self.subTest(mode=mode):
                    result = subprocess.run(
                        ["cmake", f"-Dmode={mode}", "-P", str(script)], cwd=directory,
                        capture_output=True, text=True, timeout=10,
                    )
                    if mode:
                        self.assertNotEqual(result.returncode, 0)
                        self.assertIn("fftw3-mpi.h", result.stderr)
                    else:
                        self.assertEqual(result.returncode, 0, result.stderr)
                        self.assertIn("exchange only", result.stdout)

    def test_managed_probe_builds_every_early_executable(self):
        root = Path(__file__).resolve().parents[1]
        target = (root / "native/CMakeLists.txt").read_text().split(
            "add_custom_target(cpu_mpi_dev_contract", 1)[1].split("USES_TERMINAL", 1)[0]
        built = set(target.split("--target", 1)[1].split())
        make_probe = (root / "Makefile").read_text().split(
            '--build "$$cpu_probe_root" --target', 1)[1].split("--parallel", 1)[0]
        for executable in ("cpu_mpi_runtime_contract", "fem_mpi_exchange_contract",
                           "fdm_mpi_exchange_contract", "fullmag_cpu_mpi_solve"):
            with self.subTest(executable=executable):
                self.assertIn(executable, built)
                self.assertIn(executable, make_probe.split())

    def test_requires_exact_cases_and_rejects_skipped_results(self):
        with tempfile.TemporaryDirectory() as directory:
            report = Path(directory) / "results.xml"
            report.write_text('<testsuite><testcase name="sample" status="run"/></testsuite>')
            gate.verify_junit(report, "sample")
            for xml in (
                '<testsuite/>',
                '<testsuite><testcase name="other" status="run"/></testsuite>',
                '<testsuite><testcase name="sample" status="notrun"><skipped/></testcase></testsuite>',
                '<testsuite><testcase name="sample" status="run"><failure/></testcase></testsuite>',
                '<testsuite><testcase name="sample" status="run"/><testcase name="sample" status="run"/></testsuite>',
            ):
                with self.subTest(xml=xml):
                    report.write_text(xml)
                    with self.assertRaises(ValueError):
                        gate.verify_junit(report, "sample")

    def test_cases_use_exact_name_and_timeout(self):
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            seen = []
            def run(argv, **kwargs):
                seen.append((argv, kwargs))
                report = Path(argv[argv.index("--output-junit") + 1])
                report.write_text('<testsuite><testcase name="sample" status="run"/></testsuite>')
                return type("Result", (), {"returncode": 0})()
            with patch.object(gate.subprocess, "run", side_effect=run):
                gate.run_case(root, "sample", root)
            argv, kwargs = seen[0]
            self.assertEqual(argv[argv.index("-R") + 1], "^sample$")
            self.assertIn("--no-tests=error", argv)
            self.assertGreater(kwargs["timeout"], 0)

    def test_cpu_mpi_cases_use_isolated_parallel_mfem(self):
        calls = []
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            fem, fdm = root / "fem", root / "fdm"
            for entry in (fem, fdm, fem / "cpu-mpi"):
                entry.mkdir()
                (entry / "CMakeCache.txt").touch()
            env = {
                "FULLMAG_DIRECT_COMPOSE": "1", "FULLMAG_BACKEND_CARGO_PROFILE": "backend-dev",
                "FULLMAG_INTERNAL_NATIVE_CONTRACTS": "cpu-mpi",
                "FULLMAG_FEM_NATIVE_BUILD_ROOT": str(fem),
                "FULLMAG_FDM_NATIVE_BUILD_ROOT": str(fdm),
            }
            with patch.dict(gate.os.environ, env, clear=True), patch.object(
                    gate, "run_case", side_effect=lambda path, name, _: calls.append((path, name))):
                gate.main()
                self.assertEqual(len(set(calls)), 83)
                for case in gate.SPATIAL_CASES:
                    self.assertIn((fem / "cpu-mpi", case), calls)
                for lane in ("fdm", "fem"):
                    for ranks in (1, 2, 3, 4, 5, 6, 10, 15):
                        self.assertIn((fem / "cpu-mpi", f"cpu_mpi_solve_{lane}_{ranks}"), calls)
                self.assertIn((fem / "cpu-mpi", "cpu_mpi_rejects_singleton_world"), calls)
                self.assertIn((fem / "cpu-mpi/backends/fem", "fem_mpi_air_only_rank"), calls)
                self.assertIn((fem / "cpu-mpi/backends/fem", "fem_mpi_rk4_collective_reject"), calls)
                self.assertIn((fdm / "backends/fdm", "fdm_mpi_exchange_4"), calls)
                self.assertIn((fdm / "backends/fdm", "fdm_endpoint_failure"), calls)
                self.assertIn((fdm / "backends/fdm", "fdm_endpoint_failure_3"), calls)
                self.assertIn((fdm / "backends/fdm", "fdm_demag_remote_impulse_3"), calls)
                for case in ("fdm_fft_film", "fdm_fft_3d", "fdm_fft_llg", "fdm_newell_far_field",
                             "fdm_llg_operator_binding", "fdm_adaptive_one_rank", "fdm_fft_film_far"):
                    for suffix in ("", "_3"):
                        self.assertIn((fdm / "backends/fdm", case + suffix), calls)
                self.assertIn((fem / "cpu-mpi/backends/fem", "fem_mpi_rk4_100_steps"), calls)
                self.assertIn((fem / "cpu-mpi/backends/fem", "fem_mpi_rk4_uniform_precession"), calls)
                for suffix in ("", "_air_only_rank", "_collective_reject"):
                    self.assertIn((fem / "cpu-mpi/backends/fem", "fem_mpi_rk4_demag" + suffix), calls)
                for case in ("accept", "air_only_rank", "retry", "endpoint_failure", "collective_reject"):
                    self.assertIn((fem / "cpu-mpi/backends/fem", "fem_mpi_rk45_" + case), calls)
                (fem / "cpu-mpi/CMakeCache.txt").unlink()
                with self.assertRaises(SystemExit):
                    gate.main()

    def test_early_cpu_probe_runs_without_gpu_build_outputs(self):
        calls = []
        with tempfile.TemporaryDirectory() as directory:
            fem = Path(directory)
            cpu = fem / "cpu-mpi"
            cpu.mkdir()
            (cpu / "CMakeCache.txt").touch()
            env = {
                "FULLMAG_DIRECT_COMPOSE": "1", "FULLMAG_BACKEND_CARGO_PROFILE": "backend-dev",
                "FULLMAG_INTERNAL_NATIVE_CONTRACTS": "cpu-mpi",
                "FULLMAG_FEM_NATIVE_BUILD_ROOT": str(fem),
            }
            with patch.dict(gate.os.environ, env, clear=True), patch.object(
                    gate, "run_case", side_effect=lambda path, name, _: calls.append(name)):
                gate.main(early=True)
                self.assertEqual(tuple(calls), gate.RUNTIME_CASES + gate.SOLVE_CASES + gate.SPATIAL_CASES + gate.FEM_CASES + gate.FDM_EXCHANGE_CASES)
                # The final gate must still require the FDM build.
                with self.assertRaises((KeyError, SystemExit)):
                    gate.main()

    def test_nonzero_and_timeout_do_not_pass(self):
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            with patch.object(gate.subprocess, "run", return_value=type("Result", (), {"returncode": 1})()):
                with self.assertRaises(RuntimeError):
                    gate.run_case(root, "sample", root)
            with patch.object(gate.subprocess, "run", side_effect=gate.subprocess.TimeoutExpired("ctest", 1)):
                with self.assertRaises(RuntimeError):
                    gate.run_case(root, "sample", root)


if __name__ == "__main__":
    unittest.main()
