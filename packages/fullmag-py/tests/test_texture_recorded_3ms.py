"""Source-bound native FDM 3MS screens and rejection of unsupported evidence."""
import hashlib
import json

import numpy as np
import pytest
import zarr

from fullmag.analysis.textures.worker import execute_texture_analysis_job
from fullmag.analysis.textures.recorded_3ms import _indices, _read_drive
from fullmag.analysis.textures.sources import open_texture_source


def make_source(tmp_path, *, change=None):
    n, size, dx, dt = 512, 33, 1e-9, 1e-12
    t = np.arange(n) * dt
    x, y = np.meshgrid(np.arange(size)-16, np.arange(size)-16)
    phi, r = np.arctan2(y, x), np.hypot(x, y)
    theta = 2*np.arctan(np.exp((5-r)/1.5))
    m0 = np.stack((np.sin(theta)*np.cos(phi), np.sin(theta)*np.sin(phi), np.cos(theta)), axis=-1)
    ij = np.column_stack(np.nonzero(r == 5))
    py, px = ij.T
    e1 = np.stack((-np.sin(phi), np.cos(phi), np.zeros_like(phi)), axis=-1)
    e1 -= np.sum(e1*m0, axis=-1)[..., None]*m0
    e1 /= np.linalg.norm(e1, axis=-1)[..., None]
    e2 = np.cross(m0, e1)
    projection = (e1 + 1j*e2)/np.sqrt(2)
    modes, shapes = [], []
    for k, az in ((3, 1), (7, 1), (10, 2)):
        f = k/(64*dt)
        shape = np.zeros_like(m0, dtype=complex)
        shape[py, px] = projection[py, px].conj()*np.exp(1j*az*phi[py, px])[:, None]
        shapes.append(shape)
        modes.append({"frequency_hz": f, "m": az, "real": shape[py, px].real.tolist(),
                      "imag": shape[py, px].imag.tolist()})
    field = np.broadcast_to(m0, (n, size, size, 3)).copy()
    for mode, shape in zip(modes, shapes):
        field += 0.02*np.real((np.exp(2j*np.pi*mode["frequency_hz"]*t)-1)[:, None, None, None]*shape)
    field /= np.linalg.norm(field, axis=-1)[..., None]
    h = np.zeros_like(field)
    h[:, :, :, 2] = np.cos(2*np.pi*modes[-1]["frequency_hz"]*t)[:, None, None]
    bits = np.packbits(np.ones(size*size, dtype=bool), bitorder="little").tobytes()
    layout = {"backend": "fdm", "grid_cells": [size, size, 1], "cell_size": [dx, dx, dx],
              "origin_m": [0., 0., 0.], "periodic_axes": [False]*3, "magnetic_object_id": "film",
              "active_mask_lsb0": {"encoding": "lsb0_hex_v1", "cell_count": size*size,
                                   "bytes_hex": bits.hex(), "sha256": hashlib.sha256(bits).hexdigest()}}
    root = zarr.open_group(str(tmp_path/"run.zarr"), mode="w")
    common = {"dimension_order": ["sample", "value"], "storage_layout": "aos_interleaved",
              "component_count": 3, "component_order": "xyz", "time_s": t.tolist(),
              "provenance": {"layout": layout}}
    for name, arr, unit in (("m", field, "1"), ("H_drive", h, "A/m")):
        ds = root.create_dataset("stages/drive/fields/"+name, data=arr.reshape(n, -1), chunks=(1, size*size*3))
        ds.attrs.update({**common, "quantity": name, "unit": unit})
    if change == "missing_drive":
        del root["stages/drive/fields/H_drive"]
    elif change == "drive_clock":
        ds = root["stages/drive/fields/H_drive"]
        ds.attrs["time_s"] = (t + dt/2).tolist()
    elif change == "drive_layout":
        ds = root["stages/drive/fields/H_drive"]
        ds.attrs["provenance"] = {"layout": {**layout, "magnetic_object_id": "other"}}
    elif change == "drive_rank":
        ds = root["stages/drive/fields/H_drive"]
        v = h.copy()
        v[:, 0, 0, 0] = np.sin(2*np.pi*modes[0]["frequency_hz"]*t)
        ds[:] = v.reshape(n, -1)
    readout = np.zeros((len(ij), 3))
    readout[0, 0] = 1
    options = {"cell_indices_yx": ij.tolist(), "readout_weights": readout.tolist(),
               "modes": modes, "helicity": 1, "equilibrium_frame_index": 0}
    return {"operation": "bicoherence_3ms", "source_path": str(tmp_path/"run.zarr"),
            "stage_id": "drive", "object_id": "film",
            "parameters": {"recorded_3ms": options, "segment_samples": 64, "surrogate_trials": 8, "window": "rectangular"}}


