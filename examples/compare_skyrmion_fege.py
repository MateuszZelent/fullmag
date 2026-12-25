"""Reproduce the FeGe recovery and Fig. 2 comparisons from exported data."""

from __future__ import annotations

import argparse
import json
from pathlib import Path

import numpy as np


DEFAULT_REPORTS = Path(__file__).resolve().parents[1] / "public_docs/site/_static/tutorials/skyrmion-fege"


def read(folder, name):
    return json.loads((folder / name).read_text(encoding="utf-8"))


def trace(folder, name):
    rows = read(folder, f"{name}.skyrmion.json")["samples"]
    if any(row["status"] != "ok" or abs(row["q"] + 1) > 0.05 for row in rows):
        raise ValueError(f"{name} has no continuous Q ≈ -1 track")
    t, x, y = np.array([[r["time_s"], r["x_m"], r["y_m"]] for r in rows]).T * 1e9
    return t, x[0] - x, y[0] - y


def recovery(t, d, z, cutoff=15):
    """Fit d + s z = d_inf and z = z0 exp(-(t-5)/tau) after the drive."""
    selected = (t >= 5 - 1e-5) & (t <= cutoff + 0.001)
    if selected.sum() < 3 or np.any(z[selected] <= 0):
        raise ValueError("Need three or more positive transverse offsets in the fit interval")
    slope, intercept = np.polyfit(z[selected], d[selected], 1)
    rate, _ = np.polyfit(t[selected] - 5, np.log(z[selected]), 1)
    if slope >= 0 or rate >= 0:
        raise ValueError("Not a monotonic restoring mode")
    return dict(tau_ns=-1 / rate, s=-slope, asymptote_nm=intercept,
                forecast_125_nm=intercept + slope * z[selected][0] * np.exp(120 * rate))


def digitized_experiment(data):
    x = np.asarray(data["fig2a_x_px"]) * 200 / data["fig2a_bar_200nm_px"]
    time = np.arange(len(x)) * 5
    slope, _ = np.polyfit(time, x - x[0], 1)
    j, v = np.asarray(data["fig2b_visible_J_GA_m2_v_m_s"]).T
    return j, v, slope


def compare_flow(data, mobility):
    """Fix the mobility independently. Fit only a constant speed offset."""
    j, v, slope = digitized_experiment(data)
    training = (j >= 55) & (j < 78)
    test = j >= 80
    offset = np.mean(v[training] - mobility * j[training])
    predicted = mobility * j[test] + offset
    relative = np.abs(predicted / v[test] - 1)
    return dict(
        mobility_m_s_per_GA_m2=mobility,
        offset_m_s=offset,
        calibration_count=int(training.sum()),
        test_count=int(test.sum()),
        test_mae_m_s=np.mean(np.abs(predicted - v[test])),
        test_max_relative=relative.max(),
        test_rmse_m_s=np.sqrt(np.mean((predicted - v[test])**2)),
        text_86_9_m_s=mobility * 86.9 + offset,
        fig2a_measured_m_s=slope,
        fig2a_predicted_m_s=mobility * 84.7 + offset,
        test_J_observed_predicted=np.stack((j[test], v[test], predicted), axis=1).tolist(),
    )


def projected_distance(rows, period_nm=200):
    """Rigid translation estimate at switch-off, using the full spin stack."""
    start, switch = rows[:2]
    dx = (start["core_x_mod_nm"] - switch["core_x_mod_nm"] + period_nm / 2) % period_nm - period_nm / 2
    dy = start["core_y_nm"] - switch["core_y_nm"]
    return dx + start["G_over_alpha_Dxx"] * dy


def comparison(folder):
    validation = read(folder, "validation.json")
    data = read(folder, "song-figures.json")
    predictions = {}
    for key, check in (("exp2", "long2"), ("recovery5", "recovery5"),
                       ("recovery_high5", "recovery_high5")):
        fit = recovery(*trace(folder, key))
        t, d, z = trace(folder, check)
        if not np.isclose(t[-1], 125):
            raise ValueError(f"{check} does not end at 125 ns")
        fit["measured_125_nm"] = d[-1]
        fit["error_nm"] = fit["forecast_125_nm"] - d[-1]
        predictions[key] = fit
    current = np.array([57.0, 70.0, 86.9])
    estimates = np.array([projected_distance(validation[key]["fields"]) / 5
                          for key in ("song57", "song70", "song2")])
    mobility = (current @ estimates) / (current @ current)
    time, ref = np.asarray(data["fig3c_time_ns_d_nm"]).T
    errors = {}
    for key in ("recovery5", "pin20", "pin200relaxed"):
        t, d, _ = trace(folder, key)
        delta = np.interp(time, t, d) - ref
        errors[key] = dict(rmse_nm=np.mean(delta**2)**0.5,
                           mae_nm=np.mean(abs(delta)), error_125_nm=delta[-1])
    extra = {}
    for key in ("s8a", "s8b"):
        time, ref = np.asarray(data[key + "_time_ns_d_nm"]).T
        t, d, _ = trace(folder, key)
        delta = np.interp(time, t, d) - ref
        extra[key] = dict(rmse_nm=np.mean(delta**2)**0.5,
                          mae_nm=np.mean(abs(delta)), error_150_nm=delta[-1])
    return {
        "fig3c": errors,
        "figS8": extra,
        "recovery": predictions,
        "clean_J_and_projected_v": np.column_stack((current, estimates)).tolist(),
        "flow": compare_flow(data, mobility),
    }


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("folder", type=Path, nargs="?", default=DEFAULT_REPORTS, help="directory with reports, validation.json and song-fig2.json")
    args = parser.parse_args()
    print(json.dumps(comparison(args.folder), indent=2, allow_nan=False))
