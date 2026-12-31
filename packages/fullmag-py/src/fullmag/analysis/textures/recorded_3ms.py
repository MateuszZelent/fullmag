"""Bind a 3MS screening calculation to a native FDM history and H_drive."""
from __future__ import annotations

from dataclasses import dataclass
import hashlib
import json
import math
from pathlib import Path
from typing import Any, Mapping

import numpy as np

from fullmag.init.zarr_layouts import attrs_to_dict, read_structured_zarr_state, split_zarr_array_path
from .sources import _native_layout, _open_zarr_root_and_closer, _select_native_fdm, validate_physical_time_axis

MAX_CELLS = 256
MAX_VALUES = 1_000_000  # The spatial evidence estimator has the same limit.
MAX_GRID_CELLS = 100_000
MAX_MODES = 16


@dataclass
class Recorded3ms:
    signal: np.ndarray
    drive: np.ndarray
    modes: dict[str, Any]
    drive_evidence: dict[str, str]
    provenance: dict[str, Any]


def _indices(raw: Any, shape: tuple[int, int], mask: np.ndarray, *, min_cells: int = 4) -> np.ndarray:
    if not isinstance(raw, (list, tuple)) or not min_cells <= len(raw) <= MAX_CELLS:
        raise ValueError(f"Recorded readout requires {min_cells} to 256 cell_indices_yx")
    if any(not isinstance(p, (list, tuple)) or len(p) != 2 or
           any(type(i) is not int for i in p) for p in raw):
        raise ValueError("cell_indices_yx must contain integer [y,x] pairs")
    if (len(set(map(tuple, raw))) != len(raw)
            or any(not 0 <= p[0] < shape[0] or not 0 <= p[1] < shape[1] for p in raw)):
        raise ValueError("Selected cells must be unique and inside the active source mask")
    ij = np.asarray(raw, dtype=np.int64)
    if not np.all(mask[ij[:, 0], ij[:, 1]]):
        raise ValueError("Selected cells must be unique and inside the active source mask")
    return ij


def _sampled_symmetry(mask: np.ndarray, m0: np.ndarray, center: np.ndarray,
                      origin: np.ndarray, spacing: float) -> tuple[np.ndarray, np.ndarray, np.ndarray, float]:
    """Check quarter-turn mask symmetry and radial constancy of m0 on sampled shells.

    A Cartesian grid cannot establish continuous rotational symmetry of the
    Hamiltonian. This is a geometric and reference-field screen only.
    """
    cyx = ((center - origin) / spacing - 0.5)[::-1]
    twice = np.rint(2 * cyx).astype(np.int64)
    if np.max(np.abs(2 * cyx - twice)) > 1e-6:
        raise ValueError("Symmetry center must lie on the half-cell grid")
    yy, xx = np.nonzero(mask)
    dy2, dx2 = 2 * yy - twice[0], 2 * xx - twice[1]
    ry, rx = (twice[0] + dx2) // 2, (twice[1] - dy2) // 2
    if (np.any(ry < 0) or np.any(rx < 0) or np.any(ry >= mask.shape[0])
            or np.any(rx >= mask.shape[1]) or not np.all(mask[ry, rx])):
        raise ValueError("Active mask is not invariant under a quarter turn about the center")
    noncentral = (dx2 != 0) | (dy2 != 0)
    if np.count_nonzero(noncentral) < 8:
        raise ValueError("Insufficient active cells for a radial symmetry screen")
    x, y = dx2[noncentral], dy2[noncentral]
    r = np.hypot(x, y)
    c, s = x / r, y / r
    v = m0[yy[noncentral], xx[noncentral]]
    cylindrical = np.column_stack((c*v[:, 0]+s*v[:, 1], -s*v[:, 0]+c*v[:, 1], v[:, 2]))
    _, shell = np.unique(x*x + y*y, return_inverse=True)
    counts = np.bincount(shell)
    means = np.column_stack([np.bincount(shell, weights=cylindrical[:, k]) / counts for k in range(3)])
    error = float(np.sqrt(np.mean(np.sum((cylindrical - means[shell])**2, axis=1))))
    if error > 0.05:
        raise ValueError("Reference field fails the sampled radial symmetry screen (RMS > 0.05)")
    return yy, xx, twice, error


