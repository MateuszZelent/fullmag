from __future__ import annotations

import cmath
import json
import math
from pathlib import Path

import numpy as np
import pytest

from fullmag.analysis import (
    floquet_stability_crossings,
    lighthill_sideband_growth,
    suhl_pair_threshold,
)


@pytest.mark.parametrize("curvature,kerr", [(2.5e-6, -6.0e9), (-2.5e-6, 6.0e9), (2.5e-6, 6.0e9)])
def test_lighthill_growth_matches_envelope_eigenvalues(curvature, kerr):
    action = 0.02
    # The exact neutral Jordan block at q=0 is checked analytically below.
    for q in (-2.0e7, -1.0e6, 1.0e6, 2.0e7):
        kinetic = curvature * q**2 / 2.0
        shift = kerr * action
        # The conjugate-sideband frequency matrix in the rotating frame.
        generator = 1j * np.asarray([[kinetic + shift, shift], [-shift, -kinetic - shift]])
        expected = max(0.0, np.linalg.eigvals(generator).real.max())
        actual = lighthill_sideband_growth(
            frequency_curvature_rad_m2_per_s=curvature,
            kerr_coefficient_rad_per_s=kerr,
            action=action,
            q_rad_per_m=q,
        )
        assert actual == pytest.approx(expected, rel=1e-12, abs=1e-7)


def test_lighthill_growth_has_finite_band_and_expected_maximum():
    options = dict(
        frequency_curvature_rad_m2_per_s=0.5,
        kerr_coefficient_rad_per_s=-8.0,
        action=0.25,
    )
    assert lighthill_sideband_growth(q_rad_per_m=0, **options) == 0.0
    assert lighthill_sideband_growth(q_rad_per_m=4, **options) == 0.0
    assert lighthill_sideband_growth(q_rad_per_m=4.1, **options) == 0.0
    assert lighthill_sideband_growth(q_rad_per_m=math.sqrt(8), **options) == pytest.approx(2.0)


def test_lighthill_growth_preserves_zero_action_and_rejects_invalid_input():
    options = dict(
        frequency_curvature_rad_m2_per_s=1.0,
        kerr_coefficient_rad_per_s=-2.0,
        action=0.0,
        q_rad_per_m=1.0,
    )
    assert lighthill_sideband_growth(**options) == 0.0
    with pytest.raises(ValueError, match="action"):
        lighthill_sideband_growth(**(options | {"action": -1.0}))
    with pytest.raises(ValueError, match="finite"):
        lighthill_sideband_growth(**(options | {"q_rad_per_m": math.inf}))


@pytest.mark.parametrize("axis,expect_growth", [(0, True), (1, False)])
def test_lighthill_on_in_plane_film_uses_finite_amplitude_kerr_slope(axis, expect_growth):
    from fullmag.analysis.kerr_bloch import QuadraticMicromagneticModel, compute_kerr_bloch
    from fullmag.analysis.nonlinear_eigenmodes import solve_conservative_orbit
    from fullmag.analysis.nonlinear_spin_wave_film import LayeredFilmField

    mu0 = 4e-7 * math.pi
    ms, exchange, gamma, field_bias = 140e3, 3.7e-12, 2.211e5, 80e3
    thickness, area, action = 60e-9, 1e-16, 2e-5
    k, step = 1e7, 4e4
    m0 = np.eye(3)[axis]
    bias = field_bias * m0

    def film_factor(wavenumber):
        x = abs(wavenumber) * thickness
        return 0.0 if x == 0.0 else 1.0 + math.expm1(-x) / x

    def demag_tensor(wavenumber):
        factor = film_factor(wavenumber)
        return np.diag((factor, 0.0, 1.0 - factor))

    def kittel_frequency(wavenumber):
        stiffness = field_bias + 2 * exchange * wavenumber**2 / (mu0 * ms)
        dipole = ms * film_factor(wavenumber)
        in_plane = stiffness + (dipole if axis == 1 else 0.0)
        normal = stiffness + ms - dipole
        return gamma * math.sqrt(in_plane * normal)

    model = QuadraticMicromagneticModel(
        saturation_magnetization_a_per_m=ms,
        volume_m3=thickness * area,
        gamma0_m_per_a_s=gamma,
        bias_field_a_per_m=bias,
        exchange_stiffness_j_per_m=exchange,
        demag_tensor=demag_tensor,
    )
    kerr = compute_kerr_bloch(model, equilibrium_m=m0, k_rad_per_m=k)
    frequency = kittel_frequency(k)
    curvature = (kittel_frequency(k - step) - 2 * frequency + kittel_frequency(k + step)) / step**2
    assert kerr.angular_frequency_rad_s == pytest.approx(frequency, rel=1e-14)
    assert (curvature * kerr.kerr_coefficient_rad_s < 0.0) is expect_growth

    e1 = np.eye(3)[1 - axis]
    e2 = np.cross(m0, e1)
    phases = 2 * np.pi * np.arange(64) / 64
    q = 2 * np.sqrt(action) * np.real(np.exp(1j * phases[:, None]) * kerr.mode)
    norm_squared = np.sum(q**2, axis=1, keepdims=True)
    seed = (
        (1 - norm_squared / 2) * m0
        + np.sqrt(1 - norm_squared / 4) * (q[:, :1] * e1 + q[:, 1:] * e2)
    )
    field = LayeredFilmField(
        [[0.0, thickness]], ms, k_rad_per_m=(k, 0.0),
        bias_a_per_m=bias, exchange_j_per_m=exchange,
    )
    orbit = solve_conservative_orbit(
        field, seed[:, None, :], reference_m=m0[None, :], gamma0_m_per_a_s=gamma,
        spin_action_j_s=field.spin_action_j_s(area, gamma),
        frequency_seed_rad_s=kerr.frequency_at_action(action),
        action_j_s=action * kerr.action_normalization_j_s, harmonics=5,
    )
    slope = (orbit.angular_frequency_rad_s - frequency) / action
    assert orbit.relative_llg_residual < 1e-9
    assert slope == pytest.approx(kerr.kerr_coefficient_rad_s, rel=2e-5)
    growth = lighthill_sideband_growth(
        frequency_curvature_rad_m2_per_s=curvature,
        kerr_coefficient_rad_per_s=kerr.kerr_coefficient_rad_s,
        action=action,
        q_rad_per_m=1e4,
    )
    assert (growth > 0.0) is expect_growth


