"""Offline regression checks for two-amplitude driven diagnostics."""
from pathlib import Path
import json
import sys
import tempfile
import unittest
from unittest.mock import patch

import numpy as np

ROOT = Path(__file__).resolve().parents[1]
sys.path.insert(0, str(ROOT / "scripts/analysis"))
import compare_magnetic_driven_smoke as compare
import measure_magnetic_driven_smoke as measure
import prepare_magnetic_driven_smoke as prepare


def sources(prefix):
    return {label: {"Dind_J_per_m2": 3.65e-3, "activation": {
        key: ("shared-build" if key == "attempt" else prefix + "-" + label + "-" + key)
        for key in ("run_id", "request_id", "attempt")}}
        for label in prepare.CASES}


def cases():
    t = np.arange(1001) * 2e-12
    envelope = np.interp(t, [0, 1e-11, 2e-11, 3e-11, 4e-11], [0, 0.5, 1, 0.5, 0], right=0)
    pulse = envelope * prepare.AMPLITUDE_B_T / (4e-7 * np.pi)
    base = np.zeros((len(t), 4, 3))
    base[..., 2] = 1
    chi = np.array([[1 - 0.15j, 0.03 + 0.01j], [-0.03 - 0.01j, 1.2 - 0.2j]])
    result = {"control": {"times": t, "m": base, "h": None, "layout": {"grid": "same"}}}
    for axis, label in enumerate(("drive_x", "drive_y")):
        h = np.zeros_like(base)
        h[..., axis] = pulse[:, None]
        h_fft = np.fft.rfft(h.mean(axis=1)[:, :2], axis=0)
        response = np.fft.irfft(np.einsum("ij,fj->fi", chi, h_fft), n=len(t), axis=0) / prepare.MS_A_PER_M
        m = base.copy()
        m[..., :2] += response[:, None, :]
        result[label] = {"times": t, "m": m, "h": h, "layout": {"grid": "same"}}
    return result


def scaled(original, response_scale=0.5):
    out = {}
    base = original["control"]["m"]
    for label, item in original.items():
        out[label] = dict(item)
        out[label]["m"] = base + (item["m"] - base) * response_scale
        if item["h"] is not None:
            out[label]["h"] = item["h"] * 0.5
    return out


