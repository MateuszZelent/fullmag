"""Independent acceptance tests for the saved FEM 2C orbit diagnostics."""

import math

import numpy as np
import pytest

from examples.validation.check_fem_autonomous_2c import (
    BIAS,
    GAMMA,
    autonomous_store,
    check_palc_metric,
    check_torque_support,
    check_turns,
    check_autonomous_2c,
    compare_point,
    current_cpp,
    gilbert,
    p1,
    phase_residual,
    read_frames,
    rotate,
    rotating_reference,
    sot_solution,
    tilted_cone,
)


def test_cpu_autonomous_orbit_cannot_satisfy_an_explicit_gpu_expectation(tmp_path):
    import json

    folder = tmp_path / "run.zarr"
    store = folder / "artifacts/nonlinear_auto_oscillator.zarr"
    store.mkdir(parents=True)
    (folder / "fullmag-run.json").write_text(
        json.dumps({
            "status": "completed",
            "outputs": [{"path": "artifacts/nonlinear_auto_oscillator.zarr", "kind": "zarr_store"}],
        }),
        encoding="utf-8",
    )
    (store / "auto_oscillator_manifest.json").write_text(
        json.dumps({
            "schema_version": "fullmag.autonomous_orbit.v1",
            "state": "completed",
            "reason": None,
            "points": "points.jsonl",
            "provenance": {
                "regime": "auto_oscillator",
                "method": "hbm_s2",
                "resolved_backend": "fem",
                "resolved_device": "cpu",
                "resolved_precision": "double",
                "resolved_plan_descriptor": "resolved_fem_orbit_plan.json",
            },
        }),
        encoding="utf-8",
    )

    with pytest.raises(ValueError, match="expected the certified FEM GPU"):
        check_autonomous_2c(folder, expected_device="gpu")


def _small_film():
    # Deliberately skew two tetrahedra to check the inverse map and volumes.
    # Their heights add to 12 nm, giving 8 * 8 * 2 nm^3 in total.
    mesh = {
        "nodes": (
            1e-9
            * np.array(
                [[0, 0, 0], [8, 0, 0], [0, 8, 0], [1, 2, 5], [2, 1, -7], [6, 0, -12]]
            )
        ).tolist(),
        "cells": {"nodes": [0, 1, 2, 3, 0, 2, 1, 4, 0, 1, 4, 5]},
        "element_markers": [1, 1, 0],
    }
    return p1(mesh)


@pytest.mark.parametrize("sot", [False, True])
def test_one_turn_accepts_global_phase_but_detects_a_changed_current_or_period(sot):
    ids, _, weights, exchange = _small_film()
    assert ids.tolist() == [0, 1, 2, 3, 4]
    np.testing.assert_allclose(
        weights / weights.sum(), [0.25, 0.25, 0.25, 5 / 48, 7 / 48]
    )
    u = 0.25
    j, omega = current_cpp(u), GAMMA * (BIAS + 4e4 * u)
    if sot:
        u, j, omega = sot_solution()
    hk = np.full(len(ids), -4e4 if sot else 4e4)
    start = np.tile([math.sqrt(1 - u * u), 0.0, u], (len(ids), 1))
    phases = 1.27 + math.tau * np.arange(32) / 32
    frames = rotate(start, phases)
    proof = compare_point(frames, omega, j, sot, hk, exchange, weights, propagate=True)
    assert proof["full_llgs_error"] < 1e-11
    assert proof["relative_power_error"] < 1e-11
    assert proof["closure_error"] < 1e-8
    assert proof["gain_w"] > 0.0 > proof["loss_w"]
    with pytest.raises(ValueError):
        compare_point(frames, omega, -j, sot, hk, exchange, weights)
    with pytest.raises(ValueError):
        compare_point(frames, omega * 2.0, j, sot, hk, exchange, weights)
    # Reversing time preserves the orbit radius, norm and field energy.
    residual, _, _, imbalance = phase_residual(
        frames[::-1], omega, j, sot, hk, exchange, weights
    )
    assert imbalance < 1e-11 and residual > 1.99
    with pytest.raises(ValueError):
        compare_point(frames[::-1], omega, j, sot, hk, exchange, weights)


