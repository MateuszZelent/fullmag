"""Plot only validated native C04 data. Run after assess_3d.py on the same receipt."""

import argparse
import csv
import json
import math
from pathlib import Path

import matplotlib

matplotlib.use("Agg")
import matplotlib.pyplot as plt
from matplotlib.lines import Line2D
from matplotlib.ticker import FuncFormatter

import assess_3d as a


INK = "#162e44"
SLATE = "#485f72"
TEAL = "#006c73"
PLUM = "#943e65"
GOLD = "#a85c09"
LINES = "#dbe4eb"
COLORS = dict(fdm=TEAL, fem=PLUM)
NAMES = dict(canted="106,26°", acute="73,74°")


def angle(pair):
    c = a.ref.dot(*pair) / math.sqrt(math.prod(a.ref.dot(v, v) for v in pair))
    return math.degrees(math.acos(max(-1, min(1, c))))


def series(runs):
    for (solver, device), cases in runs.items():
        for (n, rough, mode, wide), row in cases.items():
            if mode not in NAMES or wide or n != 12:
                continue
            y = a.trajectory(row)
            for s, m in zip(row["series"], y, strict=True):
                yield dict(
                    solver=solver,
                    device=device,
                    rough=int(rough),
                    mode=mode,
                    t_s=s["t_s"],
                    angle_deg=angle(m),
                    change_mdeg=1e3 * (angle(m) - angle(y[0])),
                    **{
                        f"m{i+1}_{'xyz'[j]}": m[i][j]
                        for i in range(2)
                        for j in range(3)
                    },
                    E_J=s["E_J"],
                    E_demag_J=s["E_demag_J"],
                )


def pl(value, digits):
    return f"{value:.{digits}f}".replace(".", ",").replace("-", "−")


