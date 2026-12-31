"""Numerical and source-contract regressions for worker domain diagnostics."""
from dataclasses import replace
import json
import math

import h5py
import numpy as np
import pytest

from fullmag.analysis.textures import worker
from fullmag.analysis.textures.domain_diagnostics import (
    branch_diagnostics, core_energy_diagnostics, population_diagnostics,
)
from fullmag.analysis.textures.sources import import_skyrmion_v1_report


def result_from_positions(positions, *, dt=1e-12, polarities=None, vortex=False):
    nt, n, _ = positions.shape
    report = {"schema": "fullmag.skyrmion.v1", "source": "fixture", "layer": 0,
              "samples": [{"time_s": i * dt, "x_m": 1e-8, "y_m": 1e-8,
                           "status": "ok", "q": -1} for i in range(nt)]}
    result = import_skyrmion_v1_report(report, object_id="magnet")
    tracks = []
    for j in range(n):
        for i, template in enumerate(result.tracks):
            xy = tuple(positions[i, j])
            p = None if polarities is None else int(polarities[i, j])
            tracks.append(replace(template, track_id=f"t{j}", segment_id=f"seg{j}",
                                  wrapped_m=xy, unwrapped_m=xy, polarity=p,
                                  texture_class="vortex" if vortex else "skyrmion"))
    return replace(result, tracks=tuple(tracks),
                   source=replace(result.source, manifest_meta={"physics_sha256": "a" * 64}))


def empty_base():
    return {"summary": {}, "raw_blocks": [], "warnings": []}


def block(base, name):
    b = next(b for b in base["raw_blocks"] if b["block_id"] == name)
    return np.array(b["values"]).reshape(b["shape"])


def test_ballistic_msd_is_measured_but_not_qualified_as_diffusion():
    t = np.arange(100)
    xy = np.zeros((100, 4, 2))
    xy[:, :, 0] = t[:, None] * np.array([1, 2, 3, 4]) * 1e-10
    result = result_from_positions(xy)
    base = empty_base()
    population_diagnostics(base, result, {"msd_analysis": {}})
    m = base["summary"]["msd_analysis"]
    assert m["lab_scaling_exponent"] == pytest.approx(2)
    assert not m["lab_is_diffusive_qualified"] and m["lab_diffusion_m2_s"] is None
    assert m["lab_reason_code"] == "non_diffusive_scaling"
    assert np.allclose(block(base, m["lag_times_block_id"]) / 1e-12, np.arange(1, 26))
    json.dumps(base, allow_nan=False)


def test_brownian_population_has_conditional_diffusion_and_drift_removal():
    rng = np.random.default_rng(42)
    nt, n, step = 512, 48, 1e-10
    increments = rng.normal(size=(nt - 1, n, 2)) * step
    xy = np.concatenate((np.zeros((1, n, 2)), np.cumsum(increments, axis=0)))
    xy[:, :, 0] += np.arange(nt)[:, None] * 4 * step
    result = result_from_positions(xy)
    base = empty_base()
    population_diagnostics(base, result, {"msd_analysis": {"max_lag_fraction": 0.1}})
    m = base["summary"]["msd_analysis"]
    assert not m["lab_is_diffusive_qualified"]
    assert m["comoving_is_diffusive_qualified"]
    assert m["comoving_diffusion_m2_s"] == pytest.approx(step**2 / (2e-12), rel=0.25)
    assert m["comoving_diffusion_uncertainty_m2_s"] >= 0


def test_orbit_phases_use_actual_centers_and_polarities():
    t = np.arange(32) * 2 * np.pi / 32
    centers = np.array([[10e-9, 20e-9], [30e-9, 20e-9]])
    xy = np.empty((len(t), 2, 2))
    xy[:, 0] = centers[0] + 1e-9 * np.column_stack((np.cos(t), np.sin(t)))
    xy[:, 1] = centers[1] + 1e-9 * np.column_stack((np.cos(t), -np.sin(t)))
    pol = np.tile([1, -1], (len(t), 1))
    result = result_from_positions(xy, polarities=pol, vortex=True)
    opts = {"orbit_phases": {"disk_centers_m": {"t0": centers[0].tolist(), "t1": centers[1].tolist()}}}
    base = empty_base()
    population_diagnostics(base, result, opts)
    p = base["summary"]["orbit_phases"]
    assert p["polarity_sources"] == ["measured", "measured"]
    assert np.allclose(block(base, p["aligned_coherence_block_id"]), 1)
    assert abs(block(base, p["pairwise_block_id"])[0, 2]) < 1e-12
    bad = {"orbit_phases": {**opts["orbit_phases"], "polarities": {"t0": -1, "t1": -1}}}
    with pytest.raises(ValueError, match="polarity"):
        population_diagnostics(empty_base(), result, bad)


