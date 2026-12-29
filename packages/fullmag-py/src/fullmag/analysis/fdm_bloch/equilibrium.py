"""Read the full precision final state of a completed native FDM relaxation."""

from hashlib import sha256
import json
import re
from pathlib import Path

import numpy as np

from .operator import MU0

# Reject additional field terms, region overrides and constraints unless the
# Hessian for them is implemented. Metadata-only members have no dynamics.
_PLAN_KEYS = set("""
kind origin_m grid cell_size grid_certificate region_mask active_mask
initial_magnetization material enable_exchange enable_demag fft external_field
integrator time_stage gyromagnetic_ratio precision precision_policy exchange_bc periodicity
resolved_periodic_images projection_policy fixed_timestep relaxation boundary_correction
has_oersted_cylinder oersted_time_dep_kind oersted_time_dep_freq oersted_time_dep_phase
oersted_time_dep_offset oersted_time_dep_t_on oersted_time_dep_t_off
""".split())


def _read(base, relative, digest):
    source = base / relative
    if not source.resolve(strict=True).is_relative_to(base):
        raise ValueError("FDM input escapes the selected run")
    if not source.is_file() or source.stat().st_size > 64*1024**2:
        raise ValueError("Missing or oversized FDM metadata")
    raw = source.read_bytes()
    digest.update(relative.encode() + b"\0" + raw)
    return json.loads(raw)


def _project_equilibrium(root, store_runs):
    """Match one UI relaxation to its original worker, including the final field."""
    if store_runs is None or not store_runs.is_dir():
        raise ValueError("Select a complete relaxation .zarr with artifacts/ or use the original local project")
    store = store_runs.resolve(strict=True)
    matches = []
    for record in root.glob("run-live-*/script-execution-*/run.json"):
        if not record.resolve(strict=True).is_relative_to(root):
            raise ValueError("Unexpected project publication link")
        publication = _read(root, str(record.relative_to(root)), sha256())
        if publication.get("schema") != "fullmag.accepted_project_output.v1":
            continue
        path = Path(publication["attempt_receipt_directory"])
        run_id = record.parent.parent.name
        if not path.is_absolute() or not path.is_relative_to(store):
            continue
        parts = path.relative_to(store).parts
        if (len(parts) != 5 or parts[:2] != (run_id, "worker-attempts")
                or not re.fullmatch(r"task-[0-9a-f]{64}", parts[2])
                or not re.fullmatch(r"attempt-[0-9a-f]{32}", parts[3])
                or not re.fullmatch(r"epoch-[0-9]+", parts[4])
                or not path.is_dir() or path.resolve(strict=True) != path):
            continue
        meta = _read(path, "metadata.json", sha256())
        plan = meta.get("execution_plan", {}).get("backend_plan", {})
        if (plan.get("kind") != "fdm" or plan.get("time_stage", {}).get("study_kind") != "relaxation"
                or meta.get("status") != "completed" or not meta.get("completion", {}).get("converged")):
            continue
        published = record.parent / "solver/m_final.json"
        if not published.resolve(strict=True).is_relative_to(root):
            raise ValueError("Unexpected project field link")
        matches.append((path, published))
    if len(matches) != 1:
        raise ValueError("Select a single converged FDM relaxation from this server or a complete .zarr with artifacts/")
    return matches[0]


