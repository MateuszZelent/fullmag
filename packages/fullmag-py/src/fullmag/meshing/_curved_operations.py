"""Canonical SI parameters shared by P2 mesh authoring, export and realization."""
from __future__ import annotations

from collections.abc import Mapping
import math


CURVED_OPERATIONS = ("woodpile_shell", "refine_region")
_LEGACY_OBJECT_OPERATIONS = ("refine", "smooth", "optimize", "swept")


def has_shell_profile(mesh: Mapping[str, object]) -> bool:
    operations = mesh.get("operations")
    return isinstance(operations, list) and any(
        isinstance(op, Mapping) and op.get("kind") == "woodpile_shell" and op.get("enabled") is not False
        for op in operations
    )


def requests_shell_build(mesh: Mapping[str, object], defaults: Mapping[str, object]) -> bool:
    """Only infer the shared Build for old projects without a global flag."""
    return has_shell_profile(mesh) and bool(defaults.get("build_requested", not mesh.get("build_requested")))


def active_object_operations(raw: object) -> list[Mapping[str, object]]:
    """Check editor operations before script export or direct materialization."""
    if raw is None:
        return []
    if not isinstance(raw, list):
        raise ValueError("object mesh operations must be a list")
    operations: list[Mapping[str, object]] = []
    for i, op in enumerate(raw):
        if not isinstance(op, Mapping):
            raise ValueError(f"object mesh operation {i} must be a mapping")
        if "enabled" in op:
            if op["enabled"] is False:
                continue
            if op["enabled"] is not True:
                raise ValueError(f"object mesh operation {i} requires a boolean enabled flag")
            op = {key: value for key, value in op.items() if key != "enabled"}
        kind = op.get("kind")
        legacy = kind.strip().lower() if isinstance(kind, str) else None
        if legacy in _LEGACY_OBJECT_OPERATIONS:
            op = dict(op, kind=legacy)
        elif kind not in CURVED_OPERATIONS:
            raise ValueError(f"unknown object mesh operation {kind!r} at index {i}")
        operations.append(op)
    validate_curved_sequence(operations)
    return operations


def validate_curved_sequence(ops: list[Mapping[str, object]]) -> None:
    """Check all operations before a renderer filters unknown entries."""
    if not any(isinstance(op, Mapping) and op.get("kind") in CURVED_OPERATIONS for op in ops):
        return
    for i, op in enumerate(ops):
        expected = "refine_region" if i else "woodpile_shell"
        kind = op.get("kind") if isinstance(op, Mapping) else None
        if not isinstance(op, Mapping) or kind != expected or set(op) != {"kind", "params"}:
            raise ValueError(f"expected {expected} at operation {i}, got {kind!r}")


def _number(value: object, key: str) -> float:
    if isinstance(value, (int, float)) and not isinstance(value, bool):
        try:
            if math.isfinite(value):
                return float(value)
        except OverflowError:
            pass
    raise ValueError(f"{key} must be a finite number in metres")


def _length(value: object, key: str, *, allow_zero: bool = False) -> float:
    result = _number(value, key)
    if result < 0 or (result == 0 and not allow_zero):
        raise ValueError(f"{key} must be {'nonnegative' if allow_zero else 'positive'}")
    return result


def _vector(value: object, key: str, count: int) -> list[object]:
    if not isinstance(value, (tuple, list)) or len(value) != count:
        raise ValueError(f"{key} requires {count} entries")
    return list(value)


def normalize_operation(kind: str, params: Mapping[str, object]) -> dict[str, object]:
    """Validate an operation and detach its JSON parameters from the caller."""
    if kind not in CURVED_OPERATIONS:
        raise ValueError(f"unsupported curved mesh operation {kind!r}")
    if not isinstance(params, Mapping):
        raise ValueError(f"{kind} requires a parameter mapping")
    if kind == "woodpile_shell":
        lengths = ("cap_start", "cap_maximum_element_size", "transition_distance")
        if set(params) - {*lengths, "grading_half_size", "interface_tolerance"}:
            raise ValueError("unknown woodpile_shell parameter")
        return {
            **{key: _length(params.get(key), key) for key in lengths},
            "grading_half_size": [
                _length(size, "grading_half_size")
                for size in _vector(params.get("grading_half_size"), "grading_half_size", 3)
            ],
            "interface_tolerance": _length(
                params.get("interface_tolerance"), "interface_tolerance", allow_zero=True
            ),
        }

    if set(params) - {"splits", "outside_xy", "bounds", "priority_ramp"}:
        raise ValueError("unknown refine_region parameter")
    splits = params.get("splits")
    if type(splits) is not int or splits < 1:
        raise ValueError("refine_region splits must be a positive integer")
    result: dict[str, object] = {"splits": splits}
    outside, bounds = params.get("outside_xy"), params.get("bounds")
    if (outside is None) == (bounds is None):
        raise ValueError("refine_region requires exactly one of outside_xy or bounds")
    if outside is not None:
        result["outside_xy"] = _length(outside, "outside_xy")
    else:
        lower, upper = [
            [_number(coord, "bounds") for coord in _vector(corner, "bounds", 3)]
            for corner in _vector(bounds, "bounds", 2)
        ]
        if any(lo > hi for lo, hi in zip(lower, upper)):
            raise ValueError("bounds lower corner must not exceed the upper corner")
        result["bounds"] = [lower, upper]
    ramp = params.get("priority_ramp")
    if ramp is not None:
        lo, hi = (_number(x, "priority_ramp") for x in _vector(ramp, "priority_ramp", 2))
        if not 0 <= lo < hi:
            raise ValueError("priority_ramp requires 0 <= lo < hi")
        result["priority_ramp"] = [lo, hi]
    return result
