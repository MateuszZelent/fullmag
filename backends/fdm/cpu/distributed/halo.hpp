#pragma once
#include "exchange.hpp"
#include <array>

namespace fullmag::fdm::distributed::detail {
// Directions are west, east, south, north. Neighboring Cartesian blocks share
// the same face length even for uneven decompositions.
struct Halo {
    std::array<std::vector<Vec3>, 4> send, recv;
    std::array<MPI_Request, 8> requests{};
    int nrequests = 0;
    std::size_t sent_bytes = 0;
};

bool prepare_halo(const GridPartition& p, const std::vector<Vec3>& values, Halo& halo) noexcept;
void begin_halo(const GridPartition& p, const std::vector<Vec3>& values,
                MPI_Comm comm, int tag, Halo& halo);
void finish_halo(MPI_Comm comm, Halo& halo);
} // namespace fullmag::fdm::distributed::detail
