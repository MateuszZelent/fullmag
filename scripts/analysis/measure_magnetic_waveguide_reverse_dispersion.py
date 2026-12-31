#!/usr/bin/env python3
"""Measure -x dispersion and compare its target-frequency bound with the +x report."""
import argparse
import hashlib
import json
import math
from pathlib import Path
import sys

import numpy as np

from measure_magnetic_waveguide_dispersion import POSITIONS_S_M, fit_dispersion
from prepare_magnetic_waveguide_reverse_dispersion import LABELS, render_reverse
from prepare_magnetic_waveguide_dispersion import render as render_forward, template_dind
from prepare_magnetic_waveguide_smoke import recipe_sha256, verify_dispersion_evidence

# Laboratory arc coordinates, in increasing order. Reverse them for propagation.
REVERSE_POSITIONS_S_M = 800e-9 - POSITIONS_S_M[::-1]
SCHEMA = "fullmag.empty_guide_directional_dispersion.v1"


def reverse_fit(times, positions, pulse, baseline):
    """Fit in the coordinate increasing toward -x, then restore laboratory signs."""
    x = np.asarray(positions, dtype=float)
    a, b = np.asarray(pulse, dtype=float), np.asarray(baseline, dtype=float)
    if x.shape != REVERSE_POSITIONS_S_M.shape or not np.allclose(x, REVERSE_POSITIONS_S_M, rtol=0, atol=1e-18):
        raise ValueError("Reverse probe positions differ from the authored model")
    result = fit_dispersion(times, x[-1] - x[::-1], a[:, ::-1], b[:, ::-1])
    result["schema"] = SCHEMA
    result["direction"] = "negative_x"
    result["laboratory_positions_s_m"] = x.tolist()
    for row in result["frequencies"]:
        row["k_rad_m"] = -row["k_rad_m"]
        vg = row["group_velocity_estimate_m_s"]
        row["group_velocity_estimate_m_s"] = None if vg is None else -vg
    return result


def compare_directional_reports(forward, reverse, recipe):
    """Check the frozen bound near the target without assuming reciprocity."""
    if (forward.get("schema") != "fullmag.empty_guide_dispersion_probe.v1"
            or reverse.get("schema") != SCHEMA or reverse.get("direction") != "negative_x"):
        raise ValueError("Unexpected directional dispersion schemas")
    if any(report.get("guide_dind_j_m2", 2.8e-3) != recipe.get("guide_dind_j_m2", 2.8e-3)
           for report in (forward, reverse)):
        raise ValueError("Interfacial DMI differs between calibration directions and recipe")
    f = float(recipe["drive_frequency_hz"])
    bound = float(recipe["max_abs_k_rad_m"])
    spacing = float(recipe["probe_spacing_m"])
    directions = {}
    for direction, report, sign in (("positive_x", forward, 1), ("negative_x", reverse, -1)):
        resolution = report.get("frequency_resolution_hz")
        if (isinstance(resolution, bool) or not isinstance(resolution, (int, float))
                or not math.isfinite(resolution) or not 0 < resolution <= f / 4):
            directions[direction] = {"supported": False, "reason": "insufficient_frequency_resolution"}
            continue
        rows = [r for r in report.get("frequencies", [])
                if isinstance(r.get("frequency_hz"), (int, float)) and math.isfinite(r["frequency_hz"])]
        nearest = min(rows, key=lambda r: abs(r["frequency_hz"] - f), default=None)
        if nearest is None or abs(nearest["frequency_hz"] - f) > resolution / 2:
            directions[direction] = {"supported": False, "reason": "no_target_frequency_bin"}
            continue

        def acceptable(row):
            k = row.get("k_rad_m")
            residual = row.get("relative_fit_residual")
            reflection = row.get("backward_forward_ratio")
            return (row.get("candidate") is True
                    and all(isinstance(v, (int, float)) and math.isfinite(v) for v in (k, residual, reflection))
                    and sign * k > 0 and 0 <= residual <= .25 and 0 <= reflection <= .3)

        nearby = [r for r in rows if abs(r["frequency_hz"] - f) <= resolution and acceptable(r)]
        target_ok = acceptable(nearest)
        observed = max((abs(r["k_rad_m"]) for r in nearby), default=None)
        supported = bool(target_ok and observed is not None and observed <= bound
                         and observed * spacing < .8 * math.pi)
        directions[direction] = {"supported": supported, "target_frequency_hz": nearest["frequency_hz"],
            "target_signed_k_rad_m": nearest.get("k_rad_m") if target_ok else None,
            "max_observed_abs_k_rad_m": observed, "frequency_resolution_hz": resolution,
            "accepted_nearby_bins": len(nearby),
            "reason": "target_projection_within_bound" if supported else
                      "target_rejected_or_bound_exceeded"}
    return {"schema": "fullmag.waveguide_directional_bound.v1",
            "qualification_recipe_sha256": recipe_sha256(recipe), "target_frequency_hz": f,
            "declared_max_abs_k_rad_m": bound, "probe_spacing_m": spacing, "directions": directions,
            "bound_supported_for_both_directions": all(v["supported"] for v in directions.values()),
            "limitations": [
                "The bound is empirical for the measured transverse projection and nearby frequency bins only.",
                "It does not bound unobserved modes, other frequencies, or a different material or geometry.",
                "A signed phase wave number does not establish group velocity or energy flux direction.",
                "The two-wave fit and finite time window can be biased by reflections and mode mixing."]}


