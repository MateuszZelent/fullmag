"""Source-bound diagnostics for population motion, mode sweeps and core energy.

Large arrays are read from a selected archive and returned as numerical blocks.
No paths supplied inside analysis parameters are opened.
"""
from __future__ import annotations

from contextlib import contextmanager
from dataclasses import asdict
import math
from pathlib import Path
import re
from typing import Any, Mapping

import numpy as np


def _options(value: Any, allowed: set[str], name: str) -> dict[str, Any]:
    if not isinstance(value, Mapping) or set(value) - allowed:
        raise ValueError(f"{name} must be an object with keys in {sorted(allowed)}")
    return dict(value)


def _number(value: Any, name: str) -> float:
    if isinstance(value, bool) or not isinstance(value, (int, float, np.number)) or not math.isfinite(value):
        raise ValueError(f"{name} must be finite")
    return float(value)


def _block(base: dict[str, Any], name: str, array: Any, units: str) -> str:
    a = np.asarray(array, dtype=np.float64)
    if a.ndim == 0 or a.size > 1_000_000:
        raise ValueError(f"ERR_CODE:diagnostic_block_limit: {name}")
    if any(b["block_id"] == name for b in base["raw_blocks"]):
        raise ValueError(f"Duplicate numerical block {name}")
    base["raw_blocks"].append({"block_id": name, "kind": name, "units": units,
                               "shape": list(a.shape), "values": a.ravel().tolist()})
    return name


@contextmanager
def _group(spec: Mapping[str, Any], group_name: Any, use_reference: Any):
    if not isinstance(group_name, str) or not re.fullmatch(r"[A-Za-z][A-Za-z0-9_]{0,63}", group_name):
        raise ValueError("group must be a single archive group identifier")
    if not isinstance(use_reference, bool):
        raise ValueError("use_reference must be boolean")
    path = spec.get("reference_path" if use_reference else "source_path")
    if not isinstance(path, str) or ".." in Path(path).parts:
        raise ValueError("Diagnostic requires an authorized archive path")
    path = Path(path)
    if path.suffix.lower() in (".h5", ".hdf5"):
        import h5py
        with h5py.File(path, "r") as root:
            if root.get(group_name, getlink=True) is None:
                raise ValueError(f"Diagnostic group {group_name!r} is missing")
            if not isinstance(root.get(group_name, getlink=True), h5py.HardLink):
                raise ValueError("Diagnostic group must be a local hard link")
            group = root[group_name]
            if not isinstance(group, h5py.Group):
                raise ValueError("Diagnostic node must be a group")
            yield group
    elif path.suffix.lower() in (".zarr", ".zip") or (path.is_dir() and (path / ".zgroup").exists()):
        from .sources import _open_zarr_root_and_closer
        root, close, _ = _open_zarr_root_and_closer(path)
        try:
            try:
                group = root[group_name]
            except KeyError as exc:
                raise ValueError(f"Diagnostic group {group_name!r} is missing") from exc
            if hasattr(group, "shape"):
                raise ValueError("Diagnostic node must be a group")
            yield group
        finally:
            close()
    else:
        raise ValueError("Diagnostic requires a Zarr or HDF5 archive")


def _node(group: Any, name: str) -> Any:
    # HDF5 links and virtual datasets can otherwise read outside the authorized file.
    if hasattr(group, "get") and type(group).__module__.startswith("h5py"):
        import h5py
        if not isinstance(group.get(name, getlink=True), h5py.HardLink):
            raise ValueError(f"{name} must be a local hard link")
    node = group[name]
    if getattr(node, "is_virtual", False) or getattr(node, "external", None):
        raise ValueError(f"{name} must not use external storage")
    return node


def _array(group: Any, name: str, shape: tuple[int | None, ...], limit: int,
           *, integer: bool = False, mask: bool = False) -> np.ndarray:
    node = _node(group, name)
    actual = tuple(node.shape)
    if (len(actual) != len(shape) or any(w is not None and w != a for w, a in zip(shape, actual))
            or any(a <= 0 for a in actual) or math.prod(actual) > limit):
        raise ValueError(f"{name} has invalid or excessive shape {actual}")
    a = np.asarray(node[...])
    kinds = "biu" if mask else "iu" if integer else "fiu"
    if a.dtype.kind not in kinds or not np.all(np.isfinite(a)):
        raise ValueError(f"{name} must contain finite numeric values")
    if mask and not np.all((a == 0) | (a == 1)):
        raise ValueError(f"{name} must contain only mask values 0 or 1")
    return a.astype(bool if mask else np.int64 if integer else np.float64, copy=False)


