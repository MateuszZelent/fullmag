#pragma once

/*
 * FEM CPU elastic operators on MechanicalSubMeshSpace:
 *   - Consistent mass M and positive lumped mass M_L (row-sum p=1, HRZ p=2),
 *   - Stiffness K with MITC6/ANS + EAS-1 on Prism6 (IntRules(PRISM, 2), 6 pts),
 *     B-bar (P2/P0) on Tet10/Hex8 for 0.45 < nu_eff < 0.499, and fail-closed
 *     locking guards (Tet4 nu >= 0.48, Tet10 nu >= 0.499),
 *   - Damping D (mass-proportional + Kelvin-Voigt + Rayleigh + SpongeAbl +
 *     Lysmer-Kuhlemeyer boundary impedance),
 *   - Melcher O(omega^2) linearized rotational stiffness K_rot(m),
 *   - Split-quadrature magnetoelastic RHS (IntRules(PRISM, 3), 12 pts; elevated
 *     to 4*p_m+p_u for 4th-order anisotropy with rotation),
 *   - Exact discrete variational adjoint H_mel = -(1/(mu0 Ms V_a)) dE_mel_h/dm_a,
 *   - Nodal field & energy-density reconstruction for export.
 */

#include "core/fem_elastic_material_bond.hpp"
#include "core/fem_mechanical_mesh.hpp"

#include <array>
#include <cstdint>
#include <functional>
#include <memory>
#include <string>
#include <unordered_map>
#include <vector>

#if FULLMAG_HAS_MFEM_STACK
#include <mfem.hpp>
#endif

namespace fullmag::fem {

class FemPiezoOperators;

struct SpatialMagneticFieldViews {
    double uniform_parent_ms = 0.0;
    const double *ms_node = nullptr;
    uint32_t ms_node_len = 0u;
    const double *ms_elem = nullptr;
    uint32_t ms_elem_len = 0u;
    const double *ku1_node = nullptr;
    uint32_t ku1_node_len = 0u;
    const double *ku2_node = nullptr;
    uint32_t ku2_node_len = 0u;
    const double *kc1_node = nullptr;
    uint32_t kc1_node_len = 0u;
    const double *kc2_node = nullptr;
    uint32_t kc2_node_len = 0u;
    const double *kc3_node = nullptr;
    uint32_t kc3_node_len = 0u;
    const double *ea_x_node = nullptr;
    const double *ea_y_node = nullptr;
    const double *ea_z_node = nullptr;
    uint32_t ea_node_len = 0u;
    const double *alpha_node = nullptr;
    uint32_t alpha_node_len = 0u;
};

struct MechanicalFieldSnapshotBuffers {
    uint32_t n_mech_vertices = 0u;
    std::vector<double> u_xyz;         // 3 * n_mech_vertices (AoS [ux, uy, uz], submesh vertex order)
    std::vector<double> u_dot_xyz;     // 3 * n_mech_vertices
    std::vector<double> eps_ten_6;     // 6 * n_mech_vertices (tensor shear: xx,yy,zz,yz,xz,xy)
    std::vector<double> sigma_6;       // 6 * n_mech_vertices (total symmetric stress Pa)
    std::vector<double> eden_el;       // n_mech_vertices [J/m^3]
    std::vector<double> eden_mel;      // n_mech_vertices [J/m^3]
    std::vector<double> eden_kin_el;   // n_mech_vertices [J/m^3]
    std::vector<double> omega_rot_3;   // 3 * n_mech_vertices ([omega_yz, omega_xz, omega_xy])
    std::vector<double> sigma_rot_3;   // 3 * n_mech_vertices ([sigma_rot_yz, sigma_rot_xz, sigma_rot_xy])
    // v2.1 snapshot fields (append-only field_kind 9/10/11):
    std::vector<double> pressure;        // n_mech_vertices [Pa] (field_kind 9)
    std::vector<double> omega_lat_dot_3; // 3 * n_mech_vertices [rad/s] (field_kind 10)
    std::vector<double> sigma_edh_3;     // 3 * n_mech_vertices [Pa] [yz, xz, xy] (field_kind 11)
    // v2.2 finite-strain snapshot fields (append-only field_kind 12/13/14):
    std::vector<double> gl_strain_6;     // 6 * n_mech_vertices [E_xx,E_yy,E_zz,E_yz,E_xz,E_xy] (field_kind 12)
    std::vector<double> pk2_stress_6;    // 6 * n_mech_vertices [S_xx,S_yy,S_zz,S_yz,S_xz,S_xy] [Pa] (field_kind 13)
    std::vector<double> pk1_stress_9;    // 9 * n_mech_vertices row-major P_{iJ} [Pa] (field_kind 14)
    // Track B1 piezoelectric snapshot fields (append-only field_kind 15/16/17):
    std::vector<double> phi_e;           // n_mech_vertices [V] (field_kind 15)
    std::vector<double> e_field_3;       // 3 * n_mech_vertices [V/m] (field_kind 16)
    std::vector<double> d_field_3;       // 3 * n_mech_vertices [C/m^2] (field_kind 17)

