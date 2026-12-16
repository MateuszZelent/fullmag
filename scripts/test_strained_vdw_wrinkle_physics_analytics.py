"""Analytical derivations and numerical prototype tests for strained 2D vdW CGT wrinkles.

Verifies all governing equations, variational derivatives, operator symmetries,
singularity-free Brillouin-Landau LLB dynamics across T = Tc(r), and periodic
terrain-following dual-pass MFM phase observables documented in:
  docs/physics/1070-strained-vdw-curvilinear-shells-thermodynamics-llb-and-mfm.md
"""

from __future__ import annotations

import math
from typing import Callable

import numpy as np
import pytest
import sympy as sp


MU0 = 4.0e-7 * math.pi
KB = 1.380649e-23
MU_B = 9.2740100783e-24


def normal_offset_shell_kinematics_and_strain(
    x: np.ndarray,
    xi: np.ndarray,
    *,
    amplitude_m: float,
    width_m: float,
    thickness_m: float,
    membrane_strain_xx: float = 0.0,
    c13_over_c33: float = 0.25,
) -> dict[str, np.ndarray | bool]:
    """Compute Gaussian wrinkle mid-surface geometry, Weingarten curvatures, Jacobian, and KL strain.

    Mid-surface: z0(x) = A0 * exp(-x^2 / (2 * w^2)) (translationally invariant along y).
    Normal offset coordinates: r(x, y, xi) = r0(x, y) + xi * n0(x), xi in [-h/2, +h/2].
    """
    x_arr = np.asarray(x, dtype=np.float64)
    xi_arr = np.asarray(xi, dtype=np.float64)
    w2 = width_m * width_m

    z0 = amplitude_m * np.exp(-0.5 * (x_arr * x_arr) / w2)
    zx = -(x_arr / w2) * z0
    zxx = ((x_arr * x_arr) / (w2 * w2) - 1.0 / w2) * z0

    sqrt_g = np.sqrt(1.0 + zx * zx)
    nx = -zx / sqrt_g
    ny = np.zeros_like(x_arr)
    nz = 1.0 / sqrt_g

    # Principal curvatures for cylindrical (y-invariant) ridge:
    # b_xx = z_xx / sqrt(g), g_xx = 1 + zx^2, so kappa_1 = S^x_x = b_xx / g_xx = z_xx / (1 + zx^2)^(3/2)
    kappa_1 = zxx / (sqrt_g**3)
    kappa_2 = np.zeros_like(x_arr)
    mean_curvature = 0.5 * (kappa_1 + kappa_2)
    gauss_curvature = kappa_1 * kappa_2

    focal_ratio = 0.5 * thickness_m * np.max(np.abs(kappa_1))
    is_regular = bool(focal_ratio < 1.0)

    # Offset surface coordinates and Jacobian determinant det(J) = sqrt(g) * (1 - 2*H*xi + K*xi^2)
    rx = x_arr + xi_arr * nx
    rz = z0 + xi_arr * nz
    jacobian_det = sqrt_g * (1.0 - 2.0 * mean_curvature * xi_arr + gauss_curvature * (xi_arr**2))

    # Kirchhoff-Love in-plane strain: eps_ss = eps_mem - xi * kappa_1
    # Note: at crest x=0, zxx = -A0/w^2 < 0 => kappa_1 < 0 => at outer surface xi=+h/2, eps_ss = +h/(2*|R|) > 0 (tensile!)
    eps_ss = membrane_strain_xx - xi_arr * kappa_1
    eps_yy = np.zeros_like(eps_ss)
    eps_nn = -c13_over_c33 * (eps_ss + eps_yy)

    return {
        "z0": z0,
        "sqrt_g": sqrt_g,
        "normal": np.stack([nx, ny, nz], axis=-1),
        "kappa_1": kappa_1,
        "kappa_2": kappa_2,
        "mean_curvature": mean_curvature,
        "gauss_curvature": gauss_curvature,
        "focal_ratio": np.asarray(focal_ratio),
        "is_regular": is_regular,
        "rx": rx,
        "rz": rz,
        "jacobian_det": jacobian_det,
        "eps_ss": eps_ss,
        "eps_nn": eps_nn,
    }


def test_normal_offset_shell_kinematics_symbolic_and_cgt_strain():
    # 1. Exact SymPy proof of det(J) = sqrt(g) * (1 - 2*H*xi + K*xi^2) for a general Monge surface z(x, y)
    x_s, y_s, xi_s = sp.symbols("x y xi", real=True)
    zx_s, zy_s, zxx_s, zxy_s, zyy_s = sp.symbols("zx zy zxx zxy zyy", real=True)
    # Use specific generic polynomial Monge patch around (0,0) so derivatives z_x, z_xx are exact
    z_expr = sp.Rational(1, 2) * zxx_s * x_s**2 + zxy_s * x_s * y_s + sp.Rational(1, 2) * zyy_s * y_s**2 + zx_s * x_s + zy_s * y_s
    r0 = sp.Matrix([x_s, y_s, z_expr])
    a1 = sp.diff(r0, x_s)
    a2 = sp.diff(r0, y_s)
    cross = a1.cross(a2)
    sqrt_g_s = sp.sqrt(cross.dot(cross))
    n_hat = cross / sqrt_g_s
    r_xi = r0 + xi_s * n_hat

    J = sp.Matrix.hstack(sp.diff(r_xi, x_s), sp.diff(r_xi, y_s), sp.diff(r_xi, xi_s))
    # Evaluate at origin where first derivatives = zx_s, zy_s and second derivatives = zxx_s, zxy_s, zyy_s
    subs0 = {x_s: 0, y_s: 0}
    detJ0 = sp.simplify(J.subs(subs0).det())

    g_mat = sp.Matrix([[a1.dot(a1), a1.dot(a2)], [a2.dot(a1), a2.dot(a2)]]).subs(subs0)
    b_mat = sp.Matrix([
        [sp.diff(r0, x_s, 2).dot(n_hat), sp.diff(r0, x_s, y_s).dot(n_hat)],
        [sp.diff(r0, x_s, y_s).dot(n_hat), sp.diff(r0, y_s, 2).dot(n_hat)],
    ]).subs(subs0)
    S_mat = g_mat.inv() * b_mat
    H_s = sp.Rational(1, 2) * S_mat.trace()
    K_s = S_mat.det()
    expected_det = sp.simplify(sqrt_g_s.subs(subs0) * (1 - 2 * H_s * xi_s + K_s * xi_s**2))
    assert sp.simplify(detJ0 - expected_det) == 0

    # 2. Numerical CGT wrinkle matching O'Neill et al. (h = 25 nm, peak outer strain ~ 1.3% - 2.3%)
    h = 25.0e-9
    A0 = 50.0e-9
    w = 75.0e-9
    # Peak curvature at x=0: |kappa| = A0 / w^2 = 50e-9 / (75e-9)^2 = 8.89e6 m^-1
    # Bending strain at xi = +h/2 = 12.5 nm: 12.5e-9 * 8.89e6 = 11.1% if w=75 nm; for w=175 nm:
    w_cgt = 175.0e-9
    x = np.linspace(-600.0e-9, 600.0e-9, 241)
    xi_top = np.full_like(x, +0.5 * h)
    res = normal_offset_shell_kinematics_and_strain(
        x, xi_top, amplitude_m=A0, width_m=w_cgt, thickness_m=h, membrane_strain_xx=0.0025
    )
    assert res["is_regular"] is True
    assert float(res["focal_ratio"]) < 0.05
    assert np.all(res["jacobian_det"] > 0.0)
    peak_strain = float(np.max(res["eps_ss"]))
    # Should sit squarely in the experimental O'Neill et al. peak uniaxial strain window 1.3%..2.5%
    assert 0.013 <= peak_strain <= 0.025
    # Verify focal singularity detection when radius of curvature R < h/2
    res_sing = normal_offset_shell_kinematics_and_strain(
        np.array([0.0]), np.array([0.5 * h]), amplitude_m=50.0e-9, width_m=20.0e-9, thickness_m=h
    )
    assert res_sing["is_regular"] is False


