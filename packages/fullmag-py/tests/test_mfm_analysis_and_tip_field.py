"""Unit and physics contract tests for dual-pass terrain-following MFM analysis and tip field.

Covers Task 6 and Review Focus #5 from:
- docs/physics/1070-strained-vdw-curvilinear-shells-thermodynamics-llb-and-mfm.md
- docs/superpowers/plans/2026-12-16-strained-vdw-curvilinear-wrinkle-implementation-plan.md
"""

from __future__ import annotations

import json
import math
import sys
from pathlib import Path

import numpy as np
import pytest

from fullmag.analysis import (
    CartesianGrid,
    FEMMagnetizationState,
    MfmAirboxCrossCheck,
    MfmAnalysisError,
    MfmCollisionError,
    MfmScanResult,
    MfmTipSpec,
    StructuredMagnetization,
    compute_mfm_lift_scan,
    evaluate_dipolar_tip_field,
)
from fullmag.meshing import MeshData

MU0 = 4.0e-7 * math.pi
WORKTREE_ROOT = Path(__file__).resolve().parents[3]


def _import_analytics_oracle():
    scripts_dir = str(WORKTREE_ROOT / "scripts")
    if scripts_dir not in sys.path:
        sys.path.insert(0, scripts_dir)
    import test_strained_vdw_wrinkle_physics_analytics as oracle

    return oracle


def _cube_to_five_tets(v: list[int]) -> list[list[int]]:
    """Split a hex cell with corners (x0/x1, y0/y1, z0/z1) into 5 conformal tet4 elements."""
    # Vertex ordering:
    # 0:(0,0,0), 1:(1,0,0), 2:(1,1,0), 3:(0,1,0),
    # 4:(0,0,1), 5:(1,0,1), 6:(1,1,1), 7:(0,1,1)
    v0, v1, v2, v3, v4, v5, v6, v7 = v
    return [
        [v0, v1, v2, v5],
        [v0, v2, v3, v7],
        [v0, v4, v5, v7],
        [v2, v5, v6, v7],
        [v0, v2, v5, v7],
    ]


def _build_structured_tet4_mesh(
    xs: np.ndarray,
    ys: np.ndarray,
    z_grid: np.ndarray,
    element_marker_fn,
) -> MeshData:
    """Build a valid MeshData of tet4 elements on a curvilinear (nx, ny, nz) vertex grid.

    z_grid has shape (nx, ny, nz) giving z(ix, iy, iz).
    """
    nx, ny, nz = len(xs), len(ys), z_grid.shape[2]
    assert z_grid.shape == (nx, ny, nz)

    nodes = np.zeros((nx * ny * nz, 3), dtype=np.float64)
    for ix in range(nx):
        for iy in range(ny):
            for iz in range(nz):
                idx = (ix * ny + iy) * nz + iz
                nodes[idx] = (xs[ix], ys[iy], z_grid[ix, iy, iz])

    def nid(ix: int, iy: int, iz: int) -> int:
        return (ix * ny + iy) * nz + iz

    tets: list[list[int]] = []
    markers: list[int] = []
    for ix in range(nx - 1):
        for iy in range(ny - 1):
            for iz in range(nz - 1):
                corners = [
                    nid(ix, iy, iz),
                    nid(ix + 1, iy, iz),
                    nid(ix + 1, iy + 1, iz),
                    nid(ix, iy + 1, iz),
                    nid(ix, iy, iz + 1),
                    nid(ix + 1, iy, iz + 1),
                    nid(ix + 1, iy + 1, iz + 1),
                    nid(ix, iy + 1, iz + 1),
                ]
                marker = int(element_marker_fn(ix, iy, iz))
                for tet in _cube_to_five_tets(corners):
                    # Ensure positive orientation for valid MeshData
                    p = nodes[tet]
                    det = float(np.linalg.det(np.column_stack((p[1] - p[0], p[2] - p[0], p[3] - p[0]))))
                    if det < 0.0:
                        tet = [tet[0], tet[2], tet[1], tet[3]]
                    tets.append(tet)
                    markers.append(marker)

    return MeshData.from_legacy_tet4(
        nodes=nodes,
        elements=np.asarray(tets, dtype=np.int32),
        element_markers=np.asarray(markers, dtype=np.uint32),
        boundary_faces=np.zeros((0, 3), dtype=np.int32),
        boundary_markers=np.zeros((0,), dtype=np.uint32),
    )


def _build_slab_prism6_mesh(
    xs: np.ndarray,
    ys: np.ndarray,
    z_bottom: float,
    z_top: float,
) -> MeshData:
    """Build a single-layer prism6 MeshData on a rectangular grid."""
    nx, ny = len(xs), len(ys)
    nodes = np.zeros((nx * ny * 2, 3), dtype=np.float64)
    for iz, zval in enumerate((z_bottom, z_top)):
        for ix in range(nx):
            for iy in range(ny):
                idx = iz * (nx * ny) + ix * ny + iy
                nodes[idx] = (xs[ix], ys[iy], zval)

    def nid(ix: int, iy: int, iz: int) -> int:
        return iz * (nx * ny) + ix * ny + iy

    cell_nodes_list: list[int] = []
    cell_offsets: list[int] = [0]
    cell_types: list[str] = []
    for ix in range(nx - 1):
        for iy in range(ny - 1):
            b00 = nid(ix, iy, 0)
            b10 = nid(ix + 1, iy, 0)
            b11 = nid(ix + 1, iy + 1, 0)
            b01 = nid(ix, iy + 1, 0)
            t00 = nid(ix, iy, 1)
            t10 = nid(ix + 1, iy, 1)
            t11 = nid(ix + 1, iy + 1, 1)
            t01 = nid(ix, iy + 1, 1)
            for prism in (
                [b00, b10, b11, t00, t10, t11],
                [b00, b11, b01, t00, t11, t01],
            ):
                cell_nodes_list.extend(prism)
                cell_offsets.append(len(cell_nodes_list))
                cell_types.append("prism6")

    n_cells = len(cell_types)
    return MeshData(
        nodes=nodes,
        cell_types=np.asarray(cell_types, dtype=np.str_),
        cell_offsets=np.asarray(cell_offsets, dtype=np.int64),
        cell_nodes=np.asarray(cell_nodes_list, dtype=np.int32),
        element_markers=np.ones((n_cells,), dtype=np.uint32),
        facet_types=np.asarray([], dtype=np.str_),
        facet_roles=np.asarray([], dtype=np.str_),
        facet_offsets=np.asarray([0], dtype=np.int64),
        facet_nodes=np.asarray([], dtype=np.int32),
        boundary_markers=np.asarray([], dtype=np.uint32),
        cell_global_ordinals=np.arange(n_cells, dtype=np.int64),
        facet_global_ordinals=np.asarray([], dtype=np.int64),
    )


