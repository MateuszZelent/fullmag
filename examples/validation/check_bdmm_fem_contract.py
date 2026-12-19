"""Lightweight contract tests for the FEM BDMM examples and checker.

Run with ``python examples/validation/check_bdmm_fem_contract.py``.
No native solve or mesh generation is performed.
"""

import copy
import hashlib
import json
import math
from pathlib import Path
import tempfile
import unittest

import fullmag as fm
from fullmag.analysis.fem_bdmm import load_fem_bdmm_spectrum, parse_fem_bdmm_spectrum

from check_bdmm_fem import (
    ANTIDOT_PERIOD_M,
    EXCHANGE_PERIOD_M,
    _diagnostics_path,
    check_antidot,
    check_continuation,
    check_exchange,
    exchange_frequency,
)


def spectrum_fixture(period, q_values, *, exchange):
    samples = []
    reciprocal = math.tau / period
    for index, q in enumerate(q_values):
        bands = sorted((exchange_frequency(q, n), n) for n in (-1, 0, 1))
        if not exchange:
            bands = [(3e9, 0), (4e9, 0)]
        modes = []
        for raw, (frequency, dominant) in enumerate(bands):
            modes.append({
                "raw_mode_index": raw,
                "frequency_real_hz": frequency,
                "frequency_imag_hz": 0.0,
                "bloch_harmonics": [
                    {"orders": [n, 0, 0], "k_rad_per_m": [q + n * reciprocal, 0, 0],
                     "weights_xyz": [0.0, 0.5 if n == dominant else 0.0, 0.5 if n == dominant else 0.0]}
                    for n in (-1, 0, 1)
                ],
            })
        samples.append({"sample_index": index, "k_vector": [q, 0, 0], "modes": modes})
    return {
        "schema_version": "eigen_spectrum.v2", "solver_id": "slepc_multi_shift_invert_production_cpu_dense",
        "bdmm": {"schema_version": "fem_bdmm.v1", "projection": "consistent_p1_envelope",
                 "translations_m": [[period, 0, 0]], "reciprocal_rad_per_m": [[reciprocal, 0, 0]]},
        "samples": samples,
    }


def diagnostics_fixture(payload):
    records = []
    for sample in payload["samples"]:
        records.append({
            "sample_index": sample["sample_index"], "k_vector": sample["k_vector"],
            "diagnostics": {
                "demag_kind": "floquet_airbox" if any(sample["k_vector"]) else "periodic_airbox_k0",
                "solver_adapter": ("floquet_airbox_cpu_schur_slepc" if any(sample["k_vector"])
                                   else "k0_poisson_airbox_cpu_schur_slepc"),
                "magnetization_order": 1, "potential_order": 2,
                "resolved_execution": {"device": "cpu", "precision": "double"},
            },
        })
    return {"status": "ready", "complete": True, "sample_solver_diagnostics": records}


