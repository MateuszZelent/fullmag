/*
 * FEM CPU elastic operators implementation:
 * MITC6/ANS + EAS-1 on Prism6 (6-pt stiffness, 12-pt magnetoelastic RHS/adjoint),
 * B-bar (P2/P0) on Tet10/Hex8, HRZ lumped mass, Kelvin-Voigt/Rayleigh/ABL/LK damping,
 * Melcher O(omega^2) rotational stiffness & exact discrete variational adjoint.
 */

#include "cpu/mfem/mechanics/elastic_operators.hpp"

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

    for (int q = 0; q < ir.GetNPoints(); ++q) {
        const mfem::IntegrationPoint &ip = ir.IntPoint(q);
        tr.SetIntPoint(&ip);
        fe.CalcDShape(ip, dshape_ref);
        mfem::Mult(dshape_ref, tr.InverseJacobian(), dshape_phys);
        build_standard_b_matrix(dshape_phys, b_mat);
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
    if (fe.GetGeomType() != mfem::Geometry::PRISM || fe.GetDof() != 6) {
        return false;
    }

    // Quadrature rule: IntRules.Get(Geometry::PRISM, 2) => 3 x 2 = 6 Gauss points!
    const mfem::IntegrationRule &ir = mfem::IntRules.Get(mfem::Geometry::PRISM, 2);
    if (ir.GetNPoints() < 6) {
        return false;
    }

    // Center Jacobian J_0 at (1/3, 1/3, 1/2) for EAS-1 thickness enhancement (2*t - 1).
    mfem::IntegrationPoint ip_center;
    ip_center.Set3(1.0 / 3.0, 1.0 / 3.0, 0.5);
    tr.SetIntPoint(&ip_center);
    const double det_j0 = tr.Weight();
    mfem::DenseMatrix inv_j0 = tr.InverseJacobian();
    if (!std::isfinite(det_j0) || !(det_j0 > 0.0)) {
        return false;
    }
    // Compute normalized physical Voigt strain direction for covariant e_tt enhancement at center:
    // e_cov_enh = [0, 0, 1, 0, 0, 0] -> pushed forward via J0^{-T} (e3 e3^T) J0^{-1}.
    double e_cov_tt_unit[6] = {0.0, 0.0, 1.0, 0.0, 0.0, 0.0};
    double e_phys_tt_unit[6] = {};
    covariant_voigt_to_physical_voigt(e_cov_tt_unit, inv_j0, e_phys_tt_unit);
    // Normalize so on any prism height h_z, alpha_e stays O(1); on unit prism (J0=I), norm == 1!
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

    // Group integration points by their distinct t-levels (2 levels for 3x2 rule).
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

    // 19 x 19 augmented stiffness matrix: DOFs 0..17 = 6 nodes * 3 comps (byVDIM), DOF 18 = EAS-1 alpha_e.
    mfem::DenseMatrix k_aug(19, 19);
    k_aug = 0.0;

    mfem::DenseMatrix dshape_ref(6, 3);
    mfem::DenseMatrix b_aug(6, 19);

    // Three triangle edge midpoints M_1=(0.5, 0), M_2=(0.5, 0.5), M_3=(0, 0.5)
    // and their tangents t_1=(1, 0), t_2=(-1, 1), t_3=(0, -1).
    constexpr double edge_r[3] = {0.5, 0.5, 0.0};
    constexpr double edge_s[3] = {0.0, 0.5, 0.5};
    constexpr double edge_tr[3] = {1.0, -1.0, 0.0};
    constexpr double edge_ts[3] = {0.0, 1.0, -1.0};

    for (const auto &lvl : levels) {
        // Sample covariant edge-tangent transverse shear q_e(col) for each of the 18 displacement DOFs.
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

        // Exact closed-form RT0/Nedelec reconstruction:
        //   gamma_rt^ANS(r, s) = a - s * c_ans
        //   gamma_st^ANS(r, s) = b + r * c_ans
        // where a = q1, b = -q3, c_ans = q1 + q2 + q3.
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
                    e_cov[0] = gr_c * nr;                  // e_rr
                    e_cov[1] = gs_c * ns;                  // e_ss
                    e_cov[2] = gt_c * nt;                  // e_tt
                    e_cov[3] = b_ans[col] + ip.x * c_ans[col]; // gamma_st^ANS
                    e_cov[4] = a_ans[col] - ip.y * c_ans[col]; // gamma_rt^ANS
                    e_cov[5] = gr_c * ns + gs_c * nr;      // gamma_rs

                    double e_phys[6];
                    covariant_voigt_to_physical_voigt(e_cov, inv_j, e_phys);
                    for (int r = 0; r < 6; ++r) {
                        b_aug(r, col) = e_phys[r];
                    }
                }
            }

            // EAS-1 enhanced thickness column (col 18): (det_j0 / det_j) * (2*t - 1) * e_phys_tt_unit
            const double eas_scale = (det_j0 / det_j) * (2.0 * ip.z - 1.0);
            for (int r = 0; r < 6; ++r) {
                b_aug(r, 18) = eas_scale * e_phys_tt_unit[r];
            }

            const double w = ip.weight * det_j;
            accumulate_bt_c_b(b_aug, c_lab, w, k_aug);
        }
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
    return use_mitc6_ans_eas_ && mesh_space_ != nullptr && mesh_space_->fe_order == 1 &&
           geom == mfem::Geometry::PRISM;
}

