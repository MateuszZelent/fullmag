#pragma once

/*
 * FEM CPU bidirectional mechanics runtime controller (Context integration)
 * and production-operator verification probe entrypoint.
 */

#include "fullmag_fem.h"

#include <cstdint>
#include <string>
#include <vector>

#if FULLMAG_HAS_MFEM_STACK
#include "core/fem_elastic_material_bond.hpp"
#include "core/fem_mechanical_mesh.hpp"
#include "core/fem_mechanical_solver_policy.hpp"
#include "cpu/mfem/mechanics/absorbers_drives_fdt.hpp"
#include "cpu/mfem/mechanics/elastic_operators.hpp"
#include "cpu/mfem/mechanics/generalized_alpha_stepper.hpp"
#include "cpu/mfem/mechanics/piezo_operators.hpp"
#include "cpu/mfem/mechanics/quasistatic_mechanics.hpp"
#include <mfem.hpp>
#endif

namespace fullmag::fem {

struct Context;

struct FemCpuMechanicsRuntime {
    uint32_t mode = 0u; // 0=Disabled, 1=PrescribedStrain, 2=Quasistatic, 3=Elastodynamic
    uint32_t time_scheme = 0u; // 0=Quasistatic, 1=GeneralizedAlpha, 2=CentralDifference
    bool active = false;
    bool strong_coupling_corrector = true;

#if FULLMAG_HAS_MFEM_STACK
    MechanicalSubMeshSpace mesh_space;
    std::vector<ElasticRegionMaterial> materials;
    MechanicalConstraintSet constraints;
    FemMechanicalSolverPolicy solver_policy;
    FemElasticOperators operators;
    FemPiezoOperators piezo_ops;
    AcousticDriveAssembler drives;
    AdeCfsPmlState pml_state;
    QuadratureFdtLangevin fdt_noise;
    QuasistaticMechanicsSolver quasistatic_solver;
    GeneralizedAlphaStepper dynamic_stepper;

    mfem::Vector u_curr;
    mfem::Vector v_curr;
    mfem::Vector p_curr;
    mfem::Vector phi_curr;
    mfem::Vector f_curr;

    // Stage displacement & velocity overrides during coupled RK sub-stage evaluation.
    bool has_stage_u_override = false;
    mfem::Vector u_stage_override;
    bool has_stage_v_override = false;
    mfem::Vector v_stage_override;

    // Previous accepted quasistatic state for primal-dual Delta E_mech* in PGBB / NCG.
    bool has_prev_qs_state = false;
    mfem::Vector u_prev_qs;
    mfem::Vector f_prev_qs;
#endif

    // v2.1 runtime telemetry & Barnett/EdH state
    std::vector<double> dm_dt_curr_soa;
    bool barnett_initial_accel_synced = false;
    bool taylor_hood_active = false;
    bool barnett_active = false;
    bool shape_rotation_active = false;
    double max_pressure_residual_rel = 0.0;

    // v2.2 runtime telemetry (Green-Lagrange finite strain & Schoenberg linear-slip interfaces)
    bool green_lagrange_active = false;
    uint32_t schoenberg_interface_count = 0u;
    uint32_t last_newton_iterations = 0u;
    uint32_t total_newton_iterations = 0u;
    uint64_t split_interface_dof_count = 0u;
    double last_newton_rel_residual = 0.0;
    double interface_energy_j = 0.0;
    double min_deformation_jacobian = 1.0;
    double max_green_lagrange_strain = 0.0;

    // Piezoelectricity (Track B1 / Gate G12) runtime telemetry
    bool piezo_active = false;
    uint32_t piezo_potential_order = 1u;
    uint64_t piezo_potential_dofs = 0u;
    uint64_t piezo_floating_dofs = 0u;
    double e_elec_j = 0.0;
    double h_piezo_j = 0.0;
    double gauss_residual_norm = 0.0;
    double max_abs_phi_e_v = 0.0;

