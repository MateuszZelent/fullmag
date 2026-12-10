#!/usr/bin/env python3
"""Conformal 3D tetrahedra across two curved magnets and an air gap.

Run with Python, NumPy and Gmsh. Use --plot curved_mesh.png to draw an
optional measured cross-section with Matplotlib. All Gmsh lengths are in nm.
"""

from __future__ import annotations

import argparse
import math
import sys
from dataclasses import dataclass

import gmsh
import numpy as np

R0 = 40.0
T = 4.0
GAP = 4.0
LZ = 8.0
Z0 = -LZ / 2.0
R1 = R0 + T
R2 = R1 + GAP
R3 = R2 + T
ROUT = 60.0
H_COARSE = 3.0
H_LOCAL = 0.70
ANGLES_DEG = (29.0, 73.0, 137.0)
REGION_NAMES = ("ferro_inner", "air_gap", "ferro_outer", "outer_air")
REGION_COLORS = {
    "ferro_inner": (0.72, 0.20, 0.16, 0.80),
    "air_gap": (0.18, 0.55, 0.82, 0.82),
    "ferro_outer": (0.85, 0.35, 0.24, 0.80),
    "outer_air": (0.80, 0.83, 0.86, 0.42),
}


@dataclass
class MeshRun:
    name: str
    region_tets: dict[str, np.ndarray]
    signed_volumes: dict[str, np.ndarray]
    min_sicn: float
    p05_sicn: float
    node_count: int
    total_tets: int
    volume_tags: dict[str, int]
    interface_surface_counts: tuple[int, int, int]


def _annulus(ri: float, ro: float) -> int:
    outer = gmsh.model.occ.addCylinder(0.0, 0.0, Z0, 0.0, 0.0, LZ, ro)
    inner = gmsh.model.occ.addCylinder(0.0, 0.0, Z0, 0.0, 0.0, LZ, ri)
    out, _ = gmsh.model.occ.cut([(3, outer)], [(3, inner)], removeObject=True, removeTool=True)
    volumes = [tag for dim, tag in out if dim == 3]
    if len(volumes) != 1:
        raise RuntimeError(f"OCC annulus {ri:g}..{ro:g} nm produced volumes {volumes}")
    return volumes[0]


def _signed_tet_volumes(tets: np.ndarray) -> np.ndarray:
    a = tets[:, 1, :] - tets[:, 0, :]
    b = tets[:, 2, :] - tets[:, 0, :]
    c = tets[:, 3, :] - tets[:, 0, :]
    return np.einsum("ij,ij->i", a, np.cross(b, c)) / 6.0