def test_unknown_polarity_is_not_silently_assumed():
    xy = np.array([[[1e-9 * i, 1e-9]] for i in range(1, 9)])
    result = result_from_positions(xy, vortex=True)
    opts = {"orbit_phases": {"disk_centers_m": {"t0": [0, 0]}}}
    with pytest.raises(ValueError, match="polarity"):
        population_diagnostics(empty_base(), result, opts)
    opts["orbit_phases"]["polarities"] = {"t0": -1}
    base = empty_base()
    population_diagnostics(base, result, opts)
    assert base["summary"]["orbit_phases"]["polarity_sources"] == ["operator_declared"]


def test_time_and_parameter_guards():
    xy = np.zeros((8, 1, 2))
    result = result_from_positions(xy)
    with pytest.raises(ValueError, match="max_lag_fraction"):
        population_diagnostics(empty_base(), result, {"msd_analysis": {"max_lag_fraction": 1}})
    with pytest.raises(ValueError, match="qualification gate"):
        population_diagnostics(empty_base(), result, {"msd_analysis": {"gate": {"min_r_squared": 2}}})
    with pytest.raises(ValueError, match="physical timestamps"):
        population_diagnostics(empty_base(), replace(result, frame_summaries=(
            replace(result.frame_summaries[0], time_kind="assumed_1ps"),)), {"msd_analysis": {}})


def write_sweep(path):
    x = np.linspace(-4, 4, 41)
    freq = np.empty((len(x), 2))
    vec = np.zeros((len(x), 2, 1, 3, 2))
    raw = np.empty((len(x), 2), dtype=int)
    for i, v in enumerate(x):
        gap = np.sqrt((v * 1e8)**2 + (5e7)**2)
        theta = 0.5 * math.atan2(0.5, v)
        u = np.array([math.cos(theta), math.sin(theta), 0])
        w = np.array([-math.sin(theta), math.cos(theta), 0])
        order = [1, 0] if i % 2 else [0, 1]
        freq[i] = np.array([1e10 - gap, 1e10 + gap])[order]
        vec[i, :, 0, :, 0] = np.array([u, w])[order]
        raw[i] = [10, 20]
    with h5py.File(path, "w") as f:
        g = f.create_group("mode_sweep")
        for key, value in {"schema": "fullmag.mode_sweep.v1", "source_kind": "modal_eigen",
                           "mesh_id": "mesh-a", "parameter_name": "field", "parameter_units": "A/m",
                           "phasor_convention": "exp_plus_i_omega_t",
                           "source_ids": [f"run-{i}" for i in range(len(x))],
                           "physics_sha256": ["b" * 64] * len(x)}.items():
            g.attrs[key] = value
        for key, value in {"parameter_values": x, "frequencies_hz": freq, "raw_indices": raw,
                           "weights": [1], "mode_vectors_ri": vec}.items():
            g[key] = value


def test_branches_use_spatial_overlap_and_resolve_anticrossing(tmp_path):
    p = tmp_path / "sweep.h5"
    write_sweep(p)
    base = empty_base()
    branch_diagnostics(base, {"reference_path": str(p)},
                       {"branch_tracking": {"use_reference": True}}, "exp_plus_i_omega_t")
    b = base["summary"]["branch_tracking"]
    assert len(b["anticrossings"]) == 1
    assert b["anticrossings"][0]["gap_2g_hz"] == pytest.approx(1e8, rel=0.01)
    assert np.all(block(base, b["overlap_block_id"]) > 0.95)
    assert block(base, b["frequency_block_id"]).shape == (2, 41)
    assert set(block(base, b["raw_index_block_id"])[0]) == {10, 20}
    json.dumps(base, allow_nan=False)


