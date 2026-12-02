"""Unit and integration tests for the MuMax3 (.mx3) interpreter, emitter, CLI, and integration points."""

from __future__ import annotations

import ast
import contextlib
import io
import json
import math
from pathlib import Path
import tempfile
import unittest

try:
    from mx3 import (
        Mx3InterpretError,
        Mx3SyntaxError,
        emit_fullmag_script,
        interpret_mx3,
        parse_mx3,
        translate_mx3,
        translate_mx3_file,
    )
    from mx3 import cli as mx3_cli
    from mx3.values import (
        BinaryTimeExpr,
        CallTimeExpr,
        ConstExpr,
        Mx3Config,
        Mx3Duration,
        Mx3Quantity,
        Mx3Shape,
        Mx3Slice,
        Mx3Time,
        Mx3Vector,
        TimeVarExpr,
        UnaryTimeExpr,
        VarRefExpr,
    )
except ModuleNotFoundError:
    from fullmag.importers.mx3 import (
        Mx3InterpretError,
        Mx3SyntaxError,
        emit_fullmag_script,
        interpret_mx3,
        parse_mx3,
        translate_mx3,
        translate_mx3_file,
    )
    from fullmag.importers.mx3 import cli as mx3_cli
    from fullmag.importers.mx3.values import (
        BinaryTimeExpr,
        CallTimeExpr,
        ConstExpr,
        Mx3Config,
        Mx3Duration,
        Mx3Quantity,
        Mx3Shape,
        Mx3Slice,
        Mx3Time,
        Mx3Vector,
        TimeVarExpr,
        UnaryTimeExpr,
        VarRefExpr,
    )

_PACKAGE_ROOT = Path(__file__).resolve().parents[1]
_WORKTREE_ROOT = Path(__file__).resolve().parents[3]
_MUMAX_ROOT = _WORKTREE_ROOT.parent.parent / "external_solvers" / "3"
if not _MUMAX_ROOT.is_dir():
    _MUMAX_ROOT = _WORKTREE_ROOT / "external_solvers" / "3"


