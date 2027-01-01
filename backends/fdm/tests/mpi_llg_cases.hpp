// Included by mpi_exchange.cpp after its independent serial face reference.

namespace llg_test {
using namespace fullmag::fdm::distributed;
using Field = std::vector<Vec3>;

Vec3 cross(const Vec3& a, const Vec3& b) {
    return {a[1]*b[2]-a[2]*b[1], a[2]*b[0]-a[0]*b[2], a[0]*b[1]-a[1]*b[0]};
}
Vec3 rhs(const Vec3& m, const Vec3& h, const LlgParameters& p) {
    const auto mxh = cross(m, h), damp = cross(m, mxh);
    Vec3 k{};
    for (int c = 0; c < 3; ++c)
        k[c] = -p.gamma0 / (1 + p.alpha*p.alpha) *
            ((p.precession ? mxh[c] : 0.0) + p.alpha*damp[c]);
    return k;
}
Vec3 project(Vec3 m) {
    const double n = std::sqrt(m[0]*m[0]+m[1]*m[1]+m[2]*m[2]);
    for (double& x : m) x /= n;
    return m;
}

// Serial reference uses the independent face oracle above. In stale mode,
// remote values are deliberately frozen to the start of the step.
Field serial_rhs(const GridPlan& plan, const std::vector<CellMaterial>& mat,
                 const Field& stage, const Field& origin, int size,
                 const LlgParameters& p, bool stale) {
    Field result(stage.size());
    for (int r = 0; r < size; ++r) {
        const auto part = build_grid_partition(plan, r, size);
        Field input = stale ? origin : stage;
        for (size_t i = 0; i < part.local_count(); ++i) {
            const size_t g = part.global_id(i);
            input[g] = stage[g];
        }
        const auto ex = reference(plan, mat, input);
        for (size_t i = 0; i < part.local_count(); ++i) {
            const size_t g = part.global_id(i);
            if (!mat[g].active || mat[g].ms == 0) continue;
            Vec3 h = ex.field[g];
            for (int c = 0; c < 3; ++c) h[c] += p.external[c];
            result[g] = rhs(stage[g], h, p);
        }
    }
    return result;
}
Field serial_step(const GridPlan& plan, const std::vector<CellMaterial>& mat,
                  const Field& start, int size, const LlgParameters& p, double dt, bool stale) {
    std::array<Field, 4> k;
    Field stage = start, out = start;
    const double factors[3] = {0.5, 0.5, 1.0};
    for (int s = 0; s < 4; ++s) {
        k[s] = serial_rhs(plan, mat, stage, start, size, p, stale);
        if (s == 3) break;
        stage = start;
        for (size_t i = 0; i < stage.size(); ++i) if (mat[i].active && mat[i].ms > 0) {
            for (int c = 0; c < 3; ++c) stage[i][c] += dt*factors[s]*k[s][i][c];
            stage[i] = project(stage[i]);
        }
    }
    for (size_t i = 0; i < out.size(); ++i) if (mat[i].active && mat[i].ms > 0) {
        for (int c = 0; c < 3; ++c)
            out[i][c] += dt/6.0*(k[0][i][c]+2*k[1][i][c]+2*k[2][i][c]+k[3][i][c]);
        out[i] = project(out[i]);
    }
    return out;
}

// Independent analytic checkerboard. Each cell has one x neighbor and
// zero, one or two y neighbors, including neighbors owned by other ranks.
bool evaluate_case(MPI_Comm comm, int rank, int size) {
    constexpr double mu0 = 4.0 * 3.14159265358979323846e-7;
    constexpr double a = 1.3e-11, ms = 8e5, h = 2e-9;
    const GridPlan plan{{2,3,1}, {h,h,h}};
    const auto part = build_grid_partition(plan, rank, size);
    std::vector<CellMaterial> mat(part.local_count(), {a, ms, true});
    Field state(part.local_count()), effective(part.local_count(), Vec3{7,8,9});
    for (size_t i = 0; i < state.size(); ++i) {
        const auto g = part.global_id(i);
        state[i] = ((g % 2 + g / 2) % 2 == 0) ? Vec3{1,0,0} : Vec3{0,1,0};
    }
    const auto original = state;
    const Vec3 external{1200,-900,10000};
    ExchangeOperator op(part, mat, comm);
    LlgStepper stepper(op);
    if (!stepper.prepare()) return false;
    LlgMetrics metrics{};
    Field exchange(state.size()), zeeman(state.size()), demag_field(state.size());
    const LlgFieldComponents components{&exchange, &zeeman, &demag_field};
    if (!stepper.evaluate(state, 71, external, effective, metrics, components)) return false;
    bool ok = state == original;
    const double k = 2*a/(mu0*ms*h*h);
    double expected_torque = 0;
    for (size_t i = 0; i < state.size(); ++i) {
        const auto g = part.global_id(i), y = g / 2;
        const double degree = 1.0 + (y > 0 ? 1.0 : 0.0) + (y + 1 < 3 ? 1.0 : 0.0);
        const bool x_axis = (g % 2 + y) % 2 == 0;
        const Vec3 expected = x_axis ? Vec3{external[0]-degree*k, external[1]+degree*k, external[2]} :
                                      Vec3{external[0]+degree*k, external[1]-degree*k, external[2]};
        for (int c = 0; c < 3; ++c) {
            ok = close_to(effective[i][c], expected[c], 1e-8, 1e-12) && ok;
            ok = close_to(exchange[i][c], expected[c] - external[c], 1e-8, 1e-12) &&
                 zeeman[i][c] == external[c] && demag_field[i][c] == 0.0 && ok;
        }
    }
    for (size_t y = 0; y < 3; ++y) for (size_t x = 0; x < 2; ++x) {
        const double degree = 1.0 + (y > 0 ? 1.0 : 0.0) + (y + 1 < 3 ? 1.0 : 0.0);
        const double transverse = (x+y) % 2 == 0 ? external[1] : external[0];
        expected_torque = std::max(expected_torque, std::hypot(external[2], degree*k+transverse));
    }
    // Seven bonds, each with squared difference 2; three cells per axis.
    ok = close_to(metrics.exchange_energy, 14*a*h, 1e-32, 1e-11) && ok;
    ok = close_to(metrics.zeeman_energy, -mu0*ms*h*h*h*3*(external[0]+external[1]),
                  1e-35, 1e-11) && ok;
    ok = metrics.demag_energy == 0.0 && metrics.max_unit_error == 0.0 &&
         metrics.normalized_error == 0.0 && metrics.dt_next == 0.0 && ok;
    ok = close_to(metrics.max_torque, expected_torque, 1e-8, 1e-12) && ok;

    const auto before_field = effective;
    const auto before_metrics = metrics;
    auto invalid = state;
    if (rank == 0) invalid[0][0] = std::numeric_limits<double>::quiet_NaN();
    ok = !stepper.evaluate(invalid, 72, external, effective, metrics) && ok;
    if (rank == 0) invalid[0] = {0,0,0};
    ok = !stepper.evaluate(invalid, 72, external, effective, metrics) && ok;
    Vec3 inconsistent = external;
    if (rank == 0) inconsistent[0] += 1;
    ok = !stepper.evaluate(state, 72, inconsistent, effective, metrics) && ok;
    ok = !stepper.evaluate(state, rank == 0 ? 72 : 73, external, effective, metrics) && ok;
    auto short_output = effective;
    if (rank == 0) short_output.pop_back();
    ok = !stepper.evaluate(state, 72, external, short_output, metrics) && ok;
    ok = !stepper.evaluate(state, 72, external, state, metrics) && ok;
    ok = !stepper.evaluate(state, 72, external, effective, metrics, {&effective, nullptr, nullptr}) && ok;
    ok = !stepper.evaluate(state, 72, external, effective, metrics, {&exchange, &exchange, nullptr}) && ok;
    ok = !stepper.evaluate(state, 72, external, effective, metrics,
                           {rank == 0 ? nullptr : &exchange, nullptr, nullptr}) && ok;
    ok = state == original && effective == before_field &&
         metrics.exchange_energy == before_metrics.exchange_energy &&
         metrics.zeeman_energy == before_metrics.zeeman_energy &&
         metrics.max_torque == before_metrics.max_torque && ok;

    // A single magnetic cube in air has N = I/3. Its self field is known
    // independently of the FFT implementation and the partition.
    const GridPlan cube_plan{{3,3,1}, {h,h,h}};
    const auto cube_part = build_grid_partition(cube_plan, rank, size);
    std::vector<CellMaterial> cube_mat(cube_part.local_count(), {0,0,false});
    Field cube_state(cube_part.local_count()), cube_field(cube_part.local_count());
    for (size_t i = 0; i < cube_state.size(); ++i) if (cube_part.global_id(i) == 0) {
        cube_mat[i] = {0,ms,true}; cube_state[i] = {1,0,0};
    }
    const auto cube_before = cube_state;
    ExchangeOperator cube_op(cube_part, cube_mat, comm);
    DemagOperator demag(cube_op);
    LlgStepper cube(cube_op, &demag);
    if (!cube.prepare()) return false;
    LlgMetrics cube_metrics{};
    Field cube_demag(cube_state.size());
    if (!cube.evaluate(cube_state, 74, {0,0,external[2]}, cube_field, cube_metrics,
                       {nullptr, nullptr, &cube_demag})) return false;
    ok = cube_state == cube_before && ok;
    for (size_t i = 0; i < cube_state.size(); ++i) {
        const Vec3 expected = cube_part.global_id(i) == 0 ? Vec3{-ms/3,0,external[2]} : Vec3{};
        for (int c = 0; c < 3; ++c)
            ok = close_to(cube_field[i][c], expected[c], 1e-8, 1e-11) && ok;
        if (cube_part.global_id(i) == 0)
            ok = close_to(cube_demag[i][0], -ms/3, 1e-8, 1e-11) &&
                 close_to(cube_demag[i][1], 0, 1e-8, 0) &&
                 close_to(cube_demag[i][2], 0, 1e-8, 0) && ok;
    }
    ok = close_to(cube_metrics.demag_energy, mu0*ms*ms*h*h*h/6, 1e-35, 1e-11) &&
         cube_metrics.exchange_energy == 0.0 && cube_metrics.zeeman_energy == 0.0 &&
         close_to(cube_metrics.max_torque, external[2], 1e-8, 1e-11) && ok;
    return fullmag::mpi::all_ok(comm, ok);
}

bool run(MPI_Comm comm, int rank, int size, const char* mode) {
    if (size < 2) return false;
    const GridPlan plan{{17,13,1}, {2e-9,3e-9,4e-9}};
    const auto part = build_grid_partition(plan, rank, size);
    const size_t count = 17*13;
    std::vector<CellMaterial> global_mat(count, {1.3e-11, 8e5, true});
    Field global(count, Vec3{1,0,0});
    const auto first = build_grid_partition(plan, 0, size);
    const size_t cut = 17 * first.y1 + 8;
    global[cut] = project({std::cos(0.1), std::sin(0.1), 0.0});
    std::vector<CellMaterial> mat(part.local_count());
    Field local(part.local_count());
    for (size_t i = 0; i < local.size(); ++i) {
        mat[i] = global_mat[part.global_id(i)]; local[i] = global[part.global_id(i)];
    }
    ExchangeOperator op(part, mat, comm);
    if (std::strcmp(mode, "--binding") == 0) {
        MPI_Comm other_comm = MPI_COMM_NULL;
        if (MPI_Comm_dup(comm, &other_comm) != MPI_SUCCESS) return false;
        bool ok = true;
        {
            ExchangeOperator other(part, mat, other_comm);
            DemagOperator demag(op), other_demag(other);
            LlgStepper valid(op, &demag);
            ok = valid.prepare() && ok;
            // Each rank enters prepare on the same communicator, with a
            // different local choice. No demag collective may be entered.
            LlgStepper mixed(op, rank == 0 ? &demag : nullptr);
            const bool mixed_ready = mixed.prepare();
            LlgStepper wrong(op, rank == 0 ? &other_demag : &demag);
            const bool wrong_ready = wrong.prepare();
            ok = !mixed_ready && !wrong_ready && ok;
            const auto before = local;
            double time = 0.0;
            LlgMetrics metrics{};
            const LlgParameters p{0.1, 2.211e5, {0,0,1e4}, true};
            ok = mixed.rk4(local, time, 1e-15, p, metrics) == StepResult::failed &&
                 time == 0.0 && local == before && ok;
            ok = wrong.rk4(local, time, 1e-15, p, metrics) == StepResult::failed &&
                 time == 0.0 && local == before && ok;
        }
        if (MPI_Comm_free(&other_comm) != MPI_SUCCESS) return false;
        return fullmag::mpi::all_ok(comm, ok);
    }
    LlgStepper stepper(op);
    if (!stepper.prepare()) return false;
    LlgParameters p{0.1, 2.211e5, {0,0,1e4}, true};
    LlgMetrics metrics{};
    double time = 0.0;
    bool ok = true;
    if (std::strcmp(mode, "--rk4") == 0 || std::strcmp(mode, "--stale") == 0) {
        const bool stale_case = std::strcmp(mode, "--stale") == 0;
        auto expected = global;
        const int steps = stale_case ? 1 : 100;
        if (stale_case) {
            const auto correct = serial_step(plan, global_mat, global, size, p, 1e-15, false);
            const auto stale = serial_step(plan, global_mat, global, size, p, 1e-15, true);
            double diff = 0;
            for (size_t i = 0; i < count; ++i) for (int c = 0; c < 3; ++c)
                diff = std::max(diff, std::abs(stale[i][c]-correct[i][c]));
            ok = size > 1 && diff > 1e-11;
        }
        for (int step = 0; step < steps; ++step) {
            expected = serial_step(plan, global_mat, expected, size, p, 1e-15, false);
            ok = stepper.rk4(local, time, 1e-15, p, metrics) == StepResult::accepted && ok;
            for (size_t i = 0; i < local.size(); ++i) for (int c = 0; c < 3; ++c)
                ok = close_to(local[i][c], expected[part.global_id(i)][c], 1e-11, 0.0) && ok;
        }
        ok = close_to(time, steps * 1e-15, 1e-27, 0.0) && ok;
        if (!stale_case) {
            // Uniform undamped precession has an analytic solution about +z.
            std::fill(local.begin(), local.end(), Vec3{1,0,0});
            time = 0.0;
            p.alpha = 0.0;
            const double dt = 1e-13;
            ok = stepper.rk4(local, time, dt, p, metrics) == StepResult::accepted && ok;
            const double theta = p.gamma0 * p.external[2] * dt;
            for (const auto& m : local) {
                ok = close_to(m[0], std::cos(theta), 1e-11, 0) && ok;
                ok = close_to(m[1], std::sin(theta), 1e-11, 0) && ok;
                ok = close_to(m[2], 0.0, 1e-11, 0) && ok;
            }
        }
    } else if (std::strcmp(mode, "--adaptive-rank") == 0) {
        // With A=0 each cell evolves independently. Only rank 1 is
        // perturbed, while all other ranks have identically zero RHS.
        std::fill(mat.begin(), mat.end(), CellMaterial{0.0, 8e5, true});
        ExchangeOperator independent(part, mat, comm);
        LlgStepper isolated(independent);
        if (!isolated.prepare()) return false;
        std::fill(local.begin(), local.end(), Vec3{0,0,1});
        const fullmag::adaptive::Policy policy{4, 1e-18, 1e-12, 0.9, 3.0, 0.2};
        p.external = {0,0,1e6};
        const auto stationary = isolated.rk45(local, time, 1e-13, p, policy, 1e-14, 1.0, false, metrics);
        ok = stationary == StepResult::accepted && metrics.normalized_error == 0.0 && ok;
        time = 0.0;
        if (rank == 1) local[0] = {1,0,0};
        const auto before = local;
        const auto result = isolated.rk45(local, time, 1e-13, p, policy, 1e-14, 1.0, false, metrics);
        ok = result == StepResult::retry && time == 0.0 && local == before &&
             metrics.normalized_error > 1.0 && metrics.dt_next < 1e-13 && ok;
        // The shared scalar policy accepts exactly the tolerance boundary.
        const auto boundary = fullmag::adaptive::decide(policy, {1e-13, 1.0, 1.0, false});
        ok = boundary.kind == fullmag::adaptive::DecisionKind::accepted && ok;
    } else if (std::strcmp(mode, "--adaptive") == 0) {
        const auto before = local;
        const fullmag::adaptive::Policy policy{4, 1e-18, 1e-12, 0.9, 3.0, 0.2};
        const auto result = stepper.rk45(local, time, 1e-13, p, policy, 1e-14, 1.0, false, metrics);
        ok = result == StepResult::retry && time == 0 && local == before &&
             metrics.normalized_error > 1.0 && metrics.dt_next < 1e-13;
    } else if (std::strcmp(mode, "--failure") == 0) {
        const auto before = local;
        if (rank == 0) local[0][0] = std::numeric_limits<double>::quiet_NaN();
        const auto result = stepper.rk4(local, time, 1e-15, p, metrics);
        ok = result == StepResult::failed && time == 0;
        if (rank != 0) ok = ok && local == before;
        else ok = ok && std::isnan(local[0][0]);
        local = before;
        const fullmag::adaptive::Policy policy{4, 1e-13, 1e-12, 0.9, 3.0, 0.2};
        const auto floor = stepper.rk45(local, time, 1e-13, p, policy, 1e-14, 1.0, false, metrics);
        ok = floor == StepResult::failed && time == 0 && local == before && ok;
    } else return false;
    // The existing RK4 CTests run this independent observation contract on
    // both two and three ranks.
    if (std::strcmp(mode, "--rk4") == 0)
        ok = evaluate_case(comm, rank, size) && ok;
    return fullmag::mpi::all_ok(comm, ok);
}
} // namespace llg_test