def test_branch_rejects_bad_provenance_shapes_and_external_links(tmp_path):
    p = tmp_path / "sweep.h5"
    write_sweep(p)
    spec = {"source_path": str(p)}
    opts = {"branch_tracking": {}}
    with pytest.raises(ValueError, match="phasor"):
        branch_diagnostics(empty_base(), spec, opts, "exp_minus_i_omega_t")
    with h5py.File(p, "r+") as f:
        f["mode_sweep"].attrs["source_kind"] = "driven_response"
    with pytest.raises(ValueError, match="modal_eigen"):
        branch_diagnostics(empty_base(), spec, opts, "exp_plus_i_omega_t")
    with h5py.File(p, "r+") as f:
        g = f["mode_sweep"]
        g.attrs["source_kind"] = "modal_eigen"
        del g["weights"]
        g["weights"] = h5py.ExternalLink("other.h5", "/weights")
    with pytest.raises(ValueError, match="hard link"):
        branch_diagnostics(empty_base(), spec, opts, "exp_plus_i_omega_t")
    with pytest.raises(ValueError, match="single archive group"):
        branch_diagnostics(empty_base(), spec, {"branch_tracking": {"group": "../secret"}}, "exp_plus_i_omega_t")


def write_energy(path, result, track):
    ts = np.array([s.time_s for s in track])
    centers = np.array([s.unwrapped_m for s in track])
    with h5py.File(path, "w") as f:
        g = f.create_group("core_energy")
        for key, value in {"schema": "fullmag.core_energy.v1", "energy_scope": "core_aperture",
                           "coordinate_frame": "unwrapped_uv", "track_id": track[0].track_id,
                           "object_id": track[0].object_id, "trajectory_physics_sha256": "a" * 64,
                           "source_id": "energy-run", "physics_sha256": "c" * 64,
                           "aperture_radius_m": 16e-9, "energy_components": ["exchange", "anisotropy"],
                           "nonlocal_energy_partition": "excluded", "has_core_counts": True}.items():
            g.attrs[key] = value
        g["times_s"] = ts
        g["centers_m"] = centers
        g["core_local_energy_j"] = np.array([1, 1, 3, 6, 4, 2, 1, 1], dtype=float) * 1e-20
        g["core_counts"] = [1, 1, 1, 3, 2, 1, 1, 1]


def test_core_energy_uses_matched_local_aperture_and_real_switch(tmp_path):
    xy = np.zeros((8, 1, 2)) + 1e-9
    pol = np.array([[-1], [-1], [-1], [0], [1], [1], [1], [1]])
    result = result_from_positions(xy, polarities=pol)
    track = list(result.get_track("t0"))
    p = tmp_path / "energy.h5"
    write_energy(p, result, track)
    base = empty_base()
    core_energy_diagnostics(base, {"reference_path": str(p)},
                            {"core_energy_polarity": {"use_reference": True}}, result, track, "t0")
    e = base["summary"]["core_energy_polarity"]
    assert len(e["switch_events"]) == 1
    switch = e["switch_events"][0]
    assert (switch["polarity_before"], switch["polarity_after"]) == (-1, 1)
    assert switch["energy_drop_j"] > 0 and switch["three_core_count_candidate"]
    assert e["temporal_resolution_adequate_for_vav"]
    assert block(base, e["energy_block_id"])[3] == pytest.approx(6e-20)
    json.dumps(base, allow_nan=False)


@pytest.mark.parametrize("attribute,value,error", [
    ("energy_scope", "whole_sample", "moving-aperture"),
    ("trajectory_physics_sha256", "d" * 64, "identity mismatch"),
    ("track_id", "other", "identity mismatch"),
    ("nonlocal_energy_partition", "unknown", "partition"),
])
def test_core_energy_rejects_unscoped_or_mismatched_data(tmp_path, attribute, value, error):
    result = result_from_positions(np.ones((8, 1, 2)) * 1e-9,
                                   polarities=np.array([[-1]] * 4 + [[1]] * 4))
    track = list(result.get_track("t0"))
    p = tmp_path / "energy.h5"
    write_energy(p, result, track)
    with h5py.File(p, "r+") as f:
        f["core_energy"].attrs[attribute] = value
    with pytest.raises(ValueError, match=error):
        core_energy_diagnostics(empty_base(), {"source_path": str(p)},
                                {"core_energy_polarity": True}, result, track, "t0")


