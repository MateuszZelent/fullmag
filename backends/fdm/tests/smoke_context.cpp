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
#include <array>
#include <cmath>
#include <complex>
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

namespace {

constexpr double kTestPi = 3.141592653589793238462643383279502884;

double test_newell_f(double x, double y, double z) {
    const double x2 = x * x, y2 = y * y, z2 = z * z;
    const double r2 = x2 + y2 + z2;
    if (r2 < 1e-300) return 0.0;
    const double r = std::sqrt(r2);
    double result = (2.0 * x2 - y2 - z2) * r / 6.0;
    const double rxz2 = x2 + z2;
    if (rxz2 > 1e-300) {
        const double arg = 2.0 * y * (y + r) / rxz2;
        if (arg > -1.0) result += y * (z2 - x2) / 4.0 * std::log1p(arg);
    }
    const double rxy2 = x2 + y2;
    if (rxy2 > 1e-300) {
        const double arg = 2.0 * z * (z + r) / rxy2;
        if (arg > -1.0) result += z * (y2 - x2) / 4.0 * std::log1p(arg);
    }
    if (std::fabs(x) > 1e-300) {
        result -= x * y * z * std::atan(y * z / (x * r));
    }
    return result;
}

double test_newell_g(double x, double y, double z) {
    const double x2 = x * x, y2 = y * y, z2 = z * z;
    const double r2 = x2 + y2 + z2;
    if (r2 < 1e-300) return 0.0;
    const double r = std::sqrt(r2);
    double result = -x * y * r / 3.0;
    const double rxy2 = x2 + y2;
    if (rxy2 > 1e-300) {
        const double arg = 2.0 * z * (z + r) / rxy2;
        if (arg > -1.0) result += x * y * z * std::log1p(arg) / 2.0;
    }
    const double ryz2 = y2 + z2;
    if (ryz2 > 1e-300) {
        const double arg = 2.0 * x * (x + r) / ryz2;
        if (arg > -1.0) result += y * (3.0 * z2 - y2) * std::log1p(arg) / 12.0;
    }
    const double rxz2 = x2 + z2;
    if (rxz2 > 1e-300) {
        const double arg = 2.0 * y * (y + r) / rxz2;
        if (arg > -1.0) result += x * (3.0 * z2 - x2) * std::log1p(arg) / 12.0;
    }
    if (std::fabs(z) > 1e-300) result -= z2 * z / 6.0 * std::atan(x * y / (z * r));
    if (std::fabs(y) > 1e-300) result -= y2 * z / 2.0 * std::atan(x * z / (y * r));
    if (std::fabs(x) > 1e-300) result -= x2 * z / 2.0 * std::atan(y * z / (x * r));
    return result;
}

struct TestNewellSpectra {
    uint32_t px = 0;
    uint32_t py = 0;
    uint32_t pz = 0;
    std::array<std::vector<double>, 6> comp;
};

void dft_3d_real_to_interleaved(
    const std::vector<double> &in,
    uint32_t px, uint32_t py, uint32_t pz,
    std::vector<double> &out_interleaved)
{
    const size_t total = static_cast<size_t>(px) * py * pz;
    std::vector<std::complex<double>> buf(total);
    for (size_t i = 0; i < total; ++i) buf[i] = {in[i], 0.0};

    // 1D DFT along X
    std::vector<std::complex<double>> tmp_x(px);
    for (uint32_t z = 0; z < pz; ++z) {
        for (uint32_t y = 0; y < py; ++y) {
            const size_t row = (static_cast<size_t>(z) * py + y) * px;
            for (uint32_t kx = 0; kx < px; ++kx) {
                std::complex<double> s(0.0, 0.0);
                for (uint32_t x = 0; x < px; ++x) {
                    const double ang = -2.0 * kTestPi * static_cast<double>(kx * x) / px;
                    s += buf[row + x] * std::complex<double>(std::cos(ang), std::sin(ang));
                }
                tmp_x[kx] = s;
            }
            for (uint32_t kx = 0; kx < px; ++kx) buf[row + kx] = tmp_x[kx];
        }
    }
    // 1D DFT along Y
    std::vector<std::complex<double>> tmp_y(py);
    for (uint32_t z = 0; z < pz; ++z) {
        for (uint32_t x = 0; x < px; ++x) {
            for (uint32_t ky = 0; ky < py; ++ky) {
                std::complex<double> s(0.0, 0.0);
                for (uint32_t y = 0; y < py; ++y) {
                    const double ang = -2.0 * kTestPi * static_cast<double>(ky * y) / py;
                    s += buf[(static_cast<size_t>(z) * py + y) * px + x]
                        * std::complex<double>(std::cos(ang), std::sin(ang));
                }
                tmp_y[ky] = s;
            }
            for (uint32_t ky = 0; ky < py; ++ky) {
                buf[(static_cast<size_t>(z) * py + ky) * px + x] = tmp_y[ky];
            }
        }
    }
    // 1D DFT along Z
    if (pz > 1) {
        std::vector<std::complex<double>> tmp_z(pz);
        for (uint32_t y = 0; y < py; ++y) {
            for (uint32_t x = 0; x < px; ++x) {
                for (uint32_t kz = 0; kz < pz; ++kz) {
                    std::complex<double> s(0.0, 0.0);
                    for (uint32_t z = 0; z < pz; ++z) {
                        const double ang = -2.0 * kTestPi * static_cast<double>(kz * z) / pz;
                        s += buf[(static_cast<size_t>(z) * py + y) * px + x]
                            * std::complex<double>(std::cos(ang), std::sin(ang));
                    }
                    tmp_z[kz] = s;
                }
                for (uint32_t kz = 0; kz < pz; ++kz) {
                    buf[(static_cast<size_t>(kz) * py + y) * px + x] = tmp_z[kz];
                }
            }
        }
    }

    out_interleaved.resize(total * 2);
    for (size_t i = 0; i < total; ++i) {
        out_interleaved[2 * i] = buf[i].real();
        out_interleaved[2 * i + 1] = buf[i].imag();
    }
}

TestNewellSpectra build_test_newell_spectra(
    uint32_t nx, uint32_t ny, uint32_t nz,
    double dx, double dy, double dz)
{
    TestNewellSpectra spec;
    spec.px = 2 * nx;
    spec.py = 2 * ny;
    spec.pz = (nz == 1) ? 1 : (2 * nz);
    const size_t padded = static_cast<size_t>(spec.px) * spec.py * spec.pz;
    std::array<std::vector<double>, 6> real_n;
    for (int c = 0; c < 6; ++c) real_n[c].assign(padded, 0.0);

    const uint32_t fsx = nx + 2, fsy = ny + 2, fsz = nz + 2;
    std::vector<double> fg(static_cast<size_t>(fsx) * fsy * fsz * 6, 0.0);
    auto fg_at = [&](int comp, int a, int b, int c) -> double {
        const size_t flat = (static_cast<size_t>(c) * fsy + b) * fsx + a;
        return fg[flat * 6 + comp];
    };
    for (uint32_t k = 0; k < fsz; ++k) {
        for (uint32_t j = 0; j < fsy; ++j) {
            for (uint32_t i = 0; i < fsx; ++i) {
                const double x = (static_cast<int>(i) - 1) * dx;
                const double y = (static_cast<int>(j) - 1) * dy;
                const double z = (static_cast<int>(k) - 1) * dz;
                const size_t base = ((static_cast<size_t>(k) * fsy + j) * fsx + i) * 6;
                fg[base + 0] = test_newell_f(x, y, z);
                fg[base + 1] = test_newell_f(y, x, z);
                fg[base + 2] = test_newell_f(z, y, x);
                fg[base + 3] = test_newell_g(x, y, z);
                fg[base + 4] = test_newell_g(x, z, y);
                fg[base + 5] = test_newell_g(y, z, x);
            }
        }
    }
    auto stencil = [&](int comp, int ci, int cj, int ck) -> double {
        ci += 1; cj += 1; ck += 1;
        const double v =
            8.0 * fg_at(comp, ci, cj, ck)
            - 4.0 * (fg_at(comp, ci + 1, cj, ck) + fg_at(comp, ci - 1, cj, ck)
                   + fg_at(comp, ci, cj + 1, ck) + fg_at(comp, ci, cj - 1, ck)
                   + fg_at(comp, ci, cj, ck + 1) + fg_at(comp, ci, cj, ck - 1))
            + 2.0 * (fg_at(comp, ci - 1, cj - 1, ck) + fg_at(comp, ci - 1, cj + 1, ck)
                   + fg_at(comp, ci + 1, cj - 1, ck) + fg_at(comp, ci + 1, cj + 1, ck)
                   + fg_at(comp, ci - 1, cj, ck - 1) + fg_at(comp, ci - 1, cj, ck + 1)
                   + fg_at(comp, ci + 1, cj, ck - 1) + fg_at(comp, ci + 1, cj, ck + 1)
                   + fg_at(comp, ci, cj - 1, ck - 1) + fg_at(comp, ci, cj - 1, ck + 1)
                   + fg_at(comp, ci, cj + 1, ck - 1) + fg_at(comp, ci, cj + 1, ck + 1))
            - (fg_at(comp, ci - 1, cj - 1, ck - 1) + fg_at(comp, ci - 1, cj - 1, ck + 1)
             + fg_at(comp, ci - 1, cj + 1, ck - 1) + fg_at(comp, ci + 1, cj - 1, ck - 1)
             + fg_at(comp, ci - 1, cj + 1, ck + 1) + fg_at(comp, ci + 1, cj - 1, ck + 1)
             + fg_at(comp, ci + 1, cj + 1, ck - 1) + fg_at(comp, ci + 1, cj + 1, ck + 1));
        return v / (4.0 * kTestPi * dx * dy * dz);
    };

    for (uint32_t k = 0; k < nz; ++k) {
        for (uint32_t j = 0; j < ny; ++j) {
            for (uint32_t i = 0; i < nx; ++i) {
                const double nxx = stencil(0, i, j, k);
                const double nyy = stencil(1, i, j, k);
                const double nzz = stencil(2, i, j, k);
                const double nxy = stencil(3, i, j, k);
                const double nxz = stencil(4, i, j, k);
                const double nyz = stencil(5, i, j, k);
                int xs[2] = {static_cast<int>(i), static_cast<int>(spec.px - i)};
                int ys[2] = {static_cast<int>(j), static_cast<int>(spec.py - j)};
                int zs[2] = {static_cast<int>(k), static_cast<int>(spec.pz - k)};
                double sxa[2] = {1.0, -1.0}, sya[2] = {1.0, -1.0}, sza[2] = {1.0, -1.0};
                int nxs = (i == 0) ? 1 : 2;
                int nys = (j == 0) ? 1 : 2;
                int nzs = (k == 0) ? 1 : 2;
                for (int xi = 0; xi < nxs; ++xi) {
                    for (int yi = 0; yi < nys; ++yi) {
                        for (int zi = 0; zi < nzs; ++zi) {
                            if (xs[xi] < 0 || xs[xi] >= static_cast<int>(spec.px) ||
                                ys[yi] < 0 || ys[yi] >= static_cast<int>(spec.py) ||
                                zs[zi] < 0 || zs[zi] >= static_cast<int>(spec.pz)) {
                                continue;
                            }
                            const size_t p = (static_cast<size_t>(zs[zi]) * spec.py + ys[yi]) * spec.px + xs[xi];
                            real_n[0][p] = nxx;
                            real_n[1][p] = nyy;
                            real_n[2][p] = nzz;
                            real_n[3][p] = nxy * sxa[xi] * sya[yi];
                            real_n[4][p] = nxz * sxa[xi] * sza[zi];
                            real_n[5][p] = nyz * sya[yi] * sza[zi];
                        }
                    }
                }
            }
        }
    }
    for (int c = 0; c < 6; ++c) {
        dft_3d_real_to_interleaved(real_n[c], spec.px, spec.py, spec.pz, spec.comp[c]);
    }
    return spec;
}

} // namespace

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

    // 10. Active magnetic Z-slab demag (pz = 2*nz_span) parity vs full-grid Newell
    //     + lazy on-demand full-grid h_demag_visual / H_eff reconstruction.
    {
        const uint32_t sx = 4, sy = 4, sz = 7;
        const uint64_t scells = static_cast<uint64_t>(sx) * sy * sz;
        const double dx = 2e-9, dy = 2e-9, dz = 1e-9;

        std::vector<double> m_slab(scells * 3, 0.0);
        std::vector<uint8_t> mask_slab(scells, 0u);
        std::vector<double> ms_slab(scells, 0.0);
        for (uint32_t z = 5; z <= 6; ++z) {
            for (uint32_t y = 0; y < sy; ++y) {
                for (uint32_t x = 0; x < sx; ++x) {
                    const uint64_t idx = (static_cast<uint64_t>(z) * sy + y) * sx + x;
                    mask_slab[idx] = 1u;
                    ms_slab[idx] = 9.0e5 + 1.0e5 * static_cast<double>((x + y + z) % 3);
                    const double vx = 0.3 + 0.15 * static_cast<double>(x);
                    const double vy = -0.2 + 0.12 * static_cast<double>(y) + 0.1 * static_cast<double>(z - 5);
                    const double vz = 0.85 - 0.07 * static_cast<double>(x + y);
                    const double norm = std::sqrt(vx * vx + vy * vy + vz * vz);
                    m_slab[3 * idx + 0] = vx / norm;
                    m_slab[3 * idx + 1] = vy / norm;
                    m_slab[3 * idx + 2] = vz / norm;
                }
            }
        }

        const TestNewellSpectra full_spec = build_test_newell_spectra(sx, sy, sz, dx, dy, dz);
        const TestNewellSpectra slab_spec = build_test_newell_spectra(sx, sy, 2, dx, dy, dz);

        auto make_slab_plan = [&](const TestNewellSpectra &spec, fullmag_fdm_precision prec) {
            fullmag_fdm_plan_desc p = {};
            p.grid.nx = sx; p.grid.ny = sy; p.grid.nz = sz;
            p.grid.dx = dx; p.grid.dy = dy; p.grid.dz = dz;
            p.material.saturation_magnetisation = 1.0e6;
            p.material.exchange_stiffness = 1.5e-11;
            p.material.damping = 0.02;
            p.material.gyromagnetic_ratio = 2.211e5;
            p.precision = prec;
            p.integrator = FULLMAG_FDM_INTEGRATOR_RK4;
            p.enable_exchange = 1;
            p.enable_demag = 1;
            p.stats_mode = FULLMAG_FDM_STATS_FULL;
            p.initial_magnetization_xyz = m_slab.data();
            p.initial_magnetization_len = scells * 3;
            p.active_mask = mask_slab.data();
            p.active_mask_len = scells;
            p.ms_field = ms_slab.data();
            p.ms_field_len = scells;
            p.demag_kernel_xx_spectrum = spec.comp[0].data();
            p.demag_kernel_yy_spectrum = spec.comp[1].data();
            p.demag_kernel_zz_spectrum = spec.comp[2].data();
            p.demag_kernel_xy_spectrum = spec.comp[3].data();
            p.demag_kernel_xz_spectrum = spec.comp[4].data();
            p.demag_kernel_yz_spectrum = spec.comp[5].data();
            p.demag_kernel_spectrum_len = spec.comp[0].size();
            p.demag_fft_nx = spec.px;
            p.demag_fft_ny = spec.py;
            p.demag_fft_nz = spec.pz;
            return p;
        };

        fullmag_fdm_plan_desc plan_full = make_slab_plan(full_spec, FULLMAG_FDM_PRECISION_DOUBLE);
        fullmag_fdm_plan_desc plan_slab = make_slab_plan(slab_spec, FULLMAG_FDM_PRECISION_DOUBLE);
        fullmag_fdm_backend *h_full = fullmag_fdm_backend_create(&plan_full);
        fullmag_fdm_backend *h_slab = fullmag_fdm_backend_create(&plan_slab);
        check(h_full != nullptr && fullmag_fdm_backend_last_error(h_full) == nullptr,
              "full 7-layer demag handle create failed");
        check(h_slab != nullptr && fullmag_fdm_backend_last_error(h_slab) == nullptr,
              "slab 2-layer demag handle create failed");

        fullmag_fdm_step_stats st_full = {}, st_slab = {};
        check(fullmag_fdm_backend_snapshot_stats(h_full, &st_full) == FULLMAG_FDM_OK,
              "full snapshot_stats failed");
        check(fullmag_fdm_backend_snapshot_stats(h_slab, &st_slab) == FULLMAG_FDM_OK,
              "slab snapshot_stats failed");
        check(std::fabs(st_full.demag_energy_joules) > 0.0,
              "full E_demag must be nonzero");
        const double rel_e_demag =
            std::fabs(st_full.demag_energy_joules - st_slab.demag_energy_joules)
            / std::fabs(st_full.demag_energy_joules);
        const double rel_max_hd =
            std::fabs(st_full.max_demag_field_amplitude - st_slab.max_demag_field_amplitude)
            / std::fabs(st_full.max_demag_field_amplitude);
        std::printf("Opt3 Z-slab demag parity: rel_E_demag=%.2e rel_max_Hdemag=%.2e\n",
                    rel_e_demag, rel_max_hd);
        check(rel_e_demag < 1e-13, "Z-slab E_demag must match full-grid Newell to <1e-13");
        check(rel_max_hd < 1e-13, "Z-slab max_H_demag must match full-grid Newell to <1e-13");

        // Advance one RK4 step on both and verify exact m parity.
        check(fullmag_fdm_backend_step(h_full, 8e-14, &st_full) == FULLMAG_FDM_OK,
              "full RK4 step failed");
        check(fullmag_fdm_backend_step(h_slab, 8e-14, &st_slab) == FULLMAG_FDM_OK,
              "slab RK4 step failed");
        std::vector<double> m_full_after(scells * 3, 0.0);
        std::vector<double> m_slab_after(scells * 3, 0.0);
        check(fullmag_fdm_backend_copy_field_f64(
                  h_full, FULLMAG_FDM_OBSERVABLE_M, m_full_after.data(), scells * 3) == FULLMAG_FDM_OK,
              "copy full M after RK4 failed");
        check(fullmag_fdm_backend_copy_field_f64(
                  h_slab, FULLMAG_FDM_OBSERVABLE_M, m_slab_after.data(), scells * 3) == FULLMAG_FDM_OK,
              "copy slab M after RK4 failed");
        double max_m_diff = 0.0;
        for (size_t i = 0; i < scells * 3; ++i) {
            max_m_diff = std::max(max_m_diff, std::fabs(m_full_after[i] - m_slab_after[i]));
        }
        std::printf("Opt3 Z-slab RK4 m parity: max_diff=%.2e\n", max_m_diff);
        check(max_m_diff < 1e-13, "Z-slab RK4 magnetization must match full-grid to <1e-13");

        // Lazy full-grid h_demag_visual reconstruction must match on ALL 7 planes including z=0..4!
        std::vector<double> hd_full(scells * 3, 0.0), hd_slab(scells * 3, 0.0);
        check(fullmag_fdm_backend_copy_field_f64(
                  h_full, FULLMAG_FDM_OBSERVABLE_H_DEMAG, hd_full.data(), scells * 3) == FULLMAG_FDM_OK,
              "copy full H_DEMAG failed");
        check(fullmag_fdm_backend_copy_field_f64(
                  h_slab, FULLMAG_FDM_OBSERVABLE_H_DEMAG, hd_slab.data(), scells * 3) == FULLMAG_FDM_OK,
              "copy slab lazy full-grid H_DEMAG failed");
        double max_hd_ref = 0.0, max_hd_diff = 0.0, max_nonmag_stray = 0.0;
        const uint64_t nonmag_cells = static_cast<uint64_t>(sx) * sy * 5;
        for (size_t i = 0; i < scells * 3; ++i) {
            max_hd_ref = std::max(max_hd_ref, std::fabs(hd_full[i]));
            max_hd_diff = std::max(max_hd_diff, std::fabs(hd_full[i] - hd_slab[i]));
            if (i < nonmag_cells * 3) {
                max_nonmag_stray = std::max(max_nonmag_stray, std::fabs(hd_slab[i]));
            }
        }
        std::printf("Opt3 lazy full-grid H_DEMAG visual parity: rel=%.2e nonmag_stray=%.2e\n",
                    max_hd_diff / max_hd_ref, max_nonmag_stray);
        check(max_nonmag_stray > 1e2,
              "lazy full-grid H_DEMAG visual must reconstruct nonzero stray field on non-magnetic z=0..4");
        check(max_hd_diff / max_hd_ref < 1e-13,
              "lazy full-grid H_DEMAG visual must match full-grid Newell on all 7 planes to <1e-13");

        // Visual H_eff must also match on all 7 planes.
        std::vector<double> heff_full(scells * 3, 0.0), heff_slab(scells * 3, 0.0);
        check(fullmag_fdm_backend_copy_field_f64(
                  h_full, FULLMAG_FDM_OBSERVABLE_H_EFF, heff_full.data(), scells * 3) == FULLMAG_FDM_OK,
              "copy full H_EFF failed");
        check(fullmag_fdm_backend_copy_field_f64(
                  h_slab, FULLMAG_FDM_OBSERVABLE_H_EFF, heff_slab.data(), scells * 3) == FULLMAG_FDM_OK,
              "copy slab H_EFF failed");
        double max_heff_ref = 0.0, max_heff_diff = 0.0;
        for (size_t i = 0; i < scells * 3; ++i) {
            max_heff_ref = std::max(max_heff_ref, std::fabs(heff_full[i]));
            max_heff_diff = std::max(max_heff_diff, std::fabs(heff_full[i] - heff_slab[i]));
        }
        std::printf("Opt3 lazy full-grid H_EFF visual parity: rel=%.2e\n",
                    max_heff_diff / max_heff_ref);
        check(max_heff_diff / max_heff_ref < 1e-13,
              "Z-slab visual H_EFF must match full-grid on all 7 planes to <1e-13");

        // On-demand lazy visual reconstruction must NOT mutate setup-only GPU
        // workspace allocation or cuFFT plan counters.
        fullmag_fdm_gpu_workspace_telemetry_v1 ws_slab = {};
        ws_slab.abi_version = FULLMAG_FDM_GPU_WORKSPACE_TELEMETRY_ABI_V1;
        ws_slab.struct_size = sizeof(ws_slab);
        check(fullmag_fdm_backend_get_gpu_workspace_telemetry_v1(h_slab, &ws_slab) == FULLMAG_FDM_OK,
              "get_gpu_workspace_telemetry_v1 on slab handle failed");
        check(ws_slab.accounting_valid == 1 && ws_slab.setup_complete == 1,
              "slab workspace accounting must remain valid after lazy visual H_DEMAG/H_EFF");
        check(ws_slab.total_device_allocation_count == ws_slab.setup_device_allocation_count &&
              ws_slab.total_device_allocation_bytes == ws_slab.setup_device_allocation_bytes &&
              ws_slab.total_fft_plan_creation_count == ws_slab.setup_fft_plan_creation_count &&
              ws_slab.step_device_allocation_count == 0 &&
              ws_slab.step_device_allocation_bytes == 0 &&
              ws_slab.step_fft_plan_creation_count == 0,
              "lazy visual H_DEMAG/H_EFF must preserve setup-only GPU workspace counter invariants");

        // 11. GPU moment-weighted average magnetization reduction parity (FP64 & FP32).
        double cpu_avg[3] = {0.0, 0.0, 0.0};
        double cpu_w = 0.0;
        for (uint64_t i = 0; i < scells; ++i) {
            if (mask_slab[i] == 0) continue;
            const double w = ms_slab[i];
            if (!std::isfinite(w) || w <= 0.0) continue;
            cpu_avg[0] += w * m_slab_after[3 * i + 0];
            cpu_avg[1] += w * m_slab_after[3 * i + 1];
            cpu_avg[2] += w * m_slab_after[3 * i + 2];
            cpu_w += w;
        }
        cpu_avg[0] /= cpu_w; cpu_avg[1] /= cpu_w; cpu_avg[2] /= cpu_w;

        double gpu_avg_f64[3] = {0.0, 0.0, 0.0};
        check(fullmag_fdm_backend_average_magnetization_f64(h_slab, gpu_avg_f64) == FULLMAG_FDM_OK,
              "average_magnetization_f64 (FP64) failed");
        const double avg_err_f64 = std::max({
            std::fabs(gpu_avg_f64[0] - cpu_avg[0]),
            std::fabs(gpu_avg_f64[1] - cpu_avg[1]),
            std::fabs(gpu_avg_f64[2] - cpu_avg[2]),
        });
        std::printf("Opt3 GPU <m> parity (FP64): max_diff=%.2e\n", avg_err_f64);
        check(avg_err_f64 < 1e-14, "GPU FP64 <m> must match CPU moment-weighted <m> to <1e-14");

        // Also check FP32 average magnetization & FP32 slab demag creation/step.
        fullmag_fdm_plan_desc plan_slab_f32 = make_slab_plan(slab_spec, FULLMAG_FDM_PRECISION_SINGLE);
        fullmag_fdm_backend *h_slab_f32 = fullmag_fdm_backend_create(&plan_slab_f32);
        check(h_slab_f32 != nullptr && fullmag_fdm_backend_last_error(h_slab_f32) == nullptr,
              "FP32 slab demag handle create failed");
        double cpu_avg_init[3] = {0.0, 0.0, 0.0};
        double cpu_w_init = 0.0;
        for (uint64_t i = 0; i < scells; ++i) {
            if (mask_slab[i] == 0) continue;
            const double w = ms_slab[i];
            cpu_avg_init[0] += w * m_slab[3 * i + 0];
            cpu_avg_init[1] += w * m_slab[3 * i + 1];
            cpu_avg_init[2] += w * m_slab[3 * i + 2];
            cpu_w_init += w;
        }
        cpu_avg_init[0] /= cpu_w_init; cpu_avg_init[1] /= cpu_w_init; cpu_avg_init[2] /= cpu_w_init;
        double gpu_avg_f32[3] = {0.0, 0.0, 0.0};
        check(fullmag_fdm_backend_average_magnetization_f64(h_slab_f32, gpu_avg_f32) == FULLMAG_FDM_OK,
              "average_magnetization_f64 (FP32) failed");
        const double avg_err_f32 = std::max({
            std::fabs(gpu_avg_f32[0] - cpu_avg_init[0]),
            std::fabs(gpu_avg_f32[1] - cpu_avg_init[1]),
            std::fabs(gpu_avg_f32[2] - cpu_avg_init[2]),
        });
        std::printf("Opt3 GPU <m> parity (FP32): max_diff=%.2e\n", avg_err_f32);
        check(avg_err_f32 < 1e-6, "GPU FP32 <m> must match CPU moment-weighted <m> to <1e-6");

        fullmag_fdm_backend_destroy(h_slab_f32);
        fullmag_fdm_backend_destroy(h_slab);
        fullmag_fdm_backend_destroy(h_full);
    }

    // 12. Destroy
    fullmag_fdm_backend_destroy(handle);
    std::printf("Handle destroyed OK\n");

    std::printf("=== PASS ===\n");
    return 0;
}
