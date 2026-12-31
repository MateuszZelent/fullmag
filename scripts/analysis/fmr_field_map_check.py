#!/usr/bin/env python3
"""Check the two-row no-demag FEM smoke map against uniform Gilbert response.

Only for examples/validation/fem_fmr_sweep_smoke.py. Assumes exp(+i omega t),
a transverse 1 A/m drive, and a uniform equilibrium along the applied field.
The mesh, continuation pins and solver convergence have separate checks.
"""
from __future__ import annotations

import argparse
import cmath
import hashlib
import json
import math
from pathlib import Path
import struct

MU0 = 4e-7 * math.pi
GAMMA0 = 2.211e5
MS = 800e3
ALPHA = 0.02
FREQUENCIES = [1e9 + j * 10e6 for j in range(301)]
FIELDS = [0.050, 0.080]
ROWS = 2
WIDTH = len(FREQUENCIES)


def require(condition, reason):
    if not condition:
        raise ValueError(reason)


def reference(bx, hz):
    """Transverse susceptibility and mean power density in W/m^3."""
    omega = math.tau * hz
    d = GAMMA0 * math.hypot(bx, 0.010) / MU0 + 1j * ALPHA * omega
    chi = MS * GAMMA0 * d / (d * d - omega * omega)
    return chi, -0.5 * MU0 * omega * chi.imag


def impulse_spectrum(bx, dt):
    """Integrate the transverse unit impulse in time with a fixed RK4 step."""
    import numpy as np

    duration = 100e-9
    n = round(duration / dt)
    require(n > 800 and math.isclose(n * dt, duration, rel_tol=1e-12), "Invalid FFT grid")
    field = math.hypot(bx, 0.010) / MU0
    impulse = GAMMA0 * (ALPHA - 1j) / (1 + ALPHA**2)
    z = -field * impulse * dt
    # For dw/dt = lambda*w the RK4 update is a scalar multiplication.
    states = np.full(n + 1, 1 + z + z**2 / 2 + z**3 / 6 + z**4 / 24, dtype=complex)
    states[0] = impulse
    response = np.multiply.accumulate(states).real * MS
    # Half-weight both endpoints. At each DFT bin the final phasor equals 1.
    response[0] = (response[0] + response[-1]) / 2
    bins = np.fft.rfft(response[:-1]) * dt
    return [complex(bins[round(f * duration)]) for f in FREQUENCIES]


def width_hz(power):
    """Piecewise-linear half-maximum crossings bracketing the sampled peak."""
    peak = max(range(len(power)), key=power.__getitem__)
    half = power[peak] / 2

    def crossing(side):
        for i in range(peak, 0 if side < 0 else len(power) - 1, side):
            k = i + side
            if power[k] <= half < power[i]:
                weight = (half - power[i]) / (power[k] - power[i])
                return FREQUENCIES[i] + weight * (FREQUENCIES[k] - FREQUENCIES[i])
        raise ValueError("Half-maximum crossing outside the sampled grid")

    return crossing(+1) - crossing(-1)


def measure(bx, chi, power):
    require(len(chi) == WIDTH and len(power) == WIDTH, "Expected exactly 301 samples")
    expected_chi, expected_power = zip(*(reference(bx, f) for f in FREQUENCIES))
    i = max(range(WIDTH), key=power.__getitem__)
    j = max(range(WIDTH), key=expected_power.__getitem__)
    # Compare against a whole-row scale, so near-zero power is well conditioned.
    chi_error = max(abs(a - b) for a, b in zip(chi, expected_chi)) / max(map(abs, expected_chi))
    power_error = max(abs(a - b) for a, b in zip(power, expected_power)) / expected_power[j]
    width = width_hz(power)
    expected_width = width_hz(expected_power)
    result = {
        "bx_mT": bx * 1e3, "peak_hz": FREQUENCIES[i], "reference_peak_hz": FREQUENCIES[j],
        "power_W_per_m3": power[i], "reference_power_W_per_m3": expected_power[j],
        "phase_rad": cmath.phase(chi[i]), "reference_phase_rad": cmath.phase(expected_chi[i]),
        "fwhm_hz": width, "reference_fwhm_hz": expected_width,
        "max_chi_error_over_peak": chi_error, "max_power_error_over_peak": power_error,
    }
    require(abs(i - j) <= 1 and abs(width - expected_width) <= 1e7
            and chi_error < 0.005 and power_error < 0.005, f"Macrospin mismatch: {result}")
    return result


