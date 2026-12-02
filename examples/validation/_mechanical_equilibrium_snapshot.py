"""Bind the accepted quasistatic displacement to the residual from the same direct solve."""
import hashlib
import json
import math
from pathlib import Path

import numpy as np


def final_displacement(out: Path, summary: dict | None, location: str) -> tuple[dict, bytes]:
    if (not summary or summary.get("status") != "completed" or not summary.get("output_dir")
            or Path(summary["output_dir"]).resolve() != out.resolve()):
        raise ValueError(f"No completed native relaxation for {out}")
    step, residual = summary.get("final_step"), summary.get("final_elastic_residual_norm")
    if (type(step) is not int or step < 0 or type(residual) not in (int, float)
            or not math.isfinite(residual) or not 0 <= residual <= 1e-10):
        raise ValueError(f"Invalid native relaxation step or residual: {step}, {residual}")
    frames = json.loads((out / "frames.json").read_bytes())["frames"]
    final = [f for f in frames if f["step"] == step and "u" in f["quantity_ids"]]
    if len(final) != 1:
        raise ValueError(f"Expected one displacement at final step {step} in {out}, found {len(final)}")
    relative = Path(final[0]["path"])
    if relative == Path("fields") and len(final[0]["quantity_ids"]) > 1:
        relative /= Path("u") / f"step_{step:06d}.json"
    if relative.is_absolute() or ".." in relative.parts or relative.suffix != ".json":
        raise ValueError(f"Expected a relative displacement JSON carrier in the frame index: {relative}")
    path = out / relative
    raw = path.read_bytes()
    field = json.loads(raw)
    expected = dict(observable="u", step=step, time=final[0]["time_s"], location=location,
                    scope={"node": "mech_submesh", "cell": "mech_grid"}[location],
                    component_count=3, component_order="xyz", unit="m")
    if any(field.get(k) != v for k, v in expected.items()):
        raise ValueError(f"Incorrect final displacement metadata in {path}")
    values = np.asarray(field["values"], dtype=np.float64)
    is_xyz = values.ndim == 1 and values.size % 3 == 0 or values.ndim == 2 and values.shape[1] == 3
    if not is_xyz or not values.size or not np.isfinite(values).all():
        raise ValueError(f"Invalid displacement components in {path}")
    return {"u0_tensor_id": str(path), "u0_sha256": hashlib.sha256(raw).hexdigest(),
            "elastic_residual_norm": residual}, raw


def check_fem_box_handoff(initial_m: dict, final_m: dict, displacement: dict, mesh: dict, *,
                          free_strain: float | None) -> None:
    """Check the T13 box's terminal fields against its parent mesh and static boundary conditions."""
    nodes = np.asarray(mesh["nodes"], dtype=np.float64)
    n = len(nodes)
    topology = initial_m["layout"].get("topology_fingerprint")
    for field in (initial_m, final_m, displacement):
        layout = field["layout"]
        if (not topology or layout.get("topology_fingerprint") != topology
                or layout.get("backend") != "fem" or layout.get("mesh_name") != mesh["mesh_name"]
                or layout.get("fe_order") != 1 or layout.get("n_nodes") != n):
            raise ValueError("Inconsistent FEM box field topology")
        if type(field.get("step")) is not int or field["step"] < 0 or not math.isfinite(field["time"]):
            raise ValueError("Invalid FEM box snapshot step/time")
    if (final_m["step"] != displacement["step"] or final_m["time"] != displacement["time"]
            or final_m["step"] < initial_m["step"] or final_m["time"] < initial_m["time"]):
        raise ValueError("Terminal magnetization and displacement do not share the final step/time")
    if free_strain is None and final_m["step"] <= initial_m["step"]:
        raise ValueError("The clamped-base relaxation must advance beyond its initial step")
    for field in (initial_m, final_m):
        m = np.asarray(field["values"], dtype=np.float64)
        if (field.get("observable") != "m" or field.get("unit") != "1" or m.shape != (n, 3)
                or field["layout"]["field_semantics"]["active_node_mask"] != [True] * n
                or not np.isfinite(m).all() or np.max(np.abs(np.linalg.norm(m, axis=1) - 1)) > 1e-12):
            raise ValueError("Invalid nodal magnetization on the FEM box")
        if field is initial_m or free_strain is not None:
            error = np.max(np.linalg.norm(m - [0., 0., 1.], axis=1))
            if error > 1e-12:
                raise ValueError(f"Nodal magnetization differs from spectral +z by {error:.6e}")
    indices = displacement["layout"].get("explicit_node_indices")
    if (displacement["layout"].get("mech_submesh_node_count") != n or not isinstance(indices, list)
            or any(type(i) is not int for i in indices) or sorted(indices) != list(range(n))):
        raise ValueError("Mechanical submesh indices must cover each parent box node exactly once")
    # final_displacement already checked the carrier, component order, finite values and residual.
    u = np.asarray(displacement["values"], dtype=np.float64).reshape(n, 3)
    if np.max(np.abs(u)) <= 1e-18:
        raise ValueError("Coupled relaxation produced no finite-amplitude displacement")
    local = nodes[indices] - nodes.min(axis=0)
    if free_strain is None:
        if np.max(np.abs(u[local[:, 2] == 0])) > 1e-26:
            raise ValueError("Nonzero static displacement on the clamped base")
    else:
        exact = local * [free_strain, free_strain, -2 * free_strain]
        error = np.max(np.abs(u - exact))
        if error > 1e-7 * np.max(np.abs(exact)):
            raise ValueError(f"Incorrect static displacement in the spectral box: {error:.6e} m")