def test_p1_gradient_rejects_an_averaged_macrospin_and_confirms_local_torque_tangency():
    ids, x, weights, exchange = _small_film()
    hk = 4e4 * (1.0 + 0.01 * (x - weights @ x / weights.sum()) / 8e-9)
    u = math.cos(math.pi / 6)
    j = current_cpp(u)
    initial, omega, _ = rotating_reference(j, False, hk, exchange, u)
    _, tau = gilbert(initial, np.zeros_like(initial), j, False)
    assert (
        np.max(abs(np.sum(initial * tau, axis=1)) / np.linalg.norm(tau, axis=1)) < 1e-13
    )
    phases = math.tau * np.arange(32) / 32
    proof = compare_point(
        rotate(initial, phases), omega, j, False, hk, exchange, weights, gradient=True
    )
    assert proof["spatial_variation"] > 1e-6
    flat = np.tile([math.sin(math.pi / 6), 0.0, u], (len(ids), 1))
    uniform = rotate(flat, phases)
    residual, _, _, _ = phase_residual(
        uniform, GAMMA * (BIAS + 4e4 * u), j, False, hk, exchange, weights
    )
    assert residual > 1e-5
    with pytest.raises(ValueError, match="spatial profile"):
        compare_point(uniform, omega, j, False, hk, exchange, weights, gradient=True)


def test_signed_current_turn_is_a_three_point_minimum_not_an_absolute_maximum():
    j = [current_cpp(u) for u in (0.25, 0.20, 0.10, 0.04)]
    records = [{"current_density_a_per_m2": value} for value in j]
    turn = dict(
        point_indices=[1, 2, 3],
        current_densities_a_per_m2=j[1:],
        current_extremum="minimum",
    )
    assert check_turns(records, [turn], True) == {2}
    for fault in (
        {"current_extremum": "maximum"},
        {"point_indices": [0, 1, 2]},
        {"current_densities_a_per_m2": [-v for v in j[1:]]},
    ):
        with pytest.raises(ValueError, match="incorrect current"):
            check_turns(records, [turn | fault], True)
    with pytest.raises(ValueError):
        check_turns(records[::-1], [turn], True)


def test_tilted_bias_requires_a_noncircular_cpp_cycle_at_the_shooting_frequency():
    ids, _, weights, exchange = _small_film()
    j = current_cpp(math.cos(math.pi / 6))
    hk = np.full(len(ids), 4.0e4)
    path, omega, error = tilted_cone(8000.0, j)
    assert error < 1e-11
    assert omega == pytest.approx(2.10581897804e10, rel=1e-9)
    phases = (math.tau * np.arange(32) / 32 + 5.92) % math.tau
    samples = np.repeat(path(phases).T[:, None, :], len(ids), axis=1)
    report = compare_point(
        samples, omega, j, False, hk, exchange, weights, hx=8000.0, propagate=True
    )
    assert 0.079 < report["peak_to_peak_mz"] < 0.081
    assert report["maximum_m_error"] < 1e-10
    assert report["full_llgs_error"] < 1e-10
    # Replacing the varying m_z with its mean destroys the cycle.
    u = samples[..., 2].mean()
    averaged = np.tile([math.sqrt(1 - u * u), 0.0, u], (len(ids), 1))
    with pytest.raises(ValueError, match="noncircular"):
        compare_point(
            rotate(averaged, phases), omega, j, False, hk, exchange, weights, hx=8000.0
        )


