#pragma once

/*
 * Shared MPI initialization for native FEM Hypre solve paths.
 *
 * Guarantees MPI_THREAD_FUNNELED and provides a serial communicator for
 * HypreParMatrix wrapping.  All Hypre call sites must use these helpers
 * instead of hand-rolling MPI_Init or using MPI_COMM_WORLD.
 */

#include <mutex>

namespace fullmag::fem {

/// Shared mutex serializing pre-MPI environment configuration and MPI_Init_thread.
inline std::mutex &mpi_lifecycle_mutex() {
    static std::mutex mutex;
    return mutex;
}

} // namespace fullmag::fem

#if FULLMAG_HAS_MFEM_STACK
#include <mfem.hpp>

#ifdef MFEM_USE_MPI

#include <cassert>
#include <cstdlib>

namespace fullmag::fem {

/// Ensure MPI is initialized exactly once with MPI_THREAD_FUNNELED and finalized cleanly at exit.
inline void ensure_mpi_initialized() {
    std::lock_guard<std::mutex> lock(mpi_lifecycle_mutex());
    int initialized = 0;
    MPI_Initialized(&initialized);
    if (!initialized) {
        int provided = 0;
        MPI_Init_thread(nullptr, nullptr, MPI_THREAD_FUNNELED, &provided);
        std::atexit([]() {
            int init = 0;
            int fin = 0;
            MPI_Initialized(&init);
            MPI_Finalized(&fin);
            if (init && !fin) {
                MPI_Finalize();
            }
        });
    }
}

/// Return a serial communicator for Hypre wrapping.
///
/// Fullmag native FEM is a serial solver that wraps MFEM serial
/// SparseMatrix into HypreParMatrix for access to Hypre solvers.
/// Using MPI_COMM_WORLD is undefined when comm_size > 1 because
/// the row_starts = {0, N} partitioning assumes a single rank.
/// MPI_COMM_SELF is always correct for this serial wrapping.
inline MPI_Comm fullmag_serial_comm() {
    return MPI_COMM_SELF;
}

} // namespace fullmag::fem

#endif // MFEM_USE_MPI
#endif // FULLMAG_HAS_MFEM_STACK
