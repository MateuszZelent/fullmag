"""Pass generated Study jobs through the compiled planner and strict FDM runners."""
import hashlib
import json
import os
from pathlib import Path
import runpy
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

RENDER_CUBE = """
import {readFileSync} from "node:fs";
import {analyzeMx3Source, bridgeOutputToTranslateResponse, renderVariantPlan, translateMx3WithAstBridge}
  from "./portal/orchestration/src/study-codegen.ts";
const {source, device, precision} = JSON.parse(readFileSync(0, "utf8"));
const translation = bridgeOutputToTranslateResponse(await translateMx3WithAstBridge(source));
if (translation.translator_source !== "fullmag_importer" || translation.fidelity_status !== "verified") {
  throw new Error(JSON.stringify(translation.diagnostics));
}
const spec = {engine:"fullmag", discretization:"fdm", device, precision, execution_mode:"strict"};
const variant_id = device === "cpu" ? "fdm-cpu-fp64" : "fdm-gpu-fp32";
const label = device === "cpu" ? "FDM CPU FP64" : "FDM GPU FP32 (mixed-red.)";
const plan = renderVariantPlan({study_py: translation.study_py, reference_mx3: source,
  variants: [{variant_id, label, enabled: true, spec}], include_mumax3_oracle: false});
if (plan.runnable_simulations !== 1 || plan.jobs.length !== 1 || plan.jobs[0].blocked) {
  throw new Error(JSON.stringify(plan.jobs));
}
console.log(JSON.stringify({...plan.jobs[0],
  bindings:analyzeMx3Source(source).static_demag_bindings}));
"""
CHECK_CUBE = """
import {readFileSync} from "node:fs";
import {verifyStaticDemag} from "./portal/verification/src/static-demag.ts";
console.log(JSON.stringify(verifyStaticDemag(JSON.parse(readFileSync(0, "utf8")))));
"""


def _cube_job(order, device, precision):
    # Keep the source lines of demagcube.mx3 so the generated observation
    # hooks, including their provenance comments, match the imported study.
    source = [
        "/*", "Static demag tensor of a cube.", "Three independent uniform initial states.", "*/", "",
        "N := 2", "c := 1e-9", "", "SetGridSize(N, N, N)", "SetCellSize(c, c, c)", "",
        "Msat = 1 / mu0", "tol := 5e-4", "",
    ]
    for direction in order:
        components = ", ".join(str(int(axis == direction)) for axis in "xyz")
        source.append(f"m = uniform({components})")
        for i, axis in enumerate("xyz"):
            expected = "-1./3." if axis == direction else "0"
            source.append(f'expect("k{direction}{axis}", B_demag.Average()[{i}], {expected}, tol)')
        source.append("")
    request = {"source": "\n".join(source), "device": device, "precision": precision}
    return json.loads(subprocess.check_output(
        ["node", "--input-type=module", "-e", RENDER_CUBE], cwd=ROOT, input=json.dumps(request), text=True,
    ))


