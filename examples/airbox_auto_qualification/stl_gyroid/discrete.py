"""Fixed-facet experiment for separate, non-nested material shells inside a box.

Use Gmsh GEO for the outer box only. Reuse every STL triangle as the interface.
The chosen 64 nm domain is an input to this experiment.
"""
import json
from pathlib import Path
import resource
import sys
import time
import traceback

import gmsh
import numpy as np

from surface import read_stl, surface_data
from fullmag.meshing._gmsh_airbox import _add_geo_box_surface_loop


def generate(tri, topology, path, adaptive, optimize, mode, side):
    points, faces, _, count, labels = surface_data(tri)
    points_nm = points * 1e9
    if np.any(np.abs(points_nm) >= side/2):
        raise ValueError("Box does not enclose all of the source surfaces.")
    if count != len(topology["components"]) or any(row["depth"] for row in topology["components"]):
        raise ValueError("This meshing experiment accepts disjoint, non-nested shells only.")
    for option, value in [
        ("General.NumThreads", 1), ("General.Verbosity", 3), ("Mesh.MeshOnlyEmpty", 1),
        ("Mesh.MeshSizeExtendFromBoundary", 0), ("Mesh.MeshSizeMax", 8.0),
        ("Mesh.Algorithm3D", 1), ("Mesh.ElementOrder", 1), ("Mesh.Optimize", int(optimize)),
    ]:
        gmsh.option.setNumber(option, value)
    gmsh.model.add("frozen_interface")
    model = gmsh.model
    outer, box_loop = _add_geo_box_surface_loop(
        gmsh, bounds_min=np.full(3, -side/2), bounds_max=np.full(3, side/2), mesh_size=8.0)
    model.geo.synchronize()
    loops = []
    volumes = []
    for i, part in enumerate(topology["components"]):
        ids = np.flatnonzero(labels == i)
        active = np.unique(faces[ids])
        surface = model.addDiscreteEntity(2)
        model.mesh.addNodes(2, surface, active + 1, points_nm[active].ravel())
        boundary = faces[ids]
        if part["signed_volume_m3"] < 0:
            boundary = boundary[:, ::-1]
        model.mesh.addElementsByType(surface, 2, ids + 1, (boundary + 1).ravel())
        loop = model.geo.addSurfaceLoop([surface])
        loops.append(loop)
        volumes.append(model.geo.addVolume([loop]))
    air = model.geo.addVolume([box_loop, *loops])
    model.geo.synchronize()
    model.addPhysicalGroup(3, volumes, tag=1, name="magnet")
    model.addPhysicalGroup(3, [air], tag=2, name="air")
    model.addPhysicalGroup(2, outer, tag=10, name="outer")
    if adaptive:
        from sizing import field_for_chords
        field_for_chords(gmsh, path, topology["sha256"], expanded=mode.startswith("expanded"), side=side)
    print("Meshing", len(faces), "fixed triangles", "solids", volumes, "air", air, flush=True)
    model.mesh.generate(3)

    tags, xyz, _ = model.mesh.getNodes()
    index = np.argsort(tags)
    nodes = xyz.reshape(-1, 3)[index]
    def translate(ids):
        pos = np.searchsorted(tags[index], ids)
        if not np.array_equal(tags[index][pos], ids):
            raise ValueError("Cell references a missing node.")
        return pos
    cells, parts = [], []
    for part, vol in enumerate([*volumes, air]):
        types, _, connectivity = model.mesh.getElements(3, vol)
        if list(types) != [4] or not len(connectivity[0]):
            raise ValueError(f"Expected nonempty Tet4 in volume {vol}.")
        tets = translate(connectivity[0].reshape(-1, 4))
        cells.append(tets)
        parts.append(np.full(len(tets), part))
    tets = np.concatenate(cells)
    part_ids = np.concatenate(parts)
    suffix = "." + mode + ".npz"
    np.savez_compressed(path.with_suffix(suffix), nodes_m=nodes*1e-9,
                        tets=tets, parts=part_ids, air_part=len(volumes))
    return {"nodes":len(nodes), "tetrahedra":len(tets), "tets_per_domain":np.bincount(part_ids).tolist()}


if __name__ == "__main__":
    resource.setrlimit(resource.RLIMIT_CORE, (0, 0))
    path = Path(__file__).parent / ("gyroid-" + sys.argv[1] + ".stl")
    tri, digest = read_stl(path, 1.0)
    meta = json.loads(path.with_suffix(".topology.json").read_text())
    if digest != meta["sha256"] or meta["status"] != "closed_shells_verified":
        raise ValueError("Run surface.py for this STL before testing the mesh.")
    adaptive = "--refine" in sys.argv[2:]
    optimize = "--raw" not in sys.argv[2:]
    mode = ("refined" if adaptive else "volume") + ("" if optimize else "-raw")
    if "--expanded" in sys.argv[2:]:
        if not adaptive or optimize:
            raise ValueError("Use --refine --raw with --expanded.")
        mode = "expanded-raw"
    side = 64.
    if "--selected" in sys.argv[2:]:
        boundary = json.loads(path.with_suffix(".boundary.json").read_text())
        runs = boundary["runs"]
        assert boundary["sha256"] == digest and len(runs) == 2
        assert all(r["result"]["converged"] for r in runs)
        if not all(np.allclose(r["side_nm"], 120., atol=1e-5, rtol=0.) for r in runs):
            raise ValueError("The selected-box experiment expects the verified 120 nm cube.")
        side = 120.
        mode += "-selected"
    report = dict(mode=mode, sha256=digest, adaptive=adaptive, optimize=optimize, gmsh_version=gmsh.__version__, fixed_box_nm=side)
    start = time.monotonic()
    gmsh.initialize([], readConfigFiles=False)
    try:
        report.update(generate(tri, meta, path, adaptive, optimize, mode, side))
        report["status"] = "generated_pending_verification"
    except Exception as exc:
        report.update(status="rejected", message=str(exc)[:600])
        traceback.print_exc()
    finally:
        gmsh.finalize()
        report["elapsed_s"] = time.monotonic() - start
        path.with_suffix(".discrete.json" if mode == "volume" else "." + mode + ".json").write_text(json.dumps(report, indent=2)+"\n")
        print(report, flush=True)
    sys.exit(0 if report["status"] == "generated_pending_verification" else 1)
