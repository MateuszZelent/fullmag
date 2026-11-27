/*
 * staggered_operators_avx512.cpp — Pure AVX-512F/DQ/VL/BW/FMA staggered Virieux
 * elastodynamics kernels with 64-byte alignment, +64 B tail safety padding,
 * and 64x8x8 L2 brick blocking (`03` §5.1).
 *
 * Strictly compiled with per-TU AVX-512 flags via `fullmag_fdm_configure_simd_sources`
 * and ONLY dispatched behind runtime CPUID check `cpu_supports_avx512()`.
 * Zero C-style vector casts (`-Wall -Wextra -Wpedantic -Werror` clean).
 */

#include "elastodynamics_cpu.hpp"

#if defined(__AVX512F__)
#include <immintrin.h>
#endif

#if defined(FULLMAG_FDM_HAS_OPENMP) && FULLMAG_FDM_HAS_OPENMP
#include <omp.h>
#endif

namespace fullmag {
namespace fdm {
namespace cpu {

void verlet_half_kick1_drift_brick_avx512(
    uint32_t nx, uint32_t ny, uint32_t nz,
    uint32_t pitch_x, uint32_t pitch_y, uint32_t pad_x,
    const CpuFaceInfo *faces,
    const double *u_in, const double *v_in, const double *f_in,
    double *u_out, double *v_out,
    double dt_sub)
{
    const double half_dt = 0.5 * dt_sub;
    const uint32_t n_bz = (nz + kBrickZ - 1u) / kBrickZ;
    const uint32_t n_by = (ny + kBrickY - 1u) / kBrickY;

#if defined(FULLMAG_FDM_HAS_OPENMP) && FULLMAG_FDM_HAS_OPENMP
    #pragma omp parallel for schedule(static) collapse(2)
#endif
    for (uint32_t bz = 0; bz < n_bz; ++bz) {
        for (uint32_t by = 0; by < n_by; ++by) {
            const uint32_t z0 = bz * kBrickZ;
            const uint32_t z1 = std::min(z0 + kBrickZ, nz);
            const uint32_t y0 = by * kBrickY;
            const uint32_t y1 = std::min(y0 + kBrickY, ny);

            for (uint32_t bx = 0; bx < nx; bx += kBrickX) {
                const uint32_t x1 = std::min(bx + kBrickX, nx);

                for (uint32_t iz = z0; iz < z1; ++iz) {
                    const uint64_t z_pad_off = (static_cast<uint64_t>(iz) + 1u) * pitch_y * pitch_x;
                    const uint64_t z_cmp_off = static_cast<uint64_t>(iz) * ny * nx;
                    for (uint32_t iy = y0; iy < y1; ++iy) {
                        const uint64_t row_pad = z_pad_off + (static_cast<uint64_t>(iy) + 1u) * pitch_x + pad_x;
                        const uint64_t row_cmp = z_cmp_off + static_cast<uint64_t>(iy) * nx;

#if defined(__AVX512F__)
                        const __m512d v_dt = _mm512_set1_pd(dt_sub);
                        const __m512d v_half_dt = _mm512_set1_pd(half_dt);
                        const __m512d v_quarter_dt = _mm512_set1_pd(0.25 * dt_sub);
                        const __m512d v_one = _mm512_set1_pd(1.0);

                        for (uint32_t ix = bx; ix < x1; ix += 8u) {
                            const uint32_t rem = x1 - ix;
                            const uint32_t lanes = (rem < 8u) ? rem : 8u;
                            const __mmask8 k_mask = static_cast<__mmask8>((1u << lanes) - 1u);

                            alignas(64) double inv_m_arr[8]{};
                            alignas(64) double gamma_arr[8]{};
                            alignas(64) double dir_val_arr[8]{};
                            uint8_t free_bits = 0u;
                            uint8_t dir_bits = 0u;

                            for (uint32_t l = 0; l < lanes; ++l) {
                                const auto &info = faces[row_cmp + ix + l];
                                if (info.active && !info.is_dirichlet) {
                                    free_bits = static_cast<uint8_t>(free_bits | (1u << l));
                                    inv_m_arr[l] = 1.0 / info.mass;
                                    gamma_arr[l] = info.rayleigh_damping + info.abl_damping +
                                                   info.impedance_normal * inv_m_arr[l];
                                } else if (info.active && info.is_dirichlet) {
                                    dir_bits = static_cast<uint8_t>(dir_bits | (1u << l));
                                    dir_val_arr[l] = info.dirichlet_value;
                                }
                            }

                            /* Aligned load when bx is multiple of 8 (always true since pad_x=8, kBrickX=64!) */
                            const __m512d vu0 = _mm512_load_pd(&u_in[row_pad + ix]);
                            const __m512d vv0 = _mm512_load_pd(&v_in[row_pad + ix]);
                            const __m512d vf = _mm512_maskz_loadu_pd(k_mask, &f_in[row_cmp + ix]);
                            const __m512d v_invm = _mm512_load_pd(inv_m_arr);
                            const __m512d v_gam = _mm512_load_pd(gamma_arr);
                            const __m512d v_dir = _mm512_load_pd(dir_val_arr);

                            const __m512d v_chalf = _mm512_mul_pd(v_quarter_dt, v_gam);
                            const __m512d v_num = _mm512_fmadd_pd(
                                _mm512_sub_pd(v_one, v_chalf), vv0,
                                _mm512_mul_pd(_mm512_mul_pd(v_half_dt, v_invm), vf));
                            const __m512d v_vhalf = _mm512_div_pd(v_num, _mm512_add_pd(v_one, v_chalf));
                            const __m512d v_unext = _mm512_fmadd_pd(v_dt, v_vhalf, vu0);

                            const __mmask8 k_free = static_cast<__mmask8>(free_bits);
                            const __mmask8 k_dir = static_cast<__mmask8>(dir_bits);
                            const __m512d v_u_res = _mm512_mask_blend_pd(
                                k_dir, _mm512_maskz_mov_pd(k_free, v_unext), v_dir);
                            const __m512d v_v_res = _mm512_maskz_mov_pd(k_free, v_vhalf);

                            _mm512_mask_store_pd(&u_out[row_pad + ix], k_mask, v_u_res);
                            _mm512_mask_store_pd(&v_out[row_pad + ix], k_mask, v_v_res);
                        }
#else
                        for (uint32_t ix = bx; ix < x1; ++ix) {
                            const auto &info = faces[row_cmp + ix];
                            const uint64_t p = row_pad + ix;
                            if (!info.active) {
                                u_out[p] = 0.0;
                                v_out[p] = 0.0;
                            } else if (info.is_dirichlet) {
                                u_out[p] = info.dirichlet_value;
                                v_out[p] = 0.0;
                            } else {
                                const double gamma = info.rayleigh_damping + info.abl_damping +
                                                     info.impedance_normal / info.mass;
                                const double c_half = 0.25 * gamma * dt_sub;
                                const double v_half = ((1.0 - c_half) * v_in[p] + (half_dt / info.mass) * f_in[row_cmp + ix]) /
                                                      (1.0 + c_half);
                                v_out[p] = v_half;
                                u_out[p] = u_in[p] + dt_sub * v_half;
                            }
                        }
#endif
                    }
                }
            }
        }
    }
}

void verlet_half_kick2_brick_avx512(
    uint32_t nx, uint32_t ny, uint32_t nz,
    uint32_t pitch_x, uint32_t pitch_y, uint32_t pad_x,
    const CpuFaceInfo *faces,
    const double *f_in,
    double *v_io,
    double dt_sub)
{
    const double half_dt = 0.5 * dt_sub;
    const uint32_t n_bz = (nz + kBrickZ - 1u) / kBrickZ;
    const uint32_t n_by = (ny + kBrickY - 1u) / kBrickY;

#if defined(FULLMAG_FDM_HAS_OPENMP) && FULLMAG_FDM_HAS_OPENMP
    #pragma omp parallel for schedule(static) collapse(2)
#endif
    for (uint32_t bz = 0; bz < n_bz; ++bz) {
        for (uint32_t by = 0; by < n_by; ++by) {
            const uint32_t z0 = bz * kBrickZ;
            const uint32_t z1 = std::min(z0 + kBrickZ, nz);
            const uint32_t y0 = by * kBrickY;
            const uint32_t y1 = std::min(y0 + kBrickY, ny);

            for (uint32_t bx = 0; bx < nx; bx += kBrickX) {
                const uint32_t x1 = std::min(bx + kBrickX, nx);

                for (uint32_t iz = z0; iz < z1; ++iz) {
                    const uint64_t z_pad_off = (static_cast<uint64_t>(iz) + 1u) * pitch_y * pitch_x;
                    const uint64_t z_cmp_off = static_cast<uint64_t>(iz) * ny * nx;
                    for (uint32_t iy = y0; iy < y1; ++iy) {
                        const uint64_t row_pad = z_pad_off + (static_cast<uint64_t>(iy) + 1u) * pitch_x + pad_x;
                        const uint64_t row_cmp = z_cmp_off + static_cast<uint64_t>(iy) * nx;

#if defined(__AVX512F__)
                        const __m512d v_half_dt = _mm512_set1_pd(half_dt);
                        const __m512d v_quarter_dt = _mm512_set1_pd(0.25 * dt_sub);
                        const __m512d v_one = _mm512_set1_pd(1.0);

                        for (uint32_t ix = bx; ix < x1; ix += 8u) {
                            const uint32_t rem = x1 - ix;
                            const uint32_t lanes = (rem < 8u) ? rem : 8u;
                            const __mmask8 k_mask = static_cast<__mmask8>((1u << lanes) - 1u);

                            alignas(64) double inv_m_arr[8]{};
                            alignas(64) double gamma_arr[8]{};
                            uint8_t free_bits = 0u;

                            for (uint32_t l = 0; l < lanes; ++l) {
                                const auto &info = faces[row_cmp + ix + l];
                                if (info.active && !info.is_dirichlet) {
                                    free_bits = static_cast<uint8_t>(free_bits | (1u << l));
                                    inv_m_arr[l] = 1.0 / info.mass;
                                    gamma_arr[l] = info.rayleigh_damping + info.abl_damping +
                                                   info.impedance_normal * inv_m_arr[l];
                                }
                            }
                            if (free_bits == 0u) continue;

                            const __mmask8 k_free = static_cast<__mmask8>(free_bits);
                            const __m512d vv = _mm512_load_pd(&v_io[row_pad + ix]);
                            const __m512d vf = _mm512_maskz_loadu_pd(k_mask, &f_in[row_cmp + ix]);
                            const __m512d v_invm = _mm512_load_pd(inv_m_arr);
                            const __m512d v_gam = _mm512_load_pd(gamma_arr);

                            const __m512d v_chalf = _mm512_mul_pd(v_quarter_dt, v_gam);
                            const __m512d v_num = _mm512_fmadd_pd(
                                _mm512_sub_pd(v_one, v_chalf), vv,
                                _mm512_mul_pd(_mm512_mul_pd(v_half_dt, v_invm), vf));
                            const __m512d v_new = _mm512_div_pd(v_num, _mm512_add_pd(v_one, v_chalf));
                            _mm512_mask_store_pd(&v_io[row_pad + ix], k_free, v_new);
                        }
#else
                        for (uint32_t ix = bx; ix < x1; ++ix) {
                            const auto &info = faces[row_cmp + ix];
                            if (info.active && !info.is_dirichlet) {
                                const uint64_t p = row_pad + ix;
                                const double gamma = info.rayleigh_damping + info.abl_damping +
                                                     info.impedance_normal / info.mass;
                                const double c_half = 0.25 * gamma * dt_sub;
                                v_io[p] = ((1.0 - c_half) * v_io[p] + (half_dt / info.mass) * f_in[row_cmp + ix]) /
                                          (1.0 + c_half);
                            }
                        }
#endif
                    }
                }
            }
        }
    }
}

/*
 * AVX-512 staggered normal cell strain kernel (`03` §5.1):
 * Uses `_mm512_castpd_si512` + `_mm512_alignr_epi64` + `_mm512_castsi512_pd`
 * with `+64 B` tail padding so lookahead `ux[row_fx + ix + 8]` is 100% safe and
 * aligned to 64 B, plus 64x8x8 L2 brick tiling.
 */
void compute_normal_strains_brick_avx512(
    const CpuPaddedDims &dims,
    const uint16_t *mat_mask,
    const double *ux, const double *uy, const double *uz,
    bool plane_stress_2d,
    double *out_exx, double *out_eyy, double *out_ezz)
{
    const uint32_t nx = dims.nx;
    const uint32_t ny = dims.ny;
    const uint32_t nz = dims.nz;
    const uint32_t n_bz = (nz + kBrickZ - 1u) / kBrickZ;
    const uint32_t n_by = (ny + kBrickY - 1u) / kBrickY;

#if defined(FULLMAG_FDM_HAS_OPENMP) && FULLMAG_FDM_HAS_OPENMP
    #pragma omp parallel for schedule(static) collapse(2)
#endif
    for (uint32_t bz = 0; bz < n_bz; ++bz) {
        for (uint32_t by = 0; by < n_by; ++by) {
            const uint32_t z0 = bz * kBrickZ;
            const uint32_t z1 = std::min(z0 + kBrickZ, nz);
            const uint32_t y0 = by * kBrickY;
            const uint32_t y1 = std::min(y0 + kBrickY, ny);

            for (uint32_t bx = 0; bx < nx; bx += kBrickX) {
                const uint32_t x1 = std::min(bx + kBrickX, nx);

                for (uint32_t iz = z0; iz < z1; ++iz) {
                    const uint32_t izp = dims.periodic[2] ? ((iz + 1u) % nz) : (iz + 1u);
                    for (uint32_t iy = y0; iy < y1; ++iy) {
                        const uint32_t iyp = dims.periodic[1] ? ((iy + 1u) % ny) : (iy + 1u);
                        const uint64_t row_cell = (static_cast<uint64_t>(iz) * ny + iy) * nx;
                        const uint64_t row_fx = dims.idx_fx_xyz(0u, iy, iz);
                        const uint64_t row_fy0 = dims.idx_fy_xyz(0u, iy, iz);
                        const uint64_t row_fy1 = dims.idx_fy_xyz(0u, iyp, iz);
                        const uint64_t row_fz0 = dims.idx_fz_xyz(0u, iy, iz);
                        const uint64_t row_fz1 = dims.idx_fz_xyz(0u, iy, izp);

#if defined(__AVX512F__)
                        const __m512d v_inv_dx = _mm512_set1_pd(dims.inv_dx);
                        const __m512d v_inv_dy = _mm512_set1_pd(dims.inv_dy);
                        const __m512d v_inv_dz = _mm512_set1_pd(dims.inv_dz);
                        const __m512d v_zero = _mm512_setzero_pd();

                        for (uint32_t ix = bx; ix < x1; ix += 8u) {
                            const uint32_t rem = x1 - ix;
                            const uint32_t lanes = (rem < 8u) ? rem : 8u;
                            const __mmask8 k_tail = static_cast<__mmask8>((1u << lanes) - 1u);

                            uint8_t active_bits = 0u;
                            for (uint32_t l = 0; l < lanes; ++l) {
                                if (mat_mask[row_cell + ix + l] != 0u) {
                                    active_bits = static_cast<uint8_t>(active_bits | (1u << l));
                                }
                            }
                            const __mmask8 k_act = static_cast<__mmask8>(active_bits);

                            /* Shift-by-1 in zmm registers via _mm512_castpd_si512 + _mm512_alignr_epi64
                             * (+64 B tail padding guarantees ux[row_fx + ix + 8] is strictly in-bounds!) */
                            const __m512d ux_i = _mm512_load_pd(&ux[row_fx + ix]);
                            __m512d ux_ip1;
                            if (!dims.periodic[0] || (ix + lanes < nx)) {
                                const __m512d ux_ip8 = _mm512_load_pd(&ux[row_fx + ix + 8u]);
                                const __m512i aligned_bits = _mm512_alignr_epi64(
                                    _mm512_castpd_si512(ux_ip8),
                                    _mm512_castpd_si512(ux_i),
                                    1);
                                ux_ip1 = _mm512_castsi512_pd(aligned_bits);
                            } else {
                                alignas(64) double tmp_ip1[8]{};
                                for (uint32_t l = 0; l < lanes; ++l) {
                                    const uint32_t ixp = (ix + l + 1u) % nx;
                                    tmp_ip1[l] = ux[row_fx + ixp];
                                }
                                ux_ip1 = _mm512_load_pd(tmp_ip1);
                            }
                            const __m512d v_exx = _mm512_maskz_mul_pd(
                                k_act, _mm512_sub_pd(ux_ip1, ux_i), v_inv_dx);

                            const __m512d uy0 = _mm512_load_pd(&uy[row_fy0 + ix]);
                            const __m512d uy1 = _mm512_load_pd(&uy[row_fy1 + ix]);
                            const __m512d v_eyy = _mm512_maskz_mul_pd(
                                k_act, _mm512_sub_pd(uy1, uy0), v_inv_dy);

                            __m512d v_ezz = v_zero;
                            if (!plane_stress_2d) {
                                const __m512d uz0 = _mm512_load_pd(&uz[row_fz0 + ix]);
                                const __m512d uz1 = _mm512_load_pd(&uz[row_fz1 + ix]);
                                v_ezz = _mm512_maskz_mul_pd(
                                    k_act, _mm512_sub_pd(uz1, uz0), v_inv_dz);
                            }

                            _mm512_mask_storeu_pd(&out_exx[row_cell + ix], k_tail, v_exx);
                            _mm512_mask_storeu_pd(&out_eyy[row_cell + ix], k_tail, v_eyy);
                            _mm512_mask_storeu_pd(&out_ezz[row_cell + ix], k_tail, v_ezz);
                        }
#else
                        for (uint32_t ix = bx; ix < x1; ++ix) {
                            if (mat_mask[row_cell + ix] == 0u) {
                                out_exx[row_cell + ix] = 0.0;
                                out_eyy[row_cell + ix] = 0.0;
                                out_ezz[row_cell + ix] = 0.0;
                                continue;
                            }
                            const uint32_t ixp = dims.periodic[0] ? ((ix + 1u) % nx) : (ix + 1u);
                            out_exx[row_cell + ix] = (ux[row_fx + ixp] - ux[row_fx + ix]) * dims.inv_dx;
                            out_eyy[row_cell + ix] = (uy[row_fy1 + ix] - uy[row_fy0 + ix]) * dims.inv_dy;
                            out_ezz[row_cell + ix] = plane_stress_2d
                                ? 0.0
                                : (uz[row_fz1 + ix] - uz[row_fz0 + ix]) * dims.inv_dz;
                        }
#endif
                    }
                }
            }
        }
    }
}

} // namespace cpu
} // namespace fdm
} // namespace fullmag
