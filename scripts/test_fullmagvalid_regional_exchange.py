"""Scientific reference tests for the regional exchange TestLab adapter."""
import io
import json
from pathlib import Path
import pickle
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

    def test_region_problem_reaches_the_solver_process_unchanged(self):
        from testlab.workers.solver.python.fullmagvalid_harness import _ProblemPickler

        problem = self.scenario["study"].to_problem()
        # Regions keep authoring callbacks, which the standard pickler cannot store.
        with self.assertRaises((AttributeError, pickle.PicklingError)):
            pickle.dumps(problem)
        stream = io.BytesIO()
        _ProblemPickler(stream, protocol=pickle.HIGHEST_PROTOCOL).dump(problem)
        self.assertEqual(pickle.loads(stream.getvalue()).to_ir(), problem.to_ir())

    def test_public_dsl_keeps_sharp_materials_and_fixed_physical_damping(self):
        ir = self.scenario["study"].to_ir(stage_index=0, include_geometry_assets=False)
        stage = ir["study"]
        self.assertEqual(stage["algorithm"], "llg_overdamped")
        self.assertEqual(stage["dynamics"]["integrator"], "rk4")
        self.assertEqual(stage["dynamics"]["fixed_timestep"], 25e-15)
        self.assertEqual(stage["stop"], {"max_steps": 7000, "max_relaxation_time_s": self.scenario["T_END"]})
        self.assertEqual(ir["object_regions"][0]["material_transition"]["kind"], "sharp")
        self.assertIn({"kind": "field", "name": "H_ex", "every_seconds": self.scenario["T_END"]},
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

        x, weights, moments = quadrature(nodes, tets)
        self.assertEqual(weights[-1], 0)
        np.testing.assert_allclose(moments.sum(), w*w*length*(s["MS1"] + s["MS2"])/2, rtol=1e-14, atol=0)
        np.testing.assert_allclose(weights.sum(), w*w*length, rtol=1e-14, atol=0)
        # Integrate the operator's measured H error on a particular small-volume corner.
        t = s["T_END"]
        amp = self.observables["exact_amplitude"](t, s)
        phase = amp*self.observables["mode_shape"](x, s)
        m = np.column_stack((np.cos(phase), np.sin(phase), np.zeros_like(phase)))
        tangent = np.column_stack((-m[:, 1], m[:, 0], np.zeros_like(phase)))
        exact_h = (-s["RATE"]*phase*(1 + s["ALPHA"]**2)/(s["ALPHA"]*s["GAMMA"]))[:, None]*tangent
        # A component along m produces no torque and must not enter the torque-field error.
        h = exact_h + 1e4*m
        h[1, 2] += 5000
        h[-1, :] = 1e12
        expected = np.sqrt(weights[1]*5000**2/np.sum(weights[:, None]*exact_h**2))
        permutation = np.random.default_rng(42).permutation(len(nodes))
        inverse = np.argsort(permutation)
        xp, wp, mp = quadrature(np.asarray(nodes)[permutation], inverse[np.asarray(tets)])
        np.testing.assert_allclose(wp, weights[permutation], rtol=1e-14, atol=0)
        fitted, h_err, norm_err = self.observables["_field_errors"](xp, wp, mp, m[permutation], h[permutation], t, s)
        self.assertAlmostEqual(fitted, amp, places=14)
        self.assertAlmostEqual(h_err, expected, places=12)
        self.assertLess(norm_err, 1e-14)

    def test_mode_satisfies_both_interface_conditions_and_loads_the_interface(self):
        s = self.scenario
        half = s["L"] / 2
        left = self.observables["mode_shape"](half * (1 - 1e-12), s)
        self.assertAlmostEqual(float(left), float(self.observables["mode_shape"](half, s)), places=9)
        flux = (s["A1"]*s["K1"]*np.sin(s["K1"]*half), -s["A2"]*s["B2"]*s["K2"]*np.sin(s["K2"]*half))
        self.assertAlmostEqual(flux[0] / flux[1], 1., places=9)
        # The retired cosine mode had zero flux here, which hid any interface error.
        self.assertGreater(abs(flux[0]), 0.5 * s["A1"] * s["K1"])
        for aex, ms, k in ((s["A1"], s["MS1"], s["K1"]), (s["A2"], s["MS2"], s["K2"])):
            rate = 2*s["ALPHA"]*s["GAMMA"]*aex*k**2 / ((1 + s["ALPHA"]**2)*s["MU0"]*ms)
            self.assertAlmostEqual(rate / s["RATE"], 1., places=12)

    def test_energy_is_the_integral_of_the_exchange_density(self):
        s = self.scenario
        x = (np.arange(200000) + .5) * s["L"] / 200000
        slope = np.gradient(s["A0"] * self.observables["mode_shape"](x, s), x)
        numeric = s["W"]**2 * np.mean(np.where(x < s["L"]/2, s["A1"], s["A2"]) * slope**2) * s["L"]
        self.assertAlmostEqual(self.observables["exact_energy"](0., s) / numeric, 1., places=4)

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
            "periodic_boundary_pairs": [
                {"axis_hint": a, "pair_id": a, "tolerance_m": 1e-14, "translation": shift}
                for a, shift in (("y", [0., s["W"], 0.]), ("z", [0., 0., s["W"]]))
            ],
            "periodic_node_pairs": [
                {"pair_id": axis, "node_a": i+j, "node_b": i+j+delta}
                for i in range(0, 16, 4)
                for axis, delta, starts in (("y", 1, (0, 2)), ("z", 2, (0, 1))) for j in starts
            ],
        }
        # Rust serializes the Python tolerance_m alias as tolerance, in metres.
        boundaries = [dict(pair) for pair in mesh["periodic_boundary_pairs"]]
        for pair in boundaries:
            pair["tolerance"] = pair.pop("tolerance_m")
        layout = {"backend": "fem", "topology_fingerprint": "rod", "n_nodes": len(nodes)}
        plan = dict(mesh=dict(mesh, periodic_boundary_pairs=boundaries), mesh_parts=parts,
                    ms_element_field=ms.tolist(), a_element_field=aex.tolist())
        x = np.asarray(nodes)[:, 0] + s["L"]/2
        self._check_measurement(dict(s, authored_mesh=mesh), layout, plan, x)

    def test_fdm_observable_evaluates_measured_exchange_field(self):
        s = self.scenario
        n = s["NX"]
        layout = {"backend": "fdm", "origin_m": [-s["L"]/2, -s["W"]/2, -s["W"]/2],
                  "cell_size": [s["DX"], s["W"], s["W"]], "grid_cells": [n, 1, 1], "active_cell_count": n}
        material = {"damping": s["ALPHA"], "ms_field": [s["MS1"]]*(n//2)+[s["MS2"]]*(n//2),
                    "a_field": [s["A1"]]*(n//2)+[s["A2"]]*(n//2)}
        plan = {"material": material, "periodicity": {"axes": ["open", "periodic", "periodic"], "demag": "open"},
                "grid": {"cells": layout["grid_cells"]}, "origin_m": layout["origin_m"], "cell_size": layout["cell_size"]}
        self._check_measurement(s, layout, plan, (np.arange(n)+0.5)*s["DX"])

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
                    "pbc": {"axes": ["open", "periodic", "periodic"], "demag": "open"}, "execution_provenance": provenance}
        m_layout = dict(layout)
        if fem:
            metadata["mesh"] = {"topology_fingerprint": layout["topology_fingerprint"]}
            m_layout["field_semantics"] = {"active_node_mask": [True]*(n-1) + [False]}
        def m_values(t):
            theta = self.observables["exact_amplitude"](t, s)*self.observables["mode_shape"](x, s)
            return np.column_stack((np.cos(theta), np.sin(theta), np.zeros(n))).tolist()
        with TemporaryDirectory() as tmp:
            root = Path(tmp)
            (root/"metadata.json").write_text(json.dumps(metadata))
            for name, step, t in (("m_initial", 0, 0.), ("m_final", s["STEPS"], s["T_END"])):
                (root/(name+".json")).write_text(json.dumps({"observable": "m", "unit": "1", "step": step,
                    "time": t, "layout": m_layout, "provenance": provenance, "values": m_values(t)}))
            directory = root/"fields/H_ex"
            directory.mkdir(parents=True)
            (directory/f"step_{s['STEPS']:06d}.json").write_text(json.dumps({"observable": "H_ex", "unit": "A/m",
                "step": s["STEPS"], "time": s["T_END"], "layout": layout, "provenance": provenance,
                "component_count": 3, "component_order": "xyz", "values": [0.]*(3*n)}))
            steps = [SimpleNamespace(step=i, time=i*s["DT"], e_ex=self.observables["exact_energy"](i*s["DT"], s))
                     for i in range(s["STEPS"] + 1)]
            stage = {"result": SimpleNamespace(output_dir=tmp), "steps": steps}
            data = self.observables["compute_observables"]([stage], s)
            with self.assertRaisesRegex(ValueError, "provenance"):
                self.observables["compute_observables"]([dict(stage, provenance={"backend": "fdm" if fem else "fem"})], s)
            if fem:
                authored = s["authored_mesh"]
                pairs = authored["periodic_node_pairs"]
                boundaries = authored["periodic_boundary_pairs"]
                for bad_mesh in (None, {}, dict(authored, element_markers=[99]),
                                 dict(authored, periodic_node_pairs=pairs[:-1]),
                                 dict(authored, periodic_node_pairs=[dict(pairs[0], node_a=2), *pairs[1:]]),
                                 dict(authored, periodic_boundary_pairs=[dict(boundaries[0], tolerance_m=1e-9), boundaries[1]])):
                    with self.subTest(mesh=bad_mesh), self.assertRaisesRegex(ValueError, "FEM topology"):
                        self.observables["compute_observables"]([stage], dict(s, authored_mesh=bad_mesh))
                for name in ("m_initial.json", "m_final.json"):
                    path = root / name
                    saved = path.read_text()
                    frame = json.loads(saved)
                    frame["layout"]["field_semantics"]["active_node_mask"][0] = False
                    path.write_text(json.dumps(frame))
                    with self.subTest(name=name), self.assertRaisesRegex(ValueError, "support"):
                        self.observables["compute_observables"]([stage], s)
                    path.write_text(saved)
            else:
                for change in ({"periodicity": {"axes": ["open"]*3, "demag": "open"}},
                               {"active_mask": [False]+[True]*(n-1)}, {"grid": {"cells": [n, 2, 1]}}):
                    wrong = dict(metadata, execution_plan={"backend_plan": dict(plan, **change)})
                    (root/"metadata.json").write_text(json.dumps(wrong))
                    with self.subTest(change=change), self.assertRaisesRegex(ValueError, "FDM"):
                        self.observables["compute_observables"]([stage], s)
                (root/"metadata.json").write_text(json.dumps(metadata))
            self._check_native_field_formats(root, s, stage, n, fem)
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

    def _check_native_field_formats(self, root, s, stage, n, fem):
        compute = self.observables["compute_observables"]
        descriptor = root / "field-storage.v1.json"
        policy = {"schema_version": "fullmag_field_storage.v1", "authoritative": True}
        descriptor.write_text(json.dumps(dict(policy, storage="json_snapshot_files")))
        json_path = root / f"fields/H_ex/step_{s['STEPS']:06d}.json"
        saved = json_path.read_text()
        frame = json.loads(saved)
        values = np.arange(n*3, dtype="<f8").reshape(n, 3) * 100
        json_path.write_text(json.dumps(dict(frame, values=values.tolist())))
        expected = compute([stage], s)
        json_path.unlink()
        descriptor.write_text(json.dumps(dict(policy, storage="zarr_v2_uncompressed")))
        field = root / "fields/H_ex.zarr"
        field.mkdir()
        attrs = {key: frame[key] for key in ("layout", "provenance", "observable", "unit", "component_count")}
        attrs.update(axes=["sample", "component", "cell"], storage_layout="soa_component_major",
                     component_order=["x", "y", "z"], sample_index_file="samples.csv",
                     scope="full", location="node" if fem else "sample")
        meta = {"zarr_format": 2, "shape": [2, 3, n], "chunks": [1, 3, n], "dtype": "<f8",
                "compressor": None, "order": "C", "filters": None, "dimension_separator": "."}
        index = ("sample,step,time,solver_dt,chunk_key,dtype,scalar_bytes,cell_count\n"
                 f"0,0,0,0,0.0.0,<f8,8,{n}\n1,{s['STEPS']},{s['T_END']!r},{s['DT']!r},1.0.0,<f8,8,{n}\n")
        (field/".zattrs").write_text(json.dumps(attrs))
        (field/".zarray").write_text(json.dumps(meta))
        (field/"samples.csv").write_text(index)
        (field/"0.0.0").write_bytes(np.zeros_like(values).tobytes())
        (field/"1.0.0").write_bytes(values.T.tobytes())
        with self.subTest(storage="zarr"):
            self.assertEqual(compute([stage], s), expected)
        # A stale JSON frame cannot rescue a malformed authoritative Zarr series.
        json_path.write_text(saved)
        for name, broken in (
            (".zattrs", json.dumps(dict(attrs, provenance=dict(attrs["provenance"], source_hash="other"))).encode()),
            (".zattrs", json.dumps(dict(attrs, component_order=["z", "x", "y"])).encode()),
            (".zattrs", json.dumps(dict(attrs, step=99)).encode()),
            (".zarray", json.dumps(dict(meta, shape=[0, 3, n])).encode()),
            (".zarray", json.dumps(dict(meta, shape=[3, 3, n])).encode()),
            ("samples.csv", index.replace(f"1,{s['STEPS']},", "1,99,").encode()),
            ("samples.csv", index.replace(repr(s["T_END"]), "9e-13").encode()),
            ("samples.csv", index.replace("1.0.0", "0.0.0").encode()),
            ("1.0.0", values.T.tobytes()[:-1]),
        ):
            path = field / name
            original = path.read_bytes()
            path.write_bytes(broken)
            with self.subTest(name=name), self.assertRaises(ValueError):
                compute([stage], s)
            path.write_bytes(original)
        descriptor.write_text(json.dumps(dict(policy, storage="json_snapshot_files", authoritative=False)))
        with self.subTest(storage="unconfirmed"), self.assertRaises(ValueError):
            compute([stage], s)
        descriptor.unlink()
        with self.subTest(storage="ambiguous"), self.assertRaises(ValueError):
            compute([stage], s)
        field.rename(root / "retired.zarr")


if __name__ == "__main__":
    unittest.main()
