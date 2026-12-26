"""Cross-check the C03 raw receipts and export the four-lane numerical matrix."""
import csv
import json
from pathlib import Path


root = Path(__file__).resolve().parent
qualification = json.loads((root / "wyniki-c03.json").read_text(encoding="utf-8"))
cli = json.loads((root / "wyniki-c03-cli.json").read_text(encoding="utf-8"))
if not __debug__:
    raise RuntimeError("Enable assertions to audit C03")
assert qualification["passed"] and qualification["suite"] == "all"
assert not qualification["source"]["source"]["git_dirty"]
assert cli["qualified_revision"] == qualification["source"]["source"]["git_sha"]
assert cli["package_revision"] == qualification["package_source_commit"]
assert cli["package_sha256"] == qualification["package_sha256"]
assert cli["libraries"] == qualification["libraries"]
example = cli["example"]
assert example["engine"] == "cpu_reference_multilayer" and example["precision"] == "double"
assert example["fallback"] is False and example["step"] == 1000 and abs(example["time"] - 1e-11) < 1e-23
assert len(example["m_final"]) == 32 and example["spatial"]["sample_count"] == 16
for name, key, tol in [("reference_d_m", "thickness_range_m", 1e-23),
                       ("reference_j1_j_m2", "j1_range_j_per_m2", 1e-17),
                       ("reference_j2_j_m2", "j2_range_j_per_m2", 1e-17)]:
    values = [v for row in example[name] for v in row]
    assert len(values) == 16
    lo, hi = example["spatial"][key]
    assert abs(min(values) - lo) < tol and abs(max(values) - hi) < tol
controls = {}
for group in qualification["tests"]:
    for entry in group["observations"]:
        if entry.startswith("C03 {"):
            sample = json.loads(entry[4:])
            key = sample["backend"], sample["device"], sample.get("case", "ratio")
            assert key not in controls
            controls[key] = sample
assert len(controls) == 12
parity = cli["parity"]
spectrum = cli["spectrum"]
assert len(parity) == 22 and len(spectrum["fdm"]) == 20 and len(spectrum["fem"]) == 10
cancellations = [r for r in parity if r["cancellation"]]
assert {r["lane"] for r in cancellations} == {"fdm-cpu", "fdm-gpu"}
assert all(r["max_vector_delta_zero_iec"] <= 1e-11 for r in cancellations)
for result in parity + spectrum["fdm"] + spectrum["fem"]:
    if "steps" in result:
        expected = {"fdm-cpu": "cpu_reference_multilayer", "fdm-gpu": "cuda_native_multilayer_convolution",
                    "fem-cpu": "fem_cpu_native", "fem-gpu": "fem_native_gpu"}[result["lane"]]
    elif "sign" in result:
        expected = {"cpu": "cpu_reference_multilayer", "gpu": "cuda_native_multilayer_convolution"}[result["device"]]
    else:
        expected = {"cpu": "fem_eigen_cpu_baseline", "gpu": "fem_eigen_native_gpu"}[result["device"]]
        if result["device"] == "gpu":
            assert result["lane"] == "production_gpu"
    assert result["engine"] == expected
    assert result["precision"] == "double" and result["fallback"] is False
# Both runs use the same build. Check the bound against the same CPU vectors
# before quoting it as an upper limit on the GPU repeat difference.
repeat = cli["repeat_check"]
assert repeat["previous_package_revision"] == cli["package_revision"]
assert repeat["example_identical"] is True
assert len(repeat["previous_dynamics"]) == len(parity)
for first, final in zip(repeat["previous_dynamics"], parity):
    assert all(first[k] == final[k] for k in ("lane", "model", "cancellation"))
    if first["model"].endswith("_map"):
        assert first["previous_samples_sha256"] == final["spatial"]["samples_sha256"]
    if first["final_sha256_le_f64"] != final["final_sha256_le_f64"]:
        assert final["lane"] == "fem-gpu"
        bound = first["max_vector_delta_cpu_gpu"] + final["max_vector_delta_cpu_gpu"]
        assert first["triangle_bound"] == bound and 0 <= bound <= 2e-8
