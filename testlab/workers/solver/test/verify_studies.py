"""Pass generated Study jobs through the compiled planner and the CPU FDM runner."""
import json
import os
from pathlib import Path
import subprocess
from tempfile import TemporaryDirectory
import unittest
from unittest.mock import patch

from fullmag._core import extract_fem_mesh_ir
from scripts.test_fullmagvalid_study_variants import ROOT, _capture, _render
from testlab.workers.solver.python.fullmagvalid_harness import run_script_under_supervisor


ROD = "regional-exchange-spatial-convergence"
FILM = "anisenergy-parity-convergence"
CHECK_RATIO = """
import {readFileSync} from "node:fs";
import {verifyEnergyRatio} from "./portal/verification/src/anisenergy.ts";
const evidence = JSON.parse(readFileSync(0, "utf8"));
console.log(JSON.stringify(verifyEnergyRatio(evidence)));
"""


class NativeStudyTests(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        import _fullmag_core

        print("Fullmag native module", _fullmag_core.__file__, flush=True)
        cls.rod = _render(ROD, "nx", "cells", [8, 16, 32])
        cls.film = _render(FILM, "dt", "fs", [40])

    def setUp(self):
        tmp = TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        self.root = Path(tmp.name)
        env = patch.dict(os.environ, FULLMAG_FEM_MESH_CACHE_DIR=str(self.root / "meshes"),
                         TESTLAB_OUTPUT_DIR=str(self.root / "outputs"))
        env.start()
        self.addCleanup(env.stop)

    def _cpu(self, jobs, backend, count):
        selected = [j for j in jobs if j["spec"]["device"] == "cpu"
                    and j["spec"]["discretization"] == backend]
        self.assertEqual(len(selected), count)
        return selected

    def test_planner_preserves_the_periodic_rod_and_film_reset(self):
        for job in self._cpu(self.rod, "fem", 3):
            with self.subTest(variant=job["label"]):
                scope, (ir,) = _capture(job, self.root)
                mesh = extract_fem_mesh_ir(ir)
                self.assertIsNotNone(mesh)
                for key in ("cells", "element_markers", "periodic_boundary_pairs", "periodic_node_pairs"):
                    self.assertEqual(mesh[key], scope["authored_mesh"][key], key)
        for job in self._cpu(self.film, "fem", 1):
            with self.subTest(variant=job["label"]):
                _, stages = _capture(job, self.root)
                first, second = [extract_fem_mesh_ir(ir) for ir in stages]
                self.assertIsNotNone(first)
                self.assertEqual(first["cells"], second["cells"])
                self.assertEqual(first["nodes"], second["nodes"])

    def _solve(self, scenario, job):
        spec = job["spec"]
        path = self.root / job["script_filename"]
        path.parent.mkdir(parents=True, exist_ok=True)
        path.write_text(job["effective_script"])
        output = self.root / ("output-" + str(spec["sweep_param_numeric"]))
        output.mkdir()
        env = {
            "TESTLAB_PACKAGE_DIR": str(ROOT / "adapters/fullmag-scenarios" / scenario),
            "TESTLAB_OUTPUT_DIR": str(output),
            "FULLMAGVALID_SOLVER_SPEC_JSON": json.dumps(spec),
            "FULLMAGVALID_ENERGY_RATIO": "1" if scenario == FILM else "0",
        }
        with patch.dict(os.environ, env):
            run_script_under_supervisor(path, output)
        execution, values, series = [
            json.loads((output / name).read_text())
            for name in ("fullmag_execution.json", "observables.json", "series.json")
        ]
        self.assertTrue(execution["run_id"])
        self.assertEqual(execution["resolved_lane"], "fdm_cpu")
        self.assertEqual(execution["resolved_solver_spec"]["precision"], "double")
        failed = [check for check in execution["fidelity_checks"] if not check["passed"]]
        self.assertEqual(execution["fidelity_status"], "verified", failed)
        return execution, values, series

    def test_regional_native_exchange_fields(self):
        for job in self._cpu(self.rod, "fdm", 3):
            with self.subTest(variant=job["label"]):
                _, values, series = self._solve(ROD, job)
                self.assertEqual(values["nx"], job["spec"]["sweep_param_numeric"])
                self.assertAlmostEqual(series["x"][-1], 1e-12, delta=1e-24)
                print("FDM CPU regional", values["nx"],
                      {k: values[k] for k in ("amplitude_relative", "energy_relative", "field_relative_l2")},
                      flush=True)

    def test_anisenergy_native_measurements_pass_the_portal_gate(self):
        job, = self._cpu(self.film, "fdm", 1)
        execution, values, series = self._solve(FILM, job)
        evidence = {
            "target": execution["run_id"], "resolved": execution["resolved_solver_spec"],
            "requestedIntegrator": "rk4", "requestedStepSeconds": 40e-15,
            "checks": execution["fidelity_checks"], "observables": values, "series": series,
        }
        proof = json.loads(subprocess.check_output(
            ["node", "--input-type=module", "-e", CHECK_RATIO], cwd=ROOT, text=True,
            input=json.dumps(evidence, allow_nan=False),
        ))
        self.assertTrue(proof["passed"], proof)
        ratio = values["energy_ratio_R"]
        print("FDM CPU anisenergy at 40 fs, R =", ratio, flush=True)
        self.assertGreaterEqual(ratio, 0)
        self.assertLessEqual(ratio, 1e-6)
