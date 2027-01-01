"""Fullmag MeshIR materialization and the packed CPU MPI FEM wire format."""

from collections import Counter
from itertools import permutations, product
import json

import numpy as np
import pytest

import fullmag as fm
from fullmag.live.microlab_mpi_fem import _encode, spatial_fem
from fullmag.meshing.gmsh_bridge import MeshData


def grid_mesh(*, air):
    # A conforming six-tet subdivision of each cube, with a central magnetic cube.
    side = 4 if air else 2
    ijk = list(product(range(side), repeat=3))
    lookup = {p: i for i, p in enumerate(ijk)}
    nodes = (np.asarray(ijk, dtype=float) - (side - 1) / 2) * 1e-9
    tets, markers = [], []
    for base in product(range(side - 1), repeat=3):
        for axes in permutations(range(3)):
            pos = list(base)
            tet = [lookup[tuple(pos)]]
            for axis in axes:
                pos[axis] += 1
                tet.append(lookup[tuple(pos)])
            tets.append(tet)
            markers.append(int(not air or base == (1, 1, 1)))
    faces = Counter(tuple(sorted(t[:i] + t[i + 1:])) for t in tets for i in range(4))
    boundary = [list(f) for f, n in faces.items() if n == 1]
    return MeshData.from_legacy_tet4(
        nodes=nodes, elements=tets, element_markers=markers,
        boundary_faces=boundary, boundary_markers=[1] * len(boundary),
    )


def problem(*, mesh=None, demag=False):
    return fm.Problem(
        name="wire",
        magnets=[fm.Ferromagnet(name="body", geometry=fm.Box(name="body", size=(1e-9,) * 3),
            material=fm.Material(name="Py", Ms=800e3, A=13e-12, alpha=.01),
            m0=fm.texture.uniform(3, 4, 0))],
        energy=[fm.Exchange()] + ([fm.Demag(model="airbox", variant="dirichlet")] if demag else []),
        study=fm.TimeEvolution(dynamics=fm.LLG(fixed_timestep=1e-13, integrator="rk4"), outputs=[]),
        discretization=fm.DiscretizationHints(fem=fm.FEM(order=1, hmax=1e-9, mesh=mesh)),
    )


def unpack(info, raw):
    n, t = info["nvertices"], info["ntets"]
    assert info["cells"] == [0, 0, 0] and info["spacing_m"] == [0., 0., 0.]
    assert len(raw) == 48 * (n + t)
    vertices = np.frombuffer(raw, dtype="<f8", count=n * 6).reshape(n, 6)
    cells = np.frombuffer(raw, dtype=[("v", "<u8", (4,)), ("a", "<f8"), ("ms", "<f8")], offset=n * 48)
    return vertices, cells


def test_file_backed_fullmag_mesh_materializes(tmp_path, monkeypatch):
    monkeypatch.setenv("FULLMAG_FEM_MESH_CACHE_DIR", "")
    mesh = grid_mesh(air=False)
    path = tmp_path / "mesh.json"
    path.write_text(json.dumps(mesh.to_ir("body")))
    p = problem(mesh=str(path))
    ir = p.to_ir(requested_backend=fm.BackendTarget.FEM, include_geometry_assets=False)
    info, raw = spatial_fem(p, ir, demag=False)
    vertices, cells = unpack(info, raw)
    np.testing.assert_array_equal(vertices[:, :3], mesh.nodes)
    np.testing.assert_allclose(vertices[:, 3:], np.tile([.6, .8, 0], (len(mesh.nodes), 1)))
    np.testing.assert_array_equal(cells["a"], np.full(len(cells), 13e-12))
    np.testing.assert_array_equal(cells["ms"], np.full(len(cells), 800e3))