def _model_and_mesh(name: str, profile: str) -> MeshRun:
    gmsh.clear()
    gmsh.model.add(name)
    gmsh.option.setNumber("General.Terminal", 0)
    gmsh.option.setNumber("General.NumThreads", 1)
    gmsh.option.setNumber("Mesh.Algorithm", 6)
    gmsh.option.setNumber("Mesh.Algorithm3D", 10)  # HXT tetrahedra
    gmsh.option.setNumber("Mesh.MaxNumThreads1D", 1)
    gmsh.option.setNumber("Mesh.MaxNumThreads2D", 1)
    gmsh.option.setNumber("Mesh.MaxNumThreads3D", 1)
    gmsh.option.setNumber("Mesh.ElementOrder", 1)
    gmsh.option.setNumber("Mesh.MeshSizeFromPoints", 0)
    gmsh.option.setNumber("Mesh.MeshSizeFromCurvature", 0)
    gmsh.option.setNumber("Mesh.MeshSizeExtendFromBoundary", 0)
    gmsh.option.setNumber("Mesh.MeshSizeMin", H_COARSE if profile == "coarse" else H_LOCAL)
    gmsh.option.setNumber("Mesh.MeshSizeMax", H_LOCAL if profile == "uniform" else H_COARSE)

    raw_volumes = [
        _annulus(R0, R1),
        _annulus(R1, R2),
        _annulus(R2, R3),
        _annulus(R3, ROUT),
    ]
    # Boolean fragmentation creates one conformal OCC interface per adjacent
    # annulus pair. It is the meshable geometry, not only coincident surfaces.
    output, _ = gmsh.model.occ.fragment(
        [(3, raw_volumes[0])],
        [(3, tag) for tag in raw_volumes[1:]],
        removeObject=True,
        removeTool=True,
    )
    gmsh.model.occ.synchronize()
    volume_tags = [tag for dim, tag in gmsh.model.getEntities(3) if dim == 3]
    if len(volume_tags) != 4:
        raise RuntimeError(f"expected four fragmented volumes, got {volume_tags}; output={output}")

    masses = [(gmsh.model.occ.getMass(3, tag), tag) for tag in volume_tags]
    masses.sort()
    expected_radii = ((R0, R1), (R1, R2), (R2, R3), (R3, ROUT))
    tagged: dict[str, int] = {}
    for (name_i, (ri, ro)), (_, tag) in zip(zip(REGION_NAMES, expected_radii), masses):
        expected = math.pi * (ro * ro - ri * ri) * LZ
        actual = gmsh.model.occ.getMass(3, tag)
        if not math.isclose(actual, expected, rel_tol=2e-8, abs_tol=1e-7):
            raise RuntimeError(
                f"volume classification failed for {name_i}: OCC={actual:g}, expected={expected:g}"
            )
        tagged[name_i] = tag

    def boundary_surfaces(tag: int) -> set[int]:
        return {s for dim, s in gmsh.model.getBoundary([(3, tag)], oriented=False, recursive=False) if dim == 2}

    common_ferro_gap = boundary_surfaces(tagged["ferro_inner"]) & boundary_surfaces(tagged["air_gap"])
    common_gap_ferro = boundary_surfaces(tagged["air_gap"]) & boundary_surfaces(tagged["ferro_outer"])
    common_outer_air = boundary_surfaces(tagged["ferro_outer"]) & boundary_surfaces(tagged["outer_air"])
    if not common_ferro_gap or not common_gap_ferro or not common_outer_air:
        raise RuntimeError(
            "fragment did not create shared OCC surfaces: "
            f"ferro/gap={common_ferro_gap}, gap/ferro={common_gap_ferro}, outer={common_outer_air}"
        )

    physical = {"ferro_inner": 1, "air_gap": 2, "ferro_outer": 3, "outer_air": 4}
    for region, marker in physical.items():
        gmsh.model.addPhysicalGroup(3, [tagged[region]], tag=marker)
        gmsh.model.setPhysicalName(3, marker, region)

    if profile == "step":
        field = gmsh.model.mesh.field.add("Cylinder")
        gmsh.model.mesh.field.setNumber(field, "VIn", H_LOCAL)
        gmsh.model.mesh.field.setNumber(field, "VOut", H_COARSE)
        gmsh.model.mesh.field.setNumber(field, "XCenter", 0.0)
        gmsh.model.mesh.field.setNumber(field, "YCenter", 0.0)
        gmsh.model.mesh.field.setNumber(field, "ZCenter", Z0)
        gmsh.model.mesh.field.setNumber(field, "XAxis", 0.0)
        gmsh.model.mesh.field.setNumber(field, "YAxis", 0.0)
        gmsh.model.mesh.field.setNumber(field, "ZAxis", LZ)
        gmsh.model.mesh.field.setNumber(field, "Radius", R3 + 1.0)
        gmsh.model.mesh.field.setAsBackgroundMesh(field)
    elif profile in ("ramp4", "ramp8"):
        width = 4.0 if profile == "ramp4" else 8.0
        # The same fine target inside both magnets and their gap. Grow only in outer air.
        slope = (H_COARSE - H_LOCAL) / width
        expression = f"{H_LOCAL} + {slope} * Max(0, Sqrt(x*x+y*y) - {R3})"
        field = gmsh.model.mesh.field.add("MathEval")
        gmsh.model.mesh.field.setString(field, "F", expression)
        gmsh.model.mesh.field.setAsBackgroundMesh(field)


    gmsh.model.mesh.generate(3)
    node_tags, node_xyz, _ = gmsh.model.mesh.getNodes()
    coordinates = np.asarray(node_xyz, dtype=float).reshape(-1, 3)
    tag_to_index = np.full(int(np.max(node_tags)) + 1, -1, dtype=np.int64)
    tag_to_index[np.asarray(node_tags, dtype=np.int64)] = np.arange(len(node_tags))

    region_tets: dict[str, np.ndarray] = {}
    signed_volumes: dict[str, np.ndarray] = {}
    all_element_tags: list[int] = []
    for region, volume_tag in tagged.items():
        element_types, element_tags, element_nodes = gmsh.model.mesh.getElements(3, volume_tag)
        region_blocks = []
        for element_type, tags, nodes in zip(element_types, element_tags, element_nodes):
            element_name, dimension, _, node_count, _, _ = gmsh.model.mesh.getElementProperties(int(element_type))
            if dimension != 3 or node_count != 4:
                raise RuntimeError(f"expected first-order tetrahedra; got {element_name} with {node_count} nodes")
            tags = np.asarray(tags, dtype=np.int64)
            node_ids = np.asarray(nodes, dtype=np.int64).reshape(-1, 4)
            indices = tag_to_index[node_ids]
            if np.any(indices < 0):
                raise RuntimeError("tetrahedron references a node absent from getNodes")
            block = coordinates[indices]
            region_blocks.append(block)
            all_element_tags.extend(tags.tolist())
        tets = np.concatenate(region_blocks, axis=0) if region_blocks else np.empty((0, 4, 3))
        if len(tets) == 0:
            raise RuntimeError(f"empty tetrahedral region {region}")
        region_tets[region] = tets
        signed_volumes[region] = _signed_tet_volumes(tets)

    qualities = np.asarray(gmsh.model.mesh.getElementQualities(all_element_tags, "minSICN"), dtype=float)
    return MeshRun(
        name=name,
        region_tets=region_tets,
        signed_volumes=signed_volumes,
        min_sicn=float(np.min(qualities)),
        p05_sicn=float(np.percentile(qualities, 5)),
        node_count=len(node_tags),
        total_tets=len(all_element_tags),
        volume_tags=tagged,
        interface_surface_counts=(
            len(common_ferro_gap),
            len(common_gap_ferro),
            len(common_outer_air),
        ),
    )


