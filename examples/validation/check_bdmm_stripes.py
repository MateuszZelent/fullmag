"""Independently check the planar cycloid in bdmm_stripes.py.

At ky=0 the in-plane and transverse stiffness blocks decouple. Use an
explicit plane-wave transform and eliminate one tangent coordinate. Only
data loading uses Fullmag. This reference is specific to the example film.
"""

import argparse
import json
import math
from pathlib import Path

import numpy as np

from fullmag.analysis.bdmm import load_bdmm_spectrum, load_mode_envelope
from check_fdm_bloch_slab_eigen import check_cli_run_receipt


def check_stripes(path: Path) -> dict[str, float]:
    data = load_bdmm_spectrum(path)
    n, period, dz = 41, 116e-9, 8e-9
    dx = period / n
    if (data.grid_cells != (n, 1, 1) or data.cell_size_m is None
            or not np.allclose(data.cell_size_m, [dx, dx, dz], atol=0, rtol=1e-10)
            or not math.isclose(data.period_m, period) or data.equilibrium is None
            or len(data.samples) != 41):
        raise ValueError("unexpected stripe lattice or path")
    ms, a, ku, dmi = 800e3, 10e-12, 650e3, -1.82387e-3
    mu0 = math.pi * 4e-7
    gamma = 2.211e5 / mu0
    m = np.asarray(data.equilibrium.magnetization_xyz)
    if (m.shape != (n, 3) or np.max(np.abs(m[:, 1])) > 1e-10
            or not np.allclose(np.linalg.norm(m, axis=1), 1.0, atol=1e-10, rtol=0)):
        raise ValueError("expected a planar unit-length texture")
    x, z = m[:, 0], m[:, 2]
    orders = np.arange(-(n // 2), n // 2 + 1)
    transform = np.exp(-2j * np.pi * np.outer(np.arange(n), orders) / n) / np.sqrt(n)

    def field_blocks(q):
        # The exchange and DMI symbols follow the finite differences of
        # nearest neighbours. The single-layer film has no xz dipolar term.
        k = q + 2.0 * np.pi * orders / period
        u = dz * np.abs(k)
        f = np.divide(-np.expm1(-u), u, out=np.ones(n), where=(u > 0))
        exchange = -8.0 * a / (ms * dx**2) * np.sin(k * dx / 2.0)**2
        cross = -2j * dmi / (ms * dx) * np.sin(k * dx)
        return tuple((transform * vals) @ transform.conj().T for vals in (
            exchange - mu0 * ms * (1.0 - f), exchange,
            exchange - mu0 * ms * f + 2.0 * ku / ms, cross,
        ))

    xx, _, zz, xz = field_blocks(0.0)
    hx = (xx @ x + xz @ z).real
    hz = (zz @ z + xz.conj().T @ x).real
    longitudinal = x * hx + z * hz
    energy = -ms / 2.0 * np.mean(longitudinal)
    torque = np.max(np.abs(z * hx - x * hz)) / mu0
    if (not abs(energy + 286260) < 30 or not torque <= 1.01e-3
            or not math.isclose(energy, data.equilibrium.energy_j / (period * dx * dz), rel_tol=1e-9)):
        raise ValueError("wrong stripe state, energy or torque")
    xdiag, zdiag, field = map(np.diag, (x, z, longitudinal))
    relative, absolute, dynamic, leakage, weights = [], [], [], [], []
    expected_path = np.linspace(-np.pi / period, np.pi / period, 41)
    for expected_q, sample in zip(expected_path, data.samples):
        q, qy, qz = sample.k_rad_per_m
        if not math.isclose(q, expected_q, abs_tol=1e-6) or qy or qz or len(sample.modes) != 8:
            raise ValueError("wrong Bloch wavevector or band count")
        xx, yy, zz, xz = field_blocks(q)
        # Tangents are (mz, 0, -mx) and (0, 1, 0). Both stiffnesses use tesla.
        kt = (field - zdiag @ xx @ zdiag - xdiag @ zz @ xdiag
              + zdiag @ xz @ xdiag + xdiag @ xz.conj().T @ zdiag)
        ky = field - yy
        squared = np.linalg.eigvals(ky @ kt)
        if np.max(np.abs(squared.imag)) > 1e-9 or np.min(squared.real) <= 0:
            raise ValueError("reference stripe state is not stable")
        predicted = gamma * np.sqrt(np.sort(squared.real)[:8]) / (2 * np.pi)
        for expected, mode in zip(predicted, sorted(sample.modes, key=lambda mode: mode.frequency_hz)):
            relative.append(abs(mode.frequency_hz / expected - 1.0))
            absolute.append(abs(expected - mode.frequency_hz))
            e = load_mode_envelope(
                data, sample_index=sample.sample_index, raw_mode_index=mode.raw_mode_index,
            )[0]
            theta, y = z * e[:, 0] - x * e[:, 2], e[:, 1]
            omega = 2 * np.pi * mode.frequency_hz
            residual = np.r_[-gamma * (ky @ y) - 1j * omega * theta,
                              gamma * (kt @ theta) - 1j * omega * y]
            dynamic.append(np.linalg.norm(residual) / omega)
            leakage.append(np.max(np.abs(x * e[:, 0] + z * e[:, 2])))
            powers = np.abs(transform.conj().T @ e)**2
            if (not math.isclose(float(powers.sum()), 1.0, rel_tol=1e-10)
                    or sorted(h.order for h in mode.harmonics) != list(orders)):
                raise ValueError("missing harmonics or unnormalized mode")
            for h in mode.harmonics:
                power = powers[h.order + n // 2]
                weights.append(np.max(np.abs(power - np.array([h.coherent_xyz, h.incoherent_xyz]))))

    if not (np.max(relative) < 1e-8 and np.max(dynamic) < 1e-8
            and np.max(leakage) < 1e-10 and np.max(weights) < 1e-10):
        raise ValueError("stripe frequency, complex envelope or harmonic disagrees with planar reference")
    return {
        "frequencies": len(relative), "harmonic_vectors": len(weights),
        "energy_density_j_per_m3": float(energy), "torque_a_per_m": float(torque),
        "max_relative_error": float(max(relative)), "max_error_hz": float(max(absolute)),
        "max_residual_per_omega": float(max(dynamic)), "max_normal_component": float(max(leakage)),
        "max_weight_error": float(max(weights)),
    }


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("spectrum", type=Path)
    parser.add_argument("--run-receipt", type=Path)
    args = parser.parse_args()
    if args.run_receipt:
        check_cli_run_receipt(args.run_receipt)
    print(json.dumps(check_stripes(args.spectrum), indent=2))
