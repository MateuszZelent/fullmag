/*
 * multilayer_create_v2_contract.cpp - native FDM v2 create contract.
 *
 * The v2 entrypoint must validate multilayer plans explicitly and keep staged
 * multilayer execution out of the legacy single-grid ABI.
 */

#include "fullmag_fdm.h"

#include <cuda_runtime_api.h>

#include <algorithm>
#include <cstdio>
#include <cstdlib>
#include <cstring>
#include <cmath>
#include <vector>

extern "C" int fullmag_fdm_test_inject_rotated_dmi_refresh_failure_once(
    fullmag_fdm_backend *handle);

namespace {

void check(bool condition, const char *msg) {
    if (!condition) {
        std::fprintf(stderr, "FAIL: %s\n", msg);
        std::exit(1);
    }
}

void check_error_contains(fullmag_fdm_backend *handle, const char *needle) {
    const char *message = fullmag_fdm_backend_last_error(handle);
    check(message != nullptr, "expected create_v2 to expose a last_error message");
    check(std::strstr(message, needle) != nullptr, message);
}

fullmag_fdm_execution_receipt_v2 execution_receipt(fullmag_fdm_backend *handle) {
    fullmag_fdm_execution_receipt_v2 receipt{};
    receipt.abi_version = FULLMAG_FDM_EXECUTION_RECEIPT_ABI_V2;
    receipt.struct_size = sizeof(receipt);
    check(fullmag_fdm_backend_execution_receipt_v2(handle, &receipt) == FULLMAG_FDM_OK,
          "execution receipt query failed");
    return receipt;
}

void check_close(double actual, double expected, double tolerance, const char *msg) {
    if (std::fabs(actual - expected) > tolerance) {
        std::fprintf(stderr, "FAIL: %s (actual=%g expected=%g)\n", msg, actual, expected);
        std::exit(1);
    }
}

fullmag_fdm_layer_desc_v2 make_layer(uint32_t index, const double *m) {
    fullmag_fdm_layer_desc_v2 layer{};
    layer.native_grid = {1, 1, 1, 1.0e-9, 1.0e-9, 1.0e-9};
    layer.convolution_grid = {1, 1, 1, 1.0e-9, 1.0e-9, 1.0e-9};
    layer.transfer_kind = FULLMAG_FDM_TRANSFER_IDENTITY;
    layer.layer_index = index;
    layer.z_offset_cells = static_cast<int32_t>(index);
    layer.material = {800000.0, 1.3e-11, 0.02, 2.211e5};
    layer.initial_magnetization_xyz = m;
    layer.initial_magnetization_len = 3;
    return layer;
}

fullmag_fdm_multilayer_plan_desc_v2 make_plan(
    const fullmag_fdm_layer_desc_v2 *layers,
    uint32_t layer_count)
{
    fullmag_fdm_multilayer_plan_desc_v2 plan{};
    plan.kind = FULLMAG_FDM_PLAN_MULTILAYER_CONV;
    plan.precision = FULLMAG_FDM_PRECISION_DOUBLE;
    plan.integrator = FULLMAG_FDM_INTEGRATOR_HEUN;
    plan.enable_exchange = 1;
    plan.layers = layers;
    plan.layer_count = layer_count;
    plan.stats_mode = FULLMAG_FDM_STATS_NONE;
    plan.stats_stride = 1;
    return plan;
}

fullmag_fdm_plan_desc make_single_grid_plan(const double *m) {
    fullmag_fdm_plan_desc plan{};
    plan.grid = {1, 1, 1, 1.0e-9, 1.0e-9, 1.0e-9};
    plan.material = {800000.0, 1.3e-11, 0.02, 2.211e5};
    plan.precision = FULLMAG_FDM_PRECISION_DOUBLE;
    plan.integrator = FULLMAG_FDM_INTEGRATOR_HEUN;
    plan.initial_magnetization_xyz = m;
    plan.initial_magnetization_len = 3;
    return plan;
}

fullmag_fdm_tensor_kernel_desc_v2 make_kernel(
    uint32_t dst_layer,
    uint32_t src_layer,
    const fullmag_fdm_complex64 *component)
{
    fullmag_fdm_tensor_kernel_desc_v2 kernel{};
    kernel.fft_grid = {2, 2, 2, 1.0e-9, 1.0e-9, 1.0e-9};
    kernel.dst_layer = dst_layer;
    kernel.src_layer = src_layer;
    kernel.kernel_xx = component;
    kernel.kernel_yy = component;
    kernel.kernel_zz = component;
    kernel.kernel_xy = component;
    kernel.kernel_xz = component;
    kernel.kernel_yz = component;
    kernel.kernel_len = 8;
    return kernel;
}

void invalid_plan_reports_validation_error() {
    fullmag_fdm_multilayer_plan_desc_v2 plan{};
    plan.kind = FULLMAG_FDM_PLAN_MULTILAYER_CONV;
    plan.precision = FULLMAG_FDM_PRECISION_DOUBLE;
    plan.integrator = FULLMAG_FDM_INTEGRATOR_HEUN;

    fullmag_fdm_backend *handle = fullmag_fdm_backend_create_v2(&plan);
    check(handle != nullptr, "invalid create_v2 plan should return an error handle");
    check_error_contains(handle, "layer_count must be greater than zero");
    fullmag_fdm_backend_destroy(handle);
}

void invalid_transfer_kind_reports_validation_error() {
    const double m0[3] = {1.0, 0.0, 0.0};
    fullmag_fdm_layer_desc_v2 layer = make_layer(0, m0);
    layer.transfer_kind = static_cast<fullmag_fdm_transfer_kind>(999);
    fullmag_fdm_multilayer_plan_desc_v2 plan = make_plan(&layer, 1);

    fullmag_fdm_backend *handle = fullmag_fdm_backend_create_v2(&plan);
    check(handle != nullptr, "invalid transfer_kind should return an error handle");
    check_error_contains(handle, "unknown layer transfer_kind in v2 plan");
    fullmag_fdm_backend_destroy(handle);
}

void centered_aligned_transfer_rejects_malformed_geometry() {
    const double magnetization[3] = {1.0, 0.0, 0.0};
    fullmag_fdm_layer_desc_v2 layer = make_layer(0, magnetization);
    layer.transfer_kind = FULLMAG_FDM_TRANSFER_CENTERED_ALIGNED;
    layer.native_grid = {1, 1, 1, 1.0e-9, 1.0e-9, 1.0e-9};
    layer.convolution_grid = {2, 1, 1, 1.0e-9, 1.0e-9, 1.0e-9};
    layer.z_offset_cells = 0;
    auto plan = make_plan(&layer, 1);

    fullmag_fdm_backend *handle = fullmag_fdm_backend_create_v2(&plan);
    check(handle != nullptr, "invalid centered-aligned plan should return an error handle");
    check_error_contains(handle, "centered-aligned transfer requires equal cell sizes");
    fullmag_fdm_backend_destroy(handle);

    layer.convolution_grid = {3, 1, 1, 1.0e-9, 1.0e-9, 1.0e-9};
    layer.z_offset_cells = 1;
    handle = fullmag_fdm_backend_create_v2(&plan);
    check(handle != nullptr, "nonzero centered-aligned z offset should return an error handle");
    check_error_contains(handle, "zero z offset");
    fullmag_fdm_backend_destroy(handle);

    constexpr double cell = 1.0e-9;
    const double centered_m[3] = {1.0, 0.0, 0.0};
    double identity_m[15] = {};
    for (uint32_t index = 0; index < 5; ++index) {
        identity_m[index * 3] = 1.0;
    }
    fullmag_fdm_layer_desc_v2 layers[2] = {
        make_layer(0, centered_m),
        make_layer(1, identity_m),
    };
    layers[0].transfer_kind = FULLMAG_FDM_TRANSFER_CENTERED_ALIGNED;
    layers[0].native_grid = {1, 1, 1, cell, cell, cell};
    layers[0].convolution_grid = {3, 1, 1, cell, cell, cell};
    layers[0].z_offset_cells = 0;
    layers[1].native_grid = {5, 1, 1, cell, cell, cell};
    layers[1].convolution_grid = {5, 1, 1, cell, cell, cell};
    layers[1].initial_magnetization_len = 15;
    auto mixed_grid_plan = make_plan(layers, 2);
    handle = fullmag_fdm_backend_create_v2(&mixed_grid_plan);
    check(handle != nullptr,
          "mixed centered-aligned convolution grids should return an error handle");
    check_error_contains(handle, "one common convolution grid");
    fullmag_fdm_backend_destroy(handle);

    // Identity layers in a centered-aligned group must occupy the common
    // convolution grid exactly; otherwise the inferred center would be ambiguous.
    layers[1].native_grid = {1, 1, 1, cell, cell, cell};
    layers[1].convolution_grid = {3, 1, 1, cell, cell, cell};
    layers[1].initial_magnetization_len = 3;
    handle = fullmag_fdm_backend_create_v2(&mixed_grid_plan);
    check(handle != nullptr,
          "non-common identity grid should return an error handle");
    check_error_contains(handle, "identity native grids equal to that common grid");
    fullmag_fdm_backend_destroy(handle);

    // Even a common identity grid is invalid if its native cell spacing differs.
    layers[1].native_grid = {3, 1, 1, 2.0 * cell, cell, cell};
    layers[1].convolution_grid = {3, 1, 1, cell, cell, cell};
    layers[1].initial_magnetization_len = 9;
    handle = fullmag_fdm_backend_create_v2(&mixed_grid_plan);
    check(handle != nullptr,
          "mismatched native cell size should return an error handle");
    check_error_contains(handle, "matching native cell sizes");
    fullmag_fdm_backend_destroy(handle);

    // The new centered group cannot mix with legacy zero-origin push/pull maps.
    layers[1].transfer_kind = FULLMAG_FDM_TRANSFER_PUSH_PULL;
    layers[1].native_grid = {3, 1, 1, cell, cell, cell};
    layers[1].convolution_grid = {3, 1, 1, cell, cell, cell};
    handle = fullmag_fdm_backend_create_v2(&mixed_grid_plan);
    check(handle != nullptr,
          "mixed centered and legacy push/pull group should return an error handle");
    check_error_contains(handle, "identity or centered-aligned layers");
    fullmag_fdm_backend_destroy(handle);
}

void centered_aligned_transfer_embeds_masks_and_pulls_native_fields() {
    if (fullmag_fdm_is_available() == 0) {
        std::printf("centered-aligned multilayer transfer check skipped: CUDA backend unavailable\n");
        return;
    }

    constexpr double cell = 1.0e-9;
    constexpr uint64_t fft_cell_count = 4u * 4u * 2u;
    std::vector<double> film_m(4u * 3u, 0.0);
    std::vector<double> cylinder_m(4u * 2u * 2u * 3u, 0.0);
    for (std::size_t cell_index = 0; cell_index < film_m.size() / 3; ++cell_index) {
        film_m[cell_index * 3] = 1.0;
    }
    for (std::size_t cell_index = 0; cell_index < cylinder_m.size() / 3; ++cell_index) {
        cylinder_m[cell_index * 3] = 0.5;
    }

    std::vector<uint8_t> cylinder_mask(4u * 2u * 2u, 1);
    cylinder_mask[2] = 0; // x=2,y=0,z=0: omit this source and zero its pulled field.

    fullmag_fdm_layer_desc_v2 layers[2] = {
        make_layer(0, film_m.data()),
        make_layer(1, cylinder_m.data()),
    };
    layers[0].transfer_kind = FULLMAG_FDM_TRANSFER_CENTERED_ALIGNED;
    layers[0].native_grid = {2, 2, 1, cell, cell, cell};
    layers[0].convolution_grid = {4, 4, 2, cell, cell, cell};
    layers[0].z_offset_cells = 0;
    layers[0].material.saturation_magnetisation = 2.0;
    layers[0].initial_magnetization_len = film_m.size();

    layers[1].transfer_kind = FULLMAG_FDM_TRANSFER_CENTERED_ALIGNED;
    layers[1].native_grid = {4, 2, 2, cell, cell, cell};
    layers[1].convolution_grid = {4, 4, 2, cell, cell, cell};
    layers[1].z_offset_cells = 0;
    layers[1].material.saturation_magnetisation = 3.0;
    layers[1].active_mask = cylinder_mask.data();
    layers[1].active_mask_len = cylinder_mask.size();
    layers[1].initial_magnetization_len = cylinder_m.size();

    // A constant Kxx spectrum makes the diagnostic tensor operation a
    // negative identity on the common scratch grid; other tensor components are zero.
    // This isolates centered embedding/cropping, Ms weighting, and masks.
    std::vector<fullmag_fdm_complex64> kxx(
        fft_cell_count, fullmag_fdm_complex64{1.0, 0.0});
    std::vector<fullmag_fdm_complex64> zero(
        fft_cell_count, fullmag_fdm_complex64{0.0, 0.0});
    std::vector<fullmag_fdm_tensor_kernel_desc_v2> kernels(4);
    for (uint32_t dst_layer = 0; dst_layer < 2; ++dst_layer) {
        for (uint32_t src_layer = 0; src_layer < 2; ++src_layer) {
            auto &kernel = kernels[dst_layer * 2 + src_layer];
            kernel = make_kernel(dst_layer, src_layer, kxx.data());
            kernel.fft_grid = {4, 4, 2, cell, cell, cell};
            kernel.kernel_len = fft_cell_count;
            kernel.kernel_yy = zero.data();
            kernel.kernel_zz = zero.data();
            kernel.kernel_xy = zero.data();
            kernel.kernel_xz = zero.data();
            kernel.kernel_yz = zero.data();
        }
    }

    auto plan = make_plan(layers, 2);
    plan.enable_exchange = 1;
    plan.enable_demag = 1;
    plan.kernels = kernels.data();
    plan.kernel_count = static_cast<uint32_t>(kernels.size());
    fullmag_fdm_backend *handle = fullmag_fdm_backend_create_v2(&plan);
    check(handle != nullptr, "centered-aligned multilayer transfer creation failed");
    check_error_contains(handle, "uploaded 2 layers and 4 tensor kernels");
    check(fullmag_fdm_backend_refresh_multilayer_demag(handle) == FULLMAG_FDM_OK,
          "centered-aligned pairwise CUDA demag refresh failed");

    std::vector<double> film_h(film_m.size(), 0.0);
    std::vector<double> cylinder_h(cylinder_m.size(), 0.0);
    check(fullmag_fdm_backend_copy_layer_field_f64(
              handle, 0, FULLMAG_FDM_OBSERVABLE_H_DEMAG,
              film_h.data(), film_h.size()) == FULLMAG_FDM_OK,
          "centered-aligned film field copy failed");
    check(fullmag_fdm_backend_copy_layer_field_f64(
              handle, 1, FULLMAG_FDM_OBSERVABLE_H_DEMAG,
              cylinder_h.data(), cylinder_h.size()) == FULLMAG_FDM_OK,
          "centered-aligned cylinder field copy failed");

    check_close(film_h[0], -3.5, 1.0e-12,
                "centered film cell must overlap the offset cylinder cell");
    check_close(film_h[3], -2.0, 1.0e-12,
                "masked cylinder source must not contribute to film field");
    check_close(cylinder_h[3], -3.5, 1.0e-12,
                "centered-aligned pull must crop the shared overlap to native coordinates");
    check_close(cylinder_h[6], 0.0, 1.0e-12,
                "inactive cylinder cell must have zero pulled field");
    check_close(cylinder_h[9u * 3u], -1.5, 1.0e-12,
                "cylinder cells beyond the film z extent must retain native-z fields");

    fullmag_fdm_step_stats stats{};
    check(fullmag_fdm_backend_step(handle, 1.0e-13, &stats) == FULLMAG_FDM_OK,
          "centered-aligned batched multilayer Heun step failed");
    check(stats.multilayer_refresh_count == 1 &&
              stats.multilayer_forward_fft_count == 2 &&
              stats.multilayer_inverse_fft_count == 2 &&
              stats.multilayer_pair_accumulation_count == kernels.size(),
          "centered-aligned common-grid telemetry must report batched L FFT and L-squared pair work");
    fullmag_fdm_backend_destroy(handle);
}

void periodic_xy_bb_wraps_only_axes_that_span_the_common_grid() {
    if (fullmag_fdm_is_available() == 0) {
        std::printf("periodic XY BB seam check skipped: CUDA backend unavailable\n");
        return;
    }

    constexpr double pitch = 1.0e-9;
    constexpr double dmi = 2.0e-3;
    constexpr double mu0 = 4.0 * 3.14159265358979323846e-7;
    const double spins[4][3] = {
        {1.0, 0.0, 0.0}, {0.0, 0.0, 1.0}, {-1.0, 0.0, 0.0}, {0.0, 0.0, -1.0},
    };
    const auto magnetization = [&](uint32_t side) {
        std::vector<double> values;
        for (uint32_t y = 0; y < side; ++y) {
            for (uint32_t x = 0; x < side; ++x) {
                const auto &spin = spins[(x + y) % 4u];
                values.insert(values.end(), spin, spin + 3);
            }
        }
        return values;
    };
    const auto full = magnetization(4);
    const auto centered = magnetization(2);
    fullmag_fdm_layer_desc_v2 layers[2] = {
        make_layer(0, full.data()), make_layer(1, centered.data()),
    };
    for (auto &layer : layers) {
        layer.convolution_grid = {4, 4, 1, pitch, pitch, pitch};
        layer.z_offset_cells = 0;
    }
    layers[0].native_grid = layers[0].convolution_grid;
    layers[0].initial_magnetization_len = full.size();
    layers[1].native_grid = {2, 2, 1, pitch, pitch, pitch};
    layers[1].initial_magnetization_len = centered.size();
    layers[1].transfer_kind = FULLMAG_FDM_TRANSFER_CENTERED_ALIGNED;

    // Isolate local seam fields and energies from the tensor input.
    const fullmag_fdm_complex64 zero_spectra[128]{};
    fullmag_fdm_tensor_kernel_desc_v2 kernels[4]{};
    for (uint32_t dst = 0; dst < 2; ++dst) {
        for (uint32_t src = 0; src < 2; ++src) {
            auto &kernel = kernels[2 * dst + src];
            kernel = make_kernel(dst, src, zero_spectra);
            kernel.fft_grid = {4, 4, 2, pitch, pitch, pitch};
            kernel.kernel_len = 32;
        }
    }
    auto plan = make_plan(layers, 2);
    plan.enable_demag = 1;
    plan.kernels = kernels;
    plan.kernel_count = 4;
    auto *handle = fullmag_fdm_backend_create_v2(&plan);
    check(handle != nullptr, "periodic XY fixture creation failed");
    check_error_contains(handle, "prepared all FFT workspaces");
    check(fullmag_fdm_backend_set_multilayer_xy_periodic_v1(handle) == FULLMAG_FDM_OK,
          "periodic XY FFT shape should enable local seams");

    const fullmag_fdm_rotated_interfacial_dmi_desc_v1 rotated_dmi = {
        FULLMAG_FDM_ROTATED_INTERFACIAL_DMI_ABI_V1,
        sizeof(fullmag_fdm_rotated_interfacial_dmi_desc_v1),
        1,
        0,
        dmi,
    };
    check(fullmag_fdm_backend_set_rotated_interfacial_dmi_v1(handle, &rotated_dmi)
              == FULLMAG_FDM_OK,
          "periodic XY rotated DMI configuration failed");

    constexpr uint64_t scalars_per_layer = 20;
    double scalars[2 * scalars_per_layer]{};
    check(fullmag_fdm_backend_multilayer_bb(handle, 0, 0.0, scalars, 2 * scalars_per_layer)
              == FULLMAG_FDM_OK,
          "periodic XY BB evaluation failed");
    const auto layer_field = [&](uint32_t index, fullmag_fdm_observable observable) {
        std::vector<double> values(layers[index].initial_magnetization_len);
        check(fullmag_fdm_backend_copy_layer_field_f64(
                  handle, index, observable, values.data(), values.size()) == FULLMAG_FDM_OK,
              "periodic XY BB field copy failed");
        return values;
    };

    const auto &material = layers[0].material;
    const double aex = material.exchange_stiffness;
    const double exchange_scale = 2.0 * aex /
        (mu0 * material.saturation_magnetisation * pitch * pitch);
    const double dmi_scale = dmi / (mu0 * material.saturation_magnetisation * pitch);
    const auto full_ex = layer_field(0, FULLMAG_FDM_OBSERVABLE_H_EX);
    const auto centered_ex = layer_field(1, FULLMAG_FDM_OBSERVABLE_H_EX);
    const auto full_dmi = layer_field(0, FULLMAG_FDM_OBSERVABLE_H_ROTATED_DMI);
    const auto centered_dmi = layer_field(1, FULLMAG_FDM_OBSERVABLE_H_ROTATED_DMI);

    constexpr double tolerance = 1.0e-11;
    check_close(full_ex[0] / exchange_scale, -4.0, tolerance,
                "full layer corner has four lateral exchange neighbors");
    check_close(full_ex[2] / exchange_scale, 0.0, tolerance,
                "opposite wrapped exchange neighbors cancel at the full layer corner");
    check_close(centered_ex[0] / exchange_scale, -2.0, tolerance,
                "centered layer corner has only two lateral exchange neighbors");
    check_close(centered_ex[2] / exchange_scale, 2.0, tolerance,
                "centered layer exchange stays open along both axes");
    check_close(full_dmi[0] / dmi_scale, 2.0, tolerance,
                "full layer rotated DMI wraps X");
    check_close(full_dmi[4] / dmi_scale, -2.0, tolerance,
                "full layer rotated DMI wraps Y");
    check_close(centered_dmi[0] / dmi_scale, 1.0, tolerance,
                "centered layer rotated DMI keeps its open X surface");
    check_close(centered_dmi[4] / dmi_scale, -1.0, tolerance,
                "centered layer rotated DMI keeps its open Y surface");

    // Each exchange bond contributes 2 A h. Each forward X rotated DMI
    // bond contributes -D h^2, while Y bonds have zero energy (my = 0).
    check_close(scalars[0] / (aex * pitch), 64.0, tolerance,
                "full layer BB exchange energy includes both seams");
    check_close(scalars[scalars_per_layer] / (aex * pitch), 8.0, tolerance,
                "centered layer BB exchange energy stays open");
    check_close(scalars[5] / (dmi * pitch * pitch), -16.0, tolerance,
                "full layer BB rotated DMI energy includes the seam");
    check_close(scalars[scalars_per_layer + 5] / (dmi * pitch * pitch), -2.0, tolerance,
                "centered layer BB rotated DMI energy stays open");
    check(scalars[19] == 0.0 && scalars[scalars_per_layer + 19] == 0.0,
          "periodic XY BB evaluation must be finite on both layers");
    check(fullmag_fdm_backend_set_multilayer_xy_periodic_v1(handle) == FULLMAG_FDM_ERR_INVALID,
          "periodic XY setup must reject configuration after BB evaluation");
    fullmag_fdm_step_stats stats{};
    check(fullmag_fdm_backend_step(handle, 1.0e-13, &stats) == FULLMAG_FDM_ERR_INVALID,
          "periodic XY setup must reject a legacy multilayer timestep");
    fullmag_fdm_backend_destroy(handle);

    for (auto &kernel : kernels) {
        kernel.fft_grid = {8, 8, 2, pitch, pitch, pitch};
        kernel.kernel_len = 128;
    }
    handle = fullmag_fdm_backend_create_v2(&plan);
    check(handle != nullptr, "open multilayer fixture creation failed");
    check_error_contains(handle, "prepared all FFT workspaces");
    check(fullmag_fdm_backend_set_multilayer_xy_periodic_v1(handle) == FULLMAG_FDM_ERR_INVALID,
          "periodic XY setup must reject open XY FFT padding");
    fullmag_fdm_backend_destroy(handle);
}

void rotated_dmi_setter_requires_positive_boundary_aex() {
    if (fullmag_fdm_is_available() == 0) {
        std::printf("rotated-DMI boundary Aex setter check skipped: CUDA backend unavailable\n");
        return;
    }

    const double magnetization[3] = {1.0, 0.0, 0.0};
    const uint8_t active_mask[1] = {1};
    fullmag_fdm_layer_desc_v2 layer = make_layer(0, magnetization);
    layer.material.exchange_stiffness = 0.0;
    layer.active_mask = active_mask;
    layer.active_mask_len = 1;
    fullmag_fdm_multilayer_plan_desc_v2 plan = make_plan(&layer, 1);

    fullmag_fdm_backend *handle = fullmag_fdm_backend_create_v2(&plan);
    check(handle != nullptr,
          "zero boundary Aex setter check should return an error-capable handle");
    check_error_contains(handle, "uploaded 1 layers");

    const fullmag_fdm_rotated_interfacial_dmi_desc_v1 nonzero = {
        FULLMAG_FDM_ROTATED_INTERFACIAL_DMI_ABI_V1,
        sizeof(fullmag_fdm_rotated_interfacial_dmi_desc_v1),
        1,
        0,
        2.0e-3,
    };
    check(fullmag_fdm_backend_set_rotated_interfacial_dmi_v1(
              handle, &nonzero) == FULLMAG_FDM_ERR_INVALID,
          "rotated-DMI setter must reject zero Aex on an active open boundary");
    check_error_contains(handle, "strictly positive finite Aex");

    const fullmag_fdm_rotated_interfacial_dmi_desc_v1 zero = {
        FULLMAG_FDM_ROTATED_INTERFACIAL_DMI_ABI_V1,
        sizeof(fullmag_fdm_rotated_interfacial_dmi_desc_v1),
        1,
        0,
        0.0,
    };
    check(fullmag_fdm_backend_set_rotated_interfacial_dmi_v1(
              handle, &zero) == FULLMAG_FDM_OK,
          "D=0 rotated-DMI setter must remain a no-op for zero boundary Aex");
    fullmag_fdm_backend_destroy(handle);
}

void rotated_dmi_layer_setter_scopes_and_clears_channels() {
    if (fullmag_fdm_is_available() == 0) {
        std::printf("per-layer rotated-DMI setter check skipped: CUDA backend unavailable\n");
        return;
    }

    const double magnetization[27] = {
        1.0, 0.0, 0.0,  0.0, 1.0, 0.0,  0.0, 0.0, 1.0,
        0.0, 0.0, 1.0,  1.0, 0.0, 0.0,  0.0, 1.0, 0.0,
        0.0, 1.0, 0.0,  0.0, 0.0, 1.0,  1.0, 0.0, 0.0,
    };
    fullmag_fdm_layer_desc_v2 layers[2] = {
        make_layer(0, magnetization), make_layer(1, magnetization),
    };
    for (auto &layer : layers) {
        layer.native_grid.nx = 3;
        layer.native_grid.ny = 3;
        layer.convolution_grid.nx = 3;
        layer.convolution_grid.ny = 3;
        layer.initial_magnetization_len = 27;
    }
    auto plan = make_plan(layers, 2);
    auto *handle = fullmag_fdm_backend_create_v2(&plan);
    check(handle != nullptr, "per-layer rotated-DMI fixture creation failed");
    check_error_contains(handle, "uploaded 2 layers");

    const auto descriptor_for = [](const fullmag_fdm_rotated_interfacial_dmi_layer_v1 *entries,
                                   uint32_t count) {
        fullmag_fdm_rotated_interfacial_dmi_layers_desc_v1 descriptor{};
        descriptor.abi_version =
            FULLMAG_FDM_ROTATED_INTERFACIAL_DMI_LAYERS_ABI_V1;
        descriptor.struct_size = sizeof(descriptor);
        descriptor.layers = entries;
        descriptor.entry_count = count;
        return descriptor;
    };
    const auto rotated_field = [&](uint32_t layer_index) {
        std::vector<double> values(27);
        check(fullmag_fdm_backend_copy_layer_field_f64(
                  handle, layer_index, FULLMAG_FDM_OBSERVABLE_H_ROTATED_DMI,
                  values.data(), values.size()) == FULLMAG_FDM_OK,
              "per-layer rotated-DMI field copy failed");
        return values;
    };

    const fullmag_fdm_rotated_interfacial_dmi_layer_v1 all_zero_entries[2] = {
        {0, 0, 0, 0.0}, {1, 0, 0, 0.0},
    };
    auto all_zero = descriptor_for(all_zero_entries, 2);
    check(fullmag_fdm_backend_set_rotated_interfacial_dmi_layers_v1(
              handle, &all_zero) == FULLMAG_FDM_OK,
          "explicit all-zero per-layer descriptor should be accepted");
    for (uint32_t layer_index = 0; layer_index < 2; ++layer_index) {
        const auto values = rotated_field(layer_index);
        check(std::all_of(values.begin(), values.end(), [](double value) {
                  return value == 0.0;
              }),
              "all-zero per-layer descriptor must expose zero fields");
    }

    const fullmag_fdm_rotated_interfacial_dmi_layer_v1 scoped_entries[2] = {
        {0, 1, 0, 4.0e-3}, {1, 0, 0, 0.0},
    };
    auto scoped = descriptor_for(scoped_entries, 2);
    check(fullmag_fdm_backend_set_rotated_interfacial_dmi_layers_v1(
              handle, &scoped) == FULLMAG_FDM_OK,
          "layer-scoped rotated-DMI descriptor should be accepted");
    const auto active_field = rotated_field(0);
    const auto zero_field = rotated_field(1);
    check(std::any_of(active_field.begin(), active_field.end(), [](double value) {
              return std::fabs(value) > 0.0;
          }),
          "selected layer must receive the rotated-DMI field");
    check(std::all_of(zero_field.begin(), zero_field.end(), [](double value) {
              return value == 0.0;
          }),
          "explicitly disabled layer must retain a zero rotated-DMI field");

    const fullmag_fdm_rotated_interfacial_dmi_layer_v1 changed_entries[2] = {
        {0, 1, 0, -3.0e-3}, {1, 0, 0, 0.0},
    };
    auto changed = descriptor_for(changed_entries, 2);
    check(fullmag_fdm_test_inject_rotated_dmi_refresh_failure_once(handle) ==
              FULLMAG_FDM_OK,
          "per-layer refresh fault injection failed");
    check(fullmag_fdm_backend_set_rotated_interfacial_dmi_layers_v1(
              handle, &changed) == FULLMAG_FDM_ERR_CUDA,
          "injected per-layer refresh failure must be returned");
    check_error_contains(handle, "injected rotated DMI observable refresh failure");
    check(rotated_field(0) == active_field,
          "failed per-layer refresh must restore the previous layer coefficient");
    check(rotated_field(1) == zero_field,
          "failed per-layer refresh must restore the disabled layer");

    const fullmag_fdm_rotated_interfacial_dmi_layer_v1 unknown_entry = {
        2, 1, 0, 2.0e-3,
    };
    auto unknown = descriptor_for(&unknown_entry, 1);
    check(fullmag_fdm_backend_set_rotated_interfacial_dmi_layers_v1(
              handle, &unknown) == FULLMAG_FDM_ERR_INVALID,
          "unknown per-layer index must be rejected");
    const auto after_unknown = rotated_field(0);
    check(after_unknown == active_field,
          "unknown layer rejection must not mutate existing fields");

    const fullmag_fdm_rotated_interfacial_dmi_layer_v1 duplicate_entries[2] = {
        {0, 1, 0, 2.0e-3}, {0, 1, 0, 3.0e-3},
    };
    auto duplicate = descriptor_for(duplicate_entries, 2);
    check(fullmag_fdm_backend_set_rotated_interfacial_dmi_layers_v1(
              handle, &duplicate) == FULLMAG_FDM_ERR_INVALID,
          "duplicate per-layer index must be rejected");
    check(rotated_field(0) == active_field,
          "duplicate layer rejection must not mutate existing fields");

    const fullmag_fdm_rotated_interfacial_dmi_layer_v1 malformed_entry = {
        0, 0, 0, 1.0e-3,
    };
    auto malformed = descriptor_for(&malformed_entry, 1);
    check(fullmag_fdm_backend_set_rotated_interfacial_dmi_layers_v1(
              handle, &malformed) == FULLMAG_FDM_ERR_INVALID,
          "disabled per-layer entries must reject nonzero coefficients");
    check(rotated_field(0) == active_field,
          "malformed layer rejection must not mutate existing fields");

    const fullmag_fdm_rotated_interfacial_dmi_layer_v1 disabled_entries[2] = {
        {0, 0, 0, 0.0}, {1, 0, 0, 0.0},
    };
    auto disabled = descriptor_for(disabled_entries, 2);
    check(fullmag_fdm_backend_set_rotated_interfacial_dmi_layers_v1(
              handle, &disabled) == FULLMAG_FDM_OK,
          "disabling every rotated-DMI layer should succeed");
    for (uint32_t layer_index = 0; layer_index < 2; ++layer_index) {
        const auto values = rotated_field(layer_index);
        check(std::all_of(values.begin(), values.end(), [](double value) {
                  return value == 0.0;
              }),
              "disabling every layer must clear rotated-DMI outputs");
    }

    fullmag_fdm_backend_destroy(handle);
}

void rotated_dmi_setter_rolls_back_failed_refresh() {
    if (fullmag_fdm_is_available() == 0) {
        std::printf("rotated-DMI setter rollback check skipped: CUDA backend unavailable\n");
        return;
    }
    const double magnetization[9] = {1.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 1.0};
    const fullmag_fdm_observable fields[] = {
        FULLMAG_FDM_OBSERVABLE_M, FULLMAG_FDM_OBSERVABLE_H_EX,
        FULLMAG_FDM_OBSERVABLE_H_DMI, FULLMAG_FDM_OBSERVABLE_H_ROTATED_DMI,
        FULLMAG_FDM_OBSERVABLE_H_EFF,
    };
    for (const auto precision : {FULLMAG_FDM_PRECISION_DOUBLE, FULLMAG_FDM_PRECISION_SINGLE}) {
        // Exercise enable, change, and disable; a failed enable must also clear
        // the candidate DMI buffers when the previous state had no DMI.
        for (int mutation = 0; mutation < 3; ++mutation) {
            fullmag_fdm_layer_desc_v2 layers[2] = {
                make_layer(0, magnetization), make_layer(1, magnetization),
            };
            for (auto &layer : layers) {
                layer.native_grid.nx = 3;
                layer.convolution_grid.nx = 3;
                layer.initial_magnetization_len = 9;
            }
            auto plan = make_plan(layers, 2);
            plan.precision = precision;
            plan.stats_mode = FULLMAG_FDM_STATS_FULL;
            auto *handle = fullmag_fdm_backend_create_v2(&plan);
            check(handle != nullptr, "setter rollback fixture creation failed");
            check_error_contains(handle, "uploaded 2 layers");
            fullmag_fdm_rotated_interfacial_dmi_desc_v1 descriptor = {
                FULLMAG_FDM_ROTATED_INTERFACIAL_DMI_ABI_V1,
                sizeof(fullmag_fdm_rotated_interfacial_dmi_desc_v1),
                1, 0, 1.0e-3,
            };
            if (mutation != 0) {
                check(fullmag_fdm_backend_set_rotated_interfacial_dmi_v1(
                          handle, &descriptor) == FULLMAG_FDM_OK,
                      "initial rotated DMI setup failed");
            }
            const auto read_fields = [&]() {
                std::vector<double> values;
                for (uint32_t layer = 0; layer < 2; ++layer) {
                    for (const auto field : fields) {
                        double value[9]{};
                        check(fullmag_fdm_backend_copy_layer_field_f64(
                                  handle, layer, field, value, 9) == FULLMAG_FDM_OK,
                              "setter rollback field copy failed");
                        for (double component : value) {
                            check(std::isfinite(component), "setter returned a non-finite field");
                            values.push_back(component);
                        }
                    }
                }
                return values;
            };
            const auto before_fields = read_fields();
            fullmag_fdm_step_stats before_stats{};
            check(fullmag_fdm_backend_snapshot_stats(handle, &before_stats) == FULLMAG_FDM_OK,
                  "setter rollback initial stats failed");

            descriptor.has_rotated_interfacial_dmi = mutation == 2 ? 0 : 1;
            descriptor.dmi_D_rotated_interfacial = mutation == 2 ? 0.0 : -3.0e-3;
            check(fullmag_fdm_test_inject_rotated_dmi_refresh_failure_once(handle) == FULLMAG_FDM_OK,
                  "setter refresh fault injection failed");
            check(fullmag_fdm_backend_set_rotated_interfacial_dmi_v1(
                      handle, &descriptor) == FULLMAG_FDM_ERR_CUDA,
                  "injected setter refresh failure must be returned");
            check_error_contains(handle, "injected rotated DMI observable refresh failure");
            const auto after_fields = read_fields();
            const double tolerance = precision == FULLMAG_FDM_PRECISION_DOUBLE ? 1e-12 : 2e-6;
            for (std::size_t index = 0; index < before_fields.size(); ++index) {
                check_close(after_fields[index], before_fields[index],
                            tolerance * std::max(1.0, std::fabs(before_fields[index])),
                            "failed DMI setter changed an observable field");
            }
            fullmag_fdm_step_stats after_stats{};
            check(fullmag_fdm_backend_snapshot_stats(handle, &after_stats) == FULLMAG_FDM_OK,
                  "setter rollback restored stats failed");
            check(after_stats.step == before_stats.step &&
                      after_stats.time_seconds == before_stats.time_seconds,
                  "failed DMI setter advanced the simulation");
            check(std::isfinite(after_stats.dmi_energy_joules) &&
                      std::isfinite(after_stats.total_energy_joules),
                  "failed DMI setter left non-finite energies");
            check_close(after_stats.dmi_energy_joules, before_stats.dmi_energy_joules,
                        tolerance * std::max(1e-30, std::fabs(before_stats.dmi_energy_joules)),
                        "failed DMI setter changed DMI energy");
            check_close(after_stats.total_energy_joules, before_stats.total_energy_joules,
                        tolerance * std::max(1e-30, std::fabs(before_stats.total_energy_joules)),
                        "failed DMI setter changed total energy");

            check(fullmag_fdm_backend_set_rotated_interfacial_dmi_v1(
                      handle, &descriptor) == FULLMAG_FDM_OK,
                  "setter must recover after its one-shot failure");
            const auto committed_fields = read_fields();
            bool changed = false;
            for (std::size_t index = 0; index < before_fields.size(); ++index) {
                changed = changed || std::fabs(committed_fields[index] - before_fields[index]) > 1.0;
            }
            check(changed, "rollback fixture did not exercise a nontrivial field mutation");
            if (mutation == 2) {
                const auto receipt = execution_receipt(handle);
                check((receipt.required_operator_mask & FULLMAG_FDM_OPERATOR_DMI) == 0,
                      "disabling rotated DMI must remove the stale DMI receipt requirement");
                check((receipt.executed_unknown_operator_mask & FULLMAG_FDM_OPERATOR_DMI) == 0,
                      "disabling rotated DMI must not leave an unknown executed operator");
                for (uint32_t layer = 0; layer < 2; ++layer) {
                    double rotated[9]{};
                    check(fullmag_fdm_backend_copy_layer_field_f64(
                              handle, layer, FULLMAG_FDM_OBSERVABLE_H_ROTATED_DMI,
                              rotated, 9) == FULLMAG_FDM_OK,
                          "disabled rotated field copy failed");
                    for (double value : rotated) {
                        check(value == 0.0, "disabling DMI left a stale rotated field");
                    }
                    // Repeated total-DMI observations enter the dormant-field
                    // fast path after the first successful zero refresh.
                    for (int repeat = 0; repeat < 2; ++repeat) {
                        double total_dmi[9]{};
                        check(fullmag_fdm_backend_copy_layer_field_f64(
                                  handle, layer, FULLMAG_FDM_OBSERVABLE_H_DMI,
                                  total_dmi, 9) == FULLMAG_FDM_OK,
                              "disabled total DMI repeated copy failed");
                        for (double value : total_dmi) {
                            check(value == 0.0, "dormant DMI reuse exposed a stale field");
                        }
                    }
                }
            }
            fullmag_fdm_backend_destroy(handle);
        }
    }
    std::printf("rotated-DMI setter rollback: enable/change/disable FP64/FP32 PASS\n");
}

void check_failed_before_workspace_setup(fullmag_fdm_backend *handle) {
    fullmag_fdm_gpu_workspace_telemetry_v1 telemetry{};
    telemetry.abi_version = FULLMAG_FDM_GPU_WORKSPACE_TELEMETRY_ABI_V1;
    telemetry.struct_size = sizeof(telemetry);
    check(
        fullmag_fdm_backend_get_gpu_workspace_telemetry_v1(handle, &telemetry) ==
            FULLMAG_FDM_OK,
        "overflowed descriptor should expose fail-before-setup telemetry");
    check(telemetry.setup_complete == 0,
          "overflowed descriptor must fail before workspace setup completes");
    check(telemetry.total_device_allocation_count == 0 &&
              telemetry.total_fft_plan_creation_count == 0 &&
              telemetry.observed_step_count == 0,
          "overflowed descriptor must fail before allocations, plans, or steps");
}

void overflowed_single_grid_is_rejected_before_workspace_setup() {
    if (fullmag_fdm_is_available() == 0) {
        std::printf("overflowed single grid check skipped: CUDA backend unavailable\n");
        return;
    }

    const double dummy_m[3] = {1.0, 0.0, 0.0};
    fullmag_fdm_plan_desc plan = make_single_grid_plan(dummy_m);
    plan.grid.nx = 1U << 31;
    plan.grid.ny = 1U << 31;
    plan.grid.nz = 4;
    plan.initial_magnetization_len = 0;

    fullmag_fdm_backend *handle = fullmag_fdm_backend_create(&plan);
    check(handle != nullptr, "overflowed single grid should return an error handle");
    check_error_contains(handle, "grid cell count overflows uint64_t");
    check_failed_before_workspace_setup(handle);
    fullmag_fdm_backend_destroy(handle);
}

void overflowed_fft_spectrum_is_rejected_before_workspace_setup() {
    if (fullmag_fdm_is_available() == 0) {
        std::printf("overflowed FFT spectrum check skipped: CUDA backend unavailable\n");
        return;
    }

    const double dummy_m[3] = {1.0, 0.0, 0.0};
    const double dummy_spectrum[2] = {0.0, 0.0};
    fullmag_fdm_plan_desc plan = make_single_grid_plan(dummy_m);
    plan.enable_demag = 1;
    plan.demag_fft_nx = 1U << 31;
    plan.demag_fft_ny = 1U << 31;
    plan.demag_fft_nz = 4;
    plan.demag_kernel_spectrum_len = 1;
    plan.demag_kernel_xx_spectrum = dummy_spectrum;
    plan.demag_kernel_yy_spectrum = dummy_spectrum;
    plan.demag_kernel_zz_spectrum = dummy_spectrum;
    plan.demag_kernel_xy_spectrum = dummy_spectrum;
    plan.demag_kernel_xz_spectrum = dummy_spectrum;
    plan.demag_kernel_yz_spectrum = dummy_spectrum;

    fullmag_fdm_backend *handle = fullmag_fdm_backend_create(&plan);
    check(handle != nullptr, "overflowed FFT spectrum should return an error handle");
    check_error_contains(handle, "demag FFT spectrum length overflows uint64_t");
    check_failed_before_workspace_setup(handle);
    fullmag_fdm_backend_destroy(handle);
}

void overflowed_grid_is_rejected_before_workspace_setup() {
    if (fullmag_fdm_is_available() == 0) {
        std::printf("overflowed grid check skipped: CUDA backend unavailable\n");
        return;
    }

    const double dummy_m[3] = {1.0, 0.0, 0.0};
    fullmag_fdm_layer_desc_v2 layer = make_layer(0, dummy_m);
    layer.native_grid.nx = 1U << 31;
    layer.native_grid.ny = 1U << 31;
    layer.native_grid.nz = 4;
    layer.initial_magnetization_len = 0;
    fullmag_fdm_multilayer_plan_desc_v2 plan = make_plan(&layer, 1);

    fullmag_fdm_backend *handle = fullmag_fdm_backend_create_v2(&plan);
    check(handle != nullptr, "overflowed grid should return an error handle");
    check_error_contains(handle, "layer native_grid cell count overflows uint64_t");

    check_failed_before_workspace_setup(handle);
    fullmag_fdm_backend_destroy(handle);
}

uint32_t oversized_fp64_cell_count() {
    size_t free_bytes = 0;
    size_t total_bytes = 0;
    check(cudaMemGetInfo(&free_bytes, &total_bytes) == cudaSuccess,
          "cudaMemGetInfo failed before device-memory preflight check");
    check(total_bytes > 0 && free_bytes <= total_bytes,
          "cudaMemGetInfo returned an invalid device-memory range");
    const uint64_t oversized_cells =
        static_cast<uint64_t>(free_bytes / sizeof(double)) + 1;
    check(oversized_cells > 0 && oversized_cells <= UINT32_MAX,
          "test device capacity cannot be represented by a one-dimensional FDM grid");
    return static_cast<uint32_t>(oversized_cells);
}

uint32_t aggregate_oversized_fp64_cell_count() {
    size_t free_bytes = 0;
    size_t total_bytes = 0;
    check(cudaMemGetInfo(&free_bytes, &total_bytes) == cudaSuccess,
          "cudaMemGetInfo failed before aggregate workspace preflight check");
    check(total_bytes > 0 && free_bytes <= total_bytes,
          "cudaMemGetInfo returned an invalid device-memory range");
    constexpr uint64_t minimum_safety_reserve =
        uint64_t{256} * 1024 * 1024;
    const uint64_t proportional_reserve =
        static_cast<uint64_t>(total_bytes) / 20;
    const uint64_t safety_reserve =
        std::max(minimum_safety_reserve, proportional_reserve);
    const uint64_t usable_bytes =
        static_cast<uint64_t>(free_bytes) > safety_reserve
            ? static_cast<uint64_t>(free_bytes) - safety_reserve
            : 0;
    check(usable_bytes > 64 * sizeof(double),
          "test device has no usable memory for aggregate workspace preflight");

    // One component consumes only one eighth of the usable device budget, so
    // the existing per-allocation preflight accepts it.  The minimal Heun
    // workspace owns at least 57 component-equivalents and cannot fit.
    const uint64_t oversized_cells =
        usable_bytes / (8 * sizeof(double));
    check(oversized_cells > 0 && oversized_cells <= UINT32_MAX,
          "aggregate test grid cannot be represented by a one-dimensional FDM grid");
    return static_cast<uint32_t>(oversized_cells);
}

class DeviceMemoryReserve {
public:
    ~DeviceMemoryReserve() {
        for (void *allocation : allocations_) {
            cudaFree(allocation);
        }
    }

