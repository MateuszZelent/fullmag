"""Scientific reference tests for the regional exchange TestLab adapter."""
import json
from pathlib import Path
import runpy
from tempfile import TemporaryDirectory
from types import SimpleNamespace
import unittest

import numpy as np


SCENARIO = (Path(__file__).resolve().parents[1] / "testlab/adapters/fullmag-scenarios"
            / "regional-exchange-spatial-convergence/scenario.py")


class RegionalExchangeScenarioTests(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        cls.scenario = runpy.run_path(str(SCENARIO))
        cls.observables = runpy.run_path(str(SCENARIO.with_name('observables.py')))

    def test_public_dsl_keeps_sharp_materials_and_fixed_physical_damping(self):
        ir = self.scenario["study"].to_ir(stage_index=0, include_geometry_assets=False)
        stage = ir["study"]
        self.assertEqual(stage["algorithm"], "llg_overdamped")
        self.assertEqual(stage["dynamics"]["integrator"], "rk4")
        self.assertEqual(stage["dynamics"]["fixed_timestep"], 1e-14)
        self.assertEqual(stage["stop"], {"max_steps": 100, "max_relaxation_time_s": 1e-12})
        self.assertEqual(ir["object_regions"][0]["material_transition"]["kind"], "sharp")
        self.assertIn({"kind": "field", "name": "H_ex", "every_seconds": 1e-12},
                      stage["sampling"]["outputs"])

    def _rod(self):
        s = self.scenario
        length, w = s["L"], s["W"]
        # Unequal longitudinal segments and four nodes at each cross-section.
        nodes = [(x, y, z) for x in (-length/2, -length/8, 0, length/2)
                 for y, z in ((0, 0), (w, 0), (0, w), (w, w))]
        nodes.append((0, 2*w, 2*w))
        tet = [(0, 1, 2, 6), (0, 2, 3, 6), (0, 4, 5, 6),
               (0, 5, 1, 6), (0, 3, 7, 6), (0, 7, 4, 6)]
        tets = []
        for i in range(3):
            a = 4*i
            cube = [a, a+4, a+5, a+1, a+2, a+6, a+7, a+3]
            tets.extend([[cube[j] for j in c] for c in tet])
        tets.append([12, 13, 14, 16])
        markers = [1]*12 + [2]*6 + [0]
        parts = [{"role": "magnetic_object", "element_selector": {"kind": "element_marker_set", "markers": [1, 2]}}]
        ms = np.choose(markers, [0, s["MS1"], s["MS2"]])
        aex = np.choose(markers, [0, s["A1"], s["A2"]])
        return nodes, tets, markers, parts, ms, aex

    def test_tetrahedral_measurement_survives_node_permutation_and_ignores_air(self):
        s = self.scenario
        length, w = s["L"], s["W"]
        nodes, tets, markers, parts, ms, aex = self._rod()

        def quadrature(nodes, tets):
            return self.observables["_fem_quadrature"]({
                "nodes": nodes,
                "cells": {"types": ["tet4"]*len(tets), "offsets": list(range(0, 4*len(tets)+1, 4)),
                          "nodes": np.asarray(tets).ravel().tolist()},
                "element_markers": markers,
            }, parts, ms, aex, s)

        x, weights = quadrature(nodes, tets)
        self.assertEqual(weights[-1], 0)
        np.testing.assert_allclose(weights.sum(), w*w*length, rtol=1e-14, atol=0)
        # Integrate the operator's measured H error on a particular small-volume corner.
        t, k = s["T_END"], s["K"]
        amp = self.observables["exact_amplitude"](t, s)
        phase = amp*np.cos(k*x)
        m = np.column_stack((np.cos(phase), np.sin(phase), np.zeros_like(phase)))
        tangent = np.column_stack((-m[:, 1], m[:, 0], np.zeros_like(phase)))
        exact_h = (2*s["A1"]/(s["MU0"]*s["MS1"])
                   * ((-amp*k*k*np.cos(k*x))[:, None]*tangent
                      - (amp*k*np.sin(k*x))[:, None]**2*m))
        h = exact_h.copy()
        h[1, 2] += 5000
        h[-1, :] = 1e12
        expected = np.sqrt(weights[1]*5000**2/np.sum(weights[:, None]*exact_h**2))
        permutation = np.random.default_rng(42).permutation(len(nodes))
        inverse = np.argsort(permutation)
        xp, wp = quadrature(np.asarray(nodes)[permutation], inverse[np.asarray(tets)])
        np.testing.assert_allclose(wp, weights[permutation], rtol=1e-14, atol=0)
        fitted, h_err, norm_err = self.observables["_field_errors"](xp, wp, m[permutation], h[permutation], t, s)
        self.assertAlmostEqual(fitted, amp, places=14)
        self.assertAlmostEqual(h_err, expected, places=14)
        self.assertLess(norm_err, 1e-14)

    def test_finest_fidelity_gates_apply_exactly_at_nx32(self):
        s = self.scenario
        self.assertEqual(s["NX"], 32)
        failed = dict(energy_relative=0.031, field_relative_l2=0.051, amplitude_relative=0.011)
        at_limit = dict(energy_relative=0.03, field_relative_l2=0.05, amplitude_relative=0.01)
        for coarse in (8, 16):
            self.assertEqual(self.observables["_finest_checks"](coarse, failed), [])
        checks = self.observables["_finest_checks"](32, failed)
        self.assertEqual(len(checks), 3)
        self.assertTrue(all(not c["passed"] and c["severity"] == "error" for c in checks))
        self.assertTrue(all(c["passed"] for c in self.observables["_finest_checks"](32, at_limit)))

    def test_frame_identity_is_bound_to_step_units_source_and_mesh(self):
        s = self.scenario
        layout = {"backend": "fem", "topology_fingerprint": "sha256:accepted"}
        metadata = {"problem_name": "rod", "source_hash": "script", "build_identity": {"commit": "abc"},
                    "execution_provenance": {"execution_engine": "fem_cpu_native"}}
        frame = {"observable": "H_ex", "unit": "A/m", "step": 100, "time": 1e-12,
                 "component_count": 3, "component_order": "xyz", "layout": layout,
                 "provenance": dict(metadata["execution_provenance"], problem_name="rod",
                                    source_hash="script", build_identity=metadata["build_identity"]),
                 "values": [1., 2., 3.]}
        np.testing.assert_equal(self.observables["_vectors"](frame, "H_ex", 100, 1e-12, layout, metadata), [[1., 2., 3.]])
        for change in ({"step": 99}, {"time": 0.9e-12}, {"unit": "T"}, {"observable": "H_eff"},
                       {"layout": dict(layout, topology_fingerprint="other")},
                       {"provenance": dict(frame["provenance"], source_hash="other")}):
            with self.subTest(change=change), self.assertRaises(ValueError):
                self.observables["_vectors"](dict(frame, **change), "H_ex", 100, 1e-12, layout, metadata)

    def test_fem_observable_consumes_mesh_from_executed_script(self):
        s = self.scenario
        nodes, tets, markers, parts, ms, aex = self._rod()
        mesh = {
            "nodes": nodes,
            "cells": {"types": ["tet4"]*len(tets), "offsets": list(range(0, 4*len(tets)+1, 4)),
                      "nodes": np.asarray(tets).ravel().tolist()},
            "element_markers": markers,
            "periodic_boundary_pairs": [{"axis_hint": a, "pair_id": a} for a in ("y", "z")],
            "periodic_node_pairs": [{"pair_id": a} for a in ("y", "z")],
        }
        layout = {"backend": "fem", "topology_fingerprint": "rod",
                  "field_semantics": {"active_node_mask": [True]*(len(nodes)-1) + [False]}}
        plan = dict(mesh=mesh, mesh_parts=parts, ms_element_field=ms.tolist(), a_element_field=aex.tolist())
        x = np.asarray(nodes)[:, 0] + s["L"]/2
        self._check_measurement(dict(s, authored_mesh=mesh), layout, plan, x)

    def test_fdm_observable_evaluates_measured_exchange_field(self):
        s = self.scenario
        n = s["NX"]
        layout = {"backend": "fdm", "origin_m": [-s["L"]/2, -s["W"]/2, -s["W"]/2],
                  "cell_size": [s["DX"], s["W"], s["W"]], "grid_cells": [n, 1, 1], "active_cell_count": n}
        material = {"damping": s["ALPHA"], "ms_field": [s["MS1"]]*(n//2)+[s["MS2"]]*(n//2),
                    "a_field": [s["A1"]]*(n//2)+[s["A2"]]*(n//2)}
        self._check_measurement(s, layout, {"material": material}, (np.arange(n)+0.5)*s["DX"])

    def _check_measurement(self, s, layout, backend_fields, x):
        n = len(x)
        fem = layout["backend"] == "fem"
        provenance = {"problem_name": "regional_exchange_spatial_convergence",
                      "execution_engine": "fem_cpu_native" if fem else "cpu_reference",
                      "source_hash": "accepted-script", "build_identity": {"commit": "abc"}}
        plan = {"kind": layout["backend"], "relaxation": {"algorithm": "llg_overdamped"}, "integrator": "rk4",
                "material": {"damping": s["ALPHA"]}, "gyromagnetic_ratio": s["GAMMA"],
                "enable_exchange": True, "enable_demag": False, **backend_fields}
        metadata = {**provenance, "artifact_layout": layout, "execution_plan": {"backend_plan": plan},
                    "pbc": {"axes": ["open", "periodic", "periodic"]}, "execution_provenance": provenance}
        if fem:
            metadata["mesh"] = {"topology_fingerprint": layout["topology_fingerprint"]}
        def m_values(t):
            theta = self.observables["exact_amplitude"](t, s)*np.cos(s["K"]*x)
            return np.column_stack((np.cos(theta), np.sin(theta), np.zeros(n))).tolist()
        with TemporaryDirectory() as tmp:
            root = Path(tmp)
            (root/"metadata.json").write_text(json.dumps(metadata))
            for name, step, t in (("m_initial", 0, 0.), ("m_final", s["STEPS"], s["T_END"])):
                (root/(name+".json")).write_text(json.dumps({"observable": "m", "unit": "1", "step": step,
                    "time": t, "layout": layout, "provenance": provenance, "values": m_values(t)}))
            directory = root/"fields/H_ex"
            directory.mkdir(parents=True)
            (directory/"step_000100.json").write_text(json.dumps({"observable": "H_ex", "unit": "A/m",
                "step": 100, "time": s["T_END"], "layout": layout, "provenance": provenance,
                "component_count": 3, "component_order": "xyz", "values": [0.]*(3*n)}))
            steps = [SimpleNamespace(step=i, time=i*s["DT"], e_ex=self.observables["exact_energy"](i*s["DT"], s))
                     for i in range(101)]
            stage = {"result": SimpleNamespace(output_dir=tmp), "steps": steps}
            data = self.observables["compute_observables"]([stage], s)
            with self.assertRaisesRegex(ValueError, "provenance"):
                self.observables["compute_observables"]([dict(stage, provenance={"backend": "fdm" if fem else "fem"})], s)
            if fem:
                for bad_mesh in (None, {}, dict(s["authored_mesh"], element_markers=[99])):
                    with self.subTest(mesh=bad_mesh), self.assertRaisesRegex(ValueError, "FEM topology"):
                        self.observables["compute_observables"]([stage], dict(s, authored_mesh=bad_mesh))
            artifacts = root / "artifacts"
            artifacts.mkdir()
            for name in ("metadata.json", "m_initial.json", "m_final.json", "fields"):
                (root / name).rename(artifacts / name)
            with self.assertRaises(FileNotFoundError):
                self.observables["compute_observables"]([stage], s)
            (root / "fullmag-run.json").write_text(json.dumps({"status": "completed"}))
            self.assertEqual(self.observables["compute_observables"]([stage], s), data)
            # Never complete an incomplete flat result with files from another directory.
            (root / "metadata.json").write_text(json.dumps(metadata))
            with self.assertRaises(FileNotFoundError):
                self.observables["compute_observables"]([stage], s)
        self.assertAlmostEqual(data["observables"]["field_relative_l2"], 1.)
        self.assertLess(data["observables"]["amplitude_relative"], 1e-14)
        self.assertLess(data["observables"]["energy_relative"], 1e-14)


if __name__ == "__main__":
    unittest.main()
