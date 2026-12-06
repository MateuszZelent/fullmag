/*
 * elastic_cudss_solver.cu — Multi-component RBM Nullspace Discovery/Projection
 * and Cached Direct SPD Sparse Cholesky Solver via NVIDIA cuDSS
 * (`CUDSS_MTYPE_SPD`, `CUDSS_MVIEW_LOWER`, `CUDSS_BASE_ZERO`) (`03` §3.3.C, §4.4).
 *
 * Key guarantees:
 *   1. Exact discrete stiffness matrix K_h matching StaggeredVirieuxGrid
 *      (normal cells, PlaneStress2D Schur condensation, interior/Dirichlet edges,
 *      traction-free ghost elimination, localized theta_c).
 *   2. Automatic multi-component RBM nullspace discovery via Rayleigh Jacobi
 *      eigendecomposition (handles free bodies, RollerSymmetry, PBC, clamped,
 *      and disconnected components uniformly) + greedy 3-2-1 SPD pinning.
 *   3. 3D Morton Z-order DOF permutation for cache-friendly fill reduction.
 *   4. Strict VRAM budget check after CUDSS_PHASE_ANALYSIS (honoring
 *      FULLMAG_FDM_MECH_CUDSS_MAX_VRAM_BYTES) — fails closed when exceeded!
 *   5. Zero device allocations during CUDSS_PHASE_SOLVE (`step_device_allocation_count == 0`).
 *   6. Emits operator bit 21 (`FULLMAG_FDM_OPERATOR_MECH_DIRECT_SOLVE`).
 */

#include "elastodynamics_gpu.hpp"

#include <algorithm>
#include <charconv>
#include <cmath>
#include <cstdio>
#include <cstdlib>
#include <cstring>
#include <map>
#include <numeric>
#include <string>
#include <utility>
#include <vector>

namespace fullmag {
namespace fdm {
namespace elastodynamics {

namespace {

static void set_cudss_cuda_error(Context &ctx, const char *stage, cudaError_t err) {
    ctx.last_error = std::string("fdm_gpu_cuda.elastic_cudss.") + stage + ": " + cudaGetErrorString(err);
}

#if defined(FULLMAG_FDM_CUDSS_ENABLED) && FULLMAG_FDM_CUDSS_ENABLED
static bool check_cudss(Context &ctx, const char *stage, cudssStatus_t st) {
    if (st == CUDSS_STATUS_SUCCESS) return true;
    ctx.last_error = std::string("fdm_gpu_cuda.elastic_cudss.") + stage +
                     ": cudssStatus=" + std::to_string(static_cast<int>(st));
    return false;
}
#endif

static uint64_t split_by_3_morton(uint32_t x) {
    uint64_t v = static_cast<uint64_t>(x & 0x1fffffu);
    v = (v | (v << 32)) & 0x1f00000000ffffULL;
    v = (v | (v << 16)) & 0x1f0000ff0000ffULL;
    v = (v | (v << 8))  & 0x100f00f00f00f00fULL;
    v = (v | (v << 4))  & 0x10c30c30c30c30c3ULL;
    v = (v | (v << 2))  & 0x1249249249249249ULL;
    return v;
}

static uint64_t morton3d_key(uint32_t ix, uint32_t iy, uint32_t iz, uint8_t axis) {
    const uint64_t m = split_by_3_morton(ix) |
                       (split_by_3_morton(iy) << 1) |
                       (split_by_3_morton(iz) << 2);
    return (m << 2) | static_cast<uint64_t>(axis & 3u);
}

static void face_world_coords(
    const ElastodynamicsDeviceWorkspace &ws,
    uint8_t axis,
    int32_t f,
    double out_pos[3],
    uint32_t out_ijk[3])
{
    const uint32_t u = static_cast<uint32_t>(f);
    if (axis == 0u) {
        const uint32_t ix = u % ws.fx_nx;
        const uint32_t rem = u / ws.fx_nx;
        const uint32_t iy = rem % ws.ny;
        const uint32_t iz = rem / ws.ny;
        out_ijk[0] = ix; out_ijk[1] = iy; out_ijk[2] = iz;
        out_pos[0] = ws.origin[0] + static_cast<double>(ix) * ws.dx;
        out_pos[1] = ws.origin[1] + (static_cast<double>(iy) + 0.5) * ws.dy;
        out_pos[2] = ws.origin[2] + (static_cast<double>(iz) + 0.5) * ws.dz;
    } else if (axis == 1u) {
        const uint32_t ix = u % ws.nx;
        const uint32_t rem = u / ws.nx;
        const uint32_t iy = rem % ws.fy_ny;
        const uint32_t iz = rem / ws.fy_ny;
        out_ijk[0] = ix; out_ijk[1] = iy; out_ijk[2] = iz;
        out_pos[0] = ws.origin[0] + (static_cast<double>(ix) + 0.5) * ws.dx;
        out_pos[1] = ws.origin[1] + static_cast<double>(iy) * ws.dy;
        out_pos[2] = ws.origin[2] + (static_cast<double>(iz) + 0.5) * ws.dz;
    } else {
        const uint32_t ix = u % ws.nx;
        const uint32_t rem = u / ws.nx;
        const uint32_t iy = rem % ws.ny;
        const uint32_t iz = rem / ws.ny;
        out_ijk[0] = ix; out_ijk[1] = iy; out_ijk[2] = iz;
        out_pos[0] = ws.origin[0] + (static_cast<double>(ix) + 0.5) * ws.dx;
        out_pos[1] = ws.origin[1] + (static_cast<double>(iy) + 0.5) * ws.dy;
        out_pos[2] = ws.origin[2] + static_cast<double>(iz) * ws.dz;
    }
}

/* Exact host assembly of symmetric stiffness matrix K_h in row-wise map format
 * matching verlet_3p5d_fp64.cu / staggered_grid.rs identically. */
struct HostSymMatrix {
    uint32_t n = 0;
    std::vector<std::map<uint32_t, double>> rows; /* full symmetric entries for fast host matvec */

    explicit HostSymMatrix(uint32_t n_) : n(n_), rows(n_) {}

    inline void add(uint32_t r, uint32_t c, double v) {
        if (v == 0.0) return;
        rows[r][c] += v;
    }

    /* Add symmetric outer product coeff * (sum_k w[k] e_{dof[k]}) (sum_l w[l] e_{dof[l]})^T */
    void add_rank1(double coeff, const int32_t *dofs, const double *w, int count) {
        for (int a = 0; a < count; ++a) {
            if (dofs[a] < 0) continue;
            for (int b = 0; b < count; ++b) {
                if (dofs[b] < 0) continue;
                add(static_cast<uint32_t>(dofs[a]), static_cast<uint32_t>(dofs[b]), coeff * w[a] * w[b]);
            }
        }
    }

    /* Add bilinear form coeff * (sum_a wa e_{da}) (sum_b wb e_{db})^T */
    void add_bilinear(
        double coeff,
        const int32_t *dofs_a, const double *wa, int ca,
        const int32_t *dofs_b, const double *wb, int cb)
    {
        for (int a = 0; a < ca; ++a) {
            if (dofs_a[a] < 0) continue;
            for (int b = 0; b < cb; ++b) {
                if (dofs_b[b] < 0) continue;
                add(static_cast<uint32_t>(dofs_a[a]), static_cast<uint32_t>(dofs_b[b]), coeff * wa[a] * wb[b]);
            }
        }
    }

    void matvec(const std::vector<double> &x, std::vector<double> &y) const {
        y.assign(n, 0.0);
        for (uint32_t r = 0; r < n; ++r) {
            double s = 0.0;
            for (const auto &kv : rows[r]) {
                s += kv.second * x[kv.first];
            }
            y[r] = s;
        }
    }
};

static HostSymMatrix assemble_host_stiffness_matrix(
    const ElastodynamicsDeviceWorkspace &ws,
    bool use_c_red = false,
    uint32_t extra_dofs = 0u)
{
    HostSymMatrix mat(ws.n_dof + extra_dofs);
    const uint32_t nx = ws.nx, ny = ws.ny, nz = ws.nz;

    auto fx_dof = [&](uint32_t ix, uint32_t iy, uint32_t iz) -> int32_t {
        const uint64_t f = (static_cast<uint64_t>(iz) * ny + iy) * ws.fx_nx + ix;
        return ws.h_faces_x[f].dof_idx;
    };
    auto fy_dof = [&](uint32_t ix, uint32_t iy, uint32_t iz) -> int32_t {
        const uint64_t f = (static_cast<uint64_t>(iz) * ws.fy_ny + iy) * nx + ix;
        return ws.h_faces_y[f].dof_idx;
    };
    auto fz_dof = [&](uint32_t ix, uint32_t iy, uint32_t iz) -> int32_t {
        const uint64_t f = (static_cast<uint64_t>(iz) * ny + iy) * nx + ix;
        return ws.h_faces_z[f].dof_idx;
    };
    auto face_dof = [&](uint8_t axis, int32_t f) -> int32_t {
        if (f < 0) return -1;
        if (axis == 0u) return ws.h_faces_x[f].dof_idx;
        if (axis == 1u) return ws.h_faces_y[f].dof_idx;
        return ws.h_faces_z[f].dof_idx;
    };

    /* 1. Cell normal stiffness contributions: V_c * sum_{a,b} C_{ab} B_a^T B_b */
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

                int32_t d[3][2] = {
                    {fx_dof(ix, iy, iz), fx_dof(ixp, iy, iz)},
                    {fy_dof(ix, iy, iz), fy_dof(ix, iyp, iz)},
                    {ws.plane_stress_2d ? -1 : fz_dof(ix, iy, iz),
                     ws.plane_stress_2d ? -1 : fz_dof(ix, iy, izp)},
                };
                double w[3][2] = {
                    {-ws.inv_dx, +ws.inv_dx},
                    {-ws.inv_dy, +ws.inv_dy},
                    {-ws.inv_dz, +ws.inv_dz},
                };
                const int n_ax = ws.plane_stress_2d ? 2 : 3;
                for (int a = 0; a < n_ax; ++a) {
                    for (int b = 0; b < n_ax; ++b) {
                        const double cab = ws.plane_stress_2d
                            ? m.ps2d_c_in_eff[a][b]
                            : (use_c_red ? m.c_red[a][b] : m.c_voigt[a][b]);
                        if (cab != 0.0) {
                            mat.add_bilinear(ws.vc * cab, d[a], w[a], 2, d[b], w[b], 2);
                        }
                    }
                }
            }
        }
    }

    /* 2. Edge shear stiffness contributions: c_eff * V_e * (g1 + g2)^T (g1 + g2) */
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
            int32_t edofs[4] = {-1, -1, -1, -1};
            double ew[4] = {0.0, 0.0, 0.0, 0.0};
            int cnt = 0;

            /* g1 = d_q u_p */
            if (e.kind == kEdgeInterior || e.kind == kEdgeDirichletP) {
                if (e.f_p_m >= 0 && e.f_p_p >= 0) {
                    edofs[cnt] = face_dof(p, e.f_p_m); ew[cnt++] = -inv_dq;
                    edofs[cnt] = face_dof(p, e.f_p_p); ew[cnt++] = +inv_dq;
                } else if (e.f_p_m >= 0) {
                    edofs[cnt] = face_dof(p, e.f_p_m); ew[cnt++] = -2.0 * inv_dq;
                } else if (e.f_p_p >= 0) {
                    edofs[cnt] = face_dof(p, e.f_p_p); ew[cnt++] = +2.0 * inv_dq;
                }
            } else if (e.kind == kEdgeDirichletQ || e.kind == kEdgeCornerBothDirichlet) {
                if (e.f_p_m >= 0) {
                    edofs[cnt] = face_dof(p, e.f_p_m); ew[cnt++] = -2.0 * inv_dq;
                } else if (e.f_p_p >= 0) {
                    edofs[cnt] = face_dof(p, e.f_p_p); ew[cnt++] = +2.0 * inv_dq;
                }
            }

            /* g2 = d_p u_q */
            if (e.kind == kEdgeInterior || e.kind == kEdgeDirichletQ) {
                if (e.f_q_m >= 0 && e.f_q_p >= 0) {
                    edofs[cnt] = face_dof(q, e.f_q_m); ew[cnt++] = -inv_dp;
                    edofs[cnt] = face_dof(q, e.f_q_p); ew[cnt++] = +inv_dp;
                } else if (e.f_q_m >= 0) {
                    edofs[cnt] = face_dof(q, e.f_q_m); ew[cnt++] = -2.0 * inv_dp;
                } else if (e.f_q_p >= 0) {
                    edofs[cnt] = face_dof(q, e.f_q_p); ew[cnt++] = +2.0 * inv_dp;
                }
            } else if (e.kind == kEdgeDirichletP || e.kind == kEdgeCornerBothDirichlet) {
                if (e.f_q_m >= 0) {
                    edofs[cnt] = face_dof(q, e.f_q_m); ew[cnt++] = -2.0 * inv_dp;
                } else if (e.f_q_p >= 0) {
                    edofs[cnt] = face_dof(q, e.f_q_p); ew[cnt++] = +2.0 * inv_dp;
                }
            }

            if (cnt > 0) {
                mat.add_rank1(e.c_eff * e.volume, edofs, ew, cnt);
            }
        }
    }

    return mat;
}

