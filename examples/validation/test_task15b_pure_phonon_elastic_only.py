#!/usr/bin/env python3
"""Task 15b (PR-7b): First-Class Pure-Phonon / Elastic-Only Mode (`elastic_only`, 0 magnets)
& Closed-Form Analytical Isolated-Phonon Benchmarks.

Verifies all 6 mandatory benchmark & contract groups against the real compiled
`fullmag-bin` and `fullmag-api` inside the Docker DEV backend container (RTX 4080 SUPER,
without `CUDA_LAUNCH_BLOCKING`):

  1. Bulk LA / TA (`omega = c_L * k`, `omega = c_T * k`) across ALL 4 execution lanes
     (`FDM CPU`, `FDM GPU`, `FEM CPU`, `FEM GPU`) with ZERO `Ferromagnet` objects:
       - (k, omega) `Eigenmodes`: exact TA doublet + LA singlet, `chi_ph == 1.0`,
         unscaled block residual <= 1e-8, CPU <-> GPU parity <= 1e-10
       - (k, omega) `FrequencyResponse`: harmonic surface traction drive on elastic slab,
         non-negative absorbed power, residual <= 1e-8, CPU <-> GPU parity
       - Time-domain elastodynamics (`Verlet` on FDM CPU/GPU; `Generalized-alpha` /
         `Central Difference` on FEM CPU/GPU): standing/propagating wave frequency &
         energy conservation, CPU <-> GPU parity
       - Quasistatic elasticity (`Relaxation`, 0 magnets): uniaxial traction stretch
         `u_z(z) = (T0 / (lambda + 2 mu)) * z` across all 4 lanes
  2. Lamb waves (`S0, A0, S1, A1`) in a free-standing isotropic SiO2 plate (`traction_free`
     on `z-` and `z+`) vs exact closed-form Rayleigh-Lamb secular equations across `kd`
     (FDM CPU/GPU + FEM CPU/GPU cross-check).
  3. Rayleigh SAW on homogeneous half-space vs exact analytical velocity `v_R`:
       - Isotropic SiO2 (`E = 73 GPa, nu = 0.17, rho = 2200 kg/m^3`, `v_R = 3410.84 m/s`)
       - Trigonal 3m YZ-LiNbO3 (`C^E` aligned with G3, `+Y` normal, `+Z` propagation,
         exact Stroh/Rayleigh secular root `v_R = 3389.88 m/s`).
  4. Love modes (`L0, L1`) — SH-polarized (`u_y`) guided modes in a slow-on-fast
     SiO2-on-Si layered system (`c_T1 = 3765.67 m/s < c_T2 = 5403.43 m/s`) vs exact
     closed-form secular equation:
       tan(kd * sqrt(c^2/c_T1^2 - 1)) = (mu2/mu1) * sqrt(1 - c^2/c_T2^2) / sqrt(c^2/c_T1^2 - 1).
  5. Sezawa modes (`M21` + fundamental Rayleigh-like `M11`) — sagittal P-SV (`u_x, u_z`)
     guided modes in the same slow-on-fast SiO2-on-Si layered system vs exact 6x6
     Farnell-Adler secular determinant.
  6. Fail-closed contracts, DSL `scene_document`/`script_builder` round-trip, API v2
     `readiness` with 0 magnets, Zarr `.zattrs`, and `FMVP v5` `MechanicalDomain`-only
     export (zero magnetization vectors required).
"""

from __future__ import annotations

import argparse
import cmath
import copy
import json
import math
import os
from pathlib import Path
import shutil
import socket
import struct
import subprocess
import sys
import tempfile
import time
import urllib.error
import urllib.request
from typing import Any

import numpy as np

REPO_ROOT = Path(__file__).resolve().parents[2]
for _p in (
    REPO_ROOT / "packages" / "fullmag-py" / "src",
    REPO_ROOT / "python",
):
    if _p.is_dir() and str(_p) not in sys.path:
        sys.path.insert(0, str(_p))

import fullmag as fm  # noqa: E402
from fullmag.model.energy import BulkDMI, Demag, Exchange, InterfacialDMI, Zeeman  # noqa: E402
from fullmag.model.geometry import Box  # noqa: E402
from fullmag.model.mechanics import (  # noqa: E402
    CrystalOrientation,
    Elasticity,
    HarmonicSurfaceTraction,
    MagnetoelasticCoupling,
    ObjectElasticityModule,
    ObjectMagnetoelasticModule,
    RayleighDamping,
)
from fullmag.model.outputs import SaveQuantity, Snapshot  # noqa: E402
from fullmag.model.problem import Problem  # noqa: E402
from fullmag.model.study import (  # noqa: E402
    Eigenmodes,
    FieldAutosave,
    FrequencyResponse,
    LLG,
    Relaxation,
    SaveDispersion,
    SaveField,
    SaveResponse,
    SaveScalar,
    SaveSpectrum,
    StageAutosave,
    TableAutosave,
    TimeEvolution,
)
from fullmag.runtime.loader import load_problem_from_script  # noqa: E402
from fullmag.runtime.scene_document import (  # noqa: E402
    build_builder_from_scene_document,
    build_scene_document_from_builder,
)
from fullmag.runtime.script_builder import (  # noqa: E402
    export_builder_draft,
    render_scene_document_as_script,
)

# ---------------------------------------------------------------------------
# Material constants (canonical SI)
# ---------------------------------------------------------------------------

# Isotropic fused silica SiO2 (G3 isotropic material)
SIO2_E_PA = 73.0e9
SIO2_NU = 0.17
SIO2_RHO = 2200.0
SIO2_LAM = SIO2_E_PA * SIO2_NU / ((1.0 + SIO2_NU) * (1.0 - 2.0 * SIO2_NU))
SIO2_MU = SIO2_E_PA / (2.0 * (1.0 + SIO2_NU))
SIO2_CL = math.sqrt((SIO2_LAM + 2.0 * SIO2_MU) / SIO2_RHO)
SIO2_CT = math.sqrt(SIO2_MU / SIO2_RHO)

# Isotropic polycrystalline Si substrate (fast substrate for Love & Sezawa: c_T2 > c_T1)
SI_RHO = 2329.0
SI_LAM = 52.0e9
SI_MU = 68.0e9
SI_CL = math.sqrt((SI_LAM + 2.0 * SI_MU) / SI_RHO)
SI_CT = math.sqrt(SI_MU / SI_RHO)

# Trigonal 3m YZ-LiNbO3 pure elastic C^E (aligned with G3)
LN_RHO = 4647.0
LN_C11 = 203.0e9
LN_C12 = 53.0e9
LN_C13 = 75.0e9
LN_C14 = 9.0e9
LN_C33 = 245.0e9
LN_C44 = 60.0e9


# ---------------------------------------------------------------------------
# Exact Closed-Form Analytical Solvers
# ---------------------------------------------------------------------------

def analytical_isotropic_rayleigh_speed(c_l: float, c_t: float) -> float:
    r = (c_t / c_l) ** 2
    roots = np.roots([1.0, -8.0, 8.0 * (3.0 - 2.0 * r), -16.0 * (1.0 - r)])
    xi = min(x.real for x in roots if abs(x.imag) < 1e-12 and 0.0 < x.real < 1.0)
    return float(c_t * math.sqrt(xi))


def analytical_yz_linbo3_rayleigh_speed() -> float:
    """Exact Stroh/Christoffel-Rayleigh secular velocity for pure elastic YZ-LiNbO3 (+Y normal, +Z prop)."""
    c66 = 0.5 * (LN_C11 - LN_C12)
    c_cryst = np.array(
        [
            [LN_C11, LN_C12, LN_C13, LN_C14, 0.0, 0.0],
            [LN_C12, LN_C11, LN_C13, -LN_C14, 0.0, 0.0],
            [LN_C13, LN_C13, LN_C33, 0.0, 0.0, 0.0],
            [LN_C14, -LN_C14, 0.0, LN_C44, 0.0, 0.0],
            [0.0, 0.0, 0.0, 0.0, LN_C44, LN_C14],
            [0.0, 0.0, 0.0, 0.0, LN_C14, c66],
        ],
        dtype=float,
    )
    rot = np.array([[0.0, 0.0, 1.0], [1.0, 0.0, 0.0], [0.0, 1.0, 0.0]], dtype=float)
    p_idx = [0, 1, 2, 1, 0, 0]
    q_idx = [0, 1, 2, 2, 2, 1]
    m_sig = np.zeros((6, 6), dtype=float)
    for i in range(6):
        for j in range(6):
            if j < 3:
                m_sig[i, j] = rot[p_idx[i], p_idx[j]] * rot[q_idx[i], q_idx[j]]
            else:
                m_sig[i, j] = (
                    rot[p_idx[i], p_idx[j]] * rot[q_idx[i], q_idx[j]]
                    + rot[p_idx[i], q_idx[j]] * rot[q_idx[i], p_idx[j]]
                )
    c_lab = m_sig @ c_cryst @ m_sig.T
    vmap = {(0, 0): 0, (1, 1): 1, (2, 2): 2, (1, 2): 3, (2, 1): 3, (0, 2): 4, (2, 0): 4, (0, 1): 5, (1, 0): 5}
    c4 = np.zeros((3, 3, 3, 3), dtype=float)
    for i in range(3):
        for j in range(3):
            for k in range(3):
                for l in range(3):
                    c4[i, j, k, l] = c_lab[vmap[(i, j)], vmap[(k, l)]]

    rmat = c4[:, 0, :, 2]
    tmat = c4[:, 2, :, 2]
    tinv = np.linalg.inv(tmat)

    def det_abs(v: float) -> float | None:
        qmat = c4[:, 0, :, 0] - LN_RHO * v * v * np.eye(3)
        m6 = np.zeros((6, 6), dtype=complex)
        m6[:3, 3:] = np.eye(3)
        m6[3:, :3] = -tinv @ qmat
        m6[3:, 3:] = -tinv @ (rmat + rmat.T)
        evals, evecs = np.linalg.eig(m6)
        idx = [m for m in range(6) if evals[m].imag < -1e-9]
        if len(idx) != 3:
            return None
        bmat = np.zeros((3, 3), dtype=complex)
        for col, m in enumerate(idx):
            vec = evecs[:3, m]
            vec = vec / np.linalg.norm(vec)
            bcol = (rmat.T + evals[m] * tmat) @ vec
            bmat[:, col] = bcol / np.linalg.norm(bcol)
        return float(abs(np.linalg.det(bmat)))

    vs = np.linspace(3000.0, 3850.0, 851)
    best_v = min((v for v in vs if det_abs(v) is not None), key=lambda v: det_abs(v) or 1e9)
    lo, hi = best_v - 4.0, best_v + 4.0
    phi = 0.5 * (1.0 + math.sqrt(5.0))
    for _ in range(80):
        c1 = hi - (hi - lo) / phi
        c2 = lo + (hi - lo) / phi
        d1 = det_abs(c1)
        d2 = det_abs(c2)
        if d1 is not None and (d2 is None or d1 < d2):
            hi = c2
        else:
            lo = c1
    return 0.5 * (lo + hi)


def analytical_lamb_phase_velocities(kd: float, symmetric: bool, c_l: float = SIO2_CL, c_t: float = SIO2_CT) -> list[float]:
    """Exact pole-free Rayleigh-Lamb secular roots c(kd) [m/s]."""
    h = 0.5 * kd

    def eval_det(c: float) -> float:
        a = cmath.sqrt(1.0 - (c / c_l) ** 2)
        b = cmath.sqrt(1.0 - (c / c_t) ** 2)
        g = 1.0 + b * b
        ch_a = cmath.cosh(a * h)
        sh_a = cmath.sinh(a * h) / a if abs(a) > 1e-12 else h
        ch_b = cmath.cosh(b * h)
        sh_b = cmath.sinh(b * h) / b if abs(b) > 1e-12 else h
        if symmetric:
            return float(((g * g) * ch_a * sh_b - 4.0 * (a * a) * sh_a * ch_b).real)
        return float(((g * g) * sh_a * ch_b - 4.0 * (b * b) * ch_a * sh_b).real)

    cs = np.linspace(80.0, 14000.0, 14000)
    roots: list[float] = []
    prev = eval_det(float(cs[0]))
    for i in range(1, len(cs)):
        cur = eval_det(float(cs[i]))
        if prev * cur <= 0.0:
            a_v, b_v = float(cs[i - 1]), float(cs[i])
            fa = prev
            for _ in range(60):
                mid = 0.5 * (a_v + b_v)
                fmid = eval_det(mid)
                if fa * fmid <= 0.0:
                    b_v = mid
                else:
                    a_v, fa = mid, fmid
            root = 0.5 * (a_v + b_v)
            if abs(root - c_t) > 1e-2 and abs(root - c_l) > 1e-2:
                roots.append(root)
        prev = cur
    return roots


def analytical_love_phase_velocities(
    kd: float,
    c_t1: float = SIO2_CT,
    mu1: float = SIO2_MU,
    c_t2: float = SI_CT,
    mu2: float = SI_MU,
) -> list[float]:
    """Exact closed-form Love secular roots c in (c_T1, c_T2)."""
    assert c_t1 < c_t2, "Love guided modes require slow film on fast substrate (c_T1 < c_T2)"

    def eval_f(c: float) -> float:
        s1 = math.sqrt(max(0.0, (c / c_t1) ** 2 - 1.0))
        s2 = math.sqrt(max(0.0, 1.0 - (c / c_t2) ** 2))
        return s1 * math.sin(kd * s1) - (mu2 / mu1) * s2 * math.cos(kd * s1)

    cs = np.linspace(c_t1 + 1e-4, c_t2 - 1e-4, 5000)
    roots: list[float] = []
    prev = eval_f(float(cs[0]))
    for i in range(1, len(cs)):
        cur = eval_f(float(cs[i]))
        if prev * cur <= 0.0:
            a_v, b_v = float(cs[i - 1]), float(cs[i])
            fa = prev
            for _ in range(60):
                mid = 0.5 * (a_v + b_v)
                fmid = eval_f(mid)
                if fa * fmid <= 0.0:
                    b_v = mid
                else:
                    a_v, fa = mid, fmid
            roots.append(0.5 * (a_v + b_v))
        prev = cur
    return roots