def test_phase_digest_rejects_a_unit_length_replacement(tmp_path):
    import hashlib
    import json

    info = {"phase_samples_digest": "sha256_concatenated_phase_chunks_le_f64"}
    stage = tmp_path / "stages" / "stage_0000_orbit"
    array = stage / "fields" / "m"
    array.mkdir(parents=True)
    (stage / "manifest.json").write_text(
        json.dumps(
            {
                "schema_version": "fullmag.stage_autosave.v1",
                "stage_index": 0,
                "complete": True,
                "stage_id": "orbit",
                "target": "nonlinear_auto_oscillator",
                "field_sample_count": 32,
                "provenance": info,
            }
        )
    )
    (array / ".zarray").write_text(
        json.dumps(
            {
                "zarr_format": 2,
                "dtype": "<f8",
                "shape": [32, 3],
                "chunks": [1, 3],
                "order": "C",
                "compressor": None,
                "filters": None,
            }
        )
    )
    frames = rotate(np.array([[0.8, 0.0, 0.6]]), math.tau * np.arange(32) / 32).astype(
        "<f8"
    )
    for i, frame in enumerate(frames):
        frame.tofile(array / f"{i}.0")
    record = {
        "field_array": array.relative_to(tmp_path).as_posix(),
        "phase_samples_sha256": hashlib.sha256(frames.tobytes()).hexdigest(),
    }
    mask = np.array([True])
    attrs_path = tmp_path / ".zattrs"
    attrs = {
        "schema_version": "fullmag.stage_autosave.v1",
        "target": "nonlinear_auto_oscillator",
        "provenance": info,
    }
    attrs_path.write_text(json.dumps(attrs))
    np.testing.assert_array_equal(read_frames(tmp_path, info, 0, record, mask), frames)
    # Each stage predates the final GPU receipt, even for a single point.
    point = dict(info, resolved_device="gpu", requested_device="gpu", active_stage_id="cpp_branch")
    branch = dict(point, execution={"receipt": {"kernel_count": 17}})
    path = stage / "manifest.json"
    meta = json.loads(path.read_bytes())
    initial = dict(attrs, provenance=point)
    attrs_path.write_text(json.dumps(initial))
    for bad in (branch, dict(point, active_stage_id="other"), dict(point, resolved_device="cpu")):
        path.write_text(json.dumps({**meta, "provenance": bad}))
        with pytest.raises(ValueError, match="matching provenance"):
            read_frames(tmp_path, branch, 0, record, mask)
    path.write_text(json.dumps({**meta, "provenance": point}))
    np.testing.assert_array_equal(read_frames(tmp_path, branch, 0, record, mask), frames)
    assert "execution" in branch
    path.write_text(json.dumps({**meta, "provenance": point, "execution": {}}))
    with pytest.raises(ValueError, match="matching provenance"):
        read_frames(tmp_path, branch, 0, record, mask)
    path.write_text(json.dumps({**meta, "provenance": point}))
    for changed in (
        dict(initial, provenance=branch),
        dict(initial, provenance=dict(point, active_stage_id="other")),
        dict(initial, execution=branch["execution"]),
        dict(initial, target="nonlinear_driven_response"),
    ):
        attrs_path.write_text(json.dumps(changed))
        with pytest.raises(ValueError, match="branch attributes"):
            read_frames(tmp_path, branch, 0, record, mask)
    attrs_path.write_text(json.dumps(attrs))
    path.write_text(json.dumps(meta))
    frames[16].tofile(array / "0.0")
    with pytest.raises(ValueError, match="SHA-256"):
        read_frames(tmp_path, info, 0, record, mask)