def test_mfm_tip_spec_validation_and_serialization():
    spec_scalar = MfmTipSpec(
        tip_moment_Am2=-2.5e-16,
        tip_monopole_Am=1.2e-9,
        cantilever_q_over_k=850.0,
    )
    assert spec_scalar.tip_moment_Am2 == -2.5e-16
    assert spec_scalar.tip_moment_z_Am2 == -2.5e-16
    assert spec_scalar.tip_moment_vector_Am2 == (0.0, 0.0, -2.5e-16)
    payload = spec_scalar.to_dict()
    assert json.loads(json.dumps(payload)) == payload
    assert payload["cantilever_q_over_k"] == 850.0

    spec_vec = MfmTipSpec(
        tip_moment_Am2=(1.0e-17, -2.0e-17, 1.0e-16),
        tip_monopole_Am=0.0,
        cantilever_q_over_k=1.0e3,
    )
    assert spec_vec.tip_moment_vector_Am2 == (1.0e-17, -2.0e-17, 1.0e-16)
    assert spec_vec.tip_moment_z_Am2 == 1.0e-16

    with pytest.raises(ValueError, match="cantilever_q_over_k"):
        MfmTipSpec(cantilever_q_over_k=0.0)
    with pytest.raises(ValueError, match="cantilever_q_over_k"):
        MfmTipSpec(cantilever_q_over_k=-10.0)
    with pytest.raises(ValueError, match="cantilever_q_over_k"):
        MfmTipSpec(cantilever_q_over_k=float("nan"))
    with pytest.raises(ValueError, match="tip_monopole_Am"):
        MfmTipSpec(tip_monopole_Am=float("inf"))
    with pytest.raises(ValueError, match="tip_moment_Am2"):
        MfmTipSpec(tip_moment_Am2=(1.0, 2.0))  # type: ignore[arg-type]
    with pytest.raises(ValueError):
        MfmTipSpec(tip_moment_Am2=True)  # type: ignore[arg-type]


def test_evaluate_dipolar_tip_field_exact_dipole_monopole_and_singularity_guard():
    pos = np.array([10.0e-9, -5.0e-9, 90.0e-9], dtype=np.float64)
    dz = 40.0e-9
    dx = 30.0e-9

    # 1. On-axis & equatorial closed-form dipole checks
    m_z = 2.0e-16
    p_axis = pos + np.array([0.0, 0.0, -dz])
    p_eq = pos + np.array([dx, 0.0, 0.0])

    H_axis = evaluate_dipolar_tip_field(p_axis, pos, moment_Am2=m_z, monopole_Am=0.0)
    expected_axis = np.array([0.0, 0.0, 2.0 * m_z / (4.0 * math.pi * dz**3)])
    assert H_axis.shape == (3,)
    np.testing.assert_allclose(H_axis, expected_axis, rtol=1e-13, atol=1e-20)

    H_eq = evaluate_dipolar_tip_field(p_eq, pos, moment_Am2=(0.0, 0.0, m_z), monopole_Am=0.0)
    expected_eq = np.array([0.0, 0.0, -m_z / (4.0 * math.pi * dx**3)])
    np.testing.assert_allclose(H_eq, expected_eq, rtol=1e-13, atol=1e-20)

    # 2. Pure monopole check
    q = 3.5e-9
    pts = np.array(
        [
            [0.0, 0.0, 20.0e-9],
            [25.0e-9, -15.0e-9, 10.0e-9],
            [-40.0e-9, 30.0e-9, 50.0e-9],
        ],
        dtype=np.float64,
    )
    H_mono = evaluate_dipolar_tip_field(pts, pos, moment_Am2=0.0, monopole_Am=q)
    R = pts - pos[None, :]
    r = np.linalg.norm(R, axis=-1, keepdims=True)
    expected_mono = (q / (4.0 * math.pi)) * R / (r**3)
    np.testing.assert_allclose(H_mono, expected_mono, rtol=1e-13, atol=1e-20)

    # 3. General 3D dipole + monopole verified against -grad(phi_tip) via central FD
    m_vec = np.array([0.7e-16, -0.4e-16, 1.8e-16], dtype=np.float64)
    H_comb = evaluate_dipolar_tip_field(pts, pos, moment_Am2=m_vec, monopole_Am=q)
    # Polarity reversal must negate field exactly (Fig. S17 tip-switching symmetry)
    H_rev = evaluate_dipolar_tip_field(pts, pos, moment_Am2=-m_vec, monopole_Am=-q)
    np.testing.assert_allclose(H_rev, -H_comb, rtol=1e-14, atol=1e-20)

    def phi_tip(p: np.ndarray) -> np.ndarray:
        dp = p - pos[None, :]
        dist = np.linalg.norm(dp, axis=-1)
        return (1.0 / (4.0 * math.pi)) * (q / dist + np.sum(m_vec[None, :] * dp, axis=-1) / (dist**3))

    eps = 1.0e-13
    H_fd = np.zeros_like(pts)
    for axis in range(3):
        p_plus = pts.copy()
        p_minus = pts.copy()
        p_plus[:, axis] += eps
        p_minus[:, axis] -= eps
        H_fd[:, axis] = -(phi_tip(p_plus) - phi_tip(p_minus)) / (2.0 * eps)
    np.testing.assert_allclose(H_comb, H_fd, rtol=1e-8, atol=1e-12)

    # 4. Fail-closed singularity / collision guard
    with pytest.raises(MfmCollisionError):
        evaluate_dipolar_tip_field(pos, pos, moment_Am2=m_vec, monopole_Am=q)
    with pytest.raises(MfmCollisionError):
        evaluate_dipolar_tip_field(pos + np.array([0.0, 0.0, 1.0e-13]), pos, moment_Am2=m_vec)
    with pytest.raises(ValueError):
        evaluate_dipolar_tip_field(np.array([1.0, 2.0]), pos, moment_Am2=m_vec)


