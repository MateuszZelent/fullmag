"""Tests for Milestone 3.2a Voronoi granular fields and inline sampled material fields."""

from __future__ import annotations

import math
import tempfile
import unittest
from pathlib import Path

import fullmag as fm
from fullmag.runtime.scene_document import build_scene_document_from_builder
from fullmag.runtime.script_builder import (
    export_builder_draft,
    render_scene_document_as_script,
    rewrite_loaded_problem_script,
)


class VoronoiAndSampledFieldTests(unittest.TestCase):
    def test_voronoi_factory_validation_and_ir(self) -> None:
        vf = fm.fields.voronoi(
            15e-9,
            20261128,
            ms_std=0.04,
            ku1_mean=2.0e3,
            ku1_std=0.8e3,
            axis_distribution="Uniform_In_Plane",
            gb_exchange_scale=0.85,
        )
        self.assertIsInstance(vf, fm.fields.VoronoiParameterField)
        self.assertIsInstance(vf, fm.VoronoiParameterField)
        self.assertEqual(vf.axis_distribution, "uniform_in_plane")
        payload = vf.to_ir("fl_nife")
        self.assertEqual(
            payload,
            {
                "kind": "voronoi_granular",
                "schema_version": "voronoi_granular_field.v1",
                "object_id": "fl_nife",
                "grain_size": 15e-9,
                "seed": 20261128,
                "ms_std": 0.04,
                "ku1_mean": 2000.0,
                "ku1_std": 800.0,
                "axis_distribution": "uniform_in_plane",
                "gb_exchange_scale": 0.85,
            },
        )
        self.assertNotIn("cone_angle_rad", payload)
        self.assertNotIn("cone_axis", payload)

        cone = fm.fields.voronoi(
            12e-9,
            7,
            axis_distribution="cone_around_axis",
            cone_angle_rad=0.25,
            cone_axis=(0.0, 0.0, 5.0),
        )
        cone_ir = cone.to_ir("free")
        self.assertEqual(cone_ir["cone_angle_rad"], 0.25)
        self.assertEqual(cone_ir["cone_axis"], [0.0, 0.0, 1.0])

        with self.assertRaises(ValueError):
            fm.fields.voronoi(0.0, 1)
        with self.assertRaises(ValueError):
            fm.fields.voronoi(10e-9, True)  # type: ignore[arg-type]
        with self.assertRaises(ValueError):
            fm.fields.voronoi(10e-9, -1)
        with self.assertRaises(ValueError):
            fm.fields.voronoi(10e-9, 1 << 64)
        with self.assertRaises(ValueError):
            fm.fields.voronoi(10e-9, 1, ms_std=0.6)
        with self.assertRaises(ValueError):
            fm.fields.voronoi(10e-9, 1, ku1_std=-1.0)
        with self.assertRaises(ValueError):
            fm.fields.voronoi(10e-9, 1, axis_distribution="invalid")
        with self.assertRaises(ValueError):
            fm.fields.voronoi(10e-9, 1, gb_exchange_scale=1.1)
        with self.assertRaises(ValueError):
            fm.fields.voronoi(10e-9, 1, cone_angle_rad=math.pi + 0.1)
        with self.assertRaises(ValueError):
            fm.fields.voronoi(10e-9, 1, cone_axis=(0.0, 0.0, 0.0))

    def test_magnet_handle_material_fields_voronoi_lowering_and_script_roundtrip(self) -> None:
        with tempfile.TemporaryDirectory() as tmpdir:
            root = Path(tmpdir)
            source = root / "voronoi_input.py"
            source.write_text(
                """import fullmag as fm

study = fm.study("voronoi_roundtrip")
study.engine("fdm").device("cpu").mode("strict")
study.cell(5e-9, 5e-9, 4e-9)
fl = study.geometry(fm.Cylinder(radius=50e-9, height=4e-9), "fl_nife")
fl.Ms = 8.0e5
fl.Aex = 1.3e-11
fl.alpha = 0.01
fl.Ku1 = 0.0
fl.m = fm.texture.vortex(circulation=1, core_polarity=1)
fl.material_fields.add(
    fm.fields.voronoi(
        15e-9,
        20261128,
        ms_std=0.04,
        ku1_mean=2.0e3,
        ku1_std=0.8e3,
        axis_distribution="uniform_in_plane",
        gb_exchange_scale=0.85,
    )
)
study.solver(fix_dt=1e-14, integrator="heun")
study.run(1e-13)
""",
                encoding="utf-8",
            )
            loaded = fm.load_problem_from_script(source, lightweight_assets=True)
            ir = loaded.problem.to_ir(include_geometry_assets=False)
            self.assertEqual(ir.get("mtj_schema_version"), "1.0.0")
            self.assertEqual(len(ir["voronoi_fields"]), 1)
            self.assertEqual(ir["voronoi_fields"][0]["object_id"], "fl_nife")
            self.assertEqual(ir["voronoi_fields"][0]["seed"], 20261128)

            scene = build_scene_document_from_builder(export_builder_draft(loaded))
            for path_kind, script_text in (
                ("problem", rewrite_loaded_problem_script(loaded)["rendered_source"]),
                ("scene", render_scene_document_as_script(scene)),
            ):
                with self.subTest(path_kind=path_kind):
                    self.assertIn("material_fields.add(fm.fields.voronoi(", script_text)
                    target = root / f"roundtrip_{path_kind}.py"
                    target.write_text(script_text, encoding="utf-8")
                    reloaded = fm.load_problem_from_script(target, lightweight_assets=True)
                    ir2 = reloaded.problem.to_ir(include_geometry_assets=False)
                    self.assertEqual(ir2["voronoi_fields"], ir["voronoi_fields"])

    def test_sampled_ku1_and_anisotropy_axis_inline_assets(self) -> None:
        with fm.execution_context():
            s = fm.study("sampled_fields")
            s.engine("fdm").device("cpu").mode("strict")
            s.cell(10e-9, 10e-9, 4e-9)
            body = s.geometry(fm.Box(20e-9, 10e-9, 4e-9), "body")
            body.Ms = 8.0e5
            body.Aex = 1.3e-11
            body.alpha = 0.01
            body.Ku1 = 0.0
            body.m = fm.texture.uniform(1.0, 0.0, 0.0)
            body.set_material_field(
                "Ku1",
                fm.fields.sampled(
                    asset_id="ku1_inline_0",
                    component_count=1,
                    location="cell",
                    unit="J/m^3",
                    values=[1000.0, 2000.0],
                ),
            )
            body.set_material_field(
                "AnisotropyAxis",
                fm.fields.sampled(
                    asset_id="axis_inline_0",
                    component_count=3,
                    location="cell",
                    unit="1",
                    values=[1.0, 0.0, 0.0, 0.0, 1.0, 0.0],
                ),
            )
            ir = s.to_ir()
            self.assertEqual(len(ir["material_parameter_fields"]), 2)
            self.assertEqual(len(ir["material_field_assets"]), 2)
            for mpf in ir["material_parameter_fields"]:
                self.assertNotIn("values", mpf["value"])
            assets = {a["asset_id"]: a for a in ir["material_field_assets"]}
            self.assertEqual(assets["ku1_inline_0"]["parameter"], "ku1")
            self.assertEqual(assets["ku1_inline_0"]["values"], [1000.0, 2000.0])
            self.assertEqual(assets["axis_inline_0"]["parameter"], "anisotropy_axis")
            self.assertEqual(assets["axis_inline_0"]["component_count"], 3)

        with self.assertRaises(ValueError):
            with fm.execution_context():
                s_bad = fm.study("bad_sampled_axis")
                bad = s_bad.geometry(fm.Box(10e-9, 10e-9, 4e-9), "bad")
                bad.Ms = 8.0e5
                bad.Aex = 1.3e-11
                bad.set_material_field(
                    "AnisotropyAxis",
                    fm.fields.sampled(
                        asset_id="bad_zero",
                        component_count=3,
                        location="cell",
                        unit="1",
                        values=[0.0, 0.0, 0.0],
                    ),
                )


if __name__ == "__main__":
    unittest.main()