def _ray_tet_intervals(tets: np.ndarray, theta_deg: float) -> tuple[np.ndarray, np.ndarray, np.ndarray]:
    """Parametric intersections of one radial line segment with tetrahedra."""
    theta = math.radians(theta_deg)
    direction = np.array([math.cos(theta), math.sin(theta), 0.0])
    start = R0 * direction
    end = ROUT * direction
    line = end - start

    # A tetrahedron hit by the ray must intersect the segment AABB.
    lo_xyz = np.minimum(start, end) - 1e-8
    hi_xyz = np.maximum(start, end) + 1e-8
    intersects_box = np.all(
        (tets.min(axis=1) <= hi_xyz) & (tets.max(axis=1) >= lo_xyz), axis=1
    )
    tets = tets[intersects_box]
    edge_matrix = np.stack(
        (tets[:, 1] - tets[:, 0], tets[:, 2] - tets[:, 0], tets[:, 3] - tets[:, 0]),
        axis=-1,
    )
    inverse = np.linalg.inv(edge_matrix)
    start_local = np.einsum("nij,nj->ni", inverse, start - tets[:, 0])
    direction_local = np.einsum("nij,j->ni", inverse, line)
    lambda_start = np.column_stack((1.0 - start_local.sum(axis=1), start_local))
    lambda_rate = np.column_stack((-direction_local.sum(axis=1), direction_local))

    lo = np.zeros(len(tets))
    hi = np.ones(len(tets))
    possible = np.ones(len(tets), dtype=bool)
    bary_tol = 2.0e-11
    for j in range(4):
        value = lambda_start[:, j]
        rate = lambda_rate[:, j]
        positive = rate > 1e-14
        negative = rate < -1e-14
        stationary = ~(positive | negative)
        possible &= ~(stationary & (value < -bary_tol))
        lo[positive] = np.maximum(lo[positive], (-bary_tol - value[positive]) / rate[positive])
        hi[negative] = np.minimum(hi[negative], (-bary_tol - value[negative]) / rate[negative])
    lo = np.maximum(lo, 0.0)
    hi = np.minimum(hi, 1.0)
    valid = possible & (hi - lo > 1.0e-10)
    return lo[valid], hi[valid], np.linalg.norm(line) * (hi[valid] - lo[valid])


