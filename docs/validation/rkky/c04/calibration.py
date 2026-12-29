"""Reproduce the C04 blocked validation design. Only training data enter Fullmag."""

from __future__ import annotations

import argparse
import csv
import hashlib
import itertools
import json
import math
from pathlib import Path

from bloemen import reconstruct

ROOT = Path(__file__).resolve().parent
PROTOCOL = json.loads((ROOT / "protocol.json").read_text())


def read_csv(name):
    with (ROOT / name).open(encoding="utf-8") as file:
        return list(csv.DictReader(file))


def encode(data):
    return json.dumps(data, ensure_ascii=False, allow_nan=False, sort_keys=True, indent=2) + "\n"


def require(condition, reason):
    if not condition:
        raise ValueError(reason)


def nm(p):
    return round(p["d_m"] * 1e9, 8)


def laws():
    py = json.loads((ROOT.parent / "ru-py-2007.json").read_text())
    require((ROOT / "co_bloemen.csv").read_text() == reconstruct(), "Fig. 4.17 conversion")
    yield "py30", py
    for series, name, stack, source, condition in [
        (
            "co3_7",
            "co_bloemen.csv",
            "glass/Pd(20 nm)/Co(3 nm)/Ru(d)/Co(7 nm)/Pd(3 nm)",
            "https://doi.org/10.6100/IR399450 Fig. 4.17 triangles, Eq. 4.21",
            "300 K, series C. Bilinear model J1=2J. J2=0 by model, not measured.",
        ),
        (
            "co2",
            "co_ru_fig3.csv",
            "Co(2 nm)/Ru(d)/Co(2 nm)",
            "https://doi.org/10.1126/sciadv.abd8861 Fig. 3A/B, x=0",
            "298 K, pure Ru, both signs inverted. Digitized, uncertainties unavailable.",
        ),
    ]:
        points = []
        for r in read_csv(name):
            p = {"d_m": float(r["d_nm"]) * 1e-9, "j1": float(r["j1_mJ_m2"]) * 1e-3}
            if series == "co3_7":
                p.update(j2=0.0, j1_error=float(r["j1_read_mJ_m2"]) * 1e-3)
            else:
                p["j2"] = float(r["j2_mJ_m2"]) * 1e-3
            points.append(p)
        law = dict(
            version="iec_table.v1",
            series_id=series + ".c04.v1",
            material="Ru",
            source=source,
            stack=stack,
            conditions=condition,
            interpolation="linear",
            thickness_unit="m",
            energy_unit="J/m2",
            points=points,
        )
        if series == "co3_7":
            law["thickness_uncertainty_m"] = 0.05e-9
        yield series, law


def split(law, held):
    require(
        law["version"] == "iec_table.v1"
        and law["material"] == "Ru"
        and law["interpolation"] == "linear"
        and law["thickness_unit"] == "m"
        and law["energy_unit"] == "J/m2",
        "expected Ru table in SI",
    )
    require(
        all(law[key].strip() for key in ("series_id", "source", "stack", "conditions")),
        "incomplete provenance",
    )
    for key in ("thickness_uncertainty_m", "temperature_k"):
        if law.get(key) is not None:
            require(math.isfinite(law[key]) and law[key] >= 0, "invalid " + key)
    ds = [nm(p) for p in law["points"]]
    require(
        all(math.isfinite(d) and d > 0 for d in ds) and ds == sorted(set(ds)), "thickness order"
    )
    require(
        held and len(held) == len(set(held)) and set(held) <= set(ds[1:-1]),
        "internal holdouts only",
    )
    require(
        all(b - a >= PROTOCOL["material"]["minimum_separation_nm"] for a, b in zip(ds, ds[1:])),
        "unresolved neighbouring thicknesses",
    )
    for p in law["points"]:
        for key in ("j1", "j2"):
            require(math.isfinite(p[key]), "non-finite coefficient")
            error = p.get(key + "_error")
            require(error is None or math.isfinite(error) and error >= 0, "invalid uncertainty")
    training = [p for p in law["points"] if nm(p) not in held]
    validation = [p for p in law["points"] if nm(p) in held]
    return {**law, "series_id": law["series_id"] + ".train", "points": training}, validation


def bracket(points, d):
    return next((a, b) for a, b in zip(points, points[1:]) if nm(a) < d < nm(b))


def interpolate(a, b, d, key):
    return a[key] + (b[key] - a[key]) * (d - nm(a)) / (nm(b) - nm(a))


def envelope(a, b, d, key, dd):
    # Independent graphical reading bounds on *all* three abscissae.
    # This is stricter than varying only the query at fixed interpolation knots.
    err = key + "_error"
    if dd is None or err not in a or err not in b:
        return None
    if not (nm(a) + dd < d - dd and d + dd < nm(b) - dd):
        return None
    values = []
    for lhs, r, x, s in itertools.product((-1, 1), repeat=4):
        u = (d + x * dd - nm(a) - lhs * dd) / (nm(b) + r * dd - nm(a) - lhs * dd)
        values.append((1 - u) * (a[key] + s * a[err]) + u * (b[key] + s * b[err]))
    return [min(values), max(values)]


def interval_sign(interval):
    if interval is None:
        return "unknown"
    return "positive" if interval[0] > 0 else "negative" if interval[1] < 0 else "indeterminate"


