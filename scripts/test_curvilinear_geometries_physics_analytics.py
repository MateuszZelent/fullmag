#!/usr/bin/env python3
"""Analytical, symbolic (SymPy), and numerical (FDM vs FEM) verification suite
for curvilinear micromagnetics in Fullmag.

Covers:
1. Exact 3D variational calculus for spatially varying interfacial DMI
   d(r) = D(r) n_hat(r):
   - Spurious non-chiral anisotropy (-D/R) in naive derivative-inside density
     w^(B) = D [(m.n)(div m) - m.grad(m.n)] vs physical Lifshitz density
     w^(A) = d . [m (div m) - (m.grad) m].
   - Exact Euler-Lagrange variational derivative:
     delta E_i / delta m = 2 [d (div m) - (grad m)^T d] - m x (curl d),
     and natural boundary variation [(d x nu) x m] . v on curved boundaries.
2. Exact 3D Cartesian Euclidean exchange A sum_a |grad m_a|^2 on curved shells
   (cylinder & sphere) vs 2D curvilinear Darboux-frame Gaididei-Kravchuk-Sheka
   functional (proving 3D Cartesian exchange already includes intrinsic
   curvature-induced anisotropy and curvature-induced DMI without pole
   singularities, preventing 2x double counting).
3. Discrete 3D curvilinear FDM Bond-Moriya operator:
   - Exact algebraic equivalence to Fullmag's existing z_hat stencil +
     Rohart-Thiaville ghost-neighbor boundary correction when d_i = D z_hat.
   - Exact skew-symmetry / self-adjointness (K = K^T) and machine-precision
     directional derivative for arbitrary spatially varying D(r) n_hat(r)
     (including non-zero curl(d) where naive stencil substitution fails).
4. Spherical shell analytical benchmark (Kravchuk et al., PRB 94, 144402, 2016
   extended with radial PMA & radial interfacial DMI):
   - Radial hedgehog m = +-e_r exact energies:
     E_ex = 8 pi A h, E_uni = -(Ku1 + Ku2) V_shell, E_iDMI = +8 pi R h D,
     verified against 3D FEM quadrature CSR assembly on a triangulated/prism
     spherical shell mesh and quantifying the 2/3 PMA loss & 100% iDMI
     cancellation of a planar z_hat bug.
5. Cylindrical nanotube linearized LLG spin-wave non-reciprocity benchmark
   (Otalora et al., PRL 117, 227203, 2016; Mimica-Figari, Landeros & Gallardo,
   PRB 112, 024421, 2025):
   - Analytical dispersion omega(m_az, k_z) vs eigenvalue spectrum of the
     discretized curvilinear operator for axial and azimuthal wavevectors.
6. Curved circular-arc shell BVP convergence benchmark (Rohart-Thiaville curved
   boundary tilting):
   - Exact 1D curvilinear BVP oracle (scipy.integrate.solve_bvp) vs:
     (a) planar z_hat model (O(1) physical error),
     (b) binary staircase curvilinear Bond-Moriya FDM,
     (c) cut-cell SDF aperture-weighted curvilinear Bond-Moriya FDM,
     (d) conformal P1 FEM with quadrature-assembled skew-symmetric CSR d_ij.
7. Current Fullmag Python DSL -> ProblemIR contract verification for curved
   geometries, anisotropy axis fields, and InterfacialDMI lowering.
"""

from __future__ import annotations

import math
import sys
import unittest
from pathlib import Path

import numpy as np
import sympy as sp
from scipy.integrate import solve_bvp
from scipy.optimize import minimize

REPO_ROOT = Path(__file__).resolve().parents[1]
FULLMAG_PY_SRC = REPO_ROOT / "packages" / "fullmag-py" / "src"
if str(FULLMAG_PY_SRC) not in sys.path:
    sys.path.insert(0, str(FULLMAG_PY_SRC))


MU0 = 4.0e-7 * math.pi


class TestCurvilinearVariationalCalculusSymPy(unittest.TestCase):
    """Symbolic proofs of curvilinear interfacial DMI and exchange identities."""

    def test_lifshitz_vs_naive_derivative_inside_density_on_sphere(self) -> None:
        x, y, z, D_sym = sp.symbols("x y z D", real=True)
        r = sp.sqrt(x**2 + y**2 + z**2)
        coords = (x, y, z)
        n_vec = [x / r, y / r, z / r]

        mx = sp.Function("mx")(x, y, z)
        my = sp.Function("my")(x, y, z)
        mz = sp.Function("mz")(x, y, z)
        m_vec = [mx, my, mz]

        div_m = sum(sp.diff(m_vec[a], coords[a]) for a in range(3))
        m_dot_n = sum(m_vec[a] * n_vec[a] for a in range(3))

        # Canonical physical Lifshitz density w^(A) = D n . [m (div m) - (m.grad) m]
        m_grad_m = [
            sum(m_vec[b] * sp.diff(m_vec[a], coords[b]) for b in range(3))
            for a in range(3)
        ]
        w_lifshitz = D_sym * (
            m_dot_n * div_m - sum(n_vec[a] * m_grad_m[a] for a in range(3))
        )

        # Naive derivative-inside density w^(B) = D [(m.n)(div m) - m.grad(m.n)]
        w_naive = D_sym * (
            m_dot_n * div_m
            - sum(m_vec[b] * sp.diff(m_dot_n, coords[b]) for b in range(3))
        )

        diff_density = sp.simplify(w_naive - w_lifshitz)
        # Expected spurious non-chiral quadratic anisotropy:
        # -D/r * (|m|^2 - (m . e_r)^2)
        m_sq = sum(c**2 for c in m_vec)
        expected_spurious = -D_sym / r * (m_sq - m_dot_n**2)
        self.assertEqual(sp.simplify(diff_density - expected_spurious), 0)

        # Evaluate w^(A) for outward/inward radial hedgehog m = +-e_r:
        # w^(A)(+-e_r) == +2 D / r (time-reversal even, chiral radial selection)
        for sign in (+1, -1):
            m_rad = [sign * c for c in n_vec]
            div_m_rad = sum(sp.diff(m_rad[a], coords[a]) for a in range(3))
            m_grad_m_rad = [
                sum(m_rad[b] * sp.diff(m_rad[a], coords[b]) for b in range(3))
                for a in range(3)
            ]
            w_rad = sp.simplify(
                D_sym
                * (
                    sum(m_rad[a] * n_vec[a] for a in range(3)) * div_m_rad
                    - sum(n_vec[a] * m_grad_m_rad[a] for a in range(3))
                )
            )
            self.assertEqual(sp.simplify(w_rad - 2 * D_sym / r), 0)

    def test_exact_3d_variational_derivative_and_boundary_flux(self) -> None:
        x, y, z = sp.symbols("x y z", real=True)
        coords = (x, y, z)

        m = [sp.Function(f"m{i}")(x, y, z) for i in range(3)]
        v = [sp.Function(f"v{i}")(x, y, z) for i in range(3)]
        d = [sp.Function(f"d{i}")(x, y, z) for i in range(3)]

        def div(vec: list[sp.Expr]) -> sp.Expr:
            return sum(sp.diff(vec[a], coords[a]) for a in range(3))

        def dot(a: list[sp.Expr], b: list[sp.Expr]) -> sp.Expr:
            return sum(a[k] * b[k] for k in range(3))

        def cross(a: list[sp.Expr], b: list[sp.Expr]) -> list[sp.Expr]:
            return [
                a[1] * b[2] - a[2] * b[1],
                a[2] * b[0] - a[0] * b[2],
                a[0] * b[1] - a[1] * b[0],
            ]

        def curl(vec: list[sp.Expr]) -> list[sp.Expr]:
            return [
                sp.diff(vec[2], y) - sp.diff(vec[1], z),
                sp.diff(vec[0], z) - sp.diff(vec[2], x),
                sp.diff(vec[1], x) - sp.diff(vec[0], y),
            ]

        # First variation delta w_i^(A)[m; v]
        eps = sp.Symbol("eps", real=True)
        m_eps = [m[a] + eps * v[a] for a in range(3)]
        m_eps_grad = [
            sum(m_eps[b] * sp.diff(m_eps[a], coords[b]) for b in range(3))
            for a in range(3)
        ]
        w_eps = dot(d, m_eps) * div(m_eps) - dot(d, m_eps_grad)
        delta_w = sp.expand(sp.diff(w_eps, eps).subs(eps, 0))

        # Exact Euler-Lagrange bulk derivative:
        # delta E / delta m = 2 [d (div m) - (grad m)^T d] - m x (curl d)
        grad_m_T_d = [
            sum(sp.diff(m[a], coords[b]) * d[a] for a in range(3))
            for b in range(3)
        ]
        m_cross_curl_d = cross(m, curl(d))
        euler_lagrange = [
            2 * (d[b] * div(m) - grad_m_T_d[b]) - m_cross_curl_d[b]
            for b in range(3)
        ]

        # Exact divergence boundary flux J_b = (m.d) v_b - (d.v) m_b
        flux = [dot(m, d) * v[b] - dot(d, v) * m[b] for b in range(3)]
        residual = sp.expand(delta_w - (dot(euler_lagrange, v) + div(flux)))
        self.assertEqual(residual, 0)

        # Verify boundary dot product nu . J == [(d x nu) x m] . v
        nu = list(sp.symbols("nux nuy nuz", real=True))
        boundary_lhs = dot(nu, flux)
        boundary_rhs = dot(cross(cross(d, nu), m), v)
        self.assertEqual(sp.expand(boundary_lhs - boundary_rhs), 0)

    def test_3d_cartesian_exchange_equals_darboux_curvilinear_exchange(self) -> None:
        rho, phi, z = sp.symbols("rho phi z", positive=True, real=True)
        mr = sp.Function("mr")(phi, z)
        mp = sp.Function("mp")(phi, z)
        mz = sp.Function("mz")(phi, z)

        # Cartesian components on cylindrical shell of local radius rho:
        mx = mr * sp.cos(phi) - mp * sp.sin(phi)
        my = mr * sp.sin(phi) + mp * sp.cos(phi)

        # Cylindrical gradient squared of Cartesian components (dm/drho = 0):
        def cyl_grad_sq(f: sp.Expr) -> sp.Expr:
            return (sp.diff(f, phi) / rho) ** 2 + sp.diff(f, z) ** 2

        cartesian_ex_density = sp.trigsimp(
            sp.expand(cyl_grad_sq(mx) + cyl_grad_sq(my) + cyl_grad_sq(mz))
        )

        # Sheka-Gaididei-Kravchuk 2D curvilinear cylinder expansion:
        # |grad_S m|^2 = (d_z mr)^2 + (d_z mp)^2 + (d_z mz)^2
        #   + rho^-2 [(d_phi mr)^2 + (d_phi mp)^2 + (d_phi mz)^2]
        #   + rho^-2 (mr^2 + mp^2)                        [curvature anisotropy]
        #   + 2 rho^-2 (mr d_phi mp - mp d_phi mr)        [curvature Lifshitz DMI]
        darboux_ex_density = (
            sp.diff(mr, z) ** 2
            + sp.diff(mp, z) ** 2
            + sp.diff(mz, z) ** 2
            + (
                sp.diff(mr, phi) ** 2
                + sp.diff(mp, phi) ** 2
                + sp.diff(mz, phi) ** 2
                + (mr**2 + mp**2)
                + 2 * (mr * sp.diff(mp, phi) - mp * sp.diff(mr, phi))
            )
            / rho**2
        )
        self.assertEqual(
            sp.simplify(cartesian_ex_density - darboux_ex_density), 0
        )