def read_equilibrium(path, store_runs=None):
    """The final field is Cartesian point-major FP64. Never downsample it."""
    root = Path(path).resolve(strict=True)
    base = root / "artifacts"
    if base.is_symlink():
        raise ValueError("Unexpected FDM artifacts link")
    digest = sha256()
    try:
        published = None
        if not base.is_dir():
            base, published = _project_equilibrium(root, store_runs)
        meta = _read(base, "metadata.json", digest)
        final = _read(base, "m_final.json", digest)
        if published is not None and _read(root, str(published.relative_to(root)), sha256()) != final:
            raise ValueError("Published magnetization differs from the original FDM relaxation")
        pbc = _read(base, "mesh/fdm_pbc_provenance.v1.json", digest)["resolved"]
        plan = meta["execution_plan"]["backend_plan"]
        completion = meta["completion"]
        layout = final["layout"]
        material = plan["material"]
        grid = plan["grid"]["cells"]
        cell = plan["cell_size"]
        mask = np.asarray(plan["active_mask"])
        values = np.asarray(final["values"], dtype=float)
        images = pbc["periodic_images"]["resolved_image_counts"]
        key = plan["grid_certificate"]["grid_fingerprint"]
        ms = float(material["saturation_magnetisation"])
        aex = float(material["exchange_stiffness"])
        gamma0 = float(plan["gyromagnetic_ratio"])
        bias = np.asarray(plan["external_field"], dtype=float) * MU0
        source = meta["source_hash"]
    except (OSError, KeyError, TypeError, IndexError, json.JSONDecodeError) as exc:
        raise ValueError("Incomplete Fullmag FDM relaxation bundle") from exc
    if (meta["status"] != "completed" or completion.get("converged") is not True
            or completion.get("reason") != "torque" or plan.get("kind") != "fdm"
            or plan.get("precision") != "double" or plan.get("time_stage", {}).get("study_kind") != "relaxation"
            or final.get("observable") != "m" or final.get("unit") != "1"
            or not source or final.get("provenance", {}).get("source_hash", source) != source):
        raise ValueError("A converged double-precision FDM relaxation with matching final m is required")
    if (not plan.get("enable_exchange") or not plan.get("enable_demag")
            or plan.get("exchange_bc") != "neumann" or plan.get("boundary_correction") != "none"
            or plan.get("has_oersted_cylinder") or set(plan) - _PLAN_KEYS
            or set(material) - {"name", "saturation_magnetisation", "exchange_stiffness", "damping"}):
        raise ValueError("Supported physics: a homogeneous magnet, exchange, demagnetization and uniform bias")
    if (len(grid) != 3 or not all(type(v) is int and v > 0 for v in grid) or np.prod(grid, dtype=object) > 65536
            or len(cell) != 3 or not cell[0] > 0 or cell != [cell[0]]*3 or not np.isfinite(cell[0])
            or grid != pbc.get("counts") or grid != layout.get("grid_cells")
            or cell != pbc.get("cell_m") or cell != layout.get("cell_size")
            or not key or key != layout.get("grid_fingerprint") or key != pbc.get("grid_fingerprint")):
        raise ValueError("Expected a matching cubic FDM grid with up to 65536 sites")
    if (pbc.get("axes") != [True, True, False] or pbc.get("executed_fft_kernel") != "tensor_fft_newell_periodic_xy_centered"
            or plan["periodicity"].get("axes") != ["periodic", "periodic", "open"]
            or plan["periodicity"].get("demag") != "truncated_images"
            or images != plan["resolved_periodic_images"].get("resolved_image_counts")
            or len(images) != 3 or images[2] != 0 or not all(type(n) is int and 0 <= n <= 64 for n in images)):
        raise ValueError("Expected centered Newell XY periodic images and open z")
    sites = int(np.prod(grid))
    if (mask.dtype != np.bool_ or mask.shape != (sites,) or not mask.any()
            or not np.array_equal(mask, layout.get("active_mask"))
            or values.shape != (sites, 3) or not np.isfinite(values).all()
            or not min(ms, aex, gamma0) > 0 or not np.isfinite([ms, aex, gamma0]).all()
            or bias.shape != (3,) or not np.isfinite(bias).all()):
        raise ValueError("Invalid magnetic mask, material, field or state")
    shape = tuple(reversed(grid))
    provenance = dict(
        source_hash=source, bundle_sha256=digest.hexdigest(), grid_fingerprint=key,
        relaxation_requested=meta.get("requested_execution"),
        relaxation_engine=meta.get("execution_provenance", {}).get("execution_engine"),
        relaxation_build=meta.get("build_identity"), completion=completion,
        images=images, bias_t=bias.tolist(), ms_am=ms, aex_jm=aex, gamma0=gamma0,
    )
    return values.reshape(*shape, 3), mask.reshape(shape), float(cell[0]), bias, ms, aex, gamma0, images[:2], provenance
