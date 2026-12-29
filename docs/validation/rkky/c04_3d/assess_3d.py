"""Check the finite C04 extension against a clean complete RKKY receipt."""

import argparse
import csv
import hashlib
import json
import math
from pathlib import Path
import sys

import reference as ref

ROOT = Path(__file__).resolve().parent
sys.path.insert(0, str(ROOT.parent / "c04"))
import assess as baseline  # noqa: E402
from calibration import design, encode, require  # noqa: E402

PROTOCOL = json.loads((ROOT / "protocol.json").read_text())
LIMIT = PROTOCOL["criteria"]
TARGET = {"fdm": "mtj_m1_1_saf_b1", "fem": "mtj_m2_1_b1_fem_saf"}
STATIC = {
    "parallel": [[1, 0, 0], [1, 0, 0]],
    "antiparallel": [[1, 0, 0], [-1, 0, 0]],
    "normal": [[0, 0, 1], [0, 0, 1]],
}


def sha(path):
    return hashlib.sha256(path.read_bytes()).hexdigest()


def key(case):
    return case["n"], case["rough"], case["mode"], case.get("wide", False)


def delta(a, b):
    if isinstance(a, list):
        return max(delta(x, y) for x, y in zip(a, b, strict=True))
    require(math.isfinite(a) and math.isfinite(b), "non-finite sample")
    return abs(a - b)


def near(a, b, tol, reason):
    err = delta(a, b)
    require(err <= tol, f"{reason}: error {err} > {tol}")


