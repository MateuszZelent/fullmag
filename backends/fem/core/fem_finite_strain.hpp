#pragma once

/*
 * Track B2 (v2.2) Total-Lagrangian Green-Lagrange finite-strain elasticity:
 *   - Exact deformation gradient F = I + grad_0 u, J = det(F) (fail-closed if J <= 0),
 *   - Cancellation-free Green-Lagrange strain E = 0.5 * (H + H^T + H^T H),
 *   - Saint Venant-Kirchhoff (SVK) with full 21-constant lab Voigt C_lab,
 *   - Compressible Neo-Hookean (isotropic mu, lambda):
 *       Psi = (mu/2) * (tr(C) - 3 - 2*ln(J)) + (lambda/2) * (ln(J))^2
 *       S   = mu * (I - C^{-1}) + lambda * ln(J) * C^{-1}
 *       D_{V,ab} = lambda * C^{-1}_{Ia,Ja} * C^{-1}_{Ib,Jb}
 *                + (mu - lambda * ln(J)) * (C^{-1}_{Ia,Ib} C^{-1}_{Ja,Jb} + C^{-1}_{Ia,Jb} C^{-1}_{Ja,Ib}),
 *   - First Piola-Kirchhoff stress P = F * S (9-component row-major),
 *   - Strict SO(3) frame indifference: at u(X) = (Q - I) X, ||E||_inf < 1e-15, Psi < 1e-30 * mu.
 */

#include "core/fem_elastic_material_bond.hpp"

#include <algorithm>
#include <array>
#include <cmath>
#include <cstdint>

