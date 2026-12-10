"""Render intersections of actual Tet4 cells with the same oblique-to-grid offset plane."""
from itertools import combinations
from pathlib import Path
import sys
import matplotlib
matplotlib.use("Agg")
from matplotlib import pyplot as plt
from matplotlib.collections import PolyCollection
import numpy as np

root = Path(__file__).resolve().parent
plane = 0.37
limits = ((-11., 11.), (-7., 7.))


def polygons(points):
    # Each tetrahedron cut produces a triangle or a quadrilateral.
    values = points[:, :, 2] - plane
    active = (values.min(1) < 0) & (values.max(1) > 0)
    points, values = points[active], values[active]
    if (values == 0).any():
        raise ValueError("Plane through a grid node, change the offset.")
    output = [[] for _ in range(len(points))]
    for i,j in combinations(range(4), 2):
        sel = np.where((values[:,i] < 0) != (values[:,j] < 0))[0]
        t = values[sel,i]/(values[sel,i]-values[sel,j])
        hits = points[sel,i,:2] + t[:,None]*(points[sel,j,:2]-points[sel,i,:2])
        for cell, xy in zip(sel,hits,strict=True):
            output[cell].append(xy)
    for poly in output:
        pts = np.array(poly)
        assert len(pts) in (3,4)
        dx,dy = (pts-pts.mean(0)).T
        yield pts[np.argsort(np.arctan2(dy,dx))]


def plot(mode):
    data = np.load(root/("gyroid-47."+mode+".npz"))
    nodes, cells = data["nodes_m"]*1e9, data["tets"]
    wall = data["parts"] != int(data["air_part"])
    fig, ax = plt.subplots(figsize=(8.8,5.6))
    ax.set_position([0,0,1,1])
    ax.set(xlim=limits[0],ylim=limits[1],aspect="equal")
    ax.axis("off")
    for phase, fill, line, linewidth in [
        (False, "#eff5fb", "#849ebb", .37), (True, "#85d7c9", "#085b5d", .38)]:
        polys = list(polygons(nodes[cells[wall==phase]]))
        ax.add_collection(PolyCollection(polys,facecolors=fill,edgecolors=line,linewidths=linewidth))
    ax.plot([6.7,9.7],[-5.85]*2,linewidth=4.5,color="white",solid_capstyle="butt")
    ax.plot([6.7,9.7],[-5.85]*2,linewidth=2.9,color="#101f34",solid_capstyle="butt")
    ax.text(8.2,-5.45,"3 nm",ha="center",va="bottom",color="#101f34",fontsize=18,weight="bold",
            bbox=dict(facecolor="white",alpha=.94,pad=2,edgecolor="none"))
    fig.savefig(root/(mode+".png"),dpi=230)
    fig.savefig(root/(mode+"-preview.png"),dpi=70)
    plt.close(fig)


if __name__ == "__main__":
    for mode in sys.argv[1:]:
        plot(mode)