def render(result, data, output):
    plt.rcParams.update(
        {
            "font.family": "DejaVu Sans",
            "font.size": 10.5,
            "text.color": INK,
            "axes.labelcolor": SLATE,
            "axes.spines.top": False,
            "axes.spines.right": False,
            "axes.spines.left": False,
            "axes.edgecolor": LINES,
            "xtick.color": SLATE,
            "ytick.color": SLATE,
            "xtick.major.size": 0,
            "ytick.major.size": 0,
        }
    )
    fig, ((geo, step), (angle_ax, z)) = plt.subplots(2, 2, figsize=(13.5, 9.0))
    fig.subplots_adjust(
        left=0.085, right=0.963, bottom=0.145, top=0.81, wspace=0.31, hspace=0.71
    )
    fig.text(
        0.054,
        0.946,
        "FULLMAG    /    RKKY     •     C04 3D",
        weight="bold",
        color=TEAL,
        fontsize=11,
    )
    fig.text(
        0.054,
        0.895,
        "Wpływ uskoku na pole i ruch obu warstw Py",
        weight="bold",
        fontsize=23,
    )
    fig.text(
        0.959,
        0.945,
        "Py (30 nm)   /   Ru (1,48 nm)   /   Py (30 nm)",
        ha="right",
        color=SLATE,
    )
    fig.text(0.959, 0.901, "20 × 20 nm²     •     FP64", ha="right", color=SLATE)
    for ax, title in zip(
        (geo, step, angle_ax, z),
        (
            "A    Przekrój przez środek próbki",
            "B    Zmiana sprzężenia magnetostatycznego",
            "C    Zmiana kąta między magnetyzacjami warstw",
            "D    Wychylenie obu warstw z płaszczyzny",
        ),
    ):
        ax.set_title(title, fontsize=13.0, weight="bold", loc="left", pad=16, color=INK)
        ax.tick_params(pad=6)
        ax.set_axisbelow(True)
        ax.grid(axis="y", color=LINES, lw=0.8)

    xs = [-10, -5, -5, 5, 5, 10]
    lo = [30, 30, 31, 31, 30, 30]
    hi = [v + 1.48 for v in lo]
    geo.grid(False)
    geo.fill_between(xs, 28, lo, color="#b2dbd8")
    geo.fill_between(xs, lo, hi, color="#faf0d7")
    geo.fill_between(xs, hi, 34.4, color="#c8d7ed")
    geo.plot(xs, lo, lw=1.6, color=TEAL)
    geo.plot(xs, hi, lw=1.6, color=INK)
    geo.hlines(30, -5, 5, ls="--", color=TEAL, lw=1)
    geo.annotate(
        "",
        xy=(2.6, 31.0),
        xytext=(2.6, 32.48),
        arrowprops=dict(arrowstyle="<->", color=GOLD, lw=1.3, shrinkA=0, shrinkB=0),
    )
    geo.text(
        2.1, 31.75, "Ru    1,48 nm", ha="right", va="center", color=GOLD, weight="bold"
    )
    geo.text(-9.25, 33.2, "Py 2", weight="bold")
    geo.text(-9.25, 28.7, "Py 1", weight="bold")
    geo.text(-4.45, 30.36, "+1 nm", color=TEAL, fontsize=10, weight="bold")
    geo.set(
        xlim=(-10, 10),
        ylim=(28, 34.4),
        xticks=[-10, -5, 0, 5, 10],
        yticks=[28, 30, 32, 34],
        xlabel="x [nm]   •   fragment przy przekładce",
        ylabel="z [nm]",
    )

    matrix = {r["solver"]: r for r in result["matrix"] if r["device"] == "cpu"}
    target = 1e6 * result["references"]["step_J_m2"]
    step.axhline(target, ls=(0, (4, 3)), color=GOLD, lw=1.4)
    for solver, values in matrix.items():
        js = [1e6 * values[field] for field in ("coarse_step_J_m2", "step_J_m2")]
        step.plot([0, 1], js, color=COLORS[solver], lw=2.2, marker="o", ms=7)
        for i, v in enumerate(js):
            step.annotate(
                pl(v, 4),
                xy=(i, v),
                ha="center",
                xytext=(0, 10),
                textcoords="offset points",
                color=COLORS[solver],
                weight="bold",
            )
    step.text(
        0.90,
        target - 0.05,
        "Całka powierzchniowa   " + pl(target, 4),
        ha="center",
        va="top",
        color=GOLD,
        fontsize=10,
        bbox=dict(facecolor="white", edgecolor="none", pad=1.8),
    )
    step.set(
        xlim=(-0.28, 1.28),
        ylim=(3.23, 4.43),
        yticks=[3.3, 3.6, 3.9, 4.2],
        ylabel="ΔJ$_d$ [µJ/m²]",
        xlabel="Podział wzdłuż boku próbki",
    )
    step.set_xticks([0, 1], ["n = 4", "n = 12"])
    step.yaxis.set_major_formatter(FuncFormatter(lambda x, _: pl(x, 1)))

    for solver, color in COLORS.items():
        for device in ("cpu", "gpu"):
            style = (
                dict(lw=2, ls="-")
                if device == "cpu"
                else dict(
                    ls="none", marker="o", ms=5.0, mec=color, mew=1.3, mfc="white"
                )
            )
            for mode in NAMES:
                points = [
                    r
                    for r in data
                    if r["rough"]
                    and r["mode"] == mode
                    and r["solver"] == solver
                    and r["device"] == device
                ]
                ts = [1e12 * r["t_s"] for r in points]
                angle_ax.plot(
                    ts, [r["change_mdeg"] for r in points], color=color, **style
                )
                if mode == "canted":
                    for label in ("m1_z", "m2_z"):
                        z.plot(
                            ts, [1000 * r[label] for r in points], color=color, **style
                        )
    for ax in (angle_ax, z):
        ax.set(xlim=(-0.02, 1.10), xticks=[0, 0.2, 0.4, 0.6, 0.8], xlabel="Czas [ps]")
        ax.xaxis.set_major_formatter(FuncFormatter(lambda x, _: pl(x, 1)))
    angle_ax.set(ylim=(-2, 46), ylabel="Zmiana kąta [10⁻³ °]")
    z.set(ylim=(-2.95, 1.65), ylabel="Średnia składowa $m_z$ [10⁻³]")
    z.axhline(0, color=SLATE, lw=0.6)
    for ax, locations in (
        (angle_ax, [(40, "73,74°"), (29, "106,26°")]),
        (z, [(1.20, "Py 2"), (-2.56, "Py 1")]),
    ):
        for y, label in locations:
            ax.text(0.95, y, label, va="center", weight="bold", fontsize=10)
    legend = [
        Line2D([], [], color=c, lw=3, label=name.upper()) for name, c in COLORS.items()
    ]
    legend.extend(
        [
            Line2D([], [], color=INK, lw=1.8, label="CPU"),
            Line2D([], [], color=INK, marker="o", mfc="white", ls="none", label="GPU"),
        ]
    )
    fig.legend(
        handles=legend,
        loc="lower left",
        bbox_to_anchor=(0.051, 0.045),
        frameon=False,
        ncol=4,
        borderaxespad=0,
        handlelength=1.9,
        columnspacing=1.6,
    )
    fig.text(
        0.955,
        0.067,
        "C i D   •   uskok, n = 12     |     D   •   kąt początkowy 106,26°",
        ha="right",
        color=SLATE,
    )
    fig.text(
        0.055,
        0.025,
        "B   •   P i AP wzdłuż X, CPU.   Linie w C i D łączą próbki symulacji.   Różnice CPU i GPU są mniejsze niż rozmiar znaczników.",
        fontsize=9.6,
        color=SLATE,
    )
    fig.savefig(
        output, dpi=160, facecolor="white", metadata={"Title": "Fullmag C04 3D"}
    )
    plt.close(fig)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("receipt", type=Path)
    parser.add_argument("--out", required=True, type=Path)
    args = parser.parse_args()
    receipt = json.loads(args.receipt.read_bytes())
    result = a.score(receipt)
    if not result["quantitative_3d"]:
        raise ValueError("unqualified 3D comparison")
    runs, _ = a.collect(receipt, a.design()[0])
    data = list(series(runs))
    args.out.mkdir(parents=True, exist_ok=True)
    with (args.out / "trajectories.csv").open(
        "w", encoding="utf-8", newline=""
    ) as stream:
        writer = csv.DictWriter(stream, fieldnames=list(data[0]), lineterminator="\n")
        writer.writeheader()
        writer.writerows(data)
    render(result, data, args.out / "comparison.png")


if __name__ == "__main__":
    main()
