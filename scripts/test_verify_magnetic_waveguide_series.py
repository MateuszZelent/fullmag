"""Offline regression checks for the W0–W5 qualification probe."""
from __future__ import annotations

import hashlib
import json
from pathlib import Path
import sys
import tempfile
import unittest

import numpy as np

ROOT = Path(__file__).resolve().parents[1]
sys.path.insert(0, str(ROOT / "scripts/analysis"))
import prepare_magnetic_waveguide_smoke as prepare
import verify_magnetic_waveguide_series as verify


class WaveguideQualificationTests(unittest.TestCase):
    def test_request_validation_and_fingerprints(self):
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            local, server = root / "local", Path("/opt/fullmag/script-output/results")
            local.mkdir()
            for name in prepare.CASES:
                store = local / (name + ".zarr") / "main.zarr"
                (store / "stages").mkdir(parents=True)
                (store / ".zgroup").write_text('{"zarr_format":2}')
            document = prepare.requests(server, True, local_root=local)
            requests, sources = verify.validate_requests(document, server, local)
            self.assertEqual(len(requests), 4)
            self.assertEqual(len(sources), 7)
            store = sources["w0"]["local"]
            leaf = store / "test.bin"
            leaf.write_bytes(b"abc")
            before = verify.fingerprint(store)
            self.assertEqual(verify.fingerprint(leaf), hashlib.sha256(b"abc").hexdigest())
            leaf.write_bytes(b"abd")
            self.assertNotEqual(before, verify.fingerprint(store))
            document["requests"]["w1_vs_w0"]["source"]["path"] = str(server / "w2.zarr/main.zarr")
            with self.assertRaisesRegex(ValueError, "does not select w1"):
                verify.validate_requests(document, server, local)

    def test_managed_run_uses_terminal_activation_and_document_identity(self):
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            local, models, activations = (root / n for n in ("results", "models", "activations"))
            server = Path("/opt/fullmag/script-output/magnetic_textures/waveguide")
            for directory in (local, models, activations):
                directory.mkdir()
            template = prepare.TEMPLATE.read_text(encoding="utf-8")

            def write_json(path, value):
                path.write_text(json.dumps(value), encoding="utf-8")

            for name in prepare.CASES:
                content = prepare.render(template, name, server).encode("utf-8")
                (models / (name + ".py")).write_bytes(content)
                run_id = "run-live-" + hashlib.sha256(name.encode()).hexdigest()
                activation = {
                    "schema": "fullmag.docker-dev-run-script.v1",
                    "status": "completed", "outcome": "completed", "state": "terminal",
                    "exit_code": 0, "attempt": hashlib.sha256(("attempt" + name).encode()).hexdigest()[:32],
                    "run_id": run_id, "request_id": "docker-volume-" + name,
                    "session_id": "docker-startup-" + name,
                    "source_sha256": hashlib.sha256(content).hexdigest(),
                }
                write_json(activations / (name + ".json"), activation)
                store = local / (name + ".zarr")
                attempt = store / run_id / "propagate-attempt-1"
                stage = attempt / "main.zarr/stages/stage_0001_propagate"
                stage.mkdir(parents=True)
                resolved = {
                    "run_id": run_id + "-1",
                    "output_dir": str(server / (name + ".zarr") / run_id / attempt.name),
                }
                write_json(attempt / "run.json", {"resolved_output_storage": resolved})
                write_json(attempt / "output-storage.json", {"resolved": resolved, "state": "succeeded"})
                write_json(attempt / "fullmag-run.json", {"run_id": run_id + "-1", "status": "completed"})
                write_json(stage / "manifest.json", {
                    "stage_id": "propagate", "complete": True, "field_sample_count": 5,
                    "provenance": {"problem_name": "magnetic_textures_waveguide_smoke_" + name,
                                   "source_hash": None, "execution_engine": "fdm_cpu_reference"},
                })
                # A different run must never be selected, even if it is newer.
                (store / ("run-live-" + "f" * 64) / "propagate-attempt-99").mkdir(parents=True)

            with self.assertRaisesRegex(ValueError, "activation-dir"):
                prepare.source_for(local, "w0", True)
            document = prepare.requests(server, True, local_root=local, activation_dir=activations)
            _, sources = verify.validate_requests(document, server, local)
            evidence = verify.model_evidence(sources, models, server, local, activations)
            self.assertEqual(len(evidence), 7)
            self.assertTrue(all(item["model_result_link_verified"] for item in evidence.values()))
            self.assertTrue(all(item["output_run_id"] == item["activation"]["run_id"] + "-1"
                                for item in evidence.values()))

            receipt = activations / "w0.json"
            original = json.loads(receipt.read_text())
            write_json(receipt, dict(original, source_sha256="0" * 64))
            with self.assertRaisesRegex(ValueError, "different script"):
                verify.model_evidence(sources, models, server, local, activations)
            write_json(receipt, dict(original, status="failed"))
            with self.assertRaisesRegex(ValueError, "terminal and successful"):
                prepare.read_activation(activations, "w0")
            write_json(receipt, original)
            attempt = sources["w0"]["local"].parent
            fullmag = attempt / "fullmag-run.json"
            saved = json.loads(fullmag.read_text())
            write_json(fullmag, dict(saved, run_id="different-run"))
            with self.assertRaisesRegex(ValueError, "completed propagation"):
                prepare.resolve_run(local / "w0.zarr", original)
            write_json(fullmag, saved)
            manifest = attempt / "main.zarr/stages/stage_0001_propagate/manifest.json"
            stage = json.loads(manifest.read_text())
            write_json(manifest, dict(stage, provenance=dict(stage["provenance"], execution_engine="cuda_fdm")))
            with self.assertRaisesRegex(ValueError, "requested cpu device"):
                verify.model_evidence(sources, models, server, local, activations)
            write_json(manifest, dict(stage, provenance={"problem_name": "different-model"}))
            with self.assertRaisesRegex(ValueError, "problem name"):
                verify.model_evidence(sources, models, server, local, activations)

    def test_measured_delay_and_factorial_difference(self):
        dt = 2e-12
        t = np.arange(201) * dt
        x = np.array([250, 280, 310]) * 1e-9
        right = np.array([490, 520, 550]) * 1e-9

        def pulse(delay):
            z = t - 100e-12 - delay
            return np.exp(-(z/30e-12)**2) * np.cos(2*np.pi*18e9*z)

        forward = np.stack([pulse(i*6e-12) for i in range(3)], axis=1)
        reverse = forward[:, ::-1]
        measured = verify.direction_measurement(t, x, forward)
        self.assertTrue(measured["consistent_positive_delays"])
        self.assertAlmostEqual(measured["pairs"][0]["lag_s"] / 1e-12, 6)
        self.assertTrue(verify.direction_measurement(t, right, reverse, reverse=True)["consistent_positive_delays"])
        self.assertFalse(verify.direction_measurement(t, x, forward * 0)["consistent_positive_delays"])
        sections = {}
        for name in ("w0", "w1", "w1_trap", "w2", "w3", "w4", "w5"):
            left_signal = forward if name in ("w1", "w4", "w3", "w1_trap") else forward * 0
            right_signal = reverse if name == "w5" else reverse * 0
            if name == "w4":
                right_signal = np.ones_like(reverse) * 0.1
            sections[name] = dict(times_s=t, left_planes_m=x, right_planes_m=right,
                                  left_branch_signals=left_signal[..., None],
                                  right_branch_signals=right_signal[..., None],
                                  geometry={"grid_shape": [200, 40, 1], "spacing_m": [4e-9, 4e-9, 2e-9]}, component="x")
        def track(s, u):
            return {"selected_track_id": "track", "times_s": t.tolist(), "s_m": s.tolist(),
                    "u_m": u.tolist(), "charges_q": [-1.] * len(t), "radii_m": [10e-9] * len(t),
                    "edge_clearance_m": [50e-9] * len(t), "contour_edge_clearance_m": [40e-9] * len(t),
                    "projection_ambiguous": [False] * len(t)}
        zero = np.zeros(len(t))
        ds, du = np.linspace(0, 2e-9, len(t)), np.linspace(0, 1e-9, len(t))
        w2 = track(zero + 400e-9, zero)
        summaries = {"w3_vs_w1_trap": track(zero + 400e-9, zero)}
        for key in ("w4_vs_w2", "w5_vs_w2"):
            summaries[key] = track(400e-9 + ds, du)
            summaries[key]["control_alignment"] = {"times_s": t.tolist(),
                "net_wave_displacement_s_m": ds.tolist(), "net_wave_displacement_u_m": du.tolist()}
        report = verify.measured_protocol(sections, summaries, 1e-10, w2_summary=w2)
        self.assertTrue(report["incident_w1_minus_w0"]["consistent_positive_delays"])
        self.assertTrue(report["reverse_w5_minus_w2"]["consistent_positive_delays"])
        self.assertEqual(report["texture_motion_vs_w2"]["w4"]["net_longitudinal_final_m"], 2e-9)
        self.assertAlmostEqual(report["wave_response_factorial_w4_w2_w1_w0_rms"]["right"][0], 0.1)
        self.assertFalse(report["force_attributed"])
        self.assertFalse(report["bidirectional_causal_coupling_verified"])
        for key in ("w4_vs_w2", "w5_vs_w2"):
            summaries[key] = track(400e-9 + ds * 1e-8, du * 1e-8)
            summaries[key]["control_alignment"] = {"times_s": t.tolist(),
                "net_wave_displacement_s_m": (ds * 1e-8).tolist(),
                "net_wave_displacement_u_m": (du * 1e-8).tolist()}
        tiny = verify.measured_protocol(sections, summaries, 1e-10, w2_summary=w2)
        self.assertTrue(tiny["texture_track_coverage"]["complete"])
        self.assertTrue(tiny["nonzero_net_motion_in_both_directions"])
        self.assertFalse(tiny["motion_above_reference_threshold_in_both_directions"])
        sections["w2"]["times_s"] = t + 1e-12
        with self.assertRaisesRegex(ValueError, "times_s differs"):
            verify.measured_protocol(sections, summaries, 1e-10)

    def test_texture_coverage_rejects_partial_gap_and_false_motion(self):
        t = np.arange(10) * 1e-12
        def track():
            return {"selected_track_id": "track", "times_s": t.tolist(),
                    "s_m": [400e-9] * len(t), "u_m": [0.] * len(t),
                    "charges_q": [-1.] * len(t), "radii_m": [10e-9] * len(t),
                    "edge_clearance_m": [50e-9] * len(t), "contour_edge_clearance_m": [40e-9] * len(t),
                    "projection_ambiguous": [False] * len(t)}
        w2 = track()
        summaries = {"w3_vs_w1_trap": track()}
        for key in ("w4_vs_w2", "w5_vs_w2"):
            summaries[key] = track()
            summaries[key]["control_alignment"] = {"times_s": t.tolist(),
                "net_wave_displacement_s_m": [0.] * len(t), "net_wave_displacement_u_m": [0.] * len(t)}
        def coverage():
            return verify.texture_track_coverage(t, summaries, w2, [4e-9, 4e-9, 2e-9])
        self.assertTrue(coverage()["complete"])
        self.assertAlmostEqual(coverage()["motion_reference_m"], 4e-15, delta=1e-29)
        for key in ("w3_vs_w1_trap", "w4_vs_w2", "w5_vs_w2"):
            import copy
            original = copy.deepcopy(summaries[key])
            for field in ("times_s", "s_m", "u_m", "charges_q", "radii_m", "edge_clearance_m",
                          "contour_edge_clearance_m", "projection_ambiguous"):
                summaries[key][field] = summaries[key][field][:3]
            self.assertFalse(coverage()["complete"], key)
            summaries[key] = original
        summaries["w4_vs_w2"]["control_alignment"]["net_wave_displacement_s_m"][4] = 1e-13
        self.assertFalse(coverage()["alignment_verified"]["w4"])
        summaries["w4_vs_w2"]["control_alignment"]["net_wave_displacement_s_m"][4] = 0.
        w2["charges_q"][3] = 1.
        self.assertFalse(coverage()["complete"])
        w2["charges_q"][3] = -1.
        summaries["w5_vs_w2"]["projection_ambiguous"][4] = True
        self.assertFalse(coverage()["complete"])

    def test_field_completeness_is_independent_of_core_coverage(self):
        manifest = {"completeness": {"is_complete": True, "planned_sample_count": 10,
                    "recorded_sample_count": 10, "gap_count": 0, "gaps": []}}
        verify.validate_field_completeness(manifest, 10)
        with self.assertRaisesRegex(ValueError, "incomplete"):
            verify.validate_field_completeness(manifest, 11)
        manifest["completeness"]["gap_count"] = 1
        with self.assertRaisesRegex(ValueError, "incomplete"):
            verify.validate_field_completeness(manifest, 10)

    def test_delay_without_authored_drive_band_does_not_qualify(self):
        t = np.arange(201) * 2e-12
        x = np.array([250, 280, 310]) * 1e-9
        def delayed(f):
            return np.column_stack([1e-8 * np.sin(2*np.pi*f*(t-i*8e-12)) for i in range(3)])
        wrong = verify.direction_measurement(t, x, delayed(1e9))
        self.assertTrue(wrong["consistent_positive_delays"])
        self.assertFalse(wrong["drive_band_verified"])
        right = verify.direction_measurement(t, x, delayed(18e9))
        self.assertTrue(right["drive_band_verified"])
        backwards = verify.direction_measurement(t, x, delayed(18e9)[:, ::-1])
        self.assertFalse(backwards["consistent_positive_delays"])
        short = verify.direction_measurement(t[:50], x, delayed(18e9)[:50])
        self.assertFalse(short["drive_band_verified"])
        weak = verify.direction_measurement(t, x, delayed(18e9) * 1e-4)
        self.assertFalse(weak["drive_band_verified"])
        noise = np.random.default_rng(42).normal(size=(len(t), len(x))) * 1e-8
        self.assertFalse(verify.direction_measurement(t, x, noise)["drive_band_verified"])

    def test_read_real_zarr_field_sections(self):
        import zarr
        with tempfile.TemporaryDirectory() as tmp:
            store = Path(tmp) / "main.zarr"
            group = zarr.open_group(str(store), mode="w")
            nx, ny, nz, count = 200, 40, 1, 5
            values = np.zeros((count, 3, nx*ny*nz))
            values[:, 0, :] = np.arange(count)[:, None] * 0.01
            values[:, 2, :] = 1.0
            stage = "stages/stage_0001_propagate"
            field = group.create_dataset(f"{stage}/fields/m", data=values.reshape(count, -1))
            field.attrs.update(dict(
                quantity="m", dimension_order=["sample", "value"], component_count=3,
                component_order="xyz", storage_layout="soa_component_major", location="cell",
                scope="full", time_s=(np.arange(count)*2e-12).tolist(),
                provenance={"layout": dict(backend="fdm", grid_cells=[nx, ny, nz],
                    cell_size=[4e-9, 4e-9, 2e-9], origin_m=[-400e-9, -80e-9, -1e-9],
                    magnetic_object_id="waveguide", active_mask=None, periodic_axes=[False]*3)}))
            (store / stage / "manifest.json").write_text(json.dumps({"stage_id": "propagate"}))
            request = prepare.requests(Path("/server"), False)["requests"]["w1_vs_w0"]
            result = verify.sections_for({"local": store, "api": {}}, request)
            self.assertEqual(result["left_branch_signals"].shape, (count, 3, 1))
            expected = np.arange(count) * 0.01 * np.sqrt(160e-9)
            np.testing.assert_allclose(result["left_branch_signals"][:, 0, 0], expected, atol=1e-15)
            np.testing.assert_allclose(result["right_branch_signals"][:, -1, 0], expected, atol=1e-15)

    def test_job_submission_checks_session_and_completion(self):
        class FakeAPI:
            def __init__(self):
                self.calls = []
            def identity(self):
                return {"session_id": "s"}
            def request(self, path, body=None):
                self.calls.append((path, body))
                if path == verify.JOBS:
                    return {"job_id": "j", "status": "completed", "result_id": "r"}
                return {"source": {"content_sha256": "abc"}}
        api = FakeAPI()
        result = verify.run_job(api, api.identity(), {"operation": "waveguide"}, 5)
        self.assertEqual(result["manifest"]["source"]["content_sha256"], "abc")
        self.assertIn("idempotency_key", api.calls[0][1])
        self.assertEqual(api.calls[1][0], verify.RESULTS + "r")
        with self.assertRaisesRegex(ValueError, "Session changed"):
            verify.run_job(api, {"session_id": "other"}, {}, 5)



