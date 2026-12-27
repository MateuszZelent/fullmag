#pragma once

#include "cpu/frequency_domain/operators/bernstein_mixed_cycle.hpp"

namespace fullmag::fem::frequency_domain {

struct BernsteinFp32Stats {
    std::uint64_t workspace_bytes = 0;
    std::uint64_t peak_estimate_bytes = 0;
    std::uint64_t factor_bytes = 0;
    std::uint64_t factor_count = 0;
    std::uint64_t apply_count = 0;
    std::uint64_t dofs = 0;
};

// One in-core complex FP32 correction. The outer RF operator and the
// independent computation of the true residual remain in double precision.
class BernsteinPoissonFp32 {
public:
    using Cancel = bool (*)(void *);
    BernsteinPoissonFp32() noexcept;
    ~BernsteinPoissonFp32();

    static bool available() noexcept;
    // The caller budgets the incoming CSR separately. It is not retained.
    // Failed preparation invalidates any previous factorization.
    FrequencyDomainStatus prepare(MixedRowMatrix matrix, std::uint64_t budget_bytes,
                                  Cancel cancel, void *user_data, char error[128]) noexcept;
    // Caller provides disjoint, pre-sized vectors of the full mixed dimension
    // and forms (T r,0). Read result only on success. A zero RHS counts once.
    FrequencyDomainStatus apply(const std::vector<std::complex<double>> &rhs,
                                std::vector<std::complex<double>> &result, char error[128]) noexcept;
    BernsteinFp32Stats stats() const noexcept;

private:
    struct Impl;
    std::unique_ptr<Impl> impl_;
};

} // namespace fullmag::fem::frequency_domain
