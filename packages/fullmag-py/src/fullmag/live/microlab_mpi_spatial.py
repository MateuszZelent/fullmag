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


def _indexed_random(seed, count):
    """Match fullmag-plan's generate_random_unit_vectors for legacy random IR."""
    import numpy as np
    from fullmag.init.preset_eval_v2 import _splitmix64, _unit_from_u64

    if type(seed) is not int or not 0 < seed < (1 << 64):
        raise ValueError("Legacy random magnetization requires a positive u64 seed.")
    values = np.empty((count, 3), dtype=np.float64)
    for index in range(count):
        state = _splitmix64((seed + index) & ((1 << 64) - 1))
        phi_hash = _splitmix64(state)
        cos_hash = _splitmix64(phi_hash)
        phi = _unit_from_u64(phi_hash) * math.tau
        cos_theta = _unit_from_u64(cos_hash) * 2.0 - 1.0
        sin_theta = math.sqrt(max(0.0, 1.0 - cos_theta * cos_theta))
        values[index] = (sin_theta * math.cos(phi), sin_theta * math.sin(phi), cos_theta)
    return values


def _spatial_fdm(problem, ir, materials):
    import numpy as np
    from fullmag.meshing import realize_fdm_grid_asset
    from fullmag.model.domain_frame import geometry_bounds
    from fullmag.model.problem import _object_transform_for_magnet_geometry
    from fullmag.runtime.initial_state import prepare_initial_magnetization

    hints = ir["backend_policy"]["discretization_hints"] or {}
    grid = hints.get("fdm")
    if (hints.get("fem") is not None or hints.get("hybrid") is not None or not isinstance(grid, dict)
            or set(grid) - {"cell", "default_cell", "per_magnet", "demag"}):
        raise ValueError("An explicit uniform FDM grid without custom boundary settings is required.")
    default = grid.get("cell", grid.get("default_cell"))
    if "cell" in grid and "default_cell" in grid and grid["cell"] != grid["default_cell"]:
        raise ValueError("Inconsistent default FDM grids.")
    per_magnet = grid.get("per_magnet") or {}
    names = {mag["name"] for mag in ir["magnets"]}
    if (not isinstance(per_magnet, dict) or set(per_magnet) - names
            or any(not isinstance(value, dict) or set(value) != {"cell"} for value in per_magnet.values())):
        raise ValueError("Invalid per-magnet FDM grids.")
    spacings = [per_magnet.get(name, {}).get("cell", default) for name in sorted(names)]
    if (not spacings or any(s != spacings[0] for s in spacings) or not isinstance(spacings[0], list)
            or len(spacings[0]) != 3 or not all(type(h) in (float, int) and 1e-12 <= h <= 1e-3 for h in spacings[0])):
        raise ValueError("All magnets must share an explicit uniform FDM grid.")
    spacing = spacings[0]
    demag = grid.get("demag") or {}
    if (not isinstance(demag, dict) or set(demag) - {"strategy", "mode", "fft_backend", "common_cell_size"}
            or demag.get("strategy", "auto") not in ("auto", "single_grid")
            or demag.get("mode", "auto") not in ("auto", "three_d")
            or demag.get("fft_backend", "auto") != "auto"
            or demag.get("common_cell_size", spacing) != spacing):
        raise ValueError("CPU MPI requires a single uniform FDM demagnetization grid.")
    from fullmag.model.discretization import FDM
    normalized_grid = FDM(cell=spacing)
    frame = ir["problem_meta"]["runtime_metadata"]["domain_frame"]
    size, center = frame["effective_extent"], frame["effective_center"]
    ratios = [w/h for w,h in zip(size,spacing,strict=True)]
    if not all(math.isfinite(x) and abs(x-round(x)) <= 1e-10*max(1.,x) for x in ratios):
        raise ValueError("Domain dimensions must be exact multiples of the grid spacing.")
    cells = [round(x) for x in ratios]
    if not all(1 <= n <= 512 for n in cells) or math.prod(cells) > 1048576:
        raise ValueError("Spatial FDM grid exceeds the MPI worker limits.")
    # Resolve each body's canonical voxel asset, including its complete grid
    # and mask. All assets must fit the shared Cartesian lattice exactly.
    if frame["effective_source"] == "object_union_bounds":
        origin = np.asarray(frame["object_bounds_min"], dtype=np.float64)
    else:
        origin = np.asarray(center, dtype=np.float64) - np.asarray(cells) * np.asarray(spacing) * .5
    records = np.zeros((*cells[::-1], 5), dtype="<f8")
    source = {m.name:m for m in problem.magnets}
    for mag in ir["magnets"]:
        obj = source[mag["name"]]
        geom = obj.geometry
        if mag.get("mesh_recipe") is not None:
            raise ValueError("FEM meshing policy on an FDM magnet.")
        asset = realize_fdm_grid_asset(
            geom, normalized_grid,
            study_universe=problem.runtime_metadata.get("study_universe"),
        )
        offsets = (np.asarray(asset.origin) - origin) / np.asarray(spacing)
        if not np.all(np.isfinite(offsets)) or np.any(np.abs(offsets - np.rint(offsets)) > 1e-8):
            raise ValueError("FDM body grids must align to the shared Cartesian lattice.")
        offsets = np.rint(offsets).astype(int)
        dimensions = np.asarray(asset.shape[::-1])
        if np.any(offsets < 0) or np.any(offsets + dimensions > cells):
            raise ValueError("FDM body grid lies outside the shared Cartesian lattice.")
        slices = tuple(slice(int(lo), int(lo + size)) for lo, size in zip(offsets, dimensions, strict=True))[::-1]
        local = records[slices]
        mask = asset.mask
        if not mask.any() or np.any(local[..., 1][mask]):
            raise ValueError("An FDM magnet is empty or overlaps another magnet.")
        values = materials[mag["material"]]
        spec = mag["initial_magnetization"]
        if not spec or spec.get("kind") not in {"uniform","preset_texture","random","random_seeded","sampled_field"}:
            raise ValueError("Unsupported initial magnetization in CPU MPI.")
        if spec["kind"] in {"random", "random_seeded"}:
            sampled = _indexed_random(spec.get("seed"), mask.size)
        else:
            axes = [o + (np.arange(n, dtype=np.float64) + .5) * h
                    for o, n, h in zip(asset.origin, dimensions, spacing, strict=True)]
            zz, yy, xx = np.meshgrid(*axes[::-1], indexing="ij", copy=False)
            points = np.column_stack((xx.ravel(), yy.ravel(), zz.ravel()))
            sampled = prepare_initial_magnetization(
                spec, points, object_transform=_object_transform_for_magnet_geometry(geom),
                target_bounds=geometry_bounds(geom),
            )
        if sampled.shape != (mask.size, 3):
            raise ValueError("Invalid FDM magnetization sample shape.")
        spins = sampled[mask.ravel()]
        if not np.all(np.isfinite(spins)) or not np.all(np.abs(np.linalg.norm(spins, axis=1)-1) <= 1e-10):
            raise ValueError("Expected a unit magnetization vector for every magnetic cell.")
        local[...,0][mask] = values["exchange_stiffness"]
        local[...,1][mask] = values["saturation_magnetisation"]
        local[...,2:][mask] = spins
    return dict(cells=cells, spacing_m=spacing, nvertices=0, ntets=0), records.tobytes()


def lower_spatial(problem, ir, engine, steps):
    policy = ir["backend_policy"]
    hints = policy["discretization_hints"] or {}
    if (not 1 <= steps <= 100000 or policy["requested_backend"] != engine
            or policy["execution_precision"] != "double" or hints.get("hybrid") is not None):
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
