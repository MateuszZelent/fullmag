"""Locate the axial CPP fold independently of a sampled HBM branch.

Use the saved P1 mesh and full-node seeds. The unknowns are the individual
m_z values and azimuths, frequency, signed current and a null vector. There
is no assumption of uniform motion and no fit to the measured multipliers.
"""

import argparse
import json
import math
from pathlib import Path
from typing import NamedTuple

import numpy as np
from scipy.linalg import expm
from scipy.optimize import root

if __package__:
    from . import check_fem_autonomous_2c as llgs
    from .check_fem_autonomous_2c_floquet import check_2c_floquet
else:
    import check_fem_autonomous_2c as llgs
    from check_fem_autonomous_2c_floquet import check_2c_floquet

require = llgs.require
W0 = llgs.FREQ_SCALE
J0 = 1.0e10  # A/m^2


class RotatingCell:
    """Full rotating-frame equations in regular coordinates away from the poles."""

    def __init__(self, exchange, hk, volume):
        self.n = len(hk)
        self.dim = 2 * self.n + 1
        self.exchange = np.asarray(exchange)
        self.hk = np.asarray(hk)
        self.volume = np.asarray(volume)
        require(
            self.exchange.shape == (self.n, self.n)
            and self.volume.shape == (self.n,)
            and np.all(self.volume > 0),
            "expected the active P1 exchange matrix and positive nodal volumes",
        )

    def spins(self, y):
        u, angle = y[..., : self.n], y[..., self.n : -1]
        radius = np.sqrt(1 - u**2)
        return np.stack((radius * np.cos(angle), radius * np.sin(angle), u), axis=-1)

    def evaluate(self, y, j):
        m = self.spins(y)
        # Write K m as a pairwise difference, using the checked constant
        # null mode of the P1 exchange operator. Keep all nonuniform columns.
        delta = m[..., None, :, :] - m[..., :, None, :]
        h = np.einsum("ab,...abc->...ac", self.exchange, delta)
        h[..., 2] += llgs.BIAS + self.hk * m[..., 2]
        velocity, torque = llgs.gilbert(m, h, j * J0, False)
        return m, h, velocity, torque

    def residual(self, y, j):
        m, _, v, _ = self.evaluate(y, j)
        azimuth = (m[..., 0] * v[..., 1] - m[..., 1] * v[..., 0]) / (1 - m[..., 2] ** 2)
        return np.concatenate(
            (v[..., 2] / W0, azimuth / W0 - y[..., -1:], y[..., self.n : self.n + 1]), axis=-1
        )

    def jacobian(self, y, j):
        # The analytic extension above uses no conjugation or absolute values.
        step = 1e-22
        return self.residual(y + (1j * step) * np.eye(self.dim), j).imag.T / step

    def unpack(self, z):
        return z[: self.dim], z[self.dim], z[self.dim + 1 :]

    def equations(self, z):
        y, j, v = self.unpack(z)
        return np.r_[self.residual(y, j), self.jacobian(y, j) @ v, np.mean(v[: self.n]) - 1]

    def derivative(self, z):
        y, j, v = self.unpack(z)
        k = self.dim
        d = self.jacobian(y, j)
        result = np.zeros((2 * k + 1, 2 * k + 1))
        result[:k, :k] = result[k:-1, k + 1 :] = d
        # Hessian symmetry reduces the mixed block to one directional
        # difference. The Slonczewski drive is affine in the signed current.
        h = 1e-4 / np.linalg.norm(v, np.inf)
        result[k:-1, :k] = (self.jacobian(y + h * v, j) - self.jacobian(y - h * v, j)) / (2 * h)
        result[:k, k] = self.residual(y, 1.0) - self.residual(y, 0.0)
        result[k:-1, k] = (self.jacobian(y, 1.0) - self.jacobian(y, 0.0)) @ v
        result[-1, k + 1 : k + 1 + self.n] = 1 / self.n
        return result

    def correct(self, first, second):
        a, ja = first
        b, jb = second
        scale = np.mean((b - a)[: self.n])
        require(abs(scale) > 1e-10, "indistinguishable CPP seed pair")
        seed = np.r_[0.5 * (a + b), 0.5 * (ja + jb), (b - a) / scale]
        found = root(self.equations, seed, jac=self.derivative, options={"xtol": 5e-12})
        defect = float(max(abs(self.equations(found.x))))
        require(found.success and defect < 2e-10, f"CPP fold corrector failed ({defect:g})")
        return found.x, {"evaluations": int(found.nfev), "residual": defect}

    def certify(self, z):
        y, j, v = self.unpack(z)
        n = self.n
        require(np.all(np.abs(y[:n]) < 1) and y[-1] > 0 and j < 0, "invalid signed CPP fold")
        d = self.jacobian(y, j)
        left, singular, _ = np.linalg.svd(d)
        require(
            max(abs(self.equations(z))) < 2e-10 and singular[-1] < 1e-10 and singular[-2] > 0.01,
            "fold must have exactly one simple kernel in the phase section",
        )
        w = left[:, -1]
        a = w @ (self.residual(y, 1) - self.residual(y, 0))

        def second(step):
            change = self.jacobian(y + step * v, j) - self.jacobian(y - step * v, j)
            return w @ change @ v / (2 * step)

        coarse, middle, fine = [second(h) for h in (2e-3, 1e-3, 5e-4)]
        b = (4 * fine - middle) / 3
        require(
            abs(a) > 1e-5 and abs(b) > 1e-5 and abs(b - (4 * middle - coarse) / 3) < 1e-7,
            "degenerate or unresolved fold curvature",
        )
        curvature = -J0 * b / a
        require(curvature > 0, "the current extremum is not a minimum")

        # Return map of the 2N physical variables, before imposing a phase
        # constraint. A single rank-one N at multiplier one satisfies N^2=0
        # on the span of the phase tangent and the generalized eigenvector.
        period = math.tau / y[-1]
        monodromy = expm(d[:-1, :-1] * period)
        delta = monodromy - np.eye(2 * n)
        phase = np.r_[np.zeros(n), np.ones(n)]
        shear = period * v[-1]
        phase_error = np.linalg.norm(delta @ phase)
        jordan_error = np.linalg.norm(delta @ v[:-1] - shear * phase)
        sm = np.linalg.svd(delta, compute_uv=False)
        require(
            phase_error < 1e-9
            and jordan_error < 1e-8
            and abs(shear) > 0.01
            and sm[-1] < 1e-9
            and sm[-2] > 0.01,
            "expected one phase eigenvector and an independent generalized direction",
        )
        # Quotient by a common azimuthal shift. Delete the corresponding
        # coordinate after subtracting the first spin's phase.
        quotient = monodromy - np.outer(phase, monodromy[n])
        section = np.delete(np.delete(quotient, n, axis=0), n, axis=1)
        spectrum = np.linalg.eigvals(section)
        nearest = np.argmin(abs(spectrum - 1))
        others = np.delete(spectrum, nearest)
        require(
            abs(spectrum[nearest] - 1) < 1e-8 and len(others) == 2 * n - 2 and max(abs(others)) < 1,
            "missing unit transverse multiplier or an unresolved nonuniform mode",
        )
        checks = self.check_cartesian(y, j)
        # This scalar relation is a test of the completed full-node solve.
        u = 0.5 * (5 / 3 - llgs.BIAS / self.hk[0])
        predicted = llgs.current_cpp(u)
        require(
            max(abs(y[:n] - u)) < 1e-8
            and abs(j * J0 / predicted - 1) < 1e-10
            and abs(y[-1] * W0 / (llgs.GAMMA * (llgs.BIAS + self.hk[0] * u)) - 1) < 1e-10,
            "full-node fold differs from the axial comparison",
        )
        return {
            "current_a_per_m2": float(j * J0),
            "frequency_hz": float(y[-1] * W0 / math.tau),
            "mean_mz": float(np.mean(y[:n])),
            "singular_values": singular[-2:].tolist(),
            "curvature_a_per_m2": float(curvature),
            "phase_shear": float(shear),
            "phase_error": float(phase_error),
            "jordan_error": float(jordan_error),
            "return_map_minus_identity_singular_values": sm[-2:].tolist(),
            "other_modes": len(others),
            "other_spectral_radius": float(max(abs(others))),
            **checks,
        }

    def check_cartesian(self, y, j):
        rotated = np.tile(y, (97, 1))
        rotated[:, self.n : -1] += (math.tau / 97) * (np.arange(97)[:, None] + 0.37)
        m, h, v, tau = self.evaluate(rotated, j)
        expected = (W0 * y[-1]) * np.cross([0, 0, 1], m)
        loss = (
            -llgs.MU0
            * llgs.MS
            * llgs.GAMMA
            * llgs.ALPHA
            / (1 + llgs.ALPHA**2)
            * (np.sum(np.cross(m, h) ** 2, axis=-1) @ self.volume)
        )
        gain = -llgs.MU0 * llgs.MS * (np.sum(h * tau, axis=-1) @ self.volume)
        require(np.all(loss < 0) and np.all(gain > 0), "wrong CPP work signs")
        metrics = {
            "unit_error": float(np.max(abs(np.linalg.norm(m, axis=-1) - 1))),
            "tangency_error": float(
                np.max(abs(np.sum(m * tau, axis=-1)) / np.linalg.norm(tau, axis=-1))
            ),
            "llgs_error": float(
                np.max(np.linalg.norm(v - expected, axis=-1) / np.linalg.norm(expected, axis=-1))
            ),
            "power_error": float(np.max(abs(gain + loss) / np.maximum(gain, -loss))),
        }
        require(max(metrics.values()) < 1e-9, "independent Cartesian CPP certificate failed")
        return metrics


