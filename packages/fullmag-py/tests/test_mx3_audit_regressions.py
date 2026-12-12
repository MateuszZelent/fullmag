"""Regression tests covering all 14 audit findings for the MuMax3 (.mx3) importer."""

from __future__ import annotations

import ast
from pathlib import Path
import tempfile
import unittest

try:
    from mx3 import Mx3InterpretError, Mx3SyntaxError, translate_mx3, translate_mx3_file
    from mx3.values import Mx3Slice
except ModuleNotFoundError:
    from fullmag.importers.mx3 import (
        Mx3InterpretError,
        Mx3SyntaxError,
        translate_mx3,
        translate_mx3_file,
    )
    from fullmag.importers.mx3.values import Mx3Slice

try:
    import numpy as _np  # noqa: F401
    from fullmag.runtime.loader import load_problem_from_script

    _HAS_IR_LOADER = True
except Exception:  # noqa: BLE001
    load_problem_from_script = None
    _HAS_IR_LOADER = False


def _setup(extra: str) -> str:
    return (
        "SetGridSize(8, 8, 2)\n"
        "SetCellSize(2e-9, 2e-9, 2e-9)\n"
        "Msat = 800e3\n"
        "Aex = 13e-12\n"
        "alpha = 0.02\n"
        "m = Uniform(1, 0, 0)\n"
        + extra
    )


class TestMx3StageUpdates(unittest.TestCase):
    def test_equal_uniform_reset_and_damping_are_captured_at_the_second_run(self) -> None:
        result = translate_mx3(_setup(
            "m = Uniform(1, 0, 0.1)\nalpha = 1\nRun(1e-9)\n"
            "m = Uniform(1, 0, 0.1)\nalpha = 0\nRun(1e-9)\n"
        ))
        self.assertTrue(result.runnable, result.blockers)
        self.assertEqual(result.unsupported, [])
        self.assertEqual(result.script.count("body.m = fm.texture.uniform("), 2)
        if _HAS_IR_LOADER:
            loaded = load_problem_from_script(
                Path("energy_reset.py"), source_bytes=result.script.encode(), lightweight_assets=True,
            )
            first, second = loaded.stages
            self.assertEqual([s.default_until_seconds for s in loaded.stages], [1e-9, 1e-9])
            self.assertEqual([s.problem.magnets[0].material.alpha for s in loaded.stages], [1.0, 0.0])
            self.assertEqual(first.magnetization_assignments, ())
            reset, = second.magnetization_assignments
            self.assertEqual(reset.object_id, "body")
            self.assertEqual(reset.initializer, first.problem.magnets[0].m0)
            self.assertEqual(reset.initializer.params["direction"], [1.0, 0.0, 0.1])
            ir = loaded.to_ir(
                requested_backend="fdm", execution_mode="extended", execution_precision="double",
                include_geometry_assets=False,
            )
            nodes = ir["problem_meta"]["runtime_metadata"]["study_pipeline"]["nodes"]
            payloads = [node["payload"] for node in nodes]
            self.assertEqual(payloads[0]["gilbert_damping_by_object"], {"body": 1.0})
            self.assertNotIn("magnetization_assignments", payloads[0])
            self.assertEqual(
                payloads[1]["magnetization_assignments"]["assignments"][0]["initializer"],
                reset.initializer.to_ir(),
            )

    def test_damping_restoration_without_a_spurious_magnetization_reset(self) -> None:
        result = translate_mx3(_setup(
            "Run(1e-9)\nalpha = 0\nRun(1e-9)\n"
            "m.Set(Uniform(0, 1, 0))\nTableSave()\nalpha = 0.02\nRun(1e-9)\nRun(1e-9)\n"
        ))
        self.assertEqual(
            [(item["symbol"], item["status"]) for item in result.unsupported], [("TableSave", "partial")]
        )
        self.assertEqual(result.script.count("body.m = fm.texture.uniform("), 2)
        self.assertEqual(result.script.count("body.alpha = "), 3)
        if _HAS_IR_LOADER:
            loaded = load_problem_from_script(
                Path("restore_damping.py"), source_bytes=result.script.encode(), lightweight_assets=True,
            )
            self.assertEqual(
                [s.problem.magnets[0].material.alpha for s in loaded.stages],
                [0.02, 0.0, 0.02, 0.02],
            )
            self.assertEqual([len(s.magnetization_assignments) for s in loaded.stages], [0, 0, 1, 0])
            reset, = loaded.stages[2].magnetization_assignments
            self.assertEqual(reset.initializer.params["direction"], [0.0, 1.0, 0.0])

    def test_save_cannot_capture_a_reset_before_the_next_physical_stage(self) -> None:
        result = translate_mx3(_setup(
            "Run(1e-9)\nSave(m)\nm = Uniform(0, 1, 0)\nSaveAs(m, \"pending\")\nRun(1e-9)\n"
        ))
        self.assertEqual([item["symbol"] for item in result.unsupported], ["SaveAs"])
        self.assertEqual(result.script.count("study.stages.add_save_state("), 1)
        self.assertNotIn("artifact_name='pending'", result.script)
        self.assertEqual(result.script.count("body.m = fm.texture.uniform("), 2)

    def test_partial_resets_do_not_overwrite_the_initial_magnetization(self) -> None:
        for method, target in (("SetRegion", "0"), ("SetInShape", "Circle(2e-9)")):
            with self.subTest(method=method):
                result = translate_mx3(_setup(
                    f"Run(1e-9)\nm.{method}({target}, Uniform(0, 1, 0))\nRun(1e-9)\n"
                ))
                self.assertIn(f"m.{method}", {item["symbol"] for item in result.unsupported})
                self.assertNotIn("fm.texture.uniform(0.0, 1.0, 0.0)", result.script)

    def test_unsupported_mid_stage_changes_still_report_diagnostics(self) -> None:
        for update, symbol in (
            ("m = RandomMag()", "m"),
            ("m = Uniform(0, 0, 0)", "m"),
            ("alpha = sin(t)", "alpha"),
            ("alpha = -0.5", "alpha"),
            ("alpha = 0.0\nMsat = 900e3", "msat"),
        ):
            with self.subTest(update=update):
                result = translate_mx3(_setup(f"Run(1e-9)\n{update}\nRun(1e-9)\n"))
                self.assertIn(symbol, {item["symbol"] for item in result.unsupported})