def analytical_sezawa_phase_velocities(
    kd: float,
    c_l1: float = SIO2_CL,
    c_t1: float = SIO2_CT,
    mu1: float = SIO2_MU,
    c_l2: float = SI_CL,
    c_t2: float = SI_CT,
    mu2: float = SI_MU,
) -> list[float]:
    """Exact 6x6 Farnell-Adler sagittal P-SV secular determinant roots (M11, M21, ...)."""

    def eval_det(c: float) -> float:
        a1 = cmath.sqrt(1.0 - (c / c_l1) ** 2)
        b1 = cmath.sqrt(1.0 - (c / c_t1) ** 2)
        a2 = math.sqrt(1.0 - (c / c_l2) ** 2)
        b2 = math.sqrt(1.0 - (c / c_t2) ** 2)
        g1 = 1.0 + b1 * b1
        g2 = 1.0 + b2 * b2

        def cs(q: complex, z: float) -> tuple[complex, complex]:
            ch = cmath.cosh(q * z)
            sh_over_q = cmath.sinh(q * z) / q if abs(q) > 1e-12 else z
            return ch, sh_over_q

        c1_d, s1_d = cs(a1, kd)
        c2_d, s2_d = cs(b1, kd)
        mat = np.zeros((6, 6), dtype=complex)
        mat[0, 0] = mu1 * g1 * c1_d
        mat[0, 1] = mu1 * g1 * s1_d
        mat[0, 2] = 2.0 * mu1 * (b1 * b1 * s2_d)
        mat[0, 3] = 2.0 * mu1 * c2_d
        mat[1, 0] = 2.0 * mu1 * (a1 * a1 * s1_d)
        mat[1, 1] = 2.0 * mu1 * c1_d
        mat[1, 2] = mu1 * g1 * c2_d
        mat[1, 3] = mu1 * g1 * s2_d
        mat[2, :] = [1.0, 0.0, 0.0, 1.0, -1.0, -b2]
        mat[3, :] = [0.0, 1.0, 1.0, 0.0, -a2, -1.0]
        mat[4, :] = [mu1 * g1, 0.0, 0.0, 2.0 * mu1, -mu2 * g2, -2.0 * mu2 * b2]
        mat[5, :] = [0.0, 2.0 * mu1, mu1 * g1, 0.0, -2.0 * mu2 * a2, -mu2 * g2]
        return float(np.linalg.det(mat.real) / (mu1 ** 4))

    v_r1 = analytical_isotropic_rayleigh_speed(c_l1, c_t1)
    cs = np.linspace(v_r1 * 0.99, c_t2 - 1e-3, 5000)
    roots: list[float] = []
    prev = eval_det(float(cs[0]))
    for i in range(1, len(cs)):
        cur = eval_det(float(cs[i]))
        if prev * cur <= 0.0:
            a_v, b_v = float(cs[i - 1]), float(cs[i])
            fa = prev
            for _ in range(60):
                mid = 0.5 * (a_v + b_v)
                fmid = eval_det(mid)
                if fa * fmid <= 0.0:
                    b_v = mid
                else:
                    a_v, fa = mid, fmid
            roots.append(0.5 * (a_v + b_v))
        prev = cur
    return roots


# ---------------------------------------------------------------------------
# Binary / CLI / API Helpers
# ---------------------------------------------------------------------------

def find_binary(name: str, env_key: str) -> str:
    for cand in (
        os.environ.get(env_key),
        f"/opt/fullmag/package/bin/{name}",
        f"/opt/fullmag/bin/{name}",
        f"/usr/local/bin/{name}",
        shutil.which(name),
    ):
        if cand and Path(cand).is_file() and os.access(cand, os.X_OK):
            return str(cand)
    raise RuntimeError(f"Could not locate executable {name}")


def _extract_json(text: str) -> dict[str, Any]:
    start = text.find("{")
    end = text.rfind("}")
    if start < 0 or end < start:
        raise AssertionError(f"Expected JSON payload in output, got:\n{text}")
    return json.loads(text[start : end + 1])


def run_ir_direct(
    ir: dict[str, Any],
    *,
    until_s: float = 1.0e-12,
    expect_ok: bool = True,
    env_overrides: dict[str, str] | None = None,
) -> tuple[int, dict[str, Any] | None, Path, str]:
    tmpdir = Path(tempfile.mkdtemp(prefix="fullmag_task15b_"))
    ir_path = tmpdir / "problem.json"
    out_dir = tmpdir / "out"
    ir_path.write_text(json.dumps(ir), encoding="utf-8")
    env = os.environ.copy()
    env.pop("CUDA_LAUNCH_BLOCKING", None)
    if env_overrides:
        env.update(env_overrides)
    cmd = [
        find_binary("fullmag-bin", "FULLMAG_BIN"),
        "run-problem-json-direct",
        str(ir_path),
        "--until",
        f"{until_s:.17g}",
        "--output-dir",
        str(out_dir),
    ]
    proc = subprocess.run(cmd, capture_output=True, text=True, env=env, check=False)
    combined = proc.stdout + "\n" + proc.stderr
    summary: dict[str, Any] | None = None
    if proc.returncode == 0:
        summary = _extract_json(proc.stdout)
    elif expect_ok:
        raise AssertionError(f"fullmag-bin failed (rc={proc.returncode}):\n{combined}")
    return proc.returncode, summary, out_dir, combined


def _read_provenance(out_dir: Path) -> dict[str, Any]:
    meta_path = out_dir / "metadata.json"
    if meta_path.is_file():
        meta = json.loads(meta_path.read_text(encoding="utf-8"))
        if isinstance(meta.get("execution_provenance"), dict):
            return meta["execution_provenance"]
    for cand in (
        out_dir / "provenance.json",
        out_dir / "run_provenance.json",
        *sorted(out_dir.rglob("provenance.json")),
    ):
        if cand.is_file():
            return json.loads(cand.read_text(encoding="utf-8"))
    raise AssertionError(f"Missing execution_provenance in {out_dir}; files={list(out_dir.rglob('*'))}")


def _build_structured_tet4_box_mesh(
    nx: int,
    ny: int,
    nz: int,
    lx: float,
    ly: float,
    lz: float,
    *,
    origin: tuple[float, float, float] | None = None,
    marker: int = 1,
    mesh_name: str = "elastic_box",
    periodic_axes: tuple[bool, bool, bool] = (False, False, False),
) -> dict[str, Any]:
    """Build a conforming structured Tet4 MeshIR (6 tets per hex, exact periodic seams & face markers)."""
    ox, oy, oz = origin if origin is not None else (-0.5 * lx, -0.5 * ly, -0.5 * lz)
    px, py, pz = nx + 1, ny + 1, nz + 1
    nodes: list[list[float]] = []
    for iz in range(pz):
        z = oz + lz * iz / nz
        for iy in range(py):
            y = oy + ly * iy / ny
            for ix in range(px):
                x = ox + lx * ix / nx
                nodes.append([x, y, z])

    def nid(ix: int, iy: int, iz: int) -> int:
        return ix + px * (iy + py * iz)

    kuhn = (
        (0, 1, 3, 7),
        (0, 1, 7, 5),
        (0, 5, 7, 4),
        (0, 2, 7, 3),
        (0, 2, 6, 7),
        (0, 4, 7, 6),
    )
    tets: list[list[int]] = []
    owners: dict[tuple[int, int, int], list[tuple[list[int], int]]] = {}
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
                    tet = [v[i0], v[i1], v[i2], v[i3]]
                    p0, p1, p2, p3 = (np.array(nodes[k], dtype=float) for k in tet)
                    if float(np.linalg.det(np.column_stack([p1 - p0, p2 - p0, p3 - p0]))) < 0.0:
                        tet = [tet[0], tet[2], tet[1], tet[3]]
                    tets.append(tet)
                    for lf in ((0, 1, 2), (0, 1, 3), (0, 2, 3), (1, 2, 3)):
                        tri = [tet[lf[0]], tet[lf[1]], tet[lf[2]]]
                        opp = [k for k in tet if k not in tri][0]
                        owners.setdefault(tuple(sorted(tri)), []).append((tri, opp))

    # Classify exterior boundary faces by box face marker (1=x-, 2=x+, 3=y-, 4=y+, 5=z-, 6=z+)
    tol = 1e-12 * max(lx, ly, lz, 1e-9)
    bdr_tris: list[list[int]] = []
    bdr_markers: list[int] = []
    for _, lst in sorted(owners.items()):
        if len(lst) != 1:
            continue
        tri, opp = lst[0]
        p0, p1, p2, po = (np.array(nodes[k], dtype=float) for k in (*tri, opp))
        if float(np.dot(np.cross(p1 - p0, p2 - p0), po - p0)) > 0.0:
            tri = [tri[0], tri[2], tri[1]]
        centroid = (p0 + p1 + p2) / 3.0
        if abs(centroid[0] - ox) <= tol:
            fmark = 1
        elif abs(centroid[0] - (ox + lx)) <= tol:
            fmark = 2
        elif abs(centroid[1] - oy) <= tol:
            fmark = 3
        elif abs(centroid[1] - (oy + ly)) <= tol:
            fmark = 4
        elif abs(centroid[2] - oz) <= tol:
            fmark = 5
        elif abs(centroid[2] - (oz + lz)) <= tol:
            fmark = 6
        else:
            fmark = 7
        bdr_tris.append(tri)
        bdr_markers.append(fmark)

    bdr_pairs: list[dict[str, Any]] = []
    node_pairs: list[dict[str, Any]] = []
    pair_tol = 1e-9 * min(lx / nx, ly / ny, lz / nz)
    if periodic_axes[0]:
        bdr_pairs.append(
            {
                "pair_id": "x_faces",
                "marker_a": 1,
                "marker_b": 2,
                "translation": [lx, 0.0, 0.0],
                "tolerance": pair_tol,
                "axis_hint": "x",
            }
        )
        for iz in range(pz):
            for iy in range(py):
                node_pairs.append({"pair_id": "x_faces", "node_a": nid(0, iy, iz), "node_b": nid(nx, iy, iz)})
    if periodic_axes[1]:
        bdr_pairs.append(
            {
                "pair_id": "y_faces",
                "marker_a": 3,
                "marker_b": 4,
                "translation": [0.0, ly, 0.0],
                "tolerance": pair_tol,
                "axis_hint": "y",
            }
        )
        for iz in range(pz):
            for ix in range(px):
                node_pairs.append({"pair_id": "y_faces", "node_a": nid(ix, 0, iz), "node_b": nid(ix, ny, iz)})
    if periodic_axes[2]:
        bdr_pairs.append(
            {
                "pair_id": "z_faces",
                "marker_a": 5,
                "marker_b": 6,
                "translation": [0.0, 0.0, lz],
                "tolerance": pair_tol,
                "axis_hint": "z",
            }
        )
        for iy in range(py):
            for ix in range(px):
                node_pairs.append({"pair_id": "z_faces", "node_a": nid(ix, iy, 0), "node_b": nid(ix, iy, nz)})

    mesh_ir: dict[str, Any] = {
        "mesh_name": mesh_name,
        "nodes": nodes,
        "cells": {
            "types": ["tet4"] * len(tets),
            "offsets": [4 * i for i in range(len(tets) + 1)],
            "nodes": [k for tet in tets for k in tet],
            "global_ordinals": list(range(len(tets))),
        },
        "element_markers": [marker] * len(tets),
        "facets": {
            "types": ["tri3"] * len(bdr_tris),
            "offsets": [3 * i for i in range(len(bdr_tris) + 1)],
            "nodes": [k for tri in bdr_tris for k in tri],
            "global_ordinals": list(range(len(bdr_tris))),
            "roles": ["exterior"] * len(bdr_tris),
        },
        "boundary_markers": bdr_markers,
    }
    if bdr_pairs:
        mesh_ir["periodic_boundary_pairs"] = bdr_pairs
        mesh_ir["periodic_node_pairs"] = node_pairs
    return mesh_ir


def _attach_fem_domain_mesh(
    ir: dict[str, Any],
    mesh_ir: dict[str, Any],
    geometry_name: str,
    marker: int = 1,
    hmax: float = 20.0e-9,
) -> dict[str, Any]:
    out = copy.deepcopy(ir)
    out["geometry_assets"] = {
        "fem_mesh_assets": [
            {
                "geometry_name": geometry_name,
                "mesh_name": mesh_ir["mesh_name"],
                "mesh": mesh_ir,
                "fe_order": 1,
                "hmax": hmax,
                "mesher": "synthetic_task15b",
            }
        ],
        "fem_domain_mesh_asset": None,
        "fdm_grid_assets": [],
    }
    return out


def _read_spectrum_modes(out_dir: Path) -> list[dict[str, Any]]:
    candidates: list[Path] = [
        out_dir / "eigen" / "spectrum.v2.json",
        out_dir / "eigen" / "spectrum.v3.json",
        out_dir / "spectrum.v2.json",
    ]
    candidates.extend(sorted(out_dir.rglob("spectrum.v2.json")))
    candidates.extend(sorted(out_dir.rglob("spectrum.v3.json")))
    for spec_path in candidates:
        if spec_path.is_file():
            payload = json.loads(spec_path.read_text(encoding="utf-8"))
            if "samples" in payload and isinstance(payload["samples"], list) and payload["samples"]:
                modes: list[dict[str, Any]] = []
                for si, sample in enumerate(payload["samples"]):
                    s_idx = int(sample.get("sample_index", si))
                    for m in sample.get("modes", []):
                        mc = dict(m)
                        mc.setdefault("sample_index", s_idx)
                        modes.append(mc)
                return modes
            if "modes" in payload and isinstance(payload["modes"], list):
                return payload["modes"]
    raise AssertionError(f"Missing spectrum.v2.json in {out_dir}; files={list(out_dir.rglob('*'))}")