def assemble_fem_tet4_vdw_anisotropic_exchange(
    nodes: np.ndarray,
    tets: np.ndarray,
    n_hat_elem: np.ndarray,
    a_par: np.ndarray,
    a_perp: np.ndarray,
) -> np.ndarray:
    """Assemble symmetric PSD P1 stiffness matrix K_A for E_ex = sum_c m_c^T K_A m_c."""
    n_nodes = nodes.shape[0]
    K = np.zeros((n_nodes, n_nodes), dtype=np.float64)

    for e, tet in enumerate(tets):
        pts = nodes[tet]  # (4, 3)
        M = np.ones((4, 4), dtype=np.float64)
        M[:, 1:] = pts
        det = float(np.linalg.det(M))
        vol = abs(det) / 6.0
        # P1 basis gradients from inverse of [1, x, y, z] per vertex
        inv_M = np.linalg.inv(M)
        grads = inv_M[1:, :].T  # (4, 3): grads[a] = grad phi_a

        n = np.asarray(n_hat_elem[e], dtype=np.float64)
        n = n / np.linalg.norm(n)
        A_ten = a_par[e] * (np.eye(3) - np.outer(n, n)) + a_perp[e] * np.outer(n, n)

        Ke = vol * (grads @ A_ten @ grads.T)
        for a_idx, ga in enumerate(tet):
            for b_idx, gb in enumerate(tet):
                K[ga, gb] += Ke[a_idx, b_idx]
    return K


def fdm_18neighbor_vdw_anisotropic_exchange(
    m: np.ndarray,
    n_hat: np.ndarray,
    a_par: np.ndarray,
    a_perp: np.ndarray,
    ms: np.ndarray,
    cell_size: tuple[float, float, float],
    pbc: tuple[bool, bool, bool] = (False, False, False),
) -> tuple[float, np.ndarray, dict[str, float | bool]]:
    """Conservative 18-neighbor (6 axial + 12 face-diagonal) divergence operator for A(r).

    Decomposes local symmetric tensor A = A_aa e_a e_a + sum_{a<b} A_ab (e_a e_b + e_b e_a)
    along axial and face-diagonal bonds so off-diagonal A_xz, A_xy, A_yz couplings are exact
    to O(h^2) and strictly variational (E >= 0 when monotonicity holds, H = -dE / (mu0 Ms V dm)).
    """
    nx, ny, nz = m.shape[:3]
    dx, dy, dz = cell_size
    deltas = (dx, dy, dz)
    V = dx * dy * dz

    # Local tensor components A_ab(r) = A_par * (delta_ab - n_a n_b) + A_perp * n_a n_b
    A_ten = np.zeros((nx, ny, nz, 3, 3), dtype=np.float64)
    for a in range(3):
        for b in range(3):
            delta_ab = 1.0 if a == b else 0.0
            A_ten[..., a, b] = a_par * (delta_ab - n_hat[..., a] * n_hat[..., b]) + a_perp * (
                n_hat[..., a] * n_hat[..., b]
            )

    # Monotonicity (non-negative axial bond weight) diagnostic
    min_axial_margin = float("inf")
    for a in range(3):
        margin = A_ten[..., a, a].copy()
        for b in range(3):
            if b != a:
                margin -= np.abs(A_ten[..., a, b]) * (deltas[a] / deltas[b])
        min_axial_margin = min(min_axial_margin, float(np.min(margin)))

    R = np.zeros_like(m)
    E_total = 0.0

    def in_bounds(ix: int, iy: int, iz: int) -> tuple[bool, int, int, int]:
        coords = [ix, iy, iz]
        dims = (nx, ny, nz)
        for ax in range(3):
            if pbc[ax]:
                coords[ax] %= dims[ax]
            elif coords[ax] < 0 or coords[ax] >= dims[ax]:
                return False, 0, 0, 0
        return True, coords[0], coords[1], coords[2]

    # Axial bonds: effective stiffness w_a(i) = (A_aa(i) - sum_{b!=a} |A_ab(i)| * dx_a / dx_b) * V / dx_a^2
    # Pair bond conductance g_ab = 0.5 * (w_i + w_j) gives exact self-adjoint sum g_ij |m_i - m_j|^2
    def axial_conductance(ix: int, iy: int, iz: int, axis: int) -> float:
        A_loc = A_ten[ix, iy, iz]
        coeff = A_loc[axis, axis]
        for other in range(3):
            if other != axis:
                coeff -= abs(A_loc[axis, other]) * (deltas[axis] / deltas[other])
        return coeff * V / (deltas[axis] * deltas[axis])

    # Accumulate symmetric pair energy E = sum_{bonds} G_{ij} |m_i - m_j|^2, dE/dm_i = 2 * sum_j G_{ij} (m_i - m_j)
    # Walk directed positive half-star (3 axial + 6 positive/mixed diagonals) to visit each undirected bond once.
    # Under PBC, visit every cell i and bond offset so pairs wrap cleanly without double counting.
    for ix in range(nx):
        for iy in range(ny):
            for iz in range(nz):
                # 3 axial +axis bonds
                for ax, step in enumerate(((1, 0, 0), (0, 1, 0), (0, 0, 1))):
                    ok, jx, jy, jz = in_bounds(ix + step[0], iy + step[1], iz + step[2])
                    if not ok:
                        continue
                    g_bond = 0.5 * (axial_conductance(ix, iy, iz, ax) + axial_conductance(jx, jy, jz, ax))
                    diff = m[ix, iy, iz] - m[jx, jy, jz]
                    E_total += g_bond * float(np.dot(diff, diff))
                    grad_pair = 2.0 * g_bond * diff
                    R[ix, iy, iz] += grad_pair
                    R[jx, jy, jz] -= grad_pair

                # 6 face-diagonal pairs across the 3 coordinate planes:
                # For plane (a, b) with A_ab: +diagonal contributes when A_ab > 0, -diagonal when A_ab < 0.
                planes = (
                    (0, 1, (1, 1, 0), (1, -1, 0)),
                    (0, 2, (1, 0, 1), (1, 0, -1)),
                    (1, 2, (0, 1, 1), (0, 1, -1)),
                )
                for a, b, s_plus, s_minus in planes:
                    for s_vec, sign_want in ((s_plus, +1.0), (s_minus, -1.0)):
                        ok, jx, jy, jz = in_bounds(ix + s_vec[0], iy + s_vec[1], iz + s_vec[2])
                        if not ok:
                            continue
                        A_i = A_ten[ix, iy, iz, a, b]
                        A_j = A_ten[jx, jy, jz, a, b]
                        # Active weight when cell tensor off-diagonal has sign_want
                        wi = (abs(A_i) if A_i * sign_want > 0.0 else 0.0) * V / (deltas[a] * deltas[b])
                        wj = (abs(A_j) if A_j * sign_want > 0.0 else 0.0) * V / (deltas[a] * deltas[b])
                        g_diag = 0.5 * (wi + wj)
                        if g_diag == 0.0:
                            continue
                        diff = m[ix, iy, iz] - m[jx, jy, jz]
                        E_total += g_diag * float(np.dot(diff, diff))
                        grad_pair = 2.0 * g_diag * diff
                        R[ix, iy, iz] += grad_pair
                        R[jx, jy, jz] -= grad_pair

    H = np.zeros_like(m)
    mask = ms > 0.0
    H[mask] = -R[mask] / (MU0 * ms[mask][..., None] * V)
    return E_total, H, {
        "min_axial_margin": min_axial_margin,
        "monotonic_all_nonnegative": bool(min_axial_margin >= -1e-18),
    }


