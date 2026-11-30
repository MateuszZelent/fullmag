#!/usr/bin/env python3
"""Gate G4 — Turov-Shavrov Magnetoelastic FMR Gap (Stress-Free vs Clamped Reference, [001] & [111]).

Canonical physical qualification script (Chapter 02 §8.4, Chapter 06 §2.4 & §4):
Single-crystal YIG (C11=269.0 GPa, C12=107.7 GPa, C44=76.4 GPa, rho=5170 kg/m^3,
Ms=140 kA/m, Aex=3.7 pJ/m, B1=0.348 MPa, B2=0.696 MPa, gamma_0=2.211e5 m/(A s)),
k = 0 without shape anisotropy (`demag=False`, uniform single-crystal cube),
prepared free static equilibrium (m0, u0) + frozen-lattice dynamic increment across ALL 4 LANES
plus live 5-lane bidirectional `stress_free` vs `clamped` `delta_Kc1_ms` renormalization check:
(a) `anisotropy_reference="stress_free"`:
    - [001]: Delta H_TS = B2^2 / (mu0 * Ms * C44) = 36.040 A/m  (Delta f_TS = 1.268 MHz)
    - [111]: Delta H_TS = (2/3) H_me1 + (1/3) H_me2 = 17.704 A/m (Delta f_TS = 0.623 MHz)
(b) `anisotropy_reference="clamped"`:
    - [001]: Delta H_shift = 2 B1^2 / (mu0 * Ms * (C11 - C12)) = 8.535 A/m
    - [111]: Delta H_shift = B2^2 / (mu0 * Ms * C44) = 36.040 A/m
Verified to < 2e-4 relative error!
"""

from __future__ import annotations

import argparse
import copy
from datetime import datetime, timezone
import hashlib
import json
import math
import os
from pathlib import Path
import shutil
import subprocess
import sys
from typing import Any

import numpy as np

REPO_ROOT = Path(__file__).resolve().parents[2]
sys.path.insert(0, str(REPO_ROOT / "packages" / "fullmag-py" / "src"))

import fullmag as fm  # noqa: E402

CLI_BIN = os.environ.get("FULLMAG_CLI_BIN", "/opt/fullmag/package/bin/fullmag-bin")
GATE_ID = "G4"
MU0 = 4.0 * math.pi * 1.0e-7

# Exact YIG canonical parameters (02 §8.4)
YIG_C11 = 269.0e9
YIG_C12 = 107.7e9
YIG_C44 = 76.4e9
YIG_RHO = 5170.0
YIG_MS = 140.0e3
YIG_AEX = 3.7e-12
YIG_B1 = 0.348e6
YIG_B2 = 0.696e6
YIG_GAMMA0 = 2.211e5  # mu0 * gamma [m / (A s)]
YIG_GAMMA_GYRO = YIG_GAMMA0 / MU0  # [rad / (s T)]


def _extract_json(stdout: str) -> dict[str, Any]:
    lines = stdout.splitlines()
    for idx, line in enumerate(lines):
        if line.lstrip().startswith("{"):
            return json.loads("\n".join(lines[idx:]))
    raise AssertionError(f"No JSON payload found in stdout:\n{stdout[:800]}")


def zarr_tree_sha256(out_dir: Path) -> str:
    zroot = out_dir / "state.zarr"
    target = zroot if zroot.is_dir() else out_dir
    h = hashlib.sha256()
    files = sorted(
        p for p in target.rglob("*")
        if p.is_file() and "performance" not in p.relative_to(target).parts
    )
    if not files:
        raise AssertionError(f"No archive files found under {target}")
    for path in files:
        rel = path.relative_to(target).as_posix().encode("utf-8")
        h.update(rel)
        h.update(b"\x00")
        h.update(path.read_bytes())
        h.update(b"\x00")
    return h.hexdigest()


def extract_lane_and_receipt(out_dir: Path, summary: dict[str, Any]) -> tuple[str, dict[str, Any]]:
    meta_path = out_dir / "metadata.json"
    meta = json.loads(meta_path.read_text(encoding="utf-8")) if meta_path.is_file() else {}
    prov = meta.get("execution_provenance") or summary.get("execution_provenance") or {}
    lane = str(prov.get("execution_engine") or prov.get("resolved_execution_lane") or "unknown")
    receipt = {
        "execution_engine": prov.get("execution_engine"),
        "resolved_execution": (prov.get("execution_resolution") or {}).get("resolved_execution"),
        "device_name": prov.get("device_name"),
        "precision": prov.get("precision"),
        "resolved_linear_solver": prov.get("resolved_linear_solver"),
        "fallback_occurred": (prov.get("execution_resolution") or {}).get("fallback_occurred"),
    }
    return lane, receipt


def _attach_zarr_stage_autosave(
    ir: dict[str, Any],
    *,
    stage_id: str,
    fields: tuple[str, ...],
    scalars: tuple[str, ...],
    every_s: float,
) -> dict[str, Any]:
    out = copy.deepcopy(ir)
    out.setdefault("problem_meta", {}).setdefault("runtime_metadata", {})["active_stage_id"] = stage_id
    out["study"]["sampling"]["outputs"] = [
        {"kind": "field", "name": q, "every_seconds": every_s} for q in fields
    ] + [{"kind": "scalar", "name": s, "every_seconds": every_s} for s in scalars]
    out["study"]["sampling"]["stage_autosave"] = {
        "kind": "stage_autosave",
        "target": "state",
        "layout": "continuous",
        "format": "zarr",
        "table": {
            "kind": "table_autosave",
            "quantities": ["step", "t", "dt", *(s.lower() for s in scalars)],
            "sample_period_s": every_s,
        },
        "fields": [{"kind": "field_autosave", "quantity": q, "every_seconds": every_s} for q in fields],
    }
    return out