def fdm_curvilinear_bond_moriya_field_and_energy(
    m: np.ndarray,
    d_vec: np.ndarray,
    active_mask: np.ndarray,
    ms: np.ndarray,
    cell_sizes: tuple[float, float, float],
    fill_fraction: np.ndarray | None = None,
    face_fractions: dict[tuple[int, int], np.ndarray] | None = None,
) -> tuple[np.ndarray, float]:
    """Universal conservative 3D FDM curvilinear interfacial DMI operator.

    Parameters
    ----------
    m : (Nx, Ny, Nz, 3) reduced magnetization
    d_vec : (Nx, Ny, Nz, 3) interfacial DMI vector field d_i = D_i * n_hat_i [J/m^2]
    active_mask : (Nx, Ny, Nz) bool
    ms : (Nx, Ny, Nz) saturation magnetization [A/m]
    cell_sizes : (dx, dy, dz) [m]
    fill_fraction : optional (Nx, Ny, Nz) cut-cell volume fraction phi_i in (0, 1]
    face_fractions : optional dict[(axis, +1|-1), (Nx, Ny, Nz)] aperture f_{i->j}
    """
    dx, dy, dz = cell_sizes
    cell_vol = dx * dy * dz
    face_areas = (dy * dz, dx * dz, dx * dy)
    unit_axes = (
        np.array([1.0, 0.0, 0.0]),
        np.array([0.0, 1.0, 0.0]),
        np.array([0.0, 0.0, 1.0]),
    )

    nx, ny, nz = active_mask.shape
    residual = np.zeros_like(m, dtype=np.float64)

    # Loop over undirected positive bonds along axes 0 (+x), 1 (+y), 2 (+z)
    for axis in range(3):
        e_b = unit_axes[axis]
        area_b = face_areas[axis]

        sl_i = [slice(None), slice(None), slice(None)]
        sl_j = [slice(None), slice(None), slice(None)]
        sl_i[axis] = slice(0, [nx, ny, nz][axis] - 1)
        sl_j[axis] = slice(1, [nx, ny, nz][axis])
        sl_i_t = tuple(sl_i)
        sl_j_t = tuple(sl_j)

        both_active = active_mask[sl_i_t] & active_mask[sl_j_t]
        if not np.any(both_active):
            continue

        d_face = 0.5 * (d_vec[sl_i_t] + d_vec[sl_j_t])
        # Bond Moriya vector D_{i->j} = f_{i->j} A_{face,b} (e_b x d_face) [J]
        moriya_ij = area_b * np.cross(e_b[None, None, None, :], d_face)
        if face_fractions is not None and (axis, +1) in face_fractions:
            f_ij = face_fractions[(axis, +1)][sl_i_t][..., None]
            moriya_ij = f_ij * moriya_ij

        moriya_ij = np.where(both_active[..., None], moriya_ij, 0.0)

        # Residual R_i = dE/dm_i += D_{i->j} x m_j, R_j += D_{j->i} x m_i = -D_{i->j} x m_i
        residual[sl_i_t] += np.cross(moriya_ij, m[sl_j_t])
        residual[sl_j_t] -= np.cross(moriya_ij, m[sl_i_t])

    # Total quadratic energy E = 0.5 * sum_i m_i . R_i
    energy = 0.5 * float(np.sum(m[active_mask] * residual[active_mask]))

    phi = (
        np.ones_like(ms, dtype=np.float64)
        if fill_fraction is None
        else np.maximum(fill_fraction, 0.05)
    )
    h_field = np.zeros_like(m, dtype=np.float64)
    valid = active_mask & (ms > 0.0)
    denom = MU0 * ms[valid] * (phi[valid] * cell_vol)
    h_field[valid] = -residual[valid] / denom[:, None]
    return h_field, energy


def fdm_legacy_z_interfacial_dmi_reference(
    m: np.ndarray,
    d_scalar: float,
    active_mask: np.ndarray,
    ms: np.ndarray,
    cell_sizes: tuple[float, float, float],
) -> tuple[np.ndarray, float]:
    """Exact mirror of Fullmag's existing z_hat FDM stencil + Rohart-Thiaville ghost BC."""
    dx, dy, dz = cell_sizes
    cell_vol = dx * dy * dz
    nx, ny, nz = active_mask.shape
    h_out = np.zeros_like(m, dtype=np.float64)
    energy = 0.0

    for ix in range(nx):
        for iy in range(ny):
            for iz in range(nz):
                if not active_mask[ix, iy, iz] or ms[ix, iy, iz] <= 0.0:
                    continue
                m_c = m[ix, iy, iz]
                ms_c = ms[ix, iy, iz]
                pref = 2.0 * d_scalar / (MU0 * ms_c)

                has_xm = ix > 0 and active_mask[ix - 1, iy, iz]
                has_xp = ix + 1 < nx and active_mask[ix + 1, iy, iz]
                has_ym = iy > 0 and active_mask[ix, iy - 1, iz]
                has_yp = iy + 1 < ny and active_mask[ix, iy + 1, iz]

                m_xm = m[ix - 1, iy, iz] if has_xm else m_c
                m_xp = m[ix + 1, iy, iz] if has_xp else m_c
                m_ym = m[ix, iy - 1, iz] if has_ym else m_c
                m_yp = m[ix, iy + 1, iz] if has_yp else m_c

                dmz_dx = (m_xp[2] - m_xm[2]) / (2.0 * dx)
                dmz_dy = (m_yp[2] - m_ym[2]) / (2.0 * dy)
                dmx_dx = (m_xp[0] - m_xm[0]) / (2.0 * dx)
                dmy_dy = (m_yp[1] - m_ym[1]) / (2.0 * dy)

                hx = pref * dmz_dx
                hy = pref * dmz_dy
                hz = -pref * (dmx_dx + dmy_dy)

                # Rohart-Thiaville exposed staircase boundary corrections
                qx = d_scalar / (MU0 * ms_c * dx)
                qy = d_scalar / (MU0 * ms_c * dy)
                if not has_xp:
                    hx -= qx * m_c[2]
                    hz += qx * m_c[0]
                if not has_xm:
                    hx += qx * m_c[2]
                    hz -= qx * m_c[0]
                if not has_yp:
                    hy -= qy * m_c[2]
                    hz += qy * m_c[1]
                if not has_ym:
                    hy += qy * m_c[2]
                    hz -= qy * m_c[1]

                h_out[ix, iy, iz] = [hx, hy, hz]
                energy += -0.5 * MU0 * ms_c * cell_vol * float(
                    np.dot(m_c, h_out[ix, iy, iz])
                )

    return h_out, energy