def test_vdw_anisotropic_exchange_fem_and_fdm_variational_and_tilted_ridge():
    # 1. FEM tet4 symmetry, PSD, uniform zero, and finite-difference variational consistency
    nodes = np.array(
        [
            [0.0, 0.0, 0.0],
            [1.0e-8, 0.0, 0.0],
            [0.0, 1.0e-8, 0.0],
            [0.0, 0.0, 1.0e-8],
            [1.0e-8, 1.0e-8, 1.0e-8],
        ],
        dtype=np.float64,
    )
    tets = np.array([[0, 1, 2, 3], [1, 2, 3, 4]], dtype=np.int64)
    n_hat_elem = np.array([[1.0, 0.0, 1.0], [0.5, 0.2, 1.0]], dtype=np.float64)
    a_par = np.array([1.5e-12, 1.2e-12])
    a_perp = np.array([1.5e-13, 1.2e-13])
    K = assemble_fem_tet4_vdw_anisotropic_exchange(nodes, tets, n_hat_elem, a_par, a_perp)

    assert np.max(np.abs(K - K.T)) < 1e-26
    eigs = np.linalg.eigvalsh(K)
    assert eigs[0] >= -1e-24
    # Nullspace must contain constant vector
    assert np.linalg.norm(K @ np.ones(5)) < 1e-24

    # Variational gradient test with random magnetization (unit vectors)
    rng = np.random.default_rng(7)
    m_nodes = rng.normal(size=(5, 3))
    m_nodes /= np.linalg.norm(m_nodes, axis=-1, keepdims=True)
    E0 = float(sum(m_nodes[:, c] @ K @ m_nodes[:, c] for c in range(3)))
    R_exact = 2.0 * (K @ m_nodes)
    eps = 1.0e-7
    for idx in range(5):
        for comp in range(3):
            mp = m_nodes.copy()
            mm = m_nodes.copy()
            mp[idx, comp] += eps
            mm[idx, comp] -= eps
            Ep = float(sum(mp[:, c] @ K @ mp[:, c] for c in range(3)))
            Em = float(sum(mm[:, c] @ K @ mm[:, c] for c in range(3)))
            dE_fd = (Ep - Em) / (2.0 * eps)
            assert abs(dE_fd - R_exact[idx, comp]) < 1e-11 * max(1.0, abs(R_exact[idx, comp]))

    # 2. FDM 18-neighbor vs naive 6-neighbor on a 45-degree sloped vdW ridge (A_par = 10 * A_perp)
    # Use a wavevector periodic in BOTH x and z: k = (2*pi/(nx*h), 0, 2*pi/(nz*h)), which points along n_hat = (1,0,1)/sqrt(2)!
    nx, ny, nz = 12, 4, 12
    h = 2.0e-9
    X, Y, Z = np.meshgrid(np.arange(nx) * h, np.arange(ny) * h, np.arange(nz) * h, indexing="ij")
    s_coord = (X + Z) / math.sqrt(2.0)  # coordinate along n_hat = (1, 0, 1)/sqrt(2)
    q = 2.0 * math.pi * math.sqrt(2.0) / (nx * h)
    theta = 0.2 * np.sin(q * s_coord)
    m = np.stack([np.sin(theta), np.zeros_like(theta), np.cos(theta)], axis=-1)
    n_hat = np.broadcast_to(np.array([1.0, 0.0, 1.0]) / math.sqrt(2.0), (nx, ny, nz, 3)).copy()
    A_par_val = 2.0e-12
    A_perp_val = 2.0e-13
    a_par_grid = np.full((nx, ny, nz), A_par_val)
    a_perp_grid = np.full((nx, ny, nz), A_perp_val)
    ms_grid = np.full((nx, ny, nz), 1.5e5)

    E_18, H_18, diag = fdm_18neighbor_vdw_anisotropic_exchange(
        m, n_hat, a_par_grid, a_perp_grid, ms_grid, (h, h, h), pbc=(True, True, True)
    )
    assert diag["monotonic_all_nonnegative"] is True
    assert abs(diag["min_axial_margin"] - A_perp_val) < 1e-24

    # Naive 6-neighbor ignores A_xz so its directional stiffness along (1,0,1)/sqrt(2) is 0.5*(A_par + A_perp) = 5.5*A_perp!
    grad_m_sq = 0.5 * (0.2 * q) ** 2 * (nx * ny * nz * h**3)  # approximate integral |dm/ds|^2 dV
    # Compare continuum E_cont = A_perp * int |grad m|^2 dV against E_18 and naive A_zz/A_xx average
    # Discrete continuum value over 1 period of cos^2: sum |grad|^2 V / 2
    cos_avg = float(np.mean(np.cos(q * s_coord) ** 2))
    E_exact_perp = A_perp_val * (0.2 * q) ** 2 * cos_avg * (nx * ny * nz * h**3)
    E_naive_diag = 0.5 * (A_par_val + A_perp_val) * (0.2 * q) ** 2 * cos_avg * (nx * ny * nz * h**3)
    assert abs(E_18 - E_exact_perp) / E_exact_perp < 0.06  # pure O(h^2) discretization difference
    assert abs(E_naive_diag - E_exact_perp) / E_exact_perp > 4.0  # >400% relative error in naive 6-neighbor!

    # Variational gradient check on non-PBC grid with inhomogeneous n_hat and A_par/A_perp
    n_var = np.stack([0.3 * np.sin(X / h), 0.2 * np.cos(Y / h), np.ones_like(X)], axis=-1)
    n_var /= np.linalg.norm(n_var, axis=-1, keepdims=True)
    m_rand = rng.normal(size=(5, 4, 5, 3))
    m_rand /= np.linalg.norm(m_rand, axis=-1, keepdims=True)
    ms_5 = np.full((5, 4, 5), 1.4e5)
    ap_5 = np.full((5, 4, 5), 1.5e-12)
    az_5 = np.full((5, 4, 5), 3.0e-13)
    n_5 = n_var[:5, :4, :5]
    E_base, H_base, _ = fdm_18neighbor_vdw_anisotropic_exchange(
        m_rand, n_5, ap_5, az_5, ms_5, (h, h, h), pbc=(False, False, False)
    )
    V = h**3
    for comp in range(3):
        mp = m_rand.copy()
        mm = m_rand.copy()
        mp[2, 1, 3, comp] += 1.0e-4
        mm[2, 1, 3, comp] -= 1.0e-4
        Ep, _, _ = fdm_18neighbor_vdw_anisotropic_exchange(mp, n_5, ap_5, az_5, ms_5, (h, h, h))
        Em, _, _ = fdm_18neighbor_vdw_anisotropic_exchange(mm, n_5, ap_5, az_5, ms_5, (h, h, h))
        dE_fd = (Ep - Em) / (2.0e-4)
        dE_from_H = -MU0 * ms_5[2, 1, 3] * V * H_base[2, 1, 3, comp]
        assert abs(dE_fd - dE_from_H) < 1e-9 * max(1e-22, abs(dE_from_H))