def test_core_energy_rejects_misaligned_centers_and_never_uses_global_energy(tmp_path):
    result = result_from_positions(np.ones((8, 1, 2)) * 1e-9,
                                   polarities=np.array([[-1]] * 4 + [[1]] * 4))
    track = [replace(s, energy_J=99) for s in result.get_track("t0")]
    p = tmp_path / "energy.h5"
    write_energy(p, result, track)
    with h5py.File(p, "r+") as f:
        f["core_energy"]["centers_m"][3, 0] = 9e-9
    with pytest.raises(ValueError, match="moving centers"):
        core_energy_diagnostics(empty_base(), {"source_path": str(p)},
                                {"core_energy_polarity": True}, result, track, "t0")
    with h5py.File(p, "r+") as f:
        del f["core_energy"]
    with pytest.raises(ValueError, match="missing"):
        core_energy_diagnostics(empty_base(), {"source_path": str(p)},
                                {"core_energy_polarity": True}, result, track, "t0")


def test_worker_routes_opt_in_diagnostics_without_unrelated_spectral_requirements(tmp_path, monkeypatch):
    xy = np.ones((8, 1, 2)) * 1e-9
    result = result_from_positions(xy, polarities=np.array([[-1]] * 4 + [[1]] * 4))
    p = tmp_path / "energy.h5"
    write_energy(p, result, list(result.get_track("t0")))
    monkeypatch.setattr(worker, "open_textures", lambda *a, **k: result)
    out = worker.execute_texture_analysis_job({"operation": "bicoherence_3ms", "source_path": str(p),
            "parameters": {"track_id": "t0", "compute_bicoherence": False, "core_energy_polarity": True}})
    assert out["summary"]["core_energy_polarity"]["switch_events"]
    assert "bicoherence_3ms" not in out
    out = worker.execute_texture_analysis_job({"operation": "collective", "source_path": str(p),
            "parameters": {"msd_analysis": {}}})
    assert "msd_analysis" in out["summary"]
    sweep = tmp_path / "sweep.h5"
    write_sweep(sweep)
    out = worker.execute_texture_analysis_job({"operation": "classify_modes", "source_path": str(p),
            "reference_path": str(sweep), "parameters": {"branch_tracking": {"use_reference": True}}})
    assert out["summary"]["branch_tracking"]["anticrossings"]
    assert not any("insufficient_reference" in w for w in out["warnings"])
    json.dumps(out, allow_nan=False)


@pytest.mark.parametrize("nz", [None, 2])
def test_density_integrates_actual_mask_and_volume(tmp_path, nz):
    nt, nu, nv = 8, 40, 40
    xy = np.zeros((nt, 1, 2)) + 20e-9
    pol = np.array([[-1]] * 4 + [[1]] * 4)
    result = result_from_positions(xy, polarities=pol)
    result = replace(result, support=replace(result.support, grid_shape_uv=(nu, nv),
                     cell_size_uv_m=(1e-9, 1e-9), origin_m=(0., 0., 0.),
                     thickness_weight_m=2e-9, active_mask=np.ones((nv, nu), bool)))
    if nz is not None:
        from fullmag.analysis.textures.models import array_sha256
        digest = array_sha256(np.ones((nz, nv, nu), bool))
        meta = {**result.source.manifest_meta, "fdm_support": {"mask": "source", "active_mask_sha256": digest}}
        result = replace(result, source=replace(result.source, manifest_meta=meta))
    track = list(result.get_track("t0"))
    p = tmp_path / "density.h5"
    write_energy(p, result, track)
    xx, yy = np.meshgrid((np.arange(nu) + .5) * 1e-9, (np.arange(nv) + .5) * 1e-9)
    with h5py.File(p, "r+") as f:
        g = f["core_energy"]
        g.attrs["energy_representation"] = "density"
        g.attrs["density_units"] = "J/m^3"
        g.attrs["physics_sha256"] = "a" * 64
        g.attrs["cell_volume_m3"] = 2e-27
        g.attrs["cell_size_w_m"] = 2e-9
        g["x_coords_m"], g["y_coords_m"] = xx, yy
        shape = (nv, nu) if nz is None else (nz, nv, nu)
        g["active_mask"] = np.ones(shape, bool)
        density = np.broadcast_to(np.arange(1, nt + 1).reshape((nt,) + (1,) * len(shape)) * 1e5,
                                  (nt, *shape))
        g["energy_density_j_per_m3"] = density
    base = empty_base()
    core_energy_diagnostics(base, {"source_path": str(p)}, {"core_energy_polarity": True},
                            result, track, "t0")
    count2d = np.sum((xx - 20e-9)**2 + (yy - 20e-9)**2 <= (16e-9)**2)
    expected = count2d * (nz or 1) * 2e-27 * 1e5 * np.arange(1, nt + 1)
    np.testing.assert_allclose(block(base, "core_energy"), expected, rtol=1e-12, atol=0)
    assert base["summary"]["core_energy_polarity"]["energy_representation"] == "density"
    if nz is not None:
        with h5py.File(p, "r+") as f:
            f["core_energy"]["active_mask"][1, 0, 0] = False
        with pytest.raises(ValueError, match="complete source object mask"):
            core_energy_diagnostics(empty_base(), {"source_path": str(p)}, {"core_energy_polarity": True},
                                    result, track, "t0")
    with h5py.File(p, "r+") as f:
        f["core_energy"].attrs["physics_sha256"] = "d" * 64
    with pytest.raises(ValueError, match="material physics hash"):
        core_energy_diagnostics(empty_base(), {"source_path": str(p)}, {"core_energy_polarity": True},
                                result, track, "t0")


