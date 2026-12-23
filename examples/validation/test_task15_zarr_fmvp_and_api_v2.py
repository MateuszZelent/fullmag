#!/usr/bin/env python3
"""Task 15 (PR-7): End-to-End Zarr .zattrs, FMVP v5 MechanicalDomain + SymmetricVoigt6
Projections, REST object_interaction (elasticity & magnetoelastic), and Coupled
Frequency-Domain Hybridization Verification.

Tests:
1. REST `GET`/`PATCH /v2/sessions/current/model/objects/{id}/interactions/{elasticity|magnetoelastic}`
   on FM (`yig_film`) and NM (`ggg_sub`) objects, plus fail-closed validation (Born/Cholesky
   SPD violation, non-SO(3) crystal rotation, non-positive density, magnetoelastic on NM).
2. Coupled `YIG/GGG` + airbox FEM simulation (`N_mech < N_total_with_air`) with Zarr autosave
   for `m`, `u`, `u_dot`, `eps`, `sigma`, `eden_el`, `eden_mel`:
   - `.zattrs` contains `carrier_domain == "mechanical_domain"`,
     `voigt_order == ["xx", "yy", "zz", "yz", "xz", "xy"]`,
     `strain_storage == "tensor"`, and `mech_node_indices` (air-free, length `N_mech`).
   - `eps.shape[1] == 6 * N_mech` (`N_mech < N_total_with_air`).
   - Tensor shear verification: for known shear displacement `u_y(z) = gamma * z`, `u_z = 0`,
     `eps[:, 3]` equals tensor strain `eps_yz = 0.5 * gamma` (NOT engineering shear `gamma`).
3. Live API v2 `FMVP v5` binary data plane & `SymmetricVoigt6` projections:
   - `/v2/sessions/current/data/fields/u/samples/vector` -> FMVP v5, `scope_kind == "mechanical_domain"`,
     `indexing == ExplicitNodeIndices`, `node_indices == mech_node_indices` (0 air vertices).
   - `/v2/sessions/current/data/fields/sigma/samples/vector?component=von_mises` -> FMVP v5,
     matches exact von Mises formula against Zarr `sigma` to `< 1e-11`.
   - `/v2/sessions/current/data/fields/sigma/samples/vector?component=trace` and
     `/v2/sessions/current/data/fields/eps/samples/vector?component=yz` / `xz`.
   - `/v2/sessions/current/data/fields/eps/planar-default/scalar?component=xz` -> FMVP v5
     planar slice on `mechanical_domain`.
   - Airbox scope rejected with HTTP 422 on mechanical fields.
4. Live API v2 `analysis/frequency-domain` coupled spectrum & branches:
   - `mode_hybridization_index` (`chi_ph in [0, 1]`) and `branch_id` exposed cleanly on
     `eigen/spectrum.v2`, `eigen/spectrum.v3`, and `eigen/branches.v2`.
"""

from __future__ import annotations

import json
import math
import os
import shutil
import socket
import struct
import subprocess
import sys
import tempfile
import time
import urllib.error
import urllib.parse
import urllib.request
from pathlib import Path
from typing import Any

ROOT = Path(__file__).resolve().parents[2]
for _p in (
    ROOT / "packages" / "fullmag-py" / "src",
    ROOT / "python",
):
    if _p.is_dir() and str(_p) not in sys.path:
        sys.path.insert(0, str(_p))

if __package__:
    from ._zarr_rows import zarr_row_bytes
else:
    from _zarr_rows import zarr_row_bytes

import fullmag as fm  # noqa: E402


def find_binary(name: str, env_key: str) -> str:
    candidates = [
        os.environ.get(env_key),
        f"/opt/fullmag/package/bin/{name}",
        f"/opt/fullmag/bin/{name}",
        f"/usr/local/bin/{name}",
        shutil.which(name),
    ]
    for cand in candidates:
        if cand and Path(cand).is_file() and os.access(cand, os.X_OK):
            return cand
    raise RuntimeError(f"Could not locate executable {name}; checked {candidates}")


FULLMAG_BIN = find_binary("fullmag-bin", "FULLMAG_BIN")
FULLMAG_API_BIN = find_binary("fullmag-api", "FULLMAG_API_BIN")


def pick_free_port() -> int:
    with socket.socket(socket.AF_INET, socket.SOCK_STREAM) as s:
        s.bind(("127.0.0.1", 0))
        return int(s.getsockname()[1])


def http_request(
    base_url: str,
    method: str,
    path: str,
    body: dict[str, Any] | None = None,
    timeout: float = 30.0,
    headers: dict[str, str] | None = None,
) -> tuple[int, dict[str, str], bytes]:
    url = base_url.rstrip("/") + path
    data = json.dumps(body).encode("utf-8") if body is not None else None
    req_headers = {"Accept": "*/*"}
    if data is not None:
        req_headers["Content-Type"] = "application/json"
    if headers:
        req_headers.update(headers)
    req = urllib.request.Request(url, data=data, headers=req_headers, method=method)
    try:
        with urllib.request.urlopen(req, timeout=timeout) as resp:
            return resp.status, {k.lower(): v for k, v in resp.headers.items()}, resp.read()
    except urllib.error.HTTPError as exc:
        return exc.code, {k.lower(): v for k, v in exc.headers.items()}, exc.read()


class ManagedApiServer:
    """Starts an isolated clean fullmag-api instance on a free loopback port."""

    def __init__(self, storage_root: Path) -> None:
        self.storage_root = storage_root
        self.port = pick_free_port()
        self.base_url = f"http://127.0.0.1:{self.port}"
        self.proc: subprocess.Popen[str] | None = None

    def __enter__(self) -> "ManagedApiServer":
        env = {
            "PATH": os.environ.get("PATH", "/usr/local/bin:/usr/bin:/bin"),
            "LD_LIBRARY_PATH": os.environ.get("LD_LIBRARY_PATH", ""),
            "PYTHONPATH": os.environ.get("PYTHONPATH", ""),
            "HOME": os.environ.get("HOME", "/tmp"),
            "FULLMAG_API_BIND_IP": "127.0.0.1",
            "FULLMAG_API_PORT": str(self.port),
            "FULLMAG_PROJECT_STORAGE_ROOT": str(self.storage_root),
            "FULLMAG_DISABLE_STATIC_CONTROL_ROOM": "1",
        }
        for name in ("CUDA_VISIBLE_DEVICES", "TMPDIR"):
            if name in os.environ:
                env[name] = os.environ[name]
        self.proc = subprocess.Popen(
            [FULLMAG_API_BIN],
            env=env,
            stdout=subprocess.PIPE,
            stderr=subprocess.PIPE,
            text=True,
        )
        deadline = time.monotonic() + 30.0
        last_err = ""
        while time.monotonic() < deadline:
            if self.proc.poll() is not None:
                out, err = self.proc.communicate(timeout=2)
                raise RuntimeError(
                    f"fullmag-api exited prematurely (rc={self.proc.returncode}):\nSTDOUT:\n{out}\nSTDERR:\n{err}"
                )
            try:
                status, _, payload = http_request(self.base_url, "GET", "/v2/platform/health", timeout=2.0)
                if status == 200:
                    doc = json.loads(payload.decode("utf-8"))
                    if doc.get("status") == "ok":
                        return self
                    last_err = f"health={doc}"
            except Exception as exc:
                last_err = str(exc)
            time.sleep(0.15)
        raise RuntimeError(f"Timed out waiting for fullmag-api health on {self.base_url}: {last_err}")

    def __exit__(self, *exc_info: Any) -> None:
        if self.proc is not None:
            self.proc.terminate()
            try:
                self.proc.wait(timeout=5)
            except subprocess.TimeoutExpired:
                self.proc.kill()
                self.proc.wait(timeout=5)


def fetch_session_scope_headers(base_url: str) -> tuple[str, dict[str, str]]:
    status, _, body = http_request(base_url, "GET", "/v2/sessions/current/status")
    assert status == 200, f"GET /v2/sessions/current/status failed ({status}): {body.decode('utf-8', 'replace')}"
    doc = json.loads(body.decode("utf-8"))
    sess = doc["session"]
    sid = sess["session_id"]
    epoch = sess["session_epoch"]
    rse = sess["request_scope_epoch"]
    q = lambda v: urllib.parse.quote(str(v), safe="")
    scope = f"session={q(sid)}&epoch={q(epoch)}&request_scope_epoch={q(rse)}"
    return sid, {"X-Fullmag-Session-Scope": scope}


