#pragma once

/*
 * FEM CPU elastodynamics time integrators:
 *   - Explicit Central Difference with centered-velocity damping -D_L V^{n+1/2}
 *     (O(dt^2) accuracy vs exp(-d t / m), spectral CFL power-iteration guard),
 *   - Implicit Generalized-alpha in mass-scaled [kg] Chung-Hulbert form
 *     (1 - alpha_m = (2 - rho_inf) / (1 + rho_inf), lossless energy drift <= 1e-13
 *      at rho_inf = 1.0, D = 0),
 *   - Stiffness filter phi_stiff(dt / dt_CFL) for RK predictor sub-stages and
 *     cubic Hermite U(s) interpolation for 1-iteration Defect-Correction coupled RK4/RK45,
 *   - Full transaction snapshot/rollback for adaptive RK step rejection.
 */

#include "core/fem_mechanical_mesh.hpp"
#include "core/fem_mechanical_solver_policy.hpp"
#include "cpu/mfem/mechanics/absorbers_drives_fdt.hpp"
#include "cpu/mfem/mechanics/elastic_operators.hpp"
#include "cpu/mfem/mechanics/mkl_pardiso_solver.hpp"
#include "cpu/mfem/mechanics/mumps_elastic_solver.hpp"
#include "cpu/mfem/mechanics/piezo_operators.hpp"
#include "cpu/mfem/mechanics/quasistatic_mechanics.hpp"
#include "fullmag_fem.h"

#include <cstdint>
#include <memory>
#include <string>
#include <vector>

#if FULLMAG_HAS_MFEM_STACK
#include <mfem.hpp>
#endif

namespace fullmag::fem {

#if FULLMAG_HAS_MFEM_STACK

struct ElastodynamicsStepDiagnostics {
    double dt_s = 0.0;
    double dt_cfl_s = 0.0;
    double linear_rel_residual = 0.0;
    double pressure_residual_rel = 0.0;
    double gauss_residual_norm = 0.0;
    int linear_iterations = 0;
    double e_el_j = 0.0;
    double e_kin_el_j = 0.0;
    double e_elec_j = 0.0;
    double h_piezo_j = 0.0;
    double max_abs_phi_e_v = 0.0;
    std::string resolved_linear_solver;
    // v2.2 finite-strain & Schoenberg telemetry:
    uint32_t newton_iterations = 0u;
    double newton_rel_residual = 0.0;
    double interface_energy_j = 0.0;
    double min_deformation_jacobian = 1.0;
    double max_green_lagrange_strain = 0.0;
};

struct ElastodynamicsStateBackup {
    mfem::Vector u;
    mfem::Vector v;
    mfem::Vector a;
    mfem::Vector p;
    mfem::Vector phi;
    mfem::Vector f_prev;
    bool initialized_accel = false;
    double current_time_s = 0.0;
    AdeCfsPmlState::Backup pml_backup;
    uint64_t fdt_rng_state = 0u;
};

class GeneralizedAlphaStepper {
public:
    bool initialize(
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
        const FemPiezoOperators *piezo_ops = nullptr);

    /// Compute exact initial acceleration A^0 from M A^0 = f^0 - K U^0 - D V^0 (and C_pp P^0 = B U^0 for Taylor-Hood).
    bool initialize_acceleration(
        double t0_s,
        const double *m_parent_soa,
        uint32_t n_parent_nodes,
        const mfem::Vector *f_ext_opt,
        std::string &error,
        const double *dm_dt_parent_soa = nullptr);

    /// Advance mechanical state (U^n, V^n, A^n) -> (U^{n+1}, V^{n+1}, A^{n+1}) over [t_n, t_n + dt]
    /// given end-of-step magnetization m_next_soa (or nullptr for pure elastic test).
    bool advance_step(
        double t_next_s,
        double dt_s,
        const double *m_next_soa,
        uint32_t n_parent_nodes,
        const mfem::Vector *f_ext_next_opt,
        ElastodynamicsStepDiagnostics &out_diag,
        std::string &error,
        const double *dm_dt_next_soa = nullptr);

    /// Stiffness-filtered Taylor predictor U_pred(t_n + c * dt) for magnetic RK sub-stage evaluation.
    void predict_displacement_at_stage(
        double stage_fraction_c,
        double dt_s,
        mfem::Vector &out_u_stage) const;