    uint64_t reserve_until_usable_bytes(uint64_t target_usable_bytes) {
        auto query_usable = []() -> uint64_t {
            size_t free_bytes = 0;
            size_t total_bytes = 0;
            check(cudaMemGetInfo(&free_bytes, &total_bytes) == cudaSuccess,
                  "cudaMemGetInfo failed while reserving optional-preflight budget");
            const uint64_t safety_reserve = std::max(
                uint64_t{256} * 1024 * 1024,
                static_cast<uint64_t>(total_bytes) / 20);
            return static_cast<uint64_t>(free_bytes) > safety_reserve
                ? static_cast<uint64_t>(free_bytes) - safety_reserve
                : 0;
        };

        uint64_t chunk_bytes = uint64_t{512} * 1024 * 1024;
        constexpr uint64_t min_chunk_bytes = uint64_t{16} * 1024 * 1024;
        const uint64_t floor_bytes =
            target_usable_bytes > uint64_t{48} * 1024 * 1024
                ? target_usable_bytes - uint64_t{48} * 1024 * 1024
                : 0;
        int backoffs = 0;
        for (;;) {
            uint64_t usable_bytes = query_usable();
            if (usable_bytes < floor_bytes) {
                while (usable_bytes < floor_bytes && !allocations_.empty()) {
                    cudaFree(allocations_.back());
                    allocations_.pop_back();
                    (void)cudaDeviceSynchronize();
                    usable_bytes = query_usable();
                }
                ++backoffs;
                if (usable_bytes <= target_usable_bytes ||
                    chunk_bytes <= min_chunk_bytes ||
                    backoffs >= 4) {
                    return usable_bytes;
                }
                chunk_bytes = std::max(min_chunk_bytes, chunk_bytes / 2);
                continue;
            }
            if (usable_bytes <= target_usable_bytes) {
                (void)cudaDeviceSynchronize();
                usable_bytes = query_usable();
                if (usable_bytes >= floor_bytes) {
                    return usable_bytes;
                }
                continue;
            }
            const uint64_t remaining = usable_bytes - target_usable_bytes;
            const uint64_t step_cap =
                remaining <= uint64_t{512} * 1024 * 1024
                    ? std::min(chunk_bytes, uint64_t{32} * 1024 * 1024)
                    : (remaining <= uint64_t{2048} * 1024 * 1024
                           ? std::min(chunk_bytes, uint64_t{256} * 1024 * 1024)
                           : chunk_bytes);
            const uint64_t request = std::min(step_cap, remaining);
            void *allocation = nullptr;
            const cudaError_t alloc_err =
                cudaMalloc(&allocation, static_cast<size_t>(request));
            if (alloc_err != cudaSuccess) {
                (void)cudaGetLastError();
                if (chunk_bytes > min_chunk_bytes && backoffs < 4) {
                    ++backoffs;
                    chunk_bytes = std::max(min_chunk_bytes, chunk_bytes / 2);
                    continue;
                }
                return query_usable();
            }
            allocations_.push_back(allocation);
        }
    }

private:
    std::vector<void *> allocations_;
};

void optional_demag_workspace_is_rejected_before_any_allocation() {
    if (fullmag_fdm_is_available() == 0) {
        std::printf("optional demag preflight check skipped: CUDA backend unavailable\n");
        return;
    }

    DeviceMemoryReserve reserve;
    const uint64_t usable_bytes = reserve.reserve_until_usable_bytes(
        uint64_t{512} * 1024 * 1024);
    check(usable_bytes > uint64_t{128} * 1024 * 1024,
          "test device has too little usable memory for optional-preflight RED");

    // The current mandatory Heun lower bound uses 456 bytes/cell in FP64.
    // Choosing one cell per 550 usable bytes leaves that lower bound below the
    // budget, while the mandatory demag FFT buffers and six spectra raise the
    // setup above it.  A complete aggregate preflight must reject before any
    // backend allocation or cuFFT plan is created.
    const uint64_t cell_count = usable_bytes / 550;
    check(cell_count > 0 && cell_count <= UINT32_MAX,
          "optional-preflight grid is not representable by the public ABI");
    std::vector<double> initial_m(static_cast<size_t>(3 * cell_count), 0.0);
    for (uint64_t index = 0; index < cell_count; ++index) {
        initial_m[static_cast<size_t>(3 * index)] = 1.0;
    }
    std::vector<double> spectrum(static_cast<size_t>(2 * cell_count), 0.0);

    fullmag_fdm_plan_desc plan = make_single_grid_plan(initial_m.data());
    plan.grid.nx = static_cast<uint32_t>(cell_count);
    plan.initial_magnetization_len = 3 * cell_count;
    plan.enable_demag = 1;
    plan.demag_fft_nx = static_cast<uint32_t>(cell_count);
    plan.demag_fft_ny = 1;
    plan.demag_fft_nz = 1;
    plan.demag_kernel_spectrum_len = 2 * cell_count;
    plan.demag_kernel_xx_spectrum = spectrum.data();
    plan.demag_kernel_yy_spectrum = spectrum.data();
    plan.demag_kernel_zz_spectrum = spectrum.data();
    plan.demag_kernel_xy_spectrum = spectrum.data();
    plan.demag_kernel_xz_spectrum = spectrum.data();
    plan.demag_kernel_yz_spectrum = spectrum.data();

    fullmag_fdm_backend *handle = fullmag_fdm_backend_create(&plan);
    check(handle != nullptr,
          "optional demag oversized setup should return an error handle");
    check_error_contains(handle, "required_aggregate_workspace_bytes=");
    check_failed_before_workspace_setup(handle);
    fullmag_fdm_backend_destroy(handle);
}

void single_grid_admits_the_actual_cufft_workspace() {
    if (fullmag_fdm_is_available() == 0) {
        std::printf("single-grid cuFFT admission check skipped: CUDA backend unavailable\n");
        return;
    }

    constexpr uint32_t nx = 640, ny = 384;
    constexpr uint64_t cells = static_cast<uint64_t>(nx) * ny;
    constexpr uint64_t fft_cells = 4 * cells;
    std::vector<double> initial_m(3 * cells, 0.0);
    for (uint64_t i = 0; i < cells; ++i) {
        initial_m[3 * i] = 1.0;
    }
    const std::vector<double> spectrum(2 * fft_cells, 0.0);
    fullmag_fdm_plan_desc plan = make_single_grid_plan(initial_m.data());
    plan.grid = {nx, ny, 1, 1.0e-8, 1.0e-8, 2.0e-8};
    plan.initial_magnetization_len = initial_m.size();
    plan.enable_demag = 1;
    plan.demag_fft_nx = 2 * nx;
    plan.demag_fft_ny = 2 * ny;
    plan.demag_fft_nz = 1;
    plan.demag_kernel_spectrum_len = spectrum.size();
    plan.demag_kernel_xx_spectrum = spectrum.data();
    plan.demag_kernel_yy_spectrum = spectrum.data();
    plan.demag_kernel_zz_spectrum = spectrum.data();
    plan.demag_kernel_xy_spectrum = spectrum.data();
    plan.demag_kernel_xz_spectrum = spectrum.data();
    plan.demag_kernel_yz_spectrum = spectrum.data();

    // Warm up cuFFT JIT/context caches for the 1280 x 768 batch-3 plan before
    // constraining free VRAM so WSL2 WDDM does not transiently report 0 free
    // bytes during first-use cuFFT module load inside the 512 MiB envelope.
    {
        fullmag_fdm_backend *warmup = fullmag_fdm_backend_create(&plan);
        check(warmup != nullptr && fullmag_fdm_backend_last_error(warmup) == nullptr,
              "cuFFT warmup fixture failed before VRAM reserve");
        fullmag_fdm_backend_destroy(warmup);
        (void)cudaDeviceSynchronize();
    }

    // A smooth 1280 x 768 batch-three plan fits in this envelope. Charging
    // 24 complex temporary values per padded cell falsely rejects it.
    DeviceMemoryReserve reserve;
    const auto usable = reserve.reserve_until_usable_bytes(uint64_t{512} * 1024 * 1024);
    check(usable > uint64_t{448} * 1024 * 1024,
          "test device has too little usable memory for the exact cuFFT fixture");

    fullmag_fdm_backend *handle = fullmag_fdm_backend_create(&plan);
    check(handle != nullptr, "exact cuFFT fixture returned a null handle");
    const char *error = fullmag_fdm_backend_last_error(handle);
    check(error == nullptr, error == nullptr ? "" : error);
    fullmag_fdm_step_stats stats{};
    check(fullmag_fdm_backend_step(handle, 1.0e-13, &stats) == FULLMAG_FDM_OK,
          "the admitted cuFFT plan failed its first integration step");
    fullmag_fdm_backend_destroy(handle);
}

void aggregate_multilayer_workspace_is_rejected_before_any_allocation() {
    if (fullmag_fdm_is_available() == 0) {
        std::printf("aggregate multilayer preflight check skipped: CUDA backend unavailable\n");
        return;
    }

    for (const fullmag_fdm_precision precision : {
             FULLMAG_FDM_PRECISION_SINGLE,
             FULLMAG_FDM_PRECISION_DOUBLE})
    {
        DeviceMemoryReserve reserve;
        const uint64_t usable_bytes = reserve.reserve_until_usable_bytes(
            uint64_t{512} * 1024 * 1024);
        check(usable_bytes > uint64_t{128} * 1024 * 1024,
              "test device has too little usable memory for multilayer aggregate RED");

        // One layer owns 33 scalar arrays. The denominator is between one and
        // two layers for either precision, so every individual allocation and
        // one complete layer fit while the two-layer aggregate does not.
        const uint64_t scalar_bytes =
            precision == FULLMAG_FDM_PRECISION_DOUBLE ? 8 : 4;
        const uint64_t cell_count = usable_bytes / (50 * scalar_bytes);
        check(cell_count > 0 && cell_count <= UINT32_MAX,
              "aggregate multilayer grid is not representable by the public ABI");
        std::vector<double> initial_m(
            static_cast<size_t>(3 * cell_count), 0.0);
        for (uint64_t index = 0; index < cell_count; ++index) {
            initial_m[static_cast<size_t>(3 * index)] = 1.0;
        }

        fullmag_fdm_layer_desc_v2 layers[2] = {
            make_layer(0, initial_m.data()),
            make_layer(1, initial_m.data()),
        };
        for (auto &layer : layers) {
            layer.native_grid.nx = static_cast<uint32_t>(cell_count);
            layer.convolution_grid.nx = static_cast<uint32_t>(cell_count);
            layer.initial_magnetization_len = 3 * cell_count;
        }
        fullmag_fdm_multilayer_plan_desc_v2 plan = make_plan(layers, 2);
        plan.precision = precision;

        fullmag_fdm_backend *handle = fullmag_fdm_backend_create_v2(&plan);
        check(handle != nullptr,
              "aggregate multilayer oversized setup should return an error handle");
        check_error_contains(
            handle,
            "required_aggregate_multilayer_workspace_bytes=");
        check_failed_before_workspace_setup(handle);
        fullmag_fdm_backend_destroy(handle);
    }
}

void disabled_demag_rejects_kernel_payload_before_any_allocation() {
    if (fullmag_fdm_is_available() == 0) {
        std::printf("disabled-demag kernel check skipped: CUDA backend unavailable\n");
        return;
    }

    const double magnetization[3] = {1.0, 0.0, 0.0};
    const fullmag_fdm_complex64 spectrum[8] = {};
    fullmag_fdm_layer_desc_v2 layer = make_layer(0, magnetization);
    fullmag_fdm_tensor_kernel_desc_v2 kernel =
        make_kernel(0, 0, spectrum);
    fullmag_fdm_multilayer_plan_desc_v2 plan = make_plan(&layer, 1);
    plan.enable_demag = 0;
    plan.kernels = &kernel;
    plan.kernel_count = 1;

    fullmag_fdm_backend *handle = fullmag_fdm_backend_create_v2(&plan);
    check(handle != nullptr,
          "disabled-demag kernel payload should return an error handle");
    check_error_contains(
        handle,
        "kernel_count must be zero when demag is disabled");
    check_failed_before_workspace_setup(handle);
    fullmag_fdm_backend_destroy(handle);
}

void maximum_convolution_cell_count_reports_overflow_before_allocation() {
    if (fullmag_fdm_is_available() == 0) {
        std::printf("maximum convolution grid check skipped: CUDA backend unavailable\n");
        return;
    }

    const double magnetization[3] = {1.0, 0.0, 0.0};
    const fullmag_fdm_complex64 spectrum[8] = {};
    fullmag_fdm_layer_desc_v2 layer = make_layer(0, magnetization);
    layer.transfer_kind = FULLMAG_FDM_TRANSFER_PUSH_PULL;
    // UINT32_MAX * 641 * 6700417 == UINT64_MAX exactly. The push-map
    // offsets require one additional entry and must fail with a stable error.
    layer.convolution_grid = {
        UINT32_MAX, 641, 6700417, 1.0e-9, 1.0e-9, 1.0e-9};
    fullmag_fdm_tensor_kernel_desc_v2 kernel =
        make_kernel(0, 0, spectrum);
    fullmag_fdm_multilayer_plan_desc_v2 plan = make_plan(&layer, 1);
    plan.enable_demag = 1;
    plan.kernels = &kernel;
    plan.kernel_count = 1;

    fullmag_fdm_backend *handle = fullmag_fdm_backend_create_v2(&plan);
    check(handle != nullptr,
          "maximum convolution grid should return an error handle");
    check_error_contains(handle, "aggregate workspace byte count overflows uint64_t");
    check_failed_before_workspace_setup(handle);
    fullmag_fdm_backend_destroy(handle);
}

void excessive_multilayer_allocation_count_is_rejected_before_allocation() {
    if (fullmag_fdm_is_available() == 0) {
        std::printf("multilayer allocation-count check skipped: CUDA backend unavailable\n");
        return;
    }

    constexpr uint32_t layer_count = 2000;
    const double magnetization[3] = {1.0, 0.0, 0.0};
    std::vector<fullmag_fdm_layer_desc_v2> layers(layer_count);
    for (uint32_t index = 0; index < layer_count; ++index) {
        layers[index] = make_layer(index, magnetization);
    }
    fullmag_fdm_multilayer_plan_desc_v2 plan =
        make_plan(layers.data(), layer_count);

    fullmag_fdm_backend *handle = fullmag_fdm_backend_create_v2(&plan);
    check(handle != nullptr,
          "excessive allocation-count plan should return an error handle");
    check_error_contains(handle, "fdm_gpu_workspace_allocation_count_preflight");
    check_failed_before_workspace_setup(handle);
    fullmag_fdm_backend_destroy(handle);
}

void cufft_upper_bound_is_rejected_before_any_allocation() {
    if (fullmag_fdm_is_available() == 0) {
        std::printf("cuFFT upper-bound check skipped: CUDA backend unavailable\n");
        return;
    }

    DeviceMemoryReserve reserve;
    const uint64_t usable_bytes = reserve.reserve_until_usable_bytes(
        uint64_t{512} * 1024 * 1024);
    check(usable_bytes > uint64_t{128} * 1024 * 1024,
          "test device has too little usable memory for cuFFT upper-bound RED");
    const uint64_t fft_cell_count = usable_bytes / 450;
    check(fft_cell_count > 0 && fft_cell_count <= UINT32_MAX,
          "cuFFT upper-bound grid is not representable by the public ABI");

    const double magnetization[3] = {1.0, 0.0, 0.0};
    std::vector<fullmag_fdm_complex64> spectrum(
        static_cast<size_t>(fft_cell_count));
    fullmag_fdm_layer_desc_v2 layer = make_layer(0, magnetization);
    fullmag_fdm_tensor_kernel_desc_v2 kernel =
        make_kernel(0, 0, spectrum.data());
    kernel.fft_grid.nx = static_cast<uint32_t>(fft_cell_count);
    kernel.fft_grid.ny = 1;
    kernel.fft_grid.nz = 1;
    kernel.kernel_len = fft_cell_count;
    fullmag_fdm_multilayer_plan_desc_v2 plan = make_plan(&layer, 1);
    plan.enable_demag = 1;
    plan.kernels = &kernel;
    plan.kernel_count = 1;

    fullmag_fdm_backend *handle = fullmag_fdm_backend_create_v2(&plan);
    check(handle != nullptr,
          "cuFFT upper-bound oversized setup should return an error handle");
    check_error_contains(handle, "fft_work_area_upper_bound_bytes=");
    check_failed_before_workspace_setup(handle);
    fullmag_fdm_backend_destroy(handle);
}

void push_pull_maps_are_rejected_as_part_of_the_aggregate() {
    if (fullmag_fdm_is_available() == 0) {
        std::printf("push/pull aggregate check skipped: CUDA backend unavailable\n");
        return;
    }

    DeviceMemoryReserve reserve;
    const uint64_t usable_bytes = reserve.reserve_until_usable_bytes(
        uint64_t{512} * 1024 * 1024);
    check(usable_bytes > uint64_t{128} * 1024 * 1024,
          "test device has too little usable memory for push/pull aggregate RED");
    // The fixed fields, half-spectrum R2C kernel, pull map, R2C FFT buffers
    // and conservative cuFFT work area fit below 864 bytes/cell (856 B/cell).
    // Exact push entries (+16 B/cell -> 872 B/cell) raise the complete setup
    // above that budget.
    const uint64_t cell_count = usable_bytes / 864;
    check(cell_count > 0 && cell_count <= UINT32_MAX,
          "push/pull aggregate grid is not representable by the public ABI");

    std::vector<double> magnetization(
        static_cast<size_t>(3 * cell_count), 0.0);
    for (uint64_t index = 0; index < cell_count; ++index) {
        magnetization[static_cast<size_t>(3 * index)] = 1.0;
    }
    std::vector<fullmag_fdm_complex64> spectrum(
        static_cast<size_t>(cell_count));
    fullmag_fdm_layer_desc_v2 layer = make_layer(0, magnetization.data());
    layer.native_grid.nx = static_cast<uint32_t>(cell_count);
    layer.convolution_grid.nx = static_cast<uint32_t>(cell_count);
    layer.initial_magnetization_len = 3 * cell_count;
    layer.transfer_kind = FULLMAG_FDM_TRANSFER_PUSH_PULL;
    fullmag_fdm_tensor_kernel_desc_v2 kernel =
        make_kernel(0, 0, spectrum.data());
    kernel.fft_grid.nx = static_cast<uint32_t>(cell_count);
    kernel.fft_grid.ny = 1;
    kernel.fft_grid.nz = 1;
    kernel.kernel_len = cell_count;
    fullmag_fdm_multilayer_plan_desc_v2 plan = make_plan(&layer, 1);
    plan.enable_demag = 1;
    plan.kernels = &kernel;
    plan.kernel_count = 1;

    fullmag_fdm_backend *handle = fullmag_fdm_backend_create_v2(&plan);
    check(handle != nullptr,
          "push/pull aggregate oversized setup should return an error handle");
    check_error_contains(handle, "push_map_bytes=");
    check_error_contains(handle, "pull_map_bytes=");
    const char *error = fullmag_fdm_backend_last_error(handle);
    check(std::strstr(error, "push_map_bytes=0") == nullptr &&
              std::strstr(error, "pull_map_bytes=0") == nullptr,
          "push/pull aggregate error should contain non-zero map bytes");
    check_failed_before_workspace_setup(handle);
    fullmag_fdm_backend_destroy(handle);
}

void d07_batch_workspace_is_rejected_as_part_of_the_aggregate() {
    if (fullmag_fdm_is_available() == 0) {
        std::printf("D-07 batch aggregate check skipped: CUDA backend unavailable\n");
        return;
    }

    DeviceMemoryReserve reserve;
    const uint64_t usable_bytes = reserve.reserve_until_usable_bytes(
        uint64_t{512} * 1024 * 1024);
    check(usable_bytes > uint64_t{128} * 1024 * 1024,
          "test device has too little usable memory for D-07 aggregate RED");
    // With R2C half-spectrum storage, the pre-batch aggregate is 1128 B/cell
    // and the D-07 batch workspace adds 96 B/cell -> 1224 B/cell.
    const uint64_t cell_count = usable_bytes / 1176;
    check(cell_count > 0 && cell_count <= UINT32_MAX,
          "D-07 aggregate grid is not representable by the public ABI");

    std::vector<double> magnetization(
        static_cast<size_t>(3 * cell_count), 0.0);
    for (uint64_t index = 0; index < cell_count; ++index) {
        magnetization[static_cast<size_t>(3 * index)] = 1.0;
    }
    std::vector<fullmag_fdm_complex64> spectrum(
        static_cast<size_t>(cell_count));
    fullmag_fdm_layer_desc_v2 layers[2] = {
        make_layer(0, magnetization.data()),
        make_layer(1, magnetization.data()),
    };
    for (auto &layer : layers) {
        layer.native_grid.nx = static_cast<uint32_t>(cell_count);
        layer.convolution_grid.nx = static_cast<uint32_t>(cell_count);
        layer.initial_magnetization_len = 3 * cell_count;
    }
    fullmag_fdm_tensor_kernel_desc_v2 kernels[4] = {
        make_kernel(0, 0, spectrum.data()),
        make_kernel(0, 1, spectrum.data()),
        make_kernel(1, 0, spectrum.data()),
        make_kernel(1, 1, spectrum.data()),
    };
    for (auto &kernel : kernels) {
        kernel.fft_grid.nx = static_cast<uint32_t>(cell_count);
        kernel.fft_grid.ny = 1;
        kernel.fft_grid.nz = 1;
        kernel.kernel_len = cell_count;
    }
    fullmag_fdm_multilayer_plan_desc_v2 plan = make_plan(layers, 2);
    plan.enable_demag = 1;
    plan.kernels = kernels;
    plan.kernel_count = 4;

    fullmag_fdm_backend *handle = fullmag_fdm_backend_create_v2(&plan);
    check(handle != nullptr,
          "D-07 aggregate oversized setup should return an error handle");
    check_error_contains(handle, "batch_fft_bytes=");
    const char *error = fullmag_fdm_backend_last_error(handle);
    check(std::strstr(error, "batch_fft_bytes=0") == nullptr,
          "D-07 aggregate error should contain non-zero batch bytes");
    check_failed_before_workspace_setup(handle);
    fullmag_fdm_backend_destroy(handle);
}

void synchronous_preview_reuses_setup_owned_workspace() {
    if (fullmag_fdm_is_available() == 0) {
        std::printf("synchronous preview workspace check skipped: CUDA backend unavailable\n");
        return;
    }

    const double magnetization[12] = {
        1.0, 0.0, 0.0,
        0.0, 1.0, 0.0,
        0.0, 0.0, 1.0,
        1.0, 0.0, 0.0,
    };
    fullmag_fdm_plan_desc plan = make_single_grid_plan(magnetization);
    plan.grid = {4, 1, 1, 1.0e-9, 1.0e-9, 1.0e-9};
    plan.precision = FULLMAG_FDM_PRECISION_SINGLE;
    plan.initial_magnetization_len = 12;

    fullmag_fdm_backend *handle = fullmag_fdm_backend_create(&plan);
    check(handle != nullptr, "synchronous preview plan returned null");
    check(fullmag_fdm_backend_last_error(handle) == nullptr,
          "synchronous preview plan failed during setup");

    fullmag_fdm_gpu_workspace_telemetry_v1 before{};
    before.abi_version = FULLMAG_FDM_GPU_WORKSPACE_TELEMETRY_ABI_V1;
    before.struct_size = sizeof(before);
    check(fullmag_fdm_backend_get_gpu_workspace_telemetry_v1(handle, &before) ==
              FULLMAG_FDM_OK,
          "synchronous preview setup telemetry is unavailable");
    check(before.setup_complete == 1 && before.accounting_valid == 1,
          "synchronous preview requires a complete setup workspace");

    double preview[6] = {};
    check(fullmag_fdm_backend_copy_field_preview_f64(
              handle,
              FULLMAG_FDM_OBSERVABLE_M,
              2,
              1,
              1,
              0,
              1,
              preview,
              6) == FULLMAG_FDM_OK,
          "FP32 context should expose a downsampled FP64 preview");
    const double expected_preview[6] = {
        0.5, 0.5, 0.0,
        0.5, 0.0, 0.5,
    };
    for (uint64_t index = 0; index < 6; ++index) {
        check_close(preview[index], expected_preview[index], 0.0,
                    "downsampled preview changed magnetization");
    }

    double oversized_preview[15] = {};
    check(fullmag_fdm_backend_copy_field_preview_f64(
              handle,
              FULLMAG_FDM_OBSERVABLE_M,
              5,
              1,
              1,
              0,
              1,
              oversized_preview,
              15) == FULLMAG_FDM_ERR_CUDA,
          "preview larger than setup-owned capacity should fail closed");
    const char *oversized_preview_error =
        fullmag_fdm_backend_last_error(handle);
    check(oversized_preview_error != nullptr &&
              std::strcmp(
                  oversized_preview_error,
                  "synchronous preview exceeds the setup-owned download workspace") == 0,
          "oversized preview should report its setup-owned capacity boundary");

    fullmag_fdm_gpu_workspace_telemetry_v1 after{};
    after.abi_version = FULLMAG_FDM_GPU_WORKSPACE_TELEMETRY_ABI_V1;
    after.struct_size = sizeof(after);
    check(fullmag_fdm_backend_get_gpu_workspace_telemetry_v1(handle, &after) ==
              FULLMAG_FDM_OK,
          "synchronous preview telemetry is unavailable after download");
    check(after.accounting_valid == 1,
          "synchronous preview invalidated workspace accounting");
    check(after.total_device_allocation_count ==
              before.total_device_allocation_count &&
              after.total_device_allocation_bytes ==
                  before.total_device_allocation_bytes &&
              after.workspace_bytes == before.workspace_bytes,
          "synchronous preview allocated device scratch after setup");

    fullmag_fdm_backend_destroy(handle);
}

void oversized_single_grid_allocation_is_rejected_by_memory_preflight() {
    if (fullmag_fdm_is_available() == 0) {
        std::printf("device-memory preflight check skipped: CUDA backend unavailable\n");
        return;
    }

    const uint32_t oversized_cells = oversized_fp64_cell_count();

    const double dummy_m[3] = {1.0, 0.0, 0.0};
    fullmag_fdm_plan_desc plan = make_single_grid_plan(dummy_m);
    plan.grid.nx = oversized_cells;
    plan.initial_magnetization_len = static_cast<uint64_t>(oversized_cells) * 3;

    fullmag_fdm_backend *handle = fullmag_fdm_backend_create(&plan);
    check(handle != nullptr,
          "oversized setup allocation should return an error handle");
    check_error_contains(handle, "fdm_gpu_workspace_oom_preflight");
    check_error_contains(handle, "required_aggregate_workspace_bytes=");
    check_error_contains(handle, "usable_device_bytes=");
    check_failed_before_workspace_setup(handle);
    fullmag_fdm_backend_destroy(handle);
}

void oversized_multilayer_allocation_is_rejected_by_memory_preflight() {
    if (fullmag_fdm_is_available() == 0) {
        std::printf("multilayer device-memory preflight check skipped: CUDA backend unavailable\n");
        return;
    }

    const uint32_t oversized_cells = oversized_fp64_cell_count();
    const double dummy_m[3] = {1.0, 0.0, 0.0};
    fullmag_fdm_layer_desc_v2 layer = make_layer(0, dummy_m);
    layer.native_grid.nx = oversized_cells;
    layer.convolution_grid.nx = oversized_cells;
    layer.initial_magnetization_len =
        static_cast<uint64_t>(oversized_cells) * 3;
    fullmag_fdm_multilayer_plan_desc_v2 plan = make_plan(&layer, 1);

    fullmag_fdm_backend *handle = fullmag_fdm_backend_create_v2(&plan);
    check(handle != nullptr,
          "oversized multilayer setup allocation should return an error handle");
    check_error_contains(handle, "fdm_gpu_workspace_oom_preflight");
    check_error_contains(
        handle,
        "required_aggregate_multilayer_workspace_bytes=");
    check_error_contains(handle, "usable_device_bytes=");
    check_failed_before_workspace_setup(handle);
    fullmag_fdm_backend_destroy(handle);
}

void aggregate_single_grid_workspace_is_rejected_before_any_allocation() {
    if (fullmag_fdm_is_available() == 0) {
        std::printf("aggregate workspace preflight check skipped: CUDA backend unavailable\n");
        return;
    }

    const uint32_t oversized_cells = aggregate_oversized_fp64_cell_count();
    const double dummy_m[3] = {1.0, 0.0, 0.0};
    fullmag_fdm_plan_desc plan = make_single_grid_plan(dummy_m);
    plan.grid.nx = oversized_cells;
    plan.initial_magnetization_len =
        static_cast<uint64_t>(oversized_cells) * 3;

    fullmag_fdm_backend *handle = fullmag_fdm_backend_create(&plan);
    check(handle != nullptr,
          "aggregate oversized setup should return an error handle");
    check_error_contains(handle, "fdm_gpu_workspace_oom_preflight");
    check_error_contains(handle, "required_aggregate_workspace_bytes=");
    check_failed_before_workspace_setup(handle);
    fullmag_fdm_backend_destroy(handle);
}

void valid_plan_runs_heun_step_with_demag_and_exchange() {
    if (fullmag_fdm_is_available() == 0) {
        std::printf("valid create_v2 upload check skipped: CUDA backend unavailable\n");
        return;
    }

    const double m0[3] = {1.0, 0.0, 0.0};
    const double m1[3] = {0.0, 1.0, 0.0};
    fullmag_fdm_layer_desc_v2 layers[2] = {
        make_layer(0, m0),
        make_layer(1, m1),
    };
    // Force the assisted push/pull realization so distinct FFT grids remain
    // legal and every cached workspace is exercised in one public step.
    layers[0].transfer_kind = FULLMAG_FDM_TRANSFER_PUSH_PULL;
    layers[0].has_uniaxial_anisotropy = 1;
    layers[0].uniaxial_anisotropy_constant = 4.0e4;
    layers[0].anisotropy_axis[0] = 1.0;
    layers[0].anisotropy_axis[1] = 0.0;
    layers[0].anisotropy_axis[2] = 0.0;
    const fullmag_fdm_complex64 kernel_component[8] = {
        {1.0, 0.0}, {0.0, 0.0}, {0.0, 0.0}, {0.0, 0.0},
        {0.0, 0.0}, {0.0, 0.0}, {0.0, 0.0}, {0.0, 0.0},
    };
    fullmag_fdm_complex64 large_kernel_component[27] = {};
    large_kernel_component[0] = {1.0, 0.0};
    fullmag_fdm_tensor_kernel_desc_v2 kernels[4] = {
        make_kernel(0, 0, kernel_component),
        make_kernel(0, 1, kernel_component),
        make_kernel(1, 0, kernel_component),
        make_kernel(1, 1, large_kernel_component),
    };
    kernels[3].fft_grid = {3, 3, 3, 1.0e-9, 1.0e-9, 1.0e-9};
    kernels[3].kernel_len = 27;
    fullmag_fdm_multilayer_plan_desc_v2 plan = make_plan(layers, 2);
    plan.enable_exchange = 1;
    plan.enable_demag = 1;
    plan.has_external_field = 1;
    plan.external_field_am[0] = 1.5e3;
    plan.external_field_am[1] = -2.0e3;
    plan.external_field_am[2] = 7.5e2;
    plan.has_interfacial_dmi = 1;
    plan.dmi_D_interfacial = 2.0e-3;
    plan.kernels = kernels;
    plan.kernel_count = 4;

    fullmag_fdm_backend *handle = fullmag_fdm_backend_create_v2(&plan);
    check(handle != nullptr, "valid create_v2 plan should return a staged v2 handle");
    check_error_contains(handle, "uploaded 2 layers and 4 tensor kernels");
    check_error_contains(handle, "native Heun/RK4/fixed-step RK23 timestep with optional demag and layer-local exchange is available");

    fullmag_fdm_gpu_workspace_telemetry_v1 setup_telemetry{};
    setup_telemetry.abi_version =
        FULLMAG_FDM_GPU_WORKSPACE_TELEMETRY_ABI_V1;
    setup_telemetry.struct_size = sizeof(setup_telemetry);
    check(
        fullmag_fdm_backend_get_gpu_workspace_telemetry_v1(
            handle, &setup_telemetry) == FULLMAG_FDM_OK,
        "GPU workspace telemetry should be available after create_v2");
    check(setup_telemetry.accounting_valid == 1,
          "GPU workspace accounting should be valid after create_v2");
    check(setup_telemetry.setup_complete == 1,
          "GPU workspace setup should be complete before the first stage");
    check(setup_telemetry.prepared_fft_workspace_count >= 2,
          "heterogeneous FFT grids should prepare at least two workspaces");
    check(setup_telemetry.setup_fft_plan_creation_count >= 2,
          "heterogeneous FFT grids should create every plan during setup");
    check(setup_telemetry.total_fft_plan_creation_count ==
              setup_telemetry.setup_fft_plan_creation_count,
          "all FFT plans should be setup-time plans after create_v2");
    check(setup_telemetry.step_device_allocation_count == 0 &&
              setup_telemetry.step_fft_plan_creation_count == 0,
          "no step-time allocation or plan should exist before stepping");
    check(setup_telemetry.workspace_bytes > 0 &&
              setup_telemetry.peak_vram_bytes >= setup_telemetry.workspace_bytes,
          "workspace footprint telemetry should report live and peak bytes");

    double h_ani[3] = {};
    const int h_ani_status = fullmag_fdm_backend_copy_layer_field_f64(
        handle,
        0,
        FULLMAG_FDM_OBSERVABLE_H_ANI,
        h_ani,
        3);
    check(h_ani_status == FULLMAG_FDM_OK, "copy layer H_ANI should succeed for anisotropy-enabled v2 multilayer handles");
    const double mu0 = 4.0 * 3.141592653589793238462643383279502884 * 1.0e-7;
    const double expected_h_ani_x =
        2.0 * layers[0].uniaxial_anisotropy_constant /
        (mu0 * layers[0].material.saturation_magnetisation);
    check_close(h_ani[0], expected_h_ani_x, expected_h_ani_x * 1e-10, "copy layer H_ANI should return the staged uniaxial field");
    check_close(h_ani[1], 0.0, 1e-12, "copy layer H_ANI y should remain zero for x-axis anisotropy");
    check_close(h_ani[2], 0.0, 1e-12, "copy layer H_ANI z should remain zero for x-axis anisotropy");

    double h_eff[3] = {};
    const int h_eff_status = fullmag_fdm_backend_copy_layer_field_f64(
        handle,
        0,
        FULLMAG_FDM_OBSERVABLE_H_EFF,
        h_eff,
        3);
    check(h_eff_status == FULLMAG_FDM_OK, "copy layer H_EFF should succeed for v2 multilayer handles");
    check_close(
        h_eff[0],
        expected_h_ani_x + plan.external_field_am[0],
        expected_h_ani_x * 1e-10,
        "copy layer H_EFF x should include staged H_ANI and H_EXT");
    check_close(
        h_eff[1],
        plan.external_field_am[1],
        1e-12,
        "copy layer H_EFF y should include staged H_EXT");
    check_close(
        h_eff[2],
        plan.external_field_am[2],
        1e-12,
        "copy layer H_EFF z should include staged H_EXT");

    const int refresh_status = fullmag_fdm_backend_refresh_multilayer_demag(handle);
    check(
        refresh_status == FULLMAG_FDM_OK,
        "explicit v2 multilayer demag refresh should succeed for staged handles");

    fullmag_fdm_gpu_workspace_telemetry_v1 refresh_telemetry{};
    refresh_telemetry.abi_version =
        FULLMAG_FDM_GPU_WORKSPACE_TELEMETRY_ABI_V1;
    refresh_telemetry.struct_size = sizeof(refresh_telemetry);
    check(
        fullmag_fdm_backend_get_gpu_workspace_telemetry_v1(
            handle, &refresh_telemetry) == FULLMAG_FDM_OK,
        "GPU workspace telemetry should remain available after demag refresh");
    check(refresh_telemetry.total_device_allocation_count ==
              setup_telemetry.total_device_allocation_count &&
              refresh_telemetry.total_fft_plan_creation_count ==
                  setup_telemetry.total_fft_plan_creation_count,
          "demag refresh must reuse setup-time allocations and FFT plans");

    fullmag_fdm_step_stats stats{};
    const int step_status = fullmag_fdm_backend_step(handle, 1.0e-13, &stats);
    check(step_status == FULLMAG_FDM_OK, "v2 multilayer Heun step with exchange should succeed");
    check(stats.step == 1, "v2 multilayer Heun step should advance step metadata");
    check(stats.time_seconds > 0.0, "v2 multilayer Heun step should advance time metadata");

    fullmag_fdm_gpu_workspace_telemetry_v1 step_telemetry{};
    step_telemetry.abi_version =
        FULLMAG_FDM_GPU_WORKSPACE_TELEMETRY_ABI_V1;
    step_telemetry.struct_size = sizeof(step_telemetry);
    check(
        fullmag_fdm_backend_get_gpu_workspace_telemetry_v1(
            handle, &step_telemetry) == FULLMAG_FDM_OK,
        "GPU workspace telemetry should remain available after a step");
    check(step_telemetry.accounting_valid == 1,
          "GPU workspace accounting should remain valid after a step");
    check(step_telemetry.total_device_allocation_count ==
              setup_telemetry.total_device_allocation_count &&
              step_telemetry.total_device_allocation_bytes ==
                  setup_telemetry.total_device_allocation_bytes,
          "the public step must not allocate device memory");
    check(step_telemetry.total_fft_plan_creation_count ==
              setup_telemetry.total_fft_plan_creation_count,
          "the public step must not create FFT plans");
    check(step_telemetry.step_device_allocation_count == 0 &&
              step_telemetry.step_device_allocation_bytes == 0 &&
              step_telemetry.step_fft_plan_creation_count == 0,
          "step-local allocation and plan counters must stay zero");
    check(step_telemetry.observed_step_count == 1,
          "workspace telemetry should observe exactly one public step");

    double h_demag[3] = {};
    const int h_status = fullmag_fdm_backend_copy_layer_field_f64(
        handle,
        0,
        FULLMAG_FDM_OBSERVABLE_H_DEMAG,
        h_demag,
        3);
    check(h_status == FULLMAG_FDM_OK, "copy layer H_DEMAG should succeed after demag refresh");

    double h_ex[3] = {};
    const int h_ex_status = fullmag_fdm_backend_copy_layer_field_f64(
        handle,
        0,
        FULLMAG_FDM_OBSERVABLE_H_EX,
        h_ex,
        3);
    check(h_ex_status == FULLMAG_FDM_OK, "copy layer H_EX should succeed after Heun step");

    double h_dmi[3] = {};
    const int h_dmi_status = fullmag_fdm_backend_copy_layer_field_f64(
        handle,
        0,
        FULLMAG_FDM_OBSERVABLE_H_DMI,
        h_dmi,
        3);
    check(h_dmi_status == FULLMAG_FDM_OK, "copy layer H_DMI should succeed for DMI-enabled v2 multilayer handles");

    double h_ext[3] = {};
    const int h_ext_status = fullmag_fdm_backend_copy_layer_field_f64(
        handle,
        0,
        FULLMAG_FDM_OBSERVABLE_H_EXT,
        h_ext,
        3);
    check(h_ext_status == FULLMAG_FDM_OK, "copy layer H_EXT should succeed for external-field v2 multilayer handles");
    check(
        h_ext[0] == plan.external_field_am[0] &&
            h_ext[1] == plan.external_field_am[1] &&
            h_ext[2] == plan.external_field_am[2],
        "copy layer H_EXT should return the staged uniform external field");

    double m_copy[3] = {};
    const int m_status = fullmag_fdm_backend_copy_layer_field_f64(
        handle,
        0,
        FULLMAG_FDM_OBSERVABLE_M,
        m_copy,
        3);
    check(m_status == FULLMAG_FDM_OK, "copy layer M should succeed for v2 multilayer handles");
    fullmag_fdm_backend_destroy(handle);
}

void valid_plan_runs_heun_step_without_demag() {
    if (fullmag_fdm_is_available() == 0) {
        std::printf("non-demag create_v2 step check skipped: CUDA backend unavailable\n");
        return;
    }

    const double m0[3] = {1.0, 0.0, 0.0};
    fullmag_fdm_layer_desc_v2 layer = make_layer(0, m0);
    fullmag_fdm_multilayer_plan_desc_v2 plan = make_plan(&layer, 1);
    plan.enable_exchange = 0;
    plan.enable_demag = 0;
    plan.has_external_field = 1;
    plan.external_field_am[1] = 1.0e3;
    plan.kernels = nullptr;
    plan.kernel_count = 0;

    fullmag_fdm_backend *handle = fullmag_fdm_backend_create_v2(&plan);
    check(handle != nullptr, "valid non-demag create_v2 plan should return a staged v2 handle");
    check_error_contains(handle, "native Heun/RK4/fixed-step RK23 timestep with optional demag and layer-local exchange is available");

    fullmag_fdm_step_stats stats{};
    const int step_status = fullmag_fdm_backend_step(handle, 1.0e-13, &stats);
    check(step_status == FULLMAG_FDM_OK, "v2 multilayer Heun step without demag should succeed");
    check(stats.step == 1, "non-demag v2 multilayer Heun step should advance step metadata");

    double h_demag[3] = {1.0, 1.0, 1.0};
    const int h_status = fullmag_fdm_backend_copy_layer_field_f64(
        handle,
        0,
        FULLMAG_FDM_OBSERVABLE_H_DEMAG,
        h_demag,
        3);
    check(h_status == FULLMAG_FDM_OK, "copy layer H_DEMAG should succeed for non-demag v2 handles");
    check_close(h_demag[0], 0.0, 1e-12, "non-demag v2 H_DEMAG x should remain zero");
    check_close(h_demag[1], 0.0, 1e-12, "non-demag v2 H_DEMAG y should remain zero");
    check_close(h_demag[2], 0.0, 1e-12, "non-demag v2 H_DEMAG z should remain zero");

    fullmag_fdm_backend_destroy(handle);
}

void valid_plan_runs_fixed_step_rk23_without_demag() {
    if (fullmag_fdm_is_available() == 0) {
        std::printf("fixed-step RK23 create_v2 step check skipped: CUDA backend unavailable\n");
        return;
    }

    const double m0[3] = {1.0, 0.0, 0.0};
    fullmag_fdm_layer_desc_v2 layer = make_layer(0, m0);
    fullmag_fdm_multilayer_plan_desc_v2 plan = make_plan(&layer, 1);
    plan.integrator = FULLMAG_FDM_INTEGRATOR_RK23;
    plan.enable_exchange = 0;
    plan.enable_demag = 0;
    plan.has_external_field = 1;
    plan.external_field_am[1] = 1.0e3;

    fullmag_fdm_backend *handle = fullmag_fdm_backend_create_v2(&plan);
    check(handle != nullptr, "valid fixed-step RK23 plan should return a staged v2 handle");

    fullmag_fdm_step_stats stats{};
    const int step_status = fullmag_fdm_backend_step(handle, 1.0e-13, &stats);
    check(step_status == FULLMAG_FDM_OK, "v2 multilayer fixed-step RK23 should succeed");
    check(stats.step == 1, "v2 multilayer fixed-step RK23 should advance step metadata");
    check(stats.time_seconds > 0.0, "v2 multilayer fixed-step RK23 should advance time metadata");

    fullmag_fdm_backend_destroy(handle);
}

void run_repeated_multilayer_demag_session() {
    const double m0[3] = {1.0, 0.0, 0.0};
    const fullmag_fdm_complex64 kernel_component[8] = {
        {1.0, 0.0}, {0.0, 0.0}, {0.0, 0.0}, {0.0, 0.0},
        {0.0, 0.0}, {0.0, 0.0}, {0.0, 0.0}, {0.0, 0.0},
    };
    fullmag_fdm_layer_desc_v2 layer = make_layer(0, m0);
    fullmag_fdm_tensor_kernel_desc_v2 kernel =
        make_kernel(0, 0, kernel_component);
    fullmag_fdm_multilayer_plan_desc_v2 plan = make_plan(&layer, 1);
    plan.enable_exchange = 1;
    plan.enable_demag = 1;
    plan.kernels = &kernel;
    plan.kernel_count = 1;

    fullmag_fdm_backend *handle = fullmag_fdm_backend_create_v2(&plan);
    check(handle != nullptr, "repeated create_v2 returned null");
    check_error_contains(handle, "prepared all FFT workspaces");
    fullmag_fdm_step_stats stats{};
    check(fullmag_fdm_backend_step(handle, 1.0e-13, &stats) == FULLMAG_FDM_OK,
          "repeated create_v2 session step failed");
    fullmag_fdm_backend_destroy(handle);
}

void run_repeated_single_grid_session() {
    const double magnetization[12] = {
        1.0, 0.0, 0.0,
        0.0, 1.0, 0.0,
        0.0, 0.0, 1.0,
        1.0, 0.0, 0.0,
    };
    const double static_field[12] = {
        1.0e3, 0.0, 0.0,
        0.0, 1.0e3, 0.0,
        0.0, 0.0, 1.0e3,
        1.0e3, 1.0e3, 1.0e3,
    };
    fullmag_fdm_plan_desc plan = make_single_grid_plan(magnetization);
    plan.grid = {4, 1, 1, 1.0e-9, 1.0e-9, 1.0e-9};
    plan.initial_magnetization_len = 12;

    fullmag_fdm_backend *handle = fullmag_fdm_backend_create(&plan);
    check(handle != nullptr, "repeated single-grid create returned null");
    check(fullmag_fdm_backend_last_error(handle) == nullptr,
          "repeated single-grid create failed");
    check(fullmag_fdm_backend_set_static_external_field_f64(
              handle, static_field, 12) == FULLMAG_FDM_OK,
          "repeated single-grid setup profile failed");
    fullmag_fdm_step_stats stats{};
    check(fullmag_fdm_backend_step(handle, 1.0e-13, &stats) == FULLMAG_FDM_OK,
          "repeated single-grid session step failed");
    fullmag_fdm_backend_destroy(handle);
}

uint64_t free_device_bytes() {
    check(cudaDeviceSynchronize() == cudaSuccess,
          "failed to synchronize before CUDA memory query");
    size_t free_bytes = 0;
    size_t total_bytes = 0;
    check(cudaMemGetInfo(&free_bytes, &total_bytes) == cudaSuccess,
          "cudaMemGetInfo failed during repeated-session qualification");
    check(total_bytes > 0 && free_bytes <= total_bytes,
          "cudaMemGetInfo returned an invalid device-memory range");
    return static_cast<uint64_t>(free_bytes);
}

void repeated_create_destroy_reclaims_cuda_workspace() {
    if (fullmag_fdm_is_available() == 0) {
        std::printf("repeated create/destroy check skipped: CUDA backend unavailable\n");
        return;
    }

    // Warm up module loading and allocator metadata before taking each baseline.
    run_repeated_single_grid_session();
    run_repeated_single_grid_session();
    const uint64_t single_grid_baseline_free_bytes = free_device_bytes();
    constexpr uint32_t session_count = 32;
    for (uint32_t session = 0; session < session_count; ++session) {
        run_repeated_single_grid_session();
    }
    const uint64_t single_grid_final_free_bytes = free_device_bytes();
    if (single_grid_final_free_bytes < single_grid_baseline_free_bytes) {
        std::fprintf(
            stderr,
            "FAIL: repeated single-grid create/destroy retained %llu device bytes after %u sessions\n",
            static_cast<unsigned long long>(
                single_grid_baseline_free_bytes - single_grid_final_free_bytes),
            session_count);
        std::exit(1);
    }

    run_repeated_multilayer_demag_session();
    run_repeated_multilayer_demag_session();
    const uint64_t baseline_free_bytes = free_device_bytes();
    for (uint32_t session = 0; session < session_count; ++session) {
        run_repeated_multilayer_demag_session();
    }
    const uint64_t final_free_bytes = free_device_bytes();
    if (final_free_bytes < baseline_free_bytes) {
        std::fprintf(
            stderr,
            "FAIL: repeated create/destroy retained %llu device bytes after %u sessions\n",
            static_cast<unsigned long long>(
                baseline_free_bytes - final_free_bytes),
            session_count);
        std::exit(1);
    }
    std::printf(
        "repeated create/destroy reclaimed single-grid and multilayer CUDA workspace across %u sessions each\n",
        session_count);
}

std::vector<fullmag_fdm_complex64> dft3d_real_to_complex(
    const std::vector<double> &real_vals,
    uint32_t px,
    uint32_t py,
    uint32_t pz)
{
    constexpr double kTwoPi = 6.283185307179586476925286766559005768;
    const size_t total = static_cast<size_t>(px) * py * pz;
    std::vector<fullmag_fdm_complex64> out(total, {0.0, 0.0});
    for (uint32_t kz = 0; kz < pz; ++kz) {
        for (uint32_t ky = 0; ky < py; ++ky) {
            for (uint32_t kx = 0; kx < px; ++kx) {
                double re = 0.0;
                double im = 0.0;
                for (uint32_t z = 0; z < pz; ++z) {
                    for (uint32_t y = 0; y < py; ++y) {
                        for (uint32_t x = 0; x < px; ++x) {
                            const double val =
                                real_vals[(static_cast<size_t>(z) * py + y) * px + x];
                            const double angle = -kTwoPi * (
                                static_cast<double>(kx * x) / static_cast<double>(px) +
                                static_cast<double>(ky * y) / static_cast<double>(py) +
                                static_cast<double>(kz * z) / static_cast<double>(pz));
                            re += val * std::cos(angle);
                            im += val * std::sin(angle);
                        }
                    }
                }
                out[(static_cast<size_t>(kz) * py + ky) * px + kx] = {re, im};
            }
        }
    }
    return out;
}

void build_synthetic_tensor_kernel(
    uint32_t px,
    uint32_t py,
    uint32_t pz,
    double scale,
    double z_bias,
    std::vector<double> real_comp[6],
    std::vector<fullmag_fdm_complex64> spec_comp[6])
{
    const size_t total = static_cast<size_t>(px) * py * pz;
    for (int c = 0; c < 6; ++c) {
        real_comp[c].assign(total, 0.0);
    }
    for (uint32_t dz = 0; dz < pz; ++dz) {
        const double sz = (dz <= pz / 2)
            ? static_cast<double>(dz)
            : static_cast<double>(static_cast<int>(dz) - static_cast<int>(pz));
        for (uint32_t dy = 0; dy < py; ++dy) {
            const double sy = (dy <= py / 2)
                ? static_cast<double>(dy)
                : static_cast<double>(static_cast<int>(dy) - static_cast<int>(py));
            for (uint32_t dx = 0; dx < px; ++dx) {
                const double sx = (dx <= px / 2)
                    ? static_cast<double>(dx)
                    : static_cast<double>(static_cast<int>(dx) - static_cast<int>(px));
                const double r2 = sx * sx + sy * sy + (sz + z_bias) * (sz + z_bias) + 0.75;
                const double inv = scale / (r2 * std::sqrt(r2));
                const size_t idx = (static_cast<size_t>(dz) * py + dy) * px + dx;
                real_comp[0][idx] = -inv * (0.4 + 0.2 * sx * sx / r2); // xx
                real_comp[1][idx] = -inv * (0.35 + 0.2 * sy * sy / r2); // yy
                real_comp[2][idx] = -inv * (0.5 + 0.15 * (sz + z_bias) * (sz + z_bias) / r2); // zz
                real_comp[3][idx] = inv * 0.18 * sx * sy / r2; // xy
                real_comp[4][idx] = inv * 0.12 * sx * (sz + z_bias) / r2; // xz
                real_comp[5][idx] = inv * 0.14 * sy * (sz + z_bias) / r2; // yz
            }
        }
    }
    for (int c = 0; c < 6; ++c) {
        spec_comp[c] = dft3d_real_to_complex(real_comp[c], px, py, pz);
    }
}

void r2c_multilayer_demag_matches_direct_convolution_2d_and_3d() {
    if (fullmag_fdm_is_available() == 0) {
        std::printf("R2C multilayer demag parity check skipped: CUDA backend unavailable\n");
        return;
    }

    struct Case {
        uint32_t nx, ny, nz;
        uint32_t px, py, pz;
        const char *label;
    };
    // 2D thin film uses pz=1 and smooth 2/3/5 padded axes (7->16, 5->10);
    // 3D case exercises full 3D D2Z/Z2D with non-power-of-two smooth axes.
    const Case cases[2] = {
        {7, 5, 1, 16, 10, 1, "2D smooth pz=1 (7x5x1 -> 16x10x1)"},
        {3, 3, 2, 6, 6, 4, "3D smooth (3x3x2 -> 6x6x4)"},
    };

    for (const Case &tc : cases) {
        const size_t n = static_cast<size_t>(tc.nx) * tc.ny * tc.nz;
        const double ms[2] = {8.0e5, 6.0e5};
        std::vector<double> m[2];
        for (int l = 0; l < 2; ++l) {
            m[l].resize(3 * n);
            for (size_t i = 0; i < n; ++i) {
                const double theta = 0.25 + 0.17 * static_cast<double>(i) + 0.6 * l;
                const double phi = 0.4 + 0.23 * static_cast<double>(i) - 0.5 * l;
                m[l][3 * i + 0] = std::sin(theta) * std::cos(phi);
                m[l][3 * i + 1] = std::sin(theta) * std::sin(phi);
                m[l][3 * i + 2] = std::cos(theta);
            }
        }

        std::vector<double> real_k[4][6];
        std::vector<fullmag_fdm_complex64> spec_k[4][6];
        for (int dst = 0; dst < 2; ++dst) {
            for (int src = 0; src < 2; ++src) {
                const int pair = dst * 2 + src;
                const double z_bias = (dst == src) ? 0.0 : (dst > src ? 1.5 : -1.5);
                build_synthetic_tensor_kernel(
                    tc.px, tc.py, tc.pz,
                    (dst == src) ? 0.5 : 0.25,
                    z_bias,
                    real_k[pair],
                    spec_k[pair]);
            }
        }

        fullmag_fdm_layer_desc_v2 layers[2] = {
            make_layer(0, m[0].data()),
            make_layer(1, m[1].data()),
        };
        for (int l = 0; l < 2; ++l) {
            layers[l].native_grid = {tc.nx, tc.ny, tc.nz, 2.0e-9, 2.0e-9, 1.0e-9};
            layers[l].convolution_grid = layers[l].native_grid;
            layers[l].initial_magnetization_len = m[l].size();
            layers[l].material.saturation_magnetisation = ms[l];
        }

        fullmag_fdm_tensor_kernel_desc_v2 kernels[4]{};
        for (uint32_t dst = 0; dst < 2; ++dst) {
            for (uint32_t src = 0; src < 2; ++src) {
                const uint32_t pair = dst * 2 + src;
                kernels[pair].fft_grid = {tc.px, tc.py, tc.pz, 2.0e-9, 2.0e-9, 1.0e-9};
                kernels[pair].dst_layer = dst;
                kernels[pair].src_layer = src;
                kernels[pair].kernel_xx = spec_k[pair][0].data();
                kernels[pair].kernel_yy = spec_k[pair][1].data();
                kernels[pair].kernel_zz = spec_k[pair][2].data();
                kernels[pair].kernel_xy = spec_k[pair][3].data();
                kernels[pair].kernel_xz = spec_k[pair][4].data();
                kernels[pair].kernel_yz = spec_k[pair][5].data();
                kernels[pair].kernel_len = static_cast<uint64_t>(tc.px) * tc.py * tc.pz;
            }
        }

        fullmag_fdm_multilayer_plan_desc_v2 plan = make_plan(layers, 2);
        plan.enable_exchange = 0;
        plan.enable_demag = 1;
        plan.kernels = kernels;
        plan.kernel_count = 4;

        fullmag_fdm_backend *handle = fullmag_fdm_backend_create_v2(&plan);
        check(handle != nullptr, "R2C multilayer demag parity create_v2 returned null");
        check(fullmag_fdm_backend_refresh_multilayer_demag(handle) == FULLMAG_FDM_OK,
              "R2C multilayer demag refresh failed");

        fullmag_fdm_step_stats stage_stats{};
        check(fullmag_fdm_backend_snapshot_stats(handle, &stage_stats) == FULLMAG_FDM_OK,
              "R2C multilayer demag snapshot_stats failed");
        check(stage_stats.multilayer_refresh_count == 1 &&
                  stage_stats.multilayer_forward_fft_count == 2 &&
                  stage_stats.multilayer_inverse_fft_count == 2 &&
                  stage_stats.multilayer_pair_accumulation_count == 4,
              "R2C multilayer demag must run batched L forward/inverse FFTs and L^2 pairs");

        for (uint32_t dst = 0; dst < 2; ++dst) {
            std::vector<double> gpu_h(3 * n, 0.0);
            check(fullmag_fdm_backend_copy_layer_field_f64(
                      handle, dst, FULLMAG_FDM_OBSERVABLE_H_DEMAG,
                      gpu_h.data(), gpu_h.size()) == FULLMAG_FDM_OK,
                  "R2C multilayer demag copy_layer_field_f64 failed");

            double max_ref = 0.0;
            double max_err = 0.0;
            for (uint32_t z = 0; z < tc.nz; ++z) {
                for (uint32_t y = 0; y < tc.ny; ++y) {
                    for (uint32_t x = 0; x < tc.nx; ++x) {
                        double ref[3] = {0.0, 0.0, 0.0};
                        for (uint32_t src = 0; src < 2; ++src) {
                            const uint32_t pair = dst * 2 + src;
                            for (uint32_t zs = 0; zs < tc.nz; ++zs) {
                                const uint32_t dz = (z + tc.pz - zs) % tc.pz;
                                for (uint32_t ys = 0; ys < tc.ny; ++ys) {
                                    const uint32_t dy = (y + tc.py - ys) % tc.py;
                                    for (uint32_t xs = 0; xs < tc.nx; ++xs) {
                                        const uint32_t dx = (x + tc.px - xs) % tc.px;
                                        const size_t kidx =
                                            (static_cast<size_t>(dz) * tc.py + dy) * tc.px + dx;
                                        const size_t sidx =
                                            (static_cast<size_t>(zs) * tc.ny + ys) * tc.nx + xs;
                                        const double mx = ms[src] * m[src][3 * sidx + 0];
                                        const double my = ms[src] * m[src][3 * sidx + 1];
                                        const double mz = ms[src] * m[src][3 * sidx + 2];
                                        ref[0] += real_k[pair][0][kidx] * mx +
                                                  real_k[pair][3][kidx] * my +
                                                  real_k[pair][4][kidx] * mz;
                                        ref[1] += real_k[pair][3][kidx] * mx +
                                                  real_k[pair][1][kidx] * my +
                                                  real_k[pair][5][kidx] * mz;
                                        ref[2] += real_k[pair][4][kidx] * mx +
                                                  real_k[pair][5][kidx] * my +
                                                  real_k[pair][2][kidx] * mz;
                                    }
                                }
                            }
                        }
                        const size_t didx = (static_cast<size_t>(z) * tc.ny + y) * tc.nx + x;
                        for (int c = 0; c < 3; ++c) {
                            // Demagnetizing field convention is H_demag = -K * M.
                            const double expected = -ref[c];
                            max_ref = std::max(max_ref, std::fabs(expected));
                            max_err = std::max(max_err, std::fabs(gpu_h[3 * didx + c] - expected));
                        }
                    }
                }
            }
            const double rel_err = max_err / std::max(max_ref, 1.0);
            if (rel_err >= 1.0e-13) {
                std::fprintf(
                    stderr,
                    "FAIL: R2C multilayer demag parity (%s, dst=%u): rel_err=%.3e (max_err=%.3e max_ref=%.3e)\n",
                    tc.label, dst, rel_err, max_err, max_ref);
                std::exit(1);
            }
        }
        fullmag_fdm_backend_destroy(handle);
    }
}

void multilayer_integrators_reuse_endpoint_fields_and_invalidate_on_upload() {
    if (fullmag_fdm_is_available() == 0) {
        std::printf("multilayer endpoint cache check skipped: CUDA backend unavailable\n");
        return;
    }

    struct IntegratorCase {
        fullmag_fdm_integrator integrator;
        uint64_t cold_evals;
        uint64_t warm_evals;
        const char *name;
    };
    const IntegratorCase cases[3] = {
        {FULLMAG_FDM_INTEGRATOR_HEUN, 3, 2, "Heun"},
        {FULLMAG_FDM_INTEGRATOR_RK4, 5, 4, "RK4"},
        {FULLMAG_FDM_INTEGRATOR_RK23, 4, 3, "RK23"},
    };

    constexpr uint32_t nx = 2, ny = 2, nz = 1;
    constexpr uint32_t px = 4, py = 4, pz = 1;
    const std::vector<double> m0 = {
        1.0, 0.0, 0.0,  0.0, 1.0, 0.0,
        0.0, 0.0, 1.0,  0.6, 0.8, 0.0,
    };
    const std::vector<double> m1 = {
        0.0, 0.0, 1.0,  0.8, 0.0, 0.6,
        0.0, 1.0, 0.0,  0.0, 0.6, 0.8,
    };
    std::vector<double> real_k[6];
    std::vector<fullmag_fdm_complex64> spec_k[6];
    build_synthetic_tensor_kernel(px, py, pz, 0.3, 0.0, real_k, spec_k);

    for (const IntegratorCase &ic : cases) {
        fullmag_fdm_layer_desc_v2 layers[2] = {
            make_layer(0, m0.data()),
            make_layer(1, m1.data()),
        };
        for (auto &l : layers) {
            l.native_grid = {nx, ny, nz, 2.0e-9, 2.0e-9, 1.0e-9};
            l.convolution_grid = l.native_grid;
            l.initial_magnetization_len = 12;
        }
        fullmag_fdm_tensor_kernel_desc_v2 kernels[4]{};
        for (uint32_t dst = 0; dst < 2; ++dst) {
            for (uint32_t src = 0; src < 2; ++src) {
                const uint32_t pair = dst * 2 + src;
                kernels[pair].fft_grid = {px, py, pz, 2.0e-9, 2.0e-9, 1.0e-9};
                kernels[pair].dst_layer = dst;
                kernels[pair].src_layer = src;
                kernels[pair].kernel_xx = spec_k[0].data();
                kernels[pair].kernel_yy = spec_k[1].data();
                kernels[pair].kernel_zz = spec_k[2].data();
                kernels[pair].kernel_xy = spec_k[3].data();
                kernels[pair].kernel_xz = spec_k[4].data();
                kernels[pair].kernel_yz = spec_k[5].data();
                kernels[pair].kernel_len = static_cast<uint64_t>(px) * py * pz;
            }
        }
        fullmag_fdm_multilayer_plan_desc_v2 plan = make_plan(layers, 2);
        plan.integrator = ic.integrator;
        plan.enable_exchange = 1;
        plan.enable_demag = 1;
        plan.has_external_field = 1;
        plan.external_field_am[0] = 5.0e3;
        plan.kernels = kernels;
        plan.kernel_count = 4;

        fullmag_fdm_backend *handle = fullmag_fdm_backend_create_v2(&plan);
        check(handle != nullptr, "endpoint cache test create_v2 returned null");

        auto query_cache = [&]() {
            fullmag_fdm_endpoint_cache_telemetry_v1 t{};
            t.abi_version = FULLMAG_FDM_ENDPOINT_CACHE_TELEMETRY_ABI_V1;
            t.struct_size = sizeof(t);
            check(fullmag_fdm_backend_get_endpoint_cache_telemetry_v1(handle, &t) ==
                      FULLMAG_FDM_OK,
                  "endpoint cache telemetry query failed");
            return t;
        };

        fullmag_fdm_step_stats st{};
        // Step 1 (cold): no cached endpoint fields yet.
        check(fullmag_fdm_backend_step(handle, 1.0e-13, &st) == FULLMAG_FDM_OK,
              "cold multilayer step failed");
        const auto t1 = query_cache();
        check(t1.last_step_demag_evaluation_count == ic.cold_evals &&
                  t1.last_step_exchange_evaluation_count == ic.cold_evals,
              "cold multilayer step must run expected baseline demag+exchange eval count");

        // Step 2 (warm): reuses accepted Step 1 endpoint demag + exchange fields.
        check(fullmag_fdm_backend_step(handle, 1.0e-13, &st) == FULLMAG_FDM_OK,
              "warm multilayer step failed");
        const auto t2 = query_cache();
        check(t2.last_step_demag_evaluation_count == ic.warm_evals &&
                  t2.last_step_exchange_evaluation_count == ic.warm_evals &&
                  t2.refresh_cache_hit_count > t1.refresh_cache_hit_count,
              "warm multilayer step must save 1 demag+exchange eval via endpoint cache");

        // GPU scalar snapshot must reuse cached demag+exchange with zero extra evals.
        fullmag_fdm_multilayer_layer_scalars_v1 scalars[2]{};
        check(fullmag_fdm_multilayer_snapshot_scalars_v1(handle, scalars, 2) ==
                  FULLMAG_FDM_OK,
              "scalar snapshot between warm steps failed");
        const auto t_snap = query_cache();
        check(t_snap.demag_evaluation_count == t2.demag_evaluation_count &&
                  t_snap.exchange_evaluation_count == t2.exchange_evaluation_count,
              "GPU scalar snapshot must reuse cached demag+exchange without redundant FFTs");

        // Step 3 (still warm after scalar snapshot).
        check(fullmag_fdm_backend_step(handle, 1.0e-13, &st) == FULLMAG_FDM_OK,
              "post-snapshot warm multilayer step failed");
        const auto t3 = query_cache();
        check(t3.last_step_demag_evaluation_count == ic.warm_evals &&
                  t3.last_step_exchange_evaluation_count == ic.warm_evals,
              "step after scalar snapshot must still hit endpoint cache");

        // Uploading magnetization must invalidate the endpoint cache.
        check(fullmag_fdm_backend_upload_layer_magnetization_f64(
                  handle, 0, m0.data(), m0.size()) == FULLMAG_FDM_OK,
              "upload_layer_magnetization_f64 failed");
        check(fullmag_fdm_backend_step(handle, 1.0e-13, &st) == FULLMAG_FDM_OK,
              "post-upload multilayer step failed");
        const auto t4 = query_cache();
        check(t4.last_step_demag_evaluation_count == ic.cold_evals &&
                  t4.last_step_exchange_evaluation_count == ic.cold_evals,
              "magnetization upload must invalidate cached endpoint fields");

        (void)ic.name;
        fullmag_fdm_backend_destroy(handle);
    }
}

void multilayer_fp32_demag_and_integrators_match_fp64() {
    if (fullmag_fdm_is_available() == 0) {
        std::printf("multilayer FP32 parity check skipped: CUDA backend unavailable\n");
        return;
    }

    constexpr uint32_t nx = 3, ny = 3, nz = 1;
    constexpr uint32_t px = 6, py = 6, pz = 1;
    constexpr size_t n = nx * ny * nz;
    std::vector<double> m0(3 * n), m1(3 * n);
    for (size_t i = 0; i < n; ++i) {
        const double a = 0.2 + 0.15 * static_cast<double>(i);
        const double b = 0.3 + 0.11 * static_cast<double>(i);
        m0[3 * i + 0] = std::sin(a) * std::cos(b);
        m0[3 * i + 1] = std::sin(a) * std::sin(b);
        m0[3 * i + 2] = std::cos(a);
        m1[3 * i + 0] = std::cos(a) * std::cos(b);
        m1[3 * i + 1] = std::cos(a) * std::sin(b);
        m1[3 * i + 2] = std::sin(a);
    }

    std::vector<double> real_k[6];
    std::vector<fullmag_fdm_complex64> spec_k[6];
    build_synthetic_tensor_kernel(px, py, pz, 0.35, 0.0, real_k, spec_k);

    const fullmag_fdm_integrator integrators[3] = {
        FULLMAG_FDM_INTEGRATOR_HEUN,
        FULLMAG_FDM_INTEGRATOR_RK4,
        FULLMAG_FDM_INTEGRATOR_RK23,
    };

    for (const fullmag_fdm_integrator integrator : integrators) {
        auto make_handle = [&](fullmag_fdm_precision precision) {
            fullmag_fdm_layer_desc_v2 layers[2] = {
                make_layer(0, m0.data()),
                make_layer(1, m1.data()),
            };
            for (int l = 0; l < 2; ++l) {
                layers[l].native_grid = {nx, ny, nz, 2.0e-9, 2.0e-9, 1.0e-9};
                layers[l].convolution_grid = layers[l].native_grid;
                layers[l].initial_magnetization_len = 3 * n;
                layers[l].has_uniaxial_anisotropy = 1;
                layers[l].uniaxial_anisotropy_constant = 1.5e5;
                layers[l].uniaxial_anisotropy_k2 = 2.5e4;
                layers[l].anisotropy_axis[0] = 0.0;
                layers[l].anisotropy_axis[1] = 0.0;
                layers[l].anisotropy_axis[2] = 1.0;
                layers[l].has_cubic_anisotropy = 1;
                layers[l].cubic_Kc1 = 1.0e4;
                layers[l].cubic_axis1[0] = 1.0;
                layers[l].cubic_axis2[1] = 1.0;
            }
            fullmag_fdm_tensor_kernel_desc_v2 kernels[4]{};
            for (uint32_t dst = 0; dst < 2; ++dst) {
                for (uint32_t src = 0; src < 2; ++src) {
                    const uint32_t pair = dst * 2 + src;
                    kernels[pair].fft_grid = {px, py, pz, 2.0e-9, 2.0e-9, 1.0e-9};
                    kernels[pair].dst_layer = dst;
                    kernels[pair].src_layer = src;
                    kernels[pair].kernel_xx = spec_k[0].data();
                    kernels[pair].kernel_yy = spec_k[1].data();
                    kernels[pair].kernel_zz = spec_k[2].data();
                    kernels[pair].kernel_xy = spec_k[3].data();
                    kernels[pair].kernel_xz = spec_k[4].data();
                    kernels[pair].kernel_yz = spec_k[5].data();
                    kernels[pair].kernel_len = static_cast<uint64_t>(px) * py * pz;
                }
            }
            fullmag_fdm_multilayer_plan_desc_v2 plan = make_plan(layers, 2);
            plan.precision = precision;
            plan.integrator = integrator;
            plan.enable_exchange = 1;
            plan.enable_demag = 1;
            plan.has_external_field = 1;
            plan.external_field_am[0] = 1.0e4;
            plan.external_field_am[1] = -5.0e3;
            plan.external_field_am[2] = 2.0e3;
            plan.has_interfacial_dmi = 1;
            plan.dmi_D_interfacial = 1.0e-3;
            plan.kernels = kernels;
            plan.kernel_count = 4;
            fullmag_fdm_backend *handle = fullmag_fdm_backend_create_v2(&plan);
            check(handle != nullptr, "FP32/FP64 parity create_v2 returned null");
            return handle;
        };

        fullmag_fdm_backend *h64 = make_handle(FULLMAG_FDM_PRECISION_DOUBLE);
        fullmag_fdm_backend *h32 = make_handle(FULLMAG_FDM_PRECISION_SINGLE);
        for (int step = 0; step < 3; ++step) {
            fullmag_fdm_step_stats s64{}, s32{};
            check(fullmag_fdm_backend_step(h64, 1.0e-13, &s64) == FULLMAG_FDM_OK,
                  "FP64 parity step failed");
            check(fullmag_fdm_backend_step(h32, 1.0e-13, &s32) == FULLMAG_FDM_OK,
                  "FP32 parity step failed");
        }
        for (uint32_t layer = 0; layer < 2; ++layer) {
            std::vector<double> m64_out(3 * n), m32_out(3 * n);
            std::vector<double> d64_out(3 * n), d32_out(3 * n);
            check(fullmag_fdm_backend_copy_layer_field_f64(
                      h64, layer, FULLMAG_FDM_OBSERVABLE_M, m64_out.data(), m64_out.size()) ==
                      FULLMAG_FDM_OK &&
                  fullmag_fdm_backend_copy_layer_field_f64(
                      h32, layer, FULLMAG_FDM_OBSERVABLE_M, m32_out.data(), m32_out.size()) ==
                      FULLMAG_FDM_OK &&
                  fullmag_fdm_backend_copy_layer_field_f64(
                      h64, layer, FULLMAG_FDM_OBSERVABLE_H_DEMAG, d64_out.data(), d64_out.size()) ==
                      FULLMAG_FDM_OK &&
                  fullmag_fdm_backend_copy_layer_field_f64(
                      h32, layer, FULLMAG_FDM_OBSERVABLE_H_DEMAG, d32_out.data(), d32_out.size()) ==
                      FULLMAG_FDM_OK,
                  "FP32/FP64 parity field copy failed");
            double max_m_diff = 0.0;
            double max_d_diff = 0.0;
            double max_d_scale = 1.0;
            for (size_t i = 0; i < 3 * n; ++i) {
                max_m_diff = std::max(max_m_diff, std::fabs(m32_out[i] - m64_out[i]));
                max_d_diff = std::max(max_d_diff, std::fabs(d32_out[i] - d64_out[i]));
                max_d_scale = std::max(max_d_scale, std::fabs(d64_out[i]));
            }
            check(max_m_diff < 1.0e-5,
                  "FP32 multilayer integrator magnetization drifted too far from FP64");
            check(max_d_diff / max_d_scale < 1.0e-4,
                  "FP32 multilayer R2C demag field drifted too far from FP64");
        }
        fullmag_fdm_backend_destroy(h64);
        fullmag_fdm_backend_destroy(h32);
    }
}

void multilayer_gpu_scalar_snapshot_matches_cpu_reference_v2_and_stacked() {
    if (fullmag_fdm_is_available() == 0) {
        std::printf("multilayer GPU scalar snapshot parity check skipped: CUDA backend unavailable\n");
        return;
    }

    constexpr double kMu0 = 4.0 * 3.141592653589793238462643383279502884 * 1.0e-7;
    constexpr uint32_t nx = 3, ny = 2, nz = 1;
    constexpr uint32_t px = 6, py = 4, pz = 1;
    constexpr size_t n = nx * ny * nz;
    constexpr double dx = 2.0e-9, dy = 2.0e-9, dz = 1.0e-9;
    constexpr double vol = dx * dy * dz;

    std::vector<double> m0(3 * n), m1(3 * n);
    std::vector<uint8_t> mask1(n, 1);
    mask1[n - 1] = 0; // 1 inactive cell in layer 1
    for (size_t i = 0; i < n; ++i) {
        const double a = 0.35 + 0.2 * static_cast<double>(i);
        const double b = 0.2 + 0.3 * static_cast<double>(i);
        m0[3 * i + 0] = std::sin(a) * std::cos(b);
        m0[3 * i + 1] = std::sin(a) * std::sin(b);
        m0[3 * i + 2] = std::cos(a);
        if (mask1[i]) {
            m1[3 * i + 0] = std::cos(a) * std::cos(b);
            m1[3 * i + 1] = std::cos(a) * std::sin(b);
            m1[3 * i + 2] = std::sin(a);
        } else {
            m1[3 * i + 0] = 0.0;
            m1[3 * i + 1] = 0.0;
            m1[3 * i + 2] = 0.0;
        }
    }

    std::vector<double> real_k[6];
    std::vector<fullmag_fdm_complex64> spec_k[6];
    build_synthetic_tensor_kernel(px, py, pz, 0.25, 0.0, real_k, spec_k);

    // Part A: Multilayer v2 FP64 & FP32
    fullmag_fdm_multilayer_layer_scalars_v1 fp64_scalars[2]{};
    {
        fullmag_fdm_layer_desc_v2 layers[2] = {
            make_layer(0, m0.data()),
            make_layer(1, m1.data()),
        };
        for (int l = 0; l < 2; ++l) {
            layers[l].native_grid = {nx, ny, nz, dx, dy, dz};
            layers[l].convolution_grid = layers[l].native_grid;
            layers[l].initial_magnetization_len = 3 * n;
            layers[l].material = {l == 0 ? 8.0e5 : 6.5e5, 1.3e-11, 0.05, 2.211e5};
            layers[l].has_uniaxial_anisotropy = 1;
            layers[l].uniaxial_anisotropy_constant = 1.2e5;
            layers[l].uniaxial_anisotropy_k2 = 3.0e4;
            layers[l].anisotropy_axis[0] = 0.0;
            layers[l].anisotropy_axis[1] = 1.0;
            layers[l].anisotropy_axis[2] = 1.0; // intentionally non-unit
            layers[l].has_cubic_anisotropy = 1;
            layers[l].cubic_Kc1 = 1.5e4;
            layers[l].cubic_Kc2 = 4.0e3;
            layers[l].cubic_Kc3 = 1.0e3;
            layers[l].cubic_axis1[0] = 1.0;
            layers[l].cubic_axis2[1] = 1.0;
        }
        layers[1].active_mask = mask1.data();
        layers[1].active_mask_len = n;

        fullmag_fdm_tensor_kernel_desc_v2 kernels[4]{};
        for (uint32_t dst = 0; dst < 2; ++dst) {
            for (uint32_t src = 0; src < 2; ++src) {
                const uint32_t pair = dst * 2 + src;
                kernels[pair].fft_grid = {px, py, pz, dx, dy, dz};
                kernels[pair].dst_layer = dst;
                kernels[pair].src_layer = src;
                kernels[pair].kernel_xx = spec_k[0].data();
                kernels[pair].kernel_yy = spec_k[1].data();
                kernels[pair].kernel_zz = spec_k[2].data();
                kernels[pair].kernel_xy = spec_k[3].data();
                kernels[pair].kernel_xz = spec_k[4].data();
                kernels[pair].kernel_yz = spec_k[5].data();
                kernels[pair].kernel_len = static_cast<uint64_t>(px) * py * pz;
            }
        }

        fullmag_fdm_multilayer_plan_desc_v2 plan = make_plan(layers, 2);
        plan.enable_exchange = 1;
        plan.enable_demag = 1;
        plan.has_external_field = 1;
        plan.external_field_am[0] = 1.5e4;
        plan.external_field_am[1] = -8.0e3;
        plan.external_field_am[2] = 3.0e3;
        plan.has_interfacial_dmi = 1;
        plan.dmi_D_interfacial = 1.5e-3;
        plan.kernels = kernels;
        plan.kernel_count = 4;

        fullmag_fdm_backend *handle = fullmag_fdm_backend_create_v2(&plan);
        check(handle != nullptr, "scalar parity v2 create_v2 returned null");
        check(fullmag_fdm_multilayer_snapshot_scalars_v1(handle, fp64_scalars, 2) ==
                  FULLMAG_FDM_OK,
              "scalar parity v2 snapshot failed");

        const double inv_sqrt2 = 1.0 / std::sqrt(2.0);
        for (uint32_t l = 0; l < 2; ++l) {
            std::vector<double> ml(3 * n), hex(3 * n), hdem(3 * n), hdmi(3 * n), heff(3 * n);
            check(fullmag_fdm_backend_copy_layer_field_f64(handle, l, FULLMAG_FDM_OBSERVABLE_M, ml.data(), ml.size()) == FULLMAG_FDM_OK &&
                  fullmag_fdm_backend_copy_layer_field_f64(handle, l, FULLMAG_FDM_OBSERVABLE_H_EX, hex.data(), hex.size()) == FULLMAG_FDM_OK &&
                  fullmag_fdm_backend_copy_layer_field_f64(handle, l, FULLMAG_FDM_OBSERVABLE_H_DEMAG, hdem.data(), hdem.size()) == FULLMAG_FDM_OK &&
                  fullmag_fdm_backend_copy_layer_field_f64(handle, l, FULLMAG_FDM_OBSERVABLE_H_DMI, hdmi.data(), hdmi.size()) == FULLMAG_FDM_OK &&
                  fullmag_fdm_backend_copy_layer_field_f64(handle, l, FULLMAG_FDM_OBSERVABLE_H_EFF, heff.data(), heff.size()) == FULLMAG_FDM_OK,
                  "scalar parity v2 reference field download failed");

            const double ms = layers[l].material.saturation_magnetisation;
            const double w = kMu0 * ms * vol;
            const double alpha = layers[l].material.damping;
            const double gamma_bar = layers[l].material.gyromagnetic_ratio / (1.0 + alpha * alpha);
            double ref_ex = 0.0, ref_dem = 0.0, ref_ext = 0.0, ref_ani = 0.0, ref_dmi = 0.0;
            double smx = 0.0, smy = 0.0, smz = 0.0;
            double max_tq = 0.0, max_rhs = 0.0, max_heff = 0.0, max_hdem = 0.0;
            uint64_t act = 0;
            for (size_t i = 0; i < n; ++i) {
                if (l == 1 && mask1[i] == 0) continue;
                ++act;
                const double mx = ml[3 * i + 0], my = ml[3 * i + 1], mz = ml[3 * i + 2];
                ref_ex += -0.5 * w * (mx * hex[3 * i + 0] + my * hex[3 * i + 1] + mz * hex[3 * i + 2]);
                ref_dem += -0.5 * w * (mx * hdem[3 * i + 0] + my * hdem[3 * i + 1] + mz * hdem[3 * i + 2]);
                ref_ext += -w * (mx * plan.external_field_am[0] + my * plan.external_field_am[1] + mz * plan.external_field_am[2]);
                const double mu = my * inv_sqrt2 + mz * inv_sqrt2;
                ref_ani += -vol * (1.2e5 * mu * mu + 3.0e4 * mu * mu * mu * mu);
                const double p = mx * mx, q = my * my, r = mz * mz;
                const double sig = p * q + q * r + p * r;
                ref_ani += vol * (1.5e4 * sig + 4.0e3 * p * q * r + 1.0e3 * sig * sig);
                ref_dmi += -0.5 * w * (mx * hdmi[3 * i + 0] + my * hdmi[3 * i + 1] + mz * hdmi[3 * i + 2]);
                smx += mx; smy += my; smz += mz;
                const double hx = heff[3 * i + 0], hy = heff[3 * i + 1], hz = heff[3 * i + 2];
                const double cx = my * hz - mz * hy, cy = mz * hx - mx * hz, cz = mx * hy - my * hx;
                const double dx_v = my * cz - mz * cy, dy_v = mz * cx - mx * cz, dz_v = mx * cy - my * cx;
                const double rx = -gamma_bar * (cx + alpha * dx_v);
                const double ry = -gamma_bar * (cy + alpha * dy_v);
                const double rz = -gamma_bar * (cz + alpha * dz_v);
                max_tq = std::max(max_tq, std::sqrt(cx * cx + cy * cy + cz * cz));
                max_rhs = std::max(max_rhs, std::sqrt(rx * rx + ry * ry + rz * rz));
                max_heff = std::max(max_heff, std::sqrt(hx * hx + hy * hy + hz * hz));
                max_hdem = std::max(max_hdem, std::sqrt(
                    hdem[3 * i + 0] * hdem[3 * i + 0] +
                    hdem[3 * i + 1] * hdem[3 * i + 1] +
                    hdem[3 * i + 2] * hdem[3 * i + 2]));
            }
            const auto &g = fp64_scalars[l];
            auto assert_rel = [](double actual, double expected, const char *label) {
                const double tol = 1.0e-12 * std::max(std::fabs(expected), 1.0e-30);
                check_close(actual, expected, tol, label);
            };
            check(g.active_cell_count == act, "v2 scalar snapshot active_cell_count mismatch");
            assert_rel(g.e_ex, ref_ex, "v2 scalar e_ex");
            assert_rel(g.e_demag, ref_dem, "v2 scalar e_demag");
            assert_rel(g.e_ext, ref_ext, "v2 scalar e_ext");
            assert_rel(g.e_ani, ref_ani, "v2 scalar e_ani");
            assert_rel(g.e_dmi, ref_dmi, "v2 scalar e_dmi");
            assert_rel(g.e_rotated_dmi, 0.0, "v2 scalar e_rotated_dmi");
            assert_rel(g.e_total, ref_ex + ref_dem + ref_ext + ref_ani + ref_dmi, "v2 scalar e_total");
            assert_rel(g.mx, smx / static_cast<double>(act), "v2 scalar mx");
            assert_rel(g.my, smy / static_cast<double>(act), "v2 scalar my");
            assert_rel(g.mz, smz / static_cast<double>(act), "v2 scalar mz");
            assert_rel(g.m_weight, static_cast<double>(act) * vol * ms, "v2 scalar m_weight");
            assert_rel(g.max_torque_apm, max_tq, "v2 scalar max_torque_apm");
            assert_rel(g.max_rhs_per_s, max_rhs, "v2 scalar max_rhs_per_s");
            assert_rel(g.max_h_eff, max_heff, "v2 scalar max_h_eff");
            assert_rel(g.max_h_demag, max_hdem, "v2 scalar max_h_demag");
        }

        // Also verify FP32 v2 scalar snapshot stays close to FP64.
        plan.precision = FULLMAG_FDM_PRECISION_SINGLE;
        fullmag_fdm_backend *h32 = fullmag_fdm_backend_create_v2(&plan);
        check(h32 != nullptr, "scalar parity v2 FP32 create_v2 returned null");
        fullmag_fdm_multilayer_layer_scalars_v1 fp32_scalars[2]{};
        check(fullmag_fdm_multilayer_snapshot_scalars_v1(h32, fp32_scalars, 2) ==
                  FULLMAG_FDM_OK,
              "scalar parity v2 FP32 snapshot failed");
        for (uint32_t l = 0; l < 2; ++l) {
            check(fp32_scalars[l].active_cell_count == fp64_scalars[l].active_cell_count,
                  "v2 FP32 active_cell_count mismatch");
            check_close(
                fp32_scalars[l].e_total,
                fp64_scalars[l].e_total,
                1.0e-4 * std::max(std::fabs(fp64_scalars[l].e_total), 1.0e-30),
                "v2 FP32 e_total parity");
            check_close(
                fp32_scalars[l].max_torque_apm,
                fp64_scalars[l].max_torque_apm,
                1.0e-4 * std::max(std::fabs(fp64_scalars[l].max_torque_apm), 1.0),
                "v2 FP32 max_torque parity");
        }
        fullmag_fdm_backend_destroy(h32);
        fullmag_fdm_backend_destroy(handle);

        // Verify post-step scalar snapshot performs zero GPU allocations even
        // when step 0 skipped snapshot_scalars (setup-only workspace invariant).
        plan.precision = FULLMAG_FDM_PRECISION_DOUBLE;
        fullmag_fdm_backend *h_step = fullmag_fdm_backend_create_v2(&plan);
        check(h_step != nullptr, "scalar post-step workspace test create_v2 returned null");
        fullmag_fdm_gpu_workspace_telemetry_v1 before_step{};
        before_step.abi_version = FULLMAG_FDM_GPU_WORKSPACE_TELEMETRY_ABI_V1;
        before_step.struct_size = sizeof(before_step);
        check(fullmag_fdm_backend_get_gpu_workspace_telemetry_v1(h_step, &before_step) ==
                  FULLMAG_FDM_OK,
              "v2 scalar post-step telemetry before step failed");
        fullmag_fdm_step_stats step_stats{};
        check(fullmag_fdm_backend_step(h_step, 1.0e-13, &step_stats) == FULLMAG_FDM_OK,
              "v2 scalar post-step integration failed");
        fullmag_fdm_multilayer_layer_scalars_v1 post_step_scalars[2]{};
        check(fullmag_fdm_multilayer_snapshot_scalars_v1(h_step, post_step_scalars, 2) ==
                  FULLMAG_FDM_OK,
              "v2 post-step scalar snapshot without step-0 snapshot failed");
        fullmag_fdm_gpu_workspace_telemetry_v1 after_snap{};
        after_snap.abi_version = FULLMAG_FDM_GPU_WORKSPACE_TELEMETRY_ABI_V1;
        after_snap.struct_size = sizeof(after_snap);
        check(fullmag_fdm_backend_get_gpu_workspace_telemetry_v1(h_step, &after_snap) ==
                  FULLMAG_FDM_OK,
              "v2 scalar post-step telemetry after snapshot failed");
        check(after_snap.total_device_allocation_count ==
                      before_step.total_device_allocation_count &&
                  after_snap.total_device_allocation_bytes ==
                      before_step.total_device_allocation_bytes &&
                  after_snap.step_device_allocation_count == 0,
              "v2 first post-step multilayer scalar snapshot must not allocate GPU memory");
        fullmag_fdm_backend_destroy(h_step);
    }

    // Part B: Single-grid region-masked stacked handle (z=0 -> region 1, z=1 -> spacer, z=2 -> region 2)
    // Includes frozen_mask coverage (all of region 1 frozen, half of region 2 frozen)
    // and setup-only GPU workspace verification across a step.
    {
        constexpr size_t total = n * 3;
        std::vector<double> m_full(3 * total, 0.0);
        std::vector<double> frozen_ref(3 * total, 0.0);
        std::vector<uint8_t> active(total, 0);
        std::vector<uint8_t> frozen(total, 0);
        std::vector<uint32_t> regions(total, 0);
        for (size_t i = 0; i < total; ++i) {
            frozen_ref[3 * i + 0] = 1.0;
        }
        for (size_t i = 0; i < n; ++i) {
            active[i] = 1;
            frozen[i] = 1; // freeze entire region 1 -> max_torque/max_rhs must be 0
            regions[i] = 1;
            m_full[3 * i + 0] = m0[3 * i + 0];
            m_full[3 * i + 1] = m0[3 * i + 1];
            m_full[3 * i + 2] = m0[3 * i + 2];
            frozen_ref[3 * i + 0] = m0[3 * i + 0];
            frozen_ref[3 * i + 1] = m0[3 * i + 1];
            frozen_ref[3 * i + 2] = m0[3 * i + 2];

            const size_t top = 2 * n + i;
            if (mask1[i]) {
                active[top] = 1;
                frozen[top] = (i % 2 == 0) ? 1 : 0; // partially freeze region 2
                regions[top] = 2;
                m_full[3 * top + 0] = m1[3 * i + 0];
                m_full[3 * top + 1] = m1[3 * i + 1];
                m_full[3 * top + 2] = m1[3 * i + 2];
                frozen_ref[3 * top + 0] = m1[3 * i + 0];
                frozen_ref[3 * top + 1] = m1[3 * i + 1];
                frozen_ref[3 * top + 2] = m1[3 * i + 2];
            }
        }
        fullmag_fdm_plan_desc splan = make_single_grid_plan(m_full.data());
        splan.grid = {nx, ny, 3, dx, dy, dz};
        splan.initial_magnetization_len = m_full.size();
        splan.active_mask = active.data();
        splan.active_mask_len = total;
        splan.frozen_mask = frozen.data();
        splan.frozen_mask_len = total;
        splan.frozen_reference_xyz = frozen_ref.data();
        splan.frozen_reference_len = frozen_ref.size();
        splan.region_mask = regions.data();
        splan.region_mask_len = total;
        splan.enable_exchange = 1;
        splan.exchange_pair_default = FULLMAG_FDM_EXCHANGE_PAIR_HARMONIC_MEAN;
        splan.enable_demag = 0;
        splan.has_external_field = 1;
        splan.external_field_am[0] = 1.2e4;
        splan.external_field_am[1] = -4.0e3;
        splan.external_field_am[2] = 2.0e3;
        splan.has_uniaxial_anisotropy = 1;
        splan.uniaxial_anisotropy_constant = 1.0e5;
        splan.anisotropy_axis[0] = 0.0;
        splan.anisotropy_axis[1] = 0.0;
        splan.anisotropy_axis[2] = 1.0;

        fullmag_fdm_backend *handle = fullmag_fdm_backend_create(&splan);
        check(handle != nullptr && fullmag_fdm_backend_last_error(handle) == nullptr,
              "stacked region-masked scalar parity create failed");
        fullmag_fdm_multilayer_layer_scalars_v1 stacked_scalars[2]{};
        check(fullmag_fdm_multilayer_snapshot_scalars_v1(handle, stacked_scalars, 2) ==
                  FULLMAG_FDM_OK,
              "stacked region-masked scalar snapshot failed");

        std::vector<double> hex(3 * total), heff(3 * total);
        check(fullmag_fdm_backend_copy_field_f64(handle, FULLMAG_FDM_OBSERVABLE_H_EX, hex.data(), hex.size()) == FULLMAG_FDM_OK &&
              fullmag_fdm_backend_copy_field_f64(handle, FULLMAG_FDM_OBSERVABLE_H_EFF, heff.data(), heff.size()) == FULLMAG_FDM_OK,
              "stacked region-masked reference field download failed");

        const double ms = splan.material.saturation_magnetisation;
        const double w = kMu0 * ms * vol;
        const double alpha = splan.material.damping;
        const double gamma_bar = splan.material.gyromagnetic_ratio / (1.0 + alpha * alpha);
        for (uint32_t r = 1; r <= 2; ++r) {
            double ref_ex = 0.0, ref_ext = 0.0, ref_ani = 0.0;
            double smx = 0.0, smy = 0.0, smz = 0.0;
            double max_tq = 0.0, max_rhs = 0.0, max_heff = 0.0;
            uint64_t act = 0;
            for (size_t i = 0; i < total; ++i) {
                if (!active[i] || regions[i] != r) continue;
                ++act;
                const double mx = m_full[3 * i + 0], my = m_full[3 * i + 1], mz = m_full[3 * i + 2];
                ref_ex += -0.5 * w * (mx * hex[3 * i + 0] + my * hex[3 * i + 1] + mz * hex[3 * i + 2]);
                ref_ext += -w * (mx * splan.external_field_am[0] + my * splan.external_field_am[1] + mz * splan.external_field_am[2]);
                ref_ani += -vol * 1.0e5 * mz * mz;
                smx += mx; smy += my; smz += mz;
                const double hx = heff[3 * i + 0], hy = heff[3 * i + 1], hz = heff[3 * i + 2];
                if (!frozen[i]) {
                    const double cx = my * hz - mz * hy, cy = mz * hx - mx * hz, cz = mx * hy - my * hx;
                    const double dx_v = my * cz - mz * cy, dy_v = mz * cx - mx * cz, dz_v = mx * cy - my * cx;
                    const double rx = -gamma_bar * (cx + alpha * dx_v);
                    const double ry = -gamma_bar * (cy + alpha * dy_v);
                    const double rz = -gamma_bar * (cz + alpha * dz_v);
                    max_tq = std::max(max_tq, std::sqrt(cx * cx + cy * cy + cz * cz));
                    max_rhs = std::max(max_rhs, std::sqrt(rx * rx + ry * ry + rz * rz));
                }
                max_heff = std::max(max_heff, std::sqrt(hx * hx + hy * hy + hz * hz));
            }
            const auto &g = stacked_scalars[r - 1];
            auto assert_rel = [](double actual, double expected, const char *label) {
                const double tol = 1.0e-12 * std::max(std::fabs(expected), 1.0e-30);
                check_close(actual, expected, tol, label);
            };
            check(g.active_cell_count == act, "stacked scalar active_cell_count mismatch");
            assert_rel(g.e_ex, ref_ex, "stacked scalar e_ex");
            assert_rel(g.e_ext, ref_ext, "stacked scalar e_ext");
            assert_rel(g.e_ani, ref_ani, "stacked scalar e_ani");
            assert_rel(g.e_total, ref_ex + ref_ext + ref_ani, "stacked scalar e_total");
            assert_rel(g.mx, smx / static_cast<double>(act), "stacked scalar mx");
            assert_rel(g.my, smy / static_cast<double>(act), "stacked scalar my");
            assert_rel(g.mz, smz / static_cast<double>(act), "stacked scalar mz");
            assert_rel(g.max_torque_apm, max_tq, "stacked scalar max_torque_apm");
            assert_rel(g.max_rhs_per_s, max_rhs, "stacked scalar max_rhs_per_s");
            assert_rel(g.max_h_eff, max_heff, "stacked scalar max_h_eff");
            if (r == 1) {
                check(g.max_torque_apm == 0.0 && g.max_rhs_per_s == 0.0 && g.max_h_eff > 0.0,
                      "all-frozen region must report zero torque/rhs while retaining nonzero max_h_eff");
            }
        }
        fullmag_fdm_backend_destroy(handle);

        // Verify stacked post-step scalar snapshot adds zero GPU allocations.
        fullmag_fdm_backend *h_stacked_step = fullmag_fdm_backend_create(&splan);
        check(h_stacked_step != nullptr && fullmag_fdm_backend_last_error(h_stacked_step) == nullptr,
              "stacked post-step workspace test create failed");
        fullmag_fdm_gpu_workspace_telemetry_v1 before_stacked{};
        before_stacked.abi_version = FULLMAG_FDM_GPU_WORKSPACE_TELEMETRY_ABI_V1;
        before_stacked.struct_size = sizeof(before_stacked);
        check(fullmag_fdm_backend_get_gpu_workspace_telemetry_v1(h_stacked_step, &before_stacked) ==
                  FULLMAG_FDM_OK,
              "stacked post-step telemetry before step failed");
        fullmag_fdm_step_stats stacked_step_stats{};
        check(fullmag_fdm_backend_step(h_stacked_step, 1.0e-13, &stacked_step_stats) == FULLMAG_FDM_OK,
              "stacked post-step integration failed");
        fullmag_fdm_multilayer_layer_scalars_v1 post_stacked[2]{};
        check(fullmag_fdm_multilayer_snapshot_scalars_v1(h_stacked_step, post_stacked, 2) ==
                  FULLMAG_FDM_OK,
              "stacked post-step scalar snapshot without step-0 snapshot failed");
        fullmag_fdm_gpu_workspace_telemetry_v1 after_stacked{};
        after_stacked.abi_version = FULLMAG_FDM_GPU_WORKSPACE_TELEMETRY_ABI_V1;
        after_stacked.struct_size = sizeof(after_stacked);
        check(fullmag_fdm_backend_get_gpu_workspace_telemetry_v1(h_stacked_step, &after_stacked) ==
                  FULLMAG_FDM_OK,
              "stacked post-step telemetry after snapshot failed");
        check(after_stacked.total_device_allocation_count ==
                      before_stacked.total_device_allocation_count &&
                  after_stacked.total_device_allocation_bytes ==
                      before_stacked.total_device_allocation_bytes &&
                  after_stacked.step_device_allocation_count == 0,
              "stacked first post-step multilayer scalar snapshot must not allocate GPU memory");
        fullmag_fdm_backend_destroy(h_stacked_step);
    }
}

} // namespace

