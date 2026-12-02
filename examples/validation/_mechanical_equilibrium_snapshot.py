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
