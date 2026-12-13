"""Corruption tests for the standalone nonlinear FEM result oracles."""

from __future__ import annotations

import cmath
import hashlib
import itertools
import json
import math
from pathlib import Path
import struct
import sys
import tempfile
import unittest

if not __package__:
    sys.path.insert(0, str(Path(__file__).resolve().parents[1]))

from examples.validation._fem_spectral_certificates import (
    check_hill_certificates,
    check_nep_certificates,
    check_slab_fields,
    read_nep_plan,
)
from examples.validation.check_fem_bloch_oracles import check_floquet, check_nep_session
from examples.validation.check_fem_forced_2b_oracle import check_branch_history, check_leading_multipliers
from examples.validation.check_fem_periodic_demag_nep_oracle import check_hybrid_gap


def spectrum() -> dict:
    return {
        "evolution_convention": "exp(+i*omega*t)",
        "candidate_count": 2,
        "rejected_candidate_count": 1,
        "equilibrium_max_torque_a_per_m": 0.0,
        "equilibrium_rms_torque_a_per_m": 0.0,
        "equilibrium_rms_relative_torque": 1.0e-6,
        "parameters": {
            "backward_error_tol": 1.0e-8,
            "min_magnetic_participation": 0.05,
            "frequency_min_hz": 1.0e9,
            "frequency_max_hz": 2.0e9,
        },
        "modes": [{
            "mode_index": 0,
            "frequency_hz": 1.0e9,
            "omega_rad_s": [math.tau * 1.0e9, 1.0e5],
            "decay_rate_per_s": 1.0e5,
            "certificate_flags": 0x1F,
            "schur_backward_error": 1.0e-8,
            "acoustic_backward_error": 0.0,
            "max_block_residual": 1.0e-8,
            "acoustic_pole_separation": 1.0e-10,
            "magnetic_participation": 0.05,
        }],
    }