    double e_el_j = 0.0;
    double e_kin_el_j = 0.0;
    double e_mel_j = 0.0;
    double elastic_residual_norm = 0.0;
    uint32_t max_pcg_iters = 0u;
    uint32_t dt_refactor_count = 0u;
    std::string resolved_linear_solver;
};

/// Configure bidirectional FEM CPU mechanics on an initialized Context from frozen ABI v1
/// plus optional append-only extensions fullmag_fem_mechanics_ext_v1,
/// fullmag_fem_mechanics_v21_ext_v1, fullmag_fem_mechanics_v22_ext_v1,
/// and fullmag_fem_mechanics_piezo_ext_v1.
bool configure_cpu_mechanics_from_abi(
    Context &ctx,
    const fullmag_fem_mechanics_desc_v1 &desc,
    const fullmag_fem_mechanics_ext_v1 *ext_opt,
    std::string &error,
    const fullmag_fem_mechanics_v21_ext_v1 *v21_opt = nullptr,
    const fullmag_fem_mechanics_v22_ext_v1 *v22_opt = nullptr,
    const fullmag_fem_mechanics_piezo_ext_v1 *piezo_opt = nullptr);

inline bool configure_cpu_mechanics_from_abi(
    Context &ctx,
    const fullmag_fem_mechanics_desc_v1 &desc,
    std::string &error)
{
    return configure_cpu_mechanics_from_abi(ctx, desc, nullptr, error, nullptr, nullptr, nullptr);
}

/// Query v2.1 FEM CPU mechanics telemetry (Taylor-Hood DOFs/residual, Barnett/shape flags).
bool query_cpu_mechanics_v21_telemetry(
    const Context &ctx,
    fullmag_fem_mechanics_v21_telemetry_v1 &out_telemetry,
    std::string &error);

/// Query v2.2 FEM CPU mechanics telemetry (Green-Lagrange Newton & Schoenberg interface metrics).
bool query_cpu_mechanics_v22_telemetry(
    const Context &ctx,
    fullmag_fem_mechanics_v22_telemetry_v1 &out_telemetry,
    std::string &error);

/// Query Track B1 piezoelectricity FEM CPU telemetry (DOFs, E_elec, H_piezo, Gauss residual).
bool query_cpu_mechanics_piezo_telemetry(
    const Context &ctx,
    fullmag_fem_mechanics_piezo_telemetry_v1 &out_telemetry,
    std::string &error);

/// Add inertial lab-frame direct Barnett gyromagnetic LLG torque (v2.1 Pillar 1) to AoS RHS k_aos.
void add_cpu_barnett_direct_torque_aos(
    Context &ctx,
    const std::vector<double> &m_aos,
    std::vector<double> &in_out_k_aos,
    double &in_out_max_rhs);

/// Destroy and free any allocated FemCpuMechanicsRuntime on Context.
void destroy_cpu_mechanics_runtime(Context &ctx);

/// Evaluate bidirectional H_mel (solving quasistatics if in QUASISTATIC mode, or using
/// current/stage-predicted displacement in ELASTODYNAMICS mode), store in ctx.magnetoelastic.h_xyz,
/// and add to h_eff_xyz.
bool evaluate_cpu_mechanics_h_mel(
    Context &ctx,
    const std::vector<double> &m_aos,
    double evaluation_time_s,
    std::vector<double> &h_eff_aos,
    std::string &error);

/// Advance pure-elastic CPU FEM elastodynamics across [start_time_s, start_time_s + dt_s].
bool step_cpu_mechanics_elastodynamics_only(
    Context &ctx,
    double start_time_s,
    double dt_s,
    std::string &error);

/// Compute cancellation-free primal-dual energy increment Delta E_mech*(trial_m, prev_m)
/// for PGBB / NCG direct minimizers in QUASISTATIC mode.
bool compute_cpu_mechanics_primal_dual_increment(
    Context &ctx,
    const std::vector<double> &previous_m_aos,
    const std::vector<double> &trial_m_aos,
    double &out_delta_mech_j,
    double &out_operand_abs_j,
    std::string &error);

/// Copy a reconstructed mechanical field (mapped onto parent nodes) for C ABI export.
/// field_kind:
///   0=u(3), 1=u_dot(3), 2=eps(6), 3=sigma(6), 4=eden_el(1),
///   5=eden_mel(1), 6=eden_kin_el(1), 7=omega_rot(3), 8=sigma_rot(3),
///   9=pressure(1), 10=omega_lat_dot(3), 11=sigma_edh(3),
///   15=phi_e(1), 16=e_field(3), 17=d_field(3).
bool copy_cpu_mechanics_field_f64(
    Context &ctx,
    uint32_t field_kind,
    double *out_buf,
    uint64_t out_len,
    std::string &error);

/// Copy mech_vertex_to_parent index map for FMVP v5 ExplicitNodeIndices.
bool copy_cpu_mechanics_vertex_to_parent(
    const Context &ctx,
    uint32_t *out_indices,
    uint64_t out_len,
    uint64_t &out_count,
    std::string &error);

/// Query the truthfully resolved mechanical linear solver label on CPU Context.
bool query_cpu_mechanics_resolved_solver(
    const Context &ctx,
    std::string &out_solver,
    std::string &error);

/// Run a kernel-level verification probe directly against production Task 10 C++ operators.
bool run_fem_cpu_mechanics_probe_json(
    const char *case_name,
    std::string &out_json,
    std::string &error);

/// Run a kernel-level verification probe directly against production Task 12 FEM CPU HPC
/// solvers (CpuMklPardisoSolver, ParMETIS ncon=3 + ParSubMesh, MpiMumpsElasticSolver,
/// MpiHypreElasticAmgSolver).
bool run_fem_cpu_hpc_probe_json(
    const char *case_name,
    std::string &out_json,
    std::string &error);

} // namespace fullmag::fem
