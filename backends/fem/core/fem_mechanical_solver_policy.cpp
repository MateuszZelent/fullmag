/*
 * FEM mechanical linear solver selection policy implementation (Task 10 CPU baseline).
 */

#include "core/fem_mechanical_solver_policy.hpp"

namespace fullmag::fem {

bool resolve_fem_mechanical_cpu_solver_policy(
    uint32_t mechanical_mode,
    uint32_t time_scheme,
    uint32_t requested_linear_solver,
    bool gpu_requested,
    uint64_t mechanical_dof_count,
    FemMechanicalSolverPolicy &out_policy,
    std::string &error)
{
    error.clear();
    out_policy = {};
    out_policy.requested_abi_solver = requested_linear_solver;

    if (gpu_requested) {
        error =
            "fem_gpu_mechanics_pending_task11: FEM GPU bidirectional mechanics "
            "(cuDSS / libCEED / Hypre-GPU) is reserved for Task 11 and fails closed in Task 10";
        return false;
    }

    if (mechanical_mode != kFemMechModeQuasistatic &&
        mechanical_mode != kFemMechModeElastodynamic) {
        error = "FEM bidirectional mechanical solver policy requires quasistatic or elastodynamics mode";
        return false;
    }

    if (time_scheme == kFemMechSchemeTangentPlaneImex) {
        error =
            "fem_tangent_plane_imex_unsupported: TangentPlaneImex time scheme is not implemented "
            "in Task 10 CPU mechanics and fails closed";
        return false;
    }
    if (mechanical_mode == kFemMechModeQuasistatic) {
        if (time_scheme != kFemMechSchemeQuasistatic) {
            error =
                "FEM quasistatic mechanics requires time_scheme=Quasistatic (0); "
                "got incompatible time_scheme";
            return false;
        }
    } else if (mechanical_mode == kFemMechModeElastodynamic) {
        if (time_scheme != kFemMechSchemeGeneralizedAlpha &&
            time_scheme != kFemMechSchemeCentralDifference) {
            error =
                "FEM elastodynamics requires time_scheme=GeneralizedAlpha (1) or "
                "CentralDifference (2)";
            return false;
        }
    }

    if (requested_linear_solver == kFemMechSolverCudssDirect) {
        error =
            "fem_gpu_mechanics_pending_task11: cuDSS direct mechanical solver is reserved for Task 11";
        return false;
    }
    if (requested_linear_solver == kFemMechSolverMklPardiso) {
        error =
            "fem_mkl_pardiso_mechanics_pending_task12: oneMKL PARDISO direct mechanical solver "
            "is reserved for Task 12 and fails closed in Task 10";
        return false;
    }
    if (requested_linear_solver == kFemMechSolverMumps) {
        error =
            "fem_mpi_direct_mechanics_pending_task12: distributed MPI direct mechanical solver "
            "(ParMETIS / MUMPS / SuperLU_DIST) is reserved for Task 12";
        return false;
    }

    if (time_scheme == kFemMechSchemeCentralDifference) {
        out_policy.resolved_kind = FemMechanicalCpuSolverKind::ExplicitLumpedMass;
        out_policy.use_amg_elasticity_options = false;
        out_policy.label = "cpu_explicit_lumped_mass";
        return true;
    }

    if (requested_linear_solver == kFemMechSolverHypreBoomerAmg) {
        out_policy.resolved_kind = FemMechanicalCpuSolverKind::HyprePcgBoomerAmgElasticity;
        out_policy.use_amg_elasticity_options = true;
        out_policy.label = "cpu_hypre_pcg_boomeramg_elasticity";
        return true;
    }

    if (requested_linear_solver == kFemMechSolverAuto) {
        if (mechanical_dof_count <= 1800u) {
            out_policy.resolved_kind = FemMechanicalCpuSolverKind::SparseDirectCpuFallback;
            out_policy.use_amg_elasticity_options = false;
            out_policy.label = "cpu_sparse_direct_ldlt_baseline";
        } else {
            out_policy.resolved_kind = FemMechanicalCpuSolverKind::HyprePcgBoomerAmgElasticity;
            out_policy.use_amg_elasticity_options = true;
            out_policy.label = "cpu_hypre_pcg_boomeramg_elasticity";
        }
        return true;
    }

    error = "FEM mechanical solver policy received unrecognized linear_solver_policy enum";
    return false;
}

} // namespace fullmag::fem