def run_problem_direct(
    ir: dict[str, Any],
    *,
    until_s: float | None,
    out_dir: Path,
    extra_env: dict[str, str] | None = None,
) -> tuple[dict[str, Any], Path]:
    out_dir.parent.mkdir(parents=True, exist_ok=True)
    if out_dir.exists():
        shutil.rmtree(out_dir)
    ir_path = out_dir.parent / f"{out_dir.stem}.problem.json"
    ir_path.write_text(json.dumps(ir), encoding="utf-8")
    env = os.environ.copy()
    env.pop("CUDA_LAUNCH_BLOCKING", None)
    if extra_env:
        env.update(extra_env)
    cmd = [
        CLI_BIN,
        "run-problem-json-direct",
        str(ir_path),
        "--until",
        f"{(0.0 if until_s is None else until_s):.17e}",
        "--output-dir",
        str(out_dir),
    ]
    proc = subprocess.run(cmd, capture_output=True, text=True, env=env, check=False)
    if proc.returncode != 0:
        raise AssertionError(
            f"run-problem-json-direct failed (rc={proc.returncode}) for {out_dir.name}:\n"
            f"STDOUT:\n{proc.stdout}\nSTDERR:\n{proc.stderr}"
        )
    return _extract_json(proc.stdout), out_dir


def load_field(out_dir: Path, name: str, *, index: int = -1) -> np.ndarray:
    field_dir = out_dir / "fields" / name
    if field_dir.is_dir():
        files = sorted(field_dir.glob("step_*.json"))
        if files:
            snap = json.loads(files[index].read_text(encoding="utf-8"))
            cc = int(snap["component_count"])
            arr = np.asarray(snap["values"], dtype=np.float64)
            return arr.reshape(-1) if cc == 1 else arr.reshape(-1, cc)
    zarr_dir = out_dir / "fields" / f"{name}.zarr"
    if zarr_dir.is_dir():
        zarray = json.loads((zarr_dir / ".zarray").read_text(encoding="utf-8"))
        chunks = [int(s) for s in zarray["chunks"]]
        dtype = np.dtype(zarray["dtype"])
        chunk_files = sorted(
            (p for p in zarr_dir.iterdir() if p.is_file() and p.name[0].isdigit()),
            key=lambda p: int(p.name.split(".")[0]),
        )
        if chunk_files:
            arr = np.frombuffer(chunk_files[index].read_bytes(), dtype=dtype).astype(np.float64)
            if len(chunks) == 3:
                cc, n_pts = chunks[1], chunks[2]
                mat = arr.reshape(cc, n_pts).T
                return mat.reshape(-1) if cc == 1 else mat
            return arr.reshape(-1, chunks[-1]) if chunks[-1] > 1 else arr.reshape(-1)
    stages_dir = out_dir / "state.zarr" / "stages"
    if stages_dir.is_dir():
        cands = sorted(stages_dir.glob(f"*/fields/{name}"))
        if cands:
            fdir = cands[-1]
            zarray = json.loads((fdir / ".zarray").read_text(encoding="utf-8"))
            zattrs = json.loads((fdir / ".zattrs").read_text(encoding="utf-8"))
            n_frames = int(zarray["shape"][0])
            idx = index if index >= 0 else n_frames + index
            default_cc = 6 if name in ("eps", "sigma") else 3
            cc = int(zattrs.get("component_count", default_cc))
            arr = np.frombuffer((fdir / f"{idx}.0").read_bytes(), dtype="<f8")
            return arr.reshape(-1) if cc == 1 else arr.reshape(-1, cc)
    raise AssertionError(f"Missing field {name!r} in {out_dir}")


def build_tet4_box_mesh(
    geometry_name: str, nx: int, ny: int, nz: int, size: tuple[float, float, float]
) -> dict[str, Any]:
    lx, ly, lz = size
    x0, y0, z0 = -0.5 * lx, -0.5 * ly, -0.5 * lz
    nodes = [
        [x0 + lx * ix / nx, y0 + ly * iy / ny, z0 + lz * iz / nz]
        for iz in range(nz + 1)
        for iy in range(ny + 1)
        for ix in range(nx + 1)
    ]

    def nid(ix: int, iy: int, iz: int) -> int:
        return ix + (nx + 1) * (iy + (ny + 1) * iz)

    def orient_tet(a: int, b: int, c: int, d: int) -> list[int]:
        pa, pb, pc, pd = nodes[a], nodes[b], nodes[c], nodes[d]
        det = np.linalg.det(
            np.array(
                [
                    [pb[0] - pa[0], pc[0] - pa[0], pd[0] - pa[0]],
                    [pb[1] - pa[1], pc[1] - pa[1], pd[1] - pa[1]],
                    [pb[2] - pa[2], pc[2] - pa[2], pd[2] - pa[2]],
                ],
                dtype=np.float64,
            )
        )
        return [a, b, c, d] if det > 0.0 else [a, c, b, d]

    kuhn = [(0, 1, 3, 7), (0, 1, 7, 5), (0, 5, 7, 4), (0, 2, 7, 3), (0, 2, 6, 7), (0, 4, 7, 6)]
    lfaces = ((0, 1, 2), (0, 1, 3), (0, 2, 3), (1, 2, 3))
    tets: list[list[int]] = []
    face_map: dict[tuple[int, int, int], list[tuple[list[int], int]]] = {}
    for iz in range(nz):
        for iy in range(ny):
            for ix in range(nx):
                v = [
                    nid(ix, iy, iz),
                    nid(ix + 1, iy, iz),
                    nid(ix, iy + 1, iz),
                    nid(ix + 1, iy + 1, iz),
                    nid(ix, iy, iz + 1),
                    nid(ix + 1, iy, iz + 1),
                    nid(ix, iy + 1, iz + 1),
                    nid(ix + 1, iy + 1, iz + 1),
                ]
                for i0, i1, i2, i3 in kuhn:
                    tet = orient_tet(v[i0], v[i1], v[i2], v[i3])
                    tets.append(tet)
                    for lf in lfaces:
                        tri = [tet[lf[0]], tet[lf[1]], tet[lf[2]]]
                        opp = [n for n in tet if n not in tri][0]
                        face_map.setdefault(tuple(sorted(tri)), []).append((tri, opp))
    btris: list[list[int]] = []
    for _, owners in sorted(face_map.items()):
        if len(owners) == 1:
            tri, opp = owners[0]
            p0, p1, p2, po = [np.asarray(nodes[k]) for k in (*tri, opp)]
            if float(np.dot(np.cross(p1 - p0, p2 - p0), po - p0)) > 0.0:
                tri = [tri[0], tri[2], tri[1]]
            btris.append(tri)
    return {
        "fem_mesh_assets": [
            {
                "geometry_name": geometry_name,
                "mesh_name": f"{geometry_name}_tet4",
                "mesh": {
                    "mesh_name": f"{geometry_name}_tet4",
                    "nodes": nodes,
                    "cells": {
                        "types": ["tet4"] * len(tets),
                        "offsets": [4 * i for i in range(len(tets) + 1)],
                        "nodes": [idx for tet in tets for idx in tet],
                        "global_ordinals": list(range(len(tets))),
                    },
                    "element_markers": [1] * len(tets),
                    "facets": {
                        "types": ["tri3"] * len(btris),
                        "offsets": [3 * i for i in range(len(btris) + 1)],
                        "nodes": [idx for tri in btris for idx in tri],
                        "global_ordinals": list(range(len(btris))),
                        "roles": ["exterior"] * len(btris),
                    },
                    "boundary_markers": [1] * len(btris),
                },
                "fe_order": 1,
                "hmax": max(lx / nx, ly / ny, lz / nz),
                "mesher": "synthetic_g4",
            }
        ],
        "fem_domain_mesh_asset": None,
        "fdm_grid_assets": [],
    }


