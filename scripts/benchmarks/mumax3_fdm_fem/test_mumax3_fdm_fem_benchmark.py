"""Unit and regression tests for the MuMax3 vs Fullmag FDM/FEM benchmark suite."""

from __future__ import annotations

import csv
import ctypes
import importlib.util
import json
import math
import os
import py_compile
import re
import stat
import sys
import tempfile
import unittest
from pathlib import Path

try:
    import numpy as np
except ImportError:
    np = None  # type: ignore[assignment]

try:
    import gi

    gi.require_version("Pango", "1.0")
    gi.require_version("PangoCairo", "1.0")
    gi.require_version("Rsvg", "2.0")
    import cairo  # noqa: F401

    _HAS_CAIRO = True
except Exception:
    _HAS_CAIRO = False


BENCH_DIR = Path(__file__).resolve().parent
REPO_ROOT = BENCH_DIR.parents[2]
FDM_HEADER = REPO_ROOT / "native" / "include" / "fullmag_fdm.h"
DATA_DIR = REPO_ROOT / "benchmarks" / "mumax3-fdm-fem"
REPORT_MD = REPO_ROOT / "docs" / "performance" / "mumax3-fdm-fem-benchmark-2026-11-30.md"
PLOT_DIR = REPO_ROOT / "docs" / "performance" / "mumax3-fdm-fem-benchmark-2026-11-30"


def _load_module(name: str, path: Path):
    spec = importlib.util.spec_from_file_location(name, path)
    assert spec is not None and spec.loader is not None
    module = importlib.util.module_from_spec(spec)
    sys.modules[name] = module
    spec.loader.exec_module(module)
    return module


def _write_fake_fullmag_bin(bin_path: Path, *, with_parity_table: bool = False) -> None:
    script = """#!/usr/bin/env python3
import csv, json, sys
from pathlib import Path
out_dir = None
for idx, arg in enumerate(sys.argv):
    if arg == "--output-dir" and idx + 1 < len(sys.argv):
        out_dir = Path(sys.argv[idx + 1])
assert out_dir is not None
art = out_dir / "artifacts"
art.mkdir(parents=True, exist_ok=True)
(art / "metadata.json").write_text(json.dumps({
    "status": "completed",
    "mesh": {"node_count": 100, "element_count": 200, "mesh_build_report": {"magnetic_submesh_signatures": [{"node_count": 40}]}},
    "execution_provenance": {
        "execution_engine": "test_engine",
        "device_name": "cpu",
        "precision": "double",
        "execution_resolution": {"fallback_occurred": False},
        "fem_poisson_demag": {"linear_solver": "CG", "preconditioner": "AMG"},
    },
}), encoding="utf-8")
with (art / "solver_steps.csv").open("w", newline="", encoding="utf-8") as h:
    w = csv.writer(h)
    w.writerow(["step", "dt_s", "wall_time_ns", "rhs_evals", "demag_iterations"])
    for st in range(1, 20):
        w.writerow([st, 3.4e-14, 1_000_000, 2, 0])
"""
    if with_parity_table:
        script += """
with (art / "parity_table.txt").open("w", encoding="utf-8") as h:
    h.write("stage_id\\tstage_index\\ttarget_sample_index\\tstage_sample_index\\tclock_kind\\tcoordinate\\tstep\\tt[s]\\tmx[1]\\tmy[1]\\tmz[1]\\te_ex[J]\\te_demag[J]\\te_ext[J]\\te_total[J]\\n")
    for ps in range(101):
        h.write(f"run0\\t0\\t{ps}\\t{ps}\\tphysical_time\\t{ps*1e-12:.17e}\\t{ps*10}\\t{ps*1e-12:.17e}\\t{1.0 - 0.005*ps}\\t{0.005*ps}\\t0.0\\t1e-19\\t8e-19\\t-1e-19\\t8e-19\\n")
"""
    script += 'print(json.dumps({"ok": True}))\n'
    bin_path.write_text(script, encoding="utf-8")
    bin_path.chmod(bin_path.stat().st_mode | stat.S_IXUSR)