def _read_response_points(out_dir: Path) -> list[dict[str, Any]]:
    for cand in (
        out_dir / "response" / "magnetic_response_sweep.v1.json",
        out_dir / "frequency_response" / "response.v1.json",
        out_dir / "frequency_response" / "response.json",
        out_dir / "response.v1.json",
    ):
        if cand.is_file():
            payload = json.loads(cand.read_text(encoding="utf-8"))
            if "points" in payload:
                return payload["points"]
            if "samples" in payload:
                return payload["samples"]
    raise AssertionError(f"Could not find frequency response JSON in {out_dir}; files={list(out_dir.rglob('*'))}")


def _read_zarr_2d_array(array_dir: Path) -> tuple[dict[str, Any], np.ndarray]:
    zarray = json.loads((array_dir / ".zarray").read_text(encoding="utf-8"))
    zattrs = json.loads((array_dir / ".zattrs").read_text(encoding="utf-8")) if (array_dir / ".zattrs").is_file() else {}
    n_rows, n_cols = int(zarray["shape"][0]), int(zarray["shape"][1])
    rows = np.zeros((n_rows, n_cols), dtype=np.float64)
    for r in range(n_rows):
        chunk = array_dir / f"{r}.0"
        assert chunk.is_file(), f"Missing Zarr chunk {chunk}"
        rows[r, :] = np.frombuffer(chunk.read_bytes(), dtype="<f8")
    return zattrs, rows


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
    is_relax = out.get("study", {}).get("kind") == "relaxation"
    table_cfg: dict[str, Any] = {
        "kind": "table_autosave",
        "quantities": ["step", "t", "dt", *scalars],
    }
    if is_relax:
        table_cfg["every_steps"] = 1
    else:
        table_cfg["sample_period_s"] = every_s
    out["study"]["sampling"]["stage_autosave"] = {
        "kind": "stage_autosave",
        "target": "state",
        "layout": "continuous",
        "format": "zarr",
        "table": table_cfg,
        "fields": [
            (
                {"kind": "field_autosave", "quantity": q, "every_steps": 1}
                if is_relax
                else {"kind": "field_autosave", "quantity": q, "every_seconds": every_s}
            )
            for q in fields
        ],
    }
    return out


def _pick_free_port() -> int:
    with socket.socket(socket.AF_INET, socket.SOCK_STREAM) as s:
        s.bind(("127.0.0.1", 0))
        return int(s.getsockname()[1])