def crossing(a, b, dd):
    require(a["j1"] * b["j1"] < 0, "no crossing in calibration bracket")
    zero = nm(a) - a["j1"] * (nm(b) - nm(a)) / (b["j1"] - a["j1"])
    bounds = []
    if dd is not None and all(p.get("j1_error", math.inf) < abs(p["j1"]) for p in (a, b)):
        for lhs, r, s, t in itertools.product((-1, 1), repeat=4):
            x, y = nm(a) + lhs * dd, nm(b) + r * dd
            j, k = a["j1"] + s * a["j1_error"], b["j1"] + t * b["j1_error"]
            bounds.append(x - j * (y - x) / (k - j))
    return zero, [min(bounds), max(bounds)] if bounds else None


def design():
    for name, expected in PROTOCOL["measurement_sha256"].items():
        require(
            hashlib.sha256((ROOT / name).read_bytes()).hexdigest() == expected,
            f"source measurements differ from protocol: {name}",
        )
    cases = {}
    scoring = {}
    for name, law in laws():
        held = PROTOCOL["held_out_nm"][name]
        train, validation = split(law, held)
        cases[name] = {"law": train, "queries_nm": held}
        dd = law.get("thickness_uncertainty_m")
        if dd is not None:
            dd *= 1e9
        rows = []
        for p in validation:
            d = nm(p)
            a, b = bracket(train["points"], d)
            for key in ("j1",) if name == "co3_7" else ("j1", "j2"):
                estimate = interpolate(a, b, d, key)
                pred = envelope(a, b, d, key, dd)
                err = p.get(key + "_error")
                obs = None if err is None else [p[key] - err, p[key] + err]
                resolved = interval_sign(obs) in ("positive", "negative")
                overlap = (
                    None
                    if obs is None or pred is None
                    else max(obs[0], pred[0]) <= min(obs[1], pred[1])
                )
                rows.append(
                    dict(
                        d_nm=d,
                        term=key,
                        bracket_nm=[nm(a), nm(b)],
                        prediction=estimate,
                        observation=p[key],
                        prediction_interval=pred,
                        observation_interval=obs,
                        prediction_sign=interval_sign(pred),
                        observation_sign=interval_sign(obs),
                        sign_match=estimate * p[key] > 0 if resolved else None,
                        robust_sign_match=(
                            interval_sign(pred) == interval_sign(obs)
                            if resolved and interval_sign(pred) in ("negative", "positive")
                            else None
                        ),
                        amplitude_overlap=overlap,
                        observed_point_inside_prediction=(
                            None if pred is None else pred[0] <= p[key] <= pred[1]
                        ),
                        absolute_error=abs(estimate - p[key]),
                    )
                )
        score = {"coefficients_J_m2": rows}
        if name == PROTOCOL["crossing_series"]:
            require(
                len(validation) == 2 and len({tuple(row["bracket_nm"]) for row in rows}) == 1,
                "both sides must be held out as one block",
            )
            require(
                {r["observation_sign"] for r in rows} == {"negative", "positive"},
                "unresolved sign bracket",
            )
            zero, bounds = crossing(a, b, dd)
            lo, hi = sorted(held)
            score["zero"] = {
                "prediction_nm": zero,
                "reading_interval_nm": bounds,
                "held_bracket_nm": [lo, hi],
                "inside": lo <= zero <= hi,
                "fully_contained": bounds is not None and lo <= bounds[0] <= bounds[1] <= hi,
            }
        scoring[name] = score
    # Neither the measured M(H) nor the measured frequencies enter the solver input.
    modes = [dict(mode=r["mode"], H_Oe=float(r["H_Oe"])) for r in read_csv("fig2b_vna_fmr.csv")]
    require(len(modes) == 8 and sum(m["mode"] == "optic" for m in modes) == 4, "mode selection")
    require(
        all(
            r["ru_nm"] == "1.48" and r["technique"] == "VNA-FMR"
            for r in read_csv("fig2b_vna_fmr.csv")
        ),
        "spectrum source",
    )
    sweep = {}
    loop = read_csv("fig1a_easy_axis.csv")
    for branch, reverse in [("decreasing_H", True), ("increasing_H", False)]:
        fields = [float(r["H_Oe"]) for r in loop if r["branch"] == branch]
        require(
            len(fields) == len(set(fields)) == 21 and fields == sorted(fields, reverse=reverse),
            "incomplete field history",
        )
        top = PROTOCOL["py"]["preparation_Oe"]
        sweep[branch] = sorted([*fields, 0.0, top, -top], reverse=reverse)
    return {
        "sweep_Oe": sweep,
        "cases": cases,
        "modes": modes,
        "py": PROTOCOL["py"],
        "numerical": PROTOCOL["numerical"],
    }, scoring


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument(
        "--write", action="store_true", help="explicitly regenerate the calibration-only fixture"
    )
    args = parser.parse_args()
    model, scoring = design()
    path = ROOT / "training.json"
    if args.write:
        path.write_text(encode(model), encoding="utf-8")
    require(
        path.read_text(encoding="utf-8") == encode(model), "stale or contaminated training fixture"
    )
    print("C04 training SHA-256", hashlib.sha256(path.read_bytes()).hexdigest())
    print(encode(scoring))


if __name__ == "__main__":
    main()