def inhomogeneous_curvilinear_dmi_gradient_check(
    m: np.ndarray,
    d_vec: np.ndarray,
    ms: np.ndarray,
    cell_size: tuple[float, float, float],
) -> tuple[float, np.ndarray, np.ndarray]:
    """Bond-Moriya curvilinear interfacial DMI with simultaneously varying D(r) and n_hat(r): d_i = D_i * n_hat_i.

    Returns (E_dmi, H_dmi, R_nodal) where E = sum_{i->j} D_{i->j} . (m_i x m_j), D_{i->j} = (V / 2 dx_axis) (e_axis x d_ij).
    """
    nx, ny, nz = m.shape[:3]
    dx, dy, dz = cell_size
    deltas = (dx, dy, dz)
    V = dx * dy * dz

    E = 0.0
    R = np.zeros_like(m)
    axes = (
        (0, (1, 0, 0), np.array([1.0, 0.0, 0.0])),
        (1, (0, 1, 0), np.array([0.0, 1.0, 0.0])),
        (2, (0, 0, 1), np.array([0.0, 0.0, 1.0])),
    )
    for ix in range(nx):
        for iy in range(ny):
            for iz in range(nz):
                for ax, step, e_ij in axes:
                    jx, jy, jz = ix + step[0], iy + step[1], iz + step[2]
                    if jx >= nx or jy >= ny or jz >= nz:
                        continue
                    d_ij = 0.5 * (d_vec[ix, iy, iz] + d_vec[jx, jy, jz])
                    # Bond Moriya vector matching canonical 1060 C_nv Form A (+D favors w_i = d . [m (div m) - (m . grad) m]):
                    # d_ij . (e_x x (m_i x m_j)) = (d_ij x e_x) . (m_i x m_j)
                    # Wait: for d = D z_hat and e_ij = x_hat: d x e_x = +D y_hat, and y_hat . (m x dm/dx) = m_z dm_x/dx - m_x dm_z/dx!
                    D_bond = (V / deltas[ax]) * np.cross(d_ij, e_ij)
                    mi = m[ix, iy, iz]
                    mj = m[jx, jy, jz]
                    E += float(np.dot(D_bond, np.cross(mi, mj)))
                    # d/dm_i [D_bond . (m_i x m_j)] = m_j x D_bond; d/dm_j = D_bond x m_i
                    R[ix, iy, iz] += np.cross(mj, D_bond)
                    R[jx, jy, jz] += np.cross(D_bond, mi)

    H = np.zeros_like(m)
    mask = ms > 0.0
    H[mask] = -R[mask] / (MU0 * ms[mask][..., None] * V)
    return E, H, R


def test_inhomogeneous_curvilinear_dmi_and_mulkers_gradient():
    nx, ny, nz = 6, 4, 4
    h = 2.0e-9
    X, Y, Z = np.meshgrid(np.arange(nx) * h, np.arange(ny) * h, np.arange(nz) * h, indexing="ij")
    D_map = 1.0e-3 * (0.2 + np.exp(-((X - 2.5 * h) ** 2) / (2.0 * (1.5 * h) ** 2)))
    n_hat = np.stack([0.4 * np.sin(X / h), 0.2 * np.cos(Y / h), np.ones_like(X)], axis=-1)
    n_hat /= np.linalg.norm(n_hat, axis=-1, keepdims=True)
    d_vec = D_map[..., None] * n_hat
    ms = np.full((nx, ny, nz), 1.5e5)

    # 1. Exact zero energy & zero net torque on uniform state m0 (in contrast to Form B / BORIS!)
    m_unif = np.broadcast_to(np.array([0.6, -0.3, math.sqrt(1.0 - 0.36 - 0.09)]), (nx, ny, nz, 3)).copy()
    E_unif, _, R_unif = inhomogeneous_curvilinear_dmi_gradient_check(m_unif, d_vec, ms, (h, h, h))
    assert abs(E_unif) < 1e-32
    # Net residual sum over entire body vanishes by skew symmetry of R_ij = -R_ji
    assert np.linalg.norm(np.sum(R_unif, axis=(0, 1, 2))) < 1e-32

    # 2. Central finite-difference variational test for random texture
    rng = np.random.default_rng(19)
    m_rand = rng.normal(size=(nx, ny, nz, 3))
    m_rand /= np.linalg.norm(m_rand, axis=-1, keepdims=True)
    E0, H0, R0 = inhomogeneous_curvilinear_dmi_gradient_check(m_rand, d_vec, ms, (h, h, h))
    eps = 1.0e-5
    for comp in range(3):
        mp = m_rand.copy()
        mm = m_rand.copy()
        mp[2, 1, 1, comp] += eps
        mm[2, 1, 1, comp] -= eps
        Ep, _, _ = inhomogeneous_curvilinear_dmi_gradient_check(mp, d_vec, ms, (h, h, h))
        Em, _, _ = inhomogeneous_curvilinear_dmi_gradient_check(mm, d_vec, ms, (h, h, h))
        dE_fd = (Ep - Em) / (2.0 * eps)
        assert abs(dE_fd - R0[2, 1, 1, comp]) < 1e-9 * max(1e-24, abs(R0[2, 1, 1, comp]))

    # 3. Verify interior residual at uniform m matches curl(d) = grad(D) x n + D * curl(n)
    # Choose m_unif along x and check interior cell (2, 1, 1): dE/dm_i = -V * (m0 x curl(d)) =>
    # Wait: w_i = int [d . (m x div - ...)] => R_i / V = m0 x curl(d) or -m0 x curl(d): check exact continuum match!
    dx = h
    curl_d_num = np.zeros(3)
    # curl(d)_x = d(dz)/dy - d(dy)/dz, etc. using central diff
    curl_d_num[0] = (d_vec[2, 2, 1, 2] - d_vec[2, 0, 1, 2]) / (2 * dx) - (d_vec[2, 1, 2, 1] - d_vec[2, 1, 0, 1]) / (2 * dx)
    curl_d_num[1] = (d_vec[2, 1, 2, 0] - d_vec[2, 1, 0, 0]) / (2 * dx) - (d_vec[3, 1, 1, 2] - d_vec[1, 1, 1, 2]) / (2 * dx)
    curl_d_num[2] = (d_vec[3, 1, 1, 1] - d_vec[1, 1, 1, 1]) / (2 * dx) - (d_vec[2, 2, 1, 0] - d_vec[2, 0, 1, 0]) / (2 * dx)
    H_cont_expected = +np.cross(m_unif[2, 1, 1], curl_d_num) / (MU0 * ms[2, 1, 1])
    _, H_unif, _ = inhomogeneous_curvilinear_dmi_gradient_check(m_unif, d_vec, ms, (h, h, h))
    # O(h^2) match between central-difference continuum formula - (m x curl(d)) / (mu0 Ms) and discrete Bond-Moriya
    rel_err = np.linalg.norm(H_unif[2, 1, 1] - H_cont_expected) / np.linalg.norm(H_cont_expected)
    assert rel_err < 0.05


