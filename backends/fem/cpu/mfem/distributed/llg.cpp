#include "cpu/mfem/distributed/llg.hpp"
#include "fullmag_mpi_consensus.hpp"

#include <algorithm>
#include <cmath>
#include <cstdint>
#include <exception>
#include <limits>

namespace fullmag::fem::distributed {
namespace {
constexpr double kMu0 = 4e-7 * 3.14159265358979323846;

std::array<double,3> cross(const std::array<double,3> &a, const std::array<double,3> &b) {
    return {a[1]*b[2]-a[2]*b[1], a[2]*b[0]-a[0]*b[2], a[0]*b[1]-a[1]*b[0]};
}
double norm(const std::array<double,3> &v) { return std::hypot(v[0], v[1], v[2]); }

// MFEM vectors can be views into a common allocation.
bool overlaps(const mfem::Vector &a, const mfem::Vector &b) {
    if (a.Size() == 0 || b.Size() == 0) return false;
    const auto x = reinterpret_cast<std::uintptr_t>(a.GetData());
    const auto y = reinterpret_cast<std::uintptr_t>(b.GetData());
    const auto a_bytes = static_cast<std::uintptr_t>(a.Size()) * sizeof(*a.GetData());
    const auto b_bytes = static_cast<std::uintptr_t>(b.Size()) * sizeof(*b.GetData());
    return x <= y ? y - x < a_bytes : x - y < b_bytes;
}

bool matching_values(MPI_Comm comm, const LlgPolicy &p, double time, double dt) {
    double v[8] = {p.alpha, p.gamma0, p.external[0], p.external[1], p.external[2],
                   p.precession ? 1.0 : 0.0, time, dt}, lo[8], hi[8];
    const int a = MPI_Allreduce(v, lo, 8, MPI_DOUBLE, MPI_MIN, comm);
    const int b = MPI_Allreduce(v, hi, 8, MPI_DOUBLE, MPI_MAX, comm);
    if (a != MPI_SUCCESS || b != MPI_SUCCESS) return false;
    for (int i = 0; i < 8; ++i) if (lo[i] != hi[i]) return false;
    return true;
}
} // namespace

bool LlgStepper::prepare(MPI_Comm comm, std::string &error) {
    if (comm == MPI_COMM_NULL) { error = "null MPI communicator"; return false; }
    bool ok = !ready_ && exchange_.ready(comm) &&
        (!poisson_ || poisson_->ready_for(comm, exchange_.spaces()));
    // All ranks must choose the same RHS operators before any rank enters a solve.
    int mode = poisson_ ? 1 : 0, mode_min = 0, mode_max = 0;
    const int min_rc = MPI_Allreduce(&mode, &mode_min, 1, MPI_INT, MPI_MIN, comm);
    const int max_rc = MPI_Allreduce(&mode, &mode_max, 1, MPI_INT, MPI_MAX, comm);
    ok = ok && min_rc == MPI_SUCCESS && max_rc == MPI_SUCCESS && mode_min == mode_max;
    // Reject invalid operators collectively before dereferencing their spaces.
    if (!fullmag::mpi::all_ok(comm, ok)) {
        error = "invalid distributed LLG operators"; return false;
    }
    const int n = static_cast<int>(exchange_.active_true_dofs().size());
    try {
        for (auto &k : k_) for (auto &v : k) v.SetSize(n);
        for (auto &v : stage_) v.SetSize(n);
        for (auto &v : candidate_) v.SetSize(n);
        for (auto &v : field_) v.SetSize(n);
        if (poisson_) {
            const int full_n = exchange_.spaces()->scalar_space().GetTrueVSize();
            for (auto &v : full_m_) v.SetSize(full_n);
        }
    } catch (const std::exception &) { ok = false; }
    if (!fullmag::mpi::all_ok(comm, ok)) {
        error = "cannot prepare distributed LLG workspace"; return false;
    }
    ready_ = true;
    error.clear();
    return true;
}

bool LlgStepper::rhs(MPI_Comm comm, const Field &state, const LlgPolicy &p,
    Field &derivative, LlgMetrics *metrics, std::string &error) {
    double exchange_energy = 0.0;
    if (!exchange_.apply(comm, state, field_, exchange_energy, error)) return false;
    if (poisson_) {
        const auto &active = exchange_.active_true_dofs();
        for (int c = 0; c < 3; ++c) {
            full_m_[c] = 0.0;
            for (int i = 0; i < state[c].Size(); ++i) full_m_[c][active[i]] = state[c][i];
        }
        // The solve starts from zero each time. Rejected stages cannot alter
        // subsequent solves or the caller's accepted state.
        if (!poisson_->solve_poisson_dirichlet(comm, full_m_, poisson_policy_, demag_, error))
            return false;
        for (int c = 0; c < 3; ++c)
            for (int i = 0; i < state[c].Size(); ++i) field_[c][i] += demag_.h[c][active[i]];
    }
    bool ok = true;
    double zeeman = 0.0, max_torque = 0.0, max_unit = 0.0;
    const auto &mass = exchange_.magnetic_weights();
    const double gamma = -p.gamma0 / (1.0 + p.alpha*p.alpha);
    for (int i = 0; i < mass.Size(); ++i) {
        std::array<double,3> m{}, h{};
        for (int c = 0; c < 3; ++c) {
            m[c] = state[c][i];
            h[c] = field_[c][i] + p.external[c];
            ok = ok && std::isfinite(h[c]);
            zeeman -= kMu0 * mass[i] * m[c] * p.external[c];
        }
        const auto mxh = cross(m,h), damping = cross(m,mxh);
        for (int c = 0; c < 3; ++c) {
            derivative[c][i] = gamma * ((p.precession ? mxh[c] : 0.0) + p.alpha*damping[c]);
            ok = ok && std::isfinite(derivative[c][i]);
        }
        const double torque = norm(mxh), unit = std::abs(norm(m)-1.0);
        ok = ok && std::isfinite(torque) && std::isfinite(unit);
        max_torque = std::max(max_torque, torque);
        max_unit = std::max(max_unit, unit);
    }
    ok = ok && std::isfinite(zeeman);
    if (!fullmag::mpi::all_ok(comm, ok)) {
        error = "non-finite distributed LLG right-hand side"; return false;
    }
    if (metrics) {
        double global_zeeman = 0.0, local_max[2] = {max_torque, max_unit}, global_max[2] = {};
        const int a = MPI_Allreduce(&zeeman, &global_zeeman, 1, MPI_DOUBLE, MPI_SUM, comm);
        const int b = MPI_Allreduce(local_max, global_max, 2, MPI_DOUBLE, MPI_MAX, comm);
        if (a != MPI_SUCCESS || b != MPI_SUCCESS || !std::isfinite(global_zeeman)) {
            error = "distributed LLG metrics reduction failed"; return false;
        }
        metrics->exchange_energy = exchange_energy;
        metrics->zeeman_energy = global_zeeman;
        metrics->demag_energy = poisson_ ? demag_.energy : 0.0;
        metrics->max_torque = global_max[0];
        metrics->max_unit_error = global_max[1];
    }
    return true;
}

bool LlgStepper::evaluate(MPI_Comm comm, const Field &state, const LlgPolicy &p,
    Field &effective_field, LlgMetrics &metrics, std::string &error) {
    if (comm == MPI_COMM_NULL) { error = "null MPI communicator"; return false; }
    bool ok = ready_ && exchange_.ready(comm) &&
        (!poisson_ || poisson_->ready_for(comm, exchange_.spaces())) &&
        std::isfinite(p.alpha) && p.alpha >= 0 && std::isfinite(p.alpha*p.alpha) &&
        std::isfinite(p.gamma0) && p.gamma0 > 0;
    for (double h : p.external) ok = ok && std::isfinite(h);
    const int n = static_cast<int>(exchange_.active_true_dofs().size());
    for (int c = 0; c < 3; ++c) {
        ok = ok && state[c].Size() == n && effective_field[c].Size() == n;
        for (int d = 0; d < 3; ++d) {
            ok = ok && !overlaps(effective_field[c], state[d]);
            if (c != d) ok = ok && !overlaps(effective_field[c], effective_field[d]);
        }
    }
    if (ok) for (int i = 0; i < n; ++i) {
        const double length = std::hypot(state[0][i], state[1][i], state[2][i]);
        ok = ok && std::isfinite(length) && std::abs(length - 1.0) <= 1e-10;
    }
    if (!fullmag::mpi::all_ok(comm, ok)) {
        error = "invalid distributed LLG evaluation state, output or policy"; return false;
    }
    if (!fullmag::mpi::all_ok(comm, matching_values(comm, p, 0.0, 1.0))) {
        error = "distributed LLG evaluation policy differs across ranks"; return false;
    }
    // Stage diagnostics and field in the existing workspace before publishing.
    LlgMetrics staged;
    if (!rhs(comm, state, p, k_[0], &staged, error)) return false;
    for (int c = 0; c < 3; ++c)
        for (int i = 0; i < n; ++i) effective_field[c][i] = field_[c][i] + p.external[c];
    metrics = staged;
    error.clear();
    return true;
}

bool LlgStepper::stage(MPI_Comm comm, const Field &origin, double dt, const double *weights,
    int count, Field &out, std::string &error) {
    bool ok = true;
    const int n = origin[0].Size();
    for (int i = 0; i < n; ++i) {
        std::array<double,3> v{};
        for (int c = 0; c < 3; ++c) {
            double delta = 0.0;
            for (int s = 0; s < count; ++s) delta += weights[s] * k_[s][c][i];
            v[c] = origin[c][i] + dt * delta;
        }
        const double length = norm(v);
        if (!std::isfinite(length) || length <= 0.0) { ok = false; continue; }
        for (int c = 0; c < 3; ++c) out[c][i] = v[c] / length;
    }
    if (!fullmag::mpi::all_ok(comm, ok)) {
        error = "invalid distributed LLG stage"; return false;
    }
    return true;
}

bool LlgStepper::rk4(MPI_Comm comm, Field &state, double &time, double dt,
    const LlgPolicy &p, LlgMetrics &metrics, std::string &error) {
    if (comm == MPI_COMM_NULL) { error = "null MPI communicator"; return false; }
    bool ok = ready_ && exchange_.ready(comm) &&
        (!poisson_ || poisson_->ready_for(comm, exchange_.spaces())) && std::isfinite(time) && std::isfinite(dt) && dt > 0 &&
        std::isfinite(time + dt) && time + dt > time &&
        std::isfinite(p.alpha) && p.alpha >= 0 && std::isfinite(p.alpha*p.alpha) &&
        std::isfinite(p.gamma0) && p.gamma0 > 0;
    for (double h : p.external) ok = ok && std::isfinite(h);
    const int n = static_cast<int>(exchange_.active_true_dofs().size());
    for (const auto &v : state) ok = ok && v.Size() == n;
    if (ok) for (int i = 0; i < n; ++i) {
        std::array<double,3> m = {state[0][i], state[1][i], state[2][i]};
        const double length = norm(m);
        ok = ok && std::isfinite(length) && std::abs(length - 1.0) <= 1e-10;
    }
    if (!fullmag::mpi::all_ok(comm, ok)) {
        error = "invalid distributed LLG state or policy"; return false;
    }
    if (!fullmag::mpi::all_ok(comm, matching_values(comm, p, time, dt))) {
        error = "distributed LLG policy or time differs across ranks"; return false;
    }
    static constexpr double a[3] = {0.5, 0.5, 1.0};
    static constexpr double b[4] = {1.0/6, 1.0/3, 1.0/3, 1.0/6};
    if (!rhs(comm, state, p, k_[0], nullptr, error)) return false;
    for (int s = 1; s < 4; ++s) {
        // Only the preceding derivative contributes to this RK4 stage.
        double weights[4] = {};
        weights[s-1] = a[s-1];
        if (!stage(comm, state, dt, weights, s, stage_, error) ||
            !rhs(comm, stage_, p, k_[s], nullptr, error)) return false;
    }
    LlgMetrics staged;
    if (!stage(comm, state, dt, b, 4, candidate_, error) ||
        !rhs(comm, candidate_, p, k_[0], &staged, error)) return false;
    for (int c = 0; c < 3; ++c) state[c] = candidate_[c];
    time += dt;
    metrics = staged;
    error.clear();
    return true;
}

StepResult LlgStepper::rk45(MPI_Comm comm, Field &state, double &time, double dt,
    const LlgPolicy &p, const AdaptiveLlgPolicy &a, AdaptiveHistory &history,
    LlgMetrics &metrics, std::string &error, bool inject_endpoint_failure, bool bounded_end) {
    if (comm == MPI_COMM_NULL) { error = "null MPI communicator"; return StepResult::failed; }
    bool ok = ready_ && exchange_.ready(comm) &&
        (!poisson_ || poisson_->ready_for(comm, exchange_.spaces())) &&
        std::isfinite(time) && std::isfinite(dt) && dt > 0 &&
        std::isfinite(time + dt) && time + dt > time &&
        std::isfinite(p.alpha) && p.alpha >= 0 && std::isfinite(p.alpha*p.alpha) &&
        std::isfinite(p.gamma0) && p.gamma0 > 0 && a.controller.order_est == 4 &&
        std::isfinite(a.atol) && a.atol >= 0 && std::isfinite(a.rtol) && a.rtol >= 0 &&
        (a.atol > 0 || a.rtol > 0) && std::isfinite(a.norm_tolerance) &&
        a.norm_tolerance >= 0 && std::isfinite(a.max_spin_rotation) &&
        a.max_spin_rotation >= 0 && std::isfinite(history.previous_error);
    for (double h : p.external) ok = ok && std::isfinite(h);
    const int n = static_cast<int>(exchange_.active_true_dofs().size());
    for (const auto &v : state) ok = ok && v.Size() == n;
    if (ok) for (int i = 0; i < n; ++i) {
        const double length = std::hypot(state[0][i], state[1][i], state[2][i]);
        ok = ok && std::isfinite(length) && std::abs(length - 1.0) <= 1e-10;
    }
    const auto interval = bounded_end && dt < a.controller.dt_min
        ? fullmag::adaptive::AttemptInterval::bounded_rk45_stage_end
        : fullmag::adaptive::AttemptInterval::ordinary;
    const auto initial = fullmag::adaptive::decide(
        a.controller, {dt, 0.0, history.previous_error, history.has_previous}, interval);
    ok = ok && initial.kind != fullmag::adaptive::DecisionKind::failed;
    if (!fullmag::mpi::all_ok(comm, ok)) {
        error = "invalid distributed adaptive state or policy"; return StepResult::failed;
    }
    const double values[] = {static_cast<double>(a.controller.order_est),
        a.controller.dt_min, a.controller.dt_max, a.controller.safety,
        a.controller.growth_limit, a.controller.shrink_limit, a.atol, a.rtol,
        a.norm_tolerance, a.max_spin_rotation, history.previous_error,
        history.has_previous ? 1.0 : 0.0, bounded_end ? 1.0 : 0.0};
    double lo[13], hi[13];
    const int min_rc = MPI_Allreduce(values, lo, 13, MPI_DOUBLE, MPI_MIN, comm);
    const int max_rc = MPI_Allreduce(values, hi, 13, MPI_DOUBLE, MPI_MAX, comm);
    const bool matching_llg = matching_values(comm, p, time, dt);
    ok = min_rc == MPI_SUCCESS && max_rc == MPI_SUCCESS && matching_llg;
    if (min_rc == MPI_SUCCESS && max_rc == MPI_SUCCESS)
        for (int i = 0; i < 13; ++i) ok = ok && lo[i] == hi[i];
    if (!fullmag::mpi::all_ok(comm, ok)) {
        error = "adaptive policy, history or time differs across ranks"; return StepResult::failed;
    }
    // Dormand-Prince 5(4). The seventh stage is evaluated at the projected
    // high-order endpoint and participates in the embedded error estimate.
    static constexpr double tableau[6][7] = {
        {1.0/5},
        {3.0/40, 9.0/40},
        {44.0/45, -56.0/15, 32.0/9},
        {19372.0/6561, -25360.0/2187, 64448.0/6561, -212.0/729},
        {9017.0/3168, -355.0/33, 46732.0/5247, 49.0/176, -5103.0/18656},
        {35.0/384, 0, 500.0/1113, 125.0/192, -2187.0/6784, 11.0/84}
    };
    static constexpr double error_weights[7] = {
        71.0/57600, 0, -71.0/16695, 71.0/1920, -17253.0/339200, 22.0/525, -1.0/40};
    if (!rhs(comm, state, p, k_[0], nullptr, error)) return StepResult::failed;
    for (int s = 1; s <= 6; ++s) {
        Field &next = s == 6 ? candidate_ : stage_;
        if (!stage(comm, state, dt, tableau[s-1], s, next, error) ||
            !rhs(comm, next, p, k_[s], nullptr, error)) return StepResult::failed;
    }
    double local_max[3] = {}, global_max[3] = {};
    long double local_sum[2] = {}, global_sum[2] = {};
    ok = true;
    const auto &volume = exchange_.volume_weights();
    for (int i = 0; i < n; ++i) {
        std::array<double,3> err{}, raw{}, old{};
        for (int c = 0; c < 3; ++c) {
            old[c] = state[c][i];
            double high = 0, embedded = 0;
            for (int s = 0; s < 6; ++s) high += tableau[5][s] * k_[s][c][i];
            for (int s = 0; s < 7; ++s) embedded += error_weights[s] * k_[s][c][i];
            raw[c] = old[c] + dt * high;
            err[c] = dt * embedded;
        }
        const double old_norm = norm(old), raw_norm = norm(raw);
        const double scale = a.atol + a.rtol * std::max(old_norm, raw_norm);
        const double scaled = norm(err) / scale;
        if (!std::isfinite(scale) || scale <= 0 || !std::isfinite(scaled) ||
            !std::isfinite(raw_norm) || raw_norm < std::numeric_limits<double>::min() ||
            !std::isfinite(volume[i]) || volume[i] <= 0) { ok = false; continue; }
        const double dot = ((old[0]*raw[0] + old[1]*raw[1] + old[2]*raw[2]) / old_norm) / raw_norm;
        const double rotation = std::acos(std::clamp(dot, -1.0, 1.0));
        ok = ok && std::isfinite(rotation);
        local_max[0] = std::max(local_max[0], scaled);
        local_max[1] = std::max(local_max[1], std::abs(raw_norm - 1.0));
        local_max[2] = std::max(local_max[2], rotation);
        local_sum[0] += static_cast<long double>(volume[i]) * scaled * scaled;
        local_sum[1] += volume[i];
    }
    ok = ok && std::isfinite(local_sum[0]) && std::isfinite(local_sum[1]);
    if (!fullmag::mpi::all_ok(comm, ok)) {
        error = "invalid distributed embedded error"; return StepResult::failed;
    }
    const int max_status = MPI_Allreduce(local_max, global_max, 3, MPI_DOUBLE, MPI_MAX, comm);
    const int sum_status = MPI_Allreduce(local_sum, global_sum, 2, MPI_LONG_DOUBLE, MPI_SUM, comm);
    ok = max_status == MPI_SUCCESS && sum_status == MPI_SUCCESS &&
        std::isfinite(global_sum[0]) && std::isfinite(global_sum[1]);
    if (!fullmag::mpi::all_ok(comm, ok)) {
        error = "adaptive error reduction failed"; return StepResult::failed;
    }
    double acceptance = global_max[0];
    if (a.norm_tolerance > 0) acceptance = std::max(acceptance, global_max[1] / a.norm_tolerance);
    if (a.max_spin_rotation > 0) acceptance = std::max(acceptance, global_max[2] / a.max_spin_rotation);
    const auto decision = fullmag::adaptive::decide(
        a.controller, {dt, acceptance, history.previous_error, history.has_previous}, interval);
    LlgMetrics staged;
    staged.normalized_error = acceptance;
    staged.weighted_rms_error = global_sum[1] > 0 ?
        static_cast<double>(std::sqrt(global_sum[0] / global_sum[1])) : 0.0;
    staged.max_norm_defect = global_max[1];
    staged.max_spin_rotation = global_max[2];
    staged.dt_next = decision.dt_next;
    if (decision.kind == fullmag::adaptive::DecisionKind::failed) {
        metrics = staged;
        error = fullmag::adaptive::adaptive_decision_reason_id(decision.reason);
        return StepResult::failed;
    }
    if (decision.kind == fullmag::adaptive::DecisionKind::retry) {
        metrics = staged;
        error.clear();
        return StepResult::retry;
    }
    // No accepted state or controller history is changed until the endpoint
    // field and diagnostics are successfully refreshed on every rank.
    if (!fullmag::mpi::all_ok(comm, !inject_endpoint_failure)) {
        error = "injected adaptive endpoint failure"; return StepResult::failed;
    }
    if (!rhs(comm, candidate_, p, k_[0], &staged, error)) return StepResult::failed;
    for (int c = 0; c < 3; ++c) state[c] = candidate_[c];
    time += dt;
    history.has_previous = acceptance > 0;
    history.previous_error = history.has_previous ? acceptance : 1.0;
    metrics = staged;
    error.clear();
    return StepResult::accepted;
}
} // namespace fullmag::fem::distributed
