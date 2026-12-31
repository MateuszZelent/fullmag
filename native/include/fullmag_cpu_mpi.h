#pragma once

#include <stdint.h>

// Internal worker ABI. All ranks call open and close on the initialization
// thread, in the same order. No process may dispatch a second simultaneous solve.
#ifdef __cplusplus
extern "C" {
#endif

typedef uint64_t fullmag_cpu_mpi_handle;

typedef struct {
    uint32_t version;
    uint32_t expected_world_size; // 1 is legal only for explicit single-rank tests.
} fullmag_cpu_mpi_desc_v1;

typedef struct {
    int rank;
    int size;
    int thread_level;
    int owns_mpi;
} fullmag_cpu_mpi_info_v1;

enum fullmag_cpu_mpi_status {
    FULLMAG_MPI_OK = 0,
    FULLMAG_MPI_INVALID = 1,
    FULLMAG_MPI_THREAD = 2,
    FULLMAG_MPI_BUSY = 3,
    FULLMAG_MPI_FINALIZED = 4,
    FULLMAG_MPI_ERROR = 5
};

int fullmag_cpu_mpi_open_v1(const fullmag_cpu_mpi_desc_v1 *desc,
                            fullmag_cpu_mpi_handle *handle, fullmag_cpu_mpi_info_v1 *info);
int fullmag_cpu_mpi_close_v1(fullmag_cpu_mpi_handle handle);

#ifdef __cplusplus
}
#include <mpi.h>

namespace fullmag::mpi {
// Borrowed native communicator. It is valid only on the owning thread until
// close. Solver objects must be destroyed before the session is closed.
MPI_Comm communicator(fullmag_cpu_mpi_handle handle);
}
#endif