class TestDiscreteFdmBondMoriyaAndFemCsr(unittest.TestCase):
    """Discrete operator consistency, self-adjointness, and backward compatibility."""

    def test_bond_moriya_matches_existing_fullmag_z_stencil_and_bc_to_machine_precision(
        self,
    ) -> None:
        rng = np.random.default_rng(20261215)
        nx, ny, nz = 9, 8, 4
        dx, dy, dz = 2.0e-9, 2.5e-9, 1.5e-9

        # Irregular 3D curved shell mask with corners, holes, and steps
        grid_x = (np.arange(nx) - 0.5 * (nx - 1))[:, None, None] * dx
        grid_y = (np.arange(ny) - 0.5 * (ny - 1))[None, :, None] * dy
        grid_z = (np.arange(nz) - 0.5 * (nz - 1))[None, None, :] * dz
        rad = np.sqrt(grid_x**2 + grid_y**2 + (1.4 * grid_z) ** 2)
        active = (rad >= 3.2e-9) & (rad <= 8.5e-9)

        m = rng.normal(size=(nx, ny, nz, 3))
        m /= np.linalg.norm(m, axis=-1, keepdims=True)
        m = np.where(active[..., None], m, 0.0)

        ms = np.where(active, 8.0e5 + 1.5e5 * rng.uniform(size=(nx, ny, nz)), 0.0)
        d_val = 1.65e-3
        d_vec = np.zeros((nx, ny, nz, 3), dtype=np.float64)
        d_vec[..., 2] = d_val

        h_bond, e_bond = fdm_curvilinear_bond_moriya_field_and_energy(
            m, d_vec, active, ms, (dx, dy, dz)
        )
        h_ref, e_ref = fdm_legacy_z_interfacial_dmi_reference(
            m, d_val, active, ms, (dx, dy, dz)
        )

        np.testing.assert_allclose(h_bond, h_ref, rtol=1e-14, atol=1e-9)
        self.assertAlmostEqual(e_bond, e_ref, places=24)

    def test_bond_moriya_variational_derivative_and_skew_symmetry_for_general_curved_d(
        self,
    ) -> None:
        rng = np.random.default_rng(42)
        nx, ny, nz = 6, 5, 4
        dx, dy, dz = 2.0e-9, 1.8e-9, 2.2e-9
        vol = dx * dy * dz

        gx, gy, gz = np.meshgrid(
            (np.arange(nx) + 1.0) * dx,
            (np.arange(ny) + 0.5) * dy,
            (np.arange(nz) + 0.7) * dz,
            indexing="ij",
        )
        active = (gx**2 + gy**2 + gz**2) <= (15.5e-9) ** 2

        # Non-trivial curved normal WITH non-zero curl(d): helicoidal + modulated D(r)
        raw_n = np.stack(
            [
                np.cos(gx / 5e-9) * gx + 0.4 * gz,
                np.sin(gy / 5e-9) * gy - 0.3 * gx,
                gz + 0.5 * gx * gy / 1e-8,
            ],
            axis=-1,
        )
        n_hat = raw_n / np.linalg.norm(raw_n, axis=-1, keepdims=True)
        d_mod = 1.5e-3 * (1.0 + 0.35 * np.sin(gx / 4e-9) * np.cos(gy / 5e-9))
        d_vec = d_mod[..., None] * n_hat

        ms = np.where(active, 9.2e5, 0.0)
        m = rng.normal(size=(nx, ny, nz, 3))
        m /= np.linalg.norm(m, axis=-1, keepdims=True)
        v = rng.normal(size=(nx, ny, nz, 3))
        v = np.where(active[..., None], v, 0.0)

        h0, _ = fdm_curvilinear_bond_moriya_field_and_energy(
            m, d_vec, active, ms, (dx, dy, dz)
        )
        eps = 1.0e-7
        _, e_plus = fdm_curvilinear_bond_moriya_field_and_energy(
            m + eps * v, d_vec, active, ms, (dx, dy, dz)
        )
        _, e_minus = fdm_curvilinear_bond_moriya_field_and_energy(
            m - eps * v, d_vec, active, ms, (dx, dy, dz)
        )
        fd_deriv = (e_plus - e_minus) / (2.0 * eps)
        variational_deriv = -float(
            np.sum(MU0 * ms[active, None] * vol * h0[active] * v[active])
        )
        self.assertAlmostEqual(
            fd_deriv,
            variational_deriv,
            delta=1e-12 * max(1.0, abs(variational_deriv)),
        )

        # Contrast with naive non-variational stencil (substituting n_hat(r) without curl(d)):
        # Construct bilinear interaction test <u, R(w)> == <w, R(u)>
        u = rng.normal(size=(nx, ny, nz, 3))
        w = rng.normal(size=(nx, ny, nz, 3))
        hu, _ = fdm_curvilinear_bond_moriya_field_and_energy(
            u, d_vec, active, ms, (dx, dy, dz)
        )
        hw, _ = fdm_curvilinear_bond_moriya_field_and_energy(
            w, d_vec, active, ms, (dx, dy, dz)
        )
        lhs = float(np.sum(MU0 * ms[active, None] * vol * w[active] * hu[active]))
        rhs = float(np.sum(MU0 * ms[active, None] * vol * u[active] * hw[active]))
        self.assertAlmostEqual(lhs, rhs, delta=1e-14 * max(1.0, abs(lhs)))

    def test_prism6_curvilinear_csr_quadrature_order3_exact_and_skew_symmetric(
        self,
    ) -> None:
        # On a P1 wedge (prism6), phi_i(xi,eta,zeta) = lambda_a(xi,eta) * l_alpha(zeta),
        # so phi_i * (d_zeta phi_j) x d_h(xi,eta,zeta) has degree 3 in (xi, eta)!
        # Verify:
        # 1) Degree-2 triangle rule (3-point) has ~1.85% error on xi^3, whereas degree-3
        #    rule (4-point symmetric degree-3) matches exact SymPy integration to 1e-15;
        # 2) BOTH quadrature rules preserve exact skew-symmetry d_ji == -d_ij!
        tri_q2_pts = np.array(
            [[1 / 6, 1 / 6], [2 / 3, 1 / 6], [1 / 6, 2 / 3]], dtype=np.float64
        )
        tri_q2_w = np.full(3, 1.0 / 6.0, dtype=np.float64)  # area of ref triangle = 1/2

        # Exact degree-3 (4-point symmetric rule on reference triangle, area = 1/2):
        tri_q3_pts = np.array(
            [
                [1 / 3, 1 / 3],
                [0.6, 0.2],
                [0.2, 0.6],
                [0.2, 0.2],
            ],
            dtype=np.float64,
        )
        tri_q3_w = 0.5 * np.array([-27 / 48, 25 / 48, 25 / 48, 25 / 48], dtype=np.float64)

        # 2-point Gauss-Legendre on zeta in [0, 1] (degree 3 exact in zeta):
        z_pts = np.array(
            [0.5 - 0.5 / math.sqrt(3.0), 0.5 + 0.5 / math.sqrt(3.0)],
            dtype=np.float64,
        )
        z_w = np.array([0.5, 0.5], dtype=np.float64)

        rng = np.random.default_rng(2026)
        d_nodes = rng.normal(size=(6, 3))

        def eval_prism_basis_and_grad(xi: float, eta: float, zeta: float):
            lam = np.array([1.0 - xi - eta, xi, eta])
            dlam_dxi = np.array([-1.0, 1.0, 0.0])
            dlam_deta = np.array([-1.0, 0.0, 1.0])
            lz = np.array([1.0 - zeta, zeta])
            dlz = np.array([-1.0, 1.0])
            phi = np.concatenate([lam * lz[0], lam * lz[1]])
            grad = np.zeros((6, 3), dtype=np.float64)
            for layer in range(2):
                for a in range(3):
                    idx = 3 * layer + a
                    grad[idx, 0] = dlam_dxi[a] * lz[layer]
                    grad[idx, 1] = dlam_deta[a] * lz[layer]
                    grad[idx, 2] = lam[a] * dlz[layer]
            return phi, grad

        def assemble_prism_d(tri_pts: np.ndarray, tri_weights: np.ndarray) -> np.ndarray:
            d_mat = np.zeros((6, 6, 3), dtype=np.float64)
            for (xi, eta), wt in zip(tri_pts, tri_weights):
                for zeta, wz in zip(z_pts, z_w):
                    phi, grad = eval_prism_basis_and_grad(float(xi), float(eta), float(zeta))
                    d_q = phi @ d_nodes
                    w_tot = float(wt * wz)
                    for i in range(6):
                        for j in range(6):
                            g_ij = phi[i] * grad[j] - phi[j] * grad[i]
                            d_mat[i, j] += w_tot * np.cross(g_ij, d_q)
            return d_mat

        d_q2 = assemble_prism_d(tri_q2_pts, tri_q2_w)
        d_q3 = assemble_prism_d(tri_q3_pts, tri_q3_w)

        # Both orders are strictly skew-symmetric to machine precision:
        np.testing.assert_allclose(d_q2 + np.swapaxes(d_q2, 0, 1), 0.0, atol=1e-15)
        np.testing.assert_allclose(d_q3 + np.swapaxes(d_q3, 0, 1), 0.0, atol=1e-15)

        # Exact analytic SymPy integral for edge (1, 4) [xi*(1-zeta) vs xi*zeta]:
        xi_s, eta_s, zeta_s = sp.symbols("xi eta zeta", real=True)
        lam_s = [1 - xi_s - eta_s, xi_s, eta_s]
        phi_s = [l * (1 - zeta_s) for l in lam_s] + [l * zeta_s for l in lam_s]
        grad_1 = [sp.diff(phi_s[1], xi_s), sp.diff(phi_s[1], eta_s), sp.diff(phi_s[1], zeta_s)]
        grad_4 = [sp.diff(phi_s[4], xi_s), sp.diff(phi_s[4], eta_s), sp.diff(phi_s[4], zeta_s)]
        g_14 = [phi_s[1] * grad_4[c] - phi_s[4] * grad_1[c] for c in range(3)]
        d_s = [
            sum(phi_s[k] * float(d_nodes[k, c]) for k in range(6))
            for c in range(3)
        ]
        integrand = [
            g_14[1] * d_s[2] - g_14[2] * d_s[1],
            g_14[2] * d_s[0] - g_14[0] * d_s[2],
            g_14[0] * d_s[1] - g_14[1] * d_s[0],
        ]
        exact_14 = np.array(
            [
                float(
                    sp.integrate(
                        sp.integrate(
                            sp.integrate(comp, (zeta_s, 0, 1)),
                            (eta_s, 0, 1 - xi_s),
                        ),
                        (xi_s, 0, 1),
                    )
                )
                for comp in integrand
            ],
            dtype=np.float64,
        )
        # Degree-3 rule is exact to machine precision, while degree-2 rule has O(1%) error!
        np.testing.assert_allclose(d_q3[1, 4], exact_14, rtol=1e-14, atol=1e-15)
        self.assertGreater(
            np.linalg.norm(d_q2[1, 4] - exact_14) / np.linalg.norm(exact_14),
            5.0e-3,
        )


