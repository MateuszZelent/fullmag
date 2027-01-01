"""Offline checks for global-ID preserving MPI magnetization handoff."""
import copy
import hashlib

import numpy as np
import pytest

from fullmag.live.microlab_mpi_handoff import apply_handoff
from fullmag.live.microlab_mpi_spatial import SCHEMA, SpatialModel


def make_fdm():
    data = np.array([[13e-12, 800e3, 1, 0, 0], [0, 0, 0, 0, 0],
                     [10e-12, 700e3, 0, 0, 1]], dtype="<f8")
    model = SpatialModel(dict(schema=SCHEMA, engine="fdm", cells=[3, 1, 1], spacing_m=[1e-9]*3,
                              nvertices=0, ntets=0, alpha=0.02, steps=4, dt_s=1e-14), data.tobytes())
    model.grid_origin_m = (0., 0., 0.)
    layout = dict(backend="fdm", grid_cells=[3, 1, 1], cell_size=[1e-9]*3, origin_m=[0., 0., 0.],
                  total_cell_count=3, active_mask_present=True, active_mask=[True, False, True],
                  grid_fingerprint="a"*64)
    values = [[0., 1., 0.], [0., 0., 0.], [1., 0., 0.]]
    return model, make_field(model, layout, values)


def make_fem():
    vertices = np.zeros((5, 6), dtype="<f8")
    vertices[:, :3] = np.array([[0, 0, 0], [1, 0, 0], [0, 1, 0], [0, 0, 1], [0, 0, -1]]) * 1e-9
    vertices[:4, 3] = 1
    tets = np.array([([0, 1, 2, 3], 13e-12, 800e3), ([0, 2, 1, 4], 0., 0.)],
                    dtype=[("ids", "<u8", 4), ("a", "<f8"), ("ms", "<f8")])
    model = SpatialModel(dict(schema=SCHEMA, engine="fem", cells=[0, 0, 0], spacing_m=[0., 0., 0.],
                              nvertices=5, ntets=2, alpha=0.02, steps=4, dt_s=1e-14),
                         vertices.tobytes() + tets.tobytes())
    topology = vertices[:, :3].tobytes() + b"".join(
        tet["ids"].tobytes() + bytes([int(tet["ms"] > 0)]) for tet in tets)
    layout = dict(backend="fem", fe_order=1, n_nodes=4, n_elements=2, geometry_node_count=5,
                  global_vertex_ids=[0, 1, 2, 3], topology_fingerprint=hashlib.sha256(topology).hexdigest())
    return model, make_field(model, layout, [[0., 1., 0.]]*4)


def make_field(model, layout, values):
    return dict(observable="m", unit="1", step=model["steps"], time=model["steps"]*model["dt_s"],
                solver_dt=0., layout=layout, values=values,
                state_identity=dict(schema_version="magnetization_state.v1", backend=model["engine"],
                                    sample_count=len(values), layout_sha256="b"*64),
                provenance=dict(model_sha256=model["payload_sha256"]))


def clone(model, payload=None, **changes):
    desc = dict(model, **changes)
    result = SpatialModel(desc, model.payload if payload is None else bytes(payload))
    if hasattr(model, "grid_origin_m"):
        result.grid_origin_m = model.grid_origin_m
    return result


@pytest.mark.parametrize("factory", [make_fdm, make_fem])
def test_transfers_only_spins_and_preserves_original(factory):
    previous, field = factory()
    target = clone(previous, steps=7, dt_s=2e-14, field_a_m=[1., 2., 3.])
    original = target.payload
    result = apply_handoff(target, previous, field)
    assert result.payload != original and target.payload == original
    assert result["steps"] == 7 and result["field_a_m"] == [1., 2., 3.]
    assert result["payload_sha256"] == hashlib.sha256(result.payload).hexdigest()
    if result["engine"] == "fdm":
        rows = np.frombuffer(result.payload, dtype="<f8").reshape(-1, 5)
        np.testing.assert_array_equal(rows[:, 2:], field["values"])
        assert result.grid_origin_m == previous.grid_origin_m
    else:
        vertices = np.frombuffer(result.payload, dtype="<f8", count=30).reshape(5, 6)
        np.testing.assert_array_equal(vertices[:4, 3:], field["values"])
        np.testing.assert_array_equal(vertices[4, 3:], 0)


@pytest.mark.parametrize("mutation", ["origin", "spacing", "material", "active", "damping", "missing_origin"])
def test_fdm_rejects_changed_physical_mesh(mutation):
    previous, field = make_fdm()
    target = clone(previous)
    if mutation == "origin":
        target.grid_origin_m = (1e-9, 0., 0.)
    elif mutation == "spacing":
        target["spacing_m"] = [2e-9, 1e-9, 1e-9]
    elif mutation == "damping":
        target["alpha"] = 0.03
    elif mutation == "missing_origin":
        del target.grid_origin_m
    else:
        data = np.frombuffer(target.payload, dtype="<f8").reshape(-1, 5).copy()
        if mutation == "material":
            data[0, 0] *= 2
        else:
            data[1] = [13e-12, 800e3, 1., 0., 0.]
        target = clone(target, data.tobytes())
    with pytest.raises(ValueError):
        apply_handoff(target, previous, field)


