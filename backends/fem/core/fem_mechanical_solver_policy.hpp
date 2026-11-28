#pragma once

/*
 * FEM mechanical linear solver selection policy (Task 10 CPU baseline).
 *
 * Selects between:
 *   - ExplicitLumpedMass (Central Difference elastodynamics),
 *   - HyprePcgBoomerAmgElasticity (single-process CPU HyprePCG + HypreBoomerAMG
 *     with SetElasticityOptions),
 *   - SparseDirectCpuFallback (exact banded/sparse LDL^T / Cholesky for
 *     small-to-medium SPD and saddle-point systems on single-process CPU).
 *
 * Explicitly reserves:
 *   - cuDSS / libCEED / Hypre-GPU for Task 11 (fails closed on FEM GPU),
 *   - oneMKL PARDISO / ParMETIS / MUMPS distributed MPI direct solver for Task 12.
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
};

struct FemMechanicalSolverPolicy {
    FemMechanicalCpuSolverKind resolved_kind = FemMechanicalCpuSolverKind::HyprePcgBoomerAmgElasticity;
    uint32_t requested_abi_solver = kFemMechSolverAuto;
    double rtol = 1e-12;
    double atol = 1e-30;
    int max_iterations = 2000;
    bool use_amg_elasticity_options = true;
    std::string label;
};

/// Resolve the Task 10 CPU mechanical solver policy. Fails closed on FEM GPU (Task 11)
/// and on explicitly requested distributed MPI direct solvers (Task 12).
bool resolve_fem_mechanical_cpu_solver_policy(
    uint32_t mechanical_mode,
    uint32_t time_scheme,
    uint32_t requested_linear_solver,
    bool gpu_requested,
    uint64_t mechanical_dof_count,
    FemMechanicalSolverPolicy &out_policy,
    std::string &error);

} // namespace fullmag::fem