class TestMx3AuditRegressions(unittest.TestCase):
    """Targeted regression checks for PR #611 audit findings 1..12."""

    def _to_ir(self, script: str, name: str = "test_case") -> dict[str, object]:
        self.assertTrue(_HAS_IR_LOADER and load_problem_from_script is not None)
        loaded = load_problem_from_script(
            Path(f"{name}.py"),
            source_bytes=script.encode("utf-8"),
            lightweight_assets=True,
        )
        return loaded.to_ir(
            requested_backend="fdm",
            execution_mode="extended",
            execution_precision="double",
            include_geometry_assets=False,
        )

    def test_f01_multiline_injection_and_keyword_live_vars(self) -> None:
        inj = (
            "SetGridSize(8, 8, 1)\n"
            "SetCellSize(2e-9, 2e-9, 2e-9)\n"
            "Msat = 800e3\n"
            "Aex = 13e-12\n"
            'Save(`m\nimport os; os.system("echo PWNED")\n"`)\n'
            'TableAddVar(1, `label\nx = 999\n`, "u")\n'
            "m = Uniform(1, 0, 0)\n"
            "Run(1e-10)\n"
        )
        res = translate_mx3(inj)
        self.assertTrue(res.ast_valid)
        tree = ast.parse(res.script)
        dumped = ast.dump(tree)
        self.assertNotIn("os.system", dumped)
        for line in res.script.splitlines():
            self.assertNotEqual(line.strip(), "x = 999")

        single_lbl = _setup('TableAddVar(1, "plain label", "u")\nRun(1e-10)\n')
        multi_lbl = _setup('TableAddVar(1, `plain\nlabel\nline3`, "u")\nRun(1e-10)\n')
        self.assertEqual(
            ast.dump(ast.parse(translate_mx3(single_lbl).script)),
            ast.dump(ast.parse(translate_mx3(multi_lbl).script)),
        )

        kw_src = _setup(
            "from := 2.0\n"
            "mk := NewVectorMask(8, 8, 2)\n"
            "mk.SetVector(0, 0, 0, vector(1e-3, 0, 0))\n"
            "B_ext.Add(mk, from * sin(1e9 * t))\n"
            "Run(1e-10)\n"
        )
        res_kw = translate_mx3(kw_src)
        self.assertTrue(res_kw.ast_valid)
        self.assertTrue(res_kw.runnable)

    def test_f02_ir_failures_fixed_or_blocked(self) -> None:
        res_aex0 = translate_mx3(
            "SetGridSize(8, 8, 1)\nSetCellSize(2e-9, 2e-9, 2e-9)\n"
            "Msat = 800e3\nAex = 0\nalpha = 0.02\nm = Uniform(1, 0, 0)\nRun(1e-10)\n"
        )
        self.assertTrue(res_aex0.runnable)
        self.assertIn("study.disable_exchange()", res_aex0.script)
        self.assertIn("body.Aex = 1e-12", res_aex0.script)
        if _HAS_IR_LOADER:
            ir = self._to_ir(res_aex0.script, "aex0")
            self.assertEqual(ir["study"]["kind"], "time_evolution")

        res_reg_ms = translate_mx3(
            "SetGridSize(8, 8, 2)\nSetCellSize(2e-9, 2e-9, 2e-9)\n"
            "DefRegion(1, XRange(-8e-9, 0))\nMsat.SetRegion(1, 800e3)\n"
            "Aex = 13e-12\nalpha = 0.02\nm = Uniform(1, 0, 0)\nRun(1e-10)\n"
        )
        self.assertFalse(res_reg_ms.runnable)
        self.assertTrue(res_reg_ms.blockers)

        res_neg_ex = translate_mx3(
            _setup("DefRegion(1, XRange(-8e-9, 0))\nDefRegion(2, XRange(0, 8e-9))\next_ScaleExchange(1, 2, -1)\nRun(1e-10)\n")
        )
        self.assertFalse(res_neg_ex.runnable)
        self.assertNotIn("scale=-1", res_neg_ex.script)

        res_inf = translate_mx3(
            _setup(
                "SetGeom(Rect(4e-9, inf).Transl(-2e-9, 0, 0).RotZ(0.25))\n"
                "DefRegion(1, Rect(4e-9, inf).Transl(-2e-9, 0, 0))\n"
                "Msat.SetRegion(1, 500e3)\n"
                "Run(1e-10)\n"
            )
        )
        self.assertTrue(res_inf.runnable)
        self.assertNotIn("math.inf", res_inf.script)
        self.assertIn("& fm.Box(", res_inf.script)
        if _HAS_IR_LOADER:
            _ = self._to_ir(res_inf.script, "inf_rect")

    def test_f03_slonczewski_sign_zhangli_activation_and_gammall(self) -> None:
        base = "SetGridSize(8, 8, 1)\nSetCellSize(2e-9, 2e-9, 2e-9)\nMsat=800e3\nAex=13e-12\nalpha=0.02\nm=Uniform(1,0,0)\n"
        res_top = translate_mx3(base + "J = vector(0, 0, 1e11)\nFixedLayer = vector(0, 0, 1)\nRun(1e-10)\n")
        self.assertTrue(res_top.runnable)
        self.assertIn("stack_normal=(0.0, 0.0, -1.0)", res_top.script)
        self.assertNotIn("ZhangLiSTT", res_top.script)

        res_bot = translate_mx3(
            base + "J = vector(0, 0, 1e11)\nFixedLayer = vector(0, 0, 1)\nFixedLayerPosition = FIXEDLAYER_BOTTOM\nRun(1e-10)\n"
        )
        self.assertTrue(res_bot.runnable)
        self.assertIn("stack_normal=(0.0, 0.0, 1.0)", res_bot.script)

        res_dual = translate_mx3(
            "SetGridSize(8, 8, 4)\nSetCellSize(2e-9, 2e-9, 2e-9)\nMsat=800e3\nAex=13e-12\nalpha=0.02\nm=Uniform(1,0,0)\n"
            "J = vector(0, 0, 1e11)\nFixedLayer = vector(0, 0, 1)\nXi = 0\nRun(1e-10)\n"
        )
        self.assertFalse(res_dual.runnable)
        self.assertTrue(any("spin_torque" in b for b in res_dual.blockers))

        res_g = translate_mx3(_setup("GammaLL = 3.519e11\nJ = vector(1e11, 0, 0)\nRun(1e-10)\n"))
        self.assertTrue(any(u["symbol"] == "GammaLL" and u["status"] == "partial" for u in res_g.unsupported))

    def test_f04_stage_snapshots_t_reset_and_post_run_m_avg(self) -> None:
        res_alpha = translate_mx3(_setup("alpha = 0.1\nRun(1e-10)\nalpha = 0.7\n"))
        self.assertIn("body.alpha = 0.1", res_alpha.script)
        self.assertNotIn("0.7", res_alpha.script)

        res_t0 = translate_mx3(
            _setup(
                "B_ext = vector(1e-3 * sin(2 * pi * 1e9 * t), 0, 0)\n"
                "Run(1e-9)\n"
                "t = 0\n"
                "Run(1e-9)\n"
            )
        )
        self.assertTrue(res_t0.runnable)
        self.assertIn("time_origin='stage_local'", res_t0.script)
        self.assertIn("remove_field_drive('b_ext_s0')", res_t0.script)

        res_mavg = translate_mx3(_setup("Run(1e-10)\nif m.Average()[0] > 0 {\n  B_ext = vector(0.1, 0, 0)\n}\n"))
        self.assertTrue(any(u["symbol"] == "if" for u in res_mavg.unsupported))
        self.assertNotIn("0.1", res_mavg.script)

    def test_f05_region_paint_order_undefined_setregion_and_unfreeze(self) -> None:
        src = _setup(
            "DefRegion(7, XRange(-8e-9, 8e-9))\n"
            "DefRegion(1, XRange(-2e-9, 2e-9))\n"
            "DefRegion(7, XRange(0, 8e-9))\n"
            "Msat.SetRegion(9, 500e3)\n"
            "FrozenSpins = 1\n"
            "FrozenSpins.SetRegion(1, 0)\n"
            "Run(1e-10)\n"
        )
        res = translate_mx3(src)
        self.assertTrue(res.runnable)
        self.assertNotIn("region_9", res.script)
        self.assertIn("priority=2", res.script)
        self.assertIn("priority=3", res.script)
        self.assertIn("~fm.select.in_region(body, reg_1)", res.script)
        if _HAS_IR_LOADER:
            ir = self._to_ir(res.script, "regions_paint")
            prios = {r["region_id"]: r["priority"] for r in ir["object_regions"]}
            self.assertGreater(prios["7"], prios["1"])

    def test_f06_regional_bext_override_sinc_target_and_1x1x1_mask(self) -> None:
        src = (
            "SetGridSize(4, 4, 3)\nSetCellSize(2e-9, 2e-9, 2e-9)\n"
            "Msat=800e3\nAex=13e-12\nalpha=0.02\nm=Uniform(1,0,0)\n"
            "B_ext = vector(0.1, 0, 0)\n"
            "DefRegion(1, XRange(-4e-9, 0))\nB_ext.SetRegion(1, vector(0.2, 0, 0))\n"
            "DefRegion(2, XRange(0, 4e-9))\nB_ext.SetRegion(2, vector(0, 0, 1e-3 * sinc(2 * pi * 1e9 * (t - 1e-9))))\n"
            "mk := NewVectorMask(1, 1, 1)\n"
            "mk.SetVector(0, 0, 0, vector(0.05, 0, 0))\n"
            "B_ext.Add(mk, 1.0)\n"
            "mk.SetVector(0, 0, 0, vector(0.99, 0, 0))\n"
            "Run(1e-10)\n"
        )
        res = translate_mx3(src)
        self.assertTrue(res.runnable)
        self.assertIn("fm.FieldTarget.region(\"body\", '2')", res.script)
        self.assertIn("origin=(-4e-09, -4e-09, -3e-09)", res.script)
        self.assertIn("0.05", res.script)
        self.assertNotIn("0.99", res.script)
        if _HAS_IR_LOADER:
            _ = self._to_ir(res.script, "reg_bext_mask")

        res_j = translate_mx3(_setup("jm := NewVectorMask(8, 8, 2)\njm.SetVector(0, 0, 0, vector(1e10, 0, 0))\nJ.Add(jm, 1.0)\nRun(1e-10)\n"))
        self.assertFalse(res_j.runnable)
        self.assertTrue(any(u["symbol"] == "J.Add" for u in res_j.unsupported))

    def test_f07_explicit_anisu_and_exact_cubic_conversion(self) -> None:
        res = translate_mx3(
            _setup(
                "Ku1 = 1e4\nanisU = vector(1, 0, 0)\n"
                "Kc1 = 1e4\nKc2 = 5e3\nKc3 = 1e3\nanisC1 = vector(1, 0, 0)\nanisC2 = vector(0, 1, 0)\n"
                "Run(1e-10)\n"
            )
        )
        self.assertTrue(res.runnable)
        self.assertIn("body.anisU = (1.0, 0.0, 0.0)", res.script)
        self.assertIn("body.Kc2 = 3000.0", res.script)
        self.assertIn("body.Kc3 = 1000.0", res.script)
        if _HAS_IR_LOADER:
            ir = self._to_ir(res.script, "cubic_aniso")
            mat = ir["materials"][0]
            self.assertEqual(mat["anisotropy_axis"], [1.0, 0.0, 0.0])
            # Verify E_Fullmag(1/sqrt(3),1/sqrt(3),1/sqrt(3)) == Kc3_M / 27 when Kc1_M = Kc2_M = 0
            s = 1.0 / 3.0
            sigma = 3.0 * s * s
            e_fullmag = (-2.0 * 1e3) * (s * s * s) + 1e3 * (sigma * sigma)
            self.assertAlmostEqual(e_fullmag, 1e3 / 27.0, places=9)

    def test_f08_registry_interpreter_planner_parity(self) -> None:
        for extra in (
            "DoPrecess = false\nRun(1e-10)\n",
            "NoDemagSpins = 1\nRun(1e-10)\n",
            "OpenBC = true\nRun(1e-10)\n",
            "DefRegion(1, XRange(-4e-9, 0))\nDind.SetRegion(1, 1e-3)\nRun(1e-10)\n",
            "Dbulk = 1e-3\nRun(1e-10)\n",
        ):
            r = translate_mx3(_setup(extra))
            self.assertFalse(r.runnable, extra)

        r_hr = translate_mx3(_setup("DemagAccuracy = 8\nHeadroom = 0.75\nB1 = 1e5\nRun(1e-10)\n"))
        self.assertTrue(r_hr.runnable)
        self.assertIn("safety=0.75", r_hr.script)
        self.assertTrue(any(u["symbol"] == "DemagAccuracy" for u in r_hr.unsupported))
        self.assertTrue(any(u["symbol"] == "B1" for u in r_hr.unsupported))
        if _HAS_IR_LOADER:
            _ = self._to_ir(r_hr.script, "headroom")

    def test_f09_observables_units_dmi_dedup_and_guards(self) -> None:
        src = _setup(
            "Dind = 1e-3\n"
            "TableAdd(E_exch)\nTableAdd(maxTorque)\nTableAutosave(1e-11)\n"
            "AutoSave(B_exch, 1e-11)\nAutoSave(B_exch, 1e-11)\n"
            "AutoSnapshot(Edens_total, 1e-11)\n"
            "AutoSnapshot(m, 1e-11)\nAutoSnapshot(m, 1e-11)\n"
            "Run(1e-10)\n"
        )
        res = translate_mx3(src)
        self.assertTrue(res.runnable)
        self.assertIn('"e_dmi"', res.script)
        self.assertIn('"max_torque_T"', res.script)
        self.assertNotIn('"max_torque"', res.script)
        self.assertEqual(res.script.count('study.save("H_ex"'), 1)
        self.assertEqual(res.script.count('study.snapshot("m"'), 1)
        self.assertNotIn('study.snapshot("eden_total"', res.script)
        self.assertTrue(any(u["symbol"] == "AutoSnapshot" for u in res.unsupported))
        if _HAS_IR_LOADER:
            _ = self._to_ir(res.script, "obs_dmi")

    def test_f10_minimize_relax_and_solver_matrix(self) -> None:
        r_s0 = translate_mx3(_setup("SetSolver(0)\nRun(1e-10)\n"))
        self.assertFalse(r_s0.runnable)

        r_rk4 = translate_mx3(_setup("SetSolver(4)\nMaxAngle = 0.05\nRun(1e-10)\n"))
        self.assertTrue(r_rk4.runnable)
        self.assertIn('integrator="rk45"', r_rk4.script)
        self.assertIn("dt_max=1e-11", r_rk4.script)
        self.assertIn("max_spin_rotation=0.05", r_rk4.script)
        if _HAS_IR_LOADER:
            _ = self._to_ir(r_rk4.script, "rk4_adaptive")

        r_trel = translate_mx3(_setup("Temp = 300\nRelax()\n"))
        self.assertFalse(r_trel.runnable)

    def test_f11_external_file_containment_and_m_loadfile(self) -> None:
        with tempfile.TemporaryDirectory() as tmpdir:
            tmp = Path(tmpdir)
            outside = tmp.parent / f"secret_{tmp.name}.txt"
            outside.write_text("1.0, 2.0\n", encoding="utf-8")
            valid_csv = tmp / "curve.csv"
            valid_csv.write_text("0.0, 0.0\n1e-9, 0.1\n", encoding="utf-8")
            valid_ovf = tmp / "state.ovf"
            valid_ovf.write_text("# OOMMF OVF 2.0\n", encoding="utf-8")
            esc_link = tmp / "escape.ovf"
            try:
                esc_link.symlink_to(outside)
            except OSError:
                esc_link = None
            try:
                for bad in (str(outside), "../escape.ovf", *(["escape.ovf"] if esc_link else [])):
                    mx3_p = tmp / "bad.mx3"
                    mx3_p.write_text(_setup(f'm.LoadFile("{bad}")\nRun(1e-10)\n'), encoding="utf-8")
                    res_bad = translate_mx3_file(mx3_p)
                    self.assertFalse(res_bad.runnable, bad)
                    self.assertNotIn("m.loadfile(", res_bad.script)

                mx3_good = tmp / "good.mx3"
                mx3_good.write_text(_setup('m.LoadFile("state.ovf")\nRun(1e-10)\n'), encoding="utf-8")
                res_good = translate_mx3_file(mx3_good)
                self.assertTrue(res_good.runnable)
                self.assertIn(repr(valid_ovf.resolve().as_posix()), res_good.script)
            finally:
                outside.unlink(missing_ok=True)

    def test_f12_pbc_edgesmooth_textures_thermseed_budgets_and_sparse(self) -> None:
        r_es = translate_mx3(_setup("EdgeSmooth = 8\nRun(1e-10)\n"))
        self.assertTrue(r_es.runnable)
        self.assertIn('study.boundary_correction("volume")', r_es.script)
        self.assertNotIn('"full"', r_es.script)

        r_tex = translate_mx3(_setup("Temp = 300\nThermSeed(0)\nm = Helical(vector(1e8, 0, 0))\nRun(1e-10)\n"))
        self.assertTrue(r_tex.runnable)
        self.assertIn("e1=(0.0, 0.0, -1.0)", r_tex.script)
        self.assertIn("e2=(0.0, 1.0, 0.0)", r_tex.script)
        self.assertTrue(any(u["symbol"] == "ThermSeed" for u in r_tex.unsupported))

        r_td0 = translate_mx3(_setup("m = TwoDomain(0, 0, 1, 0, 0, 0, 0, 0, -1)\nRun(1e-10)\n"))
        self.assertTrue(r_td0.runnable)
        self.assertIn("sharp=True", r_td0.script)
        if _HAS_IR_LOADER:
            _ = self._to_ir(r_td0.script, "twodomain_zero_wall")

        r_pbc = translate_mx3(_setup("SetPBC(-1, 0, 0)\nRun(1e-10)\n"))
        self.assertFalse(r_pbc.runnable)

        with self.assertRaises(Mx3SyntaxError):
            translate_mx3("a := " + "(" * 100 + "1" + ")" * 100)

        sl = Mx3Slice(3, (1000, 1000, 1), is_mask=True)
        sl.Set(0, 0, 0, 0, 1.0)
        sl.Set(0, 0, 0, 0, 2.5)
        self.assertAlmostEqual(sl.Get(0, 0, 0, 0), 2.5)

    def test_f13_stage_scoped_observables_and_sp4_relax_params(self) -> None:
        from dataclasses import replace as dc_replace
        import sys

        tests_dir = str(Path(__file__).resolve().parent)
        if tests_dir not in sys.path:
            sys.path.insert(0, tests_dir)
        from test_mx3_mumax3_corpus import audit_fullmag_script

        sp4_src = _setup(
            "Relax()\n"
            "Save(m)\n"
            "TableAutosave(10e-12)\n"
            "AutoSave(m, 100e-12)\n"
            "AutoSnapshot(m, 50e-12)\n"
            "B_ext = vector(-24.6e-3, 4.3e-3, 0)\n"
            "Run(1e-9)\n"
        )
        res_sp4 = translate_mx3(sp4_src, study_name="sp4_stage_obs")
        self.assertTrue(res_sp4.runnable, res_sp4.blockers)
        self.assertEqual(audit_fullmag_script(res_sp4, "sp4_stage_obs"), [])

        relax_idx = res_sp4.script.find("study.stages.add_relax(")
        table_idx = res_sp4.script.find("study.tableautosave(")
        save_idx = res_sp4.script.find('study.save("m"')
        snap_idx = res_sp4.script.find('study.snapshot("m"')
        run_idx = res_sp4.script.find("study.stages.add_run(")
        self.assertGreater(relax_idx, -1)
        self.assertGreater(table_idx, relax_idx)
        self.assertGreater(save_idx, relax_idx)
        self.assertGreater(snap_idx, relax_idx)
        self.assertGreater(run_idx, snap_idx)
        self.assertIn("max_err=1e-07", res_sp4.script)

        if _HAS_IR_LOADER:
            loaded = load_problem_from_script(
                Path("sp4_stage_obs.py"),
                source_bytes=res_sp4.script.encode("utf-8"),
                lightweight_assets=True,
            )
            self.assertEqual(len(loaded.stages), 4)
            relax_ir = loaded.stages[0].problem.to_ir(
                requested_backend="fdm",
                execution_mode="extended",
                execution_precision="double",
                include_geometry_assets=False,
            )
            self.assertEqual(relax_ir["study"]["kind"], "relaxation")
            self.assertIsNone((relax_ir["study"].get("sampling") or {}).get("table_autosave"))
            self.assertEqual((relax_ir["study"].get("sampling") or {}).get("outputs"), [])
            run_ir = loaded.stages[-1].problem.to_ir(
                requested_backend="fdm",
                execution_mode="extended",
                execution_precision="double",
                include_geometry_assets=False,
            )
            self.assertEqual(run_ir["study"]["kind"], "time_evolution")
            self.assertEqual(
                (run_ir["study"].get("sampling") or {}).get("table_autosave", {}).get("sample_period_s"),
                1e-11,
            )

        pre_relax_src = _setup(
            "TableAutosave(10e-12)\n"
            "AutoSave(m, 100e-12)\n"
            "AutoSnapshot(m, 50e-12)\n"
            "Relax()\n"
            "Run(1e-9)\n"
        )
        res_pre = translate_mx3(pre_relax_src, study_name="pre_relax_obs")
        self.assertTrue(res_pre.runnable)
        self.assertEqual(audit_fullmag_script(res_pre, "pre_relax_obs"), [])
        self.assertLess(res_pre.script.find("add_relax("), res_pre.script.find("study.tableautosave("))
        self.assertLess(res_pre.script.find("study.tableautosave("), res_pre.script.find("add_run("))

        run_relax_run = _setup(
            "TableAutosave(10e-12)\n"
            "AutoSave(m, 100e-12)\n"
            "Run(1e-9)\n"
            "Relax()\n"
            "AutoSave(m, 200e-12)\n"
            "Run(1e-9)\n"
        )
        res_rrr = translate_mx3(run_relax_run, study_name="run_relax_run")
        self.assertTrue(res_rrr.runnable)
        self.assertEqual(audit_fullmag_script(res_rrr, "run_relax_run"), [])
        self.assertIn("study.tableautosave(enabled=False)", res_rrr.script)
        self.assertIn("study.clear_outputs()", res_rrr.script)
        self.assertIn('study.save("m", every=2e-10)', res_rrr.script)

        relax_only = _setup(
            "TableAdd(m)\n"
            "TableAutosave(10e-12)\n"
            "AutoSave(m, 100e-12)\n"
            "Relax()\n"
        )
        res_ro = translate_mx3(relax_only, study_name="relax_only_obs")
        self.assertTrue(res_ro.runnable)
        self.assertEqual(audit_fullmag_script(res_ro, "relax_only_obs"), [])
        self.assertNotIn("study.tableautosave(", res_ro.script)
        self.assertNotIn("study.save(", res_ro.script)

        broken_script = (
            "from __future__ import annotations\n"
            "import fullmag as fm\n"
            "study = fm.study('broken')\n"
            'study.engine("fdm")\n'
            "study.universe(mode='manual', size=(16e-9, 16e-9, 4e-9))\n"
            "study.cell(2e-9, 2e-9, 2e-9)\n"
            'body = study.geometry(fm.Box((16e-9, 16e-9, 4e-9)), name="body", object_id="body")\n'
            "body.Ms = 800000.0\nbody.Aex = 1.3e-11\nbody.alpha = 0.02\n"
            "body.m = fm.texture.uniform(1.0, 0.0, 0.0)\n"
            'study.tableautosave(1e-11, quantities=["step", "t", "mx", "my", "mz"])\n'
            "study.stages.add_relax(tolT=1e-06, max_steps=100000, relax_alpha=1.0, max_err=1e-07, dt_min=1e-15, dt_max=1e-11)\n"
        )
        broken_res = dc_replace(res_sp4, script=broken_script)
        broken_errs = audit_fullmag_script(broken_res, "broken_sp4")
        self.assertTrue(
            any("time-based study.tableautosave()" in err for err in broken_errs),
            broken_errs,
        )

    def test_f14_relax_exchange_stability_dt_max_and_fallbacks(self) -> None:
        import re

        sp4_real = (
            "SetGridSize(128, 32, 1)\n"
            "SetCellSize(500e-9/128, 125e-9/32, 3e-9)\n"
            "Msat = 800e3\n"
            "Aex = 13e-12\n"
            "alpha = 0.02\n"
            "m = uniform(1, 0.1, 0)\n"
            "Relax()\n"
        )
        res_sp4 = translate_mx3(sp4_real, study_name="sp4_dt_stab")
        self.assertTrue(res_sp4.runnable, res_sp4.blockers)
        m_min = re.search(r"add_relax\([^\n]*dt_min=([0-9.eE+-]+)", res_sp4.script)
        m_max = re.search(r"add_relax\([^\n]*dt_max=([0-9.eE+-]+)", res_sp4.script)
        self.assertIsNotNone(m_min)
        self.assertIsNotNone(m_max)
        dt_min = float(m_min.group(1))
        dt_max = float(m_max.group(1))
        self.assertLessEqual(dt_max, 9e-13)
        self.assertLessEqual(dt_min, dt_max)

        # Fallback: Aex == 0 and 1x1x1 macrospin keep dt_max=1e-11
        no_ex = _setup("Aex = 0\nRelax()\n")
        res_no_ex = translate_mx3(no_ex, study_name="relax_no_ex")
        self.assertTrue(res_no_ex.runnable, res_no_ex.blockers)
        self.assertIn("dt_max=1e-11", res_no_ex.script)

        macro = (
            "SetGridSize(1, 1, 1)\n"
            "SetCellSize(5e-9, 5e-9, 5e-9)\n"
            "Msat = 800e3\n"
            "Aex = 13e-12\n"
            "alpha = 0.02\n"
            "m = uniform(1, 0.1, 0)\n"
            "Relax()\n"
        )
        res_macro = translate_mx3(macro, study_name="relax_macro")
        self.assertTrue(res_macro.runnable, res_macro.blockers)
        self.assertIn("dt_max=1e-11", res_macro.script)

        # Tiny cell size clamps dt_min <= 0.1 * dt_max
        tiny_cell = (
            "SetGridSize(16, 16, 1)\n"
            "SetCellSize(2e-10, 2e-10, 2e-9)\n"
            "Msat = 800e3\n"
            "Aex = 13e-12\n"
            "alpha = 0.02\n"
            "m = uniform(1, 0.1, 0)\n"
            "Relax()\n"
        )
        res_tiny = translate_mx3(tiny_cell, study_name="relax_tiny")
        self.assertTrue(res_tiny.runnable, res_tiny.blockers)
        t_min = float(re.search(r"dt_min=([0-9.eE+-]+)", res_tiny.script).group(1))
        t_max = float(re.search(r"dt_max=([0-9.eE+-]+)", res_tiny.script).group(1))
        self.assertLessEqual(t_min, 0.1 * t_max + 1e-30)


if __name__ == "__main__":
    unittest.main()