class TestMx3Values(unittest.TestCase):
    """Tests for symbolic TimeExpr and runtime MuMax3 value types."""

    def test_time_expr_fix_eval_and_python_emission(self) -> None:
        expr = BinaryTimeExpr(
            "*",
            VarRefExpr("amp"),
            CallTimeExpr(
                "pow",
                (
                    CallTimeExpr("sin", (BinaryTimeExpr("*", ConstExpr(2.0), TimeVarExpr()),)),
                    ConstExpr(2.0),
                ),
            ),
        )
        self.assertTrue(expr.is_symbolic)
        self.assertTrue(expr.depends_on_t())

        # Resolve non-t variables eagerly on assignment (closure-by-value semantics)
        frozen = expr.fix(lambda name: 3.5 if name == "amp" else None)
        self.assertTrue(frozen.depends_on_t())
        val_t = frozen.eval_at(0.25, lambda _: None)
        self.assertAlmostEqual(val_t, 3.5 * (math.sin(0.5) ** 2), places=12)

        py_expr = frozen.to_python_expr(t_name="t")
        self.assertIn("**", py_expr)
        self.assertNotIn("pow(", py_expr)
        self.assertIsNone(frozen.mask_compatibility_error())

        # sinc is valid in general Python expr via fallback, but flagged for fm.mask/fm.time
        sinc_expr = CallTimeExpr("sinc", (UnaryTimeExpr("-", TimeVarExpr()),))
        err = sinc_expr.mask_compatibility_error()
        self.assertIsNotNone(err)
        self.assertIn("sinc", err.lower())
        sinc_py = sinc_expr.to_python_expr(t_name="t")
        self.assertIn("math.sin", sinc_py)

    def test_vector_algebra_and_symbolic_components(self) -> None:
        v1 = Mx3Vector(1.0, 2.0, 3.0)
        v2 = Mx3Vector(4.0, -1.0, 2.0)
        self.assertEqual(v1[0], 1.0)
        self.assertEqual(v1.X(), 1.0)
        self.assertEqual(v1.Y(), 2.0)
        self.assertEqual(v1.Z(), 3.0)
        self.assertEqual(v1.Add(v2).as_float_tuple(), (5.0, 1.0, 5.0))
        self.assertEqual(v1.Sub(v2).as_float_tuple(), (-3.0, 3.0, 1.0))
        self.assertEqual(v1.Mul(2.0).as_float_tuple(), (2.0, 4.0, 6.0))
        self.assertEqual(v1.Div(2.0).as_float_tuple(), (0.5, 1.0, 1.5))
        self.assertAlmostEqual(v1.Dot(v2), 8.0)
        self.assertEqual(v1.Cross(v2).as_float_tuple(), (7.0, 10.0, -9.0))
        self.assertAlmostEqual(Mx3Vector(3.0, 4.0, 0.0).Len(), 5.0)
        self.assertEqual(v1.MAdd(2.0, v2).as_float_tuple(), (9.0, 0.0, 7.0))

        sym_v = Mx3Vector(TimeVarExpr(), 0.0, 1.0)
        self.assertTrue(sym_v.is_symbolic)
        self.assertTrue(sym_v.Mul(2.0).is_symbolic)

    def test_shapes_and_boolean_containment_with_rotations(self) -> None:
        box = Mx3Shape("Cuboid", (20e-9, 10e-9, 4e-9))
        self.assertTrue(box.contains(9e-9, 4e-9, 1e-9))
        self.assertFalse(box.contains(11e-9, 0.0, 0.0))

        # RotZ(+pi/2) rotates a bar along X (20x4x2) into Y (4x20x2)
        rot_bar = Mx3Shape("Cuboid", (20e-9, 4e-9, 2e-9)).RotZ(math.pi / 2.0)
        self.assertTrue(rot_bar.contains(0.0, 8e-9, 0.0))
        self.assertFalse(rot_bar.contains(8e-9, 0.0, 0.0))

        ring = Mx3Shape("Cylinder", (20e-9, 10e-9)).Sub(Mx3Shape("Cylinder", (8e-9, 10e-9)))
        self.assertFalse(ring.contains(0.0, 0.0, 0.0))
        self.assertTrue(ring.contains(7e-9, 0.0, 0.0))
        self.assertFalse(ring.contains(11e-9, 0.0, 0.0))

        shifted = Mx3Shape("Ellipsoid", (10e-9, 10e-9, 10e-9)).Transl(5e-9, 0.0, 0.0)
        self.assertTrue(shifted.contains(9e-9, 0.0, 0.0))
        self.assertFalse(shifted.contains(-4e-9, 0.0, 0.0))

    def test_config_slice_quantity_and_time(self) -> None:
        cfg = Mx3Config("Uniform", (1.0, 0.0, 0.0)).Add(0.5, Mx3Config("Vortex", (1, 1)))
        self.assertEqual(cfg.kind, "Uniform")
        self.assertEqual(len(cfg.overlays), 1)
        self.assertAlmostEqual(cfg.overlays[0][0], 0.5)

        small = Mx3Slice(ncomp=3, size=(4, 4, 1))
        small.SetVector(1, 2, 0, Mx3Vector(0.1, 0.2, 0.3))
        self.assertEqual(small.Size(), (4, 4, 1))
        self.assertEqual(small.NComp(), 3)
        self.assertEqual(small.Len(), 16)
        self.assertAlmostEqual(small.Get(1, 1, 2, 0), 0.2, places=6)
        self.assertFalse(small.IsNil())

        large = Mx3Slice(ncomp=3, size=(1024, 512, 1))
        large.Set(2, 10, 20, 0, -0.75)
        self.assertAlmostEqual(large.Get(2, 10, 20, 0), -0.75)
        self.assertEqual(large.Get(0, 10, 20, 0), 0.0)

        q = Mx3Quantity("B_demag", ncomp=3, unit="T")
        avg_x = q.Average()[0]
        self.assertTrue(avg_x.is_symbolic)
        self.assertEqual(q.Region(1).Comp(2).NComp(), 1)

        t1 = Mx3Time(10.0)
        t2 = Mx3Time(12.5)
        dur = t2.Sub(t1)
        self.assertIsInstance(dur, Mx3Duration)
        self.assertAlmostEqual(dur.Seconds(), 2.5)
        self.assertAlmostEqual(dur.Milliseconds(), 2500.0)