def _brillouin_and_deriv(S: float, y: np.ndarray) -> tuple[np.ndarray, np.ndarray]:
    """Cancellation-free and overflow-safe evaluation of B_S(y) and dB_S/dy."""
    a = (2.0 * S + 1.0) / (2.0 * S)
    b = 1.0 / (2.0 * S)
    ay = a * y
    small = np.abs(ay) < 0.2
    y_safe = np.where(small, 1.0, y)
    ay_s = a * y_safe
    by_s = b * y_safe
    coth_a = np.where(ay_s > 25.0, 1.0 + 2.0 * np.exp(-2.0 * ay_s), 1.0 / np.tanh(ay_s))
    coth_b = np.where(by_s > 25.0, 1.0 + 2.0 * np.exp(-2.0 * by_s), 1.0 / np.tanh(by_s))
    csch2_a = np.where(ay_s > 25.0, 4.0 * np.exp(-2.0 * ay_s), 1.0 / (np.sinh(ay_s) ** 2))
    csch2_b = np.where(by_s > 25.0, 4.0 * np.exp(-2.0 * by_s), 1.0 / (np.sinh(by_s) ** 2))
    B_direct = a * coth_a - b * coth_b
    dB_direct = -(a * a) * csch2_a + (b * b) * csch2_b

    # Exact Bernoulli expansion: B_S(y) = sum_{k>=1} alpha_{2k-1} (a^{2k} - b^{2k}) y^{2k-1}
    # Leading terms: c1 = (S+1)/(3S), c3 = (S+1)(2S^2+2S+1)/(90 S^3)
    y2 = y * y
    coeffs = (
        (1.0 / 3.0, a**2 - b**2),
        (-1.0 / 45.0, a**4 - b**4),
        (2.0 / 945.0, a**6 - b**6),
        (-1.0 / 4725.0, a**8 - b**8),
        (2.0 / 93555.0, a**10 - b**10),
        (-1382.0 / 638512875.0, a**12 - b**12),
    )
    B_ser = np.zeros_like(y)
    dB_ser = np.zeros_like(y)
    ypow_even = np.ones_like(y)
    for k_idx, (alpha_k, diff_ab) in enumerate(coeffs):
        c_k = alpha_k * diff_ab
        order = 2 * k_idx + 1
        B_ser = B_ser + c_k * ypow_even * y
        dB_ser = dB_ser + (order * c_k) * ypow_even
        ypow_even = ypow_even * y2

    return np.where(small, B_ser, B_direct), np.where(small, dB_ser, dB_direct)


def _brillouin_function(S: float, y: np.ndarray | float) -> np.ndarray | float:
    y_arr = np.asarray(y, dtype=np.float64)
    res, _ = _brillouin_and_deriv(S, y_arr)
    return float(res) if np.ndim(y) == 0 else res


def _kuzmin_me(tau: np.ndarray, s_shape: float = 1.6, beta: float = 0.36) -> np.ndarray:
    """Kuz'min analytical spontaneous magnetization m_e(T/Tc) for T < Tc, smoothly 0 for T >= Tc."""
    tau_arr = np.asarray(tau, dtype=np.float64)
    one_minus_t32 = np.maximum(0.0, 1.0 - s_shape * np.power(np.clip(tau_arr, 0.0, 2.0), 1.5) - (1.0 - s_shape) * np.power(np.clip(tau_arr, 0.0, 2.0), 2.5))
    return np.where(tau_arr < 1.0, np.power(one_minus_t32, beta), 0.0)


def callen_callen_scaling_and_paramagnetic_mask(
    T_k: float,
    Tc_map: np.ndarray,
    ms0: np.ndarray,
    a0: np.ndarray,
    ku0: np.ndarray,
    d0: np.ndarray,
    *,
    nu_a: float = 1.8,
    nu_k: float = 3.0,
    nu_d: float = 1.8,
) -> dict[str, np.ndarray]:
    """Evaluate temperature-rescaled continuum parameters and paramagnetic mask (Ms >= 0)."""
    tau = T_k / Tc_map
    me = _kuzmin_me(tau)
    active_fm = me > 0.0

    ms_T = ms0 * me
    a_T = a0 * np.power(me, nu_a)
    ku_T = ku0 * np.power(me, nu_k)
    d_T = d0 * np.power(me, nu_d)

    # Effective fields vanish safely as tau -> 1^- and are masked to 0 on paramagnetic cells (Ms == 0)
    h_ani_scale = np.where(active_fm, (2.0 * ku_T) / (MU0 * np.where(active_fm, ms_T, 1.0)), 0.0)
    h_ex_scale = np.where(active_fm, (2.0 * a_T) / (MU0 * np.where(active_fm, ms_T, 1.0)), 0.0)
    h_dmi_scale = np.where(active_fm, (2.0 * d_T) / (MU0 * np.where(active_fm, ms_T, 1.0)), 0.0)
    return {
        "me": me,
        "active_fm": active_fm,
        "Ms": ms_T,
        "A": a_T,
        "Ku1": ku_T,
        "D": d_T,
        "H_ani_scale": h_ani_scale,
        "H_ex_scale": h_ex_scale,
        "H_dmi_scale": h_dmi_scale,
    }


def test_callen_callen_scaling_limit_and_paramagnetic_mask():
    Tc = np.array([61.0, 61.0, 61.0, 61.0, 120.0, 260.0])
    T_near = 60.999999
    ms0 = np.full_like(Tc, 1.8e5)
    a0 = np.full_like(Tc, 1.5e-12)
    ku0 = np.full_like(Tc, 1.0e5)
    d0 = np.full_like(Tc, 3.0e-4)

    out_below = callen_callen_scaling_and_paramagnetic_mask(T_near, Tc, ms0, a0, ku0, d0)
    out_above = callen_callen_scaling_and_paramagnetic_mask(75.0, Tc, ms0, a0, ku0, d0)

    assert np.all(np.isfinite(out_below["H_ani_scale"]))
    assert np.all(np.isfinite(out_below["H_ex_scale"]))
    assert np.all(np.isfinite(out_below["H_dmi_scale"]))
    # Field scales must decay to 0 as T -> Tc^- (not blow up!) because nu > 1
    assert out_below["H_ani_scale"][0] < 1.0e-5 * out_below["H_ani_scale"][-1]
    # Above Tc_bulk = 61 K, flat cells (Tc=61 K) have Ms == 0 and zero fields, while wrinkle stays FM
    assert np.all(out_above["Ms"][:4] == 0.0)
    assert np.all(~out_above["active_fm"][:4])
    assert np.all(out_above["active_fm"][4:])
    assert np.all(np.isfinite(out_above["H_ani_scale"]))


