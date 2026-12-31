"""Rebuild the exact P1 domain mesh used by the FeGe FEM study (about 80 MiB)."""

from __future__ import annotations

import argparse
import hashlib
import json
from pathlib import Path
from tempfile import TemporaryDirectory

import numpy as np


MESH_SHA256 = "7f37530a739cc2de85cd2d6b3f5630377ed87d23ee6a151f89421d1104f9cddc"


def lattice(nx: int, ny: int, nz: int, h: float) -> dict[str, np.ndarray]:
    """Split each cube into six positive tetrahedra on its lower-to-upper diagonal."""
    z, y, x = np.indices((nz + 1, ny + 1, nx + 1), dtype=np.int32)
    xyz = np.stack((x, y, z), axis=-1).reshape(-1, 3)
    nodes = (xyz - np.array([nx, ny, nz]) / 2) * h
    index = np.arange(len(nodes), dtype=np.int32).reshape(x.shape)
    base = index[:-1, :-1, :-1].ravel()
    i, j, k = 1, nx + 1, (nx + 1) * (ny + 1)
    ring = [i, i + j, j, j + k, k, k + i, i]
    offsets = np.array([[0, a, b, i + j + k] for a, b in zip(ring, ring[1:])], dtype=np.int32)
    elements = (base[:, None, None] + offsets).reshape(-1, 4)

    boundary = []
    for axis in range(3):
        for side in (0, -1):
            plane = index.take(side, axis)
            a, b = plane[:-1, :-1].ravel(), plane[:-1, 1:].ravel()
            c, d = plane[1:, 1:].ravel(), plane[1:, :-1].ravel()
            for triangle in ((a, b, c), (a, c, d)):
                face = np.stack(triangle, axis=1)
                v0, v1, v2 = nodes[face[0]]
                if np.cross(v1 - v0, v2 - v0) @ v0 < 0:
                    face = face[:, [0, 2, 1]]
                boundary.append(face)
    faces = np.vstack(boundary)
    return dict(nodes=nodes, elements=elements, boundary_faces=faces,
                boundary_markers=np.ones(len(faces), dtype=np.int32),
                element_markers=np.ones(len(elements), dtype=np.int32))


def digest(path: Path) -> str:
    sha = hashlib.sha256()
    with path.open("rb") as stream:
        for chunk in iter(lambda: stream.read(1024 * 1024), b""):
            sha.update(chunk)
    return sha.hexdigest()


def write_mesh(arrays: dict[str, np.ndarray], folder: Path) -> Path:
    """Match the original mesh JSON byte for byte and never replace an existing file."""
    folder.mkdir(parents=True, exist_ok=True)
    target = folder / (MESH_SHA256 + ".json")
    if target.exists():
        if target.is_symlink() or digest(target) != MESH_SHA256:
            raise ValueError(f"Existing mesh failed SHA-256 verification: {target}")
        return target
    with TemporaryDirectory(dir=folder) as temp:
        draft = Path(temp) / "mesh.json"
        with draft.open("x", encoding="ascii", newline="\n") as out:
            out.write('{"mesh_name":"track"')
            for name, array in arrays.items():
                out.write(',"' + name + '":[')
                for start in range(0, len(array), 20_000):
                    if start:
                        out.write(",")
                    block = array[start:start + 20_000]
                    if name == "nodes":
                        block = block.round(17)
                    out.write(json.dumps(block.tolist(), separators=(",", ":"), allow_nan=False)[1:-1])
                out.write("]")
            out.write("}\n")
        if digest(draft) != MESH_SHA256:
            raise ValueError("The generated mesh differs from the original SHA-256")
        target.hardlink_to(draft)
    return target


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--folder", type=Path, default=Path(__file__).parent / "meshes")
    print(write_mesh(lattice(100, 50, 75, 2e-9), parser.parse_args().folder))