class TestMx3InterpreterAndEmitter(unittest.TestCase):
    """End-to-end tests for MuMax3 interpretation and canonical Fullmag DSL emission."""

    def test_lexical_scoping_loop_shadows_global_j(self) -> None:
        src = """
        SetGridSize(16, 16, 1)
        SetCellSize(2e-9, 2e-9, 2e-9)
        Msat = 800e3
        Aex = 13e-12
        alpha = 0.02
        J = vector(1e12, 0, 0)
        for j := 0; j < 3; j++ {
            TableAddVar(j, "idx", "")
        }
        m = Uniform(1, 0, 0)
        Run(1e-10)
        """
        res = translate_mx3(src)
        self.assertTrue(res.ast_valid)
        self.assertTrue(res.runnable)
        self.assertIn("ZhangLiSTT", res.script)
        self.assertIn("RegionRef(\"body\")", res.script)

    def test_case_insensitivity_and_order_independent_setup(self) -> None:
        src = """
        msat = 800e3
        aex = 13e-12
        ALPHA = 0.05
        setcellsize(2e-9, 2e-9, 5e-9)
        SetGridSize(32, 16, 1)
        enabledemag = false
        m = uniform(0, 1, 0)
        run(1e-9)
        """
        res = translate_mx3(src)
        self.assertTrue(res.ast_valid)
        self.assertTrue(res.runnable)
        self.assertIn("800000.0", res.script)
        self.assertIn("disable_demag", res.script)
        self.assertIn("study.stages.add_run(1e-09)", res.script)

    def test_closure_by_value_vs_live_add_and_t_reset(self) -> None:
        src = """
        SetGridSize(8, 8, 1)
        SetCellSize(2e-9, 2e-9, 2e-9)
        Msat = 800e3
        Aex = 13e-12
        alpha = 0.02
        m = Uniform(1, 0, 0)

        a := 0.01
        B_ext = vector(a, 0, 0)
        a = 0.05
        Run(1e-10)

        b := 0.02
        mask := NewVectorMask(8, 8, 1)
        mask.SetVector(0, 0, 0, vector(1, 0, 0))
        B_ext.Add(mask, b * sin(1e9 * t))
        B_ext = vector(0.03, 0, 0)
        t = 0
        Run(1e-10)
        """
        state = interpret_mx3(parse_mx3(src))
        # First Run's B_ext captured a == 0.01 via Fix(), not 0.05
        self.assertEqual(len(state.stages), 2)
        stage0_bext = state.stages[0].params_snapshot.get("b_ext")
        self.assertIsNotNone(stage0_bext)
        self.assertAlmostEqual(stage0_bext[0], 0.01)

        res = emit_fullmag_script(state)
        self.assertTrue(res.ast_valid)
        self.assertIn("arbitrary_mask", res.script)
        self.assertIn("fm.time(", res.script)
        self.assertIn("update_field_drive", res.script)

    def test_rule01_gamma_ll_scaling(self) -> None:
        src = """
        SetGridSize(8, 8, 1)
        SetCellSize(2e-9, 2e-9, 2e-9)
        Msat = 800e3
        Aex = 13e-12
        alpha = 0.02
        GammaLL = 1.7608596e11
        m = Uniform(1, 0, 0)
        Run(1e-10)
        """
        res = translate_mx3(src)
        self.assertTrue(res.ast_valid)
        self.assertIn("4e-7 * math.pi", res.script)

    def test_rule02_diameters_to_radii_and_rule03_cone_and_rule04_rot(self) -> None:
        src = """
        SetGridSize(32, 32, 8)
        SetCellSize(2e-9, 2e-9, 2e-9)
        Msat = 800e3
        Aex = 13e-12
        alpha = 0.01
        d := Circle(40e-9)
        c := Cone(40e-9, 12e-9).RotZ(pi / 2)
        e := Ellipsoid(30e-9, 20e-9, 10e-9)
        SetGeom(d.Add(c).Add(e))
        m = Uniform(1, 0, 0)
        Run(1e-10)
        """
        res = translate_mx3(src)
        self.assertTrue(res.ast_valid)
        # Circle(40e-9) -> Cylinder(20e-9, Lz); Ellipsoid -> Ellipsoid(15e-9, 10e-9, 5e-9)
        self.assertIn("fm.Cylinder(2e-08, 1.6e-08)", res.script)
        self.assertIn("fm.Cone(radius_bottom=2e-08, radius_top=0.0, height=1.2e-08)", res.script)
        self.assertIn(".translate((0.0, 0.0, 6e-09))", res.script)
        self.assertIn(".rotate(axis=(0.0, 0.0, 1.0), angle_deg=90.0)", res.script)
        self.assertIn("fm.Ellipsoid(1.5e-08, 1e-08, 5e-09)", res.script)

    def test_rule05_xrange_layer_cell_in_geom_and_region(self) -> None:
        src = """
        SetGridSize(10, 10, 4)
        SetCellSize(2e-9, 2e-9, 2e-9)
        Msat = 800e3
        Aex = 13e-12
        alpha = 0.01
        SetGeom(XRange(-6e-9, 6e-9).Intersect(Layer(1)))
        DefRegion(1, Cell(2, 3, 1))
        Msat.SetRegion(1, 500e3)
        m = Uniform(1, 0, 0)
        Run(1e-10)
        """
        res = translate_mx3(src)
        self.assertTrue(res.ast_valid)
        self.assertIn("fm.Box(", res.script)
        self.assertIn("body.add_region(", res.script)
        self.assertIn('material_transition(kind="sharp")', res.script)

    def test_rule06_explicit_alpha_zero_and_default_random_m(self) -> None:
        src = """
        SetGridSize(8, 8, 1)
        SetCellSize(2e-9, 2e-9, 2e-9)
        Msat = 800e3
        Aex = 13e-12
        Run(1e-10)
        """
        res = translate_mx3(src)
        self.assertTrue(res.ast_valid)
        self.assertIn("body.alpha = 0.0", res.script)
        self.assertIn("fm.texture.random(seed=0)", res.script)

    def test_rule07_textures_twodomain_and_skyrmions(self) -> None:
        src_td = """
        SetGridSize(16, 16, 1)
        SetCellSize(2e-9, 2e-9, 2e-9)
        Msat = 800e3
        Aex = 13e-12
        alpha = 0.01
        m = TwoDomain(1, 0, 0, 0, 1, 0, -1, 0, 0)
        Run(1e-10)
        """
        res_td = translate_mx3(src_td)
        self.assertTrue(res_td.ast_valid)
        # Note TwoDomain(left, wall, right) maps to two_domain(left, right, wall, normal_axis="x")
        self.assertIn(
            'fm.texture.two_domain((1.0, 0.0, 0.0), (-1.0, 0.0, 0.0), (0.0, 1.0, 0.0), normal_axis="x", wall_width=4e-09)',
            res_td.script,
        )

        src_sk = """
        SetGridSize(16, 16, 1)
        SetCellSize(2e-9, 2e-9, 2e-9)
        Msat = 800e3
        Aex = 13e-12
        alpha = 0.01
        m = BlochSkyrmion(1, -1)
        Run(1e-10)
        """
        res_sk = translate_mx3(src_sk)
        self.assertTrue(res_sk.ast_valid)
        self.assertIn("fm.texture.bloch_skyrmion", res_sk.script)

    def test_rule08_and_rule09_and_rule10_and_rule11(self) -> None:
        src_zl = """
        SetGridSize(16, 16, 1)
        SetCellSize(2e-9, 2e-9, 2e-9)
        Msat = 800e3
        Aex = 13e-12
        alpha = 0.02
        Temp = 300
        ThermSeed(7)
        Pol = 0.7
        Xi = 0.1
        J = vector(1e11, 0, 0)
        m = Uniform(1, 0, 0)
        Run(1e-10)
        """
        res_zl = translate_mx3(src_zl)
        self.assertTrue(res_zl.ast_valid)
        self.assertTrue(res_zl.runnable)
        self.assertIn("study.thermal_noise(300.0, seed=7)", res_zl.script)
        self.assertIn("ZhangLiSTT", res_zl.script)

        src_sl = """
        SetGridSize(16, 16, 1)
        SetCellSize(2e-9, 2e-9, 2e-9)
        Msat = 800e3
        Aex = 13e-12
        alpha = 0.02
        Pol = 0.7
        J = vector(0, 0, 1e11)
        FixedLayer = vector(0, 0, 1)
        Lambda = 1.5
        EpsilonPrime = 0.2
        m = Uniform(1, 0, 0)
        Run(1e-10)
        """
        res = translate_mx3(src_sl)
        self.assertTrue(res.ast_valid)
        self.assertTrue(res.runnable)
        self.assertIn("SlonczewskiSTT", res.script)
        self.assertNotIn("ZhangLiSTT", res.script)
        self.assertIn("free_layer_thickness_m=", res.script)
        self.assertIn("stack_normal=(0.0, 0.0, -1.0)", res.script)
        self.assertNotIn("fixed_layer_position", res.script)

        src_rel = """
        SetGridSize(16, 16, 1)
        SetCellSize(2e-9, 2e-9, 2e-9)
        Msat = 800e3
        Aex = 13e-12
        alpha = 0.02
        m = Uniform(1, 0, 0)
        ExpectB("relax_ok", Relax(), true)
        """
        res_rel = translate_mx3(src_rel)
        self.assertTrue(res_rel.ast_valid)
        self.assertTrue(res_rel.runnable)
        self.assertIn("study.stages.add_relax(", res_rel.script)
        self.assertNotIn("solver_tol", res_rel.script)
        self.assertNotIn("dE_tol", res_rel.script)
        self.assertGreater(len(res_rel.harness), 0)

    def test_rule12_13_14_15_16_sinc_field_table_order_and_dmi_aex0(self) -> None:
        src = """
        SetGridSize(16, 16, 1)
        SetCellSize(2e-9, 2e-9, 2e-9)
        Msat = 800e3
        Aex = 0
        alpha = 0.02
        B_ext = vector(0, 0, 1e-3 * sinc(2 * pi * 10e9 * (t - 1e-10)))
        AutoSave(B_demag, 1e-11)
        TableAdd(B_demag)
        TableAdd(m)
        TableAutosave(1e-11)
        m = Uniform(1, 0, 0)
        Run(5e-10)
        """
        res = translate_mx3(src)
        self.assertTrue(res.ast_valid)
        self.assertIn("study.disable_exchange()", res.script)
        self.assertIn("fm.SincPulse", res.script)
        self.assertIn('study.save("H_demag"', res.script)
        self.assertTrue(any(u.get("symbol") == "TableAdd" for u in res.unsupported))
        autosave_idx = res.script.find("study.tableautosave(")
        tableadd_idx = res.script.find("study.tableadd(")
        self.assertGreater(autosave_idx, -1)
        self.assertGreater(tableadd_idx, autosave_idx)

        # Multi-stage static -> SincPulse with compound constant (2 * pi * fcut)
        sinc_stage = """
        fcut := 10e9
        t0 := 20 / fcut
        SetGridSize(16, 16, 1)
        SetCellSize(2.5e-9, 2.5e-9, 10e-9)
        Msat = 800e3
        Aex = 13e-12
        alpha = 0.01
        m = Uniform(1, 0, 0)
        B_ext = vector(0.1, 0, 0)
        Minimize()
        B_ext = vector(0.1, 1e-3 * sinc(2 * pi * fcut * (t - t0)), 0)
        Run(4e-9)
        """
        res_sinc_stage = translate_mx3(sinc_stage)
        self.assertTrue(res_sinc_stage.ast_valid)
        self.assertTrue(res_sinc_stage.runnable)
        self.assertIn("fm.SincPulse", res_sinc_stage.script)
        self.assertIn("add_minimize(", res_sinc_stage.script)

        # Simultaneous non-zero Dind and Dbulk must be caught cleanly (blocker)
        dmi_conflict = """
        SetGridSize(8, 8, 1)
        SetCellSize(2e-9, 2e-9, 2e-9)
        Msat = 800e3
        Aex = 13e-12
        alpha = 0.01
        Dind = 1e-3
        Dbulk = 0.5e-3
        m = Uniform(1, 0, 0)
        Run(1e-10)
        """
        res_dmi = translate_mx3(dmi_conflict)
        self.assertTrue(res_dmi.ast_valid)
        self.assertFalse(res_dmi.runnable)
        self.assertTrue(any("Dind" in b or "Dbulk" in b or "DMI" in b for b in res_dmi.blockers))

    def test_frozenspins_pbc_ovf_geom_and_datafile(self) -> None:
        with tempfile.TemporaryDirectory() as tmpdir:
            tmp = Path(tmpdir)
            ovf = tmp / "geom.ovf"
            ovf.write_text(
                "\n".join(
                    [
                        "# OOMMF OVF 2.0",
                        "# Segment count: 1",
                        "# Begin: Segment",
                        "# Begin: Header",
                        "# xnodes: 12",
                        "# ynodes: 6",
                        "# znodes: 2",
                        "# xstepsize: 2e-09",
                        "# ystepsize: 2e-09",
                        "# zstepsize: 4e-09",
                        "# End: Header",
                        "# Begin: Data Text",
                        "# End: Data Text",
                        "# End: Segment",
                    ]
                ),
                encoding="utf-8",
            )
            csv_file = tmp / "curve.csv"
            csv_file.write_text("0.0, 0.0\n1e-9, 0.05\n", encoding="utf-8")
            mx3_file = tmp / "sample.mx3"
            mx3_file.write_text(
                """
                ext_InitGeomFromOVF("geom.ovf")
                SetPBC(2, 1, 0)
                Msat = 800e3
                Aex = 13e-12
                alpha = 0.02
                DefRegion(1, XRange(-12e-9, -4e-9))
                FrozenSpins.SetRegion(1, 1)
                fn := FunctionFromDatafile("curve.csv", 0, 1, "linear")
                B_ext = vector(fn(t), 0, 0)
                m = Uniform(1, 0, 0)
                Run(1e-9)
                """,
                encoding="utf-8",
            )
            res = translate_mx3_file(mx3_file)
            self.assertTrue(res.ast_valid)
            self.assertIn("study.pbc(", res.script)
            self.assertIn("study.cell(2e-09, 2e-09, 4e-09)", res.script)
            self.assertIn("freeze_spins", res.script)
            self.assertIn("PiecewiseLinear", res.script)
            self.assertFalse(any("remesh" in u.get("symbol", "") or "remesh" in u.get("reason", "").lower() for u in res.unsupported))

    def test_remesh_and_strict_upstream(self) -> None:
        remesh_src = """
        SetGridSize(8, 8, 1)
        SetCellSize(2e-9, 2e-9, 2e-9)
        Msat = 800e3
        Aex = 13e-12
        alpha = 0.01
        m = Uniform(1, 0, 0)
        Run(1e-10)
        SetGridSize(16, 16, 1)
        Run(1e-10)
        """
        res = translate_mx3(remesh_src)
        self.assertTrue(res.ast_valid)
        self.assertTrue(any("remesh" in w.lower() or "grid" in w.lower() for w in res.warnings + res.blockers))

        fork_src = """
        Nx = 16
        Ny = 16
        Nz = 1
        dx = 2e-9
        dy = 2e-9
        dz = 2e-9
        Msat = 800e3
        Aex = 13e-12
        alpha = 0.01
        m = Uniform(1, 0, 0)
        Run(1e-10)
        """
        strict_res = translate_mx3(fork_src, include_fork_symbols=False)
        self.assertGreater(len(strict_res.unknown_symbols), 0)
        compat_res = translate_mx3(fork_src, include_fork_symbols=True)
        self.assertEqual(compat_res.unknown_symbols, [])

    def test_verifier_fixes_region_ms0_empty_geom_unrunnable_bext_gammall_skipped_region(self) -> None:
        # 1. reg_*.material.Ms = 0.0 must be skipped with UnsupportedItem
        ms0_res = translate_mx3(
            """
            SetGridSize(16, 16, 1)
            SetCellSize(2e-9, 2e-9, 2e-9)
            Msat = 480e3
            Aex = 7e-12
            alpha = 0.01
            DefRegion(1, XRange(0, 16e-9))
            Msat.SetRegion(1, 0)
            m = Uniform(1, 0, 0)
            Relax()
            """
        )
        self.assertTrue(ms0_res.ast_valid)
        self.assertNotIn(".material.Ms = 0.0", ms0_res.script)
        self.assertTrue(any(u.get("symbol") == "Msat.SetRegion" for u in ms0_res.unsupported))

        # 2. Zero-dimension CSG operands collapse or raise UnsupportedItem (no <= 0 geom)
        geom_res = translate_mx3(
            """
            SetGridSize(16, 16, 1)
            SetCellSize(2e-9, 2e-9, 2e-9)
            Msat = 800e3
            Aex = 13e-12
            alpha = 0.01
            a := Circle(16e-9)
            b := Cuboid(0, 8e-9, 2e-9)
            SetGeom(a.Add(b))
            m = Uniform(1, 0, 0)
            Run(1e-10)
            """
        )
        self.assertTrue(geom_res.ast_valid)
        self.assertIn("fm.Cylinder(8e-09, 2e-09)", geom_res.script)
        self.assertNotIn("fm.Box((0.0,", geom_res.script)

        # 3. Zero emitted solver stages (e.g. Steps without FixDt) -> runnable=False
        steps_res = translate_mx3(
            """
            SetGridSize(8, 8, 1)
            SetCellSize(2e-9, 2e-9, 2e-9)
            Msat = 800e3
            Aex = 13e-12
            alpha = 0.01
            m = Uniform(1, 0, 0)
            Steps(10)
            """
        )
        self.assertTrue(steps_res.ast_valid)
        self.assertFalse(steps_res.runnable)
        self.assertEqual(steps_res.coverage_summary["stages_count"], 0)
        self.assertTrue(steps_res.blockers)

        # 4. Multi-stage time->static->zero B_ext removes previous drives cleanly
        bext_res = translate_mx3(
            """
            SetGridSize(16, 16, 1)
            SetCellSize(2e-9, 2e-9, 2e-9)
            Msat = 800e3
            Aex = 13e-12
            alpha = 0.02
            m = Uniform(1, 0, 0)
            B_ext = vector(0.01 + 1e-3*sin(2*pi*1e9*t), 0, 0)
            Run(1e-10)
            B_ext = vector(0.05, 0, 0)
            Run(1e-10)
            B_ext = vector(0, 0, 0)
            Run(1e-10)
            """
        )
        self.assertTrue(bext_res.ast_valid)
        self.assertIn("remove_field_drive('b_ext_s0')", bext_res.script)
        self.assertIn("remove_field_drive('b_ext_s1')", bext_res.script)
        self.assertIn("bx=0.05", bext_res.script)

        # 5. Mid-stage GammaLL change uses Stage 0 value + records UnsupportedItem
        g_res = translate_mx3(
            """
            SetGridSize(8, 8, 1)
            SetCellSize(2e-9, 2e-9, 2e-9)
            Msat = 800e3
            Aex = 13e-12
            alpha = 0.01
            GammaLL = 1.7595e11
            m = Uniform(1, 0, 0)
            Run(1e-10)
            GammaLL = 3.519e11
            Run(1e-10)
            """
        )
        self.assertTrue(g_res.ast_valid)
        self.assertIn("gamma=175950000000.0 * 4e-7 * math.pi", g_res.script)
        self.assertTrue(any(u.get("symbol") == "gammall" for u in g_res.unsupported))

        # 6. Region params/texture rejected along with non-whitelist region shape emit UnsupportedItem
        skip_reg = translate_mx3(
            """
            SetGridSize(16, 16, 1)
            SetCellSize(2e-9, 2e-9, 2e-9)
            Msat = 800e3
            Aex = 13e-12
            alpha = 0.01
            DefRegion(1, Circle(10e-9).Scale(1.0, 0.5, 1.0))
            FixedLayer.SetRegion(1, vector(1, 0, 0))
            m.SetRegion(1, Uniform(-1, 0, 0))
            m = Uniform(1, 0, 0)
            Run(1e-10)
            """
        )
        self.assertTrue(skip_reg.ast_valid)
        self.assertTrue(any(u.get("symbol") == "SetRegion" for u in skip_reg.unsupported))
        self.assertTrue(any(u.get("symbol") == "m.SetRegion" for u in skip_reg.unsupported))


