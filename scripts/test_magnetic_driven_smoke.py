"""Offline checks for the strict-GPU driven smoke and its measured estimator."""
import hashlib
import json
from pathlib import Path
import subprocess
import sys
import tempfile
import unittest

import numpy as np

ROOT = Path(__file__).resolve().parents[1]
sys.path.insert(0, str(ROOT / "scripts/analysis"))
import prepare_magnetic_driven_smoke as prepare
import measure_magnetic_driven_smoke as measure


def synthetic_cases():
    t = np.arange(1001) * 2e-12
    envelope = np.interp(t, [0, 1e-11, 2e-11, 3e-11, 4e-11], [0, 0.5, 1, 0.5, 0], right=0)
    pulse = envelope * prepare.AMPLITUDE_B_T / (4e-7 * np.pi)
    base = np.zeros((len(t), 4, 3))
    base[..., 2] = 1
    chi = np.array([[1 - 0.15j, 0.03 + 0.01j], [-0.03 - 0.01j, 1.2 - 0.2j]])
    cases = {"control": {"times": t, "m": base, "h": None, "layout": {}}}
    for axis, label in enumerate(("drive_x", "drive_y")):
        h = np.zeros_like(base)
        h[..., axis] = pulse[:, None]
        h_fft = np.fft.rfft(h.mean(axis=1)[:, :2], axis=0)
        m_fft = np.einsum("ij,fj->fi", chi, h_fft)
        response = np.fft.irfft(m_fft, n=len(t), axis=0) / prepare.MS_A_PER_M
        m = base.copy()
        m[..., :2] += response[:, None, :]
        cases[label] = {"times": t, "m": m, "h": h, "layout": {}}
    return cases, chi