def _attr(group: Any, key: str) -> Any:
    value = group.attrs.get(key)
    if isinstance(value, bytes):
        value = value.decode("utf-8")
    if isinstance(value, np.ndarray):
        value = value.tolist()
    if isinstance(value, np.generic):
        value = value.item()
    return value


def _string(group: Any, key: str) -> str:
    value = _attr(group, key)
    if not isinstance(value, str) or not value.strip() or len(value) > 256:
        raise ValueError(f"Diagnostic attribute {key} must be a nonempty string")
    return value


def _hash(value: Any, key: str) -> str:
    if not isinstance(value, str) or not re.fullmatch(r"[0-9a-f]{64}", value):
        raise ValueError(f"{key} must be a lowercase SHA-256")
    return value


def _physical_tracks(result: Any, tracks: Any = None) -> None:
    samples = result.tracks if tracks is None else tracks
    if not result.frame_summaries or any(f.time_kind != "physical_s" for f in result.frame_summaries):
        raise ValueError("ERR_CODE:physical_time_required: physical timestamps are required")
    if any(s.time_s is None or s.unwrapped_m is None or not math.isfinite(s.time_s)
           or not all(math.isfinite(x) for x in s.unwrapped_m) for s in samples):
        raise ValueError("ERR_CODE:incomplete_track: physical positions and times are required")
    frame_times = {f.frame_id: f.time_s for f in result.frame_summaries}
    by_track: dict[str, list[Any]] = {}
    for sample in samples:
        if sample.quality != "ok" or frame_times.get(sample.frame_id) != sample.time_s:
            raise ValueError("Diagnostics require unambiguous samples on the physical frame clock")
        by_track.setdefault(sample.track_id, []).append(sample)
    for samples in by_track.values():
        ordered = sorted(samples, key=lambda s: s.sequence)
        if (len({s.segment_id for s in ordered}) != 1
                or any(b.sequence != a.sequence + 1 or b.time_s <= a.time_s
                       for a, b in zip(ordered, ordered[1:]))):
            raise ValueError("Diagnostics require continuous, unique track segments")