def _read_drive(stream: Any, times: np.ndarray, mask: np.ndarray) -> tuple[np.ndarray, dict[str, Any]]:
    """Read the recorded native drive, checking its clock, layout and spatial rank."""
    source = stream.source
    store, _ = split_zarr_array_path(Path(source.path))
    root, close, _ = _open_zarr_root_and_closer(store)
    try:
        name = source.dataset_id
        if not isinstance(name, str) or not (name == "m" or name.endswith("/m")):
            raise ValueError("A native magnetization dataset is required")
        m = root[name]
        drive_name = name.rsplit("/", 1)[0] + "/H_drive" if "/" in name else "H_drive"
        if drive_name not in root:
            raise ValueError("ERR_CODE:drive_unavailable: recorded H_drive is required")
        h = root[drive_name]
        ma, ha = attrs_to_dict(m.attrs), attrs_to_dict(h.attrs)
        if (h.shape != m.shape or len(h.shape) != 2 or ha.get("quantity") != "H_drive"
                or ha.get("unit") != "A/m" or ha.get("component_order") != "xyz"
                or ha.get("component_count") != 3):
            raise ValueError("H_drive must have matching native shape, xyz components and A/m units")
        ht = np.asarray(ha.get("time_s", []), dtype=float)
        if ht.shape != times.shape or not np.allclose(ht, times, rtol=0, atol=float(np.min(np.diff(times)))*1e-8):
            raise ValueError("H_drive timestamps do not match the tracked physical clock")
        ml, hl = _native_layout(ma), _native_layout(ha)
        if ml is None or hl is None or json.dumps(ml, sort_keys=True) != json.dumps(hl, sort_keys=True):
            raise ValueError("H_drive layout and object ownership must match magnetization")
        if m.shape[1]//3 > MAX_GRID_CELLS:
            raise ValueError("Native drive exceeds the bounded grid size")
        native = _select_native_fdm(ml, requested_object=stream.support.object_id,
            supplied_mask=None, supplied_periodic=tuple(stream.support.periodic_axes),
            plane="xy", orientation_sign=1, total_values=m.shape[1]//3)
        nx, ny = stream.support.grid_shape_uv
        layer = stream.support.layer_index
        if layer is None or native.grid[2] != 1 or layer != 0 or native.grid[:2] != (nx, ny):
            raise ValueError("Unsupported native drive slice geometry")
        layer_start = (layer*ny)*nx
        active = layer_start + np.flatnonzero(mask.ravel())
        digest = hashlib.sha256()
        reference = None
        values = np.zeros(len(times), dtype=float)
        for i in range(len(times)):
            state = read_structured_zarr_state(h, array_attrs=ha, store_attrs={}, sample=i, label=drive_name)
            row = np.asarray(state.values, dtype=np.float64)
            if row.shape != (m.shape[1]//3, 3) or not np.all(np.isfinite(row)):
                raise ValueError("Invalid recorded H_drive field")
            digest.update(np.ascontiguousarray(row, dtype='<f8').tobytes())
            vector = row[native.offset + active].ravel()
            norm = float(np.linalg.norm(vector))
            if not math.isfinite(norm):
                raise ValueError("Recorded H_drive norm is not finite")
            if reference is None and norm > 0:
                reference = vector / norm
            if reference is not None:
                values[i] = float(vector @ reference)
                if np.linalg.norm(vector - values[i]*reference) > 1e-6 * norm:
                    raise ValueError("H_drive has multiple spatial patterns; scalar drive screen is unavailable")
        return values, {"dataset_id": drive_name, "decoded_sha256": digest.hexdigest(),
                        "quantity": "H_drive", "unit": "A/m", "spatial_rank": int(reference is not None)}
    finally:
        close()


def _readout_weights(raw: Any, count: int) -> np.ndarray:
    if (not isinstance(raw, (list, tuple)) or len(raw) != count or any(
        not isinstance(row, (list, tuple)) or len(row) != 3
        or any(type(value) not in (int, float) for value in row) for row in raw
    )):
        raise ValueError("readout_weights must be finite nonzero [N,3]")
    try:
        weights = np.asarray(raw, dtype=float)
    except (ValueError, OverflowError) as exc:
        raise ValueError("readout_weights must be finite nonzero [N,3]") from exc
    if weights.shape != (count, 3) or not np.all(np.isfinite(weights)) or not np.any(weights):
        raise ValueError("readout_weights must be finite nonzero [N,3]")
    return weights


def _recorded_fields(options: Mapping[str, Any], result: Any, stream: Any, track: list[Any],
                     *, min_cells: int, require_square_cells: bool = True) -> tuple:
    """Validate the source, complete track, physical clock and active FDM support."""
    if result.source.source_kind not in ("zarr", "zarr_zip"):
        raise ValueError("ERR_CODE:recorded_3ms_unavailable: native Zarr FDM history is required")
    source_hash = stream.source.content_hash
    if (not isinstance(source_hash, str) or len(source_hash) != 64
            or any(c not in "0123456789abcdef" for c in source_hash)
            or stream.source.source_id != result.source.source_id or source_hash != result.source.content_hash
            or stream.support.space_fingerprint() != result.support.space_fingerprint()):
        raise ValueError("ERR_CODE:source_mismatch: history differs from the tracked source")
    support = stream.support
    evidence = stream.source.manifest_meta.get("fdm_support")
    if (not isinstance(evidence, Mapping) or evidence.get("object_id") != support.object_id
            or any(evidence.get(k) != "source" for k in ("ownership", "mask", "periodicity"))):
        raise ValueError("ERR_CODE:unverified_support: source ownership, mask and periodicity are required")
    if (support.discretization != "fdm" or support.plane != "xy" or support.orientation_sign != 1
            or tuple(support.u_axis) != (1., 0., 0.) or tuple(support.v_axis) != (0., 1., 0.)
            or any(support.periodic_axes) or support.roi_bounds_uv_m is not None
            or support.grid_shape_uv is None or support.cell_size_uv_m is None):
        raise ValueError("recorded_3ms requires a nonperiodic, uncropped, oriented xy FDM plane")
    nx, ny = support.grid_shape_uv
    dx, dy = support.cell_size_uv_m
    if (nx*ny > MAX_GRID_CELLS or min(nx, ny) < 3 or not math.isfinite(dx) or not math.isfinite(dy)
            or dx <= 0 or dy <= 0):
        raise ValueError("Recorded readout requires a bounded grid with positive cell sizes")
    if require_square_cells and not math.isclose(dx, dy, rel_tol=1e-8):
        raise ValueError("recorded_3ms requires a bounded square-cell grid")
    mask = np.ones((ny, nx), dtype=bool) if support.active_mask is None else np.asarray(support.active_mask, dtype=bool)
    if mask.shape != (ny, nx) or not np.any(mask):
        raise ValueError("Invalid active FDM mask")
    ij = _indices(options["cell_indices_yx"], (ny, nx), mask, min_cells=min_cells)
    n = len(result.frame_summaries)
    if (not result.complete or result.gaps or n < 128 or n > 20_000 or n*len(ij)*3 > MAX_VALUES
            or stream.frame_count != n or len(track) != n):
        raise ValueError("ERR_CODE:insufficient_sampling: complete bounded field and track history required")
    summaries = result.frame_summaries
    if any(s.sequence != i or s.quality != "ok" or s.object_id != support.object_id for i, s in enumerate(summaries)):
        raise ValueError("Unqualified source frames")
    if any(t.sequence != i or t.frame_id != summaries[i].frame_id or t.quality != "ok"
           or t.object_id != support.object_id or t.time_s != summaries[i].time_s
           or t.track_id != track[0].track_id or t.wrapped_m is None
           or np.asarray(t.wrapped_m).shape != (2,) or not np.all(np.isfinite(t.wrapped_m))
           for i, t in enumerate(track)):
        raise ValueError("Selected track must cover the same physical frames without gaps")
    times = validate_physical_time_axis([s.time_s for s in summaries],
        time_kinds=[s.time_kind for s in summaries], purpose="recorded 3MS", require_uniform=True)
    readout = _readout_weights(options["readout_weights"], len(ij))
    return support, mask, ij, readout, times, summaries


def _read_fields(stream: Any, support: Any, mask: np.ndarray, ij: np.ndarray,
                 times: np.ndarray, summaries: list[Any], reference_index: int | None):
    n = len(times)
    nx, ny = support.grid_shape_uv
    fields = np.empty((n, len(ij), 3), dtype=float)
    reference = None
    count = 0
    for i, frame in enumerate(stream):
        count += 1
        if (i >= n or frame.sequence != i or frame.frame_id != summaries[i].frame_id
                or frame.source_id != stream.source.source_id or frame.source_time_s != times[i]
                or frame.time_kind != "physical_s" or frame.quality != "ok"
                or frame.space_fingerprint != support.space_fingerprint() or frame.magnetization is None):
            raise ValueError("ERR_CODE:source_mismatch: field frame differs from tracked source")
        m = np.asarray(frame.magnetization, dtype=float)
        if m.shape != (ny, nx, 3):
            raise ValueError("Field shape differs from FDM support")
        active = m[mask]
        if not np.all(np.isfinite(active)) or np.any(np.abs(np.linalg.norm(active, axis=1)-1) > 0.05):
            raise ValueError("Active magnetization must be finite and normalized")
        fields[i] = m[ij[:, 0], ij[:, 1]]
        if i == reference_index:
            reference = m.copy()
    if (reference_index is not None and reference is None) or count != n:
        raise ValueError("Field history ended before the tracked result")
    return fields, reference


def _finish_readout(fields: np.ndarray, readout: np.ndarray, stream: Any,
                    times: np.ndarray, mask: np.ndarray) -> tuple:
    with np.errstate(over="ignore", invalid="ignore"):
        signal = np.einsum("tnc,nc->t", fields, readout)
    if not np.all(np.isfinite(signal)) or not np.any(signal != signal[0]):
        raise ValueError("ERR_CODE:insufficient_signal: recorded readout is nonfinite or constant")
    drive, drive_meta = _read_drive(stream, times, mask)
    if np.any(drive != 0) and not np.any(drive != drive[0]):
        raise ValueError("Constant nonzero H_drive cannot qualify as an off or measured AC drive")
    drive_evidence = {"kind": "measured" if np.any(drive != drive[0]) else "verified_off",
                      "source_id": stream.source.source_id}
    return signal, drive, drive_evidence, drive_meta


@dataclass
class RecordedReadout:
    signal: np.ndarray
    drive: np.ndarray
    drive_evidence: dict[str, str]
    provenance: dict[str, Any]


def recorded_readout_evidence(options: Mapping[str, Any], result: Any, stream: Any,
                              track: list[Any]) -> RecordedReadout:
    """Read an arbitrary weighted laboratory signal without a symmetry or mode claim."""
    if not isinstance(options, Mapping) or set(options) != {"cell_indices_yx", "readout_weights"}:
        raise ValueError("recorded_readout requires cell_indices_yx and readout_weights")
    support, mask, ij, readout, times, summaries = _recorded_fields(
        options, result, stream, track, min_cells=1, require_square_cells=False)
    fields, _ = _read_fields(stream, support, mask, ij, times, summaries, None)
    signal, drive, drive_evidence, drive_meta = _finish_readout(fields, readout, stream, times, mask)
    provenance = {"source_id": stream.source.source_id, "source_content_hash": stream.source.content_hash,
        "support_id": support.support_id, "object_id": support.object_id, "track_id": track[0].track_id,
        "cell_indices_yx": ij.tolist(), "readout_weights": readout.tolist(), "sample_count": len(times),
        "drive": drive_meta, "physical_symmetry_verified": False,
        "limitations": "A fixed laboratory readout does not establish spatial modes, symmetry or causality. "
                       "H_drive is the recorded field channel only."}
    return RecordedReadout(signal, drive, drive_evidence, provenance)


def recorded_3ms_evidence(options: Mapping[str, Any], result: Any, stream: Any, track: list[Any]) -> Recorded3ms:
    """Read source-bound samples; operator mode shapes remain hypotheses."""
    required = {"cell_indices_yx", "readout_weights", "modes", "helicity", "equilibrium_frame_index"}
    if not isinstance(options, Mapping) or set(options) != required:
        raise ValueError("recorded_3ms requires cell_indices_yx, readout_weights, modes, helicity and equilibrium_frame_index")
    eq = options["equilibrium_frame_index"]
    if type(eq) is not int or not 0 <= eq < len(result.frame_summaries):
        raise ValueError("equilibrium_frame_index must identify a tracked reference frame")
    support, mask, ij, readout, times, summaries = _recorded_fields(options, result, stream, track, min_cells=4)
    n = len(summaries)
    ny, nx = mask.shape
    dx = support.cell_size_uv_m[0]
    fields, reference = _read_fields(stream, support, mask, ij, times, summaries, eq)
    center = np.asarray(track[eq].wrapped_m, dtype=float)
    origin = np.asarray(support.origin_m[:2], dtype=float)
    if center.shape != (2,) or not np.all(np.isfinite(center)):
        raise ValueError("Invalid tracked reference center")
    # Snap to the closest half-cell center and reject larger displacements.
    snapped = origin + (np.rint(2*((center-origin)/dx-0.5))/2+0.5)*dx
    if np.linalg.norm(snapped-center) > 0.5*dx:
        raise ValueError("Tracked center is not sufficiently close to a grid symmetry center")
    if type(options["helicity"]) is not int or options["helicity"] not in (-1, 1):
        raise ValueError("helicity must be -1 or +1")
    raw_modes = options["modes"]
    if not isinstance(raw_modes, (list, tuple)) or not 1 <= len(raw_modes) <= MAX_MODES:
        raise ValueError("recorded_3ms requires 1 to 16 mode hypotheses")
    _, _, twice, symmetry_error = _sampled_symmetry(mask, reference, snapped, origin, dx)
    cy, cx = twice / 2
    cy0, cy1, cx0, cx1 = int(math.floor(cy)), int(math.ceil(cy)), int(math.floor(cx)), int(math.ceil(cx))
    if cy0 < 0 or cx0 < 0 or cy1 >= ny or cx1 >= nx or not np.all(mask[cy0:cy1+1, cx0:cx1+1]):
        raise ValueError("Tracked core is outside the active source mask")
    core_mz = float(np.mean(reference[cy0:cy1+1, cx0:cx1+1, 2]))
    polarity = track[eq].polarity
    if polarity not in (-1, 1) or abs(core_mz) < 0.5 or polarity*core_mz <= 0:
        raise ValueError("Tracked core polarity disagrees with the source magnetization")
    y, x = ij.T
    x2, y2 = 2*x-twice[1], 2*y-twice[0]
    radius2 = x2*x2 + y2*y2
    if np.any(radius2 == 0):
        raise ValueError("Angular samples cannot include the symmetry center")
    _, rings = np.unique(radius2, return_inverse=True)
    phi = np.arctan2(y2, x2)
    m0 = reference[y, x]
    m0 = m0 / np.linalg.norm(m0, axis=1)[:, None]
    ephi = np.column_stack((-np.sin(phi), np.cos(phi), np.zeros(len(phi))))
    e1 = ephi - np.sum(ephi*m0, axis=1)[:, None]*m0
    norm = np.linalg.norm(e1, axis=1)
    if np.any(norm < 0.1):
        raise ValueError("Local tangent polarization is singular")
    e1 /= norm[:, None]
    e2 = np.cross(m0, e1)
    projection = (e1 + 1j*options["helicity"]*e2) / math.sqrt(2)
    modes = []
    frequencies = set()
    for mode in raw_modes:
        if not isinstance(mode, Mapping) or set(mode) != {"frequency_hz", "real", "imag", "m"}:
            raise ValueError("Each mode requires frequency_hz, real, imag and m")
        f, az = mode["frequency_hz"], mode["m"]
        if (isinstance(f, bool) or not isinstance(f, (int, float)) or not math.isfinite(f) or f <= 0
                or f >= 0.5/float(np.min(np.diff(times))) or f in frequencies
                or type(az) is not int or abs(az) > 8):
            raise ValueError("Mode frequency or angular index is invalid")
        frequencies.add(f)
        if any(not isinstance(mode[key], (list, tuple)) or len(mode[key]) != len(ij)
               or any(not isinstance(row, (list, tuple)) or len(row) != 3 for row in mode[key])
               for key in ("real", "imag")):
            raise ValueError("Mode shapes must be finite [N,3]")
        real, imag = np.asarray(mode["real"], dtype=float), np.asarray(mode["imag"], dtype=float)
        if real.shape != m0.shape or imag.shape != m0.shape or not np.all(np.isfinite(real)) or not np.all(np.isfinite(imag)):
            raise ValueError("Mode shapes must be finite [N,3]")
        shape = real + 1j*imag
        power = float(np.linalg.norm(shape))
        local = np.sum(projection*shape, axis=1)
        if power == 0 or np.linalg.norm(shape - projection.conj()*local[:, None]) > 0.1*power:
            raise ValueError("Mode shape is inconsistent with the selected tangent helicity")
        modes.append({"frequency_hz": float(f), "real": real, "imag": imag, "m": az})
    signal, drive, drive_evidence, drive_meta = _finish_readout(fields, readout, stream, times, mask)
    evidence_modes = {"source_id": stream.source.source_id, "mesh_id": support.support_id,
        "symmetry": "axisymmetric", "spatial_signal": fields, "readout_weights": readout,
        "modes": modes, "azimuth_rad": phi, "angular_ring_ids": rings,
        "angular_projection_real": projection.real, "angular_projection_imag": projection.imag}
    provenance = {"source_id": stream.source.source_id, "source_content_hash": stream.source.content_hash,
        "support_id": support.support_id, "object_id": support.object_id, "track_id": track[0].track_id,
        "reference_frame_id": summaries[eq].frame_id, "reference_is_equilibrium": False,
        "core_polarity": int(polarity), "core_mz": core_mz,
        "center_xy_m": snapped.tolist(), "center_snap_distance_m": float(np.linalg.norm(snapped-center)),
        "reference_radial_rms": symmetry_error, "helicity": options["helicity"],
        "cell_indices_yx": ij.tolist(), "readout_weights": readout.tolist(), "sample_count": n, "drive": drive_meta,
        "physical_symmetry_verified": False,
        "limitations": "Mode shapes are operator hypotheses. The mask and reference field pass a sampled "
                       "symmetry screen, which cannot establish Hamiltonian symmetry or causality. "
                       "H_drive is the recorded field channel only."}
    return Recorded3ms(signal, drive, evidence_modes,
        drive_evidence, provenance)