class DrivenSmokeTests(unittest.TestCase):
    def test_dmi_variants_are_explicit_and_preserve_the_original_control(self):
        server = Path("/opt/fullmag/script-output/magnetic_textures/driven")
        for label in prepare.CASES:
            default = prepare.render(label, server)
            original = prepare.render(label, server, dmi_mj_m2=3.0)
            self.assertIn("film.Dind = 3.65e-3", default)
            self.assertEqual(default.replace("3.65e-3", "3e-3"), original)
        with self.assertRaisesRegex(ValueError, "DMI"):
            prepare.render("control", server, dmi_mj_m2=42.0)

    def test_authored_models_lower_to_strict_gpu_ir(self):
        server = Path("/opt/fullmag/script-output/magnetic_textures/driven")
        code = '''
import json, sys
from pathlib import Path
sys.path.insert(0, sys.argv[1])
import prepare_magnetic_driven_smoke as p
label = sys.argv[2]
ns = {"__name__": "ir_validation"}
exec(compile(p.render(label, Path(sys.argv[3])), label + ".py", "exec"), ns)
study = ns["study"]
ir = study.to_ir()
print(json.dumps({"runtime": ir["problem_meta"]["runtime_metadata"]["runtime_selection"],
                  "profile": ir["validation_profile"], "drives": ir["field_drives"],
                  "first": study.to_ir(stage_index=0)["study"]["kind"],
                  "last": study.to_ir(stage_index=1)["study"]["kind"]}))
'''
        for label in prepare.CASES:
            result = subprocess.run([sys.executable, "-B", "-c", code, str(ROOT / "scripts/analysis"),
                                     label, str(server)], check=True, text=True, capture_output=True)
            data = json.loads(result.stdout)
            self.assertEqual(data["runtime"]["device"], "gpu")
            self.assertEqual(data["runtime"]["backend"], "fdm")
            self.assertEqual(data["profile"]["execution_mode"], "strict")
            self.assertEqual(data["first"], "relaxation")
            self.assertEqual(data["last"], "time_evolution")
            self.assertEqual(len(data["drives"]), 0 if label == "control" else 1)
            if label != "control":
                self.assertEqual(data["drives"][0]["waveform"]["kind"], "piecewise_linear")
        with self.assertRaises(ValueError):
            prepare.render("other", server)
        with self.assertRaises(ValueError):
            prepare.render("control", Path("relative"))

    def test_field_series_accepts_explicit_unmasked_box_only(self):
        class Field:
            shape = (8, 3072)
            def __init__(self):
                self.attrs = {"quantity": "m", "unit": "dimensionless", "storage_layout": "soa_component_major",
                    "component_count": 3, "component_order": "xyz", "dimension_order": ["sample", "value"],
                    "scope": "full", "time_s": list(np.arange(8) * 2e-12),
                    "provenance": {"layout": {"backend": "fdm", "grid_cells": [32, 32, 1],
                        "magnetic_object_id": "film", "object_ids": ["film"], "grid_fingerprint": "test",
                        "active_mask_lsb0": None}}}
            def __getitem__(self, key):
                return np.zeros(self.shape)
        field = Field()
        times, values, _ = measure.field_series(field, "m", "dimensionless")
        self.assertEqual(values.shape, (8, 1024, 3))
        layout = field.attrs["provenance"]["layout"]
        class Drive(Field):
            samples = np.arange(8 * 1024 * 3, dtype=float).reshape(8, 1024, 3)
            def __getitem__(self, key):
                data = self.samples
                if self.attrs["storage_layout"] == "soa_component_major":
                    data = data.transpose(0, 2, 1)
                return data.reshape(self.shape)[key]

        drive = Drive()
        drive.attrs.update(quantity="H_drive", unit="A/m")
        for layout_id in ("aos_interleaved", "soa_component_major"):
            drive.attrs["storage_layout"] = layout_id
            measured_times, decoded, _ = measure.field_series(drive, "H_drive", "A/m", layout)
            np.testing.assert_array_equal(measured_times, times)
            np.testing.assert_array_equal(decoded, drive.samples)
        drive.attrs["storage_layout"] = "unknown"
        with self.assertRaisesRegex(ValueError, "metadata"):
            measure.field_series(drive, "H_drive", "A/m", layout)
        del layout["active_mask_lsb0"]
        with self.assertRaisesRegex(ValueError, "missing active-cell mask"):
            measure.field_series(field, "m", "dimensionless")
        def mask(byte):
            raw = bytes([byte]) * 128
            return {"encoding": "lsb0_hex_v1", "bytes_hex": raw.hex(), "cell_count": 1024,
                    "sha256": hashlib.sha256(raw).hexdigest()}
        layout["active_mask_lsb0"] = mask(0)
        with self.assertRaisesRegex(ValueError, "incomplete magnetic support"):
            measure.field_series(field, "m", "dimensionless")
        layout["active_mask_lsb0"] = mask(255)
        measure.field_series(field, "m", "dimensionless")
        layout["active_mask_lsb0"]["sha256"] = "0" * 64
        with self.assertRaisesRegex(ValueError, "digest mismatch"):
            measure.field_series(field, "m", "dimensionless")

    def test_measured_tensor_recovers_known_complex_response(self):
        cases, chi = synthetic_cases()
        result = measure.measure_series(cases, max_initial_error=1, max_tail_fraction=1)
        self.assertEqual(result["status"], "diagnostic_only")
        self.assertGreater(len(result["accepted"]), 10)
        point = result["accepted"][0]
        np.testing.assert_allclose(np.array(point["chi_real"]) + 1j*np.array(point["chi_imag"]),
                                   chi, rtol=1e-10, atol=1e-10)
        self.assertTrue(np.isfinite(point["dichroism"]))
        self.assertLessEqual(abs(point["dichroism"]), 1)

    def test_unqualified_controls_and_wrong_input_are_rejected(self):
        cases, _ = synthetic_cases()
        cases["drive_x"]["m"][0, 0, 2] += 0.01
        result = measure.measure_series(cases, max_tail_fraction=1)
        self.assertEqual(result["status"], "no_qualified_frequencies")
        self.assertTrue(all("initial_states_differ" in p["reasons"] for p in result["rejected"]))
        cases, _ = synthetic_cases()
        cases["drive_y"]["h"][10, :, 1] *= 0.5
        with self.assertRaisesRegex(ValueError, "authored pulse"):
            measure.measure_series(cases)
        cases, _ = synthetic_cases()
        cases["drive_y"]["times"] = cases["drive_y"]["times"] + 1e-12
        with self.assertRaisesRegex(ValueError, "same recorded clock"):
            measure.measure_series(cases)

    def test_topology_requires_one_persistent_skyrmion(self):
        x = (np.arange(32) + 0.5) * 3e-9 - 48e-9
        xx, yy = np.meshgrid(x, x)
        theta = 2*np.arctan(np.exp((13e-9 - np.hypot(xx, yy)) / 4e-9))
        phi = np.arctan2(yy, xx)
        texture = np.stack((np.sin(theta)*np.cos(phi), np.sin(theta)*np.sin(phi),
                            np.cos(theta)), axis=-1).reshape(1024, 3)
        layout = {"origin_m": [-48e-9, -48e-9, -1.5e-9], "cell_size": [3e-9]*3}
        cases = {k: {"layout": layout, "times": np.arange(8)*2e-12, "m": np.stack([texture]*8)}
                 for k in prepare.CASES}
        result = measure.topology_check(cases)
        self.assertTrue(result["qualified_at_sampled_times"])
        json.dumps(result, allow_nan=False)
        cases["drive_y"]["m"][-1] = [0, 0, 1]
        self.assertFalse(measure.topology_check(cases)["qualified_at_sampled_times"])

    def test_activation_cannot_select_another_script_or_run(self):
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            models, activations, results = (root / n for n in ("models", "activations", "results"))
            for d in (models, activations, results):
                d.mkdir()
            server = Path("/opt/fullmag/script-output/magnetic_textures/driven")
            label = "drive_x"
            script = prepare.render(label, server).encode()
            (models / (label + ".py")).write_bytes(script)
            run_id = "run-live-" + "a" * 64
            receipt = {"schema": "fullmag.docker-dev-run-script.v1", "status": "completed",
                       "outcome": "completed", "state": "terminal", "exit_code": 0,
                       "attempt": "b" * 32, "run_id": run_id, "request_id": "request",
                       "session_id": "session", "source_sha256": hashlib.sha256(script).hexdigest()}
            (activations / (label + ".json")).write_text(json.dumps(receipt))
            attempt = results / (label + ".zarr") / run_id / "response-attempt-1"
            stage = attempt / "main.zarr/stages/stage_0001_response"
            stage.mkdir(parents=True)
            resolved = {"run_id": run_id + "-1",
                        "output_dir": str(server / (label + ".zarr") / run_id / attempt.name)}
            for name, value in {
                "run.json": {"resolved_output_storage": resolved},
                "fullmag-run.json": {"run_id": run_id + "-1", "status": "completed"},
                "output-storage.json": {"resolved": resolved, "state": "succeeded"},
            }.items():
                (attempt / name).write_text(json.dumps(value))
            manifest = {"stage_id": "response", "complete": True, "provenance": {
                "problem_name": "magnetic_texture_driven_smoke_" + label,
                "execution_engine": "cuda_fdm", "lossy_fallback_used": False}}
            (stage / "manifest.json").write_text(json.dumps(manifest))
            selected, _, _ = measure.resolve_store(results, server, models, activations, label)
            self.assertEqual(selected, attempt / "main.zarr")
            (models / (label + ".py")).write_bytes(script + b"\n")
            with self.assertRaisesRegex(ValueError, "authored model"):
                measure.resolve_store(results, server, models, activations, label)


if __name__ == "__main__":
    unittest.main()
