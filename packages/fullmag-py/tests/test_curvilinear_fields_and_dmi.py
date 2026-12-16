"""Curvilinear surface-normal and vector-function authoring + script_builder round-trip.

Contract: docs/physics/1060-curvilinear-geometries-surface-normal-anisotropy-and-dmi.md.
"""

from __future__ import annotations

import math
from pathlib import Path
from tempfile import TemporaryDirectory
import unittest

import fullmag as fm
from fullmag.runtime.script_builder import render_loaded_problem_as_script


def radial_normal(x, y, z):
    r = math.sqrt(x * x + y * y + z * z)
    return (x / r, y / r, z / r)


class CurvilinearAuthoringTests(unittest.TestCase):
    def test_surface_normal_field_validation_and_ir(self):
        outward = fm.fields.surface_normal()
        self.assertEqual(
            outward.to_ir(),
            {
                "kind": "surface_normal",
                "polarity": "outward",
                "source": "auto",
            },
        )
        inward_sdf = fm.fields.surface_normal(
            polarity="inward",
            source="analytic_sdf",
        )
        self.assertEqual(
            inward_sdf.to_ir(),
            {
                "kind": "surface_normal",
                "polarity": "inward",
                "source": "analytic_sdf",
            },
        )
        with self.assertRaises(ValueError):
            fm.fields.surface_normal(polarity="sideways")
        with self.assertRaises(ValueError):
            fm.fields.surface_normal(source="magic")

    def test_vector_function_string_tuple_and_callable_lowering(self):
        tuple_field = fm.fields.vector_function(("x", "y", "z"), frame="object")
        self.assertEqual(
            tuple_field.to_ir(),
            {
                "kind": "vector_function",
                "frame": "object",
                "function": {
                    "expression_version": "field_expr.v1",
                    "outputs": ["x", "y", "z"],
                },
            },
        )
        fn_field = fm.fields.vector_function(radial_normal, frame="world")
        ir = fn_field.to_ir()
        self.assertEqual(ir["kind"], "vector_function")
        self.assertEqual(ir["frame"], "world")
        self.assertEqual(ir["function"]["expression_version"], "field_expr.v1")
        self.assertEqual(ir["function"]["name"], "radial_normal")
        self.assertEqual(len(ir["function"]["outputs"]), 3)

        with self.assertRaises((ValueError, TypeError)):
            fm.fields.vector_function(("x", "y"))

    def test_material_anisu_and_interfacial_dmi_lower_to_problem_ir(self):
        study = fm.study("curvilinear-shell")
        shell = study.geometry(
            fm.Sphere(radius=20e-9) - fm.Sphere(radius=16e-9),
            name="shell",
        )
        shell.material = fm.Material(
            name="Co",
            Ms=1.4e6,
            A=1.5e-11,
            alpha=0.01,
            Ku1=8.0e5,
            Dind=3.0e-3,
            anisU=fm.fields.surface_normal(polarity="outward", source="analytic_sdf"),
        )
        shell.dmi_interface_normal = fm.fields.surface_normal(
            polarity="inward",
            source="mesh_harmonic",
        )
        study.stages.add_relax(stage_id="relax", max_steps=2, dt=1e-15)
        ir = study.to_problem().to_ir()
        dmi_terms = [t for t in ir["energy_terms"] if t["kind"] == "interfacial_dmi"]
        self.assertEqual(len(dmi_terms), 1)
        self.assertNotIn("interface_normal", dmi_terms[0])
        self.assertEqual(
            dmi_terms[0]["interface_normal_field"],
            {
                "kind": "surface_normal",
                "polarity": "inward",
                "source": "mesh_harmonic",
            },
        )
        axis_fields = [
            f
            for f in ir["material_parameter_fields"]
            if f["parameter"] == "anisotropy_axis"
        ]
        self.assertEqual(len(axis_fields), 1)
        self.assertEqual(
            axis_fields[0]["value"],
            {
                "kind": "surface_normal",
                "polarity": "outward",
                "source": "analytic_sdf",
            },
        )

    def test_script_builder_round_trip_surface_normal_and_vector_function(self):
        script = """
import fullmag as fm

study = fm.study("curvilinear-roundtrip")
shell = study.geometry(
    fm.Sphere(radius=20e-9) - fm.Sphere(radius=16e-9),
    name="shell",
)
shell.material = fm.Material(
    name="Co",
    Ms=1.4e6,
    A=1.5e-11,
    alpha=0.01,
    Ku1=8.0e5,
    Dind=3.0e-3,
    anisU=fm.fields.surface_normal(polarity="outward", source="analytic_sdf"),
)
shell.dmi_interface_normal = fm.fields.vector_function(("x", "y", "z"), frame="object")
study.stages.add_relax(stage_id="relax", max_steps=2, dt=1e-15)
"""
        with TemporaryDirectory() as tmp:
            path = Path(tmp) / "problem.py"
            path.write_text(script, encoding="utf-8")
            loaded = fm.load_problem_from_script(path, lightweight_assets=True)
            ir_before = loaded.stages[-1].problem.to_ir()
            rendered = render_loaded_problem_as_script(loaded)
            self.assertIn("fm.fields.surface_normal", rendered)
            self.assertIn("fm.fields.vector_function", rendered)

            out_path = Path(tmp) / "rendered.py"
            out_path.write_text(rendered, encoding="utf-8")
            reloaded = fm.load_problem_from_script(out_path, lightweight_assets=True)
            ir_after = reloaded.stages[-1].problem.to_ir()
        dmi_before = [t for t in ir_before["energy_terms"] if t["kind"] == "interfacial_dmi"][0]
        dmi_after = [t for t in ir_after["energy_terms"] if t["kind"] == "interfacial_dmi"][0]
        self.assertEqual(dmi_before, dmi_after)
        axis_before = [
            f
            for f in ir_before["material_parameter_fields"]
            if f["parameter"] == "anisotropy_axis"
        ][0]["value"]
        axis_after = [
            f
            for f in ir_after["material_parameter_fields"]
            if f["parameter"] == "anisotropy_axis"
        ][0]["value"]
        self.assertEqual(axis_before, axis_after)


if __name__ == "__main__":
    unittest.main()
