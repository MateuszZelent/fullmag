/*
 * mtj_m3_3b_multilayer_thermal_cuda_contract.cpp - End-to-end CUDA runtime contract
 * for M3.3b FP64 variable-dz multilayer Brown stochastic sLLG (ABI validation,
 * FP32/post-step/non-Heun rejection, deterministic counter-based replay, per-layer
 * thickness + per-cell alpha_field/ms_field FDT variance scaling, and zero
 * warm-step H2D/D2H transfers).
 */

#include "fullmag_fdm.h"

#include <cmath>
#include <cstddef>
#include <cstdint>
#include <cstdio>
#include <cstdlib>
#include <cstring>
#include <limits>
#include <vector>

namespace {

constexpr double kPi = 3.141592653589793238462643383279502884;
constexpr double kMu0 = 4.0 * kPi * 1.0e-7;
constexpr double kBoltzmann = 1.380649e-23;

void check(bool condition, const char *msg, fullmag_fdm_backend *handle = nullptr) {
    if (!condition) {
        if (handle != nullptr) {
            const char *err = fullmag_fdm_backend_last_error(handle);
            std::fprintf(stderr, "FAIL: %s (last_error=%s)\n", msg, err ? err : "<null>");
        } else {
            std::fprintf(stderr, "FAIL: %s\n", msg);
        }
        std::exit(1);
    }
}

void verify_abi_and_error_guards() {
    static_assert(FULLMAG_FDM_MULTILAYER_THERMAL_ABI_V1 == 1u);
    static_assert(sizeof(fullmag_fdm_multilayer_thermal_desc_v1) == 32u);
    static_assert(alignof(fullmag_fdm_multilayer_thermal_desc_v1) == 8u);
    static_assert(offsetof(fullmag_fdm_multilayer_thermal_desc_v1, temperature) == 8u);
    static_assert(offsetof(fullmag_fdm_multilayer_thermal_desc_v1, thermal_seed) == 16u);
    static_assert(offsetof(fullmag_fdm_multilayer_thermal_desc_v1, flags) == 24u);

    fullmag_fdm_multilayer_thermal_desc_v1 desc{};
    desc.abi_version = FULLMAG_FDM_MULTILAYER_THERMAL_ABI_V1;
    desc.struct_size = sizeof(desc);
    desc.temperature = 300.0;
    desc.thermal_seed = 12345ULL;

    check(fullmag_fdm_backend_set_multilayer_thermal_v1(nullptr, &desc) == FULLMAG_FDM_ERR_INVALID,
          "null handle must return ERR_INVALID");

    const std::vector<double> m0 = {0.0, 0.0, 1.0, 0.0, 0.0, 1.0};
    fullmag_fdm_layer_desc_v2 layers[2]{};
    for (uint32_t i = 0; i < 2; ++i) {
        layers[i].native_grid = {2, 1, 1, 5.0e-9, 5.0e-9, (i == 0 ? 2.0e-9 : 6.0e-9)};
        layers[i].convolution_grid = {2, 1, 1, 5.0e-9, 5.0e-9, (i == 0 ? 2.0e-9 : 6.0e-9)};
        layers[i].transfer_kind = FULLMAG_FDM_TRANSFER_IDENTITY;
        layers[i].layer_index = i;
        layers[i].z_offset_cells = static_cast<int32_t>(i);
        layers[i].material = {8.0e5, 0.0, 0.02, 2.211e5};
        layers[i].initial_magnetization_xyz = m0.data();
        layers[i].initial_magnetization_len = m0.size();
    }

    // 1. FP32 multilayer handle must reject set_multilayer_thermal_v1 -> ERR_UNSUPPORTED.
    {
        fullmag_fdm_multilayer_plan_desc_v2 fp32_plan{};
        fp32_plan.kind = FULLMAG_FDM_PLAN_MULTILAYER_CONV;
        fp32_plan.precision = FULLMAG_FDM_PRECISION_SINGLE;
        fp32_plan.integrator = FULLMAG_FDM_INTEGRATOR_HEUN;
        fp32_plan.layers = layers;
        fp32_plan.layer_count = 2;
        fp32_plan.stats_mode = FULLMAG_FDM_STATS_NONE;
        fp32_plan.stats_stride = 1;
        fullmag_fdm_backend *h = fullmag_fdm_backend_create_v2(&fp32_plan);
        check(h != nullptr, "FP32 multilayer handle create failed");
        check(fullmag_fdm_backend_set_multilayer_thermal_v1(h, &desc) ==
                  FULLMAG_FDM_ERR_UNSUPPORTED,
              "FP32 multilayer thermal setter must return ERR_UNSUPPORTED", h);
        fullmag_fdm_backend_destroy(h);
    }

    // 2. FP64 ABI mismatch / invalid temperature / post-step / RK4 fail closed.
    {
        fullmag_fdm_multilayer_plan_desc_v2 rk4_plan{};
        rk4_plan.kind = FULLMAG_FDM_PLAN_MULTILAYER_CONV;
        rk4_plan.precision = FULLMAG_FDM_PRECISION_DOUBLE;
        rk4_plan.integrator = FULLMAG_FDM_INTEGRATOR_RK4;
        rk4_plan.layers = layers;
        rk4_plan.layer_count = 2;
        rk4_plan.stats_mode = FULLMAG_FDM_STATS_NONE;
        rk4_plan.stats_stride = 1;
        fullmag_fdm_backend *h = fullmag_fdm_backend_create_v2(&rk4_plan);
        check(h != nullptr, "FP64 RK4 handle create failed");

        check(fullmag_fdm_backend_set_multilayer_thermal_v1(h, nullptr) == FULLMAG_FDM_ERR_INVALID,
              "null descriptor must fail with ERR_INVALID", h);

        auto bad_abi = desc;
        bad_abi.abi_version = 999u;
        check(fullmag_fdm_backend_set_multilayer_thermal_v1(h, &bad_abi) == FULLMAG_FDM_ERR_ABI,
              "bad abi_version must fail with ERR_ABI", h);

        auto bad_flags = desc;
        bad_flags.flags = 1u;
        check(fullmag_fdm_backend_set_multilayer_thermal_v1(h, &bad_flags) == FULLMAG_FDM_ERR_ABI,
              "nonzero flags must fail with ERR_ABI", h);

        auto bad_temp = desc;
        bad_temp.temperature = -10.0;
        check(fullmag_fdm_backend_set_multilayer_thermal_v1(h, &bad_temp) == FULLMAG_FDM_ERR_INVALID,
              "negative temperature must fail with ERR_INVALID", h);

        bad_temp.temperature = std::numeric_limits<double>::quiet_NaN();
        check(fullmag_fdm_backend_set_multilayer_thermal_v1(h, &bad_temp) == FULLMAG_FDM_ERR_INVALID,
              "NaN temperature must fail with ERR_INVALID", h);

        check(fullmag_fdm_backend_set_multilayer_thermal_v1(h, &desc) == FULLMAG_FDM_OK,
              "valid thermal setup on FP64 handle failed", h);
        fullmag_fdm_step_stats stats{};
        check(fullmag_fdm_backend_step(h, 1.0e-15, &stats) != FULLMAG_FDM_OK,
              "RK4 thermal step must fail closed", h);
        fullmag_fdm_backend_destroy(h);
    }

    // 3. Post-step thermal mutation must fail closed.
    {
        fullmag_fdm_multilayer_plan_desc_v2 heun_plan{};
        heun_plan.kind = FULLMAG_FDM_PLAN_MULTILAYER_CONV;
        heun_plan.precision = FULLMAG_FDM_PRECISION_DOUBLE;
        heun_plan.integrator = FULLMAG_FDM_INTEGRATOR_HEUN;
        heun_plan.layers = layers;
        heun_plan.layer_count = 2;
        heun_plan.stats_mode = FULLMAG_FDM_STATS_NONE;
        heun_plan.stats_stride = 1;
        fullmag_fdm_backend *h = fullmag_fdm_backend_create_v2(&heun_plan);
        check(h != nullptr, "FP64 Heun handle create failed");
        fullmag_fdm_step_stats stats{};
        check(fullmag_fdm_backend_step(h, 1.0e-15, &stats) == FULLMAG_FDM_OK,
              "Heun T=0 step failed", h);
        check(fullmag_fdm_backend_set_multilayer_thermal_v1(h, &desc) == FULLMAG_FDM_ERR_INVALID,
              "post-step thermal setter must fail closed", h);
        fullmag_fdm_backend_destroy(h);
    }
}

void verify_replay_fdt_scaling_and_zero_transfers() {
    constexpr uint32_t nx = 32;
    constexpr uint32_t ny = 16;
    constexpr uint32_t nz = 1;
    constexpr uint64_t n = static_cast<uint64_t>(nx) * ny * nz;
    constexpr double dx = 4.0e-9;
    constexpr double dy = 4.0e-9;
    constexpr double dz0 = 2.0e-9;
    constexpr double dz1 = 6.0e-9;
    constexpr double gamma = 2.211e5;
    constexpr double temp_k = 300.0;
    constexpr double dt = 1.0e-16;

    std::vector<double> m0(n * 3, 0.0);
    for (uint64_t i = 0; i < n; ++i) {
        m0[3 * i + 2] = 1.0;
    }

    // Layer 0: half cells have (Ms_a=5e5, alpha_a=0.02), half have (Ms_b=1.0e6, alpha_b=0.06).
    std::vector<double> ms_l0(n);
    std::vector<double> alpha_l0(n);
    for (uint64_t i = 0; i < n; ++i) {
        if (i < n / 2) {
            ms_l0[i] = 5.0e5;
            alpha_l0[i] = 0.02;
        } else {
            ms_l0[i] = 1.0e6;
            alpha_l0[i] = 0.06;
        }
    }
    const double ms_l1 = 8.0e5;
    const double alpha_l1 = 0.04;

    auto create_handle = [&](uint64_t seed) -> fullmag_fdm_backend * {
        fullmag_fdm_layer_desc_v2 layers[2]{};
        layers[0].native_grid = {nx, ny, nz, dx, dy, dz0};
        layers[0].convolution_grid = {nx, ny, nz, dx, dy, dz0};
        layers[0].transfer_kind = FULLMAG_FDM_TRANSFER_IDENTITY;
        layers[0].layer_index = 0;
        layers[0].z_offset_cells = 0;
        layers[0].material = {8.0e5, 0.0, 0.02, gamma};
        layers[0].initial_magnetization_xyz = m0.data();
        layers[0].initial_magnetization_len = m0.size();

        layers[1].native_grid = {nx, ny, nz, dx, dy, dz1};
        layers[1].convolution_grid = {nx, ny, nz, dx, dy, dz1};
        layers[1].transfer_kind = FULLMAG_FDM_TRANSFER_IDENTITY;
        layers[1].layer_index = 1;
        layers[1].z_offset_cells = 1;
        layers[1].material = {ms_l1, 0.0, alpha_l1, gamma};
        layers[1].initial_magnetization_xyz = m0.data();
        layers[1].initial_magnetization_len = m0.size();

        fullmag_fdm_multilayer_plan_desc_v2 plan{};
        plan.kind = FULLMAG_FDM_PLAN_MULTILAYER_CONV;
        plan.precision = FULLMAG_FDM_PRECISION_DOUBLE;
        plan.integrator = FULLMAG_FDM_INTEGRATOR_HEUN;
        plan.enable_exchange = 0;
        plan.enable_demag = 0;
        plan.layers = layers;
        plan.layer_count = 2;
        plan.stats_mode = FULLMAG_FDM_STATS_NONE;
        plan.stats_stride = 1;

        fullmag_fdm_backend *h = fullmag_fdm_backend_create_v2(&plan);
        check(h != nullptr, "create_handle failed");

        fullmag_fdm_layer_spatial_material_v1 e0{};
        e0.layer_index = 0;
        e0.cell_count = n;
        e0.ms_field = ms_l0.data();
        e0.alpha_field = alpha_l0.data();
        fullmag_fdm_multilayer_spatial_material_fields_desc_v1 mat_desc{};
        mat_desc.abi_version = FULLMAG_FDM_MULTILAYER_SPATIAL_MATERIAL_FIELDS_ABI_V1;
        mat_desc.struct_size = sizeof(mat_desc);
        mat_desc.layers = &e0;
        mat_desc.entry_count = 1;
        check(fullmag_fdm_backend_set_multilayer_spatial_material_fields_v1(h, &mat_desc) ==
                  FULLMAG_FDM_OK,
              "upload layer 0 spatial material fields failed", h);

        fullmag_fdm_multilayer_thermal_desc_v1 th_desc{};
        th_desc.abi_version = FULLMAG_FDM_MULTILAYER_THERMAL_ABI_V1;
        th_desc.struct_size = sizeof(th_desc);
        th_desc.temperature = temp_k;
        th_desc.thermal_seed = seed;
        check(fullmag_fdm_backend_set_multilayer_thermal_v1(h, &th_desc) == FULLMAG_FDM_OK,
              "set multilayer thermal failed", h);
        return h;
    };

    // 1. Deterministic replay + distinct seed divergence + zero warm-step H2D/D2H.
    fullmag_fdm_backend *h_a = create_handle(424242ULL);
    fullmag_fdm_backend *h_b = create_handle(424242ULL);
    fullmag_fdm_backend *h_c = create_handle(999999ULL);

    fullmag_fdm_step_stats stats{};
    for (int step = 0; step < 8; ++step) {
        check(fullmag_fdm_backend_step(h_a, dt, &stats) == FULLMAG_FDM_OK, "h_a step", h_a);
        check(fullmag_fdm_backend_step(h_b, dt, &stats) == FULLMAG_FDM_OK, "h_b step", h_b);
        check(fullmag_fdm_backend_step(h_c, dt, &stats) == FULLMAG_FDM_OK, "h_c step", h_c);
    }

    fullmag_fdm_execution_receipt_v1 receipt{};
    receipt.abi_version = FULLMAG_FDM_EXECUTION_RECEIPT_ABI_V1;
    receipt.struct_size = sizeof(receipt);
    check(fullmag_fdm_backend_execution_receipt_v1(h_a, &receipt) == FULLMAG_FDM_OK,
          "get execution receipt failed", h_a);
    check(receipt.executed_backend == FULLMAG_FDM_EXECUTED_CUDA_FDM,
          "expected CUDA executed_backend");
    check(receipt.hot_loop_full_vector_h2d_bytes == 0,
          "multilayer CUDA thermal warm steps must have zero hot-loop H2D transfers", h_a);
    check(receipt.hot_loop_full_vector_d2h_bytes == 0,
          "multilayer CUDA thermal warm steps must have zero hot-loop D2H transfers", h_a);

    fullmag_fdm_step_transaction_telemetry_v1 tx_tel{};
    tx_tel.abi_version = FULLMAG_FDM_STEP_TRANSACTION_TELEMETRY_ABI_V1;
    tx_tel.struct_size = sizeof(tx_tel);
    check(fullmag_fdm_backend_get_step_transaction_telemetry_v1(h_a, &tx_tel) == FULLMAG_FDM_OK,
          "get step transaction telemetry failed", h_a);
    check(tx_tel.thermal_rng_draws == 8ULL * 2ULL * 3ULL * n,
          "thermal_rng_draws mismatch for 8 Heun steps x 2 layers (cached across predictor+corrector)");

    std::vector<double> m_a0(n * 3), m_b0(n * 3), m_c0(n * 3);
    std::vector<double> m_a1(n * 3), m_b1(n * 3), m_c1(n * 3);
    check(fullmag_fdm_backend_copy_layer_field_f64(
              h_a, 0, FULLMAG_FDM_OBSERVABLE_M, m_a0.data(), m_a0.size()) == FULLMAG_FDM_OK,
          "copy h_a layer 0", h_a);
    check(fullmag_fdm_backend_copy_layer_field_f64(
              h_b, 0, FULLMAG_FDM_OBSERVABLE_M, m_b0.data(), m_b0.size()) == FULLMAG_FDM_OK,
          "copy h_b layer 0", h_b);
    check(fullmag_fdm_backend_copy_layer_field_f64(
              h_c, 0, FULLMAG_FDM_OBSERVABLE_M, m_c0.data(), m_c0.size()) == FULLMAG_FDM_OK,
          "copy h_c layer 0", h_c);
    check(fullmag_fdm_backend_copy_layer_field_f64(
              h_a, 1, FULLMAG_FDM_OBSERVABLE_M, m_a1.data(), m_a1.size()) == FULLMAG_FDM_OK,
          "copy h_a layer 1", h_a);
    check(fullmag_fdm_backend_copy_layer_field_f64(
              h_b, 1, FULLMAG_FDM_OBSERVABLE_M, m_b1.data(), m_b1.size()) == FULLMAG_FDM_OK,
          "copy h_b layer 1", h_b);
    check(fullmag_fdm_backend_copy_layer_field_f64(
              h_c, 1, FULLMAG_FDM_OBSERVABLE_M, m_c1.data(), m_c1.size()) == FULLMAG_FDM_OK,
          "copy h_c layer 1", h_c);

    for (size_t i = 0; i < m_a0.size(); ++i) {
        check(m_a0[i] == m_b0[i], "deterministic replay mismatch on layer 0");
        check(m_a1[i] == m_b1[i], "deterministic replay mismatch on layer 1");
    }
    double diff_c = 0.0;
    for (size_t i = 0; i < m_a0.size(); ++i) {
        diff_c += std::fabs(m_a0[i] - m_c0[i]);
    }
    check(diff_c > 1.0e-4, "distinct seeds must produce distinct trajectories");

    fullmag_fdm_backend_destroy(h_a);
    fullmag_fdm_backend_destroy(h_b);
    fullmag_fdm_backend_destroy(h_c);

    // 2. Single-step FDT variance across 10 seeds (2560 samples per L0 half, 5120 on L1).
    double sum_sq_l0a = 0.0;
    double sum_sq_l0b = 0.0;
    double sum_sq_l1 = 0.0;
    constexpr int kSeeds = 10;
    for (int s = 0; s < kSeeds; ++s) {
        fullmag_fdm_backend *h = create_handle(10000ULL + static_cast<uint64_t>(s));
        check(fullmag_fdm_backend_step(h, dt, &stats) == FULLMAG_FDM_OK, "single FDT step", h);
        std::vector<double> ml0(n * 3), ml1(n * 3);
        check(fullmag_fdm_backend_copy_layer_field_f64(
                  h, 0, FULLMAG_FDM_OBSERVABLE_M, ml0.data(), ml0.size()) == FULLMAG_FDM_OK,
              "copy FDT L0", h);
        check(fullmag_fdm_backend_copy_layer_field_f64(
                  h, 1, FULLMAG_FDM_OBSERVABLE_M, ml1.data(), ml1.size()) == FULLMAG_FDM_OK,
              "copy FDT L1", h);
        for (uint64_t i = 0; i < n; ++i) {
            const double dmx0 = ml0[3 * i + 0];
            const double dmy0 = ml0[3 * i + 1];
            const double norm0 = std::sqrt(dmx0 * dmx0 + dmy0 * dmy0 + ml0[3 * i + 2] * ml0[3 * i + 2]);
            check(std::fabs(norm0 - 1.0) < 1.0e-12, "L0 unit norm preserved");
            if (i < n / 2) {
                sum_sq_l0a += dmx0 * dmx0 + dmy0 * dmy0;
            } else {
                sum_sq_l0b += dmx0 * dmx0 + dmy0 * dmy0;
            }
            const double dmx1 = ml1[3 * i + 0];
            const double dmy1 = ml1[3 * i + 1];
            const double norm1 = std::sqrt(dmx1 * dmx1 + dmy1 * dmy1 + ml1[3 * i + 2] * ml1[3 * i + 2]);
            check(std::fabs(norm1 - 1.0) < 1.0e-12, "L1 unit norm preserved");
            sum_sq_l1 += dmx1 * dmx1 + dmy1 * dmy1;
        }
        fullmag_fdm_backend_destroy(h);
    }

    auto expected_transverse_var = [&](double ms, double alpha, double dz) {
        const double vol = dx * dy * dz;
        const double sigma2 = 2.0 * alpha * kBoltzmann * temp_k / (gamma * kMu0 * ms * vol * dt);
        const double gbar = gamma / (1.0 + alpha * alpha);
        const double per_component = (dt * gbar) * (dt * gbar) * (1.0 + alpha * alpha) * sigma2;
        return 2.0 * per_component;
    };

    const double emp_l0a = sum_sq_l0a / (static_cast<double>(kSeeds) * (n / 2));
    const double emp_l0b = sum_sq_l0b / (static_cast<double>(kSeeds) * (n / 2));
    const double emp_l1 = sum_sq_l1 / (static_cast<double>(kSeeds) * n);
    const double exp_l0a = expected_transverse_var(5.0e5, 0.02, dz0);
    const double exp_l0b = expected_transverse_var(1.0e6, 0.06, dz0);
    const double exp_l1 = expected_transverse_var(ms_l1, alpha_l1, dz1);

    auto check_rel = [](double actual, double expected, double rel_tol, const char *label) {
        const double rel = std::fabs(actual - expected) / expected;
        std::printf("  %s: actual=%.6e expected=%.6e rel_err=%.2f%%\n",
                    label, actual, expected, rel * 100.0);
        if (!std::isfinite(rel) || rel > rel_tol) {
            std::fprintf(stderr, "FAIL: %s variance outside %.1f%% tolerance\n",
                         label, rel_tol * 100.0);
            std::exit(1);
        }
    };
    check_rel(emp_l0a, exp_l0a, 0.12, "Layer 0 half-A (dz=2nm, Ms=5e5, alpha=0.02)");
    check_rel(emp_l0b, exp_l0b, 0.12, "Layer 0 half-B (dz=2nm, Ms=1e6, alpha=0.06)");
    check_rel(emp_l1, exp_l1, 0.10, "Layer 1 (dz=6nm, Ms=8e5, alpha=0.04)");

    // 3. Verify step-to-step Philox independence (step 0 delta vs step 4 delta must differ).
    {
        fullmag_fdm_backend *h = create_handle(777777ULL);
        std::vector<double> prev_l0 = m0;
        std::vector<double> curr_l0(n * 3);
        std::vector<double> dm_step0(n * 3);
        std::vector<double> dm_step4(n * 3);
        for (int s = 0; s < 5; ++s) {
            check(fullmag_fdm_backend_step(h, dt, &stats) == FULLMAG_FDM_OK, "step independence check", h);
            check(fullmag_fdm_backend_copy_layer_field_f64(
                      h, 0, FULLMAG_FDM_OBSERVABLE_M, curr_l0.data(), curr_l0.size()) == FULLMAG_FDM_OK,
                  "copy L0 step independence", h);
            if (s == 0) {
                for (size_t i = 0; i < curr_l0.size(); ++i) dm_step0[i] = curr_l0[i] - prev_l0[i];
            } else if (s == 4) {
                for (size_t i = 0; i < curr_l0.size(); ++i) dm_step4[i] = curr_l0[i] - prev_l0[i];
            }
            prev_l0 = curr_l0;
        }
        double diff_step0_vs_step4 = 0.0;
        for (size_t i = 0; i < n; ++i) {
            diff_step0_vs_step4 += std::fabs(dm_step0[3 * i + 0] - dm_step4[3 * i + 0]);
            diff_step0_vs_step4 += std::fabs(dm_step0[3 * i + 1] - dm_step4[3 * i + 1]);
        }
        check(diff_step0_vs_step4 > 1.0e-4, "step 0 and step 4 thermal increments must be independent");
        fullmag_fdm_backend_destroy(h);
    }
}

} // namespace

int main() {
    verify_abi_and_error_guards();
    verify_replay_fdt_scaling_and_zero_transfers();
    std::printf("M3.3b multilayer thermal CUDA contract: PASS\n");
    return 0;
}
