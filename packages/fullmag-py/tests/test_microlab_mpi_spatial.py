"""Spatial CPU MPI uses a binary payload bound to the exact authenticated Solve."""
from dataclasses import replace
import base64
import hashlib
import json
import struct

import pytest
import fullmag as fm
from fullmag.live import microlab_mpi_solve as mpi
from fullmag.live.microlab_pool import MicroLabPoolError
from test_microlab_mpi_solve import problem, REQUEST, WORKER, SOLVE


def cylinder(*, radius=10e-9, cell=5e-9):
    p = problem("fdm")
    magnet = replace(p.magnets[0], geometry=fm.Cylinder(radius=radius, height=10e-9, name="body"),
                     m0=fm.texture.vortex(core_radius=4e-9))
    return replace(p, magnets=[magnet], discretization=fm.DiscretizationHints(fdm=fm.FDM(cell=(cell,)*3)))


def test_masked_cylinder_uses_real_samples_and_x_fastest_order():
    model = mpi._lower(cylinder(), "fdm", 7)
    assert model["schema"] == "fullmag.cpu_mpi.model.v2"
    assert model["cells"] == [4, 4, 2] and model["integrator"] == "rk4"
    assert model["payload_sha256"] == hashlib.sha256(model.payload).hexdigest()
    assert model["payload_bytes"] == 32 * 40 == len(model.payload)
    assert "payload" not in json.loads(json.dumps(model))
    values = list(struct.iter_unpack("<5d", model.payload))
    assert values[0] == values[15] == (0.,)*5
    assert sum(v[1] > 0 for v in values) == 24
    assert values[1][:2] == (13e-12, 8e5)
    assert values[1][2:] != values[2][2:]
    assert values[1] == pytest.approx(values[17])
    assert mpi._lower(cylinder(), "fdm", 7).payload == model.payload


def test_two_spatial_materials_keep_the_gap_and_spin_direction():
    p = problem("fdm")
    body = p.magnets[0]
    magnets = [
        replace(body, name="left", geometry=fm.Box(name="a", size=(10e-9,)*3).translate((-10e-9,0,0))),
        replace(body, name="right", geometry=fm.Box(name="b", size=(10e-9,)*3).translate((10e-9,0,0)),
                material=fm.Material(name="other", Ms=4e5, A=11e-12, alpha=.5),
                m0=fm.texture.uniform(0,1,0)),
    ]
    model = mpi._lower(replace(p, magnets=magnets), "fdm", 2)
    assert model["cells"] == [6, 2, 2]
    values = list(struct.iter_unpack("<5d", model.payload))
    assert values[0] == (13e-12, 8e5, 1., 0., 0.)
    assert values[2] == values[3] == (0.,)*5
    assert values[4] == (11e-12, 4e5, 0., 1., 0.)
    with pytest.raises(ValueError):
        mpi._lower(replace(p, magnets=[magnets[0], replace(magnets[1], geometry=magnets[0].geometry)]), "fdm", 2)


def test_explicit_adaptive_controls_survive_the_wire_without_rk4_fallback():
    p = cylinder()
    adapt = fm.AdaptiveTimestep(dt_initial=1e-13, dt_min=1e-16, dt_max=1e-12, atol=1e-9, rtol=1e-5)
    dyn = fm.LLG(integrator="rk45", adaptive_timestep=adapt)
    model = mpi._lower(replace(p, study=fm.TimeEvolution(dynamics=dyn, outputs=[])), "fdm", 8)
    assert model["integrator"] == "rk45" and model["dt_s"] == 1e-13
    for name in ("atol", "rtol", "dt_min", "dt_max", "safety", "growth_limit", "shrink_limit"):
        assert model[name] == getattr(adapt, name)
    with pytest.raises(ValueError):
        mpi._lower(replace(p, energy=[fm.Exchange(), fm.UniaxialAnisotropy(1e3)]), "fdm", 1)


