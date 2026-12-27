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
        eq = row["equilibrium"]
        return ("loop", eq["branch"], eq["H_Oe"], row["nz"])
    inp = row["mode"]["input"]
    return ("mode", inp["mode"], inp["H_Oe"], row["nz"])


def digest(value, digits=64):
    return (
        isinstance(value, str)
        and len(value) == digits
        and any(c != "0" for c in value)
        and all(c in "0123456789abcdef" for c in value)
    )


def check_execution(row, lane, law, hashes):
    check_backend(row, lane)
    require(
        digest(row.get("law_sha256")) and row.get("series_id") == law["series_id"],
        "invalid IEC law identity",
    )
    require(
        hashes.setdefault(law["series_id"], row["law_sha256"]) == row["law_sha256"],
        "different calibration digest for the same series",
    )


def check_backend(row, lane):
    gpu = lane[1] == "gpu"
    require(
        row.get("engine") == ENGINES[lane]
        and row.get("precision") == "double"
        and row.get("used_gpu") is gpu
        and row.get("fallback") is False,
        "execution engine, residency, precision or fallback",
    )
    rec = row.get("gpu_execution_receipt")
    require(
        "gpu_execution_receipt" in row and (isinstance(rec, dict) if gpu else rec is None),
        "missing or unexpected execution evidence",
    )
    if not gpu:
        return
    if lane[0] == "fdm":
        # Multilayer CUDA reports transfer accounting rather than single-grid masks.
        shapes = {
            "cuda_native_multilayer_convolution": "device_resident_with_observed_host_snapshots",
            "cuda_native_multilayer_projected_gradient_bb_host_controller": "device_resident_bb_vectors_with_observed_host_snapshots",
        }
        require(
            rec.get("execution_shape") in shapes
            and rec.get("data_residency") == shapes[rec["execution_shape"]]
            and rec.get("payload_precision") == "double"
            and rec.get("scalar_bytes") == 8
            and rec.get("layer_count") == 2
            and rec.get("setup_h2d_bytes", 0) > 0
            and rec.get("observed_snapshot_d2h_bytes", 0) > 0
            and all(rec.get(k) == 0 for k in ("warm_step_h2d_bytes", "warm_step_d2h_bytes")),
            "invalid CUDA multilayer telemetry",
        )
        return
    if "accounting" in rec:
        rec = rec["accounting"]
        require(isinstance(rec, dict), "invalid minimizer evidence")
    require(
        rec.get("execution_class") == rec.get("resolved") == "device_resident"
        and rec.get("device_ordinal") == 0
        and rec.get("precision") in ("double", "fp64")
        and rec.get("accounting_valid") is True
        and rec.get("executed") in ("cuda_fem", "cuda_fem_initial_equilibrium")
        and all(
            rec.get(k) == 0
            for k in (
                "fallback_count",
                "failed_attempt_count",
                "resolved_host_operator_mask",
                "executed_host_operator_mask",
                "resolved_unknown_operator_mask",
                "executed_unknown_operator_mask",
            )
        ),
        "invalid native FEM GPU receipt",
    )
    required = rec.get("required_operator_mask", 0)
    active = rec.get("executed_device_operator_mask", 0)
    require(
        active > 0
        and required == rec.get("resolved_device_operator_mask")
        and (active & required) == active,
        "FEM GPU operator coverage",
    )
    if rec["executed"] == "cuda_fem_initial_equilibrium":
        require(rec.get("accepted_step_count") == 0, "unexpected accepted minimizer step")
    else:
        require(
            rec.get("accepted_step_count", 0) > 0 and active == required, "missing FEM GPU steps"
        )