def test_mfm_terrain_following_analytical_derivatives_pbc():
    """Review Focus #5: analytical dHz/dz & d2Hz/dz2 parity (< 1e-7 vs FD and exact vs oracle)."""
    oracle = _import_analytics_oracle()

    srcs = np.array(
        [
            [0.0, 0.0, 0.0],
            [15.0e-9, -8.0e-9, 5.0e-9],
            [-12.0e-9, 14.0e-9, 12.0e-9],
        ],
        dtype=np.float64,
    )
    moms = np.array(
        [
            [0.2e-16, -0.1e-16, 1.5e-16],
            [-0.4e-16, 0.3e-16, 0.9e-16],
            [0.15e-16, 0.25e-16, -1.1e-16],
        ],
        dtype=np.float64,
    )
    state = {"cell_centers_m": srcs, "moments_Am2": moms}

    def curved_top(x: np.ndarray, y: np.ndarray) -> np.ndarray:
        return 55.0e-9 * np.exp(-0.5 * (x / 120.0e-9) ** 2) + 5.0e-9 * np.cos(2.0 * math.pi * y / 80.0e-9)

    xs = np.linspace(-60.0e-9, 60.0e-9, 7)
    ys = np.linspace(-30.0e-9, 30.0e-9, 5)
    X, Y = np.meshgrid(xs, ys, indexing="xy")
    scan_xy = np.stack([X, Y], axis=-1)  # (5, 7, 2)

    tip = MfmTipSpec(
        tip_moment_Am2=1.2e-16,
        tip_monopole_Am=0.4e-9,
        cantilever_q_over_k=1.25e3,
    )
    lift_m = 40.0e-9
    res = compute_mfm_lift_scan(
        state,
        top_surface=curved_top,
        lift_m=lift_m,
        scan_xy_m=scan_xy,
        tip=tip,
        pbc_periods=(100.0e-9, 80.0e-9),
        images=(2, 2),
    )

    assert isinstance(res, MfmScanResult)
    assert res.scan_points_m.shape == (5, 7, 3)
    assert res.Hz_Apm.shape == (5, 7)
    assert res.dHz_dz.shape == (5, 7)
    assert res.d2Hz_dz2.shape == (5, 7)
    assert res.dFz_dz.shape == (5, 7)
    assert res.phase_rad.shape == (5, 7)
    assert res.phase_deg.shape == (5, 7)
    assert res.top_surface_z_m.shape == (5, 7)
    assert res.lift_m == lift_m
    np.testing.assert_allclose(res.scan_points_m[..., 2] - res.top_surface_z_m, lift_m, rtol=0.0, atol=1e-18)

    # 1. Exact parity against reference oracle from scripts/test_strained_vdw_wrinkle_physics_analytics.py
    oracle_out = oracle.compute_periodic_terrain_following_mfm_phase(
        res.scan_points_m.reshape(-1, 3),
        srcs,
        moms,
        tip_moment_z=tip.tip_moment_z_Am2,
        tip_monopole_q=tip.tip_monopole_Am,
        cantilever_q_over_k=tip.cantilever_q_over_k,
        period_x=100.0e-9,
        period_y=80.0e-9,
        images=(2, 2),
    )
    np.testing.assert_allclose(res.Hz_Apm.reshape(-1), oracle_out["Hz"], rtol=1e-13, atol=1e-18)
    np.testing.assert_allclose(res.dHz_dz.reshape(-1), oracle_out["dHz_dz"], rtol=1e-13, atol=1e-12)
    np.testing.assert_allclose(res.d2Hz_dz2.reshape(-1), oracle_out["d2Hz_dz2"], rtol=1e-13, atol=1e-6)
    np.testing.assert_allclose(res.dFz_dz.reshape(-1), oracle_out["dFz_dz"], rtol=1e-13, atol=1e-22)
    np.testing.assert_allclose(res.phase_rad.reshape(-1), oracle_out["phase_rad"], rtol=1e-13, atol=1e-20)
    np.testing.assert_allclose(res.phase_deg, np.rad2deg(res.phase_rad), rtol=1e-14, atol=1e-20)

    # 2. Central finite-difference check on analytical derivatives (< 1e-7 relative error)
    eps = 1.0e-13
    res_p = compute_mfm_lift_scan(
        state,
        top_surface=curved_top,
        lift_m=lift_m + eps,
        scan_xy_m=scan_xy,
        tip=tip,
        pbc_periods=(100.0e-9, 80.0e-9),
        images=(2, 2),
    )
    res_m = compute_mfm_lift_scan(
        state,
        top_surface=curved_top,
        lift_m=lift_m - eps,
        scan_xy_m=scan_xy,
        tip=tip,
        pbc_periods=(100.0e-9, 80.0e-9),
        images=(2, 2),
    )
    dHz_fd = (res_p.Hz_Apm - res_m.Hz_Apm) / (2.0 * eps)
    d2Hz_fd = (res_p.dHz_dz - res_m.dHz_dz) / (2.0 * eps)
    rel_err_1 = float(np.max(np.abs(res.dHz_dz - dHz_fd) / np.maximum(np.abs(dHz_fd), 1e-12)))
    rel_err_2 = float(np.max(np.abs(res.d2Hz_dz2 - d2Hz_fd) / np.maximum(np.abs(d2Hz_fd), 1e-6)))
    assert rel_err_1 < 1.0e-7
    assert rel_err_2 < 1.0e-7

    # 3. General 3-vector tip moment dFz_dz = mu0 * (q * dHz/dz + m_tip . d^2H/dz^2) checked vs FD of E_zeeman
    tilted_tip = MfmTipSpec(
        tip_moment_Am2=(0.4e-16, -0.3e-16, 1.1e-16),
        tip_monopole_Am=0.25e-9,
        cantilever_q_over_k=1.0e3,
    )
    res_tilted = compute_mfm_lift_scan(
        state,
        top_surface=curved_top,
        lift_m=lift_m,
        scan_xy_m=scan_xy[:2, :3],
        tip=tilted_tip,
        pbc_periods=(100.0e-9, 80.0e-9),
        images=(1, 1),
    )
    # Verify dFz/dz directly against 2nd z-derivative of dipole interaction energy U = -mu0 * m_tip . H + mu0 * q * phi
    # Wait: F_z = -dU/dz = mu0 * (q * H_z + m_tip . dH/dz) -> dFz/dz = d/dz [mu0 * (q * H_z + m_tip . dH/dz)]
    pts_sub = res_tilted.scan_points_m.reshape(-1, 3)

    def eval_H_vec_pbc(eval_pts: np.ndarray) -> np.ndarray:
        H_tot = np.zeros_like(eval_pts)
        for ix in range(-1, 2):
            for iy in range(-1, 2):
                shift = np.array([ix * 100.0e-9, iy * 80.0e-9, 0.0])
                for s_pt, s_mom in zip(srcs, moms):
                    H_tot += evaluate_dipolar_tip_field(eval_pts, s_pt + shift, moment_Am2=s_mom, monopole_Am=0.0)
        return H_tot

    # 4th-order 5-point central finite difference for d^2H/dz^2 (optimal step balances roundoff & O(h^4))
    eps_h = 1.0e-10
    H0 = eval_H_vec_pbc(pts_sub)
    Hp1 = eval_H_vec_pbc(pts_sub + np.array([0.0, 0.0, eps_h]))
    Hm1 = eval_H_vec_pbc(pts_sub - np.array([0.0, 0.0, eps_h]))
    Hp2 = eval_H_vec_pbc(pts_sub + np.array([0.0, 0.0, 2.0 * eps_h]))
    Hm2 = eval_H_vec_pbc(pts_sub - np.array([0.0, 0.0, 2.0 * eps_h]))
    dHz_num = (-Hp2[:, 2] + 8.0 * Hp1[:, 2] - 8.0 * Hm1[:, 2] + Hm2[:, 2]) / (12.0 * eps_h)
    d2H_num = (-Hp2 + 16.0 * Hp1 - 30.0 * H0 + 16.0 * Hm1 - Hm2) / (12.0 * eps_h**2)
    m_t = np.asarray(tilted_tip.tip_moment_vector_Am2)
    dFz_dz_num = MU0 * (tilted_tip.tip_monopole_Am * dHz_num + d2H_num @ m_t)
    np.testing.assert_allclose(res_tilted.dFz_dz.reshape(-1), dFz_dz_num, rtol=1e-8, atol=1e-18)

    # 4. Chunked summation invariance & object.top_surface_z(x, y) protocol support
    class _TopSurfaceProvider:
        def top_surface_z(self, x: np.ndarray, y: np.ndarray) -> np.ndarray:
            return curved_top(x, y)

    res_chunked = compute_mfm_lift_scan(
        state,
        top_surface=_TopSurfaceProvider(),
        lift_m=lift_m,
        scan_xy_m=scan_xy,
        tip=tip,
        pbc_periods=(100.0e-9, 80.0e-9),
        images=(2, 2),
        chunk_size=3,
    )
    np.testing.assert_allclose(res_chunked.phase_rad, res.phase_rad, rtol=1e-14, atol=1e-20)
    np.testing.assert_allclose(res_chunked.d2Hz_dz2, res.d2Hz_dz2, rtol=1e-14, atol=1e-12)