    double e_el_j = 0.0;
    double e_kin_el_j = 0.0;
    double e_mel_j = 0.0;
    double interface_energy_j = 0.0;
    double min_deformation_jacobian = 1.0;
    double max_green_lagrange_strain = 0.0;
};

#if FULLMAG_HAS_MFEM_STACK

/// Return element vector DOFs in node-interleaved local order [ux0, uy0, uz0, ux1, uy1, uz1, ...]
/// matching Ordering::byVDIM element stiffness/mass/load matrices (note: MFEM's GetElementVDofs
/// always returns component-blocked [ux0..ux_{nd-1}, uy0..uy_{nd-1}, uz0..uz_{nd-1}]).
inline void get_element_interleaved_vdofs(
    const mfem::FiniteElementSpace &fespace,
    int elem,
    mfem::Array<int> &vdofs)
{
    mfem::Array<int> scalar_dofs;
    fespace.GetElementDofs(elem, scalar_dofs);
    const int nd = scalar_dofs.Size();
    vdofs.SetSize(3 * nd);
    for (int a = 0; a < nd; ++a) {
        const int sd = scalar_dofs[a];
        const bool neg = (sd < 0);
        const int pos = neg ? (-1 - sd) : sd;
        for (int c = 0; c < 3; ++c) {
            const int g = fespace.DofToVDof(pos, c);
            vdofs[3 * a + c] = neg ? (-1 - g) : g;
        }
    }
}

/// Return boundary-element vector DOFs in node-interleaved local order [ux0, uy0, uz0, ...].
inline void get_bdr_element_interleaved_vdofs(
    const mfem::FiniteElementSpace &fespace,
    int bdr_elem,
    mfem::Array<int> &vdofs)
{
    mfem::Array<int> scalar_dofs;
    fespace.GetBdrElementDofs(bdr_elem, scalar_dofs);
    const int nd = scalar_dofs.Size();
    vdofs.SetSize(3 * nd);
    for (int a = 0; a < nd; ++a) {
        const int sd = scalar_dofs[a];
        const bool neg = (sd < 0);
        const int pos = neg ? (-1 - sd) : sd;
        for (int c = 0; c < 3; ++c) {
            const int g = fespace.DofToVDof(pos, c);
            vdofs[3 * a + c] = neg ? (-1 - g) : g;
        }
    }
}

class FemElasticOperators {
public:
    FemElasticOperators() = default;

    bool initialize(
        const MechanicalSubMeshSpace &mesh_space,
        const std::vector<ElasticRegionMaterial> &materials,
        const MechanicalConstraintSet &constraints,
        bool use_mitc6_ans_eas,
        bool use_b_bar_sri,
        std::string &error,
        bool use_taylor_hood_p2_p1 = false);

    /// Attach optional views of spatially varying magnetic material fields on parent mesh
    /// (Ms_field, Ms_element_field, Ku_field, Ku2_field, Kc1_field, uniaxial_axis_*_field).
    void set_spatial_magnetic_fields(const SpatialMagneticFieldViews &views);

    /// Visit the engineering strain operator (6 x vector DOFs) used to generate thermal stress.
    bool visit_kv_noise_strains(int elem, const std::function<void(const mfem::DenseMatrix &, double)> &visit) const;
    bool uses_projected_kv_noise(int elem) const;
    /// Mean gradients for elements whose stiffness and material damping use B-bar, ordered [3*a + axis].
    std::vector<double> bbar_mean_gradient(int elem) const;

