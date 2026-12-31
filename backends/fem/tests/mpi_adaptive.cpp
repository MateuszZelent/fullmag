#include "cpu/mfem/distributed/llg.hpp"
#include "fullmag_mpi_consensus.hpp"

#include <algorithm>
#include <array>
#include <cmath>
#include <limits>
#include <string>
#include <vector>

using namespace fullmag::fem::distributed;

bool run_adaptive_contract(MPI_Comm comm, bool air_rank, int mode) {
    int rank = 0, size = 0;
    MPI_Comm_rank(comm, &rank);
    MPI_Comm_size(comm, &size);
    auto mesh = mfem::Mesh::MakeCartesian3D(4, 3, 3, mfem::Element::TETRAHEDRON,
                                            1e-8, 1e-8, 1e-8);
    std::vector<int> partition(mesh.GetNE());
    std::vector<double> stiffness(mesh.GetNE(), 0.0), ms(mesh.GetNE());
    for (int e = 0; e < mesh.GetNE(); ++e) {
        auto *t = mesh.GetElementTransformation(e);
        mfem::Vector x(3);
        t->Transform(mfem::Geometries.GetCenter(mfem::Geometry::TETRAHEDRON), x);
        const bool magnetic = x[0] < 0.75e-8;
        ms[e] = magnetic ? 8e5 : 0.0;
        partition[e] = air_rank && size == 3
            ? (!magnetic ? 2 : x[0] < 0.5e-8 ? 0 : 1)
            : (x[0] < 0.5e-8 ? 0 : size-1);
    }
    ParallelSpaces spaces;
    ParallelExchange exchange;
    std::string error;
    if (!build_parallel_spaces(comm, mesh, partition, stiffness, ms, spaces, error) ||
        !exchange.initialize(comm, spaces, error)) return false;
    ParallelPoisson poisson;
    const bool with_demag = mode == 3;
    if (with_demag && !poisson.initialize(comm, spaces, error)) return false;
    std::unique_ptr<LlgStepper> stepper;
    if (with_demag) stepper = std::make_unique<LlgStepper>(exchange, poisson);
    else stepper = std::make_unique<LlgStepper>(exchange);
    if (!stepper->prepare(comm, error)) return false;
    const int n = static_cast<int>(exchange.active_true_dofs().size());
    std::array<mfem::Vector,3> state;
    for (int c = 0; c < 3; ++c) {
        state[c].SetSize(n);
        state[c] = c == 0 ? 1.0 : 0.0;
    }
    const auto original = state;
    const LlgPolicy llg{0.0, 2.211e5, {0.0, 0.0, 1e4}, true};
    AdaptiveLlgPolicy policy{{4, 1e-18, 1e-9, 0.9, 3.0, 0.2},
                             mode == 1 ? 1e-13 : 1e-4, 0.0, 0.0, 0.0};
    AdaptiveHistory history;
    LlgMetrics metrics;
    double time = 0.0, dt = with_demag ? 1e-15 : 1e-10;
    auto unchanged = [&]() {
        bool ok = time == 0.0 && !history.has_previous && history.previous_error == 1.0;
        for (int c = 0; c < 3; ++c)
            for (int i = 0; i < n; ++i) ok = ok && state[c][i] == original[c][i];
        return ok;
    };
    bool ok = true;
    if (mode == 2) {
        auto bad = state;
        if (rank == 0 && n > 0) bad[0][0] = std::numeric_limits<double>::quiet_NaN();
        auto result = stepper->rk45(comm, bad, time, dt, llg, policy, history, metrics, error);
        ok = result == StepResult::failed && unchanged() &&
            (rank != 0 || n == 0 || std::isnan(bad[0][0]));
        auto inconsistent = policy;
        if (rank == 0) inconsistent.atol *= 2;
        result = stepper->rk45(comm, state, time, dt, llg, inconsistent, history, metrics, error);
        ok = ok && result == StepResult::failed && unchanged();
        if (!fullmag::mpi::all_ok(comm, ok)) return false;
    }
    if (with_demag) {
        metrics.exchange_energy = 123.0;
        const auto result = stepper->rk45(comm, state, time, dt, llg, policy, history,
                                         metrics, error, rank == 0);
        ok = result == StepResult::failed && unchanged() && metrics.exchange_energy == 123.0;
        if (!fullmag::mpi::all_ok(comm, ok)) return false;
    }
    if (mode == 1) {
        const auto result = stepper->rk45(comm, state, time, dt, llg, policy, history, metrics, error);
        ok = result == StepResult::retry && unchanged() && metrics.normalized_error > 1.0 &&
             metrics.dt_next < dt && metrics.dt_next >= policy.controller.dt_min;
        if (!fullmag::mpi::all_ok(comm, ok)) return false;
        dt = metrics.dt_next;
    }
    StepResult result = StepResult::failed;
    for (int attempt = 0; attempt < 20; ++attempt) {
        result = stepper->rk45(comm, state, time, dt, llg, policy, history, metrics, error);
        if (result != StepResult::retry) break;
        if (!fullmag::mpi::all_ok(comm, unchanged() && metrics.dt_next < dt)) return false;
        dt = metrics.dt_next;
    }
    ok = result == StepResult::accepted && time == dt && metrics.normalized_error <= 1.0 &&
         std::isfinite(metrics.dt_next) && std::isfinite(metrics.weighted_rms_error) &&
         (metrics.normalized_error > 0 ? history.has_previous : !history.has_previous);
    if (result != StepResult::accepted) return fullmag::mpi::all_ok(comm, false);
    if (with_demag) {
        ok = ok && std::isfinite(metrics.demag_energy) && metrics.demag_energy > 0;
    } else {
        const double angle = llg.gamma0 * llg.external[2] * dt;
        for (int i = 0; i < n; ++i) {
            ok = ok && std::abs(state[0][i] - std::cos(angle)) < 2e-6 &&
                 std::abs(state[1][i] - std::sin(angle)) < 2e-6 &&
                 std::abs(state[2][i]) < 1e-12;
        }
    }
    return fullmag::mpi::all_ok(comm, ok);
}