def test_mfm_1d_and_2d_pbc_replica_convergence():
    # 1. 1D PBC along y: dense line of z-dipoles converges to exact 2D infinite line-dipole continuum
    period_y = 4.0e-9
    mu_z = 1.0e-17
    lambda_z = mu_z / period_y
    z_lift = 40.0e-9
    state_line = {
        "cell_centers_m": np.array([[0.0, 0.0, 0.0]], dtype=np.float64),
        "moments_Am2": np.array([[0.0, 0.0, mu_z]], dtype=np.float64),
    }
    scan_xy = np.array([[0.0, 0.0]], dtype=np.float64)

    # Exact 2D line dipole on axis (Rx=0): Hz = lambda_z / (2 pi z^2), dHz/dz = -lambda_z / (pi z^3), d2Hz/dz2 = 3 lambda_z / (pi z^4)
    hz_exact = lambda_z / (2.0 * math.pi * z_lift**2)
    dhz_exact = -lambda_z / (math.pi * z_lift**3)
    d2hz_exact = 3.0 * lambda_z / (math.pi * z_lift**4)

    errs_hz: list[float] = []
    errs_d2: list[float] = []
    # Note: dipole kernel Hz(y) changes sign at |y| = sqrt(2)*z = 56.6 nm (n_img ~ 14.1),
    # so the asymptotic tail converges monotonically for n_img >= 15.
    for n_img in (16, 32, 64, 128):
        res = compute_mfm_lift_scan(
            state_line,
            top_surface=0.0,
            lift_m=z_lift,
            scan_xy_m=scan_xy,
            pbc_periods=(None, period_y),
            images=(0, n_img),
        )
        errs_hz.append(abs(float(res.Hz_Apm[0]) - hz_exact) / abs(hz_exact))
        errs_d2.append(abs(float(res.d2Hz_dz2[0]) - d2hz_exact) / abs(d2hz_exact))
        if n_img == 128:
            err_d1 = abs(float(res.dHz_dz[0]) - dhz_exact) / abs(dhz_exact)
            assert err_d1 < 5.0e-4

    # Monotonic O(1/L^2) / O(1/L^4) convergence in the asymptotic tail to analytical continuum line-dipole limit
    # Exact asymptotic tail of Hz is 0.5 * (z_lift / L_cut)^2 ~ 0.00305 at n_img=128 (L_cut=512 nm).
    assert errs_hz[0] > errs_hz[1] > errs_hz[2] > errs_hz[3]
    assert errs_d2[0] > errs_d2[1] > errs_d2[2] > errs_d2[3]
    assert 3.8 < (errs_hz[2] / errs_hz[3]) < 4.2
    assert errs_hz[-1] < 3.5e-3
    assert errs_d2[-1] < 1.0e-4

    # 2. 2D PBC: alternating PMA domains converge rapidly and preserve translational invariance
    Lx = 80.0e-9
    Ly = 80.0e-9
    srcs_2d = np.array(
        [
            [-20.0e-9, -20.0e-9, 0.0],
            [+20.0e-9, -20.0e-9, 0.0],
            [-20.0e-9, +20.0e-9, 0.0],
            [+20.0e-9, +20.0e-9, 0.0],
        ],
        dtype=np.float64,
    )
    moms_2d = np.array(
        [
            [0.0, 0.0, +1.0e-16],
            [0.0, 0.0, -1.0e-16],
            [0.0, 0.0, -1.0e-16],
            [0.0, 0.0, +1.0e-16],
        ],
        dtype=np.float64,
    )
    state_2d = {"cell_centers_m": srcs_2d, "moments_Am2": moms_2d}
    probe_xy = np.array([[10.0e-9, -15.0e-9]], dtype=np.float64)
    probe_shifted = probe_xy + np.array([[Lx, Ly]])

    r1 = compute_mfm_lift_scan(state_2d, top_surface=0.0, lift_m=35.0e-9, scan_xy_m=probe_xy, pbc_periods=(Lx, Ly), images=(1, 1))
    r3 = compute_mfm_lift_scan(state_2d, top_surface=0.0, lift_m=35.0e-9, scan_xy_m=probe_xy, pbc_periods=(Lx, Ly), images=(3, 3))
    r6 = compute_mfm_lift_scan(state_2d, top_surface=0.0, lift_m=35.0e-9, scan_xy_m=probe_xy, pbc_periods=(Lx, Ly), images=(6, 6))
    r6_shift = compute_mfm_lift_scan(
        state_2d, top_surface=0.0, lift_m=35.0e-9, scan_xy_m=probe_shifted, pbc_periods=(Lx, Ly), images=(6, 6)
    )

    delta_1_3 = abs(float(r3.d2Hz_dz2[0] - r1.d2Hz_dz2[0]))
    delta_3_6 = abs(float(r6.d2Hz_dz2[0] - r3.d2Hz_dz2[0]))
    assert delta_3_6 < 0.05 * delta_1_3
    # Periodic translational invariance (small truncation error from finite shell at I=6)
    assert abs(float(r6.d2Hz_dz2[0] - r6_shift.d2Hz_dz2[0])) / abs(float(r6.d2Hz_dz2[0])) < 1.0e-4

    # Validation: nonzero images on an open axis must fail closed
    with pytest.raises(ValueError, match="period"):
        compute_mfm_lift_scan(state_line, top_surface=0.0, lift_m=40.0e-9, scan_xy_m=scan_xy, pbc_periods=(None, None), images=(2, 0))


