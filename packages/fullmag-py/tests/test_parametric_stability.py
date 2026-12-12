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


def write_test_spectra(folder: Path, *, source_orbit_kind: str = "conservative_nnm") -> list[dict]:
    q_grid = [[0.0, 0.0, 0.0], [1.0, 0.0, 0.0], [-1.0, 0.0, 0.0]]
    records = []
    for index, frequency, signs in [
        (2, 3e9, [-2.0, -3.0, -2.0]),
        (8, 4e9, [-0.2, 3.0, -2.0]),
        (10, 3e9, [3.0, 4.0, -3.0]),
        (19, 2e9, [-2.0, 5.0, -4.0]),
    ]:
        for q, growth in zip(q_grid, signs, strict=True):
            records.append({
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
                    "growth_sign_resolution_per_s": 1.0,
                    "leading_exponent_sign": (
                        "positive" if growth > 1 else "negative" if growth < -1 else "near_neutral"
                    ),
                    "goldstone_multiplier_distance": None,
                },
            })
    manifest = {
        "schema_version": "fullmag.floquet_stability.v1", "state": "completed",
        "sample_count": len(records), "spectra": "spectra.jsonl",
        "source_orbit_stage_id": "frc", "source_orbit_kind": source_orbit_kind,
        "goldstone_policy": "autonomous_source_only", "source_physics_sha256": "1" * 64,
        "parameters": {"modulation_q_grid": q_grid},
    }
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
    records = write_test_spectra(tmp_path)
    for record in records:
        if record["modulation_q_rad_per_m"] == [0, 0, 0]:
            record["analysis"]["goldstone_multiplier_distance"] = 1e-8
    (tmp_path / "spectra.jsonl").write_text(
        "".join(json.dumps(record) + "\n" for record in records), encoding="utf-8"
    )
    crossings = floquet_stability_crossings(tmp_path)
    assert [event.modulation_q_rad_per_m for event in crossings] == [(1.0, 0.0, 0.0)]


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
    (tmp_path / "spectra.jsonl").write_text(
        "".join(json.dumps(record) + "\n" for record in records), encoding="utf-8"
    )

    with pytest.raises(ValueError, match="maximum growth.*exponents"):
        floquet_stability_crossings(tmp_path)


def test_actual_waveguide_artifact_without_optional_policy_stays_compatible(tmp_path):
    write_test_spectra(tmp_path, source_orbit_kind="tw_bloch_s2_conservative_nnm")
    manifest_path = tmp_path / "manifest.json"
    manifest = json.loads(manifest_path.read_text(encoding="utf-8"))
    manifest.pop("goldstone_policy")
    manifest_path.write_text(json.dumps(manifest), encoding="utf-8")

    crossings = floquet_stability_crossings(tmp_path)
    assert crossings
