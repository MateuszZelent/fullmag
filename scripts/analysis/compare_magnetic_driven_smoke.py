#!/usr/bin/env python3
"""Compare independently activated 1 mT and 0.5 mT driven controls.

This is a finite-window, global-response linearity diagnostic. It does not
establish convergence, eigenmodes, or a material susceptibility.

Prepare each series with prepare_magnetic_driven_smoke.py using
--dmi-mj-m2 3.65 and --amplitude-b-mt 1.0 or 0.5. Run each generated
control.py, drive_x.py and drive_y.py separately using docker-dev-script.
Save each successful JSON receipt as <label>.json in its series' activation
directory. Supply the host and solver-visible result roots for each series:

  python -B scripts/analysis/compare_magnetic_driven_smoke.py \
    --high-models-dir HIGH_MODELS --high-activation-dir HIGH_RECEIPTS \
    --high-local-results-dir HIGH_HOST_ROOT --high-server-results-dir HIGH_SERVER_ROOT \
    --low-models-dir LOW_MODELS --low-activation-dir LOW_RECEIPTS \
    --low-local-results-dir LOW_HOST_ROOT --low-server-results-dir LOW_SERVER_ROOT \
    --output NEW_REPORT.json

Exit 0 indicates diagnostic consistency, 3 indicates unqualified or inconsistent
results, and 2 indicates missing or invalid evidence. The output must be new.
"""
from __future__ import annotations

import argparse
import json
from pathlib import Path

import numpy as np

from measure_magnetic_driven_smoke import load_case, measure_series, resolve_store, topology_check
from prepare_magnetic_driven_smoke import CASES


def check_identities(sources):
    """Require distinct terminal activations and physical runs for all six cases."""
    # "attempt" identifies the shared DEV build, not a physical run.
    for key in ("run_id", "request_id"):
        values = [source["activation"][key] for series in sources.values() for source in series.values()]
        if len(values) != 6 or len(set(values)) != 6:
            raise ValueError(f"The six cases require independent {key} identities")


def check_series_pair(high, low, high_sources, low_sources, max_control_error=1e-6):
    """Check physical support and the independent unforced reference before comparison."""
    check_identities({"1mT": high_sources, "0.5mT": low_sources})
    if len({s["Dind_J_per_m2"] for group in (high_sources, low_sources) for s in group.values()}) != 1:
        raise ValueError("The six cases have different DMI")
    for cases in (high, low):
        for label in CASES:
            if cases[label]["layout"] != high["control"]["layout"]:
                raise ValueError("The six cases must share the same physical grid and magnetic support")
            if not np.array_equal(cases[label]["times"], high["control"]["times"]):
                raise ValueError("The six cases must share the same recorded clock")
    a, b = np.asarray(high["control"]["m"]), np.asarray(low["control"]["m"])
    if a.shape != b.shape or not np.all(np.isfinite(a)) or not np.all(np.isfinite(b)):
        raise ValueError("Invalid reference magnetization")
    initial_error = float(np.max(np.abs(a[0] - b[0])))
    control_error = float(np.max(np.abs(a - b)))
    if initial_error > max_control_error or control_error > max_control_error:
        raise ValueError("Independent unforced controls disagree")
    return {"control_initial_max_abs_error": initial_error, "control_max_abs_error": control_error,
            "max_control_abs_error": max_control_error}


