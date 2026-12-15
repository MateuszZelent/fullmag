/*
 * FEM CPU elastodynamics time integrators implementation:
 * Explicit Central Difference with the assembled damping matrix and mass-scaled Generalized-alpha
 * with stiffness filter, cubic Hermite interpolation, and transaction rollback.
 */

#include "cpu/mfem/mechanics/generalized_alpha_stepper.hpp"
#include "cpu/mfem/runtime/mpi_init.hpp"

#include <algorithm>
#include <cmath>
#include <limits>
#include <sstream>
#include <unordered_map>

#if FULLMAG_HAS_MFEM_STACK

namespace fullmag::fem {
namespace {

#ifdef MFEM_USE_MPI
MPI_Comm select_dynamic_mumps_comm(int local_n) {
    ensure_mpi_initialized();
    int world_size = 1;
    MPI_Comm_size(MPI_COMM_WORLD, &world_size);
    if (world_size <= 1) {
        return fullmag_serial_comm();
    }
    int min_n = local_n;
    int max_n = local_n;
    MPI_Allreduce(&local_n, &min_n, 1, MPI_INT, MPI_MIN, MPI_COMM_WORLD);
    MPI_Allreduce(&local_n, &max_n, 1, MPI_INT, MPI_MAX, MPI_COMM_WORLD);
    if (min_n == max_n && min_n == local_n && local_n > 0) {
        return MPI_COMM_WORLD;
    }
    return fullmag_serial_comm();
}
#endif

// Extract upper-triangular values of `mat` matching an existing union CSR pattern (ia, ja),
// zeroing essential rows/columns. Returns false if `mat` contains a nonzero outside (ia, ja).
bool extract_upper_values_matching_pattern(
    const mfem::SparseMatrix &mat,
    const std::vector<int64_t> &ia,
    const std::vector<int64_t> &ja,
    const std::vector<uint8_t> &ess_mask,
    std::vector<double> &out_vals)
{
    const int n = mat.Height();
    if (static_cast<int64_t>(ia.size()) != static_cast<int64_t>(n) + 1) {
        return false;
    }
    out_vals.assign(ja.size(), 0.0);
    const int *I = mat.GetI();
    const int *J = mat.GetJ();
    const double *D = mat.GetData();
    for (int i = 0; i < n; ++i) {
        if (ess_mask[static_cast<size_t>(i)] != 0u) {
            continue;
        }
        const int64_t row_beg = ia[static_cast<size_t>(i)];
        const int64_t row_end = ia[static_cast<size_t>(i) + 1u];
        for (int k = I[i]; k < I[i + 1]; ++k) {
            const int j = J[k];
            const double v = D[k];
            if (j < i || v == 0.0 || ess_mask[static_cast<size_t>(j)] != 0u) {
                continue;
            }
            const auto it = std::lower_bound(
                ja.begin() + row_beg, ja.begin() + row_end, static_cast<int64_t>(j));
            if (it == ja.begin() + row_end || *it != static_cast<int64_t>(j)) {
                return false;
            }
            out_vals[static_cast<size_t>(it - ja.begin())] += v;
        }
    }
    return true;
}

void build_symmetrically_eliminated_sparse(
    const mfem::SparseMatrix &a_in,
    const std::vector<uint8_t> &ess_mask,
    mfem::SparseMatrix &out_elim)
{
    const int n = a_in.Height();
    out_elim = a_in;
    out_elim.Finalize();
    double diag_scale = 0.0;
    for (int i = 0; i < n; ++i) {
        diag_scale = std::max(
            diag_scale,
            std::abs(static_cast<const mfem::SparseMatrix &>(out_elim)(i, i)));
    }
    if (!(diag_scale > 0.0)) {
        diag_scale = 1.0;
    }
    const int *I = out_elim.GetI();
    const int *J = out_elim.GetJ();
    double *D = out_elim.GetData();
    for (int i = 0; i < n; ++i) {
        for (int k = I[i]; k < I[i + 1]; ++k) {
            const int j = J[k];
            if (ess_mask[static_cast<size_t>(i)] != 0u || ess_mask[static_cast<size_t>(j)] != 0u) {
                D[k] = (i == j) ? diag_scale : 0.0;
            }
        }
    }
}

} // namespace

bool GeneralizedAlphaStepper::initialize(
    const MechanicalSubMeshSpace &mesh_space,
    FemElasticOperators &ops,
    const MechanicalConstraintSet &constraints,
    const FemMechanicalSolverPolicy &policy,
    uint32_t time_scheme,
    double rho_inf,
    const AcousticDriveAssembler *drives,
    AdeCfsPmlState *pml_state,
    QuadratureFdtLangevin *fdt_noise,
    std::string &error,
    const FemPiezoOperators *piezo_ops)
{
    error.clear();
    if (time_scheme != kFemMechSchemeCentralDifference &&
        time_scheme != kFemMechSchemeGeneralizedAlpha) {
        error = "GeneralizedAlphaStepper requires CentralDifference or GeneralizedAlpha scheme";
        return false;
    }
    if (!std::isfinite(rho_inf) || rho_inf < 0.0 || rho_inf > 1.0) {
        error = "GeneralizedAlphaStepper rho_inf must lie in [0, 1]";
        return false;
    }
    const bool piezo_active = (piezo_ops != nullptr && piezo_ops->active());
    if (ops.use_taylor_hood() && piezo_active) {
        error = "fem_piezo_taylor_hood_combination_unsupported: simultaneous Taylor-Hood P2/P1 and "
                "piezoelectricity is not supported";
        return false;
    }
    if (ops.use_taylor_hood()) {
        if (time_scheme == kFemMechSchemeCentralDifference) {
            error =
                "taylor_hood_incompatible_with_explicit_central_difference: Taylor-Hood mixed "
                "P2/P1 incompressible elastodynamics requires GeneralizedAlpha";
            return false;
        }
        if (policy.resolved_kind == FemMechanicalCpuSolverKind::HyprePcgBoomerAmgElasticity) {
            error =
                "taylor_hood_requires_symmetric_indefinite_direct_solver: HypreBoomerAMG is "
                "SPD-only and cannot solve mixed Taylor-Hood saddle-point systems";
            return false;
        }
    }
    if (piezo_active && time_scheme == kFemMechSchemeGeneralizedAlpha &&
        policy.resolved_kind == FemMechanicalCpuSolverKind::HyprePcgBoomerAmgElasticity) {
        error =
            "piezo_requires_symmetric_indefinite_direct_solver: HypreBoomerAMG is SPD-only "
            "and cannot solve coupled piezoelectric Generalized-alpha saddle-point systems";
        return false;
    }

    mesh_space_ = &mesh_space;
    ops_ = &ops;
    piezo_ops_ = piezo_active ? piezo_ops : nullptr;
    constraints_ = constraints;
    policy_ = policy;
    time_scheme_ = time_scheme;
    rho_inf_ = rho_inf;
    drives_ = drives;
    pml_state_ = pml_state;
    fdt_noise_ = fdt_noise;

    // Chung-Hulbert Generalized-alpha parameters:
    //   1 - alpha_m = (2 - rho_inf) / (1 + rho_inf)
    //   alpha_f = rho_inf / (1 + rho_inf)
    //   gamma = 0.5 - alpha_m + alpha_f
    //   beta = 0.25 * (1 - alpha_m + alpha_f)^2
    alpha_m_ = (2.0 * rho_inf_ - 1.0) / (1.0 + rho_inf_);
    alpha_f_ = rho_inf_ / (1.0 + rho_inf_);
    gamma_ = 0.5 - alpha_m_ + alpha_f_;
    const double d_ag = 1.0 - alpha_m_ + alpha_f_;
    beta_ = 0.25 * d_ag * d_ag;

    const int n = ops_->n_vdofs();
    if (!build_oblique_roller_rotation_plan(n, constraints_, roller_plan_, error)) {
        return false;
    }
    u_.SetSize(n);
    v_.SetSize(n);
    a_.SetSize(n);
    p_.SetSize(ops_->use_taylor_hood() ? ops_->n_p_dofs() : 0);
    phi_.SetSize(piezo_ops_ ? piezo_ops_->num_condensed_dofs() : 0);
    f_prev_.SetSize(n);
    u_ = 0.0;
    v_ = 0.0;
    a_ = 0.0;
    p_ = 0.0;
    phi_ = 0.0;
    f_prev_ = 0.0;
    initialized_accel_ = false;
    current_time_s_ = 0.0;
    max_pressure_residual_rel_ = 0.0;
    last_gauss_residual_norm_ = 0.0;
    rho_ref_kg_m3_ = 0.0;
    if (!ops_->materials_by_marker().empty()) {
        double sum_rho = 0.0;
        for (const auto &kv : ops_->materials_by_marker()) {
            sum_rho += kv.second.density_kg_m3;
        }
        rho_ref_kg_m3_ = sum_rho / static_cast<double>(ops_->materials_by_marker().size());
    }
    cached_keff_dt_ = -1.0;
    cached_th_dt_ = -1.0;
    cached_th_alpha_p_ = 1.0;
    cached_piezo_dt_ = -1.0;
    cached_piezo_s_phi_ = 1.0;
    dt_refactor_count_ = 0u;
    max_pcg_iters_ = 0u;
    cached_keff_.reset();
    cached_keff_elim_.reset();
    cached_th_saddle_.reset();
    cached_piezo_saddle_.reset();
    cached_piezo_kpu_rot_.reset();
    mkl_dyn_solver_.reset();
    mkl_dyn_initialized_ = false;
    mkl_th_solver_.reset();
    mkl_th_valid_ = false;
    mkl_piezo_solver_.reset();
    mkl_piezo_valid_ = false;
    mkl_ess_mask_.assign(static_cast<size_t>(n), 0u);
    for (int d : roller_plan_.rotated_ess_dofs) {
        if (d >= 0 && d < n) {
            mkl_ess_mask_[static_cast<size_t>(d)] = 1u;
        }
    }
    mkl_union_ia_.clear();
    mkl_union_ja_.clear();
    mumps_dyn_solver_.reset();
    mumps_dyn_valid_ = false;
    mumps_th_solver_.reset();
    mumps_th_valid_ = false;
    mumps_piezo_solver_.reset();
    mumps_piezo_valid_ = false;
    resolved_solver_label_ = is_explicit() ? "explicit_lumped_mass" : policy_.label;

    if (is_explicit()) {
        if (!ops.central_difference_limit(dt_cfl_s_, has_damping_remainder_, error)) return false;
        if (piezo_ops_ != nullptr && piezo_ops_->active()) {
            const double dt_piezo_stiff = estimate_spectral_cfl_dt();
            if (std::isfinite(dt_piezo_stiff) && dt_piezo_stiff > 0.0) {
                dt_cfl_s_ = std::min(dt_cfl_s_, 0.99 * dt_piezo_stiff);
            }
        }
    } else {
        dt_cfl_s_ = estimate_spectral_cfl_dt();
    }
    enforce_essential_bcs_on_state();
    return true;
}

double GeneralizedAlphaStepper::estimate_spectral_cfl_dt() const {
    if (!ops_ || ops_->n_vdofs() == 0) {
        return std::numeric_limits<double>::infinity();
    }
    const int n = ops_->n_vdofs();
    const mfem::SparseMatrix &k_mat = ops_->stiffness_matrix();
    const mfem::Vector &m_lump = ops_->lumped_mass();

    std::vector<uint8_t> ess_mask(static_cast<size_t>(n), 0u);
    for (int d : constraints_.essential_dofs) {
        if (d >= 0 && d < n) {
            ess_mask[static_cast<size_t>(d)] = 1u;
        }
    }

    // Power iteration for lambda_max(M_L^{-1/2} K M_L^{-1/2}) on unconstrained DOFs.
    mfem::Vector q(n);
    mfem::Vector w(n);
    mfem::Vector tmp(n);
    double nrm2 = 0.0;
    for (int i = 0; i < n; ++i) {
        if (ess_mask[static_cast<size_t>(i)] != 0u) {
            q(i) = 0.0;
            continue;
        }
        // Deterministic alternating pseudo-random seed so high-frequency modes are excited immediately.
        const double val = ((i % 2 == 0) ? 1.0 : -1.0) * (1.0 + 0.13 * static_cast<double>((i * 37) % 17));
        q(i) = val;
        nrm2 += val * val;
    }
    if (nrm2 <= 0.0) {
        return std::numeric_limits<double>::infinity();
    }
    q /= std::sqrt(nrm2);

    double lambda_max = 0.0;
    for (int iter = 0; iter < 60; ++iter) {
        for (int i = 0; i < n; ++i) {
            tmp(i) = (ess_mask[static_cast<size_t>(i)] == 0u)
                ? (q(i) / std::sqrt(std::max(m_lump(i), 1e-30)))
                : 0.0;
        }
        k_mat.Mult(tmp, w);
        if (piezo_ops_ != nullptr && piezo_ops_->active()) {
            std::string schur_err;
            piezo_ops_->apply_schur_stiffness(tmp, w, schur_err);
        }
        double rq = 0.0;
        double wn2 = 0.0;
        for (int i = 0; i < n; ++i) {
            if (ess_mask[static_cast<size_t>(i)] != 0u) {
                w(i) = 0.0;
                continue;
            }
            w(i) /= std::sqrt(std::max(m_lump(i), 1e-30));
            rq += q(i) * w(i);
            wn2 += w(i) * w(i);
        }
        lambda_max = std::max(lambda_max, rq);
        if (wn2 <= 1e-30) {
            break;
        }
        q = w;
        q /= std::sqrt(wn2);
    }

    if (!(lambda_max > 0.0) || !std::isfinite(lambda_max)) {
        return std::numeric_limits<double>::infinity();
    }
    return 2.0 / std::sqrt(lambda_max);
}

double GeneralizedAlphaStepper::stiffness_filter(double dt_s) const noexcept {
    if (!std::isfinite(dt_cfl_s_) || !(dt_cfl_s_ > 0.0) || !(dt_s > 0.0)) {
        return 1.0;
    }
    const double ratio = dt_s / dt_cfl_s_;
    return 1.0 / (1.0 + ratio * ratio);
}

void GeneralizedAlphaStepper::enforce_essential_bcs_on_state() {
    const int n = u_.Size();
    for (size_t k = 0; k < constraints_.essential_dofs.size(); ++k) {
        const int d = constraints_.essential_dofs[k];
        if (d >= 0 && d < n) {
            u_(d) = (k < constraints_.essential_values.size())
                ? constraints_.essential_values[k]
                : 0.0;
            v_(d) = 0.0;
            a_(d) = 0.0;
        }
    }
    if (!roller_plan_.node_roller_normals.empty()) {
        project_vector_oblique_rollers(roller_plan_, u_);
        project_vector_oblique_rollers(roller_plan_, v_);
        project_vector_oblique_rollers(roller_plan_, a_);
    }
}

void GeneralizedAlphaStepper::set_initial_state(const mfem::Vector &u0, const mfem::Vector &v0) {
    if (u0.Size() == u_.Size()) {
        u_ = u0;
    }
    if (v0.Size() == v_.Size()) {
        v_ = v0;
    }
    a_ = 0.0;
    if (p_.Size() > 0) {
        p_ = 0.0;
    }
    if (phi_.Size() > 0) {
        phi_ = 0.0;
    }
    initialized_accel_ = false;
    enforce_essential_bcs_on_state();
}

bool GeneralizedAlphaStepper::assemble_base_rhs(
    double t_s,
    double dt_for_fdt_s,
    const double *m_parent_soa,
    uint32_t n_parent_nodes,
    const mfem::Vector *f_ext_opt,
    mfem::Vector &out_f,
    std::string &error) const
{
    error.clear();
    const int n = ops_->n_vdofs();
    out_f.SetSize(n);
    out_f = 0.0;

    if (m_parent_soa != nullptr && n_parent_nodes > 0u) {
        if (!ops_->assemble_magnetoelastic_rhs(m_parent_soa, n_parent_nodes, out_f, error)) {
            return false;
        }
    }
    if (f_ext_opt != nullptr) {
        if (f_ext_opt->Size() != n) {
            error = "GeneralizedAlphaStepper: f_ext_opt size mismatch";
            return false;
        }
        out_f += *f_ext_opt;
    }
    if (drives_ != nullptr && drives_->has_drives()) {
        if (!drives_->add_drive_forces(t_s, out_f, error)) {
            return false;
        }
    }
    if (fdt_noise_ != nullptr && fdt_noise_->is_enabled() && dt_for_fdt_s > 0.0) {
        mfem::Vector f_th(n);
        fdt_noise_->sample_thermal_force(dt_for_fdt_s, f_th);
        out_f += f_th;
    }
    return true;
}

bool GeneralizedAlphaStepper::assemble_total_rhs(
    double t_s,
    double dt_for_fdt_s,
    const double *m_parent_soa,
    uint32_t n_parent_nodes,
    const mfem::Vector *f_ext_opt,
    const mfem::Vector &u_for_pml,
    mfem::Vector &out_f,
    std::string &error) const
{
    if (!assemble_base_rhs(t_s, dt_for_fdt_s, m_parent_soa, n_parent_nodes, f_ext_opt, out_f, error)) {
        return false;
    }
    if (pml_state_ != nullptr && pml_state_->is_enabled()) {
        pml_state_->add_pml_rhs_correction(u_for_pml, out_f);
    }
    return true;
}

bool GeneralizedAlphaStepper::initialize_acceleration(
    double t0_s,
    const double *m_parent_soa,
    uint32_t n_parent_nodes,
    const mfem::Vector *f_ext_opt,
    std::string &error,
    const double *dm_dt_parent_soa)
{
    error.clear();
    if (!ops_) {
        error = "GeneralizedAlphaStepper not initialized";
        return false;
    }
    const int n = ops_->n_vdofs();
    enforce_essential_bcs_on_state();

    if (ops_->has_any_rotation() && m_parent_soa != nullptr) {
        if (!ops_->assemble_rotational_stiffness(m_parent_soa, n_parent_nodes, error)) {
            return false;
        }
    }

    if (!assemble_total_rhs(t0_s, 0.0, m_parent_soa, n_parent_nodes, f_ext_opt, u_, f_prev_, error)) {
        return false;
    }
    if (ops_->has_any_barnett() && m_parent_soa != nullptr) {
        mfem::Vector f_edh;
        if (!ops_->assemble_barnett_edh_rhs(
                m_parent_soa, dm_dt_parent_soa, n_parent_nodes, &v_, f_edh, true, error)) {
            return false;
        }
        f_prev_ += f_edh;
    }

    // For Taylor-Hood mixed u-p, initialize consistent pressure P^0 solving C_pp P^0 = B U^0.
    if (ops_->use_taylor_hood()) {
        const int np = ops_->n_p_dofs();
        p_.SetSize(np);
        p_ = 0.0;
        if (u_.Norml2() > 0.0 && ops_->b_pu_matrix() && ops_->c_pp_matrix()) {
            mfem::Vector bu0(np);
            ops_->b_pu_matrix()->Mult(u_, bu0);
            if (bu0.Norml2() > 0.0) {
                double rel_p = 0.0;
                int iters_p = 0;
                if (!solve_cpu_spd_linear_system(
                        *ops_->c_pp_matrix(),
                        bu0,
                        {},
                        {},
                        policy_,
                        nullptr,
                        p_,
                        rel_p,
                        iters_p,
                        error)) {
                    return false;
                }
            }
        }
    }

    // For piezoelectricity, initialize consistent quasi-electrostatic potential Phi^0 at t0_s.
    if (piezo_ops_ != nullptr && piezo_ops_->active()) {
        if (!piezo_ops_->solve_gauss_given_u(u_, t0_s, phi_, last_gauss_residual_norm_, error)) {
            return false;
        }
    }

    // Residual r0 = f^0 - R_int(U^0) - K_rot U^0 (- B^T P^0) (- K_u_phi Phi^0) - D V^0
    mfem::Vector r0(f_prev_);
    mfem::Vector tmp(n);
    if (ops_->has_any_green_lagrange()) {
        double e_el0 = 0.0, min_j0 = 1.0, max_e0 = 0.0;
        if (!ops_->assemble_green_lagrange_internal_force_and_tangent(
                u_, tmp, nullptr, e_el0, min_j0, max_e0, error)) {
            return false;
        }
    } else {
        ops_->stiffness_matrix().Mult(u_, tmp);
    }
    r0 -= tmp;
    if (ops_->k_rot_matrix() != nullptr) {
        ops_->k_rot_matrix()->Mult(u_, tmp);
        r0 -= tmp;
    }
    if (ops_->use_taylor_hood() && ops_->b_pu_matrix() && p_.Size() == ops_->n_p_dofs()) {
        ops_->b_pu_matrix()->MultTranspose(p_, tmp);
        r0 -= tmp;
    }
    if (piezo_ops_ != nullptr && piezo_ops_->active() &&
        phi_.Size() == piezo_ops_->num_condensed_dofs()) {
        piezo_ops_->k_u_phi().Mult(phi_, tmp);
        r0 -= tmp;
    }

    if (is_explicit()) {
        const mfem::Vector &m_l = ops_->lumped_mass();
        ops_->damping_matrix().Mult(v_, tmp);
        for (int i = 0; i < n; ++i) {
            a_(i) = (r0(i) - tmp(i)) / m_l(i);
        }
    } else {
        ops_->damping_matrix().Mult(v_, tmp);
        r0 -= tmp;
        double rel_res = 0.0;
        int iters = 0;
        if (roller_plan_.node_rotations.empty()) {
            std::vector<double> zero_ess(roller_plan_.rotated_ess_dofs.size(), 0.0);
            if (!solve_cpu_spd_linear_system(
                    ops_->mass_matrix(),
                    r0,
                    roller_plan_.rotated_ess_dofs,
                    zero_ess,
                    policy_,
                    &ops_->u_fespace(),
                    a_,
                    rel_res,
                    iters,
                    error)) {
                return false;
            }
        } else {
            mfem::SparseMatrix m_rot;
            apply_nodal_rotations_to_sparse_matrix(ops_->mass_matrix(), roller_plan_.node_rotations, m_rot);
            mfem::Vector r0_rot, a_rot;
            rotate_vector_lab_to_local(roller_plan_.node_rotations, r0, r0_rot);
            std::vector<double> zero_ess(roller_plan_.rotated_ess_dofs.size(), 0.0);
            if (!solve_cpu_spd_linear_system(
                    m_rot,
                    r0_rot,
                    roller_plan_.rotated_ess_dofs,
                    zero_ess,
                    policy_,
                    &ops_->u_fespace(),
                    a_rot,
                    rel_res,
                    iters,
                    error)) {
                return false;
            }
            rotate_vector_local_to_lab(roller_plan_.node_rotations, a_rot, a_);
        }
    }

    enforce_essential_bcs_on_state();
    initialized_accel_ = true;
    current_time_s_ = t0_s;
    return true;
}

bool GeneralizedAlphaStepper::advance_step(
    double t_next_s,
    double dt_s,
    const double *m_next_soa,
    uint32_t n_parent_nodes,
    const mfem::Vector *f_ext_next_opt,
    ElastodynamicsStepDiagnostics &out_diag,
    std::string &error,
    const double *dm_dt_next_soa)
{
    error.clear();
    out_diag = {};
    out_diag.dt_s = dt_s;
    out_diag.dt_cfl_s = dt_cfl_s_;

    if (!ops_) {
        error = "GeneralizedAlphaStepper not initialized";
        return false;
    }
    if (!std::isfinite(dt_s) || !(dt_s > 0.0)) {
        error = "GeneralizedAlphaStepper requires finite positive dt_s";
        return false;
    }
    if (is_explicit() && dt_s > dt_cfl_s_) {
        std::ostringstream message;
        message << "central_difference_cfl_violation: requested dt=" << dt_s
                << " s exceeds CFL limit " << dt_cfl_s_ << " s";
        error = message.str();
        return false;
    }
    if (!initialized_accel_) {
        if (!initialize_acceleration(
                t_next_s - dt_s, m_next_soa, n_parent_nodes, f_ext_next_opt, error, dm_dt_next_soa)) {
            return false;
        }
    }

    if (ops_->use_taylor_hood()) {
        return advance_step_taylor_hood(
            t_next_s, dt_s, m_next_soa, n_parent_nodes, f_ext_next_opt, dm_dt_next_soa, out_diag, error);
    }
    if (!is_explicit() && piezo_ops_ != nullptr && piezo_ops_->active()) {
        return advance_step_piezo(
            t_next_s, dt_s, m_next_soa, n_parent_nodes, f_ext_next_opt, dm_dt_next_soa, out_diag, error);
    }

    const int n = ops_->n_vdofs();
    mfem::Vector u_prev(u_);
    mfem::Vector v_prev(v_);

    if (is_explicit()) {
        // Drift with the half-step velocity. The force uses the complete damping matrix D:
        //   V^{n+1/2} = V^n + 0.5 * dt * A^n
        //   U^{n+1}   = U^n + dt * V^{n+1/2}
        //   p = (M_L + s D_L)^-1 (f - K U - D V_half), s = dt/2
        //   A^{n+1} = p - s (M_L + s D_L)^-1 (D-D_L) p
        //   V^{n+1}   = V^{n+1/2} + 0.5 * dt * A^{n+1}
        std::vector<uint8_t> ess_mask(static_cast<size_t>(n), 0u);
        for (int d : constraints_.essential_dofs) {
            if (d >= 0 && d < n) {
                ess_mask[static_cast<size_t>(d)] = 1u;
            }
        }

        mfem::Vector v_half(n);
        for (int i = 0; i < n; ++i) {
            if (ess_mask[static_cast<size_t>(i)] != 0u) {
                v_half(i) = 0.0;
            } else {
                v_half(i) = v_(i) + 0.5 * dt_s * a_(i);
                u_(i) += dt_s * v_half(i);
            }
        }
        if (!roller_plan_.node_roller_normals.empty()) {
            project_vector_oblique_rollers(roller_plan_, v_half);
        }
        enforce_essential_bcs_on_state();

        // Advance displacement-form ADE-CFS-PML memory variables synchronously to t^{n+1}
        // BEFORE evaluating f^{n+1} so psi^{n+1} and p_v^{n+1} match U^{n+1} with zero
        // one-step splitting lag (eliminates discrete PML entrance impedance mismatch!).
        if (pml_state_ != nullptr && pml_state_->is_enabled()) {
            pml_state_->advance_memory(u_prev, u_, v_half, v_half, dt_s);
        }

        if (ops_->has_any_rotation() && m_next_soa != nullptr) {
            if (!ops_->assemble_rotational_stiffness(m_next_soa, n_parent_nodes, error)) {
                return false;
            }
        }

        mfem::Vector f_next(n);
        if (!assemble_total_rhs(
                t_next_s, dt_s, m_next_soa, n_parent_nodes, f_ext_next_opt, u_, f_next, error)) {
            return false;
        }
        if (ops_->has_any_barnett() && m_next_soa != nullptr) {
            mfem::Vector f_edh;
            if (!ops_->assemble_barnett_edh_rhs(
                    m_next_soa, dm_dt_next_soa, n_parent_nodes, &v_half, f_edh, true, error)) {
                return false;
            }
            f_next += f_edh;
        }

        mfem::Vector ku(n);
        double gl_e_el = 0.0;
        double gl_min_j = 1.0;
        double gl_max_e = 0.0;
        if (ops_->has_any_green_lagrange()) {
            if (!ops_->assemble_green_lagrange_internal_force_and_tangent(
                    u_, ku, nullptr, gl_e_el, gl_min_j, gl_max_e, error)) {
                return false;
            }
        } else {
            ops_->stiffness_matrix().Mult(u_, ku);
        }
        if (ops_->k_rot_matrix() != nullptr) {
            mfem::Vector kru(n);
            ops_->k_rot_matrix()->Mult(u_, kru);
            ku += kru;
        }
        if (piezo_ops_ != nullptr && piezo_ops_->active()) {
            if (!piezo_ops_->solve_gauss_given_u(u_, t_next_s, phi_, last_gauss_residual_norm_, error)) {
                return false;
            }
            mfem::Vector kup_phi(n);
            piezo_ops_->k_u_phi().Mult(phi_, kup_phi);
            ku += kup_phi;
        }

        const mfem::Vector &mass = ops_->lumped_mass();
        const double half_dt = 0.5 * dt_s;
        mfem::Vector damping_force(n);
        if (has_damping_remainder_) ops_->damping_matrix().Mult(v_half, damping_force);
        for (int i = 0; i < n; ++i) {
            const double drag = has_damping_remainder_ ? damping_force(i) : ops_->central_difference_diagonal(i) * v_half(i);
            a_(i) = ess_mask[i] ? 0.0 : (f_next(i) - ku(i) - drag) / (mass(i) + half_dt * ops_->central_difference_diagonal(i));
        }
        if (has_damping_remainder_) {
            if (!roller_plan_.node_roller_normals.empty()) project_vector_oblique_rollers(roller_plan_, a_);
            ops_->damping_matrix().Mult(a_, damping_force);
            for (int i = 0; i < n; ++i) {
                if (!ess_mask[i]) {
                    a_(i) -= half_dt * (damping_force(i) - ops_->central_difference_diagonal(i) * a_(i)) / (mass(i) + half_dt * ops_->central_difference_diagonal(i));
                }
            }
        }
        for (int i = 0; i < n; ++i) v_(i) = v_half(i) + half_dt * a_(i);
        enforce_essential_bcs_on_state();
        f_prev_ = f_next;

        current_time_s_ = t_next_s;
        out_diag.linear_rel_residual = 0.0;
        out_diag.linear_iterations = 1;
        out_diag.e_el_j = ops_->has_any_green_lagrange() ? gl_e_el : ops_->compute_elastic_energy(u_);
        out_diag.e_kin_el_j = ops_->compute_kinetic_energy(v_, true);
        out_diag.interface_energy_j = ops_->compute_interface_energy(u_);
        out_diag.min_deformation_jacobian = gl_min_j;
        out_diag.max_green_lagrange_strain = gl_max_e;
        if (piezo_ops_ != nullptr && piezo_ops_->active()) {
            const PiezoTelemetrySnapshot pt = piezo_ops_->evaluate_telemetry(u_, phi_, out_diag.e_el_j);
            out_diag.e_elec_j = pt.e_elec_j;
            out_diag.h_piezo_j = pt.h_piezo_j;
            out_diag.gauss_residual_norm = pt.gauss_residual_norm;
            out_diag.max_abs_phi_e_v = pt.max_abs_phi_e_v;
            last_gauss_residual_norm_ = pt.gauss_residual_norm;
        }
        out_diag.resolved_linear_solver = resolved_solver_label_;
        return true;
    }

    if (ops_->has_any_green_lagrange()) {
        return advance_step_green_lagrange(
            t_next_s, dt_s, m_next_soa, n_parent_nodes, f_ext_next_opt, dm_dt_next_soa, out_diag, error);
    }

    // Implicit Generalized-alpha in mass-scaled [kg] form:
    //   c_M = 1 - alpha_m = (2 - rho_inf) / (1 + rho_inf)
    //   c_f = 1 - alpha_f = 1 / (1 + rho_inf)
    //   K_eff = c_M * M + c_f * gamma * dt * D + c_f * beta * dt^2 * K_tot
    const double c_m = 1.0 - alpha_m_;
    const double c_f = 1.0 - alpha_f_;

    if (ops_->has_any_rotation() && m_next_soa != nullptr) {
        if (!ops_->assemble_rotational_stiffness(m_next_soa, n_parent_nodes, error)) {
            return false;
        }
    }

    // Predictor displacement and velocity.
    mfem::Vector u_pred(n);
    mfem::Vector v_pred(n);
    const double half_m_beta = 0.5 - beta_;
    const double one_m_gamma = 1.0 - gamma_;
    for (int i = 0; i < n; ++i) {
        u_pred(i) = u_(i) + dt_s * v_(i) + dt_s * dt_s * half_m_beta * a_(i);
        v_pred(i) = v_(i) + dt_s * one_m_gamma * a_(i);
    }
    // Enforce zero predictor acceleration/velocity on essential DOFs and oblique rollers.
    for (size_t k = 0; k < constraints_.essential_dofs.size(); ++k) {
        const int d = constraints_.essential_dofs[k];
        if (d >= 0 && d < n) {
            u_pred(d) = (k < constraints_.essential_values.size())
                ? constraints_.essential_values[k]
                : 0.0;
            v_pred(d) = 0.0;
        }
    }
    if (!roller_plan_.node_roller_normals.empty()) {
        project_vector_oblique_rollers(roller_plan_, u_pred);
        project_vector_oblique_rollers(roller_plan_, v_pred);
    }

    // Assemble base RHS once (magnetoelastic + external + drives + FDT noise), without PML correction.
    mfem::Vector f_base_next(n);
    if (!assemble_base_rhs(
            t_next_s, dt_s, m_next_soa, n_parent_nodes, f_ext_next_opt, f_base_next, error)) {
        return false;
    }

    const bool use_mkl_frozen_pcg =
        (policy_.resolved_kind == FemMechanicalCpuSolverKind::MklPardisoDirect);
    const bool use_mumps_cached =
        (policy_.resolved_kind == FemMechanicalCpuSolverKind::MpiMumpsDirect);

    const double c_d_step = c_f * gamma_ * dt_s;
    const double c_k_step = c_f * beta_ * dt_s * dt_s;
    const bool use_krot_step = (ops_->k_rot_matrix() != nullptr);

    // Prepare persistent MKL PARDISO union CSR + Frozen-Factor PCG solver if active.
    if (use_mkl_frozen_pcg) {
        bool need_init = (!mkl_dyn_initialized_ || !mkl_dyn_solver_);
        if (!need_init && use_krot_step) {
            const mfem::SparseMatrix *krot_ptr = ops_->k_rot_matrix();
            mfem::SparseMatrix krot_rot;
            if (!roller_plan_.node_rotations.empty()) {
                apply_nodal_rotations_to_sparse_matrix(
                    *krot_ptr, roller_plan_.node_rotations, krot_rot);
                krot_ptr = &krot_rot;
            }
            std::vector<double> new_krot_vals;
            if (extract_upper_values_matching_pattern(
                    *krot_ptr, mkl_union_ia_, mkl_union_ja_, mkl_ess_mask_, new_krot_vals)) {
                if (!mkl_dyn_solver_->update_dynamic_krot_values(new_krot_vals, error)) {
                    return false;
                }
            } else {
                need_init = true;
            }
        }
        if (need_init) {
            const mfem::SparseMatrix *m_ptr = &ops_->mass_matrix();
            const mfem::SparseMatrix *d_ptr = &ops_->damping_matrix();
            const mfem::SparseMatrix *k_ptr = &ops_->stiffness_matrix();
            const mfem::SparseMatrix *krot_ptr = ops_->k_rot_matrix();
            mfem::SparseMatrix m_rot, d_rot, k_rot_mat, krot_rot;
            if (!roller_plan_.node_rotations.empty()) {
                apply_nodal_rotations_to_sparse_matrix(*m_ptr, roller_plan_.node_rotations, m_rot);
                apply_nodal_rotations_to_sparse_matrix(*d_ptr, roller_plan_.node_rotations, d_rot);
                apply_nodal_rotations_to_sparse_matrix(*k_ptr, roller_plan_.node_rotations, k_rot_mat);
                m_ptr = &m_rot;
                d_ptr = &d_rot;
                k_ptr = &k_rot_mat;
                if (krot_ptr != nullptr) {
                    apply_nodal_rotations_to_sparse_matrix(*krot_ptr, roller_plan_.node_rotations, krot_rot);
                    krot_ptr = &krot_rot;
                }
            }
            MklUnionUpperCsrTriple triple;
            double ess_diag_m = 1.0;
            if (!build_union_upper_csr_triple(
                    *m_ptr, *d_ptr, *k_ptr, krot_ptr, mkl_ess_mask_, triple, ess_diag_m, error)) {
                return false;
            }
            mkl_union_ia_ = triple.ia;
            mkl_union_ja_ = triple.ja;

            CpuMklPardisoConfig cfg{};
            cfg.ooc_mode = policy_.mkl_ooc_mode;
            cfg.rel_tol = (policy_.rtol > 0.0) ? std::min(policy_.rtol, 1e-11) : 1e-11;
            cfg.abs_tol = policy_.atol;
            cfg.dt_refactor_min_ratio = policy_.dt_refactor_min_ratio;
            cfg.dt_refactor_max_ratio = policy_.dt_refactor_max_ratio;
            cfg.max_frozen_pcg_iters = policy_.max_frozen_pcg_iters;
            cfg.ram_budget_mb = policy_.mkl_ram_budget_mb;

            if (!mkl_dyn_solver_) {
                mkl_dyn_solver_ = std::make_unique<CpuMklPardisoSolver>();
            }
            if (!mkl_dyn_solver_->initialize_dynamic_operators(
                    triple, cfg, c_m, c_d_step, c_k_step, dt_s, use_krot_step, error)) {
                mkl_dyn_initialized_ = false;
                return false;
            }
            mkl_dyn_initialized_ = true;
            resolved_solver_label_ = mkl_dyn_solver_->resolved_linear_solver_label();
        }
    }

    // Build or reuse K_eff [kg] for non-MKL solvers (MUMPS BLR / HyprePCG / Dense fallback).
    std::unique_ptr<mfem::SparseMatrix> k_eff_tmp;
    const mfem::SparseMatrix *k_eff_ptr = nullptr;
    if (!use_mkl_frozen_pcg) {
        const bool can_cache = !ops_->has_any_rotation();
        if (can_cache && cached_keff_ != nullptr && std::abs(cached_keff_dt_ - dt_s) <= 1e-15 * dt_s) {
            k_eff_ptr = cached_keff_.get();
        } else {
            std::unique_ptr<mfem::SparseMatrix> md(
                mfem::Add(c_m, ops_->mass_matrix(), c_d_step, ops_->damping_matrix()));
            std::unique_ptr<mfem::SparseMatrix> keff(
                mfem::Add(1.0, *md, c_k_step, ops_->stiffness_matrix()));
            if (ops_->k_rot_matrix() != nullptr) {
                std::unique_ptr<mfem::SparseMatrix> keff2(
                    mfem::Add(1.0, *keff, c_k_step, *ops_->k_rot_matrix()));
                keff = std::move(keff2);
            }
            keff->Finalize();
            if (!roller_plan_.node_rotations.empty()) {
                auto keff_rot = std::make_unique<mfem::SparseMatrix>();
                apply_nodal_rotations_to_sparse_matrix(*keff, roller_plan_.node_rotations, *keff_rot);
                keff = std::move(keff_rot);
            }
            dt_refactor_count_ += 1u;
            if (can_cache) {
                cached_keff_ = std::move(keff);
                cached_keff_dt_ = dt_s;
                k_eff_ptr = cached_keff_.get();
            } else {
                k_eff_tmp = std::move(keff);
                k_eff_ptr = k_eff_tmp.get();
            }

            if (use_mumps_cached) {
#if defined(MFEM_USE_MPI) && defined(FULLMAG_FEM_HAS_MUMPS) && FULLMAG_FEM_HAS_MUMPS
                cached_keff_elim_ = std::make_unique<mfem::SparseMatrix>();
                build_symmetrically_eliminated_sparse(*k_eff_ptr, mkl_ess_mask_, *cached_keff_elim_);
                if (!mumps_dyn_solver_) {
                    mumps_dyn_solver_ = std::make_unique<MpiMumpsElasticSolver>();
                }
                MPI_Comm comm = select_dynamic_mumps_comm(n);
                MumpsElasticConfig mcfg{};
                mcfg.symmetry = MumpsSymmetryKind::Spd;
                mcfg.use_blr = policy_.mumps_use_blr;
                mcfg.blr_tol = policy_.mumps_blr_tol;
                mcfg.rel_tol = std::max(policy_.rtol * 10.0, 1e-10);
                if (!mumps_dyn_solver_->factorize_sparse_matrix(comm, *cached_keff_elim_, mcfg, error)) {
                    mumps_dyn_valid_ = false;
                    return false;
                }
                mumps_dyn_valid_ = true;
                resolved_solver_label_ = mumps_dyn_solver_->resolved_linear_solver_label();
#else
                error = "MpiMumpsDirect requested without MUMPS/MPI support";
                return false;
#endif
            }
        }
    }

    // Precompute the PML-independent portion of r_eff:
    //   r_static = alpha_f * f^n - alpha_m * M A^n - D v_alpha - K_tot u_alpha
    mfem::Vector r_static(n);
    for (int i = 0; i < n; ++i) {
        r_static(i) = alpha_f_ * f_prev_(i);
    }
    mfem::Vector tmp(n);
    mfem::Vector u_alpha(n);
    mfem::Vector v_alpha(n);
    for (int i = 0; i < n; ++i) {
        u_alpha(i) = c_f * u_pred(i) + alpha_f_ * u_(i);
        v_alpha(i) = c_f * v_pred(i) + alpha_f_ * v_(i);
    }
    ops_->mass_matrix().Mult(a_, tmp);
    r_static.Add(-alpha_m_, tmp);
    ops_->damping_matrix().Mult(v_alpha, tmp);
    r_static -= tmp;
    ops_->stiffness_matrix().Mult(u_alpha, tmp);
    r_static -= tmp;
    if (ops_->k_rot_matrix() != nullptr) {
        ops_->k_rot_matrix()->Mult(u_alpha, tmp);
        r_static -= tmp;
    }

    const bool pml_active = (pml_state_ != nullptr && pml_state_->is_enabled());
    const bool barnett_active = (ops_->has_any_barnett() && m_next_soa != nullptr);
    const AdeCfsPmlState::Backup pml_before = pml_active ? pml_state_->save_state() : AdeCfsPmlState::Backup{};
    // When ADE-CFS-PML is active, perform 3 passes; when Barnett EdH is active, perform 2 passes
    // reusing the ALREADY-FACTORIZED solver so the rank-1 parallel drag matches v^{n+1} to < 1e-11!
    const int n_passes = pml_active ? 3 : (barnett_active ? 2 : 1);

    mfem::Vector u_trial(u_pred);
    mfem::Vector v_trial(v_pred);
    mfem::Vector a_next(n);
    mfem::Vector f_next(n);
    std::vector<double> zero_ess(roller_plan_.rotated_ess_dofs.size(), 0.0);

    int max_pass_iters = 0;
    double last_rel_res = 0.0;
    for (int pass = 0; pass < n_passes; ++pass) {
        f_next = f_base_next;
        if (pml_active) {
            pml_state_->restore_state(pml_before);
            pml_state_->advance_memory(u_prev, u_trial, v_prev, v_trial, dt_s);
            pml_state_->add_pml_rhs_correction(u_trial, f_next);
        }
        if (barnett_active) {
            mfem::Vector f_edh;
            if (!ops_->assemble_barnett_edh_rhs(
                    m_next_soa, dm_dt_next_soa, n_parent_nodes, &v_trial, f_edh, true, error)) {
                if (pml_active) {
                    pml_state_->restore_state(pml_before);
                }
                return false;
            }
            f_next += f_edh;
        }

        mfem::Vector r_eff(r_static);
        r_eff.Add(c_f, f_next);

        int pass_iters = 0;
        if (use_mkl_frozen_pcg) {
            mfem::Vector r_solve;
            if (roller_plan_.node_rotations.empty()) {
                r_solve = r_eff;
            } else {
                rotate_vector_lab_to_local(roller_plan_.node_rotations, r_eff, r_solve);
            }
            for (int d : roller_plan_.rotated_ess_dofs) {
                if (d >= 0 && d < n) {
                    r_solve(d) = 0.0;
                }
            }
            mfem::Vector a_solve(n);
            a_solve = 0.0;
            CpuMklFrozenPcgResult pcg_res{};
            if (!mkl_dyn_solver_->solve_dynamic_frozen_pcg(
                    r_solve.GetData(),
                    a_solve.GetData(),
                    false,
                    dt_s,
                    c_m,
                    c_d_step,
                    c_k_step,
                    use_krot_step,
                    false,
                    false,
                    pcg_res,
                    error)) {
                if (pml_active) {
                    pml_state_->restore_state(pml_before);
                }
                return false;
            }
            last_rel_res = pcg_res.true_rel_residual;
            pass_iters = pcg_res.used_frozen_pcg ? static_cast<int>(pcg_res.pcg_iters) : 1;
            max_pcg_iters_ = std::max(max_pcg_iters_, mkl_dyn_solver_->max_pcg_iters_observed());
            dt_refactor_count_ = mkl_dyn_solver_->dt_refactor_count();
            resolved_solver_label_ = mkl_dyn_solver_->resolved_linear_solver_label();
            for (int d : roller_plan_.rotated_ess_dofs) {
                if (d >= 0 && d < n) {
                    a_solve(d) = 0.0;
                }
            }
            if (roller_plan_.node_rotations.empty()) {
                a_next = a_solve;
            } else {
                rotate_vector_local_to_lab(roller_plan_.node_rotations, a_solve, a_next);
            }
        } else if (use_mumps_cached) {
#if defined(MFEM_USE_MPI) && defined(FULLMAG_FEM_HAS_MUMPS) && FULLMAG_FEM_HAS_MUMPS
            mfem::Vector r_solve;
            if (roller_plan_.node_rotations.empty()) {
                r_solve = r_eff;
            } else {
                rotate_vector_lab_to_local(roller_plan_.node_rotations, r_eff, r_solve);
            }
            for (int d : roller_plan_.rotated_ess_dofs) {
                if (d >= 0 && d < n) {
                    r_solve(d) = 0.0;
                }
            }
            mfem::Vector a_solve(n);
            a_solve = 0.0;
            MumpsSolveDiagnostics mdiag{};
            if (!mumps_dyn_solver_ || !mumps_dyn_valid_ || !cached_keff_elim_ ||
                !mumps_dyn_solver_->solve_replicated_vector(
                    *cached_keff_elim_, r_solve, a_solve, mdiag, error)) {
                if (pml_active) {
                    pml_state_->restore_state(pml_before);
                }
                return false;
            }
            last_rel_res = mdiag.rel_residual;
            pass_iters = std::max(1, mdiag.refinement_steps + 1);
            resolved_solver_label_ = mumps_dyn_solver_->resolved_linear_solver_label();
            for (int d : roller_plan_.rotated_ess_dofs) {
                if (d >= 0 && d < n) {
                    a_solve(d) = 0.0;
                }
            }
            if (roller_plan_.node_rotations.empty()) {
                a_next = a_solve;
            } else {
                rotate_vector_local_to_lab(roller_plan_.node_rotations, a_solve, a_next);
            }
#else
            error = "MpiMumpsDirect requested without MUMPS/MPI support";
            return false;
#endif
        } else if (roller_plan_.node_rotations.empty()) {
            if (!solve_cpu_spd_linear_system(
                    *k_eff_ptr,
                    r_eff,
                    roller_plan_.rotated_ess_dofs,
                    zero_ess,
                    policy_,
                    &ops_->u_fespace(),
                    a_next,
                    last_rel_res,
                    pass_iters,
                    error)) {
                if (pml_active) {
                    pml_state_->restore_state(pml_before);
                }
                return false;
            }
            resolved_solver_label_ = policy_.label;
        } else {
            mfem::Vector r_rot, a_rot;
            rotate_vector_lab_to_local(roller_plan_.node_rotations, r_eff, r_rot);
            if (!solve_cpu_spd_linear_system(
                    *k_eff_ptr,
                    r_rot,
                    roller_plan_.rotated_ess_dofs,
                    zero_ess,
                    policy_,
                    &ops_->u_fespace(),
                    a_rot,
                    last_rel_res,
                    pass_iters,
                    error)) {
                if (pml_active) {
                    pml_state_->restore_state(pml_before);
                }
                return false;
            }
            resolved_solver_label_ = policy_.label;
            rotate_vector_local_to_lab(roller_plan_.node_rotations, a_rot, a_next);
        }
        max_pass_iters = std::max(max_pass_iters, pass_iters);

        for (int i = 0; i < n; ++i) {
            u_trial(i) = u_pred(i) + beta_ * dt_s * dt_s * a_next(i);
            v_trial(i) = v_pred(i) + gamma_ * dt_s * a_next(i);
        }
        for (size_t k = 0; k < constraints_.essential_dofs.size(); ++k) {
            const int d = constraints_.essential_dofs[k];
            if (d >= 0 && d < n) {
                u_trial(d) = (k < constraints_.essential_values.size())
                    ? constraints_.essential_values[k]
                    : 0.0;
                v_trial(d) = 0.0;
            }
        }
        if (!roller_plan_.node_roller_normals.empty()) {
            project_vector_oblique_rollers(roller_plan_, u_trial);
            project_vector_oblique_rollers(roller_plan_, v_trial);
        }
    }

    // Commit final state and synchronized PML memory.
    a_ = a_next;
    u_ = u_trial;
    v_ = v_trial;
    enforce_essential_bcs_on_state();
    f_prev_ = f_next;

    if (pml_active) {
        pml_state_->restore_state(pml_before);
        pml_state_->advance_memory(u_prev, u_, v_prev, v_, dt_s);
    }

    current_time_s_ = t_next_s;
    out_diag.linear_rel_residual = last_rel_res;
    out_diag.linear_iterations = max_pass_iters;
    out_diag.e_el_j = ops_->compute_elastic_energy(u_);
    out_diag.e_kin_el_j = ops_->compute_kinetic_energy(v_, false);
    out_diag.interface_energy_j = ops_->compute_interface_energy(u_);
    out_diag.resolved_linear_solver = resolved_solver_label_;
    return true;
}

bool GeneralizedAlphaStepper::advance_step_taylor_hood(
    double t_next_s,
    double dt_s,
    const double *m_next_soa,
    uint32_t n_parent_nodes,
    const mfem::Vector *f_ext_next_opt,
    const double *dm_dt_next_soa,
    ElastodynamicsStepDiagnostics &out_diag,
    std::string &error)
{
    if (is_explicit()) {
        error = "taylor_hood_incompatible_with_explicit_central_difference";
        return false;
    }
    if (policy_.resolved_kind == FemMechanicalCpuSolverKind::HyprePcgBoomerAmgElasticity) {
        error = "taylor_hood_requires_symmetric_indefinite_direct_solver";
        return false;
    }
    if (!ops_->b_pu_matrix() || !ops_->c_pp_matrix()) {
        error = "GeneralizedAlphaStepper: Taylor-Hood B/C_pp matrices are not assembled";
        return false;
    }

    const int n_u = ops_->n_vdofs();
    const int n_p = ops_->n_p_dofs();
    const int n_tot = n_u + n_p;
    const mfem::SparseMatrix &b_pu = *ops_->b_pu_matrix();
    const mfem::SparseMatrix &c_pp = *ops_->c_pp_matrix();

    if (p_.Size() != n_p) {
        p_.SetSize(n_p);
        p_ = 0.0;
    }

    const double c_m = 1.0 - alpha_m_;
    const double c_f = 1.0 - alpha_f_;
    const double c_d_step = c_f * gamma_ * dt_s;
    const double c_k_step = c_f * beta_ * dt_s * dt_s;
    const double beta_dt2 = beta_ * dt_s * dt_s;

    // Mass+stiffness balanced pressure congruence scaling alpha_p_dyn:
    //   K_eff ~ c_m*rho*h^3 + c_f*beta*dt^2*mu*h,  (c_f * alpha_p_dyn) * B ~ c_f * alpha_p_dyn * h^2.
    const double alpha_p_dyn =
        (c_m / std::max(c_f, 1e-12)) * rho_ref_kg_m3_ * ops_->h_ref_m() +
        beta_dt2 * ops_->alpha_p_static();
    const double alpha_p_use = (std::isfinite(alpha_p_dyn) && alpha_p_dyn > 0.0)
        ? alpha_p_dyn
        : std::max(ops_->alpha_p_static(), 1.0);

    mfem::Vector u_prev(u_);
    mfem::Vector v_prev(v_);

    if (ops_->has_any_rotation() && m_next_soa != nullptr) {
        if (!ops_->assemble_rotational_stiffness(m_next_soa, n_parent_nodes, error)) {
            return false;
        }
    }

    // Predictor displacement and velocity.
    mfem::Vector u_pred(n_u), v_pred(n_u);
    const double half_m_beta = 0.5 - beta_;
    const double one_m_gamma = 1.0 - gamma_;
    for (int i = 0; i < n_u; ++i) {
        u_pred(i) = u_(i) + dt_s * v_(i) + dt_s * dt_s * half_m_beta * a_(i);
        v_pred(i) = v_(i) + dt_s * one_m_gamma * a_(i);
    }
    for (size_t k = 0; k < constraints_.essential_dofs.size(); ++k) {
        const int d = constraints_.essential_dofs[k];
        if (d >= 0 && d < n_u) {
            u_pred(d) = (k < constraints_.essential_values.size())
                ? constraints_.essential_values[k]
                : 0.0;
            v_pred(d) = 0.0;
        }
    }
    if (!roller_plan_.node_roller_normals.empty()) {
        project_vector_oblique_rollers(roller_plan_, u_pred);
        project_vector_oblique_rollers(roller_plan_, v_pred);
    }

    mfem::Vector f_base_next(n_u);
    if (!assemble_base_rhs(
            t_next_s, dt_s, m_next_soa, n_parent_nodes, f_ext_next_opt, f_base_next, error)) {
        return false;
    }

    // Build or reuse symmetric indefinite saddle-point factorization (NEVER SPD PCG!):
    //   [ K_eff_elim               , (c_f * alpha_p) * B_free^T        ] [ A^{n+1}       ]
    //   [ (c_f * alpha_p) * B_free , -(c_f * alpha_p^2 / beta_dt2) Cpp ] [ P_tilde^{n+1} ]
    const bool is_mkl = (policy_.resolved_kind == FemMechanicalCpuSolverKind::MklPardisoDirect);
    const bool is_mumps = (policy_.resolved_kind == FemMechanicalCpuSolverKind::MpiMumpsDirect);
    const bool can_cache = !ops_->has_any_rotation();
    const bool dt_matches =
        can_cache && cached_th_saddle_ && cached_th_dt_ > 0.0 &&
        std::abs(cached_th_dt_ - dt_s) <= 1e-14 * dt_s &&
        ((is_mkl && mkl_th_valid_ && mkl_th_solver_ && mkl_th_solver_->is_factorized()) ||
         (is_mumps && mumps_th_valid_ && mumps_th_solver_ && mumps_th_solver_->is_factorized()));

    std::unique_ptr<mfem::SparseMatrix> saddle_tmp;
    const mfem::SparseMatrix *saddle_ptr = nullptr;
    double active_alpha_p = alpha_p_use;

    if (dt_matches) {
        saddle_ptr = cached_th_saddle_.get();
        active_alpha_p = cached_th_alpha_p_;
    } else {
        std::unique_ptr<mfem::SparseMatrix> md(
            mfem::Add(c_m, ops_->mass_matrix(), c_d_step, ops_->damping_matrix()));
        std::unique_ptr<mfem::SparseMatrix> keff(
            mfem::Add(1.0, *md, c_k_step, ops_->stiffness_matrix()));
        if (ops_->k_rot_matrix() != nullptr) {
            std::unique_ptr<mfem::SparseMatrix> keff2(
                mfem::Add(1.0, *keff, c_k_step, *ops_->k_rot_matrix()));
            keff = std::move(keff2);
        }
        keff->Finalize();

        mfem::SparseMatrix b_rot;
        const mfem::SparseMatrix *b_solve_ptr = &b_pu;
        if (!roller_plan_.node_rotations.empty()) {
            auto keff_rot = std::make_unique<mfem::SparseMatrix>();
            apply_nodal_rotations_to_sparse_matrix(*keff, roller_plan_.node_rotations, *keff_rot);
            keff = std::move(keff_rot);
            apply_nodal_rotations_to_b_matrix(b_pu, roller_plan_.node_rotations, b_rot);
            b_solve_ptr = &b_rot;
        }

        double diag_scale = 0.0;
        for (int i = 0; i < n_u; ++i) {
            diag_scale = std::max(
                diag_scale,
                std::abs(static_cast<const mfem::SparseMatrix &>(*keff)(i, i)));
        }
        if (!(diag_scale > 0.0)) {
            diag_scale = 1.0;
        }

        auto saddle = std::make_unique<mfem::SparseMatrix>(n_tot, n_tot);
        {
            const int *Ik = keff->GetI();
            const int *Jk = keff->GetJ();
            const double *Dk = keff->GetData();
            for (int i = 0; i < n_u; ++i) {
                if (mkl_ess_mask_[static_cast<size_t>(i)] != 0u) {
                    saddle->Add(i, i, diag_scale);
                    continue;
                }
                for (int k = Ik[i]; k < Ik[i + 1]; ++k) {
                    const int j = Jk[k];
                    if (j < 0 || j >= n_u || mkl_ess_mask_[static_cast<size_t>(j)] != 0u) {
                        continue;
                    }
                    if (Dk[k] != 0.0) {
                        saddle->Add(i, j, Dk[k]);
                    }
                }
            }
            const double b_scale = c_f * active_alpha_p;
            const int *Ib = b_solve_ptr->GetI();
            const int *Jb = b_solve_ptr->GetJ();
            const double *Db = b_solve_ptr->GetData();
            for (int a = 0; a < n_p; ++a) {
                for (int k = Ib[a]; k < Ib[a + 1]; ++k) {
                    const int j = Jb[k];
                    if (j < 0 || j >= n_u || mkl_ess_mask_[static_cast<size_t>(j)] != 0u) {
                        continue;
                    }
                    const double v = b_scale * Db[k];
                    if (v != 0.0) {
                        saddle->Add(n_u + a, j, v);
                        saddle->Add(j, n_u + a, v);
                    }
                }
            }
            const double c_scale = -(c_f * active_alpha_p * active_alpha_p) / beta_dt2;
            const int *Ic = c_pp.GetI();
            const int *Jc = c_pp.GetJ();
            const double *Dc = c_pp.GetData();
            for (int a = 0; a < n_p; ++a) {
                for (int k = Ic[a]; k < Ic[a + 1]; ++k) {
                    const int b = Jc[k];
                    const double v = c_scale * Dc[k];
                    if (v != 0.0) {
                        saddle->Add(n_u + a, n_u + b, v);
                    }
                }
            }
        }
        saddle->Finalize();

        dt_refactor_count_ += 1u;
        if (is_mkl) {
            if (!mkl_th_solver_) {
                mkl_th_solver_ = std::make_unique<CpuMklPardisoSolver>();
            }
            if (!mkl_th_solver_->factorize_sparse_matrix(
                    *saddle,
                    /*mtype=*/-2,
                    policy_.mkl_ooc_mode,
                    nullptr,
                    1.0,
                    error,
                    policy_.mkl_ram_budget_mb)) {
                mkl_th_valid_ = false;
                return false;
            }
            mkl_th_valid_ = true;
            resolved_solver_label_ = mkl_th_solver_->resolved_linear_solver_label();
        } else if (is_mumps) {
#if defined(MFEM_USE_MPI) && defined(FULLMAG_FEM_HAS_MUMPS) && FULLMAG_FEM_HAS_MUMPS
            if (!mumps_th_solver_) {
                mumps_th_solver_ = std::make_unique<MpiMumpsElasticSolver>();
            }
            MPI_Comm comm = select_dynamic_mumps_comm(n_tot);
            MumpsElasticConfig mcfg{};
            mcfg.symmetry = MumpsSymmetryKind::SymmetricIndefinite;
            mcfg.use_blr = policy_.mumps_use_blr;
            mcfg.blr_tol = policy_.mumps_blr_tol;
            mcfg.workspace_relaxation_pct = 40;
            mcfg.max_refinement_steps = 2;
            mcfg.rel_tol = std::max(policy_.rtol * 10.0, 1e-10);
            if (!mumps_th_solver_->factorize_sparse_matrix(comm, *saddle, mcfg, error)) {
                mumps_th_valid_ = false;
                return false;
            }
            mumps_th_valid_ = true;
            resolved_solver_label_ = mumps_th_solver_->resolved_linear_solver_label();
#else
            error = "MpiMumpsDirect requested without MUMPS/MPI support";
            return false;
#endif
        } else {
            resolved_solver_label_ = policy_.label;
        }

        if (can_cache) {
            cached_th_saddle_ = std::move(saddle);
            cached_th_dt_ = dt_s;
            cached_th_alpha_p_ = active_alpha_p;
            saddle_ptr = cached_th_saddle_.get();
        } else {
            saddle_tmp = std::move(saddle);
            saddle_ptr = saddle_tmp.get();
        }
    }

    // Precompute static portion of momentum RHS and constant pressure RHS:
    //   r_static = alpha_f * f^n - alpha_m * M A^n - D v_alpha - (A_uu + K_rot) u_alpha - alpha_f * B^T P^n
    //   r_p      = -(c_f * alpha_p / beta_dt2) * B * u_pred
    mfem::Vector r_static(n_u), tmp(n_u), u_alpha(n_u), v_alpha(n_u);
    for (int i = 0; i < n_u; ++i) {
        r_static(i) = alpha_f_ * f_prev_(i);
        u_alpha(i) = c_f * u_pred(i) + alpha_f_ * u_(i);
        v_alpha(i) = c_f * v_pred(i) + alpha_f_ * v_(i);
    }
    ops_->mass_matrix().Mult(a_, tmp);
    r_static.Add(-alpha_m_, tmp);
    ops_->damping_matrix().Mult(v_alpha, tmp);
    r_static -= tmp;
    ops_->stiffness_matrix().Mult(u_alpha, tmp);
    r_static -= tmp;
    if (ops_->k_rot_matrix() != nullptr) {
        ops_->k_rot_matrix()->Mult(u_alpha, tmp);
        r_static -= tmp;
    }
    b_pu.MultTranspose(p_, tmp);
    r_static.Add(-alpha_f_, tmp);

    mfem::Vector bu_pred(n_p);
    b_pu.Mult(u_pred, bu_pred);
    const double rp_scale = -(c_f * active_alpha_p) / beta_dt2;

    const bool pml_active = (pml_state_ != nullptr && pml_state_->is_enabled());
    const bool barnett_active = (ops_->has_any_barnett() && m_next_soa != nullptr);
    const AdeCfsPmlState::Backup pml_before = pml_active ? pml_state_->save_state() : AdeCfsPmlState::Backup{};
    const int n_passes = pml_active ? 3 : (barnett_active ? 2 : 1);

    mfem::Vector u_trial(u_pred), v_trial(v_pred), a_next(n_u), p_next(n_p), f_next(n_u);
    mfem::Vector rhs_tot(n_tot), sol_tot(n_tot);
    int max_pass_iters = 0;
    double last_rel_res = 0.0;

    for (int pass = 0; pass < n_passes; ++pass) {
        f_next = f_base_next;
        if (pml_active) {
            pml_state_->restore_state(pml_before);
            pml_state_->advance_memory(u_prev, u_trial, v_prev, v_trial, dt_s);
            pml_state_->add_pml_rhs_correction(u_trial, f_next);
        }
        if (barnett_active) {
            mfem::Vector f_edh;
            if (!ops_->assemble_barnett_edh_rhs(
                    m_next_soa, dm_dt_next_soa, n_parent_nodes, &v_trial, f_edh, true, error)) {
                if (pml_active) {
                    pml_state_->restore_state(pml_before);
                }
                return false;
            }
            f_next += f_edh;
        }

        mfem::Vector r_eff(r_static);
        r_eff.Add(c_f, f_next);
        mfem::Vector r_u_rot;
        if (roller_plan_.node_rotations.empty()) {
            r_u_rot = r_eff;
        } else {
            rotate_vector_lab_to_local(roller_plan_.node_rotations, r_eff, r_u_rot);
        }
        for (int i = 0; i < n_u; ++i) {
            rhs_tot(i) = (mkl_ess_mask_[static_cast<size_t>(i)] != 0u) ? 0.0 : r_u_rot(i);
        }
        for (int a = 0; a < n_p; ++a) {
            rhs_tot(n_u + a) = rp_scale * bu_pred(a);
        }

        sol_tot = 0.0;
        int pass_iters = 0;
        const double b_nrm = rhs_tot.Norml2();
        if (b_nrm > 0.0) {
            if (is_mkl) {
                if (!mkl_th_solver_->solve_csr(rhs_tot.GetData(), sol_tot.GetData(), error)) {
                    if (pml_active) pml_state_->restore_state(pml_before);
                    return false;
                }
                pass_iters = 1;
                mfem::Vector r_vec(n_tot), dx_vec(n_tot);
                for (int ref = 0; ref < 2; ++ref) {
                    saddle_ptr->Mult(sol_tot, r_vec);
                    r_vec.Neg();
                    r_vec += rhs_tot;
                    last_rel_res = r_vec.Norml2() / b_nrm;
                    if (last_rel_res <= 1e-13) {
                        break;
                    }
                    if (!mkl_th_solver_->solve_csr(r_vec.GetData(), dx_vec.GetData(), error)) {
                        if (pml_active) pml_state_->restore_state(pml_before);
                        return false;
                    }
                    sol_tot += dx_vec;
                    pass_iters += 1;
                }
                saddle_ptr->Mult(sol_tot, r_vec);
                r_vec.Neg();
                r_vec += rhs_tot;
                last_rel_res = r_vec.Norml2() / b_nrm;
            } else if (is_mumps) {
#if defined(MFEM_USE_MPI) && defined(FULLMAG_FEM_HAS_MUMPS) && FULLMAG_FEM_HAS_MUMPS
                MumpsSolveDiagnostics mdiag{};
                if (!mumps_th_solver_->solve_replicated_vector(
                        *saddle_ptr, rhs_tot, sol_tot, mdiag, error)) {
                    if (pml_active) pml_state_->restore_state(pml_before);
                    return false;
                }
                last_rel_res = mdiag.rel_residual;
                pass_iters = std::max(1, mdiag.refinement_steps + 1);
#else
                error = "MpiMumpsDirect requested without MUMPS/MPI support";
                return false;
#endif
            } else {
                if (n_tot > 3200) {
                    error = "taylor_hood_requires_symmetric_indefinite_direct_solver";
                    return false;
                }
                std::vector<double> dense_a(static_cast<size_t>(n_tot) * static_cast<size_t>(n_tot), 0.0);
                const int *Is = saddle_ptr->GetI();
                const int *Js = saddle_ptr->GetJ();
                const double *Ds = saddle_ptr->GetData();
                for (int i = 0; i < n_tot; ++i) {
                    for (int k = Is[i]; k < Is[i + 1]; ++k) {
                        dense_a[static_cast<size_t>(i) * n_tot + Js[k]] += Ds[k];
                    }
                }
                std::vector<double> b_vec(rhs_tot.GetData(), rhs_tot.GetData() + n_tot);
                std::vector<double> x_vec;
                if (!solve_dense_symmetric_system(n_tot, std::move(dense_a), b_vec, false, x_vec, error)) {
                    if (pml_active) pml_state_->restore_state(pml_before);
                    return false;
                }
                for (int i = 0; i < n_tot; ++i) {
                    sol_tot(i) = x_vec[static_cast<size_t>(i)];
                }
                mfem::Vector r_vec(n_tot);
                saddle_ptr->Mult(sol_tot, r_vec);
                r_vec -= rhs_tot;
                last_rel_res = r_vec.Norml2() / b_nrm;
                pass_iters = 1;
            }
            const double cert_tol = std::max(policy_.rtol * 100.0, 1e-8);
            if (!std::isfinite(last_rel_res) || last_rel_res > cert_tol) {
                if (pml_active) pml_state_->restore_state(pml_before);
                error = "Generalized-alpha Taylor-Hood saddle-point solve failed certification: rel_res=" +
                        std::to_string(last_rel_res);
                return false;
            }
        }
        max_pass_iters = std::max(max_pass_iters, pass_iters);

        mfem::Vector a_rot(n_u);
        for (int i = 0; i < n_u; ++i) {
            a_rot(i) = (mkl_ess_mask_[static_cast<size_t>(i)] != 0u) ? 0.0 : sol_tot(i);
        }
        if (roller_plan_.node_rotations.empty()) {
            a_next = a_rot;
        } else {
            rotate_vector_local_to_lab(roller_plan_.node_rotations, a_rot, a_next);
        }
        for (int a = 0; a < n_p; ++a) {
            p_next(a) = active_alpha_p * sol_tot(n_u + a);
        }

        for (int i = 0; i < n_u; ++i) {
            u_trial(i) = u_pred(i) + beta_dt2 * a_next(i);
            v_trial(i) = v_pred(i) + gamma_ * dt_s * a_next(i);
        }
        for (size_t k = 0; k < constraints_.essential_dofs.size(); ++k) {
            const int d = constraints_.essential_dofs[k];
            if (d >= 0 && d < n_u) {
                u_trial(d) = (k < constraints_.essential_values.size())
                    ? constraints_.essential_values[k]
                    : 0.0;
                v_trial(d) = 0.0;
            }
        }
        if (!roller_plan_.node_roller_normals.empty()) {
            project_vector_oblique_rollers(roller_plan_, u_trial);
            project_vector_oblique_rollers(roller_plan_, v_trial);
        }
    }

    // Commit final state (U^{n+1}, V^{n+1}, A^{n+1}, P^{n+1}) and certify pressure constraint residual.
    a_ = a_next;
    u_ = u_trial;
    v_ = v_trial;
    p_ = p_next;
    enforce_essential_bcs_on_state();
    f_prev_ = f_next;

    if (pml_active) {
        pml_state_->restore_state(pml_before);
        pml_state_->advance_memory(u_prev, u_, v_prev, v_, dt_s);
    }

    mfem::Vector bu_next(n_p), cp_next(n_p);
    b_pu.Mult(u_, bu_next);
    c_pp.Mult(p_, cp_next);
    double p_num2 = 0.0, bu_nrm2 = 0.0, cp_nrm2 = 0.0;
    for (int a = 0; a < n_p; ++a) {
        const double rp = bu_next(a) - cp_next(a);
        p_num2 += rp * rp;
        bu_nrm2 += bu_next(a) * bu_next(a);
        cp_nrm2 += cp_next(a) * cp_next(a);
    }
    const double p_scale = std::max(std::sqrt(bu_nrm2), std::sqrt(cp_nrm2)) + 1e-30;
    const double rel_p = std::sqrt(p_num2) / p_scale;
    max_pressure_residual_rel_ = std::max(max_pressure_residual_rel_, rel_p);

    current_time_s_ = t_next_s;
    out_diag.linear_rel_residual = last_rel_res;
    out_diag.pressure_residual_rel = rel_p;
    out_diag.linear_iterations = max_pass_iters;
    out_diag.e_el_j = ops_->compute_elastic_energy(u_, &p_);
    out_diag.e_kin_el_j = ops_->compute_kinetic_energy(v_, false);
    out_diag.interface_energy_j = ops_->compute_interface_energy(u_);
    out_diag.resolved_linear_solver = resolved_solver_label_;
    return true;
}

bool GeneralizedAlphaStepper::advance_step_green_lagrange(
    double t_next_s,
    double dt_s,
    const double *m_next_soa,
    uint32_t n_parent_nodes,
    const mfem::Vector *f_ext_next_opt,
    const double *dm_dt_next_soa,
    ElastodynamicsStepDiagnostics &out_diag,
    std::string &error)
{
    const int n = ops_->n_vdofs();
    const double c_m = 1.0 - alpha_m_;
    const double c_f = 1.0 - alpha_f_;
    const double c_d_step = c_f * gamma_ * dt_s;
    const double c_k_step = c_f * beta_ * dt_s * dt_s;
    const uint32_t max_iters = std::max(1u, nonlinear_cfg_.max_iterations);
    const double rtol = (nonlinear_cfg_.rtol > 0.0 && std::isfinite(nonlinear_cfg_.rtol))
        ? nonlinear_cfg_.rtol
        : 1.0e-10;
    const double atol = (nonlinear_cfg_.atol >= 0.0 && std::isfinite(nonlinear_cfg_.atol))
        ? nonlinear_cfg_.atol
        : 1.0e-12;

    if (ops_->has_any_rotation() && m_next_soa != nullptr) {
        if (!ops_->assemble_rotational_stiffness(m_next_soa, n_parent_nodes, error)) {
            return false;
        }
    }

    mfem::Vector u_prev(u_);
    mfem::Vector v_prev(v_);
    mfem::Vector a_prev(a_);

    mfem::Vector u_pred(n);
    mfem::Vector v_pred(n);
    const double half_m_beta = 0.5 - beta_;
    const double one_m_gamma = 1.0 - gamma_;
    for (int i = 0; i < n; ++i) {
        u_pred(i) = u_prev(i) + dt_s * v_prev(i) + dt_s * dt_s * half_m_beta * a_prev(i);
        v_pred(i) = v_prev(i) + dt_s * one_m_gamma * a_prev(i);
    }
    for (size_t k = 0; k < constraints_.essential_dofs.size(); ++k) {
        const int d = constraints_.essential_dofs[k];
        if (d >= 0 && d < n) {
            u_pred(d) = (k < constraints_.essential_values.size())
                ? constraints_.essential_values[k]
                : 0.0;
            v_pred(d) = 0.0;
        }
    }
    if (!roller_plan_.node_roller_normals.empty()) {
        project_vector_oblique_rollers(roller_plan_, u_pred);
        project_vector_oblique_rollers(roller_plan_, v_pred);
    }

    mfem::Vector f_base_next(n);
    if (!assemble_base_rhs(
            t_next_s, dt_s, m_next_soa, n_parent_nodes, f_ext_next_opt, f_base_next, error)) {
        return false;
    }

    const mfem::SparseMatrix &m_mat = ops_->mass_matrix();
    const mfem::SparseMatrix &d_mat = ops_->damping_matrix();
    std::vector<double> zero_ess(roller_plan_.rotated_ess_dofs.size(), 0.0);

    // Start Newton corrector from a_next = a_prev (or 0 if predictor inverts an element).
    mfem::Vector a_next(a_prev);
    mfem::Vector u_next(n), v_next(n);
    mfem::Vector u_alpha(n), v_alpha(n), a_alpha(n);
    auto update_kinematics = [&](const mfem::Vector &a_cand) {
        for (int i = 0; i < n; ++i) {
            u_next(i) = u_pred(i) + beta_ * dt_s * dt_s * a_cand(i);
            v_next(i) = v_pred(i) + gamma_ * dt_s * a_cand(i);
            u_alpha(i) = c_f * u_next(i) + alpha_f_ * u_prev(i);
            v_alpha(i) = c_f * v_next(i) + alpha_f_ * v_prev(i);
            a_alpha(i) = c_m * a_cand(i) + alpha_m_ * a_prev(i);
        }
        if (!roller_plan_.node_roller_normals.empty()) {
            project_vector_oblique_rollers(roller_plan_, u_next);
            project_vector_oblique_rollers(roller_plan_, v_next);
            project_vector_oblique_rollers(roller_plan_, u_alpha);
            project_vector_oblique_rollers(roller_plan_, v_alpha);
            project_vector_oblique_rollers(roller_plan_, a_alpha);
        }
    };

    update_kinematics(a_next);
    {
        mfem::Vector r_probe;
        double e_p = 0.0, mj_p = 1.0, me_p = 0.0;
        std::string probe_err;
        if (!ops_->assemble_green_lagrange_internal_force_and_tangent(
                u_alpha, r_probe, nullptr, e_p, mj_p, me_p, probe_err)) {
            a_next = 0.0;
            update_kinematics(a_next);
        }
    }

    auto eval_dyn_residual = [&](
            const mfem::Vector &a_cand,
            mfem::Vector &out_r_int,
            std::unique_ptr<mfem::SparseMatrix> *out_k_tan,
            mfem::Vector &out_res_rot,
            double &out_free_norm,
            double &out_rel_res,
            mfem::Vector &out_f_next_full,
            std::string &eval_err) -> bool {
        update_kinematics(a_cand);
        double e_tmp = 0.0, mj_tmp = 1.0, me_tmp = 0.0;
        if (!ops_->assemble_green_lagrange_internal_force_and_tangent(
                u_alpha, out_r_int, out_k_tan, e_tmp, mj_tmp, me_tmp, eval_err)) {
            return false;
        }
        if (ops_->k_rot_matrix() != nullptr) {
            mfem::Vector kru(n);
            ops_->k_rot_matrix()->Mult(u_alpha, kru);
            out_r_int += kru;
            if (out_k_tan != nullptr && *out_k_tan) {
                std::unique_ptr<mfem::SparseMatrix> ks(mfem::Add(1.0, **out_k_tan, 1.0, *ops_->k_rot_matrix()));
                ks->Finalize();
                *out_k_tan = std::move(ks);
            }
        }

        out_f_next_full = f_base_next;
        if (ops_->has_any_barnett() && m_next_soa != nullptr) {
            mfem::Vector f_edh;
            if (!ops_->assemble_barnett_edh_rhs(
                    m_next_soa, dm_dt_next_soa, n_parent_nodes, &v_next, f_edh, true, eval_err)) {
                return false;
            }
            out_f_next_full += f_edh;
        }
        if (pml_state_ != nullptr && pml_state_->is_enabled()) {
            pml_state_->add_pml_rhs_correction(u_next, out_f_next_full);
        }

        mfem::Vector f_alpha(n);
        for (int i = 0; i < n; ++i) {
            f_alpha(i) = c_f * out_f_next_full(i) + alpha_f_ * f_prev_(i);
        }
        mfem::Vector ma(n), dv(n);
        m_mat.Mult(a_alpha, ma);
        d_mat.Mult(v_alpha, dv);

        // G_rhs = f_alpha - M a_alpha - D v_alpha - R_int(u_alpha)
        mfem::Vector res_lab(f_alpha);
        res_lab -= ma;
        res_lab -= dv;
        res_lab -= out_r_int;

        if (!roller_plan_.node_rotations.empty()) {
            rotate_vector_lab_to_local(roller_plan_.node_rotations, res_lab, out_res_rot);
        } else {
            out_res_rot = res_lab;
        }
        double free_r2 = 0.0;
        for (int i = 0; i < n; ++i) {
            if (mkl_ess_mask_[static_cast<size_t>(i)] == 0u) {
                free_r2 += out_res_rot(i) * out_res_rot(i);
            }
        }
        out_free_norm = std::sqrt(free_r2);
        const double scale = std::max({f_alpha.Norml2(), ma.Norml2(), out_r_int.Norml2(), 1.0e-30});
        out_rel_res = (scale > 1.0e-30) ? (out_free_norm / scale) : out_free_norm;
        return true;
    };

    bool converged = false;
    uint32_t newton_iters = 0u;
    int total_lin_iters = 0;
    double last_rel_res = 0.0;
    mfem::Vector f_next_final(f_base_next);

    for (uint32_t iter = 0u; iter < max_iters; ++iter) {
        mfem::Vector r_int;
        std::unique_ptr<mfem::SparseMatrix> k_tan;
        mfem::Vector res_rot;
        double free_norm = 0.0;
        double rel_res = 0.0;
        if (!eval_dyn_residual(
                a_next, r_int, &k_tan, res_rot, free_norm, rel_res, f_next_final, error)) {
            return false;
        }
        last_rel_res = rel_res;
        if (rel_res <= rtol || free_norm <= atol) {
            converged = true;
            break;
        }

        // Effective mass-scaled dynamic tangent:
        //   K_eff_T = (1-alpha_m) * M + (1-alpha_f)*gamma*dt * D + (1-alpha_f)*beta*dt^2 * K_T(u_alpha)
        std::unique_ptr<mfem::SparseMatrix> md(mfem::Add(c_m, m_mat, c_d_step, d_mat));
        std::unique_ptr<mfem::SparseMatrix> keff(mfem::Add(1.0, *md, c_k_step, *k_tan));
        keff->Finalize();

        mfem::SparseMatrix keff_rot;
        const mfem::SparseMatrix *keff_solve = keff.get();
        if (!roller_plan_.node_rotations.empty()) {
            apply_nodal_rotations_to_sparse_matrix(*keff, roller_plan_.node_rotations, keff_rot);
            keff_solve = &keff_rot;
        }

        mfem::Vector da_rot(n);
        double lin_rel = 0.0;
        int lin_iters = 0;
        if (!solve_cpu_symmetric_linear_system(
                *keff_solve, res_rot, roller_plan_.rotated_ess_dofs, zero_ess,
                policy_, &ops_->u_fespace(), true,
                da_rot, lin_rel, lin_iters, error)) {
            return false;
        }
        total_lin_iters += lin_iters;
        max_pcg_iters_ = std::max(max_pcg_iters_, static_cast<uint32_t>(lin_iters));

        mfem::Vector da_lab;
        if (!roller_plan_.node_rotations.empty()) {
            rotate_vector_local_to_lab(roller_plan_.node_rotations, da_rot, da_lab);
        } else {
            da_lab = da_rot;
        }

        // Backtracking line search enforcing J > 0 on u_alpha.
        bool accepted = false;
        double step_len = 1.0;
        std::string last_inv_err;
        mfem::Vector a_trial(n);
        for (int ls = 0; ls < 10; ++ls) {
            a_trial = a_next;
            a_trial.Add(step_len, da_lab);
            mfem::Vector r_t, res_t, fn_t;
            double fnrm_t = 0.0, rel_t = 0.0;
            std::string t_err;
            if (!eval_dyn_residual(a_trial, r_t, nullptr, res_t, fnrm_t, rel_t, fn_t, t_err)) {
                last_inv_err = t_err;
                step_len *= 0.5;
                continue;
            }
            if (fnrm_t <= 1.05 * free_norm || rel_t <= rtol || fnrm_t <= atol || ls == 9) {
                a_next = a_trial;
                f_next_final = fn_t;
                last_rel_res = rel_t;
                ++newton_iters;
                accepted = true;
                if (rel_t <= rtol || fnrm_t <= atol) {
                    converged = true;
                }
                break;
            }
            step_len *= 0.5;
        }
        if (!accepted) {
            error = !last_inv_err.empty()
                ? last_inv_err
                : "element_inversion_negative_jacobian: dynamic Newton corrector could not maintain det(F) > 0";
            return false;
        }
        if (converged) {
            break;
        }
    }

    if (!converged) {
        error = "green_lagrange_dynamic_newton_did_not_converge: reached max_iterations=" +
                std::to_string(max_iters) + " with rel_residual=" + std::to_string(last_rel_res);
        return false;
    }

    update_kinematics(a_next);
    u_ = u_next;
    v_ = v_next;
    a_ = a_next;
    enforce_essential_bcs_on_state();

    // Certify J > 0 and exact Total-Lagrangian elastic energy at end-of-step u^{n+1}.
    mfem::Vector r_end;
    double e_el_end = 0.0, min_j_end = 1.0, max_e_end = 0.0;
    if (!ops_->assemble_green_lagrange_internal_force_and_tangent(
            u_, r_end, nullptr, e_el_end, min_j_end, max_e_end, error)) {
        return false;
    }

    if (pml_state_ != nullptr && pml_state_->is_enabled()) {
        pml_state_->advance_memory(u_prev, u_, v_prev, v_, dt_s);
    }
    f_prev_ = f_next_final;
    current_time_s_ = t_next_s;

    out_diag.linear_rel_residual = last_rel_res;
    out_diag.linear_iterations = total_lin_iters;
    out_diag.newton_iterations = newton_iters;
    out_diag.newton_rel_residual = last_rel_res;
    out_diag.e_el_j = e_el_end;
    out_diag.e_kin_el_j = ops_->compute_kinetic_energy(v_, false);
    out_diag.interface_energy_j = ops_->compute_interface_energy(u_);
    out_diag.min_deformation_jacobian = min_j_end;
    out_diag.max_green_lagrange_strain = max_e_end;
    out_diag.resolved_linear_solver = resolved_solver_label_;
    return true;
}

bool GeneralizedAlphaStepper::advance_step_piezo(
    double t_next_s,
    double dt_s,
    const double *m_next_soa,
    uint32_t n_parent_nodes,
    const mfem::Vector *f_ext_next_opt,
    const double *dm_dt_next_soa,
    ElastodynamicsStepDiagnostics &out_diag,
    std::string &error)
{
    if (policy_.resolved_kind == FemMechanicalCpuSolverKind::HyprePcgBoomerAmgElasticity) {
        error = "piezo_requires_symmetric_indefinite_direct_solver";
        return false;
    }
    if (piezo_ops_ == nullptr || !piezo_ops_->active()) {
        error = "GeneralizedAlphaStepper::advance_step_piezo called without active piezo operators";
        return false;
    }

    const int n_u = ops_->n_vdofs();
    const int n_phi = piezo_ops_->num_condensed_dofs();
    const int n_tot = n_u + n_phi;
    const mfem::SparseMatrix &k_phi_u = piezo_ops_->k_phi_u();
    const mfem::SparseMatrix &k_u_phi = piezo_ops_->k_u_phi();
    const mfem::SparseMatrix &k_phi_phi = piezo_ops_->k_phi_phi();
    const mfem::Vector &q_phi_static = piezo_ops_->q_phi_static();
    const std::vector<uint8_t> &phi_ess_mask = piezo_ops_->ess_mask();

    if (phi_.Size() != n_phi) {
        phi_.SetSize(n_phi);
        phi_ = 0.0;
    }

    mfem::Vector phi_dir_next(n_phi);
    if (!piezo_ops_->evaluate_dirichlet_potential(t_next_s, phi_dir_next, error)) {
        return false;
    }
    mfem::Vector kpp_phi_dir(n_phi);
    k_phi_phi.Mult(phi_dir_next, kpp_phi_dir);

    const double c_m = 1.0 - alpha_m_;
    const double c_f = 1.0 - alpha_f_;
    const double c_d_step = c_f * gamma_ * dt_s;
    const double c_k_step = c_f * beta_ * dt_s * dt_s;
    const double beta_dt2 = beta_ * dt_s * dt_s;

    mfem::Vector u_prev(u_);
    mfem::Vector v_prev(v_);

    if (ops_->has_any_rotation() && m_next_soa != nullptr) {
        if (!ops_->assemble_rotational_stiffness(m_next_soa, n_parent_nodes, error)) {
            return false;
        }
    }

    mfem::Vector u_pred(n_u), v_pred(n_u);
    const double half_m_beta = 0.5 - beta_;
    const double one_m_gamma = 1.0 - gamma_;
    for (int i = 0; i < n_u; ++i) {
        u_pred(i) = u_(i) + dt_s * v_(i) + dt_s * dt_s * half_m_beta * a_(i);
        v_pred(i) = v_(i) + dt_s * one_m_gamma * a_(i);
    }
    for (size_t k = 0; k < constraints_.essential_dofs.size(); ++k) {
        const int d = constraints_.essential_dofs[k];
        if (d >= 0 && d < n_u) {
            u_pred(d) = (k < constraints_.essential_values.size())
                ? constraints_.essential_values[k]
                : 0.0;
            v_pred(d) = 0.0;
        }
    }
    if (!roller_plan_.node_roller_normals.empty()) {
        project_vector_oblique_rollers(roller_plan_, u_pred);
        project_vector_oblique_rollers(roller_plan_, v_pred);
    }

    mfem::Vector f_base_next(n_u);
    if (!assemble_base_rhs(
            t_next_s, dt_s, m_next_soa, n_parent_nodes, f_ext_next_opt, f_base_next, error)) {
        return false;
    }

    // Build or reuse symmetric indefinite piezo saddle-point factorization (constant for fixed dt!):
    //   [ K_eff_elim                 , (c_f * s_phi) * K_u_phi_free     ] [ A^{n+1}        ]
    //   [ (c_f * s_phi) * K_phi_u    , -(c_f * s_phi^2 / beta_dt2) Kpp  ] [ Phi_tilde^{n+1}]
    const bool is_mkl = (policy_.resolved_kind == FemMechanicalCpuSolverKind::MklPardisoDirect);
    const bool is_mumps = (policy_.resolved_kind == FemMechanicalCpuSolverKind::MpiMumpsDirect);
    const bool can_cache = !ops_->has_any_rotation();
    const bool dt_matches =
        can_cache && cached_piezo_saddle_ && cached_piezo_dt_ > 0.0 &&
        std::abs(cached_piezo_dt_ - dt_s) <= 1e-14 * dt_s &&
        ((is_mkl && mkl_piezo_valid_ && mkl_piezo_solver_ && mkl_piezo_solver_->is_factorized()) ||
         (is_mumps && mumps_piezo_valid_ && mumps_piezo_solver_ && mumps_piezo_solver_->is_factorized()));

    std::unique_ptr<mfem::SparseMatrix> saddle_tmp;
    const mfem::SparseMatrix *saddle_ptr = nullptr;
    double active_s_phi = 1.0;
    double active_diag_scale = 1.0;

    if (dt_matches) {
        saddle_ptr = cached_piezo_saddle_.get();
        active_s_phi = cached_piezo_s_phi_;
        active_diag_scale = cached_piezo_diag_scale_;
    } else {
        std::unique_ptr<mfem::SparseMatrix> md(
            mfem::Add(c_m, ops_->mass_matrix(), c_d_step, ops_->damping_matrix()));
        std::unique_ptr<mfem::SparseMatrix> keff(
            mfem::Add(1.0, *md, c_k_step, ops_->stiffness_matrix()));
        if (ops_->k_rot_matrix() != nullptr) {
            std::unique_ptr<mfem::SparseMatrix> keff2(
                mfem::Add(1.0, *keff, c_k_step, *ops_->k_rot_matrix()));
            keff = std::move(keff2);
        }
        keff->Finalize();

        std::unique_ptr<mfem::SparseMatrix> kpu_rot;
        const mfem::SparseMatrix *kpu_solve_ptr = &k_phi_u;
        if (!roller_plan_.node_rotations.empty()) {
            auto keff_rot = std::make_unique<mfem::SparseMatrix>();
            apply_nodal_rotations_to_sparse_matrix(*keff, roller_plan_.node_rotations, *keff_rot);
            keff = std::move(keff_rot);
            kpu_rot = std::make_unique<mfem::SparseMatrix>();
            apply_nodal_rotations_to_b_matrix(k_phi_u, roller_plan_.node_rotations, *kpu_rot);
            kpu_solve_ptr = kpu_rot.get();
        }

        double max_keff = 0.0;
        for (int i = 0; i < n_u; ++i) {
            max_keff = std::max(max_keff, std::abs(static_cast<const mfem::SparseMatrix &>(*keff)(i, i)));
        }
        double max_kpp = 0.0;
        for (int a = 0; a < n_phi; ++a) {
            max_kpp = std::max(max_kpp, std::abs(k_phi_phi(a, a)));
        }
        active_diag_scale = (max_keff > 0.0) ? max_keff : 1.0;
        if (max_keff > 0.0 && max_kpp > 0.0 && c_f > 0.0) {
            active_s_phi = std::sqrt((beta_dt2 / c_f) * (max_keff / max_kpp));
        } else {
            active_s_phi = 1.0;
        }

        auto saddle = std::make_unique<mfem::SparseMatrix>(n_tot, n_tot);
        {
            const int *Ik = keff->GetI();
            const int *Jk = keff->GetJ();
            const double *Dk = keff->GetData();
            for (int i = 0; i < n_u; ++i) {
                if (mkl_ess_mask_[static_cast<size_t>(i)] != 0u) {
                    saddle->Add(i, i, active_diag_scale);
                    continue;
                }
                for (int k = Ik[i]; k < Ik[i + 1]; ++k) {
                    const int j = Jk[k];
                    if (j < 0 || j >= n_u || mkl_ess_mask_[static_cast<size_t>(j)] != 0u) continue;
                    if (Dk[k] != 0.0) saddle->Add(i, j, Dk[k]);
                }
            }
            const double c_scale = c_f * active_s_phi;
            const int *Ib = kpu_solve_ptr->GetI();
            const int *Jb = kpu_solve_ptr->GetJ();
            const double *Db = kpu_solve_ptr->GetData();
            for (int a = 0; a < n_phi; ++a) {
                if (phi_ess_mask[static_cast<size_t>(a)] != 0u) continue;
                for (int k = Ib[a]; k < Ib[a + 1]; ++k) {
                    const int j = Jb[k];
                    if (j < 0 || j >= n_u || mkl_ess_mask_[static_cast<size_t>(j)] != 0u) continue;
                    const double v = c_scale * Db[k];
                    if (v != 0.0) {
                        saddle->Add(n_u + a, j, v);
                        saddle->Add(j, n_u + a, v);
                    }
                }
            }
            const double p_scale = -(c_f * active_s_phi * active_s_phi) / beta_dt2;
            const int *Ip = k_phi_phi.GetI();
            const int *Jp = k_phi_phi.GetJ();
            const double *Dp = k_phi_phi.GetData();
            for (int a = 0; a < n_phi; ++a) {
                if (phi_ess_mask[static_cast<size_t>(a)] != 0u) {
                    saddle->Add(n_u + a, n_u + a, -active_diag_scale);
                    continue;
                }
                for (int k = Ip[a]; k < Ip[a + 1]; ++k) {
                    const int b = Jp[k];
                    if (b < 0 || b >= n_phi || phi_ess_mask[static_cast<size_t>(b)] != 0u) continue;
                    const double v = p_scale * Dp[k];
                    if (v != 0.0) saddle->Add(n_u + a, n_u + b, v);
                }
            }
        }
        saddle->Finalize();

        dt_refactor_count_ += 1u;
        if (is_mkl) {
            if (!mkl_piezo_solver_) {
                mkl_piezo_solver_ = std::make_unique<CpuMklPardisoSolver>();
            }
            if (!mkl_piezo_solver_->factorize_sparse_matrix(
                    *saddle, /*mtype=*/-2, policy_.mkl_ooc_mode, nullptr, 1.0,
                    error, policy_.mkl_ram_budget_mb)) {
                mkl_piezo_valid_ = false;
                return false;
            }
            mkl_piezo_valid_ = true;
            resolved_solver_label_ = mkl_piezo_solver_->resolved_linear_solver_label();
        } else if (is_mumps) {
#if defined(MFEM_USE_MPI) && defined(FULLMAG_FEM_HAS_MUMPS) && FULLMAG_FEM_HAS_MUMPS
            if (!mumps_piezo_solver_) {
                mumps_piezo_solver_ = std::make_unique<MpiMumpsElasticSolver>();
            }
            MPI_Comm comm = select_dynamic_mumps_comm(n_tot);
            MumpsElasticConfig mcfg{};
            mcfg.symmetry = MumpsSymmetryKind::SymmetricIndefinite;
            mcfg.use_blr = policy_.mumps_use_blr;
            mcfg.blr_tol = policy_.mumps_blr_tol;
            mcfg.workspace_relaxation_pct = 40;
            mcfg.max_refinement_steps = 2;
            mcfg.rel_tol = std::max(policy_.rtol * 10.0, 1e-10);
            if (!mumps_piezo_solver_->factorize_sparse_matrix(comm, *saddle, mcfg, error)) {
                mumps_piezo_valid_ = false;
                return false;
            }
            mumps_piezo_valid_ = true;
            resolved_solver_label_ = mumps_piezo_solver_->resolved_linear_solver_label();
#else
            error = "MpiMumpsDirect requested without MUMPS/MPI support";
            return false;
#endif
        } else {
            resolved_solver_label_ = policy_.label;
        }

        if (can_cache) {
            cached_piezo_saddle_ = std::move(saddle);
            cached_piezo_kpu_rot_ = std::move(kpu_rot);
            cached_piezo_dt_ = dt_s;
            cached_piezo_s_phi_ = active_s_phi;
            cached_piezo_diag_scale_ = active_diag_scale;
            saddle_ptr = cached_piezo_saddle_.get();
        } else {
            saddle_tmp = std::move(saddle);
            saddle_ptr = saddle_tmp.get();
        }
    }

    // Momentum static RHS:
    //   r_static = alpha_f * f^n - alpha_m * M A^n - D v_alpha - (K + K_rot) u_alpha
    //              - alpha_f * K_u_phi Phi^n - c_f * K_u_phi Phi_D^{n+1}
    mfem::Vector r_static(n_u), tmp(n_u), u_alpha(n_u), v_alpha(n_u);
    for (int i = 0; i < n_u; ++i) {
        r_static(i) = alpha_f_ * f_prev_(i);
        u_alpha(i) = c_f * u_pred(i) + alpha_f_ * u_(i);
        v_alpha(i) = c_f * v_pred(i) + alpha_f_ * v_(i);
    }
    ops_->mass_matrix().Mult(a_, tmp);
    r_static.Add(-alpha_m_, tmp);
    ops_->damping_matrix().Mult(v_alpha, tmp);
    r_static -= tmp;
    ops_->stiffness_matrix().Mult(u_alpha, tmp);
    r_static -= tmp;
    if (ops_->k_rot_matrix() != nullptr) {
        ops_->k_rot_matrix()->Mult(u_alpha, tmp);
        r_static -= tmp;
    }
    k_u_phi.Mult(phi_, tmp);
    r_static.Add(-alpha_f_, tmp);
    k_u_phi.Mult(phi_dir_next, tmp);
    r_static.Add(-c_f, tmp);

    mfem::Vector kpu_upred(n_phi);
    k_phi_u.Mult(u_pred, kpu_upred);
    const double rphi_scale = (c_f * active_s_phi) / beta_dt2;

    const bool pml_active = (pml_state_ != nullptr && pml_state_->is_enabled());
    const bool barnett_active = (ops_->has_any_barnett() && m_next_soa != nullptr);
    const AdeCfsPmlState::Backup pml_before = pml_active ? pml_state_->save_state() : AdeCfsPmlState::Backup{};
    const int n_passes = pml_active ? 3 : (barnett_active ? 2 : 1);

    mfem::Vector u_trial(u_pred), v_trial(v_pred), a_next(n_u), phi_next(n_phi), f_next(n_u);
    mfem::Vector rhs_tot(n_tot), sol_tot(n_tot);
    int max_pass_iters = 0;
    double last_rel_res = 0.0;

    for (int pass = 0; pass < n_passes; ++pass) {
        f_next = f_base_next;
        if (pml_active) {
            pml_state_->restore_state(pml_before);
            pml_state_->advance_memory(u_prev, u_trial, v_prev, v_trial, dt_s);
            pml_state_->add_pml_rhs_correction(u_trial, f_next);
        }
        if (barnett_active) {
            mfem::Vector f_edh;
            if (!ops_->assemble_barnett_edh_rhs(
                    m_next_soa, dm_dt_next_soa, n_parent_nodes, &v_trial, f_edh, true, error)) {
                if (pml_active) pml_state_->restore_state(pml_before);
                return false;
            }
            f_next += f_edh;
        }

        mfem::Vector r_eff(r_static);
        r_eff.Add(c_f, f_next);
        mfem::Vector r_u_rot;
        if (roller_plan_.node_rotations.empty()) {
            r_u_rot = r_eff;
        } else {
            rotate_vector_lab_to_local(roller_plan_.node_rotations, r_eff, r_u_rot);
        }
        for (int i = 0; i < n_u; ++i) {
            rhs_tot(i) = (mkl_ess_mask_[static_cast<size_t>(i)] != 0u) ? 0.0 : r_u_rot(i);
        }
        for (int a = 0; a < n_phi; ++a) {
            if (phi_ess_mask[static_cast<size_t>(a)] != 0u) {
                rhs_tot(n_u + a) = -active_diag_scale * (phi_dir_next(a) / active_s_phi);
            } else {
                rhs_tot(n_u + a) = rphi_scale * (q_phi_static(a) - kpu_upred(a) + kpp_phi_dir(a));
            }
        }

        sol_tot = 0.0;
        int pass_iters = 0;
        const double b_nrm = rhs_tot.Norml2();
        if (b_nrm > 0.0) {
            if (is_mkl) {
                if (!mkl_piezo_solver_->solve_csr(rhs_tot.GetData(), sol_tot.GetData(), error)) {
                    if (pml_active) pml_state_->restore_state(pml_before);
                    return false;
                }
                pass_iters = 1;
                mfem::Vector r_vec(n_tot), dx_vec(n_tot);
                for (int ref = 0; ref < 2; ++ref) {
                    saddle_ptr->Mult(sol_tot, r_vec);
                    r_vec.Neg();
                    r_vec += rhs_tot;
                    last_rel_res = r_vec.Norml2() / b_nrm;
                    if (last_rel_res <= 1e-13) break;
                    if (!mkl_piezo_solver_->solve_csr(r_vec.GetData(), dx_vec.GetData(), error)) {
                        if (pml_active) pml_state_->restore_state(pml_before);
                        return false;
                    }
                    sol_tot += dx_vec;
                    pass_iters += 1;
                }
                saddle_ptr->Mult(sol_tot, r_vec);
                r_vec.Neg();
                r_vec += rhs_tot;
                last_rel_res = r_vec.Norml2() / b_nrm;
            } else if (is_mumps) {
#if defined(MFEM_USE_MPI) && defined(FULLMAG_FEM_HAS_MUMPS) && FULLMAG_FEM_HAS_MUMPS
                MumpsSolveDiagnostics mdiag{};
                if (!mumps_piezo_solver_->solve_replicated_vector(
                        *saddle_ptr, rhs_tot, sol_tot, mdiag, error)) {
                    if (pml_active) pml_state_->restore_state(pml_before);
                    return false;
                }
                last_rel_res = mdiag.rel_residual;
                pass_iters = std::max(1, mdiag.refinement_steps + 1);
#else
                error = "MpiMumpsDirect requested without MUMPS/MPI support";
                return false;
#endif
            } else {
                if (n_tot > 3200) {
                    error = "piezo_requires_symmetric_indefinite_direct_solver";
                    return false;
                }
                std::vector<double> dense_a(static_cast<size_t>(n_tot) * static_cast<size_t>(n_tot), 0.0);
                const int *Is = saddle_ptr->GetI();
                const int *Js = saddle_ptr->GetJ();
                const double *Ds = saddle_ptr->GetData();
                for (int i = 0; i < n_tot; ++i) {
                    for (int k = Is[i]; k < Is[i + 1]; ++k) {
                        dense_a[static_cast<size_t>(i) * n_tot + Js[k]] += Ds[k];
                    }
                }
                std::vector<double> b_vec(rhs_tot.GetData(), rhs_tot.GetData() + n_tot);
                std::vector<double> x_vec;
                if (!solve_dense_symmetric_system(n_tot, std::move(dense_a), b_vec, false, x_vec, error)) {
                    if (pml_active) pml_state_->restore_state(pml_before);
                    return false;
                }
                for (int i = 0; i < n_tot; ++i) {
                    sol_tot(i) = x_vec[static_cast<size_t>(i)];
                }
                mfem::Vector r_vec(n_tot);
                saddle_ptr->Mult(sol_tot, r_vec);
                r_vec -= rhs_tot;
                last_rel_res = r_vec.Norml2() / b_nrm;
                pass_iters = 1;
            }
            const double cert_tol = std::max(policy_.rtol * 100.0, 1e-8);
            if (!std::isfinite(last_rel_res) || last_rel_res > cert_tol) {
                if (pml_active) pml_state_->restore_state(pml_before);
                error = "Generalized-alpha piezoelectric saddle-point solve failed certification: rel_res=" +
                        std::to_string(last_rel_res);
                return false;
            }
        }
        max_pass_iters = std::max(max_pass_iters, pass_iters);

        mfem::Vector a_rot(n_u);
        for (int i = 0; i < n_u; ++i) {
            a_rot(i) = (mkl_ess_mask_[static_cast<size_t>(i)] != 0u) ? 0.0 : sol_tot(i);
        }
        if (roller_plan_.node_rotations.empty()) {
            a_next = a_rot;
        } else {
            rotate_vector_local_to_lab(roller_plan_.node_rotations, a_rot, a_next);
        }
        for (int a = 0; a < n_phi; ++a) {
            phi_next(a) = (phi_ess_mask[static_cast<size_t>(a)] != 0u)
                ? phi_dir_next(a)
                : (active_s_phi * sol_tot(n_u + a));
        }
        for (int i = 0; i < n_u; ++i) {
            u_trial(i) = u_pred(i) + beta_dt2 * a_next(i);
            v_trial(i) = v_pred(i) + gamma_ * dt_s * a_next(i);
        }
        for (size_t k = 0; k < constraints_.essential_dofs.size(); ++k) {
            const int d = constraints_.essential_dofs[k];
            if (d >= 0 && d < n_u) {
                u_trial(d) = (k < constraints_.essential_values.size())
                    ? constraints_.essential_values[k]
                    : 0.0;
                v_trial(d) = 0.0;
            }
        }
        if (!roller_plan_.node_roller_normals.empty()) {
            project_vector_oblique_rollers(roller_plan_, u_trial);
            project_vector_oblique_rollers(roller_plan_, v_trial);
        }
    }

    a_ = a_next;
    u_ = u_trial;
    v_ = v_trial;
    phi_ = phi_next;
    enforce_essential_bcs_on_state();
    f_prev_ = f_next;

    if (pml_active) {
        pml_state_->restore_state(pml_before);
        pml_state_->advance_memory(u_prev, u_, v_prev, v_, dt_s);
    }

    const double e_el = ops_->compute_elastic_energy(u_);
    const PiezoTelemetrySnapshot pt = piezo_ops_->evaluate_telemetry(u_, phi_, e_el);
    last_gauss_residual_norm_ = pt.gauss_residual_norm;

    current_time_s_ = t_next_s;
    out_diag.linear_rel_residual = last_rel_res;
    out_diag.gauss_residual_norm = pt.gauss_residual_norm;
    out_diag.linear_iterations = max_pass_iters;
    out_diag.e_el_j = e_el;
    out_diag.e_kin_el_j = ops_->compute_kinetic_energy(v_, false);
    out_diag.e_elec_j = pt.e_elec_j;
    out_diag.h_piezo_j = pt.h_piezo_j;
    out_diag.max_abs_phi_e_v = pt.max_abs_phi_e_v;
    out_diag.resolved_linear_solver = resolved_solver_label_;
    return true;
}

void GeneralizedAlphaStepper::predict_displacement_at_stage(
    double stage_fraction_c,
    double dt_s,
    mfem::Vector &out_u_stage) const
{
    const int n = u_.Size();
    out_u_stage.SetSize(n);
    const double h = stage_fraction_c * dt_s;
    const double phi = stiffness_filter(dt_s);
    const double c_acc = 0.5 * phi * h * h;
    for (int i = 0; i < n; ++i) {
        out_u_stage(i) = u_(i) + h * v_(i) + c_acc * a_(i);
    }
    for (size_t k = 0; k < constraints_.essential_dofs.size(); ++k) {
        const int d = constraints_.essential_dofs[k];
        if (d >= 0 && d < n) {
            out_u_stage(d) = (k < constraints_.essential_values.size())
                ? constraints_.essential_values[k]
                : 0.0;
        }
    }
}

void GeneralizedAlphaStepper::predict_velocity_at_stage(
    double stage_fraction_c,
    double dt_s,
    mfem::Vector &out_v_stage) const
{
    const int n = v_.Size();
    out_v_stage.SetSize(n);
    const double h = stage_fraction_c * dt_s;
    const double phi = stiffness_filter(dt_s);
    const double c_acc = phi * h;
    for (int i = 0; i < n; ++i) {
        out_v_stage(i) = v_(i) + c_acc * a_(i);
    }
    for (size_t k = 0; k < constraints_.essential_dofs.size(); ++k) {
        const int d = constraints_.essential_dofs[k];
        if (d >= 0 && d < n) {
            out_v_stage(d) = 0.0;
        }
    }
    if (!roller_plan_.node_roller_normals.empty()) {
        project_vector_oblique_rollers(roller_plan_, out_v_stage);
    }
}

void GeneralizedAlphaStepper::hermite_interpolate_displacement(
    const mfem::Vector &u0,
    const mfem::Vector &v0,
    const mfem::Vector &u1,
    const mfem::Vector &v1,
    double s,
    double dt_s,
    mfem::Vector &out_u_stage)
{
    const int n = u0.Size();
    out_u_stage.SetSize(n);
    const double s2 = s * s;
    const double s3 = s2 * s;
    const double h00 = 2.0 * s3 - 3.0 * s2 + 1.0;
    const double h10 = (s3 - 2.0 * s2 + s) * dt_s;
    const double h01 = -2.0 * s3 + 3.0 * s2;
    const double h11 = (s3 - s2) * dt_s;
    for (int i = 0; i < n; ++i) {
        out_u_stage(i) = h00 * u0(i) + h10 * v0(i) + h01 * u1(i) + h11 * v1(i);
    }
}

void GeneralizedAlphaStepper::hermite_interpolate_velocity(
    const mfem::Vector &u0,
    const mfem::Vector &v0,
    const mfem::Vector &u1,
    const mfem::Vector &v1,
    double s,
    double dt_s,
    mfem::Vector &out_v_stage)
{
    const int n = u0.Size();
    out_v_stage.SetSize(n);
    const double s2 = s * s;
    const double inv_dt = (dt_s > 0.0) ? (1.0 / dt_s) : 0.0;
    const double dh00 = (6.0 * s2 - 6.0 * s) * inv_dt;
    const double dh10 = 3.0 * s2 - 4.0 * s + 1.0;
    const double dh01 = (-6.0 * s2 + 6.0 * s) * inv_dt;
    const double dh11 = 3.0 * s2 - 2.0 * s;
    for (int i = 0; i < n; ++i) {
        out_v_stage(i) = dh00 * u0(i) + dh10 * v0(i) + dh01 * u1(i) + dh11 * v1(i);
    }
}

ElastodynamicsStateBackup GeneralizedAlphaStepper::save_state() const {
    ElastodynamicsStateBackup b{};
    b.u = u_;
    b.v = v_;
    b.a = a_;
    b.p = p_;
    b.phi = phi_;
    b.f_prev = f_prev_;
    b.initialized_accel = initialized_accel_;
    b.current_time_s = current_time_s_;
    if (pml_state_ != nullptr) {
        b.pml_backup = pml_state_->save_state();
    }
    if (fdt_noise_ != nullptr) {
        b.fdt_rng_state = fdt_noise_->rng_state();
    }
    return b;
}

void GeneralizedAlphaStepper::restore_state(const ElastodynamicsStateBackup &backup) {
    u_ = backup.u;
    v_ = backup.v;
    a_ = backup.a;
    p_ = backup.p;
    phi_ = backup.phi;
    f_prev_ = backup.f_prev;
    initialized_accel_ = backup.initialized_accel;
    current_time_s_ = backup.current_time_s;
    if (pml_state_ != nullptr) {
        pml_state_->restore_state(backup.pml_backup);
    }
    if (fdt_noise_ != nullptr) {
        fdt_noise_->set_rng_state(backup.fdt_rng_state);
    }
}

} // namespace fullmag::fem

#endif // FULLMAG_HAS_MFEM_STACK
