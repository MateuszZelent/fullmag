"""Independent check of digitization and held-out thicknesses. Python stdlib only."""
from __future__ import annotations

import csv
from decimal import Decimal
import hashlib
import json
from math import ceil, sqrt
from pathlib import Path
from statistics import mean

ROOT = Path(__file__).resolve().parent


def read_points():
    """Reconstruct SI knots from the digitized square and circle markers."""
    with (ROOT / "ru-fig1b.csv").open(encoding="utf-8") as f:
        rows = list(csv.DictReader(f))
    assert len(rows) == 54
    for a, b in zip(rows[:27], rows[27:]):
        assert a["series"] == "J1" and b["series"] == "J2"
        x, y = [float(r["ru_angstrom_vector"]) for r in (a, b)]
        assert abs(x - y) < 0.01
        d_nm = round((x + y) / 20, 2)
        point = {"d_m": float(Decimal(str(d_nm)) * Decimal("1e-9"))}
        for row, key in [(a, "j1"), (b, "j2")]:
            value = round(float(row["J_uJ_m2_vector"]))
            point[key] = float(Decimal(value) * Decimal("1e-6"))
            lo, hi = row["bar_lower_uJ_m2_vector"], row["bar_upper_uJ_m2_vector"]
            if int(row["cap_count"]) == 2 and lo != hi:
                # Cover both end caps. Extra unit for graph reading, not a confidence level.
                error = ceil(max(abs(float(limit) - value) for limit in (lo, hi)) + 1)
                point[key + "_error"] = float(Decimal(error) * Decimal("1e-6"))
        yield point


def predict(a, b, d, key):
    # Evaluate from the slope, independently of the two weights in Rust.
    slope = (b[key] - a[key]) / (b["d_m"] - a["d_m"])
    return a[key] + slope * (d - a["d_m"])


def holdout(points, width, key):
    errors = []
    signs = []
    rows = []
    # Remove *every* interior block of this width in turn. No endpoint extrapolation.
    for i in range(1, len(points) - width):
        left, right = points[i - 1], points[i + width]
        for p in points[i:i + width]:
            pred = predict(left, right, p["d_m"], key)
            signed = pred - p[key]
            errors.append(abs(signed))
            err = p.get(key + "_error")
            # This tests the sign against a resolved marker, not a statistical interval.
            known = err is not None and abs(p[key]) > err
            if known:
                signs.append(pred * p[key] > 0)
            rows.append({"first_omitted_index": i, "thickness_nm": round(p["d_m"] * 1e9, 2),
                         "observed_uJ_m2": round(p[key] * 1e6), "prediction_uJ_m2": round(pred * 1e6, 4),
                         "error_uJ_m2": round(signed * 1e6, 4), "observed_sign_resolved": known})
    return {"n_blocks": len(points) - width - 1, "n_predictions": len(errors),
            "mae_uJ_m2": mean(errors) * 1e6, "max_abs_uJ_m2": max(errors) * 1e6,
            "rmse_uJ_m2": sqrt(mean(x * x for x in errors)) * 1e6,
            "sign_matches": sum(signs), "resolved_markers": len(signs), "observations": rows}


def main():
    if not __debug__:
        raise RuntimeError("Enable assertions")
    raw = (ROOT / "ru-py-2007.json").read_bytes()
    law = json.loads(raw)
    points = list(read_points())
    assert points == law["points"]
    assert all(a["d_m"] < b["d_m"] for a, b in zip(points, points[1:]))
    a, b = points[:2]
    assert a["j1"] > 0 > b["j1"]
    zero = a["d_m"] - a["j1"] * (b["d_m"] - a["d_m"]) / (b["j1"] - a["j1"])
    assert abs(predict(a, b, zero, "j1")) < 1e-18
    # Zero-field symmetric two-macrospin minimum, no anisotropy/domain effects.
    p = points[2]
    c = -p["j1"] / (2 * p["j2"])
    assert p["d_m"] == 4.9e-10 and p["j2"] < 0 and abs(c) < 1
    result = {
        "dataset_file_sha256": hashlib.sha256(raw).hexdigest(),
        "scope": "Internal blocking within Fig. 1(b), no independent film series",
        "knots": len(points), "j1_zero_nm": zero * 1e9,
        "symmetric_macrospin_mr_over_ms_0_49_nm": sqrt((1 + c) / 2),
        "cross_validation": {
            str(width): {key: holdout(points, width, key) for key in ("j1", "j2")}
            for width in (1, 2)
        },
    }
    print(json.dumps(result, indent=2, allow_nan=False))


if __name__ == "__main__":
    main()