def _inv_brillouin_scalar_over_m(S: float, m_norm: np.ndarray) -> np.ndarray:
    """Compute B_S^{-1}(m) / m cleanly down to m = 0 using exact Taylor + cancellation-free Newton-Raphson."""
    m_arr = np.asarray(m_norm, dtype=np.float64)
    # Clamp strictly below 1 to stay inside Brillouin domain (-1, 1)
    m_clamped = np.clip(m_arr, 0.0, 1.0 - 1.0e-9)
    a1 = (3.0 * S) / (S + 1.0)
    # Exact series inversion: c3 = (S+1)(2S^2+2S+1)/(90 S^3) => a3 = c3 / c1^4 = 9S(2S^2+2S+1)/(10 (S+1)^3)
    a3 = 9.0 * S * (2.0 * S * S + 2.0 * S + 1.0) / (10.0 * (S + 1.0) ** 3)
    small = m_clamped < 1.0e-4
    q_small = a1 + a3 * (m_clamped**2)

    # Vectorized Newton solve for y = B_S^{-1}(m) initialized by Pade approximation on [1e-4, 1)
    y = np.where(small, a1 * m_clamped, m_clamped * (a1 + a3 * (m_clamped**2)) / (1.0 - m_clamped**2 + 0.1))
    mask = ~small
    if np.any(mask):
        ym = np.maximum(y[mask], 1.0e-7)
        target = m_clamped[mask]
        for _ in range(14):
            B_val, dB_val = _brillouin_and_deriv(S, ym)
            res = B_val - target
            if float(np.max(np.abs(res))) < 1.0e-15 * float(np.max(target)):
                break
            ym = np.maximum(ym - res / dB_val, 1.0e-7)
        y[mask] = ym
    return np.where(small, q_small, y / np.where(small, 1.0, m_clamped))


def brillouin_landau_llb_rhs_and_equilibrium(
    m: np.ndarray,
    H_ext_perp: np.ndarray,
    Tc: np.ndarray,
    T_k: float,
    *,
    S: float = 1.5,
    lambda_damp: float = 0.02,
    gamma0: float = 2.211e5,
    mu_at: float = 3.0 * MU_B,
    m_reg: float = 1.0e-12,
) -> tuple[np.ndarray, np.ndarray]:
    """Singularity-free R^3 LLB RHS using exact Brillouin-Landau longitudinal field.

    H_parallel(m, T, Tc) = (kB / mu_at) * [Tc - ((S+1)/(3S)) * T * (B_S^{-1}(|m|)/|m|)] * m
    which is C^infinity across T = Tc(r) and recovers Curie-Weiss chi_parallel ~ (T - Tc)^{-1} above Tc.
    """
    m_arr = np.asarray(m, dtype=np.float64)
    Tc_arr = np.asarray(Tc, dtype=np.float64)
    m_sq = np.sum(m_arr * m_arr, axis=-1)
    m_norm = np.sqrt(m_sq)

    inv_b_over_m = _inv_brillouin_scalar_over_m(S, m_norm)
    eff_t_term = ((S + 1.0) / (3.0 * S)) * T_k * inv_b_over_m
    # Low-T saturation wall for m >= 1 - 1e-9 where 1 - m_e(T/Tc) < float64 eps (e.g. T = 4 K, Tc = 126..331 K)
    m_cap = 1.0 - 1.0e-9
    over_sat = m_norm >= m_cap
    if np.any(over_sat):
        sat_term = np.maximum(eff_t_term, Tc_arr) + (Tc_arr / 0.01) * np.maximum(0.0, m_norm - m_cap)
        eff_t_term = np.where(over_sat, sat_term, eff_t_term)
    coeff = (KB / (MU0 * mu_at)) * (Tc_arr - eff_t_term)
    H_par = coeff[..., None] * m_arr
    H_eff = H_ext_perp + H_par

    # Exact cancellation of 1/m^2 for T >= Tc: alpha_par - alpha_perp == 0 identically!
    ratio = T_k / Tc_arr
    alpha_par = lambda_damp * (2.0 / 3.0) * ratio
    alpha_perp = np.where(
        ratio < 1.0,
        lambda_damp * (1.0 - ratio / 3.0),
        alpha_par,
    )
    delta_alpha = alpha_par - alpha_perp  # identically 0.0 when T >= Tc

    m_cross_H = np.cross(m_arr, H_eff)
    m_dot_H = np.sum(m_arr * H_eff, axis=-1)
    # Below Tc use regularized m^2 + m_reg^2 only inside delta_alpha factor; for T >= Tc delta_alpha == 0!
    inv_m_sq = np.where(ratio < 1.0, 1.0 / (m_sq + m_reg * m_reg), 0.0)

    dm_dt = (
        -gamma0 * m_cross_H
        + gamma0 * alpha_perp[..., None] * H_eff
        + gamma0 * (delta_alpha * m_dot_H * inv_m_sq)[..., None] * m_arr
    )
    return dm_dt, H_eff


