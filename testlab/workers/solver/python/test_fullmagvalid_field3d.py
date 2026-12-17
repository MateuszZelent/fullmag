"""Unit and integration tests for FullMagValid v4 3D spatial field comparator.

Uses only Python standard library (`unittest`, `struct`, `zlib`, `math`, `json`)
at top level so the entire suite runs unskipped under stdlib-only `/usr/bin/python3`
(Pre-flight Ruling P2-R3).
"""
from __future__ import annotations

import hashlib
import json
import math
import subprocess
import sys
import tempfile
import unittest
import zlib
import struct
from pathlib import Path
from typing import Sequence

from fullmagvalid_field3d import (
    Field3dComparisonResult,
    Field3dDataset,
    compare_field3d,
    euclidean_distance_transform_3d,
    load_fdm_zarr_dataset,
    load_fem_zarr_dataset,
    load_field3d_dataset,
    load_ovf2_dataset,
    load_zarr_dataset,
    render_midplane_error_slices,
)


def _vortex_like_field(
    x_rel: float,
    y_rel: float,
    z_rel: float,
    *,
    core_radius: float = 10.0e-9,
    polarity: float = 1.0,
    chirality: float = 1.0,
) -> tuple[float, float, float]:
    """Smooth C^infinity stereographic 3D vortex profile in centered coordinates."""
    r2 = x_rel * x_rel + y_rel * y_rel
    denom = r2 + core_radius * core_radius
    mx = chirality * (-2.0 * core_radius * y_rel) / denom
    my = chirality * (2.0 * core_radius * x_rel) / denom
    mz = polarity * (core_radius * core_radius - r2) / denom
    # Mild smooth z-twist proportional to r^2 so r=0 remains C^infinity
    twist = 0.04 * (z_rel / 2.5e-9) * (r2 / denom)
    cos_t = math.cos(twist)
    sin_t = math.sin(twist)
    rx = mx * cos_t - my * sin_t
    ry = mx * sin_t + my * cos_t
    norm = math.sqrt(rx * rx + ry * ry + mz * mz)
    return (rx / norm, ry / norm, mz / norm)


def write_synthetic_ovf2(
    path: Path,
    *,
    nodes: tuple[int, int, int],
    steps: tuple[float, float, float],
    origin: tuple[float, float, float] = (0.0, 0.0, 0.0),
    vectors: Sequence[Sequence[float]],
    fmt: str = "Binary 4",
    endian: str = "<",
    meshunit: str = "m",
    valuedim: int = 3,
    valuelabels: str = "m_x m_y m_z",
    valueunits: str = "1 1 1",
    include_minmax: bool = True,
    include_base: bool = True,
) -> Path:
    nx, ny, nz = nodes
    dx, dy, dz = steps
    ox, oy, oz = origin
    unit_scale = {"m": 1.0, "nm": 1.0e-9}[meshunit]
    inv = 1.0 / unit_scale

    header = [
        "# OOMMF OVF 2.0",
        "# Segment count: 1",
        "# Begin: Segment",
        "# Begin: Header",
        "# Title: m",
        "# meshtype: rectangular",
        f"# meshunit: {meshunit}",
    ]
    if include_minmax:
        header.extend(
            [
                f"# xmin: {ox * inv:.17g}",
                f"# ymin: {oy * inv:.17g}",
                f"# zmin: {oz * inv:.17g}",
                f"# xmax: {(ox + nx * dx) * inv:.17g}",
                f"# ymax: {(oy + ny * dy) * inv:.17g}",
                f"# zmax: {(oz + nz * dz) * inv:.17g}",
            ]
        )
    if include_base:
        header.extend(
            [
                f"# xbase: {(ox + 0.5 * dx) * inv:.17g}",
                f"# ybase: {(oy + 0.5 * dy) * inv:.17g}",
                f"# zbase: {(oz + 0.5 * dz) * inv:.17g}",
            ]
        )
    header.extend(
        [
            f"# valuedim: {valuedim}",
            f"# valuelabels: {valuelabels}",
            f"# valueunits: {valueunits}",
            f"# xnodes: {nx}",
            f"# ynodes: {ny}",
            f"# znodes: {nz}",
            f"# xstepsize: {dx * inv:.17g}",
            f"# ystepsize: {dy * inv:.17g}",
            f"# zstepsize: {dz * inv:.17g}",
            "# End: Header",
            f"# Begin: Data {fmt}",
            "",
        ]
    )
    header_bytes = "\n".join(header).encode("utf-8")
    total = nx * ny * nz
    assert len(vectors) == total

    if fmt == "Binary 4":
        flat = [1234567.0]
        for vec in vectors:
            flat.extend(float(c) for c in vec)
        body = struct.pack(f"{endian}{len(flat)}f", *flat)
    elif fmt == "Binary 8":
        flat = [123456789012345.0]
        for vec in vectors:
            flat.extend(float(c) for c in vec)
        body = struct.pack(f"{endian}{len(flat)}d", *flat)
    elif fmt == "Text":
        lines = [" ".join(f"{float(c):.17g}" for c in vec) for vec in vectors]
        body = ("\n".join(lines) + "\n").encode("utf-8")
    else:
        raise ValueError(f"Unsupported OVF test format {fmt!r}")

    trailer = f"\n# End: Data {fmt}\n# End: Segment\n".encode("utf-8")
    path.parent.mkdir(parents=True, exist_ok=True)
    path.write_bytes(header_bytes + body + trailer)
    return path


def write_synthetic_vortex_ovf(
    path: Path,
    *,
    origin: tuple[float, float, float] = (0.0, 0.0, 0.0),
    spans: tuple[float, float, float] = (40.0e-9, 20.0e-9, 5.0e-9),
    nodes: tuple[int, int, int] = (40, 20, 5),
    polarity: float = 1.0,
    chirality: float = 1.0,
) -> Path:
    nx, ny, nz = nodes
    lx, ly, lz = spans
    dx, dy, dz = lx / nx, ly / ny, lz / nz
    cx = origin[0] + 0.5 * lx
    cy = origin[1] + 0.5 * ly
    cz = origin[2] + 0.5 * lz
    vecs: list[tuple[float, float, float]] = []
    for iz in range(nz):
        z = origin[2] + (iz + 0.5) * dz
        for iy in range(ny):
            y = origin[1] + (iy + 0.5) * dy
            for ix in range(nx):
                x = origin[0] + (ix + 0.5) * dx
                vecs.append(
                    _vortex_like_field(
                        x - cx,
                        y - cy,
                        z - cz,
                        polarity=polarity,
                        chirality=chirality,
                    )
                )
    return write_synthetic_ovf2(
        path,
        nodes=nodes,
        steps=(dx, dy, dz),
        origin=origin,
        vectors=vecs,
        fmt="Binary 8",
    )


def _compute_mesh_v2_fingerprint(mesh_doc: dict) -> str:
    payload = {
        "nodes": [[float(c) for c in pt] for pt in mesh_doc["nodes"]],
        "cells": {
            "types": [str(t) for t in mesh_doc["cells"]["types"]],
            "offsets": [int(x) for x in mesh_doc["cells"]["offsets"]],
            "nodes": [int(x) for x in mesh_doc["cells"]["nodes"]],
            "global_ordinals": [int(x) for x in mesh_doc["cells"].get("global_ordinals", [])],
            "mesh_parts": [str(p) for p in mesh_doc["cells"].get("mesh_parts", [])],
        },
        "element_markers": [int(m) for m in mesh_doc["element_markers"]],
        "facets": {
            "types": [],
            "roles": [],
            "offsets": [0],
            "nodes": [],
            "global_ordinals": [],
        },
        "boundary_markers": [],
        "periodic_boundary_pairs": [],
        "periodic_node_pairs": [],
    }
    enc = json.dumps(payload, separators=(",", ":"), ensure_ascii=False, allow_nan=False)
    return "sha256:" + hashlib.sha256(
        b"fullmag:fem-mesh-topology-fingerprint:v2" + enc.encode("utf-8")
    ).hexdigest()


