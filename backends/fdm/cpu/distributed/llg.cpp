#include "llg.hpp"
#include "demag_fft.hpp"
#include "fullmag_mpi_consensus.hpp"

#include <algorithm>
#include <cmath>
#include <cstdlib>
#include <exception>

namespace fullmag::fdm::distributed {
namespace {
void checked(MPI_Comm comm, int rc) {
    if (rc != MPI_SUCCESS) {
        MPI_Abort(comm, rc);
        std::abort();
    }
}

bool same_values(MPI_Comm comm, const double* data, int n) {
    // All callers first agree that every local value is finite.
    double lo[16]{}, hi[16]{};
    checked(comm, MPI_Allreduce(data, lo, n, MPI_DOUBLE, MPI_MIN, comm));
    checked(comm, MPI_Allreduce(data, hi, n, MPI_DOUBLE, MPI_MAX, comm));
    for (int i = 0; i < n; ++i) if (lo[i] != hi[i]) return false;
    return true;
}

Vec3 cross(const Vec3& a, const Vec3& b) {
    return {a[1]*b[2]-a[2]*b[1], a[2]*b[0]-a[0]*b[2], a[0]*b[1]-a[1]*b[0]};
}
double norm(const Vec3& a) { return std::hypot(a[0], a[1], a[2]); }
bool magnetic(const CellMaterial& m) { return m.active && m.ms > 0.0; }

bool reduce_metrics(MPI_Comm comm, double ex, double zeeman, double demag,
                    double max_torque, double max_unit, LlgMetrics& metrics) {
    double local[3] = {ex, zeeman, demag}, global[3]{};
    checked(comm, MPI_Allreduce(local, global, 3, MPI_DOUBLE, MPI_SUM, comm));
    if (!std::isfinite(global[0]) || !std::isfinite(global[1]) || !std::isfinite(global[2]))
        return false;
    LlgMetrics result{};
    result.exchange_energy = global[0]; result.zeeman_energy = global[1]; result.demag_energy = global[2];
    local[0] = max_torque; local[1] = max_unit;
    checked(comm, MPI_Allreduce(local, global, 2, MPI_DOUBLE, MPI_MAX, comm));
    if (!std::isfinite(global[0]) || !std::isfinite(global[1])) return false;
    result.max_torque = global[0]; result.max_unit_error = global[1];
    metrics = result;
    return true;
}
}

bool LlgStepper::prepare() {
    // All ranks must enter the same sequence of collective operators. Bind
    // demag to this exact cell owner, which also fixes its communicator.
    ready_ = false;
    bool ok = !demag_ || &demag_->cells() == &op_;
    const auto comm = op_.communicator();
    const double mode[] = {demag_ ? 1.0 : 0.0};
    if (!fullmag::mpi::all_ok(comm, ok) || !same_values(comm, mode, 1)) return false;
    try {
        const auto n = op_.partition().local_count();
        for (auto& k : k_) k.resize(n);
        stage_.resize(n); candidate_.resize(n); field_.resize(n); external_.resize(n); demag_field_.resize(n);
    } catch (const std::exception&) { ok = false; }
    ready_ = fullmag::mpi::all_ok(comm, ok);
    return ready_;
}

bool LlgStepper::valid_state(const std::vector<Vec3>& state) const {
    bool ok = ready_ && state.size() == op_.partition().local_count();
    if (ok) for (std::size_t i = 0; i < state.size(); ++i) {
        for (double x : state[i]) ok = ok && std::isfinite(x);
        if (magnetic(op_.material()[i])) {
            const double n = norm(state[i]);
            ok = ok && std::isfinite(n) && std::abs(n - 1.0) <= 1e-10;
        }
    }
    return ok;
}

bool LlgStepper::validate(const std::vector<Vec3>& state, double time, double dt,
                          const LlgParameters& p) {
    bool ok = valid_state(state) &&
        std::isfinite(time) && std::isfinite(dt) && dt > 0.0 &&
        std::isfinite(time + dt) && time + dt > time &&
        std::isfinite(p.alpha) && p.alpha >= 0.0 && std::isfinite(p.alpha*p.alpha) &&
        std::isfinite(p.gamma0) && p.gamma0 > 0.0;
    for (double x : p.external) ok = ok && std::isfinite(x);
    const auto comm = op_.communicator();
    if (!fullmag::mpi::all_ok(comm, ok)) return false;
    const double values[] = {time, dt, p.alpha, p.gamma0, p.external[0], p.external[1],
                             p.external[2], p.precession ? 1.0 : 0.0};
    return same_values(comm, values, 8);
}

bool LlgStepper::fields(const std::vector<Vec3>& state, std::uint64_t stage,
                        const Vec3& external, double& ex, double& zeeman, double& demag) {
    HaloMetrics halo{};
    if (!op_.apply(state, stage, field_, ex, halo)) return false;
    if (!op_.apply_zeeman(state, external, external_, zeeman)) return false;
    if (demag_) {
        DemagMetrics demag_metrics{};
        if (!demag_->apply(state, stage, demag_field_, demag, demag_metrics)) return false;
    }
    return true;
}

Vec3 LlgStepper::effective_field(std::size_t i) const {
    Vec3 h{};
    for (int c = 0; c < 3; ++c)
        h[c] = field_[i][c] + external_[i][c] + (demag_ ? demag_field_[i][c] : 0.0);
    return h;
}

bool LlgStepper::evaluate(const std::vector<Vec3>& state, std::uint64_t stage,
                          const Vec3& external, std::vector<Vec3>& effective,
                          LlgMetrics& metrics, LlgFieldComponents components) {
    const auto comm = op_.communicator();
    bool ok = valid_state(state) && &state != &effective && effective.size() == state.size();
    for (double x : external) ok = ok && std::isfinite(x);
    const std::array<std::vector<Vec3>*, 3> outputs{components.exchange, components.zeeman, components.demag};
    for (std::size_t i = 0; i < outputs.size(); ++i) {
        const auto* out = outputs[i];
        if (!out) continue;
        ok = ok && out != &state && out != &effective && out->size() == state.size();
        for (std::size_t j = 0; j < i; ++j) ok = ok && out != outputs[j];
    }
    const double values[] = {external[0], external[1], external[2],
        components.exchange ? 1.0 : 0.0, components.zeeman ? 1.0 : 0.0, components.demag ? 1.0 : 0.0};
    if (!fullmag::mpi::all_ok(comm, ok) || !same_values(comm, values, 6)) return false;
    double ex = 0.0, zeeman = 0.0, demag = 0.0;
    if (!fields(state, stage, external, ex, zeeman, demag)) return false;
    double max_torque = 0.0, max_unit = 0.0;
    for (std::size_t i = 0; i < state.size(); ++i) {
        if (!magnetic(op_.material()[i])) continue;
        const Vec3 h = effective_field(i);
        for (double x : h) ok = ok && std::isfinite(x);
        const double torque = norm(cross(state[i], h)), unit = std::abs(norm(state[i]) - 1.0);
        ok = ok && std::isfinite(torque) && std::isfinite(unit);
        max_torque = std::max(max_torque, torque);
        max_unit = std::max(max_unit, unit);
    }
    if (!fullmag::mpi::all_ok(comm, ok)) return false;
    LlgMetrics result{};
    if (!reduce_metrics(comm, ex, zeeman, demag, max_torque, max_unit, result)) return false;
    for (std::size_t i = 0; i < state.size(); ++i) {
        effective[i] = magnetic(op_.material()[i]) ? effective_field(i) : Vec3{};
        if (components.exchange) (*components.exchange)[i] = field_[i];
        if (components.zeeman) (*components.zeeman)[i] = external_[i];
        if (components.demag) (*components.demag)[i] = demag_ ? demag_field_[i] : Vec3{};
    }
    metrics = result;
    return true;
}

bool LlgStepper::rhs(const std::vector<Vec3>& state, std::uint64_t stage,
                     const LlgParameters& p, std::vector<Vec3>& k, LlgMetrics* metrics) {
    double ex = 0.0, zeeman = 0.0, demag = 0.0;
    if (!fields(state, stage, p.external, ex, zeeman, demag)) return false;
    double max_torque = 0.0, max_unit = 0.0;
    bool ok = true;
    const double gamma = -p.gamma0 / (1.0 + p.alpha*p.alpha);
    for (std::size_t i = 0; i < state.size(); ++i) {
        k[i] = {};
        if (!magnetic(op_.material()[i])) continue;
        const Vec3 h = effective_field(i);
        const Vec3 mxh = cross(state[i], h), damping = cross(state[i], mxh);
        for (int c = 0; c < 3; ++c) {
            k[i][c] = gamma * ((p.precession ? mxh[c] : 0.0) + p.alpha*damping[c]);
            ok = ok && std::isfinite(k[i][c]);
        }
        const double torque = norm(mxh), unit = std::abs(norm(state[i]) - 1.0);
        ok = ok && std::isfinite(torque) && std::isfinite(unit);
        max_torque = std::max(max_torque, torque);
        max_unit = std::max(max_unit, unit);
    }
    const auto comm = op_.communicator();
    if (!fullmag::mpi::all_ok(comm, ok)) return false;
    if (metrics)
        return reduce_metrics(comm, ex, zeeman, demag, max_torque, max_unit, *metrics);
    return true;
}

bool LlgStepper::stage(const std::vector<Vec3>& origin, double dt, const double* weights,
                       int count, std::vector<Vec3>& out) {
    bool ok = true;
    for (std::size_t i = 0; i < origin.size(); ++i) {
        out[i] = origin[i];
        if (!magnetic(op_.material()[i])) continue;
        for (int c = 0; c < 3; ++c) {
            double delta = 0.0;
            for (int j = 0; j < count; ++j) delta += weights[j] * k_[j][i][c];
            out[i][c] += dt * delta;
        }
        const double n = norm(out[i]);
        if (!std::isfinite(n) || n <= 0.0) { ok = false; continue; }
        for (double& x : out[i]) x /= n;
    }
    return fullmag::mpi::all_ok(op_.communicator(), ok);
}

StepResult LlgStepper::rk4(std::vector<Vec3>& state, double& time, double dt,
                           const LlgParameters& p, LlgMetrics& metrics) {
    if (!validate(state, time, dt, p)) return StepResult::failed;
    static constexpr double a[3][4] = {
        {0.5, 0, 0, 0}, {0, 0.5, 0, 0}, {0, 0, 1, 0}};
    static constexpr double b[4] = {1.0/6, 1.0/3, 1.0/3, 1.0/6};
    if (!rhs(state, 0, p, k_[0], nullptr)) return StepResult::failed;
    for (int s = 1; s < 4; ++s) {
        if (!stage(state, dt, a[s-1], s, stage_) ||
            !rhs(stage_, static_cast<std::uint64_t>(s), p, k_[s], nullptr))
            return StepResult::failed;
    }
    LlgMetrics result{};
    if (!stage(state, dt, b, 4, candidate_) ||
        !rhs(candidate_, 4, p, k_[4], &result)) return StepResult::failed;
    result.dt_next = dt;
    state.swap(candidate_);
    time += dt;
    metrics = result;
    return StepResult::accepted;
}

StepResult LlgStepper::rk45(std::vector<Vec3>& state, double& time, double dt,
                            const LlgParameters& p, const fullmag::adaptive::Policy& policy,
                            double tolerance, double previous_error, bool has_previous,
                            LlgMetrics& metrics) {
    return rk45_scaled(state, time, dt, p, policy, tolerance, 0.0,
                       previous_error, has_previous, metrics);
}

StepResult LlgStepper::rk45_scaled(std::vector<Vec3>& state, double& time, double dt,
                            const LlgParameters& p, const fullmag::adaptive::Policy& policy,
                            double atol, double rtol, double previous_error, bool has_previous,
                            LlgMetrics& metrics, bool bounded_end) {
    if (!validate(state, time, dt, p)) return StepResult::failed;
    const auto comm = op_.communicator();
    bool ok = policy.order_est == 4 && std::isfinite(atol) && atol >= 0.0 &&
        std::isfinite(rtol) && rtol >= 0.0 && (atol > 0 || rtol > 0) &&
        std::isfinite(previous_error);
    const auto interval = bounded_end && dt < policy.dt_min
        ? fullmag::adaptive::AttemptInterval::bounded_rk45_stage_end
        : fullmag::adaptive::AttemptInterval::ordinary;
    const double values[] = {static_cast<double>(policy.order_est), policy.dt_min, policy.dt_max,
        policy.safety, policy.growth_limit, policy.shrink_limit, atol, rtol, previous_error,
        has_previous ? 1.0 : 0.0, bounded_end ? 1.0 : 0.0};
    for (double x : values) ok = ok && std::isfinite(x);
    if (ok) {
        const auto initial = fullmag::adaptive::decide(policy, {dt, 0.0, previous_error, has_previous}, interval);
        ok = initial.kind != fullmag::adaptive::DecisionKind::failed;
    }
    if (!fullmag::mpi::all_ok(comm, ok) || !same_values(comm, values, 11))
        return StepResult::failed;
    // Dormand-Prince 5(4), with unit-sphere projection at each stage.
    static constexpr double a[6][7] = {
        {1.0/5},
        {3.0/40, 9.0/40},
        {44.0/45, -56.0/15, 32.0/9},
        {19372.0/6561, -25360.0/2187, 64448.0/6561, -212.0/729},
        {9017.0/3168, -355.0/33, 46732.0/5247, 49.0/176, -5103.0/18656},
        {35.0/384, 0, 500.0/1113, 125.0/192, -2187.0/6784, 11.0/84}
    };
    static constexpr double error_weights[7] = {
        71.0/57600, 0, -71.0/16695, 71.0/1920, -17253.0/339200, 22.0/525, -1.0/40};
    if (!rhs(state, 0, p, k_[0], nullptr)) return StepResult::failed;
    LlgMetrics result{};
    for (int s = 1; s <= 6; ++s) {
        auto& next = s == 6 ? candidate_ : stage_;
        if (!stage(state, dt, a[s-1], s, next) ||
            !rhs(next, static_cast<std::uint64_t>(s), p, k_[s], s == 6 ? &result : nullptr))
            return StepResult::failed;
    }
    double local_error = 0.0;
    ok = true;
    for (std::size_t i = 0; i < state.size(); ++i) {
        if (!magnetic(op_.material()[i])) continue;
        Vec3 e{}, raw{};
        static constexpr double high[6] = {35.0/384, 0, 500.0/1113, 125.0/192, -2187.0/6784, 11.0/84};
        for (int c = 0; c < 3; ++c) {
            raw[c] = state[i][c];
            for (int s = 0; s < 6; ++s) raw[c] += dt * high[s] * k_[s][i][c];
            for (int s = 0; s < 7; ++s) e[c] += dt * error_weights[s] * k_[s][i][c];
        }
        const double scale = atol + rtol * std::max(norm(state[i]), norm(raw));
        const double n = norm(e) / scale;
        ok = ok && std::isfinite(scale) && scale > 0 && std::isfinite(n);
        local_error = std::max(local_error, n);
    }
    if (!fullmag::mpi::all_ok(comm, ok)) return StepResult::failed;
    double error = 0.0;
    checked(comm, MPI_Allreduce(&local_error, &error, 1, MPI_DOUBLE, MPI_MAX, comm));
    const auto decision = fullmag::adaptive::decide(policy, {dt, error, previous_error, has_previous}, interval);
    result.normalized_error = error; result.dt_next = decision.dt_next;
    metrics = result;
    if (decision.kind == fullmag::adaptive::DecisionKind::failed) return StepResult::failed;
    if (decision.kind == fullmag::adaptive::DecisionKind::retry) return StepResult::retry;
    // Stage six evaluated the projected endpoint and reduced its diagnostics.
    state.swap(candidate_);
    time += dt;
    return StepResult::accepted;
}
} // namespace fullmag::fdm::distributed