namespace fullmag::fem {

struct GreenLagrangePointEval {
    Mat3 F{};                  // Deformation gradient F_{iJ} = delta_{iJ} + du_i/dX_J
    double J = 1.0;            // det(F) > 0
    Vec6 E_voigt{};            // Engineering Voigt [Exx, Eyy, Ezz, 2Eyz, 2Exz, 2Exy]
    Vec6 E_ten{};              // Tensorial shear   [Exx, Eyy, Ezz, Eyz, Exz, Exy]
    Vec6 S_voigt{};            // 2nd Piola-Kirchhoff [Sxx, Syy, Szz, Syz, Sxz, Sxy] [Pa]
    Mat3 S_mat{};              // Symmetric 3x3 PK2 tensor S_{IJ} [Pa]
    std::array<double, 9> P_row9{}; // Row-major 1st PK stress P_{iJ} = (F S)_{iJ} [Pa]
    Mat6 D_voigt{};            // Exact symmetric 6x6 tangent dS_V / dE_V [Pa]
    double psi_j_m3 = 0.0;     // Strain energy density Psi(E) [J/m^3]
    double max_abs_e = 0.0;    // max_{I,J} |E_{IJ}|
};

/// Check whether a symmetric 6x6 lab Voigt stiffness matrix C_lab is isotropic within tol.
inline bool check_isotropic_voigt_stiffness(
    const Mat6 &c_lab,
    double &out_lambda_pa,
    double &out_mu_pa,
    double rel_tol = 1.0e-7) noexcept
{
    const double c11 = (c_lab[0][0] + c_lab[1][1] + c_lab[2][2]) / 3.0;
    const double c12 = (c_lab[0][1] + c_lab[0][2] + c_lab[1][2]) / 3.0;
    const double c44 = (c_lab[3][3] + c_lab[4][4] + c_lab[5][5]) / 3.0;
    const double scale = std::max({std::abs(c11), std::abs(c12), std::abs(c44), 1.0});
    if (!(c44 > 0.0) || !(c11 > c12)) {
        return false;
    }
    const double lam = c12;
    const double mu = c44;
    if (std::abs(c11 - (lam + 2.0 * mu)) > rel_tol * scale) {
        return false;
    }
    const Mat6 ref = {{
        {lam + 2.0 * mu, lam, lam, 0.0, 0.0, 0.0},
        {lam, lam + 2.0 * mu, lam, 0.0, 0.0, 0.0},
        {lam, lam, lam + 2.0 * mu, 0.0, 0.0, 0.0},
        {0.0, 0.0, 0.0, mu, 0.0, 0.0},
        {0.0, 0.0, 0.0, 0.0, mu, 0.0},
        {0.0, 0.0, 0.0, 0.0, 0.0, mu},
    }};
    for (int i = 0; i < 6; ++i) {
        for (int j = 0; j < 6; ++j) {
            if (!std::isfinite(c_lab[i][j]) || std::abs(c_lab[i][j] - ref[i][j]) > rel_tol * scale) {
                return false;
            }
        }
    }
    out_lambda_pa = lam;
    out_mu_pa = mu;
    return true;
}

/// Evaluate exact Total-Lagrangian Green-Lagrange finite-strain state at a quadrature point.
/// grad_u[i][J] = du_i / dX_J (reference displacement gradient H).
/// Returns false immediately (fail-closed) if J = det(F) <= 0 or any value is non-finite.
inline bool evaluate_green_lagrange_point(
    const Mat3 &grad_u,
    const ElasticRegionMaterial &mat,
    bool compute_tangent,
    GreenLagrangePointEval &out) noexcept
{
    // 1. Deformation gradient F = I + H and exact orientation determinant J = det(F).
    for (int i = 0; i < 3; ++i) {
        for (int J = 0; J < 3; ++J) {
            const double hij = grad_u[i][J];
            if (!std::isfinite(hij)) return false;
            out.F[i][J] = (i == J ? 1.0 : 0.0) + hij;
        }
    }
    const auto &F = out.F;
    const double J =
        F[0][0] * (F[1][1] * F[2][2] - F[1][2] * F[2][1]) -
        F[0][1] * (F[1][0] * F[2][2] - F[1][2] * F[2][0]) +
        F[0][2] * (F[1][0] * F[2][1] - F[1][1] * F[2][0]);
    out.J = J;
    if (!std::isfinite(J) || !(J > 0.0)) {
        return false;
    }

    // 2. Cancellation-free Green-Lagrange strain E_IJ = 0.5 * (H_IJ + H_JI + sum_k H_kI H_kJ).
    Mat3 E{};
    double max_abs_e = 0.0;
    for (int I = 0; I < 3; ++I) {
        for (int J = I; J < 3; ++J) {
            const double hth =
                grad_u[0][I] * grad_u[0][J] +
                grad_u[1][I] * grad_u[1][J] +
                grad_u[2][I] * grad_u[2][J];
            const double eij = 0.5 * (grad_u[I][J] + grad_u[J][I] + hth);
            E[I][J] = eij;
            E[J][I] = eij;
            max_abs_e = std::max(max_abs_e, std::abs(eij));
        }
    }
    out.max_abs_e = max_abs_e;
    out.E_ten = {E[0][0], E[1][1], E[2][2], E[1][2], E[0][2], E[0][1]};
    out.E_voigt = {E[0][0], E[1][1], E[2][2], 2.0 * E[1][2], 2.0 * E[0][2], 2.0 * E[0][1]};

    // 3. Constitutive evaluation: SVK (full 21-constant C_lab) or compressible Neo-Hookean.
    if (mat.constitutive_model == FULLMAG_FEM_CONSTITUTIVE_NEO_HOOKEAN) {
        // Right Cauchy-Green C = I + 2 E; det(C) = J^2 = 1 + d_C with cancellation-free d_C.
        Mat3 C{};
        for (int I = 0; I < 3; ++I) {
            for (int J = 0; J < 3; ++J) {
                C[I][J] = (I == J ? 1.0 : 0.0) + 2.0 * E[I][J];
            }
        }
        const double tr_e = E[0][0] + E[1][1] + E[2][2];
        const double cof2_e =
            (E[0][0] * E[1][1] - E[0][1] * E[1][0]) +
            (E[0][0] * E[2][2] - E[0][2] * E[2][0]) +
            (E[1][1] * E[2][2] - E[1][2] * E[2][1]);
        const double det_e =
            E[0][0] * (E[1][1] * E[2][2] - E[1][2] * E[2][1]) -
            E[0][1] * (E[1][0] * E[2][2] - E[1][2] * E[2][0]) +
            E[0][2] * (E[1][0] * E[2][1] - E[1][1] * E[2][0]);
        const double d_c = 2.0 * tr_e + 4.0 * cof2_e + 8.0 * det_e;
        const double det_c = 1.0 + d_c;
        if (!std::isfinite(det_c) || !(det_c > 0.0)) {
            return false;
        }
        const double ln_j = 0.5 * std::log1p(d_c);
        const double inv_det_c = 1.0 / det_c;

        // Symmetric inverse C^{-1} = adj(C) / det(C)
        Mat3 Cinv{};
        Cinv[0][0] = (C[1][1] * C[2][2] - C[1][2] * C[2][1]) * inv_det_c;
        Cinv[1][1] = (C[0][0] * C[2][2] - C[0][2] * C[2][0]) * inv_det_c;
        Cinv[2][2] = (C[0][0] * C[1][1] - C[0][1] * C[1][0]) * inv_det_c;
        Cinv[0][1] = Cinv[1][0] = (C[0][2] * C[2][1] - C[0][1] * C[2][2]) * inv_det_c;
        Cinv[0][2] = Cinv[2][0] = (C[0][1] * C[1][2] - C[0][2] * C[1][1]) * inv_det_c;
        Cinv[1][2] = Cinv[2][1] = (C[0][2] * C[1][0] - C[0][0] * C[1][2]) * inv_det_c;

        const double mu = mat.mu_eff_pa;
        const double lam = mat.lambda_eff_pa;

        // S = mu * (I - C^{-1}) + lambda * ln(J) * C^{-1} = 2*mu * C^{-1} E + lambda * ln(J) * C^{-1}
        for (int I = 0; I < 3; ++I) {
            for (int J = I; J < 3; ++J) {
                const double cinv_e =
                    Cinv[I][0] * E[0][J] + Cinv[I][1] * E[1][J] + Cinv[I][2] * E[2][J];
                const double e_cinv =
                    E[I][0] * Cinv[0][J] + E[I][1] * Cinv[1][J] + E[I][2] * Cinv[2][J];
                const double sij = mu * (cinv_e + e_cinv) + lam * ln_j * Cinv[I][J];
                out.S_mat[I][J] = sij;
                out.S_mat[J][I] = sij;
            }
        }
        out.S_voigt = {
            out.S_mat[0][0], out.S_mat[1][1], out.S_mat[2][2],
            out.S_mat[1][2], out.S_mat[0][2], out.S_mat[0][1]};
        // Psi = mu * (tr(E) - ln(J)) + 0.5 * lambda * (ln(J))^2
        out.psi_j_m3 = mu * (tr_e - ln_j) + 0.5 * lam * ln_j * ln_j;
        if (out.psi_j_m3 < 0.0 && out.psi_j_m3 > -1.0e-12 * (mu + std::abs(lam) + 1.0)) {
            out.psi_j_m3 = 0.0;
        }

        if (compute_tangent) {
            static constexpr int kPairI[6] = {0, 1, 2, 1, 0, 0};
            static constexpr int kPairJ[6] = {0, 1, 2, 2, 2, 1};
            const double coeff2 = mu - lam * ln_j;
            for (int a = 0; a < 6; ++a) {
                const int Ia = kPairI[a];
                const int Ja = kPairJ[a];
                for (int b = a; b < 6; ++b) {
                    const int Ib = kPairI[b];
                    const int Jb = kPairJ[b];
                    const double d_ab =
                        lam * Cinv[Ia][Ja] * Cinv[Ib][Jb] +
                        coeff2 * (Cinv[Ia][Ib] * Cinv[Ja][Jb] + Cinv[Ia][Jb] * Cinv[Ja][Ib]);
                    out.D_voigt[a][b] = d_ab;
                    out.D_voigt[b][a] = d_ab;
                }
            }
        }
    } else {
        // Saint Venant-Kirchhoff (SVK): S_V = C_lab * E_V, Psi = 0.5 * E_V . S_V, D_V = C_lab.
        double psi2 = 0.0;
        for (int a = 0; a < 6; ++a) {
            double s = 0.0;
            for (int b = 0; b < 6; ++b) {
                s += mat.c_lab[a][b] * out.E_voigt[b];
            }
            out.S_voigt[a] = s;
            psi2 += out.E_voigt[a] * s;
        }
        out.S_mat = {{
            {out.S_voigt[0], out.S_voigt[5], out.S_voigt[4]},
            {out.S_voigt[5], out.S_voigt[1], out.S_voigt[3]},
            {out.S_voigt[4], out.S_voigt[3], out.S_voigt[2]},
        }};
        out.psi_j_m3 = 0.5 * psi2;
        if (compute_tangent) {
            out.D_voigt = mat.c_lab;
        }
    }

    // 4. First Piola-Kirchhoff stress P = F * S (row-major 9 entries).
    for (int i = 0; i < 3; ++i) {
        for (int J = 0; J < 3; ++J) {
            out.P_row9[static_cast<size_t>(3 * i + J)] =
                F[i][0] * out.S_mat[0][J] +
                F[i][1] * out.S_mat[1][J] +
                F[i][2] * out.S_mat[2][J];
        }
    }
    return std::isfinite(out.psi_j_m3);
}

} // namespace fullmag::fem