def pair_growth(
    order: int, action: float, damping_1: float, damping_2: float,
    detuning: float, coupling: complex,
) -> float:
    """Independent eigenvalues from the quadratic characteristic equation."""
    a = -damping_1 + 0.5j * detuning
    d = -damping_2 - 0.5j * detuning
    offdiag = coupling * action ** (order / 2)
    trace = a + d
    determinant = a * d - offdiag * offdiag.conjugate()
    discriminant = cmath.sqrt(trace * trace - 4 * determinant)
    return max(((trace + sign * discriminant) / 2).real for sign in (-1, 1))


@pytest.mark.parametrize("order", [1, 2])
@pytest.mark.parametrize("detuning", [-4.3, 0.0, 3.2])
def test_suhl_pair_threshold_matches_asymmetric_eigenvalues(order, detuning):
    damping_1, damping_2, coupling = 1.7, 0.54, 0.8 - 1.2j
    threshold = suhl_pair_threshold(
        order=order,
        damping_1_per_s=damping_1,
        damping_2_per_s=damping_2,
        detuning_rad_s=detuning,
        coupling_per_s=coupling,
    )
    assert pair_growth(order, threshold, damping_1, damping_2, detuning, coupling) == pytest.approx(
        0.0, abs=1.0e-13
    )
    assert pair_growth(order, 0.99 * threshold, damping_1, damping_2, detuning, coupling) < 0
    assert pair_growth(order, 1.01 * threshold, damping_1, damping_2, detuning, coupling) > 0


def test_second_order_cross_kerr_can_open_and_close_instability_window():
    inputs = dict(
        order=2,
        damping_1_per_s=1.0,
        damping_2_per_s=1.0,
        detuning_rad_s=8.0,
        coupling_per_s=1.0,
        detuning_slope_rad_s=-4.0,
    )
    root = suhl_pair_threshold(**inputs)
    assert pair_growth(2, root, 1.0, 1.0, 8.0 - 4.0 * root, 1.0) == pytest.approx(0.0)
    assert pair_growth(2, 0.99 * root, 1.0, 1.0, 8.0 - 4.0 * 0.99 * root, 1.0) < 0.0
    assert pair_growth(2, 1.01 * root, 1.0, 1.0, 8.0 - 4.0 * 1.01 * root, 1.0) > 0.0
    assert pair_growth(2, 10.0, 1.0, 1.0, 8.0 - 4.0 * 10.0, 1.0) < 0.0
    assert math.isinf(suhl_pair_threshold(**(inputs | {"detuning_slope_rad_s": 4.0})))
    assert math.isinf(suhl_pair_threshold(**(inputs | {"coupling_per_s": 0j})))
    assert suhl_pair_threshold(**(inputs | {"detuning_slope_rad_s": -2.0})) == pytest.approx(17 / 8)


def test_second_order_isolated_neutral_tangency_has_no_growing_interval():
    # F(p) = -p² + 10p - 25 using damping 3, detuning 8 and
    # slope -2.5 makes the maximum neutral when the coupling is 0.75.
    assert math.isinf(suhl_pair_threshold(
        order=2, damping_1_per_s=3.0, damping_2_per_s=3.0,
        detuning_rad_s=8.0, coupling_per_s=0.75, detuning_slope_rad_s=-2.5,
    ))


@pytest.mark.parametrize(
    "bad",
    [
        {"order": 3},
        {"damping_1_per_s": 0},
        {"detuning_rad_s": math.nan},
        {"coupling_per_s": complex(0, math.inf)},
        {"detuning_slope_rad_s": -0.5},
    ],
)
def test_invalid_pair_input_fails_closed(bad):
    options = dict(order=1, damping_1_per_s=1, damping_2_per_s=2,
                   detuning_rad_s=0, coupling_per_s=1)
    with pytest.raises(ValueError):
        suhl_pair_threshold(**(options | bad))


def _write_rows(folder, records):
    (folder / "spectra.jsonl").write_text(
        "".join(json.dumps(row) + "\n" for row in records), encoding="utf-8"
    )


