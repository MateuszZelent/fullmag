"""Lower the portal's actual catalog variants to solver inputs, including Gmsh assets."""
import json
import os
from pathlib import Path
import runpy
import subprocess
from tempfile import TemporaryDirectory
import unittest
from unittest.mock import patch

import numpy as np

import fullmag as fm
import fullmag.world as world
from fullmag.meshing._gmsh_extraction import certify_extracted_periodic_mesh


ROOT = Path(__file__).resolve().parents[1] / "testlab"
RENDER = """
import {readFileSync} from "node:fs";
import {renderVariantPlan} from "./portal/orchestration/src/study-codegen.ts";
const plan = renderVariantPlan(JSON.parse(readFileSync(0, "utf8")));
console.log(JSON.stringify(plan.jobs));
"""


def _render(scenario, param, unit, points):
    catalog = json.loads((ROOT / "catalog/repo-suites.json").read_text())
    entry = next(s for s in catalog["scenarios"] if s["scenario_id"] == scenario)
    script = ROOT / "adapters/fullmag-scenarios" / scenario / "scenario.py"
    request = {
        "study_py": script.read_text(), "variants": entry["default_variants"],
        "sweep_param_name": param, "sweep_param_unit": unit,
        "sweep_points": [{"label": str(n), "value": n} for n in points],
        "include_mumax3_oracle": False,
    }
    return json.loads(subprocess.check_output(
        ["node", "--input-type=module", "-e", RENDER], cwd=ROOT, input=json.dumps(request), text=True,
    ))


def _capture(job, root):
    path = root / job["script_filename"]
    path.parent.mkdir(parents=True, exist_ok=True)
    path.write_text(job["effective_script"])
    world.begin_script_capture(path.parent)
    try:
        scope = runpy.run_path(str(path), run_name="__main__")
        stages = world.capture_declared_stages()
    finally:
        world.finish_script_capture()
    return scope, [fm.Simulation(stage.problem).to_ir() for stage in stages]