def expected_series(mode, n):
    count = (
        1
        if mode in STATIC
        else PROTOCOL["coarse_steps" if n == 4 else "fine_steps"]
        * (2 if mode in ("half_dt", "acute_half_dt") else 1)
    )
    return list(range(0, count + 1, max(1, count // 8)))


def physics(row, lane, model):
    n, rough, mode, wide = key(row["case"])
    fe = lane[0] == "fem"
    baseline.check_backend(row, lane)
    geo = row["geometry"]
    near(geo["raised_fraction"], 0.25 if rough else 0.0, 1e-11, "step coverage")
    require(0 <= geo["max_gap_error_m"] < 1e-20, "local gap")
    layout = geo["layout"]
    if fe:
        for label in ("topology", "certificate"):
            require(
                layout[label].startswith("sha256:")
                and baseline.digest(layout[label][7:]),
                "FEM digest",
            )
        require(
            layout["nodes"] > 0
            and layout["cells"] > 0
            and min(layout["p05"].values()) >= 0.1,
            "element quality",
        )
        extent = 0 if mode == "no_demag" else (40 if wide else 24)
        near(
            layout["min_m"],
            [-(10 + extent) * 1e-9] * 2 + [-extent * 1e-9],
            1e-20,
            "air lower",
        )
        near(
            layout["max_m"],
            [(10 + extent) * 1e-9] * 2 + [(62.48 + extent) * 1e-9],
            1e-20,
            "air upper",
        )
    else:
        z = 2 if n == 12 else 1
        require(
            layout["mode"] == "three_d"
            and layout["grid"] == [n, n, (30 + int(rough)) * z],
            "masked grid",
        )
        near(layout["cell_m"], [20e-9 / n, 20e-9 / n, 1e-9 / z], 1e-20, "voxel")
        require(row["final"]["active"] == 2 * n * n * 30 * z, "masked support")
    require((row["solver"], row["device"]) == lane, "wrong execution lane")
    py = model["py"]
    law = model["cases"]["py30"]["law"]
    js = [0, 0] if mode == "no_iec" else ref.coupling(law)
    near(row["iec"]["J_m2"], js, 1e-15, "calibration")
    near(row["iec"]["area_m2"], ref.AREA_M2, 1e-28, "paired area")
    require(row["iec"]["pairs"] == n * n * (2 if fe else 1), "pair count")
    require(baseline.digest(row.get("calibration_sha256")), "calibration digest")
    if mode != "no_iec" and not rough:
        require(row["law_sha256"] == row["calibration_sha256"], "table digest")
        require(
            row["series_id"] == law["series_id"] and baseline.digest(row["law_sha256"]),
            "flat calibration identity",
        )
        near([row["j1"], row["j2"]], js, 1e-15, "table provenance")
    initial = STATIC.get(
        mode, PROTOCOL["acute" if mode in ("acute", "acute_half_dt") else "initial"]
    )
    near(row["initial"], initial, 1e-14, "initial state")
    series = row["series"]
    require(
        [s["step"] for s in series] == expected_series(mode, n),
        "incomplete time series",
    )
    count = series[-1]["step"]
    if lane[1] == "gpu" and fe:
        require(
            row["gpu_execution_receipt"]["accepted_step_count"] == count,
            "missing GPU steps",
        )
    if lane[1] == "gpu" and not fe:
        require(
            row["gpu_execution_receipt"]["execution_shape"]
            == "cuda_native_multilayer_convolution",
            "expected CUDA convolution",
        )
    if fe:
        require(row["rhs_evals"] >= 4 * count, "missing RK4 stages")
    if mode == "no_demag":
        require(
            row["demag_operator"] is None
            and not row["poisson"]
            and not row["demag_solves"],
            "unexpected demag operator",
        )
    elif fe:
        pois = row["poisson"]
        require(
            row["demag_operator"] == "fem_poisson_robin"
            and pois["boundary_condition"] == "robin"
            and pois["potential_order"] == 1
            and pois["potential_true_dof_count"] > row["final"]["active"],
            "3D shared-domain Robin",
        )
        require(row["rhs_evals"] == row["demag_solves"], "missing Poisson solves")
        if lane[1] == "gpu":
            require(pois["resolved_linear_solver"] == "cudss_direct", "expected cuDSS")
        else:
            require(
                pois["linear_solver"] == "CG" and 0 <= pois["final_residual"] <= 1e-12,
                "Poisson convergence",
            )
    else:
        expected_op = (
            "native_" if lane[1] == "gpu" else ""
        ) + "multilayer_tensor_fft_newell"
        require(row["demag_operator"] == expected_op, "expected 3D Newell convolution")
    dt = (
        PROTOCOL["duration_s"]
        / PROTOCOL["coarse_steps" if n == 4 else "fine_steps"]
        / (2 if mode in ("half_dt", "acute_half_dt") else 1)
    )
    near(row["dt_s"], dt, 1e-25, "step size")
    for s in series:
        near(s["t_s"], s["step"] * dt, dt * 1e-6, "sample clock")
        require(
            all(
                math.isfinite(x)
                for x in [
                    *s["m"],
                    s["max_torque_A_m"],
                    s["E_J"],
                    s["E_ex_J"],
                    s["E_demag_J"],
                    s["E_ani_J"],
                    s["E_ext_J"],
                ]
            ),
            "non-finite diagnostics",
        )
        near(
            s["E_J"],
            sum(s[k] for k in ("E_demag_J", "E_ex_J", "E_ani_J", "E_ext_J")),
            1e-28,
            "energy components",
        )
        require(
            math.isfinite(s["max_h_demag_A_m"]) and s["max_torque_A_m"] > 0,
            "invalid field or torque",
        )
        if mode == "no_demag":
            near(s["max_h_demag_A_m"], 0, 1e-18, "disabled field")
            near(s["E_demag_J"], 0, 1e-32, "disabled demag")
        else:
            require(
                s["E_demag_J"] > 0 and s["max_h_demag_A_m"] > 0,
                "missing magnetostatics",
            )
    c = ref.dot(*initial)
    near(
        series[0]["E_ex_J"] / ref.AREA_M2,
        -js[0] * c - js[1] * c * c,
        1e-12,
        "initial IEC density",
    )
    volume = ref.VOLUME * 1e-27
    ext = -py["ms_A_m"] * volume * sum(ref.dot(m, PROTOCOL["field_T"]) for m in initial)
    ku = 0.5 * py["ms_A_m"] * py["mode_anisotropy_Oe"] * 1e-4
    near(series[0]["E_ext_J"], ext, 1e-28, "applied field")
    near(
        series[0]["E_ani_J"],
        -ku * volume * sum(m[0] ** 2 for m in initial),
        1e-28,
        "anisotropy",
    )
    final = row["final"]
    near(final["volume_m3"], [ref.VOLUME * 1e-27] * 2, 1e-34, "volume")
    require(0 <= final["max_norm_error"] <= LIMIT["unit_abs"], "magnetisation length")
    require(
        len(final["layers"]) == 2
        and all(
            len(m) == 3 and 0.9 < ref.dot(m, m) <= 1 + 1e-10 for m in final["layers"]
        ),
        "layer averages",
    )
    require(0 <= row["max_rise_J"] <= LIMIT["max_energy_increase_J"], "LLG dissipation")
    require(series[-1]["E_J"] < series[0]["E_J"], "no dissipation")
    require(
        all(
            b["E_J"] <= a["E_J"] + LIMIT["max_energy_increase_J"]
            for a, b in zip(series, series[1:])
        ),
        "energy growth",
    )
    expect = ref.demag(initial, rough, py["ms_A_m"]) if mode != "no_demag" else 0
    return abs(series[0]["E_demag_J"] / expect - 1) if expect else 0.0


def collect(receipt, model):
    require(
        receipt.get("c04_3d_protocol_sha256") == sha(ROOT / "protocol.json"),
        "3D protocol mismatch",
    )
    require(
        receipt["c04_training_sha256"] == PROTOCOL["training_sha256"],
        "different training data",
    )
    require(
        PROTOCOL["n"] == [4, 12]
        and PROTOCOL["stack_nm"] == [30, 1.48, 30]
        and (PROTOCOL["side_nm"], PROTOCOL["footprint_nm"], PROTOCOL["step_nm"])
        == (20, 10, 1),
        "geometry mismatch",
    )
    require(
        PROTOCOL["reference"]
        == dict(integration="surface_gauss_log", per_log=8, depth=28),
        "reference quadrature",
    )
    runs = {}
    errors = {}
    for lane in baseline.ENGINES:
        solver, device = lane
        name = (
            TARGET[solver]
            + "/rkky_c04_3d_"
            + ("cpu" if device == "cpu" else "cuda")
            + "_qualification"
        )
        groups = [g for g in receipt["tests"] if g["name"] == name]
        require(
            len(groups) == 1 and groups[0]["passed"] == 1,
            "missing or duplicate " + name,
        )
        lines = groups[0]["observations"]
        expected = [
            c for c in PROTOCOL["cases"] if not c.get("wide") or solver == "fem"
        ]
        require(
            len(lines) == len(expected)
            and all(line.startswith("C04 3D {") for line in lines),
            "3D observations",
        )
        rows = [json.loads(line.removeprefix("C04 3D ")) for line in lines]
        require(
            [r["case"] for r in rows] == expected,
            "missing, duplicated or mislabeled case",
        )
        runs[lane] = {key(r["case"]): r for r in rows}
        require(len(runs[lane]) == len(expected), "nonunique protocol")
        require(len(expected) == (36 if solver == "fem" else 26), "incomplete protocol")
        errors[lane] = {k: physics(row, lane, model) for k, row in runs[lane].items()}
    require(
        len(
            {
                row["calibration_sha256"]
                for rows in runs.values()
                for row in rows.values()
            }
        )
        == 1,
        "calibration changed across lanes",
    )
    return runs, errors


def trajectory(row):
    return [row["initial"]] + [
        row["states"][str(s["step"])]["layers"] for s in row["series"][1:]
    ]


def check_history(row):
    case = row["case"]
    times = expected_series(case["mode"], case["n"])
    require(
        set(row["states"]) == {str(i) for i in times[1:]}, "missing layer observation"
    )
    y = trajectory(row)
    near(
        row["series"][0]["m"],
        [(a + b) / 2 for a, b in zip(*y[0])],
        1e-10,
        "initial average",
    )
    near(y[-1], row["final"]["layers"], 1e-10, "published endpoint")
    for sample, pair in zip(row["series"][1:], y[1:], strict=True):
        require(
            len(pair) == 2
            and all(len(m) == 3 and 0.9 < ref.dot(m, m) <= 1 + 1e-10 for m in pair),
            "invalid trajectory",
        )
        near(
            sample["m"],
            [(a + b) / 2 for a, b in zip(*pair)],
            1e-10,
            "reported layer averages",
        )
    for step in row["states"].values():
        near(step["volume_m3"], row["final"]["volume_m3"], 1e-34, "changed volume")
        require(
            step["active"] == row["final"]["active"]
            and 0 <= step["max_norm_error"] <= LIMIT["unit_abs"],
            "snapshot support or unit length",
        )
    if case["mode"] not in STATIC:
        require(
            delta(y[0], y[-1]) > 1e-4 and all(abs(ref.dot(*m)) < 0.9 for m in y),
            "stationary or collinear",
        )


def slope_error(row, py):
    case = row["case"]
    y = trajectory(row)
    h = row["series"][1]["t_s"]
    ref_slope = ref.initial_slopes(
        PROTOCOL,
        py,
        case["rough"],
        row["iec"]["J_m2"],
        case["mode"] != "no_demag",
        row["initial"],
    )
    # Second order forward difference on the common physical sample clock.
    diff = [
        [(-3 * y[0][i][j] + 4 * y[1][i][j] - y[2][i][j]) / (2 * h) for j in range(3)]
        for i in range(2)
    ]
    return delta(diff, ref_slope) / max(abs(x) for m in ref_slope for x in m)


def apparent(rows, n, rough, wide=False):
    def energy(which):
        return rows[n, rough, which, wide]["series"][0]["E_demag_J"]

    return (energy("antiparallel") - energy("parallel")) / (2 * ref.AREA_M2)


def assess_runs(receipt, model):
    runs, errors = collect(receipt, model)
    ms = model["py"]["ms_A_m"]
    exact = [
        -ref.MU0 * ms**2 * model["py"]["t_m"] * ref.factors(r)["mutual"][0]
        for r in [False, True]
    ]
    signal = exact[1] - exact[0]
    matrix = []
    # Validate every history before pairwise comparisons access other lanes.
    for rows in runs.values():
        for row in rows.values():
            check_history(row)
    for lane, rows in runs.items():
        solver, device = lane
        other = runs[solver, "gpu" if device == "cpu" else "cpu"]
        cross = runs["fdm" if solver == "fem" else "fem", device]
        require(
            all(row["geometry"] == other[k]["geometry"] for k, row in rows.items()),
            "different CPU/GPU geometry",
        )
        dm = max(
            delta(trajectory(row), trajectory(other[k])) for k, row in rows.items()
        )
        de = max(
            delta(
                [s[label] for s in row["series"]],
                [s[label] for s in other[k]["series"]],
            )
            for k, row in rows.items()
            for label in ("E_J", "E_demag_J", "E_ex_J", "E_ext_J", "E_ani_J")
        )
        require(
            dm <= LIMIT["cpu_gpu_m_abs"] and de <= LIMIT["cpu_gpu_E_J"],
            f"CPU/GPU mismatch {dm}, {de}",
        )

        def path(n=4, rough=True, mode="canted", wide=False):
            return trajectory(rows[n, rough, mode, wide])

        orientations = ("canted", "acute")
        half_dt = max(
            delta(path(n, mode=m), path(n, mode=h))
            for n in (4, 12)
            for m, h in zip(orientations, ("half_dt", "acute_half_dt"))
        )
        require(half_dt <= LIMIT["temporal_m_abs"], "temporal refinement")
        effects = {
            term: delta(path(), path(mode=term)) for term in ("no_demag", "no_iec")
        }
        require(
            min(effects.values()) > LIMIT["min_effect_m"], "missing operator response"
        )
        a = rows[4, True, "canted", False]["series"][0]
        b = rows[4, True, "no_iec", False]["series"][0]
        near(a["E_demag_J"], b["E_demag_J"], 1e-28, "IEC changed static demag")
        j1, j2 = ref.coupling(model["cases"]["py30"]["law"])
        c = ref.dot(*PROTOCOL["initial"])
        near(
            (a["E_J"] - b["E_J"]) / ref.AREA_M2,
            -j1 * c - j2 * c * c,
            1e-12,
            "IEC energy",
        )
        mesh = max(
            delta(path(4, r, m), path(12, r, m))
            for r in (False, True)
            for m in orientations
        )
        inter = max(
            delta(path(12, r, m), trajectory(cross[12, r, m, False]))
            for r in (False, True)
            for m in orientations
        )
        error = max(v for k, v in errors[lane].items() if k[0] == 12 and not k[3])
        approx = {n: [apparent(rows, n, r) for r in (False, True)] for n in (4, 12)}
        steps = {n: values[1] - values[0] for n, values in approx.items()}
        step_error = abs(steps[12] / signal - 1)

        def slope_at(n):
            return max(
                slope_error(rows[n, r, m, False], model["py"])
                for r in (False, True)
                for m in orientations
            )

        slope = slope_at(12)
        # Variance of a volume-weighted distribution of unit spins.
        rms = min(
            math.sqrt(max(0.0, 1 - ref.dot(v, v)))
            for mode in orientations
            for v in path(12, True, mode)[-1]
        )
        require(rms > LIMIT["min_nonuniform_rms"], "spatially uniform dynamics")
        checks = {
            "static": error <= LIMIT[solver + "_static_relative"],
            "step": step_error <= LIMIT["step_signal_relative"],
            "mesh": mesh <= LIMIT["mesh_m_abs"],
            "cross": inter <= LIMIT["fdm_fem_m_abs"],
            "initial_slope": slope <= LIMIT["slope_relative"],
        }
        bounds = {}
        if solver == "fem":
            wide_steps = {
                n: apparent(rows, n, True, True) - apparent(rows, n, False, True)
                for n in (4, 12)
            }
            air = max(
                abs(
                    rows[n, r, m, True]["series"][0]["E_demag_J"]
                    / rows[n, r, m, False]["series"][0]["E_demag_J"]
                    - 1
                )
                for r in (False, True)
                for n in (4, 12)
                for m in ("parallel", "antiparallel", "canted")
                if (n, r, m, True) in rows
            )
            air_m = max(delta(path(4, r), path(4, r, wide=True)) for r in (False, True))
            bounds = dict(
                airbox_relative=air,
                wide_static_relative=max(
                    v for k, v in errors[lane].items() if k[0] == 12 and k[3]
                ),
                airbox_dm=air_m,
                coarse_wide_step_J_m2=wide_steps[4],
                wide_step_J_m2=wide_steps[12],
                airbox_step_relative=abs(wide_steps[12] - steps[12]) / abs(signal),
            )
            checks["wide_static"] = (
                bounds["wide_static_relative"] <= LIMIT["fem_static_relative"]
            )
            checks["airbox"] = (
                max(air, bounds["airbox_step_relative"]) <= LIMIT["fem_airbox_relative"]
                and air_m <= LIMIT["mesh_m_abs"]
            )
        if solver == "fdm":
            require(
                max(errors[lane].values()) <= LIMIT["fdm_static_relative"],
                "free-space tensor",
            )
        matrix.append(
            dict(
                solver=solver,
                device=device,
                cases=len(rows),
                cpu_gpu_dm=dm,
                cpu_gpu_dE_J=de,
                dt_dm=half_dt,
                mesh_dm=mesh,
                cross_dm=inter,
                max_norm_error=max(r["final"]["max_norm_error"] for r in rows.values()),
                max_energy_rise_J=max(r["max_rise_J"] for r in rows.values()),
                initial_slope_relative=slope,
                static_relative=error,
                coarse_static_relative=max(
                    v for k, v in errors[lane].items() if k[0] == 4 and not k[3]
                ),
                coarse_step_J_m2=steps[4],
                flat_J_m2=approx[12][0],
                rough_J_m2=approx[12][1],
                step_J_m2=steps[12],
                step_relative=step_error,
                without_iec_dm=effects["no_iec"],
                without_demag_dm=effects["no_demag"],
                geometry_dm=delta(path(12, False), path(12, True)),
                coarse_slope_relative=slope_at(4),
                min_final_rms=rms,
                **bounds,
                checks=checks,
            )
        )
    return dict(
        schema="fullmag.rkky.c04.3d.results.v1",
        source=receipt["package_source_commit"],
        references=dict(flat_J_m2=exact[0], rough_J_m2=exact[1], step_J_m2=signal),
        execution_and_parity=True,
        quantitative_3d=all(all(row["checks"].values()) for row in matrix),
        material_qualified=False,
        matrix=matrix,
    )


def score(receipt):
    # Reuse the complete gate, including old groups and all four training
    # identities. A diagnostic (dirty, subset, or synthetic) run cannot pass.
    model, _ = design()
    baseline.measurements(receipt, model)
    groups = {g["name"]: g for g in receipt["tests"]}
    native = groups.get("native/newell_anisotropic_contract", {})
    require(
        native.get("passed") == 1
        and native.get("observations")
        == ["Newell CUDA FP64+FP32: 24 components passed"]
        and native.get("arch", "").startswith("sm_")
        and native["arch"][3:].isdigit(),
        "missing CUDA Newell check",
    )
    require(
        groups.get("Newell cubature", {}).get("passed", 0) >= 9,
        "missing Newell cubature check",
    )
    return assess_runs(receipt, model)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("receipt", type=Path)
    parser.add_argument("--out", type=Path, required=True)
    parser.add_argument("--require-quantitative", action="store_true")
    args = parser.parse_args()
    result = score(json.loads(args.receipt.read_text()))
    result["receipt_sha256"] = sha(args.receipt)
    args.out.mkdir(exist_ok=True, parents=True)
    (args.out / "results.json").write_text(encode(result), encoding="utf-8")
    fields = list(
        dict.fromkeys(key for row in result["matrix"] for key in row if key != "checks")
    )
    with (args.out / "matrix.csv").open("w", newline="", encoding="utf-8") as handle:
        writer = csv.DictWriter(
            handle, fieldnames=fields, lineterminator="\n", extrasaction="ignore"
        )
        writer.writeheader()
        writer.writerows(result["matrix"])
    print(
        "C04 3D execution and CPU/GPU parity passed. Quantitative criteria:",
        result["quantitative_3d"],
    )
    if args.require_quantitative and not result["quantitative_3d"]:
        raise SystemExit(1)


if __name__ == "__main__":
    main()