def write_test_spectra(folder: Path, *, source_orbit_kind: str = "driven_frc") -> list[dict]:
    q_grid = [[0.0, 0.0, 0.0], [1.0, 0.0, 0.0], [-1.0, 0.0, 0.0]]
    records = []
    for index, frequency, signs in [
        (2, 3e9, [-2000.0, -3000.0, -2000.0]),
        (8, 4e9, [-20.0, 3000.0, -2000.0]),
        (10, 3e9, [3000.0, 4000.0, -3000.0]),
        (19, 2e9, [-2000.0, 5000.0, -4000.0]),
    ]:
        for q, growth in zip(q_grid, signs, strict=True):
            record = {
                "source_point_index": index,
                "source_point_certificate_sha256": f"{index:064x}",
                "source_phase_samples_sha256": f"{2 * index:064x}",
                "modulation_q_rad_per_m": q,
                "pump_angular_frequency_rad_s": frequency,
                "analysis": {
                    "exponents_per_s": [[growth, 0.0], [growth - 10.0, 0.0]],
                    "multipliers": [
                        [math.exp(growth * math.tau / frequency), 0.0],
                        [math.exp((growth - 10.0) * math.tau / frequency), 0.0],
                    ],
                    "max_growth_per_s": growth,
                    "growth_sign_resolution_per_s": frequency * 1.0e-8,
                    "leading_exponent_sign": (
                        "positive"
                        if growth > frequency * 1.0e-8
                        else "negative"
                        if growth < -frequency * 1.0e-8
                        else "near_neutral"
                    ),
                    "max_backward_error": 0.0,
                    "orbit_relative_gilbert_residual": 0.0,
                    "spectrum_refinement_relative_error": 0.0,
                    "maximum_outer_harmonic_fraction": 0.0,
                    "active_node_count": 3,
                    "complex_matrix_dimension": 54,
                    "goldstone_multiplier_distance": None,
                },
            }
            if source_orbit_kind != "tw_bloch_s2_conservative_nnm":
                record["analysis"]["replica_shift_relative_error"] = 0.0
            if q[0] == 0.0 and source_orbit_kind in {
                "conservative_nnm", "tw_bloch_s2_conservative_nnm"
            }:
                analysis = record["analysis"]
                analysis["exponents_per_s"][1] = [0.0, 0.0]
                analysis["multipliers"][1] = [1.0, 0.0]
                analysis["max_growth_per_s"] = max(growth, 0.0)
                analysis["leading_exponent_sign"] = (
                    "positive" if growth > frequency * 1.0e-8 else "near_neutral"
                )
                analysis["goldstone_multiplier_distance"] = 0.0
            records.append(record)
    manifest = {
        "schema_version": "fullmag.floquet_stability.v1", "state": "completed",
        "sample_count": len(records), "spectra": "spectra.jsonl",
        "source_orbit_stage_id": "frc", "source_orbit_kind": source_orbit_kind,
        "goldstone_policy": "autonomous_source_only", "source_physics_sha256": "1" * 64,
        "parameters": {
            "modulation_q_grid": q_grid,
            "num_exponents": 2,
            "goldstone_multiplier_tol": 1.0e-6,
        },
    }
    if source_orbit_kind != "tw_bloch_s2_conservative_nnm":
        manifest["source_orbit_parameters"] = {"llg_residual_rtol": 1.0e-8}
    (folder / "manifest.json").write_text(json.dumps(manifest), encoding="utf-8")
    (folder / "spectra.jsonl").write_text(
        "".join(json.dumps(record) + "\n" for record in reversed(records)), encoding="utf-8"
    )
    return records


def test_crossings_preserve_arc_order_and_signed_q(tmp_path):
    write_test_spectra(tmp_path)
    crossings = floquet_stability_crossings(tmp_path)
    assert [
        (event.modulation_q_rad_per_m[0], event.before.point_index, event.after.point_index)
        for event in crossings
    ] == [(0.0, 2, 10), (0.0, 10, 19), (1.0, 2, 8)]
    assert crossings[1].before.pump_angular_frequency_rad_s > crossings[1].after.pump_angular_frequency_rad_s
    assert crossings[1].before.leading_exponent_sign == "positive"
    assert crossings[1].after.leading_exponent_sign == "negative"
    assert crossings[1].after.point_certificate_sha256 == f"{19:064x}"
    assert crossings[1].source_physics_sha256 == "1" * 64


def test_missing_sector_and_invalid_certificate_fail_closed(tmp_path):
    records = write_test_spectra(tmp_path)
    manifest_path = tmp_path / "manifest.json"
    manifest = json.loads(manifest_path.read_text(encoding="utf-8"))
    manifest["sample_count"] -= 1
    manifest_path.write_text(json.dumps(manifest), encoding="utf-8")
    spectra = tmp_path / "spectra.jsonl"
    spectra.write_text("".join(json.dumps(record) + "\n" for record in records[:-1]), encoding="utf-8")
    with pytest.raises(ValueError, match="sectors"):
        floquet_stability_crossings(tmp_path)
    records = write_test_spectra(tmp_path)
    records[0]["analysis"]["leading_exponent_sign"] = "positive"
    spectra.write_text("".join(json.dumps(record) + "\n" for record in records), encoding="utf-8")
    with pytest.raises(ValueError, match="growth sign"):
        floquet_stability_crossings(tmp_path)


def test_goldstone_does_not_create_transverse_stability_claim(tmp_path):
    write_test_spectra(tmp_path, source_orbit_kind="conservative_nnm")
    crossings = floquet_stability_crossings(tmp_path)
    assert [event.modulation_q_rad_per_m for event in crossings] == [(1.0, 0.0, 0.0)]


@pytest.mark.parametrize("kind", ["conservative_nnm", "tw_bloch_s2_conservative_nnm"])
def test_autonomous_gamma_requires_a_phase_certificate(tmp_path, kind):
    records = write_test_spectra(tmp_path, source_orbit_kind=kind)
    del records[0]["analysis"]["goldstone_multiplier_distance"]
    _write_rows(tmp_path, records)
    with pytest.raises(ValueError, match="Goldstone"):
        floquet_stability_crossings(tmp_path)