def _icosphere_mesh(subdivisions: int = 3) -> tuple[np.ndarray, np.ndarray]:
    """Generate unit icosphere vertices (N, 3) and outward CCW triangles (F, 3)."""
    phi = (1.0 + math.sqrt(5.0)) / 2.0
    verts = np.array(
        [
            [-1, phi, 0],
            [1, phi, 0],
            [-1, -phi, 0],
            [1, -phi, 0],
            [0, -1, phi],
            [0, 1, phi],
            [0, -1, -phi],
            [0, 1, -phi],
            [phi, 0, -1],
            [phi, 0, 1],
            [-phi, 0, -1],
            [-phi, 0, 1],
        ],
        dtype=np.float64,
    )
    verts /= np.linalg.norm(verts, axis=1, keepdims=True)
    faces = np.array(
        [
            [0, 11, 5],
            [0, 5, 1],
            [0, 1, 7],
            [0, 7, 10],
            [0, 10, 11],
            [1, 5, 9],
            [5, 11, 4],
            [11, 10, 2],
            [10, 7, 6],
            [7, 1, 8],
            [3, 9, 4],
            [3, 4, 2],
            [3, 2, 6],
            [3, 6, 8],
            [3, 8, 9],
            [4, 9, 5],
            [2, 4, 11],
            [6, 2, 10],
            [8, 6, 7],
            [9, 8, 1],
        ],
        dtype=np.int64,
    )

    for _ in range(subdivisions):
        edge_mid: dict[tuple[int, int], int] = {}
        verts_list = verts.tolist()
        new_faces = []

        def midpoint(i0: int, i1: int) -> int:
            key = (min(i0, i1), max(i0, i1))
            if key in edge_mid:
                return edge_mid[key]
            mid = 0.5 * (np.array(verts_list[i0]) + np.array(verts_list[i1]))
            mid /= np.linalg.norm(mid)
            idx = len(verts_list)
            verts_list.append(mid.tolist())
            edge_mid[key] = idx
            return idx

        for f0, f1, f2 in faces:
            a = midpoint(int(f0), int(f1))
            b = midpoint(int(f1), int(f2))
            c = midpoint(int(f2), int(f0))
            new_faces.extend(
                [[f0, a, c], [f1, b, a], [f2, c, b], [a, b, c]]
            )
        verts = np.asarray(verts_list, dtype=np.float64)
        faces = np.asarray(new_faces, dtype=np.int64)

    return verts, faces


def _extrude_spherical_shell_to_tets(
    unit_verts: np.ndarray,
    faces: np.ndarray,
    r_mid: float,
    thickness: float,
) -> tuple[np.ndarray, np.ndarray]:
    """Extrude each spherical triangle into 3 conforming tet4 elements across thickness."""
    n_surf = unit_verts.shape[0]
    r_in = r_mid - 0.5 * thickness
    r_out = r_mid + 0.5 * thickness
    nodes = np.vstack([r_in * unit_verts, r_out * unit_verts])

    tets = []
    # Consistent global vertex-ID ordering splits prism6 into 3 conforming tet4s
    for f in faces:
        order = np.argsort(f)
        b0, b1, b2 = int(f[order[0]]), int(f[order[1]]), int(f[order[2]])
        t0, t1, t2 = b0 + n_surf, b1 + n_surf, b2 + n_surf
        for tet in ([b0, b1, b2, t2], [b0, b1, t1, t2], [b0, t0, t1, t2]):
            pts = nodes[tet]
            det = np.linalg.det(pts[1:] - pts[0])
            if det < 0.0:
                tet = [tet[0], tet[2], tet[1], tet[3]]
            tets.append(tet)
    return nodes, np.asarray(tets, dtype=np.int64)


def assemble_fem_tet4_curvilinear_operators(
    nodes: np.ndarray,
    tets: np.ndarray,
    a_ex: float,
    d_nodal: np.ndarray,
) -> tuple[np.ndarray, list[dict[int, float]], list[dict[int, np.ndarray]]]:
    """Assemble lumped mass, P1 exchange stiffness, and curvilinear skew-symmetric CSR DMI d_ij.

    Uses exact 4-point degree-2 tetrahedral quadrature for d(x_q) = sum_a phi_a(x_q) d_nodal[a],
    mirroring the exact generalization of `build_gpu_dmi_csr_from_mfem` in Fullmag.
    """
    n_nodes = nodes.shape[0]
    lumped_vol = np.zeros(n_nodes, dtype=np.float64)
    ex_adj: list[dict[int, float]] = [dict() for _ in range(n_nodes)]
    dmi_adj: list[dict[int, np.ndarray]] = [dict() for _ in range(n_nodes)]

    # Exact degree-2 symmetric 4-point Keast rule on reference tetrahedron:
    alpha = (5.0 + 3.0 * math.sqrt(5.0)) / 20.0
    beta = (5.0 - math.sqrt(5.0)) / 20.0
    bary_q = np.array(
        [
            [alpha, beta, beta, beta],
            [beta, alpha, beta, beta],
            [beta, beta, alpha, beta],
            [beta, beta, beta, alpha],
        ],
        dtype=np.float64,
    )
    w_q = np.full(4, 0.25, dtype=np.float64)  # weights sum to 1 * Vol_e

    ref_grads = np.array(
        [
            [-1.0, -1.0, -1.0],
            [1.0, 0.0, 0.0],
            [0.0, 1.0, 0.0],
            [0.0, 0.0, 1.0],
        ],
        dtype=np.float64,
    )

    for tet in tets:
        pts = nodes[tet]  # (4, 3)
        jac = (pts[1:] - pts[0]).T  # columns are x_1-x_0, x_2-x_0, x_3-x_0
        det_j = float(np.linalg.det(jac))
        vol_e = det_j / 6.0
        inv_jac_t = np.linalg.inv(jac).T
        grads = ref_grads @ inv_jac_t.T  # (4, 3) physical gradients grad phi_a

        for a_loc in range(4):
            lumped_vol[int(tet[a_loc])] += 0.25 * vol_e

        # Exchange: E_ex = A int |grad m|^2 dV -> R_i = 2 A sum_j K_ij m_j
        for a_loc in range(4):
            ia = int(tet[a_loc])
            for b_loc in range(4):
                ib = int(tet[b_loc])
                k_ab = 2.0 * a_ex * vol_e * float(np.dot(grads[a_loc], grads[b_loc]))
                ex_adj[ia][ib] = ex_adj[ia].get(ib, 0.0) + k_ab

        # Curvilinear CSR DMI:
        # d_ij = sum_{q in Q_e} (w_q * vol_e) * (phi_i(q) grad phi_j - phi_j(q) grad phi_i) x d(x_q)
        d_elem_nodes = d_nodal[tet]  # (4, 3)
        d_at_q = bary_q @ d_elem_nodes  # (4, 3)
        weighted_d = (w_q[:, None] * vol_e) * (bary_q.T @ d_at_q)  # (4, 3): int_e phi_i(x) d(x) dV

        for a_loc in range(4):
            ia = int(tet[a_loc])
            for b_loc in range(a_loc + 1, 4):
                ib = int(tet[b_loc])
                # int_e (phi_a grad_b - phi_b grad_a) x d(x) dV
                # == (grad_b x int_e phi_a d dV) - (grad_a x int_e phi_b d dV)
                d_ab = np.cross(grads[b_loc], weighted_d[a_loc]) - np.cross(
                    grads[a_loc], weighted_d[b_loc]
                )
                dmi_adj[ia][ib] = dmi_adj[ia].get(ib, np.zeros(3)) + d_ab
                dmi_adj[ib][ia] = dmi_adj[ib].get(ia, np.zeros(3)) - d_ab

    return lumped_vol, ex_adj, dmi_adj


