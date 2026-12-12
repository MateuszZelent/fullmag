from __future__ import annotations

import cmath
import json
import math
from pathlib import Path

import pytest

from fullmag.analysis import floquet_stability_crossings, suhl_pair_threshold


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


def write_test_spectra(folder: Path) -> list[dict]:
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
        "source_orbit_stage_id": "frc", "source_physics_sha256": "1" * 64,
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
