"""Plot the independent 4 x 4 FDM reference and measured cancellation controls."""
import json
from pathlib import Path
import runpy

import matplotlib
matplotlib.use("Agg")
import matplotlib.pyplot as plt
from matplotlib.colors import LinearSegmentedColormap
from matplotlib.ticker import LogFormatterMathtext
import numpy as np


root = Path(__file__).resolve().parent
scene = runpy.run_path(str(root.parents[2] / "examples" / "rkky_ru_map.py"))
grid = scene["ru_map"]
points = scene["law"]["points"]
width = scene["w"]
centres = (np.arange(4) + 0.5) * width / 4 - width / 2
rows = [np.interp(centres, grid["x_m"], r) for r in grid["values_m"]]
d = np.array([np.interp(centres, grid["y_m"], col) for col in np.array(rows).T]).T
xp = [r["d_m"] for r in points]
assert xp[0] <= d.min() <= d.max() <= xp[-1]
j1, j2 = [np.interp(d, xp, [r[key] for r in points]) for key in ("j1", "j2")]

ink, muted, line = "#132D44", "#415D72", "#D5E1E9"
fig = plt.figure(figsize=(12.8, 8.6), facecolor="white")
fig.text(.055, .932, "Lokalna grubość Ru i sprzężenie międzywarstwowe",
         fontsize=21, weight="bold", color=ink)
fig.text(.056, .89, "Py(30 nm) / Ru / Py(30 nm)     •     syntetyczny profil grubości     •     środki 16 komórek FDM",
         fontsize=12, color=muted)
for i, (values, title, hue, fmt) in enumerate((
        (d * 1e9, "Grubość efektywna  [nm]", "#085B68", ".3f"),
        (j1 * 1e6, "J₁  [µJ/m²]", "#12467A", ".1f"),
        (j2 * 1e6, "J₂  [µJ/m²]", "#87300D", ".1f"))):
    ax = fig.add_axes([.055 + .319 * i, .448, .28, .36])
    palette = LinearSegmentedColormap.from_list("scale", [hue, "#F1F6F9"])
    image = ax.imshow(values, origin="lower", extent=[-10, 10, -10, 10],
                      cmap=palette, interpolation="none")
    ax.set_title(title, fontsize=14, pad=13, color=ink, weight="bold")
    ticks = [-10, -5, 0, 5, 10]
    ax.set_xticks(ticks)
    ax.set_yticks(ticks)
    ax.grid(color="white", linewidth=1)
    ax.tick_params(length=0, pad=5, colors=muted)
    ax.set_xlabel("x [nm]", color=muted)
    if i == 0:
        ax.set_ylabel("y [nm]", color=muted)
    for (r, c), v in np.ndenumerate(values):
        ax.text(centres[c]*1e9, centres[r]*1e9,
                format(v, fmt).replace(".", ",").replace("-", "−"),
                fontsize=11, ha="center", va="center",
                color="white" if image.norm(v) < .46 else ink)
    for spine in ax.spines.values():
        spine.set_visible(False)

fig.text(.055, .329, "Dwie równe połowy z przeciwnymi J₁", fontsize=16, color=ink, weight="bold")
fig.text(.055, .293, "Oddzielny test syntetyczny    •    J₁ = ±0,5 mJ/m²    •    J₂ = 0    •    kąt 60°    •    jeden krok RK4 równy 10⁻¹⁷ s",
         fontsize=11, color=muted)
receipt = json.loads((root / "wyniki-c03.json").read_text(encoding="utf-8"))
cases = {}
for group in receipt["tests"]:
    for entry in group["observations"]:
        if entry.startswith("C03 {"):
            sample = json.loads(entry[4:])
            if sample.get("case") == "J1":
                cases[sample["backend"], sample["device"]] = sample
assert len(cases) == 4 and receipt["passed"]
ax = fig.add_axes([.147, .093, .582, .164])
labels = []
for k, (engine, device) in enumerate([("fdm","cpu"), ("fdm","cuda"), ("fem","cpu"), ("fem","gpu")]):
    s = cases[engine, device]
    lo, hi = s["net_max"], s["local_peak"]
    assert 0 < lo < 1e-4 * hi
    labels.append(engine.upper() + ("  CPU" if device == "cpu" else "  GPU"))
    ax.plot([lo,hi], [k,k], color=line, lw=2.5)
    ax.scatter([lo,hi], [k,k], c=["#AD481A","#125879"], s=63, zorder=3)
ax.set_xscale("log")
ax.xaxis.set_major_formatter(LogFormatterMathtext())
ax.set_yticks(range(4), labels)
ax.set_ylim(3.55, -.55)
ax.set_xlabel("Zmiana znormalizowanej magnetyzacji", color=muted)
ax.tick_params(colors=muted, length=0, pad=6)
ax.grid(axis="x", color=line, linewidth=.7)
for spine in ax.spines.values():
    spine.set_visible(False)
fig.text(.757,.191, "●   Maksimum lokalne |Δm$_z$|", fontsize=11, color="#125879")
fig.text(.757,.146, "●   Norma średniej Δm", fontsize=11, color="#AD481A")
fig.text(.778,.118, "w warstwie", fontsize=11, color=muted)
fig.text(.055,.016,"Kalibracja do map powyżej    •    Belmeguenai i in., Phys. Rev. B 76, 104414 (2007), rys. 1(b). Każda mapa ma własną skalę barw.",
         fontsize=9.6, color=muted)
fig.savefig(root / "ru-c03.png", dpi=155)