def test_density_rejects_mismatched_mask_and_periodic_boundary(tmp_path):
    result = result_from_positions(np.ones((8, 1, 2)) * 20e-9,
                                   polarities=np.array([[-1]] * 4 + [[1]] * 4))
    result = replace(result, support=replace(result.support, grid_shape_uv=(40, 40),
                     cell_size_uv_m=(1e-9, 1e-9), origin_m=(0., 0., 0.),
                     thickness_weight_m=2e-9, active_mask=np.ones((40, 40), bool)))
    track = list(result.get_track("t0"))
    p = tmp_path / "density.h5"
    write_energy(p, result, track)
    xx, yy = np.meshgrid((np.arange(40) + .5) * 1e-9, (np.arange(40) + .5) * 1e-9)
    with h5py.File(p, "r+") as f:
        g = f["core_energy"]
        g.attrs.update(energy_representation="density", density_units="J/m^3",
                       physics_sha256="a" * 64, cell_volume_m3=2e-27)
        g["x_coords_m"], g["y_coords_m"] = xx, yy
        g["active_mask"] = np.zeros((40, 40), bool)
        g["energy_density_j_per_m3"] = np.ones((8, 40, 40))
    with pytest.raises(ValueError, match="mask does not match"):
        core_energy_diagnostics(empty_base(), {"source_path": str(p)}, {"core_energy_polarity": True},
                                result, track, "t0")
    result = replace(result, support=replace(result.support, periodic_axes=(True, False)))
    with pytest.raises(ValueError, match="nonperiodic"):
        core_energy_diagnostics(empty_base(), {"source_path": str(p)}, {"core_energy_polarity": True},
                                result, track, "t0")


def test_no_motion_removal_leaves_lab_and_comoving_msd_identical():
    from fullmag.analysis.textures.collective import compute_msd_and_diffusion
    rng = np.random.default_rng(7)
    xy = np.concatenate((np.zeros((1, 4, 2)), np.cumsum(rng.normal(size=(63, 4, 2)), axis=0))) * 1e-10
    result = result_from_positions(xy)
    m = compute_msd_and_diffusion(result, removal_method="none")
    np.testing.assert_array_equal(m.lab_msd_m2, m.comoving_msd_m2)


@pytest.mark.parametrize("method", ["rigid", "affine"])
def test_population_removal_cannot_silently_fall_back_to_drift(method):
    result = result_from_positions(np.zeros((8, 1, 2)))
    with pytest.raises(ValueError, match="distinct tracks"):
        population_diagnostics(empty_base(), result, {"msd_analysis": {"removal_method": method}})


