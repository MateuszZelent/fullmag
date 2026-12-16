"""Check every folded band of bdmm_uniform.py against an analytic reference."""

import argparse
import json
import math
from pathlib import Path

import numpy as np

from fullmag.analysis.bdmm import load_bdmm_spectrum, load_mode_envelope, project_mode_envelope
from check_fdm_bloch_slab_eigen import check_cli_run_receipt, expected_omega


def check_uniform(path: Path) -> dict[str, float]:
    data = load_bdmm_spectrum(path)
    if data.grid_cells != (9, 1, 1) or not math.isclose(data.period_m, 54e-9):
        raise ValueError("unexpected BDMM lattice")
    if len(data.samples) != 9 or data.equilibrium is None or data.equilibrium.torque_max_a_per_m > 1e-3:
        raise ValueError("expected nine signed wavevectors and a stationary equilibrium")
    g = math.tau / data.period_m
    largest_error = 0.0
    largest_weight_error = 0.0
    for i, sample in enumerate(data.samples):
        q, qy, qz = sample.k_rad_per_m
        if qy or qz or not math.isclose(q, (i - 4) * 0.1 * g, abs_tol=1e-6):
            raise ValueError("wrong signed path")
        expected = sorted(expected_omega(q + n * g) for n in range(-2, 3))
        measured = sorted(math.tau * mode.frequency_hz for mode in sample.modes)
        if len(measured) != len(expected):
            raise ValueError("missing folded modes")
        for actual, ref in zip(measured, expected):
            largest_error = max(largest_error, abs(actual / ref - 1.0))
        for mode in sample.modes:
            key = dict(sample_index=sample.sample_index, raw_mode_index=mode.raw_mode_index)
            envelope = load_mode_envelope(data, **key)
            if not np.isclose(np.linalg.norm(envelope), 1.0, rtol=1e-10, atol=1e-12):
                raise ValueError("envelope normalization failed")
            expected_by_order = {h.order: h for h in project_mode_envelope(data, **key)}
            if len(mode.harmonics) != len(expected_by_order):
                raise ValueError("missing spatial harmonics")
            for h in mode.harmonics:
                projected = expected_by_order[h.order]
                error = np.max(np.abs(np.subtract(
                    (projected.coherent_xyz, projected.incoherent_xyz),
                    (h.coherent_xyz, h.incoherent_xyz),
                )))
                largest_weight_error = max(largest_weight_error, float(error))
                if sum(h.incoherent_xyz) > 1e-7:
                    # At Gamma both members of a degenerate pair may mix.
                    ref = expected_omega(h.k_rad_per_m[0])
                    largest_error = max(largest_error, abs(math.tau * mode.frequency_hz / ref - 1.0))
    if largest_error > 1e-8 or largest_weight_error > 1e-10:
        raise ValueError(f"BDMM frequency/weight errors {largest_error}, {largest_weight_error}")
    return {"largest_relative_frequency_error": largest_error, "largest_weight_error": largest_weight_error}


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("spectrum", type=Path)
    parser.add_argument("--run-receipt", type=Path)
    args = parser.parse_args()
    if args.run_receipt:
        check_cli_run_receipt(args.run_receipt)
    print(json.dumps(check_uniform(args.spectrum), indent=2))
