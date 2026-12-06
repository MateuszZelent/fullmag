#pragma once

/*
 * FEM mechanical linear solver selection policy (Tasks 10 & 12 FEM CPU HPC).
 *
 * Selects between:
 *   - ExplicitLumpedMass (Central Difference elastodynamics),
 *   - MklPardisoDirect (Intel oneMKL PARDISO In-Core / NVMe OOC + Frozen-Factor PCG
 *     with mkl_sparse_d_mv Inspector-Executor on single-node CPU),
 *   - MpiMumpsDirect (distributed MPI MUMPS BLR with ParMETIS ordering),
 *   - HyprePcgBoomerAmgElasticity (HyprePCG + HypreBoomerAMG with SetElasticityOptions),
 *   - SparseDirectCpuFallback (dense Cholesky/LDL^T fallback when MKL is absent).
 *
 * Keeps TangentPlaneImex strictly fail-closed.
 */

#include "fullmag_fem.h"

#include <cstdint>
#include <string>

namespace fullmag::fem {

// Canonical ABI v1 wire values from fullmag_fem_mechanics_desc_v1 (native/include/fullmag_fem.h):
//   mode:                 0=Disabled, 1=PrescribedStrain, 2=Quasistatic, 3=Elastodynamic
//   time_scheme:          0=Quasistatic, 1=GeneralizedAlpha, 2=CentralDifference, 3=TangentPlaneImex
//   linear_solver_policy: 0=Auto, 1=CudssDirect, 2=MklPardiso, 3=Mumps, 4=HypreBoomerAmg
constexpr uint32_t kFemMechModeDisabled = 0u;
constexpr uint32_t kFemMechModePrescribedStrain = 1u;
constexpr uint32_t kFemMechModeQuasistatic = 2u;
constexpr uint32_t kFemMechModeElastodynamic = 3u;

constexpr uint32_t kFemMechSchemeQuasistatic = 0u;
constexpr uint32_t kFemMechSchemeGeneralizedAlpha = 1u;
constexpr uint32_t kFemMechSchemeCentralDifference = 2u;
constexpr uint32_t kFemMechSchemeTangentPlaneImex = 3u;

constexpr uint32_t kFemMechSolverAuto = 0u;
constexpr uint32_t kFemMechSolverCudssDirect = 1u;
constexpr uint32_t kFemMechSolverMklPardiso = 2u;
constexpr uint32_t kFemMechSolverMumps = 3u;
constexpr uint32_t kFemMechSolverHypreBoomerAmg = 4u;

constexpr uint32_t kFemMechBcDirichletClamped = 1u;
constexpr uint32_t kFemMechBcSlipNormal = 2u;
constexpr uint32_t kFemMechBcTractionDrive = 3u;
constexpr uint32_t kFemMechBcLysmerKuhlemeyer = 4u;
constexpr uint32_t kFemMechBcAdeCfsPml = 5u;

constexpr uint32_t kFemAcousticDriveIdtSurface = 1u;
constexpr uint32_t kFemAcousticDrivePicosecondLaser = 2u;
constexpr uint32_t kFemAcousticDriveHarmonicTraction = 3u;

enum class FemMechanicalCpuSolverKind : uint32_t {
    ExplicitLumpedMass = 0u,
    HyprePcgBoomerAmgElasticity = 1u,
    SparseDirectCpuFallback = 2u,
    MklPardisoDirect = 3u,
    MpiMumpsDirect = 4u,
};

struct FemMechanicalSolverPolicy {
    FemMechanicalCpuSolverKind resolved_kind = FemMechanicalCpuSolverKind::HyprePcgBoomerAmgElasticity;
    uint32_t requested_abi_solver = kFemMechSolverAuto;
    double rtol = 1e-12;
    double atol = 1e-30;
    int max_iterations = 2000;
    bool use_amg_elasticity_options = true;

    // Task 12 HPC tuning parameters
    int64_t mkl_ooc_mode = 0; // 0=In-Core, 1=Auto OOC, 2=Forced NVMe OOC
    uint64_t mkl_ram_budget_mb = 0u;
    double dt_refactor_min_ratio = 0.80;
    double dt_refactor_max_ratio = 1.25;
    uint32_t max_frozen_pcg_iters = 12u;
    bool mumps_use_blr = true;
    double mumps_blr_tol = 1e-9;

    std::string label;
};

/// Resolve the FEM CPU mechanical solver policy (Task 10 baseline + Task 12 HPC).
/// Fails closed on FEM GPU (handled by configure_gpu_mechanics_from_abi) and TangentPlaneImex.
bool resolve_fem_mechanical_cpu_solver_policy(
    uint32_t mechanical_mode,
    uint32_t time_scheme,
    uint32_t requested_linear_solver,
    bool gpu_requested,
    uint64_t mechanical_dof_count,
    FemMechanicalSolverPolicy &out_policy,
    std::string &error,
    bool use_taylor_hood_p2_p1 = false,
    bool has_piezoelectricity = false);

} // namespace fullmag::fem