def test_model_transfer_is_bound_to_attempt_and_receipt():
    model = mpi._lower(cylinder(radius=60e-9), "fdm", 2)
    identity = mpi._identity(REQUEST, WORKER, SOLVE)
    payload = bytearray()

    def send(q):
        assert q["operation"] == "stage_cpu_mpi_model"
        assert all(q[k] == v for k,v in identity.items())
        assert len(json.dumps(q)) < 65536
        assert q["offset"] == len(payload)
        chunk = base64.b64decode(q["data_b64"], validate=True)
        payload.extend(chunk)
        return {k:v for k,v in q.items() if k != "data_b64"} | {"accepted_bytes": len(chunk)}

    mpi._stage_model(send, identity, model)
    assert len(payload) > 45000 and bytes(payload) == model.payload
    with pytest.raises(MicroLabPoolError):
        mpi._stage_model(lambda q: dict(q, expected_attempt_id="other"), identity, model)
    with pytest.raises((ValueError, MicroLabPoolError)):
        mpi._stage_model(lambda q: pytest.fail("No payload"), identity, dict(model))


def test_legacy_random_uses_native_full_grid_indices_before_mask():
    import numpy as np
    from fullmag.init.magnetization import RandomMagnetization
    from fullmag.meshing import realize_fdm_grid_asset

    p = cylinder()
    p = replace(p, magnets=[replace(p.magnets[0], m0=RandomMagnetization(42))])
    model = mpi._lower(p, "fdm", 1)
    records = np.frombuffer(model.payload, dtype="<f8").reshape(-1, 5)
    asset = realize_fdm_grid_asset(p.magnets[0].geometry, p.discretization.fdm)
    mask = asset.mask.ravel()
    # Values from fullmag-plan's generate_random_unit_vectors(42, ...).
    first = np.array([
        [-0.5388560806407512, 0.8115016127098195, -0.22605144751991824],
        [0.542419855183652, -0.8117275672010811, 0.21651572078803083],
        [-0.6228055668684942, -0.5122809477359257, -0.5913386986020748],
        [0.7189233003336365, 0.08669933413897421, -0.689661158611423],
        [0.20043963166191903, -0.03320748480860692, -0.9791431034388796],
    ])
    for index in range(len(first)):
        np.testing.assert_allclose(records[index, 2:], first[index] if mask[index] else 0, atol=1e-14)
    assert np.array_equal(records[:, 1] > 0, mask)
    assert mpi._lower(p, "fdm", 1).payload == model.payload


def test_sampled_field_is_indexed_on_the_full_voxel_grid():
    import numpy as np
    from fullmag.init.magnetization import SampledMagnetization
    from fullmag.meshing import realize_fdm_grid_asset

    p = cylinder()
    asset = realize_fdm_grid_asset(p.magnets[0].geometry, p.discretization.fdm)
    values = [(1., 0., 0.) if i % 2 else (0., 1., 0.) for i in range(asset.mask.size)]
    p = replace(p, magnets=[replace(p.magnets[0], m0=SampledMagnetization(values))])
    model = mpi._lower(p, "fdm", 1)
    records = np.frombuffer(model.payload, dtype="<f8").reshape(-1, 5)
    mask = asset.mask.ravel()
    np.testing.assert_array_equal(records[mask, 2:], np.asarray(values)[mask])
    np.testing.assert_array_equal(records[~mask, 2:], 0)
    bad = replace(p, magnets=[replace(p.magnets[0], m0=SampledMagnetization(values[:int(mask.sum())]))])
    with pytest.raises(ValueError, match="sample points"):
        mpi._lower(bad, "fdm", 1)


def test_preset_random_remains_coordinate_based():
    import numpy as np
    from fullmag.init.preset_eval_v2 import evaluate_preset_texture_v2
    from fullmag.meshing import realize_fdm_grid_asset
    from fullmag.model.problem import _fdm_cell_centers_from_asset

    p = cylinder()
    p = replace(p, magnets=[replace(p.magnets[0], m0=fm.texture.random(42))])
    asset = realize_fdm_grid_asset(p.magnets[0].geometry, p.discretization.fdm)
    points = _fdm_cell_centers_from_asset(asset.to_ir("body"))
    expected = evaluate_preset_texture_v2("random", {"seed": 42}, points).values
    records = np.frombuffer(mpi._lower(p, "fdm", 1).payload, dtype="<f8").reshape(-1, 5)
    mask = asset.mask.ravel()
    np.testing.assert_allclose(records[mask, 2:], np.asarray(expected)[mask], atol=1e-14)