def test_forced_source_rejects_a_gamma_goldstone_certificate(tmp_path):
    records = write_test_spectra(tmp_path, source_orbit_kind="periodic_driven_frc_2b")
    manifest_path = tmp_path / "manifest.json"
    manifest = json.loads(manifest_path.read_text(encoding="utf-8"))
    manifest["goldstone_policy"] = "not_applicable_for_driven_2b"
    manifest_path.write_text(json.dumps(manifest), encoding="utf-8")
    for record in records:
        if record["modulation_q_rad_per_m"] == [0.0, 0.0, 0.0]:
            record["analysis"]["goldstone_multiplier_distance"] = 1e-8
    spectra = tmp_path / "spectra.jsonl"
    spectra.write_text("".join(json.dumps(record) + "\n" for record in records), encoding="utf-8")

    with pytest.raises(ValueError, match="forced source.*Goldstone"):
        floquet_stability_crossings(tmp_path)


def test_aggregate_growth_must_match_the_emitted_exponents(tmp_path):
    records = write_test_spectra(tmp_path)
    records[0]["analysis"]["max_growth_per_s"] += 100.0
    records[0]["analysis"]["leading_exponent_sign"] = "positive"
    _write_rows(tmp_path, records)

    with pytest.raises(ValueError, match="maximum growth.*exponents"):
        floquet_stability_crossings(tmp_path)


def test_non_dc_spectrum_binds_multipliers_to_exponents(tmp_path):
    records = write_test_spectra(tmp_path, source_orbit_kind="driven_frc")
    row = records[0]
    row["analysis"]["multipliers"][0] = [0.5, 0.0]
    _write_rows(tmp_path, records)

    with pytest.raises(ValueError, match="multiplier"):
        floquet_stability_crossings(tmp_path)


def test_growth_resolution_is_recomputed_from_spectral_error_certificates(tmp_path):
    records = write_test_spectra(tmp_path, source_orbit_kind="driven_frc")
    for point_index, growth in ((2, -20.0), (8, 20.0)):
        row = next(
            record for record in records
            if record["source_point_index"] == point_index
            and record["modulation_q_rad_per_m"] == [0.0, 0.0, 0.0]
        )
        analysis = row["analysis"]
        frequency = row["pump_angular_frequency_rad_s"]
        analysis["exponents_per_s"] = [[growth, 0.0], [growth - 10.0, 0.0]]
        analysis["multipliers"] = [
            [math.exp(value * math.tau / frequency), 0.0]
            for value, _ in analysis["exponents_per_s"]
        ]
        analysis["max_growth_per_s"] = growth
        # Both values are inside the actual solver resolution, but forged as
        # resolved signs by shrinking the published resolution.
        analysis["growth_sign_resolution_per_s"] = 1.0
        analysis["leading_exponent_sign"] = "positive" if growth > 0 else "negative"
    _write_rows(tmp_path, records)

    with pytest.raises(ValueError, match="resolution"):
        floquet_stability_crossings(tmp_path)


def test_growth_resolution_rejects_an_orbit_residual_above_its_source_tolerance(tmp_path):
    records = write_test_spectra(tmp_path, source_orbit_kind="driven_frc")
    row = records[0]
    analysis = row["analysis"]
    analysis["orbit_relative_gilbert_residual"] = 0.1
    analysis["growth_sign_resolution_per_s"] = (
        row["pump_angular_frequency_rad_s"] * (0.1 + 1.0e-8)
    )
    analysis["leading_exponent_sign"] = "near_neutral"
    _write_rows(tmp_path, records)

    with pytest.raises(ValueError, match="orbit residual"):
        floquet_stability_crossings(tmp_path)


def test_orbit_residual_must_be_less_than_one_without_optional_tw_tolerance(tmp_path):
    records = write_test_spectra(
        tmp_path, source_orbit_kind="tw_bloch_s2_conservative_nnm"
    )
    row = records[1]
    analysis = row["analysis"]
    analysis["orbit_relative_gilbert_residual"] = 1.0
    analysis["growth_sign_resolution_per_s"] = (
        row["pump_angular_frequency_rad_s"] * (1.0 + 1.0e-8)
    )
    analysis["leading_exponent_sign"] = "near_neutral"
    _write_rows(tmp_path, records)

    with pytest.raises(ValueError, match="orbit residual"):
        floquet_stability_crossings(tmp_path)


def test_goldstone_certificate_is_bound_to_tolerance_and_emitted_spectrum(tmp_path):
    records = write_test_spectra(tmp_path, source_orbit_kind="conservative_nnm")
    row = records[0]
    analysis = row["analysis"]
    frequency = row["pump_angular_frequency_rad_s"]
    analysis["goldstone_multiplier_distance"] = 1.1e-6
    _write_rows(tmp_path, records)
    with pytest.raises(ValueError, match="Goldstone"):
        floquet_stability_crossings(tmp_path)

    records = write_test_spectra(tmp_path, source_orbit_kind="conservative_nnm")
    row = records[0]
    analysis = row["analysis"]
    analysis["exponents_per_s"] = [[-20.0, 0.0], [-30.0, 0.0]]
    analysis["multipliers"] = [
        [math.exp(value * math.tau / frequency), 0.0]
        for value, _ in analysis["exponents_per_s"]
    ]
    analysis["max_growth_per_s"] = -20.0
    analysis["leading_exponent_sign"] = "near_neutral"
    analysis["goldstone_multiplier_distance"] = 1.0e-6
    _write_rows(tmp_path, records)
    with pytest.raises(ValueError, match="Goldstone"):
        floquet_stability_crossings(tmp_path)


