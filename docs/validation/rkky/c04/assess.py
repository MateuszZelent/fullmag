"""Audit one clean C04 four-lane receipt, then compare with held-out data.

Run after verify-rkky-c04. No fitting and no external dependencies.
"""

from __future__ import annotations

import argparse
import csv
import hashlib
import json
import math
from pathlib import Path
from statistics import mean

from calibration import PROTOCOL, ROOT, design, encode, read_csv, require

ENGINES = {
    ("fdm", "cpu"): "cpu_reference_multilayer",
    ("fdm", "gpu"): "cuda_native_multilayer_convolution",
    ("fem", "cpu"): "fem_cpu_native",
    ("fem", "gpu"): "fem_native_gpu",
}
NUM = PROTOCOL["numerical"]
PY = PROTOCOL["py"]


def near(value, expected, tolerance, name):
    require(
        math.isfinite(value) and abs(value - expected) <= tolerance,
        f"{name}: {value} vs {expected}",
    )


def key(row):
    if "series" in row:
        return ("coupling", row["series"], row["d_nm"])
    if "equilibrium" in row:
        return ("loop", row["equilibrium"]["H_Oe"])
    inp = row["mode"]["input"]
    return ("mode", inp["mode"], inp["H_Oe"])


def measurements(receipt, model):
    source = receipt["source"]["source"]
    require(
        receipt["passed"]
        and receipt["suite"] == "all"
        and not receipt["case"]
        and not source["git_dirty"],
        "unclean or partial qualification",
    )
    require(
        len(source["git_sha"]) == 40
        and len(bytes.fromhex(source["git_sha"])) == 20
        and receipt["gpu"]
        and receipt["cpu"],
        "source and devices",
    )
    require(
        receipt["c04_training_sha256"] == hashlib.sha256(encode(model).encode()).hexdigest(),
        "training digest",
    )
    expected = {
        ("coupling", name, d) for name, case in model["cases"].items() for d in case["queries_nm"]
    }
    expected.update(("mode", m["mode"], m["H_Oe"]) for m in model["modes"])
    expected.update(
        ("loop", sign * h) for h in [0, *PY["resolved_abs_fields_Oe"]] for sign in (-1, 1)
    )
    labels = [g["name"] for g in receipt["tests"]]
    require(len(labels) == len(set(labels)), "duplicate group")
    required = {
        "mtj planner",
        "legacy rkky",
        "NM/FM transport marker",
        "IEC scene",
        "energy gradient",
        "native/fem_mtj_interfaces_variational_fd_test",
        "native/fem_mtj_gpu_zero_warm_transfer_test",
        "native/fem_eigen_mtj_analytical_test",
    }
    for target in ("mtj_m1_1_saf_b1", "mtj_m2_1_b1_fem_saf"):
        for device in ("cpu", "cuda"):
            for stage, kind in [
                ("ab", "numerical"),
                ("c", "table"),
                ("c03", "map"),
                ("c04", "material"),
            ]:
                required.add(f"{target}/rkky_{stage}_{device}_{kind}_qualification")
    require(required <= set(labels), "missing regression or operator group")
    found = {}
    for group in receipt["tests"]:
        require(group["passed"] > 0, "empty group")
        if not group["name"].endswith("_material_qualification"):
            continue
        rows = [json.loads(line[4:]) for line in group["observations"] if line.startswith("C04 {")]
        require(
            len(rows) == len(expected) and {key(r) for r in rows} == expected,
            "incomplete C04 group",
        )
        lane = rows[0]["solver"], rows[0]["device"]
        require(lane in ENGINES and lane not in found, "invalid or duplicate lane")
        target = "mtj_m1_1_saf_b1" if lane[0] == "fdm" else "mtj_m2_1_b1_fem_saf"
        device = "cuda" if lane[1] == "gpu" else "cpu"
        require(
            group["name"] == target + "/rkky_c04_" + device + "_material_qualification",
            "lane mismatch",
        )
        for r in rows:
            require((r["solver"], r["device"]) == lane, "mixed group")
            if "series" not in r:
                require(
                    r["engine"] == ENGINES[lane]
                    and r["precision"] == "double"
                    and r["fallback"] is False,
                    "engine mismatch",
                )
                require(len(bytes.fromhex(r["law_sha256"])) == 32, "law digest")
        found[lane] = {key(r): r for r in rows}
    require(set(found) == set(ENGINES), "four lanes required")
    require(
        len(
            {r["law_sha256"] for rows in found.values() for r in rows.values() if "series" not in r}
        )
        == 1,
        "different Py laws",
    )
    return found