def population_diagnostics(base: dict[str, Any], result: Any, params: Mapping[str, Any]) -> None:
    msd_options = params.get("msd_analysis")
    phase_options = params.get("orbit_phases")
    if msd_options is None and phase_options is None:
        return
    _physical_tracks(result)
    from .collective import (DiffusionGateConfig, analyze_vortex_orbit_phases,
                             compute_msd_and_diffusion)
    if msd_options is not None:
        opts = _options(msd_options, {"dimension", "max_lag_fraction", "removal_method", "gate"}, "msd_analysis")
        dim = opts.get("dimension", 2)
        if isinstance(dim, bool) or not isinstance(dim, int) or dim not in (1, 2):
            raise ValueError("dimension must be 1 or 2")
        fraction = _number(opts.get("max_lag_fraction", 0.25), "max_lag_fraction")
        if not 0 < fraction <= 0.5:
            raise ValueError("max_lag_fraction must lie in (0, 0.5]")
        method = opts.get("removal_method", params.get("removal_method", "drift"))
        if method not in ("none", "drift", "rigid", "affine"):
            raise ValueError("Invalid MSD removal_method")
        n_tracks = len(result.track_ids())
        n_times = len({s.time_s for s in result.tracks})
        max_lag = max(1, round(fraction * n_times))
        if n_tracks * n_times > 500_000 or n_tracks * n_times * max_lag > 30_000_000:
            raise ValueError("ERR_CODE:diagnostic_work_limit: MSD window is too large")
        if method in ("rigid", "affine"):
            tracks = [result.get_track(tid) for tid in result.track_ids()]
            if any(len(t) != n_times for t in tracks):
                raise ValueError("Rigid and affine removal require complete synchronized tracks")
            panels = np.array([[s.unwrapped_m for s in t] for t in tracks], dtype=float).transpose(1, 0, 2)
            centered = panels - panels.mean(axis=1, keepdims=True)
            if n_tracks < 2 or np.any(np.sum(centered**2, axis=(1, 2)) <= 1e-36):
                raise ValueError("Rigid removal requires at least two distinct tracks")
            if method == "affine":
                gram = centered[0].T @ centered[0]
                if n_tracks < 3 or abs(float(np.linalg.det(gram))) <= 1e-36:
                    raise ValueError("Affine removal requires three noncollinear tracks")
                for frame in centered:
                    fit = (frame.T @ centered[0]) @ np.linalg.inv(gram)
                    if abs(float(np.linalg.det(fit))) <= 1e-30:
                        raise ValueError("Affine deformation must be invertible")
        gate_values = _options(opts.get("gate", {}), set(DiffusionGateConfig.__dataclass_fields__), "diffusion gate")
        if "min_independent_samples" in gate_values:
            n = gate_values["min_independent_samples"]
            if isinstance(n, bool) or not isinstance(n, int) or n < 2:
                raise ValueError("min_independent_samples must be an integer >= 2")
        for key in set(gate_values) - {"min_independent_samples"}:
            gate_values[key] = _number(gate_values[key], key)
        gate = DiffusionGateConfig(**gate_values)
        if not (0 < gate.min_exponent <= gate.max_exponent and 0 < gate.min_r_squared <= 1
                and gate.max_relative_uncertainty > 0 and gate.min_displacement_floor_m2 >= 0):
            raise ValueError("Invalid diffusion qualification gate")
        m = compute_msd_and_diffusion(result, dimension=dim, removal_method=method,
                                     max_lag_fraction=fraction, gate=gate)
        summary = {k: getattr(m, k) for k in m.__dataclass_fields__
                   if k not in ("lag_times_s", "lab_msd_m2", "comoving_msd_m2")}
        summary.update(removal_method=method, gate=asdict(gate),
                       lag_times_block_id=_block(base, "msd_lag_times", m.lag_times_s, "s"),
                       lab_msd_block_id=_block(base, "msd_lab", m.lab_msd_m2, "m^2"),
                       comoving_msd_block_id=_block(base, "msd_comoving", m.comoving_msd_m2, "m^2"),
                       independent_count_method="nonoverlapping_window_estimate")
        base["summary"]["msd_analysis"] = summary
    if phase_options is not None:
        opts = _options(phase_options, {"disk_centers_m", "polarities"}, "orbit_phases")
        centers = opts.get("disk_centers_m")
        if not isinstance(centers, Mapping):
            raise ValueError("orbit_phases requires explicit disk_centers_m by track ID")
        ids = result.track_ids()
        if not 1 <= len(ids) <= 128 or set(centers) != set(ids):
            raise ValueError("orbit_phases requires centers for all 1 to 128 tracks")
        declared = opts.get("polarities")
        if declared is not None and (not isinstance(declared, Mapping) or set(declared) != set(ids)):
            raise ValueError("polarities must map every track ID")
        parsed_centers, pols, pol_sources, timelines = {}, [], [], []
        for tid in ids:
            track = result.get_track(tid)
            if (len({s.segment_id for s in track}) != 1 or any(s.quality != "ok" for s in track)
                    or any(s.texture_class not in ("vortex", "antivortex") for s in track)):
                raise ValueError("Orbit phases require continuous unambiguous vortex tracks")
            ts = np.array([s.time_s for s in track], dtype=float)
            if len(ts) < 2 or np.any(np.diff(ts) <= 0):
                raise ValueError("Orbit phases require increasing physical timestamps")
            timelines.append(ts)
            c = np.asarray(centers[tid], dtype=float)
            if c.shape != (2,) or not np.all(np.isfinite(c)):
                raise ValueError("Disk centers must be finite pairs in metres")
            if any(np.linalg.norm(np.asarray(s.unwrapped_m) - c) <= 1e-18 for s in track):
                raise ValueError("Orbit phase is undefined at the disk center")
            parsed_centers[tid] = c
            observed = {s.polarity for s in track if s.polarity is not None}
            supplied = declared[tid] if declared is not None else None
            if (len(observed) > 1 or any(p not in (-1, 1) for p in observed)
                    or supplied is not None and (isinstance(supplied, bool) or supplied not in (-1, 1))
                    or observed and supplied is not None and supplied not in observed):
                raise ValueError("Orbit polarity is missing, changing or inconsistent")
            if observed and all(s.polarity is not None for s in track):
                pols.append(next(iter(observed)))
                pol_sources.append("measured")
            elif supplied is not None:
                pols.append(supplied)
                pol_sources.append("operator_declared")
            else:
                raise ValueError("Orbit polarity must be measured or explicitly declared")
        if any(not np.array_equal(timelines[0], t) for t in timelines[1:]):
            raise ValueError("Orbit phases require synchronized complete tracks")
        if len(timelines[0]) * len(ids) > 500_000:
            raise ValueError("ERR_CODE:diagnostic_block_limit: orbit phases")
        p = analyze_vortex_orbit_phases(result, disk_centers_m=parsed_centers, polarities=pols)
        pairs = list(p.mean_pairwise_phase_diff_rad)
        pair_index = {tid: i for i, tid in enumerate(p.track_ids)}
        pair_data = np.array([(pair_index[a], pair_index[b], p.mean_pairwise_phase_diff_rad[(a, b)])
                              for a, b in pairs], dtype=float).reshape(-1, 3)
        summary = {"track_ids": p.track_ids, "polarities": p.polarities, "polarity_sources": pol_sources,
                   "times_block_id": _block(base, "orbit_times", p.times_s, "s"),
                   "lab_phases_block_id": _block(base, "orbit_lab_phases", p.lab_phases_rad, "rad"),
                   "aligned_phases_block_id": _block(base, "orbit_aligned_phases", p.chirality_aligned_phases_rad, "rad"),
                   "coherence_block_id": _block(base, "orbit_coherence", p.kuramoto_coherence, "1"),
                   "aligned_coherence_block_id": _block(base, "orbit_aligned_coherence", p.chirality_kuramoto_coherence, "1"),
                   "pairwise_block_id": _block(base, "orbit_pairwise", pair_data, "index,index,rad") if len(pairs) else None}
        base["summary"]["orbit_phases"] = summary


