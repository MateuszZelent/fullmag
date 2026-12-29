#include "gpu/cuda/exchange/exchange_operator.hpp"

#include <cstdint>
#include <cstdlib>
#include <limits>
#include <string>
#include <vector>

namespace {
void check(bool condition)
{
    if (!condition) std::abort();
}
}

int main()
{
    using namespace fullmag::fem;
    const std::vector<uint32_t> rows{0, 4, 7, 8};
    const std::vector<uint32_t> cols{0, 2, 2, 1, 0, 1, 2, 2};
    const std::vector<double> values{4.0, 1.0, 2.0, 3.0, 5.0, -1.0, 7.0, 9.0};
    GpuExchangeOffDiagonalCsr csr;
    std::string error;
    check(build_gpu_exchange_off_diagonal_csr(3, rows, cols, values, csr, error));
    check(csr.row_offsets == std::vector<uint32_t>({0, 2, 4, 4}));
    check(csr.col_indices == std::vector<uint32_t>({1, 2, 0, 2}));
    check(csr.values == std::vector<double>({3.0, 3.0, 5.0, 7.0}));
    check(csr.digest != 0);

    GpuExchangePeriodicReducedCsr reduced;
    check(build_gpu_exchange_periodic_reduced_csr(
        4,
        {0u, 2u, 4u, 6u, 8u},
        {0u, 2u, 1u, 3u, 2u, 0u, 3u, 1u},
        {1.0, 1.0, 2.0, 3.0, 4.0, 5.0, 6.0, 7.0},
        {1.0, 2.0, 3.0, 4.0},
        {10.0, 20.0, 60.0, 80.0},
        {0u, 0u, 1u, 1u},
        {0u, 2u},
        2u,
        reduced,
        error));
    check(reduced.row_offsets == std::vector<uint32_t>({0u, 1u, 2u}));
    check(reduced.col_indices == std::vector<uint32_t>({1u, 0u}));
    check(reduced.values == std::vector<double>({4.0, 12.0}));
    check(reduced.reduced_mass == std::vector<double>({3.0, 7.0}));
    check(reduced.reduced_moment == std::vector<double>({30.0, 140.0}));
    check(reduced.digest != 0);
    check(!build_gpu_exchange_periodic_reduced_csr(
        4,
        {0u, 2u, 4u, 6u, 8u},
        {0u, 2u, 1u, 3u, 2u, 0u, 3u, 1u},
        {1.0, 1.0, 2.0, 3.0, 4.0, 5.0, 6.0, 7.0},
        {1.0, 2.0, 3.0, 4.0},
        {10.0, 20.0, 60.0, 80.0},
        {0u, 0u, 1u, 1u},
        {1u, 1u},
        2u,
        reduced,
        error));
    // Class at a two-material interface. Its nodes see different shares of the
    // two materials, so their effective Ms differ (1100 and 900 for the shares
    // below) while the class average is 1000. H_ex must use the class moment;
    // Ms of the representative node times the class volume is 10 % too large.
    {
        const std::vector<double> volume{8.0, 8.0};
        const std::vector<double> moment{2.0 * 800.0 + 6.0 * 1200.0,
                                         6.0 * 800.0 + 2.0 * 1200.0};
        check(build_gpu_exchange_periodic_reduced_csr(
            2, {0u, 1u, 2u}, {1u, 0u}, {0.0, 0.0}, volume, moment,
            {0u, 0u}, {0u}, 1u, reduced, error));
        check(reduced.reduced_moment == std::vector<double>({16000.0}));
        check(reduced.reduced_moment[0] / reduced.reduced_mass[0] == 1000.0);
        check(moment[0] / volume[0] == 1100.0);
        const uint64_t digest = reduced.digest;
        check(build_gpu_exchange_periodic_reduced_csr(
            2, {0u, 1u, 2u}, {1u, 0u}, {0.0, 0.0}, volume, {8000.0, 9000.0},
            {0u, 0u}, {0u}, 1u, reduced, error));
        check(reduced.digest != digest);
        // Missing, negative and non-finite moments fail closed.
        for (const std::vector<double> &invalid : {
                 std::vector<double>{8000.0}, std::vector<double>{8000.0, -1.0},
                 std::vector<double>{8000.0, std::numeric_limits<double>::quiet_NaN()}}) {
            check(!build_gpu_exchange_periodic_reduced_csr(
                2, {0u, 1u, 2u}, {1u, 0u}, {0.0, 0.0}, volume, invalid,
                {0u, 0u}, {0u}, 1u, reduced, error));
        }
    }
    // Air-only class of a shared-domain mesh: zero mass and zero stiffness.
    check(build_gpu_exchange_periodic_reduced_csr(
        3,
        {0u, 1u, 2u, 3u},
        {1u, 0u, 2u},
        {2.0, 2.0, 0.0},
        {1.0, 1.0, 0.0},
        {5.0, 5.0, 0.0},
        {0u, 0u, 1u},
        {0u, 2u},
        2u,
        reduced,
        error));
    check(reduced.reduced_mass == std::vector<double>({2.0, 0.0}));
    // Zero mass with nonzero stiffness stays invalid.
    check(!build_gpu_exchange_periodic_reduced_csr(
        3,
        {0u, 1u, 2u, 3u},
        {1u, 0u, 0u},
        {2.0, 2.0, 5.0},
        {1.0, 1.0, 0.0},
        {5.0, 5.0, 0.0},
        {0u, 0u, 1u},
        {0u, 2u},
        2u,
        reduced,
        error));
    GpuExchangeOperatorKind kind = GpuExchangeOperatorKind::LegacySparse;
    check(resolve_gpu_exchange_operator_kind("legacy_sparse_gpu", true, kind, error));
    check(kind == GpuExchangeOperatorKind::LegacySparse);
    check(!resolve_gpu_exchange_operator_kind("partial_assembly_gpu", false, kind, error));
    check(!resolve_gpu_exchange_operator_kind("bogus", true, kind, error));
    GpuExchangePlannerDecision decision;
    check(plan_gpu_exchange_operator({}, decision, error));
    check(decision.kind == GpuExchangeOperatorKind::LegacySparse &&
        decision.compatibility_mode);
    GpuExchangePlannerRequest stale;
    stale.requested_kind = "fused_xyz_gpu";
    stale.profile_qualified = true;
    stale.profile_stale = true;
    check(!plan_gpu_exchange_operator(stale, decision, error));
    GpuExchangePlannerRequest unqualified;
    unqualified.requested_kind = "partial_assembly_gpu";
    check(!plan_gpu_exchange_operator(unqualified, decision, error));
    GpuExchangePlannerRequest no_runtime;
    no_runtime.requested_kind = "fused_xyz_gpu";
    no_runtime.profile_qualified = true;
    check(!plan_gpu_exchange_operator(no_runtime, decision, error));
    GpuExchangePlannerRequest qualified;
    qualified.requested_kind = "fused_xyz_gpu";
    qualified.profile_qualified = true;
    qualified.runtime_supported = true;
    check(plan_gpu_exchange_operator(qualified, decision, error));
    check(decision.kind == GpuExchangeOperatorKind::FusedXYZ &&
        !decision.compatibility_mode);
    GpuExchangePlannerRequest vram;
    vram.vram_preflight_ok = false;
    check(!plan_gpu_exchange_operator(vram, decision, error));
    return 0;
}