class FemBdmmContractTests(unittest.TestCase):
    def exchange_payload(self):
        q = math.pi / (2 * EXCHANGE_PERIOD_M)
        return spectrum_fixture(EXCHANGE_PERIOD_M, (-q, -q / 2, 0.0, q / 2, q), exchange=True)

    def antidot_payload(self):
        q = math.pi / (2 * ANTIDOT_PERIOD_M)
        return spectrum_fixture(ANTIDOT_PERIOD_M, [q * i / 8 for i in range(-8, 9)], exchange=False)

    def test_exact_exchange_and_degenerate_subspace(self):
        payload = self.exchange_payload()
        # A degenerate pair may be any linear combination of the two waves.
        for mode in payload["samples"][2]["modes"][1:]:
            for harmonic in mode["bloch_harmonics"]:
                if harmonic["orders"][0] != 0:
                    harmonic["weights_xyz"] = [0.0, 0.25, 0.25]
        self.assertAlmostEqual(exchange_frequency(0, 0) / 1e9, 1.400132, places=5)
        self.assertEqual(check_exchange(parse_fem_bdmm_spectrum(payload)), 0.0)

    def test_exchange_rejects_bad_frequency_and_wrong_harmonic(self):
        payload = self.exchange_payload()
        bad = copy.deepcopy(payload)
        bad["samples"][0]["modes"][0]["frequency_real_hz"] *= 1.1
        with self.assertRaisesRegex(ValueError, "frequency|tolerance"):
            check_exchange(parse_fem_bdmm_spectrum(bad))
        bad = copy.deepcopy(payload)
        harmonics = bad["samples"][0]["modes"][0]["bloch_harmonics"]
        harmonics[0]["weights_xyz"], harmonics[1]["weights_xyz"] = (
            harmonics[1]["weights_xyz"], harmonics[0]["weights_xyz"])
        with self.assertRaisesRegex(ValueError, "harmonics"):
            check_exchange(parse_fem_bdmm_spectrum(bad))

    def test_continuation_requires_reuse_inertia_and_full_residuals(self):
        diagnostics = diagnostics_fixture(self.antidot_payload())
        records = diagnostics["sample_solver_diagnostics"]
        for r in records:
            r["diagnostics"]["bdmm_continuation"] = dict(
                used=False, reason="seed" if r["sample_index"] == 0 else "upper_inertia",
                assembly_cache_hits=0)
        with self.assertRaisesRegex(ValueError, "no sample"):
            check_continuation(diagnostics)
        detail = records[1]["diagnostics"]
        decision = detail["bdmm_continuation"]
        decision.update(used=True, reason="certified", counted_modes=2, basis_size=24, shifted_solves=24)
        detail["native_mode_block_residuals"] = [
            {"block_residuals": dict(certified=True, floquet_gauge_policy_satisfied=True,
                                     eps_q=1e-12, eps_phi=1e-13, eps_full=1e-12)} for _ in range(2)]
        with self.assertRaisesRegex(ValueError, "no magnetic assembly"):
            check_continuation(diagnostics)
        decision["assembly_cache_hits"] = 1
        self.assertEqual(check_continuation(diagnostics), 1)
        decision["counted_modes"] = 3
        with self.assertRaisesRegex(ValueError, "mode count"):
            check_continuation(diagnostics)
        decision["counted_modes"] = 2
        detail["native_mode_block_residuals"][1]["block_residuals"]["eps_full"] = 1e-5
        with self.assertRaisesRegex(ValueError, "uncertified"):
            check_continuation(diagnostics)

    def test_dipolar_gate_rejects_missing_or_wrong_native_sample(self):
        payload = self.antidot_payload()
        spectrum = parse_fem_bdmm_spectrum(payload)
        diagnostics = diagnostics_fixture(payload)
        check_antidot(spectrum, diagnostics)
        diagnostics["sample_solver_diagnostics"][0]["diagnostics"]["demag_kind"] = "periodic_airbox_k0"
        with self.assertRaisesRegex(ValueError, "nonzero-k dipolar"):
            check_antidot(spectrum, diagnostics)
        diagnostics = diagnostics_fixture(payload)
        diagnostics["sample_solver_diagnostics"][1]["diagnostics"]["resolved_execution"]["device"] = "gpu"
        with self.assertRaisesRegex(ValueError, "CPU FP64"):
            check_antidot(spectrum, diagnostics)
        diagnostics = diagnostics_fixture(payload)
        records = diagnostics["sample_solver_diagnostics"]
        gamma = next(record for record in records if not any(record["k_vector"]))
        gamma["diagnostics"]["solver_adapter"] = "floquet_airbox_cpu_schur_slepc"
        with self.assertRaisesRegex(ValueError, "Gamma dipolar solver"):
            check_antidot(spectrum, diagnostics)
        diagnostics = diagnostics_fixture(payload)
        diagnostics["sample_solver_diagnostics"][0]["diagnostics"]["potential_order"] = 1
        with self.assertRaisesRegex(ValueError, "P1 magnetization and P2"):
            check_antidot(spectrum, diagnostics)

    def test_committed_generation_and_diagnostic_digest(self):
        payload = self.antidot_payload()
        diagnostics = diagnostics_fixture(payload)
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            files = {"eigen/spectrum.v2.json": json.dumps(payload).encode(),
                     "eigen/diagnostics/solver.v1.json": json.dumps(diagnostics).encode()}
            members = {name: {"byte_length": len(data), "sha256": "sha256:" + hashlib.sha256(data).hexdigest()}
                       for name, data in files.items()}
            body = {"schema_version": "frequency_domain_artifact_generation.v2", "members": members}
            digest = hashlib.sha256(json.dumps(body, separators=(",", ":")).encode()).hexdigest()
            generation = root / "frequency_domain" / "generations" / digest
            for name, data in files.items():
                target = generation / name
                target.parent.mkdir(parents=True, exist_ok=True)
                target.write_bytes(data)
            selector = root / "frequency_domain" / "generation.v2.json"
            selector.write_text(json.dumps({"content": body, "generation_id": "sha256:" + digest}))
            check_antidot(load_fem_bdmm_spectrum(root), json.loads(_diagnostics_path(root).read_bytes()))
            (generation / "eigen/diagnostics/solver.v1.json").write_text("{}")
            with self.assertRaisesRegex(ValueError, "digest mismatch"):
                _diagnostics_path(root)

    def test_examples_author_expected_ir_without_meshing(self):
        directory = Path(__file__).parent
        for name, demag, bc in (
            ("exchange", False, "open"), ("bulk", False, "open"), ("antidot", True, "floquet_airbox"),
        ):
            with self.subTest(name=name):
                loaded = fm.load_problem_from_script(directory / f"bdmm_fem_{name}.py", lightweight_assets=True)
                ir = loaded.stages[-1].problem.to_ir(include_geometry_assets=False)["study"]
                self.assertEqual(ir["operator"]["kind"], {"bdmm": {"harmonics": None, "thickness_modes": None}})
                self.assertEqual(ir["operator"]["include_demag"], demag)
                self.assertEqual(ir["magnetostatic_bc"], bc)
                self.assertEqual(ir["target"]["kind"], "frequency_window")
                self.assertEqual(ir["equilibrium"]["kind"], "relaxed_initial_state")
                self.assertEqual(len(loaded.stages), 2)
                if name == "antidot":
                    self.assertEqual(ir["k_sampling"]["samples_per_segment"], [8, 8])
                if name == "bulk":
                    self.assertEqual(ir["spin_wave_bc"]["pair_ids"], ["x_faces", "y_faces", "z_faces"])
                    points = ir["k_sampling"]["points"]
                    self.assertEqual(points[0]["k_vector"], [-q for q in points[-1]["k_vector"]])
                    self.assertTrue(all(q > 0 for q in points[-1]["k_vector"]))


if __name__ == "__main__":
    unittest.main(verbosity=2)
