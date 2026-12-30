#include "halo.hpp"

#include <cstdlib>
#include <exception>

namespace fullmag::fdm::distributed::detail {
static_assert(sizeof(Vec3) == 3 * sizeof(double), "MPI halo requires packed vectors");
namespace {
// MPI transport errors may leave peers in outstanding operations. Continuing
// with collectives or trying to reuse the communicator is unsafe.
void checked(MPI_Comm comm, int rc) {
    if (rc != MPI_SUCCESS) {
        MPI_Abort(comm, rc);
        std::abort();
    }
}
}

bool prepare_halo(const GridPartition& p, const std::vector<Vec3>& values, Halo& h) noexcept {
    const std::size_t nx = p.x1 - p.x0, ny = p.y1 - p.y0, nz = p.plan.shape[2];
    const bool present[4] = {p.cx > 0, p.cx + 1 < p.px, p.cy > 0, p.cy + 1 < p.py};
    try {
        for (int d = 0; d < 4; ++d) {
            if (!present[d]) continue;
            const std::size_t width = d < 2 ? ny : nx;
            h.send[d].resize(width * nz);
            h.recv[d].resize(width * nz);
            for (std::size_t z = 0; z < nz; ++z) for (std::size_t k = 0; k < width; ++k) {
                const std::size_t x = d == 0 ? 0 : d == 1 ? nx - 1 : k;
                const std::size_t y = d == 2 ? 0 : d == 3 ? ny - 1 : k;
                h.send[d][z * width + k] = values[x + nx * (y + ny * z)];
            }
        }
        return true;
    } catch (const std::exception&) {
        return false;
    }
}

void begin_halo(const GridPartition& p, const std::vector<Vec3>&,
                MPI_Comm comm, int tag, Halo& h) {
    const int peers[4] = {p.cx ? p.rank - 1 : MPI_PROC_NULL,
        p.cx + 1 < p.px ? p.rank + 1 : MPI_PROC_NULL,
        p.cy ? p.rank - p.px : MPI_PROC_NULL,
        p.cy + 1 < p.py ? p.rank + p.px : MPI_PROC_NULL};
    for (int d = 0; d < 4; ++d) {
        if (peers[d] == MPI_PROC_NULL) continue;
        const int count = static_cast<int>(3 * h.send[d].size());
        checked(comm, MPI_Irecv(h.recv[d][0].data(), count, MPI_DOUBLE,
                               peers[d], tag + (d ^ 1), comm, &h.requests[h.nrequests++]));
        checked(comm, MPI_Isend(h.send[d][0].data(), count, MPI_DOUBLE,
                               peers[d], tag + d, comm, &h.requests[h.nrequests++]));
        h.sent_bytes += static_cast<std::size_t>(count) * sizeof(double);
    }
}

void finish_halo(MPI_Comm comm, Halo& h) {
    if (h.nrequests)
        checked(comm, MPI_Waitall(h.nrequests, h.requests.data(), MPI_STATUSES_IGNORE));
    h.nrequests = 0;
}
} // namespace fullmag::fdm::distributed::detail