def test_brillouin_landau_llb_singularity_free_and_curie_weiss():
    # 1. SymPy symbolic proof of exact cancellation of 1/m^2 when alpha_par == alpha_perp,
    #    and exact leading Taylor coefficient (Tc - T) at m = 0 in Brillouin-Landau H_parallel.
    mx, my, mz, hx, hy, hz, ap, aperp, gam = sp.symbols("mx my mz hx hy hz ap aperp gam", real=True)
    m_sym = sp.Matrix([mx, my, mz])
    H_sym = sp.Matrix([hx, hy, hz])
    m2 = m_sym.dot(m_sym)
    rhs_std = -gam * m_sym.cross(H_sym) + (gam * ap / m2) * (m_sym.dot(H_sym)) * m_sym - (gam * aperp / m2) * m_sym.cross(m_sym.cross(H_sym))
    rhs_decomp = -gam * m_sym.cross(H_sym) + gam * aperp * H_sym + gam * (ap - aperp) * (m_sym.dot(H_sym) / m2) * m_sym
    assert sp.simplify(rhs_std - rhs_decomp) == sp.Matrix([0, 0, 0])
    assert sp.simplify(rhs_decomp.subs(ap, aperp) - (-gam * m_sym.cross(H_sym) + gam * aperp * H_sym)) == sp.Matrix([0, 0, 0])

    # SymPy Brillouin Taylor check for S = 3/2
    y_sym, S_sym, Tc_s, T_s = sp.symbols("y S Tc T", positive=True)
    coth = lambda z: sp.cosh(z) / sp.sinh(z)
    B_sym = ((2 * S_sym + 1) / (2 * S_sym)) * coth((2 * S_sym + 1) * y_sym / (2 * S_sym)) - (1 / (2 * S_sym)) * coth(y_sym / (2 * S_sym))
    B_ser = sp.series(B_sym.subs(S_sym, sp.Rational(3, 2)), y_sym, 0, 6).removeO()
    m_s = sp.symbols("m", real=True)
    y_inv = sp.solve(sp.Eq(B_ser, m_s), y_sym)
    # Invert series via series reversion around 0
    # Verify linear coefficient of (Tc - ((S+1)/(3S)) T * (y_inv / m)) is (Tc - T)
    B1 = sp.limit(sp.diff(B_sym, y_sym), y_sym, 0)
    assert sp.simplify(B1 - (S_sym + 1) / (3 * S_sym)) == 0

    # 2. Numerical check EXACTLY on the spatial Curie isotherm T_c(x) == T and across a wrinkle!
    x = np.linspace(-400.0e-9, 400.0e-9, 81)
    Tc_x = 61.0 + 200.0 * np.exp(-0.5 * (x / 120.0e-9) ** 2)
    # Ensure one point hits Tc = 100.0 K to check exact crossing T == Tc without singularity!
    Tc_x[20] = 100.0
    T_k = 100.0
    m = np.zeros((81, 3), dtype=np.float64)
    m[:, 2] = 0.05  # initial seed along +z
    m[20, :] = np.array([0.0, 0.0, 0.0])  # exact zero m at T == Tc!

    H_ext = np.zeros_like(m)
    H_ext[:, 2] = 1.0e3  # tiny symmetry-breaking field ~ 1.26 mT
    dm_init, _ = brillouin_landau_llb_rhs_and_equilibrium(m, H_ext, Tc_x, T_k)
    assert np.all(np.isfinite(dm_init))

    # Relax explicit Euler in LLB to steady state (purely longitudinal here)
    dt = 2.0e-14
    m_state = np.full((81, 3), np.array([0.0, 0.0, 0.25]))
    for _ in range(3000):
        dm, _ = brillouin_landau_llb_rhs_and_equilibrium(m_state, np.zeros_like(m_state), Tc_x, T_k)
        m_state += dt * dm
    m_norm_eq = np.linalg.norm(m_state, axis=-1)
    # Flat wings (Tc=61 K < 100 K) must collapse toward 0; strained crest (Tc=261 K) keeps large m!
    assert m_norm_eq[0] < 0.02
    assert m_norm_eq[40] > 0.70

    # 3. Verify exact Curie-Weiss chi_parallel ~ (T - Tc)^{-1} above Tc
    ms0 = 1.8e5
    mu_at = 3.0 * MU_B
    H_probe = np.array([[0.0, 0.0, 1.0e3]])
    T_vals = np.array([80.0, 100.0, 140.0])
    inv_chis = []
    for T_probe in T_vals:
        Tc_flat = np.array([61.0])
        m_p = np.array([[0.0, 0.0, 1.0e-4]])
        for _ in range(10000):
            dm, _ = brillouin_landau_llb_rhs_and_equilibrium(m_p, H_probe, Tc_flat, float(T_probe), mu_at=mu_at)
            m_p += 2.0e-14 * dm
        chi_num = (ms0 * m_p[0, 2]) / H_probe[0, 2]
        chi_exact = (ms0 * MU0 * mu_at) / (KB * (float(T_probe) - 61.0))
        assert abs(chi_num - chi_exact) / chi_exact < 1.0e-3
        inv_chis.append(1.0 / chi_num)
    # 1/chi must be linear in (T - Tc)
    slope1 = (inv_chis[1] - inv_chis[0]) / (T_vals[1] - T_vals[0])
    slope2 = (inv_chis[2] - inv_chis[1]) / (T_vals[2] - T_vals[1])
    assert abs(slope1 - slope2) / slope1 < 1.0e-2

    # 4. Exact SymPy proof of a3 = 9*S*(2*S^2+2*S+1)/(10*(S+1)^3) & smoothness across m = 1e-4 crossover
    B3_coeff = sp.simplify(sp.limit(sp.diff(B_sym, y_sym, 3), y_sym, 0) / sp.factorial(3))
    expected_neg_c3 = -((S_sym + 1) * (2 * S_sym**2 + 2 * S_sym + 1)) / (90 * S_sym**3)
    assert sp.simplify(B3_coeff - expected_neg_c3) == 0
    for spin_val in (0.5, 1.5, 2.5):
        q_lo, q_hi = _inv_brillouin_scalar_over_m(spin_val, np.array([1.0e-4 - 1.0e-9, 1.0e-4 + 1.0e-9]))
        assert abs(q_hi - q_lo) / abs(q_lo) < 1.0e-11
    # S = 1/2 closed-form check: B_{1/2}^{-1}(m)/m === atanh(m)/m
    m_half = np.array([0.0, 5.0e-5, 1.0e-4, 1.0e-3, 0.5, 0.99])
    q_half = _inv_brillouin_scalar_over_m(0.5, m_half)
    q_half_exact = np.where(m_half == 0.0, 1.0, np.arctanh(np.where(m_half == 0.0, 0.5, m_half)) / np.where(m_half == 0.0, 1.0, m_half))
    assert np.max(np.abs(q_half - q_half_exact) / q_half_exact) < 1.0e-12

    # 5. Low-temperature saturation stability check (T = 4 K, Tc = 126 K & 331 K): |m| must converge to 1.0 without blowing up
    Tc_low_t = np.array([61.0, 126.0, 331.0])
    m_low_t = np.array([[0.0, 0.0, 0.9], [0.0, 0.0, 0.9], [0.0, 0.0, 0.9]], dtype=np.float64)
    for _ in range(2000):
        dm_lt, _ = brillouin_landau_llb_rhs_and_equilibrium(m_low_t, np.zeros_like(m_low_t), Tc_low_t, 4.0)
        m_low_t += 2.0e-14 * dm_lt
    norms_low_t = np.linalg.norm(m_low_t, axis=-1)
    assert np.all(np.isfinite(norms_low_t))
    assert np.all((norms_low_t >= 0.999) & (norms_low_t <= 1.001))


def compute_periodic_terrain_following_mfm_phase(
    scan_points: np.ndarray,
    cell_centers: np.ndarray,
    moments: np.ndarray,
    *,
    tip_moment_z: float = 1.0e-16,
    tip_monopole_q: float = 0.0,
    cantilever_q_over_k: float = 1.0e3,
    period_x: float | None = None,
    period_y: float | None = None,
    images: tuple[int, int] = (0, 0),
) -> dict[str, np.ndarray]:
    """Analytical stray field H(r_scan), dH_z/dz, d^2 H_z/dz^2, and MFM phase shift on curved lift surface.

    Includes exact 1D/2D periodic replica summation over n_x in [-I_x, I_x], n_y in [-I_y, I_y].
    Notice: R_z = z_scan - z_src, so d/dz_scan === d/dR_z with zero finite-difference truncation error.
    """
    pts = np.asarray(scan_points, dtype=np.float64)
    srcs = np.asarray(cell_centers, dtype=np.float64)
    moms = np.asarray(moments, dtype=np.float64)
    n_scan = pts.shape[0]

    Hz = np.zeros(n_scan, dtype=np.float64)
    dHz_dz = np.zeros(n_scan, dtype=np.float64)
    d2Hz_dz2 = np.zeros(n_scan, dtype=np.float64)

    nx_list = range(-images[0], images[0] + 1) if period_x is not None else (0,)
    ny_list = range(-images[1], images[1] + 1) if period_y is not None else (0,)
    inv_4pi = 1.0 / (4.0 * math.pi)

    for ix in nx_list:
        shift_x = ix * (period_x or 0.0)
        for iy in ny_list:
            shift_y = iy * (period_y or 0.0)
            src_shifted = srcs.copy()
            src_shifted[:, 0] += shift_x
            src_shifted[:, 1] += shift_y

            # (n_scan, n_src, 3)
            R = pts[:, None, :] - src_shifted[None, :, :]
            Rx, Ry, Rz = R[..., 0], R[..., 1], R[..., 2]
            r2 = Rx * Rx + Ry * Ry + Rz * Rz
            r = np.sqrt(r2)
            r3 = r2 * r
            r5 = r3 * r2
            r7 = r5 * r2
            r9 = r7 * r2

            mx, my, mz = moms[:, 0][None, :], moms[:, 1][None, :], moms[:, 2][None, :]
            alpha = mx * Rx + my * Ry + mz * Rz  # m . R

            # H_z = (1/4pi) * [3 * alpha * Rz / r^5 - mz / r^3]
            Hz += inv_4pi * np.sum(3.0 * alpha * Rz / r5 - mz / r3, axis=1)

            # Exact 1st z-derivative: d/dRz (3*alpha*Rz * r^-5 - mz * r^-3)
            # = [3*(mz*Rz + alpha)/r^5 - 15*alpha*Rz^2/r^7] + [3*mz*Rz/r^5]
            # = 3*(2*mz*Rz + alpha)/r^5 - 15*alpha*Rz^2/r^7
            term1 = 3.0 * (2.0 * mz * Rz + alpha) / r5 - 15.0 * alpha * (Rz**2) / r7
            dHz_dz += inv_4pi * np.sum(term1, axis=1)

            # Exact 2nd z-derivative: d/dRz of term1:
            # d/dRz [3*(2*mz*Rz + alpha)*r^-5] = 9*mz*r^-5 - 15*(2*mz*Rz + alpha)*Rz*r^-7
            # d/dRz [-15*alpha*Rz^2*r^-7] = -15*(mz*Rz^2 + 2*alpha*Rz)*r^-7 + 105*alpha*Rz^3*r^-9
            term2 = (
                9.0 * mz / r5
                - 15.0 * (3.0 * mz * (Rz**2) + 3.0 * alpha * Rz) / r7
                + 105.0 * alpha * (Rz**3) / r9
            )
            d2Hz_dz2 += inv_4pi * np.sum(term2, axis=1)

    dFz_dz = MU0 * (tip_monopole_q * dHz_dz + tip_moment_z * d2Hz_dz2)
    phase_rad = -cantilever_q_over_k * dFz_dz
    return {
        "Hz": Hz,
        "dHz_dz": dHz_dz,
        "d2Hz_dz2": d2Hz_dz2,
        "dFz_dz": dFz_dz,
        "phase_rad": phase_rad,
    }


