#!/usr/bin/env python3
"""Render public website figures from the versioned FullMag evidence."""

from __future__ import annotations

import argparse
import base64
import csv
import json
from pathlib import Path
import re

import matplotlib

matplotlib.use("Agg")
from matplotlib import pyplot as plt
import numpy as np

ROOT = Path(__file__).resolve().parents[1]
DOCS = ROOT / "public_docs/site"
FMR = DOCS / "_static/data/mc-fmr-tutorial-data.json"
FDM = ROOT / "benchmarks/mumax3-fdm-fem/benchmark_summary.csv"
YIG = DOCS / "examples/magnetoelastic/coupled-magnon-polarons/index.md"
FEM_RF = ROOT / "docs/physics/1000-fem-gpu-driven-response-cudss.md"

INK = "#172a43"
MUTED = "#51637a"
BLUE = "#0953c9"
ORANGE = "#a84e09"
PURPLE = "#6448a8"
GRID = "#d8e2ee"

plt.rcParams.update({
    "font.family": "DejaVu Sans",
    "font.size": 12,
    "text.color": INK,
    "axes.labelcolor": INK,
    "axes.edgecolor": GRID,
    "xtick.color": MUTED,
    "ytick.color": MUTED,
    "savefig.facecolor": "white",
})


def style(ax, axis: str = "y") -> None:
    ax.spines[["right", "top"]].set_visible(False)
    ax.grid(axis=axis, color=GRID, linewidth=0.8)
    ax.set_axisbelow(True)
    ax.tick_params(length=0, pad=6)


def write(fig, output: Path, name: str) -> None:
    fig.savefig(output / f"{name}.png", dpi=140)
    plt.close(fig)


def antidot_spectrum(data: dict, output: Path) -> None:
    fig, (spectrum, markers) = plt.subplots(
        2, 1, figsize=(7.8, 4.5), sharex=True, layout="constrained",
        gridspec_kw={"height_ratios": [4, 1.6]},
    )
    for key, label, color, line in (
        ("fdm", "FDM GPU · pulse + FFT", BLUE, "-"),
        ("fem_td", "FEM GPU · pulse + FFT", ORANGE, "--"),
    ):
        series = data["spectra"][key]
        spectrum.plot(series["freq_ghz"], series["norm_linear"], line,
                      color=color, linewidth=2, label=label)
    style(spectrum)
    spectrum.set(xlim=(2, 14), ylim=(0, 1.15), ylabel="Normalized amplitude")
    spectrum.legend(loc="upper right", frameon=False, fontsize=11)
    for level, activity, marker, color in [(0, "dark", "x", MUTED), (1, "bright", "o", PURPLE)]:
        frequencies = [mode["freq_ghz"] for mode in data["eigenmodes"] if mode["activity"] == activity]
        markers.scatter(frequencies, [level] * len(frequencies), marker=marker, s=35, color=color)
    style(markers, axis="x")
    markers.set(ylim=(-0.65, 1.75), xlabel="Frequency (GHz)", xticks=range(2, 15, 2))
    markers.set_yticks([0, 1], ["Dark", "Bright"])
    markers.set_title("FEM CPU eigenfrequencies · k = 0", loc="left", fontsize=12)
    write(fig, output, "antidot-spectrum")


def antidot_modes(data: dict, output: Path) -> None:
    fig, axes = plt.subplots(1, 2, figsize=(7.2, 3.6), layout="constrained")
    cmap = plt.get_cmap("magma").copy()
    cmap.set_bad("#e9eff6")
    rasters = {mode["id"]: mode for mode in data["spatial_modes"]}
    for ax, key, label in zip(axes, ("M1", "M3"), ("Hole-edge mode", "Extended mode")):
        mode = rasters[key]
        nx, ny = mode["grid_nx"], mode["grid_ny"]
        xmin, xmax = mode["x_min_nm"], mode["x_max_nm"]
        ymin, ymax = mode["y_min_nm"], mode["y_max_nm"]
        values = np.frombuffer(base64.b64decode(mode["fem_eig_amp_u8_b64"]), dtype=np.uint8)
        values = values.reshape(ny, nx) / 255.0
        x = xmin + (np.arange(nx) + 0.5) * (xmax - xmin) / nx
        y = ymin + (np.arange(ny) + 0.5) * (ymax - ymin) / ny
        inside_hole = x[None, :] ** 2 + y[:, None] ** 2 < mode["hole_radius_nm"] ** 2
        image = ax.imshow(np.ma.masked_where(inside_hole, values), extent=(xmin, xmax, ymin, ymax),
                          origin="lower", interpolation="nearest", cmap=cmap, vmin=0.0, vmax=1.0)
        ax.set_title(f"{label}\n{mode['fem_eig_ghz']:.3f} GHz", fontsize=12)
        ax.set(xlabel="x (nm)", xticks=[-500, 0, 500], yticks=[-500, 0, 500])
    axes[0].set_ylabel("y (nm)")
    axes[1].tick_params(labelleft=False)
    fig.colorbar(image, ax=axes, label=r"Normalized $|\delta m_z|$", shrink=0.74, ticks=[0, 0.5, 1])
    write(fig, output, "antidot-modes")


