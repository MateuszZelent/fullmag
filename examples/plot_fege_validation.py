"""Plot measured recovery and the separately calibrated flow curve."""

import argparse
from pathlib import Path

import matplotlib.pyplot as plt
import numpy as np

from compare_skyrmion_fege import DEFAULT_REPORTS, comparison, digitized_experiment, read, trace, two_nm_trace


def plot(folder, output):
    result = comparison(folder)
    fit = result["flow"]
    j, v, v_a = digitized_experiment(read(folder, "song-figures.json"))
    fig, (a, b) = plt.subplots(2, 1, figsize=(7.6, 8.7), layout="constrained")
    ink, sea, rust, plum = "#18364a", "#00796e", "#b74721", "#6a4992"
    for ax in (a, b):
        ax.spines[["top", "right"]].set_visible(False)
        ax.spines[["bottom", "left"]].set_color("#86949c")
        ax.tick_params(colors=ink)
        ax.grid(axis="y", color="#dde6ea", linewidth=0.8)
        ax.set_axisbelow(True)

    a.set_title("A    Where is the core after one pulse?", loc="left", color=ink, weight="bold")
    a.axvspan(0, 5, color="#eae4f2")
    a.axhline(250, ls=":", lw=1.5, color=rust, label="50 m/s × 5 ns (experimental scale)")
    for key, label, colour in (
        ("long2", "200 nm period, 2 nm cells", sea),
        ("exp2", "1 µm period, 2 nm cells", ink),
        ("prepared2", "200 nm period, defects, converted P", plum),
    ):
        t, d, _ = trace(folder, key)
        a.plot(t, d, "o-", color=colour, ms=2 if key == "exp2" else 4, label=label)
    a.set(xlim=(-4, 250), ylim=(0, 315), xlabel="Time since switch-on (ns)",
          ylabel="Longitudinal displacement (nm)")
    a.legend(frameon=False, loc="upper left", bbox_to_anchor=(0.02, 0.80), fontsize=9)

    b.set_title("B    What speed does the experiment measure?", loc="left", color=ink, weight="bold")
    training = (j >= 55) & (j < 78)
    test = j >= 80
    b.scatter(j[training], v[training], marker="o", facecolor="none", edgecolor=ink,
              label="Fig. 2b, offset fit", s=32)
    b.scatter(j[test], v[test], marker="D", color=rust, label="Fig. 2b, held out", s=32)
    b.scatter(84.7, v_a, marker="*", color=plum, s=145, label="Fig. 2a, 16 pulses", zorder=5)
    x = np.array([55, 90])
    clean = x * fit["mobility_m_s_per_GA_m2"]
    b.plot(x, clean, "--", color=sea, label="Clean projection")
    b.plot(x, clean + fit["offset_m_s"], color=ink, label="With fitted offset")
    b.set(xlim=(53, 91), ylim=(15, 80), xlabel="Current density (GA/m²)", ylabel="Speed (m/s)")
    b.legend(frameon=False, fontsize=9, ncols=2, loc="upper left")
    fig.savefig(output, dpi=180)
    plt.close(fig)


def plot_pinning(folder, output):
    time, ref = np.asarray(read(folder, "song-figures.json")["fig3c_time_ns_d_nm"]).T
    fig, ax = plt.subplots(figsize=(7.6, 4.5), layout="constrained")
    ax.spines[["top", "right"]].set_visible(False)
    ax.grid(axis="y", color="#dde6ea")
    ax.set_axisbelow(True)
    ax.axvspan(0, 5, color="#eae4f2")
    for key, label, colour in (
        ("recovery5", "Clean", "#00796e"),
        ("pin20", "20 kJ/m³", "#18364a"),
        ("pin200relaxed", "200 kJ/m³", "#6a4992"),
    ):
        t, d, _ = trace(folder, key)
        ax.plot(t, d, color=colour, lw=2, label=label)
    ax.scatter(time, ref, marker="o", facecolor="white", edgecolor="#b74721",
               label="Song et al., Fig. 3c", zorder=5, s=24)
    ax.set(xlim=(-2, 130), ylim=(-38, 215), xlabel="Time since switch-on (ns)",
           ylabel="Longitudinal displacement (nm)")
    ax.legend(frameon=False, loc="upper left", fontsize=9, ncols=2)
    fig.savefig(output, dpi=180)
    plt.close(fig)


