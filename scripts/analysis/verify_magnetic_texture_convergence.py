#!/usr/bin/env python3
"""Measure FDM and Tet4/P1 texture analysis errors on an analytic moving skyrmion.

This is an analysis discretization check. It does not execute an LLG solver.
"""
from __future__ import annotations

import argparse
import json
import math
from pathlib import Path
import resource
import time

import numpy as np

from fullmag.analysis.textures import TextureConfigV1, track_textures
from fullmag.analysis.textures.detectors import detect_textures
from fullmag.analysis.textures.sources import open_texture_frames_from_array
from fullmag.analysis.textures.support import cut_fem_p1_plane

DOMAIN_M = 56e-9
RADIUS_M = 12e-9
WALL_M = 3.5e-9
BASE_CENTER_M = (27.3e-9, 28.6e-9)
AMPLITUDE_M = 4e-9
OMEGA_RAD_S = 2 * math.pi / 4e-9
PHASE_RAD = math.pi / 4
H_LEVELS_M = (4e-9, 2e-9, 1e-9)
DT_LEVELS_S = (0.2e-9, 0.1e-9, 0.05e-9)
VELOCITY_ENDPOINT_S = 0.2e-9
CONFIG = TextureConfigV1(texture_family="skyrmion", max_cores=1)


def center_at(t: float) -> tuple[float, float]:
    return (BASE_CENTER_M[0] + AMPLITUDE_M * math.sin(OMEGA_RAD_S * t + PHASE_RAD),
            BASE_CENTER_M[1])


def velocity_at(t: float) -> float:
    return AMPLITUDE_M * OMEGA_RAD_S * math.cos(OMEGA_RAD_S * t + PHASE_RAD)


def analytic_field(x, y, center):
    """Unit Néel skyrmion with m_z=0 at the specified radius."""
    dx, dy = np.asarray(x) - center[0], np.asarray(y) - center[1]
    r = np.hypot(dx, dy)
    theta = 2 * np.arctan2(math.sinh(RADIUS_M / WALL_M), np.sinh(r / WALL_M))
    phi = np.arctan2(dy, dx)
    return np.stack((np.sin(theta) * np.cos(phi), np.sin(theta) * np.sin(phi), np.cos(theta)), axis=-1)


def tet_mesh(h: float):
    """Conforming six-Tet4 subdivision of each cell in a 4 nm slab."""
    n = round(DOMAIN_M / h)
    if n < 4 or not math.isclose(n * h, DOMAIN_M, rel_tol=1e-12):
        raise ValueError("Cell size must divide the domain")
    axis = np.linspace(0, DOMAIN_M, n + 1)
    zz, yy, xx = np.meshgrid([0.0, 4e-9], axis, axis, indexing="ij")
    nodes = np.column_stack((xx.ravel(), yy.ravel(), zz.ravel()))
    iy, ix = np.meshgrid(np.arange(n), np.arange(n), indexing="ij")
    base = (iy * (n + 1) + ix).ravel()
    layer = (n + 1) ** 2
    corners = np.column_stack([base, base + 1, base + n + 1, base + n + 2,
                               base + layer, base + layer + 1,
                               base + layer + n + 1, base + layer + n + 2])
    kuhn = np.asarray([(0, 1, 3, 7), (0, 1, 7, 5), (0, 2, 3, 7),
                       (0, 2, 7, 6), (0, 4, 5, 7), (0, 4, 7, 6)])
    return nodes, corners[:, kuhn].reshape(-1, 4)


def make_frames(backend: str, h: float, times: tuple[float, ...]):
    if backend == "fdm":
        n = round(DOMAIN_M / h)
        if n < 4 or not math.isclose(n * h, DOMAIN_M, rel_tol=1e-12):
            raise ValueError("Cell size must divide the domain")
        xy = (np.arange(n) + 0.5) * h
        x, y = np.meshgrid(xy, xy)
        fields = np.stack([analytic_field(x, y, center_at(t)) for t in times])
        return list(open_texture_frames_from_array(
            fields, cell_size_m=(h, h, 4e-9), times_s=times, time_kind="physical_s",
            object_id="analytic_skyrmion",
        ))
    if backend != "fem_p1":
        raise ValueError(f"Unknown backend {backend!r}")
    nodes, tets = tet_mesh(h)
    frames = []
    for i, t in enumerate(times):
        cut = cut_fem_p1_plane(
            nodes_xyz_m=nodes, elements=tets,
            nodal_magnetization=analytic_field(nodes[:, 0], nodes[:, 1], center_at(t)),
            fe_order=1, element_type="tet4", plane="xy", slice_coordinate_m=1.3e-9,
            object_id="analytic_skyrmion", sequence=i, source_time_s=t, time_kind="physical_s",
        )
        if cut.status != "ok":
            raise ValueError(f"FEM section failed {cut.status}: {cut.message}")
        frames.append(cut.frame)
    return frames


