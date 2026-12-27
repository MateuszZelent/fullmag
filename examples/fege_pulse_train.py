"""Evaluate the reduced FeGe model at 234 mT against Song et al., Fig. 2.

This is a zero-temperature collective coordinate calculation, separate from
the 3D GPU simulations. Coordinates are in nm, time in ns, energy in zJ and
force in pN. The supplied 10 micrometre periodic energy profiles use 2 nm bins.
"""

from __future__ import annotations

import argparse
import hashlib
import json
from pathlib import Path

import numpy as np


def speed(positions):
    """Fit displacement against cumulative pulse time (5 ns per pulse)."""
    x = np.asarray(positions, dtype=float)
    if x.ndim == 0 or x.shape[-1] < 2 or not np.isfinite(x).all():
        raise ValueError("Expected at least two finite positions")
    t = np.arange(x.shape[-1]) * 5.
    t -= t.mean()
    return (x - x.mean(axis=-1, keepdims=True)) @ t / (t @ t)


def simulate(energy, currents, params, step_ns):
    """Map each minimum to its next resting site, then follow 16 pulses."""
    from scipy.interpolate import CubicSpline

    if step_ns not in (0.25, 0.5):
        raise ValueError("Choose a free-motion step of 0.25 or 0.5 ns")
    eta, tau = params["eta_pN_s_m"], params["tau_ns"]
    u, mu = params["u057_m_s"], params["mob57_m_s"]
    period = 2. * len(energy)
    potential = CubicSpline(np.arange(len(energy) + 1) * 2.,
                            np.r_[energy, energy[0]], bc_type="periodic")
    roots = potential.derivative().roots(extrapolate=False)
    roots = roots[(roots >= 0) & (roots < period)]
    minima = roots[potential(roots, 2) > 0]
    peaks = roots[potential(roots, 2) < 0]
    if len(minima) != len(peaks) or len(peaks) < 2:
        raise ValueError("Expected separated potential wells")
    edges = np.r_[peaks, peaks[0] + period]
    wells = np.sort(np.where(minima < peaks[0], minima + period, minima))
    if not np.all((edges[:-1] < wells) & (wells < edges[1:])):
        raise ValueError("Expected one minimum in each potential well")
    barrier = np.minimum(potential(edges[:-1]), potential(edges[1:]))

    # The spline coefficients are ordered from cubic to constant term.
    def gradient(x):
        cell = np.floor(x / 2).astype(int)
        h = x - 2 * cell
        i = cell % len(energy)
        c = potential.c
        return (3 * c[0, i] * h + 2 * c[1, i]) * h + c[2, i]

    def advance(x, v, dt, j):
        def rhs(pos, rate):
            return rate + j * u, (j * (mu - u) - rate - gradient(pos) / eta) / tau

        a, b = rhs(x, v)
        c, d = rhs(x + .5 * dt * a, v + .5 * dt * b)
        e, f = rhs(x + .5 * dt * c, v + .5 * dt * d)
        g, h = rhs(x + dt * e, v + dt * f)
        return x + dt * (a + 2*c + 2*e + g) / 6, v + dt * (b + 2*d + 2*f + h) / 6

    n = len(wells)
    x = np.tile(wells, len(currents))
    v = np.zeros_like(x)
    drive = np.repeat(currents / 57., n)
    for _ in range(round(25 / step_ns)):
        x, v = advance(x, v, step_ns / 5, drive)

    # Without a current the mechanical energy can only decrease. Once it
    # falls below both barriers the next pulse starts in the same well.
    active = np.arange(len(x))
    destination = np.full(len(active), -10 * n, dtype=int)
    for _ in range(round(12_000 / (20 * step_ns)) + 1):
        turn = np.floor((x - peaks[0]) / period).astype(int)
        index = np.searchsorted(peaks, x - turn * period, side="right") - 1
        if np.any(index < 0):
            raise ValueError("Lost a periodic interval")
        trapped = potential(x) + .5 * eta * tau * v**2 < barrier[index] - 1.e-9
        destination[active[trapped]] = index[trapped] + n * turn[trapped]
        x, v, active = x[~trapped], v[~trapped], active[~trapped]
        if not len(active):
            break
        for _ in range(20):
            x, v = advance(x, v, step_ns, 0.)

    transfer = destination.reshape(len(currents), n)
    relative = (wells + period / 2) % period - period / 2
    first = np.argmin(abs(relative))
    start = relative[first]
    state = np.full(len(currents), first + round((start - wells[first]) / period) * n)
    trajectory = [np.zeros(len(currents))]
    for _ in range(16):
        target = transfer[np.arange(len(currents)), state % n]
        if np.any(target == -10 * n):
            raise ValueError("A visited well did not settle within 12 microseconds")
        state = (state // n) * n + target
        trajectory.append(wells[state % n] + (state // n) * period - start)
    return np.asarray(trajectory)


def read_series(folder: Path) -> dict:
    src = folder / "pulse-train"
    model = json.loads((src / "model.json").read_bytes())
    paper = json.loads((folder / "song-figures.json").read_bytes())
    result = dict(params=model)
    for name in ("series", "landscapes"):
        path = src / (name + ".npz")
        if hashlib.sha256(path.read_bytes()).hexdigest() != model[name + "_sha256"]:
            raise ValueError(f"{name} failed its SHA-256 check")
        with np.load(path, allow_pickle=False) as data:
            result.update({k: data[k] for k in data.files})
    j = result["current_GA_m2"]
    x = result["traces_nm"]
    energy = result["energy_zJ"]
    if (j.shape != (33,) or not np.all(np.diff(j) > 0) or j[0] != 0
            or not np.array_equal(result["seed"], np.arange(3200, 3210))
            or energy.shape != (10, 5000) or not np.isfinite(energy).all()
            or x.shape != (10, 17, len(j)) or not np.isfinite(x).all()
            or np.max(abs(x[:, 0])) > 1e-8 or np.max(abs(x[:, :, 0])) > 1e-8):
        raise ValueError("Invalid reduced model series")
    positions = np.asarray(paper["fig2a_x_px"]) * 200 / paper["fig2a_bar_200nm_px"]
    markers = np.asarray(paper["fig2b_visible_J_GA_m2_v_m_s"])
    if (positions.shape != (17,) or markers.shape != (39, 2)
            or not np.isfinite(positions).all() or not np.isfinite(markers).all()
            or not np.isin(np.r_[markers[:, 0], 38., 42.4, 57., 84.7, 86.9], j).all()):
        raise ValueError("Missing or mismatched Fig. 2 reference data")
    result.update(fig2a_nm=positions - positions[0], fig2b=markers)
    return result


def compare(data: dict) -> dict:
    """Fig. 2a has 16 pulse intervals. For Fig. 2b use the fixed 15-pulse protocol."""
    j = data["current_GA_m2"]
    x = data["traces_nm"]
    measured = data["fig2a_nm"]
    predicted = x[:, :, np.searchsorted(j, 84.7)]
    velocity = speed(predicted)
    average = predicted.mean(axis=0)
    current, observed = data["fig2b"].T
    slopes = speed(x[:, :16].transpose(0, 2, 1))
    mean, sd = slopes.mean(axis=0), slopes.std(axis=0)
    errors = mean[np.searchsorted(j, current)] - observed
    high = current >= 70
    at_57 = np.searchsorted(j, 57.)
    return dict(experimental_16_m_s=speed(measured), model_16_m_s=velocity.mean(),
                sd_16_m_s=velocity.std(), measured_end_nm=measured[-1], model_end_nm=average[-1],
                position_mae_nm=abs(average[1:] - measured[1:]).mean(),
                samples=len(current), high_current_samples=int(high.sum()),
                mae_m_s=abs(errors).mean(), rmse_m_s=np.sqrt(np.mean(errors**2)),
                high_current_mae_m_s=abs(errors[high]).mean(),
                speed_57_m_s=mean[at_57], sd_57_m_s=sd[at_57],
                speed_86_9_m_s=mean[np.searchsorted(j, 86.9)],
                speed_42_4_m_s=mean[np.searchsorted(j, 42.4)],
                speed_38_m_s=mean[np.searchsorted(j, 38.)])


def verify(data: dict):
    """Repeat the ODE integration from both sets of time steps without refitting."""
    for k, energy in enumerate(data["energy_zJ"]):
        for step in (0.5, 0.25):
            x = simulate(energy, data["current_GA_m2"], data["params"], step)
            np.testing.assert_allclose(x, data["traces_nm"][k], atol=1e-6, rtol=0)
        print(f"Verified both step sizes for seed {data['seed'][k]}")


def plot(data: dict, output: Path):
    import matplotlib.pyplot as plt

    fig, (a, b) = plt.subplots(2, 1, figsize=(7.6, 8.3), layout="constrained")
    ink, sea, rust = "#18364a", "#00796e", "#b74721"
    for ax in (a, b):
        ax.spines[["top", "right"]].set_visible(False)
        ax.spines[["bottom", "left"]].set_color("#86949c")
        ax.tick_params(colors=ink)
        ax.grid(axis="y", color="#dde6ea")
        ax.set_axisbelow(True)

    j, x = data["current_GA_m2"], data["traces_nm"]
    paths = x[:, :, np.searchsorted(j, 84.7)] / 1000
    time = np.arange(17) * 5
    a.set_title("A    Sixteen 5 ns pulses at 84.7 GA/m²", color=ink, loc="left", weight="bold")
    a.plot(time, paths.T, color=sea, lw=.8, alpha=.28)
    a.plot(time, paths.mean(axis=0), color=sea, lw=2, label="Reduced model · mean of 10 maps")
    a.plot(time, data["fig2a_nm"] / 1000, "o", ms=5, mfc="white", mec=rust, mew=1.5,
           label="Experiment · Fig. 2a")
    a.set(xlabel="Cumulative current-on time (ns)", ylabel="Displacement (µm)")
    a.legend(frameon=False, loc="upper left", fontsize=9)

    b.set_title("B    Speed after fitting 15 pulses per map", color=ink, loc="left", weight="bold")
    slopes = speed(x[:, :16].transpose(0, 2, 1))
    mean, sd = slopes.mean(0), slopes.std(0)
    use = j >= 38.
    b.fill_between(j[use], (mean - sd)[use], (mean + sd)[use], color=sea, alpha=.14,
                   label="One standard deviation across maps")
    b.plot(j[use], mean[use], ".-", color=sea, label="Reduced model · 0 K")
    b.scatter(*data["fig2b"].T, s=22, facecolors="white", edgecolors=rust, linewidth=1.4,
              zorder=3, label="Experiment · 95 K · Fig. 2b")
    b.set(xlabel="Current density (GA/m²)", ylabel="Speed (m/s)")
    b.legend(frameon=False, loc="upper left", fontsize=9)
    fig.savefig(output, dpi=170)
    plt.close(fig)


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("reports", type=Path, help="Folder containing pulse-train/ and song-figures.json")
    parser.add_argument("--verify", action="store_true", help="Repeat the reduced model with SciPy")
    parser.add_argument("--plot", type=Path, help="Plot both series with Matplotlib")
    args = parser.parse_args()
    saved = read_series(args.reports)
    print(json.dumps(compare(saved), indent=2, allow_nan=False))
    if args.verify:
        verify(saved)
    if args.plot:
        plot(saved, args.plot)
