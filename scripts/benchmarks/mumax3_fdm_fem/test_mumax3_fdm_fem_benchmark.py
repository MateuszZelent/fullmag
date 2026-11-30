"""Pure-stdlib unit tests for the MuMax3 vs Fullmag FDM/FEM benchmark suite."""

from __future__ import annotations

import ctypes
import importlib.util
import math
import py_compile
import re
import sys
import tempfile
import unittest
from pathlib import Path


BENCH_DIR = Path(__file__).resolve().parent
REPO_ROOT = BENCH_DIR.parents[2]
FDM_HEADER = REPO_ROOT / "native" / "include" / "fullmag_fdm.h"


def _load_module(name: str, path: Path):
    spec = importlib.util.spec_from_file_location(name, path)
    assert spec is not None and spec.loader is not None
    module = importlib.util.module_from_spec(spec)
    sys.modules[name] = module
    spec.loader.exec_module(module)
    return module


class Mumax3FdmFemBenchmarkSuiteTests(unittest.TestCase):
    def test_all_benchmark_scripts_compile_without_hardcoded_user_paths(self) -> None:
        py_files = sorted(BENCH_DIR.rglob("*.py"))
        self.assertGreaterEqual(len(py_files), 10)
        for py_path in py_files:
            py_compile.compile(str(py_path), doraise=True)

        forbidden_re = re.compile(r"/home/[A-Za-z0-9_.-]+|C:\\\\Users\\\\")
        for file_path in sorted(BENCH_DIR.rglob("*")):
            if not file_path.is_file() or file_path.name == Path(__file__).name:
                continue
            if file_path.suffix in {".py", ".mx3", ".md", ".json", ".csv"}:
                text = file_path.read_text(encoding="utf-8")
                self.assertIsNone(
                    forbidden_re.search(text),
                    f"Hardcoded user path found in {file_path}",
                )

    def test_fdm_abi_header_parser_matches_contract_sizes(self) -> None:
        abi = _load_module("bench_fdm_gpu_abi_test", BENCH_DIR / "bench_fdm_gpu_abi.py")
        self.assertTrue(FDM_HEADER.is_file(), f"Missing header at {FDM_HEADER}")
        text = abi.strip_comments(FDM_HEADER.read_text(encoding="utf-8"))
        known: dict[str, type] = {}
        for sname in (
            "fullmag_fdm_grid_desc",
            "fullmag_fdm_material_desc",
            "fullmag_fdm_plan_desc",
            "fullmag_fdm_step_stats",
            "fullmag_fdm_device_info",
        ):
            known[sname] = abi.parse_struct(text, sname, known, header=FDM_HEADER)

        pipe_t = abi.parse_struct(text, "fullmag_fdm_local_pipeline_telemetry_v1", known, header=FDM_HEADER)
        ws_t = abi.parse_struct(text, "fullmag_fdm_gpu_workspace_telemetry_v1", known, header=FDM_HEADER)
        ppol_t = abi.parse_struct(text, "fullmag_fdm_precision_policy_telemetry_v1", known, header=FDM_HEADER)
        epcache_t = abi.parse_struct(text, "fullmag_fdm_endpoint_cache_telemetry_v1", known, header=FDM_HEADER)

        self.assertEqual(ctypes.sizeof(pipe_t), 208)
        self.assertEqual(ctypes.sizeof(ws_t), 160)
        self.assertEqual(ctypes.sizeof(ppol_t), 40)
        self.assertEqual(ctypes.sizeof(epcache_t), 240)

        self.assertEqual(abi.enum_value(text, "FULLMAG_FDM_PRECISION_SINGLE"), 1)
        self.assertEqual(abi.enum_value(text, "FULLMAG_FDM_PRECISION_DOUBLE"), 2)
        self.assertEqual(abi.enum_value(text, "FULLMAG_FDM_INTEGRATOR_HEUN"), 1)
        self.assertEqual(abi.enum_value(text, "FULLMAG_FDM_STATS_NONE"), 1)
        self.assertEqual(abi.enum_value(text, "FULLMAG_FDM_EXCHANGE_PAIR_HARMONIC_MEAN"), 1)

    def test_run_fullmag_suite_fem_metadata_parsers(self) -> None:
        runner = _load_module("run_fullmag_suite_test", BENCH_DIR / "run_fullmag_suite.py")
        gpu_meta = {
            "mesh": {
                "node_count": 1524,
                "element_count": 7008,
                "mesh_build_report": {
                    "mesh_statistics": {
                        "parts": [
                            {"id": "marker:2", "marker": 2, "node_count": 852},
                            {"id": "marker:1", "marker": 1, "node_count": 672},
                        ]
                    }
                },
            },
            "execution_provenance": {
                "fem_poisson_demag": {
                    "linear_solver": "CG",
                    "preconditioner": "AMG",
                    "resolved_linear_solver": "cudss_direct",
                    "actual_iterations": 2,
                }
            },
        }
        self.assertEqual(runner._extract_fem_mag_nodes(gpu_meta), 672)
        demag_gpu, _ = runner._resolve_fem_demag_backend(gpu_meta["execution_provenance"])
        self.assertEqual(demag_gpu, "cuDSS_direct")

        cpu_meta = {
            "mesh": {
                "mesh_build_report": {
                    "magnetic_submesh_signatures": [
                        {"node_count": 2000},
                        {"node_count": 530},
                    ]
                }
            },
            "execution_provenance": {
                "fem_poisson_demag": {
                    "linear_solver": "CG",
                    "preconditioner": "AMG",
                    "actual_iterations": 37,
                }
            },
        }
        self.assertEqual(runner._extract_fem_mag_nodes(cpu_meta), 2530)
        demag_cpu, _ = runner._resolve_fem_demag_backend(cpu_meta["execution_provenance"])
        self.assertEqual(demag_cpu, "CG+AMG")

    def test_plot_benchmarks_spline_and_table_parser_stdlib_only(self) -> None:
        plotter = _load_module("plot_benchmarks_test", BENCH_DIR / "plot_benchmarks.py")
        # Natural cubic spline is exact for affine functions and < 1e-6 on smooth sinusoid.
        xs_lin = [0.0, 1.0, 2.5, 4.0]
        ys_lin = [2.0 * x - 0.5 for x in xs_lin]
        eval_lin = [0.3, 1.7, 3.25]
        for xv, av in zip(eval_lin, plotter.natural_cubic_spline(xs_lin, ys_lin, eval_lin)):
            self.assertLess(abs(av - (2.0 * xv - 0.5)), 1e-12)

        xs = [i * 1e-12 for i in range(101)]
        ys = [math.sin(2.0 * math.pi * (x / 1e-10)) for x in xs]
        x_eval = [3.1e-12, 14.1e-12, 44.1e-12, 99.7e-12]
        approx = plotter.natural_cubic_spline(xs, ys, x_eval)
        for xv, av in zip(x_eval, approx):
            exact = math.sin(2.0 * math.pi * (xv / 1e-10))
            self.assertLess(abs(av - exact), 1e-6)

        with tempfile.TemporaryDirectory() as tmpdir:
            tbl = Path(tmpdir) / "table.txt"
            tbl.write_text(
                "# t (s)\tmx ()\tmy ()\tmz ()\tE_total (J)\n"
                "0\t1\t0\t0\t1.0e-18\n"
                "1e-12\t0.99\t0.01\t-0.002\t0.99e-18\n",
                encoding="utf-8",
            )
            headers, rows = plotter.load_mumax_parity_table(tbl)
            self.assertEqual(headers, ["t", "mx", "my", "mz", "E_total"])
            self.assertEqual(len(rows), 2)
            self.assertAlmostEqual(rows[1]["my"], 0.01)

        self.assertEqual(plotter.hex_rgb("#0284C7", 0.5), (2 / 255.0, 132 / 255.0, 199 / 255.0, 0.5))


if __name__ == "__main__":
    unittest.main()
