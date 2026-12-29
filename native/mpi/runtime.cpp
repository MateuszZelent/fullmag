#include "fullmag_cpu_mpi.h"
#include "fullmag_mpi_consensus.hpp"

#include <mutex>
#include <thread>

#if defined(__linux__)
#include <sys/syscall.h>
#include <unistd.h>
#endif

namespace {
struct Session {
    std::mutex lock;
    std::thread::id thread;
    fullmag_cpu_mpi_handle sequence = 0;
    MPI_Comm comm = MPI_COMM_NULL;
    bool owns_mpi = false;
};
Session session;

bool worker_main_thread() {
#if defined(__linux__)
    // Reject Rayon/OpenMP/helper threads before touching a FUNNELED runtime.
    return ::syscall(SYS_gettid) == ::getpid();
#else
    return true; // MPI_Is_thread_main is also checked after initialization.
#endif
}

void check_collective(int code) {
    if (code != MPI_SUCCESS) {
        MPI_Abort(MPI_COMM_WORLD, code);
        std::abort();
    }
}

int finish(bool owned, int status) {
    if (owned && MPI_Finalize() != MPI_SUCCESS) return FULLMAG_MPI_ERROR;
    return status;
}
} // namespace

extern "C" int fullmag_cpu_mpi_open_v1(const fullmag_cpu_mpi_desc_v1 *desc,
                                       fullmag_cpu_mpi_handle *handle, fullmag_cpu_mpi_info_v1 *info) {
    if (!worker_main_thread()) return FULLMAG_MPI_THREAD;
    std::lock_guard<std::mutex> guard(session.lock);
    if (session.comm != MPI_COMM_NULL) return FULLMAG_MPI_BUSY;
    if (handle) *handle = 0;
    if (info) *info = {};
    int initialized = 0, finalized = 0;
    if (MPI_Finalized(&finalized) != MPI_SUCCESS) return FULLMAG_MPI_ERROR;
    if (finalized) return FULLMAG_MPI_FINALIZED;
    if (MPI_Initialized(&initialized) != MPI_SUCCESS) return FULLMAG_MPI_ERROR;
    int provided = MPI_THREAD_SINGLE;
    const bool owned = !initialized;
    if (owned && MPI_Init_thread(nullptr, nullptr, MPI_THREAD_FUNNELED, &provided) != MPI_SUCCESS)
        return FULLMAG_MPI_ERROR;
    int main_thread = 0, queried = MPI_THREAD_SINGLE;
    if (MPI_Is_thread_main(&main_thread) != MPI_SUCCESS || !main_thread)
        return finish(owned, FULLMAG_MPI_THREAD);
    // Even ranks that reject the descriptor participate in the same admission.
    // SINGLE is sufficient to reject collectively on this sole calling thread.
    const bool threading = MPI_Query_thread(&queried) == MPI_SUCCESS &&
        queried >= MPI_THREAD_FUNNELED && (!owned || provided == queried);
    if (!fullmag::mpi::all_ok(MPI_COMM_WORLD, threading))
        return finish(owned, FULLMAG_MPI_THREAD);
    int rank = -1, size = 0;
    const bool valid = MPI_Comm_rank(MPI_COMM_WORLD, &rank) == MPI_SUCCESS &&
        MPI_Comm_size(MPI_COMM_WORLD, &size) == MPI_SUCCESS && size > 0 &&
        desc && desc->version == 1 && desc->expected_world_size == static_cast<uint32_t>(size) &&
        handle && info && session.sequence < UINT64_MAX;
    if (!fullmag::mpi::all_ok(MPI_COMM_WORLD, valid))
        return finish(owned, FULLMAG_MPI_INVALID);

    check_collective(MPI_Comm_dup(MPI_COMM_WORLD, &session.comm));
    check_collective(MPI_Comm_set_errhandler(session.comm, MPI_ERRORS_RETURN));
    session.thread = std::this_thread::get_id();
    session.owns_mpi = owned;
    *handle = ++session.sequence;
    *info = {rank, size, queried, owned ? 1 : 0};
    return FULLMAG_MPI_OK;
}

namespace fullmag::mpi {
MPI_Comm communicator(fullmag_cpu_mpi_handle handle) {
    if (!worker_main_thread()) return MPI_COMM_NULL;
    std::lock_guard<std::mutex> guard(session.lock);
    if (!handle || session.sequence != handle || session.thread != std::this_thread::get_id())
        return MPI_COMM_NULL;
    return session.comm;
}
} // namespace fullmag::mpi

extern "C" int fullmag_cpu_mpi_close_v1(fullmag_cpu_mpi_handle handle) {
    if (!worker_main_thread()) return FULLMAG_MPI_THREAD;
    std::lock_guard<std::mutex> guard(session.lock);
    if (session.comm == MPI_COMM_NULL) return FULLMAG_MPI_INVALID;
    if (session.thread != std::this_thread::get_id()) return FULLMAG_MPI_THREAD;
    int finalized = 0;
    if (MPI_Finalized(&finalized) != MPI_SUCCESS) return FULLMAG_MPI_ERROR;
    if (finalized) return FULLMAG_MPI_FINALIZED;
    if (!fullmag::mpi::all_ok(session.comm, handle == session.sequence))
        return FULLMAG_MPI_INVALID;
    check_collective(MPI_Comm_free(&session.comm));
    session.thread = {};
    return finish(session.owns_mpi, FULLMAG_MPI_OK);
}