bool FemElasticOperators::element_uses_b_bar(
    mfem::Geometry::Type geom,
    const ElasticRegionMaterial &mat) const noexcept
{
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
    if (!mat.has_sponge_abl || mat.abl_eta_max_per_s <= 0.0 ||
        mat.abl_thickness_m <= 0.0 || mat.abl_face_mask == 0u || !mesh_space_) {
        return 0.0;
    }
    const uint32_t marker = static_cast<uint32_t>(mesh_space_->submesh->GetAttribute(elem_idx));
    auto it_min = mesh_space_->region_bbox_min.find(marker);
    auto it_max = mesh_space_->region_bbox_max.find(marker);
    const Vec3 bmin = (it_min != mesh_space_->region_bbox_min.end())
        ? it_min->second
        : mesh_space_->mech_bbox_min;
    const Vec3 bmax = (it_max != mesh_space_->region_bbox_max.end())
        ? it_max->second
        : mesh_space_->mech_bbox_max;

    double max_s = 0.0;
    for (int f = 0; f < 6; ++f) {
        if ((mat.abl_face_mask & (1u << f)) == 0u) {
            continue;
        }
        const int axis = f / 2;
        const bool is_max = (f % 2) == 1;
        const double dist_from_face = is_max ? (bmax[axis] - x_phys[axis]) : (x_phys[axis] - bmin[axis]);
        if (dist_from_face < mat.abl_thickness_m) {
            const double depth = std::clamp(1.0 - dist_from_face / mat.abl_thickness_m, 0.0, 1.0);
            max_s = std::max(max_s, std::pow(depth, mat.abl_exponent));
        }
    }
    return mat.abl_eta_max_per_s * max_s;
}

