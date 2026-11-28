/*
 * smoke_context.cpp — Smoke test for the FDM backend.
 *
 * Verifies:
 *   1. fullmag_fdm_is_available() returns a valid result.
 *   2. Backend handle can be created from a minimal plan.
 *   3. Initial magnetization round-trips through upload/download.
 *   4. Device info can be queried.
 *   5. Handle can be destroyed without crash.
 */

#include "fullmag_fdm.h"

#include <algorithm>
#include <cmath>
#include <cstdio>
#include <cstdlib>
#include <string>
#include <vector>

static void check(bool condition, const char *msg) {
    if (!condition) {
        std::fprintf(stderr, "FAIL: %s\n", msg);
        std::exit(1);
    }
}

int main() {
    std::printf("=== FDM backend smoke test ===\n");

    // 1. Availability
    int available = fullmag_fdm_is_available();
    std::printf("CUDA available: %s\n", available ? "yes" : "no");

    if (!available) {
        std::printf("SKIP: no CUDA device, smoke test passes trivially.\n");
        return 0;
    }

    // 2. Create handle
    const uint32_t nx = 4, ny = 4, nz = 1;
    const uint64_t cell_count = nx * ny * nz;

    std::vector<double> m0(cell_count * 3);
    for (uint64_t i = 0; i < cell_count; i++) {
        m0[3 * i + 0] = 1.0;  // mx
        m0[3 * i + 1] = 0.0;  // my
        m0[3 * i + 2] = 0.0;  // mz
    }

    fullmag_fdm_plan_desc plan = {};
    plan.grid.nx = nx;
    plan.grid.ny = ny;
    plan.grid.nz = nz;
    plan.grid.dx = 2e-9;
    plan.grid.dy = 2e-9;
    plan.grid.dz = 2e-9;
    plan.material.saturation_magnetisation = 800e3;
    plan.material.exchange_stiffness = 13e-12;
    plan.material.damping = 0.5;
    plan.material.gyromagnetic_ratio = 2.211e5;
    plan.precision = FULLMAG_FDM_PRECISION_DOUBLE;
    plan.integrator = FULLMAG_FDM_INTEGRATOR_HEUN;
    plan.enable_exchange = 1;
    plan.initial_magnetization_xyz = m0.data();
    plan.initial_magnetization_len = cell_count * 3;

    fullmag_fdm_backend *handle = fullmag_fdm_backend_create(&plan);
    check(handle != nullptr, "backend_create returned NULL");

    const char *err = fullmag_fdm_backend_last_error(handle);
    if (err) {
        std::fprintf(stderr, "Create error: %s\n", err);
        fullmag_fdm_backend_destroy(handle);
        return 1;
    }
    std::printf("Handle created OK\n");

    // 3. Round-trip magnetization
    std::vector<double> m_out(cell_count * 3, 0.0);
    int rc = fullmag_fdm_backend_copy_field_f64(
        handle, FULLMAG_FDM_OBSERVABLE_M, m_out.data(), cell_count * 3);
    check(rc == FULLMAG_FDM_OK, "copy_field_f64 failed");

    double max_diff = 0.0;
    for (uint64_t i = 0; i < cell_count * 3; i++) {
        double diff = std::fabs(m0[i] - m_out[i]);
        if (diff > max_diff) max_diff = diff;
    }
    std::printf("Magnetization round-trip max diff: %.2e\n", max_diff);
    check(max_diff < 1e-14, "magnetization round-trip failed");

    // 4. Device info
    fullmag_fdm_device_info info = {};
    rc = fullmag_fdm_backend_get_device_info(handle, &info);
    check(rc == FULLMAG_FDM_OK, "get_device_info failed");
    std::printf("Device: %s (SM %d.%d), driver %d, runtime %d\n",
                info.name,
                info.compute_capability_major,
                info.compute_capability_minor,
                info.driver_version,
                info.runtime_version);

    // 5. One stub step
    fullmag_fdm_step_stats stats = {};
    rc = fullmag_fdm_backend_step(handle, 1e-14, &stats);
    check(rc == FULLMAG_FDM_OK, "step failed");
    std::printf("Step 1: t=%.2e s\n", stats.time_seconds);

    // 6. Stats mode NONE skips step-end scalar diagnostics but keeps metadata.
    fullmag_fdm_backend_destroy(handle);
    handle = nullptr;

    fullmag_fdm_plan_desc plan_no_stats = plan;
    plan_no_stats.enable_exchange = 0;
    plan_no_stats.has_external_field = 1;
    plan_no_stats.external_field_am[2] = 1e5;
    plan_no_stats.stats_mode = FULLMAG_FDM_STATS_NONE;

    fullmag_fdm_backend *no_stats_handle = fullmag_fdm_backend_create(&plan_no_stats);
    check(no_stats_handle != nullptr, "backend_create for stats NONE returned NULL");
    err = fullmag_fdm_backend_last_error(no_stats_handle);
    if (err) {
        std::fprintf(stderr, "Create error for stats NONE: %s\n", err);
        fullmag_fdm_backend_destroy(no_stats_handle);
        return 1;
    }

    fullmag_fdm_step_stats no_stats = {};
    rc = fullmag_fdm_backend_step(no_stats_handle, 1e-14, &no_stats);
    check(rc == FULLMAG_FDM_OK, "stats NONE step failed");
    check(no_stats.step == 1, "stats NONE step must return step metadata");
    check(no_stats.time_seconds > 0.0, "stats NONE step must return time metadata");
    check(no_stats.dt_seconds == 1e-14, "stats NONE step must return dt metadata");
    check(no_stats.total_energy_joules == 0.0, "stats NONE step must skip energy reductions");
    check(no_stats.max_effective_field_amplitude == 0.0, "stats NONE step must skip norm reductions");

    fullmag_fdm_step_stats none_snapshot = {};
    rc = fullmag_fdm_backend_snapshot_stats(no_stats_handle, &none_snapshot);
    check(rc == FULLMAG_FDM_OK, "snapshot_stats under stats NONE failed");
    check(none_snapshot.step == 1, "stats NONE snapshot_stats must preserve step metadata");
    check(none_snapshot.time_seconds > 0.0, "stats NONE snapshot_stats must preserve time metadata");
    check(none_snapshot.dt_seconds == 1e-14, "stats NONE snapshot_stats must preserve dt metadata");
    check(none_snapshot.total_energy_joules == 0.0,
          "stats NONE snapshot_stats must skip energy reductions");
    check(none_snapshot.max_effective_field_amplitude == 0.0 &&
              none_snapshot.max_torque_Apm == 0.0 &&
              none_snapshot.max_rhs_amplitude == 0.0,
          "stats NONE snapshot_stats must skip norm reductions");

    fullmag_fdm_stats_policy_v1 full_policy = {};
    full_policy.abi_version = FULLMAG_FDM_STATS_POLICY_ABI_V1;
    full_policy.struct_size = sizeof(full_policy);
    full_policy.mode = FULLMAG_FDM_STATS_FULL;
    full_policy.stride = 1;
    rc = fullmag_fdm_backend_set_stats_policy_v1(no_stats_handle, &full_policy);
    check(rc == FULLMAG_FDM_OK, "switching stats NONE handle to FULL policy failed");

    fullmag_fdm_step_stats snapshot_stats = {};
    rc = fullmag_fdm_backend_snapshot_stats(no_stats_handle, &snapshot_stats);
    check(rc == FULLMAG_FDM_OK, "snapshot_stats after stats FULL policy failed");
    check(snapshot_stats.step == 1, "snapshot_stats must preserve step metadata");
    check(snapshot_stats.max_effective_field_amplitude > 0.0,
          "snapshot_stats must still compute full diagnostics on demand");
    check(snapshot_stats.max_torque_Apm > 0.0,
          "transverse external field snapshot must report nonzero field torque");
    check(snapshot_stats.max_rhs_amplitude > 0.0,
          "transverse external field snapshot must report nonzero total RHS");
    fullmag_fdm_backend_destroy(no_stats_handle);

    // 7. Scalar energy-density ABI and component-count=1 async snapshots.
    fullmag_fdm_plan_desc plan_energy = plan;
    plan_energy.enable_exchange = 0;
    plan_energy.enable_demag = 0;
    plan_energy.has_external_field = 1;
    plan_energy.external_field_am[0] = 1e5;
    plan_energy.external_field_am[1] = 0.0;
    plan_energy.external_field_am[2] = 0.0;
    plan_energy.stats_mode = FULLMAG_FDM_STATS_NONE;
    fullmag_fdm_backend *energy_handle = fullmag_fdm_backend_create(&plan_energy);
    check(energy_handle != nullptr, "backend_create for scalar energy returned NULL");
    err = fullmag_fdm_backend_last_error(energy_handle);
    if (err) {
        std::fprintf(stderr, "Create error for scalar energy: %s\n", err);
        fullmag_fdm_backend_destroy(energy_handle);
        return 1;
    }
    const double mu0 = 4.0 * std::acos(-1.0) * 1e-7;
    const double expected_external_density =
        -mu0 * plan_energy.material.saturation_magnetisation * 1e5;
    std::vector<double> external_density(cell_count, 0.0);
    rc = fullmag_fdm_backend_copy_scalar_field_f64(
        energy_handle,
        FULLMAG_FDM_OBSERVABLE_EDEN_EXT,
        external_density.data(),
        cell_count);
    check(rc == FULLMAG_FDM_OK, "copy scalar EDEN_EXT failed");
    for (double value : external_density) {
        check(std::isfinite(value), "EDEN_EXT must be finite");
        check(std::fabs(value - expected_external_density) <
                  1e-8 * std::fabs(expected_external_density),
              "EDEN_EXT must match the SI external-energy density");
    }
    fullmag_fdm_field_snapshot *scalar_snapshot =
        fullmag_fdm_backend_begin_field_snapshot(
            energy_handle, FULLMAG_FDM_OBSERVABLE_EDEN_EXT);
    check(scalar_snapshot != nullptr, "begin scalar field snapshot failed");
    const void *scalar_data = nullptr;
    uint64_t scalar_len_bytes = 0;
    fullmag_fdm_snapshot_desc scalar_desc = {};
    rc = fullmag_fdm_field_snapshot_wait(
        scalar_snapshot, &scalar_data, &scalar_len_bytes, &scalar_desc);
    check(rc == FULLMAG_FDM_OK, "wait scalar field snapshot failed");
    check(scalar_data != nullptr, "scalar snapshot data must be present");
    check(scalar_desc.component_count == 1, "scalar snapshot must report one component");
    check(scalar_desc.scalar_bytes == sizeof(double), "scalar snapshot dtype must be f64");
    check(scalar_len_bytes == cell_count * sizeof(double),
          "scalar snapshot byte length must be one value per cell");
    fullmag_fdm_field_snapshot_destroy(scalar_snapshot);

    std::vector<fullmag_fdm_field_snapshot *> field_snapshots;
    for (std::size_t index = 0; index < 4; ++index) {
        auto *snapshot = fullmag_fdm_backend_begin_field_snapshot(
            energy_handle, FULLMAG_FDM_OBSERVABLE_M);
        check(snapshot != nullptr, "bounded field snapshot pool slot acquisition failed");
        field_snapshots.push_back(snapshot);
    }
    auto *field_pool_exhausted = fullmag_fdm_backend_begin_field_snapshot(
        energy_handle, FULLMAG_FDM_OBSERVABLE_M);
    check(field_pool_exhausted == nullptr,
          "bounded field snapshot pool must reject a fifth leased slot");
    err = fullmag_fdm_backend_last_error(energy_handle);
    check(err && std::string(err).find("fdm_async_snapshot_pool_exhausted") != std::string::npos,
          "field snapshot pool exhaustion must expose a stable reason code");

    const void *pool_data = nullptr;
    uint64_t pool_len_bytes = 0;
    fullmag_fdm_snapshot_desc pool_desc = {};
    rc = fullmag_fdm_field_snapshot_wait(
        field_snapshots.front(), &pool_data, &pool_len_bytes, &pool_desc);
    check(rc == FULLMAG_FDM_OK && pool_data != nullptr,
          "field snapshot pool slot must complete successfully");
    fullmag_fdm_field_snapshot_destroy(field_snapshots.front());
    field_snapshots.erase(field_snapshots.begin());

    auto *replacement_field_snapshot = fullmag_fdm_backend_begin_field_snapshot(
        energy_handle, FULLMAG_FDM_OBSERVABLE_M);
    check(replacement_field_snapshot != nullptr,
          "completed field snapshot slot must be reusable");
    for (auto *snapshot : field_snapshots) {
        rc = fullmag_fdm_field_snapshot_wait(
            snapshot, &pool_data, &pool_len_bytes, &pool_desc);
        check(rc == FULLMAG_FDM_OK, "field snapshot pool wait failed");
        fullmag_fdm_field_snapshot_destroy(snapshot);
    }
    rc = fullmag_fdm_field_snapshot_wait(
        replacement_field_snapshot, &pool_data, &pool_len_bytes, &pool_desc);
    check(rc == FULLMAG_FDM_OK, "replacement field snapshot wait failed");
    fullmag_fdm_field_snapshot_destroy(replacement_field_snapshot);

    std::vector<fullmag_fdm_preview_snapshot *> preview_snapshots;
    for (std::size_t index = 0; index < 4; ++index) {
        auto *snapshot = fullmag_fdm_backend_begin_preview_snapshot(
            energy_handle, FULLMAG_FDM_OBSERVABLE_M, 2, 2, 1, 0, 1);
        check(snapshot != nullptr, "bounded preview snapshot pool slot acquisition failed");
        preview_snapshots.push_back(snapshot);
    }
    auto *preview_pool_exhausted = fullmag_fdm_backend_begin_preview_snapshot(
        energy_handle, FULLMAG_FDM_OBSERVABLE_M, 2, 2, 1, 0, 1);
    check(preview_pool_exhausted == nullptr,
          "bounded preview snapshot pool must reject a fifth leased slot");
    err = fullmag_fdm_backend_last_error(energy_handle);
    check(err && std::string(err).find("fdm_async_preview_snapshot_pool_exhausted") != std::string::npos,
          "preview snapshot pool exhaustion must expose a stable reason code");

    rc = fullmag_fdm_preview_snapshot_wait(
        preview_snapshots.front(), &pool_data, &pool_len_bytes, &pool_desc);
    check(rc == FULLMAG_FDM_OK && pool_data != nullptr,
          "preview snapshot pool slot must complete successfully");
    fullmag_fdm_preview_snapshot_destroy(preview_snapshots.front());
    preview_snapshots.erase(preview_snapshots.begin());
    auto *replacement_preview_snapshot = fullmag_fdm_backend_begin_preview_snapshot(
        energy_handle, FULLMAG_FDM_OBSERVABLE_M, 2, 2, 1, 0, 1);
    check(replacement_preview_snapshot != nullptr,
          "completed preview snapshot slot must be reusable");
    for (auto *snapshot : preview_snapshots) {
        rc = fullmag_fdm_preview_snapshot_wait(
            snapshot, &pool_data, &pool_len_bytes, &pool_desc);
        check(rc == FULLMAG_FDM_OK, "preview snapshot pool wait failed");
        fullmag_fdm_preview_snapshot_destroy(snapshot);
    }
    rc = fullmag_fdm_preview_snapshot_wait(
        replacement_preview_snapshot, &pool_data, &pool_len_bytes, &pool_desc);
    check(rc == FULLMAG_FDM_OK, "replacement preview snapshot wait failed");
    fullmag_fdm_preview_snapshot_destroy(replacement_preview_snapshot);
    fullmag_fdm_backend_destroy(energy_handle);

    // 8. Accepted-state snapshot keeps field torque separate from direct torque.
    fullmag_fdm_plan_desc plan_direct_torque = plan;
    plan_direct_torque.enable_exchange = 0;
    plan_direct_torque.enable_demag = 0;
    plan_direct_torque.stats_mode = FULLMAG_FDM_STATS_FULL;
    plan_direct_torque.has_sot = 1;
    plan_direct_torque.sot_je = 1e12;
    plan_direct_torque.sot_xi_dl = 0.1;
    plan_direct_torque.sot_sigma[2] = 1.0;
    plan_direct_torque.sot_thickness = 1e-9;

    fullmag_fdm_backend *direct_torque_handle =
        fullmag_fdm_backend_create(&plan_direct_torque);
    check(direct_torque_handle != nullptr, "backend_create for direct torque returned NULL");
    err = fullmag_fdm_backend_last_error(direct_torque_handle);
    if (err) {
        std::fprintf(stderr, "Create error for direct torque: %s\n", err);
        fullmag_fdm_backend_destroy(direct_torque_handle);
        return 1;
    }

    fullmag_fdm_step_stats direct_torque_stats = {};
    rc = fullmag_fdm_backend_snapshot_stats(direct_torque_handle, &direct_torque_stats);
    check(rc == FULLMAG_FDM_OK, "snapshot_stats for direct torque failed");
    check(std::fabs(direct_torque_stats.max_torque_Apm) <= 1e-12,
          "direct torque must not change field-equilibrium torque");
    check(direct_torque_stats.max_rhs_amplitude > 0.0,
          "direct torque must contribute to accepted-state total RHS");
    fullmag_fdm_backend_destroy(direct_torque_handle);

    // 9. Demag-enabled refresh exercises the batched cuFFT workspace/plan path.
    fullmag_fdm_plan_desc plan_demag = plan;
    plan_demag.enable_exchange = 0;
    plan_demag.enable_demag = 1;
    plan_demag.stats_mode = FULLMAG_FDM_STATS_NONE;
    std::vector<double> m_demag = m0;
    const uint64_t inactive_cell = 5u;
    m_demag[3u * inactive_cell] = 0.0;
    m_demag[3u * inactive_cell + 1u] = 0.0;
    m_demag[3u * inactive_cell + 2u] = 0.0;
    std::vector<uint8_t> demag_active_mask(cell_count, 1u);
    demag_active_mask[inactive_cell] = 0u;
    const uint32_t demag_fft_nx = nx * 2u;
    const uint32_t demag_fft_ny = ny * 2u;
    const uint32_t demag_fft_nz = nz;
    const uint64_t demag_fft_cell_count = static_cast<uint64_t>(demag_fft_nx)
        * demag_fft_ny * demag_fft_nz;
    std::vector<double> demag_kernel_xx(demag_fft_cell_count * 2u, 0.0);
    std::vector<double> demag_kernel_yy(demag_fft_cell_count * 2u, 0.0);
    std::vector<double> demag_kernel_zz(demag_fft_cell_count * 2u, 0.0);
    std::vector<double> demag_kernel_xy(demag_fft_cell_count * 2u, 0.0);
    std::vector<double> demag_kernel_xz(demag_fft_cell_count * 2u, 0.0);
    std::vector<double> demag_kernel_yz(demag_fft_cell_count * 2u, 0.0);
    for (uint64_t i = 0; i < demag_fft_cell_count; ++i) {
        demag_kernel_xx[2u * i] = 1.0;
        demag_kernel_yy[2u * i] = 1.0;
        demag_kernel_zz[2u * i] = 1.0;
    }
    plan_demag.initial_magnetization_xyz = m_demag.data();
    plan_demag.active_mask = demag_active_mask.data();
    plan_demag.active_mask_len = cell_count;
    plan_demag.demag_kernel_xx_spectrum = demag_kernel_xx.data();
    plan_demag.demag_kernel_yy_spectrum = demag_kernel_yy.data();
    plan_demag.demag_kernel_zz_spectrum = demag_kernel_zz.data();
    plan_demag.demag_kernel_xy_spectrum = demag_kernel_xy.data();
    plan_demag.demag_kernel_xz_spectrum = demag_kernel_xz.data();
    plan_demag.demag_kernel_yz_spectrum = demag_kernel_yz.data();
    plan_demag.demag_kernel_spectrum_len = demag_fft_cell_count * 2u;
    plan_demag.demag_fft_nx = demag_fft_nx;
    plan_demag.demag_fft_ny = demag_fft_ny;
    plan_demag.demag_fft_nz = demag_fft_nz;

    fullmag_fdm_backend *demag_handle = fullmag_fdm_backend_create(&plan_demag);
    check(demag_handle != nullptr, "backend_create for demag returned NULL");
    err = fullmag_fdm_backend_last_error(demag_handle);
    if (err) {
        std::fprintf(stderr, "Create error for demag: %s\n", err);
        fullmag_fdm_backend_destroy(demag_handle);
        return 1;
    }

    rc = fullmag_fdm_backend_refresh_demag_observable(demag_handle);
    check(rc == FULLMAG_FDM_OK, "refresh_demag_observable failed");

    std::vector<double> h_demag(cell_count * 3, 0.0);
    rc = fullmag_fdm_backend_copy_field_f64(
        demag_handle, FULLMAG_FDM_OBSERVABLE_H_DEMAG, h_demag.data(), cell_count * 3);
    check(rc == FULLMAG_FDM_OK, "copy H_DEMAG after refresh failed");
    for (double value : h_demag) {
        check(std::isfinite(value), "H_DEMAG must stay finite after batched FFT refresh");
    }
    const double inactive_magnitude = std::fabs(h_demag[3u * inactive_cell])
        + std::fabs(h_demag[3u * inactive_cell + 1u])
        + std::fabs(h_demag[3u * inactive_cell + 2u]);
    std::printf("Inactive H_DEMAG: %.17g %.17g %.17g (sum %.17g)\n",
                h_demag[3u * inactive_cell], h_demag[3u * inactive_cell + 1u],
                h_demag[3u * inactive_cell + 2u], inactive_magnitude);
    double max_magnitude = 0.0;
    for (uint64_t i = 0; i < cell_count; ++i) {
        max_magnitude = std::max(max_magnitude,
                                 std::fabs(h_demag[3u * i])
                                     + std::fabs(h_demag[3u * i + 1u])
                                     + std::fabs(h_demag[3u * i + 2u]));
    }
    std::printf("Maximum H_DEMAG magnitude: %.17g\n", max_magnitude);
    check(inactive_magnitude > 1e-20,
          "full-domain H_DEMAG must remain observable in an inactive airbox cell");
    fullmag_fdm_backend_destroy(demag_handle);

    // 10. Destroy
    fullmag_fdm_backend_destroy(handle);
    std::printf("Handle destroyed OK\n");

    std::printf("=== PASS ===\n");
    return 0;
}
