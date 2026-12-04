/*
 * geometric_mg_and_spectral_pcg.cu — Matrix-Free GPU Quasistatic Solvers:
 *   1. `FdmGeometricMgSolver` — Additive Multilevel Geometric Multigrid (BPX/V-cycle)
 *      preconditioned GPU PCG for general geometries including Omega_air voids.
 *   2. `FdmSpectralZThomasPcgSolver` — 2D cuFFT (manual work area) + Batched
 *      Z-Thomas / Cyclic-Thomas preconditioned GPU PCG for in-plane PBC/Roller.
 *   3. Unified `elasto_solve_quasistatic` dispatcher (cuDSS / GMG / SpectralPCG).
 *
 * All scratch buffers & cuFFT plans are pre-allocated during setup via
 * `context_gpu_workspace_cuda_malloc` -> `step_device_allocation_count == 0`.
 * Emits operator bit 22 (`FULLMAG_FDM_OPERATOR_MECH_ITERATIVE_SOLVE`).
 */

#include "elastodynamics_gpu.hpp"

#include <algorithm>
#include <cmath>
#include <cstring>
#include <map>
#include <vector>

namespace fullmag {
namespace fdm {
namespace elastodynamics {

namespace {

static void set_iter_cuda_error(Context &ctx, const char *stage, cudaError_t err) {
    ctx.last_error = std::string("fdm_gpu_cuda.iter_elastic.") + stage + ": " + cudaGetErrorString(err);
}

static void set_iter_cufft_error(Context &ctx, const char *stage, cufftResult res) {
    ctx.last_error = std::string("fdm_gpu_cuda.spectral_pcg.") + stage +
                     ": cufftResult=" + std::to_string(static_cast<int>(res));
}

/* ── Shared GPU Vector / Reduction Kernels for PCG ── */

__global__ void iter_dot_reduce_kernel(
    const double *__restrict__ a,
    const double *__restrict__ b,
    uint32_t n,
    double *__restrict__ out_sum)
{
    __shared__ double sdata[256];
    const uint32_t i = blockIdx.x * blockDim.x + threadIdx.x;
    sdata[threadIdx.x] = (i < n) ? (a[i] * b[i]) : 0.0;
    __syncthreads();
    for (uint32_t s = 128u; s > 0u; s >>= 1u) {
        if (threadIdx.x < s) sdata[threadIdx.x] += sdata[threadIdx.x + s];
        __syncthreads();
    }
    if (threadIdx.x == 0u) atomicAdd(out_sum, sdata[0]);
}

__global__ void iter_axpy_r_update_kernel(
    const double *__restrict__ p,
    const double *__restrict__ ap,
    uint32_t n,
    double alpha_cg,
    double *__restrict__ x,
    double *__restrict__ r,
    double *__restrict__ out_r_norm2)
{
    __shared__ double sdata[256];
    const uint32_t i = blockIdx.x * blockDim.x + threadIdx.x;
    double r2 = 0.0;
    if (i < n) {
        x[i] += alpha_cg * p[i];
        const double rn = r[i] - alpha_cg * ap[i];
        r[i] = rn;
        r2 = rn * rn;
    }
    sdata[threadIdx.x] = r2;
    __syncthreads();
    for (uint32_t s = 128u; s > 0u; s >>= 1u) {
        if (threadIdx.x < s) sdata[threadIdx.x] += sdata[threadIdx.x + s];
        __syncthreads();
    }
    if (threadIdx.x == 0u) atomicAdd(out_r_norm2, sdata[0]);
}

__global__ void iter_p_update_kernel(
    const double *__restrict__ z,
    uint32_t n,
    double beta_cg,
    double *__restrict__ p)
{
    const uint32_t i = blockIdx.x * blockDim.x + threadIdx.x;
    if (i < n) p[i] = z[i] + beta_cg * p[i];
}

__global__ void iter_copy_kernel(
    const double *__restrict__ src,
    uint32_t n,
    double *__restrict__ dst)
{
    const uint32_t i = blockIdx.x * blockDim.x + threadIdx.x;
    if (i < n) dst[i] = src[i];
}

/* ── Geometric Multigrid (Recursive SPD Multi-Level V-Cycle Preconditioner) Kernels ── */

__global__ void gmg_diag_scale_kernel(
    const double *__restrict__ diag_inv,
    const double *__restrict__ r,
    double omega,
    uint32_t n,
    double *__restrict__ z)
{
    const uint32_t i = blockIdx.x * blockDim.x + threadIdx.x;
    if (i < n) z[i] = omega * diag_inv[i] * r[i];
}

__global__ void gmg_residual_sub_kernel(
    const double *__restrict__ r,
    const double *az,
    uint32_t n,
    double *out_res)
{
    const uint32_t i = blockIdx.x * blockDim.x + threadIdx.x;
    if (i < n) out_res[i] = r[i] - az[i];
}

__global__ void gmg_diag_post_smooth_kernel(
    const double *__restrict__ diag_inv,
    const double *__restrict__ res,
    double omega,
    uint32_t n,
    double *__restrict__ z_io)
{
    const uint32_t i = blockIdx.x * blockDim.x + threadIdx.x;
    if (i < n) z_io[i] += omega * diag_inv[i] * res[i];
}

__global__ void gmg_restrict_add_kernel(
    const int32_t *__restrict__ fine_to_coarse,
    const double *__restrict__ r_fine,
    uint32_t n_fine,
    double *__restrict__ b_coarse)
{
    const uint32_t i = blockIdx.x * blockDim.x + threadIdx.x;
    if (i >= n_fine) return;
    const int32_t c = fine_to_coarse[i];
    if (c >= 0) atomicAdd(&b_coarse[c], r_fine[i]);
}

__global__ void gmg_prolong_add_vec_kernel(
    const int32_t *__restrict__ fine_to_coarse,
    const double *__restrict__ x_coarse,
    uint32_t n_fine,
    double *__restrict__ x_fine)
{
    const uint32_t i = blockIdx.x * blockDim.x + threadIdx.x;
    if (i >= n_fine) return;
    const int32_t c = fine_to_coarse[i];
    if (c >= 0) x_fine[i] += x_coarse[c];
}

__global__ void gmg_csr_spmv_kernel(
    const int32_t *__restrict__ row_ptr,
    const int32_t *__restrict__ col_idx,
    const double *__restrict__ vals,
    const double *__restrict__ x,
    uint32_t n_rows,
    double *__restrict__ y)
{
    const uint32_t r = blockIdx.x * blockDim.x + threadIdx.x;
    if (r >= n_rows) return;
    double sum = 0.0;
    const int32_t beg = row_ptr[r];
    const int32_t end = row_ptr[r + 1u];
    for (int32_t k = beg; k < end; ++k) {
        sum += vals[k] * x[col_idx[k]];
    }
    y[r] = sum;
}

__global__ void gmg_init_power_vec_kernel(uint32_t n, double *__restrict__ out_v) {
    const uint32_t i = blockIdx.x * blockDim.x + threadIdx.x;
    if (i >= n) return;
    const double s = sin(12.9898 * static_cast<double>(i + 1u) + 78.233) * 43758.5453;
    const double frac = s - floor(s);
    const double alt = ((i & 1u) != 0u) ? 1.0 : -1.0;
    out_v[i] = 0.65 * alt + 0.35 * (2.0 * frac - 1.0);
}

__global__ void gmg_scale_sqrt_dinv_kernel(
    const double *__restrict__ diag_inv,
    const double *__restrict__ in_v,
    uint32_t n,
    double *__restrict__ out_v)
{
    const uint32_t i = blockIdx.x * blockDim.x + threadIdx.x;
    if (i < n) out_v[i] = sqrt(fmax(diag_inv[i], 0.0)) * in_v[i];
}

__global__ void gmg_scale_vec_kernel(
    const double *in_v,
    double scale,
    uint32_t n,
    double *out_v)
{
    const uint32_t i = blockIdx.x * blockDim.x + threadIdx.x;
    if (i < n) out_v[i] = scale * in_v[i];
}

/* Host helper: assemble level-1 symmetric PSD Galerkin coarse operator A_1 = P_0^T A_tilde_0 P_0
 * directly from Virieux cell normal blocks + interior/Dirichlet shear edges in O(N) time
 * (never constructs a dense or fine host matrix). */
static std::vector<std::map<uint32_t, double>> assemble_coarse_level1_galerkin(
    const ElastodynamicsDeviceWorkspace &ws,
    const std::vector<int32_t> &fine_to_coarse,
    uint32_t n_coarse)
{
    std::vector<std::map<uint32_t, double>> rows(n_coarse);
    const uint32_t nx = ws.nx, ny = ws.ny, nz = ws.nz;

    auto fx_dof = [&](uint32_t ix, uint32_t iy, uint32_t iz) -> int32_t {
        return ws.h_faces_x[(static_cast<uint64_t>(iz) * ny + iy) * ws.fx_nx + ix].dof_idx;
    };
    auto fy_dof = [&](uint32_t ix, uint32_t iy, uint32_t iz) -> int32_t {
        return ws.h_faces_y[(static_cast<uint64_t>(iz) * ws.fy_ny + iy) * nx + ix].dof_idx;
    };
    auto fz_dof = [&](uint32_t ix, uint32_t iy, uint32_t iz) -> int32_t {
        return ws.h_faces_z[(static_cast<uint64_t>(iz) * ny + iy) * nx + ix].dof_idx;
    };
    auto face_dof = [&](uint8_t axis, int32_t f) -> int32_t {
        if (f < 0) return -1;
        if (axis == 0u) return ws.h_faces_x[f].dof_idx;
        if (axis == 1u) return ws.h_faces_y[f].dof_idx;
        return ws.h_faces_z[f].dof_idx;
    };

    /* 1. Cell normal stiffness energy V_c * eps_norm^T * C_norm * eps_norm (SPD principal block) */
    for (uint32_t iz = 0; iz < nz; ++iz) {
        const uint32_t izp = ws.periodic[2] ? ((iz + 1u) % nz) : (iz + 1u);
        for (uint32_t iy = 0; iy < ny; ++iy) {
            const uint32_t iyp = ws.periodic[1] ? ((iy + 1u) % ny) : (iy + 1u);
            for (uint32_t ix = 0; ix < nx; ++ix) {
                const uint64_t c = (static_cast<uint64_t>(iz) * ny + iy) * nx + ix;
                const uint16_t mid = ws.h_material_id_mask[c];
                if (mid == 0u) continue;
                const auto &m = ws.h_materials[mid];
                const uint32_t ixp = ws.periodic[0] ? ((ix + 1u) % nx) : (ix + 1u);

                double cn[3][3] = {{0.0, 0.0, 0.0}, {0.0, 0.0, 0.0}, {0.0, 0.0, 0.0}};
                if (ws.plane_stress_2d) {
                    for (int a = 0; a < 2; ++a)
                        for (int b = 0; b < 2; ++b)
                            cn[a][b] = m.ps2d_c_in_eff[a][b];
                } else {
                    for (int a = 0; a < 3; ++a)
                        for (int b = 0; b < 3; ++b)
                            cn[a][b] = m.c_voigt[a][b];
                }

                int32_t cdofs[6];
                uint8_t cax[6];
                double cg[6];
                int n_ent = 0;
                auto push_face = [&](int32_t fd, uint8_t ax, double g) {
                    if (fd < 0) return;
                    const int32_t cd = fine_to_coarse[fd];
                    if (cd < 0) return;
                    cdofs[n_ent] = cd;
                    cax[n_ent] = ax;
                    cg[n_ent] = g;
                    n_ent++;
                };
                push_face(fx_dof(ix, iy, iz), 0u, -ws.inv_dx);
                push_face(fx_dof(ixp, iy, iz), 0u, +ws.inv_dx);
                push_face(fy_dof(ix, iy, iz), 1u, -ws.inv_dy);
                push_face(fy_dof(ix, iyp, iz), 1u, +ws.inv_dy);
                if (!ws.plane_stress_2d) {
                    push_face(fz_dof(ix, iy, iz), 2u, -ws.inv_dz);
                    push_face(fz_dof(ix, iy, izp), 2u, +ws.inv_dz);
                }
                for (int a = 0; a < n_ent; ++a) {
                    const uint32_t ra = static_cast<uint32_t>(cdofs[a]);
                    auto &row_a = rows[ra];
                    for (int b = 0; b < n_ent; ++b) {
                        const double v = ws.vc * cg[a] * cn[cax[a]][cax[b]] * cg[b];
                        if (v != 0.0) row_a[static_cast<uint32_t>(cdofs[b])] += v;
                    }
                }
            }
        }
    }

    /* 2. Active non-ghost shear edge energy V_e * c_eff * gamma_e^2 (rank-1 PSD) */
    for (int fam = 0; fam < 3; ++fam) {
        if (ws.plane_stress_2d && fam != kEdgeXy) continue;
        const uint8_t p = (fam == kEdgeYz) ? 1u : 0u;
        const uint8_t q = (fam == kEdgeXy) ? 1u : 2u;
        const double inv_dq = (q == 0u) ? ws.inv_dx : ((q == 1u) ? ws.inv_dy : ws.inv_dz);
        const double inv_dp = (p == 0u) ? ws.inv_dx : ((p == 1u) ? ws.inv_dy : ws.inv_dz);
        for (const auto &e : ws.h_edges[fam]) {
            if (e.kind == kEdgeAir || e.kind == kEdgeGhostQ || e.kind == kEdgeGhostP ||
                e.kind == kEdgeCornerBothFree || e.c_eff <= 0.0 || e.volume <= 0.0) {
                continue;
            }
            int32_t cdofs[4];
            double ew[4];
            int cnt = 0;
            auto push_e = [&](int32_t fd, double w) {
                if (fd < 0) return;
                const int32_t cd = fine_to_coarse[fd];
                if (cd < 0) return;
                cdofs[cnt] = cd;
                ew[cnt] = w;
                cnt++;
            };

            if (e.kind == kEdgeInterior || e.kind == kEdgeDirichletP) {
                if (e.f_p_m >= 0 && e.f_p_p >= 0) {
                    push_e(face_dof(p, e.f_p_m), -inv_dq);
                    push_e(face_dof(p, e.f_p_p), +inv_dq);
                } else if (e.f_p_m >= 0) {
                    push_e(face_dof(p, e.f_p_m), -2.0 * inv_dq);
                } else if (e.f_p_p >= 0) {
                    push_e(face_dof(p, e.f_p_p), +2.0 * inv_dq);
                }
            } else if (e.kind == kEdgeDirichletQ || e.kind == kEdgeCornerBothDirichlet) {
                if (e.f_p_m >= 0) push_e(face_dof(p, e.f_p_m), -2.0 * inv_dq);
                else if (e.f_p_p >= 0) push_e(face_dof(p, e.f_p_p), +2.0 * inv_dq);
            }

            if (e.kind == kEdgeInterior || e.kind == kEdgeDirichletQ) {
                if (e.f_q_m >= 0 && e.f_q_p >= 0) {
                    push_e(face_dof(q, e.f_q_m), -inv_dp);
                    push_e(face_dof(q, e.f_q_p), +inv_dp);
                } else if (e.f_q_m >= 0) {
                    push_e(face_dof(q, e.f_q_m), -2.0 * inv_dp);
                } else if (e.f_q_p >= 0) {
                    push_e(face_dof(q, e.f_q_p), +2.0 * inv_dp);
                }
            } else if (e.kind == kEdgeDirichletP || e.kind == kEdgeCornerBothDirichlet) {
                if (e.f_q_m >= 0) push_e(face_dof(q, e.f_q_m), -2.0 * inv_dp);
                else if (e.f_q_p >= 0) push_e(face_dof(q, e.f_q_p), +2.0 * inv_dp);
            }

            const double scale = e.c_eff * e.volume;
            for (int a = 0; a < cnt; ++a) {
                auto &row_a = rows[static_cast<uint32_t>(cdofs[a])];
                for (int b = 0; b < cnt; ++b) {
                    row_a[static_cast<uint32_t>(cdofs[b])] += scale * ew[a] * ew[b];
                }
            }
        }
    }
    return rows;
}

/* Host helper: compute (power_iter_est, gershgorin_upper_bound) for lambda_max(D^-1 A) on coarse CSR */
static std::pair<double, double> estimate_csr_lambda_max(
    uint32_t n,
    const std::vector<int32_t> &row_ptr,
    const std::vector<int32_t> &col_idx,
    const std::vector<double> &vals,
    const std::vector<double> &diag_inv)
{
    double gersh_ub = 0.0;
    std::vector<double> sqrt_dinv(n, 0.0);
    for (uint32_t r = 0; r < n; ++r) {
        if (diag_inv[r] <= 0.0) continue;
        sqrt_dinv[r] = std::sqrt(diag_inv[r]);
        double abs_sum = 0.0;
        for (int32_t k = row_ptr[r]; k < row_ptr[r + 1u]; ++k) {
            abs_sum += std::fabs(vals[k]);
        }
        gersh_ub = std::max(gersh_ub, abs_sum * diag_inv[r]);
    }

    std::vector<double> v(n, 0.0), w(n, 0.0), z(n, 0.0);
    double vnorm2 = 0.0;
    for (uint32_t i = 0; i < n; ++i) {
        if (diag_inv[i] <= 0.0) continue;
        const double s = std::sin(12.9898 * static_cast<double>(i + 1u) + 78.233) * 43758.5453;
        const double frac = s - std::floor(s);
        const double alt = ((i & 1u) != 0u) ? 1.0 : -1.0;
        v[i] = 0.65 * alt + 0.35 * (2.0 * frac - 1.0);
        vnorm2 += v[i] * v[i];
    }
    double pow_est = 0.0;
    if (vnorm2 > 1.0e-30) {
        const double inv0 = 1.0 / std::sqrt(vnorm2);
        for (uint32_t i = 0; i < n; ++i) v[i] *= inv0;
        for (int it = 0; it < 20; ++it) {
            for (uint32_t i = 0; i < n; ++i) w[i] = sqrt_dinv[i] * v[i];
            double rq = 0.0, zn2 = 0.0;
            for (uint32_t r = 0; r < n; ++r) {
                double sum = 0.0;
                for (int32_t k = row_ptr[r]; k < row_ptr[r + 1u]; ++k) {
                    sum += vals[k] * w[col_idx[k]];
                }
                z[r] = sqrt_dinv[r] * sum;
                rq += v[r] * z[r];
                zn2 += z[r] * z[r];
            }
            const double zn = std::sqrt(std::max(zn2, 0.0));
            pow_est = std::max(pow_est, std::max(rq, zn));
            if (zn <= 1.0e-30) break;
            const double inv_z = 1.0 / zn;
            for (uint32_t i = 0; i < n; ++i) v[i] = z[i] * inv_z;
        }
    }
    return {pow_est, gersh_ub};
}

/* Exact host diagonal of stiffness matrix K_h for GMG & preconditioner scaling */
static std::vector<double> compute_exact_stiffness_diagonal(const ElastodynamicsDeviceWorkspace &ws) {
    std::vector<double> diag(ws.n_dof, 0.0);
    const uint32_t nx = ws.nx, ny = ws.ny, nz = ws.nz;

    auto fx_dof = [&](uint32_t ix, uint32_t iy, uint32_t iz) -> int32_t {
        return ws.h_faces_x[(static_cast<uint64_t>(iz) * ny + iy) * ws.fx_nx + ix].dof_idx;
    };
    auto fy_dof = [&](uint32_t ix, uint32_t iy, uint32_t iz) -> int32_t {
        return ws.h_faces_y[(static_cast<uint64_t>(iz) * ws.fy_ny + iy) * nx + ix].dof_idx;
    };
    auto fz_dof = [&](uint32_t ix, uint32_t iy, uint32_t iz) -> int32_t {
        return ws.h_faces_z[(static_cast<uint64_t>(iz) * ny + iy) * nx + ix].dof_idx;
    };
    auto face_dof = [&](uint8_t axis, int32_t f) -> int32_t {
        if (f < 0) return -1;
        if (axis == 0u) return ws.h_faces_x[f].dof_idx;
        if (axis == 1u) return ws.h_faces_y[f].dof_idx;
        return ws.h_faces_z[f].dof_idx;
    };

    for (uint32_t iz = 0; iz < nz; ++iz) {
        const uint32_t izp = ws.periodic[2] ? ((iz + 1u) % nz) : (iz + 1u);
        for (uint32_t iy = 0; iy < ny; ++iy) {
            const uint32_t iyp = ws.periodic[1] ? ((iy + 1u) % ny) : (iy + 1u);
            for (uint32_t ix = 0; ix < nx; ++ix) {
                const uint64_t c = (static_cast<uint64_t>(iz) * ny + iy) * nx + ix;
                const uint16_t mid = ws.h_material_id_mask[c];
                if (mid == 0u) continue;
                const auto &m = ws.h_materials[mid];
                const uint32_t ixp = ws.periodic[0] ? ((ix + 1u) % nx) : (ix + 1u);

                const double c00 = ws.plane_stress_2d ? m.ps2d_c_in_eff[0][0] : m.c_voigt[0][0];
                const double c11 = ws.plane_stress_2d ? m.ps2d_c_in_eff[1][1] : m.c_voigt[1][1];
                const double c22 = ws.plane_stress_2d ? 0.0 : m.c_voigt[2][2];

                const int32_t dxm = fx_dof(ix, iy, iz), dxp = fx_dof(ixp, iy, iz);
                if (dxm >= 0) diag[dxm] += ws.vc * c00 * ws.inv_dx * ws.inv_dx;
                if (dxp >= 0 && dxp != dxm) diag[dxp] += ws.vc * c00 * ws.inv_dx * ws.inv_dx;

                const int32_t dym = fy_dof(ix, iy, iz), dyp = fy_dof(ix, iyp, iz);
                if (dym >= 0) diag[dym] += ws.vc * c11 * ws.inv_dy * ws.inv_dy;
                if (dyp >= 0 && dyp != dym) diag[dyp] += ws.vc * c11 * ws.inv_dy * ws.inv_dy;

                if (!ws.plane_stress_2d) {
                    const int32_t dzm = fz_dof(ix, iy, iz), dzp = fz_dof(ix, iy, izp);
                    if (dzm >= 0) diag[dzm] += ws.vc * c22 * ws.inv_dz * ws.inv_dz;
                    if (dzp >= 0 && dzp != dzm) diag[dzp] += ws.vc * c22 * ws.inv_dz * ws.inv_dz;
                }
            }
        }
    }

    for (int fam = 0; fam < 3; ++fam) {
        if (ws.plane_stress_2d && fam != kEdgeXy) continue;
        const uint8_t p = (fam == kEdgeYz) ? 1u : 0u;
        const uint8_t q = (fam == kEdgeXy) ? 1u : 2u;
        const double inv_dq = (q == 0u) ? ws.inv_dx : ((q == 1u) ? ws.inv_dy : ws.inv_dz);
        const double inv_dp = (p == 0u) ? ws.inv_dx : ((p == 1u) ? ws.inv_dy : ws.inv_dz);
        for (const auto &e : ws.h_edges[fam]) {
            if (e.kind == kEdgeAir || e.kind == kEdgeGhostQ || e.kind == kEdgeGhostP ||
                e.kind == kEdgeCornerBothFree || e.c_eff <= 0.0 || e.volume <= 0.0) {
                continue;
            }
            const double w1_fac = (e.kind == kEdgeDirichletQ || e.kind == kEdgeCornerBothDirichlet) ? 4.0 : 1.0;
            const double w2_fac = (e.kind == kEdgeDirichletP || e.kind == kEdgeCornerBothDirichlet) ? 4.0 : 1.0;
            const double k1 = e.c_eff * e.volume * w1_fac * inv_dq * inv_dq;
            const double k2 = e.c_eff * e.volume * w2_fac * inv_dp * inv_dp;
            const int32_t dpm = face_dof(p, e.f_p_m), dpp = face_dof(p, e.f_p_p);
            const int32_t dqm = face_dof(q, e.f_q_m), dqp = face_dof(q, e.f_q_p);
            if (dpm >= 0) diag[dpm] += k1;
            if (dpp >= 0 && dpp != dpm) diag[dpp] += k1;
            if (dqm >= 0) diag[dqm] += k2;
            if (dqp >= 0 && dqp != dqm) diag[dqp] += k2;
        }
    }
    return diag;
}

/* ── Spectral 2D-FFT + Batched Z-Thomas Preconditioner Kernels ── */

__global__ void spectral_pack_dof_to_real_kernel(
    const uint8_t *__restrict__ dof_axis,
    const int32_t *__restrict__ dof_face_idx,
    const double *__restrict__ r_dof,
    uint32_t n_dof,
    uint32_t nx, uint32_t ny, uint32_t nz_slice,
    uint32_t fx_nx, uint32_t fy_ny,
    double *__restrict__ d_real_xy)
{
    const uint32_t d = blockIdx.x * blockDim.x + threadIdx.x;
    if (d >= n_dof) return;
    const uint8_t ax = dof_axis[d];
    const uint32_t u = static_cast<uint32_t>(dof_face_idx[d]);
    uint32_t ix = 0, iy = 0, iz = 0;
    if (ax == 0u) {
        ix = u % fx_nx; uint32_t rem = u / fx_nx; iy = rem % ny; iz = rem / ny;
    } else if (ax == 1u) {
        ix = u % nx; uint32_t rem = u / nx; iy = rem % fy_ny; iz = rem / fy_ny;
    } else {
        ix = u % nx; uint32_t rem = u / nx; iy = rem % ny; iz = rem / ny;
    }
    if (ix < nx && iy < ny && iz < nz_slice) {
        const uint64_t slice = static_cast<uint64_t>(ax) * nz_slice + iz;
        const uint64_t idx = (slice * ny + iy) * nx + ix;
        d_real_xy[idx] = r_dof[d];
    }
}

__global__ void spectral_unpack_real_to_dof_kernel(
    const uint8_t *__restrict__ dof_axis,
    const int32_t *__restrict__ dof_face_idx,
    const double *__restrict__ d_real_xy,
    uint32_t n_dof,
    uint32_t nx, uint32_t ny, uint32_t nz_slice,
    uint32_t fx_nx, uint32_t fy_ny,
    double inv_nxy,
    double *__restrict__ z_dof)
{
    const uint32_t d = blockIdx.x * blockDim.x + threadIdx.x;
    if (d >= n_dof) return;
    const uint8_t ax = dof_axis[d];
    const uint32_t u = static_cast<uint32_t>(dof_face_idx[d]);
    uint32_t ix = 0, iy = 0, iz = 0;
    if (ax == 0u) {
        ix = u % fx_nx; uint32_t rem = u / fx_nx; iy = rem % ny; iz = rem / ny;
    } else if (ax == 1u) {
        ix = u % nx; uint32_t rem = u / nx; iy = rem % fy_ny; iz = rem / fy_ny;
    } else {
        ix = u % nx; uint32_t rem = u / nx; iy = rem % ny; iz = rem / ny;
    }
    if (ix < nx && iy < ny && iz < nz_slice) {
        const uint64_t slice = static_cast<uint64_t>(ax) * nz_slice + iz;
        const uint64_t idx = (slice * ny + iy) * nx + ix;
        z_dof[d] = inv_nxy * d_real_xy[idx];
    } else {
        z_dof[d] = 0.0;
    }
}

/* Batched Hermitian-SPD Z-Thomas / Cyclic-Z-Thomas solve in (kx, ky, z) Fourier space!
 * Uses real-symmetric SPD tridiagonal operator per (ax, kx, ky) applied identically to
 * real and imaginary parts -> provably strictly SPD in physical space after inverse FFT! */
__global__ void spectral_z_thomas_solve_kernel(
    cufftDoubleComplex *__restrict__ freq_xy,
    uint32_t nx, uint32_t ny, uint32_t nz_cell, uint32_t nz_slice,
    uint32_t nx_half,
    bool periodic_z,
    double inv_dx, double inv_dy, double inv_dz, double vc,
    double c11_ref, double c44_ref,
    double *__restrict__ scratch_cprime,
    double *__restrict__ scratch_y_re,
    double *__restrict__ scratch_y_im,
    double *__restrict__ scratch_q)
{
    const uint32_t mode_xy = blockIdx.x * blockDim.x + threadIdx.x;
    const uint32_t n_modes_xy = nx_half * ny;
    const uint32_t ax = blockIdx.y; /* 0, 1, 2 */
    if (mode_xy >= n_modes_xy || ax >= 3u) return;

    const uint32_t kx = mode_xy % nx_half;
    const uint32_t ky = mode_xy / nx_half;
    const uint32_t nz_active = (ax == 2u) ? nz_slice : nz_cell;
    if (nz_active == 0u) return;

    const double sx = sin(kPi * static_cast<double>(kx) / static_cast<double>(nx));
    const double sy = sin(kPi * static_cast<double>(ky) / static_cast<double>(ny));
    const double kx2 = 4.0 * sx * sx * inv_dx * inv_dx;
    const double ky2 = 4.0 * sy * sy * inv_dy * inv_dy;

    double s_inplane = 0.0;
    double k_z = 0.0;
    if (ax == 0u) {
        s_inplane = vc * (c11_ref * kx2 + c44_ref * ky2);
        k_z = vc * c44_ref * inv_dz * inv_dz;
    } else if (ax == 1u) {
        s_inplane = vc * (c44_ref * kx2 + c11_ref * ky2);
        k_z = vc * c44_ref * inv_dz * inv_dz;
    } else {
        s_inplane = vc * c44_ref * (kx2 + ky2);
        k_z = vc * c11_ref * inv_dz * inv_dz;
    }

    const double k_scale = vc * c11_ref * fmax(inv_dx * inv_dx, fmax(inv_dy * inv_dy, inv_dz * inv_dz));
    const double reg = (kx == 0u && ky == 0u) ? (1.0e-8 * k_scale) : 0.0;

    const uint64_t col_id = static_cast<uint64_t>(ax) * n_modes_xy + mode_xy;
    const uint64_t off = col_id * nz_slice;
    double *cp = scratch_cprime + off;
    double *yr = scratch_y_re + off;
    double *yi = scratch_y_im + off;
    double *qv = scratch_q + off;

    auto freq_idx = [&](uint32_t iz) -> uint64_t {
        const uint64_t slice = static_cast<uint64_t>(ax) * nz_slice + iz;
        return (slice * ny + ky) * nx_half + kx;
    };

    if (nz_active == 1u) {
        const double d = fmax(s_inplane + reg, 1.0e-30 * k_scale);
        const uint64_t idx = freq_idx(0u);
        freq_xy[idx].x /= d;
        freq_xy[idx].y /= d;
        return;
    }

    if (!periodic_z || nz_active <= 2u) {
        /* Standard symmetric tridiagonal Thomas along z (Neumann ends: 1*k_z, interior: 2*k_z) */
        const double b0 = s_inplane + k_z + reg;
        const double c0 = -k_z;
        const cufftDoubleComplex r0 = freq_xy[freq_idx(0u)];
        cp[0] = c0 / b0;
        yr[0] = r0.x / b0;
        yi[0] = r0.y / b0;
        for (uint32_t iz = 1u; iz < nz_active; ++iz) {
            const double a = -k_z;
            const double b = s_inplane + ((iz + 1u == nz_active) ? k_z : (2.0 * k_z)) + reg;
            const double c = (iz + 1u == nz_active) ? 0.0 : (-k_z);
            const double denom = b - a * cp[iz - 1u];
            const cufftDoubleComplex ri = freq_xy[freq_idx(iz)];
            cp[iz] = c / denom;
            yr[iz] = (ri.x - a * yr[iz - 1u]) / denom;
            yi[iz] = (ri.y - a * yi[iz - 1u]) / denom;
        }
        for (int32_t iz = static_cast<int32_t>(nz_active) - 2; iz >= 0; --iz) {
            yr[iz] -= cp[iz] * yr[iz + 1];
            yi[iz] -= cp[iz] * yi[iz + 1];
        }
        for (uint32_t iz = 0u; iz < nz_active; ++iz) {
            const uint64_t idx = freq_idx(iz);
            freq_xy[idx].x = yr[iz];
            freq_xy[idx].y = yi[iz];
        }
    } else {
        /* Cyclic symmetric tridiagonal along z via Sherman-Morrison!
         * Matrix has diagonal b_base = s_inplane + 2*k_z + reg, off-diag -k_z, corners -k_z.
         * Shift b0 -= gamma, b_{N-1} -= k_z^2 / gamma with gamma = -b_base * 0.5 (strictly SPD!) */
        const double b_base = s_inplane + 2.0 * k_z + reg;
        const double gamma = -0.5 * b_base;
        const double a_wrap = -k_z;
        const double b0_mod = b_base - gamma;
        const double bn_mod = b_base - (a_wrap * a_wrap) / gamma;

        /* Factor modified tridiagonal and solve for RHS (yr, yi) and u-vector (qv) simultaneously */
        const cufftDoubleComplex r0 = freq_xy[freq_idx(0u)];
        cp[0] = (-k_z) / b0_mod;
        yr[0] = r0.x / b0_mod;
        yi[0] = r0.y / b0_mod;
        qv[0] = gamma / b0_mod;
        for (uint32_t iz = 1u; iz < nz_active; ++iz) {
            const double a = -k_z;
            const double b = (iz + 1u == nz_active) ? bn_mod : b_base;
            const double c = (iz + 1u == nz_active) ? 0.0 : (-k_z);
            const double denom = b - a * cp[iz - 1u];
            const cufftDoubleComplex ri = freq_xy[freq_idx(iz)];
            const double ui = (iz + 1u == nz_active) ? a_wrap : 0.0;
            cp[iz] = c / denom;
            yr[iz] = (ri.x - a * yr[iz - 1u]) / denom;
            yi[iz] = (ri.y - a * yi[iz - 1u]) / denom;
            qv[iz] = (ui - a * qv[iz - 1u]) / denom;
        }
        for (int32_t iz = static_cast<int32_t>(nz_active) - 2; iz >= 0; --iz) {
            yr[iz] -= cp[iz] * yr[iz + 1];
            yi[iz] -= cp[iz] * yi[iz + 1];
            qv[iz] -= cp[iz] * qv[iz + 1];
        }
        const double v0 = 1.0, vn = a_wrap / gamma;
        const double denom_sm = 1.0 + v0 * qv[0] + vn * qv[nz_active - 1u];
        const double fac_r = (v0 * yr[0] + vn * yr[nz_active - 1u]) / denom_sm;
        const double fac_i = (v0 * yi[0] + vn * yi[nz_active - 1u]) / denom_sm;
        for (uint32_t iz = 0u; iz < nz_active; ++iz) {
            const uint64_t idx = freq_idx(iz);
            freq_xy[idx].x = yr[iz] - fac_r * qv[iz];
            freq_xy[idx].y = yi[iz] - fac_i * qv[iz];
        }
    }
}

/* Recursive coarse-level V-cycle on Galerkin CSR hierarchy A_l = P_{l-1}^T A_{l-1} P_{l-1}:
 *   - Base (coarsest level L): 8 symmetric damped-Jacobi sweeps with omega_L * lambda_max <= 1.0 -> strictly SPD B_L.
 *   - Intermediate level l: pre-smooth (omega_l D_l^-1) -> residual r_l = b_l - A_l x_l -> restrict b_{l+1} = P_l^T r_l
 *     -> recursive V-cycle(l+1) -> prolongate x_l += P_l x_{l+1} -> symmetric post-smooth (omega_l D_l^-1).
 *   Operator identity:
 *     B_l = S_l (2I - A_l S_l) + (I - S_l A_l) P_l B_{l+1} P_l^T (I - A_l S_l)
 *   Strictly symmetric SPD for all l because omega_l * lambda_max(D_l^-1 A_l) < 2 and B_{l+1} > 0! */
static void apply_gmg_coarse_vcycle(
    FdmGeometricMgSolver &gmg,
    size_t li,
    cudaStream_t stream)
{
    auto &lvl = gmg.levels[li];
    if (lvl.n_dof == 0u) return;
    const uint32_t threads = 256u;
    const uint32_t blocks = (lvl.n_dof + threads - 1u) / threads;

    /* Pre-smooth from x = 0: x = omega_l * D_l^-1 * b */
    gmg_diag_scale_kernel<<<blocks, threads, 0, stream>>>(
        lvl.d_diag_inv, lvl.d_b, lvl.omega, lvl.n_dof, lvl.d_x);

    if (li + 1u == gmg.levels.size()) {
        /* Coarsest level: 7 additional symmetric damped-Jacobi sweeps (total 8 sweeps -> SPD polynomial B_L) */
        constexpr int kExtraSweeps = 7;
        for (int s = 0; s < kExtraSweeps; ++s) {
            gmg_csr_spmv_kernel<<<blocks, threads, 0, stream>>>(
                lvl.d_row_ptr, lvl.d_col_idx, lvl.d_vals, lvl.d_x, lvl.n_dof, lvl.d_tmp);
            gmg_residual_sub_kernel<<<blocks, threads, 0, stream>>>(
                lvl.d_b, lvl.d_tmp, lvl.n_dof, lvl.d_r);
            gmg_diag_post_smooth_kernel<<<blocks, threads, 0, stream>>>(
                lvl.d_diag_inv, lvl.d_r, lvl.omega, lvl.n_dof, lvl.d_x);
        }
        return;
    }

    /* Compute coarse residual r_l = b_l - A_l x_l */
    gmg_csr_spmv_kernel<<<blocks, threads, 0, stream>>>(
        lvl.d_row_ptr, lvl.d_col_idx, lvl.d_vals, lvl.d_x, lvl.n_dof, lvl.d_tmp);
    gmg_residual_sub_kernel<<<blocks, threads, 0, stream>>>(
        lvl.d_b, lvl.d_tmp, lvl.n_dof, lvl.d_r);

    /* Restrict to child level: b_{l+1} = P_l^T r_l */
    auto &child = gmg.levels[li + 1u];
    cudaMemsetAsync(child.d_b, 0, child.n_dof * sizeof(double), stream);
    gmg_restrict_add_kernel<<<blocks, threads, 0, stream>>>(
        child.d_fine_to_coarse, lvl.d_r, lvl.n_dof, child.d_b);

    /* Recursive coarse V-cycle solve: child.d_x = B_{l+1} child.d_b */
    apply_gmg_coarse_vcycle(gmg, li + 1u, stream);

    /* Prolongate & add: x_l += P_l x_{l+1} */
    gmg_prolong_add_vec_kernel<<<blocks, threads, 0, stream>>>(
        child.d_fine_to_coarse, child.d_x, lvl.n_dof, lvl.d_x);

    /* Symmetric post-smoothing: x_l += omega_l * D_l^-1 * (b_l - A_l x_l) */
    gmg_csr_spmv_kernel<<<blocks, threads, 0, stream>>>(
        lvl.d_row_ptr, lvl.d_col_idx, lvl.d_vals, lvl.d_x, lvl.n_dof, lvl.d_tmp);
    gmg_residual_sub_kernel<<<blocks, threads, 0, stream>>>(
        lvl.d_b, lvl.d_tmp, lvl.n_dof, lvl.d_r);
    gmg_diag_post_smooth_kernel<<<blocks, threads, 0, stream>>>(
        lvl.d_diag_inv, lvl.d_r, lvl.omega, lvl.n_dof, lvl.d_x);
}

/* Shared helper: apply genuine symmetric multi-level Geometric Multigrid V-cycle
 * preconditioner z = B_0 r with guaranteed-SPD per-level damping omega_l:
 *   B_0 = S_0(2I - K_h S_0) + (I - S_0 K_h) P_0 B_1 P_0^T (I - K_h S_0),
 *   projected orthogonal to the multi-component RBM nullspace. */
static bool apply_gmg_preconditioner(
    Context &ctx,
    const double *d_r,
    double *d_z,
    cudaStream_t stream)
{
    auto *ws = ctx.elasto_ws;
    auto &gmg = ws->gmg;
    const uint32_t threads = 256u;
    const uint32_t blocks = (gmg.n_dof + threads - 1u) / threads;

    /* 1. Pre-smoothing on fine level with guaranteed-SPD omega_fine */
    gmg_diag_scale_kernel<<<blocks, threads, 0, stream>>>(
        gmg.d_diag_inv, d_r, gmg.omega_fine, gmg.n_dof, d_z);

    /* 2. Recursive multi-level Galerkin V-cycle correction on exact fine residual r_1 = r - K_h z_1 */
    if (!gmg.levels.empty()) {
        if (!elasto_apply_stiffness_matvec(ctx, d_z, gmg.d_vtmp, stream)) return false;
        gmg_residual_sub_kernel<<<blocks, threads, 0, stream>>>(d_r, gmg.d_vtmp, gmg.n_dof, gmg.d_vtmp);

        auto &l0 = gmg.levels[0];
        cudaMemsetAsync(l0.d_b, 0, l0.n_dof * sizeof(double), stream);
        gmg_restrict_add_kernel<<<blocks, threads, 0, stream>>>(
            l0.d_fine_to_coarse, gmg.d_vtmp, gmg.n_dof, l0.d_b);

        apply_gmg_coarse_vcycle(gmg, 0u, stream);

        gmg_prolong_add_vec_kernel<<<blocks, threads, 0, stream>>>(
            l0.d_fine_to_coarse, l0.d_x, gmg.n_dof, d_z);

        /* 3. Symmetric post-smoothing on exact updated residual r_2 = r - K_h z_2 */
        if (!elasto_apply_stiffness_matvec(ctx, d_z, gmg.d_vtmp, stream)) return false;
        gmg_residual_sub_kernel<<<blocks, threads, 0, stream>>>(d_r, gmg.d_vtmp, gmg.n_dof, gmg.d_vtmp);
        gmg_diag_post_smooth_kernel<<<blocks, threads, 0, stream>>>(
            gmg.d_diag_inv, gmg.d_vtmp, gmg.omega_fine, gmg.n_dof, d_z);
    }

    /* 4. Project z orthogonal to multi-component RBM nullspace */
    return elasto_rbm_finish_preconditioner(ctx, d_r, d_z, stream);
}

/* Shared helper: apply Spectral 2D-FFT + Z-Thomas SPD preconditioner z = M_spec^-1 r */
static bool apply_spectral_preconditioner(
    Context &ctx,
    const double *d_r,
    double *d_z,
    cudaStream_t stream)
{
    auto *ws = ctx.elasto_ws;
    auto &sp = ws->spectral_pcg;
    const uint32_t nz_slice = std::max(ws->nz, ws->fz_nz);
    const uint64_t real_total = static_cast<uint64_t>(3u) * nz_slice * sp.ny * sp.nx;
    const uint32_t threads = 256u;
    const uint32_t d_blocks = (sp.n_dof + threads - 1u) / threads;

    /* 1. Pack DOF vector into 3 * nz_slice * ny * nx real slab */
    cudaMemsetAsync(sp.d_real_xy, 0, real_total * sizeof(double), stream);
    spectral_pack_dof_to_real_kernel<<<d_blocks, threads, 0, stream>>>(
        ws->d_dof_axis, ws->d_dof_face_idx, d_r, sp.n_dof,
        sp.nx, sp.ny, nz_slice, ws->fx_nx, ws->fy_ny, sp.d_real_xy);

    /* 2. Forward batched 2D R2C FFT */
    cufftResult cr = cufftSetStream(sp.fft_r2c, stream);
    if (cr != CUFFT_SUCCESS) { set_iter_cufft_error(ctx, "set_stream_r2c", cr); return false; }
    cr = cufftExecD2Z(sp.fft_r2c, sp.d_real_xy, sp.d_freq_xy);
    if (cr != CUFFT_SUCCESS) { set_iter_cufft_error(ctx, "exec_d2z", cr); return false; }

    /* 3. Batched Hermitian-SPD Z-Thomas / Cyclic-Z-Thomas solve */
    const uint32_t n_modes_xy = sp.nx_half * sp.ny;
    const dim3 z_grd((n_modes_xy + threads - 1u) / threads, 3u, 1u);
    double *sc_cp = reinterpret_cast<double *>(sp.d_block_dl);
    double *sc_yr = reinterpret_cast<double *>(sp.d_block_dd);
    double *sc_yi = reinterpret_cast<double *>(sp.d_block_du);
    double *sc_q  = reinterpret_cast<double *>(sp.d_block_rhs);
    spectral_z_thomas_solve_kernel<<<z_grd, threads, 0, stream>>>(
        sp.d_freq_xy, sp.nx, sp.ny, ws->nz, nz_slice, sp.nx_half,
        ws->periodic[2] != 0u,
        ws->inv_dx, ws->inv_dy, ws->inv_dz, ws->vc,
        sp.c11_ref, sp.c44_ref,
        sc_cp, sc_yr, sc_yi, sc_q);

    /* 4. Inverse batched 2D C2R FFT */
    cr = cufftSetStream(sp.fft_c2r, stream);
    if (cr != CUFFT_SUCCESS) { set_iter_cufft_error(ctx, "set_stream_c2r", cr); return false; }
    cr = cufftExecZ2D(sp.fft_c2r, sp.d_freq_xy, sp.d_real_xy);
    if (cr != CUFFT_SUCCESS) { set_iter_cufft_error(ctx, "exec_z2d", cr); return false; }

    /* 5. Unpack with 1/(nx*ny) FFT scaling & project orthogonal to RBM nullspace */
    const double inv_nxy = 1.0 / static_cast<double>(static_cast<uint64_t>(sp.nx) * sp.ny);
    spectral_unpack_real_to_dof_kernel<<<d_blocks, threads, 0, stream>>>(
        ws->d_dof_axis, ws->d_dof_face_idx, sp.d_real_xy, sp.n_dof,
        sp.nx, sp.ny, nz_slice, ws->fx_nx, ws->fy_ny, inv_nxy, d_z);

    return elasto_rbm_finish_preconditioner(ctx, d_r, d_z, stream);
}

/* Shared GPU RBM-Projected PCG Driver for both GeometricMG and SpectralZThomasPCG */
template <typename PrecondFn>
static bool run_rbm_projected_pcg(
    Context &ctx,
    const double *d_m_mech,
    double time_s,
    double *d_b,
    double *d_x,
    double *d_r,
    double *d_z,
    double *d_p,
    double *d_ap,
    double *d_reduce,
    PrecondFn &&apply_precond,
    cudaStream_t stream)
{
    auto *ws = ctx.elasto_ws;
    const uint32_t n_dof = ws->n_dof;
    if (n_dof == 0u) return true;
    const uint32_t threads = 256u;
    const uint32_t blocks = (n_dof + threads - 1u) / threads;

    /* Keep the physical, Fredholm-checked load for the final equilibrium certificate. */
    if (!elasto_assemble_quasistatic_rhs(ctx, d_m_mech, time_s, d_b, stream)) return false;

    /* Compute ||b|| */
    cudaMemsetAsync(d_reduce, 0, 4u * sizeof(double), stream);
    iter_dot_reduce_kernel<<<blocks, threads, 0, stream>>>(d_b, d_b, n_dof, &d_reduce[0]);
    double b_norm2 = 0.0;
    cudaError_t err = fullmag_fdm_receipt_cuda_memcpy_async(
        ctx, &b_norm2, &d_reduce[0], sizeof(double), cudaMemcpyDeviceToHost, stream);
    if (err != cudaSuccess) { set_iter_cuda_error(ctx, "bnorm.d2h", err); return false; }
    if (stream != nullptr) cudaStreamSynchronize(stream); else cudaDeviceSynchronize();
    fullmag_fdm_record_control_scalar_d2h(ctx, sizeof(double));
    fullmag_fdm_record_control_scalar_host_sync(ctx);

    const double b_norm = std::sqrt(std::max(b_norm2, 0.0));
    cudaMemsetAsync(d_x, 0, n_dof * sizeof(double), stream);

    if (b_norm > 1.0e-300) {
        /* r0 = b, z0 = M^-1 r0, p0 = z0 */
        iter_copy_kernel<<<blocks, threads, 0, stream>>>(d_b, n_dof, d_r);
        if (!apply_precond(d_r, d_z)) return false;
        iter_copy_kernel<<<blocks, threads, 0, stream>>>(d_z, n_dof, d_p);

        cudaMemsetAsync(&d_reduce[0], 0, sizeof(double), stream);
        iter_dot_reduce_kernel<<<blocks, threads, 0, stream>>>(d_r, d_z, n_dof, &d_reduce[0]);
        double rz_dot = 0.0;
        err = fullmag_fdm_receipt_cuda_memcpy_async(
            ctx, &rz_dot, &d_reduce[0], sizeof(double), cudaMemcpyDeviceToHost, stream);
        if (err != cudaSuccess) { set_iter_cuda_error(ctx, "rz0.d2h", err); return false; }
        if (stream != nullptr) cudaStreamSynchronize(stream); else cudaDeviceSynchronize();
        fullmag_fdm_record_control_scalar_d2h(ctx, sizeof(double));
        fullmag_fdm_record_control_scalar_host_sync(ctx);

        const uint32_t max_it = std::max<uint32_t>(ws->elastic_max_iter, 200u);
        const double rtol = std::min(ws->elastic_rtol, 1.0e-12);
        double rel_res = 1.0;

        for (uint32_t it = 1u; it <= max_it; ++it) {
            if (!elasto_apply_stiffness_matvec(ctx, d_p, d_ap, stream)) return false;
            if (!elasto_rbm_project_dof_vector(ctx, d_ap, stream)) return false;

            cudaMemsetAsync(&d_reduce[0], 0, sizeof(double), stream);
            iter_dot_reduce_kernel<<<blocks, threads, 0, stream>>>(d_p, d_ap, n_dof, &d_reduce[0]);
            double p_ap = 0.0;
            err = fullmag_fdm_receipt_cuda_memcpy_async(
                ctx, &p_ap, &d_reduce[0], sizeof(double), cudaMemcpyDeviceToHost, stream);
            if (err != cudaSuccess) { set_iter_cuda_error(ctx, "pap.d2h", err); return false; }
            if (stream != nullptr) cudaStreamSynchronize(stream); else cudaDeviceSynchronize();
            fullmag_fdm_record_control_scalar_d2h(ctx, sizeof(double));
            fullmag_fdm_record_control_scalar_host_sync(ctx);

            if (p_ap <= 1.0e-300) break;
            const double alpha_cg = rz_dot / p_ap;

            cudaMemsetAsync(&d_reduce[1], 0, sizeof(double), stream);
            iter_axpy_r_update_kernel<<<blocks, threads, 0, stream>>>(
                d_p, d_ap, n_dof, alpha_cg, d_x, d_r, &d_reduce[1]);
            double r_norm2 = 0.0;
            err = fullmag_fdm_receipt_cuda_memcpy_async(
                ctx, &r_norm2, &d_reduce[1], sizeof(double), cudaMemcpyDeviceToHost, stream);
            if (err != cudaSuccess) { set_iter_cuda_error(ctx, "rnorm.d2h", err); return false; }
            if (stream != nullptr) cudaStreamSynchronize(stream); else cudaDeviceSynchronize();
            fullmag_fdm_record_control_scalar_d2h(ctx, sizeof(double));
            fullmag_fdm_record_control_scalar_host_sync(ctx);

            rel_res = std::sqrt(std::max(r_norm2, 0.0)) / b_norm;
            if (rel_res <= rtol) break;

            if (!apply_precond(d_r, d_z)) return false;
            cudaMemsetAsync(&d_reduce[2], 0, sizeof(double), stream);
            iter_dot_reduce_kernel<<<blocks, threads, 0, stream>>>(d_r, d_z, n_dof, &d_reduce[2]);
            double rz_new = 0.0;
            err = fullmag_fdm_receipt_cuda_memcpy_async(
                ctx, &rz_new, &d_reduce[2], sizeof(double), cudaMemcpyDeviceToHost, stream);
            if (err != cudaSuccess) { set_iter_cuda_error(ctx, "rznew.d2h", err); return false; }
            if (stream != nullptr) cudaStreamSynchronize(stream); else cudaDeviceSynchronize();
            fullmag_fdm_record_control_scalar_d2h(ctx, sizeof(double));
            fullmag_fdm_record_control_scalar_host_sync(ctx);

            const double beta_cg = rz_new / std::max(rz_dot, 1.0e-300);
            rz_dot = rz_new;
            iter_p_update_kernel<<<blocks, threads, 0, stream>>>(d_z, n_dof, beta_cg, d_p);
            if ((it % 50u) == 0u) {
                if (!elasto_rbm_project_dof_vector(ctx, d_x, stream)) return false;
                if (!elasto_rbm_project_dof_vector(ctx, d_p, stream)) return false;
            }
        }
    }

    if (!elasto_rbm_project_dof_vector(ctx, d_x, stream)) return false;
    if (!elasto_apply_stiffness_matvec(ctx, d_x, d_ap, stream)) return false;
    gmg_residual_sub_kernel<<<blocks, threads, 0, stream>>>(d_b, d_ap, n_dof, d_r);
    cudaMemsetAsync(d_reduce, 0, sizeof(double), stream);
    iter_dot_reduce_kernel<<<blocks, threads, 0, stream>>>(d_r, d_r, n_dof, d_reduce);
    double r2 = 0.0;
    err = fullmag_fdm_receipt_cuda_memcpy_async(ctx, &r2, d_reduce, sizeof(r2), cudaMemcpyDeviceToHost, stream);
    if (err == cudaSuccess) err = cudaStreamSynchronize(stream);
    if (err != cudaSuccess) { set_iter_cuda_error(ctx, "equilibrium residual", err); return false; }
    fullmag_fdm_record_control_scalar_d2h(ctx, sizeof(r2));
    fullmag_fdm_record_control_scalar_host_sync(ctx);
    const double measured = b_norm > 0.0 ? std::sqrt(r2) / b_norm : std::sqrt(r2);
    ws->last_residual_norm = measured;
    if (!std::isfinite(b_norm) || !std::isfinite(measured) || measured > ws->elastic_rtol) {
        ctx.last_error = "fdm_gpu_cuda.iter_elastic: physical equilibrium residual exceeds tolerance (" +
                         std::to_string(measured) + ")";
        return false;
    }
    if (!elasto_scatter_dof_to_padded_u(ctx, d_x, stream)) return false;
    const bool saved_kv = ws->has_any_kv;
    ws->has_any_kv = false;
    const bool ok_ghost = elasto_solve_boundary_ghost_shear_fp64(ctx, d_m_mech, time_s, 0.0, false, stream);
    ws->has_any_kv = saved_kv;
    if (!ok_ghost) return false;

    cudaMemsetAsync(ws->v.x, 0, ws->padded_fx_count * sizeof(double), stream);
    cudaMemsetAsync(ws->v.y, 0, ws->padded_fy_count * sizeof(double), stream);
    cudaMemsetAsync(ws->v.z, 0, ws->padded_fz_count * sizeof(double), stream);

    fullmag_fdm_mark_device_operator(ctx, FULLMAG_FDM_OPERATOR_MECH_ITERATIVE_SOLVE);
    return cudaGetLastError() == cudaSuccess;
}

} // namespace

/* ============================================================================
 * 1. Geometric Multigrid PCG (`FdmGeometricMgSolver`)
 * ============================================================================ */

bool elasto_gmg_init(Context &ctx) {
    auto *ws = ctx.elasto_ws;
    if (ws == nullptr || ws->n_dof == 0u) return true;
    elasto_gmg_free(ctx);
    auto &gmg = ws->gmg;
    gmg.n_dof = ws->n_dof;

    const std::vector<double> h_diag = compute_exact_stiffness_diagonal(*ws);
    double fine_max_diag = 0.0;
    for (uint32_t d = 0; d < ws->n_dof; ++d) {
        fine_max_diag = std::max(fine_max_diag, h_diag[d]);
    }
    const double diag_cutoff = std::max(1.0e-30, 1.0e-10 * fine_max_diag);
    std::vector<double> h_diag_inv(ws->n_dof, 0.0);
    for (uint32_t d = 0; d < ws->n_dof; ++d) {
        h_diag_inv[d] = (h_diag[d] > diag_cutoff) ? (1.0 / h_diag[d]) : 0.0;
    }

    auto alloc_f64 = [&](double *&p, size_t cnt, const char *lbl) -> bool {
        const cudaError_t e = context_gpu_workspace_cuda_malloc(
            ctx, reinterpret_cast<void **>(&p), std::max<size_t>(cnt, 1u) * sizeof(double));
        if (e != cudaSuccess) { set_iter_cuda_error(ctx, lbl, e); return false; }
        cudaMemset(p, 0, std::max<size_t>(cnt, 1u) * sizeof(double));
        return true;
    };

    if (!alloc_f64(gmg.d_diag_inv, ws->n_dof, "gmg.diag_inv") ||
        !alloc_f64(gmg.d_r, ws->n_dof, "gmg.r") ||
        !alloc_f64(gmg.d_z, ws->n_dof, "gmg.z") ||
        !alloc_f64(gmg.d_p, ws->n_dof, "gmg.p") ||
        !alloc_f64(gmg.d_ap, ws->n_dof, "gmg.ap") ||
        !alloc_f64(gmg.d_b, ws->n_dof, "gmg.b") ||
        !alloc_f64(gmg.d_x, ws->n_dof, "gmg.x") ||
        !alloc_f64(gmg.d_vtmp, ws->n_dof, "gmg.vtmp") ||
        !alloc_f64(gmg.d_reduce, 4u, "gmg.reduce")) {
        elasto_gmg_free(ctx);
        return false;
    }
    cudaError_t err = fullmag_fdm_receipt_cuda_memcpy(
        ctx, gmg.d_diag_inv, h_diag_inv.data(), ws->n_dof * sizeof(double), cudaMemcpyHostToDevice);
    if (err != cudaSuccess) { set_iter_cuda_error(ctx, "gmg.diag_inv.h2d", err); elasto_gmg_free(ctx); return false; }

    /* Estimate exact fine-level spectral radius lambda_max(D_0^-1 K_h) via 20 GPU power iterations
     * on D_0^-1/2 K_h D_0^-1/2 so omega_fine * lambda_max <= 0.80 < 2.0 (guaranteed SPD for any
     * Poisson ratio nu < 0.5, aspect ratio, or crystal anisotropy!). */
    {
        const uint32_t threads = 256u;
        const uint32_t blocks = (ws->n_dof + threads - 1u) / threads;
        gmg_init_power_vec_kernel<<<blocks, threads>>>(ws->n_dof, gmg.d_p);
        cudaMemset(&gmg.d_reduce[0], 0, sizeof(double));
        iter_dot_reduce_kernel<<<blocks, threads>>>(gmg.d_p, gmg.d_p, ws->n_dof, &gmg.d_reduce[0]);
        double v2 = 0.0;
        err = fullmag_fdm_receipt_cuda_memcpy(ctx, &v2, &gmg.d_reduce[0], sizeof(double), cudaMemcpyDeviceToHost);
        if (err != cudaSuccess) { set_iter_cuda_error(ctx, "gmg.pow0.d2h", err); elasto_gmg_free(ctx); return false; }
        double lambda_fine = 1.0;
        if (v2 > 1.0e-30) {
            gmg_scale_vec_kernel<<<blocks, threads>>>(gmg.d_p, 1.0 / std::sqrt(v2), ws->n_dof, gmg.d_p);
            for (int it = 0; it < 20; ++it) {
                gmg_scale_sqrt_dinv_kernel<<<blocks, threads>>>(gmg.d_diag_inv, gmg.d_p, ws->n_dof, gmg.d_r);
                if (!elasto_apply_stiffness_matvec(ctx, gmg.d_r, gmg.d_ap, nullptr)) {
                    elasto_gmg_free(ctx);
                    return false;
                }
                gmg_scale_sqrt_dinv_kernel<<<blocks, threads>>>(gmg.d_diag_inv, gmg.d_ap, ws->n_dof, gmg.d_z);
                cudaMemset(gmg.d_reduce, 0, 2u * sizeof(double));
                iter_dot_reduce_kernel<<<blocks, threads>>>(gmg.d_p, gmg.d_z, ws->n_dof, &gmg.d_reduce[0]);
                iter_dot_reduce_kernel<<<blocks, threads>>>(gmg.d_z, gmg.d_z, ws->n_dof, &gmg.d_reduce[1]);
                double h_red[2] = {0.0, 0.0};
                err = fullmag_fdm_receipt_cuda_memcpy(ctx, h_red, gmg.d_reduce, 2u * sizeof(double), cudaMemcpyDeviceToHost);
                if (err != cudaSuccess) { set_iter_cuda_error(ctx, "gmg.pow.d2h", err); elasto_gmg_free(ctx); return false; }
                const double zn = std::sqrt(std::max(h_red[1], 0.0));
                lambda_fine = std::max(lambda_fine, std::max(h_red[0], zn));
                if (zn <= 1.0e-30) break;
                gmg_scale_vec_kernel<<<blocks, threads>>>(gmg.d_z, 1.0 / zn, ws->n_dof, gmg.d_p);
            }
        }
        cudaMemset(gmg.d_r, 0, ws->n_dof * sizeof(double));
        cudaMemset(gmg.d_p, 0, ws->n_dof * sizeof(double));
        cudaMemset(gmg.d_ap, 0, ws->n_dof * sizeof(double));
        cudaMemset(gmg.d_z, 0, ws->n_dof * sizeof(double));
        auto zero_f64 = [](double *ptr, uint64_t cnt) {
            if (ptr != nullptr && cnt > 0u) cudaMemset(ptr, 0, static_cast<size_t>(cnt) * sizeof(double));
        };
        zero_f64(ws->u_matvec_scratch.x, ws->padded_fx_count);
        zero_f64(ws->u_matvec_scratch.y, ws->padded_fy_count);
        zero_f64(ws->u_matvec_scratch.z, ws->padded_fz_count);
        zero_f64(ws->d_bdy_ghost_gamma_scratch, ws->n_ghost);
        zero_f64(ws->d_cell_eps_voigt, 6u * ws->n_cells);
        zero_f64(ws->d_cell_omega, 3u * ws->n_cells);
        zero_f64(ws->d_cell_sigma_norm, 3u * ws->n_cells);
        zero_f64(ws->d_cell_anis_shear, 3u * ws->n_cells);
        zero_f64(ws->d_cell_mel_rot, 3u * ws->n_cells);
        for (int fam = 0; fam < 3; ++fam) {
            zero_f64(ws->d_edge_eps[fam], ws->n_edges[fam]);
            zero_f64(ws->d_edge_omega[fam], ws->n_edges[fam]);
            zero_f64(ws->d_edge_sigma_sym[fam], ws->n_edges[fam]);
            zero_f64(ws->d_edge_sigma_rot[fam], ws->n_edges[fam]);
        }
        zero_f64(ws->d_fx, ws->n_fx);
        zero_f64(ws->d_fy, ws->n_fy);
        zero_f64(ws->d_fz, ws->n_fz);
        gmg.omega_fine = std::min(0.67, 1.0 / (1.25 * std::max(lambda_fine, 1.0)));
    }

    /* Build genuine recursive 2x2x2 Galerkin coarse hierarchy:
     *   fine -> levels[0] -> levels[1] -> ... -> levels[L-1]
     * preserving connected-component (comp_id) and axis separation! */
    struct CoarseCoord {
        int32_t comp_id;
        uint8_t axis;
        uint32_t ix, iy, iz;
    };
    std::vector<CoarseCoord> prev_coords(ws->n_dof);
    for (uint32_t d = 0; d < ws->n_dof; ++d) {
        const uint8_t ax = ws->h_dof_axis[d];
        const uint32_t u = static_cast<uint32_t>(ws->h_dof_face_idx[d]);
        uint32_t ix = 0, iy = 0, iz = 0;
        int32_t cid = 0;
        if (ax == 0u) {
            ix = u % ws->fx_nx; uint32_t rem = u / ws->fx_nx; iy = rem % ws->ny; iz = rem / ws->ny;
            cid = std::max(0, ws->h_faces_x[u].comp_id);
        } else if (ax == 1u) {
            ix = u % ws->nx; uint32_t rem = u / ws->nx; iy = rem % ws->fy_ny; iz = rem / ws->fy_ny;
            cid = std::max(0, ws->h_faces_y[u].comp_id);
        } else {
            ix = u % ws->nx; uint32_t rem = u / ws->nx; iy = rem % ws->ny; iz = rem / ws->ny;
            cid = std::max(0, ws->h_faces_z[u].comp_id);
        }
        prev_coords[d] = {cid, ax, ix, iy, iz};
    }

    auto alloc_i32 = [&](int32_t *&p, size_t cnt, const char *lbl) -> bool {
        const cudaError_t e = context_gpu_workspace_cuda_malloc(
            ctx, reinterpret_cast<void **>(&p), std::max<size_t>(cnt, 1u) * sizeof(int32_t));
        if (e != cudaSuccess) { set_iter_cuda_error(ctx, lbl, e); return false; }
        return true;
    };

    std::vector<std::map<uint32_t, double>> prev_rows;
    uint32_t cur_nx = ws->fx_nx, cur_ny = ws->fy_ny, cur_nz = ws->fz_nz;
    double last_pow_est = 1.0, last_gersh_ub = 1.0;

    for (int lv = 0; lv < 5; ++lv) {
        const uint32_t parent_n = static_cast<uint32_t>(prev_coords.size());
        if (parent_n <= 12u) break;
        const uint32_t next_nx = (cur_nx + 1u) / 2u;
        const uint32_t next_ny = (cur_ny + 1u) / 2u;
        const uint32_t next_nz = (cur_nz + 1u) / 2u;

        std::vector<std::pair<uint64_t, uint32_t>> agg_keys;
        agg_keys.reserve(parent_n);
        for (uint32_t d = 0; d < parent_n; ++d) {
            const auto &cc = prev_coords[d];
            const uint32_t cx = cc.ix / 2u, cy = cc.iy / 2u, cz = cc.iz / 2u;
            const uint64_t key =
                (((static_cast<uint64_t>(cc.comp_id) * 3u + cc.axis) * next_nz + cz) * next_ny + cy) * next_nx + cx;
            agg_keys.emplace_back(key, d);
        }
        std::sort(agg_keys.begin(), agg_keys.end());

        std::vector<int32_t> fine_to_coarse(parent_n, -1);
        std::vector<CoarseCoord> next_coords;
        uint32_t n_coarse = 0u;
        for (size_t i = 0; i < agg_keys.size(); ) {
            const uint64_t k = agg_keys[i].first;
            const auto &first_cc = prev_coords[agg_keys[i].second];
            next_coords.push_back({first_cc.comp_id, first_cc.axis, first_cc.ix / 2u, first_cc.iy / 2u, first_cc.iz / 2u});
            while (i < agg_keys.size() && agg_keys[i].first == k) {
                fine_to_coarse[agg_keys[i].second] = static_cast<int32_t>(n_coarse);
                i++;
            }
            n_coarse++;
        }
        if (n_coarse == 0u || n_coarse >= parent_n) break;

        /* Assemble exact symmetric PSD Galerkin coarse operator A_l = P_{l-1}^T A_{l-1} P_{l-1} */
        std::vector<std::map<uint32_t, double>> cur_rows;
        if (lv == 0) {
            cur_rows = assemble_coarse_level1_galerkin(*ws, fine_to_coarse, n_coarse);
        } else {
            cur_rows.resize(n_coarse);
            for (uint32_t r = 0; r < parent_n; ++r) {
                const int32_t cr = fine_to_coarse[r];
                if (cr < 0) continue;
                auto &dst_row = cur_rows[static_cast<uint32_t>(cr)];
                for (const auto &kv : prev_rows[r]) {
                    const int32_t cc = fine_to_coarse[kv.first];
                    if (cc >= 0 && kv.second != 0.0) dst_row[static_cast<uint32_t>(cc)] += kv.second;
                }
            }
        }

        /* Filter collapsed free/RBM coarse aggregates whose diagonal is <= 1e-10 * fine_max_diag
         * (FP64 cancellation noise on rigid-body modes), removing BOTH their rows AND incident
         * columns symmetrically so A_l remains strictly symmetric PSD and gersh_ub stays clean! */
        std::vector<uint8_t> active_coarse(n_coarse, 0u);
        std::vector<double> h_cdiag_inv(n_coarse, 0.0);
        uint32_t active_count = 0u;
        for (uint32_t r = 0; r < n_coarse; ++r) {
            auto it = cur_rows[r].find(r);
            const double dval = (it != cur_rows[r].end()) ? it->second : 0.0;
            if (dval > diag_cutoff) {
                active_coarse[r] = 1u;
                h_cdiag_inv[r] = 1.0 / dval;
                active_count++;
            }
        }
        if (active_count == 0u) break;

        /* Convert filtered coarse operator to compact host CSR */
        std::vector<int32_t> h_row_ptr(n_coarse + 1u, 0);
        std::vector<int32_t> h_col_idx;
        std::vector<double> h_vals;
        for (uint32_t r = 0; r < n_coarse; ++r) {
            h_row_ptr[r] = static_cast<int32_t>(h_col_idx.size());
            if (!active_coarse[r]) {
                cur_rows[r].clear();
                continue;
            }
            for (auto it = cur_rows[r].begin(); it != cur_rows[r].end(); ) {
                const uint32_t c = it->first;
                const double val = it->second;
                if (!active_coarse[c] || std::fabs(val) <= 0.0) {
                    it = cur_rows[r].erase(it);
                } else {
                    h_col_idx.push_back(static_cast<int32_t>(c));
                    h_vals.push_back(val);
                    ++it;
                }
            }
        }
        h_row_ptr[n_coarse] = static_cast<int32_t>(h_col_idx.size());
        if (h_col_idx.empty()) break;

        const auto [pow_est, gersh_ub] = estimate_csr_lambda_max(n_coarse, h_row_ptr, h_col_idx, h_vals, h_cdiag_inv);
        const double omega_lvl = std::min(
            0.67,
            std::min(1.0 / (1.25 * std::max(pow_est, 1.0)),
                     1.5 / std::max(gersh_ub, 1.0)));

        GeometricMgLevel lvl{};
        lvl.nx = next_nx; lvl.ny = next_ny; lvl.nz = next_nz;
        lvl.n_dof = n_coarse;
        lvl.parent_n_dof = parent_n;
        lvl.nnz = static_cast<uint32_t>(h_col_idx.size());
        lvl.omega = omega_lvl;

        if (!alloc_i32(lvl.d_fine_to_coarse, parent_n, "gmg.lvl.map") ||
            !alloc_i32(lvl.d_row_ptr, n_coarse + 1u, "gmg.lvl.row_ptr") ||
            !alloc_i32(lvl.d_col_idx, lvl.nnz, "gmg.lvl.col_idx") ||
            !alloc_f64(lvl.d_vals, lvl.nnz, "gmg.lvl.vals") ||
            !alloc_f64(lvl.d_diag_inv, n_coarse, "gmg.lvl.dinv") ||
            !alloc_f64(lvl.d_x, n_coarse, "gmg.lvl.x") ||
            !alloc_f64(lvl.d_b, n_coarse, "gmg.lvl.b") ||
            !alloc_f64(lvl.d_r, n_coarse, "gmg.lvl.r") ||
            !alloc_f64(lvl.d_tmp, n_coarse, "gmg.lvl.tmp")) {
            gmg.levels.push_back(lvl);
            elasto_gmg_free(ctx);
            return false;
        }
        err = fullmag_fdm_receipt_cuda_memcpy(
            ctx, lvl.d_fine_to_coarse, fine_to_coarse.data(), parent_n * sizeof(int32_t), cudaMemcpyHostToDevice);
        if (err == cudaSuccess) {
            err = fullmag_fdm_receipt_cuda_memcpy(
                ctx, lvl.d_row_ptr, h_row_ptr.data(), (n_coarse + 1u) * sizeof(int32_t), cudaMemcpyHostToDevice);
        }
        if (err == cudaSuccess) {
            err = fullmag_fdm_receipt_cuda_memcpy(
                ctx, lvl.d_col_idx, h_col_idx.data(), lvl.nnz * sizeof(int32_t), cudaMemcpyHostToDevice);
        }
        if (err == cudaSuccess) {
            err = fullmag_fdm_receipt_cuda_memcpy(
                ctx, lvl.d_vals, h_vals.data(), lvl.nnz * sizeof(double), cudaMemcpyHostToDevice);
        }
        if (err == cudaSuccess) {
            err = fullmag_fdm_receipt_cuda_memcpy(
                ctx, lvl.d_diag_inv, h_cdiag_inv.data(), n_coarse * sizeof(double), cudaMemcpyHostToDevice);
        }
        if (err != cudaSuccess) {
            gmg.levels.push_back(lvl);
            set_iter_cuda_error(ctx, "gmg.lvl.h2d", err);
            elasto_gmg_free(ctx);
            return false;
        }

        gmg.levels.push_back(lvl);
        last_pow_est = pow_est;
        last_gersh_ub = gersh_ub;
        prev_coords = std::move(next_coords);
        prev_rows = std::move(cur_rows);
        cur_nx = next_nx; cur_ny = next_ny; cur_nz = next_nz;
    }

    /* Tighten coarsest level omega_L <= 1 / gersh_ub so every eigenvalue of (I - omega_L D_L^-1 A_L)
     * lies strictly in [0, 1] -> multi-sweep coarsest polynomial B_L is unconditionally SPD! */
    if (!gmg.levels.empty()) {
        gmg.levels.back().omega = std::min(
            0.67,
            std::min(1.0 / (1.25 * std::max(last_pow_est, 1.0)),
                     1.0 / std::max(last_gersh_ub, 1.0)));
    }

    gmg.initialized = true;
    return true;
}

void elasto_gmg_free(Context &ctx) {
    auto *ws = ctx.elasto_ws;
    if (ws == nullptr) return;
    auto &gmg = ws->gmg;
    auto freep = [&](auto *&p) {
        if (p != nullptr) {
            (void)context_gpu_workspace_cuda_free(ctx, p);
            p = nullptr;
        }
    };
    freep(gmg.d_diag_inv);
    freep(gmg.d_r); freep(gmg.d_z); freep(gmg.d_p);
    freep(gmg.d_ap); freep(gmg.d_b); freep(gmg.d_x); freep(gmg.d_vtmp); freep(gmg.d_reduce);
    for (auto &lvl : gmg.levels) {
        freep(lvl.d_fine_to_coarse);
        freep(lvl.d_row_ptr);
        freep(lvl.d_col_idx);
        freep(lvl.d_vals);
        freep(lvl.d_diag_inv);
        freep(lvl.d_x); freep(lvl.d_b); freep(lvl.d_r); freep(lvl.d_tmp);
    }
    gmg.levels.clear();
    gmg.initialized = false;
}

bool elasto_gmg_solve(
    Context &ctx,
    const double *d_m_mech,
    double time_s,
    cudaStream_t stream)
{
    auto *ws = ctx.elasto_ws;
    if (ws == nullptr || ws->n_dof == 0u) return true;
    auto &gmg = ws->gmg;
    if (!gmg.initialized) {
        ctx.last_error = "fdm_gpu_cuda.gmg: solver not initialized during setup";
        return false;
    }
    return run_rbm_projected_pcg(
        ctx, d_m_mech, time_s,
        gmg.d_b, gmg.d_x, gmg.d_r, gmg.d_z, gmg.d_p, gmg.d_ap, gmg.d_reduce,
        [&](const double *r_in, double *z_out) {
            return apply_gmg_preconditioner(ctx, r_in, z_out, stream);
        },
        stream);
}

/* ============================================================================
 * 2. Spectral 2D-FFT + Z-Thomas PCG (`FdmSpectralZThomasPcgSolver`)
 * ============================================================================ */

bool elasto_spectral_pcg_init(Context &ctx) {
    auto *ws = ctx.elasto_ws;
    if (ws == nullptr || ws->n_dof == 0u) return true;
    elasto_spectral_pcg_free(ctx);

    /* Fail-closed domain & BC guard (task-8-brief.md: PBC/Roller without Omega_air!) */
    if (ws->has_omega_air) {
        ctx.last_error =
            "fdm_mech_spectral_pcg_unsupported_domain: SpectralZThomasPCG requires a box domain without Omega_air void cells; use geometric_mg or direct";
        return false;
    }
    bool has_open_free_xy = false;
    if (!ws->periodic[0]) {
        for (const auto &f : ws->h_faces_x) {
            if (f.active && f.outward_sign != 0 && !f.is_dirichlet) {
                has_open_free_xy = true;
                break;
            }
        }
    }
    if (!has_open_free_xy && !ws->periodic[1]) {
        for (const auto &f : ws->h_faces_y) {
            if (f.active && f.outward_sign != 0 && !f.is_dirichlet) {
                has_open_free_xy = true;
                break;
            }
        }
    }
    if (has_open_free_xy) {
        ctx.last_error =
            "fdm_mech_spectral_pcg_unsupported_bc: SpectralZThomasPCG requires periodic or roller/clamped X,Y boundaries (not open Free X/Y faces); use geometric_mg or direct";
        return false;
    }

    auto &sp = ws->spectral_pcg;
    sp.n_dof = ws->n_dof;
    sp.nx = ws->nx;
    sp.ny = ws->ny;
    sp.nz = ws->nz;
    sp.nx_half = ws->nx / 2u + 1u;

    /* Compute volume-averaged reference moduli (c11_ref, c12_ref, c44_ref) */
    double c11_sum = 0.0, c12_sum = 0.0, c44_sum = 0.0;
    uint64_t active_cnt = 0u;
    for (uint64_t c = 0; c < ws->n_cells; ++c) {
        const uint16_t mid = ws->h_material_id_mask[c];
        if (mid == 0u) continue;
        const auto &m = ws->h_materials[mid];
        c11_sum += (m.c_voigt[0][0] + m.c_voigt[1][1] + m.c_voigt[2][2]) / 3.0;
        c12_sum += (m.c_voigt[0][1] + m.c_voigt[0][2] + m.c_voigt[1][2]) / 3.0;
        c44_sum += (m.c_voigt[3][3] + m.c_voigt[4][4] + m.c_voigt[5][5]) / 3.0;
        active_cnt++;
    }
    if (active_cnt > 0u) {
        sp.c11_ref = c11_sum / static_cast<double>(active_cnt);
        sp.c12_ref = c12_sum / static_cast<double>(active_cnt);
        sp.c44_ref = c44_sum / static_cast<double>(active_cnt);
    } else {
        sp.c11_ref = 1.0e11; sp.c12_ref = 5.0e10; sp.c44_ref = 5.0e10;
    }

    const uint32_t nz_slice = std::max(ws->nz, ws->fz_nz);
    const int batch = static_cast<int>(3u * nz_slice);
    int dims_2d[2] = {static_cast<int>(sp.ny), static_cast<int>(sp.nx)};
    int inembed_r[2] = {static_cast<int>(sp.ny), static_cast<int>(sp.nx)};
    int onembed_c[2] = {static_cast<int>(sp.ny), static_cast<int>(sp.nx_half)};

    /* Create manual-work-area cuFFT plans via workspace tracker (ZERO hidden allocations during solve!) */
    cufftResult cr = context_gpu_workspace_cufft_create(ctx, &sp.fft_r2c);
    if (cr != CUFFT_SUCCESS) { set_iter_cufft_error(ctx, "create_r2c", cr); elasto_spectral_pcg_free(ctx); return false; }
    cr = context_gpu_workspace_cufft_create(ctx, &sp.fft_c2r);
    if (cr != CUFFT_SUCCESS) { set_iter_cufft_error(ctx, "create_c2r", cr); elasto_spectral_pcg_free(ctx); return false; }
    sp.fft_plans_valid = true;

    cufftSetAutoAllocation(sp.fft_r2c, 0);
    cufftSetAutoAllocation(sp.fft_c2r, 0);

    size_t ws_r2c = 0, ws_c2r = 0;
    cr = cufftMakePlanMany(sp.fft_r2c, 2, dims_2d,
                           inembed_r, 1, static_cast<int>(sp.ny * sp.nx),
                           onembed_c, 1, static_cast<int>(sp.ny * sp.nx_half),
                           CUFFT_D2Z, batch, &ws_r2c);
    if (cr != CUFFT_SUCCESS) { set_iter_cufft_error(ctx, "make_r2c", cr); elasto_spectral_pcg_free(ctx); return false; }

    cr = cufftMakePlanMany(sp.fft_c2r, 2, dims_2d,
                           onembed_c, 1, static_cast<int>(sp.ny * sp.nx_half),
                           inembed_r, 1, static_cast<int>(sp.ny * sp.nx),
                           CUFFT_Z2D, batch, &ws_c2r);
    if (cr != CUFFT_SUCCESS) { set_iter_cufft_error(ctx, "make_c2r", cr); elasto_spectral_pcg_free(ctx); return false; }

    const size_t work_bytes = std::max<size_t>(std::max(ws_r2c, ws_c2r), 256u);
    cudaError_t err = context_gpu_workspace_cuda_malloc(ctx, &sp.d_fft_work, work_bytes);
    if (err != cudaSuccess) { set_iter_cuda_error(ctx, "spectral.fft_work", err); elasto_spectral_pcg_free(ctx); return false; }
    cr = cufftSetWorkArea(sp.fft_r2c, sp.d_fft_work);
    if (cr != CUFFT_SUCCESS) { set_iter_cufft_error(ctx, "set_work_r2c", cr); elasto_spectral_pcg_free(ctx); return false; }
    cr = cufftSetWorkArea(sp.fft_c2r, sp.d_fft_work);
    if (cr != CUFFT_SUCCESS) { set_iter_cufft_error(ctx, "set_work_c2r", cr); elasto_spectral_pcg_free(ctx); return false; }

    auto alloc_bytes = [&](auto *&p, size_t bytes, const char *lbl) -> bool {
        const size_t b = std::max<size_t>(bytes, 16u);
        const cudaError_t e = context_gpu_workspace_cuda_malloc(ctx, reinterpret_cast<void **>(&p), b);
        if (e != cudaSuccess) { set_iter_cuda_error(ctx, lbl, e); return false; }
        cudaMemset(p, 0, b);
        return true;
    };

    const uint64_t real_elems = static_cast<uint64_t>(3u) * nz_slice * sp.ny * sp.nx;
    const uint64_t freq_elems = static_cast<uint64_t>(3u) * nz_slice * sp.ny * sp.nx_half;
    const uint64_t thomas_elems = static_cast<uint64_t>(3u) * sp.ny * sp.nx_half * nz_slice;

    if (!alloc_bytes(sp.d_real_xy, real_elems * sizeof(double), "spectral.real") ||
        !alloc_bytes(sp.d_freq_xy, freq_elems * sizeof(cufftDoubleComplex), "spectral.freq") ||
        !alloc_bytes(sp.d_block_dl, thomas_elems * sizeof(double), "spectral.cp") ||
        !alloc_bytes(sp.d_block_dd, thomas_elems * sizeof(double), "spectral.yr") ||
        !alloc_bytes(sp.d_block_du, thomas_elems * sizeof(double), "spectral.yi") ||
        !alloc_bytes(sp.d_block_rhs, thomas_elems * sizeof(double), "spectral.q") ||
        !alloc_bytes(sp.d_r, ws->n_dof * sizeof(double), "spectral.r") ||
        !alloc_bytes(sp.d_z, ws->n_dof * sizeof(double), "spectral.z") ||
        !alloc_bytes(sp.d_p, ws->n_dof * sizeof(double), "spectral.p") ||
        !alloc_bytes(sp.d_ap, ws->n_dof * sizeof(double), "spectral.ap") ||
        !alloc_bytes(sp.d_b, ws->n_dof * sizeof(double), "spectral.b") ||
        !alloc_bytes(sp.d_x, ws->n_dof * sizeof(double), "spectral.x") ||
        !alloc_bytes(sp.d_reduce, 4u * sizeof(double), "spectral.reduce")) {
        elasto_spectral_pcg_free(ctx);
        return false;
    }

    sp.initialized = true;
    return true;
}

void elasto_spectral_pcg_free(Context &ctx) {
    auto *ws = ctx.elasto_ws;
    if (ws == nullptr) return;
    auto &sp = ws->spectral_pcg;
    if (sp.fft_plans_valid) {
        if (sp.fft_r2c != 0) { cufftDestroy(sp.fft_r2c); sp.fft_r2c = 0; }
        if (sp.fft_c2r != 0) { cufftDestroy(sp.fft_c2r); sp.fft_c2r = 0; }
        sp.fft_plans_valid = false;
    }
    auto freep = [&](auto *&p) {
        if (p != nullptr) {
            (void)context_gpu_workspace_cuda_free(ctx, p);
            p = nullptr;
        }
    };
    freep(sp.d_fft_work);
    freep(sp.d_real_xy); freep(sp.d_freq_xy);
    freep(sp.d_block_dl); freep(sp.d_block_dd); freep(sp.d_block_du); freep(sp.d_block_rhs);
    freep(sp.d_r); freep(sp.d_z); freep(sp.d_p);
    freep(sp.d_ap); freep(sp.d_b); freep(sp.d_x); freep(sp.d_reduce);
    sp.initialized = false;
}

bool elasto_spectral_pcg_solve(
    Context &ctx,
    const double *d_m_mech,
    double time_s,
    cudaStream_t stream)
{
    auto *ws = ctx.elasto_ws;
    if (ws == nullptr || ws->n_dof == 0u) return true;
    auto &sp = ws->spectral_pcg;
    if (!sp.initialized) {
        ctx.last_error = "fdm_gpu_cuda.spectral_pcg: solver not initialized during setup";
        return false;
    }
    return run_rbm_projected_pcg(
        ctx, d_m_mech, time_s,
        sp.d_b, sp.d_x, sp.d_r, sp.d_z, sp.d_p, sp.d_ap, sp.d_reduce,
        [&](const double *r_in, double *z_out) {
            return apply_spectral_preconditioner(ctx, r_in, z_out, stream);
        },
        stream);
}

/* ============================================================================
 * 3. Unified Quasistatic Equilibrium Dispatcher
 * ============================================================================ */

bool elasto_solve_quasistatic(
    Context &ctx,
    double time_s,
    bool is_multilayer,
    cudaStream_t stream)
{
    auto *ws = ctx.elasto_ws;
    if (ws == nullptr) return true;

    /* 1. Push current magnetization onto mechanical grid (single-grid or multilayer overlap map) */
    if (is_multilayer) {
        if (!elasto_push_multilayer_m_to_mech(ctx, ws->d_cell_m_mech, stream)) return false;
    } else {
        if (!elasto_push_magnetization_to_mech(ctx, ctx.m, ws->d_cell_m_mech, stream)) return false;
    }

    /* 2. Solve K_h u*(m) = f_mel(m) + f_ext(t) with selected solver (or v2.2 Newton-PCG) */
    bool ok = false;
    if (ws->v22.has_v22) {
        const bool has_m = is_multilayer ? !ctx.multilayer_layers.empty() : (ctx.cell_count > 0u && ctx.m.x != nullptr);
        ok = elasto_v22_solve_quasistatic_gpu(ctx, has_m ? ws->d_cell_m_mech : nullptr, time_s, stream);
    } else if (ws->solver_resolved == FULLMAG_FDM_MECH_SOLVER_DIRECT) {
        ok = elasto_cudss_solve(ctx, ws->d_cell_m_mech, time_s, stream);
    } else if (ws->solver_resolved == FULLMAG_FDM_MECH_SOLVER_SPECTRAL_Z_THOMAS_PCG) {
        ok = elasto_spectral_pcg_solve(ctx, ws->d_cell_m_mech, time_s, stream);
    } else {
        ok = elasto_gmg_solve(ctx, ws->d_cell_m_mech, time_s, stream);
    }
    if (!ok) return false;

    /* 3. Compute exact Danskin H_mel(m, u*(m)) + pull back to magnetic grid/layers + update E_el, E_mel */
    return elasto_compute_h_mel_and_energies(ctx, time_s, true, stream);
}

} // namespace elastodynamics
} // namespace fdm
} // namespace fullmag