def check_phase_sections(samples, volume):
    """Check the previous-point gauge in the axial +z Lambert chart."""
    samples = np.asarray(samples)
    normal = 1.0 + samples[..., 2]
    require(np.min(normal) > 1e-10, "the CPP phase chart meets the antipode")
    q = (samples[..., 0] + 1j * samples[..., 1]) * np.sqrt(2.0 / normal)
    phases = q.shape[1]
    fourier = np.fft.fft(q, axis=1) / phases
    h = np.fft.fftfreq(phases, d=1.0 / phases)[None, :, None]
    weights = np.asarray(volume)[None, None, :] / np.sum(volume)
    require(np.all(weights > 0) and q.shape[-1] == len(volume), "invalid CPP phase weights")
    previous, current = fourier[:-1], fourier[1:]
    tangent = 1j * h * previous
    norm = np.sum(weights * abs(tangent) ** 2, axis=(1, 2))
    alignment = np.real(np.sum(weights * h**2 * np.conj(previous) * current, axis=(1, 2)))
    require(np.all(norm > 0) and np.all(alignment > 0), "ambiguous CPP phase orientation")
    residual = np.real(np.sum(weights * np.conj(tangent) * (current - previous), axis=(1, 2)))
    error = float(np.max(abs(residual) / norm))
    require(error < 1e-8, "CPP phase section drifts along the accepted branch")
    return error