def branch_diagnostics(base: dict[str, Any], spec: Mapping[str, Any],
                       params: Mapping[str, Any], phasor: str) -> None:
    raw = params.get("branch_tracking")
    if raw is None:
        return
    if phasor not in ("exp_plus_i_omega_t", "exp_minus_i_omega_t"):
        raise ValueError("Invalid mode sweep phasor convention")
    opts = _options(raw, {"group", "use_reference", "min_subspace_exchange"}, "branch_tracking")
    threshold = _number(opts.get("min_subspace_exchange", 0.45), "min_subspace_exchange")
    if not 0 < threshold <= 1:
        raise ValueError("min_subspace_exchange must lie in (0, 1]")
    from fullmag.analysis.textures_driven import (
        SweepSpectrumStep, SweepTrackedMode, track_mode_branches_and_anticrossings,
    )
    with _group(spec, opts.get("group", "mode_sweep"), opts.get("use_reference", False)) as g:
        if _string(g, "schema") != "fullmag.mode_sweep.v1" or _string(g, "source_kind") != "modal_eigen":
            raise ValueError("Branch tracking requires a modal_eigen mode sweep archive")
        if _string(g, "phasor_convention") != phasor:
            raise ValueError("Mode sweep phasor convention differs from the request")
        mesh_id = _string(g, "mesh_id")
        parameter_name, parameter_units = _string(g, "parameter_name"), _string(g, "parameter_units")
        values = _array(g, "parameter_values", (None,), 64)
        n_steps = len(values)
        if n_steps < 3 or not (np.all(np.diff(values) > 0) or np.all(np.diff(values) < 0)):
            raise ValueError("Anticrossing analysis requires at least 3 strictly monotonic sweep steps")
        frequencies = _array(g, "frequencies_hz", (n_steps, None), 64 * 16)
        n_modes = frequencies.shape[1]
        if not 2 <= n_modes <= 16 or np.any(frequencies <= 0):
            raise ValueError("Sweep requires 2 to 16 modes with positive frequencies")
        raw_indices = _array(g, "raw_indices", (n_steps, n_modes), 64 * 16, integer=True)
        if np.any(raw_indices < 0) or any(len(set(row)) != n_modes for row in raw_indices):
            raise ValueError("Mode raw indices must be distinct nonnegative integers per step")
        weights = _array(g, "weights", (None,), 100_000)
        if np.any(weights < 0) or not np.any(weights > 0):
            raise ValueError("Mode weights must be nonnegative and not all zero")
        vectors = _array(g, "mode_vectors_ri", (n_steps, n_modes, len(weights), 3, 2), 2_000_000)
        source_ids, hashes = _attr(g, "source_ids"), _attr(g, "physics_sha256")
        if (not isinstance(source_ids, list) or len(source_ids) != n_steps
                or any(not isinstance(s, str) or not s for s in source_ids)
                or len(set(source_ids)) != n_steps or not isinstance(hashes, list) or len(hashes) != n_steps):
            raise ValueError("Sweep requires a distinct source ID and physics hash per step")
        for h in hashes:
            _hash(h, "physics_sha256")
        steps = []
        for i in range(n_steps):
            modes = tuple(SweepTrackedMode(int(raw_indices[i, j]), float(frequencies[i, j]),
                                           vectors[i, j, ..., 0] + 1j * vectors[i, j, ..., 1])
                          for j in range(n_modes))
            steps.append(SweepSpectrumStep(float(values[i]), modes, weights=weights, mesh_id=mesh_id))
    result = track_mode_branches_and_anticrossings(steps, min_subspace_exchange=threshold)
    branches = result.branches
    summary = {"schema": "fullmag.branch_tracking.v1", "mesh_id": mesh_id, "parameter_name": parameter_name,
               "parameter_units": parameter_units, "source_ids": source_ids, "physics_sha256": hashes,
               "phasor_convention": phasor, "min_subspace_exchange": threshold,
               "branch_ids": [b.branch_id for b in branches],
               "parameter_block_id": _block(base, "branch_parameters", values, parameter_units),
               "frequency_block_id": _block(base, "branch_frequencies", [b.frequencies_hz for b in branches], "Hz"),
               "overlap_block_id": _block(base, "branch_overlaps", [b.step_overlaps for b in branches], "1"),
               "raw_index_block_id": _block(base, "branch_raw_indices", [b.matched_raw_indices for b in branches], "index"),
               "anticrossings": [asdict(c) for c in result.anticrossings]}
    base["summary"]["branch_tracking"] = summary