/* Exact Jacobi eigensolver for small n x n (n <= 6) symmetric Rayleigh matrix */
__host__ __device__ static void symmetric_eigen_6x6(double a[6][6], int n, double eigs[6], double vecs[6][6]) {
    for (int i = 0; i < 6; ++i) {
        eigs[i] = 0.0;
        for (int j = 0; j < 6; ++j) vecs[i][j] = (i == j) ? 1.0 : 0.0;
    }
    for (int sweep = 0; sweep < 64; ++sweep) {
        double max_off = 0.0;
        for (int p = 0; p < n; ++p) {
            for (int q = p + 1; q < n; ++q) {
                const double apq = a[p][q];
                max_off = fmax(max_off, fabs(apq));
                if (fabs(apq) <= 1.0e-18) continue;
                const double tau = (a[q][q] - a[p][p]) / (2.0 * apq);
                const double t = (tau >= 0.0)
                                 ? (1.0 / (tau + sqrt(1.0 + tau * tau)))
                                 : (-1.0 / (-tau + sqrt(1.0 + tau * tau)));
                const double c = 1.0 / sqrt(1.0 + t * t);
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

constexpr uint32_t kRbmThreads = 256;

// Independent tiles keep a large single body parallel and confine each reduction to its component.
__global__ void rbm_dots_kernel(const RbmComponentBasis *components, const RbmTile *tiles,
    const uint32_t *dofs, const double *basis, const double *vec,
    uint32_t total_modes, bool include_norm, double *out, const double *reference)
{
    __shared__ double sums[kRbmThreads];
    const RbmTile tile = tiles[blockIdx.x];
    const RbmComponentBasis comp = components[tile.component];
    const uint32_t i = tile.first_local_dof + threadIdx.x;
    const uint32_t dof = i < comp.n_dofs ? dofs[comp.first_dof + i] : 0;
    const double base = reference && i < comp.n_dofs ? reference[dof] : 0.0;
    const double v = i < comp.n_dofs ? vec[dof] - base : 0.0;
    for (uint32_t m = 0; m < comp.n_modes + uint32_t(include_norm); ++m) {
        const bool norm = m == comp.n_modes;
        double term = 0.0;
        if (i < comp.n_dofs) {
            term = norm ? v * v + base * base : v * basis[comp.basis_offset + uint64_t(m) * comp.n_dofs + i];
        }
        sums[threadIdx.x] = term;
        __syncthreads();
        for (uint32_t stride = kRbmThreads / 2; stride; stride /= 2) {
            if (threadIdx.x < stride) sums[threadIdx.x] += sums[threadIdx.x + stride];
            __syncthreads();
        }
        if (threadIdx.x == 0) atomicAdd(out + (norm ? total_modes + tile.component : comp.first_mode + m), sums[0]);
        __syncthreads();
    }
}

__global__ void rbm_subtract_kernel(const RbmComponentBasis *components, const RbmTile *tiles,
    const uint32_t *dofs, const double *basis, const double *dots, double sign, double *vec)
{
    const RbmTile tile = tiles[blockIdx.x];
    const RbmComponentBasis comp = components[tile.component];
    const uint32_t i = tile.first_local_dof + threadIdx.x;
    if (i >= comp.n_dofs) return;
    double correction = 0.0;
    for (uint32_t m = 0; m < comp.n_modes; ++m) {
        correction += dots[comp.first_mode + m] * basis[comp.basis_offset + uint64_t(m) * comp.n_dofs + i];
    }
    vec[dofs[comp.first_dof + i]] += sign * correction;
}

// A single stiffness action evaluates the same local column on every disconnected component.
__global__ void rbm_column_kernel(const RbmComponentBasis *components, const RbmTile *tiles,
    const uint32_t *dofs, const double *basis, uint32_t k, double *out)
{
    const RbmTile tile = tiles[blockIdx.x];
    const auto c = components[tile.component];
    const uint32_t i = tile.first_local_dof + threadIdx.x;
    if (i < c.n_dofs) out[dofs[c.first_dof+i]] = k < c.n_modes
        ? basis[c.basis_offset + uint64_t(k) * c.n_dofs + i] : 0.0;
}

__global__ void rbm_gram_column_kernel(const RbmComponentBasis *components, uint32_t count,
    const double *dots, uint32_t total_modes, uint32_t k, double *gram)
{
    const uint32_t s = blockIdx.x * blockDim.x + threadIdx.x;
    if (s >= count) return;
    const auto c = components[s];
    double &scale = gram[size_t(count) * 36 + s];
    if (k == 0) scale = 0.0;
    if (k >= c.n_modes) return;
    const double column_norm = sqrt(dots[total_modes + s]);
    if (!isfinite(column_norm)) scale = column_norm;
    else if (isfinite(scale)) scale = fmax(scale, column_norm);
    for (uint32_t j = 0; j < c.n_modes; ++j)
        gram[size_t(s)*36 + 6*j+k] = dots[c.first_mode+j];
}

__global__ void rbm_classify_curvature_kernel(const RbmComponentBasis *components, uint32_t count,
    const double *gram, double *null_projector, double *stiff_inverse, int *negative)
{
    const uint32_t s = blockIdx.x * blockDim.x + threadIdx.x;
    if (s >= count) return;
    const auto c = components[s];
    const int n = int(c.n_modes);
    double g[6][6]{}, values[6]{}, axes[6][6]{};
    const size_t start = size_t(s) * 36;
    const double scale = gram[size_t(count) * 36 + s];
    const double tol = 128.0 * n * 2.2204460492503131e-16;
    if (!isfinite(scale)) { atomicMax(negative, c.comp_id); return; }
    for (int j = 0; j < n; ++j) for (int k = 0; k < n; ++k) {
        const double a = gram[start+6*j+k], b = gram[start+6*k+j];
        if (!isfinite(a) || !isfinite(b)) { atomicMax(negative, c.comp_id); return; }
        g[j][k] = scale > 0.0 ? 0.5 * (a / scale + b / scale) : 0.0;
    }
    symmetric_eigen_6x6(g, n, values, axes);
    for (int k = 0; k < n; ++k)
        if (!isfinite(values[k]) || values[k] < -tol) atomicMax(negative, c.comp_id);
    for (int i = 0; i < n; ++i) for (int j = 0; j < n; ++j) {
        double p = 0.0, inv = 0.0;
        for (int k = 0; k < n; ++k) {
            const double ij = axes[i][k] * axes[j][k];
            if (fabs(values[k]) <= tol) p += ij;
            if (values[k] > tol) inv += ij / (values[k] * scale);
        }
        null_projector[start + 6*i + j] = p;
        stiff_inverse[start + 6*i + j] = inv;
    }
}

__global__ void rbm_transform_coefficients(const RbmComponentBasis *components, uint32_t count,
    const double *transform, double *dots)
{
    const uint32_t s = blockIdx.x * blockDim.x + threadIdx.x;
    if (s >= count) return;
    const auto c = components[s];
    double original[6];
    for (uint32_t i = 0; i < c.n_modes; ++i) original[i] = dots[c.first_mode+i];
    for (uint32_t i = 0; i < c.n_modes; ++i) {
        double sum = 0.0;
        for (uint32_t j = 0; j < c.n_modes; ++j) sum += transform[size_t(s)*36 + 6*i+j] * original[j];
        dots[c.first_mode+i] = sum;
    }
}

__global__ void rbm_check_load_kernel(const RbmComponentBasis *components, uint32_t count,
    uint32_t total_modes, const double *dots, int *bad_component)
{
    const uint32_t s = blockIdx.x * blockDim.x + threadIdx.x;
    if (s >= count) return;
    const auto comp = components[s];
    const double load_norm = sqrt(dots[total_modes + s]);
    double defect = 0.0;
    for (uint32_t m = 0; m < comp.n_modes; ++m) {
        defect = hypot(defect, dots[comp.first_mode + m]);
    }
    if (!isfinite(load_norm) || !isfinite(defect) || defect > 1e-6 * load_norm + 1e-22) {
        atomicMax(bad_component, comp.comp_id);
    }
}

__global__ void permute_vec_and_zero_pins_kernel(
    const double *__restrict__ src,
    const int32_t *__restrict__ perm,
    const int32_t *__restrict__ pinned_flags,
    uint32_t n_dof,
    double *__restrict__ dst_perm)
{
    const uint32_t d = blockIdx.x * blockDim.x + threadIdx.x;
    if (d >= n_dof) return;
    const int32_t pd = perm[d];
    dst_perm[pd] = (pinned_flags != nullptr && pinned_flags[d] != 0) ? 0.0 : src[d];
}

__global__ void unpermute_vec_kernel(
    const double *__restrict__ src_perm,
    const int32_t *__restrict__ inv_perm,
    uint32_t n_dof,
    double *__restrict__ dst)
{
    const uint32_t pd = blockIdx.x * blockDim.x + threadIdx.x;
    if (pd >= n_dof) return;
    dst[inv_perm[pd]] = src_perm[pd];
}

__global__ void cudss_residual_vec_kernel(
    const double *__restrict__ b,
    const double *__restrict__ kx,
    uint32_t n_dof,
    double *__restrict__ r_out)
{
    const uint32_t d = blockIdx.x * blockDim.x + threadIdx.x;
    if (d < n_dof) r_out[d] = b[d] - kx[d];
}

__global__ void cudss_dot_kernel(
    const double *__restrict__ a,
    const double *__restrict__ b,
    uint32_t n_dof,
    double *__restrict__ out_sum)
{
    __shared__ double ssum[256];
    const uint32_t d = blockIdx.x * blockDim.x + threadIdx.x;
    ssum[threadIdx.x] = (d < n_dof) ? (a[d] * b[d]) : 0.0;
    __syncthreads();
    for (uint32_t s = 128u; s > 0u; s >>= 1u) {
        if (threadIdx.x < s) ssum[threadIdx.x] += ssum[threadIdx.x + s];
        __syncthreads();
    }
    if (threadIdx.x == 0u) atomicAdd(out_sum, ssum[0]);
}

__global__ void cudss_pcg_update_xr_kernel(
    const double *__restrict__ p,
    const double *__restrict__ ap,
    double alpha,
    uint32_t n_dof,
    double *__restrict__ x,
    double *__restrict__ r,
    double *__restrict__ out_r2)
{
    __shared__ double ssum[256];
    const uint32_t d = blockIdx.x * blockDim.x + threadIdx.x;
    double rv = 0.0;
    if (d < n_dof) {
        x[d] += alpha * p[d];
        const double ri = r[d] - alpha * ap[d];
        r[d] = ri;
        rv = ri * ri;
    }
    ssum[threadIdx.x] = rv;
    __syncthreads();
    for (uint32_t s = 128u; s > 0u; s >>= 1u) {
        if (threadIdx.x < s) ssum[threadIdx.x] += ssum[threadIdx.x + s];
        __syncthreads();
    }
    if (threadIdx.x == 0u) atomicAdd(out_r2, ssum[0]);
}

__global__ void cudss_pcg_update_p_kernel(
    const double *__restrict__ z,
    double beta,
    uint32_t n_dof,
    double *__restrict__ p)
{
    const uint32_t d = blockIdx.x * blockDim.x + threadIdx.x;
    if (d < n_dof) p[d] = z[d] + beta * p[d];
}

/* ── Mixed u-p Saddle-Point Device Kernels (zero step allocations!) ── */

/* Assemble scaled pressure Dirichlet RHS: F_p[p] = +alpha_p * V_c * div_h(u_D)_c. */
__global__ void mixed_assemble_fp_dirichlet_kernel(
    const PaddedGridDims dims,
    const int32_t *__restrict__ p_idx_to_cell,
    uint32_t n_p,
    const DeviceFaceInfo *__restrict__ faces_x,
    const DeviceFaceInfo *__restrict__ faces_y,
    const DeviceFaceInfo *__restrict__ faces_z,
    double alpha_p,
    double *__restrict__ out_fp)
{
    const uint32_t p = blockIdx.x * blockDim.x + threadIdx.x;
    if (p >= n_p) return;
    const uint64_t c = static_cast<uint64_t>(p_idx_to_cell[p]);
    const uint32_t ix = static_cast<uint32_t>(c % dims.nx);
    const uint32_t iy = static_cast<uint32_t>((c / dims.nx) % dims.ny);
    const uint32_t iz = static_cast<uint32_t>(c / (static_cast<uint64_t>(dims.nx) * dims.ny));
    const uint32_t ixp = dims.periodic[0] ? ((ix + 1u) % dims.nx) : (ix + 1u);
    const uint32_t iyp = dims.periodic[1] ? ((iy + 1u) % dims.ny) : (iy + 1u);
    const uint32_t izp = dims.periodic[2] ? ((iz + 1u) % dims.nz) : (iz + 1u);

    auto dir_fx = [&](uint32_t x_) -> double {
        const uint64_t f = (static_cast<uint64_t>(iz) * dims.ny + iy) * dims.fx_nx + x_;
        return (faces_x[f].active && faces_x[f].is_dirichlet) ? faces_x[f].dirichlet_value : 0.0;
    };
    auto dir_fy = [&](uint32_t y_) -> double {
        const uint64_t f = (static_cast<uint64_t>(iz) * dims.fy_ny + y_) * dims.nx + ix;
        return (faces_y[f].active && faces_y[f].is_dirichlet) ? faces_y[f].dirichlet_value : 0.0;
    };
    auto dir_fz = [&](uint32_t z_) -> double {
        const uint64_t f = (static_cast<uint64_t>(z_) * dims.ny + iy) * dims.nx + ix;
        return (faces_z[f].active && faces_z[f].is_dirichlet) ? faces_z[f].dirichlet_value : 0.0;
    };

    const double div_ud =
        (dir_fx(ixp) - dir_fx(ix)) * dims.inv_dx +
        (dir_fy(iyp) - dir_fy(iy)) * dims.inv_dy +
        (dir_fz(izp) - dir_fz(iz)) * dims.inv_dz;
    out_fp[p] = alpha_p * dims.vc * div_ud;
}

/* Add +alpha_p * (B^T * P_tilde) to displacement block y_u[0..n_u-1]. */
__global__ void mixed_apply_bt_add_kernel(
    const PaddedGridDims dims,
    const uint8_t *__restrict__ dof_axis,
    const int32_t *__restrict__ dof_face_idx,
    const DeviceFaceInfo *__restrict__ faces_x,
    const DeviceFaceInfo *__restrict__ faces_y,
    const DeviceFaceInfo *__restrict__ faces_z,
    const int32_t *__restrict__ cell_to_p_idx,
    const double *__restrict__ p_tilde,
    double alpha_p,
    uint32_t n_u,
    double *__restrict__ y_u)
{
    const uint32_t d = blockIdx.x * blockDim.x + threadIdx.x;
    if (d >= n_u) return;
    const uint8_t ax = dof_axis[d];
    const int32_t f = dof_face_idx[d];
    const DeviceFaceInfo &info = (ax == 0u) ? faces_x[f] : ((ax == 1u) ? faces_y[f] : faces_z[f]);
    const double area = dims.vc * ((ax == 0u) ? dims.inv_dx : ((ax == 1u) ? dims.inv_dy : dims.inv_dz));
    const int32_t pp = (info.c_plus >= 0) ? cell_to_p_idx[info.c_plus] : -1;
    const int32_t pm = (info.c_minus >= 0) ? cell_to_p_idx[info.c_minus] : -1;
    const double vp = (pp >= 0) ? p_tilde[pp] : 0.0;
    const double vm = (pm >= 0) ? p_tilde[pm] : 0.0;
    y_u[d] += alpha_p * area * (vp - vm);
}

/* Evaluate pressure block y_p[p] = alpha_p * (B U)_p - alpha_p^2 * (V_c / lambda_split) * P_tilde[p]. */
__global__ void mixed_apply_b_minus_cpp_kernel(
    const PaddedGridDims dims,
    const int32_t *__restrict__ p_idx_to_cell,
    const uint16_t *__restrict__ mat_mask,
    const DeviceElasticMaterial *__restrict__ materials,
    const double *__restrict__ ux,
    const double *__restrict__ uy,
    const double *__restrict__ uz,
    const double *__restrict__ p_tilde,
    double alpha_p,
    uint32_t n_p,
    double *__restrict__ y_p)
{
    const uint32_t p = blockIdx.x * blockDim.x + threadIdx.x;
    if (p >= n_p) return;
    const uint64_t c = static_cast<uint64_t>(p_idx_to_cell[p]);
    const uint16_t mid = mat_mask[c];
    const uint32_t ix = static_cast<uint32_t>(c % dims.nx);
    const uint32_t iy = static_cast<uint32_t>((c / dims.nx) % dims.ny);
    const uint32_t iz = static_cast<uint32_t>(c / (static_cast<uint64_t>(dims.nx) * dims.ny));
    const uint32_t ixp = dims.periodic[0] ? ((ix + 1u) % dims.nx) : (ix + 1u);
    const uint32_t iyp = dims.periodic[1] ? ((iy + 1u) % dims.ny) : (iy + 1u);
    const uint32_t izp = dims.periodic[2] ? ((iz + 1u) % dims.nz) : (iz + 1u);

    const double div_u =
        (ux[dims.idx_fx_xyz(ixp, iy, iz)] - ux[dims.idx_fx_xyz(ix, iy, iz)]) * dims.inv_dx +
        (uy[dims.idx_fy_xyz(ix, iyp, iz)] - uy[dims.idx_fy_xyz(ix, iy, iz)]) * dims.inv_dy +
        (uz[dims.idx_fz_xyz(ix, iy, izp)] - uz[dims.idx_fz_xyz(ix, iy, iz)]) * dims.inv_dz;
    const double lam = (mid != 0u && materials[mid].lambda_split > 0.0) ? materials[mid].lambda_split : 1.0e30;
    y_p[p] = -alpha_p * dims.vc * div_u - (alpha_p * alpha_p * dims.vc / lam) * p_tilde[p];
}

/* Scatter unscaled physical pressure p_c = alpha_p * P_tilde[p] onto full cell grid (0 on air). */
__global__ void mixed_scatter_cell_pressure_kernel(
    const int32_t *__restrict__ cell_to_p_idx,
    const double *__restrict__ p_tilde,
    double alpha_p,
    uint64_t n_cells,
    double *__restrict__ out_cell_pressure)
{
    const uint64_t c = static_cast<uint64_t>(blockIdx.x) * blockDim.x + threadIdx.x;
    if (c >= n_cells) return;
    const int32_t p = cell_to_p_idx[c];
    out_cell_pressure[c] = (p >= 0) ? (alpha_p * p_tilde[p]) : 0.0;
}

__global__ void gmres_scale_copy_kernel(
    const double *__restrict__ src,
    double scale,
    uint32_t n,
    double *__restrict__ dst)
{
    const uint32_t i = blockIdx.x * blockDim.x + threadIdx.x;
    if (i < n) dst[i] = scale * src[i];
}

__global__ void gmres_axpy_kernel(
    const double *__restrict__ x,
    double alpha,
    uint32_t n,
    double *__restrict__ y)
{
    const uint32_t i = blockIdx.x * blockDim.x + threadIdx.x;
    if (i < n) y[i] += alpha * x[i];
}

/* Evaluate rigid-body candidate mode `kind` (0..2 = tx,ty,tz; 3..5 = rx,ry,rz) at (pos, axis) */
static double eval_rbm_candidate(
    int kind, uint8_t axis, const double pos[3], const double center[3], double span)
{
    if (kind == 0) return (axis == 0u) ? 1.0 : 0.0;
    if (kind == 1) return (axis == 1u) ? 1.0 : 0.0;
    if (kind == 2) return (axis == 2u) ? 1.0 : 0.0;
    if (kind == 3) {
        if (axis == 1u) return -(pos[2] - center[2]) / span;
        if (axis == 2u) return +(pos[1] - center[1]) / span;
        return 0.0;
    }
    if (kind == 4) {
        if (axis == 0u) return +(pos[2] - center[2]) / span;
        if (axis == 2u) return -(pos[0] - center[0]) / span;
        return 0.0;
    }
    if (kind == 5) {
        if (axis == 0u) return -(pos[1] - center[1]) / span;
        if (axis == 1u) return +(pos[0] - center[0]) / span;
        return 0.0;
    }
    return 0.0;
}

static void edge_world_coords(
    const ElastodynamicsDeviceWorkspace &ws, uint8_t fam, uint64_t ei, double pos[3])
{
    const uint32_t ex = ws.edge_dims[fam][0];
    const uint32_t ey = ws.edge_dims[fam][1];
    const uint32_t ix = static_cast<uint32_t>(ei % ex);
    const uint32_t iy = static_cast<uint32_t>((ei / ex) % ey);
    const uint32_t iz = static_cast<uint32_t>(ei / (static_cast<uint64_t>(ex) * ey));
    pos[0] = ws.origin[0] + (ix + ((fam == kEdgeYz) ? 0.5 : 0.0)) * ws.dx;
    pos[1] = ws.origin[1] + (iy + ((fam == kEdgeXz) ? 0.5 : 0.0)) * ws.dy;
    pos[2] = ws.origin[2] + (iz + ((fam == kEdgeXy) ? 0.5 : 0.0)) * ws.dz;
}

} // namespace

/* Matrix-free O(N) Multi-Component RBM Nullspace Discovery:
 * Computes exact per-component rigid-body modes purely from active face/edge
 * Dirichlet constraints and periodic axes — ZERO host stiffness matrix assembly! */
bool elasto_rbm_build(Context &ctx) {
    auto *ws = ctx.elasto_ws;
    if (ws == nullptr || ws->n_dof == 0u) return true;
    elasto_rbm_free(ctx);

    /* Determine number of connected components from face metadata */
    int32_t max_comp = -1;
    for (uint32_t d = 0; d < ws->n_dof; ++d) {
        const uint8_t ax = ws->h_dof_axis[d];
        const int32_t f = ws->h_dof_face_idx[d];
        const int32_t cid = (ax == 0u) ? ws->h_faces_x[f].comp_id
                          : ((ax == 1u) ? ws->h_faces_y[f].comp_id : ws->h_faces_z[f].comp_id);
        max_comp = std::max(max_comp, cid);
    }
    const int32_t n_comp = max_comp + 1;
    if (n_comp <= 0) return true;

    const double h_min = std::max(std::min(ws->dx, std::min(ws->dy, ws->dz)), 1.0e-30);

    /* Precompute DOF world positions and component IDs, and cell -> comp_id map */
    std::vector<double> dof_px(ws->n_dof), dof_py(ws->n_dof), dof_pz(ws->n_dof);
    std::vector<int32_t> dof_comp(ws->n_dof, -1);
    for (uint32_t d = 0; d < ws->n_dof; ++d) {
        const uint8_t ax = ws->h_dof_axis[d];
        const int32_t f = ws->h_dof_face_idx[d];
        double pos[3]; uint32_t ijk[3];
        face_world_coords(*ws, ax, f, pos, ijk);
        dof_px[d] = pos[0]; dof_py[d] = pos[1]; dof_pz[d] = pos[2];
        dof_comp[d] = (ax == 0u) ? ws->h_faces_x[f].comp_id
                    : ((ax == 1u) ? ws->h_faces_y[f].comp_id : ws->h_faces_z[f].comp_id);
    }

    std::vector<int32_t> cell_comp(ws->n_cells, -1);
    auto register_face_cells = [&](const std::vector<DeviceFaceInfo> &faces) {
        for (const auto &fi : faces) {
            if (!fi.active || fi.comp_id < 0) continue;
            if (fi.c_minus >= 0) cell_comp[fi.c_minus] = fi.comp_id;
            if (fi.c_plus >= 0) cell_comp[fi.c_plus] = fi.comp_id;
        }
    };
    register_face_cells(ws->h_faces_x);
    register_face_cells(ws->h_faces_y);
    register_face_cells(ws->h_faces_z);

    /* Collect Dirichlet constraint points (axis, pos[3]) per component in O(N) */
    struct DirConstraint {
        uint8_t axis;
        double pos[3];
    };
    std::vector<std::vector<DirConstraint>> comp_dir_constraints(static_cast<size_t>(n_comp));
    auto collect_dir_faces = [&](uint8_t ax, const std::vector<DeviceFaceInfo> &faces) {
        for (size_t f = 0; f < faces.size(); ++f) {
            const auto &fi = faces[f];
            if (!fi.active || !fi.is_dirichlet) continue;
            int32_t cid = fi.comp_id;
            if (cid < 0 && fi.c_minus >= 0) cid = cell_comp[fi.c_minus];
            if (cid < 0 && fi.c_plus >= 0) cid = cell_comp[fi.c_plus];
            if (cid < 0 || cid >= n_comp) continue;
            double pos[3]; uint32_t ijk[3];
            face_world_coords(*ws, ax, static_cast<int32_t>(f), pos, ijk);
            comp_dir_constraints[cid].push_back({ax, {pos[0], pos[1], pos[2]}});
        }
    };
    collect_dir_faces(0u, ws->h_faces_x);
    collect_dir_faces(1u, ws->h_faces_y);
    if (!ws->plane_stress_2d) collect_dir_faces(2u, ws->h_faces_z);

    /* Also collect tangential Dirichlet constraints on boundary edges (DirichletQ / DirichletP / CornerBothDirichlet) */
    for (uint8_t fam = 0u; fam < 3u; ++fam) {
        if (ws->plane_stress_2d && fam != kEdgeXy) continue;
        const uint8_t p = (fam == kEdgeYz) ? 1u : 0u;
        const uint8_t q = (fam == kEdgeXy) ? 1u : 2u;
        for (size_t ei = 0; ei < ws->h_edges[fam].size(); ++ei) {
            const auto &e = ws->h_edges[fam][ei];
            const bool dir_p = (e.kind == kEdgeDirichletQ || e.kind == kEdgeCornerBothDirichlet);
            const bool dir_q = (e.kind == kEdgeDirichletP || e.kind == kEdgeCornerBothDirichlet);
            if (!dir_p && !dir_q) continue;
            double pos[3];
            edge_world_coords(*ws, fam, ei, pos);
            for (uint8_t k = 0; k < e.n_mech; ++k) {
                const int32_t c = e.cells[k];
                if (c < 0) continue;
                const int32_t cid = cell_comp[c];
                if (cid < 0 || cid >= n_comp) continue;
                if (dir_p) comp_dir_constraints[cid].push_back({p, {pos[0], pos[1], pos[2]}});
                if (dir_q) comp_dir_constraints[cid].push_back({q, {pos[0], pos[1], pos[2]}});
            }
        }
    }

    auto dot_vec = [](const std::vector<double> &a, const std::vector<double> &b) -> double {
        double s = 0.0;
        for (size_t i = 0; i < a.size(); ++i) s += a[i] * b[i];
        return s;
    };

    std::vector<std::vector<uint32_t>> component_dofs(n_comp);
    for (uint32_t d = 0; d < ws->n_dof; ++d) {
        if (dof_comp[d] >= 0) component_dofs[dof_comp[d]].push_back(d);
    }
    auto &rbm = ws->rbm;
    std::vector<double> packed;
    std::vector<uint32_t> indices;
    std::vector<RbmTile> tiles;
    std::vector<RbmComponentBasis> components;
    const int cand_3d[6] = {0, 1, 2, 3, 4, 5};
    const int cand_2d[3] = {0, 1, 5};
    const int *cands = ws->plane_stress_2d ? cand_2d : cand_3d;
    const int n_cands = ws->plane_stress_2d ? 3 : 6;

    for (int32_t comp = 0; comp < n_comp; ++comp) {
        double center[3] = {0.0, 0.0, 0.0};
        double bmin[3] = {1e300, 1e300, 1e300};
        double bmax[3] = {-1e300, -1e300, -1e300};
        const auto &indices_s = component_dofs[comp];
        const size_t cnt = indices_s.size();
        for (const uint32_t d : indices_s) {
            center[0] += dof_px[d]; center[1] += dof_py[d]; center[2] += dof_pz[d];
            bmin[0] = std::min(bmin[0], dof_px[d]); bmax[0] = std::max(bmax[0], dof_px[d]);
            bmin[1] = std::min(bmin[1], dof_py[d]); bmax[1] = std::max(bmax[1], dof_py[d]);
            bmin[2] = std::min(bmin[2], dof_pz[d]); bmax[2] = std::max(bmax[2], dof_pz[d]);
        }
        if (cnt == 0) continue;
        center[0] /= static_cast<double>(cnt);
        center[1] /= static_cast<double>(cnt);
        center[2] /= static_cast<double>(cnt);
        const double span = std::max(h_min, std::max(bmax[0] - bmin[0],
                                                     std::max(bmax[1] - bmin[1], bmax[2] - bmin[2])));

        /* Build constraint Gram matrix G_bc[ck_a][ck_b] directly over Dirichlet constraints + periodic seam jumps! */
        double g_mat[6][6]{};
        for (const auto &dc : comp_dir_constraints[comp]) {
            double vals[6]{};
            for (int ck = 0; ck < n_cands; ++ck) {
                vals[ck] = eval_rbm_candidate(cands[ck], dc.axis, dc.pos, center, span);
            }
            for (int a = 0; a < n_cands; ++a) {
                for (int b = a; b < n_cands; ++b) {
                    const double add = vals[a] * vals[b];
                    g_mat[a][b] += add;
                    if (a != b) g_mat[b][a] += add;
                }
            }
        }
        /* Periodic seam jumps strictly forbid rotations in any plane containing a periodic axis */
        for (int ck = 0; ck < n_cands; ++ck) {
            const int kind = cands[ck];
            bool forbidden_by_pbc = false;
            if (kind == 3 && (ws->periodic[1] || ws->periodic[2])) forbidden_by_pbc = true;
            if (kind == 4 && (ws->periodic[0] || ws->periodic[2])) forbidden_by_pbc = true;
            if (kind == 5 && (ws->periodic[0] || ws->periodic[1])) forbidden_by_pbc = true;
            if (forbidden_by_pbc) g_mat[ck][ck] += 1.0;
        }

        double trace = 0.0;
        for (int a = 0; a < n_cands; ++a) trace += g_mat[a][a];
        const double zero_eig_tol = 1.0e-11 * std::max(trace, 1.0);

        double eigs[6]{}, evecs[6][6]{};
        symmetric_eigen_6x6(g_mat, n_cands, eigs, evecs);

        std::vector<std::vector<double>> modes;
        for (int k = 0; k < n_cands; ++k) {
            if (std::fabs(eigs[k]) <= zero_eig_tol) {
                std::vector<double> mode(cnt);
                for (size_t j = 0; j < cnt; ++j) {
                    const uint32_t d = indices_s[j];
                    const double pos[3] = {dof_px[d], dof_py[d], dof_pz[d]};
                    double val = 0.0;
                    for (int a = 0; a < n_cands; ++a) {
                        const double w = evecs[a][k];
                        if (w != 0.0) {
                            val += w * eval_rbm_candidate(cands[a], ws->h_dof_axis[d], pos, center, span);
                        }
                    }
                    mode[j] = val;
                }
                /* Orthonormalize against already discovered modes */
                for (const auto &prev : modes) {
                    const double dp = dot_vec(mode, prev);
                    for (size_t j = 0; j < cnt; ++j) mode[j] -= dp * prev[j];
                }
                const double nrm = std::sqrt(dot_vec(mode, mode));
                if (nrm > 1.0e-12) {
                    const double inv = 1.0 / nrm;
                    for (double &x : mode) x *= inv;
                    modes.push_back(std::move(mode));
                }
            }
        }
        if (modes.empty()) continue;
        const uint32_t nc = static_cast<uint32_t>(cnt);
        const uint32_t nm = static_cast<uint32_t>(modes.size());
        const uint32_t c = static_cast<uint32_t>(components.size());
        components.push_back({comp, static_cast<uint32_t>(indices.size()), nc,
                              rbm.total_modes, nm, static_cast<uint64_t>(packed.size())});
        rbm.total_modes += nm;
        indices.insert(indices.end(), indices_s.begin(), indices_s.end());
        for (size_t j = 0; j < cnt; j += kRbmThreads) {
            tiles.push_back({c, static_cast<uint32_t>(j)});
        }
        for (const auto &mode : modes) packed.insert(packed.end(), mode.begin(), mode.end());

        // Pivot each local basis in place after saving its orthonormal columns.
        for (size_t k = 0; k < modes.size(); ++k) {
            const auto &q = modes[k];
            const size_t pivot = std::max_element(q.begin(), q.end(), [](double x, double y) {
                return std::abs(x) < std::abs(y);
            }) - q.begin();
            rbm.pinned_dofs.push_back(static_cast<int32_t>(indices_s[pivot]));
            for (size_t m = k + 1; m < modes.size(); ++m) {
                const double factor = modes[m][pivot] / q[pivot];
                for (size_t j = 0; j < cnt; ++j) modes[m][j] -= factor * q[j];
            }
        }
    }

    rbm.has_any = !components.empty();
    if (!rbm.has_any) return true;
    rbm.n_tiles = static_cast<uint32_t>(tiles.size());
    rbm.n_components = static_cast<uint32_t>(components.size());
    auto alloc = [&](auto **ptr, size_t bytes) {
        const auto err = context_gpu_workspace_cuda_malloc(ctx, reinterpret_cast<void **>(ptr), bytes);
        if (err != cudaSuccess) set_cudss_cuda_error(ctx, "rbm.allocate", err);
        return err == cudaSuccess;
    };
    auto upload = [&](auto **ptr, const auto &host) {
        const size_t bytes = host.size() * sizeof(host[0]);
        if (!alloc(ptr, bytes)) return false;
        const auto err = fullmag_fdm_receipt_cuda_memcpy(ctx, *ptr, host.data(), bytes, cudaMemcpyHostToDevice);
        if (err != cudaSuccess) set_cudss_cuda_error(ctx, "rbm.upload", err);
        return err == cudaSuccess;
    };
    if (ws->include_rotation || ws->has_any_shape_rotation) {
        const size_t small_bytes = components.size() * 36 * sizeof(double);
        if (!alloc(&rbm.d_mode, size_t(ws->n_dof) * sizeof(double)) ||
            !alloc(&rbm.d_action, size_t(ws->n_dof) * sizeof(double)) ||
            !alloc(&rbm.d_gram, small_bytes + components.size() * sizeof(double)) || !alloc(&rbm.d_null_projector, small_bytes) ||
            !alloc(&rbm.d_stiff_inverse, small_bytes) || !alloc(&rbm.d_negative_curvature, sizeof(int))) return false;
        const auto err = cudaMemset(rbm.d_mode, 0, size_t(ws->n_dof) * sizeof(double));
        if (err != cudaSuccess) { set_cudss_cuda_error(ctx, "rbm.mode", err); return false; }
    }
    return upload(&rbm.d_components, components) && upload(&rbm.d_tiles, tiles) &&
           upload(&rbm.d_dofs, indices) && upload(&rbm.d_basis, packed) &&
           alloc(&rbm.d_dots, (size_t(rbm.total_modes) + components.size()) * sizeof(double)) &&
           alloc(&rbm.d_bad_component, sizeof(int));
}

void elasto_rbm_free(Context &ctx) {
    if (!ctx.elasto_ws) return;
    auto &r = ctx.elasto_ws->rbm;
    auto release = [&](auto *ptr) {
        if (ptr) (void)context_gpu_workspace_cuda_free(ctx, ptr);
    };
    release(r.d_components);
    release(r.d_tiles);
    release(r.d_dofs);
    release(r.d_basis);
    release(r.d_dots);
    release(r.d_bad_component);
    release(r.d_mode); release(r.d_action); release(r.d_gram); release(r.d_null_projector);
    release(r.d_stiff_inverse); release(r.d_negative_curvature);
    r = DeviceRbmNullspace{};
}

static bool rbm_dots(Context &ctx, const double *vec, bool include_norm, cudaStream_t stream,
                     const double *reference = nullptr) {
    auto &r = ctx.elasto_ws->rbm;
    const size_t count = size_t(r.total_modes) + (include_norm ? r.n_components : 0u);
    auto err = cudaMemsetAsync(r.d_dots, 0, count * sizeof(double), stream);
    if (err == cudaSuccess) {
        rbm_dots_kernel<<<r.n_tiles, kRbmThreads, 0, stream>>>(r.d_components, r.d_tiles,
            r.d_dofs, r.d_basis, vec, r.total_modes, include_norm, r.d_dots, reference);
        err = cudaGetLastError();
    }
    if (err != cudaSuccess) set_cudss_cuda_error(ctx, "rbm.dots", err);
    return err == cudaSuccess;
}

bool elasto_rbm_update_curvature(Context &ctx, cudaStream_t stream) {
    auto &r = ctx.elasto_ws->rbm;
    if (!r.d_gram) return true;
    const auto blocks = (r.n_components + 127) / 128;
    auto err = cudaMemsetAsync(r.d_negative_curvature, 0xff, sizeof(int), stream);
    if (err != cudaSuccess) { set_cudss_cuda_error(ctx, "rbm.curvature", err); return false; }
    const ElasticStiffnessModeId rbm_stiff_mode =
        (ctx.elasto_ws->use_mixed_up_incompressible && !ctx.elasto_ws->plane_stress_2d)
            ? kStiffReduced : kStiffFull;
    for (uint32_t k = 0; k < 6; ++k) {
        rbm_column_kernel<<<r.n_tiles,kRbmThreads,0,stream>>>(r.d_components, r.d_tiles,
            r.d_dofs, r.d_basis, k, r.d_mode);
        // The input is consumed by the scatter before the final gather on this stream,
        // so the active action can replace its column. No third DOF buffer is needed.
        if (!elasto_apply_stiffness_matvec_ex(ctx, r.d_mode, r.d_action, 0.0, stream, false, rbm_stiff_mode) ||
            !elasto_apply_stiffness_matvec_ex(ctx, r.d_mode, r.d_mode, 0.0, stream, true, rbm_stiff_mode) ||
            !rbm_dots(ctx, r.d_mode, true, stream, r.d_action)) return false;
        rbm_gram_column_kernel<<<blocks,128,0,stream>>>(r.d_components, r.n_components, r.d_dots,
            r.total_modes, k, r.d_gram);
    }
    rbm_classify_curvature_kernel<<<blocks,128,0,stream>>>(r.d_components, r.n_components, r.d_gram,
        r.d_null_projector, r.d_stiff_inverse, r.d_negative_curvature);
    err = cudaGetLastError();
    if (err != cudaSuccess) set_cudss_cuda_error(ctx, "rbm.classify", err);
    return err == cudaSuccess;
}

static void rbm_transform(const DeviceRbmNullspace &r, const double *matrix, cudaStream_t stream) {
    if (matrix) rbm_transform_coefficients<<<(r.n_components+127)/128,128,0,stream>>>(
        r.d_components, r.n_components, matrix, r.d_dots);
}

bool elasto_rbm_project_dof_vector(Context &ctx, double *d_vec, cudaStream_t stream) {
    if (!ctx.elasto_ws || !ctx.elasto_ws->rbm.has_any) return true;
    auto &r = ctx.elasto_ws->rbm;
    if (!rbm_dots(ctx, d_vec, false, stream)) return false;
    rbm_transform(r, r.d_null_projector, stream);
    rbm_subtract_kernel<<<r.n_tiles, kRbmThreads, 0, stream>>>(r.d_components, r.d_tiles,
        r.d_dofs, r.d_basis, r.d_dots, -1.0, d_vec);
    const auto err = cudaGetLastError();
    if (err != cudaSuccess) set_cudss_cuda_error(ctx, "rbm.project", err);
    return err == cudaSuccess;
}

bool elasto_rbm_finish_preconditioner(Context &ctx, const double *rhs, double *x, cudaStream_t stream) {
    if (!elasto_rbm_project_dof_vector(ctx, x, stream)) return false;
    auto &r = ctx.elasto_ws->rbm;
    if (!r.d_stiff_inverse) return true;
    if (!rbm_dots(ctx, rhs, false, stream)) return false;
    rbm_transform(r, r.d_stiff_inverse, stream);
    rbm_subtract_kernel<<<r.n_tiles,kRbmThreads,0,stream>>>(r.d_components, r.d_tiles,
        r.d_dofs, r.d_basis, r.d_dots, 1.0, x);
    const auto err = cudaGetLastError();
    if (err != cudaSuccess) set_cudss_cuda_error(ctx, "rbm.coarse_inverse", err);
    return err == cudaSuccess;
}

bool elasto_rbm_check_load(Context &ctx, const double *rhs, cudaStream_t stream) {
    if (!ctx.elasto_ws || !ctx.elasto_ws->rbm.has_any) return true;
    auto &r = ctx.elasto_ws->rbm;
    if (!rbm_dots(ctx, rhs, true, stream)) return false;
    rbm_transform(r, r.d_null_projector, stream);
    constexpr int sentinel = -1;
    auto err = cudaMemsetAsync(r.d_bad_component, 0xff, sizeof(int), stream);
    if (err == cudaSuccess) {
        rbm_check_load_kernel<<<(r.n_components + 255) / 256, 256, 0, stream>>>(
            r.d_components, r.n_components, r.total_modes, r.d_dots, r.d_bad_component);
        err = cudaGetLastError();
    }
    int bad = sentinel, negative = sentinel;
    if (err == cudaSuccess && r.d_negative_curvature) err = fullmag_fdm_receipt_cuda_memcpy_async(
        ctx, &negative, r.d_negative_curvature, sizeof(int), cudaMemcpyDeviceToHost, stream);
    if (err == cudaSuccess) err = fullmag_fdm_receipt_cuda_memcpy_async(
        ctx, &bad, r.d_bad_component, sizeof(int), cudaMemcpyDeviceToHost, stream);
    if (err == cudaSuccess) err = cudaStreamSynchronize(stream);
    if (err != cudaSuccess) { set_cudss_cuda_error(ctx, "rbm.check_load", err); return false; }
    fullmag_fdm_record_control_scalar_d2h(ctx, (r.d_negative_curvature ? 2 : 1) * sizeof(int));
    fullmag_fdm_record_control_scalar_host_sync(ctx);
    if (negative != sentinel) {
        ctx.last_error = "quasistatic rotational instability on component " + std::to_string(negative);
        return false;
    }
    if (bad == sentinel) return true;
    ctx.last_error = "quasistatic_fredholm_compatibility_failed: unbalanced force/torque on component " +
                     std::to_string(bad);
    return false;
}

/* Device helper buffer for pinned flags (stored alongside d_res_scratch or small alloc) */
namespace {
struct CudssPinnedExtra {
    int32_t *d_pinned_flags = nullptr;
};
} // namespace

bool elasto_cudss_init(Context &ctx, bool &resource_limited) {
    resource_limited = false;
    auto *ws = ctx.elasto_ws;
    if (ws == nullptr || ws->n_dof == 0u) return true;
#if !defined(FULLMAG_FDM_CUDSS_ENABLED) || !FULLMAG_FDM_CUDSS_ENABLED
    resource_limited = true;
    ctx.last_error = "fdm_mech_cudss_unavailable: libfullmag_fdm was built without cuDSS support";
    return false;
#else
    elasto_cudss_free(ctx);
    auto &cs = ws->cudss;
    const bool use_mixed = ws->use_mixed_up_incompressible && !ws->plane_stress_2d;
    const bool use_piezo = ws->piezo.active && !ws->plane_stress_2d && !use_mixed;
    const bool is_indefinite = use_mixed || use_piezo;
    cs.is_mixed_up = use_mixed;
    cs.is_piezo_coupled = use_piezo;
    cs.n_dof = ws->n_dof;

    std::vector<int32_t> h_p_idx_to_cell;
    std::vector<int32_t> h_cell_to_p_idx;
    uint32_t n_p = 0u;
    uint32_t n_phi = 0u;
    double alpha_p = 1.0;
    double alpha_phi = 1.0;
    if (use_mixed) {
        h_cell_to_p_idx.assign(ws->n_cells, -1);
        double mu_sum = 0.0;
        for (uint64_t c = 0; c < ws->n_cells; ++c) {
            const uint16_t mid = ws->h_material_id_mask[c];
            if (mid == 0u) continue;
            h_cell_to_p_idx[c] = static_cast<int32_t>(h_p_idx_to_cell.size());
            h_p_idx_to_cell.push_back(static_cast<int32_t>(c));
            mu_sum += ws->h_materials[mid].mu_eff;
        }
        n_p = static_cast<uint32_t>(h_p_idx_to_cell.size());
        const double mu_ref = (n_p > 0u) ? (mu_sum / static_cast<double>(n_p)) : 1.0;
        const double h_ref = std::cbrt(std::max(ws->vc, 1.0e-90));
        alpha_p = mu_ref / std::max(h_ref, 1.0e-30);
    } else if (use_piezo) {
        n_phi = ws->piezo.n_dof;
        double mu_sum = 0.0, eps_sum = 0.0;
        uint64_t pcnt = 0u;
        for (const auto &cd : ws->piezo.h_cells) {
            const uint16_t mid = ws->h_material_id_mask[cd.cell_idx];
            if (mid == 0u) continue;
            mu_sum += ws->h_materials[mid].mu_eff;
            const auto &pm = ws->piezo.h_materials[mid];
            eps_sum += (pm.eps_s[0][0] + pm.eps_s[1][1] + pm.eps_s[2][2]) / 3.0;
            pcnt += 1u;
        }
        const double mu_ref = (pcnt > 0u) ? (mu_sum / static_cast<double>(pcnt)) : 1.0e10;
        const double eps_ref = (pcnt > 0u) ? (eps_sum / static_cast<double>(pcnt)) : 8.8541878128e-12;
        alpha_phi = std::sqrt(std::max(mu_ref, 1.0) / std::max(eps_ref, 1.0e-30));
    }
    const uint32_t extra_dofs = use_mixed ? n_p : n_phi;
    const uint64_t n_tot64 = static_cast<uint64_t>(ws->n_dof) + static_cast<uint64_t>(extra_dofs);
    if (n_tot64 > static_cast<uint64_t>(INT32_MAX)) {
        resource_limited = true;
        ctx.last_error = "fdm_mech_cudss: row count exceeds the 32-bit CSR index range";
        return false;
    }
    const uint32_t n_tot = static_cast<uint32_t>(n_tot64);
    cs.n_p_dof = n_p;
    cs.n_phi_dof = n_phi;
    cs.n_tot_dof = n_tot;
    cs.alpha_p = alpha_p;
    cs.alpha_phi = alpha_phi;

    /* 1. Assemble exact host stiffness matrix K_h (or mixed u-p / coupled piezo saddle point) */
    HostSymMatrix k_host = assemble_host_stiffness_matrix(*ws, use_mixed, extra_dofs);
    if (use_piezo && n_phi > 0u) {
        const uint32_t nx = ws->nx, ny = ws->ny, nz = ws->nz;
        auto fx_dof = [&](uint32_t ix, uint32_t iy, uint32_t iz) -> int32_t {
            return ws->h_faces_x[(static_cast<uint64_t>(iz) * ny + iy) * ws->fx_nx + ix].dof_idx;
        };
        auto fy_dof = [&](uint32_t ix, uint32_t iy, uint32_t iz) -> int32_t {
            return ws->h_faces_y[(static_cast<uint64_t>(iz) * ws->fy_ny + iy) * nx + ix].dof_idx;
        };
        auto fz_dof = [&](uint32_t ix, uint32_t iy, uint32_t iz) -> int32_t {
            return ws->h_faces_z[(static_cast<uint64_t>(iz) * ny + iy) * nx + ix].dof_idx;
        };
        auto face_dof_of = [&](uint8_t ax, int32_t f) -> int32_t {
            if (f < 0) return -1;
            if (ax == 0u) return ws->h_faces_x[static_cast<size_t>(f)].dof_idx;
            if (ax == 1u) return ws->h_faces_y[static_cast<size_t>(f)].dof_idx;
            return ws->h_faces_z[static_cast<size_t>(f)].dof_idx;
        };
        const double inv_h[3] = {ws->inv_dx, ws->inv_dy, ws->inv_dz};

        auto collect_strain_u = [&](uint64_t c, int comp, int32_t dofs_out[16], double w_out[16]) -> int {
            const uint32_t ix = static_cast<uint32_t>(c % nx);
            const uint32_t iy = static_cast<uint32_t>((c / nx) % ny);
            const uint32_t iz = static_cast<uint32_t>(c / (static_cast<uint64_t>(nx) * ny));
            const uint32_t ixp = ws->periodic[0] ? ((ix + 1u) % nx) : (ix + 1u);
            const uint32_t iyp = ws->periodic[1] ? ((iy + 1u) % ny) : (iy + 1u);
            const uint32_t izp = ws->periodic[2] ? ((iz + 1u) % nz) : (iz + 1u);
            int cnt = 0;
            auto push_term = [&](int32_t d, double w) {
                if (d < 0 || w == 0.0) return;
                for (int k = 0; k < cnt; ++k) {
                    if (dofs_out[k] == d) { w_out[k] += w; return; }
                }
                if (cnt < 16) { dofs_out[cnt] = d; w_out[cnt] = w; ++cnt; }
            };
            if (comp == 0) {
                push_term(fx_dof(ix, iy, iz), -ws->inv_dx);
                push_term(fx_dof(ixp, iy, iz), +ws->inv_dx);
            } else if (comp == 1) {
                push_term(fy_dof(ix, iy, iz), -ws->inv_dy);
                push_term(fy_dof(ix, iyp, iz), +ws->inv_dy);
            } else if (comp == 2) {
                push_term(fz_dof(ix, iy, iz), -ws->inv_dz);
                push_term(fz_dof(ix, iy, izp), +ws->inv_dz);
            } else {
                const int fam = comp - 3;
                const uint8_t p = (fam == kEdgeYz) ? 1u : 0u;
                const uint8_t q = (fam == kEdgeXy) ? 1u : 2u;
                uint64_t eids[4];
                if (fam == kEdgeYz) {
                    auto e_yz = [&](uint32_t y_, uint32_t z_) -> uint64_t {
                        return (static_cast<uint64_t>(z_) * ws->fy_ny + y_) * nx + ix;
                    };
                    eids[0] = e_yz(iy, iz); eids[1] = e_yz(iyp, iz);
                    eids[2] = e_yz(iy, izp); eids[3] = e_yz(iyp, izp);
                } else if (fam == kEdgeXz) {
                    auto e_xz = [&](uint32_t x_, uint32_t z_) -> uint64_t {
                        return (static_cast<uint64_t>(z_) * ny + iy) * ws->fx_nx + x_;
                    };
                    eids[0] = e_xz(ix, iz); eids[1] = e_xz(ixp, iz);
                    eids[2] = e_xz(ix, izp); eids[3] = e_xz(ixp, izp);
                } else {
                    auto e_xy = [&](uint32_t x_, uint32_t y_) -> uint64_t {
                        return (static_cast<uint64_t>(iz) * ws->fy_ny + y_) * ws->fx_nx + x_;
                    };
                    eids[0] = e_xy(ix, iy); eids[1] = e_xy(ixp, iy);
                    eids[2] = e_xy(ix, iyp); eids[3] = e_xy(ixp, iyp);
                }
                const double scale = 0.25;
                for (int k = 0; k < 4; ++k) {
                    const auto &e = ws->h_edges[fam][eids[k]];
                    if (e.kind == kEdgeAir || e.kind == kEdgeGhostQ || e.kind == kEdgeGhostP ||
                        e.kind == kEdgeCornerBothFree) continue;
                    if (e.kind == kEdgeInterior || e.kind == kEdgeDirichletP) {
                        if (e.f_p_m >= 0 && e.f_p_p >= 0) {
                            push_term(face_dof_of(p, e.f_p_m), -scale * inv_h[q]);
                            push_term(face_dof_of(p, e.f_p_p), +scale * inv_h[q]);
                        }
                    } else if (e.kind == kEdgeDirichletQ || e.kind == kEdgeCornerBothDirichlet) {
                        if (e.f_p_m >= 0) push_term(face_dof_of(p, e.f_p_m), -2.0 * scale * inv_h[q]);
                        else if (e.f_p_p >= 0) push_term(face_dof_of(p, e.f_p_p), +2.0 * scale * inv_h[q]);
                    }
                    if (e.kind == kEdgeInterior || e.kind == kEdgeDirichletQ) {
                        if (e.f_q_m >= 0 && e.f_q_p >= 0) {
                            push_term(face_dof_of(q, e.f_q_m), -scale * inv_h[p]);
                            push_term(face_dof_of(q, e.f_q_p), +scale * inv_h[p]);
                        }
                    } else if (e.kind == kEdgeDirichletP || e.kind == kEdgeCornerBothDirichlet) {
                        if (e.f_q_m >= 0) push_term(face_dof_of(q, e.f_q_m), -2.0 * scale * inv_h[p]);
                        else if (e.f_q_p >= 0) push_term(face_dof_of(q, e.f_q_p), +2.0 * scale * inv_h[p]);
                    }
                }
            }
            return cnt;
        };

        const double vc = ws->vc;
        const double ap = alpha_phi;
        const double ap2 = ap * ap;
        for (const auto &cd : ws->piezo.h_cells) {
            int32_t s_dofs[6][16]{};
            double s_w[6][16]{};
            int s_cnt[6]{};
            for (int I = 0; I < 6; ++I) {
                s_cnt[I] = collect_strain_u(cd.cell_idx, I, s_dofs[I], s_w[I]);
            }
            for (int I = 0; I < 6; ++I) {
                if (s_cnt[I] == 0) continue;
                for (int J = 0; J < 6; ++J) {
                    if (s_cnt[J] == 0 || cd.c_oc[I][J] == 0.0) continue;
                    k_host.add_bilinear(vc * cd.c_oc[I][J], s_dofs[I], s_w[I], s_cnt[I],
                                        s_dofs[J], s_w[J], s_cnt[J]);
                }
            }
            for (uint8_t a = 0; a < cd.k_count; ++a) {
                const uint8_t sa = cd.k_slots[a];
                const int32_t p_dofs[2] = {cd.slot_d0[sa], cd.slot_d1[sa]};
                const double p_w[2] = {cd.slot_w0[sa], cd.slot_w1[sa]};
                for (int I = 0; I < 6; ++I) {
                    if (s_cnt[I] == 0 || cd.p_tilde[sa][I] == 0.0) continue;
                    const double coeff = ap * vc * cd.p_tilde[sa][I];
                    for (int ku = 0; ku < s_cnt[I]; ++ku) {
                        const uint32_t du = static_cast<uint32_t>(s_dofs[I][ku]);
                        const double wu = s_w[I][ku];
                        for (int kp = 0; kp < 2; ++kp) {
                            const int32_t dp = p_dofs[kp];
                            if (dp < 0 || ws->piezo.h_is_gauge_pinned[static_cast<size_t>(dp)] != 0u) continue;
                            const uint32_t pr = ws->n_dof + static_cast<uint32_t>(dp);
                            const double val = coeff * wu * p_w[kp];
                            k_host.add(du, pr, val);
                            k_host.add(pr, du, val);
                        }
                    }
                }
            }
        }
        for (uint32_t r = 0; r < n_phi; ++r) {
            const int32_t beg = ws->piezo.h_full_row_ptr[r];
            const int32_t end = ws->piezo.h_full_row_ptr[r + 1u];
            for (int32_t p = beg; p < end; ++p) {
                const uint32_t col = static_cast<uint32_t>(ws->piezo.h_full_col_idx[static_cast<size_t>(p)]);
                k_host.add(ws->n_dof + r, ws->n_dof + col, -ap2 * ws->piezo.h_full_vals[static_cast<size_t>(p)]);
            }
        }
    }
    if (use_mixed && n_p > 0u) {
        const uint32_t nx = ws->nx, ny = ws->ny, nz = ws->nz;
        auto fx_dof = [&](uint32_t ix, uint32_t iy, uint32_t iz) -> int32_t {
            const uint64_t f = (static_cast<uint64_t>(iz) * ny + iy) * ws->fx_nx + ix;
            return ws->h_faces_x[f].dof_idx;
        };
        auto fy_dof = [&](uint32_t ix, uint32_t iy, uint32_t iz) -> int32_t {
            const uint64_t f = (static_cast<uint64_t>(iz) * ws->fy_ny + iy) * nx + ix;
            return ws->h_faces_y[f].dof_idx;
        };
        auto fz_dof = [&](uint32_t ix, uint32_t iy, uint32_t iz) -> int32_t {
            const uint64_t f = (static_cast<uint64_t>(iz) * ny + iy) * nx + ix;
            return ws->h_faces_z[f].dof_idx;
        };
        const double area_x = ws->vc * ws->inv_dx;
        const double area_y = ws->vc * ws->inv_dy;
        const double area_z = ws->vc * ws->inv_dz;
        for (uint32_t p = 0u; p < n_p; ++p) {
            const uint64_t c = static_cast<uint64_t>(h_p_idx_to_cell[p]);
            const uint16_t mid = ws->h_material_id_mask[c];
            const auto &m = ws->h_materials[mid];
            const uint32_t ix = static_cast<uint32_t>(c % nx);
            const uint32_t iy = static_cast<uint32_t>((c / nx) % ny);
            const uint32_t iz = static_cast<uint32_t>(c / (static_cast<uint64_t>(nx) * ny));
            const uint32_t ixp = ws->periodic[0] ? ((ix + 1u) % nx) : (ix + 1u);
            const uint32_t iyp = ws->periodic[1] ? ((iy + 1u) % ny) : (iy + 1u);
            const uint32_t izp = ws->periodic[2] ? ((iz + 1u) % nz) : (iz + 1u);
            const uint32_t pr = ws->n_dof + p;

            const int32_t fdofs[6] = {
                fx_dof(ix, iy, iz), fx_dof(ixp, iy, iz),
                fy_dof(ix, iy, iz), fy_dof(ix, iyp, iz),
                fz_dof(ix, iy, iz), fz_dof(ix, iy, izp),
            };
            const double fw[6] = {
                +alpha_p * area_x, -alpha_p * area_x,
                +alpha_p * area_y, -alpha_p * area_y,
                +alpha_p * area_z, -alpha_p * area_z,
            };
            for (int k = 0; k < 6; ++k) {
                if (fdofs[k] >= 0) {
                    const uint32_t u_dof = static_cast<uint32_t>(fdofs[k]);
                    k_host.add(pr, u_dof, fw[k]);
                    k_host.add(u_dof, pr, fw[k]);
                }
            }
            const double lam = std::max(m.lambda_split, 1.0e-30);
            k_host.add(pr, pr, -(alpha_p * alpha_p) * (ws->vc / lam));
        }
    }

    /* Compute characteristic stiffness diagonal scale for pinning */
    double diag_scale = 0.0;
    for (uint32_t d = 0; d < ws->n_dof; ++d) {
        auto it = k_host.rows[d].find(d);
        if (it != k_host.rows[d].end()) diag_scale = std::max(diag_scale, std::fabs(it->second));
    }
    if (diag_scale <= 0.0) diag_scale = 1.0;

    /* 2. Apply exact 3-2-1 pinning on pinned displacement DOFs (clearing full row & col across 0..n_tot-1!) */
    std::vector<int32_t> h_pinned_flags(n_tot, 0);
    for (int32_t pd : ws->rbm.pinned_dofs) {
        if (pd >= 0 && static_cast<uint32_t>(pd) < ws->n_dof) {
            h_pinned_flags[pd] = 1;
        }
    }
    for (uint32_t r = 0; r < n_tot; ++r) {
        if (h_pinned_flags[r]) {
            k_host.rows[r].clear();
            k_host.rows[r][r] = diag_scale;
        } else {
            for (auto it = k_host.rows[r].begin(); it != k_host.rows[r].end(); ) {
                if (h_pinned_flags[it->first]) it = k_host.rows[r].erase(it);
                else ++it;
            }
        }
    }

    /* 3. Compute 3D Morton Z-order DOF permutation (faces axis 0..2, pressure cells axis 3) */
    std::vector<std::pair<uint64_t, uint32_t>> keys(n_tot);
    for (uint32_t d = 0; d < ws->n_dof; ++d) {
        double pos[3]; uint32_t ijk[3];
        face_world_coords(*ws, ws->h_dof_axis[d], ws->h_dof_face_idx[d], pos, ijk);
        keys[d] = {morton3d_key(ijk[0], ijk[1], ijk[2], ws->h_dof_axis[d]), d};
    }
    for (uint32_t p = 0; p < n_p; ++p) {
        const uint64_t c = static_cast<uint64_t>(h_p_idx_to_cell[p]);
        const uint32_t ix = static_cast<uint32_t>(c % ws->nx);
        const uint32_t iy = static_cast<uint32_t>((c / ws->nx) % ws->ny);
        const uint32_t iz = static_cast<uint32_t>(c / (static_cast<uint64_t>(ws->nx) * ws->ny));
        keys[ws->n_dof + p] = {morton3d_key(ix, iy, iz, 3u), ws->n_dof + p};
    }
    if (use_piezo) {
        for (uint32_t p = 0; p < ws->piezo.n_pcell; ++p) {
            const uint64_t c = ws->piezo.h_cells[p].cell_idx;
            const uint32_t ix = static_cast<uint32_t>(c % ws->nx);
            const uint32_t iy = static_cast<uint32_t>((c / ws->nx) % ws->ny);
            const uint32_t iz = static_cast<uint32_t>(c / (static_cast<uint64_t>(ws->nx) * ws->ny));
            keys[ws->n_dof + p] = {morton3d_key(ix, iy, iz, 3u), ws->n_dof + p};
        }
        for (uint32_t e = 0; e < ws->piezo.n_float; ++e) {
            const uint32_t idx = ws->n_dof + ws->piezo.n_pcell + e;
            keys[idx] = {UINT64_MAX - static_cast<uint64_t>(ws->piezo.n_float) + e, idx};
        }
    }
    std::sort(keys.begin(), keys.end());
    std::vector<int32_t> h_perm(n_tot), h_inv_perm(n_tot);
    for (uint32_t pd = 0; pd < n_tot; ++pd) {
        const uint32_t orig = keys[pd].second;
        h_inv_perm[pd] = static_cast<int32_t>(orig);
        h_perm[orig] = static_cast<int32_t>(pd);
    }

    /* 4. Build lower-triangular CSR (CUDSS_MVIEW_LOWER: col <= row) in Morton order */
    std::vector<int32_t> h_row_ptr(n_tot + 1u, 0);
    std::vector<int32_t> h_col_idx;
    std::vector<double> h_values;
    h_col_idx.reserve(static_cast<size_t>(n_tot) * 14u);
    h_values.reserve(static_cast<size_t>(n_tot) * 14u);

    std::vector<std::pair<int32_t, double>> row_entries;
    for (uint32_t pr = 0; pr < n_tot; ++pr) {
        const uint32_t orig_r = static_cast<uint32_t>(h_inv_perm[pr]);
        row_entries.clear();
        for (const auto &kv : k_host.rows[orig_r]) {
            const int32_t pc = h_perm[kv.first];
            if (pc <= static_cast<int32_t>(pr)) {
                row_entries.emplace_back(pc, kv.second);
            }
        }
        std::sort(row_entries.begin(), row_entries.end(),
                  [](const auto &a, const auto &b) { return a.first < b.first; });
        if (row_entries.size() > static_cast<size_t>(INT32_MAX) - h_col_idx.size()) {
            resource_limited = true;
            ctx.last_error = "fdm_mech_cudss: lower matrix exceeds the 32-bit CSR index range";
            return false;
        }
        h_row_ptr[pr] = static_cast<int32_t>(h_col_idx.size());
        for (const auto &e : row_entries) {
            h_col_idx.push_back(e.first);
            h_values.push_back(e.second);
        }
    }
    h_row_ptr[n_tot] = static_cast<int32_t>(h_col_idx.size());
    cs.nnz_lower = static_cast<uint64_t>(h_col_idx.size());

    /* 5. Allocate device CSR & scratch arrays via setup workspace allocator */
    auto alloc_i32 = [&](int32_t *&p, size_t cnt, const char *lbl) -> bool {
        const cudaError_t e = context_gpu_workspace_cuda_malloc(ctx, reinterpret_cast<void **>(&p), std::max<size_t>(cnt, 1u) * sizeof(int32_t));
        if (e != cudaSuccess) {
            resource_limited = e == cudaErrorMemoryAllocation;
            set_cudss_cuda_error(ctx, lbl, e);
            return false;
        }
        return true;
    };
    auto alloc_f64 = [&](double *&p, size_t cnt, const char *lbl) -> bool {
        const cudaError_t e = context_gpu_workspace_cuda_malloc(ctx, reinterpret_cast<void **>(&p), std::max<size_t>(cnt, 1u) * sizeof(double));
        if (e != cudaSuccess) {
            resource_limited = e == cudaErrorMemoryAllocation;
            set_cudss_cuda_error(ctx, lbl, e);
            return false;
        }
        return true;
    };

    /* Pack pinned flags right after d_inv_perm (size 2 * n_tot) so no extra struct field needed! */
    if (!alloc_i32(cs.d_perm, n_tot, "perm") ||
        !alloc_i32(cs.d_inv_perm, size_t{2} * n_tot, "inv_perm_and_pins") ||
        !alloc_i32(cs.d_row_ptr, n_tot + 1u, "row_ptr") ||
        !alloc_i32(cs.d_col_idx, cs.nnz_lower, "col_idx") ||
        !alloc_f64(cs.d_values, cs.nnz_lower, "values") ||
        !alloc_f64(cs.d_b_perm, n_tot, "b_perm") ||
        !alloc_f64(cs.d_x_perm, n_tot, "x_perm") ||
        !alloc_f64(cs.d_rhs, ws->n_dof, "rhs") ||
        !alloc_f64(cs.d_sol, ws->n_dof, "sol") ||
        !alloc_f64(cs.d_res_scratch, size_t{4} * ws->n_dof + 8u, "res_scratch")) {
        elasto_cudss_free(ctx);
        return false;
    }

    const uint32_t gmres_m = cs.gmres_restart;
    if (use_mixed) {
        if (!alloc_i32(cs.d_p_idx_to_cell, n_p, "p_idx_to_cell") ||
            !alloc_i32(cs.d_cell_to_p_idx, ws->n_cells, "cell_to_p_idx")) {
            elasto_cudss_free(ctx);
            return false;
        }
    }
    if (is_indefinite) {
        if (!alloc_f64(cs.d_mixed_b, n_tot, "mixed_b") ||
            !alloc_f64(cs.d_mixed_x, n_tot, "mixed_x") ||
            !alloc_f64(cs.d_mixed_r, n_tot, "mixed_r") ||
            !alloc_f64(cs.d_mixed_ax, n_tot, "mixed_ax") ||
            !alloc_f64(cs.d_gmres_v, static_cast<size_t>(gmres_m + 1u) * n_tot, "gmres_v") ||
            !alloc_f64(cs.d_gmres_z, static_cast<size_t>(gmres_m) * n_tot, "gmres_z") ||
            !alloc_f64(cs.d_gmres_w, n_tot, "gmres_w")) {
            elasto_cudss_free(ctx);
            return false;
        }
    }

    auto copy_h2d = [&](void *dst, const void *src, size_t bytes, const char *lbl) -> bool {
        if (bytes == 0u) return true;
        const cudaError_t e = fullmag_fdm_receipt_cuda_memcpy(ctx, dst, src, bytes, cudaMemcpyHostToDevice);
        if (e != cudaSuccess) { set_cudss_cuda_error(ctx, lbl, e); return false; }
        return true;
    };
    if (!copy_h2d(cs.d_perm, h_perm.data(), n_tot * sizeof(int32_t), "perm.h2d") ||
        !copy_h2d(cs.d_inv_perm, h_inv_perm.data(), n_tot * sizeof(int32_t), "inv_perm.h2d") ||
        !copy_h2d(cs.d_inv_perm + n_tot, h_pinned_flags.data(), n_tot * sizeof(int32_t), "pins.h2d") ||
        !copy_h2d(cs.d_row_ptr, h_row_ptr.data(), (n_tot + 1u) * sizeof(int32_t), "row_ptr.h2d") ||
        !copy_h2d(cs.d_col_idx, h_col_idx.data(), cs.nnz_lower * sizeof(int32_t), "col_idx.h2d") ||
        !copy_h2d(cs.d_values, h_values.data(), cs.nnz_lower * sizeof(double), "values.h2d")) {
        elasto_cudss_free(ctx);
        return false;
    }
    if (use_mixed) {
        if (!copy_h2d(cs.d_p_idx_to_cell, h_p_idx_to_cell.data(), n_p * sizeof(int32_t), "p_idx_to_cell.h2d") ||
            !copy_h2d(cs.d_cell_to_p_idx, h_cell_to_p_idx.data(), ws->n_cells * sizeof(int32_t), "cell_to_p_idx.h2d")) {
            elasto_cudss_free(ctx);
            return false;
        }
    }
    auto clear_status = cudaMemset(cs.d_b_perm, 0, n_tot * sizeof(double));
    if (clear_status == cudaSuccess) clear_status = cudaMemset(cs.d_x_perm, 0, n_tot * sizeof(double));
    if (clear_status != cudaSuccess) {
        set_cudss_cuda_error(ctx, "initialize_rhs", clear_status);
        elasto_cudss_free(ctx);
        return false;
    }

    auto setup_status = [&](const char *name, cudssStatus_t status) {
        if (status == CUDSS_STATUS_ALLOC_FAILED) resource_limited = true;
        return check_cudss(ctx, name, status);
    };

    /* 6. Create cuDSS handle, config, data, lower-triangular CSR matrix, and dense vectors.
     *    SPD mode uses CUDSS_MTYPE_SPD; mixed u-p saddle point uses CUDSS_MTYPE_SYMMETRIC
     *    with scaled pivot epsilon + iterative refinement! */
    const int64_t n64 = static_cast<int64_t>(n_tot);
    const int64_t nnz64 = static_cast<int64_t>(cs.nnz_lower);
    const auto mtype = is_indefinite ? CUDSS_MTYPE_SYMMETRIC : CUDSS_MTYPE_SPD;
    if (!setup_status("create", cudssCreate(&cs.handle)) ||
        !setup_status("config_create", cudssConfigCreate(&cs.config)) ||
        !setup_status("data_create", cudssDataCreate(cs.handle, &cs.data))) {
        elasto_cudss_free(ctx);
        return false;
    }
    if (is_indefinite) {
        const auto pivot_eps_alg = CUDSS_PIVOT_EPSILON_ALG_SCALED;
        const int ir_n_steps = 2;
        const double ir_tol = 1.0e-12;
        if (!setup_status("pivot_eps_alg", cudssConfigSet(
                              cs.config, CUDSS_CONFIG_PIVOT_EPSILON_ALG,
                              &pivot_eps_alg, sizeof(pivot_eps_alg))) ||
            !setup_status("ir_n_steps", cudssConfigSet(
                              cs.config, CUDSS_CONFIG_IR_N_STEPS,
                              &ir_n_steps, sizeof(ir_n_steps))) ||
            !setup_status("ir_tol", cudssConfigSet(
                              cs.config, CUDSS_CONFIG_IR_TOL,
                              &ir_tol, sizeof(ir_tol)))) {
            elasto_cudss_free(ctx);
            return false;
        }
    }
    if (!setup_status("mat_a", cudssMatrixCreateCsr(
                          &cs.mat_a, n64, n64, nnz64,
                          cs.d_row_ptr, nullptr, cs.d_col_idx, cs.d_values,
                          CUDSS_R_32I, CUDSS_R_32I, CUDSS_R_64F,
                          mtype, CUDSS_MVIEW_LOWER, CUDSS_BASE_ZERO)) ||
        !setup_status("vec_b", cudssMatrixCreateDn(
                          &cs.vec_b, n64, 1, n64, cs.d_b_perm, CUDSS_R_64F, CUDSS_LAYOUT_COL_MAJOR)) ||
        !setup_status("vec_x", cudssMatrixCreateDn(
                          &cs.vec_x, n64, 1, n64, cs.d_x_perm, CUDSS_R_64F, CUDSS_LAYOUT_COL_MAJOR))) {
        elasto_cudss_free(ctx);
        return false;
    }

    /* 7. Symbolic Analysis & Strict Fail-Closed VRAM Budget Check */
    if (!setup_status("analysis", cudssExecute(cs.handle, CUDSS_PHASE_ANALYSIS,
                                                   cs.config, cs.data,
                                                   cs.mat_a, cs.vec_x, cs.vec_b))) {
        elasto_cudss_free(ctx);
        return false;
    }
    const auto analysis_status = cudaStreamSynchronize(nullptr);
    if (analysis_status != cudaSuccess) {
        set_cudss_cuda_error(ctx, "analysis_synchronize", analysis_status);
        elasto_cudss_free(ctx);
        return false;
    }

    int64_t mem_est[16]{};
    size_t written = 0;
    if (!check_cudss(ctx, "memory_estimates", cudssDataGet(cs.handle, cs.data,
                                                           CUDSS_DATA_MEMORY_ESTIMATES,
                                                           mem_est, sizeof(mem_est), &written))) {
        elasto_cudss_free(ctx);
        return false;
    }
    if (written < 2 * sizeof(mem_est[0]) || mem_est[0] < 0 || mem_est[1] < mem_est[0]) {
        ctx.last_error = "fdm_mech_cudss: incomplete or invalid device memory estimates";
        elasto_cudss_free(ctx);
        return false;
    }
    const uint64_t peak = static_cast<uint64_t>(mem_est[1]);
    const uint64_t n = n_tot;
    const uint64_t csr_bytes = (n + 1) * sizeof(int32_t) + cs.nnz_lower * (sizeof(int32_t) + sizeof(double));
    const uint64_t mixed_extra =
        (use_mixed ? ((static_cast<uint64_t>(n_p) + ws->n_cells) * sizeof(int32_t)) : 0u) +
        (is_indefinite ? (static_cast<uint64_t>(2u * gmres_m + 6u) * n * sizeof(double)) : 0u);
    const uint64_t resident = csr_bytes + 3 * n * sizeof(int32_t) +
        (2 * n + 6 * static_cast<uint64_t>(ws->n_dof) + 8) * sizeof(double) + mixed_extra;
    cs.estimated_vram_bytes = resident + peak;

    size_t free_vram = 0, total_vram = 0;
    const auto memory_status = cudaMemGetInfo(&free_vram, &total_vram);
    if (memory_status != cudaSuccess) {
        set_cudss_cuda_error(ctx, "free_vram_after_analysis", memory_status);
        elasto_cudss_free(ctx);
        return false;
    }
    constexpr uint64_t margin = UINT64_C(256) * 1024 * 1024;
    const uint64_t free_for_factor = free_vram > margin ? free_vram - margin : 0;
    uint64_t cap = UINT64_MAX;
    if (const char *env = std::getenv("FULLMAG_FDM_MECH_CUDSS_MAX_VRAM_BYTES"); env && *env) {
        const char *end = env + std::strlen(env);
        const auto parsed = std::from_chars(env, end, cap);
        if (parsed.ec != std::errc{} || parsed.ptr != end) {
            ctx.last_error = "fdm_mech_cudss: invalid FULLMAG_FDM_MECH_CUDSS_MAX_VRAM_BYTES";
            elasto_cudss_free(ctx);
            return false;
        }
    }
    // Existing CSR, permutations and work vectors are already absent from free_vram.
    if (peak > free_for_factor || cs.estimated_vram_bytes > cap) {
        resource_limited = true;
        ctx.last_error = "fdm_mech_cudss_vram_budget_exceeded: library_peak=" + std::to_string(peak) +
            " resident_direct_arrays=" + std::to_string(resident) +
            " available_after_analysis_and_margin=" + std::to_string(free_for_factor) +
            " solver_cap=" + std::to_string(cap);
        elasto_cudss_free(ctx);
        return false;
    }

    /* 8. Numerical Cholesky Factorization (ONCE during setup!) */
    if (!setup_status("factorization", cudssExecute(cs.handle, CUDSS_PHASE_FACTORIZATION,
                                                        cs.config, cs.data,
                                                        cs.mat_a, cs.vec_x, cs.vec_b))) {
        elasto_cudss_free(ctx);
        return false;
    }
    const auto factor_status = cudaStreamSynchronize(nullptr);
    if (factor_status != cudaSuccess) {
        set_cudss_cuda_error(ctx, "factorization_synchronize", factor_status);
        elasto_cudss_free(ctx);
        return false;
    }
    int info = -1;
    written = 0;
    if (!check_cudss(ctx, "factorization_info", cudssDataGet(cs.handle, cs.data, CUDSS_DATA_INFO, &info, sizeof(info), &written))) {
        elasto_cudss_free(ctx);
        return false;
    }
    if (written != sizeof(info) || info != 0) {
        ctx.last_error = "fdm_gpu_cuda.elastic_cudss.factorization: missing or unsuccessful SPD factorization status (info=" + std::to_string(info) + ")";
        elasto_cudss_free(ctx);
        return false;
    }

    cudaError_t ev_err = cudaEventCreateWithFlags(&cs.ev_pre, cudaEventDisableTiming);
    if (ev_err == cudaSuccess) {
        ev_err = cudaEventCreateWithFlags(&cs.ev_post, cudaEventDisableTiming);
    }
    if (ev_err != cudaSuccess) {
        set_cudss_cuda_error(ctx, "event_create", ev_err);
        elasto_cudss_free(ctx);
        return false;
    }

    cs.initialized = true;
    return true;
#endif
}

void elasto_cudss_free(Context &ctx) {
    auto *ws = ctx.elasto_ws;
    if (ws == nullptr) return;
    auto &cs = ws->cudss;
#if defined(FULLMAG_FDM_CUDSS_ENABLED) && FULLMAG_FDM_CUDSS_ENABLED
    if (cs.data != nullptr && cs.handle != nullptr) { cudssDataDestroy(cs.handle, cs.data); cs.data = nullptr; }
    if (cs.mat_a != nullptr) { cudssMatrixDestroy(cs.mat_a); cs.mat_a = nullptr; }
    if (cs.vec_b != nullptr) { cudssMatrixDestroy(cs.vec_b); cs.vec_b = nullptr; }
    if (cs.vec_x != nullptr) { cudssMatrixDestroy(cs.vec_x); cs.vec_x = nullptr; }
    if (cs.config != nullptr) { cudssConfigDestroy(cs.config); cs.config = nullptr; }
    if (cs.handle != nullptr) { cudssDestroy(cs.handle); cs.handle = nullptr; }
#endif
    if (cs.ev_pre != nullptr) { cudaEventDestroy(cs.ev_pre); cs.ev_pre = nullptr; }
    if (cs.ev_post != nullptr) { cudaEventDestroy(cs.ev_post); cs.ev_post = nullptr; }
    auto freep = [&](auto *&p) {
        if (p != nullptr) {
            (void)context_gpu_workspace_cuda_free(ctx, p);
            p = nullptr;
        }
    };
    freep(cs.d_perm); freep(cs.d_inv_perm);
    freep(cs.d_row_ptr); freep(cs.d_col_idx); freep(cs.d_values);
    freep(cs.d_b_perm); freep(cs.d_x_perm);
    freep(cs.d_rhs); freep(cs.d_sol); freep(cs.d_res_scratch);
    freep(cs.d_p_idx_to_cell); freep(cs.d_cell_to_p_idx);
    freep(cs.d_mixed_b); freep(cs.d_mixed_x); freep(cs.d_mixed_r); freep(cs.d_mixed_ax);
    freep(cs.d_gmres_v); freep(cs.d_gmres_z); freep(cs.d_gmres_w);
    cs.initialized = false;
    cs.is_mixed_up = false;
    cs.is_piezo_coupled = false;
    cs.n_p_dof = 0u;
    cs.n_phi_dof = 0u;
    cs.n_tot_dof = 0u;
    cs.alpha_phi = 1.0;
}

bool elasto_cudss_solve(
    Context &ctx,
    const double *d_m_mech,
    double time_s,
    cudaStream_t stream)
{
    auto *ws = ctx.elasto_ws;
    if (ws == nullptr) return true;
    if (ws->n_dof == 0u) {
        if (ws->piezo.active) {
            fullmag_fdm_mark_device_operator(ctx, FULLMAG_FDM_OPERATOR_MECH_DIRECT_SOLVE);
        }
        return true;
    }
#if !defined(FULLMAG_FDM_CUDSS_ENABLED) || !FULLMAG_FDM_CUDSS_ENABLED
    (void)d_m_mech; (void)time_s; (void)stream;
    ctx.last_error = "fdm_mech_cudss_unavailable: cuDSS not compiled";
    return false;
#else
    auto &cs = ws->cudss;
    if (!cs.initialized) {
        ctx.last_error = "fdm_gpu_cuda.elastic_cudss: direct solver not initialized during setup";
        return false;
    }

    auto run_cudss_phase_solve_ordered = [&](const char *label) -> bool {
        /* cuDSS analyzed/factorized on legacy stream 0 does not reliably order its
         * internal solve stages against a cudaStreamNonBlocking stream when switched
         * at solve time; bridge non-null streams via pre-created device-side CUDA
         * events (zero host stall, zero D2H, zero allocation!) onto stream 0. */
        if (stream != nullptr && !ctx.adaptive_graph_capture_active) {
            cudaError_t ce = cudaEventRecord(cs.ev_pre, stream);
            if (ce == cudaSuccess) ce = cudaStreamWaitEvent(nullptr, cs.ev_pre, 0);
            if (ce != cudaSuccess) {
                set_cudss_cuda_error(ctx, "event_pre", ce);
                return false;
            }
            if (!check_cudss(ctx, "set_stream", cudssSetStream(cs.handle, nullptr)) ||
                !check_cudss(ctx, label, cudssExecute(cs.handle, CUDSS_PHASE_SOLVE,
                                                      cs.config, cs.data,
                                                      cs.mat_a, cs.vec_x, cs.vec_b))) {
                return false;
            }
            ce = cudaEventRecord(cs.ev_post, nullptr);
            if (ce == cudaSuccess) ce = cudaStreamWaitEvent(stream, cs.ev_post, 0);
            if (ce != cudaSuccess) {
                set_cudss_cuda_error(ctx, "event_post", ce);
                return false;
            }
            return true;
        }
        return check_cudss(ctx, "set_stream", cudssSetStream(cs.handle, stream)) &&
               check_cudss(ctx, label, cudssExecute(cs.handle, CUDSS_PHASE_SOLVE,
                                                    cs.config, cs.data,
                                                    cs.mat_a, cs.vec_x, cs.vec_b));
    };

    /* ============================================================================
     * v2.1 Pillar 3: Mixed u-p Saddle-Point Direct Solve (CUDSS_MTYPE_SYMMETRIC)
     * + Right-Preconditioned Restarted GMRES Refinement (NEVER SPD PCG!)
     * ============================================================================ */
    if (cs.is_mixed_up) {
        const uint32_t threads = 256u;
        const uint32_t n_u = cs.n_dof;
        const uint32_t n_p = cs.n_p_dof;
        const uint32_t n_tot = cs.n_tot_dof;
        const uint32_t blocks_u = (n_u + threads - 1u) / threads;
        const uint32_t blocks_p = (n_p > 0u) ? ((n_p + threads - 1u) / threads) : 1u;
        const uint32_t blocks_tot = (n_tot + threads - 1u) / threads;
        const PaddedGridDims dims = make_padded_dims(*ws);
        const int32_t *d_pinned_flags = cs.d_inv_perm + n_tot;
        double *d_red = cs.d_res_scratch + 4u * n_u;

        /* 1. Assemble F_u = f_load - A_uu_red * u_D (using C_red to avoid O(lambda/mu) cancellation!)
         *    and F_p = +alpha_p * V_c * div_h(u_D). */
        if (!elasto_assemble_quasistatic_rhs(ctx, d_m_mech, time_s, cs.d_mixed_b, stream, kStiffReduced)) {
            return false;
        }
        if (n_p > 0u) {
            mixed_assemble_fp_dirichlet_kernel<<<blocks_p, threads, 0, stream>>>(
                dims, cs.d_p_idx_to_cell, n_p,
                ws->d_faces_x, ws->d_faces_y, ws->d_faces_z,
                cs.alpha_p, cs.d_mixed_b + n_u);
        }

        auto apply_mixed_precond = [&](const double *in_vec, double *out_vec, const char *lbl) -> bool {
            permute_vec_and_zero_pins_kernel<<<blocks_tot, threads, 0, stream>>>(
                in_vec, cs.d_perm, d_pinned_flags, n_tot, cs.d_b_perm);
            if (!run_cudss_phase_solve_ordered(lbl)) return false;
            unpermute_vec_kernel<<<blocks_tot, threads, 0, stream>>>(
                cs.d_x_perm, cs.d_inv_perm, n_tot, out_vec);
            return elasto_rbm_finish_preconditioner(ctx, in_vec, out_vec, stream);
        };

        auto apply_mixed_matvec = [&](const double *in_vec, double *out_vec) -> bool {
            /* U-block: (A_uu_red + DeltaC_anis + K_rot + K_shape) * U + alpha_p * B^T * P_tilde.
             * Side effect: ws->u_matvec_scratch holds exact scattered homogeneous-Dirichlet U! */
            if (!elasto_apply_stiffness_matvec_ex(ctx, in_vec, out_vec, 0.0, stream, true, kStiffReduced)) {
                return false;
            }
            if (n_p > 0u) {
                mixed_apply_bt_add_kernel<<<blocks_u, threads, 0, stream>>>(
                    dims, ws->d_dof_axis, ws->d_dof_face_idx,
                    ws->d_faces_x, ws->d_faces_y, ws->d_faces_z,
                    cs.d_cell_to_p_idx, in_vec + n_u, cs.alpha_p, n_u, out_vec);
                mixed_apply_b_minus_cpp_kernel<<<blocks_p, threads, 0, stream>>>(
                    dims, cs.d_p_idx_to_cell, ws->d_material_id_mask, ws->d_materials,
                    ws->u_matvec_scratch.x, ws->u_matvec_scratch.y, ws->u_matvec_scratch.z,
                    in_vec + n_u, cs.alpha_p, n_p, out_vec + n_u);
            }
            return cudaGetLastError() == cudaSuccess;
        };

        auto dot_tot = [&](const double *a, const double *b, double &out_val, const char *lbl) -> bool {
            cudaMemsetAsync(&d_red[0], 0, sizeof(double), stream);
            cudss_dot_kernel<<<blocks_tot, threads, 0, stream>>>(a, b, n_tot, &d_red[0]);
            cudaError_t ce = fullmag_fdm_receipt_cuda_memcpy_async(
                ctx, &out_val, &d_red[0], sizeof(double), cudaMemcpyDeviceToHost, stream);
            if (ce != cudaSuccess) { set_cudss_cuda_error(ctx, lbl, ce); return false; }
            if (stream != nullptr) cudaStreamSynchronize(stream); else cudaDeviceSynchronize();
            fullmag_fdm_record_control_scalar_d2h(ctx, sizeof(double));
            fullmag_fdm_record_control_scalar_host_sync(ctx);
            return true;
        };

        /* 2. Direct cached indefinite cuDSS solve for initial (U_0, P_tilde_0) */
        if (!apply_mixed_precond(cs.d_mixed_b, cs.d_mixed_x, "mixed_solve")) return false;

        /* 3. Verify true saddle-point relative residual ||A_true * x - b|| / ||b|| */
        if (!apply_mixed_matvec(cs.d_mixed_x, cs.d_mixed_ax)) return false;
        cudss_residual_vec_kernel<<<blocks_tot, threads, 0, stream>>>(
            cs.d_mixed_b, cs.d_mixed_ax, n_tot, cs.d_mixed_r);
        cudaMemsetAsync(d_red, 0, 2u * sizeof(double), stream);
        cudss_dot_kernel<<<blocks_tot, threads, 0, stream>>>(cs.d_mixed_r, cs.d_mixed_r, n_tot, &d_red[0]);
        cudss_dot_kernel<<<blocks_tot, threads, 0, stream>>>(cs.d_mixed_b, cs.d_mixed_b, n_tot, &d_red[1]);
        double init_norms[2] = {0.0, 0.0};
        cudaError_t derr = fullmag_fdm_receipt_cuda_memcpy_async(
            ctx, init_norms, d_red, 2u * sizeof(double), cudaMemcpyDeviceToHost, stream);
        if (derr != cudaSuccess) { set_cudss_cuda_error(ctx, "mixed.res0.d2h", derr); return false; }
        if (stream != nullptr) cudaStreamSynchronize(stream); else cudaDeviceSynchronize();
        fullmag_fdm_record_control_scalar_d2h(ctx, 2u * sizeof(double));
        fullmag_fdm_record_control_scalar_host_sync(ctx);

        const double rhs_norm = std::sqrt(std::max(init_norms[1], 0.0));
        double res_norm = std::sqrt(std::max(init_norms[0], 0.0));
        double rel_res = (rhs_norm > 0.0) ? (res_norm / rhs_norm) : res_norm;
        if (!std::isfinite(rhs_norm) || !std::isfinite(rel_res)) {
            ctx.last_error = "fdm_gpu_cuda.elastic_cudss: non-finite mixed u-p equilibrium residual";
            return false;
        }
        const double rtol = ws->elastic_rtol;

        /* 4. Right-preconditioned restarted GMRES(m) refinement whenever DeltaC_anis / K_rot / K_shape
         *    perturb the saddle-point operator away from the cached orthotropic factorization. */
        if (rhs_norm > 0.0 && rel_res > rtol) {
            const uint32_t m = cs.gmres_restart;
            const uint32_t max_cycles = 12u;
            std::vector<double> H((m + 1u) * m, 0.0);
            std::vector<double> cs_rot(m, 0.0), sn_rot(m, 0.0), g(m + 1u, 0.0), y_sol(m, 0.0);

            for (uint32_t cyc = 0u; cyc < max_cycles && rel_res > rtol; ++cyc) {
                if (cyc > 0u) {
                    if (!apply_mixed_matvec(cs.d_mixed_x, cs.d_mixed_ax)) return false;
                    cudss_residual_vec_kernel<<<blocks_tot, threads, 0, stream>>>(
                        cs.d_mixed_b, cs.d_mixed_ax, n_tot, cs.d_mixed_r);
                    double r2 = 0.0;
                    if (!dot_tot(cs.d_mixed_r, cs.d_mixed_r, r2, "gmres.r2")) return false;
                    res_norm = std::sqrt(std::max(r2, 0.0));
                    rel_res = res_norm / rhs_norm;
                    if (rel_res <= rtol) break;
                }
                if (res_norm <= 1.0e-300) break;

                std::fill(H.begin(), H.end(), 0.0);
                std::fill(g.begin(), g.end(), 0.0);
                g[0] = res_norm;
                gmres_scale_copy_kernel<<<blocks_tot, threads, 0, stream>>>(
                    cs.d_mixed_r, 1.0 / res_norm, n_tot, cs.d_gmres_v);

                uint32_t k_used = 0u;
                for (uint32_t j = 0u; j < m; ++j) {
                    k_used = j + 1u;
                    double *v_j = cs.d_gmres_v + static_cast<size_t>(j) * n_tot;
                    double *z_j = cs.d_gmres_z + static_cast<size_t>(j) * n_tot;
                    if (!apply_mixed_precond(v_j, z_j, "gmres_z") ||
                        !apply_mixed_matvec(z_j, cs.d_gmres_w)) {
                        return false;
                    }
                    /* Two-pass Modified Gram-Schmidt for full FP64 orthogonality */
                    for (int pass = 0; pass < 2; ++pass) {
                        for (uint32_t i = 0u; i <= j; ++i) {
                            const double *v_i = cs.d_gmres_v + static_cast<size_t>(i) * n_tot;
                            double hij = 0.0;
                            if (!dot_tot(cs.d_gmres_w, v_i, hij, "gmres.mgs")) return false;
                            H[i * m + j] += hij;
                            gmres_axpy_kernel<<<blocks_tot, threads, 0, stream>>>(v_i, -hij, n_tot, cs.d_gmres_w);
                        }
                    }
                    double w2 = 0.0;
                    if (!dot_tot(cs.d_gmres_w, cs.d_gmres_w, w2, "gmres.wnorm")) return false;
                    const double h_next = std::sqrt(std::max(w2, 0.0));
                    H[(j + 1u) * m + j] = h_next;
                    if (h_next > 1.0e-300) {
                        gmres_scale_copy_kernel<<<blocks_tot, threads, 0, stream>>>(
                            cs.d_gmres_w, 1.0 / h_next, n_tot,
                            cs.d_gmres_v + static_cast<size_t>(j + 1u) * n_tot);
                    }
                    /* Apply previous Givens rotations */
                    for (uint32_t i = 0u; i < j; ++i) {
                        const double tmp = cs_rot[i] * H[i * m + j] + sn_rot[i] * H[(i + 1u) * m + j];
                        H[(i + 1u) * m + j] = -sn_rot[i] * H[i * m + j] + cs_rot[i] * H[(i + 1u) * m + j];
                        H[i * m + j] = tmp;
                    }
                    const double a_g = H[j * m + j];
                    const double b_g = H[(j + 1u) * m + j];
                    const double r_g = std::hypot(a_g, b_g);
                    if (r_g > 1.0e-300) {
                        cs_rot[j] = a_g / r_g;
                        sn_rot[j] = b_g / r_g;
                    } else {
                        cs_rot[j] = 1.0;
                        sn_rot[j] = 0.0;
                    }
                    H[j * m + j] = cs_rot[j] * a_g + sn_rot[j] * b_g;
                    H[(j + 1u) * m + j] = 0.0;
                    const double gj = g[j];
                    g[j] = cs_rot[j] * gj;
                    g[j + 1u] = -sn_rot[j] * gj;

                    rel_res = std::fabs(g[j + 1u]) / rhs_norm;
                    if (!std::isfinite(rel_res)) {
                        ctx.last_error = "fdm_gpu_cuda.elastic_cudss: non-finite mixed GMRES residual";
                        return false;
                    }
                    if (rel_res <= rtol || h_next <= 1.0e-300) break;
                }

                /* Back-substitute upper triangular H[0..k_used-1, 0..k_used-1] * y = g[0..k_used-1] */
                for (int i = static_cast<int>(k_used) - 1; i >= 0; --i) {
                    double s = g[static_cast<size_t>(i)];
                    for (uint32_t j = static_cast<uint32_t>(i) + 1u; j < k_used; ++j) {
                        s -= H[static_cast<size_t>(i) * m + j] * y_sol[j];
                    }
                    const double diag = H[static_cast<size_t>(i) * m + static_cast<size_t>(i)];
                    y_sol[static_cast<size_t>(i)] = (std::fabs(diag) > 1.0e-300) ? (s / diag) : 0.0;
                }
                for (uint32_t j = 0u; j < k_used; ++j) {
                    if (y_sol[j] != 0.0) {
                        gmres_axpy_kernel<<<blocks_tot, threads, 0, stream>>>(
                            cs.d_gmres_z + static_cast<size_t>(j) * n_tot, y_sol[j], n_tot, cs.d_mixed_x);
                    }
                }
                if (!elasto_rbm_project_dof_vector(ctx, cs.d_mixed_x, stream)) return false;
            }

            /* Final true saddle-point residual verification (fail closed if unconverged!) */
            if (!apply_mixed_matvec(cs.d_mixed_x, cs.d_mixed_ax)) return false;
            cudss_residual_vec_kernel<<<blocks_tot, threads, 0, stream>>>(
                cs.d_mixed_b, cs.d_mixed_ax, n_tot, cs.d_mixed_r);
            double r2_fin = 0.0;
            if (!dot_tot(cs.d_mixed_r, cs.d_mixed_r, r2_fin, "gmres.res_fin")) return false;
            rel_res = std::sqrt(std::max(r2_fin, 0.0)) / rhs_norm;
            if (!std::isfinite(rel_res) || rel_res > rtol) {
                ctx.last_error = "fdm_gpu_cuda.elastic_cudss: mixed u-p GMRES failed to converge (rel_res=" +
                                 std::to_string(rel_res) + ", rtol=" + std::to_string(rtol) + ")";
                return false;
            }
        }

        /* 5. Unscale physical pressure p_c = alpha_p * P_tilde[p] -> ws->d_cell_pressure */
        if (ws->d_cell_pressure != nullptr && ws->n_cells > 0u) {
            const uint32_t cb = static_cast<uint32_t>((ws->n_cells + threads - 1u) / threads);
            mixed_scatter_cell_pressure_kernel<<<cb, threads, 0, stream>>>(
                cs.d_cell_to_p_idx, cs.d_mixed_x + n_u, cs.alpha_p, ws->n_cells, ws->d_cell_pressure);
            ws->cell_pressure_valid = true;
        }

        /* 6. Scatter equilibrium u_dof -> padded ws->u and refresh boundary ghost shear strains */
        if (!elasto_scatter_dof_to_padded_u(ctx, cs.d_mixed_x, stream)) return false;
        const bool saved_kv = ws->has_any_kv;
        ws->has_any_kv = false;
        const bool ok_ghost = elasto_solve_boundary_ghost_shear_fp64(
            ctx, d_m_mech, time_s, 0.0, false, stream, kStiffReduced, nullptr, nullptr);
        ws->has_any_kv = saved_kv;
        if (!ok_ghost) return false;

        cudaMemsetAsync(ws->v.x, 0, ws->padded_fx_count * sizeof(double), stream);
        cudaMemsetAsync(ws->v.y, 0, ws->padded_fy_count * sizeof(double), stream);
        cudaMemsetAsync(ws->v.z, 0, ws->padded_fz_count * sizeof(double), stream);

        ws->last_residual_norm = rel_res;
        fullmag_fdm_mark_device_operator(ctx, FULLMAG_FDM_OPERATOR_MECH_DIRECT_SOLVE);
        const cudaError_t err = cudaGetLastError();
        if (err != cudaSuccess) { set_cudss_cuda_error(ctx, "mixed_solve", err); return false; }
        return true;
    }

    /* ============================================================================
     * Track B1: Coupled Piezoelectric Saddle-Point Direct Solve (CUDSS_MTYPE_SYMMETRIC)
     * + Right-Preconditioned Restarted GMRES Refinement (exact mirror of CPU mtype=-2!)
     * ============================================================================ */
    if (cs.is_piezo_coupled) {
        const uint32_t threads = 256u;
        const uint32_t n_u = cs.n_dof;
        const uint32_t n_phi = cs.n_phi_dof;
        const uint32_t n_tot = cs.n_tot_dof;
        const uint32_t blocks_tot = (n_tot + threads - 1u) / threads;
        const int32_t *d_pinned_flags = cs.d_inv_perm + n_tot;
        double *d_red = cs.d_res_scratch + 4u * n_u;

        /* 1. Assemble F_u(u_D, Phi=0, t) (which also fills ws->d_cell_eps_voigt = eps(u_D))
         *    and F_phi = -alpha_phi * (K_{phi,u} eps(u_D) + q_ext - r_Dir(t)). */
        if (!elasto_assemble_quasistatic_rhs(
                ctx, d_m_mech, time_s, cs.d_mixed_b, stream, kStiffFull, /*freeze_zero_phi=*/true)) {
            return false;
        }
        if (!elasto_piezo_eval_given_phi_fp64(
                ctx, ws->d_cell_eps_voigt, nullptr, 1.0, time_s, false,
                nullptr, cs.d_mixed_b + n_u, -cs.alpha_phi, stream)) {
            return false;
        }

        auto apply_piezo_precond = [&](const double *in_vec, double *out_vec, const char *lbl) -> bool {
            permute_vec_and_zero_pins_kernel<<<blocks_tot, threads, 0, stream>>>(
                in_vec, cs.d_perm, d_pinned_flags, n_tot, cs.d_b_perm);
            if (!run_cudss_phase_solve_ordered(lbl)) return false;
            unpermute_vec_kernel<<<blocks_tot, threads, 0, stream>>>(
                cs.d_x_perm, cs.d_inv_perm, n_tot, out_vec);
            return elasto_rbm_finish_preconditioner(ctx, in_vec, out_vec, stream);
        };

        auto apply_piezo_matvec = [&](const double *in_vec, double *out_vec) -> bool {
            if (!elasto_piezo_eval_given_phi_fp64(
                    ctx, nullptr, in_vec + n_u, cs.alpha_phi, 0.0, true,
                    ws->piezo.d_cell_sigma_piezo, nullptr, cs.alpha_phi, stream)) {
                return false;
            }
            if (!elasto_apply_stiffness_matvec_ex(
                    ctx, in_vec, out_vec, 0.0, stream, true, kStiffFull,
                    ws->piezo.d_cell_sigma_piezo, /*skip_internal_piezo=*/true)) {
                return false;
            }
            for (int iter = 0; iter < 64; ++iter) {
                const cudaError_t ce = cudaMemcpyAsync(
                    ws->piezo.d_cell_sigma_prev, ws->piezo.d_cell_sigma_piezo,
                    6u * ws->n_cells * sizeof(double), cudaMemcpyDeviceToDevice, stream);
                if (ce != cudaSuccess) { set_cudss_cuda_error(ctx, "piezo_mv.sig_prev", ce); return false; }
                if (!elasto_piezo_eval_given_phi_fp64(
                        ctx, ws->d_cell_eps_voigt, in_vec + n_u, cs.alpha_phi, 0.0, true,
                        ws->piezo.d_cell_sigma_piezo, out_vec + n_u, cs.alpha_phi, stream)) {
                    return false;
                }
                double max_ds = 0.0, max_s = 0.0;
                if (!elasto_piezo_check_vec_diff_fp64(
                        ctx, ws->piezo.d_cell_sigma_piezo, ws->piezo.d_cell_sigma_prev,
                        static_cast<uint64_t>(6u) * static_cast<uint64_t>(ws->n_cells),
                        max_ds, max_s, stream)) {
                    return false;
                }
                if (max_ds <= 1.0e-15 * (max_s + 1.0e-18)) break;
                if (!elasto_apply_stiffness_matvec_ex(
                        ctx, in_vec, out_vec, 0.0, stream, true, kStiffFull,
                        ws->piezo.d_cell_sigma_piezo, /*skip_internal_piezo=*/true)) {
                    return false;
                }
            }
            return cudaGetLastError() == cudaSuccess;
        };

        auto dot_tot = [&](const double *a, const double *b, double &out_val, const char *lbl) -> bool {
            cudaMemsetAsync(&d_red[0], 0, sizeof(double), stream);
            cudss_dot_kernel<<<blocks_tot, threads, 0, stream>>>(a, b, n_tot, &d_red[0]);
            cudaError_t ce = fullmag_fdm_receipt_cuda_memcpy_async(
                ctx, &out_val, &d_red[0], sizeof(double), cudaMemcpyDeviceToHost, stream);
            if (ce != cudaSuccess) { set_cudss_cuda_error(ctx, lbl, ce); return false; }
            if (stream != nullptr) cudaStreamSynchronize(stream); else cudaDeviceSynchronize();
            fullmag_fdm_record_control_scalar_d2h(ctx, sizeof(double));
            fullmag_fdm_record_control_scalar_host_sync(ctx);
            return true;
        };

        /* 2. Direct cached indefinite cuDSS solve for initial (U_0, Phi_tilde_0) */
        if (!apply_piezo_precond(cs.d_mixed_b, cs.d_mixed_x, "piezo_solve")) return false;

        /* 3. Verify true saddle-point relative residual ||A_true * x - b|| / ||b|| */
        if (!apply_piezo_matvec(cs.d_mixed_x, cs.d_mixed_ax)) return false;
        cudss_residual_vec_kernel<<<blocks_tot, threads, 0, stream>>>(
            cs.d_mixed_b, cs.d_mixed_ax, n_tot, cs.d_mixed_r);
        cudaMemsetAsync(d_red, 0, 2u * sizeof(double), stream);
        cudss_dot_kernel<<<blocks_tot, threads, 0, stream>>>(cs.d_mixed_r, cs.d_mixed_r, n_tot, &d_red[0]);
        cudss_dot_kernel<<<blocks_tot, threads, 0, stream>>>(cs.d_mixed_b, cs.d_mixed_b, n_tot, &d_red[1]);
        double init_norms[2] = {0.0, 0.0};
        cudaError_t derr = fullmag_fdm_receipt_cuda_memcpy_async(
            ctx, init_norms, d_red, 2u * sizeof(double), cudaMemcpyDeviceToHost, stream);
        if (derr != cudaSuccess) { set_cudss_cuda_error(ctx, "piezo.res0.d2h", derr); return false; }
        if (stream != nullptr) cudaStreamSynchronize(stream); else cudaDeviceSynchronize();
        fullmag_fdm_record_control_scalar_d2h(ctx, 2u * sizeof(double));
        fullmag_fdm_record_control_scalar_host_sync(ctx);

        const double rhs_norm = std::sqrt(std::max(init_norms[1], 0.0));
        double res_norm = std::sqrt(std::max(init_norms[0], 0.0));
        double rel_res = (rhs_norm > 0.0) ? (res_norm / rhs_norm) : res_norm;
        if (!std::isfinite(rhs_norm) || !std::isfinite(rel_res)) {
            ctx.last_error = "fdm_gpu_cuda.elastic_cudss: non-finite coupled piezoelectric equilibrium residual";
            return false;
        }
        const double rtol = ws->elastic_rtol;

        /* 4. Right-preconditioned restarted GMRES(m) refinement whenever ghost/anisotropy/K_rot perturb A */
        if (rhs_norm > 0.0 && rel_res > rtol) {
            const uint32_t m = cs.gmres_restart;
            const uint32_t max_cycles = 12u;
            std::vector<double> H((m + 1u) * m, 0.0);
            std::vector<double> cs_rot(m, 0.0), sn_rot(m, 0.0), g(m + 1u, 0.0), y_sol(m, 0.0);

            for (uint32_t cyc = 0u; cyc < max_cycles && rel_res > rtol; ++cyc) {
                if (cyc > 0u) {
                    if (!apply_piezo_matvec(cs.d_mixed_x, cs.d_mixed_ax)) return false;
                    cudss_residual_vec_kernel<<<blocks_tot, threads, 0, stream>>>(
                        cs.d_mixed_b, cs.d_mixed_ax, n_tot, cs.d_mixed_r);
                    double r2 = 0.0;
                    if (!dot_tot(cs.d_mixed_r, cs.d_mixed_r, r2, "piezo_gmres.r2")) return false;
                    res_norm = std::sqrt(std::max(r2, 0.0));
                    rel_res = res_norm / rhs_norm;
                    if (rel_res <= rtol) break;
                }
                if (res_norm <= 1.0e-300) break;

                std::fill(H.begin(), H.end(), 0.0);
                std::fill(g.begin(), g.end(), 0.0);
                g[0] = res_norm;
                gmres_scale_copy_kernel<<<blocks_tot, threads, 0, stream>>>(
                    cs.d_mixed_r, 1.0 / res_norm, n_tot, cs.d_gmres_v);

                uint32_t k_used = 0u;
                for (uint32_t j = 0u; j < m; ++j) {
                    k_used = j + 1u;
                    double *v_j = cs.d_gmres_v + static_cast<size_t>(j) * n_tot;
                    double *z_j = cs.d_gmres_z + static_cast<size_t>(j) * n_tot;
                    if (!apply_piezo_precond(v_j, z_j, "piezo_gmres_z") ||
                        !apply_piezo_matvec(z_j, cs.d_gmres_w)) {
                        return false;
                    }
                    for (int pass = 0; pass < 2; ++pass) {
                        for (uint32_t i = 0u; i <= j; ++i) {
                            const double *v_i = cs.d_gmres_v + static_cast<size_t>(i) * n_tot;
                            double hij = 0.0;
                            if (!dot_tot(cs.d_gmres_w, v_i, hij, "piezo_gmres.mgs")) return false;
                            H[i * m + j] += hij;
                            gmres_axpy_kernel<<<blocks_tot, threads, 0, stream>>>(v_i, -hij, n_tot, cs.d_gmres_w);
                        }
                    }
                    double w2 = 0.0;
                    if (!dot_tot(cs.d_gmres_w, cs.d_gmres_w, w2, "piezo_gmres.wnorm")) return false;
                    const double h_next = std::sqrt(std::max(w2, 0.0));
                    H[(j + 1u) * m + j] = h_next;
                    if (h_next > 1.0e-300) {
                        gmres_scale_copy_kernel<<<blocks_tot, threads, 0, stream>>>(
                            cs.d_gmres_w, 1.0 / h_next, n_tot,
                            cs.d_gmres_v + static_cast<size_t>(j + 1u) * n_tot);
                    }
                    for (uint32_t i = 0u; i < j; ++i) {
                        const double tmp = cs_rot[i] * H[i * m + j] + sn_rot[i] * H[(i + 1u) * m + j];
                        H[(i + 1u) * m + j] = -sn_rot[i] * H[i * m + j] + cs_rot[i] * H[(i + 1u) * m + j];
                        H[i * m + j] = tmp;
                    }
                    const double a_g = H[j * m + j];
                    const double b_g = H[(j + 1u) * m + j];
                    const double r_g = std::hypot(a_g, b_g);
                    if (r_g > 1.0e-300) {
                        cs_rot[j] = a_g / r_g;
                        sn_rot[j] = b_g / r_g;
                    } else {
                        cs_rot[j] = 1.0;
                        sn_rot[j] = 0.0;
                    }
                    H[j * m + j] = cs_rot[j] * a_g + sn_rot[j] * b_g;
                    H[(j + 1u) * m + j] = 0.0;
                    const double gj = g[j];
                    g[j] = cs_rot[j] * gj;
                    g[j + 1u] = -sn_rot[j] * gj;

                    rel_res = std::fabs(g[j + 1u]) / rhs_norm;
                    if (!std::isfinite(rel_res)) {
                        ctx.last_error = "fdm_gpu_cuda.elastic_cudss: non-finite piezo GMRES residual";
                        return false;
                    }
                    if (rel_res <= rtol || h_next <= 1.0e-300) break;
                }

                for (int i = static_cast<int>(k_used) - 1; i >= 0; --i) {
                    double s = g[static_cast<size_t>(i)];
                    for (uint32_t j = static_cast<uint32_t>(i) + 1u; j < k_used; ++j) {
                        s -= H[static_cast<size_t>(i) * m + j] * y_sol[j];
                    }
                    const double diag = H[static_cast<size_t>(i) * m + static_cast<size_t>(i)];
                    y_sol[static_cast<size_t>(i)] = (std::fabs(diag) > 1.0e-300) ? (s / diag) : 0.0;
                }
                for (uint32_t j = 0u; j < k_used; ++j) {
                    if (y_sol[j] != 0.0) {
                        gmres_axpy_kernel<<<blocks_tot, threads, 0, stream>>>(
                            cs.d_gmres_z + static_cast<size_t>(j) * n_tot, y_sol[j], n_tot, cs.d_mixed_x);
                    }
                }
                if (!elasto_rbm_project_dof_vector(ctx, cs.d_mixed_x, stream)) return false;
            }

            if (!apply_piezo_matvec(cs.d_mixed_x, cs.d_mixed_ax)) return false;
            cudss_residual_vec_kernel<<<blocks_tot, threads, 0, stream>>>(
                cs.d_mixed_b, cs.d_mixed_ax, n_tot, cs.d_mixed_r);
            double r2_fin = 0.0;
            if (!dot_tot(cs.d_mixed_r, cs.d_mixed_r, r2_fin, "piezo_gmres.res_fin")) return false;
            rel_res = std::sqrt(std::max(r2_fin, 0.0)) / rhs_norm;
            if (!std::isfinite(rel_res) || rel_res > rtol) {
                ctx.last_error = "fdm_gpu_cuda.elastic_cudss: coupled piezo GMRES failed to converge (rel_res=" +
                                 std::to_string(rel_res) + ", rtol=" + std::to_string(rtol) + ")";
                return false;
            }
        }

        /* 5. Unscale phi_dofs = alpha_phi * x_phi_tilde and scatter equilibrium u_dof -> ws->u */
        if (n_phi > 0u && ws->piezo.d_phi_dofs != nullptr) {
            const uint32_t blocks_phi = (n_phi + threads - 1u) / threads;
            gmres_scale_copy_kernel<<<blocks_phi, threads, 0, stream>>>(
                cs.d_mixed_x + n_u, cs.alpha_phi, n_phi, ws->piezo.d_phi_dofs);
        }
        if (!elasto_scatter_dof_to_padded_u(ctx, cs.d_mixed_x, stream)) return false;

        cudaMemsetAsync(ws->v.x, 0, ws->padded_fx_count * sizeof(double), stream);
        cudaMemsetAsync(ws->v.y, 0, ws->padded_fy_count * sizeof(double), stream);
        cudaMemsetAsync(ws->v.z, 0, ws->padded_fz_count * sizeof(double), stream);

        ws->last_residual_norm = rel_res;
        fullmag_fdm_mark_device_operator(ctx, FULLMAG_FDM_OPERATOR_MECH_DIRECT_SOLVE);
        fullmag_fdm_mark_device_operator(ctx, FULLMAG_FDM_OPERATOR_PIEZO_GAUSS_SOLVE);
        const cudaError_t err = cudaGetLastError();
        if (err != cudaSuccess) { set_cudss_cuda_error(ctx, "piezo_solve", err); return false; }
        return true;
    }

    /* 1. Assemble exact quasistatic RHS b(m, t) */
    if (!elasto_assemble_quasistatic_rhs(ctx, d_m_mech, time_s, cs.d_rhs, stream)) return false;

    const uint32_t threads = 256u;
    const uint32_t blocks = (cs.n_dof + threads - 1u) / threads;
    const int32_t *d_pinned_flags = cs.d_inv_perm + cs.n_dof;

    /* 3. Helper: apply cached SPD cuDSS Cholesky preconditioner M^-1 (RBM-projected!) */
    double *d_r = cs.d_res_scratch;
    double *d_z = cs.d_res_scratch + cs.n_dof;
    double *d_p = cs.d_res_scratch + 2u * cs.n_dof;
    double *d_ap = cs.d_res_scratch + 3u * cs.n_dof;
    double *d_red = cs.d_res_scratch + 4u * cs.n_dof;

    auto apply_cudss_precond = [&](const double *in_vec, double *out_vec, const char *lbl) -> bool {
        permute_vec_and_zero_pins_kernel<<<blocks, threads, 0, stream>>>(
            in_vec, cs.d_perm, d_pinned_flags, cs.n_dof, cs.d_b_perm);
        if (!run_cudss_phase_solve_ordered(lbl)) return false;
        unpermute_vec_kernel<<<blocks, threads, 0, stream>>>(
            cs.d_x_perm, cs.d_inv_perm, cs.n_dof, out_vec);
        return elasto_rbm_finish_preconditioner(ctx, in_vec, out_vec, stream);
    };

    /* Direct cached cuDSS solve for initial solution x0 */
    if (!apply_cudss_precond(cs.d_rhs, cs.d_sol, "solve")) return false;

    /* 4. Check exact relative residual ||K_h x0 - b|| / ||b|| (using exact full K_h incl. delta_c_anis & K_rot(m)!) */
    if (!elasto_apply_stiffness_matvec(ctx, cs.d_sol, d_ap, stream)) return false;
    cudss_residual_vec_kernel<<<blocks, threads, 0, stream>>>(cs.d_rhs, d_ap, cs.n_dof, d_r);

    cudaMemsetAsync(d_red, 0, 4u * sizeof(double), stream);
    cudss_dot_kernel<<<blocks, threads, 0, stream>>>(d_r, d_r, cs.n_dof, &d_red[0]);
    cudss_dot_kernel<<<blocks, threads, 0, stream>>>(cs.d_rhs, cs.d_rhs, cs.n_dof, &d_red[1]);

    double init_norms[2] = {0.0, 0.0};
    cudaError_t derr = fullmag_fdm_receipt_cuda_memcpy_async(
        ctx, init_norms, d_red, 2u * sizeof(double), cudaMemcpyDeviceToHost, stream);
    if (derr != cudaSuccess) { set_cudss_cuda_error(ctx, "res0.d2h", derr); return false; }
    if (stream != nullptr) cudaStreamSynchronize(stream); else cudaDeviceSynchronize();
    fullmag_fdm_record_control_scalar_d2h(ctx, 2u * sizeof(double));
    fullmag_fdm_record_control_scalar_host_sync(ctx);

    const double rhs_norm = std::sqrt(init_norms[1]);
    const double res_norm = std::sqrt(init_norms[0]);
    double rel_res = rhs_norm > 0.0 ? res_norm / rhs_norm : res_norm;
    if (!std::isfinite(rhs_norm) || !std::isfinite(rel_res)) {
        ctx.last_error = "fdm_gpu_cuda.elastic_cudss: non-finite equilibrium residual";
        return false;
    }
    const double rtol = ws->elastic_rtol;

    /* 5. If exact K_h differs from SPD Cholesky factor (e.g. off-block delta_c_anis or Melcher K_rot(m)),
     *    converge strictly via Preconditioned Conjugate Gradient (PCG) using cuDSS as M^-1! */
    if (rhs_norm > 0.0 && rel_res > rtol) {
        if (!apply_cudss_precond(d_r, d_z, "pcg_z0")) return false;
        fullmag_fdm_receipt_cuda_memcpy_async(
            ctx, d_p, d_z, cs.n_dof * sizeof(double), cudaMemcpyDeviceToDevice, stream);
        cudaMemsetAsync(&d_red[2], 0, sizeof(double), stream);
        cudss_dot_kernel<<<blocks, threads, 0, stream>>>(d_r, d_z, cs.n_dof, &d_red[2]);
        double rz = 0.0;
        derr = fullmag_fdm_receipt_cuda_memcpy_async(
            ctx, &rz, &d_red[2], sizeof(double), cudaMemcpyDeviceToHost, stream);
        if (derr != cudaSuccess) { set_cudss_cuda_error(ctx, "pcg_rz0.d2h", derr); return false; }
        if (stream != nullptr) cudaStreamSynchronize(stream); else cudaDeviceSynchronize();
        fullmag_fdm_record_control_scalar_d2h(ctx, sizeof(double));
        fullmag_fdm_record_control_scalar_host_sync(ctx);

        const uint32_t max_pcg = std::min<uint32_t>(std::max<uint32_t>(ws->elastic_max_iter, 64u), 256u);
        for (uint32_t it = 0u; it < max_pcg && rel_res > rtol; ++it) {
            if (!elasto_apply_stiffness_matvec(ctx, d_p, d_ap, stream)) return false;
            if (!elasto_rbm_project_dof_vector(ctx, d_ap, stream)) return false;
            cudaMemsetAsync(&d_red[0], 0, sizeof(double), stream);
            cudss_dot_kernel<<<blocks, threads, 0, stream>>>(d_p, d_ap, cs.n_dof, &d_red[0]);
            double pap = 0.0;
            derr = fullmag_fdm_receipt_cuda_memcpy_async(
                ctx, &pap, &d_red[0], sizeof(double), cudaMemcpyDeviceToHost, stream);
            if (derr != cudaSuccess) { set_cudss_cuda_error(ctx, "pcg_pap.d2h", derr); return false; }
            if (stream != nullptr) cudaStreamSynchronize(stream); else cudaDeviceSynchronize();
            fullmag_fdm_record_control_scalar_d2h(ctx, sizeof(double));
            fullmag_fdm_record_control_scalar_host_sync(ctx);

            if (!std::isfinite(pap) || pap <= 1.0e-300) break;
            const double alpha = rz / pap;

            cudaMemsetAsync(&d_red[0], 0, sizeof(double), stream);
            cudss_pcg_update_xr_kernel<<<blocks, threads, 0, stream>>>(
                d_p, d_ap, alpha, cs.n_dof, cs.d_sol, d_r, &d_red[0]);
            if (!elasto_rbm_project_dof_vector(ctx, cs.d_sol, stream)) return false;

            double r2 = 0.0;
            derr = fullmag_fdm_receipt_cuda_memcpy_async(
                ctx, &r2, &d_red[0], sizeof(double), cudaMemcpyDeviceToHost, stream);
            if (derr != cudaSuccess) { set_cudss_cuda_error(ctx, "pcg_r2.d2h", derr); return false; }
            if (stream != nullptr) cudaStreamSynchronize(stream); else cudaDeviceSynchronize();
            fullmag_fdm_record_control_scalar_d2h(ctx, sizeof(double));
            fullmag_fdm_record_control_scalar_host_sync(ctx);

            rel_res = std::sqrt(r2) / rhs_norm;
            if (!std::isfinite(rel_res)) {
                ctx.last_error = "fdm_gpu_cuda.elastic_cudss: non-finite PCG refinement residual";
                return false;
            }
            if (rel_res <= rtol) break;

            if (!apply_cudss_precond(d_r, d_z, "pcg_zk")) return false;
            cudaMemsetAsync(&d_red[3], 0, sizeof(double), stream);
            cudss_dot_kernel<<<blocks, threads, 0, stream>>>(d_r, d_z, cs.n_dof, &d_red[3]);
            double rz_new = 0.0;
            derr = fullmag_fdm_receipt_cuda_memcpy_async(
                ctx, &rz_new, &d_red[3], sizeof(double), cudaMemcpyDeviceToHost, stream);
            if (derr != cudaSuccess) { set_cudss_cuda_error(ctx, "pcg_rzn.d2h", derr); return false; }
            if (stream != nullptr) cudaStreamSynchronize(stream); else cudaDeviceSynchronize();
            fullmag_fdm_record_control_scalar_d2h(ctx, sizeof(double));
            fullmag_fdm_record_control_scalar_host_sync(ctx);

            const double beta = (std::fabs(rz) > 1.0e-300) ? (rz_new / rz) : 0.0;
            rz = rz_new;
            cudss_pcg_update_p_kernel<<<blocks, threads, 0, stream>>>(d_z, beta, cs.n_dof, d_p);
        }

        /* Final true residual check against exact K_h (fail closed if unconverged!) */
        if (!elasto_apply_stiffness_matvec(ctx, cs.d_sol, d_ap, stream)) return false;
        cudss_residual_vec_kernel<<<blocks, threads, 0, stream>>>(cs.d_rhs, d_ap, cs.n_dof, d_r);

        cudaMemsetAsync(&d_red[0], 0, sizeof(double), stream);
        cudss_dot_kernel<<<blocks, threads, 0, stream>>>(d_r, d_r, cs.n_dof, &d_red[0]);
        double r2_fin = 0.0;
        derr = fullmag_fdm_receipt_cuda_memcpy_async(
            ctx, &r2_fin, &d_red[0], sizeof(double), cudaMemcpyDeviceToHost, stream);
        if (derr != cudaSuccess) { set_cudss_cuda_error(ctx, "res_fin.d2h", derr); return false; }
        if (stream != nullptr) cudaStreamSynchronize(stream); else cudaDeviceSynchronize();
        fullmag_fdm_record_control_scalar_d2h(ctx, sizeof(double));
        fullmag_fdm_record_control_scalar_host_sync(ctx);
        rel_res = std::sqrt(r2_fin) / rhs_norm;
        if (!std::isfinite(rel_res) || rel_res > rtol) {
            ctx.last_error = "fdm_gpu_cuda.elastic_cudss: PCG refinement failed to converge (rel_res=" +
                             std::to_string(rel_res) + ", rtol=" + std::to_string(rtol) + ")";
            return false;
        }
    }

    /* 6. Scatter equilibrium u_dof -> padded ws->u and refresh boundary ghost shear strains! */
    if (!elasto_scatter_dof_to_padded_u(ctx, cs.d_sol, stream)) return false;
    const bool saved_kv = ws->has_any_kv;
    ws->has_any_kv = false;
    const bool ok_ghost = elasto_solve_boundary_ghost_shear_fp64(ctx, d_m_mech, time_s, 0.0, false, stream);
    ws->has_any_kv = saved_kv;
    if (!ok_ghost) return false;

    /* Zero velocity in quasistatic equilibrium */
    cudaMemsetAsync(ws->v.x, 0, ws->padded_fx_count * sizeof(double), stream);
    cudaMemsetAsync(ws->v.y, 0, ws->padded_fy_count * sizeof(double), stream);
    cudaMemsetAsync(ws->v.z, 0, ws->padded_fz_count * sizeof(double), stream);

    ws->last_residual_norm = rel_res;
    fullmag_fdm_mark_device_operator(ctx, FULLMAG_FDM_OPERATOR_MECH_DIRECT_SOLVE);
    const cudaError_t err = cudaGetLastError();
    if (err != cudaSuccess) { set_cudss_cuda_error(ctx, "solve", err); return false; }
    return true;
#endif
}

} // namespace elastodynamics
} // namespace fdm
} // namespace fullmag