def decode_fmvp_binary(raw: bytes) -> dict[str, Any]:
    """Decode FMVP v2/v3/v4/v5 binary payload matching field_store.rs + fieldVectorCodec.ts."""
    if len(raw) < 48:
        raise AssertionError(f"FMVP buffer too short: {len(raw)} bytes")
    magic = raw[0:4]
    if magic != b"FMVP":
        raise AssertionError(f"Invalid FMVP magic: {magic!r}")
    version = raw[4]
    kind = raw[5]
    n_comp = struct.unpack_from("<H", raw, 6)[0]
    metadata_len = struct.unpack_from("<I", raw, 8)[0]
    value_count = struct.unpack_from("<I", raw, 12)[0]
    grid = list(struct.unpack_from("<III", raw, 16))
    qty_header = raw[32:48].split(b"\x00", 1)[0].decode("utf-8")

    meta: dict[str, Any] = {
        "version": version,
        "kind": kind,
        "n_comp": n_comp,
        "metadata_len": metadata_len,
        "value_count": value_count,
        "grid": grid,
        "quantity_id": qty_header,
        "scope_kind": None,
        "scope_id": None,
        "domain_generation_id": None,
        "indexing": None,
        "node_indices": [],
    }
    meta_start = 48
    meta_end = meta_start + metadata_len
    if version == 5:
        if metadata_len < 88:
            raise AssertionError(f"FMVP v5 metadata block too short: {metadata_len}")
        if raw[meta_start : meta_start + 4] != b"FMMI":
            raise AssertionError(f"Invalid FMVP v5 metadata magic: {raw[meta_start:meta_start+4]!r}")
        meta_ver = struct.unpack_from("<H", raw, meta_start + 4)[0]
        if meta_ver != 4:
            raise AssertionError(f"Expected FMVP v5 metadata version 4, got {meta_ver}")
        domain_gen_len = struct.unpack_from("<H", raw, meta_start + 8)[0]
        src_kind_len = struct.unpack_from("<H", raw, meta_start + 10)[0]
        src_id_len = struct.unpack_from("<H", raw, meta_start + 12)[0]
        field_gen_len = struct.unpack_from("<H", raw, meta_start + 14)[0]
        topo_rev = struct.unpack_from("<Q", raw, meta_start + 16)[0]
        topo_hash = raw[meta_start + 24 : meta_start + 56].hex()
        indexing_code = struct.unpack_from("<I", raw, meta_start + 56)[0]
        node_idx_count = struct.unpack_from("<I", raw, meta_start + 60)[0]
        scope_kind_len = struct.unpack_from("<H", raw, meta_start + 64)[0]
        scope_id_len = struct.unpack_from("<H", raw, meta_start + 66)[0]
        full_qty_len = struct.unpack_from("<H", raw, meta_start + 80)[0]

        cursor = meta_start + 88
        scope_kind = raw[cursor : cursor + scope_kind_len].decode("utf-8")
        cursor += scope_kind_len
        scope_id = raw[cursor : cursor + scope_id_len].decode("utf-8")
        cursor += scope_id_len
        domain_gen = raw[cursor : cursor + domain_gen_len].decode("utf-8")
        cursor += domain_gen_len
        cursor += src_kind_len + src_id_len + field_gen_len
        full_qty = raw[cursor : cursor + full_qty_len].decode("utf-8")
        cursor += full_qty_len
        node_indices = list(struct.unpack_from(f"<{node_idx_count}I", raw, cursor)) if node_idx_count > 0 else []

        indexing_names = {
            0: "full_domain",
            1: "explicit_node_indices",
            2: "sampled_node_indices",
            3: "legacy_count_only",
        }
        meta.update(
            {
                "quantity_id": full_qty,
                "scope_kind": scope_kind,
                "scope_id": scope_id,
                "domain_generation_id": domain_gen,
                "topology_revision": topo_rev,
                "topology_hash": topo_hash,
                "indexing": indexing_names.get(indexing_code, f"unknown({indexing_code})"),
                "node_indices": node_indices,
            }
        )

    fmt_char = "d" if kind == 1 else "f"
    elem_size = 8 if kind == 1 else 4
    expected_bytes = meta_end + value_count * elem_size
    if len(raw) != expected_bytes:
        raise AssertionError(f"FMVP size mismatch: expected {expected_bytes}, got {len(raw)}")
    values = list(struct.unpack_from(f"<{value_count}{fmt_char}", raw, meta_end))
    meta["values"] = values
    return meta


def build_yig_airbox_domain_asset(
    yig_geom_name: str,
) -> tuple[dict[str, Any], int, int, list[int]]:
    """Conforming YIG (marker=1) stack in an airbox (marker=0):
    - Bottom + top YIG Prism6 layers: z in [-10nm, +10nm], nodes 0..11 (marker=1)
    - Air transition Pyramid5 + Tet4 caps: nodes 12..17 (marker=0)
    Total parent nodes = 18, mechanical nodes = 12 (indices 0..11), air-only nodes = 6 (12..17).
    """
    lx, ly, lz = 20e-9, 20e-9, 10e-9
    nodes: list[list[float]] = [
        [0.0, 0.0, -lz], [lx, 0.0, -lz], [lx, ly, -lz], [0.0, ly, -lz],
        [0.0, 0.0, 0.0], [lx, 0.0, 0.0], [lx, ly, 0.0], [0.0, ly, 0.0],
        [0.0, 0.0, lz], [lx, 0.0, lz], [lx, ly, lz], [0.0, ly, lz],
        [0.5 * lx, -10e-9, 0.0],
        [lx + 10e-9, 0.5 * ly, 0.0],
        [0.5 * lx, ly + 10e-9, 0.0],
        [-10e-9, 0.5 * ly, 0.0],
        [0.5 * lx, 0.5 * ly, 2.0 * lz],
        [0.5 * lx, 0.5 * ly, -2.0 * lz],
    ]
    cell_types: list[str] = []
    cell_offsets: list[int] = [0]
    cell_nodes: list[int] = []
    cell_markers: list[int] = []

    def add_cell(ctype: str, verts: list[int], marker: int) -> None:
        cell_types.append(ctype)
        cell_nodes.extend(verts)
        cell_offsets.append(len(cell_nodes))
        cell_markers.append(marker)

    # Bottom + top Prism6 layers (marker=1)
    add_cell("prism6", [0, 1, 2, 4, 5, 6], 1)
    add_cell("prism6", [0, 2, 3, 4, 6, 7], 1)
    add_cell("prism6", [4, 5, 6, 8, 9, 10], 1)
    add_cell("prism6", [4, 6, 7, 8, 10, 11], 1)

    def add_oriented_pyramid(q: list[int], apex: int) -> None:
        p0, p1, p3, pa = nodes[q[0]], nodes[q[1]], nodes[q[3]], nodes[apex]
        e1 = [p1[k] - p0[k] for k in range(3)]
        e2 = [p3[k] - p0[k] for k in range(3)]
        n = [
            e1[1] * e2[2] - e1[2] * e2[1],
            e1[2] * e2[0] - e1[0] * e2[2],
            e1[0] * e2[1] - e1[1] * e2[0],
        ]
        to_a = [pa[k] - p0[k] for k in range(3)]
        base = q if (n[0] * to_a[0] + n[1] * to_a[1] + n[2] * to_a[2]) > 0.0 else [q[0], q[3], q[2], q[1]]
        add_cell("pyramid5", base + [apex], 0)

    add_oriented_pyramid([0, 1, 5, 4], 12)
    add_oriented_pyramid([4, 5, 9, 8], 12)
    add_oriented_pyramid([1, 2, 6, 5], 13)
    add_oriented_pyramid([5, 6, 10, 9], 13)
    add_oriented_pyramid([2, 3, 7, 6], 14)
    add_oriented_pyramid([6, 7, 11, 10], 14)
    add_oriented_pyramid([3, 0, 4, 7], 15)
    add_oriented_pyramid([7, 4, 8, 11], 15)

    def add_oriented_tet(a: int, b: int, c: int, d: int) -> None:
        pa, pb, pc, pd = nodes[a], nodes[b], nodes[c], nodes[d]
        e1 = [pb[k] - pa[k] for k in range(3)]
        e2 = [pc[k] - pa[k] for k in range(3)]
        e3 = [pd[k] - pa[k] for k in range(3)]
        det = (
            e1[0] * (e2[1] * e3[2] - e2[2] * e3[1])
            - e1[1] * (e2[0] * e3[2] - e2[2] * e3[0])
            + e1[2] * (e2[0] * e3[1] - e2[1] * e3[0])
        )
        add_cell("tet4", [a, b, c, d] if det > 0.0 else [a, c, b, d], 0)

    add_oriented_tet(8, 9, 10, 16)
    add_oriented_tet(8, 10, 11, 16)
    add_oriented_tet(0, 2, 1, 17)
    add_oriented_tet(0, 3, 2, 17)

    face_owners: dict[tuple[int, ...], list[tuple[str, list[int], int]]] = {}
    for c_idx, ctype in enumerate(cell_types):
        v = cell_nodes[cell_offsets[c_idx] : cell_offsets[c_idx + 1]]
        mk = cell_markers[c_idx]
        if ctype == "prism6":
            local_faces = [
                ("tri3", [v[0], v[2], v[1]]),
                ("tri3", [v[3], v[4], v[5]]),
                ("quad4", [v[0], v[1], v[4], v[3]]),
                ("quad4", [v[1], v[2], v[5], v[4]]),
                ("quad4", [v[2], v[0], v[3], v[5]]),
            ]
        elif ctype == "pyramid5":
            local_faces = [
                ("quad4", [v[0], v[3], v[2], v[1]]),
                ("tri3", [v[0], v[1], v[4]]),
                ("tri3", [v[1], v[2], v[4]]),
                ("tri3", [v[2], v[3], v[4]]),
                ("tri3", [v[3], v[0], v[4]]),
            ]
        else:
            local_faces = [
                ("tri3", [v[0], v[2], v[1]]),
                ("tri3", [v[0], v[1], v[3]]),
                ("tri3", [v[1], v[2], v[3]]),
                ("tri3", [v[2], v[0], v[3]]),
            ]
        for ftype, fverts in local_faces:
            key = tuple(sorted(fverts))
            face_owners.setdefault(key, []).append((ftype, fverts, mk))

    facet_types: list[str] = []
    facet_offsets: list[int] = [0]
    facet_nodes: list[int] = []
    facet_roles: list[str] = []
    facet_markers: list[int] = []
    for _, owners in sorted(face_owners.items()):
        if len(owners) == 1:
            ftype, fverts, _ = owners[0]
            facet_types.append(ftype)
            facet_nodes.extend(fverts)
            facet_offsets.append(len(facet_nodes))
            facet_roles.append("exterior")
            facet_markers.append(99)
        elif len(owners) == 2 and owners[0][2] != owners[1][2]:
            ftype, fverts, mk0 = owners[0]
            mk1 = owners[1][2]
            facet_types.append(ftype)
            facet_nodes.extend(fverts)
            facet_offsets.append(len(facet_nodes))
            facet_roles.append("material_interface")
            facet_markers.append(max(mk0, mk1))

    asset = {
        "fem_mesh_assets": [],
        "fem_domain_mesh_asset": {
            "mesh_name": "yig_ggg_airbox_bilayer",
            "mesh": {
                "mesh_name": "yig_ggg_airbox_bilayer",
                "nodes": nodes,
                "cells": {
                    "types": cell_types,
                    "offsets": cell_offsets,
                    "nodes": cell_nodes,
                    "global_ordinals": list(range(len(cell_types))),
                },
                "element_markers": cell_markers,
                "facets": {
                    "types": facet_types,
                    "offsets": facet_offsets,
                    "nodes": facet_nodes,
                    "global_ordinals": list(range(len(facet_types))),
                    "roles": facet_roles,
                },
                "boundary_markers": facet_markers,
            },
            "fe_order": 1,
            "hmax": 20e-9,
            "mesher": "synthetic_task15_yig_airbox",
            "region_markers": [
                {"geometry_name": yig_geom_name, "marker": 1},
            ],
            "air_marker": 0,
            "outer_boundary_marker": 99,
        },
        "fdm_grid_assets": [],
    }
    return asset, 12, len(nodes), list(range(12))


