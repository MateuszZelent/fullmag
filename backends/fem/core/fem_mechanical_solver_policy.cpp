/*
 * FEM mechanical linear solver selection policy implementation (Tasks 10 & 12 CPU HPC).
 */

#include "core/fem_mechanical_solver_policy.hpp"
#include "cpu/mfem/mechanics/mkl_pardiso_solver.hpp"

#include <cstdlib>

#if FULLMAG_HAS_MFEM_STACK && defined(MFEM_USE_MPI)
#include "cpu/mfem/runtime/mpi_init.hpp"
#include <mpi.h>
#endif

namespace fullmag::fem {

namespace {

int query_mpi_world_size_if_batch() {
    const char *mpi_batch = std::getenv("FULLMAG_MPI_BATCH");
    const bool batch_enabled = (mpi_batch != nullptr && mpi_batch[0] == '1');
    const char *ompi_sz = std::getenv("OMPI_COMM_WORLD_SIZE");
    int env_size = 1;
    if (ompi_sz != nullptr) {
        const int parsed = std::atoi(ompi_sz);
        if (parsed > 1) {
            env_size = parsed;
        }
    }
    if (!batch_enabled && env_size <= 1) {
        return 1;
    }
#if FULLMAG_HAS_MFEM_STACK && defined(MFEM_USE_MPI)
    ensure_mpi_initialized();
    int world_size = 1;
    MPI_Comm_size(MPI_COMM_WORLD, &world_size);
    return world_size;
#else
    return env_size;
#endif
}

} // namespace

bool resolve_fem_mechanical_cpu_solver_policy(
    uint32_t mechanical_mode,
    uint32_t time_scheme,
    uint32_t requested_linear_solver,
    bool gpu_requested,
    uint64_t mechanical_dof_count,
    FemMechanicalSolverPolicy &out_policy,
    std::string &error,
    bool use_taylor_hood_p2_p1,
    bool has_piezoelectricity)
{
    error.clear();
    out_policy = {};
    out_policy.requested_abi_solver = requested_linear_solver;
    out_policy.mkl_ooc_mode = parse_fem_mkl_ooc_mode_env();

    if (gpu_requested) {
        error =
            "fem_gpu_mechanics_policy_mismatch: CPU mechanical solver policy cannot be resolved "
            "for a FEM GPU context";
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
            "in FEM CPU mechanics and fails closed";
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
            "fem_gpu_cudss_on_cpu_unsupported: cuDSS direct mechanical solver requires FEM GPU";
        return false;
    }

    if (time_scheme == kFemMechSchemeCentralDifference) {
        if (use_taylor_hood_p2_p1) {
            error =
                "taylor_hood_incompatible_with_explicit_central_difference: Taylor-Hood mixed "
                "P2/P1 incompressible mechanics requires Quasistatic or GeneralizedAlpha";
            return false;
        }
        out_policy.resolved_kind = FemMechanicalCpuSolverKind::ExplicitLumpedMass;
        out_policy.use_amg_elasticity_options = false;
        out_policy.label = "explicit_lumped_mass";
        return true;
    }

    const int mpi_world_size = query_mpi_world_size_if_batch();
    const bool explicit_ooc_env = (out_policy.mkl_ooc_mode == 1 || out_policy.mkl_ooc_mode == 2);
    const auto mkl_label = [&]() -> std::string {
        return explicit_ooc_env ? "mkl_pardiso_ooc" : "mkl_pardiso_incore";
    };
    (void)mkl_label;

    if (requested_linear_solver == kFemMechSolverMklPardiso) {
        if (mpi_world_size > 1 && !explicit_ooc_env) {
#if defined(FULLMAG_FEM_HAS_MUMPS) && FULLMAG_FEM_HAS_MUMPS
            out_policy.resolved_kind = FemMechanicalCpuSolverKind::MpiMumpsDirect;
            out_policy.use_amg_elasticity_options = false;
            out_policy.mumps_use_blr = true;
            out_policy.label = "mumps_blr";
            return true;
#endif
        }
#if defined(FULLMAG_WITH_MKL) && FULLMAG_WITH_MKL
        out_policy.resolved_kind = FemMechanicalCpuSolverKind::MklPardisoDirect;
        out_policy.use_amg_elasticity_options = false;
        out_policy.label = mkl_label();
        return true;
#else
        error =
            "fem_mkl_pardiso_unavailable: libfullmag_fem was built without Intel oneMKL support";
        return false;
#endif
    }

    if (requested_linear_solver == kFemMechSolverMumps) {
#if defined(FULLMAG_FEM_HAS_MUMPS) && FULLMAG_FEM_HAS_MUMPS
        out_policy.resolved_kind = FemMechanicalCpuSolverKind::MpiMumpsDirect;
        out_policy.use_amg_elasticity_options = false;
        out_policy.mumps_use_blr = true;
        out_policy.label = "mumps_blr";
        return true;
#else
        error =
            "fem_mumps_unavailable: libfullmag_fem was built without distributed MUMPS support";
        return false;
#endif
    }

    if (requested_linear_solver == kFemMechSolverHypreBoomerAmg) {
        if (use_taylor_hood_p2_p1 || has_piezoelectricity) {
            error = use_taylor_hood_p2_p1
                ? "taylor_hood_requires_symmetric_indefinite_direct_solver: HypreBoomerAMG is "
                  "SPD-only and cannot solve mixed Taylor-Hood saddle-point systems"
                : "piezo_requires_symmetric_indefinite_direct_solver: HypreBoomerAMG is "
                  "SPD-only and cannot solve coupled piezoelectric saddle-point systems";
            return false;
        }
        if (mpi_world_size > 1) {
            error =
                "fem_mpi_hypre_e2e_requires_distributed_parmesh: explicit HypreBoomerAMG under "
                "multi-rank MPI requires distributed ParMesh/ParSubMesh E2E assembly rather than "
                "redundant MPI_COMM_SELF solves (use MpiHypreElasticAmgSolver on ParSubMesh or "
                "mechanical_solver='direct' for distributed MPI MUMPS BLR)";
            return false;
        }
        out_policy.resolved_kind = FemMechanicalCpuSolverKind::HyprePcgBoomerAmgElasticity;
        out_policy.use_amg_elasticity_options = true;
        out_policy.label = "hypre_boomeramg";
        return true;
    }

    if (requested_linear_solver == kFemMechSolverAuto) {
        if (mpi_world_size > 1) {
            if (!explicit_ooc_env) {
#if defined(FULLMAG_FEM_HAS_MUMPS) && FULLMAG_FEM_HAS_MUMPS
                out_policy.resolved_kind = FemMechanicalCpuSolverKind::MpiMumpsDirect;
                out_policy.use_amg_elasticity_options = false;
                out_policy.mumps_use_blr = true;
                out_policy.label = "mumps_blr";
                return true;
#else
                error =
                    "fem_mpi_mumps_unavailable: multi-rank FEM CPU auto solver requires distributed "
                    "MUMPS support rather than redundant single-rank solves";
                return false;
#endif
            }
#if defined(FULLMAG_WITH_MKL) && FULLMAG_WITH_MKL
            out_policy.resolved_kind = FemMechanicalCpuSolverKind::MklPardisoDirect;
            out_policy.use_amg_elasticity_options = false;
            out_policy.label = mkl_label();
            return true;
#else
            error =
                "fem_mpi_hypre_e2e_requires_distributed_parmesh: multi-rank FEM CPU auto solver "
                "cannot fall back to serial MPI_COMM_SELF HypreBoomerAMG when MKL OOC is unavailable";
            return false;
#endif
        }
#if defined(FULLMAG_WITH_MKL) && FULLMAG_WITH_MKL
        if (use_taylor_hood_p2_p1 || has_piezoelectricity || mechanical_dof_count <= 150000u || explicit_ooc_env) {
            out_policy.resolved_kind = FemMechanicalCpuSolverKind::MklPardisoDirect;
            out_policy.use_amg_elasticity_options = false;
            out_policy.label = mkl_label();
            return true;
        }
#endif
        if (use_taylor_hood_p2_p1 || has_piezoelectricity) {
#if defined(FULLMAG_FEM_HAS_MUMPS) && FULLMAG_FEM_HAS_MUMPS
            out_policy.resolved_kind = FemMechanicalCpuSolverKind::MpiMumpsDirect;
            out_policy.use_amg_elasticity_options = false;
            out_policy.mumps_use_blr = true;
            out_policy.label = "mumps_blr";
            return true;
#else
            if (mechanical_dof_count <= 3000u) {
                out_policy.resolved_kind = FemMechanicalCpuSolverKind::SparseDirectCpuFallback;
                out_policy.use_amg_elasticity_options = false;
                out_policy.label = "cpu_sparse_direct_ldlt_baseline";
                return true;
            }
            error = use_taylor_hood_p2_p1
                ? "taylor_hood_requires_symmetric_indefinite_direct_solver: neither MKL PARDISO "
                  "nor MUMPS is available for large Taylor-Hood mixed solve"
                : "piezo_requires_symmetric_indefinite_direct_solver: neither MKL PARDISO "
                  "nor MUMPS is available for large coupled piezoelectric saddle-point solve";
            return false;
#endif
        }
        if (mechanical_dof_count <= 1800u) {
            out_policy.resolved_kind = FemMechanicalCpuSolverKind::SparseDirectCpuFallback;
            out_policy.use_amg_elasticity_options = false;
            out_policy.label = "cpu_sparse_direct_ldlt_baseline";
        } else {
            out_policy.resolved_kind = FemMechanicalCpuSolverKind::HyprePcgBoomerAmgElasticity;
            out_policy.use_amg_elasticity_options = true;
            out_policy.label = "hypre_boomeramg";
        }
        return true;
    }

    error = "FEM mechanical solver policy received unrecognized linear_solver_policy enum";
    return false;
}

} // namespace fullmag::fem