def _coverage(interval_lo: np.ndarray, interval_hi: np.ndarray) -> tuple[float, float, float, float]:
    if len(interval_lo) == 0:
        return 0.0, float("inf"), float("nan"), float("nan")
    order = np.argsort(interval_lo)
    lo = interval_lo[order]
    hi = interval_hi[order]
    covered = 0.0
    end = lo[0]
    largest_gap = 0.0
    for a, b in zip(lo, hi):
        if a > end:
            largest_gap = max(largest_gap, a - end)
            covered += b - a
            end = b
        elif b > end:
            covered += b - end
            end = b
    return covered * (ROUT - R0), largest_gap * (ROUT - R0), float(lo[0]), float(np.max(hi))


def _ray_report(run: MeshRun, theta_deg: float) -> dict[str, dict[str, float | int]]:
    result = {}
    expected_radii = {
        "ferro_inner": (R0, R1),
        "air_gap": (R1, R2),
        "ferro_outer": (R2, R3),
        "outer_air": (R3, ROUT),
    }
    for region in REGION_NAMES:
        lo, hi, lengths = _ray_tet_intervals(run.region_tets[region], theta_deg)
        coverage_nm, gap_nm, first_t, last_t = _coverage(lo, hi)
        actual_in = R0 + first_t * (ROUT - R0)
        actual_out = R0 + last_t * (ROUT - R0)
        expected_in, expected_out = expected_radii[region]
        cad_overlap = max(0.0, min(actual_out, expected_out) - max(actual_in, expected_in))
        result[region] = {
            "cells": int(len(lengths)),
            "max_chord_nm": float(np.max(lengths)) if len(lengths) else float("nan"),
            "coverage_nm": coverage_nm,
            "uncovered_nm": gap_nm,
            "actual_in_nm": actual_in,
            "actual_out_nm": actual_out,
            "cad_overlap_nm": cad_overlap,
            "cad_shortfall_nm": (expected_out - expected_in) - cad_overlap,
        }
    return result


