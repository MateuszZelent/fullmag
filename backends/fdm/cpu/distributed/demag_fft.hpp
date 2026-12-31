#pragma once

#include "exchange.hpp"
#include <memory>

namespace fullmag::fdm::distributed {

struct DemagMetrics {
    // Explicit owner/slab redistribution only; FFTW's internal transpose is not included.
    std::size_t sent_bytes = 0;
};

// Collective open-boundary FP64 Newell convolution. The operator and its
// dedicated communicator must outlive this object. FFTW owns its slab layout;
// the cell-owner layout may be a different Cartesian partition.
class DemagOperator {
public:
    explicit DemagOperator(const ExchangeOperator& cells);
    ~DemagOperator();
    const ExchangeOperator& cells() const;
    DemagOperator(const DemagOperator&) = delete;
    DemagOperator& operator=(const DemagOperator&) = delete;
    bool apply(const std::vector<Vec3>& m, std::uint64_t stage,
               std::vector<Vec3>& field, double& local_energy, DemagMetrics& metrics);
private:
    struct Impl;
    std::unique_ptr<Impl> impl_;
};

} // namespace fullmag::fdm::distributed