    /// Stiffness-filtered velocity predictor V_pred(t_n + c * dt) for Barnett gyromagnetic RK stages.
    void predict_velocity_at_stage(
        double stage_fraction_c,
        double dt_s,
        mfem::Vector &out_v_stage) const;

    /// Cubic Hermite interpolation U(s) on [t_n, t_n + dt] between (u0, v0) and (u1, v1)
    /// for 1-iteration Defect-Correction coupled RK4 / RK45.
    static void hermite_interpolate_displacement(
        const mfem::Vector &u0,
        const mfem::Vector &v0,
        const mfem::Vector &u1,
        const mfem::Vector &v1,
        double stage_fraction_s,
        double dt_s,
        mfem::Vector &out_u_stage);

    /// Cubic Hermite velocity derivative V(s) = (1/dt) dU_H/ds on [t_n, t_n + dt] for Barnett DC.
    static void hermite_interpolate_velocity(
        const mfem::Vector &u0,
        const mfem::Vector &v0,
        const mfem::Vector &u1,
        const mfem::Vector &v1,
        double stage_fraction_s,
        double dt_s,
        mfem::Vector &out_v_stage);

    /// Stiffness filter phi_stiff(dt / dt_CFL) = 1 / (1 + (dt / dt_CFL)^2).
    double stiffness_filter(double dt_s) const noexcept;


    /// Characteristic step for the implicit scheme's kinematic predictor.
    double estimate_spectral_cfl_dt() const;

    /// Save / restore full mechanical state for adaptive RK transaction rollback or Defect-Correction.
    ElastodynamicsStateBackup save_state() const;
    void restore_state(const ElastodynamicsStateBackup &backup);

    void set_initial_state(const mfem::Vector &u0, const mfem::Vector &v0);

    const mfem::Vector &u() const { return u_; }
    const mfem::Vector &v() const { return v_; }
    const mfem::Vector &a() const { return a_; }
    const mfem::Vector &p() const { return p_; }
    const mfem::Vector &phi() const { return phi_; }
    const mfem::Vector &f_prev() const { return f_prev_; }
    mfem::Vector &u_mut() { return u_; }
    mfem::Vector &v_mut() { return v_; }
    double max_pressure_residual_rel() const noexcept { return max_pressure_residual_rel_; }
    double last_gauss_residual_norm() const noexcept { return last_gauss_residual_norm_; }
    uint32_t time_scheme() const noexcept { return time_scheme_; }
    double dt_cfl_s() const noexcept { return dt_cfl_s_; }
    double rho_inf() const noexcept { return rho_inf_; }
    uint32_t dt_refactor_count() const noexcept { return dt_refactor_count_; }
    uint32_t max_pcg_iters() const noexcept { return max_pcg_iters_; }
    const std::string &resolved_linear_solver() const noexcept { return resolved_solver_label_; }
    bool is_explicit() const noexcept {
        return time_scheme_ == kFemMechSchemeCentralDifference;
    }
    void set_nonlinear_config(const NonlinearMechanicsConfig &cfg) noexcept { nonlinear_cfg_ = cfg; }
    const NonlinearMechanicsConfig &nonlinear_config() const noexcept { return nonlinear_cfg_; }

private:
    bool assemble_base_rhs(
        double t_s,
        double dt_for_fdt_s,
        const double *m_parent_soa,
        uint32_t n_parent_nodes,
        const mfem::Vector *f_ext_opt,
        mfem::Vector &out_f,
        std::string &error) const;

    bool assemble_total_rhs(
        double t_s,
        double dt_for_fdt_s,
        const double *m_parent_soa,
        uint32_t n_parent_nodes,
        const mfem::Vector *f_ext_opt,
        const mfem::Vector &u_for_pml,
        mfem::Vector &out_f,
        std::string &error) const;

    void enforce_essential_bcs_on_state();

    const MechanicalSubMeshSpace *mesh_space_ = nullptr;
    FemElasticOperators *ops_ = nullptr;
    const FemPiezoOperators *piezo_ops_ = nullptr;
    MechanicalConstraintSet constraints_{};
    NodalRotationConstraintPlan roller_plan_{};
    FemMechanicalSolverPolicy policy_{};
    const AcousticDriveAssembler *drives_ = nullptr;
    AdeCfsPmlState *pml_state_ = nullptr;
    QuadratureFdtLangevin *fdt_noise_ = nullptr;