int main() {
    invalid_plan_reports_validation_error();
    invalid_transfer_kind_reports_validation_error();
    centered_aligned_transfer_rejects_malformed_geometry();
    rotated_dmi_setter_requires_positive_boundary_aex();
    rotated_dmi_layer_setter_scopes_and_clears_channels();
    rotated_dmi_setter_rolls_back_failed_refresh();
    r2c_multilayer_demag_matches_direct_convolution_2d_and_3d();
    multilayer_integrators_reuse_endpoint_fields_and_invalidate_on_upload();
    multilayer_fp32_demag_and_integrators_match_fp64();
    multilayer_gpu_scalar_snapshot_matches_cpu_reference_v2_and_stacked();
    overflowed_single_grid_is_rejected_before_workspace_setup();
    overflowed_fft_spectrum_is_rejected_before_workspace_setup();
    overflowed_grid_is_rejected_before_workspace_setup();
    oversized_single_grid_allocation_is_rejected_by_memory_preflight();
    oversized_multilayer_allocation_is_rejected_by_memory_preflight();
    aggregate_single_grid_workspace_is_rejected_before_any_allocation();
    disabled_demag_rejects_kernel_payload_before_any_allocation();
    maximum_convolution_cell_count_reports_overflow_before_allocation();
    excessive_multilayer_allocation_count_is_rejected_before_allocation();
    synchronous_preview_reuses_setup_owned_workspace();
    centered_aligned_transfer_embeds_masks_and_pulls_native_fields();
    periodic_xy_bb_wraps_only_axes_that_span_the_common_grid();
    valid_plan_runs_heun_step_with_demag_and_exchange();
    valid_plan_runs_heun_step_without_demag();
    valid_plan_runs_fixed_step_rk23_without_demag();
    repeated_create_destroy_reclaims_cuda_workspace();
    optional_demag_workspace_is_rejected_before_any_allocation();
    aggregate_multilayer_workspace_is_rejected_before_any_allocation();
    cufft_upper_bound_is_rejected_before_any_allocation();
    push_pull_maps_are_rejected_as_part_of_the_aggregate();
    d07_batch_workspace_is_rejected_as_part_of_the_aggregate();
    single_grid_admits_the_actual_cufft_workspace();
    std::printf("multilayer create_v2 contract: PASS\n");
    return 0;
}