class DrivenLinearityTests(unittest.TestCase):
    def test_authored_sources_preserve_default_and_only_change_drive_amplitude(self):
        root = Path("/opt/fullmag/script-output/driven")
        for label in prepare.CASES:
            high = prepare.render(label, root, dmi_mj_m2=3.65)
            low = prepare.render(label, root, dmi_mj_m2=3.65, amplitude_b_mt=0.5)
            self.assertEqual(high.replace("amplitude_B_T=0.001", "amplitude_B_T=0.0005"), low)
            self.assertEqual(high, prepare.render(label, root))
        with self.assertRaisesRegex(ValueError, "amplitude"):
            prepare.render("drive_x", root, amplitude_b_mt=0.7)

    def test_resolver_rejects_a_different_authored_amplitude(self):
        server = Path("/opt/fullmag/script-output/driven")
        with tempfile.TemporaryDirectory() as tmp:
            models = Path(tmp)
            (models / "drive_x.py").write_text(prepare.render("drive_x", server, amplitude_b_mt=0.5))
            with self.assertRaisesRegex(ValueError, "authored model"):
                measure.resolve_store(models, server, models, models, "drive_x", amplitude_b_mt=1.0)

    def test_single_series_cli_binds_the_selected_amplitude(self):
        with tempfile.TemporaryDirectory() as tmp:
            args = ["measure", "--models-dir", tmp, "--activation-dir", tmp, "--local-results-dir", tmp,
                    "--server-results-dir", "/data", "--amplitude-b-mt", "0.5",
                    "--output", str(Path(tmp) / "probe.json")]
            with (patch.object(sys, "argv", args),
                  patch.object(measure, "resolve_store", return_value=(None, None, {"Dind_J_per_m2": .00365})) as resolve,
                  patch.object(measure, "load_case", return_value={}),
                  patch.object(measure, "topology_check", return_value={"qualified_at_sampled_times": True}),
                  patch.object(measure, "measure_series", return_value={"status": "measured"}) as spectra):
                self.assertEqual(measure.main(), 0)
                self.assertEqual(len(resolve.call_args_list), 3)
                for call in resolve.call_args_list:
                    self.assertEqual(call.kwargs["amplitude_b_mt"], .5)
                self.assertEqual(spectra.call_args.kwargs["amplitude_b_t"], .5e-3)

    def test_two_series_cli_records_missing_inputs_without_overwriting(self):
        with tempfile.TemporaryDirectory() as root:
            output = Path(root) / "comparison.json"
            args = ["compare", "--output", str(output)]
            for name in ("high", "low"):
                for kind in ("models", "activation", "local-results", "server-results"):
                    args.extend([f"--{name}-{kind}-dir", root])
            with patch.object(sys, "argv", args):
                self.assertEqual(compare.main(), 2)
                data = output.read_bytes()
                self.assertEqual(json.loads(data)["status"], "not_verified")
                with self.assertRaises(SystemExit):
                    compare.main()
                self.assertEqual(output.read_bytes(), data)

    def test_linear_and_nonlinear_complex_responses(self):
        high = cases()
        low = scaled(high)
        compare.check_series_pair(high, low, sources("high"), sources("low"))
        h = measure.measure_series(high, max_initial_error=1, max_tail_fraction=1)
        l = measure.measure_series(low, max_initial_error=1, max_tail_fraction=1, amplitude_b_t=0.5e-3)
        result = compare.compare_measurements(h, l)
        self.assertEqual(result["status"], "diagnostic_consistent")
        self.assertGreater(len(result["common"]), 0)
        self.assertLess(max(p["relative_tensor_difference"] for p in result["common"]), 1e-10)
        nonlinear = measure.measure_series(scaled(high, 0.6), max_initial_error=1, max_tail_fraction=1, amplitude_b_t=0.5e-3)
        self.assertEqual(compare.compare_measurements(h, nonlinear)["status"], "diagnostic_inconsistent")

    def test_invalid_source_and_reference_cannot_pass(self):
        high, low = cases(), cases()
        hs, ls = sources("high"), sources("low")
        ls["drive_x"]["activation"]["run_id"] = hs["control"]["activation"]["run_id"]
        with self.assertRaisesRegex(ValueError, "independent run_id"):
            compare.check_series_pair(high, low, hs, ls)
        ls = sources("low")
        ls["drive_y"]["Dind_J_per_m2"] = 3e-3
        with self.assertRaisesRegex(ValueError, "DMI"):
            compare.check_series_pair(high, low, hs, ls)
        ls = sources("low")
        low["drive_y"]["layout"] = {"grid": "different"}
        with self.assertRaisesRegex(ValueError, "physical grid"):
            compare.check_series_pair(high, low, hs, ls)
        low = cases()
        low["drive_y"]["times"] = low["drive_y"]["times"] + 1e-12
        with self.assertRaisesRegex(ValueError, "clock"):
            compare.check_series_pair(high, low, hs, ls)
        low = cases()
        low["control"]["m"][3, 0, 0] = 0.01
        with self.assertRaisesRegex(ValueError, "controls disagree"):
            compare.check_series_pair(high, low, hs, ls)

    def test_wrong_drive_and_unmatched_frequencies_are_not_qualified(self):
        high = cases()
        with self.assertRaisesRegex(ValueError, "authored pulse"):
            measure.measure_series(high, amplitude_b_t=0.5e-3)
        h = measure.measure_series(high, max_initial_error=1, max_tail_fraction=1)
        l = measure.measure_series(scaled(high), max_initial_error=1, max_tail_fraction=1, amplitude_b_t=0.5e-3)
        l["accepted"] = l["accepted"][1:]
        self.assertEqual(compare.compare_measurements(h, l)["status"], "qualified_frequency_sets_differ")
        l["accepted"] = []
        self.assertEqual(compare.compare_measurements(h, l)["status"], "no_common_qualified_frequencies")
        with self.assertRaisesRegex(ValueError, "threshold"):
            compare.compare_measurements(h, l, float("nan"))


if __name__ == "__main__":
    unittest.main()