def test_mfm_curved_lift_vs_broken_flat_plane_and_fail_closed_validation():
    """Review Focus #5: reject lift<=0 & flat-plane wrinkle collision; prove high flat-plane flank attenuation."""
    # Build a 3D curved CGT wrinkle FEM tet4 mesh: A0 = 50 nm, w = 120 nm, h = 25 nm
    # Crest top surface: 50 + 12.5 = 62.5 nm; flat wing top surface: 12.5 nm
    h = 25.0e-9
    A0 = 50.0e-9
    w = 120.0e-9
    xs = np.linspace(-300.0e-9, 300.0e-9, 25)
    ys = np.linspace(-20.0e-9, 20.0e-9, 3)
    z0_x = A0 * np.exp(-0.5 * (xs / w) ** 2)
    z_grid = np.zeros((len(xs), len(ys), 2), dtype=np.float64)
    for ix in range(len(xs)):
        z_grid[ix, :, 0] = z0_x[ix] - 0.5 * h
        z_grid[ix, :, 1] = z0_x[ix] + 0.5 * h

    mesh = _build_structured_tet4_mesh(xs, ys, z_grid, lambda _ix, _iy, _iz: 1)
    # Out-of-plane PMA domains (alternating +z / -z stripes across wings + crest)
    m_nodal = np.zeros((mesh.n_nodes, 3), dtype=np.float64)
    m_nodal[:, 2] = np.where(np.sin(2.0 * math.pi * mesh.nodes[:, 0] / 120.0e-9) >= 0.0, 1.0, -1.0)

    fem_state = {"mesh": mesh, "m": m_nodal, "Ms": 1.8e5}
    scan_xy = np.stack([xs, np.zeros_like(xs)], axis=-1)

    # 1. Fail-closed lift_m validation
    for bad_lift in (0.0, -5.0e-9, float("nan"), float("inf")):
        with pytest.raises(ValueError, match="lift_m"):
            compute_mfm_lift_scan(fem_state, top_surface="auto", lift_m=bad_lift, scan_xy_m=scan_xy)

    # 2. Broken low flat-plane scan: z_flat = 12.5 nm + 40 nm = 52.5 nm collides with 62.5 nm crest!
    with pytest.raises(MfmCollisionError):
        compute_mfm_lift_scan(
            fem_state,
            top_surface=12.5e-9,
            lift_m=40.0e-9,
            scan_xy_m=scan_xy,
            pbc_periods=(None, 40.0e-9),
            images=(0, 2),
        )

    # 3. Explicit scan_points_m inside the wrinkle body also rejected fail-closed
    bad_pts = np.array([[0.0, 0.0, 50.0e-9]], dtype=np.float64)
    with pytest.raises(MfmCollisionError):
        compute_mfm_lift_scan(fem_state, scan_points_m=bad_pts, lift_m=40.0e-9)

    # 4. Explicit scan_points_m underneath the wrinkle crest rejected when enforce_above_body=True
    under_pts = np.array([[0.0, 0.0, 10.0e-9]], dtype=np.float64)
    with pytest.raises(MfmCollisionError):
        compute_mfm_lift_scan(fem_state, scan_points_m=under_pts, lift_m=40.0e-9)

    # 5. Terrain-following dual-pass scan ("auto" top surface from FEM mesh!) succeeds cleanly
    curved_res = compute_mfm_lift_scan(
        fem_state,
        top_surface="auto",
        lift_m=40.0e-9,
        scan_xy_m=scan_xy,
        pbc_periods=(None, 40.0e-9),
        images=(0, 3),
    )
    expected_top = z0_x + 0.5 * h
    np.testing.assert_allclose(curved_res.top_surface_z_m, expected_top, rtol=0.0, atol=1e-12)
    np.testing.assert_allclose(curved_res.scan_points_m[:, 2], expected_top + 40.0e-9, rtol=0.0, atol=1e-12)
    assert np.all(np.isfinite(curved_res.phase_deg))

    # 6. Non-colliding HIGH flat-plane scan (z = 62.5 + 40 = 102.5 nm) clears crest but destroys wing sensitivity
    high_flat_res = compute_mfm_lift_scan(
        fem_state,
        top_surface=62.5e-9,
        lift_m=40.0e-9,
        scan_xy_m=scan_xy,
        pbc_periods=(None, 40.0e-9),
        images=(0, 3),
    )
    wing_mask = np.abs(xs) >= 180.0e-9
    wing_curved_amp = float(np.max(np.abs(curved_res.phase_rad[wing_mask])))
    wing_flat_amp = float(np.max(np.abs(high_flat_res.phase_rad[wing_mask])))
    assert wing_curved_amp > 0.0
    assert wing_flat_amp < 0.25 * wing_curved_amp


