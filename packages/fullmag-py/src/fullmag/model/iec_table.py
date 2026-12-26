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


def snapshot_thickness_map(thickness_map: object, law: dict[str, object]) -> dict[str, object]:
    """Validate and copy a spatial Ru thickness map against a validated IEC law."""
    keys = {"version", "interpolation", "x_m", "y_m", "values_m"}
    if not isinstance(thickness_map, dict) or set(thickness_map) != keys:
        raise ValueError("thickness map requires exactly version, interpolation, x_m, y_m and values_m")
    if thickness_map["version"] != "ru_thickness_map.v1":
        raise ValueError("unsupported Ru thickness map version")
    interpolation = thickness_map["interpolation"]
    if interpolation not in ("piecewise_constant", "bilinear"):
        raise ValueError("unsupported Ru thickness map interpolation")

    def number(value: object, key: str) -> float:
        if isinstance(value, bool) or not isinstance(value, (int, float)):
            raise ValueError(f"thickness map {key} must be a finite number")
        try:
            result = float(value)
        except OverflowError as exc:
            raise ValueError(f"thickness map {key} must be a finite number") from exc
        if not math.isfinite(result):
            raise ValueError(f"thickness map {key} must be a finite number")
        return result

    def axis(key: str) -> list[float]:
        raw = thickness_map[key]
        if not isinstance(raw, list) or len(raw) < 2:
            raise ValueError(f"thickness map {key} requires at least two coordinates")
        values = [number(value, key) for value in raw]
        if any(b - a <= 2e-15 or not math.isfinite(b - a) for a, b in zip(values, values[1:])):
            raise ValueError(f"thickness map {key} coordinates must increase by more than 2e-15 m")
        return values

    x, y = axis("x_m"), axis("y_m")
    nx, ny = len(x), len(y)
    if interpolation == "piecewise_constant":
        nx, ny = nx - 1, ny - 1
    raw_values = thickness_map["values_m"]
    if not isinstance(raw_values, list) or len(raw_values) != ny:
        raise ValueError("thickness map values_m has the wrong number of rows")
    points = law["points"]
    assert isinstance(points, list)
    lo, hi = points[0]["d_m"], points[-1]["d_m"]
    lo_tol, hi_tol = 128 * math.ulp(1.0) * abs(lo), 128 * math.ulp(1.0) * abs(hi)
    rows: list[list[float]] = []
    for raw_row in raw_values:
        if not isinstance(raw_row, list) or len(raw_row) != nx:
            raise ValueError("thickness map values_m has the wrong number of columns")
        row = [number(value, "values_m") for value in raw_row]
        if any(value <= 0 or value < lo - lo_tol or value > hi + hi_tol for value in row):
            raise ValueError("thickness map values_m must be positive and within the IEC table range")
        rows.append(row)
    return {"version": "ru_thickness_map.v1", "interpolation": interpolation,
            "x_m": x, "y_m": y, "values_m": rows}
