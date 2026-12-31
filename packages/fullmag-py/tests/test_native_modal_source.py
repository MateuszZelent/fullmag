import copy
import hashlib
import json
import struct
from pathlib import Path

import numpy as np
import pytest

from fullmag.analysis.textures.native_modal_source import prepare_native_mode_sweeps, write_mode_sweep_zarr


def sha(b):
    return hashlib.sha256(b).hexdigest()


def fixture(n_steps=2):
    # FMMT v1, as serialized by field_store.rs, and the native eigen Zarr v2
    # layout emitted by eigen_output.rs. Two disconnected Tet4 magnetic cores.
    nodes = np.array([[0,0,0],[1,0,0],[0,1,0],[0,0,1],
                      [3,0,0],[4,0,0],[3,1,0],[3,0,1]], dtype="<f8") * 1e-9
    cells = np.array([[0,1,2,3],[4,5,6,7]], dtype="<u4")
    fmmt = b"FMMT" + bytes([1,1,0,0]) + struct.pack("<5I", 8, 2, 0, 0, 0) + bytes(4)
    fmmt += nodes.tobytes() + cells.tobytes()
    fingerprint = "sha256:" + "a"*64
    binding = {"mesh_id": "film-mesh", "topology_fingerprint": fingerprint,
               "fmmt_sha256": sha(fmmt), "element_object_ids": ["film", "film"]}
    members = {}
    def js(path, value):
        members[path] = json.dumps(value).encode()
    def array(path, shape):
        js(path + "/.zarray", {"zarr_format":2,"shape":shape,"chunks":shape,"dtype":"<f8",
            "compressor":None,"fill_value":0.0,"order":"C","filters":None,"dimension_separator":"."})
    js("eigen/mode_fields.zarr/.zattrs", {"fullmag_kind":"frequency_domain_mode_field_store",
                                          "storage_layout":"aos_xyz_complex_pairs"})
    wp = "eigen/coefficients.zarr/basis/mass_weights"
    w = np.arange(1,9,dtype="<f8").tobytes()
    members[wp + "/0"] = w
    array(wp, [8])
    js(wp + "/.zattrs", {"quantity_id":"node_mass_weights","unit":"m^3"})
    samples = []
    for s in range(n_steps):
        sample = {"source_id":f"source-{s}","physics_sha256":"b"*64,
                  "spectrum_revision":f"spectrum-{s}","parameter_value":float(s),
                  "sample_index":s,"raw_mode_indices":[0,1]}
        samples.append(sample)
        for raw in range(2):
            a = f"eigen/mode_fields.zarr/sample_{s:04}/mode_{raw:04}/vector_xyz_complex"
            values = np.zeros((8,3,2),dtype="<f8")
            values[...,0] = 1+s+raw
            values[...,1] = 0.5
            payload = values.tobytes()
            members[a + "/0.0.0"] = payload
            array(a,[8,3,2])
            js(a + "/.zattrs", {"quantity_id":"delta_m","value_kind":"complex_spatial_vector",
                "component_basis":"global_xyz","axes":["spatial_sample","component","complex"],
                "component_order":["x","y","z"],"complex_order":["real","imag"],
                "sample_index":s,"raw_mode_index":raw,"mode_field_sample_count":8})
            meta = {"schema_version":"eigen_mode.v2","sample_index":s,"raw_mode_index":raw,
                "source_spectrum_revision":f"spectrum-{s}","mode_field_id":f"analysis:eigen:sample-{s:04}:mode-{raw:04}",
                "source_mesh_identity":{"mesh_id":"film-mesh","topology_fingerprint":fingerprint,
                    "indexing":"full_domain_node_order","node_count":8},
                "storage_format":"zarr","value_kind":"complex_spatial_vector","component_basis":"global_xyz",
                "components":["x","y","z"],"zarr_dtype":"<f8","zarr_shape":[8,3,2],
                "zarr_chunk_shape":[8,3,2],"zarr_compressor":None,"mode_field_sample_count":8,
                "payload_encoding":"f64_interleaved_real_imag_xyz","zarr_store_path":"eigen/mode_fields.zarr",
                "zarr_array_path":a,"zarr_chunk_path":a+"/0.0.0","payload_sha256":"sha256:"+sha(payload),
                "phasor_convention":"exp_i_omega_t","frequency_hz":1e9+s+raw,
                "coefficients":{"mass_weights_zarr_array_path":wp,"mass_weights_zarr_chunk_path":wp+"/0",
                    "mass_weights_shape":[8],"mass_weights_count":8,"mass_weights_sha256":"sha256:"+sha(w)}}
            js(f"eigen/modes/sample_{s:04}/mode_{raw:04}.json",meta)
    def reader(path, limit):
        result = members[path]
        assert len(result) <= limit
        return result
    args = dict(fmmt=fmmt, mesh_binding=binding, object_id="film",
                core_node_indices={"core-a":[3,1,0,2],"core-b":[4,5,6,7]},
                samples=samples, phasor_convention="exp_minus_i_omega_t",
                parameter_name="bias", parameter_units="T")
    return reader, members, args


