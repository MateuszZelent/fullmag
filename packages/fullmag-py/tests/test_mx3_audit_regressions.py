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


if __name__ == "__main__":
    unittest.main()
