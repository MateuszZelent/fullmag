"""Read the stage-local mesh and component-major fields produced by autosave_zarr."""
from itertools import permutations
import json
from zipfile import ZipFile

import numpy as np
import pytest
import zarr

from fullmag.analysis.textures import TextureConfigV1, open_texture_source, track_textures


def native_mesh():
    nodes, tets, segments = [], [], []
    vectors = []
    n, h = 21, 1e-9
    for obj, offset in (("disk", 0.0), ("other", 30e-9)):
        node_start, element_start = len(nodes), len(tets)
        for z in range(2):
            for y in range(n):
                for x in range(n):
                    nodes.append([offset + x*h, y*h, z*h])
                    dx, dy = (x - 10)*h, (y - 10)*h
                    r = np.hypot(dx, dy)
                    t = min(r / (10*h), 1.0)
                    theta = np.pi * (1 - 3*t*t + 2*t*t*t)
                    if obj == "disk":
                        vectors.append([np.sin(theta)*dx/r if r else 0,
                                        np.sin(theta)*dy/r if r else 0, np.cos(theta)])
                    else:
                        vectors.append([0., 0., 1.])
        for y in range(n-1):
            for x in range(n-1):
                for order in permutations(range(3)):
                    corner = [x, y, 0]
                    ids = [node_start + (corner[2]*n + corner[1])*n + corner[0]]
                    for axis in order:
                        corner[axis] += 1
                        ids.append(node_start + (corner[2]*n + corner[1])*n + corner[0])
                    tets.append(ids)
        segments.append({"object_id": obj, "node_start": node_start, "node_count": len(nodes)-node_start,
                         "element_start": element_start, "element_count": len(tets)-element_start,
                         "boundary_face_start": 0, "boundary_face_count": 0})
    mesh = {"mesh_name": "test", "mesh_id": "test:1", "nodes": nodes,
            "cells": {"types": ["tet4"]*len(tets), "offsets": list(range(0, 4*len(tets)+1, 4)),
                      "nodes": np.asarray(tets).ravel().tolist(), "global_ordinals": list(range(len(tets))),
                      "mesh_parts": []},
            "object_segments": segments, "mesh_parts": [
                {"id": obj, "role": "magnetic_object", "object_id": obj} for obj in ("disk", "other")],
            "element_markers": [1]*len(tets), "periodic_node_pairs": [], "periodic_boundary_pairs": []}
    return mesh, np.asarray(vectors)


def write_store(tmp_path):
    mesh, m = native_mesh()
    store = tmp_path / "run.zarr"
    root = zarr.open_group(str(store), mode="w")
    stage = "stages/stage_0000_drive"
    # Solver writes one component block per row.
    rows = np.stack([m.T.ravel(), (-m).T.ravel()])
    data = root.create_dataset(f"{stage}/fields/m", data=rows)
    data.attrs.update({"quantity": "m", "dimension_order": ["sample", "value"],
                       "component_count": 3, "component_order": "xyz",
                       "storage_layout": "soa_component_major", "location": "node",
                       "scope": "full", "time_s": [0.0, 1e-12]})
    (store / stage / "fem_mesh.json").write_text(json.dumps(mesh))
    (store / stage / "manifest.json").write_text(json.dumps({"stage_id": "drive"}))
    return store


@pytest.mark.parametrize("zip_store", [False, True])
def test_native_fem_stage_uses_mesh_and_object_ownership(tmp_path, zip_store):
    store = write_store(tmp_path)
    if zip_store:
        archive = tmp_path / "run.zarr.zip"
        with ZipFile(archive, "w") as out:
            for path in store.rglob("*"):
                if path.is_file():
                    out.write(path, path.relative_to(store).as_posix())
        store = archive
    with pytest.raises(ValueError, match="Multiple native FEM"):
        open_texture_source(store, stage_id="drive")
    stream = open_texture_source(store, stage_id="drive", object_id="disk",
                                 slice_coordinate_m=0.5e-9)
    frames = list(stream)
    assert len(frames) == 2 and stream.support.discretization == "fem_p1"
    assert stream.support.object_id == "disk"
    assert [f.source_time_s for f in frames] == [0.0, 1e-12]
    assert np.allclose(frames[0].magnetization, -frames[1].magnetization)
    result = track_textures(stream, config=TextureConfigV1(texture_family="skyrmion"))
    assert [f.q_total for f in result.frame_summaries] == pytest.approx([-1., 1.], abs=1e-8)
    other = open_texture_source(store, stage_id="drive", object_id="other", slice_coordinate_m=0.5e-9)
    assert other.support.object_id == "other"
    assert track_textures(other).frame_summaries[0].q_total == pytest.approx(0, abs=1e-12)


