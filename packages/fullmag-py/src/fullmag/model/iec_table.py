"""Validate and snapshot one empirical, uniform Ru IEC series for ProblemIR."""
from __future__ import annotations

import math

_FIXED = {
    "version": "iec_table.v1",
    "material": "Ru",
    "interpolation": "linear",
    "thickness_unit": "m",
    "energy_unit": "J/m2",
}
_IDENTITY = ("series_id", "stack", "source", "conditions")
_OPTIONAL = ("temperature_k", "thickness_uncertainty_m")
_COLUMNS = ("d_m", "j1", "j2")
_ERRORS = ("j1_error", "j2_error")


def _number(value: object, key: str) -> float:
    if isinstance(value, bool) or not isinstance(value, (int, float)) or not math.isfinite(value):
        raise ValueError(f"IEC table {key} must be a finite number")
    return float(value)


def snapshot_iec_table(law: object, material: object) -> dict[str, object]:
    """Copy the complete law. A filename or material name never selects data implicitly."""
    if not isinstance(law, dict) or set(law).difference(_FIXED, _IDENTITY, _OPTIONAL, {"points"}):
        raise ValueError("expected an inline IEC table with only known fields")
    if material != "Ru" or any(law.get(key) != value for key, value in _FIXED.items()):
        raise ValueError("expected iec_table.v1 for Ru, linear interpolation, m and J/m2")
    result: dict[str, object] = dict(_FIXED)
    for key in _IDENTITY:
        text = law.get(key)
        if not isinstance(text, str) or not text.strip():
            raise ValueError(f"IEC table {key} must be a non-empty string")
        result[key] = text
    for key in _OPTIONAL:
        if law.get(key) is not None:
            value = _number(law[key], key)
            if value < 0:
                raise ValueError(f"IEC table {key} cannot be negative")
            result[key] = value
    points = law.get("points")
    if not isinstance(points, list) or len(points) < 2:
        raise ValueError("IEC table requires at least two thickness samples")
    rows: list[dict[str, float]] = []
    for i, point in enumerate(points):
        if not isinstance(point, dict) or set(point).difference(_COLUMNS, _ERRORS):
            raise ValueError(f"invalid IEC table fields in row {i}")
        row = {key: _number(point.get(key), key) for key in _COLUMNS}
        d = row["d_m"]
        if d <= 0 or (rows and d - rows[-1]["d_m"] <= 256 * math.ulp(1.0) * d):
            raise ValueError("IEC table requires positive, distinct, increasing thicknesses")
        for key in _ERRORS:
            if point.get(key) is not None:
                error = _number(point[key], key)
                if error < 0 or not math.isfinite(abs(row[key[:2]]) + error):
                    raise ValueError(f"invalid IEC table {key}")
                row[key] = error
        rows.append(row)
    result["points"] = rows
    return result