def plot_supplement(folder, output):
    data = read(folder, "song-figures.json")
    fig, axes = plt.subplots(2, 1, figsize=(7.6, 6), layout="constrained", sharex=True)
    for ax, key, current in zip(axes, ("s8a", "s8b"), (9.5, 38.0)):
        ax.spines[["top", "right"]].set_visible(False)
        ax.grid(axis="y", color="#dde6ea")
        ax.set_axisbelow(True)
        time, ref = np.asarray(data[key + "_time_ns_d_nm"]).T
        t, d, _ = trace(folder, key)
        ax.axvspan(0, 5, color="#eae4f2")
        ax.plot(t, d, color="#18364a", lw=1.8, label="Fullmag, 20 kJ/m³")
        ax.scatter(time, ref, marker="o", facecolor="white", edgecolor="#b74721",
                   s=23, label="Song et al., Fig. " + key.capitalize(), zorder=5)
        ax.set(xlim=(-2, 155), ylabel="Displacement (nm)")
        ax.set_title(f"{current:g} GA/m²", color="#18364a", loc="left", weight="bold")
        ax.legend(frameon=False, loc="best", fontsize=9, ncols=2)
    axes[-1].set_xlabel("Time since switch-on (ns)")
    fig.savefig(output, dpi=180)
    plt.close(fig)


def plot_two_nm(folder, output):
    """Plot all observations on one fixed, calibrated three-dimensional defect map."""
    reference = read(folder, "song-figures.json")
    fig, axes = plt.subplots(3, 1, figsize=(7.6, 8.6), layout="constrained")
    ink, sea, rust = "#18364a", "#00796e", "#b74721"
    for ax, key, label in zip(axes, ("s8a", "s8b", "fig3c"),
                              ("S8a    9.5 GA/m²", "S8b    38 GA/m²", "3c    57 GA/m²")):
        t, d, time, target, delta = two_nm_trace(folder, key, reference)
        mae = np.mean(abs(delta))
        ax.spines[["top", "right", "left"]].set_visible(False)
        ax.spines["bottom"].set_color("#86949c")
        ax.tick_params(colors=ink, length=0, pad=5)
        ax.grid(axis="y", color="#dde6ea")
        ax.set_axisbelow(True)
        ax.axvspan(0, 5, color="#eae4f2")
        ax.axhline(0, lw=0.75, color="#9cabba")
        ax.plot(t, d, color=sea, lw=2.2, label="Fullmag, 2 nm")
        ax.scatter(time, target, marker="o", facecolor="white", edgecolor=rust,
                   s=23, label="Song et al., simulation", zorder=5)
        ax.set(xlim=(0, time[-1] + 1), ylabel="Displacement (nm)")
        ax.set_xticks(np.arange(0, time[-1] + 1, 25))
        ax.set_title(label, color=ink, loc="left", weight="bold", fontsize=12)
        ax.set_title(f"MAE {mae:.2f} nm", color=ink, loc="right", fontsize=11)
    axes[0].legend(frameon=False, loc="upper right", fontsize=9, ncols=2)
    axes[-1].set_xlabel("Time since switch-on (ns)")
    fig.savefig(output, dpi=180)
    plt.close(fig)


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("folder", type=Path, nargs="?", default=DEFAULT_REPORTS)
    parser.add_argument("output", type=Path, nargs="?", default=Path.cwd())
    args = parser.parse_args()
    plot(args.folder, args.output / "validation.png")
    plot_pinning(args.folder, args.output / "pinning.png")
    plot_supplement(args.folder, args.output / "supplement.png")
    if (args.folder / "two-nm").is_dir():
        plot_two_nm(args.folder, args.output / "trajectories.png")