class WaveguideExchangeTests(unittest.TestCase):
    """Fixed-Q exponents from independent Cartesian P1 exchange blocks."""

    omega = 1.3126861444687456e10

    def setUp(self) -> None:
        positive = {
            0.0: (-518453082834.646j, 518453082834.646j),
            1.0e7: (1969681480.317028 - 3983934892.840732j, 520759362327.6241j),
            2.0e7: (3405112452.601872 - 7967869785.681464j, 3372546201.407454 - 1175056766.165260j),
        }
        grid = [[0.0, 0.0, q] for q in (0.0, 1.0e7, -1.0e7, 2.0e7, -2.0e7)]
        self.manifest = {
            "schema_version": "fullmag.floquet_stability.v1", "state": "completed", "failure": None,
            "engine": "fem_cpu_waveguide_fixed_q_fourier_hill", "sample_count": len(grid),
            "resolved_backend": "fem", "requested_device": "cpu", "resolved_device": "cpu",
            "resolved_precision": "double", "spectra": "spectra.jsonl",
            "source_orbit_kind": "tw_bloch_s2_conservative_nnm", "source_orbit_stage_id": "exchange_orbit",
            "source_physics_sha256": "a" * 64, "carrier_wave_number_rad_per_m": -5.0e7,
            "exponent_representation": "raw_fixed_q", "carrier_phase_convention": "theta=omega_p*t-k0*x",
            "fourier_convention": "exp(mu*t-i*Q*x) W(theta) sum_h eta_h exp(+i*h*theta)",
            "parameters": {
                "orbit_method": "tw_bloch_s2", "orbit_stage_id": "exchange_orbit", "arc_step_selector": "last",
                "num_exponents": 2, "hill_harmonics": 3, "goldstone_multiplier_tol": 1.0e-6,
                "modulation_q_grid": grid,
            },
        }
        self.records = []
        for point in grid:
            q = point[2]
            analysis = {
                "max_backward_error": 0.0, "orbit_relative_gilbert_residual": 0.0,
                "spectrum_refinement_relative_error": 0.0, "maximum_outer_harmonic_fraction": 0.0,
                "hill_harmonics": 3, "refinement_hill_harmonics": 4, "active_node_count": 3,
                "complex_matrix_dimension": 54, "operator_phase_count": 25, "field_evaluations": 1375,
                "growth_sign_resolution_per_s": self.omega * 1.0e-8,
                "goldstone_multiplier_distance": None if q else 0.0,
            }
            self.records.append({
                "modulation_q_rad_per_m": point.copy(), "modulation_q_axial_rad_per_m": q,
                "pump_angular_frequency_rad_s": self.omega, "source_relative_llg_residual": 1.0e-12,
                "source_phase_samples_sha256": "b" * 64, "source_point_certificate_sha256": "c" * 64,
                "source_point_index": 0, "analysis": analysis,
            })
            self.set_lines(analysis, [z.conjugate() if q < 0 else z for z in positive[abs(q)]])

    def set_lines(self, analysis: dict, roots: list[complex]) -> None:
        def pair(z: complex) -> list[float]:
            return [z.real, z.imag]

        growth = max(z.real for z in roots)
        analysis.update(
            exponents_per_s=[pair(z) for z in roots],
            multipliers=[pair(cmath.exp(math.tau * z / self.omega)) for z in roots],
            max_growth_per_s=growth,
            leading_exponent_sign="positive" if growth > 0 else "near_neutral",
        )

    def check(self) -> None:
        with tempfile.TemporaryDirectory() as temp:
            path = Path(temp)
            (path / "manifest.json").write_text(json.dumps(self.manifest), encoding="utf-8")
            (path / "spectra.jsonl").write_text("\n".join(map(json.dumps, self.records)), encoding="utf-8")
            check_floquet(path)

    def test_equal_growth_is_unordered_and_phase_can_be_omitted(self) -> None:
        self.check()
        # The phase and another admissible transverse line (h=2) also tie at Gamma.
        self.set_lines(self.records[0]["analysis"], [0j, 238606836666.89548j])
        self.set_lines(self.records[1]["analysis"], [1969681480.317028 - 3983934892.840732j, 164416612800.2934j])
        self.records.reverse()
        for row in self.records:
            a = row["analysis"]
            a["field_evaluations"] = 2425  # Legacy v1 evaluated both bands.
            a["exponents_per_s"].reverse()
            a["multipliers"].reverse()
        self.check()

    def test_every_raw_line_matters_even_if_its_multiplier_is_unchanged(self) -> None:
        for index, row in enumerate(self.records):
            a = row["analysis"]
            original = [complex(*v) for v in a["exponents_per_s"]]
            for i in range(2):
                changed = original.copy()
                changed[i] += 1j * self.omega
                self.set_lines(a, changed)
                with self.subTest(index=index, line=i), self.assertRaises(AssertionError):
                    self.check()
                self.set_lines(a, original)

    def test_leading_lines_need_distinct_modes_in_the_common_band(self) -> None:
        for index, replacement in (
            (0, 0j),  # A Jordan companion is not a second phase eigenvector.
            (0, -518453082834.646j),
            (0, 316884873479.32336j),  # h=3 needs h+1 outside the common band.
            (1, 1969681480.317028 - 3983934892.840732j),
            (1, 0.13j * self.omega),
            (3, 162148554394.28784j),  # Correct neutral line, but below both growing ones.
        ):
            a = self.records[index]["analysis"]
            original = [complex(*v) for v in a["exponents_per_s"]]
            first = 0j if not replacement else original[0]
            self.set_lines(a, [first, replacement])
            with self.subTest(index=index, replacement=replacement), self.assertRaises(AssertionError):
                self.check()
            self.set_lines(a, original)

    def test_grid_and_point_identity_are_bound_to_the_same_request(self) -> None:
        params = self.manifest["parameters"]
        record = self.records[1]
        for target, key, wrong in (
            (params, "modulation_q_grid", params["modulation_q_grid"][:-1] + [[0, 0, 1.0e7]]),
            (params, "num_exponents", 1), (params, "hill_harmonics", 2),
            (params, "orbit_stage_id", "another_orbit"),
            (self.manifest, "sample_count", 4), (self.manifest, "source_physics_sha256", "z" * 64),
            (self.manifest, "carrier_phase_convention", "theta=omega_p*t+k0*x"),
            (record, "source_point_index", 1), (record, "source_point_index", False),
            (record, "source_phase_samples_sha256", "d" * 64),
            (record, "source_point_certificate_sha256", "e" * 64),
            (record, "source_relative_llg_residual", 2.0e-12),
            (record, "modulation_q_rad_per_m", [False, 0, 1.0e7]),
            (record, "modulation_q_axial_rad_per_m", -1.0e7),
        ):
            original = target[key]
            target[key] = wrong
            with self.subTest(key=key, wrong=wrong), self.assertRaises(AssertionError):
                self.check()
            target[key] = original