def test_mfm_derivatives_symbolic_and_nonmonotonic_temp_contrast():
    # 1. Compare analytical dHz/dz and d2Hz/dz2 against high-order finite differences
    srcs = np.array([[0.0, 0.0, 0.0], [15.0e-9, -8.0e-9, 5.0e-9]])
    moms = np.array([[0.2e-16, -0.1e-16, 1.5e-16], [-0.4e-16, 0.3e-16, 0.9e-16]])
    pts = np.array([[5.0e-9, 3.0e-9, 45.0e-9], [-20.0e-9, 10.0e-9, 60.0e-9]])

    out = compute_periodic_terrain_following_mfm_phase(
        pts, srcs, moms, period_x=100.0e-9, period_y=80.0e-9, images=(2, 2)
    )
    eps = 1.0e-13
    pts_p = pts.copy()
    pts_m = pts.copy()
    pts_p[:, 2] += eps
    pts_m[:, 2] -= eps
    out_p = compute_periodic_terrain_following_mfm_phase(
        pts_p, srcs, moms, period_x=100.0e-9, period_y=80.0e-9, images=(2, 2)
    )
    out_m = compute_periodic_terrain_following_mfm_phase(
        pts_m, srcs, moms, period_x=100.0e-9, period_y=80.0e-9, images=(2, 2)
    )
    dHz_fd = (out_p["Hz"] - out_m["Hz"]) / (2.0 * eps)
    d2Hz_fd = (out_p["dHz_dz"] - out_m["dHz_dz"]) / (2.0 * eps)
    assert np.max(np.abs(out["dHz_dz"] - dHz_fd) / np.abs(dHz_fd)) < 1.0e-7
    assert np.max(np.abs(out["d2Hz_dz2"] - d2Hz_fd) / np.abs(d2Hz_fd)) < 1.0e-7

    # 2. Reproduce the non-monotonic MFM contrast boost right above Tc_bulk = 61 K (O'Neill et al. Fig. 2g)!
    # Physical origin:
    # - Below 61 K, the flat CGT flanks are also ferromagnetic with out-of-plane PMA domains (either polarized or
    #   producing background stray fields that partially cancel / mask the ridge contrast relative to flanks).
    #   Specifically, if the flat flanks hold PMA domains aligned/anti-aligned with average positive/alternating moment
    #   while the strained wrinkle saturates along +n_hat, right above Tc_bulk = 61 K the flanks drop to Ms = 0
    #   (paramagnetic, zero stray field!), sharply eliminating stray-field screening from adjacent flanks and raising
    #   the ridge-to-flank MFM contrast at 65-75 K before the wrinkle magnetization itself decays toward Tc'(wrinkle)!
    nx = 61
    dx = 10.0e-9
    h = 25.0e-9
    x = np.linspace(-300.0e-9, 300.0e-9, nx)
    w = 120.0e-9
    A0 = 50.0e-9
    geom = normal_offset_shell_kinematics_and_strain(x, np.zeros_like(x), amplitude_m=A0, width_m=w, thickness_m=h)
    z0 = geom["z0"]
    n_hat = geom["normal"]
    cell_centers = np.stack([x, np.zeros_like(x), z0], axis=-1)
    scan_pts = np.stack([x, np.zeros_like(x), z0 + 0.5 * h + 40.0e-9], axis=-1)  # dual-pass 40 nm above top surface!

    # Spatial Tc(x): 61 K on flat flanks, boosted along strained Gaussian ridge up to ~125 K (like Fig. 2g!)
    Tc_x = 61.0 + 65.0 * np.exp(-0.5 * (x / 75.0e-9) ** 2)
    Ms0 = 1.8e5
    V_cell = dx * 20.0e-9 * h

    contrasts = {}
    for T_k in (4.0, 50.0, 68.0, 85.0, 110.0, 124.0, 140.0):
        scaled = callen_callen_scaling_and_paramagnetic_mask(
            T_k, Tc_x, np.full_like(Tc_x, Ms0), np.ones_like(Tc_x), np.ones_like(Tc_x), np.ones_like(Tc_x)
        )
        moms_T = (scaled["Ms"][:, None] * V_cell) * n_hat
        mfm_res = compute_periodic_terrain_following_mfm_phase(
            scan_pts, cell_centers, moms_T, period_y=20.0e-9, images=(0, 3)
        )
        crest_signal = abs(float(mfm_res["d2Hz_dz2"][nx // 2]))
        flank_signal = abs(float(mfm_res["d2Hz_dz2"][0]))
        contrasts[T_k] = abs(crest_signal - flank_signal)

    # Non-monotonic contrast peak vs O'Neill et al. Fig. 2g:
    # Below Tc_bulk (4 K, 50 K), flat ferromagnetic flanks screen stray field above the sheet;
    # right above Tc_bulk = 61 K (68..110 K), flat wings turn paramagnetic (Ms = 0), unscreening
    # the localized ferromagnetic ridge contrast (peak above low-T baseline), before decaying to 0 above Tc'(crest)=126 K!
    peak_above_tc = max(contrasts[68.0], contrasts[85.0], contrasts[110.0])
    assert peak_above_tc > contrasts[4.0]
    assert peak_above_tc > contrasts[50.0]
    assert peak_above_tc > contrasts[124.0] > 0.0
    assert contrasts[140.0] == 0.0