def test_shared_domain_preserves_air_and_physical_markers(monkeypatch):
    p = problem(demag=True)
    ir = p.to_ir(requested_backend=fm.BackendTarget.FEM, include_geometry_assets=False)
    mesh = grid_mesh(air=True)
    assets = {"fem_domain_mesh_asset": {
        "mesh": mesh.to_ir("study_domain"),
        "region_markers": [{"geometry_name": "body", "marker": 1}],
        "object_region_markers": [],
    }}
    monkeypatch.setattr(type(p), "to_ir", lambda *args, **kwargs: {"geometry_assets": assets})
    info, raw = spatial_fem(p, ir, demag=True)
    vertices, cells = unpack(info, raw)
    magnetic = np.asarray(mesh.element_markers) == 1
    assert np.count_nonzero(magnetic) == 6
    np.testing.assert_array_equal(cells["ms"], np.where(magnetic, 800e3, 0))
    np.testing.assert_array_equal(cells["a"], np.where(magnetic, 13e-12, 0))
    used = np.zeros(len(vertices), dtype=bool)
    used[cells["v"][magnetic].ravel()] = True
    np.testing.assert_allclose(vertices[used, 3:], np.tile([.6, .8, 0], (used.sum(), 1)))
    np.testing.assert_array_equal(vertices[~used, 3:], 0)
    assets["fem_domain_mesh_asset"]["region_markers"][0]["marker"] = 2
    with pytest.raises(ValueError, match="unmapped"):
        spatial_fem(p, ir, demag=True)


def test_demag_rejects_magnetic_exterior_and_invalid_mesh():
    mesh = grid_mesh(air=False)
    xyz = mesh.nodes
    tets = mesh.elements
    a = np.full(len(tets), 13e-12)
    ms = np.full(len(tets), 800e3)
    m = np.tile([1., 0., 0.], (len(xyz), 1))
    with pytest.raises(ValueError, match="air"):
        _encode(xyz, tets, a, ms, m, demag=True)
    with pytest.raises(ValueError, match="Duplicate|Degenerate"):
        broken = tets.copy()
        broken[0, 0] = broken[0, 1]
        _encode(xyz, broken, a, ms, m, demag=False)
    with pytest.raises(ValueError, match="vertex"):
        _encode(xyz, tets, a, ms, m * 2, demag=False)


@pytest.mark.parametrize("shape", ["box", "sphere"])
@pytest.mark.parametrize("demag", [False, True])
def test_generated_geometry_when_gmsh_available(monkeypatch, shape, demag):
    pytest.importorskip("gmsh")
    from dataclasses import replace

    monkeypatch.setenv("FULLMAG_FEM_MESH_CACHE_DIR", "")
    p = problem(demag=demag)
    if shape == "sphere":
        p = replace(p, magnets=[replace(p.magnets[0], geometry=fm.Sphere(5e-10, name="body"))])
    if demag:
        p = replace(p, runtime_metadata={"study_universe": {
            "mode": "manual", "size": [3e-9] * 3, "center": [0., 0., 0.], "padding": [0., 0., 0.],
        }})
    ir = p.to_ir(requested_backend=fm.BackendTarget.FEM, include_geometry_assets=False)
    info, raw = spatial_fem(p, ir, demag=demag)
    _, cells = unpack(info, raw)
    assert np.any(cells["ms"] == 800e3)
    assert bool(np.any(cells["ms"] == 0)) == demag


def test_multiple_material_markers_and_shared_vertex_conflict(monkeypatch):
    from dataclasses import replace

    p = problem()
    first = p.magnets[0]
    second = fm.Ferromagnet(
        name="other", geometry=fm.Box(name="other", size=(1e-9,) * 3),
        material=fm.Material(name="Other", Ms=1.1e6, A=20e-12, alpha=.01),
        m0=fm.texture.uniform(3, 4, 0),
    )
    p = replace(p, magnets=[first, second])
    ir = p.to_ir(requested_backend=fm.BackendTarget.FEM, include_geometry_assets=False)
    mesh = grid_mesh(air=False).to_ir("shared")
    mesh["element_markers"] = [1, 1, 1, 2, 2, 2]
    assets = {"fem_domain_mesh_asset": {"mesh": mesh, "region_markers": [
        {"geometry_name": "body", "marker": 1}, {"geometry_name": "other", "marker": 2},
    ]}}
    monkeypatch.setattr(type(p), "to_ir", lambda *args, **kwargs: {"geometry_assets": assets})
    info, raw = spatial_fem(p, ir, demag=False)
    _, cells = unpack(info, raw)
    np.testing.assert_array_equal(cells["ms"], [800e3] * 3 + [1.1e6] * 3)
    np.testing.assert_array_equal(cells["a"], [13e-12] * 3 + [20e-12] * 3)
    ir["magnets"][1]["initial_magnetization"] = fm.texture.uniform(0, 0, 1).to_ir()
    with pytest.raises(ValueError, match="Discontinuous"):
        spatial_fem(p, ir, demag=False)


