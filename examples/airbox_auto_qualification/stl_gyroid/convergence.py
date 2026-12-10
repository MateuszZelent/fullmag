"""Validate the larger-box comparison and plot the measured correction estimator."""
from pathlib import Path
import json
import numpy as np
import matplotlib
matplotlib.use("Agg")
from matplotlib import pyplot as plt

folder = Path(__file__).resolve().parent
data = json.loads((folder/"larger.json").read_text())
spectral = json.loads((folder/"galerkin.json").read_text())
assert data["sha256"] == spectral["sha256"]
sides = sorted(map(int,data["candidates"]))
assert sides == [80,120,160,200,240]
assert data["samples"] == {"wall":24,"channel":32,"control_wall":251,"control_channel":93}
coeff = np.load(folder/"box-corrections.npz")
estimate = []
for side in sides:
    r = data["candidates"][str(side)]
    assert all(s["converged"] for s in r["solver"].values())
    for name, row in r["roi"].items():
        shift = coeff[name+"_"+str(side)]-coeff[name+"_120"]
        rms = np.sqrt((shift**2).sum(axis=1).mean())
        assert abs(rms-row["delta_from_120_rms_Apm"]) < 1e-9
    estimate.append(r["roi"]["channel"]["estimated_Apm"])
    assert r["roi"]["channel"]["ratio"] < 1 if side >= 120 else r["roi"]["channel"]["ratio"] > 1
assert np.all(np.diff(estimate)<0.)
assert spectral["manufactured_max_error"] < 1.e-10
assert spectral["variants"]["13"]["120"]["channel"]["difference_to_FV_Apm"] < .51
limit = data["candidates"]["120"]["roi"]["channel"]["limit_Apm"]
fig, ax = plt.subplots(figsize=(8.3,5.05),layout="constrained")
ax.set_xlim(70,250)
ax.set_ylim(0,2100)
ax.set_xticks(sides)
ax.set_yticks([0,500,1000,1500,2000])
ax.yaxis.grid(True,color="#d9e3ec",linewidth=.8)
for key in ("right","top","left"):
    ax.spines[key].set_visible(False)
ax.spines["bottom"].set_color("#8597ab")
ax.tick_params(length=0,pad=7,colors="#465c71",labelsize=13)
ax.set_xlabel("Bok airboxa [nm]",labelpad=10,fontsize=15,color="#102139")
ax.set_ylabel("Oszacowanie błędu w kanałach [A/m]",labelpad=9,fontsize=14,color="#102139")
ax.axhline(limit,color="#b54225",linestyle=(0,(5,4)),linewidth=1.8)
ax.text(249,limit+55,"limit 1 576 A/m",ha="right",color="#b54225",fontsize=14,weight="bold")
ax.plot(sides,estimate,linewidth=2.6,color="#007a73")
for x,y in zip(sides,estimate,strict=True):
    color = "#b54225" if y > limit else "#007a73"
    ax.scatter(x,y,s=95,color=color,zorder=3,edgecolors="white",linewidths=1.3)
    ax.annotate(f"{y:,.0f}".replace(","," "),(x,y),xytext=(0,12),textcoords="offset points",
                ha="center",va="bottom",color=color,fontsize=14,weight="bold")
fig.savefig(folder/"airbox-convergence.png",dpi=220)
plt.close(fig)
print("PASS",sides,estimate,limit)