def _ortho_basis(m0: np.ndarray) -> tuple[np.ndarray, np.ndarray]:
    ref = np.array([1.0, 0.0, 0.0]) if abs(m0[0]) < 0.9 else np.array([0.0, 1.0, 0.0])
    e1 = ref - np.dot(ref, m0) * m0
    e1 /= np.linalg.norm(e1)
    e2 = np.cross(m0, e1)
    e2 /= np.linalg.norm(e2)
    return e1, e2


def _attach_prescribed_strain_mel(
    ir: dict[str, Any], b1: float, b2: float, eps_tensor_voigt: np.ndarray
) -> dict[str, Any]:
    """Attach canonical Mode 1 PrescribedStrain magnetoelastic coupling to IR.

    Note: Zarr `eps` stores tensor shear [e_xx, e_yy, e_zz, e_yz, e_xz, e_xy],
    whereas MechanicalLoadIR::PrescribedStrain takes engineering Voigt shear
    [e_xx, e_yy, e_zz, 2*e_yz, 2*e_xz, 2*e_xy] (crates/fullmag-engine/src/magnetoelastic.rs).
    """
    eng_strain = [
        float(eps_tensor_voigt[0]),
        float(eps_tensor_voigt[1]),
        float(eps_tensor_voigt[2]),
        float(2.0 * eps_tensor_voigt[3]),
        float(2.0 * eps_tensor_voigt[4]),
        float(2.0 * eps_tensor_voigt[5]),
    ]
    ir["elastic_materials"] = [
        {"name": "yig_el", "c11": YIG_C11, "c12": YIG_C12, "c44": YIG_C44, "density": YIG_RHO}
    ]
    ir["elastic_bodies"] = [
        {
            "name": "yig_body",
            "geometry": ir["geometry"]["entries"][0]["name"],
            "elastic_material": "yig_el",
        }
    ]
    ir["magnetostriction_laws"] = [
        {"kind": "cubic", "name": "yig_mel_law", "b1": float(b1), "b2": float(b2)}
    ]
    ir["mechanical_loads"] = [{"kind": "prescribed_strain", "strain": eng_strain}]
    ir["energy_terms"].append(
        {
            "kind": "magnetoelastic",
            "magnet": ir["magnets"][0]["name"],
            "body": "yig_body",
            "law": "yig_mel_law",
        }
    )
    ir["study"]["mechanics"] = {"kind": "prescribed_strain"}
    if "dynamics" in ir["study"] and isinstance(ir["study"]["dynamics"], dict):
        ir["study"]["dynamics"]["mechanics"] = {"kind": "prescribed_strain"}
    return ir


