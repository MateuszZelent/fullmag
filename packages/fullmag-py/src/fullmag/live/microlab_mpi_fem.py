"""Materialize the canonical Fullmag P1 FEM domain for the CPU MPI protocol."""

from __future__ import annotations

from itertools import combinations

import numpy as np


def validate_fem_space(problem) -> None:
    """Reject unsupported FE spaces before opening or generating mesh assets."""
    hints = getattr(problem, "discretization", None)
    fem = getattr(hints, "fem", None)
    if (fem is None or fem.order != 1 or fem.magnetization_order not in (None, 1)
            or fem.p2_formulation is not None or fem.geometry_order not in (None, "linear")
            or fem.demag_solver_policy is not None or fem.gpu_bb_preconditioner is not None):
        raise ValueError("CPU MPI requires P1 magnetization and straight-sided Tet4 geometry without custom FEM policies")


def _mesh_arrays(mesh: dict) -> tuple[np.ndarray, np.ndarray, np.ndarray]:
    """Read the straight-sided Tet4 subset of Fullmag's MeshIR."""
    if (mesh.get("quadratic_geometry") is not None or mesh.get("periodic_node_pairs")
            or mesh.get("periodic_boundary_pairs") or mesh.get("periodic_mesh_certificate")):
        raise ValueError("CPU MPI requires a nonperiodic, straight-sided Tet4 mesh")
    try:
        cells = mesh["cells"]
        types = np.asarray(cells["types"])
        offsets = np.asarray(cells["offsets"])
        indices = np.asarray(cells["nodes"])
        markers = np.asarray(mesh["element_markers"])
        xyz = np.asarray(mesh["nodes"], dtype=np.float64)
    except (KeyError, TypeError, ValueError) as error:
        raise ValueError("Invalid Fullmag FEM MeshIR") from error
    if (types.ndim != 1 or not 1 <= len(types) <= 200000 or np.any(types != "tet4")
            or offsets.dtype.kind not in "iu" or offsets.shape != (len(types) + 1,)
            or not np.array_equal(offsets, np.arange(len(types) + 1) * 4)
            or indices.dtype.kind not in "iu" or indices.shape != (4 * len(types),)
            or markers.dtype.kind not in "iu" or markers.shape != (len(types),)
            or xyz.ndim != 2 or xyz.shape[1] != 3 or not 4 <= len(xyz) <= 100000
            or not np.all(np.isfinite(xyz)) or np.any(indices >= len(xyz))
            or np.any(indices < 0) or np.any(markers < 0)):
        raise ValueError("CPU MPI requires a bounded, valid Tet4 mesh")
    return xyz, indices.astype(np.int64).reshape(-1, 4), markers


