#include "gpu/frequency_domain/magnon_polaron/magnon_polaron_gpu_ritz.hpp"

#if FULLMAG_HAS_MFEM_STACK && FULLMAG_HAS_CUDA_RUNTIME && defined(FULLMAG_FEM_CUDSS_ENABLED) && FULLMAG_FEM_CUDSS_ENABLED

#include <cublas_v2.h>
#include <cuda_runtime.h>
#include <cudss.h>
#include <cusparse.h>
#include <cusolverDn.h>

#include <algorithm>
#include <array>
#include <cmath>
#include <complex>
#include <cstdint>
#include <limits>
#include <random>
#include <string>
#include <vector>

extern "C" {
void zggev_(
    const char *jobvl,
    const char *jobvr,
    const int *n,
    cuDoubleComplex *a,
    const int *lda,
    cuDoubleComplex *b,
    const int *ldb,
    cuDoubleComplex *alpha,
    cuDoubleComplex *beta,
    cuDoubleComplex *vl,
    const int *ldvl,
    cuDoubleComplex *vr,
    const int *ldvr,
    cuDoubleComplex *work,
    const int *lwork,
    double *rwork,
    int *info);
}

namespace fullmag::fem::magnon_polaron::gpu {
namespace {

static_assert(sizeof(Complex) == sizeof(cuDoubleComplex), "Complex/cuDoubleComplex layout mismatch");
static_assert(sizeof(Complex) == sizeof(double2), "Complex/double2 layout mismatch");

template <typename T>
struct DevBuf {
    T *ptr = nullptr;
    size_t count = 0;

    ~DevBuf() { release(); }
    DevBuf() = default;
    DevBuf(const DevBuf &) = delete;
    DevBuf &operator=(const DevBuf &) = delete;

    void release() noexcept {
        if (ptr != nullptr) {
            cudaFree(ptr);
            ptr = nullptr;
            count = 0;
        }
    }

    bool alloc(size_t n) {
        release();
        if (n == 0u) return true;
        if (cudaMalloc(reinterpret_cast<void **>(&ptr), n * sizeof(T)) != cudaSuccess) {
            ptr = nullptr;
            return false;
        }
        count = n;
        return true;
    }

    bool upload(const T *src, size_t n, cudaStream_t stream) {
        if (!alloc(n)) return false;
        if (n == 0u) return true;
        return cudaMemcpyAsync(ptr, src, n * sizeof(T), cudaMemcpyHostToDevice, stream) == cudaSuccess;
    }

    bool download(T *dst, size_t n, cudaStream_t stream) const {
        if (n == 0u) return true;
        if (ptr == nullptr || n > count) return false;
        return cudaMemcpyAsync(dst, ptr, n * sizeof(T), cudaMemcpyDeviceToHost, stream) == cudaSuccess;
    }
};

struct DevCsrComplex {
    int n_rows = 0;
    int n_cols = 0;
    int nnz = 0;
    DevBuf<int> row_offsets;
    DevBuf<int> col_indices;
    DevBuf<cuDoubleComplex> values;
    cusparseSpMatDescr_t descr = nullptr;

    ~DevCsrComplex() { release(); }
    DevCsrComplex() = default;
    DevCsrComplex(const DevCsrComplex &) = delete;
    DevCsrComplex &operator=(const DevCsrComplex &) = delete;

    void release() noexcept {
        if (descr != nullptr) {
            cusparseDestroySpMat(descr);
            descr = nullptr;
        }
        values.release();
        col_indices.release();
        row_offsets.release();
        n_rows = n_cols = nnz = 0;
    }

