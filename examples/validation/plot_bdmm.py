"""Plot three reciprocal zones and optionally compare them with a MuMax Zarr run."""

import argparse
import math
from pathlib import Path

from fullmag.analysis.bdmm import load_bdmm_spectrum, plot_bdmm_dispersion, spectrum_from_mumax, unfold_spectrum


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("spectrum", type=Path, help="path to eigen/spectrum.v2.json or its run")
    parser.add_argument("--out", type=Path, required=True, help="new PNG or PDF")
    parser.add_argument("--mumax", type=Path, help="MuMax trajectory in Zarr format")
    parser.add_argument("--dt", type=float, help="sample interval in seconds for a trajectory without times")
    parser.add_argument("--weight", choices=("incoherent", "coherent"), default="coherent")
    parser.add_argument("--kmax", type=float, help="half-range in rad/µm")
    parser.add_argument("--fmax", type=float, help="frequency limit in GHz")
    args = parser.parse_args()
    if args.out.exists():
        parser.error("output already exists")
    if any(v is not None and (not math.isfinite(v) or v <= 0) for v in (args.kmax, args.fmax, args.dt)):
        parser.error("axis limits and sample interval must be finite and positive")

    import matplotlib.pyplot as plt
    from matplotlib.lines import Line2D

    data = load_bdmm_spectrum(args.spectrum)
    g = math.tau / data.period_m * 1e-6
    extent = args.kmax or 1.5 * g
    points = unfold_spectrum(
        data, weight=args.weight, min_weight=1e-6,
        k_min_rad_per_m=-extent * 1e6, k_max_rad_per_m=extent * 1e6,
    )
    if not points:
        parser.error("no visible harmonics in this window")
    reference = spectrum_from_mumax(args.mumax, dt_s=args.dt, thickness=args.weight) if args.mumax else None
    with plt.style.context("dark_background"):
        columns = 2 if reference else 1
        fig, axes = plt.subplots(1, columns, squeeze=False, figsize=(7.1 * columns, 4.65),
                                 layout="constrained", sharex=True, sharey=True)
        ax = axes[0, 0]
        plot_bdmm_dispersion(points, ax=ax)
        ax.set_title(f"BDMM   ·   Λ = {data.period_m * 1e9:.2f} nm   ·   {args.weight}", loc="left")
        ax.legend(handles=[
            Line2D([], [], linestyle="none", marker="o", color=color, label=f"$m_{label}$")
            for label, color in zip("xyz", ("#ff3939", "#29ff58", "#535cff"))
        ], ncol=3, loc="upper right", columnspacing=0.6, handletextpad=0.2)
        if reference:
            second = axes[0, 1]
            plot_bdmm_dispersion((), reference=reference, ax=second)
            visible = [p for p in points if p.xyz[2] > 1e-5]
            second.scatter([p.k_rad_per_m[0] / 1e6 for p in visible],
                           [p.frequency_hz / 1e9 for p in visible],
                           s=[6 + 32 * p.xyz[2] for p in visible], c="#80ff59", linewidths=0)
            second.set_title("MuMax   ·   BDMM $m_z$ overlay", loc="left")
        for panel in axes[0]:
            panel.set_xlim(-extent, extent)
            panel.set_ylim(0, args.fmax or max(1.0, 1.1 * max(p.frequency_hz for p in points) / 1e9))
            panel.set_axisbelow(True)
            for x in (-g, 0, g):
                panel.axvline(x, zorder=0, ls="--", lw=0.8, c="#7a8297", alpha=0.6)
            panel.grid(axis="y", alpha=0.16, lw=0.6)
        fig.savefig(args.out, dpi=180)
        plt.close(fig)


if __name__ == "__main__":
    main()
