#include "exchange.hpp"

#include <algorithm>
#include <cmath>
#include <limits>
#include <stdexcept>

namespace fullmag::fdm::distributed {
namespace {
std::size_t split(std::size_t n, int i, int parts) {
    const auto p = static_cast<std::size_t>(parts);
    const auto k = static_cast<std::size_t>(i);
    return (n / p) * k + std::min(n % p, k);
}
}

GridPartition build_grid_partition(const GridPlan& plan, int rank, int size) {
    if (size <= 0 || rank < 0 || rank >= size)
        throw std::invalid_argument("invalid MPI rank or size");
    std::size_t count = 1;
    double volume = 1.0;
    for (std::size_t d = 0; d < 3; ++d) {
        const auto n = plan.shape[d];
        const double h = plan.spacing[d];
        if (!n || count > std::numeric_limits<std::size_t>::max() / n ||
            !std::isfinite(h) || h <= 0.0 || !std::isfinite(h * h) || h * h == 0.0)
            throw std::invalid_argument("invalid grid dimensions or spacing");
        count *= n;
        volume *= h;
    }
    if (!std::isfinite(volume) || volume <= 0.0)
        throw std::invalid_argument("invalid cell volume");

    // Prefer complete X rows and Z columns for future FFT layouts. If Y
    // cannot supply a row to every rank, choose a legal Cartesian factorization.
    int px = 0, py = 0;
    long double best = std::numeric_limits<long double>::infinity();
    for (int x = 1; x <= size; ++x) {
        if (size % x) continue;
        const int y = size / x;
        if (static_cast<std::size_t>(x) > plan.shape[0] ||
            static_cast<std::size_t>(y) > plan.shape[1]) continue;
        const long double cut = static_cast<long double>(x - 1) * plan.shape[1] +
                                static_cast<long double>(y - 1) * plan.shape[0];
        if (x == 1) { px = x; py = y; break; }
        if (cut < best) { best = cut; px = x; py = y; }
    }
    if (!px) throw std::invalid_argument("grid cannot provide one cell per partition");
    const int cx = rank % px, cy = rank / px;
    GridPartition p{plan, rank, size, px, py, cx, cy,
        split(plan.shape[0], cx, px), split(plan.shape[0], cx + 1, px),
        split(plan.shape[1], cy, py), split(plan.shape[1], cy + 1, py)};
    const std::size_t local = (p.x1 - p.x0) * (p.y1 - p.y0) * plan.shape[2];
    // MPI count is in doubles, and every halo is bounded by the local cell count.
    if (local > static_cast<std::size_t>(std::numeric_limits<int>::max()) / 3)
        throw std::invalid_argument("local grid exceeds MPI count limit");
    return p;
}

std::size_t GridPartition::local_count() const {
    return (x1 - x0) * (y1 - y0) * plan.shape[2];
}

std::size_t GridPartition::global_id(std::size_t local) const {
    if (local >= local_count()) throw std::out_of_range("local cell index");
    const auto lx = x1 - x0, ly = y1 - y0;
    const auto x = x0 + local % lx;
    const auto y = y0 + (local / lx) % ly;
    const auto z = local / (lx * ly);
    return x + plan.shape[0] * (y + plan.shape[1] * z);
}
} // namespace fullmag::fdm::distributed
