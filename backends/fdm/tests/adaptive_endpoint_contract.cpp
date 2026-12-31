#include "fullmag_fdm.h"

#include <cmath>
#include <cstdio>
#include <cstdlib>
#include <cstring>
#include <limits>
#include <initializer_list>

namespace {

void check(bool condition, const char *message) {
    if (!condition) {
        std::fprintf(stderr, "FAIL: %s\n", message);
        std::exit(1);
    }
}

struct Backend {
    fullmag_fdm_backend *handle;

    explicit Backend(const fullmag_fdm_plan_desc_v2 &plan)
        : handle(fullmag_fdm_backend_create_time_policy_v2(&plan)) {
        check(handle != nullptr && fullmag_fdm_backend_last_error(handle) == nullptr,
              "create adaptive CUDA backend");
    }

    ~Backend() { fullmag_fdm_backend_destroy(handle); }
    Backend(const Backend &) = delete;
    Backend &operator=(const Backend &) = delete;
};

fullmag_fdm_plan_desc_v2 make_plan(
    fullmag_fdm_precision precision,
    fullmag_fdm_integrator integrator,
    const double *magnetization,
    double dt_min,
    double dt_max,
    double max_error,
    bool driving)
{
    fullmag_fdm_plan_desc_v2 plan{};
    plan.abi_version = FULLMAG_FDM_PLAN_DESC_ABI_V2;
    plan.struct_size = sizeof(plan);
    plan.base.grid = {1, 1, 1, 1e-9, 1e-9, 1e-9};
    plan.base.material = {8e5, 1.3e-11, 0.1, 2.211e5};
    plan.base.precision = precision;
    plan.base.integrator = integrator;
    plan.base.stats_mode = FULLMAG_FDM_STATS_NONE;
    plan.base.initial_magnetization_xyz = magnetization;
    plan.base.initial_magnetization_len = 3;
    if (driving) {
        plan.base.has_external_field = 1;
        plan.base.external_field_am[1] = 1e6;
    }
    plan.time_policy = {1, FULLMAG_FDM_ADAPTIVE_MAX_ERROR, max_error, 0.0,
                        dt_min, dt_max, 0.9, 2.0, 0.2, 0, 0.0, 0, 0.0};
    return plan;
}

void check_endpoint(fullmag_fdm_precision precision, fullmag_fdm_integrator integrator) {
    const double magnetization[] = {1.0, 0.0, 0.0};
    constexpr double target = 1e-15;
    const double above = std::nextafter(target, std::numeric_limits<double>::infinity());
    const double below = std::nextafter(target, 0.0);
    const auto plan = make_plan(precision, integrator, magnetization,
                                1e-16, 2e-15, 1e-6, false);
    {
        Backend backend(plan);
        fullmag_fdm_adaptive_batch_step_v1 steps[2]{};
        uint32_t count = 0;
        const int status = fullmag_fdm_backend_step_adaptive_batch_v1(
            backend.handle, above, target, 2, steps, 2, &count);
        check(status == FULLMAG_FDM_OK && count == 1,
              "one-ULP oversized proposal produces one accepted step");
        check(steps[0].step == 1 && steps[0].dt_seconds == target &&
                  steps[0].time_seconds == target,
              "attempt and accepted clock end exactly at the physical target");
    }
    {
        Backend backend(plan);
        fullmag_fdm_adaptive_batch_step_v1 step{};
        uint32_t count = 0;
        const int status = fullmag_fdm_backend_step_adaptive_batch_v1(
            backend.handle, below, target, 1, &step, 1, &count);
        check(status == FULLMAG_FDM_OK && count == 1 &&
                  step.dt_seconds == below && step.time_seconds == below,
              "one-ULP shorter proposal is not snapped forward");
    }
    {
        Backend backend(plan);
        fullmag_fdm_adaptive_batch_step_v1 step{};
        uint32_t count = 0;
        check(fullmag_fdm_backend_step_adaptive_batch_v1(
                  backend.handle, target, target, 1, &step, 1, &count) == FULLMAG_FDM_OK &&
                  count == 1 && step.time_seconds == target,
              "initialize a nonzero accepted clock");
        constexpr double end = 2e-15;
        const double remaining = end - target;
        const double proposal = std::nextafter(
            remaining, std::numeric_limits<double>::infinity());
        check(fullmag_fdm_backend_step_adaptive_batch_v1(
                  backend.handle, proposal, end, 1, &step, 1, &count) == FULLMAG_FDM_OK &&
                  count == 1 && step.step == 2 && step.dt_seconds == remaining &&
                  step.time_seconds == end,
              "clip one-ULP overshoot at a nonzero accepted clock");
    }
    {
        const auto floor_plan = make_plan(precision, integrator, magnetization,
                                          target, 2e-15, 1e-6, false);
        Backend backend(floor_plan);
        fullmag_fdm_adaptive_batch_step_v1 step{};
        fullmag_fdm_adaptive_batch_step_v1 before{};
        std::memset(&step, 0x5a, sizeof(step));
        std::memcpy(&before, &step, sizeof(step));
        uint32_t count = UINT32_MAX;
        const int status = fullmag_fdm_backend_step_adaptive_batch_v1(
            backend.handle, target, below, 1, &step, 1, &count);
        check(status != FULLMAG_FDM_OK && count == 0 &&
                  std::memcmp(&step, &before, sizeof(step)) == 0,
              "ordinary batch cannot cross the endpoint to satisfy dt_min");
        const int next_status = fullmag_fdm_backend_step_adaptive_batch_v1(
            backend.handle, target, target, 1, &step, 1, &count);
        check(next_status == FULLMAG_FDM_OK && count == 1 && step.step == 1 &&
                  step.time_seconds == target,
              "failed ordinary batch leaves the accepted clock and step unchanged");
    }
}

void check_rk45_stage_end(fullmag_fdm_precision precision) {
    const double magnetization[] = {1.0, 0.0, 0.0};
    constexpr double floor = 1e-12;
    constexpr double end = 5e-13;
    {
        const auto plan = make_plan(precision, FULLMAG_FDM_INTEGRATOR_DP45,
                                    magnetization, floor, floor, 1e-6, false);
        Backend backend(plan);
        fullmag_fdm_adaptive_batch_step_v1 step{};
        const int status = fullmag_fdm_backend_step_rk45_stage_end_v1(
            backend.handle, floor, end, &step);
        check(status == FULLMAG_FDM_OK && step.step == 1 &&
                  step.dt_seconds == end && step.time_seconds == end,
              "explicit RK45 stage end allows one subminimum attempt");
    }
    {
        const auto plan = make_plan(precision, FULLMAG_FDM_INTEGRATOR_DP45,
                                    magnetization, floor, floor, 1e-30, true);
        Backend backend(plan);
        double before[3]{}, after[3]{};
        check(fullmag_fdm_backend_copy_field_f64(
                  backend.handle, FULLMAG_FDM_OBSERVABLE_M, before, 3) == FULLMAG_FDM_OK,
              "read initial magnetization");
        fullmag_fdm_adaptive_batch_step_v1 step{}, untouched{};
        std::memset(&step, 0x5a, sizeof(step));
        std::memcpy(&untouched, &step, sizeof(step));
        const int status = fullmag_fdm_backend_step_rk45_stage_end_v1(
            backend.handle, floor, end, &step);
        check(status == FULLMAG_FDM_ERR_DT_MIN_EXHAUSTED &&
                  std::memcmp(&step, &untouched, sizeof(step)) == 0,
              "rejected subminimum RK45 attempt is not published");
        check(fullmag_fdm_backend_copy_field_f64(
                  backend.handle, FULLMAG_FDM_OBSERVABLE_M, after, 3) == FULLMAG_FDM_OK &&
                  std::memcmp(before, after, sizeof(before)) == 0,
              "rejected subminimum RK45 attempt restores magnetization");
        fullmag_fdm_step_transaction_telemetry_v1 transaction{};
        transaction.abi_version = FULLMAG_FDM_STEP_TRANSACTION_TELEMETRY_ABI_V1;
        transaction.struct_size = sizeof(transaction);
        check(fullmag_fdm_backend_get_step_transaction_telemetry_v1(
                  backend.handle, &transaction) == FULLMAG_FDM_OK &&
                  transaction.capture_count == 1 && transaction.rollback_count == 1 &&
                  transaction.accepted_step_index == 0,
              "rejected subminimum RK45 attempt rolls back without committing a step");
    }
}

} // namespace

int main() {
    for (const auto precision : {FULLMAG_FDM_PRECISION_SINGLE,
                                 FULLMAG_FDM_PRECISION_DOUBLE}) {
        check_endpoint(precision, FULLMAG_FDM_INTEGRATOR_RK23);
        check_endpoint(precision, FULLMAG_FDM_INTEGRATOR_DP45);
        check_rk45_stage_end(precision);
    }
    std::puts("FDM_ADAPTIVE_ENDPOINT_CONTRACT_PASS");
    return 0;
}
