#include "solve.hpp"
#include "model_io.hpp"
#include "fullmag_cpu_mpi.h"
#include "fullmag_mpi_consensus.hpp"

#include <sys/resource.h>
#include <cmath>
#include <cstdlib>
#include <string_view>
#include <fstream>
#include <filesystem>
#include <iomanip>
#include <iostream>
#include <limits>
#include <sstream>

namespace {
using namespace fullmag::mpi::solve;

constexpr std::uint32_t max_ranks = 15;

constexpr std::uint32_t rank_count(std::string_view text) {
    if (text.empty() || text.size() > 2 || text.front() == '0') return 0;
    std::uint32_t n = 0;
    for (char c : text) {
        if (c < '0' || c > '9') return 0;
        n = n * 10 + static_cast<unsigned>(c - '0');
    }
    return n <= max_ranks ? n : 0;
}
static_assert(rank_count("5") == 5 && rank_count("10") == 10 && rank_count("15") == 15);
static_assert(!rank_count("05") && !rank_count("+5") && !rank_count("0") &&
              !rank_count("5x") && !rank_count("16") && !rank_count("100"));

void check(MPI_Comm comm, int code) {
    if (code != MPI_SUCCESS) {
        MPI_Abort(comm, code);
        std::abort();
    }
}

bool read_model(MPI_Comm comm, int rank, Input &in, bool &fem) {
    // All workers, including the coordinator, consume the same bounded packet.
    std::array<char, 4096> buf{};
    int count = 0;
    if (rank == 0) {
        std::ifstream source("input.txt", std::ios::binary);
        source.read(buf.data(), buf.size());
        if (source.eof() && !source.bad()) count = static_cast<int>(source.gcount());
    }
    check(comm, MPI_Bcast(&count, 1, MPI_INT, 0, comm));
    if (!count) return false;
    check(comm, MPI_Bcast(buf.data(), count, MPI_CHAR, 0, comm));
    std::istringstream packet(std::string(buf.data(), count));
    std::string version, engine, extra;
    if (!(packet >> version >> engine) || (engine != "fdm" && engine != "fem")) return false;
    fem = engine == "fem";
    if (version == "fullmag.cpu_mpi.box.v1") {
        int cells = 1;
        for (auto &n : in.cells) {
            if (!(packet >> n) || n < 1 || n > 512) return false;
            cells *= n;
        }
        if (cells > (fem ? 131072 : 1048576)) return false;
        for (auto &h : in.spacing)
            if (!(packet >> h) || !(h >= 1e-12 && h <= 1e-3)) return false;
        if (!(packet >> in.steps >> in.dt >> in.ms >> in.exchange >> in.alpha >> in.gamma0)
            || in.steps < 1 || in.steps > 100000 || !(in.dt >= 1e-21 && in.dt <= 1e-9)
            || !(in.ms > 0 && in.ms <= 1e8) || !(in.exchange >= 0 && in.exchange <= 1e-6)
            || !(in.alpha >= 0 && in.alpha <= 10) || !(in.gamma0 > 0 && in.gamma0 <= 1e9))
            return false;
        for (auto &m : in.m0) if (!(packet >> m)) return false;
        const auto norm = std::hypot(in.m0[0], in.m0[1], in.m0[2]);
        if (!(std::abs(norm - 1) <= 1e-10)) return false;
        for (auto &m : in.m0) m /= norm;
        for (auto &h : in.field) if (!(packet >> h) || !(std::abs(h) <= 1e9)) return false;
        return (packet >> in.demag) && !(packet >> extra);
    }
    if (version != "fullmag.cpu_mpi.model.v2") return false;
    std::string method;
    int demag = -1;
    if (!(packet >> method) || (method != "rk4" && method != "rk45")) return false;
    in.spatial = true;
    in.adaptive = method == "rk45";
    std::uint64_t cells = 1;
    for (auto &n : in.cells) {
        if (!(packet >> n) || n < 0 || n > 512) return false;
        cells *= static_cast<std::uint64_t>(n);
    }
    for (auto &h : in.spacing) if (!(packet >> h) || !std::isfinite(h)) return false;
    if (!(packet >> in.steps >> in.dt >> in.alpha >> in.gamma0)) return false;
    for (auto &h : in.field) if (!(packet >> h) || !(std::abs(h) <= 1e9)) return false;
    if (!(packet >> demag >> in.atol >> in.rtol >> in.dt_min >> in.dt_max >>
          in.safety >> in.growth_limit >> in.shrink_limit >> in.vertices >> in.tets) ||
        (packet >> extra) || (demag != 0 && demag != 1) ||
        in.steps < 1 || in.steps > 100000 || !(in.dt >= 1e-21 && in.dt <= 1e-9) ||
        !(in.alpha >= 0 && in.alpha <= 10) || !(in.gamma0 > 0 && in.gamma0 <= 1e9))
        return false;
    in.demag = demag != 0;
    if (fem) {
        if (cells != 0 || in.cells != std::array<int,3>{0,0,0} ||
            in.spacing != std::array<double,3>{0,0,0} || in.vertices < 4 ||
            in.vertices > 100000 || !in.tets || in.tets > 200000) return false;
    } else {
        if (!cells || cells > 1048576 || in.vertices || in.tets) return false;
        for (double h : in.spacing) if (!(h >= 1e-12 && h <= 1e-3)) return false;
    }
    const std::array<double, 7> controls{in.atol, in.rtol, in.dt_min, in.dt_max,
                                         in.safety, in.growth_limit, in.shrink_limit};
    for (double v : controls) if (!std::isfinite(v)) return false;
    if (in.adaptive) {
        if (in.atol < 0 || in.rtol < 0 || !(in.atol > 0 || in.rtol > 0) ||
            !(in.dt_min > 0 && in.dt_max >= in.dt_min && in.dt >= in.dt_min) ||
            !(in.safety > 0 && in.safety <= 1) || !(in.growth_limit > 1) ||
            !(in.shrink_limit > 0 && in.shrink_limit < 1)) return false;
    } else {
        for (double v : controls) if (v != 0) return false;
    }
    // Every rank checks the length of the shared file before reading its records.
    const std::uint64_t bytes = fem ? in.vertices * 48 + in.tets * 48 : cells * 40;
    std::error_code ec;
    return std::filesystem::file_size("model.bin", ec) == bytes && !ec;

}

bool write_field(int rank, const Output &out) {
    static_assert(sizeof(double) == 8 && std::numeric_limits<double>::is_iec559);
    const std::uint16_t endian = 1;
    if (*reinterpret_cast<const unsigned char*>(&endian) != 1) return false;
    std::ofstream shard("field-" + std::to_string(rank) + ".bin", std::ios::binary);
    for (const auto &p : out.points) {
        shard.write(reinterpret_cast<const char*>(&p.id), sizeof(p.id));
        shard.write(reinterpret_cast<const char*>(p.m.data()), 3 * sizeof(double));
    }
    shard.close();
    return shard.good();
}

bool write_summary(int size, const Output &out, const double *seconds, const long *rss) {
    std::ofstream trajectory("trajectory.csv"), resources("resources.csv");
    trajectory << std::setprecision(17)
               << "time_s,exchange_j,zeeman_j,demag_j,max_torque,max_unit_error,mx,my,mz\n";
    for (const auto &s : out.samples) {
        trajectory << s.time << ',' << s.exchange << ',' << s.zeeman << ',' << s.demag << ','
                   << s.max_torque << ',' << s.max_unit_error << ',' << s.mean[0] << ','
                   << s.mean[1] << ',' << s.mean[2] << '\n';
    }
    resources << std::setprecision(17) << "rank,solve_seconds,peak_rss_kib\n";
    for (int i = 0; i < size; ++i) resources << i << ',' << seconds[i] << ',' << rss[i] << '\n';
    trajectory.close();
    resources.close();
    return trajectory.good() && resources.good();
}

bool run(MPI_Comm comm, int rank, int size) {
    Input input{};
    Output out{};
    bool fem{};
    std::string error;
    if (!fullmag::mpi::all_ok(comm, read_model(comm, rank, input, fem))) {
        if (rank == 0) std::cerr << "invalid CPU MPI box input\n";
        return false;
    }
    const bool solved = (fem ? solve_fem : solve_fdm)(comm, input, out, error);
    if (!fullmag::mpi::all_ok(comm, solved)) {
        if (!error.empty()) std::cerr << "rank " << rank << ": " << error << '\n';
        return false;
    }
    rusage usage{};
    if (!fullmag::mpi::all_ok(comm, out.samples.size() == static_cast<std::size_t>(input.steps)
        && std::isfinite(out.seconds) && out.seconds > 0 && write_field(rank, out)
        && getrusage(RUSAGE_SELF, &usage) == 0 && usage.ru_maxrss > 0)) return false;
    std::array<long, max_ranks> rss{};
    std::array<double, max_ranks> seconds{};
    check(comm, MPI_Gather(&usage.ru_maxrss, 1, MPI_LONG, rss.data(), 1, MPI_LONG, 0, comm));
    check(comm, MPI_Gather(&out.seconds, 1, MPI_DOUBLE, seconds.data(), 1, MPI_DOUBLE, 0, comm));
    return fullmag::mpi::all_ok(comm, rank != 0 || write_summary(size, out, seconds.data(), rss.data()));
}
} // namespace

int main(int argc, char **argv) {
    const auto expected = argc == 2 ? rank_count(argv[1]) : 0;
    if (!expected) return 2;
    const fullmag_cpu_mpi_desc_v1 descriptor{1, expected};
    fullmag_cpu_mpi_handle handle{};
    fullmag_cpu_mpi_info_v1 info{};
    if (fullmag_cpu_mpi_open_v1(&descriptor, &handle, &info) != FULLMAG_MPI_OK) return 3;
    const MPI_Comm comm = fullmag::mpi::communicator(handle);
    bool ok = false;
    try {
        ok = run(comm, info.rank, info.size);
    } catch (...) {
        // Other ranks may already be inside an operator collective.
        MPI_Abort(comm, 4);
        std::abort();
    }
    return fullmag_cpu_mpi_close_v1(handle) == FULLMAG_MPI_OK && ok ? 0 : 4;
}