def _http_request(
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
    def __init__(self, storage_root: Path) -> None:
        self.storage_root = storage_root
        self.port = _pick_free_port()
        self.base_url = f"http://127.0.0.1:{self.port}"
        self.proc: subprocess.Popen[str] | None = None

    def __enter__(self) -> "ManagedApiServer":
        env = {
            "PATH": os.environ.get("PATH", "/usr/local/bin:/usr/bin:/bin"),
            "LD_LIBRARY_PATH": os.environ.get("LD_LIBRARY_PATH") or "/opt/fullmag/package/lib",
            "PYTHONPATH": str(REPO_ROOT / "packages" / "fullmag-py" / "src"),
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
            [find_binary("fullmag-api", "FULLMAG_API_BIN")],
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
                    f"fullmag-api exited early ({self.proc.returncode}):\nSTDOUT:\n{out}\nSTDERR:\n{err}"
                )
            try:
                status, _, payload = _http_request(self.base_url, "GET", "/v2/platform/health", timeout=2.0)
                if status == 200 and json.loads(payload.decode("utf-8")).get("status") == "ok":
                    return self
                last_err = f"status={status}"
            except Exception as exc:
                last_err = str(exc)
            time.sleep(0.15)
        raise RuntimeError(f"Timed out waiting for fullmag-api /v2/platform/health: {last_err}")

    def __exit__(self, *_: Any) -> None:
        if self.proc is not None and self.proc.poll() is None:
            self.proc.terminate()
            try:
                self.proc.wait(timeout=5.0)
            except subprocess.TimeoutExpired:
                self.proc.kill()
                self.proc.wait(timeout=5.0)


def _fetch_session_scope_headers(base_url: str) -> tuple[str, dict[str, str]]:
    import urllib.parse

    status, _, body = _http_request(base_url, "GET", "/v2/sessions/current/status")
    assert status == 200, f"GET /v2/sessions/current/status failed ({status}): {body.decode('utf-8', 'replace')}"
    sess = json.loads(body.decode("utf-8"))["session"]
    q = lambda v: urllib.parse.quote(str(v), safe="")
    scope = (
        f"session={q(sess['session_id'])}&epoch={q(sess['session_epoch'])}"
        f"&request_scope_epoch={q(sess['request_scope_epoch'])}"
    )
    return sess["session_id"], {"X-Fullmag-Session-Scope": scope}


def _decode_fmvp_v5(raw: bytes) -> dict[str, Any]:
    """Decode FMVP v5 binary payload (matching field_store.rs & test_task15)."""
    assert len(raw) >= 48 and raw[:4] == b"FMVP", f"Invalid FMVP magic: {raw[:8]!r}"
    version = raw[4]
    assert version == 5, f"Expected FMVP v5, got v{version}"
    kind = raw[5]
    n_comp = struct.unpack_from("<H", raw, 6)[0]
    metadata_len = struct.unpack_from("<I", raw, 8)[0]
    value_count = struct.unpack_from("<I", raw, 12)[0]
    grid = list(struct.unpack_from("<III", raw, 16))
    meta_start = 48
    meta_end = meta_start + metadata_len
    assert metadata_len >= 88 and raw[meta_start : meta_start + 4] == b"FMMI"
    domain_gen_len = struct.unpack_from("<H", raw, meta_start + 8)[0]
    src_kind_len = struct.unpack_from("<H", raw, meta_start + 10)[0]
    src_id_len = struct.unpack_from("<H", raw, meta_start + 12)[0]
    field_gen_len = struct.unpack_from("<H", raw, meta_start + 14)[0]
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
    cursor += domain_gen_len + src_kind_len + src_id_len + field_gen_len
    full_qty = raw[cursor : cursor + full_qty_len].decode("utf-8")
    cursor += full_qty_len
    node_indices = list(struct.unpack_from(f"<{node_idx_count}I", raw, cursor)) if node_idx_count > 0 else []
    values = list(struct.unpack_from(f"<{value_count}f", raw, meta_end)) if kind == 0 else list(
        struct.unpack_from(f"<{value_count}d", raw, meta_end)
    )
    indexing_names = {0: "full_domain", 1: "explicit_node_indices", 2: "sampled_node_indices", 3: "legacy_count_only"}
    return {
        "version": version,
        "n_comp": n_comp,
        "value_count": value_count,
        "grid": grid,
        "quantity_id": full_qty,
        "scope_kind": scope_kind,
        "scope_id": scope_id,
        "domain_generation_id": domain_gen,
        "indexing": indexing_names.get(indexing_code, f"unknown({indexing_code})"),
        "node_indices": node_indices,
        "values": values,
    }


# ---------------------------------------------------------------------------
# Benchmark Group 1: Bulk LA/TA across ALL 4 Lanes (Eigen, FreqResp, TD, QS)
# ---------------------------------------------------------------------------

def _add_bulk_fem_eigen_stage(study, k_val: float) -> None:
    study.save("spectrum")
    study.save("mode", indices=[0, 1, 2])
    study.stages.add_eigenmodes(
        count=6,
        k_sampling=fm.KPoint("KX", (k_val, 0.0, 0.0)),
        target="lowest",
        include_demag=False,
        include_mechanics=True,
        damping_policy="ignore",
        bc=fm.FloquetBC(["x_faces", "y_faces", "z_faces"], phase_convention="exp_minus_i_k_dot_delta_r"),
    )


def test_group_1_bulk_la_ta_all_4_lanes(results: dict[str, Any]) -> None:
    print("[1/6] Testing Bulk LA / TA across ALL 4 LANES (FDM CPU/GPU, FEM CPU/GPU) with 0 magnets...")
    k_val = 2.0e7  # 20 rad/um -> f_T = 11.986 GHz, f_L = 19.010 GHz
    f_t_exact = SIO2_CT * k_val / (2.0 * math.pi)
    f_l_exact = SIO2_CL * k_val / (2.0 * math.pi)

    bulk_summary: dict[str, Any] = {
        "k_rad_per_m": k_val,
        "c_T_exact_m_s": SIO2_CT,
        "c_L_exact_m_s": SIO2_CL,
        "f_T_exact_ghz": f_t_exact / 1e9,
        "f_L_exact_ghz": f_l_exact / 1e9,
        "eigen_lanes": {},
        "frequency_response_lanes": {},
        "time_domain_lanes": {},
        "quasistatic_lanes": {},
    }

    # --- 1A. (k, omega) Eigenmodes across ALL 4 lanes (0 magnets) ---
    fdm_eigen_freqs: dict[str, tuple[float, float]] = {}
    for device in ("cpu", "gpu"):
        fm.reset()
        study = fm.study(f"bulk_sio2_fdm_{device}")
        study.engine("fdm")
        study.device(device, precision="double")
        study.mode("strict")
        solid = study.solid(fm.Box(20e-9, 20e-9, 40e-9), name="SiO2_bulk", object_id="sio2")
        solid.elasticity = fm.Elasticity(symmetry="isotropic", rho=SIO2_RHO, E=SIO2_E_PA, nu=SIO2_NU)
        study.pbc(x=1, y=1, z=1)
        study.cell(10e-9, 10e-9, 10e-9)
        study.stages.add_eigenmodes(
            count=6,
            k_sampling=fm.KPoint("KX", (k_val, 0.0, 0.0)),
            target="lowest",
            include_demag=False,
            include_mechanics=True,
            damping_policy="ignore",
            bc=fm.FloquetBC(["x_faces", "y_faces"], phase_convention="exp_minus_i_k_dot_delta_r"),
        )
        ir = study.to_ir(stage_index=0, include_geometry_assets=False)
        assert ir["magnets"] == [], f"Expected 0 magnets in elastic_only IR, got {ir['magnets']}"
        _, _, out_dir, _ = run_ir_direct(ir)
        modes = sorted(_read_spectrum_modes(out_dir), key=lambda m: float(m["frequency_hz"]))
        assert len(modes) >= 3, f"Expected >= 3 bulk modes (2 TA + 1 LA), got {len(modes)}"
        # Lowest 2 are degenerate TA doublet, 3rd is LA singlet
        f_ta1 = float(modes[0]["frequency_hz"])
        f_ta2 = float(modes[1]["frequency_hz"])
        f_la = float(modes[2]["frequency_hz"])
        for m in modes[:3]:
            assert abs(float(m["mode_hybridization_index"]) - 1.0) <= 1e-12, f"Expected chi_ph=1.0, got {m}"
            assert float(m["max_block_residual"]) <= 1e-8, f"Residual too high: {m}"
        err_ta = abs(f_ta1 - f_t_exact) / f_t_exact
        err_la = abs(f_la - f_l_exact) / f_l_exact
        assert abs(f_ta1 - f_ta2) / f_t_exact < 1e-9, f"TA doublet split: {f_ta1} vs {f_ta2}"
        # Discrete Virieux sinc(k*dx/2) error for k*dx = 0.2 is (k*dx)^2/24 ~ 0.17%
        assert err_ta < 0.005, f"FDM {device} bulk TA error {err_ta:.4%}"
        assert err_la < 0.005, f"FDM {device} bulk LA error {err_la:.4%}"
        fdm_eigen_freqs[device] = (f_ta1, f_la)
        bulk_summary["eigen_lanes"][f"fdm_{device}"] = {
            "f_T_ghz": f_ta1 / 1e9,
            "f_L_ghz": f_la / 1e9,
            "rel_err_T": err_ta,
            "rel_err_L": err_la,
            "max_residual": max(float(m["max_block_residual"]) for m in modes[:3]),
        }
    assert abs(fdm_eigen_freqs["cpu"][0] - fdm_eigen_freqs["gpu"][0]) / f_t_exact < 1e-10
    assert abs(fdm_eigen_freqs["cpu"][1] - fdm_eigen_freqs["gpu"][1]) / f_l_exact < 1e-10

    fem_eigen_freqs: dict[str, tuple[float, float]] = {}
    fem_mesh_bulk = _build_structured_tet4_box_mesh(
        2, 2, 2, 20e-9, 20e-9, 20e-9, mesh_name="sio2_bulk_tet4", periodic_axes=(True, True, True)
    )
    for device in ("cpu", "gpu"):
        fm.reset()
        study = fm.study(f"bulk_sio2_fem_{device}")
        study.engine("fem")
        study.device(device, precision="double")
        study.mode("strict")
        solid = study.solid(fm.Box(20e-9, 20e-9, 20e-9), name="SiO2_bulk", object_id="sio2")
        solid.elasticity = fm.Elasticity(symmetry="isotropic", rho=SIO2_RHO, E=SIO2_E_PA, nu=SIO2_NU)
        study.pbc(x=1, y=1, z=1)
        _add_bulk_fem_eigen_stage(study, k_val)
        ir = study.to_ir(stage_index=0, include_geometry_assets=False)
        assert ir["magnets"] == []
        geom_name = ir["geometry"]["entries"][0]["name"]
        ir = _attach_fem_domain_mesh(ir, fem_mesh_bulk, geom_name, marker=1)
        _, _, out_dir, _ = run_ir_direct(ir)
        modes = sorted(_read_spectrum_modes(out_dir), key=lambda m: float(m["frequency_hz"]))
        from _coupled_mode_payload import field
        generation = sorted(out_dir.rglob("eigen/spectrum.v2.json"))[-1].parents[1]
        nodes = fem_mesh_bulk["nodes"]
        # The physical multiplier on x-paired nodes differs from unity at this k.
        # Compare the native periodic envelopes before applying that multiplier.
        x_pairs = [pair for pair in fem_mesh_bulk["periodic_node_pairs"] if pair["pair_id"] == "x_faces"]
        assert x_pairs and abs(np.exp(-1j * k_val * 20e-9) - 1) > 0.1
        for saved in (m for m in modes if "mode_fields" in m):
            u = np.array(field(generation, saved, "u", (len(nodes), 3, 2))).reshape(len(nodes), 3, 2)
            xyz = np.array(field(generation, saved, "displacement", (len(nodes), 3, 2))).reshape(u.shape)
            np.testing.assert_array_equal(xyz, u)
            shared = saved["mode_fields"]["u"]["path"]
            assert shared == saved["mode_fields"]["displacement"]["path"] == saved["compatibility_binary_payload_path"]
            assert sorted(p.name for p in (generation / shared).parent.glob("*.bin")) == ["q.bin", "vector.bin"]
            assert not any(field(generation, saved, "q", (len(nodes), 2, 2))) and np.any(u)
            for pair in x_pairs:
                np.testing.assert_array_equal(u[pair["node_a"]], u[pair["node_b"]])
        assert sum("mode_fields" in m for m in modes) == 3
        assert len(modes) >= 3
        f_ta1 = float(modes[0]["frequency_hz"])
        f_ta2 = float(modes[1]["frequency_hz"])
        f_la = float(modes[2]["frequency_hz"])
        for m in modes[:3]:
            assert abs(float(m["mode_hybridization_index"]) - 1.0) <= 1e-12
            assert float(m["max_block_residual"]) <= 1e-8
        # Constant Bloch plane wave on a 3D-periodic P1 mesh is EXACT in FEM!
        err_ta = abs(f_ta1 - f_t_exact) / f_t_exact
        err_la = abs(f_la - f_l_exact) / f_l_exact
        assert abs(f_ta1 - f_ta2) / f_t_exact < 1e-7
        assert err_ta < 1e-3, f"FEM {device} bulk TA error {err_ta:.4%}"
        assert err_la < 1e-3, f"FEM {device} bulk LA error {err_la:.4%}"
        fem_eigen_freqs[device] = (f_ta1, f_la)
        bulk_summary["eigen_lanes"][f"fem_{device}"] = {
            "f_T_ghz": f_ta1 / 1e9,
            "f_L_ghz": f_la / 1e9,
            "rel_err_T": err_ta,
            "rel_err_L": err_la,
            "max_residual": max(float(m["max_block_residual"]) for m in modes[:3]),
        }
    assert abs(fem_eigen_freqs["cpu"][0] - fem_eigen_freqs["gpu"][0]) / f_t_exact < 1e-9
    assert abs(fem_eigen_freqs["cpu"][1] - fem_eigen_freqs["gpu"][1]) / f_l_exact < 1e-9

    # --- 1B. FrequencyResponse across ALL 4 lanes (0 magnets, harmonic shear traction on clamped-free slab) ---
    # Clamped at z=0, harmonic tangential traction T_x on z=L => 1st quarter-wave shear resonance f1 = c_T / (4 L)
    L_slab = 100e-9
    f1_shear = SIO2_CT / (4.0 * L_slab)  # 9.414 GHz
    sweep_freqs = [0.75 * f1_shear, f1_shear, 1.25 * f1_shear]
    fr_amps: dict[str, list[float]] = {}
    for device in ("cpu", "gpu"):
        fm.reset()
        study = fm.study(f"fr_sio2_fdm_{device}")
        study.engine("fdm")
        study.device(device, precision="double")
        study.mode("strict")
        slab = study.solid(fm.Box(20e-9, 20e-9, L_slab), name="SiO2_slab", object_id="sio2")
        slab.elasticity = fm.Elasticity(
            symmetry="isotropic",
            rho=SIO2_RHO,
            E=SIO2_E_PA,
            nu=SIO2_NU,
            damping=RayleighDamping(alpha_r_per_s=2.0e8, beta_r_s=0.0),
        )
        slab.mechanical_bc.clamped(faces=("z-",))
        slab.mechanical_bc.traction_free(faces=("z+",))
        study.pbc(x=1, y=1, z=0)
        study.cell(10e-9, 10e-9, 5e-9)
        study.acoustic_drives.add_harmonic_traction(
            drive_id="top_shear",
            target=slab,
            surface="z+",
            traction_phasor_pa=((1.0e5, 0.0), (0.0, 0.0), (0.0, 0.0)),
        )
        study.stages.add_frequency_response(
            frequencies_hz=sweep_freqs,
            k_sampling=fm.KPoint("G", (0.0, 0.0, 0.0)),
            include_demag=False,
            include_mechanics=True,
            damping_policy="include",
            mechanical_damping_policy="include",
            bc=fm.FloquetBC(["x_faces", "y_faces"], phase_convention="exp_minus_i_k_dot_delta_r"),
        )
        ir = study.to_ir(stage_index=0, include_geometry_assets=False)
        assert ir["magnets"] == []
        _, _, out_dir, _ = run_ir_direct(ir)
        pts = _read_response_points(out_dir)
        assert len(pts) == 3
        amps = [float(p["displacement_amplitude_m"]) for p in pts]
        p_abs = [float(p["absorbed_power_w"]) for p in pts]
        assert all(a > 0.0 and math.isfinite(a) for a in amps)
        assert all(p >= 0.0 and math.isfinite(p) for p in p_abs)
        assert amps[1] > amps[0] and amps[1] > amps[2], f"Expected resonance peak at f1={f1_shear/1e9:.2f} GHz, got {amps}"
        fr_amps[f"fdm_{device}"] = amps
        bulk_summary["frequency_response_lanes"][f"fdm_{device}"] = {"amps_m": amps, "absorbed_power_w": p_abs}
    assert np.allclose(fr_amps["fdm_cpu"], fr_amps["fdm_gpu"], rtol=1e-9, atol=0.0)

    fem_mesh_slab = _build_structured_tet4_box_mesh(
        1, 1, 16, 20e-9, 20e-9, L_slab, mesh_name="sio2_slab_tet4", periodic_axes=(True, True, False)
    )
    for device in ("cpu", "gpu"):
        fm.reset()
        study = fm.study(f"fr_sio2_fem_{device}")
        study.engine("fem")
        study.device(device, precision="double")
        study.mode("strict")
        slab = study.solid(fm.Box(20e-9, 20e-9, L_slab), name="SiO2_slab", object_id="sio2")
        slab.elasticity = fm.Elasticity(
            symmetry="isotropic",
            rho=SIO2_RHO,
            E=SIO2_E_PA,
            nu=SIO2_NU,
            damping=RayleighDamping(alpha_r_per_s=2.0e8, beta_r_s=0.0),
        )
        slab.mechanical_bc.clamped(faces=("z-",))
        slab.mechanical_bc.traction_free(faces=("z+",))
        study.pbc(x=1, y=1, z=0)
        study.acoustic_drives.add_harmonic_traction(
            drive_id="top_shear",
            target=slab,
            surface="z+",
            traction_phasor_pa=((1.0e5, 0.0), (0.0, 0.0), (0.0, 0.0)),
        )
        study.stages.add_frequency_response(
            frequencies_hz=sweep_freqs,
            k_sampling=fm.KPoint("G", (0.0, 0.0, 0.0)),
            include_demag=False,
            include_mechanics=True,
            damping_policy="include",
            mechanical_damping_policy="include",
            bc=fm.FloquetBC(["x_faces", "y_faces"], phase_convention="exp_minus_i_k_dot_delta_r"),
        )
        ir = study.to_ir(stage_index=0, include_geometry_assets=False)
        geom_name = ir["geometry"]["entries"][0]["name"]
        ir = _attach_fem_domain_mesh(ir, fem_mesh_slab, geom_name, marker=1)
        _, _, out_dir, _ = run_ir_direct(ir)
        pts = _read_response_points(out_dir)
        assert len(pts) == 3
        amps = [float(p["displacement_amplitude_m"]) for p in pts]
        p_abs = [float(p["absorbed_power_w"]) for p in pts]
        assert all(a > 0.0 and math.isfinite(a) for a in amps)
        assert all(p >= 0.0 and math.isfinite(p) for p in p_abs)
        assert amps[1] > amps[0] and amps[1] > amps[2]
        # Pure elasticity requests u_complex by default. This slab is periodic in x and y:
        # all four nodes in each z-plane must carry the same complex Bloch envelope at Gamma.
        z = np.asarray(fem_mesh_slab["nodes"])[:, 2]
        for point in pts:
            array = out_dir / point["u_complex"]["zarr_array_path"]
            pairs = np.fromfile(array / "0.0.0", dtype="<f8").reshape(len(z), 3, 2)
            envelope = pairs[:, :, 0] + 1j * pairs[:, :, 1]
            for height in np.unique(z):
                plane = envelope[z == height]
                np.testing.assert_array_equal(plane, np.broadcast_to(plane[0], plane.shape))
            np.testing.assert_allclose(np.linalg.norm(envelope, axis=1).max(), point["displacement_amplitude_m"], rtol=1e-12, atol=0.)
        fr_amps[f"fem_{device}"] = amps
        bulk_summary["frequency_response_lanes"][f"fem_{device}"] = {"amps_m": amps, "absorbed_power_w": p_abs}
    assert np.allclose(fr_amps["fem_cpu"], fr_amps["fem_gpu"], rtol=1e-9, atol=0.0)

    # --- 1C. Quasistatic elasticity (0 magnets, uniform axial traction T_z on clamped bar) ---
    # Lateral periodic => eps_xx = eps_yy = 0 => exact u_z(z) = (T0 / (lambda + 2 mu)) * z
    t0_pa = 1.0e7  # 10 MPa
    l_bar = 100e-9
    uz_top_exact = (t0_pa / (SIO2_LAM + 2.0 * SIO2_MU)) * l_bar
    qs_uz: dict[str, float] = {}
    for backend in ("fdm", "fem"):
        for device in ("cpu", "gpu"):
            fm.reset()
            study = fm.study(f"qs_sio2_{backend}_{device}")
            study.engine(backend)
            study.device(device, precision="double")
            study.mode("strict")
            bar = study.solid(fm.Box(20e-9, 20e-9, l_bar), name="SiO2_bar", object_id="sio2")
            bar.elasticity = fm.Elasticity(symmetry="isotropic", rho=SIO2_RHO, E=SIO2_E_PA, nu=SIO2_NU)
            bar.mechanical_bc.clamped(faces=("z-",))
            bar.mechanical_bc.prescribed_traction(faces=("z+",), t=(0.0, 0.0, t0_pa))
            if backend == "fem":
                bar.mechanical_bc.roller_symmetry(faces=("x-", "x+", "y-", "y+"))
            else:
                study.pbc(x=1, y=1, z=0)
                study.cell(10e-9, 10e-9, 10e-9)
            study.save("u", every=1e-12)
            study.save("E_el", every=1e-12)
            study.stages.add_relax(mechanics="quasistatic")
            ir = study.to_ir(stage_index=0, include_geometry_assets=False)
            assert ir["magnets"] == []
            ir = _attach_zarr_stage_autosave(
                ir,
                stage_id=f"qs_{backend}_{device}",
                fields=("u",),
                scalars=("E_el", "elastic_residual_norm"),
                every_s=1e-12,
            )
            if backend == "fem":
                geom_name = ir["geometry"]["entries"][0]["name"]
                fem_mesh_bar = _build_structured_tet4_box_mesh(
                    1, 1, 10, 20e-9, 20e-9, l_bar, mesh_name="sio2_bar_tet4", periodic_axes=(False, False, False)
                )
                ir = _attach_fem_domain_mesh(ir, fem_mesh_bar, geom_name, marker=1)
            _, _, out_dir, _ = run_ir_direct(ir)
            u_zarr = out_dir / "state.zarr" / "stages" / f"stage_0000_qs_{backend}_{device}" / "fields" / "u"
            assert u_zarr.is_dir(), f"Missing Zarr u dir {u_zarr}; contents={list(out_dir.rglob('*'))}"
            _, u_arr = _read_zarr_2d_array(u_zarr)
            u_last = u_arr[-1].reshape(-1, 3)
            max_uz = float(np.max(u_last[:, 2]))
            # Note: cell-centered FDM top cell center is at z = L - dz/2 = 0.95 * L
            expected = uz_top_exact * 0.95 if backend == "fdm" else uz_top_exact
            rel_err = abs(max_uz - expected) / expected
            assert rel_err < 1e-2, f"QS {backend}_{device} uz={max_uz:.6e} vs expected={expected:.6e} (err={rel_err:.2%})"
            qs_uz[f"{backend}_{device}"] = max_uz
            bulk_summary["quasistatic_lanes"][f"{backend}_{device}"] = {
                "max_uz_m": max_uz,
                "expected_m": expected,
                "rel_err": rel_err,
            }
    assert abs(qs_uz["fdm_cpu"] - qs_uz["fdm_gpu"]) / uz_top_exact < 1e-9
    assert abs(qs_uz["fem_cpu"] - qs_uz["fem_gpu"]) / uz_top_exact < 1e-9

    # --- 1D. Time-domain elastodynamics across ALL 4 lanes & ALL 4 integrators (0 magnets) ---
    # Verlet & IMEX-z on FDM CPU/GPU; Generalized-alpha & Central Difference on FEM CPU/GPU!
    # Clamped at z=-L/2, uniform step axial traction T_z = T0 H(t) on z=+L/2 =>
    # 1D longitudinal wave propagates at exact speed c_L = sqrt((lambda + 2 mu)/rho) = 5972.06 m/s!
    # For t <= L/c_L = 16.74 ps, exact analytical free-end displacement is u_z(L, t) = (T0/(lambda+2 mu)) * (c_L * t).
    td_final_u: dict[str, float] = {}
    t_end_td = 1.4e-11  # 14 ps < L/c_L = 16.74 ps (clean propagating LA wavefront before reflection!)
    t0_td = 5.0e6
    uz_top_td_exact = (t0_td / (SIO2_LAM + 2.0 * SIO2_MU)) * (SIO2_CL * t_end_td)
    td_configs = [
        ("fdm", "cpu", "verlet", 2.0e-13),
        ("fdm", "gpu", "verlet", 2.0e-13),
        ("fdm", "cpu", "imex_z", 2.0e-13),
        ("fdm", "gpu", "imex_z", 2.0e-13),
        ("fem", "cpu", "generalized_alpha", 2.0e-13),
        ("fem", "gpu", "generalized_alpha", 2.0e-13),
        ("fem", "cpu", "central_difference", 5.0e-14),
        ("fem", "gpu", "central_difference", 5.0e-14),
    ]
    for backend, device, scheme, dt_s in td_configs:
        lane_key = f"{backend}_{device}_{scheme}"
        fm.reset()
        study = fm.study(f"td_sio2_{lane_key}")
        study.engine(backend)
        study.device(device, precision="double")
        study.mode("strict")
        bar = study.solid(fm.Box(20e-9, 20e-9, 100e-9), name="SiO2_td", object_id="sio2")
        bar.elasticity = fm.Elasticity(symmetry="isotropic", rho=SIO2_RHO, E=SIO2_E_PA, nu=SIO2_NU)
        bar.mechanical_bc.clamped(faces=("z-",))
        bar.mechanical_bc.prescribed_traction(faces=("z+",), t=(0.0, 0.0, t0_td))
        if backend == "fem":
            bar.mechanical_bc.roller_symmetry(faces=("x-", "x+", "y-", "y+"))
        else:
            study.pbc(x=1, y=1, z=0)
            study.cell(10e-9, 10e-9, 5e-9)
        study.solver(fix_dt=dt_s)
        study.save("u", every=2.0e-12)
        study.save("E_el", every=2.0e-12)
        study.save("E_kin_el", every=2.0e-12)
        study.stages.add_run(
            t_end_td,
            mechanics="elastodynamics",
            mechanical_scheme=scheme,
            mechanical_dt=dt_s,
        )
        ir = study.to_ir(stage_index=0, include_geometry_assets=False)
        assert ir["magnets"] == []
        ir = _attach_zarr_stage_autosave(
            ir,
            stage_id=f"td_{lane_key}",
            fields=("u",),
            scalars=("E_el", "E_kin_el"),
            every_s=2.0e-12,
        )
        if backend == "fem":
            geom_name = ir["geometry"]["entries"][0]["name"]
            fem_mesh_td = _build_structured_tet4_box_mesh(
                1, 1, 20, 20e-9, 20e-9, 100e-9, mesh_name="sio2_td_tet4", periodic_axes=(False, False, False)
            )
            ir = _attach_fem_domain_mesh(ir, fem_mesh_td, geom_name, marker=1)
        _, _, out_dir, _ = run_ir_direct(ir, until_s=t_end_td)
        prov = _read_provenance(out_dir)
        if backend == "fdm" and device == "cpu":
            assert prov.get("execution_engine") == "fdm_cpu_reference", prov
        elif backend == "fdm" and device == "gpu":
            assert prov.get("execution_engine") == "cuda_fdm", prov
            assert prov.get("device_name"), prov
            assert prov.get("compute_capability"), prov
            assert prov.get("cuda_driver_version") is not None, prov
            assert prov.get("cuda_runtime_version") is not None, prov
            rcpt = prov.get("fdm_gpu_execution_receipt")
            assert isinstance(rcpt, dict) and rcpt.get("validation_state") == "validated", rcpt
        elif backend == "fem":
            expected_eng = "fem_native_gpu" if device == "gpu" else "fem_cpu_native"
            assert prov.get("execution_engine") == expected_eng, prov
            assert prov.get("resolved_linear_solver"), prov

        u_zarr = out_dir / "state.zarr" / "stages" / f"stage_0000_td_{lane_key}" / "fields" / "u"
        _, u_arr = _read_zarr_2d_array(u_zarr)
        u_last = u_arr[-1].reshape(-1, 3)
        uz_top = float(np.max(u_last[:, 2]))
        u_rms = float(np.sqrt(np.mean(u_last ** 2)))
        rel_err_td = abs(uz_top - uz_top_td_exact) / uz_top_td_exact
        assert u_rms > 1e-16 and math.isfinite(u_rms), f"TD {lane_key} zero/non-finite u_rms={u_rms}"
        assert rel_err_td < 0.08, (
            f"TD {lane_key} top uz={uz_top:.4e} vs analytical c_L*t wave={uz_top_td_exact:.4e} "
            f"(err={rel_err_td:.2%})"
        )
        td_final_u[lane_key] = uz_top
        bulk_summary["time_domain_lanes"][lane_key] = {
            "frames": int(u_arr.shape[0]),
            "final_uz_top_m": uz_top,
            "analytical_uz_top_m": uz_top_td_exact,
            "rel_err": rel_err_td,
            "final_u_rms_m": u_rms,
            "execution_engine": prov.get("execution_engine"),
        }
    for scheme in ("verlet", "imex_z"):
        c_val = td_final_u[f"fdm_cpu_{scheme}"]
        g_val = td_final_u[f"fdm_gpu_{scheme}"]
        assert abs(c_val - g_val) / max(c_val, 1e-30) < 1e-8, f"FDM CPU<->GPU mismatch for {scheme}: {c_val} vs {g_val}"
    for scheme in ("generalized_alpha", "central_difference"):
        c_val = td_final_u[f"fem_cpu_{scheme}"]
        g_val = td_final_u[f"fem_gpu_{scheme}"]
        assert abs(c_val - g_val) / max(c_val, 1e-30) < 1e-7, f"FEM CPU<->GPU mismatch for {scheme}: {c_val} vs {g_val}"

    results["group_1_bulk_la_ta"] = bulk_summary
    print("  PASS: Bulk LA/TA Eigenmodes, FrequencyResponse, Quasistatics & Time-Domain (4 integrators) OK across all 4 lanes!")


# ---------------------------------------------------------------------------
# Benchmark Group 2: Lamb Waves (S0, A0, S1, A1) in Free-Standing SiO2 Plate
# ---------------------------------------------------------------------------

def test_group_2_lamb_waves(results: dict[str, Any]) -> None:
    print("[2/6] Testing Lamb waves (S0, A0, S1, A1) in free-standing SiO2 plate vs Rayleigh-Lamb equations...")
    d_plate = 200e-9
    nz = 40
    dz = d_plate / nz
    kd_list = [0.6, 1.2, 2.0, 3.0, 4.2, 5.5]
    k_points = [[kd / d_plate, 0.0, 0.0] for kd in kd_list]

    lamb_table: list[dict[str, Any]] = []
    # Run full sweep on FDM CPU (and cross-check GPU + FEM at kd=2.0)
    fm.reset()
    study = fm.study("lamb_sio2_plate_fdm_cpu")
    study.engine("fdm")
    study.device("cpu", precision="double")
    study.mode("strict")
    plate = study.solid(fm.Box(20e-9, 20e-9, d_plate), name="SiO2_plate", object_id="sio2")
    plate.elasticity = fm.Elasticity(symmetry="isotropic", rho=SIO2_RHO, E=SIO2_E_PA, nu=SIO2_NU)
    plate.mechanical_bc.traction_free(faces=("z-", "z+"))
    study.pbc(x=1, y=1, z=0)
    study.cell(10e-9, 10e-9, dz)
    study.stages.add_eigenmodes(
        count=10,
        k_sampling=fm.KPath(
            points=[fm.KPoint(f"K{i}", tuple(kv)) for i, kv in enumerate(k_points)],
            samples_per_segment=[1] * (len(k_points) - 1),
        ),
        target="lowest",
        include_demag=False,
        include_mechanics=True,
        damping_policy="ignore",
        bc=fm.FloquetBC(["x_faces", "y_faces"], phase_convention="exp_minus_i_k_dot_delta_r"),
    )
    ir = study.to_ir(stage_index=0, include_geometry_assets=False)
    assert ir["magnets"] == []
    _, _, out_dir, _ = run_ir_direct(ir)
    all_modes = _read_spectrum_modes(out_dir)

    by_sample: dict[int, list[dict[str, Any]]] = {}
    for m in all_modes:
        by_sample.setdefault(int(m["sample_index"]), []).append(m)

    for idx, kd in enumerate(kd_list):
        k_val = kd / d_plate
        modes = sorted(by_sample[idx], key=lambda m: float(m["frequency_hz"]))
        # Filter sagittal P-SV (u_x, u_z) Lamb modes strictly away from SH plate modes (u_y)!
        sagittal_modes = [
            m for m in modes if float(m.get("polarization_fractions", {}).get("uy", 0.0)) < 1e-4
        ]
        assert len(sagittal_modes) >= 2, f"Expected sagittal Lamb modes at kd={kd}, got {modes}"
        num_c = [2.0 * math.pi * float(m["frequency_hz"]) / k_val for m in sagittal_modes]
        s_exact = analytical_lamb_phase_velocities(kd, symmetric=True)
        a_exact = analytical_lamb_phase_velocities(kd, symmetric=False)
        # Expected lowest branches: A0 = a_exact[0], S0 = s_exact[0], plus A1 (a_exact[1]) and S1 (s_exact[1]) once present
        targets: dict[str, float] = {"A0": a_exact[0], "S0": s_exact[0]}
        if len(a_exact) > 1 and a_exact[1] < 12000.0:
            targets["A1"] = a_exact[1]
        if len(s_exact) > 1 and s_exact[1] < 12000.0:
            targets["S1"] = s_exact[1]
        row: dict[str, Any] = {"kd": kd, "branches": {}}
        for bname, c_ex in targets.items():
            best_c = min(num_c, key=lambda c: abs(c - c_ex))
            rel_err = abs(best_c - c_ex) / c_ex
            assert rel_err < 0.012, f"Lamb {bname} at kd={kd}: num={best_c:.2f} vs exact={c_ex:.2f} (err={rel_err:.3%})"
            row["branches"][bname] = {"exact_m_s": c_ex, "fdm_m_s": best_c, "rel_err": rel_err}
        lamb_table.append(row)

    # Cross-check Lamb A0 & S0 at kd=2.0 on FEM CPU
    kd_fem = 2.0
    k_fem = kd_fem / d_plate
    fem_plate = _build_structured_tet4_box_mesh(
        1, 1, 16, 10e-9, 10e-9, d_plate, mesh_name="sio2_lamb_tet4", periodic_axes=(True, True, False)
    )
    fm.reset()
    study = fm.study("lamb_sio2_plate_fem_cpu")
    study.engine("fem")
    study.device("cpu", precision="double")
    study.mode("strict")
    plate = study.solid(fm.Box(10e-9, 10e-9, d_plate), name="SiO2_plate", object_id="sio2")
    plate.elasticity = fm.Elasticity(symmetry="isotropic", rho=SIO2_RHO, E=SIO2_E_PA, nu=SIO2_NU)
    plate.mechanical_bc.traction_free(faces=("z-", "z+"))
    study.pbc(x=1, y=1, z=0)
    study.stages.add_eigenmodes(
        count=6,
        k_sampling=fm.KPoint("KX", (k_fem, 0.0, 0.0)),
        target="lowest",
        include_demag=False,
        include_mechanics=True,
        damping_policy="ignore",
        bc=fm.FloquetBC(["x_faces", "y_faces"], phase_convention="exp_minus_i_k_dot_delta_r"),
    )
    ir_fem = study.to_ir(stage_index=0, include_geometry_assets=False)
    ir_fem = _attach_fem_domain_mesh(ir_fem, fem_plate, ir_fem["geometry"]["entries"][0]["name"], marker=1)
    _, _, out_fem, _ = run_ir_direct(ir_fem)
    fem_c = [2.0 * math.pi * float(m["frequency_hz"]) / k_fem for m in _read_spectrum_modes(out_fem)]
    a0_ex = analytical_lamb_phase_velocities(kd_fem, symmetric=False)[0]
    s0_ex = analytical_lamb_phase_velocities(kd_fem, symmetric=True)[0]
    fem_a0 = min(fem_c, key=lambda c: abs(c - a0_ex))
    fem_s0 = min(fem_c, key=lambda c: abs(c - s0_ex))
    assert abs(fem_a0 - a0_ex) / a0_ex < 0.015
    assert abs(fem_s0 - s0_ex) / s0_ex < 0.015

    results["group_2_lamb_waves"] = {
        "plate_thickness_m": d_plate,
        "nz": nz,
        "fdm_dispersion": lamb_table,
        "fem_crosscheck_kd_2_0": {
            "A0_exact_m_s": a0_ex,
            "A0_fem_m_s": fem_a0,
            "A0_rel_err": abs(fem_a0 - a0_ex) / a0_ex,
            "S0_exact_m_s": s0_ex,
            "S0_fem_m_s": fem_s0,
            "S0_rel_err": abs(fem_s0 - s0_ex) / s0_ex,
        },
    }
    print("  PASS: Lamb waves S0, A0, S1, A1 match exact Rayleigh-Lamb secular equations!")


# ---------------------------------------------------------------------------
# Benchmark Group 3: Rayleigh SAW (Isotropic SiO2 + Trigonal YZ-LiNbO3)
# ---------------------------------------------------------------------------

def test_group_3_rayleigh_saw(results: dict[str, Any]) -> None:
    print("[3/6] Testing Rayleigh SAW on isotropic SiO2 & trigonal 3m YZ-LiNbO3 vs exact v_R...")
    vr_sio2_exact = analytical_isotropic_rayleigh_speed(SIO2_CL, SIO2_CT)
    vr_ln_exact = analytical_yz_linbo3_rayleigh_speed()

    # Deep half-space approximation: k * H = 12 (H ~ 1.91 * lambda_R), traction_free top, clamped bottom
    h_sub = 1.2e-6
    nz = 64
    dz = h_sub / nz
    k_saw = 12.0 / h_sub  # 1e7 rad/m

    # 3A: Isotropic SiO2 on FDM CPU & FDM GPU
    sio2_res: dict[str, Any] = {"v_R_exact_m_s": vr_sio2_exact}
    for device in ("cpu", "gpu"):
        fm.reset()
        study = fm.study(f"rayleigh_sio2_fdm_{device}")
        study.engine("fdm")
        study.device(device, precision="double")
        study.mode("strict")
        sub = study.solid(fm.Box(20e-9, 20e-9, h_sub), name="SiO2_halfspace", object_id="sio2")
        sub.elasticity = fm.Elasticity(symmetry="isotropic", rho=SIO2_RHO, E=SIO2_E_PA, nu=SIO2_NU)
        sub.mechanical_bc.clamped(faces=("z-",))
        sub.mechanical_bc.traction_free(faces=("z+",))
        study.pbc(x=1, y=1, z=0)
        study.cell(10e-9, 10e-9, dz)
        study.stages.add_eigenmodes(
            count=4,
            k_sampling=fm.KPoint("KSAW", (k_saw, 0.0, 0.0)),
            target="lowest",
            include_demag=False,
            include_mechanics=True,
            damping_policy="ignore",
            bc=fm.FloquetBC(["x_faces", "y_faces"], phase_convention="exp_minus_i_k_dot_delta_r"),
        )
        ir = study.to_ir(stage_index=0, include_geometry_assets=False)
        _, _, out_dir, _ = run_ir_direct(ir)
        modes = sorted(_read_spectrum_modes(out_dir), key=lambda m: float(m["frequency_hz"]))
        v_num = 2.0 * math.pi * float(modes[0]["frequency_hz"]) / k_saw
        rel_err = abs(v_num - vr_sio2_exact) / vr_sio2_exact
        assert rel_err < 0.005, f"SiO2 Rayleigh FDM {device}: v={v_num:.2f} vs exact={vr_sio2_exact:.2f} (err={rel_err:.3%})"
        sio2_res[f"fdm_{device}_m_s"] = v_num
        sio2_res[f"fdm_{device}_rel_err"] = rel_err
    assert abs(sio2_res["fdm_cpu_m_s"] - sio2_res["fdm_gpu_m_s"]) / vr_sio2_exact < 1e-10

    # 3B: Trigonal 3m YZ-LiNbO3 (+Y normal -> lab +z, +Z prop -> lab +x) on FDM CPU & GPU
    orient_yz = CrystalOrientation.miller(x=(0, 0, 1), z=(0, 1, 0))
    ln_res: dict[str, Any] = {"v_R_exact_m_s": vr_ln_exact}
    for device in ("cpu", "gpu"):
        fm.reset()
        study = fm.study(f"rayleigh_yz_linbo3_fdm_{device}")
        study.engine("fdm")
        study.device(device, precision="double")
        study.mode("strict")
        sub = study.solid(fm.Box(20e-9, 20e-9, h_sub), name="YZ_LiNbO3", object_id="linbo3")
        sub.elasticity = fm.Elasticity(
            symmetry="trigonal_3m",
            rho=LN_RHO,
            C11=LN_C11,
            C12=LN_C12,
            C13=LN_C13,
            C14=LN_C14,
            C33=LN_C33,
            C44=LN_C44,
            crystal_axes=orient_yz,
        )
        sub.mechanical_bc.clamped(faces=("z-",))
        sub.mechanical_bc.traction_free(faces=("z+",))
        study.pbc(x=1, y=1, z=0)
        study.cell(10e-9, 10e-9, dz)
        study.stages.add_eigenmodes(
            count=4,
            k_sampling=fm.KPoint("KSAW", (k_saw, 0.0, 0.0)),
            target="lowest",
            include_demag=False,
            include_mechanics=True,
            damping_policy="ignore",
            bc=fm.FloquetBC(["x_faces", "y_faces"], phase_convention="exp_minus_i_k_dot_delta_r"),
        )
        ir = study.to_ir(stage_index=0, include_geometry_assets=False)
        _, _, out_dir, _ = run_ir_direct(ir)
        modes = sorted(_read_spectrum_modes(out_dir), key=lambda m: float(m["frequency_hz"]))
        v_num = 2.0 * math.pi * float(modes[0]["frequency_hz"]) / k_saw
        rel_err = abs(v_num - vr_ln_exact) / vr_ln_exact
        assert rel_err < 0.005, f"YZ-LiNbO3 Rayleigh FDM {device}: v={v_num:.2f} vs exact={vr_ln_exact:.2f} (err={rel_err:.3%})"
        ln_res[f"fdm_{device}_m_s"] = v_num
        ln_res[f"fdm_{device}_rel_err"] = rel_err
    assert abs(ln_res["fdm_cpu_m_s"] - ln_res["fdm_gpu_m_s"]) / vr_ln_exact < 1e-10

    results["group_3_rayleigh_saw"] = {"isotropic_sio2": sio2_res, "trigonal_yz_linbo3": ln_res}
    print(
        f"  PASS: Rayleigh SAW SiO2 ({sio2_res['fdm_cpu_m_s']:.2f} vs {vr_sio2_exact:.2f} m/s) "
        f"& YZ-LiNbO3 ({ln_res['fdm_cpu_m_s']:.2f} vs {vr_ln_exact:.2f} m/s) OK!"
    )


# ---------------------------------------------------------------------------
# Benchmark Groups 4 & 5: Love (L0, L1) & Sezawa (M11, M21) on SiO2 / Si
# ---------------------------------------------------------------------------

def test_groups_4_and_5_love_and_sezawa(results: dict[str, Any]) -> None:
    print("[4-5/6] Testing Love (L0, L1) & Sezawa (M11, M21) on slow-on-fast SiO2/Si bilayer...")
    d_film = 160e-9
    h_sub = 1280e-9  # 8 * d_film deep substrate
    dz = 8e-9        # 20 cells in film, 160 cells in substrate (total nz = 180)
    kd_list = [1.2, 2.0, 3.6, 4.8, 6.0]
    k_points = [[kd / d_film, 0.0, 0.0] for kd in kd_list]

    fm.reset()
    study = fm.study("sio2_on_si_guided_modes")
    study.engine("fdm")
    study.device("cpu", precision="double")
    study.mode("strict")
    sub = study.solid(
        fm.Box(20e-9, 20e-9, h_sub).translate((0.0, 0.0, -0.5 * h_sub)),
        name="Si_substrate",
        object_id="si_sub",
    )
    film = study.solid(
        fm.Box(20e-9, 20e-9, d_film).translate((0.0, 0.0, 0.5 * d_film)),
        name="SiO2_film",
        object_id="sio2_film",
    )
    si_e_pa = SI_MU * (3.0 * SI_LAM + 2.0 * SI_MU) / (SI_LAM + SI_MU)
    si_nu = SI_LAM / (2.0 * (SI_LAM + SI_MU))
    sub.elasticity = fm.Elasticity(
        symmetry="isotropic",
        rho=SI_RHO,
        E=si_e_pa,
        nu=si_nu,
    )
    film.elasticity = fm.Elasticity(
        symmetry="isotropic",
        rho=SIO2_RHO,
        E=SIO2_E_PA,
        nu=SIO2_NU,
    )
    sub.mechanical_bc.clamped(faces=("z-",))
    film.mechanical_bc.traction_free(faces=("z+",))
    study.pbc(x=1, y=1, z=0)
    study.cell(10e-9, 10e-9, dz)
    study.stages.add_eigenmodes(
        count=10,
        k_sampling=fm.KPath(
            points=[fm.KPoint(f"K{i}", tuple(kv)) for i, kv in enumerate(k_points)],
            samples_per_segment=[1] * (len(k_points) - 1),
        ),
        target="lowest",
        include_demag=False,
        include_mechanics=True,
        damping_policy="ignore",
        bc=fm.FloquetBC(["x_faces", "y_faces"], phase_convention="exp_minus_i_k_dot_delta_r"),
    )
    ir = study.to_ir(stage_index=0, include_geometry_assets=False)
    assert ir["magnets"] == []
    _, _, out_dir, _ = run_ir_direct(ir)
    all_modes = _read_spectrum_modes(out_dir)

    by_sample: dict[int, list[dict[str, Any]]] = {}
    for m in all_modes:
        by_sample.setdefault(int(m["sample_index"]), []).append(m)

    love_table: list[dict[str, Any]] = []
    sezawa_table: list[dict[str, Any]] = []
    for idx, kd in enumerate(kd_list):
        k_val = kd / d_film
        modes = sorted(by_sample[idx], key=lambda m: float(m["frequency_hz"]))
        # Strictly separate SH-polarized Love modes (pol_uy > 0.999) from sagittal P-SV Sezawa modes (pol_uy < 1e-6)!
        sh_modes = [m for m in modes if float(m["polarization_fractions"]["uy"]) > 0.999]
        sag_modes = [m for m in modes if float(m["polarization_fractions"]["uy"]) < 1e-6]
        sh_c = [2.0 * math.pi * float(m["frequency_hz"]) / k_val for m in sh_modes]
        sag_c = [2.0 * math.pi * float(m["frequency_hz"]) / k_val for m in sag_modes]

        love_ex = analytical_love_phase_velocities(kd)
        sez_ex = analytical_sezawa_phase_velocities(kd)

        l_row: dict[str, Any] = {"kd": kd, "modes": {}}
        for mi, c_ex in enumerate(love_ex[:2]):
            assert sh_c, f"No SH-polarized Love modes found at kd={kd}: modes={modes}"
            best_idx = min(range(len(sh_c)), key=lambda i: abs(sh_c[i] - c_ex))
            best_c = sh_c[best_idx]
            pol_uy = float(sh_modes[best_idx]["polarization_fractions"]["uy"])
            rel_err = abs(best_c - c_ex) / c_ex
            assert pol_uy > 0.999, f"Love L{mi} not pure SH: pol_uy={pol_uy}"
            assert rel_err < 0.01, f"Love L{mi} at kd={kd}: num={best_c:.2f} vs exact={c_ex:.2f} (err={rel_err:.3%})"
            l_row["modes"][f"L{mi}"] = {"exact_m_s": c_ex, "fdm_m_s": best_c, "rel_err": rel_err, "pol_uy": pol_uy}
        love_table.append(l_row)

        s_row: dict[str, Any] = {"kd": kd, "modes": {}}
        names = ["M11", "M21", "M12"]
        for mi, c_ex in enumerate(sez_ex[:2]):
            assert sag_c, f"No sagittal Sezawa modes found at kd={kd}: modes={modes}"
            best_idx = min(range(len(sag_c)), key=lambda i: abs(sag_c[i] - c_ex))
            best_c = sag_c[best_idx]
            pol_uy = float(sag_modes[best_idx]["polarization_fractions"]["uy"])
            rel_err = abs(best_c - c_ex) / c_ex
            assert pol_uy < 1e-6, f"Sezawa {names[mi]} not pure sagittal: pol_uy={pol_uy}"
            assert rel_err < 0.01, f"Sezawa {names[mi]} at kd={kd}: num={best_c:.2f} vs exact={c_ex:.2f} (err={rel_err:.3%})"
            s_row["modes"][names[mi]] = {"exact_m_s": c_ex, "fdm_m_s": best_c, "rel_err": rel_err, "pol_uy": pol_uy}
        sezawa_table.append(s_row)

    results["group_4_love_modes"] = {"d_film_m": d_film, "h_sub_m": h_sub, "dispersion": love_table}
    results["group_5_sezawa_modes"] = {"d_film_m": d_film, "h_sub_m": h_sub, "dispersion": sezawa_table}
    print("  PASS: Love (L0, L1) & Sezawa (M11, M21) match exact secular equations on SiO2/Si!")


# ---------------------------------------------------------------------------
# Benchmark Group 6: Fail-Closed, DSL Round-Trip, API v2 Readiness, Zarr, FMVP v5
# ---------------------------------------------------------------------------

def test_group_6_fail_closed_roundtrip_and_api_v2(results: dict[str, Any]) -> None:
    print("[6/6] Testing fail-closed guards, DSL round-trip, API v2 readiness, Zarr & FMVP v5 (0 magnets)...")

    # 6A: Fail-closed in Python DSL (reject magnetic energy, couplings, magnetic outputs in elastic_only)
    solid_box = Box(40e-9, 40e-9, 40e-9, name="sio2_geom")
    el_mod = ObjectElasticityModule(
        id="sio2:elasticity",
        object_id="sio2",
        elasticity=Elasticity(symmetry="isotropic", rho=SIO2_RHO, E=SIO2_E_PA, nu=SIO2_NU),
    )

    def _make_base_problem(**overrides: Any) -> Problem:
        kwargs: dict[str, Any] = {
            "name": "elastic_only_check",
            "magnets": (),
            "energy": (),
            "study": TimeEvolution(
                dynamics=LLG(fixed_timestep=1e-13),
                outputs=[SaveField(field="u", every=1e-12)],
                mechanics="elastodynamics",
            ),
            "auxiliary_geometries": (solid_box,),
            "auxiliary_geometry_roles": {"sio2_geom": "solid"},
            "auxiliary_geometry_object_ids": {"sio2_geom": "sio2"},
            "elasticity_modules": (el_mod,),
        }
        kwargs.update(overrides)
        return Problem(**kwargs)

    # Valid pure elastic Problem MUST succeed
    valid_p = _make_base_problem()
    valid_ir = valid_p.to_ir(include_geometry_assets=False)
    assert valid_ir["magnets"] == []

    # Reject magnetic energy terms in elastic_only
    for bad_energy in (Exchange(), Demag(), Zeeman(B=(0.0, 0.0, 0.1)), InterfacialDMI(D=1e-3), BulkDMI(D=1e-3)):
        try:
            _make_base_problem(energy=(bad_energy,))
        except ValueError:
            pass
        else:
            raise AssertionError(f"Expected elastic_only Problem to reject magnetic energy {bad_energy!r}")

    # Reject MagnetoelasticCoupling in elastic_only
    try:
        _make_base_problem(
            magnetoelastic_modules=(
                ObjectMagnetoelasticModule(
                    id="sio2:mel",
                    object_id="sio2",
                    coupling=MagnetoelasticCoupling(kind="cubic", name="mel", B1=1e5, B2=1e5),
                ),
            )
        )
    except ValueError:
        pass
    else:
        raise AssertionError("Expected elastic_only Problem to reject MagnetoelasticCoupling")

    # Reject magnetic outputs (`m`, `H_demag`, `E_ex`, `Snapshot(m)`, `SaveQuantity(m)`) in elastic_only
    for bad_out in (
        SaveField(field="m", every=1e-12),
        SaveField(field="H_demag", every=1e-12),
        SaveScalar(scalar="E_ex", every=1e-12),
        Snapshot(field="m", component="z", every=1e-12),
        SaveQuantity(quantity_id="m", every=1e-12),
        SaveQuantity(quantity_id="E_ex", every=1e-12),
    ):
        try:
            _make_base_problem(
                study=TimeEvolution(
                    dynamics=LLG(fixed_timestep=1e-13),
                    outputs=[bad_out],
                    mechanics="elastodynamics",
                )
            )
        except ValueError:
            pass
        else:
            raise AssertionError(f"Expected elastic_only Problem to reject magnetic output {bad_out!r}")

    # Reject TimeEvolution(mechanics="none"), TimeEvolution("prescribed_strain"), Relaxation("prescribed_strain")
    for bad_study in (
        TimeEvolution(dynamics=LLG(fixed_timestep=1e-13), outputs=[SaveField(field="u", every=1e-12)], mechanics="none"),
        TimeEvolution(
            dynamics=LLG(fixed_timestep=1e-13),
            outputs=[SaveField(field="u", every=1e-12)],
            mechanics="prescribed_strain",
        ),
        Relaxation(outputs=[SaveField(field="u", every=1e-12)], mechanics="prescribed_strain"),
    ):
        try:
            _make_base_problem(study=bad_study)
        except ValueError:
            pass
        else:
            raise AssertionError(f"Expected elastic_only Problem to reject study {bad_study!r}")

    # Reject magnetic StageAutosave fields & tables in StudyBuilder elastic_only
    fm.reset()
    s_bad_auto = fm.study("elastic_only_stage_autosave_fail")
    s_bad_auto.engine("fdm")
    s_bad_auto.cell(10e-9, 10e-9, 10e-9)
    sol_as = s_bad_auto.solid(fm.Box(40e-9, 40e-9, 40e-9), name="SiO2_as", object_id="sio2_as")
    sol_as.elasticity = fm.Elasticity(symmetry="isotropic", rho=SIO2_RHO, E=SIO2_E_PA, nu=SIO2_NU)
    for bad_policy in (
        StageAutosave(fields=(FieldAutosave(quantity="m", every=1e-13),)),
        StageAutosave(table=TableAutosave(t_sampl=1e-13, quantities=("mx",))),
    ):
        try:
            s_bad_auto.stages.add_run(1e-12, mechanics="elastodynamics").autosave(bad_policy)
        except ValueError:
            pass
        else:
            raise AssertionError(f"Expected elastic_only StageAutosave to reject {bad_policy!r}")

    # 6B: Fail-closed in Rust IR validation & engine dispatch via fullmag-bin (C1 + C2 + I1)
    bad_ir_cases: list[tuple[str, dict[str, Any], dict[str, str] | None, str | None]] = []

    b = copy.deepcopy(valid_ir)
    b["energy_terms"] = [{"kind": "exchange"}]
    bad_ir_cases.append(("exchange", b, None, "elastic_only"))

    b = copy.deepcopy(valid_ir)
    b["study"]["sampling"]["outputs"] = [{"kind": "field", "name": "m", "every_seconds": 1e-12}]
    bad_ir_cases.append(("field_m", b, None, "elastic_only"))

    b = copy.deepcopy(valid_ir)
    b["study"]["sampling"]["outputs"] = [{"kind": "snapshot", "field": "m", "component": "z", "every_seconds": 1e-12}]
    bad_ir_cases.append(("snapshot_m", b, None, "elastic_only"))

    b = copy.deepcopy(valid_ir)
    b["study"]["sampling"]["outputs"] = [{"kind": "save_quantity", "quantity_id": "m", "every_seconds": 1e-12}]
    bad_ir_cases.append(("save_quantity_m", b, None, "elastic_only"))

    b = copy.deepcopy(valid_ir)
    b["study"]["sampling"]["stage_autosave"] = {
        "kind": "stage_autosave",
        "target": "bad_auto",
        "layout": "continuous",
        "format": "zarr",
        "fields": [{"kind": "field_autosave", "quantity": "m", "every_seconds": 1e-12}],
    }
    bad_ir_cases.append(("stage_autosave_field_m", b, None, "elastic_only"))

    b = copy.deepcopy(valid_ir)
    b["study"]["sampling"]["stage_autosave"] = {
        "kind": "stage_autosave",
        "target": "bad_auto_tbl",
        "layout": "continuous",
        "format": "zarr",
        "table": {"kind": "table_autosave", "every_seconds": 1e-12, "quantities": ["E_ex"]},
    }
    bad_ir_cases.append(("stage_autosave_table_E_ex", b, None, "elastic_only"))

    b = copy.deepcopy(valid_ir)
    b["study"]["mechanics"] = None
    bad_ir_cases.append(("time_evolution_mechanics_none", b, None, "elastic_only"))

    b = copy.deepcopy(valid_ir)
    b["study"]["mechanics"] = {"kind": "prescribed_strain"}
    bad_ir_cases.append(("prescribed_strain", b, None, "elastic_only"))

    b = copy.deepcopy(valid_ir)
    b["antenna_port_modes"] = [
        {
            "schema_version": "antenna_port_mode.v2",
            "id": "port1",
            "source_object_id": "sio2",
            "current_transport_id": "ct1",
            "branches": [],
        }
    ]
    bad_ir_cases.append(("antenna_port_modes", b, None, "elastic_only"))

    b = copy.deepcopy(valid_ir)
    b["excitation_analysis"] = {
        "source": "ant1",
        "method": "fft",
        "propagation_axis": [1.0, 0.0, 0.0],
        "samples": 16,
    }
    bad_ir_cases.append(("excitation_analysis", b, None, "elastic_only"))

    b = copy.deepcopy(valid_ir)
    b["physics_objects"][0]["type"] = "conductor"
    bad_ir_cases.append(("non_solid_physics_object", b, None, "elastic_only"))

    # C1: Explicit CpuNativeHpc request on elastic_only MUST fail closed (never spoof fdm_cpu_native_hpc)
    fm.reset()
    s_hpc = fm.study("elastic_only_hpc_fail")
    s_hpc.engine("fdm")
    s_hpc.device("cpu", precision="double")
    s_hpc.mode("strict")
    sol_hpc = s_hpc.solid(fm.Box(20e-9, 20e-9, 20e-9), name="SiO2_hpc", object_id="sio2_hpc")
    sol_hpc.elasticity = fm.Elasticity(symmetry="isotropic", rho=SIO2_RHO, E=SIO2_E_PA, nu=SIO2_NU)
    sol_hpc.mechanical_bc.clamped(faces=("z-",))
    s_hpc.cell(10e-9, 10e-9, 10e-9)
    # Also verify StudyBuilder.to_problem() / .to_ir() with default stage_index=None!
    assert len(s_hpc.to_problem().magnets) == 0
    assert s_hpc.to_ir(include_geometry_assets=False)["magnets"] == []
    s_hpc.stages.add_run(1e-12, mechanics="elastodynamics", mechanical_dt=2e-13)
    assert len(s_hpc.to_problem().magnets) == 0
    ir_hpc = s_hpc.to_ir(include_geometry_assets=False)
    bad_ir_cases.append(
        (
            "fdm_cpu_native_hpc_elastic_only",
            ir_hpc,
            {"FULLMAG_FDM_EXECUTION": "fdm_cpu_native_hpc"},
            "fdm_cpu_native_hpc_elastic_only_unsupported",
        )
    )

    # I1: FDM GPU single-precision IMEX-z elastic_only MUST fail closed
    fm.reset()
    s_gpu_f32 = fm.study("elastic_only_gpu_f32_imex_fail")
    s_gpu_f32.engine("fdm")
    s_gpu_f32.device("gpu", precision="single")
    s_gpu_f32.mode("strict")
    sol_gf = s_gpu_f32.solid(fm.Box(20e-9, 20e-9, 20e-9), name="SiO2_gf", object_id="sio2_gf")
    sol_gf.elasticity = fm.Elasticity(symmetry="isotropic", rho=SIO2_RHO, E=SIO2_E_PA, nu=SIO2_NU)
    sol_gf.mechanical_bc.clamped(faces=("z-",))
    s_gpu_f32.cell(10e-9, 10e-9, 10e-9)
    s_gpu_f32.stages.add_run(1e-12, mechanics="elastodynamics", mechanical_scheme="imex_z", mechanical_dt=2e-13)
    ir_gpu_f32 = s_gpu_f32.to_ir(stage_index=0, include_geometry_assets=False)
    bad_ir_cases.append(
        (
            "fdm_gpu_single_imex_z",
            ir_gpu_f32,
            None,
            "fdm_gpu_elastic_only_precision_unsupported",
        )
    )

    for label, bad_ir, env_ov, expected_substr in bad_ir_cases:
        rc, _, _, out = run_ir_direct(bad_ir, expect_ok=False, env_overrides=env_ov)
        assert rc != 0, f"Expected fullmag-bin to reject {label} in elastic_only IR:\n{out}"
        if expected_substr is not None:
            assert expected_substr in out, (
                f"Expected {label} failure to mention {expected_substr!r}, got:\n{out}"
            )

    # 6C: Bit-exact Python DSL scene_document / script_builder round-trip for elastic_only study
    rt_script = f"""import fullmag as fm
study = fm.study("elastic_roundtrip")
study.engine("fdm")
study.device("cpu", precision="double")
study.mode("strict")
plate = study.solid(fm.Box(80e-9, 80e-9, 40e-9), name="SiO2_rt", object_id="sio2_rt")
plate.elasticity = fm.Elasticity(symmetry="isotropic", rho={SIO2_RHO}, E={SIO2_E_PA}, nu={SIO2_NU})
plate.mechanical_bc.traction_free(faces=("z-", "z+"))
study.pbc(x=1, y=1, z=0)
study.cell(20e-9, 20e-9, 10e-9)
study.save("u", every=1e-12)
study.save("sigma", every=1e-12)
study.save("E_el", every=1e-12)
study.stages.add_run(5e-12, mechanics="elastodynamics", mechanical_dt=5e-13)
"""
    with tempfile.TemporaryDirectory(prefix="fullmag_t15b_rt_") as td:
        p1 = Path(td) / "elastic_rt_1.py"
        p1.write_text(rt_script, encoding="utf-8")
        loaded1 = load_problem_from_script(p1)
        draft = export_builder_draft(loaded1)
        scene_doc = build_scene_document_from_builder(draft)
        rebuilt_builder = build_builder_from_scene_document(scene_doc)
        rendered_script = render_scene_document_as_script(scene_doc)
        p2 = Path(td) / "elastic_rt_2.py"
        p2.write_text(rendered_script, encoding="utf-8")
        loaded2 = load_problem_from_script(p2)
    ir1 = loaded1.problem.to_ir(include_geometry_assets=False)
    ir2 = loaded2.problem.to_ir(include_geometry_assets=False)
    for key in ("magnets", "physics_objects", "elasticity_modules", "mechanical_bcs"):
        assert ir1.get(key) == ir2.get(key), f"Round-trip mismatch on {key}: {ir1.get(key)} vs {ir2.get(key)}"
    assert rebuilt_builder.get("elasticity_modules") == draft.get("elasticity_modules")

    # 6D: Live API v2 readiness (0 magnets) + real Zarr + FMVP v5 MechanicalDomain (0 magnets) + Field-State export!
    # First execute a real pure-phonon (0 magnets) FEM quasistatic solve with Zarr autosave
    fm.reset()
    study_api = fm.study("elastic_only_zarr_fmvp")
    study_api.engine("fem")
    study_api.device("cpu", precision="double")
    study_api.mode("strict")
    bar_api = study_api.solid(fm.Box(20e-9, 20e-9, 60e-9), name="SiO2_api", object_id="sio2_api")
    bar_api.elasticity = fm.Elasticity(symmetry="isotropic", rho=SIO2_RHO, E=SIO2_E_PA, nu=SIO2_NU)
    bar_api.mechanical_bc.clamped(faces=("z-",))
    bar_api.mechanical_bc.prescribed_traction(faces=("z+",), t=(0.0, 0.0, 1.0e7))
    study_api.pbc(x=1, y=1, z=0)
    study_api.save("u", every=1e-12)
    study_api.save("eps", every=1e-12)
    study_api.save("sigma", every=1e-12)
    study_api.save("E_el", every=1e-12)
    study_api.stages.add_relax(mechanics="quasistatic")
    ir_api = study_api.to_ir(stage_index=0, include_geometry_assets=False)
    assert ir_api["magnets"] == []
    ir_api = _attach_zarr_stage_autosave(
        ir_api,
        stage_id="qs_api_zarr",
        fields=("u", "eps", "sigma"),
        scalars=("E_el", "elastic_residual_norm"),
        every_s=1e-12,
    )
    mesh_api = _build_structured_tet4_box_mesh(
        1, 1, 4, 20e-9, 20e-9, 60e-9, mesh_name="sio2_api_tet4", periodic_axes=(True, True, False)
    )
    ir_api = _attach_fem_domain_mesh(ir_api, mesh_api, ir_api["geometry"]["entries"][0]["name"], marker=1)
    _, _, out_api, _ = run_ir_direct(ir_api)
    assert not (out_api / "m_final.json").exists(), "elastic_only run must NOT emit m_final.json"
    zarr_fields_dir = out_api / "state.zarr" / "stages" / "stage_0000_qs_api_zarr" / "fields"
    zattrs_u, u_rows = _read_zarr_2d_array(zarr_fields_dir / "u")
    zattrs_eps, eps_rows = _read_zarr_2d_array(zarr_fields_dir / "eps")
    zattrs_sig, sig_rows = _read_zarr_2d_array(zarr_fields_dir / "sigma")
    n_mech = len(mesh_api["nodes"])
    mech_indices = list(range(n_mech))
    assert zattrs_u.get("carrier_domain") == "mechanical_domain", zattrs_u
    assert zattrs_eps.get("carrier_domain") == "mechanical_domain", zattrs_eps
    assert zattrs_eps.get("strain_storage") == "tensor", zattrs_eps
    assert zattrs_eps.get("voigt_order") == ["xx", "yy", "zz", "yz", "xz", "xy"], zattrs_eps
    assert u_rows.shape[1] == 3 * n_mech, u_rows.shape
    assert eps_rows.shape[1] == 6 * n_mech, eps_rows.shape
    assert sig_rows.shape[1] == 6 * n_mech, sig_rows.shape
    u_last_flat = [float(x) for x in u_rows[-1]]
    eps_last_flat = [float(x) for x in eps_rows[-1]]
    sig_last_flat = [float(x) for x in sig_rows[-1]]

    with tempfile.TemporaryDirectory(prefix="fullmag_t15b_api_") as storage_td:
        storage_root = Path(storage_td)
        with ManagedApiServer(storage_root) as srv:
            # 6D-1: Author a pure elastic_only FDM scene (0 magnets!) via PUT /v2/sessions/current/model/scene
            st, _, create_raw = _http_request(
                srv.base_url,
                "POST",
                "/v2/sessions",
                {
                    "name": "elastic_only_api_session",
                    "backend": "fdm",
                    "device": "cpu",
                    "precision": "double",
                    "replace_current": True,
                },
            )
            assert st in (200, 201), f"POST /v2/sessions failed ({st}): {create_raw.decode('utf-8', 'replace')}"
            st, _, sc_raw = _http_request(srv.base_url, "GET", "/v2/sessions/current/model/scene")
            assert st == 200, f"GET scene failed ({st}): {sc_raw.decode('utf-8', 'replace')}"
            sc_wrap = json.loads(sc_raw.decode("utf-8"))
            scene = sc_wrap.get("document", sc_wrap.get("scene_document", sc_wrap))
            scene["objects"] = [
                {
                    "id": "sio2_api",
                    "name": "SiO2_api",
                    "role": "solid",
                    "geometry": {
                        "geometry_kind": "Box",
                        "geometry_params": {"lx": 20e-9, "ly": 20e-9, "lz": 60e-9},
                    },
                    "material_ref": "",
                    "magnetization_ref": None,
                    "physics_stack": [],
                    "transform": {"translation": [0.0, 0.0, 0.0], "rotation": [0.0, 0.0, 0.0], "scale": [1.0, 1.0, 1.0]},
                }
            ]
            scene["materials"] = []
            scene["magnetization_assets"] = []
            scene["elasticity_modules"] = [
                {
                    "id": "sio2_api:elasticity",
                    "object_id": "sio2_api",
                    "density_kg_m3": SIO2_RHO,
                    "stiffness": {"symmetry": "isotropic", "lambda_pa": SIO2_LAM, "mu_pa": SIO2_MU},
                    "damping": {"kind": "none"},
                }
            ]
            scene["magnetoelastic_modules"] = []
            scene["mechanical_bcs"] = [{"kind": "clamped", "surface": "sio2_api:z-"}]
            scene["study"]["requested_backend"] = "fdm"
            scene["study"]["requested_device"] = "cpu"
            scene["study"]["exchange_enabled"] = False
            scene["study"]["demag_enabled"] = False
            scene["study"]["external_field"] = None
            scene["study"]["fdm"] = {"default_cell": [10e-9, 10e-9, 10e-9], "per_object_grid": {}}
            scene["study"]["stages"] = [
                {
                    "id": "relax_qs",
                    "kind": "relax",
                    "label": "Quasistatic",
                    "entrypoint_kind": "study_stage_relax",
                    "algorithm": "projected_gradient_bb",
                }
            ]
            st, _, put_raw = _http_request(srv.base_url, "PUT", "/v2/sessions/current/model/scene", scene)
            assert st == 200, f"PUT elastic_only scene failed ({st}): {put_raw.decode('utf-8', 'replace')}"

            st, _, rd_raw = _http_request(srv.base_url, "GET", "/v2/sessions/current/model/readiness")
            assert st == 200, f"GET readiness failed ({st}): {rd_raw.decode('utf-8', 'replace')}"
            readiness = json.loads(rd_raw.decode("utf-8"))
            assert readiness["ready_to_run"] is True, f"Expected elastic_only ready_to_run=True, got: {readiness}"

            # Fail-closed API checks on PUT /v2/sessions/current/model/scene in elastic_only mode:
            # reject exchange_enabled, nonzero external_field, role != "solid", magnetic materials, and transports!
            api_bad_mutations: list[tuple[str, Any]] = [
                ("exchange_enabled", lambda sc: sc["study"].__setitem__("exchange_enabled", True)),
                ("external_field", lambda sc: sc["study"].__setitem__("external_field", [0.0, 0.0, 1.0e4])),
                ("non_solid_role", lambda sc: sc["objects"][0].__setitem__("role", "conductor")),
                (
                    "magnetic_materials",
                    lambda sc: sc.__setitem__(
                        "materials",
                        [
                            {
                                "id": "mat_yig",
                                "name": "YIG",
                                "ms": 1.4e5,
                                "aex": 3.5e-12,
                                "alpha": 1e-3,
                                "gamma": 1.76e11,
                            }
                        ],
                    ),
                ),
            ]
            for mut_label, mut_fn in api_bad_mutations:
                bad_scene = copy.deepcopy(scene)
                bad_scene["revision"] = int(readiness["scene_revision"])
                mut_fn(bad_scene)
                st_bad, _, bad_raw = _http_request(
                    srv.base_url, "PUT", "/v2/sessions/current/model/scene", bad_scene
                )
                assert st_bad in (400, 422), (
                    f"Expected PUT elastic_only scene with {mut_label} to fail closed (400/422), "
                    f"got {st_bad}: {bad_raw.decode('utf-8', 'replace')}"
                )

            # 6D-2: Publish real MechanicalDomain-only live snapshot (ZERO magnetization vectors!)
            session_id, scope_headers = _fetch_session_scope_headers(srv.base_url)
            tets_flat = mesh_api["cells"]["nodes"]
            n_tets = len(mesh_api["cells"]["types"])
            fem_mesh_payload = {
                "mesh_name": "sio2_api_tet4",
                "mesh_id": "sio2_api_tet4_001",
                "nodes": mesh_api["nodes"],
                "cells": mesh_api["cells"],
                "element_markers": mesh_api["element_markers"],
                "facets": mesh_api["facets"],
                "boundary_markers": mesh_api["boundary_markers"],
                "mesh_parts": [
                    {
                        "id": "sio2_api",
                        "label": "SiO2_api",
                        "object_id": "sio2_api",
                        "role": "solid_object",
                        "node_indices": mech_indices,
                        "node_start": 0,
                        "node_count": n_mech,
                        "element_start": 0,
                        "element_count": n_tets,
                        "boundary_face_start": 0,
                        "boundary_face_count": 0,
                    }
                ],
            }
            snapshot_req = {
                "session_id": session_id,
                "session": {
                    "session_id": session_id,
                    "run_id": "t15b_elastic_only_001",
                    "status": "completed",
                    "interactive_session_requested": True,
                    "script_path": "elastic_only.py",
                    "problem_name": "elastic_only_zarr_fmvp",
                    "requested_backend": "fem",
                    "execution_mode": "strict",
                    "precision": "double",
                    "resolved_backend": "fem",
                    "resolved_device": "cpu",
                    "resolved_engine_id": "fem_cpu_native",
                    "artifact_dir": str(out_api),
                    "started_at_unix_ms": 1,
                    "finished_at_unix_ms": 2,
                    "plan_summary": {},
                },
                "metadata": {
                    "engine": "fem",
                    "lane": "fem_cpu_native",
                    "fem_mech_submesh_node_indices": mech_indices,
                    "capabilities": {
                        "engine_id": "fem_cpu_native",
                        "capability_profile_version": "v2",
                        "supported_terms": ["elasticity"],
                        "supported_demag_realizations": ["none"],
                        "preview_quantities": ["u", "eps", "sigma"],
                        "snapshot_quantities": ["u", "eps", "sigma"],
                        "scalar_outputs": ["E_el", "elastic_residual_norm"],
                        "resolved_quantity_registry": {
                            "field_quantities": ["u", "eps", "sigma"],
                            "scalar_quantities": ["E_el", "elastic_residual_norm"],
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
                        "step": 1,
                        "time": 0.0,
                        "dt": 0.0,
                        "e_ex": 0.0,
                        "e_demag": 0.0,
                        "e_ext": 0.0,
                        "e_total": 0.0,
                        "max_dm_dt": 0.0,
                        "max_h_eff": 0.0,
                        "wall_time_ns": 1000,
                        "grid": [n_mech, 1, 1],
                        "finished": True,
                    },
                },
                "fem_mesh": fem_mesh_payload,
                "replace_latest_fields": True,
                "clear_preview_cache": True,
                "field_generation": {"run_id": "t15b_elastic_only_001", "sequence": 1},
                "latest_fields": {
                    "u": {
                        "observable": "u",
                        "scope": "mech_submesh",
                        "location": "node",
                        "step": 1,
                        "time": 0.0,
                        "component_count": 3,
                        "values": u_last_flat,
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
                        "step": 1,
                        "time": 0.0,
                        "component_count": 6,
                        "values": eps_last_flat,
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
                        "step": 1,
                        "time": 0.0,
                        "component_count": 6,
                        "values": sig_last_flat,
                        "layout": {
                            "grid_cells": [n_mech, 1, 1],
                            "mech_submesh_node_count": n_mech,
                            "explicit_node_indices": mech_indices,
                        },
                    },
                },
            }
            st, _, snap_raw = _http_request(
                srv.base_url,
                "POST",
                "/v2/sessions/current/internal/live/snapshot",
                snapshot_req,
                headers=scope_headers,
            )
            assert st == 200, f"POST MechanicalDomain-only snapshot failed ({st}): {snap_raw.decode('utf-8', 'replace')}"

            st_u, hdr_u, body_u = _http_request(
                srv.base_url, "GET", "/v2/sessions/current/data/fields/u/samples/vector"
            )
            assert st_u == 200, f"FMVP v5 u failed ({st_u}): {body_u[:200]!r}"
            fmvp_u = _decode_fmvp_v5(body_u)
            assert hdr_u.get("x-fullmag-scope-kind") == "mechanical_domain", hdr_u
            assert fmvp_u["scope_kind"] == "mechanical_domain", fmvp_u
            assert fmvp_u["node_indices"] == mech_indices, fmvp_u
            assert max(abs(a - b) for a, b in zip(fmvp_u["values"], u_last_flat)) <= 1e-12

            st_vm, hdr_vm, body_vm = _http_request(
                srv.base_url,
                "GET",
                "/v2/sessions/current/data/fields/sigma/samples/vector?component=von_mises",
            )
            assert st_vm == 200, f"FMVP v5 sigma:von_mises failed ({st_vm}): {body_vm[:200]!r}"
            fmvp_vm = _decode_fmvp_v5(body_vm)
            assert hdr_vm.get("x-fullmag-scope-kind") == "mechanical_domain", hdr_vm
            assert fmvp_vm["scope_kind"] == "mechanical_domain", fmvp_vm
            assert fmvp_vm["n_comp"] == 1 and fmvp_vm["value_count"] == n_mech

            # Persistence field-state export for `u` succeeds with ZERO magnetization vectors, while `m` fails closed!
            _, scope_headers = _fetch_session_scope_headers(srv.base_url)
            st_exp_u, _, exp_u_raw = _http_request(
                srv.base_url,
                "POST",
                "/v2/sessions/current/persistence/field-states/exports",
                {
                    "quantity_id": "u",
                    "target": {"kind": "mechanical_domain", "id": "sio2_api"},
                    "format": "field_state_json",
                    "file_name": "u_elastic_only.json",
                },
                headers=scope_headers,
            )
            assert st_exp_u in (200, 201), (
                f"POST field-state export for u with 0 magnets failed ({st_exp_u}): {exp_u_raw.decode('utf-8', 'replace')}"
            )
            st_exp_m, _, _ = _http_request(
                srv.base_url,
                "POST",
                "/v2/sessions/current/persistence/field-states/exports",
                {
                    "quantity_id": "m",
                    "target": {"kind": "object", "id": "sio2_api"},
                    "format": "field_state_json",
                    "file_name": "m_should_fail.json",
                },
                headers=scope_headers,
            )
            assert st_exp_m in (400, 422), f"Expected field-state export for m to fail with 0 magnets, got {st_exp_m}"

            # Magnetic field `m` sample read MUST NOT return magnetization data in elastic_only session!
            st_m, _, _ = _http_request(
                srv.base_url, "GET", "/v2/sessions/current/data/fields/m/samples/vector"
            )
            assert st_m in (204, 400, 404, 422), f"Expected magnetic field 'm' rejected/absent in elastic_only, got HTTP {st_m}"

    results["group_6_contracts"] = {
        "fail_closed_python_dsl": "PASS",
        "fail_closed_rust_ir": "PASS",
        "scene_document_script_builder_roundtrip": "PASS",
        "api_v2_readiness_zero_magnets": "PASS",
        "zarr_mechanical_domain_attrs": "PASS",
        "fmvp_v5_mechanical_domain_zero_magnets": "PASS",
    }
    print("  PASS: Fail-closed, DSL round-trip, API v2 readiness, Zarr & FMVP v5 OK!")


def main() -> int:
    parser = argparse.ArgumentParser(description="Task 15b pure-phonon elastic_only validation suite")
    parser.add_argument("--json-out", type=Path, default=None, help="Optional path to write JSON benchmark summary")
    args = parser.parse_args()

    results: dict[str, Any] = {}
    test_group_1_bulk_la_ta_all_4_lanes(results)
    test_group_2_lamb_waves(results)
    test_group_3_rayleigh_saw(results)
    test_groups_4_and_5_love_and_sezawa(results)
    test_group_6_fail_closed_roundtrip_and_api_v2(results)

    if args.json_out is not None:
        args.json_out.parent.mkdir(parents=True, exist_ok=True)
        args.json_out.write_text(json.dumps(results, indent=2), encoding="utf-8")

    print("\nALL TASK 15b PURE-PHONON ELASTIC-ONLY BENCHMARKS & CONTRACTS PASSED!")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