def measurements(receipt, model):
    source = receipt["source"]["source"]
    require(
        receipt.get("passed") is True
        and receipt.get("suite") == "all"
        and receipt.get("case") is None
        and source.get("git_dirty") is False,
        "unclean or partial qualification",
    )
    require(
        digest(source.get("git_sha"), 40)
        and receipt.get("package_source_commit") == source["git_sha"]
        and receipt.get("gpu")
        and receipt.get("cpu"),
        "source and devices",
    )
    require(
        all(digest(receipt.get("libraries", {}).get(k)) for k in ("fdm", "fem"))
        and all(
            digest(receipt.get(k))
            for k in (
                "package_sha256",
                "package_source_identity_sha256",
                "mtj_m1_1_saf_b1",
                "mtj_m2_1_b1_fem_saf",
            )
        ),
        "missing binary digests",
    )
    require(
        receipt["c04_training_sha256"] == hashlib.sha256(encode(model).encode()).hexdigest(),
        "training digest",
    )
    require(
        receipt.get("c04_inputs_sha256")
        == {
            name: hashlib.sha256((ROOT / name).read_bytes()).hexdigest()
            for name in (
                "protocol.json",
                "../ru-py-2007.json",
                "co_bloemen.csv",
                "co_ru_fig3.csv",
                "fig1a_easy_axis.csv",
                "fig2b_vna_fmr.csv",
            )
        },
        "source measurements or protocol changed",
    )
    nz = PY["nz"]
    expected = {
        ("coupling", name, d) for name, case in model["cases"].items() for d in case["queries_nm"]
    }
    expected.update(("mode", m["mode"], m["H_Oe"], nz) for m in model["modes"])
    first_optic = next(m["H_Oe"] for m in model["modes"] if m["mode"] == "optic")
    expected.update(("mode", "optic", first_optic, n) for n in (4, 8, 16, 32))
    expected.update(
        ("loop", branch, h, nz) for branch, fields in model["sweep_Oe"].items() for h in fields
    )
    expected.update(("loop", "refinement", 300, n) for n in (4, 8, 16, 32, 64))
    labels = [g["name"] for g in receipt["tests"]]
    require(len(labels) == len(set(labels)), "duplicate group")
    required = {
        "mtj planner",
        "legacy rkky",
        "NM/FM transport marker",
        "IEC scene",
        "energy gradient",
        "IEC field scale",
        "IEC density",
        "IEC native guard",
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
    required.update(("cli/check_cli_c03", "cli/check_cli_box"))
    require(required <= set(labels), "missing regression or operator group")
    cli = next(g for g in receipt["tests"] if g["name"] == "cli/check_cli_c03")
    engines = {
        "fdm-cpu": "cpu_reference_multilayer",
        "fdm-gpu": "cuda_native_multilayer_convolution",
        "fem-cpu": "fem_cpu_native",
        "fem-gpu": "fem_native_gpu",
    }
    expected_cli = {
        (lane, model, False)
        for lane in engines
        for model in ("table", "constant", "uniform_map", "varying_map", "stepped_map")
    }
    expected_cli.update((lane, "uniform_map", True) for lane in ("fdm-cpu", "fdm-gpu"))
    seen = {(r["lane"], r["model"], r["cancellation"]) for r in cli["observations"]}
    require(
        digest(cli.get("binary_sha256"))
        and seen == expected_cli
        and len(cli["observations"]) == len(expected_cli)
        and all(
            r["engine"] == engines[r["lane"]]
            and r["precision"] == "double"
            and r["fallback"] is False
            and digest(r["final_sha256_le_f64"])
            and r["steps"] == 2
            for r in cli["observations"]
        ),
        "invalid public CLI evidence",
    )
    box = next(g for g in receipt["tests"] if g["name"] == "cli/check_cli_box")
    examples = {"rkky_ru.py": "table", "rkky_ru_map.py": "spatial"}
    box_rows = {(r["example"], r["lane"]): r for r in box["observations"]}
    require(
        box["binary_sha256"] == cli["binary_sha256"]
        and len(box["observations"]) == len(box_rows)
        and set(box_rows) == {(e, lane) for e in examples for lane in engines},
        "incomplete public Box evidence",
    )
    for (example, name), r in box_rows.items():
        require(
            r["engine"] == engines[name]
            and r["model"] == examples[example]
            and r["precision"] == "double"
            and r["fallback"] is False
            and r["steps"] == 1000
            and r["pair_count"] > 0
            and abs(r["time_s"] - 1e-11) < 1e-22
            and all(
                digest(r[key])
                for key in (
                    "original_sha256",
                    "script_sha256",
                    "initial_sha256_le_f64",
                    "final_sha256_le_f64",
                )
            )
            and r["initial_sha256_le_f64"] != r["final_sha256_le_f64"],
            "invalid public Box evidence",
        )
        if name.endswith("-gpu"):
            other = box_rows[example, name[:-3] + "cpu"]
            require(
                0 <= r["max_cpu_gpu_delta"] <= 1e-8
                and all(
                    r[k] == other[k]
                    for k in ("pair_count", "original_sha256", "initial_sha256_le_f64")
                ),
                "public Box CPU/GPU mismatch",
            )
    found = {}
    hashes = {}
    for group in receipt["tests"]:
        require(group["passed"] > 0, "empty group")
        if group["name"].startswith("mtj_"):
            require(group["passed"] == 1, "unexpected outer test count")
        if group["name"].startswith("native/"):
            require(digest(group.get("binary_sha256")), "missing native binary")
        if group["name"].endswith("_map_qualification"):
            entries = [
                json.loads(line.removeprefix("C03 density "))
                for line in group["observations"]
                if line.startswith("C03 density ")
            ]
            # One zero reference, then opposite / left / right for J1 and J2.
            require(
                [r["field"] for r in entries] == ["eden_ex", "eden_total"] * 7
                and all(r["step"] == 1 for r in entries),
                "incomplete spatial energy evidence",
            )
            for r in entries:
                limit = 1e-12 * 1e-3 * 1e-16
                near(r["limit_J"], limit, 1e-45, "density tolerance")
                near(r["abs_error_J"], abs(r["integral_J"] - r["scalar_J"]), 1e-34, "density error")
                near(r["integral_J"], r["scalar_J"], limit, "spatial energy integral")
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
        history = [
            (r["equilibrium"]["branch"], r["equilibrium"]["H_Oe"])
            for r in rows
            if "equilibrium" in r and r["equilibrium"]["branch"] != "refinement"
        ]
        require(
            history
            == [(b, h) for b in ("decreasing_H", "increasing_H") for h in model["sweep_Oe"][b]],
            "field history order",
        )
        for r in rows:
            require((r["solver"], r["device"]) == lane, "mixed group")
            law = model["cases"][r.get("series", "py30")]["law"]
            check_execution(r, lane, law, hashes)
            if "series" in r:
                require(len(r.get("angle_receipts", [])) == 4, "missing angle runs")
                for run in r["angle_receipts"]:
                    check_execution(run, lane, law, hashes)
                    for k in ("j1", "j2"):
                        near(run[k], r[k], 1e-15, "inconsistent J across angles")
            elif "mode" in r:
                other = r.get("second_endpoint", {})
                check_execution(other, lane, law, hashes)
                require(other["nz"] == r["nz"], "inconsistent sampling depth")
                for k in ("j1", "j2"):
                    near(other[k], r[k], 1e-15, "inconsistent J across time samples")
        found[lane] = {key(r): r for r in rows}
    require(set(found) == set(ENGINES), "four lanes required")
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


def weights(nz, fem):
    return [0.5] + [1.0] * (nz - 1) + [0.5] if fem else [1.0] * nz


def min_pivot(diagonal, links):
    """LDL^T test of positive definiteness of the in-plane angular Hessian."""
    diag = list(diagonal)
    for i, link in enumerate(links):
        diag[i] += link
        diag[i + 1] += link
    for i, link in enumerate(links):
        require(diag[i] > 0, "unstable stationary point")
        diag[i + 1] -= link * link / diag[i]
    require(diag[-1] > 0, "unstable stationary point")
    return min(diag)


def static_balance(row):
    """Differentiate the planar discrete energy independently at each z level."""
    eq = row["equilibrium"]
    planes = row["planes_xy"]
    nz = row["nz"]
    w = weights(nz, row["solver"] == "fem")
    n = len(w)
    require(len(planes) == 2 * n, "layer resolution")
    angles = []
    for x, y, z in planes:
        near(math.hypot(x, y), 1, 1e-8, "uniform plane")
        near(z, 0, 1e-9, "in-plane state")
        angles.append(math.atan2(y, x))
    for part, label in [(planes[:n], "mean_a"), (planes[n:], "mean_b")]:
        for k, values in enumerate(zip(*part)):
            near(
                sum(x * v for x, v in zip(w, values)) / nz,
                eq[label][k],
                1e-9,
                "layer vs plane average",
            )
    dz = PY["t_m"] / nz
    mass = [PY["ms_A_m"] * dz * vol for vol in w + w]
    field, easy = 1e-4 * eq["H_Oe"], 1e-4 * PY["mode_anisotropy_Oe"]
    grad = [m * (field + easy * math.cos(a)) * math.sin(a) for m, a in zip(mass, angles)]
    diag = [m * (field * math.cos(a) + easy * math.cos(2 * a)) for m, a in zip(mass, angles)]
    links = []
    for i, (lhs, r) in enumerate(zip(angles, angles[1:])):
        j1, j2 = (row["j1"], row["j2"]) if i == n - 1 else (2 * PY["exchange_J_m"] / dz, 0.0)
        d = lhs - r
        slope = j1 * math.sin(d) + j2 * math.sin(2 * d)
        links.append(j1 * math.cos(d) + 2 * j2 * math.cos(2 * d))
        grad[i] += slope
        grad[i + 1] -= slope
    residual = max(abs(g) / (4e-7 * math.pi * m) for g, m in zip(grad, mass))
    require(
        residual <= NUM["relaxation_torque_A_m"] + 1e-6,
        f"unbalanced angular derivative at {eq['H_Oe']} Oe: {residual} A/m",
    )
    twist = max(
        abs(math.degrees(math.remainder(angles[i] - angles[i + n - 1], math.tau))) for i in (0, n)
    )
    return dict(
        h_Oe=eq["H_Oe"],
        branch=eq["branch"],
        nz=nz,
        max_residual_A_m=residual,
        twist_deg=twist,
        min_ldl_pivot_J_m2=min_pivot(diag, links),
    )


def continuum_optic(h_oe, j1, j2):
    """Laterally uniform film. Free outer face, IEC at z=t, u(z)=cosh(kappa*z)."""
    t = PY["t_m"]
    a = PY["exchange_J_m"]
    ms = PY["ms_A_m"]
    q = -(j1 + 2 * j2) * t / a
    require(math.isfinite(q) and q >= 0, "expected a soft optic surface mode")
    # Weak form: A u'(t) + (J1 + 2 J2) u(t) = 0. Solve x tanh(x) = q.
    lo, hi = 0.0, q + 1
    for _ in range(72):
        x = (lo + hi) / 2
        if x * math.tanh(x) < q:
            lo = x
        else:
            hi = x
    shift = -2 * a * (lo / t) ** 2 / ms
    k = (h_oe + PY["mode_anisotropy_Oe"]) * 1e-4 + shift
    require(k > 0, "unstable parallel continuum state")
    return PY["gamma_GHz_T"] * math.sqrt(k * (k + 4e-7 * math.pi * ms))


def mode_frequency(row):
    """Use an independent Rayleigh quotient and check the whole eigenvector."""
    m = row["mode"]
    bias = (m["input"]["H_Oe"] + PY["mode_anisotropy_Oe"]) * 1e-4
    optic = m["input"]["mode"] == "optic"
    nz = row["nz"]
    dz = PY["t_m"] / nz
    w = weights(nz, row["solver"] == "fem")
    profile = m["profile"]
    require(len(profile) == len(w) and all(0 < x <= 1 for x in profile), "mode shape")
    near(profile[-1], 1.0, 1e-12, "normalized mode")
    a = 2 * PY["exchange_J_m"] / dz
    u = [0.0] * len(w)
    for i, (x, y) in enumerate(zip(profile, profile[1:])):
        u[i] += a * (x - y)
        u[i + 1] -= a * (x - y)
    u[-1] += 2 * optic * (row["j1"] + 2 * row["j2"]) * profile[-1]
    mass = [v * dz * PY["ms_A_m"] for v in w]
    shift = sum(x * y for x, y in zip(u, profile)) / sum(x * y * y for x, y in zip(mass, profile))
    for x, v, b in zip(u, mass, profile):
        near(x / v, shift * b, 1e-11, "depth eigenvector residual")
    k = bias + shift
    require(k > 0, "unstable starting state")
    ref = PY["gamma_GHz_T"] * math.sqrt(k * (k + 4e-7 * math.pi * PY["ms_A_m"]))
    near(m["reference_GHz"], ref, 1e-9, "depth mode")
    dt = m["dt_s"]
    t = m["sample_time_s"]
    near(t, PY["sample_time_s"], 0, "mode sampling clock")
    near(dt, t / max(128, 2 * nz**2), 1e-27, "integration step")
    near(m["eps"], 1e-5, 0, "initial angle")
    for run, end in [(row, t), (row["second_endpoint"], 2 * t)]:
        near(run["last_time_s"], end, 1e-20, "physical endpoint")
        require(run["steps"] >= round(end / dt), "incomplete LLG trajectory")
    y0, y1, y2 = m["projected_y"]
    near(y0, m["eps"] * sum(x * v for x, v in zip(w, profile)) / nz, 1e-15, "initial projection")
    require(-1 < y1 / y0 < 1 and ref < 0.5 / t / 1e9, "unresolvable oscillation")
    frequency = math.acos(y1 / y0) / (math.tau * t * 1e9)
    near(y2 / y0, 2 * (y1 / y0) ** 2 - 1, NUM["double_angle_error"], "second time endpoint")
    near(frequency / ref, 1, NUM["mode_relative_error"], "measured mode")
    near(m["frequency_GHz"], frequency, 1e-10, "reported mode")
    return frequency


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
    require(
        encode(PROTOCOL) == encode(json.loads((ROOT / "protocol.json").read_text())),
        "protocol changed during assessment",
    )
    require(
        len(fmr) == 8
        and all(0 < float(r["frequency_GHz"]) < 0.5 / PY["sample_time_s"] / 1e9 for r in fmr),
        "invalid observations",
    )
    nz = PY["nz"]
    results = {}
    for (solver, device), rows in found.items():
        summary = {"balance": []}
        for k, r in rows.items():
            if k[0] == "coupling":
                check_coefficients(r, references[k[1:]])
                for term, value in references[k[1:]].items():
                    near(r[term], value, 1e-15, "table vs calibration")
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
                    0 < r["steps"] < 12000
                    and 0 <= r["last_torque_A_m"] <= NUM["relaxation_torque_A_m"]
                    and abs(eq["M_over_Ms"]) <= 1 + 1e-9,
                    "unsettled loop point",
                )
                has_history = eq["branch"] != "refinement" and not (
                    eq["branch"] == "decreasing_H" and eq["H_Oe"] == PY["preparation_Oe"]
                )
                if has_history:
                    require(
                        r.get("predictor_nz") == min(16, nz // 2)
                        and abs(r["predictor_M_over_Ms"]) <= 1 + 1e-9,
                        "coarse continuation",
                    )
                else:
                    require(
                        r.get("predictor_nz") is None and r.get("predictor_M_over_Ms") is None,
                        "unexpected continuation",
                    )
                summary["balance"].append(static_balance(r))
        summary["max_normalized_iec"] = max(
            max(r["normalized"].values()) for r in rows.values() if "series" in r
        )
        summary["max_recovery_J_m2"] = (
            max(r["normalized"]["recovery"] for r in rows.values() if "series" in r)
            * NUM["energy_scale_J_m2"]
        )
        summary["zero_field"] = {
            branch: rows["loop", branch, 0.0, nz]["equilibrium"]["M_over_Ms"]
            for branch in model["sweep_Oe"]
        }
        summary["Mr_over_Ms"] = summary["zero_field"]["decreasing_H"]
        require(max(map(abs, summary["zero_field"].values())) < 1e-3, "unstable remanence")
        frequencies = {k: mode_frequency(r) for k, r in rows.items() if k[0] == "mode"}
        h0 = next(m["H_Oe"] for m in model["modes"] if m["mode"] == "optic")
        summary["refinement"] = [
            {
                "nz": n,
                "M_300_Oe": rows["loop", "refinement", 300, n]["equilibrium"]["M_over_Ms"],
                "optic_GHz": frequencies.get(("mode", "optic", h0, n)),
            }
            for n in (4, 8, 16, 32, 64)
        ]
        limit = continuum_optic(h0, **references["py30", PY["mode_d_nm"]])
        summary["continuum_optic_GHz"] = limit
        errors = [
            abs(r["optic_GHz"] / limit - 1)
            for r in summary["refinement"]
            if r["optic_GHz"] is not None
        ]
        require(
            len(errors) == 4 and all(last > cur for last, cur in zip(errors, errors[1:])),
            "optic depth convergence",
        )
        summary["relative_optic_error_at_nz"] = errors[-1]
        last, fine = summary["refinement"][-2:]
        near(last["M_300_Oe"], fine["M_300_Oe"], NUM["depth_M_delta"], "depth convergence")
        summary["loop"] = []
        for x in loops:
            h = float(x["H_Oe"])
            obs = float(x["M_over_Ms"])
            prediction = rows["loop", x["branch"], h, nz]["equilibrium"]["M_over_Ms"]
            summary["loop"].append(
                dict(
                    branch=x["branch"],
                    h_Oe=h,
                    observed=obs,
                    read_H_halfwidth_Oe=float(x["read_H_halfwidth_Oe"]),
                    read_M_halfwidth=float(x["read_M_halfwidth"]),
                    outside_vertical_readout=abs(prediction - obs) > float(x["read_M_halfwidth"]),
                    predicted=prediction,
                    error=prediction - obs,
                )
            )
        summary["modes"] = []
        for x in fmr:
            h = float(x["H_Oe"])
            obs = float(x["frequency_GHz"])
            f = frequencies["mode", x["mode"], h, nz]
            summary["modes"].append(
                dict(
                    mode=x["mode"],
                    h_Oe=h,
                    observed_GHz=obs,
                    predicted_GHz=f,
                    error_GHz=f - obs,
                    read_H_halfwidth_Oe=float(x["read_H_halfwidth_Oe"]),
                    read_frequency_halfwidth_GHz=float(x["read_frequency_halfwidth_GHz"]),
                    outside_vertical_readout=abs(f - obs)
                    > float(x["read_frequency_halfwidth_GHz"]),
                )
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
            dm < NUM["cpu_gpu_max_delta_m"] and df < NUM["cpu_gpu_max_relative_frequency"],
            "CPU/GPU mismatch",
        )
        parity[solver] = dict(max_layer_vector_delta=dm, max_relative_frequency_delta=df)
    for device in ("cpu", "gpu"):
        a, b = (results[s + "-" + device] for s in ("fdm", "fem"))
        # Both solvers were evaluated on the same ordered experimental abscissae.
        delta_m = [abs(x["predicted"] - y["predicted"]) for x, y in zip(a["loop"], b["loop"])]
        delta_optic = [
            abs(x["predicted_GHz"] - y["predicted_GHz"])
            for x, y in zip(a["modes"], b["modes"])
            if x["mode"] == "optic"
        ]
        parity[device] = dict(
            mean_abs_M_delta=mean(delta_m),
            max_abs_M_delta=max(delta_m),
            max_abs_optic_delta_GHz=max(delta_optic),
        )
        require(
            mean(delta_m) <= NUM["depth_M_delta"] and max(delta_m) < NUM["depth_max_M_delta"],
            "resolved-depth FDM vs FEM loop mismatch",
        )
        require(
            max(delta_optic) < NUM["depth_max_optic_delta_GHz"],
            "resolved-depth FDM vs FEM optic mode mismatch",
        )
    terms = [r for group in scoring.values() for r in group["coefficients_J_m2"]]
    resolved_signs = [r for r in terms if r["sign_match"] is not None]
    zero = scoring[PROTOCOL["crossing_series"]]["zero"]
    sign_ok = bool(resolved_signs) and all(r["sign_match"] for r in resolved_signs)
    resolved_both = [r for r in terms if r["robust_sign_match"] is not None]
    blockers = []
    if not PROTOCOL["material"]["independent_measurement_uncertainty"] or any(
        x["measurement_uncertainty"] == "not_reported" for x in loops + fmr
    ):
        blockers.extend(["graphical_bounds_only", "no_independent_measurement_uncertainty"])
    limits = PROTOCOL["material"]["response_limits"]
    if any(v["loop_errors"]["mae"] > limits["mean_abs_M_over_Ms"] for v in results.values()):
        blockers.append("magnetization_error_exceeds_readout_limit")
    for mode in ("acoustic", "optic"):
        if any(
            v[mode + "_errors_GHz"]["mae"] > limits["mean_abs_frequency_GHz"]
            for v in results.values()
        ):
            blockers.append(mode + "_error_exceeds_readout_limit")
    if len(resolved_both) != len(terms):
        blockers.append("incomplete_joint_sign_evidence")
    if not all(r["robust_sign_match"] for r in resolved_both):
        blockers.append("robust_sign_mismatch")
    if not sign_ok:
        blockers.append("observed_sign_mismatch")
    if not zero["inside"]:
        blockers.append("zero_outside_nominal_bracket")
    if not zero["fully_contained"]:
        blockers.append("zero_envelope_extends_beyond_held_bracket")
    if any(t["prediction_sign"] in ("unknown", "indeterminate") for t in resolved_signs):
        blockers.append("unresolved_predicted_signs")
    if any(t["observed_point_inside_prediction"] is False for t in terms):
        blockers.append("observed_point_outside_prediction")
    if any(t["amplitude_overlap"] is False for t in terms):
        blockers.append("disjoint_amplitudes")
    if any(t["amplitude_overlap"] is None for t in terms):
        blockers.append("missing_amplitude_bounds")
    # A numerical failure above rejects the receipt before publication.
    checks = {
        "operator": all(
            v["max_normalized_iec"] <= NUM["normalized_iec_max"] for v in results.values()
        ),
        "stable_planar_states": all(
            b["min_ldl_pivot_J_m2"] > 0 for v in results.values() for b in v["balance"]
        ),
        "depth_resolved_modes": all(
            len(v["modes"]) == len(fmr) and len(v["refinement"]) == 5 for v in results.values()
        ),
        "complete_history": all(len(v["loop"]) == len(loops) for v in results.values()),
        "four_lanes": set(found) == set(ENGINES),
    }
    require(all(checks.values()), "failed numerical controls")
    return dict(
        schema="fullmag.rkky.c04.results.v2",
        numerical="passed" if all(checks.values()) else "failed",
        numerical_checks=checks,
        material_status="not_qualified" if blockers else "qualified",
        robust_sign_matches=sum(r["robust_sign_match"] for r in resolved_both),
        jointly_resolved_signs=len(resolved_both),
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
    parser.add_argument(
        "--require-material",
        action="store_true",
        help="also fail on a rejected material comparison",
    )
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
    if args.require_material and result["material_status"] != "qualified":
        raise SystemExit("Material criteria failed: " + ", ".join(result["material_blockers"]))


if __name__ == "__main__":
    main()