def _encode(xyz, tets, stiffness, saturation, magnetization, *, demag):
    """Validate topology and encode vertices and cell material values without padding."""
    xyz = np.asarray(xyz, dtype=np.float64)
    tets = np.asarray(tets, dtype=np.int64)
    a = np.asarray(stiffness, dtype=np.float64)
    ms = np.asarray(saturation, dtype=np.float64)
    m = np.asarray(magnetization, dtype=np.float64)
    n, count = len(xyz), len(tets)
    if (xyz.shape != (n, 3) or not 4 <= n <= 100000 or tets.shape != (count, 4)
            or not 1 <= count <= 200000 or a.shape != (count,) or ms.shape != (count,)
            or m.shape != (n, 3) or not np.all(np.isfinite(xyz))
            or not np.all(np.isfinite(m)) or not np.all(np.isfinite(a)) or not np.all(np.isfinite(ms))
            or np.any(tets < 0) or np.any(tets >= n) or np.any(a < 0) or np.any(a > 1e-6)
            or np.any(ms < 0) or np.any(ms > 1e8) or np.any((ms == 0) & (a != 0))
            or not np.any(ms > 0) or len(np.unique(xyz, axis=0)) != n
            or len(np.unique(tets)) != n):
        raise ValueError("Invalid CPU MPI FEM geometry or material")
    ordered = np.sort(tets, axis=1)
    if np.any(np.diff(ordered, axis=1) == 0) or len(np.unique(ordered, axis=0)) != count:
        raise ValueError("Duplicate or collapsed Tet4")
    edges = xyz[tets[:, 1:]] - xyz[tets[:, :1]]
    scale = np.max(np.abs(edges), axis=(1, 2))
    if np.any(scale <= 0):
        raise ValueError("Degenerate Tet4")
    det = np.linalg.det(edges / scale[:, None, None])
    if not np.all(np.isfinite(det)) or np.any(np.abs(det) <= 1e-14):
        raise ValueError("Degenerate Tet4")
    tets = tets.copy()
    negative = det < 0
    tets[negative, 1], tets[negative, 2] = tets[negative, 2].copy(), tets[negative, 1].copy()
    magnetic = np.zeros(n, dtype=bool)
    magnetic[tets[ms > 0].ravel()] = True
    if (np.any(np.abs(np.linalg.norm(m[magnetic], axis=1) - 1) > 1e-10)
            or np.any(m[~magnetic] != 0)):
        raise ValueError("Invalid magnetic or air vertex state")
    faces = np.sort(tets[:, np.asarray(list(combinations(range(4), 3)))].reshape(-1, 3), axis=1)
    _, inverse, multiplicity = np.unique(faces, axis=0, return_inverse=True, return_counts=True)
    if np.any(multiplicity > 2):
        raise ValueError("Nonmanifold Tet4 mesh")
    if demag and (not np.any(ms == 0) or np.any((multiplicity[inverse.reshape(-1)] == 1) & np.repeat(ms > 0, 4))):
        raise ValueError("Dirichlet demagnetization requires air around every exterior magnetic face")
    vertices = np.column_stack((xyz, m)).astype("<f8", copy=False)
    records = np.empty(count, dtype=[("vertices", "<u8", (4,)), ("a", "<f8"), ("ms", "<f8")])
    records["vertices"], records["a"], records["ms"] = tets, a, ms
    return dict(cells=[0, 0, 0], spacing_m=[0., 0., 0.], nvertices=n, ntets=count), vertices.tobytes() + records.tobytes()


