"""Replot the digitized IEC series with its reading bounds. Requires Matplotlib."""
import json
from pathlib import Path
import matplotlib
matplotlib.use("Agg")
import matplotlib.pyplot as plt
from matplotlib.ticker import FuncFormatter
from matplotlib.lines import Line2D

root = Path(__file__).resolve().parent
points = json.loads((root / "ru-py-2007.json").read_text(encoding="utf-8"))["points"]
xs = [v["d_m"] * 1e9 for v in points]
ink, muted, grid = "#132D44", "#425D70", "#DDE6EB"
c1, c2 = "#005E8A", "#BF4C12"
plt.rcParams.update({"font.family": "DejaVu Sans", "font.size": 10, "text.color": ink,
                     "axes.labelcolor": ink, "ytick.color": muted, "xtick.color": muted,
                     "axes.edgecolor": grid, "axes.spines.top": False, "axes.spines.right": False})
fig = plt.figure(figsize=(12, 7.5), facecolor="white")
fig.text(.065, .94, "Sprzężenie międzywarstwowe w Py(30 nm) / Ru / Py(30 nm)",
         size=19, weight="bold", va="center")
fig.text(.066, .885, "27 grubości Ru  ·  temperatura pokojowa  ·  linie łączą węzły interpolacji liniowej",
         color=muted, size=11)
fig.legend(handles=[Line2D([], [], color=col, marker=m, lw=2, label=txt) for col, m, txt in
                    [(c1, "s", "J₁  biliniowe"), (c2, "o", "J₂  bikwadratowe")]],
           loc="center right", bbox_to_anchor=(.964, .885), ncol=2, frameon=False, handlelength=2.2)
for i, (rect, lim, ylim, ticks, title) in enumerate([
        ([.088,.282,.49,.492], (.408, .82), (-868,348), [.43,.46,.49,.55,.61,.67,.72,.78], "A    Cienka przekładka i zmiana znaku J₁"),
        ([.673,.282,.285,.492], (.81,2.85), (-170,30), [.86,1.28,1.65,2.01,2.34,2.79], "B    Grubsza przekładka")]):
    ax=fig.add_axes(rect)
    ax.set_title(title, loc="left", pad=15, fontsize=12, weight="bold")
    ax.grid(axis="y", color=grid, linewidth=.85)
    ax.set_axisbelow(True)
    ax.axhline(0, color=muted, lw=1.1)
    for k, col, marker in [("j1", c1, "s"), ("j2", c2, "o")]:
        ys=[v[k]*1e6 for v in points]
        ax.plot(xs, ys, color=col, marker=marker, markersize=5.8, lw=1.8,
                markeredgecolor="white", markeredgewidth=.65, zorder=4)
        for x,y,v in zip(xs, ys, points):
            if k+"_error" in v:
                ax.errorbar(x,y,yerr=v[k+"_error"]*1e6, color=col, fmt="none",
                            elinewidth=1., capsize=2.4, alpha=.77)
    ax.set(xlim=lim, ylim=ylim, xticks=ticks, xlabel="Grubość Ru  [nm]", ylabel="J  [µJ/m²]")
    ax.xaxis.set_major_formatter(FuncFormatter(lambda x, _: f"{x:.2f}".replace(".",",")))
    ax.tick_params(length=0, pad=6, labelsize=9)
    ax.xaxis.labelpad=10
    if i == 0:
        zero=xs[0]+(xs[1]-xs[0])*points[0]["j1"]/(points[0]["j1"]-points[1]["j1"])
        ax.annotate("Nominalne zero J₁\nok. 0,456 nm", xy=(zero,0), xytext=(.51,134),
                    color=c1, weight="bold", size=10,
                    arrowprops=dict(arrowstyle="->", color=c1, shrinkB=4))
        ax.annotate("−716 µJ/m²", (.58, -716), xytext=(.638, -772), color=c1, size=10,
                    arrowprops=dict(arrowstyle="->", color=c1, shrinkB=5))
    else:
        ax.annotate("−121 µJ/m²", (1.39,-121), xytext=(1.87,-147), color=c1, size=10,
                    arrowprops=dict(arrowstyle="->", color=c1, shrinkB=6))
fig.text(.065,.142,"Skale obu osi zmieniają się między panelami. Słupki opisują granice odczytu dostępne w tabeli.",size=10)
fig.text(.065,.104,"Położenie zera wynika z interpolacji. Dla punktu przy 0,46 nm przedział J₁ obejmuje zero.",size=10)
fig.text(.065,.05,"Źródło danych   Belmeguenai i in. (2007), Phys. Rev. B 76, 104414, rys. 1(b)   ·   DOI 10.1103/PhysRevB.76.104414",size=9,color=muted)
fig.savefig(root / "ru-py-2007.png", dpi=155)
