#include "fullmag_cpu_mpi.h"
#include "fullmag_mpi_consensus.hpp"

#include <cstdio>
#include <cstdlib>
#include <cstring>
#include <thread>
#if defined(__linux__)
#include <sched.h>
#include <unistd.h>
#endif

namespace {
void require(bool ok) {
    if (!ok) {
        MPI_Abort(MPI_COMM_WORLD, 4);
        std::abort();
    }
}

bool exercise(fullmag_cpu_mpi_handle handle, const fullmag_cpu_mpi_info_v1 &info) {
    using fullmag::mpi::all_ok;
    MPI_Comm comm = fullmag::mpi::communicator(handle);
    require(comm != MPI_COMM_NULL);
    int relation = MPI_UNEQUAL;
    require(MPI_Comm_compare(comm, MPI_COMM_WORLD, &relation) == MPI_SUCCESS);
    const int rank = info.rank, size = info.size;
    bool ok = relation == MPI_CONGRUENT && info.thread_level >= MPI_THREAD_FUNNELED;
    int sum = 0, received = -1;
    const int next = (rank + 1) % size, prev = (rank + size - 1) % size;
    require(MPI_Allreduce(&rank, &sum, 1, MPI_INT, MPI_SUM, comm) == MPI_SUCCESS);
    require(MPI_Sendrecv(&rank, 1, MPI_INT, next, 17, &received, 1, MPI_INT,
                         prev, 17, comm, MPI_STATUS_IGNORE) == MPI_SUCCESS);
    ok = ok && sum == size * (size - 1) / 2 && received == prev;
    for (int rejected = 0; rejected < size; ++rejected) {
        const auto result = fullmag::mpi::agree_phase(comm, rank != rejected);
        ok = ok && !result.ok && result.first_failed_rank == rejected;
    }
    MPI_Comm group = MPI_COMM_NULL;
    require(MPI_Comm_split(comm, rank % 2, rank, &group) == MPI_SUCCESS);
    const bool local = all_ok(group, rank != 0);
    ok = ok && local == (rank % 2 != 0);
    require(MPI_Comm_free(&group) == MPI_SUCCESS);
    bool wrong_thread = false;
    std::thread other([&] {
        wrong_thread = fullmag::mpi::communicator(handle) == MPI_COMM_NULL &&
            fullmag_cpu_mpi_close_v1(handle) == FULLMAG_MPI_THREAD;
    });
    other.join();
    // Reject a bad handle on one rank without releasing any communicator.
    require(fullmag_cpu_mpi_close_v1(rank ? handle : 0) == FULLMAG_MPI_INVALID);
    char host[MPI_MAX_PROCESSOR_NAME + 1] = {}, library[MPI_MAX_LIBRARY_VERSION_STRING + 1] = {};
    int nhost = 0, nlib = 0;
    require(MPI_Get_processor_name(host, &nhost) == MPI_SUCCESS);
    require(MPI_Get_library_version(library, &nlib) == MPI_SUCCESS);
    int pid = -1, cpus = -1;
#if defined(__linux__)
    pid = static_cast<int>(getpid());
    cpu_set_t mask;
    if (sched_getaffinity(0, sizeof(mask), &mask) == 0) cpus = CPU_COUNT(&mask);
    ok = ok && cpus > 0;
#endif
    std::printf("rank=%d size=%d sum=%d pid=%d host=%.*s cpus=%d thread=%d mpi=%.*s\n",
                rank, size, sum, pid, nhost, host, cpus, info.thread_level, nlib, library);
    return all_ok(comm, ok && wrong_thread && nhost > 0 && nlib > 0);
}
} // namespace

int main(int argc, char **argv) {
    if (argc != 3 || std::strlen(argv[1]) != 1 || argv[1][0] < '1' || argv[1][0] > '4') return 2;
    const int expected = argv[1][0] - '0';
    const bool external = std::strcmp(argv[2], "external") == 0;
    const bool singleton = std::strcmp(argv[2], "reject-singleton") == 0;
    if (!external && !singleton && std::strcmp(argv[2], "owned") != 0) return 2;
    fullmag_cpu_mpi_desc_v1 desc{1, static_cast<uint32_t>(expected)};
    fullmag_cpu_mpi_handle handle = 0;
    fullmag_cpu_mpi_info_v1 info{};
    if (external) {
        int provided = 0, rank = -1;
        if (MPI_Init_thread(&argc, &argv, MPI_THREAD_FUNNELED, &provided) != MPI_SUCCESS) return 3;
        require(MPI_Comm_rank(MPI_COMM_WORLD, &rank) == MPI_SUCCESS);
        const fullmag_cpu_mpi_desc_v1 bad{rank ? 1u : 0u, desc.expected_world_size};
        require(fullmag_cpu_mpi_open_v1(&bad, &handle, &info) == FULLMAG_MPI_INVALID && !handle);
    }
    int finalized = -1;
    const int opened = fullmag_cpu_mpi_open_v1(&desc, &handle, &info);
    if (singleton) {
        return opened == FULLMAG_MPI_INVALID && !handle &&
            MPI_Finalized(&finalized) == MPI_SUCCESS && finalized ? 0 : 1;
    }
    if (opened != FULLMAG_MPI_OK) return 3;
    require(info.owns_mpi == !external && info.size == expected);
    fullmag_cpu_mpi_handle other = 0;
    require(fullmag_cpu_mpi_open_v1(&desc, &other, &info) == FULLMAG_MPI_BUSY);
    bool ok = exercise(handle, info);
    if (fullmag_cpu_mpi_close_v1(handle) != FULLMAG_MPI_OK ||
        fullmag::mpi::communicator(handle) != MPI_COMM_NULL ||
        MPI_Finalized(&finalized) != MPI_SUCCESS || finalized != !external) return 5;
    if (external) {
        require(fullmag_cpu_mpi_open_v1(&desc, &other, &info) == FULLMAG_MPI_OK);
        require(handle != other && fullmag::mpi::communicator(handle) == MPI_COMM_NULL);
        require(fullmag_cpu_mpi_close_v1(other) == FULLMAG_MPI_OK);
        if (MPI_Finalize() != MPI_SUCCESS) return 6;
    }
    if (fullmag_cpu_mpi_open_v1(&desc, &handle, &info) != FULLMAG_MPI_FINALIZED) return 7;
    return ok ? 0 : 1;
}
