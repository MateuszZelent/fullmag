"""Private live IPC wire format and legacy source compatibility."""
import hashlib
import json
import os

import numpy as np
import pytest

from fullmag.analysis.textures.live import _decode_live_magnetization, _process_file
from fullmag.analysis.textures.models import array_sha256
from fullmag.analysis.textures.sources import _live_array_sha256, open_texture_source


def write_wire(directory, values):
    raw = np.asarray(values, dtype="<f8").tobytes()
    (directory / "magnetization.f64le").write_bytes(raw)
    return {
        "schema": "fullmag.live_texture_magnetization.v1", "dtype": "f64_le",
        "count": len(raw) // 8, "byte_length": len(raw),
        "sha256": hashlib.sha256(raw).hexdigest(),
    }


def fdm():
    return {
        "kind": "active_session_snapshot", "session_id": "s", "session_epoch": 1,
        "object_id": "film", "plane": "xy", "layer": 0,
        "grid": {"nx": 8, "ny": 8, "nz": 1},
        "cell_size_m": [1e-9] * 3, "origin_m": [0.0] * 3,
        "periodic_axes": [False, False], "object_is_full_grid": True,
        "time_s": 1e-12, "time_kind": "physical_s", "step": 1,
    }


def fem():
    return {
        "kind": "active_fem_snapshot", "session_id": "s", "session_epoch": 1,
        "nodes_world_m": (np.array([
            [0, 0, 0], [1, 0, 0], [0, 1, 0], [0, 0, 1],
            [10, 0, 0], [11, 0, 0], [10, 1, 0], [10, 0, 1],
        ]) * 1e-9).tolist(),
        "elements": [[0, 1, 2, 3], [4, 5, 6, 7]],
        "element_object_ids": ["left", "right"], "object_id": "right",
        "plane": "xy", "slice_coordinate_m": 0.5e-9,
        "periodic_axes": [False, False], "time_s": 1e-12,
        "time_kind": "physical_s", "step": 1,
    }


@pytest.mark.parametrize("kind", ["fdm", "fem"])
def test_binary_matches_legacy_physical_source(tmp_path, kind):
    snapshot = fdm() if kind == "fdm" else fem()
    n = 64 if kind == "fdm" else 8
    values = np.tile([0.0, 0.0, 1.0], (n, 1))
    descriptor = write_wire(tmp_path, values)
    binary = _decode_live_magnetization(tmp_path, {
        "snapshot": snapshot, "magnetization_binary": descriptor,
    })
    legacy = dict(snapshot)
    if kind == "fdm":
        legacy["latest_magnetization"] = values.ravel().tolist()
    else:
        legacy["magnetization"] = values.tolist()
        # Older Rust requests carried both names.
        legacy["latest_magnetization"] = values.ravel().tolist()
    a, b = open_texture_source(binary), open_texture_source(legacy)
    assert a.source.content_hash == b.source.content_hash
    np.testing.assert_array_equal(next(iter(a)).magnetization, next(iter(b)).magnetization)
    assert _live_array_sha256(values) == array_sha256(values)