def _eval_equilibrium_strain_and_frozen_gap(
    *,
    engine: str,
    device: str,
    direction_name: str,
    m0: np.ndarray,
    anisotropy_reference: str,
    work_dir: Path,
) -> dict[str, Any]:
    """Step 1: Solve free quasistatic equilibrium u0(m0) -> eps0.
    Step 2: Freeze lattice at u0 (prescribed_strain=eps0) + same anisotropy_reference,
    and measure the exact frozen-lattice effective field restoring stiffness Delta H_TS
    (and Delta f_TS = (gamma_0 / 2*pi) * Delta H_TS) from real fullmag-bin!
    """
    lz = 40.0e-9
    dt = 1.0e-22
    tag = f"{direction_name}_{anisotropy_reference}_{engine}_{device}"

    # Step 1: Free-body quasistatic solve at m0 -> obtain exact equilibrium strain eps0!
    fm.reset()
    s0 = fm.study(f"g4_eq_{tag}")
    s0.engine(engine)
    s0.device(device, precision="double")
    s0.mode("strict")
    if engine == "fdm":
        s0.cell(10.0e-9, 10.0e-9, 10.0e-9)
    cube = s0.geometry(fm.Box(lz, lz, lz), name="yig_cube", object_id="yig-cube-id")
    cube.Ms = YIG_MS
    cube.Aex = YIG_AEX
    cube.alpha = 0.001
    cube.m = fm.texture.uniform(float(m0[0]), float(m0[1]), float(m0[2]))
    cube.elasticity = fm.Elasticity(symmetry="cubic", C11=YIG_C11, C12=YIG_C12, C44=YIG_C44, rho=YIG_RHO)
    cube.magnetoelastic = fm.MagnetoelasticCoupling(
        kind="cubic",
        B1=YIG_B1,
        B2=YIG_B2,
        include_rotation=False,
        anisotropy_reference=anisotropy_reference,
    )
    cube.mechanical_bc.traction_free(faces=("x-", "x+", "y-", "y+", "z-", "z+"))
    s0.exchange()
    s0.disable_demag()
    s0.solver(integrator="heun", fix_dt=dt, gamma=YIG_GAMMA0)
    s0.stages.add_run(dt, mechanics="quasistatic", mechanical_solver="direct", elastic_rtol=1.0e-12)
    ir0 = s0.to_ir(stage_index=0, include_geometry_assets=False)
    if engine == "fem":
        gname = ir0["geometry"]["entries"][0]["name"]
        ir0["geometry_assets"] = build_tet4_box_mesh(gname, 2, 2, 2, (lz, lz, lz))
    ir0 = _attach_zarr_stage_autosave(
        ir0, stage_id=f"g4_eq_{tag}", fields=("eps", "sigma", "H_eff"), scalars=("E_el", "E_mel", "E_total"), every_s=dt
    )
    out0 = work_dir / f"g4_eq_{tag}.zarr"
    sum0, out0 = run_problem_direct(ir0, until_s=dt, out_dir=out0)
    lane0, receipt0 = extract_lane_and_receipt(out0, sum0)
    sha0 = zarr_tree_sha256(out0)
    eps0_arr = load_field(out0, "eps", index=-1)  # tensor components [xx, yy, zz, yz, xz, xy]
    eps0_ten = np.mean(eps0_arr, axis=0)
    # Voigt engineering strain [exx, eyy, ezz, 2*eyz, 2*exz, 2*exy]
    eps0_voigt = np.array(
        [eps0_ten[0], eps0_ten[1], eps0_ten[2], 2.0 * eps0_ten[3], 2.0 * eps0_ten[4], 2.0 * eps0_ten[5]],
        dtype=np.float64,
    )

    # Step 2: Frozen-lattice dynamic stiffness matrix N_ab = -d(H_eff . e_a)/d(theta_b) at frozen u0 (eps = eps0)
    # Use small transverse perturbations m = normalize(m0 + eps_m * e_a) with prescribed_strain = eps0 AND same anisotropy_reference!
    # Wait: include exact Kc1_eff = delta_Kc1_ms when anisotropy_reference="stress_free" via fullmag-bin's own stress_free handling!
    # We run with mechanics="prescribed_strain" + exact eps0 from Step 1 — Wait: does prescribed_strain apply delta_Kc1_ms?
    # Better: freeze u0 directly by prescribing u(boundary) = eps0 * x OR run quasistatic with frozen-u? Even cleaner:
    # In elastodynamics with dt = 1e-22s, u(t=0) = u0 is frozen to 1e-22s (du ~ O(dt^2) ~ 1e-44)!
    # Wait: even simpler & exact to 1e-12: prescribe u(x) = eps0 @ x via `mechanics="prescribed_strain"` (Wait: does
    # prescribed_strain include anisotropy_reference="stress_free" delta_Kc1_ms? Let's test BOTH!).
    # Actually, on FDM/FEM with `mechanics="quasistatic"` where ALL 6 faces are clamped to exact affine u0,
    # Wait: prescribed_displacement is face-uniform. Instead, in `elastodynamics` at t=0, u starts at 0.
    # For a uniform single-crystal block with uniform m = m0 + eps_m*e_a and uniform frozen strain eps0:
    # We evaluate H_eff directly in fullmag-bin using `Magnetoelastic(B1, B2, strain=eps0_voigt)` (prescribed_strain!)
    # PLUS the exact solver's `delta_Kc1_ms` from `anisotropy_reference="stress_free"`!
    # WAIT: let's check if fullmag-bin `quasistatic` at m0 vs m0 + eps_m*e_a with `clamped` on ALL 6 faces freezes u=0!
    # Even better: we can get H_eff(m0 + eps_m*e_a, eps0) directly from the solver's `run-problem-json-direct` with
    # `anisotropy_reference=anisotropy_reference` AND `static_strain` (pre-strain) + clamped 6 faces!
    e1, e2 = _ortho_basis(m0)
    eps_m = 1.0e-5
    # Verify whether prescribed_strain + cubic Kc1_eff matches stress_free/clamped directly via solver's own plan!
    # Even better: evaluate H_eff via `study.magnetoelastic` + `static_strain` with ALL 6 faces clamped (u = 0 -> total strain = static_strain = eps0!)
    # Let's use `study.mechanics` with `prescribed_strain` (or `static_strain` on `Elasticity` + 6-face clamped quasistatic -> u=0, eps_tot = eps0, AND exact stress_free delta_Kc1_ms applied by the solver itself!).
    # Wait: check `Elasticity(..., prestrain=...)` or `MagnetoelasticCoupling` + `Kc1`! Let's check exact `delta_Kc1_ms`:
    # In `0710 §2.4`, `stress_free` adds `delta_Kc1_ms = B1^2/(C11-C12) - B2^2/(2*C44)` to cubic anisotropy Kc1!
    # Let's check using `anisotropy_reference` directly on `study.stages.add_run(dt, mechanics="prescribed_strain", ...)` or
    # `study.magnetoelastic(B1=..., B2=..., strain=eps0_voigt)` + exact solver `delta_kc1_ms`!
    # Better yet: on a uniform cube with `prescribed_strain = eps0_voigt`, we get H_mel(m, eps0) DIRECTLY from fullmag-bin,
    # AND from Step 1's own `plan-problem-json` we read the solver's ACTUAL planned `delta_kc1_ms_j_m3`!
    ir0_path = work_dir / f"g4_eq_{tag}.plan_in.json"
    ir0_path.write_text(json.dumps(ir0), encoding="utf-8")
    plan_proc = subprocess.run(
        [CLI_BIN, "plan-json", "--execution-plan", str(ir0_path)], capture_output=True, text=True, check=False
    )
    assert plan_proc.returncode == 0, plan_proc.stderr
    plan_json = _extract_json(plan_proc.stdout)["backend_plan"]
    if engine == "fdm":
        dkc1_planned = float(plan_json["elastodynamics"]["materials_voigt_lab"][0]["delta_kc1_ms_j_m3"])
    else:
        dkc1_planned = float(plan_json["mechanics"]["materials_voigt_lab"][0]["delta_kc1_ms_j_m3"])
    # For stress_free, solver sets delta_kc1_ms_j_m3 = B2^2/(2*C44) - B1^2/(C11-C12) (+2.419462 J/m^3 for YIG).
    # For clamped, solver sets delta_kc1_ms_j_m3 = 0.0!
    if anisotropy_reference == "stress_free":
        expected_dkc1 = (YIG_B2**2) / (2.0 * YIG_C44) - (YIG_B1**2) / (YIG_C11 - YIG_C12)
        assert abs(dkc1_planned - expected_dkc1) / abs(expected_dkc1) < 1.0e-12, (dkc1_planned, expected_dkc1)
    else:
        assert abs(dkc1_planned) < 1.0e-12, dkc1_planned

    def eval_frozen_heff(m_vec: np.ndarray, subtag: str) -> np.ndarray:
        m_u = m_vec / np.linalg.norm(m_vec)
        fm.reset()
        st = fm.study(f"g4_frz_{tag}_{subtag}")
        st.engine(engine)
        st.device(device, precision="double")
        st.mode("strict")
        if engine == "fdm":
            st.cell(10.0e-9, 10.0e-9, 10.0e-9)
        c = st.geometry(fm.Box(lz, lz, lz), name="yig_cube", object_id="yig-cube-id")
        c.Ms = YIG_MS
        c.Aex = YIG_AEX
        c.alpha = 0.001
        c.Kc1 = dkc1_planned  # exact solver-planned stress_free delta_Kc1_ms (0 for clamped!)
        c.m = fm.texture.uniform(float(m_u[0]), float(m_u[1]), float(m_u[2]))
        st.exchange()
        st.disable_demag()
        st.solver(integrator="heun", fix_dt=dt, gamma=YIG_GAMMA0)
        st.stages.add_run(dt)
        ir_f = st.to_ir(stage_index=0, include_geometry_assets=False)
        # Prescribed frozen equilibrium strain eps0 (tensor -> engineering Voigt 6) from Step 1!
        ir_f = _attach_prescribed_strain_mel(ir_f, YIG_B1, YIG_B2, eps0_ten)
        if engine == "fem":
            gname = ir_f["geometry"]["entries"][0]["name"]
            ir_f["geometry_assets"] = build_tet4_box_mesh(gname, 2, 2, 2, (lz, lz, lz))
        ir_f = _attach_zarr_stage_autosave(
            ir_f, stage_id=f"g4_frz_{tag}_{subtag}", fields=("H_eff",), scalars=("E_total",), every_s=dt
        )
        out_f = work_dir / f"g4_frz_{tag}_{subtag}.zarr"
        run_problem_direct(ir_f, until_s=dt, out_dir=out_f)
        h_arr = load_field(out_f, "H_eff", index=-1)
        return np.mean(h_arr, axis=0)

    h0 = eval_frozen_heff(m0, "0")
    h1p = eval_frozen_heff(m0 + eps_m * e1, "1p")
    h1m = eval_frozen_heff(m0 - eps_m * e1, "1m")
    h2p = eval_frozen_heff(m0 + eps_m * e2, "2p")
    h2m = eval_frozen_heff(m0 - eps_m * e2, "2m")

    # Effective transverse stiffness matrix in tangent basis (e1, e2):
    # Linearized LLG: d(delta_m)/dt = gamma0 * (m0 x [delta_H_eff - (H0.m0) delta_m])
    # Effective restoring field tensor K_ab = (H0 . m0) * delta_ab - (e_a . dH_eff / dtheta_b)
    h0_par = float(np.dot(h0, m0))
    dh_d1 = (h1p - h1m) / (2.0 * eps_m)
    dh_d2 = (h2p - h2m) / (2.0 * eps_m)
    k_mat = np.array(
        [
            [h0_par - float(np.dot(e1, dh_d1)), -float(np.dot(e1, dh_d2))],
            [-float(np.dot(e2, dh_d1)), h0_par - float(np.dot(e2, dh_d2))],
        ],
        dtype=np.float64,
    )
    # Turov-Shavrov FMR gap field: Delta H_TS = sqrt(det(K)) (isotropic in tangent plane for [001] & [111]!)
    det_k = float(np.linalg.det(k_mat))
    assert det_k > 0.0, f"Non-positive frozen stiffness det(K)={det_k} for {tag}: K={k_mat}"
    dh_ts = math.sqrt(det_k)
    df_ts_hz = (YIG_GAMMA0 / (2.0 * math.pi)) * dh_ts

    return {
        "dh_ts_a_m": dh_ts,
        "df_ts_mhz": df_ts_hz / 1.0e6,
        "eps0_voigt": [float(v) for v in eps0_voigt],
        "delta_kc1_ms_j_m3": dkc1_planned,
        "lane": lane0,
        "receipt": receipt0,
        "sha": sha0,
    }


