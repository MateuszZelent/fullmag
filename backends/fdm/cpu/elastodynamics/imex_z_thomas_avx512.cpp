/*
 * imex_z_thomas_avx512.cpp — 8-column vectorized AVX-512 scalar Thomas &
 * Sherman-Morrison cyclic-Thomas vertical solvers along z (`03` §5.1).
 *
 * Each CPU core solves 8 contiguous x-columns simultaneously in `__m512d`
 * registers (`8/8` FP64 lanes, zero transpose!), guarded strictly behind
 * runtime CPUID check `cpu_supports_avx512()`.
 */

#include "elastodynamics_cpu.hpp"

#include <algorithm>
#include <cmath>
#include <cstring>

#if defined(__AVX512F__)
#include <immintrin.h>
#endif

#if defined(FULLMAG_FDM_HAS_OPENMP) && FULLMAG_FDM_HAS_OPENMP
#include <omp.h>
#endif

namespace fullmag {
namespace fdm {
namespace cpu {

void imex_z_solve_tridiag_8cols_avx512(
    uint32_t dim_x, uint32_t dim_y, uint32_t col_len,
    const CpuFaceInfo *faces,
    const double *k_diag, const double *k_off,
    const double *c_diag, const double *c_off,
    double dt,
    const double *rhs_compact,
    double *sol_compact,
    double *thread_scratch,
    size_t thread_stride)
{
    if (col_len == 0u || dim_x == 0u || dim_y == 0u || thread_scratch == nullptr) return;
    const uint64_t plane_stride = static_cast<uint64_t>(dim_x) * dim_y;
    const double half_dt = 0.5 * dt;
    const double half_dt2 = 0.5 * dt * dt;
    const size_t chunk = static_cast<size_t>(col_len) * 8u;

#if defined(FULLMAG_FDM_HAS_OPENMP) && FULLMAG_FDM_HAS_OPENMP
    #pragma omp parallel for schedule(static)
#endif
    for (uint32_t iy = 0; iy < dim_y; ++iy) {
#if defined(FULLMAG_FDM_HAS_OPENMP) && FULLMAG_FDM_HAS_OPENMP
        const int tid = omp_get_thread_num();
#else
        const int tid = 0;
#endif
        double *tbuf = thread_scratch + static_cast<size_t>(tid) * thread_stride;
        double *c_prime = tbuf;
        double *d_prime = c_prime + chunk;
        double *off_buf = d_prime + chunk;

        for (uint32_t ix0 = 0; ix0 < dim_x; ix0 += 8u) {
            const uint32_t lanes = std::min(8u, dim_x - ix0);
#if defined(__AVX512F__)
            const __m512d v_one = _mm512_set1_pd(1.0);
            const __m512d v_zero = _mm512_setzero_pd();
            const __m512d v_eps = _mm512_set1_pd(1.0e-300);

            alignas(64) double d_row[8]{};
            alignas(64) double o_row[8]{};
            alignas(64) double r_row[8]{};

            /* Forward elimination across 8 x-columns in lockstep */
            for (uint32_t iz = 0; iz < col_len; ++iz) {
                const uint64_t z_off = static_cast<uint64_t>(iz) * plane_stride +
                                       static_cast<uint64_t>(iy) * dim_x + ix0;
                for (uint32_t l = 0; l < 8u; ++l) {
                    if (l < lanes) {
                        const uint64_t col = static_cast<uint64_t>(iy) * dim_x + (ix0 + l);
                        const uint64_t cb = col * col_len + iz;
                        const auto &info = faces[z_off + l];
                        if (!info.active || info.is_dirichlet) {
                            d_row[l] = 1.0;
                            r_row[l] = 0.0;
                        } else {
                            const double gamma = info.rayleigh_damping + info.abl_damping +
                                                 info.impedance_normal / info.mass;
                            d_row[l] = info.mass * (1.0 + half_dt * gamma) +
                                       half_dt * c_diag[cb] + half_dt2 * k_diag[cb];
                            r_row[l] = rhs_compact[z_off + l];
                        }
                        o_row[l] = half_dt * c_off[cb] + half_dt2 * k_off[cb];
                    } else {
                        d_row[l] = 1.0;
                        o_row[l] = 0.0;
                        r_row[l] = 0.0;
                    }
                }
                const __m512d v_diag = _mm512_load_pd(d_row);
                const __m512d v_off = _mm512_load_pd(o_row);
                const __m512d v_rhs = _mm512_load_pd(r_row);
                _mm512_storeu_pd(&off_buf[static_cast<size_t>(iz) * 8u], v_off);

                if (iz == 0u) {
                    const __m512d v_abs = _mm512_andnot_pd(_mm512_set1_pd(-0.0), v_diag);
                    const __mmask8 k_nz = _mm512_cmp_pd_mask(v_abs, v_eps, _CMP_GT_OQ);
                    const __m512d v_inv = _mm512_maskz_div_pd(k_nz, v_one, v_diag);
                    const __m512d v_cp = (col_len > 1u) ? _mm512_mul_pd(v_off, v_inv) : v_zero;
                    const __m512d v_dp = _mm512_mul_pd(v_rhs, v_inv);
                    _mm512_storeu_pd(&c_prime[0], v_cp);
                    _mm512_storeu_pd(&d_prime[0], v_dp);
                } else {
                    const __m512d v_ai = _mm512_loadu_pd(&off_buf[static_cast<size_t>(iz - 1u) * 8u]);
                    const __m512d v_cp_prev = _mm512_loadu_pd(&c_prime[static_cast<size_t>(iz - 1u) * 8u]);
                    const __m512d v_dp_prev = _mm512_loadu_pd(&d_prime[static_cast<size_t>(iz - 1u) * 8u]);
                    const __m512d v_m = _mm512_fnmadd_pd(v_ai, v_cp_prev, v_diag);
                    const __m512d v_abs = _mm512_andnot_pd(_mm512_set1_pd(-0.0), v_m);
                    const __mmask8 k_nz = _mm512_cmp_pd_mask(v_abs, v_eps, _CMP_GT_OQ);
                    const __m512d v_inv = _mm512_maskz_div_pd(k_nz, v_one, v_m);
                    const __m512d v_cp = (iz + 1u < col_len) ? _mm512_mul_pd(v_off, v_inv) : v_zero;
                    const __m512d v_dp = _mm512_mul_pd(_mm512_fnmadd_pd(v_ai, v_dp_prev, v_rhs), v_inv);
                    _mm512_storeu_pd(&c_prime[static_cast<size_t>(iz) * 8u], v_cp);
                    _mm512_storeu_pd(&d_prime[static_cast<size_t>(iz) * 8u], v_dp);
                }
            }

            /* Back substitution across all 8 x-columns simultaneously */
            const __mmask8 k_tail = static_cast<__mmask8>((1u << lanes) - 1u);
            __m512d v_next = _mm512_loadu_pd(&d_prime[static_cast<size_t>(col_len - 1u) * 8u]);
            {
                const uint64_t z_off = static_cast<uint64_t>(col_len - 1u) * plane_stride +
                                       static_cast<uint64_t>(iy) * dim_x + ix0;
                _mm512_mask_storeu_pd(&sol_compact[z_off], k_tail, v_next);
            }
            for (int iz = static_cast<int>(col_len) - 2; iz >= 0; --iz) {
                const __m512d v_cp = _mm512_loadu_pd(&c_prime[static_cast<size_t>(iz) * 8u]);
                const __m512d v_dp = _mm512_loadu_pd(&d_prime[static_cast<size_t>(iz) * 8u]);
                v_next = _mm512_fnmadd_pd(v_cp, v_next, v_dp);
                const uint64_t z_off = static_cast<uint64_t>(iz) * plane_stride +
                                       static_cast<uint64_t>(iy) * dim_x + ix0;
                _mm512_mask_storeu_pd(&sol_compact[z_off], k_tail, v_next);
            }
#else
            for (uint32_t l = 0; l < lanes; ++l) {
                const uint32_t ix = ix0 + l;
                const uint64_t col = static_cast<uint64_t>(iy) * dim_x + ix;
                for (uint32_t iz = 0; iz < col_len; ++iz) {
                    const uint64_t f = static_cast<uint64_t>(iz) * plane_stride +
                                       static_cast<uint64_t>(iy) * dim_x + ix;
                    const uint64_t cb = col * col_len + iz;
                    const auto &info = faces[f];
                    double diag = 1.0;
                    double rhs = 0.0;
                    if (info.active && !info.is_dirichlet) {
                        const double gamma = info.rayleigh_damping + info.abl_damping +
                                             info.impedance_normal / info.mass;
                        diag = info.mass * (1.0 + half_dt * gamma) +
                               half_dt * c_diag[cb] + half_dt2 * k_diag[cb];
                        rhs = rhs_compact[f];
                    }
                    const double off = half_dt * c_off[cb] + half_dt2 * k_off[cb];
                    off_buf[iz] = off;
                    if (iz == 0u) {
                        const double inv = (std::fabs(diag) > 1.0e-300) ? (1.0 / diag) : 0.0;
                        c_prime[0] = (col_len > 1u) ? (off * inv) : 0.0;
                        d_prime[0] = rhs * inv;
                    } else {
                        const double ai = off_buf[iz - 1u];
                        const double m = diag - ai * c_prime[iz - 1u];
                        const double inv = (std::fabs(m) > 1.0e-300) ? (1.0 / m) : 0.0;
                        c_prime[iz] = (iz + 1u < col_len) ? (off * inv) : 0.0;
                        d_prime[iz] = (rhs - ai * d_prime[iz - 1u]) * inv;
                    }
                }
                double next = d_prime[col_len - 1u];
                sol_compact[static_cast<uint64_t>(col_len - 1u) * plane_stride +
                            static_cast<uint64_t>(iy) * dim_x + ix] = next;
                for (int iz = static_cast<int>(col_len) - 2; iz >= 0; --iz) {
                    next = d_prime[iz] - c_prime[iz] * next;
                    sol_compact[static_cast<uint64_t>(iz) * plane_stride +
                                static_cast<uint64_t>(iy) * dim_x + ix] = next;
                }
            }
#endif
        }
    }
}

void imex_z_solve_cyclic_tridiag_8cols_avx512(
    uint32_t dim_x, uint32_t dim_y, uint32_t col_len,
    const CpuFaceInfo *faces,
    const double *k_diag, const double *k_off,
    const double *c_diag, const double *c_off,
    double dt,
    const double *rhs_compact,
    double *sol_compact,
    double *thread_scratch,
    size_t thread_stride)
{
    if (col_len == 0u || dim_x == 0u || dim_y == 0u || thread_scratch == nullptr) return;
    const uint64_t plane_stride = static_cast<uint64_t>(dim_x) * dim_y;
    const double half_dt = 0.5 * dt;
    const double half_dt2 = 0.5 * dt * dt;

    if (col_len == 1u) {
        imex_z_solve_tridiag_8cols_avx512(
            dim_x, dim_y, col_len, faces, k_diag, k_off, c_diag, c_off, dt, rhs_compact, sol_compact,
            thread_scratch, thread_stride);
        return;
    }

    if (col_len == 2u) {
        /* Exact periodic 2-node ring: both forward edge off[0] and wrap edge off[1] couple z=0 and z=1! */
#if defined(FULLMAG_FDM_HAS_OPENMP) && FULLMAG_FDM_HAS_OPENMP
        #pragma omp parallel for schedule(static)
#endif
        for (uint32_t iy = 0; iy < dim_y; ++iy) {
            for (uint32_t ix = 0; ix < dim_x; ++ix) {
                const uint64_t col = static_cast<uint64_t>(iy) * dim_x + ix;
                const uint64_t cb0 = col * 2u;
                const uint64_t f0 = col;
                const uint64_t f1 = plane_stride + col;
                const auto &i0 = faces[f0];
                const auto &i1 = faces[f1];
                double d0 = 1.0, d1 = 1.0, r0 = 0.0, r1 = 0.0;
                if (i0.active && !i0.is_dirichlet) {
                    const double g0 = i0.rayleigh_damping + i0.abl_damping + i0.impedance_normal / i0.mass;
                    d0 = i0.mass * (1.0 + half_dt * g0) + half_dt * c_diag[cb0] + half_dt2 * k_diag[cb0];
                    r0 = rhs_compact[f0];
                }
                if (i1.active && !i1.is_dirichlet) {
                    const double g1 = i1.rayleigh_damping + i1.abl_damping + i1.impedance_normal / i1.mass;
                    d1 = i1.mass * (1.0 + half_dt * g1) + half_dt * c_diag[cb0 + 1u] + half_dt2 * k_diag[cb0 + 1u];
                    r1 = rhs_compact[f1];
                }
                const double o_fwd = half_dt * c_off[cb0] + half_dt2 * k_off[cb0];
                const double o_wrap = half_dt * c_off[cb0 + 1u] + half_dt2 * k_off[cb0 + 1u];
                const double o01 = (i0.active && !i0.is_dirichlet && i1.active && !i1.is_dirichlet)
                                   ? (o_fwd + o_wrap) : 0.0;
                const double det = d0 * d1 - o01 * o01;
                if (std::fabs(det) > 1.0e-300) {
                    sol_compact[f0] = (d1 * r0 - o01 * r1) / det;
                    sol_compact[f1] = (d0 * r1 - o01 * r0) / det;
                } else {
                    sol_compact[f0] = 0.0;
                    sol_compact[f1] = 0.0;
                }
            }
        }
        return;
    }

#if defined(__AVX512F__)
    const size_t chunk = static_cast<size_t>(col_len) * 8u;
#if defined(FULLMAG_FDM_HAS_OPENMP) && FULLMAG_FDM_HAS_OPENMP
    #pragma omp parallel for schedule(static)
#endif
    for (uint32_t iy = 0; iy < dim_y; ++iy) {
#if defined(FULLMAG_FDM_HAS_OPENMP) && FULLMAG_FDM_HAS_OPENMP
        const int tid = omp_get_thread_num();
#else
        const int tid = 0;
#endif
        double *tbuf = thread_scratch + static_cast<size_t>(tid) * thread_stride;
        double *diag_v = tbuf;
        double *off_v  = diag_v + chunk;
        double *rhs_v  = off_v  + chunk;
        double *cp     = rhs_v  + chunk;
        double *dp     = cp     + chunk;
        double *y_v    = dp     + chunk;
        double *z_v    = y_v    + chunk;

        for (uint32_t ix0 = 0; ix0 < dim_x; ix0 += 8u) {
            const uint32_t lanes = std::min(8u, dim_x - ix0);
            const __m512d v_one = _mm512_set1_pd(1.0);
            const __m512d v_zero = _mm512_setzero_pd();
            const __m512d v_eps = _mm512_set1_pd(1.0e-300);

            for (uint32_t iz = 0; iz < col_len; ++iz) {
                const uint64_t z_off = static_cast<uint64_t>(iz) * plane_stride +
                                       static_cast<uint64_t>(iy) * dim_x + ix0;
                for (uint32_t l = 0; l < 8u; ++l) {
                    const size_t idx = static_cast<size_t>(iz) * 8u + l;
                    if (l < lanes) {
                        const uint64_t col = static_cast<uint64_t>(iy) * dim_x + (ix0 + l);
                        const uint64_t cb = col * col_len + iz;
                        const auto &info = faces[z_off + l];
                        if (!info.active || info.is_dirichlet) {
                            diag_v[idx] = 1.0;
                            rhs_v[idx] = 0.0;
                        } else {
                            const double gamma = info.rayleigh_damping + info.abl_damping +
                                                 info.impedance_normal / info.mass;
                            diag_v[idx] = info.mass * (1.0 + half_dt * gamma) +
                                          half_dt * c_diag[cb] + half_dt2 * k_diag[cb];
                            rhs_v[idx] = rhs_compact[z_off + l];
                        }
                        off_v[idx] = half_dt * c_off[cb] + half_dt2 * k_off[cb];
                    } else {
                        diag_v[idx] = 1.0;
                        off_v[idx] = 0.0;
                        rhs_v[idx] = 0.0;
                    }
                }
            }

            const __m512d v_d0 = _mm512_loadu_pd(&diag_v[0]);
            const __m512d v_wrap = _mm512_loadu_pd(&off_v[static_cast<size_t>(col_len - 1u) * 8u]);
            const __m512d v_gamma = _mm512_sub_pd(v_zero, v_d0);
            const __m512d v_w0 = _mm512_sub_pd(v_d0, v_gamma);
            const __m512d v_dn = _mm512_loadu_pd(&diag_v[static_cast<size_t>(col_len - 1u) * 8u]);
            const __m512d v_wn = _mm512_sub_pd(v_dn, _mm512_div_pd(_mm512_mul_pd(v_wrap, v_wrap), v_gamma));
            _mm512_storeu_pd(&diag_v[0], v_w0);
            _mm512_storeu_pd(&diag_v[static_cast<size_t>(col_len - 1u) * 8u], v_wn);

            auto solve_vec_tridiag = [&](const double *rhs_in, double *out_arr) {
                for (uint32_t iz = 0; iz < col_len; ++iz) {
                    const __m512d vd = _mm512_loadu_pd(&diag_v[static_cast<size_t>(iz) * 8u]);
                    const __m512d vo = _mm512_loadu_pd(&off_v[static_cast<size_t>(iz) * 8u]);
                    const __m512d vr = _mm512_loadu_pd(&rhs_in[static_cast<size_t>(iz) * 8u]);
                    if (iz == 0u) {
                        const __m512d v_inv = _mm512_div_pd(v_one, vd);
                        _mm512_storeu_pd(&cp[0], _mm512_mul_pd(vo, v_inv));
                        _mm512_storeu_pd(&dp[0], _mm512_mul_pd(vr, v_inv));
                    } else {
                        const __m512d vai = _mm512_loadu_pd(&off_v[static_cast<size_t>(iz - 1u) * 8u]);
                        const __m512d vcp = _mm512_loadu_pd(&cp[static_cast<size_t>(iz - 1u) * 8u]);
                        const __m512d vdp = _mm512_loadu_pd(&dp[static_cast<size_t>(iz - 1u) * 8u]);
                        const __m512d vm = _mm512_fnmadd_pd(vai, vcp, vd);
                        const __m512d vabs = _mm512_andnot_pd(_mm512_set1_pd(-0.0), vm);
                        const __mmask8 knz = _mm512_cmp_pd_mask(vabs, v_eps, _CMP_GT_OQ);
                        const __m512d v_inv = _mm512_maskz_div_pd(knz, v_one, vm);
                        const __m512d vcp_new = (iz + 1u < col_len) ? _mm512_mul_pd(vo, v_inv) : v_zero;
                        const __m512d vdp_new = _mm512_mul_pd(_mm512_fnmadd_pd(vai, vdp, vr), v_inv);
                        _mm512_storeu_pd(&cp[static_cast<size_t>(iz) * 8u], vcp_new);
                        _mm512_storeu_pd(&dp[static_cast<size_t>(iz) * 8u], vdp_new);
                    }
                }
                __m512d vn = _mm512_loadu_pd(&dp[static_cast<size_t>(col_len - 1u) * 8u]);
                _mm512_storeu_pd(&out_arr[static_cast<size_t>(col_len - 1u) * 8u], vn);
                for (int iz = static_cast<int>(col_len) - 2; iz >= 0; --iz) {
                    const __m512d vcp = _mm512_loadu_pd(&cp[static_cast<size_t>(iz) * 8u]);
                    const __m512d vdp = _mm512_loadu_pd(&dp[static_cast<size_t>(iz) * 8u]);
                    vn = _mm512_fnmadd_pd(vcp, vn, vdp);
                    _mm512_storeu_pd(&out_arr[static_cast<size_t>(iz) * 8u], vn);
                }
            };

            solve_vec_tridiag(rhs_v, y_v);
            std::memset(rhs_v, 0, chunk * sizeof(double));
            _mm512_storeu_pd(&rhs_v[0], v_gamma);
            _mm512_storeu_pd(&rhs_v[static_cast<size_t>(col_len - 1u) * 8u], v_wrap);
            solve_vec_tridiag(rhs_v, z_v);

            const __m512d v_wg = _mm512_div_pd(v_wrap, v_gamma);
            const __m512d v_num = _mm512_fmadd_pd(
                v_wg, _mm512_loadu_pd(&y_v[static_cast<size_t>(col_len - 1u) * 8u]),
                _mm512_loadu_pd(&y_v[0]));
            const __m512d v_den = _mm512_add_pd(
                v_one,
                _mm512_fmadd_pd(
                    v_wg, _mm512_loadu_pd(&z_v[static_cast<size_t>(col_len - 1u) * 8u]),
                    _mm512_loadu_pd(&z_v[0])));
            const __m512d v_fact = _mm512_div_pd(v_num, v_den);
            const __mmask8 k_tail = static_cast<__mmask8>((1u << lanes) - 1u);
            for (uint32_t iz = 0; iz < col_len; ++iz) {
                const __m512d vy = _mm512_loadu_pd(&y_v[static_cast<size_t>(iz) * 8u]);
                const __m512d vz = _mm512_loadu_pd(&z_v[static_cast<size_t>(iz) * 8u]);
                const __m512d vsol = _mm512_fnmadd_pd(v_fact, vz, vy);
                const uint64_t z_off = static_cast<uint64_t>(iz) * plane_stride +
                                       static_cast<uint64_t>(iy) * dim_x + ix0;
                _mm512_mask_storeu_pd(&sol_compact[z_off], k_tail, vsol);
            }
        }
    }
#else
    /* Portable OpenMP scalar Sherman-Morrison cyclic Thomas fallback (zero per-row heap allocs) */
    const size_t sc = static_cast<size_t>(col_len);
#if defined(FULLMAG_FDM_HAS_OPENMP) && FULLMAG_FDM_HAS_OPENMP
    #pragma omp parallel for schedule(static)
#endif
    for (uint32_t iy = 0; iy < dim_y; ++iy) {
#if defined(FULLMAG_FDM_HAS_OPENMP) && FULLMAG_FDM_HAS_OPENMP
        const int tid = omp_get_thread_num();
#else
        const int tid = 0;
#endif
        double *tbuf   = thread_scratch + static_cast<size_t>(tid) * thread_stride;
        double *diag   = tbuf;
        double *off    = diag   + sc;
        double *rhs_c  = off    + sc;
        double *w_diag = rhs_c  + sc;
        double *u_vec  = w_diag + sc;
        double *cp     = u_vec  + sc;
        double *dp     = cp     + sc;
        double *y_vec  = dp     + sc;
        double *z_vec  = y_vec  + sc;

        auto solve_tri = [&](const double *d_in, const double *o_in, const double *r_in, double *s_out) {
            const double inv0 = (std::fabs(d_in[0]) > 1.0e-300) ? (1.0 / d_in[0]) : 0.0;
            cp[0] = o_in[0] * inv0;
            dp[0] = r_in[0] * inv0;
            for (uint32_t iz = 1u; iz < col_len; ++iz) {
                const double ai = o_in[iz - 1u];
                const double m = d_in[iz] - ai * cp[iz - 1u];
                const double inv_m = (std::fabs(m) > 1.0e-300) ? (1.0 / m) : 0.0;
                cp[iz] = (iz + 1u < col_len) ? (o_in[iz] * inv_m) : 0.0;
                dp[iz] = (r_in[iz] - ai * dp[iz - 1u]) * inv_m;
            }
            s_out[col_len - 1u] = dp[col_len - 1u];
            for (int iz = static_cast<int>(col_len) - 2; iz >= 0; --iz) {
                s_out[iz] = dp[iz] - cp[iz] * s_out[iz + 1];
            }
        };

        for (uint32_t ix = 0; ix < dim_x; ++ix) {
            const uint64_t col = static_cast<uint64_t>(iy) * dim_x + ix;
            const uint64_t c_base = col * col_len;
            for (uint32_t iz = 0; iz < col_len; ++iz) {
                const uint64_t f = static_cast<uint64_t>(iz) * plane_stride + col;
                const auto &info = faces[f];
                if (!info.active || info.is_dirichlet) {
                    diag[iz] = 1.0;
                    rhs_c[iz] = 0.0;
                } else {
                    const double gamma = info.rayleigh_damping + info.abl_damping + info.impedance_normal / info.mass;
                    diag[iz] = info.mass * (1.0 + half_dt * gamma) +
                               half_dt * c_diag[c_base + iz] + half_dt2 * k_diag[c_base + iz];
                    rhs_c[iz] = rhs_compact[f];
                }
                off[iz] = half_dt * c_off[c_base + iz] + half_dt2 * k_off[c_base + iz];
            }
            const double wrap = off[col_len - 1u];
            if (std::fabs(wrap) > 1.0e-300) {
                const double gamma_sm = -diag[0];
                for (uint32_t iz = 0; iz < col_len; ++iz) { w_diag[iz] = diag[iz]; u_vec[iz] = 0.0; }
                w_diag[0] = diag[0] - gamma_sm;
                w_diag[col_len - 1u] = diag[col_len - 1u] - (wrap * wrap) / gamma_sm;
                u_vec[0] = gamma_sm;
                u_vec[col_len - 1u] = wrap;
                solve_tri(w_diag, off, rhs_c, y_vec);
                solve_tri(w_diag, off, u_vec, z_vec);
                const double num = y_vec[0] + (wrap / gamma_sm) * y_vec[col_len - 1u];
                const double den = 1.0 + z_vec[0] + (wrap / gamma_sm) * z_vec[col_len - 1u];
                const double fact = (std::fabs(den) > 1.0e-300) ? (num / den) : 0.0;
                for (uint32_t iz = 0; iz < col_len; ++iz) {
                    sol_compact[static_cast<uint64_t>(iz) * plane_stride + col] = y_vec[iz] - fact * z_vec[iz];
                }
            } else {
                solve_tri(diag, off, rhs_c, y_vec);
                for (uint32_t iz = 0; iz < col_len; ++iz) {
                    sol_compact[static_cast<uint64_t>(iz) * plane_stride + col] = y_vec[iz];
                }
            }
        }
    }
#endif
}

} // namespace cpu
} // namespace fdm
} // namespace fullmag
