#pragma once

#include <mpi.h>

#include <cstdlib>
#include <limits>

namespace fullmag::mpi {

struct PhaseStatus {
    bool ok;
    // Rank in the supplied communicator, or -1 on success.
    int first_failed_rank;
};

// Call from the MPI initialization thread on every participant, even when local
// preparation failed. A collective error cannot be repaired by another collective.
inline PhaseStatus agree_phase(MPI_Comm comm, bool local_ok) noexcept {
    constexpr int none = std::numeric_limits<int>::max();
    int rank = -1;
    if (MPI_Comm_rank(comm, &rank) != MPI_SUCCESS) {
        MPI_Abort(comm, MPI_ERR_COMM);
        std::abort();
    }
    const int rejected = local_ok ? none : rank;
    int first = none;
    const int status = MPI_Allreduce(&rejected, &first, 1, MPI_INT, MPI_MIN, comm);
    if (status != MPI_SUCCESS) {
        MPI_Abort(comm, status);
        std::abort();
    }
    return {first == none, first == none ? -1 : first};
}

inline bool all_ok(MPI_Comm comm, bool local_ok) noexcept {
    return agree_phase(comm, local_ok).ok;
}

} // namespace fullmag::mpi
