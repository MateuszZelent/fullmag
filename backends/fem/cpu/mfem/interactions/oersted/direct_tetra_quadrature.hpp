#pragma once

#include "cpu/mfem/transport/conservative_current_view.hpp"
#include "cpu/mfem/transport/affine_rt0_element.hpp"

#include <array>
#include <cstdint>
#include <string>
#include <vector>

namespace mfem {
class GridFunction;
class Mesh;
} // namespace mfem

namespace fullmag::fem::oersted {

struct SurfaceRt0ProgressObserver;

enum class DirectTetraExecutionPolicy : std::uint32_t {
    CpuDeterministic = 0,
    GpuHybridFarField = 1,
};

/**
 * CPU/double direct Biot--Savart policy for an affine tetrahedral RT0 source.
 * The kernel returns H in A/m, so no mu0 is included here.
 */
struct DirectTetraQuadratureOptions {
    int base_quadrature_order = 4;
    int maximum_subdivision_depth = 6;
    double absolute_tolerance_apm = 1.0e-9;
    double relative_tolerance = 1.0e-5;
    std::uint64_t maximum_source_target_pairs = 1'000'000;
    int worker_threads = 0;
    DirectTetraExecutionPolicy execution_policy =
        DirectTetraExecutionPolicy::CpuDeterministic;
};

struct DirectTetraQuadratureWorkLimits {
    std::uint64_t maximum_kernel_evaluations;
    std::uint64_t maximum_ledger_leaf_visits;
};

struct DirectTetraQuadratureDiagnostics {
    std::uint64_t source_target_pairs = 0;
    std::uint64_t refined_pairs = 0;
    std::uint64_t unconverged_pair_count = 0;
    double maximum_pair_error_apm = 0.0;
    std::uint64_t kernel_evaluations = 0;
    std::uint64_t ledger_leaf_visits = 0;
    std::string resolved_execution_policy;
    int effective_worker_threads = 1;
    std::uint64_t gpu_farfield_pairs = 0;
    std::uint64_t cpu_near_singular_pairs = 0;
};

struct DirectTetraTargetDiagnostics {
    double estimated_error_apm = 0.0;
    double tolerance_apm = 0.0;
    double roundoff_indicator_apm = 0.0;
    std::uint64_t final_leaf_count = 0;
    std::uint64_t kernel_evaluations = 0;
    std::uint64_t ledger_leaf_visits = 0;
};

struct DirectTetraQuadratureResult {
    std::vector<double> h_xyz_apm;
    std::vector<DirectTetraTargetDiagnostics> target_diagnostics;
    DirectTetraQuadratureDiagnostics diagnostics;
    std::string operator_version;
    std::string source_view_identity_digest;
};

class DirectTetraQuadrature {
public:
    static constexpr const char *operator_version =
        "fem_oersted_direct_tetra_quadrature.v3";
    static constexpr std::uint64_t maximum_final_leaves_per_target = 1'000'000;
    static constexpr std::uint64_t maximum_kernel_evaluations = 100'000'000;
    static constexpr std::uint64_t maximum_ledger_leaf_visits = 100'000'000;

    // The existing pair limit is an ABI-preserving, closed profile selector.
    static DirectTetraQuadratureWorkLimits ResolveWorkLimits(
        const DirectTetraQuadratureOptions &options);

    static DirectTetraQuadratureResult Evaluate(
        const fullmag::fem::transport::ConservativeCurrentView &source,
        const std::vector<std::array<double, 3>> &target_points,
        const DirectTetraQuadratureOptions &options = {},
        const SurfaceRt0ProgressObserver *observer = nullptr);

    static DirectTetraQuadratureResult EvaluateField(
        const mfem::Mesh &mesh,
        const mfem::GridFunction &rt0_field,
        const std::vector<std::array<double, 3>> &target_points,
        const DirectTetraQuadratureOptions &options = {},
        const SurfaceRt0ProgressObserver *observer = nullptr);


    // Reuse the same quadrature with detached local coefficients. The caller must
    // authenticate source ownership and closure; this result carries no view digest.
    static DirectTetraQuadratureResult EvaluateFrozenField(
        const std::vector<fullmag::fem::transport::AffineRt0Element::FrozenInput> &source,
        const std::vector<std::array<double, 3>> &target_points,
        const DirectTetraQuadratureOptions &options = {},
        const SurfaceRt0ProgressObserver *observer = nullptr);

    /**
     * Consistent CPU-double L2 projection of the direct field into a vector
     * H1 target GridFunction. The target space is not owned and must have
     * vdim=3; this bounded reference path does not publish a runtime field.
     */
    static DirectTetraQuadratureDiagnostics ProjectField(
        const mfem::GridFunction &rt0_field,
        mfem::GridFunction &target_field,
        const DirectTetraQuadratureOptions &options = {});
};

/**
 * Production execution-policy resolver for the OE-F1 direct tetrahedral
 * Biot-Savart path.
 *
 * Returns GpuHybridFarField when CUDA runtime is compiled in and >=1 GPU
 * device is visible at runtime; otherwise CpuDeterministic.  Pass
 * force_cpu_deterministic=true to force strict CPU deterministic execution.
 */
DirectTetraExecutionPolicy
resolve_oersted_direct_execution_policy(bool force_cpu_deterministic = false);

} // namespace fullmag::fem::oersted