def distribution(errors):
    return {
        "count": len(errors),
        "mae": mean(map(abs, errors)),
        "max_abs": max(map(abs, errors)),
        "rmse": math.sqrt(mean(e * e for e in errors)),
    }


def check_coefficients(row, expected):
    e0, e90, e180 = row["energy_J_m2"]
    recovered = [(e180 - e0) / 2, e90 - (e0 + e180) / 2]
    tol = NUM["normalized_iec_max"] * NUM["energy_scale_J_m2"]
    for i, k in enumerate(("j1", "j2")):
        near(row["recovered"][i], recovered[i], 1e-17, "energy inversion")
        near(recovered[i], expected[k], tol, "recovered " + k)
    require(
        set(row["normalized"]) == {"field", "torque", "energy", "recovery", "constant"},
        "operator metrics",
    )
    require(
        all(0 <= v <= NUM["normalized_iec_max"] for v in row["normalized"].values()),
        "operator accuracy",
    )


def static_balance(row):
    """Independent in-plane energy derivative at each magnetic depth."""
    eq = row["equilibrium"]
    planes = row["planes_xy"]
    fem = row["solver"] == "fem"
    require(len(planes) == (4 if fem else 2), "layer resolution")
    angles = []
    for x, y, z in planes:
        near(math.hypot(x, y), 1, 1e-8, "uniform plane")
        near(z, 0, 1e-9, "in-plane state")
        angles.append(math.atan2(y, x))
    n = len(angles) // 2
    for part, label in [(planes[:n], "mean_a"), (planes[n:], "mean_b")]:
        for k, values in enumerate(zip(*part)):
            near(mean(values), eq[label][k], 1e-9, "layer vs plane average")
    t, ms = PY["t_m"], PY["ms_A_m"]
    fields = []
    for i, angle in enumerate(angles):
        field = 1e-4 * (eq["H_Oe"] + PY["mode_anisotropy_Oe"] * math.cos(angle)) * math.sin(angle)
        if i in (n - 1, n):
            diff = angle - angles[2 * n - 1 - i]
            field += (row["j1"] + 2 * row["j2"] * math.cos(diff)) * math.sin(diff) * n / (ms * t)
        if fem:
            field += 4 * PY["exchange_J_m"] * math.sin(angle - angles[i ^ 1]) / (ms * t * t)
        fields.append(abs(field) / (4e-7 * math.pi))
    require(max(fields) <= NUM["relaxation_torque_A_m"] + 1e-6, "unbalanced angular derivative")
    twist = max(abs(math.degrees(angles[i] - angles[i + 1])) for i in [0, 2]) if fem else 0.0
    return dict(h_Oe=eq["H_Oe"], max_residual_A_m=max(fields), twist_deg=twist)


def mode_frequency(row):
    m = row["mode"]
    bias = (m["input"]["H_Oe"] + PY["mode_anisotropy_Oe"]) * 1e-4
    optic = m["input"]["mode"] == "optic"
    k = bias + 2 * optic * (row["j1"] + 2 * row["j2"]) / (PY["ms_A_m"] * PY["t_m"])
    gamma = PY["gamma_GHz_T"] * math.tau * 1e9
    near(m["dt_s"], 1e-16, 0, "mode time step")
    near(m["eps"], 1e-4, 0, "mode displacement")
    values = []
    for i, (pair, ref) in enumerate(
        [(m["z_pm"], k), (m["y_pm"], k + 4e-7 * math.pi * PY["ms_A_m"])]
    ):
        slope = (-1) ** i * (pair[0] - pair[1]) / (2 * gamma * m["dt_s"] * m["eps"])
        near(slope, m["stiffness_T"][i], 1e-12, "perturbation slope")
        near(slope, ref, 1e-5 * abs(ref), "linearized LLG")
        require(slope > 0, "unstable mode")
        values.append(slope)
    f = PY["gamma_GHz_T"] * math.sqrt(math.prod(values))
    near(f, m["frequency_GHz"], 1e-10, "mode frequency")
    return f


