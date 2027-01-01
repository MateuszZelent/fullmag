"""Materialize supported ProblemIR inputs for the verified MicroLab CPU worker."""
from __future__ import annotations

import base64
import hashlib
import math

from .microlab_cpu_mpi import _canonical
from .microlab_pool import MicroLabPoolError

SCHEMA = "fullmag.cpu_mpi.model.v2"
CONTROLS = ("atol", "rtol", "dt_min", "dt_max", "safety", "growth_limit", "shrink_limit")
CHUNK = 45_000  # fits the existing 64 KiB authenticated queue including base64 and identity


class SpatialModel(dict):
    """Only the content-addressed descriptor participates in JSON and resume checks."""

    def __init__(self, descriptor, payload):
        super().__init__(descriptor, payload_bytes=len(payload),
                         payload_sha256=hashlib.sha256(payload).hexdigest())
        self.payload = payload


def stage_model(send, identity, model):
    if model["schema"] != SCHEMA:
        return
    if (not isinstance(model, SpatialModel) or len(model.payload) != model["payload_bytes"]
            or hashlib.sha256(model.payload).hexdigest() != model["payload_sha256"]):
        raise ValueError("Recreate the identical spatial model before resuming the MPI upload.")
    for offset in range(0, len(model.payload), CHUNK):
        chunk = model.payload[offset:offset+CHUNK]
        header = dict(operation="stage_cpu_mpi_model", **identity, offset=offset,
                      payload_sha256=model["payload_sha256"], payload_bytes=len(model.payload))
        reply = send(dict(header, data_b64=base64.b64encode(chunk).decode("ascii")))
        if _canonical(reply) != _canonical(dict(header, accepted_bytes=len(chunk))):
            raise MicroLabPoolError("MicroLab did not acknowledge the exact model chunk.")


def _controls(study):
    dyn = study["dynamics"]
    if (set(study) != {"kind", "dynamics", "sampling"} or study["kind"] != "time_evolution"
            or study["sampling"] != {"outputs": []} or dyn["kind"] != "llg"
            or set(dyn) - {"kind", "gyromagnetic_ratio", "integrator", "fixed_timestep", "adaptive_timestep"}):
        raise ValueError("CPU MPI requires a single LLG time evolution with summary output.")
    method = dyn["integrator"]
    params = dyn.get("adaptive_timestep")
    if method == "rk4" and params is None:
        dt = dyn["fixed_timestep"]
        controls = dict.fromkeys(CONTROLS, 0.)
    elif method == "rk45" and params and dyn["fixed_timestep"] is None:
        if (set(params) != set(CONTROLS) | {"dt_initial", "tolerance_mode"}
                or params["tolerance_mode"] != "advanced"):
            raise ValueError("RK45 requires explicit initial, minimum and maximum steps and tolerances.")
        # Each requested sample spans dt_initial, with collective steps inside that interval.
        dt = params["dt_initial"]
        controls = {k: params[k] for k in CONTROLS}
        if (not all(type(v) in (float, int) and math.isfinite(v) for v in controls.values())
                or min(params["atol"], params["rtol"]) < 0 or max(params["atol"], params["rtol"]) <= 0
                or dt is None or not 0 < params["dt_min"] <= dt <= params["dt_max"]
                or not 0 < params["safety"] <= 1 or not 0 < params["shrink_limit"] < 1 < params["growth_limit"]):
            raise ValueError("Invalid RK45 controls.")
    else:
        raise ValueError("Unsupported MPI integrator. Select fixed RK4 or explicit adaptive RK45.")
    if not (dt is not None and 1e-21 <= dt <= 1e-9 and 0 < dyn["gyromagnetic_ratio"] <= 1e9):
        raise ValueError("Invalid LLG time or gyromagnetic ratio.")
    return dict(integrator=method, dt_s=dt, gamma0_m_a_s=dyn["gyromagnetic_ratio"], **controls)


def _energy(terms, engine):
    by_kind = {t["kind"]:t for t in terms}
    if (len(by_kind) != len(terms) or by_kind.get("exchange") != {"kind":"exchange"}
            or set(by_kind) - {"exchange", "zeeman", "demag"}):
        raise ValueError("Only exchange, static Zeeman and optional demag are supported in CPU MPI.")
    if "demag" in by_kind:
        expected = "auto" if engine == "fdm" else "poisson_dirichlet"
        if by_kind["demag"] != {"kind":"demag", "realization":expected}:
            raise ValueError(f"{engine} requires demag realization {expected}")
    z = by_kind.get("zeeman", {"kind": "zeeman", "B": [0.,0.,0.]})
    if set(z) != {"kind", "B"} or len(z["B"]) != 3:
        raise ValueError("Only a static uniform external field is supported.")
    field = [x/(4e-7*math.pi) for x in z["B"]]
    if not all(abs(v) <= 1e9 for v in field):
        raise ValueError("Invalid Zeeman field.")
    return dict(field_a_m=field, demag="demag" in by_kind)


