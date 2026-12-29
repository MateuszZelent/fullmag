"""Regenerate the 5 nm FeGe pilot figures from a completed Fullmag run.

Run next to analyze_skyrmion_fege.py. Requires Matplotlib, NumPy and Zarr.
The field atlas contains native pixels from x = 300 to 650 nm, top row first.
"""
import argparse
from hashlib import sha256
import json
from pathlib import Path

import matplotlib.pyplot as plt
from matplotlib.colors import LinearSegmentedColormap
from matplotlib.ticker import MaxNLocator
import numpy as np
import zarr

from analyze_skyrmion_fege import _stages, analyze


def plot(report, destination):
    rows = report["samples"]
    t, x, y, q, energy = (
        np.asarray([s[k] for s in rows], dtype=float)
        for k in ("time_s", "x_m", "y_m", "q", "energy_J")
    )
    t *= 1e9
    dx = (x - x[0]) * 1e9
    dy = (y - y[0]) * 1e9
    de = (energy - energy[0]) * 1e21
    fig, axes = plt.subplots(2, 2, figsize=(9.6, 5.8), sharex=True, layout="constrained")
    fig.get_layout_engine().set(hspace=0.11, wspace=0.07, h_pad=0.12, w_pad=0.12)
    titles = ["Longitudinal shift  Δx (nm)", "Transverse shift  Δy (nm)",
              "Topological charge  Q", "Magnetic energy change  ΔE (zJ)"]
    for i, (ax, title, values) in enumerate(zip(axes.flat, titles, (dx, dy, q, de))):
        ax.set_title(title, fontsize=12, loc="left", weight="bold", color="#182840", pad=12)
        ax.axvspan(0, 5, color="#e5efff", lw=0)
        ax.axvline(5, color="#627793", lw=1, ls="--")
        ax.plot(t, values, color="#1752bb" if i < 2 else "#007466", lw=2.2)
        if i == 2 and np.all(np.abs(values + 1) < 0.00005):
            ax.set_ylim(-1.00005, -0.99999)
        ax.set_xlim(0, t[-1])
        ax.set_xticks(np.arange(0, t[-1] + 0.1, 2.5))
        ax.yaxis.set_major_locator(MaxNLocator(5))
        ax.yaxis.get_major_formatter().set_useOffset(False)
        ax.tick_params(length=0, pad=6, labelsize=10, colors="#384d66")
        ax.grid(axis="y", color="#cfdae9", lw=0.65)
        ax.spines[:].set_visible(False)
        if i >= 2:
            ax.set_xlabel("Time (ns)", color="#384d66")
    fig.savefig(destination, dpi=180, facecolor="white")
    plt.close(fig)


def snapshots(planes, rows, cmap, output):
    fig, axes = plt.subplots(3, 1, figsize=(7.1, 5.9), layout="constrained")
    fig.get_layout_engine().set(h_pad=0.08, w_pad=0.18)
    for ax, index, subtitle in zip(axes, (0, 50, 150), ("Relaxed", "Current off", "Free motion")):
        row = rows[index]
        t = row["time_s"]
        x = row["x_m"] * 1e9
        im = ax.imshow(planes[index], origin="lower", extent=[300, 650, 0, 100],
                       vmin=-1, vmax=1, cmap=cmap, interpolation="none")
        ax.axvline(500, color="white", ls=(0, (3, 3)), alpha=0.8, lw=1.1)
        ax.plot([x, x], [0, 16], color="#ffca69", lw=2.3)
        ax.set_xlim(300, 650)
        ax.set_yticks([0, 50, 100])
        ax.set_ylabel("y (nm)")
        ax.tick_params(length=0, pad=4, colors="#384d66")
        ax.spines[:].set_visible(False)
        ax.set_title(f"{t * 1e9:.0f} ns    {subtitle}", loc="left", fontsize=11, weight="bold", color="#182840")
        ax.set_title(f"x = {x:.1f} nm", loc="right", fontsize=10, color="#1752bb")
    for ax in axes[:-1]:
        ax.set_xticks([])
    axes[-1].set_xlabel("x (nm)")
    fig.colorbar(im, ax=axes, shrink=.7, aspect=26, pad=.04, label="Out-of-plane magnetization  $m_z$", ticks=[-1, -.5, 0, .5, 1])
    fig.savefig(output, dpi=170, facecolor="white")
    plt.close(fig)


def publish(root, output):
    stages = _stages(root)
    study_hash = sha256(root.with_suffix(".py").read_bytes()).hexdigest()
    for stage in stages.values():
        snapshot = stage.parents[2] / "solver/m_final.json"
        with snapshot.open(encoding="utf-8") as stream:
            layout = json.load(stream)["layout"]
        if layout["grid_cells"] != [200, 20, 30] or layout["cell_size"] != [5e-9] * 3:
            raise ValueError("Expected a 1 µm × 100 nm × 150 nm track with 5 nm cells")
    report = analyze(root)
    rows = report["samples"]
    if (len(rows) != 151 or report["layer"] != 15 or
            any(abs(r["time_s"] - i * 1e-10) > 1e-12 for i, r in enumerate(rows))
            or any(r["status"] != "ok" or r["energy_J"] is None for r in rows)):
        raise ValueError("Expected the complete, resolved 150 mT pilot with 151 samples")
    planes = []
    for name in ("pulse", "free"):
        m = zarr.open_array(str(stages[name] / "fields/m"), mode="r")
        if m.attrs["storage_layout"] != "soa_component_major":
            raise ValueError("Expected the CUDA component-major pilot")
        for i, t in enumerate(m.attrs["time_s"]):
            if name == "free" and i == 0:
                continue
            if abs(t - rows[len(planes)]["time_s"]) > 1e-18:
                raise ValueError("Field and report timestamps differ")
            planes.append(m[i].reshape(3, 30, 20, 200)[2, 15, :, 60:130].copy())
    if len(planes) != len(rows):
        raise ValueError("Missing field frames")
    cmap = LinearSegmentedColormap.from_list(
        "core", ["#be310e", "#ffa842", "#fff5dc", "#81bbe6", "#113b85"]
    )
    output.mkdir(parents=True, exist_ok=True)
    plot(report, output / "motion.png")
    snapshots(planes, rows, cmap, output / "snapshots.png")
    plt.imsave(output / "frames.png", np.vstack([plane[::-1] for plane in planes]),
               cmap=cmap, vmin=-1, vmax=1, origin="upper")
    payload = json.dumps(report, allow_nan=False, indent=2) + "\n"
    (output / "fig3_5.skyrmion.json").write_text(payload, encoding="utf-8")
    print("Run", stages["pulse"].parents[3].name)
    print("Study SHA-256", study_hash)
    print("Report SHA-256", sha256(payload.encode()).hexdigest())


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("result", type=Path)
    parser.add_argument("destination", type=Path)
    args = parser.parse_args()
    publish(args.result, args.destination)
