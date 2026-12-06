/*
 * mtj_m3_2b_spatial_material_cuda_runtime.cpp - End-to-end CUDA runtime contract
 * for M3.2b FP64 single-grid & multilayer spatial material fields (`Ms`, `A`,
 * `alpha`, `Ku1`, `Ku2`, `AnisotropyAxis`, and harmonic/explicit exchange faces)
 * plus fail-closed FP32 and step-0 guards.
 */

#include "fullmag_fdm.h"

#include <cmath>
#include <cstdint>
#include <cstdio>
#include <cstdlib>
#include <cstring>
#include <vector>

namespace {

constexpr double kPi = 3.141592653589793238462643383279502884;
constexpr double kMu0 = 4.0 * kPi * 1.0e-7;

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

void check_close(double actual, double expected, double tol, const char *msg) {
    if (!std::isfinite(actual) || std::fabs(actual - expected) > tol) {
        std::fprintf(
            stderr,
            "FAIL: %s (actual=%.15g expected=%.15g diff=%.3e tol=%.3e)\n",
            msg, actual, expected, std::fabs(actual - expected), tol);
        std::exit(1);
    }
}

void verify_single_grid_spatial_anisotropy_and_guards() {
    constexpr uint32_t nx = 3;
    constexpr uint32_t ny = 1;
    constexpr uint32_t nz = 1;
    constexpr uint64_t n = nx * ny * nz;
    constexpr double dx = 2.0e-9;
    constexpr double dy = 2.0e-9;
    constexpr double dz = 2.0e-9;
    const double vol = dx * dy * dz;

    const std::vector<double> m0 = {
        0.6, 0.8, 0.0,
        0.0, 0.6, 0.8,
        std::sqrt(1.0 / 3.0), std::sqrt(1.0 / 3.0), std::sqrt(1.0 / 3.0),
    };
    const std::vector<double> ms_field = {7.0e5, 8.0e5, 9.0e5};
    const std::vector<double> ku1_field = {1.2e5, -4.0e4, 2.5e5};
    const std::vector<double> ku2_field = {3.0e4, 1.5e4, -2.0e4};
    // Deliberately unnormalized axis vectors to verify host normalization.
    const std::vector<double> axis_xyz = {
        2.0, 0.0, 0.0,
        0.0, 3.0, 4.0,
        0.0, 0.0, 5.0,
    };

    // 1. Single-grid FP32 create with ku1_field must fail closed.
    {
        fullmag_fdm_plan_desc fp32_plan{};
        fp32_plan.grid = {nx, ny, nz, dx, dy, dz};
        fp32_plan.material = {8.0e5, 1.3e-11, 0.02, 2.211e5};
        fp32_plan.precision = FULLMAG_FDM_PRECISION_SINGLE;
        fp32_plan.integrator = FULLMAG_FDM_INTEGRATOR_RK4;
        fp32_plan.initial_magnetization_xyz = m0.data();
        fp32_plan.initial_magnetization_len = m0.size();
        fp32_plan.stats_mode = FULLMAG_FDM_STATS_FULL;
        fp32_plan.stats_stride = 1;
        fp32_plan.ku1_field = ku1_field.data();
        fullmag_fdm_backend *bad = fullmag_fdm_backend_create(&fp32_plan);
        check(bad != nullptr, "expected error handle for FP32 ku1_field");
        const char *err = fullmag_fdm_backend_last_error(bad);
        check(err != nullptr &&
                  std::strstr(err, "single_grid_spatial_anisotropy_requires_fp64_double") != nullptr,
              "FP32 single-grid ku1_field error mismatch", bad);
        fullmag_fdm_backend_destroy(bad);
    }

    // 2. Single-grid FP32 set_spatial_material_fields_v1 must return ERR_UNSUPPORTED.
    {
        fullmag_fdm_plan_desc fp32_plan{};
        fp32_plan.grid = {nx, ny, nz, dx, dy, dz};
        fp32_plan.material = {8.0e5, 1.3e-11, 0.02, 2.211e5};
        fp32_plan.precision = FULLMAG_FDM_PRECISION_SINGLE;
        fp32_plan.integrator = FULLMAG_FDM_INTEGRATOR_RK4;
        fp32_plan.initial_magnetization_xyz = m0.data();
        fp32_plan.initial_magnetization_len = m0.size();
        fp32_plan.stats_mode = FULLMAG_FDM_STATS_FULL;
        fp32_plan.stats_stride = 1;
        fullmag_fdm_backend *h = fullmag_fdm_backend_create(&fp32_plan);
        check(h != nullptr, "FP32 single-grid handle failed");

        fullmag_fdm_spatial_material_fields_desc_v1 desc{};
        desc.abi_version = FULLMAG_FDM_SPATIAL_MATERIAL_FIELDS_ABI_V1;
        desc.struct_size = sizeof(desc);
        desc.anisotropy_axis_xyz = axis_xyz.data();
        desc.anisotropy_axis_len = axis_xyz.size();
        check(fullmag_fdm_backend_set_spatial_material_fields_v1(h, &desc) ==
                  FULLMAG_FDM_ERR_UNSUPPORTED,
              "FP32 single-grid setter must return ERR_UNSUPPORTED", h);
        fullmag_fdm_backend_destroy(h);
    }

    // 3. Single-grid FP64 analytic H_ani, EDEN_ANI, and step-0 guard.
    fullmag_fdm_plan_desc plan{};
    plan.grid = {nx, ny, nz, dx, dy, dz};
    plan.material = {8.0e5, 0.0, 0.02, 2.211e5};
    plan.precision = FULLMAG_FDM_PRECISION_DOUBLE;
    plan.integrator = FULLMAG_FDM_INTEGRATOR_RK4;
    plan.ms_field = ms_field.data();
    plan.ms_field_len = ms_field.size();
    plan.ku1_field = ku1_field.data();
    plan.ku2_field = ku2_field.data();
    plan.initial_magnetization_xyz = m0.data();
    plan.initial_magnetization_len = m0.size();
    plan.stats_mode = FULLMAG_FDM_STATS_FULL;
    plan.stats_stride = 1;

    fullmag_fdm_backend *handle = fullmag_fdm_backend_create(&plan);
    check(handle != nullptr, "FP64 single-grid handle creation failed");

    // ABI mismatch on valid handle returns ERR_ABI.
    fullmag_fdm_spatial_material_fields_desc_v1 bad_abi{};
    bad_abi.abi_version = 42u;
    bad_abi.struct_size = sizeof(bad_abi);
    check(fullmag_fdm_backend_set_spatial_material_fields_v1(handle, &bad_abi) ==
              FULLMAG_FDM_ERR_ABI,
          "bad single-grid ABI must return ERR_ABI", handle);

    // Bad axis length returns ERR_INVALID.
    fullmag_fdm_spatial_material_fields_desc_v1 bad_len{};
    bad_len.abi_version = FULLMAG_FDM_SPATIAL_MATERIAL_FIELDS_ABI_V1;
    bad_len.struct_size = sizeof(bad_len);
    bad_len.anisotropy_axis_xyz = axis_xyz.data();
    bad_len.anisotropy_axis_len = 3;
    check(fullmag_fdm_backend_set_spatial_material_fields_v1(handle, &bad_len) ==
              FULLMAG_FDM_ERR_INVALID,
          "wrong axis length must return ERR_INVALID", handle);

    // Valid spatial anisotropy axis upload succeeds and refreshes observables.
    fullmag_fdm_spatial_material_fields_desc_v1 desc{};
    desc.abi_version = FULLMAG_FDM_SPATIAL_MATERIAL_FIELDS_ABI_V1;
    desc.struct_size = sizeof(desc);
    desc.anisotropy_axis_xyz = axis_xyz.data();
    desc.anisotropy_axis_len = axis_xyz.size();
    check(fullmag_fdm_backend_set_spatial_material_fields_v1(handle, &desc) == FULLMAG_FDM_OK,
          "FP64 single-grid set_spatial_material_fields_v1 failed", handle);

    std::vector<double> h_ani(n * 3, 0.0);
    std::vector<double> eden_ani(n, 0.0);
    check(fullmag_fdm_backend_copy_field_f64(
              handle, FULLMAG_FDM_OBSERVABLE_H_ANI, h_ani.data(), h_ani.size()) == FULLMAG_FDM_OK,
          "copy single-grid H_ANI failed", handle);
    check(fullmag_fdm_backend_copy_scalar_field_f64(
              handle, FULLMAG_FDM_OBSERVABLE_EDEN_ANI, eden_ani.data(), eden_ani.size()) ==
              FULLMAG_FDM_OK,
          "copy single-grid EDEN_ANI failed", handle);

    double expected_total_e_ani = 0.0;
    for (uint64_t i = 0; i < n; ++i) {
        const double ux_raw = axis_xyz[3 * i + 0];
        const double uy_raw = axis_xyz[3 * i + 1];
        const double uz_raw = axis_xyz[3 * i + 2];
        const double inv_norm = 1.0 / std::sqrt(ux_raw * ux_raw + uy_raw * uy_raw + uz_raw * uz_raw);
        const double ux = ux_raw * inv_norm;
        const double uy = uy_raw * inv_norm;
        const double uz = uz_raw * inv_norm;
        const double mx = m0[3 * i + 0];
        const double my = m0[3 * i + 1];
        const double mz = m0[3 * i + 2];
        const double mu = mx * ux + my * uy + mz * uz;
        const double expected_eden =
            -(ku1_field[i] * mu * mu + ku2_field[i] * mu * mu * mu * mu);
        const double pref = (2.0 / (kMu0 * ms_field[i])) *
            (ku1_field[i] * mu + 2.0 * ku2_field[i] * mu * mu * mu);
        check_close(eden_ani[i], expected_eden, 1.0e-9, "single-grid EDEN_ANI mismatch");
        check_close(h_ani[3 * i + 0], pref * ux, 1.0e-6, "single-grid H_ANI x mismatch");
        check_close(h_ani[3 * i + 1], pref * uy, 1.0e-6, "single-grid H_ANI y mismatch");
        check_close(h_ani[3 * i + 2], pref * uz, 1.0e-6, "single-grid H_ANI z mismatch");
        expected_total_e_ani += expected_eden * vol;
    }

    fullmag_fdm_step_stats stats{};
    check(fullmag_fdm_backend_step(handle, 1.0e-15, &stats) == FULLMAG_FDM_OK,
          "single-grid RK4 step failed", handle);
    check(std::isfinite(stats.anisotropy_energy_joules), "anisotropy energy finite");
    check_close(stats.anisotropy_energy_joules, expected_total_e_ani, 1.0e-22,
                "post-1fs anisotropy energy close to initial");

    // Mutation after step 0 must fail closed.
    check(fullmag_fdm_backend_set_spatial_material_fields_v1(handle, &desc) ==
              FULLMAG_FDM_ERR_INVALID,
          "post-step single-grid setter must fail closed", handle);

    fullmag_fdm_backend_destroy(handle);
}

void verify_multilayer_spatial_fields_and_guards() {
    constexpr uint32_t nx = 2;
    constexpr uint32_t ny = 1;
    constexpr uint32_t nz = 1;
    constexpr uint64_t n = nx * ny * nz;
    constexpr double dx = 2.0e-9;
    constexpr double dy = 2.0e-9;
    constexpr double dz = 2.0e-9;
    const double vol = dx * dy * dz;

    const std::vector<double> m_l0 = {1.0, 0.0, 0.0, 0.6, 0.8, 0.0};
    const std::vector<double> m_l1 = {0.0, 1.0, 0.0, 0.0, 0.0, 1.0};

    fullmag_fdm_layer_desc_v2 layers[2]{};
    for (uint32_t i = 0; i < 2; ++i) {
        layers[i].native_grid = {nx, ny, nz, dx, dy, dz};
        layers[i].convolution_grid = {nx, ny, nz, dx, dy, dz};
        layers[i].transfer_kind = FULLMAG_FDM_TRANSFER_IDENTITY;
        layers[i].layer_index = i;
        layers[i].z_offset_cells = static_cast<int32_t>(i);
        layers[i].material = {8.0e5, 1.3e-11, 0.02, 2.211e5};
        layers[i].initial_magnetization_xyz = (i == 0) ? m_l0.data() : m_l1.data();
        layers[i].initial_magnetization_len = n * 3;
    }

    // 1. FP32 multilayer handle must reject set_multilayer_spatial_material_fields_v1.
    {
        fullmag_fdm_multilayer_plan_desc_v2 fp32_plan{};
        fp32_plan.kind = FULLMAG_FDM_PLAN_MULTILAYER_CONV;
        fp32_plan.precision = FULLMAG_FDM_PRECISION_SINGLE;
        fp32_plan.integrator = FULLMAG_FDM_INTEGRATOR_HEUN;
        fp32_plan.enable_exchange = 1;
        fp32_plan.layers = layers;
        fp32_plan.layer_count = 2;
        fp32_plan.stats_mode = FULLMAG_FDM_STATS_NONE;
        fp32_plan.stats_stride = 1;

        fullmag_fdm_backend *h = fullmag_fdm_backend_create_v2(&fp32_plan);
        check(h != nullptr, "FP32 multilayer handle creation failed");
        fullmag_fdm_multilayer_spatial_material_fields_desc_v1 desc{};
        desc.abi_version = FULLMAG_FDM_MULTILAYER_SPATIAL_MATERIAL_FIELDS_ABI_V1;
        desc.struct_size = sizeof(desc);
        check(fullmag_fdm_backend_set_multilayer_spatial_material_fields_v1(h, &desc) ==
                  FULLMAG_FDM_ERR_UNSUPPORTED,
              "FP32 multilayer setter must return ERR_UNSUPPORTED", h);
        fullmag_fdm_backend_destroy(h);
    }

    // 2. FP64 multilayer runtime checks.
    fullmag_fdm_multilayer_plan_desc_v2 plan{};
    plan.kind = FULLMAG_FDM_PLAN_MULTILAYER_CONV;
    plan.precision = FULLMAG_FDM_PRECISION_DOUBLE;
    plan.integrator = FULLMAG_FDM_INTEGRATOR_HEUN;
    plan.enable_exchange = 1;
    plan.layers = layers;
    plan.layer_count = 2;
    plan.stats_mode = FULLMAG_FDM_STATS_FULL;
    plan.stats_stride = 1;

    fullmag_fdm_backend *handle = fullmag_fdm_backend_create_v2(&plan);
    check(handle != nullptr, "FP64 multilayer handle creation failed");

    const std::vector<double> ms_l0 = {6.0e5, 1.0e6};
    const std::vector<double> a_l0 = {1.0e-11, 2.0e-11};
    const std::vector<double> alpha_l0 = {0.01, 0.05};
    const std::vector<double> ku1_l0 = {2.0e5, 5.0e4};
    const std::vector<double> ku2_l0 = {1.0e4, 2.0e4};
    const std::vector<double> axis_l0 = {1.0, 0.0, 0.0, 0.0, 1.0, 0.0};

    // Negative active Ms check -> ERR_INVALID.
    {
        const std::vector<double> bad_ms = {6.0e5, 0.0};
        fullmag_fdm_layer_spatial_material_v1 e{};
        e.layer_index = 0;
        e.cell_count = n;
        e.ms_field = bad_ms.data();
        fullmag_fdm_multilayer_spatial_material_fields_desc_v1 d{};
        d.abi_version = FULLMAG_FDM_MULTILAYER_SPATIAL_MATERIAL_FIELDS_ABI_V1;
        d.struct_size = sizeof(d);
        d.layers = &e;
        d.entry_count = 1;
        check(fullmag_fdm_backend_set_multilayer_spatial_material_fields_v1(handle, &d) ==
                  FULLMAG_FDM_ERR_INVALID,
              "zero active ms_field must fail with ERR_INVALID", handle);
    }

    // Duplicate layer_index check -> ERR_INVALID.
    {
        fullmag_fdm_layer_spatial_material_v1 dup[2]{};
        dup[0].layer_index = 0;
        dup[0].cell_count = n;
        dup[1].layer_index = 0;
        dup[1].cell_count = n;
        fullmag_fdm_multilayer_spatial_material_fields_desc_v1 d{};
        d.abi_version = FULLMAG_FDM_MULTILAYER_SPATIAL_MATERIAL_FIELDS_ABI_V1;
        d.struct_size = sizeof(d);
        d.layers = dup;
        d.entry_count = 2;
        check(fullmag_fdm_backend_set_multilayer_spatial_material_fields_v1(handle, &d) ==
                  FULLMAG_FDM_ERR_INVALID,
              "duplicate layer_index must fail with ERR_INVALID", handle);
    }

    // Partial exchange faces check -> ERR_INVALID.
    {
        fullmag_fdm_layer_spatial_material_v1 part{};
        part.layer_index = 0;
        part.cell_count = n;
        part.exchange_face_x_plus = a_l0.data();
        fullmag_fdm_multilayer_spatial_material_fields_desc_v1 d{};
        d.abi_version = FULLMAG_FDM_MULTILAYER_SPATIAL_MATERIAL_FIELDS_ABI_V1;
        d.struct_size = sizeof(d);
        d.layers = &part;
        d.entry_count = 1;
        check(fullmag_fdm_backend_set_multilayer_spatial_material_fields_v1(handle, &d) ==
                  FULLMAG_FDM_ERR_INVALID,
              "partial exchange faces must fail with ERR_INVALID", handle);
    }

    // Valid upload on layer 0 (with a_field harmonic exchange derivation).
    fullmag_fdm_layer_spatial_material_v1 entry0{};
    entry0.layer_index = 0;
    entry0.cell_count = n;
    entry0.ms_field = ms_l0.data();
    entry0.a_field = a_l0.data();
    entry0.alpha_field = alpha_l0.data();
    entry0.ku1_field = ku1_l0.data();
    entry0.ku2_field = ku2_l0.data();
    entry0.anisotropy_axis_xyz = axis_l0.data();

    fullmag_fdm_multilayer_spatial_material_fields_desc_v1 desc{};
    desc.abi_version = FULLMAG_FDM_MULTILAYER_SPATIAL_MATERIAL_FIELDS_ABI_V1;
    desc.struct_size = sizeof(desc);
    desc.layers = &entry0;
    desc.entry_count = 1;
    check(fullmag_fdm_backend_set_multilayer_spatial_material_fields_v1(handle, &desc) ==
              FULLMAG_FDM_OK,
          "valid multilayer spatial material upload failed", handle);

    // Check layer 0 harmonic exchange field & spatial anisotropy field & scalars.
    std::vector<double> h_ex_0(n * 3, 0.0);
    std::vector<double> h_ani_0(n * 3, 0.0);
    check(fullmag_fdm_backend_copy_layer_field_f64(
              handle, 0, FULLMAG_FDM_OBSERVABLE_H_EX, h_ex_0.data(), h_ex_0.size()) ==
              FULLMAG_FDM_OK,
          "copy layer 0 H_EX failed", handle);
    check(fullmag_fdm_backend_copy_layer_field_f64(
              handle, 0, FULLMAG_FDM_OBSERVABLE_H_ANI, h_ani_0.data(), h_ani_0.size()) ==
              FULLMAG_FDM_OK,
          "copy layer 0 H_ANI failed", handle);

    const double a_harm = 2.0 * a_l0[0] * a_l0[1] / (a_l0[0] + a_l0[1]);
    const double inv_dx2 = 1.0 / (dx * dx);
    const double dm_x = m_l0[3] - m_l0[0];
    const double dm_y = m_l0[4] - m_l0[1];
    check_close(h_ex_0[0], (2.0 / (kMu0 * ms_l0[0])) * a_harm * dm_x * inv_dx2, 1.0e-5,
                "layer 0 cell 0 harmonic H_EX x mismatch");
    check_close(h_ex_0[1], (2.0 / (kMu0 * ms_l0[0])) * a_harm * dm_y * inv_dx2, 1.0e-5,
                "layer 0 cell 0 harmonic H_EX y mismatch");
    check_close(h_ex_0[3], (2.0 / (kMu0 * ms_l0[1])) * a_harm * (-dm_x) * inv_dx2, 1.0e-5,
                "layer 0 cell 1 harmonic H_EX x mismatch");

    // Cell 0: m=(1,0,0), u=(1,0,0) -> mu=1, prefactor=2/(mu0*ms0)*(ku1+2*ku2)
    const double exp_h0_x =
        (2.0 / (kMu0 * ms_l0[0])) * (ku1_l0[0] + 2.0 * ku2_l0[0]);
    check_close(h_ani_0[0], exp_h0_x, 1.0e-6, "layer 0 cell 0 H_ANI x mismatch");
    check_close(h_ani_0[1], 0.0, 1.0e-6, "layer 0 cell 0 H_ANI y mismatch");

    // Cell 1: m=(0.6,0.8,0), u=(0,1,0) -> mu=0.8
    const double mu1 = 0.8;
    const double exp_h1_y =
        (2.0 / (kMu0 * ms_l0[1])) * (ku1_l0[1] * mu1 + 2.0 * ku2_l0[1] * mu1 * mu1 * mu1);
    check_close(h_ani_0[3], 0.0, 1.0e-6, "layer 0 cell 1 H_ANI x mismatch");
    check_close(h_ani_0[4], exp_h1_y, 1.0e-6, "layer 0 cell 1 H_ANI y mismatch");

    fullmag_fdm_multilayer_layer_scalars_v1 scalars[2]{};
    check(fullmag_fdm_multilayer_snapshot_scalars_v1(handle, scalars, 2) == FULLMAG_FDM_OK,
          "multilayer snapshot scalars failed", handle);
    check_close(scalars[0].m_weight, vol * (ms_l0[0] + ms_l0[1]), 1.0e-28,
                "layer 0 m_weight must sum vol * ms_field[i]");
    const double expected_l0_e_ani =
        -vol * ((ku1_l0[0] + ku2_l0[0]) + (ku1_l0[1] * mu1 * mu1 + ku2_l0[1] * std::pow(mu1, 4)));
    check_close(scalars[0].e_ani, expected_l0_e_ani, 1.0e-22,
                "layer 0 e_ani must match cellwise anisotropy energy");

    fullmag_fdm_step_stats stats{};
    check(fullmag_fdm_backend_step(handle, 1.0e-15, &stats) == FULLMAG_FDM_OK,
          "multilayer Heun step failed", handle);
    check(std::isfinite(stats.total_energy_joules), "multilayer step total energy finite");

    // Step-0 guard after taking 1 step -> ERR_INVALID.
    check(fullmag_fdm_backend_set_multilayer_spatial_material_fields_v1(handle, &desc) ==
              FULLMAG_FDM_ERR_INVALID,
          "post-step multilayer setter must fail closed", handle);

    fullmag_fdm_backend_destroy(handle);
}

} // namespace

int main() {
    verify_single_grid_spatial_anisotropy_and_guards();
    verify_multilayer_spatial_fields_and_guards();
    std::printf("M3.2b spatial material CUDA runtime: PASS\n");
    return 0;
}
