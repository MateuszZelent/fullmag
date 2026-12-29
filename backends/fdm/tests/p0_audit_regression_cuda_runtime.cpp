/*
 * p0_audit_regression_cuda_runtime.cpp - targeted regression suite for the P0
 * FDM CUDA audit fixes:
 *   (a) FULLMAG_FDM_STATS_NONE mask = 0 (skips demag/energy reductions on snapshot)
 *   (b) Adaptive RK23/DP45 FSAL reuse across dt changes, discontinuity gating,
 *       adaptive CUDA Graph FSAL reuse, and context_reset_integrator_history
 *   (c) Nanosecond piecewise-linear regional field drive monotonicity + host
 *       precomputed multiplier evaluation
 *   (d) H_OE observable copy/async snapshot when !has_oersted_field or scale == 0
 *   (e) Slonczewski time expression fail-closed on non-DP45/FP32 + FSAL invalidation
 *   (f) Heterogeneous thermal alpha_field/ms_field FDT scaling + per-step RNG cache
 *   (g) Energy-density observable endpoint cache reuse
 */

#include "context.hpp"
#include "fullmag_fdm.h"
#include "fullmag_time_expression.h"
#include "../gpu/cuda/elastodynamics/elastodynamics_gpu.hpp"
#include "../gpu/cuda/integrators/fsal_policy.hpp"

#include <algorithm>
#include <array>
#include <cmath>
#include <cstdint>
#include <cstdio>
#include <cstdlib>
#include <cstring>
#include <string>
#include <vector>