def test_hbm_exponents_must_use_the_principal_floquet_strip(tmp_path):
    records = write_test_spectra(tmp_path, source_orbit_kind="driven_frc")
    row = records[0]
    analysis = row["analysis"]
    frequency = row["pump_angular_frequency_rad_s"]
    analysis["exponents_per_s"][0][1] = frequency
    # Adding one temporal replica preserves the multiplier. It remains an
    # invalid representation for an HBM artifact because HBM writes the principal strip.
    _write_rows(tmp_path, records)

    with pytest.raises(ValueError, match="principal"):
        floquet_stability_crossings(tmp_path)


@pytest.mark.parametrize("raw_imaginary_ratio", [1.0, 39.495585827522305])
def test_actual_waveguide_artifact_without_optional_policy_stays_compatible(
    tmp_path, raw_imaginary_ratio
):
    records = write_test_spectra(tmp_path, source_orbit_kind="tw_bloch_s2_conservative_nnm")
    manifest_path = tmp_path / "manifest.json"
    manifest = json.loads(manifest_path.read_text(encoding="utf-8"))
    manifest.pop("goldstone_policy")
    manifest_path.write_text(json.dumps(manifest), encoding="utf-8")
    gamma = next(
        record for record in records
        if record["modulation_q_rad_per_m"] == [0.0, 0.0, 0.0]
    )
    analysis = gamma["analysis"]
    # Even 2N raw TW lines can omit the phase when other bands lead.
    analysis["active_node_count"] = 1
    analysis["complex_matrix_dimension"] = 18
    omega = gamma["pump_angular_frequency_rad_s"]
    raw_imaginary = raw_imaginary_ratio * omega
    growth = 0.0
    analysis["exponents_per_s"] = [
        [growth, -raw_imaginary],
        [growth, raw_imaginary],
    ]
    analysis["multipliers"] = [
        [
            math.exp(math.tau * real / omega) * math.cos(math.tau * imag / omega),
            math.exp(math.tau * real / omega) * math.sin(math.tau * imag / omega),
        ]
        for real, imag in analysis["exponents_per_s"]
    ]
    analysis["max_growth_per_s"] = growth
    analysis["leading_exponent_sign"] = "near_neutral"
    analysis["goldstone_multiplier_distance"] = 6.852977990723768e-15
    _write_rows(tmp_path, records)

    crossings = floquet_stability_crossings(tmp_path)
    assert crossings


def _write_dc_branch(folder):
    records = write_test_spectra(folder, source_orbit_kind="auto_oscillator")
    manifest = json.loads((folder / "manifest.json").read_bytes())
    manifest.update(
        engine="fem_cpu_llgs_fourier_hill",
        source_orbit_parameters={
            "method": "hbm_s2",
            "regime": "auto_oscillator",
            "llg_residual_rtol": 1.0e-8,
            "auto_oscillator": {
                "current_density_a_per_m2": -1e10,
                "second_current_density_a_per_m2": -1.03e10,
                "second_seed_angle_rad": 0.21,
                "second_frequency_seed_rad_s": 4.0e9,
                "continuation": {"max_steps": 1},
            },
        },
        fixed_pump_phase_rad=None,
        failure=None,
        resolved_backend="fem",
        resolved_device="cpu",
        resolved_precision="double",
        source_rf_cos_a_per_m=[0.0, 0.0, 0.0],
        source_rf_sin_a_per_m=[0.0, 0.0, 0.0],
        parameters={
            "orbit_stage_id": "frc",
            "orbit_method": "hbm_s2",
            "arc_step_selector": "all",
            "modulation_q_grid": [[0, 0, 0]],
            "num_exponents": 2,
            "goldstone_multiplier_tol": 1.0e-6,
        },
        sample_count=3,
    )
    selected = [r for r in records if r["modulation_q_rad_per_m"] == [0, 0, 0]][:3]
    for i, (record, mu, j) in enumerate(
        zip(
            selected,
            [-2e7, 0.0, 1e7],
            [-1e10, -1.03e10, -1e10],
            strict=True,
        )
    ):
        w = record["pump_angular_frequency_rad_s"]
        record.update(
            source_point_index=i,
            source_current_density_a_per_m2=j,
            dc_torque_linearized=True,
            source_angular_frequency_rad_s=w,
            source_relative_llgs_residual=1e-10,
            source_relative_llg_residual=1e-10,
            fixed_pump_phase_rad=None,
            pump_rf_cos_a_per_m=[0.0, 0.0, 0.0],
            pump_rf_sin_a_per_m=[0.0, 0.0, 0.0],
        )
        record["analysis"].update(
            exponents_per_s=[[mu, 0.0], [0.0, 0.0]],
            multipliers=[[math.exp(mu * math.tau / w), 0.0], [1.0, 0.0]],
            max_growth_per_s=max(mu, 0.0),
            leading_exponent_sign=(
                "positive" if mu > w * (1.0e-10 + 1.0e-8) else "near_neutral"
            ),
            goldstone_multiplier_distance=0.0,
            orbit_relative_gilbert_residual=1e-10,
            growth_sign_resolution_per_s=w * (1.0e-10 + 1.0e-8),
            active_node_count=2,
        )
    (folder / "manifest.json").write_text(json.dumps(manifest), encoding="utf-8")
    (folder / "spectra.jsonl").write_text(
        "".join(json.dumps(r) + "\n" for r in selected), encoding="utf-8"
    )
    return selected