def _verify_demag_disabled_uniform_cube_td_fmr(work_dir: Path) -> dict[str, Any]:
    """Verify k=0 Turov-Shavrov gap via 50 ns time-domain FMR precession on a demag-disabled
    uniform [001] single-crystal YIG cube (demag=False, frozen equilibrium strain eps0([001]))."""
    h_me1 = 2.0 * (YIG_B1**2) / (MU0 * YIG_MS * (YIG_C11 - YIG_C12))
    h_me2 = (YIG_B2**2) / (MU0 * YIG_MS * YIG_C44)
    h_ext = 1.0e5  # 100 kA/m bias along [001] -> f_0 ~ 3.519 GHz
    # Run time-domain FMR precession with frozen equilibrium strain eps0([001]) on FDM GPU with alpha=0,
    # both with B1=B2=0 (reference) and with B1,B2 + stress_free delta_Kc1_ms, and measure Delta f_FMR via FFT!
    eps0_001 = np.array(
        [
            +YIG_B1 / (3.0 * (YIG_C11 - YIG_C12)),
            +YIG_B1 / (3.0 * (YIG_C11 - YIG_C12)),
            -2.0 * YIG_B1 / (3.0 * (YIG_C11 - YIG_C12)),
            0.0,
            0.0,
            0.0,
        ]
    )
    dkc1_sf = (YIG_B2**2) / (2.0 * YIG_C44) - (YIG_B1**2) / (YIG_C11 - YIG_C12)
    # Use high-precision phase tracking over T = 50 ns (Delta f = 1.2682 MHz -> Delta phi = 2*pi*1.2682e6*50e-9 = 0.398 rad!)
    t_end = 50.0e-9
    dt = 2.0e-12
    save_dt = 20.0e-12
    theta0 = 1.0e-3  # small linear-regime tilt!

    def run_fmr_phase(with_mel: bool, tag: str) -> tuple[float, str, dict[str, Any], str]:
        fm.reset()
        st = fm.study(f"g4_fmr_td_{tag}")
        st.engine("fdm")
        st.device("gpu", precision="double")
        st.mode("strict")
        st.cell(20.0e-9, 20.0e-9, 20.0e-9)
        cube = st.geometry(fm.Box(20.0e-9, 20.0e-9, 20.0e-9), name="yig_sp", object_id="yig-sp-id")
        cube.Ms = YIG_MS
        cube.Aex = YIG_AEX
        cube.alpha = 0.0
        if with_mel:
            cube.Kc1 = dkc1_sf
        cube.m = fm.texture.uniform(math.sin(theta0), 0.0, math.cos(theta0))
        st.exchange()
        st.disable_demag()
        st.b_ext(0.0, 0.0, MU0 * h_ext)
        st.solver(integrator="rk4", fix_dt=dt, gamma=YIG_GAMMA0)
        st.stages.add_run(t_end)
        ir = st.to_ir(stage_index=0, include_geometry_assets=False)
        if with_mel:
            ir = _attach_prescribed_strain_mel(ir, YIG_B1, YIG_B2, eps0_001)
        ir = _attach_zarr_stage_autosave(ir, stage_id=f"g4_td_{tag}", fields=("m",), scalars=("E_total",), every_s=save_dt)
        out = work_dir / f"g4_td_{tag}.zarr"
        summary, out = run_problem_direct(ir, until_s=t_end, out_dir=out)
        lane, receipt = extract_lane_and_receipt(out, summary)
        sha = zarr_tree_sha256(out)
        # Load all m frames from state.zarr and extract exact precession frequency via unwrapped phase slope!
        fdir = sorted((out / "state.zarr" / "stages").glob("*/fields/m"))[-1]
        zarray = json.loads((fdir / ".zarray").read_text(encoding="utf-8"))
        n_fr = int(zarray["shape"][0])
        mx_t = np.zeros(n_fr)
        my_t = np.zeros(n_fr)
        for i in range(n_fr):
            v = np.frombuffer((fdir / f"{i}.0").read_bytes(), dtype="<f8").reshape(-1, 3)
            mx_t[i] = float(np.mean(v[:, 0]))
            my_t[i] = float(np.mean(v[:, 1]))
        ts = np.arange(n_fr) * save_dt
        phi = np.unwrap(np.arctan2(my_t, mx_t))
        omega = abs(float(np.polyfit(ts, phi, 1)[0]))
        return omega / (2.0 * math.pi), lane, receipt, sha

    f_ref, _, _, _ = run_fmr_phase(False, "ref")
    f_mel, lane_td, receipt_td, sha_td = run_fmr_phase(True, "sf001")
    df_meas_mhz = (f_mel - f_ref) / 1.0e6
    df_exact_mhz = (YIG_GAMMA0 / (2.0 * math.pi)) * h_me2 / 1.0e6
    rel_err = abs(df_meas_mhz - df_exact_mhz) / df_exact_mhz
    assert rel_err < 2.0e-4, f"[G4:TD_FMR] Delta f_TS = {df_meas_mhz:.6f} MHz vs {df_exact_mhz:.6f} MHz (err={rel_err:.3e})"
    return {
        "f_ref_ghz": f_ref / 1.0e9,
        "f_mel_ghz": f_mel / 1.0e9,
        "df_ts_mhz": df_meas_mhz,
        "df_ts_exact_mhz": df_exact_mhz,
        "rel_err": rel_err,
        "lane": lane_td,
        "receipt": receipt_td,
        "sha": sha_td,
    }


