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
                                  geometry={"grid_shape": [200, 40, 1]}, component="x")
        summaries = {key: {"selected_track_id": "track", "control_alignment": {
            "times_s": t.tolist(), "net_wave_displacement_s_m": [0.0, 2e-9],
            "net_wave_displacement_u_m": [0.0, 1e-9]}}
            for key in ("w4_vs_w2", "w5_vs_w2")}
        report = verify.measured_protocol(sections, summaries, 1e-10)
        self.assertTrue(report["incident_w1_minus_w0"]["consistent_positive_delays"])
        self.assertTrue(report["reverse_w5_minus_w2"]["consistent_positive_delays"])
        self.assertEqual(report["texture_motion_vs_w2"]["w4"]["net_longitudinal_final_m"], 2e-9)
        self.assertAlmostEqual(report["wave_response_factorial_w4_w2_w1_w0_rms"]["right"][0], 0.1)
        self.assertFalse(report["force_attributed"])
        self.assertFalse(report["bidirectional_causal_coupling_verified"])
        sections["w2"]["times_s"] = t + 1e-12
        with self.assertRaisesRegex(ValueError, "times_s differs"):
            verify.measured_protocol(sections, summaries, 1e-10)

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


if __name__ == "__main__":
    unittest.main()