def _plot_runs(coarse: MeshRun, fine: MeshRun, output: str) -> None:
    # Import and select Agg only on explicit request; ordinary runs do not need
    # Matplotlib or write any output file.
    import matplotlib

    matplotlib.use("Agg")
    import matplotlib.pyplot as plt
    from matplotlib.collections import PolyCollection
    from matplotlib.patches import Patch

    theta = math.radians(ANGLES_DEG[0])
    normal = np.array([math.cos(theta), math.sin(theta)])
    tangent = np.array([-normal[1], normal[0]])
    anchor = R1
    fig, axes = plt.subplots(1, 2, figsize=(12.2, 5.2), sharex=True, sharey=True)
    plot_bounds = (-7.0, 13.0, -8.0, 8.0)
    plane_tol = 1.0e-9
    edges = ((0, 1), (0, 2), (0, 3), (1, 2), (1, 3), (2, 3))
    xmin, xmax, ymin, ymax = plot_bounds
    local_corners = np.array(
        [[s, q] for s in (xmin, xmax) for q in (ymin, ymax)], dtype=float
    )
    world_corners = (
        (anchor + local_corners[:, 0, None]) * normal
        + local_corners[:, 1, None] * tangent
    )
    world_bounds = (
        float(np.min(world_corners[:, 0])),
        float(np.max(world_corners[:, 0])),
        float(np.min(world_corners[:, 1])),
        float(np.max(world_corners[:, 1])),
    )

    fine_title = {
        "ramp4": "Gradacja od 0,7 do 3 nm na odcinku 4 nm",
        "ramp8": "Gradacja od 0,7 do 3 nm na odcinku 8 nm",
        "step": "Lokalny krok 0,7 nm ze skokiem do 3 nm",
        "uniform": "Krok globalny 0,7 nm",
    }[fine.name]
    for ax, run, title in zip(axes, (coarse, fine), ("Krok globalny 3 nm", fine_title)):
        for region in REGION_NAMES:
            polygons = []
            tets = run.region_tets[region]
            # Cheap vectorized cut and local XY-bbox filter before the six-edge
            # plane-intersection loop. A selected tet can intersect the plot
            # even if its centroid is outside; its AABB must overlap the crop.
            zmin = np.min(tets[:, :, 2], axis=1)
            zmax = np.max(tets[:, :, 2], axis=1)
            txmin = np.min(tets[:, :, 0], axis=1)
            txmax = np.max(tets[:, :, 0], axis=1)
            tymin = np.min(tets[:, :, 1], axis=1)
            tymax = np.max(tets[:, :, 1], axis=1)
            bx0, bx1, by0, by1 = world_bounds
            mask = (
                (zmin <= plane_tol)
                & (zmax >= -plane_tol)
                & (txmax >= bx0)
                & (txmin <= bx1)
                & (tymax >= by0)
                & (tymin <= by1)
            )
            tets = tets[mask]
            for tet in tets:
                points = [p[:2] for p in tet if abs(p[2]) <= plane_tol]
                for i, j in edges:
                    zi, zj = tet[i, 2], tet[j, 2]
                    if min(zi, zj) < -plane_tol and max(zi, zj) > plane_tol:
                        alpha = -zi / (zj - zi)
                        points.append(tet[i, :2] + alpha * (tet[j, :2] - tet[i, :2]))
                unique = []
                for p in points:
                    if not any(np.linalg.norm(p - q) <= 1.0e-8 for q in unique):
                        unique.append(p)
                if len(unique) < 3:
                    continue
                xy = np.asarray(unique)
                local = np.column_stack((xy @ normal - anchor, xy @ tangent))
                if (
                    np.max(local[:, 0]) >= xmin
                    and np.min(local[:, 0]) <= xmax
                    and np.max(local[:, 1]) >= ymin
                    and np.min(local[:, 1]) <= ymax
                ):
                    center = np.mean(local, axis=0)
                    order = np.argsort(np.arctan2(local[:, 1] - center[1], local[:, 0] - center[0]))
                    polygons.append(local[order])
            if polygons:
                ax.add_collection(
                    PolyCollection(
                        polygons,
                        facecolors=[REGION_COLORS[region]],
                        edgecolors=(0.12, 0.15, 0.18, 0.62),
                        linewidths=0.28 if run is coarse else 0.18,
                    )
                )

        ax.annotate(
            "nᵣ",
            xy=(4.8, 0.0),
            xytext=(0.2, 0.0),
            arrowprops={"arrowstyle": "->", "color": "#18232b", "lw": 1.4},
            fontsize=10, va="center",
        )
        ax.set_title(title)
        ax.set_xlim(plot_bounds[:2])
        ax.set_ylim(plot_bounds[2:])
        ax.set_aspect("equal", adjustable="box")
        ax.grid(color="#888", alpha=0.16, linewidth=0.5)
        ax.set_xlabel("s [nm] — normalna, początek przy r=44 nm")
    axes[0].set_ylabel("q [nm] — kierunek styczny")
    legend_labels = {
        "ferro_inner": "ferromagnetyk 1",
        "air_gap": "szczelina powietrzna",
        "ferro_outer": "ferromagnetyk 2",
        "outer_air": "powietrze zewnętrzne",
    }
    legend = [
        Patch(facecolor=REGION_COLORS[name], edgecolor="#263238", label=legend_labels[name])
        for name in REGION_NAMES
    ]
    fig.legend(handles=legend, loc="lower center", ncol=4, frameon=False, bbox_to_anchor=(0.5, 0.04))
    fig.suptitle(
        f"Przekrój siatki tetraedrycznej przy z = 0, θ = {ANGLES_DEG[0]:g}°\n"
        "ferromagnetyk / szczelina powietrzna / ferromagnetyk",
        y=0.98,
    )
    fig.tight_layout(rect=(0.0, 0.13, 1.0, 0.90))
    fig.savefig(output, dpi=190, bbox_inches="tight")
    plt.close(fig)