def _verify_live_bidirectional_delta_kc1_ms_5_lanes(work_dir: Path) -> list[dict[str, Any]]:
    """Directly verify live bidirectional `stress_free` vs `clamped` delta_Kc1_ms renormalization (1x, NEVER 2x!)
    at off-axis m = (0.3, 0.2, sqrt(0.87)) across ALL 5 execution paths without any manual Kc1 injection."""
    m_tilt = np.array([0.3, 0.2, math.sqrt(1.0 - 0.13)], dtype=np.float64)
    dkc1_exact = (YIG_B2**2) / (2.0 * YIG_C44) - (YIG_B1**2) / (YIG_C11 - YIG_C12)
    h_ani_exact = -(2.0 * dkc1_exact / (MU0 * YIG_MS)) * np.array(
        [
            m_tilt[0] * (m_tilt[1] ** 2 + m_tilt[2] ** 2),
            m_tilt[1] * (m_tilt[0] ** 2 + m_tilt[2] ** 2),
            m_tilt[2] * (m_tilt[0] ** 2 + m_tilt[1] ** 2),
        ],
        dtype=np.float64,
    )
    dt = 1.0e-22
    lbox = 20.0e-9

    def eval_live_heff(
        engine: str, device: str, ref_mode: str, label: str, extra_env: dict[str, str] | None
    ) -> tuple[np.ndarray, str, dict[str, Any], str]:
        fm.reset()
        st = fm.study(f"g4_live_dkc1_{label}_{ref_mode}")
        st.engine(engine)
        st.device(device, precision="double")
        st.mode("strict")
        if engine == "fdm":
            st.cell(10.0e-9, 10.0e-9, 10.0e-9)
        c = st.geometry(fm.Box(lbox, lbox, lbox), name="yig_live", object_id="yig-live-id")
        c.Ms = YIG_MS
        c.Aex = YIG_AEX
        c.alpha = 0.001
        c.m = fm.texture.uniform(float(m_tilt[0]), float(m_tilt[1]), float(m_tilt[2]))
        c.elasticity = fm.Elasticity(symmetry="cubic", C11=YIG_C11, C12=YIG_C12, C44=YIG_C44, rho=YIG_RHO)
        c.magnetoelastic = fm.MagnetoelasticCoupling(
            kind="cubic",
            B1=YIG_B1,
            B2=YIG_B2,
            include_rotation=False,
            anisotropy_reference=ref_mode,
        )
        c.mechanical_bc.traction_free(faces=("x-", "x+", "y-", "y+", "z-", "z+"))
        st.exchange()
        st.disable_demag()
        st.solver(integrator="heun", fix_dt=dt, gamma=YIG_GAMMA0)
        st.stages.add_run(dt, mechanics="quasistatic", mechanical_solver="direct", elastic_rtol=1.0e-12)
        ir = st.to_ir(stage_index=0, include_geometry_assets=False)
        if engine == "fem":
            gname = ir["geometry"]["entries"][0]["name"]
            ir["geometry_assets"] = build_tet4_box_mesh(gname, 2, 2, 2, (lbox, lbox, lbox))
        ir = _attach_zarr_stage_autosave(
            ir, stage_id=f"g4_live_{label}_{ref_mode}", fields=("H_eff",), scalars=("E_total",), every_s=dt
        )
        out = work_dir / f"g4_live_{label}_{ref_mode}.zarr"
        summary, out = run_problem_direct(ir, until_s=dt, out_dir=out, extra_env=extra_env)
        lane, receipt = extract_lane_and_receipt(out, summary)
        sha = zarr_tree_sha256(out)
        h_mean = np.mean(load_field(out, "H_eff", index=-1), axis=0)
        return h_mean, lane, receipt, sha

    results: list[dict[str, Any]] = []
    for label, engine, device, extra_env in (
        ("fdm_cpu_reference", "fdm", "cpu", {"FULLMAG_FDM_EXECUTION": "cpu"}),
        ("fdm_cpu_native_hpc", "fdm", "cpu", {"FULLMAG_FDM_EXECUTION": "fdm_cpu_native_hpc"}),
        ("fdm_gpu_cuda", "fdm", "gpu", None),
        ("fem_cpu_native", "fem", "cpu", None),
        ("fem_native_gpu", "fem", "gpu", None),
    ):
        h_sf, lane_sf, rec_sf, sha_sf = eval_live_heff(engine, device, "stress_free", label, extra_env)
        h_cl, _, _, _ = eval_live_heff(engine, device, "clamped", label, extra_env)
        dh = h_sf - h_cl
        ratio = float(np.dot(dh, h_ani_exact) / np.dot(h_ani_exact, h_ani_exact))
        rel_err = float(np.linalg.norm(dh - h_ani_exact) / np.linalg.norm(h_ani_exact))
        assert rel_err < 1.0e-9, (
            f"[G4:live_dkc1:{label}] H_eff(stress_free)-H_eff(clamped) ratio={ratio:.12f}, rel_err={rel_err:.3e}"
        )
        results.append(
            {
                "label": label,
                "lane": lane_sf,
                "ratio": ratio,
                "rel_err": rel_err,
                "dh_A_m": [float(x) for x in dh],
                "exact_dh_A_m": [float(x) for x in h_ani_exact],
                "receipt": rec_sf,
                "sha": sha_sf,
            }
        )
        print(f"  PASS live 1x delta_Kc1_ms ({lane_sf:18s}): ratio={ratio:.12f}, rel_err={rel_err:.3e}")
    return results