def compare_measurements(high, low, max_relative_difference=0.1):
    """Compare complex M/H tensors only at frequencies qualified by both series."""
    if not np.isfinite(max_relative_difference) or not 0 < max_relative_difference < 1:
        raise ValueError("Relative difference threshold must be between zero and one")
    if high["phasor"] != low["phasor"] or high["susceptibility"] != low["susceptibility"]:
        raise ValueError("Susceptibility conventions differ")
    def by_frequency(measurement):
        values = {}
        for point in measurement["accepted"]:
            f = point["frequency_hz"]
            if f in values:
                raise ValueError("Duplicate qualified frequency")
            chi = np.asarray(point["chi_real"]) + 1j * np.asarray(point["chi_imag"])
            if chi.shape != (2, 2) or not np.all(np.isfinite(chi)):
                raise ValueError("Invalid complex susceptibility tensor")
            values[f] = chi
        return values
    a, b = by_frequency(high), by_frequency(low)
    common = sorted(a.keys() & b.keys())
    comparisons = []
    for frequency in common:
        norm_a, norm_b = float(np.linalg.norm(a[frequency])), float(np.linalg.norm(b[frequency]))
        scale = max(norm_a, norm_b)
        if scale <= np.finfo(float).tiny:
            comparisons.append({"frequency_hz": frequency, "relative_tensor_difference": None,
                                "consistent": False, "reason": "unresolved_zero_response"})
            continue
        difference = float(np.linalg.norm(a[frequency] - b[frequency]) / scale)
        comparisons.append({"frequency_hz": frequency, "relative_tensor_difference": difference,
                            "chi_1mT_frobenius": norm_a, "chi_0_5mT_frobenius": norm_b,
                            "consistent": difference <= max_relative_difference})
    only_high, only_low = sorted(a.keys() - b.keys()), sorted(b.keys() - a.keys())
    status = ("no_common_qualified_frequencies" if not common else
              "qualified_frequency_sets_differ" if only_high or only_low else
              "diagnostic_consistent" if all(p["consistent"] for p in comparisons) else
              "diagnostic_inconsistent")
    return {"status": status, "max_relative_tensor_difference": max_relative_difference,
            "metric": "Frobenius(chi_1mT - chi_0.5mT) / max(Frobenius(chi_1mT), Frobenius(chi_0.5mT))",
            "only_1mT_hz": only_high, "only_0_5mT_hz": only_low, "common": comparisons,
            "limitation": "Two amplitudes and a finite time window provide a diagnostic only."}


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    for name in ("high", "low"):
        for kind in ("models", "activation", "local-results", "server-results"):
            parser.add_argument(f"--{name}-{kind}-dir", type=Path, required=True)
    parser.add_argument("--max-relative-difference", type=float, default=0.1)
    parser.add_argument("--output", type=Path, required=True)
    args = parser.parse_args()
    if args.output.exists() or any(not p.is_absolute() or ".." in p.parts
                                  for p in (args.high_server_results_dir, args.low_server_results_dir)):
        parser.error("Use a new output file and absolute server result roots without '..'")
    report = {"schema": "fullmag.magnetic_driven_linearity.v1", "sources": {}, "comparison": None}
    try:
        cases = {}
        for name, amplitude in (("high", 1.0), ("low", 0.5)):
            root = getattr(args, name + "_local_results_dir")
            server = getattr(args, name + "_server_results_dir")
            models = getattr(args, name + "_models_dir")
            activations = getattr(args, name + "_activation_dir")
            report["sources"][name] = {}
            cases[name] = {}
            for label in CASES:
                store, stage, source = resolve_store(root, server, models, activations, label,
                                                     amplitude_b_mt=amplitude)
                report["sources"][name][label] = source
                cases[name][label] = load_case(store, stage, label)
            report.setdefault("topology", {})[name] = topology_check(cases[name])
        report["reference_check"] = check_series_pair(cases["high"], cases["low"],
                                                        report["sources"]["high"], report["sources"]["low"])
        if not all(report["topology"][n]["qualified_at_sampled_times"] for n in ("high", "low")):
            report["status"] = "no_common_qualified_frequencies"
            report["reason"] = "A single skyrmion was not qualified at sampled times in both series."
        else:
            report["measurements"] = {name: measure_series(cases[name], amplitude_b_t=amplitude * 1e-3)
                                      for name, amplitude in (("high", 1.0), ("low", 0.5))}
            report["comparison"] = compare_measurements(report["measurements"]["high"],
                report["measurements"]["low"], args.max_relative_difference)
            report["status"] = report["comparison"]["status"]
    except (ValueError, KeyError, OSError, ImportError) as exc:
        report["status"], report["error"] = "not_verified", str(exc)
    with args.output.open("x", encoding="utf-8") as file:
        json.dump(report, file, indent=2, allow_nan=False)
        file.write("\n")
    print(json.dumps({"status": report["status"], "output": str(args.output), "error": report.get("error")}, indent=2))
    return 2 if report["status"] == "not_verified" else (0 if report["status"] == "diagnostic_consistent" else 3)


if __name__ == "__main__":
    raise SystemExit(main())