def test_spatial_texture_uses_fullmag_sampler(monkeypatch):
    from dataclasses import replace
    from fullmag.model.domain_frame import geometry_bounds
    from fullmag.model.problem import _object_transform_for_magnet_geometry
    from fullmag.runtime.initial_state import prepare_initial_magnetization

    p = problem()
    magnet = replace(p.magnets[0], m0=fm.texture.vortex(circulation=1, core_polarity=1, core_radius=2e-10))
    p = replace(p, magnets=[magnet])
    ir = p.to_ir(requested_backend=fm.BackendTarget.FEM, include_geometry_assets=False)
    mesh = grid_mesh(air=False).to_ir("body")
    assets = {"fem_mesh_assets": [{"geometry_name": "body", "mesh": mesh}]}
    monkeypatch.setattr(type(p), "to_ir", lambda *args, **kwargs: {"geometry_assets": assets})
    info, raw = spatial_fem(p, ir, demag=False)
    vertices, _ = unpack(info, raw)
    expected = prepare_initial_magnetization(
        ir["magnets"][0]["initial_magnetization"], vertices[:, :3],
        object_transform=_object_transform_for_magnet_geometry(magnet.geometry),
        target_bounds=geometry_bounds(magnet.geometry),
    )
    np.testing.assert_allclose(vertices[:, 3:], expected, atol=1e-14)
    assert np.unique(vertices[:, 3:], axis=0).shape[0] > 1


def test_direct_fem_materializer_rejects_p2_before_mesh_import(monkeypatch):
    from dataclasses import replace
    p = problem()
    ir = p.to_ir(requested_backend=fm.BackendTarget.FEM, include_geometry_assets=False)
    p = replace(p, discretization=fm.DiscretizationHints(
        fem=fm.FEM(order=1, hmax=1e-9, magnetization_order=2)))
    monkeypatch.setattr(type(p), "to_ir", lambda *_a, **_kw: pytest.fail("No mesh import"))
    with pytest.raises(ValueError, match="P1 magnetization"):
        spatial_fem(p, ir, demag=False)


def test_legacy_random_uses_sorted_magnetic_nodes(monkeypatch):
    from dataclasses import replace
    from fullmag.init.magnetization import RandomMagnetization

    p = problem(demag=True)
    p = replace(p, magnets=[replace(p.magnets[0], m0=RandomMagnetization(42))])
    ir = p.to_ir(requested_backend=fm.BackendTarget.FEM, include_geometry_assets=False)
    mesh = grid_mesh(air=True)
    assets = {"fem_domain_mesh_asset": {"mesh": mesh.to_ir("study_domain"),
              "region_markers": [{"geometry_name": "body", "marker": 1}]}}
    monkeypatch.setattr(type(p), "to_ir", lambda *_a, **_kw: {"geometry_assets": assets})
    info, raw = spatial_fem(p, ir, demag=True)
    vertices, cells = unpack(info, raw)
    magnetic_nodes = np.unique(cells["v"][cells["ms"] > 0])
    np.testing.assert_allclose(vertices[magnetic_nodes[0], 3:],
        [-0.5388560806407512, 0.8115016127098195, -0.22605144751991824], atol=1e-14)
    np.testing.assert_allclose(vertices[magnetic_nodes[1], 3:],
        [0.542419855183652, -0.8117275672010811, 0.21651572078803083], atol=1e-14)
