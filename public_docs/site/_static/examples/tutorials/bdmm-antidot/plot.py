"""Reproduce the tutorial figures from the saved FEM reference data.

Requires NumPy and Matplotlib. The compact surface archive contains top-surface
data only. Use the original Zarr result for full vector fields.
"""
import csv
from pathlib import Path

import matplotlib

matplotlib.use("Agg")
import matplotlib.pyplot as plt
from matplotlib.colors import LogNorm
from matplotlib.tri import Triangulation
import numpy as np


DATA = Path(__file__).resolve().parent
OUTPUT = DATA.parents[2] / "images/tutorials/control-room-bdmm-antidot"
INK = "#172b43"
MUTED = "#496078"
GRID = "#d6e1ea"
BLUE = "#2065b1"
RED = "#b84d38"


def read_rows(name):
    with (DATA / name).open(encoding="utf-8", newline="") as stream:
        return list(csv.DictReader(stream))


def style():
    plt.rcParams.update({
        "font.family": "DejaVu Sans", "font.size": 11, "text.color": INK,
        "axes.labelcolor": MUTED, "xtick.color": MUTED, "ytick.color": MUTED,
        "axes.spines.top": False, "axes.spines.right": False,
        "axes.edgecolor": GRID, "axes.titleweight": "bold",
        "figure.facecolor": "white", "savefig.facecolor": "white",
    })


def draw_reference(surface, bands):
    xy, tri = surface["xy_nm"], surface["tri"]
    mesh = Triangulation(xy[:, 0], xy[:, 1], tri)
    fig, axes = plt.subplots(1, 3, figsize=(13.8, 4.7))
    fig.subplots_adjust(left=.06, right=.97, top=.73, bottom=.23, wspace=.28)
    fig.text(.06, .94, "Perforated bar  /  equilibrium and Bloch bands",
             fontsize=18, weight="bold")
    fig.text(.06, .855, "80 nm period  ·  60 × 8 nm cross-section  ·  22 nm hole  ·  30 mT along x",
             color=MUTED)
    for ax, key, title in zip(axes[:2], ("initial", "relaxed"), ("Initial state", "Relaxed state")):
        m = surface[key]
        img = ax.tripcolor(mesh, m[:, 1], shading="gouraud", cmap="coolwarm", vmin=-.25, vmax=.25)
        chosen = []
        for i in np.lexsort((xy[:, 0], xy[:, 1])):
            if all(np.linalg.norm(xy[i] - xy[j]) > 5.5 for j in chosen):
                chosen.append(i)
        ax.quiver(xy[chosen, 0], xy[chosen, 1], m[chosen, 0], m[chosen, 1],
                  angles="xy", pivot="middle", scale_units="xy", scale=.23,
                  color=INK, width=.005)
        ax.set(title=title, xlabel="x (nm)", ylabel="y (nm)", aspect="equal")
    fig.colorbar(img, cax=fig.add_axes([.09, .10, .45, .025]), orientation="horizontal")
    fig.text(.31, .035, "Top surface, $m_y$ (arrows show in-plane magnetization)",
             ha="center", color=MUTED, fontsize=9)
    ax = axes[2]
    for rank, color in ((0, BLUE), (1, RED)):
        rows = [r for r in bands if int(r["rank"]) == rank]
        ax.plot([float(r["qx_rad_um"]) for r in rows], [float(r["GHz"]) for r in rows],
                "o-", color=color, markersize=4, label=f"Mode {rank + 1}")
    ax.set(title="Bloch bands", xlabel="$q_x$ (rad/µm)", ylabel="Frequency (GHz)")
    ax.grid(axis="y", color=GRID)
    ax.legend(frameon=False, loc="best")
    fig.savefig(OUTPUT / "equilibrium-and-bands.png", dpi=150)
    plt.close(fig)


def draw_modes(surface, bands):
    xy, tri = surface["xy_nm"], surface["tri"]
    mesh = Triangulation(xy[:, 0], xy[:, 1], tri)
    fig, axes = plt.subplots(2, 3, figsize=(11.5, 6.7))
    fig.subplots_adjust(left=.08, right=.97, top=.77, bottom=.18, hspace=.38, wspace=.12)
    fig.text(.08, .94, "Spatial profiles of the two Bloch modes", fontsize=18, weight="bold")
    fig.text(.08, .86, "Top magnetic surface  ·  each map is normalized to its own maximum",
             color=MUTED)
    for col, sample in enumerate((0, 8, 16)):
        for rank in (0, 1):
            row = next(r for r in bands if int(r["sample"]) == sample and int(r["rank"]) == rank)
            amplitude = surface[f"a{sample}_{rank}"]
            ax = axes[rank, col]
            img = ax.tripcolor(mesh, amplitude / np.max(amplitude), cmap="inferno",
                               shading="gouraud", vmin=0, vmax=1)
            ax.set(aspect="equal", xticks=[], yticks=[])
            for spine in ax.spines.values():
                spine.set_visible(False)
            if rank == 0:
                q = float(row["qx_rad_um"])
                ax.set_title(f"$q_x$ = {q:+.3f} rad/µm", fontsize=11)
            ax.text(.5, -.10, f"Mode {rank + 1}  ·  {float(row['GHz']):.4f} GHz",
                    transform=ax.transAxes, ha="center", fontsize=10)
    fig.colorbar(img, cax=fig.add_axes([.30, .08, .40, .018]), orientation="horizontal")
    fig.text(.5, .025, "$|\\delta m| / \\max |\\delta m|$", ha="center", color=MUTED)
    fig.savefig(OUTPUT / "mode-profiles.png", dpi=150)
    plt.close(fig)


def draw_harmonics(rows):
    fig, axes = plt.subplots(1, 3, figsize=(12, 4.9), sharey=True)
    fig.subplots_adjust(left=.08, right=.96, top=.73, bottom=.27, wspace=.12)
    fig.text(.08, .94, "Fourier weights in three reciprocal orders", fontsize=18, weight="bold")
    fig.text(.08, .85, "Colour gives the sum of x, y and z weights for each sampled mode.", color=MUTED)
    for ax, order in zip(axes, (-1, 0, 1)):
        subset = [r for r in rows if int(r["n1"]) == order]
        k = [float(r["kx_rad_um"]) for r in subset]
        freq = [float(r["GHz"]) for r in subset]
        weight = [sum(float(r[c]) for c in ("Ix", "Iy", "Iz")) for r in subset]
        img = ax.scatter(k, freq, c=np.maximum(weight, 1e-5), cmap="magma_r",
                         norm=LogNorm(vmin=1e-5, vmax=1), s=32, edgecolors="#627d96", linewidths=.4)
        ax.set_title(f"Order {order:+d}")
        ax.set_xlabel("$k_x$ (rad/µm)")
        ax.grid(axis="y", color=GRID)
    axes[0].set_ylabel("Frequency (GHz)")
    fig.colorbar(img, cax=fig.add_axes([.22, .12, .56, .025]), orientation="horizontal")
    fig.text(.5, .045, "Weights below $10^{-5}$ are shown at the colour scale limit.",
             ha="center", color=MUTED, fontsize=9)
    fig.savefig(OUTPUT / "fourier-weights.png", dpi=150)
    plt.close(fig)


if __name__ == "__main__":
    OUTPUT.mkdir(parents=True, exist_ok=True)
    style()
    with np.load(DATA / "surface.npz") as surface:
        bands = read_rows("bands.csv")
        assert len(bands) == 34
        draw_reference(surface, bands)
        draw_modes(surface, bands)
    harmonics = read_rows("harmonics.csv")
    assert len(harmonics) == 102
    draw_harmonics(harmonics)