    bool upload(const ComplexCsrMatrix &mat, cudaStream_t stream) {
        release();
        n_rows = mat.n_rows;
        n_cols = mat.n_cols;
        nnz = mat.nnz();
        if (n_rows == 0 || n_cols == 0) return true;
        if (!row_offsets.upload(mat.row_offsets.data(), mat.row_offsets.size(), stream)) return false;
        if (nnz > 0) {
            if (!col_indices.upload(mat.col_indices.data(), static_cast<size_t>(nnz), stream)) return false;
            if (!values.upload(reinterpret_cast<const cuDoubleComplex *>(mat.values.data()),
                               static_cast<size_t>(nnz), stream)) {
                return false;
            }
        } else {
            if (!col_indices.alloc(1)) return false;
            if (!values.alloc(1)) return false;
        }
        return cusparseCreateCsr(
                   &descr, n_rows, n_cols, nnz,
                   row_offsets.ptr, col_indices.ptr, values.ptr,
                   CUSPARSE_INDEX_32I, CUSPARSE_INDEX_32I,
                   CUSPARSE_INDEX_BASE_ZERO, CUDA_C_64F) == CUSPARSE_STATUS_SUCCESS;
    }
};

/// In-place GPU update of congruently scaled 3-block complex impedance CSR values
/// across a frequency sweep (04 §4.1.5):
///   Z_val[k] = L_val[k] + (i * w_scaled) * B1_val[k] - (w_scaled^2) * M2_val[k]
__global__ void update_complex_impedance_csr_kernel(
    int nnz,
    const cuDoubleComplex *__restrict__ d_L_val,
    const cuDoubleComplex *__restrict__ d_B1_val,
    const cuDoubleComplex *__restrict__ d_M2_val,
    double w_scaled,
    cuDoubleComplex *__restrict__ d_Z_val)
{
    const int k = blockIdx.x * blockDim.x + threadIdx.x;
    if (k >= nnz) return;
    const cuDoubleComplex l = d_L_val[k];
    const cuDoubleComplex b1 = d_B1_val[k];
    const cuDoubleComplex m2 = d_M2_val[k];
    const double w2 = w_scaled * w_scaled;
    // (i * w_scaled) * (b1.x + i*b1.y) = (-w_scaled * b1.y) + i*(w_scaled * b1.x)
    cuDoubleComplex out;
    out.x = l.x - w_scaled * b1.y - w2 * m2.x;
    out.y = l.y + w_scaled * b1.x - w2 * m2.y;
    d_Z_val[k] = out;
}

/// Form reduced 3-block RHS for algebraic Schur elimination of delta_v on GPU:
///   R_hat_q   = R_q
///   R_hat_phi = 0
///   R_hat_u   = R_u + mu * (M_uu_s * V_u) = R_u - i*mu * (i * M_uu_s * V_u)
///   where R = (i * B_tilde) * V has size n_full x b (col-major),
///   and R_hat has size n_aug x b (col-major).
__global__ void form_schur_3block_rhs_kernel(
    int n_q,
    int n_phi,
    int n_u,
    int n_full,
    int n_aug,
    int b_cols,
    double mu_shift,
    const cuDoubleComplex *__restrict__ d_R_full,
    cuDoubleComplex *__restrict__ d_R_hat)
{
    const int idx = blockIdx.x * blockDim.x + threadIdx.x;
    const int total = n_aug * b_cols;
    if (idx >= total) return;
    const int col = idx / n_aug;
    const int row = idx - col * n_aug;
    const int full_base = col * n_full;
    const int off_u = n_q + n_phi;

    if (row < n_q) {
        d_R_hat[idx] = d_R_full[full_base + row];
    } else if (row < off_u) {
        d_R_hat[idx] = make_cuDoubleComplex(0.0, 0.0);
    } else {
        const int u_i = row - off_u;
        const cuDoubleComplex ru = d_R_full[full_base + off_u + u_i];
        const cuDoubleComplex rv = d_R_full[full_base + off_u + n_u + u_i];
        // R_hat_u = R_u - (i * mu_shift) * R_v = (ru.x + mu*rv.y, ru.y - mu*rv.x)
        d_R_hat[idx] = make_cuDoubleComplex(
            ru.x + mu_shift * rv.y,
            ru.y - mu_shift * rv.x);
    }
}

/// Recover 4-block output W = [W_q; W_phi; W_u; W_v] from 3-block cuDSS solution W_3
/// and input V_u with ZERO inversion of M_uu:
///   W_v = i * mu_shift * W_u + i * V_u.
__global__ void recover_schur_4block_sol_kernel(
    int n_q,
    int n_phi,
    int n_u,
    int n_full,
    int n_aug,
    int b_cols,
    double mu_shift,
    const cuDoubleComplex *__restrict__ d_W3,
    const cuDoubleComplex *__restrict__ d_V_full,
    cuDoubleComplex *__restrict__ d_W_full)
{
    const int idx = blockIdx.x * blockDim.x + threadIdx.x;
    const int total = n_full * b_cols;
    if (idx >= total) return;
    const int col = idx / n_full;
    const int row = idx - col * n_full;
    const int aug_base = col * n_aug;
    const int full_base = col * n_full;
    const int off_u = n_q + n_phi;

    if (row < n_aug) {
        d_W_full[idx] = d_W3[aug_base + row];
    } else {
        const int u_i = row - n_aug;
        const cuDoubleComplex wu = d_W3[aug_base + off_u + u_i];
        const cuDoubleComplex vu = d_V_full[full_base + off_u + u_i];
        // i * (mu * wu + vu) = (-(mu*wu.y + vu.y), +(mu*wu.x + vu.x))
        d_W_full[idx] = make_cuDoubleComplex(
            -(mu_shift * wu.y + vu.y),
            +(mu_shift * wu.x + vu.x));
    }
}

/// Build union CSR pattern for Z_tilde(omega) = L + (i*w_s)*B1 - w_s^2 * M2,
/// extracting either lower triangle (lossless Hermitian) or full matrix (general damped).
struct UnionImpedanceCsr {
    int n = 0;
    bool lower_only = false;
    std::vector<int> row_offsets;
    std::vector<int> col_indices;
    std::vector<Complex> L_val;
    std::vector<Complex> B1_val;
    std::vector<Complex> M2_val;
};

UnionImpedanceCsr build_union_impedance_csr(const CoupledMagnonPolaronPencil &pencil, bool lower_only) {
    UnionImpedanceCsr out;
    const int n = pencil.n_aug();
    const int off_phi = pencil.n_q;
    const int off_p = pencil.n_q + pencil.n_phi;
    const int off_u = pencil.n_q + pencil.n_alg();
    out.n = n;
    out.lower_only = lower_only;

    struct Triplet {
        int r, c;
        Complex l, b1, m2;
    };
    std::vector<Triplet> entries;
    entries.reserve(static_cast<size_t>(
        pencil.A_qq_s.nnz() + pencil.B_qq_s.nnz() +
        pencil.D_qu_barnett_s.nnz() + pencil.D_uq_barnett_s.nnz() +
        pencil.A_qphi_s.nnz() + pencil.A_phiq_s.nnz() + pencil.P_phi_s.nnz() +
        pencil.A_uphi_s.nnz() + pencil.A_phiu_s.nnz() +
        pencil.C_pp_s.nnz() + pencil.B_pu_s.nnz() + pencil.B_up_s.nnz() +
        pencil.A_qu_s.nnz() + pencil.A_uq_s.nnz() +
        pencil.K_uu_s.nnz() + pencil.D_uu_s.nnz() + pencil.M_uu_s.nnz() + n));

    for (int i = 0; i < n; ++i) {
        entries.push_back({i, i, {0.0, 0.0}, {0.0, 0.0}, {0.0, 0.0}});
    }

    auto push_mat = [&](const ComplexCsrMatrix &m, int r_off, int c_off, int slot, double sign) {
        if (m.empty()) return;
        for (int r = 0; r < m.n_rows; ++r) {
            const int gr = r_off + r;
            for (int k = m.row_offsets[static_cast<size_t>(r)];
                 k < m.row_offsets[static_cast<size_t>(r + 1)]; ++k) {
                const int gc = c_off + m.col_indices[static_cast<size_t>(k)];
                if (lower_only && gc > gr) continue;
                const Complex v = sign * m.values[static_cast<size_t>(k)];
                if (slot == 0) entries.push_back({gr, gc, v, {0.0, 0.0}, {0.0, 0.0}});
                else if (slot == 1) entries.push_back({gr, gc, {0.0, 0.0}, v, {0.0, 0.0}});
                else entries.push_back({gr, gc, {0.0, 0.0}, {0.0, 0.0}, v});
            }
        }
    };

    // Z_tilde(w_s) = L + (i * w_s) * B1 - w_s^2 * M2
    // Row 1: A_qq_s - i*w_s * B_qq_s, A_qphi_s, A_qu_s + i*w_s * D_qu_barnett_s => B1_qq = -B_qq_s, B1_qu = +D_qu_barnett_s
    push_mat(pencil.A_qq_s, 0, 0, 0, +1.0);
    push_mat(pencil.B_qq_s, 0, 0, 1, -1.0);
    push_mat(pencil.A_qphi_s, 0, off_phi, 0, +1.0);
    push_mat(pencil.A_qu_s, 0, off_u, 0, +1.0);
    push_mat(pencil.D_qu_barnett_s, 0, off_u, 1, +1.0);

    // Row 2: A_phiq_s, P_phi_s, A_phiu_s
    push_mat(pencil.A_phiq_s, off_phi, 0, 0, +1.0);
    push_mat(pencil.P_phi_s, off_phi, off_phi, 0, +1.0);
    push_mat(pencil.A_phiu_s, off_phi, off_u, 0, +1.0);

    // Row 2b (Taylor-Hood pressure constraint): C_pp_s (< 0), B_pu_s
    if (pencil.n_p > 0) {
        push_mat(pencil.C_pp_s, off_p, off_p, 0, +1.0);
        push_mat(pencil.B_pu_s, off_p, off_u, 0, +1.0);
    }

    // Row 3: A_uq_s + i*w_s*D_uq_barnett_s, A_uphi_s, B_up_s, K_uu_s + i*w_s*D_uu_s - w_s^2*M_uu_s
    push_mat(pencil.A_uq_s, off_u, 0, 0, +1.0);
    push_mat(pencil.D_uq_barnett_s, off_u, 0, 1, +1.0);
    push_mat(pencil.A_uphi_s, off_u, off_phi, 0, +1.0);
    if (pencil.n_p > 0) {
        push_mat(pencil.B_up_s, off_u, off_p, 0, +1.0);
    }
    push_mat(pencil.K_uu_s, off_u, off_u, 0, +1.0);
    push_mat(pencil.D_uu_s, off_u, off_u, 1, +1.0);
    push_mat(pencil.M_uu_s, off_u, off_u, 2, +1.0);

    std::sort(entries.begin(), entries.end(), [](const Triplet &a, const Triplet &b) {
        return (a.r != b.r) ? (a.r < b.r) : (a.c < b.c);
    });

    out.row_offsets.assign(static_cast<size_t>(n + 1), 0);
    size_t i = 0;
    while (i < entries.size()) {
        const int r = entries[i].r;
        const int c = entries[i].c;
        Complex sl = entries[i].l, sb1 = entries[i].b1, sm2 = entries[i].m2;
        ++i;
        while (i < entries.size() && entries[i].r == r && entries[i].c == c) {
            sl += entries[i].l;
            sb1 += entries[i].b1;
            sm2 += entries[i].m2;
            ++i;
        }
        const bool keep = (r == c) || (std::abs(sl) > 0.0) || (std::abs(sb1) > 0.0) || (std::abs(sm2) > 0.0);
        if (keep) {
            out.col_indices.push_back(c);
            out.L_val.push_back(sl);
            out.B1_val.push_back(sb1);
            out.M2_val.push_back(sm2);
            ++out.row_offsets[static_cast<size_t>(r + 1)];
        }
    }
    for (int r = 0; r < n; ++r) {
        out.row_offsets[static_cast<size_t>(r + 1)] += out.row_offsets[static_cast<size_t>(r)];
    }
    return out;
}

/// Orthonormalize new block V (n x b, col-major) against existing Q (n x k_prev, col-major)
/// and within itself using 2-pass Classical Gram-Schmidt + column-wise MGS on GPU,
/// returning how many linearly independent columns were accepted into Q[:, k_prev..].
bool orthonormalize_block_gpu(
    cublasHandle_t cublas,
    cudaStream_t stream,
    int n,
    int k_prev,
    int b,
    cuDoubleComplex *d_Q,       // n x (k_prev + b)
    cuDoubleComplex *d_V,       // n x b (modified in-place and copied into d_Q + k_prev*n)
    cuDoubleComplex *d_C_scratch, // (k_prev + b) x b scratch
    int &out_accepted,
    std::string &error)
{
    const cuDoubleComplex one = make_cuDoubleComplex(1.0, 0.0);
    const cuDoubleComplex zero = make_cuDoubleComplex(0.0, 0.0);
    const cuDoubleComplex neg_one = make_cuDoubleComplex(-1.0, 0.0);

    // 2-pass block orthogonalization against d_Q[:, 0..k_prev-1]
    if (k_prev > 0) {
        for (int pass = 0; pass < 2; ++pass) {
            if (cublasZgemm(cublas, CUBLAS_OP_C, CUBLAS_OP_N,
                            k_prev, b, n,
                            &one, d_Q, n, d_V, n,
                            &zero, d_C_scratch, k_prev) != CUBLAS_STATUS_SUCCESS) {
                error = "orthonormalize_block_gpu: cublasZgemm Q^H V failed";
                return false;
            }
            if (cublasZgemm(cublas, CUBLAS_OP_N, CUBLAS_OP_N,
                            n, b, k_prev,
                            &neg_one, d_Q, n, d_C_scratch, k_prev,
                            &one, d_V, n) != CUBLAS_STATUS_SUCCESS) {
                error = "orthonormalize_block_gpu: cublasZgemm V -= Q C failed";
                return false;
            }
        }
    }

    // Column-by-column 2-pass MGS within block d_V and append non-degenerate columns to d_Q
    out_accepted = 0;
    for (int col = 0; col < b; ++col) {
        cuDoubleComplex *d_v = d_V + static_cast<size_t>(col) * static_cast<size_t>(n);
        for (int pass = 0; pass < 2; ++pass) {
            const int cur_cols = k_prev + out_accepted;
            if (cur_cols > 0) {
                if (cublasZgemv(cublas, CUBLAS_OP_C,
                                n, cur_cols, &one, d_Q, n, d_v, 1,
                                &zero, d_C_scratch, 1) != CUBLAS_STATUS_SUCCESS ||
                    cublasZgemv(cublas, CUBLAS_OP_N,
                                n, cur_cols, &neg_one, d_Q, n, d_C_scratch, 1,
                                &one, d_v, 1) != CUBLAS_STATUS_SUCCESS) {
                    error = "orthonormalize_block_gpu: cublasZgemv MGS failed";
                    return false;
                }
            }
        }
        double nrm = 0.0;
        if (cublasDznrm2(cublas, n, d_v, 1, &nrm) != CUBLAS_STATUS_SUCCESS) {
            error = "orthonormalize_block_gpu: cublasDznrm2 failed";
            return false;
        }
        if (!std::isfinite(nrm) || nrm < 1.0e-12) {
            continue;
        }
        const double inv_nrm = 1.0 / nrm;
        if (cublasZdscal(cublas, n, &inv_nrm, d_v, 1) != CUBLAS_STATUS_SUCCESS) {
            error = "orthonormalize_block_gpu: cublasZdscal failed";
            return false;
        }
        cuDoubleComplex *d_dst = d_Q + static_cast<size_t>(k_prev + out_accepted) * static_cast<size_t>(n);
        if (cudaMemcpyAsync(d_dst, d_v, static_cast<size_t>(n) * sizeof(cuDoubleComplex),
                            cudaMemcpyDeviceToDevice, stream) != cudaSuccess) {
            error = "orthonormalize_block_gpu: D2D copy into Q failed";
            return false;
        }
        ++out_accepted;
    }
    return true;
}

/// Deduplicate physical complex modes by frequency proximity + Modified Gram-Schmidt
/// subspace projection onto the frequency-matched cluster (exact for arbitrary degeneracy
/// multiplicity m = 1, 2, 3, ...: rotated linear combinations of an already-spanned 2D TA_x/TA_y
/// eigenspace have zero orthogonal complement and are rejected, while genuine orthogonal
/// degenerate partners are preserved!).
void deduplicate_physical_modes(
    std::vector<UnscaledModeCertification> &modes,
    double u_ref_m,
    double freq_rel_tol = 1.0e-5,
    double indep_sin_tol = 0.20)
{
    const double inv_u_ref = (u_ref_m > 0.0 && std::isfinite(u_ref_m)) ? (1.0 / u_ref_m) : 1.0;

    auto pack_scaled_unit = [&](const UnscaledModeCertification &m) -> std::vector<Complex> {
        std::vector<Complex> v;
        v.reserve(m.q.size() + m.u.size());
        double nrm2 = 0.0;
        for (const auto &c : m.q) {
            v.push_back(c);
            nrm2 += std::norm(c);
        }
        for (const auto &c : m.u) {
            const Complex cs = c * inv_u_ref;
            v.push_back(cs);
            nrm2 += std::norm(cs);
        }
        const double nrm = std::sqrt(nrm2);
        if (nrm > 0.0) {
            const double inv = 1.0 / nrm;
            for (auto &c : v) c *= inv;
        }
        return v;
    };

    std::vector<UnscaledModeCertification> unique;
    std::vector<std::vector<Complex>> unique_vecs;
    unique.reserve(modes.size());
    unique_vecs.reserve(modes.size());

    for (auto &cand : modes) {
        std::vector<Complex> w = pack_scaled_unit(cand);
        const size_t dim = w.size();
        // Collect already-kept vectors in the same frequency cluster and orthonormalize via MGS
        std::vector<std::vector<Complex>> basis;
        for (size_t k = 0; k < unique.size(); ++k) {
            const double w_scale = std::max({std::abs(cand.omega_rad_s), std::abs(unique[k].omega_rad_s), 1.0});
            if (std::abs(cand.omega_rad_s - unique[k].omega_rad_s) / w_scale > freq_rel_tol) {
                continue;
            }
            if (unique_vecs[k].size() != dim) continue;
            std::vector<Complex> b = unique_vecs[k];
            for (const auto &q : basis) {
                Complex ip{0.0, 0.0};
                for (size_t i = 0; i < dim; ++i) ip += std::conj(q[i]) * b[i];
                for (size_t i = 0; i < dim; ++i) b[i] -= ip * q[i];
            }
            double bn2 = 0.0;
            for (const auto &c : b) bn2 += std::norm(c);
            const double bn = std::sqrt(bn2);
            if (bn > 1.0e-10) {
                const double inv = 1.0 / bn;
                for (auto &c : b) c *= inv;
                basis.push_back(std::move(b));
            }
        }
        // Project candidate onto span(basis) and measure residual sine ||w_perp|| / ||w||
        if (!basis.empty()) {
            for (int pass = 0; pass < 2; ++pass) {
                for (const auto &q : basis) {
                    Complex ip{0.0, 0.0};
                    for (size_t i = 0; i < dim; ++i) ip += std::conj(q[i]) * w[i];
                    for (size_t i = 0; i < dim; ++i) w[i] -= ip * q[i];
                }
            }
            double rem2 = 0.0;
            for (const auto &c : w) rem2 += std::norm(c);
            if (std::sqrt(rem2) < indep_sin_tol) {
                continue; // Duplicate lying in already-spanned degenerate eigenspace!
            }
        }
        unique_vecs.push_back(pack_scaled_unit(cand));
        unique.push_back(std::move(cand));
    }
    modes = std::move(unique);
}

} // namespace

// ============================================================================
// 1. GPU Complex cuDSS Lossless Hermitian Sylvester Inertia (CUDSS_C_64F)
// ============================================================================

bool compute_lossless_sylvester_inertia_cudss(
    const CoupledMagnonPolaronPencil &pencil,
    double omega_rad_s,
    int &out_nu_neg_herm,
    int &out_npivots,
    std::string &error,
    double *out_eval_omega_rad_s, const ComplexCsrMatrix *static_test)
{
    error.clear();
    out_nu_neg_herm = 0;
    out_npivots = -1;
    if (out_eval_omega_rad_s != nullptr) {
        *out_eval_omega_rad_s = omega_rad_s;
    }

    if (!pencil.lossless) {
        error = "sylvester_inertia_forbidden_for_damped_pencil: cuDSS CUDSS_DATA_INERTIA requires "
                "lossless Hermitian pencil (alpha == 0 and D_uu == 0)";
        return false;
    }
    if (!std::isfinite(omega_rad_s) || (!static_test && omega_rad_s <= 0.0)) {
        error = "compute_lossless_sylvester_inertia_cudss: requires finite omega_rad_s > 0";
        return false;
    }

    const int n = pencil.n_aug();
    if (n <= 0) {
        error = "compute_lossless_sylvester_inertia_cudss: empty pencil";
        return false;
    }

    const double jitters[4] = {0.0, 1.0e-7, -1.3e-7, 3.7e-7};
    for (double jit : jitters) {
        if (static_test && jit != 0.0) break;
        const double w_eval = omega_rad_s * (1.0 + jit);
        const Complex sigma_tilde{0.0, w_eval / pencil.scales.omega_ref_rad_s};
        const auto shifted = static_test ? ComplexCsrMatrix{} : pencil.build_scaled_impedance_3block(sigma_tilde);
        const auto &z_full = static_test ? *static_test : shifted;
        if (z_full.hermitian_rel_error() > 1.0e-9) {
            error = "compute_lossless_sylvester_inertia_cudss: shifted impedance is not Hermitian";
            return false;
        }
        const ComplexCsrMatrix z_lower = z_full.extract_lower_triangle(true);

        cudaStream_t stream = nullptr;
        cudssHandle_t handle = nullptr;
        cudssConfig_t config = nullptr;
        cudssData_t data = nullptr;
        cudssMatrix_t matA = nullptr, matX = nullptr, matB = nullptr;
        DevBuf<int> d_row, d_col;
        DevBuf<cuDoubleComplex> d_val, d_x, d_b;

        auto cleanup = [&]() {
            if (stream != nullptr) cudaStreamSynchronize(stream);
            if (matB) cudssMatrixDestroy(matB);
            if (matX) cudssMatrixDestroy(matX);
            if (matA) cudssMatrixDestroy(matA);
            if (data) cudssDataDestroy(handle, data);
            if (config) cudssConfigDestroy(config);
            if (handle) cudssDestroy(handle);
            d_b.release();
            d_x.release();
            d_val.release();
            d_col.release();
            d_row.release();
            if (stream != nullptr) cudaStreamDestroy(stream);
        };

        if (cudaStreamCreateWithFlags(&stream, cudaStreamNonBlocking) != cudaSuccess ||
            cudssCreate(&handle) != CUDSS_STATUS_SUCCESS ||
            cudssSetStream(handle, stream) != CUDSS_STATUS_SUCCESS ||
            cudssConfigCreate(&config) != CUDSS_STATUS_SUCCESS ||
            cudssDataCreate(handle, &data) != CUDSS_STATUS_SUCCESS) {
            cleanup();
            error = "compute_lossless_sylvester_inertia_cudss: failed to initialize cuDSS";
            return false;
        }

        const int disabled = 0;
        cudssConfigSet(config, CUDSS_CONFIG_HYBRID_MEMORY_MODE, &disabled, sizeof(disabled));
        cudssConfigSet(config, CUDSS_CONFIG_HYBRID_EXECUTE_MODE, &disabled, sizeof(disabled));
        cudssConfigSet(config, CUDSS_CONFIG_IR_N_STEPS, &disabled, sizeof(disabled));

        if (!d_row.upload(z_lower.row_offsets.data(), z_lower.row_offsets.size(), stream) ||
            !d_col.upload(z_lower.col_indices.data(), z_lower.col_indices.size(), stream) ||
            !d_val.upload(reinterpret_cast<const cuDoubleComplex *>(z_lower.values.data()),
                          z_lower.values.size(), stream) ||
            !d_x.alloc(static_cast<size_t>(n)) ||
            !d_b.alloc(static_cast<size_t>(n))) {
            cleanup();
            error = "compute_lossless_sylvester_inertia_cudss: GPU allocation/upload failed";
            return false;
        }

        if (cudssMatrixCreateCsr(
                &matA, n, n, z_lower.nnz(),
                d_row.ptr, nullptr, d_col.ptr, d_val.ptr,
                CUDSS_R_32I, CUDSS_R_32I, CUDSS_C_64F,
                CUDSS_MTYPE_HERMITIAN, CUDSS_MVIEW_LOWER, CUDSS_BASE_ZERO) != CUDSS_STATUS_SUCCESS ||
            cudssMatrixCreateDn(&matX, n, 1, n, d_x.ptr, CUDSS_C_64F, CUDSS_LAYOUT_COL_MAJOR) != CUDSS_STATUS_SUCCESS ||
            cudssMatrixCreateDn(&matB, n, 1, n, d_b.ptr, CUDSS_C_64F, CUDSS_LAYOUT_COL_MAJOR) != CUDSS_STATUS_SUCCESS) {
            cleanup();
            error = "compute_lossless_sylvester_inertia_cudss: cuDSS matrix descriptor creation failed";
            return false;
        }

        if (cudssExecute(handle, CUDSS_PHASE_ANALYSIS, config, data, matA, matX, matB) != CUDSS_STATUS_SUCCESS ||
            cudssExecute(handle, CUDSS_PHASE_FACTORIZATION, config, data, matA, matX, matB) != CUDSS_STATUS_SUCCESS ||
            cudaStreamSynchronize(stream) != cudaSuccess) {
            cleanup();
            error = "compute_lossless_sylvester_inertia_cudss: cuDSS analysis/factorization failed";
            return false;
        }

        int info = -1;
        int32_t npivots = -1;
        std::array<int32_t, 2> inertia{{-1, -1}};
        size_t written = 0;
        const bool info_ok =
            cudssDataGet(handle, data, CUDSS_DATA_INFO, &info, sizeof(info), &written) == CUDSS_STATUS_SUCCESS &&
            info == 0;
        const bool piv_ok =
            cudssDataGet(handle, data, CUDSS_DATA_NPIVOTS, &npivots, sizeof(npivots), &written) == CUDSS_STATUS_SUCCESS;
        const bool inert_ok =
            cudssDataGet(handle, data, CUDSS_DATA_INERTIA, inertia.data(), sizeof(inertia), &written) == CUDSS_STATUS_SUCCESS;

        cleanup();

        if (info_ok && piv_ok && npivots == 0 && inert_ok &&
            inertia[0] >= 0 && inertia[1] >= 0 && (inertia[0] + inertia[1] == n)) {
            out_nu_neg_herm = static_cast<int>(inertia[1]);
            out_npivots = 0;
            if (out_eval_omega_rad_s != nullptr) {
                *out_eval_omega_rad_s = w_eval;
            }
            return true;
        }
    }

    error = "compute_lossless_sylvester_inertia_cudss: failed to obtain zero-pivot exact cuDSS inertia";
    return false;
}

// ============================================================================
// 2. GPU Complex cuDSS Driven Frequency Response Sweep (CUDSS_C_64F)
// ============================================================================

namespace {
bool read_cudss_pivot_count(cudssHandle_t handle, cudssData_t data, bool hermitian,
                            int32_t &count, std::string &error) {
    size_t written = 0;
    count = -1;
    int32_t count32 = -1;
    auto status = cudssDataGet(handle, data, CUDSS_DATA_NPIVOTS, &count32, sizeof(count32), &written);
    int64_t raw_count = -1;
    if (status == CUDSS_STATUS_SUCCESS) {
        if (written != sizeof(count32) || count32 < 0) {
            error = "cuDSS returned invalid int32 NPIVOTS diagnostic (written=" +
                    std::to_string(written) + ", count=" + std::to_string(count32) + ")";
            return false;
        }
        raw_count = static_cast<int64_t>(count32);
    } else if (status == CUDSS_STATUS_INVALID_VALUE) {
        int64_t count64 = -1;
        written = 0;
        status = cudssDataGet(handle, data, CUDSS_DATA_NPIVOTS, &count64, sizeof(count64), &written);
        if (status == CUDSS_STATUS_SUCCESS) {
            if (written != sizeof(count64) || count64 < 0) {
                error = "cuDSS returned invalid int64 NPIVOTS diagnostic (written=" +
                        std::to_string(written) + ", count=" + std::to_string(count64) + ")";
                return false;
            }
            raw_count = count64;
        }
    }
    if (status == CUDSS_STATUS_NOT_SUPPORTED && !hermitian) {
        count = -1;
        return true;
    }
    if (status != CUDSS_STATUS_SUCCESS || raw_count < 0) {
        error = "cuDSS failed to return a complete NPIVOTS diagnostic (status=" +
                std::to_string(static_cast<int>(status)) + ")";
        return false;
    }
    const int64_t max_i32 = static_cast<int64_t>(std::numeric_limits<int32_t>::max());
    count = static_cast<int32_t>(std::min(raw_count, max_i32));
    return true;
}

} // namespace

bool solve_magnon_polaron_driven_gpu_cudss(
    const CoupledMagnonPolaronPencil &pencil,
    const std::vector<double> &frequencies_hz,
    const std::vector<Complex> &f_q_drive,
    const std::vector<Complex> &f_u_drive,
    double residual_tol,
    MagnonPolaronDrivenResult &out_result,
    std::string &error, double *out_susceptibility,
    const std::vector<Complex> *f_phi_drive_opt)
{
    error.clear();
    out_result = MagnonPolaronDrivenResult{};
    out_result.solver_family = "cudss_complex_c64f";

    const int n = pencil.n_aug();
    if (n <= 0 || frequencies_hz.empty()) {
        error = "solve_magnon_polaron_driven_gpu_cudss: empty pencil or frequency list";
        return false;
    }

    const bool use_hermitian = pencil.lossless;
    const UnionImpedanceCsr ucsr = build_union_impedance_csr(pencil, use_hermitian);
    const int nnz = static_cast<int>(ucsr.col_indices.size());

    const int columns = out_susceptibility ? 4 : 1;
    auto h_rhs = scaled_driven_rhs_columns(pencil, f_q_drive, f_u_drive, out_susceptibility != nullptr, f_phi_drive_opt);

    cudaStream_t stream = nullptr;
    cudssHandle_t handle = nullptr;
    cudssConfig_t config = nullptr;
    cudssData_t data = nullptr;
    cudssMatrix_t matA = nullptr, matX = nullptr, matB = nullptr;
    DevBuf<int> d_row, d_col;
    DevBuf<cuDoubleComplex> d_L, d_B1, d_M2, d_Z, d_rhs, d_sol;

    auto cleanup = [&]() {
        if (stream != nullptr) cudaStreamSynchronize(stream);
        if (matB) cudssMatrixDestroy(matB);
        if (matX) cudssMatrixDestroy(matX);
        if (matA) cudssMatrixDestroy(matA);
        if (data) cudssDataDestroy(handle, data);
        if (config) cudssConfigDestroy(config);
        if (handle) cudssDestroy(handle);
        d_sol.release();
        d_rhs.release();
        d_Z.release();
        d_M2.release();
        d_B1.release();
        d_L.release();
        d_col.release();
        d_row.release();
        if (stream != nullptr) cudaStreamDestroy(stream);
    };

    if (cudaStreamCreateWithFlags(&stream, cudaStreamNonBlocking) != cudaSuccess ||
        cudssCreate(&handle) != CUDSS_STATUS_SUCCESS ||
        cudssSetStream(handle, stream) != CUDSS_STATUS_SUCCESS ||
        cudssConfigCreate(&config) != CUDSS_STATUS_SUCCESS ||
        cudssDataCreate(handle, &data) != CUDSS_STATUS_SUCCESS) {
        cleanup();
        error = "solve_magnon_polaron_driven_gpu_cudss: cuDSS initialization failed";
        return false;
    }

    const int disabled = 0;
    cudssConfigSet(config, CUDSS_CONFIG_HYBRID_MEMORY_MODE, &disabled, sizeof(disabled));
    cudssConfigSet(config, CUDSS_CONFIG_HYBRID_EXECUTE_MODE, &disabled, sizeof(disabled));

    if (!d_row.upload(ucsr.row_offsets.data(), ucsr.row_offsets.size(), stream) ||
        !d_col.upload(ucsr.col_indices.data(), ucsr.col_indices.size(), stream) ||
        !d_L.upload(reinterpret_cast<const cuDoubleComplex *>(ucsr.L_val.data()), static_cast<size_t>(nnz), stream) ||
        !d_B1.upload(reinterpret_cast<const cuDoubleComplex *>(ucsr.B1_val.data()), static_cast<size_t>(nnz), stream) ||
        !d_M2.upload(reinterpret_cast<const cuDoubleComplex *>(ucsr.M2_val.data()), static_cast<size_t>(nnz), stream) ||
        !d_Z.alloc(static_cast<size_t>(nnz)) ||
        !d_rhs.upload(reinterpret_cast<const cuDoubleComplex *>(h_rhs.data()), h_rhs.size(), stream) ||
        !d_sol.alloc(h_rhs.size())) {
        cleanup();
        error = "solve_magnon_polaron_driven_gpu_cudss: GPU buffer upload failed";
        return false;
    }

    const cudssMatrixType_t mtype = use_hermitian ? CUDSS_MTYPE_HERMITIAN : CUDSS_MTYPE_GENERAL;
    const cudssMatrixViewType_t mview = use_hermitian ? CUDSS_MVIEW_LOWER : CUDSS_MVIEW_FULL;

    if (cudssMatrixCreateCsr(
            &matA, n, n, nnz,
            d_row.ptr, nullptr, d_col.ptr, d_Z.ptr,
            CUDSS_R_32I, CUDSS_R_32I, CUDSS_C_64F,
            mtype, mview, CUDSS_BASE_ZERO) != CUDSS_STATUS_SUCCESS ||
        cudssMatrixCreateDn(&matX, n, columns, n, d_sol.ptr, CUDSS_C_64F, CUDSS_LAYOUT_COL_MAJOR) != CUDSS_STATUS_SUCCESS ||
        cudssMatrixCreateDn(&matB, n, columns, n, d_rhs.ptr, CUDSS_C_64F, CUDSS_LAYOUT_COL_MAJOR) != CUDSS_STATUS_SUCCESS) {
        cleanup();
        error = "solve_magnon_polaron_driven_gpu_cudss: cuDSS matrix descriptor creation failed";
        return false;
    }

    // Initialize d_Z at first frequency and perform symbolic CUDSS_PHASE_ANALYSIS ONCE!
    const int threads = 256;
    const int blocks = (nnz + threads - 1) / threads;
    {
        const double w0_s = (kTwoPi * frequencies_hz[0]) / pencil.scales.omega_ref_rad_s;
        update_complex_impedance_csr_kernel<<<blocks, threads, 0, stream>>>(
            nnz, d_L.ptr, d_B1.ptr, d_M2.ptr, w0_s, d_Z.ptr);
        const cudaError_t kerr0 = cudaGetLastError();
        if (kerr0 != cudaSuccess) {
            cleanup();
            error = std::string("solve_magnon_polaron_driven_gpu_cudss: initial CSR kernel launch failed: ") +
                    cudaGetErrorString(kerr0);
            return false;
        }
        if (cudssExecute(handle, CUDSS_PHASE_ANALYSIS, config, data, matA, matX, matB) != CUDSS_STATUS_SUCCESS) {
            cleanup();
            error = "solve_magnon_polaron_driven_gpu_cudss: CUDSS_PHASE_ANALYSIS failed";
            return false;
        }
    }

    out_result.points.reserve(frequencies_hz.size());
    std::vector<Complex> h_sol(h_rhs.size());
    int max_npivots = 0;

    for (size_t fi = 0; fi < frequencies_hz.size(); ++fi) {
        const double f_hz = frequencies_hz[fi];
        if (!std::isfinite(f_hz) || f_hz <= 0.0) {
            cleanup();
            error = "solve_magnon_polaron_driven_gpu_cudss: non-positive frequency";
            return false;
        }
        const double omega = kTwoPi * f_hz;
        const double w_s = omega / pencil.scales.omega_ref_rad_s;

        // 1. Update CSR entries in-place on GPU (reusing symbolic analysis!)
        update_complex_impedance_csr_kernel<<<blocks, threads, 0, stream>>>(
            nnz, d_L.ptr, d_B1.ptr, d_M2.ptr, w_s, d_Z.ptr);
        const cudaError_t kerr = cudaGetLastError();
        if (kerr != cudaSuccess) {
            cleanup();
            error = std::string("solve_magnon_polaron_driven_gpu_cudss: CSR update kernel launch failed: ") +
                    cudaGetErrorString(kerr);
            return false;
        }

        // 2. FULL CUDSS_PHASE_FACTORIZATION + CUDSS_PHASE_SOLVE (04 §4.1.5)
        if (cudssExecute(handle, CUDSS_PHASE_FACTORIZATION, config, data, matA, matX, matB) != CUDSS_STATUS_SUCCESS ||
            cudssExecute(handle, CUDSS_PHASE_SOLVE, config, data, matA, matX, matB) != CUDSS_STATUS_SUCCESS) {
            cleanup();
            error = "solve_magnon_polaron_driven_gpu_cudss: cuDSS factorization/solve failed at f=" +
                    std::to_string(f_hz);
            return false;
        }

        if (!d_sol.download(reinterpret_cast<cuDoubleComplex *>(h_sol.data()), h_sol.size(), stream) ||
            cudaStreamSynchronize(stream) != cudaSuccess) {
            cleanup();
            error = "solve_magnon_polaron_driven_gpu_cudss: stream sync / D2H download failed";
            return false;
        }

        int info = 0;
        size_t written = 0;
        if (cudssDataGet(handle, data, CUDSS_DATA_INFO, &info, sizeof(info), &written) != CUDSS_STATUS_SUCCESS ||
            info != 0) {
            cleanup();
            error = "solve_magnon_polaron_driven_gpu_cudss: CUDSS_DATA_INFO=" + std::to_string(info);
            return false;
        }
        int32_t pivots = -1;
        if (!read_cudss_pivot_count(handle, data, use_hermitian, pivots, error)) {
            cleanup();
            return false;
        }
        if (use_hermitian && pivots != 0) {
            cleanup();
            error = "Hermitian cuDSS factorization perturbed pivots at f=" + std::to_string(f_hz);
            return false;
        }
        if (pivots < 0) max_npivots = -1;
        else if (max_npivots >= 0) max_npivots = std::max(max_npivots, static_cast<int>(pivots));

        UnscaledDrivenResponsePoint pt;
        for (int column = 0; column < columns; ++column) {
            if (!certify_driven_column(pencil, omega, h_sol.data() + size_t(column) * n, column,
                                       f_q_drive, f_u_drive, residual_tol,
                                       out_susceptibility ? out_susceptibility + 22 * fi : nullptr, pt, error,
                                       f_phi_drive_opt)) {
                cleanup();
                return false;
            }
        }
        out_result.max_block_residual = std::max(out_result.max_block_residual, pt.max_block_residual);
        out_result.points.push_back(std::move(pt));
    }

    cleanup();
    out_result.cudss_npivots = max_npivots;
    out_result.ok = true;
    return true;
}

// ============================================================================
// 3. GPU Complex cuDSS Shift-and-Invert Block-Ritz Eigensolver
// ============================================================================

namespace {

bool solve_magnon_polaron_gpu_block_ritz_single_shift(
    const CoupledMagnonPolaronPencil &pencil,
    double w_target,
    int req_modes,
    int convergence_target,
    bool filter_window,
    double omega_min_rad_s,
    double omega_max_rad_s,
    double modal_residual_tol,
    std::vector<UnscaledModeCertification> &out_modes,
    int &out_npivots,
    std::string &error)
{
    error.clear();
    out_modes.clear();
    out_npivots = 0;

    const int n_aug = pencil.n_aug();
    const int n_full = pencil.n_full();
    if (n_aug <= 0 || n_full <= 0) {
        error = "solve_magnon_polaron_gpu_block_ritz: empty pencil";
        return false;
    }

    const double w_ref = pencil.scales.omega_ref_rad_s;
    if (!std::isfinite(w_target) || w_target <= 0.0) {
        w_target = w_ref;
    }

    // Apply tiny shift jitter if target sits right on an exact analytical crossing (e.g., 5.000000 GHz dark mode!)
    const double shift_jitters[4] = {1.37e-5, -2.11e-5, 5.73e-5, -9.17e-5};
    double mu_shift = (w_target * (1.0 + shift_jitters[0])) / w_ref;

    const int req_use = std::max(1, req_modes);
    const int block_size = std::min(std::max(req_use + 4, 8), std::min(n_full, 24));
    const int krylov_steps = std::max(3, std::min(8, (std::min(n_full, 128) + block_size - 1) / block_size));
    const int max_subspace = std::min(n_full, block_size * krylov_steps);

    ComplexCsrMatrix L_tilde, iB_tilde;
    pencil.build_scaled_4block_L_and_iB(L_tilde, iB_tilde);

    const bool use_hermitian = pencil.lossless;
    const cudssMatrixType_t mtype = use_hermitian ? CUDSS_MTYPE_HERMITIAN : CUDSS_MTYPE_GENERAL;
    const cudssMatrixViewType_t mview = use_hermitian ? CUDSS_MVIEW_LOWER : CUDSS_MVIEW_FULL;

    cudaStream_t stream = nullptr;
    cublasHandle_t cublas = nullptr;
    cusparseHandle_t cusparse = nullptr;
    cudssHandle_t cudss = nullptr;
    cudssConfig_t cudss_cfg = nullptr;
    cudssData_t cudss_data = nullptr;
    cudssMatrix_t matA = nullptr, matX = nullptr, matB = nullptr;

    DevBuf<int> d_z_row, d_z_col;
    DevBuf<cuDoubleComplex> d_z_val;
    DevCsrComplex d_L, d_iB;
    DevBuf<cuDoubleComplex> d_Q, d_V, d_R_full, d_R_hat, d_W3, d_W_full;
    DevBuf<cuDoubleComplex> d_LQ, d_iBQ, d_HL, d_HiB, d_C_scratch;
    DevBuf<uint8_t> d_spmm_buf;

    auto cleanup = [&]() {
        if (stream != nullptr) cudaStreamSynchronize(stream);
        if (matB) cudssMatrixDestroy(matB);
        if (matX) cudssMatrixDestroy(matX);
        if (matA) cudssMatrixDestroy(matA);
        if (cudss_data) cudssDataDestroy(cudss, cudss_data);
        if (cudss_cfg) cudssConfigDestroy(cudss_cfg);
        if (cudss) cudssDestroy(cudss);
        d_spmm_buf.release();
        d_C_scratch.release();
        d_HiB.release();
        d_HL.release();
        d_iBQ.release();
        d_LQ.release();
        d_W_full.release();
        d_W3.release();
        d_R_hat.release();
        d_R_full.release();
        d_V.release();
        d_Q.release();
        d_iB.release();
        d_L.release();
        d_z_val.release();
        d_z_col.release();
        d_z_row.release();
        if (cusparse) cusparseDestroy(cusparse);
        if (cublas) cublasDestroy(cublas);
        if (stream) cudaStreamDestroy(stream);
    };

    if (cudaStreamCreateWithFlags(&stream, cudaStreamNonBlocking) != cudaSuccess ||
        cublasCreate(&cublas) != CUBLAS_STATUS_SUCCESS ||
        cublasSetStream(cublas, stream) != CUBLAS_STATUS_SUCCESS ||
        cusparseCreate(&cusparse) != CUSPARSE_STATUS_SUCCESS ||
        cusparseSetStream(cusparse, stream) != CUSPARSE_STATUS_SUCCESS ||
        cudssCreate(&cudss) != CUDSS_STATUS_SUCCESS ||
        cudssSetStream(cudss, stream) != CUDSS_STATUS_SUCCESS ||
        cudssConfigCreate(&cudss_cfg) != CUDSS_STATUS_SUCCESS ||
        cudssDataCreate(cudss, &cudss_data) != CUDSS_STATUS_SUCCESS) {
        cleanup();
        error = "solve_magnon_polaron_gpu_block_ritz: CUDA/cuBLAS/cuSPARSE/cuDSS init failed";
        return false;
    }
    const int disabled = 0;
    cudssConfigSet(cudss_cfg, CUDSS_CONFIG_HYBRID_MEMORY_MODE, &disabled, sizeof(disabled));
    cudssConfigSet(cudss_cfg, CUDSS_CONFIG_HYBRID_EXECUTE_MODE, &disabled, sizeof(disabled));

    // Factorize Z_tilde(i * mu_shift) with zero perturbed pivots (try small shift jitters if on pole)
    bool factor_ok = false;
    int32_t observed_npivots = 0;
    for (double jit : shift_jitters) {
        mu_shift = (w_target * (1.0 + jit)) / w_ref;
        const ComplexCsrMatrix z_full = pencil.build_scaled_impedance_3block({0.0, mu_shift});
        const ComplexCsrMatrix z_mat = use_hermitian ? z_full.extract_lower_triangle(true) : z_full;

        if (matB) { cudssMatrixDestroy(matB); matB = nullptr; }
        if (matX) { cudssMatrixDestroy(matX); matX = nullptr; }
        if (matA) { cudssMatrixDestroy(matA); matA = nullptr; }
        if (cudss_data) { cudssDataDestroy(cudss, cudss_data); cudss_data = nullptr; }
        if (cudssDataCreate(cudss, &cudss_data) != CUDSS_STATUS_SUCCESS) {
            cleanup();
            error = "solve_magnon_polaron_gpu_block_ritz: cudssDataCreate failed";
            return false;
        }

        if (!d_z_row.upload(z_mat.row_offsets.data(), z_mat.row_offsets.size(), stream) ||
            !d_z_col.upload(z_mat.col_indices.data(), z_mat.col_indices.size(), stream) ||
            !d_z_val.upload(reinterpret_cast<const cuDoubleComplex *>(z_mat.values.data()),
                            z_mat.values.size(), stream) ||
            !d_R_hat.alloc(static_cast<size_t>(n_aug) * static_cast<size_t>(block_size)) ||
            !d_W3.alloc(static_cast<size_t>(n_aug) * static_cast<size_t>(block_size))) {
            cleanup();
            error = "solve_magnon_polaron_gpu_block_ritz: GPU factor upload failed";
            return false;
        }

        if (cudssMatrixCreateCsr(
                &matA, n_aug, n_aug, z_mat.nnz(),
                d_z_row.ptr, nullptr, d_z_col.ptr, d_z_val.ptr,
                CUDSS_R_32I, CUDSS_R_32I, CUDSS_C_64F,
                mtype, mview, CUDSS_BASE_ZERO) != CUDSS_STATUS_SUCCESS ||
            cudssMatrixCreateDn(&matX, n_aug, block_size, n_aug, d_W3.ptr,
                                CUDSS_C_64F, CUDSS_LAYOUT_COL_MAJOR) != CUDSS_STATUS_SUCCESS ||
            cudssMatrixCreateDn(&matB, n_aug, block_size, n_aug, d_R_hat.ptr,
                                CUDSS_C_64F, CUDSS_LAYOUT_COL_MAJOR) != CUDSS_STATUS_SUCCESS) {
            cleanup();
            error = "solve_magnon_polaron_gpu_block_ritz: cuDSS descriptor creation failed";
            return false;
        }

        if (cudssExecute(cudss, CUDSS_PHASE_ANALYSIS, cudss_cfg, cudss_data, matA, matX, matB) == CUDSS_STATUS_SUCCESS &&
            cudssExecute(cudss, CUDSS_PHASE_FACTORIZATION, cudss_cfg, cudss_data, matA, matX, matB) == CUDSS_STATUS_SUCCESS &&
            cudaStreamSynchronize(stream) == cudaSuccess) {
            int info = -1;
            size_t written = 0;
            const bool info_ok =
                cudssDataGet(cudss, cudss_data, CUDSS_DATA_INFO, &info, sizeof(info), &written) == CUDSS_STATUS_SUCCESS &&
                info == 0;
            if (info_ok && !read_cudss_pivot_count(cudss, cudss_data, use_hermitian, observed_npivots, error)) {
                cleanup();
                return false;
            }
            if (info_ok && (!use_hermitian || observed_npivots == 0)) {
                factor_ok = true;
                break;
            }
        }
    }
    if (!factor_ok) {
        cleanup();
        error = "solve_magnon_polaron_gpu_block_ritz: cuDSS shift factorization failed";
        return false;
    }

    // Upload 4-block sparse matrices L_tilde and i*B_tilde to GPU for device SpMM + Ritz projection
    if (!d_L.upload(L_tilde, stream) || !d_iB.upload(iB_tilde, stream) ||
        !d_Q.alloc(static_cast<size_t>(n_full) * static_cast<size_t>(max_subspace + block_size)) ||
        !d_V.alloc(static_cast<size_t>(n_full) * static_cast<size_t>(block_size)) ||
        !d_R_full.alloc(static_cast<size_t>(n_full) * static_cast<size_t>(block_size)) ||
        !d_W_full.alloc(static_cast<size_t>(n_full) * static_cast<size_t>(block_size)) ||
        !d_LQ.alloc(static_cast<size_t>(n_full) * static_cast<size_t>(max_subspace)) ||
        !d_iBQ.alloc(static_cast<size_t>(n_full) * static_cast<size_t>(max_subspace)) ||
        !d_HL.alloc(static_cast<size_t>(max_subspace) * static_cast<size_t>(max_subspace)) ||
        !d_HiB.alloc(static_cast<size_t>(max_subspace) * static_cast<size_t>(max_subspace)) ||
        !d_C_scratch.alloc(static_cast<size_t>(max_subspace + block_size) * static_cast<size_t>(block_size))) {
        cleanup();
        error = "solve_magnon_polaron_gpu_block_ritz: GPU Krylov workspace allocation failed";
        return false;
    }

    auto spmm_device = [&](const DevCsrComplex &A, const cuDoubleComplex *d_X, cuDoubleComplex *d_Y, int cols) -> bool {
        cusparseDnMatDescr_t matX_dn = nullptr, matY_dn = nullptr;
        const cuDoubleComplex alpha = make_cuDoubleComplex(1.0, 0.0);
        const cuDoubleComplex beta = make_cuDoubleComplex(0.0, 0.0);
        if (cusparseCreateDnMat(&matX_dn, n_full, cols, n_full, const_cast<cuDoubleComplex *>(d_X),
                                CUDA_C_64F, CUSPARSE_ORDER_COL) != CUSPARSE_STATUS_SUCCESS ||
            cusparseCreateDnMat(&matY_dn, n_full, cols, n_full, d_Y,
                                CUDA_C_64F, CUSPARSE_ORDER_COL) != CUSPARSE_STATUS_SUCCESS) {
            if (matX_dn) cusparseDestroyDnMat(matX_dn);
            if (matY_dn) cusparseDestroyDnMat(matY_dn);
            return false;
        }
        size_t buf_bytes = 0;
        bool ok = cusparseSpMM_bufferSize(
                      cusparse, CUSPARSE_OPERATION_NON_TRANSPOSE, CUSPARSE_OPERATION_NON_TRANSPOSE,
                      &alpha, A.descr, matX_dn, &beta, matY_dn, CUDA_C_64F,
                      CUSPARSE_SPMM_ALG_DEFAULT, &buf_bytes) == CUSPARSE_STATUS_SUCCESS;
        if (ok && buf_bytes > d_spmm_buf.count) {
            ok = d_spmm_buf.alloc(std::max<size_t>(buf_bytes, 1024u));
        }
        if (ok) {
            ok = cusparseSpMM(
                     cusparse, CUSPARSE_OPERATION_NON_TRANSPOSE, CUSPARSE_OPERATION_NON_TRANSPOSE,
                     &alpha, A.descr, matX_dn, &beta, matY_dn, CUDA_C_64F,
                     CUSPARSE_SPMM_ALG_DEFAULT, d_spmm_buf.ptr) == CUSPARSE_STATUS_SUCCESS;
        }
        cusparseDestroyDnMat(matX_dn);
        cusparseDestroyDnMat(matY_dn);
        return ok;
    };

    // Deterministic rich complex starting block V0 (n_full x block_size)
    std::vector<Complex> h_V0(static_cast<size_t>(n_full) * static_cast<size_t>(block_size));
    std::mt19937_64 rng(0x5A13BEEF20261126ull);
    std::normal_distribution<double> dist(0.0, 1.0);
    for (auto &v : h_V0) {
        v = Complex(dist(rng), dist(rng));
    }
    if (!d_V.upload(reinterpret_cast<const cuDoubleComplex *>(h_V0.data()), h_V0.size(), stream)) {
        cleanup();
        error = "solve_magnon_polaron_gpu_block_ritz: initial V0 upload failed";
        return false;
    }

    const int threads = 256;
    const int blocks_aug = (n_aug * block_size + threads - 1) / threads;
    const int blocks_full = (n_full * block_size + threads - 1) / threads;
    const cuDoubleComplex one = make_cuDoubleComplex(1.0, 0.0);
    const cuDoubleComplex zero = make_cuDoubleComplex(0.0, 0.0);

    std::vector<UnscaledModeCertification> best_modes;
    const int max_restarts = 6;

    for (int restart = 0; restart < max_restarts; ++restart) {
        int s = 0;
        int accepted = 0;
        // Apply 1 initial shift-invert step so V enters the physical range of B (deflating phi & p algebraic nullspace!)
        if (!spmm_device(d_iB, d_V.ptr, d_R_full.ptr, block_size)) {
            cleanup();
            error = "solve_magnon_polaron_gpu_block_ritz: initial iB SpMM failed";
            return false;
        }
        form_schur_3block_rhs_kernel<<<blocks_aug, threads, 0, stream>>>(
            pencil.n_q, pencil.n_alg(), pencil.n_u, n_full, n_aug, block_size,
            mu_shift, d_R_full.ptr, d_R_hat.ptr);
        if (cudaGetLastError() != cudaSuccess) {
            cleanup();
            error = "solve_magnon_polaron_gpu_block_ritz: initial form_schur_3block_rhs_kernel launch failed";
            return false;
        }
        if (cudssExecute(cudss, CUDSS_PHASE_SOLVE, cudss_cfg, cudss_data, matA, matX, matB) != CUDSS_STATUS_SUCCESS) {
            cleanup();
            error = "solve_magnon_polaron_gpu_block_ritz: cuDSS block solve failed";
            return false;
        }
        recover_schur_4block_sol_kernel<<<blocks_full, threads, 0, stream>>>(
            pencil.n_q, pencil.n_alg(), pencil.n_u, n_full, n_aug, block_size,
            mu_shift, d_W3.ptr, d_V.ptr, d_W_full.ptr);
        if (cudaGetLastError() != cudaSuccess) {
            cleanup();
            error = "solve_magnon_polaron_gpu_block_ritz: initial recover_schur_4block_sol_kernel launch failed";
            return false;
        }
        if (cudaMemcpyAsync(d_V.ptr, d_W_full.ptr,
                            static_cast<size_t>(n_full) * static_cast<size_t>(block_size) * sizeof(cuDoubleComplex),
                            cudaMemcpyDeviceToDevice, stream) != cudaSuccess) {
            cleanup();
            error = "solve_magnon_polaron_gpu_block_ritz: D2D V copy failed";
            return false;
        }
        if (!orthonormalize_block_gpu(cublas, stream, n_full, 0, block_size,
                                      d_Q.ptr, d_V.ptr, d_C_scratch.ptr, accepted, error)) {
            cleanup();
            return false;
        }
        s = accepted;

        // Build Shift-and-Invert Block-Krylov basis Q = [Q_0, Q_1, ..., Q_{m-1}] on GPU
        for (int step = 1; step < krylov_steps && s + block_size <= max_subspace; ++step) {
            const cuDoubleComplex *d_prev = d_Q.ptr + static_cast<size_t>(s - accepted) * static_cast<size_t>(n_full);
            const int cur_b = accepted;
            if (cur_b <= 0) break;

            // Pad into d_V (width block_size) if cur_b < block_size
            if (cudaMemcpyAsync(d_V.ptr, d_prev,
                                static_cast<size_t>(n_full) * static_cast<size_t>(cur_b) * sizeof(cuDoubleComplex),
                                cudaMemcpyDeviceToDevice, stream) != cudaSuccess) {
                cleanup();
                error = "solve_magnon_polaron_gpu_block_ritz: D2D Krylov copy failed";
                return false;
            }
            if (cur_b < block_size) {
                cudaMemsetAsync(d_V.ptr + static_cast<size_t>(n_full) * static_cast<size_t>(cur_b), 0,
                                static_cast<size_t>(n_full) * static_cast<size_t>(block_size - cur_b) * sizeof(cuDoubleComplex),
                                stream);
            }

            if (!spmm_device(d_iB, d_V.ptr, d_R_full.ptr, block_size)) {
                cleanup();
                error = "solve_magnon_polaron_gpu_block_ritz: Krylov iB SpMM failed";
                return false;
            }
            form_schur_3block_rhs_kernel<<<blocks_aug, threads, 0, stream>>>(
                pencil.n_q, pencil.n_alg(), pencil.n_u, n_full, n_aug, block_size,
                mu_shift, d_R_full.ptr, d_R_hat.ptr);
            if (cudaGetLastError() != cudaSuccess) {
                cleanup();
                error = "solve_magnon_polaron_gpu_block_ritz: Krylov form_schur_3block_rhs_kernel launch failed";
                return false;
            }
            if (cudssExecute(cudss, CUDSS_PHASE_SOLVE, cudss_cfg, cudss_data, matA, matX, matB) != CUDSS_STATUS_SUCCESS) {
                cleanup();
                error = "solve_magnon_polaron_gpu_block_ritz: Krylov cuDSS solve failed";
                return false;
            }
            recover_schur_4block_sol_kernel<<<blocks_full, threads, 0, stream>>>(
                pencil.n_q, pencil.n_alg(), pencil.n_u, n_full, n_aug, block_size,
                mu_shift, d_W3.ptr, d_V.ptr, d_W_full.ptr);
            if (cudaGetLastError() != cudaSuccess) {
                cleanup();
                error = "solve_magnon_polaron_gpu_block_ritz: Krylov recover_schur_4block_sol_kernel launch failed";
                return false;
            }
            if (cudaMemcpyAsync(d_V.ptr, d_W_full.ptr,
                                static_cast<size_t>(n_full) * static_cast<size_t>(cur_b) * sizeof(cuDoubleComplex),
                                cudaMemcpyDeviceToDevice, stream) != cudaSuccess) {
                cleanup();
                error = "solve_magnon_polaron_gpu_block_ritz: D2D W copy failed";
                return false;
            }
            if (!orthonormalize_block_gpu(cublas, stream, n_full, s, cur_b,
                                          d_Q.ptr, d_V.ptr, d_C_scratch.ptr, accepted, error)) {
                cleanup();
                return false;
            }
            s += accepted;
            if (accepted == 0) break;
        }

        if (s <= 0) {
            cleanup();
            error = "solve_magnon_polaron_gpu_block_ritz: collapsed Krylov basis";
            return false;
        }

        // Project exact scaled pencil onto Q on GPU: H_L = Q^H L Q, H_iB = Q^H (iB) Q
        if (!spmm_device(d_L, d_Q.ptr, d_LQ.ptr, s) ||
            !spmm_device(d_iB, d_Q.ptr, d_iBQ.ptr, s) ||
            cublasZgemm(cublas, CUBLAS_OP_C, CUBLAS_OP_N, s, s, n_full,
                        &one, d_Q.ptr, n_full, d_LQ.ptr, n_full,
                        &zero, d_HL.ptr, s) != CUBLAS_STATUS_SUCCESS ||
            cublasZgemm(cublas, CUBLAS_OP_C, CUBLAS_OP_N, s, s, n_full,
                        &one, d_Q.ptr, n_full, d_iBQ.ptr, n_full,
                        &zero, d_HiB.ptr, s) != CUBLAS_STATUS_SUCCESS) {
            cleanup();
            error = "solve_magnon_polaron_gpu_block_ritz: GPU Rayleigh-Ritz projection failed";
            return false;
        }

        std::vector<cuDoubleComplex> h_HL(static_cast<size_t>(s) * static_cast<size_t>(s));
        std::vector<cuDoubleComplex> h_HiB(static_cast<size_t>(s) * static_cast<size_t>(s));
        if (!d_HL.download(h_HL.data(), h_HL.size(), stream) ||
            !d_HiB.download(h_HiB.data(), h_HiB.size(), stream) ||
            cudaStreamSynchronize(stream) != cudaSuccess) {
            cleanup();
            error = "solve_magnon_polaron_gpu_block_ritz: D2H projected Ritz matrices failed";
            return false;
        }

        // Solve small s x s generalized eigenproblem H_L c = omega_tilde * H_iB c via LAPACK zggev_
        std::vector<cuDoubleComplex> alpha_eig(static_cast<size_t>(s));
        std::vector<cuDoubleComplex> beta_eig(static_cast<size_t>(s));
        std::vector<cuDoubleComplex> vr(static_cast<size_t>(s) * static_cast<size_t>(s));
        std::vector<double> rwork(static_cast<size_t>(8 * s));
        cuDoubleComplex work_query{};
        int lwork = -1;
        int info = 0;
        const char jobvl = 'N';
        const char jobvr = 'V';
        zggev_(&jobvl, &jobvr, &s, h_HL.data(), &s, h_HiB.data(), &s,
               alpha_eig.data(), beta_eig.data(), nullptr, &s, vr.data(), &s,
               &work_query, &lwork, rwork.data(), &info);
        lwork = std::max(2 * s, static_cast<int>(work_query.x) + 1);
        std::vector<cuDoubleComplex> work(static_cast<size_t>(lwork));
        zggev_(&jobvl, &jobvr, &s, h_HL.data(), &s, h_HiB.data(), &s,
               alpha_eig.data(), beta_eig.data(), nullptr, &s, vr.data(), &s,
               work.data(), &lwork, rwork.data(), &info);
        if (info != 0) {
            cleanup();
            error = "solve_magnon_polaron_gpu_block_ritz: zggev_ failed with info=" + std::to_string(info);
            return false;
        }

        // Rank finite positive-frequency Ritz candidates by proximity to w_target
        struct Candidate {
            int col;
            Complex omega_rad_s;
            double dist;
        };
        std::vector<Candidate> cands;
        cands.reserve(static_cast<size_t>(s));
        for (int j = 0; j < s; ++j) {
            const Complex a(alpha_eig[static_cast<size_t>(j)].x, alpha_eig[static_cast<size_t>(j)].y);
            const Complex b(beta_eig[static_cast<size_t>(j)].x, beta_eig[static_cast<size_t>(j)].y);
            if (std::abs(b) < 1.0e-12 * std::max(1.0, std::abs(a))) continue;
            const Complex omega_s = a / b;
            const Complex omega = w_ref * omega_s;
            if (!std::isfinite(omega.real()) || !std::isfinite(omega.imag())) continue;
            if (omega.real() <= 0.0) continue;
            // Filter only overflowed numerical-infinity spurious eigenvalues; never discard valid GHz/THz modes
            // when w_target is small (e.g. EigenTargetIR::Lowest).
            if (omega.real() > 1.0e6 * std::max(w_ref, w_target)) continue;
            cands.push_back({j, omega, std::abs(omega.real() - w_target)});
        }
        std::sort(cands.begin(), cands.end(), [](const Candidate &a, const Candidate &b) {
            return a.dist < b.dist;
        });

        // Lift top k_lift Ritz vectors on GPU: X_ritz = Q * C_top
        const int k_lift = std::min<int>(static_cast<int>(cands.size()), std::max(block_size, req_use + 4));
        if (k_lift <= 0) break;

        std::vector<cuDoubleComplex> h_C_top(static_cast<size_t>(s) * static_cast<size_t>(k_lift));
        for (int j = 0; j < k_lift; ++j) {
            const int src_col = cands[static_cast<size_t>(j)].col;
            std::copy_n(vr.data() + static_cast<size_t>(src_col) * static_cast<size_t>(s),
                        static_cast<size_t>(s),
                        h_C_top.data() + static_cast<size_t>(j) * static_cast<size_t>(s));
        }

        DevBuf<cuDoubleComplex> d_C_top, d_X_lift;
        if (!d_C_top.upload(h_C_top.data(), h_C_top.size(), stream) ||
            !d_X_lift.alloc(static_cast<size_t>(n_full) * static_cast<size_t>(k_lift)) ||
            cublasZgemm(cublas, CUBLAS_OP_N, CUBLAS_OP_N, n_full, k_lift, s,
                        &one, d_Q.ptr, n_full, d_C_top.ptr, s,
                        &zero, d_X_lift.ptr, n_full) != CUBLAS_STATUS_SUCCESS) {
            cleanup();
            error = "solve_magnon_polaron_gpu_block_ritz: GPU Ritz vector lifting failed";
            return false;
        }

        std::vector<Complex> h_X(static_cast<size_t>(n_full) * static_cast<size_t>(k_lift));
        if (!d_X_lift.download(reinterpret_cast<cuDoubleComplex *>(h_X.data()), h_X.size(), stream) ||
            cudaStreamSynchronize(stream) != cudaSuccess) {
            cleanup();
            error = "solve_magnon_polaron_gpu_block_ritz: D2H Ritz vectors failed";
            return false;
        }

        // Unscale and certify every lifted Ritz mode on the original SI descriptor!
        const int off_p = pencil.n_q + pencil.n_phi;
        const int off_u = pencil.n_q + pencil.n_alg();
        std::vector<UnscaledModeCertification> certified;
        certified.reserve(static_cast<size_t>(k_lift));
        for (int j = 0; j < k_lift; ++j) {
            const Complex *col_ptr = h_X.data() + static_cast<size_t>(j) * static_cast<size_t>(n_full);
            std::vector<Complex> qt(col_ptr, col_ptr + pencil.n_q);
            std::vector<Complex> phit(col_ptr + pencil.n_q, col_ptr + off_p);
            std::vector<Complex> pt(col_ptr + off_p, col_ptr + off_u);
            std::vector<Complex> ut(col_ptr + off_u, col_ptr + n_aug);
            std::vector<Complex> vt(col_ptr + n_aug, col_ptr + n_full);
            UnscaledModeCertification mode = unscale_and_certify_mode(
                pencil, cands[static_cast<size_t>(j)].omega_rad_s, qt, phit, ut, &vt,
                pencil.n_p > 0 ? &pt : nullptr);
            certified.push_back(std::move(mode));
        }

        // Accumulate and deduplicate converged modes across thick restarts (never overwrite!)
        for (const auto &m : certified) {
            if (filter_window && omega_max_rad_s > omega_min_rad_s) {
                if (m.omega_rad_s.real() < omega_min_rad_s || m.omega_rad_s.real() > omega_max_rad_s) {
                    continue;
                }
            }
            if (std::isfinite(m.max_block_residual) && m.max_block_residual <= modal_residual_tol) {
                best_modes.push_back(m);
            }
        }
        deduplicate_physical_modes(best_modes, pencil.scales.u_ref_m);

        const int conv_goal = (convergence_target > 0) ? convergence_target : req_use;
        if (static_cast<int>(best_modes.size()) >= conv_goal) {
            break;
        }

        // Thick restart: seed d_V with top block_size Ritz vectors + small random enrichment if needed
        const int keep_b = std::min(k_lift, block_size);
        if (cudaMemcpyAsync(d_V.ptr, d_X_lift.ptr,
                            static_cast<size_t>(n_full) * static_cast<size_t>(keep_b) * sizeof(cuDoubleComplex),
                            cudaMemcpyDeviceToDevice, stream) != cudaSuccess) {
            cleanup();
            error = "solve_magnon_polaron_gpu_block_ritz: thick-restart D2D copy failed";
            return false;
        }
        if (keep_b < block_size) {
            std::vector<Complex> pad(static_cast<size_t>(n_full) * static_cast<size_t>(block_size - keep_b));
            for (auto &v : pad) v = Complex(dist(rng), dist(rng));
            if (cudaMemcpyAsync(d_V.ptr + static_cast<size_t>(n_full) * static_cast<size_t>(keep_b),
                                pad.data(), pad.size() * sizeof(cuDoubleComplex),
                                cudaMemcpyHostToDevice, stream) != cudaSuccess) {
                cleanup();
                error = "solve_magnon_polaron_gpu_block_ritz: thick-restart pad upload failed";
                return false;
            }
        }
    }

    cleanup();

    out_modes = std::move(best_modes);
    out_npivots = static_cast<int>(observed_npivots);
    return true;
}

} // namespace

namespace {

struct LowestCudaHandles {
    cusolverDnHandle_t solver = nullptr;
    cusolverDnParams_t params = nullptr;
    cublasHandle_t blas = nullptr;
    ~LowestCudaHandles() {
        if (blas) cublasDestroy(blas);
        if (params) cusolverDnDestroyParams(params);
        if (solver) cusolverDnDestroy(solver);
    }
};

bool solve_complete_lowest_gpu(const CoupledMagnonPolaronPencil &p, const MagnonPolaronEigenOptions &opts,
                               MagnonPolaronEigenResult &out, std::string &error) {
    LowestCudaHandles h;
    if (cusolverDnCreate(&h.solver) != CUSOLVER_STATUS_SUCCESS ||
        cusolverDnCreateParams(&h.params) != CUSOLVER_STATUS_SUCCESS ||
        cublasCreate(&h.blas) != CUBLAS_STATUS_SUCCESS) {
        error = "Lowest GPU could not initialize cuSOLVER/cuBLAS";
        return false;
    }
    using Matrix = std::vector<Complex>;
    using DeviceMatrix = DevBuf<cuDoubleComplex>;
    auto upload = [](const Matrix &v, DeviceMatrix &device) {
        return device.upload(reinterpret_cast<const cuDoubleComplex *>(v.data()), v.size(), nullptr);
    };
    auto download = [](Matrix &v, const DeviceMatrix &device) {
        return device.download(reinterpret_cast<cuDoubleComplex *>(v.data()), v.size(), nullptr) &&
               cudaStreamSynchronize(nullptr) == cudaSuccess;
    };
    auto info_ok = [](const DevBuf<int> &info) {
        int value = -1;
        return info.download(&value, 1, nullptr) && cudaStreamSynchronize(nullptr) == cudaSuccess && value == 0;
    };
    LowestDenseOps ops;
    ops.family = "cusolver_complete_finite_spectrum";
    ops.solve = [&](int n, int cols, const Matrix &a, Matrix &rhs, std::string &err) {
        DeviceMatrix lu, b, work;
        DevBuf<int> piv, info;
        int lwork = 0;
        if (!upload(a, lu) || !upload(rhs, b) || !piv.alloc(n) || !info.alloc(1) ||
            cusolverDnZgetrf_bufferSize(h.solver, n, n, lu.ptr, n, &lwork) != CUSOLVER_STATUS_SUCCESS ||
            lwork < 0 || !work.alloc(static_cast<size_t>(lwork)) ||
            cusolverDnZgetrf(h.solver, n, n, lu.ptr, n, work.ptr, piv.ptr, info.ptr) != CUSOLVER_STATUS_SUCCESS ||
            !info_ok(info) ||
            cusolverDnZgetrs(h.solver, CUBLAS_OP_N, n, cols, lu.ptr, n, piv.ptr, b.ptr, n, info.ptr) != CUSOLVER_STATUS_SUCCESS ||
            !info_ok(info) || !download(rhs, b)) {
            err = "Lowest GPU cuSOLVER LU or multiple-right-hand-side solve failed"; return false;
        }
        return true;
    };
    ops.gemm = [&](int n, const Matrix &a, const Matrix &b, Matrix &ab, std::string &err) {
        DeviceMatrix left, right, product;
        const auto one = make_cuDoubleComplex(1.0, 0.0), zero = make_cuDoubleComplex(0.0, 0.0);
        if (!upload(a, left) || !upload(b, right) || !product.alloc(ab.size()) ||
            cublasZgemm(h.blas, CUBLAS_OP_N, CUBLAS_OP_N, n, n, n, &one,
                        left.ptr, n, right.ptr, n, &zero, product.ptr, n) != CUBLAS_STATUS_SUCCESS ||
            !download(ab, product)) { err = "Lowest GPU cuBLAS eigenbasis certification failed"; return false; }
        return true;
    };
    ops.eig = [&](int n, const Matrix &a, Matrix &lambda, Matrix &vectors, std::string &err) {
        DeviceMatrix mat, values, vr;
        DevBuf<int> info;
        DevBuf<unsigned char> work;
        size_t dev_bytes = 0, host_bytes = 0;
        if (!upload(a, mat) || !values.alloc(n) || !vr.alloc(vectors.size()) || !info.alloc(1) ||
            cusolverDnXgeev_bufferSize(h.solver, h.params, CUSOLVER_EIG_MODE_NOVECTOR, CUSOLVER_EIG_MODE_VECTOR,
                n, CUDA_C_64F, mat.ptr, n, CUDA_C_64F, values.ptr, CUDA_C_64F, nullptr, 1,
                CUDA_C_64F, vr.ptr, n, CUDA_C_64F, &dev_bytes, &host_bytes) != CUSOLVER_STATUS_SUCCESS) {
            err = "Lowest GPU cuSOLVER Xgeev workspace query failed"; return false;
        }
        constexpr size_t workspace_limit = size_t{256} << 20;
        if (dev_bytes > workspace_limit || host_bytes > workspace_limit || !work.alloc(dev_bytes)) {
            err = "Lowest GPU Xgeev exceeds the 256 MiB workspace budget on host or device"; return false;
        }
        std::vector<unsigned char> host_work(host_bytes);
        if (cusolverDnXgeev(h.solver, h.params, CUSOLVER_EIG_MODE_NOVECTOR, CUSOLVER_EIG_MODE_VECTOR,
                n, CUDA_C_64F, mat.ptr, n, CUDA_C_64F, values.ptr, CUDA_C_64F, nullptr, 1,
                CUDA_C_64F, vr.ptr, n, CUDA_C_64F, work.ptr, dev_bytes,
                host_work.empty() ? nullptr : host_work.data(), host_bytes, info.ptr) != CUSOLVER_STATUS_SUCCESS ||
            !info_ok(info) || !download(lambda, values) || !download(vectors, vr)) {
            err = "Lowest GPU complete cuSOLVER Xgeev diagonalization failed"; return false;
        }
        return true;
    };
    return solve_complete_lowest(p, opts, ops, out, error);
}

} // namespace

bool solve_magnon_polaron_gpu_block_ritz(
    const CoupledMagnonPolaronPencil &pencil,
    const MagnonPolaronEigenOptions &opts,
    MagnonPolaronEigenResult &out_result,
    std::string &error)
{
    error.clear();
    out_result = MagnonPolaronEigenResult{};
    out_result.solver_family = "cudss_complex_block_ritz";

    const int n_aug = pencil.n_aug();
    const int n_full = pencil.n_full();
    if (n_aug <= 0 || n_full <= 0) {
        error = "solve_magnon_polaron_gpu_block_ritz: empty pencil";
        return false;
    }

    const double resid_tol = (opts.modal_residual_tol > 0.0) ? opts.modal_residual_tol : 1.0e-8;
    const int req_modes = std::max(1, opts.requested_mode_count);

    if (opts.lowest_positive) {
        auto inertia = [&](double w, const ComplexCsrMatrix *h, int &n, double &eval, std::string &err) {
            int pivots;
            return compute_lossless_sylvester_inertia_cudss(pencil, w, n, pivots, err, &eval, h);
        };
        auto window = [&](const auto &o, auto &result, auto &err) {
            return solve_magnon_polaron_gpu_block_ritz(pencil, o, result, err);
        };
        return solve_magnon_polaron_lowest(pencil, opts, inertia, window, solve_complete_lowest_gpu, out_result, error);
    }

    // Multi-window GPU lossless Sylvester inertia slicing (04 §5.2.3 + cuDSS CUDSS_DATA_INERTIA)
    if (opts.use_frequency_window && opts.use_sylvester_inertia) {
        if (!pencil.lossless) {
            error = "solve_magnon_polaron_gpu_block_ritz: Sylvester inertia window slicing requires a "
                    "lossless Hermitian pencil (alpha == 0 and D_uu == 0)";
            return false;
        }
        if (!(opts.omega_max_rad_s > opts.omega_min_rad_s) || !(opts.omega_min_rad_s > 0.0)) {
            error = "solve_magnon_polaron_gpu_block_ritz: frequency window requires 0 < omega_min < omega_max";
            return false;
        }

        int nu_min = 0, npiv_min = 0;
        int nu_max = 0, npiv_max = 0;
        double w_min_eval = opts.omega_min_rad_s;
        double w_max_eval = opts.omega_max_rad_s;
        if (!compute_lossless_sylvester_inertia_cudss(
                pencil, opts.omega_min_rad_s, nu_min, npiv_min, error, &w_min_eval) ||
            !compute_lossless_sylvester_inertia_cudss(
                pencil, opts.omega_max_rad_s, nu_max, npiv_max, error, &w_max_eval)) {
            return false;
        }
        int max_npiv = std::max(npiv_min, npiv_max);
        if (nu_max < nu_min) {
            error = "solve_magnon_polaron_gpu_block_ritz: non-monotone GPU Sylvester inertia (" +
                    std::to_string(nu_min) + " -> " + std::to_string(nu_max) + ")";
            return false;
        }

        const int total_modes = nu_max - nu_min;
        out_result.sylvester_total_modes = total_modes;
        out_result.min_inertia.valid = true;
        out_result.min_inertia.nu_neg_herm = nu_min;
        out_result.min_inertia.evaluated_omega_rad_s = w_min_eval;
        out_result.max_inertia.valid = true;
        out_result.max_inertia.nu_neg_herm = nu_max;
        out_result.max_inertia.evaluated_omega_rad_s = w_max_eval;

        struct SliceWindow {
            double w_lo;
            double w_hi;
            int nu_lo;
            int nu_hi;
        };
        std::vector<SliceWindow> pending;
        std::vector<SliceWindow> leaves;
        pending.push_back({w_min_eval, w_max_eval, nu_min, nu_max});

        const int max_per_win = std::max(2, opts.max_modes_per_window);
        const int max_bisections = std::max(64, 4 * total_modes + 32);
        int bisections = 0;
        while (!pending.empty()) {
            if (bisections++ >= max_bisections) {
                error = "solve_magnon_polaron_gpu_block_ritz: GPU Sylvester inertia bisection exceeded "
                        "subdivision limit (" + std::to_string(max_bisections) + ") with pending windows remaining";
                return false;
            }
            const SliceWindow w = pending.back();
            pending.pop_back();
            const int count = w.nu_hi - w.nu_lo;
            if (count <= 0) continue;
            if ((count <= max_per_win && (count <= 1 || w.w_hi <= 2.5 * w.w_lo)) ||
                (w.w_hi - w.w_lo) <= 1.0e-5 * w.w_hi) {
                leaves.push_back(w);
                continue;
            }
            const double w_mid = (w.w_lo > 0.0 && w.w_hi > 2.5 * w.w_lo)
                ? std::sqrt(w.w_lo * w.w_hi)
                : 0.5 * (w.w_lo + w.w_hi);
            int nu_mid = 0, npiv_mid = 0;
            double w_mid_eval = w_mid;
            if (!compute_lossless_sylvester_inertia_cudss(
                    pencil, w_mid, nu_mid, npiv_mid, error, &w_mid_eval)) {
                return false;
            }
            max_npiv = std::max(max_npiv, npiv_mid);
            pending.push_back({w_mid_eval, w.w_hi, nu_mid, w.nu_hi});
            pending.push_back({w.w_lo, w_mid_eval, w.nu_lo, nu_mid});
        }

        std::sort(leaves.begin(), leaves.end(), [](const SliceWindow &a, const SliceWindow &b) {
            return a.w_lo < b.w_lo;
        });

        std::vector<UnscaledModeCertification> collected;
        std::vector<SliceWindow> work_queue(leaves.rbegin(), leaves.rend());
        int adaptive_splits = 0;
        const int max_adaptive_splits = std::max(32, 4 * total_modes + 16);
        int solved_leaves = 0;
        while (!work_queue.empty()) {
            const SliceWindow leaf = work_queue.back();
            work_queue.pop_back();
            const int expected = leaf.nu_hi - leaf.nu_lo;
            if (expected <= 0) continue;
            std::vector<UnscaledModeCertification> win_modes;
            const std::array<double, 5> shifts{{
                0.5 * (leaf.w_lo + leaf.w_hi),
                leaf.w_lo + 0.25 * (leaf.w_hi - leaf.w_lo),
                leaf.w_lo + 0.75 * (leaf.w_hi - leaf.w_lo),
                leaf.w_lo + 0.10 * (leaf.w_hi - leaf.w_lo),
                leaf.w_lo + 0.90 * (leaf.w_hi - leaf.w_lo),
            }};
            for (int si = 0; si < 5 && static_cast<int>(win_modes.size()) < expected; ++si) {
                std::vector<UnscaledModeCertification> cand;
                int npiv_s = 0;
                // M2: oversample block size while stopping early once
                // all `expected` distinct Sylvester-certified modes in the leaf converge!
                if (!solve_magnon_polaron_gpu_block_ritz_single_shift(
                        pencil, shifts[static_cast<size_t>(si)], expected + (si >= 3 ? 10 : 4), expected,
                        true, leaf.w_lo, leaf.w_hi, resid_tol, cand, npiv_s, error)) {
                    return false;
                }
                max_npiv = std::max(max_npiv, npiv_s);
                for (auto &m : cand) {
                    win_modes.push_back(std::move(m));
                }
                deduplicate_physical_modes(win_modes, pencil.scales.u_ref_m);
            }
            if (static_cast<int>(win_modes.size()) < expected &&
                adaptive_splits < max_adaptive_splits &&
                (leaf.w_hi - leaf.w_lo) > 1.0e-6 * leaf.w_hi) {
                ++adaptive_splits;
                const double w_mid = (leaf.w_lo > 0.0 && leaf.w_hi > 2.0 * leaf.w_lo)
                    ? std::sqrt(leaf.w_lo * leaf.w_hi)
                    : 0.5 * (leaf.w_lo + leaf.w_hi);
                int nu_mid = 0, npiv_mid = 0;
                double w_mid_eval = w_mid;
                if (!compute_lossless_sylvester_inertia_cudss(
                        pencil, w_mid, nu_mid, npiv_mid, error, &w_mid_eval)) {
                    return false;
                }
                max_npiv = std::max(max_npiv, npiv_mid);
                if (w_mid_eval > leaf.w_lo && w_mid_eval < leaf.w_hi) {
                    work_queue.push_back({w_mid_eval, leaf.w_hi, nu_mid, leaf.nu_hi});
                    work_queue.push_back({leaf.w_lo, w_mid_eval, leaf.nu_lo, nu_mid});
                    continue;
                }
            }
            if (static_cast<int>(win_modes.size()) < expected) {
                error = "solve_magnon_polaron_gpu_block_ritz: GPU Block-Ritz found " +
                        std::to_string(win_modes.size()) + " modes in leaf window [" +
                        std::to_string(leaf.w_lo / kTwoPi) + ", " +
                        std::to_string(leaf.w_hi / kTwoPi) + "] Hz, below Sylvester inertia count " +
                        std::to_string(expected);
                return false;
            }
            ++solved_leaves;
            for (auto &m : win_modes) {
                collected.push_back(std::move(m));
            }
        }
        out_result.window_count = std::max(1, solved_leaves);
        deduplicate_physical_modes(collected, pencil.scales.u_ref_m);
        std::sort(collected.begin(), collected.end(),
                  [](const UnscaledModeCertification &a, const UnscaledModeCertification &b) {
                      return a.frequency_hz < b.frequency_hz;
                  });
        if (static_cast<int>(collected.size()) != total_modes) {
            error = "solve_magnon_polaron_gpu_block_ritz: collected GPU mode count " +
                    std::to_string(collected.size()) + " != certified Sylvester total " +
                    std::to_string(total_modes);
            return false;
        }
        out_result.modes = std::move(collected);
        out_result.cudss_npivots = max_npiv;
        out_result.ok = true;
        return true;
    }

    // Standard single-target or non-Sylvester frequency-window GPU Block-Ritz solve
    double w_target = opts.target_omega_rad_s;
    const bool filter_window = opts.use_frequency_window && opts.omega_max_rad_s > opts.omega_min_rad_s;
    if (filter_window) {
        w_target = 0.5 * (opts.omega_min_rad_s + opts.omega_max_rad_s);
    }
    if (!std::isfinite(w_target) || w_target <= 0.0) {
        w_target = pencil.scales.omega_ref_rad_s;
    }

    std::vector<UnscaledModeCertification> best_modes;
    int observed_npivots = 0;
    if (!solve_magnon_polaron_gpu_block_ritz_single_shift(
            pencil, w_target, req_modes, req_modes, filter_window,
            opts.omega_min_rad_s, opts.omega_max_rad_s, resid_tol,
            best_modes, observed_npivots, error)) {
        return false;
    }

    if (filter_window) {
        std::sort(best_modes.begin(), best_modes.end(),
                  [](const UnscaledModeCertification &a, const UnscaledModeCertification &b) {
                      return a.frequency_hz < b.frequency_hz;
                  });
    } else {
        std::sort(best_modes.begin(), best_modes.end(),
                  [w_target](const UnscaledModeCertification &a, const UnscaledModeCertification &b) {
                      return std::abs(a.omega_rad_s.real() - w_target) <
                             std::abs(b.omega_rad_s.real() - w_target);
                  });
        if (static_cast<int>(best_modes.size()) > req_modes) {
            best_modes.resize(static_cast<size_t>(req_modes));
        }
        std::sort(best_modes.begin(), best_modes.end(),
                  [](const UnscaledModeCertification &a, const UnscaledModeCertification &b) {
                      return a.frequency_hz < b.frequency_hz;
                  });
    }

    if (best_modes.empty()) {
        error = "solve_magnon_polaron_gpu_block_ritz: no modes converged within modal_residual_tol";
        return false;
    }

    out_result.modes = std::move(best_modes);
    out_result.window_count = 1;
    out_result.cudss_npivots = observed_npivots;
    out_result.ok = true;
    return true;
}

} // namespace fullmag::fem::magnon_polaron::gpu

#endif // FULLMAG_HAS_MFEM_STACK && FULLMAG_HAS_CUDA_RUNTIME && FULLMAG_FEM_CUDSS_ENABLED
