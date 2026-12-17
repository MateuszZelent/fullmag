/*
 * cpu_hpc_workspace.cpp — Non-AVX-512 Translation Unit for Explicit ADR-0032
 * Native CPU HPC Elastodynamics Engine (`fdm_cpu_native_hpc`).
 *
 * IMPORTANT: This TU is compiled WITHOUT `-mavx512f` / `-mavx512dq` so runtime
 * CPUID dispatch (`cpu_supports_avx512()`) and all portable 64x8x8 brick-tiled
 * fallback kernels NEVER execute AVX-512 instructions on non-AVX-512 CPUs
 * (zero SIGILL!), while dispatching cleanly into the pure AVX-512 TUs
 * (`staggered_operators_avx512.cpp`, `imex_z_thomas_avx512.cpp`) on AVX-512 CPUs.
 */

#include "../../core/plane_stress_viscosity.hpp"
#include "elastodynamics_cpu.hpp"
#include "../../core/viscous_stress.hpp"

#if defined(FULLMAG_FDM_HAS_OPENMP) && FULLMAG_FDM_HAS_OPENMP
#include <omp.h>
#endif

#include <algorithm>
#include <array>
#include <cmath>
#include <cstdio>
#include <cstdlib>
#include <cstring>
#include <iomanip>
#include <limits>
#include <queue>
#include <sstream>
#include <string>
#include <vector>

namespace fullmag {
namespace fdm {
namespace cpu {

/* ============================================================================
 * Runtime CPUID Dispatch (Compiled strictly WITHOUT AVX-512 flags!)
 * ============================================================================ */

bool cpu_supports_avx512() {
    static const bool cached = []() -> bool {
        const char *force_scalar = std::getenv("FULLMAG_FDM_CPU_DISABLE_AVX512");
        if (force_scalar != nullptr && std::strcmp(force_scalar, "1") == 0) {
            return false;
        }
#if (defined(__GNUC__) || defined(__clang__)) && (defined(__x86_64__) || defined(_M_X64))
        __builtin_cpu_init();
        return __builtin_cpu_supports("avx512f") &&
               __builtin_cpu_supports("avx512dq") &&
               __builtin_cpu_supports("avx512vl") &&
               __builtin_cpu_supports("avx512bw");
#else
        return false;
#endif
    }();
    return cached;
}

const char *cpu_active_simd_isa_name() {
    return cpu_supports_avx512() ? "avx512f_dq_64x8x8" : "portable_scalar_64x8x8";
}

/* ============================================================================
 * NUMA First-Touch & Deterministic Kahan-Babuska Block-Tree Reductions
 * ============================================================================ */

void numa_first_touch_zero_3d(
    AlignedPaddedF64Buffer &buf,
    uint32_t pitch_x,
    uint32_t pitch_y,
    uint32_t nz_alloc)
{
    if (buf.ptr == nullptr || buf.alloc_count == 0) return;
    const uint64_t plane_stride = static_cast<uint64_t>(pitch_y) * pitch_x;
    const uint64_t grid_elems = static_cast<uint64_t>(nz_alloc) * plane_stride;
    const uint32_t nbz = (nz_alloc + kBrickZ - 1u) / kBrickZ;
    const uint32_t nby = (pitch_y + kBrickY - 1u) / kBrickY;

    /* NUMA First-Touch collapsed over (bz, by) 64x8x8 brick tiles matching solver kernels (`03` §5.1)! */
#if defined(FULLMAG_FDM_HAS_OPENMP) && FULLMAG_FDM_HAS_OPENMP
    #pragma omp parallel for collapse(2) schedule(static)
#endif
    for (uint32_t bz = 0; bz < nbz; ++bz) {
        for (uint32_t by = 0; by < nby; ++by) {
            const uint32_t iz0 = bz * kBrickZ;
            const uint32_t iz1 = std::min(iz0 + kBrickZ, nz_alloc);
            const uint32_t iy0 = by * kBrickY;
            const uint32_t iy1 = std::min(iy0 + kBrickY, pitch_y);
            for (uint32_t iz = iz0; iz < iz1; ++iz) {
                for (uint32_t iy = iy0; iy < iy1; ++iy) {
                    const uint64_t row_off =
                        static_cast<uint64_t>(iz) * plane_stride +
                        static_cast<uint64_t>(iy) * pitch_x;
                    if (row_off < buf.alloc_count) {
                        const uint64_t len = std::min<uint64_t>(pitch_x, buf.alloc_count - row_off);
                        std::memset(buf.ptr + row_off, 0, static_cast<size_t>(len) * sizeof(double));
                    }
                }
            }
        }
    }
    if (grid_elems < buf.alloc_count) {
        std::memset(buf.ptr + grid_elems, 0,
                    static_cast<size_t>(buf.alloc_count - grid_elems) * sizeof(double));
    }
}

void numa_first_touch_zero_1d(AlignedPaddedF64Buffer &buf) {
    if (buf.ptr == nullptr || buf.alloc_count == 0) return;
    const uint64_t n = buf.alloc_count;
    const uint64_t n_blocks = (n + kReductionBlockSize - 1u) / kReductionBlockSize;
#if defined(FULLMAG_FDM_HAS_OPENMP) && FULLMAG_FDM_HAS_OPENMP
    #pragma omp parallel for schedule(static)
#endif
    for (uint64_t b = 0; b < n_blocks; ++b) {
        const uint64_t s = b * kReductionBlockSize;
        const uint64_t e = std::min<uint64_t>(s + kReductionBlockSize, n);
        std::memset(buf.ptr + s, 0, static_cast<size_t>(e - s) * sizeof(double));
    }
}

double deterministic_reduce_blocks_kahan(const std::vector<double> &block_sums) {
    if (block_sums.empty()) return 0.0;
    /* Fixed deterministic binary tree pairwise Kahan reduction (independent of OMP thread count!) */
    std::vector<double> cur = block_sums;
    while (cur.size() > 1u) {
        const size_t next_n = (cur.size() + 1u) / 2u;
        std::vector<double> next(next_n, 0.0);
        for (size_t i = 0; i < next_n; ++i) {
            const size_t a = 2u * i;
            if (a + 1u < cur.size()) {
                KahanSum ks;
                ks.add(cur[a]);
                ks.add(cur[a + 1u]);
                next[i] = ks.value();
            } else {
                next[i] = cur[a];
            }
        }
        cur.swap(next);
    }
    return cur[0];
}

double deterministic_tree_sum_f64(const double *data, uint64_t n) {
    if (data == nullptr || n == 0u) return 0.0;
    const uint64_t n_blocks = (n + kReductionBlockSize - 1u) / kReductionBlockSize;
    std::vector<double> blocks(static_cast<size_t>(n_blocks), 0.0);
#if defined(FULLMAG_FDM_HAS_OPENMP) && FULLMAG_FDM_HAS_OPENMP
    #pragma omp parallel for schedule(static)
#endif
    for (uint64_t b = 0; b < n_blocks; ++b) {
        const uint64_t s = b * kReductionBlockSize;
        const uint64_t e = std::min<uint64_t>(s + kReductionBlockSize, n);
        KahanSum ks;
        for (uint64_t i = s; i < e; ++i) ks.add(data[i]);
        blocks[static_cast<size_t>(b)] = ks.value();
    }
    return deterministic_reduce_blocks_kahan(blocks);
}

double deterministic_tree_dot_f64(const double *a, const double *b, uint64_t n) {
    if (a == nullptr || b == nullptr || n == 0u) return 0.0;
    const uint64_t n_blocks = (n + kReductionBlockSize - 1u) / kReductionBlockSize;
    std::vector<double> blocks(static_cast<size_t>(n_blocks), 0.0);
#if defined(FULLMAG_FDM_HAS_OPENMP) && FULLMAG_FDM_HAS_OPENMP
    #pragma omp parallel for schedule(static)
#endif
    for (uint64_t blk = 0; blk < n_blocks; ++blk) {
        const uint64_t s = blk * kReductionBlockSize;
        const uint64_t e = std::min<uint64_t>(s + kReductionBlockSize, n);
        KahanSum ks;
        for (uint64_t i = s; i < e; ++i) ks.add(a[i] * b[i]);
        blocks[static_cast<size_t>(blk)] = ks.value();
    }
    return deterministic_reduce_blocks_kahan(blocks);
}

double deterministic_tree_max_abs_f64(const double *data, uint64_t n) {
    if (data == nullptr || n == 0u) return 0.0;
    const uint64_t n_blocks = (n + kReductionBlockSize - 1u) / kReductionBlockSize;
    std::vector<double> blocks(static_cast<size_t>(n_blocks), 0.0);
#if defined(FULLMAG_FDM_HAS_OPENMP) && FULLMAG_FDM_HAS_OPENMP
    #pragma omp parallel for schedule(static)
#endif
    for (uint64_t blk = 0; blk < n_blocks; ++blk) {
        const uint64_t s = blk * kReductionBlockSize;
        const uint64_t e = std::min<uint64_t>(s + kReductionBlockSize, n);
        double mx = 0.0;
        for (uint64_t i = s; i < e; ++i) {
            const double av = std::fabs(data[i]);
            if (av > mx) mx = av;
        }
        blocks[static_cast<size_t>(blk)] = mx;
    }
    double out = 0.0;
    for (double v : blocks) {
        if (v > out) out = v;
    }
    return out;
}

/* ============================================================================
 * Internal Geometry, Material, PML, Drive, and BDF2 Helpers
 * ============================================================================ */

namespace {

inline uint32_t align_up_u32(uint32_t v, uint32_t a) {
    return ((v + a - 1u) / a) * a;
}

void compute_bond_m_sigma_cpu(const double r[3][3], double m[6][6]) {
    const double r00 = r[0][0], r01 = r[0][1], r02 = r[0][2];
    const double r10 = r[1][0], r11 = r[1][1], r12 = r[1][2];
    const double r20 = r[2][0], r21 = r[2][1], r22 = r[2][2];

    m[0][0] = r00*r00; m[0][1] = r01*r01; m[0][2] = r02*r02;
    m[0][3] = 2.0*r01*r02; m[0][4] = 2.0*r00*r02; m[0][5] = 2.0*r00*r01;

    m[1][0] = r10*r10; m[1][1] = r11*r11; m[1][2] = r12*r12;
    m[1][3] = 2.0*r11*r12; m[1][4] = 2.0*r10*r12; m[1][5] = 2.0*r10*r11;

    m[2][0] = r20*r20; m[2][1] = r21*r21; m[2][2] = r22*r22;
    m[2][3] = 2.0*r21*r22; m[2][4] = 2.0*r20*r22; m[2][5] = 2.0*r20*r21;

    m[3][0] = r10*r20; m[3][1] = r11*r21; m[3][2] = r12*r22;
    m[3][3] = r11*r22 + r12*r21; m[3][4] = r10*r22 + r12*r20; m[3][5] = r10*r21 + r11*r20;

    m[4][0] = r00*r20; m[4][1] = r01*r21; m[4][2] = r02*r22;
    m[4][3] = r01*r22 + r02*r21; m[4][4] = r00*r22 + r02*r20; m[4][5] = r00*r21 + r01*r20;

    m[5][0] = r00*r10; m[5][1] = r01*r11; m[5][2] = r02*r12;
    m[5][3] = r01*r12 + r02*r11; m[5][4] = r00*r12 + r02*r10; m[5][5] = r00*r11 + r01*r10;
}

void unpack_upper21_cpu(const double u21[21], double mat[6][6]) {
    int k = 0;
    for (int i = 0; i < 6; ++i) {
        for (int j = i; j < 6; ++j) {
            mat[i][j] = u21[k];
            mat[j][i] = u21[k];
            ++k;
        }
    }
}

void build_plane_stress_condensation_cpu(CpuElasticMaterial &mat) {
    static constexpr int in_idx[3] = {0, 1, 5};
    static constexpr int oo_idx[3] = {2, 3, 4};

    double c_oo[3][3]{}, c_io[3][3]{}, c_in[3][3]{};
    double eta_oo[3][3]{}, eta_io[3][3]{}, eta_in[3][3]{};
    for (int i = 0; i < 3; ++i) {
        for (int j = 0; j < 3; ++j) {
            c_oo[i][j] = mat.c_voigt[oo_idx[i]][oo_idx[j]];
            c_io[i][j] = mat.c_voigt[in_idx[i]][oo_idx[j]];
            c_in[i][j] = mat.c_voigt[in_idx[i]][in_idx[j]];
            eta_oo[i][j] = mat.eta_voigt[oo_idx[i]][oo_idx[j]];
            eta_io[i][j] = mat.eta_voigt[in_idx[i]][oo_idx[j]];
            eta_in[i][j] = mat.eta_voigt[in_idx[i]][in_idx[j]];
            mat.ps2d_c_io[i][j] = c_io[i][j];
        }
    }
    for (int col = 0; col < 3; ++col) {
        double rhs[3] = {0.0, 0.0, 0.0};
        rhs[col] = 1.0;
        double x[3] = {0.0, 0.0, 0.0};
        solve_3x3_cpu(c_oo, rhs, x);
        for (int r = 0; r < 3; ++r) mat.ps2d_c_oo_inv[r][col] = x[r];
    }
    double S[3][3]{};
    for (int i = 0; i < 3; ++i) {
        for (int j = 0; j < 3; ++j) {
            double s = 0.0;
            for (int k = 0; k < 3; ++k) s += mat.ps2d_c_oo_inv[i][k] * c_io[j][k];
            S[i][j] = s;
        }
    }
    for (int i = 0; i < 3; ++i) {
        for (int j = 0; j < 3; ++j) {
            double sub = 0.0;
            for (int k = 0; k < 3; ++k) sub += c_io[i][k] * S[k][j];
            mat.ps2d_c_in_eff[i][j] = c_in[i][j] - sub;
        }
    }
    double eta_S[3][3]{};
    for (int i = 0; i < 3; ++i) {
        for (int j = 0; j < 3; ++j) {
            double s = 0.0;
            for (int k = 0; k < 3; ++k) s += eta_oo[i][k] * S[k][j];
            eta_S[i][j] = s;
        }
    }
    for (int i = 0; i < 3; ++i) {
        for (int j = 0; j < 3; ++j) {
            double t1 = 0.0, t2 = 0.0, t3 = 0.0;
            for (int k = 0; k < 3; ++k) {
                t1 += eta_io[i][k] * S[k][j];
                t2 += S[k][i] * eta_io[j][k];
                t3 += S[k][i] * eta_S[k][j];
            }
            mat.ps2d_eta_in_eff[i][j] = eta_in[i][j] - t1 - t2 + t3;
        }
    }
}

void symmetric_eigen_6x6_cpu(double a[6][6], int n, double eigs[6], double vecs[6][6]) {
    for (int i = 0; i < 6; ++i) {
        eigs[i] = 0.0;
        for (int j = 0; j < 6; ++j) vecs[i][j] = (i == j) ? 1.0 : 0.0;
    }
    for (int sweep = 0; sweep < 64; ++sweep) {
        double max_off = 0.0;
        for (int p = 0; p < n; ++p) {
            for (int q = p + 1; q < n; ++q) {
                const double apq = a[p][q];
                max_off = std::max(max_off, std::fabs(apq));
                if (std::fabs(apq) <= 1.0e-18) continue;
                const double tau = (a[q][q] - a[p][p]) / (2.0 * apq);
                const double t = (tau >= 0.0)
                                 ? (1.0 / (tau + std::sqrt(1.0 + tau * tau)))
                                 : (-1.0 / (-tau + std::sqrt(1.0 + tau * tau)));
                const double c = 1.0 / std::sqrt(1.0 + t * t);
                const double s = t * c;
                a[p][p] -= t * apq;
                a[q][q] += t * apq;
                a[p][q] = 0.0;
                a[q][p] = 0.0;
                for (int r = 0; r < n; ++r) {
                    if (r != p && r != q) {
                        const double arp = a[r][p], arq = a[r][q];
                        a[r][p] = c * arp - s * arq;
                        a[p][r] = a[r][p];
                        a[r][q] = s * arp + c * arq;
                        a[q][r] = a[r][q];
                    }
                }
                for (int r = 0; r < n; ++r) {
                    const double vrp = vecs[r][p], vrq = vecs[r][q];
                    vecs[r][p] = c * vrp - s * vrq;
                    vecs[r][q] = s * vrp + c * vrq;
                }
            }
        }
        if (max_off <= 1.0e-16) break;
    }
    for (int i = 0; i < n; ++i) eigs[i] = a[i][i];
}

double min_symmetric_eigenvalue_6x6(const double a_in[6][6]) {
    double max_abs = 0.0;
    for (int i = 0; i < 6; ++i)
        for (int j = 0; j < 6; ++j)
            max_abs = std::max(max_abs, std::fabs(a_in[i][j]));
    if (!(max_abs > 0.0)) return 0.0;
    double a[6][6];
    const double inv_scale = 1.0 / max_abs;
    for (int i = 0; i < 6; ++i)
        for (int j = 0; j < 6; ++j)
            a[i][j] = a_in[i][j] * inv_scale;
    double eigs[6]{}, vecs[6][6]{};
    symmetric_eigen_6x6_cpu(a, 6, eigs, vecs);
    double mn = eigs[0];
    for (int i = 1; i < 6; ++i) mn = std::min(mn, eigs[i]);
    return max_abs * mn;
}

bool solve_6x6_cpu(const double a_in[6][6], const double b_in[6], double x_out[6]) {
    double a[6][7];
    for (int i = 0; i < 6; ++i) {
        for (int j = 0; j < 6; ++j) a[i][j] = a_in[i][j];
        a[i][6] = b_in[i];
    }
    for (int col = 0; col < 6; ++col) {
        int piv = col;
        double best = std::fabs(a[col][col]);
        for (int r = col + 1; r < 6; ++r) {
            const double v = std::fabs(a[r][col]);
            if (v > best) { best = v; piv = r; }
        }
        if (!std::isfinite(best) || best <= 1.0e-30) {
            for (int i = 0; i < 6; ++i) x_out[i] = 0.0;
            return false;
        }
        if (piv != col) {
            for (int k = col; k < 7; ++k) std::swap(a[col][k], a[piv][k]);
        }
        const double inv_p = 1.0 / a[col][col];
        for (int r = col + 1; r < 6; ++r) {
            const double f = a[r][col] * inv_p;
            for (int k = col + 1; k < 7; ++k) a[r][k] -= f * a[col][k];
        }
    }
    for (int i = 5; i >= 0; --i) {
        double s = a[i][6];
        for (int j = i + 1; j < 6; ++j) s -= a[i][j] * x_out[j];
        x_out[i] = s / a[i][i];
    }
    return true;
}

/* PR 2 (v2.1) Section 3.1: Exact Volumetric-Deviatoric Stiffness Split (isotropic & anisotropic) */
bool compute_volumetric_deviatoric_split_cpu(CpuElasticMaterial &mat) {
    for (int i = 0; i < 6; ++i)
        for (int j = 0; j < 6; ++j)
            mat.c_red_voigt[i][j] = mat.c_voigt[i][j];
    mat.lambda_split = 0.0;
    const auto &c = mat.c_voigt;
    const double mu_eff =
        ((c[0][0] + c[1][1] + c[2][2]) - (c[0][1] + c[1][2] + c[0][2]) +
         3.0 * (c[3][3] + c[4][4] + c[5][5])) / 15.0;
    mat.mu_eff = std::max(mu_eff, 0.0);

    const double m_tr[6] = {1.0, 1.0, 1.0, 0.0, 0.0, 0.0};
    double c_inv_m[6]{};
    if (!solve_6x6_cpu(c, m_tr, c_inv_m)) return false;
    const double m_tr_cinv_m = c_inv_m[0] + c_inv_m[1] + c_inv_m[2];
    if (!std::isfinite(m_tr_cinv_m) || !(m_tr_cinv_m > 0.0)) return false;
    const double kappa_reuss = 1.0 / m_tr_cinv_m;
    if (!std::isfinite(kappa_reuss) || !(kappa_reuss > 0.0)) return false;

    auto build_c_red = [&](double lam, double out[6][6]) {
        for (int i = 0; i < 6; ++i)
            for (int j = 0; j < 6; ++j)
                out[i][j] = c[i][j] - ((i < 3 && j < 3) ? lam : 0.0);
    };

    const double lam_cand = kappa_reuss - (2.0 / 3.0) * mat.mu_eff;
    double lam_split = 0.5 * kappa_reuss;
    if (lam_cand > 0.0) {
        double cand_red[6][6];
        build_c_red(lam_cand, cand_red);
        if (min_symmetric_eigenvalue_6x6(cand_red) >= 0.05 * mat.mu_eff) {
            lam_split = lam_cand;
        }
    }
    double c_red[6][6];
    build_c_red(lam_split, c_red);
    if (!(min_symmetric_eigenvalue_6x6(c_red) > 0.0)) return false;
    mat.lambda_split = lam_split;
    for (int i = 0; i < 6; ++i)
        for (int j = 0; j < 6; ++j)
            mat.c_red_voigt[i][j] = c_red[i][j];
    return true;
}

/* Exact 1-to-1 match with staggered_grid.rs::compute_localized_interface_theta */
double compute_localized_interface_theta_cpu(
    const double c_cell[6][6],
    const double c_shear_harm_min[3])
{
    const double eps_tol = 1.0e-12 * std::max(c_cell[3][3] + c_cell[4][4] + c_cell[5][5], 1.0);
    if (c_shear_harm_min[0] >= c_cell[3][3] - eps_tol &&
        c_shear_harm_min[1] >= c_cell[4][4] - eps_tol &&
        c_shear_harm_min[2] >= c_cell[5][5] - eps_tol) {
        return 1.0;
    }
    double c_diag_harm[6][6]{};
    double delta_anis[6][6]{};
    for (int i = 0; i < 3; ++i)
        for (int j = 0; j < 3; ++j)
            c_diag_harm[i][j] = c_cell[i][j];
    for (int a = 0; a < 3; ++a)
        c_diag_harm[3 + a][3 + a] = c_shear_harm_min[a];
    for (int i = 0; i < 6; ++i) {
        for (int j = 0; j < 6; ++j) {
            const bool is_ortho = (i < 3 && j < 3) || (i >= 3 && i == j);
            if (!is_ortho) delta_anis[i][j] = c_cell[i][j];
        }
    }
    const double lam_min_c = min_symmetric_eigenvalue_6x6(c_cell);
    const double lam_min_d = min_symmetric_eigenvalue_6x6(c_diag_harm);
    const double mu_spd = std::max(std::min(lam_min_c, 0.05 * lam_min_d), 0.0);

    auto is_feasible = [&](double theta) -> bool {
        double mat[6][6];
        for (int i = 0; i < 6; ++i)
            for (int j = 0; j < 6; ++j)
                mat[i][j] = c_diag_harm[i][j] + theta * delta_anis[i][j];
        return min_symmetric_eigenvalue_6x6(mat) >= mu_spd - 1.0e-15 * std::max(lam_min_d, 1.0);
    };
    if (is_feasible(1.0)) return 1.0;
    double lo = 0.0, hi = 1.0;
    for (int it = 0; it < 64; ++it) {
        const double mid = 0.5 * (lo + hi);
        if (is_feasible(mid)) lo = mid;
        else hi = mid;
    }
    return std::max(lo, 1.0e-6);
}

inline bool can_use_bdf2_cpu(const CpuHpcWorkspace &ws, double dt_step) {
    return ws.has_any_kv && ws.bdf2_valid_steps >= 1u && dt_step > 0.0 && ws.bdf2_last_dt > 0.0 &&
           std::fabs(dt_step - ws.bdf2_last_dt) <= 1.0e-12 * std::max(dt_step, ws.bdf2_last_dt);
}

/* Deterministic SplitMix64 + Box-Muller Gaussian for CPU FDT Langevin thermostat
 * (100% independent of OpenMP thread count!) */
inline double deterministic_thermal_impulse_cpu(
    bool active,
    double temperature_k,
    uint64_t seed,
    uint32_t step_id,
    uint32_t half_kick_id,
    uint64_t face_global_id,
    double rayleigh_gamma,
    double mass,
    double dt_sub)
{
    if (!active || temperature_k <= 0.0 || rayleigh_gamma <= 0.0 || mass <= 0.0 || dt_sub <= 0.0) {
        return 0.0;
    }
    auto mix64 = [](uint64_t z) -> uint64_t {
        z += 0x9e3779b97f4a7c15ULL;
        z = (z ^ (z >> 30)) * 0xbf58476d1ce4e5b9ULL;
        z = (z ^ (z >> 27)) * 0x94d049bb133111ebULL;
        return z ^ (z >> 31);
    };
    const uint64_t key = seed ^
                         (static_cast<uint64_t>(step_id) * 0xd6e8feb86659fd93ULL) ^
                         (static_cast<uint64_t>(half_kick_id) * 0xa5a3564e27f8862dULL) ^
                         face_global_id;
    const uint64_t r1 = mix64(key);
    const uint64_t r2 = mix64(r1);
    constexpr double kInv2p53 = 1.0 / 9007199254740992.0;
    const double u1 = std::max((static_cast<double>(r1 >> 11) + 0.5) * kInv2p53, 1.0e-300);
    const double u2 = (static_cast<double>(r2 >> 11) + 0.5) * kInv2p53;
    const double z0 = std::sqrt(-2.0 * std::log(u1)) * std::cos(2.0 * kPi * u2);
    const double sigma_v = std::sqrt((rayleigh_gamma * kBoltzmann * temperature_k * dt_sub) / mass);
    return sigma_v * z0;
}

inline void lk_tangential_tractions_cpu(
    const CpuEdgeInfo &e,
    const CpuPaddedDims &dims,
    const double *vx,
    const double *vy,
    const double *vz,
    double &tp_lk_out,
    double &tq_lk_out)
{
    tp_lk_out = 0.0;
    tq_lk_out = 0.0;
    if (vx == nullptr || vy == nullptr || vz == nullptr || e.volume <= 0.0) return;
    const uint8_t p = (e.family == kEdgeYz) ? 1u : 0u;
    const uint8_t q = (e.family == kEdgeXy) ? 1u : 2u;
    const double inv_dp = (p == 0u) ? dims.inv_dx : ((p == 1u) ? dims.inv_dy : dims.inv_dz);
    const double inv_dq = (q == 0u) ? dims.inv_dx : ((q == 1u) ? dims.inv_dy : dims.inv_dz);
    if (e.impedance_p > 0.0) {
        const int32_t fp_in = (e.f_p_m >= 0) ? e.f_p_m : e.f_p_p;
        if (fp_in >= 0) {
            const double area_q = 2.0 * e.volume * inv_dq;
            if (area_q > 0.0) tp_lk_out = -(e.impedance_p / area_q) * dims.read_u(p, fp_in, vx, vy, vz);
        }
    }
    if (e.impedance_q > 0.0) {
        const int32_t fq_in = (e.f_q_m >= 0) ? e.f_q_m : e.f_q_p;
        if (fq_in >= 0) {
            const double area_p = 2.0 * e.volume * inv_dp;
            if (area_p > 0.0) tq_lk_out = -(e.impedance_q / area_p) * dims.read_u(q, fq_in, vx, vy, vz);
        }
    }
}

/* ── PML & Acoustic Drive Evaluators ── */
inline void eval_pml_axis_cpu(const CpuPmlAxis &profiles, double coordinate, PmlOwners owners,
                              double &d, double &kappa, double &alpha) {
    eval_pml_profiles(profiles.data(), static_cast<uint32_t>(profiles.size()),
                      coordinate, owners, d, kappa, alpha);
}

inline void pml_update_coeffs_cpu(
    double d, double kappa, double alpha_cfs, double dt,
    double &b_out, double &c_out)
{
    if (d <= 0.0 || dt <= 0.0) {
        b_out = 1.0; c_out = 0.0;
        return;
    }
    const double lambda = d / kappa + alpha_cfs;
    const double b = std::exp(-lambda * dt);
    const double c = (lambda > 1.0e-300)
                     ? ((d / (kappa * (d + kappa * alpha_cfs))) * (b - 1.0))
                     : (-(d / (kappa * kappa)) * dt);
    b_out = b;
    c_out = c;
}

double eval_drive_envelope_cpu(
    const fullmag_fdm_drive_meta_v1 &m,
    const std::vector<double> &table_t,
    const std::vector<double> &table_v,
    double t_s)
{
    switch (m.env_kind) {
        case 0u: return 1.0;
        case 1u: return m.env_p0;
        case 2u: return m.env_p3 + m.env_p0 * std::sin(2.0 * kPi * m.env_p1 * t_s + m.env_p2);
        case 3u: return (t_s >= m.env_p1 && t_s <= m.env_p2) ? m.env_p0 : 0.0;
        case 4u:
        case 6u: {
            if (m.table_count == 0u || table_t.empty() || table_v.empty()) return 0.0;
            const uint32_t off = m.table_offset;
            const uint32_t cnt = m.table_count;
            const double t_first = table_t[off];
            const double t_last = table_t[off + cnt - 1u];
            if (t_s < t_first) return (m.env_kind == 4u || m.extrap_mode == 1u) ? table_v[off] : 0.0;
            if (t_s > t_last) return (m.env_kind == 4u || m.extrap_mode == 1u) ? table_v[off + cnt - 1u] : 0.0;
            if (t_s == t_first) return table_v[off];
            if (t_s == t_last) return table_v[off + cnt - 1u];
            uint32_t lo = 0u, hi = cnt - 1u;
            while (lo + 1u < hi) {
                const uint32_t mid = lo + ((hi - lo) >> 1u);
                if (table_t[off + mid] <= t_s) lo = mid; else hi = mid;
            }
            if (m.env_kind == 6u && m.interp_mode == 1u) return table_v[off + lo];
            const double dt = std::max(table_t[off + hi] - table_t[off + lo], 1.0e-300);
            const double frac = (t_s - table_t[off + lo]) / dt;
            return table_v[off + lo] + frac * (table_v[off + hi] - table_v[off + lo]);
        }
        case 5u: {
            const double x = 2.0 * kPi * m.env_p2 * (t_s - m.env_p1);
            const double s = (std::fabs(x) < 1.0e-12) ? 1.0 : (std::sin(x) / x);
            return m.env_p3 + m.env_p0 * s;
        }
        default:
            return 1.0;
    }
}

void eval_drives_at_time_cpu(CpuHpcWorkspace &ws, double time_s) {
    if (!ws.drives.has_any) return;
    const size_t nd = ws.drives.meta.size();
    ws.drives.drive_factors.assign(2u * nd, 0.0);
    for (size_t d = 0; d < nd; ++d) {
        const auto &m = ws.drives.meta[d];
        double re_f = 0.0, im_f = 0.0;
        if (m.kind == 0u) {
            const double env = eval_drive_envelope_cpu(m, ws.drives.table_t, ws.drives.table_v, time_s);
            re_f = std::cos(2.0 * kPi * m.frequency_hz * time_s + m.phase_rad) * env;
        } else if (m.kind == 1u) {
            if (time_s >= m.t0_s) {
                const double dt = time_s - m.t0_s;
                re_f = (1.0 - std::exp(-dt / std::max(m.tau_rise_s, 1.0e-30))) *
                       std::exp(-dt / std::max(m.tau_cool_s, 1.0e-30));
            }
        } else if (m.kind == 2u) {
            if (m.frequency_hz == 0.0 && m.phase_rad == 0.0) {
                re_f = 1.0;
            } else {
                const double ang = 2.0 * kPi * m.frequency_hz * time_s + m.phase_rad;
                re_f = std::cos(ang);
                im_f = -std::sin(ang);
            }
        }
        ws.drives.drive_factors[2u * d + 0u] = re_f;
        ws.drives.drive_factors[2u * d + 1u] = im_f;
    }

    if (!ws.drives.ghost_entries.empty()) {
        std::fill(ws.dyn_ghost_traction.begin(), ws.dyn_ghost_traction.end(), 0.0);
        for (const auto &e : ws.drives.ghost_entries) {
            const double re_f = ws.drives.drive_factors[2u * e.drive_idx + 0u];
            const double im_f = ws.drives.drive_factors[2u * e.drive_idx + 1u];
            ws.dyn_ghost_traction[2u * e.ghost_idx + 0u] += re_f * e.re_tp + im_f * e.im_tp;
            ws.dyn_ghost_traction[2u * e.ghost_idx + 1u] += re_f * e.re_tq + im_f * e.im_tq;
        }
    }
    if (!ws.drives.cell_entries.empty()) {
        std::fill(ws.cell_drive_stress.begin(), ws.cell_drive_stress.end(), 0.0);
        for (const auto &e : ws.drives.cell_entries) {
            const double g = ws.drives.drive_factors[2u * e.drive_idx + 0u];
            if (g != 0.0) {
                const double s = g * e.peak_iso_stress_pa;
                ws.cell_drive_stress[6u * e.cell_idx + 0u] += s;
                ws.cell_drive_stress[6u * e.cell_idx + 1u] += s;
                ws.cell_drive_stress[6u * e.cell_idx + 2u] += s;
            }
        }
    }
}

void apply_drive_face_forces_cpu(CpuHpcWorkspace &ws) {
    if (ws.drives.face_entries.empty()) return;
    for (const auto &e : ws.drives.face_entries) {
        const double re_f = ws.drives.drive_factors[2u * e.drive_idx + 0u];
        const double im_f = ws.drives.drive_factors[2u * e.drive_idx + 1u];
        const double val = re_f * e.re_force_n + im_f * e.im_force_n;
        if (val == 0.0) continue;
        if (e.axis == 0u) {
            if (ws.faces_x[e.face_idx].active && !ws.faces_x[e.face_idx].is_dirichlet) {
                ws.fx[e.face_idx] += val;
            }
        } else if (e.axis == 1u) {
            if (ws.faces_y[e.face_idx].active && !ws.faces_y[e.face_idx].is_dirichlet) {
                ws.fy[e.face_idx] += val;
            }
        } else {
            if (ws.faces_z[e.face_idx].active && !ws.faces_z[e.face_idx].is_dirichlet) {
                ws.fz[e.face_idx] += val;
            }
        }
    }
}

/* ── Portable 64x8x8 Brick-Blocked OpenMP Fallback Kernels (Algebraically Identical to AVX-512) ── */

void verlet_half_kick1_drift_portable(
    uint32_t nx, uint32_t ny, uint32_t nz,
    uint32_t pitch_x, uint32_t pitch_y, uint32_t pad_x,
    const CpuFaceInfo *faces,
    const double *u_in, const double *v_in, const double *f_in,
    double *u_out, double *v_out,
    double dt_sub,
    bool thermal_active, double temperature_k, uint64_t seed,
    uint32_t step_id, uint64_t face_id_offset)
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
                    const uint64_t z_pad = (static_cast<uint64_t>(iz) + 1u) * pitch_y * pitch_x;
                    const uint64_t z_cmp = static_cast<uint64_t>(iz) * ny * nx;
                    for (uint32_t iy = y0; iy < y1; ++iy) {
                        const uint64_t row_pad = z_pad + (static_cast<uint64_t>(iy) + 1u) * pitch_x + pad_x;
                        const uint64_t row_cmp = z_cmp + static_cast<uint64_t>(iy) * nx;
                        for (uint32_t ix = bx; ix < x1; ++ix) {
                            const uint64_t f = row_cmp + ix;
                            const uint64_t p = row_pad + ix;
                            const auto &info = faces[f];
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
                                const double noise = thermal_active
                                    ? deterministic_thermal_impulse_cpu(
                                          true, temperature_k, seed, step_id, 1u,
                                          face_id_offset + f, info.thermal_mass_damping, info.mass, dt_sub)
                                    : 0.0;
                                const double v_half =
                                    ((1.0 - c_half) * v_in[p] + (half_dt / info.mass) * f_in[f] + noise) /
                                    (1.0 + c_half);
                                v_out[p] = v_half;
                                u_out[p] = u_in[p] + dt_sub * v_half;
                            }
                        }
                    }
                }
            }
        }
    }
}

void verlet_half_kick2_portable(
    uint32_t nx, uint32_t ny, uint32_t nz,
    uint32_t pitch_x, uint32_t pitch_y, uint32_t pad_x,
    const CpuFaceInfo *faces,
    const double *f_in,
    double *v_io,
    double dt_sub,
    bool thermal_active, double temperature_k, uint64_t seed,
    uint32_t step_id, uint64_t face_id_offset)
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
                    const uint64_t z_pad = (static_cast<uint64_t>(iz) + 1u) * pitch_y * pitch_x;
                    const uint64_t z_cmp = static_cast<uint64_t>(iz) * ny * nx;
                    for (uint32_t iy = y0; iy < y1; ++iy) {
                        const uint64_t row_pad = z_pad + (static_cast<uint64_t>(iy) + 1u) * pitch_x + pad_x;
                        const uint64_t row_cmp = z_cmp + static_cast<uint64_t>(iy) * nx;
                        for (uint32_t ix = bx; ix < x1; ++ix) {
                            const uint64_t f = row_cmp + ix;
                            const auto &info = faces[f];
                            if (info.active && !info.is_dirichlet) {
                                const uint64_t p = row_pad + ix;
                                const double gamma = info.rayleigh_damping + info.abl_damping +
                                                     info.impedance_normal / info.mass;
                                const double c_half = 0.25 * gamma * dt_sub;
                                const double noise = thermal_active
                                    ? deterministic_thermal_impulse_cpu(
                                          true, temperature_k, seed, step_id, 2u,
                                          face_id_offset + f, info.thermal_mass_damping, info.mass, dt_sub)
                                    : 0.0;
                                v_io[p] = ((1.0 - c_half) * v_io[p] + (half_dt / info.mass) * f_in[f] + noise) /
                                          (1.0 + c_half);
                            }
                        }
                    }
                }
            }
        }
    }
}

void compute_normal_strains_brick_portable(
    const CpuPaddedDims &dims,
    const uint16_t *mat_mask,
    const double *ux, const double *uy, const double *uz,
    bool plane_stress_2d,
    double *out_exx, double *out_eyy, double *out_ezz)
{
    const uint32_t nx = dims.nx, ny = dims.ny, nz = dims.nz;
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
                    }
                }
            }
        }
    }
}

void compute_edge_kinematics_cpu(
    const CpuHpcWorkspace &ws,
    const double *ux, const double *uy, const double *uz,
    const double *ghost_eps,
    bool homogeneous_dirichlet,
    double *out_eps[3],
    double *out_omega[3])
{
    for (int fam = 0; fam < 3; ++fam) {
        const uint64_t ne = ws.n_edges[fam];
        if (ne == 0u) continue;
        const auto &edges = ws.edges[fam];
        double *oe = out_eps[fam];
        double *ow = (out_omega != nullptr) ? out_omega[fam] : nullptr;

#if defined(FULLMAG_FDM_HAS_OPENMP) && FULLMAG_FDM_HAS_OPENMP
        #pragma omp parallel for schedule(static)
#endif
        for (uint64_t ei = 0; ei < ne; ++ei) {
            const auto &e = edges[ei];
            if (e.kind == kEdgeAir) {
                oe[ei] = 0.0;
                if (ow != nullptr) ow[ei] = 0.0;
                continue;
            }
            double g1 = 0.0, g2 = 0.0;
            edge_known_gammas_cpu(e, ws.dims, ux, uy, uz, homogeneous_dirichlet, g1, g2);
            double eps = 0.0, omg = 0.0;
            if (e.kind == kEdgeInterior || e.kind == kEdgeDirichletQ ||
                e.kind == kEdgeDirichletP || e.kind == kEdgeCornerBothDirichlet) {
                eps = 0.5 * (g1 + g2);
                omg = 0.5 * (g1 - g2);
            } else if (e.kind == kEdgeGhostQ) {
                eps = (ghost_eps != nullptr && e.ghost_idx >= 0) ? ghost_eps[e.ghost_idx] : 0.0;
                omg = eps - g2;
            } else if (e.kind == kEdgeGhostP) {
                eps = (ghost_eps != nullptr && e.ghost_idx >= 0) ? ghost_eps[e.ghost_idx] : 0.0;
                omg = g1 - eps;
            } else if (e.kind == kEdgeCornerBothFree) {
                eps = (ghost_eps != nullptr && e.ghost_idx >= 0) ? ghost_eps[e.ghost_idx] : 0.0;
                omg = 0.0;
            }
            oe[ei] = eps;
            if (ow != nullptr) ow[ei] = omg;
        }

        if (ow != nullptr) {
#if defined(FULLMAG_FDM_HAS_OPENMP) && FULLMAG_FDM_HAS_OPENMP
            #pragma omp parallel for schedule(static)
#endif
            for (uint64_t ei = 0; ei < ne; ++ei) {
                const auto &e = edges[ei];
                if (e.kind == kEdgeCornerBothFree && e.opp_edge_idx >= 0) {
                    ow[ei] = ow[e.opp_edge_idx];
                }
            }
        }
    }
}

void compute_cell_strains_and_rotations_cpu(
    CpuHpcWorkspace &ws,
    const double *ux, const double *uy, const double *uz,
    const double *edge_eps_yz, const double *edge_eps_xz, const double *edge_eps_xy,
    const double *edge_omg_yz, const double *edge_omg_xz, const double *edge_omg_xy,
    double *out_cell_e_voigt,
    double *out_cell_omega)
{
    const uint64_t nc = ws.n_cells;
    if (ws.scratch_exx.size() != nc) {
        ws.scratch_exx.assign(nc, 0.0);
        ws.scratch_eyy.assign(nc, 0.0);
        ws.scratch_ezz.assign(nc, 0.0);
    }
    double *exx = ws.scratch_exx.data();
    double *eyy = ws.scratch_eyy.data();
    double *ezz = ws.scratch_ezz.data();
    if (cpu_supports_avx512()) {
        compute_normal_strains_brick_avx512(
            ws.dims, ws.material_id_mask.data(), ux, uy, uz,
            ws.plane_stress_2d, exx, eyy, ezz);
    } else {
        compute_normal_strains_brick_portable(
            ws.dims, ws.material_id_mask.data(), ux, uy, uz,
            ws.plane_stress_2d, exx, eyy, ezz);
    }

    const uint32_t nx = ws.nx, ny = ws.ny, nz = ws.nz;
    const uint32_t ey_yz = ws.fy_ny, ex_xz = ws.fx_nx, ex_xy = ws.fx_nx, ey_xy = ws.fy_ny;

#if defined(FULLMAG_FDM_HAS_OPENMP) && FULLMAG_FDM_HAS_OPENMP
    #pragma omp parallel for schedule(static)
#endif
    for (uint64_t c = 0; c < nc; ++c) {
        if (ws.material_id_mask[c] == 0u) {
            for (int k = 0; k < 6; ++k) out_cell_e_voigt[6u * c + k] = 0.0;
            if (out_cell_omega != nullptr) {
                out_cell_omega[3u * c + 0u] = 0.0;
                out_cell_omega[3u * c + 1u] = 0.0;
                out_cell_omega[3u * c + 2u] = 0.0;
            }
            continue;
        }
        const uint32_t ix = static_cast<uint32_t>(c % nx);
        const uint32_t iy = static_cast<uint32_t>((c / nx) % ny);
        const uint32_t iz = static_cast<uint32_t>(c / (static_cast<uint64_t>(nx) * ny));
        const uint32_t ixp = ws.periodic[0] ? ((ix + 1u) % nx) : (ix + 1u);
        const uint32_t iyp = ws.periodic[1] ? ((iy + 1u) % ny) : (iy + 1u);
        const uint32_t izp = ws.periodic[2] ? ((iz + 1u) % nz) : (iz + 1u);

        auto e_yz = [&](uint32_t y_, uint32_t z_) -> uint64_t {
            return (static_cast<uint64_t>(z_) * ey_yz + y_) * nx + ix;
        };
        auto e_xz = [&](uint32_t x_, uint32_t z_) -> uint64_t {
            return (static_cast<uint64_t>(z_) * ny + iy) * ex_xz + x_;
        };
        auto e_xy = [&](uint32_t x_, uint32_t y_) -> uint64_t {
            return (static_cast<uint64_t>(iz) * ey_xy + y_) * ex_xy + x_;
        };

        const uint64_t xy0 = e_xy(ix, iy), xy1 = e_xy(ixp, iy), xy2 = e_xy(ix, iyp), xy3 = e_xy(ixp, iyp);
        const double g_xy = 0.5 * (edge_eps_xy[xy0] + edge_eps_xy[xy1] + edge_eps_xy[xy2] + edge_eps_xy[xy3]);

        double g_yz = 0.0, g_xz = 0.0;
        double omg_yz = 0.0, omg_xz = 0.0, omg_xy = 0.0;
        if (out_cell_omega != nullptr && edge_omg_xy != nullptr) {
            omg_xy = 0.25 * (edge_omg_xy[xy0] + edge_omg_xy[xy1] + edge_omg_xy[xy2] + edge_omg_xy[xy3]);
        }
        if (!ws.plane_stress_2d) {
            const uint64_t yz0 = e_yz(iy, iz), yz1 = e_yz(iyp, iz), yz2 = e_yz(iy, izp), yz3 = e_yz(iyp, izp);
            const uint64_t xz0 = e_xz(ix, iz), xz1 = e_xz(ixp, iz), xz2 = e_xz(ix, izp), xz3 = e_xz(ixp, izp);
            g_yz = 0.5 * (edge_eps_yz[yz0] + edge_eps_yz[yz1] + edge_eps_yz[yz2] + edge_eps_yz[yz3]);
            g_xz = 0.5 * (edge_eps_xz[xz0] + edge_eps_xz[xz1] + edge_eps_xz[xz2] + edge_eps_xz[xz3]);
            if (out_cell_omega != nullptr && edge_omg_yz != nullptr && edge_omg_xz != nullptr) {
                omg_yz = 0.25 * (edge_omg_yz[yz0] + edge_omg_yz[yz1] + edge_omg_yz[yz2] + edge_omg_yz[yz3]);
                omg_xz = 0.25 * (edge_omg_xz[xz0] + edge_omg_xz[xz1] + edge_omg_xz[xz2] + edge_omg_xz[xz3]);
            }
        }
        out_cell_e_voigt[6u * c + 0u] = exx[c];
        out_cell_e_voigt[6u * c + 1u] = eyy[c];
        out_cell_e_voigt[6u * c + 2u] = ezz[c];
        out_cell_e_voigt[6u * c + 3u] = g_yz;
        out_cell_e_voigt[6u * c + 4u] = g_xz;
        out_cell_e_voigt[6u * c + 5u] = g_xy;
        if (out_cell_omega != nullptr) {
            out_cell_omega[3u * c + 0u] = omg_yz;
            out_cell_omega[3u * c + 1u] = omg_xz;
            out_cell_omega[3u * c + 2u] = omg_xy;
        }
    }
}

/* PR 2 (v2.1) Pillar 1: Exact cell-averaged lattice vorticity Omega_lat = 0.5 * curl(v) [rad/s]
 * Reuses the exact staggered edge-rotation stencil (incl. ghost & CornerBothFree edges) with
 * zero per-step heap allocations via mutable pre-allocated ws.scratch_edge_v_omega[3]. */
void compute_cell_omega_lat_from_v_cpu(
    const CpuHpcWorkspace &ws,
    const double *vx, const double *vy, const double *vz,
    const double *ghost_edot,
    double *out_omega_lat)
{
    const uint64_t nc = ws.n_cells;
    if (out_omega_lat == nullptr || nc == 0u) return;
    if (vx == nullptr || vy == nullptr || vz == nullptr) {
        std::fill(out_omega_lat, out_omega_lat + 3u * nc, 0.0);
        return;
    }

    for (int fam = 0; fam < 3; ++fam) {
        const uint64_t ne = ws.n_edges[fam];
        if (ws.scratch_edge_v_omega[fam].size() != ne) {
            ws.scratch_edge_v_omega[fam].assign(ne, 0.0);
        }
        if (ne == 0u) continue;
        const auto &edges = ws.edges[fam];
        double *ow = ws.scratch_edge_v_omega[fam].data();

#if defined(FULLMAG_FDM_HAS_OPENMP) && FULLMAG_FDM_HAS_OPENMP
        #pragma omp parallel for schedule(static)
#endif
        for (uint64_t ei = 0; ei < ne; ++ei) {
            const auto &e = edges[ei];
            if (e.kind == kEdgeAir) {
                ow[ei] = 0.0;
                continue;
            }
            double g1 = 0.0, g2 = 0.0;
            edge_known_gammas_cpu(e, ws.dims, vx, vy, vz, /*homogeneous_dirichlet=*/true, g1, g2);
            double omg = 0.0;
            if (e.kind == kEdgeInterior || e.kind == kEdgeDirichletQ ||
                e.kind == kEdgeDirichletP || e.kind == kEdgeCornerBothDirichlet) {
                omg = 0.5 * (g1 - g2);
            } else if (e.kind == kEdgeGhostQ) {
                const double ed = (ghost_edot != nullptr && e.ghost_idx >= 0) ? ghost_edot[e.ghost_idx] : 0.0;
                omg = ed - g2;
            } else if (e.kind == kEdgeGhostP) {
                const double ed = (ghost_edot != nullptr && e.ghost_idx >= 0) ? ghost_edot[e.ghost_idx] : 0.0;
                omg = g1 - ed;
            }
            ow[ei] = omg;
        }

#if defined(FULLMAG_FDM_HAS_OPENMP) && FULLMAG_FDM_HAS_OPENMP
        #pragma omp parallel for schedule(static)
#endif
        for (uint64_t ei = 0; ei < ne; ++ei) {
            const auto &e = edges[ei];
            if (e.kind == kEdgeCornerBothFree && e.opp_edge_idx >= 0) {
                ow[ei] = ow[e.opp_edge_idx];
            }
        }
    }

    const uint32_t nx = ws.nx, ny = ws.ny, nz = ws.nz;
    const uint32_t ey_yz = ws.fy_ny, ex_xz = ws.fx_nx, ex_xy = ws.fx_nx, ey_xy = ws.fy_ny;
    const double *ow_yz = ws.scratch_edge_v_omega[kEdgeYz].data();
    const double *ow_xz = ws.scratch_edge_v_omega[kEdgeXz].data();
    const double *ow_xy = ws.scratch_edge_v_omega[kEdgeXy].data();

#if defined(FULLMAG_FDM_HAS_OPENMP) && FULLMAG_FDM_HAS_OPENMP
    #pragma omp parallel for schedule(static)
#endif
    for (uint64_t c = 0; c < nc; ++c) {
        if (ws.material_id_mask[c] == 0u) {
            out_omega_lat[3u * c + 0u] = 0.0;
            out_omega_lat[3u * c + 1u] = 0.0;
            out_omega_lat[3u * c + 2u] = 0.0;
            continue;
        }
        const uint32_t ix = static_cast<uint32_t>(c % nx);
        const uint32_t iy = static_cast<uint32_t>((c / nx) % ny);
        const uint32_t iz = static_cast<uint32_t>(c / (static_cast<uint64_t>(nx) * ny));
        const uint32_t ixp = ws.periodic[0] ? ((ix + 1u) % nx) : (ix + 1u);
        const uint32_t iyp = ws.periodic[1] ? ((iy + 1u) % ny) : (iy + 1u);
        const uint32_t izp = ws.periodic[2] ? ((iz + 1u) % nz) : (iz + 1u);

        auto e_yz = [&](uint32_t y_, uint32_t z_) -> uint64_t {
            return (static_cast<uint64_t>(z_) * ey_yz + y_) * nx + ix;
        };
        auto e_xz = [&](uint32_t x_, uint32_t z_) -> uint64_t {
            return (static_cast<uint64_t>(z_) * ny + iy) * ex_xz + x_;
        };
        auto e_xy = [&](uint32_t x_, uint32_t y_) -> uint64_t {
            return (static_cast<uint64_t>(iz) * ey_xy + y_) * ex_xy + x_;
        };

        const double dot_om_xy = 0.25 * (ow_xy[e_xy(ix, iy)] + ow_xy[e_xy(ixp, iy)] +
                                         ow_xy[e_xy(ix, iyp)] + ow_xy[e_xy(ixp, iyp)]);
        double dot_om_yz = 0.0, dot_om_xz = 0.0;
        if (!ws.plane_stress_2d) {
            dot_om_yz = 0.25 * (ow_yz[e_yz(iy, iz)] + ow_yz[e_yz(iyp, iz)] +
                                ow_yz[e_yz(iy, izp)] + ow_yz[e_yz(iyp, izp)]);
            dot_om_xz = 0.25 * (ow_xz[e_xz(ix, iz)] + ow_xz[e_xz(ixp, iz)] +
                                ow_xz[e_xz(ix, izp)] + ow_xz[e_xz(ixp, izp)]);
        }
        /* Omega = 0.5 * curl(v) = (-dot_omega_yz, +dot_omega_xz, -dot_omega_xy) */
        out_omega_lat[3u * c + 0u] = -dot_om_yz;
        out_omega_lat[3u * c + 1u] = +dot_om_xz;
        out_omega_lat[3u * c + 2u] = -dot_om_xy;
    }
}

void compute_cell_stresses_cpu(
    const CpuHpcWorkspace &ws,
    const double *cell_e_voigt,
    const double *cell_edot_voigt,
    const double *cell_omega,
    const double *m_mech,
    const double *cell_drive_stress,
    bool use_viscous,
    bool viscous_only,
    bool linear_homogeneous_only,
    double linear_viscous_ratio,
    bool include_static_loads,
    double *out_cell_sigma_norm,
    double *out_cell_anis_shear,
    double *out_cell_mel_rot,
    bool use_c_red = false,
    const double *cell_sigma_edh = nullptr,
    const double *extra_cell_stress = nullptr)
{
    const uint64_t nc = ws.n_cells;
    const double *static_stress = ws.static_cell_stress_voigt.empty()
                                  ? nullptr : ws.static_cell_stress_voigt.data();

#if defined(FULLMAG_FDM_HAS_OPENMP) && FULLMAG_FDM_HAS_OPENMP
    #pragma omp parallel for schedule(static)
#endif
    for (uint64_t c = 0; c < nc; ++c) {
        const uint16_t mid = ws.material_id_mask[c];
        if (mid == 0u) {
            if (out_cell_sigma_norm) {
                out_cell_sigma_norm[3u * c + 0u] = 0.0;
                out_cell_sigma_norm[3u * c + 1u] = 0.0;
                out_cell_sigma_norm[3u * c + 2u] = 0.0;
            }
            if (out_cell_anis_shear) {
                out_cell_anis_shear[3u * c + 0u] = 0.0;
                out_cell_anis_shear[3u * c + 1u] = 0.0;
                out_cell_anis_shear[3u * c + 2u] = 0.0;
            }
            if (out_cell_mel_rot) {
                out_cell_mel_rot[3u * c + 0u] = 0.0;
                out_cell_mel_rot[3u * c + 1u] = 0.0;
                out_cell_mel_rot[3u * c + 2u] = 0.0;
            }
            continue;
        }

        const auto &mat = ws.materials[mid];
        const double th = ws.theta_cell[c];
        double e[6]{};
        if (!viscous_only && cell_e_voigt != nullptr) {
            for (int k = 0; k < 6; ++k) e[k] = cell_e_voigt[6u * c + k];
        }
        double ed[6]{};
        const bool eval_visc = (viscous_only || use_viscous) && mat.has_kv;
        if (eval_visc) {
            if (linear_viscous_ratio > 0.0 && !viscous_only) {
                for (int k = 0; k < 6; ++k) ed[k] = linear_viscous_ratio * e[k];
            } else if (cell_edot_voigt != nullptr) {
                for (int k = 0; k < 6; ++k) ed[k] = cell_edot_voigt[6u * c + k];
            }
        }

        double p_src[6]{};
        if (!viscous_only && !linear_homogeneous_only) {
            if (m_mech != nullptr) {
                magnetic_cell_stress(mat, ws.magnetic_quadrature(), c, m_mech, p_src);
            }
            if (cell_drive_stress != nullptr) {
                for (int k = 0; k < 6; ++k) p_src[k] += cell_drive_stress[6u * c + k];
            }
            if (include_static_loads && static_stress != nullptr) {
                for (int k = 0; k < 6; ++k) p_src[k] += static_stress[6u * c + k];
            }
        }
        if (!viscous_only && extra_cell_stress != nullptr) {
            for (int k = 0; k < 6; ++k) p_src[k] += extra_cell_stress[6u * c + k];
        }

        double sr_shape[3] = {0.0, 0.0, 0.0};
        if (!viscous_only && mat.include_shape_rotation && m_mech != nullptr) {
            const double om_loc[3] = {
                (cell_omega != nullptr) ? cell_omega[3u * c + 0u] : 0.0,
                (cell_omega != nullptr) ? cell_omega[3u * c + 1u] : 0.0,
                (cell_omega != nullptr) ? cell_omega[3u * c + 2u] : 0.0,
            };
            double e_shape_dummy = 0.0;
            double ss_shape[6]{};
            eval_shape_rotation_cell_cpu(
                mat, ws.magnetic_quadrature(), c, m_mech, e, om_loc,
                linear_homogeneous_only, e_shape_dummy, ss_shape, sr_shape);
            for (int k = 0; k < 6; ++k) p_src[k] += ss_shape[k];
        }

        if (out_cell_mel_rot != nullptr) {
            double sr_out[3] = {sr_shape[0], sr_shape[1], sr_shape[2]};
            if (!viscous_only && mat.include_rotation && m_mech != nullptr && cell_omega != nullptr) {
                const double om[3] = {cell_omega[3u * c + 0u], cell_omega[3u * c + 1u], cell_omega[3u * c + 2u]};
                double sr[3]{};
                magnetic_cell_rotation(mat, ws.magnetic_quadrature(), c, m_mech, om, sr);
                if (linear_homogeneous_only) {
                    const double om0[3] = {0.0, 0.0, 0.0};
                    double sr0[3]{};
                    magnetic_cell_rotation(mat, ws.magnetic_quadrature(), c, m_mech, om0, sr0);
                    for (int k = 0; k < 3; ++k) sr_out[k] += sr[k] - sr0[k];
                } else {
                    for (int k = 0; k < 3; ++k) sr_out[k] += sr[k];
                }
            }
            if (!viscous_only && !linear_homogeneous_only && cell_sigma_edh != nullptr) {
                for (int k = 0; k < 3; ++k) sr_out[k] += cell_sigma_edh[3u * c + k];
            }
            out_cell_mel_rot[3u * c + 0u] = sr_out[0];
            out_cell_mel_rot[3u * c + 1u] = sr_out[1];
            out_cell_mel_rot[3u * c + 2u] = sr_out[2];
        }

        if (ws.plane_stress_2d) {
            const double ea[3] = {e[0], e[1], e[5]};
            const double eda[3] = {ed[0], ed[1], ed[5]};
            double sa[3] = {p_src[0], p_src[1], p_src[5]};
            if (!viscous_only) {
                double inv_soo[3]{};
                if (!linear_homogeneous_only || extra_cell_stress != nullptr) {
                    const double s_oo[3] = {p_src[2], p_src[3], p_src[4]};
                    for (int i = 0; i < 3; ++i)
                        for (int j = 0; j < 3; ++j) inv_soo[i] += mat.ps2d_c_oo_inv[i][j] * s_oo[j];
                }
                for (int i = 0; i < 3; ++i) {
                    if (!linear_homogeneous_only || extra_cell_stress != nullptr) {
                        for (int j = 0; j < 3; ++j) sa[i] -= mat.ps2d_c_io[i][j] * inv_soo[j];
                    }
                    for (int j = 0; j < 3; ++j) {
                        const double w = ((i == 2 && j < 2) || (i < 2 && j == 2)) ? th : 1.0;
                        sa[i] += w * mat.ps2d_c_in_eff[i][j] * ea[j];
                    }
                }
            }
            double shear_anis = sa[2] - (viscous_only ? 0.0 : mat.ps2d_c_in_eff[2][2] * ea[2]);
            if (eval_visc) {
                double sv[3]{};
                for (int i = 0; i < 3; ++i)
                    for (int j = 0; j < 3; ++j) {
                        const double w = ((i == 2 && j < 2) || (i < 2 && j == 2)) ? th : 1.0;
                        sv[i] += w * mat.ps2d_eta_in_eff[i][j] * eda[j];
                    }
                sa[0] += sv[0];
                sa[1] += sv[1];
                shear_anis += sv[2] - mat.ps2d_eta_in_eff[2][2] * eda[2];
            }
            if (out_cell_sigma_norm) {
                out_cell_sigma_norm[3u * c + 0u] = sa[0];
                out_cell_sigma_norm[3u * c + 1u] = sa[1];
                out_cell_sigma_norm[3u * c + 2u] = 0.0;
            }
            if (out_cell_anis_shear) {
                out_cell_anis_shear[3u * c + 0u] = 0.0;
                out_cell_anis_shear[3u * c + 1u] = 0.0;
                out_cell_anis_shear[3u * c + 2u] = shear_anis;
            }
            continue;
        }

        const auto &c_norm_mat = use_c_red ? mat.c_red_voigt : mat.c_voigt;
        if (out_cell_sigma_norm != nullptr) {
            for (int a = 0; a < 3; ++a) {
                double s = p_src[a];
                if (!viscous_only) {
                    for (int j = 0; j < 3; ++j) s += c_norm_mat[a][j] * e[j];
                    if (mat.has_aniso_coupling) {
                        for (int j = 3; j < 6; ++j) s += th * mat.delta_c_anis[a][j] * e[j];
                    }
                }
                if (eval_visc) {
                    for (int j = 0; j < 3; ++j) s += mat.eta_voigt[a][j] * ed[j];
                    if (mat.has_aniso_kv) {
                        for (int j = 3; j < 6; ++j) s += th * mat.delta_eta_anis[a][j] * ed[j];
                    }
                }
                out_cell_sigma_norm[3u * c + a] = s;
            }
        }
        if (out_cell_anis_shear != nullptr) {
            for (int a = 0; a < 3; ++a) {
                const int row = a + 3;
                double sh = p_src[row];
                if (!viscous_only && mat.has_aniso_coupling) {
                    double sum = 0.0;
                    for (int j = 0; j < 6; ++j) sum += mat.delta_c_anis[row][j] * e[j];
                    sh += th * sum;
                }
                if (eval_visc && mat.has_aniso_kv) {
                    double sum = 0.0;
                    for (int j = 0; j < 6; ++j) sum += mat.delta_eta_anis[row][j] * ed[j];
                    sh += th * sum;
                }
                out_cell_anis_shear[3u * c + a] = sh;
            }
        }
    }
}

void compute_edge_stresses_cpu(
    const CpuHpcWorkspace &ws,
    const double *edge_eps[3],
    const double *edge_edot[3],
    const double *cell_anis_shear,
    const double *cell_mel_rot,
    bool use_viscous,
    bool viscous_only,
    double linear_viscous_ratio,
    double *out_sigma_sym[3],
    double *out_sigma_rot[3])
{
    for (int fam = 0; fam < 3; ++fam) {
        const uint64_t ne = ws.n_edges[fam];
        if (ne == 0u) continue;
        const auto &edges = ws.edges[fam];
        const double *eeps = edge_eps[fam];
        const double *eedot = (edge_edot != nullptr) ? edge_edot[fam] : nullptr;
        double *osym = out_sigma_sym[fam];
        double *orot = out_sigma_rot[fam];

#if defined(FULLMAG_FDM_HAS_OPENMP) && FULLMAG_FDM_HAS_OPENMP
        #pragma omp parallel for schedule(static)
#endif
        for (uint64_t ei = 0; ei < ne; ++ei) {
            const auto &e = edges[ei];
            if (e.kind == kEdgeAir || e.n_mech == 0u) {
                osym[ei] = 0.0;
                orot[ei] = 0.0;
                continue;
            }
            const double inv_n = 1.0 / static_cast<double>(e.n_mech);
            double sum_sym = 0.0, sum_rot = 0.0;
            for (uint8_t k = 0; k < e.n_mech; ++k) {
                const int32_t c = e.cells[k];
                if (c < 0) continue;
                sum_sym += cell_anis_shear[3u * c + fam];
                if (!viscous_only && cell_mel_rot != nullptr) {
                    sum_rot += cell_mel_rot[3u * c + fam];
                }
            }
            if (!viscous_only && cell_mel_rot != nullptr) {
                for (uint8_t k = 0; k < e.opp_corner_count; ++k) {
                    const int32_t cc = e.opp_corner_cells[k];
                    if (cc >= 0) sum_rot += cell_mel_rot[3u * cc + fam];
                }
            }
            double s_sym = inv_n * sum_sym;
            if (!viscous_only) s_sym += 2.0 * e.c_eff * eeps[ei];
            if ((viscous_only || use_viscous) && e.eta_eff > 0.0) {
                const double ed = (linear_viscous_ratio > 0.0 && !viscous_only)
                                  ? (linear_viscous_ratio * eeps[ei])
                                  : ((eedot != nullptr) ? eedot[ei] : 0.0);
                s_sym += 2.0 * e.eta_eff * ed;
            }
            osym[ei] = s_sym;
            orot[ei] = (e.kind == kEdgeCornerBothFree || viscous_only) ? 0.0 : (inv_n * sum_rot);
        }
    }
}

/* ── Deterministic, Race-Free, Atomic-Free Face Force Assembly (CSR Gather!) ── */
void assemble_nodal_forces_deterministic_cpu(
    const CpuHpcWorkspace &ws,
    const double *cell_sigma_norm,
    const double *edge_sig_sym[3],
    const double *edge_sig_rot[3],
    const double *dyn_ghost_traction,
    bool has_dyn_traction,
    bool include_static_loads,
    double *out_fx,
    double *out_fy,
    double *out_fz)
{
    const double areas[3] = {ws.vc * ws.inv_dx, ws.vc * ws.inv_dy, ws.vc * ws.inv_dz};
    const CpuFaceInfo *face_arrs[3] = {ws.faces_x.data(), ws.faces_y.data(), ws.faces_z.data()};
    const uint64_t face_counts[3] = {ws.n_fx, ws.n_fy, ws.n_fz};
    double *out_arrs[3] = {out_fx, out_fy, out_fz};

    for (uint8_t ax = 0; ax < 3u; ++ax) {
        if (ws.plane_stress_2d && ax == 2u) {
            std::fill(out_fz, out_fz + ws.n_fz, 0.0);
            continue;
        }
        const uint64_t nf = face_counts[ax];
        const auto *faces = face_arrs[ax];
        const auto &offs = ws.face_edge_off[ax];
        const auto &links = ws.face_edge_links[ax];
        const double area = areas[ax];
        double *fout = out_arrs[ax];

#if defined(FULLMAG_FDM_HAS_OPENMP) && FULLMAG_FDM_HAS_OPENMP
        #pragma omp parallel for schedule(static)
#endif
        for (uint64_t f = 0; f < nf; ++f) {
            const auto &info = faces[f];
            if (!info.active || info.is_dirichlet) {
                fout[f] = 0.0;
                continue;
            }
            double force = include_static_loads ? info.static_force_n : 0.0;
            const double sp = (info.c_plus >= 0) ? cell_sigma_norm[3u * info.c_plus + ax] : 0.0;
            const double sm = (info.c_minus >= 0) ? cell_sigma_norm[3u * info.c_minus + ax] : 0.0;
            force += area * (sp - sm);

            const uint32_t b = offs[f];
            const uint32_t e = offs[f + 1u];
            for (uint32_t k = b; k < e; ++k) {
                const auto &lnk = links[k];
                const auto &ed = ws.edges[lnk.family][lnk.edge_idx];
                if (!lnk.is_traction) {
                    const double s_sym = edge_sig_sym[lnk.family][lnk.edge_idx];
                    const double s_rot = edge_sig_rot[lnk.family][lnk.edge_idx];
                    const double s = lnk.is_q_axis ? (s_sym - s_rot) : (s_sym + s_rot);
                    force += lnk.coeff * s;
                } else {
                    const double dt_val = (has_dyn_traction && ed.ghost_idx >= 0)
                        ? dyn_ghost_traction[2u * ed.ghost_idx + (lnk.is_q_axis ? 1u : 0u)]
                        : 0.0;
                    const double st_val = include_static_loads
                        ? (lnk.is_q_axis ? ed.static_t_q_on_p : ed.static_t_p_on_q)
                        : 0.0;
                    const double t_tot = st_val + dt_val;
                    if (t_tot != 0.0) force += lnk.coeff * t_tot;
                }
            }
            fout[f] = force;
        }
    }
}

/* ── Unified Boundary Ghost Closure (Exact Uncoupled + Coupled Variant A -> B PCG) ── */
bool solve_boundary_ghost_closure_cpu(
    CpuHpcWorkspace &ws,
    const double *ux, const double *uy, const double *uz,
    const double *vx, const double *vy, const double *vz,
    const double *m_mech,
    double dt_step,
    bool use_visc_bdf,
    bool viscous_only,
    bool linear_homogeneous_only,
    double linear_viscous_ratio,
    bool homogeneous_dirichlet,
    bool include_static_loads,
    bool has_dyn_traction,
    bool has_cell_drive,
    std::vector<double> &ghost_eps_out,
    const double *cell_sigma_edh = nullptr,
    const double *extra_cell_stress = nullptr)
{
    const uint32_t ng = ws.n_ghost;
    ghost_eps_out.assign(ng, 0.0);
    if (ng == 0u) return true;

    const bool use_linear_visc = !viscous_only && ws.has_any_kv && linear_viscous_ratio > 0.0;
    const bool use_bdf_visc = !viscous_only && !use_linear_visc && use_visc_bdf && ws.has_any_kv && dt_step > 0.0;
    const bool bdf_use_2 = use_bdf_visc && can_use_bdf2_cpu(ws, dt_step);
    const double bdf_alpha_over_dt = use_bdf_visc ? ((bdf_use_2 ? 1.5 : 1.0) / dt_step) : 0.0;
    const bool use_any_visc = viscous_only || use_linear_visc || use_bdf_visc;

    bool has_any_aniso_kv = false;
    for (size_t i = 1; i < ws.materials.size(); ++i) {
        if (ws.materials[i].has_aniso_kv) { has_any_aniso_kv = true; break; }
    }
    const bool has_barnett_on_ghost = !viscous_only && !linear_homogeneous_only && (cell_sigma_edh != nullptr);
    const bool has_shape_on_ghost = !viscous_only && ws.has_any_shape_rotation && m_mech != nullptr;
    const bool has_rot_on_ghost =
        (!viscous_only && ws.include_rotation && m_mech != nullptr) ||
        has_shape_on_ghost || has_barnett_on_ghost;
    const bool has_aniso_on_ghost = (!viscous_only && ws.has_any_aniso_coupling) ||
                                    (use_any_visc && has_any_aniso_kv) ||
                                    (ws.plane_stress_2d && ws.has_any_aniso_coupling);

    const double *cell_drv_ptr = (has_cell_drive && !viscous_only && !linear_homogeneous_only)
                                 ? ws.cell_drive_stress.data() : nullptr;
    const double *static_stress = ws.static_cell_stress_voigt.empty()
                                  ? nullptr : ws.static_cell_stress_voigt.data();

    /* Fast path: exact uncoupled closed-form closure */
    if (!has_aniso_on_ghost && !has_rot_on_ghost) {
        if (viscous_only || (linear_homogeneous_only && extra_cell_stress == nullptr)) return true;
#if defined(FULLMAG_FDM_HAS_OPENMP) && FULLMAG_FDM_HAS_OPENMP
        #pragma omp parallel for schedule(static)
#endif
        for (uint32_t gi = 0; gi < ng; ++gi) {
            const auto &gref = ws.ghost_edges[gi];
            const auto &e = ws.edges[gref.family][gref.edge_idx];
            const uint32_t shear_v = (gref.family == kEdgeYz) ? 3u : ((gref.family == kEdgeXz) ? 4u : 5u);
            double sig_mel_in = 0.0;
            for (uint8_t k = 0; k < e.n_mech; ++k) {
                const int32_t c = e.cells[k];
                if (c < 0) continue;
                const uint16_t mid = ws.material_id_mask[c];
                if (mid == 0u) continue;
                const auto &mat = ws.materials[mid];
                double p_src[6]{};
                if (!linear_homogeneous_only) {
                    if (m_mech != nullptr) {
                        magnetic_cell_stress(mat, ws.magnetic_quadrature(), c, m_mech, p_src);
                    }
                    if (cell_drv_ptr != nullptr) {
                        for (int j = 0; j < 6; ++j) p_src[j] += cell_drv_ptr[6u * c + j];
                    }
                    if (include_static_loads && static_stress != nullptr) {
                        for (int j = 0; j < 6; ++j) p_src[j] += static_stress[6u * c + j];
                    }
                }
                if (extra_cell_stress != nullptr) {
                    for (int j = 0; j < 6; ++j) p_src[j] += extra_cell_stress[6u * c + j];
                }
                if (ws.plane_stress_2d && gref.family == kEdgeXy) {
                    const double s_oo[3] = {p_src[2], p_src[3], p_src[4]};
                    double inv_soo[3]{};
                    for (int i = 0; i < 3; ++i)
                        for (int j = 0; j < 3; ++j) inv_soo[i] += mat.ps2d_c_oo_inv[i][j] * s_oo[j];
                    double corr = 0.0;
                    for (int j = 0; j < 3; ++j) corr += mat.ps2d_c_io[2][j] * inv_soo[j];
                    sig_mel_in += (p_src[5] - corr);
                } else {
                    sig_mel_in += p_src[shear_v];
                }
            }
            const double inv_n = (e.n_mech > 0u) ? (1.0 / static_cast<double>(e.n_mech)) : 1.0;
            sig_mel_in *= inv_n;

            double t_target = 0.0;
            if (!linear_homogeneous_only) {
                double tp_lk = 0.0, tq_lk = 0.0;
                lk_tangential_tractions_cpu(e, ws.dims, vx, vy, vz, tp_lk, tq_lk);
                const double dtp = has_dyn_traction ? ws.dyn_ghost_traction[2u * gi + 0u] : 0.0;
                const double dtq = has_dyn_traction ? ws.dyn_ghost_traction[2u * gi + 1u] : 0.0;
                const double tp = (include_static_loads ? gref.static_t_p_on_q : 0.0) + dtp + tp_lk;
                const double tq = (include_static_loads ? gref.static_t_q_on_p : 0.0) + dtq + tq_lk;

                if (e.kind == kEdgeGhostQ) t_target = static_cast<double>(e.sign_q) * tp;
                else if (e.kind == kEdgeGhostP) t_target = static_cast<double>(e.sign_p) * tq;
                else t_target = 0.5 * (static_cast<double>(e.sign_q) * tp + static_cast<double>(e.sign_p) * tq);
            }

            const double r_np1 = t_target - sig_mel_in;
            if (use_bdf_visc && e.eta_eff > 0.0 && dt_step > 0.0) {
                ghost_eps_out[gi] = bdf_step_scalar_cpu(
                    e.c_eff, e.eta_eff, r_np1,
                    ws.bdf2_hist[2u * gi + 0u], ws.bdf2_hist[2u * gi + 1u], dt_step, bdf_use_2);
            } else {
                const double denom = 2.0 * e.c_eff + (use_linear_visc ? (2.0 * linear_viscous_ratio * e.eta_eff) : 0.0);
                ghost_eps_out[gi] = (denom > 0.0) ? (r_np1 / denom) : 0.0;
            }
        }
        return true;
    }

    /* Coupled surface ghost system K_gg * gamma = r_g: Variant A (damped Jacobi) -> Variant B (exact PCG)
     * Uses strictly pre-allocated workspace scratch buffers (zero hot-loop heap allocations!). */
    if (ws.scratch_zero_x.alloc_count < ws.u.x.alloc_count) {
        ws.scratch_zero_x.allocate_uninitialized(ws.u.x.count);
        numa_first_touch_zero_1d(ws.scratch_zero_x);
    }
    if (ws.scratch_zero_y.alloc_count < ws.u.y.alloc_count) {
        ws.scratch_zero_y.allocate_uninitialized(ws.u.y.count);
        numa_first_touch_zero_1d(ws.scratch_zero_y);
    }
    if (ws.scratch_zero_z.alloc_count < ws.u.z.alloc_count) {
        ws.scratch_zero_z.allocate_uninitialized(ws.u.z.count);
        numa_first_touch_zero_1d(ws.scratch_zero_z);
    }
    if (ws.ghost_g_edot.size() != ng) ws.ghost_g_edot.assign(ng, 0.0);
    for (int f = 0; f < 3; ++f) {
        if (ws.ghost_e_eps[f].size() != ws.n_edges[f]) ws.ghost_e_eps[f].assign(ws.n_edges[f], 0.0);
        if (has_rot_on_ghost && ws.ghost_e_omg[f].size() != ws.n_edges[f]) ws.ghost_e_omg[f].assign(ws.n_edges[f], 0.0);
        if (use_bdf_visc && ws.ghost_e_edot[f].size() != ws.n_edges[f]) ws.ghost_e_edot[f].assign(ws.n_edges[f], 0.0);
    }
    if (ws.ghost_c_eps.size() != 6u * ws.n_cells) ws.ghost_c_eps.assign(6u * ws.n_cells, 0.0);
    if (use_bdf_visc && ws.ghost_c_edot.size() != 6u * ws.n_cells) ws.ghost_c_edot.assign(6u * ws.n_cells, 0.0);
    if (has_rot_on_ghost && ws.ghost_c_omg.size() != 3u * ws.n_cells) ws.ghost_c_omg.assign(3u * ws.n_cells, 0.0);
    if (ws.ghost_c_anis.size() != 3u * ws.n_cells) ws.ghost_c_anis.assign(3u * ws.n_cells, 0.0);
    if (has_rot_on_ghost && ws.ghost_c_rot.size() != 3u * ws.n_cells) ws.ghost_c_rot.assign(3u * ws.n_cells, 0.0);

    const double *zero_x = ws.scratch_zero_x.data();
    const double *zero_y = ws.scratch_zero_y.data();
    const double *zero_z = ws.scratch_zero_z.data();
    auto &g_edot = ws.ghost_g_edot;
    auto *e_eps = ws.ghost_e_eps;
    auto *e_omg = ws.ghost_e_omg;
    auto *e_edot = ws.ghost_e_edot;
    auto &c_eps = ws.ghost_c_eps;
    auto &c_edot = ws.ghost_c_edot;
    auto &c_omg = ws.ghost_c_omg;
    auto &c_anis = ws.ghost_c_anis;
    auto &c_rot = ws.ghost_c_rot;

    auto eval_grad = [&](const std::vector<double> &gamma_in,
                         const double *ux_in, const double *uy_in, const double *uz_in,
                         bool include_rhs,
                         std::vector<double> &grad_out) {
        if (grad_out.size() != ng) grad_out.resize(ng);
        std::fill(grad_out.begin(), grad_out.end(), 0.0);
        const bool hom_dir = homogeneous_dirichlet || !include_rhs;
        double *ep_ptrs[3] = {e_eps[0].data(), e_eps[1].data(), e_eps[2].data()};
        double *om_ptrs[3] = {
            has_rot_on_ghost ? e_omg[0].data() : nullptr,
            has_rot_on_ghost ? e_omg[1].data() : nullptr,
            has_rot_on_ghost ? e_omg[2].data() : nullptr,
        };
        compute_edge_kinematics_cpu(ws, ux_in, uy_in, uz_in, gamma_in.data(), hom_dir,
                                    ep_ptrs, has_rot_on_ghost ? om_ptrs : nullptr);
        compute_cell_strains_and_rotations_cpu(
            ws, ux_in, uy_in, uz_in,
            e_eps[0].data(), e_eps[1].data(), e_eps[2].data(),
            om_ptrs[0], om_ptrs[1], om_ptrs[2],
            c_eps.data(), has_rot_on_ghost ? c_omg.data() : nullptr);

        const double *edot_edge_ptrs[3] = {nullptr, nullptr, nullptr};
        const double *cell_edot_ptr = nullptr;
        if (viscous_only) {
            edot_edge_ptrs[0] = e_eps[0].data();
            edot_edge_ptrs[1] = e_eps[1].data();
            edot_edge_ptrs[2] = e_eps[2].data();
            cell_edot_ptr = c_eps.data();
        } else if (use_bdf_visc) {
            const double alpha_dt = (bdf_use_2 ? 1.5 : 1.0) / dt_step;
            for (uint32_t gi = 0; gi < ng; ++gi) {
                if (!include_rhs) {
                    g_edot[gi] = alpha_dt * gamma_in[gi];
                } else {
                    const double en = ws.bdf2_hist[2u * gi + 0u];
                    const double enm1 = ws.bdf2_hist[2u * gi + 1u];
                    g_edot[gi] = bdf_use_2
                        ? ((3.0 * gamma_in[gi] - 4.0 * en + enm1) / (2.0 * dt_step))
                        : ((gamma_in[gi] - en) / dt_step);
                }
            }
            const double *vx_eff = (include_rhs && vx != nullptr) ? vx : zero_x;
            const double *vy_eff = (include_rhs && vy != nullptr) ? vy : zero_y;
            const double *vz_eff = (include_rhs && vz != nullptr) ? vz : zero_z;
            double *ed_ptrs[3] = {e_edot[0].data(), e_edot[1].data(), e_edot[2].data()};
            compute_edge_kinematics_cpu(ws, vx_eff, vy_eff, vz_eff, g_edot.data(), true, ed_ptrs, nullptr);
            compute_cell_strains_and_rotations_cpu(
                ws, vx_eff, vy_eff, vz_eff,
                e_edot[0].data(), e_edot[1].data(), e_edot[2].data(),
                nullptr, nullptr, nullptr, c_edot.data(), nullptr);
            edot_edge_ptrs[0] = e_edot[0].data();
            edot_edge_ptrs[1] = e_edot[1].data();
            edot_edge_ptrs[2] = e_edot[2].data();
            cell_edot_ptr = c_edot.data();
        }

        const bool lin_hom = !include_rhs || linear_homogeneous_only || viscous_only;
        const bool inc_stat = include_static_loads && include_rhs && !viscous_only && !linear_homogeneous_only;
        const double *drv_eff = (include_rhs && !viscous_only && !linear_homogeneous_only) ? cell_drv_ptr : nullptr;
        const double *edh_eff = (include_rhs && !viscous_only && !linear_homogeneous_only) ? cell_sigma_edh : nullptr;
        const double *extra_eff = (include_rhs && !viscous_only) ? extra_cell_stress : nullptr;
        compute_cell_stresses_cpu(
            ws, c_eps.data(), cell_edot_ptr, has_rot_on_ghost ? c_omg.data() : nullptr,
            m_mech, drv_eff, use_any_visc, viscous_only, lin_hom,
            use_linear_visc ? linear_viscous_ratio : 0.0, inc_stat,
            nullptr, c_anis.data(), has_rot_on_ghost ? c_rot.data() : nullptr,
            /*use_c_red=*/false, edh_eff, extra_eff);

#if defined(FULLMAG_FDM_HAS_OPENMP) && FULLMAG_FDM_HAS_OPENMP
        #pragma omp parallel for schedule(static)
#endif
        for (uint32_t gi = 0; gi < ng; ++gi) {
            const auto &gref = ws.ghost_edges[gi];
            const auto &e = ws.edges[gref.family][gref.edge_idx];
            if (e.kind == kEdgeAir || e.n_mech == 0u) { grad_out[gi] = 0.0; continue; }
            const double inv_n = 1.0 / static_cast<double>(e.n_mech);
            double sum_sym = 0.0, sum_rot = 0.0;
            for (uint8_t k = 0; k < e.n_mech; ++k) {
                const int32_t c = e.cells[k];
                if (c < 0) continue;
                sum_sym += c_anis[3u * c + gref.family];
                if (!viscous_only && has_rot_on_ghost) sum_rot += c_rot[3u * c + gref.family];
            }
            if (!viscous_only && has_rot_on_ghost) {
                for (uint8_t k = 0; k < e.opp_corner_count; ++k) {
                    const int32_t cc = e.opp_corner_cells[k];
                    if (cc >= 0) sum_rot += c_rot[3u * cc + gref.family];
                }
            }
            double s_sym = inv_n * sum_sym;
            if (!viscous_only) s_sym += 2.0 * e.c_eff * e_eps[gref.family][gref.edge_idx];
            if ((viscous_only || use_any_visc) && e.eta_eff > 0.0) {
                const double ed = (use_linear_visc && !viscous_only)
                                  ? (linear_viscous_ratio * e_eps[gref.family][gref.edge_idx])
                                  : ((edot_edge_ptrs[gref.family] != nullptr)
                                         ? edot_edge_ptrs[gref.family][gref.edge_idx] : 0.0);
                s_sym += 2.0 * e.eta_eff * ed;
            }
            const double s_rot = (e.kind == kEdgeCornerBothFree || viscous_only) ? 0.0 : (inv_n * sum_rot);

            double t_target = 0.0;
            if (include_rhs && !viscous_only && !linear_homogeneous_only) {
                double tp_lk = 0.0, tq_lk = 0.0;
                lk_tangential_tractions_cpu(e, ws.dims, vx, vy, vz, tp_lk, tq_lk);
                const double dtp = has_dyn_traction ? ws.dyn_ghost_traction[2u * gi + 0u] : 0.0;
                const double dtq = has_dyn_traction ? ws.dyn_ghost_traction[2u * gi + 1u] : 0.0;
                const double tp = (include_static_loads ? gref.static_t_p_on_q : 0.0) + dtp + tp_lk;
                const double tq = (include_static_loads ? gref.static_t_q_on_p : 0.0) + dtq + tq_lk;
                if (e.kind == kEdgeGhostQ) t_target = static_cast<double>(e.sign_q) * tp;
                else if (e.kind == kEdgeGhostP) t_target = static_cast<double>(e.sign_p) * tq;
                else t_target = 0.5 * (static_cast<double>(e.sign_q) * tp + static_cast<double>(e.sign_p) * tq);
            }
            double lhs_stress = s_sym;
            if (e.kind == kEdgeGhostQ) lhs_stress = s_sym + s_rot;
            else if (e.kind == kEdgeGhostP) lhs_stress = s_sym - s_rot;
            grad_out[gi] = 2.0 * e.volume * (lhs_stress - t_target);
        }
    };

    if (ws.ghost_rhs.size() != ng) {
        ws.ghost_rhs.resize(ng); ws.ghost_diag.resize(ng); ws.ghost_ap.resize(ng);
        ws.ghost_r.resize(ng); ws.ghost_z.resize(ng); ws.ghost_p.resize(ng);
    }
    auto &rhs = ws.ghost_rhs;
    auto &diag = ws.ghost_diag;
    auto &ap = ws.ghost_ap;
    auto &r = ws.ghost_r;
    auto &z = ws.ghost_z;
    auto &p = ws.ghost_p;

    eval_grad(ghost_eps_out, ux, uy, uz, true, rhs);
    const double visc_w = use_linear_visc ? linear_viscous_ratio : bdf_alpha_over_dt;
    for (uint32_t gi = 0; gi < ng; ++gi) {
        const auto &gref = ws.ghost_edges[gi];
        const auto &e = ws.edges[gref.family][gref.edge_idx];
        const double eff_mod = viscous_only ? e.eta_eff : (e.c_eff + visc_w * e.eta_eff);
        double d = 4.0 * e.volume * eff_mod;
        if (d <= 0.0) d = 1.0;
        diag[gi] = d;
        rhs[gi] = -rhs[gi];
        ghost_eps_out[gi] = rhs[gi] / d;
    }

    const double rhs_norm = std::sqrt(std::max(deterministic_tree_dot_f64(rhs.data(), rhs.data(), ng), 0.0));
    constexpr double kGhostRtol = 1.0e-14;
    const double tol = kGhostRtol * rhs_norm;
    if (rhs_norm == 0.0) {
        std::fill(ghost_eps_out.begin(), ghost_eps_out.end(), 0.0);
        return true;
    }

    /* Variant A: 12 damped Jacobi sweeps on K_gg */
    bool converged = false;
    for (int it = 0; it < 12; ++it) {
        eval_grad(ghost_eps_out, zero_x, zero_y, zero_z, false, ap);
        double r2 = 0.0;
        for (uint32_t gi = 0; gi < ng; ++gi) {
            const double ri = rhs[gi] - ap[gi];
            ghost_eps_out[gi] += 0.85 * ri / diag[gi];
            r2 += ri * ri;
        }
        if (std::sqrt(r2) <= tol) { converged = true; break; }
    }

    /* True a-posteriori residual check -> Variant B exact SPD Jacobi-PCG fallback */
    eval_grad(ghost_eps_out, zero_x, zero_y, zero_z, false, ap);
    for (uint32_t gi = 0; gi < ng; ++gi) {
        r[gi] = rhs[gi] - ap[gi];
        z[gi] = r[gi] / diag[gi];
        p[gi] = z[gi];
    }
    double r_norm = std::sqrt(std::max(deterministic_tree_dot_f64(r.data(), r.data(), ng), 0.0));
    if (r_norm <= tol) converged = true;

    if (!converged) {
        double rz = deterministic_tree_dot_f64(r.data(), z.data(), ng);
        const uint32_t max_b = std::min<uint32_t>(std::max<uint32_t>(ng + 32u, 64u), 512u);
        for (uint32_t it = 0; it < max_b; ++it) {
            eval_grad(p, zero_x, zero_y, zero_z, false, ap);
            const double pap = deterministic_tree_dot_f64(p.data(), ap.data(), ng);
            if (!std::isfinite(pap) || pap <= 1.0e-300) break;
            const double alpha = rz / pap;
            for (uint32_t gi = 0; gi < ng; ++gi) {
                ghost_eps_out[gi] += alpha * p[gi];
                r[gi] -= alpha * ap[gi];
                z[gi] = r[gi] / diag[gi];
            }
            r_norm = std::sqrt(std::max(deterministic_tree_dot_f64(r.data(), r.data(), ng), 0.0));
            if (r_norm <= tol) { converged = true; break; }
            const double rz_new = deterministic_tree_dot_f64(r.data(), z.data(), ng);
            const double beta = (std::fabs(rz) > 1.0e-300) ? (rz_new / rz) : 0.0;
            for (uint32_t gi = 0; gi < ng; ++gi) p[gi] = z[gi] + beta * p[gi];
            rz = rz_new;
        }
    }
    if (!converged) {
        std::ostringstream oss;
        oss << "solve_boundary_ghost_closure_cpu: Variant B PCG failed to converge: rel_res="
            << (r_norm / std::max(rhs_norm, 1.0e-300)) << " > " << kGhostRtol;
        ws.last_error = oss.str();
        return false;
    }
    return true;
}

/* ── Portable Thomas & Cyclic-Thomas Fallbacks (matching AVX-512 1-to-1) ── */
void solve_tridiag_col_scalar(
    uint32_t n, const double *diag, const double *off, const double *rhs,
    double *cp, double *dp, double *sol)
{
    if (n == 0u) return;
    if (n == 1u) { sol[0] = (std::fabs(diag[0]) > 1.0e-300) ? (rhs[0] / diag[0]) : 0.0; return; }
    const double inv0 = (std::fabs(diag[0]) > 1.0e-300) ? (1.0 / diag[0]) : 0.0;
    cp[0] = off[0] * inv0;
    dp[0] = rhs[0] * inv0;
    for (uint32_t i = 1u; i < n; ++i) {
        const double ai = off[i - 1u];
        const double m = diag[i] - ai * cp[i - 1u];
        const double inv_m = (std::fabs(m) > 1.0e-300) ? (1.0 / m) : 0.0;
        cp[i] = (i + 1u < n) ? (off[i] * inv_m) : 0.0;
        dp[i] = (rhs[i] - ai * dp[i - 1u]) * inv_m;
    }
    sol[n - 1u] = dp[n - 1u];
    for (int i = static_cast<int>(n) - 2; i >= 0; --i) {
        sol[i] = dp[i] - cp[i] * sol[i + 1];
    }
}

void imex_z_solve_cols_portable(
    uint32_t dim_x, uint32_t dim_y, uint32_t col_len,
    const CpuFaceInfo *faces,
    const double *k_diag, const double *k_off,
    const double *c_diag, const double *c_off,
    bool periodic_z,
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
        double *cp     = rhs_c  + sc;
        double *dp     = cp     + sc;
        double *y_vec  = dp     + sc;
        double *w_diag = y_vec  + sc;
        double *u_vec  = w_diag + sc;
        double *z_vec  = u_vec  + sc;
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
                               half_dt * c_diag[c_base + iz] +
                               half_dt2 * k_diag[c_base + iz];
                    rhs_c[iz] = rhs_compact[f];
                }
                off[iz] = half_dt * c_off[c_base + iz] + half_dt2 * k_off[c_base + iz];
            }
            const double wrap = periodic_z ? off[col_len - 1u] : 0.0;
            if (periodic_z && col_len >= 3u && std::fabs(wrap) > 1.0e-300) {
                const double gamma_sm = -diag[0];
                for (uint32_t iz = 0; iz < col_len; ++iz) { w_diag[iz] = diag[iz]; u_vec[iz] = 0.0; }
                w_diag[0] = diag[0] - gamma_sm;
                w_diag[col_len - 1u] = diag[col_len - 1u] - (wrap * wrap) / gamma_sm;
                u_vec[0] = gamma_sm;
                u_vec[col_len - 1u] = wrap;
                solve_tridiag_col_scalar(col_len, w_diag, off, rhs_c, cp, dp, y_vec);
                solve_tridiag_col_scalar(col_len, w_diag, off, u_vec, cp, dp, z_vec);
                const double num = y_vec[0] + (wrap / gamma_sm) * y_vec[col_len - 1u];
                const double den = 1.0 + z_vec[0] + (wrap / gamma_sm) * z_vec[col_len - 1u];
                const double fact = (std::fabs(den) > 1.0e-300) ? (num / den) : 0.0;
                for (uint32_t iz = 0; iz < col_len; ++iz) {
                    const uint64_t f = static_cast<uint64_t>(iz) * plane_stride + col;
                    sol_compact[f] = y_vec[iz] - fact * z_vec[iz];
                }
            } else {
                if (periodic_z && col_len == 2u && std::fabs(wrap) > 1.0e-300) {
                    off[0] += wrap;
                }
                solve_tridiag_col_scalar(col_len, diag, off, rhs_c, cp, dp, y_vec);
                for (uint32_t iz = 0; iz < col_len; ++iz) {
                    const uint64_t f = static_cast<uint64_t>(iz) * plane_stride + col;
                    sol_compact[f] = y_vec[iz];
                }
            }
        }
    }
}

void imex_apply_vertical_op_cpu(
    uint32_t dim_x, uint32_t dim_y, uint32_t col_len,
    const double *col_diag, const double *col_off,
    bool periodic_z,
    const double *in_compact, double *out_compact)
{
    const uint64_t plane_stride = static_cast<uint64_t>(dim_x) * dim_y;
#if defined(FULLMAG_FDM_HAS_OPENMP) && FULLMAG_FDM_HAS_OPENMP
    #pragma omp parallel for schedule(static)
#endif
    for (uint32_t iy = 0; iy < dim_y; ++iy) {
        for (uint32_t ix = 0; ix < dim_x; ++ix) {
            const uint64_t col = static_cast<uint64_t>(iy) * dim_x + ix;
            const uint64_t c_base = col * col_len;
            const double wrap = periodic_z ? col_off[c_base + col_len - 1u] : 0.0;
            for (uint32_t iz = 0; iz < col_len; ++iz) {
                const uint64_t f = static_cast<uint64_t>(iz) * plane_stride + col;
                double acc = col_diag[c_base + iz] * in_compact[f];
                if (iz > 0u) acc += col_off[c_base + iz - 1u] * in_compact[(static_cast<uint64_t>(iz - 1u)) * plane_stride + col];
                if (iz + 1u < col_len) acc += col_off[c_base + iz] * in_compact[(static_cast<uint64_t>(iz + 1u)) * plane_stride + col];
                if (periodic_z && col_len >= 3u) {
                    if (iz == 0u) acc += wrap * in_compact[(static_cast<uint64_t>(col_len - 1u)) * plane_stride + col];
                    else if (iz + 1u == col_len) acc += wrap * in_compact[col];
                } else if (periodic_z && col_len == 2u) {
                    if (iz == 0u) acc += wrap * in_compact[plane_stride + col];
                    else acc += wrap * in_compact[col];
                }
                out_compact[f] = acc;
            }
        }
    }
}

bool eval_pure_viscous_force_cpu(
    CpuHpcWorkspace &ws,
    const std::vector<double> &vx_comp,
    const std::vector<double> &vy_comp,
    const std::vector<double> &vz_comp,
    std::vector<double> &out_fx,
    std::vector<double> &out_fy,
    std::vector<double> &out_fz)
{
    /* Reuse pre-allocated scratch buffers (zero hot-loop aligned_alloc/madvise/heap allocations!) */
    if (ws.scratch_work_x.alloc_count < ws.u.x.alloc_count) {
        ws.scratch_work_x.allocate_uninitialized(ws.u.x.count);
    }
    if (ws.scratch_work_y.alloc_count < ws.u.y.alloc_count) {
        ws.scratch_work_y.allocate_uninitialized(ws.u.y.count);
    }
    if (ws.scratch_work_z.alloc_count < ws.u.z.alloc_count) {
        ws.scratch_work_z.allocate_uninitialized(ws.u.z.count);
    }
    auto &px = ws.scratch_work_x;
    auto &py = ws.scratch_work_y;
    auto &pz = ws.scratch_work_z;
    numa_first_touch_zero_1d(px);
    numa_first_touch_zero_1d(py);
    numa_first_touch_zero_1d(pz);
#if defined(FULLMAG_FDM_HAS_OPENMP) && FULLMAG_FDM_HAS_OPENMP
    #pragma omp parallel for schedule(static)
#endif
    for (uint64_t f = 0; f < ws.n_fx; ++f) px[ws.dims.compact_fx_to_padded(static_cast<int32_t>(f))] = vx_comp[f];
#if defined(FULLMAG_FDM_HAS_OPENMP) && FULLMAG_FDM_HAS_OPENMP
    #pragma omp parallel for schedule(static)
#endif
    for (uint64_t f = 0; f < ws.n_fy; ++f) py[ws.dims.compact_fy_to_padded(static_cast<int32_t>(f))] = vy_comp[f];
    if (!ws.plane_stress_2d) {
#if defined(FULLMAG_FDM_HAS_OPENMP) && FULLMAG_FDM_HAS_OPENMP
        #pragma omp parallel for schedule(static)
#endif
        for (uint64_t f = 0; f < ws.n_fz; ++f) pz[ws.dims.compact_fz_to_padded(static_cast<int32_t>(f))] = vz_comp[f];
    }

    if (!solve_boundary_ghost_closure_cpu(
            ws, px.data(), py.data(), pz.data(),
            nullptr, nullptr, nullptr, nullptr, 0.0,
            false, true, true, 0.0, true, false, false, false, ws.visc_g)) {
        return false;
    }

    for (int fam = 0; fam < 3; ++fam) {
        if (ws.visc_ee[fam].size() != ws.n_edges[fam]) ws.visc_ee[fam].resize(ws.n_edges[fam]);
        if (ws.visc_esym[fam].size() != ws.n_edges[fam]) ws.visc_esym[fam].resize(ws.n_edges[fam]);
        if (ws.visc_erot[fam].size() != ws.n_edges[fam]) ws.visc_erot[fam].resize(ws.n_edges[fam]);
    }
    if (ws.visc_ce.size() != 6u * ws.n_cells) ws.visc_ce.resize(6u * ws.n_cells);
    if (ws.visc_csn.size() != 3u * ws.n_cells) ws.visc_csn.resize(3u * ws.n_cells);
    if (ws.visc_cas.size() != 3u * ws.n_cells) ws.visc_cas.resize(3u * ws.n_cells);

    double *ep_ptrs[3] = {ws.visc_ee[0].data(), ws.visc_ee[1].data(), ws.visc_ee[2].data()};
    compute_edge_kinematics_cpu(ws, px.data(), py.data(), pz.data(), ws.visc_g.data(), true, ep_ptrs, nullptr);

    compute_cell_strains_and_rotations_cpu(
        ws, px.data(), py.data(), pz.data(),
        ws.visc_ee[0].data(), ws.visc_ee[1].data(), ws.visc_ee[2].data(),
        nullptr, nullptr, nullptr, ws.visc_ce.data(), nullptr);
    compute_cell_stresses_cpu(
        ws, nullptr, ws.visc_ce.data(), nullptr, nullptr, nullptr,
        true, true, true, 0.0, false, ws.visc_csn.data(), ws.visc_cas.data(), nullptr);

    const double *ee_const[3] = {ws.visc_ee[0].data(), ws.visc_ee[1].data(), ws.visc_ee[2].data()};
    double *osym[3] = {ws.visc_esym[0].data(), ws.visc_esym[1].data(), ws.visc_esym[2].data()};
    double *orot[3] = {ws.visc_erot[0].data(), ws.visc_erot[1].data(), ws.visc_erot[2].data()};
    compute_edge_stresses_cpu(ws, ee_const, ee_const, ws.visc_cas.data(), nullptr, true, true, 0.0, osym, orot);

    const double *osym_c[3] = {ws.visc_esym[0].data(), ws.visc_esym[1].data(), ws.visc_esym[2].data()};
    const double *orot_c[3] = {ws.visc_erot[0].data(), ws.visc_erot[1].data(), ws.visc_erot[2].data()};
    if (out_fx.size() != ws.n_fx) out_fx.resize(ws.n_fx);
    if (out_fy.size() != ws.n_fy) out_fy.resize(ws.n_fy);
    if (out_fz.size() != ws.n_fz) out_fz.resize(ws.n_fz);
    assemble_nodal_forces_deterministic_cpu(
        ws, ws.visc_csn.data(), osym_c, orot_c, nullptr, false, false,
        out_fx.data(), out_fy.data(), out_fz.data());
    return true;
}

/* ── Face/Edge Coordinate Helpers for RBM Discovery ── */
void face_world_coords_cpu(
    const CpuHpcWorkspace &ws, uint8_t axis, int32_t f, double out_pos[3])
{
    const uint32_t u = static_cast<uint32_t>(f);
    if (axis == 0u) {
        const uint32_t ix = u % ws.fx_nx;
        const uint32_t rem = u / ws.fx_nx;
        const uint32_t iy = rem % ws.ny;
        const uint32_t iz = rem / ws.ny;
        out_pos[0] = ws.origin[0] + static_cast<double>(ix) * ws.dx;
        out_pos[1] = ws.origin[1] + (static_cast<double>(iy) + 0.5) * ws.dy;
        out_pos[2] = ws.origin[2] + (static_cast<double>(iz) + 0.5) * ws.dz;
    } else if (axis == 1u) {
        const uint32_t ix = u % ws.nx;
        const uint32_t rem = u / ws.nx;
        const uint32_t iy = rem % ws.fy_ny;
        const uint32_t iz = rem / ws.fy_ny;
        out_pos[0] = ws.origin[0] + (static_cast<double>(ix) + 0.5) * ws.dx;
        out_pos[1] = ws.origin[1] + static_cast<double>(iy) * ws.dy;
        out_pos[2] = ws.origin[2] + (static_cast<double>(iz) + 0.5) * ws.dz;
    } else {
        const uint32_t ix = u % ws.nx;
        const uint32_t rem = u / ws.nx;
        const uint32_t iy = rem % ws.ny;
        const uint32_t iz = rem / ws.ny;
        out_pos[0] = ws.origin[0] + (static_cast<double>(ix) + 0.5) * ws.dx;
        out_pos[1] = ws.origin[1] + (static_cast<double>(iy) + 0.5) * ws.dy;
        out_pos[2] = ws.origin[2] + static_cast<double>(iz) * ws.dz;
    }
}

void edge_world_coords_cpu(
    const CpuHpcWorkspace &ws, uint8_t fam, size_t ei, double out_pos[3])
{
    const uint32_t ex = ws.edge_dims[fam][0];
    const uint32_t ey = ws.edge_dims[fam][1];
    const uint32_t ix = static_cast<uint32_t>(ei % ex);
    const uint32_t iy = static_cast<uint32_t>((ei / ex) % ey);
    const uint32_t iz = static_cast<uint32_t>(ei / (static_cast<uint64_t>(ex) * ey));
    out_pos[0] = ws.origin[0] + (static_cast<double>(ix) + ((fam == kEdgeYz) ? 0.5 : 0.0)) * ws.dx;
    out_pos[1] = ws.origin[1] + (static_cast<double>(iy) + ((fam == kEdgeXz) ? 0.5 : 0.0)) * ws.dy;
    out_pos[2] = ws.origin[2] + (static_cast<double>(iz) + ((fam == kEdgeXy) ? 0.5 : 0.0)) * ws.dz;
}

double eval_rbm_candidate_cpu(
    int kind, uint8_t axis, const double pos[3], const double center[3], double span)
{
    const double rx = (pos[0] - center[0]) / span;
    const double ry = (pos[1] - center[1]) / span;
    const double rz = (pos[2] - center[2]) / span;
    switch (kind) {
        case 0: return (axis == 0u) ? 1.0 : 0.0;
        case 1: return (axis == 1u) ? 1.0 : 0.0;
        case 2: return (axis == 2u) ? 1.0 : 0.0;
        case 3: return (axis == 1u) ? -rz : ((axis == 2u) ? ry : 0.0); /* rot x */
        case 4: return (axis == 0u) ? rz : ((axis == 2u) ? -rx : 0.0); /* rot y */
        case 5: return (axis == 0u) ? -ry : ((axis == 1u) ? rx : 0.0); /* rot z */
        default: return 0.0;
    }
}

bool alloc_padded_face_field_cpu(
    const CpuPaddedDims &dims, PaddedFaceFieldCpu &field, std::string &err_out)
{
    const size_t n_fx = static_cast<size_t>(dims.nz_alloc_cell) * dims.pitch_y_cell * dims.pitch_x_fx;
    const size_t n_fy = static_cast<size_t>(dims.nz_alloc_cell) * dims.pitch_y_fy * dims.pitch_x_cell;
    const size_t n_fz = static_cast<size_t>(dims.nz_alloc_fz) * dims.pitch_y_cell * dims.pitch_x_cell;
    if (!field.x.allocate_uninitialized(n_fx) ||
        !field.y.allocate_uninitialized(n_fy) ||
        !field.z.allocate_uninitialized(n_fz)) {
        err_out = "fdm_cpu_native_hpc: 64B-aligned allocation failed";
        return false;
    }
    numa_first_touch_zero_3d(field.x, dims.pitch_x_fx, dims.pitch_y_cell, dims.nz_alloc_cell);
    numa_first_touch_zero_3d(field.y, dims.pitch_x_cell, dims.pitch_y_fy, dims.nz_alloc_cell);
    numa_first_touch_zero_3d(field.z, dims.pitch_x_cell, dims.pitch_y_cell, dims.nz_alloc_fz);
    return true;
}

} // namespace

/* ============================================================================
 * Public CPU HPC Workspace Lifecycle & Operations
 * ============================================================================ */

bool cpu_hpc_workspace_init(
    CpuHpcWorkspace &ws,
    const fullmag_fdm_elastodynamics_desc_v1 &desc,
    const fullmag_fdm_elastodynamics_ext_desc_v1 *ext,
    std::string &err_out)
{
    if (desc.mech_grid.nx == 0u || desc.mech_grid.ny == 0u || desc.mech_grid.nz == 0u ||
        desc.mech_grid.dx <= 0.0 || desc.mech_grid.dy <= 0.0 || desc.mech_grid.dz <= 0.0) {
        err_out = "fdm_cpu_native_hpc: invalid mechanical grid dimensions";
        return false;
    }
    if (desc.layout == FULLMAG_FDM_MECH_LAYOUT_LEBEDEV_4GRID) {
        err_out = "fdm_cpu_native_hpc_unsupported_layout: Lebedev4Grid is not enabled in PR-4";
        return false;
    }

    ws.mode = static_cast<uint32_t>(desc.mode);
    ws.layout = static_cast<uint32_t>(desc.layout);
    ws.solver_requested = (ext && ext->solver_override != 0u)
                          ? ext->solver_override
                          : static_cast<uint32_t>(desc.linear_solver);
    if (ws.mode == FULLMAG_FDM_MECH_MODE_IMPLICIT_HHT) {
        err_out = "fdm_cpu_native_hpc_implicit_hht_unsupported";
        return false;
    }
    if (ws.mode == FULLMAG_FDM_MECH_MODE_QUASISTATIC &&
        ws.solver_requested != FULLMAG_FDM_LINEAR_SOLVER_AUTO &&
        ws.solver_requested != FULLMAG_FDM_LINEAR_SOLVER_DIRECT_CUDSS_MKL) {
        err_out = "fdm_cpu_native_hpc_quasistatic_solver_unsupported: this CPU engine implements PARDISO";
        return false;
    }
    ws.plane_stress_2d = (desc.layout == FULLMAG_FDM_MECH_LAYOUT_PLANE_STRESS_2D) ||
                         (ext != nullptr && ext->plane_stress_2d != 0u);
    ws.include_rotation = (desc.include_rotational_mel != 0u) ||
                          (ext != nullptr && ext->include_rotation != 0u);
    ws.thermal_bath_active = (ext != nullptr && ext->thermal_bath != 0u) ||
                             (desc.thermal_temperature_k > 0.0);
    ws.temperature_k = (ext != nullptr && ext->temperature_k > 0.0)
                       ? ext->temperature_k : desc.thermal_temperature_k;
    ws.thermal_seed = (ext != nullptr && ext->thermal_seed != 0u)
                      ? ext->thermal_seed : desc.thermal_rng_seed;
    ws.cfl_safety = (desc.cfl_safety > 0.0 && desc.cfl_safety <= 1.0) ? desc.cfl_safety : 0.85;
    ws.elastic_rtol = (desc.linear_tol > 0.0) ? desc.linear_tol : 1.0e-12;
    ws.adaptive_u_atol_m = (desc.adaptive_u_atol_m > 0.0) ? desc.adaptive_u_atol_m : 1.0e-13;
    ws.adaptive_u_rtol = (desc.adaptive_u_rtol > 0.0) ? desc.adaptive_u_rtol : 1.0e-6;
    ws.elastic_max_iter = (desc.linear_max_iter > 0u) ? desc.linear_max_iter : 2000u;
    ws.dt_mech_s = (ext != nullptr && ext->dt_mech_s > 0.0) ? ext->dt_mech_s : 0.0;

    ws.nx = desc.mech_grid.nx;
    ws.ny = desc.mech_grid.ny;
    ws.nz = desc.mech_grid.nz;
    ws.dx = desc.mech_grid.dx;
    ws.dy = desc.mech_grid.dy;
    ws.dz = desc.mech_grid.dz;
    ws.inv_dx = 1.0 / ws.dx;
    ws.inv_dy = 1.0 / ws.dy;
    ws.inv_dz = 1.0 / ws.dz;
    ws.vc = ws.dx * ws.dy * ws.dz;
    ws.n_cells = static_cast<uint64_t>(ws.nx) * ws.ny * ws.nz;
    ws.magnetic_sample_count = ws.n_cells;
    if (const auto *q = mel::magnetic_extension(ext)) {
        ws.magnetic_sample_count = q->sample_count;
        ws.magnetic_offsets.assign(q->cell_offsets, q->cell_offsets + ws.n_cells + 1);
        if (q->sample_count) ws.magnetic_samples.assign(q->samples, q->samples + q->sample_count);
    }

    for (int a = 0; a < 3; ++a) {
        ws.origin[a] = (ext != nullptr) ? ext->mech_origin_m[a] : 0.0;
        ws.mag_subgrid_offset[a] = (ext != nullptr) ? ext->mag_subgrid_offset[a] : desc.mag_subgrid_offset[a];
        ws.periodic[a] = 0u;
    }
    if (ext != nullptr && ext->has_periodic_override != 0u) {
        for (int a = 0; a < 3; ++a) ws.periodic[a] = ext->periodic_override[a] ? 1u : 0u;
    } else if (desc.boundary_conditions != nullptr) {
        for (uint32_t i = 0; i < desc.boundary_condition_count; ++i) {
            const auto &bc = desc.boundary_conditions[i];
            if (bc.kind == FULLMAG_FDM_MECH_BC_PERIODIC && bc.face_id < 6u) {
                ws.periodic[bc.face_id / 2u] = 1u;
            }
        }
    }
    if (ws.plane_stress_2d) ws.periodic[2] = 0u;

    ws.fx_nx = ws.periodic[0] ? ws.nx : (ws.nx + 1u);
    ws.fy_ny = ws.periodic[1] ? ws.ny : (ws.ny + 1u);
    ws.fz_nz = ws.periodic[2] ? ws.nz : (ws.nz + 1u);
    ws.n_fx = static_cast<uint64_t>(ws.fx_nx) * ws.ny * ws.nz;
    ws.n_fy = static_cast<uint64_t>(ws.nx) * ws.fy_ny * ws.nz;
    ws.n_fz = static_cast<uint64_t>(ws.nx) * ws.ny * ws.fz_nz;

    /* 64-byte aligned padded dimensions (multiple of 8 doubles, left pad 8, +8 tail safety!) */
    ws.dims.nx = ws.nx;
    ws.dims.ny = ws.ny;
    ws.dims.nz = ws.nz;
    ws.dims.fx_nx = ws.fx_nx;
    ws.dims.fy_ny = ws.fy_ny;
    ws.dims.fz_nz = ws.fz_nz;
    ws.dims.pad_x = kPadXFp64;
    ws.dims.pitch_x_fx = align_up_u32(ws.fx_nx + 2u * kPadXFp64, kSimdLanesFp64);
    ws.dims.pitch_x_cell = align_up_u32(ws.nx + 2u * kPadXFp64, kSimdLanesFp64);
    ws.dims.pitch_y_cell = ws.ny + 2u;
    ws.dims.pitch_y_fy = ws.fy_ny + 2u;
    ws.dims.nz_alloc_cell = ws.nz + 2u;
    ws.dims.nz_alloc_fz = ws.fz_nz + 2u;
    for (int a = 0; a < 3; ++a) ws.dims.periodic[a] = ws.periodic[a];
    ws.dims.inv_dx = ws.inv_dx;
    ws.dims.inv_dy = ws.inv_dy;
    ws.dims.inv_dz = ws.inv_dz;
    ws.dims.vc = ws.vc;

    /* Materials table must be present before validating per-cell material IDs */
    const uint32_t m_count = desc.material_count;
    if (m_count == 0u || desc.materials == nullptr) {
        err_out = "fdm_cpu_native_hpc: missing mechanical material table";
        return false;
    }

    /* Material ID mask (1-based; 0 = air/void; strictly bounds-checked <= material_count) */
    ws.material_id_mask.assign(ws.n_cells, 0u);
    ws.has_omega_air = false;
    if (ext != nullptr && ext->material_id_u16 != nullptr) {
        std::memcpy(ws.material_id_mask.data(), ext->material_id_u16, ws.n_cells * sizeof(uint16_t));
    } else if (desc.material_id != nullptr) {
        for (uint64_t c = 0; c < ws.n_cells; ++c) {
            const uint8_t m = desc.material_id[c];
            const bool active = (desc.domain_mask == nullptr) || (desc.domain_mask[c] != 0u);
            ws.material_id_mask[c] = active ? static_cast<uint16_t>(m) : 0u;
        }
    } else {
        for (uint64_t c = 0; c < ws.n_cells; ++c) {
            const bool active = (desc.domain_mask == nullptr) || (desc.domain_mask[c] != 0u);
            ws.material_id_mask[c] = active ? 1u : 0u;
        }
    }
    for (uint64_t c = 0; c < ws.n_cells; ++c) {
        const uint16_t mid = ws.material_id_mask[c];
        if (mid == 0u) {
            ws.has_omega_air = true;
        } else if (static_cast<uint32_t>(mid) > m_count) {
            std::ostringstream oss;
            oss << "fdm_cpu_native_hpc: material_id[" << c << "]=" << mid
                << " exceeds material_count=" << m_count;
            err_out = oss.str();
            return false;
        }
    }

    /* Materials (1-based; index 0 is void/air) */
    ws.materials.assign(static_cast<size_t>(m_count) + 1u, CpuElasticMaterial{});
    ws.has_any_kv = false;
    ws.has_any_aniso_coupling = false;

    for (uint32_t mid = 1u; mid <= m_count; ++mid) {
        const auto &src = desc.materials[mid - 1u];
        CpuElasticMaterial mat{};
        mat.material_id = mid;
        mat.rho = src.density_kg_m3;
        mat.alpha_m = src.rayleigh_gamma_inv_s;
        mat.b1 = src.b_mel_sym_pa[0];
        mat.b2 = src.b_mel_sym_pa[1];
        mat.b3 = src.b_mel_sym_pa[2];
        mat.b4 = src.b_mel_sym_pa[3];
        mat.iso_b_pa = src.b_mel_sym_pa[0];
        mat.ms = (ext && ext->mat_ms) ? ext->mat_ms[mid - 1u] : 8.0e5;
        mat.beta_k = (ext && ext->mat_beta_k) ? ext->mat_beta_k[mid - 1u] : 0.0;
        mat.alpha_z = (ext && ext->mat_alpha_z && ext->mat_alpha_z[mid - 1u] > 0.0)
                      ? ext->mat_alpha_z[mid - 1u] : 1.0;
        mat.alpha_kv_z = (ext && ext->mat_alpha_kv_z && ext->mat_alpha_kv_z[mid - 1u] > 0.0)
                         ? ext->mat_alpha_kv_z[mid - 1u] : 2.0;
        mat.delta_kc1_ms = (ext && ext->mat_delta_kc1_ms) ? ext->mat_delta_kc1_ms[mid - 1u] : 0.0;
        mat.theta_c_plan = (ext && ext->mat_theta_c && ext->mat_theta_c[mid - 1u] > 0.0)
                           ? ext->mat_theta_c[mid - 1u] : 1.0;

        if (ext && ext->mat_mel_law_kind) {
            mat.mel_law_kind = ext->mat_mel_law_kind[mid - 1u];
            if (ext->mat_b3) mat.b3 = ext->mat_b3[mid - 1u];
            if (ext->mat_b4) mat.b4 = ext->mat_b4[mid - 1u];
            if (ext->mat_iso_b) mat.iso_b_pa = ext->mat_iso_b[mid - 1u];
        } else if (std::fabs(mat.b1) > 0.0 || std::fabs(mat.b2) > 0.0 ||
                   std::fabs(mat.b3) > 0.0 || std::fabs(mat.b4) > 0.0) {
            if (src.symmetry_class == 2u) mat.mel_law_kind = kMelHexagonal;
            else if (src.symmetry_class == 0u && std::fabs(mat.b1 - mat.b2) <= 1.0e-12 * std::max(std::fabs(mat.b1), 1.0)) {
                mat.mel_law_kind = kMelIsotropic;
            } else {
                mat.mel_law_kind = kMelCubic;
            }
        }
        mat.is_magnetic = (ext && ext->mat_is_ferromagnet)
                          ? ext->mat_is_ferromagnet[mid - 1u]
                          : ((mat.mel_law_kind != kMelNone) ? 1u : 0u);
        mat.include_rotation = (ext && ext->mat_include_rotation)
                               ? ext->mat_include_rotation[mid - 1u]
                               : (ws.include_rotation ? 1u : 0u);
        mat.anisotropy_reference_stress_free = (ext && ext->mat_aniso_ref_stress_free)
                                               ? ext->mat_aniso_ref_stress_free[mid - 1u] : 0u;
        mat.thermal_bath = (ext && ext->mat_thermal_bath)
                           ? ext->mat_thermal_bath[mid - 1u]
                           : (ws.thermal_bath_active ? 1u : 0u);

        if (ext && ext->mat_crystal_rot) {
            for (int r = 0; r < 3; ++r)
                for (int c = 0; c < 3; ++c)
                    mat.crystal_rot[r][c] = ext->mat_crystal_rot[(mid - 1u) * 9u + r * 3 + c];
        } else {
            double n2 = 0.0;
            for (int k = 0; k < 9; ++k) n2 += src.crystal_rot_row_major[k] * src.crystal_rot_row_major[k];
            if (n2 > 0.5) {
                for (int r = 0; r < 3; ++r)
                    for (int c = 0; c < 3; ++c)
                        mat.crystal_rot[r][c] = src.crystal_rot_row_major[r * 3 + c];
            } else {
                mat.crystal_rot[0][0] = mat.crystal_rot[1][1] = mat.crystal_rot[2][2] = 1.0;
            }
        }
        compute_bond_m_sigma_cpu(mat.crystal_rot, mat.bond_m_sigma);

        if (ext && ext->mat_has_uniaxial && ext->mat_has_uniaxial[mid - 1u]) {
            mat.has_uniaxial = 1u;
            mat.ku1 = ext->mat_ku1 ? ext->mat_ku1[mid - 1u] : 0.0;
            mat.ku2 = ext->mat_ku2 ? ext->mat_ku2[mid - 1u] : 0.0;
            if (ext->mat_u_axis) {
                for (int a = 0; a < 3; ++a) mat.u_axis[a] = ext->mat_u_axis[(mid - 1u) * 3u + a];
            }
        }
        if (ext && ext->mat_has_cubic && ext->mat_has_cubic[mid - 1u]) {
            mat.has_cubic = 1u;
            mat.kc1 = ext->mat_kc1 ? ext->mat_kc1[mid - 1u] : 0.0;
            mat.kc2 = ext->mat_kc2 ? ext->mat_kc2[mid - 1u] : 0.0;
            mat.kc3 = ext->mat_kc3 ? ext->mat_kc3[mid - 1u] : 0.0;
            if (ext->mat_c1) for (int a = 0; a < 3; ++a) mat.c1[a] = ext->mat_c1[(mid - 1u) * 3u + a];
            if (ext->mat_c2) for (int a = 0; a < 3; ++a) mat.c2[a] = ext->mat_c2[(mid - 1u) * 3u + a];
            if (ext->mat_c3) for (int a = 0; a < 3; ++a) mat.c3[a] = ext->mat_c3[(mid - 1u) * 3u + a];
        }

        unpack_upper21_cpu(src.c_voigt_upper_pa, mat.c_voigt);
        unpack_upper21_cpu(src.eta_voigt_upper_pas, mat.eta_voigt);

        double max_c = 0.0, max_c_anis = 0.0, max_eta = 0.0, max_eta_anis = 0.0;
        for (int r = 0; r < 6; ++r) {
            for (int c = 0; c < 6; ++c) {
                max_c = std::max(max_c, std::fabs(mat.c_voigt[r][c]));
                max_eta = std::max(max_eta, std::fabs(mat.eta_voigt[r][c]));
                const bool is_ortho = (r < 3 && c < 3) || (r >= 3 && r == c);
                if (!is_ortho) {
                    mat.delta_c_anis[r][c] = mat.c_voigt[r][c];
                    mat.delta_eta_anis[r][c] = mat.eta_voigt[r][c];
                    max_c_anis = std::max(max_c_anis, std::fabs(mat.c_voigt[r][c]));
                    max_eta_anis = std::max(max_eta_anis, std::fabs(mat.eta_voigt[r][c]));
                }
            }
        }
        mat.has_aniso_coupling = (max_c > 0.0 && max_c_anis > 1.0e-14 * max_c) ? 1u : 0u;
        mat.has_kv = (max_eta > 0.0) ? 1u : 0u;
        mat.has_aniso_kv = (max_eta > 0.0 && max_eta_anis > 1.0e-14 * max_eta) ? 1u : 0u;
        if (mat.has_kv) ws.has_any_kv = true;
        if (mat.has_aniso_coupling) ws.has_any_aniso_coupling = true;
        if (mat.include_rotation) ws.include_rotation = true;
        if (mat.thermal_bath) ws.thermal_bath_active = true;

        double c_diag_max = 0.0;
        for (int r = 0; r < 6; ++r) c_diag_max = std::max(c_diag_max, mat.c_voigt[r][r]);
        mat.v_max = std::sqrt(std::max(c_diag_max, 0.0) / std::max(mat.rho, 1.0e-30));

        if (ws.plane_stress_2d) build_plane_stress_condensation_cpu(mat);
        (void)compute_volumetric_deviatoric_split_cpu(mat);
        ws.materials[mid] = mat;
    }

    if (ws.plane_stress_2d && (desc.mode == FULLMAG_FDM_MECH_MODE_VERLET_SUBCYC ||
            desc.mode == FULLMAG_FDM_MECH_MODE_IMEX_Z_HEVI || desc.mode == FULLMAG_FDM_MECH_MODE_IMPLICIT_HHT) &&
        !mel::validate_plane_stress_viscosity(ws.materials, ws.material_id_mask, mel::magnetic_extension(ext),
            ext ? ext->mat_is_ferromagnet : nullptr, ext ? ext->drive_cell_entries : nullptr,
            ext ? ext->drive_cell_count : 0u, ext ? ext->drive_meta : nullptr, ext ? ext->drive_meta_count : 0u, err_out)) return false;

    /* Fallback CFL dt_mech_s when caller binds via C ABI without ext->dt_mech_s */
    if (!(ws.dt_mech_s > 0.0)) {
        const bool z_implicit = ws.plane_stress_2d || (ws.mode == FULLMAG_FDM_MECH_MODE_IMEX_Z_HEVI);
        const double inv_h2 = ws.inv_dx * ws.inv_dx + ws.inv_dy * ws.inv_dy +
                              (z_implicit ? 0.0 : (ws.inv_dz * ws.inv_dz));
        const double inv_h = std::sqrt(std::max(inv_h2, 1.0e-30));
        double dt_cfl = std::numeric_limits<double>::infinity();
        for (uint32_t mid = 1u; mid <= m_count; ++mid) {
            const auto &mat = ws.materials[mid];
            if (mat.rho <= 0.0) continue;
            if (mat.v_max > 0.0) dt_cfl = std::min(dt_cfl, 1.0 / (mat.v_max * inv_h));
            if (mat.has_kv && ws.mode != FULLMAG_FDM_MECH_MODE_IMEX_Z_HEVI) {
                double eta_f2 = 0.0;
                for (int r = 0; r < 6; ++r)
                    for (int c = 0; c < 6; ++c) eta_f2 += mat.eta_voigt[r][c] * mat.eta_voigt[r][c];
                const double nu_max = std::sqrt(eta_f2) / mat.rho;
                if (nu_max > 0.0) dt_cfl = std::min(dt_cfl, 0.25 / (nu_max * inv_h2));
            }
        }
        ws.dt_mech_s = (std::isfinite(dt_cfl) && dt_cfl > 0.0) ? (ws.cfl_safety * dt_cfl) : 1.0e-13;
    }

    /* Parse boundary conditions + ADE-CFS-PML axes */
    struct BcSpec {
        uint32_t kind = 0;
        uint32_t owner_mat = 0;
        uint8_t faces[6]{};
        double vec[3]{};
        double z_p = 0.0;
        double z_s = 0.0;
    };
    std::vector<BcSpec> bcs;
    bcs.reserve(desc.boundary_condition_count);
    ws.pml = CpuAdeCfsPmlState{};
    std::vector<PmlBounds> pml_extents;
    double max_v_global = 0.0;
    for (uint32_t mid = 1u; mid <= m_count; ++mid) max_v_global = std::max(max_v_global, ws.materials[mid].v_max);

    for (uint32_t i = 0; i < desc.boundary_condition_count; ++i) {
        const auto &b = desc.boundary_conditions[i];
        BcSpec spec{};
        spec.kind = (ext && ext->bc_kind_override) ? ext->bc_kind_override[i] : static_cast<uint32_t>(b.kind);
        spec.owner_mat = (ext && ext->bc_owner_material_id) ? ext->bc_owner_material_id[i] : 0u;
        if (ext && ext->bc_faces_mask) {
            for (int f = 0; f < 6; ++f) spec.faces[f] = ext->bc_faces_mask[i * 6u + f];
        } else if (b.face_id < 6u) {
            spec.faces[b.face_id] = 1u;
        }
        if (ext && ext->bc_vec_values) {
            for (int a = 0; a < 3; ++a) spec.vec[a] = ext->bc_vec_values[i * 3u + a];
        } else {
            for (int a = 0; a < 3; ++a) spec.vec[a] = b.prescribed_value[a];
        }
        if (ext && ext->bc_impedance_vals) {
            spec.z_p = ext->bc_impedance_vals[i * 2u + 0u];
            spec.z_s = ext->bc_impedance_vals[i * 2u + 1u];
        } else {
            spec.z_p = b.prescribed_value[0];
            spec.z_s = b.prescribed_value[1];
        }

        if (spec.kind == FULLMAG_FDM_MECH_BC_ADE_CFS_PML) {
            for (int f = 0; f < 6; ++f) {
                if (!spec.faces[f]) continue;
                const int ax = f / 2;
                if (ws.periodic[ax]) continue;
                ws.pml.enabled = true;
                const double h_ax = (ax == 0) ? ws.dx : ((ax == 1) ? ws.dy : ws.dz);
                const double width = (ext && ext->bc_pml_width_m && ext->bc_pml_width_m[i] > 0.0)
                                     ? ext->bc_pml_width_m[i]
                                     : (std::max(b.absorber_cells, 1u) * h_ax);
                const double r0 = (b.target_reflection > 0.0)
                                  ? std::min(std::max(b.target_reflection, 1.0e-12), 0.5) : 1.0e-6;
                const double p_ord = 3.0;
                const double d_max = -(p_ord + 1.0) * std::max(max_v_global, 1.0) * std::log(r0) /
                                     (2.0 * std::max(width, 1.0e-15));
                const double alpha_max = (b.cfs_f0_hz > 0.0) ? (2.0 * kPi * b.cfs_f0_hz) : 0.0;
                if (pml_extents.empty()) {
                    pml_extents = pml_bounds(ws.material_id_mask, m_count, ws.origin,
                        {ws.nx, ws.ny, ws.nz}, {ws.dx, ws.dy, ws.dz}, ext && ext->bc_owner_material_id);
                }
                const bool plus = (f % 2) != 0;
                if (spec.owner_mat >= pml_extents.size() ||
                    !std::isfinite(pml_extents[spec.owner_mat][plus][ax])) {
                    err_out = "fdm_cpu_native_hpc: empty or unknown PML material";
                    return false;
                }
                ws.pml.axes[ax].push_back({spec.owner_mat, plus,
                    pml_extents[spec.owner_mat][plus][ax], width, d_max, alpha_max});
            }
        }
        bcs.push_back(spec);
    }

    auto eval_boundary_face_bc = [&](
        uint32_t axis, int8_t outward_sign, uint16_t mat_id, uint32_t shear_voigt,
        bool &is_dir_norm, double &u_dir_norm, double &t_norm_pa, double &z_norm_pa_s_m,
        bool &is_dir_tang, double u_dir_tang[3], double t_tang_pa[3], double &z_tang_pa_s_m)
    {
        is_dir_norm = false; u_dir_norm = 0.0; t_norm_pa = 0.0; z_norm_pa_s_m = 0.0;
        is_dir_tang = false;
        u_dir_tang[0] = u_dir_tang[1] = u_dir_tang[2] = 0.0;
        t_tang_pa[0] = t_tang_pa[1] = t_tang_pa[2] = 0.0;
        z_tang_pa_s_m = 0.0;
        const uint32_t face_code = axis * 2u + (outward_sign > 0 ? 1u : 0u);
        for (const auto &bc : bcs) {
            if (!bc.faces[face_code]) continue;
            if (bc.owner_mat != 0u && bc.owner_mat != static_cast<uint32_t>(mat_id)) continue;
            switch (bc.kind) {
                case FULLMAG_FDM_MECH_BC_CLAMPED:
                    is_dir_norm = true; u_dir_norm = 0.0;
                    is_dir_tang = true;
                    u_dir_tang[0] = u_dir_tang[1] = u_dir_tang[2] = 0.0;
                    break;
                case kBcKindPrescribedDisp:
                    is_dir_norm = true; u_dir_norm = bc.vec[axis];
                    is_dir_tang = true;
                    u_dir_tang[0] = bc.vec[0]; u_dir_tang[1] = bc.vec[1]; u_dir_tang[2] = bc.vec[2];
                    break;
                case FULLMAG_FDM_MECH_BC_ROLLER_SYM:
                    is_dir_norm = true; u_dir_norm = 0.0;
                    break;
                case FULLMAG_FDM_MECH_BC_TRACTION_DRIVE:
                    t_norm_pa += bc.vec[axis];
                    t_tang_pa[0] += bc.vec[0]; t_tang_pa[1] += bc.vec[1]; t_tang_pa[2] += bc.vec[2];
                    break;
                case kBcKindLysmerKuhlemeyer: {
                    double zp = bc.z_p, zs = bc.z_s;
                    if (zp <= 0.0 || zs <= 0.0) {
                        const auto &mat = ws.materials[mat_id];
                        const double c_nn = mat.c_voigt[axis][axis];
                        const uint32_t sh_a = (shear_voigt >= 3u && shear_voigt <= 5u)
                                              ? shear_voigt
                                              : ((axis == 2u) ? 4u : 5u);
                        const double c_ss = mat.c_voigt[sh_a][sh_a];
                        if (zp <= 0.0) zp = std::sqrt(std::max(mat.rho * c_nn, 0.0));
                        if (zs <= 0.0) zs = std::sqrt(std::max(mat.rho * c_ss, 0.0));
                    }
                    z_norm_pa_s_m += zp;
                    z_tang_pa_s_m += zs;
                    break;
                }
                default:
                    break;
            }
        }
    };

    auto cell_idx = [&](uint32_t ix, uint32_t iy, uint32_t iz) -> int32_t {
        return static_cast<int32_t>((static_cast<uint64_t>(iz) * ws.ny + iy) * ws.nx + ix);
    };
    auto fx_idx = [&](uint32_t ix, uint32_t iy, uint32_t iz) -> int32_t {
        return static_cast<int32_t>((static_cast<uint64_t>(iz) * ws.ny + iy) * ws.fx_nx + ix);
    };
    auto fy_idx = [&](uint32_t ix, uint32_t iy, uint32_t iz) -> int32_t {
        return static_cast<int32_t>((static_cast<uint64_t>(iz) * ws.fy_ny + iy) * ws.nx + ix);
    };
    auto fz_idx = [&](uint32_t ix, uint32_t iy, uint32_t iz) -> int32_t {
        return static_cast<int32_t>((static_cast<uint64_t>(iz) * ws.ny + iy) * ws.nx + ix);
    };

    /* Connected components via 6-neighbor BFS */
    std::vector<int32_t> cell_comp(ws.n_cells, -1);
    int32_t n_comp = 0;
    std::queue<uint64_t> q_bfs;
    for (uint64_t start = 0; start < ws.n_cells; ++start) {
        if (ws.material_id_mask[start] == 0u || cell_comp[start] >= 0) continue;
        const int32_t cid = n_comp++;
        cell_comp[start] = cid;
        q_bfs.push(start);
        while (!q_bfs.empty()) {
            const uint64_t cur = q_bfs.front(); q_bfs.pop();
            const uint32_t cx = static_cast<uint32_t>(cur % ws.nx);
            const uint32_t cy = static_cast<uint32_t>((cur / ws.nx) % ws.ny);
            const uint32_t cz = static_cast<uint32_t>(cur / (static_cast<uint64_t>(ws.nx) * ws.ny));
            auto try_nbr = [&](uint32_t nx_, uint32_t ny_, uint32_t nz_) {
                const uint64_t nb = (static_cast<uint64_t>(nz_) * ws.ny + ny_) * ws.nx + nx_;
                if (ws.material_id_mask[nb] != 0u && cell_comp[nb] < 0) {
                    cell_comp[nb] = cid;
                    q_bfs.push(nb);
                }
            };
            if (cx > 0) try_nbr(cx - 1, cy, cz); else if (ws.periodic[0]) try_nbr(ws.nx - 1, cy, cz);
            if (cx + 1 < ws.nx) try_nbr(cx + 1, cy, cz); else if (ws.periodic[0]) try_nbr(0, cy, cz);
            if (cy > 0) try_nbr(cx, cy - 1, cz); else if (ws.periodic[1]) try_nbr(cx, ws.ny - 1, cz);
            if (cy + 1 < ws.ny) try_nbr(cx, cy + 1, cz); else if (ws.periodic[1]) try_nbr(cx, 0, cz);
            if (cz > 0) try_nbr(cx, cy, cz - 1); else if (ws.periodic[2]) try_nbr(cx, cy, ws.nz - 1);
            if (cz + 1 < ws.nz) try_nbr(cx, cy, cz + 1); else if (ws.periodic[2]) try_nbr(cx, cy, 0);
        }
    }

    /* Build staggered faces */
    auto build_faces = [&](uint32_t axis, std::vector<CpuFaceInfo> &faces_out,
                           const double *abl_arr, const double *static_force_arr)
    {
        const uint32_t fnx = (axis == 0u) ? ws.fx_nx : ws.nx;
        const uint32_t fny = (axis == 1u) ? ws.fy_ny : ws.ny;
        const uint32_t fnz = (axis == 2u) ? ws.fz_nz : ws.nz;
        const double area = ws.vc / ((axis == 0u) ? ws.dx : ((axis == 1u) ? ws.dy : ws.dz));
        faces_out.assign(static_cast<size_t>(fnx) * fny * fnz, CpuFaceInfo{});

        for (uint32_t iz = 0; iz < fnz; ++iz) {
            for (uint32_t iy = 0; iy < fny; ++iy) {
                for (uint32_t ix = 0; ix < fnx; ++ix) {
                    const uint64_t f = (static_cast<uint64_t>(iz) * fny + iy) * fnx + ix;
                    int32_t cm = -1, cp = -1;
                    if (axis == 0u) {
                        if (ix > 0) cm = cell_idx(ix - 1, iy, iz);
                        else if (ws.periodic[0]) cm = cell_idx(ws.nx - 1, iy, iz);
                        if (ix < ws.nx) cp = cell_idx(ix, iy, iz);
                        else if (ws.periodic[0]) cp = cell_idx(0, iy, iz);
                    } else if (axis == 1u) {
                        if (iy > 0) cm = cell_idx(ix, iy - 1, iz);
                        else if (ws.periodic[1]) cm = cell_idx(ix, ws.ny - 1, iz);
                        if (iy < ws.ny) cp = cell_idx(ix, iy, iz);
                        else if (ws.periodic[1]) cp = cell_idx(ix, 0, iz);
                    } else {
                        if (iz > 0) cm = cell_idx(ix, iy, iz - 1);
                        else if (ws.periodic[2]) cm = cell_idx(ix, iy, ws.nz - 1);
                        if (iz < ws.nz) cp = cell_idx(ix, iy, iz);
                        else if (ws.periodic[2]) cp = cell_idx(ix, iy, 0);
                    }
                    const uint16_t mat_m = (cm >= 0) ? ws.material_id_mask[cm] : 0u;
                    const uint16_t mat_p = (cp >= 0) ? ws.material_id_mask[cp] : 0u;
                    if (mat_m == 0u) cm = -1;
                    if (mat_p == 0u) cp = -1;

                    CpuFaceInfo info{};
                    info.c_minus = cm;
                    info.c_plus = cp;
                    if (cm < 0 && cp < 0) { faces_out[f] = info; continue; }
                    info.active = 1u;
                    info.comp_id = (cm >= 0) ? cell_comp[cm] : cell_comp[cp];
                    if (cm >= 0 && cp >= 0) {
                        info.outward_sign = 0;
                        info.control_volume = ws.vc;
                        const auto &mm = ws.materials[mat_m];
                        const auto &mp = ws.materials[mat_p];
                        info.mass = 0.5 * (mm.rho + mp.rho) * ws.vc;
                        const double rho_sum = mm.rho + mp.rho;
                        const double damping_m = mm.rho * mm.alpha_m;
                        const double damping_p = mp.rho * mp.alpha_m;
                        info.rayleigh_damping = (damping_m + damping_p) / rho_sum;
                        info.thermal_mass_damping = ((mm.thermal_bath ? damping_m : 0.0) +
                                                     (mp.thermal_bath ? damping_p : 0.0)) / rho_sum;
                    } else {
                        const uint16_t mat_a = (cm >= 0) ? mat_m : mat_p;
                        info.outward_sign = (cm >= 0) ? int8_t{+1} : int8_t{-1};
                        info.control_volume = 0.5 * ws.vc;
                        const auto &ma = ws.materials[mat_a];
                        info.mass = 0.5 * ma.rho * ws.vc;
                        info.rayleigh_damping = ma.alpha_m;
                        info.thermal_mass_damping = ma.thermal_bath ? ma.alpha_m : 0.0;

                        bool is_dir_n = false, is_dir_t = false;
                        double u_dir_n = 0.0, t_n = 0.0, z_n = 0.0, z_t = 0.0;
                        double u_dir_t[3]{}, t_t[3]{};
                        eval_boundary_face_bc(axis, info.outward_sign, mat_a, 5u,
                                              is_dir_n, u_dir_n, t_n, z_n,
                                              is_dir_t, u_dir_t, t_t, z_t);
                        info.is_dirichlet = is_dir_n ? 1u : 0u;
                        info.dirichlet_value = u_dir_n;
                        info.static_force_n += area * t_n;
                        info.impedance_normal += area * z_n;
                    }
                    if (ws.plane_stress_2d && axis == 2u) {
                        info.is_dirichlet = 1u;
                        info.dirichlet_value = 0.0;
                    }
                    if (abl_arr != nullptr) info.abl_damping = abl_arr[f];
                    if (static_force_arr != nullptr) info.static_force_n += static_force_arr[f];
                    if (info.active && !info.is_dirichlet && info.static_force_n != 0.0) {
                        ws.has_static_face_loads = true;
                        ws.has_static_load_potential = true;
                    }
                    faces_out[f] = info;
                }
            }
        }
    };

    build_faces(0u, ws.faces_x, ext ? ext->abl_face_x : nullptr, ext ? ext->static_face_force_x : nullptr);
    build_faces(1u, ws.faces_y, ext ? ext->abl_face_y : nullptr, ext ? ext->static_face_force_y : nullptr);
    build_faces(2u, ws.faces_z, ext ? ext->abl_face_z : nullptr, ext ? ext->static_face_force_z : nullptr);

    /* Build 3 staggered edge families (Yz=0, Xz=1, Xy=2) */
    ws.ghost_edges.clear();
    for (uint8_t fam = 0u; fam < 3u; ++fam) {
        const uint32_t p = (fam == kEdgeYz) ? 1u : 0u;
        const uint32_t q = (fam == kEdgeXy) ? 1u : 2u;
        const uint32_t shear_v = (fam == kEdgeYz) ? 3u : ((fam == kEdgeXz) ? 4u : 5u);
        const uint32_t ex = (fam == kEdgeYz) ? ws.nx : ws.fx_nx;
        const uint32_t ey = (fam == kEdgeXz) ? ws.ny : ws.fy_ny;
        const uint32_t ez = (fam == kEdgeXy) ? ws.nz : ws.fz_nz;
        ws.edge_dims[fam][0] = ex;
        ws.edge_dims[fam][1] = ey;
        ws.edge_dims[fam][2] = ez;
        ws.n_edges[fam] = static_cast<uint64_t>(ex) * ey * ez;
        ws.edges[fam].assign(ws.n_edges[fam], CpuEdgeInfo{});

        auto edge_flat = [&](uint32_t ix, uint32_t iy, uint32_t iz) -> int32_t {
            return static_cast<int32_t>((static_cast<uint64_t>(iz) * ey + iy) * ex + ix);
        };
        auto wrap_cell_idx = [&](int32_t cx, int32_t cy, int32_t cz) -> int32_t {
            if (cx < 0) { if (ws.periodic[0]) cx += static_cast<int32_t>(ws.nx); else return -1; }
            if (cx >= static_cast<int32_t>(ws.nx)) { if (ws.periodic[0]) cx -= static_cast<int32_t>(ws.nx); else return -1; }
            if (cy < 0) { if (ws.periodic[1]) cy += static_cast<int32_t>(ws.ny); else return -1; }
            if (cy >= static_cast<int32_t>(ws.ny)) { if (ws.periodic[1]) cy -= static_cast<int32_t>(ws.ny); else return -1; }
            if (cz < 0) { if (ws.periodic[2]) cz += static_cast<int32_t>(ws.nz); else return -1; }
            if (cz >= static_cast<int32_t>(ws.nz)) { if (ws.periodic[2]) cz -= static_cast<int32_t>(ws.nz); else return -1; }
            const int32_t c = cell_idx(static_cast<uint32_t>(cx), static_cast<uint32_t>(cy), static_cast<uint32_t>(cz));
            return (ws.material_id_mask[c] != 0u) ? c : -1;
        };
        auto face_lookup = [&](uint32_t axis, int32_t x_, int32_t y_, int32_t z_) -> int32_t {
            const uint32_t fnx = (axis == 0u) ? ws.fx_nx : ws.nx;
            const uint32_t fny = (axis == 1u) ? ws.fy_ny : ws.ny;
            const uint32_t fnz = (axis == 2u) ? ws.fz_nz : ws.nz;
            if (x_ < 0) { if (ws.periodic[0]) x_ += static_cast<int32_t>(fnx); else return -1; }
            if (x_ >= static_cast<int32_t>(fnx)) { if (ws.periodic[0]) x_ -= static_cast<int32_t>(fnx); else return -1; }
            if (y_ < 0) { if (ws.periodic[1]) y_ += static_cast<int32_t>(fny); else return -1; }
            if (y_ >= static_cast<int32_t>(fny)) { if (ws.periodic[1]) y_ -= static_cast<int32_t>(fny); else return -1; }
            if (z_ < 0) { if (ws.periodic[2]) z_ += static_cast<int32_t>(fnz); else return -1; }
            if (z_ >= static_cast<int32_t>(fnz)) { if (ws.periodic[2]) z_ -= static_cast<int32_t>(fnz); else return -1; }
            int32_t f = -1;
            if (axis == 0u) f = fx_idx(static_cast<uint32_t>(x_), static_cast<uint32_t>(y_), static_cast<uint32_t>(z_));
            else if (axis == 1u) f = fy_idx(static_cast<uint32_t>(x_), static_cast<uint32_t>(y_), static_cast<uint32_t>(z_));
            else f = fz_idx(static_cast<uint32_t>(x_), static_cast<uint32_t>(y_), static_cast<uint32_t>(z_));
            const bool act = (axis == 0u) ? (ws.faces_x[f].active != 0u)
                           : ((axis == 1u) ? (ws.faces_y[f].active != 0u) : (ws.faces_z[f].active != 0u));
            return act ? f : -1;
        };

        for (uint32_t iz = 0; iz < ez; ++iz) {
            for (uint32_t iy = 0; iy < ey; ++iy) {
                for (uint32_t ix = 0; ix < ex; ++ix) {
                    const int32_t ei = edge_flat(ix, iy, iz);
                    CpuEdgeInfo e{};
                    e.family = fam;
                    e.kind = kEdgeAir;
                    int32_t cand[4];
                    if (fam == kEdgeYz) {
                        cand[0] = wrap_cell_idx(ix, static_cast<int32_t>(iy) - 1, static_cast<int32_t>(iz) - 1);
                        cand[1] = wrap_cell_idx(ix, static_cast<int32_t>(iy),     static_cast<int32_t>(iz) - 1);
                        cand[2] = wrap_cell_idx(ix, static_cast<int32_t>(iy) - 1, static_cast<int32_t>(iz));
                        cand[3] = wrap_cell_idx(ix, static_cast<int32_t>(iy),     static_cast<int32_t>(iz));
                    } else if (fam == kEdgeXz) {
                        cand[0] = wrap_cell_idx(static_cast<int32_t>(ix) - 1, iy, static_cast<int32_t>(iz) - 1);
                        cand[1] = wrap_cell_idx(static_cast<int32_t>(ix),     iy, static_cast<int32_t>(iz) - 1);
                        cand[2] = wrap_cell_idx(static_cast<int32_t>(ix) - 1, iy, static_cast<int32_t>(iz));
                        cand[3] = wrap_cell_idx(static_cast<int32_t>(ix),     iy, static_cast<int32_t>(iz));
                    } else {
                        cand[0] = wrap_cell_idx(static_cast<int32_t>(ix) - 1, static_cast<int32_t>(iy) - 1, iz);
                        cand[1] = wrap_cell_idx(static_cast<int32_t>(ix),     static_cast<int32_t>(iy) - 1, iz);
                        cand[2] = wrap_cell_idx(static_cast<int32_t>(ix) - 1, static_cast<int32_t>(iy),     iz);
                        cand[3] = wrap_cell_idx(static_cast<int32_t>(ix),     static_cast<int32_t>(iy),     iz);
                    }
                    uint8_t n_mech = 0u;
                    for (int k = 0; k < 4; ++k) if (cand[k] >= 0) e.cells[n_mech++] = cand[k];
                    e.n_mech = n_mech;
                    if (n_mech == 0u || (ws.plane_stress_2d && (fam == kEdgeYz || fam == kEdgeXz))) {
                        ws.edges[fam][ei] = e;
                        continue;
                    }

                    double inv_c_sum = 0.0, eta_sum = 0.0, inv_eta_sum = 0.0;
                    bool all_visc = true;
                    for (uint8_t k = 0; k < n_mech; ++k) {
                        const auto &m = ws.materials[ws.material_id_mask[e.cells[k]]];
                        const double cs = (ws.plane_stress_2d && fam == kEdgeXy)
                                          ? m.ps2d_c_in_eff[2][2] : m.c_voigt[shear_v][shear_v];
                        const double es = (ws.plane_stress_2d && fam == kEdgeXy)
                                          ? m.ps2d_eta_in_eff[2][2] : m.eta_voigt[shear_v][shear_v];
                        inv_c_sum += 1.0 / std::max(cs, 1.0e-30);
                        eta_sum += es;
                        if (es > 0.0) inv_eta_sum += 1.0 / es;
                        else all_visc = false;
                    }
                    e.c_eff = static_cast<double>(n_mech) / inv_c_sum;
                    e.eta_eff = (all_visc && inv_eta_sum > 0.0)
                                ? (static_cast<double>(n_mech) / inv_eta_sum)
                                : (eta_sum / static_cast<double>(n_mech));
                    e.volume = 0.25 * static_cast<double>(n_mech) * ws.vc;

                    if (fam == kEdgeYz) {
                        e.f_p_m = face_lookup(1u, ix, iy, static_cast<int32_t>(iz) - 1);
                        e.f_p_p = face_lookup(1u, ix, iy, static_cast<int32_t>(iz));
                        e.f_q_m = face_lookup(2u, ix, static_cast<int32_t>(iy) - 1, iz);
                        e.f_q_p = face_lookup(2u, ix, static_cast<int32_t>(iy),     iz);
                    } else if (fam == kEdgeXz) {
                        e.f_p_m = face_lookup(0u, ix, iy, static_cast<int32_t>(iz) - 1);
                        e.f_p_p = face_lookup(0u, ix, iy, static_cast<int32_t>(iz));
                        e.f_q_m = face_lookup(2u, static_cast<int32_t>(ix) - 1, iy, iz);
                        e.f_q_p = face_lookup(2u, static_cast<int32_t>(ix),     iy, iz);
                    } else {
                        e.f_p_m = face_lookup(0u, ix, static_cast<int32_t>(iy) - 1, iz);
                        e.f_p_p = face_lookup(0u, ix, static_cast<int32_t>(iy),     iz);
                        e.f_q_m = face_lookup(1u, static_cast<int32_t>(ix) - 1, iy, iz);
                        e.f_q_p = face_lookup(1u, static_cast<int32_t>(ix),     iy, iz);
                    }

                    const bool has_g1 = (e.f_p_m >= 0 && e.f_p_p >= 0);
                    const bool has_g2 = (e.f_q_m >= 0 && e.f_q_p >= 0);

                    const double h_p = (p == 0u) ? ws.dx : ((p == 1u) ? ws.dy : ws.dz);
                    const double h_q = (q == 0u) ? ws.dx : ((q == 1u) ? ws.dy : ws.dz);
                    const double area_q_edge = 2.0 * e.volume / h_q;
                    const double area_p_edge = 2.0 * e.volume / h_p;

                    bool q_is_dir = false;
                    if (!has_g1) {
                        e.sign_q = (e.f_p_m >= 0) ? int8_t{+1} : int8_t{-1};
                        int n_bc = 0;
                        double u_dp = 0.0, t_pq = 0.0, imp_p = 0.0;
                        for (uint8_t k = 0; k < n_mech; ++k) {
                            const uint16_t mid = ws.material_id_mask[e.cells[k]];
                            bool dn = false, dt = false;
                            double udn = 0.0, tn = 0.0, zn = 0.0, zt = 0.0;
                            double udt[3]{}, tt[3]{};
                            eval_boundary_face_bc(q, e.sign_q, mid, shear_v, dn, udn, tn, zn, dt, udt, tt, zt);
                            if (dt) q_is_dir = true;
                            u_dp += udt[p]; t_pq += tt[p]; imp_p += area_q_edge * zt;
                            ++n_bc;
                        }
                        if (n_bc > 0) {
                            e.u_dirichlet_p = u_dp / n_bc;
                            e.static_t_p_on_q = t_pq / n_bc;
                            e.impedance_p = imp_p / n_bc;
                        }
                    }
                    bool p_is_dir = false;
                    if (!has_g2) {
                        e.sign_p = (e.f_q_m >= 0) ? int8_t{+1} : int8_t{-1};
                        int n_bc = 0;
                        double u_dq = 0.0, t_qp = 0.0, imp_q = 0.0;
                        for (uint8_t k = 0; k < n_mech; ++k) {
                            const uint16_t mid = ws.material_id_mask[e.cells[k]];
                            bool dn = false, dt = false;
                            double udn = 0.0, tn = 0.0, zn = 0.0, zt = 0.0;
                            double udt[3]{}, tt[3]{};
                            eval_boundary_face_bc(p, e.sign_p, mid, shear_v, dn, udn, tn, zn, dt, udt, tt, zt);
                            if (dt) p_is_dir = true;
                            u_dq += udt[q]; t_qp += tt[q]; imp_q += area_p_edge * zt;
                            ++n_bc;
                        }
                        if (n_bc > 0) {
                            e.u_dirichlet_q = u_dq / n_bc;
                            e.static_t_q_on_p = t_qp / n_bc;
                            e.impedance_q = imp_q / n_bc;
                        }
                    }

                    if (e.static_t_p_on_q != 0.0 || e.static_t_q_on_p != 0.0) {
                        ws.has_static_tangential_loads = true;
                        ws.has_static_load_potential = true;
                    }
                    if (has_g1 && has_g2) e.kind = kEdgeInterior;
                    else if (!has_g1 && has_g2) e.kind = q_is_dir ? kEdgeDirichletQ : kEdgeGhostQ;
                    else if (has_g1 && !has_g2) e.kind = p_is_dir ? kEdgeDirichletP : kEdgeGhostP;
                    else {
                        if (q_is_dir && p_is_dir) e.kind = kEdgeCornerBothDirichlet;
                        else if (!q_is_dir && !p_is_dir) e.kind = kEdgeCornerBothFree;
                        else if (q_is_dir && !p_is_dir) e.kind = kEdgeGhostP;
                        else e.kind = kEdgeGhostQ;
                    }

                    if (e.kind == kEdgeGhostQ || e.kind == kEdgeGhostP || e.kind == kEdgeCornerBothFree) {
                        e.ghost_idx = static_cast<int32_t>(ws.ghost_edges.size());
                        CpuGhostEdgeRef gref{};
                        gref.family = fam;
                        gref.edge_idx = ei;
                        gref.primary_cell = e.cells[0];
                        gref.primary_mat = static_cast<int32_t>(ws.material_id_mask[e.cells[0]]);
                        gref.static_t_p_on_q = e.static_t_p_on_q;
                        gref.static_t_q_on_p = e.static_t_q_on_p;
                        ws.ghost_edges.push_back(gref);
                    }

                    if (e.kind == kEdgeCornerBothFree && n_mech == 1u) {
                        const uint64_t c0 = static_cast<uint64_t>(e.cells[0]);
                        const uint32_t cx = static_cast<uint32_t>(c0 % ws.nx);
                        const uint32_t cy = static_cast<uint32_t>((c0 / ws.nx) % ws.ny);
                        const uint32_t cz = static_cast<uint32_t>(c0 / (static_cast<uint64_t>(ws.nx) * ws.ny));
                        uint32_t ox = cx, oy = cy, oz = cz;
                        if (fam == kEdgeYz) {
                            oy = (iy == cy) ? ((cy + 1u) % ws.fy_ny) : cy;
                            oz = (iz == cz) ? ((cz + 1u) % ws.fz_nz) : cz;
                        } else if (fam == kEdgeXz) {
                            ox = (ix == cx) ? ((cx + 1u) % ws.fx_nx) : cx;
                            oz = (iz == cz) ? ((cz + 1u) % ws.fz_nz) : cz;
                        } else {
                            ox = (ix == cx) ? ((cx + 1u) % ws.fx_nx) : cx;
                            oy = (iy == cy) ? ((cy + 1u) % ws.fy_ny) : cy;
                        }
                        e.opp_edge_idx = edge_flat(ox, oy, oz);
                    }
                    ws.edges[fam][ei] = e;
                }
            }
        }

        for (uint64_t ei = 0; ei < ws.n_edges[fam]; ++ei) {
            const auto &e = ws.edges[fam][ei];
            if (e.kind == kEdgeCornerBothFree && e.opp_edge_idx >= 0) {
                auto &target = ws.edges[fam][e.opp_edge_idx];
                if (target.opp_corner_count < 4u) target.opp_corner_cells[target.opp_corner_count++] = e.cells[0];
            }
        }

        for (uint64_t ei = 0; ei < ws.n_edges[fam]; ++ei) {
            const auto &e = ws.edges[fam][ei];
            if (e.impedance_p > 0.0 && (e.kind == kEdgeGhostQ || e.kind == kEdgeCornerBothFree)) {
                const int32_t fp_in = (e.f_p_m >= 0) ? e.f_p_m : e.f_p_p;
                if (fp_in >= 0) {
                    if (p == 0u) ws.faces_x[fp_in].impedance_normal += e.impedance_p;
                    else if (p == 1u) ws.faces_y[fp_in].impedance_normal += e.impedance_p;
                    else ws.faces_z[fp_in].impedance_normal += e.impedance_p;
                }
            }
            if (e.impedance_q > 0.0 && (e.kind == kEdgeGhostP || e.kind == kEdgeCornerBothFree)) {
                const int32_t fq_in = (e.f_q_m >= 0) ? e.f_q_m : e.f_q_p;
                if (fq_in >= 0) {
                    if (q == 0u) ws.faces_x[fq_in].impedance_normal += e.impedance_q;
                    else if (q == 1u) ws.faces_y[fq_in].impedance_normal += e.impedance_q;
                    else ws.faces_z[fq_in].impedance_normal += e.impedance_q;
                }
            }
        }
    }
    ws.n_ghost = static_cast<uint32_t>(ws.ghost_edges.size());

    /* Build deterministic CSR face<-edge incidence table (ZERO atomics during OpenMP force assembly!) */
    std::vector<std::vector<CpuFaceEdgeLink>> temp_links[3];
    temp_links[0].resize(ws.n_fx);
    temp_links[1].resize(ws.n_fy);
    temp_links[2].resize(ws.n_fz);

    auto push_link = [&](uint8_t axis, int32_t face_idx, uint8_t fam, int32_t ei,
                         uint8_t is_q_axis, int8_t sign, uint8_t is_tr, double coeff) {
        if (face_idx < 0 || coeff == 0.0) return;
        CpuFaceEdgeLink lnk{};
        lnk.family = fam;
        lnk.is_q_axis = is_q_axis;
        lnk.sign = sign;
        lnk.is_traction = is_tr;
        lnk.edge_idx = ei;
        lnk.coeff = coeff;
        temp_links[axis][static_cast<size_t>(face_idx)].push_back(lnk);
    };

    for (uint8_t fam = 0u; fam < 3u; ++fam) {
        const uint8_t p = (fam == kEdgeYz) ? 1u : 0u;
        const uint8_t q = (fam == kEdgeXy) ? 1u : 2u;
        const double inv_dq = (q == 0u) ? ws.inv_dx : ((q == 1u) ? ws.inv_dy : ws.inv_dz);
        const double inv_dp = (p == 0u) ? ws.inv_dx : ((p == 1u) ? ws.inv_dy : ws.inv_dz);

        for (uint64_t ei = 0; ei < ws.n_edges[fam]; ++ei) {
            const auto &e = ws.edges[fam][ei];
            if (e.kind == kEdgeAir) continue;
            const int32_t e_id = static_cast<int32_t>(ei);
            if (e.kind == kEdgeInterior) {
                push_link(p, e.f_p_m, fam, e_id, 0u, +1, 0u, +e.volume * inv_dq);
                push_link(p, e.f_p_p, fam, e_id, 0u, -1, 0u, -e.volume * inv_dq);
                push_link(q, e.f_q_m, fam, e_id, 1u, +1, 0u, +e.volume * inv_dp);
                push_link(q, e.f_q_p, fam, e_id, 1u, -1, 0u, -e.volume * inv_dp);
            } else if (e.kind == kEdgeDirichletQ) {
                if (e.f_p_m >= 0) push_link(p, e.f_p_m, fam, e_id, 0u, +1, 0u, +2.0 * e.volume * inv_dq);
                else if (e.f_p_p >= 0) push_link(p, e.f_p_p, fam, e_id, 0u, -1, 0u, -2.0 * e.volume * inv_dq);
                if (e.f_q_m >= 0 && e.f_q_p >= 0) {
                    push_link(q, e.f_q_m, fam, e_id, 1u, +1, 0u, +e.volume * inv_dp);
                    push_link(q, e.f_q_p, fam, e_id, 1u, -1, 0u, -e.volume * inv_dp);
                }
            } else if (e.kind == kEdgeDirichletP) {
                if (e.f_p_m >= 0 && e.f_p_p >= 0) {
                    push_link(p, e.f_p_m, fam, e_id, 0u, +1, 0u, +e.volume * inv_dq);
                    push_link(p, e.f_p_p, fam, e_id, 0u, -1, 0u, -e.volume * inv_dq);
                }
                if (e.f_q_m >= 0) push_link(q, e.f_q_m, fam, e_id, 1u, +1, 0u, +2.0 * e.volume * inv_dp);
                else if (e.f_q_p >= 0) push_link(q, e.f_q_p, fam, e_id, 1u, -1, 0u, -2.0 * e.volume * inv_dp);
            } else if (e.kind == kEdgeCornerBothDirichlet) {
                if (e.f_p_m >= 0) push_link(p, e.f_p_m, fam, e_id, 0u, +1, 0u, +2.0 * e.volume * inv_dq);
                else if (e.f_p_p >= 0) push_link(p, e.f_p_p, fam, e_id, 0u, -1, 0u, -2.0 * e.volume * inv_dq);
                if (e.f_q_m >= 0) push_link(q, e.f_q_m, fam, e_id, 1u, +1, 0u, +2.0 * e.volume * inv_dp);
                else if (e.f_q_p >= 0) push_link(q, e.f_q_p, fam, e_id, 1u, -1, 0u, -2.0 * e.volume * inv_dp);
            } else if (e.kind == kEdgeGhostQ) {
                if (e.f_q_m >= 0 && e.f_q_p >= 0) {
                    push_link(q, e.f_q_m, fam, e_id, 1u, +1, 0u, +e.volume * inv_dp);
                    push_link(q, e.f_q_p, fam, e_id, 1u, -1, 0u, -e.volume * inv_dp);
                } else if (e.f_q_m >= 0) {
                    push_link(q, e.f_q_m, fam, e_id, 1u, +1, 0u, +2.0 * e.volume * inv_dp);
                } else if (e.f_q_p >= 0) {
                    push_link(q, e.f_q_p, fam, e_id, 1u, -1, 0u, -2.0 * e.volume * inv_dp);
                }
                const int32_t fp_in = (e.f_p_m >= 0) ? e.f_p_m : e.f_p_p;
                push_link(p, fp_in, fam, e_id, 0u, 0, 1u, 2.0 * e.volume * inv_dq);
            } else if (e.kind == kEdgeGhostP) {
                if (e.f_p_m >= 0 && e.f_p_p >= 0) {
                    push_link(p, e.f_p_m, fam, e_id, 0u, +1, 0u, +e.volume * inv_dq);
                    push_link(p, e.f_p_p, fam, e_id, 0u, -1, 0u, -e.volume * inv_dq);
                } else if (e.f_p_m >= 0) {
                    push_link(p, e.f_p_m, fam, e_id, 0u, +1, 0u, +2.0 * e.volume * inv_dq);
                } else if (e.f_p_p >= 0) {
                    push_link(p, e.f_p_p, fam, e_id, 0u, -1, 0u, -2.0 * e.volume * inv_dq);
                }
                const int32_t fq_in = (e.f_q_m >= 0) ? e.f_q_m : e.f_q_p;
                push_link(q, fq_in, fam, e_id, 1u, 0, 1u, 2.0 * e.volume * inv_dp);
            } else if (e.kind == kEdgeCornerBothFree) {
                const int32_t fp_in = (e.f_p_m >= 0) ? e.f_p_m : e.f_p_p;
                const int32_t fq_in = (e.f_q_m >= 0) ? e.f_q_m : e.f_q_p;
                push_link(p, fp_in, fam, e_id, 0u, 0, 1u, 2.0 * e.volume * inv_dq);
                push_link(q, fq_in, fam, e_id, 1u, 0, 1u, 2.0 * e.volume * inv_dp);
            }
        }
    }

    for (uint8_t ax = 0; ax < 3u; ++ax) {
        const size_t nf = temp_links[ax].size();
        ws.face_edge_off[ax].resize(nf + 1u, 0u);
        size_t total = 0;
        for (size_t f = 0; f < nf; ++f) {
            ws.face_edge_off[ax][f] = static_cast<uint32_t>(total);
            total += temp_links[ax][f].size();
        }
        ws.face_edge_off[ax][nf] = static_cast<uint32_t>(total);
        ws.face_edge_links[ax].clear();
        ws.face_edge_links[ax].reserve(total);
        for (size_t f = 0; f < nf; ++f) {
            for (const auto &lnk : temp_links[ax][f]) ws.face_edge_links[ax].push_back(lnk);
        }
    }

    /* Localized per-cell theta_c: exact 1.0 in interior, localized interface stabilizer at contrasts! */
    ws.theta_cell.assign(ws.n_cells, 1.0);
    if (ext != nullptr && ext->theta_cell_override != nullptr) {
        std::memcpy(ws.theta_cell.data(), ext->theta_cell_override, ws.n_cells * sizeof(double));
    } else if (!ws.plane_stress_2d) {
        const uint32_t ey_yz = ws.fy_ny, ex_xz = ws.fx_nx, ex_xy = ws.fx_nx, ey_xy = ws.fy_ny;
        for (uint64_t c = 0; c < ws.n_cells; ++c) {
            const uint16_t mid = ws.material_id_mask[c];
            if (mid == 0u) continue;
            const auto &mat = ws.materials[mid];
            if (!mat.has_aniso_coupling) continue;
            const uint32_t ix = static_cast<uint32_t>(c % ws.nx);
            const uint32_t iy = static_cast<uint32_t>((c / ws.nx) % ws.ny);
            const uint32_t iz = static_cast<uint32_t>(c / (static_cast<uint64_t>(ws.nx) * ws.ny));
            const uint32_t ixp = ws.periodic[0] ? ((ix + 1u) % ws.nx) : (ix + 1u);
            const uint32_t iyp = ws.periodic[1] ? ((iy + 1u) % ws.ny) : (iy + 1u);
            const uint32_t izp = ws.periodic[2] ? ((iz + 1u) % ws.nz) : (iz + 1u);
            auto e_yz = [&](uint32_t y_, uint32_t z_) -> uint64_t { return (static_cast<uint64_t>(z_) * ey_yz + y_) * ws.nx + ix; };
            auto e_xz = [&](uint32_t x_, uint32_t z_) -> uint64_t { return (static_cast<uint64_t>(z_) * ws.ny + iy) * ex_xz + x_; };
            auto e_xy = [&](uint32_t x_, uint32_t y_) -> uint64_t { return (static_cast<uint64_t>(iz) * ey_xy + y_) * ex_xy + x_; };

            double c_min[3] = {mat.c_voigt[3][3], mat.c_voigt[4][4], mat.c_voigt[5][5]};
            const uint64_t yzs[4] = {e_yz(iy, iz), e_yz(iyp, iz), e_yz(iy, izp), e_yz(iyp, izp)};
            const uint64_t xzs[4] = {e_xz(ix, iz), e_xz(ixp, iz), e_xz(ix, izp), e_xz(ixp, izp)};
            const uint64_t xys[4] = {e_xy(ix, iy), e_xy(ixp, iy), e_xy(ix, iyp), e_xy(ixp, iyp)};
            for (int k = 0; k < 4; ++k) {
                c_min[0] = std::min(c_min[0], ws.edges[kEdgeYz][yzs[k]].c_eff);
                c_min[1] = std::min(c_min[1], ws.edges[kEdgeXz][xzs[k]].c_eff);
                c_min[2] = std::min(c_min[2], ws.edges[kEdgeXy][xys[k]].c_eff);
            }
            ws.theta_cell[c] = compute_localized_interface_theta_cpu(mat.c_voigt, c_min);
        }
    }

    /* Assign contiguous DOF indices for all active non-Dirichlet faces */
    ws.dof_axis.clear();
    ws.dof_face_idx.clear();
    auto assign_dofs = [&](uint8_t axis, std::vector<CpuFaceInfo> &faces) {
        for (size_t f = 0; f < faces.size(); ++f) {
            if (faces[f].active && !faces[f].is_dirichlet) {
                faces[f].dof_idx = static_cast<int32_t>(ws.dof_axis.size());
                ws.dof_axis.push_back(axis);
                ws.dof_face_idx.push_back(static_cast<int32_t>(f));
            }
        }
    };
    assign_dofs(0u, ws.faces_x);
    assign_dofs(1u, ws.faces_y);
    assign_dofs(2u, ws.faces_z);
    ws.n_dof = static_cast<uint32_t>(ws.dof_axis.size());

    /* Static cell stress & dynamic drives */
    ws.static_cell_stress_voigt.clear();
    if (ext != nullptr && ext->static_cell_stress_voigt != nullptr) {
        ws.static_cell_stress_voigt.assign(ext->static_cell_stress_voigt,
                                           ext->static_cell_stress_voigt + 6u * ws.n_cells);
        ws.has_static_load_potential = ws.has_static_load_potential || std::any_of(
            ws.static_cell_stress_voigt.begin(), ws.static_cell_stress_voigt.end(),
            [](double v) { return v != 0.0; });
    }
    ws.drives = CpuAcousticDrives{};
    if (ext != nullptr && ext->drive_meta_count > 0u && ext->drive_meta != nullptr) {
        ws.drives.meta.assign(ext->drive_meta, ext->drive_meta + ext->drive_meta_count);
        if (ext->drive_table_count > 0u && ext->drive_table_t && ext->drive_table_v) {
            ws.drives.table_t.assign(ext->drive_table_t, ext->drive_table_t + ext->drive_table_count);
            ws.drives.table_v.assign(ext->drive_table_v, ext->drive_table_v + ext->drive_table_count);
        }
        if (ext->drive_face_count > 0u && ext->drive_face_entries) {
            ws.drives.face_entries.assign(ext->drive_face_entries, ext->drive_face_entries + ext->drive_face_count);
        }
        if (ext->drive_ghost_count > 0u && ext->drive_ghost_entries) {
            ws.drives.ghost_entries.assign(ext->drive_ghost_entries, ext->drive_ghost_entries + ext->drive_ghost_count);
        }
        if (ext->drive_cell_count > 0u && ext->drive_cell_entries) {
            ws.drives.cell_entries.assign(ext->drive_cell_entries, ext->drive_cell_entries + ext->drive_cell_count);
        }
        ws.drives.has_any = true;
    }

    /* Allocate 64B-aligned NUMA First-Touch primary & ping-pong padded fields */
    if (!alloc_padded_face_field_cpu(ws.dims, ws.u, err_out) ||
        !alloc_padded_face_field_cpu(ws.dims, ws.v, err_out) ||
        !alloc_padded_face_field_cpu(ws.dims, ws.u_next, err_out) ||
        !alloc_padded_face_field_cpu(ws.dims, ws.v_next, err_out)) {
        return false;
    }
    /* Initialize Dirichlet face displacement values */
    for (uint64_t f = 0; f < ws.n_fx; ++f) {
        if (ws.faces_x[f].active && ws.faces_x[f].is_dirichlet) {
            ws.u.x[ws.dims.compact_fx_to_padded(static_cast<int32_t>(f))] = ws.faces_x[f].dirichlet_value;
        }
    }
    for (uint64_t f = 0; f < ws.n_fy; ++f) {
        if (ws.faces_y[f].active && ws.faces_y[f].is_dirichlet) {
            ws.u.y[ws.dims.compact_fy_to_padded(static_cast<int32_t>(f))] = ws.faces_y[f].dirichlet_value;
        }
    }
    for (uint64_t f = 0; f < ws.n_fz; ++f) {
        if (ws.faces_z[f].active && ws.faces_z[f].is_dirichlet) {
            ws.u.z[ws.dims.compact_fz_to_padded(static_cast<int32_t>(f))] = ws.faces_z[f].dirichlet_value;
        }
    }

    /* Compact force, ghost, cell, edge, and PML memory buffers */
    ws.fx.assign(ws.n_fx, 0.0);
    ws.fy.assign(ws.n_fy, 0.0);
    ws.fz.assign(ws.n_fz, 0.0);
    ws.forces_valid = false;
    ws.ghost_eps.assign(ws.n_ghost, 0.0);
    ws.bdf2_hist.assign(2u * ws.n_ghost, 0.0);
    ws.bdf2_valid_steps = 0u;
    ws.bdf2_last_dt = 0.0;
    ws.subcycle_step_id = 0u;

    ws.cell_eps_voigt.assign(6u * ws.n_cells, 0.0);
    ws.cell_edot_voigt.assign(6u * ws.n_cells, 0.0);
    ws.cell_omega.assign(3u * ws.n_cells, 0.0);
    ws.cell_anis_shear.assign(3u * ws.n_cells, 0.0);
    ws.cell_mel_rot.assign(3u * ws.n_cells, 0.0);
    ws.cell_drive_stress.assign(6u * ws.n_cells, 0.0);
    ws.cell_sigma_norm.assign(3u * ws.n_cells, 0.0);
    ws.cell_sigma_voigt.assign(6u * ws.n_cells, 0.0);
    ws.cell_h_mel_mech.assign(3u * ws.magnetic_sample_count, 0.0);
    if (!ws.magnetic_offsets.empty()) ws.magnetic_sample_density.assign(ws.magnetic_sample_count, 0.0);
    ws.scratch_mpi_magnetic_field.assign(3u * ws.magnetic_sample_count, 0.0);
    ws.cell_eden_el.assign(ws.n_cells, 0.0);
    ws.cell_eden_mel.assign(ws.n_cells, 0.0);
    ws.cell_eden_kin.assign(ws.n_cells, 0.0);
    for (int f = 0; f < 3; ++f) {
        ws.edge_eps[f].assign(ws.n_edges[f], 0.0);
        ws.edge_edot[f].assign(ws.n_edges[f], 0.0);
        ws.edge_omega[f].assign(ws.n_edges[f], 0.0);
        ws.edge_sigma_sym[f].assign(ws.n_edges[f], 0.0);
        ws.edge_sigma_rot[f].assign(ws.n_edges[f], 0.0);
    }
    ws.dyn_ghost_traction.assign(2u * ws.n_ghost, 0.0);
    ws.m_mech_work.assign(3u * ws.magnetic_sample_count, 0.0);
    ws.m_mech_stage_a.assign(3u * ws.magnetic_sample_count, 0.0);
    ws.m_mech_stage_b.assign(3u * ws.magnetic_sample_count, 0.0);

    /* Pre-allocate ALL hot-loop scratch buffers once (zero per-step aligned_alloc / madvise / std::vector!) */
    if (!ws.scratch_zero_x.allocate_uninitialized(ws.u.x.count) ||
        !ws.scratch_zero_y.allocate_uninitialized(ws.u.y.count) ||
        !ws.scratch_zero_z.allocate_uninitialized(ws.u.z.count) ||
        !ws.scratch_work_x.allocate_uninitialized(ws.u.x.count) ||
        !ws.scratch_work_y.allocate_uninitialized(ws.u.y.count) ||
        !ws.scratch_work_z.allocate_uninitialized(ws.u.z.count)) {
        err_out = "fdm_cpu_native_hpc: scratch 64B-aligned allocation failed";
        return false;
    }
    numa_first_touch_zero_1d(ws.scratch_zero_x);
    numa_first_touch_zero_1d(ws.scratch_zero_y);
    numa_first_touch_zero_1d(ws.scratch_zero_z);
    numa_first_touch_zero_1d(ws.scratch_work_x);
    numa_first_touch_zero_1d(ws.scratch_work_y);
    numa_first_touch_zero_1d(ws.scratch_work_z);
    ws.scratch_exx.assign(ws.n_cells, 0.0);
    ws.scratch_eyy.assign(ws.n_cells, 0.0);
    ws.scratch_ezz.assign(ws.n_cells, 0.0);
    ws.scratch_cell_max_u.assign(ws.n_cells, 0.0);
    ws.scratch_cell_max_e.assign(ws.n_cells, 0.0);
    ws.scratch_local_ghost.assign(ws.n_ghost, 0.0);
    ws.ghost_g_edot.assign(ws.n_ghost, 0.0);
    ws.ghost_rhs.assign(ws.n_ghost, 0.0);
    ws.ghost_diag.assign(ws.n_ghost, 0.0);
    ws.ghost_ap.assign(ws.n_ghost, 0.0);
    ws.ghost_r.assign(ws.n_ghost, 0.0);
    ws.ghost_z.assign(ws.n_ghost, 0.0);
    ws.ghost_p.assign(ws.n_ghost, 0.0);
    ws.ghost_c_eps.assign(6u * ws.n_cells, 0.0);
    ws.ghost_c_edot.assign(6u * ws.n_cells, 0.0);
    ws.ghost_c_omg.assign(3u * ws.n_cells, 0.0);
    ws.ghost_c_anis.assign(3u * ws.n_cells, 0.0);
    ws.ghost_c_rot.assign(3u * ws.n_cells, 0.0);
    ws.visc_g.assign(ws.n_ghost, 0.0);
    ws.visc_ce.assign(6u * ws.n_cells, 0.0);
    ws.visc_csn.assign(3u * ws.n_cells, 0.0);
    ws.visc_cas.assign(3u * ws.n_cells, 0.0);
    for (int f = 0; f < 3; ++f) {
        ws.ghost_e_eps[f].assign(ws.n_edges[f], 0.0);
        ws.ghost_e_omg[f].assign(ws.n_edges[f], 0.0);
        ws.ghost_e_edot[f].assign(ws.n_edges[f], 0.0);
        ws.visc_ee[f].assign(ws.n_edges[f], 0.0);
        ws.visc_esym[f].assign(ws.n_edges[f], 0.0);
        ws.visc_erot[f].assign(ws.n_edges[f], 0.0);
    }
    ws.matvec_fx.assign(ws.n_fx, 0.0);
    ws.matvec_fy.assign(ws.n_fy, 0.0);
    ws.matvec_fz.assign(ws.n_fz, 0.0);
    ws.matvec_g_lin.assign(ws.n_ghost, 0.0);
    ws.scratch_u_pred_dof.assign(ws.n_dof, 0.0);
    ws.scratch_u_ref_dof.assign(ws.n_dof, 0.0);
    ws.scratch_u_corr_dof.assign(ws.n_dof, 0.0);
    ws.scratch_mpi_cell_3.assign(3u * ws.n_cells, 0.0);
    ws.scratch_mpi_copy_buf.assign(6u * ws.n_cells, 0.0);
    ws.c_api_m0.assign(3u * ws.n_cells, 0.0);
    ws.c_api_m1.assign(3u * ws.n_cells, 0.0);
    ws.c_api_h_dm0.assign(3u * ws.n_cells, 0.0);
    ws.c_api_h_dm1.assign(3u * ws.n_cells, 0.0);
    ws.c_api_u_aos.assign(3u * ws.n_cells, 0.0);
    /* PR 2 (v2.1) pre-allocated cell fields & zero-alloc work buffers */
    ws.use_mixed_up_incompressible = false;
    ws.has_any_barnett = false;
    ws.has_any_shape_rotation = false;
    ws.cell_pressure_valid = false;
    ws.has_dm_dt_aos = false;
    ws.cell_omega_lat.assign(3u * ws.n_cells, 0.0);
    ws.cell_sigma_edh.assign(3u * ws.n_cells, 0.0);
    ws.cell_pressure.assign(ws.n_cells, 0.0);
    ws.dm_dt_aos.assign(3u * ws.magnetic_sample_count, 0.0);
    ws.dm_dt_stage_a.assign(3u * ws.magnetic_sample_count, 0.0);
    ws.dm_dt_stage_b.assign(3u * ws.magnetic_sample_count, 0.0);
    for (int f = 0; f < 3; ++f) {
        ws.scratch_edge_v_omega[f].assign(ws.n_edges[f], 0.0);
    }

    if (ws.pml.enabled) {
        ws.pml.psi_cell_eps.assign(3u * ws.n_cells, 0.0);
        for (int f = 0; f < 3; ++f) ws.pml.psi_edge_gamma[f].assign(2u * ws.n_edges[f], 0.0);
        ws.pml.psi_face_x.assign(3u * ws.n_fx, 0.0);
        ws.pml.psi_face_y.assign(3u * ws.n_fy, 0.0);
        ws.pml.psi_face_z.assign(3u * ws.n_fz, 0.0);
    }

    /* Multi-component RBM nullspace + 3-2-1 isostatic pins */
    cpu_hpc_build_rbm_nullspace(ws);

    /* IMEX-z column operators when IMEX-z mode is selected */
    if (ws.mode == FULLMAG_FDM_MECH_MODE_IMEX_Z_HEVI) {
        cpu_hpc_imex_z_init(ws);
    }

    /* Determine MKL PARDISO OOC mode from env (0=In-Core, 1=Auto OOC, 2=Force OOC) */
    ws.mkl_ooc_mode = 0;
    const char *ooc_env = std::getenv("FULLMAG_FDM_CPU_HPC_MKL_OOC");
    if (ooc_env == nullptr || ooc_env[0] == '\0') {
        ooc_env = std::getenv("FULLMAG_FDM_MKL_PARDISO_OOC_MODE");
    }
    if (ooc_env != nullptr && ooc_env[0] != '\0') {
        const int parsed = std::atoi(ooc_env);
        if (parsed == 1 || parsed == 2) ws.mkl_ooc_mode = parsed;
    }
    ws.mkl_solver.reset();
    ws.resolved_linear_solver = ws.mode == FULLMAG_FDM_MECH_MODE_IMEX_Z_HEVI
                              ? "imex_z_column_thomas" : "none";
    if (ws.mode == FULLMAG_FDM_MECH_MODE_QUASISTATIC && ws.n_dof > 0u) {
        ws.mkl_solver = std::make_unique<MklPardisoElasticSolver>();
        if (!ws.mkl_solver->init_elastic(ws, ws.mkl_ooc_mode, err_out)) {
            return false;
        }
        ws.resolved_linear_solver = ws.mkl_solver->resolved_linear_solver_name();
    }

    /* Initialize OpenMPI 2D column halo communicator if launched under multi-rank MPI */
    int mpi_size = 1, mpi_rank = 0;
    MpiCartesianColumnHalo::query_world(mpi_size, mpi_rank);
    ws.mpi_halo = std::make_unique<MpiCartesianColumnHalo>();
    if (mpi_size > 1 && ws.mode != FULLMAG_FDM_MECH_MODE_QUASISTATIC) {
        if (ws.pml.enabled) {
            err_out = "UnsupportedCapability(\"fdm_cpu_native_hpc_mpi_pml_unsupported\"): ADE-CFS-PML is not supported in distributed multi-rank MPI mode";
            return false;
        }
        if (ws.mode == FULLMAG_FDM_MECH_MODE_IMEX_Z_HEVI) {
            err_out = "UnsupportedCapability(\"fdm_cpu_native_hpc_mpi_imex_z_unsupported\"): IMEX-z HEVI is not supported in distributed multi-rank MPI mode";
            return false;
        }
        const int g_halo = (ws.nx >= 4u && ws.ny >= 4u) ? 2 : 1;
        if (!ws.mpi_halo->init(ws.nx, ws.ny, ws.nz, ws.periodic, g_halo, err_out)) {
            return false;
        }
        ws.mpi_halo->build_ghost_exchange_maps(ws);
    }

    return true;
}

bool cpu_hpc_set_v21_physics(
    CpuHpcWorkspace &ws,
    const fullmag_fdm_elastodynamics_v21_physics_desc_v1 &desc,
    std::string &err_out)
{
    if (desc.abi_version != FULLMAG_FDM_ELASTODYNAMICS_V21_PHYSICS_ABI_V1) {
        err_out = "fdm_cpu_native_hpc: unsupported v21 physics abi_version";
        return false;
    }
    if (desc.struct_size != sizeof(fullmag_fdm_elastodynamics_v21_physics_desc_v1)) {
        err_out = "fdm_cpu_native_hpc: v21 physics struct_size mismatch";
        return false;
    }
    if (ws.materials.size() < 2u) {
        err_out = "fdm_cpu_native_hpc: workspace materials not initialized";
        return false;
    }
    const uint32_t m_count = static_cast<uint32_t>(ws.materials.size() - 1u);
    if (desc.material_count != m_count) {
        std::ostringstream oss;
        oss << "fdm_cpu_native_hpc: v21 material_count=" << desc.material_count
            << " does not match workspace material_count=" << m_count;
        err_out = oss.str();
        return false;
    }

    bool any_barnett = false;
    bool any_shape = false;
    for (uint32_t mid = 1u; mid <= m_count; ++mid) {
        const uint32_t idx = mid - 1u;
        auto &mat = ws.materials[mid];
        const uint8_t barnett = (desc.mat_include_barnett_gyromagnetic != nullptr &&
                                 desc.mat_include_barnett_gyromagnetic[idx] != 0u) ? 1u : 0u;
        const uint8_t shape = (desc.mat_include_shape_rotation != nullptr &&
                               desc.mat_include_shape_rotation[idx] != 0u) ? 1u : 0u;
        const double gamma0 = (desc.mat_gamma0_m_a_s != nullptr) ? desc.mat_gamma0_m_a_s[idx] : 0.0;
        const double alpha = (desc.mat_alpha_llg != nullptr) ? desc.mat_alpha_llg[idx] : 0.0;

        if (barnett != 0u && mat.is_magnetic != 0u) {
            if (!std::isfinite(gamma0) || !(gamma0 > 0.0)) {
                err_out = "fdm_cpu_native_hpc: Barnett requires finite positive mat_gamma0_m_a_s";
                return false;
            }
            if (!std::isfinite(alpha) || alpha < 0.0) {
                err_out = "fdm_cpu_native_hpc: Barnett requires finite non-negative mat_alpha_llg";
                return false;
            }
        }

        double n0[3] = {0.0, 0.0, 1.0};
        if (desc.mat_shape_normal_xyz != nullptr) {
            n0[0] = desc.mat_shape_normal_xyz[3u * idx + 0u];
            n0[1] = desc.mat_shape_normal_xyz[3u * idx + 1u];
            n0[2] = desc.mat_shape_normal_xyz[3u * idx + 2u];
            const bool finite = std::isfinite(n0[0]) && std::isfinite(n0[1]) && std::isfinite(n0[2]);
            const double norm = finite ? std::sqrt(n0[0] * n0[0] + n0[1] * n0[1] + n0[2] * n0[2]) : 0.0;
            if (shape != 0u) {
                if (!finite || !(norm > 1.0e-12)) {
                    err_out = "fdm_cpu_native_hpc: shape rotation requires finite non-zero shape_normal";
                    return false;
                }
                n0[0] /= norm; n0[1] /= norm; n0[2] /= norm;
            } else if (finite && norm > 1.0e-12) {
                n0[0] /= norm; n0[1] /= norm; n0[2] /= norm;
            } else {
                n0[0] = 0.0; n0[1] = 0.0; n0[2] = 1.0;
            }
        }

        mat.include_barnett = barnett;
        mat.include_shape_rotation = shape;
        mat.gamma0 = gamma0;
        mat.alpha_llg = alpha;
        mat.shape_normal[0] = n0[0];
        mat.shape_normal[1] = n0[1];
        mat.shape_normal[2] = n0[2];

        if (barnett != 0u && mat.is_magnetic != 0u) any_barnett = true;
        if (shape != 0u && mat.is_magnetic != 0u) any_shape = true;
    }

    const bool want_mixed_up = (desc.use_mixed_up_incompressible != 0u) && !ws.plane_stress_2d;
    if (want_mixed_up) {
        for (uint32_t mid = 1u; mid <= m_count; ++mid) {
            if (!compute_volumetric_deviatoric_split_cpu(ws.materials[mid])) {
                err_out = "fdm_cpu_native_hpc: mixed u-p volumetric-deviatoric split failed (non-SPD C)";
                return false;
            }
        }
    }

    const bool mixed_up_changed = (ws.use_mixed_up_incompressible != want_mixed_up);
    ws.use_mixed_up_incompressible = want_mixed_up;
    ws.has_any_barnett = any_barnett;
    ws.has_any_shape_rotation = any_shape;
    ws.cell_pressure_valid = false;

    ws.cell_omega_lat.assign(3u * ws.n_cells, 0.0);
    ws.cell_sigma_edh.assign(3u * ws.n_cells, 0.0);
    ws.cell_pressure.assign(ws.n_cells, 0.0);
    if (ws.dm_dt_aos.size() != 3u * ws.magnetic_sample_count) {
        ws.dm_dt_aos.assign(3u * ws.magnetic_sample_count, 0.0);
        ws.has_dm_dt_aos = false;
    }
    ws.dm_dt_stage_a.assign(3u * ws.magnetic_sample_count, 0.0);
    ws.dm_dt_stage_b.assign(3u * ws.magnetic_sample_count, 0.0);
    for (int f = 0; f < 3; ++f) {
        ws.scratch_edge_v_omega[f].assign(ws.n_edges[f], 0.0);
    }

    if (ws.has_any_barnett || ws.has_any_shape_rotation) {
        ws.forces_valid = false;
    }

    /* Keep ws.mkl_solver alive and cleanly re-factorized whenever mixed u-p mode changes! */
    if (ws.mode == FULLMAG_FDM_MECH_MODE_QUASISTATIC && ws.n_dof > 0u) {
        const bool need_reinit = mixed_up_changed || !ws.mkl_solver ||
                                 !ws.mkl_solver->is_initialized() ||
                                 (ws.mkl_solver->is_mixed_up() != ws.use_mixed_up_incompressible);
        if (need_reinit) {
            if (!ws.mkl_solver) {
                ws.mkl_solver = std::make_unique<MklPardisoElasticSolver>();
            } else {
                ws.mkl_solver->release();
            }
            if (!ws.mkl_solver->init_elastic(ws, ws.mkl_ooc_mode, err_out)) {
                return false;
            }
            ws.resolved_linear_solver = ws.mkl_solver->resolved_linear_solver_name();
        }
    }
    return true;
}

bool cpu_hpc_set_dm_dt(
    CpuHpcWorkspace &ws,
    const double *dm_dt_mech_aos,
    uint64_t len,
    std::string &err_out)
{
    const uint64_t expected = 3u * ws.magnetic_sample_count;
    if (dm_dt_mech_aos == nullptr) {
        if (len != 0u) {
            err_out = "fdm_cpu_native_hpc: null dm_dt_mech_aos with non-zero len";
            return false;
        }
        ws.dm_dt_aos.assign(static_cast<size_t>(expected), 0.0);
        ws.has_dm_dt_aos = false;
        if (ws.has_any_barnett) ws.forces_valid = false;
        return true;
    }
    if (len != expected) {
        std::ostringstream oss;
        oss << "fdm_cpu_native_hpc: dm_dt len=" << len << " != expected " << expected;
        err_out = oss.str();
        return false;
    }
    if (ws.dm_dt_aos.size() != static_cast<size_t>(expected)) {
        ws.dm_dt_aos.resize(static_cast<size_t>(expected));
    }
    std::memcpy(ws.dm_dt_aos.data(), dm_dt_mech_aos, static_cast<size_t>(expected) * sizeof(double));
    ws.has_dm_dt_aos = true;
    if (ws.has_any_barnett) ws.forces_valid = false;
    return true;
}

void cpu_hpc_build_rbm_nullspace(CpuHpcWorkspace &ws) {
    ws.rbm = CpuRbmNullspace{};
    if (ws.n_dof == 0u) return;

    int32_t n_comp = 0;
    std::vector<int32_t> dof_comp(ws.n_dof, -1);
    std::vector<double> dof_px(ws.n_dof, 0.0), dof_py(ws.n_dof, 0.0), dof_pz(ws.n_dof, 0.0);
    for (uint32_t d = 0; d < ws.n_dof; ++d) {
        const uint8_t ax = ws.dof_axis[d];
        const int32_t fi = ws.dof_face_idx[d];
        const int32_t cid = (ax == 0u) ? ws.faces_x[fi].comp_id
                          : ((ax == 1u) ? ws.faces_y[fi].comp_id : ws.faces_z[fi].comp_id);
        dof_comp[d] = cid;
        n_comp = std::max(n_comp, cid + 1);
        double pos[3];
        face_world_coords_cpu(ws, ax, fi, pos);
        dof_px[d] = pos[0]; dof_py[d] = pos[1]; dof_pz[d] = pos[2];
    }
    if (n_comp <= 0) return;

    std::vector<int32_t> cell_comp(ws.n_cells, -1);
    auto reg_faces = [&](const std::vector<CpuFaceInfo> &faces) {
        for (const auto &fi : faces) {
            if (!fi.active || fi.comp_id < 0) continue;
            if (fi.c_minus >= 0) cell_comp[fi.c_minus] = fi.comp_id;
            if (fi.c_plus >= 0) cell_comp[fi.c_plus] = fi.comp_id;
        }
    };
    reg_faces(ws.faces_x); reg_faces(ws.faces_y); reg_faces(ws.faces_z);

    struct DirConstraint { uint8_t axis; double pos[3]; };
    std::vector<std::vector<DirConstraint>> comp_dir(static_cast<size_t>(n_comp));
    auto collect_dir = [&](uint8_t ax, const std::vector<CpuFaceInfo> &faces) {
        for (size_t f = 0; f < faces.size(); ++f) {
            const auto &fi = faces[f];
            if (!fi.active || !fi.is_dirichlet) continue;
            int32_t cid = fi.comp_id;
            if (cid < 0 && fi.c_minus >= 0) cid = cell_comp[fi.c_minus];
            if (cid < 0 && fi.c_plus >= 0) cid = cell_comp[fi.c_plus];
            if (cid < 0 || cid >= n_comp) continue;
            double pos[3];
            face_world_coords_cpu(ws, ax, static_cast<int32_t>(f), pos);
            comp_dir[cid].push_back({ax, {pos[0], pos[1], pos[2]}});
        }
    };
    collect_dir(0u, ws.faces_x);
    collect_dir(1u, ws.faces_y);
    if (!ws.plane_stress_2d) collect_dir(2u, ws.faces_z);

    for (uint8_t fam = 0u; fam < 3u; ++fam) {
        if (ws.plane_stress_2d && fam != kEdgeXy) continue;
        const uint8_t p = (fam == kEdgeYz) ? 1u : 0u;
        const uint8_t q = (fam == kEdgeXy) ? 1u : 2u;
        for (size_t ei = 0; ei < ws.edges[fam].size(); ++ei) {
            const auto &e = ws.edges[fam][ei];
            const bool dir_p = (e.kind == kEdgeDirichletQ || e.kind == kEdgeCornerBothDirichlet);
            const bool dir_q = (e.kind == kEdgeDirichletP || e.kind == kEdgeCornerBothDirichlet);
            if (!dir_p && !dir_q) continue;
            double pos[3];
            edge_world_coords_cpu(ws, fam, ei, pos);
            for (uint8_t k = 0; k < e.n_mech; ++k) {
                const int32_t c = e.cells[k];
                if (c < 0) continue;
                const int32_t cid = cell_comp[c];
                if (cid < 0 || cid >= n_comp) continue;
                if (dir_p) comp_dir[cid].push_back({p, {pos[0], pos[1], pos[2]}});
                if (dir_q) comp_dir[cid].push_back({q, {pos[0], pos[1], pos[2]}});
            }
        }
    }

    const double h_min = std::min(ws.dx, std::min(ws.dy, ws.dz));
    const int cand_3d[6] = {0, 1, 2, 3, 4, 5};
    const int cand_2d[3] = {0, 1, 5};
    const int *cands = ws.plane_stress_2d ? cand_2d : cand_3d;
    const int n_cands = ws.plane_stress_2d ? 3 : 6;

    std::vector<std::vector<double>> all_modes;
    for (int32_t comp = 0; comp < n_comp; ++comp) {
        double center[3] = {0.0, 0.0, 0.0};
        double bmin[3] = {1e300, 1e300, 1e300};
        double bmax[3] = {-1e300, -1e300, -1e300};
        uint64_t cnt = 0;
        for (uint32_t d = 0; d < ws.n_dof; ++d) {
            if (dof_comp[d] != comp) continue;
            center[0] += dof_px[d]; center[1] += dof_py[d]; center[2] += dof_pz[d];
            bmin[0] = std::min(bmin[0], dof_px[d]); bmax[0] = std::max(bmax[0], dof_px[d]);
            bmin[1] = std::min(bmin[1], dof_py[d]); bmax[1] = std::max(bmax[1], dof_py[d]);
            bmin[2] = std::min(bmin[2], dof_pz[d]); bmax[2] = std::max(bmax[2], dof_pz[d]);
            cnt++;
        }
        if (cnt == 0) continue;
        center[0] /= static_cast<double>(cnt);
        center[1] /= static_cast<double>(cnt);
        center[2] /= static_cast<double>(cnt);
        const double span = std::max(h_min, std::max(bmax[0] - bmin[0],
                                                     std::max(bmax[1] - bmin[1], bmax[2] - bmin[2])));

        double g_mat[6][6]{};
        for (const auto &dc : comp_dir[comp]) {
            double vals[6]{};
            for (int ck = 0; ck < n_cands; ++ck) {
                vals[ck] = eval_rbm_candidate_cpu(cands[ck], dc.axis, dc.pos, center, span);
            }
            for (int a = 0; a < n_cands; ++a) {
                for (int b = a; b < n_cands; ++b) {
                    const double add = vals[a] * vals[b];
                    g_mat[a][b] += add;
                    if (a != b) g_mat[b][a] += add;
                }
            }
        }
        for (int ck = 0; ck < n_cands; ++ck) {
            const int kind = cands[ck];
            if ((kind == 3 && (ws.periodic[1] || ws.periodic[2])) ||
                (kind == 4 && (ws.periodic[0] || ws.periodic[2])) ||
                (kind == 5 && (ws.periodic[0] || ws.periodic[1]))) {
                g_mat[ck][ck] += 1.0;
            }
        }

        double trace = 0.0;
        for (int a = 0; a < n_cands; ++a) trace += g_mat[a][a];
        const double zero_tol = 1.0e-11 * std::max(trace, 1.0);
        double eigs[6]{}, evecs[6][6]{};
        symmetric_eigen_6x6_cpu(g_mat, n_cands, eigs, evecs);

        const size_t first_mode = all_modes.size();
        for (int k = 0; k < n_cands; ++k) {
            if (std::fabs(eigs[k]) <= zero_tol) {
                std::vector<double> mode(ws.n_dof, 0.0);
                for (uint32_t d = 0; d < ws.n_dof; ++d) {
                    if (dof_comp[d] != comp) continue;
                    const double pos[3] = {dof_px[d], dof_py[d], dof_pz[d]};
                    double val = 0.0;
                    for (int a = 0; a < n_cands; ++a) {
                        if (evecs[a][k] != 0.0) {
                            val += evecs[a][k] * eval_rbm_candidate_cpu(cands[a], ws.dof_axis[d], pos, center, span);
                        }
                    }
                    mode[d] = val;
                }
                for (const auto &prev : all_modes) {
                    const double dp = deterministic_tree_dot_f64(mode.data(), prev.data(), ws.n_dof);
                    for (uint32_t d = 0; d < ws.n_dof; ++d) mode[d] -= dp * prev[d];
                }
                const double nrm = std::sqrt(std::max(deterministic_tree_dot_f64(mode.data(), mode.data(), ws.n_dof), 0.0));
                if (nrm > 1.0e-12) {
                    const double inv = 1.0 / nrm;
                    for (double &x : mode) x *= inv;
                    all_modes.push_back(std::move(mode));
                }
            }
        }
        if (all_modes.size() > first_mode) ws.rbm.component_ends.push_back(all_modes.size());
    }

    ws.rbm.total_modes = static_cast<uint32_t>(all_modes.size());
    ws.rbm.has_any = (ws.rbm.total_modes > 0u);
    ws.rbm.basis = all_modes;
    ws.rbm.pinned_dofs.clear();
    if (!ws.rbm.has_any) return;

    /* Greedy max-pivot 3-2-1 isostatic pin discovery */
    std::vector<std::vector<double>> rem = all_modes;
    for (size_t k = 0; k < rem.size(); ++k) {
        int32_t best_d = -1;
        double best_abs = 0.0;
        for (uint32_t d = 0; d < ws.n_dof; ++d) {
            const double av = std::fabs(rem[k][d]);
            if (av > best_abs) { best_abs = av; best_d = static_cast<int32_t>(d); }
        }
        if (best_d >= 0 && best_abs > 1.0e-14) {
            ws.rbm.pinned_dofs.push_back(best_d);
            const double piv = rem[k][best_d];
            for (size_t j = k + 1; j < rem.size(); ++j) {
                const double fac = rem[j][best_d] / piv;
                if (fac != 0.0) {
                    for (uint32_t d = 0; d < ws.n_dof; ++d) rem[j][d] -= fac * rem[k][d];
                }
            }
        }
    }
}

void cpu_hpc_rbm_project(const CpuHpcWorkspace &ws, std::vector<double> &vec) {
    if (!ws.rbm.has_any || vec.size() != ws.n_dof) return;
    for (const auto &mode : ws.rbm.basis) {
        const double dp = deterministic_tree_dot_f64(mode.data(), vec.data(), ws.n_dof);
#if defined(FULLMAG_FDM_HAS_OPENMP) && FULLMAG_FDM_HAS_OPENMP
        #pragma omp parallel for schedule(static)
#endif
        for (uint32_t d = 0; d < ws.n_dof; ++d) vec[d] -= dp * mode[d];
    }
}

void cpu_hpc_scatter_dof_to_u(CpuHpcWorkspace &ws, const std::vector<double> &x_dof) {
#if defined(FULLMAG_FDM_HAS_OPENMP) && FULLMAG_FDM_HAS_OPENMP
    #pragma omp parallel for schedule(static)
#endif
    for (uint32_t d = 0; d < ws.n_dof; ++d) {
        const uint8_t ax = ws.dof_axis[d];
        const int32_t f = ws.dof_face_idx[d];
        if (ax == 0u) ws.u.x[ws.dims.compact_fx_to_padded(f)] = x_dof[d];
        else if (ax == 1u) ws.u.y[ws.dims.compact_fy_to_padded(f)] = x_dof[d];
        else ws.u.z[ws.dims.compact_fz_to_padded(f)] = x_dof[d];
    }
}

void cpu_hpc_gather_u_to_dof(const CpuHpcWorkspace &ws, std::vector<double> &x_dof) {
    x_dof.resize(ws.n_dof);
#if defined(FULLMAG_FDM_HAS_OPENMP) && FULLMAG_FDM_HAS_OPENMP
    #pragma omp parallel for schedule(static)
#endif
    for (uint32_t d = 0; d < ws.n_dof; ++d) {
        const uint8_t ax = ws.dof_axis[d];
        const int32_t f = ws.dof_face_idx[d];
        if (ax == 0u) x_dof[d] = ws.u.x[ws.dims.compact_fx_to_padded(f)];
        else if (ax == 1u) x_dof[d] = ws.u.y[ws.dims.compact_fy_to_padded(f)];
        else x_dof[d] = ws.u.z[ws.dims.compact_fz_to_padded(f)];
    }
}

void cpu_hpc_eval_drives_at_time(CpuHpcWorkspace &ws, double time_s) {
    eval_drives_at_time_cpu(ws, time_s);
}

/* Assemble exact quasistatic RHS f_qs = F(u_free=0, u_dir=u_D, m, t) so K_h * u_free = f_qs.
 * When `freeze_zero_phi == true`, piezoelectric potential DOFs are held at Phi = 0 (for explicit
 * coupled symmetric indefinite saddle-point solves where Phi is solved simultaneously with u!). */
bool cpu_hpc_assemble_quasistatic_rhs_with_piezo_mode(
    CpuHpcWorkspace &ws,
    const double *m_mech,
    double time_s,
    std::vector<double> &rhs_dof,
    bool use_c_red,
    bool freeze_zero_phi)
{
    rhs_dof.assign(ws.n_dof, 0.0);
    if (ws.n_dof == 0u) return true;

    /* Evaluate forces with u_free = 0 (keeping Dirichlet faces at u_D!) and v = 0 using pre-allocated scratch */
    auto &ux0 = ws.scratch_work_x;
    auto &uy0 = ws.scratch_work_y;
    auto &uz0 = ws.scratch_work_z;
    if (ux0.alloc_count < ws.u.x.alloc_count) ux0.allocate_uninitialized(ws.u.x.count);
    if (uy0.alloc_count < ws.u.y.alloc_count) uy0.allocate_uninitialized(ws.u.y.count);
    if (uz0.alloc_count < ws.u.z.alloc_count) uz0.allocate_uninitialized(ws.u.z.count);
    numa_first_touch_zero_1d(ux0);
    numa_first_touch_zero_1d(uy0);
    numa_first_touch_zero_1d(uz0);
    for (uint64_t f = 0; f < ws.n_fx; ++f) {
        if (ws.faces_x[f].active && ws.faces_x[f].is_dirichlet) {
            ux0[ws.dims.compact_fx_to_padded(static_cast<int32_t>(f))] = ws.faces_x[f].dirichlet_value;
        }
    }
    for (uint64_t f = 0; f < ws.n_fy; ++f) {
        if (ws.faces_y[f].active && ws.faces_y[f].is_dirichlet) {
            uy0[ws.dims.compact_fy_to_padded(static_cast<int32_t>(f))] = ws.faces_y[f].dirichlet_value;
        }
    }
    for (uint64_t f = 0; f < ws.n_fz; ++f) {
        if (ws.faces_z[f].active && ws.faces_z[f].is_dirichlet) {
            uz0[ws.dims.compact_fz_to_padded(static_cast<int32_t>(f))] = ws.faces_z[f].dirichlet_value;
        }
    }

    if (ws.drives.has_any) eval_drives_at_time_cpu(ws, time_s);

    if (!solve_boundary_ghost_closure_cpu(
            ws, ux0.data(), uy0.data(), uz0.data(),
            nullptr, nullptr, nullptr, m_mech, 0.0,
            false, false, false, 0.0, false, true,
            !ws.drives.ghost_entries.empty(), !ws.drives.cell_entries.empty(), ws.matvec_g_lin)) {
        return false;
    }

    double *ep_ptrs[3] = {ws.edge_eps[0].data(), ws.edge_eps[1].data(), ws.edge_eps[2].data()};
    double *om_ptrs[3] = {ws.edge_omega[0].data(), ws.edge_omega[1].data(), ws.edge_omega[2].data()};
    compute_edge_kinematics_cpu(ws, ux0.data(), uy0.data(), uz0.data(), ws.matvec_g_lin.data(), false, ep_ptrs, om_ptrs);
    compute_cell_strains_and_rotations_cpu(
        ws, ux0.data(), uy0.data(), uz0.data(),
        ws.edge_eps[0].data(), ws.edge_eps[1].data(), ws.edge_eps[2].data(),
        ws.edge_omega[0].data(), ws.edge_omega[1].data(), ws.edge_omega[2].data(),
        ws.cell_eps_voigt.data(), ws.cell_omega.data());

    const double *piezo_sig_ptr = nullptr;
    if (ws.piezo.active) {
        std::string pz_err;
        if (freeze_zero_phi) {
            cpu_hpc_piezo_eval_given_phi(
                ws, ws.cell_eps_voigt.data(), nullptr, time_s, false,
                ws.piezo.cell_sigma_piezo.data(), nullptr);
        } else {
            if (!cpu_hpc_piezo_solve_for_strain(ws, ws.cell_eps_voigt.data(), time_s, false, pz_err)) {
                ws.last_error = pz_err;
                return false;
            }
        }
        if (ws.n_ghost > 0u && cpu_hpc_piezo_has_nonzero_shear(ws)) {
            std::vector<double> prev_g(ws.n_ghost, 0.0);
            for (int iter = 0; iter < 64; ++iter) {
                prev_g = ws.matvec_g_lin;
                if (!solve_boundary_ghost_closure_cpu(
                        ws, ux0.data(), uy0.data(), uz0.data(),
                        nullptr, nullptr, nullptr, m_mech, 0.0,
                        false, false, false, 0.0, false, true,
                        !ws.drives.ghost_entries.empty(), !ws.drives.cell_entries.empty(),
                        ws.matvec_g_lin, nullptr, ws.piezo.cell_sigma_piezo.data())) {
                    return false;
                }
                double max_dg = 0.0, max_g = 0.0;
                for (uint32_t g = 0; g < ws.n_ghost; ++g) {
                    max_dg = std::max(max_dg, std::fabs(ws.matvec_g_lin[g] - prev_g[g]));
                    max_g = std::max(max_g, std::fabs(ws.matvec_g_lin[g]));
                }
                compute_edge_kinematics_cpu(ws, ux0.data(), uy0.data(), uz0.data(), ws.matvec_g_lin.data(), false, ep_ptrs, om_ptrs);
                compute_cell_strains_and_rotations_cpu(
                    ws, ux0.data(), uy0.data(), uz0.data(),
                    ws.edge_eps[0].data(), ws.edge_eps[1].data(), ws.edge_eps[2].data(),
                    ws.edge_omega[0].data(), ws.edge_omega[1].data(), ws.edge_omega[2].data(),
                    ws.cell_eps_voigt.data(), ws.cell_omega.data());
                if (freeze_zero_phi) {
                    cpu_hpc_piezo_eval_given_phi(
                        ws, ws.cell_eps_voigt.data(), nullptr, time_s, false,
                        ws.piezo.cell_sigma_piezo.data(), nullptr);
                } else if (!cpu_hpc_piezo_solve_for_strain(ws, ws.cell_eps_voigt.data(), time_s, false, pz_err)) {
                    ws.last_error = pz_err;
                    return false;
                }
                if (max_dg <= 1.0e-14 * (max_g + 1.0e-15)) break;
            }
        }
        piezo_sig_ptr = ws.piezo.cell_sigma_piezo.data();
    }

    compute_cell_stresses_cpu(
        ws, ws.cell_eps_voigt.data(), nullptr, ws.cell_omega.data(), m_mech,
        ws.drives.cell_entries.empty() ? nullptr : ws.cell_drive_stress.data(),
        false, false, false, 0.0, true,
        ws.cell_sigma_norm.data(), ws.cell_anis_shear.data(), ws.cell_mel_rot.data(),
        use_c_red, nullptr, piezo_sig_ptr);

    const double *ep_c[3] = {ws.edge_eps[0].data(), ws.edge_eps[1].data(), ws.edge_eps[2].data()};
    double *osym[3] = {ws.edge_sigma_sym[0].data(), ws.edge_sigma_sym[1].data(), ws.edge_sigma_sym[2].data()};
    double *orot[3] = {ws.edge_sigma_rot[0].data(), ws.edge_sigma_rot[1].data(), ws.edge_sigma_rot[2].data()};
    compute_edge_stresses_cpu(ws, ep_c, nullptr, ws.cell_anis_shear.data(), ws.cell_mel_rot.data(),
                              false, false, 0.0, osym, orot);

    const double *osym_c[3] = {ws.edge_sigma_sym[0].data(), ws.edge_sigma_sym[1].data(), ws.edge_sigma_sym[2].data()};
    const double *orot_c[3] = {ws.edge_sigma_rot[0].data(), ws.edge_sigma_rot[1].data(), ws.edge_sigma_rot[2].data()};
    assemble_nodal_forces_deterministic_cpu(
        ws, ws.cell_sigma_norm.data(), osym_c, orot_c,
        ws.dyn_ghost_traction.data(), !ws.drives.ghost_entries.empty(), true,
        ws.fx.data(), ws.fy.data(), ws.fz.data());
    if (ws.drives.has_any) apply_drive_face_forces_cpu(ws);

    for (uint32_t d = 0; d < ws.n_dof; ++d) {
        const uint8_t ax = ws.dof_axis[d];
        const int32_t f = ws.dof_face_idx[d];
        rhs_dof[d] = (ax == 0u) ? ws.fx[f] : ((ax == 1u) ? ws.fy[f] : ws.fz[f]);
    }
    return true;
}

bool cpu_hpc_assemble_quasistatic_rhs_ex(
    CpuHpcWorkspace &ws,
    const double *m_mech,
    double time_s,
    std::vector<double> &rhs_dof,
    bool use_c_red)
{
    return cpu_hpc_assemble_quasistatic_rhs_with_piezo_mode(ws, m_mech, time_s, rhs_dof, use_c_red, false);
}

bool cpu_hpc_assemble_quasistatic_rhs(
    CpuHpcWorkspace &ws,
    const double *m_mech,
    double time_s,
    std::vector<double> &rhs_dof)
{
    return cpu_hpc_assemble_quasistatic_rhs_ex(ws, m_mech, time_s, rhs_dof, false);
}

/* Exact homogeneous linear stiffness matvec y = (K_h + K_rot(m) + K_shape(m) + K_piezo + ratio * C_KV) * x
 * including localized theta_c, PlaneStress2D, O(omega^2) rotational stiffness K_rot(m),
 * Nanson O(||s||^2) shape stiffness K_shape(m), piezoelectric Schur stiffening, and coupled ghost elimination! */
bool cpu_hpc_apply_stiffness_matvec_with_extra_stress(
    CpuHpcWorkspace &ws,
    const std::vector<double> &x_dof,
    const double *extra_cell_stress_6,
    std::vector<double> &y_dof,
    const double *m_mech,
    double linear_viscous_ratio,
    bool use_c_red,
    bool skip_internal_piezo)
{
    y_dof.assign(ws.n_dof, 0.0);
    if (ws.n_dof == 0u) return true;

    auto &ux = ws.scratch_work_x;
    auto &uy = ws.scratch_work_y;
    auto &uz = ws.scratch_work_z;
    if (ux.alloc_count < ws.u.x.alloc_count) ux.allocate_uninitialized(ws.u.x.count);
    if (uy.alloc_count < ws.u.y.alloc_count) uy.allocate_uninitialized(ws.u.y.count);
    if (uz.alloc_count < ws.u.z.alloc_count) uz.allocate_uninitialized(ws.u.z.count);
    numa_first_touch_zero_1d(ux);
    numa_first_touch_zero_1d(uy);
    numa_first_touch_zero_1d(uz);

#if defined(FULLMAG_FDM_HAS_OPENMP) && FULLMAG_FDM_HAS_OPENMP
    #pragma omp parallel for schedule(static)
#endif
    for (uint32_t d = 0; d < ws.n_dof; ++d) {
        const uint8_t ax = ws.dof_axis[d];
        const int32_t f = ws.dof_face_idx[d];
        if (ax == 0u) ux[ws.dims.compact_fx_to_padded(f)] = x_dof[d];
        else if (ax == 1u) uy[ws.dims.compact_fy_to_padded(f)] = x_dof[d];
        else uz[ws.dims.compact_fz_to_padded(f)] = x_dof[d];
    }

    const bool use_rot = (ws.include_rotation || ws.has_any_shape_rotation) && (m_mech != nullptr);
    if (!solve_boundary_ghost_closure_cpu(
            ws, ux.data(), uy.data(), uz.data(),
            nullptr, nullptr, nullptr, use_rot ? m_mech : nullptr, 0.0,
            false, false, true, linear_viscous_ratio, true, false, false, false,
            ws.matvec_g_lin, nullptr, extra_cell_stress_6)) {
        return false;
    }

    double *ep_ptrs[3] = {ws.edge_eps[0].data(), ws.edge_eps[1].data(), ws.edge_eps[2].data()};
    double *om_ptrs[3] = {
        use_rot ? ws.edge_omega[0].data() : nullptr,
        use_rot ? ws.edge_omega[1].data() : nullptr,
        use_rot ? ws.edge_omega[2].data() : nullptr,
    };
    compute_edge_kinematics_cpu(ws, ux.data(), uy.data(), uz.data(), ws.matvec_g_lin.data(), true,
                                ep_ptrs, use_rot ? om_ptrs : nullptr);
    compute_cell_strains_and_rotations_cpu(
        ws, ux.data(), uy.data(), uz.data(),
        ws.edge_eps[0].data(), ws.edge_eps[1].data(), ws.edge_eps[2].data(),
        om_ptrs[0], om_ptrs[1], om_ptrs[2],
        ws.cell_eps_voigt.data(), use_rot ? ws.cell_omega.data() : nullptr);

    const double *eff_extra_stress = extra_cell_stress_6;
    if (ws.piezo.active && !skip_internal_piezo) {
        std::string pz_err;
        if (!cpu_hpc_piezo_solve_for_strain(ws, ws.cell_eps_voigt.data(), 0.0, true, pz_err)) {
            ws.last_error = pz_err;
            return false;
        }
        if (ws.n_ghost > 0u && cpu_hpc_piezo_has_nonzero_shear(ws)) {
            std::vector<double> prev_g(ws.n_ghost, 0.0);
            for (int iter = 0; iter < 64; ++iter) {
                prev_g = ws.matvec_g_lin;
                if (!solve_boundary_ghost_closure_cpu(
                        ws, ux.data(), uy.data(), uz.data(),
                        nullptr, nullptr, nullptr, use_rot ? m_mech : nullptr, 0.0,
                        false, false, true, linear_viscous_ratio, true, false, false, false,
                        ws.matvec_g_lin, nullptr, ws.piezo.cell_sigma_piezo.data())) {
                    return false;
                }
                double max_dg = 0.0, max_g = 0.0;
                for (uint32_t g = 0; g < ws.n_ghost; ++g) {
                    max_dg = std::max(max_dg, std::fabs(ws.matvec_g_lin[g] - prev_g[g]));
                    max_g = std::max(max_g, std::fabs(ws.matvec_g_lin[g]));
                }
                compute_edge_kinematics_cpu(ws, ux.data(), uy.data(), uz.data(), ws.matvec_g_lin.data(), true,
                                            ep_ptrs, use_rot ? om_ptrs : nullptr);
                compute_cell_strains_and_rotations_cpu(
                    ws, ux.data(), uy.data(), uz.data(),
                    ws.edge_eps[0].data(), ws.edge_eps[1].data(), ws.edge_eps[2].data(),
                    om_ptrs[0], om_ptrs[1], om_ptrs[2],
                    ws.cell_eps_voigt.data(), use_rot ? ws.cell_omega.data() : nullptr);
                if (!cpu_hpc_piezo_solve_for_strain(ws, ws.cell_eps_voigt.data(), 0.0, true, pz_err)) {
                    ws.last_error = pz_err;
                    return false;
                }
                if (max_dg <= 1.0e-14 * (max_g + 1.0e-15)) break;
            }
        }
        eff_extra_stress = ws.piezo.cell_sigma_piezo.data();
    }

    compute_cell_stresses_cpu(
        ws, ws.cell_eps_voigt.data(), nullptr,
        use_rot ? ws.cell_omega.data() : nullptr,
        use_rot ? m_mech : nullptr, nullptr,
        linear_viscous_ratio > 0.0, false, true, linear_viscous_ratio, false,
        ws.cell_sigma_norm.data(), ws.cell_anis_shear.data(),
        use_rot ? ws.cell_mel_rot.data() : nullptr,
        use_c_red, nullptr, eff_extra_stress);

    const double *ep_c[3] = {ws.edge_eps[0].data(), ws.edge_eps[1].data(), ws.edge_eps[2].data()};
    double *osym[3] = {ws.edge_sigma_sym[0].data(), ws.edge_sigma_sym[1].data(), ws.edge_sigma_sym[2].data()};
    double *orot[3] = {ws.edge_sigma_rot[0].data(), ws.edge_sigma_rot[1].data(), ws.edge_sigma_rot[2].data()};
    compute_edge_stresses_cpu(ws, ep_c, nullptr, ws.cell_anis_shear.data(),
                              use_rot ? ws.cell_mel_rot.data() : nullptr,
                              linear_viscous_ratio > 0.0, false, linear_viscous_ratio, osym, orot);

    const double *osym_c[3] = {ws.edge_sigma_sym[0].data(), ws.edge_sigma_sym[1].data(), ws.edge_sigma_sym[2].data()};
    const double *orot_c[3] = {ws.edge_sigma_rot[0].data(), ws.edge_sigma_rot[1].data(), ws.edge_sigma_rot[2].data()};
    if (ws.matvec_fx.size() != ws.n_fx) ws.matvec_fx.resize(ws.n_fx);
    if (ws.matvec_fy.size() != ws.n_fy) ws.matvec_fy.resize(ws.n_fy);
    if (ws.matvec_fz.size() != ws.n_fz) ws.matvec_fz.resize(ws.n_fz);
    assemble_nodal_forces_deterministic_cpu(
        ws, ws.cell_sigma_norm.data(), osym_c, orot_c,
        nullptr, false, false, ws.matvec_fx.data(), ws.matvec_fy.data(), ws.matvec_fz.data());

    /* Force is -(K_h + K_rot + K_shape + K_piezo) * x, so K_eff * x = -F */
#if defined(FULLMAG_FDM_HAS_OPENMP) && FULLMAG_FDM_HAS_OPENMP
    #pragma omp parallel for schedule(static)
#endif
    for (uint32_t d = 0; d < ws.n_dof; ++d) {
        const uint8_t ax = ws.dof_axis[d];
        const int32_t f = ws.dof_face_idx[d];
        y_dof[d] = -((ax == 0u) ? ws.matvec_fx[f] : ((ax == 1u) ? ws.matvec_fy[f] : ws.matvec_fz[f]));
    }
    return true;
}

bool cpu_hpc_apply_stiffness_matvec_ex(
    CpuHpcWorkspace &ws,
    const std::vector<double> &x_dof,
    std::vector<double> &y_dof,
    const double *m_mech,
    double linear_viscous_ratio,
    bool use_c_red)
{
    return cpu_hpc_apply_stiffness_matvec_with_extra_stress(
        ws, x_dof, nullptr, y_dof, m_mech, linear_viscous_ratio, use_c_red, false);
}

bool cpu_hpc_apply_stiffness_matvec(
    CpuHpcWorkspace &ws,
    const std::vector<double> &x_dof,
    std::vector<double> &y_dof,
    const double *m_mech,
    double linear_viscous_ratio)
{
    return cpu_hpc_apply_stiffness_matvec_ex(ws, x_dof, y_dof, m_mech, linear_viscous_ratio, false);
}

bool cpu_hpc_evaluate_forces(
    CpuHpcWorkspace &ws,
    const double *m_mech,
    double time_s,
    double dt_step,
    bool update_bdf2_hist,
    bool advance_pml,
    const double *dm_dt)
{
    if (ws.drives.has_any) eval_drives_at_time_cpu(ws, time_s);

    const bool use_bdf_visc = ws.has_any_kv && dt_step > 0.0;
    const bool use_bdf2 = use_bdf_visc && can_use_bdf2_cpu(ws, dt_step);

    /* 0. PR 2 (v2.1) Pillar 1: Barnett lattice vorticity & reciprocal EdH stress (dynamic only) */
    const bool eval_barnett = ws.has_any_barnett &&
                              (ws.mode != FULLMAG_FDM_MECH_MODE_QUASISTATIC) &&
                              (m_mech != nullptr);
    const double *edh_ptr = nullptr;
    if (eval_barnett) {
        if (ws.cell_omega_lat.size() != 3u * ws.n_cells) ws.cell_omega_lat.assign(3u * ws.n_cells, 0.0);
        if (ws.cell_sigma_edh.size() != 3u * ws.n_cells) ws.cell_sigma_edh.assign(3u * ws.n_cells, 0.0);
        compute_cell_omega_lat_from_v_cpu(
            ws, ws.v.x.data(), ws.v.y.data(), ws.v.z.data(), nullptr, ws.cell_omega_lat.data());
        const double *dm_dt_eff = (dm_dt != nullptr)
            ? dm_dt
            : ((ws.has_dm_dt_aos && !ws.dm_dt_aos.empty()) ? ws.dm_dt_aos.data() : nullptr);
#if defined(FULLMAG_FDM_HAS_OPENMP) && FULLMAG_FDM_HAS_OPENMP
        #pragma omp parallel for schedule(static)
#endif
        for (uint64_t c = 0; c < ws.n_cells; ++c) {
            const uint16_t mid = ws.material_id_mask[c];
            if (mid == 0u || !ws.materials[mid].include_barnett) {
                ws.cell_sigma_edh[3u * c + 0u] = 0.0;
                ws.cell_sigma_edh[3u * c + 1u] = 0.0;
                ws.cell_sigma_edh[3u * c + 2u] = 0.0;
                continue;
            }
            double sig_edh[3]{};
            eval_barnett_edh_cell_cpu(
                ws.materials[mid], ws.magnetic_quadrature(), c, m_mech, dm_dt_eff,
                &ws.cell_omega_lat[3u * c], sig_edh);
            ws.cell_sigma_edh[3u * c + 0u] = sig_edh[0];
            ws.cell_sigma_edh[3u * c + 1u] = sig_edh[1];
            ws.cell_sigma_edh[3u * c + 2u] = sig_edh[2];
        }
        edh_ptr = ws.cell_sigma_edh.data();
    }

    /* 1. Ghost closure WITHOUT mutating bdf2_hist yet! */
    if (!solve_boundary_ghost_closure_cpu(
            ws, ws.u.x.data(), ws.u.y.data(), ws.u.z.data(),
            ws.v.x.data(), ws.v.y.data(), ws.v.z.data(),
            m_mech, dt_step, use_bdf_visc, false, false, 0.0, false, true,
            !ws.drives.ghost_entries.empty(), !ws.drives.cell_entries.empty(),
            ws.ghost_eps, edh_ptr)) {
        return false;
    }

    /* 2. Edge kinematics */
    double *ep_ptrs[3] = {ws.edge_eps[0].data(), ws.edge_eps[1].data(), ws.edge_eps[2].data()};
    double *om_ptrs[3] = {ws.edge_omega[0].data(), ws.edge_omega[1].data(), ws.edge_omega[2].data()};
    compute_edge_kinematics_cpu(ws, ws.u.x.data(), ws.u.y.data(), ws.u.z.data(),
                                ws.ghost_eps.data(), false, ep_ptrs, om_ptrs);

    /* 3. ADE-CFS-PML edge coordinate stretching */
    if (ws.pml.enabled) {
        for (uint8_t fam = 0u; fam < 3u; ++fam) {
            const uint8_t p = (fam == kEdgeYz) ? 1u : 0u;
            const uint8_t q = (fam == kEdgeXy) ? 1u : 2u;
            const uint32_t ex = ws.edge_dims[fam][0], ey = ws.edge_dims[fam][1];
            const uint64_t ne = ws.n_edges[fam];
            auto &psi_e = ws.pml.psi_edge_gamma[fam];
#if defined(FULLMAG_FDM_HAS_OPENMP) && FULLMAG_FDM_HAS_OPENMP
            #pragma omp parallel for schedule(static)
#endif
            for (uint64_t ei = 0; ei < ne; ++ei) {
                const auto &e = ws.edges[fam][ei];
                if (e.kind != kEdgeInterior) continue;
                const uint32_t ix = static_cast<uint32_t>(ei % ex);
                const uint32_t iy = static_cast<uint32_t>((ei / ex) % ey);
                const uint32_t iz = static_cast<uint32_t>(ei / (static_cast<uint64_t>(ex) * ey));
                const double pos[3] = {
                    ws.origin[0] + (ix + ((fam == kEdgeYz) ? 0.5 : 0.0)) * ws.dx,
                    ws.origin[1] + (iy + ((fam == kEdgeXz) ? 0.5 : 0.0)) * ws.dy,
                    ws.origin[2] + (iz + ((fam == kEdgeXy) ? 0.5 : 0.0)) * ws.dz,
                };
                double dq = 0.0, kq = 1.0, aq = 0.0, dp = 0.0, kp = 1.0, ap = 0.0;
                eval_pml_axis_cpu(ws.pml.axes[q], pos[q], pml_edge_owners(e, ws.material_id_mask.data()), dq, kq, aq);
                eval_pml_axis_cpu(ws.pml.axes[p], pos[p], pml_edge_owners(e, ws.material_id_mask.data()), dp, kp, ap);
                if (dq <= 0.0 && dp <= 0.0 && std::fabs(kq - 1.0) <= 1e-15 && std::fabs(kp - 1.0) <= 1e-15) continue;
                double g1_raw = 0.0, g2_raw = 0.0;
                edge_known_gammas_cpu(e, ws.dims, ws.u.x.data(), ws.u.y.data(), ws.u.z.data(), false, g1_raw, g2_raw);
                double psi1 = 0.0, psi2 = 0.0;
                if (dq > 0.0) {
                    psi1 = psi_e[2u * ei + 0u];
                    if (advance_pml && dt_step > 0.0) {
                        double b = 1.0, cc = 0.0;
                        pml_update_coeffs_cpu(dq, kq, aq, dt_step, b, cc);
                        psi1 = b * psi1 + cc * g1_raw;
                        psi_e[2u * ei + 0u] = psi1;
                    }
                }
                if (dp > 0.0) {
                    psi2 = psi_e[2u * ei + 1u];
                    if (advance_pml && dt_step > 0.0) {
                        double b = 1.0, cc = 0.0;
                        pml_update_coeffs_cpu(dp, kp, ap, dt_step, b, cc);
                        psi2 = b * psi2 + cc * g2_raw;
                        psi_e[2u * ei + 1u] = psi2;
                    }
                }
                const double g1 = g1_raw / kq + psi1;
                const double g2 = g2_raw / kp + psi2;
                ws.edge_eps[fam][ei] = 0.5 * (g1 + g2);
                ws.edge_omega[fam][ei] = 0.5 * (g1 - g2);
            }
        }
    }

    /* 4. Cell strains & rotations */
    compute_cell_strains_and_rotations_cpu(
        ws, ws.u.x.data(), ws.u.y.data(), ws.u.z.data(),
        ws.edge_eps[0].data(), ws.edge_eps[1].data(), ws.edge_eps[2].data(),
        ws.edge_omega[0].data(), ws.edge_omega[1].data(), ws.edge_omega[2].data(),
        ws.cell_eps_voigt.data(), ws.cell_omega.data());

    /* 5. ADE-CFS-PML cell normal strain stretching */
    if (ws.pml.enabled) {
#if defined(FULLMAG_FDM_HAS_OPENMP) && FULLMAG_FDM_HAS_OPENMP
        #pragma omp parallel for schedule(static)
#endif
        for (uint64_t c = 0; c < ws.n_cells; ++c) {
            if (ws.material_id_mask[c] == 0u) continue;
            const uint32_t ix = static_cast<uint32_t>(c % ws.nx);
            const uint32_t iy = static_cast<uint32_t>((c / ws.nx) % ws.ny);
            const uint32_t iz = static_cast<uint32_t>(c / (static_cast<uint64_t>(ws.nx) * ws.ny));
            const double pos[3] = {
                ws.origin[0] + (ix + 0.5) * ws.dx,
                ws.origin[1] + (iy + 0.5) * ws.dy,
                ws.origin[2] + (iz + 0.5) * ws.dz,
            };
            for (int a = 0; a < 3; ++a) {
                double d = 0.0, kappa = 1.0, alpha = 0.0;
                eval_pml_axis_cpu(ws.pml.axes[a], pos[a], PmlOwners{{ws.material_id_mask[c]}}, d, kappa, alpha);
                if (d <= 0.0 && std::fabs(kappa - 1.0) <= 1e-15) continue;
                const double raw = ws.cell_eps_voigt[6u * c + a];
                double psi = ws.pml.psi_cell_eps[3u * c + a];
                if (advance_pml && dt_step > 0.0) {
                    double b = 1.0, cc = 0.0;
                    pml_update_coeffs_cpu(d, kappa, alpha, dt_step, b, cc);
                    psi = b * psi + cc * raw;
                    ws.pml.psi_cell_eps[3u * c + a] = psi;
                }
                ws.cell_eps_voigt[6u * c + a] = raw / kappa + psi;
            }
        }
    }

    /* 5b. Track B1: Coupled quasi-electrostatic piezoelectric Gauss solve + exact free-surface ghost closure */
    const double *piezo_sig_ptr = nullptr;
    if (ws.piezo.active) {
        std::string pz_err;
        if (!cpu_hpc_piezo_solve_for_strain(ws, ws.cell_eps_voigt.data(), time_s, false, pz_err)) {
            ws.last_error = pz_err;
            return false;
        }
        if (ws.n_ghost > 0u && cpu_hpc_piezo_has_nonzero_shear(ws)) {
            std::vector<double> prev_g(ws.n_ghost, 0.0);
            for (int iter = 0; iter < 64; ++iter) {
                prev_g = ws.ghost_eps;
                if (!solve_boundary_ghost_closure_cpu(
                        ws, ws.u.x.data(), ws.u.y.data(), ws.u.z.data(),
                        ws.v.x.data(), ws.v.y.data(), ws.v.z.data(),
                        m_mech, dt_step, use_bdf_visc, false, false, 0.0, false, true,
                        !ws.drives.ghost_entries.empty(), !ws.drives.cell_entries.empty(),
                        ws.ghost_eps, edh_ptr, ws.piezo.cell_sigma_piezo.data())) {
                    return false;
                }
                double max_dg = 0.0, max_g = 0.0;
                for (uint32_t g = 0; g < ws.n_ghost; ++g) {
                    max_dg = std::max(max_dg, std::fabs(ws.ghost_eps[g] - prev_g[g]));
                    max_g = std::max(max_g, std::fabs(ws.ghost_eps[g]));
                }
                compute_edge_kinematics_cpu(ws, ws.u.x.data(), ws.u.y.data(), ws.u.z.data(),
                                            ws.ghost_eps.data(), false, ep_ptrs, om_ptrs);
                compute_cell_strains_and_rotations_cpu(
                    ws, ws.u.x.data(), ws.u.y.data(), ws.u.z.data(),
                    ws.edge_eps[0].data(), ws.edge_eps[1].data(), ws.edge_eps[2].data(),
                    ws.edge_omega[0].data(), ws.edge_omega[1].data(), ws.edge_omega[2].data(),
                    ws.cell_eps_voigt.data(), ws.cell_omega.data());
                if (!cpu_hpc_piezo_solve_for_strain(ws, ws.cell_eps_voigt.data(), time_s, false, pz_err)) {
                    ws.last_error = pz_err;
                    return false;
                }
                if (max_dg <= 1.0e-14 * (max_g + 1.0e-15)) break;
            }
        }
        piezo_sig_ptr = ws.piezo.cell_sigma_piezo.data();
    }

    /* 6. Velocity kinematics for Kelvin-Voigt (reading PRE-UPDATE bdf2_hist, zero heap alloc!) */
    if (ws.has_any_kv) {
        if (ws.ghost_g_edot.size() != ws.n_ghost) ws.ghost_g_edot.resize(ws.n_ghost);
        auto &g_edot = ws.ghost_g_edot;
        std::fill(g_edot.begin(), g_edot.end(), 0.0);
        if (dt_step > 0.0) {
            for (uint32_t gi = 0; gi < ws.n_ghost; ++gi) {
                const double en = ws.bdf2_hist[2u * gi + 0u];
                const double enm1 = ws.bdf2_hist[2u * gi + 1u];
                g_edot[gi] = use_bdf2
                    ? ((3.0 * ws.ghost_eps[gi] - 4.0 * en + enm1) / (2.0 * dt_step))
                    : ((ws.ghost_eps[gi] - en) / dt_step);
            }
        }
        double *ed_ptrs[3] = {ws.edge_edot[0].data(), ws.edge_edot[1].data(), ws.edge_edot[2].data()};
        compute_edge_kinematics_cpu(ws, ws.v.x.data(), ws.v.y.data(), ws.v.z.data(),
                                    g_edot.data(), true, ed_ptrs, nullptr);
        compute_cell_strains_and_rotations_cpu(
            ws, ws.v.x.data(), ws.v.y.data(), ws.v.z.data(),
            ws.edge_edot[0].data(), ws.edge_edot[1].data(), ws.edge_edot[2].data(),
            nullptr, nullptr, nullptr, ws.cell_edot_voigt.data(), nullptr);
    }

    /* 7. Commit BDF2 history strictly AFTER reading pre-update history! */
    if (update_bdf2_hist && ws.has_any_kv && dt_step > 0.0) {
        for (uint32_t gi = 0; gi < ws.n_ghost; ++gi) {
            ws.bdf2_hist[2u * gi + 1u] = ws.bdf2_hist[2u * gi + 0u];
            ws.bdf2_hist[2u * gi + 0u] = ws.ghost_eps[gi];
        }
        ws.bdf2_valid_steps += 1u;
        ws.bdf2_last_dt = dt_step;
    }

    /* 8. Cell & edge stresses */
    compute_cell_stresses_cpu(
        ws, ws.cell_eps_voigt.data(), ws.has_any_kv ? ws.cell_edot_voigt.data() : nullptr,
        ws.cell_omega.data(), m_mech,
        ws.drives.cell_entries.empty() ? nullptr : ws.cell_drive_stress.data(),
        ws.has_any_kv, false, false, 0.0, true,
        ws.cell_sigma_norm.data(), ws.cell_anis_shear.data(), ws.cell_mel_rot.data(),
        /*use_c_red=*/false, edh_ptr, piezo_sig_ptr);

    const double *ep_c[3] = {ws.edge_eps[0].data(), ws.edge_eps[1].data(), ws.edge_eps[2].data()};
    const double *ed_c[3] = {
        ws.has_any_kv ? ws.edge_edot[0].data() : nullptr,
        ws.has_any_kv ? ws.edge_edot[1].data() : nullptr,
        ws.has_any_kv ? ws.edge_edot[2].data() : nullptr,
    };
    double *osym[3] = {ws.edge_sigma_sym[0].data(), ws.edge_sigma_sym[1].data(), ws.edge_sigma_sym[2].data()};
    double *orot[3] = {ws.edge_sigma_rot[0].data(), ws.edge_sigma_rot[1].data(), ws.edge_sigma_rot[2].data()};
    compute_edge_stresses_cpu(ws, ep_c, ws.has_any_kv ? ed_c : nullptr,
                              ws.cell_anis_shear.data(), ws.cell_mel_rot.data(),
                              ws.has_any_kv, false, 0.0, osym, orot);

    /* 9. Deterministic race-free nodal force assembly + PML divergence + drive face forces */
    const double *osym_c[3] = {ws.edge_sigma_sym[0].data(), ws.edge_sigma_sym[1].data(), ws.edge_sigma_sym[2].data()};
    const double *orot_c[3] = {ws.edge_sigma_rot[0].data(), ws.edge_sigma_rot[1].data(), ws.edge_sigma_rot[2].data()};
    assemble_nodal_forces_deterministic_cpu(
        ws, ws.cell_sigma_norm.data(), osym_c, orot_c,
        ws.dyn_ghost_traction.data(), !ws.drives.ghost_entries.empty(), true,
        ws.fx.data(), ws.fy.data(), ws.fz.data());

    if (ws.pml.enabled) {
        auto update_ax = [&](double d, double kappa, double alpha, double d_raw, double &psi_slot) -> double {
            double psi = psi_slot;
            if (advance_pml && dt_step > 0.0) {
                double b = 1.0, cc = 0.0;
                pml_update_coeffs_cpu(d, kappa, alpha, dt_step, b, cc);
                psi = b * psi + cc * d_raw;
                psi_slot = psi;
            }
            return (1.0 / kappa - 1.0) * d_raw + psi;
        };
        /* x-faces */
#if defined(FULLMAG_FDM_HAS_OPENMP) && FULLMAG_FDM_HAS_OPENMP
        #pragma omp parallel for schedule(static)
#endif
        for (uint64_t f = 0; f < ws.n_fx; ++f) {
            const auto &info = ws.faces_x[f];
            if (!info.active || info.is_dirichlet) continue;
            const uint32_t ix = static_cast<uint32_t>(f % ws.fx_nx);
            const uint32_t iy = static_cast<uint32_t>((f / ws.fx_nx) % ws.ny);
            const uint32_t iz = static_cast<uint32_t>(f / (static_cast<uint64_t>(ws.fx_nx) * ws.ny));
            const double px = ws.origin[0] + ix * ws.dx, py = ws.origin[1] + (iy + 0.5) * ws.dy, pz = ws.origin[2] + (iz + 0.5) * ws.dz;
            double d0, k0, a0, d1, k1, a1, d2, k2, a2;
            eval_pml_axis_cpu(ws.pml.axes[0], px, pml_face_owners(info, ws.material_id_mask.data()), d0, k0, a0);
            eval_pml_axis_cpu(ws.pml.axes[1], py, pml_face_owners(info, ws.material_id_mask.data()), d1, k1, a1);
            eval_pml_axis_cpu(ws.pml.axes[2], pz, pml_face_owners(info, ws.material_id_mask.data()), d2, k2, a2);
            if (d0 <= 0.0 && d1 <= 0.0 && d2 <= 0.0) continue;
            double df = 0.0;
            if (d0 > 0.0 && info.c_minus >= 0 && info.c_plus >= 0) {
                const double dr = (ws.cell_sigma_norm[3u * info.c_plus] - ws.cell_sigma_norm[3u * info.c_minus]) * ws.inv_dx;
                df += info.control_volume * update_ax(d0, k0, a0, dr, ws.pml.psi_face_x[3u * f + 0u]);
            }
            if (d1 > 0.0) {
                const uint32_t iyp = ws.periodic[1] ? ((iy + 1u) % ws.ny) : (iy + 1u);
                const uint64_t em = (static_cast<uint64_t>(iz) * ws.fy_ny + iy) * ws.fx_nx + ix;
                const uint64_t ep = (static_cast<uint64_t>(iz) * ws.fy_ny + iyp) * ws.fx_nx + ix;
                const double dr = ((ws.edge_sigma_sym[kEdgeXy][ep] + ws.edge_sigma_rot[kEdgeXy][ep]) -
                                   (ws.edge_sigma_sym[kEdgeXy][em] + ws.edge_sigma_rot[kEdgeXy][em])) * ws.inv_dy;
                df += info.control_volume * update_ax(d1, k1, a1, dr, ws.pml.psi_face_x[3u * f + 1u]);
            }
            if (d2 > 0.0 && !ws.plane_stress_2d) {
                const uint32_t izp = ws.periodic[2] ? ((iz + 1u) % ws.nz) : (iz + 1u);
                const uint64_t em = (static_cast<uint64_t>(iz) * ws.ny + iy) * ws.fx_nx + ix;
                const uint64_t ep = (static_cast<uint64_t>(izp) * ws.ny + iy) * ws.fx_nx + ix;
                const double dr = ((ws.edge_sigma_sym[kEdgeXz][ep] + ws.edge_sigma_rot[kEdgeXz][ep]) -
                                   (ws.edge_sigma_sym[kEdgeXz][em] + ws.edge_sigma_rot[kEdgeXz][em])) * ws.inv_dz;
                df += info.control_volume * update_ax(d2, k2, a2, dr, ws.pml.psi_face_x[3u * f + 2u]);
            }
            ws.fx[f] += df;
        }
        /* y-faces */
#if defined(FULLMAG_FDM_HAS_OPENMP) && FULLMAG_FDM_HAS_OPENMP
        #pragma omp parallel for schedule(static)
#endif
        for (uint64_t f = 0; f < ws.n_fy; ++f) {
            const auto &info = ws.faces_y[f];
            if (!info.active || info.is_dirichlet) continue;
            const uint32_t ix = static_cast<uint32_t>(f % ws.nx);
            const uint32_t iy = static_cast<uint32_t>((f / ws.nx) % ws.fy_ny);
            const uint32_t iz = static_cast<uint32_t>(f / (static_cast<uint64_t>(ws.nx) * ws.fy_ny));
            const double px = ws.origin[0] + (ix + 0.5) * ws.dx, py = ws.origin[1] + iy * ws.dy, pz = ws.origin[2] + (iz + 0.5) * ws.dz;
            double d0, k0, a0, d1, k1, a1, d2, k2, a2;
            eval_pml_axis_cpu(ws.pml.axes[0], px, pml_face_owners(info, ws.material_id_mask.data()), d0, k0, a0);
            eval_pml_axis_cpu(ws.pml.axes[1], py, pml_face_owners(info, ws.material_id_mask.data()), d1, k1, a1);
            eval_pml_axis_cpu(ws.pml.axes[2], pz, pml_face_owners(info, ws.material_id_mask.data()), d2, k2, a2);
            if (d0 <= 0.0 && d1 <= 0.0 && d2 <= 0.0) continue;
            double df = 0.0;
            if (d0 > 0.0) {
                const uint32_t ixp = ws.periodic[0] ? ((ix + 1u) % ws.nx) : (ix + 1u);
                const uint64_t em = (static_cast<uint64_t>(iz) * ws.fy_ny + iy) * ws.fx_nx + ix;
                const uint64_t ep = (static_cast<uint64_t>(iz) * ws.fy_ny + iy) * ws.fx_nx + ixp;
                const double dr = ((ws.edge_sigma_sym[kEdgeXy][ep] - ws.edge_sigma_rot[kEdgeXy][ep]) -
                                   (ws.edge_sigma_sym[kEdgeXy][em] - ws.edge_sigma_rot[kEdgeXy][em])) * ws.inv_dx;
                df += info.control_volume * update_ax(d0, k0, a0, dr, ws.pml.psi_face_y[3u * f + 0u]);
            }
            if (d1 > 0.0 && info.c_minus >= 0 && info.c_plus >= 0) {
                const double dr = (ws.cell_sigma_norm[3u * info.c_plus + 1u] - ws.cell_sigma_norm[3u * info.c_minus + 1u]) * ws.inv_dy;
                df += info.control_volume * update_ax(d1, k1, a1, dr, ws.pml.psi_face_y[3u * f + 1u]);
            }
            if (d2 > 0.0 && !ws.plane_stress_2d) {
                const uint32_t izp = ws.periodic[2] ? ((iz + 1u) % ws.nz) : (iz + 1u);
                const uint64_t em = (static_cast<uint64_t>(iz) * ws.fy_ny + iy) * ws.nx + ix;
                const uint64_t ep = (static_cast<uint64_t>(izp) * ws.fy_ny + iy) * ws.nx + ix;
                const double dr = ((ws.edge_sigma_sym[kEdgeYz][ep] + ws.edge_sigma_rot[kEdgeYz][ep]) -
                                   (ws.edge_sigma_sym[kEdgeYz][em] + ws.edge_sigma_rot[kEdgeYz][em])) * ws.inv_dz;
                df += info.control_volume * update_ax(d2, k2, a2, dr, ws.pml.psi_face_y[3u * f + 2u]);
            }
            ws.fy[f] += df;
        }
        /* z-faces */
        if (!ws.plane_stress_2d) {
#if defined(FULLMAG_FDM_HAS_OPENMP) && FULLMAG_FDM_HAS_OPENMP
            #pragma omp parallel for schedule(static)
#endif
            for (uint64_t f = 0; f < ws.n_fz; ++f) {
                const auto &info = ws.faces_z[f];
                if (!info.active || info.is_dirichlet) continue;
                const uint32_t ix = static_cast<uint32_t>(f % ws.nx);
                const uint32_t iy = static_cast<uint32_t>((f / ws.nx) % ws.ny);
                const uint32_t iz = static_cast<uint32_t>(f / (static_cast<uint64_t>(ws.nx) * ws.ny));
                const double px = ws.origin[0] + (ix + 0.5) * ws.dx, py = ws.origin[1] + (iy + 0.5) * ws.dy, pz = ws.origin[2] + iz * ws.dz;
                double d0, k0, a0, d1, k1, a1, d2, k2, a2;
                eval_pml_axis_cpu(ws.pml.axes[0], px, pml_face_owners(info, ws.material_id_mask.data()), d0, k0, a0);
                eval_pml_axis_cpu(ws.pml.axes[1], py, pml_face_owners(info, ws.material_id_mask.data()), d1, k1, a1);
                eval_pml_axis_cpu(ws.pml.axes[2], pz, pml_face_owners(info, ws.material_id_mask.data()), d2, k2, a2);
                if (d0 <= 0.0 && d1 <= 0.0 && d2 <= 0.0) continue;
                double df = 0.0;
                if (d0 > 0.0) {
                    const uint32_t ixp = ws.periodic[0] ? ((ix + 1u) % ws.nx) : (ix + 1u);
                    const uint64_t em = (static_cast<uint64_t>(iz) * ws.ny + iy) * ws.fx_nx + ix;
                    const uint64_t ep = (static_cast<uint64_t>(iz) * ws.ny + iy) * ws.fx_nx + ixp;
                    const double dr = ((ws.edge_sigma_sym[kEdgeXz][ep] - ws.edge_sigma_rot[kEdgeXz][ep]) -
                                       (ws.edge_sigma_sym[kEdgeXz][em] - ws.edge_sigma_rot[kEdgeXz][em])) * ws.inv_dx;
                    df += info.control_volume * update_ax(d0, k0, a0, dr, ws.pml.psi_face_z[3u * f + 0u]);
                }
                if (d1 > 0.0) {
                    const uint32_t iyp = ws.periodic[1] ? ((iy + 1u) % ws.ny) : (iy + 1u);
                    const uint64_t em = (static_cast<uint64_t>(iz) * ws.fy_ny + iy) * ws.nx + ix;
                    const uint64_t ep = (static_cast<uint64_t>(iz) * ws.fy_ny + iyp) * ws.nx + ix;
                    const double dr = ((ws.edge_sigma_sym[kEdgeYz][ep] - ws.edge_sigma_rot[kEdgeYz][ep]) -
                                       (ws.edge_sigma_sym[kEdgeYz][em] - ws.edge_sigma_rot[kEdgeYz][em])) * ws.inv_dy;
                    df += info.control_volume * update_ax(d1, k1, a1, dr, ws.pml.psi_face_z[3u * f + 1u]);
                }
                if (d2 > 0.0 && info.c_minus >= 0 && info.c_plus >= 0) {
                    const double dr = (ws.cell_sigma_norm[3u * info.c_plus + 2u] - ws.cell_sigma_norm[3u * info.c_minus + 2u]) * ws.inv_dz;
                    df += info.control_volume * update_ax(d2, k2, a2, dr, ws.pml.psi_face_z[3u * f + 2u]);
                }
                ws.fz[f] += df;
            }
        }
    }

    if (ws.drives.has_any) apply_drive_face_forces_cpu(ws);
    ws.forces_valid = true;
    return true;
}

bool cpu_hpc_verlet_substep(
    CpuHpcWorkspace &ws,
    const double *m_start,
    const double *m_end,
    double t_start,
    double dt_sub,
    const double *dm_dt_start,
    const double *dm_dt_end)
{
    if (dt_sub <= 0.0) return true;
    if (ws.v22.has_v22) {
        return cpu_hpc_v22_verlet_substep(ws, m_start, m_end, t_start, dt_sub);
    }

    /* True distributed OpenMPI 2D column-halo execution when world_size > 1 */
    if (ws.mpi_halo && ws.mpi_halo->active() && ws.mpi_halo->world_size() > 1) {
        uint64_t int_cells = 0;
        std::string mpi_err;
        if (!ws.mpi_halo->distributed_verlet_substep(
                ws, m_start, m_end, t_start, dt_sub, int_cells, mpi_err,
                dm_dt_start, dm_dt_end)) {
            ws.last_error = mpi_err;
            return false;
        }
        return true;
    }

    if (!ws.forces_valid) {
        if (!cpu_hpc_evaluate_forces(ws, m_start, t_start, dt_sub, false, false, dm_dt_start)) {
            return false;
        }
    }

    const uint64_t off_y = ws.n_fx;
    const uint64_t off_z = ws.n_fx + ws.n_fy;
    const bool use_avx512 = cpu_supports_avx512() && !ws.thermal_bath_active;

    /* 1. Half-kick 1 + Drift (64x8x8 brick-blocked, AVX-512 when supported else portable) */
    if (use_avx512) {
        verlet_half_kick1_drift_brick_avx512(
            ws.fx_nx, ws.ny, ws.nz, ws.dims.pitch_x_fx, ws.dims.pitch_y_cell, ws.dims.pad_x,
            ws.faces_x.data(), ws.u.x.data(), ws.v.x.data(), ws.fx.data(),
            ws.u_next.x.data(), ws.v_next.x.data(), dt_sub);
        verlet_half_kick1_drift_brick_avx512(
            ws.nx, ws.fy_ny, ws.nz, ws.dims.pitch_x_cell, ws.dims.pitch_y_fy, ws.dims.pad_x,
            ws.faces_y.data(), ws.u.y.data(), ws.v.y.data(), ws.fy.data(),
            ws.u_next.y.data(), ws.v_next.y.data(), dt_sub);
        if (!ws.plane_stress_2d) {
            verlet_half_kick1_drift_brick_avx512(
                ws.nx, ws.ny, ws.fz_nz, ws.dims.pitch_x_cell, ws.dims.pitch_y_cell, ws.dims.pad_x,
                ws.faces_z.data(), ws.u.z.data(), ws.v.z.data(), ws.fz.data(),
                ws.u_next.z.data(), ws.v_next.z.data(), dt_sub);
        }
    } else {
        verlet_half_kick1_drift_portable(
            ws.fx_nx, ws.ny, ws.nz, ws.dims.pitch_x_fx, ws.dims.pitch_y_cell, ws.dims.pad_x,
            ws.faces_x.data(), ws.u.x.data(), ws.v.x.data(), ws.fx.data(),
            ws.u_next.x.data(), ws.v_next.x.data(), dt_sub,
            ws.thermal_bath_active, ws.temperature_k, ws.thermal_seed, ws.subcycle_step_id, 0u);
        verlet_half_kick1_drift_portable(
            ws.nx, ws.fy_ny, ws.nz, ws.dims.pitch_x_cell, ws.dims.pitch_y_fy, ws.dims.pad_x,
            ws.faces_y.data(), ws.u.y.data(), ws.v.y.data(), ws.fy.data(),
            ws.u_next.y.data(), ws.v_next.y.data(), dt_sub,
            ws.thermal_bath_active, ws.temperature_k, ws.thermal_seed, ws.subcycle_step_id, off_y);
        if (!ws.plane_stress_2d) {
            verlet_half_kick1_drift_portable(
                ws.nx, ws.ny, ws.fz_nz, ws.dims.pitch_x_cell, ws.dims.pitch_y_cell, ws.dims.pad_x,
                ws.faces_z.data(), ws.u.z.data(), ws.v.z.data(), ws.fz.data(),
                ws.u_next.z.data(), ws.v_next.z.data(), dt_sub,
                ws.thermal_bath_active, ws.temperature_k, ws.thermal_seed, ws.subcycle_step_id, off_z);
        }
    }

    /* Ping-pong pointer swap */
    std::swap(ws.u, ws.u_next);
    std::swap(ws.v, ws.v_next);

    /* 2. Force evaluation at (u^{n+1}, v^{n+1/2}, m_end, t_start + dt_sub) + BDF2 & PML advance */
    if (!cpu_hpc_evaluate_forces(ws, m_end, t_start + dt_sub, dt_sub, true, true, dm_dt_end)) {
        return false;
    }

    /* 3. Half-kick 2 */
    if (use_avx512) {
        verlet_half_kick2_brick_avx512(
            ws.fx_nx, ws.ny, ws.nz, ws.dims.pitch_x_fx, ws.dims.pitch_y_cell, ws.dims.pad_x,
            ws.faces_x.data(), ws.fx.data(), ws.v.x.data(), dt_sub);
        verlet_half_kick2_brick_avx512(
            ws.nx, ws.fy_ny, ws.nz, ws.dims.pitch_x_cell, ws.dims.pitch_y_fy, ws.dims.pad_x,
            ws.faces_y.data(), ws.fy.data(), ws.v.y.data(), dt_sub);
        if (!ws.plane_stress_2d) {
            verlet_half_kick2_brick_avx512(
                ws.nx, ws.ny, ws.fz_nz, ws.dims.pitch_x_cell, ws.dims.pitch_y_cell, ws.dims.pad_x,
                ws.faces_z.data(), ws.fz.data(), ws.v.z.data(), dt_sub);
        }
    } else {
        verlet_half_kick2_portable(
            ws.fx_nx, ws.ny, ws.nz, ws.dims.pitch_x_fx, ws.dims.pitch_y_cell, ws.dims.pad_x,
            ws.faces_x.data(), ws.fx.data(), ws.v.x.data(), dt_sub,
            ws.thermal_bath_active, ws.temperature_k, ws.thermal_seed, ws.subcycle_step_id, 0u);
        verlet_half_kick2_portable(
            ws.nx, ws.fy_ny, ws.nz, ws.dims.pitch_x_cell, ws.dims.pitch_y_fy, ws.dims.pad_x,
            ws.faces_y.data(), ws.fy.data(), ws.v.y.data(), dt_sub,
            ws.thermal_bath_active, ws.temperature_k, ws.thermal_seed, ws.subcycle_step_id, off_y);
        if (!ws.plane_stress_2d) {
            verlet_half_kick2_portable(
                ws.nx, ws.ny, ws.fz_nz, ws.dims.pitch_x_cell, ws.dims.pitch_y_cell, ws.dims.pad_x,
                ws.faces_z.data(), ws.fz.data(), ws.v.z.data(), dt_sub,
                ws.thermal_bath_active, ws.temperature_k, ws.thermal_seed, ws.subcycle_step_id, off_z);
        }
    }

    ws.subcycle_step_id += 1u;
    return true;
}

/* ============================================================================
 * IMEX-z 3-Scalar Thomas / Cyclic-Thomas + 2-Stage Trapezoidal PC2
 * ============================================================================ */

void cpu_hpc_imex_z_init(CpuHpcWorkspace &ws) {
    auto &im = ws.imex_z;
    im.periodic_z = (ws.periodic[2] != 0u);
    const uint32_t nx = ws.nx, ny = ws.ny, nz = ws.nz;
    const uint32_t fx_nx = ws.fx_nx, fy_ny = ws.fy_ny, fz_nz = ws.fz_nz;
    const double inv_dz2 = ws.inv_dz * ws.inv_dz;
    const bool per_z = im.periodic_z;

    im.kx_d.assign(ws.n_fx, 0.0); im.kx_o.assign(ws.n_fx, 0.0);
    im.cx_d.assign(ws.n_fx, 0.0); im.cx_o.assign(ws.n_fx, 0.0);
    im.ky_d.assign(ws.n_fy, 0.0); im.ky_o.assign(ws.n_fy, 0.0);
    im.cy_d.assign(ws.n_fy, 0.0); im.cy_o.assign(ws.n_fy, 0.0);
    im.kz_d.assign(ws.n_fz, 0.0); im.kz_o.assign(ws.n_fz, 0.0);
    im.cz_d.assign(ws.n_fz, 0.0); im.cz_o.assign(ws.n_fz, 0.0);

    /* X-columns (Xz edges) */
    for (uint32_t iy = 0; iy < ny; ++iy) {
        for (uint32_t ix = 0; ix < fx_nx; ++ix) {
            const uint64_t base = (static_cast<uint64_t>(iy) * fx_nx + ix) * nz;
            for (uint32_t iz = 0; iz < ws.edge_dims[kEdgeXz][2]; ++iz) {
                const uint64_t ei = (static_cast<uint64_t>(iz) * ny + iy) * fx_nx + ix;
                const auto &e = ws.edges[kEdgeXz][ei];
                if (e.kind == kEdgeAir || e.kind == kEdgeGhostQ || e.kind == kEdgeCornerBothFree) continue;
                double az_max = 1.0, akv_max = 2.0;
                for (uint8_t k = 0; k < e.n_mech; ++k) {
                    const auto &m = ws.materials[ws.material_id_mask[e.cells[k]]];
                    az_max = std::max(az_max, m.alpha_z);
                    akv_max = std::max(akv_max, m.alpha_kv_z);
                }
                const double wk = e.volume * inv_dz2 * az_max * e.c_eff;
                const double wc = e.volume * inv_dz2 * akv_max * e.eta_eff;
                if (e.kind == kEdgeInterior || e.kind == kEdgeGhostP || e.kind == kEdgeDirichletP) {
                    if (e.f_p_m >= 0 && e.f_p_p >= 0) {
                        const uint32_t zm = static_cast<uint32_t>(e.f_p_m / (fx_nx * ny));
                        const uint32_t zp = static_cast<uint32_t>(e.f_p_p / (fx_nx * ny));
                        if (zm == zp) continue; /* periodic_z with nz == 1: self-difference is identically 0! */
                        const bool ok_m = ws.faces_x[e.f_p_m].active && !ws.faces_x[e.f_p_m].is_dirichlet;
                        const bool ok_p = ws.faces_x[e.f_p_p].active && !ws.faces_x[e.f_p_p].is_dirichlet;
                        if (ok_m) { im.kx_d[base + zm] += wk; im.cx_d[base + zm] += wc; }
                        if (ok_p) { im.kx_d[base + zp] += wk; im.cx_d[base + zp] += wc; }
                        if (ok_m && ok_p) {
                            if (zp == zm + 1u) { im.kx_o[base + zm] -= wk; im.cx_o[base + zm] -= wc; }
                            else if (per_z && zm + 1u == nz && zp == 0u) {
                                im.kx_o[base + nz - 1u] -= wk; im.cx_o[base + nz - 1u] -= wc;
                            }
                        }
                    }
                } else if (e.kind == kEdgeDirichletQ || e.kind == kEdgeCornerBothDirichlet) {
                    const int32_t fin = (e.f_p_m >= 0) ? e.f_p_m : e.f_p_p;
                    if (fin >= 0 && ws.faces_x[fin].active && !ws.faces_x[fin].is_dirichlet) {
                        const uint32_t zf = static_cast<uint32_t>(fin / (fx_nx * ny));
                        im.kx_d[base + zf] += 4.0 * wk;
                        im.cx_d[base + zf] += 4.0 * wc;
                    }
                }
            }
        }
    }

    /* Y-columns (Yz edges) */
    for (uint32_t iy = 0; iy < fy_ny; ++iy) {
        for (uint32_t ix = 0; ix < nx; ++ix) {
            const uint64_t base = (static_cast<uint64_t>(iy) * nx + ix) * nz;
            for (uint32_t iz = 0; iz < ws.edge_dims[kEdgeYz][2]; ++iz) {
                const uint64_t ei = (static_cast<uint64_t>(iz) * fy_ny + iy) * nx + ix;
                const auto &e = ws.edges[kEdgeYz][ei];
                if (e.kind == kEdgeAir || e.kind == kEdgeGhostQ || e.kind == kEdgeCornerBothFree) continue;
                double az_max = 1.0, akv_max = 2.0;
                for (uint8_t k = 0; k < e.n_mech; ++k) {
                    const auto &m = ws.materials[ws.material_id_mask[e.cells[k]]];
                    az_max = std::max(az_max, m.alpha_z);
                    akv_max = std::max(akv_max, m.alpha_kv_z);
                }
                const double wk = e.volume * inv_dz2 * az_max * e.c_eff;
                const double wc = e.volume * inv_dz2 * akv_max * e.eta_eff;
                if (e.kind == kEdgeInterior || e.kind == kEdgeGhostP || e.kind == kEdgeDirichletP) {
                    if (e.f_p_m >= 0 && e.f_p_p >= 0) {
                        const uint32_t zm = static_cast<uint32_t>(e.f_p_m / (nx * fy_ny));
                        const uint32_t zp = static_cast<uint32_t>(e.f_p_p / (nx * fy_ny));
                        if (zm == zp) continue; /* periodic_z with nz == 1: self-difference is identically 0! */
                        const bool ok_m = ws.faces_y[e.f_p_m].active && !ws.faces_y[e.f_p_m].is_dirichlet;
                        const bool ok_p = ws.faces_y[e.f_p_p].active && !ws.faces_y[e.f_p_p].is_dirichlet;
                        if (ok_m) { im.ky_d[base + zm] += wk; im.cy_d[base + zm] += wc; }
                        if (ok_p) { im.ky_d[base + zp] += wk; im.cy_d[base + zp] += wc; }
                        if (ok_m && ok_p) {
                            if (zp == zm + 1u) { im.ky_o[base + zm] -= wk; im.cy_o[base + zm] -= wc; }
                            else if (per_z && zm + 1u == nz && zp == 0u) {
                                im.ky_o[base + nz - 1u] -= wk; im.cy_o[base + nz - 1u] -= wc;
                            }
                        }
                    }
                } else if (e.kind == kEdgeDirichletQ || e.kind == kEdgeCornerBothDirichlet) {
                    const int32_t fin = (e.f_p_m >= 0) ? e.f_p_m : e.f_p_p;
                    if (fin >= 0 && ws.faces_y[fin].active && !ws.faces_y[fin].is_dirichlet) {
                        const uint32_t zf = static_cast<uint32_t>(fin / (nx * fy_ny));
                        im.ky_d[base + zf] += 4.0 * wk;
                        im.cy_d[base + zf] += 4.0 * wc;
                    }
                }
            }
        }
    }

    /* Z-columns (normal C_33 / eta_33) */
    if (!ws.plane_stress_2d) {
        for (uint32_t iy = 0; iy < ny; ++iy) {
            for (uint32_t ix = 0; ix < nx; ++ix) {
                const uint64_t base = (static_cast<uint64_t>(iy) * nx + ix) * fz_nz;
                for (uint32_t iz = 0; iz < nz; ++iz) {
                    const uint64_t c = (static_cast<uint64_t>(iz) * ny + iy) * nx + ix;
                    const uint16_t mid = ws.material_id_mask[c];
                    if (mid == 0u) continue;
                    const auto &m = ws.materials[mid];
                    double c33_eff = m.c_voigt[2][2];
                    if (ws.piezo.active && mid < ws.piezo.materials.size() && ws.piezo.materials[mid].active != 0u) {
                        const double eps33 = ws.piezo.materials[mid].eps_s[2][2];
                        const double e33 = ws.piezo.materials[mid].e_voigt[2 * 6 + 2];
                        if (eps33 > 0.0) c33_eff += (e33 * e33) / eps33;
                    }
                    const double wk = ws.vc * inv_dz2 * m.alpha_z * c33_eff;
                    const double wc = ws.vc * inv_dz2 * m.alpha_kv_z * m.eta_voigt[2][2];
                    const uint32_t z0 = iz;
                    const uint32_t z1 = per_z ? ((iz + 1u) % nz) : (iz + 1u);
                    if (z0 == z1) continue; /* periodic_z with nz == 1: self-difference is identically 0! */
                    const uint64_t f0 = (static_cast<uint64_t>(z0) * ny + iy) * nx + ix;
                    const uint64_t f1 = (static_cast<uint64_t>(z1) * ny + iy) * nx + ix;
                    const bool ok0 = ws.faces_z[f0].active && !ws.faces_z[f0].is_dirichlet;
                    const bool ok1 = ws.faces_z[f1].active && !ws.faces_z[f1].is_dirichlet;
                    if (ok0) { im.kz_d[base + z0] += wk; im.cz_d[base + z0] += wc; }
                    if (ok1) { im.kz_d[base + z1] += wk; im.cz_d[base + z1] += wc; }
                    if (ok0 && ok1) {
                        if (z1 == z0 + 1u) { im.kz_o[base + z0] -= wk; im.cz_o[base + z0] -= wc; }
                        else if (per_z && z0 + 1u == nz && z1 == 0u) {
                            im.kz_o[base + fz_nz - 1u] -= wk; im.cz_o[base + fz_nz - 1u] -= wc;
                        }
                    }
                }
            }
        }
    }

    im.u_prev_x.assign(ws.n_fx, 0.0); im.u_prev_y.assign(ws.n_fy, 0.0); im.u_prev_z.assign(ws.n_fz, 0.0);
    im.f_el0_x.assign(ws.n_fx, 0.0); im.f_el0_y.assign(ws.n_fy, 0.0); im.f_el0_z.assign(ws.n_fz, 0.0);
    im.f_rem0_x.assign(ws.n_fx, 0.0); im.f_rem0_y.assign(ws.n_fy, 0.0); im.f_rem0_z.assign(ws.n_fz, 0.0);
    im.v_stage_x.assign(ws.n_fx, 0.0); im.v_stage_y.assign(ws.n_fy, 0.0); im.v_stage_z.assign(ws.n_fz, 0.0);
    im.rhs_x.assign(ws.n_fx, 0.0); im.rhs_y.assign(ws.n_fy, 0.0); im.rhs_z.assign(ws.n_fz, 0.0);
    im.sol_x.assign(ws.n_fx, 0.0); im.sol_y.assign(ws.n_fy, 0.0); im.sol_z.assign(ws.n_fz, 0.0);
    im.vert_x.assign(ws.n_fx, 0.0); im.vert_y.assign(ws.n_fy, 0.0); im.vert_z.assign(ws.n_fz, 0.0);
    /* Pre-allocate per-thread scratch for zero-allocation OpenMP IMEX-z column solvers */
    const uint32_t max_col_len = std::max<uint32_t>(std::max<uint32_t>(ws.nz, ws.fz_nz), 1u);
    const size_t min_stride = std::max<size_t>(64u, ((56u * static_cast<size_t>(max_col_len) + 7u) / 8u) * 8u);
#if defined(FULLMAG_FDM_HAS_OPENMP) && FULLMAG_FDM_HAS_OPENMP
    const int n_threads = std::max(omp_get_max_threads(), 1);
#else
    const int n_threads = 1;
#endif
    im.col_scratch_threads = n_threads;
    im.col_scratch_stride = min_stride;
    im.col_scratch.assign(static_cast<size_t>(n_threads) * min_stride, 0.0);
    im.has_u_prev = false;
    im.cached_dt = -1.0;
    im.initialized = true;
}

bool cpu_hpc_imex_z_substep(
    CpuHpcWorkspace &ws,
    const double *m_start,
    const double *m_end,
    double t_start,
    double dt_sub,
    const double *dm_dt_start,
    const double *dm_dt_end)
{
    if (dt_sub <= 0.0) return true;
    if (ws.v22.has_v22) {
        return cpu_hpc_v22_implicit_hht_substep(ws, m_start, m_end, t_start, dt_sub, -0.05);
    }
    if (!ws.imex_z.initialized) cpu_hpc_imex_z_init(ws);
    auto &im = ws.imex_z;
#if defined(FULLMAG_FDM_HAS_OPENMP) && FULLMAG_FDM_HAS_OPENMP
    const int cur_max_threads = std::max(omp_get_max_threads(), 1);
    if (cur_max_threads > im.col_scratch_threads) {
        im.col_scratch_threads = cur_max_threads;
        im.col_scratch.assign(static_cast<size_t>(cur_max_threads) * im.col_scratch_stride, 0.0);
    }
#endif

    /* 1. Pure elastic + magnetoelastic + drive force decoupled from KV */
    const bool saved_kv = ws.has_any_kv;
    ws.has_any_kv = false;
    const bool force_ok = cpu_hpc_evaluate_forces(ws, m_start, t_start, dt_sub, false, true, dm_dt_start);
    ws.has_any_kv = saved_kv;
    if (!force_ok) return false;
    std::copy(ws.fx.begin(), ws.fx.end(), im.f_el0_x.begin());
    std::copy(ws.fy.begin(), ws.fy.end(), im.f_el0_y.begin());
    std::copy(ws.fz.begin(), ws.fz.end(), im.f_el0_z.begin());

    const bool can_use_2step =
        im.has_u_prev && im.cached_dt > 0.0 &&
        std::fabs(dt_sub - im.cached_dt) <= 1.0e-12 * std::max(dt_sub, im.cached_dt);

    auto solve_tz_all = [&](const std::vector<double> &rx, const std::vector<double> &ry, const std::vector<double> &rz,
                            std::vector<double> &sx, std::vector<double> &sy, std::vector<double> &sz) {
        double *t_scratch = im.col_scratch.data();
        const size_t t_stride = im.col_scratch_stride;
        if (cpu_supports_avx512()) {
            if (im.periodic_z) {
                imex_z_solve_cyclic_tridiag_8cols_avx512(
                    ws.fx_nx, ws.ny, ws.nz, ws.faces_x.data(),
                    im.kx_d.data(), im.kx_o.data(), im.cx_d.data(), im.cx_o.data(),
                    dt_sub, rx.data(), sx.data(), t_scratch, t_stride);
                imex_z_solve_cyclic_tridiag_8cols_avx512(
                    ws.nx, ws.fy_ny, ws.nz, ws.faces_y.data(),
                    im.ky_d.data(), im.ky_o.data(), im.cy_d.data(), im.cy_o.data(),
                    dt_sub, ry.data(), sy.data(), t_scratch, t_stride);
                if (!ws.plane_stress_2d) {
                    imex_z_solve_cyclic_tridiag_8cols_avx512(
                        ws.nx, ws.ny, ws.fz_nz, ws.faces_z.data(),
                        im.kz_d.data(), im.kz_o.data(), im.cz_d.data(), im.cz_o.data(),
                        dt_sub, rz.data(), sz.data(), t_scratch, t_stride);
                }
            } else {
                imex_z_solve_tridiag_8cols_avx512(
                    ws.fx_nx, ws.ny, ws.nz, ws.faces_x.data(),
                    im.kx_d.data(), im.kx_o.data(), im.cx_d.data(), im.cx_o.data(),
                    dt_sub, rx.data(), sx.data(), t_scratch, t_stride);
                imex_z_solve_tridiag_8cols_avx512(
                    ws.nx, ws.fy_ny, ws.nz, ws.faces_y.data(),
                    im.ky_d.data(), im.ky_o.data(), im.cy_d.data(), im.cy_o.data(),
                    dt_sub, ry.data(), sy.data(), t_scratch, t_stride);
                if (!ws.plane_stress_2d) {
                    imex_z_solve_tridiag_8cols_avx512(
                        ws.nx, ws.ny, ws.fz_nz, ws.faces_z.data(),
                        im.kz_d.data(), im.kz_o.data(), im.cz_d.data(), im.cz_o.data(),
                        dt_sub, rz.data(), sz.data(), t_scratch, t_stride);
                }
            }
        } else {
            imex_z_solve_cols_portable(
                ws.fx_nx, ws.ny, ws.nz, ws.faces_x.data(),
                im.kx_d.data(), im.kx_o.data(), im.cx_d.data(), im.cx_o.data(),
                im.periodic_z, dt_sub, rx.data(), sx.data(), t_scratch, t_stride);
            imex_z_solve_cols_portable(
                ws.nx, ws.fy_ny, ws.nz, ws.faces_y.data(),
                im.ky_d.data(), im.ky_o.data(), im.cy_d.data(), im.cy_o.data(),
                im.periodic_z, dt_sub, ry.data(), sy.data(), t_scratch, t_stride);
            if (!ws.plane_stress_2d) {
                imex_z_solve_cols_portable(
                    ws.nx, ws.ny, ws.fz_nz, ws.faces_z.data(),
                    im.kz_d.data(), im.kz_o.data(), im.cz_d.data(), im.cz_o.data(),
                    im.periodic_z, dt_sub, rz.data(), sz.data(), t_scratch, t_stride);
            }
        }
    };

    if (im.vert_x.size() != ws.n_fx) im.vert_x.assign(ws.n_fx, 0.0);
    if (im.vert_y.size() != ws.n_fy) im.vert_y.assign(ws.n_fy, 0.0);
    if (im.vert_z.size() != ws.n_fz) im.vert_z.assign(ws.n_fz, 0.0);
    auto &vert_x = im.vert_x;
    auto &vert_y = im.vert_y;
    auto &vert_z = im.vert_z;

    auto apply_vert_all = [&](bool use_visc,
                              const std::vector<double> &ix_, const std::vector<double> &iy_, const std::vector<double> &iz_) {
        imex_apply_vertical_op_cpu(ws.fx_nx, ws.ny, ws.nz,
            use_visc ? im.cx_d.data() : im.kx_d.data(), use_visc ? im.cx_o.data() : im.kx_o.data(),
            im.periodic_z, ix_.data(), vert_x.data());
        imex_apply_vertical_op_cpu(ws.nx, ws.fy_ny, ws.nz,
            use_visc ? im.cy_d.data() : im.ky_d.data(), use_visc ? im.cy_o.data() : im.ky_o.data(),
            im.periodic_z, iy_.data(), vert_y.data());
        if (!ws.plane_stress_2d) {
            imex_apply_vertical_op_cpu(ws.nx, ws.ny, ws.fz_nz,
                use_visc ? im.cz_d.data() : im.kz_d.data(), use_visc ? im.cz_o.data() : im.kz_o.data(),
                im.periodic_z, iz_.data(), vert_z.data());
        }
    };

    const uint64_t off_y = ws.n_fx;
    const uint64_t off_z = ws.n_fx + ws.n_fy;

    if (!can_use_2step) {
#if defined(FULLMAG_FDM_HAS_OPENMP) && FULLMAG_FDM_HAS_OPENMP
        #pragma omp parallel for schedule(static)
#endif
        for (uint64_t f = 0; f < ws.n_fx; ++f) im.v_stage_x[f] = ws.v.x[ws.dims.compact_fx_to_padded(static_cast<int32_t>(f))];
#if defined(FULLMAG_FDM_HAS_OPENMP) && FULLMAG_FDM_HAS_OPENMP
        #pragma omp parallel for schedule(static)
#endif
        for (uint64_t f = 0; f < ws.n_fy; ++f) im.v_stage_y[f] = ws.v.y[ws.dims.compact_fy_to_padded(static_cast<int32_t>(f))];
        if (!ws.plane_stress_2d) {
#if defined(FULLMAG_FDM_HAS_OPENMP) && FULLMAG_FDM_HAS_OPENMP
            #pragma omp parallel for schedule(static)
#endif
            for (uint64_t f = 0; f < ws.n_fz; ++f) im.v_stage_z[f] = ws.v.z[ws.dims.compact_fz_to_padded(static_cast<int32_t>(f))];
        }
        if (ws.has_any_kv) {
            if (!eval_pure_viscous_force_cpu(ws, im.v_stage_x, im.v_stage_y, im.v_stage_z, im.f_rem0_x, im.f_rem0_y, im.f_rem0_z)) {
                return false;
            }
            apply_vert_all(true, im.v_stage_x, im.v_stage_y, im.v_stage_z);
        }
        auto build_startup = [&](const std::vector<CpuFaceInfo> &faces,
                                 const std::vector<double> &vc, const std::vector<double> &fe,
                                 const std::vector<double> &fr, const std::vector<double> &cv,
                                 uint64_t f_off, std::vector<double> &rhs) {
            const size_t nf = faces.size();
#if defined(FULLMAG_FDM_HAS_OPENMP) && FULLMAG_FDM_HAS_OPENMP
            #pragma omp parallel for schedule(static)
#endif
            for (size_t i = 0; i < nf; ++i) {
                const auto &info = faces[i];
                if (!info.active || info.is_dirichlet) { rhs[i] = 0.0; continue; }
                const double rem = ws.has_any_kv ? (fr[i] + cv[i]) : 0.0;
                const double th1 = deterministic_thermal_impulse_cpu(
                    ws.thermal_bath_active, ws.temperature_k, ws.thermal_seed, ws.subcycle_step_id, 1u,
                    f_off + i, info.thermal_mass_damping, info.mass, dt_sub);
                rhs[i] = dt_sub * info.mass * (vc[i] + th1) + 0.5 * dt_sub * dt_sub * (fe[i] + rem);
            }
        };
        build_startup(ws.faces_x, im.v_stage_x, im.f_el0_x, im.f_rem0_x, vert_x, 0u, im.rhs_x);
        build_startup(ws.faces_y, im.v_stage_y, im.f_el0_y, im.f_rem0_y, vert_y, off_y, im.rhs_y);
        if (!ws.plane_stress_2d) build_startup(ws.faces_z, im.v_stage_z, im.f_el0_z, im.f_rem0_z, vert_z, off_z, im.rhs_z);

        solve_tz_all(im.rhs_x, im.rhs_y, im.rhs_z, im.sol_x, im.sol_y, im.sol_z);

        auto commit_startup = [&](uint8_t ax, const std::vector<CpuFaceInfo> &faces,
                                  const std::vector<double> &du, uint64_t f_off,
                                  AlignedPaddedF64Buffer &up, AlignedPaddedF64Buffer &vp,
                                  std::vector<double> &u_prev) {
            const size_t nf = faces.size();
#if defined(FULLMAG_FDM_HAS_OPENMP) && FULLMAG_FDM_HAS_OPENMP
            #pragma omp parallel for schedule(static)
#endif
            for (size_t i = 0; i < nf; ++i) {
                const uint64_t p = (ax == 0u) ? ws.dims.compact_fx_to_padded(static_cast<int32_t>(i))
                                 : ((ax == 1u) ? ws.dims.compact_fy_to_padded(static_cast<int32_t>(i))
                                               : ws.dims.compact_fz_to_padded(static_cast<int32_t>(i)));
                const double u_old = up[p];
                u_prev[i] = u_old;
                const auto &info = faces[i];
                if (info.active && !info.is_dirichlet) {
                    const double th2 = deterministic_thermal_impulse_cpu(
                        ws.thermal_bath_active, ws.temperature_k, ws.thermal_seed, ws.subcycle_step_id, 2u,
                        f_off + i, info.thermal_mass_damping, info.mass, dt_sub);
                    up[p] = u_old + du[i];
                    vp[p] = du[i] / dt_sub + th2;
                } else if (info.active && info.is_dirichlet) {
                    up[p] = info.dirichlet_value;
                    vp[p] = 0.0;
                }
            }
        };
        commit_startup(0u, ws.faces_x, im.sol_x, 0u, ws.u.x, ws.v.x, im.u_prev_x);
        commit_startup(1u, ws.faces_y, im.sol_y, off_y, ws.u.y, ws.v.y, im.u_prev_y);
        if (!ws.plane_stress_2d) commit_startup(2u, ws.faces_z, im.sol_z, off_z, ws.u.z, ws.v.z, im.u_prev_z);
        im.has_u_prev = true;
        im.cached_dt = dt_sub;
    } else {
#if defined(FULLMAG_FDM_HAS_OPENMP) && FULLMAG_FDM_HAS_OPENMP
        #pragma omp parallel for schedule(static)
#endif
        for (uint64_t f = 0; f < ws.n_fx; ++f) im.v_stage_x[f] = ws.u.x[ws.dims.compact_fx_to_padded(static_cast<int32_t>(f))] - im.u_prev_x[f];
#if defined(FULLMAG_FDM_HAS_OPENMP) && FULLMAG_FDM_HAS_OPENMP
        #pragma omp parallel for schedule(static)
#endif
        for (uint64_t f = 0; f < ws.n_fy; ++f) im.v_stage_y[f] = ws.u.y[ws.dims.compact_fy_to_padded(static_cast<int32_t>(f))] - im.u_prev_y[f];
        if (!ws.plane_stress_2d) {
#if defined(FULLMAG_FDM_HAS_OPENMP) && FULLMAG_FDM_HAS_OPENMP
            #pragma omp parallel for schedule(static)
#endif
            for (uint64_t f = 0; f < ws.n_fz; ++f) im.v_stage_z[f] = ws.u.z[ws.dims.compact_fz_to_padded(static_cast<int32_t>(f))] - im.u_prev_z[f];
        }
        apply_vert_all(false, im.v_stage_x, im.v_stage_y, im.v_stage_z);

        const double dt2 = dt_sub * dt_sub;
        auto build_b_base = [&](const std::vector<CpuFaceInfo> &faces,
                                const std::vector<double> &diff, const std::vector<double> &kzd,
                                uint64_t f_off, std::vector<double> &b_io) {
            const size_t nf = faces.size();
#if defined(FULLMAG_FDM_HAS_OPENMP) && FULLMAG_FDM_HAS_OPENMP
            #pragma omp parallel for schedule(static)
#endif
            for (size_t i = 0; i < nf; ++i) {
                const auto &info = faces[i];
                if (!info.active || info.is_dirichlet) { b_io[i] = 0.0; continue; }
                const double th = deterministic_thermal_impulse_cpu(
                                      ws.thermal_bath_active, ws.temperature_k, ws.thermal_seed, ws.subcycle_step_id, 1u,
                                      f_off + i, info.thermal_mass_damping, info.mass, dt_sub) +
                                  deterministic_thermal_impulse_cpu(
                                      ws.thermal_bath_active, ws.temperature_k, ws.thermal_seed, ws.subcycle_step_id, 2u,
                                      f_off + i, info.thermal_mass_damping, info.mass, dt_sub);
                b_io[i] = 2.0 * info.mass * diff[i] + dt2 * kzd[i] + dt2 * b_io[i] + dt_sub * info.mass * th;
            }
        };
        build_b_base(ws.faces_x, im.v_stage_x, vert_x, 0u, im.f_el0_x);
        build_b_base(ws.faces_y, im.v_stage_y, vert_y, off_y, im.f_el0_y);
        if (!ws.plane_stress_2d) build_b_base(ws.faces_z, im.v_stage_z, vert_z, off_z, im.f_el0_z);

        if (!ws.has_any_kv) {
            solve_tz_all(im.f_el0_x, im.f_el0_y, im.f_el0_z, im.sol_x, im.sol_y, im.sol_z);
        } else {
            /* PC2 Stage 1 (Predictor): T_z * du_pred = b_base - dt * C_KV,rem * diff */
            if (!eval_pure_viscous_force_cpu(ws, im.v_stage_x, im.v_stage_y, im.v_stage_z, im.f_rem0_x, im.f_rem0_y, im.f_rem0_z)) {
                return false;
            }
            apply_vert_all(true, im.v_stage_x, im.v_stage_y, im.v_stage_z);
#if defined(FULLMAG_FDM_HAS_OPENMP) && FULLMAG_FDM_HAS_OPENMP
            #pragma omp parallel for schedule(static)
#endif
            for (size_t i = 0; i < ws.n_fx; ++i) im.rhs_x[i] = im.f_el0_x[i] + dt_sub * (im.f_rem0_x[i] + vert_x[i]);
#if defined(FULLMAG_FDM_HAS_OPENMP) && FULLMAG_FDM_HAS_OPENMP
            #pragma omp parallel for schedule(static)
#endif
            for (size_t i = 0; i < ws.n_fy; ++i) im.rhs_y[i] = im.f_el0_y[i] + dt_sub * (im.f_rem0_y[i] + vert_y[i]);
            if (!ws.plane_stress_2d) {
#if defined(FULLMAG_FDM_HAS_OPENMP) && FULLMAG_FDM_HAS_OPENMP
                #pragma omp parallel for schedule(static)
#endif
                for (size_t i = 0; i < ws.n_fz; ++i) im.rhs_z[i] = im.f_el0_z[i] + dt_sub * (im.f_rem0_z[i] + vert_z[i]);
            }
            solve_tz_all(im.rhs_x, im.rhs_y, im.rhs_z, im.v_stage_x, im.v_stage_y, im.v_stage_z);

            /* PC2 Stage 2 (Corrector): T_z * du^{n+1} = b_base - 0.5*dt * C_KV,rem * du_pred */
            if (!eval_pure_viscous_force_cpu(ws, im.v_stage_x, im.v_stage_y, im.v_stage_z, im.f_rem0_x, im.f_rem0_y, im.f_rem0_z)) {
                return false;
            }
            apply_vert_all(true, im.v_stage_x, im.v_stage_y, im.v_stage_z);
#if defined(FULLMAG_FDM_HAS_OPENMP) && FULLMAG_FDM_HAS_OPENMP
            #pragma omp parallel for schedule(static)
#endif
            for (size_t i = 0; i < ws.n_fx; ++i) im.rhs_x[i] = im.f_el0_x[i] + 0.5 * dt_sub * (im.f_rem0_x[i] + vert_x[i]);
#if defined(FULLMAG_FDM_HAS_OPENMP) && FULLMAG_FDM_HAS_OPENMP
            #pragma omp parallel for schedule(static)
#endif
            for (size_t i = 0; i < ws.n_fy; ++i) im.rhs_y[i] = im.f_el0_y[i] + 0.5 * dt_sub * (im.f_rem0_y[i] + vert_y[i]);
            if (!ws.plane_stress_2d) {
#if defined(FULLMAG_FDM_HAS_OPENMP) && FULLMAG_FDM_HAS_OPENMP
                #pragma omp parallel for schedule(static)
#endif
                for (size_t i = 0; i < ws.n_fz; ++i) im.rhs_z[i] = im.f_el0_z[i] + 0.5 * dt_sub * (im.f_rem0_z[i] + vert_z[i]);
            }
            solve_tz_all(im.rhs_x, im.rhs_y, im.rhs_z, im.sol_x, im.sol_y, im.sol_z);
        }

        auto commit_2step = [&](uint8_t ax, const std::vector<CpuFaceInfo> &faces,
                                const std::vector<double> &du,
                                AlignedPaddedF64Buffer &up, AlignedPaddedF64Buffer &vp,
                                std::vector<double> &u_prev) {
            const size_t nf = faces.size();
#if defined(FULLMAG_FDM_HAS_OPENMP) && FULLMAG_FDM_HAS_OPENMP
            #pragma omp parallel for schedule(static)
#endif
            for (size_t i = 0; i < nf; ++i) {
                const uint64_t p = (ax == 0u) ? ws.dims.compact_fx_to_padded(static_cast<int32_t>(i))
                                 : ((ax == 1u) ? ws.dims.compact_fy_to_padded(static_cast<int32_t>(i))
                                               : ws.dims.compact_fz_to_padded(static_cast<int32_t>(i)));
                const double u_old = up[p];
                const auto &info = faces[i];
                if (info.active && !info.is_dirichlet) {
                    const double u_next = u_prev[i] + du[i];
                    up[p] = u_next;
                    vp[p] = (u_next - u_old) / dt_sub;
                } else if (info.active && info.is_dirichlet) {
                    up[p] = info.dirichlet_value;
                    vp[p] = 0.0;
                }
                u_prev[i] = u_old;
            }
        };
        commit_2step(0u, ws.faces_x, im.sol_x, ws.u.x, ws.v.x, im.u_prev_x);
        commit_2step(1u, ws.faces_y, im.sol_y, ws.u.y, ws.v.y, im.u_prev_y);
        if (!ws.plane_stress_2d) commit_2step(2u, ws.faces_z, im.sol_z, ws.u.z, ws.v.z, im.u_prev_z);
    }

    /* Refresh boundary ghost shear with post-step magnetization m_end & real velocities, commit BDF2 */
    const double *m_post = (m_end != nullptr) ? m_end : m_start;
    if (ws.n_ghost > 0u) {
        if (ws.drives.has_any) eval_drives_at_time_cpu(ws, t_start + dt_sub);
        const double *edh_post = nullptr;
        if (ws.has_any_barnett && ws.mode != FULLMAG_FDM_MECH_MODE_QUASISTATIC && m_post != nullptr) {
            if (ws.cell_omega_lat.size() != 3u * ws.n_cells) ws.cell_omega_lat.assign(3u * ws.n_cells, 0.0);
            if (ws.cell_sigma_edh.size() != 3u * ws.n_cells) ws.cell_sigma_edh.assign(3u * ws.n_cells, 0.0);
            compute_cell_omega_lat_from_v_cpu(
                ws, ws.v.x.data(), ws.v.y.data(), ws.v.z.data(), nullptr, ws.cell_omega_lat.data());
            const double *dm_dt_post = (dm_dt_end != nullptr)
                ? dm_dt_end
                : ((dm_dt_start != nullptr)
                       ? dm_dt_start
                       : ((ws.has_dm_dt_aos && !ws.dm_dt_aos.empty()) ? ws.dm_dt_aos.data() : nullptr));
#if defined(FULLMAG_FDM_HAS_OPENMP) && FULLMAG_FDM_HAS_OPENMP
            #pragma omp parallel for schedule(static)
#endif
            for (uint64_t c = 0; c < ws.n_cells; ++c) {
                const uint16_t mid = ws.material_id_mask[c];
                if (mid == 0u || !ws.materials[mid].include_barnett) {
                    ws.cell_sigma_edh[3u * c + 0u] = 0.0;
                    ws.cell_sigma_edh[3u * c + 1u] = 0.0;
                    ws.cell_sigma_edh[3u * c + 2u] = 0.0;
                    continue;
                }
                double sig_edh[3]{};
                eval_barnett_edh_cell_cpu(
                    ws.materials[mid], ws.magnetic_quadrature(), c, m_post, dm_dt_post,
                    &ws.cell_omega_lat[3u * c], sig_edh);
                ws.cell_sigma_edh[3u * c + 0u] = sig_edh[0];
                ws.cell_sigma_edh[3u * c + 1u] = sig_edh[1];
                ws.cell_sigma_edh[3u * c + 2u] = sig_edh[2];
            }
            edh_post = ws.cell_sigma_edh.data();
        }
        if (!solve_boundary_ghost_closure_cpu(
                ws, ws.u.x.data(), ws.u.y.data(), ws.u.z.data(),
                ws.v.x.data(), ws.v.y.data(), ws.v.z.data(),
                m_post, dt_sub, ws.has_any_kv, false, false, 0.0, false, true,
                !ws.drives.ghost_entries.empty(), !ws.drives.cell_entries.empty(),
                ws.ghost_eps, edh_post)) {
            return false;
        }
        if (ws.has_any_kv) {
            for (uint32_t gi = 0; gi < ws.n_ghost; ++gi) {
                ws.bdf2_hist[2u * gi + 1u] = ws.bdf2_hist[2u * gi + 0u];
                ws.bdf2_hist[2u * gi + 0u] = ws.ghost_eps[gi];
            }
            ws.bdf2_valid_steps += 1u;
            ws.bdf2_last_dt = dt_sub;
        }
    }
    ws.forces_valid = false;
    ws.subcycle_step_id += 1u;
    return true;
}

bool cpu_hpc_advance_stage_subcycled(
    CpuHpcWorkspace &ws,
    double t_start,
    double dt_stage,
    const double *m_start,
    const double *m_end,
    const double *dm_dt_start,
    const double *dm_dt_end)
{
    if (dt_stage <= 0.0) return true;
    const uint32_t n_sub = std::max<uint32_t>(1u, static_cast<uint32_t>(std::ceil(dt_stage / std::max(ws.dt_mech_s, 1.0e-30))));
    const double dt_sub = dt_stage / static_cast<double>(n_sub);

    const bool use_barnett = ws.has_any_barnett && (ws.mode != FULLMAG_FDM_MECH_MODE_QUASISTATIC);
    if (use_barnett) {
        ws.forces_valid = false;
    }

    auto lerp_m = [&](double alpha, std::vector<double> &out, std::vector<double> *out_dm_dt) {
        if (out.size() != 3u * ws.magnetic_sample_count) out.resize(3u * ws.magnetic_sample_count);
        if (out_dm_dt != nullptr && out_dm_dt->size() != 3u * ws.magnetic_sample_count) {
            out_dm_dt->resize(3u * ws.magnetic_sample_count);
        }
        const double w0 = 1.0 - alpha;
        const bool have_explicit_dm = (dm_dt_start != nullptr || dm_dt_end != nullptr);
        const double *d0 = (dm_dt_start != nullptr) ? dm_dt_start : dm_dt_end;
        const double *d1 = (dm_dt_end != nullptr) ? dm_dt_end : dm_dt_start;
        const double inv_dt_stage = 1.0 / dt_stage;
#if defined(FULLMAG_FDM_HAS_OPENMP) && FULLMAG_FDM_HAS_OPENMP
        #pragma omp parallel for schedule(static)
#endif
        for (uint64_t c = 0; c < ws.magnetic_sample_count; ++c) {
            const double px = w0 * m_start[3u * c + 0u] + alpha * m_end[3u * c + 0u];
            const double py = w0 * m_start[3u * c + 1u] + alpha * m_end[3u * c + 1u];
            const double pz = w0 * m_start[3u * c + 2u] + alpha * m_end[3u * c + 2u];
            const double n = std::sqrt(px * px + py * py + pz * pz);
            double x = px, y = py, z = pz;
            if (n > 1.0e-30) { x /= n; y /= n; z /= n; }
            out[3u * c + 0u] = x; out[3u * c + 1u] = y; out[3u * c + 2u] = z;
            if (out_dm_dt != nullptr) {
                double dx = 0.0, dy = 0.0, dz = 0.0;
                if (have_explicit_dm) {
                    dx = w0 * d0[3u * c + 0u] + alpha * d1[3u * c + 0u];
                    dy = w0 * d0[3u * c + 1u] + alpha * d1[3u * c + 1u];
                    dz = w0 * d0[3u * c + 2u] + alpha * d1[3u * c + 2u];
                } else {
                    const double dpx = (m_end[3u * c + 0u] - m_start[3u * c + 0u]) * inv_dt_stage;
                    const double dpy = (m_end[3u * c + 1u] - m_start[3u * c + 1u]) * inv_dt_stage;
                    const double dpz = (m_end[3u * c + 2u] - m_start[3u * c + 2u]) * inv_dt_stage;
                    const double inv_n = (n > 1.0e-30) ? (1.0 / n) : 0.0;
                    dx = dpx * inv_n; dy = dpy * inv_n; dz = dpz * inv_n;
                }
                const double dot = dx * x + dy * y + dz * z;
                (*out_dm_dt)[3u * c + 0u] = dx - dot * x;
                (*out_dm_dt)[3u * c + 1u] = dy - dot * y;
                (*out_dm_dt)[3u * c + 2u] = dz - dot * z;
            }
        }
    };

    const bool use_stored_dm_dt = use_barnett && dm_dt_start == nullptr && dm_dt_end == nullptr &&
                                  ws.has_dm_dt_aos && ws.dm_dt_aos.size() == 3u * ws.magnetic_sample_count;
    const bool compute_stage_dm_dt = use_barnett && !use_stored_dm_dt;

    for (uint32_t s = 0; s < n_sub; ++s) {
        const double a0 = static_cast<double>(s) / static_cast<double>(n_sub);
        const double a1 = static_cast<double>(s + 1u) / static_cast<double>(n_sub);
        lerp_m(a0, ws.m_mech_stage_a, compute_stage_dm_dt ? &ws.dm_dt_stage_a : nullptr);
        lerp_m(a1, ws.m_mech_stage_b, compute_stage_dm_dt ? &ws.dm_dt_stage_b : nullptr);
        const double *dm_a = use_stored_dm_dt ? ws.dm_dt_aos.data()
                                              : (compute_stage_dm_dt ? ws.dm_dt_stage_a.data() : nullptr);
        const double *dm_b = use_stored_dm_dt ? ws.dm_dt_aos.data()
                                              : (compute_stage_dm_dt ? ws.dm_dt_stage_b.data() : nullptr);
        const double ts = t_start + static_cast<double>(s) * dt_sub;
        if (ws.mode == FULLMAG_FDM_MECH_MODE_IMEX_Z_HEVI) {
            if (!cpu_hpc_imex_z_substep(ws, ws.m_mech_stage_a.data(), ws.m_mech_stage_b.data(),
                                        ts, dt_sub, dm_a, dm_b)) {
                return false;
            }
        } else {
            if (!cpu_hpc_verlet_substep(ws, ws.m_mech_stage_a.data(), ws.m_mech_stage_b.data(),
                                        ts, dt_sub, dm_a, dm_b)) {
                return false;
            }
        }
    }
    return true;
}

bool cpu_hpc_advance_hermite_corrector_on_stages(
    CpuHpcWorkspace &ws,
    double t_start,
    double h_step,
    const double *stage_nodes,
    uint32_t stage_node_count,
    const double *m0,
    const double *h_dm0,
    const double *m1,
    const double *h_dm1,
    double atol_u,
    double rtol_u,
    double &out_eta_u)
{
    out_eta_u = 0.0;
    if (h_step <= 0.0 || !ws.has_snapshot) return true;

    const bool mpi_active = (ws.mpi_halo && ws.mpi_halo->active() && ws.mpi_halo->world_size() > 1);
    const bool use_barnett = ws.has_any_barnett && (ws.mode != FULLMAG_FDM_MECH_MODE_QUASISTATIC);

    /* Capture predictor state u_pred before rewinding to pre-step snapshot (pre-allocated scratch!) */
    auto &u_pred_dof = ws.scratch_u_pred_dof;
    cpu_hpc_gather_u_to_dof(ws, u_pred_dof);

    /* Rewind to pre-step snapshot & gather u_ref (pre-allocated scratch!) */
    cpu_hpc_snapshot_restore(ws, ws.snapshot_slot);
    if (use_barnett) {
        ws.forces_valid = false;
    }
    auto &u_ref_dof = ws.scratch_u_ref_dof;
    cpu_hpc_gather_u_to_dof(ws, u_ref_dof);

    auto eval_hermite = [&](double theta, std::vector<double> &out, std::vector<double> *out_dm_dt) {
        if (out.size() != 3u * ws.magnetic_sample_count) out.resize(3u * ws.magnetic_sample_count);
        if (out_dm_dt != nullptr && out_dm_dt->size() != 3u * ws.magnetic_sample_count) {
            out_dm_dt->resize(3u * ws.magnetic_sample_count);
        }
        const double t = std::min(std::max(theta, 0.0), 1.0);
        const double t2 = t * t, t3 = t2 * t;
        const double h00 = 2.0 * t3 - 3.0 * t2 + 1.0;
        const double h10 = t3 - 2.0 * t2 + t;
        const double h01 = -2.0 * t3 + 3.0 * t2;
        const double h11 = t3 - t2;
        const double dh00 = 6.0 * t2 - 6.0 * t;
        const double dh10 = 3.0 * t2 - 4.0 * t + 1.0;
        const double dh01 = -6.0 * t2 + 6.0 * t;
        const double dh11 = 3.0 * t2 - 2.0 * t;
        const double inv_h = 1.0 / h_step;
#if defined(FULLMAG_FDM_HAS_OPENMP) && FULLMAG_FDM_HAS_OPENMP
        #pragma omp parallel for schedule(static)
#endif
        for (uint64_t c = 0; c < ws.magnetic_sample_count; ++c) {
            const double px = h00 * m0[3u * c + 0u] + h10 * h_dm0[3u * c + 0u] + h01 * m1[3u * c + 0u] + h11 * h_dm1[3u * c + 0u];
            const double py = h00 * m0[3u * c + 1u] + h10 * h_dm0[3u * c + 1u] + h01 * m1[3u * c + 1u] + h11 * h_dm1[3u * c + 1u];
            const double pz = h00 * m0[3u * c + 2u] + h10 * h_dm0[3u * c + 2u] + h01 * m1[3u * c + 2u] + h11 * h_dm1[3u * c + 2u];
            const double n = std::sqrt(px * px + py * py + pz * pz);
            double mx = m0[3u * c + 0u], my = m0[3u * c + 1u], mz = m0[3u * c + 2u];
            if (n > 1.0e-30) {
                mx = px / n; my = py / n; mz = pz / n;
            }
            out[3u * c + 0u] = mx; out[3u * c + 1u] = my; out[3u * c + 2u] = mz;
            if (out_dm_dt != nullptr) {
                if (n > 1.0e-30) {
                    const double dpx = dh00 * m0[3u * c + 0u] + dh10 * h_dm0[3u * c + 0u] + dh01 * m1[3u * c + 0u] + dh11 * h_dm1[3u * c + 0u];
                    const double dpy = dh00 * m0[3u * c + 1u] + dh10 * h_dm0[3u * c + 1u] + dh01 * m1[3u * c + 1u] + dh11 * h_dm1[3u * c + 1u];
                    const double dpz = dh00 * m0[3u * c + 2u] + dh10 * h_dm0[3u * c + 2u] + dh01 * m1[3u * c + 2u] + dh11 * h_dm1[3u * c + 2u];
                    const double dot = dpx * mx + dpy * my + dpz * mz;
                    const double scale = inv_h / n;
                    (*out_dm_dt)[3u * c + 0u] = (dpx - dot * mx) * scale;
                    (*out_dm_dt)[3u * c + 1u] = (dpy - dot * my) * scale;
                    (*out_dm_dt)[3u * c + 2u] = (dpz - dot * mz) * scale;
                } else {
                    (*out_dm_dt)[3u * c + 0u] = 0.0;
                    (*out_dm_dt)[3u * c + 1u] = 0.0;
                    (*out_dm_dt)[3u * c + 2u] = 0.0;
                }
            }
        }
    };

    const double default_nodes[2] = {0.0, 1.0};
    const double *nodes = (stage_nodes != nullptr && stage_node_count >= 2u) ? stage_nodes : default_nodes;
    const uint32_t n_nodes = (stage_nodes != nullptr && stage_node_count >= 2u) ? stage_node_count : 2u;

    for (uint32_t w = 0; w + 1u < n_nodes; ++w) {
        const double c0 = nodes[w];
        const double c1 = nodes[w + 1u];
        const double dc = c1 - c0;
        if (dc <= 0.0) continue;
        const double dt_window = dc * h_step;
        const double t_w0 = t_start + c0 * h_step;
        const uint32_t n_sub = std::max<uint32_t>(1u, static_cast<uint32_t>(std::ceil(dt_window / std::max(ws.dt_mech_s, 1.0e-30))));
        const double dt_sub = dt_window / static_cast<double>(n_sub);

        for (uint32_t s = 0; s < n_sub; ++s) {
            const double th0 = c0 + dc * (static_cast<double>(s) / static_cast<double>(n_sub));
            const double th1 = c0 + dc * (static_cast<double>(s + 1u) / static_cast<double>(n_sub));
            eval_hermite(th0, ws.m_mech_stage_a, use_barnett ? &ws.dm_dt_stage_a : nullptr);
            eval_hermite(th1, ws.m_mech_stage_b, use_barnett ? &ws.dm_dt_stage_b : nullptr);
            const double *dm_a = use_barnett ? ws.dm_dt_stage_a.data() : nullptr;
            const double *dm_b = use_barnett ? ws.dm_dt_stage_b.data() : nullptr;
            const double ts = t_w0 + static_cast<double>(s) * dt_sub;
            if (ws.mode == FULLMAG_FDM_MECH_MODE_IMEX_Z_HEVI) {
                if (!cpu_hpc_imex_z_substep(ws, ws.m_mech_stage_a.data(), ws.m_mech_stage_b.data(),
                                            ts, dt_sub, dm_a, dm_b)) {
                    return false;
                }
            } else {
                if (!cpu_hpc_verlet_substep(ws, ws.m_mech_stage_a.data(), ws.m_mech_stage_b.data(),
                                            ts, dt_sub, dm_a, dm_b)) {
                    return false;
                }
            }
        }
    }
    if (use_barnett && ws.dm_dt_stage_b.size() == 3u * ws.magnetic_sample_count) {
        if (ws.dm_dt_aos.size() != 3u * ws.magnetic_sample_count) {
            ws.dm_dt_aos.resize(3u * ws.magnetic_sample_count);
        }
        std::copy(ws.dm_dt_stage_b.begin(), ws.dm_dt_stage_b.end(), ws.dm_dt_aos.begin());
        ws.has_dm_dt_aos = true;
    }

    auto &u_corr_dof = ws.scratch_u_corr_dof;
    cpu_hpc_gather_u_to_dof(ws, u_corr_dof);
    double local_max_eta = 0.0;
    for (uint32_t d = 0; d < ws.n_dof; ++d) {
        if (mpi_active && !ws.mpi_halo->owns_face(ws, ws.dof_axis[d], ws.dof_face_idx[d])) {
            continue;
        }
        const double scale = atol_u + rtol_u * std::max(std::fabs(u_ref_dof[d]), std::fabs(u_corr_dof[d]));
        const double eta = std::fabs(u_corr_dof[d] - u_pred_dof[d]) / std::max(scale, 1.0e-300);
        if (eta > local_max_eta) local_max_eta = eta;
    }
    double max_eta = local_max_eta;
    if (mpi_active) {
        if (!ws.mpi_halo->allreduce_max(local_max_eta, max_eta)) {
            ws.last_error = "cpu_hpc_advance_hermite_corrector_on_stages: MPI allreduce_max failed";
            return false;
        }
    }
    ws.last_eta_u = max_eta;
    out_eta_u = max_eta;
    return true;
}

bool cpu_hpc_advance_hermite_corrector(
    CpuHpcWorkspace &ws,
    double t_start,
    double h_step,
    const double *m0,
    const double *h_dm0,
    const double *m1,
    const double *h_dm1,
    double atol_u,
    double rtol_u,
    double &out_eta_u)
{
    static constexpr double kSingleWindow[2] = {0.0, 1.0};
    return cpu_hpc_advance_hermite_corrector_on_stages(
        ws, t_start, h_step, kSingleWindow, 2u, m0, h_dm0, m1, h_dm1, atol_u, rtol_u, out_eta_u);
}

/* ============================================================================
 * Non-Mutating H_mel, Energies (Deterministic Block-Tree Kahan), & Field Copy
 * ============================================================================ */

bool cpu_hpc_eval_h_mel_and_energies(
    CpuHpcWorkspace &ws,
    const double *m_mech,
    double time_s,
    double *out_h_mel_soa,
    bool solve_ghost_if_needed)
{
    if (ws.v22.has_v22) {
        (void)solve_ghost_if_needed;
        return cpu_hpc_v22_eval_h_mel_and_energies(ws, m_mech, time_s, out_h_mel_soa);
    }
    const bool mpi_active = (ws.mpi_halo && ws.mpi_halo->active() && ws.mpi_halo->world_size() > 1);
    if (ws.drives.has_any) eval_drives_at_time_cpu(ws, time_s);
    const double *cell_drv_ptr = ws.drives.cell_entries.empty() ? nullptr : ws.cell_drive_stress.data();

    if (ws.scratch_local_ghost.size() != ws.n_ghost) ws.scratch_local_ghost.resize(ws.n_ghost);
    auto &local_ghost = ws.scratch_local_ghost;
    local_ghost = ws.ghost_eps;

    if (mpi_active) {
        /* Ensure u and v halo slabs are synchronized before owned-cell energy & field evaluation */
        if (!ws.mpi_halo->sync_uv_halo(ws)) {
            ws.last_error = "cpu_hpc_eval_h_mel_and_energies: MPI sync_uv_halo failed";
            return false;
        }
        if (solve_ghost_if_needed && ws.n_ghost > 0u && (!ws.has_any_kv || ws.bdf2_valid_steps == 0u)) {
            std::string g_err;
            if (!ws.mpi_halo->solve_ghost_closure_static_mpi(ws, m_mech, time_s, local_ghost, g_err)) {
                ws.last_error = g_err;
                return false;
            }
        }
    } else {
        if (solve_ghost_if_needed && ws.n_ghost > 0u && (!ws.has_any_kv || ws.bdf2_valid_steps == 0u)) {
            if (!solve_boundary_ghost_closure_cpu(
                    ws, ws.u.x.data(), ws.u.y.data(), ws.u.z.data(),
                    nullptr, nullptr, nullptr,
                    m_mech, 0.0, false, false, false, 0.0, false, true,
                    !ws.drives.ghost_entries.empty(), !ws.drives.cell_entries.empty(), local_ghost)) {
                return false;
            }
        }
    }

    double *ep_ptrs[3] = {ws.edge_eps[0].data(), ws.edge_eps[1].data(), ws.edge_eps[2].data()};
    double *om_ptrs[3] = {ws.edge_omega[0].data(), ws.edge_omega[1].data(), ws.edge_omega[2].data()};
    compute_edge_kinematics_cpu(ws, ws.u.x.data(), ws.u.y.data(), ws.u.z.data(),
                                local_ghost.data(), false, ep_ptrs, om_ptrs);

    /* Track B1: Coupled quasi-electrostatic piezoelectric solve + ghost re-closure */
    if (ws.piezo.active) {
        compute_cell_strains_and_rotations_cpu(
            ws, ws.u.x.data(), ws.u.y.data(), ws.u.z.data(),
            ws.edge_eps[0].data(), ws.edge_eps[1].data(), ws.edge_eps[2].data(),
            ws.edge_omega[0].data(), ws.edge_omega[1].data(), ws.edge_omega[2].data(),
            ws.cell_eps_voigt.data(), ws.cell_omega.data());
        std::string pz_err;
        if (!cpu_hpc_piezo_solve_for_strain(ws, ws.cell_eps_voigt.data(), time_s, false, pz_err)) {
            ws.last_error = pz_err;
            return false;
        }
        if (!mpi_active && solve_ghost_if_needed && ws.n_ghost > 0u &&
            (!ws.has_any_kv || ws.bdf2_valid_steps == 0u) && cpu_hpc_piezo_has_nonzero_shear(ws)) {
            std::vector<double> prev_g(ws.n_ghost, 0.0);
            for (int iter = 0; iter < 64; ++iter) {
                prev_g = local_ghost;
                if (!solve_boundary_ghost_closure_cpu(
                        ws, ws.u.x.data(), ws.u.y.data(), ws.u.z.data(),
                        nullptr, nullptr, nullptr,
                        m_mech, 0.0, false, false, false, 0.0, false, true,
                        !ws.drives.ghost_entries.empty(), !ws.drives.cell_entries.empty(),
                        local_ghost, nullptr, ws.piezo.cell_sigma_piezo.data())) {
                    return false;
                }
                double max_dg = 0.0, max_g = 0.0;
                for (uint32_t g = 0; g < ws.n_ghost; ++g) {
                    max_dg = std::max(max_dg, std::fabs(local_ghost[g] - prev_g[g]));
                    max_g = std::max(max_g, std::fabs(local_ghost[g]));
                }
                compute_edge_kinematics_cpu(ws, ws.u.x.data(), ws.u.y.data(), ws.u.z.data(),
                                            local_ghost.data(), false, ep_ptrs, om_ptrs);
                compute_cell_strains_and_rotations_cpu(
                    ws, ws.u.x.data(), ws.u.y.data(), ws.u.z.data(),
                    ws.edge_eps[0].data(), ws.edge_eps[1].data(), ws.edge_eps[2].data(),
                    ws.edge_omega[0].data(), ws.edge_omega[1].data(), ws.edge_omega[2].data(),
                    ws.cell_eps_voigt.data(), ws.cell_omega.data());
                if (!cpu_hpc_piezo_solve_for_strain(ws, ws.cell_eps_voigt.data(), time_s, false, pz_err)) {
                    ws.last_error = pz_err;
                    return false;
                }
                if (max_dg <= 1.0e-14 * (max_g + 1.0e-15)) break;
            }
        }
    }
    if (ws.has_any_kv) {
        for (uint32_t g = 0; g < ws.n_ghost; ++g) {
            ws.ghost_g_edot[g] = ws.bdf2_valid_steps && ws.bdf2_last_dt > 0.0
                ? (ws.bdf2_hist[2u*g] - ws.bdf2_hist[2u*g+1u]) / ws.bdf2_last_dt : 0.0;
        }
        double *rates[] = {ws.edge_edot[0].data(), ws.edge_edot[1].data(), ws.edge_edot[2].data()};
        compute_edge_kinematics_cpu(ws, ws.v.x.data(), ws.v.y.data(), ws.v.z.data(),
                                    ws.ghost_g_edot.data(), true, rates, nullptr);
        compute_cell_strains_and_rotations_cpu(ws, ws.v.x.data(), ws.v.y.data(), ws.v.z.data(),
            rates[0], rates[1], rates[2], nullptr, nullptr, nullptr, ws.cell_edot_voigt.data(), nullptr);
    }

    const uint64_t nc = ws.n_cells;
    const bool eval_barnett_edh = ws.has_any_barnett &&
                                  (ws.mode != FULLMAG_FDM_MECH_MODE_QUASISTATIC);
    const bool has_any_rot_stress = ws.include_rotation || ws.has_any_shape_rotation || eval_barnett_edh;
    const bool use_mixed_recon = ws.use_mixed_up_incompressible && !ws.plane_stress_2d &&
                                 ws.cell_pressure_valid && (ws.cell_pressure.size() == nc);
    if (eval_barnett_edh) {
        if (ws.cell_omega_lat.size() != 3u * nc) ws.cell_omega_lat.assign(3u * nc, 0.0);
        if (ws.cell_sigma_edh.size() != 3u * nc) ws.cell_sigma_edh.assign(3u * nc, 0.0);
        compute_cell_omega_lat_from_v_cpu(
            ws, ws.v.x.data(), ws.v.y.data(), ws.v.z.data(), nullptr, ws.cell_omega_lat.data());
    } else if (!ws.cell_sigma_edh.empty()) {
        std::fill(ws.cell_sigma_edh.begin(), ws.cell_sigma_edh.end(), 0.0);
    }
    const double *dm_dt_eff = (eval_barnett_edh && ws.has_dm_dt_aos && !ws.dm_dt_aos.empty())
                                  ? ws.dm_dt_aos.data() : nullptr;

    const uint32_t nx = ws.nx, ny = ws.ny, nz = ws.nz;
    const uint32_t ey_yz = ws.fy_ny, ex_xz = ws.fx_nx, ex_xy = ws.fx_nx, ey_xy = ws.fy_ny;
    const double *static_stress = ws.static_cell_stress_voigt.empty() ? nullptr : ws.static_cell_stress_voigt.data();

    const uint32_t own_x0 = mpi_active ? ws.mpi_halo->x0() : 0u;
    const uint32_t own_x1 = mpi_active ? (ws.mpi_halo->x0() + ws.mpi_halo->nx_loc()) : nx;
    const uint32_t own_y0 = mpi_active ? ws.mpi_halo->y0() : 0u;
    const uint32_t own_y1 = mpi_active ? (ws.mpi_halo->y0() + ws.mpi_halo->ny_loc()) : ny;

    if (ws.scratch_cell_max_u.size() != nc) ws.scratch_cell_max_u.resize(nc);
    if (ws.scratch_cell_max_e.size() != nc) ws.scratch_cell_max_e.resize(nc);
    auto &cell_max_u = ws.scratch_cell_max_u;
    auto &cell_max_e = ws.scratch_cell_max_e;
    if (mpi_active) {
        std::fill(ws.cell_eden_el.begin(), ws.cell_eden_el.end(), 0.0);
        std::fill(ws.cell_eden_mel.begin(), ws.cell_eden_mel.end(), 0.0);
        std::fill(ws.cell_eden_kin.begin(), ws.cell_eden_kin.end(), 0.0);
        std::fill(cell_max_u.begin(), cell_max_u.end(), 0.0);
        std::fill(cell_max_e.begin(), cell_max_e.end(), 0.0);
    }

#if defined(FULLMAG_FDM_HAS_OPENMP) && FULLMAG_FDM_HAS_OPENMP
    #pragma omp parallel for schedule(static)
#endif
    for (uint64_t c = 0; c < nc; ++c) {
        const uint32_t ix = static_cast<uint32_t>(c % nx);
        const uint32_t iy = static_cast<uint32_t>((c / nx) % ny);
        if (mpi_active && (ix < own_x0 || ix >= own_x1 || iy < own_y0 || iy >= own_y1)) {
            continue;
        }
        const uint16_t mid = ws.material_id_mask[c];
        if (mid == 0u) {
            for (int k = 0; k < 6; ++k) {
                ws.cell_eps_voigt[6u * c + k] = 0.0;
                ws.cell_sigma_voigt[6u * c + k] = 0.0;
            }
            const auto q = ws.magnetic_quadrature();
            for (uint64_t k = q.begin(c); k < q.end(c); ++k) {
                for (int j = 0; j < 3; ++j) ws.cell_h_mel_mech[3*k+j] = 0.0;
                if (!ws.magnetic_sample_density.empty()) ws.magnetic_sample_density[k] = 0.0;
            }
            ws.cell_mel_rot[3u * c + 0u] = 0.0;
            ws.cell_mel_rot[3u * c + 1u] = 0.0;
            ws.cell_mel_rot[3u * c + 2u] = 0.0;
            if (ws.cell_sigma_edh.size() == 3u * nc) {
                ws.cell_sigma_edh[3u * c + 0u] = 0.0;
                ws.cell_sigma_edh[3u * c + 1u] = 0.0;
                ws.cell_sigma_edh[3u * c + 2u] = 0.0;
            }
            ws.cell_eden_el[c] = 0.0;
            ws.cell_eden_mel[c] = 0.0;
            ws.cell_eden_kin[c] = 0.0;
            cell_max_u[c] = 0.0;
            cell_max_e[c] = 0.0;
            continue;
        }

        const auto &mat = ws.materials[mid];
        const uint32_t iz = static_cast<uint32_t>(c / (static_cast<uint64_t>(nx) * ny));
        const uint32_t ixp = ws.periodic[0] ? ((ix + 1u) % nx) : (ix + 1u);
        const uint32_t iyp = ws.periodic[1] ? ((iy + 1u) % ny) : (iy + 1u);
        const uint32_t izp = ws.periodic[2] ? ((iz + 1u) % nz) : (iz + 1u);

        const double uxm = ws.u.x[ws.dims.idx_fx_xyz(ix,  iy,  iz)];
        const double uxp = ws.u.x[ws.dims.idx_fx_xyz(ixp, iy,  iz)];
        const double uym = ws.u.y[ws.dims.idx_fy_xyz(ix,  iy,  iz)];
        const double uyp = ws.u.y[ws.dims.idx_fy_xyz(ix,  iyp, iz)];
        const double uzm = ws.u.z[ws.dims.idx_fz_xyz(ix,  iy,  iz)];
        const double uzp = ws.u.z[ws.dims.idx_fz_xyz(ix,  iy,  izp)];

        const double exx = (uxp - uxm) * ws.inv_dx;
        const double eyy = (uyp - uym) * ws.inv_dy;
        const double ezz = ws.plane_stress_2d ? 0.0 : ((uzp - uzm) * ws.inv_dz);

        auto e_yz = [&](uint32_t y_, uint32_t z_) -> uint64_t { return (static_cast<uint64_t>(z_) * ey_yz + y_) * nx + ix; };
        auto e_xz = [&](uint32_t x_, uint32_t z_) -> uint64_t { return (static_cast<uint64_t>(z_) * ny + iy) * ex_xz + x_; };
        auto e_xy = [&](uint32_t x_, uint32_t y_) -> uint64_t { return (static_cast<uint64_t>(iz) * ey_xy + y_) * ex_xy + x_; };

        double eps_yz = 0.0, eps_xz = 0.0, eps_xy = 0.0;
        double om_yz = 0.0, om_xz = 0.0, om_xy = 0.0;
        double e_el_edge_share = 0.0;
        double viscous_edge_shear[3]{};
        if (!ws.plane_stress_2d) {
            const uint64_t yz_ids[4] = {e_yz(iy, iz), e_yz(iyp, iz), e_yz(iy, izp), e_yz(iyp, izp)};
            for (int k = 0; k < 4; ++k) {
                const double ep = ws.edge_eps[kEdgeYz][yz_ids[k]];
                eps_yz += 0.25 * ep;
                om_yz  += 0.25 * ws.edge_omega[kEdgeYz][yz_ids[k]];
                e_el_edge_share += 0.5 * ws.edges[kEdgeYz][yz_ids[k]].c_eff * (2.0 * ep) * (2.0 * ep) * 0.25;
                if (mat.has_kv) viscous_edge_shear[0] += 0.5 * ws.edges[kEdgeYz][yz_ids[k]].eta_eff * ws.edge_edot[kEdgeYz][yz_ids[k]];
            }
            const uint64_t xz_ids[4] = {e_xz(ix, iz), e_xz(ixp, iz), e_xz(ix, izp), e_xz(ixp, izp)};
            for (int k = 0; k < 4; ++k) {
                const double ep = ws.edge_eps[kEdgeXz][xz_ids[k]];
                eps_xz += 0.25 * ep;
                om_xz  += 0.25 * ws.edge_omega[kEdgeXz][xz_ids[k]];
                e_el_edge_share += 0.5 * ws.edges[kEdgeXz][xz_ids[k]].c_eff * (2.0 * ep) * (2.0 * ep) * 0.25;
                if (mat.has_kv) viscous_edge_shear[1] += 0.5 * ws.edges[kEdgeXz][xz_ids[k]].eta_eff * ws.edge_edot[kEdgeXz][xz_ids[k]];
            }
        }
        const uint64_t xy_ids[4] = {e_xy(ix, iy), e_xy(ixp, iy), e_xy(ix, iyp), e_xy(ixp, iyp)};
        for (int k = 0; k < 4; ++k) {
            const double ep = ws.edge_eps[kEdgeXy][xy_ids[k]];
            eps_xy += 0.25 * ep;
            om_xy  += 0.25 * ws.edge_omega[kEdgeXy][xy_ids[k]];
            e_el_edge_share += 0.5 * ws.edges[kEdgeXy][xy_ids[k]].c_eff * (2.0 * ep) * (2.0 * ep) * 0.25;
            if (mat.has_kv) viscous_edge_shear[2] += 0.5 * ws.edges[kEdgeXy][xy_ids[k]].eta_eff * ws.edge_edot[kEdgeXy][xy_ids[k]];
        }

        const double *piezo_sig_ptr = ws.piezo.active ? ws.piezo.cell_sigma_piezo.data() : nullptr;
        double e_v[6] = {exx, eyy, ezz, 2.0 * eps_yz, 2.0 * eps_xz, 2.0 * eps_xy};
        if (ws.plane_stress_2d) {
            double sig_mel_tmp[6]{};
            magnetic_cell_stress(mat, ws.magnetic_quadrature(), c, m_mech, sig_mel_tmp);
            const double e_in[3] = {e_v[0], e_v[1], e_v[5]};
            static constexpr int oo_idx[3] = {2, 3, 4};
            double rhs[3]{};
            for (int i = 0; i < 3; ++i) {
                double s = -sig_mel_tmp[oo_idx[i]];
                if (cell_drv_ptr) s -= cell_drv_ptr[6u * c + oo_idx[i]];
                if (piezo_sig_ptr) s -= piezo_sig_ptr[6u * c + oo_idx[i]];
                if (static_stress) s -= static_stress[6u * c + oo_idx[i]];
                for (int j = 0; j < 3; ++j) s -= mat.ps2d_c_io[j][i] * e_in[j];
                rhs[i] = s;
            }
            for (int i = 0; i < 3; ++i) {
                double val = 0.0;
                for (int j = 0; j < 3; ++j) val += mat.ps2d_c_oo_inv[i][j] * rhs[j];
                e_v[oo_idx[i]] = val;
            }
        }

        for (int k = 0; k < 6; ++k) ws.cell_eps_voigt[6u * c + k] = e_v[k];

        const double omega[3] = {om_yz, om_xz, om_xy};
        const auto magnetic = evaluate_magnetic_cell(mat, ws.magnetic_quadrature(), c,
            m_mech, e_v, omega, ws.cell_h_mel_mech.data(),
            ws.magnetic_sample_density.empty() ? nullptr : ws.magnetic_sample_density.data());
        double e_shape = 0.0;
        double sig_shape_sym[6]{};
        double sig_shape_rot[3]{};
        if (mat.include_shape_rotation && m_mech != nullptr) {
            eval_shape_rotation_cell_cpu(
                mat, ws.magnetic_quadrature(), c, m_mech, e_v, omega,
                /*linear_homogeneous_only=*/false,
                e_shape, sig_shape_sym, sig_shape_rot,
                ws.cell_h_mel_mech.data(),
                ws.magnetic_sample_density.empty() ? nullptr : ws.magnetic_sample_density.data());
        }
        double sig_mel[6];
        for (int j = 0; j < 6; ++j) sig_mel[j] = magnetic.stress[j] + sig_shape_sym[j];
        for (int j = 0; j < 3; ++j) ws.cell_mel_rot[3u * c + j] = magnetic.rotation_stress[j] + sig_shape_rot[j];
        if (eval_barnett_edh && mat.include_barnett && m_mech != nullptr) {
            double sig_edh[3]{};
            eval_barnett_edh_cell_cpu(
                mat, ws.magnetic_quadrature(), c, m_mech, dm_dt_eff,
                &ws.cell_omega_lat[3u * c], sig_edh);
            for (int j = 0; j < 3; ++j) {
                ws.cell_sigma_edh[3u * c + j] = sig_edh[j];
            }
        } else if (ws.cell_sigma_edh.size() == 3u * nc) {
            ws.cell_sigma_edh[3u * c + 0u] = 0.0;
            ws.cell_sigma_edh[3u * c + 1u] = 0.0;
            ws.cell_sigma_edh[3u * c + 2u] = 0.0;
        }

        const double p_cell = use_mixed_recon ? ws.cell_pressure[c] : 0.0;
        const double th = ws.theta_cell[c];
        for (int i = 0; i < 6; ++i) {
            double s = sig_mel[i] +
                       (cell_drv_ptr ? cell_drv_ptr[6u * c + i] : 0.0) +
                       (piezo_sig_ptr ? piezo_sig_ptr[6u * c + i] : 0.0) +
                       (static_stress ? static_stress[6u * c + i] : 0.0);
            if (use_mixed_recon && i < 3) {
                for (int j = 0; j < 3; ++j) s += mat.c_red_voigt[i][j] * e_v[j];
                for (int j = 3; j < 6; ++j) s += th * mat.delta_c_anis[i][j] * e_v[j];
                s -= p_cell;
            } else {
                for (int j = 0; j < 6; ++j) {
                    const bool is_ortho = (i < 3 && j < 3) || (i >= 3 && i == j);
                    s += (is_ortho ? mat.c_voigt[i][j] : (th * mat.delta_c_anis[i][j])) * e_v[j];
                }
            }
            ws.cell_sigma_voigt[6u * c + i] = s + snapshot_viscous_stress(mat, ws.plane_stress_2d, i, th,
                mat.has_kv ? &ws.cell_edot_voigt[6u*c] : nullptr, viscous_edge_shear);
        }

        double e_el_norm = 0.0;
        if (ws.plane_stress_2d) {
            /* Adjoint-exact condensed PlaneStress2D elastic energy (matches staggered_grid.rs:2538-2561):
             * 0.5 * q_ps(theta_c) + 0.5 * pb^T * C_oo^{-1} * pb + e_el_edge_share */
            const double ea[3] = {e_v[0], e_v[1], e_v[5]};
            const double q_ps =
                ea[0] * (mat.ps2d_c_in_eff[0][0] * ea[0] + mat.ps2d_c_in_eff[0][1] * ea[1]) +
                ea[1] * (mat.ps2d_c_in_eff[1][0] * ea[0] + mat.ps2d_c_in_eff[1][1] * ea[1]) +
                2.0 * th * ea[2] * (mat.ps2d_c_in_eff[2][0] * ea[0] + mat.ps2d_c_in_eff[2][1] * ea[1]);
            const double pb[3] = {
                sig_mel[2] + (cell_drv_ptr ? cell_drv_ptr[6u * c + 2u] : 0.0) + (static_stress ? static_stress[6u * c + 2u] : 0.0),
                sig_mel[3] + (cell_drv_ptr ? cell_drv_ptr[6u * c + 3u] : 0.0) + (static_stress ? static_stress[6u * c + 3u] : 0.0),
                sig_mel[4] + (cell_drv_ptr ? cell_drv_ptr[6u * c + 4u] : 0.0) + (static_stress ? static_stress[6u * c + 4u] : 0.0),
            };
            double q_pb = 0.0;
            for (int i = 0; i < 3; ++i) {
                double s = 0.0;
                for (int j = 0; j < 3; ++j) s += mat.ps2d_c_oo_inv[i][j] * pb[j];
                q_pb += pb[i] * s;
            }
            e_el_norm = 0.5 * q_ps + 0.5 * q_pb + e_el_edge_share;
        } else {
            if (use_mixed_recon && mat.lambda_split > 0.0) {
                for (int i = 0; i < 3; ++i)
                    for (int j = 0; j < 3; ++j) e_el_norm += 0.5 * e_v[i] * mat.c_red_voigt[i][j] * e_v[j];
                e_el_norm += 0.5 * (p_cell * p_cell) / mat.lambda_split;
            } else {
                for (int i = 0; i < 3; ++i)
                    for (int j = 0; j < 3; ++j) e_el_norm += 0.5 * e_v[i] * mat.c_voigt[i][j] * e_v[j];
            }
            double e_anis = 0.0;
            if (mat.has_aniso_coupling) {
                for (int i = 0; i < 6; ++i)
                    for (int j = 0; j < 6; ++j) e_anis += 0.5 * th * e_v[i] * mat.delta_c_anis[i][j] * e_v[j];
            }
            e_el_norm += e_el_edge_share + e_anis;
        }

        const double vxm = ws.v.x[ws.dims.idx_fx_xyz(ix,  iy,  iz)];
        const double vxp = ws.v.x[ws.dims.idx_fx_xyz(ixp, iy,  iz)];
        const double vym = ws.v.y[ws.dims.idx_fy_xyz(ix,  iy,  iz)];
        const double vyp = ws.v.y[ws.dims.idx_fy_xyz(ix,  iyp, iz)];
        const double vzm = ws.plane_stress_2d ? 0.0 : ws.v.z[ws.dims.idx_fz_xyz(ix, iy, iz)];
        const double vzp = ws.plane_stress_2d ? 0.0 : ws.v.z[ws.dims.idx_fz_xyz(ix, iy, izp)];
        const double eden_kin = 0.25 * mat.rho * (vxm*vxm + vxp*vxp + vym*vym + vyp*vyp + vzm*vzm + vzp*vzp);

        ws.cell_eden_el[c] = e_el_norm;
        ws.cell_eden_mel[c] = magnetic.energy + e_shape;
        ws.cell_eden_kin[c] = eden_kin;

        const double ux_c = 0.5 * (uxm + uxp), uy_c = 0.5 * (uym + uyp), uz_c = ws.plane_stress_2d ? 0.0 : 0.5 * (uzm + uzp);
        cell_max_u[c] = std::sqrt(ux_c * ux_c + uy_c * uy_c + uz_c * uz_c);
        double me = 0.0;
        for (int k = 0; k < 3; ++k) me = std::max(me, std::fabs(e_v[k]));
        for (int k = 3; k < 6; ++k) me = std::max(me, 0.5 * std::fabs(e_v[k]));
        cell_max_e[c] = me;
    }

    /* Strictly deterministic Kahan-Babuska block-tree reductions (OMP_NUM_THREADS=1 == 4!) */
    double loc_e_el = ws.vc * deterministic_tree_sum_f64(ws.cell_eden_el.data(), nc);
    double loc_e_kin = ws.vc * deterministic_tree_sum_f64(ws.cell_eden_kin.data(), nc);
    double loc_e_mel = ws.vc * deterministic_tree_sum_f64(ws.cell_eden_mel.data(), nc);
    double loc_max_u = deterministic_tree_max_abs_f64(cell_max_u.data(), nc);
    double loc_max_e = deterministic_tree_max_abs_f64(cell_max_e.data(), nc);

    if (mpi_active) {
        if (!ws.mpi_halo->deterministic_allreduce_sum(loc_e_el, ws.last_e_el) ||
            !ws.mpi_halo->deterministic_allreduce_sum(loc_e_kin, ws.last_e_kin_el) ||
            !ws.mpi_halo->deterministic_allreduce_sum(loc_e_mel, ws.last_e_mel) ||
            !ws.mpi_halo->allreduce_max(loc_max_u, ws.last_max_disp_m) ||
            !ws.mpi_halo->allreduce_max(loc_max_e, ws.last_max_strain)) {
            ws.last_error = "cpu_hpc_eval_h_mel_and_energies: MPI global reduction failed";
            return false;
        }
        auto &scratch_h = ws.scratch_mpi_magnetic_field;
        if (!ws.mpi_halo->allgather_owned_cells_f64(ws, 3u, ws.cell_h_mel_mech.data(),
                scratch_h.data(), ws.magnetic_quadrature().offsets)) {
            ws.last_error = "cpu_hpc_eval_h_mel_and_energies: MPI allgather H_mel failed";
            return false;
        }
        ws.cell_h_mel_mech.swap(scratch_h);
        /* Gather global cell_mel_rot when any antisymmetric stress is active so edge_sigma_rot matches 1-rank identically! */
        if (has_any_rot_stress) {
            if (ws.scratch_mpi_cell_3.size() != 3u * nc) ws.scratch_mpi_cell_3.assign(3u * nc, 0.0);
            if (!ws.mpi_halo->allgather_owned_cells_f64(ws, 3u, ws.cell_mel_rot.data(), ws.scratch_mpi_cell_3.data())) {
                ws.last_error = "cpu_hpc_eval_h_mel_and_energies: MPI allgather cell_mel_rot failed";
                return false;
            }
            ws.cell_mel_rot.swap(ws.scratch_mpi_cell_3);
        }
        if (eval_barnett_edh) {
            if (ws.scratch_mpi_cell_3.size() != 3u * nc) ws.scratch_mpi_cell_3.assign(3u * nc, 0.0);
            if (!ws.mpi_halo->allgather_owned_cells_f64(ws, 3u, ws.cell_sigma_edh.data(), ws.scratch_mpi_cell_3.data())) {
                ws.last_error = "cpu_hpc_eval_h_mel_and_energies: MPI allgather cell_sigma_edh failed";
                return false;
            }
            ws.cell_sigma_edh.swap(ws.scratch_mpi_cell_3);
        }
    } else {
        ws.last_e_el = loc_e_el;
        ws.last_e_kin_el = loc_e_kin;
        ws.last_e_mel = loc_e_mel;
        ws.last_max_disp_m = loc_max_u;
        ws.last_max_strain = loc_max_e;
    }

    if (ws.piezo.active) {
        ws.piezo.last_h_piezo_j = ws.last_e_el + ws.piezo.last_e_coup_j - ws.piezo.last_e_elec_j;
    }

    /* Keep ws.edge_sigma_rot synchronized with ws.cell_mel_rot for both 1-rank and MPI SIGMA_ROT readback! */
    if (has_any_rot_stress) {
        for (uint8_t fam = 0; fam < 3u; ++fam) {
            const uint64_t ne = ws.n_edges[fam];
            const auto *edges = ws.edges[fam].data();
            double *orot = ws.edge_sigma_rot[fam].data();
#if defined(FULLMAG_FDM_HAS_OPENMP) && FULLMAG_FDM_HAS_OPENMP
            #pragma omp parallel for schedule(static)
#endif
            for (uint64_t ei = 0; ei < ne; ++ei) {
                const auto &e = edges[ei];
                if (e.kind == kEdgeAir || e.kind == kEdgeCornerBothFree || e.n_mech == 0u) {
                    orot[ei] = 0.0;
                    continue;
                }
                double sum_rot = 0.0;
                for (uint8_t k = 0; k < e.n_mech; ++k) {
                    const int32_t cc = e.cells[k];
                    if (cc >= 0) sum_rot += ws.cell_mel_rot[3u * cc + fam];
                }
                for (uint8_t k = 0; k < e.opp_corner_count; ++k) {
                    const int32_t cc = e.opp_corner_cells[k];
                    if (cc >= 0) sum_rot += ws.cell_mel_rot[3u * cc + fam];
                }
                orot[ei] = sum_rot / static_cast<double>(e.n_mech);
            }
        }
    } else {
        for (uint8_t fam = 0; fam < 3u; ++fam) {
            std::fill(ws.edge_sigma_rot[fam].begin(), ws.edge_sigma_rot[fam].end(), 0.0);
        }
    }

    if (out_h_mel_soa != nullptr) {
        for (uint64_t c = 0; c < ws.magnetic_sample_count; ++c) {
            out_h_mel_soa[0u * ws.magnetic_sample_count + c] = ws.cell_h_mel_mech[3u * c + 0u];
            out_h_mel_soa[1u * ws.magnetic_sample_count + c] = ws.cell_h_mel_mech[3u * c + 1u];
            out_h_mel_soa[2u * ws.magnetic_sample_count + c] = ws.cell_h_mel_mech[3u * c + 2u];
        }
    }
    return true;
}

bool cpu_hpc_quasistatic_load_potential_j(
    const CpuHpcWorkspace &ws,
    double &out_load_potential_j)
{
    if (ws.mode != FULLMAG_FDM_MECH_MODE_QUASISTATIC) {
        out_load_potential_j = 0.0;
        return true;
    }
    const bool has_drive_cell = !ws.drives.cell_entries.empty();
    const bool has_drive_face = !ws.drives.face_entries.empty();
    const bool has_drive_ghost = !ws.drives.ghost_entries.empty();
    double value = 0.0;
    const auto &pz = ws.piezo;
    if (pz.active) {
        for (size_t i = 0; i < pz.n_float; ++i) {
            value += pz.floating_charges[i] * pz.phi_dofs[pz.n_pcell + i];
        }
        if (std::any_of(pz.materials.begin(), pz.materials.end(),
                        [](const auto &mat) { return mat.free_charge_density != 0.0; })) {
            for (const auto &cell : pz.cells) {
                value += ws.vc * pz.materials[cell.mat_id].free_charge_density * pz.phi_dofs[cell.phi_dof];
            }
        }
    }
    if (!ws.has_static_load_potential && !has_drive_cell && !has_drive_face && !has_drive_ghost) {
        out_load_potential_j = value;
        return std::isfinite(value);
    }

    if (!ws.static_cell_stress_voigt.empty() || has_drive_cell) {
        const auto &strain = ws.v22.has_green_lagrange
            ? ws.v22.cell_gl_strain_voigt : ws.cell_eps_voigt;
        for (uint64_t c = 0; c < ws.n_cells; ++c) {
            if (ws.material_id_mask[c] == 0u) continue;
            for (int k = 0; k < 6; ++k) {
                const double drive = has_drive_cell ? ws.cell_drive_stress[6u * c + k] : 0.0;
                const double static_signed = ws.static_cell_stress_voigt.empty()
                    ? 0.0 : ws.static_cell_stress_voigt[6u * c + k];
                value += ws.vc * (drive + static_signed) * strain[6u * c + k];
            }
        }
    }
    auto face_u = [&](uint8_t axis, int32_t f) {
        return ws.dims.read_u(axis, f, ws.u.x.ptr, ws.u.y.ptr, ws.u.z.ptr);
    };
    auto face_work = [&](uint8_t axis, int32_t f, double force, bool average_split) {
        if (f < 0 || force == 0.0 || (ws.plane_stress_2d && axis == 2u)) return;
        const auto &face = axis == 0u ? ws.faces_x[f] : (axis == 1u ? ws.faces_y[f] : ws.faces_z[f]);
        if (!face.active || face.is_dirichlet) return;
        const double u = face_u(axis, f);
        const uint32_t sp = (ws.v22.has_schoenberg && static_cast<size_t>(f) < ws.v22.face_to_split[axis].size())
            ? ws.v22.face_to_split[axis][static_cast<size_t>(f)] : UINT32_MAX;
        if (average_split && sp != UINT32_MAX && sp < ws.v22.u_split_plus.size())
            value -= 0.5 * force * (u + ws.v22.u_split_plus[sp]);
        else
            value -= force * u;
    };
    const auto add_normal = [&](uint8_t axis, const auto &faces, uint64_t n) {
        for (uint64_t i = 0; i < n; ++i) {
            const auto &f = faces[i];
            if (f.active && !f.is_dirichlet) face_work(axis, static_cast<int32_t>(i), f.static_force_n, false);
        }
    };
    if (ws.has_static_face_loads) {
        add_normal(0u, ws.faces_x, ws.n_fx);
        add_normal(1u, ws.faces_y, ws.n_fy);
        if (!ws.plane_stress_2d) add_normal(2u, ws.faces_z, ws.n_fz);
        for (size_t sp = 0; sp < ws.v22.split_faces.size(); ++sp) {
            if (sp < ws.v22.u_split_plus.size())
                value -= ws.v22.split_faces[sp].static_force_half * ws.v22.u_split_plus[sp];
        }
    }
    for (const auto &entry : ws.drives.face_entries) {
        const uint32_t f = entry.face_idx;
        const double force = ws.drives.drive_factors[2u * entry.drive_idx] * entry.re_force_n
            + ws.drives.drive_factors[2u * entry.drive_idx + 1u] * entry.im_force_n;
        bool active_free = false;
        if (entry.axis == 0u && f < ws.n_fx) active_free = ws.faces_x[f].active && !ws.faces_x[f].is_dirichlet;
        else if (entry.axis == 1u && f < ws.n_fy) active_free = ws.faces_y[f].active && !ws.faces_y[f].is_dirichlet;
        else if (entry.axis == 2u && f < ws.n_fz) active_free = ws.faces_z[f].active && !ws.faces_z[f].is_dirichlet;
        if (active_free) face_work(entry.axis, static_cast<int32_t>(f), force, false);
    }
    const double h[3] = {ws.dx, ws.dy, ws.dz};
    if (ws.has_static_tangential_loads || has_drive_ghost) {
        for (const auto &g : ws.ghost_edges) {
            const auto &e = ws.edges[g.family][static_cast<size_t>(g.edge_idx)];
            const uint8_t p = (g.family == kEdgeYz) ? 1u : 0u;
            const uint8_t q = (g.family == kEdgeXy) ? 1u : 2u;
            const size_t gi = static_cast<size_t>(e.ghost_idx);
            const double dynamic_tp = has_drive_ghost && 2u * gi < ws.dyn_ghost_traction.size()
                ? ws.dyn_ghost_traction[2u * gi] : 0.0;
            const double dynamic_tq = has_drive_ghost && 2u * gi + 1u < ws.dyn_ghost_traction.size()
                ? ws.dyn_ghost_traction[2u * gi + 1u] : 0.0;
            const double tp = e.static_t_p_on_q + dynamic_tp;
            const double tq = e.static_t_q_on_p + dynamic_tq;
            uint32_t slip_idx = UINT32_MAX;
            if (ws.v22.has_schoenberg && g.family < 3u && static_cast<size_t>(g.edge_idx) < ws.v22.edge_to_slip[g.family].size())
                slip_idx = ws.v22.edge_to_slip[g.family][static_cast<size_t>(g.edge_idx)];
            const bool has_slip = ws.v22.has_schoenberg && slip_idx != UINT32_MAX && slip_idx < ws.v22.slip_edges.size();
            const bool split_p = has_slip && !ws.v22.slip_edges[slip_idx].normal_is_q;
            const bool split_q = has_slip && ws.v22.slip_edges[slip_idx].normal_is_q;
            if ((e.kind == kEdgeGhostQ || e.kind == kEdgeCornerBothFree) && tp != 0.0) {
                const int32_t f = (e.f_p_m >= 0) ? e.f_p_m : e.f_p_p;
                face_work(p, f, 2.0 * e.volume / h[q] * tp, split_p);
            }
            if ((e.kind == kEdgeGhostP || e.kind == kEdgeCornerBothFree) && tq != 0.0) {
                const int32_t f = (e.f_q_m >= 0) ? e.f_q_m : e.f_q_p;
                face_work(q, f, 2.0 * e.volume / h[p] * tq, split_q);
            }
            if (ws.v22.has_v22 && gi < ws.v22.gl_ghost_g.size()) {
                const double load = (e.kind == kEdgeGhostQ ? e.sign_q * tp : 0.0)
                    + (e.kind == kEdgeGhostP ? e.sign_p * tq : 0.0)
                    + (e.kind == kEdgeCornerBothFree ? e.sign_q * tp + e.sign_p * tq : 0.0);
                value -= e.volume * load * ws.v22.gl_ghost_g[gi];
            } else if (gi < ws.ghost_eps.size()) {
                double gamma1_known = 0.0, gamma2_known = 0.0;
                edge_known_gammas_cpu(
                    e, ws.dims, ws.u.x.ptr, ws.u.y.ptr, ws.u.z.ptr,
                    false, gamma1_known, gamma2_known);
                const double target = (e.kind == kEdgeGhostQ ? e.sign_q * tp : 0.0)
                    + (e.kind == kEdgeGhostP ? e.sign_p * tq : 0.0)
                    + (e.kind == kEdgeCornerBothFree ? 0.5 * (e.sign_q * tp + e.sign_p * tq) : 0.0);
                value -= 2.0 * e.volume * target * ws.ghost_eps[gi];
                if (e.kind == kEdgeGhostQ) value += e.volume * target * gamma2_known;
                else if (e.kind == kEdgeGhostP) value += e.volume * target * gamma1_known;
            }
        }
    }
    out_load_potential_j = value;
    return std::isfinite(value);
}

bool cpu_hpc_reconstruct_and_copy_field_f64(
    const CpuHpcWorkspace &ws,
    uint32_t field_id,
    double *out_host,
    uint64_t out_len)
{
    if (out_host == nullptr) return false;
    if (field_id == FULLMAG_FDM_MECH_FIELD_GL_STRAIN ||
        field_id == FULLMAG_FDM_MECH_FIELD_PK2_STRESS ||
        field_id == FULLMAG_FDM_MECH_FIELD_PK1_STRESS ||
        (ws.v22.has_v22 && (field_id == FULLMAG_FDM_MECH_FIELD_U ||
                            field_id == FULLMAG_FDM_MECH_FIELD_U_DOT ||
                            field_id == FULLMAG_FDM_MECH_FIELD_OMEGA_ROT))) {
        return cpu_hpc_v22_reconstruct_and_copy_field_f64(ws, field_id, out_host, out_len);
    }
    if (!ws.magnetic_offsets.empty() && field_id == FULLMAG_FDM_MECH_FIELD_H_MEL) {
        if (out_len != 3u * ws.magnetic_sample_count) return false;
        std::copy(ws.cell_h_mel_mech.begin(), ws.cell_h_mel_mech.end(), out_host);
        return true;
    }
    if (field_id == FULLMAG_FDM_MECH_FIELD_EDEN_MEL_SAMPLE) {
        if (ws.magnetic_offsets.empty() || out_len != ws.magnetic_sample_density.size()) return false;
        if (ws.mpi_halo && ws.mpi_halo->active() && ws.mpi_halo->world_size() > 1) {
            return ws.mpi_halo->allgather_owned_cells_f64(ws, 1u, ws.magnetic_sample_density.data(),
                out_host, ws.magnetic_offsets.data());
        }
        std::copy(ws.magnetic_sample_density.begin(), ws.magnetic_sample_density.end(), out_host);
        return true;
    }
    const uint64_t nc = ws.n_cells;
    uint32_t comps = 1u;
    if (field_id == FULLMAG_FDM_MECH_FIELD_U || field_id == FULLMAG_FDM_MECH_FIELD_U_DOT ||
        field_id == FULLMAG_FDM_MECH_FIELD_OMEGA_ROT || field_id == FULLMAG_FDM_MECH_FIELD_SIGMA_ROT ||
        field_id == FULLMAG_FDM_MECH_FIELD_H_MEL ||
        field_id == FULLMAG_FDM_MECH_FIELD_OMEGA_LAT_DOT ||
        field_id == FULLMAG_FDM_MECH_FIELD_SIGMA_EDH ||
        field_id == FULLMAG_FDM_MECH_FIELD_E_FIELD ||
        field_id == FULLMAG_FDM_MECH_FIELD_D_FIELD) comps = 3u;
    else if (field_id == FULLMAG_FDM_MECH_FIELD_EPS || field_id == FULLMAG_FDM_MECH_FIELD_SIGMA) comps = 6u;
    if (out_len != static_cast<uint64_t>(comps) * nc) return false;

    const bool mpi_active = (ws.mpi_halo && ws.mpi_halo->active() && ws.mpi_halo->world_size() > 1);
    const uint32_t nx = ws.nx, ny = ws.ny, nz = ws.nz;
    const uint32_t ey_yz = ws.fy_ny, ex_xz = ws.fx_nx, ex_xy = ws.fx_nx, ey_xy = ws.fy_ny;
    const uint32_t own_x0 = mpi_active ? ws.mpi_halo->x0() : 0u;
    const uint32_t own_x1 = mpi_active ? (ws.mpi_halo->x0() + ws.mpi_halo->nx_loc()) : nx;
    const uint32_t own_y0 = mpi_active ? ws.mpi_halo->y0() : 0u;
    const uint32_t own_y1 = mpi_active ? (ws.mpi_halo->y0() + ws.mpi_halo->ny_loc()) : ny;

    double *dst = out_host;
    if (mpi_active && field_id != FULLMAG_FDM_MECH_FIELD_H_MEL) {
        const size_t need = static_cast<size_t>(comps) * nc;
        if (ws.scratch_mpi_copy_buf.size() < need) ws.scratch_mpi_copy_buf.resize(need, 0.0);
        std::fill(ws.scratch_mpi_copy_buf.begin(), ws.scratch_mpi_copy_buf.begin() + need, 0.0);
        dst = ws.scratch_mpi_copy_buf.data();
    }

    if (field_id == FULLMAG_FDM_MECH_FIELD_OMEGA_LAT_DOT) {
        /* Always reconstruct fresh 0.5 * curl(v) directly from current ws.v (zero heap allocs!). */
        compute_cell_omega_lat_from_v_cpu(
            ws, ws.v.x.data(), ws.v.y.data(), ws.v.z.data(), nullptr, dst);
        if (mpi_active) {
            if (!ws.mpi_halo->allgather_owned_cells_f64(ws, comps, ws.scratch_mpi_copy_buf.data(), out_host)) {
                return false;
            }
        }
        return true;
    }

#if defined(FULLMAG_FDM_HAS_OPENMP) && FULLMAG_FDM_HAS_OPENMP
    #pragma omp parallel for schedule(static)
#endif
    for (uint64_t c = 0; c < nc; ++c) {
        const uint32_t ix = static_cast<uint32_t>(c % nx);
        const uint32_t iy = static_cast<uint32_t>((c / nx) % ny);
        if (mpi_active && field_id != FULLMAG_FDM_MECH_FIELD_H_MEL &&
            (ix < own_x0 || ix >= own_x1 || iy < own_y0 || iy >= own_y1)) {
            continue;
        }
        const uint16_t mid = ws.material_id_mask[c];
        const uint32_t iz = static_cast<uint32_t>(c / (static_cast<uint64_t>(nx) * ny));
        const uint32_t ixp = ws.periodic[0] ? ((ix + 1u) % nx) : (ix + 1u);
        const uint32_t iyp = ws.periodic[1] ? ((iy + 1u) % ny) : (iy + 1u);
        const uint32_t izp = ws.periodic[2] ? ((iz + 1u) % nz) : (iz + 1u);

        if (field_id == FULLMAG_FDM_MECH_FIELD_U) {
            if (mid == 0u) { dst[3u*c] = dst[3u*c+1u] = dst[3u*c+2u] = 0.0; continue; }
            dst[3u*c+0u] = 0.5 * (ws.u.x[ws.dims.idx_fx_xyz(ix, iy, iz)] + ws.u.x[ws.dims.idx_fx_xyz(ixp, iy, iz)]);
            dst[3u*c+1u] = 0.5 * (ws.u.y[ws.dims.idx_fy_xyz(ix, iy, iz)] + ws.u.y[ws.dims.idx_fy_xyz(ix, iyp, iz)]);
            dst[3u*c+2u] = ws.plane_stress_2d ? 0.0 : 0.5 * (ws.u.z[ws.dims.idx_fz_xyz(ix, iy, iz)] + ws.u.z[ws.dims.idx_fz_xyz(ix, iy, izp)]);
        } else if (field_id == FULLMAG_FDM_MECH_FIELD_U_DOT) {
            if (mid == 0u) { dst[3u*c] = dst[3u*c+1u] = dst[3u*c+2u] = 0.0; continue; }
            dst[3u*c+0u] = 0.5 * (ws.v.x[ws.dims.idx_fx_xyz(ix, iy, iz)] + ws.v.x[ws.dims.idx_fx_xyz(ixp, iy, iz)]);
            dst[3u*c+1u] = 0.5 * (ws.v.y[ws.dims.idx_fy_xyz(ix, iy, iz)] + ws.v.y[ws.dims.idx_fy_xyz(ix, iyp, iz)]);
            dst[3u*c+2u] = ws.plane_stress_2d ? 0.0 : 0.5 * (ws.v.z[ws.dims.idx_fz_xyz(ix, iy, iz)] + ws.v.z[ws.dims.idx_fz_xyz(ix, iy, izp)]);
        } else if (field_id == FULLMAG_FDM_MECH_FIELD_EPS) {
            dst[6u*c+0u] = ws.cell_eps_voigt[6u*c+0u];
            dst[6u*c+1u] = ws.cell_eps_voigt[6u*c+1u];
            dst[6u*c+2u] = ws.cell_eps_voigt[6u*c+2u];
            dst[6u*c+3u] = 0.5 * ws.cell_eps_voigt[6u*c+3u];
            dst[6u*c+4u] = 0.5 * ws.cell_eps_voigt[6u*c+4u];
            dst[6u*c+5u] = 0.5 * ws.cell_eps_voigt[6u*c+5u];
        } else if (field_id == FULLMAG_FDM_MECH_FIELD_SIGMA) {
            for (int k = 0; k < 6; ++k) dst[6u*c+k] = ws.cell_sigma_voigt[6u*c+k];
        } else if (field_id == FULLMAG_FDM_MECH_FIELD_EDEN_EL) {
            dst[c] = ws.cell_eden_el[c];
        } else if (field_id == FULLMAG_FDM_MECH_FIELD_EDEN_MEL) {
            dst[c] = ws.cell_eden_mel[c];
        } else if (field_id == FULLMAG_FDM_MECH_FIELD_EDEN_KIN_EL) {
            dst[c] = ws.cell_eden_kin[c];
        } else if (field_id == FULLMAG_FDM_MECH_FIELD_H_MEL) {
            const auto q = ws.magnetic_quadrature();
            for (int j = 0; j < 3; ++j) dst[3*c+j] = 0.0;
            for (uint64_t k = q.begin(c); k < q.end(c); ++k) {
                const double w = q.samples ? q.samples[k].cell_weight : 1.0;
                for (int j = 0; j < 3; ++j) dst[3*c+j] += w * ws.cell_h_mel_mech[3*k+j];
            }
        } else if (field_id == FULLMAG_FDM_MECH_FIELD_OMEGA_ROT) {
            if (mid == 0u) { dst[3u*c] = dst[3u*c+1u] = dst[3u*c+2u] = 0.0; continue; }
            auto e_yz = [&](uint32_t y_, uint32_t z_) -> uint64_t { return (static_cast<uint64_t>(z_) * ey_yz + y_) * nx + ix; };
            auto e_xz = [&](uint32_t x_, uint32_t z_) -> uint64_t { return (static_cast<uint64_t>(z_) * ny + iy) * ex_xz + x_; };
            auto e_xy = [&](uint32_t x_, uint32_t y_) -> uint64_t { return (static_cast<uint64_t>(iz) * ey_xy + y_) * ex_xy + x_; };
            dst[3u*c+0u] = ws.plane_stress_2d ? 0.0 : 0.25 * (ws.edge_omega[0][e_yz(iy,iz)] + ws.edge_omega[0][e_yz(iyp,iz)] + ws.edge_omega[0][e_yz(iy,izp)] + ws.edge_omega[0][e_yz(iyp,izp)]);
            dst[3u*c+1u] = ws.plane_stress_2d ? 0.0 : 0.25 * (ws.edge_omega[1][e_xz(ix,iz)] + ws.edge_omega[1][e_xz(ixp,iz)] + ws.edge_omega[1][e_xz(ix,izp)] + ws.edge_omega[1][e_xz(ixp,izp)]);
            dst[3u*c+2u] = 0.25 * (ws.edge_omega[2][e_xy(ix,iy)] + ws.edge_omega[2][e_xy(ixp,iy)] + ws.edge_omega[2][e_xy(ix,iyp)] + ws.edge_omega[2][e_xy(ixp,iyp)]);
        } else if (field_id == FULLMAG_FDM_MECH_FIELD_SIGMA_ROT) {
            if (mid == 0u) { dst[3u*c] = dst[3u*c+1u] = dst[3u*c+2u] = 0.0; continue; }
            auto e_yz = [&](uint32_t y_, uint32_t z_) -> uint64_t { return (static_cast<uint64_t>(z_) * ey_yz + y_) * nx + ix; };
            auto e_xz = [&](uint32_t x_, uint32_t z_) -> uint64_t { return (static_cast<uint64_t>(z_) * ny + iy) * ex_xz + x_; };
            auto e_xy = [&](uint32_t x_, uint32_t y_) -> uint64_t { return (static_cast<uint64_t>(iz) * ey_xy + y_) * ex_xy + x_; };
            dst[3u*c+0u] = ws.plane_stress_2d ? 0.0 : 0.25 * (ws.edge_sigma_rot[0][e_yz(iy,iz)] + ws.edge_sigma_rot[0][e_yz(iyp,iz)] + ws.edge_sigma_rot[0][e_yz(iy,izp)] + ws.edge_sigma_rot[0][e_yz(iyp,izp)]);
            dst[3u*c+1u] = ws.plane_stress_2d ? 0.0 : 0.25 * (ws.edge_sigma_rot[1][e_xz(ix,iz)] + ws.edge_sigma_rot[1][e_xz(ixp,iz)] + ws.edge_sigma_rot[1][e_xz(ix,izp)] + ws.edge_sigma_rot[1][e_xz(ixp,izp)]);
            dst[3u*c+2u] = 0.25 * (ws.edge_sigma_rot[2][e_xy(ix,iy)] + ws.edge_sigma_rot[2][e_xy(ixp,iy)] + ws.edge_sigma_rot[2][e_xy(ix,iyp)] + ws.edge_sigma_rot[2][e_xy(ixp,iyp)]);
        } else if (field_id == FULLMAG_FDM_MECH_FIELD_SIGMA_EDH) {
            if (mid == 0u || ws.cell_sigma_edh.size() != 3u * nc) {
                dst[3u*c] = dst[3u*c+1u] = dst[3u*c+2u] = 0.0;
                continue;
            }
            dst[3u*c+0u] = ws.cell_sigma_edh[3u*c+0u];
            dst[3u*c+1u] = ws.cell_sigma_edh[3u*c+1u];
            dst[3u*c+2u] = ws.cell_sigma_edh[3u*c+2u];
        } else if (field_id == FULLMAG_FDM_MECH_FIELD_PRESSURE) {
            if (mid == 0u) {
                dst[c] = 0.0;
                continue;
            }
            if (ws.use_mixed_up_incompressible && ws.cell_pressure_valid && ws.cell_pressure.size() == nc) {
                dst[c] = ws.cell_pressure[c];
            } else {
                dst[c] = -(ws.cell_sigma_voigt[6u * c + 0u] +
                           ws.cell_sigma_voigt[6u * c + 1u] +
                           ws.cell_sigma_voigt[6u * c + 2u]) / 3.0;
            }
        } else if (field_id == FULLMAG_FDM_MECH_FIELD_PHI_E) {
            dst[c] = (ws.piezo.active && ws.piezo.cell_phi_e.size() == nc) ? ws.piezo.cell_phi_e[c] : 0.0;
        } else if (field_id == FULLMAG_FDM_MECH_FIELD_E_FIELD) {
            if (ws.piezo.active && ws.piezo.cell_e_field.size() == 3u * nc) {
                dst[3u * c + 0u] = ws.piezo.cell_e_field[3u * c + 0u];
                dst[3u * c + 1u] = ws.piezo.cell_e_field[3u * c + 1u];
                dst[3u * c + 2u] = ws.piezo.cell_e_field[3u * c + 2u];
            } else {
                dst[3u * c + 0u] = dst[3u * c + 1u] = dst[3u * c + 2u] = 0.0;
            }
        } else if (field_id == FULLMAG_FDM_MECH_FIELD_D_FIELD) {
            if (ws.piezo.active && ws.piezo.cell_d_field.size() == 3u * nc) {
                dst[3u * c + 0u] = ws.piezo.cell_d_field[3u * c + 0u];
                dst[3u * c + 1u] = ws.piezo.cell_d_field[3u * c + 1u];
                dst[3u * c + 2u] = ws.piezo.cell_d_field[3u * c + 2u];
            } else {
                dst[3u * c + 0u] = dst[3u * c + 1u] = dst[3u * c + 2u] = 0.0;
            }
        }
    }

    if (mpi_active && field_id != FULLMAG_FDM_MECH_FIELD_H_MEL) {
        if (!ws.mpi_halo->allgather_owned_cells_f64(ws, comps, ws.scratch_mpi_copy_buf.data(), out_host)) {
            return false;
        }
    }
    return true;
}

void cpu_hpc_snapshot_save(const CpuHpcWorkspace &ws, CpuMechanicalSnapshot &snap) {
    snap.u = ws.u;
    snap.v = ws.v;
    snap.fx = ws.fx;
    snap.fy = ws.fy;
    snap.fz = ws.fz;
    snap.forces_valid = ws.forces_valid;
    snap.ghost_eps = ws.ghost_eps;
    snap.bdf2_hist = ws.bdf2_hist;
    snap.bdf2_valid_steps = ws.bdf2_valid_steps;
    snap.bdf2_last_dt = ws.bdf2_last_dt;
    snap.subcycle_step_id = ws.subcycle_step_id;
    snap.imex_has_u_prev = ws.imex_z.has_u_prev;
    snap.imex_cached_dt = ws.imex_z.cached_dt;
    snap.imex_u_prev_x = ws.imex_z.u_prev_x;
    snap.imex_u_prev_y = ws.imex_z.u_prev_y;
    snap.imex_u_prev_z = ws.imex_z.u_prev_z;
    snap.pml = ws.pml;
    snap.cell_omega_lat = ws.cell_omega_lat;
    snap.cell_sigma_edh = ws.cell_sigma_edh;
    snap.cell_pressure = ws.cell_pressure;
    snap.cell_pressure_valid = ws.cell_pressure_valid;
    if (ws.v22.has_v22) {
        snap.v22_u_split_plus = ws.v22.u_split_plus;
        snap.v22_v_split_plus = ws.v22.v_split_plus;
        snap.v22_f_split_plus = ws.v22.f_split_plus;
        snap.v22_hht_a_split_plus = ws.v22.hht_a_split_plus;
        snap.v22_hht_ax = ws.v22.hht_ax;
        snap.v22_hht_ay = ws.v22.hht_ay;
        snap.v22_hht_az = ws.v22.hht_az;
        snap.v22_hht_initialized = ws.v22.hht_initialized;
        snap.v22_edge_slip_w = ws.v22.edge_slip_w;
        snap.v22_edge_slip_w_dot = ws.v22.edge_slip_w_dot;
        snap.v22_gl_ghost_g = ws.v22.gl_ghost_g;
        snap.v22_gl_ghost_g_dot = ws.v22.gl_ghost_g_dot;
    }
    if (ws.piezo.active) {
        snap.piezo_phi_dofs = ws.piezo.phi_dofs;
        snap.piezo_cell_phi_e = ws.piezo.cell_phi_e;
        snap.piezo_cell_e_field = ws.piezo.cell_e_field;
        snap.piezo_cell_d_field = ws.piezo.cell_d_field;
        snap.piezo_cell_sigma = ws.piezo.cell_sigma_piezo;
        snap.piezo_last_e_elec_j = ws.piezo.last_e_elec_j;
        snap.piezo_last_e_coup_j = ws.piezo.last_e_coup_j;
        snap.piezo_last_h_piezo_j = ws.piezo.last_h_piezo_j;
        snap.piezo_last_gauss_res = ws.piezo.last_gauss_residual_norm;
        snap.piezo_last_max_abs_phi_e_v = ws.piezo.last_max_abs_phi_e_v;
    }
}

void cpu_hpc_snapshot_restore(CpuHpcWorkspace &ws, const CpuMechanicalSnapshot &snap) {
    ws.u = snap.u;
    ws.v = snap.v;
    ws.fx = snap.fx;
    ws.fy = snap.fy;
    ws.fz = snap.fz;
    ws.forces_valid = snap.forces_valid;
    ws.ghost_eps = snap.ghost_eps;
    ws.bdf2_hist = snap.bdf2_hist;
    ws.bdf2_valid_steps = snap.bdf2_valid_steps;
    ws.bdf2_last_dt = snap.bdf2_last_dt;
    ws.subcycle_step_id = snap.subcycle_step_id;
    ws.imex_z.has_u_prev = snap.imex_has_u_prev;
    ws.imex_z.cached_dt = snap.imex_cached_dt;
    ws.imex_z.u_prev_x = snap.imex_u_prev_x;
    ws.imex_z.u_prev_y = snap.imex_u_prev_y;
    ws.imex_z.u_prev_z = snap.imex_u_prev_z;
    ws.pml = snap.pml;
    ws.cell_omega_lat = snap.cell_omega_lat;
    ws.cell_sigma_edh = snap.cell_sigma_edh;
    ws.cell_pressure = snap.cell_pressure;
    ws.cell_pressure_valid = snap.cell_pressure_valid;
    if (ws.v22.has_v22) {
        ws.v22.u_split_plus = snap.v22_u_split_plus;
        ws.v22.v_split_plus = snap.v22_v_split_plus;
        ws.v22.f_split_plus = snap.v22_f_split_plus;
        ws.v22.hht_a_split_plus = snap.v22_hht_a_split_plus;
        ws.v22.hht_ax = snap.v22_hht_ax;
        ws.v22.hht_ay = snap.v22_hht_ay;
        ws.v22.hht_az = snap.v22_hht_az;
        ws.v22.hht_initialized = snap.v22_hht_initialized;
        ws.v22.edge_slip_w = snap.v22_edge_slip_w;
        ws.v22.edge_slip_w_dot = snap.v22_edge_slip_w_dot;
        ws.v22.gl_ghost_g = snap.v22_gl_ghost_g;
        ws.v22.gl_ghost_g_dot = snap.v22_gl_ghost_g_dot;
    }
    if (ws.piezo.active && !snap.piezo_phi_dofs.empty()) {
        ws.piezo.phi_dofs = snap.piezo_phi_dofs;
        ws.piezo.cell_phi_e = snap.piezo_cell_phi_e;
        ws.piezo.cell_e_field = snap.piezo_cell_e_field;
        ws.piezo.cell_d_field = snap.piezo_cell_d_field;
        ws.piezo.cell_sigma_piezo = snap.piezo_cell_sigma;
        ws.piezo.last_e_elec_j = snap.piezo_last_e_elec_j;
        ws.piezo.last_e_coup_j = snap.piezo_last_e_coup_j;
        ws.piezo.last_h_piezo_j = snap.piezo_last_h_piezo_j;
        ws.piezo.last_gauss_residual_norm = snap.piezo_last_gauss_res;
        ws.piezo.last_max_abs_phi_e_v = snap.piezo_last_max_abs_phi_e_v;
    }
}

std::string cpu_hpc_format_runtime_info_json(const CpuHpcWorkspace &ws) {
    const auto maps = inspect_proc_self_maps_omp_hygiene();
    int mpi_size = 1, mpi_rank = 0;
    MpiCartesianColumnHalo::query_world(mpi_size, mpi_rank);
    int omp_threads = 1;
#if defined(FULLMAG_FDM_HAS_OPENMP) && FULLMAG_FDM_HAS_OPENMP
    omp_threads = omp_get_max_threads();
#endif
    std::ostringstream oss;
    oss << std::setprecision(16)
        << "{"
        << "\"resolved_realization\":\"fdm_cpu_native_hpc\","
        << "\"resolved_linear_solver\":\"" << ws.resolved_linear_solver << "\","
        << "\"simd_isa\":\"" << cpu_active_simd_isa_name() << "\","
        << "\"avx512_supported\":" << (cpu_supports_avx512() ? "true" : "false") << ","
        << "\"brick_tile\":[64,8,8],"
        << "\"omp_max_threads\":" << omp_threads << ","
        << "\"proc_maps_has_libgomp\":" << (maps.has_libgomp ? "true" : "false") << ","
        << "\"proc_maps_has_libiomp5\":" << (maps.has_libiomp5 ? "true" : "false") << ","
        << "\"proc_maps_has_mkl_gnu_thread\":" << (maps.has_mkl_gnu_thread ? "true" : "false") << ","
        << "\"mkl_mtype\":" << (ws.mkl_solver ? ws.mkl_solver->mtype() : 0) << ","
        << "\"mkl_ooc_mode\":" << (ws.mkl_solver ? ws.mkl_ooc_mode : 0) << ","
        << "\"mkl_iparm_23\":" << (ws.mkl_solver ? ws.mkl_solver->iparm(23) : 0) << ","
        << "\"mkl_iparm_24\":" << (ws.mkl_solver ? ws.mkl_solver->iparm(24) : 0) << ","
        << "\"mkl_iparm_59\":" << (ws.mkl_solver ? ws.mkl_solver->iparm(59) : 0) << ","
        << "\"mkl_csr_storage\":\"" << (ws.mkl_solver ? ws.mkl_solver->csr_storage_name() : "none") << "\","
        << "\"n_dof\":" << ws.n_dof << ","
        << "\"rbm_modes\":" << ws.rbm.total_modes << ","
        << "\"mpi_world_size\":" << mpi_size << ","
        << "\"mpi_rank\":" << mpi_rank << ","
        << "\"mpi_halo_active\":" << ((ws.mpi_halo && ws.mpi_halo->active()) ? "true" : "false") << ","
        << "\"mpi_grid\":[" << (ws.mpi_halo ? ws.mpi_halo->dims()[0] : 1) << ","
                             << (ws.mpi_halo ? ws.mpi_halo->dims()[1] : 1) << ","
                             << (ws.mpi_halo ? ws.mpi_halo->dims()[2] : 1) << "],"
        << "\"mpi_halo_width\":" << (ws.mpi_halo ? ws.mpi_halo->halo_width() : 0)
        << "}";
    return oss.str();
}

/* ============================================================================
 * Production Native C++ Probe Runner (`fullmag_fdm_cpu_hpc_probe_v1`)
 * Exercises real MklPardisoElasticSolver (`mtype=2, -2, 13`, OOC `iparm[59]=2`),
 * live `/proc/self/maps`, OpenMP determinism, and OpenMPI 2D column halo `g=2`!
 * ============================================================================ */

bool cpu_hpc_run_probe(
    const char *case_name,
    std::string &out_json,
    std::string &err_out)
{
    if (case_name == nullptr) {
        err_out = "cpu_hpc_run_probe: null case_name";
        return false;
    }
    const std::string cname(case_name);
    if (cname == "v22_so3_rotation" || cname == "v22_uniaxial_telemetry") {
        return cpu_hpc_v22_run_probe(case_name, out_json, err_out);
    }
    std::ostringstream oss;
    oss << std::setprecision(16);

    auto write_maps_fields = [&](const OmpRuntimeMapsReport &m) {
        oss << "\"maps_has_libgomp\":" << (m.has_libgomp ? "true" : "false") << ","
            << "\"maps_has_libiomp5\":" << (m.has_libiomp5 ? "true" : "false") << ","
            << "\"proc_maps_has_libgomp\":" << (m.has_libgomp ? "true" : "false") << ","
            << "\"proc_maps_has_libiomp5\":" << (m.has_libiomp5 ? "true" : "false") << ","
            << "\"proc_maps_has_mkl_gnu_thread\":" << (m.has_mkl_gnu_thread ? "true" : "false") << ","
            << "\"proc_maps_has_mkl_intel_thread\":" << (m.has_mkl_intel_thread ? "true" : "false");
    };

    if (cname == "mkl_mtype2_spd") {
        const int64_t n = 6;
        std::vector<int64_t> ia = {0, 3, 5, 7, 9, 11, 12};
        std::vector<int64_t> ja = {0, 1, 5,  1, 2,  2, 3,  3, 4,  4, 5,  5};
        std::vector<double> av = {10.0, -2.0, 0.5,  12.0, -3.0,  11.0, -2.5,  13.0, -1.5,  9.0, -2.0,  14.0};
        const std::vector<double> x_true = {1.0, -2.0, 0.5, 3.0, -1.5, 2.25};
        std::vector<double> rhs(n, 0.0);
        for (int64_t r = 0; r < n; ++r) {
            for (int64_t p = ia[r]; p < ia[r + 1]; ++p) {
                const int64_t c = ja[p];
                rhs[r] += av[p] * x_true[c];
                if (c != r) rhs[c] += av[p] * x_true[r];
            }
        }
        MklPardisoElasticSolver solver;
        if (!solver.factorize_csr(n, 2, 0, ia, ja, av, err_out)) return false;
        std::vector<double> x_sol(n, 0.0);
        if (!solver.solve_csr(rhs.data(), x_sol.data(), err_out)) return false;
        double err2 = 0.0, ref2 = 0.0;
        for (int64_t i = 0; i < n; ++i) {
            const double d = x_sol[i] - x_true[i];
            err2 += d * d;
            ref2 += x_true[i] * x_true[i];
        }
        const double rel_err = std::sqrt(err2) / std::max(std::sqrt(ref2), 1.0e-30);
        const auto maps = inspect_proc_self_maps_omp_hygiene();
        oss << "{\"case\":\"mkl_mtype2_spd\",\"mtype\":2,"
            << "\"csr_format\":\"" << solver.csr_storage_name() << "\","
            << "\"resolved_linear_solver\":\"" << solver.resolved_linear_solver_name() << "\","
            << "\"iparm_1\":" << solver.iparm(1) << ","
            << "\"iparm_10\":" << solver.iparm(10) << ","
            << "\"iparm_12\":" << solver.iparm(12) << ","
            << "\"iparm_23\":" << solver.iparm(23) << ","
            << "\"iparm_24\":" << solver.iparm(24) << ","
            << "\"iparm_34\":" << solver.iparm(34) << ","
            << "\"iparm_59\":" << solver.iparm(59) << ","
            << "\"rel_error\":" << rel_err << ",";
        write_maps_fields(maps);
        oss << "}";
        out_json = oss.str();
        return true;
    }

    if (cname == "mkl_mtype13_complex") {
        const int64_t n = 4;
        std::vector<int64_t> ia = {0, 3, 6, 9, 12};
        std::vector<int64_t> ja = {0, 1, 3,  0, 1, 2,  1, 2, 3,  0, 2, 3};
        std::vector<double> av = {
            4.0, 1.5,   -1.0, 0.5,   0.25, -0.75,
            0.5, -1.0,   5.0, 2.0,  -1.2, 0.3,
           -0.4, 0.8,    6.0, -1.0,  0.7, 0.9,
            0.6, 0.2,   -0.9, -0.5,  7.0, 1.25
        };
        const std::vector<double> x_true = {1.0, -0.5,  -2.0, 1.25,  0.75, 2.0,  -1.5, -0.25};
        std::vector<double> rhs(2 * n, 0.0);
        for (int64_t r = 0; r < n; ++r) {
            for (int64_t p = ia[r]; p < ia[r + 1]; ++p) {
                const int64_t c = ja[p];
                const double ar = av[2 * p], ai = av[2 * p + 1];
                const double xr = x_true[2 * c], xi = x_true[2 * c + 1];
                rhs[2 * r]     += ar * xr - ai * xi;
                rhs[2 * r + 1] += ar * xi + ai * xr;
            }
        }
        MklPardisoElasticSolver solver;
        if (!solver.factorize_csr(n, 13, 0, ia, ja, av, err_out)) return false;
        std::vector<double> x_sol(2 * n, 0.0);
        if (!solver.solve_csr(rhs.data(), x_sol.data(), err_out)) return false;
        double err2 = 0.0, ref2 = 0.0;
        for (size_t i = 0; i < x_sol.size(); ++i) {
            const double d = x_sol[i] - x_true[i];
            err2 += d * d;
            ref2 += x_true[i] * x_true[i];
        }
        const double rel_err = std::sqrt(err2) / std::max(std::sqrt(ref2), 1.0e-30);
        const auto maps = inspect_proc_self_maps_omp_hygiene();
        oss << "{\"case\":\"mkl_mtype13_complex\",\"mtype\":13,"
            << "\"csr_format\":\"" << solver.csr_storage_name() << "\","
            << "\"resolved_linear_solver\":\"" << solver.resolved_linear_solver_name() << "\","
            << "\"iparm_23\":" << solver.iparm(23) << ","
            << "\"iparm_24\":" << solver.iparm(24) << ","
            << "\"iparm_34\":" << solver.iparm(34) << ","
            << "\"iparm_59\":" << solver.iparm(59) << ","
            << "\"rel_error\":" << rel_err << ",";
        write_maps_fields(maps);
        oss << "}";
        out_json = oss.str();
        return true;
    }

    if (cname == "mkl_mtype_neg2_indef") {
        const int64_t n = 4;
        std::vector<int64_t> ia = {0, 3, 5, 7, 8};
        std::vector<int64_t> ja = {0, 1, 2,  1, 3,  2, 3,  3};
        std::vector<double> av = {4.0, 2.0, 1.0,  -3.0, 1.5,  -5.0, 2.0,  3.5};
        const std::vector<double> x_true = {1.5, -0.75, 2.25, -1.25};
        std::vector<double> rhs(n, 0.0);
        for (int64_t r = 0; r < n; ++r) {
            for (int64_t p = ia[r]; p < ia[r + 1]; ++p) {
                const int64_t c = ja[p];
                rhs[r] += av[p] * x_true[c];
                if (c != r) rhs[c] += av[p] * x_true[r];
            }
        }
        MklPardisoElasticSolver solver;
        if (!solver.factorize_csr(n, -2, 0, ia, ja, av, err_out)) return false;
        std::vector<double> x_sol(n, 0.0);
        if (!solver.solve_csr(rhs.data(), x_sol.data(), err_out)) return false;
        double err2 = 0.0, ref2 = 0.0;
        for (int64_t i = 0; i < n; ++i) {
            const double d = x_sol[i] - x_true[i];
            err2 += d * d;
            ref2 += x_true[i] * x_true[i];
        }
        const double rel_err = std::sqrt(err2) / std::max(std::sqrt(ref2), 1.0e-30);
        const auto maps = inspect_proc_self_maps_omp_hygiene();
        oss << "{\"case\":\"mkl_mtype_neg2_indef\",\"mtype\":-2,"
            << "\"csr_format\":\"" << solver.csr_storage_name() << "\","
            << "\"iparm_23\":" << solver.iparm(23) << ","
            << "\"iparm_24\":" << solver.iparm(24) << ","
            << "\"iparm_10\":" << solver.iparm(10) << ","
            << "\"iparm_12\":" << solver.iparm(12) << ","
            << "\"iparm_59\":" << solver.iparm(59) << ","
            << "\"rel_error\":" << rel_err << ",";
        write_maps_fields(maps);
        oss << "}";
        out_json = oss.str();
        return true;
    }

    if (cname == "mkl_ooc_two_body_rbm") {
        /* Test all 3 multi-component RBM configurations under In-Core vs forced OOC (iparm[59]=2):
         *   1. Two disconnected free bodies -> 12 RBM modes
         *   2. Clamped left body + free right body -> 6 RBM modes
         *   3. Single body with RollerSymmetry on z- -> 3 RBM modes */
        auto run_rbm_case = [&](int cfg_kind, uint32_t &out_modes, double &out_diff,
                                int64_t &out_ip23, int64_t &out_ip24, int64_t &out_ip59,
                                std::string &out_ooc_name) -> bool {
            const uint32_t nx = (cfg_kind == 2) ? 4u : 10u, ny = 4u, nz = 4u;
            const uint64_t nc = static_cast<uint64_t>(nx) * ny * nz;
            std::vector<uint8_t> dom(nc, 0u), mat_id(nc, 0u);
            std::vector<double> m_mech(3u * nc, 0.0);
            const double inv_s3 = 1.0 / std::sqrt(3.0);
            for (uint32_t iz = 0; iz < nz; ++iz) {
                for (uint32_t iy = 0; iy < ny; ++iy) {
                    for (uint32_t ix = 0; ix < nx; ++ix) {
                        const uint64_t c = (static_cast<uint64_t>(iz) * ny + iy) * nx + ix;
                        if (cfg_kind == 2) {
                            dom[c] = 1u; mat_id[c] = 1u;
                            m_mech[3u * c] = inv_s3; m_mech[3u * c + 1u] = inv_s3; m_mech[3u * c + 2u] = inv_s3;
                        } else if (ix < 4u) {
                            dom[c] = 1u; mat_id[c] = 1u;
                            m_mech[3u * c] = 1.0;
                        } else if (ix >= 6u) {
                            dom[c] = 1u; mat_id[c] = (cfg_kind == 1) ? 2u : 1u;
                            m_mech[3u * c] = inv_s3; m_mech[3u * c + 1u] = inv_s3; m_mech[3u * c + 2u] = inv_s3;
                        }
                    }
                }
            }
            fullmag_fdm_elastic_material_v1 mats[2]{};
            for (int mi = 0; mi < 2; ++mi) {
                mats[mi].density_kg_m3 = 7900.0;
                const double c11 = 2.4e11, c12 = 1.4e11, c44 = 1.0e11;
                double cmat[6][6]{};
                cmat[0][0] = cmat[1][1] = cmat[2][2] = c11;
                cmat[0][1] = cmat[1][0] = cmat[0][2] = cmat[2][0] = cmat[1][2] = cmat[2][1] = c12;
                cmat[3][3] = cmat[4][4] = cmat[5][5] = c44;
                int k = 0;
                for (int r = 0; r < 6; ++r) for (int c = r; c < 6; ++c) mats[mi].c_voigt_upper_pa[k++] = cmat[r][c];
                mats[mi].b_mel_sym_pa[0] = -3.4e6;
                mats[mi].b_mel_sym_pa[1] = -6.4e6;
                mats[mi].crystal_rot_row_major[0] = mats[mi].crystal_rot_row_major[4] = mats[mi].crystal_rot_row_major[8] = 1.0;
                mats[mi].symmetry_class = 1u;
            }
            fullmag_fdm_mech_bc_desc_v1 bc{};
            fullmag_fdm_elastodynamics_ext_desc_v1 ext{};
            uint32_t bc_owner = 1u;
            uint8_t bc_faces[6] = {0, 0, 0, 0, 1, 0}; /* z- face */
            uint32_t bc_kind_ov = FULLMAG_FDM_MECH_BC_CLAMPED;

            fullmag_fdm_elastodynamics_desc_v1 desc{};
            desc.abi_version = FULLMAG_FDM_ELASTODYNAMICS_ABI_V1;
            desc.struct_size = sizeof(desc);
            desc.mode = FULLMAG_FDM_MECH_MODE_QUASISTATIC;
            desc.layout = FULLMAG_FDM_MECH_LAYOUT_VIRIEUX_SPLIT_ANIS;
            desc.linear_solver = FULLMAG_FDM_LINEAR_SOLVER_DIRECT_CUDSS_MKL;
            desc.mech_grid = {nx, ny, nz, 5.0e-9, 5.0e-9, 5.0e-9};
            desc.cfl_safety = 0.8;
            desc.linear_tol = 1.0e-13;
            desc.linear_max_iter = 1000;
            desc.material_count = (cfg_kind == 1) ? 2u : 1u;
            desc.materials = mats;
            desc.domain_mask = dom.data();
            desc.material_id = mat_id.data();
            desc.cell_count = nc;

            const fullmag_fdm_elastodynamics_ext_desc_v1 *ext_ptr = nullptr;
            if (cfg_kind == 1) {
                bc.face_id = 4u;
                bc.kind = FULLMAG_FDM_MECH_BC_CLAMPED;
                desc.boundary_conditions = &bc;
                desc.boundary_condition_count = 1u;
                bc_kind_ov = FULLMAG_FDM_MECH_BC_CLAMPED;
                ext.abi_version = FULLMAG_FDM_ELASTODYNAMICS_ABI_V1;
                ext.struct_size = sizeof(ext);
                ext.bc_kind_override = &bc_kind_ov;
                ext.bc_faces_mask = bc_faces;
                ext.bc_owner_material_id = &bc_owner;
                ext_ptr = &ext;
            } else if (cfg_kind == 2) {
                bc.face_id = 4u;
                bc.kind = FULLMAG_FDM_MECH_BC_ROLLER_SYM;
                desc.boundary_conditions = &bc;
                desc.boundary_condition_count = 1u;
            }

            CpuHpcWorkspace ws_in, ws_ooc;
            if (!cpu_hpc_workspace_init(ws_in, desc, ext_ptr, err_out)) return false;
            if (!cpu_hpc_workspace_init(ws_ooc, desc, ext_ptr, err_out)) return false;

            double r_in = 0.0, r_ooc = 0.0;
            if (!ws_in.mkl_solver->init_elastic(ws_in, 0, err_out)) return false;
            if (!ws_in.mkl_solver->solve_elastic(ws_in, m_mech.data(), 0.0, r_in, err_out)) return false;
            if (!ws_ooc.mkl_solver->init_elastic(ws_ooc, 2, err_out)) return false;
            if (!ws_ooc.mkl_solver->solve_elastic(ws_ooc, m_mech.data(), 0.0, r_ooc, err_out)) return false;

            std::vector<double> u_in, u_ooc;
            cpu_hpc_gather_u_to_dof(ws_in, u_in);
            cpu_hpc_gather_u_to_dof(ws_ooc, u_ooc);
            double num = 0.0, den = 0.0;
            for (size_t i = 0; i < u_in.size(); ++i) {
                const double d = u_in[i] - u_ooc[i];
                num += d * d;
                den += u_in[i] * u_in[i];
            }
            out_modes = ws_ooc.rbm.total_modes;
            out_diff = std::sqrt(num) / std::max(std::sqrt(den), 1.0e-30);
            out_ip23 = ws_ooc.mkl_solver->iparm(23);
            out_ip24 = ws_ooc.mkl_solver->iparm(24);
            out_ip59 = ws_ooc.mkl_solver->iparm(59);
            out_ooc_name = ws_ooc.mkl_solver->resolved_linear_solver_name();
            return true;
        };

        uint32_t m_ff = 0, m_cf = 0, m_rol = 0;
        double d_ff = 0.0, d_cf = 0.0, d_rol = 0.0;
        int64_t ip23 = -1, ip24 = -1, ip59 = -1;
        std::string ooc_name;
        if (!run_rbm_case(0, m_ff, d_ff, ip23, ip24, ip59, ooc_name)) return false;
        int64_t dummy_a, dummy_b, dummy_c;
        std::string dummy_s;
        if (!run_rbm_case(1, m_cf, d_cf, dummy_a, dummy_b, dummy_c, dummy_s)) return false;
        if (!run_rbm_case(2, m_rol, d_rol, dummy_a, dummy_b, dummy_c, dummy_s)) return false;

        const auto maps = inspect_proc_self_maps_omp_hygiene();
        oss << "{\"case\":\"mkl_ooc_two_body_rbm\","
            << "\"resolved_linear_solver\":\"" << ooc_name << "\","
            << "\"iparm_23\":" << ip23 << ","
            << "\"iparm_24\":" << ip24 << ","
            << "\"iparm_59\":" << ip59 << ","
            << "\"free_free_rbm_modes\":" << m_ff << ","
            << "\"clamped_free_rbm_modes\":" << m_cf << ","
            << "\"roller_rbm_modes\":" << m_rol << ","
            << "\"free_free_incore_vs_ooc_diff\":" << d_ff << ","
            << "\"clamped_free_incore_vs_ooc_diff\":" << d_cf << ","
            << "\"roller_incore_vs_ooc_diff\":" << d_rol << ",";
        write_maps_fields(maps);
        oss << "}";
        out_json = oss.str();
        return true;
    }

    if (cname == "mpi_column_halo_g2" ||
        cname == "mpi_column_halo_g2_periodic_xy" ||
        cname == "simd_and_omp_determinism") {
        /* 20x20x6 heterogeneous rotated-crystal bilayer with shear corners eps_xy and localized theta_c < 1!
         * nz=6 ensures strictly ghost-free interior z-layers [2, 4) even when all 6 outer faces are free! */
        const bool is_periodic_xy = (cname == "mpi_column_halo_g2_periodic_xy");
        const uint32_t nx = 20, ny = 20, nz = 6;
        const uint64_t nc = static_cast<uint64_t>(nx) * ny * nz;
        std::vector<uint8_t> dom(nc, 1u), mat_id(nc, 1u);
        std::vector<double> m_mech(3u * nc, 0.0);

        auto build_rot_z_cubic = [](double c11, double c12, double c44, double deg,
                                    double out_u21[21], double out_rot[9]) {
            const double th = deg * kPi / 180.0;
            const double cs = std::cos(th), sn = std::sin(th);
            double R[3][3] = {{cs, -sn, 0.0}, {sn, cs, 0.0}, {0.0, 0.0, 1.0}};
            for (int r = 0; r < 3; ++r) for (int c = 0; c < 3; ++c) out_rot[r * 3 + c] = R[r][c];
            double M[6][6]{};
            compute_bond_m_sigma_cpu(R, M);
            double C0[6][6]{};
            C0[0][0] = C0[1][1] = C0[2][2] = c11;
            C0[0][1] = C0[1][0] = C0[0][2] = C0[2][0] = C0[1][2] = C0[2][1] = c12;
            C0[3][3] = C0[4][4] = C0[5][5] = c44;
            double Clab[6][6]{};
            for (int i = 0; i < 6; ++i)
                for (int j = 0; j < 6; ++j)
                    for (int a = 0; a < 6; ++a)
                        for (int b = 0; b < 6; ++b)
                            Clab[i][j] += M[i][a] * C0[a][b] * M[j][b];
            int k = 0;
            for (int r = 0; r < 6; ++r) for (int c = r; c < 6; ++c) out_u21[k++] = Clab[r][c];
        };

        fullmag_fdm_elastic_material_v1 mats[2]{};
        /* Material 1 (stiff rotated cubic FM with large anisotropy Z=3.8 -> strong DeltaC_anis & localized theta_c < 1!) */
        mats[0].density_kg_m3 = 8100.0;
        build_rot_z_cubic(2.2e11, 1.5e11, 1.35e11, 22.5, mats[0].c_voigt_upper_pa, mats[0].crystal_rot_row_major);
        mats[0].b_mel_sym_pa[0] = -4.2e6;
        mats[0].b_mel_sym_pa[1] = -7.8e6;
        mats[0].symmetry_class = 1u;

        /* Material 2 (compliant rotated NM contrast -> harmonic shear contrast triggers localized theta_c < 1!) */
        mats[1].density_kg_m3 = 3500.0;
        build_rot_z_cubic(0.45e11, 0.25e11, 0.14e11, -17.0, mats[1].c_voigt_upper_pa, mats[1].crystal_rot_row_major);
        mats[1].b_mel_sym_pa[0] = -1.5e6;
        mats[1].b_mel_sym_pa[1] = -2.2e6;
        mats[1].symmetry_class = 1u;

        for (uint32_t iz = 0; iz < nz; ++iz) {
            for (uint32_t iy = 0; iy < ny; ++iy) {
                for (uint32_t ix = 0; ix < nx; ++ix) {
                    const uint64_t c = (static_cast<uint64_t>(iz) * ny + iy) * nx + ix;
                    /* Checkerboard/interface crossing both MPI seam x=10 AND y=10 -> exercises shear corners eps_xy & corner pillars! */
                    const bool is_mat2 = (ix >= 10u && iy >= 8u) || (ix < 10u && iy >= 12u);
                    mat_id[c] = is_mat2 ? 2u : 1u;
                    const double phi = 0.27 * static_cast<double>(ix) + 0.31 * static_cast<double>(iy) + 0.43 * static_cast<double>(iz);
                    const double th = 0.55 + 0.15 * std::sin(0.2 * static_cast<double>(ix + iy));
                    m_mech[3u * c + 0u] = std::sin(th) * std::cos(phi);
                    m_mech[3u * c + 1u] = std::sin(th) * std::sin(phi);
                    m_mech[3u * c + 2u] = std::cos(th);
                }
            }
        }

        fullmag_fdm_mech_bc_desc_v1 bcs_per[5]{};
        bcs_per[0].face_id = 0u; bcs_per[0].kind = FULLMAG_FDM_MECH_BC_PERIODIC;
        bcs_per[1].face_id = 1u; bcs_per[1].kind = FULLMAG_FDM_MECH_BC_PERIODIC;
        bcs_per[2].face_id = 2u; bcs_per[2].kind = FULLMAG_FDM_MECH_BC_PERIODIC;
        bcs_per[3].face_id = 3u; bcs_per[3].kind = FULLMAG_FDM_MECH_BC_PERIODIC;
        bcs_per[4].face_id = 4u; bcs_per[4].kind = FULLMAG_FDM_MECH_BC_CLAMPED;

        fullmag_fdm_elastodynamics_desc_v1 desc{};
        desc.abi_version = FULLMAG_FDM_ELASTODYNAMICS_ABI_V1;
        desc.struct_size = sizeof(desc);
        desc.mode = FULLMAG_FDM_MECH_MODE_VERLET_SUBCYC;
        desc.layout = FULLMAG_FDM_MECH_LAYOUT_VIRIEUX_SPLIT_ANIS;
        desc.linear_solver = FULLMAG_FDM_LINEAR_SOLVER_DIRECT_CUDSS_MKL;
        desc.mech_grid = {nx, ny, nz, 5.0e-9, 5.0e-9, 5.0e-9};
        desc.cfl_safety = 0.65;
        desc.material_count = 2u;
        desc.materials = mats;
        desc.domain_mask = dom.data();
        desc.material_id = mat_id.data();
        desc.cell_count = nc;
        if (is_periodic_xy) {
            desc.boundary_conditions = bcs_per;
            desc.boundary_condition_count = 5u;
        }

        CpuHpcWorkspace ws;
        if (!cpu_hpc_workspace_init(ws, desc, nullptr, err_out)) return false;

        if (cname == "mpi_column_halo_g2" || cname == "mpi_column_halo_g2_periodic_xy") {
            MpiHaloParityMetrics pm{};
            const double dt_sub = 0.5 * ws.dt_mech_s;
            if (!MpiCartesianColumnHalo::run_distributed_parity_check(ws, m_mech, 6, dt_sub, pm, err_out)) {
                return false;
            }
            int w_size = 1, w_rank = 0;
            MpiCartesianColumnHalo::query_world(w_size, w_rank);
            if (w_rank != 0) {
                out_json.clear();
                return true;
            }
            const auto maps = inspect_proc_self_maps_omp_hygiene();
            oss << "{\"case\":\"" << cname << "\","
                << "\"periodic_xy\":" << (is_periodic_xy ? "true" : "false") << ","
                << "\"measured_against_serial\":" << (pm.measured_against_serial ? "true" : "false") << ","
                << "\"mpi_ranks\":" << pm.mpi_ranks << ","
                << "\"mpi_grid\":[" << pm.mpi_grid[0] << "," << pm.mpi_grid[1] << "," << pm.mpi_grid[2] << "],"
                << "\"halo_width\":" << pm.halo_width << ","
                << "\"global_n_dof\":" << pm.global_n_dof << ","
                << "\"sum_owned_dofs\":" << pm.sum_owned_dofs << ","
                << "\"global_active_cells\":" << pm.global_active_cells << ","
                << "\"sum_owned_cells\":" << pm.sum_owned_cells << ","
                << "\"min_interior_cells_per_rank\":" << pm.min_interior_cells_per_rank << ","
                << "\"min_theta_c_interface\":" << pm.min_theta_c_interface << ","
                << "\"rel_u_diff\":" << pm.rel_u_diff << ","
                << "\"rel_v_diff\":" << pm.rel_v_diff << ","
                << "\"rel_e_el_diff\":" << pm.rel_e_el_diff << ","
                << "\"rel_e_kin_diff\":" << pm.rel_e_kin_diff << ","
                << "\"rel_e_mel_diff\":" << pm.rel_e_mel_diff << ","
                << "\"rel_residual_diff\":" << pm.rel_residual_diff << ","
                << "\"rel_force_balance_diff\":" << pm.rel_force_balance_diff << ",";
            write_maps_fields(maps);
            oss << "}";
            out_json = oss.str();
            return true;
        }

        /* simd_and_omp_determinism: run 8 Verlet steps with current OMP_NUM_THREADS and emit exact energies/norms */
        const double dt_sub = 0.5 * ws.dt_mech_s;
        for (int s = 0; s < 8; ++s) {
            if (!cpu_hpc_verlet_substep(ws, m_mech.data(), m_mech.data(), s * dt_sub, dt_sub)) {
                err_out = ws.last_error.empty() ? "simd_and_omp_determinism verlet substep failed" : ws.last_error;
                return false;
            }
        }
        if (!cpu_hpc_eval_h_mel_and_energies(ws, m_mech.data(), 8.0 * dt_sub, nullptr, true)) {
            err_out = ws.last_error.empty() ? "simd_and_omp_determinism eval failed" : ws.last_error;
            return false;
        }
        std::vector<double> u_dof;
        cpu_hpc_gather_u_to_dof(ws, u_dof);
        const double u_norm = std::sqrt(deterministic_tree_dot_f64(u_dof.data(), u_dof.data(), u_dof.size()));
        double min_th = 1.0;
        for (double th : ws.theta_cell) min_th = std::min(min_th, th);
        int omp_th = 1;
#if defined(FULLMAG_FDM_HAS_OPENMP) && FULLMAG_FDM_HAS_OPENMP
        omp_th = omp_get_max_threads();
#endif
        const auto maps = inspect_proc_self_maps_omp_hygiene();
        oss << "{\"case\":\"simd_and_omp_determinism\","
            << "\"simd_isa\":\"" << cpu_active_simd_isa_name() << "\","
            << "\"avx512_supported\":" << (cpu_supports_avx512() ? "true" : "false") << ","
            << "\"omp_max_threads\":" << omp_th << ","
            << "\"min_theta_c_interface\":" << min_th << ","
            << "\"e_el\":" << ws.last_e_el << ","
            << "\"e_kin_el\":" << ws.last_e_kin_el << ","
            << "\"e_mel\":" << ws.last_e_mel << ","
            << "\"u_l2_norm\":" << u_norm << ","
            << "\"max_disp_m\":" << ws.last_max_disp_m << ","
            << "\"max_strain\":" << ws.last_max_strain << ",";
        write_maps_fields(maps);
        oss << "}";
        out_json = oss.str();
        return true;
    }

    err_out = "cpu_hpc_run_probe: unknown case '" + cname + "'";
    return false;
}

} // namespace cpu
} // namespace fdm
} // namespace fullmag
