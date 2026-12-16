/*
 * curvilinear_dmi_cuda_runtime.cpp - End-to-end CUDA runtime contract for
 * FP64 curvilinear Bond-Moriya interfacial DMI (single-grid) and fail-closed
 * FP32 / degenerate-normal guards, plus T0 cut-cell inactive-neighbor isolation.
 */

#include "fullmag_fdm.h"

#include <algorithm>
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

void verify_guards_and_capability() {
    const uint64_t caps = fullmag_fdm_capability_bits_v1();
    check((caps & FULLMAG_FDM_CAPABILITY_CURVILINEAR_DMI_V1) != 0,
          "FULLMAG_FDM_CAPABILITY_CURVILINEAR_DMI_V1 must be advertised");

    constexpr uint32_t nx = 4, ny = 3, nz = 2;
    constexpr uint64_t n = nx * ny * nz;
    std::vector<double> m0(n * 3u, 0.0);
    for (uint64_t i = 0; i < n; ++i) m0[3u * i + 2u] = 1.0;

    // FP32 must fail closed
    {
        fullmag_fdm_plan_desc plan{};
        plan.grid = {nx, ny, nz, 2e-9, 2e-9, 2e-9};
        plan.material = {8.0e5, 1.3e-11, 0.02, 2.211e5};
        plan.precision = FULLMAG_FDM_PRECISION_SINGLE;
        plan.integrator = FULLMAG_FDM_INTEGRATOR_RK4;
        plan.has_interfacial_dmi = 1;
        plan.dmi_D_interfacial = 1.5e-3;
        plan.initial_magnetization_xyz = m0.data();
        plan.initial_magnetization_len = m0.size();
        plan.stats_mode = FULLMAG_FDM_STATS_FULL;
        plan.stats_stride = 1;
        fullmag_fdm_backend *h = fullmag_fdm_backend_create(&plan);
        check(h != nullptr, "FP32 handle creation failed");
        fullmag_fdm_curvilinear_dmi_desc_v1 desc{};
        desc.abi_version = FULLMAG_FDM_CURVILINEAR_DMI_ABI_V1;
        desc.struct_size = sizeof(desc);
        desc.has_uniform_normal = 1;
        desc.uniform_normal_xyz[0] = 1.0;
        check(fullmag_fdm_backend_set_curvilinear_dmi_v1(h, &desc) ==
                  FULLMAG_FDM_ERR_UNSUPPORTED,
              "FP32 curvilinear DMI must return ERR_UNSUPPORTED", h);
        const char *err = fullmag_fdm_backend_last_error(h);
        check(err != nullptr && std::strstr(err, "spatial_material_requires_fp64") != nullptr,
              "FP32 error must mention spatial_material_requires_fp64", h);
        fullmag_fdm_backend_destroy(h);
    }

    // Zero-norm uniform normal must fail closed on FP64
    {
        fullmag_fdm_plan_desc plan{};
        plan.grid = {nx, ny, nz, 2e-9, 2e-9, 2e-9};
        plan.material = {8.0e5, 1.3e-11, 0.02, 2.211e5};
        plan.precision = FULLMAG_FDM_PRECISION_DOUBLE;
        plan.integrator = FULLMAG_FDM_INTEGRATOR_RK4;
        plan.has_interfacial_dmi = 1;
        plan.dmi_D_interfacial = 1.5e-3;
        plan.initial_magnetization_xyz = m0.data();
        plan.initial_magnetization_len = m0.size();
        plan.stats_mode = FULLMAG_FDM_STATS_FULL;
        plan.stats_stride = 1;
        fullmag_fdm_backend *h = fullmag_fdm_backend_create(&plan);
        check(h != nullptr, "FP64 handle creation failed");
        fullmag_fdm_curvilinear_dmi_desc_v1 desc{};
        desc.abi_version = FULLMAG_FDM_CURVILINEAR_DMI_ABI_V1;
        desc.struct_size = sizeof(desc);
        desc.has_uniform_normal = 1;
        desc.uniform_normal_xyz[0] = 0.0;
        desc.uniform_normal_xyz[1] = 0.0;
        desc.uniform_normal_xyz[2] = 0.0;
        check(fullmag_fdm_backend_set_curvilinear_dmi_v1(h, &desc) == FULLMAG_FDM_ERR_INVALID,
              "zero-norm uniform normal must fail closed", h);
        const char *err = fullmag_fdm_backend_last_error(h);
        check(err != nullptr && std::strstr(err, "degenerate_normal_field") != nullptr,
              "zero-norm error must mention degenerate_normal_field", h);
        fullmag_fdm_backend_destroy(h);
    }
}