def write_synthetic_fem_with_airbox(
    scratch_dir: Path,
    *,
    center: tuple[float, float, float] = (0.0, 0.0, 0.0),
    spans: tuple[float, float, float] = (40.0e-9, 20.0e-9, 5.0e-9),
    subdivisions: tuple[int, int, int] = (20, 10, 2),
    airbox_padding: float = 3.0,
    cell_family: str = "tet4",
    polarity: float = 1.0,
    chirality: float = 1.0,
    airbox_fill: tuple[float, float, float] = (0.0, 0.0, 0.0),
    dmi_dind: float = 0.0,
) -> Path:
    """Create a structured magnetic FEM mesh centered at `center` surrounded by marker=0 Airbox elements."""
    stage_dir = scratch_dir / "stage_0000"
    stage_dir.mkdir(parents=True, exist_ok=True)
    nx, ny, nz = subdivisions
    lx, ly, lz = spans
    dx, dy, dz = lx / nx, ly / ny, lz / nz
    x0 = center[0] - 0.5 * lx
    y0 = center[1] - 0.5 * ly
    z0 = center[2] - 0.5 * lz

    nodes: list[list[float]] = []
    node_idx_map: dict[tuple[int, int, int], int] = {}
    for iz in range(nz + 1):
        for iy in range(ny + 1):
            for ix in range(nx + 1):
                node_idx_map[(ix, iy, iz)] = len(nodes)
                nodes.append([x0 + ix * dx, y0 + iy * dy, z0 + iz * dz])

    cell_types: list[str] = []
    cell_offsets: list[int] = [0]
    cell_nodes: list[int] = []
    mesh_parts: list[str] = []
    element_markers: list[int] = []

    def add_cell(ct: str, verts: Sequence[int], marker: int, part: str) -> None:
        cell_types.append(ct)
        cell_nodes.extend(int(v) for v in verts)
        cell_offsets.append(len(cell_nodes))
        element_markers.append(marker)
        mesh_parts.append(part)

    # Subdivide each hex cell of the magnetic body into 5 tet4 or 2 prism6 elements
    for iz in range(nz):
        for iy in range(ny):
            for ix in range(nx):
                v000 = node_idx_map[(ix, iy, iz)]
                v100 = node_idx_map[(ix + 1, iy, iz)]
                v110 = node_idx_map[(ix + 1, iy + 1, iz)]
                v010 = node_idx_map[(ix, iy + 1, iz)]
                v001 = node_idx_map[(ix, iy, iz + 1)]
                v101 = node_idx_map[(ix + 1, iy, iz + 1)]
                v111 = node_idx_map[(ix + 1, iy + 1, iz + 1)]
                v011 = node_idx_map[(ix, iy + 1, iz + 1)]
                if cell_family == "prism6":
                    add_cell("prism6", [v000, v100, v110, v001, v101, v111], 1, "magnetic")
                    add_cell("prism6", [v000, v110, v010, v001, v111, v011], 1, "magnetic")
                else:
                    # Kuhn 5-tet decomposition
                    add_cell("tet4", [v000, v100, v010, v001], 1, "magnetic")
                    add_cell("tet4", [v100, v110, v010, v111], 1, "magnetic")
                    add_cell("tet4", [v100, v010, v001, v111], 1, "magnetic")
                    add_cell("tet4", [v100, v001, v101, v111], 1, "magnetic")
                    add_cell("tet4", [v010, v001, v111, v011], 1, "magnetic")

    mag_node_count = len(nodes)

    # Add surrounding far-airbox vertices and marker=0 Airbox tetrahedra
    pad_x = airbox_padding * lx
    pad_y = airbox_padding * ly
    pad_z = airbox_padding * lz
    air_apex_indices: list[int] = []
    for ax, ay, az in (
        (center[0] + pad_x, center[1], center[2]),
        (center[0] - pad_x, center[1], center[2]),
        (center[0], center[1] + pad_y, center[2]),
        (center[0], center[1] - pad_y, center[2]),
        (center[0], center[1], center[2] + pad_z),
        (center[0], center[1], center[2] - pad_z),
    ):
        air_apex_indices.append(len(nodes))
        nodes.append([ax, ay, az])

    # Connect boundary triangles of magnetic box to airbox apices with marker=0
    b0 = node_idx_map[(0, 0, 0)]
    b1 = node_idx_map[(nx, 0, 0)]
    b2 = node_idx_map[(0, ny, 0)]
    b3 = node_idx_map[(0, 0, nz)]
    add_cell("tet4", [b0, b1, b2, air_apex_indices[5]], 0, "far_air")
    add_cell("tet4", [b0, b1, b3, air_apex_indices[3]], 0, "far_air")
    add_cell("tet4", [b0, b2, b3, air_apex_indices[1]], 0, "far_air")
    # Purely detached/far airbox tet using only airbox nodes
    add_cell(
        "tet4",
        [air_apex_indices[0], air_apex_indices[2], air_apex_indices[4], air_apex_indices[5]],
        0,
        "far_air",
    )

    n_elems = len(element_markers)
    mesh_doc = {
        "mesh_name": "synthetic_fem_with_airbox",
        "nodes": nodes,
        "cells": {
            "types": cell_types,
            "offsets": cell_offsets,
            "nodes": cell_nodes,
            "global_ordinals": list(range(n_elems)),
            "mesh_parts": mesh_parts,
        },
        "element_markers": element_markers,
        "facets": {"types": [], "roles": [], "offsets": [0], "nodes": [], "global_ordinals": []},
        "boundary_markers": [],
        "periodic_boundary_pairs": [],
        "periodic_node_pairs": [],
        "region_ms_by_marker": {"0": 0.0, "1": 8.0e5},
    }
    fp = _compute_mesh_v2_fingerprint(mesh_doc)
    mesh_doc["topology_fingerprint"] = fp
    (stage_dir / "fem_mesh_ir.json").write_text(json.dumps(mesh_doc, indent=2) + "\n", encoding="utf-8")

    metadata = {
        "status": "completed",
        "mesh": {
            "topology_fingerprint": fp,
            "node_count": len(nodes),
            "element_count": n_elems,
        },
        "artifact_layout": {
            "backend": "fem",
            "fe_order": 1,
            "topology_fingerprint": fp,
            "n_nodes": len(nodes),
            "n_elements": n_elems,
        },
        "execution_plan": {
            "backend_plan": {
                "kind": "fem",
                "material": {
                    "saturation_magnetisation": 8.0e5,
                    "interfacial_dmi": dmi_dind,
                },
            }
        },
    }
    art_dir = stage_dir / "artifacts"
    art_dir.mkdir(parents=True, exist_ok=True)
    (art_dir / "metadata.json").write_text(json.dumps(metadata, indent=2) + "\n", encoding="utf-8")

    # Nodal magnetization: unit vortex on magnetic nodes, airbox_fill on pure airbox nodes
    nodal_vecs: list[tuple[float, float, float]] = []
    for idx, (px, py, pz) in enumerate(nodes):
        if idx < mag_node_count:
            nodal_vecs.append(
                _vortex_like_field(
                    px - center[0],
                    py - center[1],
                    pz - center[2],
                    polarity=polarity,
                    chirality=chirality,
                )
            )
        else:
            nodal_vecs.append(airbox_fill)

    m_zarr = art_dir / "fields" / "m.zarr"
    m_zarr.mkdir(parents=True, exist_ok=True)
    (m_zarr / ".zattrs").write_text(
        json.dumps(
            {
                "observable": "m",
                "unit": "1",
                "axes": ["sample", "component", "cell"],
                "component_order": ["x", "y", "z"],
                "storage_layout": "soa_component_major",
                "sample_index_file": "samples.csv",
            }
        ),
        encoding="utf-8",
    )
    (m_zarr / ".zarray").write_text(
        json.dumps(
            {
                "zarr_format": 2,
                "shape": [1, 3, len(nodes)],
                "chunks": [1, 3, len(nodes)],
                "dtype": "<f8",
                "compressor": {"id": "zlib", "level": 6},
                "filters": None,
                "order": "C",
                "dimension_separator": ".",
            }
        ),
        encoding="utf-8",
    )
    xs = [v[0] for v in nodal_vecs]
    ys = [v[1] for v in nodal_vecs]
    zs = [v[2] for v in nodal_vecs]
    raw_bytes = struct.pack(f"<{3 * len(nodes)}d", *(xs + ys + zs))
    (m_zarr / "0.0.0").write_bytes(zlib.compress(raw_bytes, level=6))
    (m_zarr / "samples.csv").write_text(
        f"sample,step,time,chunk_key,dtype,scalar_bytes,cell_count\n0,5,1e-9,0.0.0,<f8,8,{len(nodes)}\n",
        encoding="utf-8",
    )
    return scratch_dir