def _integrate_density(group: Any, result: Any, ts: np.ndarray, xy: np.ndarray,
                       radius: float, physics_hash: str) -> np.ndarray:
    """Integrate measured FDM energy density in the tracked moving aperture."""
    from fullmag.analysis.spatial_fft import compute_core_local_energy

    support = result.support
    if (support.discretization != "fdm" or support.plane != "xy" or support.orientation_sign != 1
            or any(support.periodic_axes) or support.roi_bounds_uv_m is not None
            or support.grid_shape_uv is None or support.cell_size_uv_m is None
            or support.active_mask is None):
        raise ValueError("Density integration requires an uncut, nonperiodic XY FDM grid with an explicit mask")
    if _string(group, "density_units") != "J/m^3":
        raise ValueError("Energy density must be in J/m^3")
    if result.source.manifest_meta.get("physics_sha256") != physics_hash:
        raise ValueError("Density material physics hash must match the trajectory source")
    nu, nv = support.grid_shape_uv
    du, dv = support.cell_size_uv_m
    if min(nu, nv, du, dv) <= 0 or nu * nv > 2_000_000:
        raise ValueError("Invalid or excessive density grid")
    x = _array(group, "x_coords_m", (nv, nu), 2_000_000)
    y = _array(group, "y_coords_m", (nv, nu), 2_000_000)
    x0, y0 = support.origin_m[:2]
    expected_x = x0 + (np.arange(nu) + 0.5) * du
    expected_y = y0 + (np.arange(nv) + 0.5) * dv
    tol = max(min(du, dv) * 1e-6, 1e-18)
    if (not np.allclose(x, expected_x[None, :], rtol=0, atol=tol)
            or not np.allclose(y, expected_y[:, None], rtol=0, atol=tol)):
        raise ValueError("Energy density grid does not match the trajectory support")
    node = _node(group, "energy_density_j_per_m3")
    shape = tuple(node.shape)
    if (len(shape) not in (3, 4) or shape[0] != len(ts) or shape[-2:] != (nv, nu)
            or any(n <= 0 for n in shape) or math.prod(shape[1:]) > 2_000_000
            or math.prod(shape) > 20_000_000):
        raise ValueError("Invalid or excessive energy density shape")
    spatial = shape[1:]
    mask = _array(group, "active_mask", spatial, 2_000_000, mask=True)
    layer = support.layer_index
    if len(spatial) == 3:
        if layer is None or not 0 <= layer < spatial[0]:
            raise ValueError("Density does not contain the selected FDM layer")
        plane_mask = mask[layer]
        from .models import array_sha256
        evidence = result.source.manifest_meta.get("fdm_support") or {}
        if evidence.get("mask") != "source" or evidence.get("active_mask_sha256") != array_sha256(mask):
            raise ValueError("Volumetric energy mask must match the complete source object mask")
        dw = _number(_attr(group, "cell_size_w_m"), "cell_size_w_m")
        if support.thickness_weight_m is None or not math.isclose(
                dw, support.thickness_weight_m, rel_tol=1e-6, abs_tol=0):
            raise ValueError("Density thickness does not match the source FDM grid")
    else:
        plane_mask = mask
        dw = support.thickness_weight_m
    if dw is None or not math.isfinite(dw) or dw <= 0:
        raise ValueError("Density integration requires a positive physical thickness")
    if not np.array_equal(plane_mask, support.active_mask):
        raise ValueError("Energy density mask does not match the selected magnetic object")
    volume = _number(_attr(group, "cell_volume_m3"), "cell_volume_m3")
    if volume <= 0 or not math.isclose(volume, du * dv * dw, rel_tol=1e-6, abs_tol=0):
        raise ValueError("Cell volume does not match the FDM geometry")
    if (np.any(xy[:, 0] - radius < x0 - tol) or np.any(xy[:, 0] + radius > x0 + nu * du + tol)
            or np.any(xy[:, 1] - radius < y0 - tol) or np.any(xy[:, 1] + radius > y0 + nv * dv + tol)):
        raise ValueError("Moving aperture crosses the density grid boundary")
    energies = np.empty(len(ts))
    for i, (cx, cy) in enumerate(xy):
        density = np.asarray(node[i])
        if density.dtype.kind not in "fiu" or not np.all(np.isfinite(density)):
            raise ValueError("Energy density must contain finite numeric values")
        measured = compute_core_local_energy(density, x, y, float(cx), float(cy), volume,
                                             aperture_radius=radius, active_mask=mask)
        if measured.cell_count <= 0 or not math.isfinite(float(measured.total_j)):
            raise ValueError("Moving aperture contains no valid magnetic cells")
        energies[i] = measured.total_j
    return energies


