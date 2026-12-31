#!/usr/bin/env python3
"""Read-only local W0/W1/W2/W4 scalar screen. Does not establish spatial modes or causality."""
import argparse
import hashlib
import json
from pathlib import Path

import numpy as np
import zarr

from fullmag.analysis.nonlinear_spectroscopy import BicoherenceConfig, compute_three_magnon_bicoherence
from fullmag.analysis.textures.sources import _unpack_fdm_mask
from verify_magnetic_waveguide_series import fingerprint


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--root", type=Path, required=True)
    parser.add_argument("--output", type=Path, required=True)
    args = parser.parse_args()
    report_path = args.root / "waveguide-series.json"
    report = json.loads(report_path.read_text())
    if report["schema"] != "fullmag.waveguide_series_qualification.v1" or report["status"] != "measurement_gates_passed":
        raise ValueError("A completed waveguide qualification report is required")
    times = layout = None
    traces, drives, hashes = {}, {}, {}
    for case in ("w0", "w1", "w2", "w4"):
        recorded_path = Path(report["sources"][case]["path"])
        index = recorded_path.parts.index(case + ".zarr")
        path = (args.root / Path(*recorded_path.parts[index:])).resolve(strict=True)
        if not path.is_relative_to(args.root.resolve(strict=True)) or path.name != "main.zarr":
            raise ValueError(f"{case}: invalid recorded source path")
        digest = fingerprint(path)
        if digest != report["sources"][case]["local_sha256"]:
            raise ValueError(f"{case}: archive differs from the verified series")
        hashes[case] = digest
        group = zarr.open_group(str(path), mode="r")
        fields = {}
        for _, array in group.arrays(recurse=True):
            if array.path.endswith("/fields/m"):
                if "m" in fields: raise ValueError("Ambiguous magnetization")
                fields["m"] = array
            if array.path.endswith("/fields/H_drive"):
                if "H_drive" in fields: raise ValueError("Ambiguous drive")
                fields["H_drive"] = array
        m = fields["m"]
        meta = dict(m.attrs)
        if (meta.get("quantity") != "m" or meta.get("unit") != "dimensionless"
                or meta.get("component_order") != "xyz" or meta.get("scope") != "full"
                or meta.get("storage_layout") != "soa_component_major"):
            raise ValueError(f"{case}: unsupported magnetization layout")
        native = meta["provenance"]["layout"]
        geometry = {key: native[key] for key in ("grid_cells", "cell_size", "origin_m", "periodic_axes",
                                                  "magnetic_object_id", "active_mask_lsb0")}
        nx, ny, nz = geometry["grid_cells"]
        if (nx, ny, nz) != (200, 40, 1) or geometry["magnetic_object_id"] != "waveguide":
            raise ValueError(f"{case}: unexpected grid or owner")
        if not np.all(_unpack_fdm_mask(geometry["active_mask_lsb0"], nx*ny*nz)):
            raise ValueError(f"{case}: incomplete mask")
        if layout is None: layout = geometry
        if geometry != layout: raise ValueError(f"{case}: grid differs")
        t = np.asarray(meta["time_s"], float)
        if times is None: times = t
        if not np.array_equal(t, times) or len(t) != m.shape[0] or m.shape[1] != 3*nx*ny:
            raise ValueError(f"{case}: clock or size differs")
        # A fixed laboratory cell immediately left of the grid center.
        dx, dy, _ = geometry["cell_size"]
        ox, oy, _ = geometry["origin_m"]
        ix, iy = nx//2 - 1, ny//2
        if not 0 <= ix < nx or not 0 <= iy < ny: raise ValueError("Invalid core cell")
        cell = iy*nx + ix
        traces[case] = np.asarray(m[:, cell], float)  # m_x, SoA
        if not np.all(np.isfinite(traces[case])): raise ValueError("Nonfinite magnetization")
        if case in ("w1", "w4"):
            h = fields["H_drive"]; hm = dict(h.attrs)
            if (hm.get("quantity") != "H_drive" or hm.get("unit") != "A/m"
                    or hm.get("storage_layout") != "aos_interleaved" or hm.get("component_order") != "xyz"
                    or hm.get("provenance", {}).get("layout") != native
                    or not np.array_equal(np.asarray(hm["time_s"]), t) or h.shape != m.shape):
                raise ValueError(f"{case}: drive clock or geometry mismatch")
            # Sample inside the authored left antenna, not the core.
            ax, ay = int(np.floor((-210e-9-ox)/dx)), iy
            drives[case] = np.asarray(h[:, 3*(ay*nx+ax)], float)
    dt = float(np.median(np.diff(times)))
    if not np.all(np.isfinite(times)) or dt <= 0 or np.max(np.abs(np.diff(times)-dt)) > dt*1e-6:
        raise ValueError("Invalid physical clock")
    # Drop the endpoint to avoid counting the 50th cycle twice in the DFT.
    if len(times) != 801: raise ValueError("Unexpected qualification recipe")
    t = times[:-1]
    signals = {"w4_local_mx": traces["w4"][:-1], "w2_local_mx": traces["w2"][:-1],
               "w4_minus_w2": (traces["w4"]-traces["w2"])[:-1],
               "factorial_w4_w2_w1_w0": (traces["w4"]-traces["w2"]-traces["w1"]+traces["w0"])[:-1]}
    results = {}
    for name, signal in signals.items():
        cfg = BicoherenceConfig(segment_samples=128, min_segments=4, surrogate_trials=32, rng_seed=1080)
        # Only W4 has this drive. Other traces do not inherit its drive evidence.
        out = compute_three_magnon_bicoherence(
            t, signal, config=cfg, drive_signal=drives["w4"][:-1] if name == "w4_local_mx" else None)
        results[name] = {"rms_after_mean": float(np.std(signal)), "segment_count": out.segment_count,
            "threshold_95": out.significance_threshold_95, "surrogate_null_95": out.surrogate_null_95,
            "candidate_count": len(out.detected_channels),
            "confirmed_count": sum(c.confirmed_3ms for c in out.detected_channels),
            "channels": [{"f1_hz": c.f_1_hz, "f2_hz": c.f_2_hz, "pump_hz": c.f_pump_hz,
                          "b2": c.b2_peak, "kind": c.channel_kind} for c in out.detected_channels[:5]]}
    drive_fft = np.abs(np.fft.rfft(drives["w4"][:-1] - np.mean(drives["w4"][:-1])))
    drive_freq = np.fft.rfftfreq(len(t), d=dt)
    drive_peak = int(np.argmax(drive_fft[1:]) + 1)
    drive_difference = float(np.max(np.abs(drives["w4"] - drives["w1"])))
    result = {"schema": "fullmag.local_3ms_screen.v1", "series_report_sha256": hashlib.sha256(report_path.read_bytes()).hexdigest(),
              "source_sha256": hashes, "cell_xy_m": [ox+(ix+.5)*dx, oy+(iy+.5)*dy],
              "samples": len(t), "dt_s": dt, "drive_sample": "H_drive_x at left antenna in W4",
              "drive_peak_hz": float(drive_freq[drive_peak]),
              "w4_w1_drive_max_abs_difference_a_per_m": drive_difference,
              "results": results, "limitations": ["Fixed laboratory cell, not a comoving core measurement.",
                "Drive is one sampled channel, not a complete drive or spatial-mode certificate.",
                "No spatial mode shapes or symmetry verification, so no 3MS confirmation.",
                "Differences include intrinsic dynamics and do not establish causal coupling."]}
    with args.output.open("x") as f: json.dump(result, f, indent=2, allow_nan=False); f.write("\n")
    print(json.dumps(results, indent=2))


if __name__ == "__main__":
    main()
