#!/usr/bin/env python3
"""Measure candidate empty-guide phase dispersion from two completed native Zarr runs.

The finite-window two-wave fit is a diagnostic. It does not establish a
flux-normalized scattering calibration or an equilibrium state.
"""
import argparse
import hashlib
import json
import math
from pathlib import Path
import sys

import numpy as np

CUTOFF_HZ = 120e9
POSITIONS_S_M = np.arange(230, 295, 8, dtype=float) * 1e-9
FLOOR = 1e-10  # projected branch amplitude, sqrt(m)


def fit_dispersion(times, positions, pulse, baseline, *, floor=FLOOR, cutoff=CUTOFF_HZ):
    """Fit exp(-ikx) and exp(+ikx) at each positive frequency.

    Positive-frequency FFT phase decreasing along +s corresponds to a +s
    phase wave. Only a dominant forward component qualifies as a candidate.
    Group velocity is estimated only across contiguous accepted bins.
    """
    t, x, a, b = [np.asarray(v, dtype=float) for v in (times, positions, pulse, baseline)]
    if (t.ndim != 1 or x.ndim != 1 or len(t) < 32 or len(x) < 5
            or a.shape != (len(t), len(x)) or b.shape != a.shape
            or not all(np.all(np.isfinite(v)) for v in (t, x, a, b))
            or not math.isfinite(floor) or floor <= 0 or not math.isfinite(cutoff) or cutoff <= 0):
        raise ValueError("Invalid dispersion inputs")
    dt, dx = float(np.median(np.diff(t))), float(np.median(np.diff(x)))
    if (dt <= 0 or dx <= 0 or not np.allclose(np.diff(t), dt, rtol=1e-5, atol=0.0)
            or not np.allclose(np.diff(x), dx, rtol=1e-5, atol=1e-18)):
        raise ValueError("Dispersion requires uniform increasing time and probe spacing")
    if cutoff >= 0.5 / dt:
        raise ValueError("Cutoff exceeds the sampled Nyquist limit")
    freq = np.fft.rfftfreq(len(t), dt)
    use = np.flatnonzero((freq > 0) & (freq <= cutoff))
    observed = 2 * np.fft.rfft(a - b, axis=0)[use] / len(t)
    noise = 2 * np.abs(np.fft.rfft(b, axis=0)[use]) / len(t)
    # Search a bounded spatial Nyquist interval, including modest attenuation.
    span = x - x[0]
    ks = np.linspace(0.6 / span[-1], 0.9 * np.pi / dx, 512)
    alphas = np.array([0., .001, .003, .006, .012, .024]) * 1e9
    k, alpha = np.meshgrid(ks, alphas)
    k, alpha = k.ravel(), alpha.ravel()
    forward = np.exp((-alpha[:, None] - 1j*k[:, None]) * span[None, :])
    backward = np.exp((alpha[:, None] + 1j*k[:, None]) * span[None, :])
    basis = np.stack((forward, backward), axis=-1)
    condition = np.linalg.cond(basis)
    valid = np.isfinite(condition) & (condition < 20)
    if not np.any(valid):
        raise ValueError("Probe array cannot separate forward and backward waves")
    k, alpha, basis, condition = k[valid], alpha[valid], basis[valid], condition[valid]
    inverse = np.linalg.pinv(basis)
    coefficients = np.einsum("cij,fj->fci", inverse, observed)
    fitted = np.einsum("cij,fcj->fci", basis, coefficients)
    error = np.linalg.norm(fitted - observed[:, None, :], axis=2)
    norm = np.linalg.norm(observed, axis=1)
    records = []
    for i, index in enumerate(use):
        choice = int(np.argmin(error[i]))
        amp_f, amp_b = np.abs(coefficients[i, choice])
        residual = float(error[i, choice] / norm[i]) if norm[i] > 0 else None
        reflection = float(amp_b / amp_f) if amp_f > 0 else None
        noise_level = float(np.max(noise[i]))
        reasons = []
        if amp_f <= max(floor, 5 * noise_level):
            reasons.append("below_floor_or_baseline")
        if residual is None or residual > .25:
            reasons.append("poor_two_wave_fit")
        if reflection is None or reflection > .3:
            reasons.append("backward_wave_not_negligible")
        records.append({"frequency_hz": float(freq[index]), "k_rad_m": float(k[choice]),
            "attenuation_per_m": float(alpha[choice]), "forward_amplitude_sqrt_m": float(amp_f),
            "backward_amplitude_sqrt_m": float(amp_b), "baseline_max_sqrt_m": noise_level,
            "relative_fit_residual": residual, "backward_forward_ratio": reflection,
            "condition_number": float(condition[choice]), "candidate": not reasons,
            "rejection_reasons": reasons, "group_velocity_estimate_m_s": None})
    # Never differentiate across rejected bins or a non-monotone fitted branch.
    for i in range(1, len(records) - 1):
        left, mid, right = records[i-1:i+2]
        if all(r["candidate"] for r in (left, mid, right)):
            dk1 = mid["k_rad_m"] - left["k_rad_m"]
            dk2 = right["k_rad_m"] - mid["k_rad_m"]
            if dk1 > 0 and dk2 > 0:
                mid["group_velocity_estimate_m_s"] = float(
                    2 * np.pi * (right["frequency_hz"] - left["frequency_hz"])
                    / (right["k_rad_m"] - left["k_rad_m"]))
    return {"schema": "fullmag.empty_guide_dispersion_probe.v1",
        "frequency_resolution_hz": float(1 / (len(t) * dt)), "sample_interval_s": dt,
        "probe_spacing_m": dx, "time_span_s": float(t[-1] - t[0]),
        "signal_floor_sqrt_m": floor, "cutoff_hz": cutoff,
        "candidate_count": sum(r["candidate"] for r in records), "frequencies": records,
        "limitations": [
            "Candidate k is a finite-window two-wave fit, not a calibrated eigenmode or flux measurement.",
            "The attenuation grid is discrete. Reflections, multiple transverse modes and edge modes can bias the fit.",
            "A velocity estimate requires three adjacent accepted bins with increasing k.",
            "The sinc is truncated at the start and end; inspect the time trace and repeat with a longer window or finer grid.",
            "The baseline must be matched in geometry, clock and physical parameters."]}


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    for name in ("repo-root", "models-dir", "activation-dir", "local-results-dir", "server-results-dir"):
        parser.add_argument("--" + name, type=Path, required=True)
    parser.add_argument("--device", choices=("cpu", "gpu"), required=True)
    parser.add_argument("--output", type=Path, required=True)
    parser.add_argument("--templates-dir", type=Path, help="W0/W1 models used to generate this calibration")
    args = parser.parse_args()
    if args.output.exists() or not args.server_results_dir.is_absolute():
        parser.error("Use a new output file and an absolute solver-visible results root")
    sys.path.insert(0, str(args.repo_root / "scripts/analysis"))
    from prepare_magnetic_waveguide_smoke import read_activation, resolve_run
    from prepare_magnetic_waveguide_dispersion import render, template_dind
    from fullmag.analysis.textures import open_texture_source
    from fullmag.analysis.textures.transport import StraightWaveguide
    from fullmag.analysis.textures.waveguide_sources import read_waveguide_sections
    guide = StraightWaveguide((-400e-9, 0), (1, 0), 800e-9, 160e-9)
    settings = {"left_s_m": POSITIONS_S_M[:4].tolist(), "right_s_m": POSITIONS_S_M[4:].tolist(),
        "transverse_samples": 40, "equilibrium_frame_index": 0, "component": "x",
        "full_grid_is_waveguide": True}
    sections, evidence = {}, {}
    for label in ("dispersion_pulse", "dispersion_baseline"):
        model = args.models_dir / (label + ".py")
        activation = read_activation(args.activation_dir, label)
        content = model.read_bytes()
        templates_dir = args.templates_dir or args.repo_root / "examples/magnetic_textures/qualification/waves"
        if content != render(templates_dir, label, args.server_results_dir, args.device).encode("utf-8"):
            raise ValueError(f"{label}: script differs from the authored dispersion model")
        digest = hashlib.sha256(content).hexdigest()
        if digest != activation["source_sha256"]:
            raise ValueError(f"{label}: script does not match terminal activation")
        store = resolve_run(args.local_results_dir / (label + ".zarr"), activation)
        manifests = list((store / "stages").glob("stage_*_propagate/manifest.json"))
        if len(manifests) != 1:
            raise ValueError(f"{label}: expected exactly one propagation stage")
        stage = json.loads(manifests[0].read_text())
        prov = stage.get("provenance") or {}
        allowed = {"gpu": {"cuda_fdm", "fdm_cuda"},
                   "cpu": {"fdm_cpu", "fdm_cpu_reference", "fdm_cpu_native_hpc"}}[args.device]
        if (prov.get("problem_name") != "magnetic_textures_waveguide_smoke_" + label
                or prov.get("execution_engine") not in allowed or prov.get("lossy_fallback_used") is True):
            raise ValueError(f"{label}: execution provenance differs from requested model/device")
        storage = json.loads((store.parent / "output-storage.json").read_text())
        expected = args.server_results_dir / (label + ".zarr") / store.parent.parent.name / store.parent.name
        if Path(storage["resolved"]["output_dir"]) != expected:
            raise ValueError(f"{label}: result root mapping differs")
        recorded = prov.get("script_sha256") or prov.get("source_script_sha256") or prov.get("source_hash")
        if recorded is not None and recorded != digest:
            raise ValueError(f"{label}: stage script hash differs")
        stream = open_texture_source(store, stage_id="propagate", object_id="waveguide", plane="xy")
        sections[label] = read_waveguide_sections(stream.source, stream.support, guide, settings)
        evidence[label] = {"activation": activation, "script_sha256": digest,
            "source_id": stream.source.source_id, "source_content_hash": stream.source.content_hash,
            "stage_manifest_sha256": hashlib.sha256(manifests[0].read_bytes()).hexdigest(),
            "execution_engine": prov["execution_engine"]}
    p, b = sections["dispersion_pulse"], sections["dispersion_baseline"]
    for key in ("times_s", "left_planes_m", "right_planes_m"):
        if not np.array_equal(p[key], b[key]):
            raise ValueError(f"Pulse and baseline differ in {key}")
    if p["geometry"] != b["geometry"] or p["component"] != b["component"] or p["basis"] != b["basis"]:
        raise ValueError("Pulse and baseline geometry or projection differs")
    def signal(section):
        return np.concatenate((section["left_branch_signals"][:, :, 0],
                               section["right_branch_signals"][:, :, 0]), axis=1)
    result = fit_dispersion(p["times_s"], POSITIONS_S_M, signal(p), signal(b))
    result["evidence"] = evidence
    result["guide_dind_j_m2"] = template_dind(templates_dir)
    with args.output.open("x", encoding="utf-8") as handle:
        json.dump(result, handle, indent=2, allow_nan=False)
        handle.write("\n")
    print(f"{result['candidate_count']} candidate bins; {args.output}")


if __name__ == "__main__":
    main()
