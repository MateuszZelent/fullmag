"""Verify the FullMagValid anisenergy inputs through the public DSL and ProblemIR."""
import json
import math
from pathlib import Path
import runpy
import unittest

import fullmag as fm
import fullmag.world as world


ROOT = Path(__file__).resolve().parents[1] / "testlab"
SCENARIO = ROOT / "adapters/fullmag-scenarios/anisenergy-parity-convergence"


class AnisenergyScenarioTests(unittest.TestCase):
    def test_both_stages_materialize_the_reference_model_and_explicit_reset(self):
        world.begin_script_capture(SCENARIO)
        try:
            study = runpy.run_path(str(SCENARIO / "scenario.py"))["study"]
            stages = world.capture_declared_stages()
            self.assertEqual(len(stages), 2)
            self.assertEqual(len(stages[1].magnetization_assignments), 1)
            reset = stages[1].magnetization_assignments[0]
            self.assertEqual(reset.object_id, "film")
            for index, damping in enumerate((1.0, 0.0)):
                self.assertEqual(stages[index].default_until_seconds, 1e-9)
                ir = study.to_ir(stage_index=index, include_geometry_assets=False)
                self.assertEqual(ir["geometry"]["entries"][0]["size"], [32e-9, 20e-9, 6e-9])
                self.assertEqual(ir["backend_policy"]["discretization_hints"]["fdm"]["cell"], [1e-9, 2e-9, 3e-9])
                material, = ir["materials"]
                self.assertEqual(material["saturation_magnetisation"], 1e6)
                self.assertEqual(material["exchange_stiffness"], 1e-11)
                self.assertEqual(material["uniaxial_anisotropy"], 1e6)
                self.assertEqual(material["anisotropy_axis"], [0., 0., 1.])
                self.assertEqual(material["damping"], damping)
                # Check the solver input as well as the editable direction in the authoring IR.
                runtime = fm.Simulation(stages[index].problem).to_ir()
                for source in (ir, runtime):
                    dynamics = source["study"]["dynamics"]
                    self.assertEqual(dynamics["kind"], "llg")
                    self.assertEqual(dynamics["gyromagnetic_ratio"], 1.7595e11 * 4e-7 * math.pi)
                m0 = runtime["magnets"][0]["initial_magnetization"]
                self.assertEqual(m0["kind"], "uniform")
                self.assertAlmostEqual(math.hypot(*m0["value"]), 1., places=14)
                self.assertEqual(ir["magnets"][0]["initial_magnetization"]["preset_params"]["direction"], [1., 0., 0.1])
                self.assertAlmostEqual(m0["value"][0], 1. / math.sqrt(1.01))
                self.assertEqual(m0["value"][1], 0.)
                self.assertAlmostEqual(m0["value"][2], 0.1 / math.sqrt(1.01))
                self.assertEqual([term["kind"] for term in ir["energy_terms"]], ["exchange"])
                outputs = ir["study"]["sampling"]["outputs"]
                self.assertEqual([out["every_seconds"] for out in outputs if out["name"] == "E_total"], [1e-12])
                table = ir["study"]["sampling"]["table_autosave"]
                self.assertEqual(table["sample_period_s"], 1e-12)
                self.assertEqual(set(table["quantities"]), {
                    "step", "t", "mx", "my", "mz", "e_total", "e_ani", "e_ex", "e_demag", "e_ext",
                })
        finally:
            world.finish_script_capture()

    def test_catalog_and_package_point_to_the_actual_expect_and_both_fem_devices(self):
        catalog = json.loads((ROOT / "catalog/repo-suites.json").read_text())
        entry = next(s for s in catalog["scenarios"] if s["scenario_id"] == SCENARIO.name)
        reference = (SCENARIO / "reference.mx3").read_text().splitlines()
        assertion = next(a for a in entry["assertions"] if a["kind"] == "numeric.close")
        self.assertEqual(assertion["actual"]["field"], "energy_ratio_R")
        self.assertEqual((assertion["expected_value"], assertion["atol"], assertion["rtol"]), (0, 1e-6, 0))
        line = assertion["source_line"]
        self.assertEqual(reference[line - 1], 'expect("energy_ratio_R", abs(dE0/dE1), 0, 1e-6)')
        self.assertIn(f"    source_line: {line}\n", (SCENARIO / "scenario.yaml").read_text())
        fem = [v["spec"] for v in entry["default_variants"] if v["spec"]["discretization"] == "fem"]
        self.assertEqual({(v["device"], v["precision"]) for v in fem}, {("cpu", "double"), ("gpu", "double")})
        self.assertTrue(all(not v.get("fem_airbox") and not v.get("fem_demag") for v in fem))