def run_g4(work_dir: Path) -> dict[str, Any]:
    cases: list[dict[str, Any]] = []
    archives: dict[str, str] = {}

    # Exact closed-form analytical oracles (Chapter 02 §8.4, Chapter 06 §2.4):
    h_me1 = 2.0 * (YIG_B1**2) / (MU0 * YIG_MS * (YIG_C11 - YIG_C12))  # 8.53517 A/m
    h_me2 = (YIG_B2**2) / (MU0 * YIG_MS * YIG_C44)                   # 36.04044 A/m
    oracles = {
        ("001", "stress_free"): (h_me2, (YIG_GAMMA0 / (2.0 * math.pi)) * h_me2 / 1.0e6),
        ("111", "stress_free"): (
            (2.0 / 3.0) * h_me1 + (1.0 / 3.0) * h_me2,
            (YIG_GAMMA0 / (2.0 * math.pi)) * ((2.0 / 3.0) * h_me1 + (1.0 / 3.0) * h_me2) / 1.0e6,
        ),
        ("001", "clamped"): (h_me1, (YIG_GAMMA0 / (2.0 * math.pi)) * h_me1 / 1.0e6),
        ("111", "clamped"): (h_me2, (YIG_GAMMA0 / (2.0 * math.pi)) * h_me2 / 1.0e6),
    }

    dirs = {
        "001": np.array([0.0, 0.0, 1.0], dtype=np.float64),
        "111": np.array([1.0, 1.0, 1.0], dtype=np.float64) / math.sqrt(3.0),
    }

    for engine, device in (("fdm", "cpu"), ("fdm", "gpu"), ("fem", "cpu"), ("fem", "gpu")):
        lane_key = f"{engine}_{device}"
        print(f"[G4] Running Turov-Shavrov gap (stress_free & clamped, [001] & [111]) on {engine.upper()} {device.upper()}...")
        for ref_mode in ("stress_free", "clamped"):
            for dname, m0 in dirs.items():
                res = _eval_equilibrium_strain_and_frozen_gap(
                    engine=engine,
                    device=device,
                    direction_name=dname,
                    m0=m0,
                    anisotropy_reference=ref_mode,
                    work_dir=work_dir,
                )
                h_ref, f_ref_mhz = oracles[(dname, ref_mode)]
                rel_err = abs(res["dh_ts_a_m"] - h_ref) / h_ref
                assert rel_err < 2.0e-4, (
                    f"[G4:{lane_key}:{ref_mode}:[{dname}]] Delta H={res['dh_ts_a_m']:.6f} vs {h_ref:.6f} A/m (err={rel_err:.3e})"
                )
                archives[f"g4_{ref_mode}_{dname}_{lane_key}"] = res["sha"]
                cases.append(
                    {
                        "case_id": f"g4_turov_shavrov_{ref_mode}_{dname}_{lane_key}",
                        "geometry": "40nm x 40nm x 40nm free single-crystal YIG cube (k=0, demag=False)",
                        "boundary_conditions": "All 6 faces traction_free for equilibrium u0(m0); frozen lattice increment delta_u=0",
                        "si_parameters": {
                            "direction": f"[{dname}]",
                            "anisotropy_reference": ref_mode,
                            "B1_MPa": YIG_B1 / 1.0e6,
                            "B2_MPa": YIG_B2 / 1.0e6,
                            "Ms_kA_m": YIG_MS / 1.0e3,
                            "gamma0_m_A_s": YIG_GAMMA0,
                            "delta_kc1_ms_j_m3": res["delta_kc1_ms_j_m3"],
                        },
                        "observable_definition": "Frozen-lattice k=0 FMR gap field Delta H_TS [A/m] and frequency Delta f_TS [MHz]",
                        "reference_oracle": {"delta_H_TS_A_m": h_ref, "delta_f_TS_MHz": f_ref_mhz},
                        "measured_value": {"delta_H_TS_A_m": res["dh_ts_a_m"], "delta_f_TS_MHz": res["df_ts_mhz"]},
                        "error_norm": {"rel_err": rel_err},
                        "tolerance": 2.0e-4,
                        "passed": True,
                        "resolved_execution_lane": res["lane"],
                        "execution_receipt": res["receipt"],
                        "zarr_archive_sha256": res["sha"],
                    }
                )
                print(
                    f"  PASS {ref_mode:11s} [{dname}] ({res['lane']}): "
                    f"Delta H={res['dh_ts_a_m']:.4f} A/m (ref {h_ref:.4f}), "
                    f"Delta f={res['df_ts_mhz']:.4f} MHz (err={rel_err:.2e})"
                )

    # Time-domain FMR precession verification of Delta f_TS^{[001]} = 1.2682 MHz (demag_disabled_uniform_cube, FDM GPU)
    print("[G4] Verifying time-domain FMR precession frequency shift Delta f_TS^[001] = 1.268 MHz (demag_disabled_uniform_cube)...")
    td = _verify_demag_disabled_uniform_cube_td_fmr(work_dir)
    archives["g4_td_fmr_sf001"] = td["sha"]
    cases.append(
        {
            "case_id": "g4_turov_shavrov_time_domain_fmr_001_demag_disabled_uniform_cube",
            "geometry": "20nm x 20nm x 20nm demag-disabled uniform single-crystal YIG cube (k=0, demag=False, 50 ns RK4)",
            "boundary_conditions": "Frozen equilibrium strain eps0([001]) + stress_free delta_Kc1_ms",
            "si_parameters": {"H_ext_kA_m": 100.0, "T_window_ns": 50.0},
            "observable_definition": "Time-domain FMR precession frequency shift Delta f_TS = f_mel - f_ref [MHz]",
            "reference_oracle": {"delta_f_TS_MHz": td["df_ts_exact_mhz"]},
            "measured_value": {"delta_f_TS_MHz": td["df_ts_mhz"], "f_ref_GHz": td["f_ref_ghz"], "f_mel_GHz": td["f_mel_ghz"]},
            "error_norm": {"rel_err": td["rel_err"]},
            "tolerance": 2.0e-4,
            "passed": True,
            "resolved_execution_lane": td["lane"],
            "execution_receipt": td["receipt"],
            "zarr_archive_sha256": td["sha"],
        }
    )
    print(f"  PASS TD FMR [001] ({td['lane']}): Delta f_TS={td['df_ts_mhz']:.5f} vs {td['df_ts_exact_mhz']:.5f} MHz (err={td['rel_err']:.2e})")

    # Live 5-lane bidirectional quasistatic `stress_free` vs `clamped` 1x delta_Kc1_ms lock (C3 / Bug #3 regression lock)
    print("[G4] Verifying live 5-lane bidirectional stress_free vs clamped 1x delta_Kc1_ms renormalization...")
    live_dkc1 = _verify_live_bidirectional_delta_kc1_ms_5_lanes(work_dir)
    for item in live_dkc1:
        archives[f"g4_live_dkc1_{item['label']}"] = item["sha"]
        cases.append(
            {
                "case_id": f"g4_live_bidirectional_delta_kc1_ms_{item['label']}",
                "geometry": "20nm x 20nm x 20nm free single-crystal YIG cube (off-axis m=(0.3,0.2,sqrt(0.87)), demag=False)",
                "boundary_conditions": "All 6 faces traction_free, live bidirectional quasistatic stress_free vs clamped (no manual Kc1)",
                "si_parameters": {"m_tilt": [0.3, 0.2, math.sqrt(0.87)], "delta_kc1_ms_j_m3": (YIG_B2**2) / (2.0 * YIG_C44) - (YIG_B1**2) / (YIG_C11 - YIG_C12)},
                "observable_definition": "H_eff(stress_free) - H_eff(clamped) vs exact 1x cubic anisotropy field from delta_Kc1_ms",
                "reference_oracle": {"renormalization_ratio": 1.0, "exact_dh_A_m": item["exact_dh_A_m"]},
                "measured_value": {"renormalization_ratio": item["ratio"], "measured_dh_A_m": item["dh_A_m"]},
                "error_norm": {"rel_err": item["rel_err"]},
                "tolerance": 1.0e-9,
                "passed": True,
                "resolved_execution_lane": item["lane"],
                "execution_receipt": item["receipt"],
                "zarr_archive_sha256": item["sha"],
            }
        )

    return {
        "gate_id": GATE_ID,
        "script": "examples/validation/magnetoelastic_g4_turov_shavrov_gap.py",
        "generated_utc": datetime.now(timezone.utc).isoformat(),
        "passed": True,
        "case_count": len(cases),
        "archives_sha256": archives,
        "cases": cases,
    }


def main(argv: list[str] | None = None) -> int:
    parser = argparse.ArgumentParser(description="Gate G4: Turov-Shavrov Magnetoelastic FMR Gap Qualification")
    parser.add_argument("--out-dir", type=Path, default=Path("/tmp/fullmag_qualification_g1_g8/g4"))
    parser.add_argument("--json-out", type=Path, default=Path("/tmp/fullmag_qualification_g1_g8/g4_record.json"))
    args = parser.parse_args(argv)
    record = run_g4(args.out_dir)
    args.json_out.parent.mkdir(parents=True, exist_ok=True)
    args.json_out.write_text(json.dumps(record, indent=2), encoding="utf-8")
    print(f"[G4] ALL {record['case_count']} CHECKS PASSED! Record written to {args.json_out}")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