def yig_gap(output: Path) -> None:
    doc = YIG.read_text(encoding="utf-8")
    reference = float(re.search(r"Delta f_\{\\mathrm\{3D\}\} = (\d+\.\d+)", doc)[1])
    labels = ["FDM CPU", "FDM GPU", "FEM CPU", "FEM GPU"]
    gaps = []
    for label in labels:
        row = re.search(rf"\| `{label}` \(`.*?-probe`\) \| .*? \| `(\d+\.\d+)`", doc)
        gaps.append(float(row[1]))
    offsets = [(gap - reference) * 1000 for gap in gaps]
    fig, ax = plt.subplots(figsize=(6.3, 3.2), layout="constrained")
    style(ax, axis="x")
    ax.axvline(0, color=MUTED, linewidth=1.1)
    for pos, (offset, gap) in enumerate(zip(offsets, gaps)):
        color = BLUE if pos < 2 else ORANGE
        ax.hlines(pos, min(0.0, offset), max(0.0, offset), color=color, linewidth=2.2)
        ax.scatter(offset, pos, color=color, s=58, zorder=2)
        dx, align = (-8, "right") if offset < 0 else (8, "left")
        ax.annotate(f"{gap:.4f} MHz", (offset, pos), xytext=(dx, 0), textcoords="offset points",
                    ha=align, va="center", fontsize=11)
    ax.set(xlim=(-5.8, 6.0), xticks=[-4, -2, 0, 2, 4, 6],
           xlabel=f"Gap error (kHz), reference {reference:.4f} MHz")
    ax.set_yticks(range(len(labels)), labels)
    ax.invert_yaxis()
    ax.margins(y=0.2)
    write(fig, output, "yig-gap")


def fdm_scaling(output: Path) -> None:
    with FDM.open(newline="", encoding="utf-8") as source:
        rows = list(csv.DictReader(source))
    fig, ax = plt.subplots(figsize=(6.6, 4.1), layout="constrained")
    for solver, label, color, fmt in (
        ("Fullmag FDM GPU FP32", "FullMag FP32", BLUE, "o-"),
        ("MuMax3 3.10 (fixed-dt 34 fs)", "MuMax3 3.10 FP32", ORANGE, "s--"),
        ("Fullmag FDM GPU FP64", "FullMag FP64", PURPLE, "^-."),
    ):
        completed = [row for row in rows if row["solver"] == solver and row["status"] == "ok"]
        width = [int(row["size_label"].split("x", maxsplit=1)[0]) for row in completed]
        times = [float(row["ms_per_step"]) for row in completed]
        ax.plot(width, times, fmt, color=color, linewidth=2, markersize=5, label=label)
    style(ax)
    ax.set_xscale("log", base=2)
    ax.set_yscale("log")
    ax.set_xticks([32, 128, 512, 2048, 4096], ["32²", "128²", "512²", "2048²", "4096²"])
    ax.set(xlabel="In-plane grid size (cells)", ylabel="Time per step (ms)")
    ax.legend(loc="upper left", frameon=False, fontsize=11)
    write(fig, output, "fdm-scaling")


def fem_rf_scaling(output: Path) -> None:
    doc = FEM_RF.read_text(encoding="utf-8")
    report = next(line for line in doc.splitlines() if line.startswith("- **Large open-airbox P2 Robin scaling"))
    records = re.findall(r"`([0-9,]+)` DOFs in \**`([0-9,.]+) ms`\** \(`([0-9.]+) MiB`", report)
    assert len(records) == 3, records
    dofs = [int(dof.replace(",", "")) for dof, _, _ in records]
    seconds = [float(ms.replace(",", "")) / 1000 for _, ms, _ in records]
    memory = [float(mib) for _, _, mib in records]
    fig, axes = plt.subplots(2, 1, figsize=(6.6, 4.1), sharex=True, layout="constrained")
    for ax, values, label, color in zip(axes, (seconds, memory), ("Sweep time (s)", "Peak VRAM (MiB)"), (BLUE, PURPLE)):
        style(ax)
        ax.plot(dofs, values, "o-", color=color, linewidth=2, markersize=6)
        ax.set(ylabel=label, ylim=(0, max(values) * 1.21), xlim=(5000, 47000))
    axes[1].set_xticks(dofs, [f"{count:,}" for count in dofs])
    axes[1].set_xlabel("Complex degrees of freedom")
    write(fig, output, "fem-rf-scaling")


def main() -> None:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--output", type=Path, default=ROOT / "website/site/research-figures")
    output = parser.parse_args().output
    output.mkdir(parents=True, exist_ok=True)
    data = json.loads(FMR.read_text(encoding="utf-8"))
    antidot_spectrum(data, output)
    antidot_modes(data, output)
    yig_gap(output)
    fdm_scaling(output)
    fem_rf_scaling(output)


if __name__ == "__main__":
    main()