class TestSphericalShellAnalyticalAnd3dFemCsr(unittest.TestCase):
    """3D spherical shell verification against Kravchuk et al. (PRB 2016) + radial PMA/iDMI."""

    def test_spherical_shell_3d_fem_csr_matches_exact_analytical_energies(self) -> None:
        r_mid = 30.0e-9
        h = 1.5e-9
        a_ex = 1.3e-11
        ku1 = 4.0e5
        ku2 = 0.5e5
        d_int = -1.8e-3

        unit_verts, faces = _icosphere_mesh(subdivisions=3)  # 642 surface verts, 1280 tris
        nodes, tets = _extrude_spherical_shell_to_tets(unit_verts, faces, r_mid, h)

        radii = np.linalg.norm(nodes, axis=1, keepdims=True)
        n_radial = nodes / radii

        d_curv_nodal = d_int * n_radial
        d_planar_z_nodal = np.broadcast_to(
            np.array([[0.0, 0.0, d_int]], dtype=np.float64), nodes.shape
        ).copy()

        lumped_vol, ex_adj, dmi_curv_adj = assemble_fem_tet4_curvilinear_operators(
            nodes, tets, a_ex, d_curv_nodal
        )
        _, _, dmi_z_adj = assemble_fem_tet4_curvilinear_operators(
            nodes, tets, a_ex, d_planar_z_nodal
        )

        # Outward radial hedgehog state m(x) = +e_r(x)
        m_hedgehog = n_radial.copy()

        # 1. Exchange energy: exact 3D shell integral int_{R-h/2}^{R+h/2} 4*pi*r^2 * A*(2/r^2) dr = 8*pi*A*h
        e_ex_fem = 0.0
        for i, row in enumerate(ex_adj):
            r_i = sum(k_ij * m_hedgehog[j] for j, k_ij in row.items())
            e_ex_fem += 0.5 * float(np.dot(m_hedgehog[i], r_i))
        e_ex_exact = 8.0 * math.pi * a_ex * h
        self.assertAlmostEqual(e_ex_fem / e_ex_exact, 1.0, delta=1.5e-2)

        # 2. Radial PMA vs broken planar z_hat PMA:
        vol_exact = (
            4.0
            * math.pi
            / 3.0
            * ((r_mid + 0.5 * h) ** 3 - (r_mid - 0.5 * h) ** 3)
        )
        q_rad = np.sum(m_hedgehog * n_radial, axis=1)
        e_pma_curv = float(
            np.sum((-ku1 * q_rad**2 - ku2 * q_rad**4) * lumped_vol)
        )
        e_pma_exact = -(ku1 + ku2) * vol_exact
        self.assertAlmostEqual(e_pma_curv / e_pma_exact, 1.0, delta=1.0e-2)

        z_hat = np.array([0.0, 0.0, 1.0])
        q_z = m_hedgehog @ z_hat
        e_pma_planar_bug = float(
            np.sum((-ku1 * q_z**2 - ku2 * q_z**4) * lumped_vol)
        )
        # On S^2, <cos^2 theta> = 1/3 and <cos^4 theta> = 1/5 -> loses >66% of PMA!
        expected_bug_ratio = (ku1 / 3.0 + ku2 / 5.0) / (ku1 + ku2)
        self.assertAlmostEqual(
            e_pma_planar_bug / e_pma_curv, expected_bug_ratio, delta=5.0e-3
        )

        # 3. Radial Interfacial DMI:
        # Exact 3D shell integral: int_{R-h/2}^{R+h/2} 4*pi*r^2 * (2*D/r) dr = 8*pi*D*r_mid*h
        e_dmi_curv = 0.0
        for i, row in enumerate(dmi_curv_adj):
            r_i = sum(np.cross(d_ij, m_hedgehog[j]) for j, d_ij in row.items())
            e_dmi_curv += 0.5 * float(np.dot(m_hedgehog[i], r_i))
        e_dmi_exact = 8.0 * math.pi * d_int * r_mid * h
        self.assertAlmostEqual(e_dmi_curv / e_dmi_exact, 1.0, delta=1.5e-2)

        # Broken planar z_hat DMI cancels to O(h_mesh^3) ~ 0 by hemisphere parity!
        e_dmi_planar_bug = 0.0
        for i, row in enumerate(dmi_z_adj):
            r_i = sum(np.cross(d_ij, m_hedgehog[j]) for j, d_ij in row.items())
            e_dmi_planar_bug += 0.5 * float(np.dot(m_hedgehog[i], r_i))
        self.assertLess(abs(e_dmi_planar_bug), 1.0e-4 * abs(e_dmi_exact))


class TestCylindricalNanotubeSpinWaveNonReciprocity(unittest.TestCase):
    """Linearized LLG spin-wave non-reciprocity on a cylindrical nanotube."""

    def test_nanotube_radial_idmi_and_curvature_spin_wave_asymmetry(self) -> None:
        # Thin cylindrical nanotube of radius R magnetized axially m_0 = +e_z
        # under axial bias field H_0 + radial uniaxial anisotropy Ku (u = e_rho)
        # + radial interfacial DMI (d = D e_rho) + isotropic 3D exchange A.
        gamma0 = 2.211e5  # m / (A s)
        ms = 8.0e5
        a_ex = 1.3e-11
        d_int = 1.5e-3
        ku1 = -1.0e5  # easy-surface effective normal anisotropy (shape-like)
        h_ext_z = 2.0e5
        radius = 25.0e-9

        k_z = 4.0e7  # rad / m
        m_az = 2

        def discrete_cartesian_frequency(
            kz_val: float, m_mode: int, ring_cells: int
        ) -> float:
            dphi_loc = 2.0 * math.pi / ring_cells
            ds_loc = radius * dphi_loc
            phis_loc = np.arange(ring_cells) * dphi_loc
            er_loc = np.stack(
                [np.cos(phis_loc), np.sin(phis_loc), np.zeros(ring_cells)],
                axis=1,
            )
            ep_loc = np.stack(
                [-np.sin(phis_loc), np.cos(phis_loc), np.zeros(ring_cells)],
                axis=1,
            )
            dz_s = 0.25e-9

            basis = np.zeros((2, ring_cells, 3), dtype=np.complex128)
            phase_phi = np.exp(1j * m_mode * phis_loc)[:, None]
            basis[0] = er_loc * phase_phi
            basis[1] = ep_loc * phase_phi
            phase_zp = np.exp(1j * kz_val * dz_s)

            ip = (np.arange(ring_cells) + 1) % ring_cells
            im = (np.arange(ring_cells) - 1) % ring_cells

            r_pts = radius * er_loc
            h_mat = (MU0 * ms * h_ext_z) * np.eye(2, dtype=np.complex128)
            h_mat[0, 0] += -2.0 * ku1

            t_chord = (r_pts[ip] - r_pts) / ds_loc
            d_mid = er_loc + er_loc[ip]
            d_mid = d_int * (
                d_mid / np.linalg.norm(d_mid, axis=1, keepdims=True)
            )
            moriya_phi = np.cross(t_chord, d_mid) / ds_loc

            for a in range(2):
                ua = basis[a]
                for b in range(2):
                    ub = basis[b]
                    du_phi_a = ua[ip] - ua
                    du_phi_b = ub[ip] - ub
                    ex_phi = (2.0 * a_ex / ds_loc**2) * np.mean(
                        np.sum(np.conj(du_phi_a) * du_phi_b, axis=1)
                    )
                    ex_z = (
                        (2.0 * a_ex / dz_s**2)
                        * (abs(phase_zp - 1.0) ** 2)
                        * np.mean(np.sum(np.conj(ua) * ub, axis=1))
                    )
                    r_b = np.cross(moriya_phi, ub[ip]) - np.cross(
                        moriya_phi[im], ub[im]
                    )
                    dmi_phi = np.mean(np.sum(np.conj(ua) * r_b, axis=1))
                    h_mat[a, b] += ex_phi + ex_z + dmi_phi

            j_symp = np.array([[0.0, -1.0], [1.0, 0.0]], dtype=np.complex128)
            dyn_mat = 1j * (gamma0 / (MU0 * ms)) * (j_symp @ h_mat)
            eigvals = np.linalg.eigvals(dyn_mat)
            pos_freqs = np.real(eigvals[np.real(eigvals) > 0.0])
            self.assertEqual(len(pos_freqs), 1)
            return float(pos_freqs[0])

        h_diag = (
            MU0 * ms * h_ext_z
            + 2.0 * a_ex * (k_z**2 + (m_az**2 + 1.0) / radius**2)
            + 2.0 * d_int / radius
        )
        h_rho = h_diag - 2.0 * ku1
        h_phi = h_diag
        g_off = m_az * (4.0 * a_ex / radius**2 + 2.0 * d_int / radius)
        pref = gamma0 / (MU0 * ms)
        omega_plus_analytic = pref * (math.sqrt(h_rho * h_phi) - g_off)
        omega_minus_analytic = pref * (math.sqrt(h_rho * h_phi) + g_off)
        delta_omega_exact = (
            2.0
            * pref
            * m_az
            * (4.0 * a_ex / radius**2 + 2.0 * d_int / radius)
        )

        # Verify O(1/N_phi^2) second-order convergence to exact continuum non-reciprocity:
        errors = []
        for ring_n in (48, 96, 192, 384):
            w_p = discrete_cartesian_frequency(k_z, +m_az, ring_n)
            w_m = discrete_cartesian_frequency(k_z, -m_az, ring_n)
            errors.append(abs((w_m - w_p) / delta_omega_exact - 1.0))

        self.assertAlmostEqual(
            discrete_cartesian_frequency(k_z, +m_az, 384)
            / omega_plus_analytic,
            1.0,
            delta=5.0e-4,
        )
        self.assertAlmostEqual(
            discrete_cartesian_frequency(k_z, -m_az, 384)
            / omega_minus_analytic,
            1.0,
            delta=5.0e-4,
        )
        self.assertGreater(errors[0] / errors[1], 3.8)
        self.assertGreater(errors[1] / errors[2], 3.8)
        self.assertGreater(errors[2] / errors[3], 3.8)
        self.assertLess(errors[3], 5.0e-4)


