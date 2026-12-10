#pragma once

#include <cstdint>

namespace fullmag::fem::frequency_domain {

// Captured immediately after cuDSS symbolic analysis and before numeric
// factorization. The effective capacity is the exact native hard-guard value.
struct CudssSymbolicMemoryObservation {
    bool available = false;
    std::uint64_t estimated_peak_device_bytes = 0;
    std::uint64_t effective_hard_capacity_bytes = 0;
    std::uint64_t device_free_bytes_at_analysis = 0;
    std::uint64_t device_hard_reserve_bytes = 0;
    std::uint64_t device_total_bytes_at_analysis = 0;
};

} // namespace fullmag::fem::frequency_domain
