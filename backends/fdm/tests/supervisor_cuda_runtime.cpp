/*
 * supervisor_cuda_runtime.cpp - End-to-end CUDA runtime contract for the
 * Hysteresis Supervisor C ABI v1 on FDM GPU (single-grid FP64, single-grid
 * FP32, and multilayer v2 FP64): setup-time VRAM ring buffer, async D2D
 * save/restore, deterministic Philox-4x32-10 + low-k periodic transverse
 * perturbation with active/frozen mask preservation, zero-allocation thermal
 * toggle and integrator switching, and zero hot-loop allocations/transfers.
 */

#include "fullmag_fdm.h"

#include <cmath>
#include <cstdint>
#include <cstdio>
#include <cstdlib>
#include <limits>
#include <vector>

namespace {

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

void verify_null_and_bounds_guards() {
    check(fullmag_fdm_backend_supervisor_alloc_ring_v1(nullptr, 1u) == FULLMAG_FDM_ERR_INVALID,
          "null handle alloc_ring_v1 must return ERR_INVALID");
    check(fullmag_fdm_backend_supervisor_save_slot_v1(nullptr, 0u) == FULLMAG_FDM_ERR_INVALID,
          "null handle save_slot_v1 must return ERR_INVALID");
    check(fullmag_fdm_backend_supervisor_restore_slot_v1(nullptr, 0u) == FULLMAG_FDM_ERR_INVALID,
          "null handle restore_slot_v1 must return ERR_INVALID");
    check(fullmag_fdm_backend_supervisor_perturb_v1(nullptr, 0.05, 1u, 1u) == FULLMAG_FDM_ERR_INVALID,
          "null handle perturb_v1 must return ERR_INVALID");
    check(fullmag_fdm_backend_supervisor_prepare_thermal_v1(nullptr) == FULLMAG_FDM_ERR_INVALID,
          "null handle prepare_thermal_v1 must return ERR_INVALID");
    check(fullmag_fdm_backend_set_thermal_v1(nullptr, 100.0, 1u) == FULLMAG_FDM_ERR_INVALID,
          "null handle set_thermal_v1 must return ERR_INVALID");
    check(fullmag_fdm_backend_set_integrator_v1(nullptr, FULLMAG_FDM_INTEGRATOR_HEUN) ==
              FULLMAG_FDM_ERR_INVALID,
          "null handle set_integrator_v1 must return ERR_INVALID");
}

void verify_single_grid_fp64() {
    constexpr uint32_t nx = 4;
    constexpr uint32_t ny = 4;
    constexpr uint32_t nz = 1;
    constexpr uint64_t n = static_cast<uint64_t>(nx) * ny * nz;

    std::vector<double> m0(n * 3u, 0.0);
    std::vector<uint8_t> active_mask(n, 1u);
    std::vector<uint8_t> frozen_mask(n, 0u);
    std::vector<double> frozen_ref(n * 3u, 0.0);

    active_mask[0] = 0u;
    frozen_mask[1] = 1u;
    frozen_ref[3u * 1u + 2u] = 1.0;

    for (uint64_t i = 0; i < n; ++i) {
        if (i == 0u) {
            m0[3u * i + 0u] = 0.0;
            m0[3u * i + 1u] = 0.0;
            m0[3u * i + 2u] = 0.0;
        } else if (i == 1u) {
            m0[3u * i + 0u] = 0.0;
            m0[3u * i + 1u] = 0.0;
            m0[3u * i + 2u] = 1.0;
        } else {
            m0[3u * i + 0u] = 1.0;
            m0[3u * i + 1u] = 0.0;
            m0[3u * i + 2u] = 0.0;
        }
    }

    fullmag_fdm_plan_desc plan{};
    plan.grid = {nx, ny, nz, 4.0e-9, 4.0e-9, 2.0e-9};
    plan.material = {8.0e5, 1.3e-11, 0.05, 2.211e5};
    plan.precision = FULLMAG_FDM_PRECISION_DOUBLE;
    plan.integrator = FULLMAG_FDM_INTEGRATOR_DP45;
    plan.enable_exchange = 1;
    plan.enable_demag = 0;
    plan.has_external_field = 1;
    plan.external_field_am[0] = 2.0e4;
    plan.active_mask = active_mask.data();
    plan.active_mask_len = active_mask.size();
    plan.frozen_mask = frozen_mask.data();
    plan.frozen_mask_len = frozen_mask.size();
    plan.frozen_reference_xyz = frozen_ref.data();
    plan.frozen_reference_len = frozen_ref.size();
    plan.initial_magnetization_xyz = m0.data();
    plan.initial_magnetization_len = m0.size();
    plan.stats_mode = FULLMAG_FDM_STATS_NONE;
    plan.stats_stride = 1;

    fullmag_fdm_backend *h = fullmag_fdm_backend_create(&plan);
    check(h != nullptr, "single-grid FP64 create failed");

    // Clean no-op and bounds checks before setup allocation.
    check(fullmag_fdm_backend_supervisor_alloc_ring_v1(h, 0u) == FULLMAG_FDM_OK,
          "alloc_ring_v1(0) must be a clean no-op", h);
    check(fullmag_fdm_backend_supervisor_alloc_ring_v1(
              h, FULLMAG_FDM_SUPERVISOR_MAX_RING_SLOTS + 1u) == FULLMAG_FDM_ERR_INVALID,
          "alloc_ring_v1 exceeding max slots must return ERR_INVALID", h);
    check(fullmag_fdm_backend_supervisor_save_slot_v1(h, 0u) == FULLMAG_FDM_ERR_INVALID,
          "save_slot_v1 before alloc must return ERR_INVALID", h);
    check(fullmag_fdm_backend_set_thermal_v1(h, 150.0, 1u) == FULLMAG_FDM_ERR_INVALID,
          "set_thermal_v1 before prepare_thermal_v1 must fail closed", h);

    // Setup-time ring and thermal pre-allocation.
    check(fullmag_fdm_backend_supervisor_alloc_ring_v1(h, 3u) == FULLMAG_FDM_OK,
          "alloc_ring_v1(3) failed", h);
    check(fullmag_fdm_backend_supervisor_prepare_thermal_v1(h) == FULLMAG_FDM_OK,
          "prepare_thermal_v1 failed", h);

    // Invalid argument guards on perturb / thermal.
    check(fullmag_fdm_backend_supervisor_perturb_v1(
              h, -0.01, FULLMAG_FDM_SUPERVISOR_PERTURB_RANDOM_TRANSVERSE, 1u) ==
              FULLMAG_FDM_ERR_INVALID,
          "negative angle_rad must fail", h);
    check(fullmag_fdm_backend_supervisor_perturb_v1(
              h, std::numeric_limits<double>::quiet_NaN(), 1u, 1u) == FULLMAG_FDM_ERR_INVALID,
          "NaN angle_rad must fail", h);
    check(fullmag_fdm_backend_supervisor_perturb_v1(h, 0.05, 4u, 1u) == FULLMAG_FDM_ERR_INVALID,
          "unknown mode_flags bits must fail", h);
    check(fullmag_fdm_backend_set_thermal_v1(h, -1.0, 1u) == FULLMAG_FDM_ERR_INVALID,
          "negative temperature must fail", h);

    // Save slot 0, perturb with random + low-k, verify mask/frozen & unit norm.
    check(fullmag_fdm_backend_supervisor_save_slot_v1(h, 0u) == FULLMAG_FDM_OK,
          "save_slot_v1(0) failed", h);
    const uint32_t both_modes =
        FULLMAG_FDM_SUPERVISOR_PERTURB_RANDOM_TRANSVERSE |
        FULLMAG_FDM_SUPERVISOR_PERTURB_LOW_K_PERIODIC;
    check(fullmag_fdm_backend_supervisor_perturb_v1(h, 0.05, both_modes, 1337ULL) ==
              FULLMAG_FDM_OK,
          "perturb_v1 failed", h);

    std::vector<double> m1(n * 3u, 0.0);
    check(fullmag_fdm_backend_copy_field_f64(
              h, FULLMAG_FDM_OBSERVABLE_M, m1.data(), m1.size()) == FULLMAG_FDM_OK,
          "copy perturbed FP64 field failed", h);

    // Cell 0 (inactive) and cell 1 (frozen) must be bit-exact unchanged.
    for (int c = 0; c < 3; ++c) {
        check(m1[static_cast<size_t>(c)] == m0[static_cast<size_t>(c)],
              "inactive cell 0 must remain bit-exact unchanged");
        check(m1[3u + static_cast<size_t>(c)] == m0[3u + static_cast<size_t>(c)],
              "frozen cell 1 must remain bit-exact unchanged");
    }
    double max_delta = 0.0;
    for (uint64_t i = 2u; i < n; ++i) {
        const double mx = m1[3u * i + 0u];
        const double my = m1[3u * i + 1u];
        const double mz = m1[3u * i + 2u];
        const double norm = std::sqrt(mx * mx + my * my + mz * mz);
        check(std::fabs(norm - 1.0) < 1.0e-12, "perturbed FP64 spin must be unit norm");
        max_delta = std::max(max_delta, std::fabs(my) + std::fabs(mz));
    }
    check(max_delta > 1.0e-3, "perturb_v1 must produce non-trivial transverse perturbation");

    // Restore slot 0 -> bit-exact match with m0, then replay same seed -> bit-exact m1.
    check(fullmag_fdm_backend_supervisor_restore_slot_v1(h, 0u) == FULLMAG_FDM_OK,
          "restore_slot_v1(0) failed", h);
    std::vector<double> m_restored(n * 3u, 0.0);
    check(fullmag_fdm_backend_copy_field_f64(
              h, FULLMAG_FDM_OBSERVABLE_M, m_restored.data(), m_restored.size()) == FULLMAG_FDM_OK,
          "copy restored FP64 field failed", h);
    for (size_t i = 0; i < m0.size(); ++i) {
        check(m_restored[i] == m0[i], "restore_slot_v1 must restore bit-exact initial state");
    }

    check(fullmag_fdm_backend_supervisor_perturb_v1(h, 0.05, both_modes, 1337ULL) ==
              FULLMAG_FDM_OK,
          "replay perturb_v1 failed", h);
    std::vector<double> m2(n * 3u, 0.0);
    check(fullmag_fdm_backend_copy_field_f64(
              h, FULLMAG_FDM_OBSERVABLE_M, m2.data(), m2.size()) == FULLMAG_FDM_OK,
          "copy replayed FP64 field failed", h);
    for (size_t i = 0; i < m1.size(); ++i) {
        check(m2[i] == m1[i], "Philox-4x32-10 perturbation must be bit-exact deterministic");
    }
    check(fullmag_fdm_backend_supervisor_restore_slot_v1(h, 0u) == FULLMAG_FDM_OK,
          "restore_slot_v1(0) before thermal steps failed", h);

    // Switch DP45 -> HEUN, enable thermal bath, step 5 times, disable thermal, switch back to DP45.
    check(fullmag_fdm_backend_set_integrator_v1(h, FULLMAG_FDM_INTEGRATOR_HEUN) == FULLMAG_FDM_OK,
          "set_integrator_v1(HEUN) failed", h);
    check(fullmag_fdm_backend_set_thermal_v1(h, 150.0, 4242ULL) == FULLMAG_FDM_OK,
          "set_thermal_v1(150 K) failed", h);
    fullmag_fdm_step_stats stats{};
    for (int s = 0; s < 5; ++s) {
        check(fullmag_fdm_backend_step(h, 1.0e-15, &stats) == FULLMAG_FDM_OK,
              "thermal Heun step failed", h);
    }
    check(fullmag_fdm_backend_set_thermal_v1(h, 0.0, 0u) == FULLMAG_FDM_OK,
          "set_thermal_v1(0 K) failed", h);
    check(fullmag_fdm_backend_set_integrator_v1(h, FULLMAG_FDM_INTEGRATOR_DP45) == FULLMAG_FDM_OK,
          "set_integrator_v1(DP45) restore failed", h);
    for (int s = 0; s < 2; ++s) {
        check(fullmag_fdm_backend_step(h, 1.0e-15, &stats) == FULLMAG_FDM_OK,
              "post-thermal DP45 step failed", h);
    }

    // Post-step ring expansion must fail closed with zero allocations.
    check(fullmag_fdm_backend_supervisor_alloc_ring_v1(h, 4u) == FULLMAG_FDM_ERR_INVALID,
          "post-step alloc_ring_v1 expansion must fail closed", h);

    // Zero hot-loop allocations, zero FFT plan creations, zero hot-loop H2D/D2H transfers.
    fullmag_fdm_gpu_workspace_telemetry_v1 tel{};
    tel.abi_version = FULLMAG_FDM_GPU_WORKSPACE_TELEMETRY_ABI_V1;
    tel.struct_size = sizeof(tel);
    check(fullmag_fdm_backend_get_gpu_workspace_telemetry_v1(h, &tel) == FULLMAG_FDM_OK,
          "get workspace telemetry failed", h);
    check(tel.step_device_allocation_count == 0u,
          "single-grid FP64 supervisor must have zero step device allocations", h);
    check(tel.step_fft_plan_creation_count == 0u,
          "single-grid FP64 supervisor must have zero step FFT plan creations", h);

    fullmag_fdm_execution_receipt_v2 receipt{};
    receipt.abi_version = FULLMAG_FDM_EXECUTION_RECEIPT_ABI_V2;
    receipt.struct_size = sizeof(receipt);
    check(fullmag_fdm_backend_execution_receipt_v2(h, &receipt) == FULLMAG_FDM_OK,
          "get execution receipt v2 failed", h);
    check(receipt.hot_loop_full_vector_h2d_count == 0u,
          "single-grid FP64 supervisor must have zero hot-loop H2D transfers", h);
    check(receipt.hot_loop_full_vector_d2h_count == 0u,
          "single-grid FP64 supervisor must have zero hot-loop D2H transfers", h);

    fullmag_fdm_backend_destroy(h);
}

void verify_single_grid_fp32() {
    constexpr uint32_t nx = 4;
    constexpr uint32_t ny = 4;
    constexpr uint32_t nz = 1;
    constexpr uint64_t n = static_cast<uint64_t>(nx) * ny * nz;

    std::vector<double> m0(n * 3u, 0.0);
    for (uint64_t i = 0; i < n; ++i) {
        m0[3u * i + 2u] = 1.0;
    }

    fullmag_fdm_plan_desc plan{};
    plan.grid = {nx, ny, nz, 4.0e-9, 4.0e-9, 2.0e-9};
    plan.material = {8.0e5, 1.3e-11, 0.05, 2.211e5};
    plan.precision = FULLMAG_FDM_PRECISION_SINGLE;
    plan.integrator = FULLMAG_FDM_INTEGRATOR_HEUN;
    plan.enable_exchange = 1;
    plan.enable_demag = 0;
    plan.initial_magnetization_xyz = m0.data();
    plan.initial_magnetization_len = m0.size();
    plan.stats_mode = FULLMAG_FDM_STATS_NONE;
    plan.stats_stride = 1;

    fullmag_fdm_backend *h = fullmag_fdm_backend_create(&plan);
    check(h != nullptr, "single-grid FP32 create failed");

    check(fullmag_fdm_backend_supervisor_alloc_ring_v1(h, 2u) == FULLMAG_FDM_OK,
          "FP32 alloc_ring_v1(2) failed", h);
    check(fullmag_fdm_backend_supervisor_prepare_thermal_v1(h) == FULLMAG_FDM_OK,
          "FP32 prepare_thermal_v1 failed", h);
    check(fullmag_fdm_backend_supervisor_save_slot_v1(h, 0u) == FULLMAG_FDM_OK,
          "FP32 save_slot_v1(0) failed", h);
    check(fullmag_fdm_backend_supervisor_perturb_v1(
              h,
              0.04,
              FULLMAG_FDM_SUPERVISOR_PERTURB_RANDOM_TRANSVERSE |
                  FULLMAG_FDM_SUPERVISOR_PERTURB_LOW_K_PERIODIC,
              99ULL) == FULLMAG_FDM_OK,
          "FP32 perturb_v1 failed", h);

    std::vector<double> m1(n * 3u, 0.0);
    check(fullmag_fdm_backend_copy_field_f64(
              h, FULLMAG_FDM_OBSERVABLE_M, m1.data(), m1.size()) == FULLMAG_FDM_OK,
          "copy perturbed FP32 field failed", h);
    double max_transverse = 0.0;
    for (uint64_t i = 0; i < n; ++i) {
        const double mx = m1[3u * i + 0u];
        const double my = m1[3u * i + 1u];
        const double mz = m1[3u * i + 2u];
        const double norm = std::sqrt(mx * mx + my * my + mz * mz);
        check(std::fabs(norm - 1.0) < 1.0e-5, "FP32 perturbed spin must be unit norm");
        max_transverse = std::max(max_transverse, std::fabs(mx) + std::fabs(my));
    }
    check(max_transverse > 1.0e-3, "FP32 perturb_v1 must perturb magnetization");

    check(fullmag_fdm_backend_supervisor_restore_slot_v1(h, 0u) == FULLMAG_FDM_OK,
          "FP32 restore_slot_v1(0) failed", h);
    std::vector<double> m_restored(n * 3u, 0.0);
    check(fullmag_fdm_backend_copy_field_f64(
              h, FULLMAG_FDM_OBSERVABLE_M, m_restored.data(), m_restored.size()) == FULLMAG_FDM_OK,
          "copy restored FP32 field failed", h);
    for (size_t i = 0; i < m0.size(); ++i) {
        check(m_restored[i] == m0[i], "FP32 restore_slot_v1 must restore exact initial state");
    }

    check(fullmag_fdm_backend_set_thermal_v1(h, 120.0, 77ULL) == FULLMAG_FDM_OK,
          "FP32 set_thermal_v1(120 K) failed", h);
    fullmag_fdm_step_stats stats{};
    for (int s = 0; s < 3; ++s) {
        check(fullmag_fdm_backend_step(h, 1.0e-15, &stats) == FULLMAG_FDM_OK,
              "FP32 thermal Heun step failed", h);
    }
    check(fullmag_fdm_backend_set_thermal_v1(h, 0.0, 0u) == FULLMAG_FDM_OK,
          "FP32 set_thermal_v1(0 K) failed", h);

    fullmag_fdm_gpu_workspace_telemetry_v1 tel{};
    tel.abi_version = FULLMAG_FDM_GPU_WORKSPACE_TELEMETRY_ABI_V1;
    tel.struct_size = sizeof(tel);
    check(fullmag_fdm_backend_get_gpu_workspace_telemetry_v1(h, &tel) == FULLMAG_FDM_OK,
          "FP32 get workspace telemetry failed", h);
    check(tel.step_device_allocation_count == 0u,
          "single-grid FP32 supervisor must have zero step device allocations", h);

    fullmag_fdm_backend_destroy(h);
}

void verify_multilayer_fp64() {
    constexpr uint32_t nx = 4;
    constexpr uint32_t ny = 2;
    constexpr uint32_t nz = 1;
    constexpr uint64_t n = static_cast<uint64_t>(nx) * ny * nz;

    std::vector<double> m0(n * 3u, 0.0);
    for (uint64_t i = 0; i < n; ++i) {
        m0[3u * i + 2u] = 1.0;
    }

    fullmag_fdm_layer_desc_v2 layers[2]{};
    for (uint32_t l = 0; l < 2u; ++l) {
        layers[l].native_grid = {nx, ny, nz, 4.0e-9, 4.0e-9, (l == 0u ? 2.0e-9 : 4.0e-9)};
        layers[l].convolution_grid = layers[l].native_grid;
        layers[l].transfer_kind = FULLMAG_FDM_TRANSFER_IDENTITY;
        layers[l].layer_index = l;
        layers[l].z_offset_cells = static_cast<int32_t>(l);
        layers[l].material = {8.0e5, 1.3e-11, 0.05, 2.211e5};
        layers[l].initial_magnetization_xyz = m0.data();
        layers[l].initial_magnetization_len = m0.size();
    }

    fullmag_fdm_multilayer_plan_desc_v2 plan{};
    plan.kind = FULLMAG_FDM_PLAN_MULTILAYER_CONV;
    plan.precision = FULLMAG_FDM_PRECISION_DOUBLE;
    plan.integrator = FULLMAG_FDM_INTEGRATOR_RK4;
    plan.enable_exchange = 1;
    plan.enable_demag = 0;
    plan.layers = layers;
    plan.layer_count = 2u;
    plan.stats_mode = FULLMAG_FDM_STATS_NONE;
    plan.stats_stride = 1;

    fullmag_fdm_backend *h = fullmag_fdm_backend_create_v2(&plan);
    check(h != nullptr, "multilayer FP64 create failed");

    check(fullmag_fdm_backend_supervisor_alloc_ring_v1(h, 2u) == FULLMAG_FDM_OK,
          "multilayer alloc_ring_v1(2) failed", h);
    check(fullmag_fdm_backend_supervisor_prepare_thermal_v1(h) == FULLMAG_FDM_OK,
          "multilayer prepare_thermal_v1 failed", h);
    check(fullmag_fdm_backend_supervisor_save_slot_v1(h, 1u) == FULLMAG_FDM_OK,
          "multilayer save_slot_v1(1) failed", h);
    check(fullmag_fdm_backend_supervisor_perturb_v1(
              h,
              0.05,
              FULLMAG_FDM_SUPERVISOR_PERTURB_RANDOM_TRANSVERSE |
                  FULLMAG_FDM_SUPERVISOR_PERTURB_LOW_K_PERIODIC,
              2026ULL) == FULLMAG_FDM_OK,
          "multilayer perturb_v1 failed", h);

    std::vector<double> ml0(n * 3u), ml1(n * 3u);
    check(fullmag_fdm_backend_copy_layer_field_f64(
              h, 0u, FULLMAG_FDM_OBSERVABLE_M, ml0.data(), ml0.size()) == FULLMAG_FDM_OK,
          "copy multilayer layer 0 failed", h);
    check(fullmag_fdm_backend_copy_layer_field_f64(
              h, 1u, FULLMAG_FDM_OBSERVABLE_M, ml1.data(), ml1.size()) == FULLMAG_FDM_OK,
          "copy multilayer layer 1 failed", h);

    double layer_diff = 0.0;
    for (size_t i = 0; i < ml0.size(); ++i) {
        layer_diff += std::fabs(ml0[i] - ml1[i]);
    }
    check(layer_diff > 1.0e-3, "distinct layer stream_tags must produce distinct perturbations");

    check(fullmag_fdm_backend_supervisor_restore_slot_v1(h, 1u) == FULLMAG_FDM_OK,
          "multilayer restore_slot_v1(1) failed", h);
    check(fullmag_fdm_backend_copy_layer_field_f64(
              h, 0u, FULLMAG_FDM_OBSERVABLE_M, ml0.data(), ml0.size()) == FULLMAG_FDM_OK,
          "copy restored layer 0 failed", h);
    check(fullmag_fdm_backend_copy_layer_field_f64(
              h, 1u, FULLMAG_FDM_OBSERVABLE_M, ml1.data(), ml1.size()) == FULLMAG_FDM_OK,
          "copy restored layer 1 failed", h);
    for (size_t i = 0; i < m0.size(); ++i) {
        check(ml0[i] == m0[i] && ml1[i] == m0[i],
              "multilayer restore_slot_v1 must restore bit-exact initial state on all layers");
    }

    check(fullmag_fdm_backend_set_integrator_v1(h, FULLMAG_FDM_INTEGRATOR_HEUN) == FULLMAG_FDM_OK,
          "multilayer set_integrator_v1(HEUN) failed", h);
    check(fullmag_fdm_backend_set_thermal_v1(h, 150.0, 55ULL) == FULLMAG_FDM_OK,
          "multilayer set_thermal_v1(150 K) failed", h);
    fullmag_fdm_step_stats stats{};
    for (int s = 0; s < 4; ++s) {
        check(fullmag_fdm_backend_step(h, 1.0e-15, &stats) == FULLMAG_FDM_OK,
              "multilayer thermal Heun step failed", h);
    }
    check(fullmag_fdm_backend_set_thermal_v1(h, 0.0, 0u) == FULLMAG_FDM_OK,
          "multilayer set_thermal_v1(0 K) failed", h);
    check(fullmag_fdm_backend_set_integrator_v1(h, FULLMAG_FDM_INTEGRATOR_RK4) == FULLMAG_FDM_OK,
          "multilayer set_integrator_v1(RK4) failed", h);
    for (int s = 0; s < 2; ++s) {
        check(fullmag_fdm_backend_step(h, 1.0e-15, &stats) == FULLMAG_FDM_OK,
              "multilayer post-thermal RK4 step failed", h);
    }

    fullmag_fdm_gpu_workspace_telemetry_v1 tel{};
    tel.abi_version = FULLMAG_FDM_GPU_WORKSPACE_TELEMETRY_ABI_V1;
    tel.struct_size = sizeof(tel);
    check(fullmag_fdm_backend_get_gpu_workspace_telemetry_v1(h, &tel) == FULLMAG_FDM_OK,
          "multilayer get workspace telemetry failed", h);
    check(tel.step_device_allocation_count == 0u,
          "multilayer FP64 supervisor must have zero step device allocations", h);
    check(tel.step_fft_plan_creation_count == 0u,
          "multilayer FP64 supervisor must have zero step FFT plan creations", h);

    fullmag_fdm_execution_receipt_v2 receipt{};
    receipt.abi_version = FULLMAG_FDM_EXECUTION_RECEIPT_ABI_V2;
    receipt.struct_size = sizeof(receipt);
    check(fullmag_fdm_backend_execution_receipt_v2(h, &receipt) == FULLMAG_FDM_OK,
          "multilayer get execution receipt v2 failed", h);
    check(receipt.hot_loop_full_vector_h2d_count == 0u,
          "multilayer FP64 supervisor must have zero hot-loop H2D transfers", h);
    check(receipt.hot_loop_full_vector_d2h_count == 0u,
          "multilayer FP64 supervisor must have zero hot-loop D2H transfers", h);

    fullmag_fdm_backend_destroy(h);
}

} // namespace

int main() {
    if (!fullmag_fdm_is_available()) {
        std::puts("fdm_supervisor_cuda_runtime: SKIP (CUDA FDM unavailable)");
        return 0;
    }
    verify_null_and_bounds_guards();
    verify_single_grid_fp64();
    verify_single_grid_fp32();
    verify_multilayer_fp64();
    std::puts("fdm_supervisor_cuda_runtime: PASS");
    return 0;
}