void verify_z_parity_and_variational_consistency() {
    constexpr uint32_t nx = 5, ny = 4, nz = 3;
    constexpr uint64_t n = nx * ny * nz;
    constexpr double dx = 2.0e-9, dy = 2.5e-9, dz = 3.0e-9;
    const double cell_vol = dx * dy * dz;
    constexpr double ms = 8.0e5;
    constexpr double d_val = 1.8e-3;

    std::vector<double> m0(n * 3u, 0.0);
    std::vector<double> dm(n * 3u, 0.0);
    std::vector<uint8_t> mask(n, 1u);
    mask[0] = 0u;
    mask[n - 1u] = 0u;
    for (uint64_t i = 0; i < n; ++i) {
        if (mask[i] == 0u) continue;
        const double f = static_cast<double>(i);
        const double mx = std::sin(0.31 * f + 0.2);
        const double my = std::cos(0.47 * f - 0.5);
        const double mz = 0.6 + 0.3 * std::sin(0.23 * f);
        const double nrm = std::sqrt(mx * mx + my * my + mz * mz);
        m0[3u * i + 0u] = mx / nrm;
        m0[3u * i + 1u] = my / nrm;
        m0[3u * i + 2u] = mz / nrm;
        dm[3u * i + 0u] = std::cos(0.61 * f + 0.1);
        dm[3u * i + 1u] = std::sin(0.37 * f - 0.4);
        dm[3u * i + 2u] = std::cos(0.53 * f + 0.7);
    }

    auto make_plan = [&](const std::vector<double> &m_init) {
        fullmag_fdm_plan_desc plan{};
        plan.grid = {nx, ny, nz, dx, dy, dz};
        plan.material = {ms, 0.0, 0.02, 2.211e5};
        plan.precision = FULLMAG_FDM_PRECISION_DOUBLE;
        plan.integrator = FULLMAG_FDM_INTEGRATOR_RK4;
        plan.enable_exchange = 0;
        plan.enable_demag = 0;
        plan.has_interfacial_dmi = 1;
        plan.dmi_D_interfacial = d_val;
        plan.initial_magnetization_xyz = m_init.data();
        plan.initial_magnetization_len = m_init.size();
        plan.active_mask = mask.data();
        plan.active_mask_len = mask.size();
        plan.stats_mode = FULLMAG_FDM_STATS_FULL;
        plan.stats_stride = 1;
        return plan;
    };

    // 1. +z Bond-Moriya parity with legacy +z kernel
    {
        auto p_leg = make_plan(m0);
        auto p_bm = make_plan(m0);
        fullmag_fdm_backend *h_leg = fullmag_fdm_backend_create(&p_leg);
        fullmag_fdm_backend *h_bm = fullmag_fdm_backend_create(&p_bm);
        check(h_leg != nullptr && h_bm != nullptr, "handle create failed");

        std::vector<double> d_vec(n * 3u, 0.0);
        for (uint64_t i = 0; i < n; ++i) d_vec[3u * i + 2u] = d_val;
        fullmag_fdm_curvilinear_dmi_desc_v1 desc{};
        desc.abi_version = FULLMAG_FDM_CURVILINEAR_DMI_ABI_V1;
        desc.struct_size = sizeof(desc);
        desc.dmi_vector_xyz = d_vec.data();
        desc.dmi_vector_len = d_vec.size();
        check(fullmag_fdm_backend_set_curvilinear_dmi_v1(h_bm, &desc) == FULLMAG_FDM_OK,
              "set_curvilinear_dmi_v1(+z) failed", h_bm);

        std::vector<double> heff_leg(n * 3u), heff_bm(n * 3u);
        check(fullmag_fdm_backend_copy_field_f64(
                  h_leg, FULLMAG_FDM_OBSERVABLE_H_EFF, heff_leg.data(), heff_leg.size()) ==
                  FULLMAG_FDM_OK,
              "copy legacy H_eff failed", h_leg);
        check(fullmag_fdm_backend_copy_field_f64(
                  h_bm, FULLMAG_FDM_OBSERVABLE_H_EFF, heff_bm.data(), heff_bm.size()) ==
                  FULLMAG_FDM_OK,
              "copy bond-moriya H_eff failed", h_bm);

        double max_h = 0.0, max_diff = 0.0;
        for (size_t i = 0; i < heff_leg.size(); ++i) {
            max_h = std::max(max_h, std::fabs(heff_leg[i]));
            max_diff = std::max(max_diff, std::fabs(heff_leg[i] - heff_bm[i]));
        }
        check(max_h > 0.0 && max_diff / max_h < 1e-13,
              "GPU Bond-Moriya +z H_eff must match legacy +z stencil");

        fullmag_fdm_step_stats s_leg{}, s_bm{};
        check(fullmag_fdm_backend_snapshot_stats(h_leg, &s_leg) == FULLMAG_FDM_OK, "snapshot stats leg", h_leg);
        check(fullmag_fdm_backend_snapshot_stats(h_bm, &s_bm) == FULLMAG_FDM_OK, "snapshot stats bm", h_bm);
        check(std::fabs(s_leg.dmi_energy_joules - s_bm.dmi_energy_joules) <=
                  1e-13 * std::max(1e-30, std::fabs(s_leg.dmi_energy_joules)),
              "GPU Bond-Moriya +z energy must match legacy +z energy");

        fullmag_fdm_backend_destroy(h_leg);
        fullmag_fdm_backend_destroy(h_bm);
    }

    // 2. Spatially varying curvilinear vector field: H = -dE/dm and EDEN_DMI parity
    {
        std::vector<double> d_vec(n * 3u, 0.0);
        for (uint64_t i = 0; i < n; ++i) {
            const double x = static_cast<double>(i % nx) - 2.0;
            const double y = static_cast<double>((i / nx) % ny) - 1.5;
            const double z = static_cast<double>(i / (nx * ny)) - 1.0;
            const double r = std::max(0.5, std::sqrt(x * x + y * y + z * z));
            const double d_i = d_val * (1.0 + 0.15 * x);
            d_vec[3u * i + 0u] = d_i * x / r;
            d_vec[3u * i + 1u] = d_i * y / r;
            d_vec[3u * i + 2u] = d_i * z / r;
        }
        auto eval_case = [&](const std::vector<double> &m_in,
                             std::vector<double> *h_out,
                             std::vector<double> *eden_out) -> double {
            auto plan = make_plan(m_in);
            fullmag_fdm_backend *h = fullmag_fdm_backend_create(&plan);
            check(h != nullptr, "FP64 curvilinear handle create failed");
            fullmag_fdm_curvilinear_dmi_desc_v1 desc{};
            desc.abi_version = FULLMAG_FDM_CURVILINEAR_DMI_ABI_V1;
            desc.struct_size = sizeof(desc);
            desc.dmi_vector_xyz = d_vec.data();
            desc.dmi_vector_len = d_vec.size();
            check(fullmag_fdm_backend_set_curvilinear_dmi_v1(h, &desc) == FULLMAG_FDM_OK,
                  "set_curvilinear_dmi_v1 failed", h);
            if (h_out != nullptr) {
                h_out->assign(n * 3u, 0.0);
                check(fullmag_fdm_backend_copy_field_f64(
                          h, FULLMAG_FDM_OBSERVABLE_H_EFF, h_out->data(), h_out->size()) ==
                          FULLMAG_FDM_OK,
                      "copy H_eff failed", h);
            }
            if (eden_out != nullptr) {
                eden_out->assign(n, 0.0);
                check(fullmag_fdm_backend_copy_scalar_field_f64(
                          h, FULLMAG_FDM_OBSERVABLE_EDEN_DMI, eden_out->data(), eden_out->size()) ==
                          FULLMAG_FDM_OK,
                      "copy EDEN_DMI failed", h);
            }
            fullmag_fdm_step_stats stats{};
            check(fullmag_fdm_backend_snapshot_stats(h, &stats) == FULLMAG_FDM_OK,
                  "snapshot_stats failed", h);
            fullmag_fdm_backend_destroy(h);
            return stats.dmi_energy_joules;
        };

        std::vector<double> h_curv, eden_dmi;
        const double e0 = eval_case(m0, &h_curv, &eden_dmi);
        double eden_sum = 0.0;
        for (double u : eden_dmi) eden_sum += u * cell_vol;
        check(std::fabs(eden_sum - e0) <= 1e-13 * std::max(1e-30, std::fabs(e0)),
              "EDEN_DMI volume sum must match scalar dmi_energy");

        const double eps = 1e-3;
        std::vector<double> m_plus(n * 3u), m_minus(n * 3u);
        for (size_t i = 0; i < m0.size(); ++i) {
            m_plus[i] = m0[i] + eps * dm[i];
            m_minus[i] = m0[i] - eps * dm[i];
        }
        const double e_plus = eval_case(m_plus, nullptr, nullptr);
        const double e_minus = eval_case(m_minus, nullptr, nullptr);
        const double fd_deriv = (e_plus - e_minus) / (2.0 * eps);

        double field_deriv = 0.0;
        for (uint64_t i = 0; i < n; ++i) {
            if (mask[i] == 0u) continue;
            const double h_dot_dm =
                h_curv[3u * i + 0u] * dm[3u * i + 0u] +
                h_curv[3u * i + 1u] * dm[3u * i + 1u] +
                h_curv[3u * i + 2u] * dm[3u * i + 2u];
            field_deriv += -kMu0 * ms * cell_vol * h_dot_dm;
        }
        const double rel_err =
            std::fabs(fd_deriv - field_deriv) / std::max(1e-30, std::fabs(fd_deriv));
        check(rel_err < 1e-9,
              "GPU curvilinear Bond-Moriya H_eff must match -dE/dm");
    }
}

} // namespace

int main() {
    verify_guards_and_capability();
    verify_z_parity_and_variational_consistency();
    std::printf("PASS: fdm_curvilinear_dmi_cuda_runtime\n");
    return 0;
}