    /// Sample exact discrete Kelvin-Voigt FDT thermal force on element elem_idx using the
    /// IDENTICAL element strain operator as assemble_base_matrices (MITC6/ANS+EAS-1 with exact
    /// Schur projection on Prism6, B-bar on Tet10/Hex8, or standard B).
    bool sample_element_kv_fdt_force(
        int elem_idx,
        const Mat6 &l_eta,
        double sqrt_2kbt_over_dt,
        const std::function<double()> &sample_standard_normal,
        mfem::Array<int> &out_vdofs,
        std::vector<double> &out_fe_loc) const;

    /// Assemble consistent M, positive lumped M_L, stiffness K, and damping D.
    bool assemble_base_matrices(std::string &error);

    // A scalar mass at each vertex commutes with the tangent projection for oblique rollers.
    double central_difference_diagonal(int i) const {
        return constraints_.general_roller_constraints.empty() ? lumped_damping_(i) : 0.0;
    }

    /// Bounds the explicit wave and viscous steps for the assembled operators and unit spins.
    bool central_difference_limit(double &dt_limit_s, bool &has_damping_remainder, std::string &error) const;

    /// Assemble Melcher O(omega^2) linearized rotational stiffness K_rot(m_parent_soa).
    /// m_parent_soa has layout [mx_0..mx_{N-1}, my_0..my_{N-1}, mz_0..mz_{N-1}].
    bool assemble_rotational_stiffness(
        const double *m_parent_soa,
        uint32_t n_parent_nodes,
        std::string &error);

    /// Assemble magnetoelastic + first-order rotational load vector f_mel (length n_vdofs)
    /// using split quadrature (IntRules.Get(PRISM, 3) = 12 pts for Prism6).
    bool assemble_magnetoelastic_rhs(
        const double *m_parent_soa,
        uint32_t n_parent_nodes,
        mfem::Vector &out_f_mel,
        std::string &error) const;

    /// Exact discrete variational adjoint H_mel [A/m] (SoA layout on parent nodes) and total
    /// discrete magnetoelastic energy E_mel_h(m, u) [J] on the exact same quadrature rule.
    /// parent_node_volumes: lumped magnetic nodal volume V_a [m^3] for parent nodes.
    /// out_h_mel_soa: accumulated or overwritten (overwritten here) [Hx.., Hy.., Hz..].
    bool project_adjoint_h_mel(
        const double *m_parent_soa,
        uint32_t n_parent_nodes,
        const std::vector<double> &parent_node_volumes,
        const mfem::Vector &u_mech,
        double *out_h_mel_soa,
        double &out_e_mel_j,
        std::string &error) const;

    /// Project local lattice angular velocity Omega = 0.5 * curl(v) [rad/s] onto parent FM vertices
    /// (SoA layout [Ox.., Oy.., Oz..]) for v2.1 direct Barnett LLG torque.
    bool project_barnett_omega_lat(
        const mfem::Vector &v_mech,
        uint32_t n_parent_nodes,
        double *out_omega_parent_soa,
        std::string &error) const;

    /// Assemble reciprocal Einstein-de Haas antisymmetric dissipative mechanical load vector (v2.1 Pillar 1).
    /// When full_drag_in_lhs_damping == true, D_barnett_full is already inside damping_matrix(), so this
    /// adds +int c * [m x dm/dt + Omega - m x (Omega x m)] . theta(w) dV.
    /// When full_drag_in_lhs_damping == false, adds +int c * [m x (dm/dt - Omega x m)] . theta(w) dV.
    bool assemble_barnett_edh_rhs(
        const double *m_parent_soa,
        const double *dm_dt_parent_soa,
        uint32_t n_parent_nodes,
        const mfem::Vector *v_mech_opt,
        mfem::Vector &out_f_edh,
        bool full_drag_in_lhs_damping,
        std::string &error) const;

    /// Compute elastic energy E_el = 0.5 * U^T K U (or 0.5 * U^T A_uu U + 0.5 * P^T C_pp P for Taylor-Hood,
    /// or exact Total-Lagrangian int Psi(E) dV0 + E_if when Green-Lagrange is active)
    /// and kinetic energy E_kin = 0.5 * V^T M V.
    double compute_elastic_energy(
        const mfem::Vector &u_mech,
        const mfem::Vector *p_mech = nullptr) const;
    double compute_interface_energy(const mfem::Vector &u_mech) const;
    double compute_kinetic_energy(const mfem::Vector &v_mech, bool use_lumped_mass = false) const;

