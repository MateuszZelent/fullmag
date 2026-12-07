from __future__ import annotations

import numpy as np

from fullmag.meshing._gmsh_extraction import _extract_mesh_data
from fullmag.meshing._gmsh_types import MeshData
from fullmag.meshing.asset_pipeline import _drop_degenerate_tetrahedra


class _FakeMeshApi:
    def __init__(self) -> None:
        # 5 nodes: node tag 10 is an unreferenced 0D Circle center at the origin.
        self._node_tags = np.array([10, 20, 30, 40, 50], dtype=np.int64)
        self._coords = np.array(
            [
                0.0, 0.0, 0.0,       # tag 10 (orphan 0D center)
                0.0, 0.0, 0.0,       # tag 20
                1e-8, 0.0, 0.0,      # tag 30
                0.0, 1e-8, 0.0,      # tag 40
                0.0, 0.0, 1e-8,      # tag 50
            ],
            dtype=np.float64,
        )

    def getNodes(self):  # noqa: N802
        return self._node_tags, self._coords, np.zeros(0, dtype=np.float64)

    def getElements(self, dim: int = -1, tag: int = -1):  # noqa: N802
        if dim == 3:
            return (
                np.array([4], dtype=np.int32),
                [np.array([1], dtype=np.int64)],
                [np.array([20, 30, 40, 50], dtype=np.int64)],
            )
        if dim == 2:
            return (
                np.array([2], dtype=np.int32),
                [np.array([2, 3, 4, 5], dtype=np.int64)],
                [
                    np.array(
                        [
                            20, 40, 30,
                            20, 30, 50,
                            20, 50, 40,
                            30, 40, 50,
                        ],
                        dtype=np.int64,
                    )
                ],
            )
        return np.zeros(0, dtype=np.int32), [], []

    def getElementProperties(self, etype: int):  # noqa: N802
        if etype == 4:
            return ("Tetrahedron 4", 3, 1, 4, np.zeros(12), 4)
        if etype == 2:
            return ("Triangle 3", 2, 1, 3, np.zeros(9), 3)
        raise ValueError(f"unsupported element type {etype}")


class _FakeModelApi:
    def __init__(self) -> None:
        self.mesh = _FakeMeshApi()


class _FakeGmsh:
    def __init__(self) -> None:
        self.model = _FakeModelApi()


def test_extract_mesh_data_compacts_unreferenced_0d_construction_nodes() -> None:
    mesh = _extract_mesh_data(_FakeGmsh(), has_physical_groups=False)
    assert mesh.n_nodes == 4
    assert mesh.vertex_identity is not None
    assert list(mesh.vertex_identity["vertex_ids"]) == [20, 30, 40, 50]
    assert mesh.elements.tolist() == [[0, 1, 2, 3]]
    assert int(mesh.cell_nodes.max()) == 3
    assert int(mesh.facet_nodes.max()) == 3


def test_drop_degenerate_tetrahedra_preserves_valid_nanoscale_sliver() -> None:
    # A valid ~40 pm nanoscale tet inside a 4 um airbox has volume ~1e-32 m^3,
    # well above the scale-relative threshold (4e-6)^3 * 1e-18 = 6.4e-35 m^3,
    # whereas an unscaled 1e-30 / 6 floor would wrongly punch an interior hole.
    nodes = np.array(
        [
            [0.0, 0.0, -2.0e-6],
            [0.0, 0.0, 2.0e-6],
            [0.0, 0.0, 0.0],
            [4.0e-11, 0.0, 0.0],
            [0.0, 4.0e-11, 0.0],
            [0.0, 0.0, 4.0e-11],
        ],
        dtype=np.float64,
    )
    elements = np.array([[2, 3, 4, 5]], dtype=np.int32)
    mesh = MeshData.from_legacy_tet4(
        nodes=nodes,
        elements=elements,
        element_markers=np.array([2], dtype=np.uint32),
        boundary_faces=np.array([[2, 4, 3]], dtype=np.int32),
        boundary_markers=np.array([2], dtype=np.uint32),
        facet_roles=np.array(["exterior"], dtype="<U16"),
    )
    fallbacks: list[str] = []
    cleaned = _drop_degenerate_tetrahedra(
        mesh,
        context="nanoscale_airbox_test",
        fallbacks_triggered=fallbacks,
    )
    assert cleaned.n_elements == 1
    assert fallbacks == []
    assert cleaned.facet_roles.tolist() == ["exterior"]