class NativeStudyTests(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        import _fullmag_core

        print("Fullmag native module", _fullmag_core.__file__, flush=True)
        cls.rod = _render(ROD, "nx", "cells", [8, 16, 32])
        cls.film = _render(FILM, "dt", "fs", [40, 20, 10])

    def setUp(self):
        tmp = TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        self.root = Path(tmp.name)
        env = patch.dict(os.environ, FULLMAG_FEM_MESH_CACHE_DIR=str(self.root / "meshes"),
                         TESTLAB_OUTPUT_DIR=str(self.root / "outputs"))
        env.start()
        self.addCleanup(env.stop)

    def _rules(self, scenario):
        catalog = json.loads((ROOT / "catalog/repo-suites.json").read_text())
        return next(s for s in catalog["scenarios"] if s["scenario_id"] == scenario)["assertions"]

    def _cpu(self, jobs, backend, count):
        selected = [j for j in jobs if j["spec"]["device"] == "cpu"
                    and j["spec"]["discretization"] == backend]
        self.assertEqual(len(selected), count)
        return selected

    def test_planner_preserves_the_periodic_rod_and_film_reset(self):
        rod_adapter = runpy.run_path(str(ROOT / "adapters/fullmag-scenarios" / ROD / "observables.py"))
        for job in self._cpu(self.rod, "fem", 3):
            with self.subTest(variant=job["label"]):
                scope, (ir,) = _capture(job, self.root)
                mesh = extract_fem_mesh_ir(ir)
                self.assertIsNotNone(mesh)
                rod_adapter["validate_fem_mesh"](mesh, scope["authored_mesh"])
        reference = None
        for job in self._cpu(self.film, "fem", 3):
            with self.subTest(variant=job["label"]):
                _, stages = _capture(job, self.root)
                first, second = [extract_fem_mesh_ir(ir) for ir in stages]
                self.assertIsNotNone(first)
                if reference is None:
                    reference = first
                for mesh in (first, second):
                    self.assertEqual(reference["cells"], mesh["cells"])
                    self.assertEqual(reference["nodes"], mesh["nodes"])

    def _solve(self, scenario, job, *, lane="fdm_cpu", precision="double"):
        spec = job["spec"]
        path = self.root / job["script_filename"]
        path.parent.mkdir(parents=True, exist_ok=True)
        path.write_text(job["effective_script"])
        output = self.root / ("output-" + str(spec.get("sweep_param_numeric", scenario)))
        output.mkdir()
        env = {
            "TESTLAB_PACKAGE_DIR": str(self.root if scenario == "static-demag-cube" else
                                      ROOT / "adapters/fullmag-scenarios" / scenario),
            "TESTLAB_OUTPUT_DIR": str(output),
            "FULLMAG_ARTIFACT_FIELD_STORAGE": "json",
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
        self.assertEqual(execution["resolved_lane"], lane)
        self.assertEqual(execution["resolved_solver_spec"]["precision"], precision)
        failed = [check for check in execution["fidelity_checks"] if not check["passed"]]
        self.assertEqual(execution["fidelity_status"], "verified", failed)
        return execution, values, series

    def test_static_demag_cube(self):
        # CI rotates the probes to catch hard-coded stage indices. Managed
        # checks also replay the original XYZ order on both selected devices.
        selected = os.environ.get("FULLMAG_TEST_STATIC_PROBE_LANE")
        order = "xyz" if selected else "yzx"
        lane = selected or "fdm_cpu"
        device, precision = {"fdm_cpu": ("cpu", "double"), "fdm_gpu": ("gpu", "single")}[lane]
        if selected:
            import _fullmag_core

            self.assertTrue(Path(_fullmag_core.__file__).samefile("/opt/fullmag/package/_fullmag_core.so"))
        job = _cube_job(order, device, precision)
        self.assertEqual(job["effective_script"].count(".add_static_probe("), 3)
        self.assertNotIn(".add_run(", job["effective_script"])
        execution, values, series = self._solve("static-demag-cube", job, lane=lane, precision=precision)
        evidence = {"bindings": job["bindings"], "checks": execution["fidelity_checks"],
                    "target": execution["run_id"], "observables": values, "series": series}
        certificate = json.loads(subprocess.check_output(
            ["node", "--input-type=module", "-e", CHECK_CUBE], cwd=ROOT, input=json.dumps(evidence), text=True,
        ))
        self.assertTrue(certificate["passed"], certificate)
        self.assertEqual(values["stages_executed"], 3)
        boundaries = series["stage_boundaries"]
        self.assertEqual(len(boundaries), 3)
        self.assertEqual(len({s["run_id"] for s in boundaries}), 3)
        for stage, direction in zip(boundaries, order):
            self.assertEqual(stage["start"], stage["end"])
            self.assertEqual(stage["start"]["time"], 0.)
            self.assertEqual(stage["static_field_probe"]["step"], 0)
            self.assertAlmostEqual(stage["static_field_probe"]["magnetic_volume_m3"], 8e-27, delta=1e-38)
            for axis in "xyz":
                self.assertAlmostEqual(stage["start"]["m" + axis], float(direction == axis))
                expected = -1 / 3 if direction == axis else 0
                self.assertAlmostEqual(values["k" + direction + axis], expected, delta=5e-4)
        print("Static FDM demagcube", json.dumps({
            "lane": execution["resolved_lane"], "precision": execution["resolved_solver_spec"]["precision"],
            "script_sha256": hashlib.sha256(job["effective_script"].encode("utf-8")).hexdigest(),
            "field_T": {k: values[k] for k in ("k" + a + b for a in "xyz" for b in "xyz")},
        }), flush=True)

    def test_regional_native_exchange_fields(self):
        results = {}
        for job in self._cpu(self.rod, "fdm", 3):
            with self.subTest(variant=job["label"]):
                _, values, series = self._solve(ROD, job)
                self.assertEqual(values["nx"], job["spec"]["sweep_param_numeric"])
                self.assertAlmostEqual(series["x"][-1], 175e-12, delta=1e-22)
                results[values["nx"]] = values
                print("FDM CPU regional", values["nx"],
                      {k: values[k] for k in ("amplitude_relative", "energy_relative", "field_relative_l2")},
                      flush=True)
        limits = {a["actual"]["field"]: a["atol"] for a in self._rules(ROD) if a["kind"] == "numeric.close"}
        for key in ("energy_relative", "field_relative_l2", "amplitude_relative", "norm_error_over_limit"):
            with self.subTest(limit=key):
                self.assertLessEqual(results[32][key], limits[key])
        # Note 0104 requires second-order convergence in addition to the NX=32 limits.
        self.assertEqual(sorted(results), [8, 16, 32])
        for coarse, fine in ((8, 16), (16, 32)):
            for key, factor in (("energy_relative", 3), ("field_relative_l2", 3), ("amplitude_relative", 3)):
                with self.subTest(metric=key, coarse=coarse, fine=fine):
                    self.assertLessEqual(results[fine][key] * factor, results[coarse][key])

    def test_anisenergy_native_measurements_pass_the_portal_gate(self):
        for job in self._cpu(self.film, "fdm", 3):
            with self.subTest(variant=job["label"]):
                dt_fs = job["spec"]["sweep_param_numeric"]
                execution, values, series = self._solve(FILM, job)
                evidence = {
                    "target": execution["run_id"], "resolved": execution["resolved_solver_spec"],
                    "requestedIntegrator": "rk4", "requestedStepSeconds": dt_fs * 1e-15,
                    "checks": execution["fidelity_checks"], "observables": values, "series": series,
                }
                proof = json.loads(subprocess.check_output(
                    ["node", "--input-type=module", "-e", CHECK_RATIO], cwd=ROOT, text=True,
                    input=json.dumps(evidence, allow_nan=False),
                ))
                self.assertTrue(proof["passed"], proof)
                ratio = values["energy_ratio_R"]
                print(f"FDM CPU anisenergy at {dt_fs} fs, R = {ratio}", flush=True)
                self.assertGreaterEqual(ratio, 0)
                self.assertLessEqual(ratio, 1e-6)
                for rule in self._rules(FILM):
                    if rule["kind"] == "numeric.close":
                        field, expected = rule["actual"]["field"], rule["expected_value"]
                        print(f"FDM CPU anisenergy at {dt_fs} fs, {field} = {values[field]}", flush=True)
                        self.assertLessEqual(abs(values[field] - expected),
                                             rule["atol"] + rule["rtol"] * abs(expected), field)