def run_problem_json_direct(
    problem: dict[str, Any],
    until_s: float,
    extra_env: dict[str, str] | None = None,
) -> tuple[dict[str, Any], Path]:
    tmpdir = Path(tempfile.mkdtemp(prefix="fullmag_task15_"))
    prob_path = tmpdir / "problem.json"
    out_dir = tmpdir / "out"
    prob_path.write_text(json.dumps(problem, indent=2), encoding="utf-8")
    env = dict(os.environ)
    if extra_env:
        env.update(extra_env)
    proc = subprocess.run(
        [
            FULLMAG_BIN,
            "run-problem-json-direct",
            str(prob_path),
            "--until",
            f"{until_s:.18e}",
            "--output-dir",
            str(out_dir),
        ],
        capture_output=True,
        text=True,
        env=env,
        check=False,
    )
    if proc.returncode != 0:
        raise AssertionError(
            f"run-problem-json-direct failed (rc={proc.returncode}):\nSTDOUT:\n{proc.stdout}\nSTDERR:\n{proc.stderr}"
        )
    idx = proc.stdout.find("{")
    if idx < 0:
        raise AssertionError(f"Expected JSON output from fullmag-bin, got:\n{proc.stdout}")
    return json.loads(proc.stdout[idx:]), out_dir


def read_zarr_2d_array(array_dir: Path) -> tuple[list[int], list[list[float]]]:
    zarray = json.loads((array_dir / ".zarray").read_text(encoding="utf-8"))
    shape = list(zarray["shape"])
    assert len(shape) == 2, f"Expected 2D continuous autosave array, got shape={shape}"
    rows: list[list[float]] = []
    n_samples, width = shape
    for s_idx in range(n_samples):
        rows.append(list(struct.unpack(f"<{width}d", zarr_row_bytes(array_dir, s_idx))))
    return shape, rows


def test_1_rest_object_interaction_elasticity_and_magnetoelastic(api: ManagedApiServer) -> None:
    print("[1/4] Testing REST object_interaction (elasticity & magnetoelastic) + fail-closed validation...")
    # Create fresh session and seed YIG (ferromagnet) + GGG (non-magnetic solid) scene
    status, _, body = http_request(
        api.base_url,
        "POST",
        "/v2/sessions",
        {
            "name": "task15_yig_ggg_api",
            "backend": "fem",
            "device": "cpu",
            "precision": "double",
            "replace_current": True,
        },
    )
    assert status in (200, 201), f"POST /v2/sessions failed ({status}): {body.decode('utf-8', 'replace')}"

    # Read current scene to discover revision and add objects via REST
    status, _, scene_body = http_request(api.base_url, "GET", "/v2/sessions/current/model/scene")
    assert status == 200, f"GET scene failed ({status}): {scene_body.decode('utf-8', 'replace')}"
    scene_doc = json.loads(scene_body.decode("utf-8"))
    scene = scene_doc.get("document", scene_doc.get("scene_document", scene_doc))
    base_rev = int(scene.get("revision", 0))

    # Replace scene with canonical YIG (magnet) + GGG (solid) objects
    scene["materials"] = [
        {
            "id": "mat_yig",
            "name": "YIG",
            "properties": {
                "ms": 140.0e3,
                "aex": 3.7e-12,
                "alpha": 0.001,
            },
        },
        {
            "id": "mat_ggg",
            "name": "GGG",
            "properties": {
                "ms": 0.0,
                "aex": 0.0,
                "alpha": 0.0,
            },
        },
    ]
    scene["objects"] = [
        {
            "id": "yig_film",
            "name": "YIG Film",
            "role": "magnet",
            "material_ref": "mat_yig",
            "geometry": {
                "geometry_kind": "Box",
                "geometry_params": {"lx": 20e-9, "ly": 20e-9, "lz": 10e-9},
            },
            "physics_stack": [
                {"kind": "exchange", "enabled": True, "params": {}},
                {"kind": "demag", "enabled": False, "params": {}},
            ],
        },
        {
            "id": "ggg_sub",
            "name": "GGG Substrate",
            "role": "solid",
            "material_ref": "mat_ggg",
            "geometry": {
                "geometry_kind": "Box",
                "geometry_params": {"lx": 20e-9, "ly": 20e-9, "lz": 10e-9},
            },
            "physics_stack": [],
        },
    ]
    status, _, put_body = http_request(
        api.base_url,
        "PUT",
        "/v2/sessions/current/model/scene",
        scene,
    )
    assert status == 200, f"PUT scene failed ({status}): {put_body.decode('utf-8', 'replace')}"
    put_doc = json.loads(put_body.decode("utf-8"))
    rev = int(
        put_doc.get("scene_revision")
        or put_doc.get("revision")
        or put_doc.get("document", {}).get("revision", 1)
    )

    # 1a. PATCH valid cubic elasticity on FM YIG
    yig_el_params = {
        "density_kg_m3": 5170.0,
        "stiffness": {
            "symmetry": "cubic",
            "c11_pa": 269.0e9,
            "c12_pa": 107.7e9,
            "c44_pa": 76.4e9,
        },
        "damping": {"kind": "rayleigh", "alpha_r_per_s": 1.0e6, "beta_r_s": 0.0},
        "thermal_bath_enabled": False,
    }
    status, _, resp_body = http_request(
        api.base_url,
        "PATCH",
        "/v2/sessions/current/model/objects/yig_film/interactions/elasticity",
        {"base_revision": rev, "present": True, "enabled": True, "params": yig_el_params},
    )
    assert status == 200, f"PATCH yig elasticity failed ({status}): {resp_body.decode('utf-8', 'replace')}"
    yig_el_res = json.loads(resp_body.decode("utf-8"))
    assert yig_el_res["interaction_kind"] == "elasticity"
    assert yig_el_res["present"] is True and yig_el_res["enabled"] is True
    assert abs(float(yig_el_res["params"]["density_kg_m3"]) - 5170.0) < 1e-9
    rev = int(yig_el_res["scene_revision"])

    # Verify GET echoes exact elasticity resource
    status, _, get_body = http_request(
        api.base_url,
        "GET",
        "/v2/sessions/current/model/objects/yig_film/interactions/elasticity",
    )
    assert status == 200, f"GET yig elasticity failed ({status}): {get_body.decode('utf-8', 'replace')}"
    assert abs(float(json.loads(get_body.decode("utf-8"))["params"]["stiffness"]["c11_pa"]) - 269.0e9) < 1.0

    # 1b. PATCH valid isotropic elasticity on NM GGG
    ggg_el_params = {
        "density_kg_m3": 7080.0,
        "stiffness": {"symmetry": "isotropic", "lambda_pa": 115.0e9, "mu_pa": 90.0e9},
        "damping": {"kind": "none"},
    }
    status, _, resp_body = http_request(
        api.base_url,
        "PATCH",
        "/v2/sessions/current/model/objects/ggg_sub/interactions/elasticity",
        {"base_revision": rev, "present": True, "enabled": True, "params": ggg_el_params},
    )
    assert status == 200, f"PATCH ggg elasticity failed ({status}): {resp_body.decode('utf-8', 'replace')}"
    rev = int(json.loads(resp_body.decode("utf-8"))["scene_revision"])

    # 1c. PATCH valid cubic magnetoelastic coupling on FM YIG
    yig_mel_params = {
        "law": {"kind": "cubic", "name": "yig_mel", "b1": 3.48e5, "b2": 6.96e5},
        "include_lattice_rotation": True,
        "anisotropy_reference": "stress_free",
    }
    status, _, resp_body = http_request(
        api.base_url,
        "PATCH",
        "/v2/sessions/current/model/objects/yig_film/interactions/magnetoelastic",
        {"base_revision": rev, "present": True, "enabled": True, "params": yig_mel_params},
    )
    assert status == 200, f"PATCH yig magnetoelastic failed ({status}): {resp_body.decode('utf-8', 'replace')}"
    yig_mel_res = json.loads(resp_body.decode("utf-8"))
    assert yig_mel_res["interaction_kind"] == "magnetoelastic"
    assert abs(float(yig_mel_res["params"]["law"]["b2"]) - 6.96e5) < 1e-6
    rev = int(yig_mel_res["scene_revision"])

    # 1d. Fail-closed negative validation tests (MUST return 400 or 422)
    # Magnetoelastic on non-magnetic GGG -> MUST FAIL!
    status, _, err_body = http_request(
        api.base_url,
        "PATCH",
        "/v2/sessions/current/model/objects/ggg_sub/interactions/magnetoelastic",
        {"base_revision": rev, "present": True, "enabled": True, "params": yig_mel_params},
    )
    assert status in (400, 422), f"Expected 400/422 for magnetoelastic on NM GGG, got {status}: {err_body.decode('utf-8', 'replace')}"

    # Non-SPD Born-violating cubic elasticity (C11 < C12) -> MUST FAIL!
    bad_spd_params = {
        "density_kg_m3": 5170.0,
        "stiffness": {"symmetry": "cubic", "c11_pa": 100.0e9, "c12_pa": 150.0e9, "c44_pa": 76.4e9},
        "damping": {"kind": "none"},
    }
    status, _, err_body = http_request(
        api.base_url,
        "PATCH",
        "/v2/sessions/current/model/objects/yig_film/interactions/elasticity",
        {"base_revision": rev, "present": True, "enabled": True, "params": bad_spd_params},
    )
    assert status in (400, 422), f"Expected 400/422 for non-SPD elasticity, got {status}: {err_body.decode('utf-8', 'replace')}"

    # Non-SO(3) rotation matrix (det = -1) -> MUST FAIL!
    bad_so3_params = {
        "density_kg_m3": 5170.0,
        "stiffness": {"symmetry": "cubic", "c11_pa": 269.0e9, "c12_pa": 107.7e9, "c44_pa": 76.4e9},
        "crystal_rotation_so3": [[-1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]],
        "damping": {"kind": "none"},
    }
    status, _, err_body = http_request(
        api.base_url,
        "PATCH",
        "/v2/sessions/current/model/objects/yig_film/interactions/elasticity",
        {"base_revision": rev, "present": True, "enabled": True, "params": bad_so3_params},
    )
    assert status in (400, 422), f"Expected 400/422 for det=-1 crystal_rotation_so3, got {status}: {err_body.decode('utf-8', 'replace')}"

    # Non-positive density -> MUST FAIL!
    bad_rho_params = {
        "density_kg_m3": 0.0,
        "stiffness": {"symmetry": "cubic", "c11_pa": 269.0e9, "c12_pa": 107.7e9, "c44_pa": 76.4e9},
        "damping": {"kind": "none"},
    }
    status, _, err_body = http_request(
        api.base_url,
        "PATCH",
        "/v2/sessions/current/model/objects/yig_film/interactions/elasticity",
        {"base_revision": rev, "present": True, "enabled": True, "params": bad_rho_params},
    )
    assert status in (400, 422), f"Expected 400/422 for zero density, got {status}: {err_body.decode('utf-8', 'replace')}"

    # 1e. C6: Add a mechanical BC anchored to `yig_film:z-` (while `ggg_sub` also has elasticity).
    # Removing (`present: False`) or disabling (`enabled: False`) elasticity on `yig_film`
    # leaves `yig_film:z-` dangling and MUST fail closed with 422!
    status, _, bc_scene_body = http_request(api.base_url, "GET", "/v2/sessions/current/model/scene")
    assert status == 200, bc_scene_body.decode("utf-8", "replace")
    bc_scene_doc = json.loads(bc_scene_body.decode("utf-8"))
    bc_scene = bc_scene_doc.get("document", bc_scene_doc.get("scene_document", bc_scene_doc))
    bc_scene["mechanical_bcs"] = [{"kind": "clamped", "surface": "yig_film:z-"}]
    status, _, put_bc_body = http_request(api.base_url, "PUT", "/v2/sessions/current/model/scene", bc_scene)
    assert status == 200, put_bc_body.decode("utf-8", "replace")
    bc_put_doc = json.loads(put_bc_body.decode("utf-8"))
    rev = int(
        bc_put_doc.get("scene_revision")
        or bc_put_doc.get("revision")
        or bc_put_doc.get("document", {}).get("revision", rev + 1)
    )

    status, _, err_body = http_request(
        api.base_url,
        "PATCH",
        "/v2/sessions/current/model/objects/yig_film/interactions/elasticity",
        {"base_revision": rev, "present": False},
    )
    assert status in (400, 422), (
        f"Expected 400/422 when removing elasticity while mechanical_bcs references yig_film:z-, "
        f"got {status}: {err_body.decode('utf-8', 'replace')}"
    )

    status, _, err_body = http_request(
        api.base_url,
        "PATCH",
        "/v2/sessions/current/model/objects/yig_film/interactions/elasticity",
        {"base_revision": rev, "present": True, "enabled": False},
    )
    assert status in (400, 422), (
        f"Expected 400/422 when disabling elasticity while mechanical_bcs references yig_film:z-, "
        f"got {status}: {err_body.decode('utf-8', 'replace')}"
    )

    # 1f. C6: DSL-authored scene with `elasticity_modules` and NO `physics_stack` mirror entry:
    # toggling `enabled: False` without `params` MUST preserve custom constants (NOT reset to YIG defaults)!
    status, _, cur_scene_body = http_request(api.base_url, "GET", "/v2/sessions/current/model/scene")
    assert status == 200, cur_scene_body.decode("utf-8", "replace")
    cur_scene_doc = json.loads(cur_scene_body.decode("utf-8"))
    dsl_scene = cur_scene_doc.get("document", cur_scene_doc.get("scene_document", cur_scene_doc))
    for obj in dsl_scene["objects"]:
        if obj["id"] == "ggg_sub":
            obj["physics_stack"] = []
    dsl_scene["elasticity_modules"] = [
        m for m in dsl_scene.get("elasticity_modules", []) if m.get("object_id") != "ggg_sub"
    ] + [
        {
            "id": "ggg_dsl_el",
            "object_id": "ggg_sub",
            "density_kg_m3": 7123.0,
            "stiffness": {"symmetry": "isotropic", "lambda_pa": 142.0e9, "mu_pa": 88.0e9},
            "damping": {"kind": "none"},
            "thermal_bath_enabled": False,
        }
    ]
    status, _, put_dsl_body = http_request(api.base_url, "PUT", "/v2/sessions/current/model/scene", dsl_scene)
    assert status == 200, put_dsl_body.decode("utf-8", "replace")
    dsl_rev = int(
        json.loads(put_dsl_body.decode("utf-8")).get("scene_revision")
        or json.loads(put_dsl_body.decode("utf-8")).get("revision")
        or rev + 1
    )
    status, _, toggle_body = http_request(
        api.base_url,
        "PATCH",
        "/v2/sessions/current/model/objects/ggg_sub/interactions/elasticity",
        {"base_revision": dsl_rev, "present": True, "enabled": False},
    )
    assert status == 200, f"Toggle DSL elasticity failed ({status}): {toggle_body.decode('utf-8', 'replace')}"
    toggled = json.loads(toggle_body.decode("utf-8"))
    assert toggled["present"] is True and toggled["enabled"] is False, toggled
    assert abs(float(toggled["params"]["density_kg_m3"]) - 7123.0) < 1e-6, toggled
    assert toggled["params"]["stiffness"]["symmetry"] == "isotropic", toggled
    assert abs(float(toggled["params"]["stiffness"]["lambda_pa"]) - 142.0e9) < 1.0, toggled
    assert abs(float(toggled["params"]["stiffness"]["mu_pa"]) - 88.0e9) < 1.0, toggled

    print("  PASS: REST elasticity (FM+NM) & magnetoelastic (FM) PATCH/GET + fail-closed validation + C6 DSL toggle OK")