def score(receipt):
    model, scoring = design()
    require((ROOT / "training.json").read_text() == encode(model), "training mismatch")
    found = measurements(receipt, model)
    references = {}
    for name, group in scoring.items():
        for q in group["coefficients_J_m2"]:
            references.setdefault((name, q["d_nm"]), {"j2": 0.0})[q["term"]] = q["prediction"]
    loops = read_csv("fig1a_easy_axis.csv")
    fmr = read_csv("fig2b_vna_fmr.csv")
    require(
        len(loops) == 42 and all(float(x["ru_nm"]) == PY["loop_d_nm"] for x in loops), "loop source"
    )
    resolved = [x for x in loops if abs(float(x["H_Oe"])) in PY["resolved_abs_fields_Oe"]]
    require(
        len(resolved) == 28 and len({(x["branch"], x["H_Oe"]) for x in resolved}) == 28,
        "loop branches",
    )
    results = {}
    for (solver, device), rows in found.items():
        summary = {"balance": []}
        for k, r in rows.items():
            if k[0] == "coupling":
                check_coefficients(r, references[k[1:]])
                continue
            d = PY["loop_d_nm" if k[0] == "loop" else "mode_d_nm"]
            for term, value in references["py30", d].items():
                near(r[term], value, 1e-15, "held-out law")
            if k[0] == "loop":
                eq = r["equilibrium"]
                near(
                    eq["M_over_Ms"], (eq["mean_a"][0] + eq["mean_b"][0]) / 2, 1e-13, "layer average"
                )
                require(
                    0 < r["steps"] < 2000
                    and 0 <= r["last_torque_A_m"] <= NUM["relaxation_torque_A_m"]
                    and abs(eq["M_over_Ms"]) <= 1 + 1e-9,
                    "unsettled loop point",
                )
                summary["balance"].append(static_balance(r))
        summary["max_normalized_iec"] = max(
            max(r["normalized"].values()) for r in rows.values() if "series" in r
        )
        summary["max_recovery_J_m2"] = (
            max(r["normalized"]["recovery"] for r in rows.values() if "series" in r)
            * NUM["energy_scale_J_m2"]
        )
        summary["Mr_over_Ms"] = rows["loop", 0]["equilibrium"]["M_over_Ms"]
        summary["loop"] = []
        for x in resolved:
            h = float(x["H_Oe"])
            obs = float(x["M_over_Ms"])
            prediction = rows["loop", h]["equilibrium"]["M_over_Ms"]
            summary["loop"].append(
                dict(
                    branch=x["branch"],
                    h_Oe=h,
                    observed=obs,
                    predicted=prediction,
                    error=prediction - obs,
                )
            )
        summary["modes"] = []
        for x in fmr:
            h = float(x["H_Oe"])
            obs = float(x["frequency_GHz"])
            f = mode_frequency(rows["mode", x["mode"], h])
            summary["modes"].append(
                dict(mode=x["mode"], h_Oe=h, observed_GHz=obs, predicted_GHz=f, error_GHz=f - obs)
            )
        summary["loop_errors"] = distribution([x["error"] for x in summary["loop"]])
        for kind in ("acoustic", "optic"):
            summary[kind + "_errors_GHz"] = distribution(
                [x["error_GHz"] for x in summary["modes"] if x["mode"] == kind]
            )
        results[solver + "-" + device] = summary
    parity = {}
    for solver in ("fdm", "fem"):
        cpu, gpu = [found[solver, device] for device in ("cpu", "gpu")]
        dm = max(
            math.dist(cpu[k]["equilibrium"][term], gpu[k]["equilibrium"][term])
            for k in cpu
            if k[0] == "loop"
            for term in ("mean_a", "mean_b")
        )
        df = max(
            abs(cpu[k]["mode"]["frequency_GHz"] / gpu[k]["mode"]["frequency_GHz"] - 1)
            for k in cpu
            if k[0] == "mode"
        )
        require(
            dm <= NUM["cpu_gpu_max_delta_m"] and df <= NUM["cpu_gpu_max_relative_frequency"],
            "CPU/GPU mismatch",
        )
        parity[solver] = dict(max_layer_vector_delta=dm, max_relative_frequency_delta=df)
    terms = [r for group in scoring.values() for r in group["coefficients_J_m2"]]
    resolved_signs = [r for r in terms if r["sign_match"] is not None]
    zero = scoring[PROTOCOL["crossing_series"]]["zero"]
    sign_ok = bool(resolved_signs) and all(r["sign_match"] for r in resolved_signs)
    blockers = ["graphical_bounds_only", "no_independent_measurement_uncertainty"]
    if not sign_ok:
        blockers.append("observed_sign_mismatch")
    if not zero["inside"]:
        blockers.append("zero_outside_nominal_bracket")
    if not zero["fully_contained"]:
        blockers.append("zero_envelope_extends_beyond_held_bracket")
    if any(t["prediction_sign"] in ("unknown", "indeterminate") for t in resolved_signs):
        blockers.append("unresolved_predicted_signs")
    if any(t["amplitude_overlap"] is False for t in terms):
        blockers.append("disjoint_amplitudes")
    if any(t["amplitude_overlap"] is None for t in terms):
        blockers.append("missing_amplitude_bounds")
    # This dataset contains graphical reading bounds, not independent
    # measurement confidence intervals. Never promote it to a release claim.
    return dict(
        schema="fullmag.rkky.c04.results.v1",
        numerical="passed",
        material_status="not_qualified",
        material_blockers=blockers,
        nominal_crossing_and_signs=sign_ok and zero["inside"],
        sign_matches=sum(r["sign_match"] for r in resolved_signs),
        resolved_signs=len(resolved_signs),
        unresolved_signs=len(terms) - len(resolved_signs),
        scoring=scoring,
        parity=parity,
        lanes=results,
        source=receipt["source"]["source"]["git_sha"],
        native_package=receipt["package_source_commit"],
        source_files={
            p.name: hashlib.sha256(p.read_bytes()).hexdigest()
            for p in [
                ROOT / "protocol.json",
                ROOT / "training.json",
                ROOT.parent / "ru-py-2007.json",
                ROOT / "co_bloemen.csv",
                ROOT / "co_ru_fig3.csv",
                ROOT / "fig1a_easy_axis.csv",
                ROOT / "fig2b_vna_fmr.csv",
            ]
        },
    )


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("receipt", type=Path)
    parser.add_argument("--out", type=Path, required=True)
    args = parser.parse_args()
    result = score(json.loads(args.receipt.read_text()))
    result["receipt_sha256"] = hashlib.sha256(args.receipt.read_bytes()).hexdigest()
    args.out.mkdir(exist_ok=True, parents=True)
    (args.out / "results.json").write_text(encode(result), encoding="utf-8")
    with (args.out / "matrix.csv").open("w", encoding="utf-8", newline="") as stream:
        writer = csv.writer(stream, lineterminator="\n")
        writer.writerow(
            [
                "solver",
                "device",
                "max_recovery_J_m2",
                "Mr_over_Ms",
                "MAE_M_over_Ms",
                "MAE_acoustic_GHz",
                "MAE_optic_GHz",
                "max_CPU_GPU_dm",
                "max_CPU_GPU_rel_df",
            ]
        )
        for name, lane in sorted(result["lanes"].items()):
            solver, device = name.split("-")
            dif = result["parity"][solver]
            writer.writerow(
                [
                    solver,
                    device,
                    lane["max_recovery_J_m2"],
                    lane["Mr_over_Ms"],
                    lane["loop_errors"]["mae"],
                    lane["acoustic_errors_GHz"]["mae"],
                    lane["optic_errors_GHz"]["mae"],
                    dif["max_layer_vector_delta"],
                    dif["max_relative_frequency_delta"],
                ]
            )
    print("C04", result["numerical"], result["material_status"], result["parity"])


if __name__ == "__main__":
    main()
