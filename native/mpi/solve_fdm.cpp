#include "solve.hpp"
#include "exchange.hpp"
#include "demag_fft.hpp"
#include "llg.hpp"
#include "fullmag_mpi_consensus.hpp"

#include <algorithm>
#include <array>
#include <cmath>
#include <cstdlib>
#include <exception>
#include <optional>
#include <utility>
#include <vector>

namespace fullmag::mpi::solve {
namespace {
namespace fdm = fullmag::fdm::distributed;

void checked(MPI_Comm comm, int status) {
    if (status != MPI_SUCCESS) {
        MPI_Abort(comm, status);
        std::abort();
    }
}

bool same_input(MPI_Comm comm, const Input& input) {
    const std::array<int, 5> integers{input.cells[0], input.cells[1], input.cells[2],
                                      input.steps, input.demag ? 1 : 0};
    std::array<int, 5> int_min{}, int_max{};
    checked(comm, MPI_Allreduce(integers.data(), int_min.data(), 5, MPI_INT, MPI_MIN, comm));
    checked(comm, MPI_Allreduce(integers.data(), int_max.data(), 5, MPI_INT, MPI_MAX, comm));
    const std::array<double, 14> values{
        input.spacing[0], input.spacing[1], input.spacing[2],
        input.dt, input.ms, input.exchange, input.alpha, input.gamma0,
        input.m0[0], input.m0[1], input.m0[2], input.field[0], input.field[1], input.field[2]};
    bool valid = int_min == int_max && input.steps > 0;
    for (int n : input.cells) valid = valid && n > 0;
    for (double x : values) valid = valid && std::isfinite(x);
    valid = valid && input.dt > 0 && input.ms > 0 && input.exchange >= 0 &&
        input.alpha >= 0 && input.gamma0 > 0 &&
        std::isfinite(input.alpha * input.alpha) &&
        std::isfinite(input.dt * static_cast<double>(input.steps)) &&
        std::abs(std::hypot(input.m0[0], input.m0[1], input.m0[2]) - 1.0) <= 1e-10;
    for (double h : input.spacing) valid = valid && h > 0;
    if (!fullmag::mpi::all_ok(comm, valid)) return false;
    std::array<double, 14> lo{}, hi{};
    checked(comm, MPI_Allreduce(values.data(), lo.data(), 14, MPI_DOUBLE, MPI_MIN, comm));
    checked(comm, MPI_Allreduce(values.data(), hi.data(), 14, MPI_DOUBLE, MPI_MAX, comm));
    return lo == hi;
}
} // namespace

bool solve_fdm(MPI_Comm comm, const Input& input, Output& out, std::string& error) {
    if (!same_input(comm, input)) {
        error = "Invalid or inconsistent FDM input across MPI ranks";
        return false;
    }
    int rank = -1, size = 0;
    checked(comm, MPI_Comm_rank(comm, &rank));
    checked(comm, MPI_Comm_size(comm, &size));

    fdm::GridPartition part{};
    bool ok = true;
    try {
        const fdm::GridPlan plan{{static_cast<std::size_t>(input.cells[0]),
                                  static_cast<std::size_t>(input.cells[1]),
                                  static_cast<std::size_t>(input.cells[2])}, input.spacing};
        part = fdm::build_grid_partition(plan, rank, size);
    } catch (const std::exception&) {
        ok = false;
    }
    if (!fullmag::mpi::all_ok(comm, ok)) {
        error = "FDM grid cannot be partitioned within MPI count limits";
        return false;
    }

    Output result{};
    std::vector<fdm::CellMaterial> material;
    std::vector<fdm::Vec3> state;
    try {
        const auto n = part.local_count();
        material.assign(n, fdm::CellMaterial{input.exchange, input.ms, true});
        state.assign(n, input.m0);
        result.samples.resize(static_cast<std::size_t>(input.steps));
        result.points.resize(n);
    } catch (const std::exception&) {
        ok = false;
    }
    if (!fullmag::mpi::all_ok(comm, ok)) {
        error = "Cannot allocate FDM state or output on an MPI rank";
        return false;
    }

    // Both constructors agree on failure before entering subsequent collectives.
    try {
        fdm::ExchangeOperator exchange(part, material, comm);
        std::optional<fdm::DemagOperator> demag;
        if (input.demag) demag.emplace(exchange);
        fdm::LlgStepper stepper(exchange, demag ? &*demag : nullptr);
        if (!stepper.prepare()) {
            error = "Cannot prepare FDM LLG on an MPI rank";
            return false;
        }
        const fdm::LlgParameters params{input.alpha, input.gamma0, input.field, true};
        double time = 0.0;
        checked(comm, MPI_Barrier(comm));
        const double start = MPI_Wtime();
        for (int step = 0; step < input.steps; ++step) {
            fdm::LlgMetrics metrics{};
            if (stepper.rk4(state, time, input.dt, params, metrics) != fdm::StepResult::accepted) {
                error = "FDM RK4 step failed collectively";
                return false;
            }
            std::array<double, 3> local{}, global{};
            for (const auto& m : state)
                for (int c = 0; c < 3; ++c) local[c] += m[c];
            checked(comm, MPI_Allreduce(local.data(), global.data(), 3, MPI_DOUBLE, MPI_SUM, comm));
            auto& sample = result.samples[static_cast<std::size_t>(step)];
            sample.time = time;
            sample.exchange = metrics.exchange_energy;
            sample.zeeman = metrics.zeeman_energy;
            sample.demag = metrics.demag_energy;
            sample.max_torque = metrics.max_torque;
            sample.max_unit_error = metrics.max_unit_error;
            const double n = static_cast<double>(part.plan.shape[0]) *
                             static_cast<double>(part.plan.shape[1]) *
                             static_cast<double>(part.plan.shape[2]);
            for (int c = 0; c < 3; ++c) sample.mean[c] = global[c] / n;
        }
        result.seconds = MPI_Wtime() - start;
        for (std::size_t i = 0; i < state.size(); ++i)
            result.points[i] = Point{static_cast<std::uint64_t>(part.global_id(i)), state[i]};
    } catch (const std::exception& e) {
        error = e.what();
        return false;
    }
    out = std::move(result);
    error.clear();
    return true;
}
} // namespace fullmag::mpi::solve