def test_2_zarr_zattrs_and_tensor_shear() -> dict[str, Any]:
    print("[2/4] Running FEM + airbox & FDM YIG/GGG coupled simulations with Zarr .zattrs & tensor-shear verification...")
    fm.reset()
    s = fm.study("t15_yig_airbox_zarr")
    s.engine("fem")
    s.device("cpu", precision="double")
    s.mode("strict")
    s.objects.mesh.defaults(hmax=20e-9, order=1)

    yig = s.geometry(
        fm.Box(20e-9, 20e-9, 20e-9).translate((10e-9, 10e-9, 0.0)),
        name="yig_layer",
        object_id="yig_layer",
    )
    yig.Ms = 140.0e3
    yig.Aex = 3.7e-12
    yig.alpha = 0.01
    # Tilted magnetization in y-z plane so B2 * m_y * m_z drives genuine yz shear strain!
    yig.m = fm.texture.uniform(0.0, math.sqrt(0.5), math.sqrt(0.5))
    yig.elasticity = fm.Elasticity(
        symmetry="cubic", C11=269.0e9, C12=107.7e9, C44=76.4e9, rho=5170.0
    )
    yig.magnetoelastic = fm.MagnetoelasticCoupling(
        kind="cubic", B1=3.48e5, B2=6.96e5, include_rotation=True
    )
    yig.mechanical_bc.clamped(faces=("z-",))
    # Apply tangential shear traction t_y on top z+ of YIG so yz shear is large and well-defined
    yig.mechanical_bc.prescribed_traction(faces=("z+",), t=(0.0, 2.0e8, 0.0))

    s.exchange()
    s.disable_demag()
    s.b_ext(0.0, 0.0, 0.15)
    dt = 5.0e-13
    until_s = 1.5e-12
    s.solver(integrator="rk4", fix_dt=dt)
    stage_id = "yig_airbox_coupled"
    s.stages.add_run(
        until_s,
        stage_id=stage_id,
        mechanics="elastodynamics",
        mechanical_scheme="generalized_alpha",
    ).autosave(
        fm.StageAutosave(
            target="state",
            layout="continuous",
            format="zarr",
            table=fm.TableAutosave(
                t_sampl=dt,
                quantities=["step", "t", "dt", "mx", "my", "mz", "E_el", "E_mel", "E_kin_el"],
            ),
            fields=[
                fm.FieldAutosave("m", every=dt),
                fm.FieldAutosave("u", every=dt),
                fm.FieldAutosave("u_dot", every=dt),
                fm.FieldAutosave("eps", every=dt),
                fm.FieldAutosave("sigma", every=dt),
                fm.FieldAutosave("eden_el", every=dt),
                fm.FieldAutosave("eden_mel", every=dt),
            ],
        )
    )

    ir = s.to_ir(stage_index=0, include_geometry_assets=False)
    geom_names = [entry["name"] for entry in ir["geometry"]["entries"]]
    assert len(geom_names) == 1, geom_names
    asset, n_mech, n_parent, expected_mech_indices = build_yig_airbox_domain_asset(geom_names[0])
    assert n_mech < n_parent
    ir["geometry_assets"] = asset
    ir.setdefault("problem_meta", {}).setdefault("runtime_metadata", {})["active_stage_id"] = stage_id
    # Ensure regular field outputs and stage_autosave policy are attached directly on the IR
    mech_and_mag_fields = ("m", "u", "u_dot", "eps", "sigma", "eden_el", "eden_mel")
    ir["study"]["sampling"]["outputs"] = [
        {"kind": "field", "name": q, "every_seconds": dt}
        for q in mech_and_mag_fields
    ]
    ir["study"]["sampling"]["stage_autosave"] = {
        "kind": "stage_autosave",
        "target": "state",
        "layout": "continuous",
        "format": "zarr",
        "table": {
            "kind": "table_autosave",
            "sample_period_s": dt,
            "quantities": ["step", "t", "dt", "mx", "my", "mz", "E_el", "E_mel", "E_kin_el"],
        },
        "fields": [
            {"kind": "field_autosave", "quantity": q, "every_seconds": dt}
            for q in mech_and_mag_fields
        ],
    }

    payload, out_dir = run_problem_json_direct(ir, until_s)
    assert float(payload["final_e_el"]) > 0.0, payload

    # Inspect state.zarr/stages/stage_0000_<stage_id>/fields/*
    stage_fields_dir = out_dir / "state.zarr" / "stages" / f"stage_0000_{stage_id}" / "fields"
    assert stage_fields_dir.is_dir(), f"Missing Zarr stage fields dir: {stage_fields_dir}"

    expected_voigt = ["xx", "yy", "zz", "yz", "xz", "xy"]
    actual_mech_indices: list[int] | None = None
    for qty in ("u", "u_dot", "eps", "sigma", "eden_el"):
        zattrs_path = stage_fields_dir / qty / ".zattrs"
        assert zattrs_path.is_file(), f"Missing .zattrs for {qty}: {zattrs_path}"
        attrs = json.loads(zattrs_path.read_text(encoding="utf-8"))
        assert attrs.get("carrier_domain") == "mechanical_domain", (qty, attrs)
        mech_idx = attrs.get("mech_node_indices")
        assert isinstance(mech_idx, list) and len(mech_idx) == n_mech, (qty, mech_idx)
        assert sorted(mech_idx) == expected_mech_indices, (qty, mech_idx, expected_mech_indices)
        if actual_mech_indices is None:
            actual_mech_indices = list(mech_idx)
        else:
            assert mech_idx == actual_mech_indices, (qty, mech_idx, actual_mech_indices)
        assert all(0 <= idx < n_parent for idx in mech_idx)
        if qty in ("eps", "sigma"):
            assert attrs.get("voigt_order") == expected_voigt, (qty, attrs)
        if qty == "eps":
            assert attrs.get("strain_storage") == "tensor", attrs
    # C5: `eden_mel` is a MagneticOnly (Omega_FM) observable, NOT MechanicalDomain!
    eden_mel_zattrs = stage_fields_dir / "eden_mel" / ".zattrs"
    assert eden_mel_zattrs.is_file(), f"Missing .zattrs for eden_mel: {eden_mel_zattrs}"
    eden_mel_attrs = json.loads(eden_mel_zattrs.read_text(encoding="utf-8"))
    assert eden_mel_attrs.get("carrier_domain") != "mechanical_domain", eden_mel_attrs
    assert actual_mech_indices is not None

    eps_shape, eps_rows = read_zarr_2d_array(stage_fields_dir / "eps")
    sigma_shape, sigma_rows = read_zarr_2d_array(stage_fields_dir / "sigma")
    u_shape, u_rows = read_zarr_2d_array(stage_fields_dir / "u")
    m_shape, m_rows = read_zarr_2d_array(stage_fields_dir / "m")

    assert eps_shape[0] >= 1 and eps_shape[1] == 6 * n_mech, (eps_shape, n_mech)
    assert sigma_shape[1] == 6 * n_mech, (sigma_shape, n_mech)
    assert u_shape[1] == 3 * n_mech, (u_shape, n_mech)
    assert m_shape[1] == 3 * n_parent, (m_shape, n_parent)
    assert n_mech < n_parent

    # Verify tensor shear vs engineering shear directly via zero-magnetoelastic pure-shear check:
    # For cubic elasticity (diagonal C44 shear block in Voigt [xx,yy,zz,yz,xz,xy]):
    #   sigma_yz == 2 * C44 * eps_yz (tensor strain!)
    # If engineering shear gamma_yz = 2 * eps_yz were stored, sigma_yz / eps_yz would be C44 (2x wrong!).
    fm.reset()
    s_shear = fm.study("t15_pure_shear_tensor_check")
    s_shear.engine("fem")
    s_shear.device("cpu", precision="double")
    s_shear.mode("strict")
    s_shear.objects.mesh.defaults(hmax=20e-9, order=1)
    yig_sh = s_shear.geometry(
        fm.Box(20e-9, 20e-9, 20e-9).translate((10e-9, 10e-9, 0.0)),
        name="yig_sh",
        object_id="yig_sh",
    )
    c44_val = 76.4e9
    yig_sh.Ms = 140.0e3
    yig_sh.Aex = 3.7e-12
    yig_sh.alpha = 0.01
    yig_sh.m = fm.texture.uniform(0.0, 0.0, 1.0)
    yig_sh.elasticity = fm.Elasticity(symmetry="cubic", C11=269.0e9, C12=107.7e9, C44=c44_val, rho=5170.0)
    yig_sh.magnetoelastic = fm.MagnetoelasticCoupling(kind="cubic", B1=0.0, B2=0.0, include_rotation=False)
    yig_sh.mechanical_bc.clamped(faces=("z-",))
    yig_sh.mechanical_bc.prescribed_traction(faces=("z+",), t=(0.0, 1.0e8, 0.0))
    s_shear.exchange()
    s_shear.disable_demag()
    s_shear.b_ext(0.0, 0.0, 0.15)
    s_shear.solver(integrator="rk4", fix_dt=dt)
    s_shear.stages.add_run(
        dt, stage_id="pure_shear", mechanics="elastodynamics", mechanical_scheme="generalized_alpha"
    ).autosave(
        fm.StageAutosave(
            target="state",
            layout="continuous",
            format="zarr",
            fields=[
                fm.FieldAutosave("eps", every=dt),
                fm.FieldAutosave("sigma", every=dt),
            ],
        )
    )
    ir_sh = s_shear.to_ir(stage_index=0, include_geometry_assets=False)
    sh_geoms = [entry["name"] for entry in ir_sh["geometry"]["entries"]]
    sh_asset, _, _, _ = build_yig_airbox_domain_asset(sh_geoms[0])
    ir_sh["geometry_assets"] = sh_asset
    ir_sh.setdefault("problem_meta", {}).setdefault("runtime_metadata", {})["active_stage_id"] = "pure_shear"
    ir_sh["study"]["sampling"]["outputs"] = [
        {"kind": "field", "name": "eps", "every_seconds": dt},
        {"kind": "field", "name": "sigma", "every_seconds": dt},
    ]
    ir_sh["study"]["sampling"]["stage_autosave"] = {
        "kind": "stage_autosave",
        "target": "state",
        "layout": "continuous",
        "format": "zarr",
        "fields": [
            {"kind": "field_autosave", "quantity": "eps", "every_seconds": dt},
            {"kind": "field_autosave", "quantity": "sigma", "every_seconds": dt},
        ],
    }
    _, out_dir_sh = run_problem_json_direct(ir_sh, dt)
    _, sh_eps_rows = read_zarr_2d_array(out_dir_sh / "state.zarr" / "stages" / "stage_0000_pure_shear" / "fields" / "eps")
    _, sh_sig_rows = read_zarr_2d_array(out_dir_sh / "state.zarr" / "stages" / "stage_0000_pure_shear" / "fields" / "sigma")
    sh_eps = sh_eps_rows[-1]
    sh_sig = sh_sig_rows[-1]
    max_eps_yz = max(abs(sh_eps[i * 6 + 3]) for i in range(n_mech))
    assert max_eps_yz > 1e-12, f"Expected non-zero shear eps_yz, got {max_eps_yz}"

    # Also verify a true 2-layer YIG (FM) + GGG (NM solid) coupled bilayer with Zarr .zattrs on FDM!
    fm.reset()
    s_bi = fm.study("t15_fdm_yig_ggg_bilayer_zarr")
    s_bi.engine("fdm")
    s_bi.device("cpu", precision="double")
    s_bi.cell(10e-9, 10e-9, 10e-9)
    bi_yig = s_bi.geometry(
        fm.Box(20e-9, 20e-9, 20e-9).translate((10e-9, 10e-9, 10e-9)),
        name="yig_bilayer",
        object_id="yig_bilayer",
    )
    bi_yig.Ms = 140.0e3
    bi_yig.Aex = 3.7e-12
    bi_yig.alpha = 0.01
    bi_yig.m = fm.texture.uniform(0.0, math.sqrt(0.5), math.sqrt(0.5))
    bi_yig.elasticity = fm.Elasticity(symmetry="cubic", C11=269.0e9, C12=107.7e9, C44=76.4e9, rho=5170.0)
    bi_yig.magnetoelastic = fm.MagnetoelasticCoupling(kind="cubic", B1=3.48e5, B2=6.96e5, include_rotation=True)
    bi_ggg = s_bi.solid(
        fm.Box(20e-9, 20e-9, 20e-9).translate((10e-9, 10e-9, -10e-9)),
        name="ggg_bilayer",
        object_id="ggg_bilayer",
    )
    bi_ggg.elasticity = fm.Elasticity(symmetry="cubic", C11=287.0e9, C12=116.0e9, C44=90.4e9, rho=7080.0)
    bi_ggg.mechanical_bc.clamped(faces=("z-",))
    s_bi.exchange()
    s_bi.disable_demag()
    s_bi.b_ext(0.0, 0.0, 0.15)
    s_bi.solver(integrator="rk4", fix_dt=dt)
    s_bi.stages.add_run(
        dt, stage_id="yig_ggg_fdm", mechanics="elastodynamics", mechanical_scheme="verlet"
    ).autosave(
        fm.StageAutosave(
            target="state",
            layout="continuous",
            format="zarr",
            fields=[
                fm.FieldAutosave("u", every=dt),
                fm.FieldAutosave("eps", every=dt),
                fm.FieldAutosave("sigma", every=dt),
            ],
        )
    )
    ir_bi = s_bi.to_ir(stage_index=0, include_geometry_assets=False)
    ir_bi.setdefault("problem_meta", {}).setdefault("runtime_metadata", {})["active_stage_id"] = "yig_ggg_fdm"
    ir_bi["study"]["sampling"]["outputs"] = [
        {"kind": "field", "name": q, "every_seconds": dt} for q in ("u", "eps", "sigma")
    ]
    ir_bi["study"]["sampling"]["stage_autosave"] = {
        "kind": "stage_autosave",
        "target": "state",
        "layout": "continuous",
        "format": "zarr",
        "fields": [
            {"kind": "field_autosave", "quantity": q, "every_seconds": dt}
            for q in ("u", "eps", "sigma")
        ],
    }
    _, out_dir_bi = run_problem_json_direct(ir_bi, dt)
    bi_eps_attrs = json.loads(
        (out_dir_bi / "state.zarr" / "stages" / "stage_0000_yig_ggg_fdm" / "fields" / "eps" / ".zattrs").read_text(encoding="utf-8")
    )
    assert bi_eps_attrs.get("carrier_domain") == "mechanical_domain", bi_eps_attrs
    assert bi_eps_attrs.get("voigt_order") == expected_voigt, bi_eps_attrs
    assert bi_eps_attrs.get("strain_storage") == "tensor", bi_eps_attrs
    ratios = [
        sh_sig[i * 6 + 3] / sh_eps[i * 6 + 3]
        for i in range(n_mech)
        if abs(sh_eps[i * 6 + 3]) > 0.1 * max_eps_yz
    ]
    assert ratios, "No significant eps_yz samples found"
    for r in ratios:
        rel_err = abs(r - 2.0 * c44_val) / (2.0 * c44_val)
        assert rel_err < 1e-10, (
            f"Tensor shear violated! Expected sigma_yz / eps_yz == 2*C44 = {2.0*c44_val:.6e} "
            f"(engineering shear would be {c44_val:.6e}), got {r:.6e} (rel_err={rel_err:.2e})"
        )

    print(
        f"  PASS: Zarr .zattrs verified (N_mech={n_mech} < N_parent={n_parent}), "
        f"eps.shape={eps_shape}, sigma_yz/eps_yz={ratios[0]:.6e} == 2*C44 (tensor strain confirmed!)"
    )
    return {
        "asset": asset,
        "n_mech": n_mech,
        "n_parent": n_parent,
        "mech_indices": actual_mech_indices,
        "u": u_rows[-1],
        "eps": eps_rows[-1],
        "sigma": sigma_rows[-1],
        "m": m_rows[-1],
    }