namespace {

using fullmag::fdm::Context;

void check(bool condition, const char *message) {
    if (!condition) {
        std::fprintf(stderr, "FAIL: %s\n", message);
        std::exit(1);
    }
}

void check_close(double actual, double expected, double tol, const char *message) {
    if (!std::isfinite(actual) || !std::isfinite(expected) ||
        std::fabs(actual - expected) > tol) {
        std::fprintf(stderr, "FAIL: %s (actual=%.12e expected=%.12e tol=%.3e)\n",
                     message, actual, expected, tol);
        std::exit(1);
    }
}

fullmag_fdm_backend *create_checked(const fullmag_fdm_plan_desc &plan, const char *label) {
    fullmag_fdm_backend *handle = fullmag_fdm_backend_create(&plan);
    check(handle != nullptr, label);
    const char *err = fullmag_fdm_backend_last_error(handle);
    if (err != nullptr) {
        std::fprintf(stderr, "FAIL: %s: %s\n", label, err);
        fullmag_fdm_backend_destroy(handle);
        std::exit(1);
    }
    return handle;
}

fullmag_fdm_endpoint_cache_telemetry_v1 query_endpoint_cache(fullmag_fdm_backend *handle) {
    fullmag_fdm_endpoint_cache_telemetry_v1 t{};
    t.abi_version = FULLMAG_FDM_ENDPOINT_CACHE_TELEMETRY_ABI_V1;
    t.struct_size = sizeof(t);
    check(fullmag_fdm_backend_get_endpoint_cache_telemetry_v1(handle, &t) == FULLMAG_FDM_OK,
          "endpoint cache telemetry query failed");
    return t;
}

fullmag_fdm_fsal_telemetry_v2 query_fsal(fullmag_fdm_backend *handle) {
    fullmag_fdm_fsal_telemetry_v2 t{};
    t.abi_version = FULLMAG_FDM_FSAL_TELEMETRY_ABI_V2;
    t.struct_size = sizeof(t);
    check(fullmag_fdm_backend_get_fsal_telemetry_v2(handle, &t) == FULLMAG_FDM_OK,
          "FSAL telemetry v2 query failed");
    return t;
}

fullmag_fdm_local_pipeline_telemetry_v1 query_local_pipeline(fullmag_fdm_backend *handle) {
    fullmag_fdm_local_pipeline_telemetry_v1 t{};
    t.abi_version = FULLMAG_FDM_LOCAL_PIPELINE_TELEMETRY_ABI_V1;
    t.struct_size = sizeof(t);
    check(fullmag_fdm_backend_get_local_pipeline_telemetry_v1(handle, &t) == FULLMAG_FDM_OK,
          "local pipeline telemetry query failed");
    return t;
}

fullmag_fdm_plan_desc make_simple_plan(
    uint32_t nx,
    fullmag_fdm_precision precision,
    fullmag_fdm_integrator integrator,
    const std::vector<double> &m0,
    const std::vector<uint8_t> &active_mask)
{
    fullmag_fdm_plan_desc plan{};
    plan.grid = {nx, 1, 1, 5.0e-9, 5.0e-9, 5.0e-9};
    plan.material = {8.0e5, 1.3e-11, 0.1, 2.211e5};
    plan.precision = precision;
    plan.integrator = integrator;
    plan.enable_exchange = 0;
    plan.enable_demag = 0;
    plan.has_external_field = 1;
    plan.external_field_am[2] = 5.0e4;
    plan.initial_magnetization_xyz = m0.data();
    plan.initial_magnetization_len = m0.size();
    plan.active_mask = active_mask.data();
    plan.active_mask_len = active_mask.size();
    plan.adaptive_max_error = 1.0e-4;
    plan.adaptive_dt_min = 1.0e-18;
    plan.adaptive_dt_max = 1.0e-10;
    plan.adaptive_headroom = 0.8;
    plan.stats_mode = FULLMAG_FDM_STATS_FULL;
    plan.stats_stride = 1;
    return plan;
}

// (a) FULLMAG_FDM_STATS_NONE returns mask = 0 and skips field/energy reductions.
void test_stats_none_mask_is_zero() {
    const std::vector<double> m0 = {1.0, 0.0, 0.0, 0.8, 0.6, 0.0, 0.6, 0.8, 0.0, 0.0, 1.0, 0.0};
    const std::vector<uint8_t> active(4, 1);
    auto plan = make_simple_plan(
        4, FULLMAG_FDM_PRECISION_DOUBLE, FULLMAG_FDM_INTEGRATOR_HEUN, m0, active);
    plan.enable_exchange = 1;
    plan.stats_mode = FULLMAG_FDM_STATS_NONE;
    auto *handle = create_checked(plan, "stats_none create");

    fullmag_fdm_step_stats step_stats{};
    check(fullmag_fdm_backend_step(handle, 1.0e-14, &step_stats) == FULLMAG_FDM_OK,
          "stats_none step failed");
    const auto before = query_endpoint_cache(handle);

    fullmag_fdm_step_stats snap{};
    check(fullmag_fdm_backend_snapshot_stats(handle, &snap) == FULLMAG_FDM_OK,
          "stats_none snapshot failed");
    const auto after = query_endpoint_cache(handle);

    check(snap.step == 1 && snap.time_seconds == 1.0e-14 && snap.dt_seconds == 1.0e-14,
          "STATS_NONE snapshot lost step/time/dt metadata");
    check(snap.exchange_energy_joules == 0.0 && snap.external_energy_joules == 0.0 &&
              snap.total_energy_joules == 0.0 &&
              snap.max_effective_field_amplitude == 0.0 &&
              snap.max_torque_Apm == 0.0 && snap.max_rhs_amplitude == 0.0,
          "STATS_NONE snapshot populated non-zero diagnostic reductions");
    check(after.exchange_evaluation_count == before.exchange_evaluation_count &&
              after.demag_evaluation_count == before.demag_evaluation_count &&
              after.effective_field_evaluation_count == before.effective_field_evaluation_count &&
              after.energy_reduction_count == before.energy_reduction_count,
          "STATS_NONE snapshot triggered GPU field or energy reductions");

    // Switching explicitly to FULL computes diagnostics on demand.
    fullmag_fdm_stats_policy_v1 full_policy{};
    full_policy.abi_version = FULLMAG_FDM_STATS_POLICY_ABI_V1;
    full_policy.struct_size = sizeof(full_policy);
    full_policy.mode = FULLMAG_FDM_STATS_FULL;
    full_policy.stride = 1;
    check(fullmag_fdm_backend_set_stats_policy_v1(handle, &full_policy) == FULLMAG_FDM_OK,
          "switching to STATS_FULL failed");
    fullmag_fdm_step_stats full_snap{};
    check(fullmag_fdm_backend_snapshot_stats(handle, &full_snap) == FULLMAG_FDM_OK,
          "STATS_FULL snapshot failed");
    check(full_snap.max_effective_field_amplitude > 0.0 &&
              full_snap.max_torque_Apm > 0.0 &&
              full_snap.max_rhs_amplitude > 0.0 &&
              full_snap.total_energy_joules != 0.0,
          "STATS_FULL snapshot did not compute diagnostics after STATS_NONE");

    fullmag_fdm_backend_destroy(handle);
    std::puts("PASS: (a) STATS_NONE mask=0 skips reductions");
}

// (b) FSAL policy unit checks + adaptive RK23/DP45 FSAL reuse across dt changes,
//     discontinuity gating, adaptive CUDA graph FSAL reuse, and history reset.
void test_fsal_policy_and_adaptive_graph_reuse() {
    // Pure policy check: dt change does NOT invalidate FSAL, time mismatch DOES.
    fullmag::fdm::FsalReuseInput input{};
    input.cache_valid = true;
    input.temperature = 0.0;
    input.waveform_discontinuity = false;
    input.cached = {10, fullmag::fdm::fsal_double_bits(1.0e-12),
                    fullmag::fdm::fsal_double_bits(1.0e-14), 1, 1, 1, 1, 1, 2, 1};
    input.requested = input.cached;
    input.requested.accepted_dt_bits = fullmag::fdm::fsal_double_bits(3.5e-14);
    const auto dt_changed = fullmag::fdm::rhs_allows_fsal_reuse(input);
    check(dt_changed.allowed &&
              dt_changed.reason == FULLMAG_FDM_FSAL_INVALIDATION_NONE,
          "FSAL policy falsely invalidated cache when only candidate dt changed");

    input.requested.accepted_time_bits = fullmag::fdm::fsal_double_bits(2.0e-12);
    const auto time_changed = fullmag::fdm::rhs_allows_fsal_reuse(input);
    check(!time_changed.allowed &&
              time_changed.reason == FULLMAG_FDM_FSAL_INVALIDATION_TIME_MISMATCH,
          "FSAL policy failed to reject accepted_time_bits mismatch");

    // Check context_reset_integrator_history clears adaptive PI controller state.
    Context dummy{};
    dummy.adaptive_has_previous_error = true;
    dummy.adaptive_previous_error = 0.42;
    dummy.fsal_valid = true;
    fullmag::fdm::context_reset_integrator_history(dummy);
    check(!dummy.adaptive_has_previous_error && dummy.adaptive_previous_error == 0.0 &&
              !dummy.fsal_valid,
          "context_reset_integrator_history did not clear PI adaptive controller history");

    const std::vector<double> m0 = {1.0, 0.0, 0.0, 0.8, 0.6, 0.0};
    const std::vector<uint8_t> active(2, 1);

    // Runtime check for RK23 and DP45 (both non-graph STATS_FULL and graph STATS_NONE):
    // Step 1 with dt1, Step 2 with dt2 != dt1 -> FSAL MUST be reused!
    for (auto integrator : {FULLMAG_FDM_INTEGRATOR_RK23, FULLMAG_FDM_INTEGRATOR_DP45}) {
        for (auto stats_mode : {FULLMAG_FDM_STATS_FULL, FULLMAG_FDM_STATS_NONE}) {
            auto plan = make_simple_plan(
                2, FULLMAG_FDM_PRECISION_DOUBLE, integrator, m0, active);
            plan.stats_mode = stats_mode;
            auto *handle = create_checked(plan, "fsal dt-change create");
            fullmag_fdm_step_stats stats{};
            check(fullmag_fdm_backend_step(handle, 1.0e-14, &stats) == FULLMAG_FDM_OK,
                  "fsal step 1 failed");
            const auto t1 = query_fsal(handle);
            check(t1.fsal_reused == 0, "first step cannot reuse empty FSAL cache");

            const auto lp1 = query_local_pipeline(handle);
            check(fullmag_fdm_backend_step(handle, 2.5e-14, &stats) == FULLMAG_FDM_OK,
                  "fsal step 2 with changed dt failed");
            const auto t2 = query_fsal(handle);
            check(t2.fsal_reused == 1 && t2.rhs_evaluations_saved >= 1,
                  "adaptive RK23/DP45 failed to reuse FSAL across dt change");

            if (stats_mode == FULLMAG_FDM_STATS_NONE) {
                const auto lp2 = query_local_pipeline(handle);
                const uint64_t expected_saved_step_stages =
                    integrator == FULLMAG_FDM_INTEGRATOR_DP45 ? 6U : 3U;
                check(lp2.graph_fused_field_rhs_execution_count -
                          lp1.graph_fused_field_rhs_execution_count ==
                          expected_saved_step_stages,
                      "adaptive CUDA Graph did not skip Stage 1 k1 on FSAL hit");
            }
            fullmag_fdm_backend_destroy(handle);
        }
    }

    // Adaptive CUDA Graph batch FSAL reuse across multiple steps and across two batches.
    {
        auto plan = make_simple_plan(
            2, FULLMAG_FDM_PRECISION_DOUBLE, FULLMAG_FDM_INTEGRATOR_DP45, m0, active);
        plan.stats_mode = FULLMAG_FDM_STATS_NONE;
        // Cap dt_max below target_time/4 so both 4-step batches execute all 4
        // steps while still exercising candidate dt growth (1e-14 -> 2e-14).
        plan.adaptive_dt_max = 2.0e-14;
        auto *handle = create_checked(plan, "adaptive batch fsal create");
        std::array<fullmag_fdm_adaptive_batch_step_v1, 4> batch_steps{};
        uint32_t accepted = 0;
        check(fullmag_fdm_backend_step_adaptive_batch_v1(
                  handle, 1.0e-14, 1.0e-11, 4, batch_steps.data(), 4, &accepted) ==
                  FULLMAG_FDM_OK && accepted == 4,
              "first adaptive graph batch failed");
        const auto after_batch1 = query_fsal(handle);
        check(after_batch1.rhs_evaluations_saved == 3,
              "4-step adaptive graph batch did not reuse FSAL on steps 2..4");

        accepted = 0;
        check(fullmag_fdm_backend_step_adaptive_batch_v1(
                  handle, 1.5e-14, 2.0e-11, 4, batch_steps.data(), 4, &accepted) ==
                  FULLMAG_FDM_OK && accepted == 4,
              "second adaptive graph batch failed");
        const auto after_batch2 = query_fsal(handle);
        check(after_batch2.rhs_evaluations_saved == 7,
              "second adaptive graph batch did not reuse FSAL from batch 1 + internal steps");
        fullmag_fdm_backend_destroy(handle);
    }

    // Discontinuity gating: smooth sinusoidal Oersted (kind == 1) ALLOWS FSAL reuse;
    // discontinuous pulse Oersted (kind == 2) INVALIDATES FSAL.
    {
        auto plan = make_simple_plan(
            2, FULLMAG_FDM_PRECISION_DOUBLE, FULLMAG_FDM_INTEGRATOR_DP45, m0, active);
        plan.has_oersted_cylinder = 1;
        plan.oersted_current = 1.0;
        plan.oersted_radius = 10.0e-9;
        plan.oersted_axis[2] = 1.0;
        plan.oersted_time_dep_kind = 1; // sinusoidal (smooth)
        plan.oersted_time_dep_freq = 1.0e9;
        plan.oersted_time_dep_offset = 0.5;
        auto *smooth = create_checked(plan, "smooth sinusoidal oersted create");
        fullmag_fdm_step_stats stats{};
        check(fullmag_fdm_backend_step(smooth, 1.0e-14, &stats) == FULLMAG_FDM_OK,
              "smooth oersted step 1 failed");
        check(fullmag_fdm_backend_step(smooth, 1.5e-14, &stats) == FULLMAG_FDM_OK,
              "smooth oersted step 2 failed");
        const auto smooth_fsal = query_fsal(smooth);
        check(smooth_fsal.fsal_reused == 1 && smooth_fsal.rhs_evaluations_saved == 1,
              "smooth sinusoidal Oersted (kind==1) should reuse FSAL");
        fullmag_fdm_backend_destroy(smooth);

        plan.oersted_time_dep_kind = 2; // pulse (discontinuous)
        plan.oersted_time_dep_t_on = 0.0;
        plan.oersted_time_dep_t_off = 1.0e-12;
        auto *pulse = create_checked(plan, "pulse oersted create");
        check(fullmag_fdm_backend_step(pulse, 1.0e-14, &stats) == FULLMAG_FDM_OK,
              "pulse oersted step 1 failed");
        check(fullmag_fdm_backend_step(pulse, 1.5e-14, &stats) == FULLMAG_FDM_OK,
              "pulse oersted step 2 failed");
        const auto pulse_fsal = query_fsal(pulse);
        check(pulse_fsal.fsal_reused == 0 &&
                  pulse_fsal.fsal_invalidation_reason ==
                      FULLMAG_FDM_FSAL_INVALIDATION_WAVEFORM_DISCONTINUITY,
              "discontinuous pulse Oersted (kind==2) must invalidate FSAL");
        fullmag_fdm_backend_destroy(pulse);
    }

    // Regional PULSE drive must also mark waveform_discontinuity and skip FSAL reuse.
    {
        auto plan = make_simple_plan(
            2, FULLMAG_FDM_PRECISION_DOUBLE, FULLMAG_FDM_INTEGRATOR_DP45, m0, active);
        auto *handle = create_checked(plan, "regional pulse fsal create");
        const std::vector<double> basis = {1.0e4, 0.0, 0.0, 1.0e4, 0.0, 0.0};
        fullmag_fdm_regional_field_drive_desc_v3 drive{};
        drive.drive.drive.abi_version = FULLMAG_FDM_REGIONAL_FIELD_DRIVES_ABI_V3;
        drive.drive.drive.struct_size = sizeof(drive);
        drive.drive.drive.field_xyz = basis.data();
        drive.drive.drive.field_len = basis.size();
        drive.drive.drive.waveform = FULLMAG_FDM_REGIONAL_FIELD_DRIVE_PULSE;
        drive.drive.drive.time_origin = FULLMAG_FDM_REGIONAL_FIELD_DRIVE_STAGE_LOCAL;
        drive.drive.drive.t_on_s = 0.0;
        drive.drive.drive.t_off_s = 1.0e-12;
        check(fullmag_fdm_backend_set_regional_field_drives_v3(handle, &drive, 1) ==
                  FULLMAG_FDM_OK,
              "regional pulse drive upload failed");
        fullmag_fdm_step_stats stats{};
        check(fullmag_fdm_backend_step(handle, 1.0e-14, &stats) == FULLMAG_FDM_OK,
              "regional pulse step 1 failed");
        check(fullmag_fdm_backend_step(handle, 1.5e-14, &stats) == FULLMAG_FDM_OK,
              "regional pulse step 2 failed");
        const auto t = query_fsal(handle);
        check(t.fsal_reused == 0 &&
                  t.fsal_invalidation_reason ==
                      FULLMAG_FDM_FSAL_INVALIDATION_WAVEFORM_DISCONTINUITY,
              "regional PULSE drive must invalidate FSAL");
        fullmag_fdm_backend_destroy(handle);
    }

    std::puts("PASS: (b) FSAL dt-reuse, discontinuity gating, adaptive graph FSAL, and history reset");
}

// (c) Nanosecond PWL monotonicity + multi-drive PWL + host-precomputed value check.
void test_pwl_monotonicity_and_host_precomputed_drives() {
    const std::vector<double> m0 = {1.0, 0.0, 0.0};
    const std::vector<uint8_t> active = {1};
    auto plan = make_simple_plan(
        1, FULLMAG_FDM_PRECISION_DOUBLE, FULLMAG_FDM_INTEGRATOR_HEUN, m0, active);
    plan.has_external_field = 0;

    // 1. Nanosecond knots after amplitude value 1.0 + second drive starting at t=0.0.
    {
        auto *handle = create_checked(plan, "pwl nanosecond create");
        const double basis0[3] = {100.0, 0.0, 0.0};
        const double basis1[3] = {0.0, 200.0, 0.0};
        // t = 1e-9 after value = 1.0 previously failed due to comparing against value!
        const double pwl0[6] = {0.0, 1.0, 1.0e-9, 2.0, 2.0e-9, 0.5};
        // Drive 1 starts at t = 0.0 <= 0.5 (previously failed across drives!).
        const double pwl1[4] = {0.0, 3.0, 5.0e-10, 4.0};

        std::array<fullmag_fdm_regional_field_drive_desc_v3, 2> drives{};
        drives[0].drive.drive.abi_version = FULLMAG_FDM_REGIONAL_FIELD_DRIVES_ABI_V3;
        drives[0].drive.drive.struct_size = sizeof(drives[0]);
        drives[0].drive.drive.field_xyz = basis0;
        drives[0].drive.drive.field_len = 3;
        drives[0].drive.drive.waveform = FULLMAG_FDM_REGIONAL_FIELD_DRIVE_PIECEWISE_LINEAR;
        drives[0].drive.drive.time_origin = FULLMAG_FDM_REGIONAL_FIELD_DRIVE_STAGE_LOCAL;
        drives[0].drive.drive.piecewise_points = pwl0;
        drives[0].drive.drive.piecewise_point_count = 3;

        drives[1].drive.drive.abi_version = FULLMAG_FDM_REGIONAL_FIELD_DRIVES_ABI_V3;
        drives[1].drive.drive.struct_size = sizeof(drives[1]);
        drives[1].drive.drive.field_xyz = basis1;
        drives[1].drive.drive.field_len = 3;
        drives[1].drive.drive.waveform = FULLMAG_FDM_REGIONAL_FIELD_DRIVE_PIECEWISE_LINEAR;
        drives[1].drive.drive.time_origin = FULLMAG_FDM_REGIONAL_FIELD_DRIVE_STAGE_LOCAL;
        drives[1].drive.drive.piecewise_points = pwl1;
        drives[1].drive.drive.piecewise_point_count = 2;

        check(fullmag_fdm_backend_set_regional_field_drives_v3(
                  handle, drives.data(), static_cast<uint32_t>(drives.size())) ==
                  FULLMAG_FDM_OK,
              "nanosecond multi-drive PWL upload was wrongly rejected");

        double h_eff[3]{};
        check(fullmag_fdm_backend_copy_field_f64(
                  handle, FULLMAG_FDM_OBSERVABLE_H_EFF, h_eff, 3) == FULLMAG_FDM_OK,
              "copy H_eff for PWL failed");
        check_close(h_eff[0], 100.0, 1.0e-9, "PWL drive 0 H_eff.x at t=0");
        check_close(h_eff[1], 600.0, 1.0e-9, "PWL drive 1 H_eff.y at t=0");
        check_close(h_eff[2], 0.0, 1.0e-9, "PWL H_eff.z at t=0");

        // Advance to t = 5e-10 (midpoint of pwl0[0..1] -> 1.5, endpoint of pwl1 -> 4.0).
        fullmag_fdm_step_stats stats{};
        check(fullmag_fdm_backend_step(handle, 5.0e-10, &stats) == FULLMAG_FDM_OK,
              "PWL step failed");
        check(fullmag_fdm_backend_copy_field_f64(
                  handle, FULLMAG_FDM_OBSERVABLE_H_EFF, h_eff, 3) == FULLMAG_FDM_OK,
              "copy H_eff for PWL at t=5e-10 failed");
        check_close(h_eff[0], 150.0, 1.0e-9, "PWL drive 0 H_eff.x at t=5e-10");
        check_close(h_eff[1], 800.0, 1.0e-9, "PWL drive 1 H_eff.y at t=5e-10");
        fullmag_fdm_backend_destroy(handle);
    }

    // 2. Non-monotonic times within the same drive must still be rejected.
    {
        auto *handle = create_checked(plan, "pwl non-monotonic create");
        const double basis[3] = {100.0, 0.0, 0.0};
        const double bad_pwl[6] = {0.0, 1.0, 2.0e-9, 2.0, 1.0e-9, 3.0};
        fullmag_fdm_regional_field_drive_desc_v3 drive{};
        drive.drive.drive.abi_version = FULLMAG_FDM_REGIONAL_FIELD_DRIVES_ABI_V3;
        drive.drive.drive.struct_size = sizeof(drive);
        drive.drive.drive.field_xyz = basis;
        drive.drive.drive.field_len = 3;
        drive.drive.drive.waveform = FULLMAG_FDM_REGIONAL_FIELD_DRIVE_PIECEWISE_LINEAR;
        drive.drive.drive.time_origin = FULLMAG_FDM_REGIONAL_FIELD_DRIVE_STAGE_LOCAL;
        drive.drive.drive.piecewise_points = bad_pwl;
        drive.drive.drive.piecewise_point_count = 3;
        check(fullmag_fdm_backend_set_regional_field_drives_v3(handle, &drive, 1) ==
                  FULLMAG_FDM_ERR_INVALID,
              "non-monotonic PWL drive must be rejected");
        fullmag_fdm_backend_destroy(handle);
    }

    std::puts("PASS: (c) nanosecond PWL validation and host-precomputed multipliers");
}

// (d) H_OE copy and async snapshot when !has_oersted_field and when scale == 0.
void test_h_oe_null_safe_and_zero_scale() {
    const std::vector<double> m0 = {1.0, 0.0, 0.0, 0.0, 1.0, 0.0};
    const std::vector<uint8_t> active = {1, 1};

    for (auto precision : {FULLMAG_FDM_PRECISION_DOUBLE, FULLMAG_FDM_PRECISION_SINGLE}) {
        // Case 1: !has_oersted_field
        auto plan = make_simple_plan(2, precision, FULLMAG_FDM_INTEGRATOR_HEUN, m0, active);
        plan.has_oersted_cylinder = 0;
        auto *handle = create_checked(plan, "h_oe absent create");

        std::vector<double> out_f64(6, 123.0);
        check(fullmag_fdm_backend_copy_field_f64(
                  handle, FULLMAG_FDM_OBSERVABLE_H_OE, out_f64.data(), out_f64.size()) ==
                  FULLMAG_FDM_OK,
              "copy H_OE f64 failed when !has_oersted_field");
        for (double v : out_f64) check(v == 0.0, "H_OE f64 non-zero when !has_oersted_field");

        std::vector<float> out_f32(6, 123.0f);
        check(fullmag_fdm_backend_copy_field_f32(
                  handle, FULLMAG_FDM_OBSERVABLE_H_OE, out_f32.data(), out_f32.size()) ==
                  FULLMAG_FDM_OK,
              "copy H_OE f32 failed when !has_oersted_field");
        for (float v : out_f32) check(v == 0.0f, "H_OE f32 non-zero when !has_oersted_field");

        auto *snap = fullmag_fdm_backend_begin_field_snapshot(
            handle, FULLMAG_FDM_OBSERVABLE_H_OE);
        check(snap != nullptr, "async H_OE snapshot failed when !has_oersted_field");
        const void *data = nullptr;
        uint64_t bytes = 0;
        fullmag_fdm_snapshot_desc desc{};
        check(fullmag_fdm_field_snapshot_wait(snap, &data, &bytes, &desc) == FULLMAG_FDM_OK,
              "async H_OE snapshot wait failed when !has_oersted_field");
        check(data != nullptr && bytes == 6 * (precision == FULLMAG_FDM_PRECISION_DOUBLE
                                                   ? sizeof(double)
                                                   : sizeof(float)),
              "async H_OE snapshot byte count mismatch");
        fullmag_fdm_field_snapshot_destroy(snap);
        fullmag_fdm_backend_destroy(handle);

        // Case 2: has_oersted_field == true, pulse off at t = 0 -> scale == 0.0
        auto pulse_plan = plan;
        pulse_plan.has_oersted_cylinder = 1;
        pulse_plan.oersted_current = 2.0;
        pulse_plan.oersted_radius = 10.0e-9;
        pulse_plan.oersted_axis[2] = 1.0;
        pulse_plan.oersted_time_dep_kind = 2;
        pulse_plan.oersted_time_dep_t_on = 1.0e-9;
        pulse_plan.oersted_time_dep_t_off = 2.0e-9;
        auto *pulse_handle = create_checked(pulse_plan, "h_oe zero-scale create");

        out_f64.assign(6, 77.0);
        check(fullmag_fdm_backend_copy_field_f64(
                  pulse_handle, FULLMAG_FDM_OBSERVABLE_H_OE, out_f64.data(), out_f64.size()) ==
                  FULLMAG_FDM_OK,
              "copy H_OE f64 failed when scale == 0");
        for (double v : out_f64) check(v == 0.0, "H_OE f64 non-zero when scale == 0");

        auto *pulse_snap = fullmag_fdm_backend_begin_field_snapshot(
            pulse_handle, FULLMAG_FDM_OBSERVABLE_H_OE);
        check(pulse_snap != nullptr, "async H_OE snapshot failed when scale == 0");
        check(fullmag_fdm_field_snapshot_wait(pulse_snap, &data, &bytes, &desc) ==
                  FULLMAG_FDM_OK,
              "async H_OE snapshot wait failed when scale == 0");
        if (precision == FULLMAG_FDM_PRECISION_DOUBLE) {
            const auto *vals = static_cast<const double *>(data);
            for (size_t i = 0; i < 6; ++i) check(vals[i] == 0.0, "async H_OE f64 non-zero at scale==0");
        } else {
            const auto *vals = static_cast<const float *>(data);
            for (size_t i = 0; i < 6; ++i) check(vals[i] == 0.0f, "async H_OE f32 non-zero at scale==0");
        }
        fullmag_fdm_field_snapshot_destroy(pulse_snap);
        fullmag_fdm_backend_destroy(pulse_handle);
    }

    std::puts("PASS: (d) H_OE copy and async snapshot safe when absent or scale==0");
}

// (e) Slonczewski time expressions require a supported single-grid FP64 RK
// integrator. Binding invalidates FSAL and bumps source/field revisions.
void test_slonczewski_time_expression_validation_and_fsal() {
    const std::vector<double> m0 = {1.0, 0.0, 0.0};
    const std::vector<uint8_t> active = {1};
    const double onset = 1.0e-13;
    const double program[] = {
        FULLMAG_TIME_OP_LOAD_T, FULLMAG_TIME_OP_PUSH, onset,
        FULLMAG_TIME_OP_SUB, FULLMAG_TIME_OP_HEAVISIDE, FULLMAG_TIME_OP_RETURN,
    };
    const uint64_t program_words = sizeof(program) / sizeof(program[0]);

    auto make_slonczewski_plan = [&](fullmag_fdm_precision precision,
                                     fullmag_fdm_integrator integrator) {
        auto plan = make_simple_plan(1, precision, integrator, m0, active);
        plan.current_density_z = 1.0e11;
        plan.stt_degree = 0.5;
        plan.stt_p_z = 1.0;
        plan.stt_lambda = 1.5;
        plan.stt_free_layer_thickness = 2.0e-9;
        plan.stt_current_sign = 1.0;
        return plan;
    };

    const fullmag_fdm_integrator all_integrators[] = {
        FULLMAG_FDM_INTEGRATOR_HEUN,
        FULLMAG_FDM_INTEGRATOR_RK4,
        FULLMAG_FDM_INTEGRATOR_RK23,
        FULLMAG_FDM_INTEGRATOR_DP45,
        FULLMAG_FDM_INTEGRATOR_ABM3,
    };

    // FP32 must still fail closed across all single-grid integrators.
    for (const auto integrator : all_integrators) {
        auto *handle = create_checked(
            make_slonczewski_plan(FULLMAG_FDM_PRECISION_SINGLE, integrator),
            "unsupported FP32 slonczewski time expr create");
        const int rc = fullmag_fdm_backend_set_slonczewski_time_expression_v1(
            handle, program, program_words, 0.0, &onset, 1);
        check(rc == FULLMAG_FDM_ERR_INVALID,
              "Slonczewski time expression must fail closed on FP32");
        const char *err = fullmag_fdm_backend_last_error(handle);
        check(err != nullptr &&
                  std::string(err).find("slonczewski_time_expression_unsupported") !=
                      std::string::npos,
              "Slonczewski rejection missing stable reason code");
        fullmag_fdm_backend_destroy(handle);
    }

    // ABM3 requires a constant source and must reject a time expression.
    {
        auto *handle = create_checked(
            make_slonczewski_plan(FULLMAG_FDM_PRECISION_DOUBLE, FULLMAG_FDM_INTEGRATOR_ABM3),
            "unsupported ABM3 slonczewski time expr create");
        check(fullmag_fdm_backend_set_slonczewski_time_expression_v1(
                  handle, program, program_words, 0.0, &onset, 1) == FULLMAG_FDM_ERR_INVALID,
              "Slonczewski time expression must fail closed on ABM3");
        const char *err = fullmag_fdm_backend_last_error(handle);
        check(err != nullptr &&
                  std::string(err).find("slonczewski_time_expression_unsupported") != std::string::npos,
              "ABM3 Slonczewski rejection missing stable reason code");
        fullmag_fdm_backend_destroy(handle);
    }

    // Supported single-grid FP64 RK integrators bump revisions and invalidate FSAL.
    for (const auto integrator : all_integrators) {
        if (integrator == FULLMAG_FDM_INTEGRATOR_ABM3) continue;
        auto *handle = create_checked(
            make_slonczewski_plan(FULLMAG_FDM_PRECISION_DOUBLE, integrator),
            "supported FP64 slonczewski time expr create");
        auto *ctx = reinterpret_cast<Context *>(handle);
        ctx->fsal_valid = true;
        const uint64_t src_rev_before = ctx->rhs_source_revision;
        const uint64_t fld_rev_before = ctx->rhs_field_revision;
        check(fullmag_fdm_backend_set_slonczewski_time_expression_v1(
                  handle, program, program_words, 0.0, &onset, 1) == FULLMAG_FDM_OK,
              "Slonczewski time expression failed on FP64 single-grid integrator");
        check(!ctx->fsal_valid &&
                  ctx->rhs_source_revision == src_rev_before + 1 &&
                  ctx->rhs_field_revision == fld_rev_before + 1,
              "Slonczewski time expression did not bump revisions and invalidate FSAL");
        fullmag_fdm_backend_destroy(handle);
    }

    std::puts("PASS: (e) Slonczewski time expression rejection and supported FP64 RK FSAL invalidation");
}

// (f) Heterogeneous thermal alpha_field/ms_field FDT scaling + per-step RNG cache.
void test_heterogeneous_thermal_scaling_and_rng_cache() {
    const std::vector<double> m0 = {1.0, 0.0, 0.0, 1.0, 0.0, 0.0, 1.0, 0.0, 0.0};
    const std::vector<uint8_t> active = {1, 1, 1};
    const double alpha0 = 0.02;
    const double ms0 = 8.0e5;
    // Cell 0: (alpha0, ms0) -> ratio 1.0
    // Cell 1: (16 * alpha0, ms0 / 4) -> sigma ratio = sqrt(16 * 4) = 8.0
    // Cell 2: (0.0, ms0) -> sigma ratio = 0.0
    const std::vector<double> alpha_field = {alpha0, 16.0 * alpha0, 0.0};
    const std::vector<double> ms_field = {ms0, ms0 / 4.0, ms0};

    for (auto precision : {FULLMAG_FDM_PRECISION_DOUBLE, FULLMAG_FDM_PRECISION_SINGLE}) {
        auto uniform_plan = make_simple_plan(
            3, precision, FULLMAG_FDM_INTEGRATOR_DP45, m0, active);
        uniform_plan.material.damping = alpha0;
        uniform_plan.material.saturation_magnetisation = ms0;
        uniform_plan.has_external_field = 0;
        uniform_plan.temperature = 300.0;
        uniform_plan.thermal_seed = 424242ULL;
        uniform_plan.stats_mode = FULLMAG_FDM_STATS_NONE;

        auto hetero_plan = uniform_plan;
        hetero_plan.alpha_field = alpha_field.data();
        hetero_plan.alpha_field_len = alpha_field.size();
        hetero_plan.ms_field = ms_field.data();
        hetero_plan.ms_field_len = ms_field.size();

        auto *uniform_handle = create_checked(uniform_plan, "uniform thermal create");
        auto *hetero_handle = create_checked(hetero_plan, "hetero thermal create");

        std::vector<double> h_uniform(9, 0.0);
        std::vector<double> h_hetero(9, 0.0);
        check(fullmag_fdm_backend_copy_field_f64(
                  uniform_handle, FULLMAG_FDM_OBSERVABLE_H_EFF,
                  h_uniform.data(), h_uniform.size()) == FULLMAG_FDM_OK,
              "uniform thermal H_eff copy failed");
        check(fullmag_fdm_backend_copy_field_f64(
                  hetero_handle, FULLMAG_FDM_OBSERVABLE_H_EFF,
                  h_hetero.data(), h_hetero.size()) == FULLMAG_FDM_OK,
              "hetero thermal H_eff copy failed");

        const double tol = precision == FULLMAG_FDM_PRECISION_DOUBLE ? 1.0e-9 : 1.0e-4;
        double cell0_norm = 0.0;
        double cell1_norm = 0.0;
        for (int c = 0; c < 3; ++c) {
            cell0_norm += std::fabs(h_uniform[c]);
            cell1_norm += std::fabs(h_uniform[3 + c]);
            // Cell 0 matches uniform exactly (scale 1.0).
            check_close(h_hetero[c], h_uniform[c],
                        tol * std::max(1.0, std::fabs(h_uniform[c])),
                        "hetero thermal cell 0 mismatch vs uniform");
            // Cell 1 scales by exact Brown FDT factor sqrt((16*alpha0)/(ms0/4)) / sqrt(alpha0/ms0) = 8.0.
            check_close(h_hetero[3 + c], 8.0 * h_uniform[3 + c],
                        tol * std::max(1.0, 8.0 * std::fabs(h_uniform[3 + c])),
                        "hetero thermal cell 1 did not scale by sqrt(alpha_i / ms_i)");
            // Cell 2 has alpha_i == 0 -> exact zero thermal noise.
            check(h_hetero[6 + c] == 0.0, "hetero thermal cell with alpha==0 produced noise");
        }
        check(cell0_norm > 0.0 && cell1_norm > 0.0,
              "thermal noise field unexpectedly vanished");

        // Verify per-step RNG cache: 1 multi-stage DP45 step draws 3*cell_count ONCE
        // (not 6x or 7x). Note backend_create calls context_refresh_observables once
        // at default current_dt=1e-13; capture that baseline before stepping at dt=1e-14.
        auto *step_handle = create_checked(hetero_plan, "thermal rng cache step create");
        auto *step_ctx = reinterpret_cast<Context *>(step_handle);
        step_ctx->adaptive_enabled = false;
        const auto fsal0 = query_fsal(step_handle);
        fullmag_fdm_step_stats stats{};
        check(fullmag_fdm_backend_step(step_handle, 1.0e-14, &stats) == FULLMAG_FDM_OK,
              "thermal step 1 failed");
        const auto fsal1 = query_fsal(step_handle);
        check(fsal1.thermal_rng_draws - fsal0.thermal_rng_draws == 9ULL,
              "thermal DP45 step 1 drew RNG more than once per step");
        check(fullmag_fdm_backend_step(step_handle, 1.0e-14, &stats) == FULLMAG_FDM_OK,
              "thermal step 2 failed");
        const auto fsal2 = query_fsal(step_handle);
        check(fsal2.thermal_rng_draws - fsal1.thermal_rng_draws == 9ULL,
              "thermal DP45 step 2 did not draw exactly once for the new step");

        fullmag_fdm_backend_destroy(step_handle);
        fullmag_fdm_backend_destroy(hetero_handle);
        fullmag_fdm_backend_destroy(uniform_handle);
    }

    std::puts("PASS: (f) heterogeneous thermal alpha/ms scaling + per-step RNG cache");
}

// (g) context_refresh_energy_density_observable reuses valid endpoint_field_cache.
void test_energy_density_reuses_endpoint_cache() {
    const std::vector<double> m0 = {1.0, 0.0, 0.0, 0.8, 0.6, 0.0, 0.6, 0.8, 0.0, 0.0, 1.0, 0.0};
    const std::vector<uint8_t> active(4, 1);
    auto plan = make_simple_plan(
        4, FULLMAG_FDM_PRECISION_DOUBLE, FULLMAG_FDM_INTEGRATOR_HEUN, m0, active);
    plan.enable_exchange = 1;
    plan.stats_mode = FULLMAG_FDM_STATS_FULL;
    auto *handle = create_checked(plan, "energy density cache create");

    fullmag_fdm_step_stats stats{};
    check(fullmag_fdm_backend_step(handle, 1.0e-14, &stats) == FULLMAG_FDM_OK,
          "energy density step failed");
    const auto before = query_endpoint_cache(handle);

    std::vector<double> eden_ex(4, 0.0);
    check(fullmag_fdm_backend_copy_scalar_field_f64(
              handle, FULLMAG_FDM_OBSERVABLE_EDEN_EX, eden_ex.data(), eden_ex.size()) ==
              FULLMAG_FDM_OK,
          "EDEN_EX copy failed");
    const auto after = query_endpoint_cache(handle);
    check(after.exchange_evaluation_count == before.exchange_evaluation_count,
          "EDEN_EX bypassed valid endpoint_field_cache and relaunched exchange");

    fullmag_fdm_backend_destroy(handle);
    std::puts("PASS: (g) energy density observable reuses valid endpoint_field_cache");
}

// (h) Thread-local CUDA device override respects env precedence and clears on < 0.
void test_thread_cuda_device_override() {
    fullmag_fdm_set_thread_cuda_device(0);
    fullmag_fdm_set_thread_cuda_device(-1);
    if (std::getenv("FULLMAG_FDM_GPU_INDEX") == nullptr &&
        std::getenv("FULLMAG_CUDA_DEVICE_INDEX") == nullptr) {
        fullmag_fdm_set_thread_cuda_device(9999);
        check(fullmag_fdm_is_available() == 0,
              "out-of-range thread CUDA device override did not report unavailable");
        fullmag_fdm_set_thread_cuda_device(-1);
        check(fullmag_fdm_is_available() == 1,
              "clearing thread CUDA device override (-1) did not restore availability");
    }
    std::puts("PASS: (h) thread-local CUDA device override");
}

// (i) Zhang-Li inactive-cell early-out + Heun frozen-spin invariance without
// redundant zero_frozen_rhs launches on both fused and unfused FP64 lanes.
void test_zhang_li_inactive_mask_and_heun_frozen_invariance() {
    // Part 1: Zhang-Li skips inactive cell 3 cleanly.
    {
        const std::vector<double> m0 = {
            1.0, 0.0, 0.0,
            0.8, 0.6, 0.0,
            0.6, 0.8, 0.0,
            0.0, 0.0, 0.0,
        };
        const std::vector<uint8_t> active = {1, 1, 1, 0};
        auto plan = make_simple_plan(
            4, FULLMAG_FDM_PRECISION_DOUBLE, FULLMAG_FDM_INTEGRATOR_HEUN, m0, active);
        plan.enable_exchange = 1;
        plan.current_density_x = 1.0e11;
        plan.stt_degree = 0.5;
        plan.stt_beta = 0.1;
        plan.stats_mode = FULLMAG_FDM_STATS_NONE;
        auto *handle = create_checked(plan, "zhang-li inactive mask create");
        fullmag_fdm_step_stats stats{};
        check(fullmag_fdm_backend_step(handle, 2.0e-14, &stats) == FULLMAG_FDM_OK,
              "zhang-li step with inactive cell failed");
        std::vector<double> m_out(12, 99.0);
        check(fullmag_fdm_backend_copy_field_f64(
                  handle, FULLMAG_FDM_OBSERVABLE_M, m_out.data(), m_out.size()) ==
                  FULLMAG_FDM_OK,
              "zhang-li M readback failed");
        check(m_out[9] == 0.0 && m_out[10] == 0.0 && m_out[11] == 0.0,
              "Zhang-Li mutated inactive cell magnetization");
        check(std::fabs(m_out[3] - m0[3]) > 0.0 || std::fabs(m_out[4] - m0[4]) > 0.0,
              "Zhang-Li active cells did not evolve");
        fullmag_fdm_backend_destroy(handle);
    }

    // Part 2: Heun frozen spin remains exact on both fused and unfused paths.
    for (bool force_unfused : {false, true}) {
        const std::vector<double> m0 = {
            0.0, 0.0, 1.0,
            1.0, 0.0, 0.0,
            0.6, 0.8, 0.0,
            0.0, 1.0, 0.0,
        };
        const std::vector<uint8_t> active = {1, 1, 1, 1};
        const std::vector<uint8_t> frozen = {1, 0, 0, 0};
        auto plan = make_simple_plan(
            4, FULLMAG_FDM_PRECISION_DOUBLE, FULLMAG_FDM_INTEGRATOR_HEUN, m0, active);
        plan.enable_exchange = 1;
        plan.has_external_field = 1;
        plan.external_field_am[0] = 5.0e4;
        plan.external_field_am[1] = 2.0e4;
        plan.current_density_z = 1.0e11;
        plan.stt_degree = 0.5;
        plan.stt_p_x = 1.0;
        plan.stt_lambda = 1.2;
        plan.stt_free_layer_thickness = 2.0e-9;
        plan.stt_current_sign = 1.0;
        plan.frozen_mask = frozen.data();
        plan.frozen_mask_len = frozen.size();
        plan.frozen_reference_xyz = m0.data();
        plan.frozen_reference_len = m0.size();
        plan.stats_mode = FULLMAG_FDM_STATS_NONE;
        auto *handle = create_checked(plan, "heun frozen invariance create");
        auto *ctx = reinterpret_cast<Context *>(handle);
        ctx->local_pipeline_force_unfused_for_testing = force_unfused;
        fullmag_fdm_step_stats stats{};
        check(fullmag_fdm_backend_step(handle, 2.0e-14, &stats) == FULLMAG_FDM_OK,
              "heun frozen step failed");
        std::vector<double> m_out(12, 99.0);
        check(fullmag_fdm_backend_copy_field_f64(
                  handle, FULLMAG_FDM_OBSERVABLE_M, m_out.data(), m_out.size()) ==
                  FULLMAG_FDM_OK,
              "heun frozen M readback failed");
        check(m_out[0] == m0[0] && m_out[1] == m0[1] && m_out[2] == m0[2],
              "Heun mutated frozen cell magnetization");
        double k1_frozen[3] = {1.0, 1.0, 1.0};
        check(cudaMemcpy(&k1_frozen[0], ctx->k1.x, sizeof(double), cudaMemcpyDeviceToHost) == cudaSuccess &&
                  cudaMemcpy(&k1_frozen[1], ctx->k1.y, sizeof(double), cudaMemcpyDeviceToHost) == cudaSuccess &&
                  cudaMemcpy(&k1_frozen[2], ctx->k1.z, sizeof(double), cudaMemcpyDeviceToHost) == cudaSuccess,
              "heun frozen k1 readback failed");
        check(k1_frozen[0] == 0.0 && k1_frozen[1] == 0.0 && k1_frozen[2] == 0.0,
              "Heun left non-zero RHS on frozen cell");
        fullmag_fdm_backend_destroy(handle);
    }

    std::puts("PASS: (i) Zhang-Li inactive-mask early-out + Heun frozen invariance");
}

// ABM3 must restart after a shortened terminal step or a changed static source.
void test_abm3_step_size_and_static_source_reset() {
    const std::vector<double> m0 = {1.0, 0.0, 0.0};
    const std::vector<uint8_t> active = {1};
    const double initial_field[] = {0.0, 0.0, 5.0e4};
    const double changed_field[] = {0.0, 1.0e4, 5.0e4};
    constexpr double h = 2.0e-14;
    for (const auto precision : {FULLMAG_FDM_PRECISION_SINGLE, FULLMAG_FDM_PRECISION_DOUBLE}) {
        auto plan = make_simple_plan(1, precision, FULLMAG_FDM_INTEGRATOR_ABM3, m0, active);
        plan.has_external_field = 0;
        plan.stats_mode = FULLMAG_FDM_STATS_NONE;
        auto *handle = create_checked(plan, "abm3 static source create");
        auto *ctx = reinterpret_cast<Context *>(handle);
        // Allocate the source workspace before the first solver step.
        check(fullmag_fdm_backend_set_static_external_field_f64(handle, initial_field, 3) ==
                  FULLMAG_FDM_OK, "abm3 initial static source bind failed");
        fullmag_fdm_step_stats stats{};
        for (int i = 0; i < 3; ++i) {
            check(fullmag_fdm_backend_step(handle, h, &stats) == FULLMAG_FDM_OK,
                  "abm3 startup step failed");
            check(ctx->abm_startup == i + 1, "abm3 startup history did not advance");
        }
        // A terminal remainder changes the step size after exactly three h steps.
        check(fullmag_fdm_backend_step(handle, 0.95 * h, &stats) == FULLMAG_FDM_OK,
              "abm3 shortened step failed");
        check(ctx->abm_startup == 1, "abm3 shortened step did not restart history");
        for (int i = 0; i < 2; ++i) {
            check(fullmag_fdm_backend_step(handle, 0.95 * h, &stats) == FULLMAG_FDM_OK,
                  "abm3 repeated shortened step failed");
        }
        check(ctx->abm_startup == 3, "abm3 did not rebuild history before source change");
        check(fullmag_fdm_backend_set_static_external_field_f64(handle, changed_field, 3) ==
                  FULLMAG_FDM_OK, "abm3 static source change failed");
        check(ctx->abm_startup == 0, "abm3 static source change kept stale history");
        check(fullmag_fdm_backend_step(handle, 0.95 * h, &stats) == FULLMAG_FDM_OK,
              "abm3 step after static source change failed");
        check(ctx->abm_startup == 1, "abm3 did not restart after static source change");
        fullmag_fdm_backend_destroy(handle);
    }
    std::puts("PASS: ABM3 shortened-step and static-source history resets");
}

void test_mechanical_subcycles_preserve_rk_endpoints() {
    namespace elasto = fullmag::fdm::elastodynamics;
    constexpr uint32_t cells = 8;
    constexpr double dt_sub = 1.0e-14;
    constexpr double b1 = 3.0e5;
    std::vector<uint8_t> active(cells, 1);
    std::vector<double> start(3 * cells, 0.0), end(3 * cells, 0.0);
    for (uint32_t c = 0; c < cells; ++c) {
        start[3 * c] = 1.0;
        end[3 * c + 1] = 1.0;
    }
    auto plan = make_simple_plan(cells, FULLMAG_FDM_PRECISION_DOUBLE,
                                 FULLMAG_FDM_INTEGRATOR_HEUN, start, active);
    plan.grid = {2, 2, 2, 5e-9, 5e-9, 5e-9};
    auto *handle = create_checked(plan, "mechanical subcycles create");
    auto &ctx = *reinterpret_cast<Context *>(handle);
    fullmag_fdm_elastic_material_v1 material{};
    material.density_kg_m3 = 5000.0;
    for (int i : {0, 6, 11, 15, 18, 20}) material.c_voigt_upper_pa[i] = 1.0e11;
    material.b_mel_sym_pa[0] = b1;
    fullmag_fdm_elastodynamics_desc_v1 mech{};
    mech.abi_version = FULLMAG_FDM_ELASTODYNAMICS_ABI_V1;
    mech.struct_size = sizeof(mech);
    mech.mode = FULLMAG_FDM_MECH_MODE_VERLET_SUBCYC;
    mech.layout = FULLMAG_FDM_MECH_LAYOUT_VIRIEUX_SPLIT_ANIS;
    mech.mech_grid = plan.grid;
    mech.material_count = 1;
    mech.materials = &material;
    mech.domain_mask = mech.material_id = active.data();
    mech.cell_count = cells;
    fullmag_fdm_elastodynamics_ext_desc_v1 ext{};
    ext.abi_version = FULLMAG_FDM_ELASTODYNAMICS_ABI_V1;
    ext.struct_size = sizeof(ext);
    ext.dt_mech_s = dt_sub;
    ext.has_periodic_override = 1;
    std::fill_n(ext.periodic_override, 3, 1);
    check(fullmag_fdm_context_bind_elastodynamics_ext_v1(handle, &mech, &ext) == FULLMAG_FDM_OK,
          "bind periodic magnetoelastic workspace");
    auto &ws = *ctx.elasto_ws;
    const size_t bytes = start.size() * sizeof(double);
    std::vector<double> result(start.size());
    // Heun keeps the start in m0; RK23 alternates both stage buffers.
    for (int method = 0; method < 2; ++method) {
        double *m0 = method == 0 ? ws.d_hermite_m0 : ws.d_cell_m_stage_b;
        double *m1 = method == 0 ? ws.d_cell_m_stage_b : ws.d_cell_m_stage_a;
        check(cudaMemcpy(m0, start.data(), bytes, cudaMemcpyHostToDevice) == cudaSuccess &&
              cudaMemcpy(m1, end.data(), bytes, cudaMemcpyHostToDevice) == cudaSuccess,
              "upload orthogonal stage endpoints");
        ws.forces_valid = false;
        const auto first_step = ws.subcycle_step_id;
        check(elasto::elasto_advance_stage_subcycled(ctx, 0.0, 2 * dt_sub, m0, m1, nullptr),
              "advance two mechanical subcycles");
        check(ws.subcycle_step_id == first_step + 2, "expected two Verlet substeps");
        check(cudaMemcpy(result.data(), ws.d_cell_sigma_norm, bytes, cudaMemcpyDeviceToHost) == cudaSuccess,
              "read endpoint stress");
        for (uint32_t c = 0; c < cells; ++c) {
            // Periodic uniform magnetization has zero force and zero displacement.
            // For m1 = e_y, cubic magnetostress gives sigma_yy - sigma_xx = B1.
            check_close(result[3 * c + 1] - result[3 * c], b1, 1e-12 * b1,
                        "final subcycle used an interpolant in place of its original endpoint");
        }
        check(elasto::elasto_reconstruct_and_copy_field_f64(ctx, elasto::kMechFieldU,
                result.data(), result.size()), "snapshot cell displacement");
        check(cudaMemcpy(result.data(), m0, bytes, cudaMemcpyDeviceToHost) == cudaSuccess &&
              result == start, "stage start changed during subcycling or snapshot");
        check(cudaMemcpy(result.data(), m1, bytes, cudaMemcpyDeviceToHost) == cudaSuccess &&
              result == end, "stage end changed during subcycling or snapshot");
    }
    fullmag_fdm_backend_destroy(handle);
}

} // namespace

int main() {
    if (!fullmag_fdm_is_available()) {
        std::puts("SKIP: CUDA device unavailable");
        return 77;
    }
    test_stats_none_mask_is_zero();
    test_mechanical_subcycles_preserve_rk_endpoints();
    test_fsal_policy_and_adaptive_graph_reuse();
    test_pwl_monotonicity_and_host_precomputed_drives();
    test_h_oe_null_safe_and_zero_scale();
    test_slonczewski_time_expression_validation_and_fsal();
    test_heterogeneous_thermal_scaling_and_rng_cache();
    test_energy_density_reuses_endpoint_cache();
    test_thread_cuda_device_override();
    test_zhang_li_inactive_mask_and_heun_frozen_invariance();
    test_abm3_step_size_and_static_source_reset();
    std::puts("PASS: all P0 FDM CUDA audit regressions verified");
    return 0;
}
