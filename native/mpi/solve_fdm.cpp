#include "solve.hpp"
#include "advance.hpp"
#include "model_io.hpp"
#include "exchange.hpp"
#include "demag_fft.hpp"
#include "llg.hpp"
#include "fullmag_mpi_consensus.hpp"

#include <algorithm>
#include <array>
#include <cmath>
#include <cstdlib>
#include <exception>
#include <fstream>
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
    valid = valid && input.dt > 0 && (input.spatial || input.ms > 0) && input.exchange >= 0 &&
        input.alpha >= 0 && input.gamma0 > 0 &&
        std::isfinite(input.alpha * input.alpha) &&
        std::isfinite(input.dt * static_cast<double>(input.steps)) &&
        (input.spatial || model_io::unit(input.m0));
    for (double h : input.spacing) valid = valid && h > 0;
    if (!fullmag::mpi::all_ok(comm, valid)) return false;
    std::array<double, 14> lo{}, hi{};
    checked(comm, MPI_Allreduce(values.data(), lo.data(), 14, MPI_DOUBLE, MPI_MIN, comm));
    checked(comm, MPI_Allreduce(values.data(), hi.data(), 14, MPI_DOUBLE, MPI_MAX, comm));
    return lo == hi;
}
// Read only this rank's Cartesian rows. Air cells are retained for FFT
// ownership and have zero magnetization and zero material coefficients.
bool load_cells(const Input &in, const fdm::GridPartition &part,
                std::vector<fdm::CellMaterial> &material, std::vector<fdm::Vec3> &state,
                std::uint64_t &local_magnetic) {
    std::ifstream file("model.bin", std::ios::binary);
    if (!file) return false;
    local_magnetic = 0;
    for (std::size_t z = 0; z < part.plan.shape[2]; ++z)
        for (std::size_t y = part.y0; y < part.y1; ++y) {
            const auto first = part.x0 + part.plan.shape[0] * (y + part.plan.shape[1] * z);
            if (!model_io::seek(file, static_cast<std::uint64_t>(first) * 40)) return false;
            for (std::size_t x = part.x0; x < part.x1; ++x) {
                double a, ms;
                fdm::Vec3 m{};
                if (!model_io::real(file, a) || !model_io::real(file, ms) ||
                    !model_io::reals(file, m) || a < 0 || a > 1e-6 || ms < 0 || ms > 1e8)
                    return false;
                const bool active = ms > 0;
                if (active ? !model_io::unit(m) : (a != 0 || !model_io::zero(m))) return false;
                const auto i = (z * (part.y1 - part.y0) + y - part.y0) *
                               (part.x1 - part.x0) + x - part.x0;
                material[i] = {a, ms, active};
                if (active) {
                    const double norm = std::hypot(m[0], m[1], m[2]);
                    for (auto &v : m) v /= norm;
                    ++local_magnetic;
                }
                state[i] = m;
            }
        }
    return true;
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
    std::uint64_t magnetic_count = 0;
    try {
        const auto n = part.local_count();
        material.assign(n, fdm::CellMaterial{input.exchange, input.ms, true});
        state.assign(n, input.m0);
        magnetic_count = n;
        if (input.spatial) ok = load_cells(input, part, material, state, magnetic_count);
        result.samples.resize(static_cast<std::size_t>(input.steps));
        result.points.resize(n);
    } catch (const std::exception&) {
        ok = false;
    }
    if (!fullmag::mpi::all_ok(comm, ok)) {
        error = "Invalid spatial FDM data or allocation failure on an MPI rank";
        return false;
    }

    std::uint64_t global_magnetic = 0;
    checked(comm, MPI_Allreduce(&magnetic_count, &global_magnetic, 1, MPI_UINT64_T, MPI_SUM, comm));
    if (!global_magnetic) { error = "FDM model has no magnetic cells"; return false; }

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
        double next_dt = input.adaptive ? std::min(input.dt, input.dt_max) : input.dt;
        double previous_error = 1.0;
        bool has_previous = false;
        const fullmag::adaptive::Policy policy{4, input.dt_min, input.dt_max, input.safety,
                                               input.growth_limit, input.shrink_limit};
        checked(comm, MPI_Barrier(comm));
        const double start = MPI_Wtime();
        for (int step = 0; step < input.steps; ++step) {
            fdm::LlgMetrics metrics{};
            const auto advance = [&](double dt, bool bounded, double &suggested) {
                const auto status = input.adaptive
                    ? stepper.rk45_scaled(state, time, dt, params, policy, input.atol, input.rtol,
                                          previous_error, has_previous, metrics, bounded)
                    : stepper.rk4(state, time, dt, params, metrics);
                if (status == fdm::StepResult::failed) return Attempt::failed;
                suggested = metrics.dt_next;
                if (status == fdm::StepResult::retry) return Attempt::retry;
                if (input.adaptive) {
                    has_previous = metrics.normalized_error > 0;
                    previous_error = has_previous ? metrics.normalized_error : 1.0;
                }
                return Attempt::accepted;
            };
            if (!advance_sample(input, (step + 1) * input.dt, time, next_dt, advance, error))
                return false;
            std::array<double, 3> local{}, global{};
            for (std::size_t i = 0; i < state.size(); ++i)
                if (material[i].active)
                    for (int c = 0; c < 3; ++c) local[c] += state[i][c];
            checked(comm, MPI_Allreduce(local.data(), global.data(), 3, MPI_DOUBLE, MPI_SUM, comm));
            auto& sample = result.samples[static_cast<std::size_t>(step)];
            sample.time = time;
            sample.exchange = metrics.exchange_energy;
            sample.zeeman = metrics.zeeman_energy;
            sample.demag = metrics.demag_energy;
            sample.max_torque = metrics.max_torque;
            sample.max_unit_error = metrics.max_unit_error;
            const double n = static_cast<double>(global_magnetic);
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