def test_native_source_bound_screen_is_conditional(tmp_path):
    result = execute_texture_analysis_job(make_source(tmp_path))
    json.dumps(result, allow_nan=False)
    ev = result["summary"]["bicoherence_evidence"]
    assert ev["source_binding_verified"] and ev["drive_qualified"]
    assert ev["recorded_source"]["drive"]["spatial_rank"] == 1
    assert not ev["axisymmetric_symmetry_verified"]
    assert not any(c["confirmed_3ms"] for c in result["bicoherence_3ms"]["detected_channels"])
    assert any(q["conditional_criteria_satisfied"] for q in ev["candidate_qualifications"])


@pytest.mark.parametrize(("change", "message"), [
    ("missing_drive", "recorded H_drive"), ("drive_clock", "timestamps"),
    ("drive_layout", "layout"), ("drive_rank", "multiple spatial patterns"),
])
def test_native_source_rejects_unbound_drive(tmp_path, change, message):
    job = make_source(tmp_path, change=change)
    stream = open_texture_source(job["source_path"], stage_id="drive", object_id="film")
    times = np.arange(512) * 1e-12
    with pytest.raises(ValueError, match=message):
        _read_drive(stream, times, stream.support.active_mask)


def test_operator_cannot_override_bound_evidence(tmp_path):
    job = make_source(tmp_path)
    job["parameters"]["drive_evidence"] = {"kind": "verified_off", "source_id": "invented"}
    with pytest.raises(ValueError, match="caller-supplied"):
        execute_texture_analysis_job(job)


def test_native_source_rejects_invalid_mask_selection(tmp_path):
    mask = np.ones((3, 3), dtype=bool)
    with pytest.raises(ValueError, match="inside the active source mask"):
        _indices([[-1, 0], [0, 0], [1, 0], [2, 0]], mask.shape, mask)
    mask[0, 0] = False
    with pytest.raises(ValueError, match="inside the active source mask"):
        _indices([[0, 0], [0, 1], [1, 0], [2, 0]], mask.shape, mask)


def test_native_source_rejects_wrong_polarization(tmp_path):
    job = make_source(tmp_path)
    job["parameters"]["recorded_3ms"]["helicity"] = -1
    with pytest.raises(ValueError, match="tangent helicity"):
        execute_texture_analysis_job(job)


def test_sampled_symmetry_rejects_asymmetric_mask_and_reference():
    from fullmag.analysis.textures.recorded_3ms import _sampled_symmetry
    mask = np.ones((9, 9), dtype=bool)
    field = np.zeros((9, 9, 3))
    field[..., 2] = 1
    center = np.array([4.5e-9, 4.5e-9])
    origin = np.zeros(2)
    _, _, _, error = _sampled_symmetry(mask, field, center, origin, 1e-9)
    assert error == 0
    mask[0, 0] = False
    with pytest.raises(ValueError, match="quarter turn"):
        _sampled_symmetry(mask, field, center, origin, 1e-9)
    mask[0, 0] = True
    field[1, 2] = [1, 0, 0]
    with pytest.raises(ValueError, match="radial symmetry"):
        _sampled_symmetry(mask, field, center, origin, 1e-9)