def test_dc_crossing_uses_transverse_growth_and_keeps_equal_currents_separate(tmp_path):
    _write_dc_branch(tmp_path)
    (event,) = floquet_stability_crossings(tmp_path)
    assert (event.before.point_index, event.after.point_index) == (0, 2)
    assert (
        event.before.current_density_a_per_m2
        == event.after.current_density_a_per_m2
        == -1e10
    )
    assert event.before.max_growth_per_s == 0.0
    assert event.before.leading_exponent_sign == "near_neutral"
    assert event.before.transverse_growth_per_s == -2e7
    assert event.before.transverse_exponent_sign == "negative"
    assert event.after.transverse_exponent_sign == "positive"


@pytest.mark.parametrize(
    "change",
    [
        "wrong_second_current",
        "source_rf",
        "missing_selected",
        "mislabeled_subset",
        "disconnected_stage",
        "extra_tail",
        "no_dc",
        "zero_current",
        "nonfinite_current",
        "reversed_current",
        "wrong_rate",
        "wrong_residual",
        "no_phase",
        "wrong_phase",
        "rf",
        "spatial",
        "false_multiplier",
        "aliased",
    ],
)
def test_dc_stability_rejects_mismatched_orbit_and_phase_data(tmp_path, change):
    records = _write_dc_branch(tmp_path)
    record = records[-1]
    result = record["analysis"]
    manifest_path = tmp_path / "manifest.json"
    manifest = json.loads(manifest_path.read_bytes())
    if change == "wrong_second_current":
        records[1]["source_current_density_a_per_m2"] *= 1.01
    elif change == "source_rf":
        manifest["source_rf_sin_a_per_m"][2] = 9.0
    elif change == "missing_selected":
        del records[1]
        manifest["sample_count"] = 2
    elif change == "mislabeled_subset":
        manifest["parameters"]["arc_step_selector"] = "last"
    elif change == "disconnected_stage":
        manifest["parameters"]["orbit_stage_id"] = "unrelated"
    elif change == "extra_tail":
        record["source_point_index"] = 3
    elif change == "no_dc":
        record["dc_torque_linearized"] = False
    elif change == "zero_current":
        record["source_current_density_a_per_m2"] = 0.0
    elif change == "nonfinite_current":
        record["source_current_density_a_per_m2"] = math.inf
    elif change == "reversed_current":
        record["source_current_density_a_per_m2"] *= -1.0
    elif change == "wrong_rate":
        record["source_angular_frequency_rad_s"] *= 1.01
    elif change == "wrong_residual":
        record["source_relative_llgs_residual"] = 0.2
    elif change == "no_phase":
        result["goldstone_multiplier_distance"] = None
    elif change == "wrong_phase":
        result["goldstone_multiplier_distance"] = 1.1e-6
    elif change == "rf":
        record["pump_rf_cos_a_per_m"][0] = 0.1
    elif change == "spatial":
        record["modulation_q_rad_per_m"][0] = 1.0
    elif change == "false_multiplier":
        result["multipliers"][1][0] = 1.1
    elif change == "aliased":
        result["exponents_per_s"][0][1] = record["pump_angular_frequency_rad_s"]
    manifest_path.write_text(json.dumps(manifest), encoding="utf-8")
    (tmp_path / "spectra.jsonl").write_text(
        "".join(json.dumps(r) + "\n" for r in records), encoding="utf-8"
    )
    with pytest.raises(ValueError):
        floquet_stability_crossings(tmp_path)


@pytest.mark.parametrize(
    ("second", "nodes", "accepted"),
    [
        (-2.0e7, 2, False),  # A decaying mode could not rank above the phase mode.
        (1.0e6, 1, False),  # A complete two-mode spectrum must contain the phase.
        (1.0e6, 2, True),  # The leading pair can both be unstable in four dimensions.
        (120.0, 2, True),  # A resolved positive rate inside the user's phase tolerance.
    ],
)
def test_dc_phase_may_only_fall_below_a_truncated_leading_set(tmp_path, second, nodes, accepted):
    records = _write_dc_branch(tmp_path)
    row = records[-1]
    result = row["analysis"]
    w = row["pump_angular_frequency_rad_s"]
    result["active_node_count"] = nodes
    result["exponents_per_s"][1] = [second, 0.0]
    result["multipliers"][1] = [math.exp(second * math.tau / w), 0.0]
    (tmp_path / "spectra.jsonl").write_text(
        "".join(json.dumps(r) + "\n" for r in records), encoding="utf-8"
    )
    if accepted:
        (event,) = floquet_stability_crossings(tmp_path)
        assert event.after.transverse_growth_per_s == 1.0e7
    else:
        with pytest.raises(ValueError, match="phase"):
            floquet_stability_crossings(tmp_path)


def test_dc_resolved_growth_remains_visible_inside_phase_acceptance_disk(tmp_path):
    records = _write_dc_branch(tmp_path)
    row = records[-1]
    result = row["analysis"]
    w = row["pump_angular_frequency_rad_s"]
    growth = 120.0
    rho = math.exp(growth * math.tau / w)
    assert 0.0 < rho - 1.0 < 1e-6 and growth > result["growth_sign_resolution_per_s"]
    result["exponents_per_s"][0][0] = result["max_growth_per_s"] = growth
    result["multipliers"][0][0] = rho
    result["leading_exponent_sign"] = "positive"
    (tmp_path / "spectra.jsonl").write_text(
        "".join(json.dumps(r) + "\n" for r in records), encoding="utf-8"
    )
    (event,) = floquet_stability_crossings(tmp_path)
    assert event.after.transverse_growth_per_s == growth


