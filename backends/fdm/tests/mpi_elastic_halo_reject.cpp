#include "../cpu/elastodynamics/elastodynamics_cpu.hpp"

#include <mpi.h>
#include <cstdio>
#include <string>
#include <thread>

int main(int argc, char** argv) {
    int provided = MPI_THREAD_SINGLE;
    if (MPI_Init_thread(&argc, &argv, MPI_THREAD_FUNNELED, &provided) != MPI_SUCCESS) return 2;
    int rank = -1, size = 0;
    MPI_Comm_rank(MPI_COMM_WORLD, &rank);
    MPI_Comm_size(MPI_COMM_WORLD, &size);
    MPI_Comm_set_errhandler(MPI_COMM_WORLD, MPI_ERRORS_RETURN);
    bool ok = provided >= MPI_THREAD_FUNNELED;
    const uint8_t periodic[3] = {0, 0, 0};
    const bool wrong_thread = argc > 1 && std::string(argv[1]) == "wrong_thread_reject";
    if (ok && wrong_thread) {
        bool accepted = true;
        std::thread t([&] {
            fullmag::fdm::cpu::MpiCartesianColumnHalo halo;
            std::string error;
            accepted = halo.init(8, 8, 1, periodic, 1, error);
        });
        t.join();
        ok = !accepted;
    } else if (ok) {
        // With two ranks MPI_Dims_create splits X. The uneven 3-cell
        // dimension yields one valid width-2 block and one invalid block.
        fullmag::fdm::cpu::MpiCartesianColumnHalo halo;
        std::string error;
        const bool accepted = halo.init(3, 3, 1, periodic, 2, error);
        ok = size > 1 && !accepted && !error.empty();
    }
    int local = ok ? 1 : 0, global = 0;
    const int rc = MPI_Allreduce(&local, &global, 1, MPI_INT, MPI_MIN, MPI_COMM_WORLD);
    if (rank == 0) std::fprintf(stderr, "FDM MPI halo reject: %s\n",
                                rc == MPI_SUCCESS && global ? "PASS" : "FAIL");
    const int final_rc = MPI_Finalize();
    return rc == MPI_SUCCESS && final_rc == MPI_SUCCESS && global ? 0 : 1;
}