def test_native_fem_refuses_missing_or_ambiguous_mesh(tmp_path):
    store = write_store(tmp_path)
    sidecar = store / "stages/stage_0000_drive/fem_mesh.json"
    mesh = json.loads(sidecar.read_text())
    mesh["object_segments"] = []
    sidecar.write_text(json.dumps(mesh))
    with pytest.raises(ValueError, match="unambiguous object ownership"):
        open_texture_source(store, object_id="disk")
    mesh["cells"]["types"][0] = "prism6"
    sidecar.write_text(json.dumps(mesh))
    with pytest.raises(ValueError, match="Tet4"):
        open_texture_source(store, object_id="disk")
    sidecar.unlink()
    with pytest.raises(ValueError, match="fem_mesh.json"):
        open_texture_source(store, object_id="disk")


def test_single_magnetic_object_with_explicit_mask(tmp_path):
    store = write_store(tmp_path)
    sidecar = store / "stages/stage_0000_drive/fem_mesh.json"
    mesh = json.loads(sidecar.read_text())
    first_count = mesh["object_segments"][0]["element_count"]
    mesh["object_segments"] = []
    mesh["mesh_parts"] = [{"id": "disk", "role": "magnetic_object", "object_id": "disk"},
                          {"id": "air", "role": "air"}]
    mesh["element_markers"] = [1]*first_count + [0]*(len(mesh["element_markers"])-first_count)
    sidecar.write_text(json.dumps(mesh))
    stream = open_texture_source(store, slice_coordinate_m=0.5e-9)
    assert stream.support.object_id == "disk"
    assert track_textures(stream).frame_summaries[0].q_total == pytest.approx(-1, abs=1e-8)
    with pytest.raises(ValueError, match="missing"):
        open_texture_source(store, object_id="other")
    mesh["element_markers"][0] = 2
    sidecar.write_text(json.dumps(mesh))
    with pytest.raises(ValueError, match="magnetic element mask"):
        open_texture_source(store, object_id="disk")


def test_native_fem_periodicity_requires_physical_vectors(tmp_path):
    store = write_store(tmp_path)
    sidecar = store / "stages/stage_0000_drive/fem_mesh.json"
    mesh = json.loads(sidecar.read_text())
    mesh["periodic_node_pairs"] = [{"master": 0, "slave": 1}]
    sidecar.write_text(json.dumps(mesh))
    with pytest.raises(ValueError, match="periodic mesh"):
        open_texture_source(store, object_id="disk")
    with pytest.raises(ValueError, match="physical period vectors"):
        open_texture_source(store, object_id="disk", periodic_axes=(True, False))


def test_managed_script_bundle_uses_mesh_inside_the_selected_attempt(tmp_path):
    path = tmp_path / "model.zarr"
    root = zarr.open_group(str(path), mode="w")
    root.require_group("run-live-abc/drive-attempt-1")
    store = path / "run-live-abc/drive-attempt-1/main.zarr"
    write_store(tmp_path).rename(store)
    (store / "stages/stage_0000_drive/manifest.json").write_text(
        json.dumps({"stage_id": "drive", "complete": True}))
    stream = open_texture_source(path, object_id="disk", stage_id="drive", slice_coordinate_m=0.5e-9)
    assert stream.source.run_id == "run-live-abc"
    assert [f.source_time_s for f in stream] == [0.0, 1e-12]


def test_native_fem_reopen_rejects_modified_field_or_mesh(tmp_path):
    store = write_store(tmp_path)
    opts = dict(stage_id="drive", object_id="disk", slice_coordinate_m=0.5e-9)
    stream = open_texture_source(store, **opts)
    root = zarr.open_group(str(store), mode="a")
    data = root["stages/stage_0000_drive/fields/m"]
    data[1, 0] = float(data[1, 0]) + 0.125
    with pytest.raises(ValueError, match="FEM source changed while reading"):
        list(stream)
    stream = open_texture_source(store, **opts)
    sidecar = store / "stages/stage_0000_drive/fem_mesh.json"
    mesh = json.loads(sidecar.read_text())
    mesh["mesh_name"] = "changed"
    sidecar.write_text(json.dumps(mesh))
    with pytest.raises(ValueError, match="FEM mesh changed while reading"):
        list(stream)