def make_shifted_domain_wall_pair(
    *,
    shift_nm: float = 1.2,
    rim_perturbation: float = 0.35,
) -> tuple[Field3dDataset, Field3dDataset]:
    """Build candidate and reference disk datasets with a Bloch domain wall shifted along +x
    and staircase perturbation localized to the outer 1-cell rim of the disk.
    """
    nx, ny, nz = 60, 60, 1
    dx = dy = 1.0e-9
    dz = 4.0e-9
    radius = 28.0e-9
    delta_w = 4.5e-9
    shift_m = shift_nm * 1.0e-9

    def build_disk(wall_x_m: float, perturb: float, origin_offset: float) -> Field3dDataset:
        cx = origin_offset + 0.5 * nx * dx
        cy = origin_offset + 0.5 * ny * dy
        vecs: list[tuple[float, float, float]] = []
        active: list[bool] = []
        for iz in range(nz):
            for iy in range(ny):
                y = origin_offset + (iy + 0.5) * dy - cy
                for ix in range(nx):
                    x = origin_offset + (ix + 0.5) * dx - cx
                    r = math.hypot(x, y)
                    if r > radius:
                        vecs.append((0.0, 0.0, 0.0))
                        active.append(False)
                        continue
                    u = (x - wall_x_m) / delta_w
                    mz = math.tanh(u)
                    my = 1.0 / math.cosh(u)
                    mx = 0.0
                    # Add staircase demag artifact strictly on the outer 1.2*h rim
                    if perturb != 0.0 and r >= radius - 1.25 * dx:
                        angle = math.atan2(y, x)
                        mx = perturb * math.cos(3.0 * angle)
                        rem = max(0.0, 1.0 - mx * mx)
                        scale = math.sqrt(rem / max(1.0e-30, my * my + mz * mz))
                        my *= scale
                        mz *= scale
                    norm = math.sqrt(mx * mx + my * my + mz * mz)
                    vecs.append((mx / norm, my / norm, mz / norm))
                    active.append(True)
        return Field3dDataset.from_regular_grid(
            grid_nodes=(nx, ny, nz),
            cell_size_m=(dx, dy, dz),
            origin_m=(origin_offset, origin_offset, 0.0),
            values=vecs,
            active_mask=active,
            quantity="m",
            kind="fdm",
        )

    cand = build_disk(wall_x_m=shift_m, perturb=rim_perturbation, origin_offset=-30.0e-9)
    ref = build_disk(wall_x_m=0.0, perturb=0.0, origin_offset=0.0)
    return cand, ref


def _neel_skyrmion_vector(x: float, y: float, r_sk: float = 9.0e-9, w_sk: float = 3.2e-9) -> tuple[float, float, float]:
    """Néel skyrmion centered at (0, 0) with core m_z = -1, background m_z = +1 -> Q = -1."""
    r = math.hypot(x, y)
    # Smooth 2*atan profile so theta(0) = pi (mz = -1) and theta(inf) = 0 (mz = +1)
    theta = 2.0 * math.atan(math.exp((r_sk - r) / w_sk)) if r < 80.0e-9 else 0.0
    # Wait: at r = 0, 2*atan(exp(r_sk/w_sk)) is slightly < pi unless pinned smoothly;
    # use exact radial profile theta(r) = pi * (1 - tanh(r / r_sk)) or standard Belavin-Polyakov r-profile:
    # Belavin-Polyakov Q = -1 on R^2: m = (2*R*x/(r^2+R^2), 2*R*y/(r^2+R^2), (r^2-R^2)/(r^2+R^2))
    # Compactified smoothly inside disk so boundary is uniform +z:
    u = r / r_sk
    theta = math.pi * math.exp(-0.7 * u * u)
    sin_t = math.sin(theta)
    cos_t = math.cos(theta)
    if r < 1.0e-18:
        return (0.0, 0.0, -1.0)
    mx = sin_t * (x / r)
    my = sin_t * (y / r)
    mz = cos_t
    return (mx, my, mz)


