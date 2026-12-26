#pragma once

#include "cpu/frequency_domain/operators/bernstein_mixed_cycle.hpp"
#include "cpu/frequency_domain/operators/bernstein_poisson_blocks.hpp"

#include <limits>

namespace fullmag::fem::frequency_domain {

struct BernsteinRasStats {
    std::uint64_t workspace_bytes = 0;
    std::uint32_t parts = 0;
    std::uint32_t max_dofs = 0;
    std::uint32_t cached_parts = 0;
    std::uint64_t refactor_count = 0;
    std::uint64_t peak_estimate_bytes = 0;
};

// One fixed restricted additive Schwarz correction on the mixed system.
// The physical Poisson solve belongs to the outer operator.
class BernsteinPoissonRas {
public:
    using Cancel = bool (*)(void *);
    BernsteinPoissonRas() noexcept;
    ~BernsteinPoissonRas();

    static bool available() noexcept;
    // Move the fine matrix in. The caller budgets its buffers separately
    // and includes them in resident storage only when cached_parts < parts.
    // The optional count can cap the cache further, never bypass its budget.
    FrequencyDomainStatus prepare(MixedRowMatrix matrix, const BernsteinPoissonBlocks &supports,
                                  std::uint32_t core_limit, std::uint64_t budget_bytes,
                                  Cancel cancel, void *user_data, char error[128],
                                  std::uint32_t max_cached_parts = std::numeric_limits<std::uint32_t>::max()) noexcept;
    // Uncached factors are rebuilt one at a time. Read result only on success.
    FrequencyDomainStatus apply(const std::vector<std::complex<double>> &rhs,
                                std::vector<std::complex<double>> &result, char error[128]) noexcept;
    BernsteinRasStats stats() const noexcept;

private:
    struct Impl;
    std::unique_ptr<Impl> impl_;
};

} // namespace fullmag::fem::frequency_domain
