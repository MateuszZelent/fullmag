"""Falsification tests on the complete measured four-lane C04 3D receipt."""

from copy import deepcopy
import json
from pathlib import Path
import unittest

import assess_3d as a


ROOT = Path(__file__).parent


class EvidenceTest(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        cls.receipt = json.loads((ROOT / "qualification.json").read_bytes())

    def setUp(self):
        self.copy = deepcopy(self.receipt)

    def group(self, solver="fem", device="cuda"):
        name = f"{a.TARGET[solver]}/rkky_c04_3d_{device}_qualification"
        return next(g for g in self.copy["tests"] if g["name"] == name)

    def change(self, mutate, solver="fem", device="cuda", mode="canted"):
        lines = self.group(solver, device)["observations"]
        for i, line in enumerate(lines):
            row = json.loads(line.removeprefix("C04 3D "))
            if a.key(row["case"]) == (12, True, mode, False):
                mutate(row)
                lines[i] = "C04 3D " + json.dumps(row)
                return
        self.fail("missing original test case")

    def reject(self, reason):
        with self.assertRaisesRegex(ValueError, reason):
            a.score(self.copy)

    def test_exact_replay(self):
        result = a.score(self.copy)
        result["receipt_sha256"] = a.sha(ROOT / "qualification.json")
        self.assertEqual(result, json.loads((ROOT / "results.json").read_bytes()))
        self.assertEqual(sum(m["cases"] for m in result["matrix"]), 124)
        self.assertTrue(result["quantitative_3d"])
        self.assertFalse(result["material_qualified"])

    def test_dirty_source(self):
        self.copy["source"]["source"]["git_dirty"] = True
        self.reject("unclean")

    def test_omitted_fem_gpu_group(self):
        self.copy["tests"].remove(self.group())
        self.reject("missing or duplicate")

    def test_repeated_case(self):
        lines = self.group()["observations"]
        lines[0] = lines[1]
        self.reject("mislabeled")

    def test_changed_protocol(self):
        self.copy["c04_3d_protocol_sha256"] = "0" * 64
        self.reject("protocol mismatch")

    def test_missing_native_cuda_kernel_proof(self):
        self.copy["tests"] = [
            g
            for g in self.copy["tests"]
            if g["name"] != "native/newell_anisotropic_contract"
        ]
        self.reject("missing CUDA Newell")

    def test_gpu_fallback(self):
        self.change(lambda r: r.update(fallback=True))
        self.reject("fallback")

    def test_gpu_without_resident_vectors(self):
        self.change(
            lambda r: r["gpu_execution_receipt"].update(warm_step_d2h_bytes=8192), "fdm"
        )
        self.reject("multilayer telemetry")

    def test_renamed_flat_surface(self):
        self.change(lambda r: r["geometry"].update(raised_fraction=0), "fdm", "cpu")
        self.reject("step coverage")

    def test_gap_inconsistent_with_calibration(self):
        self.change(lambda r: r["geometry"].update(max_gap_error_m=1e-10))
        self.reject("local gap")

    def test_changed_biquadratic_sign(self):
        self.change(
            lambda r: r["iec"]["J_m2"].__setitem__(1, -r["iec"]["J_m2"][1]),
            mode="acute",
        )
        self.reject("calibration")

    def test_wrong_air_extent(self):
        self.change(lambda r: r["geometry"]["layout"]["max_m"].__setitem__(2, 1e-6))
        self.reject("air upper")

    def test_incomplete_poisson_refresh(self):
        self.change(
            lambda r: r.update(demag_solves=r["demag_solves"] - 1), device="cpu"
        )
        self.reject("missing Poisson solves")

    def test_missing_demag_field(self):
        self.change(lambda r: r["series"][1].update(max_h_demag_A_m=0), "fdm")
        self.reject("missing magnetostatics")

    def test_time_alias(self):
        self.change(
            lambda r: r["series"][2].update(t_s=r["series"][1]["t_s"]),
            mode="acute_half_dt",
        )
        self.reject("clock")

    def test_snapshot_gap(self):
        self.change(lambda r: r["states"].pop(str(r["series"][2]["step"])))
        self.reject("missing layer")

    def test_intermediate_nonunit_spin(self):
        self.change(
            lambda r: r["states"][str(r["series"][2]["step"])].update(
                max_norm_error=0.1
            )
        )
        self.reject("unit length")

    def test_layer_drop_disguised_by_same_endpoint(self):
        def replace(row):
            snapshot = row["states"][str(row["series"][2]["step"])]
            snapshot["layers"] = row["initial"]

        self.change(replace)
        self.reject("reported layer averages")

    def test_unobserved_energy_rise(self):
        self.change(lambda r: r.update(max_rise_J=1e-25))
        self.reject("LLG dissipation")

    def test_agreeing_devices_can_both_be_wrong(self):
        def bias(row):
            for point in row["series"]:
                point["E_demag_J"] += 1e-21
                point["E_J"] += 1e-21

        for device in ("cpu", "cuda"):
            self.change(bias, "fdm", device)
        self.reject("free-space tensor")


if __name__ == "__main__":
    unittest.main()