class TestFullmagvalidField3d(unittest.TestCase):
    def setUp(self) -> None:
        self._tmp = tempfile.TemporaryDirectory(prefix="fmv_field3d_test_")
        self.tmp_path = Path(self._tmp.name)

    def tearDown(self) -> None:
        self._tmp.cleanup()

    def test_explicit_stage_map_rejects_missing_ambiguous_and_unsafe_paths(self) -> None:
        from fullmagvalid_field3d import _resolve_stage_dir

        scratch = self.tmp_path / "scratch"
        (scratch / "stage_0000").mkdir(parents=True)
        (scratch / "stage_0001").mkdir()
        (scratch / "stage_0002_relax").mkdir()
        # A legacy suffix may identify a stage only if the harness supplied no map.
        self.assertEqual(_resolve_stage_dir(scratch, "relax"), scratch / "stage_0002_relax")
        index = scratch / "fullmagvalid_stages.json"
        def write(stages: list[dict[str, str]]) -> None:
            index.write_text(json.dumps({"schema": "fullmagvalid.stages.v1", "stages": stages}))

        first = {"stage_id": "relax", "directory": "stage_0000"}
        write([first])
        self.assertEqual(_resolve_stage_dir(scratch, "relax"), scratch / "stage_0000")
        with self.assertRaises(FileNotFoundError):
            _resolve_stage_dir(scratch, "stage_0001")
        write([first, {"stage_id": "relax", "directory": "stage_0001"}])
        with self.assertRaises(ValueError):
            _resolve_stage_dir(scratch, "relax")
        for directory in ("../scratch/stage_0001", "/tmp", "stage_0001", "stage_0000/../stage_0001"):
            write([dict(first, directory=directory)])
            with self.subTest(directory=directory), self.assertRaises(ValueError):
                _resolve_stage_dir(scratch, "relax")
        index.write_text("invalid")
        with self.assertRaises(ValueError):
            _resolve_stage_dir(scratch, "relax")

    def test_ovf2_readers_binary4_binary8_text_and_world_bounds(self) -> None:
        nodes = (4, 3, 2)
        steps = (2.0e-9, 2.5e-9, 3.0e-9)
        origin = (-4.0e-9, -3.75e-9, -3.0e-9)
        vecs: list[tuple[float, float, float]] = []
        for iz in range(nodes[2]):
            for iy in range(nodes[1]):
                for ix in range(nodes[0]):
                    if ix == 0 and iy == 0:
                        vecs.append((0.0, 0.0, 0.0))
                    else:
                        ang = 0.2 * ix + 0.3 * iy + 0.1 * iz
                        vecs.append((math.cos(ang), math.sin(ang), 0.0))

        for fmt, endian, unit in (
            ("Binary 4", "<", "m"),
            ("Binary 4", ">", "nm"),
            ("Binary 8", "<", "m"),
            ("Binary 8", ">", "nm"),
            ("Text", "<", "nm"),
        ):
            with self.subTest(fmt=fmt, endian=endian, unit=unit):
                ovf_file = write_synthetic_ovf2(
                    self.tmp_path / f"sample_{fmt.replace(' ', '_')}_{endian}_{unit}.ovf",
                    nodes=nodes,
                    steps=steps,
                    origin=origin,
                    vectors=vecs,
                    fmt=fmt,
                    endian=endian,
                    meshunit=unit,
                )
                ds = load_ovf2_dataset(ovf_file)
                self.assertEqual(ds.grid_nodes, nodes)
                for got, exp in zip(ds.origin_m, origin):
                    self.assertAlmostEqual(got, exp, delta=1.0e-20)
                for got, exp in zip(ds.cell_size_m, steps):
                    self.assertAlmostEqual(got, exp, delta=1.0e-20)
                self.assertEqual(sum(1 for a in ds.active_mask if a), 22)

        # Fail-closed on truncated binary payload
        bad_ovf = self.tmp_path / "truncated.ovf"
        good_bytes = (self.tmp_path / "sample_Binary_4_<_m.ovf").read_bytes()
        bad_ovf.write_bytes(good_bytes[:-40])
        with self.assertRaises(ValueError):
            load_ovf2_dataset(bad_ovf)

    def test_terminal_magnetization_takes_precedence_over_sampled_frames(self) -> None:
        scratch = write_synthetic_fem_with_airbox(
            self.tmp_path / "fem_terminal", center=(0.0, 0.0, 0.0), subdivisions=(4, 3, 1)
        )
        sampled = load_fem_zarr_dataset(scratch)
        terminal = [(0.0, 1.0, 0.0)] * len(sampled.values)
        self.assertNotEqual(sampled.values, tuple(terminal))
        artifacts = scratch / "stage_0000" / "artifacts"
        final = artifacts / "m_final.json"
        final.write_text(json.dumps({"values": terminal}))
        self.assertEqual(load_fem_zarr_dataset(scratch).values, tuple(terminal))
        self.assertEqual(load_fem_zarr_dataset(scratch, quantity="magnetization").values, tuple(terminal))
        # An explicitly requested Zarr reference still selects the recorded frames.
        explicit = load_fem_zarr_dataset(
            artifacts / "fields" / "m.zarr", fem_mesh_ir_path=artifacts.parent / "fem_mesh_ir.json"
        )
        self.assertEqual(explicit.values, sampled.values)
        with self.assertRaises(FileNotFoundError):
            load_fem_zarr_dataset(scratch, quantity="B_demag")
        for invalid in ("invalid", '{"values":[[0,1]]}', '{"values":[[0,1,1e999]]}'):
            final.write_text(invalid)
            with self.subTest(invalid=invalid), self.assertRaises(ValueError):
                load_fem_zarr_dataset(scratch)

    def test_fem_zarr_topology_fingerprint_and_metadata_crosscheck(self) -> None:
        fem_scratch = write_synthetic_fem_with_airbox(
            self.tmp_path / "fem_valid",
            center=(0.0, 0.0, 0.0),
            subdivisions=(4, 3, 1),
        )
        ds = load_fem_zarr_dataset(fem_scratch)
        self.assertEqual(ds.kind, "fem")

        # Corrupt topology_fingerprint in metadata.json -> must fail closed
        meta_path = fem_scratch / "stage_0000" / "artifacts" / "metadata.json"
        meta_orig = json.loads(meta_path.read_text(encoding="utf-8"))

        bad_fp_meta = json.loads(json.dumps(meta_orig))
        bad_fp_meta["mesh"]["topology_fingerprint"] = "sha256:" + "a" * 64
        bad_fp_meta["artifact_layout"]["topology_fingerprint"] = "sha256:" + "a" * 64
        meta_path.write_text(json.dumps(bad_fp_meta), encoding="utf-8")
        with self.assertRaises((ValueError, RuntimeError)):
            load_fem_zarr_dataset(fem_scratch)

        # Corrupt n_nodes in metadata.json -> must fail closed
        bad_nodes_meta = json.loads(json.dumps(meta_orig))
        bad_nodes_meta["artifact_layout"]["n_nodes"] += 1
        meta_path.write_text(json.dumps(bad_nodes_meta), encoding="utf-8")
        with self.assertRaises((ValueError, RuntimeError)):
            load_fem_zarr_dataset(fem_scratch)

    def test_affine_world_alignment_and_airbox_excision(self) -> None:
        # OVF anchored at [0, 40nm] x [0, 20nm] x [0, 5nm] with a vortex-like profile
        ovf_path = write_synthetic_vortex_ovf(
            self.tmp_path / "ref.ovf",
            origin=(0.0, 0.0, 0.0),
            spans=(40.0e-9, 20.0e-9, 5.0e-9),
            nodes=(40, 20, 5),
        )
        for family in ("tet4", "prism6"):
            with self.subTest(cell_family=family):
                # FEM mesh centered at [-20nm, +20nm] x [-10nm, +10nm] x [-2.5nm, +2.5nm]
                # PLUS surrounding non-magnetic Airbox elements (element_markers == 0)
                fem_scratch = write_synthetic_fem_with_airbox(
                    self.tmp_path / f"fem_scratch_{family}",
                    center=(0.0, 0.0, 0.0),
                    spans=(40.0e-9, 20.0e-9, 5.0e-9),
                    subdivisions=(28, 14, 4),
                    airbox_padding=3.0,
                    cell_family=family,
                    airbox_fill=(0.0, 0.0, 0.0),
                )
                res: Field3dComparisonResult = compare_field3d(
                    load_fem_zarr_dataset(fem_scratch),
                    load_ovf2_dataset(ovf_path),
                    invariance="none",
                )
                self.assertGreater(res.volume_overlap_ratio, 0.999)
                self.assertLess(res.rel_l2_global, 1.5e-2)
                self.assertLess(res.rel_l2_interior, 5.0e-3)
                self.assertLess(res.linf_interior, 1.5e-2)
                self.assertLess(res.max_unit_norm_defect, 1.0e-12)

        # Span mismatch > 1e-13 m must raise ValueError fail-closed
        mismatched_ovf = write_synthetic_vortex_ovf(
            self.tmp_path / "ref_mismatch.ovf",
            origin=(0.0, 0.0, 0.0),
            spans=(40.0e-9 + 5.0e-12, 20.0e-9, 5.0e-9),
            nodes=(40, 20, 5),
        )
        with self.assertRaises(ValueError):
            compare_field3d(
                load_fem_zarr_dataset(self.tmp_path / "fem_scratch_tet4"),
                load_ovf2_dataset(mismatched_ovf),
                invariance="none",
            )

    def test_p2_tet10_and_pyramid5_hex8_fem_quadrature(self) -> None:
        # Smooth 3D profile without point singularity at (0,0) over a 10nm x 10nm x 5nm box
        def smooth_vec(px: float, py: float, pz: float) -> tuple[float, float, float]:
            ax = 0.16 * (px / 5.0e-9) + 0.08 * (pz / 2.5e-9)
            ay = 0.14 * (py / 5.0e-9) - 0.06 * (px / 5.0e-9)
            mz = math.cos(ax) * math.cos(ay)
            mx = math.sin(ax) * math.cos(ay)
            my = math.sin(ay)
            n = math.sqrt(mx * mx + my * my + mz * mz)
            return (mx / n, my / n, mz / n)

        nx, ny, nz = 20, 20, 10
        dx, dy, dz = 10.0e-9 / nx, 10.0e-9 / ny, 5.0e-9 / nz
        ovf_vecs = [
            smooth_vec((ix + 0.5) * dx - 5.0e-9, (iy + 0.5) * dy - 5.0e-9, (iz + 0.5) * dz - 2.5e-9)
            for iz in range(nz)
            for iy in range(ny)
            for ix in range(nx)
        ]
        ovf_path = write_synthetic_ovf2(
            self.tmp_path / "ref_small.ovf",
            nodes=(nx, ny, nz),
            steps=(dx, dy, dz),
            origin=(0.0, 0.0, 0.0),
            vectors=ovf_vecs,
            fmt="Binary 8",
        )
        ref_ds = load_ovf2_dataset(ovf_path)

        # Build a mixed hex8 + pyramid5 magnetic mesh centered at (0, 0, 0)
        hx, hy = 5.0e-9, 5.0e-9
        nodes = [
            [-hx, -hy, -2.5e-9],
            [hx, -hy, -2.5e-9],
            [hx, hy, -2.5e-9],
            [-hx, hy, -2.5e-9],
            [-hx, -hy, 0.0],
            [hx, -hy, 0.0],
            [hx, hy, 0.0],
            [-hx, hy, 0.0],
            [-hx, -hy, 2.5e-9],
            [hx, -hy, 2.5e-9],
            [hx, hy, 2.5e-9],
            [-hx, hy, 2.5e-9],
            [0.0, 0.0, 1.25e-9],
        ]
        types = ["hex8", "pyramid5", "pyramid5", "pyramid5", "pyramid5", "pyramid5", "pyramid5"]
        conn = [
            0, 1, 2, 3, 4, 5, 6, 7,
            4, 5, 6, 7, 12,
            8, 9, 10, 11, 12,
            4, 5, 9, 8, 12,
            5, 6, 10, 9, 12,
            6, 7, 11, 10, 12,
            7, 4, 8, 11, 12,
        ]
        offsets = [0, 8, 13, 18, 23, 28, 33, 38]
        nodal_vals = [smooth_vec(p[0], p[1], p[2]) for p in nodes]
        mixed_ds = Field3dDataset.from_fem_mesh(
            nodes_m=[(p[0], p[1], p[2]) for p in nodes],
            cell_types=types,
            cell_offsets=offsets,
            cell_nodes=conn,
            element_markers=[1] * 7,
            values=nodal_vals,
            fe_order=1,
        )
        res_mixed = compare_field3d(mixed_ds, ref_ds, invariance="none")
        self.assertGreater(res_mixed.volume_overlap_ratio, 0.999)
        self.assertLess(res_mixed.rel_l2_global, 3.0e-2)

        # P2 tet10 single-cube (5 tet10 elements) reproduces quadratic profile to high precision
        tet4_list = [
            (0, 1, 3, 4),
            (1, 2, 3, 6),
            (1, 3, 4, 6),
            (1, 4, 5, 6),
            (3, 4, 6, 7),
        ]
        cube_corners = [
            (-hx, -hy, -2.5e-9),
            (hx, -hy, -2.5e-9),
            (hx, hy, -2.5e-9),
            (-hx, hy, -2.5e-9),
            (-hx, -hy, 2.5e-9),
            (hx, -hy, 2.5e-9),
            (hx, hy, 2.5e-9),
            (-hx, hy, 2.5e-9),
        ]
        p2_nodes = list(cube_corners)
        edge_mid_map: dict[tuple[int, int], int] = {}

        def get_mid(a: int, b: int) -> int:
            key = (min(a, b), max(a, b))
            if key not in edge_mid_map:
                pa, pb = p2_nodes[a], p2_nodes[b]
                edge_mid_map[key] = len(p2_nodes)
                p2_nodes.append((0.5 * (pa[0] + pb[0]), 0.5 * (pa[1] + pb[1]), 0.5 * (pa[2] + pb[2])))
            return edge_mid_map[key]

        tet10_conn: list[int] = []
        tet10_offsets = [0]
        for v0, v1, v2, v3 in tet4_list:
            elem10 = [
                v0,
                v1,
                v2,
                v3,
                get_mid(v0, v1),
                get_mid(v1, v2),
                get_mid(v0, v2),
                get_mid(v0, v3),
                get_mid(v1, v3),
                get_mid(v2, v3),
            ]
            tet10_conn.extend(elem10)
            tet10_offsets.append(len(tet10_conn))

        p2_vals = [smooth_vec(p[0], p[1], p[2]) for p in p2_nodes]
        p2_ds = Field3dDataset.from_fem_mesh(
            nodes_m=p2_nodes,
            cell_types=["tet10"] * len(tet4_list),
            cell_offsets=tet10_offsets,
            cell_nodes=tet10_conn,
            element_markers=[1] * len(tet4_list),
            values=p2_vals,
            fe_order=2,
        )
        res_p2 = compare_field3d(p2_ds, ref_ds, invariance="none")
        self.assertGreater(res_p2.volume_overlap_ratio, 0.999)
        self.assertLess(res_p2.rel_l2_global, 5.0e-3)
        self.assertLess(res_p2.rel_l2_global, 0.25 * res_mixed.rel_l2_global)

    def test_multiresolution_fdm_zarr_voxel_intersection_averaging(self) -> None:
        # Reference OVF: 20 x 10 x 2 on [0, 40nm] x [0, 20nm] x [0, 4nm]
        ovf_path = write_synthetic_vortex_ovf(
            self.tmp_path / "ovf_coarse.ovf",
            origin=(0.0, 0.0, 0.0),
            spans=(40.0e-9, 20.0e-9, 4.0e-9),
            nodes=(20, 10, 2),
        )
        # Candidate FDM Zarr: 40 x 20 x 4 centered at [-20nm..20nm] x [-10nm..10nm] x [-2nm..2nm]
        fdm_stage = self.tmp_path / "fdm_fine_scratch" / "stage_0000"
        art_dir = fdm_stage / "artifacts"
        m_zarr = art_dir / "fields" / "m.zarr"
        m_zarr.mkdir(parents=True, exist_ok=True)

        nx, ny, nz = 40, 20, 4
        dx, dy, dz = 1.0e-9, 1.0e-9, 1.0e-9
        ox, oy, oz = -20.0e-9, -10.0e-9, -2.0e-9
        vecs: list[tuple[float, float, float]] = []
        for iz in range(nz):
            z = oz + (iz + 0.5) * dz
            for iy in range(ny):
                y = oy + (iy + 0.5) * dy
                for ix in range(nx):
                    x = ox + (ix + 0.5) * dx
                    vecs.append(_vortex_like_field(x, y, z))

        meta = {
            "status": "completed",
            "artifact_layout": {
                "backend": "fdm",
                "origin_m": [ox, oy, oz],
                "grid_cells": [nx, ny, nz],
                "cell_size": [dx, dy, dz],
                "total_cell_count": nx * ny * nz,
                "active_mask_present": False,
                "active_mask": None,
                "active_cell_count": nx * ny * nz,
            },
        }
        (art_dir / "metadata.json").write_text(json.dumps(meta), encoding="utf-8")
        (m_zarr / ".zattrs").write_text(
            json.dumps(
                {
                    "observable": "m",
                    "unit": "1",
                    "axes": ["sample", "component", "cell"],
                    "component_order": ["x", "y", "z"],
                    "storage_layout": "soa_component_major",
                    "sample_index_file": "samples.csv",
                }
            ),
            encoding="utf-8",
        )
        n_cells = nx * ny * nz
        (m_zarr / ".zarray").write_text(
            json.dumps(
                {
                    "zarr_format": 2,
                    "shape": [1, 3, n_cells],
                    "chunks": [1, 3, n_cells],
                    "dtype": "<f4",
                    "compressor": None,
                    "filters": None,
                    "order": "C",
                    "dimension_separator": ".",
                }
            ),
            encoding="utf-8",
        )
        xs = [v[0] for v in vecs]
        ys = [v[1] for v in vecs]
        zs = [v[2] for v in vecs]
        (m_zarr / "0.0.0").write_bytes(struct.pack(f"<{3 * n_cells}f", *(xs + ys + zs)))
        (m_zarr / "samples.csv").write_text(
            f"sample,step,time,chunk_key,dtype,scalar_bytes,cell_count\n0,2,1e-9,0.0.0,<f4,4,{n_cells}\n",
            encoding="utf-8",
        )

        fdm_ds = load_fdm_zarr_dataset(self.tmp_path / "fdm_fine_scratch")
        ovf_ds = load_ovf2_dataset(ovf_path)
        res = compare_field3d(fdm_ds, ovf_ds, invariance="none")
        self.assertAlmostEqual(res.volume_overlap_ratio, 1.0, places=12)
        self.assertLess(res.rel_l2_global, 8.0e-3)
        self.assertLess(res.rel_l2_interior, 5.0e-3)

        # Final state can differ from the last scheduled field snapshot.
        terminal = [(0.0, 0.0, 1.0)] * n_cells
        (art_dir / "m_final.json").write_text(json.dumps({"values": terminal}))
        self.assertEqual(load_fdm_zarr_dataset(art_dir.parent).values, tuple(terminal))
        with self.assertRaises(FileNotFoundError):
            load_fdm_zarr_dataset(art_dir.parent, quantity="B_demag")

    def test_pure_stdlib_3d_felzenszwalb_huttenlocher_edt_exact(self) -> None:
        nx, ny, nz = 9, 8, 5
        sx, sy, sz = 1.5, 2.0, 3.25
        mask: list[bool] = []
        zero_sites: list[tuple[int, int, int]] = []
        for iz in range(nz):
            for iy in range(ny):
                for ix in range(nx):
                    is_fg = not (
                        (ix == 0)
                        or (iy == ny - 1 and ix > 5)
                        or (ix == 4 and iy == 3 and iz == 2)
                    )
                    mask.append(is_fg)
                    if not is_fg:
                        zero_sites.append((ix, iy, iz))

        got = euclidean_distance_transform_3d(
            mask,
            grid_nodes=(nx, ny, nz),
            sampling=(sx, sy, sz),
            force_pure_python=True,
        )
        self.assertEqual(len(got), nx * ny * nz)
        for iz in range(nz):
            for iy in range(ny):
                for ix in range(nx):
                    idx = (iz * ny + iy) * nx + ix
                    expected = min(
                        math.sqrt(
                            (sx * (ix - zx)) ** 2
                            + (sy * (iy - zy)) ** 2
                            + (sz * (iz - zz)) ** 2
                        )
                        for zx, zy, zz in zero_sites
                    )
                    self.assertAlmostEqual(got[idx], expected, places=12)

    def test_staircase_boundary_split_and_collective_shift_invariance(self) -> None:
        # Domain wall shifted by 1.2 nm along +x and with staircase artifacts on outer disk rim
        cand, ref = make_shifted_domain_wall_pair(shift_nm=1.2, rim_perturbation=0.35)
        res = compare_field3d(cand, ref, invariance="collective_shift", interior_margin_cells=2.0)
        self.assertLess(abs(res.core_shift_nm - 1.2), 0.15)
        self.assertGreater(res.linf_global, 0.25)  # Rim staircase error captured globally
        self.assertLess(res.linf_interior, 1.0e-2)  # Interior after shift alignment is clean
        self.assertLess(res.rel_l2_interior, 1.0e-2)
        self.assertGreater(res.rel_l2_boundary, 0.05)

    def test_skyrmion_topological_charge_and_collective_shift(self) -> None:
        nx, ny, nz = 64, 64, 1
        dx = dy = 1.0e-9
        dz = 2.0e-9
        shift_x, shift_y = 1.6e-9, -1.2e-9  # 2.0 nm shift

        def make_skyrmion_ds(cx_shift: float, cy_shift: float) -> Field3dDataset:
            cx = 0.5 * nx * dx + cx_shift
            cy = 0.5 * ny * dy + cy_shift
            vecs: list[tuple[float, float, float]] = []
            for _iz in range(nz):
                for iy in range(ny):
                    y = (iy + 0.5) * dy - cy
                    for ix in range(nx):
                        x = (ix + 0.5) * dx - cx
                        vecs.append(_neel_skyrmion_vector(x, y))
            return Field3dDataset.from_regular_grid(
                grid_nodes=(nx, ny, nz),
                cell_size_m=(dx, dy, dz),
                origin_m=(0.0, 0.0, 0.0),
                values=vecs,
                quantity="m",
                kind="ovf2",
            )

        cand = make_skyrmion_ds(shift_x, shift_y)
        ref = make_skyrmion_ds(0.0, 0.0)
        res = compare_field3d(cand, ref, invariance="collective_shift", interior_margin_cells=2.0)
        self.assertAlmostEqual(res.skyrmion_charge_q, -1.0, delta=0.04)
        self.assertLess(res.skyrmion_charge_err, 0.01)
        self.assertAlmostEqual(res.core_shift_nm, 2.0, delta=0.15)
        self.assertLess(res.rel_l2_interior, 1.5e-2)

    def test_discrete_group_zero_mean_gauge_and_u1_complex_phase_invariances(self) -> None:
        # 1. discrete_group: opposite vortex polarity & chirality matches when DMI is inactive,
        #    and raises ValueError fail-closed when DMI is active.
        ovf_ref = load_ovf2_dataset(
            write_synthetic_vortex_ovf(
                self.tmp_path / "vortex_p_pos.ovf",
                nodes=(20, 10, 2),
                polarity=1.0,
                chirality=1.0,
            )
        )
        ovf_flipped = load_ovf2_dataset(
            write_synthetic_vortex_ovf(
                self.tmp_path / "vortex_p_neg.ovf",
                nodes=(20, 10, 2),
                polarity=-1.0,
                chirality=-1.0,
            )
        )
        res_none = compare_field3d(ovf_flipped, ovf_ref, invariance="none")
        self.assertGreater(res_none.rel_l2_global, 1.0)

        res_disc = compare_field3d(ovf_flipped, ovf_ref, invariance="discrete_group")
        self.assertLess(res_disc.rel_l2_global, 1.0e-12)
        self.assertLess(res_disc.linf_global, 1.0e-12)

        # True 2D C-state mirror chirality across y = y_c: m_cand(x, y) = (m_x(x, -y), -m_y(x, -y), m_z(x, -y))
        c_nx, c_ny, c_nz = 20, 10, 1
        c_dx, c_dy, c_dz = 2.0e-9, 2.0e-9, 3.0e-9
        c_ref_vecs: list[tuple[float, float, float]] = []
        c_mir_vecs: list[tuple[float, float, float]] = []
        for _iz in range(c_nz):
            for iy in range(c_ny):
                y = (iy + 0.5) * c_dy - 10.0e-9
                for ix in range(c_nx):
                    x = (ix + 0.5) * c_dx - 20.0e-9
                    psi_plus = 0.45 * (x / 20.0e-9) + 0.25 * (y / 10.0e-9)
                    psi_mir = -0.45 * (x / 20.0e-9) + 0.25 * (y / 10.0e-9)
                    c_ref_vecs.append((math.cos(psi_plus), math.sin(psi_plus), 0.0))
                    c_mir_vecs.append((math.cos(psi_mir), math.sin(psi_mir), 0.0))
        ds_c_ref = Field3dDataset.from_regular_grid(
            grid_nodes=(c_nx, c_ny, c_nz),
            cell_size_m=(c_dx, c_dy, c_dz),
            origin_m=(0.0, 0.0, 0.0),
            values=c_ref_vecs,
        )
        ds_c_mir = Field3dDataset.from_regular_grid(
            grid_nodes=(c_nx, c_ny, c_nz),
            cell_size_m=(c_dx, c_dy, c_dz),
            origin_m=(-20.0e-9, -10.0e-9, -1.5e-9),
            values=c_mir_vecs,
        )
        self.assertGreater(compare_field3d(ds_c_mir, ds_c_ref, invariance="none").rel_l2_global, 0.3)
        self.assertLess(
            compare_field3d(ds_c_mir, ds_c_ref, invariance="discrete_group").rel_l2_global,
            1.0e-12,
        )

        with self.assertRaises(ValueError):
            compare_field3d(ovf_flipped, ovf_ref, invariance="discrete_group", dmi_active=True)

        # Also detect DMI active directly from FEM metadata.json (`interfacial_dmi != 0`)
        fem_dmi_scratch = write_synthetic_fem_with_airbox(
            self.tmp_path / "fem_dmi_active",
            subdivisions=(10, 5, 1),
            polarity=-1.0,
            dmi_dind=1.5e-3,
        )
        fem_dmi_ds = load_fem_zarr_dataset(fem_dmi_scratch)
        self.assertTrue(fem_dmi_ds.dmi_active)
        with self.assertRaises(ValueError):
            compare_field3d(fem_dmi_ds, ovf_ref, invariance="discrete_group")

        # 2. zero_mean_gauge: scalar magnetostatic potential phi shifted by constant gauge offset C0
        nx, ny, nz = 12, 10, 4
        dx = dy = dz = 2.0e-9
        phi_ref: list[tuple[float, ...]] = []
        phi_cand: list[tuple[float, ...]] = []
        for iz in range(nz):
            for iy in range(ny):
                for ix in range(nx):
                    val = 0.5 * math.sin(0.3 * ix) * math.cos(0.4 * iy) + 0.1 * iz
                    phi_ref.append((val,))
                    phi_cand.append((val + 37.25,))
        ds_phi_ref = Field3dDataset.from_regular_grid(
            grid_nodes=(nx, ny, nz),
            cell_size_m=(dx, dy, dz),
            origin_m=(0.0, 0.0, 0.0),
            values=phi_ref,
            quantity="phi_m",
            kind="ovf2",
        )
        ds_phi_cand = Field3dDataset.from_regular_grid(
            grid_nodes=(nx, ny, nz),
            cell_size_m=(dx, dy, dz),
            origin_m=(-12.0e-9, -10.0e-9, -4.0e-9),
            values=phi_cand,
            quantity="phi_m",
            kind="fdm",
        )
        res_gauge = compare_field3d(ds_phi_cand, ds_phi_ref, invariance="zero_mean_gauge")
        self.assertLess(res_gauge.rel_l2_global, 1.0e-12)
        self.assertLess(res_gauge.linf_global, 1.0e-12)

        # 3. u1_complex_phase: complex eigenmode rotated by global U(1) phase e^{i * alpha}
        alpha = 1.937
        rot = complex(math.cos(alpha), math.sin(alpha))
        psi_ref: list[tuple[complex, ...]] = []
        psi_cand: list[tuple[complex, ...]] = []
        for iz in range(nz):
            for iy in range(ny):
                for ix in range(nx):
                    kx = 0.25 * ix + 0.15 * iy
                    p0 = complex(math.cos(kx), 0.5 * math.sin(kx))
                    p1 = complex(-0.4 * math.sin(kx), math.cos(kx))
                    p2 = complex(0.05 * iz, -0.02 * ix)
                    psi_ref.append((p0, p1, p2))
                    psi_cand.append((rot * p0, rot * p1, rot * p2))
        ds_psi_ref = Field3dDataset.from_regular_grid(
            grid_nodes=(nx, ny, nz),
            cell_size_m=(dx, dy, dz),
            origin_m=(0.0, 0.0, 0.0),
            values=psi_ref,
            quantity="eigenmode_0",
            kind="fdm",
            is_complex=True,
        )
        ds_psi_cand = Field3dDataset.from_regular_grid(
            grid_nodes=(nx, ny, nz),
            cell_size_m=(dx, dy, dz),
            origin_m=(0.0, 0.0, 0.0),
            values=psi_cand,
            quantity="eigenmode_0",
            kind="fdm",
            is_complex=True,
        )
        res_u1 = compare_field3d(ds_psi_cand, ds_psi_ref, invariance="u1_complex_phase")
        self.assertLess(res_u1.rel_l2_global, 1.0e-12)
        self.assertLess(res_u1.linf_global, 1.0e-12)

    def test_cli_writes_lightweight_json_per_assertion_and_valid_png_slices_under_500kib(self) -> None:
        ovf_path = write_synthetic_vortex_ovf(
            self.tmp_path / "cli_ref.ovf",
            origin=(0.0, 0.0, 0.0),
            spans=(40.0e-9, 20.0e-9, 5.0e-9),
            nodes=(40, 20, 5),
        )
        fem_scratch = write_synthetic_fem_with_airbox(
            self.tmp_path / "cli_fem_scratch",
            center=(0.0, 0.0, 0.0),
            spans=(40.0e-9, 20.0e-9, 5.0e-9),
            subdivisions=(16, 8, 2),
        )
        out_dir = self.tmp_path / "cli_out"
        spec = {
            "assertions": [
                {
                    "assertion_id": "f3d_strict",
                    "kind": "field3d.close",
                    "quantity": "m",
                    "invariance": "none",
                    "interior_margin_cells": 2.0,
                },
                {
                    "assertion_id": "f3d_discrete",
                    "kind": "field3d.close",
                    "quantity": "m",
                    "invariance": "discrete_group",
                    "interior_margin_cells": 1.0,
                },
            ]
        }
        py_dir = str(Path(__file__).resolve().parent)
        proc = subprocess.run(
            [
                sys.executable,
                "-B",
                "-m",
                "fullmagvalid_field3d",
                "--candidate-scratch",
                str(fem_scratch),
                "--reference",
                str(ovf_path),
                "--spec-json",
                json.dumps(spec),
                "--out-dir",
                str(out_dir),
            ],
            env={"PATH": "/usr/bin:/bin", "PYTHONPATH": py_dir},
            capture_output=True,
            text=True,
            check=False,
        )
        self.assertEqual(proc.returncode, 0, msg=f"CLI failed: {proc.stderr}")

        json_path = out_dir / "field3d_comparison.json"
        slice_paths = [
            out_dir / "field3d_slice_xy.png",
            out_dir / "field3d_slice_xz.png",
            out_dir / "field3d_slice_yz.png",
        ]
        self.assertTrue(json_path.is_file())
        for sp in slice_paths:
            self.assertTrue(sp.is_file(), f"Missing PNG slice {sp}")

        total_bytes = json_path.stat().st_size + sum(sp.stat().st_size for sp in slice_paths)
        self.assertLess(total_bytes, 500 * 1024, f"Artifacts exceeded 500 KiB: {total_bytes} bytes")

        report = json.loads(json_path.read_text(encoding="utf-8"))
        required_keys = (
            "rel_l2_global",
            "linf_global",
            "rel_l2_interior",
            "linf_interior",
            "rel_l2_boundary",
            "core_shift_nm",
            "skyrmion_charge_q",
            "skyrmion_charge_err",
            "max_unit_norm_defect",
            "volume_overlap_ratio",
        )
        for key in required_keys:
            self.assertIn(key, report)
            self.assertIsInstance(report[key], (int, float))
            self.assertTrue(math.isfinite(report[key]))

        self.assertIn("by_assertion", report)
        self.assertIn("f3d_strict", report["by_assertion"])
        self.assertIn("f3d_discrete", report["by_assertion"])
        for aid in ("f3d_strict", "f3d_discrete"):
            for key in required_keys:
                self.assertIn(key, report["by_assertion"][aid])

        # Verify every PNG slice has RFC-compliant signature, IHDR, CRC32s, zlib IDAT, and IEND
        for sp in slice_paths:
            raw = sp.read_bytes()
            self.assertEqual(raw[:8], b"\x89PNG\r\n\x1a\n")
            pos = 8
            seen_chunks: list[bytes] = []
            idat_payload = bytearray()
            width = height = color_type = 0
            while pos < len(raw):
                length = struct.unpack(">I", raw[pos : pos + 4])[0]
                ctype = raw[pos + 4 : pos + 8]
                cdata = raw[pos + 8 : pos + 8 + length]
                crc_got = struct.unpack(">I", raw[pos + 8 + length : pos + 12 + length])[0]
                crc_exp = zlib.crc32(ctype + cdata) & 0xFFFFFFFF
                self.assertEqual(crc_got, crc_exp, f"CRC mismatch on chunk {ctype!r} in {sp.name}")
                seen_chunks.append(ctype)
                if ctype == b"IHDR":
                    width, height, bit_depth, color_type, comp, filt, interlace = struct.unpack(
                        ">IIBBBBB", cdata
                    )
                    self.assertGreater(width, 0)
                    self.assertGreater(height, 0)
                    self.assertEqual(bit_depth, 8)
                    self.assertIn(color_type, (2, 6))
                    self.assertEqual((comp, filt, interlace), (0, 0, 0))
                elif ctype == b"IDAT":
                    idat_payload.extend(cdata)
                pos += 12 + length
            self.assertEqual(seen_chunks[0], b"IHDR")
            self.assertEqual(seen_chunks[-1], b"IEND")
            self.assertIn(b"IDAT", seen_chunks)
            decompressed = zlib.decompress(bytes(idat_payload))
            channels = 3 if color_type == 2 else 4
            self.assertEqual(len(decompressed), height * (1 + width * channels))

        # Also verify generic auto-dispatch loader handles both OVF and FEM scratch
        self.assertEqual(load_field3d_dataset(ovf_path).kind, "ovf2")
        self.assertEqual(load_field3d_dataset(fem_scratch).kind, "fem")

    def test_zero_mean_gauge_negative_offset_and_spatial_mirror_png_slices(self) -> None:
        def decode_png_rgb_pixels(png_bytes: bytes) -> list[tuple[int, int, int]]:
            self.assertEqual(png_bytes[:8], b"\x89PNG\r\n\x1a\n")
            pos = 8
            width = height = 0
            idat = bytearray()
            while pos < len(png_bytes):
                length = struct.unpack(">I", png_bytes[pos : pos + 4])[0]
                ctype = png_bytes[pos + 4 : pos + 8]
                cdata = png_bytes[pos + 8 : pos + 8 + length]
                if ctype == b"IHDR":
                    width, height, _bd, _ct, _cp, _fl, _il = struct.unpack(">IIBBBBB", cdata)
                elif ctype == b"IDAT":
                    idat.extend(cdata)
                pos += 12 + length
            raw = zlib.decompress(bytes(idat))
            stride = 1 + width * 3
            self.assertEqual(len(raw), height * stride)
            pixels: list[tuple[int, int, int]] = []
            for y in range(height):
                row = raw[y * stride : (y + 1) * stride]
                self.assertEqual(row[0], 0)
                for x in range(width):
                    off = 1 + x * 3
                    pixels.append((row[off], row[off + 1], row[off + 2]))
            return pixels

        # 1. Negative zero_mean_gauge shift (mean_cand < mean_ref) + multi-component shifts
        nx, ny, nz = 16, 12, 4
        dx = dy = dz = 2.0e-9
        ref_vals: list[tuple[float, float]] = []
        cand_vals: list[tuple[float, float]] = []
        for iz in range(nz):
            for iy in range(ny):
                for ix in range(nx):
                    v0 = 0.8 * math.sin(0.3 * ix) + 0.4 * math.cos(0.4 * iy) - 0.2 * iz
                    v1 = -0.5 * math.cos(0.25 * ix) + 0.3 * math.sin(0.35 * iy)
                    ref_vals.append((v0, v1))
                    # Negative shift on component 0 (-37.25) and distinct shift on component 1 (+14.5)
                    cand_vals.append((v0 - 37.25, v1 + 14.50))

        ds_ref_gauge = Field3dDataset.from_regular_grid(
            grid_nodes=(nx, ny, nz),
            cell_size_m=(dx, dy, dz),
            origin_m=(0.0, 0.0, 0.0),
            values=ref_vals,
            quantity="phi_pair",
            kind="fdm",
        )
        ds_cand_gauge = Field3dDataset.from_regular_grid(
            grid_nodes=(nx, ny, nz),
            cell_size_m=(dx, dy, dz),
            origin_m=(0.0, 0.0, 0.0),
            values=cand_vals,
            quantity="phi_pair",
            kind="fdm",
        )
        res_gauge = compare_field3d(ds_cand_gauge, ds_ref_gauge, invariance="zero_mean_gauge")
        self.assertLess(res_gauge.rel_l2_global, 1.0e-12)
        self.assertLess(res_gauge.linf_global, 1.0e-12)
        gauge_slices = render_midplane_error_slices(
            ds_cand_gauge, ds_ref_gauge, res_gauge, max_dim=32, min_dim=16
        )
        for plane, png_bytes in gauge_slices.items():
            pxs = decode_png_rgb_pixels(png_bytes)
            crimson_count = sum(1 for rgb in pxs if rgb[0] > 180 and rgb[1] < 80)
            self.assertEqual(
                crimson_count,
                0,
                f"zero_mean_gauge negative offset saturated {plane} PNG slice to crimson ({crimson_count}/{len(pxs)} pixels)",
            )
            # Zero-error navy stop (15, 32, 75) or background (18, 22, 31)
            for rgb in pxs:
                self.assertIn(rgb, ((15, 32, 75), (18, 22, 31)), f"Unexpected pixel {rgb} on {plane}")

        # 2. Spatial+spin mirror discrete_group ("mirror_y" C-state arch reflection)
        lx, ly, lz = 32.0e-9, 16.0e-9, 4.0e-9
        mx_n, my_n, mz_n = 16, 8, 2
        hx, hy, hz = lx / mx_n, ly / my_n, lz / mz_n

        def c_state_vec(x: float, y: float, z: float) -> tuple[float, float, float]:
            u = (x - 0.5 * lx) / (0.5 * lx)
            v = (y - 0.5 * ly) / (0.5 * ly)
            # Asymmetric in y (C-state arch opening toward +y), so pure sign flip cannot match mirror_y
            theta = 0.65 * u * (0.45 + 0.55 * v)
            mz_c = 0.08 * (z - 0.5 * lz) / (0.5 * lz)
            in_p = math.sqrt(max(0.0, 1.0 - mz_c * mz_c))
            return (in_p * math.cos(theta), in_p * math.sin(theta), mz_c)

        c_ref_vals: list[tuple[float, float, float]] = []
        c_cand_vals: list[tuple[float, float, float]] = []
        for iz in range(mz_n):
            z = (iz + 0.5) * hz
            for iy in range(my_n):
                y = (iy + 0.5) * hy
                y_mir = ly - y
                for ix in range(mx_n):
                    x = (ix + 0.5) * hx
                    c_ref_vals.append(c_state_vec(x, y, z))
                    rx, ry, rz = c_state_vec(x, y_mir, z)
                    c_cand_vals.append((rx, -ry, rz))

        ds_c_ref = Field3dDataset.from_regular_grid(
            grid_nodes=(mx_n, my_n, mz_n),
            cell_size_m=(hx, hy, hz),
            origin_m=(0.0, 0.0, 0.0),
            values=c_ref_vals,
            quantity="m",
            kind="ovf2",
        )
        ds_c_cand = Field3dDataset.from_regular_grid(
            grid_nodes=(mx_n, my_n, mz_n),
            cell_size_m=(hx, hy, hz),
            origin_m=(0.0, 0.0, 0.0),
            values=c_cand_vals,
            quantity="m",
            kind="fdm",
        )
        res_mirror = compare_field3d(ds_c_cand, ds_c_ref, invariance="discrete_group")
        self.assertEqual(res_mirror.discrete_group_op, "mirror_y")
        self.assertLess(res_mirror.rel_l2_global, 1.0e-12)
        self.assertLess(res_mirror.linf_global, 1.0e-12)

        mirror_slices = render_midplane_error_slices(
            ds_c_cand, ds_c_ref, res_mirror, max_dim=32, min_dim=16
        )
        for plane, png_bytes in mirror_slices.items():
            pxs = decode_png_rgb_pixels(png_bytes)
            crimson_count = sum(1 for rgb in pxs if rgb[0] > 180 and rgb[1] < 80)
            self.assertEqual(
                crimson_count,
                0,
                f"discrete_group mirror_y saturated {plane} PNG slice to crimson ({crimson_count}/{len(pxs)} pixels)",
            )
            for rgb in pxs:
                self.assertIn(rgb, ((15, 32, 75), (18, 22, 31)), f"Unexpected mirror pixel {rgb} on {plane}")

    def test_explicit_mesh_ir_topology_fingerprint_conflict_and_eigen_layouts(self) -> None:
        # 1. Explicit fem_mesh_ir.json["topology_fingerprint"] conflicting with metadata.json must fail closed
        # even when raw nodes/cells hash matches metadata.json!
        fem_scratch = write_synthetic_fem_with_airbox(
            self.tmp_path / "fp_conflict_fem",
            center=(0.0, 0.0, 0.0),
            spans=(20.0e-9, 10.0e-9, 4.0e-9),
            subdivisions=(4, 2, 1),
        )
        mesh_ir_file = fem_scratch / "stage_0000" / "fem_mesh_ir.json"
        mesh_doc = json.loads(mesh_ir_file.read_text(encoding="utf-8"))
        mesh_doc["topology_fingerprint"] = "sha256:" + ("f" * 64)
        mesh_ir_file.write_text(json.dumps(mesh_doc), encoding="utf-8")
        with self.assertRaises(RuntimeError):
            load_fem_zarr_dataset(fem_scratch)

        # 2. Native fdm_eigen (artifact_layout.grid.cells) and fem_eigen backends load cleanly via load_zarr_dataset
        fdm_eig_dir = self.tmp_path / "fdm_eigen_scratch" / "stage_0000"
        eig_art = fdm_eig_dir / "artifacts"
        psi_zarr = eig_art / "fields" / "eigenmode_0.zarr"
        psi_zarr.mkdir(parents=True, exist_ok=True)
        nx, ny, nz = 6, 4, 2
        n_cells = nx * ny * nz
        (eig_art / "metadata.json").write_text(
            json.dumps(
                {
                    "status": "completed",
                    "artifact_layout": {
                        "backend": "fdm_eigen",
                        "grid": {
                            "cells": [nx, ny, nz],
                            "cell_size": [2.0e-9, 2.0e-9, 2.0e-9],
                        },
                    },
                }
            ),
            encoding="utf-8",
        )
        (psi_zarr / ".zattrs").write_text(
            json.dumps({"observable": "eigenmode_0", "storage_layout": "soa_component_major"}),
            encoding="utf-8",
        )
        (psi_zarr / ".zarray").write_text(
            json.dumps(
                {
                    "zarr_format": 2,
                    "shape": [1, 3, n_cells],
                    "chunks": [1, 3, n_cells],
                    "dtype": "<c16",
                    "compressor": None,
                    "filters": None,
                    "order": "C",
                    "dimension_separator": ".",
                }
            ),
            encoding="utf-8",
        )
        buf = bytearray()
        for comp in range(3):
            for idx in range(n_cells):
                cval = complex(math.cos(0.2 * idx + comp), math.sin(0.2 * idx + comp))
                buf.extend(struct.pack("<2d", cval.real, cval.imag))
        (psi_zarr / "0.0.0").write_bytes(bytes(buf))

        ds_fdm_eig = load_zarr_dataset(fdm_eig_dir, quantity="eigenmode_0")
        self.assertEqual(ds_fdm_eig.kind, "fdm")
        self.assertTrue(ds_fdm_eig.is_complex)
        self.assertEqual(ds_fdm_eig.grid_nodes, (nx, ny, nz))

    def test_cli_supports_direct_zarr_reference_and_reference_fem_mesh_ir_for_baseline_variant(self) -> None:
        from fullmagvalid_field3d import main as field3d_cli_main

        spans = (20.0e-9, 10.0e-9, 4.0e-9)
        # Candidate FEM scratch centered at (0, 0, 0)
        cand_fem = write_synthetic_fem_with_airbox(
            self.tmp_path / "cand_fem_zarr_ref",
            center=(0.0, 0.0, 0.0),
            spans=spans,
            subdivisions=(6, 3, 2),
        )
        # Reference FEM stage shifted by (+50 nm, -25 nm, +10 nm) to test affine world bounds alignment
        ref_fem = write_synthetic_fem_with_airbox(
            self.tmp_path / "ref_fem_zarr_ref",
            center=(50.0e-9, -25.0e-9, 10.0e-9),
            spans=spans,
            subdivisions=(6, 3, 2),
        )
        ref_stage = ref_fem / "stage_0000"
        # Move fem_mesh_ir.json outside the stage/zarr tree to test explicit --reference-fem-mesh-ir
        external_mesh_ir = self.tmp_path / "external_baseline_fem_mesh_ir.json"
        orig_mesh_ir = ref_stage / "fem_mesh_ir.json"
        if not orig_mesh_ir.is_file():
            orig_mesh_ir = ref_stage / "artifacts" / "fem_mesh_ir.json"
        external_mesh_ir.write_bytes(orig_mesh_ir.read_bytes())
        orig_mesh_ir.unlink()

        # Pass the .zarr directory directly as --reference alongside --reference-fem-mesh-ir
        zarr_candidates = list(ref_stage.rglob("*.zarr"))
        self.assertTrue(zarr_candidates, f"Expected .zarr store inside {ref_stage}")
        direct_ref_zarr = zarr_candidates[0]

        out_dir = self.tmp_path / "out_direct_zarr_ref"
        rc = field3d_cli_main(
            [
                "--candidate-scratch",
                str(cand_fem),
                "--reference",
                str(direct_ref_zarr),
                "--reference-fem-mesh-ir",
                str(external_mesh_ir),
                "--spec-json",
                json.dumps(
                    {
                        "assertions": [
                            {
                                "assertion_id": "f3d_baseline_variant_zarr",
                                "kind": "field3d.close",
                                "quantity": "m",
                                "baseline_source": "baseline_variant",
                                "invariance": "none",
                                "interior_margin_cells": 1.0,
                            }
                        ]
                    }
                ),
                "--out-dir",
                str(out_dir),
            ]
        )
        self.assertEqual(rc, 0)
        report = json.loads((out_dir / "field3d_comparison.json").read_text(encoding="utf-8"))
        self.assertEqual(report["candidate_kind"], "fem")
        self.assertEqual(report["reference_kind"], "fem")
        self.assertLess(report["rel_l2_global"], 1.0e-12)
        self.assertGreater(report["volume_overlap_ratio"], 0.999)


if __name__ == "__main__":
    unittest.main()
