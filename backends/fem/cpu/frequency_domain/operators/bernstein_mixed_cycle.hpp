#pragma once

#include "frequency_domain/frequency_domain_contract.hpp"

#include <complex>
#include <cstdint>
#include <memory>
#include <vector>

namespace fullmag::fem::frequency_domain {

// Zero-based CSR. Each row has strictly increasing column indices. All
// indices address complex scalars, including the potential coordinates.
struct MixedRowMatrix {
    std::vector<std::uint64_t> offsets;
    std::vector<std::uint32_t> columns;
    std::vector<std::complex<double>> values;
};

// Fixed right preconditioner on the caller's scaled (u, phi) system.
// Retain one instance per solve. Applying it mutates its own work vectors.
class BernsteinMixedCycle {
public:
    BernsteinMixedCycle() noexcept;
    ~BernsteinMixedCycle();
    BernsteinMixedCycle(BernsteinMixedCycle &&) noexcept;
    BernsteinMixedCycle &operator=(BernsteinMixedCycle &&) noexcept;
    BernsteinMixedCycle(const BernsteinMixedCycle &) = delete;
    BernsteinMixedCycle &operator=(const BernsteinMixedCycle &) = delete;

    // Move inputs to transfer ownership. The budget counts their capacities,
    // factors and temporary arrays. Each schedule must cover its index space,
    // with 1..192 distinct indices per block. Inter-block overlap is allowed.
    // Zero rows of lift are legal. Every coarse column must occur.
    // A failed prepare invalidates the previous generation.
    FrequencyDomainStatus prepare(
        MixedRowMatrix fine,
        MixedRowMatrix lift,
        std::vector<std::vector<std::uint32_t>> fine_groups,
        std::vector<std::vector<std::uint32_t>> coarse_groups,
        std::uint64_t budget_bytes,
        char error[128]) noexcept;

    // Caller supplies disjoint, pre-sized fine vectors. No heap allocations.
    // Read result only on success. Both levels start at zero on every call.
    FrequencyDomainStatus apply(
        const std::vector<std::complex<double>> &rhs,
        std::vector<std::complex<double>> &result,
        char error[128]) noexcept;

    // Persistent storage including the three CSR matrices and LU factors.
    // Excludes allocator overhead and externally owned application buffers.
    std::uint64_t workspace_bytes() const noexcept;

private:
    struct Impl;
    std::unique_ptr<Impl> impl_;
};

} // namespace fullmag::fem::frequency_domain
