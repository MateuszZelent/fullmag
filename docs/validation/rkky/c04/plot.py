"""Plot the measured points and solver predictions in results.json."""

import json

import matplotlib

matplotlib.use("Agg")
import matplotlib.pyplot as plt
from matplotlib.ticker import FuncFormatter
from calibration import ROOT, read_csv

NAVY = "#173454"
TEAL = "#00796E"
RUST = "#B34223"
MUTED = "#536779"


def style(ax, title, xlabel, ylabel):
    ax.set_title(title, fontsize=11, loc="left", fontweight="bold", pad=13)
    ax.set(xlabel=xlabel, ylabel=ylabel)
    ax.grid(axis="y", color="#dce4eb", linewidth=0.7)
    ax.set_axisbelow(True)
    ax.spines[["top", "right"]].set_visible(False)
    ax.spines[["left", "bottom"]].set_color("#9eb2c2")
    for axis in (ax.xaxis, ax.yaxis):
        axis.set_major_formatter(FuncFormatter(lambda x, _: f"{x:g}".replace(".", ",")))


def main():
    plt.rcParams.update(
        {
            "font.size": 9,
            "text.color": NAVY,
            "axes.labelcolor": NAVY,
            "axes.titlecolor": NAVY,
            "xtick.color": MUTED,
            "ytick.color": MUTED,
            "legend.fontsize": 8,
            "legend.frameon": False,
            "legend.handlelength": 2.1,
        }
    )
    r = json.loads((ROOT / "results.json").read_text())
    fig, (a, b, c) = plt.subplots(1, 3, figsize=(13.2, 4.1), layout="constrained")
    style(a, "A   Zmiana znaku  ·  Co(3)/Ru/Co(7)", "Grubość Ru [nm]", "J₁ [mJ/m²]")
    co = r["scoring"]["co3_7"]
    lo, hi = co["zero"]["reading_interval_nm"]
    a.axvspan(lo, hi, color="#DEE9F2", label="Zakres zera")
    a.axhline(0, color=MUTED, lw=0.8)
    knots = {float(j["d_nm"]): float(j["j1_mJ_m2"]) for j in read_csv("co_bloemen.csv")}
    x = co["coefficients_J_m2"][0]["bracket_nm"]
    a.plot(x, [knots[d] for d in x], "o-", color=NAVY, label="Kalibracja")
    a.errorbar(
        [v["d_nm"] for v in co["coefficients_J_m2"]],
        [v["observation"] * 1e3 for v in co["coefficients_J_m2"]],
        xerr=0.05,
        yerr=0.05,
        fmt="^",
        color=RUST,
        capsize=3,
        label="Punkty kontrolne",
    )
    a.plot(
        [v["d_nm"] for v in co["coefficients_J_m2"]],
        [v["prediction"] * 1e3 for v in co["coefficients_J_m2"]],
        "o",
        color=TEAL,
        label="Prognoza",
    )
    a.set_ylim(-1.1, 0.69)
    a.legend(loc="lower right", frameon=True, framealpha=1, edgecolor="white")
    style(b, "B   Pętla  ·  Py/Ru(0,49)/Py", "Pole H [Oe]", "M / Mₛ")
    data = read_csv("fig1a_easy_axis.csv")
    for name, color, symbol, label in [
        ("decreasing_H", RUST, "^", "VSM, H maleje"),
        ("increasing_H", MUTED, "v", "VSM, H rośnie"),
    ]:
        branch = [x for x in data if x["branch"] == name]
        assert len(branch) == 21
        b.plot(
            [float(x["H_Oe"]) for x in branch],
            [float(x["M_over_Ms"]) for x in branch],
            symbol,
            mfc="white",
            mec=color,
            ms=5,
            label=label,
        )
    for name, color, ls in [("fdm", NAVY, "-"), ("fem", TEAL, "--")]:
        lane = r["lanes"][name + "-cpu"]
        for branch in ["decreasing_H", "increasing_H"]:
            rows = {v["h_Oe"]: v["predicted"] for v in lane["loop"] if v["branch"] == branch}
            rows[0.0] = lane["zero_field"][branch]
            segment = sorted(rows)
            b.plot(
                segment,
                [rows[h] for h in segment],
                ls,
                color=color,
                lw=1.6,
                label=name.upper() if branch == "decreasing_H" else None,
            )
    b.set_ylim(-1.14, 1.14)
    b.legend(loc="upper left")
    style(c, "C   VNA-FMR  ·  Py/Ru(1,48)/Py", "Pole H [Oe]", "Częstotliwość [GHz]")
    for name, color, symbol, label in [
        ("acoustic", NAVY, "o", "Akustyczny"),
        ("optic", TEAL, "s", "Optyczny"),
    ]:
        points = sorted(
            (m for m in r["lanes"]["fdm-cpu"]["modes"] if m["mode"] == name),
            key=lambda m: m["h_Oe"],
        )
        fields = [m["h_Oe"] for m in points]
        c.errorbar(
            fields,
            [m["observed_GHz"] for m in points],
            xerr=6.5,
            yerr=0.09,
            fmt=symbol,
            mfc="white",
            color=color,
            capsize=2,
            label=label + " · odczyt",
        )
        c.plot(
            fields,
            [m["predicted_GHz"] for m in points],
            color=color,
            lw=1.6,
            label=label + " · model",
        )
    c.margins(y=0.16)
    c.legend(loc="best")
    fig.savefig(ROOT / "comparison.png", dpi=172)
    plt.close(fig)


if __name__ == "__main__":
    main()