    /// Total-Lagrangian Green-Lagrange internal force R_int(u) and optional exact symmetric
    /// consistent tangent K_T(u) = K_M(u) + K_G(u) (+ K_if if Schoenberg interfaces are present).
    /// Fails closed immediately if J = det(F) <= 0 at any quadrature point.
    bool assemble_green_lagrange_internal_force_and_tangent(
        const mfem::Vector &u_mech,
        mfem::Vector &out_r_int,
        std::unique_ptr<mfem::SparseMatrix> *out_k_tangent,
        double &out_strain_energy_j,
        double &out_min_jacobian,
        double &out_max_gl_strain,
        std::string &error) const;

    /// Reconstruct all nodal mechanical fields strictly in submesh vertex ordering
    /// (length = n_mech_vertices * comps, matching mech_vertex_to_parent for airbox export).
    bool reconstruct_mechanical_fields(
        const double *m_parent_soa,
        uint32_t n_parent_nodes,
        const mfem::Vector &u_mech,
        const mfem::Vector &v_mech,
        bool use_lumped_mass,
        MechanicalFieldSnapshotBuffers &out_fields,
        std::string &error,
        const mfem::Vector *p_mech = nullptr,
        const double *dm_dt_parent_soa = nullptr,
        const FemPiezoOperators *piezo_ops = nullptr,
        const mfem::Vector *phi_cond = nullptr) const;

    /// Production MITC6/ANS + EAS-1 element stiffness computation for a single Prism6 element
    /// (also directly callable by verification probes for exact rank=12 and torsion=1/36 checks).
    static bool compute_prism6_mitc6_eas1_element_stiffness(
        mfem::ElementTransformation &tr,
        const mfem::FiniteElement &fe,
        const Mat6 &c_lab,
        mfem::DenseMatrix &out_ke);

    /// Compute the exact 12-pt split quadrature order for a given element geometry and polynomial degrees.
    static int magnetoelastic_quadrature_order(
        mfem::Geometry::Type geom,
        int p_m,
        int p_u,
        bool has_fourth_order_ani);

    const mfem::FiniteElementSpace &u_fespace() const { return *u_fespace_; }
    mfem::FiniteElementSpace &u_fespace() { return *u_fespace_; }
    const mfem::H1_FECollection &fec() const { return *fec_; }
    const mfem::SparseMatrix &mass_matrix() const { return *mass_mat_; }
    const mfem::Vector &lumped_mass() const { return lumped_mass_; }
    const mfem::Vector &lumped_damping() const { return lumped_damping_; }
    const mfem::SparseMatrix &stiffness_matrix() const { return *stiff_mat_; }
    const mfem::SparseMatrix *k_if_matrix() const { return k_if_mat_.get(); }
    const mfem::SparseMatrix &damping_matrix() const { return *damp_mat_; }
    const mfem::SparseMatrix *k_rot_matrix() const { return has_any_rotation_ ? k_rot_mat_.get() : nullptr; }
    bool has_schoenberg_interfaces() const noexcept {
        return mesh_space_ != nullptr && !mesh_space_->schoenberg_split_facets.empty();
    }
    bool has_any_green_lagrange() const noexcept { return has_any_green_lagrange_; }
    uint64_t split_interface_dof_count() const noexcept { return split_interface_dof_count_; }
    bool has_any_rotation() const noexcept { return has_any_rotation_; }
    bool has_any_melcher_rotation() const noexcept { return has_any_melcher_rotation_; }
    bool has_any_shape_rotation() const noexcept { return has_any_shape_rotation_; }
    bool has_any_barnett() const noexcept { return has_any_barnett_; }
    bool use_taylor_hood() const noexcept { return use_taylor_hood_p2_p1_; }
    int n_p_dofs() const { return p_fespace_ ? p_fespace_->GetNDofs() : 0; }
    const mfem::FiniteElementSpace *p_fespace() const { return p_fespace_.get(); }
    const mfem::SparseMatrix *b_pu_matrix() const { return b_pu_mat_.get(); }
    const mfem::SparseMatrix *c_pp_matrix() const { return c_pp_mat_.get(); }
    double mu_ref_pa() const noexcept { return mu_ref_pa_; }
    double h_ref_m() const noexcept { return h_ref_m_; }
    double alpha_p_static() const noexcept { return alpha_p_static_; }
    int n_vdofs() const { return u_fespace_ ? u_fespace_->GetVSize() : 0; }
    int n_scalar_dofs() const { return u_fespace_ ? u_fespace_->GetNDofs() : 0; }
    const MechanicalSubMeshSpace *mesh_space() const noexcept { return mesh_space_; }
    const ElasticRegionMaterial *material_for_element(int elem_idx) const;
    const std::unordered_map<uint32_t, ElasticRegionMaterial> &materials_by_marker() const {
        return materials_by_marker_;
    }


