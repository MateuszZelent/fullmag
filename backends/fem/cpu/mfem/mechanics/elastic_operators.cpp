/*
 * FEM CPU elastic operators implementation:
 * MITC6/ANS + EAS-1 on Prism6 (6-pt stiffness, 12-pt magnetoelastic RHS/adjoint),
 * B-bar (P2/P0) on Tet10/Hex8, HRZ lumped mass, Kelvin-Voigt/Rayleigh/ABL/LK damping,
 * Melcher O(omega^2) rotational stiffness & exact discrete variational adjoint.
 */

#include "cpu/mfem/mechanics/elastic_operators.hpp"
#include "core/fem_finite_strain.hpp"
#include "cpu/mfem/mechanics/piezo_operators.hpp"

#include <algorithm>
#include <cmath>
#include <limits>
#include <map>

#if FULLMAG_HAS_MFEM_STACK

namespace fullmag::fem {
namespace {

constexpr double kMu0 = 4.0 * 3.14159265358979323846 * 1e-7;

// Build physical 6 x (3*nd) Voigt strain-displacement matrix B from physical shape gradients dshape_phys (nd x 3).
// Ordering::byVDIM: DOF for scalar node a, component c is (3*a + c).
void build_standard_b_matrix(
    const mfem::DenseMatrix &dshape_phys,
    mfem::DenseMatrix &b_mat)
{
    const int nd = dshape_phys.Height();
    b_mat.SetSize(6, 3 * nd);
    b_mat = 0.0;
    for (int a = 0; a < nd; ++a) {
        const double gx = dshape_phys(a, 0);
        const double gy = dshape_phys(a, 1);
        const double gz = dshape_phys(a, 2);
        const int c0 = 3 * a;
        // Row 0: eps_xx = du_x/dx
        b_mat(0, c0 + 0) = gx;
        // Row 1: eps_yy = du_y/dy
        b_mat(1, c0 + 1) = gy;
        // Row 2: eps_zz = du_z/dz
        b_mat(2, c0 + 2) = gz;
        // Row 3: gamma_yz = du_y/dz + du_z/dy
        b_mat(3, c0 + 1) = gz;
        b_mat(3, c0 + 2) = gy;
        // Row 4: gamma_xz = du_x/dz + du_z/dx
        b_mat(4, c0 + 0) = gz;
        b_mat(4, c0 + 2) = gx;
        // Row 5: gamma_xy = du_x/dy + du_y/dx
        b_mat(5, c0 + 0) = gy;
        b_mat(5, c0 + 1) = gx;
    }
}

// Build 3 x (3*nd) axial rotation matrix B_theta such that theta = 0.5 * curl(u) = B_theta * u_e:
//   theta_0 = 0.5 * (du_z/dy - du_y/dz)
//   theta_1 = 0.5 * (du_x/dz - du_z/dx)
//   theta_2 = 0.5 * (du_y/dx - du_x/dy)
void build_rotation_b_theta(
    const mfem::DenseMatrix &dshape_phys,
    mfem::DenseMatrix &b_theta)
{
    const int nd = dshape_phys.Height();
    b_theta.SetSize(3, 3 * nd);
    b_theta = 0.0;
    for (int a = 0; a < nd; ++a) {
        const double gx = dshape_phys(a, 0);
        const double gy = dshape_phys(a, 1);
        const double gz = dshape_phys(a, 2);
        const int c0 = 3 * a;
        b_theta(0, c0 + 1) = -0.5 * gz;
        b_theta(0, c0 + 2) = +0.5 * gy;
        b_theta(1, c0 + 0) = +0.5 * gz;
        b_theta(1, c0 + 2) = -0.5 * gx;
        b_theta(2, c0 + 0) = -0.5 * gy;
        b_theta(2, c0 + 1) = +0.5 * gx;
    }
}

// Build 3 x (3*nd) Nanson surface-tilt matrix B_s such that s = -P_perp(G^T n0) = B_s * u_e:
//   (B_s)_{k, 3*a + c} = -(P_perp * grad(N_a))_k * n0_c.
void build_shape_tilt_b_s(
    const mfem::DenseMatrix &dshape_phys,
    const Vec3 &n0,
    mfem::DenseMatrix &b_s)
{
    const int nd = dshape_phys.Height();
    b_s.SetSize(3, 3 * nd);
    b_s = 0.0;
    for (int a = 0; a < nd; ++a) {
        const double gx = dshape_phys(a, 0);
        const double gy = dshape_phys(a, 1);
        const double gz = dshape_phys(a, 2);
        const double g_dot_n0 = gx * n0[0] + gy * n0[1] + gz * n0[2];
        const double px = -(gx - g_dot_n0 * n0[0]);
        const double py = -(gy - g_dot_n0 * n0[1]);
        const double pz = -(gz - g_dot_n0 * n0[2]);
        const int c0 = 3 * a;
        for (int c = 0; c < 3; ++c) {
            const double nc = n0[static_cast<size_t>(c)];
            b_s(0, c0 + c) = px * nc;
            b_s(1, c0 + c) = py * nc;
            b_s(2, c0 + c) = pz * nc;
        }
    }
}

// Compute 3x3 displacement gradient G[i][j] = du_i / dx_j at a quadrature point.
Mat3 compute_disp_gradient_3x3(
    const mfem::DenseMatrix &dshape_phys,
    const std::vector<double> &u_loc)
{
    Mat3 g{};
    const int nd = dshape_phys.Height();
    for (int a = 0; a < nd; ++a) {
        const double ux = u_loc[static_cast<size_t>(3 * a + 0)];
        const double uy = u_loc[static_cast<size_t>(3 * a + 1)];
        const double uz = u_loc[static_cast<size_t>(3 * a + 2)];
        const double gx = dshape_phys(a, 0);
        const double gy = dshape_phys(a, 1);
        const double gz = dshape_phys(a, 2);
        g[0][0] += ux * gx; g[0][1] += ux * gy; g[0][2] += ux * gz;
        g[1][0] += uy * gx; g[1][1] += uy * gy; g[1][2] += uy * gz;
        g[2][0] += uz * gx; g[2][1] += uz * gy; g[2][2] += uz * gz;
    }
    return g;
}

void scatter_rectangular_matrix(
    const mfem::Array<int> &row_dofs,
    const mfem::Array<int> &col_dofs,
    const mfem::DenseMatrix &mat_loc,
    mfem::SparseMatrix &target)
{
    const int nr = row_dofs.Size();
    const int nc = col_dofs.Size();
    for (int i = 0; i < nr; ++i) {
        const int gi = (row_dofs[i] >= 0) ? row_dofs[i] : (-1 - row_dofs[i]);
        const double si = (row_dofs[i] >= 0) ? 1.0 : -1.0;
        for (int j = 0; j < nc; ++j) {
            const double val = mat_loc(i, j);
            if (val == 0.0) {
                continue;
            }
            const int gj = (col_dofs[j] >= 0) ? col_dofs[j] : (-1 - col_dofs[j]);
            const double sj = (col_dofs[j] >= 0) ? 1.0 : -1.0;
            target.Add(gi, gj, si * sj * val);
        }
    }
}

// Accumulate Ke += weight * B^T * C * B where B is (6 x n_col) and C is symmetric 6x6.
void accumulate_bt_c_b(
    const mfem::DenseMatrix &b_mat,
    const Mat6 &c_mat,
    double weight,
    mfem::DenseMatrix &ke)
{
    const int ncol = b_mat.Width();
    double cb[6];
    for (int j = 0; j < ncol; ++j) {
        for (int r = 0; r < 6; ++r) {
            double s = 0.0;
            for (int k = 0; k < 6; ++k) {
                s += c_mat[r][k] * b_mat(k, j);
            }
            cb[r] = weight * s;
        }
        for (int i = 0; i <= j; ++i) {
            double s = 0.0;
            for (int r = 0; r < 6; ++r) {
                s += b_mat(r, i) * cb[r];
            }
            ke(i, j) += s;
            if (i != j) {
                ke(j, i) += s;
            }
        }
    }
}

// Push forward covariant symmetric strain tensor e_cov (Voigt: [e_rr, e_ss, e_tt, 2*e_st, 2*e_rt, 2*e_rs])
// to physical Cartesian Voigt strain via E_phys = J^{-T} E_cov J^{-1}.
// inv_j(alpha, i) = d(xi_alpha) / d(x_i).
void covariant_voigt_to_physical_voigt(
    const double e_cov[6],
    const mfem::DenseMatrix &inv_j,
    double e_phys[6])
{
    const double ec[3][3] = {
        {e_cov[0], 0.5 * e_cov[5], 0.5 * e_cov[4]},
        {0.5 * e_cov[5], e_cov[1], 0.5 * e_cov[3]},
        {0.5 * e_cov[4], 0.5 * e_cov[3], e_cov[2]},
    };
    double tmp[3][3] = {};
    for (int a = 0; a < 3; ++a) {
        for (int j = 0; j < 3; ++j) {
            double s = 0.0;
            for (int b = 0; b < 3; ++b) {
                s += ec[a][b] * inv_j(b, j);
            }
            tmp[a][j] = s;
        }
    }
    double ep[3][3] = {};
    for (int i = 0; i < 3; ++i) {
        for (int j = 0; j < 3; ++j) {
            double s = 0.0;
            for (int a = 0; a < 3; ++a) {
                s += inv_j(a, i) * tmp[a][j];
            }
            ep[i][j] = s;
        }
    }
    e_phys[0] = ep[0][0];
    e_phys[1] = ep[1][1];
    e_phys[2] = ep[2][2];
    e_phys[3] = 2.0 * ep[1][2];
    e_phys[4] = 2.0 * ep[0][2];
    e_phys[5] = 2.0 * ep[0][1];
}

std::vector<double> mean_gradient_for_bbar(mfem::ElementTransformation &tr, const mfem::FiniteElement &fe) {
    const int nd = fe.GetDof(), n_el_dofs = 3 * nd;
    const auto &ir = mfem::IntRules.Get(fe.GetGeomType(), 2 * fe.GetOrder());
    mfem::DenseMatrix dshape_ref(nd, 3), dshape_phys(nd, 3);
    // Exact B-bar (P2/P0): cell-averaged dilatation div_bar = (1/V_e) int_e (div u) dV.
    // B_bar_q = B_q + (1/3) * m_vol * (b_div_bar - b_div_q)^T, where m_vol = [1, 1, 1, 0, 0, 0]^T.
    std::vector<double> b_div_bar(static_cast<size_t>(n_el_dofs), 0.0);
    double vol = 0.0;
    for (int q = 0; q < ir.GetNPoints(); ++q) {
        const mfem::IntegrationPoint &ip = ir.IntPoint(q);
        tr.SetIntPoint(&ip);
        fe.CalcDShape(ip, dshape_ref);
        mfem::Mult(dshape_ref, tr.InverseJacobian(), dshape_phys);
        const double w = ip.weight * tr.Weight();
        vol += w;
        for (int a = 0; a < nd; ++a) {
            b_div_bar[static_cast<size_t>(3 * a + 0)] += w * dshape_phys(a, 0);
            b_div_bar[static_cast<size_t>(3 * a + 1)] += w * dshape_phys(a, 1);
            b_div_bar[static_cast<size_t>(3 * a + 2)] += w * dshape_phys(a, 2);
        }
    }
    const double inv_vol = (vol > 0.0) ? (1.0 / vol) : 0.0;
    for (double &v : b_div_bar) {
        v *= inv_vol;
    }

    return b_div_bar;
}

void apply_bbar_mean(const mfem::DenseMatrix &dshape_phys, const std::vector<double> &b_div_bar,
                     mfem::DenseMatrix &b_mat) {
    const int nd = dshape_phys.Height();
    for (int a = 0; a < nd; ++a) {
        for (int c = 0; c < 3; ++c) {
            const int col = 3 * a + c;
            const double delta_div =
                (b_div_bar[static_cast<size_t>(col)] - dshape_phys(a, c)) / 3.0;
            b_mat(0, col) += delta_div;
            b_mat(1, col) += delta_div;
            b_mat(2, col) += delta_div;
        }
    }
}

// Build exact element stiffness matrix for a standard or B-bar (P2/P0) element.
void assemble_element_stiffness_standard_or_bbar(
    mfem::ElementTransformation &tr,
    const mfem::FiniteElement &fe,
    const Mat6 &c_lab,
    bool use_b_bar,
    mfem::DenseMatrix &out_ke)
{
    const int nd = fe.GetDof();
    const int n_el_dofs = 3 * nd;
    out_ke.SetSize(n_el_dofs, n_el_dofs);
    out_ke = 0.0;

    const int order = 2 * fe.GetOrder();
    const mfem::IntegrationRule &ir = mfem::IntRules.Get(fe.GetGeomType(), order);

    mfem::DenseMatrix dshape_ref(nd, 3);
    mfem::DenseMatrix dshape_phys(nd, 3);
    mfem::DenseMatrix b_mat(6, n_el_dofs);

    if (!use_b_bar) {
        for (int q = 0; q < ir.GetNPoints(); ++q) {
            const mfem::IntegrationPoint &ip = ir.IntPoint(q);
            tr.SetIntPoint(&ip);
            fe.CalcDShape(ip, dshape_ref);
            mfem::Mult(dshape_ref, tr.InverseJacobian(), dshape_phys);
            build_standard_b_matrix(dshape_phys, b_mat);
            const double w = ip.weight * tr.Weight();
            accumulate_bt_c_b(b_mat, c_lab, w, out_ke);
        }
        return;
    }

    const auto b_div_bar = mean_gradient_for_bbar(tr, fe);
    for (int q = 0; q < ir.GetNPoints(); ++q) {
        const mfem::IntegrationPoint &ip = ir.IntPoint(q);
        tr.SetIntPoint(&ip);
        fe.CalcDShape(ip, dshape_ref);
        mfem::Mult(dshape_ref, tr.InverseJacobian(), dshape_phys);
        build_standard_b_matrix(dshape_phys, b_mat);
        apply_bbar_mean(dshape_phys, b_div_bar, b_mat);
        const double w = ip.weight * tr.Weight();
        accumulate_bt_c_b(b_mat, c_lab, w, out_ke);
    }
}

void scatter_element_matrix(
    const mfem::Array<int> &vdofs,
    const mfem::DenseMatrix &ke,
    mfem::SparseMatrix &global_mat)
{
    const int n = vdofs.Size();
    for (int i = 0; i < n; ++i) {
        const int gi = (vdofs[i] >= 0) ? vdofs[i] : (-1 - vdofs[i]);
        const double si = (vdofs[i] >= 0) ? 1.0 : -1.0;
        for (int j = 0; j < n; ++j) {
            const int gj = (vdofs[j] >= 0) ? vdofs[j] : (-1 - vdofs[j]);
            const double sj = (vdofs[j] >= 0) ? 1.0 : -1.0;
            const double val = si * sj * ke(i, j);
            if (val != 0.0) {
                global_mat.Add(gi, gj, val);
            }
        }
    }
}

// Build the exact MITC6/ANS + EAS-1 augmented strain-displacement matrices B_aug (6 x 19)
// and physical quadrature weights at the 6 Gauss points of IntRules(PRISM, 2).
// Shared identically between stiffness/KV assembly and KV FDT Langevin noise sampling!
bool build_prism6_mitc6_eas1_quadrature_operators(
    mfem::ElementTransformation &tr,
    const mfem::FiniteElement &fe,
    std::vector<mfem::DenseMatrix> &out_b_aug_pts,
    std::vector<double> &out_weights)
{
    if (fe.GetGeomType() != mfem::Geometry::PRISM || fe.GetDof() != 6) {
        return false;
    }

    const mfem::IntegrationRule &ir = mfem::IntRules.Get(mfem::Geometry::PRISM, 2);
    if (ir.GetNPoints() < 6) {
        return false;
    }

    mfem::IntegrationPoint ip_center;
    ip_center.Set3(1.0 / 3.0, 1.0 / 3.0, 0.5);
    tr.SetIntPoint(&ip_center);
    const double det_j0 = tr.Weight();
    mfem::DenseMatrix inv_j0 = tr.InverseJacobian();
    if (!std::isfinite(det_j0) || !(det_j0 > 0.0)) {
        return false;
    }
    double e_cov_tt_unit[6] = {0.0, 0.0, 1.0, 0.0, 0.0, 0.0};
    double e_phys_tt_unit[6] = {};
    covariant_voigt_to_physical_voigt(e_cov_tt_unit, inv_j0, e_phys_tt_unit);
    double unit_norm = 0.0;
    for (int r = 0; r < 6; ++r) {
        unit_norm += e_phys_tt_unit[r] * e_phys_tt_unit[r];
    }
    unit_norm = std::sqrt(unit_norm);
    if (unit_norm > 0.0) {
        for (int r = 0; r < 6; ++r) {
            e_phys_tt_unit[r] /= unit_norm;
        }
    }

    struct TLevel {
        double t = 0.0;
        std::vector<int> q_indices;
    };
    std::vector<TLevel> levels;
    for (int q = 0; q < ir.GetNPoints(); ++q) {
        const double tq = ir.IntPoint(q).z;
        bool found = false;
        for (auto &lvl : levels) {
            if (std::abs(lvl.t - tq) < 1e-12) {
                lvl.q_indices.push_back(q);
                found = true;
                break;
            }
        }
        if (!found) {
            levels.push_back({tq, {q}});
        }
    }

    out_b_aug_pts.clear();
    out_weights.clear();
    out_b_aug_pts.reserve(static_cast<size_t>(ir.GetNPoints()));
    out_weights.reserve(static_cast<size_t>(ir.GetNPoints()));

    mfem::DenseMatrix dshape_ref(6, 3);
    constexpr double edge_r[3] = {0.5, 0.5, 0.0};
    constexpr double edge_s[3] = {0.0, 0.5, 0.5};
    constexpr double edge_tr[3] = {1.0, -1.0, 0.0};
    constexpr double edge_ts[3] = {0.0, 1.0, -1.0};

    for (const auto &lvl : levels) {
        double q_edge[3][18] = {};
        for (int e = 0; e < 3; ++e) {
            mfem::IntegrationPoint ip_edge;
            ip_edge.Set3(edge_r[e], edge_s[e], lvl.t);
            tr.SetIntPoint(&ip_edge);
            fe.CalcDShape(ip_edge, dshape_ref);
            const mfem::DenseMatrix &jac = tr.Jacobian();
            for (int a = 0; a < 6; ++a) {
                const double nr = dshape_ref(a, 0);
                const double ns = dshape_ref(a, 1);
                const double nt = dshape_ref(a, 2);
                for (int c = 0; c < 3; ++c) {
                    const int col = 3 * a + c;
                    const double gr_c = jac(c, 0);
                    const double gs_c = jac(c, 1);
                    const double gt_c = jac(c, 2);
                    const double gamma_rt = gr_c * nt + gt_c * nr;
                    const double gamma_st = gs_c * nt + gt_c * ns;
                    q_edge[e][col] = edge_tr[e] * gamma_rt + edge_ts[e] * gamma_st;
                }
            }
        }

        double a_ans[18], b_ans[18], c_ans[18];
        for (int col = 0; col < 18; ++col) {
            a_ans[col] = q_edge[0][col];
            b_ans[col] = -q_edge[2][col];
            c_ans[col] = q_edge[0][col] + q_edge[1][col] + q_edge[2][col];
        }

        for (int q : lvl.q_indices) {
            const mfem::IntegrationPoint &ip = ir.IntPoint(q);
            tr.SetIntPoint(&ip);
            fe.CalcDShape(ip, dshape_ref);
            const mfem::DenseMatrix &jac = tr.Jacobian();
            const mfem::DenseMatrix &inv_j = tr.InverseJacobian();
            const double det_j = tr.Weight();

            mfem::DenseMatrix b_aug(6, 19);
            b_aug = 0.0;
            for (int a = 0; a < 6; ++a) {
                const double nr = dshape_ref(a, 0);
                const double ns = dshape_ref(a, 1);
                const double nt = dshape_ref(a, 2);
                for (int c = 0; c < 3; ++c) {
                    const int col = 3 * a + c;
                    const double gr_c = jac(c, 0);
                    const double gs_c = jac(c, 1);
                    const double gt_c = jac(c, 2);
                    double e_cov[6];
                    e_cov[0] = gr_c * nr;
                    e_cov[1] = gs_c * ns;
                    e_cov[2] = gt_c * nt;
                    e_cov[3] = b_ans[col] + ip.x * c_ans[col];
                    e_cov[4] = a_ans[col] - ip.y * c_ans[col];
                    e_cov[5] = gr_c * ns + gs_c * nr;

                    double e_phys[6];
                    covariant_voigt_to_physical_voigt(e_cov, inv_j, e_phys);
                    for (int r = 0; r < 6; ++r) {
                        b_aug(r, col) = e_phys[r];
                    }
                }
            }

            const double eas_scale = (det_j0 / det_j) * (2.0 * ip.z - 1.0);
            for (int r = 0; r < 6; ++r) {
                b_aug(r, 18) = eas_scale * e_phys_tt_unit[r];
            }

            out_b_aug_pts.push_back(std::move(b_aug));
            out_weights.push_back(ip.weight * det_j);
        }
    }
    return true;
}

} // namespace

int FemElasticOperators::magnetoelastic_quadrature_order(
    mfem::Geometry::Type geom,
    int p_m,
    int p_u,
    bool has_fourth_order_ani)
{
    const int mult = has_fourth_order_ani ? 4 : 2;
    if (geom == mfem::Geometry::TETRAHEDRON) {
        return std::max(1, mult * p_m + p_u - 1);
    }
    // PRISM and CUBE (Hex): 2*p_m + p_u (gives order 3 => 6x2 = 12 pts for Prism6!)
    return std::max(1, mult * p_m + p_u);
}

bool FemElasticOperators::compute_prism6_mitc6_eas1_element_stiffness(
    mfem::ElementTransformation &tr,
    const mfem::FiniteElement &fe,
    const Mat6 &c_lab,
    mfem::DenseMatrix &out_ke)
{
    std::vector<mfem::DenseMatrix> b_aug_pts;
    std::vector<double> weights;
    if (!build_prism6_mitc6_eas1_quadrature_operators(tr, fe, b_aug_pts, weights)) {
        return false;
    }

    mfem::DenseMatrix k_aug(19, 19);
    k_aug = 0.0;
    for (size_t q = 0; q < b_aug_pts.size(); ++q) {
        accumulate_bt_c_b(b_aug_pts[q], c_lab, weights[q], k_aug);
    }

    // Static Schur condensation of the scalar EAS-1 internal mode alpha_e:
    // K_cond = K_uu - (1 / K_aa) * K_ua * K_au
    const double k_aa = k_aug(18, 18);
    if (!std::isfinite(k_aa) || !(k_aa > 0.0)) {
        return false;
    }
    const double inv_kaa = 1.0 / k_aa;
    out_ke.SetSize(18, 18);
    for (int i = 0; i < 18; ++i) {
        for (int j = 0; j < 18; ++j) {
            out_ke(i, j) = k_aug(i, j) - inv_kaa * k_aug(i, 18) * k_aug(18, j);
        }
    }
    // Enforce exact floating-point symmetry.
    for (int i = 0; i < 18; ++i) {
        for (int j = i + 1; j < 18; ++j) {
            const double s = 0.5 * (out_ke(i, j) + out_ke(j, i));
            out_ke(i, j) = out_ke(j, i) = s;
        }
    }
    return true;
}

bool FemElasticOperators::element_uses_mitc6_eas1(mfem::Geometry::Type geom) const noexcept {
    if (use_taylor_hood_p2_p1_ || has_any_green_lagrange_) {
        return false;
    }
    return use_mitc6_ans_eas_ && mesh_space_ != nullptr && mesh_space_->fe_order == 1 &&
           geom == mfem::Geometry::PRISM;
}

bool FemElasticOperators::element_uses_b_bar(
    mfem::Geometry::Type geom,
    const ElasticRegionMaterial &mat) const noexcept
{
    if (use_taylor_hood_p2_p1_ || mat.is_green_lagrange()) {
        return false;
    }
    if (mat.nu_eff > 0.45 && mat.nu_eff < 0.499) {
        if (geom == mfem::Geometry::TETRAHEDRON && mesh_space_ != nullptr && mesh_space_->fe_order == 2) {
            return true;
        }
        if (geom == mfem::Geometry::CUBE) {
            return true;
        }
    }
    if (use_b_bar_sri_) {
        if ((geom == mfem::Geometry::TETRAHEDRON && mesh_space_ != nullptr && mesh_space_->fe_order == 2) ||
            geom == mfem::Geometry::CUBE) {
            return true;
        }
    }
    return false;
}

std::vector<double> FemElasticOperators::bbar_mean_gradient(int e) const {
    const auto &fe = *u_fespace_->GetFE(e);
    const auto *mat = material_for_element(e);
    if (!mat || !element_uses_b_bar(fe.GetGeomType(), *mat)) return {};
    return mean_gradient_for_bbar(*mesh_space_->submesh->GetElementTransformation(e), fe);
}

const ElasticRegionMaterial *FemElasticOperators::material_for_element(int elem_idx) const {
    if (!mesh_space_ || !mesh_space_->submesh || elem_idx < 0 ||
        elem_idx >= mesh_space_->submesh->GetNE()) {
        return nullptr;
    }
    const uint32_t marker = static_cast<uint32_t>(mesh_space_->submesh->GetAttribute(elem_idx));
    auto it = materials_by_marker_.find(marker);
    if (it == materials_by_marker_.end()) {
        return nullptr;
    }
    return &it->second;
}

double FemElasticOperators::evaluate_sponge_abl_eta(
    int elem_idx,
    const Vec3 &x_phys,
    const ElasticRegionMaterial &mat) const noexcept
{
    if (!mesh_space_) {
        return 0.0;
    }
    const uint32_t marker = static_cast<uint32_t>(mesh_space_->submesh->GetAttribute(elem_idx));
    auto it_min = mesh_space_->region_bbox_min.find(marker);
    auto it_max = mesh_space_->region_bbox_max.find(marker);
    const Vec3 rmin = (it_min != mesh_space_->region_bbox_min.end())
        ? it_min->second
        : mesh_space_->mech_bbox_min;
    const Vec3 rmax = (it_max != mesh_space_->region_bbox_max.end())
        ? it_max->second
        : mesh_space_->mech_bbox_max;

    const auto eval_weight = [](double s, uint32_t profile_kind, double legacy_exponent) -> double {
        s = std::clamp(s, 0.0, 1.0);
        switch (profile_kind) {
            case FULLMAG_FEM_SPONGE_ABL_PROFILE_V1_LINEAR:
                return s;
            case FULLMAG_FEM_SPONGE_ABL_PROFILE_V1_QUADRATIC:
                return s * s;
            case FULLMAG_FEM_SPONGE_ABL_PROFILE_V1_SMOOTHERSTEP:
                return s * s * s * (s * (s * 6.0 - 15.0) + 10.0);
            case FULLMAG_FEM_SPONGE_ABL_PROFILE_V1_LOGARITHMIC:
                return std::log1p(9.0 * s) / std::log(10.0);
            case FULLMAG_FEM_SPONGE_ABL_PROFILE_V1_TANH:
                return (1.0 + std::tanh(4.0 * s - 2.0) / std::tanh(2.0)) / 2.0;
            default:
                return std::pow(s, legacy_exponent);
        }
    };
    auto eval_profile = [&](double eta_max, double thickness, double ramp_width,
                            uint32_t profile_kind, double legacy_exponent,
                            uint32_t face_mask, const Vec3 &bmin, const Vec3 &bmax) -> double {
        if (eta_max <= 0.0 || thickness <= 0.0 || face_mask == 0u) {
            return 0.0;
        }
        const double ramp = (ramp_width > 0.0 && std::isfinite(ramp_width)) ? ramp_width : thickness;
        double max_weight = 0.0;
        for (int f = 0; f < 6; ++f) {
            if ((face_mask & (1u << f)) == 0u) {
                continue;
            }
            const int axis = f / 2;
            const bool is_max = (f % 2) == 1;
            const double dist_from_face = is_max ? (bmax[axis] - x_phys[axis]) : (x_phys[axis] - bmin[axis]);
            if (dist_from_face < thickness) {
                const double s = std::clamp((thickness - dist_from_face) / ramp, 0.0, 1.0);
                max_weight = std::max(max_weight, eval_weight(s, profile_kind, legacy_exponent));
            }
        }
        return eta_max * max_weight;
    };

    double eta_sum = 0.0;
    if (mat.has_sponge_abl) {
        eta_sum += eval_profile(
            mat.abl_eta_max_per_s, mat.abl_thickness_m, mat.abl_thickness_m,
            UINT32_MAX, mat.abl_exponent, mat.abl_face_mask, rmin, rmax);
    }
    for (const auto &prof : mat.sponge_abls) {
        const Vec3 &bmin = prof.use_global_bbox ? mesh_space_->mech_bbox_min : rmin;
        const Vec3 &bmax = prof.use_global_bbox ? mesh_space_->mech_bbox_max : rmax;
        eta_sum += eval_profile(
            prof.eta_max_per_s, prof.thickness_m, prof.ramp_width_m,
            prof.profile_kind, prof.exponent, prof.face_mask, bmin, bmax);
    }
    return eta_sum;
}

bool FemElasticOperators::has_spatial_anisotropy_fields() const noexcept {
    return (spatial_mag_.ku1_node != nullptr && spatial_mag_.ku1_node_len > 0u) ||
           (spatial_mag_.ku2_node != nullptr && spatial_mag_.ku2_node_len > 0u) ||
           (spatial_mag_.kc1_node != nullptr && spatial_mag_.kc1_node_len > 0u) ||
           (spatial_mag_.kc2_node != nullptr && spatial_mag_.kc2_node_len > 0u) ||
           (spatial_mag_.kc3_node != nullptr && spatial_mag_.kc3_node_len > 0u) ||
           (spatial_mag_.ea_x_node != nullptr && spatial_mag_.ea_y_node != nullptr &&
            spatial_mag_.ea_z_node != nullptr && spatial_mag_.ea_node_len > 0u);
}

bool FemElasticOperators::rotation_active(const ElasticRegionMaterial &mat) const noexcept {
    return mat.include_lattice_rotation && (mat.ku1_j_m3 != 0.0 || mat.ku2_j_m3 != 0.0 ||
        mat.has_cubic_anisotropy() || has_spatial_anisotropy_fields());
}

bool FemElasticOperators::shape_rotation_active(const ElasticRegionMaterial &mat) const noexcept {
    return mat.is_ferromagnet && mat.include_shape_rotation &&
           (mat.ms_a_m > 0.0 ||
            (spatial_mag_.ms_node != nullptr && spatial_mag_.ms_node_len > 0u) ||
            (spatial_mag_.ms_elem != nullptr && spatial_mag_.ms_elem_len > 0u));
}

bool FemElasticOperators::barnett_active(const ElasticRegionMaterial &mat) const noexcept {
    return mat.is_ferromagnet && mat.include_barnett_gyromagnetic &&
           mat.gamma0_m_a_s > 0.0 &&
           (mat.ms_a_m > 0.0 ||
            (spatial_mag_.ms_node != nullptr && spatial_mag_.ms_node_len > 0u) ||
            (spatial_mag_.ms_elem != nullptr && spatial_mag_.ms_elem_len > 0u)) &&
           (mat.alpha_llg > 0.0 ||
            (spatial_mag_.alpha_node != nullptr && spatial_mag_.alpha_node_len > 0u));
}

int FemElasticOperators::coupling_quadrature_order(const mfem::FiniteElement &fe,
    const ElasticRegionMaterial &mat) const {
    if (mat.is_green_lagrange() && !mat.is_ferromagnet) {
        return (fe.GetGeomType() == mfem::Geometry::TETRAHEDRON && fe.GetOrder() == 1)
            ? 1
            : (2 * fe.GetOrder() + 2);
    }
    const int gl_min_order = mat.is_green_lagrange()
        ? ((fe.GetGeomType() == mfem::Geometry::TETRAHEDRON && fe.GetOrder() == 1)
               ? 1
               : (2 * fe.GetOrder() + 2))
        : 0;
    if (mat.include_lattice_rotation) {
        const bool eighth_order = mat.kc3_j_m3 != 0.0 || spatial_mag_.kc3_node_len > 0;
        const bool sixth_order = mat.kc2_j_m3 != 0.0 || spatial_mag_.kc2_node_len > 0;
        if (eighth_order || sixth_order) {
            return std::max(gl_min_order, (eighth_order ? 8 : 6) + 2 * fe.GetOrder() + int(has_spatial_anisotropy_fields()));
        }
    }
    const bool fourth_order = mat.include_lattice_rotation && (mat.ku2_j_m3 != 0.0 ||
        mat.kc1_j_m3 != 0.0 || (spatial_mag_.ku2_node && spatial_mag_.ku2_node_len > 0) ||
        (spatial_mag_.kc1_node && spatial_mag_.kc1_node_len > 0));
    const int form_order = magnetoelastic_quadrature_order(fe.GetGeomType(), 1, fe.GetOrder(), fourth_order);
    const bool has_ms_node = (spatial_mag_.ms_node != nullptr && spatial_mag_.ms_node_len > 0u);
    const int shape_ms_extra = (shape_rotation_active(mat) && has_ms_node) ? 2 : 0;
    if (fe.GetGeomType() != mfem::Geometry::TETRAHEDRON) {
        return std::max(gl_min_order, form_order + ((rotation_active(mat) || shape_rotation_active(mat)) ? fe.GetOrder() : 0) +
               shape_ms_extra);
    }
    // The affine tetrahedral weak form uses one displacement gradient. Nodal
    // density and stress carry an additional linear vertex test function.
    // Quadratic Melcher and Nanson shape-rotation energies also contain a second displacement gradient.
    return std::max(gl_min_order, form_order + 1 + ((rotation_active(mat) || shape_rotation_active(mat))
        ? fe.GetOrder() - 1 + static_cast<int>(has_spatial_anisotropy_fields()) : 0) + shape_ms_extra);
}

void FemElasticOperators::rebuild_lumped_magnetic_weights() {
    if (!mesh_space_ || !m_linear_fec_) return;
    auto &parent = *mesh_space_->owned_parent_mesh;
    magnetic_volumes_.assign(mesh_space_->n_parent_vertices, 0.0);
    magnetic_moments_.assign(mesh_space_->n_parent_vertices, 0.0);
    mfem::Array<int> vertices;
    mfem::Vector shape;
    auto add_element = [&](uint32_t pe, double material_ms) {
        const auto geometry = parent.GetElementGeometry(pe);
        const auto &fe = *m_linear_fec_->FiniteElementForGeometry(geometry);
        auto &tr = *parent.GetElementTransformation(pe);
        parent.GetElementVertices(pe, vertices);
        shape.SetSize(vertices.Size());
        const auto &ir = mfem::IntRules.Get(geometry, fe.GetOrder() + tr.OrderW());
        for (int q = 0; q < ir.GetNPoints(); ++q) {
            const auto &ip = ir.IntPoint(q);
            tr.SetIntPoint(&ip);
            fe.CalcShape(ip, shape);
            const double w = ip.weight * tr.Weight();
            for (int a = 0; a < vertices.Size(); ++a) {
                const int v = vertices[a];
                double ms = material_ms;
                if (spatial_mag_.ms_elem && pe < spatial_mag_.ms_elem_len) ms = spatial_mag_.ms_elem[pe];
                else if (spatial_mag_.ms_node && spatial_mag_.ms_node_len == mesh_space_->n_parent_vertices) ms = spatial_mag_.ms_node[v];
                const double wa = w * shape(a);
                magnetic_volumes_[v] += wa;
                magnetic_moments_[v] += wa * ms;
            }
        }
    };
    for (int e = 0; e < mesh_space_->submesh->GetNE(); ++e) {
        const auto *mat = material_for_element(e);
        if (mat && mat->is_ferromagnet) add_element(mesh_space_->mech_elem_to_parent[e], mat->ms_a_m);
    }
    for (uint32_t pe : mesh_space_->magnetic_only_parent_elements) add_element(pe, spatial_mag_.uniform_parent_ms);
}

double FemElasticOperators::inverse_magnetic_weight(uint32_t v, const std::vector<double> &parent_volumes) const noexcept {
    if (!(magnetic_moments_[v] > 0.0 && magnetic_volumes_[v] > 0.0)) return 0.0;
    const double volume = parent_volumes.size() == magnetic_volumes_.size() ? parent_volumes[v] : magnetic_volumes_[v];
    const double effective_ms = magnetic_moments_[v] / magnetic_volumes_[v];
    return volume > 0.0 ? 1.0 / (kMu0 * effective_ms * volume) : 0.0;
}

void FemElasticOperators::set_spatial_magnetic_fields(const SpatialMagneticFieldViews &views) {
    spatial_mag_ = views;
    rebuild_lumped_magnetic_weights();
    has_any_melcher_rotation_ = false;
    has_any_shape_rotation_ = false;
    has_any_barnett_ = false;
    for (const auto &kv : materials_by_marker_) {
        if (kv.second.is_ferromagnet && rotation_active(kv.second)) {
            has_any_melcher_rotation_ = true;
        }
        if (shape_rotation_active(kv.second)) {
            has_any_shape_rotation_ = true;
        }
        if (barnett_active(kv.second)) {
            has_any_barnett_ = true;
        }
    }
    has_any_rotation_ = has_any_melcher_rotation_ || has_any_shape_rotation_;
}

ElasticRegionMaterial FemElasticOperators::resolve_local_material_at_qp(
    int elem_idx,
    const mfem::Array<int> &elem_verts,
    const mfem::Vector &m_shape,
    const ElasticRegionMaterial &base_mat) const noexcept
{
    ElasticRegionMaterial local = base_mat;
    if (!mesh_space_ || !base_mat.is_ferromagnet) {
        return local;
    }
    const uint32_t n_parent = mesh_space_->n_parent_vertices;
    const int nv = elem_verts.Size();
    if (spatial_mag_.ms_elem != nullptr && elem_idx >= 0 &&
        static_cast<size_t>(elem_idx) < mesh_space_->mech_elem_to_parent.size()) {
        const uint32_t pe = mesh_space_->mech_elem_to_parent[static_cast<size_t>(elem_idx)];
        if (pe < spatial_mag_.ms_elem_len) {
            local.ms_a_m = spatial_mag_.ms_elem[pe];
        }
    } else if (spatial_mag_.ms_node != nullptr && spatial_mag_.ms_node_len == n_parent) {
        double ms_q = 0.0;
        for (int a = 0; a < nv; ++a) {
            const uint32_t pv = mesh_space_->mech_vertex_to_parent[static_cast<size_t>(elem_verts[a])];
            ms_q += m_shape(a) * spatial_mag_.ms_node[pv];
        }
        local.ms_a_m = ms_q;
    }
    auto interpolate = [&](const double *field, uint32_t size, double fallback) {
        if (!field || size != n_parent) return fallback;
        double value = 0.0;
        for (int a = 0; a < nv; ++a) {
            const auto parent = mesh_space_->mech_vertex_to_parent[static_cast<size_t>(elem_verts[a])];
            value += m_shape(a) * field[parent];
        }
        return value;
    };
    local.ku1_j_m3 = interpolate(spatial_mag_.ku1_node, spatial_mag_.ku1_node_len, local.ku1_j_m3);
    local.ku2_j_m3 = interpolate(spatial_mag_.ku2_node, spatial_mag_.ku2_node_len, local.ku2_j_m3);
    local.kc1_j_m3 = interpolate(spatial_mag_.kc1_node, spatial_mag_.kc1_node_len, local.kc1_j_m3);
    local.kc2_j_m3 = interpolate(spatial_mag_.kc2_node, spatial_mag_.kc2_node_len, local.kc2_j_m3);
    local.kc3_j_m3 = interpolate(spatial_mag_.kc3_node, spatial_mag_.kc3_node_len, local.kc3_j_m3);
    local.alpha_llg = interpolate(spatial_mag_.alpha_node, spatial_mag_.alpha_node_len, local.alpha_llg);
    if (spatial_mag_.ea_x_node != nullptr && spatial_mag_.ea_y_node != nullptr &&
        spatial_mag_.ea_z_node != nullptr && spatial_mag_.ea_node_len == n_parent) {
        Vec3 ea{0.0, 0.0, 0.0};
        for (int a = 0; a < nv; ++a) {
            const uint32_t pv = mesh_space_->mech_vertex_to_parent[static_cast<size_t>(elem_verts[a])];
            const double w = m_shape(a);
            ea[0] += w * spatial_mag_.ea_x_node[pv];
            ea[1] += w * spatial_mag_.ea_y_node[pv];
            ea[2] += w * spatial_mag_.ea_z_node[pv];
        }
        const double norm = std::sqrt(ea[0] * ea[0] + ea[1] * ea[1] + ea[2] * ea[2]);
        if (norm > 1e-12) {
            local.easy_axis_lab = {ea[0] / norm, ea[1] / norm, ea[2] / norm};
        }
    }
    return local;
}

bool FemElasticOperators::uses_projected_kv_noise(int elem) const {
    const auto *mat = material_for_element(elem);
    if (!mat || !mat->has_kelvin_voigt) return false;
    const auto geom = u_fespace_->GetFE(elem)->GetGeomType();
    return element_uses_mitc6_eas1(geom) || element_uses_b_bar(geom, *mat);
}

bool FemElasticOperators::visit_kv_noise_strains(
    int elem_idx, const std::function<void(const mfem::DenseMatrix &, double)> &visit) const
{
    if (!u_fespace_ || !mesh_space_ || !mesh_space_->submesh) {
        return false;
    }
    const ElasticRegionMaterial *mat = material_for_element(elem_idx);
    if (mat == nullptr || !mat->has_kelvin_voigt) {
        return false;
    }
    mfem::Mesh &sub = *mesh_space_->submesh;
    const mfem::FiniteElement &fe = *u_fespace_->GetFE(elem_idx);
    mfem::ElementTransformation &tr = *sub.GetElementTransformation(elem_idx);

    const int nd = fe.GetDof();
    const int n_el_dofs = 3 * nd;
    const mfem::Geometry::Type geom = fe.GetGeomType();

    const bool do_mitc6 = element_uses_mitc6_eas1(geom);
    const bool do_bbar = !do_mitc6 && element_uses_b_bar(geom, *mat);

    if (do_mitc6) {
        std::vector<mfem::DenseMatrix> b_aug_pts;
        std::vector<double> weights;
        if (build_prism6_mitc6_eas1_quadrature_operators(tr, fe, b_aug_pts, weights)) {
            // Compute K_eta_aug(i, 18) and K_eta_aug(18, 18) matching assemble_base_matrices!
            double k_u_a[18] = {};
            double k_a_a = 0.0;
            for (size_t q = 0; q < b_aug_pts.size(); ++q) {
                const mfem::DenseMatrix &b_aug = b_aug_pts[q];
                const double w = weights[q];
                double eta_b18[6] = {};
                for (int r = 0; r < 6; ++r) {
                    double s = 0.0;
                    for (int k = 0; k < 6; ++k) {
                        s += mat->eta_lab[r][k] * b_aug(k, 18);
                    }
                    eta_b18[r] = w * s;
                }
                for (int i = 0; i < 18; ++i) {
                    double s = 0.0;
                    for (int r = 0; r < 6; ++r) {
                        s += b_aug(r, i) * eta_b18[r];
                    }
                    k_u_a[i] += s;
                }
                for (int r = 0; r < 6; ++r) {
                    k_a_a += b_aug(r, 18) * eta_b18[r];
                }
            }
            if (std::isfinite(k_a_a) && k_a_a > 0.0) {
                mfem::DenseMatrix effective(6, 18);
                for (size_t q = 0; q < b_aug_pts.size(); ++q) {
                    const auto &augmented = b_aug_pts[q];
                    for (int i = 0; i < 18; ++i) {
                        for (int row = 0; row < 6; ++row) {
                            effective(row, i) = augmented(row, i) - augmented(row, 18) * (k_u_a[i] / k_a_a);
                        }
                    }
                    visit(effective, weights[q]);
                }
                return true;
            }
            // If k_a_a <= 0, assemble_base_matrices fell back to standard B (non-bbar) below!
        }
    }

    const int order = 2 * fe.GetOrder();
    const mfem::IntegrationRule &ir = mfem::IntRules.Get(geom, order);
    mfem::DenseMatrix dshape_ref(nd, 3);
    mfem::DenseMatrix dshape_phys(nd, 3);
    mfem::DenseMatrix b_mat(6, n_el_dofs);

    std::vector<double> b_div_bar;
    if (do_bbar) {
        b_div_bar.assign(static_cast<size_t>(n_el_dofs), 0.0);
        double vol = 0.0;
        for (int q = 0; q < ir.GetNPoints(); ++q) {
            const mfem::IntegrationPoint &ip = ir.IntPoint(q);
            tr.SetIntPoint(&ip);
            fe.CalcDShape(ip, dshape_ref);
            mfem::Mult(dshape_ref, tr.InverseJacobian(), dshape_phys);
            const double w = ip.weight * tr.Weight();
            vol += w;
            for (int a = 0; a < nd; ++a) {
                b_div_bar[static_cast<size_t>(3 * a + 0)] += w * dshape_phys(a, 0);
                b_div_bar[static_cast<size_t>(3 * a + 1)] += w * dshape_phys(a, 1);
                b_div_bar[static_cast<size_t>(3 * a + 2)] += w * dshape_phys(a, 2);
            }
        }
        const double inv_vol = (vol > 0.0) ? (1.0 / vol) : 0.0;
        for (double &v : b_div_bar) {
            v *= inv_vol;
        }
    }

    for (int q = 0; q < ir.GetNPoints(); ++q) {
        const mfem::IntegrationPoint &ip = ir.IntPoint(q);
        tr.SetIntPoint(&ip);
        fe.CalcDShape(ip, dshape_ref);
        mfem::Mult(dshape_ref, tr.InverseJacobian(), dshape_phys);
        build_standard_b_matrix(dshape_phys, b_mat);
        if (do_bbar) {
            for (int a = 0; a < nd; ++a) {
                for (int c = 0; c < 3; ++c) {
                    const int col = 3 * a + c;
                    const double delta_div =
                        (b_div_bar[static_cast<size_t>(col)] - dshape_phys(a, c)) / 3.0;
                    b_mat(0, col) += delta_div;
                    b_mat(1, col) += delta_div;
                    b_mat(2, col) += delta_div;
                }
            }
        }
        const double w = ip.weight * tr.Weight();
        visit(b_mat, w);
    }
    return true;
}

bool FemElasticOperators::sample_element_kv_fdt_force(
    int elem_idx,
    const Mat6 &l_eta,
    double sqrt_2kbt_over_dt,
    const std::function<double()> &sample_standard_normal,
    mfem::Array<int> &out_vdofs,
    std::vector<double> &out_fe_loc) const
{
    if (!u_fespace_) return false;
    get_element_interleaved_vdofs(*u_fespace_, elem_idx, out_vdofs);
    out_fe_loc.assign(static_cast<size_t>(out_vdofs.Size()), 0.0);
    return visit_kv_noise_strains(elem_idx, [&](const mfem::DenseMatrix &b_mat, double w) {
        const double scale = sqrt_2kbt_over_dt * std::sqrt(w);
        double xi[6];
        for (int r = 0; r < 6; ++r) {
            xi[r] = sample_standard_normal();
        }
        double s_vec[6];
        for (int r = 0; r < 6; ++r) {
            double s = 0.0;
            for (int k = 0; k < 6; ++k) {
                s += l_eta[r][k] * xi[k];
            }
            s_vec[r] = scale * s;
        }
        for (int i = 0; i < b_mat.Width(); ++i) {
            double dot = 0.0;
            for (int r = 0; r < 6; ++r) {
                dot += b_mat(r, i) * s_vec[r];
            }
            out_fe_loc[static_cast<size_t>(i)] -= dot;
        }
    });
}

bool FemElasticOperators::initialize(
    const MechanicalSubMeshSpace &mesh_space,
    const std::vector<ElasticRegionMaterial> &materials,
    const MechanicalConstraintSet &constraints,
    bool use_mitc6_ans_eas,
    bool use_b_bar_sri,
    std::string &error,
    bool use_taylor_hood_p2_p1)
{
    error.clear();
    if (!mesh_space.submesh) {
        error = "FemElasticOperators::initialize requires a built MechanicalSubMeshSpace";
        return false;
    }
    if (use_taylor_hood_p2_p1 && mesh_space.fe_order != 2) {
        error =
            "taylor_hood_requires_quadratic_displacement_order_2: mixed Taylor-Hood [H1(P2)]^3 x "
            "H1(P1^cont) requires displacement fe_order == 2";
        return false;
    }
    mesh_space_ = &mesh_space;
    constraints_ = constraints;
    use_taylor_hood_p2_p1_ = use_taylor_hood_p2_p1;
    use_mitc6_ans_eas_ = use_taylor_hood_p2_p1 ? false : use_mitc6_ans_eas;
    use_b_bar_sri_ = use_taylor_hood_p2_p1 ? false : use_b_bar_sri;
    materials_by_marker_.clear();
    has_any_rotation_ = false;
    has_any_melcher_rotation_ = false;
    has_any_shape_rotation_ = false;
    has_any_barnett_ = false;
    has_any_green_lagrange_ = false;

    for (const auto &mat : materials) {
        ElasticRegionMaterial copy = mat;
        if (copy.is_green_lagrange()) {
            has_any_green_lagrange_ = true;
            if (copy.constitutive_model == FULLMAG_FEM_CONSTITUTIVE_NEO_HOOKEAN) {
                double lam_iso = 0.0, mu_iso = 0.0;
                if (!check_isotropic_voigt_stiffness(copy.c_lab, lam_iso, mu_iso)) {
                    error = "neo_hookean_requires_isotropic_stiffness: compressible Neo-Hookean "
                            "constitutive model requires isotropic stiffness matrix";
                    return false;
                }
                copy.lambda_eff_pa = lam_iso;
                copy.mu_eff_pa = mu_iso;
            }
        }
        if (!copy.has_volumetric_split) {
            copy.has_volumetric_split = compute_volumetric_deviatoric_split(
                copy.c_lab, copy.mu_eff_pa, copy.lambda_split_pa, copy.c_red_lab);
        }
        materials_by_marker_[copy.element_marker] = copy;
        if (copy.is_ferromagnet && copy.include_lattice_rotation &&
            (copy.ku1_j_m3 != 0.0 || copy.ku2_j_m3 != 0.0 || copy.has_cubic_anisotropy())) {
            has_any_melcher_rotation_ = true;
        }
        if (shape_rotation_active(copy)) {
            has_any_shape_rotation_ = true;
        }
        if (barnett_active(copy)) {
            has_any_barnett_ = true;
        }
    }
    if (has_any_green_lagrange_ && use_taylor_hood_p2_p1_) {
        error = "green_lagrange_incompressible_mixed_up_unsupported: Green-Lagrange finite-strain "
                "kinematics cannot be combined with mixed u-p Taylor-Hood";
        return false;
    }
    if (has_any_green_lagrange_) {
        use_mitc6_ans_eas_ = false;
        use_b_bar_sri_ = false;
    }
    has_any_rotation_ = has_any_melcher_rotation_ || has_any_shape_rotation_;

    // Validate Poisson ratio locking guards for every mechanical element BEFORE assembly.
    for (int e = 0; e < mesh_space_->submesh->GetNE(); ++e) {
        const ElasticRegionMaterial *mat = material_for_element(e);
        if (mat == nullptr) {
            error = "FemElasticOperators: submesh element has no matching ElasticRegionMaterial";
            return false;
        }
        if (use_taylor_hood_p2_p1_ &&
            (!mat->has_volumetric_split || !(mat->lambda_split_pa > 0.0) || !std::isfinite(mat->lambda_split_pa))) {
            error = "FemElasticOperators: Taylor-Hood requires valid positive volumetric-deviatoric split";
            return false;
        }
        const mfem::Geometry::Type geom = mesh_space_->submesh->GetElementGeometry(e);
        if (geom == mfem::Geometry::TETRAHEDRON) {
            if (!use_taylor_hood_p2_p1_ && mat->nu_eff >= 0.499 - 1e-12) {
                error =
                    "incompressible_taylor_hood_deferred_to_v2_1: tetrahedral element with nu_eff >= 0.499 "
                    "requires mixed u-p Taylor-Hood (use_taylor_hood_p2_p1=true)";
                return false;
            }
            if (mesh_space_->fe_order == 1 && mat->nu_eff >= 0.48 - 1e-12) {
                error =
                    "tet4_volumetric_locking_blocked_for_nu_ge_0_48: linear Tet4 with nu_eff >= 0.48 "
                    "is blocked due to volumetric locking; use Tet10 (order=2) with B-bar or Taylor-Hood";
                return false;
            }
        }
    }

    fec_ = std::make_unique<mfem::H1_FECollection>(mesh_space_->fe_order, 3);
    // Ordering::byVDIM: [ux, uy, uz] contiguous per node (required by HypreBoomerAMG::SetElasticityOptions!).
    u_fespace_ = std::make_unique<mfem::FiniteElementSpace>(
        mesh_space_->submesh.get(), fec_.get(), 3, mfem::Ordering::byVDIM);
    m_linear_fec_ = std::make_unique<mfem::H1_FECollection>(1, 3);
    if (use_taylor_hood_p2_p1_) {
        p_fespace_ = std::make_unique<mfem::FiniteElementSpace>(
            mesh_space_->submesh.get(), m_linear_fec_.get(), 1);
    } else {
        p_fespace_.reset();
    }
    b_pu_mat_.reset();
    c_pp_mat_.reset();
    k_if_mat_.reset();
    split_interface_dof_count_ = mesh_space_->count_split_interface_vdofs(*u_fespace_);
    rebuild_lumped_magnetic_weights();
    return true;
}

bool FemElasticOperators::assemble_base_matrices(std::string &error) {
    error.clear();
    if (!u_fespace_ || !mesh_space_ || !mesh_space_->submesh) {
        error = "FemElasticOperators::assemble_base_matrices called before initialize()";
        return false;
    }

    const int n_vdofs = u_fespace_->GetVSize();
    mass_mat_ = std::make_unique<mfem::SparseMatrix>(n_vdofs, n_vdofs);
    stiff_mat_ = std::make_unique<mfem::SparseMatrix>(n_vdofs, n_vdofs);
    damp_mat_ = std::make_unique<mfem::SparseMatrix>(n_vdofs, n_vdofs);
    lumped_mass_.SetSize(n_vdofs);
    lumped_mass_ = 0.0;
    lumped_damping_.SetSize(n_vdofs);
    lumped_damping_ = 0.0;

    if (use_taylor_hood_p2_p1_) {
        if (!p_fespace_) {
            error = "FemElasticOperators: Taylor-Hood p_fespace_ not initialized";
            return false;
        }
        const int n_p = p_fespace_->GetNDofs();
        b_pu_mat_ = std::make_unique<mfem::SparseMatrix>(n_p, n_vdofs);
        c_pp_mat_ = std::make_unique<mfem::SparseMatrix>(n_p, n_p);
    } else {
        b_pu_mat_.reset();
        c_pp_mat_.reset();
    }

    mfem::Mesh &sub = *mesh_space_->submesh;
    mfem::Array<int> vdofs;
    mfem::Array<int> p_dofs;
    mfem::Array<int> elem_verts;
    mfem::Vector shape;
    mfem::Vector p_shape;
    mfem::Vector m_shape_b;
    mfem::DenseMatrix dshape_ref;
    mfem::DenseMatrix dshape_phys;
    mfem::DenseMatrix b_theta;
    mfem::DenseMatrix ke;
    mfem::DenseMatrix de_kv;
    mfem::DenseMatrix me;
    mfem::DenseMatrix de_mass;
    mfem::DenseMatrix be_pu;
    mfem::DenseMatrix ce_pp;
    mfem::DenseMatrix de_barnett;
    mfem::Vector x_phys(3);
    double total_mech_vol = 0.0;
    double weighted_mu_sum = 0.0;

    for (int e = 0; e < sub.GetNE(); ++e) {
        const ElasticRegionMaterial *mat = material_for_element(e);
        if (mat == nullptr) {
            error = "FemElasticOperators: missing material during base matrix assembly";
            return false;
        }
        const mfem::FiniteElement &fe = *u_fespace_->GetFE(e);
        mfem::ElementTransformation &tr = *sub.GetElementTransformation(e);
        get_element_interleaved_vdofs(*u_fespace_, e, vdofs);
        const int nd = fe.GetDof();
        const int n_el_dofs = 3 * nd;
        const mfem::Geometry::Type geom = fe.GetGeomType();

        // 1. Consistent mass M_e, mass-proportional + SpongeAbl damping D_mass_e,
        //    and lumped mass M_L (row-sum for p=1, positive HRZ scaling for p=2!).
        me.SetSize(n_el_dofs, n_el_dofs);
        me = 0.0;
        de_mass.SetSize(n_el_dofs, n_el_dofs);
        de_mass = 0.0;
        shape.SetSize(nd);

        const mfem::IntegrationRule &ir_mass = mfem::IntRules.Get(geom, 2 * fe.GetOrder());
        double elem_mass_total = 0.0;
        double elem_damp_total = 0.0;
        for (int q = 0; q < ir_mass.GetNPoints(); ++q) {
            const mfem::IntegrationPoint &ip = ir_mass.IntPoint(q);
            tr.SetIntPoint(&ip);
            fe.CalcShape(ip, shape);
            const double w_vol = ip.weight * tr.Weight();
            const double w_rho = w_vol * mat->density_kg_m3;
            elem_mass_total += w_rho;

            double eta_total = mat->eta_m_per_s;
            if (mat->has_sponge_abl || !mat->sponge_abls.empty()) {
                tr.Transform(ip, x_phys);
                eta_total += evaluate_sponge_abl_eta(
                    e, {x_phys(0), x_phys(1), x_phys(2)}, *mat);
            }
            const double w_damp = w_rho * eta_total;
            elem_damp_total += w_damp;

            for (int a = 0; a < nd; ++a) {
                for (int b = 0; b < nd; ++b) {
                    const double mab = w_rho * shape(a) * shape(b);
                    const double dab = w_damp * shape(a) * shape(b);
                    for (int c = 0; c < 3; ++c) {
                        me(3 * a + c, 3 * b + c) += mab;
                        if (dab != 0.0) {
                            de_mass(3 * a + c, 3 * b + c) += dab;
                        }
                    }
                }
            }
        }
        scatter_element_matrix(vdofs, me, *mass_mat_);
        if (elem_damp_total > 0.0) {
            scatter_element_matrix(vdofs, de_mass, *damp_mat_);
        }

        // Lumped mass & lumped mass-damping diagonal.
        if (mesh_space_->fe_order == 1) {
            // Exact row-sum lumping for p_u = 1.
            for (int i = 0; i < n_el_dofs; ++i) {
                double row_m = 0.0;
                double row_d = 0.0;
                for (int j = 0; j < n_el_dofs; ++j) {
                    row_m += me(i, j);
                    row_d += de_mass(i, j);
                }
                const int gi = (vdofs[i] >= 0) ? vdofs[i] : (-1 - vdofs[i]);
                lumped_mass_(gi) += row_m;
                lumped_damping_(gi) += row_d;
            }
        } else {
            // HRZ positive diagonal mass lumping for p_u = 2 (Tet10/Prism18/Hex27).
            double diag_sum = 0.0;
            double damp_diag_sum = 0.0;
            for (int a = 0; a < nd; ++a) {
                diag_sum += me(3 * a, 3 * a);
                damp_diag_sum += de_mass(3 * a, 3 * a);
            }
            const double scale_m = (diag_sum > 0.0) ? (elem_mass_total / diag_sum) : 0.0;
            const double scale_d = (damp_diag_sum > 0.0) ? (elem_damp_total / damp_diag_sum) : 0.0;
            for (int a = 0; a < nd; ++a) {
                const double lm = me(3 * a, 3 * a) * scale_m;
                const double ld = de_mass(3 * a, 3 * a) * scale_d;
                for (int c = 0; c < 3; ++c) {
                    const int gi = (vdofs[3 * a + c] >= 0)
                        ? vdofs[3 * a + c]
                        : (-1 - vdofs[3 * a + c]);
                    lumped_mass_(gi) += lm;
                    lumped_damping_(gi) += ld;
                }
            }
        }

        // 2. Stiffness K_e (Taylor-Hood C_red, MITC6/ANS + EAS-1 on Prism6, B-bar on Tet10/Hex8, or standard).
        const bool do_mitc6 = element_uses_mitc6_eas1(geom);
        const bool do_bbar = !do_mitc6 && element_uses_b_bar(geom, *mat);
        const Mat6 &c_for_stiff = use_taylor_hood_p2_p1_ ? mat->c_red_lab : mat->c_lab;
        if (do_mitc6) {
            if (!compute_prism6_mitc6_eas1_element_stiffness(tr, fe, c_for_stiff, ke)) {
                error = "FemElasticOperators: Prism6 MITC6/ANS + EAS-1 stiffness assembly failed";
                return false;
            }
        } else {
            assemble_element_stiffness_standard_or_bbar(tr, fe, c_for_stiff, do_bbar, ke);
        }
        scatter_element_matrix(vdofs, ke, *stiff_mat_);

        // 2b. Taylor-Hood mixed blocks B (N_p x N_u) and C_pp (N_p x N_p).
        if (use_taylor_hood_p2_p1_) {
            const mfem::FiniteElement &fe_p = *p_fespace_->GetFE(e);
            p_fespace_->GetElementDofs(e, p_dofs);
            const int np = fe_p.GetDof();
            p_shape.SetSize(np);
            dshape_ref.SetSize(nd, 3);
            dshape_phys.SetSize(nd, 3);
            be_pu.SetSize(np, n_el_dofs);
            be_pu = 0.0;
            ce_pp.SetSize(np, np);
            ce_pp = 0.0;
            const double inv_lambda_split = 1.0 / mat->lambda_split_pa;
            const mfem::IntegrationRule &ir_th = mfem::IntRules.Get(geom, 2 * fe.GetOrder());
            double elem_vol = 0.0;
            for (int q = 0; q < ir_th.GetNPoints(); ++q) {
                const mfem::IntegrationPoint &ip = ir_th.IntPoint(q);
                tr.SetIntPoint(&ip);
                fe_p.CalcShape(ip, p_shape);
                fe.CalcDShape(ip, dshape_ref);
                mfem::Mult(dshape_ref, tr.InverseJacobian(), dshape_phys);
                const double w_vol = ip.weight * tr.Weight();
                elem_vol += w_vol;
                for (int a = 0; a < np; ++a) {
                    const double w_qa = w_vol * p_shape(a);
                    for (int b = 0; b < nd; ++b) {
                        be_pu(a, 3 * b + 0) -= w_qa * dshape_phys(b, 0);
                        be_pu(a, 3 * b + 1) -= w_qa * dshape_phys(b, 1);
                        be_pu(a, 3 * b + 2) -= w_qa * dshape_phys(b, 2);
                    }
                    const double w_c_qa = w_qa * inv_lambda_split;
                    for (int b = 0; b < np; ++b) {
                        ce_pp(a, b) += w_c_qa * p_shape(b);
                    }
                }
            }
            total_mech_vol += elem_vol;
            weighted_mu_sum += elem_vol * mat->mu_eff_pa;
            scatter_rectangular_matrix(p_dofs, vdofs, be_pu, *b_pu_mat_);
            scatter_rectangular_matrix(p_dofs, p_dofs, ce_pp, *c_pp_mat_);
        }

        // 3. Rayleigh stiffness damping beta_R * K_e.
        if (mat->rayleigh_beta_s > 0.0) {
            mfem::DenseMatrix de_ray(ke);
            de_ray *= mat->rayleigh_beta_s;
            scatter_element_matrix(vdofs, de_ray, *damp_mat_);
        }

        // 4. Kelvin-Voigt viscous stiffness K_eta (assembled with the same strain operator as K_e).
        if (mat->has_kelvin_voigt) {
            if (do_mitc6) {
                if (!compute_prism6_mitc6_eas1_element_stiffness(tr, fe, mat->eta_lab, de_kv)) {
                    // Fallback to standard integration if viscosity is rank-deficient in zz.
                    assemble_element_stiffness_standard_or_bbar(tr, fe, mat->eta_lab, false, de_kv);
                }
            } else {
                assemble_element_stiffness_standard_or_bbar(tr, fe, mat->eta_lab, do_bbar, de_kv);
            }
            scatter_element_matrix(vdofs, de_kv, *damp_mat_);
        }

        // 4b. v2.1 Barnett / Einstein-de Haas time-independent SPD/PSD rotational damping upper bound:
        //   D_barnett_full = int (alpha * mu0 * Ms / gamma0) * B_theta^T * B_theta dV.
        // Putting D_barnett_full on LHS ensures unconditional stability and exact Central Difference CFL,
        // while the rank-1 parallel correction +(Omega . m) m . theta(w) enters the mechanical RHS.
        if (barnett_active(*mat)) {
            const mfem::FiniteElement *fe_m = m_linear_fec_->FiniteElementForGeometry(geom);
            sub.GetElementVertices(e, elem_verts);
            const int nv = elem_verts.Size();
            m_shape_b.SetSize(nv);
            dshape_ref.SetSize(nd, 3);
            dshape_phys.SetSize(nd, 3);
            de_barnett.SetSize(n_el_dofs, n_el_dofs);
            de_barnett = 0.0;
            const int q_order = coupling_quadrature_order(fe, *mat);
            const mfem::IntegrationRule &ir_b = mfem::IntRules.Get(geom, q_order);
            bool any_barnett_qp = false;
            for (int q = 0; q < ir_b.GetNPoints(); ++q) {
                const mfem::IntegrationPoint &ip = ir_b.IntPoint(q);
                tr.SetIntPoint(&ip);
                fe_m->CalcShape(ip, m_shape_b);
                const ElasticRegionMaterial local_mat =
                    resolve_local_material_at_qp(e, elem_verts, m_shape_b, *mat);
                if (!(local_mat.alpha_llg > 0.0) || !(local_mat.ms_a_m > 0.0) ||
                    !(local_mat.gamma0_m_a_s > 0.0)) {
                    continue;
                }
                const double coeff =
                    (local_mat.alpha_llg * kMu0 * local_mat.ms_a_m) / local_mat.gamma0_m_a_s;
                fe.CalcDShape(ip, dshape_ref);
                mfem::Mult(dshape_ref, tr.InverseJacobian(), dshape_phys);
                build_rotation_b_theta(dshape_phys, b_theta);
                const double w_c = ip.weight * tr.Weight() * coeff;
                for (int j = 0; j < n_el_dofs; ++j) {
                    const double b0j = w_c * b_theta(0, j);
                    const double b1j = w_c * b_theta(1, j);
                    const double b2j = w_c * b_theta(2, j);
                    for (int i = 0; i <= j; ++i) {
                        const double val = b_theta(0, i) * b0j + b_theta(1, i) * b1j + b_theta(2, i) * b2j;
                        de_barnett(i, j) += val;
                        if (i != j) {
                            de_barnett(j, i) += val;
                        }
                    }
                }
                any_barnett_qp = true;
            }
            if (any_barnett_qp) {
                scatter_element_matrix(vdofs, de_barnett, *damp_mat_);
            }
        }
    }

    // 5. Passive Lysmer-Kuhlemeyer boundary impedance Z_LK = rho * [c_L n n^T + c_T (I - n n^T)] on Gamma_LK.
    for (int be : constraints_.lk_bdr_elems) {
        if (be < 0 || be >= sub.GetNBE()) {
            continue;
        }
        const auto &bf = mesh_space_->boundary_facets[static_cast<size_t>(be)];
        const ElasticRegionMaterial *mat = material_for_element(bf.submesh_elem);
        if (mat == nullptr) {
            continue;
        }
        const Vec3 &n = bf.outward_normal;
        const double z_l = mat->density_kg_m3 * mat->c_l_m_s;
        const double z_t = mat->density_kg_m3 * mat->c_t_m_s;
        Mat3 z_lk{};
        for (int i = 0; i < 3; ++i) {
            for (int j = 0; j < 3; ++j) {
                z_lk[i][j] = (z_l - z_t) * n[i] * n[j] + ((i == j) ? z_t : 0.0);
            }
        }

        const mfem::FiniteElement &bfe = *u_fespace_->GetBE(be);
        mfem::ElementTransformation &btr = *sub.GetBdrElementTransformation(be);
        mfem::Array<int> bvdofs;
        get_bdr_element_interleaved_vdofs(*u_fespace_, be, bvdofs);
        const int bnd = bfe.GetDof();
        mfem::Vector bshape(bnd);
        mfem::DenseMatrix bde(3 * bnd, 3 * bnd);
        bde = 0.0;

        const mfem::IntegrationRule &bir = mfem::IntRules.Get(bfe.GetGeomType(), 2 * bfe.GetOrder());
        for (int q = 0; q < bir.GetNPoints(); ++q) {
            const mfem::IntegrationPoint &ip = bir.IntPoint(q);
            btr.SetIntPoint(&ip);
            bfe.CalcShape(ip, bshape);
            const double w = ip.weight * btr.Weight();
            for (int a = 0; a < bnd; ++a) {
                for (int b = 0; b < bnd; ++b) {
                    const double sab = w * bshape(a) * bshape(b);
                    for (int ci = 0; ci < 3; ++ci) {
                        for (int cj = 0; cj < 3; ++cj) {
                            bde(3 * a + ci, 3 * b + cj) += sab * z_lk[ci][cj];
                        }
                    }
                }
            }
        }
        scatter_element_matrix(bvdofs, bde, *damp_mat_);
        // Also contribute LK diagonal to lumped damping for explicit Central Difference.
        for (int a = 0; a < bnd; ++a) {
            for (int ci = 0; ci < 3; ++ci) {
                double row_sum = 0.0;
                for (int b = 0; b < bnd; ++b) {
                    row_sum += bde(3 * a + ci, 3 * b + ci);
                }
                const int gi = (bvdofs[3 * a + ci] >= 0)
                    ? bvdofs[3 * a + ci]
                    : (-1 - bvdofs[3 * a + ci]);
                lumped_damping_(gi) += row_sum;
            }
        }
    }

    // 6. Schoenberg linear-slip cohesive interface bilinear forms on split interior facets Gamma_if:
    //    int_{Gamma_if} [[v]] . K_if [[u]] dS  -> stiff_mat_ and dedicated k_if_mat_
    //    int_{Gamma_if} [[v]] . D_if [[u_dot]] dS -> damp_mat_
    //    with jump [[u]] = u_B - u_A evaluated at exact coincident physical quadrature points (P1 & P2!).
    k_if_mat_.reset();
    if (!mesh_space_->schoenberg_split_facets.empty()) {
        k_if_mat_ = std::make_unique<mfem::SparseMatrix>(n_vdofs, n_vdofs);
        mfem::Array<int> bvdofs_a, bvdofs_b, bvdofs_ab;
        mfem::Vector shape_a, shape_b, xa(3), xb(3);
        mfem::DenseMatrix ke_if, de_if;

        for (const auto &sf : mesh_space_->schoenberg_split_facets) {
            if (sf.interface_index >= mesh_space_->schoenberg_interfaces.size()) {
                error = "FemElasticOperators: Schoenberg split facet references invalid interface_index";
                return false;
            }
            const auto &spec = mesh_space_->schoenberg_interfaces[sf.interface_index];
            const mfem::FiniteElement &bfe_a = *u_fespace_->GetBE(sf.bdr_elem_a);
            const mfem::FiniteElement &bfe_b = *u_fespace_->GetBE(sf.bdr_elem_b);
            get_bdr_element_interleaved_vdofs(*u_fespace_, sf.bdr_elem_a, bvdofs_a);
            get_bdr_element_interleaved_vdofs(*u_fespace_, sf.bdr_elem_b, bvdofs_b);

            const int nda = bfe_a.GetDof();
            const int ndb = bfe_b.GetDof();
            const int na3 = 3 * nda;
            const int nb3 = 3 * ndb;
            bvdofs_ab.SetSize(na3 + nb3);
            for (int i = 0; i < na3; ++i) bvdofs_ab[i] = bvdofs_a[i];
            for (int i = 0; i < nb3; ++i) bvdofs_ab[na3 + i] = bvdofs_b[i];

            shape_a.SetSize(nda);
            shape_b.SetSize(ndb);
            ke_if.SetSize(na3 + nb3, na3 + nb3);
            ke_if = 0.0;
            if (spec.has_damping) {
                de_if.SetSize(na3 + nb3, na3 + nb3);
                de_if = 0.0;
            }

            const int q_ord = 2 * std::max(bfe_a.GetOrder(), bfe_b.GetOrder());
            const mfem::IntegrationRule &bir = mfem::IntRules.Get(bfe_a.GetGeomType(), q_ord);
            const double geom_tol = std::max(1e-9 * std::sqrt(std::max(sf.area_m2, 1e-30)), 1e-15);

            for (int q = 0; q < bir.GetNPoints(); ++q) {
                const mfem::IntegrationPoint &ip_a = bir.IntPoint(q);
                mfem::IntegrationPoint ip_b;
                if (!MechanicalSubMeshSpace::map_schoenberg_facet_ip(sf, ip_a, ip_b)) {
                    error = "FemElasticOperators: failed mapping Schoenberg interface quadrature point";
                    return false;
                }
                // Fetch bdr transforms sequentially: MFEM reuses a single internal BdrTransformation buffer!
                mfem::ElementTransformation &btr_a = *sub.GetBdrElementTransformation(sf.bdr_elem_a);
                btr_a.SetIntPoint(&ip_a);
                btr_a.Transform(ip_a, xa);
                const double ws = ip_a.weight * btr_a.Weight();
                mfem::ElementTransformation &btr_b = *sub.GetBdrElementTransformation(sf.bdr_elem_b);
                btr_b.SetIntPoint(&ip_b);
                btr_b.Transform(ip_b, xb);
                const double dx = xa(0) - xb(0);
                const double dy = xa(1) - xb(1);
                const double dz = xa(2) - xb(2);
                if (std::sqrt(dx * dx + dy * dy + dz * dz) > geom_tol) {
                    error = "FemElasticOperators: Schoenberg split facet quadrature point physical mismatch";
                    return false;
                }
                bfe_a.CalcShape(ip_a, shape_a);
                bfe_b.CalcShape(ip_b, shape_b);

                auto add_bilinear = [&](const Mat3 &M3, mfem::DenseMatrix &out_mat) {
                    // Jump [[u]] = u_B - u_A => [ -N_A, +N_B ]^T M3 [ -N_A, +N_B ]
                    for (int i = 0; i < nda; ++i) {
                        const double si = shape_a(i);
                        for (int j = 0; j < nda; ++j) {
                            const double wij = ws * si * shape_a(j);
                            for (int ci = 0; ci < 3; ++ci) {
                                for (int cj = 0; cj < 3; ++cj) {
                                    out_mat(3 * i + ci, 3 * j + cj) += wij * M3[ci][cj];
                                }
                            }
                        }
                        for (int j = 0; j < ndb; ++j) {
                            const double wij = -ws * si * shape_b(j);
                            for (int ci = 0; ci < 3; ++ci) {
                                for (int cj = 0; cj < 3; ++cj) {
                                    const double v = wij * M3[ci][cj];
                                    out_mat(3 * i + ci, na3 + 3 * j + cj) += v;
                                    out_mat(na3 + 3 * j + cj, 3 * i + ci) += v;
                                }
                            }
                        }
                    }
                    for (int i = 0; i < ndb; ++i) {
                        const double si = shape_b(i);
                        for (int j = 0; j < ndb; ++j) {
                            const double wij = ws * si * shape_b(j);
                            for (int ci = 0; ci < 3; ++ci) {
                                for (int cj = 0; cj < 3; ++cj) {
                                    out_mat(na3 + 3 * i + ci, na3 + 3 * j + cj) += wij * M3[ci][cj];
                                }
                            }
                        }
                    }
                };

                add_bilinear(spec.k_lab_pa_per_m, ke_if);
                if (spec.has_damping) {
                    add_bilinear(spec.d_lab_pa_s_per_m, de_if);
                }
            }

            scatter_element_matrix(bvdofs_ab, ke_if, *stiff_mat_);
            scatter_element_matrix(bvdofs_ab, ke_if, *k_if_mat_);
            if (spec.has_damping) {
                scatter_element_matrix(bvdofs_ab, de_if, *damp_mat_);
            }
        }
        k_if_mat_->Finalize();
    }

    mass_mat_->Finalize();
    stiff_mat_->Finalize();
    damp_mat_->Finalize();
    if (use_taylor_hood_p2_p1_) {
        b_pu_mat_->Finalize();
        c_pp_mat_->Finalize();
        const int ne = std::max(1, sub.GetNE());
        mu_ref_pa_ = (total_mech_vol > 0.0) ? (weighted_mu_sum / total_mech_vol) : 1.0;
        h_ref_m_ = (total_mech_vol > 0.0) ? std::cbrt(total_mech_vol / static_cast<double>(ne)) : 1.0;
        alpha_p_static_ = (h_ref_m_ > 0.0) ? (mu_ref_pa_ / h_ref_m_) : 1.0;
        if (!std::isfinite(alpha_p_static_) || !(alpha_p_static_ > 0.0)) {
            alpha_p_static_ = 1.0;
        }
    }

    // Verify lumped mass positivity on every mechanical DOF.
    for (int i = 0; i < n_vdofs; ++i) {
        if (!std::isfinite(lumped_mass_(i)) || !(lumped_mass_(i) > 0.0)) {
            error = "FemElasticOperators: lumped mass matrix has non-positive diagonal entry";
            return false;
        }
    }
    return true;
}

bool FemElasticOperators::central_difference_limit(
    double &dt_limit_s, bool &has_damping_remainder, std::string &error) const
{
    const int n = n_vdofs();
    std::vector<double> rotation_rows(static_cast<size_t>(n), 0.0);
    if (has_any_rotation()) {
        mfem::Mesh &sub = *mesh_space_->submesh;
        mfem::Array<int> vdofs, vertices;
        mfem::Vector shape;
        mfem::DenseMatrix dref, dphys, rotation, shape_b;
        for (int e = 0; e < sub.GetNE(); ++e) {
            const auto *mat = material_for_element(e);
            if (!mat || !mat->is_ferromagnet) continue;
            const bool has_melcher = rotation_active(*mat);
            const bool has_shape = shape_rotation_active(*mat);
            if (!has_melcher && !has_shape) continue;
            const auto &fe = *u_fespace_->GetFE(e);
            const auto geom = fe.GetGeomType();
            const auto *mag_fe = m_linear_fec_->FiniteElementForGeometry(geom);
            auto &tr = *sub.GetElementTransformation(e);
            sub.GetElementVertices(e, vertices);
            get_element_interleaved_vdofs(*u_fespace_, e, vdofs);
            dref.SetSize(fe.GetDof(), 3);
            dphys.SetSize(fe.GetDof(), 3);
            shape.SetSize(vertices.Size());
            const auto &rule = mfem::IntRules.Get(geom, coupling_quadrature_order(fe, *mat));
            std::vector<double> column_norms(static_cast<size_t>(vdofs.Size()));
            for (int q = 0; q < rule.GetNPoints(); ++q) {
                const auto &ip = rule.IntPoint(q);
                tr.SetIntPoint(&ip);
                mag_fe->CalcShape(ip, shape);
                const auto local = resolve_local_material_at_qp(e, vertices, shape, *mat);
                // Bound the interpolated moment even if a quadrature point lies outside the element.
                double norm_bound = 0.0;
                for (int i = 0; i < shape.Size(); ++i) norm_bound += std::abs(shape(i));
                const double r2 = norm_bound * norm_bound;
                const double r4 = r2 * r2;
                fe.CalcDShape(ip, dref);
                mfem::Mult(dref, tr.InverseJacobian(), dphys);
                const double w_abs = std::abs(ip.weight * tr.Weight());
                if (has_melcher) {
                    // On an axial rotation, a degree-p monomial contributes at most p² |a| r^p.
                    // The cubic K3 basis sigma² contains nine monomials before grouping.
                    const double curvature = 4.0 * std::abs(local.ku1_j_m3) * r2 +
                        (16.0 * std::abs(local.ku2_j_m3) + 12.0 * std::abs(local.kc1_j_m3)) * r4 +
                        36.0 * std::abs(local.kc2_j_m3) * r4 * r2 + 576.0 * std::abs(local.kc3_j_m3) * r4 * r4;
                    if (curvature > 0.0) {
                        build_rotation_b_theta(dphys, rotation);
                        double norm_sum = 0.0;
                        for (int i = 0; i < vdofs.Size(); ++i) {
                            column_norms[i] = std::hypot(rotation(0, i), rotation(1, i), rotation(2, i));
                            norm_sum += column_norms[i];
                        }
                        const double scale = w_abs * curvature * norm_sum;
                        for (int i = 0; i < vdofs.Size(); ++i) {
                            const int global = vdofs[i] >= 0 ? vdofs[i] : -1 - vdofs[i];
                            rotation_rows[global] += scale * column_norms[i];
                        }
                    }
                }
                if (has_shape && local.ms_a_m > 0.0) {
                    const double shape_curv = 2.0 * kMu0 * local.ms_a_m * local.ms_a_m * r2;
                    build_shape_tilt_b_s(dphys, local.shape_normal_lab, shape_b);
                    double norm_sum = 0.0;
                    for (int i = 0; i < vdofs.Size(); ++i) {
                        column_norms[i] = std::hypot(shape_b(0, i), shape_b(1, i), shape_b(2, i));
                        norm_sum += column_norms[i];
                    }
                    const double scale = w_abs * shape_curv * norm_sum;
                    for (int i = 0; i < vdofs.Size(); ++i) {
                        const int global = vdofs[i] >= 0 ? vdofs[i] : -1 - vdofs[i];
                        rotation_rows[global] += scale * column_norms[i];
                    }
                }
            }
        }
    }
    // Row sums of |M_L^-1 A| bound the spectrum of the symmetric mass-scaled
    // operator. Using the full space also covers restrictions by oblique rollers.
    double stiffness_bound = 0.0, remainder_bound = 0.0;
    for (int i = 0; i < n; ++i) {
        double krow = rotation_rows[i];
        for (int j = stiff_mat_->GetI()[i]; j < stiff_mat_->GetI()[i + 1]; ++j) {
            krow += std::abs(stiff_mat_->GetData()[j]);
        }
        double rrow = 0.0, diag = -central_difference_diagonal(i);
        for (int j = damp_mat_->GetI()[i]; j < damp_mat_->GetI()[i + 1]; ++j) {
            const double dij = damp_mat_->GetData()[j];
            if (damp_mat_->GetJ()[j] == i) diag += dij;
            else rrow += std::abs(dij);
        }
        const double mass = lumped_mass_(i);
        const double k = krow / mass, d = (rrow + std::abs(diag)) / mass;
        if (!(mass > 0.0) || !(lumped_damping_(i) >= 0.0) || !std::isfinite(k) || !std::isfinite(d)) {
            error = "Central Difference has a non-finite operator or invalid lumped mass/damping";
            return false;
        }
        stiffness_bound = std::max(stiffness_bound, k);
        remainder_bound = std::max(remainder_bound, d);
    }
    has_damping_remainder = remainder_bound > 0.0;
    const double rate = std::max(std::sqrt(stiffness_bound), remainder_bound);
    constexpr double safety = 0.95;
    dt_limit_s = rate > 0.0 ? safety * 2.0 / rate : std::numeric_limits<double>::infinity();
    return true;
}

bool FemElasticOperators::assemble_rotational_stiffness(
    const double *m_parent_soa,
    uint32_t n_parent_nodes,
    std::string &error)
{
    error.clear();
    if (!u_fespace_ || !mesh_space_ || !mesh_space_->submesh) {
        error = "FemElasticOperators::assemble_rotational_stiffness called before initialize()";
        return false;
    }
    const int n_vdofs = u_fespace_->GetVSize();
    k_rot_mat_ = std::make_unique<mfem::SparseMatrix>(n_vdofs, n_vdofs);
    if (!has_any_rotation_ || m_parent_soa == nullptr) {
        k_rot_mat_->Finalize();
        return true;
    }
    if (n_parent_nodes != mesh_space_->n_parent_vertices) {
        error = "FemElasticOperators: magnetization parent node count mismatch";
        return false;
    }

    mfem::Mesh &sub = *mesh_space_->submesh;
    mfem::Array<int> vdofs;
    mfem::Array<int> elem_verts;
    mfem::Vector m_shape;
    mfem::DenseMatrix dshape_ref;
    mfem::DenseMatrix dshape_phys;
    mfem::DenseMatrix b_theta;
    mfem::DenseMatrix b_s;
    mfem::DenseMatrix k_rot_e;

    const bool spatial_ani = has_spatial_anisotropy_fields();
    const bool spatial_ms = (spatial_mag_.ms_node != nullptr && spatial_mag_.ms_node_len > 0u) ||
                            (spatial_mag_.ms_elem != nullptr && spatial_mag_.ms_elem_len > 0u);
    for (int e = 0; e < sub.GetNE(); ++e) {
        const ElasticRegionMaterial *mat = material_for_element(e);
        if (mat == nullptr || !mat->is_ferromagnet) {
            continue;
        }
        const bool has_melcher = rotation_active(*mat);
        const bool has_shape = shape_rotation_active(*mat);
        if (!has_melcher && !has_shape) {
            continue;
        }
        const mfem::FiniteElement &fe = *u_fespace_->GetFE(e);
        const mfem::Geometry::Type geom = fe.GetGeomType();
        const mfem::FiniteElement *fe_m = m_linear_fec_->FiniteElementForGeometry(geom);
        mfem::ElementTransformation &tr = *sub.GetElementTransformation(e);
        get_element_interleaved_vdofs(*u_fespace_, e, vdofs);
        sub.GetElementVertices(e, elem_verts);

        const int nd = fe.GetDof();
        const int n_el_dofs = 3 * nd;
        const int nv = elem_verts.Size();
        m_shape.SetSize(nv);
        dshape_ref.SetSize(nd, 3);
        dshape_phys.SetSize(nd, 3);
        k_rot_e.SetSize(n_el_dofs, n_el_dofs);
        k_rot_e = 0.0;

        const int q_order = coupling_quadrature_order(fe, *mat);
        const mfem::IntegrationRule &ir = mfem::IntRules.Get(geom, q_order);

        for (int q = 0; q < ir.GetNPoints(); ++q) {
            const mfem::IntegrationPoint &ip = ir.IntPoint(q);
            tr.SetIntPoint(&ip);
            fe_m->CalcShape(ip, m_shape);
            Vec3 m_q{0.0, 0.0, 0.0};
            for (int a = 0; a < nv; ++a) {
                const uint32_t pv = mesh_space_->mech_vertex_to_parent[static_cast<size_t>(elem_verts[a])];
                const double wa = m_shape(a);
                m_q[0] += wa * m_parent_soa[0u * n_parent_nodes + pv];
                m_q[1] += wa * m_parent_soa[1u * n_parent_nodes + pv];
                m_q[2] += wa * m_parent_soa[2u * n_parent_nodes + pv];
            }
            const ElasticRegionMaterial local_mat = (spatial_ani || spatial_ms)
                ? resolve_local_material_at_qp(e, elem_verts, m_shape, *mat)
                : *mat;

            fe.CalcDShape(ip, dshape_ref);
            mfem::Mult(dshape_ref, tr.InverseJacobian(), dshape_phys);
            const double w = ip.weight * tr.Weight();

            if (has_melcher) {
                const MelcherRotationalPointEval rot =
                    evaluate_melcher_rotational_coupling(local_mat, m_q, {0.0, 0.0, 0.0});
                build_rotation_b_theta(dshape_phys, b_theta);
                for (int j = 0; j < n_el_dofs; ++j) {
                    double kbj[3] = {0.0, 0.0, 0.0};
                    for (int r = 0; r < 3; ++r) {
                        for (int s = 0; s < 3; ++s) {
                            kbj[r] += rot.k_rot_theta[r][s] * b_theta(s, j);
                        }
                        kbj[r] *= w;
                    }
                    for (int i = 0; i <= j; ++i) {
                        const double val =
                            b_theta(0, i) * kbj[0] + b_theta(1, i) * kbj[1] + b_theta(2, i) * kbj[2];
                        k_rot_e(i, j) += val;
                        if (i != j) {
                            k_rot_e(j, i) += val;
                        }
                    }
                }
            }

            if (has_shape) {
                const ShapeRotationPointEval shp =
                    evaluate_shape_rotation_coupling(local_mat, m_q, Mat3{});
                build_shape_tilt_b_s(dshape_phys, local_mat.shape_normal_lab, b_s);
                for (int j = 0; j < n_el_dofs; ++j) {
                    double kbj[3] = {0.0, 0.0, 0.0};
                    for (int r = 0; r < 3; ++r) {
                        for (int s = 0; s < 3; ++s) {
                            kbj[r] += shp.k_ss_shape[r][s] * b_s(s, j);
                        }
                        kbj[r] *= w;
                    }
                    for (int i = 0; i <= j; ++i) {
                        const double val =
                            b_s(0, i) * kbj[0] + b_s(1, i) * kbj[1] + b_s(2, i) * kbj[2];
                        k_rot_e(i, j) += val;
                        if (i != j) {
                            k_rot_e(j, i) += val;
                        }
                    }
                }
            }
        }
        scatter_element_matrix(vdofs, k_rot_e, *k_rot_mat_);
    }

    k_rot_mat_->Finalize();
    return true;
}

bool FemElasticOperators::assemble_magnetoelastic_rhs(
    const double *m_parent_soa,
    uint32_t n_parent_nodes,
    mfem::Vector &out_f_mel,
    std::string &error) const
{
    error.clear();
    if (!u_fespace_ || !mesh_space_ || !mesh_space_->submesh) {
        error = "FemElasticOperators::assemble_magnetoelastic_rhs called before initialize()";
        return false;
    }
    if (m_parent_soa == nullptr || n_parent_nodes != mesh_space_->n_parent_vertices) {
        error = "FemElasticOperators::assemble_magnetoelastic_rhs invalid magnetization buffer";
        return false;
    }

    const int n_vdofs = u_fespace_->GetVSize();
    out_f_mel.SetSize(n_vdofs);
    out_f_mel = 0.0;

    mfem::Mesh &sub = *mesh_space_->submesh;
    mfem::Array<int> vdofs;
    mfem::Array<int> elem_verts;
    mfem::Vector m_shape;
    mfem::DenseMatrix dshape_ref;
    mfem::DenseMatrix dshape_phys;
    mfem::DenseMatrix b_mat;
    mfem::DenseMatrix b_theta;
    mfem::DenseMatrix b_s;
    std::vector<double> fe_loc;

    const bool spatial_ani = has_spatial_anisotropy_fields();
    const bool spatial_ms = (spatial_mag_.ms_node != nullptr && spatial_mag_.ms_node_len > 0u) ||
                            (spatial_mag_.ms_elem != nullptr && spatial_mag_.ms_elem_len > 0u);
    for (int e = 0; e < sub.GetNE(); ++e) {
        const ElasticRegionMaterial *mat = material_for_element(e);
        if (mat == nullptr || !mat->is_ferromagnet) {
            continue;
        }
        const bool has_sym = (mat->mel_kind != MagnetostrictionKind::None);
        const bool has_rot = rotation_active(*mat);
        const bool has_shape = shape_rotation_active(*mat);
        if (!has_sym && !has_rot && !has_shape) {
            continue;
        }

        const mfem::FiniteElement &fe = *u_fespace_->GetFE(e);
        const mfem::Geometry::Type geom = fe.GetGeomType();
        const mfem::FiniteElement *fe_m = m_linear_fec_->FiniteElementForGeometry(geom);
        mfem::ElementTransformation &tr = *sub.GetElementTransformation(e);
        get_element_interleaved_vdofs(*u_fespace_, e, vdofs);
        sub.GetElementVertices(e, elem_verts);

        const int nd = fe.GetDof();
        const int n_el_dofs = 3 * nd;
        const int nv = elem_verts.Size();
        m_shape.SetSize(nv);
        dshape_ref.SetSize(nd, 3);
        dshape_phys.SetSize(nd, 3);

        // Split quadrature: order 2*p_m + p_u on Prism/Hex (12 pts for Prism6!),
        // elevated to 4*p_m + p_u when 4th-order anisotropy (Kc1, Ku2) enters sigma_rot.
        const int q_order = coupling_quadrature_order(fe, *mat);
        const mfem::IntegrationRule &ir = mfem::IntRules.Get(geom, q_order);

        fe_loc.resize(static_cast<size_t>(n_el_dofs));
        std::fill(fe_loc.begin(), fe_loc.end(), 0.0);
        for (int q = 0; q < ir.GetNPoints(); ++q) {
            const mfem::IntegrationPoint &ip = ir.IntPoint(q);
            tr.SetIntPoint(&ip);
            fe_m->CalcShape(ip, m_shape);
            Vec3 m_q{0.0, 0.0, 0.0};
            for (int a = 0; a < nv; ++a) {
                const uint32_t pv = mesh_space_->mech_vertex_to_parent[static_cast<size_t>(elem_verts[a])];
                const double wa = m_shape(a);
                m_q[0] += wa * m_parent_soa[0u * n_parent_nodes + pv];
                m_q[1] += wa * m_parent_soa[1u * n_parent_nodes + pv];
                m_q[2] += wa * m_parent_soa[2u * n_parent_nodes + pv];
            }

            fe.CalcDShape(ip, dshape_ref);
            mfem::Mult(dshape_ref, tr.InverseJacobian(), dshape_phys);
            const double w = ip.weight * tr.Weight();

            if (has_sym) {
                const Vec6 sig_mel = evaluate_symmetric_mel_stress_lab(*mat, m_q);
                build_standard_b_matrix(dshape_phys, b_mat);
                for (int i = 0; i < n_el_dofs; ++i) {
                    double dot = 0.0;
                    for (int r = 0; r < 6; ++r) {
                        dot += b_mat(r, i) * sig_mel[static_cast<size_t>(r)];
                    }
                    fe_loc[static_cast<size_t>(i)] -= w * dot;
                }
            }

            if (has_rot) {
                const ElasticRegionMaterial local_mat = spatial_ani
                    ? resolve_local_material_at_qp(e, elem_verts, m_shape, *mat)
                    : *mat;
                const MelcherRotationalPointEval rot =
                    evaluate_melcher_rotational_coupling(local_mat, m_q, {0.0, 0.0, 0.0});
                // Recover tau_rot^(1) from antisymmetric sigma_rot:
                // sigma_rot_12 = -0.5*tau_0, sigma_rot_02 = +0.5*tau_1, sigma_rot_01 = -0.5*tau_2
                const Vec3 tau1{
                    -2.0 * rot.sigma_rot[1][2],
                    +2.0 * rot.sigma_rot[0][2],
                    -2.0 * rot.sigma_rot[0][1],
                };
                build_rotation_b_theta(dshape_phys, b_theta);
                for (int i = 0; i < n_el_dofs; ++i) {
                    const double dot =
                        b_theta(0, i) * tau1[0] + b_theta(1, i) * tau1[1] + b_theta(2, i) * tau1[2];
                    fe_loc[static_cast<size_t>(i)] -= w * dot;
                }
            }

            if (has_shape) {
                const ElasticRegionMaterial local_mat = spatial_ms
                    ? resolve_local_material_at_qp(e, elem_verts, m_shape, *mat)
                    : *mat;
                if (local_mat.ms_a_m > 0.0) {
                    const Vec3 &n0 = local_mat.shape_normal_lab;
                    const double e_d = kMu0 * local_mat.ms_a_m * local_mat.ms_a_m;
                    const double m_n = m_q[0] * n0[0] + m_q[1] * n0[1] + m_q[2] * n0[2];
                    const Vec3 p1{
                        e_d * m_n * (m_q[0] - m_n * n0[0]),
                        e_d * m_n * (m_q[1] - m_n * n0[1]),
                        e_d * m_n * (m_q[2] - m_n * n0[2]),
                    };
                    build_shape_tilt_b_s(dshape_phys, n0, b_s);
                    for (int i = 0; i < n_el_dofs; ++i) {
                        const double dot =
                            b_s(0, i) * p1[0] + b_s(1, i) * p1[1] + b_s(2, i) * p1[2];
                        fe_loc[static_cast<size_t>(i)] -= w * dot;
                    }
                }
            }
        }

        for (int i = 0; i < n_el_dofs; ++i) {
            const int gi = (vdofs[i] >= 0) ? vdofs[i] : (-1 - vdofs[i]);
            const double si = (vdofs[i] >= 0) ? 1.0 : -1.0;
            out_f_mel(gi) += si * fe_loc[static_cast<size_t>(i)];
        }
    }
    return true;
}

bool FemElasticOperators::project_adjoint_h_mel(
    const double *m_parent_soa,
    uint32_t n_parent_nodes,
    const std::vector<double> &parent_node_volumes,
    const mfem::Vector &u_mech,
    double *out_h_mel_soa,
    double &out_e_mel_j,
    std::string &error) const
{
    error.clear();
    out_e_mel_j = 0.0;
    if (!u_fespace_ || !mesh_space_ || !mesh_space_->submesh) {
        error = "FemElasticOperators::project_adjoint_h_mel called before initialize()";
        return false;
    }
    if (m_parent_soa == nullptr || out_h_mel_soa == nullptr ||
        n_parent_nodes != mesh_space_->n_parent_vertices ||
        u_mech.Size() != u_fespace_->GetVSize()) {
        error = "FemElasticOperators::project_adjoint_h_mel buffer size mismatch";
        return false;
    }

    std::fill(out_h_mel_soa, out_h_mel_soa + 3u * static_cast<size_t>(n_parent_nodes), 0.0);

    mfem::Mesh &sub = *mesh_space_->submesh;
    mfem::Array<int> vdofs;
    mfem::Array<int> elem_verts;
    mfem::Vector m_shape;
    mfem::DenseMatrix dshape_ref;
    mfem::DenseMatrix dshape_phys;
    mfem::DenseMatrix b_mat;
    mfem::DenseMatrix b_theta;
    std::vector<double> u_loc;

    const bool spatial_ani = has_spatial_anisotropy_fields();
    const bool spatial_ms = (spatial_mag_.ms_node != nullptr && spatial_mag_.ms_node_len > 0u) ||
                            (spatial_mag_.ms_elem != nullptr && spatial_mag_.ms_elem_len > 0u);
    double total_e_mel = 0.0;
    for (int e = 0; e < sub.GetNE(); ++e) {
        const ElasticRegionMaterial *mat = material_for_element(e);
        if (mat == nullptr || !mat->is_ferromagnet) {
            continue;
        }
        const bool has_sym = (mat->mel_kind != MagnetostrictionKind::None);
        const bool has_rot = rotation_active(*mat);
        const bool has_shape = shape_rotation_active(*mat);
        if (!has_sym && !has_rot && !has_shape) {
            continue;
        }

        const mfem::FiniteElement &fe = *u_fespace_->GetFE(e);
        const mfem::Geometry::Type geom = fe.GetGeomType();
        const mfem::FiniteElement *fe_m = m_linear_fec_->FiniteElementForGeometry(geom);
        mfem::ElementTransformation &tr = *sub.GetElementTransformation(e);
        get_element_interleaved_vdofs(*u_fespace_, e, vdofs);
        sub.GetElementVertices(e, elem_verts);

        const int nd = fe.GetDof();
        const int n_el_dofs = 3 * nd;
        const int nv = elem_verts.Size();
        m_shape.SetSize(nv);
        dshape_ref.SetSize(nd, 3);
        dshape_phys.SetSize(nd, 3);

        u_loc.resize(static_cast<size_t>(n_el_dofs));
        for (int i = 0; i < n_el_dofs; ++i) {
            const int gi = (vdofs[i] >= 0) ? vdofs[i] : (-1 - vdofs[i]);
            const double si = (vdofs[i] >= 0) ? 1.0 : -1.0;
            u_loc[static_cast<size_t>(i)] = si * u_mech(gi);
        }

        // MUST use the EXACT same quadrature rule as assemble_magnetoelastic_rhs for zero adjoint mismatch!
        const int q_order = coupling_quadrature_order(fe, *mat);
        const mfem::IntegrationRule &ir = mfem::IntRules.Get(geom, q_order);

        for (int q = 0; q < ir.GetNPoints(); ++q) {
            const mfem::IntegrationPoint &ip = ir.IntPoint(q);
            tr.SetIntPoint(&ip);
            fe_m->CalcShape(ip, m_shape);
            Vec3 m_q{0.0, 0.0, 0.0};
            for (int a = 0; a < nv; ++a) {
                const uint32_t pv = mesh_space_->mech_vertex_to_parent[static_cast<size_t>(elem_verts[a])];
                const double wa = m_shape(a);
                m_q[0] += wa * m_parent_soa[0u * n_parent_nodes + pv];
                m_q[1] += wa * m_parent_soa[1u * n_parent_nodes + pv];
                m_q[2] += wa * m_parent_soa[2u * n_parent_nodes + pv];
            }

            fe.CalcDShape(ip, dshape_ref);
            mfem::Mult(dshape_ref, tr.InverseJacobian(), dshape_phys);
            const double w = ip.weight * tr.Weight();

            double e_q = 0.0;
            Vec3 neg_de_dm_q{0.0, 0.0, 0.0};

            if (has_sym) {
                build_standard_b_matrix(dshape_phys, b_mat);
                Vec6 eps_q{0.0, 0.0, 0.0, 0.0, 0.0, 0.0};
                for (int r = 0; r < 6; ++r) {
                    double s = 0.0;
                    for (int i = 0; i < n_el_dofs; ++i) {
                        s += b_mat(r, i) * u_loc[static_cast<size_t>(i)];
                    }
                    eps_q[static_cast<size_t>(r)] = s;
                }
                double e_sym = 0.0;
                Vec3 neg_sym{0.0, 0.0, 0.0};
                evaluate_symmetric_mel_energy_and_neg_dm(*mat, m_q, eps_q, e_sym, neg_sym);
                e_q += e_sym;
                for (int c = 0; c < 3; ++c) {
                    neg_de_dm_q[static_cast<size_t>(c)] += neg_sym[static_cast<size_t>(c)];
                }
            }

            if (has_rot) {
                build_rotation_b_theta(dshape_phys, b_theta);
                Vec3 theta_q{0.0, 0.0, 0.0};
                for (int r = 0; r < 3; ++r) {
                    double s = 0.0;
                    for (int i = 0; i < n_el_dofs; ++i) {
                        s += b_theta(r, i) * u_loc[static_cast<size_t>(i)];
                    }
                    theta_q[static_cast<size_t>(r)] = s;
                }
                const ElasticRegionMaterial local_mat = spatial_ani
                    ? resolve_local_material_at_qp(e, elem_verts, m_shape, *mat)
                    : *mat;
                const MelcherRotationalPointEval rot =
                    evaluate_melcher_rotational_coupling(local_mat, m_q, theta_q);
                e_q += rot.energy_density_j_m3;
                for (int c = 0; c < 3; ++c) {
                    neg_de_dm_q[static_cast<size_t>(c)] += rot.neg_de_rot_dm[static_cast<size_t>(c)];
                }
            }

            if (has_shape) {
                const Mat3 g_q = compute_disp_gradient_3x3(dshape_phys, u_loc);
                const ElasticRegionMaterial local_mat = spatial_ms
                    ? resolve_local_material_at_qp(e, elem_verts, m_shape, *mat)
                    : *mat;
                const ShapeRotationPointEval shp =
                    evaluate_shape_rotation_coupling(local_mat, m_q, g_q);
                e_q += shp.energy_density_j_m3;
                for (int c = 0; c < 3; ++c) {
                    neg_de_dm_q[static_cast<size_t>(c)] += shp.neg_de_shape_dm[static_cast<size_t>(c)];
                }
            }

            total_e_mel += w * e_q;

            // Exact discrete adjoint scatter: -dE_mel_h/dm_{pv} += w * N_a(ip) * (-de_q/dm).
            for (int a = 0; a < nv; ++a) {
                const uint32_t pv = mesh_space_->mech_vertex_to_parent[static_cast<size_t>(elem_verts[a])];
                const double wa = w * m_shape(a);
                out_h_mel_soa[0u * n_parent_nodes + pv] += wa * neg_de_dm_q[0];
                out_h_mel_soa[1u * n_parent_nodes + pv] += wa * neg_de_dm_q[1];
                out_h_mel_soa[2u * n_parent_nodes + pv] += wa * neg_de_dm_q[2];
            }
        }
    }

    // Divide -dE_mel_h/dm_a by mu0 * Ms * V_a to obtain H_mel in [A/m].
    for (uint32_t pv = 0; pv < n_parent_nodes; ++pv) {
        const double inv = inverse_magnetic_weight(pv, parent_node_volumes);
        for (size_t axis = 0; axis < 3; ++axis) out_h_mel_soa[axis * n_parent_nodes + pv] *= inv;
    }

    out_e_mel_j = total_e_mel;
    return true;
}

bool FemElasticOperators::project_barnett_omega_lat(
    const mfem::Vector &v_mech,
    uint32_t n_parent_nodes,
    double *out_omega_parent_soa,
    std::string &error) const
{
    error.clear();
    if (!u_fespace_ || !mesh_space_ || !mesh_space_->submesh) {
        error = "FemElasticOperators::project_barnett_omega_lat called before initialize()";
        return false;
    }
    if (out_omega_parent_soa == nullptr ||
        n_parent_nodes != mesh_space_->n_parent_vertices ||
        v_mech.Size() != u_fespace_->GetVSize()) {
        error = "FemElasticOperators::project_barnett_omega_lat buffer size mismatch";
        return false;
    }
    std::fill(out_omega_parent_soa, out_omega_parent_soa + 3u * static_cast<size_t>(n_parent_nodes), 0.0);
    if (!has_any_barnett_) {
        return true;
    }

    std::vector<double> node_weights(static_cast<size_t>(n_parent_nodes), 0.0);
    mfem::Mesh &sub = *mesh_space_->submesh;
    mfem::Array<int> vdofs;
    mfem::Array<int> elem_verts;
    mfem::Vector m_shape;
    mfem::DenseMatrix dshape_ref;
    mfem::DenseMatrix dshape_phys;
    mfem::DenseMatrix b_theta;

    for (int e = 0; e < sub.GetNE(); ++e) {
        const ElasticRegionMaterial *mat = material_for_element(e);
        if (mat == nullptr || !mat->is_ferromagnet || !mat->include_barnett_gyromagnetic) {
            continue;
        }
        const mfem::FiniteElement &fe = *u_fespace_->GetFE(e);
        const mfem::Geometry::Type geom = fe.GetGeomType();
        const mfem::FiniteElement *fe_m = m_linear_fec_->FiniteElementForGeometry(geom);
        mfem::ElementTransformation &tr = *sub.GetElementTransformation(e);
        get_element_interleaved_vdofs(*u_fespace_, e, vdofs);
        sub.GetElementVertices(e, elem_verts);

        const int nd = fe.GetDof();
        const int n_el_dofs = 3 * nd;
        const int nv = elem_verts.Size();
        m_shape.SetSize(nv);
        dshape_ref.SetSize(nd, 3);
        dshape_phys.SetSize(nd, 3);

        std::vector<double> v_loc(static_cast<size_t>(n_el_dofs), 0.0);
        for (int i = 0; i < n_el_dofs; ++i) {
            const int gi = (vdofs[i] >= 0) ? vdofs[i] : (-1 - vdofs[i]);
            const double si = (vdofs[i] >= 0) ? 1.0 : -1.0;
            v_loc[static_cast<size_t>(i)] = si * v_mech(gi);
        }

        const int q_order = coupling_quadrature_order(fe, *mat);
        const mfem::IntegrationRule &ir = mfem::IntRules.Get(geom, q_order);
        for (int q = 0; q < ir.GetNPoints(); ++q) {
            const mfem::IntegrationPoint &ip = ir.IntPoint(q);
            tr.SetIntPoint(&ip);
            fe_m->CalcShape(ip, m_shape);
            fe.CalcDShape(ip, dshape_ref);
            mfem::Mult(dshape_ref, tr.InverseJacobian(), dshape_phys);
            build_rotation_b_theta(dshape_phys, b_theta);
            const double w = ip.weight * tr.Weight();

            Vec3 omega_q{0.0, 0.0, 0.0};
            for (int r = 0; r < 3; ++r) {
                double s = 0.0;
                for (int i = 0; i < n_el_dofs; ++i) {
                    s += b_theta(r, i) * v_loc[static_cast<size_t>(i)];
                }
                omega_q[static_cast<size_t>(r)] = s;
            }
            for (int a = 0; a < nv; ++a) {
                const uint32_t pv = mesh_space_->mech_vertex_to_parent[static_cast<size_t>(elem_verts[a])];
                const double wa = w * m_shape(a);
                node_weights[pv] += wa;
                out_omega_parent_soa[0u * n_parent_nodes + pv] += wa * omega_q[0];
                out_omega_parent_soa[1u * n_parent_nodes + pv] += wa * omega_q[1];
                out_omega_parent_soa[2u * n_parent_nodes + pv] += wa * omega_q[2];
            }
        }
    }

    for (uint32_t pv = 0; pv < n_parent_nodes; ++pv) {
        if (node_weights[pv] > 0.0) {
            const double inv = 1.0 / node_weights[pv];
            out_omega_parent_soa[0u * n_parent_nodes + pv] *= inv;
            out_omega_parent_soa[1u * n_parent_nodes + pv] *= inv;
            out_omega_parent_soa[2u * n_parent_nodes + pv] *= inv;
        }
    }
    return true;
}

bool FemElasticOperators::assemble_barnett_edh_rhs(
    const double *m_parent_soa,
    const double *dm_dt_parent_soa,
    uint32_t n_parent_nodes,
    const mfem::Vector *v_mech_opt,
    mfem::Vector &out_f_edh,
    bool full_drag_in_lhs_damping,
    std::string &error) const
{
    error.clear();
    if (!u_fespace_ || !mesh_space_ || !mesh_space_->submesh) {
        error = "FemElasticOperators::assemble_barnett_edh_rhs called before initialize()";
        return false;
    }
    const int n_vdofs = u_fespace_->GetVSize();
    out_f_edh.SetSize(n_vdofs);
    out_f_edh = 0.0;
    if (!has_any_barnett_ || m_parent_soa == nullptr) {
        return true;
    }
    if (n_parent_nodes != mesh_space_->n_parent_vertices) {
        error = "FemElasticOperators::assemble_barnett_edh_rhs parent node count mismatch";
        return false;
    }
    if (v_mech_opt != nullptr && v_mech_opt->Size() != n_vdofs) {
        error = "FemElasticOperators::assemble_barnett_edh_rhs velocity vector size mismatch";
        return false;
    }

    mfem::Mesh &sub = *mesh_space_->submesh;
    mfem::Array<int> vdofs;
    mfem::Array<int> elem_verts;
    mfem::Vector m_shape;
    mfem::DenseMatrix dshape_ref;
    mfem::DenseMatrix dshape_phys;
    mfem::DenseMatrix b_theta;
    std::vector<double> v_loc;
    std::vector<double> fe_loc;

    for (int e = 0; e < sub.GetNE(); ++e) {
        const ElasticRegionMaterial *mat = material_for_element(e);
        if (mat == nullptr || !barnett_active(*mat)) {
            continue;
        }
        const mfem::FiniteElement &fe = *u_fespace_->GetFE(e);
        const mfem::Geometry::Type geom = fe.GetGeomType();
        const mfem::FiniteElement *fe_m = m_linear_fec_->FiniteElementForGeometry(geom);
        mfem::ElementTransformation &tr = *sub.GetElementTransformation(e);
        get_element_interleaved_vdofs(*u_fespace_, e, vdofs);
        sub.GetElementVertices(e, elem_verts);

        const int nd = fe.GetDof();
        const int n_el_dofs = 3 * nd;
        const int nv = elem_verts.Size();
        m_shape.SetSize(nv);
        dshape_ref.SetSize(nd, 3);
        dshape_phys.SetSize(nd, 3);

        v_loc.resize(static_cast<size_t>(n_el_dofs));
        for (int i = 0; i < n_el_dofs; ++i) {
            if (v_mech_opt != nullptr) {
                const int gi = (vdofs[i] >= 0) ? vdofs[i] : (-1 - vdofs[i]);
                const double si = (vdofs[i] >= 0) ? 1.0 : -1.0;
                v_loc[static_cast<size_t>(i)] = si * (*v_mech_opt)(gi);
            } else {
                v_loc[static_cast<size_t>(i)] = 0.0;
            }
        }

        const int q_order = coupling_quadrature_order(fe, *mat);
        const mfem::IntegrationRule &ir = mfem::IntRules.Get(geom, q_order);
        fe_loc.resize(static_cast<size_t>(n_el_dofs));
        std::fill(fe_loc.begin(), fe_loc.end(), 0.0);

        for (int q = 0; q < ir.GetNPoints(); ++q) {
            const mfem::IntegrationPoint &ip = ir.IntPoint(q);
            tr.SetIntPoint(&ip);
            fe_m->CalcShape(ip, m_shape);
            const ElasticRegionMaterial local_mat =
                resolve_local_material_at_qp(e, elem_verts, m_shape, *mat);
            if (!(local_mat.alpha_llg > 0.0) || !(local_mat.ms_a_m > 0.0) ||
                !(local_mat.gamma0_m_a_s > 0.0)) {
                continue;
            }

            Vec3 m_q{0.0, 0.0, 0.0};
            Vec3 dm_dt_q{0.0, 0.0, 0.0};
            for (int a = 0; a < nv; ++a) {
                const uint32_t pv = mesh_space_->mech_vertex_to_parent[static_cast<size_t>(elem_verts[a])];
                const double wa = m_shape(a);
                m_q[0] += wa * m_parent_soa[0u * n_parent_nodes + pv];
                m_q[1] += wa * m_parent_soa[1u * n_parent_nodes + pv];
                m_q[2] += wa * m_parent_soa[2u * n_parent_nodes + pv];
                if (dm_dt_parent_soa != nullptr) {
                    dm_dt_q[0] += wa * dm_dt_parent_soa[0u * n_parent_nodes + pv];
                    dm_dt_q[1] += wa * dm_dt_parent_soa[1u * n_parent_nodes + pv];
                    dm_dt_q[2] += wa * dm_dt_parent_soa[2u * n_parent_nodes + pv];
                }
            }

            fe.CalcDShape(ip, dshape_ref);
            mfem::Mult(dshape_ref, tr.InverseJacobian(), dshape_phys);
            build_rotation_b_theta(dshape_phys, b_theta);

            Vec3 omega_q{0.0, 0.0, 0.0};
            if (v_mech_opt != nullptr) {
                for (int r = 0; r < 3; ++r) {
                    double s = 0.0;
                    for (int i = 0; i < n_el_dofs; ++i) {
                        s += b_theta(r, i) * v_loc[static_cast<size_t>(i)];
                    }
                    omega_q[static_cast<size_t>(r)] = s;
                }
            }

            const BarnettEdhPointEval edh =
                evaluate_barnett_edh_stress(local_mat, m_q, dm_dt_q, omega_q);
            Vec3 tau_rhs = edh.tau_edh_total;
            if (full_drag_in_lhs_damping && v_mech_opt != nullptr) {
                // D_barnett_full * v already subtracted coeff * Omega from RHS; add it back so net is
                // coeff * [m x dm/dt - m x (Omega x m)] = tau_edh_total.
                const double coeff =
                    (local_mat.alpha_llg * kMu0 * local_mat.ms_a_m) / local_mat.gamma0_m_a_s;
                tau_rhs[0] += coeff * omega_q[0];
                tau_rhs[1] += coeff * omega_q[1];
                tau_rhs[2] += coeff * omega_q[2];
            }

            const double w = ip.weight * tr.Weight();
            for (int i = 0; i < n_el_dofs; ++i) {
                const double dot =
                    b_theta(0, i) * tau_rhs[0] + b_theta(1, i) * tau_rhs[1] + b_theta(2, i) * tau_rhs[2];
                fe_loc[static_cast<size_t>(i)] += w * dot;
            }
        }

        for (int i = 0; i < n_el_dofs; ++i) {
            const int gi = (vdofs[i] >= 0) ? vdofs[i] : (-1 - vdofs[i]);
            const double si = (vdofs[i] >= 0) ? 1.0 : -1.0;
            out_f_edh(gi) += si * fe_loc[static_cast<size_t>(i)];
        }
    }
    return true;
}

double FemElasticOperators::compute_elastic_energy(
    const mfem::Vector &u_mech,
    const mfem::Vector *p_mech) const
{
    if (!stiff_mat_ || u_mech.Size() != stiff_mat_->Height()) {
        return 0.0;
    }
    if (has_any_green_lagrange_) {
        mfem::Vector unused_r;
        double e_el = 0.0;
        double min_j = 1.0;
        double max_e = 0.0;
        std::string ignored_err;
        if (assemble_green_lagrange_internal_force_and_tangent(
                u_mech, unused_r, nullptr, e_el, min_j, max_e, ignored_err)) {
            return e_el;
        }
        return std::numeric_limits<double>::quiet_NaN();
    }
    mfem::Vector ku(u_mech.Size());
    stiff_mat_->Mult(u_mech, ku);
    double e_el = 0.5 * (u_mech * ku);
    if (use_taylor_hood_p2_p1_ && c_pp_mat_ && p_mech != nullptr &&
        p_mech->Size() == c_pp_mat_->Height()) {
        mfem::Vector cp(p_mech->Size());
        c_pp_mat_->Mult(*p_mech, cp);
        e_el += 0.5 * ((*p_mech) * cp);
    }
    return e_el;
}

bool FemElasticOperators::assemble_green_lagrange_internal_force_and_tangent(
    const mfem::Vector &u_mech,
    mfem::Vector &out_r_int,
    std::unique_ptr<mfem::SparseMatrix> *out_k_tangent,
    double &out_strain_energy_j,
    double &out_min_jacobian,
    double &out_max_gl_strain,
    std::string &error) const
{
    error.clear();
    if (!u_fespace_ || !mesh_space_ || !mesh_space_->submesh) {
        error = "FemElasticOperators::assemble_green_lagrange_internal_force_and_tangent called before initialize()";
        return false;
    }
    const int n_vdofs = u_fespace_->GetVSize();
    if (u_mech.Size() != n_vdofs) {
        error = "FemElasticOperators::assemble_green_lagrange_internal_force_and_tangent u_mech size mismatch";
        return false;
    }

    out_r_int.SetSize(n_vdofs);
    out_r_int = 0.0;
    std::unique_ptr<mfem::SparseMatrix> k_tan;
    if (out_k_tangent != nullptr) {
        k_tan = std::make_unique<mfem::SparseMatrix>(n_vdofs, n_vdofs);
    }
    out_strain_energy_j = 0.0;
    out_min_jacobian = std::numeric_limits<double>::infinity();
    out_max_gl_strain = 0.0;

    mfem::Mesh &sub = *mesh_space_->submesh;
    mfem::Array<int> vdofs;
    mfem::DenseMatrix dshape_ref;
    mfem::DenseMatrix dshape_phys;
    mfem::DenseMatrix b_mat;
    mfem::DenseMatrix ke_loc;
    std::vector<double> u_loc;
    std::vector<double> re_loc;

    for (int e = 0; e < sub.GetNE(); ++e) {
        const ElasticRegionMaterial *mat = material_for_element(e);
        if (mat == nullptr) {
            continue;
        }
        const mfem::FiniteElement &fe = *u_fespace_->GetFE(e);
        const mfem::Geometry::Type geom = fe.GetGeomType();
        mfem::ElementTransformation &tr = *sub.GetElementTransformation(e);
        get_element_interleaved_vdofs(*u_fespace_, e, vdofs);

        const int nd = fe.GetDof();
        const int n_el_dofs = 3 * nd;
        dshape_ref.SetSize(nd, 3);
        dshape_phys.SetSize(nd, 3);

        u_loc.resize(static_cast<size_t>(n_el_dofs));
        for (int i = 0; i < n_el_dofs; ++i) {
            const int gi = (vdofs[i] >= 0) ? vdofs[i] : (-1 - vdofs[i]);
            const double si = (vdofs[i] >= 0) ? 1.0 : -1.0;
            u_loc[static_cast<size_t>(i)] = si * u_mech(gi);
        }

        re_loc.resize(static_cast<size_t>(n_el_dofs));
        std::fill(re_loc.begin(), re_loc.end(), 0.0);
        if (k_tan) {
            ke_loc.SetSize(n_el_dofs, n_el_dofs);
            ke_loc = 0.0;
            b_mat.SetSize(6, n_el_dofs);
        }

        const int q_order = (geom == mfem::Geometry::TETRAHEDRON && fe.GetOrder() == 1)
            ? 1
            : (2 * fe.GetOrder() + 2);
        const mfem::IntegrationRule &ir = mfem::IntRules.Get(geom, q_order);

        if (mat->is_green_lagrange()) {
            for (int q = 0; q < ir.GetNPoints(); ++q) {
                const mfem::IntegrationPoint &ip = ir.IntPoint(q);
                tr.SetIntPoint(&ip);
                fe.CalcDShape(ip, dshape_ref);
                mfem::Mult(dshape_ref, tr.InverseJacobian(), dshape_phys);
                const double w = ip.weight * tr.Weight();

                const Mat3 grad_u = compute_disp_gradient_3x3(dshape_phys, u_loc);
                GreenLagrangePointEval gl{};
                if (!evaluate_green_lagrange_point(grad_u, *mat, static_cast<bool>(k_tan), gl)) {
                    out_min_jacobian = std::min(out_min_jacobian, gl.J);
                    error = "element_inversion_negative_jacobian: non-positive deformation gradient "
                            "determinant det(F) = " + std::to_string(gl.J) +
                            " <= 0 at element " + std::to_string(e);
                    return false;
                }
                out_min_jacobian = std::min(out_min_jacobian, gl.J);
                out_max_gl_strain = std::max(out_max_gl_strain, gl.max_abs_e);
                out_strain_energy_j += w * gl.psi_j_m3;

                // R_int[3a+i] += w * sum_J P_{iJ} * dN_a/dX_J
                for (int a = 0; a < nd; ++a) {
                    const double gx = dshape_phys(a, 0);
                    const double gy = dshape_phys(a, 1);
                    const double gz = dshape_phys(a, 2);
                    for (int i = 0; i < 3; ++i) {
                        const double f_i =
                            gl.P_row9[static_cast<size_t>(3 * i + 0)] * gx +
                            gl.P_row9[static_cast<size_t>(3 * i + 1)] * gy +
                            gl.P_row9[static_cast<size_t>(3 * i + 2)] * gz;
                        re_loc[static_cast<size_t>(3 * a + i)] += w * f_i;
                    }
                }

                if (k_tan) {
                    // Material tangent K_M = int B_L^T D_V B_L dV0
                    for (int a = 0; a < nd; ++a) {
                        const double gx = dshape_phys(a, 0);
                        const double gy = dshape_phys(a, 1);
                        const double gz = dshape_phys(a, 2);
                        for (int i = 0; i < 3; ++i) {
                            const int col = 3 * a + i;
                            b_mat(0, col) = gl.F[i][0] * gx;
                            b_mat(1, col) = gl.F[i][1] * gy;
                            b_mat(2, col) = gl.F[i][2] * gz;
                            b_mat(3, col) = gl.F[i][1] * gz + gl.F[i][2] * gy;
                            b_mat(4, col) = gl.F[i][0] * gz + gl.F[i][2] * gx;
                            b_mat(5, col) = gl.F[i][0] * gy + gl.F[i][1] * gx;
                        }
                    }
                    accumulate_bt_c_b(b_mat, gl.D_voigt, w, ke_loc);

                    // Geometric tangent K_G[3a+i, 3b+i] = int (grad N_a)^T S (grad N_b) dV0
                    for (int a = 0; a < nd; ++a) {
                        const double gax = dshape_phys(a, 0);
                        const double gay = dshape_phys(a, 1);
                        const double gaz = dshape_phys(a, 2);
                        const double sga0 = gl.S_mat[0][0] * gax + gl.S_mat[0][1] * gay + gl.S_mat[0][2] * gaz;
                        const double sga1 = gl.S_mat[1][0] * gax + gl.S_mat[1][1] * gay + gl.S_mat[1][2] * gaz;
                        const double sga2 = gl.S_mat[2][0] * gax + gl.S_mat[2][1] * gay + gl.S_mat[2][2] * gaz;
                        for (int b = a; b < nd; ++b) {
                            const double sab = w * (
                                sga0 * dshape_phys(b, 0) +
                                sga1 * dshape_phys(b, 1) +
                                sga2 * dshape_phys(b, 2));
                            for (int i = 0; i < 3; ++i) {
                                ke_loc(3 * a + i, 3 * b + i) += sab;
                                if (b != a) {
                                    ke_loc(3 * b + i, 3 * a + i) += sab;
                                }
                            }
                        }
                    }
                }
            }
        } else {
            // Hybrid mesh support: linear small-strain region
            for (int q = 0; q < ir.GetNPoints(); ++q) {
                const mfem::IntegrationPoint &ip = ir.IntPoint(q);
                tr.SetIntPoint(&ip);
                fe.CalcDShape(ip, dshape_ref);
                mfem::Mult(dshape_ref, tr.InverseJacobian(), dshape_phys);
                build_standard_b_matrix(dshape_phys, b_mat);
                const double w = ip.weight * tr.Weight();
                Vec6 eps_v{};
                for (int r = 0; r < 6; ++r) {
                    for (int i = 0; i < n_el_dofs; ++i) {
                        eps_v[static_cast<size_t>(r)] += b_mat(r, i) * u_loc[static_cast<size_t>(i)];
                    }
                }
                Vec6 sig_v{};
                double psi2 = 0.0;
                for (int r = 0; r < 6; ++r) {
                    double s = 0.0;
                    for (int k = 0; k < 6; ++k) {
                        s += mat->c_lab[r][k] * eps_v[static_cast<size_t>(k)];
                    }
                    sig_v[static_cast<size_t>(r)] = s;
                    psi2 += eps_v[static_cast<size_t>(r)] * s;
                }
                out_strain_energy_j += 0.5 * w * psi2;
                for (int i = 0; i < n_el_dofs; ++i) {
                    double dot = 0.0;
                    for (int r = 0; r < 6; ++r) {
                        dot += b_mat(r, i) * sig_v[static_cast<size_t>(r)];
                    }
                    re_loc[static_cast<size_t>(i)] += w * dot;
                }
                if (k_tan) {
                    accumulate_bt_c_b(b_mat, mat->c_lab, w, ke_loc);
                }
            }
        }

        for (int i = 0; i < n_el_dofs; ++i) {
            const int gi = (vdofs[i] >= 0) ? vdofs[i] : (-1 - vdofs[i]);
            const double si = (vdofs[i] >= 0) ? 1.0 : -1.0;
            out_r_int(gi) += si * re_loc[static_cast<size_t>(i)];
        }
        if (k_tan) {
            k_tan->AddSubMatrix(vdofs, vdofs, ke_loc, 0);
        }
    }

    // Add Schoenberg cohesive interface force & stiffness if present.
    if (k_if_mat_ && k_if_mat_->Height() == n_vdofs) {
        mfem::Vector r_if(n_vdofs);
        k_if_mat_->Mult(u_mech, r_if);
        out_r_int += r_if;
        out_strain_energy_j += 0.5 * (u_mech * r_if);
        if (k_tan) {
            const int *I = k_if_mat_->GetI();
            const int *J = k_if_mat_->GetJ();
            const double *A = k_if_mat_->GetData();
            for (int r = 0; r < n_vdofs; ++r) {
                for (int p = I[r]; p < I[r + 1]; ++p) {
                    k_tan->Add(r, J[p], A[p]);
                }
            }
        }
    }

    if (k_tan) {
        k_tan->Finalize();
        *out_k_tangent = std::move(k_tan);
    }
    if (!std::isfinite(out_min_jacobian)) {
        out_min_jacobian = 1.0;
    }
    return true;
}

double FemElasticOperators::compute_interface_energy(const mfem::Vector &u_mech) const {
    if (!k_if_mat_ || u_mech.Size() != k_if_mat_->Height()) {
        return 0.0;
    }
    mfem::Vector ku(u_mech.Size());
    k_if_mat_->Mult(u_mech, ku);
    return 0.5 * (u_mech * ku);
}

double FemElasticOperators::compute_kinetic_energy(
    const mfem::Vector &v_mech,
    bool use_lumped_mass) const
{
    if (!mass_mat_ || v_mech.Size() != mass_mat_->Height()) {
        return 0.0;
    }
    if (use_lumped_mass) {
        double sum = 0.0;
        for (int i = 0; i < v_mech.Size(); ++i) {
            sum += lumped_mass_(i) * v_mech(i) * v_mech(i);
        }
        return 0.5 * sum;
    }
    mfem::Vector mv(v_mech.Size());
    mass_mat_->Mult(v_mech, mv);
    return 0.5 * (v_mech * mv);
}

bool FemElasticOperators::reconstruct_mechanical_fields(
    const double *m_parent_soa,
    uint32_t n_parent_nodes,
    const mfem::Vector &u_mech,
    const mfem::Vector &v_mech,
    bool use_lumped_mass,
    MechanicalFieldSnapshotBuffers &out_fields,
    std::string &error,
    const mfem::Vector *p_mech,
    const double *dm_dt_parent_soa,
    const FemPiezoOperators *piezo_ops,
    const mfem::Vector *phi_cond) const
{
    error.clear();
    if (!u_fespace_ || !mesh_space_ || !mesh_space_->submesh) {
        error = "FemElasticOperators::reconstruct_mechanical_fields called before initialize()";
        return false;
    }
    if (n_parent_nodes != mesh_space_->n_parent_vertices ||
        u_mech.Size() != u_fespace_->GetVSize() ||
        v_mech.Size() != u_fespace_->GetVSize()) {
        error = "FemElasticOperators::reconstruct_mechanical_fields buffer size mismatch";
        return false;
    }

    const uint32_t n_mech = mesh_space_->n_mech_vertices;
    out_fields.n_mech_vertices = n_mech;
    out_fields.u_xyz.assign(3u * static_cast<size_t>(n_mech), 0.0);
    out_fields.u_dot_xyz.assign(3u * static_cast<size_t>(n_mech), 0.0);
    out_fields.eps_ten_6.assign(6u * static_cast<size_t>(n_mech), 0.0);
    out_fields.sigma_6.assign(6u * static_cast<size_t>(n_mech), 0.0);
    out_fields.eden_el.assign(static_cast<size_t>(n_mech), 0.0);
    out_fields.eden_mel.assign(static_cast<size_t>(n_mech), 0.0);
    out_fields.eden_kin_el.assign(static_cast<size_t>(n_mech), 0.0);
    out_fields.omega_rot_3.assign(3u * static_cast<size_t>(n_mech), 0.0);
    out_fields.sigma_rot_3.assign(3u * static_cast<size_t>(n_mech), 0.0);
    out_fields.pressure.assign(static_cast<size_t>(n_mech), 0.0);
    out_fields.omega_lat_dot_3.assign(3u * static_cast<size_t>(n_mech), 0.0);
    out_fields.sigma_edh_3.assign(3u * static_cast<size_t>(n_mech), 0.0);
    out_fields.gl_strain_6.assign(6u * static_cast<size_t>(n_mech), 0.0);
    out_fields.pk2_stress_6.assign(6u * static_cast<size_t>(n_mech), 0.0);
    out_fields.pk1_stress_9.assign(9u * static_cast<size_t>(n_mech), 0.0);
    out_fields.interface_energy_j = compute_interface_energy(u_mech);
    out_fields.min_deformation_jacobian = 1.0;
    out_fields.max_green_lagrange_strain = 0.0;
    double min_j_accum = std::numeric_limits<double>::infinity();
    double max_gl_e_accum = 0.0;

    out_fields.phi_e.assign(static_cast<size_t>(n_mech), 0.0);
    out_fields.e_field_3.assign(3u * static_cast<size_t>(n_mech), 0.0);
    out_fields.d_field_3.assign(3u * static_cast<size_t>(n_mech), 0.0);

    const bool have_piezo =
        (piezo_ops != nullptr && piezo_ops->active() &&
         phi_cond != nullptr && phi_cond->Size() == piezo_ops->num_condensed_dofs());
    std::vector<double> phi_raw_piezo;
    if (have_piezo) {
        piezo_ops->expand_condensed_to_raw(*phi_cond, phi_raw_piezo);
    }

    const bool have_th_pressure =
        use_taylor_hood_p2_p1_ && p_fespace_ && p_mech != nullptr &&
        p_mech->Size() == p_fespace_->GetNDofs();
    if (have_th_pressure) {
        const int n_copy = std::min<int>(static_cast<int>(n_mech), p_mech->Size());
        for (int mv = 0; mv < n_copy; ++mv) {
            out_fields.pressure[static_cast<size_t>(mv)] = (*p_mech)(mv);
        }
    }

    // Pack u and u_dot directly in mechanical submesh vertex ordering (matching mech_vertex_to_parent!).
    for (uint32_t mv = 0; mv < n_mech; ++mv) {
        for (int c = 0; c < 3; ++c) {
            const int vdof = u_fespace_->DofToVDof(static_cast<int>(mv), c);
            out_fields.u_xyz[3u * mv + static_cast<size_t>(c)] = u_mech(vdof);
            out_fields.u_dot_xyz[3u * mv + static_cast<size_t>(c)] = v_mech(vdof);
        }
    }

    // Volume-weighted nodal averaging in submesh vertex ordering for strain, stress, energy densities, and rotation.
    std::vector<double> node_weights(static_cast<size_t>(n_mech), 0.0);
    mfem::Mesh &sub = *mesh_space_->submesh;
    mfem::Array<int> vdofs;
    mfem::Array<int> elem_verts;
    mfem::Array<int> p_dofs;
    mfem::Vector m_shape;
    mfem::Vector p_shape;
    mfem::Vector u_shape;
    mfem::DenseMatrix dshape_ref;
    mfem::DenseMatrix dshape_phys;
    mfem::DenseMatrix b_mat;
    mfem::DenseMatrix b_theta;
    std::vector<double> u_loc;
    std::vector<double> v_loc;
    std::vector<double> p_loc;

    const bool spatial_ani = has_spatial_anisotropy_fields();
    const bool spatial_ms = (spatial_mag_.ms_node != nullptr && spatial_mag_.ms_node_len > 0u) ||
                            (spatial_mag_.ms_elem != nullptr && spatial_mag_.ms_elem_len > 0u);
    const bool spatial_alpha = (spatial_mag_.alpha_node != nullptr && spatial_mag_.alpha_node_len > 0u);
    double total_e_mel = 0.0;
    for (int e = 0; e < sub.GetNE(); ++e) {
        const ElasticRegionMaterial *mat = material_for_element(e);
        if (mat == nullptr) {
            continue;
        }
        const mfem::FiniteElement &fe = *u_fespace_->GetFE(e);
        const mfem::Geometry::Type geom = fe.GetGeomType();
        const mfem::FiniteElement *fe_m = m_linear_fec_->FiniteElementForGeometry(geom);
        mfem::ElementTransformation &tr = *sub.GetElementTransformation(e);
        get_element_interleaved_vdofs(*u_fespace_, e, vdofs);
        sub.GetElementVertices(e, elem_verts);

        const int nd = fe.GetDof();
        const int n_el_dofs = 3 * nd;
        const int nv = elem_verts.Size();
        m_shape.SetSize(nv);
        u_shape.SetSize(nd);
        dshape_ref.SetSize(nd, 3);
        dshape_phys.SetSize(nd, 3);

        u_loc.resize(static_cast<size_t>(n_el_dofs));
        v_loc.resize(static_cast<size_t>(n_el_dofs));
        for (int i = 0; i < n_el_dofs; ++i) {
            const int gi = (vdofs[i] >= 0) ? vdofs[i] : (-1 - vdofs[i]);
            const double si = (vdofs[i] >= 0) ? 1.0 : -1.0;
            u_loc[static_cast<size_t>(i)] = si * u_mech(gi);
            v_loc[static_cast<size_t>(i)] = si * v_mech(gi);
        }

        const mfem::FiniteElement *fe_p = nullptr;
        if (have_th_pressure) {
            fe_p = p_fespace_->GetFE(e);
            p_fespace_->GetElementDofs(e, p_dofs);
            p_shape.SetSize(fe_p->GetDof());
            p_loc.resize(static_cast<size_t>(fe_p->GetDof()), 0.0);
            for (int a = 0; a < fe_p->GetDof(); ++a) {
                const int gp = (p_dofs[a] >= 0) ? p_dofs[a] : (-1 - p_dofs[a]);
                const double sp = (p_dofs[a] >= 0) ? 1.0 : -1.0;
                p_loc[static_cast<size_t>(a)] = sp * (*p_mech)(gp);
            }
        }

        const int q_order = coupling_quadrature_order(fe, *mat);
        const mfem::IntegrationRule &ir = mfem::IntRules.Get(geom, q_order);

        const auto mean_gradient = bbar_mean_gradient(e);
        const auto *stiffness_rule = mean_gradient.empty() ? nullptr : &mfem::IntRules.Get(geom, 2 * fe.GetOrder());
        const int nq = ir.GetNPoints();
        const int total_rows = nq + (stiffness_rule ? stiffness_rule->GetNPoints() : 0);
        for (int q = 0; q < total_rows; ++q) {
            const bool stiffness_row = q >= nq;
            const auto &ip = stiffness_row ? stiffness_rule->IntPoint(q - nq) : ir.IntPoint(q);
            tr.SetIntPoint(&ip);
            fe_m->CalcShape(ip, m_shape);
            fe.CalcShape(ip, u_shape);
            fe.CalcDShape(ip, dshape_ref);
            mfem::Mult(dshape_ref, tr.InverseJacobian(), dshape_phys);
            build_standard_b_matrix(dshape_phys, b_mat);
            if (stiffness_row) apply_bbar_mean(dshape_phys, mean_gradient, b_mat);

            const double w = ip.weight * tr.Weight();

            Vec6 eps_v{}, eps_rate{};
            const bool viscous = mat->has_kelvin_voigt || mat->rayleigh_beta_s > 0.0;
            for (int r = 0; r < 6; ++r) {
                for (int i = 0; i < n_el_dofs; ++i) {
                    const double b = b_mat(r, i);
                    eps_v[r] += b * u_loc[i];
                    if (viscous) eps_rate[r] += b * v_loc[i];
                }
            }
            Vec6 sig_tot{};
            Vec6 gl_e_ten_q{};
            Vec6 pk2_s_q{};
            std::array<double, 9> pk1_p_q{};
            double eden_el_q = 0.0;
            if (!stiffness_rule || stiffness_row) {
                if (mat->is_green_lagrange()) {
                    const Mat3 grad_u = compute_disp_gradient_3x3(dshape_phys, u_loc);
                    GreenLagrangePointEval gl{};
                    if (!evaluate_green_lagrange_point(grad_u, *mat, false, gl)) {
                        error = "element_inversion_negative_jacobian: det(F) = " +
                                std::to_string(gl.J) + " <= 0 during field reconstruction at element " +
                                std::to_string(e);
                        return false;
                    }
                    min_j_accum = std::min(min_j_accum, gl.J);
                    max_gl_e_accum = std::max(max_gl_e_accum, gl.max_abs_e);
                    eps_v = gl.E_voigt;
                    gl_e_ten_q = gl.E_ten;
                    pk2_s_q = gl.S_voigt;
                    pk1_p_q = gl.P_row9;
                    eden_el_q = gl.psi_j_m3;
                    for (int r = 0; r < 6; ++r) {
                        double sig_vis = 0.0;
                        if (viscous) {
                            for (int k = 0; k < 6; ++k) {
                                const double eta = (mat->has_kelvin_voigt ? mat->eta_lab[r][k] : 0.0) +
                                                   mat->rayleigh_beta_s * mat->c_lab[r][k];
                                sig_vis += eta * eps_rate[k];
                            }
                        }
                        sig_tot[r] = gl.S_voigt[r] + sig_vis;
                    }
                } else if (have_th_pressure) {
                    fe_p->CalcShape(ip, p_shape);
                    double p_q = 0.0;
                    for (int a = 0; a < fe_p->GetDof(); ++a) {
                        p_q += p_shape(a) * p_loc[static_cast<size_t>(a)];
                    }
                    for (int r = 0; r < 6; ++r) {
                        double sig_red = 0.0, sig_vis = 0.0;
                        for (int k = 0; k < 6; ++k) {
                            sig_red += mat->c_red_lab[r][k] * eps_v[k];
                            if (viscous) {
                                const double eta = (mat->has_kelvin_voigt ? mat->eta_lab[r][k] : 0.0) +
                                                   mat->rayleigh_beta_s * mat->c_red_lab[r][k];
                                sig_vis += eta * eps_rate[k];
                            }
                        }
                        eden_el_q += 0.5 * eps_v[r] * sig_red;
                        const double p_term = (r < 3) ? (-p_q) : 0.0;
                        sig_tot[r] = sig_red + p_term + sig_vis;
                    }
                    eden_el_q += 0.5 * (p_q * p_q) / mat->lambda_split_pa;
                    gl_e_ten_q = {eps_v[0], eps_v[1], eps_v[2], 0.5 * eps_v[3], 0.5 * eps_v[4], 0.5 * eps_v[5]};
                    pk2_s_q = sig_tot;
                    pk1_p_q = {sig_tot[0], sig_tot[5], sig_tot[4],
                               sig_tot[5], sig_tot[1], sig_tot[3],
                               sig_tot[4], sig_tot[3], sig_tot[2]};
                } else {
                    for (int r = 0; r < 6; ++r) {
                        double sig_el = 0.0, sig_vis = 0.0;
                        for (int k = 0; k < 6; ++k) {
                            sig_el += mat->c_lab[r][k] * eps_v[k];
                            if (viscous) {
                                const double eta = (mat->has_kelvin_voigt ? mat->eta_lab[r][k] : 0.0) +
                                                   mat->rayleigh_beta_s * mat->c_lab[r][k];
                                sig_vis += eta * eps_rate[k];
                            }
                        }
                        eden_el_q += 0.5 * eps_v[r] * sig_el;
                        sig_tot[r] = sig_el + sig_vis;
                    }
                    gl_e_ten_q = {eps_v[0], eps_v[1], eps_v[2], 0.5 * eps_v[3], 0.5 * eps_v[4], 0.5 * eps_v[5]};
                    pk2_s_q = sig_tot;
                    pk1_p_q = {sig_tot[0], sig_tot[5], sig_tot[4],
                               sig_tot[5], sig_tot[1], sig_tot[3],
                               sig_tot[4], sig_tot[3], sig_tot[2]};
                }
            }
            if (stiffness_row) {
                for (int a = 0; a < nv; ++a) {
                    const size_t v = elem_verts[a];
                    const double wa = w * m_shape(a);
                    out_fields.eden_el[v] += wa * eden_el_q;
                    for (int r = 0; r < 6; ++r) out_fields.sigma_6[6*v + r] += wa * sig_tot[r];
                }
                continue;
            }
            build_rotation_b_theta(dshape_phys, b_theta);
            Vec3 theta_q{0.0, 0.0, 0.0};
            Vec3 omega_lat_q{0.0, 0.0, 0.0};
            for (int r = 0; r < 3; ++r) {
                double su = 0.0, sv = 0.0;
                for (int i = 0; i < n_el_dofs; ++i) {
                    const double br = b_theta(r, i);
                    su += br * u_loc[static_cast<size_t>(i)];
                    sv += br * v_loc[static_cast<size_t>(i)];
                }
                theta_q[static_cast<size_t>(r)] = su;
                omega_lat_q[static_cast<size_t>(r)] = sv;
            }
            Vec3 v_q{0.0, 0.0, 0.0};
            for (int a = 0; a < nd; ++a) {
                const double sa = u_shape(a);
                v_q[0] += sa * v_loc[static_cast<size_t>(3 * a + 0)];
                v_q[1] += sa * v_loc[static_cast<size_t>(3 * a + 1)];
                v_q[2] += sa * v_loc[static_cast<size_t>(3 * a + 2)];
            }
            Vec3 m_q{0.0, 0.0, 0.0};
            Vec3 dm_dt_q{0.0, 0.0, 0.0};
            if (m_parent_soa != nullptr && mat->is_ferromagnet) {
                for (int a = 0; a < nv; ++a) {
                    const uint32_t pv = mesh_space_->mech_vertex_to_parent[static_cast<size_t>(elem_verts[a])];
                    const double sa = m_shape(a);
                    m_q[0] += sa * m_parent_soa[0u * n_parent_nodes + pv];
                    m_q[1] += sa * m_parent_soa[1u * n_parent_nodes + pv];
                    m_q[2] += sa * m_parent_soa[2u * n_parent_nodes + pv];
                    if (dm_dt_parent_soa != nullptr) {
                        dm_dt_q[0] += sa * dm_dt_parent_soa[0u * n_parent_nodes + pv];
                        dm_dt_q[1] += sa * dm_dt_parent_soa[1u * n_parent_nodes + pv];
                        dm_dt_q[2] += sa * dm_dt_parent_soa[2u * n_parent_nodes + pv];
                    }
                }
            }

            Vec6 sig_mel{0.0, 0.0, 0.0, 0.0, 0.0, 0.0};
            double eden_mel_q = 0.0;
            Vec3 unused_neg{};
            if (mat->is_ferromagnet && mat->mel_kind != MagnetostrictionKind::None) {
                sig_mel = evaluate_symmetric_mel_stress_lab(*mat, m_q);
                evaluate_symmetric_mel_energy_and_neg_dm(*mat, m_q, eps_v, eden_mel_q, unused_neg);
            }
            const bool need_local_mat =
                mat->is_ferromagnet &&
                ((mat->include_lattice_rotation && spatial_ani) ||
                 (mat->include_shape_rotation && spatial_ms) ||
                 (mat->include_barnett_gyromagnetic && (spatial_ms || spatial_alpha)));
            const ElasticRegionMaterial local_mat = need_local_mat
                ? resolve_local_material_at_qp(e, elem_verts, m_shape, *mat)
                : *mat;

            MelcherRotationalPointEval rot{};
            if (mat->is_ferromagnet && mat->include_lattice_rotation) {
                rot = evaluate_melcher_rotational_coupling(local_mat, m_q, theta_q);
                eden_mel_q += rot.energy_density_j_m3;
            }
            ShapeRotationPointEval shp{};
            if (mat->is_ferromagnet && mat->include_shape_rotation) {
                const Mat3 g_q = compute_disp_gradient_3x3(dshape_phys, u_loc);
                shp = evaluate_shape_rotation_coupling(local_mat, m_q, g_q);
                eden_mel_q += shp.energy_density_j_m3;
            }
            BarnettEdhPointEval edh{};
            if (mat->is_ferromagnet && mat->include_barnett_gyromagnetic) {
                edh = evaluate_barnett_edh_stress(local_mat, m_q, dm_dt_q, omega_lat_q);
            }
            total_e_mel += w * eden_mel_q;

            const double eden_kin_q =
                0.5 * mat->density_kg_m3 * (v_q[0] * v_q[0] + v_q[1] * v_q[1] + v_q[2] * v_q[2]);

            // Tensor shear strain for export (0700 §2.2: no factor of 2 on shear components!).
            const Vec6 eps_ten{
                eps_v[0], eps_v[1], eps_v[2],
                0.5 * eps_v[3], 0.5 * eps_v[4], 0.5 * eps_v[5],
            };
            Vec6 sig_piezo{0.0, 0.0, 0.0, 0.0, 0.0, 0.0};
            if (have_piezo) {
                piezo_ops->evaluate_element_piezo_stress_at_ip(e, ip, tr, phi_raw_piezo, sig_piezo);
            }
            for (int r = 0; r < 6; ++r) {
                sig_tot[r] += sig_mel[r] + shp.sigma_shape_sym_voigt[static_cast<size_t>(r)] + sig_piezo[r];
            }
            const Mat3 omega = axial_theta_to_omega_tensor(theta_q);
            const Vec3 omega_3{omega[1][2], omega[0][2], omega[0][1]};
            const Vec3 sig_rot_3{
                rot.sigma_rot[1][2] + shp.sigma_shape_rot[1][2],
                rot.sigma_rot[0][2] + shp.sigma_shape_rot[0][2],
                rot.sigma_rot[0][1] + shp.sigma_shape_rot[0][1],
            };

            for (int a = 0; a < nv; ++a) {
                const uint32_t mv = static_cast<uint32_t>(elem_verts[a]);
                const double wa = w * m_shape(a);
                node_weights[mv] += wa;
                for (int r = 0; r < 6; ++r) {
                    out_fields.eps_ten_6[6u * mv + static_cast<size_t>(r)] += wa * eps_ten[static_cast<size_t>(r)];
                    out_fields.sigma_6[6u * mv + static_cast<size_t>(r)] += wa * sig_tot[static_cast<size_t>(r)];
                    out_fields.gl_strain_6[6u * mv + static_cast<size_t>(r)] += wa * gl_e_ten_q[static_cast<size_t>(r)];
                    out_fields.pk2_stress_6[6u * mv + static_cast<size_t>(r)] += wa * pk2_s_q[static_cast<size_t>(r)];
                }
                for (int r = 0; r < 9; ++r) {
                    out_fields.pk1_stress_9[9u * mv + static_cast<size_t>(r)] += wa * pk1_p_q[static_cast<size_t>(r)];
                }
                out_fields.eden_el[mv] += wa * eden_el_q;
                out_fields.eden_mel[mv] += wa * eden_mel_q;
                out_fields.eden_kin_el[mv] += wa * eden_kin_q;
                for (int c = 0; c < 3; ++c) {
                    out_fields.omega_rot_3[3u * mv + static_cast<size_t>(c)] += wa * omega_3[static_cast<size_t>(c)];
                    out_fields.sigma_rot_3[3u * mv + static_cast<size_t>(c)] += wa * sig_rot_3[static_cast<size_t>(c)];
                    out_fields.omega_lat_dot_3[3u * mv + static_cast<size_t>(c)] += wa * omega_lat_q[static_cast<size_t>(c)];
                    out_fields.sigma_edh_3[3u * mv + static_cast<size_t>(c)] += wa * edh.sigma_edh_3[static_cast<size_t>(c)];
                }
            }
        }
    }

    for (uint32_t mv = 0; mv < n_mech; ++mv) {
        if (node_weights[mv] > 0.0) {
            const double inv = 1.0 / node_weights[mv];
            for (int r = 0; r < 6; ++r) {
                out_fields.eps_ten_6[6u * mv + static_cast<size_t>(r)] *= inv;
                out_fields.sigma_6[6u * mv + static_cast<size_t>(r)] *= inv;
                out_fields.gl_strain_6[6u * mv + static_cast<size_t>(r)] *= inv;
                out_fields.pk2_stress_6[6u * mv + static_cast<size_t>(r)] *= inv;
            }
            for (int r = 0; r < 9; ++r) {
                out_fields.pk1_stress_9[9u * mv + static_cast<size_t>(r)] *= inv;
            }
            out_fields.eden_el[mv] *= inv;
            out_fields.eden_mel[mv] *= inv;
            out_fields.eden_kin_el[mv] *= inv;
            for (int c = 0; c < 3; ++c) {
                out_fields.omega_rot_3[3u * mv + static_cast<size_t>(c)] *= inv;
                out_fields.sigma_rot_3[3u * mv + static_cast<size_t>(c)] *= inv;
                out_fields.omega_lat_dot_3[3u * mv + static_cast<size_t>(c)] *= inv;
                out_fields.sigma_edh_3[3u * mv + static_cast<size_t>(c)] *= inv;
            }
        }
    }

    out_fields.e_el_j = compute_elastic_energy(u_mech, have_th_pressure ? p_mech : nullptr);
    out_fields.e_kin_el_j = compute_kinetic_energy(v_mech, use_lumped_mass);
    out_fields.e_mel_j = total_e_mel;
    out_fields.interface_energy_j = compute_interface_energy(u_mech);
    out_fields.min_deformation_jacobian = std::isfinite(min_j_accum) ? min_j_accum : 1.0;
    out_fields.max_green_lagrange_strain = max_gl_e_accum;
    if (have_piezo) {
        if (!piezo_ops->reconstruct_piezo_fields(
                u_mech, *phi_cond, out_fields.phi_e, out_fields.e_field_3, out_fields.d_field_3, error)) {
            return false;
        }
    }
    return true;
}

} // namespace fullmag::fem

#endif // FULLMAG_HAS_MFEM_STACK