def verify(path):
    import zarr

    store = zarr.open_group(path, mode="r")
    require(store.attrs["schema"] == "fullmag.fmr.map.v1", "Unexpected map schema")
    require(list(store["frequency"][:]) == FREQUENCIES, "Wrong frequency grid")
    require(store["field"].attrs["units"] == "A/m" and store["frequency"].attrs["units"] == "Hz",
            "Wrong axis units")
    require(store["absorbed_power_density"].attrs["units"] == "W/m^3", "Wrong power units")
    require(store["mask"].shape == (ROWS, WIDTH), "Expected two visits of 301 samples")
    require((store["mask"][:] == 1).all(), "Nonconverged or missing points")
    fields = store["field"][:]
    require(len(fields) == ROWS, "Wrong field axis length")
    seen_states = set()
    rows = []
    for row, bx in enumerate(FIELDS):
        require(math.isclose(fields[row] * MU0, bx, rel_tol=1e-8), "Wrong visit order or field")
        receipt = json.loads((path / "manifest" / f"{row}.json").read_bytes())
        require(receipt["visit"] == row and receipt["complete"] and
                receipt["field_a_per_m"] == fields[row], "Missing or inconsistent row")
        require([(b["first"], b["count"]) for b in receipt["bands"]] == [(0, 151), (151, 150)],
                "Expected complementary 151/150-point bands")
        samples = []
        for b in receipt["bands"]:
            raw = (path / "provenance" / f"{row}-{b['first']}.json").read_bytes()
            require(hashlib.sha256(raw).hexdigest() == b["sha256"], "Corrupt band")
            band = json.loads(raw)
            require(band["case_index"] == row and band["run_id"] == b["run_id"] and
                    band["handoff_sha256"].removeprefix("sha256:") == receipt["handoff_sha256"] and
                    band["equilibrium_sha256"] == receipt["equilibrium_sha256"], "Mixed equilibria")
            require(len(band["points"]) == b["count"], "Incorrect band length")
            samples.extend(band["points"])
            for j, point in enumerate(band["points"], b["first"]):
                require(point["frequency_index"] == j and point["frequency_hz"] == FREQUENCIES[j]
                        and point["physical_power_density"] and point["converged"], "Unverified sample")
        seen_states.add(receipt["equilibrium_sha256"])
        data = {}
        for key in ("absorbed_power_density", "susceptibility_re", "susceptibility_im",
                    "relative_residual_l2_norm", "solver_relative_tolerance", "mask"):
            raw = (path / key / "c" / str(row) / "0").read_bytes()
            require(hashlib.sha256(raw).hexdigest() == receipt["chunk_sha256"][key], "Corrupt " + key)
            values = store[key][row, :].tolist()
            require(len(values) == WIDTH and all(map(math.isfinite, values)), "Invalid " + key)
            require(raw == (bytes(values) if key == "mask" else struct.pack("<301d", *values)),
                    "Zarr chunk differs from committed " + key)
            if key != "mask":
                require(values == [p[key] for p in samples], "Band and Zarr values disagree for " + key)
            data[key] = values
        require(all(0 <= residual <= tolerance and tolerance > 0 for residual, tolerance in
                    zip(data["relative_residual_l2_norm"], data["solver_relative_tolerance"])),
                "Excessive residual")
        chi = list(map(complex, data["susceptibility_re"], data["susceptibility_im"]))
        measured = measure(bx, chi, data["absorbed_power_density"])
        impulse = impulse_spectrum(bx, 1e-12)
        time_error = max(abs(a - b) for a, b in zip(chi, impulse)) / max(map(abs, impulse))
        require(time_error < 0.005, f"Time-domain susceptibility mismatch: {time_error}")
        measured["max_chi_error_over_time_domain_peak"] = time_error
        measured["max_relative_residual"] = max(data["relative_residual_l2_norm"])
        rows.append(measured)
    require(len(seen_states) == ROWS, "Changing field direction must change equilibrium")
    return rows


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("map", type=Path)
    print(json.dumps(verify(parser.parse_args().map), indent=2, allow_nan=False))