    // Shared with CUDA setup to keep quadrature, local anisotropy and magnetic mass identical.
    int coupling_quadrature_order(const mfem::FiniteElement &fe, const ElasticRegionMaterial &mat) const;
    bool rotation_active(const ElasticRegionMaterial &mat) const noexcept;
    bool shape_rotation_active(const ElasticRegionMaterial &mat) const noexcept;
    bool barnett_active(const ElasticRegionMaterial &mat) const noexcept;
    double inverse_magnetic_weight(uint32_t vertex, const std::vector<double> &parent_magnetic_volumes) const noexcept;
    bool has_spatial_anisotropy_fields() const noexcept;
    ElasticRegionMaterial resolve_local_material_at_qp(
        int elem_idx,
        const mfem::Array<int> &elem_verts,
        const mfem::Vector &m_shape,
        const ElasticRegionMaterial &base_mat) const noexcept;

private:
    bool element_uses_mitc6_eas1(mfem::Geometry::Type geom) const noexcept;
    bool element_uses_b_bar(mfem::Geometry::Type geom, const ElasticRegionMaterial &mat) const noexcept;
    double evaluate_sponge_abl_eta(int elem_idx, const Vec3 &x_phys, const ElasticRegionMaterial &mat) const noexcept;


    const MechanicalSubMeshSpace *mesh_space_ = nullptr;
    std::unordered_map<uint32_t, ElasticRegionMaterial> materials_by_marker_;
    MechanicalConstraintSet constraints_;
    SpatialMagneticFieldViews spatial_mag_{};
    void rebuild_lumped_magnetic_weights();
    std::vector<double> magnetic_volumes_, magnetic_moments_;
    bool use_mitc6_ans_eas_ = false;
    bool use_b_bar_sri_ = false;
    bool use_taylor_hood_p2_p1_ = false;
    bool has_any_green_lagrange_ = false;
    bool has_any_rotation_ = false;
    bool has_any_melcher_rotation_ = false;
    bool has_any_shape_rotation_ = false;
    bool has_any_barnett_ = false;
    double mu_ref_pa_ = 0.0;
    double h_ref_m_ = 1.0;
    double alpha_p_static_ = 1.0;

    std::unique_ptr<mfem::H1_FECollection> fec_;
    std::unique_ptr<mfem::FiniteElementSpace> u_fespace_;
    // Linear H1 space on SubMesh for exact m_h interpolation on parent vertices (p_m = 1)
    // and continuous P1 pressure space for Taylor-Hood [H1(P2)]^3 x H1(P1^cont).
    std::unique_ptr<mfem::H1_FECollection> m_linear_fec_;
    std::unique_ptr<mfem::FiniteElementSpace> p_fespace_;

    std::unique_ptr<mfem::SparseMatrix> mass_mat_;
    std::unique_ptr<mfem::SparseMatrix> stiff_mat_;
    std::unique_ptr<mfem::SparseMatrix> k_if_mat_; // Schoenberg cohesive interface stiffness (also added to stiff_mat_)
    std::unique_ptr<mfem::SparseMatrix> damp_mat_;
    std::unique_ptr<mfem::SparseMatrix> k_rot_mat_;
    std::unique_ptr<mfem::SparseMatrix> b_pu_mat_; // N_p x N_u: B_{a,J} = -int q_a div(N_J) dV
    std::unique_ptr<mfem::SparseMatrix> c_pp_mat_; // N_p x N_p: C_pp_{ab} = int (1/lambda_split) q_a q_b dV
    uint64_t split_interface_dof_count_ = 0ull;
    mfem::Vector lumped_mass_;
    mfem::Vector lumped_damping_;
};

#endif // FULLMAG_HAS_MFEM_STACK

} // namespace fullmag::fem