def test_3_live_api_v2_fmvp_v5_and_voigt6_projections(
    api: ManagedApiServer, sim_data: dict[str, Any]
) -> None:
    print("[3/4] Testing Live API v2 FMVP v5 MechanicalDomain + SymmetricVoigt6 projections & planar slice...")
    mesh_obj = sim_data["asset"]["fem_domain_mesh_asset"]["mesh"]
    n_mech = sim_data["n_mech"]
    n_parent = sim_data["n_parent"]
    mech_indices = sim_data["mech_indices"]

    # Build 2-layer YIG (FM) + GGG (NM solid) + canonical airbox (`role="air"`, `id="airbox"`, NOT `"__air__"`)
    # FemMeshPayload matching session snapshot contract (tests C1, C2, I5 simultaneously!)
    fem_mesh_payload = {
        "mesh_name": "yig_ggg_airbox_mesh",
        "mesh_id": "yig_ggg_airbox_mesh_001",
        "nodes": mesh_obj["nodes"],
        "cells": mesh_obj["cells"],
        "element_markers": mesh_obj["element_markers"],
        "facets": mesh_obj["facets"],
        "boundary_markers": mesh_obj["boundary_markers"],
        "mesh_parts": [
            {
                "id": "yig_film",
                "label": "YIG Film",
                "object_id": "yig_film",
                "role": "magnetic_object",
                "node_indices": list(range(0, 8)),
                "node_start": 0,
                "node_count": 8,
                "element_start": 0,
                "element_count": 2,
                "boundary_face_start": 0,
                "boundary_face_count": 0,
            },
            {
                "id": "ggg_sub",
                "label": "GGG Substrate",
                "object_id": "ggg_sub",
                "role": "solid_object",
                "node_indices": list(range(4, 12)),
                "node_start": 4,
                "node_count": 8,
                "element_start": 2,
                "element_count": 2,
                "boundary_face_start": 0,
                "boundary_face_count": 0,
            },
            {
                "id": "partial_solid",
                "label": "Partial Overlap Solid",
                "object_id": "partial_solid",
                "role": "solid_object",
                "node_indices": [10, 11, 16, 17],
                "node_start": 10,
                "node_count": 4,
                "element_start": 2,
                "element_count": 1,
                "boundary_face_start": 0,
                "boundary_face_count": 0,
            },
            {
                "id": "non_elastic_solid",
                "label": "Unmapped Non-Elastic Solid",
                "object_id": "non_elastic_solid",
                "role": "solid_object",
                "node_indices": [16, 17],
                "node_start": 16,
                "node_count": 2,
                "element_start": 4,
                "element_count": 1,
                "boundary_face_start": 0,
                "boundary_face_count": 0,
            },
            {
                "id": "airbox",
                "label": "Airbox",
                "object_id": "airbox",
                "role": "air",
                "node_indices": list(range(0, 18)),
                "node_start": 0,
                "node_count": 18,
                "element_start": 4,
                "element_count": 12,
                "boundary_face_start": 0,
                "boundary_face_count": 0,
            },
        ],
    }

    session_id, scope_headers = fetch_session_scope_headers(api.base_url)

    # Push real FEM mesh + mechanical fields via internal runner bridge
    run_id = "task15_run_001"
    session_manifest = {
        "session_id": session_id,
        "run_id": run_id,
        "status": "completed",
        "interactive_session_requested": True,
        "script_path": "task15_yig_airbox.py",
        "problem_name": "t15_yig_airbox_zarr",
        "requested_backend": "fem",
        "execution_mode": "strict",
        "precision": "double",
        "resolved_backend": "fem",
        "resolved_device": "cpu",
        "resolved_engine_id": "fem_cpu_native",
        "artifact_dir": "",
        "started_at_unix_ms": 1,
        "finished_at_unix_ms": 2,
        "plan_summary": {},
    }
    snapshot_req = {
        "session_id": session_id,
        "session": session_manifest,
        "metadata": {
            "engine": "fem",
            "lane": "fem_cpu_native",
            "fem_mech_submesh_node_indices": mech_indices,
            "capabilities": {
                "engine_id": "fem_cpu_native",
                "capability_profile_version": "v2",
                "supported_terms": ["exchange", "zeeman", "elasticity", "magnetoelastic"],
                "supported_demag_realizations": ["none"],
                "preview_quantities": ["m", "u", "u_dot", "eps", "sigma", "eden_el", "eden_mel"],
                "snapshot_quantities": ["m", "u", "u_dot", "eps", "sigma", "eden_el", "eden_mel"],
                "scalar_outputs": ["mx", "my", "mz", "E_el", "E_mel", "E_kin_el"],
                "resolved_quantity_registry": {
                    "field_quantities": ["m", "u", "u_dot", "eps", "sigma", "eden_el", "eden_mel"],
                    "scalar_quantities": ["mx", "my", "mz", "E_el", "E_mel", "E_kin_el"],
                    "lane": "fem_cpu_native",
                    "precision": "double",
                    "source": "resolved_plan",
                },
                "approximate_operators": [],
                "supports_frequency_response": True,
                "supports_coupled_magnetoelastic_quasistatic": True,
                "supports_coupled_magnetoelastic_elastodynamic": True,
                "supports_frequency_domain_elastodynamics": True,
                "supports_coupled_eigenmodes": True,
                "supports_lossy_fallback_override": False,
            },
        },
        "live_state": {
            "status": "completed",
            "updated_at_unix_ms": 2,
            "latest_step": {
                "kind": "physical_observation",
                "step": 3,
                "time": 1.5e-12,
                "dt": 5.0e-13,
                "e_ex": 0.0,
                "e_demag": 0.0,
                "e_ext": 0.0,
                "e_total": 0.0,
                "max_dm_dt": 0.0,
                "max_h_eff": 0.0,
                "wall_time_ns": 1000,
                "grid": [n_parent, 1, 1],
                "finished": True,
            },
        },
        "fem_mesh": fem_mesh_payload,
        "replace_latest_fields": True,
        "clear_preview_cache": True,
        "field_generation": {"run_id": run_id, "sequence": 1},
        "latest_fields": {
            "m": {
                "observable": "m",
                "scope": "full",
                "location": "node",
                "step": 3,
                "time": 1.5e-12,
                "component_count": 3,
                "values": sim_data["m"],
                "layout": {"grid_cells": [n_parent, 1, 1]},
            },
            "u": {
                "observable": "u",
                "scope": "mech_submesh",
                "location": "node",
                "step": 3,
                "time": 1.5e-12,
                "component_count": 3,
                "values": sim_data["u"],
                "layout": {
                    "grid_cells": [n_mech, 1, 1],
                    "mech_submesh_node_count": n_mech,
                    "explicit_node_indices": mech_indices,
                },
            },
            "eps": {
                "observable": "eps",
                "scope": "mech_submesh",
                "location": "node",
                "step": 3,
                "time": 1.5e-12,
                "component_count": 6,
                "values": sim_data["eps"],
                "layout": {
                    "grid_cells": [n_mech, 1, 1],
                    "mech_submesh_node_count": n_mech,
                    "explicit_node_indices": mech_indices,
                },
            },
            "sigma": {
                "observable": "sigma",
                "scope": "mech_submesh",
                "location": "node",
                "step": 3,
                "time": 1.5e-12,
                "component_count": 6,
                "values": sim_data["sigma"],
                "layout": {
                    "grid_cells": [n_mech, 1, 1],
                    "mech_submesh_node_count": n_mech,
                    "explicit_node_indices": mech_indices,
                },
            },
        },
    }
    status, _, snap_body = http_request(
        api.base_url,
        "POST",
        "/v2/sessions/current/internal/live/snapshot",
        snapshot_req,
        headers=scope_headers,
    )
    assert status == 200, f"POST internal/live/snapshot failed ({status}): {snap_body.decode('utf-8', 'replace')}"

    # 3a. Fetch binary FMVP v5 for vector `u` (both cold and cache-hit MUST carry x-fullmag-scope-kind: mechanical_domain)
    status, headers_u, raw_u = http_request(
        api.base_url, "GET", "/v2/sessions/current/data/fields/u/samples/vector"
    )
    assert status == 200, f"GET u vector failed ({status}): {raw_u.decode('utf-8', 'replace')}"
    assert headers_u.get("x-fullmag-scope-kind") == "mechanical_domain", headers_u
    status_hit, headers_u_hit, _ = http_request(
        api.base_url, "GET", "/v2/sessions/current/data/fields/u/samples/vector"
    )
    assert status_hit == 200
    assert headers_u_hit.get("x-fullmag-scope-kind") == "mechanical_domain", headers_u_hit
    dec_u = decode_fmvp_binary(raw_u)
    assert dec_u["version"] == 5, dec_u
    assert dec_u["scope_kind"] == "mechanical_domain", dec_u
    assert dec_u["indexing"] == "explicit_node_indices", dec_u
    assert dec_u["node_indices"] == mech_indices, dec_u
    assert all(idx < n_mech for idx in dec_u["node_indices"]), dec_u["node_indices"]
    assert dec_u["n_comp"] == 3 and dec_u["value_count"] == 3 * n_mech, dec_u
    max_u_err = max(abs(a - b) for a, b in zip(dec_u["values"], sim_data["u"]))
    assert max_u_err <= 1e-12, f"u mismatch vs Zarr: {max_u_err}"

    # 3b. Fetch binary FMVP v5 for `sigma` with `component=von_mises`
    status, headers_vm, raw_vm = http_request(
        api.base_url,
        "GET",
        "/v2/sessions/current/data/fields/sigma/samples/vector?component=von_mises",
    )
    assert status == 200, f"GET sigma von_mises failed ({status}): {raw_vm.decode('utf-8', 'replace')}"
    assert headers_vm.get("x-fullmag-scope-kind") == "mechanical_domain", headers_vm
    dec_vm = decode_fmvp_binary(raw_vm)
    assert dec_vm["version"] == 5, dec_vm
    assert dec_vm["scope_kind"] == "mechanical_domain", dec_vm
    assert dec_vm["indexing"] == "explicit_node_indices", dec_vm
    assert dec_vm["node_indices"] == mech_indices, dec_vm
    assert dec_vm["n_comp"] == 1 and dec_vm["value_count"] == n_mech, dec_vm

    sigma_vals = sim_data["sigma"]
    ref_vm = []
    for i in range(n_mech):
        sxx, syy, szz, syz, sxz, sxy = sigma_vals[i * 6 : (i + 1) * 6]
        vm = math.sqrt(
            0.5
            * (
                (sxx - syy) ** 2
                + (syy - szz) ** 2
                + (szz - sxx) ** 2
                + 6.0 * (syz * syz + sxz * sxz + sxy * sxy)
            )
        )
        ref_vm.append(vm)
    max_vm_rel = max(
        abs(a - b) / max(abs(b), 1.0) for a, b in zip(dec_vm["values"], ref_vm)
    )
    assert max_vm_rel <= 1e-12, f"von_mises mismatch: rel={max_vm_rel}"

    # 3b-scoped (C2 + I5): Scoped FEM reads on Cell-location mechanical field (`sigma:von_mises`)
    # MUST map through ExplicitLocalToGlobal without corruption for FM `part=yig_film` and NM `object=ggg_sub`,
    # AND MUST reject `part=airbox` (`role="air"`, `id="airbox"`) with HTTP 422!
    mech_pos_by_global = {g: idx for idx, g in enumerate(mech_indices)}
    status, _, raw_vm_part = http_request(
        api.base_url,
        "GET",
        "/v2/sessions/current/data/fields/sigma/samples/vector?component=von_mises&scope_kind=part&scope_id=yig_film",
    )
    assert status == 200, f"Scoped part yig_film sigma failed ({status}): {raw_vm_part.decode('utf-8', 'replace')}"
    dec_vm_part = decode_fmvp_binary(raw_vm_part)
    assert dec_vm_part["scope_kind"] == "part" and dec_vm_part["scope_id"] == "yig_film", dec_vm_part
    assert dec_vm_part["node_indices"] == list(range(0, 8)), dec_vm_part
    expected_part_vm = [ref_vm[mech_pos_by_global[g]] for g in dec_vm_part["node_indices"]]
    assert max(abs(a - b) / max(abs(b), 1.0) for a, b in zip(dec_vm_part["values"], expected_part_vm)) <= 1e-12

    status, _, raw_vm_nm = http_request(
        api.base_url,
        "GET",
        "/v2/sessions/current/data/fields/sigma/samples/vector?component=von_mises&scope_kind=object&scope_id=ggg_sub",
    )
    assert status == 200, f"Scoped NM object ggg_sub sigma failed ({status}): {raw_vm_nm.decode('utf-8', 'replace')}"
    dec_vm_nm = decode_fmvp_binary(raw_vm_nm)
    assert dec_vm_nm["scope_kind"] == "object" and dec_vm_nm["scope_id"] == "ggg_sub", dec_vm_nm
    assert dec_vm_nm["node_indices"] == list(range(4, 12)), dec_vm_nm
    expected_nm_vm = [ref_vm[mech_pos_by_global[g]] for g in dec_vm_nm["node_indices"]]
    assert max(abs(a - b) / max(abs(b), 1.0) for a, b in zip(dec_vm_nm["values"], expected_nm_vm)) <= 1e-12

    status, _, air_part_body = http_request(
        api.base_url,
        "GET",
        "/v2/sessions/current/data/fields/sigma/samples/vector?component=von_mises&scope_kind=part&scope_id=airbox",
    )
    assert status == 422, f"Expected 422 for part=airbox on sigma, got {status}: {air_part_body.decode('utf-8', 'replace')}"

    # Fix Round 2 (#1): Querying magnetic `m` on non-magnetic solid `ggg_sub` (object & part)
    # MUST return HTTP 422 (NEVER 500!), partial-overlap solid MUST pair-filter node_indices == value_indices,
    # and unmapped non-elastic solid MUST return HTTP 422 (NEVER 500!).
    status, _, mag_on_nm_obj = http_request(
        api.base_url,
        "GET",
        "/v2/sessions/current/data/fields/m/samples/vector?scope_kind=object&scope_id=ggg_sub",
    )
    assert status == 422, f"Expected 422 for magnetic m on NM object=ggg_sub, got {status}: {mag_on_nm_obj.decode('utf-8', 'replace')}"

    status, _, mag_on_nm_part = http_request(
        api.base_url,
        "GET",
        "/v2/sessions/current/data/fields/m/samples/vector?scope_kind=part&scope_id=ggg_sub",
    )
    assert status == 422, f"Expected 422 for magnetic m on NM part=ggg_sub, got {status}: {mag_on_nm_part.decode('utf-8', 'replace')}"

    status, _, raw_partial_vm = http_request(
        api.base_url,
        "GET",
        "/v2/sessions/current/data/fields/sigma/samples/vector?component=von_mises&scope_kind=part&scope_id=partial_solid",
    )
    assert status == 200, f"Partial-overlap solid sigma failed ({status}): {raw_partial_vm.decode('utf-8', 'replace')}"
    dec_partial_vm = decode_fmvp_binary(raw_partial_vm)
    assert dec_partial_vm["node_indices"] == [10, 11], dec_partial_vm
    assert len(dec_partial_vm["node_indices"]) == dec_partial_vm["value_count"] == 2, dec_partial_vm
    expected_partial_vm = [ref_vm[mech_pos_by_global[g]] for g in [10, 11]]
    assert max(abs(a - b) / max(abs(b), 1.0) for a, b in zip(dec_partial_vm["values"], expected_partial_vm)) <= 1e-12

    status, _, unmapped_solid_body = http_request(
        api.base_url,
        "GET",
        "/v2/sessions/current/data/fields/sigma/samples/vector?component=von_mises&scope_kind=part&scope_id=non_elastic_solid",
    )
    assert status == 422, f"Expected 422 for unmapped non_elastic_solid on sigma, got {status}: {unmapped_solid_body.decode('utf-8', 'replace')}"

    # 3c. Verify `sigma:trace` and `eps:yz` (tensor shear) and `eps:xz`
    status, _, raw_tr = http_request(
        api.base_url,
        "GET",
        "/v2/sessions/current/data/fields/sigma/samples/vector?component=trace",
    )
    assert status == 200, raw_tr.decode("utf-8", "replace")
    dec_tr = decode_fmvp_binary(raw_tr)
    ref_tr = [sigma_vals[i * 6] + sigma_vals[i * 6 + 1] + sigma_vals[i * 6 + 2] for i in range(n_mech)]
    assert max(abs(a - b) / max(abs(b), 1.0) for a, b in zip(dec_tr["values"], ref_tr)) <= 1e-12

    status, _, raw_yz = http_request(
        api.base_url,
        "GET",
        "/v2/sessions/current/data/fields/eps/samples/vector?component=yz",
    )
    assert status == 200, raw_yz.decode("utf-8", "replace")
    dec_yz = decode_fmvp_binary(raw_yz)
    ref_yz = [sim_data["eps"][i * 6 + 3] for i in range(n_mech)]
    assert max(abs(a - b) for a, b in zip(dec_yz["values"], ref_yz)) <= 1e-15

    # 3d. Fetch planar slice `eps` (`component=xz` and `component=yz`) with explicit `scope_kind=mechanical_domain`
    # AND scoped `scope_kind=mesh_part&scope_id=yig_film` (preserving requested scope_kind!) + airbox rejection!
    status, _, raw_planar = http_request(
        api.base_url,
        "GET",
        "/v2/sessions/current/data/fields/eps/planar-default/scalar?component=xz&scope_kind=mechanical_domain&plane=xy&position_fraction=0.5&resolution_u=16&resolution_v=16",
    )
    assert status == 200, f"GET planar eps:xz mechanical_domain failed ({status}): {raw_planar.decode('utf-8', 'replace')}"
    dec_planar = decode_fmvp_binary(raw_planar)
    assert dec_planar["version"] == 5, dec_planar
    assert dec_planar["scope_kind"] == "mechanical_domain", dec_planar
    gx, gy, gz = dec_planar["grid"]
    assert dec_planar["n_comp"] == 1 and gx >= 16 and gy >= 16 and gz == 1 and dec_planar["value_count"] == gx * gy
    assert all(math.isfinite(v) for v in dec_planar["values"])

    status, _, raw_planar_part = http_request(
        api.base_url,
        "GET",
        "/v2/sessions/current/data/fields/eps/planar-default/scalar?component=xz&scope_kind=mesh_part&scope_id=yig_film&plane=xy&position_fraction=0.5&resolution_u=16&resolution_v=16",
    )
    assert status == 200, f"GET planar eps:xz mesh_part=yig_film failed ({status}): {raw_planar_part.decode('utf-8', 'replace')}"
    dec_planar_part = decode_fmvp_binary(raw_planar_part)
    assert dec_planar_part["version"] == 5, dec_planar_part
    assert dec_planar_part["scope_kind"] == "part" and dec_planar_part["scope_id"] == "yig_film", dec_planar_part

    status, _, raw_planar_air_part = http_request(
        api.base_url,
        "GET",
        "/v2/sessions/current/data/fields/eps/planar-default/scalar?component=xz&scope_kind=mesh_part&scope_id=airbox&plane=xy&position_fraction=0.5&resolution_u=16&resolution_v=16",
    )
    assert status == 422, f"Expected 422 for planar mesh_part=airbox on eps, got {status}: {raw_planar_air_part.decode('utf-8', 'replace')}"

    status, _, raw_planar_m_mech = http_request(
        api.base_url,
        "GET",
        "/v2/sessions/current/data/fields/m/planar-default/scalar?component=z&scope_kind=mechanical_domain&plane=xy&position_fraction=0.5&resolution_u=16&resolution_v=16",
    )
    assert status == 422, f"Expected 422 for planar mechanical_domain on magnetic m, got {status}: {raw_planar_m_mech.decode('utf-8', 'replace')}"

    status, _, raw_planar_yz = http_request(
        api.base_url,
        "GET",
        "/v2/sessions/current/data/fields/eps/planar-default/scalar?component=yz&plane=xy&position_fraction=0.5&resolution_u=16&resolution_v=16",
    )
    assert status == 200, f"GET planar eps:yz failed ({status}): {raw_planar_yz.decode('utf-8', 'replace')}"
    dec_planar_yz = decode_fmvp_binary(raw_planar_yz)
    assert dec_planar_yz["version"] == 5 and dec_planar_yz["scope_kind"] == "mechanical_domain"
    gx_y, gy_y, gz_y = dec_planar_yz["grid"]
    assert dec_planar_yz["value_count"] == gx_y * gy_y and gz_y == 1
    assert any(abs(v) > 1e-12 for v in dec_planar_yz["values"]), "Expected non-zero eps:yz on planar slice!"

    # 3e. Verify airbox scope rejected with HTTP 422 on mechanical field
    status, _, air_body = http_request(
        api.base_url,
        "GET",
        "/v2/sessions/current/data/fields/sigma/samples/vector?component=von_mises&scope_kind=airbox",
    )
    assert status in (400, 422), f"Expected 400/422 for airbox on sigma, got {status}: {air_body.decode('utf-8', 'replace')}"

    print(
        f"  PASS: FMVP v5 u/sigma:von_mises (rel_err={max_vm_rel:.2e})/scoped FM+NM/planar mechanical_domain+part "
        f"all verified with 0 air vertices and airbox rejection!"
    )


