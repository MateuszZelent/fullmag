from __future__ import annotations

import hashlib
import json
import math
from pathlib import Path

import numpy as np
import pytest

from examples.validation.check_fem_forced_2b_bloch_demag import (
    AEX_J_PER_M,
    ALPHA,
    BIAS_B_T,
    CELL_LENGTH_M,
    ELEMENT_SIZE_M,
    MAGNETIC_WIDTH_M,
    MS_A_PER_M,
    QX_RAD_PER_M,
    RF_COS_A_PER_M,
    RF_SIN_A_PER_M,
    check_bloch_demag,
)


def _write_fixture(
    root: Path,
    *,
    high_q_radius: float = 0.894639255042,
    saturation_magnetization: float = MS_A_PER_M,
) -> tuple[Path, Path]:
    artifact = root / "floquet_stability"
    artifact.mkdir()
    source_stage = root / "source_stage"
    store = source_stage / "nonlinear_frc.zarr"
    source_field = store / "stages/stage_0000_orbit/fields/m"
    source_field.mkdir(parents=True)

    body_half = (CELL_LENGTH_M / 2.0, MAGNETIC_WIDTH_M / 2.0, MAGNETIC_WIDTH_M / 2.0)
    air_half = (CELL_LENGTH_M / 2.0, MAGNETIC_WIDTH_M / 2.0 + 8.0e-9, MAGNETIC_WIDTH_M / 2.0 + 8.0e-9)
    magnetic_nodes = [
        [sx * body_half[0], sy * body_half[1], sz * body_half[2]]
        for sx in (-1.0, 1.0)
        for sy in (-1.0, 1.0)
        for sz in (-1.0, 1.0)
    ]
    magnetic_nodes.extend(
        [(-15 + 6 * (index % 6)) * 1.0e-9,
         (-2 + 2 * ((index // 6) % 3)) * 1.0e-9,
         (-2 + 2 * ((index // 18) % 3)) * 1.0e-9]
        for index in range(22)
    )
    airbox_corners = [
        [sx * air_half[0], sy * air_half[1], sz * air_half[2]]
        for sx in (-1.0, 1.0)
        for sy in (-1.0, 1.0)
        for sz in (-1.0, 1.0)
    ]
    remaining_nodes = [[0.0, (index % 2) * 1.0e-9, (index % 3) * 1.0e-9] for index in range(28)]
    nodes = magnetic_nodes + airbox_corners + remaining_nodes
    magnetic_cells = [
        [((index * 3 + offset) % 30) for offset in range(4)]
        for index in range(60)
    ]
    airbox_cells = [[30, 31, 32, 33] for _ in range(160)]
    mesh_cells = magnetic_cells + airbox_cells
    connectivity = [node for cell in mesh_cells for node in cell]
    offsets = list(range(0, len(connectivity) + 1, 4))
    plan = {
        "fe_order": 1,
        "hmax": ELEMENT_SIZE_M,
        "precision": "double",
        "enable_exchange": True,
        "enable_demag": True,
        "gyromagnetic_ratio": 2.211e5,
        "external_field": [0.0, 0.0, BIAS_B_T / (4.0e-7 * math.pi)],
        "material": {
            "saturation_magnetisation": saturation_magnetization,
            "exchange_stiffness": AEX_J_PER_M,
            "damping": ALPHA,
        },
        "mesh": {
            "nodes": nodes,
            "element_markers": [1] * 60 + [0] * 160,
            "cells": {"types": ["tet4"] * 220, "offsets": offsets, "nodes": connectivity},
            "periodic_boundary_pairs": [
                {"pair_id": "x_faces", "translation": [CELL_LENGTH_M, 0.0, 0.0]}
            ],
        },
    }
    plan_bytes = json.dumps(plan, sort_keys=True, separators=(",", ":")).encode()
    (store / "resolved_fem_orbit_plan.json").write_bytes(plan_bytes)
    physics_sha = "c" * 64 if saturation_magnetization == MS_A_PER_M else "d" * 64
    point = {
        "index": 0,
        "angular_frequency_rad_s": math.tau * 13.9e9,
        "relative_llg_residual": 1.0e-10,
        "field_array": "stages/stage_0000_orbit/fields/m",
    }
    point_line = json.dumps(point, separators=(",", ":")).encode() + b"\n"
    (store / "points.jsonl").write_bytes(point_line)
    provenance = {
        "schema_version": "fullmag.nonlinear_spin_wave_orbit.v1",
        "method": "hbm_s2",
        "active_stage_id": "frc",
        "resolved_plan_descriptor": "resolved_fem_orbit_plan.json",
        "resolved_plan_sha256": hashlib.sha256(plan_bytes).hexdigest(),
        "resolved_physics_sha256": physics_sha,
        "resolved_backend": "fem",
        "resolved_device": "cpu",
        "resolved_precision": "double",
        "laboratory_rf_cos_a_per_m": RF_COS_A_PER_M,
        "laboratory_rf_sin_a_per_m": RF_SIN_A_PER_M,
        "node_count": len(nodes),
        "parameters": {
            "method": "hbm_s2",
            "regime": "driven_frc",
            "harmonics": 3,
            "phase_samples": 17,
            "validation_samples": 35,
            "output_phase_count": 32,
            "driven_response": {
                "frequency_start_hz": 13.9e9,
                "frequency_stop_hz": 14.0e9,
            },
        },
    }
    (store / "frc_manifest.json").write_text(
        json.dumps(
            {
                "schema_version": "fullmag.driven_frc.v1",
                "state": "completed",
                "point_count": 1,
                "points": "points.jsonl",
                "provenance": provenance,
            }
        ),
        encoding="utf-8",
    )
    array_meta = {
        "zarr_format": 2,
        "shape": [32, 3 * len(nodes)],
        "chunks": [1, 3 * len(nodes)],
        "dtype": "<f8",
        "order": "C",
        "compressor": None,
        "filters": None,
    }
    (source_field / ".zarray").write_text(json.dumps(array_meta), encoding="utf-8")
    phase_sample = np.zeros(3 * len(nodes), dtype="<f8").tobytes()
    for phase in range(32):
        (source_field / f"{phase}.0").write_bytes(phase_sample)
    phase_digest = hashlib.sha256(phase_sample * 32).hexdigest()
    point_digest = hashlib.sha256(point_line).hexdigest()

    q_radius = {
        0.0: 0.917244672217,
        1.0e2: 0.917244672233,
        QX_RAD_PER_M: high_q_radius,
        -QX_RAD_PER_M: high_q_radius,
    }
    records = []
    for q, radius in q_radius.items():
        records.append(
            {
                "source_point_index": 0,
                "source_point_certificate_sha256": point_digest,
                "source_phase_samples_sha256": phase_digest,
                "pump_angular_frequency_rad_s": point["angular_frequency_rad_s"],
                "pump_rf_cos_a_per_m": RF_COS_A_PER_M,
                "pump_rf_sin_a_per_m": RF_SIN_A_PER_M,
                "source_mesh_topology_fingerprint_v6": "mesh-v1",
                "modulation_q_rad_per_m": [q, 0.0, 0.0],
                "spatial_bloch_demag": None if q == 0.0 else "source_dirichlet_poisson",
                "analysis": {
                    "max_backward_error": 0.0,
                    "spectrum_refinement_relative_error": 0.0,
                    "goldstone_multiplier_distance": None,
                    "multipliers": [[radius, 0.0], [0.8 * radius, 0.0]],
                },
            }
        )
    manifest = {
        "schema_version": "fullmag.floquet_stability.v1",
        "state": "completed",
        "sample_count": 4,
        "source_orbit_stage_id": "frc",
        "source_orbit_kind": "periodic_driven_frc_2b",
        "source_physics_sha256": physics_sha,
        "source_mesh_topology_fingerprint_v6": "mesh-v1",
        "resolved_backend": "fem",
        "resolved_device": "cpu",
        "resolved_precision": "double",
        "fixed_pump_phase_rad": 0.0,
        "goldstone_policy": "not_applicable_for_driven_2b",
        "source_rf_cos_a_per_m": RF_COS_A_PER_M,
        "source_rf_sin_a_per_m": RF_SIN_A_PER_M,
        "parameters": {"arc_step_selector": [0]},
        "periodic_pairs": [
            {"pair_id": "x_faces", "translation_m": [CELL_LENGTH_M, 0.0, 0.0]}
        ],
    }
    (artifact / "manifest.json").write_text(json.dumps(manifest), encoding="utf-8")
    (artifact / "spectra.jsonl").write_text(
        "".join(json.dumps(record) + "\n" for record in records), encoding="utf-8"
    )
    return artifact, source_stage


def test_checker_accepts_the_bound_independent_spectral_radius_reference(tmp_path):
    artifact, source_stage = _write_fixture(tmp_path)

    result = check_bloch_demag(artifact, source_stage)

    assert result["absolute_reference_error"] == pytest.approx(0.0, abs=1e-12)
    assert result["conjugacy_error"] == 0.0
    assert result["gamma_limit_error"] < 5e-5


@pytest.mark.parametrize(
    "_operator_scale,mutated_radius",
    [(0.0, 0.904512), (-1.0, 0.914505), (2.0, 0.884877)],
)
def test_checker_rejects_the_three_audited_demag_operator_scale_mutations(
    tmp_path, _operator_scale, mutated_radius
):
    artifact, source_stage = _write_fixture(tmp_path, high_q_radius=mutated_radius)

    with pytest.raises(ValueError) as exc_info:
        check_bloch_demag(artifact, source_stage)
    assert "absolute demag reference mismatch" in str(exc_info.value), (
        f"operator scale {_operator_scale:g} failed for an unexpected reason: {exc_info.value}"
    )


def test_checker_is_bound_to_the_source_geometry_and_physics(tmp_path):
    artifact, source_stage = _write_fixture(tmp_path, saturation_magnetization=2.0 * MS_A_PER_M)

    with pytest.raises(ValueError, match="source plan material"):
        check_bloch_demag(artifact, source_stage)


def test_checker_rejects_a_source_point_off_the_exact_reference_frequency(tmp_path):
    artifact, source_stage = _write_fixture(tmp_path)
    points_path = source_stage / "nonlinear_frc.zarr/points.jsonl"
    point = json.loads(points_path.read_text(encoding="utf-8"))
    point["angular_frequency_rad_s"] = math.tau * 13.9001e9
    points_path.write_text(json.dumps(point) + "\n", encoding="utf-8")

    with pytest.raises(ValueError, match="point zero is not at exactly the 13.9 GHz"):
        check_bloch_demag(artifact, source_stage)