class ReverseIncidentValidationTests(unittest.TestCase):
    def test_rejects_forward_source_for_reverse_control(self):
        with tempfile.TemporaryDirectory() as tmp:
            local, server = Path(tmp), Path("/opt/fullmag/script-output/results")
            for label in (*prepare.CASES, *prepare.EXTRA_CASES):
                (local / (label + ".zarr/main.zarr/stages")).mkdir(parents=True)
            doc = prepare.requests(server, True, local_root=local, incident_controls=True)
            _, sources = verify.validate_requests(doc, server, local)
            self.assertIn("w1_reverse", sources)
            doc["requests"]["w5_vs_w2"]["parameters"]["incident_sources"]["W1"]["path"] = str(
                server / "w1.zarr/main.zarr")
            with self.assertRaisesRegex(ValueError, "does not select w1_reverse"):
                verify.validate_requests(doc, server, local)


class RecipePhaseTests(unittest.TestCase):
    def recipe(self):
        return {"schema": prepare.RECIPE_SCHEMA, "drive_frequency_hz": 62.5e9, "probe_spacing_m": 8e-9,
                "sample_period_s": 1e-12, "duration_s": .8e-9, "max_abs_k_rad_m": .08e9,
                "dispersion_evidence_sha256": "a" * 64}

    def test_paired_response_reports_two_windows_and_omits_unresolved_ratios(self):
        r = self.recipe()
        t = np.arange(801) * 1e-12
        angle = 2*np.pi*r["drive_frequency_hz"] * t
        ref = 1.4e-7 * np.cos(angle)
        tex = 0.7e-7 * np.cos(angle - 0.45)
        tex[-200:] *= 1.5
        a = np.column_stack((tex, tex, np.cos(3*angle)))
        b = np.column_stack((ref, 0*ref, ref))
        core = {"times_s": t, "s_m": np.full(len(t), 100e-9), "radii_m": np.full(len(t), 10e-9),
                "projection_ambiguous": np.zeros(len(t), dtype=bool), "selected_track_id": "track"}
        result = verify.paired_harmonic_response(t, [0, 8e-9, 16e-9], a, b, recipe=r, floor=1e-10,
                                                 core_summary=core)
        self.assertFalse(result["power_normalized"])
        early, late = result["windows"]
        self.assertLess(early["last_time_s"], late["first_time_s"])
        for window, gain in ((early, 0.5), (late, 0.75)):
            first, second, third = window["sections"]
            self.assertAlmostEqual(first["gain"], gain)
            self.assertAlmostEqual(first["phase_rad"], -0.45)
            self.assertIsNone(second["gain"])
            self.assertIsNone(third["phase_rad"])
        short = verify.paired_harmonic_response(
            t[:81], [0, 8e-9, 16e-9], a[:81], b[:81], recipe=dict(r, duration_s=80e-12), floor=1e-10)
        self.assertEqual(short["windows"], [])
        with self.assertRaisesRegex(ValueError, "clocks"):
            verify.paired_harmonic_response(t * 2, [0, 1, 2], a, b, recipe=r, floor=1e-10)

    def test_paired_response_rejects_missing_or_colliding_core(self):
        r = self.recipe()
        t = np.arange(801) * 1e-12
        sig = 1e-7 * np.cos(2*np.pi*r["drive_frequency_hz"]*t)
        a = np.column_stack((sig, sig, sig))
        core = {"times_s": t, "s_m": np.full(len(t), 40e-9), "radii_m": np.full(len(t), 1e-9),
                "projection_ambiguous": np.zeros(len(t), dtype=bool), "selected_track_id": "track"}
        positions = [0, 40e-9, 80e-9]
        missing = verify.paired_harmonic_response(t, positions, a, a, recipe=r, floor=1e-10)
        self.assertTrue(all(s["gain"] is None for w in missing["windows"] for s in w["sections"]))
        result = verify.paired_harmonic_response(t, positions, a, a, recipe=r, floor=1e-10, core_summary=core)
        for window in result["windows"]:
            left, collision, right = window["sections"]
            self.assertTrue(left["accepted"] and right["accepted"])
            self.assertFalse(collision["accepted"])
            self.assertEqual(collision["reason_code"], "probe_too_close_to_core")
            self.assertIsNone(collision["gain"])
        core["projection_ambiguous"][0] = True
        invalid = verify.paired_harmonic_response(t, positions, a, a, recipe=r, floor=1e-10, core_summary=core)
        self.assertTrue(all(s["reason_code"] == "missing_core_clearance" for w in invalid["windows"]
                            for s in w["sections"]))

    def test_signed_phase_below_one_sample_and_alias_rejection(self):
        t = np.arange(801) * 1e-12
        x = np.arange(3) * 8e-9
        r = self.recipe()
        f = r["drive_frequency_hz"]
        forward = 1e-7 * np.cos(2*np.pi*f*t[:, None] - .03e9*x)
        measured = verify.direction_measurement(t, x, forward, recipe=r)
        self.assertTrue(measured["drive_band_verified"])
        self.assertTrue(measured["consistent_positive_delays"])
        self.assertLess(measured["pairs"][0]["lag_s"], 1e-12)
        backward = 1e-7 * np.cos(2*np.pi*f*t[:, None] + .03e9*x)
        self.assertFalse(verify.direction_measurement(t, x, backward, recipe=r)["consistent_positive_delays"])
        self.assertTrue(verify.direction_measurement(t, x, backward, reverse=True, recipe=r)["consistent_positive_delays"])
        alias = 1e-7 * np.cos(2*np.pi*f*t[:, None] - .5e9*x)
        self.assertFalse(verify.direction_measurement(t, x, alias, recipe=r)["consistent_positive_delays"])
        noise = np.random.default_rng(42).normal(size=forward.shape) * 1e-7
        self.assertFalse(verify.direction_measurement(t, x, noise, recipe=r)["drive_band_verified"])
        with self.assertRaisesRegex(ValueError, "clock"):
            verify.direction_measurement(t[::2], x, forward[::2], recipe=r)

    def test_resolved_request_rejects_mixed_recipe_and_probe_geometry(self):
        with tempfile.TemporaryDirectory() as tmp:
            local = Path(tmp)
            for label in (*prepare.CASES, *prepare.EXTRA_CASES):
                (local / (label + ".zarr/main.zarr/stages")).mkdir(parents=True)
            server = Path("/opt/fullmag/script-output/results")
            doc = prepare.requests(server, True, local_root=local, incident_controls=True, recipe=self.recipe())
            verify.validate_requests(doc, server, local)
            req = doc["requests"]["w1_vs_w0"]["parameters"]
            req["protocol"]["qualification_recipe_sha256"] = "b" * 64
            with self.assertRaisesRegex(ValueError, "recipe identity"):
                verify.validate_requests(doc, server, local)
            req["protocol"]["qualification_recipe_sha256"] = prepare.recipe_sha256(self.recipe())
            req["waveguide_probes"]["left_s_m"] = [250e-9, 280e-9, 310e-9]
            with self.assertRaisesRegex(ValueError, "recipe identity"):
                verify.validate_requests(doc, server, local)

    def test_api_worker_spec_must_match_recipe_and_sources(self):
        import base64
        r = self.recipe()
        request = prepare.requests(Path("/opt/fullmag/script-output/new"), False, recipe=r)["requests"]["w1_vs_w0"]
        spec = {"parameters": request["parameters"], "source_path": request["source"]["path"],
                "reference_path": request["reference_source"]["path"], "operation": "waveguide"}
        def response(payload):
            data = base64.b64encode(json.dumps(payload).encode()).decode()
            script = ("import json, base64\nfrom fullmag.analysis.textures.worker import execute_texture_analysis_job\n"
                      f"spec = json.loads(base64.b64decode('{data}'))\nresult = execute_texture_analysis_job(spec)\n")
            return {"job": {"cache_key": "cache"}, "manifest": {"cache_key": "cache", "provenance": {"python_script": script}}}
        verify.validate_job_recipe(response(spec), request, r)
        with self.assertRaisesRegex(ValueError, "differs"):
            verify.validate_job_recipe(response({**spec, "reference_path": "/wrong"}), request, r)


if __name__ == "__main__":
    unittest.main()
