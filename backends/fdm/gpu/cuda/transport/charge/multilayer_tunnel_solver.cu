#include "multilayer_tunnel_solver.cuh"

#include <algorithm>
#include <cmath>
#include <cstdio>
#include <cstring>
#include <limits>
#include <string>
#include <vector>

namespace fullmag {
namespace fdm {

namespace {

constexpr int kBlockSize = 256;

__device__ inline double atomicAdd_f64(double *addr, double val) {
#if defined(__CUDA_ARCH__) && (__CUDA_ARCH__ >= 600)
    return atomicAdd(addr, val);
#else
    unsigned long long *uaddr = reinterpret_cast<unsigned long long *>(addr);
    unsigned long long old = *uaddr;
    unsigned long long assumed;
    do {
        assumed = old;
        old = atomicCAS(
            uaddr,
            assumed,
            __double_as_longlong(val + __longlong_as_double(assumed)));
    } while (assumed != old);
    return __longlong_as_double(old);
#endif
}

__device__ inline void atomicMax_pos_f64(double *addr, double val) {
    if (!(val > 0.0) || !isfinite(val)) {
        return;
    }
    unsigned long long *uaddr = reinterpret_cast<unsigned long long *>(addr);
    unsigned long long old = *uaddr;
    const unsigned long long candidate = __double_as_longlong(val);
    while (candidate > old) {
        const unsigned long long prev = atomicCAS(uaddr, old, candidate);
        if (prev == old) {
            break;
        }
        old = prev;
    }
}

static bool validate_mtj_prefix(
    const fullmag_abi_prefix_v1 &prefix,
    uint32_t min_size,
    std::string &error)
{
    if (prefix.abi_version != FULLMAG_MTJ_ABI_V1 ||
        prefix.struct_version != FULLMAG_MTJ_STRUCT_VERSION_V1 ||
        prefix.struct_size < min_size ||
        prefix.reserved_flags != 0 ||
        prefix.reserved0 != 0) {
        error = "mtj_m12_abi_v1_prefix_mismatch";
        return false;
    }
    if ((prefix.required_features & ~FULLMAG_MTJ_KNOWN_FEATURES_V1) != 0) {
        error = "mtj_m12_abi_v1_unknown_required_feature";
        return false;
    }
    return true;
}

template <typename T>
static bool alloc_dev_array(
    Context &ctx,
    T *&ptr,
    size_t count,
    const char *label)
{
    ptr = nullptr;
    if (count == 0) {
        return true;
    }
    const cudaError_t err = context_gpu_workspace_cuda_malloc(ctx, &ptr, count * sizeof(T));
    if (err != cudaSuccess) {
        ctx.last_error = std::string(label) + ": " + cudaGetErrorString(err);
        ptr = nullptr;
        return false;
    }
    return true;
}

template <typename T>
static bool alloc_and_upload_dev_array(
    Context &ctx,
    T *&ptr,
    const T *src,
    size_t count,
    const char *label)
{
    if (!alloc_dev_array(ctx, ptr, count, label)) {
        return false;
    }
    if (count == 0) {
        return true;
    }
    const cudaError_t err = fullmag_fdm_receipt_cuda_memcpy(
        ctx,
        const_cast<void *>(reinterpret_cast<const void *>(ptr)),
        reinterpret_cast<const void *>(src),
        count * sizeof(T),
        cudaMemcpyHostToDevice);
    if (err != cudaSuccess) {
        ctx.last_error = std::string(label) + " H2D: " + cudaGetErrorString(err);
        context_gpu_workspace_cuda_free(ctx, ptr);
        ptr = nullptr;
        return false;
    }
    return true;
}

template <typename T>
static void free_dev_array(Context &ctx, T *&ptr) {
    if (ptr != nullptr) {
        context_gpu_workspace_cuda_free(ctx, ptr);
        ptr = nullptr;
    }
}

static void record_control_scalar_d2h(Context &ctx, uint64_t bytes) {
    fullmag_fdm_record_control_scalar_d2h(ctx, bytes);
    fullmag_fdm_record_control_scalar_host_sync(ctx, 1);
}

// ── CUDA Kernels for Variable-dz Multilayer FVM Charge + MgO Robin ──

__global__ void compute_barrier_cos_theta_kernel(
    const uint32_t *lower_local_cells,
    const uint32_t *upper_local_cells,
    const double *lower_mx,
    const double *lower_my,
    const double *lower_mz,
    const double *upper_mx,
    const double *upper_my,
    const double *upper_mz,
    uint32_t pair_count,
    double *out_cos_theta)
{
    const uint32_t f = blockIdx.x * blockDim.x + threadIdx.x;
    if (f >= pair_count) return;
    const uint32_t cl = lower_local_cells[f];
    const uint32_t cu = upper_local_cells[f];
    const double dot =
        lower_mx[cl] * upper_mx[cu] +
        lower_my[cl] * upper_my[cu] +
        lower_mz[cl] * upper_mz[cu];
    out_cos_theta[f] = fmax(-1.0, fmin(1.0, dot));
}

__global__ void check_barrier_mag_diff_kernel(
    const uint32_t *lower_local_cells,
    const uint32_t *upper_local_cells,
    const double *lower_mx,
    const double *lower_my,
    const double *lower_mz,
    const double *upper_mx,
    const double *upper_my,
    const double *upper_mz,
    const double *ref_lx,
    const double *ref_ly,
    const double *ref_lz,
    const double *ref_ux,
    const double *ref_uy,
    const double *ref_uz,
    uint32_t pair_count,
    double *out_max_diff)
{
    __shared__ double sdata[kBlockSize];
    const uint32_t tid = threadIdx.x;
    const uint32_t f = blockIdx.x * blockDim.x + tid;
    double local_max = 0.0;
    if (f < pair_count) {
        const uint32_t cl = lower_local_cells[f];
        const uint32_t cu = upper_local_cells[f];
        local_max = fmax(local_max, fabs(lower_mx[cl] - ref_lx[f]));
        local_max = fmax(local_max, fabs(lower_my[cl] - ref_ly[f]));
        local_max = fmax(local_max, fabs(lower_mz[cl] - ref_lz[f]));
        local_max = fmax(local_max, fabs(upper_mx[cu] - ref_ux[f]));
        local_max = fmax(local_max, fabs(upper_my[cu] - ref_uy[f]));
        local_max = fmax(local_max, fabs(upper_mz[cu] - ref_uz[f]));
    }
    sdata[tid] = local_max;
    __syncthreads();
    for (uint32_t s = blockDim.x / 2; s > 0; s >>= 1) {
        if (tid < s) {
            sdata[tid] = fmax(sdata[tid], sdata[tid + s]);
        }
        __syncthreads();
    }
    if (tid == 0 && sdata[0] > 0.0) {
        atomicMax_pos_f64(out_max_diff, sdata[0]);
    }
}

__global__ void snapshot_barrier_ref_m_kernel(
    const uint32_t *lower_local_cells,
    const uint32_t *upper_local_cells,
    const double *lower_mx,
    const double *lower_my,
    const double *lower_mz,
    const double *upper_mx,
    const double *upper_my,
    const double *upper_mz,
    uint32_t pair_count,
    double *ref_lx,
    double *ref_ly,
    double *ref_lz,
    double *ref_ux,
    double *ref_uy,
    double *ref_uz)
{
    const uint32_t f = blockIdx.x * blockDim.x + threadIdx.x;
    if (f >= pair_count) return;
    const uint32_t cl = lower_local_cells[f];
    const uint32_t cu = upper_local_cells[f];
    ref_lx[f] = lower_mx[cl];
    ref_ly[f] = lower_my[cl];
    ref_lz[f] = lower_mz[cl];
    ref_ux[f] = upper_mx[cu];
    ref_uy[f] = upper_my[cu];
    ref_uz[f] = upper_mz[cu];
}

__global__ void eval_linear_barrier_conductance_kernel(
    TunnelBarrierParamsDevice bp,
    const double *cos_theta,
    const double *face_areas,
    const double *r_metal,
    double *out_g_local,
    double *out_g_diff,
    double *out_t_mgo,
    uint32_t *out_bad_monotone)
{
    const uint32_t f = blockIdx.x * blockDim.x + threadIdx.x;
    if (f >= bp.pair_count) return;
    double g = 0.0;
    double g_diff = 0.0;
    eval_bdr_conductance(bp, cos_theta[f], 0.0, g, g_diff);
    if (!(g > 0.0) || !(g_diff > 0.0) || !isfinite(g) || !isfinite(g_diff)) {
        atomicOr(out_bad_monotone, 1u);
        out_g_local[f] = 0.0;
        out_g_diff[f] = 0.0;
        out_t_mgo[f] = 0.0;
        return;
    }
    out_g_local[f] = g;
    out_g_diff[f] = g_diff;
    out_t_mgo[f] = face_areas[f] / (r_metal[f] + 1.0 / g);
}

/// Solve exact scalar Robin jump equation V + R_metal * g(theta, V) * V = Phi_a - Phi_b
/// per barrier face and evaluate (g_local, g_diff, tangent T_tan = A / (R_metal + 1/G_diff)).
__global__ void solve_nonlinear_barrier_faces_kernel(
    TunnelBarrierParamsDevice bp,
    const uint32_t *lower_global_cells,
    const uint32_t *upper_global_cells,
    const double *phi,
    const double *cos_theta,
    const double *face_areas,
    const double *r_metal,
    double *delta_phi,
    double *delta_phi_prev,
    double *out_g_local,
    double *out_g_diff,
    double *out_t_tan,
    DeviceMtjStageMetrics *metrics)
{
    const uint32_t f = blockIdx.x * blockDim.x + threadIdx.x;
    if (f >= bp.pair_count) return;

    const double dphi_cell = phi[lower_global_cells[f]] - phi[upper_global_cells[f]];
    const double rm = r_metal[f];
    const double cth = cos_theta[f];
    const double prev_v = delta_phi[f];
    delta_phi_prev[f] = prev_v;

    // Warm-start from linear approximation if prev_v is far off
    double g0 = 0.0;
    double gd0 = 0.0;
    eval_bdr_conductance(bp, cth, prev_v, g0, gd0);
    double v = prev_v;
    if (!isfinite(v) || fabs(v) > fabs(dphi_cell) + 1.0) {
        v = dphi_cell / (1.0 + rm * fmax(g0, 0.0));
    }

    double g = 0.0;
    double g_diff = 0.0;
    bool bad = false;
    for (int it = 0; it < 12; ++it) {
        eval_bdr_conductance(bp, cth, v, g, g_diff);
        if (!(g > 0.0) || !(g_diff > 0.0) || !isfinite(g) || !isfinite(g_diff)) {
            bad = true;
            break;
        }
        const double res = v + rm * g * v - dphi_cell;
        const double jac = 1.0 + rm * g_diff;
        const double dv = -res / jac;
        v += dv;
        if (fabs(dv) <= 1.0e-14 * (1.0 + fabs(v))) {
            break;
        }
    }
    eval_bdr_conductance(bp, cth, v, g, g_diff);
    if (bad || !(g > 0.0) || !(g_diff > 0.0) || !isfinite(g) || !isfinite(g_diff) || !isfinite(v)) {
        atomicOr(&metrics->bad_monotone, 1u);
        out_g_local[f] = 0.0;
        out_g_diff[f] = 0.0;
        out_t_tan[f] = 0.0;
        return;
    }

    delta_phi[f] = v;
    out_g_local[f] = g;
    out_g_diff[f] = g_diff;
    out_t_tan[f] = face_areas[f] / (rm + 1.0 / g_diff);

    const double diff_v = fabs(v - prev_v);
    if (diff_v > 0.0) {
        atomicMax_pos_f64(&metrics->max_delta_dphi, diff_v);
    }
    const double abs_v = fabs(v);
    if (abs_v > 0.0) {
        atomicMax_pos_f64(&metrics->max_dphi, abs_v);
    }
    const double area = face_areas[f];
    const double j_n = g * v;
    atomicAdd_f64(&metrics->i_mgo, area * j_n);
    atomicAdd_f64(&metrics->barrier_joule_w, area * j_n * v);
}

__global__ void scatter_barrier_t_to_tzp_kernel(
    const uint32_t *lower_global_cells,
    const double *t_mgo,
    uint32_t pair_count,
    double *tzp_live)
{
    const uint32_t f = blockIdx.x * blockDim.x + threadIdx.x;
    if (f >= pair_count) return;
    tzp_live[lower_global_cells[f]] = t_mgo[f];
}

__global__ void assemble_diag_kernel(
    uint32_t nx,
    uint32_t ny,
    uint32_t nz_total,
    const uint8_t *active,
    const double *txp,
    const double *typ,
    const double *tzp_live,
    const double *t_bot_dir,
    const double *t_top_dir,
    double *diag)
{
    const uint64_t nxy = static_cast<uint64_t>(nx) * ny;
    const uint64_t total = nxy * nz_total;
    const uint64_t gid = static_cast<uint64_t>(blockIdx.x) * blockDim.x + threadIdx.x;
    if (gid >= total) return;
    if (active[gid] == 0) {
        diag[gid] = 1.0;
        return;
    }
    const uint32_t iz = static_cast<uint32_t>(gid / nxy);
    const uint64_t rem = gid - static_cast<uint64_t>(iz) * nxy;
    const uint32_t iy = static_cast<uint32_t>(rem / nx);
    const uint32_t ix = static_cast<uint32_t>(rem - static_cast<uint64_t>(iy) * nx);

    double d = t_bot_dir[gid] + t_top_dir[gid];
    if (ix + 1 < nx) d += txp[gid];
    if (ix > 0) d += txp[gid - 1];
    if (iy + 1 < ny) d += typ[gid];
    if (iy > 0) d += typ[gid - nx];
    if (iz + 1 < nz_total) d += tzp_live[gid];
    if (iz > 0) d += tzp_live[gid - nxy];
    diag[gid] = (d > 0.0) ? d : 1.0;
}

/// For any non-vertically-aligned barrier faces (rare fallback), add their diagonal terms.
__global__ void add_off_column_barrier_diag_kernel(
    const uint32_t *lower_global_cells,
    const uint32_t *upper_global_cells,
    const double *t_mgo,
    uint32_t pair_count,
    double *diag)
{
    const uint32_t f = blockIdx.x * blockDim.x + threadIdx.x;
    if (f >= pair_count) return;
    const double t = t_mgo[f];
    atomicAdd_f64(&diag[lower_global_cells[f]], t);
    atomicAdd_f64(&diag[upper_global_cells[f]], t);
}

/// Factor exact per-(ix,iy) vertical z-column tridiagonal matrix for PCG preconditioner.
/// For terminal-anchored vertically connected columns, uses the pure vertical diagonal
/// (excluding lateral T_xy) so 1D-uniform stacks solve in 1 PCG iteration; falls back to
/// full diag (including T_xy) for floating columns without terminals so M remains strictly SPD.
__global__ void factor_z_thomas_kernel(
    uint32_t nx,
    uint32_t ny,
    uint32_t nz_total,
    const uint8_t *active,
    const double *diag,
    const double *tzp_live,
    const double *t_bot_dir,
    const double *t_top_dir,
    double *c_prime,
    double *inv_denom)
{
    const uint64_t nxy = static_cast<uint64_t>(nx) * ny;
    const uint64_t col = static_cast<uint64_t>(blockIdx.x) * blockDim.x + threadIdx.x;
    if (col >= nxy) return;

    bool has_terminal = false;
    bool all_linked = true;
    uint32_t active_count = 0;
    for (uint32_t k = 0; k < nz_total; ++k) {
        const uint64_t gid = static_cast<uint64_t>(k) * nxy + col;
        if (active[gid] == 0) continue;
        ++active_count;
        if (t_bot_dir[gid] > 0.0 || t_top_dir[gid] > 0.0) {
            has_terminal = true;
        }
        if (k + 1 < nz_total && active[gid + nxy] != 0 && !(tzp_live[gid] > 0.0)) {
            all_linked = false;
        }
        if (k > 0 && active[gid - nxy] == 0 && active_count > 1) {
            all_linked = false;
        }
    }
    const bool use_pure_z = has_terminal && all_linked;

    double s_prev = 0.0;
    double prev_t = 0.0;
    for (uint32_t k = 0; k < nz_total; ++k) {
        const uint64_t gid = static_cast<uint64_t>(k) * nxy + col;
        const bool is_act = (active[gid] != 0);
        if (!is_act) {
            inv_denom[gid] = 1.0;
            c_prime[gid] = 0.0;
            s_prev = 0.0;
            prev_t = 0.0;
            continue;
        }
        const bool has_above = (k + 1 < nz_total) && (active[gid + nxy] != 0);
        const bool has_below = (k > 0) && (active[gid - nxy] != 0);
        const double t_below = has_below ? prev_t : 0.0;
        const double t_above = has_above ? tzp_live[gid] : 0.0;
        const double excess_k = use_pure_z
            ? (t_bot_dir[gid] + t_top_dir[gid])
            : fmax(0.0, diag[gid] - t_below - t_above);
        const double series_below = (has_below && (s_prev + t_below) > 0.0)
            ? ((t_below * s_prev) / (s_prev + t_below))
            : 0.0;
        const double s_k = excess_k + series_below;
        double denom = s_k + t_above;
        if (!(denom > 1.0e-300)) {
            denom = 1.0;
        }
        const double inv_d = 1.0 / denom;
        inv_denom[gid] = inv_d;
        c_prime[gid] = has_above ? (-t_above * inv_d) : 0.0;
        s_prev = s_k;
        prev_t = tzp_live[gid];
    }
}

/// Apply z-column Thomas preconditioner z = M^{-1} r AND accumulate dot(r, z) into *out_rz.
__global__ void apply_z_thomas_and_dot_kernel(
    uint32_t nx,
    uint32_t ny,
    uint32_t nz_total,
    const uint8_t *active,
    const double *tzp_live,
    const double *c_prime,
    const double *inv_denom,
    const double *r,
    double *z,
    double *out_rz)
{
    __shared__ double sdata[kBlockSize];
    const uint32_t tid = threadIdx.x;
    const uint64_t nxy = static_cast<uint64_t>(nx) * ny;
    const uint64_t col = static_cast<uint64_t>(blockIdx.x) * blockDim.x + tid;

    double col_rz = 0.0;
    if (col < nxy) {
        // Forward sweep (stores temporary d' in z[])
        double prev_d = 0.0;
        for (uint32_t k = 0; k < nz_total; ++k) {
            const uint64_t gid = static_cast<uint64_t>(k) * nxy + col;
            if (active[gid] == 0) {
                z[gid] = 0.0;
                prev_d = 0.0;
                continue;
            }
            const double a_k = (k > 0 && active[gid - nxy] != 0) ? -tzp_live[gid - nxy] : 0.0;
            const double d_val = (r[gid] - a_k * prev_d) * inv_denom[gid];
            z[gid] = d_val;
            prev_d = d_val;
        }
        // Back substitution
        double next_z = 0.0;
        for (int k = static_cast<int>(nz_total) - 1; k >= 0; --k) {
            const uint64_t gid = static_cast<uint64_t>(k) * nxy + col;
            if (active[gid] == 0) {
                z[gid] = 0.0;
                next_z = 0.0;
                continue;
            }
            const double zk = z[gid] - c_prime[gid] * next_z;
            z[gid] = zk;
            next_z = zk;
            col_rz += r[gid] * zk;
        }
    }
    sdata[tid] = col_rz;
    __syncthreads();
    for (uint32_t s = blockDim.x / 2; s > 0; s >>= 1) {
        if (tid < s) {
            sdata[tid] += sdata[tid + s];
        }
        __syncthreads();
    }
    if (tid == 0 && sdata[0] != 0.0) {
        atomicAdd_f64(out_rz, sdata[0]);
    }
}

__global__ void fvm_spmv_kernel(
    uint32_t nx,
    uint32_t ny,
    uint32_t nz_total,
    const uint8_t *active,
    const double *txp,
    const double *typ,
    const double *tzp_live,
    const double *t_bot_dir,
    const double *t_top_dir,
    const double *x,
    double *y)
{
    const uint64_t nxy = static_cast<uint64_t>(nx) * ny;
    const uint64_t total = nxy * nz_total;
    const uint64_t gid = static_cast<uint64_t>(blockIdx.x) * blockDim.x + threadIdx.x;
    if (gid >= total) return;
    if (active[gid] == 0) {
        y[gid] = 0.0;
        return;
    }
    const uint32_t iz = static_cast<uint32_t>(gid / nxy);
    const uint64_t rem = gid - static_cast<uint64_t>(iz) * nxy;
    const uint32_t iy = static_cast<uint32_t>(rem / nx);
    const uint32_t ix = static_cast<uint32_t>(rem - static_cast<uint64_t>(iy) * nx);

    const double x0 = x[gid];
    double sum = (t_bot_dir[gid] + t_top_dir[gid]) * x0;
    if (ix + 1 < nx && active[gid + 1] != 0) sum += txp[gid] * (x0 - x[gid + 1]);
    if (ix > 0 && active[gid - 1] != 0) sum += txp[gid - 1] * (x0 - x[gid - 1]);
    if (iy + 1 < ny && active[gid + nx] != 0) sum += typ[gid] * (x0 - x[gid + nx]);
    if (iy > 0 && active[gid - nx] != 0) sum += typ[gid - nx] * (x0 - x[gid - nx]);
    if (iz + 1 < nz_total && active[gid + nxy] != 0) sum += tzp_live[gid] * (x0 - x[gid + nxy]);
    if (iz > 0 && active[gid - nxy] != 0) sum += tzp_live[gid - nxy] * (x0 - x[gid - nxy]);
    y[gid] = sum;
}

__global__ void add_off_column_barrier_spmv_kernel(
    const uint32_t *lower_global_cells,
    const uint32_t *upper_global_cells,
    const double *t_mgo,
    const double *x,
    uint32_t pair_count,
    double *y)
{
    const uint32_t f = blockIdx.x * blockDim.x + threadIdx.x;
    if (f >= pair_count) return;
    const uint32_t a = lower_global_cells[f];
    const uint32_t b = upper_global_cells[f];
    const double flux = t_mgo[f] * (x[a] - x[b]);
    atomicAdd_f64(&y[a], +flux);
    atomicAdd_f64(&y[b], -flux);
}

__global__ void dot_product_kernel(
    const uint8_t *active,
    const double *a,
    const double *b,
    uint64_t total,
    double *out_dot)
{
    __shared__ double sdata[kBlockSize];
    const uint32_t tid = threadIdx.x;
    const uint64_t gid = static_cast<uint64_t>(blockIdx.x) * blockDim.x + tid;
    double val = 0.0;
    if (gid < total && active[gid] != 0) {
        val = a[gid] * b[gid];
    }
    sdata[tid] = val;
    __syncthreads();
    for (uint32_t s = blockDim.x / 2; s > 0; s >>= 1) {
        if (tid < s) sdata[tid] += sdata[tid + s];
        __syncthreads();
    }
    if (tid == 0 && sdata[0] != 0.0) {
        atomicAdd_f64(out_dot, sdata[0]);
    }
}

__global__ void pcg_init_residual_kernel(
    const uint8_t *active,
    const double *rhs,
    const double *ax,
    uint64_t total,
    double *r,
    DevicePcgScalars *sc)
{
    __shared__ double sb[kBlockSize];
    __shared__ double sr[kBlockSize];
    const uint32_t tid = threadIdx.x;
    const uint64_t gid = static_cast<uint64_t>(blockIdx.x) * blockDim.x + tid;
    double b2 = 0.0;
    double r2 = 0.0;
    if (gid < total) {
        if (active[gid] != 0) {
            const double bv = rhs[gid];
            const double rv = bv - ax[gid];
            r[gid] = rv;
            b2 = bv * bv;
            r2 = rv * rv;
        } else {
            r[gid] = 0.0;
        }
    }
    sb[tid] = b2;
    sr[tid] = r2;
    __syncthreads();
    for (uint32_t s = blockDim.x / 2; s > 0; s >>= 1) {
        if (tid < s) {
            sb[tid] += sb[tid + s];
            sr[tid] += sr[tid + s];
        }
        __syncthreads();
    }
    if (tid == 0) {
        if (sb[0] != 0.0) atomicAdd_f64(&sc->b_norm2, sb[0]);
        if (sr[0] != 0.0) atomicAdd_f64(&sc->r_norm2, sr[0]);
    }
}

__global__ void pcg_copy_z_to_p_kernel(
    const uint8_t *active,
    const double *z,
    double *p,
    uint64_t total,
    DevicePcgScalars *sc,
    double rel_tol)
{
    const uint64_t gid = static_cast<uint64_t>(blockIdx.x) * blockDim.x + threadIdx.x;
    if (gid == 0) {
        sc->rz = sc->rz_new;
        const double rhs_scale = fmax(sc->b_norm2, 1.0e-36);
        sc->converged = (sc->r_norm2 <= rel_tol * rel_tol * rhs_scale) ? 1u : 0u;
    }
    if (gid < total) {
        p[gid] = (active[gid] != 0) ? z[gid] : 0.0;
    }
}

__global__ void pcg_compute_alpha_kernel(
    DevicePcgScalars *sc,
    double eff_rel_tol,
    double base_rel_tol)
{
    if (blockIdx.x != 0 || threadIdx.x != 0) return;
    const double rhs_scale = fmax(sc->b_norm2, 1.0e-36);
    if (sc->converged != 0 || sc->r_norm2 <= eff_rel_tol * eff_rel_tol * rhs_scale) {
        sc->alpha = 0.0;
        sc->converged = 1u;
        return;
    }
    if (!(sc->pAp > 0.0) || !isfinite(sc->pAp) || !isfinite(sc->rz)) {
        sc->alpha = 0.0;
        if (sc->r_norm2 <= base_rel_tol * base_rel_tol * rhs_scale) {
            sc->converged = 1u;
        } else {
            sc->bad_state = 1u;
        }
        return;
    }
    sc->alpha = sc->rz / sc->pAp;
    sc->r_norm2 = 0.0;
    sc->rz_new = 0.0;
}

__global__ void pcg_update_xr_kernel(
    const uint8_t *active,
    const DevicePcgScalars *sc,
    const double *p,
    const double *ap,
    uint64_t total,
    double *x,
    double *r,
    double *out_r_norm2)
{
    __shared__ double sr[kBlockSize];
    const uint32_t tid = threadIdx.x;
    const uint64_t gid = static_cast<uint64_t>(blockIdx.x) * blockDim.x + tid;
    double r2 = 0.0;
    if (gid < total && active[gid] != 0) {
        const double alpha = sc->alpha;
        if (alpha != 0.0) {
            x[gid] += alpha * p[gid];
            r[gid] -= alpha * ap[gid];
        }
        const double rv = r[gid];
        r2 = rv * rv;
    }
    sr[tid] = r2;
    __syncthreads();
    for (uint32_t s = blockDim.x / 2; s > 0; s >>= 1) {
        if (tid < s) sr[tid] += sr[tid + s];
        __syncthreads();
    }
    if (tid == 0 && sr[0] != 0.0) {
        atomicAdd_f64(out_r_norm2, sr[0]);
    }
}

__global__ void pcg_compute_beta_kernel(DevicePcgScalars *sc, double eff_rel_tol) {
    if (blockIdx.x != 0 || threadIdx.x != 0) return;
    const double rhs_scale = fmax(sc->b_norm2, 1.0e-36);
    if (sc->r_norm2 <= eff_rel_tol * eff_rel_tol * rhs_scale) {
        sc->beta = 0.0;
        sc->converged = 1u;
        return;
    }
    if (sc->rz <= 0.0 || sc->rz_new <= 0.0 || !isfinite(sc->rz_new)) {
        sc->beta = 0.0;
        sc->converged = 1u;
        return;
    }
    sc->beta = sc->rz_new / sc->rz;
    sc->rz = sc->rz_new;
    sc->pAp = 0.0;
}

__global__ void pcg_update_p_kernel(
    const uint8_t *active,
    const DevicePcgScalars *sc,
    const double *z,
    uint64_t total,
    double *p)
{
    const uint64_t gid = static_cast<uint64_t>(blockIdx.x) * blockDim.x + threadIdx.x;
    if (gid >= total) return;
    if (active[gid] == 0) {
        p[gid] = 0.0;
        return;
    }
    if (sc->converged == 0) {
        p[gid] = z[gid] + sc->beta * p[gid];
    }
}

/// Assemble negative nonlinear FVM residual: rhs = -R_FVM(Phi, V_junc).
__global__ void assemble_nonlinear_fvm_neg_residual_kernel(
    uint32_t nx,
    uint32_t ny,
    uint32_t nz_total,
    const uint8_t *active,
    const double *txp,
    const double *typ,
    const double *tzp_static,
    const double *t_bot_dir,
    const double *t_top_dir,
    const double *phi,
    const mtj_circuit::CircuitRuntimePod *circ_rt,
    double *neg_res)
{
    const uint64_t nxy = static_cast<uint64_t>(nx) * ny;
    const uint64_t total = nxy * nz_total;
    const uint64_t gid = static_cast<uint64_t>(blockIdx.x) * blockDim.x + threadIdx.x;
    if (gid >= total) return;
    if (active[gid] == 0) {
        neg_res[gid] = 0.0;
        return;
    }
    const uint32_t iz = static_cast<uint32_t>(gid / nxy);
    const uint64_t rem = gid - static_cast<uint64_t>(iz) * nxy;
    const uint32_t iy = static_cast<uint32_t>(rem / nx);
    const uint32_t ix = static_cast<uint32_t>(rem - static_cast<uint64_t>(iy) * nx);

    const double p0 = phi[gid];
    const double v_junc = circ_rt->y_stage[0];
    double res = t_top_dir[gid] * p0 + t_bot_dir[gid] * (p0 - v_junc);
    if (ix + 1 < nx && active[gid + 1] != 0) res += txp[gid] * (p0 - phi[gid + 1]);
    if (ix > 0 && active[gid - 1] != 0) res += txp[gid - 1] * (p0 - phi[gid - 1]);
    if (iy + 1 < ny && active[gid + nx] != 0) res += typ[gid] * (p0 - phi[gid + nx]);
    if (iy > 0 && active[gid - nx] != 0) res += typ[gid - nx] * (p0 - phi[gid - nx]);
    if (iz + 1 < nz_total && active[gid + nxy] != 0) res += tzp_static[gid] * (p0 - phi[gid + nxy]);
    if (iz > 0 && active[gid - nxy] != 0) res += tzp_static[gid - nxy] * (p0 - phi[gid - nxy]);
    neg_res[gid] = -res;
}

__global__ void add_barrier_flux_to_neg_residual_kernel(
    const uint32_t *lower_global_cells,
    const uint32_t *upper_global_cells,
    const double *face_areas,
    const double *g_local,
    const double *delta_phi,
    uint32_t pair_count,
    double *neg_res)
{
    const uint32_t f = blockIdx.x * blockDim.x + threadIdx.x;
    if (f >= pair_count) return;
    // Outward current from lower cell a into upper cell b is I_f = A_f * g_f * DeltaPhi_f.
    // Residual R_a += +I_f => neg_res[a] += -I_f; R_b += -I_f => neg_res[b] += +I_f.
    const double i_f = face_areas[f] * g_local[f] * delta_phi[f];
    atomicAdd_f64(&neg_res[lower_global_cells[f]], -i_f);
    atomicAdd_f64(&neg_res[upper_global_cells[f]], +i_f);
}

__global__ void reduce_terminal_currents_kernel(
    const uint8_t *active,
    const double *t_bot_dir,
    const double *t_top_dir,
    const double *phi,
    const double *delta_phi_0,
    const double *phi_sens,
    double v_junc_const,
    const mtj_circuit::CircuitRuntimePod *circ_rt_opt,
    uint64_t total,
    double *out_i_bot,
    double *out_i_top,
    double *out_g_tan)
{
    __shared__ double sb[kBlockSize];
    __shared__ double st[kBlockSize];
    __shared__ double sg[kBlockSize];
    const uint32_t tid = threadIdx.x;
    const uint64_t gid = static_cast<uint64_t>(blockIdx.x) * blockDim.x + tid;
    double ib = 0.0;
    double it = 0.0;
    double gt = 0.0;
    if (gid < total && active[gid] != 0) {
        const double vj = (circ_rt_opt != nullptr) ? circ_rt_opt->y_stage[0] : v_junc_const;
        const double tb = t_bot_dir[gid];
        if (tb > 0.0) {
            const double p_eff = phi[gid] + ((delta_phi_0 != nullptr) ? delta_phi_0[gid] : 0.0);
            ib = tb * (vj - p_eff);
            if (phi_sens != nullptr) {
                gt = tb * (1.0 - phi_sens[gid]);
            }
        }
        const double tt = t_top_dir[gid];
        if (tt > 0.0) {
            it = tt * phi[gid];
        }
    }
    sb[tid] = ib;
    st[tid] = it;
    sg[tid] = gt;
    __syncthreads();
    for (uint32_t s = blockDim.x / 2; s > 0; s >>= 1) {
        if (tid < s) {
            sb[tid] += sb[tid + s];
            st[tid] += st[tid + s];
            sg[tid] += sg[tid + s];
        }
        __syncthreads();
    }
    if (tid == 0) {
        if (out_i_bot != nullptr && sb[0] != 0.0) atomicAdd_f64(out_i_bot, sb[0]);
        if (out_i_top != nullptr && st[0] != 0.0) atomicAdd_f64(out_i_top, st[0]);
        if (out_g_tan != nullptr && sg[0] != 0.0) atomicAdd_f64(out_g_tan, sg[0]);
    }
}

__global__ void compute_unit_barrier_metrics_kernel(
    const uint32_t *lower_global_cells,
    const uint32_t *upper_global_cells,
    const double *face_areas,
    const double *r_metal,
    const double *g_local,
    const double *phi_unit,
    uint32_t pair_count,
    double *out_delta_phi_unit,
    DeviceMtjStageMetrics *metrics)
{
    const uint32_t f = blockIdx.x * blockDim.x + threadIdx.x;
    if (f >= pair_count) return;
    const double dp_cell = phi_unit[lower_global_cells[f]] - phi_unit[upper_global_cells[f]];
    const double g = g_local[f];
    const double v_unit = dp_cell / (1.0 + g * r_metal[f]);
    out_delta_phi_unit[f] = v_unit;
    const double area = face_areas[f];
    const double j_n = g * v_unit;
    atomicAdd_f64(&metrics->i_mgo, area * j_n);
    atomicAdd_f64(&metrics->barrier_joule_w, area * j_n * v_unit);
    atomicMax_pos_f64(&metrics->max_dphi, fabs(v_unit));
}

__global__ void scale_vector_by_stage_vjunc_kernel(
    const double *src,
    const mtj_circuit::CircuitRuntimePod *circ_rt,
    uint64_t len,
    double *dst)
{
    const uint64_t idx = static_cast<uint64_t>(blockIdx.x) * blockDim.x + threadIdx.x;
    if (idx >= len) return;
    dst[idx] = src[idx] * circ_rt->y_stage[0];
}

__global__ void update_nonlinear_phi_kernel(
    const double *delta_phi_0,
    const double *phi_sens,
    const mtj_circuit::DeviceCircuitStageStatus *status,
    uint64_t total,
    double *phi)
{
    const uint64_t gid = static_cast<uint64_t>(blockIdx.x) * blockDim.x + threadIdx.x;
    if (gid >= total) return;
    phi[gid] += delta_phi_0[gid] + status->dv_junc_signed_v * phi_sens[gid];
}

/// Conservative cell-centered current density J_c(r) [A/m^2] reconstruction.
__global__ void reconstruct_conservative_jc_kernel(
    uint32_t nx,
    uint32_t ny,
    uint32_t nz_total,
    double dx,
    double dy,
    const double *dz_per_z,
    const uint8_t *active,
    const double *txp,
    const double *typ,
    const double *tzp_static,
    const double *t_bot_dir,
    const double *t_top_dir,
    const int32_t *tzp_barrier_id,
    const uint32_t *tzp_barrier_face,
    const double *const *barrier_g_ptrs,
    const double *const *barrier_dphi_ptrs,
    const double *const *barrier_area_ptrs,
    const double *phi,
    const mtj_circuit::CircuitRuntimePod *circ_rt,
    double *jc_x,
    double *jc_y,
    double *jc_z)
{
    const uint64_t nxy = static_cast<uint64_t>(nx) * ny;
    const uint64_t total = nxy * nz_total;
    const uint64_t gid = static_cast<uint64_t>(blockIdx.x) * blockDim.x + threadIdx.x;
    if (gid >= total) return;
    if (active[gid] == 0) {
        jc_x[gid] = 0.0;
        jc_y[gid] = 0.0;
        jc_z[gid] = 0.0;
        return;
    }

    const uint32_t iz = static_cast<uint32_t>(gid / nxy);
    const uint64_t rem = gid - static_cast<uint64_t>(iz) * nxy;
    const uint32_t iy = static_cast<uint32_t>(rem / nx);
    const uint32_t ix = static_cast<uint32_t>(rem - static_cast<uint64_t>(iy) * nx);
    const double dz = dz_per_z[iz];
    const double p0 = phi[gid];
    const double v_junc = circ_rt->y_stage[0];

    const double i_xp = (ix + 1 < nx && active[gid + 1] != 0)
        ? txp[gid] * (p0 - phi[gid + 1]) : 0.0;
    const double i_xm = (ix > 0 && active[gid - 1] != 0)
        ? txp[gid - 1] * (phi[gid - 1] - p0) : 0.0;
    jc_x[gid] = 0.5 * (i_xm + i_xp) / (dy * dz);

    const double i_yp = (iy + 1 < ny && active[gid + nx] != 0)
        ? typ[gid] * (p0 - phi[gid + nx]) : 0.0;
    const double i_ym = (iy > 0 && active[gid - nx] != 0)
        ? typ[gid - nx] * (phi[gid - nx] - p0) : 0.0;
    jc_y[gid] = 0.5 * (i_ym + i_yp) / (dx * dz);

    double i_zp = 0.0;
    if (t_top_dir[gid] > 0.0) {
        i_zp = t_top_dir[gid] * p0;
    } else if (iz + 1 < nz_total) {
        const int32_t bid = tzp_barrier_id[gid];
        if (bid >= 0) {
            const uint32_t f = tzp_barrier_face[gid];
            i_zp = barrier_area_ptrs[bid][f] * barrier_g_ptrs[bid][f] * barrier_dphi_ptrs[bid][f];
        } else if (active[gid + nxy] != 0) {
            i_zp = tzp_static[gid] * (p0 - phi[gid + nxy]);
        }
    }

    double i_zm = 0.0;
    if (t_bot_dir[gid] > 0.0) {
        i_zm = t_bot_dir[gid] * (v_junc - p0);
    } else if (iz > 0) {
        const uint64_t below = gid - nxy;
        const int32_t bid = tzp_barrier_id[below];
        if (bid >= 0) {
            const uint32_t f = tzp_barrier_face[below];
            i_zm = barrier_area_ptrs[bid][f] * barrier_g_ptrs[bid][f] * barrier_dphi_ptrs[bid][f];
        } else if (active[below] != 0) {
            i_zm = tzp_static[below] * (phi[below] - p0);
        }
    }
    jc_z[gid] = 0.5 * (i_zm + i_zp) / (dx * dy);
}

__global__ void check_breakdown_barrier_kernel(
    uint32_t barrier_index,
    double v_breakdown,
    const uint32_t *lower_local_cells,
    const uint32_t *upper_local_cells,
    const double *delta_phi,
    uint32_t pair_count,
    DeviceMtjStageMetrics *metrics)
{
    if (!(v_breakdown > 0.0)) return;
    const uint32_t f = blockIdx.x * blockDim.x + threadIdx.x;
    if (f >= pair_count) return;
    const double v = fabs(delta_phi[f]);
    const double ratio = v / v_breakdown;
    if (ratio >= 1.0) {
        atomicMax_pos_f64(&metrics->peak_ratio, ratio);
        atomicOr(&metrics->breakdown_triggered, 1u);
    }
}

__global__ void locate_breakdown_argmax_kernel(
    uint32_t barrier_index,
    double v_breakdown,
    const uint32_t *lower_local_cells,
    const uint32_t *upper_local_cells,
    const double *delta_phi,
    uint32_t pair_count,
    DeviceMtjStageMetrics *metrics)
{
    if (blockIdx.x != 0 || threadIdx.x != 0) return;
    if (!(v_breakdown > 0.0)) return;
    double best_ratio = metrics->peak_ratio;
    bool updated = false;
    uint32_t best_f = 0;
    double best_v = 0.0;
    for (uint32_t f = 0; f < pair_count; ++f) {
        const double v = fabs(delta_phi[f]);
        const double ratio = v / v_breakdown;
        if (ratio >= 1.0 && ratio > best_ratio) {
            best_ratio = ratio;
            best_f = f;
            best_v = v;
            updated = true;
        }
    }
    if (updated) {
        metrics->breakdown_triggered = 1u;
        metrics->peak_barrier_idx = barrier_index;
        metrics->peak_face_idx = best_f;
        metrics->peak_lower_cell = lower_local_cells[best_f];
        metrics->peak_upper_cell = upper_local_cells[best_f];
        metrics->peak_voltage_v = best_v;
        metrics->peak_v_breakdown_v = v_breakdown;
        metrics->peak_ratio = best_ratio;
    }
}

__global__ void copy_unit_metrics_kernel(
    const DeviceMtjStageMetrics *metrics,
    double *out_g_mtj,
    double *out_max_dphi,
    double *out_barrier_joule)
{
    if (blockIdx.x != 0 || threadIdx.x != 0) return;
    *out_g_mtj = metrics->i_bot;
    *out_max_dphi = metrics->max_dphi;
    *out_barrier_joule = metrics->barrier_joule_w;
}

// ── Host Driver Helpers for Device-Resident PCG & Matrix Assembly ──

static bool assemble_matrix_and_thomas_on_device(
    Context &ctx,
    MultilayerMtjTransportState &tr,
    cudaStream_t stream)
{
    const size_t total_bytes = static_cast<size_t>(tr.total_cells) * sizeof(double);
    if (fullmag_fdm_receipt_cuda_memcpy_async(
            ctx, tr.d_tzp_live, tr.d_tzp_static, total_bytes, cudaMemcpyDeviceToDevice, stream) !=
        cudaSuccess) {
        ctx.last_error = "mtj_numerical_cuda_memcpy(tzp_live)";
        return false;
    }

    for (const TunnelBarrierRuntime &b : tr.barriers) {
        if (b.all_vertical_aligned && b.params.pair_count > 0) {
            const int bgrid = static_cast<int>((b.params.pair_count + kBlockSize - 1) / kBlockSize);
            scatter_barrier_t_to_tzp_kernel<<<bgrid, kBlockSize, 0, stream>>>(
                b.d_lower_global_cells, b.d_t_mgo, b.params.pair_count, tr.d_tzp_live);
        }
    }

    const int cgrid = static_cast<int>((tr.total_cells + kBlockSize - 1) / kBlockSize);
    assemble_diag_kernel<<<cgrid, kBlockSize, 0, stream>>>(
        tr.nx, tr.ny, tr.nz_total,
        tr.d_active, tr.d_txp, tr.d_typ, tr.d_tzp_live,
        tr.d_t_bot_dir, tr.d_t_top_dir, tr.d_diag);

    for (const TunnelBarrierRuntime &b : tr.barriers) {
        if (!b.all_vertical_aligned && b.params.pair_count > 0) {
            const int bgrid = static_cast<int>((b.params.pair_count + kBlockSize - 1) / kBlockSize);
            add_off_column_barrier_diag_kernel<<<bgrid, kBlockSize, 0, stream>>>(
                b.d_lower_global_cells, b.d_upper_global_cells, b.d_t_mgo,
                b.params.pair_count, tr.d_diag);
        }
    }

    const int col_grid = static_cast<int>((tr.nxy + kBlockSize - 1) / kBlockSize);
    factor_z_thomas_kernel<<<col_grid, kBlockSize, 0, stream>>>(
        tr.nx, tr.ny, tr.nz_total,
        tr.d_active, tr.d_diag, tr.d_tzp_live,
        tr.d_t_bot_dir, tr.d_t_top_dir,
        tr.d_thomas_c_prime, tr.d_thomas_inv_denom);

    const cudaError_t err = cudaGetLastError();
    if (err != cudaSuccess) {
        ctx.last_error = std::string("mtj_numerical_assemble_matrix: ") + cudaGetErrorString(err);
        return false;
    }
    return true;
}

static void launch_spmv(
    const MultilayerMtjTransportState &tr,
    const double *d_in,
    double *d_out,
    cudaStream_t stream)
{
    const int cgrid = static_cast<int>((tr.total_cells + kBlockSize - 1) / kBlockSize);
    fvm_spmv_kernel<<<cgrid, kBlockSize, 0, stream>>>(
        tr.nx, tr.ny, tr.nz_total,
        tr.d_active, tr.d_txp, tr.d_typ, tr.d_tzp_live,
        tr.d_t_bot_dir, tr.d_t_top_dir,
        d_in, d_out);
    for (const TunnelBarrierRuntime &b : tr.barriers) {
        if (!b.all_vertical_aligned && b.params.pair_count > 0) {
            const int bgrid = static_cast<int>((b.params.pair_count + kBlockSize - 1) / kBlockSize);
            add_off_column_barrier_spmv_kernel<<<bgrid, kBlockSize, 0, stream>>>(
                b.d_lower_global_cells, b.d_upper_global_cells, b.d_t_mgo,
                d_in, b.params.pair_count, d_out);
        }
    }
}

/// Solve SPD linear system A * d_sol = d_rhs on GPU with z-column Thomas preconditioned CG.
/// Uses zero per-iteration host syncs; polls a tiny pinned scalar block every check_stride iters.
static bool solve_fvm_pcg_device(
    Context &ctx,
    MultilayerMtjTransportState &tr,
    const double *d_rhs,
    double *d_sol,
    bool zero_initial_guess,
    cudaStream_t stream)
{
    const int cgrid = static_cast<int>((tr.total_cells + kBlockSize - 1) / kBlockSize);
    const int col_grid = static_cast<int>((tr.nxy + kBlockSize - 1) / kBlockSize);
    const size_t total_bytes = static_cast<size_t>(tr.total_cells) * sizeof(double);

    if (zero_initial_guess) {
        cudaMemsetAsync(d_sol, 0, total_bytes, stream);
    }
    cudaMemsetAsync(tr.d_pcg_scalars, 0, sizeof(DevicePcgScalars), stream);

    const double stiffness_ratio =
        (tr.min_nominal_barrier_t > 0.0 && tr.max_terminal_t > 0.0)
            ? std::max(1.0, std::min(1.0e8, tr.max_terminal_t / tr.min_nominal_barrier_t))
            : 1.0;
    const double eff_rel_tol = std::min(
        tr.cg_rel_tol,
        std::max(1.0e-15, (0.01 * tr.flux_balance_tol) / stiffness_ratio));

    launch_spmv(tr, d_sol, tr.d_ap, stream);
    pcg_init_residual_kernel<<<cgrid, kBlockSize, 0, stream>>>(
        tr.d_active, d_rhs, tr.d_ap, tr.total_cells, tr.d_r, tr.d_pcg_scalars);
    apply_z_thomas_and_dot_kernel<<<col_grid, kBlockSize, 0, stream>>>(
        tr.nx, tr.ny, tr.nz_total,
        tr.d_active, tr.d_tzp_live, tr.d_thomas_c_prime, tr.d_thomas_inv_denom,
        tr.d_r, tr.d_z, &tr.d_pcg_scalars->rz_new);
    pcg_copy_z_to_p_kernel<<<cgrid, kBlockSize, 0, stream>>>(
        tr.d_active, tr.d_z, tr.d_p, tr.total_cells, tr.d_pcg_scalars, eff_rel_tol);

    const uint32_t max_iters = (tr.cg_max_iters > 0) ? tr.cg_max_iters : 512u;
    const uint32_t check_stride = 8u;
    uint32_t iter = 0;
    double prev_batch_rel_res = std::numeric_limits<double>::infinity();

    while (iter < max_iters) {
        const uint32_t batch = std::min(check_stride, max_iters - iter);
        for (uint32_t s = 0; s < batch; ++s) {
            cudaMemsetAsync(&tr.d_pcg_scalars->pAp, 0, sizeof(double), stream);
            launch_spmv(tr, tr.d_p, tr.d_ap, stream);
            dot_product_kernel<<<cgrid, kBlockSize, 0, stream>>>(
                tr.d_active, tr.d_p, tr.d_ap, tr.total_cells, &tr.d_pcg_scalars->pAp);
            pcg_compute_alpha_kernel<<<1, 1, 0, stream>>>(
                tr.d_pcg_scalars, eff_rel_tol, tr.cg_rel_tol);
            pcg_update_xr_kernel<<<cgrid, kBlockSize, 0, stream>>>(
                tr.d_active, tr.d_pcg_scalars, tr.d_p, tr.d_ap, tr.total_cells,
                d_sol, tr.d_r, &tr.d_pcg_scalars->r_norm2);
            apply_z_thomas_and_dot_kernel<<<col_grid, kBlockSize, 0, stream>>>(
                tr.nx, tr.ny, tr.nz_total,
                tr.d_active, tr.d_tzp_live, tr.d_thomas_c_prime, tr.d_thomas_inv_denom,
                tr.d_r, tr.d_z, &tr.d_pcg_scalars->rz_new);
            pcg_compute_beta_kernel<<<1, 1, 0, stream>>>(tr.d_pcg_scalars, eff_rel_tol);
            pcg_update_p_kernel<<<cgrid, kBlockSize, 0, stream>>>(
                tr.d_active, tr.d_pcg_scalars, tr.d_z, tr.total_cells, tr.d_p);
        }
        iter += batch;

        if (fullmag_fdm_receipt_cuda_memcpy_async(
                ctx,
                tr.h_pcg_scalars_pinned,
                tr.d_pcg_scalars,
                sizeof(DevicePcgScalars),
                cudaMemcpyDeviceToHost,
                stream) != cudaSuccess ||
            cudaStreamSynchronize(stream) != cudaSuccess) {
            ctx.last_error = "mtj_numerical_pcg_scalar_sync_failed";
            return false;
        }
        record_control_scalar_d2h(ctx, sizeof(DevicePcgScalars));

        if (tr.h_pcg_scalars_pinned->bad_state != 0) {
            ctx.last_error = "mtj_numerical_fvm_pcg_indefinite_operator";
            return false;
        }
        if (tr.h_pcg_scalars_pinned->converged != 0) {
            return true;
        }
        const double rhs_scale_cur = std::max(tr.h_pcg_scalars_pinned->b_norm2, 1.0e-36);
        const double rel_res_cur = std::sqrt(tr.h_pcg_scalars_pinned->r_norm2 / rhs_scale_cur);
        if (std::isfinite(rel_res_cur) &&
            rel_res_cur <= tr.cg_rel_tol &&
            rel_res_cur >= prev_batch_rel_res * 0.90) {
            return true;
        }
        prev_batch_rel_res = rel_res_cur;
    }

    const double rhs_scale = std::max(tr.h_pcg_scalars_pinned->b_norm2, 1.0e-36);
    const double rel_res = std::sqrt(tr.h_pcg_scalars_pinned->r_norm2 / rhs_scale);
    if (std::isfinite(rel_res) && rel_res <= tr.cg_rel_tol * 10.0) {
        return true;
    }
    ctx.last_error = "mtj_numerical_fvm_pcg_failed_to_converge: rel_res=" +
                     std::to_string(rel_res);
    return false;
}

// Persistent device pointer tables stored alongside MultilayerMtjTransportState
struct BarrierPtrTables {
    const double **d_g_ptrs = nullptr;
    const double **d_area_ptrs = nullptr;
};

static std::vector<std::pair<const MultilayerMtjTransportState *, BarrierPtrTables>> &
barrier_ptr_table_registry()
{
    static std::vector<std::pair<const MultilayerMtjTransportState *, BarrierPtrTables>> reg;
    return reg;
}

static BarrierPtrTables *find_barrier_ptr_tables(const MultilayerMtjTransportState *tr) {
    auto &reg = barrier_ptr_table_registry();
    for (auto &kv : reg) {
        if (kv.first == tr) {
            return &kv.second;
        }
    }
    return nullptr;
}

static void erase_barrier_ptr_tables(Context &ctx, const MultilayerMtjTransportState *tr) {
    auto &reg = barrier_ptr_table_registry();
    for (auto it = reg.begin(); it != reg.end(); ++it) {
        if (it->first == tr) {
            free_dev_array(ctx, it->second.d_g_ptrs);
            free_dev_array(ctx, it->second.d_area_ptrs);
            reg.erase(it);
            return;
        }
    }
}

} // namespace

// ── Public Context-Level Functions Declared in context.hpp ──

bool context_mtj_has_interface_stt(const Context &ctx) {
    return (ctx.mtj_transport != nullptr && ctx.mtj_transport->any_stt) ||
           context_tier2_has_torque(ctx);
}

const double *context_mtj_barrier_delta_phi_ptr(const Context &ctx, uint32_t barrier_index) {
    if (ctx.mtj_transport == nullptr ||
        barrier_index >= ctx.mtj_transport->barriers.size()) {
        return nullptr;
    }
    return ctx.mtj_transport->barriers[barrier_index].d_delta_phi;
}

const double *const *context_mtj_barrier_delta_phi_table(const Context &ctx) {
    if (ctx.mtj_transport == nullptr) {
        return nullptr;
    }
    return ctx.mtj_transport->d_barrier_delta_phi_ptrs;
}

bool context_mtj_circuit_is_initialized(const Context &ctx) {
    return ctx.mtj_circuit != nullptr && ctx.mtj_circuit->device_initialized;
}

MtjDeviceObservableView context_mtj_observable_view(const Context &ctx) {
    MtjDeviceObservableView view{};
    if (ctx.mtj_transport == nullptr || ctx.mtj_circuit == nullptr ||
        ctx.mtj_transport->barriers.empty()) {
        return view;
    }
    const uint32_t bidx = ctx.mtj_circuit->tunnel_barrier_index;
    if (bidx >= ctx.mtj_transport->barriers.size()) {
        return view;
    }
    const TunnelBarrierRuntime &b = ctx.mtj_transport->barriers[bidx];
    const mtj_circuit::CircuitParamsPod &cp = ctx.mtj_circuit->host_params;
    view.d_circuit_stage_state = &ctx.mtj_circuit->d_runtime->stage;
    view.d_barrier_fl_cell_ids = b.d_upper_local_cells;
    view.d_barrier_rl_cell_ids = b.d_lower_local_cells;
    view.d_barrier_face_areas = b.d_face_areas;
    view.d_barrier_delta_phi_v = b.d_delta_phi;
    view.d_barrier_g_local_spm2 = b.d_g_local;
    view.barrier_face_count = b.params.pair_count;
    view.fl_layer_index = b.upper_mag_layer;
    view.rl_layer_index = b.lower_mag_layer;
    view.r_series_ohm = mtj_circuit::effective_r_series(cp);
    view.r_p_ref_ohm = cp.r_p_ref_ohm;
    view.v_breakdown_v = cp.v_breakdown_v;
    view.rf_power_w = (cp.rf_enabled != 0 && cp.z0_ohm > 0.0)
        ? ((cp.rf_v_th_peak_v * cp.rf_v_th_peak_v) / (8.0 * cp.z0_ohm))
        : 0.0;
    view.v_dc_baseline_v = cp.v_dc_baseline_v;
    view.valid = true;
    return view;
}

void context_destroy_multilayer_mtj_transport_and_circuit(Context &ctx) {
    context_destroy_multilayer_mtj_oersted(ctx);

    if (ctx.mtj_circuit != nullptr) {
        MultilayerMtjCircuitState *c = ctx.mtj_circuit;
        free_dev_array(ctx, c->d_params);
        free_dev_array(ctx, c->d_runtime);
        free_dev_array(ctx, c->d_pre_step_runtime);
        free_dev_array(ctx, c->d_dc_program);
        free_dev_array(ctx, c->d_fl_program);
        free_dev_array(ctx, c->d_status);
        if (c->h_status_pinned != nullptr) {
            cudaFreeHost(c->h_status_pinned);
            c->h_status_pinned = nullptr;
        }
        delete c;
        ctx.mtj_circuit = nullptr;
    }

    if (ctx.mtj_transport != nullptr) {
        MultilayerMtjTransportState *tr = ctx.mtj_transport;
        erase_barrier_ptr_tables(ctx, tr);
        free_dev_array(ctx, tr->d_barrier_delta_phi_ptrs);
        for (TunnelBarrierRuntime &b : tr->barriers) {
            free_dev_array(ctx, b.d_lower_local_cells);
            free_dev_array(ctx, b.d_upper_local_cells);
            free_dev_array(ctx, b.d_lower_global_cells);
            free_dev_array(ctx, b.d_upper_global_cells);
            free_dev_array(ctx, b.d_face_areas);
            free_dev_array(ctx, b.d_r_metal);
            free_dev_array(ctx, b.d_cos_theta);
            free_dev_array(ctx, b.d_delta_phi);
            free_dev_array(ctx, b.d_delta_phi_unit);
            free_dev_array(ctx, b.d_delta_phi_prev);
            free_dev_array(ctx, b.d_pre_step_delta_phi);
            free_dev_array(ctx, b.d_g_local);
            free_dev_array(ctx, b.d_g_diff);
            free_dev_array(ctx, b.d_t_mgo);
            free_dev_array(ctx, b.d_ref_m_lower_x);
            free_dev_array(ctx, b.d_ref_m_lower_y);
            free_dev_array(ctx, b.d_ref_m_lower_z);
            free_dev_array(ctx, b.d_ref_m_upper_x);
            free_dev_array(ctx, b.d_ref_m_upper_y);
            free_dev_array(ctx, b.d_ref_m_upper_z);
            free_dev_array(ctx, b.d_pre_step_ref_m_lower_x);
            free_dev_array(ctx, b.d_pre_step_ref_m_lower_y);
            free_dev_array(ctx, b.d_pre_step_ref_m_lower_z);
            free_dev_array(ctx, b.d_pre_step_ref_m_upper_x);
            free_dev_array(ctx, b.d_pre_step_ref_m_upper_y);
            free_dev_array(ctx, b.d_pre_step_ref_m_upper_z);
        }
        free_dev_array(ctx, tr->d_dz_per_z);
        free_dev_array(ctx, tr->d_active);
        free_dev_array(ctx, tr->d_sigma);
        free_dev_array(ctx, tr->d_txp);
        free_dev_array(ctx, tr->d_typ);
        free_dev_array(ctx, tr->d_tzp_static);
        free_dev_array(ctx, tr->d_t_bot_dir);
        free_dev_array(ctx, tr->d_t_top_dir);
        free_dev_array(ctx, tr->d_tzp_barrier_id);
        free_dev_array(ctx, tr->d_tzp_barrier_face);
        free_dev_array(ctx, tr->d_tzp_live);
        free_dev_array(ctx, tr->d_diag);
        free_dev_array(ctx, tr->d_thomas_c_prime);
        free_dev_array(ctx, tr->d_thomas_inv_denom);
        free_dev_array(ctx, tr->d_phi);
        free_dev_array(ctx, tr->d_phi_unit);
        free_dev_array(ctx, tr->d_pre_step_phi);
        free_dev_array(ctx, tr->d_pre_step_phi_unit);
        free_dev_array(ctx, tr->d_phi_sens);
        free_dev_array(ctx, tr->d_rhs);
        free_dev_array(ctx, tr->d_sol);
        free_dev_array(ctx, tr->d_r);
        free_dev_array(ctx, tr->d_z);
        free_dev_array(ctx, tr->d_p);
        free_dev_array(ctx, tr->d_ap);
        free_dev_array(ctx, tr->d_jc_x);
        free_dev_array(ctx, tr->d_jc_y);
        free_dev_array(ctx, tr->d_jc_z);
        free_dev_array(ctx, tr->d_unit_g_mtj);
        free_dev_array(ctx, tr->d_unit_max_dphi);
        free_dev_array(ctx, tr->d_unit_barrier_joule);
        free_dev_array(ctx, tr->d_pcg_scalars);
        free_dev_array(ctx, tr->d_metrics);
        if (tr->h_pcg_scalars_pinned != nullptr) {
            cudaFreeHost(tr->h_pcg_scalars_pinned);
            tr->h_pcg_scalars_pinned = nullptr;
        }
        if (tr->h_metrics_pinned != nullptr) {
            cudaFreeHost(tr->h_metrics_pinned);
            tr->h_metrics_pinned = nullptr;
        }
        delete tr;
        ctx.mtj_transport = nullptr;
    }

    for (DeviceMultilayerLayer &layer : ctx.multilayer_layers) {
        free_dev_array(ctx, layer.t_mtj.x);
        free_dev_array(ctx, layer.t_mtj.y);
        free_dev_array(ctx, layer.t_mtj.z);
        free_dev_array(ctx, layer.h_oersted.x);
        free_dev_array(ctx, layer.h_oersted.y);
        free_dev_array(ctx, layer.h_oersted.z);
    }
}

bool context_configure_multilayer_mtj_transport_v1(
    Context &ctx,
    const fullmag_fdm_mtj_transport_stack_desc_v1 *desc,
    bool &out_abi_error)
{
    out_abi_error = false;
    if (!ctx.has_multilayer_plan_v2 || ctx.multilayer_layers.empty()) {
        ctx.last_error = "set_multilayer_mtj_transport_v1 requires a staged v2 multilayer handle";
        return false;
    }
    if (ctx.precision != FULLMAG_FDM_PRECISION_DOUBLE) {
        ctx.last_error = "set_multilayer_mtj_transport_v1 requires FP64 precision";
        return false;
    }
    if (ctx.step_count != 0) {
        ctx.last_error = "set_multilayer_mtj_transport_v1 must be called before the first step";
        return false;
    }
    if (ctx.tier2_transport != nullptr) {
        ctx.last_error = "cannot combine M1.2 mtj_transport with Tier-2 spin transport";
        return false;
    }
    if (desc == nullptr) {
        out_abi_error = true;
        ctx.last_error = "mtj_transport_stack_desc_v1 pointer is null";
        return false;
    }
    std::string abi_err;
    if (!validate_mtj_prefix(
            desc->prefix,
            static_cast<uint32_t>(sizeof(fullmag_fdm_mtj_transport_stack_desc_v1)),
            abi_err) ||
        desc->reserved0 != 0) {
        out_abi_error = true;
        ctx.last_error = abi_err.empty() ? "mtj_transport_stack_abi_mismatch" : abi_err;
        return false;
    }
    if (desc->charge_layer_count == 0 || desc->charge_layers == nullptr ||
        desc->barrier_count == 0 || desc->barriers == nullptr) {
        out_abi_error = true;
        ctx.last_error = "mtj_transport_stack requires non-empty charge_layers and barriers";
        return false;
    }
    if (desc->bottom_terminal_layer_index >= desc->charge_layer_count ||
        desc->top_terminal_layer_index >= desc->charge_layer_count ||
        desc->bottom_terminal_cell_count == 0 || desc->bottom_terminal_cells == nullptr ||
        desc->top_terminal_cell_count == 0 || desc->top_terminal_cells == nullptr) {
        ctx.last_error = "mtj_transport_stack terminal layer or cell lists invalid";
        return false;
    }
    if (desc->vcma_binding_count > 0 && desc->vcma_bindings == nullptr) {
        out_abi_error = true;
        ctx.last_error = "mtj_transport_stack vcma_bindings is null";
        return false;
    }
    if (desc->oersted_enabled > 1 ||
        desc->oersted_lead_closure > FULLMAG_MTJ_OERSTED_LEAD_CLOSURE_SEMI_INFINITE_Z) {
        out_abi_error = true;
        ctx.last_error = "mtj_transport_stack invalid oersted enum";
        return false;
    }
    if (desc->oersted_kernel_count > 0 && desc->oersted_kernels == nullptr) {
        out_abi_error = true;
        ctx.last_error = "mtj_transport_stack oersted_kernels is null";
        return false;
    }

    context_destroy_multilayer_mtj_transport_and_circuit(ctx);

    auto *tr = new MultilayerMtjTransportState();
    auto fail = [&]() {
        ctx.mtj_transport = tr;
        context_destroy_multilayer_mtj_transport_and_circuit(ctx);
        if (ctx.gpu_workspace_setup_complete) {
            ctx.gpu_workspace_setup_device_allocation_count =
                ctx.gpu_workspace_total_device_allocation_count;
            ctx.gpu_workspace_setup_device_allocation_bytes =
                ctx.gpu_workspace_total_device_allocation_bytes;
        }
        return false;
    };

    const uint32_t mag_layer_count = static_cast<uint32_t>(ctx.multilayer_layers.size());
    tr->nx = desc->charge_layers[0].nx;
    tr->ny = desc->charge_layers[0].ny;
    tr->dx = desc->charge_layers[0].dx_m;
    tr->dy = desc->charge_layers[0].dy_m;
    if (tr->nx == 0 || tr->ny == 0 || !(tr->dx > 0.0) || !(tr->dy > 0.0) ||
        !std::isfinite(tr->dx) || !std::isfinite(tr->dy)) {
        ctx.last_error = "mtj_transport_stack invalid common XY grid";
        return fail();
    }
    tr->nxy = static_cast<uint64_t>(tr->nx) * tr->ny;
    tr->bottom_terminal_layer = desc->bottom_terminal_layer_index;
    tr->top_terminal_layer = desc->top_terminal_layer_index;
    tr->cg_max_iters = (desc->cg_max_iters > 0) ? desc->cg_max_iters : 512u;
    tr->newton_max_iters = (desc->newton_max_iters > 0) ? desc->newton_max_iters : 16u;
    tr->cg_rel_tol = (desc->cg_rel_tol > 0.0 && std::isfinite(desc->cg_rel_tol))
        ? desc->cg_rel_tol : 1.0e-11;
    tr->flux_balance_tol = (desc->flux_balance_tol > 0.0 && std::isfinite(desc->flux_balance_tol))
        ? desc->flux_balance_tol : 1.0e-10;

    // Validate and stack conducting layers along Z.
    tr->charge_layers.reserve(desc->charge_layer_count);
    uint32_t z_cursor = 0;
    for (uint32_t l = 0; l < desc->charge_layer_count; ++l) {
        const fullmag_fdm_mtj_charge_layer_desc_v1 &src = desc->charge_layers[l];
        if (src.reserved0 != 0 || src.is_magnetic_layer > 1) {
            out_abi_error = true;
            ctx.last_error = "mtj_transport_stack charge layer ABI mismatch";
            return fail();
        }
        if (src.nx != tr->nx || src.ny != tr->ny || src.nz == 0 ||
            std::fabs(src.dx_m - tr->dx) > 1.0e-12 * tr->dx ||
            std::fabs(src.dy_m - tr->dy) > 1.0e-12 * tr->dy ||
            !(src.dz_m > 0.0) || !std::isfinite(src.dz_m) ||
            !std::isfinite(src.origin_z_m)) {
            ctx.last_error = "mtj_transport_stack charge layer grid geometry mismatch";
            return fail();
        }
        const uint64_t expected_cells = tr->nxy * src.nz;
        if (src.cell_count != expected_cells) {
            ctx.last_error = "mtj_transport_stack charge layer cell_count mismatch";
            return fail();
        }
        if (src.is_magnetic_layer != 0) {
            if (src.magnetic_layer_index >= mag_layer_count) {
                ctx.last_error = "mtj_transport_stack magnetic_layer_index out of range";
                return fail();
            }
            const DeviceMultilayerLayer &ml = ctx.multilayer_layers[src.magnetic_layer_index];
            if (ml.cell_count != src.cell_count ||
                ml.native_grid.nx != src.nx || ml.native_grid.ny != src.ny ||
                ml.native_grid.nz != src.nz) {
                ctx.last_error = "mtj_transport_stack magnetic charge layer grid mismatch";
                return fail();
            }
        }
        if (src.sigma_cell_spm == nullptr &&
            (!(src.sigma_scalar_spm > 0.0) || !std::isfinite(src.sigma_scalar_spm))) {
            ctx.last_error = "mtj_transport_stack charge layer sigma_scalar_spm must be positive";
            return fail();
        }
        ChargeLayerRuntime lr{};
        lr.is_magnetic = (src.is_magnetic_layer != 0);
        lr.magnetic_layer_index = src.magnetic_layer_index;
        lr.nx = src.nx;
        lr.ny = src.ny;
        lr.nz = src.nz;
        lr.z_offset = z_cursor;
        lr.cell_offset = static_cast<uint64_t>(z_cursor) * tr->nxy;
        lr.cell_count = src.cell_count;
        lr.dx = src.dx_m;
        lr.dy = src.dy_m;
        lr.dz = src.dz_m;
        lr.origin_z = src.origin_z_m;
        tr->charge_layers.push_back(lr);
        z_cursor += src.nz;
    }
    tr->nz_total = z_cursor;
    tr->total_cells = tr->nxy * tr->nz_total;

    // Build host-side stacked dz, active, sigma arrays.
    std::vector<double> h_dz_per_z(tr->nz_total, 0.0);
    std::vector<uint8_t> h_active(static_cast<size_t>(tr->total_cells), 1u);
    std::vector<double> h_sigma(static_cast<size_t>(tr->total_cells), 0.0);
    std::vector<uint32_t> h_layer_of_z(tr->nz_total, 0u);
    for (uint32_t l = 0; l < desc->charge_layer_count; ++l) {
        const ChargeLayerRuntime &lr = tr->charge_layers[l];
        const fullmag_fdm_mtj_charge_layer_desc_v1 &src = desc->charge_layers[l];
        for (uint32_t lz = 0; lz < lr.nz; ++lz) {
            h_dz_per_z[lr.z_offset + lz] = lr.dz;
            h_layer_of_z[lr.z_offset + lz] = l;
        }
        for (uint64_t c = 0; c < lr.cell_count; ++c) {
            const uint64_t gid = lr.cell_offset + c;
            const uint8_t act = (src.active_mask != nullptr) ? (src.active_mask[c] != 0 ? 1u : 0u) : 1u;
            h_active[static_cast<size_t>(gid)] = act;
            const double sig = (src.sigma_cell_spm != nullptr) ? src.sigma_cell_spm[c] : src.sigma_scalar_spm;
            if (act != 0 && (!(sig > 0.0) || !std::isfinite(sig))) {
                ctx.last_error = "mtj_transport_stack active cell has non-positive conductivity";
                return fail();
            }
            h_sigma[static_cast<size_t>(gid)] = (act != 0) ? sig : 0.0;
        }
    }

    // Track which (l, l+1) boundaries are tunnel barriers (not metallic contacts).
    std::vector<bool> boundary_is_barrier(
        desc->charge_layer_count > 1 ? desc->charge_layer_count - 1 : 0, false);

    // Validate and prepare tunnel barriers.
    tr->barriers.reserve(desc->barrier_count);
    std::vector<int32_t> h_tzp_barrier_id(static_cast<size_t>(tr->total_cells), -1);
    std::vector<uint32_t> h_tzp_barrier_face(static_cast<size_t>(tr->total_cells), 0u);

    for (uint32_t bi = 0; bi < desc->barrier_count; ++bi) {
        const fullmag_fdm_mtj_tunnel_barrier_desc_v1 &src = desc->barriers[bi];
        if (!validate_mtj_prefix(
                src.base.prefix,
                static_cast<uint32_t>(sizeof(fullmag_mtj_tunnel_barrier_desc_v1)),
                abi_err) ||
            src.pointer_space != FULLMAG_MTJ_POINTER_SPACE_HOST_READ_ONLY ||
            src.enable_stt > 1 || src.reserved0 != 0) {
            out_abi_error = true;
            ctx.last_error = abi_err.empty() ? "mtj_tunnel_barrier_abi_mismatch" : abi_err;
            return fail();
        }
        if (src.base.barrier_formulation != FULLMAG_MTJ_BARRIER_BROKEN_H1_ROBIN) {
            ctx.last_error = "mtj_tunnel_barrier_unsupported_lane: volumetric_effective_sigma forbidden on FDM";
            return fail();
        }
        if (src.base.refresh_mode > FULLMAG_MTJ_REFRESH_MAG_THRESHOLD ||
            src.base.reaction_on_reference > 1 ||
            src.base.breakdown_policy > FULLMAG_MTJ_BREAKDOWN_WARN_AND_RECORD) {
            out_abi_error = true;
            ctx.last_error = "mtj_tunnel_barrier invalid enum field";
            return fail();
        }
        if (src.lower_charge_layer_index >= desc->charge_layer_count ||
            src.upper_charge_layer_index >= desc->charge_layer_count ||
            src.lower_mag_layer_index >= mag_layer_count ||
            src.upper_mag_layer_index >= mag_layer_count ||
            src.pair_count == 0 ||
            src.lower_cell_ids == nullptr || src.upper_cell_ids == nullptr ||
            src.face_area_m2 == nullptr) {
            ctx.last_error = "mtj_tunnel_barrier invalid layer indices or face arrays";
            return fail();
        }
        if (!(src.base.g_p_s_per_m2 > 0.0) || !(src.base.g_ap_s_per_m2 > 0.0) ||
            !std::isfinite(src.base.g_p_s_per_m2) || !std::isfinite(src.base.g_ap_s_per_m2) ||
            !std::isfinite(src.base.v_half_v) || src.base.v_half_v < 0.0 ||
            !std::isfinite(src.base.bdr_c1_p_per_v) || !std::isfinite(src.base.bdr_c2_p_per_v2) ||
            !std::isfinite(src.base.bdr_c1_ap_per_v) || !std::isfinite(src.base.bdr_c2_ap_per_v2) ||
            !std::isfinite(src.base.v_breakdown_v) || src.base.v_breakdown_v < 0.0) {
            ctx.last_error = "mtj_tunnel_barrier invalid conductance or breakdown parameters";
            return fail();
        }

        const bool is_nonlin =
            (src.base.bdr_c1_p_per_v != 0.0) || (src.base.bdr_c2_p_per_v2 != 0.0) ||
            (src.base.bdr_c1_ap_per_v != 0.0) || (src.base.bdr_c2_ap_per_v2 != 0.0) ||
            (src.base.v_half_v > 0.0);
        if (src.base.refresh_mode == FULLMAG_MTJ_REFRESH_UNIT_BIAS_LINEAR && is_nonlin) {
            ctx.last_error = "mtj_unit_bias_scaling_nonlinear_forbidden";
            return fail();
        }
        if (src.base.refresh_mode == FULLMAG_MTJ_REFRESH_MAG_THRESHOLD &&
            (!(src.base.refresh_epsilon_m > 0.0) || !std::isfinite(src.base.refresh_epsilon_m))) {
            ctx.last_error = "mtj_refresh_epsilon_missing";
            return fail();
        }

        TunnelBarrierRuntime br{};
        br.params.barrier_formulation = src.base.barrier_formulation;
        br.params.refresh_mode = src.base.refresh_mode;
        br.params.reaction_on_reference = src.base.reaction_on_reference;
        br.params.breakdown_policy = src.base.breakdown_policy;
        br.params.enable_stt = src.enable_stt;
        br.params.pair_count = src.pair_count;
        br.params.g_p = src.base.g_p_s_per_m2;
        br.params.g_ap = src.base.g_ap_s_per_m2;
        br.params.v_half = src.base.v_half_v;
        br.params.bdr_c1_p = src.base.bdr_c1_p_per_v;
        br.params.bdr_c2_p = src.base.bdr_c2_p_per_v2;
        br.params.bdr_c1_ap = src.base.bdr_c1_ap_per_v;
        br.params.bdr_c2_ap = src.base.bdr_c2_ap_per_v2;
        br.params.dl_a1 = src.base.torkance_dl_a1;
        br.params.dl_a2 = src.base.torkance_dl_a2;
        br.params.fl_b0 = src.base.torkance_fl_b0;
        br.params.fl_b1 = src.base.torkance_fl_b1;
        br.params.fl_b2 = src.base.torkance_fl_b2;
        br.params.v_breakdown = src.base.v_breakdown_v;
        br.params.refresh_epsilon_m = src.base.refresh_epsilon_m;
        br.params.barrier_thickness_m = src.barrier_thickness_m;
        br.lower_charge_layer = src.lower_charge_layer_index;
        br.upper_charge_layer = src.upper_charge_layer_index;
        br.lower_mag_layer = src.lower_mag_layer_index;
        br.upper_mag_layer = src.upper_mag_layer_index;
        br.is_nonlinear = is_nonlin;

        if (is_nonlin) tr->any_nonlinear = true;
        if (src.enable_stt != 0) tr->any_stt = true;

        const ChargeLayerRuntime &lc = tr->charge_layers[br.lower_charge_layer];
        const ChargeLayerRuntime &uc = tr->charge_layers[br.upper_charge_layer];
        if (br.upper_charge_layer == br.lower_charge_layer + 1 &&
            br.lower_charge_layer < boundary_is_barrier.size()) {
            boundary_is_barrier[br.lower_charge_layer] = true;
        }

        std::vector<uint32_t> h_lower_local(src.pair_count);
        std::vector<uint32_t> h_upper_local(src.pair_count);
        std::vector<uint32_t> h_lower_global(src.pair_count);
        std::vector<uint32_t> h_upper_global(src.pair_count);
        std::vector<double> h_areas(src.pair_count);
        std::vector<double> h_rmetal(src.pair_count);

        bool vertical_aligned = true;
        double total_area = 0.0;
        for (uint32_t f = 0; f < src.pair_count; ++f) {
            const uint32_t cl = src.lower_cell_ids[f];
            const uint32_t cu = src.upper_cell_ids[f];
            const double area = src.face_area_m2[f];
            if (cl >= lc.cell_count || cu >= uc.cell_count ||
                !(area > 0.0) || !std::isfinite(area)) {
                ctx.last_error = "mtj_tunnel_barrier face cell index or area out of range";
                return fail();
            }
            const uint64_t gl = lc.cell_offset + cl;
            const uint64_t gu = uc.cell_offset + cu;
            if (h_active[static_cast<size_t>(gl)] == 0 || h_active[static_cast<size_t>(gu)] == 0) {
                ctx.last_error = "mtj_tunnel_barrier connects inactive charge cell";
                return fail();
            }
            h_lower_local[f] = cl;
            h_upper_local[f] = cu;
            h_lower_global[f] = static_cast<uint32_t>(gl);
            h_upper_global[f] = static_cast<uint32_t>(gu);
            h_areas[f] = area;
            h_rmetal[f] = 0.5 * lc.dz / h_sigma[static_cast<size_t>(gl)] +
                          0.5 * uc.dz / h_sigma[static_cast<size_t>(gu)];
            const double g_min = std::min(br.params.g_p, br.params.g_ap);
            const double t_nom = area / (h_rmetal[f] + 1.0 / g_min);
            if (t_nom > 0.0 && (tr->min_nominal_barrier_t == 0.0 || t_nom < tr->min_nominal_barrier_t)) {
                tr->min_nominal_barrier_t = t_nom;
            }
            total_area += area;
            if (gu != gl + tr->nxy) {
                vertical_aligned = false;
            }
        }
        br.all_vertical_aligned = vertical_aligned;
        br.total_area_m2 = total_area;
        br.r_p_ref_4t_ohm = (total_area > 0.0) ? (1.0 / (br.params.g_p * total_area)) : 0.0;

        if (vertical_aligned) {
            for (uint32_t f = 0; f < src.pair_count; ++f) {
                const uint32_t gl = h_lower_global[f];
                h_tzp_barrier_id[gl] = static_cast<int32_t>(bi);
                h_tzp_barrier_face[gl] = f;
            }
        }

        if (!alloc_and_upload_dev_array(ctx, br.d_lower_local_cells, h_lower_local.data(), src.pair_count, "mtj_b_ll") ||
            !alloc_and_upload_dev_array(ctx, br.d_upper_local_cells, h_upper_local.data(), src.pair_count, "mtj_b_ul") ||
            !alloc_and_upload_dev_array(ctx, br.d_lower_global_cells, h_lower_global.data(), src.pair_count, "mtj_b_lg") ||
            !alloc_and_upload_dev_array(ctx, br.d_upper_global_cells, h_upper_global.data(), src.pair_count, "mtj_b_ug") ||
            !alloc_and_upload_dev_array(ctx, br.d_face_areas, h_areas.data(), src.pair_count, "mtj_b_area") ||
            !alloc_and_upload_dev_array(ctx, br.d_r_metal, h_rmetal.data(), src.pair_count, "mtj_b_rmetal") ||
            !alloc_dev_array(ctx, br.d_cos_theta, src.pair_count, "mtj_b_cos") ||
            !alloc_dev_array(ctx, br.d_delta_phi, src.pair_count, "mtj_b_dphi") ||
            !alloc_dev_array(ctx, br.d_delta_phi_unit, src.pair_count, "mtj_b_dphi_u") ||
            !alloc_dev_array(ctx, br.d_delta_phi_prev, src.pair_count, "mtj_b_dphi_p") ||
            !alloc_dev_array(ctx, br.d_pre_step_delta_phi, src.pair_count, "mtj_b_dphi_pre") ||
            !alloc_dev_array(ctx, br.d_g_local, src.pair_count, "mtj_b_g") ||
            !alloc_dev_array(ctx, br.d_g_diff, src.pair_count, "mtj_b_gd") ||
            !alloc_dev_array(ctx, br.d_t_mgo, src.pair_count, "mtj_b_tmgo")) {
            tr->barriers.push_back(br);
            return fail();
        }
        const size_t pbytes = static_cast<size_t>(src.pair_count) * sizeof(double);
        cudaMemset(br.d_delta_phi, 0, pbytes);
        cudaMemset(br.d_delta_phi_unit, 0, pbytes);
        cudaMemset(br.d_delta_phi_prev, 0, pbytes);
        cudaMemset(br.d_pre_step_delta_phi, 0, pbytes);
        cudaMemset(br.d_g_local, 0, pbytes);
        cudaMemset(br.d_g_diff, 0, pbytes);
        cudaMemset(br.d_t_mgo, 0, pbytes);

        if (br.params.refresh_mode == FULLMAG_MTJ_REFRESH_MAG_THRESHOLD) {
            if (!alloc_dev_array(ctx, br.d_ref_m_lower_x, src.pair_count, "mtj_ref_lx") ||
                !alloc_dev_array(ctx, br.d_ref_m_lower_y, src.pair_count, "mtj_ref_ly") ||
                !alloc_dev_array(ctx, br.d_ref_m_lower_z, src.pair_count, "mtj_ref_lz") ||
                !alloc_dev_array(ctx, br.d_ref_m_upper_x, src.pair_count, "mtj_ref_ux") ||
                !alloc_dev_array(ctx, br.d_ref_m_upper_y, src.pair_count, "mtj_ref_uy") ||
                !alloc_dev_array(ctx, br.d_ref_m_upper_z, src.pair_count, "mtj_ref_uz") ||
                !alloc_dev_array(ctx, br.d_pre_step_ref_m_lower_x, src.pair_count, "mtj_pref_lx") ||
                !alloc_dev_array(ctx, br.d_pre_step_ref_m_lower_y, src.pair_count, "mtj_pref_ly") ||
                !alloc_dev_array(ctx, br.d_pre_step_ref_m_lower_z, src.pair_count, "mtj_pref_lz") ||
                !alloc_dev_array(ctx, br.d_pre_step_ref_m_upper_x, src.pair_count, "mtj_pref_ux") ||
                !alloc_dev_array(ctx, br.d_pre_step_ref_m_upper_y, src.pair_count, "mtj_pref_uy") ||
                !alloc_dev_array(ctx, br.d_pre_step_ref_m_upper_z, src.pair_count, "mtj_pref_uz")) {
                tr->barriers.push_back(br);
                return fail();
            }
        }
        tr->barriers.push_back(br);
    }

    // Build static lateral & metallic vertical transmissibilities + terminal Dirichlet BCs.
    std::vector<double> h_txp(static_cast<size_t>(tr->total_cells), 0.0);
    std::vector<double> h_typ(static_cast<size_t>(tr->total_cells), 0.0);
    std::vector<double> h_tzp_static(static_cast<size_t>(tr->total_cells), 0.0);
    std::vector<double> h_t_bot_dir(static_cast<size_t>(tr->total_cells), 0.0);
    std::vector<double> h_t_top_dir(static_cast<size_t>(tr->total_cells), 0.0);

    for (uint32_t k = 0; k < tr->nz_total; ++k) {
        const double dz_k = h_dz_per_z[k];
        const uint32_t layer_k = h_layer_of_z[k];
        for (uint32_t iy = 0; iy < tr->ny; ++iy) {
            for (uint32_t ix = 0; ix < tr->nx; ++ix) {
                const uint64_t gid =
                    (static_cast<uint64_t>(k) * tr->ny + iy) * tr->nx + ix;
                if (h_active[static_cast<size_t>(gid)] == 0) continue;
                const double s0 = h_sigma[static_cast<size_t>(gid)];

                if (ix + 1 < tr->nx && h_active[static_cast<size_t>(gid + 1)] != 0) {
                    const double s1 = h_sigma[static_cast<size_t>(gid + 1)];
                    h_txp[static_cast<size_t>(gid)] =
                        (tr->dy * dz_k) / (0.5 * tr->dx / s0 + 0.5 * tr->dx / s1);
                }
                if (iy + 1 < tr->ny && h_active[static_cast<size_t>(gid + tr->nx)] != 0) {
                    const double s1 = h_sigma[static_cast<size_t>(gid + tr->nx)];
                    h_typ[static_cast<size_t>(gid)] =
                        (tr->dx * dz_k) / (0.5 * tr->dy / s0 + 0.5 * tr->dy / s1);
                }
                if (k + 1 < tr->nz_total && h_active[static_cast<size_t>(gid + tr->nxy)] != 0) {
                    const uint32_t layer_next = h_layer_of_z[k + 1];
                    if (layer_next == layer_k) {
                        const double s1 = h_sigma[static_cast<size_t>(gid + tr->nxy)];
                        h_tzp_static[static_cast<size_t>(gid)] =
                            (tr->dx * tr->dy) / (0.5 * dz_k / s0 + 0.5 * h_dz_per_z[k + 1] / s1);
                    } else if (!boundary_is_barrier[layer_k]) {
                        const double rc = (desc->interlayer_contact_resistance_ohm_m2 != nullptr)
                            ? desc->interlayer_contact_resistance_ohm_m2[layer_k]
                            : 0.0;
                        if (!std::isfinite(rc) || rc < 0.0) {
                            ctx.last_error = "mtj_transport_stack negative contact resistance";
                            return fail();
                        }
                        const double s1 = h_sigma[static_cast<size_t>(gid + tr->nxy)];
                        h_tzp_static[static_cast<size_t>(gid)] =
                            (tr->dx * tr->dy) /
                            (0.5 * dz_k / s0 + 0.5 * h_dz_per_z[k + 1] / s1 + rc);
                    }
                }
            }
        }
    }

    const ChargeLayerRuntime &bot_layer = tr->charge_layers[tr->bottom_terminal_layer];
    for (uint32_t i = 0; i < desc->bottom_terminal_cell_count; ++i) {
        const uint32_t cl = desc->bottom_terminal_cells[i];
        if (cl >= bot_layer.cell_count) {
            ctx.last_error = "mtj_transport_stack bottom terminal cell out of range";
            return fail();
        }
        const uint64_t gid = bot_layer.cell_offset + cl;
        if (h_active[static_cast<size_t>(gid)] == 0) {
            ctx.last_error = "mtj_transport_stack bottom terminal cell is inactive";
            return fail();
        }
        const double t_bot =
            (2.0 * h_sigma[static_cast<size_t>(gid)] * tr->dx * tr->dy) / bot_layer.dz;
        h_t_bot_dir[static_cast<size_t>(gid)] = t_bot;
        tr->max_terminal_t = std::max(tr->max_terminal_t, t_bot);
    }

    const ChargeLayerRuntime &top_layer = tr->charge_layers[tr->top_terminal_layer];
    for (uint32_t i = 0; i < desc->top_terminal_cell_count; ++i) {
        const uint32_t cl = desc->top_terminal_cells[i];
        if (cl >= top_layer.cell_count) {
            ctx.last_error = "mtj_transport_stack top terminal cell out of range";
            return fail();
        }
        const uint64_t gid = top_layer.cell_offset + cl;
        if (h_active[static_cast<size_t>(gid)] == 0) {
            ctx.last_error = "mtj_transport_stack top terminal cell is inactive";
            return fail();
        }
        const double t_top =
            (2.0 * h_sigma[static_cast<size_t>(gid)] * tr->dx * tr->dy) / top_layer.dz;
        h_t_top_dir[static_cast<size_t>(gid)] = t_top;
        tr->max_terminal_t = std::max(tr->max_terminal_t, t_top);
    }

    // Upload barrier pointer tables (for VCMA & J_c reconstruction).
    std::vector<const double *> h_dphi_ptrs(tr->barriers.size(), nullptr);
    std::vector<const double *> h_g_ptrs(tr->barriers.size(), nullptr);
    std::vector<const double *> h_area_ptrs(tr->barriers.size(), nullptr);
    for (size_t bi = 0; bi < tr->barriers.size(); ++bi) {
        h_dphi_ptrs[bi] = tr->barriers[bi].d_delta_phi;
        h_g_ptrs[bi] = tr->barriers[bi].d_g_local;
        h_area_ptrs[bi] = tr->barriers[bi].d_face_areas;
    }
    BarrierPtrTables bpt{};
    if (!alloc_and_upload_dev_array(ctx, tr->d_barrier_delta_phi_ptrs, h_dphi_ptrs.data(), h_dphi_ptrs.size(), "mtj_b_dphi_ptrs") ||
        !alloc_and_upload_dev_array(ctx, bpt.d_g_ptrs, h_g_ptrs.data(), h_g_ptrs.size(), "mtj_b_g_ptrs") ||
        !alloc_and_upload_dev_array(ctx, bpt.d_area_ptrs, h_area_ptrs.data(), h_area_ptrs.size(), "mtj_b_a_ptrs")) {
        free_dev_array(ctx, bpt.d_g_ptrs);
        free_dev_array(ctx, bpt.d_area_ptrs);
        return fail();
    }
    barrier_ptr_table_registry().push_back({tr, bpt});

    // Upload stacked charge FVM buffers & allocate persistent device scratch.
    const size_t tc = static_cast<size_t>(tr->total_cells);
    if (!alloc_and_upload_dev_array(ctx, tr->d_dz_per_z, h_dz_per_z.data(), h_dz_per_z.size(), "mtj_dz_z") ||
        !alloc_and_upload_dev_array(ctx, tr->d_active, h_active.data(), tc, "mtj_act") ||
        !alloc_and_upload_dev_array(ctx, tr->d_sigma, h_sigma.data(), tc, "mtj_sig") ||
        !alloc_and_upload_dev_array(ctx, tr->d_txp, h_txp.data(), tc, "mtj_txp") ||
        !alloc_and_upload_dev_array(ctx, tr->d_typ, h_typ.data(), tc, "mtj_typ") ||
        !alloc_and_upload_dev_array(ctx, tr->d_tzp_static, h_tzp_static.data(), tc, "mtj_tzp_s") ||
        !alloc_and_upload_dev_array(ctx, tr->d_t_bot_dir, h_t_bot_dir.data(), tc, "mtj_tbot") ||
        !alloc_and_upload_dev_array(ctx, tr->d_t_top_dir, h_t_top_dir.data(), tc, "mtj_ttop") ||
        !alloc_and_upload_dev_array(ctx, tr->d_tzp_barrier_id, h_tzp_barrier_id.data(), tc, "mtj_tzp_bid") ||
        !alloc_and_upload_dev_array(ctx, tr->d_tzp_barrier_face, h_tzp_barrier_face.data(), tc, "mtj_tzp_bf") ||
        !alloc_dev_array(ctx, tr->d_tzp_live, tc, "mtj_tzp_l") ||
        !alloc_dev_array(ctx, tr->d_diag, tc, "mtj_diag") ||
        !alloc_dev_array(ctx, tr->d_thomas_c_prime, tc, "mtj_th_c") ||
        !alloc_dev_array(ctx, tr->d_thomas_inv_denom, tc, "mtj_th_d") ||
        !alloc_dev_array(ctx, tr->d_phi, tc, "mtj_phi") ||
        !alloc_dev_array(ctx, tr->d_phi_unit, tc, "mtj_phi_u") ||
        !alloc_dev_array(ctx, tr->d_pre_step_phi, tc, "mtj_phi_pre") ||
        !alloc_dev_array(ctx, tr->d_pre_step_phi_unit, tc, "mtj_phi_u_pre") ||
        !alloc_dev_array(ctx, tr->d_phi_sens, tc, "mtj_phi_sens") ||
        !alloc_dev_array(ctx, tr->d_rhs, tc, "mtj_rhs") ||
        !alloc_dev_array(ctx, tr->d_sol, tc, "mtj_sol") ||
        !alloc_dev_array(ctx, tr->d_r, tc, "mtj_r") ||
        !alloc_dev_array(ctx, tr->d_z, tc, "mtj_z") ||
        !alloc_dev_array(ctx, tr->d_p, tc, "mtj_p") ||
        !alloc_dev_array(ctx, tr->d_ap, tc, "mtj_ap") ||
        !alloc_dev_array(ctx, tr->d_jc_x, tc, "mtj_jcx") ||
        !alloc_dev_array(ctx, tr->d_jc_y, tc, "mtj_jcy") ||
        !alloc_dev_array(ctx, tr->d_jc_z, tc, "mtj_jcz") ||
        !alloc_dev_array(ctx, tr->d_unit_g_mtj, 1, "mtj_ug") ||
        !alloc_dev_array(ctx, tr->d_unit_max_dphi, 1, "mtj_umd") ||
        !alloc_dev_array(ctx, tr->d_unit_barrier_joule, 1, "mtj_ubj") ||
        !alloc_dev_array(ctx, tr->d_pcg_scalars, 1, "mtj_pcg_sc") ||
        !alloc_dev_array(ctx, tr->d_metrics, 1, "mtj_metrics")) {
        return fail();
    }
    const size_t tc_bytes = tc * sizeof(double);
    cudaMemset(tr->d_phi, 0, tc_bytes);
    cudaMemset(tr->d_phi_unit, 0, tc_bytes);
    cudaMemset(tr->d_pre_step_phi, 0, tc_bytes);
    cudaMemset(tr->d_pre_step_phi_unit, 0, tc_bytes);
    cudaMemset(tr->d_jc_x, 0, tc_bytes);
    cudaMemset(tr->d_jc_y, 0, tc_bytes);
    cudaMemset(tr->d_jc_z, 0, tc_bytes);

    if (cudaHostAlloc(
            reinterpret_cast<void **>(&tr->h_pcg_scalars_pinned),
            sizeof(DevicePcgScalars),
            cudaHostAllocDefault) != cudaSuccess ||
        cudaHostAlloc(
            reinterpret_cast<void **>(&tr->h_metrics_pinned),
            sizeof(DeviceMtjStageMetrics),
            cudaHostAllocDefault) != cudaSuccess) {
        ctx.last_error = "mtj_transport cudaHostAlloc(pinned scalars) failed";
        return fail();
    }

    // Precompute exact zero-bias full-stack parallel reference resistance R_{P,ref}
    // matching CPU MultilayerMtjTransportSolver::new (1040 §2.1 Eq. 35, including metallic
    // pillar & contact resistance so TMR_eff == 0 identically in the parallel state).
    if (!tr->barriers.empty()) {
        if (!context_begin_compute_stream_work(ctx, "mtj_transport_setup_r_p_ref")) {
            return fail();
        }
        const cudaStream_t setup_stream = context_compute_stream(ctx);
        for (size_t bi = 0; bi < tr->barriers.size(); ++bi) {
            TunnelBarrierRuntime &br = tr->barriers[bi];
            const fullmag_fdm_mtj_tunnel_barrier_desc_v1 &src = desc->barriers[bi];
            const ChargeLayerRuntime &lc = tr->charge_layers[br.lower_charge_layer];
            const ChargeLayerRuntime &uc = tr->charge_layers[br.upper_charge_layer];
            std::vector<double> h_t_p(br.params.pair_count, 0.0);
            for (uint32_t f = 0; f < br.params.pair_count; ++f) {
                const uint64_t gl = lc.cell_offset + src.lower_cell_ids[f];
                const uint64_t gu = uc.cell_offset + src.upper_cell_ids[f];
                const double r_metal = 0.5 * lc.dz / h_sigma[static_cast<size_t>(gl)] +
                                       0.5 * uc.dz / h_sigma[static_cast<size_t>(gu)];
                h_t_p[f] = src.face_area_m2[f] / (r_metal + 1.0 / br.params.g_p);
            }
            if (br.params.pair_count > 0 &&
                fullmag_fdm_receipt_cuda_memcpy(
                    ctx,
                    br.d_t_mgo,
                    h_t_p.data(),
                    static_cast<size_t>(br.params.pair_count) * sizeof(double),
                    cudaMemcpyHostToDevice) != cudaSuccess) {
                context_end_compute_stream_work(ctx, "mtj_transport_setup_r_p_ref");
                ctx.last_error = "mtj_transport_stack failed uploading parallel reference t_mgo";
                return fail();
            }
        }
        cudaMemsetAsync(tr->d_metrics, 0, sizeof(DeviceMtjStageMetrics), setup_stream);
        if (!assemble_matrix_and_thomas_on_device(ctx, *tr, setup_stream) ||
            !solve_fvm_pcg_device(ctx, *tr, tr->d_t_bot_dir, tr->d_phi_unit, true, setup_stream)) {
            context_end_compute_stream_work(ctx, "mtj_transport_setup_r_p_ref");
            return fail();
        }
        const int cgrid = static_cast<int>((tr->total_cells + kBlockSize - 1) / kBlockSize);
        reduce_terminal_currents_kernel<<<cgrid, kBlockSize, 0, setup_stream>>>(
            tr->d_active, tr->d_t_bot_dir, tr->d_t_top_dir,
            tr->d_phi_unit, nullptr, nullptr, 1.0, nullptr,
            tr->total_cells, &tr->d_metrics->i_bot, &tr->d_metrics->i_top, nullptr);
        if (fullmag_fdm_receipt_cuda_memcpy_async(
                ctx,
                tr->h_metrics_pinned,
                tr->d_metrics,
                sizeof(DeviceMtjStageMetrics),
                cudaMemcpyDeviceToHost,
                setup_stream) != cudaSuccess ||
            cudaStreamSynchronize(setup_stream) != cudaSuccess) {
            context_end_compute_stream_work(ctx, "mtj_transport_setup_r_p_ref");
            ctx.last_error = "mtj_transport_stack failed reading parallel reference resistance";
            return fail();
        }
        const double i_p = tr->h_metrics_pinned->i_bot;
        if (i_p > 0.0 && std::isfinite(i_p)) {
            const double r_p_stack = 1.0 / i_p;
            for (TunnelBarrierRuntime &br : tr->barriers) {
                br.r_p_ref_4t_ohm = r_p_stack;
            }
        }
        cudaMemsetAsync(tr->d_phi_unit, 0, tc_bytes, setup_stream);
        cudaMemsetAsync(tr->d_metrics, 0, sizeof(DeviceMtjStageMetrics), setup_stream);
        for (TunnelBarrierRuntime &br : tr->barriers) {
            if (br.params.pair_count > 0) {
                cudaMemsetAsync(
                    br.d_t_mgo,
                    0,
                    static_cast<size_t>(br.params.pair_count) * sizeof(double),
                    setup_stream);
            }
        }
        cudaStreamSynchronize(setup_stream);
        context_end_compute_stream_work(ctx, "mtj_transport_setup_r_p_ref");
    }

    // Allocate per-magnetic-layer t_mtj and/or h_oersted buffers.
    if (tr->any_stt) {
        for (DeviceMultilayerLayer &layer : ctx.multilayer_layers) {
            const size_t lb = static_cast<size_t>(layer.cell_count) * sizeof(double);
            if (!alloc_dev_array(ctx, reinterpret_cast<double *&>(layer.t_mtj.x), layer.cell_count, "mtj_t_x") ||
                !alloc_dev_array(ctx, reinterpret_cast<double *&>(layer.t_mtj.y), layer.cell_count, "mtj_t_y") ||
                !alloc_dev_array(ctx, reinterpret_cast<double *&>(layer.t_mtj.z), layer.cell_count, "mtj_t_z")) {
                return fail();
            }
            cudaMemset(layer.t_mtj.x, 0, lb);
            cudaMemset(layer.t_mtj.y, 0, lb);
            cudaMemset(layer.t_mtj.z, 0, lb);
        }
    }

    const bool need_oersted =
        (desc->oersted_enabled != 0) ||
        (desc->field_line_basis_xyz_per_mag_layer != nullptr &&
         desc->field_line_basis_layer_count > 0);
    if (need_oersted) {
        for (DeviceMultilayerLayer &layer : ctx.multilayer_layers) {
            const size_t lb = static_cast<size_t>(layer.cell_count) * sizeof(double);
            if (!alloc_dev_array(ctx, reinterpret_cast<double *&>(layer.h_oersted.x), layer.cell_count, "mtj_hoe_x") ||
                !alloc_dev_array(ctx, reinterpret_cast<double *&>(layer.h_oersted.y), layer.cell_count, "mtj_hoe_y") ||
                !alloc_dev_array(ctx, reinterpret_cast<double *&>(layer.h_oersted.z), layer.cell_count, "mtj_hoe_z")) {
                return fail();
            }
            cudaMemset(layer.h_oersted.x, 0, lb);
            cudaMemset(layer.h_oersted.y, 0, lb);
            cudaMemset(layer.h_oersted.z, 0, lb);
        }
    }

    // Bind live VCMA mappings onto already-configured iPMA interfaces & CSR arrays.
    for (uint32_t vi = 0; vi < desc->vcma_binding_count; ++vi) {
        const fullmag_fdm_mtj_vcma_binding_v1 &vb = desc->vcma_bindings[vi];
        if (vb.reserved0 != 0 ||
            vb.ipma_index >= ctx.mtj_ipma_interfaces.size() ||
            vb.tunnel_barrier_index >= tr->barriers.size()) {
            out_abi_error = (vb.reserved0 != 0);
            ctx.last_error = "mtj_transport_stack VCMA binding index out of range";
            return fail();
        }
        DeviceMultilayerMtjIpmaInterface &ipma = ctx.mtj_ipma_interfaces[vb.ipma_index];
        const TunnelBarrierRuntime &br = tr->barriers[vb.tunnel_barrier_index];
        if (vb.face_count != ipma.face_count ||
            (vb.face_count > 0 && vb.ipma_to_barrier_face_map == nullptr)) {
            ctx.last_error = "mtj_transport_stack VCMA binding face_count mismatch";
            return fail();
        }
        for (uint32_t f = 0; f < vb.face_count; ++f) {
            if (vb.ipma_to_barrier_face_map[f] >= br.params.pair_count) {
                ctx.last_error = "mtj_transport_stack VCMA barrier face index out of range";
                return fail();
            }
        }
        free_dev_array(ctx, ipma.vcma_barrier_face_map);
        if (!alloc_and_upload_dev_array(
                ctx,
                ipma.vcma_barrier_face_map,
                vb.ipma_to_barrier_face_map,
                vb.face_count,
                "mtj_ipma_vcma_map")) {
            return fail();
        }
        ipma.vcma_barrier_index = static_cast<int32_t>(vb.tunnel_barrier_index);
    }

    // Upload updated per-layer CSR VCMA barrier index & face arrays whenever any VCMA binding exists.
    if (desc->vcma_binding_count > 0) {
        // Build host map: (ipma_idx, face_idx) -> (barrier_idx, barrier_face)
        std::vector<int32_t> ipma_to_bidx(ctx.mtj_ipma_interfaces.size(), -1);
        std::vector<std::vector<uint32_t>> ipma_face_maps(ctx.mtj_ipma_interfaces.size());
        for (uint32_t vi = 0; vi < desc->vcma_binding_count; ++vi) {
            const fullmag_fdm_mtj_vcma_binding_v1 &vb = desc->vcma_bindings[vi];
            ipma_to_bidx[vb.ipma_index] = static_cast<int32_t>(vb.tunnel_barrier_index);
            ipma_face_maps[vb.ipma_index].assign(
                vb.ipma_to_barrier_face_map,
                vb.ipma_to_barrier_face_map + vb.face_count);
        }
        for (DeviceMultilayerLayer &layer : ctx.multilayer_layers) {
            const size_t nnz = layer.mtj_ipma_csr_src_ipma_index.size();
            if (nnz == 0 || layer.mtj_ipma_vcma_barrier_idx == nullptr ||
                layer.mtj_ipma_vcma_barrier_face == nullptr) {
                continue;
            }
            std::vector<int32_t> bidx_csr(nnz, -1);
            std::vector<uint32_t> bface_csr(nnz, 0u);
            for (size_t e = 0; e < nnz; ++e) {
                const uint32_t ii = layer.mtj_ipma_csr_src_ipma_index[e];
                const uint32_t fi = layer.mtj_ipma_csr_src_face_index[e];
                if (ii < ipma_to_bidx.size() && ipma_to_bidx[ii] >= 0 &&
                    fi < ipma_face_maps[ii].size()) {
                    bidx_csr[e] = ipma_to_bidx[ii];
                    bface_csr[e] = ipma_face_maps[ii][fi];
                }
            }
            if (fullmag_fdm_receipt_cuda_memcpy(
                    ctx,
                    layer.mtj_ipma_vcma_barrier_idx,
                    bidx_csr.data(),
                    nnz * sizeof(int32_t),
                    cudaMemcpyHostToDevice) != cudaSuccess ||
                fullmag_fdm_receipt_cuda_memcpy(
                    ctx,
                    layer.mtj_ipma_vcma_barrier_face,
                    bface_csr.data(),
                    nnz * sizeof(uint32_t),
                    cudaMemcpyHostToDevice) != cudaSuccess) {
                ctx.last_error = "mtj_transport_stack failed uploading VCMA CSR mappings";
                return fail();
            }
        }
    }

    // Initialize latched_breakdown header cleanly.
    std::memset(&tr->latched_breakdown, 0, sizeof(tr->latched_breakdown));
    tr->latched_breakdown.prefix.abi_version = FULLMAG_MTJ_ABI_V1;
    tr->latched_breakdown.prefix.struct_version = FULLMAG_MTJ_STRUCT_VERSION_V1;
    tr->latched_breakdown.prefix.struct_size =
        static_cast<uint32_t>(sizeof(fullmag_fdm_mtj_breakdown_info_v1));
    tr->pre_step_breakdown = tr->latched_breakdown;

    ctx.mtj_transport = tr;

    if (need_oersted) {
        if (!context_configure_multilayer_mtj_oersted_v1(ctx, *desc)) {
            context_destroy_multilayer_mtj_transport_and_circuit(ctx);
            if (ctx.gpu_workspace_setup_complete) {
                ctx.gpu_workspace_setup_device_allocation_count =
                    ctx.gpu_workspace_total_device_allocation_count;
                ctx.gpu_workspace_setup_device_allocation_bytes =
                    ctx.gpu_workspace_total_device_allocation_bytes;
                ctx.gpu_workspace_setup_fft_plan_creation_count =
                    ctx.gpu_workspace_total_fft_plan_creation_count;
            }
            return false;
        }
    }

    if (ctx.gpu_workspace_setup_complete) {
        ctx.gpu_workspace_setup_device_allocation_count =
            ctx.gpu_workspace_total_device_allocation_count;
        ctx.gpu_workspace_setup_device_allocation_bytes =
            ctx.gpu_workspace_total_device_allocation_bytes;
        ctx.gpu_workspace_setup_fft_plan_creation_count =
            ctx.gpu_workspace_total_fft_plan_creation_count;
    }

    // Update execution receipt operator requirements for device-resident MTJ transport/STT/Oersted.
    {
        auto &receipt = *ctx.execution_receipt;
        std::lock_guard<std::mutex> lock(receipt.accounting_mutex);
        const uint64_t req = fullmag_fdm_required_operator_mask(ctx);
        receipt.required_operator_mask |= req;
        receipt.device_operator_mask |= req;
    }
    context_invalidate_observables(ctx);
    ctx.last_error.clear();
    return true;
}

bool context_configure_multilayer_mtj_circuit_v1(
    Context &ctx,
    const fullmag_fdm_mtj_circuit_attach_desc_v1 *desc,
    bool &out_abi_error)
{
    out_abi_error = false;
    if (ctx.mtj_transport == nullptr) {
        ctx.last_error = "set_multilayer_mtj_circuit_v1 requires set_multilayer_mtj_transport_v1 first";
        return false;
    }
    if (ctx.step_count != 0) {
        ctx.last_error = "set_multilayer_mtj_circuit_v1 must be called before the first step";
        return false;
    }
    if (desc == nullptr) {
        out_abi_error = true;
        ctx.last_error = "mtj_circuit_attach_desc_v1 pointer is null";
        return false;
    }
    if (desc->tunnel_barrier_index >= ctx.mtj_transport->barriers.size()) {
        ctx.last_error = "mtj_circuit_attach tunnel_barrier_index out of range";
        return false;
    }

    const TunnelBarrierRuntime &br = ctx.mtj_transport->barriers[desc->tunnel_barrier_index];
    mtj_circuit::CircuitParamsPod params{};
    const char *err_msg = nullptr;
    if (!mtj_circuit::circuit_params_from_attach_desc(
            *desc, br.r_p_ref_4t_ohm, br.params.v_breakdown, params, out_abi_error, err_msg)) {
        ctx.last_error = err_msg ? err_msg : "mtj_circuit_attach validation failed";
        return false;
    }

    if (desc->initial_state != nullptr) {
        std::string abi_err;
        if (!validate_mtj_prefix(
                desc->initial_state->prefix,
                static_cast<uint32_t>(sizeof(fullmag_mtj_circuit_stage_state_v1)),
                abi_err)) {
            out_abi_error = true;
            ctx.last_error = abi_err;
            return false;
        }
    }

    // Tear down any previous circuit state cleanly before attaching new one.
    if (ctx.mtj_circuit != nullptr) {
        MultilayerMtjCircuitState *old = ctx.mtj_circuit;
        free_dev_array(ctx, old->d_params);
        free_dev_array(ctx, old->d_runtime);
        free_dev_array(ctx, old->d_pre_step_runtime);
        free_dev_array(ctx, old->d_dc_program);
        free_dev_array(ctx, old->d_fl_program);
        free_dev_array(ctx, old->d_status);
        if (old->h_status_pinned != nullptr) {
            cudaFreeHost(old->h_status_pinned);
        }
        delete old;
        ctx.mtj_circuit = nullptr;
    }

    auto *c = new MultilayerMtjCircuitState();
    c->tunnel_barrier_index = desc->tunnel_barrier_index;
    c->host_params = params;

    auto fail = [&]() {
        free_dev_array(ctx, c->d_params);
        free_dev_array(ctx, c->d_runtime);
        free_dev_array(ctx, c->d_pre_step_runtime);
        free_dev_array(ctx, c->d_dc_program);
        free_dev_array(ctx, c->d_fl_program);
        free_dev_array(ctx, c->d_status);
        if (c->h_status_pinned != nullptr) {
            cudaFreeHost(c->h_status_pinned);
        }
        delete c;
        if (ctx.gpu_workspace_setup_complete) {
            ctx.gpu_workspace_setup_device_allocation_count =
                ctx.gpu_workspace_total_device_allocation_count;
            ctx.gpu_workspace_setup_device_allocation_bytes =
                ctx.gpu_workspace_total_device_allocation_bytes;
        }
        return false;
    };

    const uint64_t dc_cap = std::max<uint64_t>(1024u, desc->dc_envelope_program_len);
    const uint64_t fl_cap = std::max<uint64_t>(1024u, desc->fl_ext_program_len);
    if (!alloc_and_upload_dev_array(ctx, c->d_params, &params, 1, "mtj_circ_params") ||
        !alloc_dev_array(ctx, c->d_runtime, 1, "mtj_circ_rt") ||
        !alloc_dev_array(ctx, c->d_pre_step_runtime, 1, "mtj_circ_pre_rt") ||
        !alloc_dev_array(ctx, c->d_dc_program, static_cast<size_t>(dc_cap), "mtj_circ_dc_prog") ||
        !alloc_dev_array(ctx, c->d_fl_program, static_cast<size_t>(fl_cap), "mtj_circ_fl_prog") ||
        !alloc_dev_array(ctx, c->d_status, 1, "mtj_circ_status")) {
        return fail();
    }
    if (cudaHostAlloc(
            reinterpret_cast<void **>(&c->h_status_pinned),
            sizeof(mtj_circuit::DeviceCircuitStageStatus),
            cudaHostAllocDefault) != cudaSuccess) {
        ctx.last_error = "mtj_circuit cudaHostAlloc(status) failed";
        return fail();
    }
    c->dc_program_capacity = dc_cap;
    c->fl_program_capacity = fl_cap;

    if (desc->dc_envelope_program_len > 0) {
        c->host_dc_program.assign(
            desc->dc_envelope_program,
            desc->dc_envelope_program + desc->dc_envelope_program_len);
        c->dc_program_len = desc->dc_envelope_program_len;
        if (fullmag_fdm_receipt_cuda_memcpy(
                ctx,
                c->d_dc_program,
                desc->dc_envelope_program,
                static_cast<size_t>(desc->dc_envelope_program_len) * sizeof(double),
                cudaMemcpyHostToDevice) != cudaSuccess) {
            ctx.last_error = "mtj_circuit H2D(dc_program) failed";
            return fail();
        }
    }
    if (desc->fl_ext_program_len > 0) {
        c->host_fl_program.assign(
            desc->fl_ext_program,
            desc->fl_ext_program + desc->fl_ext_program_len);
        c->fl_program_len = desc->fl_ext_program_len;
        if (fullmag_fdm_receipt_cuda_memcpy(
                ctx,
                c->d_fl_program,
                desc->fl_ext_program,
                static_cast<size_t>(desc->fl_ext_program_len) * sizeof(double),
                cudaMemcpyHostToDevice) != cudaSuccess) {
            ctx.last_error = "mtj_circuit H2D(fl_program) failed";
            return fail();
        }
    }

    mtj_circuit::CircuitRuntimePod rt{};
    if (desc->initial_state != nullptr) {
        mtj_circuit::circuit_restore_stage_state_host(
            params,
            rt,
            *desc->initial_state,
            c->dc_program_len > 0 ? c->host_dc_program.data() : nullptr,
            c->dc_program_len);
    }
    if (fullmag_fdm_receipt_cuda_memcpy(ctx, c->d_runtime, &rt, sizeof(rt), cudaMemcpyHostToDevice) != cudaSuccess ||
        fullmag_fdm_receipt_cuda_memcpy(ctx, c->d_pre_step_runtime, &rt, sizeof(rt), cudaMemcpyHostToDevice) != cudaSuccess) {
        ctx.last_error = "mtj_circuit H2D(runtime) failed";
        return fail();
    }

    c->device_initialized = (desc->initial_state != nullptr);
    c->pre_step_device_initialized = c->device_initialized;
    ctx.mtj_circuit = c;
    if (ctx.gpu_workspace_setup_complete) {
        ctx.gpu_workspace_setup_device_allocation_count =
            ctx.gpu_workspace_total_device_allocation_count;
        ctx.gpu_workspace_setup_device_allocation_bytes =
            ctx.gpu_workspace_total_device_allocation_bytes;
    }
    ctx.last_error.clear();
    return true;
}

bool context_reconfigure_multilayer_mtj_circuit_v1(
    Context &ctx,
    const fullmag_fdm_mtj_circuit_attach_desc_v1 *desc,
    const double *external_field_am_opt,
    bool reset_lockin,
    bool reset_reactive_state,
    bool &out_abi_error)
{
    out_abi_error = false;
    if (ctx.mtj_transport == nullptr || ctx.mtj_circuit == nullptr) {
        ctx.last_error = "reconfigure_multilayer_mtj_circuit_v1 requires configured MTJ transport and circuit";
        return false;
    }
    if (desc == nullptr) {
        out_abi_error = true;
        ctx.last_error = "mtj_circuit_attach_desc_v1 pointer is null";
        return false;
    }
    if (desc->tunnel_barrier_index >= ctx.mtj_transport->barriers.size()) {
        ctx.last_error = "reconfigure_multilayer_mtj_circuit_v1 tunnel_barrier_index out of range";
        return false;
    }
    MultilayerMtjCircuitState *c = ctx.mtj_circuit;
    if (desc->dc_envelope_program_len > c->dc_program_capacity ||
        desc->fl_ext_program_len > c->fl_program_capacity) {
        ctx.last_error = "reconfigure_multilayer_mtj_circuit_v1 time program exceeds preallocated capacity";
        return false;
    }

    const TunnelBarrierRuntime &br = ctx.mtj_transport->barriers[desc->tunnel_barrier_index];
    mtj_circuit::CircuitParamsPod params{};
    const char *err_msg = nullptr;
    if (!mtj_circuit::circuit_params_from_attach_desc(
            *desc, br.r_p_ref_4t_ohm, br.params.v_breakdown, params, out_abi_error, err_msg)) {
        ctx.last_error = err_msg ? err_msg : "reconfigure_multilayer_mtj_circuit_v1 validation failed";
        return false;
    }

    if (external_field_am_opt != nullptr) {
        for (int i = 0; i < 3; ++i) {
            if (!std::isfinite(external_field_am_opt[i])) {
                ctx.last_error = "reconfigure_multilayer_mtj_circuit_v1 non-finite external field";
                return false;
            }
        }
        ctx.has_external_field = true;
        ctx.external_field[0] = external_field_am_opt[0];
        ctx.external_field[1] = external_field_am_opt[1];
        ctx.external_field[2] = external_field_am_opt[2];
        {
            auto &receipt = *ctx.execution_receipt;
            std::lock_guard<std::mutex> lock(receipt.accounting_mutex);
            receipt.required_operator_mask |= FULLMAG_FDM_OPERATOR_EXTERNAL_FIELD;
            receipt.device_operator_mask |= FULLMAG_FDM_OPERATOR_EXTERNAL_FIELD;
        }
    }

    const cudaStream_t stream = context_compute_stream(ctx);
    mtj_circuit::CircuitRuntimePod rt{};
    if (fullmag_fdm_receipt_cuda_memcpy_async(
            ctx, &rt, c->d_runtime, sizeof(rt), cudaMemcpyDeviceToHost, stream) != cudaSuccess ||
        cudaStreamSynchronize(stream) != cudaSuccess) {
        ctx.last_error = "reconfigure_multilayer_mtj_circuit_v1 failed downloading circuit runtime";
        return false;
    }

    c->tunnel_barrier_index = desc->tunnel_barrier_index;
    c->host_params = params;
    c->dc_program_len = desc->dc_envelope_program_len;
    c->fl_program_len = desc->fl_ext_program_len;
    if (desc->dc_envelope_program_len > 0) {
        c->host_dc_program.assign(
            desc->dc_envelope_program,
            desc->dc_envelope_program + desc->dc_envelope_program_len);
        if (fullmag_fdm_receipt_cuda_memcpy_async(
                ctx,
                c->d_dc_program,
                desc->dc_envelope_program,
                static_cast<size_t>(desc->dc_envelope_program_len) * sizeof(double),
                cudaMemcpyHostToDevice,
                stream) != cudaSuccess) {
            ctx.last_error = "reconfigure_multilayer_mtj_circuit_v1 H2D(dc_program) failed";
            return false;
        }
    } else {
        c->host_dc_program.clear();
    }
    if (desc->fl_ext_program_len > 0) {
        c->host_fl_program.assign(
            desc->fl_ext_program,
            desc->fl_ext_program + desc->fl_ext_program_len);
        if (fullmag_fdm_receipt_cuda_memcpy_async(
                ctx,
                c->d_fl_program,
                desc->fl_ext_program,
                static_cast<size_t>(desc->fl_ext_program_len) * sizeof(double),
                cudaMemcpyHostToDevice,
                stream) != cudaSuccess) {
            ctx.last_error = "reconfigure_multilayer_mtj_circuit_v1 H2D(fl_program) failed";
            return false;
        }
    } else {
        c->host_fl_program.clear();
    }

    if (reset_reactive_state) {
        const double save_vdc = rt.stage.lockin_v_dc_acc;
        const double save_ip = rt.stage.lockin_in_phase_acc;
        const double save_q = rt.stage.lockin_quad_acc;
        const double save_w = rt.stage.lockin_weight_s;
        std::memset(&rt, 0, sizeof(rt));
        if (!reset_lockin) {
            rt.stage.lockin_v_dc_acc = save_vdc;
            rt.stage.lockin_in_phase_acc = save_ip;
            rt.stage.lockin_quad_acc = save_q;
            rt.stage.lockin_weight_s = save_w;
        }
        rt.initialized = 0;
        rt.bdf1_next_step = 1;
        c->device_initialized = false;
        c->pre_step_device_initialized = false;
    } else {
        if (reset_lockin) {
            rt.stage.lockin_v_dc_acc = 0.0;
            rt.stage.lockin_in_phase_acc = 0.0;
            rt.stage.lockin_quad_acc = 0.0;
            rt.stage.lockin_weight_s = 0.0;
        }
        rt.bdf1_next_step = 1; // BDF1 after drive discontinuity
        c->device_initialized = (rt.initialized != 0);
        c->pre_step_device_initialized = c->device_initialized;
    }

    if (fullmag_fdm_receipt_cuda_memcpy_async(ctx, c->d_params, &params, sizeof(params), cudaMemcpyHostToDevice, stream) != cudaSuccess ||
        fullmag_fdm_receipt_cuda_memcpy_async(ctx, c->d_runtime, &rt, sizeof(rt), cudaMemcpyHostToDevice, stream) != cudaSuccess ||
        fullmag_fdm_receipt_cuda_memcpy_async(ctx, c->d_pre_step_runtime, &rt, sizeof(rt), cudaMemcpyHostToDevice, stream) != cudaSuccess ||
        cudaStreamSynchronize(stream) != cudaSuccess) {
        ctx.last_error = "reconfigure_multilayer_mtj_circuit_v1 H2D(params/runtime) failed";
        return false;
    }

    // Clear breakdown latch for the new sweep point.
    ctx.mtj_transport->latched_breakdown.triggered = 0;
    ctx.mtj_transport->latched_breakdown.peak_voltage_v = 0.0;
    ctx.mtj_transport->latched_breakdown.breakdown_ratio = 0.0;
    ctx.mtj_transport->pre_step_breakdown = ctx.mtj_transport->latched_breakdown;
    context_invalidate_observables(ctx);
    ctx.last_error.clear();
    return true;
}

bool context_get_multilayer_mtj_electrical_v1(
    Context &ctx,
    fullmag_mtj_circuit_stage_state_v1 *out_stage_state,
    fullmag_mtj_electrical_observables_v1 *out_observables,
    fullmag_fdm_mtj_breakdown_info_v1 *out_breakdown,
    bool &out_abi_error)
{
    out_abi_error = false;
    if (ctx.mtj_transport == nullptr || ctx.mtj_circuit == nullptr) {
        ctx.last_error = "get_multilayer_mtj_electrical_v1 requires configured MTJ transport and circuit";
        return false;
    }

    const cudaStream_t stream = context_compute_stream(ctx);
    mtj_circuit::CircuitRuntimePod rt{};
    if (fullmag_fdm_receipt_cuda_memcpy_async(
            ctx,
            &rt,
            ctx.mtj_circuit->d_runtime,
            sizeof(rt),
            cudaMemcpyDeviceToHost,
            stream) != cudaSuccess ||
        cudaStreamSynchronize(stream) != cudaSuccess) {
        ctx.last_error = "get_multilayer_mtj_electrical_v1 D2H failed";
        return false;
    }

    if (out_stage_state != nullptr) {
        *out_stage_state = rt.stage;
    }
    if (out_observables != nullptr) {
        mtj_circuit::compute_electrical_observables(
            ctx.mtj_circuit->host_params, rt, *out_observables);
    }
    if (out_breakdown != nullptr) {
        *out_breakdown = ctx.mtj_transport->latched_breakdown;
    }
    ctx.last_error.clear();
    return true;
}

bool context_set_multilayer_mtj_circuit_state_v1(
    Context &ctx,
    const fullmag_mtj_circuit_stage_state_v1 *state,
    bool &out_abi_error)
{
    out_abi_error = false;
    if (ctx.mtj_transport == nullptr || ctx.mtj_circuit == nullptr) {
        ctx.last_error = "set_multilayer_mtj_circuit_state_v1 requires configured MTJ transport and circuit";
        return false;
    }
    if (state == nullptr) {
        out_abi_error = true;
        ctx.last_error = "mtj_circuit_stage_state_v1 pointer is null";
        return false;
    }
    std::string abi_err;
    if (!validate_mtj_prefix(
            state->prefix,
            static_cast<uint32_t>(sizeof(fullmag_mtj_circuit_stage_state_v1)),
            abi_err)) {
        out_abi_error = true;
        ctx.last_error = abi_err;
        return false;
    }

    MultilayerMtjCircuitState *c = ctx.mtj_circuit;
    mtj_circuit::CircuitRuntimePod rt{};
    mtj_circuit::circuit_restore_stage_state_host(
        c->host_params,
        rt,
        *state,
        c->dc_program_len > 0 ? c->host_dc_program.data() : nullptr,
        c->dc_program_len);

    const cudaStream_t stream = context_compute_stream(ctx);
    if (fullmag_fdm_receipt_cuda_memcpy_async(ctx, c->d_runtime, &rt, sizeof(rt), cudaMemcpyHostToDevice, stream) != cudaSuccess ||
        fullmag_fdm_receipt_cuda_memcpy_async(ctx, c->d_pre_step_runtime, &rt, sizeof(rt), cudaMemcpyHostToDevice, stream) != cudaSuccess ||
        cudaStreamSynchronize(stream) != cudaSuccess) {
        ctx.last_error = "set_multilayer_mtj_circuit_state_v1 H2D failed";
        return false;
    }
    c->device_initialized = true;
    c->pre_step_device_initialized = true;
    ctx.last_error.clear();
    return true;
}

bool context_capture_multilayer_mtj_pre_step_state(Context &ctx) {
    if (ctx.mtj_transport == nullptr && ctx.mtj_circuit == nullptr) {
        return true;
    }
    const cudaStream_t stream = context_compute_stream(ctx);
    if (ctx.mtj_circuit != nullptr) {
        if (fullmag_fdm_receipt_cuda_memcpy_async(
                ctx,
                ctx.mtj_circuit->d_pre_step_runtime,
                ctx.mtj_circuit->d_runtime,
                sizeof(mtj_circuit::CircuitRuntimePod),
                cudaMemcpyDeviceToDevice,
                stream) != cudaSuccess) {
            ctx.last_error = "failed capturing MTJ circuit pre-step snapshot";
            return false;
        }
        ctx.mtj_circuit->pre_step_device_initialized = ctx.mtj_circuit->device_initialized;
    }
    if (ctx.mtj_transport != nullptr) {
        MultilayerMtjTransportState &tr = *ctx.mtj_transport;
        const size_t tc_bytes = static_cast<size_t>(tr.total_cells) * sizeof(double);
        if (fullmag_fdm_receipt_cuda_memcpy_async(ctx, tr.d_pre_step_phi, tr.d_phi, tc_bytes, cudaMemcpyDeviceToDevice, stream) != cudaSuccess ||
            fullmag_fdm_receipt_cuda_memcpy_async(ctx, tr.d_pre_step_phi_unit, tr.d_phi_unit, tc_bytes, cudaMemcpyDeviceToDevice, stream) != cudaSuccess) {
            ctx.last_error = "failed capturing MTJ transport phi pre-step snapshot";
            return false;
        }
        for (TunnelBarrierRuntime &b : tr.barriers) {
            const size_t pb = static_cast<size_t>(b.params.pair_count) * sizeof(double);
            if (fullmag_fdm_receipt_cuda_memcpy_async(ctx, b.d_pre_step_delta_phi, b.d_delta_phi, pb, cudaMemcpyDeviceToDevice, stream) != cudaSuccess) {
                ctx.last_error = "failed capturing MTJ barrier delta_phi pre-step snapshot";
                return false;
            }
            if (b.params.refresh_mode == FULLMAG_MTJ_REFRESH_MAG_THRESHOLD) {
                if (fullmag_fdm_receipt_cuda_memcpy_async(ctx, b.d_pre_step_ref_m_lower_x, b.d_ref_m_lower_x, pb, cudaMemcpyDeviceToDevice, stream) != cudaSuccess ||
                    fullmag_fdm_receipt_cuda_memcpy_async(ctx, b.d_pre_step_ref_m_lower_y, b.d_ref_m_lower_y, pb, cudaMemcpyDeviceToDevice, stream) != cudaSuccess ||
                    fullmag_fdm_receipt_cuda_memcpy_async(ctx, b.d_pre_step_ref_m_lower_z, b.d_ref_m_lower_z, pb, cudaMemcpyDeviceToDevice, stream) != cudaSuccess ||
                    fullmag_fdm_receipt_cuda_memcpy_async(ctx, b.d_pre_step_ref_m_upper_x, b.d_ref_m_upper_x, pb, cudaMemcpyDeviceToDevice, stream) != cudaSuccess ||
                    fullmag_fdm_receipt_cuda_memcpy_async(ctx, b.d_pre_step_ref_m_upper_y, b.d_ref_m_upper_y, pb, cudaMemcpyDeviceToDevice, stream) != cudaSuccess ||
                    fullmag_fdm_receipt_cuda_memcpy_async(ctx, b.d_pre_step_ref_m_upper_z, b.d_ref_m_upper_z, pb, cudaMemcpyDeviceToDevice, stream) != cudaSuccess) {
                    ctx.last_error = "failed capturing MTJ barrier refresh_ref pre-step snapshot";
                    return false;
                }
            }
        }
        tr.pre_step_unit_cache_valid = tr.unit_cache_valid;
        tr.pre_step_refresh_ref_valid = tr.refresh_ref_valid;
        tr.pre_step_phi_warm_valid = tr.phi_warm_valid;
        tr.pre_step_cached_v_junc_ref = tr.cached_v_junc_ref;
        tr.pre_step_breakdown = tr.latched_breakdown;
    }
    return true;
}

bool context_rollback_multilayer_mtj_pre_step_state(Context &ctx) {
    if (ctx.mtj_transport == nullptr && ctx.mtj_circuit == nullptr) {
        return true;
    }
    const cudaStream_t stream = context_compute_stream(ctx);
    if (ctx.mtj_circuit != nullptr) {
        if (fullmag_fdm_receipt_cuda_memcpy_async(
                ctx,
                ctx.mtj_circuit->d_runtime,
                ctx.mtj_circuit->d_pre_step_runtime,
                sizeof(mtj_circuit::CircuitRuntimePod),
                cudaMemcpyDeviceToDevice,
                stream) != cudaSuccess) {
            return false;
        }
        ctx.mtj_circuit->device_initialized = ctx.mtj_circuit->pre_step_device_initialized;
    }
    if (ctx.mtj_transport != nullptr) {
        MultilayerMtjTransportState &tr = *ctx.mtj_transport;
        const size_t tc_bytes = static_cast<size_t>(tr.total_cells) * sizeof(double);
        if (fullmag_fdm_receipt_cuda_memcpy_async(ctx, tr.d_phi, tr.d_pre_step_phi, tc_bytes, cudaMemcpyDeviceToDevice, stream) != cudaSuccess ||
            fullmag_fdm_receipt_cuda_memcpy_async(ctx, tr.d_phi_unit, tr.d_pre_step_phi_unit, tc_bytes, cudaMemcpyDeviceToDevice, stream) != cudaSuccess) {
            return false;
        }
        for (TunnelBarrierRuntime &b : tr.barriers) {
            const size_t pb = static_cast<size_t>(b.params.pair_count) * sizeof(double);
            if (fullmag_fdm_receipt_cuda_memcpy_async(ctx, b.d_delta_phi, b.d_pre_step_delta_phi, pb, cudaMemcpyDeviceToDevice, stream) != cudaSuccess) {
                return false;
            }
            if (b.params.refresh_mode == FULLMAG_MTJ_REFRESH_MAG_THRESHOLD) {
                if (fullmag_fdm_receipt_cuda_memcpy_async(ctx, b.d_ref_m_lower_x, b.d_pre_step_ref_m_lower_x, pb, cudaMemcpyDeviceToDevice, stream) != cudaSuccess ||
                    fullmag_fdm_receipt_cuda_memcpy_async(ctx, b.d_ref_m_lower_y, b.d_pre_step_ref_m_lower_y, pb, cudaMemcpyDeviceToDevice, stream) != cudaSuccess ||
                    fullmag_fdm_receipt_cuda_memcpy_async(ctx, b.d_ref_m_lower_z, b.d_pre_step_ref_m_lower_z, pb, cudaMemcpyDeviceToDevice, stream) != cudaSuccess ||
                    fullmag_fdm_receipt_cuda_memcpy_async(ctx, b.d_ref_m_upper_x, b.d_pre_step_ref_m_upper_x, pb, cudaMemcpyDeviceToDevice, stream) != cudaSuccess ||
                    fullmag_fdm_receipt_cuda_memcpy_async(ctx, b.d_ref_m_upper_y, b.d_pre_step_ref_m_upper_y, pb, cudaMemcpyDeviceToDevice, stream) != cudaSuccess ||
                    fullmag_fdm_receipt_cuda_memcpy_async(ctx, b.d_ref_m_upper_z, b.d_pre_step_ref_m_upper_z, pb, cudaMemcpyDeviceToDevice, stream) != cudaSuccess) {
                    return false;
                }
            }
        }
        tr.unit_cache_valid = tr.pre_step_unit_cache_valid;
        tr.refresh_ref_valid = tr.pre_step_refresh_ref_valid;
        tr.phi_warm_valid = tr.pre_step_phi_warm_valid;
        tr.cached_v_junc_ref = tr.pre_step_cached_v_junc_ref;
        // Preserve latched_breakdown when rollback was triggered by ABORT_STAGE breakdown
        // so host diagnostics can immediately query the offending barrier face.
        if (ctx.last_error.rfind("mtj_barrier_breakdown_exceeded", 0) != 0) {
            tr.latched_breakdown = tr.pre_step_breakdown;
        }
    }
    return true;
}

bool launch_multilayer_mtj_stage_eval_fp64(
    Context &ctx,
    double t_stage,
    double dt_stage,
    uint32_t stage_idx)
{
    (void)stage_idx;
    if (ctx.mtj_transport == nullptr) {
        return true;
    }
    if (ctx.mtj_circuit == nullptr) {
        ctx.last_error = "multilayer MTJ transport requires an attached ExternalCircuit";
        return false;
    }
    if (ctx.precision != FULLMAG_FDM_PRECISION_DOUBLE) {
        ctx.last_error = "multilayer MTJ transport requires FP64 precision";
        return false;
    }
    if (!context_begin_compute_stream_work(ctx, "multilayer_mtj_stage_eval_fp64")) {
        return false;
    }

    MultilayerMtjTransportState &tr = *ctx.mtj_transport;
    MultilayerMtjCircuitState &circ = *ctx.mtj_circuit;
    const cudaStream_t stream = context_compute_stream(ctx);
    const int cgrid = static_cast<int>((tr.total_cells + kBlockSize - 1) / kBlockSize);

    auto finish_err = [&]() {
        context_end_compute_stream_work(ctx, "multilayer_mtj_stage_eval_fp64");
        return false;
    };

    // 1. Evaluate cos(theta_f) across all tunnel barriers from current device layer.m.
    bool any_mag_threshold = false;
    double min_eps_m = std::numeric_limits<double>::infinity();
    for (const TunnelBarrierRuntime &b : tr.barriers) {
        const DeviceMultilayerLayer &ll = ctx.multilayer_layers[b.lower_mag_layer];
        const DeviceMultilayerLayer &ul = ctx.multilayer_layers[b.upper_mag_layer];
        const int bgrid = static_cast<int>((b.params.pair_count + kBlockSize - 1) / kBlockSize);
        compute_barrier_cos_theta_kernel<<<bgrid, kBlockSize, 0, stream>>>(
            b.d_lower_local_cells, b.d_upper_local_cells,
            static_cast<const double *>(ll.m.x),
            static_cast<const double *>(ll.m.y),
            static_cast<const double *>(ll.m.z),
            static_cast<const double *>(ul.m.x),
            static_cast<const double *>(ul.m.y),
            static_cast<const double *>(ul.m.z),
            b.params.pair_count,
            b.d_cos_theta);
        if (b.params.refresh_mode == FULLMAG_MTJ_REFRESH_MAG_THRESHOLD) {
            any_mag_threshold = true;
            min_eps_m = std::min(min_eps_m, b.params.refresh_epsilon_m);
        }
    }

    // 2. Check magnetization_threshold refresh bypass (when valid snapshot exists).
    bool need_fvm_refresh = true;
    if (any_mag_threshold && tr.refresh_ref_valid &&
        ((!tr.any_nonlinear && tr.unit_cache_valid) || (tr.any_nonlinear && tr.phi_warm_valid))) {
        cudaMemsetAsync(&tr.d_metrics->max_mag_diff, 0, sizeof(double), stream);
        for (const TunnelBarrierRuntime &b : tr.barriers) {
            if (b.params.refresh_mode != FULLMAG_MTJ_REFRESH_MAG_THRESHOLD) continue;
            const DeviceMultilayerLayer &ll = ctx.multilayer_layers[b.lower_mag_layer];
            const DeviceMultilayerLayer &ul = ctx.multilayer_layers[b.upper_mag_layer];
            const int bgrid = static_cast<int>((b.params.pair_count + kBlockSize - 1) / kBlockSize);
            check_barrier_mag_diff_kernel<<<bgrid, kBlockSize, 0, stream>>>(
                b.d_lower_local_cells, b.d_upper_local_cells,
                static_cast<const double *>(ll.m.x),
                static_cast<const double *>(ll.m.y),
                static_cast<const double *>(ll.m.z),
                static_cast<const double *>(ul.m.x),
                static_cast<const double *>(ul.m.y),
                static_cast<const double *>(ul.m.z),
                b.d_ref_m_lower_x, b.d_ref_m_lower_y, b.d_ref_m_lower_z,
                b.d_ref_m_upper_x, b.d_ref_m_upper_y, b.d_ref_m_upper_z,
                b.params.pair_count,
                &tr.d_metrics->max_mag_diff);
        }
        if (fullmag_fdm_receipt_cuda_memcpy_async(
                ctx,
                &tr.h_metrics_pinned->max_mag_diff,
                &tr.d_metrics->max_mag_diff,
                sizeof(double),
                cudaMemcpyDeviceToHost,
                stream) != cudaSuccess ||
            cudaStreamSynchronize(stream) != cudaSuccess) {
            ctx.last_error = "mtj_numerical_mag_threshold_sync_failed";
            return finish_err();
        }
        record_control_scalar_d2h(ctx, sizeof(double));
        if (tr.h_metrics_pinned->max_mag_diff < min_eps_m) {
            need_fvm_refresh = false;
        }
    }

    const double *dc_prog = (circ.dc_program_len > 0) ? circ.d_dc_program : nullptr;
    const double *fl_prog = (circ.fl_program_len > 0) ? circ.d_fl_program : nullptr;

    if (!tr.any_nonlinear) {
        // ── LINEAR BARRIER PATH (exact unit-bias solve + exact 1-shot circuit DAE + scale) ──
        if (need_fvm_refresh || !tr.unit_cache_valid) {
            cudaMemsetAsync(tr.d_metrics, 0, sizeof(DeviceMtjStageMetrics), stream);
            for (const TunnelBarrierRuntime &b : tr.barriers) {
                const int bgrid = static_cast<int>((b.params.pair_count + kBlockSize - 1) / kBlockSize);
                eval_linear_barrier_conductance_kernel<<<bgrid, kBlockSize, 0, stream>>>(
                    b.params, b.d_cos_theta, b.d_face_areas, b.d_r_metal,
                    b.d_g_local, b.d_g_diff, b.d_t_mgo, &tr.d_metrics->bad_monotone);
            }
            if (!assemble_matrix_and_thomas_on_device(ctx, tr, stream)) {
                return finish_err();
            }
            // Solve A * Phi_unit = b_unit (V_junc = 1.0 V)
            if (!solve_fvm_pcg_device(
                    ctx, tr, tr.d_t_bot_dir, tr.d_phi_unit, !tr.unit_cache_valid, stream)) {
                return finish_err();
            }
            reduce_terminal_currents_kernel<<<cgrid, kBlockSize, 0, stream>>>(
                tr.d_active, tr.d_t_bot_dir, tr.d_t_top_dir,
                tr.d_phi_unit, nullptr, nullptr, 1.0, nullptr,
                tr.total_cells, &tr.d_metrics->i_bot, &tr.d_metrics->i_top, nullptr);
            for (const TunnelBarrierRuntime &b : tr.barriers) {
                const int bgrid = static_cast<int>((b.params.pair_count + kBlockSize - 1) / kBlockSize);
                compute_unit_barrier_metrics_kernel<<<bgrid, kBlockSize, 0, stream>>>(
                    b.d_lower_global_cells, b.d_upper_global_cells,
                    b.d_face_areas, b.d_r_metal, b.d_g_local, tr.d_phi_unit,
                    b.params.pair_count, b.d_delta_phi_unit, tr.d_metrics);
            }
            copy_unit_metrics_kernel<<<1, 1, 0, stream>>>(
                tr.d_metrics, tr.d_unit_g_mtj, tr.d_unit_max_dphi, tr.d_unit_barrier_joule);

            if (fullmag_fdm_receipt_cuda_memcpy_async(
                    ctx,
                    tr.h_metrics_pinned,
                    tr.d_metrics,
                    sizeof(DeviceMtjStageMetrics),
                    cudaMemcpyDeviceToHost,
                    stream) != cudaSuccess ||
                cudaStreamSynchronize(stream) != cudaSuccess) {
                ctx.last_error = "mtj_numerical_unit_metrics_sync_failed";
                return finish_err();
            }
            record_control_scalar_d2h(ctx, sizeof(DeviceMtjStageMetrics));

            if (tr.h_metrics_pinned->bad_monotone != 0) {
                ctx.last_error = "mtj_barrier_nonmonotone_conductance";
                return finish_err();
            }
            const double i_mgo = tr.h_metrics_pinned->i_mgo;
            const double i_bot = tr.h_metrics_pinned->i_bot;
            const double i_top = tr.h_metrics_pinned->i_top;
            const double flux_err =
                std::max(std::fabs(i_bot - i_mgo), std::fabs(i_top - i_mgo)) /
                std::max(std::fabs(i_mgo), 1.0e-18);
            if (!std::isfinite(flux_err) || flux_err > tr.flux_balance_tol) {
                char buf[96];
                std::snprintf(buf, sizeof(buf), "%.3e", flux_err);
                ctx.last_error = std::string("mtj_numerical_tunnel_interface_flux_balance_exceeded: err=") + buf;
                return finish_err();
            }
            tr.unit_cache_valid = true;
        }

        // Exact 1-thread device circuit DAE solve using cached d_unit_g_mtj.
        mtj_circuit::circuit_linear_stage_solve_kernel<<<1, 1, 0, stream>>>(
            circ.d_params,
            circ.d_runtime,
            t_stage,
            dt_stage,
            tr.d_unit_g_mtj,
            tr.d_unit_max_dphi,
            tr.d_unit_barrier_joule,
            dc_prog,
            circ.dc_program_len,
            fl_prog,
            circ.fl_program_len,
            circ.d_status);

        if (fullmag_fdm_receipt_cuda_memcpy_async(
                ctx,
                circ.h_status_pinned,
                circ.d_status,
                sizeof(mtj_circuit::DeviceCircuitStageStatus),
                cudaMemcpyDeviceToHost,
                stream) != cudaSuccess ||
            cudaStreamSynchronize(stream) != cudaSuccess) {
            ctx.last_error = "mtj_numerical_circuit_status_sync_failed";
            return finish_err();
        }
        record_control_scalar_d2h(ctx, sizeof(mtj_circuit::DeviceCircuitStageStatus));

        if (circ.h_status_pinned->singular != 0 ||
            !std::isfinite(circ.h_status_pinned->v_junc_v) ||
            !std::isfinite(circ.h_status_pinned->max_residual)) {
            ctx.last_error = "mtj_numerical_circuit_dae_singular";
            return finish_err();
        }

        // Scale Phi and DeltaPhi_f by live V_junc on device.
        scale_vector_by_stage_vjunc_kernel<<<cgrid, kBlockSize, 0, stream>>>(
            tr.d_phi_unit, circ.d_runtime, tr.total_cells, tr.d_phi);
        for (const TunnelBarrierRuntime &b : tr.barriers) {
            const int bgrid = static_cast<int>((b.params.pair_count + kBlockSize - 1) / kBlockSize);
            scale_vector_by_stage_vjunc_kernel<<<bgrid, kBlockSize, 0, stream>>>(
                b.d_delta_phi_unit, circ.d_runtime, b.params.pair_count, b.d_delta_phi);
        }
        circ.device_initialized = true;
        tr.cached_v_junc_ref = circ.h_status_pinned->v_junc_v;
    } else {
        // ── NONLINEAR BARRIER PATH (coupled Schur-complement FVM + Circuit DAE Newton) ──
        const bool need_nonlinear_dc_init = !circ.device_initialized;
        // If not warm-started or uninitialized, run a fast zero-bias linear seed solve
        // to initialize Phi (and linear DC guess in d_runtime when uninitialized).
        if (!tr.phi_warm_valid || need_nonlinear_dc_init) {
            cudaMemsetAsync(tr.d_metrics, 0, sizeof(DeviceMtjStageMetrics), stream);
            for (const TunnelBarrierRuntime &b : tr.barriers) {
                const int bgrid = static_cast<int>((b.params.pair_count + kBlockSize - 1) / kBlockSize);
                eval_linear_barrier_conductance_kernel<<<bgrid, kBlockSize, 0, stream>>>(
                    b.params, b.d_cos_theta, b.d_face_areas, b.d_r_metal,
                    b.d_g_local, b.d_g_diff, b.d_t_mgo, &tr.d_metrics->bad_monotone);
            }
            if (!assemble_matrix_and_thomas_on_device(ctx, tr, stream)) {
                return finish_err();
            }
            if (!solve_fvm_pcg_device(ctx, tr, tr.d_t_bot_dir, tr.d_phi_unit, true, stream)) {
                return finish_err();
            }
            reduce_terminal_currents_kernel<<<cgrid, kBlockSize, 0, stream>>>(
                tr.d_active, tr.d_t_bot_dir, tr.d_t_top_dir,
                tr.d_phi_unit, nullptr, nullptr, 1.0, nullptr,
                tr.total_cells, &tr.d_metrics->i_bot, &tr.d_metrics->i_top, nullptr);
            copy_unit_metrics_kernel<<<1, 1, 0, stream>>>(
                tr.d_metrics, tr.d_unit_g_mtj, tr.d_unit_max_dphi, tr.d_unit_barrier_joule);
            mtj_circuit::circuit_prepare_stage_kernel<<<1, 1, 0, stream>>>(
                circ.d_params, circ.d_runtime, t_stage, tr.d_unit_g_mtj,
                dc_prog, circ.dc_program_len, fl_prog, circ.fl_program_len, nullptr);
            scale_vector_by_stage_vjunc_kernel<<<cgrid, kBlockSize, 0, stream>>>(
                tr.d_phi_unit, circ.d_runtime, tr.total_cells, tr.d_phi);
            tr.phi_warm_valid = true;
        } else {
            mtj_circuit::circuit_prepare_stage_kernel<<<1, 1, 0, stream>>>(
                circ.d_params, circ.d_runtime, t_stage, nullptr,
                dc_prog, circ.dc_program_len, fl_prog, circ.fl_program_len, nullptr);
        }

        const uint32_t max_newton = (tr.newton_max_iters > 0) ? tr.newton_max_iters : 16u;
        const double tol_v = (circ.host_params.newton_tol_v > 0.0)
            ? circ.host_params.newton_tol_v : 1.0e-12;

        auto run_coupled_newton = [&](double pass_dt_stage, uint32_t force_dc_steady) -> bool {
            bool converged = false;
            for (uint32_t nit = 0; nit < max_newton; ++nit) {
                cudaMemsetAsync(tr.d_metrics, 0, sizeof(DeviceMtjStageMetrics), stream);
                for (const TunnelBarrierRuntime &b : tr.barriers) {
                    const int bgrid = static_cast<int>((b.params.pair_count + kBlockSize - 1) / kBlockSize);
                    solve_nonlinear_barrier_faces_kernel<<<bgrid, kBlockSize, 0, stream>>>(
                        b.params, b.d_lower_global_cells, b.d_upper_global_cells,
                        tr.d_phi, b.d_cos_theta, b.d_face_areas, b.d_r_metal,
                        b.d_delta_phi, b.d_delta_phi_prev, b.d_g_local, b.d_g_diff,
                        b.d_t_mgo, tr.d_metrics);
                }
                if (!assemble_matrix_and_thomas_on_device(ctx, tr, stream)) {
                    return false;
                }

                // Negative nonlinear residual -R_FVM(Phi, V_junc)
                assemble_nonlinear_fvm_neg_residual_kernel<<<cgrid, kBlockSize, 0, stream>>>(
                    tr.nx, tr.ny, tr.nz_total,
                    tr.d_active, tr.d_txp, tr.d_typ, tr.d_tzp_static,
                    tr.d_t_bot_dir, tr.d_t_top_dir, tr.d_phi, circ.d_runtime, tr.d_rhs);
                for (const TunnelBarrierRuntime &b : tr.barriers) {
                    const int bgrid = static_cast<int>((b.params.pair_count + kBlockSize - 1) / kBlockSize);
                    add_barrier_flux_to_neg_residual_kernel<<<bgrid, kBlockSize, 0, stream>>>(
                        b.d_lower_global_cells, b.d_upper_global_cells,
                        b.d_face_areas, b.d_g_local, b.d_delta_phi, b.params.pair_count, tr.d_rhs);
                }

                // Solve J * d_sol = -R_FVM  and  J * d_phi_sens = b_unit
                if (!solve_fvm_pcg_device(ctx, tr, tr.d_rhs, tr.d_sol, true, stream)) {
                    return false;
                }
                if (!solve_fvm_pcg_device(ctx, tr, tr.d_t_bot_dir, tr.d_phi_sens, nit == 0, stream)) {
                    return false;
                }

                // Reduce Schur-complement I_eff and G_tan
                cudaMemsetAsync(&tr.d_metrics->i_bot, 0, sizeof(double), stream);
                cudaMemsetAsync(&tr.d_metrics->i_top, 0, sizeof(double), stream);
                cudaMemsetAsync(&tr.d_metrics->g_tan, 0, sizeof(double), stream);
                reduce_terminal_currents_kernel<<<cgrid, kBlockSize, 0, stream>>>(
                    tr.d_active, tr.d_t_bot_dir, tr.d_t_top_dir,
                    tr.d_phi, tr.d_sol, tr.d_phi_sens, 0.0, circ.d_runtime,
                    tr.total_cells, &tr.d_metrics->i_bot, &tr.d_metrics->i_top, &tr.d_metrics->g_tan);

                mtj_circuit::circuit_nonlinear_newton_step_kernel<<<1, 1, 0, stream>>>(
                    circ.d_params,
                    circ.d_runtime,
                    t_stage,
                    pass_dt_stage,
                    &tr.d_metrics->i_bot,
                    &tr.d_metrics->g_tan,
                    &tr.d_metrics->max_dphi,
                    &tr.d_metrics->barrier_joule_w,
                    dc_prog,
                    circ.dc_program_len,
                    fl_prog,
                    circ.fl_program_len,
                    nit,
                    force_dc_steady,
                    circ.d_status);

                // Apply coupled potential update Phi <- Phi + deltaPhi_0 + dv_junc_signed * Phi_V
                update_nonlinear_phi_kernel<<<cgrid, kBlockSize, 0, stream>>>(
                    tr.d_sol, tr.d_phi_sens, circ.d_status, tr.total_cells, tr.d_phi);

                // Recompute exact face drops & terminal currents at updated (Phi, V_junc)
                cudaMemsetAsync(tr.d_metrics, 0, sizeof(DeviceMtjStageMetrics), stream);
                for (const TunnelBarrierRuntime &b : tr.barriers) {
                    const int bgrid = static_cast<int>((b.params.pair_count + kBlockSize - 1) / kBlockSize);
                    solve_nonlinear_barrier_faces_kernel<<<bgrid, kBlockSize, 0, stream>>>(
                        b.params, b.d_lower_global_cells, b.d_upper_global_cells,
                        tr.d_phi, b.d_cos_theta, b.d_face_areas, b.d_r_metal,
                        b.d_delta_phi, b.d_delta_phi_prev, b.d_g_local, b.d_g_diff,
                        b.d_t_mgo, tr.d_metrics);
                }
                reduce_terminal_currents_kernel<<<cgrid, kBlockSize, 0, stream>>>(
                    tr.d_active, tr.d_t_bot_dir, tr.d_t_top_dir,
                    tr.d_phi, nullptr, tr.d_phi_sens, 0.0, circ.d_runtime,
                    tr.total_cells, &tr.d_metrics->i_bot, &tr.d_metrics->i_top, &tr.d_metrics->g_tan);

                if (fullmag_fdm_receipt_cuda_memcpy_async(
                        ctx, tr.h_metrics_pinned, tr.d_metrics, sizeof(DeviceMtjStageMetrics),
                        cudaMemcpyDeviceToHost, stream) != cudaSuccess ||
                    fullmag_fdm_receipt_cuda_memcpy_async(
                        ctx, circ.h_status_pinned, circ.d_status, sizeof(mtj_circuit::DeviceCircuitStageStatus),
                        cudaMemcpyDeviceToHost, stream) != cudaSuccess ||
                    cudaStreamSynchronize(stream) != cudaSuccess) {
                    ctx.last_error = "mtj_numerical_nonlinear_newton_sync_failed";
                    return false;
                }
                record_control_scalar_d2h(
                    ctx, sizeof(DeviceMtjStageMetrics) + sizeof(mtj_circuit::DeviceCircuitStageStatus));

                if (tr.h_metrics_pinned->bad_monotone != 0) {
                    ctx.last_error = "mtj_barrier_nonmonotone_conductance";
                    return false;
                }
                if (circ.h_status_pinned->singular != 0 ||
                    !std::isfinite(circ.h_status_pinned->v_junc_v)) {
                    ctx.last_error = "mtj_numerical_circuit_dae_singular";
                    return false;
                }

                const double i_mgo = tr.h_metrics_pinned->i_mgo;
                const double i_bot = tr.h_metrics_pinned->i_bot;
                const double i_top = tr.h_metrics_pinned->i_top;
                const double flux_err =
                    std::max(std::fabs(i_bot - i_mgo), std::fabs(i_top - i_mgo)) /
                    std::max(std::fabs(i_mgo), 1.0e-18);

                if (circ.h_status_pinned->dv_junc_v <= tol_v &&
                    circ.h_status_pinned->max_residual <= 1.0e-12 &&
                    tr.h_metrics_pinned->max_delta_dphi <= 1.0e-11 &&
                    flux_err <= tr.flux_balance_tol) {
                    converged = true;
                    break;
                }
            }
            if (!converged) {
                ctx.last_error = "mtj_numerical_nonlinear_newton_failed_to_converge";
                return false;
            }
            return true;
        };

        // Pass A: exact nonlinear DC steady state (v_s = 0, d/dt = 0) on first initialization,
        // matching CPU initialize_consistent_state() even when c_pad > 0 or L_fl > 0.
        if (need_nonlinear_dc_init) {
            if (!run_coupled_newton(0.0, 1u)) {
                return finish_err();
            }
            mtj_circuit::circuit_commit_dc_equilibrium_kernel<<<1, 1, 0, stream>>>(
                circ.d_params,
                circ.d_runtime,
                t_stage,
                &tr.d_metrics->i_bot,
                &tr.d_metrics->g_tan,
                &tr.d_metrics->max_dphi,
                dc_prog,
                circ.dc_program_len,
                fl_prog,
                circ.fl_program_len);
        }

        // Pass B: live stage solve at (t_stage, dt_stage) with live RF v_s(t_stage).
        if (!run_coupled_newton(dt_stage, 0u)) {
            return finish_err();
        }

        const uint32_t commit_initial_accepted =
            (need_nonlinear_dc_init && dt_stage <= 0.0) ? 1u : 0u;
        mtj_circuit::circuit_sync_nonlinear_stage_record_kernel<<<1, 1, 0, stream>>>(
            circ.d_params,
            circ.d_runtime,
            t_stage,
            commit_initial_accepted,
            &tr.d_metrics->i_bot,
            &tr.d_metrics->g_tan,
            &tr.d_metrics->max_dphi,
            &tr.d_metrics->barrier_joule_w,
            dc_prog,
            circ.dc_program_len,
            fl_prog,
            circ.fl_program_len);
        circ.device_initialized = true;
        tr.cached_v_junc_ref = circ.h_status_pinned->v_junc_v;
    }

    // 3. Reconstruct conservative cell-centered J_c(r) on device for every conducting cell.
    BarrierPtrTables *bpt = find_barrier_ptr_tables(&tr);
    if (bpt != nullptr) {
        reconstruct_conservative_jc_kernel<<<cgrid, kBlockSize, 0, stream>>>(
            tr.nx, tr.ny, tr.nz_total,
            tr.dx, tr.dy, tr.d_dz_per_z,
            tr.d_active, tr.d_txp, tr.d_typ, tr.d_tzp_static,
            tr.d_t_bot_dir, tr.d_t_top_dir,
            tr.d_tzp_barrier_id, tr.d_tzp_barrier_face,
            bpt->d_g_ptrs, tr.d_barrier_delta_phi_ptrs, bpt->d_area_ptrs,
            tr.d_phi, circ.d_runtime,
            tr.d_jc_x, tr.d_jc_y, tr.d_jc_z);
    }

    // 4. Dielectric breakdown guard check across all barriers.
    bool any_breakdown_guard = false;
    for (const TunnelBarrierRuntime &b : tr.barriers) {
        if (b.params.v_breakdown > 0.0) {
            any_breakdown_guard = true;
            break;
        }
    }
    if (any_breakdown_guard) {
        cudaMemsetAsync(&tr.d_metrics->peak_ratio, 0, sizeof(double), stream);
        cudaMemsetAsync(&tr.d_metrics->breakdown_triggered, 0, sizeof(uint32_t), stream);
        for (uint32_t bi = 0; bi < tr.barriers.size(); ++bi) {
            const TunnelBarrierRuntime &b = tr.barriers[bi];
            if (!(b.params.v_breakdown > 0.0)) continue;
            const int bgrid = static_cast<int>((b.params.pair_count + kBlockSize - 1) / kBlockSize);
            check_breakdown_barrier_kernel<<<bgrid, kBlockSize, 0, stream>>>(
                bi, b.params.v_breakdown,
                b.d_lower_local_cells, b.d_upper_local_cells,
                b.d_delta_phi, b.params.pair_count, tr.d_metrics);
        }
        if (fullmag_fdm_receipt_cuda_memcpy_async(
                ctx,
                &tr.h_metrics_pinned->breakdown_triggered,
                &tr.d_metrics->breakdown_triggered,
                sizeof(uint32_t),
                cudaMemcpyDeviceToHost,
                stream) != cudaSuccess ||
            cudaStreamSynchronize(stream) != cudaSuccess) {
            ctx.last_error = "mtj_numerical_breakdown_sync_failed";
            return finish_err();
        }
        record_control_scalar_d2h(ctx, sizeof(uint32_t));

        if (tr.h_metrics_pinned->breakdown_triggered != 0) {
            cudaMemsetAsync(&tr.d_metrics->peak_ratio, 0, sizeof(double), stream);
            for (uint32_t bi = 0; bi < tr.barriers.size(); ++bi) {
                const TunnelBarrierRuntime &b = tr.barriers[bi];
                if (!(b.params.v_breakdown > 0.0)) continue;
                locate_breakdown_argmax_kernel<<<1, 1, 0, stream>>>(
                    bi, b.params.v_breakdown,
                    b.d_lower_local_cells, b.d_upper_local_cells,
                    b.d_delta_phi, b.params.pair_count, tr.d_metrics);
            }
            if (fullmag_fdm_receipt_cuda_memcpy_async(
                    ctx, tr.h_metrics_pinned, tr.d_metrics, sizeof(DeviceMtjStageMetrics),
                    cudaMemcpyDeviceToHost, stream) != cudaSuccess ||
                cudaStreamSynchronize(stream) != cudaSuccess) {
                ctx.last_error = "mtj_numerical_breakdown_argmax_sync_failed";
                return finish_err();
            }
            record_control_scalar_d2h(ctx, sizeof(DeviceMtjStageMetrics));

            const DeviceMtjStageMetrics &m = *tr.h_metrics_pinned;
            const uint32_t trig_bidx = m.peak_barrier_idx;
            if (m.peak_ratio >= tr.latched_breakdown.breakdown_ratio ||
                tr.latched_breakdown.triggered == 0) {
                tr.latched_breakdown.triggered = 1u;
                tr.latched_breakdown.barrier_index = trig_bidx;
                tr.latched_breakdown.peak_face_index = m.peak_face_idx;
                tr.latched_breakdown.peak_lower_cell = m.peak_lower_cell;
                tr.latched_breakdown.peak_upper_cell = m.peak_upper_cell;
                tr.latched_breakdown.time_s = t_stage;
                tr.latched_breakdown.peak_voltage_v = m.peak_voltage_v;
                tr.latched_breakdown.v_breakdown_v = m.peak_v_breakdown_v;
                tr.latched_breakdown.breakdown_ratio = m.peak_ratio;
            }
            if (trig_bidx < tr.barriers.size() &&
                tr.barriers[trig_bidx].params.breakdown_policy ==
                    FULLMAG_MTJ_BREAKDOWN_ABORT_STAGE) {
                ctx.last_error =
                    "mtj_barrier_breakdown_exceeded: barrier=" + std::to_string(trig_bidx) +
                    " face=" + std::to_string(m.peak_face_idx) +
                    " peak_v=" + std::to_string(m.peak_voltage_v) +
                    " v_bd=" + std::to_string(m.peak_v_breakdown_v);
                return finish_err();
            }
        }
    }

    const cudaError_t err = cudaGetLastError();
    if (err != cudaSuccess) {
        ctx.last_error = std::string("multilayer_mtj_stage_eval_fp64: ") + cudaGetErrorString(err);
        return finish_err();
    }
    return context_end_compute_stream_work(ctx, "multilayer_mtj_stage_eval_fp64");
}

bool launch_multilayer_mtj_commit_step_fp64(
    Context &ctx,
    double t_n,
    double dt)
{
    if (ctx.mtj_transport == nullptr || ctx.mtj_circuit == nullptr) {
        return true;
    }
    if (!context_begin_compute_stream_work(ctx, "multilayer_mtj_commit_step_fp64")) {
        return false;
    }
    MultilayerMtjTransportState &tr = *ctx.mtj_transport;
    MultilayerMtjCircuitState &circ = *ctx.mtj_circuit;
    const cudaStream_t stream = context_compute_stream(ctx);
    const double *dc_prog = (circ.dc_program_len > 0) ? circ.d_dc_program : nullptr;

    mtj_circuit::circuit_commit_accepted_step_kernel<<<1, 1, 0, stream>>>(
        circ.d_params, circ.d_runtime, t_n, dt, dc_prog, circ.dc_program_len);

    // Update magnetization_threshold reference snapshot only on accepted steps.
    bool updated_ref = false;
    for (const TunnelBarrierRuntime &b : tr.barriers) {
        if (b.params.refresh_mode != FULLMAG_MTJ_REFRESH_MAG_THRESHOLD) continue;
        const DeviceMultilayerLayer &ll = ctx.multilayer_layers[b.lower_mag_layer];
        const DeviceMultilayerLayer &ul = ctx.multilayer_layers[b.upper_mag_layer];
        const int bgrid = static_cast<int>((b.params.pair_count + kBlockSize - 1) / kBlockSize);
        snapshot_barrier_ref_m_kernel<<<bgrid, kBlockSize, 0, stream>>>(
            b.d_lower_local_cells, b.d_upper_local_cells,
            static_cast<const double *>(ll.m.x),
            static_cast<const double *>(ll.m.y),
            static_cast<const double *>(ll.m.z),
            static_cast<const double *>(ul.m.x),
            static_cast<const double *>(ul.m.y),
            static_cast<const double *>(ul.m.z),
            b.params.pair_count,
            b.d_ref_m_lower_x, b.d_ref_m_lower_y, b.d_ref_m_lower_z,
            b.d_ref_m_upper_x, b.d_ref_m_upper_y, b.d_ref_m_upper_z);
        updated_ref = true;
    }
    if (updated_ref) {
        tr.refresh_ref_valid = true;
    }

    const cudaError_t err = cudaGetLastError();
    if (err != cudaSuccess) {
        ctx.last_error = std::string("multilayer_mtj_commit_step_fp64: ") + cudaGetErrorString(err);
        context_end_compute_stream_work(ctx, "multilayer_mtj_commit_step_fp64");
        return false;
    }
    return context_end_compute_stream_work(ctx, "multilayer_mtj_commit_step_fp64");
}

} // namespace fdm
} // namespace fullmag