class SpectralCertificateTests(unittest.TestCase):
    def test_nep_session_uses_the_native_runtime_and_the_stage_solver(self) -> None:
        resolved = {
            "backend": "fem", "device": "cpu", "precision": "double", "mode": "strict",
            "engine_id": "fem_cpu_native", "runtime_family": "fem-cpu-native",
            "worker": "../../bin/fullmag-bin", "fallback": None,
        }
        run = {
            "schema": "fullmag.run_manifest.v1", "run_id": "a", "status": "completed",
            "exit_code": 0, "error": None, "resolved": resolved,
            "stages": [{"id": "stage_00_flat_relax", "kind": "flat_relax"}, {"id": "final"}],
        }
        data = spectrum()
        data["parameters"].update(k_vector=[0.0] * 3, equilibrium_source="relax")
        data["modes"][0]["certificate_flags"] = 0x3F
        data.update(
            schema_version="fullmag.dispersive_nep.v1", state="completed",
            resolved_backend="fem", resolved_device="cpu", resolved_precision="double",
            resolved_engine="slepc_real_eps_rational",
            equilibrium={"producer": {"run_id": "a", "stage_id": "stage-000"}},
            resolved_plan_descriptor="resolved_fem_nep_plan.json",
            resolved_plan_sha256=hashlib.sha256(b"{}").hexdigest(),
        )
        with tempfile.TemporaryDirectory() as temp:
            root = Path(temp)
            out = root / "artifacts" / "dispersive_nep"
            out.mkdir(parents=True)
            (out / data["resolved_plan_descriptor"]).write_bytes(b"{}")

            def check(manifest: dict, result: dict) -> int:
                (root / "fullmag-run.json").write_text(json.dumps(manifest), encoding="utf-8")
                (out / "spectrum.json").write_text(json.dumps(result), encoding="utf-8")
                return check_nep_session(root)

            self.assertEqual(check(run, data), 1)
            for key, value in (
                ("engine_id", None), ("engine_id", "fem_eigen_cpu_baseline"),
                ("worker", ""), ("device", "gpu"), ("fallback", {}), ("precision", "single"),
            ):
                corrupt = dict(run, resolved={**resolved, key: value})
                with self.subTest(key=key, value=value), self.assertRaises(AssertionError):
                    check(corrupt, data)
            for changes in (
                {"resolved_engine": "fem_cpu_native"}, {"state": "running"},
                {"equilibrium": {"producer": {"run_id": "b", "stage_id": "stage-000"}}},
            ):
                with self.subTest(changes=changes), self.assertRaises(AssertionError):
                    check(run, dict(data, **changes))

    def test_nep_rejects_bad_modes_even_with_valid_flags(self) -> None:
        good = spectrum()
        check_nep_certificates(good, gamma_sector=False)
        with self.assertRaises(AssertionError):
            check_nep_certificates(good, gamma_sector=True)
        good["modes"][0]["certificate_flags"] = 0x3F
        check_nep_certificates(good, gamma_sector=True)
        for key, bad in [
            ("mode_index", 1),
            ("certificate_flags", 0x3F),
            ("schur_backward_error", -1.0e-16),
            ("acoustic_backward_error", -1.0),
            ("max_block_residual", -10.0),
            ("max_block_residual", False),
            ("max_block_residual", math.nan),
            ("acoustic_pole_separation", math.inf),
            ("acoustic_pole_separation", 1.0e-12),
            ("frequency_hz", 1.1e9),
            ("decay_rate_per_s", -1.0e5),
            ("magnetic_participation", 1.01),
            ("magnetic_participation", 0.01),
        ]:
            with self.subTest(key=key, bad=bad), self.assertRaises(AssertionError):
                invalid = spectrum()
                invalid["modes"][0][key] = bad
                check_nep_certificates(invalid, gamma_sector=False)

    def test_nep_rejects_bad_stage_metadata_and_nonpassive_modes(self) -> None:
        for key, bad in [
            ("candidate_count", 1),
            ("rejected_candidate_count", -1),
            ("equilibrium_rms_relative_torque", 2.0e-6),
            ("equilibrium_max_torque_a_per_m", -1.0),
            ("equilibrium_rms_torque_a_per_m", math.inf),
            ("evolution_convention", "exp(-i*omega*t)"),
        ]:
            with self.subTest(key=key, bad=bad), self.assertRaises(AssertionError):
                check_nep_certificates({**spectrum(), key: bad}, gamma_sector=False)
        data = spectrum()
        mode = data["modes"][0]
        mode["omega_rad_s"][1] = mode["decay_rate_per_s"] = -0.02
        with self.assertRaises(AssertionError):
            check_nep_certificates(data, gamma_sector=False)

    def test_nep_caps_descriptor_residual_and_honors_tighter_input(self) -> None:
        for tol, residual in [(1.0e-4, 2.0e-8), (1.0e-10, 2.0e-10)]:
            data = spectrum()
            data["parameters"]["backward_error_tol"] = tol
            data["modes"][0].update(schur_backward_error=0.0, max_block_residual=residual)
            with self.subTest(tol=tol), self.assertRaises(AssertionError):
                check_nep_certificates(data, gamma_sector=False)

    def test_plan_digest_preserves_fp64_tokens_and_string_whitespace(self) -> None:
        canonical = rb'{"name":"a \"b c\"","x":1e-8}'
        record = {
            "resolved_plan_descriptor": "resolved_fem_nep_plan.json",
            "resolved_plan_sha256": hashlib.sha256(canonical).hexdigest(),
        }
        with tempfile.TemporaryDirectory() as temp:
            path = Path(temp) / record["resolved_plan_descriptor"]
            for raw in (canonical, canonical.replace(b":", b":\n  ")):
                path.write_bytes(raw)
                self.assertEqual(read_nep_plan(path.parent, record)["x"], 1.0e-8)
            path.write_bytes(canonical.replace(b"b c", b"bc"))
            with self.assertRaises(AssertionError):
                read_nep_plan(path.parent, record)

    def test_hybrid_gap_rejects_repeated_and_unresolved_modes(self) -> None:
        expected = (7.66e9 + 1e5j, 7.69e9 + 1e5j)
        check_hybrid_gap(list(expected), expected)
        for actual in [
            [expected[0]] * 2,
            [expected[0] + 3.0e6, expected[1] - 3.0e6],
            [expected[0] + 9.0e6, expected[1] + 9.0e6],
        ]:
            with self.subTest(actual=actual), self.assertRaises(AssertionError):
                check_hybrid_gap(actual, expected)

    def test_slab_integral_checks_complex_displacements_against_signed_k(self) -> None:
        nodes = [[45e-9 * (i & 1), 45e-9 * ((i >> 1) & 1), 16e-9 * (i >> 2)] for i in range(8)]
        ids = [node for x, y, _ in itertools.permutations([1, 2, 4]) for node in (0, x, x + y, 7)]
        plan = {
            "mesh": {
                "nodes": nodes,
                "cells": {"types": ["tet4"] * 6, "nodes": ids, "offsets": list(range(0, 25, 4))},
                "periodic_node_pairs": [{"node_a": 0, "node_b": 1}],
            },
            "object_segments": [{"object_id": "elastic-slab", "element_start": 0, "element_count": 6}],
        }
        k = [1.0, 0.0, 0.0]
        record = {
            "mode_fields": "mode_fields.zarr",
            "modes": [{"mode_index": 0, "omega_rad_s": [2.0, 0.03]}],
            "parameters": {"k_vector": k},
        }
        attrs = {
            "complex_layout": "re_im", "node_count": 8, "k_vector_rad_per_m": k,
            "spatial_representation": "periodic_bloch_envelope",
            "tangent_q": {"shape": [8, 2, 2], "offset": 0, "unit": "1"},
            "displacement_u": {"shape": [8, 3, 2], "offset": 32, "unit": "m"},
        }
        meta = {
            "chunks": [1, 80], "shape": [1, 80], "dtype": "<f8", "order": "C",
            "compressor": None, "filters": None, "dimension_separator": ".",
        }
        with tempfile.TemporaryDirectory() as temp:
            store = Path(temp) / record["mode_fields"]
            store.mkdir()
            (store / ".zattrs").write_text(json.dumps(attrs))
            (store / ".zarray").write_text(json.dumps(meta))
            lam = -0.03 + 2.0j
            ux = 1j / (1.0 + lam * (lam + 0.1))

            def verify(displacement: complex, seam: float = 0.0) -> None:
                q = [1.0, 0.0, 0.0, -1.0] * 8
                u = [displacement.real, displacement.imag, 0.0, 0.0, 0.0, 0.0] * 8
                u[2] += seam
                (store / "0.0").write_bytes(struct.pack("<80d", *q, *u))
                check_slab_fields(store.parent, record, plan, rho=1.0, eta=0.1, c11=1.0, b1=1.0)

            verify(ux)
            with self.assertRaisesRegex(AssertionError, "longitudinal"):
                verify(-ux)
            with self.assertRaisesRegex(AssertionError, "discontinuous"):
                verify(ux, seam=0.1)

    def test_frc_history_validates_unselected_rows_and_rebuilds_fold_brackets(self) -> None:
        frequencies = [8.0, 7.0, 5.0, 6.0, 4.0]
        rows = [{
            "index": i, "angular_frequency_rad_s": math.tau * frequency, "frequency_hz": frequency,
            "frequency_direction": [0, -1, -1, 1, -1][i],
            "point_kind": ["first_fixed_frequency", "second_fixed_frequency"][i] if i < 2 else "palc_corrector",
            "cumulative_arclength": 0.125 * i, "accepted_arc_step": 0.0 if i < 2 else 0.125,
            "field_array": f"stages/stage_{i:04d}_orbit/fields/m",
            "projected_residual": 1.0e-12, "relative_llg_residual": 2.0e-11,
        } for i, frequency in enumerate(frequencies)]
        drive = {
            "frequency_start_hz": 8.0, "frequency_stop_hz": 4.5,
            "continuation": {"min_arc_step": 0.01, "max_arc_step": 0.125,
                             "max_steps": 8, "newton_rtol": 1.0e-10},
        }
        manifest = {
            "point_count": 5, "max_relative_llg_residual": 2.0e-11,
            "provenance": {"parameters": {"driven_response": drive, "llg_residual_rtol": 1.0e-8}},
            "fold_brackets": [
                {"kind": "minimum_frequency", "point_indices": [1, 2, 3],
                 "arclength_bounds": [0.125, 0.375], "frequencies_hz": [7.0, 5.0, 6.0],
                 "frequency_envelope_hz": [5.0, 7.0]},
                {"kind": "maximum_frequency", "point_indices": [2, 3, 4],
                 "arclength_bounds": [0.25, 0.5], "frequencies_hz": [5.0, 6.0, 4.0],
                 "frequency_envelope_hz": [4.0, 6.0]},
            ],
        }
        check_branch_history(manifest, rows)
        for key, bad in [
            ("field_array", rows[1]["field_array"]), ("frequency_direction", 1),
            ("cumulative_arclength", 0.0), ("accepted_arc_step", 0.02),
            ("relative_llg_residual", 0.2), ("projected_residual", float("nan")),
        ]:
            with self.subTest(key=key), self.assertRaises(AssertionError):
                corrupt = rows.copy()
                corrupt[2] = {**rows[2], key: bad}
                check_branch_history(manifest, corrupt)
        for key, bad in [
            ("point_count", 4), ("max_relative_llg_residual", 0.0),
            ("fold_brackets", manifest["fold_brackets"][:1]),
        ]:
            with self.subTest(key=key), self.assertRaises(AssertionError):
                check_branch_history({**manifest, key: bad}, rows)

    def test_all_six_forced_multipliers_must_be_leading_and_distinct_by_index(self) -> None:
        # Keep the leading pair and the growth certificate intact, but
        # replace the third pair with a copy or with a genuine lower mode.
        spectrum = [complex(r, s * 0.1) for r in (0.95, 0.6, 0.55, 0.45) for s in (-1, 1)]
        leading = spectrum[:6]
        self.assertEqual(check_leading_multipliers(leading[::-1], spectrum), 0.0)
        for replacement in (spectrum[2:4], spectrum[6:], [0.54 + 0.1j, 0.54 - 0.1j]):
            with self.subTest(replacement=replacement), self.assertRaises(AssertionError):
                check_leading_multipliers(leading[:4] + replacement, spectrum)
        # Equality of values is legitimate if their multiplicity is physical.
        doublet = spectrum[:4] + spectrum[2:4]
        self.assertEqual(check_leading_multipliers(doublet, doublet), 0.0)

    def test_hill_certificates_distinguish_fixed_q_and_forced_response(self) -> None:
        base = {
            "max_backward_error": 0.0,
            "orbit_relative_gilbert_residual": 1.0e-8,
            "spectrum_refinement_relative_error": 1.0e-5,
            "maximum_outer_harmonic_fraction": 1.0e-3,
            "hill_harmonics": 3,
            "refinement_hill_harmonics": 4,
            "active_node_count": 1,
            "complex_matrix_dimension": 18,
            "operator_phase_count": 25,
            "field_evaluations": 475,
            "exponents_per_s": [[0.0, -math.pi], [0.0, 0.0]],
            "multipliers": [[-1.0, 0.0], [1.0, 0.0]],
            "max_growth_per_s": 0.0,
            "growth_sign_resolution_per_s": math.tau * (1.0e-8 + 1.0e-5),
            "leading_exponent_sign": "near_neutral",
        }
        forced = dict(base, replica_shift_relative_error=1.0e-5, field_evaluations=125)
        gamma = dict(base, goldstone_multiplier_distance=0.0)

        def verify(row: dict, temporal: bool, neutral: bool, reduced: int | None = None) -> None:
            check_hill_certificates(
                row, temporal_replicas=temporal, goldstone=neutral, omega=math.tau,
                num_exponents=2, saved_phases=24, reduced_nodes=reduced,
            )

        verify(base, False, False)
        verify(dict(base, field_evaluations=825), False, False)  # v1 separate K/K+1
        verify(forced, True, False)
        shifted = [[0.0, math.pi], [0.0, 0.0]]
        verify(dict(base, exponents_per_s=shifted), False, False)
        with self.assertRaisesRegex(AssertionError, "principal"):
            verify(dict(forced, exponents_per_s=shifted), True, False)
        verify(dict(forced, active_node_count=2), True, False, 1)
        verify(gamma, False, True)
        with self.assertRaisesRegex(AssertionError, "Goldstone"):
            verify(dict(gamma, goldstone_multiplier_distance=1.0e-6), False, True)
        # Both requested lines can come from other sidebands. Neither an
        # exact unit multiplier at mu=i*omega nor a growing mode rules out
        # an omitted phase direction in the central band.
        outside = dict(gamma, goldstone_multiplier_distance=1.0e-7,
                       exponents_per_s=[[0.0, math.tau], [0.0, math.pi]],
                       multipliers=[[1.0, 0.0], [-1.0, 0.0]])
        verify(outside, False, True)
        with self.assertRaisesRegex(AssertionError, "Goldstone"):
            verify(dict(outside, exponents_per_s=[[0.0, math.tau], [-0.5, 0.0]],
                        multipliers=[[1.0, 0.0], [math.exp(-0.5), 0.0]]), False, True)
        # A complete HBM spectrum must include the certified phase line.
        with self.assertRaisesRegex(AssertionError, "Goldstone"):
            verify(dict(forced, goldstone_multiplier_distance=0.0,
                        exponents_per_s=[[0.0, -math.pi], [0.0, math.pi / 2]],
                        multipliers=[[-1.0, 0.0], [0.0, 1.0]]), True, True)
        for data, replicas, goldstone in [(forced, True, False), (gamma, False, True)]:
            for field in data:
                with self.subTest(field=field), self.assertRaises(AssertionError):
                    verify({**data, field: -1}, replicas, goldstone)
            with self.assertRaises(AssertionError):
                verify(data, False, False)
            with self.assertRaises(AssertionError):
                verify(base, replicas, goldstone)
        for key, bad in [
            ("complex_matrix_dimension", 16),
            ("operator_phase_count", 17),
            ("field_evaluations", 475.0),
            ("field_evaluations", 824),
            ("active_node_count", True),
            ("multipliers", [[1.0, 0.0], [1.0, 0.0]]),
            ("multipliers", [[-1.0, 0.0], [1.0, False]]),
            ("exponents_per_s", [[0.0, math.pi]]),
            ("exponents_per_s", [[0.0, math.pi], [1.0e4, 0.0]]),
            ("max_growth_per_s", 1.0),
            ("growth_sign_resolution_per_s", 0.0),
            ("leading_exponent_sign", "positive"),
        ]:
            with self.subTest(key=key, bad=bad), self.assertRaises(AssertionError):
                verify({**base, key: bad}, False, False)


    def test_gpu_2a_hill_work_requires_matching_strict_fp64_receipt(self) -> None:
        omega = math.tau
        analysis = {
            "max_backward_error": 0.0,
            "orbit_relative_gilbert_residual": 0.0,
            "spectrum_refinement_relative_error": 0.0,
            "maximum_outer_harmonic_fraction": 0.0,
            "replica_shift_relative_error": 0.0,
            "goldstone_multiplier_distance": 0.0,
            "hill_harmonics": 9,
            "refinement_hill_harmonics": 10,
            "active_node_count": 14,
            "complex_matrix_dimension": 588,
            "operator_phase_count": 41,
            "field_evaluations": 41 * (1 + 28),
            "exponents_per_s": [[-1.0, 0.0], [0.0, 0.0]],
            "multipliers": [[math.exp(-1.0), 0.0], [1.0, 0.0]],
            "max_growth_per_s": 0.0,
            "growth_sign_resolution_per_s": omega * 1.0e-8,
            "leading_exponent_sign": "near_neutral",
        }
        uuid = "0123456789abcdef0123456789abcdef"
        execution = {
            "requested_execution": {"device": "gpu", "precision": "double", "mode": "strict"},
            "resolved_execution": {
                "backend": "fem",
                "device": "gpu",
                "precision": "double",
                "executor": "mfem_cuda_fourier_hill_v1",
                "linear_solver": "cusolverDnXgeev",
                "linear_solver_execution": "cuda_with_host_workspace",
                "host_solver_fallback": False,
                "device_ordinal": 0,
                "compute_capability": [8, 6],
                "device_uuid": uuid,
                "fallback": None,
            },
            "receipt": {
                "abi_version": 1,
                "struct_size": 128,
                "precision": "double",
                "compute_major": 8,
                "compute_minor": 6,
                "device_ordinal": 0,
                "device_uuid": uuid,
                "kernel_count": 1,
                "linear_solve_count": 2,
                "h2d_bytes": 0,
                "d2h_bytes": 0,
                "peak_workspace_bytes": 0,
                "fallback_count": 0,
                "preparation_seconds": 0.0,
                "assembly_seconds": 0.0,
                "iteration_seconds": 0.0,
                "linear_solve_seconds": 0.0,
                "total_seconds": 1.0,
            },
        }
        row = {"analysis": dict(analysis), "execution": execution}
        common = {
            "temporal_replicas": True,
            "goldstone": True,
            "omega": omega,
            "num_exponents": 2,
            "saved_phases": 24,
        }

        check_hill_certificates(
            analysis, **common, expected_device="gpu", execution_row=row
        )
        with self.assertRaisesRegex(AssertionError, "execution row"):
            check_hill_certificates(analysis, **common, expected_device="gpu")

        mutations = [
            ("CPU route", lambda bad: bad["execution"]["resolved_execution"].update(device="cpu")),
            ("wrong executor", lambda bad: bad["execution"]["resolved_execution"].update(executor="cpu_hill")),
            ("wrong solver", lambda bad: bad["execution"]["resolved_execution"].update(linear_solver="lapack_zgeev")),
            ("wrong ABI", lambda bad: bad["execution"]["receipt"].update(abi_version=2)),
            ("wrong ABI size", lambda bad: bad["execution"]["receipt"].update(struct_size=64)),
            ("detached analysis", lambda bad: bad["analysis"].update(field_evaluations=2337)),
            ("CPU work formula", lambda bad: bad["analysis"].update(field_evaluations=41 * (1 + 2 * 28))),
        ]
        for label, mutate in mutations:
            with self.subTest(label=label):
                bad = json.loads(json.dumps(row))
                mutate(bad)
                with self.assertRaises(AssertionError):
                    check_hill_certificates(
                        analysis, **common, expected_device="gpu", execution_row=bad
                    )

        large_analysis = {
            **analysis,
            "hill_harmonics": 30,
            "refinement_hill_harmonics": 31,
            "active_node_count": 20,
            "complex_matrix_dimension": 40 * 63,
            "operator_phase_count": 125,
            "field_evaluations": 125 * (1 + 40),
        }
        large_row = json.loads(json.dumps(row))
        large_row["analysis"] = large_analysis
        large_common = {**common, "saved_phases": 62}
        check_hill_certificates(
            large_analysis,
            **large_common,
            expected_device="gpu",
            execution_row=large_row,
        )

        with self.assertRaisesRegex(AssertionError, "dimension"):
            check_hill_certificates(analysis, **common)

    def test_gpu_2b_hill_accepts_no_goldstone_and_periodic_demag_work(self) -> None:
        phases = 33
        independent_nodes = 25
        tangent_dof = 2 * independent_nodes
        work = phases * (1 + tangent_dof)
        analysis = {
            "max_backward_error": 0.0,
            "orbit_relative_gilbert_residual": 0.0,
            "spectrum_refinement_relative_error": 0.0,
            "maximum_outer_harmonic_fraction": 0.0,
            "replica_shift_relative_error": 0.0,
            "goldstone_multiplier_distance": None,
            "hill_harmonics": 3,
            "refinement_hill_harmonics": 4,
            "active_node_count": 30,
            "complex_matrix_dimension": 450,
            "operator_phase_count": phases,
            "field_evaluations": work,
            "exponents_per_s": [[-1.0, 0.0], [0.0, 0.0]],
            "multipliers": [[math.exp(-1.0), 0.0], [1.0, 0.0]],
            "max_growth_per_s": 0.0,
            "growth_sign_resolution_per_s": math.tau * 1.0e-8,
            "leading_exponent_sign": "near_neutral",
        }
        uuid = "0123456789abcdef0123456789abcdef"

        def make_row(executor: str, solves: int) -> dict:
            return {
                "analysis": dict(analysis),
                "execution": {
                    "requested_execution": {"device": "gpu", "precision": "double", "mode": "strict"},
                    "resolved_execution": {
                        "backend": "fem",
                        "device": "gpu",
                        "precision": "double",
                        "executor": executor,
                        "linear_solver": "cusolverDnXgeev",
                        "linear_solver_execution": "cuda_with_host_workspace",
                        "host_solver_fallback": False,
                        "device_ordinal": 0,
                        "compute_capability": [8, 6],
                        "device_uuid": uuid,
                        "fallback": None,
                    },
                    "receipt": {
                        "abi_version": 1,
                        "struct_size": 128,
                        "precision": "double",
                        "compute_major": 8,
                        "compute_minor": 6,
                        "device_ordinal": 0,
                        "device_uuid": uuid,
                        "kernel_count": 1,
                        "linear_solve_count": solves,
                        "h2d_bytes": 0,
                        "d2h_bytes": 0,
                        "peak_workspace_bytes": 0,
                        "fallback_count": 0,
                        "preparation_seconds": 0.0,
                        "assembly_seconds": 0.0,
                        "iteration_seconds": 0.0,
                        "linear_solve_seconds": 0.0,
                        "total_seconds": 1.0,
                    },
                },
            }

        common = {
            "temporal_replicas": True,
            "goldstone": False,
            "omega": math.tau,
            "num_exponents": 2,
            "saved_phases": 32,
            "reduced_nodes": independent_nodes,
            "expected_device": "gpu",
        }
        with self.assertRaisesRegex(AssertionError, "incorrect GPU Hill executor"):
            check_hill_certificates(
                analysis,
                **common,
                expected_executor="mfem_cuda_fourier_hill_v1",
                execution_row=make_row("mfem_cuda_fourier_hill_v1", 2),
            )
        check_hill_certificates(
            analysis,
            **common,
            expected_executor="mfem_cuda_periodic_fourier_hill_v1",
            execution_row=make_row("mfem_cuda_periodic_fourier_hill_v1", 2),
        )
        check_hill_certificates(
            analysis,
            **common,
            expected_executor="mfem_cuda_periodic_fourier_hill_v1",
            uses_periodic_bloch_demag=True,
            execution_row=make_row("mfem_cuda_periodic_fourier_hill_v1", 2 + work),
        )

        bad_receipt = make_row("mfem_cuda_periodic_fourier_hill_v1", 2)
        with self.assertRaises(AssertionError):
            check_hill_certificates(
                analysis,
                **common,
                expected_executor="mfem_cuda_periodic_fourier_hill_v1",
                uses_periodic_bloch_demag=True,
                execution_row=bad_receipt,
            )
        cpu_substitution = make_row("mfem_cuda_periodic_fourier_hill_v1", 2 + work)
        cpu_substitution["execution"]["resolved_execution"]["device"] = "cpu"
        with self.assertRaises(AssertionError):
            check_hill_certificates(
                analysis,
                **common,
                expected_executor="mfem_cuda_periodic_fourier_hill_v1",
                uses_periodic_bloch_demag=True,
                execution_row=cpu_substitution,
            )
        wrong_phase = json.loads(json.dumps(make_row("mfem_cuda_periodic_fourier_hill_v1", 2)))
        wrong_phase["analysis"]["multipliers"][0] = [0.0, math.exp(-1.0)]
        with self.assertRaises(AssertionError):
            check_hill_certificates(
                analysis,
                **common,
                expected_executor="mfem_cuda_periodic_fourier_hill_v1",
                execution_row=wrong_phase,
            )


if __name__ == "__main__":
    unittest.main()