def core_energy_diagnostics(base: dict[str, Any], spec: Mapping[str, Any],
                            params: Mapping[str, Any], result: Any,
                            track: list[Any], track_id: str) -> None:
    raw = params.get("core_energy_polarity")
    if raw is None or raw is False:
        return
    opts = {} if raw is True else _options(raw, {"group", "use_reference"}, "core_energy_polarity")
    _physical_tracks(result, track)
    if len(track) > 100_000:
        raise ValueError("ERR_CODE:diagnostic_work_limit: core energy track is too long")
    if len(track) < 4 or len({s.segment_id for s in track}) != 1 or any(s.quality != "ok" for s in track):
        raise ValueError("Core energy correlation requires one unambiguous segment with >= 4 samples")
    ts = np.array([s.time_s for s in track], dtype=float)
    xy = np.array([s.unwrapped_m for s in track], dtype=float)
    if np.any(np.diff(ts) <= 0) or any(s.polarity not in (-1, 0, 1) for s in track):
        raise ValueError("Core energy correlation requires increasing times and measured polarities")
    polarity = np.array([s.polarity for s in track], dtype=int)
    with _group(spec, opts.get("group", "core_energy"), opts.get("use_reference", False)) as g:
        if _string(g, "schema") != "fullmag.core_energy.v1" or _string(g, "energy_scope") != "core_aperture":
            raise ValueError("Core energy correlation requires measured moving-aperture energy")
        if _string(g, "coordinate_frame") != "unwrapped_uv":
            raise ValueError("Core energy centers must use the unwrapped UV coordinate frame")
        if _string(g, "track_id") != track_id or _string(g, "object_id") != track[0].object_id:
            raise ValueError("Core energy track or object identity mismatch")
        if any(s.object_id != track[0].object_id for s in track):
            raise ValueError("Core energy track changes object identity")
        trajectory_id = _attr(g, "trajectory_source_id")
        trajectory_hash = _attr(g, "trajectory_physics_sha256")
        actual_hash = result.source.manifest_meta.get("physics_sha256")
        if not trajectory_id and not trajectory_hash:
            raise ValueError("Core energy requires trajectory source identity")
        if ((trajectory_id and trajectory_id != result.source.source_id)
                or (trajectory_hash and _hash(trajectory_hash, "trajectory_physics_sha256") != actual_hash)):
            raise ValueError("Core energy trajectory source identity mismatch")
        source_id = _string(g, "source_id")
        physics_hash = _hash(_attr(g, "physics_sha256"), "physics_sha256")
        radius = _number(_attr(g, "aperture_radius_m"), "aperture_radius_m")
        if radius <= 0:
            raise ValueError("aperture_radius_m must be positive")
        components = _attr(g, "energy_components")
        if (not isinstance(components, list) or not components
                or any(not isinstance(s, str) or not s for s in components)):
            raise ValueError("Core energy requires explicit energy_components")
        partition = _string(g, "nonlocal_energy_partition")
        if partition not in ("excluded", "half_pair", "field_energy_density"):
            raise ValueError("Unsupported nonlocal energy partition")
        times = _array(g, "times_s", (len(ts),), 1_000_000)
        centers = _array(g, "centers_m", (len(ts), 2), 2_000_000)
        representation = _attr(g, "energy_representation") or "integrated"
        if representation == "integrated":
            energy = _array(g, "core_local_energy_j", (len(ts),), 1_000_000)
        elif representation == "density":
            energy = _integrate_density(g, result, ts, xy, radius, physics_hash)
        else:
            raise ValueError("Unsupported core energy representation")
        counts = _array(g, "core_counts", (len(ts),), 1_000_000, integer=True) if _attr(g, "has_core_counts") is True else None
        if counts is not None and np.any(counts < 0):
            raise ValueError("Core counts must be nonnegative")
    # No interpolation across source clocks or apertures. Tolerances only cover roundoff.
    time_tol = max(float(np.min(np.diff(ts))) * 1e-6, 1e-18)
    position_tol = max(float(result.support.characteristic_cell_size_m) * 1e-6, 1e-18)
    if (not np.allclose(times, ts, rtol=0, atol=time_tol)
            or not np.allclose(centers, xy, rtol=0, atol=position_tol)):
        raise ValueError("Core energy times or moving centers do not match the selected track")
    q = np.array([s.q_local for s in track], dtype=float) if all(s.q_local is not None for s in track) else None
    if q is not None and not np.all(np.isfinite(q)):
        raise ValueError("Nonfinite local charge")
    from fullmag.analysis.nonlinear_spectroscopy import correlate_core_energy_and_polarity_events
    correlation = correlate_core_energy_and_polarity_events(
        ts, energy, polarity=polarity, q_trace=q, core_counts=counts,
        aperture_radius_m=radius, energy_scope="core_aperture",
    )
    # A count of three cores is only a candidate, never proof of a V-AV triplet.
    events = []
    for event in correlation.switch_events:
        e = asdict(event)
        e["three_core_count_candidate"] = e.pop("vav_triplet_observed")
        events.append(e)
    max_gap = float(np.max(np.diff(ts)))
    summary = {"schema": "fullmag.core_energy_polarity.v1", "track_id": track_id,
               "source_id": source_id, "physics_sha256": physics_hash, "energy_scope": "core_aperture",
               "energy_components": components, "energy_representation": representation,
               "nonlocal_energy_partition": partition,
               "aperture_radius_m": radius, "dt_s": correlation.dt_s, "max_gap_s": max_gap,
               "temporal_resolution_adequate_for_vav": bool(max_gap <= 5e-12),
               "switch_events": events, "warnings": list(correlation.warnings),
               "times_block_id": _block(base, "core_energy_times", ts, "s"),
               "energy_block_id": _block(base, "core_energy", energy, "J"),
               "polarity_block_id": _block(base, "core_polarity", polarity, "1"),
               "q_block_id": _block(base, "core_q", q, "1") if q is not None else None,
               "core_count_block_id": _block(base, "core_counts", counts, "1") if counts is not None else None}
    if max_gap > 5e-12 and not summary["warnings"]:
        summary["warnings"].append("Maximum sample gap exceeds the 5 ps V-AV resolution guideline.")
    base["summary"]["core_energy_polarity"] = summary