@pytest.mark.parametrize("full", [True, False])
def test_compact_mask_matches_explicit_fdm_membership_and_identity(tmp_path, full):
    snapshot = fdm()
    del snapshot["object_is_full_grid"]
    snapshot["grid"]["nx"] = 7
    snapshot["grid"]["ny"] = 5
    values = np.tile([0.0, 0.0, 1.0], (35, 1))
    mask = np.ones(35, dtype=bool)
    if not full:
        mask[[0, 9, 18, 30]] = False
    data = np.packbits(mask, bitorder="little").tobytes()
    compact = {"encoding": "lsb0_hex_v1", "cell_count": 35, "bytes_hex": data.hex(),
               "sha256": hashlib.sha256(data).hexdigest()}
    descriptor = write_wire(tmp_path, values)

    def decode(**extra):
        return _decode_live_magnetization(tmp_path, {
            "snapshot": {**snapshot, **extra}, "magnetization_binary": descriptor,
        })

    live = open_texture_source(decode(active_mask_lsb0=compact))
    legacy = open_texture_source(decode(active_mask=mask.tolist()))
    assert live.source == legacy.source
    assert live.support.space_fingerprint() == legacy.support.space_fingerprint()
    assert next(iter(live)).frame_id == next(iter(legacy)).frame_id
    np.testing.assert_array_equal(live.support.active_mask, mask.reshape((5, 7)))
    with pytest.raises(ValueError, match="Ambiguous"):
        decode(active_mask_lsb0=compact, active_mask=mask.tolist())
    with pytest.raises(ValueError, match="Ambiguous"):
        decode(active_mask_lsb0=compact, object_is_full_grid=True)
    for bad in (dict(compact, sha256="0" * 64), dict(compact, cell_count=34),
                dict(compact, bytes_hex="  " + data[1:].hex(), sha256=hashlib.sha256(data[1:]).hexdigest())):
        with pytest.raises(ValueError, match="mask"):
            decode(active_mask_lsb0=bad)


def test_wire_rejects_bad_headers_corruption_and_ambiguous_sources(tmp_path):
    snapshot = fdm()
    values = np.tile([0.0, 0.0, 1.0], (64, 1))
    descriptor = write_wire(tmp_path, values)
    request = {"snapshot": snapshot, "magnetization_binary": descriptor}
    for change in (
        {"dtype": "f32_le"}, {"schema": "unknown"}, {"count": True},
        {"byte_length": 1}, {"sha256": "Z" * 64}, {"path": "/tmp/elsewhere"},
        {"count": 3, "byte_length": 24},
    ):
        with pytest.raises(ValueError):
            _decode_live_magnetization(tmp_path, {**request, "magnetization_binary": {**descriptor, **change}})
    with pytest.raises(ValueError, match="Ambiguous"):
        _decode_live_magnetization(tmp_path, {**request, "snapshot": {**snapshot, "latest_magnetization": []}})
    path = tmp_path / "magnetization.f64le"
    path.write_bytes(b"\x00" * descriptor["byte_length"])
    with pytest.raises(ValueError, match="checksum"):
        _decode_live_magnetization(tmp_path, request)
    path.write_bytes(b"")
    with pytest.raises(ValueError, match="size"):
        _decode_live_magnetization(tmp_path, request)


def test_wire_rejects_nonfinite_and_nonregular_files(tmp_path):
    values = np.tile([0.0, 0.0, 1.0], (64, 1))
    values[0, 0] = np.nan
    descriptor = write_wire(tmp_path, values)
    request = {"snapshot": fdm(), "magnetization_binary": descriptor}
    with pytest.raises(ValueError, match="non-finite"):
        _decode_live_magnetization(tmp_path, request)
    if hasattr(os, "O_NOFOLLOW"):
        path = tmp_path / "magnetization.f64le"
        path.rename(tmp_path / "other")
        path.symlink_to(tmp_path / "other")
        with pytest.raises(OSError):
            _decode_live_magnetization(tmp_path, request)


def test_process_file_legacy_and_binary_match(tmp_path):
    values = np.tile([0.0, 0.0, 1.0], (64, 1))
    descriptor = write_wire(tmp_path, values)
    base = {"analysis_id": "a", "sequence": 0}
    request, output = tmp_path / "request.json", tmp_path / "output.json"
    request.write_text(json.dumps({**base, "snapshot": fdm(), "magnetization_binary": descriptor}))
    _process_file(request, output)
    binary = json.loads(output.read_text())
    request.write_text(json.dumps({**base, "snapshot": {**fdm(), "latest_magnetization": values.ravel().tolist()}}))
    _process_file(request, output)
    assert binary == json.loads(output.read_text())
