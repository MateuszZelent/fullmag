"""Verify the 28-rod CAD reconstruction against the pinned COMSOL interfaces.

Run with packages/fullmag-py/src on PYTHONPATH, in the Zenodo data directory.
Data by M. Gołębiewski and M. Krawczyk, doi:10.5281/zenodo.18552513 (CC BY 4.0).
"""
from pathlib import Path
import json
from fullmag.runtime.loader import load_problem_from_script

import numpy as np
from scipy.sparse import coo_matrix
from scipy.sparse.csgraph import connected_components

from fullmag import Transform, Translate
from fullmag.meshing._cad_entities import _operands
from source_sections import mph_mesh


def compare(model, triangles):
    points, idx = np.unique(triangles.reshape(-1, 3), axis=0, return_inverse=True)
    idx = idx.reshape(-1, 3)
    graph = coo_matrix(
        (np.ones(idx.size), (idx.ravel(), np.roll(idx, 1, axis=1).ravel())),
        shape=(len(points), len(points)),
    )
    count, labels = connected_components(graph, directed=False)
    if count != 2:
        raise ValueError("Both connected Ni interfaces are required.")
    outer = labels[points[:, 0].argmax()]
    reports = {}
    for inner, stack in enumerate((model.base, model.tool)):
        vertices = points[(labels != outer) == inner]
        residual = np.full(len(vertices), np.inf)
        layers = list(_operands(stack))
        counts = []
        for i, leaf in enumerate(layers):
            if isinstance(leaf, Translate):
                leaf = Transform(leaf.geometry, translation=leaf.offset)
            np.testing.assert_allclose(leaf.translation[:2], 0, atol=1e-20)
            np.testing.assert_allclose(leaf.scale, 1)
            np.testing.assert_allclose(leaf.pivot, 0)
            q = (0, 0, 0, 1) if i % 2 else (0, 0, .5**.5, .5**.5)
            np.testing.assert_allclose(leaf.rotation_quat, q)
            spec = leaf.child.spec
            assert spec.layers == 1 and not spec.shell_thickness
            counts.append(spec.rods_per_layer)
            along, across, z = vertices.T
            if i % 2 == 0:
                along, across = across, -along
            dz = z - leaf.translation[2] * 1e9
            extension = np.maximum(0., np.abs(along) - spec.straight_half_length * 1e9)
            for rod in spec.rods():
                radial = np.hypot(across - rod.center[1] * 1e9, extension)
                level = np.hypot(radial / (spec.radius * 1e9), dz / (spec.half_height * 1e9))
                residual = np.minimum(residual, level - 1.)
        assert counts == [4, 4, 3, 3] * 2
        maximum = float(np.max(np.abs(residual)))
        if not maximum < 1e-5:
            raise ValueError(f"Interface {inner} normalized residual {maximum}")
        reports["inner" if inner else "outer"] = dict(
            vertices=len(vertices), max_abs_residual=maximum, rods=sum(counts),
        )
    return reports


if __name__ == "__main__":
    if not __debug__:
        raise SystemExit("Run with assertions enabled")
    example = Path(__file__).resolve().parents[2] / "examples/fem_woodpile_ni_28.py"
    loaded = load_problem_from_script(example, lightweight_assets=True)
    shape = loaded.problem.magnets[0].geometry
    print(json.dumps(compare(shape, mph_mesh()[0]), indent=2, allow_nan=False))