@pytest.mark.parametrize("gpu", [False, True])
@pytest.mark.parametrize("tolerance", [1.0e-8, 1.0e-6, 2.0e-3, 1.0e-2])
def test_dc_resolved_decay_survives_phase_tolerance_and_a_repeated_neutral_pair(
    tmp_path, gpu, tolerance
):
    if gpu:
        manifest, rows = _write_gpu_spectra(tmp_path, dc=True)
    else:
        rows = _write_dc_branch(tmp_path)
        manifest = json.loads((tmp_path / "manifest.json").read_bytes())
    manifest["parameters"]["goldstone_multiplier_tol"] = tolerance
    manifest["parameters"]["num_exponents"] = 3
    (tmp_path / "manifest.json").write_text(json.dumps(manifest), encoding="utf-8")
    # At index one both leading directions are neutral. A third, strongly
    # damped mode cannot stand in for the unresolved amplitude direction.
    for row in rows:
        exponent = -1.0e8
        omega = row["pump_angular_frequency_rad_s"]
        row["analysis"]["exponents_per_s"].append([exponent, 0.0])
        row["analysis"]["multipliers"].append([math.exp(exponent * math.tau / omega), 0.0])
    before = rows[0]
    decay = -120.0
    rho = math.exp(decay * math.tau / before["pump_angular_frequency_rad_s"])
    assert 0.0 < 1.0 - rho < 1e-6
    assert decay < -before["analysis"]["growth_sign_resolution_per_s"]
    before["analysis"]["exponents_per_s"][0][0] = decay
    before["analysis"]["multipliers"][0][0] = rho
    _write_rows(tmp_path, rows)
    (event,) = floquet_stability_crossings(tmp_path)
    assert (event.before.point_index, event.after.point_index) == (0, 2)
    assert event.before.transverse_growth_per_s == decay
    assert event.before.transverse_exponent_sign == "negative"


def test_dc_growth_resolution_is_recomputed_from_spectral_error_certificates(tmp_path):
    records = _write_dc_branch(tmp_path)
    records[0]["analysis"]["growth_sign_resolution_per_s"] = 1.0
    _write_rows(tmp_path, records)

    with pytest.raises(ValueError, match="resolution"):
        floquet_stability_crossings(tmp_path)


def test_dc_crossing_honors_explicit_sparse_last_and_single_selection(tmp_path):
    records = _write_dc_branch(tmp_path)
    manifest_path = tmp_path / "manifest.json"
    manifest = json.loads(manifest_path.read_bytes())
    for selected, rows, expected in (
        ([0, 2], [records[2], records[0]], 1),
        ("last", [records[2]], 0),
        ([1], [records[1]], 0),
        ("all", [records[0]], 0),
    ):
        if selected == "all":
            manifest["source_orbit_parameters"]["auto_oscillator"] = {
                "current_density_a_per_m2": -1.0e10
            }
        manifest["parameters"]["arc_step_selector"] = selected
        manifest["sample_count"] = len(rows)
        manifest_path.write_text(json.dumps(manifest), encoding="utf-8")
        (tmp_path / "spectra.jsonl").write_text(
            "".join(json.dumps(r) + "\n" for r in rows), encoding="utf-8"
        )
        assert len(floquet_stability_crossings(tmp_path)) == expected


def _write_gpu_spectra(folder, *, dc):
    if dc:
        records = _write_dc_branch(folder)
        engine = "mfem_cuda_dc_fourier_hill_v1"
    else:
        records = write_test_spectra(folder, source_orbit_kind="periodic_driven_frc_2b")
        engine = "mfem_cuda_periodic_fourier_hill_v1"
    manifest_path = folder / "manifest.json"
    manifest = json.loads(manifest_path.read_bytes())
    manifest.update(
        requested_device="gpu",
        resolved_backend="fem",
        resolved_device="gpu",
        resolved_precision="double",
        engine=engine,
        source_orbit_manifest_sha256="b" * 64,
        goldstone_policy="autonomous_source_only" if dc else "not_applicable_for_driven_2b",
    )
    if dc:
        _add_dc_dimensions(manifest, records, gpu=True)
    manifest_path.write_text(json.dumps(manifest), encoding="utf-8")
    for record in records:
        record["execution"] = {
            "requested_execution": {"device": "gpu", "precision": "double", "mode": "strict"},
            "resolved_execution": {
                "backend": "fem",
                "device": "gpu",
                "precision": "double",
                "executor": engine,
                "linear_solver": "cusolverDnXgeev",
                "linear_solver_execution": "cuda_with_host_workspace",
                "host_solver_fallback": False,
                "fallback": None,
                "device_ordinal": 0,
                "device_uuid": "1" * 32,
                "compute_capability": [8, 9],
            },
            "receipt": {
                "abi_version": 1,
                "struct_size": 128,
                "device_ordinal": 0,
                "compute_major": 8,
                "compute_minor": 9,
                "device_uuid": "1" * 32,
                "precision": "double",
                "fallback_count": 0,
                "kernel_count": 6,
                "linear_solve_count": 2,
            },
        }
    _write_rows(folder, records)
    return manifest, records