for solver, tol in (("fdm", 1e-6), ("fem", 1e-4)):
    before, after = repeat["previous_spectrum"][solver], spectrum[solver]
    assert len(before) == len(after)
    for first, final in zip(before, after):
        assert all(first.get(k) == final.get(k)
                   for k in ("device", "engine", "model", "sign", "precision", "fallback"))
    delta = max(abs(a["frequency_hz"] / b["frequency_hz"] - 1) for a, b in zip(before, after))
    assert delta == repeat["frequency_max_relative_difference"][solver] and delta < tol
rows = []
for solver in ("fdm", "fem"):
    for device in ("cpu", "gpu"):
        abi = "cuda" if solver == "fdm" and device == "gpu" else device
        lane = solver + "-" + device
        row = {"solver": solver, "device": device}
        for term in ("J1", "J2"):
            s = controls[solver, abi, term]
            exact = -1.25e-4 if term == "J1" else -3.125e-5
            energy = s["energy_density_j_m2"]
            residual = max(abs(s["positive_half_density_j_m2"] - exact),
                           abs(s["negative_half_density_j_m2"] + exact))
            assert abs(energy) < 1e-13 and residual < 1e-13
            a, b, c, d = s["local_delta_z"]
            assert min(abs(v) for v in [a, b, c, d]) > 1e-9 and a*b < 0 and c*d < 0 and a*c < 0
            assert 0 <= s["net_max"] < s["local_peak"] * 1e-4
            row[term + "_signed_net_J_m2"] = energy
            row[term + "_max_abs_half_error_J_m2"] = residual
            row[term + "_max_local_abs_dmz"] = s["local_peak"]
            row[term + "_max_layer_mean_norm"] = s["net_max"]
        ratio = controls[solver, abi, "ratio"]["j2_to_j1_local_response"]
        assert abs(ratio - .5) < .001
        row["response_J2_over_J1"] = ratio
        runs = {r["model"]: r for r in parity if r["lane"] == lane and not r["cancellation"]}
        assert set(runs) == {"constant", "table", "uniform_map", "varying_map", "stepped_map"}
        assert all(r["steps"] == 2 for r in runs.values())
        uniform = runs["uniform_map"]
        row["sample_count"] = uniform["spatial"]["sample_count"]
        assert row["sample_count"] > 0
        row["max_abs_dm_uniform_table"] = uniform["max_vector_delta_table"]
        row["max_abs_dm_uniform_constant"] = uniform["max_vector_delta_constant"]
        assert max(row["max_abs_dm_uniform_table"], row["max_abs_dm_uniform_constant"]) <= 1e-8
        gpu_rows = [r for r in parity if r["lane"] == solver + "-gpu" and not r["cancellation"]]
        row["max_abs_dm_cpu_gpu"] = max(r["max_vector_delta_cpu_gpu"] for r in gpu_rows)
        assert row["max_abs_dm_cpu_gpu"] <= 1e-8
        for model in ("varying_map", "stepped_map"):
            row[model + "_rms_spread"] = runs[model]["local_delta_rms_spread"]
            assert row[model + "_rms_spread"] > 1e-8
        modes = {(r["device"], r["model"], r.get("sign")): r for r in spectrum[solver]}
        rel = []
        for model in runs:
            for sign in ((-1, 1) if solver == "fdm" else (None,)):
                x, y = [modes[d,model,sign]["frequency_hz"] for d in ("cpu", "gpu")]
                rel.append(abs(x-y)/max(x,y))
        row["max_relative_frequency_cpu_gpu"] = max(rel)
        assert max(rel) < (1e-6 if solver == "fdm" else 1e-4)
        for model in ("uniform_map", "varying_map", "stepped_map"):
            mode = modes[device, model, -1 if solver == "fdm" else None]
            row[model + "_Hz"] = mode["frequency_hz"]
            if model != "uniform_map":
                assert mode["relative_shift_uniform"] > 1e-4
        rows.append(row)
with (root / "Macierz-C03.csv").open("w", encoding="utf-8", newline="") as stream:
    writer = csv.DictWriter(stream, fieldnames=rows[0].keys(), lineterminator="\n")
    writer.writeheader()
    writer.writerows(rows)
print("C03 passed", len(controls), "controls,", len(parity), "dynamics,", len(spectrum["fdm"])+len(spectrum["fem"]), "frequencies")
