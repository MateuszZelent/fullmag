#pragma once

#include "cpu/mfem/common/sparse_linear_solver.hpp"
#include "cpu/mfem/transport/conservative_current_view.hpp"

#include <cstddef>
#include <cstdint>
#include <string>
#include <vector>

namespace fullmag::fem::oersted {

/**
 * Sparse exact-sequence policy for the OE-F2 H_0(curl) x H^1_0 solve.
 *
 * The input mesh is the complete finite airbox/conductor domain. The
 * conservative RT0 current view must use that same mesh; zero current in an
 * airbox element is represented by the RT0 field itself, not by a nodal
 * interpolation.
 */
struct VectorPotentialOptions {
    double mu0_si = 1.25663706212e-6;
    double relative_tolerance = 1.0e-10;
    int maximum_nd_dofs = 2'000'000;
    int maximum_h1_dofs = 1'000'000;
    std::string boundary_gauge_variant = "tangential_A_h1_0.v1";
    fullmag::fem::multiphysics::SparseExecutionTarget execution_target =
        fullmag::fem::multiphysics::SparseExecutionTarget::Cpu;
    fullmag::fem::multiphysics::SparseCpuBackendPolicy cpu_backend =
        fullmag::fem::multiphysics::SparseCpuBackendPolicy::Auto;
};

struct VectorPotentialDiagnostics {
    int nd_dofs = 0;
    int h1_dofs = 0;
    int block_size = 0;
    int harmonic_count = 0;
    int essential_nd_dof_count = 0;
    int essential_h1_dof_count = 0;
    double first_block_residual = 0.0;
    double constraint_residual = 0.0;
    double weak_ampere_residual = 0.0;
    double compatible_divergence_residual = 0.0;
    double source_pairing_norm = 0.0;
    double nodal_projection_residual = 0.0;
    std::string resolved_linear_solver;
    int linear_iterations = 0;
    double linear_solve_ms = 0.0;
    double nodal_projection_ms = 0.0;
};

struct VectorPotentialResult {
    std::vector<double> a_dofs_t_m;
    std::vector<double> gauge_dofs_apm;
    std::vector<double> compatible_b_dofs_t;
    std::vector<double> compatible_h_dofs_apm;
    // AoS-3 continuous H1 projection consumed by the nodal LLG runtime.
    std::vector<double> nodal_h_xyz_apm;
    VectorPotentialDiagnostics diagnostics;
    std::string operator_version;
    std::string source_view_identity_digest;
    std::string boundary_gauge_variant;
};

/// Certify the bounded conforming airbox before assembling an OE-F2 operator.
bool has_trivial_vector_potential_topology(const mfem::Mesh &mesh);

class VectorPotentialSolver {
public:
    static constexpr const char *operator_version =
        "fem_oersted_hcurl_h1_gauge.v1";

    /** Solve the baseline H_0(curl) x H^1_0 mixed formulation. */
    static VectorPotentialResult Evaluate(
        const fullmag::fem::transport::ConservativeCurrentView &source,
        const VectorPotentialOptions &options = {});
};

/**
 * Process-wide bounded LRU cache for OE-F2 exact-sequence operators,
 * preconditioners (HypreAMS / HypreBoomerAMG / serial block-GS), direct
 * factorizations (cuDSS / PETSc MUMPS), and the H1 nodal-projection mass
 * solver.
 *
 * Keyed on mesh topology + vertex/element geometry fingerprint + mu0 +
 * tolerance + execution/backend policy so distinct or mutated meshes never
 * alias.  Explicit invalidation is useful for deterministic parity testing or
 * reclaiming memory between unrelated workloads.
 */
struct VectorPotentialCacheStats {
    std::uint64_t hits = 0;
    std::uint64_t misses = 0;
    std::size_t entries = 0;
};

class VectorPotentialCache {
public:
    static void Invalidate() noexcept;
    static VectorPotentialCacheStats Stats() noexcept;
};

/**
 * Production execution-target resolver for the OE-F2 vector-potential path.
 *
 * Returns GpuCudss when cuDSS + CUDA runtime are compiled in and >=1 GPU
 * device is visible at runtime; otherwise Cpu.  Pass
 * force_cpu_deterministic=true to override GPU probing and always return Cpu.
 */
fullmag::fem::multiphysics::SparseExecutionTarget
resolve_oersted_execution_target(bool force_cpu_deterministic = false);

} // namespace fullmag::fem::oersted