def _materials(problem, ir):
    materials = {m["name"]:m for m in ir["materials"]}
    if (not materials or len(materials) != len(ir["materials"])
            or len(ir["regions"]) != len(ir["magnets"]) or len(problem.magnets) != len(ir["magnets"])
            or len({m["name"] for m in ir["magnets"]}) != len(ir["magnets"])):
        raise ValueError("Ambiguous magnetic region or material mapping.")
    for material in materials.values():
        if (any(v is not None for k,v in material.items() if k not in
                {"name", "saturation_magnetisation", "exchange_stiffness", "damping"})
                or not 0 < material["saturation_magnetisation"] <= 1e8
                or not 0 <= material["exchange_stiffness"] <= 1e-6
                or not 0 <= material["damping"] <= 10):
            raise ValueError("Unsupported spatial material terms.")
    if len({m["damping"] for m in materials.values()}) != 1:
        raise ValueError("Spatially varying damping requires an extended LLG operator.")
    regions = {r["name"]: r for r in ir["regions"]}
    source = {m.name: m for m in problem.magnets}
    for mag in ir["magnets"]:
        obj = source[mag["name"]]
        region = regions[mag["region"]]
        if (mag["material"] not in materials or mag.get("absorbing_boundary") is not None
                or obj.object_regions or obj.material_parameter_fields or obj.voronoi_fields
                or region != {"name": mag["region"], "geometry":obj.geometry.geometry_name}
                or mag["material"] != obj.material.name):
            raise ValueError("Unsupported material, geometry or local override in CPU MPI.")
    return materials


def _spatial_fdm(problem, ir, materials):
    import numpy as np
    from fullmag.meshing.voxelization import _contains
    from fullmag.model.domain_frame import geometry_bounds
    from fullmag.model.problem import _object_transform_for_magnet_geometry
    from fullmag.runtime.initial_state import prepare_initial_magnetization

    hints = ir["backend_policy"]["discretization_hints"]
    grid = hints["fdm"]
    if (hints["fem"] is not None or not grid or set(grid) != {"cell","default_cell"}
            or grid["cell"] != grid["default_cell"] or not all(1e-12 <= h <= 1e-3 for h in grid["cell"])):
        raise ValueError("An explicit uniform FDM grid is required.")
    spacing = grid["cell"]
    frame = ir["problem_meta"]["runtime_metadata"]["domain_frame"]
    size, center = frame["effective_extent"], frame["effective_center"]
    ratios = [w/h for w,h in zip(size,spacing,strict=True)]
    if not all(math.isfinite(x) and abs(x-round(x)) <= 1e-10*max(1.,x) for x in ratios):
        raise ValueError("Domain dimensions must be exact multiples of the grid spacing.")
    cells = [round(x) for x in ratios]
    if not all(1 <= n <= 512 for n in cells) or math.prod(cells) > 1048576:
        raise ValueError("Spatial FDM grid exceeds the MPI worker limits.")
    axes = [c + (np.arange(n) + .5 - n/2) * h for c,n,h in zip(center,cells,spacing,strict=True)]
    zz, yy, xx = np.meshgrid(*axes[::-1], indexing="ij", copy=False)
    records = np.zeros((*xx.shape, 5), dtype="<f8")
    source = {m.name:m for m in problem.magnets}
    for mag in ir["magnets"]:
        obj = source[mag["name"]]
        geom = obj.geometry
        if mag.get("mesh_recipe") is not None:
            raise ValueError("FEM meshing policy on an FDM magnet.")
        mask = _contains(geom, xx, yy, zz)
        if not mask.any() or np.any(records[...,1][mask]):
            raise ValueError("An FDM magnet is empty or overlaps another magnet.")
        values = materials[mag["material"]]
        records[...,0][mask] = values["exchange_stiffness"]
        records[...,1][mask] = values["saturation_magnetisation"]
        xyz = np.column_stack((xx[mask], yy[mask], zz[mask]))
        spec = mag["initial_magnetization"]
        if not spec or spec.get("kind") not in {"uniform","preset_texture","random_seeded","sampled_field"}:
            raise ValueError("Unsupported initial magnetization in CPU MPI.")
        spins = prepare_initial_magnetization(
            spec, xyz, object_transform=_object_transform_for_magnet_geometry(geom),
            target_bounds=geometry_bounds(geom),
        )
        if spins.shape != xyz.shape or not np.all(np.abs(np.linalg.norm(spins, axis=1)-1) <= 1e-10):
            raise ValueError("Expected a unit magnetization vector for every magnetic cell.")
        records[...,2:][mask] = spins
    return dict(cells=cells, spacing_m=spacing, nvertices=0, ntets=0), records.tobytes()


def lower_spatial(problem, ir, engine, steps):
    policy = ir["backend_policy"]
    if (not 1 <= steps <= 100000 or policy["requested_backend"] != engine
            or policy["execution_precision"] != "double" or policy["discretization_hints"]["hybrid"] is not None):
        raise ValueError("Unsupported spatial CPU MPI execution policy.")
    controls = _controls(ir["study"])
    energy = _energy(ir["energy_terms"], engine)
    materials = _materials(problem, ir)
    if engine == "fdm":
        grid, payload = _spatial_fdm(problem, ir, materials)
    else:
        from .microlab_mpi_fem import spatial_fem
        grid, payload = spatial_fem(problem, ir, demag=energy["demag"])
    return SpatialModel(dict(schema=SCHEMA, engine=engine, steps=steps, **grid, **energy, **controls,
                             alpha=next(iter(materials.values()))["damping"]), payload)