class StudyVariantTests(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        cls.rod = _render("regional-exchange-spatial-convergence", "nx", "cells", [8, 16, 32])
        cls.film = _render("anisenergy-parity-convergence", "dt", "fs", [20])

    def setUp(self):
        scratch = TemporaryDirectory()
        self.addCleanup(scratch.cleanup)
        self.root = Path(scratch.name)
        cache = patch.dict(os.environ, FULLMAG_FEM_MESH_CACHE_DIR=str(self.root / "meshes"),
                           TESTLAB_OUTPUT_DIR=str(self.root / "outputs"))
        cache.start()
        self.addCleanup(cache.stop)

    def test_regional_fdm_grid_and_initial_samples(self):
        jobs = [job for job in self.rod if job["spec"]["discretization"] == "fdm"]
        # Single precision CUDA is disabled here: Fullmag rejects it with periodic axes.
        self.assertEqual({job["spec"]["variant_id"] for job in jobs}, {"fdm-cpu-fp64", "fdm-gpu-fp64"})
        self.assertEqual(len(jobs), 6)
        for job in jobs:
            with self.subTest(variant=job["label"]):
                scope, (ir,) = _capture(job, self.root)
                nx = job["spec"]["sweep_param_numeric"]
                self.assertEqual(scope["NX"], nx)
                self.assertIsNone(scope["authored_mesh"])
                self.assertEqual(ir["object_regions"][0]["realization_policy"], "inherit")
                self.assertEqual(ir["object_regions"][0]["material_transition"]["kind"], "sharp")
                self.assertEqual(ir["backend_policy"]["discretization_hints"]["fdm"]["cell"],
                                 [64e-9 / nx, 4e-9, 4e-9])
                self.assertEqual(len(ir["magnets"][0]["initial_magnetization"]["values"]), nx)

    def test_regional_initialization_and_execution_share_periodic_mesh(self):
        jobs = [job for job in self.rod if job["spec"]["discretization"] == "fem"]
        self.assertEqual(len(jobs), 6)
        package = ROOT / "adapters/fullmag-scenarios/regional-exchange-spatial-convergence"
        observe = runpy.run_path(str(package / "observables.py"))
        quadrature = observe["_fem_quadrature"]
        for job in jobs:
            with self.subTest(variant=job["label"]):
                scope, (ir,) = _capture(job, self.root)
                nx = job["spec"]["sweep_param_numeric"]
                self.assertEqual(ir["backend_policy"]["discretization_hints"]["fem"]["hmax"], 64e-9 / nx)
                self.assertEqual(ir["pbc"]["axes"], ["open", "periodic", "periodic"])
                self.assertEqual(ir["object_regions"][0]["realization_policy"], "conformal")
                self.assertEqual(ir["object_regions"][0]["material_transition"]["kind"], "sharp")
                asset = ir["geometry_assets"]["fem_domain_mesh_asset"]
                self.assertEqual(asset["region_markers"], [{"geometry_name": "rod_geom", "marker": 1}])
                self.assertEqual(asset["object_region_markers"],
                                 [{"geometry_name": scope["right_half"].region_id, "marker": 2}])
                mesh = asset["mesh"]
                for key in ("nodes", "cells", "element_markers", "periodic_boundary_pairs", "periodic_node_pairs"):
                    self.assertTrue(mesh[key], key)
                    self.assertEqual(mesh[key], scope["authored_mesh"][key], key)
                self.assertEqual({pair["axis_hint"] for pair in mesh["periodic_boundary_pairs"]}, {"y", "z"})
                nodes = np.asarray(mesh["nodes"])
                self.assertEqual(nodes.shape, (4 * (nx + 1), 3))
                self.assertEqual(mesh["element_markers"], [1] * (3 * nx) + [2] * (3 * nx))
                self.assertEqual(mesh["cells"]["types"], ["tet4"] * (6 * nx))
                corners = nodes[np.asarray(mesh["cells"]["nodes"]).reshape(-1, 4)]
                signed_volumes = np.linalg.det(corners[:, 1:] - corners[:, :1]) / 6
                np.testing.assert_allclose(signed_volumes, 64e-9 * (4e-9)**2 / (6 * nx), rtol=1e-12)
                self.assertTrue(np.all(corners[:3 * nx, :, 0] <= 0))
                self.assertTrue(np.all(corners[3 * nx:, :, 0] >= 0))
                self.assertEqual(len(mesh["periodic_node_pairs"]), 4 * (nx + 1))
                certificate = certify_extracted_periodic_mesh(
                    nodes, np.asarray(mesh["facets"]["nodes"]).reshape(-1, 3), mesh["boundary_markers"],
                    mesh["periodic_boundary_pairs"], mesh["periodic_node_pairs"],
                )
                self.assertEqual(certificate["certificate_status"], "accepted")
                self.assertTrue(certificate["corner_edge_cycle_unique"])
                parts = [{"role": "magnetic_object",
                          "element_selector": {"kind": "element_marker_set", "markers": [1, 2]}}]
                _, weights, _ = quadrature(
                    mesh, parts, np.choose(mesh["element_markers"], [0, 800e3, 1200e3]),
                    np.choose(mesh["element_markers"], [0, 26e-12, 13e-12]), scope,
                )
                # The transverse node classes recover the one-dimensional lumped mass.
                section_volume = np.full(nx + 1, 64e-9 * (4e-9)**2 / nx)
                section_volume[[0, -1]] *= 0.5
                np.testing.assert_allclose(weights.reshape(-1, 4).sum(axis=1), section_volume, rtol=1e-12)
                np.testing.assert_allclose(np.ptp(nodes, axis=0), [64e-9, 4e-9, 4e-9], rtol=1e-10)
                angles = scope["A0"] * observe["mode_shape"](nodes[:, 0] + 32e-9, scope)
                expected = np.column_stack((np.cos(angles), np.sin(angles), np.zeros(len(nodes))))
                actual = ir["magnets"][0]["initial_magnetization"]
                self.assertEqual(actual["kind"], "sampled_field")
                np.testing.assert_allclose(actual["values"], expected, atol=1e-14)

    def test_anisenergy_reset_uses_the_same_body_mesh_without_air(self):
        jobs = [job for job in self.film if job["spec"]["discretization"] == "fem"]
        self.assertEqual(len(jobs), 2)
        for job in jobs:
            with self.subTest(variant=job["label"]):
                _, (first, second) = _capture(job, self.root)
                for ir, alpha in ((first, 1.0), (second, 0.0)):
                    self.assertEqual(ir["materials"][0]["damping"], alpha)
                    self.assertEqual([term["kind"] for term in ir["energy_terms"]], ["exchange"])
                    self.assertIsNone(ir["geometry_assets"].get("fem_domain_mesh_asset"))
                a, b = [ir["geometry_assets"]["fem_mesh_assets"][0]["mesh"] for ir in (first, second)]
                self.assertTrue(a["nodes"])
                self.assertEqual(a["nodes"], b["nodes"])
                self.assertEqual(a["cells"], b["cells"])
                self.assertEqual(set(a["facets"]["roles"]), {"exterior"})
                corners = np.asarray(a["nodes"])[np.asarray(a["cells"]["nodes"]).reshape(-1, 4)]
                volumes = np.linalg.det(corners[:, 1:] - corners[:, :1]) / 6
                self.assertTrue(np.all(volumes > 0))
                np.testing.assert_allclose(volumes.sum(), 32e-9 * 20e-9 * 6e-9, rtol=1e-10)


if __name__ == "__main__":
    unittest.main()