def test_mfm_fem_element_vs_nodal_and_fdm_state_parity_with_zero_ms_and_llb():
    """Verify FEM (element, nodal, prism6, FEMMagnetizationState) and FDM (StructuredMagnetization, dict) parity."""
    Lx, Ly, Lz = 80.0e-9, 80.0e-9, 20.0e-9
    nx, ny, nz = 8, 8, 2
    Ms0 = 1.8e5
    lift_m = 50.0e-9

    # Non-uniform magnetization + LLB reduced length |m| < 1 + zero-Ms paramagnetic region (x < 0 -> Ms = 0)!
    xs_nodes = np.linspace(-Lx / 2.0, Lx / 2.0, nx + 1)
    ys_nodes = np.linspace(-Ly / 2.0, Ly / 2.0, ny + 1)
    zs_nodes = np.linspace(0.0, Lz, nz + 1)
    z_grid = np.broadcast_to(zs_nodes[None, None, :], (nx + 1, ny + 1, nz + 1)).copy()
    tet_mesh = _build_structured_tet4_mesh(xs_nodes, ys_nodes, z_grid, lambda _ix, _iy, _iz: 1)

    # Uniform m = (0.1, 0.0, 0.7) (LLB |m| < 1) and constant Ms0 for exact slab parity first
    m_vec = np.array([0.1, 0.0, 0.7], dtype=np.float64)
    m_nodes = np.broadcast_to(m_vec, (tet_mesh.n_nodes, 3)).copy()

    grid = CartesianGrid(
        shape_zyx=(nz, ny, nx),
        bounds_min_xyz=(-Lx / 2.0, -Ly / 2.0, 0.0),
        bounds_max_xyz=(Lx / 2.0, Ly / 2.0, Lz),
    )
    m_fdm_zyx = np.broadcast_to(m_vec, (1, nz, ny, nx, 3)).copy()
    structured = StructuredMagnetization(
        values=np.ma.array(m_fdm_zyx, mask=np.zeros_like(m_fdm_zyx, dtype=bool)),
        times=np.array([0.0]),
        grid=grid,
    )
    fem_state_obj = FEMMagnetizationState(
        values=m_nodes,
        mesh=tet_mesh,
        source_path="mem://m",
        mesh_path="mem://mesh",
        dataset="m",
        topology_fingerprint="fp",
        source_fingerprint="sp",
    )

    prism_mesh = _build_slab_prism6_mesh(xs_nodes, ys_nodes, 0.0, Lz)
    m_prism = np.broadcast_to(m_vec, (prism_mesh.n_nodes, 3)).copy()

    scan_xy = np.array(
        [
            [0.0, 0.0],
            [20.0e-9, -15.0e-9],
            [-25.0e-9, 20.0e-9],
        ],
        dtype=np.float64,
    )
    tip = MfmTipSpec(tip_moment_Am2=1.0e-16, tip_monopole_Am=0.1e-9, cantilever_q_over_k=1.0e3)

    res_fem_elem = compute_mfm_lift_scan(
        fem_state_obj,
        top_surface="auto",
        lift_m=lift_m,
        scan_xy_m=scan_xy,
        tip=tip,
        ms_Apm=Ms0,
        moment_mode="element",
    )
    res_fem_nodal = compute_mfm_lift_scan(
        fem_state_obj,
        top_surface="auto",
        lift_m=lift_m,
        scan_xy_m=scan_xy,
        tip=tip,
        ms_Apm=Ms0,
        moment_mode="nodal",
    )
    res_prism = compute_mfm_lift_scan(
        {"mesh": prism_mesh, "m": m_prism, "Ms": Ms0},
        top_surface="auto",
        lift_m=lift_m,
        scan_xy_m=scan_xy,
        tip=tip,
        moment_mode="element",
    )
    res_fdm = compute_mfm_lift_scan(
        structured,
        top_surface="auto",
        lift_m=lift_m,
        scan_xy_m=scan_xy,
        tip=tip,
        ms_Apm=Ms0,
    )

    assert res_fem_elem.source_kind == "fem_element"
    assert res_fem_nodal.source_kind == "fem_nodal"
    assert res_fdm.source_kind == "fdm"

    # At lift = 50 nm (5x voxel spacing), element FEM, prism6 FEM, nodal FEM, and FDM agree closely
    np.testing.assert_allclose(res_fem_elem.Hz_Apm, res_fdm.Hz_Apm, rtol=3e-2)
    np.testing.assert_allclose(res_fem_elem.d2Hz_dz2, res_fdm.d2Hz_dz2, rtol=5e-2)
    np.testing.assert_allclose(res_prism.Hz_Apm, res_fdm.Hz_Apm, rtol=3e-2)
    np.testing.assert_allclose(res_fem_nodal.Hz_Apm, res_fdm.Hz_Apm, rtol=4e-2)

    # Zero-Ms paramagnetic subdomain test on FDM dict:
    # Left half (ix < nx//2) has Ms = 0 (paramagnetic), right half has Ms = Ms0.
    ms_spatial = np.zeros((nz, ny, nx), dtype=np.float64)
    ms_spatial[:, :, nx // 2 :] = Ms0
    fdm_pm_state = {
        "m": m_fdm_zyx[0],
        "Ms": ms_spatial,
        "cell_size_m": grid.cell_size_xyz,
        "origin_m": grid.bounds_min_xyz,
        "axis_order": "zyx",
    }
    res_pm = compute_mfm_lift_scan(fdm_pm_state, top_surface="auto", lift_m=lift_m, scan_xy_m=scan_xy, tip=tip)
    assert res_pm.source_count == nz * ny * nx
    assert res_pm.active_source_count == nz * ny * (nx // 2)
    assert np.all(np.isfinite(res_pm.phase_rad))
    # Physical body collision is STILL enforced on the paramagnetic (Ms == 0) half!
    with pytest.raises(MfmCollisionError):
        compute_mfm_lift_scan(
            fdm_pm_state,
            scan_points_m=np.array([[-20.0e-9, 0.0, 10.0e-9]], dtype=np.float64),
            lift_m=lift_m,
        )

    # JSON serialization contract for UI / OpenAPI consumers
    payload = res_pm.to_dict()
    encoded = json.dumps(payload)
    decoded = json.loads(encoded)
    assert decoded["lift_m"] == lift_m
    assert decoded["source_kind"] == "fdm"
    assert len(decoded["phase_deg"]) == len(scan_xy)
    assert math.isfinite(decoded["phase_peak_to_peak_deg"])


def test_mfm_optional_fem_airbox_crosscheck():
    """Verify optional cross-check against FEM airbox H_demag and demag_phi."""
    # Magnetic slab: z in [0, 20 nm] (marker=1); Airbox above: z in [20 nm, 100 nm] (marker=0)
    xs = np.linspace(-60.0e-9, 60.0e-9, 7)
    ys = np.linspace(-60.0e-9, 60.0e-9, 7)
    zs = np.array([0.0, 20.0e-9, 40.0e-9, 60.0e-9, 80.0e-9, 100.0e-9], dtype=np.float64)
    z_grid = np.broadcast_to(zs[None, None, :], (len(xs), len(ys), len(zs))).copy()
    mesh = _build_structured_tet4_mesh(xs, ys, z_grid, lambda _ix, _iy, iz: 1 if iz == 0 else 0)

    Ms0 = 1.8e5
    m_nodes = np.zeros((mesh.n_nodes, 3), dtype=np.float64)
    m_nodes[:, 2] = 1.0

    # Compute exact analytical dipolar H_demag and scalar potential demag_phi at all airbox nodes
    # from the magnetic elements (marker == 1) to synthesize a clean FEM airbox field
    mag_cells = np.flatnonzero(mesh.element_markers == 1)
    centers = []
    moments = []
    for cid in mag_cells:
        nids = mesh.cell_node_ids(int(cid))
        pts = mesh.nodes[nids]
        vol = abs(float(np.linalg.det(np.column_stack((pts[1] - pts[0], pts[2] - pts[0], pts[3] - pts[0]))))) / 6.0
        centers.append(np.mean(pts, axis=0))
        moments.append(Ms0 * vol * np.array([0.0, 0.0, 1.0]))
    centers_arr = np.asarray(centers, dtype=np.float64)
    moments_arr = np.asarray(moments, dtype=np.float64)

    airbox_H = np.zeros((mesh.n_nodes, 3), dtype=np.float64)
    airbox_phi = np.zeros((mesh.n_nodes,), dtype=np.float64)
    inv_4pi = 1.0 / (4.0 * math.pi)
    for ni, pt in enumerate(mesh.nodes):
        if pt[2] <= 20.0e-9 + 1.0e-12:
            continue
        R = pt[None, :] - centers_arr
        r2 = np.sum(R * R, axis=-1)
        r = np.sqrt(r2)
        m_dot_R = np.sum(moments_arr * R, axis=-1)
        airbox_phi[ni] = inv_4pi * float(np.sum(m_dot_R / (r2 * r)))
        airbox_H[ni] = inv_4pi * np.sum(
            3.0 * m_dot_R[:, None] * R / ((r2 * r2 * r)[:, None]) - moments_arr / ((r2 * r)[:, None]),
            axis=0,
        )

    scan_xy = np.array(
        [
            [0.0, 0.0],
            [15.0e-9, -10.0e-9],
            [-20.0e-9, 15.0e-9],
        ],
        dtype=np.float64,
    )
    res = compute_mfm_lift_scan(
        {"mesh": mesh, "m": m_nodes, "Ms": Ms0},
        top_surface="auto",
        lift_m=45.0e-9,  # z_scan = 65 nm, cleanly inside airbox [20, 100 nm]
        scan_xy_m=scan_xy,
        airbox_h_demag_Apm=airbox_H,
        airbox_demag_phi_A=airbox_phi,
    )
    assert isinstance(res.airbox_cross_check, MfmAirboxCrossCheck)
    assert res.airbox_cross_check.sampled_count == len(scan_xy)
    assert res.airbox_cross_check.total_scan_points == len(scan_xy)
    assert res.airbox_cross_check.rel_l2_diff < 0.08
    assert res.airbox_cross_check.phi_grad_Hz_Apm is not None
    assert res.airbox_cross_check.phi_rel_l2_diff is not None
    assert res.airbox_cross_check.phi_rel_l2_diff < 0.12
    assert json.loads(json.dumps(res.to_dict()))["airbox_cross_check"]["sampled_count"] == len(scan_xy)

    # Scan point completely outside airbox [20, 100 nm] must fail closed when cross-check is requested
    with pytest.raises(MfmAnalysisError, match="airbox"):
        compute_mfm_lift_scan(
            {"mesh": mesh, "m": m_nodes, "Ms": Ms0},
            top_surface="auto",
            lift_m=150.0e-9,  # z = 170 nm > 100 nm airbox top!
            scan_xy_m=scan_xy,
            airbox_h_demag_Apm=airbox_H,
        )


def test_mfm_nonmonotonic_fig2g_contrast_peak_above_tc_bulk():
    """Reproduce O'Neill et al. (ACS Nano 2023) Fig. 2g non-monotonic MFM contrast peak above Tc_bulk = 61 K."""
    oracle = _import_analytics_oracle()

    nx = 61
    dx = 10.0e-9
    dy = 20.0e-9
    h = 25.0e-9
    x = np.linspace(-300.0e-9, 300.0e-9, nx)
    w = 120.0e-9
    A0 = 50.0e-9
    geom = oracle.normal_offset_shell_kinematics_and_strain(
        x, np.zeros_like(x), amplitude_m=A0, width_m=w, thickness_m=h
    )
    z0 = geom["z0"]
    n_hat = geom["normal"]
    cell_centers = np.stack([x, np.zeros_like(x), z0], axis=-1)
    scan_xy = np.stack([x, np.zeros_like(x)], axis=-1)
    top_surface = z0 + 0.5 * h

    Tc_x = 61.0 + 65.0 * np.exp(-0.5 * (x / 75.0e-9) ** 2)
    Ms0 = 1.8e5
    V_cell = dx * dy * h
    tip = MfmTipSpec(tip_moment_Am2=1.0e-16, tip_monopole_Am=0.0, cantilever_q_over_k=1.0e3)

    contrasts_deg: dict[float, float] = {}
    for T_k in (4.0, 50.0, 68.0, 85.0, 110.0, 124.0, 140.0):
        scaled = oracle.callen_callen_scaling_and_paramagnetic_mask(
            T_k,
            Tc_x,
            np.full_like(Tc_x, Ms0),
            np.ones_like(Tc_x),
            np.ones_like(Tc_x),
            np.ones_like(Tc_x),
        )
        state = {
            "cell_centers_m": cell_centers,
            "m": n_hat,
            "Ms": scaled["Ms"],
            "volumes_m3": np.full(nx, V_cell, dtype=np.float64),
        }
        res = compute_mfm_lift_scan(
            state,
            top_surface=top_surface,
            lift_m=40.0e-9,
            scan_xy_m=scan_xy,
            tip=tip,
            pbc_periods=(None, dy),
            images=(0, 3),
        )
        crest_signal = abs(float(res.phase_deg[nx // 2]))
        flank_signal = abs(float(res.phase_deg[0]))
        contrasts_deg[T_k] = abs(crest_signal - flank_signal)

    peak_above_tc = max(contrasts_deg[68.0], contrasts_deg[85.0], contrasts_deg[110.0])
    assert peak_above_tc > contrasts_deg[4.0]
    assert peak_above_tc > contrasts_deg[50.0]
    assert peak_above_tc > contrasts_deg[124.0] > 0.0
    assert contrasts_deg[140.0] == 0.0