def test_combined_core_energy_and_bicoherence_keep_both_sets_of_blocks(tmp_path, monkeypatch):
    nt = 96
    xy = np.zeros((nt, 1, 2))
    xy[:, 0, 0] = 1e-8 + 1e-9 * np.sin(np.arange(nt) * .4)
    xy[:, 0, 1] = 1e-8
    pol = np.where(np.arange(nt)[:, None] < nt // 2, -1, 1)
    result = result_from_positions(xy, polarities=pol)
    track = list(result.get_track("t0"))
    p = tmp_path / "energy.h5"
    write_energy(p, result, track)
    with h5py.File(p, "r+") as f:
        g = f["core_energy"]
        del g["core_local_energy_j"]
        del g["core_counts"]
        g["core_local_energy_j"] = np.linspace(1e-20, 2e-20, nt)
        g["core_counts"] = np.ones(nt, dtype=int)
    monkeypatch.setattr(worker, "open_textures", lambda *a, **k: result)
    out = worker.execute_texture_analysis_job({"operation": "bicoherence_3ms", "source_path": str(p),
            "parameters": {"track_id": "t0", "core_energy_polarity": True,
                           "segment_samples": 32, "surrogate_trials": 0}})
    names = {b["block_id"] for b in out["raw_blocks"]}
    assert {"core_energy", "core_polarity", "bicoherence_sq_matrix", "bicoherence_f_axis_hz"} <= names
    json.dumps(out, allow_nan=False)


def test_selected_energy_segment_is_independent_of_unrelated_track_quality(tmp_path):
    result = result_from_positions(np.ones((8, 2, 2)) * 1e-9,
                                   polarities=np.array([[-1, -1]] * 4 + [[1, 1]] * 4))
    track = list(result.get_track("t0"))
    bad = tuple(replace(s, quality="not_identifiable") if s.track_id == "t1" else s for s in result.tracks)
    result = replace(result, tracks=bad)
    p = tmp_path / "energy.h5"
    write_energy(p, result, track)
    base = empty_base()
    core_energy_diagnostics(base, {"source_path": str(p)}, {"core_energy_polarity": True}, result, track, "t0")
    assert len(base["summary"]["core_energy_polarity"]["switch_events"]) == 1


def test_collective_uses_requested_removal_for_summary_and_spectrum(tmp_path, monkeypatch):
    from fullmag.analysis.textures.collective import (
        CollectiveSpectrumConfig, analyze_collective_modes, decompose_population_motion,
    )

    t = np.linspace(0, 1, 16, endpoint=False)
    initial = np.array([[1., 0.], [0., 1.], [-1., -1.]]) * 1e-8
    xy = np.array([initial @ np.array([[np.cos(a), np.sin(a)], [-np.sin(a), np.cos(a)]])
                   for a in t]) + np.stack((t * 1e-8, t * 0), axis=-1)[:, None, :]
    result = result_from_positions(xy, dt=1e-12)
    monkeypatch.setattr(worker, "open_textures", lambda *a, **k: result)
    spec = {"operation": "collective", "source_path": str(tmp_path / "source.h5"),
            "parameters": {"msd_analysis": {"removal_method": "rigid"},
                           "k_vectors_rad_m": [[1e7, 0.0]]}}
    out = worker.execute_texture_analysis_job(spec)
    expected = decompose_population_motion(result, method="rigid")
    spectrum = analyze_collective_modes(result, k_vectors_rad_m=[[1e7, 0.0]],
                                       config=CollectiveSpectrumConfig(removal_method="rigid"))
    assert out["summary"]["removal_method"] == "rigid"
    assert out["summary"]["msd_analysis"]["removal_method"] == "rigid"
    np.testing.assert_allclose(out["summary"]["residual_displacements_m"],
                               expected.residual_displacements_m, atol=1e-22)
    power = next(b for b in out["raw_blocks"] if b["block_id"] == "longitudinal_power")
    assert power["units"] == "m^2" and "longitudinal_power" not in out["summary"]
    np.testing.assert_allclose(np.reshape(power["values"], power["shape"]), spectrum.longitudinal_power, atol=1e-30)
    spec["parameters"]["removal_method"] = "drift"
    with pytest.raises(ValueError, match="Conflicting"):
        worker.execute_texture_analysis_job(spec)


def test_population_sweep_fits_centroid_not_mean_instantaneous_speed(monkeypatch, tmp_path):
    from fullmag.analysis.textures.texture_sweep import population_window_drift

    t = np.linspace(0, 2 * np.pi, 33)
    orbit = np.stack((np.cos(t), np.sin(t)), axis=-1) * 1e-8
    xy = np.stack((orbit, -orbit), axis=1)
    result = result_from_positions(xy)
    fit = population_window_drift(result)
    assert fit["available"] and fit["speed_m_s"] == pytest.approx(0, abs=1e-10)
    assert fit["steady_state_verified"] is False
    drift = np.arange(len(t))[:, None, None] * np.array([2e-10, -1e-10])[None, None, :]
    moved = result_from_positions(xy + drift)
    measured = population_window_drift(moved)
    np.testing.assert_allclose(measured["velocity_m_s"], [200., -100.], rtol=1e-12)
    assert measured["time_grid_sha256"] == fit["time_grid_sha256"]
    assert measured["object_counts"] == fit["object_counts"]
    monkeypatch.setattr(worker, "open_textures", lambda *a, **k: moved)
    out = worker.execute_texture_analysis_job({"operation": "track", "source_path": str(tmp_path / "source.h5")})
    assert out["summary"]["population_window_drift"] == measured
    assert population_window_drift(replace(moved, complete=False))["reason"] == "incomplete_source"
    broken = replace(moved, tracks=moved.tracks[:-1])
    assert population_window_drift(broken)["reason"] == "incomplete_track"
    assumed = replace(moved, frame_summaries=(replace(moved.frame_summaries[0], time_kind="assumed_1ps"),
                                             *moved.frame_summaries[1:]))
    assert population_window_drift(assumed)["reason"] == "physical_time_required"


def test_collective_rejects_relaxation_clock_before_computing_spectra(monkeypatch, tmp_path):
    result = result_from_positions(np.zeros((8, 2, 2)))
    result = replace(result, frame_summaries=tuple(
        replace(f, time_kind="relaxation_iteration") for f in result.frame_summaries))
    monkeypatch.setattr(worker, "open_textures", lambda *a, **k: result)
    with pytest.raises(ValueError, match="physical_time_required"):
        worker.execute_texture_analysis_job({"operation": "collective", "source_path": str(tmp_path / "source.h5"),
                                             "parameters": {"k_vectors_rad_m": [[1e7, 0.]]}})


def test_collective_spectrum_blocks_have_physical_units_and_bounded_vectors(monkeypatch, tmp_path):
    result = result_from_positions(np.zeros((8, 2, 2)))
    monkeypatch.setattr(worker, "open_textures", lambda *a, **k: result)
    spec = {"operation": "collective", "source_path": str(tmp_path / "source.h5"),
            "parameters": {"k_vectors_rad_m": [[1e7, 0.], [0., 1e7]]}}
    out = worker.execute_texture_analysis_job(spec)
    meta = out["summary"]["collective_spectrum"]
    assert meta["k_vectors_rad_m"] == spec["parameters"]["k_vectors_rad_m"]
    assert len(meta["frequencies_hz"]) == 8
    units = {b["block_id"]: b["units"] for b in out["raw_blocks"]}
    assert units["density_power"] == "1"
    assert units["longitudinal_power"] == units["transverse_power"] == "m^2"
    assert "density_power" not in out["summary"]
    spec["parameters"]["k_vectors_rad_m"] = [[float("inf"), 0.]]
    with pytest.raises(ValueError, match="finite"):
        worker.execute_texture_analysis_job(spec)


def test_zarr_diagnostic_group_missing_and_array_fail_clearly(tmp_path):
    zarr = pytest.importorskip("zarr")
    from fullmag.analysis.textures.domain_diagnostics import _group
    path = tmp_path / "source.zarr"
    root = zarr.open_group(str(path), mode="w")
    root.create_dataset("not_a_group", shape=(1,), dtype="f8")
    spec = {"source_path": str(path)}
    with pytest.raises(ValueError, match="missing"):
        with _group(spec, "missing", False):
            pass
    with pytest.raises(ValueError, match="must be a group"):
        with _group(spec, "not_a_group", False):
            pass