def test_palc_plane_uses_physical_volume_and_rejects_an_unweighted_step():
    u = np.asarray([0.25, 0.20, 0.17956386040294767, 0.15899170378075467])
    theta = math.tau * np.arange(32) / 32
    records = [
        dict(
            current_density_a_per_m2=current_cpp(z),
            angular_frequency_rad_s=GAMMA * (BIAS + 4e4 * z),
            accepted_arc_step=0.015,
        )
        for z in u
    ]
    dw = 4e4 * (u[1] - u[0]) / (BIAS + 4e4 * u[0])
    dj = (current_cpp(u[1]) - current_cpp(u[0])) / abs(current_cpp(u[1]))
    dq = (np.sqrt(2 * (1 - u[1])) - np.sqrt(2 * (1 - u[0]))) / math.sqrt(3)
    records[1]["accepted_arc_step"] = math.hypot(dw, dj, dq)
    samples = np.asarray(
        [
            np.stack(
                (
                    math.sqrt(1 - z * z) * np.cos(theta),
                    math.sqrt(1 - z * z) * np.sin(theta),
                    np.full_like(theta, z),
                ),
                axis=1,
            )
            for z in u
        ]
    )
    for volume in (np.ones(1), np.array([1.0, 3.0]), np.arange(1.0, 11.0)):
        frames = np.repeat(samples[:, :, None, :], len(volume), axis=2)
        assert check_palc_metric(records, frames, volume) < 1e-11
    # Preserve the unit spins and exact physics but break the phase relation
    # of one accepted orbit. A pointwise comparison alone would pass.
    frames[-1] = np.roll(frames[-1], 1, axis=0)
    with pytest.raises(ValueError, match="PALC secant plane"):
        check_palc_metric(records, frames, volume)
    records[2]["accepted_arc_step"] *= 1.1
    with pytest.raises(ValueError, match="PALC secant plane"):
        check_palc_metric(records, samples[:, :, None, :], np.ones(1))


@pytest.mark.parametrize("sot", [False, True])
def test_torque_is_bound_to_the_free_layer_and_never_acts_in_air(sot):
    mask = np.array([True, True, True, True, True, False])
    markers = [1, 1, 0]
    torque = {
        "target": {"object_id": "free"},
        "active_node_mask": mask.tolist(),
    }
    if not sot:
        torque["active_element_mask"] = [True, True, False]
    check_torque_support(torque, mask, markers, sot=sot)
    for target in (None, {"object_id": "free layer"}, {"object_id": "free", "region_id": "edge"}):
        with pytest.raises(ValueError, match="stable ID"):
            check_torque_support(torque | {"target": target}, mask, markers, sot=sot)
    for changed in (None, mask.astype(int).tolist(), [True] * 6, [True] * 4 + [False] * 2):
        with pytest.raises(ValueError, match="node mask"):
            check_torque_support(torque | {"active_node_mask": changed}, mask, markers, sot=sot)
    for changed in (None, [True, False, False], [True, True, True]):
        if changed is None and sot:
            continue
        with pytest.raises(ValueError, match="element mask"):
            check_torque_support(torque | {"active_element_mask": changed}, mask, markers, sot=sot)


@pytest.mark.parametrize("parent", ["artifacts", "stages/stage_00_oscillator"])
def test_accept_only_the_unique_published_store_for_the_cli_layout(tmp_path, parent):
    name = "nonlinear_auto_oscillator.zarr"
    store = tmp_path / parent / name
    store.mkdir(parents=True)
    run = {"outputs": [{"path": f"{parent}/{name}", "kind": "zarr_store"}]}
    assert autonomous_store(tmp_path, run) == store
    with pytest.raises(ValueError, match="one published"):
        autonomous_store(tmp_path, {"outputs": []})
    with pytest.raises(ValueError, match="one published"):
        autonomous_store(tmp_path, {"outputs": run["outputs"] * 2})
    (tmp_path / "stages" / "other" / name).mkdir(parents=True)
    with pytest.raises(ValueError, match="one published"):
        autonomous_store(tmp_path, run)


def test_llgs_defect_is_not_diluted_by_a_second_spin_with_tiny_volume():
    phase = math.tau * np.arange(32) / 32
    u = 0.25
    j, omega = current_cpp(u), GAMMA * (BIAS + 4e4 * u)
    start = np.array([[math.sqrt(1 - u * u), 0.0, u]] * 2)
    frames = rotate(start, phase)
    volume = np.array([1e-25, 1e-49])
    exchange = np.zeros((2, 2))
    clean, *_ = phase_residual(frames, omega, j, False, np.full(2, 4e4), exchange, volume)
    assert clean < 1e-12
    wrong, _, _, balance = phase_residual(
        frames, omega, j, False, np.array([4e4, 8e4]), exchange, volume
    )
    assert balance < 1e-12
    assert wrong > 0.1