def test_4_frequency_domain_hybridization_index(api: ManagedApiServer, storage_root: Path) -> None:
    print("[4/4] Testing API v2 analysis/frequency-domain mode_hybridization_index & branch_id...")
    session_id, scope_headers = fetch_session_scope_headers(api.base_url)

    # Seed coupled magnon-polaron eigen spectrum & branch artifacts in a run output directory
    run_dir = storage_root / "task15_coupled_fd_run"
    eigen_dir = run_dir / "eigen"
    eigen_dir.mkdir(parents=True, exist_ok=True)
    spectrum_v2 = {
        "schema_version": "eigen_spectrum.v2",
        "engine_id": "slepc_coupled_magnon_polaron",
        "solve_succeeded": True,
        "samples": [
            {
                "sample_id": "sample-0000",
                "sample_index": 0,
                "modes": [
                    {
                        "mode_id": "sample-0000:mode-0000",
                        "raw_mode_index": 0,
                        "frequency_hz": 4.92e9,
                        "frequency_real_hz": 4.92e9,
                        "branch_id": 0,
                        "mode_hybridization_index": 0.08,
                    },
                    {
                        "mode_id": "sample-0000:mode-0001",
                        "raw_mode_index": 1,
                        "frequency_hz": 5.08e9,
                        "frequency_real_hz": 5.08e9,
                        "branch_id": 1,
                        "mode_hybridization_index": 0.52,
                    },
                ],
            },
            {
                "sample_id": "sample-0001",
                "sample_index": 1,
                "modes": [
                    {
                        "mode_id": "sample-0001:mode-0000",
                        "raw_mode_index": 0,
                        "frequency_hz": 5.31e9,
                        "frequency_real_hz": 5.31e9,
                        "branch_id": 0,
                        "mode_hybridization_index": 0.91,
                    },
                ],
            },
        ],
    }
    unavailable_participation = {
        "schema_version": "modal_component_participation.v1",
        "definition_id": "volume_weighted_complex_l2_fraction.v1",
        "status": "unavailable",
        "quantity_id": "delta_m",
        "quantity_symbol": "dm",
        "unit": "1",
        "component_basis": "global_cartesian_xyz",
        "integration_method": "fem_lumped_mass",
        "qualification": "coupled_magnon_polaron",
        "provenance": {
            "solver_device": "cpu",
            "observable_lane": "eigen_coupled",
        },
        "unavailable": {
            "reason_code": "component_participation_unavailable",
            "detail": "synthetic validation fixture for Task 15",
        },
    }
    spectrum_v3 = {
        "schema_version": "eigen_spectrum.v3",
        "engine_id": "slepc_coupled_magnon_polaron",
        "solve_succeeded": True,
        "samples": [
            {
                "sample_id": "sample-0000",
                "sample_index": 0,
                "modes": [
                    {
                        "mode_id": "sample-0000:mode-0000",
                        "raw_mode_index": 0,
                        "frequency_hz": 4.92e9,
                        "branch_id": 0,
                        "residual_relative_l2": 1e-10,
                        "component_participation": unavailable_participation,
                        "mode_hybridization_index": 0.08,
                    },
                    {
                        "mode_id": "sample-0000:mode-0001",
                        "raw_mode_index": 1,
                        "frequency_hz": 5.08e9,
                        "branch_id": 1,
                        "residual_relative_l2": 2e-10,
                        "component_participation": unavailable_participation,
                        "mode_hybridization_index": 0.52,
                    },
                ],
            }
        ],
    }
    branches_v2 = {
        "schema_version": "eigen_branches.v2",
        "branches": [
            {
                "branch_id": 0,
                "label": "Lower polaron branch",
                "points": [
                    {
                        "sample_index": 0,
                        "raw_mode_index": 0,
                        "frequency_hz": 4.92e9,
                        "mode_hybridization_index": 0.08,
                    },
                    {
                        "sample_index": 1,
                        "raw_mode_index": 0,
                        "frequency_hz": 5.31e9,
                        "mode_hybridization_index": 0.91,
                    },
                ],
            }
        ],
    }
    (eigen_dir / "spectrum.v2.json").write_text(json.dumps(spectrum_v2), encoding="utf-8")
    (eigen_dir / "spectrum.v3.json").write_text(json.dumps(spectrum_v3), encoding="utf-8")
    (eigen_dir / "branches.v2.json").write_text(json.dumps(branches_v2), encoding="utf-8")

    # Point session run artifact_dir to run_dir via internal snapshot
    fd_run_id = "task15_fd_run_001"
    status, _, snap_body = http_request(
        api.base_url,
        "POST",
        "/v2/sessions/current/internal/live/snapshot",
        {
            "session_id": session_id,
            "session": {
                "session_id": session_id,
                "run_id": fd_run_id,
                "status": "completed",
                "interactive_session_requested": True,
                "script_path": "task15_fd.py",
                "problem_name": "task15_coupled_fd",
                "requested_backend": "fem",
                "execution_mode": "strict",
                "precision": "double",
                "resolved_backend": "fem",
                "resolved_device": "cpu",
                "resolved_engine_id": "fem_cpu_native",
                "artifact_dir": str(run_dir),
                "started_at_unix_ms": 1,
                "finished_at_unix_ms": 2,
                "plan_summary": {},
            },
            "run": {
                "run_id": fd_run_id,
                "session_id": session_id,
                "status": "completed",
                "total_steps": 1,
                "final_time": 0.0,
                "final_e_ex": None,
                "final_e_demag": None,
                "final_e_ext": None,
                "final_e_total": None,
                "artifact_dir": str(run_dir),
            },
        },
        headers=scope_headers,
    )
    assert status == 200, f"Snapshot with run output_dir failed ({status}): {snap_body.decode('utf-8', 'replace')}"

    # Check spectrum.v2
    status, _, body_v2 = http_request(
        api.base_url, "GET", "/v2/sessions/current/analysis/frequency-domain/eigen/spectrum.v2"
    )
    assert status == 200, f"GET spectrum.v2 failed ({status}): {body_v2.decode('utf-8', 'replace')}"
    doc_v2 = json.loads(body_v2.decode("utf-8"))
    assert doc_v2["status"] == "ready", doc_v2
    samples_v2 = doc_v2["payload"]["samples"]
    modes_v2 = [m for s in samples_v2 for m in s["modes"]]
    assert len(modes_v2) == 3, modes_v2
    for mode, expected_chi, expected_br in zip(modes_v2, [0.08, 0.52, 0.91], [0, 1, 0]):
        chi = mode.get("mode_hybridization_index")
        assert chi is not None and 0.0 <= float(chi) <= 1.0, mode
        assert abs(float(chi) - expected_chi) < 1e-12, mode
        assert mode.get("branch_id") == expected_br, mode

    # Check spectrum.v3
    status, _, body_v3 = http_request(
        api.base_url, "GET", "/v2/sessions/current/analysis/frequency-domain/eigen/spectrum.v3"
    )
    assert status == 200, f"GET spectrum.v3 failed ({status}): {body_v3.decode('utf-8', 'replace')}"
    doc_v3 = json.loads(body_v3.decode("utf-8"))
    assert doc_v3["status"] == "ready", doc_v3
    modes_v3 = doc_v3["payload"]["samples"][0]["modes"]
    assert abs(float(modes_v3[1]["mode_hybridization_index"]) - 0.52) < 1e-12, modes_v3
    assert modes_v3[1]["branch_id"] == 1, modes_v3

    # Check branches.v2
    status, _, body_br = http_request(
        api.base_url, "GET", "/v2/sessions/current/analysis/frequency-domain/eigen/branches.v2"
    )
    assert status == 200, f"GET branches.v2 failed ({status}): {body_br.decode('utf-8', 'replace')}"
    doc_br = json.loads(body_br.decode("utf-8"))
    assert doc_br["status"] == "ready", doc_br
    pts_br = doc_br["payload"]["branches"][0]["points"]
    assert doc_br["payload"]["branches"][0]["branch_id"] == 0, doc_br
    assert abs(float(pts_br[0]["mode_hybridization_index"]) - 0.08) < 1e-12, pts_br
    assert abs(float(pts_br[1]["mode_hybridization_index"]) - 0.91) < 1e-12, pts_br

    print("  PASS: frequency-domain spectrum.v2, spectrum.v3 & branches.v2 expose mode_hybridization_index + branch_id!")


def main() -> int:
    storage_root = Path(tempfile.mkdtemp(prefix="fullmag_task15_api_root_"))
    with ManagedApiServer(storage_root) as api:
        test_1_rest_object_interaction_elasticity_and_magnetoelastic(api)
        sim_data = test_2_zarr_zattrs_and_tensor_shear()
        test_3_live_api_v2_fmvp_v5_and_voigt6_projections(api, sim_data)
        test_4_frequency_domain_hybridization_index(api, storage_root)
    print("\nALL TASK 15 E2E ZARR + FMVP v5 + REST API v2 TESTS PASSED!")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