def main() -> None:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--plot", metavar="PNG", help="zapisz przekrój rzeczywistych tetów do PNG (opcjonalnie)")
    parser.add_argument(
        "--profile", choices=("step", "ramp4", "ramp8", "uniform"), default="ramp8",
        help="size field used for comparison against the coarse mesh (default: ramp8)",
    )
    args = parser.parse_args()

    gmsh.initialize()
    gmsh.option.setNumber("General.Terminal", 0)
    try:
        print(f"Gmsh executable/module: {gmsh.__version__}; Python {sys.version.split()[0]}; NumPy {np.__version__}")
        print(
            f"OCC stack: r={R0:g}..{R1:g} nm ferro ({T:g} nm), "
            f"{R1:g}..{R2:g} nm air gap ({GAP:g} nm), "
            f"{R2:g}..{R3:g} nm ferro ({T:g} nm), outer air to r={ROUT:g} nm; Lz={LZ:g} nm"
        )
        coarse = _model_and_mesh("coarse_global_h3nm", "coarse")
        # Keep a copy of the plotted mesh before clearing the current Gmsh model.
        fine = _model_and_mesh(args.profile, args.profile)
        for run in (coarse, fine):
            print(
                f"{run.name}: nodes={run.node_count:,}, tets={run.total_tets:,}, "
                f"shared OCC interface faces Fe/gap, gap/Fe, Fe/air={run.interface_surface_counts}, "
                f"minSICN={run.min_sicn:.6g}, p05={run.p05_sicn:.6g}"
            )
            for region in REGION_NAMES:
                signed = run.signed_volumes[region]
                assert np.all(signed > 0) and run.min_sicn > 0 and run.p05_sicn >= 0.1
                print(
                    f"  {region}: tets={len(signed):,}, min signed volume={np.min(signed):.6g} nm^3, "
                    f"nonpositive={int(np.count_nonzero(signed <= 0.0))}"
                )

        print(
            f"ray test: theta={ANGLES_DEG} degrees, z=0, radial segment r={R0:g}..{ROUT:g} nm; "
            f"targets: ferro t/3={T/3:.6g} nm, gap w/4={GAP/4:.6g} nm"
        )
        max_by_region = {"ferro_inner": 0.0, "air_gap": 0.0, "ferro_outer": 0.0}
        for theta in ANGLES_DEG:
            coarse_ray = _ray_report(coarse, theta)
            fine_ray = _ray_report(fine, theta)
            print(f"theta={theta:g}° (normalna promieniowa, lokalny kierunek nieosiowy)")
            for region in REGION_NAMES:
                c = coarse_ray[region]
                f = fine_ray[region]
                print(
                    f"  {region}: cells coarse/fine={c['cells']}/{f['cells']}; "
                    f"max ray chord coarse/fine={c['max_chord_nm']:.4f}/{f['max_chord_nm']:.4f} nm; "
                    f"fine mesh r=[{f['actual_in_nm']:.4f},{f['actual_out_nm']:.4f}] nm, "
                    f"CAD overlap={f['cad_overlap_nm']:.4f} nm, "
                    f"CAD shortfall={f['cad_shortfall_nm']:.4f} nm, "
                    f"uncovered inside mesh interval={f['uncovered_nm']:.3g} nm"
                )
                if region in max_by_region:
                    required = 4 if region == "air_gap" else 3
                    assert f["cells"] >= required and f["uncovered_nm"] < 1e-6
                    assert f["cad_shortfall_nm"] < 0.02
                    max_by_region[region] = max(max_by_region[region], float(f["max_chord_nm"]))
        for region, target in (
            ("ferro_inner", T / 3.0),
            ("air_gap", GAP / 4.0),
            ("ferro_outer", T / 3.0),
        ):
            measured = max_by_region[region]
            assert measured <= target, (region, measured, target)
            print(
                f"fine worst over angles: {region} max chord={measured:.4f} nm, "
                f"target={target:.4f} nm, ratio={measured/target:.4f}"
            )

        if args.plot:
            _plot_runs(coarse, fine, args.plot)
            print(f"PNG saved: {args.plot}")
    finally:
        gmsh.finalize()


if __name__ == "__main__":
    main()