@pytest.mark.parametrize("mutation", ["coordinate", "tet_order", "material", "active", "bad_tet", "orientation"])
def test_fem_rejects_changed_mesh_or_material(mutation):
    previous, field = make_fem()
    data = bytearray(previous.payload)
    vertices = np.frombuffer(data, dtype="<f8", count=30).reshape(5, 6)
    tets = np.frombuffer(data, dtype=[("ids", "<u8", 4), ("a", "<f8"), ("ms", "<f8")], offset=5*48)
    if mutation == "coordinate":
        vertices[1, 0] *= 2
    elif mutation == "tet_order":
        tets[:] = tets[::-1].copy()
    elif mutation == "material":
        tets["a"][0] *= 2
    elif mutation == "active":
        tets["ms"][0] = 0
        tets["a"][0] = 0
    elif mutation == "bad_tet":
        tets["ids"][0, 0] = 99
    else:
        tets["ids"][0, 1], tets["ids"][0, 2] = 2, 1
    target = clone(previous, data)
    with pytest.raises(ValueError):
        apply_handoff(target, previous, field)


@pytest.mark.parametrize("factory", [make_fdm, make_fem])
@pytest.mark.parametrize("mutation", ["nan", "norm", "provenance", "identity", "step", "layout", "order"])
def test_rejects_corrupted_or_misbound_field(factory, mutation):
    model, field = factory()
    field = copy.deepcopy(field)
    if mutation == "nan":
        field["values"][0][0] = float("nan")
    elif mutation == "norm":
        field["values"][0] = [2., 0., 0.]
    elif mutation == "provenance":
        field["provenance"]["model_sha256"] = "0"*64
    elif mutation == "identity":
        field["state_identity"]["backend"] = "other"
    elif mutation == "step":
        field["step"] = 2
    elif mutation == "layout":
        if model["engine"] == "fdm":
            field["layout"]["active_mask"][1] = True
        else:
            field["layout"]["topology_fingerprint"] = "0"*64
    else:
        if model["engine"] == "fdm":
            field["layout"]["origin_m"] = [1e-9, 0., 0.]
        else:
            field["layout"]["global_vertex_ids"] = [1, 0, 2, 3]
    with pytest.raises(ValueError):
        apply_handoff(model, model, field)


def test_rejects_tampered_model_payload():
    model, field = make_fdm()
    model.payload = model.payload[:-1] + bytes([model.payload[-1] ^ 1])
    with pytest.raises(ValueError, match="payload identity"):
        apply_handoff(model, model, field)


def test_rejects_backend_change():
    fdm, field = make_fdm()
    fem, _ = make_fem()
    with pytest.raises(ValueError, match="backend"):
        apply_handoff(fem, fdm, field)


@pytest.mark.parametrize("factory", [make_fdm, make_fem])
def test_bridge_rebinds_only_the_verified_source_stage(factory, tmp_path, monkeypatch):
    import json
    from fullmag.live import microlab_study_bridge as bridge

    model, field = factory()
    prev = tmp_path / "handoff"
    prev.mkdir(mode=0o700)
    receipt = dict(schema=bridge.SCHEMA, run_id="run", scene_sha256="b"*64,
                   engine=model["engine"], model=model, solve_id="first-solve",
                   steps=field["step"], summary=dict(time_s=field["time"]),
                   grid_origin_m=getattr(model, "grid_origin_m", None))
    field["provenance"].update(scene_sha256=receipt["scene_sha256"], execution={"solve_id": "first-solve"})
    files = {"m_final.json": json.dumps(field).encode(), "model.bin": model.payload,
             "mpi.json": json.dumps(receipt).encode()}
    hashes = {name: bridge._write(prev / name, data)["sha256"] for name, data in files.items()}
    envelope = dict(output_directory=str(tmp_path), engine=model["engine"], run_id="run",
                    handoff=dict(stage_id="former", stage_index=0, scene_sha256="b"*64, files=hashes))
    monkeypatch.setattr(bridge, "_grid_origin", lambda *_args: receipt["grid_origin_m"])
    result = bridge._continue_model(None, model, envelope)
    assert result.payload == apply_handoff(model, model, field).payload
    assert result.payload != model.payload
    for changed in (dict(run_id="another"), dict(engine="other"),
                    dict(handoff=dict(envelope["handoff"], scene_sha256="c"*64))):
        with pytest.raises(ValueError):
            bridge._continue_model(None, model, {**envelope, **changed})