class TestMx3CliAndIntegration(unittest.TestCase):
    """Tests for mx3 CLI, helper.py registration, and pyproject script entry point."""

    def test_cli_translate_batch_and_api_coverage(self) -> None:
        with tempfile.TemporaryDirectory() as tmpdir:
            tmp = Path(tmpdir)
            mx3_path = tmp / "sp4_mini.mx3"
            mx3_path.write_text(
                """
                SetGridSize(16, 8, 1)
                SetCellSize(3e-9, 3e-9, 3e-9)
                Msat = 800e3
                Aex = 13e-12
                alpha = 0.02
                m = Uniform(1, 0.25, 0)
                Relax()
                B_ext = vector(-24.6e-3, 4.3e-3, 0)
                Run(1e-9)
                """,
                encoding="utf-8",
            )
            out_py = tmp / "sp4_mini.py"

            buf = io.StringIO()
            with contextlib.redirect_stdout(buf):
                rc = mx3_cli.main(["translate", str(mx3_path), "--output", str(out_py), "--json"])
            self.assertEqual(rc, 0)
            payload = json.loads(buf.getvalue())
            self.assertTrue(payload["ast_valid"])
            self.assertTrue(payload["runnable"])
            ast.parse(out_py.read_text(encoding="utf-8"))

            buf_batch = io.StringIO()
            with contextlib.redirect_stdout(buf_batch):
                rc_b = mx3_cli.main(["batch", str(tmp), "--verify-ast", "--json"])
            self.assertEqual(rc_b, 0)
            batch_payload = json.loads(buf_batch.getvalue())
            self.assertEqual(batch_payload["total"], 1)
            self.assertEqual(batch_payload["ast_valid"], 1)
            self.assertEqual(batch_payload["failed"], 0)

            buf_cov = io.StringIO()
            argv = ["api-coverage", "--json"]
            if _MUMAX_ROOT.is_dir():
                argv.extend(["--mumax-root", str(_MUMAX_ROOT)])
            with contextlib.redirect_stdout(buf_cov):
                rc_c = mx3_cli.main(argv)
            self.assertEqual(rc_c, 0)
            cov_payload = json.loads(buf_cov.getvalue())
            self.assertGreaterEqual(cov_payload["registry_total"], 423)
            if "source_scan" in cov_payload:
                self.assertEqual(cov_payload["source_scan"]["head_missing_from_registry"], [])
                self.assertEqual(cov_payload["source_scan"]["fork_missing_from_registry"], [])

    def test_helper_py_and_pyproject_registration(self) -> None:
        helper_path = _PACKAGE_ROOT / "src" / "fullmag" / "runtime" / "helper.py"
        helper_src = helper_path.read_text(encoding="utf-8")
        tree = ast.parse(helper_src, filename=str(helper_path))
        self.assertIn('"translate-mx3"', helper_src)
        self.assertIn('"--mx3"', helper_src)
        self.assertIn('"--study-name"', helper_src)
        self.assertIn('"--strict-upstream"', helper_src)

        # Ensure lazy import stays inside main() and never at module top level
        top_imports = [
            node
            for node in tree.body
            if isinstance(node, (ast.Import, ast.ImportFrom))
            and "importers.mx3" in ast.dump(node)
        ]
        self.assertEqual(top_imports, [])
        main_fn = next(
            node
            for node in tree.body
            if isinstance(node, ast.FunctionDef) and node.name == "main"
        )
        self.assertIn("translate_mx3_file", ast.dump(main_fn))

        pyproject_path = _PACKAGE_ROOT / "pyproject.toml"
        pyproject_src = pyproject_path.read_text(encoding="utf-8")
        self.assertIn('fullmag-mx3 = "fullmag.importers.mx3.cli:main"', pyproject_src)


if __name__ == "__main__":
    unittest.main()
