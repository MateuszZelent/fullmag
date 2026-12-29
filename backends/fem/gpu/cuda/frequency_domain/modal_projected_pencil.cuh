#pragma once

#include <cuComplex.h>
#include <cuda_runtime.h>

#include <cfloat>
#include <cstddef>

namespace fullmag::fem::frequency_domain::gpu {

// This bound is on the Ritz projection, independent of the FEM operator size.
// Dynamic shared memory scales cleanly with n (at n=512, ~14 KiB < 48 KiB SM limit).
inline constexpr int max_projected_pencil_dimension = 512;

enum class ProjectedPencilStatus : int {
    converged,
    invalid_pencil,
    not_positive_definite,
    iteration_limit,
};

namespace projected_pencil_detail {

constexpr int block_size = 256;
constexpr int max_sweeps = 32;

__device__ inline int player_at(int position, int round, int cycle)
{
    return position == 0 ? 0 : 1 + (position - 1 + cycle - round) % cycle;
}

__device__ inline double2 scale(double2 z, double factor)
{
    return make_double2(z.x * factor, z.y * factor);
}

__device__ inline double abs2(double2 z)
{
    return z.x * z.x + z.y * z.y;
}

__device__ inline double component_max(double2 z)
{
    return fmax(fabs(z.x), fabs(z.y));
}

__device__ inline bool finite(double2 z)
{
    return isfinite(z.x) && isfinite(z.y);
}

// Parallel cyclic Hermitian Jacobi eigendecomposition:
// Diagonalizes Hermitian dim x dim matrix `mat` in place (eigenvalues on real diagonal),
// accumulating unitary eigenvectors in `evecs` (initialized to I_dim inside this helper).
// Returns true if converged within max_sweeps, false on iteration limit or non-finite norm.
__device__ inline bool jacobi_hermitian_eigendecompose(
    int dim,
    double2 *mat,
    double2 *evecs,
    double *cosine,
    double2 *sine,
    double *reduction,
    int *rotated_flag)
{
    const int lane = threadIdx.x;
    const int extent = dim * dim;

    double frobenius2 = 0.0;
    for (int item = lane; item < extent; item += blockDim.x) {
        const int transpose = (item % dim) * dim + item / dim;
        if (item <= transpose) {
            const double2 sym = scale(cuCadd(mat[item], cuConj(mat[transpose])), 0.5);
            mat[item] = item == transpose ? make_double2(sym.x, 0.0) : sym;
            if (item != transpose) {
                mat[transpose] = cuConj(sym);
            }
        }
    }
    __syncthreads();
    for (int item = lane; item < extent; item += blockDim.x) {
        frobenius2 += abs2(mat[item]);
        evecs[item] = make_double2(item % (dim + 1) == 0 ? 1.0 : 0.0, 0.0);
    }
    reduction[lane] = frobenius2;
    __syncthreads();
    for (int step = block_size / 2; step > 0; step /= 2) {
        if (lane < step) {
            reduction[lane] += reduction[lane + step];
        }
        __syncthreads();
    }
    const double initial_norm2 = reduction[0];
    if (!isfinite(initial_norm2)) {
        return false;
    }
    if (dim <= 1 || initial_norm2 == 0.0) {
        return true;
    }

    const double global_threshold =
        fmax(8.0, sqrt(static_cast<double>(dim))) * DBL_EPSILON * sqrt(initial_norm2);
    const double zero_floor = 1.0e-22 * sqrt(initial_norm2);
    const int players = dim + (dim & 1);
    const int half_players = players / 2;
    const int cycle = players - 1;
    for (int sweep = 0; sweep < max_sweeps; ++sweep) {
        if (lane == 0) {
            *rotated_flag = 0;
        }
        __syncthreads();
        for (int round = 0; round < cycle; ++round) {
            for (int pair = lane; pair < half_players; pair += blockDim.x) {
                const int p = player_at(pair, round, cycle);
                const int q = player_at(cycle - pair, round, cycle);
                cosine[pair] = 1.0;
                sine[pair] = make_double2(0.0, 0.0);
                if (p < dim && q < dim) {
                    const double2 coupling = mat[p + q * dim];
                    const double magnitude = hypot(coupling.x, coupling.y);
                    const double diag_scale = fmax(fabs(mat[p + p * dim].x), fabs(mat[q + q * dim].x));
                    const double pair_threshold = fmin(
                        global_threshold, fmax(zero_floor, 8.0 * DBL_EPSILON * diag_scale));
                    if (magnitude > pair_threshold) {
                        const double half_gap = 0.5 * (mat[q + q * dim].x - mat[p + p * dim].x);
                        const double tangent = copysign(
                            magnitude / (fabs(half_gap) + hypot(half_gap, magnitude)), half_gap);
                        cosine[pair] = 1.0 / hypot(1.0, tangent);
                        sine[pair] = scale(make_double2(coupling.x / magnitude, coupling.y / magnitude),
                                           cosine[pair] * tangent);
                        atomicExch(rotated_flag, 1);
                    }
                }
            }
            __syncthreads();
            for (int item = lane; item < dim * half_players; item += blockDim.x) {
                const int j = item % dim;
                const int pair = item / dim;
                const int p = player_at(pair, round, cycle);
                const int q = player_at(cycle - pair, round, cycle);
                const double c = cosine[pair];
                const double2 s = sine[pair];
                if (p < dim && q < dim && (s.x != 0.0 || s.y != 0.0)) {
                    const double2 left = mat[j + p * dim], right = mat[j + q * dim];
                    mat[j + p * dim] = cuCsub(scale(left, c), cuCmul(cuConj(s), right));
                    mat[j + q * dim] = cuCadd(cuCmul(s, left), scale(right, c));
                    const double2 x_left = evecs[j + p * dim], x_right = evecs[j + q * dim];
                    evecs[j + p * dim] = cuCsub(scale(x_left, c), cuCmul(cuConj(s), x_right));
                    evecs[j + q * dim] = cuCadd(cuCmul(s, x_left), scale(x_right, c));
                }
            }
            __syncthreads();
            for (int item = lane; item < dim * half_players; item += blockDim.x) {
                const int j = item % dim;
                const int pair = item / dim;
                const int p = player_at(pair, round, cycle);
                const int q = player_at(cycle - pair, round, cycle);
                const double c = cosine[pair];
                const double2 s = sine[pair];
                if (p < dim && q < dim && (s.x != 0.0 || s.y != 0.0)) {
                    const double2 top = mat[p + j * dim], bottom = mat[q + j * dim];
                    mat[p + j * dim] = j == q
                        ? make_double2(0.0, 0.0)
                        : cuCsub(scale(top, c), cuCmul(s, bottom));
                    mat[q + j * dim] = j == p
                        ? make_double2(0.0, 0.0)
                        : cuCadd(cuCmul(cuConj(s), top), scale(bottom, c));
                }
            }
            __syncthreads();
        }
        const bool sweep_converged = (*rotated_flag == 0);
        __syncthreads();
        if (sweep_converged) {
            break;
        }
    }

    double off2 = 0.0;
    for (int item = lane; item < extent; item += blockDim.x) {
        if (item % (dim + 1) != 0) {
            off2 += abs2(mat[item]);
        }
    }
    reduction[lane] = off2;
    __syncthreads();
    for (int step = block_size / 2; step > 0; step /= 2) {
        if (lane < step) {
            reduction[lane] += reduction[lane + step];
        }
        __syncthreads();
    }
    return reduction[0] <= 1.0e-22 * initial_norm2;
}

static __global__ void solve(int n, const double2 *a, const double2 *b, double2 *m, double2 *l,
                             double2 *vectors, double *values, ProjectedPencilStatus *status,
                             bool allow_deflation)
{
    extern __shared__ unsigned char smem[];
    const int players = n + (n & 1);
    const int half_players = players / 2;
    double2 *sine = reinterpret_cast<double2 *>(smem);
    double *cosine = reinterpret_cast<double *>(sine + half_players);
    double *evals_b = cosine + half_players;
    double *diag_scale = evals_b + n;
    int *order = reinterpret_cast<int *>(diag_scale + n);
    int *active = order + n;

    const int lane = threadIdx.x;
    const int extent = n * n;
    __shared__ double reduction_a[block_size];
    __shared__ double reduction_b[block_size];
    __shared__ int invalid;
    __shared__ int rotated;
    __shared__ int active_rank;
    __shared__ int can_equilibrate;
    __shared__ int retry_unequilibrated;

    if (lane == 0) {
        invalid = 0;
        active_rank = 0;
        *status = ProjectedPencilStatus::invalid_pencil;
    }
    __syncthreads();

    double a_max = 0.0;
    double b_max = 0.0;
    for (int item = lane; item < extent; item += blockDim.x) {
        if (!finite(a[item]) || !finite(b[item])) {
            atomicExch(&invalid, 1);
        }
        a_max = fmax(a_max, component_max(a[item]));
        b_max = fmax(b_max, component_max(b[item]));
    }
    reduction_a[lane] = a_max;
    reduction_b[lane] = b_max;
    __syncthreads();
    for (int step = block_size / 2; step > 0; step /= 2) {
        if (lane < step) {
            reduction_a[lane] = fmax(reduction_a[lane], reduction_a[lane + step]);
            reduction_b[lane] = fmax(reduction_b[lane], reduction_b[lane + step]);
        }
        __syncthreads();
    }
    if (invalid) {
        return;
    }
    const double a_scale = reduction_a[0] > 0.0 ? reduction_a[0] : 1.0;
    const double b_scale = reduction_b[0];
    if (!(b_scale > 0.0) || !isfinite(1.0 / sqrt(b_scale))) {
        if (lane == 0) {
            *status = ProjectedPencilStatus::not_positive_definite;
        }
        return;
    }
    __syncthreads();

    // Verify Hermiticity of A and B and copy scaled B into `l`.
    for (int item = lane; item < extent; item += blockDim.x) {
        const int transpose = (item % n) * n + item / n;
        const double2 ax = make_double2(a[item].x / a_scale, a[item].y / a_scale);
        const double2 az = make_double2(a[transpose].x / a_scale, -a[transpose].y / a_scale);
        const double2 bx = make_double2(b[item].x / b_scale, b[item].y / b_scale);
        const double2 bz = make_double2(b[transpose].x / b_scale, -b[transpose].y / b_scale);
        if (fmax(component_max(cuCsub(ax, az)), component_max(cuCsub(bx, bz))) > 64.0 * DBL_EPSILON) {
            atomicExch(&invalid, 1);
        }
        l[item] = scale(cuCadd(bx, bz), 0.5);
    }
    __syncthreads();
    if (invalid) {
        return;
    }

    // Step 0.5: Symmetric diagonal equilibration D_B = diag(1 / sqrt(B_jj / b_scale))
    // whenever B is diagonally positive on all nonzero columns and |D_B (B/b_scale) D_B| <= 2.
    // On stiff thin-film spectra (e.g. 1.7 nm CoFeB where exchange modes reach 10^6 GHz while
    // physical modes sit at 7 GHz), M_H = V^H H V can span 10^9 across columns; diagonal
    // equilibration reduces cond(B_hat) from ~10^9 to ~1 before Jacobi eigendecomposition so
    // low-frequency modes retain full FP64 accuracy instead of flooring at ~1e-5!
    if (lane == 0) {
        can_equilibrate = 1;
        for (int j = 0; j < n; ++j) {
            const double b_jj = l[j + j * n].x;
            double col_max = 0.0;
            for (int i = 0; i < n; ++i) {
                col_max = fmax(col_max, component_max(l[i + j * n]));
            }
            if (col_max == 0.0) {
                diag_scale[j] = 0.0;
            } else if (b_jj > 1.0e-14) {
                const double inv_s = 1.0 / sqrt(b_jj);
                if (isfinite(inv_s)) {
                    diag_scale[j] = inv_s;
                } else {
                    can_equilibrate = 0;
                    break;
                }
            } else if (allow_deflation && b_jj >= 0.0) {
                // Leave roundoff-tiny / Goldstone diagonals unscaled so Step 1
                // still deflates them cleanly instead of scaling roundoff to O(1).
                diag_scale[j] = 1.0;
            } else {
                can_equilibrate = 0;
                break;
            }
        }
    }
    __syncthreads();
    if (can_equilibrate) {
        for (int item = lane; item < extent; item += blockDim.x) {
            const int i = item % n;
            const int j = item / n;
            const double s_ij = diag_scale[i] * diag_scale[j];
            const double mag = hypot(l[item].x, l[item].y) * s_ij;
            if (!isfinite(mag) || mag > 2.0) {
                atomicExch(&can_equilibrate, 0);
            }
        }
        __syncthreads();
    }
    if (!can_equilibrate) {
        for (int j = lane; j < n; j += blockDim.x) {
            diag_scale[j] = 1.0;
        }
        __syncthreads();
    } else {
        for (int item = lane; item < extent; item += blockDim.x) {
            const int i = item % n;
            const int j = item / n;
            l[item] = scale(l[item], diag_scale[i] * diag_scale[j]);
        }
        __syncthreads();
    }

    // Compute relative scale a_rel_scale = max |D_B * sym(A / a_scale) * D_B| so Step 3 stays O(1).
    double a_rel_max = 0.0;
    for (int item = lane; item < extent; item += blockDim.x) {
        const int i = item % n;
        const int j = item / n;
        const double2 ap = make_double2(a[i + j * n].x / a_scale, a[i + j * n].y / a_scale);
        const double2 at = make_double2(a[j + i * n].x / a_scale, -a[j + i * n].y / a_scale);
        const double2 a_sym = scale(cuCadd(ap, at), 0.5 * diag_scale[i] * diag_scale[j]);
        if (!finite(a_sym)) {
            atomicExch(&invalid, 1);
        } else {
            a_rel_max = fmax(a_rel_max, component_max(a_sym));
        }
    }
    reduction_a[lane] = a_rel_max;
    __syncthreads();
    for (int step = block_size / 2; step > 0; step /= 2) {
        if (lane < step) {
            reduction_a[lane] = fmax(reduction_a[lane], reduction_a[lane + step]);
        }
        __syncthreads();
    }
    if (invalid) {
        return;
    }
    const double a_rel_scale = reduction_a[0] > 0.0 ? reduction_a[0] : 1.0;
    __syncthreads();

    // Step 1: Safe Hermitian eigendecomposition B_hat = U * Lambda * U^H.
    // Replaces raw unpivoted Cholesky to prevent subnormal pivot overflow and
    // enable clean Goldstone / soft-mode deflation.
    // Note: If B is genuinely indefinite (n_-(B_hat) > 0 by Sylvester's law),
    // non-uniform diagonal scaling rotates the negative eigenspace away from
    // B's original orthogonal complement; detect that immediately and re-solve
    // with uniform scaling so soft-mode deflation stays exact.
    if (lane == 0) {
        retry_unequilibrated = 0;
    }
    __syncthreads();
    if (!jacobi_hermitian_eigendecompose(n, l, vectors, cosine, sine, reduction_a, &rotated)) {
        if (lane == 0) {
            *status = ProjectedPencilStatus::iteration_limit;
        }
        return;
    }

    if (can_equilibrate && allow_deflation) {
        if (lane == 0) {
            double lam_min = DBL_MAX;
            double lam_max = 0.0;
            for (int j = 0; j < n; ++j) {
                const double lam = l[j + j * n].x;
                if (isfinite(lam)) {
                    if (lam < lam_min) {
                        lam_min = lam;
                    }
                    if (lam > lam_max) {
                        lam_max = lam;
                    }
                }
            }
            const double neg_gate = fmax(1.0e-12 * fmax(lam_max, 1.0), 1.0e-280);
            if (lam_min < -neg_gate) {
                retry_unequilibrated = 1;
            }
        }
        __syncthreads();
        if (retry_unequilibrated) {
            for (int j = lane; j < n; j += blockDim.x) {
                diag_scale[j] = 1.0;
            }
            for (int item = lane; item < extent; item += blockDim.x) {
                const int transpose = (item % n) * n + item / n;
                const double2 bx = make_double2(b[item].x / b_scale, b[item].y / b_scale);
                const double2 bz = make_double2(b[transpose].x / b_scale, -b[transpose].y / b_scale);
                l[item] = scale(cuCadd(bx, bz), 0.5);
            }
            __syncthreads();
            if (!jacobi_hermitian_eigendecompose(n, l, vectors, cosine, sine, reduction_a, &rotated)) {
                if (lane == 0) {
                    *status = ProjectedPencilStatus::iteration_limit;
                }
                return;
            }
        }
    }
    const double effective_a_rel_scale = retry_unequilibrated ? 1.0 : a_rel_scale;

    if (lane == 0) {
        double lambda_max = -DBL_MAX;
        double lambda_abs_max = 0.0;
        for (int j = 0; j < n; ++j) {
            const double lam = l[j + j * n].x;
            evals_b[j] = lam;
            if (!isfinite(lam)) {
                invalid = 1;
            }
            if (lam > lambda_max) {
                lambda_max = lam;
            }
            if (fabs(lam) > lambda_abs_max) {
                lambda_abs_max = fabs(lam);
            }
        }
        if (!invalid && lambda_max > 0.0 && isfinite(lambda_abs_max)) {
            // Strict mode requires every eigenvalue safely above subnormal/roundoff floor;
            // deflated mode keeps positive-energy subspace and drops zero/soft directions.
            const double floor_val = allow_deflation
                ? fmax(1.0e-12 * lambda_max, 1.0e-280)
                : fmax(1.0e-14 * lambda_abs_max, 1.0e-280);
            int rank = 0;
            for (int j = 0; j < n; ++j) {
                const double lam = evals_b[j];
                if (lam > floor_val) {
                    const double inv_sqrt = 1.0 / sqrt(lam);
                    if (isfinite(inv_sqrt)) {
                        active[rank++] = j;
                    }
                }
            }
            if (!allow_deflation && rank != n) {
                active_rank = 0;
            } else {
                active_rank = rank;
            }
        } else {
            active_rank = 0;
        }
    }
    __syncthreads();
    if (invalid) {
        return;
    }
    const int r = active_rank;
    if (r <= 0) {
        if (lane == 0) {
            *status = ProjectedPencilStatus::not_positive_definite;
        }
        return;
    }

    // Step 2: Form whitening matrix W = U_r * Lambda_r^{-1/2} (n x r, stride n) in `l`.
    for (int item = lane; item < n * r; item += blockDim.x) {
        const int i = item % n;
        const int k = item / n;
        const int src_col = active[k];
        const double inv_sqrt = 1.0 / sqrt(evals_b[src_col]);
        l[i + k * n] = scale(vectors[i + src_col * n], inv_sqrt);
    }
    __syncthreads();

    // Step 3: Form T = (D_B * sym(A / a_scale) * D_B / effective_a_rel_scale) * W (n x r, stride n) into `vectors`.
    const double inv_a_rel_scale = 1.0 / effective_a_rel_scale;
    for (int item = lane; item < n * r; item += blockDim.x) {
        const int i = item % n;
        const int k = item / n;
        const double d_i = diag_scale[i];
        double2 sum = make_double2(0.0, 0.0);
        for (int p = 0; p < n; ++p) {
            const double2 ap = make_double2(a[i + p * n].x / a_scale, a[i + p * n].y / a_scale);
            const double2 at = make_double2(a[p + i * n].x / a_scale, -a[p + i * n].y / a_scale);
            const double2 a_sym = scale(cuCadd(ap, at), 0.5 * d_i * diag_scale[p] * inv_a_rel_scale);
            sum = cuCadd(sum, cuCmul(a_sym, l[p + k * n]));
        }
        vectors[i + k * n] = sum;
    }
    __syncthreads();

    // Step 4: Form reduced Hermitian matrix M = W^H * T (r x r, stride r) into `m`.
    for (int item = lane; item < r * r; item += blockDim.x) {
        const int p = item % r;
        const int q = item / r;
        double2 sum = make_double2(0.0, 0.0);
        for (int i = 0; i < n; ++i) {
            sum = cuCadd(sum, cuCmul(cuConj(l[i + p * n]), vectors[i + q * n]));
        }
        m[p + q * r] = sum;
    }
    __syncthreads();

    // Step 5: Diagonalize M (r x r) = Z * diag(mu) * Z^H; Z stored in `vectors` (stride r).
    if (!jacobi_hermitian_eigendecompose(r, m, vectors, cosine, sine, reduction_a, &rotated)) {
        if (lane == 0) {
            *status = ProjectedPencilStatus::iteration_limit;
        }
        return;
    }

    // Step 6: Sort the r eigenvalues ascending and write output `values[0..n-1]`.
    if (lane == 0) {
        for (int j = 0; j < r; ++j) {
            int i = j;
            const double value = m[j * (r + 1)].x;
            while (i > 0 && value < m[order[i - 1] * (r + 1)].x) {
                order[i] = order[i - 1];
                --i;
            }
            order[i] = j;
        }
    }
    __syncthreads();
    for (int j = lane; j < n; j += blockDim.x) {
        if (j < r) {
            const double normalized = m[order[j] * (r + 1)].x;
            int a_exponent = 0, r_exponent = 0, b_exponent = 0;
            const double a_fraction = frexp(a_scale, &a_exponent);
            const double r_fraction = frexp(effective_a_rel_scale, &r_exponent);
            const double b_fraction = frexp(b_scale, &b_exponent);
            values[j] = scalbn(normalized * ((a_fraction * r_fraction) / b_fraction),
                               a_exponent + r_exponent - b_exponent);
            if (!isfinite(values[j])) {
                atomicExch(&invalid, 1);
            }
        } else {
            // Deflated directions carry zero inverse eigenvalue so callers skip them cleanly.
            values[j] = 0.0;
        }
    }
    __syncthreads();
    if (invalid) {
        return;
    }

    // Step 7: Back-transform eigenvectors X = (1 / sqrt(b_scale)) * D_B * W * Z_ordered into `m`,
    // then copy to `vectors`. Deflated columns [r..n-1] are zeroed.
    const double inv_sqrt_b_scale = 1.0 / sqrt(b_scale);
    for (int item = lane; item < extent; item += blockDim.x) {
        const int i = item % n;
        const int j = item / n;
        if (j < r) {
            const int src_col = order[j];
            double2 sum = make_double2(0.0, 0.0);
            for (int k = 0; k < r; ++k) {
                sum = cuCadd(sum, cuCmul(l[i + k * n], vectors[k + src_col * r]));
            }
            const double2 x_ij = scale(sum, diag_scale[i] * inv_sqrt_b_scale);
            m[item] = x_ij;
            if (!finite(x_ij)) {
                atomicExch(&invalid, 1);
            }
        } else {
            m[item] = make_double2(0.0, 0.0);
        }
    }
    __syncthreads();
    for (int item = lane; item < extent; item += blockDim.x) {
        vectors[item] = m[item];
    }
    __syncthreads();
    if (lane == 0 && !invalid) {
        *status = ProjectedPencilStatus::converged;
    }
}

// Spectral orthonormalizer for a k x k Hermitian PSD Gram matrix G = X_q^H X_q:
// computes T (k x k) such that (X_q T)^H (X_q T) = diag(1,...,1,0,...,0),
// cleanly deflating zero / linearly dependent columns to exact 0 without
// introducing non-orthogonal Householder complement vectors.
__global__ void gram_orthonormalize_kernel(
    int n,
    const double2 *gram,
    double2 *work,
    double2 *eigvecs,
    double2 *transform)
{
    extern __shared__ unsigned char smem[];
    const int players = n + (n & 1);
    const int half_players = players / 2;
    double2 *sine = reinterpret_cast<double2 *>(smem);
    double *cosine = reinterpret_cast<double *>(sine + half_players);
    double *evals = cosine + half_players;
    int *active = reinterpret_cast<int *>(evals + n);

    const int lane = threadIdx.x;
    const int extent = n * n;
    __shared__ double reduction[block_size];
    __shared__ int invalid;
    __shared__ int rotated;
    __shared__ int active_rank;

    if (lane == 0) {
        invalid = 0;
        active_rank = 0;
    }
    __syncthreads();

    double g_max = 0.0;
    for (int item = lane; item < extent; item += blockDim.x) {
        if (!finite(gram[item])) {
            atomicExch(&invalid, 1);
        }
        g_max = fmax(g_max, component_max(gram[item]));
    }
    reduction[lane] = g_max;
    __syncthreads();
    for (int step = block_size / 2; step > 0; step /= 2) {
        if (lane < step) {
            reduction[lane] = fmax(reduction[lane], reduction[lane + step]);
        }
        __syncthreads();
    }
    const double g_scale = reduction[0];
    if (invalid || !(g_scale > 0.0) || !isfinite(1.0 / sqrt(g_scale))) {
        for (int item = lane; item < extent; item += blockDim.x) {
            transform[item] = make_double2(0.0, 0.0);
        }
        return;
    }
    __syncthreads();

    for (int item = lane; item < extent; item += blockDim.x) {
        const int r = item % n;
        const int c = item / n;
        const int transpose = c + r * n;
        const double2 gx = make_double2(gram[item].x / g_scale, gram[item].y / g_scale);
        const double2 gz = make_double2(gram[transpose].x / g_scale, -gram[transpose].y / g_scale);
        double2 sym = scale(cuCadd(gx, gz), 0.5);
        if (r == c) {
            sym.y = 0.0;
        }
        work[item] = sym;
    }
    __syncthreads();

    (void)jacobi_hermitian_eigendecompose(n, work, eigvecs, cosine, sine, reduction, &rotated);

    if (lane == 0) {
        double lambda_max = 0.0;
        for (int j = 0; j < n; ++j) {
            const double lam = work[j + j * n].x;
            evals[j] = lam;
            if (isfinite(lam) && lam > lambda_max) {
                lambda_max = lam;
            }
        }
        // Deflate nearly collinear Gram directions (singular value < ~3.16e-6 * sigma_max)
        // to bound Poisson-constraint error amplification during block Krylov lift
        // without pruning tightly clustered high-frequency spin-wave branches.
        const double floor_val = fmax(1.0e-11 * lambda_max, 1.0e-280);
        int rank = 0;
        if (lambda_max > 0.0) {
            for (int j = 0; j < n; ++j) {
                const double lam = evals[j];
                if (isfinite(lam) && lam > floor_val) {
                    const double inv_s = 1.0 / sqrt(lam * g_scale);
                    if (isfinite(inv_s)) {
                        active[rank++] = j;
                    }
                }
            }
        }
        active_rank = rank;
    }
    __syncthreads();

    const int r = active_rank;
    for (int item = lane; item < extent; item += blockDim.x) {
        const int row = item % n;
        const int col = item / n;
        if (col < r) {
            const int src_col = active[col];
            const double inv_s = 1.0 / sqrt(evals[src_col] * g_scale);
            transform[item] = scale(eigvecs[row + src_col * n], inv_s);
        } else {
            transform[item] = make_double2(0.0, 0.0);
        }
    }
}

} // namespace projected_pencil_detail

inline cudaError_t launch_hermitian_gram_orthonormalizer(
    int n,
    const double2 *gram,
    double2 *work,
    double2 *eigvecs,
    double2 *transform,
    cudaStream_t stream)
{
    if (n < 1 || n > max_projected_pencil_dimension || !gram || !work || !eigvecs || !transform) {
        return cudaErrorInvalidValue;
    }
    const int players = n + (n & 1);
    const std::size_t half_players = static_cast<std::size_t>(players / 2);
    const std::size_t smem_bytes =
        half_players * (sizeof(double2) + sizeof(double)) +
        static_cast<std::size_t>(n) * (sizeof(double) + sizeof(int));
    projected_pencil_detail::gram_orthonormalize_kernel<<<
        1, projected_pencil_detail::block_size, smem_bytes, stream>>>(
        n, gram, work, eigvecs, transform);
    return cudaGetLastError();
}

// All pointers are distinct device allocations. The matrices use column-major
// storage. The caller owns buffers and the stream, and checks status on device.
// When allow_deflation is true, zero/subnormal/soft-negative eigenvalues of B
// are deflated safely instead of aborting the projected solve (R-2).
inline cudaError_t launch_projected_pencil(
    int n, const double2 *a, const double2 *b, double2 *work_a, double2 *work_b,
    double2 *vectors, double *values, ProjectedPencilStatus *status, cudaStream_t stream,
    bool allow_deflation = false)
{
    if (n < 1 || n > max_projected_pencil_dimension || !a || !b || !work_a || !work_b ||
        !vectors || !values || !status) {
        return cudaErrorInvalidValue;
    }
    const int players = n + (n & 1);
    const std::size_t half_players = static_cast<std::size_t>(players / 2);
    const std::size_t smem_bytes =
        half_players * (sizeof(double2) + sizeof(double)) +
        static_cast<std::size_t>(n) * (2u * sizeof(double) + 2u * sizeof(int));
    projected_pencil_detail::solve<<<1, projected_pencil_detail::block_size, smem_bytes, stream>>>(
        n, a, b, work_a, work_b, vectors, values, status, allow_deflation);
    return cudaGetLastError();
}

} // namespace fullmag::fem::frequency_domain::gpu