def load_reverse(args, label):
    from prepare_magnetic_waveguide_smoke import read_activation, resolve_run
    from fullmag.analysis.textures import open_texture_source
    from fullmag.analysis.textures.transport import StraightWaveguide
    from fullmag.analysis.textures.waveguide_sources import read_waveguide_sections

    templates = args.templates_dir or args.repo_root / "examples/magnetic_textures/qualification/waves"
    model = (args.models_dir / (label + ".py")).read_bytes()
    if model != render_reverse(templates, label, args.server_results_dir, args.device).encode():
        raise ValueError(f"{label}: model differs from authored reverse model")
    digest = hashlib.sha256(model).hexdigest()
    activation = read_activation(args.activation_dir, label)
    if activation["source_sha256"] != digest:
        raise ValueError(f"{label}: terminal activation identifies a different script")
    store = resolve_run(args.local_results_dir / (label + ".zarr"), activation)
    manifests = list((store / "stages").glob("stage_*_propagate/manifest.json"))
    if len(manifests) != 1:
        raise ValueError(f"{label}: expected exactly one propagation stage")
    manifest = json.loads(manifests[0].read_text())
    provenance = manifest.get("provenance") or {}
    allowed = {"gpu": {"cuda_fdm", "fdm_cuda"},
               "cpu": {"fdm_cpu", "fdm_cpu_reference", "fdm_cpu_native_hpc"}}[args.device]
    if (provenance.get("problem_name") != "magnetic_textures_waveguide_smoke_" + label
            or provenance.get("execution_engine") not in allowed or provenance.get("lossy_fallback_used") is True):
        raise ValueError(f"{label}: requested device or model provenance differs")
    recorded = provenance.get("script_sha256") or provenance.get("source_script_sha256") or provenance.get("source_hash")
    if recorded is not None and recorded != digest:
        raise ValueError(f"{label}: stage script digest differs")
    storage = json.loads((store.parent / "output-storage.json").read_text())
    expected = args.server_results_dir / (label + ".zarr") / store.parent.parent.name / store.parent.name
    if Path(storage["resolved"]["output_dir"]) != expected:
        raise ValueError(f"{label}: solver and host output mapping differs")
    stream = open_texture_source(store, stage_id="propagate", object_id="waveguide", plane="xy")
    settings = {"left_s_m": REVERSE_POSITIONS_S_M[:4].tolist(), "right_s_m": REVERSE_POSITIONS_S_M[4:].tolist(),
                "transverse_samples": 40, "equilibrium_frame_index": 0, "component": "x",
                "full_grid_is_waveguide": True}
    section = read_waveguide_sections(stream.source, stream.support,
                                      StraightWaveguide((-400e-9, 0), (1, 0), 800e-9, 160e-9), settings)
    evidence = {"activation": activation, "script_sha256": digest, "source_id": stream.source.source_id,
                "source_content_hash": stream.source.content_hash,
                "stage_manifest_sha256": hashlib.sha256(manifests[0].read_bytes()).hexdigest(),
                "execution_engine": provenance["execution_engine"]}
    return section, evidence


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    for name in ("repo-root", "models-dir", "activation-dir", "local-results-dir", "server-results-dir",
                 "forward-results-dir", "forward-report", "recipe", "output", "comparison-output"):
        parser.add_argument("--" + name, type=Path, required=True)
    parser.add_argument("--device", choices=("cpu", "gpu"), required=True)
    parser.add_argument("--templates-dir", type=Path, help="W0/W1 models used to generate this calibration")
    args = parser.parse_args()
    if (args.output.exists() or args.comparison_output.exists() or args.output == args.comparison_output
            or not args.server_results_dir.is_absolute() or not args.forward_results_dir.is_absolute()):
        parser.error("Use distinct new output files and absolute solver-visible result roots")
    sys.path.insert(0, str(args.repo_root / "scripts/analysis"))
    recipe = json.loads(args.recipe.read_text())
    verify_dispersion_evidence(recipe, args.forward_report)
    forward = json.loads(args.forward_report.read_text())
    templates = args.templates_dir or args.repo_root / "examples/magnetic_textures/qualification/waves"
    for label in ("dispersion_pulse", "dispersion_baseline"):
        expected = hashlib.sha256(render_forward(templates, label, args.forward_results_dir, args.device).encode()).hexdigest()
        ev = (forward.get("evidence") or {}).get(label) or {}
        if ev.get("script_sha256") != expected or (ev.get("activation") or {}).get("source_sha256") != expected:
            raise ValueError(f"{label}: forward report does not match the paired model")
    sections, evidence = {}, {}
    for label in LABELS:
        sections[label], evidence[label] = load_reverse(args, label)
    p, b = (sections[label] for label in LABELS)
    for key in ("times_s", "left_planes_m", "right_planes_m"):
        if not np.array_equal(p[key], b[key]):
            raise ValueError(f"Reverse pulse and baseline differ in {key}")
    if p["geometry"] != b["geometry"] or p["component"] != b["component"] or p["basis"] != b["basis"]:
        raise ValueError("Reverse pulse and baseline geometry or projection differs")

    def signal(section):
        return np.concatenate((section["left_branch_signals"][:, :, 0],
                               section["right_branch_signals"][:, :, 0]), axis=1)
    reverse = reverse_fit(p["times_s"], REVERSE_POSITIONS_S_M, signal(p), signal(b))
    reverse["evidence"] = evidence
    reverse["guide_dind_j_m2"] = template_dind(templates)
    comparison = compare_directional_reports(forward, reverse, recipe)
    comparison["forward_report_sha256"] = hashlib.sha256(args.forward_report.read_bytes()).hexdigest()
    raw = (json.dumps(reverse, indent=2, allow_nan=False) + "\n").encode()
    comparison["reverse_report_sha256"] = hashlib.sha256(raw).hexdigest()
    with args.output.open("xb") as handle:
        handle.write(raw)
    with args.comparison_output.open("x", encoding="utf-8") as handle:
        json.dump(comparison, handle, indent=2, allow_nan=False)
        handle.write("\n")
    print(json.dumps(comparison, indent=2, allow_nan=False))
    return 0 if comparison["bound_supported_for_both_directions"] else 3


if __name__ == "__main__":
    raise SystemExit(main())