def spatial_row(backend: str, h: float) -> dict:
    frame = make_frames(backend, h, (0.0,))[0]
    result = detect_textures(frame, config=CONFIG)
    if len(result.detections) != 1:
        return {"h_m": h, "status": "detection_count_mismatch", "count": len(result.detections)}
    det = result.detections[0]
    if det.center_m is None or det.radius_m is None or result.q_total is None:
        return {"h_m": h, "status": "unidentified"}
    error = math.dist(det.center_m, center_at(0.0))
    radius_error = abs(det.radius_m - RADIUS_M) / RADIUS_M
    return {"h_m": h, "status": "measured", "texture_class": det.texture_class,
            "center_error_m": error, "center_error_in_h": error / h,
            "radius_relative_error": radius_error, "q": result.q_total,
            "q_absolute_error": abs(result.q_total + 1.0),
            "center_gate": error < 0.5 * h, "radius_gate": radius_error < 0.02,
            "class_gate": det.texture_class in ("neel_skyrmion", "skyrmion")}


def temporal_row(backend: str, dt: float, h: float = 2e-9) -> dict:
    t1 = VELOCITY_ENDPOINT_S
    t0 = t1 - dt
    frames = make_frames(backend, h, (t0, t1))
    result = track_textures(frames, config=CONFIG)
    samples = [s for s in result.tracks if s.detection_id is not None and s.velocity_m_s is not None]
    x0, x1 = center_at(t0)[0], center_at(t1)[0]
    secant = (x1 - x0) / dt
    instantaneous = velocity_at(t1)
    row = {"dt_s": dt, "h_m": h, "endpoint_s": t1, "analytic_secant_m_s": secant,
           "analytic_endpoint_velocity_m_s": instantaneous,
           "time_discretization_error_m_s": abs(secant - instantaneous)}
    if len(samples) != 1:
        return {**row, "status": "track_unidentified", "velocity_sample_count": len(samples)}
    vx, vy = samples[0].velocity_m_s
    return {**row, "status": "measured", "measured_velocity_m_s": [vx, vy],
            "spatial_velocity_error_m_s": math.hypot(vx - secant, vy),
            "endpoint_velocity_error_m_s": math.hypot(vx - instantaneous, vy)}


def run() -> dict:
    start = time.perf_counter()
    lanes = {}
    for backend in ("fdm", "fem_p1"):
        spatial = [spatial_row(backend, h) for h in H_LEVELS_M]
        temporal = [temporal_row(backend, dt) for dt in DT_LEVELS_S]
        measured = all(row["status"] == "measured" for row in spatial + temporal)
        fine_gates = measured and all(spatial[-1].get(k, False)
                                      for k in ("center_gate", "radius_gate", "class_gate"))
        all_spatial_gates = measured and all(
            all(row.get(k, False) for k in ("center_gate", "radius_gate", "class_gate"))
            and row["q_absolute_error"] < 1e-3 for row in spatial)
        spatial_errors_decrease = measured and all(
            b["center_error_m"] < a["center_error_m"]
            and b["radius_relative_error"] < a["radius_relative_error"]
            for a, b in zip(spatial, spatial[1:]))
        temporal_truncation_decreases = all(
            b["time_discretization_error_m_s"] < a["time_discretization_error_m_s"]
            for a, b in zip(temporal, temporal[1:]))
        measured_endpoint_errors_decrease = measured and all(
            b["endpoint_velocity_error_m_s"] < a["endpoint_velocity_error_m_s"]
            for a, b in zip(temporal, temporal[1:]))
        velocity_spatial_gate = measured and all(
            row["spatial_velocity_error_m_s"] < 0.05 for row in temporal)
        passed = (all_spatial_gates and spatial_errors_decrease and temporal_truncation_decreases
                  and measured_endpoint_errors_decrease and velocity_spatial_gate)
        lanes[backend] = {"spatial": spatial, "temporal": temporal,
                          "fine_spatial_gate": bool(fine_gates),
                          "all_spatial_gates": bool(all_spatial_gates),
                          "spatial_errors_decrease": bool(spatial_errors_decrease),
                          "analytic_time_truncation_decreases": temporal_truncation_decreases,
                          "measured_endpoint_errors_decrease": bool(measured_endpoint_errors_decrease),
                          "velocity_spatial_gate": bool(velocity_spatial_gate),
                          "analysis_checks_passed": bool(passed),
                          "solver_convergence_verified": False}
    return {"schema": "fullmag.magnetic_texture_convergence.v1",
            "scope": "analytic field sampling and causal tracking only",
            "lanes": lanes, "analysis_checks_passed": all(
                lane["analysis_checks_passed"] for lane in lanes.values()),
            "wall_time_s": time.perf_counter() - start,
            "peak_rss_native_units": resource.getrusage(resource.RUSAGE_SELF).ru_maxrss,
            "limitations": ["No LLG solver or GPU execution was measured.",
                            "The temporal truncation is a backward secant compared with endpoint velocity.",
                            "Spatial and temporal errors are reported separately."]}


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--output", type=Path, help="Write a new JSON file instead of stdout")
    args = parser.parse_args()
    report = run()
    payload = json.dumps(report, indent=2, allow_nan=False) + "\n"
    if args.output:
        with args.output.open("x", encoding="utf-8") as handle:
            handle.write(payload)
    else:
        print(payload, end="")
    return 0 if report["analysis_checks_passed"] else 1


if __name__ == "__main__":
    raise SystemExit(main())