class Mumax3FdmFemBenchmarkSuiteTests(unittest.TestCase):
    def test_all_benchmark_scripts_compile_without_hardcoded_user_paths(self) -> None:
        py_files = sorted(BENCH_DIR.rglob("*.py"))
        self.assertGreaterEqual(len(py_files), 10)
        for py_path in py_files:
            py_compile.compile(str(py_path), doraise=True)

        forbidden_re = re.compile(r"/home/[A-Za-z0-9_.-]+|C:\\\\Users\\\\")
        for root in (BENCH_DIR, DATA_DIR, PLOT_DIR):
            if not root.exists():
                continue
            for file_path in sorted(root.rglob("*")):
                if not file_path.is_file() or file_path.name == Path(__file__).name:
                    continue
                if file_path.suffix in {".py", ".mx3", ".md", ".json", ".csv"}:
                    text = file_path.read_text(encoding="utf-8")
                    self.assertIsNone(
                        forbidden_re.search(text),
                        f"Hardcoded user path found in {file_path}",
                    )
        self.assertIsNone(
            re.compile(r"/home/[A-Za-z0-9_.-]+|C:\\\\Users\\\\").search(
                REPORT_MD.read_text(encoding="utf-8")
            )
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
        self.assertEqual(abi.enum_value(text, "FULLMAG_FDM_OBSERVABLE_H_DEMAG"), 3)
        self.assertEqual(abi.enum_value(text, "FULLMAG_FDM_PRECISION_POLICY_FULL_DOUBLE"), 1)
        self.assertEqual(abi.enum_value(text, "FULLMAG_FDM_PRECISION_POLICY_SINGLE_STORAGE_FP64_REDUCTION"), 2)

    @unittest.skipUnless(np is not None, "NumPy required for 2D Newell tensor math tests")
    def test_newell_2d_tensor_math_and_spectrum_layout(self) -> None:
        abi = _load_module("bench_fdm_gpu_abi_test", BENCH_DIR / "bench_fdm_gpu_abi.py")
        dx = dy = dz = 4.0e-9
        r8 = abi.compute_newell_2d_realspace(8, 8, dx, dy, dz)
        self.assertAlmostEqual(r8["xx"][0, 0], 1.0 / 3.0, places=14)
        self.assertAlmostEqual(r8["yy"][0, 0], 1.0 / 3.0, places=14)
        self.assertAlmostEqual(r8["zz"][0, 0], 1.0 / 3.0, places=14)
        self.assertAlmostEqual(r8["xx"][0, 0] + r8["yy"][0, 0] + r8["zz"][0, 0], 1.0, places=14)
        self.assertEqual(r8["xy"][0, 0], 0.0)

        # Nyquist rows/columns remain zero.
        self.assertTrue(np.all(r8["xx"][8, :] == 0.0))
        self.assertTrue(np.all(r8["xx"][:, 8] == 0.0))
        self.assertTrue(np.all(r8["xy"][8, :] == 0.0))
        self.assertTrue(np.all(r8["xy"][:, 8] == 0.0))

        # Quadrant reflection parities: xx/yy/zz even in x,y; xy odd in x,y.
        self.assertTrue(np.allclose(r8["xx"][2, 1:8], r8["xx"][2, 15:8:-1], rtol=1e-14, atol=1e-15))
        self.assertTrue(np.allclose(r8["xx"][1:8, 3], r8["xx"][15:8:-1, 3], rtol=1e-14, atol=1e-15))
        self.assertTrue(np.allclose(r8["xy"][2, 1:8], -r8["xy"][2, 15:8:-1], rtol=1e-14, atol=1e-15))
        self.assertTrue(np.allclose(r8["xy"][1:8, 3], -r8["xy"][15:8:-1, 3], rtol=1e-14, atol=1e-15))

        # 32x32x1 spectrum layout & Permalloy E_demag(0) vs FDM CPU FP64 oracle.
        r32 = abi.compute_newell_2d_realspace(32, 32, dx, dy, dz)
        sp32 = abi.build_newell_2d_demag_spectra(32, 32, dx, dy, dz)
        self.assertEqual(sp32["spec_len"], 2 * 64 * 64)
        self.assertTrue(np.all(sp32["xz"] == 0.0))
        self.assertTrue(np.all(sp32["yz"] == 0.0))

        for comp in ("xx", "yy", "zz", "xy"):
            k = sp32[comp].view(np.complex128).reshape(64, 64)
            self.assertTrue(np.allclose(k, np.fft.fft2(r32[comp]), rtol=1e-13, atol=1e-15), comp)

        kxx = sp32["xx"].view(np.complex128).reshape(64, 64)
        ms = 800_000.0
        m = np.zeros((64, 64), dtype=np.float64)
        m[:32, :32] = 1.0
        hx = -ms * np.fft.ifft2(kxx * np.fft.fft2(m)).real[:32, :32]
        e0_demag = -0.5 * abi.MU0 * ms * (dx * dy * dz) * float(hx.sum())
        ref_e0 = 1.101563884178097e-18
        self.assertLess(abs(e0_demag - ref_e0) / ref_e0, 1e-9)

    def test_abi_check_rc_and_telemetry_validators(self) -> None:
        abi = _load_module("bench_fdm_gpu_abi_test", BENCH_DIR / "bench_fdm_gpu_abi.py")
        runner = _load_module("run_fullmag_suite_test", BENCH_DIR / "run_fullmag_suite.py")
        abi._check_rc(0, "ok_call")

        class _FakeLib:
            def fullmag_fdm_backend_last_error(self, handle):
                return b"simulated native getter failure"

        with self.assertRaisesRegex(RuntimeError, "get_gpu_workspace_telemetry_v1 failed rc=7: simulated native getter failure"):
            abi._check_rc(7, "get_gpu_workspace_telemetry_v1", _FakeLib(), 123)

        class _Bag:
            def __init__(self, **kwargs):
                self.__dict__.update(kwargs)

        good_stats = _Bag(hot_loop_d2h_bytes=0, hot_loop_host_sync_count=0)
        good_pipe = _Bag(direct_fused_field_rhs_launch_count=200)
        good_ws = _Bag(observed_step_count=100, step_fft_plan_creation_count=0, step_device_allocation_count=0)
        good_ppol = _Bag(realization=2)
        abi._validate_telemetry(
            precision="single",
            expected_steps=100,
            stats=good_stats,
            pipe=good_pipe,
            ws=good_ws,
            ppol=good_ppol,
            pol_full_double=1,
            pol_single_fp64_red=2,
        )

        bad_ws = _Bag(observed_step_count=99, step_fft_plan_creation_count=0, step_device_allocation_count=0)
        with self.assertRaises(RuntimeError):
            abi._validate_telemetry(
                precision="single",
                expected_steps=100,
                stats=good_stats,
                pipe=good_pipe,
                ws=bad_ws,
                ppol=good_ppol,
                pol_full_double=1,
                pol_single_fp64_red=2,
            )

        with self.assertRaisesRegex(ValueError, "schema"):
            runner.validate_abi_results({"schema": "fullmag.fdm_gpu_abi_benchmark.v1"})

        with self.assertRaisesRegex(ValueError, "self_check"):
            runner.validate_abi_results({
                "schema": runner.ABI_EXPECTED_SCHEMA,
                "demag_kernel_kind": runner.ABI_EXPECTED_KERNEL_KIND,
                "self_check": {"passed": False},
            })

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

    def test_run_fullmag_suite_safety_isolation_and_parity_t0_semantics(self) -> None:
        runner = _load_module("run_fullmag_suite_test", BENCH_DIR / "run_fullmag_suite.py")
        self.assertFalse(hasattr(runner, "DEFAULT_TMP_ROOT"))
        self.assertNotIn('shutil.rmtree', (BENCH_DIR / "run_fullmag_suite.py").read_text(encoding="utf-8"))

        for bad in (Path("/"), Path("/build"), Path("/build/mumax3-bench-tmp"), Path("/state"), BENCH_DIR):
            with self.assertRaises(ValueError):
                runner.validate_managed_dir(bad, label="tmp_root")

        with tempfile.TemporaryDirectory() as td:
            base = Path(td) / "bench_base"
            base.mkdir()
            fake_bin = Path(td) / "fake_fullmag_bin.py"
            _write_fake_fullmag_bin(fake_bin, with_parity_table=True)

            parser_args = type("Args", (), {
                "base_dir": str(base),
                "trial_id": "t001",
                "trial_dir": None,
                "scripts_dir": None,
                "parity_dir": None,
                "parity_out_dir": None,
                "telemetry_dir": None,
                "tmp_root": None,
                "abi_json": None,
                "out_json": None,
                "fullmag_bin": str(fake_bin),
                "commit": "abc1234",
                "allow_resume": False,
                "reuse_parity": False,
                "merge_existing": False,
            })()
            cfg = runner.build_config(parser_args)
            self.assertEqual(cfg.trial_dir, base / "trials" / "t001")
            self.assertEqual(cfg.tmp_root, base / "trials" / "t001" / "tmp")
            self.assertFalse(str(cfg.tmp_root).startswith("/build"))

            # Pre-existing caller dir with sentinel must NEVER be deleted on keep_out=False.
            caller_dir = Path(td) / "caller_existing"
            caller_dir.mkdir()
            sentinel = caller_dir / "keep_me.txt"
            sentinel.write_text("important", encoding="utf-8")
            rec = runner.run_one(
                cfg,
                case_id="case_safe",
                script_path=fake_bin,
                backend="fem",
                env_overrides={},
                out_dir=caller_dir,
                keep_out=False,
            )
            self.assertEqual(rec["returncode"], 0)
            self.assertTrue(sentinel.is_file())
            self.assertEqual(sentinel.read_text(encoding="utf-8"), "important")

            # keep_out=True refuses to overwrite pre-existing out_dir.
            with self.assertRaises(FileExistsError):
                runner.run_one(
                    cfg,
                    case_id="case_keep_fail",
                    script_path=fake_bin,
                    backend="fem",
                    env_overrides={},
                    out_dir=caller_dir,
                    keep_out=True,
                )

            # build_initial_payload never copies fdm_gpu_fp32 to cli_crosscheck.
            payload_no_copy = runner.build_initial_payload(
                cfg,
                phases={"cpu"},
                gpu0={"name": "TestGPU"},
                existing={"commit": "abc1234", "fdm_gpu_fp32": [{"n": 32, "method": "abi"}]},
                shared_libs={},
                fullmag_bin_sha="sha_bin",
                cpu_limit={"label": "test"},
                abi_data=None,
            )
            self.assertNotIn("fdm_gpu_fp32_cli_crosscheck", payload_no_copy)

            # parity_reuse rejects missing or mismatched parity_provenance.json.
            pz = cfg.parity_out_dir / "parity_fem_gpu_fp64.zarr"
            (pz / "artifacts").mkdir(parents=True)
            (pz / "artifacts" / "metadata.json").write_text("{}", encoding="utf-8")
            (pz / "artifacts" / "solver_steps.csv").write_text("step\n", encoding="utf-8")
            script_p = cfg.parity_scripts_dir / "parity_fem_gpu_fp64.py"
            self.assertFalse(
                runner._check_parity_reuse(
                    zarr_dir=pz,
                    script=script_p,
                    fullmag_bin=str(fake_bin),
                    shared_libs={"lib": "s1"},
                    commit="abc1234",
                )
            )
            good_prov = {
                "script_sha256": runner._sha256_file(script_p),
                "fullmag_bin_sha256": runner._sha256_file(fake_bin),
                "shared_libs_sha256": {"lib": "s1"},
                "git_commit": "abc1234",
                "status": "ok",
                "fallback_occurred": False,
                "solver_step_rows": 1000,
                "endpoint_time_s": 100e-12,
            }
            (pz / "parity_provenance.json").write_text(json.dumps(good_prov), encoding="utf-8")
            self.assertTrue(
                runner._check_parity_reuse(
                    zarr_dir=pz,
                    script=script_p,
                    fullmag_bin=str(fake_bin),
                    shared_libs={"lib": "s1"},
                    commit="abc1234",
                )
            )
            good_prov["fallback_occurred"] = True
            (pz / "parity_provenance.json").write_text(json.dumps(good_prov), encoding="utf-8")
            self.assertFalse(
                runner._check_parity_reuse(
                    zarr_dir=pz,
                    script=script_p,
                    fullmag_bin=str(fake_bin),
                    shared_libs={"lib": "s1"},
                    commit="abc1234",
                )
            )

            # Case A: StageAutosave parity_table.txt yields genuine t=0 (101 rows, no synthesized_t0).
            z_txt = Path(td) / "z_txt"
            (z_txt / "artifacts").mkdir(parents=True)
            with (z_txt / "artifacts" / "parity_table.txt").open("w", encoding="utf-8") as h:
                h.write("stage_id\tstage_index\ttarget_sample_index\tstage_sample_index\tclock_kind\tcoordinate\tstep\tt[s]\tmx[1]\tmy[1]\tmz[1]\te_ex[J]\te_demag[J]\te_ext[J]\te_total[J]\n")
                for ps in range(101):
                    h.write(f"s0\t0\t{ps}\t{ps}\tphysical_time\t{ps*1e-12:.17e}\t{ps*10}\t{ps*1e-12:.17e}\t0.9\t0.1\t0.0\t1e-19\t7.5e-19\t-1e-19\t7.5e-19\n")
            res_a = runner.load_aligned_parity_series(name="fem_a", zarr_dir=z_txt)
            self.assertTrue(res_a["t0_available"])
            self.assertEqual(res_a["source"], "parity_table.txt")
            self.assertEqual(len(res_a["aligned_rows"]), 101)
            self.assertAlmostEqual(res_a["initial_E_demag_J"], 7.5e-19)
            self.assertNotIn("synthesized_t0", res_a["aligned_rows"][0])

            # Case B: scalars.csv starting at step=1, t=0.1ps ONLY -> t0_available=False, initial_E_demag_J=None.
            z_not0 = Path(td) / "z_not0"
            (z_not0 / "artifacts").mkdir(parents=True)
            with (z_not0 / "artifacts" / "scalars.csv").open("w", newline="", encoding="utf-8") as h:
                w = csv.writer(h)
                w.writerow(["step", "time", "solver_dt", "mx", "my", "mz", "E_ex", "E_demag", "E_ext", "E_total"])
                w.writerow([1, 1e-13, 1e-13, 1.0, 1e-4, 0.0, 1e-24, 9.123e-19, -1e-22, 9.122e-19])
                for ps in range(1, 101):
                    w.writerow([ps * 10, ps * 1e-12, 1e-13, 0.9, 0.1, 0.0, 1e-19, 9.0e-19, -1e-19, 9.0e-19])
            res_b = runner.load_aligned_parity_series(name="fem_b", zarr_dir=z_not0)
            self.assertFalse(res_b["t0_available"])
            self.assertIsNone(res_b["initial_E_demag_J"])
            self.assertEqual(len(res_b["aligned_rows"]), 100)
            self.assertAlmostEqual(res_b["aligned_rows"][0]["time"], 1e-12)
            self.assertAlmostEqual(res_b["earliest_measured_sample"]["time_s"], 1e-13)

            # Case C: StageAutosave Zarr v2 parity_table.zarr yields genuine t=0 (101 rows).
            import struct
            z_zarr = Path(td) / "z_zarr"
            tbl_dir = z_zarr / "artifacts" / "parity_table.zarr" / "stages" / "stage_0000_run-1" / "table"
            tbl_dir.mkdir(parents=True)
            (tbl_dir / ".zarray").write_text(
                json.dumps({
                    "chunks": [101, 9],
                    "compressor": None,
                    "dimension_separator": ".",
                    "dtype": "<f8",
                    "fill_value": None,
                    "filters": None,
                    "order": "C",
                    "shape": [101, 9],
                    "zarr_format": 2,
                }),
                encoding="utf-8",
            )
            (tbl_dir / ".zattrs").write_text(
                json.dumps({"quantities": ["step", "t", "mx", "my", "mz", "e_ex", "e_demag", "e_ext", "e_total"]}),
                encoding="utf-8",
            )
            buf = bytearray()
            for ps in range(101):
                buf.extend(struct.pack("<9d", float(ps * 10), ps * 1e-12, 1.0 if ps == 0 else 0.9, 0.0 if ps == 0 else 0.1, 0.0, 0.0 if ps == 0 else 1e-19, 8.645e-19, 0.0 if ps == 0 else -1e-19, 8.645e-19))
            (tbl_dir / "0.0").write_bytes(bytes(buf))
            res_c = runner.load_aligned_parity_series(name="fem_c", zarr_dir=z_zarr)
            self.assertTrue(res_c["t0_available"])
            self.assertEqual(res_c["source"], "parity_table.zarr")
            self.assertEqual(len(res_c["aligned_rows"]), 101)
            self.assertAlmostEqual(res_c["initial_E_demag_J"], 8.645e-19)
            self.assertNotIn("synthesized_t0", res_c["aligned_rows"][0])

    def test_plot_benchmarks_spline_and_table_parser_stdlib_only(self) -> None:
        plotter = _load_module("plot_benchmarks_test", BENCH_DIR / "plot_benchmarks.py")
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

    def test_plot_benchmarks_dynamic_annotations_zero_stale_literals(self) -> None:
        plotter = _load_module("plot_benchmarks_test", BENCH_DIR / "plot_benchmarks.py")
        stale_tokens = (
            "5395c612",
            "667.9",
            "594.0",
            "115.4",
            "10.84",
            "2,530",
            "4,687",
            "0.865",
            "−21.8%",
            "-21.8%",
            "3.1, 44.1",
            "matching bench.mx3",
        )

        with tempfile.TemporaryDirectory() as td:
            root = Path(td)
            mx_table = root / "table.txt"
            lines = ["# t (s)\tmx ()\tmy ()\tmz ()\tE_exch (J)\tE_demag (J)\tE_Zeeman (J)\tE_total (J)"]
            for ps in range(101):
                t_val = 17.1e-12 if ps == 17 else (63.1e-12 if ps == 63 else ps * 1e-12)
                lines.append(
                    f"{t_val:.12e}\t{1.0 - 0.004 * ps:.6f}\t{0.006 * ps:.6f}\t{-0.001 * ps:.6f}\t2e-19\t1.1e-18\t-3e-19\t1.0e-18"
                )
            mx_table.write_text("\n".join(lines) + "\n", encoding="utf-8")

            mx_json = root / "mumax3.json"
            mx_json.write_text(
                json.dumps({
                    "gpu": "NVIDIA RTX 4090 Test (cc=8.9)",
                    "fixdt_34fs": [
                        {"n": 256, "n_cells": 65536, "ms_per_step": 1.0, "m_cells_evals_per_s": 131.072, "wall_s": 0.1, "steps": 100, "rhs_evals": 200},
                        {"n": 1024, "n_cells": 1048576, "ms_per_step": 4.718592, "m_cells_evals_per_s": 444.444, "wall_s": 0.47, "steps": 100, "rhs_evals": 200},
                        {"n": 2048, "n_cells": 4194304, "ms_per_step": 10.0, "m_cells_evals_per_s": 838.86, "wall_s": 1.0, "steps": 100, "rhs_evals": 200},
                    ],
                    "adaptive": [
                        {"n": 256, "n_cells": 65536, "ms_per_step": 1.1, "m_cells_evals_per_s": 119.1, "wall_s": 0.11, "steps": 100, "rhs_evals": 200},
                        {"n": 1024, "n_cells": 1048576, "ms_per_step": 5.0, "m_cells_evals_per_s": 419.4, "wall_s": 0.50, "steps": 100, "rhs_evals": 200},
                        {"n": 2048, "n_cells": 4194304, "ms_per_step": 11.0, "m_cells_evals_per_s": 762.6, "wall_s": 1.1, "steps": 100, "rhs_evals": 200},
                    ],
                    "parity_128nm": {"wall_s": 1.23},
                }),
                encoding="utf-8",
            )

            def _make_rows(start_ps: int, final_mx: float, final_etot: float, init_demag: float):
                out = []
                for ps in range(start_ps, 101):
                    out.append({
                        "step": float(ps * 10),
                        "time": ps * 1e-12,
                        "mx": final_mx if ps == 100 else 1.0 - 0.004 * ps,
                        "my": 0.601 if ps == 100 else 0.006 * ps,
                        "mz": -0.088 if ps == 100 else -0.001 * ps,
                        "E_ex": 2.0e-19,
                        "E_demag": init_demag if ps == 0 else 1.0e-18,
                        "E_ext": -3.0e-19,
                        "E_total": final_etot,
                    })
                return out

            fm_json = root / "fullmag.json"
            base_fm = {
                "commit": "deadbeef12345678",
                "cargo_profile": "release-custom",
                "dt_bench_s": 2.5e-14,
                "cpu_container_limit": {"label": "NanoCpus=6 (OMP=8/FULLMAG_CPU_THREADS=8)"},
                "fdm_gpu_fp32": [
                    {"n": 256, "n_cells": 65536, "status": "ok", "ms_per_step": 0.5, "m_cells_evals_per_s": 262.144},
                    {"n": 1024, "n_cells": 1048576, "status": "ok", "ms_per_step": 2.359, "m_cells_evals_per_s": 888.8},
                    {"n": 2048, "n_cells": 4194304, "status": "ok", "ms_per_step": 8.0, "m_cells_evals_per_s": 777.7},
                ],
                "fdm_gpu_fp64": [
                    {"n": 256, "n_cells": 65536, "status": "ok", "ms_per_step": 2.0, "m_cells_evals_per_s": 65.536},
                    {"n": 1024, "n_cells": 1048576, "status": "ok", "ms_per_step": 9.437, "m_cells_evals_per_s": 222.2},
                ],
                "fdm_cpu_fp64": [
                    {"n": 256, "n_cells": 65536, "status": "ok", "ms_per_step": 40.0, "m_cells_evals_per_s": 3.2768, "resolved_cpu_threads": 8},
                ],
                "fem_gpu_fp64": [
                    {"l_nm": 512, "n_mag_nodes": 1234, "n_total_nodes": 3456, "status": "ok", "ms_per_step": 4.21, "m_mag_nodes_evals_per_s": 25.55, "demag_backend": "cuDSS_direct"},
                ],
                "fem_cpu_fp64": [
                    {"l_nm": 512, "n_mag_nodes": 1234, "n_total_nodes": 3456, "status": "ok", "ms_per_step": 42.1, "m_mag_nodes_evals_per_s": 2.555, "evals_per_step": 4, "demag_backend": "GMRES+AMG", "provenance": {"runtime_threading": {"omp_num_threads": 8}}},
                ],
                "parity_128nm": {
                    "parity_fdm_gpu_fp32": {"t0_available": True, "aligned_rows": _make_rows(0, 0.599, 1.12345e-18, 0.999e-18), "final": _make_rows(0, 0.599, 1.12345e-18, 0.999e-18)[-1]},
                    "parity_fdm_gpu_fp64": {"t0_available": True, "aligned_rows": _make_rows(0, 0.599, 1.12345e-18, 0.999e-18), "final": _make_rows(0, 0.599, 1.12345e-18, 0.999e-18)[-1]},
                    "parity_fdm_cpu_fp64": {"t0_available": True, "aligned_rows": _make_rows(0, 0.599, 1.12345e-18, 0.999e-18), "final": _make_rows(0, 0.599, 1.12345e-18, 0.999e-18)[-1]},
                    "parity_fem_gpu_fp64": {"t0_available": True, "fem_nodes": {"n_mag_nodes": 1234, "n_total_nodes": 3456}, "aligned_rows": _make_rows(0, 0.511, 0.858e-18, 0.777e-18), "final": _make_rows(0, 0.511, 0.858e-18, 0.777e-18)[-1]},
                    "parity_fem_cpu_fp64": {"t0_available": True, "fem_nodes": {"n_mag_nodes": 1234, "n_total_nodes": 3456}, "aligned_rows": _make_rows(0, 0.511, 0.858e-18, 0.777e-18), "final": _make_rows(0, 0.511, 0.858e-18, 0.777e-18)[-1]},
                },
            }
            fm_json.write_text(json.dumps(base_fm), encoding="utf-8")

            summary = plotter.build_summary(
                mumax_json=mx_json,
                mumax_table=mx_table,
                fullmag_json=fm_json,
                out_summary_dir=root / "out1",
            )
            s_ann = plotter.build_scaling_annotations(summary)
            p_ann = plotter.build_parity_annotations(summary)
            self.assertIsNone(s_ann["oom_info"])
            blob = json.dumps({"scaling": s_ann, "parity": p_ann}, ensure_ascii=False)
            for req in ("deadbeef", "RTX 4090", "888.8", "222.2", "25.55", "1,234", "3,456", "0.777", "17.1, 63.1 ps", "NanoCpus=6"):
                self.assertIn(req, blob)
            for stale in stale_tokens:
                self.assertNotIn(stale, blob, f"Stale literal survived: {stale}")

            if _HAS_CAIRO:
                plot_dir = root / "plots"
                plotter.plot_scaling(summary, plot_dir)
                plotter.plot_parity(summary, plot_dir)
                for stem in ("benchmark_throughput_scaling", "benchmark_physics_parity"):
                    for ext in (".svg", ".png"):
                        asset = plot_dir / f"{stem}{ext}"
                        self.assertTrue(asset.is_file())
                        self.assertGreater(asset.stat().st_size, 1024)

            # Variant 2: OOM row present + FEM t0_available=False -> no 0.865 fake t=0!
            base_fm["fdm_gpu_fp32"].append({"n": 4096, "n_cells": 16777216, "status": "failed", "reason": "cudaHostAlloc(test): out of memory"})
            base_fm["parity_128nm"]["parity_fem_gpu_fp64"] = {"t0_available": False, "fem_nodes": {"n_mag_nodes": 1234, "n_total_nodes": 3456}, "aligned_rows": _make_rows(1, 0.511, 0.858e-18, 0.777e-18), "final": _make_rows(1, 0.511, 0.858e-18, 0.777e-18)[-1]}
            base_fm["parity_128nm"]["parity_fem_cpu_fp64"] = {"t0_available": False, "fem_nodes": {"n_mag_nodes": 1234, "n_total_nodes": 3456}, "aligned_rows": _make_rows(1, 0.511, 0.858e-18, 0.777e-18), "final": _make_rows(1, 0.511, 0.858e-18, 0.777e-18)[-1]}
            fm_json.write_text(json.dumps(base_fm), encoding="utf-8")
            summary2 = plotter.build_summary(
                mumax_json=mx_json,
                mumax_table=mx_table,
                fullmag_json=fm_json,
                out_summary_dir=root / "out2",
            )
            self.assertIsNone(summary2["parity_128nm"]["solvers"]["parity_fem_gpu_fp64"]["initial_E_demag_aJ"])
            s_ann2 = plotter.build_scaling_annotations(summary2)
            p_ann2 = plotter.build_parity_annotations(summary2)
            self.assertIsNotNone(s_ann2["oom_info"])
            self.assertIn("FEM t=0 unavailable", json.dumps(p_ann2))

    def test_committed_fdm_gpu_abi_results_v2_and_telemetry(self) -> None:
        abi = _load_module("bench_fdm_gpu_abi_test", BENCH_DIR / "bench_fdm_gpu_abi.py")
        runner = _load_module("run_fullmag_suite_test", BENCH_DIR / "run_fullmag_suite.py")
        raw = json.loads((DATA_DIR / "fdm_gpu_abi_results.json").read_text(encoding="utf-8"))
        runner.validate_abi_results(raw)
        for lane in ("fdm_gpu_fp32", "fdm_gpu_fp64"):
            for row in raw[lane]:
                if row.get("status") == "ok":
                    self.assertEqual(row["warmup_steps"], abi.warmup_for_size(row["n"]))

    def test_committed_benchmark_summary_datasets_and_parity_thresholds(self) -> None:
        summary_json_path = DATA_DIR / "benchmark_summary.json"
        summary_csv_path = DATA_DIR / "benchmark_summary.csv"
        self.assertTrue(summary_json_path.is_file())
        self.assertTrue(summary_csv_path.is_file())
        self.assertTrue((DATA_DIR / "mumax3_results.json").is_file())
        self.assertTrue((DATA_DIR / "fdm_gpu_abi_results.json").is_file())

        with summary_csv_path.open(newline="", encoding="utf-8") as handle:
            csv_rows = list(csv.DictReader(handle))

        summary = json.loads(summary_json_path.read_text(encoding="utf-8"))
        self.assertEqual(summary["schema"], "fullmag.mumax3-benchmark-summary.v2")

        sc = summary["scaling"]
        expected_scaling_count = (
            len(sc["mumax3_fixdt_34fs"])
            + len(sc["mumax3_adaptive"])
            + len(sc["fdm_gpu_fp32"])
            + len(sc["fdm_gpu_fp64"])
            + len(sc["fdm_cpu_fp64"])
            + len(sc["fem_gpu_fp64"])
            + len(sc["fem_cpu_fp64"])
        )
        self.assertEqual(len(csv_rows), expected_scaling_count)
        self.assertIn(expected_scaling_count, (43, 44))
        self.assertEqual(len(sc["fdm_gpu_fp32"]), 8)
        self.assertEqual(len(sc["fdm_gpu_fp64"]), 8)

        for lane in ("fdm_cpu_fp64", "fem_gpu_fp64", "fem_cpu_fp64"):
            for item in sc[lane]:
                if item.get("status") == "ok":
                    fb = item.get("fallback_occurred")
                    if fb is None:
                        fb = item.get("provenance", {}).get("fallback_occurred")
                    self.assertFalse(fb, f"Unexpected fallback in {lane}: {item}")

        par = summary["parity_128nm"]
        self.assertEqual(len(par["mumax3"]["rows"]), 101)
        sols = par["solvers"]
        expected_solvers = {
            "parity_fdm_gpu_fp32",
            "parity_fdm_gpu_fp64",
            "parity_fdm_cpu_fp64",
            "parity_fem_gpu_fp64",
            "parity_fem_cpu_fp64",
        }
        self.assertEqual(set(sols), expected_solvers)
        for key, entry in sols.items():
            self.assertTrue(entry["t0_available"], key)
            self.assertIsNotNone(entry["initial_E_demag_aJ"], key)
            self.assertEqual(len(entry["aligned_rows"]), 101, key)
            for row in entry["aligned_rows"]:
                self.assertNotIn("synthesized_t0", row, key)

        self.assertLess(sols["parity_fdm_gpu_fp32"]["max_vec_dm_vs_fdm_gpu_fp64"], 1e-6)
        self.assertLess(sols["parity_fdm_cpu_fp64"]["max_vec_dm_vs_fdm_gpu_fp64"], 1e-12)
        self.assertLess(sols["parity_fem_cpu_fp64"]["max_vec_dm_vs_fem_gpu_fp64"], 1e-9)

        for key in ("parity_fdm_gpu_fp32", "parity_fdm_gpu_fp64", "parity_fdm_cpu_fp64"):
            self.assertLess(sols[key]["max_vec_dm_vs_mumax3"], 2e-3, key)
            self.assertLess(abs(sols[key]["final"]["E_total_rel_delta_vs_mumax3_pct"]), 0.5, key)

    def test_report_links_and_plot_artifacts_resolve(self) -> None:
        self.assertTrue(REPORT_MD.is_file())
        for stem in ("benchmark_throughput_scaling", "benchmark_physics_parity"):
            for ext in (".png", ".svg"):
                p = PLOT_DIR / f"{stem}{ext}"
                self.assertTrue(p.is_file(), f"Missing plot asset: {p}")
                self.assertGreater(p.stat().st_size, 1024, f"Plot asset too small: {p}")

        text = REPORT_MD.read_text(encoding="utf-8")
        targets = re.findall(r"\]\(([^)]+)\)", text)
        self.assertGreaterEqual(len(targets), 8)
        for rel in targets:
            resolved = (REPORT_MD.parent / rel).resolve()
            self.assertTrue(resolved.exists(), f"Broken relative link in report: {rel} -> {resolved}")


if __name__ == "__main__":
    unittest.main()