bool FemElasticOperators::initialize(
    const MechanicalSubMeshSpace &mesh_space,
    const std::vector<ElasticRegionMaterial> &materials,
    const MechanicalConstraintSet &constraints,
    bool use_mitc6_ans_eas,
    bool use_b_bar_sri,
    std::string &error)
{
    error.clear();
    if (!mesh_space.submesh) {
        error = "FemElasticOperators::initialize requires a built MechanicalSubMeshSpace";
        return false;
    }
    mesh_space_ = &mesh_space;
    constraints_ = constraints;
    use_mitc6_ans_eas_ = use_mitc6_ans_eas;
    use_b_bar_sri_ = use_b_bar_sri;
    materials_by_marker_.clear();
    has_any_rotation_ = false;

    for (const auto &mat : materials) {
        materials_by_marker_[mat.element_marker] = mat;
        if (mat.is_ferromagnet && mat.include_lattice_rotation &&
            (mat.ku1_j_m3 != 0.0 || mat.ku2_j_m3 != 0.0 || mat.kc1_j_m3 != 0.0)) {
            has_any_rotation_ = true;
        }
    }

    // Validate Poisson ratio locking guards for every mechanical element BEFORE assembly.
    for (int e = 0; e < mesh_space_->submesh->GetNE(); ++e) {
        const ElasticRegionMaterial *mat = material_for_element(e);
        if (mat == nullptr) {
            error = "FemElasticOperators: submesh element has no matching ElasticRegionMaterial";
            return false;
        }
        const mfem::Geometry::Type geom = mesh_space_->submesh->GetElementGeometry(e);
        if (geom == mfem::Geometry::TETRAHEDRON) {
            if (mat->nu_eff >= 0.499 - 1e-12) {
                error =
                    "incompressible_taylor_hood_deferred_to_v2_1: tetrahedral element with nu_eff >= 0.499 "
                    "is rejected (mixed u-p Taylor-Hood deferred to v2.1)";
                return false;
            }
            if (mesh_space_->fe_order == 1 && mat->nu_eff >= 0.48 - 1e-12) {
                error =
                    "tet4_volumetric_locking_blocked_for_nu_ge_0_48: linear Tet4 with nu_eff >= 0.48 "
                    "is blocked due to volumetric locking; use Tet10 (order=2) with B-bar or Prism6/Hex8";
                return false;
            }
        }
    }

    fec_ = std::make_unique<mfem::H1_FECollection>(mesh_space_->fe_order, 3);
    // Ordering::byVDIM: [ux, uy, uz] contiguous per node (required by HypreBoomerAMG::SetElasticityOptions!).
    u_fespace_ = std::make_unique<mfem::FiniteElementSpace>(
        mesh_space_->submesh.get(), fec_.get(), 3, mfem::Ordering::byVDIM);
    m_linear_fec_ = std::make_unique<mfem::H1_FECollection>(1, 3);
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

    mfem::Mesh &sub = *mesh_space_->submesh;
    mfem::Array<int> vdofs;
    mfem::Vector shape;
    mfem::DenseMatrix ke;
    mfem::DenseMatrix de_kv;
    mfem::DenseMatrix me;
    mfem::DenseMatrix de_mass;
    mfem::Vector x_phys(3);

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
            if (mat->has_sponge_abl) {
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

        // 2. Stiffness K_e (MITC6/ANS + EAS-1 on Prism6, B-bar on Tet10/Hex8, or standard).
        const bool do_mitc6 = element_uses_mitc6_eas1(geom);
        const bool do_bbar = !do_mitc6 && element_uses_b_bar(geom, *mat);
        if (do_mitc6) {
            if (!compute_prism6_mitc6_eas1_element_stiffness(tr, fe, mat->c_lab, ke)) {
                error = "FemElasticOperators: Prism6 MITC6/ANS + EAS-1 stiffness assembly failed";
                return false;
            }
        } else {
            assemble_element_stiffness_standard_or_bbar(tr, fe, mat->c_lab, do_bbar, ke);
        }
        scatter_element_matrix(vdofs, ke, *stiff_mat_);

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

    mass_mat_->Finalize();
    stiff_mat_->Finalize();
    damp_mat_->Finalize();

    // Verify lumped mass positivity on every mechanical DOF.
    for (int i = 0; i < n_vdofs; ++i) {
        if (!std::isfinite(lumped_mass_(i)) || !(lumped_mass_(i) > 0.0)) {
            error = "FemElasticOperators: lumped mass matrix has non-positive diagonal entry";
            return false;
        }
    }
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
    mfem::DenseMatrix k_rot_e;

    for (int e = 0; e < sub.GetNE(); ++e) {
        const ElasticRegionMaterial *mat = material_for_element(e);
        if (mat == nullptr || !mat->is_ferromagnet || !mat->include_lattice_rotation) {
            continue;
        }
        if (mat->ku1_j_m3 == 0.0 && mat->ku2_j_m3 == 0.0 && mat->kc1_j_m3 == 0.0) {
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

        const bool has_4th = (mat->kc1_j_m3 != 0.0 || mat->ku2_j_m3 != 0.0);
        const int q_order = magnetoelastic_quadrature_order(geom, 1, fe.GetOrder(), has_4th);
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
            const MelcherRotationalPointEval rot =
                evaluate_melcher_rotational_coupling(*mat, m_q, {0.0, 0.0, 0.0});

            fe.CalcDShape(ip, dshape_ref);
            mfem::Mult(dshape_ref, tr.InverseJacobian(), dshape_phys);
            build_rotation_b_theta(dshape_phys, b_theta);

            const double w = ip.weight * tr.Weight();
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

    for (int e = 0; e < sub.GetNE(); ++e) {
        const ElasticRegionMaterial *mat = material_for_element(e);
        if (mat == nullptr || !mat->is_ferromagnet) {
            continue;
        }
        const bool has_sym = (mat->mel_kind != MagnetostrictionKind::None);
        const bool has_rot = mat->include_lattice_rotation &&
            (mat->ku1_j_m3 != 0.0 || mat->ku2_j_m3 != 0.0 || mat->kc1_j_m3 != 0.0);
        if (!has_sym && !has_rot) {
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
        const bool has_4th = has_rot && (mat->kc1_j_m3 != 0.0 || mat->ku2_j_m3 != 0.0);
        const int q_order = magnetoelastic_quadrature_order(geom, 1, fe.GetOrder(), has_4th);
        const mfem::IntegrationRule &ir = mfem::IntRules.Get(geom, q_order);

        std::vector<double> fe_loc(static_cast<size_t>(n_el_dofs), 0.0);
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
                // First-order rotational torque tau_rot^(1) = g x m (where e_rot^(1) = tau_rot^(1) . theta).
                // Contribution to f_mel = -d(E_rot^(1))/du = -int B_theta^T (g x m) dV.
                // Note: sigma_rot^(1) : grad(w) == tau_rot^(1) . theta(w)!
                const MelcherRotationalPointEval rot =
                    evaluate_melcher_rotational_coupling(*mat, m_q, {0.0, 0.0, 0.0});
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
    // Track per-node weighted Ms * V_a (fallback to element volume if parent_node_volumes empty).
    std::vector<double> node_mu0_ms_vol(static_cast<size_t>(n_parent_nodes), 0.0);
    std::vector<double> fallback_vol(static_cast<size_t>(n_parent_nodes), 0.0);

    mfem::Mesh &sub = *mesh_space_->submesh;
    mfem::Array<int> vdofs;
    mfem::Array<int> elem_verts;
    mfem::Vector m_shape;
    mfem::DenseMatrix dshape_ref;
    mfem::DenseMatrix dshape_phys;
    mfem::DenseMatrix b_mat;
    mfem::DenseMatrix b_theta;

    double total_e_mel = 0.0;
    for (int e = 0; e < sub.GetNE(); ++e) {
        const ElasticRegionMaterial *mat = material_for_element(e);
        if (mat == nullptr || !mat->is_ferromagnet) {
            continue;
        }
        const bool has_sym = (mat->mel_kind != MagnetostrictionKind::None);
        const bool has_rot = mat->include_lattice_rotation &&
            (mat->ku1_j_m3 != 0.0 || mat->ku2_j_m3 != 0.0 || mat->kc1_j_m3 != 0.0);
        if (!has_sym && !has_rot) {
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

        std::vector<double> u_loc(static_cast<size_t>(n_el_dofs), 0.0);
        for (int i = 0; i < n_el_dofs; ++i) {
            const int gi = (vdofs[i] >= 0) ? vdofs[i] : (-1 - vdofs[i]);
            const double si = (vdofs[i] >= 0) ? 1.0 : -1.0;
            u_loc[static_cast<size_t>(i)] = si * u_mech(gi);
        }

        // MUST use the EXACT same quadrature rule as assemble_magnetoelastic_rhs for zero adjoint mismatch!
        const bool has_4th = has_rot && (mat->kc1_j_m3 != 0.0 || mat->ku2_j_m3 != 0.0);
        const int q_order = magnetoelastic_quadrature_order(geom, 1, fe.GetOrder(), has_4th);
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
                const MelcherRotationalPointEval rot =
                    evaluate_melcher_rotational_coupling(*mat, m_q, theta_q);
                e_q += rot.energy_density_j_m3;
                for (int c = 0; c < 3; ++c) {
                    neg_de_dm_q[static_cast<size_t>(c)] += rot.neg_de_rot_dm[static_cast<size_t>(c)];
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
                fallback_vol[pv] += wa;
                if (mat->ms_a_m > 0.0) {
                    node_mu0_ms_vol[pv] += wa * kMu0 * mat->ms_a_m;
                }
            }
        }
    }

    // Divide -dE_mel_h/dm_a by mu0 * Ms * V_a to obtain H_mel in [A/m].
    for (uint32_t pv = 0; pv < n_parent_nodes; ++pv) {
        double denom = node_mu0_ms_vol[pv];
        if (parent_node_volumes.size() == n_parent_nodes &&
            parent_node_volumes[pv] > 0.0 && fallback_vol[pv] > 0.0 && denom > 0.0) {
            // Preserve exact per-node Ms ratio while aligning with parent magnetic mass V_a.
            const double eff_mu0_ms = denom / fallback_vol[pv];
            denom = eff_mu0_ms * parent_node_volumes[pv];
        }
        if (denom > 0.0) {
            const double inv = 1.0 / denom;
            out_h_mel_soa[0u * n_parent_nodes + pv] *= inv;
            out_h_mel_soa[1u * n_parent_nodes + pv] *= inv;
            out_h_mel_soa[2u * n_parent_nodes + pv] *= inv;
        } else {
            out_h_mel_soa[0u * n_parent_nodes + pv] = 0.0;
            out_h_mel_soa[1u * n_parent_nodes + pv] = 0.0;
            out_h_mel_soa[2u * n_parent_nodes + pv] = 0.0;
        }
    }

    out_e_mel_j = total_e_mel;
    return true;
}

double FemElasticOperators::compute_elastic_energy(const mfem::Vector &u_mech) const {
    if (!stiff_mat_ || u_mech.Size() != stiff_mat_->Height()) {
        return 0.0;
    }
    mfem::Vector ku(u_mech.Size());
    stiff_mat_->Mult(u_mech, ku);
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
    std::string &error) const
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

    out_fields.n_parent_nodes = n_parent_nodes;
    out_fields.u_xyz.assign(3u * static_cast<size_t>(n_parent_nodes), 0.0);
    out_fields.u_dot_xyz.assign(3u * static_cast<size_t>(n_parent_nodes), 0.0);
    out_fields.eps_ten_6.assign(6u * static_cast<size_t>(n_parent_nodes), 0.0);
    out_fields.sigma_6.assign(6u * static_cast<size_t>(n_parent_nodes), 0.0);
    out_fields.eden_el.assign(static_cast<size_t>(n_parent_nodes), 0.0);
    out_fields.eden_mel.assign(static_cast<size_t>(n_parent_nodes), 0.0);
    out_fields.eden_kin_el.assign(static_cast<size_t>(n_parent_nodes), 0.0);
    out_fields.omega_rot_3.assign(3u * static_cast<size_t>(n_parent_nodes), 0.0);
    out_fields.sigma_rot_3.assign(3u * static_cast<size_t>(n_parent_nodes), 0.0);

    // Scatter u and u_dot directly from submesh vertices -> parent vertices via mech_vertex_to_parent!
    for (uint32_t mv = 0; mv < mesh_space_->n_mech_vertices; ++mv) {
        const uint32_t pv = mesh_space_->mech_vertex_to_parent[mv];
        for (int c = 0; c < 3; ++c) {
            const int vdof = u_fespace_->DofToVDof(static_cast<int>(mv), c);
            out_fields.u_xyz[3u * pv + static_cast<size_t>(c)] = u_mech(vdof);
            out_fields.u_dot_xyz[3u * pv + static_cast<size_t>(c)] = v_mech(vdof);
        }
    }

    // Volume-weighted nodal averaging for strain, stress, energy densities, and rotation fields.
    std::vector<double> node_weights(static_cast<size_t>(n_parent_nodes), 0.0);
    mfem::Mesh &sub = *mesh_space_->submesh;
    mfem::Array<int> vdofs;
    mfem::Array<int> elem_verts;
    mfem::Vector m_shape;
    mfem::Vector u_shape;
    mfem::DenseMatrix dshape_ref;
    mfem::DenseMatrix dshape_phys;
    mfem::DenseMatrix b_mat;
    mfem::DenseMatrix b_theta;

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

        std::vector<double> u_loc(static_cast<size_t>(n_el_dofs), 0.0);
        std::vector<double> v_loc(static_cast<size_t>(n_el_dofs), 0.0);
        for (int i = 0; i < n_el_dofs; ++i) {
            const int gi = (vdofs[i] >= 0) ? vdofs[i] : (-1 - vdofs[i]);
            const double si = (vdofs[i] >= 0) ? 1.0 : -1.0;
            u_loc[static_cast<size_t>(i)] = si * u_mech(gi);
            v_loc[static_cast<size_t>(i)] = si * v_mech(gi);
        }

        const bool has_4th = mat->include_lattice_rotation &&
            (mat->kc1_j_m3 != 0.0 || mat->ku2_j_m3 != 0.0);
        const int q_order = magnetoelastic_quadrature_order(geom, 1, fe.GetOrder(), has_4th);
        const mfem::IntegrationRule &ir = mfem::IntRules.Get(geom, q_order);

        for (int q = 0; q < ir.GetNPoints(); ++q) {
            const mfem::IntegrationPoint &ip = ir.IntPoint(q);
            tr.SetIntPoint(&ip);
            fe_m->CalcShape(ip, m_shape);
            fe.CalcShape(ip, u_shape);
            fe.CalcDShape(ip, dshape_ref);
            mfem::Mult(dshape_ref, tr.InverseJacobian(), dshape_phys);
            build_standard_b_matrix(dshape_phys, b_mat);
            build_rotation_b_theta(dshape_phys, b_theta);

            const double w = ip.weight * tr.Weight();

            Vec6 eps_v{0.0, 0.0, 0.0, 0.0, 0.0, 0.0};
            for (int r = 0; r < 6; ++r) {
                double s = 0.0;
                for (int i = 0; i < n_el_dofs; ++i) {
                    s += b_mat(r, i) * u_loc[static_cast<size_t>(i)];
                }
                eps_v[static_cast<size_t>(r)] = s;
            }
            Vec3 theta_q{0.0, 0.0, 0.0};
            for (int r = 0; r < 3; ++r) {
                double s = 0.0;
                for (int i = 0; i < n_el_dofs; ++i) {
                    s += b_theta(r, i) * u_loc[static_cast<size_t>(i)];
                }
                theta_q[static_cast<size_t>(r)] = s;
            }
            Vec3 v_q{0.0, 0.0, 0.0};
            for (int a = 0; a < nd; ++a) {
                const double sa = u_shape(a);
                v_q[0] += sa * v_loc[static_cast<size_t>(3 * a + 0)];
                v_q[1] += sa * v_loc[static_cast<size_t>(3 * a + 1)];
                v_q[2] += sa * v_loc[static_cast<size_t>(3 * a + 2)];
            }
            Vec3 m_q{0.0, 0.0, 0.0};
            if (m_parent_soa != nullptr && mat->is_ferromagnet) {
                for (int a = 0; a < nv; ++a) {
                    const uint32_t pv = mesh_space_->mech_vertex_to_parent[static_cast<size_t>(elem_verts[a])];
                    const double sa = m_shape(a);
                    m_q[0] += sa * m_parent_soa[0u * n_parent_nodes + pv];
                    m_q[1] += sa * m_parent_soa[1u * n_parent_nodes + pv];
                    m_q[2] += sa * m_parent_soa[2u * n_parent_nodes + pv];
                }
            }

            // Elastic stress sigma_el = C_lab * eps_v, elastic energy density = 0.5 * eps_v . sigma_el.
            Vec6 sig_el{0.0, 0.0, 0.0, 0.0, 0.0, 0.0};
            double eden_el_q = 0.0;
            for (int r = 0; r < 6; ++r) {
                double s = 0.0;
                for (int k = 0; k < 6; ++k) {
                    s += mat->c_lab[r][k] * eps_v[static_cast<size_t>(k)];
                }
                sig_el[static_cast<size_t>(r)] = s;
                eden_el_q += 0.5 * eps_v[static_cast<size_t>(r)] * s;
            }

            Vec6 sig_mel{0.0, 0.0, 0.0, 0.0, 0.0, 0.0};
            double eden_mel_q = 0.0;
            Vec3 unused_neg{};
            if (mat->is_ferromagnet && mat->mel_kind != MagnetostrictionKind::None) {
                sig_mel = evaluate_symmetric_mel_stress_lab(*mat, m_q);
                evaluate_symmetric_mel_energy_and_neg_dm(*mat, m_q, eps_v, eden_mel_q, unused_neg);
            }
            MelcherRotationalPointEval rot{};
            if (mat->is_ferromagnet && mat->include_lattice_rotation) {
                rot = evaluate_melcher_rotational_coupling(*mat, m_q, theta_q);
                eden_mel_q += rot.energy_density_j_m3;
            }
            total_e_mel += w * eden_mel_q;

            const double eden_kin_q =
                0.5 * mat->density_kg_m3 * (v_q[0] * v_q[0] + v_q[1] * v_q[1] + v_q[2] * v_q[2]);

            // Tensor shear strain for export (0700 §2.2: no factor of 2 on shear components!).
            const Vec6 eps_ten{
                eps_v[0], eps_v[1], eps_v[2],
                0.5 * eps_v[3], 0.5 * eps_v[4], 0.5 * eps_v[5],
            };
            const Vec6 sig_tot{
                sig_el[0] + sig_mel[0], sig_el[1] + sig_mel[1], sig_el[2] + sig_mel[2],
                sig_el[3] + sig_mel[3], sig_el[4] + sig_mel[4], sig_el[5] + sig_mel[5],
            };
            const Mat3 omega = axial_theta_to_omega_tensor(theta_q);
            const Vec3 omega_3{omega[1][2], omega[0][2], omega[0][1]};
            const Vec3 sig_rot_3{rot.sigma_rot[1][2], rot.sigma_rot[0][2], rot.sigma_rot[0][1]};

            for (int a = 0; a < nv; ++a) {
                const uint32_t pv = mesh_space_->mech_vertex_to_parent[static_cast<size_t>(elem_verts[a])];
                const double wa = w * m_shape(a);
                node_weights[pv] += wa;
                for (int r = 0; r < 6; ++r) {
                    out_fields.eps_ten_6[6u * pv + static_cast<size_t>(r)] += wa * eps_ten[static_cast<size_t>(r)];
                    out_fields.sigma_6[6u * pv + static_cast<size_t>(r)] += wa * sig_tot[static_cast<size_t>(r)];
                }
                out_fields.eden_el[pv] += wa * eden_el_q;
                out_fields.eden_mel[pv] += wa * eden_mel_q;
                out_fields.eden_kin_el[pv] += wa * eden_kin_q;
                for (int c = 0; c < 3; ++c) {
                    out_fields.omega_rot_3[3u * pv + static_cast<size_t>(c)] += wa * omega_3[static_cast<size_t>(c)];
                    out_fields.sigma_rot_3[3u * pv + static_cast<size_t>(c)] += wa * sig_rot_3[static_cast<size_t>(c)];
                }
            }
        }
    }

    for (uint32_t pv = 0; pv < n_parent_nodes; ++pv) {
        if (node_weights[pv] > 0.0) {
            const double inv = 1.0 / node_weights[pv];
            for (int r = 0; r < 6; ++r) {
                out_fields.eps_ten_6[6u * pv + static_cast<size_t>(r)] *= inv;
                out_fields.sigma_6[6u * pv + static_cast<size_t>(r)] *= inv;
            }
            out_fields.eden_el[pv] *= inv;
            out_fields.eden_mel[pv] *= inv;
            out_fields.eden_kin_el[pv] *= inv;
            for (int c = 0; c < 3; ++c) {
                out_fields.omega_rot_3[3u * pv + static_cast<size_t>(c)] *= inv;
                out_fields.sigma_rot_3[3u * pv + static_cast<size_t>(c)] *= inv;
            }
        }
    }

    out_fields.e_el_j = compute_elastic_energy(u_mech);
    out_fields.e_kin_el_j = compute_kinetic_energy(v_mech, use_lumped_mass);
    out_fields.e_mel_j = total_e_mel;
    return true;
}

} // namespace fullmag::fem

#endif // FULLMAG_HAS_MFEM_STACK