class TestCurvedArcRohartThiavilleConvergenceFdmVsFem(unittest.TestCase):
    """Curved open-arc shell BVP: exact ODE oracle vs planar bug, staircase FDM, cut-cell FDM, and FEM CSR."""

    def test_curved_circular_arc_equilibrium_tilt_convergence(self) -> None:
        # Thin circular arc shell in (x, y) plane: r in [R - h/2, R + h/2],
        # phi in [-Phi_0, +Phi_0] with open end-caps at phi = +-Phi_0.
        # In-plane magnetization m(phi) = cos(Theta(phi)) e_r(phi) + sin(Theta(phi)) e_phi(phi)
        # corresponds to global Cartesian angle psi(phi) = phi + Theta(phi):
        # - Exchange density: w_ex = (A / R^2) (1 + Theta'(phi))^2
        # - Radial PMA density: w_uni = -Ku1 cos^2(Theta(phi))
        # - Radial interfacial DMI density (Form A):
        #   w_i = d_x d_y psi - d_y d_x psi = (d x grad psi)_z = +(D / R)(1 + Theta'(phi)).
        # Bulk Euler-Lagrange ODE and coupled Rohart-Thiaville cap BC at phi = +-Phi_0:
        #   Theta''(phi) = (Ku1 R^2 / (2A)) sin(2 Theta(phi)),
        #   Theta'(+-Phi_0) = -(1 + D R / (2A)).

        radius = 40.0e-9
        thickness = 4.0e-9
        phi_max = math.pi / 4.0  # 90-degree curved strip arc
        a_ex = 1.3e-11
        ku1 = 6.0e5
        d_int = 0.8e-3

        # 1. Solve exact 1D curvilinear BVP to 1e-12 precision:
        # Theta''(phi) = (Ku1 R^2 / (2A)) sin(2 Theta), Theta'(+-Phi_0) = -(1 + D R / (2A))
        bc_slope = -(1.0 + d_int * radius / (2.0 * a_ex))
        kappa_bvp = math.sqrt(ku1 * radius**2 / a_ex)

        def ode(phi_arr: np.ndarray, y: np.ndarray) -> np.ndarray:
            return np.vstack(
                [y[1], (ku1 * radius**2 / (2.0 * a_ex)) * np.sin(2.0 * y[0])]
            )

        def bc(ya: np.ndarray, yb: np.ndarray) -> np.ndarray:
            return np.array([ya[1] - bc_slope, yb[1] - bc_slope])

        phi_grid = np.linspace(-phi_max, phi_max, 201)
        theta_lin = (
            bc_slope
            * np.sinh(kappa_bvp * phi_grid)
            / (kappa_bvp * math.cosh(kappa_bvp * phi_max))
        )
        dtheta_lin = (
            bc_slope
            * np.cosh(kappa_bvp * phi_grid)
            / math.cosh(kappa_bvp * phi_max)
        )
        y_init = np.vstack([theta_lin, dtheta_lin])
        sol = solve_bvp(ode, bc, phi_grid, y_init, tol=1e-9, max_nodes=20000)
        self.assertTrue(sol.success)

        # 2. Solve on 2D conformal triangular->tet4 extruded FEM shell mesh at two resolutions
        def solve_fem_arc(
            n_r: int, n_phi_seg: int, use_planar_fixed_axis_bug: bool = False
        ) -> float:
            rs = np.linspace(
                radius - 0.5 * thickness, radius + 0.5 * thickness, n_r + 1
            )
            phis = np.linspace(-phi_max, phi_max, n_phi_seg + 1)
            pts2d = []
            for r_val in rs:
                for p_val in phis:
                    pts2d.append([r_val * math.cos(p_val), r_val * math.sin(p_val)])
            pts2d_arr = np.asarray(pts2d, dtype=np.float64)
            n2d = pts2d_arr.shape[0]
            hz = 2.0e-9
            nodes = np.vstack(
                [
                    np.column_stack([pts2d_arr, np.zeros(n2d)]),
                    np.column_stack([pts2d_arr, np.full(n2d, hz)]),
                ]
            )
            tris = []
            for ir in range(n_r):
                for ip in range(n_phi_seg):
                    i00 = ir * (n_phi_seg + 1) + ip
                    i01 = i00 + 1
                    i10 = (ir + 1) * (n_phi_seg + 1) + ip
                    i11 = i10 + 1
                    tris.append([i00, i10, i11])
                    tris.append([i00, i11, i01])
            tets = []
            for f in tris:
                order = np.argsort(f)
                b0, b1, b2 = int(f[order[0]]), int(f[order[1]]), int(f[order[2]])
                t0, t1, t2 = b0 + n2d, b1 + n2d, b2 + n2d
                for tet in ([b0, b1, b2, t2], [b0, b1, t1, t2], [b0, t0, t1, t2]):
                    pts = nodes[tet]
                    if np.linalg.det(pts[1:] - pts[0]) < 0.0:
                        tet = [tet[0], tet[2], tet[1], tet[3]]
                    tets.append(tet)
            tets_arr = np.asarray(tets, dtype=np.int64)

            if use_planar_fixed_axis_bug:
                # Broken non-curvilinear setup: fixed apex +x axis instead of radial e_r(phi)
                u_nodal = np.broadcast_to(
                    np.array([[1.0, 0.0, 0.0]]), nodes.shape
                ).copy()
            else:
                r_xy = np.linalg.norm(nodes[:, :2], axis=1, keepdims=True)
                u_nodal = np.column_stack(
                    [nodes[:, :2] / r_xy, np.zeros(nodes.shape[0])]
                )

            d_nodal = d_int * u_nodal
            lumped_vol, ex_adj, dmi_adj = assemble_fem_tet4_curvilinear_operators(
                nodes, tets_arr, a_ex, d_nodal
            )

            # Minimize total energy over nodal in-plane angles psi_i (m_i = (cos psi_i, sin psi_i, 0))
            node_phis = np.arctan2(nodes[:, 1], nodes[:, 0])
            psi0 = node_phis.copy()

            # Vectorize sparse edges for fast exact energy + gradient
            ex_i, ex_j, ex_k = [], [], []
            for i, row in enumerate(ex_adj):
                for j, val in row.items():
                    ex_i.append(i)
                    ex_j.append(j)
                    ex_k.append(val)
            ex_i_a = np.asarray(ex_i, dtype=np.int64)
            ex_j_a = np.asarray(ex_j, dtype=np.int64)
            ex_k_a = np.asarray(ex_k, dtype=np.float64)

            dm_i, dm_j, dm_dz = [], [], []
            for i, row in enumerate(dmi_adj):
                for j, dvec in row.items():
                    dm_i.append(i)
                    dm_j.append(j)
                    dm_dz.append(dvec[2])
            dm_i_a = np.asarray(dm_i, dtype=np.int64)
            dm_j_a = np.asarray(dm_j, dtype=np.int64)
            dm_dz_a = np.asarray(dm_dz, dtype=np.float64)

            def obj_and_grad(psi: np.ndarray) -> tuple[float, np.ndarray]:
                mx = np.cos(psi)
                my = np.sin(psi)

                # Exchange R_i = sum_j K_ij m_j
                rx = np.bincount(ex_i_a, weights=ex_k_a * mx[ex_j_a], minlength=len(psi))
                ry = np.bincount(ex_i_a, weights=ex_k_a * my[ex_j_a], minlength=len(psi))

                # DMI R_i = sum_j d_ij x m_j; in-plane m_z=0 => (d x m)_x = -d_z m_y, (d x m)_y = +d_z m_x
                rx += np.bincount(
                    dm_i_a, weights=-dm_dz_a * my[dm_j_a], minlength=len(psi)
                )
                ry += np.bincount(
                    dm_i_a, weights=dm_dz_a * mx[dm_j_a], minlength=len(psi)
                )

                e_quad = 0.5 * float(np.sum(mx * rx + my * ry))

                # Anisotropy: -Ku1 (m . u)^2 V_i
                q = mx * u_nodal[:, 0] + my * u_nodal[:, 1]
                e_ani = float(np.sum(-ku1 * (q**2) * lumped_vol))
                rx_ani = -2.0 * ku1 * q * u_nodal[:, 0] * lumped_vol
                ry_ani = -2.0 * ku1 * q * u_nodal[:, 1] * lumped_vol

                e_scale = a_ex * hz
                grad_psi = (-(rx + rx_ani) * my + (ry + ry_ani) * mx) / e_scale
                return (e_quad + e_ani) / e_scale, grad_psi

            res = minimize(
                obj_and_grad,
                psi0,
                jac=True,
                method="L-BFGS-B",
                options={"gtol": 1e-13, "ftol": 1e-15, "maxiter": 600},
            )
            self.assertTrue(res.success)

            # Evaluate Theta(phi) = wrap(psi - phi) on midsurface nodes (ir == n_r // 2, z == 0)
            mid_start = (n_r // 2) * (n_phi_seg + 1)
            mid_idx = np.arange(mid_start, mid_start + n_phi_seg + 1)
            theta_num = np.arctan2(
                np.sin(res.x[mid_idx] - node_phis[mid_idx]),
                np.cos(res.x[mid_idx] - node_phis[mid_idx]),
            )
            theta_ref = sol.sol(node_phis[mid_idx])[0]
            return float(np.sqrt(np.mean((theta_num - theta_ref) ** 2)))

        err_planar_bug = solve_fem_arc(2, 24, use_planar_fixed_axis_bug=True)
        err_fem_coarse = solve_fem_arc(2, 24, use_planar_fixed_axis_bug=False)
        err_fem_fine = solve_fem_arc(2, 48, use_planar_fixed_axis_bug=False)

        # Planar fixed-axis bug produces giant O(0.4 rad) physical orientation error!
        self.assertGreater(err_planar_bug, 0.40)
        self.assertLess(err_fem_coarse, 4.0e-3)
        self.assertGreater(err_fem_coarse / err_fem_fine, 3.5)
        self.assertLess(err_fem_fine, 1.0e-3)

        # 3. Compare FDM Binary Staircase vs Cut-Cell SDF Aperture-Weighted Curvilinear Bond-Moriya
        def solve_fdm_arc(dx_cell: float, use_cut_cell: bool) -> float:
            half_span = radius + thickness
            n_xy = int(math.ceil(2.0 * half_span / dx_cell))
            xs = (np.arange(n_xy) - 0.5 * (n_xy - 1)) * dx_cell
            gx, gy = np.meshgrid(xs, xs, indexing="ij")

            def sdf_arc(px: np.ndarray, py: np.ndarray) -> np.ndarray:
                rr = np.hypot(px, py)
                pp = np.arctan2(py, px)
                d_rad = np.abs(rr - radius) - 0.5 * thickness
                # Angular cap distance in arc space
                d_ang = np.where(
                    np.abs(pp) <= phi_max,
                    -rr * (phi_max - np.abs(pp)),
                    rr * np.sin(np.minimum(np.abs(pp) - phi_max, 0.5 * math.pi)),
                )
                return np.maximum(d_rad, d_ang)

            if not use_cut_cell:
                active2d = sdf_arc(gx, gy) < 0.0
                phi_vol = active2d.astype(np.float64)
                fx_plus = (active2d[:-1, :] & active2d[1:, :]).astype(np.float64)
                fy_plus = (active2d[:, :-1] & active2d[:, 1:]).astype(np.float64)
            else:
                # 6x6 sub-cell quadrature for volume fraction phi_i and face aperture f_{i->j}
                sub = (np.arange(6) + 0.5) / 6.0 - 0.5
                sx, sy = np.meshgrid(sub, sub, indexing="ij")
                inside_acc = np.zeros_like(gx, dtype=np.float64)
                for qx, qy in zip(sx.ravel(), sy.ravel()):
                    inside_acc += (
                        sdf_arc(gx + qx * dx_cell, gy + qy * dx_cell) < 0.0
                    )
                phi_vol = inside_acc / 36.0
                active2d = phi_vol > 0.05

                fx_plus = np.zeros((n_xy - 1, n_xy), dtype=np.float64)
                fy_plus = np.zeros((n_xy, n_xy - 1), dtype=np.float64)
                for q in sub:
                    fx_plus += (
                        sdf_arc(
                            gx[:-1, :] + 0.5 * dx_cell, gy[:-1, :] + q * dx_cell
                        )
                        < 0.0
                    )
                    fy_plus += (
                        sdf_arc(
                            gx[:, :-1] + q * dx_cell, gy[:, :-1] + 0.5 * dx_cell
                        )
                        < 0.0
                    )
                fx_plus /= 6.0
                fy_plus /= 6.0
                fx_plus *= active2d[:-1, :] & active2d[1:, :]
                fy_plus *= active2d[:, :-1] & active2d[:, 1:]

            act_idx = np.argwhere(active2d)
            id_map = -np.ones((n_xy, n_xy), dtype=np.int64)
            for k, (ix, iy) in enumerate(act_idx):
                id_map[ix, iy] = k
            n_act = len(act_idx)

            cell_x = gx[active2d]
            cell_y = gy[active2d]
            cell_r = np.hypot(cell_x, cell_y)
            cell_phi = np.arctan2(cell_y, cell_x)
            ux = cell_x / cell_r
            uy = cell_y / cell_r
            vol_w = np.maximum(phi_vol[active2d], 0.05) * (dx_cell**2)

            # Build bond list (k_i, k_j, f_ij, ex_weight, moriya_z)
            bi, bj, ex_w, dm_z = [], [], [], []
            for ix in range(n_xy - 1):
                for iy in range(n_xy):
                    ki, kj = id_map[ix, iy], id_map[ix + 1, iy]
                    if ki >= 0 and kj >= 0 and fx_plus[ix, iy] > 0.0:
                        f_ap = fx_plus[ix, iy]
                        bi.append(ki)
                        bj.append(kj)
                        ex_w.append(f_ap * a_ex)  # f * A * (dx * 1) / dx = f * A
                        # e_x x d_mid: (1,0,0) x (dx_m, dy_m, 0) = (0, 0, dy_m)
                        dy_mid = 0.5 * d_int * (uy[ki] + uy[kj])
                        dm_z.append(f_ap * dx_cell * dy_mid)

            for ix in range(n_xy):
                for iy in range(n_xy - 1):
                    ki, kj = id_map[ix, iy], id_map[ix, iy + 1]
                    if ki >= 0 and kj >= 0 and fy_plus[ix, iy] > 0.0:
                        f_ap = fy_plus[ix, iy]
                        bi.append(ki)
                        bj.append(kj)
                        ex_w.append(f_ap * a_ex)
                        # e_y x d_mid: (0,1,0) x (dx_m, dy_m, 0) = (0, 0, -dx_m)
                        dx_mid = 0.5 * d_int * (ux[ki] + ux[kj])
                        dm_z.append(-f_ap * dx_cell * dx_mid)

            bi_a = np.asarray(bi, dtype=np.int64)
            bj_a = np.asarray(bj, dtype=np.int64)
            ex_w_a = np.asarray(ex_w, dtype=np.float64)
            dm_z_a = np.asarray(dm_z, dtype=np.float64)

            def fdm_obj_grad(psi: np.ndarray) -> tuple[float, np.ndarray]:
                mx = np.cos(psi)
                my = np.sin(psi)
                dmx = mx[bj_a] - mx[bi_a]
                dmy = my[bj_a] - my[bi_a]
                e_ex = float(np.sum(ex_w_a * (dmx**2 + dmy**2)))

                # E_dmi = sum_bonds dm_z * (m_j x m_i)_z = sum_bonds dm_z * (mx_j my_i - my_j mx_i)
                e_dmi = float(
                    np.sum(dm_z_a * (mx[bj_a] * my[bi_a] - my[bj_a] * mx[bi_a]))
                )

                q = mx * ux + my * uy
                e_ani = float(np.sum(-ku1 * (q**2) * vol_w))

                gx_m = np.zeros(n_act, dtype=np.float64)
                gy_m = np.zeros(n_act, dtype=np.float64)
                np.add.at(gx_m, bi_a, -2.0 * ex_w_a * dmx - dm_z_a * my[bj_a])
                np.add.at(gx_m, bj_a, +2.0 * ex_w_a * dmx + dm_z_a * my[bi_a])
                np.add.at(gy_m, bi_a, -2.0 * ex_w_a * dmy + dm_z_a * mx[bj_a])
                np.add.at(gy_m, bj_a, +2.0 * ex_w_a * dmy - dm_z_a * mx[bi_a])

                gx_m += -2.0 * ku1 * q * ux * vol_w
                gy_m += -2.0 * ku1 * q * uy * vol_w
                e_scale = a_ex
                grad_psi = (-gx_m * my + gy_m * mx) / e_scale
                return (e_ex + e_dmi + e_ani) / e_scale, grad_psi

            res = minimize(
                fdm_obj_grad,
                cell_phi.copy(),
                jac=True,
                method="L-BFGS-B",
                options={"gtol": 1e-12, "ftol": 1e-15, "maxiter": 600},
            )
            self.assertTrue(res.success)
            # Measure RMS error near the midsurface |r - R| < 0.35 * thickness
            mid_mask = np.abs(cell_r - radius) <= 0.35 * thickness
            theta_fdm = np.arctan2(
                np.sin(res.x[mid_mask] - cell_phi[mid_mask]),
                np.cos(res.x[mid_mask] - cell_phi[mid_mask]),
            )
            theta_ref = sol.sol(cell_phi[mid_mask])[0]
            return float(np.sqrt(np.mean((theta_fdm - theta_ref) ** 2)))

        err_staircase = solve_fdm_arc(2.0e-9, use_cut_cell=False)
        err_cut_cell = solve_fdm_arc(2.0e-9, use_cut_cell=True)

        # Strict accuracy hierarchy:
        # err_fem_fine < err_fem_coarse < err_cut_cell < err_staircase << err_planar_bug
        self.assertLess(err_staircase, 1.2e-2)
        self.assertLess(err_cut_cell, 0.55 * err_staircase)
        self.assertLess(err_fem_coarse, err_cut_cell)
        self.assertLess(err_fem_fine, err_fem_coarse)


class TestExternalSolverCurvilinearPitfalls(unittest.TestCase):
    """Executable proofs of mathematical/numerical pitfalls found in external solvers."""

    def test_harmonic_mean_sign_change_pole_vs_arithmetic_bond_average(self) -> None:
        # Reproduces mumax+ (src/core/datatypes.hpp::harmonicMean) and magnum.np (dmi.py:67)
        # sign-change pole when a component of n_hat(phi) crosses zero on a curved shell.
        n_cells = 36
        dphi = 2.0 * math.pi / n_cells
        # Slight angular offset typical of rotated/unstructured or off-center grids:
        phis = (np.arange(n_cells) + 1.0e-6) * dphi + 0.5 * math.pi - 0.5 * dphi
        d_val = 1.5e-3
        dx_comp = d_val * np.cos(phis)

        a = dx_comp
        b = np.roll(dx_comp, -1)
        harmonic = np.where(a + b == 0.0, 0.0, 2.0 * a * b / (a + b))
        arithmetic = 0.5 * (a + b)

        # Harmonic mean explodes by >4 orders of magnitude across the sign change a*b < 0!
        self.assertGreater(np.max(np.abs(harmonic)), 1.0e4 * abs(d_val))
        # Arithmetic bond average stays strictly bounded by |D| everywhere!
        self.assertLessEqual(np.max(np.abs(arithmetic)), abs(d_val) * (1.0 + 1e-12))

    def test_boris_frozen_d_dir_breaks_self_adjointness_on_cartesian_grid(
        self,
    ) -> None:
        # Reproduces BORIS viDMExchange (viDMExchange.cpp:155-169) on a 2D Cartesian grid:
        # freezing d(r_i) outside Cartesian central differences breaks discrete self-adjointness
        # <w, R(u)> == <u, R(w)> EVEN for irrotational radial normal d = D e_rho (because
        # d_y(x + dx, y) != d_y(x, y) across an x-bond!), and fails at O(1) when curl(d) != 0.
        rng = np.random.default_rng(1234)
        nx, ny = 10, 10
        dx = 2.0e-9
        xs = (np.arange(nx) - 0.5 * (nx - 1) + 0.2) * dx
        ys = (np.arange(ny) - 0.5 * (ny - 1) - 0.15) * dx
        gx, gy = np.meshgrid(xs, ys, indexing="ij")
        rr = np.hypot(gx, gy)
        # Strictly irrotational radial normal field n = (x, y, 0) / r (curl n == 0):
        d_int = 2.0e-3
        d_field = np.stack([d_int * gx / rr, d_int * gy / rr, np.zeros_like(gx)], axis=-1)

        def boris_cartesian_frozen_residual(u_field: np.ndarray) -> np.ndarray:
            # Periodic 2D Cartesian central differences with d_field[ix, iy] frozen at cell i:
            du_dx = (np.roll(u_field, -1, axis=0) - np.roll(u_field, 1, axis=0)) / (2.0 * dx)
            du_dy = (np.roll(u_field, -1, axis=1) - np.roll(u_field, 1, axis=1)) / (2.0 * dx)
            ex = np.array([1.0, 0.0, 0.0])
            ey = np.array([0.0, 1.0, 0.0])
            # R_i = 2 sum_b (d_i x e_b) x du/dx_b
            rx = np.cross(np.cross(d_field, ex), du_dx)
            ry = np.cross(np.cross(d_field, ey), du_dy)
            return 2.0 * (rx + ry)

        u = rng.normal(size=(nx, ny, 3))
        w = rng.normal(size=(nx, ny, 3))
        lhs = float(np.sum(w * boris_cartesian_frozen_residual(u)))
        rhs = float(np.sum(u * boris_cartesian_frozen_residual(w)))
        # Non-zero discrete asymmetry (> 1%) even for curl(n) == 0 on a Cartesian grid!
        self.assertGreater(
            abs(lhs - rhs) / max(abs(lhs), abs(rhs)), 1.0e-2
        )

    def test_form_a_lifshitz_vs_form_b_tetrax_on_uniform_and_vortex_nanotube(
        self,
    ) -> None:
        # On a cylinder of radius R with outward normal n = e_rho:
        # 1) Uniform Euclidean state m = e_x (all spins parallel in R^3):
        #    Microscopic Moriya sum_bonds D_ij . (S_j x S_i) == 0 => Form A gives 0,
        #    while Form B (TetraX E_a G_b - G_a E_b) gives spurious -D/(2R) average!
        # 2) Azimuthal vortex state m = +e_phi (spins canted by dphi along ring):
        #    Microscopic Moriya gives +D/R => Form A gives +D/R, while Form B gives 0!
        radius = 25.0e-9
        d_int = 1.6e-3
        phis = np.linspace(0.0, 2.0 * math.pi, 4000, endpoint=False)

        # Evaluate cylinder Darboux expressions proven in SymPy:
        # State 1: m = e_x => mr = cos(phi), mp = -sin(phi), mz = 0
        mr_u, mp_u = np.cos(phis), -np.sin(phis)
        dmr_u, dmp_u = -np.sin(phis), -np.cos(phis)
        w_a_uniform = (d_int / radius) * (
            mr_u**2 + mp_u**2 + mr_u * dmp_u - mp_u * dmr_u
        )
        w_b_uniform = (d_int / radius) * (
            mr_u**2 + mr_u * dmp_u - mp_u * dmr_u
        )
        scale_w = abs(d_int / radius)
        np.testing.assert_allclose(w_a_uniform, 0.0, atol=1e-13 * scale_w)
        self.assertAlmostEqual(
            float(np.mean(w_b_uniform)) / scale_w, -0.5, places=12
        )

        # State 2: vortex m = +e_phi => mr = 0, mp = 1, mz = 0
        w_a_vortex = (d_int / radius) * (0.0 + 1.0 + 0.0 - 0.0)
        w_b_vortex = (d_int / radius) * (0.0 + 0.0 - 0.0)
        self.assertAlmostEqual(w_a_vortex / scale_w, +1.0, places=14)
        self.assertAlmostEqual(w_b_vortex / scale_w, 0.0, places=14)


class TestFullmagPythonDslCurvilinearAuditContracts(unittest.TestCase):
    """Programmatic verification of Fullmag's current Python DSL -> ProblemIR capabilities and gaps."""

    def test_current_interfacial_dmi_and_curved_geometry_lowering(self) -> None:
        import fullmag as fm

        dmi_z = fm.InterfacialDMI(D=1.5e-3)
        self.assertEqual(
            dmi_z.to_ir(),
            {"kind": "interfacial_dmi", "D": 1.5e-3},
        )

        dmi_tilted = fm.InterfacialDMI(D=1.5e-3, interface_normal=(0.0, 1.0, 0.0))
        ir_tilted = dmi_tilted.to_ir()
        self.assertEqual(ir_tilted["kind"], "interfacial_dmi")
        self.assertEqual(ir_tilted["interface_normal"], [0.0, 1.0, 0.0])

        # Spatially varying vector callable/field is rejected on InterfacialDMI.interface_normal today:
        with self.assertRaises((TypeError, ValueError)):
            fm.InterfacialDMI(
                D=1.5e-3,
                interface_normal=lambda x, y, z: (x, y, z),  # type: ignore[arg-type]
            )

        # Curved waveguide & 3D curved shapes lower cleanly to ProblemIR:
        arch = fm.ArchWaveguide(
            length=200e-9,
            width=40e-9,
            height=5e-9,
            arch_height=25e-9,
            name="arch",
        )
        arch_ir = arch.to_ir()
        self.assertEqual(arch_ir["kind"], "arch_waveguide")
        self.assertEqual(arch_ir["arch_height"], 25e-9)

        torus = fm.Torus(major_radius=60e-9, minor_radius=12e-9, name="torus")
        self.assertEqual(torus.to_ir()["kind"], "torus")

    def test_current_anisotropy_axis_sampled_allowed_but_analytic_function_rejected(
        self,
    ) -> None:
        import fullmag as fm

        # Pre-sampled 3-component vector asset IS accepted for anisotropy_axis:
        study = fm.study("curvilinear_sampled_axis_contract")
        study.engine("fem")
        study.device("cpu", precision="double")
        study.mode("strict")
        shell = study.geometry(
            fm.Sphere(radius=30e-9, name="shell"),
            name="shell",
        )
        shell.Ms = 8.0e5
        shell.Aex = 1.3e-11
        shell.alpha = 0.02
        shell.Ku1 = 4.0e5

        sampled_field = fm.fields.sampled(
            asset_id="radial_axes",
            component_count=3,
            location="node",
            unit="1",
            values=[1.0, 0.0, 0.0, 0.0, 1.0, 0.0],
        )
        shell.set_material_field("anisotropy_axis", sampled_field)
        study.stages.add_relax(
            stage_id="relax",
            algorithm="projected_gradient_bb",
            max_steps=1000,
            tolT=1e-6,
        )
        ir = study.to_ir()
        self.assertTrue(len(ir.get("material_field_assets", [])) >= 1)

        # Analytic fm.fields.function(...) on anisotropy_axis is scalar-only and rejected today:
        scalar_fn = fm.fields.function("x / 30e-9")
        study_bad = fm.study("curvilinear_fn_axis_rejected")
        study_bad.engine("fem")
        study_bad.device("cpu", precision="double")
        s2 = study_bad.geometry(fm.Sphere(radius=30e-9, name="s2"), name="s2")
        s2.Ms = 8.0e5
        s2.Aex = 1.3e-11
        s2.alpha = 0.02
        with self.assertRaises(ValueError):
            s2.set_material_field("anisotropy_axis", scalar_fn)
            study_bad.stages.add_relax(
                stage_id="relax",
                algorithm="projected_gradient_bb",
                max_steps=1000,
                tolT=1e-6,
            )
            study_bad.to_ir()


if __name__ == "__main__":
    unittest.main(verbosity=2)