    uint32_t time_scheme_ = kFemMechSchemeGeneralizedAlpha;
    double rho_inf_ = 1.0;
    double alpha_m_ = 0.5;
    double alpha_f_ = 0.5;
    double gamma_ = 0.5;
    double beta_ = 0.25;
    double dt_cfl_s_ = 0.0;
    bool has_damping_remainder_ = false;

    bool advance_step_green_lagrange(
        double t_next_s,
        double dt_s,
        const double *m_next_soa,
        uint32_t n_parent_nodes,
        const mfem::Vector *f_ext_next_opt,
        const double *dm_dt_next_soa,
        ElastodynamicsStepDiagnostics &out_diag,
        std::string &error);

    bool advance_step_taylor_hood(
        double t_next_s,
        double dt_s,
        const double *m_next_soa,
        uint32_t n_parent_nodes,
        const mfem::Vector *f_ext_next_opt,
        const double *dm_dt_next_soa,
        ElastodynamicsStepDiagnostics &out_diag,
        std::string &error);

    bool advance_step_piezo(
        double t_next_s,
        double dt_s,
        const double *m_next_soa,
        uint32_t n_parent_nodes,
        const mfem::Vector *f_ext_next_opt,
        const double *dm_dt_next_soa,
        ElastodynamicsStepDiagnostics &out_diag,
        std::string &error);

    mfem::Vector u_;
    mfem::Vector v_;
    mfem::Vector a_;
    mfem::Vector p_; // Taylor-Hood continuous P1 pressure DOFs (empty when !use_taylor_hood)
    mfem::Vector phi_; // Condensed piezoelectric electric potential DOFs (empty when !piezo_ops_)
    mfem::Vector f_prev_;
    bool initialized_accel_ = false;
    double current_time_s_ = 0.0;
    double max_pressure_residual_rel_ = 0.0;
    double last_gauss_residual_norm_ = 0.0;
    double rho_ref_kg_m3_ = 0.0;

    // Cached K_eff (already rotated into roller_plan_ frame when oblique rollers exist).
    double cached_keff_dt_ = -1.0;
    double cached_th_dt_ = -1.0;
    double cached_th_alpha_p_ = 1.0;
    double cached_piezo_dt_ = -1.0;
    double cached_piezo_s_phi_ = 1.0;
    double cached_piezo_diag_scale_ = 1.0;
    uint32_t dt_refactor_count_ = 0u;
    uint32_t max_pcg_iters_ = 0u;
    std::unique_ptr<mfem::SparseMatrix> cached_keff_;
    std::unique_ptr<mfem::SparseMatrix> cached_keff_elim_;
    std::unique_ptr<mfem::SparseMatrix> cached_th_saddle_;
    std::unique_ptr<mfem::SparseMatrix> cached_piezo_saddle_;
    std::unique_ptr<mfem::SparseMatrix> cached_piezo_kpu_rot_;

    // Persistent HPC direct/Frozen-Factor PCG solvers for Generalized-alpha.
    std::unique_ptr<CpuMklPardisoSolver> mkl_dyn_solver_;
    bool mkl_dyn_initialized_ = false;
    std::unique_ptr<CpuMklPardisoSolver> mkl_th_solver_;
    bool mkl_th_valid_ = false;
    std::unique_ptr<CpuMklPardisoSolver> mkl_piezo_solver_;
    bool mkl_piezo_valid_ = false;
    std::vector<uint8_t> mkl_ess_mask_;
    std::vector<int64_t> mkl_union_ia_;
    std::vector<int64_t> mkl_union_ja_;
    std::unique_ptr<MpiMumpsElasticSolver> mumps_dyn_solver_;
    bool mumps_dyn_valid_ = false;
    std::unique_ptr<MpiMumpsElasticSolver> mumps_th_solver_;
    bool mumps_th_valid_ = false;
    std::unique_ptr<MpiMumpsElasticSolver> mumps_piezo_solver_;
    bool mumps_piezo_valid_ = false;
    std::string resolved_solver_label_;
    NonlinearMechanicsConfig nonlinear_cfg_{};
};

#endif // FULLMAG_HAS_MFEM_STACK

} // namespace fullmag::fem
