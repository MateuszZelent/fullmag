"""One world-space primitive for the region's mesh fields and OCC fragment."""
from __future__ import annotations

from collections.abc import Mapping
from typing import Any

import numpy as np

from fullmag.model.geometry import Geometry
from ._local_rules import _frame, _number, _vector


def world_region_shape(region: Mapping[str, Any], owner: Geometry) -> dict[str, Any]:
    """Resolve a local primitive without mutating its authored coordinates."""
    shape = region.get("shape")
    if not isinstance(shape, Mapping) or shape.get("kind") not in {"box", "cylinder", "sphere"}:
        raise ValueError(f"unsupported mesh region shape for {region.get('region_id')!r}")
    frame = region.get("frame", "object")
    if frame == "object":
        _, rotation, origin = _frame(owner)
    elif frame == "world":
        rotation, origin = np.eye(3), np.zeros(3)
    else:
        raise ValueError(f"unsupported mesh region frame {frame!r}")
    center = _vector(shape.get("center", (0., 0., 0.)), "region center")
    result = dict(shape, center=(origin + rotation @ center).tolist())
    if shape["kind"] == "box":
        size = _vector(shape.get("size"), "region box size")
        if np.any(size <= 0):
            raise ValueError("mesh region box dimensions must be positive")
        # Axis-aligned fields can also represent permutations and sign flips.
        permutation = np.rint(np.abs(rotation))
        if not np.allclose(np.abs(rotation), permutation, atol=1e-12, rtol=0.):
            raise ValueError("unsupported rotated box region: align its faces to the world axes")
        result["size"] = (permutation @ size).tolist()
    else:
        result["radius"] = _number(shape.get("radius"), "region radius")
        if shape["kind"] == "cylinder":
            result["height"] = _number(shape.get("height"), "region cylinder height")
            axis = rotation @ _vector(shape.get("axis", (0., 0., 1.)), "region cylinder axis")
            norm = np.linalg.norm(axis)
            if not np.isfinite(norm) or norm <= 0:
                raise ValueError("mesh region cylinder axis must be finite and non-zero")
            result["axis"] = (axis / norm).tolist()
    return result