class AxialSamples(NamedTuple):
    cell: RotatingCell
    states: list
    bracket: dict
    hill: dict
    phase_error: float


def axial_samples(folder, *, expected_device="cpu"):
    """Return validated nodal seeds shared by the fold and conditioning probes."""
    source = llgs.check_autonomous_2c(folder, expected_device=expected_device)
    require(source["stage"] == "cpp_branch", "expected the axial CPP branch")
    hill = check_2c_floquet(folder, check_source=False, expected_device=expected_device)
    require(len(hill["crossings"]) == 1, "expected exactly one transverse crossing")
    lo, hi = hill["crossings"][0]
    bracket = source["minimum"]["bracket"]
    left, turn, right = bracket["point_indices"]
    require(
        (lo, hi) == (left, turn) and 0 < lo < hi < right < source["point_count"],
        "the CPP transverse crossing must precede the sampled minimum",
    )
    (store,) = folder.glob("stages/*/nonlinear_auto_oscillator.zarr")
    info = json.loads((store / "auto_oscillator_manifest.json").read_bytes())["provenance"]
    plan = json.loads((store / "resolved_fem_orbit_plan.json").read_bytes())
    mask, volume, exchange, hk, sot, gradient, _, hx = llgs.check_plan(plan, info)
    require(
        not (sot or gradient or hx) and np.allclose(hk, 4e4, rtol=1e-13, atol=0),
        "rotating-frame fold requires the specified axial CPP model",
    )
    cell = RotatingCell(exchange, hk, volume)
    records = [json.loads(row) for row in (store / "points.jsonl").read_bytes().splitlines()]

    samples = [llgs.read_frames(store, info, i, record, mask) for i, record in enumerate(records)]
    phase_error = check_phase_sections(samples, volume)

    def read(index):
        record = records[index]
        frame = samples[index][0]
        phi = np.arctan2(frame[:, 1], frame[:, 0])
        relative = np.angle(np.exp(1j * (phi - phi[0])))
        y = np.r_[frame[:, 2], relative, record["angular_frequency_rad_s"] / W0]
        j = record["current_density_a_per_m2"] / J0
        require(max(abs(cell.residual(y, j))) < 1e-8, "branch seed is not a rotation")
        return y, j

    states = [read(i) for i in range(len(records))]
    return AxialSamples(cell, states, bracket, hill, phase_error)


def solve_fold(folder, *, expected_device="cpu"):
    """Read only validated source data. Keep the two sampled observations separate."""
    cell, states, bracket, hill, phase_error = axial_samples(folder, expected_device=expected_device)
    lo, hi = hill["crossings"][0]
    _, turn, right = bracket["point_indices"]
    solutions, trials = [], []
    for i, k in ((lo, hi), (lo - 1, right), (turn, right)):
        value, report = cell.correct(states[i], states[k])
        solutions.append(value)
        trials.append({"seeds": [i, k], **report})
    spread = float(np.max(np.ptp(solutions, axis=0)))
    require(spread < 1e-8, "independent CPP fold corrections disagree")
    corrected = cell.certify(solutions[0])
    offset = states[turn][1] * J0 - corrected["current_a_per_m2"]
    require(offset > 0, "the corrected minimum must be below the sampled one")
    radii = [hill["points"][i]["transverse_radius"] for i in (lo, hi)]
    require(radii[0] < 1 < radii[1], "the measured transverse growth sign must change")
    return {
        "sampled_current_turn": bracket,
        "transverse_crossing": {"indices": [lo, hi], "spectral_radii": radii},
        "independent_fold": corrected,
        "sample_minus_fold_a_per_m2": offset,
        "normalized_solution_spread": spread,
        "maximum_phase_section_error": phase_error,
        "unknown_count": 2 * cell.dim + 1,
        "trials": trials,
    }


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("folder", type=Path)
    parser.add_argument("--expected-device", choices=("cpu", "gpu"), default="cpu")
    args = parser.parse_args()
    print(
        json.dumps(
            solve_fold(args.folder, expected_device=args.expected_device), indent=2, allow_nan=False
        )
    )