def spatial_fem(problem, ir, *, demag: bool) -> tuple[dict, bytes]:
    """Build the same FEM mesh and initial state used by Fullmag.

    The caller validates the strict physics contract first. Marker zero denotes
    air in a shared domain; positive markers are resolved through Fullmag's
    geometry and object-region maps. Unmapped or discontinuous nodal states
    cannot be represented by this P1 wire format.
    """
    validate_fem_space(problem)

    from fullmag.model import BackendTarget
    from fullmag.model.domain_frame import geometry_bounds
    from fullmag.model.problem import _object_transform_for_magnet_geometry
    from fullmag.runtime.initial_state import prepare_initial_magnetization

    if any(r.get("material_overrides") or r.get("material_transition") or r.get("texture_override")
           for r in ir.get("object_regions", ()) if r.get("enabled", True)):
        raise ValueError("Regional material and texture overrides require a separate FEM representation")
    # Fullmag resolves file-backed meshes, authored transforms, meshing policy,
    # and physical region markers through its normal FEM preparation path.
    built = problem.to_ir(requested_backend=BackendTarget.FEM, include_geometry_assets=True)
    assets = built.get("geometry_assets") or {}
    domain = assets.get("fem_domain_mesh_asset")
    regions = {r["name"]: r["geometry"] for r in ir["regions"]}
    materials = {m["name"]: m for m in ir["materials"]}
    magnets = {}
    owners = {}
    for authored, magnet in zip(problem.magnets, ir["magnets"], strict=True):
        name = regions.get(magnet["region"])
        if not name or name != authored.geometry.geometry_name or name in magnets:
            raise ValueError("Ambiguous FEM magnetic geometry ownership")
        magnets[name] = (authored, magnet, materials[magnet["material"]])
        for owner in (magnet.get("object_id"), magnet["name"]):
            if owner:
                if owner in owners and owners[owner] != name:
                    raise ValueError("Ambiguous FEM object identity")
                owners[owner] = name
    if not magnets:
        raise ValueError("FEM requires at least one magnetic region")

    if domain is not None:
        xyz, tets, markers = _mesh_arrays(domain["mesh"])
        mapping = {}
        for entry in domain["region_markers"]:
            marker, name = entry["marker"], entry["geometry_name"]
            if marker <= 0 or marker in mapping or name not in magnets:
                raise ValueError("Unrecognized shared FEM region marker")
            mapping[marker] = name
        region_owners = {r["region_id"]: owners.get(r["owner_object"]) for r in ir.get("object_regions", ())}
        for entry in domain.get("object_region_markers") or ():
            marker, name = entry["marker"], region_owners.get(entry["geometry_name"])
            if marker <= 0 or marker in mapping or name not in magnets:
                raise ValueError("Unrecognized FEM object-region marker")
            mapping[marker] = name
        if set(map(int, np.unique(markers))) - {0} - set(mapping):
            raise ValueError("Shared FEM mesh contains unmapped physical regions")
        groups = [(name, markers == marker) for marker, name in mapping.items()]
    else:
        if demag:
            raise ValueError("Dirichlet demagnetization requires a shared FEM domain with an airbox")
        parts = assets.get("fem_mesh_assets") or []
        if not parts or len(parts) != len(magnets):
            raise ValueError("FEM requires a complete shared domain or disjoint body meshes")
        points, cells, groups = [], [], []
        bounds = []
        offset = 0
        for part in parts:
            name = part["geometry_name"]
            if name not in magnets or any(name == prior for prior, _ in groups):
                raise ValueError("Unrecognized FEM body mesh")
            p, t, labels = _mesh_arrays(part["mesh"])
            if len(np.unique(labels)) != 1:
                raise ValueError("Body mesh contains multiple physical regions")
            lo, hi = p.min(axis=0), p.max(axis=0)
            if any(not np.any((hi < low) | (lo > high)) for low, high in bounds):
                raise ValueError("Touching or overlapping bodies require a conforming shared FEM domain")
            bounds.append((lo, hi))
            points.append(p)
            cells.append(t + offset)
            groups.append((name, np.arange(len(t), dtype=np.int64) + sum(len(c) for c in cells[:-1])))
            offset += len(p)
        xyz, tets = np.concatenate(points), np.concatenate(cells)
        markers = np.zeros(len(tets), dtype=np.int64)
        for marker, (_, ids) in enumerate(groups, 1):
            markers[ids] = marker
        groups = [(name, markers == marker) for marker, (name, _) in enumerate(groups, 1)]

    a, ms = np.zeros(len(tets)), np.zeros(len(tets))
    m = np.zeros((len(xyz), 3))
    initialized = np.zeros(len(xyz), dtype=bool)
    seen_names = set()
    for name, mask in groups:
        if not np.any(mask):
            continue
        seen_names.add(name)
        authored, magnet, material = magnets[name]
        a[mask] = material["exchange_stiffness"]
        ms[mask] = material["saturation_magnetisation"]
        if not np.isfinite(ms[mask]).all() or np.any(ms[mask] <= 0):
            raise ValueError("Magnetic FEM regions require positive saturation")
        nodes = np.unique(tets[mask])
        spec = magnet["initial_magnetization"]
        if spec.get("kind") == "sampled_field":
            raise ValueError("Sampled magnetization requires a proven mesh-node identity")
        bounds = geometry_bounds(authored.geometry)
        if spec.get("kind") in {"random", "random_seeded"}:
            from .microlab_mpi_spatial import _indexed_random
            sampled = _indexed_random(spec.get("seed"), len(nodes))
        else:
            sampled = prepare_initial_magnetization(
                spec, xyz[nodes], object_transform=_object_transform_for_magnet_geometry(authored.geometry),
                target_bounds=bounds if all(v is not None for v in bounds) else None,
            )
        if (sampled.shape != (len(nodes), 3) or not np.all(np.isfinite(sampled))
                or np.any(np.abs(np.linalg.norm(sampled, axis=1) - 1) > 1e-10)):
            raise ValueError("Invalid sampled FEM magnetization")
        shared = initialized[nodes]
        if np.any(np.linalg.norm(m[nodes[shared]] - sampled[shared], axis=1) > 1e-10):
            raise ValueError("Discontinuous magnetization at a shared magnetic vertex")
        m[nodes] = sampled
        initialized[nodes] = True
    if seen_names != set(magnets):
        raise ValueError("A magnetic geometry has no realized Tet4 cells")
    return _encode(xyz, tets, a, ms, m, demag=demag)
