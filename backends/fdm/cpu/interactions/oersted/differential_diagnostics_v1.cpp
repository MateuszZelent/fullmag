#include "oersted_internal_v1.hpp"

#include <algorithm>
#include <array>
#include <cmath>
#include <cstddef>
#include <vector>

namespace fullmag::fdm::cpu::oersted::v1::detail {
namespace {

double squared_norm(const Vector3 &value) {
    return value[0] * value[0] + value[1] * value[1] + value[2] * value[2];
}

} // namespace

DifferentialDiagnostics compute_differential_diagnostics(
    const Grid &grid,
    const std::vector<Vector3> &cell_current_density_a_per_m2,
    const std::vector<Vector3> &field_a_per_m) {
    DifferentialDiagnostics diagnostics;
    constexpr std::size_t band = 2;
    if (grid.nx <= 2U * band || grid.ny <= 2U * band || grid.nz <= 2U * band) {
        return diagnostics;
    }
    const std::size_t expected = grid.nx * grid.ny * grid.nz;
    if (cell_current_density_a_per_m2.size() != expected ||
        field_a_per_m.size() != expected) {
        return diagnostics;
    }

    const std::size_t nx = grid.nx;
    const std::size_t ny = grid.ny;
    const std::size_t nz = grid.nz;
    const std::size_t stride_y = nx;
    const std::size_t stride_z = nx * ny;
    const double inv_2dx = 0.5 / grid.dx_m;
    const double inv_2dy = 0.5 / grid.dy_m;
    const double inv_2dz = 0.5 / grid.dz_m;

    struct SliceSums {
        long double current2 = 0.0L;
        long double curl2 = 0.0L;
        long double div_current2 = 0.0L;
        long double div_field2 = 0.0L;
        long double ampere2 = 0.0L;
        std::size_t count = 0;
    };
    const std::size_t z_slices = nz - 2U * band;
    std::vector<SliceSums> slice_sums(z_slices);

#ifdef _OPENMP
#pragma omp parallel for schedule(static)
#endif
    for (std::size_t zs = 0; zs < z_slices; ++zs) {
        const std::size_t z = band + zs;
        SliceSums local{};
        for (std::size_t y = band; y + band < ny; ++y) {
            const std::size_t row_base = z * stride_z + y * stride_y;
            for (std::size_t x = band; x + band < nx; ++x) {
                const std::size_t idx = row_base + x;
                const Vector3 &jm_x = cell_current_density_a_per_m2[idx - 1U];
                const Vector3 &jp_x = cell_current_density_a_per_m2[idx + 1U];
                const Vector3 &jm_y = cell_current_density_a_per_m2[idx - stride_y];
                const Vector3 &jp_y = cell_current_density_a_per_m2[idx + stride_y];
                const Vector3 &jm_z = cell_current_density_a_per_m2[idx - stride_z];
                const Vector3 &jp_z = cell_current_density_a_per_m2[idx + stride_z];

                const Vector3 &hm_x = field_a_per_m[idx - 1U];
                const Vector3 &hp_x = field_a_per_m[idx + 1U];
                const Vector3 &hm_y = field_a_per_m[idx - stride_y];
                const Vector3 &hp_y = field_a_per_m[idx + stride_y];
                const Vector3 &hm_z = field_a_per_m[idx - stride_z];
                const Vector3 &hp_z = field_a_per_m[idx + stride_z];

                const double div_current =
                    (jp_x[0] - jm_x[0]) * inv_2dx +
                    (jp_y[1] - jm_y[1]) * inv_2dy +
                    (jp_z[2] - jm_z[2]) * inv_2dz;
                const double div_field =
                    (hp_x[0] - hm_x[0]) * inv_2dx +
                    (hp_y[1] - hm_y[1]) * inv_2dy +
                    (hp_z[2] - hm_z[2]) * inv_2dz;
                const Vector3 curl_field{
                    (hp_y[2] - hm_y[2]) * inv_2dy - (hp_z[1] - hm_z[1]) * inv_2dz,
                    (hp_z[0] - hm_z[0]) * inv_2dz - (hp_x[2] - hm_x[2]) * inv_2dx,
                    (hp_x[1] - hm_x[1]) * inv_2dx - (hp_y[0] - hm_y[0]) * inv_2dy,
                };
                const Vector3 &current = cell_current_density_a_per_m2[idx];
                const Vector3 ampere{
                    curl_field[0] - current[0],
                    curl_field[1] - current[1],
                    curl_field[2] - current[2],
                };
                local.current2 += squared_norm(current);
                local.curl2 += squared_norm(curl_field);
                local.div_current2 += div_current * div_current;
                local.div_field2 += div_field * div_field;
                local.ampere2 += squared_norm(ampere);
                ++local.count;
            }
        }
        slice_sums[zs] = local;
    }

    long double sum_current2 = 0.0L;
    long double sum_curl2 = 0.0L;
    long double sum_div_current2 = 0.0L;
    long double sum_div_field2 = 0.0L;
    long double sum_ampere2 = 0.0L;
    std::size_t count = 0;
    for (const SliceSums &slice : slice_sums) {
        sum_current2 += slice.current2;
        sum_curl2 += slice.curl2;
        sum_div_current2 += slice.div_current2;
        sum_div_field2 += slice.div_field2;
        sum_ampere2 += slice.ampere2;
        count += slice.count;
    }
    if (count == 0) {
        return diagnostics;
    }
    const long double inverse_count = 1.0L / static_cast<long double>(count);
    diagnostics.current_scale_a_per_m2 =
        std::sqrt(static_cast<double>(sum_current2 * inverse_count));
    const double curl_scale =
        std::sqrt(static_cast<double>(sum_curl2 * inverse_count));
    diagnostics.ampere_scale_a_per_m2 =
        std::max(curl_scale, diagnostics.current_scale_a_per_m2);
    diagnostics.divergence_current_rms_a_per_m3 =
        std::sqrt(static_cast<double>(sum_div_current2 * inverse_count));
    diagnostics.divergence_field_rms_a_per_m2 =
        std::sqrt(static_cast<double>(sum_div_field2 * inverse_count));
    diagnostics.curl_h_minus_j_rms_a_per_m2 =
        std::sqrt(static_cast<double>(sum_ampere2 * inverse_count));
    if (!(diagnostics.current_scale_a_per_m2 > 0.0) ||
        !(diagnostics.ampere_scale_a_per_m2 > 0.0)) {
        return diagnostics;
    }
    const double h_min = std::min({grid.dx_m, grid.dy_m, grid.dz_m});
    diagnostics.rho_div_j = diagnostics.divergence_current_rms_a_per_m3 /
                            (diagnostics.current_scale_a_per_m2 / h_min);
    diagnostics.rho_div_h = diagnostics.divergence_field_rms_a_per_m2 /
                            diagnostics.ampere_scale_a_per_m2;
    diagnostics.rho_ampere = diagnostics.curl_h_minus_j_rms_a_per_m2 /
                             diagnostics.ampere_scale_a_per_m2;
    diagnostics.available = std::isfinite(diagnostics.rho_div_j) &&
                            std::isfinite(diagnostics.rho_div_h) &&
                            std::isfinite(diagnostics.rho_ampere);
    return diagnostics;
}

} // namespace fullmag::fdm::cpu::oersted::v1::detail