def test_native_vectors_mapped_to_separate_core_groups(tmp_path):
    reader, _, args = fixture()
    groups = prepare_native_mode_sweeps(reader, **args)
    assert set(groups) == {"core-a","core-b"}
    a = groups["core-a"]
    assert a["attrs"]["source_node_indices"] == [0,1,2,3]
    assert a["arrays"]["mode_vectors_ri"].shape == (2,2,4,3,2)
    assert np.all(a["arrays"]["mode_vectors_ri"][...,1] == -0.5)
    assert np.array_equal(a["arrays"]["weights"], [1,2,3,4])
    assert np.array_equal(groups["core-b"]["arrays"]["weights"], [5,6,7,8])
    path = tmp_path / "core.zarr"
    write_mode_sweep_zarr(path, a)
    assert json.loads((path/"mode_sweep/.zattrs").read_text())["core_id"] == "core-a"
    raw = (path/"mode_sweep/mode_vectors_ri/0.0.0.0.0").read_bytes()
    assert np.array_equal(np.frombuffer(raw, dtype="<f8").reshape(2,2,4,3,2), a["arrays"]["mode_vectors_ri"])
    with pytest.raises(FileExistsError):
        write_mode_sweep_zarr(path, a)


def test_wrong_mesh_or_unmapped_or_overlapping_core_rejected():
    reader, _, args = fixture()
    for change in (
        {"fmmt":args["fmmt"] + b"x"},
        {"core_node_indices":{"a":[0,1],"b":[1,2]}},
        {"core_node_indices":{"a":[8]}},
        {"object_id":"other"},
        {"mesh_binding":{**args["mesh_binding"],"element_object_ids":["film","other"]},
         "core_node_indices":{"a":[4]}},
    ):
        with pytest.raises(ValueError):
            prepare_native_mode_sweeps(reader, **{**args, **change})


def test_corrupt_field_and_wrong_phasor_rejected():
    reader, members, args = fixture()
    path = "eigen/mode_fields.zarr/sample_0000/mode_0000/vector_xyz_complex/0.0.0"
    members[path] = bytes(len(members[path]))
    with pytest.raises(ValueError, match="checksum"):
        prepare_native_mode_sweeps(reader, **args)
    reader, members, args = fixture()
    mp = "eigen/modes/sample_0000/mode_0000.json"
    meta = json.loads(members[mp])
    meta["phasor_convention"] = "unknown"
    members[mp] = json.dumps(meta).encode()
    with pytest.raises(ValueError, match="phasor"):
        prepare_native_mode_sweeps(reader, **args)


def test_changed_topology_or_weights_rejected():
    reader, members, args = fixture()
    mp = "eigen/modes/sample_0001/mode_0000.json"
    meta = json.loads(members[mp])
    meta["source_mesh_identity"]["topology_fingerprint"] = "c"*64
    members[mp] = json.dumps(meta).encode()
    with pytest.raises(ValueError, match="mesh identity"):
        prepare_native_mode_sweeps(reader, **args)
    reader, members, args = fixture()
    meta = json.loads(members[mp])
    meta["zarr_chunk_path"] = "../outside"
    members[mp] = json.dumps(meta).encode()
    with pytest.raises(ValueError, match="path"):
        prepare_native_mode_sweeps(reader, **args)


def test_native_v2_topology_and_trailing_or_quadratic_rejected():
    reader, _, args = fixture()
    v1 = args["fmmt"]
    nodes = v1[32:32 + 8*3*8]
    cells = v1[32 + 8*3*8:]
    header = b"FMMT" + bytes([2, 1, 0, 0]) + struct.pack(
        "<10I", 8, 2, 0, 8, 0, 0, 0, 64, 0, 0) + bytes(16)
    def section(data, raw):
        data += bytes((-len(data)) % 8)
        return data + raw
    fmmt = header
    for raw in (nodes, struct.pack("<2I", 1, 1), struct.pack("<3I", 0, 4, 8),
                cells, b"", b"", struct.pack("<I", 0), b"", b"", b""):
        fmmt = section(fmmt, raw)
    binding = {**args["mesh_binding"], "fmmt_sha256":sha(fmmt)}
    groups = prepare_native_mode_sweeps(reader, **{**args, "fmmt":fmmt, "mesh_binding":binding})
    assert groups["core-a"]["attrs"]["source_node_indices"] == [0,1,2,3]
    for invalid in (fmmt + b"bad", fmmt[:4] + bytes([3]) + fmmt[5:]):
        with pytest.raises(ValueError):
            prepare_native_mode_sweeps(reader, **{**args, "fmmt":invalid,
                "mesh_binding":{**binding, "fmmt_sha256":sha(invalid)}})


def test_zarr_v2_round_trip_when_available(tmp_path):
    zarr = pytest.importorskip("zarr")
    reader, _, args = fixture(3)
    group = prepare_native_mode_sweeps(reader, **args)["core-a"]
    path = tmp_path / "core.zarr"
    write_mode_sweep_zarr(path, group)
    loaded = zarr.open(str(path), mode="r")["mode_sweep"]
    assert loaded.attrs["source_ids"] == group["attrs"]["source_ids"]
    assert loaded.attrs["physics_sha256"] == group["attrs"]["physics_sha256"]
    assert loaded.attrs["phasor_convention"] == "exp_minus_i_omega_t"
    for name, array in group["arrays"].items():
        assert np.array_equal(loaded[name][...], array)


def test_invalid_output_does_not_create_destination(tmp_path):
    reader, _, args = fixture()
    group = prepare_native_mode_sweeps(reader, **args)["core-a"]
    group["arrays"]["weights"][0] = np.nan
    path = tmp_path / "invalid.zarr"
    with pytest.raises(ValueError, match="array"):
        write_mode_sweep_zarr(path, group)
    assert not path.exists()