@pytest.mark.parametrize("dc", [False, True])
def test_gpu_hill_crossings_bind_the_executor_and_preserve_signed_order(tmp_path, dc):
    _write_gpu_spectra(tmp_path, dc=dc)
    events = floquet_stability_crossings(tmp_path)
    assert [(e.before.point_index, e.after.point_index) for e in events] == (
        [(0, 2)] if dc else [(2, 10), (10, 19), (2, 8)]
    )
    if dc:
        assert events[0].before.transverse_growth_per_s == -2e7
        assert events[0].after.transverse_growth_per_s == 1e7


@pytest.mark.parametrize(
    "change",
    [
        "cpu_manifest",
        "cpu_row",
        "engine",
        "solver",
        "uuid",
        "second_board",
        "fallback",
        "cpu_request",
        "missing_abi",
        "boolean_abi",
        "no_kernels",
        "no_refinement",
        "bad_source_pin",
        "gpu_receipt_on_cpu",
    ],
)
def test_gpu_hill_crossing_rejects_mixed_execution(tmp_path, change):
    manifest, records = _write_gpu_spectra(tmp_path, dc=True)
    row = records[-1]
    execution = row["execution"]
    receipt = execution["receipt"]
    resolved = execution["resolved_execution"]
    if change == "cpu_manifest":
        manifest["resolved_device"] = "cpu"
    elif change == "cpu_row":
        del row["execution"]
    elif change == "engine":
        manifest["engine"] = resolved["executor"] = "mfem_cuda_fourier_hill_v1"
    elif change == "solver":
        resolved["linear_solver"] = "slepc"
    elif change == "uuid":
        receipt["device_uuid"] = "2" * 32
    elif change == "second_board":
        resolved["device_uuid"] = receipt["device_uuid"] = "2" * 32
    elif change == "fallback":
        receipt["fallback_count"] = 1
    elif change == "cpu_request":
        execution["requested_execution"]["device"] = "cpu"
    elif change == "missing_abi":
        del receipt["abi_version"]
    elif change == "boolean_abi":
        receipt["abi_version"] = True
    elif change == "no_kernels":
        receipt["kernel_count"] = 0
    elif change == "no_refinement":
        receipt["linear_solve_count"] = 1
    elif change == "bad_source_pin":
        manifest["source_orbit_manifest_sha256"] = "bad"
    elif change == "gpu_receipt_on_cpu":
        manifest.update(
            requested_device="cpu", resolved_device="cpu", engine="fem_cpu_llgs_fourier_hill"
        )
    else:
        raise AssertionError(change)
    (tmp_path / "manifest.json").write_text(json.dumps(manifest), encoding="utf-8")
    _write_rows(tmp_path, records)
    with pytest.raises(ValueError):
        floquet_stability_crossings(tmp_path)


def _add_dc_dimensions(manifest: dict, rows: list[dict], *, gpu: bool) -> None:
    manifest["parameters"]["hill_harmonics"] = 3
    manifest["source_orbit_parameters"].update(harmonics=1, output_phase_count=32)
    for row in rows:
        row["analysis"].update(
            hill_harmonics=3,
            refinement_hill_harmonics=4,
            operator_phase_count=33,
            field_evaluations=33 * (1 + (4 if gpu else 8)),
            complex_matrix_dimension=36,
        )


@pytest.mark.parametrize("gpu", [True, False])
@pytest.mark.parametrize(
    "change",
    [
        "baseline",
        "zero",
        "dimension",
        "bands",
        "requested",
        "partial",
        "device_work",
        "bloch",
        "bool",
        "phase_grid",
        "inconsistent_mesh",
    ],
)
def test_complete_dc_spectrum_binds_band_and_field_work(tmp_path, change, gpu):
    if gpu:
        manifest, rows = _write_gpu_spectra(tmp_path, dc=True)
    else:
        rows = _write_dc_branch(tmp_path)
        manifest = json.loads((tmp_path / "manifest.json").read_bytes())
        _add_dc_dimensions(manifest, rows, gpu=False)
    row = rows[0]
    a = row["analysis"]
    if change == "zero":
        a["operator_phase_count"] = a["field_evaluations"] = 0
    elif change == "dimension":
        a["complex_matrix_dimension"] = 2
    elif change == "bands":
        a.update(hill_harmonics=8, refinement_hill_harmonics=9)
    elif change == "requested":
        manifest["parameters"]["hill_harmonics"] = 4
    elif change == "partial":
        del a["refinement_hill_harmonics"]
    elif change == "device_work":
        a["field_evaluations"] = 33 * (9 if gpu else 5)
    elif change == "bloch":
        row["spatial_bloch_demag"] = "source_dirichlet_poisson"
    elif change == "bool":
        manifest["source_orbit_parameters"]["harmonics"] = True
    elif change == "phase_grid":
        a["operator_phase_count"] = 35
        a["field_evaluations"] = 35 * (5 if gpu else 9)
    elif change == "inconsistent_mesh":
        a.update(
            active_node_count=3,
            complex_matrix_dimension=54,
            field_evaluations=33 * (7 if gpu else 13),
        )
    elif change != "baseline":
        raise AssertionError(change)
    (tmp_path / "manifest.json").write_text(json.dumps(manifest), encoding="utf-8")
    _write_rows(tmp_path, rows)
    if change == "baseline":
        (crossing,) = floquet_stability_crossings(tmp_path)
        assert (crossing.before.point_index, crossing.after.point_index) == (0, 2)
    else:
        with pytest.raises(ValueError):
            floquet_stability_crossings(tmp_path)
