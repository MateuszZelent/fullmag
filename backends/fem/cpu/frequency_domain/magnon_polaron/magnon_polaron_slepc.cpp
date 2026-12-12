/*
 * CPU Multi-Window SLEPc EPS_GNHEP Eigensolver, Lossless Parallel MUMPS
 * Sylvester Inertia HBAR Mode Counting (ICNTL(13)=1, ICNTL(24)=1, ICNTL(35)=0),
 * CPU Complex Driven Response (oneMKL PARDISO mtype=13 / MUMPS),
 * Dense LAPACK Reference Oracle, C ABI v1 Runtime Entrypoint,
 * and Task 13 Verification Probes for Coupled FEM Magnon-Polaron Pencils.
 */

#include "cpu/frequency_domain/magnon_polaron/magnon_polaron_slepc.hpp"
#include "cpu/frequency_domain/dispersive_nep/dispersive_nep.hpp"

#include "context.hpp"
#include "core/petsc_slepc_runtime.hpp"
#include "cpu/mfem/mechanics/mkl_pardiso_solver.hpp"
#include "cpu/mfem/mechanics/mumps_elastic_solver.hpp"
#include "cpu/mfem/runtime/interrupt.hpp"
#include "cpu/mfem/runtime/mpi_init.hpp"

#if FULLMAG_HAS_CUDA_RUNTIME && defined(FULLMAG_FEM_CUDSS_ENABLED) && FULLMAG_FEM_CUDSS_ENABLED
#include "gpu/frequency_domain/magnon_polaron/magnon_polaron_gpu_ritz.hpp"
#endif

#if defined(FULLMAG_FEM_WITH_SLEPC) && FULLMAG_FEM_WITH_SLEPC
#include <petscksp.h>
#include <slepceps.h>
#endif

#include <algorithm>
#include <array>
#include <cmath>
#include <complex>
#include <cstdint>
#include <cstring>
#include <iomanip>
#include <initializer_list>
#include <limits>
#include <map>
#include <memory>
#include <mutex>
#include <numeric>
#include <set>
#include <sstream>
#include <string>
#include <tuple>
#include <utility>
#include <vector>

extern "C" {
void zgesv_(const int *, const int *, std::complex<double> *, const int *, int *, std::complex<double> *, const int *, int *);
void zgeev_(const char *, const char *, const int *, std::complex<double> *, const int *, std::complex<double> *,
            std::complex<double> *, const int *, std::complex<double> *, const int *, std::complex<double> *, const int *, double *, int *);
void zgemm_(const char *, const char *, const int *, const int *, const int *, const std::complex<double> *,
            const std::complex<double> *, const int *, const std::complex<double> *, const int *,
            const std::complex<double> *, std::complex<double> *, const int *);
void zggev_(
    const char *jobvl,
    const char *jobvr,
    const int *n,
    std::complex<double> *a,
    const int *lda,
    std::complex<double> *b,
    const int *ldb,
    std::complex<double> *alpha,
    std::complex<double> *beta,
    std::complex<double> *vl,
    const int *ldvl,
    std::complex<double> *vr,
    const int *ldvr,
    std::complex<double> *work,
    const int *lwork,
    double *rwork,
    int *info);

void dsyev_(
    const char *jobz,
    const char *uplo,
    const int *n,
    double *a,
    const int *lda,
    double *w,
    double *work,
    const int *lwork,
    int *info);
}

namespace fullmag::fem::magnon_polaron {

#if FULLMAG_HAS_MFEM_STACK

namespace {

// ----------------------------------------------------------------------------
// Conversion helpers between ComplexCsrMatrix and MKL PARDISO / MUMPS
// ----------------------------------------------------------------------------

void complex_csr_to_mkl_mtype13(
    const ComplexCsrMatrix &mat,
    std::vector<int64_t> &ia,
    std::vector<int64_t> &ja,
    std::vector<double> &vals_interleaved)
{
    const int n = mat.n_rows;
    ia.assign(static_cast<size_t>(n + 1), 0);
    ja.clear();
    vals_interleaved.clear();
    ja.reserve(static_cast<size_t>(mat.nnz() + n));
    vals_interleaved.reserve(2u * static_cast<size_t>(mat.nnz() + n));

    for (int r = 0; r < n; ++r) {
        ia[static_cast<size_t>(r)] = static_cast<int64_t>(ja.size());
        bool has_diag = false;
        const int beg = mat.row_offsets[static_cast<size_t>(r)];
        const int end = mat.row_offsets[static_cast<size_t>(r + 1)];
        for (int k = beg; k < end; ++k) {
            const int c = mat.col_indices[static_cast<size_t>(k)];
            if (!has_diag && c > r) {
                ja.push_back(r);
                vals_interleaved.push_back(0.0);
                vals_interleaved.push_back(0.0);
                has_diag = true;
            }
            if (c == r) {
                has_diag = true;
            }
            ja.push_back(c);
            vals_interleaved.push_back(mat.values[static_cast<size_t>(k)].real());
            vals_interleaved.push_back(mat.values[static_cast<size_t>(k)].imag());
        }
        if (!has_diag) {
            ja.push_back(r);
            vals_interleaved.push_back(0.0);
            vals_interleaved.push_back(0.0);
        }
    }
    ia[static_cast<size_t>(n)] = static_cast<int64_t>(ja.size());
}

void real_spd_csr_to_mkl_mtype2(
    const ComplexCsrMatrix &mat,
    std::vector<int64_t> &ia,
    std::vector<int64_t> &ja,
    std::vector<double> &vals_real)
{
    const int n = mat.n_rows;
    ia.assign(static_cast<size_t>(n + 1), 0);
    ja.clear();
    vals_real.clear();
    ja.reserve(static_cast<size_t>(mat.nnz() / 2 + n));
    vals_real.reserve(static_cast<size_t>(mat.nnz() / 2 + n));

    for (int r = 0; r < n; ++r) {
        ia[static_cast<size_t>(r)] = static_cast<int64_t>(ja.size());
        bool has_diag = false;
        const int beg = mat.row_offsets[static_cast<size_t>(r)];
        const int end = mat.row_offsets[static_cast<size_t>(r + 1)];
        for (int k = beg; k < end; ++k) {
            const int c = mat.col_indices[static_cast<size_t>(k)];
            if (c < r) continue;
            if (!has_diag && c > r) {
                ja.push_back(r);
                vals_real.push_back(0.0);
                has_diag = true;
            }
            if (c == r) {
                has_diag = true;
            }
            ja.push_back(c);
            vals_real.push_back(mat.values[static_cast<size_t>(k)].real());
        }
        if (!has_diag) {
            ja.push_back(r);
            vals_real.push_back(0.0);
        }
    }
    ia[static_cast<size_t>(n)] = static_cast<int64_t>(ja.size());
}

// Build distributed local-row slice of real-split R(M) = [Re(M), -Im(M); Im(M), Re(M)]
// for global rows in [local_row_start, local_row_start + local_num_rows).
void build_distributed_real_split_triplets(
    const ComplexCsrMatrix &mat,
    int local_row_start,
    int local_num_rows,
    std::vector<int> &rows,
    std::vector<int> &cols,
    std::vector<double> &vals)
{
    const int n = mat.n_rows;
    const int r_end = local_row_start + local_num_rows;
    rows.clear();
    cols.clear();
    vals.clear();
    rows.reserve(static_cast<size_t>(mat.nnz()));
    cols.reserve(static_cast<size_t>(mat.nnz()));
    vals.reserve(static_cast<size_t>(mat.nnz()));

    for (int r = 0; r < n; ++r) {
        const bool keep_top = (r >= local_row_start && r < r_end);
        const bool keep_bot = ((n + r) >= local_row_start && (n + r) < r_end);
        if (!keep_top && !keep_bot) continue;

        for (int k = mat.row_offsets[static_cast<size_t>(r)];
             k < mat.row_offsets[static_cast<size_t>(r + 1)]; ++k) {
            const int c = mat.col_indices[static_cast<size_t>(k)];
            const double re = mat.values[static_cast<size_t>(k)].real();
            const double im = mat.values[static_cast<size_t>(k)].imag();
            if (keep_top) {
                if (re != 0.0 || c == r) {
                    rows.push_back(r);
                    cols.push_back(c);
                    vals.push_back(re);
                }
                if (im != 0.0) {
                    rows.push_back(r);
                    cols.push_back(n + c);
                    vals.push_back(-im);
                }
            }
            if (keep_bot) {
                if (im != 0.0) {
                    rows.push_back(n + r);
                    cols.push_back(c);
                    vals.push_back(im);
                }
                if (re != 0.0 || c == r) {
                    rows.push_back(n + r);
                    cols.push_back(n + c);
                    vals.push_back(re);
                }
            }
        }
    }
}

/// Fixed 0-based full CSR union sparsity pattern (with explicit diagonal in every row)
/// for Z_tilde(sigma_tilde) = L + sigma_tilde * B1 + sigma_tilde^2 * M2 so Phase 11
/// symbolic analysis on oneMKL PARDISO mtype=13 executes strictly once per sweep.
struct CpuUnionImpedanceCsr {
    int n = 0;
    std::vector<int64_t> ia;
    std::vector<int64_t> ja;
    std::vector<Complex> L_val;
    std::vector<Complex> B1_val;
    std::vector<Complex> M2_val;
};

CpuUnionImpedanceCsr build_cpu_union_impedance_csr(const CoupledMagnonPolaronPencil &pencil) {
    CpuUnionImpedanceCsr out;
    const int n = pencil.n_aug();
    const int off_phi = pencil.n_q;
    const int off_p = pencil.n_q + pencil.n_phi;
    const int off_u = pencil.n_q + pencil.n_phi + pencil.n_p;
    out.n = n;

    struct Triplet {
        int r;
        int c;
        Complex l;
        Complex b1;
        Complex m2;
    };
    std::vector<Triplet> entries;
    entries.reserve(static_cast<size_t>(
        pencil.A_qq_s.nnz() + pencil.B_qq_s.nnz() +
        pencil.D_qu_barnett_s.nnz() + pencil.D_uq_barnett_s.nnz() +
        pencil.A_qphi_s.nnz() + pencil.A_phiq_s.nnz() + pencil.P_phi_s.nnz() +
        pencil.A_uphi_s.nnz() + pencil.A_phiu_s.nnz() +
        pencil.B_pu_s.nnz() + pencil.B_up_s.nnz() + pencil.C_pp_s.nnz() +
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
                const Complex v = sign * m.values[static_cast<size_t>(k)];
                if (slot == 0) {
                    entries.push_back({gr, gc, v, {0.0, 0.0}, {0.0, 0.0}});
                } else if (slot == 1) {
                    entries.push_back({gr, gc, {0.0, 0.0}, v, {0.0, 0.0}});
                } else {
                    entries.push_back({gr, gc, {0.0, 0.0}, {0.0, 0.0}, v});
                }
            }
        }
    };

    // Row 1 (q): (A_qq_s - sigma_tilde * B_qq_s) q + A_qphi_s phi + (A_qu_s + sigma_tilde * D_qu_barnett_s) u
    push_mat(pencil.A_qq_s, 0, 0, 0, +1.0);
    push_mat(pencil.B_qq_s, 0, 0, 1, -1.0);
    push_mat(pencil.A_qphi_s, 0, off_phi, 0, +1.0);
    push_mat(pencil.A_qu_s, 0, off_u, 0, +1.0);
    push_mat(pencil.D_qu_barnett_s, 0, off_u, 1, +1.0);
    // Row 2a (phi = [phi_demag, phi_e]): A_phiq_s q + P_phi_s phi + A_phiu_s u
    push_mat(pencil.A_phiq_s, off_phi, 0, 0, +1.0);
    push_mat(pencil.P_phi_s, off_phi, off_phi, 0, +1.0);
    push_mat(pencil.A_phiu_s, off_phi, off_u, 0, +1.0);
    // Row 2b (p): C_pp_s p + B_pu_s u
    push_mat(pencil.C_pp_s, off_p, off_p, 0, +1.0);
    push_mat(pencil.B_pu_s, off_p, off_u, 0, +1.0);
    // Row 3 (u): (A_uq_s + sigma_tilde * D_uq_barnett_s) q + A_uphi_s phi + B_up_s p + (K_uu_s + sigma_tilde * D_uu_s + sigma_tilde^2 * M_uu_s) u
    push_mat(pencil.A_uq_s, off_u, 0, 0, +1.0);
    push_mat(pencil.D_uq_barnett_s, off_u, 0, 1, +1.0);
    push_mat(pencil.A_uphi_s, off_u, off_phi, 0, +1.0);
    push_mat(pencil.B_up_s, off_u, off_p, 0, +1.0);
    push_mat(pencil.K_uu_s, off_u, off_u, 0, +1.0);
    push_mat(pencil.D_uu_s, off_u, off_u, 1, +1.0);
    push_mat(pencil.M_uu_s, off_u, off_u, 2, +1.0);

    std::sort(entries.begin(), entries.end(), [](const Triplet &a, const Triplet &b) {
        return (a.r != b.r) ? (a.r < b.r) : (a.c < b.c);
    });

    out.ia.assign(static_cast<size_t>(n + 1), 0);
    size_t i = 0;
    while (i < entries.size()) {
        const int r = entries[i].r;
        const int c = entries[i].c;
        Complex sl = entries[i].l;
        Complex sb1 = entries[i].b1;
        Complex sm2 = entries[i].m2;
        ++i;
        while (i < entries.size() && entries[i].r == r && entries[i].c == c) {
            sl += entries[i].l;
            sb1 += entries[i].b1;
            sm2 += entries[i].m2;
            ++i;
        }
        const bool keep = (r == c) || (std::abs(sl) > 0.0) || (std::abs(sb1) > 0.0) || (std::abs(sm2) > 0.0);
        if (keep) {
            out.ja.push_back(static_cast<int64_t>(c));
            out.L_val.push_back(sl);
            out.B1_val.push_back(sb1);
            out.M2_val.push_back(sm2);
            ++out.ia[static_cast<size_t>(r + 1)];
        }
    }
    for (int r = 0; r < n; ++r) {
        out.ia[static_cast<size_t>(r + 1)] += out.ia[static_cast<size_t>(r)];
    }
    return out;
}

#if defined(MFEM_USE_MPI) && defined(FULLMAG_FEM_HAS_MUMPS) && FULLMAG_FEM_HAS_MUMPS
/// Expand complex Z = R + i*I into the 2N x 2N sorted real-split CSR matrix [R, -I; I, R].
mfem::SparseMatrix build_real_split_mfem_matrix(
    const CpuUnionImpedanceCsr &ucsr,
    const std::vector<Complex> &z_vals)
{
    const int n = ucsr.n;
    const int n2 = 2 * n;
    auto row_offsets = std::make_unique<int[]>(static_cast<size_t>(n2 + 1));
    std::vector<int> cols;
    std::vector<double> vals;
    cols.reserve(4u * z_vals.size());
    vals.reserve(4u * z_vals.size());
    row_offsets[0] = 0;

    for (int r = 0; r < n; ++r) {
        const int64_t beg = ucsr.ia[static_cast<size_t>(r)];
        const int64_t end = ucsr.ia[static_cast<size_t>(r + 1)];
        for (int64_t k = beg; k < end; ++k) {
            const int c = static_cast<int>(ucsr.ja[static_cast<size_t>(k)]);
            const double re = z_vals[static_cast<size_t>(k)].real();
            if (re != 0.0 || c == r) {
                cols.push_back(c);
                vals.push_back(re);
            }
        }
        for (int64_t k = beg; k < end; ++k) {
            const int c = static_cast<int>(ucsr.ja[static_cast<size_t>(k)]);
            const double im = z_vals[static_cast<size_t>(k)].imag();
            if (im != 0.0) {
                cols.push_back(n + c);
                vals.push_back(-im);
            }
        }
        row_offsets[static_cast<size_t>(r + 1)] = static_cast<int>(cols.size());
    }

    for (int r = 0; r < n; ++r) {
        const int64_t beg = ucsr.ia[static_cast<size_t>(r)];
        const int64_t end = ucsr.ia[static_cast<size_t>(r + 1)];
        for (int64_t k = beg; k < end; ++k) {
            const int c = static_cast<int>(ucsr.ja[static_cast<size_t>(k)]);
            const double im = z_vals[static_cast<size_t>(k)].imag();
            if (im != 0.0) {
                cols.push_back(c);
                vals.push_back(im);
            }
        }
        for (int64_t k = beg; k < end; ++k) {
            const int c = static_cast<int>(ucsr.ja[static_cast<size_t>(k)]);
            const double re = z_vals[static_cast<size_t>(k)].real();
            if (re != 0.0 || c == r) {
                cols.push_back(n + c);
                vals.push_back(re);
            }
        }
        row_offsets[static_cast<size_t>(n + r + 1)] = static_cast<int>(cols.size());
    }

    const size_t alloc_nnz = std::max<size_t>(1u, cols.size());
    auto col_indices = std::make_unique<int[]>(alloc_nnz);
    auto values = std::make_unique<double[]>(alloc_nnz);
    if (!cols.empty()) {
        std::copy(cols.begin(), cols.end(), col_indices.get());
        std::copy(vals.begin(), vals.end(), values.get());
    } else {
        col_indices[0] = 0;
        values[0] = 0.0;
    }
    return mfem::SparseMatrix(
        row_offsets.release(),
        col_indices.release(),
        values.release(),
        n2,
        n2,
        true,
        true,
        true);
}
#endif

// Exact MGS subspace-projection duplicate check for degenerate eigenspaces across windows.

bool is_duplicate_mode(
    const std::vector<UnscaledModeCertification> &existing,
    const UnscaledModeCertification &cand,
    const CongruenceScales &scales)
{
    auto pack_scaled = [&](const UnscaledModeCertification &m) -> std::vector<Complex> {
        std::vector<Complex> v;
        v.reserve(m.q.size() + m.phi.size() + m.u.size());
        const double inv_phi = (scales.phi_ref_a > 0.0) ? (1.0 / scales.phi_ref_a) : 1.0;
        const double inv_u = (scales.u_ref_m > 0.0) ? (1.0 / scales.u_ref_m) : 1.0;
        for (const auto &x : m.q) v.push_back(x);
        for (const auto &x : m.phi) v.push_back(x * inv_phi);
        for (const auto &x : m.u) v.push_back(x * inv_u);
        return v;
    };
    auto dot_vec = [](const std::vector<Complex> &a, const std::vector<Complex> &b) -> Complex {
        const size_t n = std::min(a.size(), b.size());
        Complex s{0.0, 0.0};
        for (size_t i = 0; i < n; ++i) s += std::conj(a[i]) * b[i];
        return s;
    };
    auto norm2_vec = [](const std::vector<Complex> &a) -> double {
        double s = 0.0;
        for (const auto &x : a) s += std::norm(x);
        return s;
    };

    std::vector<std::vector<Complex>> basis;
    for (const auto &ex : existing) {
        const double denom = std::max(1.0, std::abs(ex.omega_rad_s) + std::abs(cand.omega_rad_s));
        const double rel_w = std::abs(ex.omega_rad_s - cand.omega_rad_s) / denom;
        if (rel_w >= 1.0e-4) continue;
        std::vector<Complex> b = pack_scaled(ex);
        for (const auto &q : basis) {
            const Complex proj = dot_vec(q, b);
            const size_t n = std::min(b.size(), q.size());
            for (size_t i = 0; i < n; ++i) b[i] -= proj * q[i];
        }
        const double bn = std::sqrt(norm2_vec(b));
        if (bn > 1.0e-12) {
            for (auto &x : b) x /= bn;
            basis.push_back(std::move(b));
        }
    }
    if (basis.empty()) return false;

    std::vector<Complex> w = pack_scaled(cand);
    const double wn0 = std::sqrt(norm2_vec(w));
    if (wn0 <= 0.0) return true;
    for (int pass = 0; pass < 2; ++pass) {
        for (const auto &q : basis) {
            const Complex proj = dot_vec(q, w);
            const size_t n = std::min(w.size(), q.size());
            for (size_t i = 0; i < n; ++i) w[i] -= proj * q[i];
        }
    }
    const double wn_perp = std::sqrt(norm2_vec(w));
    return (wn_perp / wn0) < 0.15;
}

// ----------------------------------------------------------------------------
// Real-split MATSHELL & exact Schur-eliminated PCSHELL for SLEPc EPS_GNHEP
// ----------------------------------------------------------------------------

#if defined(FULLMAG_FEM_WITH_SLEPC) && FULLMAG_FEM_WITH_SLEPC

struct RealSplitMatShellCtx {
    const ComplexCsrMatrix *mat = nullptr;
    int n_complex = 0;
};

PetscErrorCode real_split_matshell_mult(Mat A, Vec x, Vec y) {
    RealSplitMatShellCtx *ctx = nullptr;
    PetscErrorCode ierr = MatShellGetContext(A, &ctx);
    if (ierr != 0 || ctx == nullptr || ctx->mat == nullptr) return PETSC_ERR_ARG_CORRUPT;

    const PetscScalar *px = nullptr;
    PetscScalar *py = nullptr;
    ierr = VecGetArrayRead(x, &px);
    if (ierr != 0) return ierr;
    ierr = VecGetArray(y, &py);
    if (ierr != 0) {
        VecRestoreArrayRead(x, &px);
        return ierr;
    }

    const int n = ctx->n_complex;
    const ComplexCsrMatrix &m = *ctx->mat;
    for (int r = 0; r < n; ++r) {
        double sum_re = 0.0;
        double sum_im = 0.0;
        for (int k = m.row_offsets[static_cast<size_t>(r)];
             k < m.row_offsets[static_cast<size_t>(r + 1)]; ++k) {
            const int c = m.col_indices[static_cast<size_t>(k)];
            const double mre = m.values[static_cast<size_t>(k)].real();
            const double mim = m.values[static_cast<size_t>(k)].imag();
            const double xre = static_cast<double>(px[c]);
            const double xim = static_cast<double>(px[n + c]);
            sum_re += mre * xre - mim * xim;
            sum_im += mre * xim + mim * xre;
        }
        py[r] = static_cast<PetscScalar>(sum_re);
        py[n + r] = static_cast<PetscScalar>(sum_im);
    }

    VecRestoreArray(y, &py);
    VecRestoreArrayRead(x, &px);
    return 0;
}

struct SchurShiftInvertPcCtx {
    const CoupledMagnonPolaronPencil *pencil = nullptr;
    Complex sigma_shift{0.0, 1.0};
    CpuMklPardisoSolver z3_solver;
    CpuMklPardisoSolver m_uu_solver;
    bool has_m_uu = false;
    std::vector<double> rhs_z3_interleaved;
    std::vector<double> sol_z3_interleaved;
    std::vector<double> rhs_m_re;
    std::vector<double> rhs_m_im;
    std::vector<double> sol_m_re;
    std::vector<double> sol_m_im;
    std::string last_error;
};

PetscErrorCode schur_shift_invert_pc_apply(PC pc, Vec x, Vec y) {
    SchurShiftInvertPcCtx *ctx = nullptr;
    PetscErrorCode ierr = PCShellGetContext(pc, &ctx);
    if (ierr != 0 || ctx == nullptr || ctx->pencil == nullptr) return PETSC_ERR_ARG_CORRUPT;

    const PetscScalar *px = nullptr;
    PetscScalar *py = nullptr;
    ierr = VecGetArrayRead(x, &px);
    if (ierr != 0) return ierr;
    ierr = VecGetArray(y, &py);
    if (ierr != 0) {
        VecRestoreArrayRead(x, &px);
        return ierr;
    }

    const auto &p = *ctx->pencil;
    const int n_q = p.n_q;
    const int n_alg = p.n_alg();
    const int n_u = p.n_u;
    const int n_aug = p.n_aug();
    const int n_full = p.n_full();
    const int off_u = n_q + n_alg;
    const int off_v = n_aug;

    // 1. Form Schur-reduced 3-block complex RHS: b3 = [r_q, r_phi, r_p, r_u - sigma0 * r_v]
    for (int i = 0; i < n_q + n_alg; ++i) {
        ctx->rhs_z3_interleaved[static_cast<size_t>(2 * i + 0)] = static_cast<double>(px[i]);
        ctx->rhs_z3_interleaved[static_cast<size_t>(2 * i + 1)] = static_cast<double>(px[n_full + i]);
    }
    const double sr = ctx->sigma_shift.real();
    const double si = ctx->sigma_shift.imag();
    bool any_rv = false;
    for (int i = 0; i < n_u; ++i) {
        const double ru_re = static_cast<double>(px[off_u + i]);
        const double ru_im = static_cast<double>(px[n_full + off_u + i]);
        const double rv_re = static_cast<double>(px[off_v + i]);
        const double rv_im = static_cast<double>(px[n_full + off_v + i]);
        if (rv_re != 0.0 || rv_im != 0.0) {
            any_rv = true;
        }
        ctx->rhs_m_re[static_cast<size_t>(i)] = rv_re;
        ctx->rhs_m_im[static_cast<size_t>(i)] = rv_im;
        // r_u - sigma0 * r_v
        const double srv_re = sr * rv_re - si * rv_im;
        const double srv_im = sr * rv_im + si * rv_re;
        ctx->rhs_z3_interleaved[static_cast<size_t>(2 * (off_u + i) + 0)] = ru_re - srv_re;
        ctx->rhs_z3_interleaved[static_cast<size_t>(2 * (off_u + i) + 1)] = ru_im - srv_im;
    }

    // 2. Back-substitute Z_tilde(sigma0) * x3 = b3 (size N_aug = N_q + N_phi + N_u)
    std::string err;
    if (!ctx->z3_solver.solve_csr(
            ctx->rhs_z3_interleaved.data(),
            ctx->sol_z3_interleaved.data(),
            err)) {
        ctx->last_error = err;
        VecRestoreArray(y, &py);
        VecRestoreArrayRead(x, &px);
        return PETSC_ERR_LIB;
    }

    // 3. Copy [q, phi, u] into output y
    for (int i = 0; i < n_aug; ++i) {
        py[i] = static_cast<PetscScalar>(ctx->sol_z3_interleaved[static_cast<size_t>(2 * i + 0)]);
        py[n_full + i] = static_cast<PetscScalar>(ctx->sol_z3_interleaved[static_cast<size_t>(2 * i + 1)]);
    }

    // 4. Exact recovery of delta_v = sigma0 * delta_u + M_uu_s^{-1} * r_v
    if (n_u > 0) {
        if (any_rv && ctx->has_m_uu) {
            if (!ctx->m_uu_solver.solve_csr(ctx->rhs_m_re.data(), ctx->sol_m_re.data(), err) ||
                !ctx->m_uu_solver.solve_csr(ctx->rhs_m_im.data(), ctx->sol_m_im.data(), err)) {
                ctx->last_error = err;
                VecRestoreArray(y, &py);
                VecRestoreArrayRead(x, &px);
                return PETSC_ERR_LIB;
            }
        } else {
            std::fill(ctx->sol_m_re.begin(), ctx->sol_m_re.end(), 0.0);
            std::fill(ctx->sol_m_im.begin(), ctx->sol_m_im.end(), 0.0);
        }

        for (int i = 0; i < n_u; ++i) {
            const double u_re = ctx->sol_z3_interleaved[static_cast<size_t>(2 * (off_u + i) + 0)];
            const double u_im = ctx->sol_z3_interleaved[static_cast<size_t>(2 * (off_u + i) + 1)];
            const double v_re = (sr * u_re - si * u_im) + ctx->sol_m_re[static_cast<size_t>(i)];
            const double v_im = (sr * u_im + si * u_re) + ctx->sol_m_im[static_cast<size_t>(i)];
            py[off_v + i] = static_cast<PetscScalar>(v_re);
            py[n_full + off_v + i] = static_cast<PetscScalar>(v_im);
        }
    }

    VecRestoreArray(y, &py);
    VecRestoreArrayRead(x, &px);
    return 0;
}

#endif // FULLMAG_FEM_WITH_SLEPC

// ----------------------------------------------------------------------------
// Mesh builders & helpers for Task 13 physics verification probes
// ----------------------------------------------------------------------------

FemMeshRuntimeState build_probe_tet4_box(
    int nx, int ny, int nz,
    double ox, double oy, double oz,
    double lx, double ly, double lz,
    const std::function<uint32_t(double cx, double cy, double cz)> &marker_fn = nullptr)
{
    FemMeshRuntimeState st{};
    const int px = nx + 1, py = ny + 1, pz = nz + 1;
    st.n_nodes = static_cast<uint32_t>(px * py * pz);
    st.nodes_xyz.reserve(3u * st.n_nodes);
    for (int iz = 0; iz < pz; ++iz) {
        const double z = oz + lz * static_cast<double>(iz) / nz;
        for (int iy = 0; iy < py; ++iy) {
            const double y = oy + ly * static_cast<double>(iy) / ny;
            for (int ix = 0; ix < px; ++ix) {
                const double x = ox + lx * static_cast<double>(ix) / nx;
                st.nodes_xyz.push_back(x);
                st.nodes_xyz.push_back(y);
                st.nodes_xyz.push_back(z);
            }
        }
    }
    auto nid = [&](int ix, int iy, int iz) -> uint32_t {
        return static_cast<uint32_t>(ix + px * (iy + py * iz));
    };
    auto orient = [&](uint32_t a, uint32_t b, uint32_t c, uint32_t d) -> std::array<uint32_t, 4> {
        auto pt = [&](uint32_t v) -> Vec3 {
            return {st.nodes_xyz[3u * v + 0u], st.nodes_xyz[3u * v + 1u], st.nodes_xyz[3u * v + 2u]};
        };
        const Vec3 p0 = pt(a), p1 = pt(b), p2 = pt(c), p3 = pt(d);
        const Vec3 e1{p1[0] - p0[0], p1[1] - p0[1], p1[2] - p0[2]};
        const Vec3 e2{p2[0] - p0[0], p2[1] - p0[1], p2[2] - p0[2]};
        const Vec3 e3{p3[0] - p0[0], p3[1] - p0[1], p3[2] - p0[2]};
        const double det =
            e1[0] * (e2[1] * e3[2] - e2[2] * e3[1]) -
            e1[1] * (e2[0] * e3[2] - e2[2] * e3[0]) +
            e1[2] * (e2[0] * e3[1] - e2[1] * e3[0]);
        if (det < 0.0) return {a, c, b, d};
        return {a, b, c, d};
    };

    const int kuhn[6][4] = {
        {0, 1, 3, 7}, {0, 1, 7, 5}, {0, 5, 7, 4},
        {0, 2, 7, 3}, {0, 2, 6, 7}, {0, 4, 7, 6},
    };
    st.cell_offsets.push_back(0u);
    uint64_t ord = 0u;
    for (int iz = 0; iz < nz; ++iz) {
        for (int iy = 0; iy < ny; ++iy) {
            for (int ix = 0; ix < nx; ++ix) {
                const uint32_t v[8] = {
                    nid(ix, iy, iz), nid(ix + 1, iy, iz),
                    nid(ix, iy + 1, iz), nid(ix + 1, iy + 1, iz),
                    nid(ix, iy, iz + 1), nid(ix + 1, iy, iz + 1),
                    nid(ix, iy + 1, iz + 1), nid(ix + 1, iy + 1, iz + 1),
                };
                for (int t = 0; t < 6; ++t) {
                    const auto tet = orient(v[kuhn[t][0]], v[kuhn[t][1]], v[kuhn[t][2]], v[kuhn[t][3]]);
                    double cx = 0.0, cy = 0.0, cz = 0.0;
                    for (int k = 0; k < 4; ++k) {
                        cx += 0.25 * st.nodes_xyz[3u * tet[k] + 0u];
                        cy += 0.25 * st.nodes_xyz[3u * tet[k] + 1u];
                        cz += 0.25 * st.nodes_xyz[3u * tet[k] + 2u];
                    }
                    const uint32_t mk = marker_fn ? marker_fn(cx, cy, cz) : 1u;
                    st.cell_types.push_back(FULLMAG_FEM_CELL_TET4);
                    for (int k = 0; k < 4; ++k) {
                        st.cell_nodes.push_back(tet[k]);
                    }
                    st.cell_offsets.push_back(static_cast<uint32_t>(st.cell_nodes.size()));
                    st.cell_global_ordinals.push_back(ord++);
                    st.cell_markers.push_back(mk);
                }
            }
        }
    }
    st.n_elements = static_cast<uint32_t>(st.cell_types.size());
    return st;
}

// Build a layered Hex8 mesh with arbitrary z-coordinate grid z_nodes (sorted ascending)
// so thin films & airboxes have exact interface alignment with minimal elements!
FemMeshRuntimeState build_probe_layered_hex8(
    int nx, int ny,
    double lx, double ly,
    const std::vector<double> &z_nodes,
    const std::vector<uint32_t> &layer_markers)
{
    FemMeshRuntimeState st{};
    const int nz = static_cast<int>(layer_markers.size());
    const int px = nx + 1, py = ny + 1, pz = nz + 1;
    st.n_nodes = static_cast<uint32_t>(px * py * pz);
    st.nodes_xyz.reserve(3u * st.n_nodes);
    for (int iz = 0; iz < pz; ++iz) {
        const double z = z_nodes[static_cast<size_t>(iz)];
        for (int iy = 0; iy < py; ++iy) {
            const double y = ly * static_cast<double>(iy) / ny;
            for (int ix = 0; ix < px; ++ix) {
                const double x = lx * static_cast<double>(ix) / nx;
                st.nodes_xyz.push_back(x);
                st.nodes_xyz.push_back(y);
                st.nodes_xyz.push_back(z);
            }
        }
    }
    auto nid = [&](int ix, int iy, int iz) -> uint32_t {
        return static_cast<uint32_t>(ix + px * (iy + py * iz));
    };
    st.cell_offsets.push_back(0u);
    uint64_t ord = 0u;
    for (int iz = 0; iz < nz; ++iz) {
        const uint32_t mk = layer_markers[static_cast<size_t>(iz)];
        for (int iy = 0; iy < ny; ++iy) {
            for (int ix = 0; ix < nx; ++ix) {
                const uint32_t h[8] = {
                    nid(ix, iy, iz), nid(ix + 1, iy, iz),
                    nid(ix + 1, iy + 1, iz), nid(ix, iy + 1, iz),
                    nid(ix, iy, iz + 1), nid(ix + 1, iy, iz + 1),
                    nid(ix + 1, iy + 1, iz + 1), nid(ix, iy + 1, iz + 1),
                };
                st.cell_types.push_back(FULLMAG_FEM_CELL_HEX8);
                for (int k = 0; k < 8; ++k) st.cell_nodes.push_back(h[k]);
                st.cell_offsets.push_back(static_cast<uint32_t>(st.cell_nodes.size()));
                st.cell_global_ordinals.push_back(ord++);
                st.cell_markers.push_back(mk);
            }
        }
    }
    st.n_elements = static_cast<uint32_t>(st.cell_types.size());
    return st;
}

ElasticRegionMaterial make_yig_material(
    uint32_t marker = 1u,
    bool include_rotation = true,
    double ku1 = 0.0,
    double kc1 = 0.0)
{
    ElasticRegionMaterial mat{};
    mat.element_marker = marker;
    mat.is_ferromagnet = true;
    mat.include_lattice_rotation = include_rotation;
    mat.density_kg_m3 = 5170.0;
    mat.c_lab = make_cubic_voigt(269.0e9, 107.7e9, 76.4e9);
    mat.crystal_rotation = {{{1, 0, 0}, {0, 1, 0}, {0, 0, 1}}};
    mat.bond_m_sigma = compute_bond_m_sigma(mat.crystal_rotation);
    compute_effective_isotropic_params(
        mat.c_lab, mat.density_kg_m3,
        mat.lambda_eff_pa, mat.mu_eff_pa, mat.nu_eff, mat.c_l_m_s, mat.c_t_m_s);
    mat.mel_kind = MagnetostrictionKind::Cubic;
    mat.b1_j_m3 = 0.348e6;
    mat.b2_j_m3 = 0.696e6;
    mat.ms_a_m = 140.0e3;
    mat.ku1_j_m3 = ku1;
    mat.easy_axis_lab = {0.0, 0.0, 1.0};
    mat.kc1_j_m3 = kc1;
    return mat;
}

ElasticRegionMaterial make_ggg_material(uint32_t marker = 2u) {
    ElasticRegionMaterial mat{};
    mat.element_marker = marker;
    mat.is_ferromagnet = false;
    mat.include_lattice_rotation = false;
    mat.density_kg_m3 = 7080.0;
    mat.c_lab = make_cubic_voigt(285.0e9, 114.0e9, 90.0e9);
    mat.crystal_rotation = {{{1, 0, 0}, {0, 1, 0}, {0, 0, 1}}};
    mat.bond_m_sigma = compute_bond_m_sigma(mat.crystal_rotation);
    compute_effective_isotropic_params(
        mat.c_lab, mat.density_kg_m3,
        mat.lambda_eff_pa, mat.mu_eff_pa, mat.nu_eff, mat.c_l_m_s, mat.c_t_m_s);
    mat.mel_kind = MagnetostrictionKind::None;
    return mat;
}

// Compute stress-free nodal displacement u0(x) = eps_mag(m0) * x on mech submesh vertices.
std::vector<double> make_stress_free_u0_vdofs(
    const MechanicalSubMeshSpace &space,
    const ElasticRegionMaterial &mat,
    const Vec3 &m0)
{
    Vec6 eps_v{};
    compute_stress_free_eigenstrain_lab(mat, m0, eps_v);
    // Symmetric strain tensor from engineering Voigt
    const double exx = eps_v[0], eyy = eps_v[1], ezz = eps_v[2];
    const double eyz = 0.5 * eps_v[3], exz = 0.5 * eps_v[4], exy = 0.5 * eps_v[5];
    std::vector<double> u0(3u * space.n_mech_vertices, 0.0);
    for (uint32_t mv = 0; mv < space.n_mech_vertices; ++mv) {
        const double *c = space.submesh->GetVertex(static_cast<int>(mv));
        u0[3u * mv + 0u] = exx * c[0] + exy * c[1] + exz * c[2];
        u0[3u * mv + 1u] = exy * c[0] + eyy * c[1] + eyz * c[2];
        u0[3u * mv + 2u] = exz * c[0] + eyz * c[1] + ezz * c[2];
    }
    return u0;
}

// ----------------------------------------------------------------------------
// Probe 1: Single-Crystal YIG Anticrossing (CPU SLEPc & GPU cuDSS Ritz)
// ----------------------------------------------------------------------------

bool probe_yig_anticrossing(bool use_gpu, std::string &out_json, std::string &error) {
    const double gamma0 = 2.211e5;
    const double f_star = 5.0e9;
    const double omega_star = kTwoPi * f_star;
    const ElasticRegionMaterial yig = make_yig_material(1u, true, 0.0, 0.0);
    const double c_t = std::sqrt(76.4e9 / 5170.0);
    const double k_star = omega_star / c_t;
    const double aex = 3.7e-12;
    const double h_ex_k = (2.0 * aex / (kMu0 * yig.ms_a_m)) * k_star * k_star;
    // Tune H0 so uncoupled magnon frequency at k_star equals f_star = 5.0 GHz exactly!
    const double h0 = (omega_star / gamma0) - h_ex_k;

    // 2x2x2 periodic 3D Tet4 unit cell (L = 100 nm -> Brillouin folding at ~38 GHz, far from 5 GHz).
    const double L = 100.0e-9;
    FemMeshRuntimeState box = build_probe_tet4_box(2, 2, 2, 0.0, 0.0, 0.0, L, L, L);
    MechanicalSubMeshSpace space;
    if (!space.build_from_parent(box, {1u}, {1u}, 1, error)) return false;

    const uint32_t nv = box.n_nodes;
    std::vector<double> m0_soa(3u * nv, 0.0);
    for (uint32_t i = 0; i < nv; ++i) m0_soa[2u * nv + i] = 1.0;
    std::vector<double> u0_zero(3u * space.n_mech_vertices, 0.0);
    MechanicalConstraintSet empty_bcs{};

    // 1a. Full 3D cubic TA doublet (3 modes: lower bright, dark TA- at 5.000 GHz, upper bright)
    MagnonPolaron3DAssemblyOptions opts_3d{};
    opts_3d.k_rad_per_m = {0.0, 0.0, k_star};
    opts_3d.gamma0_m_a_s = gamma0;
    opts_3d.alpha_uniform = 0.0;
    opts_3d.aex_uniform_j_m = aex;
    opts_3d.h_ext_a_m = {0.0, 0.0, h0};
    opts_3d.target_omega_rad_s = omega_star;
    opts_3d.include_demag = false;
    opts_3d.include_damping = false;
    opts_3d.periodic_axis_mask = 0x7u;
    opts_3d.magnetic_a_qq_includes_h_mel0 = true;

    CoupledMagnonPolaronPencil pencil_3d;
    if (!assemble_coupled_magnon_polaron_3d(
            box, space, {yig}, empty_bcs, m0_soa.data(), u0_zero.data(), opts_3d, pencil_3d, error)) {
        return false;
    }

    // 1b. Reduced single-TA operator (freeze uy, uz -> bitmask 0b110 = 6u -> only ux active!)
    MagnonPolaron3DAssemblyOptions opts_1ta = opts_3d;
    opts_1ta.freeze_u_component_mask = 0x6u;
    CoupledMagnonPolaronPencil pencil_1ta;
    if (!assemble_coupled_magnon_polaron_3d(
            box, space, {yig}, empty_bcs, m0_soa.data(), u0_zero.data(), opts_1ta, pencil_1ta, error)) {
        return false;
    }

    auto solve_modes = [&](const CoupledMagnonPolaronPencil &pen,
                           int n_req,
                           MagnonPolaronEigenResult &res) -> bool {
        MagnonPolaronEigenOptions eopts{};
        eopts.requested_mode_count = n_req;
        eopts.target_omega_rad_s = omega_star * (1.0 + 3.17e-4); // slightly off dark mode 5.000 GHz!
        eopts.use_frequency_window = false;
        eopts.modal_residual_tol = 1.0e-8;
        eopts.slepc_tol = 1.0e-12;
        eopts.max_slepc_iterations = 600;
        if (use_gpu) {
#if FULLMAG_HAS_CUDA_RUNTIME && defined(FULLMAG_FEM_CUDSS_ENABLED) && FULLMAG_FEM_CUDSS_ENABLED
            return gpu::solve_magnon_polaron_gpu_block_ritz(pen, eopts, res, error);
#else
            error = "GPU cuDSS Block-Ritz unavailable in this build";
            return false;
#endif
        } else {
            return solve_magnon_polaron_slepc(
                pen, eopts,
#if defined(MFEM_USE_MPI)
                MPI_COMM_SELF,
#endif
                res, error);
        }
    };

    MagnonPolaronEigenResult res_3d{}, res_1ta{};
    if (!solve_modes(pencil_3d, 4, res_3d)) return false;
    if (!solve_modes(pencil_1ta, 3, res_1ta)) return false;

    // Filter modes near 5 GHz (within [4.5, 5.5] GHz)
    auto pick_near_5ghz = [](const std::vector<UnscaledModeCertification> &all) {
        std::vector<UnscaledModeCertification> near;
        for (const auto &m : all) {
            if (m.frequency_hz > 4.5e9 && m.frequency_hz < 5.5e9) {
                near.push_back(m);
            }
        }
        std::sort(near.begin(), near.end(), [](const auto &a, const auto &b) {
            return a.frequency_hz < b.frequency_hz;
        });
        return near;
    };

    const auto near_3d = pick_near_5ghz(res_3d.modes);
    const auto near_1ta = pick_near_5ghz(res_1ta.modes);
    if (near_3d.size() < 3u) {
        error = "Expected 3 modes near 5 GHz for 3D cubic TA doublet, found " + std::to_string(near_3d.size());
        return false;
    }
    if (near_1ta.size() < 2u) {
        error = "Expected 2 modes near 5 GHz for isolated 1-TA, found " + std::to_string(near_1ta.size());
        return false;
    }

    const double doublet_gap_mhz = (near_3d[2].frequency_hz - near_3d[0].frequency_hz) * 1.0e-6;
    const double dark_freq_ghz = near_3d[1].frequency_hz * 1.0e-9;
    const double dark_chi_ph = near_3d[1].chi_ph;
    const double doublet_lower_chi = near_3d[0].chi_ph;
    const double doublet_upper_chi = near_3d[2].chi_ph;
    const double doublet_max_res = std::max({
        near_3d[0].max_block_residual,
        near_3d[1].max_block_residual,
        near_3d[2].max_block_residual});

    const double single_gap_mhz = (near_1ta[1].frequency_hz - near_1ta[0].frequency_hz) * 1.0e-6;
    const double single_lower_chi = near_1ta[0].chi_ph;
    const double single_upper_chi = near_1ta[1].chi_ph;
    const double single_max_res = std::max(near_1ta[0].max_block_residual, near_1ta[1].max_block_residual);

    // 1c. Turov-Shavrov frozen-lattice gap (stress_free 36.0402 A/m vs clamped 8.5352 A/m)
    //     & anti-double-counting of H_parallel_mel!
    FemMeshRuntimeState ts_box = build_probe_tet4_box(1, 1, 1, 0.0, 0.0, 0.0, 20.0e-9, 20.0e-9, 20.0e-9);
    MechanicalSubMeshSpace ts_space;
    if (!ts_space.build_from_parent(ts_box, {1u}, {1u}, 1, error)) return false;
    const uint32_t ts_nv = ts_box.n_nodes;
    std::vector<double> ts_m0(3u * ts_nv, 0.0);
    for (uint32_t i = 0; i < ts_nv; ++i) ts_m0[2u * ts_nv + i] = 1.0;
    const std::vector<double> ts_u0 = make_stress_free_u0_vdofs(ts_space, yig, {0.0, 0.0, 1.0});

    const double h0_ts = 1.0e5;
    auto eval_frozen_fmr_shift_a_m = [&](const ElasticRegionMaterial &mat_ts,
                                         bool mag_includes_hmel0,
                                         double &out_shift_a_m) -> bool {
        MagnonPolaron3DAssemblyOptions o{};
        o.k_rad_per_m = {0.0, 0.0, 0.0};
        o.gamma0_m_a_s = gamma0;
        o.aex_uniform_j_m = aex;
        o.h_ext_a_m = {0.0, 0.0, h0_ts};
        o.target_omega_rad_s = gamma0 * h0_ts;
        o.include_demag = false;
        o.include_damping = false;
        o.periodic_axis_mask = 0u;
        o.freeze_u_component_mask = 0x7u; // frozen lattice delta_u = 0!
        o.magnetic_a_qq_includes_h_mel0 = mag_includes_hmel0;

        CoupledMagnonPolaronPencil p;
        if (!assemble_coupled_magnon_polaron_3d(
                ts_box, ts_space, {mat_ts}, empty_bcs, ts_m0.data(), ts_u0.data(), o, p, error)) {
            return false;
        }
        std::vector<UnscaledModeCertification> ref_modes;
        if (!solve_magnon_polaron_dense_reference(
                p, 0.5 * gamma0 * h0_ts, 1.5 * gamma0 * h0_ts, ref_modes, error)) {
            return false;
        }
        if (ref_modes.empty()) {
            error = "Turov-Shavrov frozen-lattice FMR mode not found";
            return false;
        }
        // Lowest mode is uniform k=0 FMR!
        out_shift_a_m = (ref_modes[0].omega_rad_s.real() / gamma0) - h0_ts;
        return true;
    };

    // Clamped reference (Kc1_clamped = 0)
    double h_ts_clamped = 0.0;
    double h_ts_clamped_alt = 0.0;
    if (!eval_frozen_fmr_shift_a_m(yig, true, h_ts_clamped)) return false;
    if (!eval_frozen_fmr_shift_a_m(yig, false, h_ts_clamped_alt)) return false;
    const double anti_dup_rel_diff =
        std::abs(h_ts_clamped - h_ts_clamped_alt) / std::max(1.0, std::abs(h_ts_clamped));

    // Stress-free reference (Kc1_free = 0 => Kc1_clamped = B2^2/(2*C44) - B1^2/(C11-C12))
    const double kc1_renorm =
        (yig.b2_j_m3 * yig.b2_j_m3) / (2.0 * 76.4e9) -
        (yig.b1_j_m3 * yig.b1_j_m3) / (269.0e9 - 107.7e9);
    const ElasticRegionMaterial yig_sf = make_yig_material(1u, true, 0.0, kc1_renorm);
    double h_ts_stress_free = 0.0;
    if (!eval_frozen_fmr_shift_a_m(yig_sf, true, h_ts_stress_free)) return false;

    std::ostringstream oss;
    oss << std::setprecision(15)
        << "{"
        << "\"ok\":true,"
        << "\"solver_family\":\"" << res_3d.solver_family << "\","
        << "\"cudss_npivots\":" << std::max(res_3d.cudss_npivots, res_1ta.cudss_npivots) << ","
        << "\"doublet_gap_mhz\":" << doublet_gap_mhz << ","
        << "\"dark_mode_freq_ghz\":" << dark_freq_ghz << ","
        << "\"dark_mode_chi_ph\":" << dark_chi_ph << ","
        << "\"doublet_lower_chi_ph\":" << doublet_lower_chi << ","
        << "\"doublet_upper_chi_ph\":" << doublet_upper_chi << ","
        << "\"doublet_max_unscaled_block_residual\":" << doublet_max_res << ","
        << "\"single_ta_gap_mhz\":" << single_gap_mhz << ","
        << "\"single_ta_lower_chi_ph\":" << single_lower_chi << ","
        << "\"single_ta_upper_chi_ph\":" << single_upper_chi << ","
        << "\"single_ta_max_unscaled_block_residual\":" << single_max_res << ","
        << "\"raw_si_block_scale_ratio\":" << pencil_3d.scales.raw_si_scale_ratio << ","
        << "\"congruently_scaled_block_scale_ratio\":" << pencil_3d.scales.scaled_scale_ratio << ","
        << "\"turov_shavrov_stress_free_001_a_m\":" << h_ts_stress_free << ","
        << "\"turov_shavrov_clamped_001_a_m\":" << h_ts_clamped << ","
        << "\"anti_double_counting_rel_diff\":" << anti_dup_rel_diff
        << "}";
    out_json = oss.str();
    return true;
}

// ----------------------------------------------------------------------------
// Probe 2: Lossless YIG/GGG HBAR Sylvester Inertia (MPI np=1, np=4 & GPU cuDSS)
// ----------------------------------------------------------------------------

// A diagonal three-oscillator model has an analytic root for each displacement.
// Its 0.2 MHz mode lies below the former 1 MHz target. An optional rigid
// displacement supplies a Jordan chain of length two at zero frequency.
bool probe_lowest_selection(bool gpu_lane, double &max_error, std::string &error) {
    max_error = 0.0;
    for (bool damped : {false, true}) {
        for (bool rigid : {false, true}) {
            CoupledMagnonPolaronPencil p;
            p.n_u = 3 + static_cast<int>(damped) + static_cast<int>(rigid);
            p.lossless = !damped;
            ComplexCsrBuilder mass(p.n_u, p.n_u), stiffness(p.n_u, p.n_u), damping(p.n_u, p.n_u);
            const std::array<double, 5> hz{{0.2e6, 0.9e6, 4.0e6, damped ? 0.05e6 : 0.0, 0.0}};
            for (int j = 0; j < p.n_u; ++j) {
                const double w = kTwoPi * hz[j];
                mass.add(j, j, 1.0);
                stiffness.add(j, j, w * w);
                if (damped) damping.add(j, j, (j == 3 ? 4.0 : 0.4) * w);
            }
            p.K_uu = stiffness.finalize(true);
            p.M_uu = mass.finalize(true);
            p.D_uu = damping.finalize(true);
            p.build_congruent_scaling(kTwoPi * 100.0e6);

            MagnonPolaronEigenOptions opts;
            opts.lowest_positive = true;
            opts.requested_mode_count = 1;
            MagnonPolaronEigenResult result;
            if (gpu_lane) {
#if FULLMAG_HAS_CUDA_RUNTIME && defined(FULLMAG_FEM_CUDSS_ENABLED) && FULLMAG_FEM_CUDSS_ENABLED
                if (!gpu::solve_magnon_polaron_gpu_block_ritz(p, opts, result, error)) return false;
#else
                error = "Lowest GPU probe requires cuDSS and CUDA";
                return false;
#endif
            } else if (!solve_magnon_polaron_slepc(p, opts,
#if defined(MFEM_USE_MPI)
                                                   MPI_COMM_WORLD,
#endif
                                                   result, error)) {
                return false;
            }
            const double expected = hz[0] * (damped ? std::sqrt(1.0 - 0.2 * 0.2) : 1.0);
            std::vector<UnscaledModeCertification> qz;
            if (!solve_magnon_polaron_dense_reference(p, kTwoPi * 1.0, kTwoPi * 8.0e6, qz, error)) return false;
            if (!result.ok || result.modes.size() != 1 || qz.size() != 3 ||
                (damped && (result.complete_finite_dimension != 2 * p.n_u ||
                 result.solver_family != (gpu_lane ? "cusolver_complete_finite_spectrum" : "lapack_complete_finite_spectrum"))) ||
                (!damped && result.sylvester_total_modes < 1)) {
                error = "Lowest probe failed the positive-mode count or complete-spectrum certificate";
                return false;
            }
            const auto &m = result.modes.front();
            max_error = std::max({max_error, std::abs(m.frequency_hz / expected - 1.0),
                std::abs(m.frequency_hz / qz.front().frequency_hz - 1.0),
                std::abs(m.gamma_rad_s / (kTwoPi * hz[0]) - (damped ? 0.2 : 0.0))});
            if (!(max_error < 1.e-7) || !(m.max_block_residual <= opts.modal_residual_tol)) {
                error = "Lowest disagreed with the analytic roots or full generalized LAPACK spectrum";
                return false;
            }
        }
    }
    return true;
}

bool probe_hbar_sylvester_inertia(bool use_gpu, std::string &out_json, std::string &error) {
    ensure_mpi_initialized();
    int mpi_rank = 0;
    int mpi_size = 1;
#if defined(MFEM_USE_MPI)
    MPI_Comm comm = MPI_COMM_WORLD;
    MPI_Comm_rank(comm, &mpi_rank);
    MPI_Comm_size(comm, &mpi_size);
#endif

    // Layered 3D YIG (100 nm, 2 layers) / GGG (1000 nm, 10 layers) bilayer stack,
    // periodic in x & y (periodic_axis_mask = 0x3), clamped at bottom z = L_z.
    std::vector<double> z_nodes;
    std::vector<uint32_t> markers;
    const int nz_yig = 2;
    const int nz_ggg = 10;
    const double d_yig = 100.0e-9;
    const double d_ggg = 1000.0e-9;
    for (int i = 0; i <= nz_yig; ++i) {
        z_nodes.push_back(d_yig * static_cast<double>(i) / nz_yig);
    }
    for (int i = 1; i <= nz_ggg; ++i) {
        z_nodes.push_back(d_yig + d_ggg * static_cast<double>(i) / nz_ggg);
    }
    for (int i = 0; i < nz_yig; ++i) markers.push_back(1u);
    for (int i = 0; i < nz_ggg; ++i) markers.push_back(2u);

    FemMeshRuntimeState stack = build_probe_layered_hex8(1, 1, 50.0e-9, 50.0e-9, z_nodes, markers);
    MechanicalSubMeshSpace space;
    if (!space.build_from_parent(stack, {1u, 2u}, {1u}, 1, error)) return false;

    const ElasticRegionMaterial yig = make_yig_material(1u, true, 0.0, 0.0);
    const ElasticRegionMaterial ggg = make_ggg_material(2u);

    // Clamp bottom face z = d_yig + d_ggg (z+)
    mfem::H1_FECollection fec(1, 3);
    mfem::FiniteElementSpace u_fespace(space.submesh.get(), &fec, 3, mfem::Ordering::byVDIM);
    fullmag_fem_mech_bc_desc_v1 bc{};
    bc.bc_kind = 1u; // DirichletClamped
    bc.facet_marker = (1u << 5u); // z+
    MechanicalConstraintSet bcs{};
    if (!space.resolve_boundary_conditions(u_fespace, {bc}, bcs, error)) return false;

    const uint32_t nv = stack.n_nodes;
    std::vector<double> m0_soa(3u * nv, 0.0);
    for (uint32_t i = 0; i < nv; ++i) m0_soa[2u * nv + i] = 1.0;
    std::vector<double> u0_zero(3u * space.n_mech_vertices, 0.0);

    const double gamma0 = 2.211e5;
    const double h0 = (kTwoPi * 4.2e9) / gamma0; // FMR at 4.2 GHz inside standing HBAR comb!
    const double omega_min = kTwoPi * 0.25e9;
    const double omega_max = kTwoPi * 5.20e9;

    MagnonPolaron3DAssemblyOptions opts{};
    opts.k_rad_per_m = {0.0, 0.0, 0.0};
    opts.gamma0_m_a_s = gamma0;
    opts.alpha_uniform = 0.0;
    opts.aex_uniform_j_m = 3.7e-12;
    opts.h_ext_a_m = {0.0, 0.0, h0};
    opts.target_omega_rad_s = 0.5 * (omega_min + omega_max);
    opts.include_demag = false;
    opts.include_damping = false;
    opts.periodic_axis_mask = 0x3u; // periodic in x and y, open/clamped in z

    CoupledMagnonPolaronPencil pencil;
    if (!assemble_coupled_magnon_polaron_3d(
            stack, space, {yig, ggg}, bcs, m0_soa.data(), u0_zero.data(), opts, pencil, error)) {
        return false;
    }

    double lowest_max_error = 0.0;
    if (!probe_lowest_selection(use_gpu, lowest_max_error, error)) return false;

    // 2a. Dense LAPACK reference count & frequencies in [omega_min, omega_max]
    std::vector<UnscaledModeCertification> dense_modes;
    if (!solve_magnon_polaron_dense_reference(pencil, omega_min, omega_max, dense_modes, error)) {
        return false;
    }

    if (use_gpu) {
#if FULLMAG_HAS_CUDA_RUNTIME && defined(FULLMAG_FEM_CUDSS_ENABLED) && FULLMAG_FEM_CUDSS_ENABLED
        int nu_lo = 0, nu_hi = 0, npiv_lo = 0, npiv_hi = 0;
        if (!gpu::compute_lossless_sylvester_inertia_cudss(pencil, omega_min, nu_lo, npiv_lo, error)) {
            return false;
        }
        if (!gpu::compute_lossless_sylvester_inertia_cudss(pencil, omega_max, nu_hi, npiv_hi, error)) {
            return false;
        }
        // Also verify full GPU Block-Ritz WITH Sylvester inertia window slicing enabled (I3)!
        MagnonPolaronEigenOptions gpu_eopts{};
        gpu_eopts.use_frequency_window = true;
        gpu_eopts.omega_min_rad_s = omega_min;
        gpu_eopts.omega_max_rad_s = omega_max;
        gpu_eopts.use_sylvester_inertia = true;
        gpu_eopts.max_modes_per_window = 4;
        gpu_eopts.modal_residual_tol = 1.0e-8;
        gpu_eopts.requested_mode_count = static_cast<int>(dense_modes.size());
        MagnonPolaronEigenResult gpu_res{};
        if (!gpu::solve_magnon_polaron_gpu_block_ritz(pencil, gpu_eopts, gpu_res, error)) {
            return false;
        }
        double gpu_max_rel_diff = 0.0;
        const size_t n_cmp_g = std::min(gpu_res.modes.size(), dense_modes.size());
        for (size_t i = 0; i < n_cmp_g; ++i) {
            const double diff = std::abs(gpu_res.modes[i].frequency_hz - dense_modes[i].frequency_hz) /
                                std::max(1.0, dense_modes[i].frequency_hz);
            gpu_max_rel_diff = std::max(gpu_max_rel_diff, diff);
        }
        if (mpi_rank == 0) {
            std::ostringstream oss;
            oss << std::setprecision(15)
                << "{"
                << "\"ok\":true,"
                << "\"lowest_max_relative_error\":" << lowest_max_error << ","
                << "\"dense_reference_mode_count\":" << dense_modes.size() << ","
                << "\"cudss_inertia_min\":" << nu_lo << ","
                << "\"cudss_inertia_max\":" << nu_hi << ","
                << "\"cudss_inertia_mode_count\":" << (nu_hi - nu_lo) << ","
                << "\"gpu_windowed_mode_count\":" << gpu_res.modes.size() << ","
                << "\"gpu_window_count\":" << gpu_res.window_count << ","
                << "\"gpu_max_freq_rel_diff_vs_dense\":" << gpu_max_rel_diff << ","
                << "\"cudss_npivots\":" << std::max({npiv_lo, npiv_hi, gpu_res.cudss_npivots})
                << "}";
            out_json = oss.str();
        } else {
            out_json.clear();
        }
        return true;
#else
        error = "GPU cuDSS unavailable in this build";
        return false;
#endif
    }

    // 2b. Verify damped pencil Sylvester inertia is rejected fail-closed!
    MagnonPolaron3DAssemblyOptions opts_damped = opts;
    opts_damped.alpha_uniform = 0.01;
    opts_damped.include_damping = true;
    CoupledMagnonPolaronPencil pencil_damped;
    if (!assemble_coupled_magnon_polaron_3d(
            stack, space, {yig, ggg}, bcs, m0_soa.data(), u0_zero.data(), opts_damped, pencil_damped, error)) {
        return false;
    }
    SylvesterInertiaResult damped_dummy{};
    std::string damped_err;
    const bool damped_rejected = !compute_lossless_sylvester_inertia_mumps(
        pencil_damped, omega_min,
#if defined(MFEM_USE_MPI)
        comm,
#endif
        damped_dummy, damped_err);

    // 2c. Verify static Hessian kernel 6 -> 4 reduction on free-body easy-axis cube!
    FemMeshRuntimeState free_cube = build_probe_tet4_box(1, 1, 1, 0.0, 0.0, 0.0, 20.0e-9, 20.0e-9, 20.0e-9);
    MechanicalSubMeshSpace free_space;
    if (!free_space.build_from_parent(free_cube, {1u}, {1u}, 1, error)) return false;
    const uint32_t fnv = free_cube.n_nodes;
    std::vector<double> fm0(3u * fnv, 0.0);
    for (uint32_t i = 0; i < fnv; ++i) fm0[2u * fnv + i] = 1.0;
    std::vector<double> fu0(3u * free_space.n_mech_vertices, 0.0);
    MechanicalConstraintSet empty_bcs{};

    ElasticRegionMaterial mat_no_rot = make_yig_material(1u, false, 1.0e5, 0.0);
    mat_no_rot.b1_j_m3 = 0.0;
    mat_no_rot.b2_j_m3 = 0.0;
    ElasticRegionMaterial mat_with_rot = make_yig_material(1u, true, 1.0e5, 0.0);
    mat_with_rot.b1_j_m3 = 0.0;
    mat_with_rot.b2_j_m3 = 0.0;

    MagnonPolaron3DAssemblyOptions fopts{};
    fopts.gamma0_m_a_s = gamma0;
    fopts.aex_uniform_j_m = 3.7e-12;
    fopts.h_ext_a_m = {0.0, 0.0, 1.0e5};
    fopts.target_omega_rad_s = gamma0 * 1.0e5;

    CoupledMagnonPolaronPencil pen_no_rot, pen_with_rot;
    if (!assemble_coupled_magnon_polaron_3d(
            free_cube, free_space, {mat_no_rot}, empty_bcs, fm0.data(), fu0.data(), fopts, pen_no_rot, error)) {
        return false;
    }
    if (!assemble_coupled_magnon_polaron_3d(
            free_cube, free_space, {mat_with_rot}, empty_bcs, fm0.data(), fu0.data(), fopts, pen_with_rot, error)) {
        return false;
    }
    int null_no_krot = -1;
    int null_with_krot = -1;
    int null_no_krot_mumps = -1;
    int null_with_krot_mumps = -1;
    int hbar_null_mumps = -1;
    if (!compute_static_hessian_kernel_dim(
            pen_no_rot,
#if defined(MFEM_USE_MPI)
            comm,
#endif
            null_no_krot, error, false)) {
        return false;
    }
    if (!compute_static_hessian_kernel_dim(
            pen_with_rot,
#if defined(MFEM_USE_MPI)
            comm,
#endif
            null_with_krot, error, false)) {
        return false;
    }
    if (!compute_static_hessian_kernel_dim(
            pen_no_rot,
#if defined(MFEM_USE_MPI)
            comm,
#endif
            null_no_krot_mumps, error, true)) {
        return false;
    }
    if (!compute_static_hessian_kernel_dim(
            pen_with_rot,
#if defined(MFEM_USE_MPI)
            comm,
#endif
            null_with_krot_mumps, error, true)) {
        return false;
    }
    if (!compute_static_hessian_kernel_dim(
            pencil,
#if defined(MFEM_USE_MPI)
            comm,
#endif
            hbar_null_mumps, error, true)) {
        return false;
    }

    // 2d. Multi-window SLEPc EPS_GNHEP + parallel MUMPS Sylvester inertia across MPI_COMM_WORLD!
    MagnonPolaronEigenOptions eopts{};
    eopts.use_frequency_window = true;
    eopts.omega_min_rad_s = omega_min;
    eopts.omega_max_rad_s = omega_max;
    eopts.use_sylvester_inertia = true;
    eopts.max_modes_per_window = 4;
    eopts.modal_residual_tol = 1.0e-8;
    eopts.slepc_tol = 1.0e-12;
    eopts.max_slepc_iterations = 600;

    MagnonPolaronEigenResult slepc_res{};
    if (!solve_magnon_polaron_slepc(
            pencil, eopts,
#if defined(MFEM_USE_MPI)
            comm,
#endif
            slepc_res, error)) {
        return false;
    }

    // Compare sorted frequencies against dense reference
    int dup_count = 0;
    int miss_count = 0;
    double max_rel_diff = 0.0;
    double max_res = 0.0;
    for (const auto &m : slepc_res.modes) {
        max_res = std::max(max_res, m.max_block_residual);
    }
    if (slepc_res.modes.size() > dense_modes.size()) {
        dup_count = static_cast<int>(slepc_res.modes.size() - dense_modes.size());
    } else if (slepc_res.modes.size() < dense_modes.size()) {
        miss_count = static_cast<int>(dense_modes.size() - slepc_res.modes.size());
    }
    const size_t n_cmp = std::min(slepc_res.modes.size(), dense_modes.size());
    for (size_t i = 0; i < n_cmp; ++i) {
        const double diff = std::abs(slepc_res.modes[i].frequency_hz - dense_modes[i].frequency_hz) /
                            std::max(1.0, dense_modes[i].frequency_hz);
        max_rel_diff = std::max(max_rel_diff, diff);
    }

    if (mpi_rank == 0) {
        std::ostringstream oss;
        oss << std::setprecision(15)
            << "{"
            << "\"ok\":true,"
            << "\"mpi_size\":" << mpi_size << ","
            << "\"icntl13\":" << slepc_res.min_inertia.icntl13 << ","
            << "\"icntl24\":" << slepc_res.min_inertia.icntl24 << ","
            << "\"icntl35\":" << slepc_res.min_inertia.icntl35 << ","
            << "\"inertia_valid\":" << ((slepc_res.min_inertia.valid && slepc_res.max_inertia.valid) ? "true" : "false") << ","
            << "\"infog1\":" << slepc_res.min_inertia.infog1 << ","
            << "\"infog28\":" << std::max(slepc_res.min_inertia.infog28, slepc_res.max_inertia.infog28) << ","
            << "\"damped_inertia_rejected_fail_closed\":" << (damped_rejected ? "true" : "false") << ","
            << "\"free_body_null_dim_no_krot\":" << null_no_krot << ","
            << "\"free_body_null_dim_with_krot_easy_axis\":" << null_with_krot << ","
            << "\"mumps_free_body_null_dim_no_krot\":" << null_no_krot_mumps << ","
            << "\"mumps_free_body_null_dim_with_krot_easy_axis\":" << null_with_krot_mumps << ","
            << "\"mumps_hbar_static_null_dim\":" << hbar_null_mumps << ","
            << "\"base_inertia_matches_static_hessian_kernel\":" << (slepc_res.base_inertia_matches_kernel ? "true" : "false") << ","
            << "\"lowest_max_relative_error\":" << lowest_max_error << ","
                << "\"dense_reference_mode_count\":" << dense_modes.size() << ","
            << "\"sylvester_inertia_mode_count\":" << slepc_res.sylvester_total_modes << ","
            << "\"slepc_windowed_mode_count\":" << slepc_res.modes.size() << ","
            << "\"window_count\":" << slepc_res.window_count << ","
            << "\"duplicate_mode_count\":" << dup_count << ","
            << "\"missing_mode_count\":" << miss_count << ","
            << "\"max_freq_rel_diff_vs_dense\":" << max_rel_diff << ","
            << "\"max_unscaled_block_residual\":" << max_res
            << "}";
        out_json = oss.str();
    } else {
        out_json.clear();
    }
    return true;
}

// ----------------------------------------------------------------------------
// Probe 3: 2.5D Cross-Section Waveguide along Canonical z & M_track [J]
// ----------------------------------------------------------------------------

// Consistent, heterogeneous three-DOF mass. Counting nodal amplitudes would
// select the off-diagonal assignment (maximum 0.60927); this mass selects
// the diagonal (maximum 0.91709), also after a complex phase or rescaling.
bool probe_assembled_branch_metric(std::string &error) {
    CoupledMagnonPolaronPencil p;
    p.n_q = 0;
    p.n_u = 3;
    ComplexCsrBuilder mass(3, 3);
    const double m[3][3] = {{12, 2, 0}, {2, 2, 0.4}, {0, 0.4, 1}};
    for (int i = 0; i < 3; ++i) for (int j = 0; j < 3; ++j) mass.add(i, j, m[i][j]);
    p.M_uu = mass.finalize();
    std::vector<UnscaledModeCertification> prev(2), curr(2);
    prev[0].u = {3., 1., 2.}; prev[1].u = {1., -1., -2.};
    curr[0].u = {3., 2., -3.}; curr[1].u = {2., -3., 2.};
    for (auto &x : curr[0].u) x *= Complex{0.0, 4.0};
    for (auto *sample : {&prev, &curr})
        for (size_t i = 0; i < sample->size(); ++i) (*sample)[i].omega_rad_s = kTwoPi * (2.0 + i);
    MTrackSweep tracker;
    if (!tracker.append(p, prev, 2, error) || !tracker.append(p, curr, 2, error)) return false;
    std::vector<std::vector<uint32_t>> ids;
    double ref = 0.0;
    if (!tracker.finish(0.0, ids, ref, error)) return false;
    const auto test = evaluate_m_track_overlap(p, ref, prev[0], curr[0]);
    if (ids.size() != 2 || ids[0] != std::vector<uint32_t>{0, 1} || ids[1] != ids[0] ||
        std::abs(ref / kTwoPi - 2.5) > 1e-12 || std::abs(test.normalized_overlap - 0.9170909609616293) > 1e-12) {
        error = "Assembled branch metric failed the heterogeneous mass reference"; return false;
    }
    p.n_q = 2;
    ComplexCsrBuilder g(2, 2);
    g.add(0, 0, 4.0); g.add(1, 1, 1.0); g.add(0, 1, 1.0); g.add(1, 0, 1.0);
    p.M_G_qq = g.finalize();
    prev[0].q = curr[0].q = {1., 0.}; prev[1].q = curr[1].q = {0., 1.};
    prev[0].u = curr[1].u = {1., 0., 0.}; prev[1].u = curr[0].u = {0., 1., 0.};
    MTrackSweep mixed;
    if (!mixed.append(p, prev, 2, error) || !mixed.append(p, curr, 2, error) ||
        !mixed.finish(0.01, ids, ref, error) || ids[1] != std::vector<uint32_t>{0, 1} ||
        !mixed.finish(100.0, ids, ref, error) || ids[1] != std::vector<uint32_t>{1, 0}) {
        error = "M_track did not combine magnetic and mechanical masses at the common reference";
        return false;
    }
    return true;
}

bool probe_waveguide_2p5d_and_branch_tracking(std::string &out_json, std::string &error) {
    if (!probe_assembled_branch_metric(error)) return false;
    // 2D 2x2 quad cross-section in xy-plane (L = 40 nm, periodic in x & y), canonical propagation along z
    const double L = 40.0e-9;
    mfem::Mesh mesh2d = mfem::Mesh::MakeCartesian2D(2, 2, mfem::Element::QUADRILATERAL, false, L, L, false);
    for (int e = 0; e < mesh2d.GetNE(); ++e) {
        mesh2d.SetAttribute(e, 1);
    }
    mesh2d.SetAttributes();

    const int nv = mesh2d.GetNV();
    std::vector<double> m0_soa(static_cast<size_t>(3 * nv), 0.0);
    for (int i = 0; i < nv; ++i) m0_soa[static_cast<size_t>(2 * nv + i)] = 1.0;
    std::vector<double> u0_zero(static_cast<size_t>(3 * nv), 0.0);

    const double gamma0 = 2.211e5;
    const double f_star = 5.0e9;
    const double omega_star = kTwoPi * f_star;
    const ElasticRegionMaterial yig = make_yig_material(1u, true, 0.0, 0.0);
    const double c_t = std::sqrt(76.4e9 / 5170.0);
    const double k_star = omega_star / c_t;
    const double aex = 3.7e-12;
    const double h_ex_k = (2.0 * aex / (kMu0 * yig.ms_a_m)) * k_star * k_star;
    const double h0 = (omega_star / gamma0) - h_ex_k;

    Waveguide2p5DTemplate tmpl{};
    if (!assemble_waveguide_2p5d_template(
            mesh2d, {yig}, {}, m0_soa.data(), u0_zero.data(),
            gamma0, 0.0, aex, {0.0, 0.0, h0}, true, true, tmpl, error)) {
        return false;
    }

    // Materialize at +k_star and -k_star to check Hermiticity, adjoint A_uq = A_qu^H, and chirality flip!
    CoupledMagnonPolaronPencil p_plus = tmpl.materialize_at_kz(+k_star, omega_star);
    CoupledMagnonPolaronPencil p_minus = tmpl.materialize_at_kz(-k_star, omega_star);

    const double kuu_herm_err = p_plus.K_uu.hermitian_rel_error();

    // Check ||A_uq - A_qu^H||_F / ||A_qu||_F
    const ComplexCsrMatrix aqu_adj = p_plus.A_qu.adjoint();
    double adj_diff2 = 0.0;
    for (int r = 0; r < p_plus.A_uq.n_rows; ++r) {
        for (int k = p_plus.A_uq.row_offsets[static_cast<size_t>(r)];
             k < p_plus.A_uq.row_offsets[static_cast<size_t>(r + 1)]; ++k) {
            const int c = p_plus.A_uq.col_indices[static_cast<size_t>(k)];
            const Complex v = p_plus.A_uq.values[static_cast<size_t>(k)];
            const int beg = aqu_adj.row_offsets[static_cast<size_t>(r)];
            const int end = aqu_adj.row_offsets[static_cast<size_t>(r + 1)];
            auto it = std::lower_bound(aqu_adj.col_indices.begin() + beg, aqu_adj.col_indices.begin() + end, c);
            const Complex ref = (it != aqu_adj.col_indices.begin() + end && *it == c)
                ? aqu_adj.values[static_cast<size_t>(it - aqu_adj.col_indices.begin())]
                : Complex{0.0, 0.0};
            adj_diff2 += std::norm(v - ref);
        }
    }
    const double aqu_fn = std::max(1.0e-30, p_plus.A_qu.frobenius_norm());
    const double aqu_auq_err = std::sqrt(adj_diff2) / aqu_fn;

    // Verify N_i* conjugation flips the imaginary part of A_qu between +k_z and -k_z!
    bool chirality_flip_ok = false;
    {
        const auto d_plus = p_plus.A_qu.to_dense_row_major();
        const auto d_minus = p_minus.A_qu.to_dense_row_major();
        double im_norm = 0.0;
        double sum_im_err = 0.0;
        for (size_t i = 0; i < d_plus.size(); ++i) {
            im_norm += d_plus[i].imag() * d_plus[i].imag();
            const double s = d_plus[i].imag() + d_minus[i].imag();
            sum_im_err += s * s;
        }
        chirality_flip_ok = (std::sqrt(im_norm) > 1.0e-12) &&
                            (std::sqrt(sum_im_err) / std::sqrt(im_norm) < 1.0e-12);
    }

    // Solve 2.5D dispersion sweep across 5 k_z points spanning the anticrossing & track with M_track!
    const std::array<double, 5> kz_factors{{0.94, 0.97, 1.00, 1.03, 1.06}};
    std::vector<CoupledMagnonPolaronPencil> sweep_pencils;
    sweep_pencils.reserve(kz_factors.size());
    std::vector<const CoupledMagnonPolaronPencil *> sweep_ptrs;
    std::vector<std::vector<UnscaledModeCertification>> modes_per_k(kz_factors.size());

    for (size_t ki = 0; ki < kz_factors.size(); ++ki) {
        sweep_pencils.push_back(tmpl.materialize_at_kz(kz_factors[ki] * k_star, omega_star));
    }
    for (size_t ki = 0; ki < kz_factors.size(); ++ki) {
        sweep_ptrs.push_back(&sweep_pencils[ki]);
        MagnonPolaronEigenOptions eo{};
        eo.requested_mode_count = 4;
        eo.target_omega_rad_s = omega_star * (1.0 + 3.17e-4);
        eo.modal_residual_tol = 1.0e-8;
        eo.slepc_tol = 1.0e-12;
        MagnonPolaronEigenResult er{};
        if (!solve_magnon_polaron_slepc(
                sweep_pencils[ki], eo,
#if defined(MFEM_USE_MPI)
                MPI_COMM_SELF,
#endif
                er, error)) {
            return false;
        }
        for (const auto &m : er.modes) {
            if (m.frequency_hz > 4.2e9 && m.frequency_hz < 5.8e9) {
                modes_per_k[ki].push_back(m);
            }
        }
        std::sort(modes_per_k[ki].begin(), modes_per_k[ki].end(), [](const auto &a, const auto &b) {
            return a.frequency_hz < b.frequency_hz;
        });
        if (modes_per_k[ki].size() < 3u) {
            error = "2.5D waveguide sweep expected 3 modes near 5 GHz at k-index " + std::to_string(ki);
            return false;
        }
        modes_per_k[ki].resize(3u);
    }

    const auto &at_cross = modes_per_k[2];
    const double wg_gap_mhz = (at_cross[2].frequency_hz - at_cross[0].frequency_hz) * 1.0e-6;
    const double wg_max_res = std::max({
        at_cross[0].max_block_residual,
        at_cross[1].max_block_residual,
        at_cross[2].max_block_residual});

    // Evaluate dimensionally homogeneous M_track(omega_ref) [J] on bright hybridized mode at anticrossing
    const BranchTrackingMetrics mt = evaluate_m_track_overlap(
        sweep_pencils[2], omega_star, at_cross[0], at_cross[0]);
    const double mag_to_ph_ratio = (mt.ph_norm_j > 0.0) ? (mt.mag_norm_j / mt.ph_norm_j) : 0.0;

    // Track continuous branches across all 5 k_z points using M_track!
    const auto branch_ids = track_branches_m_track(sweep_ptrs, modes_per_k, omega_star);
    bool branch_cont_ok = true;
    for (size_t ki = 0; ki < kz_factors.size(); ++ki) {
        std::set<int> uniq(branch_ids[ki].begin(), branch_ids[ki].end());
        if (uniq.size() != 3u || *uniq.begin() != 0 || *uniq.rbegin() != 2) {
            branch_cont_ok = false;
        }
    }

    std::ostringstream oss;
    oss << std::setprecision(15)
        << "{"
        << "\"ok\":true,"
        << "\"kuu_hermitian_rel_err\":" << kuu_herm_err << ","
        << "\"aqu_auq_adjoint_rel_err\":" << aqu_auq_err << ","
        << "\"chirality_sign_flip_plus_minus_kz_ok\":" << (chirality_flip_ok ? "true" : "false") << ","
        << "\"waveguide_doublet_gap_mhz\":" << wg_gap_mhz << ","
        << "\"waveguide_max_unscaled_block_residual\":" << wg_max_res << ","
        << "\"m_track_mag_norm_j\":" << mt.mag_norm_j << ","
        << "\"m_track_ph_norm_j\":" << mt.ph_norm_j << ","
        << "\"m_track_mag_to_ph_ratio_at_anticrossing\":" << mag_to_ph_ratio << ","
        << "\"branch_tracking_continuous_ok\":" << (branch_cont_ok ? "true" : "false")
        << "}";
    out_json = oss.str();
    return true;
}

// ----------------------------------------------------------------------------
// Probe 4: Audit #2 §5 floquet_airbox Dynamic Magnetostatics (N_zz(qd) & qL)
// ----------------------------------------------------------------------------

bool probe_floquet_airbox_dynamic_demag_audit(std::string &out_json, std::string &error) {
    // Helper: assemble thin FM film (thickness d) inside periodic-xy airbox (height L above & below)
    // and evaluate N_zz(qd) directly from the FEM dynamic demag Schur complement:
    //   N_zz = (A_phiq q_z)^H P_phi^{-1} (A_phiq q_z) / (Ms^2 * V_FM).
    auto eval_nzz_fem = [&](double qd, double ql, bool use_robin, double &out_nzz, double &out_herm_err) -> bool {
        const double d = 20.0e-9;
        const double q = qd / d;
        const double L_air = ql / q;
        const double L_xy = 20.0e-9;
        const int nz_film = 16;
        const int nz_air = 32;

        std::vector<double> z_nodes;
        std::vector<uint32_t> markers;
        // Bottom air: [-d/2 - L_air, -d/2] (graded slightly finer near film interface)
        for (int i = 0; i < nz_air; ++i) {
            const double t = static_cast<double>(i) / nz_air;
            const double s = 1.0 - std::pow(1.0 - t, 1.5);
            z_nodes.push_back(-0.5 * d - L_air * (1.0 - s));
            markers.push_back(0u);
        }
        // Film: [-d/2, +d/2]
        for (int i = 0; i < nz_film; ++i) {
            const double t = static_cast<double>(i) / nz_film;
            z_nodes.push_back(-0.5 * d + d * t);
            markers.push_back(1u);
        }
        // Top air: [+d/2, +d/2 + L_air]
        for (int i = 0; i < nz_air; ++i) {
            const double t = static_cast<double>(i) / nz_air;
            const double s = std::pow(t, 1.5);
            z_nodes.push_back(+0.5 * d + L_air * s);
            markers.push_back(0u);
        }
        z_nodes.push_back(+0.5 * d + L_air);

        FemMeshRuntimeState mesh = build_probe_layered_hex8(1, 1, L_xy, L_xy, z_nodes, markers);
        MechanicalSubMeshSpace space;
        if (!space.build_from_parent(mesh, {1u}, {1u}, 1, error)) return false;

        const ElasticRegionMaterial yig = make_yig_material(1u, false, 0.0, 0.0);
        const uint32_t nv = mesh.n_nodes;
        // Set m0 = (0, 1, 0) so tangent frame has e1 or e2 purely along +z!
        std::vector<double> m0_soa(3u * nv, 0.0);
        for (uint32_t i = 0; i < nv; ++i) m0_soa[nv + i] = 1.0;
        std::vector<double> u0_zero(3u * space.n_mech_vertices, 0.0);
        MechanicalConstraintSet empty_bcs{};

        MagnonPolaron3DAssemblyOptions o{};
        o.k_rad_per_m = {q, 0.0, 0.0}; // in-plane wavevector q along x!
        o.gamma0_m_a_s = 2.211e5;
        o.aex_uniform_j_m = 3.7e-12;
        o.h_ext_a_m = {0.0, 1.0e5, 0.0};
        o.target_omega_rad_s = kTwoPi * 5.0e9;
        o.include_demag = true;
        o.include_damping = false;
        o.periodic_axis_mask = 0x3u; // periodic in x and y, airbox open in z!
        o.airbox_robin_beta = use_robin ? q : 0.0;
        o.airbox_dirichlet_outer = !use_robin;

        CoupledMagnonPolaronPencil p;
        if (!assemble_coupled_magnon_polaron_3d(
                mesh, space, {yig}, empty_bcs, m0_soa.data(), u0_zero.data(), o, p, error)) {
            return false;
        }
        out_herm_err = p.P_phi.hermitian_rel_error();

        // Build uniform out-of-plane unit perturbation q_z along z on all reduced FM nodes
        std::vector<Complex> q_z(static_cast<size_t>(p.n_q), {0.0, 0.0});
        for (uint32_t pv = 0; pv < nv; ++pv) {
            const int qr = p.full_fm_node_to_reduced[pv];
            if (qr < 0) continue;
            const auto &fr = p.tangent_frames[pv];
            q_z[static_cast<size_t>(2 * qr + 0)] = {fr.e1[2], 0.0};
            q_z[static_cast<size_t>(2 * qr + 1)] = {fr.e2[2], 0.0};
        }

        std::vector<Complex> rhs_phi;
        p.A_phiq.spmv(q_z, rhs_phi);

        // Solve P_phi * phi = rhs_phi via MKL PARDISO (mtype = 13)
        std::vector<int64_t> ia, ja;
        std::vector<double> vals;
        complex_csr_to_mkl_mtype13(p.P_phi, ia, ja, vals);
        CpuMklPardisoSolver p_solver;
        if (!p_solver.factorize_csr(p.n_phi, 13, 0, ia, ja, vals, error)) return false;

        std::vector<double> rhs_inter(static_cast<size_t>(2 * p.n_phi), 0.0);
        std::vector<double> sol_inter(static_cast<size_t>(2 * p.n_phi), 0.0);
        for (int i = 0; i < p.n_phi; ++i) {
            rhs_inter[static_cast<size_t>(2 * i + 0)] = rhs_phi[static_cast<size_t>(i)].real();
            rhs_inter[static_cast<size_t>(2 * i + 1)] = rhs_phi[static_cast<size_t>(i)].imag();
        }
        if (!p_solver.solve_csr(rhs_inter.data(), sol_inter.data(), error)) return false;

        Complex quad{0.0, 0.0};
        for (int i = 0; i < p.n_phi; ++i) {
            const Complex phi_i(sol_inter[static_cast<size_t>(2 * i + 0)],
                                sol_inter[static_cast<size_t>(2 * i + 1)]);
            quad += std::conj(rhs_phi[static_cast<size_t>(i)]) * phi_i;
        }
        out_nzz = quad.real() / (yig.ms_a_m * yig.ms_a_m * p.fm_volume_m3);
        return true;
    };

    // Helper: measure exact DtN admittance error of a truncated Dirichlet airbox cap at height L
    // directly from FEM P_phi(k_x = q) on a periodic-xy air slab [0, L]:
    //   Exact Robin cap (beta = q): Y_Robin = q
    //   Dirichlet cap (phi(L) = 0): Y_Dir = q * coth(qL) => rel err = |Y_Dir - Y_Robin| / Y_Robin = coth(qL) - 1!
    auto eval_dtn_trunc_err = [&](double ql, double &out_rel_err) -> bool {
        const double q = 1.0 / 20.0e-9; // arbitrary reference q
        const double L_air = ql / q;
        const double L_xy = 20.0e-9;
        const int nz = 64;

        std::vector<double> z_nodes(static_cast<size_t>(nz + 1));
        std::vector<uint32_t> markers(static_cast<size_t>(nz), 0u);
        for (int i = 0; i <= nz; ++i) {
            z_nodes[static_cast<size_t>(i)] = L_air * static_cast<double>(i) / nz;
        }
        // Mark bottom layer as 1 only so MechanicalSubMeshSpace has a valid element; we only use P_phi!
        markers[0] = 1u;
        FemMeshRuntimeState mesh = build_probe_layered_hex8(1, 1, L_xy, L_xy, z_nodes, markers);
        MechanicalSubMeshSpace space;
        if (!space.build_from_parent(mesh, {1u}, {1u}, 1, error)) return false;
        const ElasticRegionMaterial yig = make_yig_material(1u, false, 0.0, 0.0);
        const uint32_t nv = mesh.n_nodes;
        std::vector<double> m0_soa(3u * nv, 0.0);
        for (uint32_t i = 0; i < nv; ++i) m0_soa[nv + i] = 1.0;
        std::vector<double> u0_zero(3u * space.n_mech_vertices, 0.0);
        MechanicalConstraintSet empty_bcs{};

        auto compute_air_admittance = [&](bool use_robin, double &y_admit) -> bool {
            MagnonPolaron3DAssemblyOptions o{};
            o.k_rad_per_m = {q, 0.0, 0.0};
            o.include_demag = true;
            o.periodic_axis_mask = 0x3u;
            // Assemble without outer Dirichlet so node 0 (z=0) and node nz (z=L) are both present!
            o.airbox_robin_beta = 0.0;
            o.airbox_dirichlet_outer = false;
            CoupledMagnonPolaronPencil p;
            if (!assemble_coupled_magnon_polaron_3d(
                    mesh, space, {yig}, empty_bcs, m0_soa.data(), u0_zero.data(), o, p, error)) {
                return false;
            }
            // P_phi is (nz+1) x (nz+1) real symmetric tridiagonal (periodic xy collapsed to 1 node/plane)!
            // Prescribe phi(z=0) = 1, and at z=L either Robin (+q * A_xy on diag[nz]) or Dirichlet (phi(L)=0).
            const int n = p.n_phi;
            const double area_xy = L_xy * L_xy;
            auto P_dense = p.P_phi.to_dense_row_major();
            // Solve interior system for i = 1 .. (use_robin ? n-1 : n-2) with phi[0] = 1
            const int n_int = use_robin ? (n - 1) : (n - 2);
            if (use_robin) {
                P_dense[static_cast<size_t>((n - 1) * n + (n - 1))] += Complex{q * area_xy, 0.0};
            }
            // Tridiagonal Thomas solve on real symmetric P_int
            std::vector<double> a_sub(static_cast<size_t>(n_int), 0.0);
            std::vector<double> b_dia(static_cast<size_t>(n_int), 0.0);
            std::vector<double> c_sup(static_cast<size_t>(n_int), 0.0);
            std::vector<double> rhs(static_cast<size_t>(n_int), 0.0);
            for (int i = 0; i < n_int; ++i) {
                const int gi = i + 1;
                b_dia[static_cast<size_t>(i)] = P_dense[static_cast<size_t>(gi * n + gi)].real();
                if (i > 0) a_sub[static_cast<size_t>(i)] = P_dense[static_cast<size_t>(gi * n + (gi - 1))].real();
                if (i + 1 < n_int) c_sup[static_cast<size_t>(i)] = P_dense[static_cast<size_t>(gi * n + (gi + 1))].real();
                rhs[static_cast<size_t>(i)] = -P_dense[static_cast<size_t>(gi * n + 0)].real();
            }
            for (int i = 1; i < n_int; ++i) {
                const double w = a_sub[static_cast<size_t>(i)] / b_dia[static_cast<size_t>(i - 1)];
                b_dia[static_cast<size_t>(i)] -= w * c_sup[static_cast<size_t>(i - 1)];
                rhs[static_cast<size_t>(i)] -= w * rhs[static_cast<size_t>(i - 1)];
            }
            std::vector<double> phi(static_cast<size_t>(n), 0.0);
            phi[0] = 1.0;
            phi[static_cast<size_t>(n_int)] = rhs[static_cast<size_t>(n_int - 1)] / b_dia[static_cast<size_t>(n_int - 1)];
            for (int i = n_int - 2; i >= 0; --i) {
                phi[static_cast<size_t>(i + 1)] =
                    (rhs[static_cast<size_t>(i)] - c_sup[static_cast<size_t>(i)] * phi[static_cast<size_t>(i + 2)]) /
                    b_dia[static_cast<size_t>(i)];
            }
            // DtN admittance Y = (1 / A_xy) * (P_00 * phi_0 + P_01 * phi_1)
            const double flux = P_dense[0].real() * phi[0] + P_dense[1].real() * phi[1];
            y_admit = flux / area_xy;
            return true;
        };

        double y_rob = 0.0, y_dir = 0.0;
        if (!compute_air_admittance(true, y_rob)) return false;
        if (!compute_air_admittance(false, y_dir)) return false;
        out_rel_err = std::abs(y_dir - y_rob) / std::max(1.0e-30, std::abs(y_rob));
        return true;
    };

    double nzz_01 = 0.0, herm_01 = 0.0;
    double nzz_10 = 0.0, herm_10 = 0.0;
    if (!eval_nzz_fem(0.1, 4.5, true, nzz_01, herm_01)) return false;
    if (!eval_nzz_fem(1.0, 4.5, true, nzz_10, herm_10)) return false;

    double dtn_1p0 = 0.0, dtn_4p0 = 0.0, dtn_5p0 = 0.0;
    if (!eval_dtn_trunc_err(1.0, dtn_1p0)) return false;
    if (!eval_dtn_trunc_err(4.0, dtn_4p0)) return false;
    if (!eval_dtn_trunc_err(5.0, dtn_5p0)) return false;

    std::ostringstream oss;
    oss << std::setprecision(15)
        << "{"
        << "\"ok\":true,"
        << "\"nzz_qd_0p1_fem\":" << nzz_01 << ","
        << "\"nzz_qd_1p0_fem\":" << nzz_10 << ","
        << "\"dtn_rel_err_ql_1p0\":" << dtn_1p0 << ","
        << "\"dtn_rel_err_ql_4p0\":" << dtn_4p0 << ","
        << "\"dtn_rel_err_ql_5p0\":" << dtn_5p0 << ","
        << "\"floquet_airbox_hermitian_rel_err\":" << std::max(herm_01, herm_10)
        << "}";
    out_json = oss.str();
    return true;
}

} // namespace

// ============================================================================
// Public Solver Implementations
// ============================================================================

bool compute_lossless_sylvester_inertia_mumps(
    const CoupledMagnonPolaronPencil &pencil,
    double omega_rad_s,
#if defined(MFEM_USE_MPI)
    MPI_Comm comm,
#endif
    SylvesterInertiaResult &out_result,
    std::string &error, const ComplexCsrMatrix *static_test)
{
    error.clear();
    out_result = {};

    if (!pencil.lossless) {
        error = "compute_lossless_sylvester_inertia_mumps: Sylvester inertia mode counting is strictly "
                "forbidden on damped / non-Hermitian magnon-polaron pencils (alpha > 0 or D_uu > 0)";
        return false;
    }
    if (!std::isfinite(omega_rad_s) || (!static_test && !(omega_rad_s > 0.0))) {
        error = "compute_lossless_sylvester_inertia_mumps: omega_rad_s must be finite and strictly positive";
        return false;
    }
    if (pencil.n_aug() <= 0 || !(pencil.scales.omega_ref_rad_s > 0.0)) {
        error = "compute_lossless_sylvester_inertia_mumps: invalid or unscaled pencil";
        return false;
    }

#if !defined(MFEM_USE_MPI)
    error = "compute_lossless_sylvester_inertia_mumps: requires MFEM_USE_MPI + MUMPS";
    return false;
#else
    ensure_mpi_initialized();
    int mpi_rank = 0;
    int mpi_size = 1;
    MPI_Comm_rank(comm, &mpi_rank);
    MPI_Comm_size(comm, &mpi_size);

    const int n_aug = pencil.n_aug();
    const int n2 = 2 * n_aug;
    const int local_r0 = (mpi_rank * n2) / mpi_size;
    const int local_r1 = ((mpi_rank + 1) * n2) / mpi_size;
    const int local_nr = local_r1 - local_r0;

    MumpsElasticConfig cfg{};
    cfg.symmetry = MumpsSymmetryKind::SymmetricIndefinite;
    cfg.use_blr = false;
    cfg.exact_sylvester_inertia = true; // SYM=2, ICNTL(13)=1, ICNTL(24)=1, ICNTL(35)=0!

    for (int attempt = 0; attempt < (static_test ? 1 : 5); ++attempt) {
        const double omega_eval = (attempt == 0)
            ? omega_rad_s
            : omega_rad_s * (1.0 + 1.37e-6 * static_cast<double>(attempt));
        const Complex sigma_tilde(0.0, omega_eval / pencil.scales.omega_ref_rad_s);
        const auto shifted = static_test ? ComplexCsrMatrix{} : pencil.build_scaled_impedance_3block(sigma_tilde);
        const auto &z_tilde = static_test ? *static_test : shifted;

        const double herm_err = z_tilde.hermitian_rel_error();
        if (!(herm_err < 1.0e-9)) {
            error = "compute_lossless_sylvester_inertia_mumps: scaled impedance Z_tilde is not Hermitian (rel_err=" +
                    std::to_string(herm_err) + ")";
            return false;
        }

        std::vector<int> rows, cols;
        std::vector<double> vals;
        build_distributed_real_split_triplets(z_tilde, local_r0, local_nr, rows, cols, vals);

        MpiMumpsElasticSolver mumps;
        std::string m_err;
        if (!mumps.factorize_distributed_triplets(
                comm, n2, local_r0, local_nr, rows, cols, vals, cfg, m_err)) {
            error = "compute_lossless_sylvester_inertia_mumps: " + m_err;
            return false;
        }

        const auto &in = mumps.inertia();
        if (!in.valid || mumps.applied_icntl13() != 1 || mumps.applied_icntl24() != 1 ||
            mumps.applied_icntl35() != 0 || in.infog_status != 0) {
            error = "compute_lossless_sylvester_inertia_mumps: MUMPS failed exact Sylvester inertia contract "
                    "(valid=" + std::to_string(in.valid ? 1 : 0) +
                    ", INFOG(1)=" + std::to_string(in.infog_status) + ")";
            return false;
        }

        if (in.n_zero > 0) {
            // Endpoint landed on a spectrum eigenvalue; retry with micro-jitter.
            continue;
        }
        if ((in.n_neg % 2) != 0) {
            error = "compute_lossless_sylvester_inertia_mumps: odd real-split negative pivot count (" +
                    std::to_string(in.n_neg) + "), expected even multiplicity 2*nu_-";
            return false;
        }

        out_result.valid = true;
        out_result.n_neg_real = in.n_neg;
        out_result.n_zero_real = in.n_zero;
        out_result.nu_neg_herm = in.n_neg / 2;
        out_result.icntl13 = mumps.applied_icntl13();
        out_result.icntl24 = mumps.applied_icntl24();
        out_result.icntl35 = mumps.applied_icntl35();
        out_result.infog1 = in.infog_status;
        out_result.infog28 = static_cast<int>(in.n_zero);
        out_result.mpi_size = mpi_size;
        out_result.evaluated_omega_rad_s = omega_eval;
        return true;
    }

    error = "compute_lossless_sylvester_inertia_mumps: endpoint remained on spectrum (INFOG(28) > 0) after jitter retries";
    return false;
#endif
}

bool compute_static_hessian_kernel_dim(
    const CoupledMagnonPolaronPencil &pencil,
#if defined(MFEM_USE_MPI)
    MPI_Comm comm,
#endif
    int &out_null_dim_herm,
    std::string &error,
    bool force_mumps)
{
    error.clear();
    out_null_dim_herm = 0;
    const int n_aug = pencil.n_aug();
    if (n_aug <= 0) {
        error = "compute_static_hessian_kernel_dim: empty pencil";
        return false;
    }

    const ComplexCsrMatrix h_stat = pencil.build_scaled_static_hessian_3block();
    const int n2 = 2 * n_aug;

    if (!force_mumps && n_aug <= 600) {
        // Exact symmetric real-split eigendecomposition via LAPACK dsyev_
        std::vector<double> a_col(static_cast<size_t>(n2) * static_cast<size_t>(n2), 0.0);
        for (int r = 0; r < n_aug; ++r) {
            for (int k = h_stat.row_offsets[static_cast<size_t>(r)];
                 k < h_stat.row_offsets[static_cast<size_t>(r + 1)]; ++k) {
                const int c = h_stat.col_indices[static_cast<size_t>(k)];
                const double re = h_stat.values[static_cast<size_t>(k)].real();
                const double im = h_stat.values[static_cast<size_t>(k)].imag();
                a_col[static_cast<size_t>(c) * n2 + r] = re;
                a_col[static_cast<size_t>(n_aug + c) * n2 + r] = -im;
                a_col[static_cast<size_t>(c) * n2 + (n_aug + r)] = im;
                a_col[static_cast<size_t>(n_aug + c) * n2 + (n_aug + r)] = re;
            }
        }
        std::vector<double> w(static_cast<size_t>(n2), 0.0);
        char jobz = 'N';
        char uplo = 'U';
        int info = 0;
        int lwork = -1;
        double work_q = 0.0;
        dsyev_(&jobz, &uplo, &n2, a_col.data(), &n2, w.data(), &work_q, &lwork, &info);
        lwork = std::max(1, static_cast<int>(work_q));
        std::vector<double> work(static_cast<size_t>(lwork), 0.0);
        dsyev_(&jobz, &uplo, &n2, a_col.data(), &n2, w.data(), work.data(), &lwork, &info);
        if (info != 0) {
            error = "compute_static_hessian_kernel_dim: dsyev_ failed with info=" + std::to_string(info);
            return false;
        }
        double max_abs = 0.0;
        for (double ev : w) max_abs = std::max(max_abs, std::abs(ev));
        const double zero_tol = 1.0e-8 * std::max(1.0, max_abs);
        int n_zero_real = 0;
        for (double ev : w) {
            if (std::abs(ev) <= zero_tol) ++n_zero_real;
        }
        out_null_dim_herm = n_zero_real / 2;
        return true;
    }

#if defined(MFEM_USE_MPI)
    ensure_mpi_initialized();
    int mpi_rank = 0;
    int mpi_size = 1;
    MPI_Comm_rank(comm, &mpi_rank);
    MPI_Comm_size(comm, &mpi_size);
    const int base_rows = n2 / mpi_size;
    const int rem_rows = n2 % mpi_size;
    const int row_begin = mpi_rank * base_rows + std::min(mpi_rank, rem_rows);
    const int row_end = row_begin + base_rows + (mpi_rank < rem_rows ? 1 : 0);
    const int local_nr = row_end - row_begin;

    std::vector<int> rows, cols;
    std::vector<double> vals;
    build_distributed_real_split_triplets(h_stat, row_begin, local_nr, rows, cols, vals);
    MumpsElasticConfig cfg{};
    cfg.symmetry = MumpsSymmetryKind::SymmetricIndefinite;
    cfg.use_blr = false;
    cfg.exact_sylvester_inertia = true;
    MpiMumpsElasticSolver mumps;
    if (!mumps.factorize_distributed_triplets(comm, n2, row_begin, local_nr, rows, cols, vals, cfg, error)) {
        return false;
    }
    const auto &in = mumps.inertia();
    if (!in.valid || in.infog_status != 0) {
        error = "compute_static_hessian_kernel_dim: MUMPS inertia invalid (valid=" +
                std::string(in.valid ? "true" : "false") + ", INFOG(1)=" + std::to_string(in.infog_status) + ")";
        return false;
    }
    out_null_dim_herm = static_cast<int>(in.n_zero / 2);
    return true;
#else
    error = "compute_static_hessian_kernel_dim: large matrix kernel query requires MUMPS";
    return false;
#endif
}

bool solve_magnon_polaron_slepc_single_window(
    const CoupledMagnonPolaronPencil &pencil,
    double target_omega_rad_s,
    int requested_physical_modes,
    double modal_residual_tol,
    double slepc_tol,
    int max_iters,
    std::vector<UnscaledModeCertification> &out_modes,
    std::string &error)
{
    error.clear();
    out_modes.clear();

#if !defined(FULLMAG_FEM_WITH_SLEPC) || !FULLMAG_FEM_WITH_SLEPC
    (void)pencil;
    (void)target_omega_rad_s;
    (void)requested_physical_modes;
    (void)modal_residual_tol;
    (void)slepc_tol;
    (void)max_iters;
    error = "solve_magnon_polaron_slepc_single_window: libfullmag_fem was built without SLEPc";
    return false;
#else
    if (pencil.n_full() <= 0 || !(pencil.scales.omega_ref_rad_s > 0.0)) {
        error = "solve_magnon_polaron_slepc_single_window: invalid or unscaled pencil";
        return false;
    }

    std::lock_guard<std::mutex> lock(fullmag::fem::runtime::petsc_slepc_process_mutex());
    if (fullmag::fem::runtime::petsc_slepc_process_is_unsafe_locked()) {
        error = "solve_magnon_polaron_slepc_single_window: PETSc/SLEPc process state is marked unsafe";
        return false;
    }

    PetscBool finalized = PETSC_FALSE;
    PetscFinalized(&finalized);
    if (finalized == PETSC_TRUE) {
        error = "solve_magnon_polaron_slepc_single_window: PETSc was already finalized";
        return false;
    }
    PetscBool slepc_init = PETSC_FALSE;
    SlepcInitialized(&slepc_init);
    if (slepc_init == PETSC_FALSE) {
        if (SlepcInitializeNoArguments() != 0) {
            error = "solve_magnon_polaron_slepc_single_window: SlepcInitializeNoArguments failed";
            return false;
        }
    }

    const int n_full = pencil.n_full();
    const int n_aug = pencil.n_aug();
    const int n_u = pencil.n_u;
    const int n2 = 2 * n_full;

    ComplexCsrMatrix L_tilde, iB_tilde;
    pencil.build_scaled_4block_L_and_iB(L_tilde, iB_tilde);

    // Prepare exact Schur-eliminated PCSHELL at shift tau = target_omega / omega_ref
    double tau = target_omega_rad_s / pencil.scales.omega_ref_rad_s;
    if (!std::isfinite(tau) || tau <= 0.0) {
        tau = 1.0;
    }

    SchurShiftInvertPcCtx pc_ctx{};
    pc_ctx.pencil = &pencil;
    pc_ctx.rhs_z3_interleaved.assign(static_cast<size_t>(2 * n_aug), 0.0);
    pc_ctx.sol_z3_interleaved.assign(static_cast<size_t>(2 * n_aug), 0.0);
    pc_ctx.rhs_m_re.assign(static_cast<size_t>(std::max(1, n_u)), 0.0);
    pc_ctx.rhs_m_im.assign(static_cast<size_t>(std::max(1, n_u)), 0.0);
    pc_ctx.sol_m_re.assign(static_cast<size_t>(std::max(1, n_u)), 0.0);
    pc_ctx.sol_m_im.assign(static_cast<size_t>(std::max(1, n_u)), 0.0);

    bool z3_ok = false;
    for (int j = 0; j < 4; ++j) {
        const double tau_try = (j == 0) ? tau : tau * (1.0 + 2.13e-5 * static_cast<double>(j));
        pc_ctx.sigma_shift = Complex{0.0, tau_try};
        const ComplexCsrMatrix z_shift = pencil.build_scaled_impedance_3block(pc_ctx.sigma_shift);
        std::vector<int64_t> ia, ja;
        std::vector<double> vals;
        complex_csr_to_mkl_mtype13(z_shift, ia, ja, vals);
        std::string ferr;
        if (pc_ctx.z3_solver.factorize_csr(n_aug, 13, 0, ia, ja, vals, ferr)) {
            tau = tau_try;
            z3_ok = true;
            break;
        }
        error = ferr;
    }
    if (!z3_ok) {
        error = "solve_magnon_polaron_slepc_single_window: failed to factorize shifted Z_tilde: " + error;
        return false;
    }

    if (n_u > 0) {
        std::vector<int64_t> m_ia, m_ja;
        std::vector<double> m_vals;
        real_spd_csr_to_mkl_mtype2(pencil.M_uu_s, m_ia, m_ja, m_vals);
        if (!pc_ctx.m_uu_solver.factorize_csr(n_u, 2, 0, m_ia, m_ja, m_vals, error)) {
            error = "solve_magnon_polaron_slepc_single_window: failed to factorize M_uu_s: " + error;
            return false;
        }
        pc_ctx.has_m_uu = true;
    }

    RealSplitMatShellCtx L_ctx{&L_tilde, n_full};
    RealSplitMatShellCtx iB_ctx{&iB_tilde, n_full};

    Mat mat_L = nullptr;
    Mat mat_iB = nullptr;
    EPS eps = nullptr;
    Vec xr = nullptr;
    Vec xi = nullptr;

    auto cleanup = [&]() {
        if (xi != nullptr) VecDestroy(&xi);
        if (xr != nullptr) VecDestroy(&xr);
        if (eps != nullptr) EPSDestroy(&eps);
        if (mat_iB != nullptr) MatDestroy(&mat_iB);
        if (mat_L != nullptr) MatDestroy(&mat_L);
    };

    // Real-split R(L), R(iB) doubles every complex eigenvalue (x2), and for near-zero
    // target shifts (EigenTargetIR::Lowest, tau < 0.25) both +omega and -omega are
    // equidistant from the shift (another x2 => 4 real-split eigenvalues per physical mode!).
    const int mult_per_mode = (tau < 0.25) ? 4 : 2;
    const int nev_real = std::min(
        std::max(1, n2 - 2),
        std::max(mult_per_mode * requested_physical_modes + 8, 12));
    const int ncv_real = std::min(n2, std::max(2 * nev_real + 12, 32));

    if (MatCreateShell(PETSC_COMM_SELF, n2, n2, n2, n2, &L_ctx, &mat_L) != 0 ||
        MatShellSetOperation(mat_L, MATOP_MULT, reinterpret_cast<void (*)()>(real_split_matshell_mult)) != 0 ||
        MatCreateShell(PETSC_COMM_SELF, n2, n2, n2, n2, &iB_ctx, &mat_iB) != 0 ||
        MatShellSetOperation(mat_iB, MATOP_MULT, reinterpret_cast<void (*)()>(real_split_matshell_mult)) != 0) {
        cleanup();
        error = "solve_magnon_polaron_slepc_single_window: failed to construct PETSc MATSHELL operators";
        return false;
    }

    ST st = nullptr;
    KSP ksp = nullptr;
    PC pc = nullptr;
    const bool setup_ok =
        EPSCreate(PETSC_COMM_SELF, &eps) == 0 &&
        EPSSetOperators(eps, mat_L, mat_iB) == 0 &&
        EPSSetProblemType(eps, EPS_GNHEP) == 0 &&
        EPSSetType(eps, EPSKRYLOVSCHUR) == 0 &&
        EPSSetDimensions(eps, nev_real, ncv_real, PETSC_DECIDE) == 0 &&
        EPSGetST(eps, &st) == 0 &&
        STSetType(st, STSINVERT) == 0 &&
        STSetMatMode(st, ST_MATMODE_SHELL) == 0 &&
        STSetShift(st, static_cast<PetscScalar>(tau)) == 0 &&
        EPSSetWhichEigenpairs(eps, EPS_TARGET_MAGNITUDE) == 0 &&
        EPSSetTarget(eps, static_cast<PetscScalar>(tau)) == 0 &&
        EPSSetTolerances(eps, static_cast<PetscReal>(slepc_tol), static_cast<PetscInt>(max_iters)) == 0 &&
        STGetKSP(st, &ksp) == 0 &&
        KSPSetType(ksp, KSPPREONLY) == 0 &&
        KSPGetPC(ksp, &pc) == 0 &&
        PCSetType(pc, PCSHELL) == 0 &&
        PCShellSetContext(pc, &pc_ctx) == 0 &&
        PCShellSetApply(pc, schur_shift_invert_pc_apply) == 0 &&
        VecCreateSeq(PETSC_COMM_SELF, n2, &xr) == 0 &&
        VecCreateSeq(PETSC_COMM_SELF, n2, &xi) == 0;

    if (!setup_ok) {
        cleanup();
        error = "solve_magnon_polaron_slepc_single_window: SLEPc EPS_GNHEP configuration failed";
        return false;
    }

    if (EPSSolve(eps) != 0) {
        cleanup();
        error = "solve_magnon_polaron_slepc_single_window: EPSSolve failed" +
                (pc_ctx.last_error.empty() ? "" : (": " + pc_ctx.last_error));
        return false;
    }

    PetscInt nconv = 0;
    EPSGetConverged(eps, &nconv);

    const double resid_accept = (modal_residual_tol > 0.0) ? modal_residual_tol : 1.0e-8;
    const int off_phi = pencil.n_q;
    const int off_p = pencil.n_q + pencil.n_phi;
    const int off_u = pencil.n_q + pencil.n_phi + pencil.n_p;
    const int off_v = pencil.n_aug();

    auto consider_candidate = [&](Complex omega_tilde, const std::vector<Complex> &z_cand) {
        double nrm2 = 0.0;
        for (const auto &v : z_cand) nrm2 += std::norm(v);
        if (!(nrm2 > 1.0e-22)) return;
        const Complex omega_phys = omega_tilde * pencil.scales.omega_ref_rad_s;
        if (!std::isfinite(omega_phys.real()) || !std::isfinite(omega_phys.imag())) return;
        if (omega_phys.real() <= 0.0) return;

        std::vector<Complex> qt(z_cand.begin(), z_cand.begin() + pencil.n_q);
        std::vector<Complex> phit(z_cand.begin() + off_phi, z_cand.begin() + off_p);
        std::vector<Complex> pt(z_cand.begin() + off_p, z_cand.begin() + off_u);
        std::vector<Complex> ut(z_cand.begin() + off_u, z_cand.begin() + off_v);
        std::vector<Complex> vt(z_cand.begin() + off_v, z_cand.end());

        UnscaledModeCertification cert =
            unscale_and_certify_mode(pencil, omega_phys, qt, phit, ut, &vt, pencil.n_p > 0 ? &pt : nullptr);
        if (!std::isfinite(cert.max_block_residual) || cert.max_block_residual > resid_accept) {
            return;
        }
        if (!is_duplicate_mode(out_modes, cert, pencil.scales)) {
            out_modes.push_back(std::move(cert));
        }
    };

    for (PetscInt i = 0; i < nconv; ++i) {
        PetscScalar kr = 0.0, ki = 0.0;
        if (EPSGetEigenpair(eps, i, &kr, &ki, xr, xi) != 0) continue;

        const PetscScalar *pxr = nullptr;
        const PetscScalar *pxi = nullptr;
        VecGetArrayRead(xr, &pxr);
        VecGetArrayRead(xi, &pxi);

        const Complex lam(static_cast<double>(kr), static_cast<double>(ki));
        if (std::abs(lam.imag()) <= 1.0e-12 * std::max(1.0, std::abs(lam.real()))) {
            std::vector<Complex> z(static_cast<size_t>(n_full));
            for (int k = 0; k < n_full; ++k) {
                z[static_cast<size_t>(k)] = Complex(static_cast<double>(pxr[k]),
                                                    static_cast<double>(pxr[n_full + k]));
            }
            consider_candidate(Complex(lam.real(), 0.0), z);
        } else {
            // Exact chiral projection from real-split eigenvector x = xr + i*xi:
            //   z_+ = (a_r - b_i) + i*(a_i + b_r)       with eigenvalue lam
            //   conj(z_-) = (a_r + b_i) - i*(a_i - b_r) with eigenvalue conj(lam).
            // For a complex pencil, both channels can contain physical modes of the same
            // requested operator. Each reconstructed vector is checked against that
            // original complex pencil; duplicate physical modes are removed below.
            std::vector<Complex> z_plus(static_cast<size_t>(n_full));
            std::vector<Complex> z_minus_conj(static_cast<size_t>(n_full));
            for (int k = 0; k < n_full; ++k) {
                const double ar = static_cast<double>(pxr[k]);
                const double br = static_cast<double>(pxr[n_full + k]);
                const double ai = static_cast<double>(pxi[k]);
                const double bi = static_cast<double>(pxi[n_full + k]);
                z_plus[static_cast<size_t>(k)] = Complex(ar - bi, ai + br);
                z_minus_conj[static_cast<size_t>(k)] = Complex(ar + bi, -(ai - br));
            }
            consider_candidate(lam, z_plus);
            consider_candidate(std::conj(lam), z_minus_conj);
        }

        VecRestoreArrayRead(xi, &pxi);
        VecRestoreArrayRead(xr, &pxr);
    }

    cleanup();

    std::sort(out_modes.begin(), out_modes.end(), [](const auto &a, const auto &b) {
        return a.frequency_hz < b.frequency_hz;
    });
    return true;
#endif
}

static bool solve_complete_lowest_cpu(const CoupledMagnonPolaronPencil &p, const MagnonPolaronEigenOptions &o,
                               MagnonPolaronEigenResult &out, std::string &err) {
    LowestDenseOps ops;
    ops.family = "lapack_complete_finite_spectrum";
    ops.solve = [](int n, int cols, std::vector<Complex> a, auto &rhs, auto &error) {
        std::vector<int> pivots(n);
        int info;
        zgesv_(&n, &cols, a.data(), &n, pivots.data(), rhs.data(), &n, &info);
        if (info) error = "Lowest LAPACK zgesv failed with INFO=" + std::to_string(info);
        return info == 0;
    };
    ops.gemm = [](int n, const auto &a, const auto &b, auto &ab, auto &) {
        const Complex one{1.0}, zero{};
        const char no = 'N';
        zgemm_(&no, &no, &n, &n, &n, &one, a.data(), &n, b.data(), &n, &zero, ab.data(), &n);
        return true;
    };
    ops.eig = [](int n, std::vector<Complex> a, auto &lambda, auto &vectors, auto &error) {
        const char no = 'N', yes = 'V';
        const int one = 1;
        int info, lwork = -1;
        Complex dummy{}, size{};
        std::vector<double> rwork(2 * n);
        zgeev_(&no, &yes, &n, a.data(), &n, lambda.data(), &dummy, &one, vectors.data(), &n,
               &size, &lwork, rwork.data(), &info);
        if (info != 0 || !(size.real() >= 2 * n) || size.real() > std::numeric_limits<int>::max()) {
            error = "Lowest LAPACK zgeev workspace query failed"; return false;
        }
        lwork = static_cast<int>(size.real());
        std::vector<Complex> work(lwork);
        zgeev_(&no, &yes, &n, a.data(), &n, lambda.data(), &dummy, &one, vectors.data(), &n,
               work.data(), &lwork, rwork.data(), &info);
        if (info) error = "Lowest LAPACK zgeev failed with INFO=" + std::to_string(info);
        return info == 0;
    };
    return solve_complete_lowest(p, o, ops, out, err);
}

bool solve_magnon_polaron_slepc(
    const CoupledMagnonPolaronPencil &pencil,
    const MagnonPolaronEigenOptions &opts,
#if defined(MFEM_USE_MPI)
    MPI_Comm comm,
#endif
    MagnonPolaronEigenResult &out_result,
    std::string &error)
{
    error.clear();
    out_result = {};
    out_result.solver_family = "slepc_eps_gnhep";

    int mpi_rank = 0;
    int mpi_size = 1;
#if defined(MFEM_USE_MPI)
    ensure_mpi_initialized();
    MPI_Comm_rank(comm, &mpi_rank);
    MPI_Comm_size(comm, &mpi_size);
#endif
    out_result.mpi_size = mpi_size;

    if (opts.lowest_positive) {
        auto inertia = [&](double w, const ComplexCsrMatrix *h, int &n, double &eval, std::string &err) {
            SylvesterInertiaResult in;
            if (!compute_lossless_sylvester_inertia_mumps(pencil, w,
#if defined(MFEM_USE_MPI)
                    comm,
#endif
                    in, err, h)) return false;
            n = static_cast<int>(in.nu_neg_herm);
            eval = in.evaluated_omega_rad_s;
            return true;
        };
        auto window = [&](const auto &o, auto &result, auto &err) {
            return solve_magnon_polaron_slepc(pencil, o,
#if defined(MFEM_USE_MPI)
                    comm,
#endif
                    result, err);
        };
        return solve_magnon_polaron_lowest(pencil, opts, inertia, window, solve_complete_lowest_cpu, out_result, error);
    }

    // Single-target non-windowed solve
    if (!opts.use_frequency_window) {
        std::vector<UnscaledModeCertification> modes;
        if (!solve_magnon_polaron_slepc_single_window(
                pencil,
                opts.target_omega_rad_s,
                opts.requested_mode_count,
                opts.modal_residual_tol,
                opts.slepc_tol,
                opts.max_slepc_iterations,
                modes,
                error)) {
            return false;
        }
        // Sort by proximity to target if more modes than requested were found, then ascending frequency
        if (static_cast<int>(modes.size()) > opts.requested_mode_count && opts.requested_mode_count > 0) {
            std::sort(modes.begin(), modes.end(), [&](const auto &a, const auto &b) {
                return std::abs(a.omega_rad_s.real() - opts.target_omega_rad_s) <
                       std::abs(b.omega_rad_s.real() - opts.target_omega_rad_s);
            });
            modes.resize(static_cast<size_t>(opts.requested_mode_count));
            std::sort(modes.begin(), modes.end(), [](const auto &a, const auto &b) {
                return a.frequency_hz < b.frequency_hz;
            });
        }
        out_result.modes = std::move(modes);
        out_result.window_count = 1;
        out_result.ok = true;
        return true;
    }

    // Frequency-windowed solve (with optional lossless HBAR Sylvester inertia slicing!)
    if (!(opts.omega_max_rad_s > opts.omega_min_rad_s) || !(opts.omega_min_rad_s > 0.0)) {
        error = "solve_magnon_polaron_slepc: frequency window requires 0 < omega_min < omega_max";
        return false;
    }

    if (opts.use_sylvester_inertia) {
        if (!compute_lossless_sylvester_inertia_mumps(
                pencil, opts.omega_min_rad_s,
#if defined(MFEM_USE_MPI)
                comm,
#endif
                out_result.min_inertia, error)) {
            return false;
        }
        if (!compute_lossless_sylvester_inertia_mumps(
                pencil, opts.omega_max_rad_s,
#if defined(MFEM_USE_MPI)
                comm,
#endif
                out_result.max_inertia, error)) {
            return false;
        }

        int null_dim = opts.certified_static_null_dim;
        if (null_dim < 0 && !compute_static_hessian_kernel_dim(
                pencil,
#if defined(MFEM_USE_MPI)
                comm,
#endif
                null_dim, error)) {
            return false;
        }
        out_result.static_hessian_null_dim = null_dim;
        out_result.base_inertia_matches_kernel =
            (out_result.min_inertia.nu_neg_herm == static_cast<int64_t>(pencil.n_alg() + null_dim));

        const int64_t total_modes = out_result.max_inertia.nu_neg_herm - out_result.min_inertia.nu_neg_herm;
        if (total_modes < 0) {
            error = "solve_magnon_polaron_slepc: non-monotone Sylvester inertia (" +
                    std::to_string(out_result.min_inertia.nu_neg_herm) + " -> " +
                    std::to_string(out_result.max_inertia.nu_neg_herm) + ")";
            return false;
        }
        out_result.sylvester_total_modes = static_cast<int>(total_modes);

        // Recursive Sylvester inertia bisection into leaf windows with <= max_modes_per_window modes
        struct SliceWindow {
            double w_lo;
            double w_hi;
            int64_t nu_lo;
            int64_t nu_hi;
        };
        std::vector<SliceWindow> pending;
        std::vector<SliceWindow> leaves;
        pending.push_back({
            out_result.min_inertia.evaluated_omega_rad_s,
            out_result.max_inertia.evaluated_omega_rad_s,
            out_result.min_inertia.nu_neg_herm,
            out_result.max_inertia.nu_neg_herm});

        const int max_per_win = std::max(2, opts.max_modes_per_window);
        const int max_bisections = std::max(64, 4 * static_cast<int>(total_modes) + 32);
        int bisection_count = 0;
        while (!pending.empty()) {
            if (bisection_count++ >= max_bisections) {
                error = "solve_magnon_polaron_slepc: Sylvester inertia bisection exceeded maximum subdivision "
                        "budget (" + std::to_string(max_bisections) + ") with pending windows remaining";
                return false;
            }
            const SliceWindow w = pending.back();
            pending.pop_back();
            const int64_t count = w.nu_hi - w.nu_lo;
            if (count <= 0) continue;
            if ((count <= max_per_win && (count <= 1 || w.w_hi <= 2.5 * w.w_lo)) ||
                (w.w_hi - w.w_lo) <= 1.0e-5 * w.w_hi) {
                leaves.push_back(w);
                continue;
            }
            const double w_mid = (w.w_lo > 0.0 && w.w_hi > 2.5 * w.w_lo)
                ? std::sqrt(w.w_lo * w.w_hi)
                : 0.5 * (w.w_lo + w.w_hi);
            SylvesterInertiaResult mid_in{};
            if (!compute_lossless_sylvester_inertia_mumps(
                    pencil, w_mid,
#if defined(MFEM_USE_MPI)
                    comm,
#endif
                    mid_in, error)) {
                return false;
            }
            pending.push_back({mid_in.evaluated_omega_rad_s, w.w_hi, mid_in.nu_neg_herm, w.nu_hi});
            pending.push_back({w.w_lo, mid_in.evaluated_omega_rad_s, w.nu_lo, mid_in.nu_neg_herm});
        }

        std::sort(leaves.begin(), leaves.end(), [](const SliceWindow &a, const SliceWindow &b) {
            return a.w_lo < b.w_lo;
        });

        // Solve each non-empty leaf window via SLEPc EPS_GNHEP, adaptively bisecting via
        // Sylvester inertia if a leaf window fails to recover all expected modes.
        std::vector<UnscaledModeCertification> collected;
        std::vector<SliceWindow> work_queue(leaves.rbegin(), leaves.rend());
        int adaptive_splits = 0;
        const int max_adaptive_splits = std::max(32, 4 * static_cast<int>(total_modes) + 16);
        int solved_leaves = 0;
        while (!work_queue.empty()) {
            const SliceWindow leaf = work_queue.back();
            work_queue.pop_back();
            const int expected = static_cast<int>(leaf.nu_hi - leaf.nu_lo);
            if (expected <= 0) continue;
            std::vector<UnscaledModeCertification> win_modes;

            const std::array<double, 5> shifts{{
                0.5 * (leaf.w_lo + leaf.w_hi),
                leaf.w_lo + 0.25 * (leaf.w_hi - leaf.w_lo),
                leaf.w_lo + 0.75 * (leaf.w_hi - leaf.w_lo),
                leaf.w_lo + 0.10 * (leaf.w_hi - leaf.w_lo),
                leaf.w_lo + 0.90 * (leaf.w_hi - leaf.w_lo),
            }};
            for (int s_idx = 0; s_idx < 5 && static_cast<int>(win_modes.size()) < expected; ++s_idx) {
                std::vector<UnscaledModeCertification> cand;
                if (!solve_magnon_polaron_slepc_single_window(
                        pencil,
                        shifts[static_cast<size_t>(s_idx)],
                        expected + (s_idx >= 3 ? 10 : 4),
                        opts.modal_residual_tol,
                        opts.slepc_tol,
                        opts.max_slepc_iterations,
                        cand,
                        error)) {
                    return false;
                }
                for (auto &m : cand) {
                    const double wr = m.omega_rad_s.real();
                    if (wr >= leaf.w_lo && wr <= leaf.w_hi &&
                        !is_duplicate_mode(win_modes, m, pencil.scales)) {
                        win_modes.push_back(std::move(m));
                    }
                }
            }
            if (static_cast<int>(win_modes.size()) < expected &&
                adaptive_splits < max_adaptive_splits &&
                (leaf.w_hi - leaf.w_lo) > 1.0e-6 * leaf.w_hi) {
                ++adaptive_splits;
                const double w_mid = (leaf.w_lo > 0.0 && leaf.w_hi > 2.0 * leaf.w_lo)
                    ? std::sqrt(leaf.w_lo * leaf.w_hi)
                    : 0.5 * (leaf.w_lo + leaf.w_hi);
                SylvesterInertiaResult mid_in{};
                if (!compute_lossless_sylvester_inertia_mumps(
                        pencil, w_mid,
#if defined(MFEM_USE_MPI)
                        comm,
#endif
                        mid_in, error)) {
                    return false;
                }
                if (mid_in.evaluated_omega_rad_s > leaf.w_lo &&
                    mid_in.evaluated_omega_rad_s < leaf.w_hi) {
                    work_queue.push_back({mid_in.evaluated_omega_rad_s, leaf.w_hi, mid_in.nu_neg_herm, leaf.nu_hi});
                    work_queue.push_back({leaf.w_lo, mid_in.evaluated_omega_rad_s, leaf.nu_lo, mid_in.nu_neg_herm});
                    continue;
                }
            }
            ++solved_leaves;
            for (auto &m : win_modes) {
                if (!is_duplicate_mode(collected, m, pencil.scales)) {
                    collected.push_back(std::move(m));
                }
            }
        }
        out_result.window_count = std::max(1, solved_leaves);

        std::sort(collected.begin(), collected.end(), [](const auto &a, const auto &b) {
            return a.frequency_hz < b.frequency_hz;
        });
        out_result.modes = std::move(collected);
        if (static_cast<int>(out_result.modes.size()) != out_result.sylvester_total_modes) {
            error = "solve_magnon_polaron_slepc: HBAR Sylvester count mismatch: inertia=" +
                    std::to_string(out_result.sylvester_total_modes) +
                    " vs SLEPc collected=" + std::to_string(out_result.modes.size());
            return false;
        }
        out_result.ok = true;
        return true;
    }

    // Damped / non-Sylvester multi-window sweep across [omega_min, omega_max]
    const int n_win = std::max(1, (opts.requested_mode_count + opts.max_modes_per_window - 1) /
                                      std::max(1, opts.max_modes_per_window));
    out_result.window_count = n_win;
    std::vector<UnscaledModeCertification> collected;
    for (int w = 0; w < n_win; ++w) {
        const double t = (static_cast<double>(w) + 0.5) / static_cast<double>(n_win);
        const double target = opts.omega_min_rad_s + t * (opts.omega_max_rad_s - opts.omega_min_rad_s);
        std::vector<UnscaledModeCertification> cand;
        if (!solve_magnon_polaron_slepc_single_window(
                pencil,
                target,
                opts.requested_mode_count + 2,
                opts.modal_residual_tol,
                opts.slepc_tol,
                opts.max_slepc_iterations,
                cand,
                error)) {
            return false;
        }
        for (auto &m : cand) {
            if (m.omega_rad_s.real() >= opts.omega_min_rad_s &&
                m.omega_rad_s.real() <= opts.omega_max_rad_s &&
                !is_duplicate_mode(collected, m, pencil.scales)) {
                collected.push_back(std::move(m));
            }
        }
    }
    std::sort(collected.begin(), collected.end(), [](const auto &a, const auto &b) {
        return a.frequency_hz < b.frequency_hz;
    });
    out_result.modes = std::move(collected);
    out_result.ok = true;
    (void)mpi_rank;
    return true;
}

bool solve_magnon_polaron_driven_cpu(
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
    out_result = {};
    out_result.cudss_npivots = -2;

    if (frequencies_hz.empty()) {
        error = "solve_magnon_polaron_driven_cpu: frequencies_hz is empty";
        return false;
    }
    if (pencil.n_aug() <= 0 || !(pencil.scales.omega_ref_rad_s > 0.0)) {
        error = "solve_magnon_polaron_driven_cpu: invalid or unscaled pencil";
        return false;
    }

    int mpi_size = 1;
#if defined(MFEM_USE_MPI)
    ensure_mpi_initialized();
    MPI_Comm_size(MPI_COMM_WORLD, &mpi_size);
#endif

#if defined(FULLMAG_WITH_MKL) && FULLMAG_WITH_MKL
    const bool use_mkl_pardiso = (mpi_size == 1);
#else
    const bool use_mkl_pardiso = false;
#endif

    const int n_aug = pencil.n_aug();
    const int columns = out_susceptibility ? 4 : 1;
    auto rhs = scaled_driven_rhs_columns(pencil, f_q_drive, f_u_drive, out_susceptibility != nullptr, f_phi_drive_opt);
    const CpuUnionImpedanceCsr ucsr = build_cpu_union_impedance_csr(pencil);
    const size_t nnz = ucsr.ja.size();
    std::vector<Complex> solution(static_cast<size_t>(n_aug));

    out_result.points.reserve(frequencies_hz.size());
    out_result.max_block_residual = 0.0;

    if (use_mkl_pardiso) {
        out_result.solver_family = "cpu_mkl_pardiso_mtype13";
        std::vector<double> vals(2u * nnz, 0.0);
        CpuMklPardisoSolver solver;

        for (size_t fi = 0; fi < frequencies_hz.size(); ++fi) {
            const double f_hz = frequencies_hz[fi];
            if (!std::isfinite(f_hz) || !(f_hz > 0.0)) {
                error = "solve_magnon_polaron_driven_cpu: non-positive or non-finite frequency";
                return false;
            }
            const double omega = kTwoPi * f_hz;
            const double w_s = omega / pencil.scales.omega_ref_rad_s;
            const Complex sigma_tilde(0.0, w_s);
            const Complex sigma2(-w_s * w_s, 0.0);

            for (size_t k = 0; k < nnz; ++k) {
                const Complex z = ucsr.L_val[k] + sigma_tilde * ucsr.B1_val[k] + sigma2 * ucsr.M2_val[k];
                vals[2u * k] = z.real();
                vals[2u * k + 1u] = z.imag();
            }

            if (fi == 0u) {
                if (!solver.factorize_csr(n_aug, 13, 0, ucsr.ia, ucsr.ja, vals, error)) {
                    error = "solve_magnon_polaron_driven_cpu: PARDISO factorize failed: " + error;
                    return false;
                }
            } else {
                if (!solver.refactorize_numeric(vals, error)) {
                    error = "solve_magnon_polaron_driven_cpu: PARDISO refactorize failed: " + error;
                    return false;
                }
            }

            UnscaledDrivenResponsePoint pt_res;
            for (int column = 0; column < columns; ++column) {
                if (!solver.solve_csr(reinterpret_cast<const double *>(rhs.data() + size_t(column) * n_aug),
                                      reinterpret_cast<double *>(solution.data()), error)) {
                    return false;
                }
                if (!certify_driven_column(pencil, omega, solution.data(), column, f_q_drive, f_u_drive,
                                           residual_tol, out_susceptibility ? out_susceptibility + 22 * fi : nullptr,
                                           pt_res, error, f_phi_drive_opt)) {
                    return false;
                }
            }
            out_result.max_block_residual = std::max(out_result.max_block_residual, pt_res.max_block_residual);
            out_result.points.push_back(std::move(pt_res));
        }

        out_result.ok = true;
        return true;
    }

#if defined(MFEM_USE_MPI) && defined(FULLMAG_FEM_HAS_MUMPS) && FULLMAG_FEM_HAS_MUMPS
    out_result.solver_family = "cpu_mumps_real_split";
    const int n2 = 2 * n_aug;
    std::vector<Complex> z_vals(nnz);
    mfem::Vector b_real(n2);
    mfem::Vector x_real(n2);

    MumpsElasticConfig mumps_cfg{};
    mumps_cfg.symmetry = MumpsSymmetryKind::Unsymmetric;
    mumps_cfg.use_blr = false;
    mumps_cfg.exact_sylvester_inertia = false;
    mumps_cfg.max_refinement_steps = 2;
    mumps_cfg.rel_tol = std::min(residual_tol, 1.0e-10);

    for (size_t fi = 0; fi < frequencies_hz.size(); ++fi) {
        const double f_hz = frequencies_hz[fi];
        if (!std::isfinite(f_hz) || !(f_hz > 0.0)) {
            error = "solve_magnon_polaron_driven_cpu: non-positive or non-finite frequency";
            return false;
        }
        const double omega = kTwoPi * f_hz;
        const double w_s = omega / pencil.scales.omega_ref_rad_s;
        const Complex sigma_tilde(0.0, w_s);
        const Complex sigma2(-w_s * w_s, 0.0);

        for (size_t k = 0; k < nnz; ++k) {
            z_vals[k] = ucsr.L_val[k] + sigma_tilde * ucsr.B1_val[k] + sigma2 * ucsr.M2_val[k];
        }

        mfem::SparseMatrix a_real_split = build_real_split_mfem_matrix(ucsr, z_vals);
        MpiMumpsElasticSolver mumps;
        std::string mumps_err;
        if (!mumps.factorize_sparse_matrix(MPI_COMM_WORLD, a_real_split, mumps_cfg, mumps_err)) {
            error = "solve_magnon_polaron_driven_cpu: MUMPS real-split factorize failed: " + mumps_err;
            return false;
        }

        UnscaledDrivenResponsePoint pt_res;
        for (int column = 0; column < columns; ++column) {
            const Complex *col_rhs = rhs.data() + static_cast<size_t>(column) * static_cast<size_t>(n_aug);
            double rhs_nrm2 = 0.0;
            for (int r = 0; r < n_aug; ++r) {
                const double re = col_rhs[r].real();
                const double im = col_rhs[r].imag();
                b_real[r] = re;
                b_real[n_aug + r] = im;
                rhs_nrm2 += re * re + im * im;
            }
            if (rhs_nrm2 == 0.0) {
                std::fill(solution.begin(), solution.end(), Complex{0.0, 0.0});
            } else {
                MumpsSolveDiagnostics diag{};
                if (!mumps.solve_replicated_vector(a_real_split, b_real, x_real, diag, mumps_err)) {
                    error = "solve_magnon_polaron_driven_cpu: MUMPS real-split solve failed: " + mumps_err;
                    return false;
                }
                for (int r = 0; r < n_aug; ++r) {
                    solution[static_cast<size_t>(r)] = Complex(x_real[r], x_real[n_aug + r]);
                }
            }
            if (!certify_driven_column(pencil, omega, solution.data(), column, f_q_drive, f_u_drive,
                                       residual_tol, out_susceptibility ? out_susceptibility + 22 * fi : nullptr,
                                       pt_res, error, f_phi_drive_opt)) {
                return false;
            }
        }
        out_result.max_block_residual = std::max(out_result.max_block_residual, pt_res.max_block_residual);
        out_result.points.push_back(std::move(pt_res));
    }

    out_result.ok = true;
    return true;
#else
    (void)rhs;
    (void)nnz;
    (void)columns;
    (void)solution;
    error = "solve_magnon_polaron_driven_cpu: neither Intel oneMKL PARDISO (np=1) nor MPI MUMPS "
            "is compiled into libfullmag_fem (mpi_size=" + std::to_string(mpi_size) + ")";
    return false;
#endif
}

bool solve_magnon_polaron_dense_reference(
    const CoupledMagnonPolaronPencil &pencil,
    double omega_min_rad_s,
    double omega_max_rad_s,
    std::vector<UnscaledModeCertification> &out_modes,
    std::string &error)
{
    error.clear();
    out_modes.clear();

    const int n = pencil.n_full();
    if (n <= 0 || !(pencil.scales.omega_ref_rad_s > 0.0)) {
        error = "solve_magnon_polaron_dense_reference: invalid pencil";
        return false;
    }

    ComplexCsrMatrix L_tilde, iB_tilde;
    pencil.build_scaled_4block_L_and_iB(L_tilde, iB_tilde);

    // Convert row-major dense to column-major for Fortran LAPACK zggev_
    const auto L_rm = L_tilde.to_dense_row_major();
    const auto B_rm = iB_tilde.to_dense_row_major();
    std::vector<Complex> A_cm(static_cast<size_t>(n) * static_cast<size_t>(n));
    std::vector<Complex> B_cm(static_cast<size_t>(n) * static_cast<size_t>(n));
    for (int r = 0; r < n; ++r) {
        for (int c = 0; c < n; ++c) {
            A_cm[static_cast<size_t>(c) * n + r] = L_rm[static_cast<size_t>(r) * n + c];
            B_cm[static_cast<size_t>(c) * n + r] = B_rm[static_cast<size_t>(r) * n + c];
        }
    }

    std::vector<Complex> alpha(static_cast<size_t>(n));
    std::vector<Complex> beta(static_cast<size_t>(n));
    std::vector<Complex> vr(static_cast<size_t>(n) * static_cast<size_t>(n));
    std::vector<double> rwork(static_cast<size_t>(8 * n), 0.0);
    Complex vl_dummy{0.0, 0.0};
    char jobvl = 'N';
    char jobvr = 'V';
    int ldvl = 1;
    int lwork = -1;
    int info = 0;
    Complex work_q{0.0, 0.0};

    zggev_(&jobvl, &jobvr, &n, A_cm.data(), &n, B_cm.data(), &n,
           alpha.data(), beta.data(), &vl_dummy, &ldvl, vr.data(), &n,
           &work_q, &lwork, rwork.data(), &info);
    lwork = std::max(1, static_cast<int>(work_q.real()));
    std::vector<Complex> work(static_cast<size_t>(lwork));
    zggev_(&jobvl, &jobvr, &n, A_cm.data(), &n, B_cm.data(), &n,
           alpha.data(), beta.data(), &vl_dummy, &ldvl, vr.data(), &n,
           work.data(), &lwork, rwork.data(), &info);
    if (info != 0) {
        error = "solve_magnon_polaron_dense_reference: zggev_ failed with info=" + std::to_string(info);
        return false;
    }

    const int off_phi = pencil.n_q;
    const int off_p = pencil.n_q + pencil.n_phi;
    const int off_u = pencil.n_q + pencil.n_phi + pencil.n_p;
    const int off_v = pencil.n_aug();

    for (int k = 0; k < n; ++k) {
        if (std::abs(beta[static_cast<size_t>(k)]) < 1.0e-12) continue;
        const Complex omega_tilde = alpha[static_cast<size_t>(k)] / beta[static_cast<size_t>(k)];
        const Complex omega_phys = omega_tilde * pencil.scales.omega_ref_rad_s;
        if (!std::isfinite(omega_phys.real()) || !std::isfinite(omega_phys.imag())) continue;
        if (omega_phys.real() < omega_min_rad_s || omega_phys.real() > omega_max_rad_s) continue;

        const Complex *col = &vr[static_cast<size_t>(k) * n];
        std::vector<Complex> qt(col, col + pencil.n_q);
        std::vector<Complex> phit(col + off_phi, col + off_p);
        std::vector<Complex> pt(col + off_p, col + off_u);
        std::vector<Complex> ut(col + off_u, col + off_v);
        std::vector<Complex> vt(col + off_v, col + n);
        UnscaledModeCertification cert =
            unscale_and_certify_mode(pencil, omega_phys, qt, phit, ut, &vt, pencil.n_p > 0 ? &pt : nullptr);
        if (cert.max_block_residual <= 1.0e-6) {
            out_modes.push_back(std::move(cert));
        }
    }

    std::sort(out_modes.begin(), out_modes.end(), [](const auto &a, const auto &b) {
        return a.frequency_hz < b.frequency_hz;
    });
    return true;
}

// ============================================================================
// High-Level C ABI v1 Runtime Entrypoint
// ============================================================================

// q and u have already been unscaled and certified by the requested native lane.
static bool write_harmonic_element_tensors(
    const HarmonicElementOperators &operators, const MechanicalSubMeshSpace &space,
    const std::vector<ElasticRegionMaterial> &materials, const UnscaledDrivenResponsePoint &point,
    bool damping, double *strain, double *stress, std::string &error,
    int n_phi_demag = 0, int n_phi_e = 0)
{
    const size_t count = space.mech_elem_to_parent.size();
    const size_t parent_count = space.n_parent_elements;
    if (operators.strain_u.n_rows != static_cast<int>(6 * count) ||
        operators.strain_u.n_cols != static_cast<int>(point.u.size()) ||
        (stress && (operators.material_index.size() != count ||
            operators.magnetic_stress_q.n_cols != static_cast<int>(point.q.size())))) {
        error = "inconsistent native harmonic element or reduced DOF map";
        return false;
    }
    std::vector<Complex> eps, sigma_mag, p_elem, sigma_piezo;
    operators.strain_u.spmv(point.u, eps);
    if (stress) {
        operators.magnetic_stress_q.spmv(point.q, sigma_mag);
        if (n_phi_e > 0 &&
            operators.piezo_stress_phi_e.n_rows == static_cast<int>(6 * count) &&
            operators.piezo_stress_phi_e.n_cols == n_phi_e) {
            if (static_cast<size_t>(n_phi_demag + n_phi_e) > point.phi.size()) {
                error = "inconsistent native harmonic piezoelectric potential vector size";
                return false;
            }
            std::vector<Complex> phi_e_vec(
                point.phi.begin() + static_cast<ptrdiff_t>(n_phi_demag),
                point.phi.begin() + static_cast<ptrdiff_t>(n_phi_demag + n_phi_e));
            operators.piezo_stress_phi_e.spmv(phi_e_vec, sigma_piezo);
        }
    }
    const bool use_th_stress = stress && !operators.pressure_p.empty() && !point.p.empty() &&
                               operators.pressure_p.n_rows == static_cast<int>(count) &&
                               operators.pressure_p.n_cols == static_cast<int>(point.p.size());
    if (use_th_stress) {
        operators.pressure_p.spmv(point.p, p_elem);
    }
    const bool has_piezo_stress_free = (stress && sigma_piezo.size() == 6 * count);
    const bool has_piezo_stress_dir = (stress && operators.piezo_stress_dirichlet.size() == 6 * count);
    if (strain) std::fill_n(strain, 12 * parent_count, 0.0);
    if (stress) std::fill_n(stress, 12 * parent_count, 0.0);
    for (size_t e = 0; e < count; ++e) {
        const size_t pe = space.mech_elem_to_parent[e];
        if (pe >= parent_count || (stress && operators.material_index[e] >= materials.size())) {
            error = "invalid native harmonic parent element or material index";
            return false;
        }
        for (size_t p = 0; p < 6; ++p) {
            const size_t idx = 2 * (6 * pe + p);
            auto store = [&](double *field, Complex value) {
                field[idx] = value.real(); field[idx + 1] = value.imag();
                return std::isfinite(value.real()) && std::isfinite(value.imag());
            };
            if (strain && !store(strain, (p < 3 ? 1.0 : 0.5) * eps[6 * e + p])) {
                error = "nonfinite FEM harmonic strain at parent element " + std::to_string(pe);
                return false;
            }
            if (stress) {
                const auto &mat = materials[operators.material_index[e]];
                const Mat6 &c_mat = use_th_stress ? mat.c_red_lab : mat.c_lab;
                Complex value = sigma_mag[6 * e + p];
                if (has_piezo_stress_free) value += sigma_piezo[6 * e + p];
                if (has_piezo_stress_dir) value += operators.piezo_stress_dirichlet[6 * e + p];
                for (size_t j = 0; j < 6; ++j) {
                    const double eta = (mat.has_kelvin_voigt ? mat.eta_lab[p][j] : 0.0) + mat.rayleigh_beta_s * c_mat[p][j];
                    value += Complex(c_mat[p][j], damping ? point.omega_rad_s * eta : 0.0) * eps[6 * e + j];
                }
                if (use_th_stress && p < 3) {
                    value -= p_elem[e];
                }
                if (!store(stress, value)) {
                    error = "nonfinite FEM harmonic stress at parent element " + std::to_string(pe);
                    return false;
                }
            }
        }
    }
    return true;
}

bool execute_coupled_magnon_polaron_api(
    fullmag::fem::Context &ctx,
    const fullmag_fem_magnon_polaron_desc_v1 &desc,
    uint64_t u0_value_count,
    const std::array<Complex, 3> &h_rf_a_m,
    double omega_min_rad_s,
    double omega_max_rad_s,
    bool include_damping,
    bool use_gpu,
    bool use_sylvester_inertia,
    uint32_t periodic_axis_mask,
    fullmag_fem_magnon_polaron_result_v1 &out,
    double *out_absorbed_power_w,
    double *out_mean_delta_u_re_im,
    double *out_disp_amplitude_m,
    uint32_t *out_mode_count_found,
    double *out_strain, double *out_stress, uint64_t tensor_capacity,
    std::string &error, int32_t *out_max_cudss_pivots,
    uint32_t *out_branch_ids, double *out_tracking_omega_ref_rad_s, double *out_susceptibility,
    const fullmag_fem_mechanics_v21_ext_v1 *v21,
    const fullmag_fem_mechanics_v22_ext_v1 *v22,
    const fullmag_fem_mechanics_piezo_ext_v1 *piezo,
    double *out_phi_e_re_im,
    uint64_t phi_e_capacity,
    const fullmag_fem_dispersive_nep_options_v1 *dispersive_nep_options,
    fullmag_fem_dispersive_nep_certificate_v1 *dispersive_nep_certificate)
{
    error.clear();
    if (out_max_cudss_pivots) *out_max_cudss_pivots = -2;

    if (desc.abi_version != FULLMAG_FEM_MECHANICS_DESC_V1_ABI_VERSION ||
        desc.struct_size != sizeof(fullmag_fem_magnon_polaron_desc_v1)) {
        error = "fullmag_fem_solve_coupled_magnon_polaron: descriptor ABI version/size mismatch";
        return false;
    }
    if (desc.mechanics == nullptr || desc.mechanics->region_count == 0u || desc.mechanics->regions == nullptr) {
        error = "fullmag_fem_solve_coupled_magnon_polaron: mechanics descriptor with >= 1 elastic region is required";
        return false;
    }
    if (desc.m0_nodal_soa == nullptr) {
        error = "fullmag_fem_solve_coupled_magnon_polaron: certified equilibrium m0_nodal_soa pointer is null";
        return false;
    }
    if (desc.u0_mech_nodal == nullptr) {
        error = "fullmag_fem_solve_coupled_magnon_polaron: certified equilibrium u0_mech_nodal pointer is null "
                "(strict EquilibriumMechanicalStateIR required)";
        return false;
    }

    const auto &mech_desc = *desc.mechanics;
    if (mech_desc.abi_version != FULLMAG_FEM_MECHANICS_DESC_V1_ABI_VERSION ||
        mech_desc.struct_size != sizeof(fullmag_fem_mechanics_desc_v1)) {
        error = "fullmag_fem_solve_coupled_magnon_polaron: mechanics descriptor ABI version/size mismatch";
        return false;
    }

    std::vector<SchoenbergInterfaceSpec> schoenberg_specs;
    bool use_taylor_hood_spectral = false;
    if (v22 != nullptr) {
        if (v22->abi_version != FULLMAG_FEM_MECHANICS_V22_EXT_ABI_VERSION ||
            v22->struct_size != sizeof(fullmag_fem_mechanics_v22_ext_v1)) {
            error = "fullmag_fem_solve_coupled_magnon_polaron_v22_v1: v22 mechanics extension ABI version/size mismatch";
            return false;
        }
        if (v22->kinematics == FULLMAG_FEM_KINEMATICS_GREEN_LAGRANGE) {
            error = "green_lagrange_spectral_unsupported_without_equilibrium_tangent: finite-strain "
                    "green_lagrange kinematics is unsupported in coupled FEM frequency-domain spectral solver";
            return false;
        }
        if (v22->region_kinematics_count > 0u && v22->region_kinematics == nullptr) {
            error = "fullmag_fem_solve_coupled_magnon_polaron_v22_v1: region_kinematics pointer is null with non-zero count";
            return false;
        }
        if (v22->region_kinematics != nullptr) {
            for (uint64_t ri = 0; ri < v22->region_kinematics_count; ++ri) {
                if (v22->region_kinematics[ri].kinematics == FULLMAG_FEM_KINEMATICS_GREEN_LAGRANGE) {
                    error = "green_lagrange_spectral_unsupported_without_equilibrium_tangent: finite-strain "
                            "green_lagrange region kinematics is unsupported in coupled FEM spectral solver";
                    return false;
                }
            }
        }
        if (v22->interface_count > 0u && v22->interfaces == nullptr) {
            error = "fullmag_fem_solve_coupled_magnon_polaron_v22_v1: interfaces pointer is null with non-zero count";
            return false;
        }
        schoenberg_specs.reserve(static_cast<size_t>(v22->interface_count));
        for (uint64_t ii = 0; ii < v22->interface_count; ++ii) {
            SchoenbergInterfaceSpec spec{};
            if (!parse_schoenberg_interface_abi(v22->interfaces[ii], spec, error)) {
                return false;
            }
            schoenberg_specs.push_back(spec);
        }
        use_taylor_hood_spectral = (v22->enable_taylor_hood_spectral != 0u);
    }

    if (v21 != nullptr) {
        if (v21->abi_version != FULLMAG_FEM_MECHANICS_V21_EXT_ABI_VERSION ||
            v21->struct_size != sizeof(fullmag_fem_mechanics_v21_ext_v1)) {
            error = "fullmag_fem_solve_coupled_magnon_polaron: v21 mechanics extension ABI version/size mismatch";
            return false;
        }
        if (v21->region_physics_count > 0u && v21->region_physics == nullptr) {
            error = "fullmag_fem_solve_coupled_magnon_polaron: v21 region_physics pointer is null with non-zero count";
            return false;
        }
        if (v21->use_taylor_hood_p2_p1 != 0u) {
            if (v22 != nullptr) {
                use_taylor_hood_spectral = true;
            } else {
                error = "fem_coupled_spectral_taylor_hood_unsupported: mixed Taylor-Hood P2/P1 requires v22 spectral entrypoint";
                return false;
            }
        }
    }

    if (piezo != nullptr) {
        if (piezo->abi_version != FULLMAG_FEM_MECHANICS_PIEZO_EXT_ABI_VERSION ||
            piezo->struct_size != sizeof(fullmag_fem_mechanics_piezo_ext_v1)) {
            error = "fullmag_fem_solve_coupled_magnon_polaron: piezoelectric extension ABI version/size mismatch";
            return false;
        }
        if (piezo->region_piezo_count > 0u && piezo->region_piezo == nullptr) {
            error = "fullmag_fem_solve_coupled_magnon_polaron: piezo region_piezo pointer is null with non-zero count";
            return false;
        }
        if (piezo->electric_bc_count > 0u && piezo->electric_bcs == nullptr) {
            error = "fullmag_fem_solve_coupled_magnon_polaron: piezo electric_bcs pointer is null with non-zero count";
            return false;
        }
        if (piezo->env_table_len > 0u && (piezo->env_times_s == nullptr || piezo->env_values == nullptr)) {
            error = "fullmag_fem_solve_coupled_magnon_polaron: piezo env table pointer is null with non-zero count";
            return false;
        }
        if (piezo->potential_order != 1u) {
            error = "fem_coupled_spectral_piezo_potential_order_unsupported: coupled FEM frequency-domain "
                    "spectral piezoelectricity currently supports P1 potential_order=1 only (got " +
                    std::to_string(piezo->potential_order) + ")";
            return false;
        }
    }

    if (out_phi_e_re_im != nullptr) {
        const uint64_t slots = (desc.freq_count > 0u)
            ? static_cast<uint64_t>(desc.freq_count)
            : static_cast<uint64_t>(std::max<uint32_t>(1u, desc.k_point_count)) *
              static_cast<uint64_t>(std::max<uint32_t>(1u, desc.requested_mode_count));
        if (!ctx.mesh.n_nodes || !slots ||
            ctx.mesh.n_nodes > phi_e_capacity / (2ull * slots) ||
            ctx.mesh.n_nodes > std::numeric_limits<size_t>::max() / sizeof(double) / (2ull * slots)) {
            error = "fullmag_fem_solve_coupled_magnon_polaron: out_phi_e_re_im requires 2*n_nodes doubles per frequency/mode slot";
            return false;
        }
    } else if (phi_e_capacity != 0u) {
        error = "fullmag_fem_solve_coupled_magnon_polaron: phi_e_capacity is non-zero while out_phi_e_re_im is null";
        return false;
    }

    const bool tensor_fields = out_strain || out_stress;
    if ((tensor_fields && (!desc.freq_count || !ctx.mesh.n_elements ||
             ctx.mesh.n_elements > tensor_capacity / (12ull * desc.freq_count) ||
             ctx.mesh.n_elements > std::numeric_limits<size_t>::max() / sizeof(double) / (12ull * desc.freq_count))) ||
        (!tensor_fields && tensor_capacity)) {
        error = "harmonic element tensors require a driven sweep and 12 doubles per parent element per frequency";
        return false;
    }
    // Fail-closed C3 checks: never silently downgrade or ignore unsupported active physics!
    if (desc.waveguide_2p5d_axis_z != 0u) {
        error = "fullmag_fem_solve_coupled_magnon_polaron: 2.5D cross-section waveguide E2E C ABI dispatch "
                "requires a 2D cross-section mesh context (not yet wired to 3D MeshIR; use kernel API "
                "assemble_waveguide_2p5d_template / fem-magnon-polaron-probe)";
        return false;
    }
    if (ctx.base_plan.fe_order != 1u ||
        (!use_taylor_hood_spectral && mech_desc.displacement_order != 1u) ||
        (use_taylor_hood_spectral && mech_desc.displacement_order != 2u)) {
        error = "fullmag_fem_solve_coupled_magnon_polaron: unsupported FE order combination "
                "(got displacement_order=" + std::to_string(mech_desc.displacement_order) +
                ", mesh fe_order=" + std::to_string(ctx.base_plan.fe_order) +
                ", taylor_hood_spectral=" + std::to_string(use_taylor_hood_spectral ? 1 : 0) + ")";
        return false;
    }
    if (ctx.dmi.interfacial_enabled || ctx.dmi.bulk_enabled || ctx.dmi.rotated_interfacial_enabled) {
        error = "fullmag_fem_solve_coupled_magnon_polaron: interfacial/bulk/rotated DMI is not yet "
                "assembled in the coupled magnon-polaron spectral operator A_qq(k)";
        return false;
    }
    if (ctx.demag.enabled && ctx.demag.realization == FULLMAG_FEM_DEMAG_FREDKIN_KOEHLER) {
        error = "fullmag_fem_solve_coupled_magnon_polaron: hybrid Fredkin-Koehler FEM-BEM demagnetization "
                "is not supported by the airbox coupled magnon-polaron spectral pencil; use airbox_dirichlet "
                "or airbox_robin";
        return false;
    }

    // 1. Import ElasticRegionMaterial list from mechanics descriptor + Context magnetic defaults
    const double default_ms = ctx.material_fields.material.saturation_magnetisation;
    const double default_ku1 = ctx.anisotropy.uniaxial_enabled ? ctx.anisotropy.uniaxial_Ku : 0.0;
    const double default_ku2 = ctx.anisotropy.uniaxial_enabled ? ctx.anisotropy.uniaxial_Ku2 : 0.0;
    const Vec3 default_ea{
        ctx.anisotropy.uniaxial_axis[0],
        ctx.anisotropy.uniaxial_axis[1],
        ctx.anisotropy.uniaxial_axis[2],
    };
    const double default_kc1 = ctx.anisotropy.cubic_enabled ? ctx.anisotropy.cubic_Kc1 : 0.0;

    std::set<uint32_t> ctx_mag_markers;
    for (size_t e = 0; e < ctx.mesh.cell_markers.size() && e < ctx.mesh.magnetic_element_mask.size(); ++e) {
        if (ctx.mesh.magnetic_element_mask[e] != 0u && ctx.mesh.cell_markers[e] != 0u) {
            ctx_mag_markers.insert(ctx.mesh.cell_markers[e]);
        }
    }
    std::set<uint32_t> v21_fm_markers;
    if (v21 != nullptr && v21->region_physics != nullptr) {
        for (uint64_t ri = 0; ri < v21->region_physics_count; ++ri) {
            const auto &rp = v21->region_physics[ri];
            if (rp.include_barnett_gyromagnetic != 0u || rp.include_shape_rotation != 0u) {
                v21_fm_markers.insert(rp.cell_marker);
            }
        }
    }

    std::vector<uint32_t> mech_markers;
    std::set<uint32_t> fm_markers;
    std::vector<ElasticRegionMaterial> materials;
    materials.reserve(static_cast<size_t>(mech_desc.region_count));
    for (uint64_t i = 0; i < mech_desc.region_count; ++i) {
        const auto &rd = mech_desc.regions[i];
        const bool has_b = (rd.b_mel_constants_pa[0] != 0.0 || rd.b_mel_constants_pa[1] != 0.0 ||
                            rd.b_mel_constants_pa[2] != 0.0 || rd.b_mel_constants_pa[3] != 0.0);
        const bool is_fm = (ctx_mag_markers.find(rd.cell_marker) != ctx_mag_markers.end()) ||
                           has_b || (rd.include_lattice_rotation != 0u) ||
                           (v21_fm_markers.find(rd.cell_marker) != v21_fm_markers.end());
        ElasticRegionMaterial mat{};
        if (!import_elastic_region_material(
                rd, is_fm, default_ms, default_ku1, default_ku2, default_ea, default_kc1, mat, error)) {
            return false;
        }
        if (mat.is_ferromagnet && ctx.anisotropy.cubic_enabled) {
            mat.set_magnetic_cubic_frame(ctx.anisotropy.cubic_Kc2, ctx.anisotropy.cubic_Kc3,
                ctx.anisotropy.cubic_axis1, ctx.anisotropy.cubic_axis2);
        }
        mech_markers.push_back(mat.element_marker);
        if (mat.is_ferromagnet) {
            fm_markers.insert(mat.element_marker);
        }
        materials.push_back(std::move(mat));
    }

    if (v21 != nullptr && v21->region_physics_count > 0u) {
        const double plan_gamma0 = (ctx.material_fields.material.gyromagnetic_ratio > 0.0)
            ? ctx.material_fields.material.gyromagnetic_ratio
            : 2.211e5;
        const double plan_alpha = ctx.material_fields.material.damping;
        for (uint64_t ri = 0; ri < v21->region_physics_count; ++ri) {
            const auto &rp = v21->region_physics[ri];
            auto it = std::find_if(materials.begin(), materials.end(), [&](const ElasticRegionMaterial &m) {
                return m.element_marker == rp.cell_marker;
            });
            if (it == materials.end()) {
                error = "fullmag_fem_solve_coupled_magnon_polaron: v21 region_physics references unknown cell_marker " +
                        std::to_string(rp.cell_marker);
                return false;
            }
            ElasticRegionMaterial &mat = *it;
            mat.include_barnett_gyromagnetic = (rp.include_barnett_gyromagnetic != 0u);
            mat.include_shape_rotation = (rp.include_shape_rotation != 0u);
            mat.gamma0_m_a_s = plan_gamma0;
            mat.alpha_llg = plan_alpha;

            const double nx = rp.shape_normal_lab[0];
            const double ny = rp.shape_normal_lab[1];
            const double nz = rp.shape_normal_lab[2];
            const bool finite_n = std::isfinite(nx) && std::isfinite(ny) && std::isfinite(nz);
            const double n_norm = finite_n ? std::sqrt(nx * nx + ny * ny + nz * nz) : 0.0;
            if (mat.include_shape_rotation) {
                if (!finite_n || !(n_norm > 1.0e-12)) {
                    error = "fullmag_fem_solve_coupled_magnon_polaron: v21 shape_normal_lab must be finite with norm > 1e-12 when include_shape_rotation is enabled";
                    return false;
                }
                mat.shape_normal_lab = {nx / n_norm, ny / n_norm, nz / n_norm};
            } else if (finite_n && n_norm > 1.0e-12) {
                mat.shape_normal_lab = {nx / n_norm, ny / n_norm, nz / n_norm};
            } else {
                mat.shape_normal_lab = {0.0, 0.0, 1.0};
            }
        }
    }

    // 2. Build MechanicalSubMeshSpace (with optional Schoenberg interface splitting) and resolve BCs
    const int disp_order = use_taylor_hood_spectral ? 2 : 1;
    MechanicalSubMeshSpace mech_space;
    if (!mech_space.build_from_parent(
            ctx.mesh, mech_markers, fm_markers, disp_order, error, schoenberg_specs)) {
        return false;
    }

    mfem::H1_FECollection u_fec(disp_order, 3);
    mfem::FiniteElementSpace u_fespace(mech_space.submesh.get(), &u_fec, 3, mfem::Ordering::byVDIM);
    std::vector<fullmag_fem_mech_bc_desc_v1> bcs_vec;
    if (mech_desc.boundary_condition_count > 0u && mech_desc.boundary_conditions != nullptr) {
        bcs_vec.assign(
            mech_desc.boundary_conditions,
            mech_desc.boundary_conditions + mech_desc.boundary_condition_count);
    }
    MechanicalConstraintSet constraints{};
    if (!mech_space.resolve_boundary_conditions(u_fespace, bcs_vec, constraints, error)) {
        return false;
    }
    // Fail-closed C3 checks on mechanical boundary conditions not yet assembled into spectral K_uu/D_uu:
    if (!constraints.general_roller_constraints.empty()) {
        error = "fullmag_fem_solve_coupled_magnon_polaron: oblique RollerSymmetry constraints are not yet "
                "supported in the coupled spectral pencil (only cardinal-axis RollerSymmetry / Clamped / Free)";
        return false;
    }
    if (!constraints.lk_bdr_elems.empty()) {
        error = "fullmag_fem_solve_coupled_magnon_polaron: Lysmer-Kuhlemeyer absorbing boundary conditions "
                "are not yet assembled in the coupled spectral pencil";
        return false;
    }
    if (!constraints.pml_bdr_elems.empty()) {
        error = "fullmag_fem_solve_coupled_magnon_polaron: ADE-CFS-PML absorbing boundaries are not yet "
                "assembled in the coupled spectral pencil";
        return false;
    }

    // Validate length and finiteness of equilibrium u0 (supports both mech-submesh & parent-node indexing)
    const size_t n_u0_mech = 3u * static_cast<size_t>(mech_space.n_mech_vertices);
    const size_t n_u0_parent = 3u * static_cast<size_t>(ctx.mesh.n_nodes);
    std::vector<double> u0_mech_buf(n_u0_mech, 0.0);
    if (u0_value_count == 0u || u0_value_count == static_cast<uint64_t>(n_u0_mech)) {
        for (size_t i = 0; i < n_u0_mech; ++i) {
            if (!std::isfinite(desc.u0_mech_nodal[i])) {
                error = "fullmag_fem_solve_coupled_magnon_polaron: non-finite entry in equilibrium u0_mech_nodal";
                return false;
            }
            u0_mech_buf[i] = desc.u0_mech_nodal[i];
        }
    } else if (u0_value_count == static_cast<uint64_t>(n_u0_parent)) {
        for (size_t i = 0; i < n_u0_parent; ++i) {
            if (!std::isfinite(desc.u0_mech_nodal[i])) {
                error = "fullmag_fem_solve_coupled_magnon_polaron: non-finite entry in equilibrium u0_mech_nodal";
                return false;
            }
        }
        for (uint32_t mv = 0; mv < mech_space.n_mech_vertices; ++mv) {
            const uint32_t pv = mech_space.mech_vertex_to_parent[mv];
            for (int c = 0; c < 3; ++c) {
                u0_mech_buf[3u * mv + static_cast<size_t>(c)] =
                    desc.u0_mech_nodal[3u * pv + static_cast<size_t>(c)];
            }
        }
    } else {
        error = "fullmag_fem_solve_coupled_magnon_polaron: equilibrium u0_mech_nodal length mismatch (got " +
                std::to_string(u0_value_count) + ", expected " + std::to_string(n_u0_mech) +
                " or " + std::to_string(n_u0_parent) + ")";
        return false;
    }

    // Common magnetic assembly parameters from Context
    MagnonPolaron3DAssemblyOptions base_opts{};
    base_opts.use_taylor_hood_p2_p1 = use_taylor_hood_spectral;
    base_opts.gamma0_m_a_s = (ctx.material_fields.material.gyromagnetic_ratio > 0.0)
        ? ctx.material_fields.material.gyromagnetic_ratio
        : 2.211e5;
    base_opts.alpha_uniform = include_damping ? ctx.material_fields.material.damping : 0.0;
    base_opts.aex_uniform_j_m = ctx.exchange.enabled ? ctx.material_fields.material.exchange_stiffness : 0.0;
    if (ctx.zeeman.has_external_field) {
        base_opts.h_ext_a_m = ctx.zeeman.external_field_am;
    }
    base_opts.include_demag = ctx.demag.enabled;
    if (ctx.demag.enabled) {
        // C1: Evaluate static equilibrium demagnetizing field H_demag0(m0) so
        // mu0 * Ms * (m0 . H_demag0) enters H_parallel, AND configure outer BCs on P_phi!
        const size_t n_nodes_demag = static_cast<size_t>(ctx.mesh.n_nodes);
        std::vector<double> m0_aos(3u * n_nodes_demag, 0.0);
        for (size_t i = 0; i < n_nodes_demag; ++i) {
            m0_aos[3u * i + 0u] = desc.m0_nodal_soa[i];
            m0_aos[3u * i + 1u] = desc.m0_nodal_soa[n_nodes_demag + i];
            m0_aos[3u * i + 2u] = desc.m0_nodal_soa[2u * n_nodes_demag + i];
        }
        std::vector<double> h_demag0_aos;
        double static_demag_energy = 0.0;
        if (!compute_fresh_demag_field_for_magnetization(
                ctx, m0_aos, h_demag0_aos, static_demag_energy, false, nullptr, error)) {
            error = "fullmag_fem_solve_coupled_magnon_polaron: failed to compute static H_demag0(m0): " + error;
            return false;
        }
        if (h_demag0_aos.size() != 3u * n_nodes_demag) {
            error = "fullmag_fem_solve_coupled_magnon_polaron: static H_demag0 size mismatch";
            return false;
        }
        base_opts.h_demag0_soa.assign(3u * n_nodes_demag, 0.0);
        for (size_t i = 0; i < n_nodes_demag; ++i) {
            base_opts.h_demag0_soa[i] = h_demag0_aos[3u * i + 0u];
            base_opts.h_demag0_soa[n_nodes_demag + i] = h_demag0_aos[3u * i + 1u];
            base_opts.h_demag0_soa[2u * n_nodes_demag + i] = h_demag0_aos[3u * i + 2u];
        }

        // MechanicalSubMeshSpace::build attaches raw canonical facet_markers directly as
        // boundary attributes on mech_space.owned_parent_mesh (see fem_mechanical_mesh.cpp:383).
        const auto canonical_selector = ctx.poisson_demag.boundary_marker;
        base_opts.airbox_outer_bdr_attr = (!ctx.mesh.facet_types.empty() &&
            canonical_selector > 0 &&
            canonical_selector <= static_cast<int64_t>(std::numeric_limits<int>::max()))
            ? static_cast<int>(canonical_selector)
            : 0;
        base_opts.periodic_bdr_attrs.clear();
        for (uint32_t pm : ctx.mesh.periodic_boundary_marker_set) {
            if (pm > 0u && pm <= static_cast<uint32_t>(std::numeric_limits<int>::max())) {
                base_opts.periodic_bdr_attrs.push_back(static_cast<int>(pm));
            }
        }

        if (ctx.demag.realization == FULLMAG_FEM_DEMAG_AIRBOX_DIRICHLET) {
            base_opts.airbox_dirichlet_outer = true;
            base_opts.airbox_robin_beta = 0.0;
        } else if (ctx.demag.realization == FULLMAG_FEM_DEMAG_AIRBOX_ROBIN) {
            base_opts.airbox_dirichlet_outer = false;
            base_opts.airbox_robin_beta =
                (ctx.poisson_demag.robin_effective_beta > 0.0) ? ctx.poisson_demag.robin_effective_beta : 0.0;
        } else {
            error = "fullmag_fem_solve_coupled_magnon_polaron: unsupported demag realization=" +
                    std::to_string(ctx.demag.realization);
            return false;
        }
    }
    base_opts.include_damping = include_damping;
    base_opts.periodic_axis_mask = periodic_axis_mask;
    base_opts.nodal_ms = ctx.material_fields.Ms_field;
    if (ctx.anisotropy.uniaxial_enabled) {
        base_opts.nodal_ku = {ctx.material_fields.Ku_field, ctx.material_fields.Ku2_field};
        base_opts.nodal_easy_axis = {ctx.anisotropy.uniaxial_axis_x_field,
            ctx.anisotropy.uniaxial_axis_y_field, ctx.anisotropy.uniaxial_axis_z_field};
    }
    if (ctx.anisotropy.cubic_enabled) {
        base_opts.nodal_kc = {ctx.material_fields.Kc1_field, ctx.material_fields.Kc2_field, ctx.material_fields.Kc3_field};
    }
    base_opts.nodal_aex = ctx.exchange.enabled ? ctx.material_fields.A_field : std::vector<double>{};
    base_opts.nodal_alpha = include_damping ? ctx.material_fields.alpha_field : std::vector<double>{};
    base_opts.piezo_ext = piezo;

    const double resid_tol = (desc.modal_residual_tol > 0.0) ? desc.modal_residual_tol : 1.0e-8;

    // ------------------------------------------------------------------------
    // Mode A: Driven Frequency Response (desc.freq_count > 0)
    // ------------------------------------------------------------------------
    if (desc.freq_count > 0u) {
        if (desc.frequencies_hz == nullptr) {
            error = "fullmag_fem_solve_coupled_magnon_polaron: frequencies_hz is null while freq_count > 0";
            return false;
        }
        if (desc.k_point_count > 1u) {
            error = "fullmag_fem_solve_coupled_magnon_polaron: driven FrequencyResponse supports at most "
                    "1 k-point per sweep (got k_point_count=" +
                    std::to_string(desc.k_point_count) + ")";
            return false;
        }
        std::vector<double> freqs(desc.frequencies_hz, desc.frequencies_hz + desc.freq_count);
        double f_mid = 0.0;
        for (double f : freqs) f_mid += f;
        f_mid /= static_cast<double>(freqs.size());

        MagnonPolaron3DAssemblyOptions opts = base_opts;
        if (desc.k_point_count > 0u && desc.k_vectors_rad_per_m != nullptr) {
            opts.k_rad_per_m = {
                desc.k_vectors_rad_per_m[0],
                desc.k_vectors_rad_per_m[1],
                desc.k_vectors_rad_per_m[2],
            };
        }
        opts.target_omega_rad_s = (desc.target_omega_rad_s > 0.0)
            ? desc.target_omega_rad_s
            : (kTwoPi * std::max(1.0e6, f_mid));

        opts.assemble_uniform_rf = out_susceptibility || h_rf_a_m[0] != Complex{} ||
                                   h_rf_a_m[1] != Complex{} || h_rf_a_m[2] != Complex{};
        HarmonicElementOperators element_fields{};
        element_fields.need_stress = out_stress != nullptr;
        if (tensor_fields) opts.harmonic_elements = &element_fields;
        CoupledMagnonPolaronPencil pencil;
        if (!assemble_coupled_magnon_polaron_3d(
                ctx.mesh, mech_space, materials, constraints,
                desc.m0_nodal_soa, u0_mech_buf.data(), opts, pencil, error)) {
            return false;
        }

        std::vector<fullmag_fem_acoustic_drive_desc_v1> drives_vec;
        if (mech_desc.acoustic_drive_count > 0u && mech_desc.acoustic_drives != nullptr) {
            drives_vec.assign(mech_desc.acoustic_drives,
                              mech_desc.acoustic_drives + mech_desc.acoustic_drive_count);
        }

        std::vector<Complex> f_q_drive, f_u_drive, f_phi_drive;
        if (!assemble_coupled_driven_rhs_3d(
                mech_space, pencil, h_rf_a_m, drives_vec,
                f_q_drive, f_u_drive, error, &f_phi_drive)) {
            return false;
        }

        if (out_susceptibility && (pencil.n_q == 0 || !(pencil.uniform_rf.magnetic_volume_m3 > 0.0))) {
            error = "coupled susceptibility requires a nonempty magnetic volume";
            return false;
        }
        MagnonPolaronDrivenResult dres{};
        if (use_gpu) {
#if FULLMAG_HAS_CUDA_RUNTIME && defined(FULLMAG_FEM_CUDSS_ENABLED) && FULLMAG_FEM_CUDSS_ENABLED
            if (!gpu::solve_magnon_polaron_driven_gpu_cudss(
                    pencil, freqs, f_q_drive, f_u_drive, resid_tol, dres, error, out_susceptibility, &f_phi_drive)) {
                return false;
            }
#else
            error = "fullmag_fem_solve_coupled_magnon_polaron: GPU cuDSS driven solver unavailable in build";
            return false;
#endif
        } else {
            if (!solve_magnon_polaron_driven_cpu(
                    pencil, freqs, f_q_drive, f_u_drive, resid_tol, dres, error, out_susceptibility, &f_phi_drive)) {
                return false;
            }
        }

        const size_t n_parent = static_cast<size_t>(ctx.mesh.n_nodes);
        const size_t n_mech = static_cast<size_t>(mech_space.n_mech_vertices);
        if (out_max_cudss_pivots) *out_max_cudss_pivots = dres.cudss_npivots;
        // Stride in out_modes_q_u_re_im per frequency point:
        //   2 * (2 * n_parent [tangent q1,q2 complex] + 3 * n_parent [delta_u_xyz on parent nodes]) doubles!
        const size_t stride_doubles = 10u * n_parent;

        for (size_t fi = 0; fi < dres.points.size(); ++fi) {
            const auto &pt = dres.points[fi];
            if (tensor_fields) {
                const size_t offset = fi * 12 * static_cast<size_t>(mech_space.n_parent_elements);
                if (!write_harmonic_element_tensors(element_fields, mech_space, materials, pt, include_damping,
                        out_strain ? out_strain + offset : nullptr, out_stress ? out_stress + offset : nullptr, error,
                        pencil.n_phi_demag, pencil.n_phi_e)) return false;
            }
            if (out.out_omega_re_rad_s != nullptr) out.out_omega_re_rad_s[fi] = pt.omega_rad_s;
            if (out.out_omega_im_rad_s != nullptr) out.out_omega_im_rad_s[fi] = 0.0;
            if (out.out_max_block_residual != nullptr) out.out_max_block_residual[fi] = pt.max_block_residual;
            if (out_absorbed_power_w != nullptr) out_absorbed_power_w[fi] = pt.absorbed_power_w;

            // Compute displacement amplitude & mean complex displacement across mech vertices (P1 projection for P2)
            double max_u = 0.0;
            std::array<Complex, 3> mean_u{{{0.0, 0.0}, {0.0, 0.0}, {0.0, 0.0}}};
            for (size_t mv = 0; mv < n_mech; ++mv) {
                const int sd = (mv < pencil.u_vertex_to_scalar_dof.size() && pencil.u_vertex_to_scalar_dof[mv] >= 0)
                    ? pencil.u_vertex_to_scalar_dof[mv]
                    : static_cast<int>(mv);
                if (3u * static_cast<size_t>(sd) + 2u >= pt.u_full.size()) continue;
                const Complex ux = pt.u_full[3u * static_cast<size_t>(sd) + 0u];
                const Complex uy = pt.u_full[3u * static_cast<size_t>(sd) + 1u];
                const Complex uz = pt.u_full[3u * static_cast<size_t>(sd) + 2u];
                mean_u[0] += ux;
                mean_u[1] += uy;
                mean_u[2] += uz;
                const double amp = std::sqrt(std::norm(ux) + std::norm(uy) + std::norm(uz));
                if (amp > max_u) max_u = amp;
            }
            if (n_mech > 0u) {
                for (int c = 0; c < 3; ++c) mean_u[c] /= static_cast<double>(n_mech);
            }
            if (out_disp_amplitude_m != nullptr) out_disp_amplitude_m[fi] = max_u;
            if (out_mean_delta_u_re_im != nullptr) {
                for (int c = 0; c < 3; ++c) {
                    out_mean_delta_u_re_im[6u * fi + 2u * static_cast<size_t>(c) + 0u] = mean_u[c].real();
                    out_mean_delta_u_re_im[6u * fi + 2u * static_cast<size_t>(c) + 1u] = mean_u[c].imag();
                }
            }

            if (out.out_modes_q_u_re_im != nullptr) {
                double *dst = out.out_modes_q_u_re_im + fi * stride_doubles;
                std::fill(dst, dst + stride_doubles, 0.0);
                // Pack tangent complex coordinates [q1(pv), q2(pv)] matching m_complex schema (2*N_FM)
                for (size_t pv = 0; pv < n_parent; ++pv) {
                    const int qr = pencil.full_fm_node_to_reduced[pv];
                    if (qr < 0 || 2 * qr + 1 >= static_cast<int>(pt.q.size())) continue;
                    const Complex q1 = pt.q[static_cast<size_t>(2 * qr + 0)];
                    const Complex q2 = pt.q[static_cast<size_t>(2 * qr + 1)];
                    dst[2u * (2u * pv + 0u) + 0u] = q1.real();
                    dst[2u * (2u * pv + 0u) + 1u] = q1.imag();
                    dst[2u * (2u * pv + 1u) + 0u] = q2.real();
                    dst[2u * (2u * pv + 1u) + 1u] = q2.imag();
                }
                double *dst_u = dst + 4u * n_parent;
                for (size_t mv = 0; mv < n_mech; ++mv) {
                    const int sd = (mv < pencil.u_vertex_to_scalar_dof.size() && pencil.u_vertex_to_scalar_dof[mv] >= 0)
                        ? pencil.u_vertex_to_scalar_dof[mv]
                        : static_cast<int>(mv);
                    if (3u * static_cast<size_t>(sd) + 2u >= pt.u_full.size()) continue;
                    const size_t pv = static_cast<size_t>(mech_space.mech_vertex_to_parent[mv]);
                    if (pv >= n_parent) continue;
                    for (size_t c = 0; c < 3u; ++c) {
                        dst_u[2u * (3u * pv + c) + 0u] = pt.u_full[3u * static_cast<size_t>(sd) + c].real();
                        dst_u[2u * (3u * pv + c) + 1u] = pt.u_full[3u * static_cast<size_t>(sd) + c].imag();
                    }
                }
            }
            if (out_phi_e_re_im != nullptr) {
                double *dst_phi = out_phi_e_re_im + fi * (2u * n_parent);
                std::fill(dst_phi, dst_phi + 2u * n_parent, 0.0);
                if (pencil.has_piezo) {
                    for (size_t mv = 0; mv < n_mech; ++mv) {
                        const size_t pv = static_cast<size_t>(mech_space.mech_vertex_to_parent[mv]);
                        if (pv >= n_parent) continue;
                        Complex val{0.0, 0.0};
                        const int pf = (mv < pencil.mech_vertex_to_piezo_free.size())
                            ? pencil.mech_vertex_to_piezo_free[mv]
                            : -1;
                        if (pf >= 0) {
                            const size_t gidx = static_cast<size_t>(pencil.n_phi_demag + pf);
                            if (gidx < pt.phi.size()) {
                                val = pt.phi[gidx];
                            }
                        } else if (mv < pencil.mech_vertex_phi_e_dirichlet.size()) {
                            val = pencil.mech_vertex_phi_e_dirichlet[mv];
                        }
                        dst_phi[2u * pv + 0u] = val.real();
                        dst_phi[2u * pv + 1u] = val.imag();
                    }
                }
            }
        }
        if (out_mode_count_found != nullptr) {
            *out_mode_count_found = static_cast<uint32_t>(dres.points.size());
        }
        return true;
    }

    // ------------------------------------------------------------------------
    // Mode B: Modal Eigenproblem (desc.freq_count == 0)
    // ------------------------------------------------------------------------
    const uint32_t n_k = std::max<uint32_t>(1u, desc.k_point_count);
    const uint32_t n_req = std::max<uint32_t>(1u, desc.requested_mode_count);
    const bool use_window = (omega_max_rad_s > omega_min_rad_s && omega_min_rad_s > 0.0);
    const bool target_lowest = (!use_window && !(desc.target_omega_rad_s > 0.0));

    const size_t n_parent = static_cast<size_t>(ctx.mesh.n_nodes);
    const size_t n_mech = static_cast<size_t>(mech_space.n_mech_vertices);
    const size_t mode_stride = 10u * n_parent;
    if (dispersive_nep_options != nullptr) {
        const size_t slot_count = static_cast<size_t>(n_k) * static_cast<size_t>(n_req);
        for (size_t flat = 0; flat < slot_count; ++flat) {
            if (out.out_omega_re_rad_s) out.out_omega_re_rad_s[flat] = 0.0;
            if (out.out_omega_im_rad_s) out.out_omega_im_rad_s[flat] = 0.0;
            if (out.out_hybridization_chi_ph) out.out_hybridization_chi_ph[flat] = 0.0;
            if (out.out_max_block_residual) out.out_max_block_residual[flat] = 0.0;
            if (out.out_modes_q_u_re_im) {
                std::fill(out.out_modes_q_u_re_im + flat * mode_stride,
                          out.out_modes_q_u_re_im + (flat + 1u) * mode_stride, 0.0);
            }
        }
    }

    MTrackSweep tracking;
    uint32_t total_written = 0u;
    for (uint32_t ki = 0; ki < n_k; ++ki) {
        MagnonPolaron3DAssemblyOptions opts = base_opts;
        opts.require_explicit_periodic_pair_equivalence = (dispersive_nep_options != nullptr);
        if (desc.k_vectors_rad_per_m != nullptr && ki < desc.k_point_count) {
            opts.k_rad_per_m = {
                desc.k_vectors_rad_per_m[3u * ki + 0u],
                desc.k_vectors_rad_per_m[3u * ki + 1u],
                desc.k_vectors_rad_per_m[3u * ki + 2u],
            };
        }
        // A zero target leaves the characteristic scale to the assembled pencil.
        opts.target_omega_rad_s = use_window
            ? omega_min_rad_s + 0.5 * (omega_max_rad_s - omega_min_rad_s)
            : (target_lowest ? 0.0 : desc.target_omega_rad_s);

        CoupledMagnonPolaronPencil pencil;
        if (!assemble_coupled_magnon_polaron_3d(
                ctx.mesh, mech_space, materials, constraints,
                desc.m0_nodal_soa, u0_mech_buf.data(), opts, pencil, error)) {
            return false;
        }

        if (dispersive_nep_options != nullptr && ctx.demag.enabled) {
            const bool nonzero_k = pencil.k_rad_per_m != std::array<double, 3>{{0.0, 0.0, 0.0}};
            if (nonzero_k && periodic_axis_mask == 0u) {
                error = "dispersive NEP dynamic demagnetization at nonzero Bloch k requires a periodic quotient";
                return false;
            }
            if (periodic_axis_mask != 0u &&
                (periodic_axis_mask == 0x7u ||
                 ctx.demag.realization != FULLMAG_FEM_DEMAG_AIRBOX_DIRICHLET ||
                 pencil.assembled_airbox_outer_facets <= 0 ||
                 pencil.n_phi_demag <= 0 ||
                 pencil.phi_gauge_pin_applied)) {
                error = "periodic dispersive NEP demagnetization requires marked outer Dirichlet facets, free dynamic P1 potential DOFs, an open axis, and no gauge pin";
                return false;
            }
        }

        MagnonPolaronEigenOptions eopts{};
        eopts.requested_mode_count = static_cast<int>(n_req);
        eopts.lowest_positive = target_lowest && !use_window;
        eopts.target_omega_rad_s = opts.target_omega_rad_s;
        eopts.use_frequency_window = use_window;
        eopts.omega_min_rad_s = omega_min_rad_s;
        eopts.omega_max_rad_s = omega_max_rad_s;
        eopts.use_sylvester_inertia = use_sylvester_inertia && eopts.use_frequency_window && pencil.lossless;
        eopts.modal_residual_tol = resid_tol;
        eopts.slepc_tol = 1.0e-12;

        MagnonPolaronEigenResult eres{};
        std::vector<dispersive_nep::ModeCertificate> nep_mode_certificates;
        if (dispersive_nep_options != nullptr) {
            if (use_gpu || use_sylvester_inertia || desc.freq_count != 0u || n_k != 1u ||
                out_branch_ids != nullptr) {
                error = "dispersive NEP v1 requires one CPU modal solve without Sylvester inertia or branch tracking";
                return false;
            }
            dispersive_nep::Options nep_opts{};
            nep_opts.frequency_min_hz = dispersive_nep_options->frequency_min_hz;
            nep_opts.frequency_max_hz = dispersive_nep_options->frequency_max_hz;
            nep_opts.backward_error_tol = dispersive_nep_options->backward_error_tol;
            nep_opts.min_magnetic_participation = dispersive_nep_options->min_magnetic_participation;
            nep_opts.max_candidates = dispersive_nep_options->max_candidates;
            nep_opts.interrupted = [&ctx]() { return fullmag::fem::poll_interrupt(ctx); };
            dispersive_nep::Result nep_result{};
            if (!dispersive_nep::solve(pencil, nep_opts, nep_result, error)) return false;
            eres.modes.reserve(nep_result.modes.size());
            nep_mode_certificates.reserve(nep_result.modes.size());
            for (auto &certified : nep_result.modes) {
                eres.modes.push_back(std::move(certified.mode));
                nep_mode_certificates.push_back(certified.certificate);
            }
            if (dispersive_nep_certificate != nullptr) {
                dispersive_nep_certificate->candidates_found = nep_result.candidates_found;
                dispersive_nep_certificate->candidates_rejected = nep_result.candidates_rejected;
                dispersive_nep_certificate->equilibrium_max_torque_apm = pencil.equilibrium_max_torque_a_m;
                dispersive_nep_certificate->equilibrium_rms_torque_apm = pencil.equilibrium_rms_torque_a_m;
                dispersive_nep_certificate->equilibrium_rms_relative_torque =
                    pencil.equilibrium_rms_relative_torque;
            }
        } else if (use_gpu) {
#if FULLMAG_HAS_CUDA_RUNTIME && defined(FULLMAG_FEM_CUDSS_ENABLED) && FULLMAG_FEM_CUDSS_ENABLED
            if (!gpu::solve_magnon_polaron_gpu_block_ritz(pencil, eopts, eres, error)) {
                return false;
            }
#else
            error = "fullmag_fem_solve_coupled_magnon_polaron: GPU cuDSS Block-Ritz unavailable in build";
            return false;
#endif
        } else {
#if defined(MFEM_USE_MPI)
            ensure_mpi_initialized();
            MPI_Comm active_comm = MPI_COMM_WORLD;
#endif
            if (!solve_magnon_polaron_slepc(
                    pencil, eopts,
#if defined(MFEM_USE_MPI)
                    active_comm,
#endif
                    eres, error)) {
                return false;
            }
        }

        if (out_max_cudss_pivots) {
            if (eres.cudss_npivots == -1) *out_max_cudss_pivots = -1;
            else if (*out_max_cudss_pivots != -1) {
                *out_max_cudss_pivots = std::max(*out_max_cudss_pivots, static_cast<int32_t>(eres.cudss_npivots));
            }
        }
        // I4: Never silently truncate FrequencyWindow Sylvester-certified modes below certified count!
        if (eopts.use_frequency_window && eopts.use_sylvester_inertia &&
            static_cast<uint32_t>(eres.modes.size()) > n_req) {
            error = "fullmag_fem_solve_coupled_magnon_polaron: FrequencyWindow Sylvester inertia certified " +
                    std::to_string(eres.modes.size()) + " modes in window, exceeding output buffer capacity "
                    "requested_mode_count=" + std::to_string(n_req) +
                    "; increase count to receive all certified modes without truncation";
            return false;
        }

        const uint32_t m_avail = std::min<uint32_t>(n_req, static_cast<uint32_t>(eres.modes.size()));
        if (out_branch_ids && !tracking.append(pencil, eres.modes, m_avail, error)) return false;
        for (uint32_t mi = 0; mi < n_req; ++mi) {
            const size_t flat = static_cast<size_t>(ki) * n_req + mi;
            if (mi < m_avail) {
                const auto &m = eres.modes[mi];
                if (dispersive_nep_certificate != nullptr && dispersive_nep_certificate->modes != nullptr &&
                    flat < dispersive_nep_certificate->mode_capacity &&
                    mi < nep_mode_certificates.size()) {
                    const auto &src = nep_mode_certificates[mi];
                    auto &dst = dispersive_nep_certificate->modes[flat];
                    dst.backward_error = src.backward_error;
                    dst.acoustic_backward_error = src.acoustic_backward_error;
                    dst.pole_separation = src.pole_separation;
                    dst.magnetic_participation = src.magnetic_participation;
                    dst.flags = src.flags;
                    dst.reserved = 0u;
                }
                if (out.out_omega_re_rad_s != nullptr) out.out_omega_re_rad_s[flat] = m.omega_rad_s.real();
                if (out.out_omega_im_rad_s != nullptr) out.out_omega_im_rad_s[flat] = m.omega_rad_s.imag();
                if (out.out_hybridization_chi_ph != nullptr) out.out_hybridization_chi_ph[flat] = m.chi_ph;
                if (out.out_max_block_residual != nullptr) out.out_max_block_residual[flat] = m.max_block_residual;
                if (out.out_modes_q_u_re_im != nullptr) {
                    double *dst = out.out_modes_q_u_re_im + flat * mode_stride;
                    std::fill(dst, dst + mode_stride, 0.0);
                    for (size_t pv = 0; pv < n_parent; ++pv) {
                        const int qr = pencil.full_fm_node_to_reduced[pv];
                        if (qr < 0 || 2 * qr + 1 >= static_cast<int>(m.q.size())) continue;
                        const Complex q1 = m.q[static_cast<size_t>(2 * qr + 0)];
                        const Complex q2 = m.q[static_cast<size_t>(2 * qr + 1)];
                        dst[2u * (2u * pv + 0u) + 0u] = q1.real();
                        dst[2u * (2u * pv + 0u) + 1u] = q1.imag();
                        dst[2u * (2u * pv + 1u) + 0u] = q2.real();
                        dst[2u * (2u * pv + 1u) + 1u] = q2.imag();
                    }
                    double *dst_u = dst + 4u * n_parent;
                    for (size_t mv = 0; mv < n_mech; ++mv) {
                        const int sd = (mv < pencil.u_vertex_to_scalar_dof.size() && pencil.u_vertex_to_scalar_dof[mv] >= 0)
                            ? pencil.u_vertex_to_scalar_dof[mv]
                            : static_cast<int>(mv);
                        const size_t pv = mech_space.mech_vertex_to_parent[mv];
                        for (size_t component = 0; component < 3; ++component) {
                            const Complex u = pencil.displacement_envelope_at(
                                m.u, 3u * static_cast<size_t>(sd) + component);
                            const size_t offset = 2 * (3 * pv + component);
                            dst_u[offset] = u.real();
                            dst_u[offset + 1] = u.imag();
                        }
                    }
                }
                if (out_phi_e_re_im != nullptr) {
                    double *dst_phi = out_phi_e_re_im + flat * (2u * n_parent);
                    std::fill(dst_phi, dst_phi + 2u * n_parent, 0.0);
                    if (pencil.has_piezo) {
                        for (size_t mv = 0; mv < n_mech; ++mv) {
                            const size_t pv = static_cast<size_t>(mech_space.mech_vertex_to_parent[mv]);
                            if (pv >= n_parent) continue;
                            const int pf = (mv < pencil.mech_vertex_to_piezo_free.size())
                                ? pencil.mech_vertex_to_piezo_free[mv]
                                : -1;
                            if (pf >= 0) {
                                const size_t gidx = static_cast<size_t>(pencil.n_phi_demag + pf);
                                if (gidx < m.phi.size()) {
                                    dst_phi[2u * pv + 0u] = m.phi[gidx].real();
                                    dst_phi[2u * pv + 1u] = m.phi[gidx].imag();
                                }
                            }
                        }
                    }
                }
                ++total_written;
            } else {
                if (out.out_omega_re_rad_s != nullptr) out.out_omega_re_rad_s[flat] = 0.0;
                if (out.out_omega_im_rad_s != nullptr) out.out_omega_im_rad_s[flat] = 0.0;
                if (out.out_hybridization_chi_ph != nullptr) out.out_hybridization_chi_ph[flat] = 0.0;
                if (out.out_max_block_residual != nullptr) out.out_max_block_residual[flat] = 0.0;
                if (out_phi_e_re_im != nullptr) {
                    double *dst_phi = out_phi_e_re_im + flat * (2u * n_parent);
                    std::fill(dst_phi, dst_phi + 2u * n_parent, 0.0);
                }
            }
        }
    }

    if (out_branch_ids) {
        std::vector<std::vector<uint32_t>> ids;
        double omega_ref = 0.0;
        if (!tracking.finish(0.0, ids, omega_ref, error)) return false;
        for (size_t k = 0; k < ids.size(); ++k) {
            uint32_t *row = out_branch_ids + k * n_req;
            std::copy(ids[k].begin(), ids[k].end(), row);
            std::fill(row + ids[k].size(), row + n_req, UINT32_MAX);
        }
        if (out_tracking_omega_ref_rad_s) *out_tracking_omega_ref_rad_s = omega_ref;
    }
    if (out_mode_count_found != nullptr) {
        *out_mode_count_found = total_written;
    }
    if (dispersive_nep_certificate != nullptr) {
        dispersive_nep_certificate->modes_written = total_written;
    }
    return true;
}

// ----------------------------------------------------------------------------
// Probe 5: Fix Round 1 Targeted Audit Checks (C2 weak-block residual unmasking
//          & C3 non-uniform helical -2*A_ex*|grad m0|^2 Goldstone curvature)
// ----------------------------------------------------------------------------

bool probe_fix_round1_audit_checks(std::string &out_json, std::string &error) {
    // 1. C2: Verify that corrupting a weak active block (e.g. a mostly-magnon mode with
    //    small u ~ 1e-4 * u_ref, corrupted by 50% in u) is NOT masked by coupled row_scale!
    const double gamma0 = 2.211e5;
    const double f_star = 5.0e9;
    const double omega_star = kTwoPi * f_star;
    const double L = 20.0e-9;

    FemMeshRuntimeState box = build_probe_tet4_box(2, 2, 2, 0.0, 0.0, 0.0, L, L, L);
    MechanicalSubMeshSpace space;
    if (!space.build_from_parent(box, {1u}, {1u}, 1, error)) return false;
    const ElasticRegionMaterial yig = make_yig_material(1u, true, 0.0, 0.0);
    const uint32_t nv = box.n_nodes;
    std::vector<double> m0_soa(3u * nv, 0.0);
    for (uint32_t i = 0; i < nv; ++i) m0_soa[2u * nv + i] = 1.0;
    std::vector<double> u0_zero(3u * space.n_mech_vertices, 0.0);

    // Clamp z- face
    mfem::H1_FECollection u_fec(1, 3);
    mfem::FiniteElementSpace u_fs(space.submesh.get(), &u_fec, 3, mfem::Ordering::byVDIM);
    fullmag_fem_mech_bc_desc_v1 clamp{};
    clamp.bc_kind = 1u;
    clamp.facet_marker = (1u << 4u); // z-
    MechanicalConstraintSet bcs{};
    if (!space.resolve_boundary_conditions(u_fs, {clamp}, bcs, error)) return false;

    MagnonPolaron3DAssemblyOptions opts{};
    opts.gamma0_m_a_s = gamma0;
    opts.aex_uniform_j_m = 3.7e-12;
    opts.h_ext_a_m = {0.0, 0.0, 0.16 / kMu0};
    opts.target_omega_rad_s = omega_star;

    CoupledMagnonPolaronPencil p;
    if (!assemble_coupled_magnon_polaron_3d(
            box, space, {yig}, bcs, m0_soa.data(), u0_zero.data(), opts, p, error)) {
        return false;
    }

    // On the left half of a Tet4 box let t=2x/L, Ms=Ms0(1+t) and
    // delta_m=(2-3i)t*(0,0.8,-0.6). Its magnetic-volume mean uses
    // integral_0^1 (1+t)t dt=5/6. The right half is a nonmagnetic substrate.
    auto two_regions = build_probe_tet4_box(2, 2, 2, 0, 0, 0, L, L, L,
        [&](double x, double, double) -> uint32_t { return x < 0.5 * L ? 1u : 2u; });
    MechanicalSubMeshSpace two_spaces;
    if (!two_spaces.build_from_parent(two_regions, {1u, 2u}, {1u}, 1, error)) return false;
    auto rf_opts = opts;
    rf_opts.assemble_uniform_rf = true;
    const auto node_count = two_regions.n_nodes;
    rf_opts.nodal_ms.resize(node_count);
    std::vector<double> tilted(3u * node_count);
    constexpr double ms0 = 8.0e4;
    for (uint32_t v = 0; v < node_count; ++v) {
        const double t = 2.0 * two_regions.nodes_xyz[3u * v] / L;
        rf_opts.nodal_ms[v] = ms0 * (1.0 + t);
        tilted[node_count + v] = 0.6;
        tilted[2u * node_count + v] = 0.8;
    }
    std::vector<double> undeformed(3u * two_spaces.n_mech_vertices);
    CoupledMagnonPolaronPencil rf_pencil;
    if (!assemble_coupled_magnon_polaron_3d(two_regions, two_spaces, {yig, make_ggg_material(2u)},
        {}, tilted.data(), undeformed.data(), rf_opts, rf_pencil, error)) return false;
    const Vec3 direction{0.0, 0.8, -0.6};
    const Complex amplitude(2.0, -3.0);
    std::vector<Complex> trial(rf_pencil.n_q);
    for (uint32_t v = 0; v < node_count; ++v) {
        const int node = rf_pencil.full_fm_node_to_reduced[v];
        if (node < 0) continue;
        const double t = 2.0 * two_regions.nodes_xyz[3u * v] / L;
        const auto &frame = rf_pencil.tangent_frames[v];
        for (size_t c = 0; c < 3; ++c) {
            trial[2 * node] += amplitude * t * direction[c] * frame.e1[c];
            trial[2 * node + 1] += amplitude * t * direction[c] * frame.e2[c];
        }
    }
    std::array<double, 22> record{};
    if (!rf_pencil.uniform_rf.record_column(1, trial.data(), 0.0, kMu0, record.data())) {
        error = "spatial Ms probe has invalid magnetic volume or moment";
        return false;
    }
    double moment_error = std::abs(record[21] / (0.5 * L * L * L) - 1.0);
    for (size_t c = 0; c < 3; ++c) {
        const size_t j = 2 * (3 * c + 1);
        const Complex observed(record[j], record[j + 1]);
        const Complex expected = ms0 * (5.0 / 6.0) * amplitude * direction[c];
        moment_error = std::max(moment_error, std::abs(observed - expected) / ms0);
    }

    MagnonPolaronEigenOptions eo{};
    eo.requested_mode_count = 1;
    eo.target_omega_rad_s = gamma0 * (0.16 / kMu0);
    eo.modal_residual_tol = 1.0e-8;
    MagnonPolaronEigenResult er{};
    if (!solve_magnon_polaron_slepc(
            p, eo,
#if defined(MFEM_USE_MPI)
            MPI_COMM_SELF,
#endif
            er, error)) {
        return false;
    }
    if (er.modes.empty()) {
        error = "probe_fix_round1_audit_checks: no mode found for C2 test";
        return false;
    }
    const auto &clean_mode = er.modes[0];
    // Re-pack clean scaled vectors and corrupt the weak mechanical block u_tilde by 50%!
    std::vector<Complex> qt = clean_mode.q;
    std::vector<Complex> pt(static_cast<size_t>(p.n_phi), {0.0, 0.0});
    std::vector<Complex> ut(static_cast<size_t>(p.n_u), {0.0, 0.0});
    for (int i = 0; i < p.n_u; ++i) {
        ut[static_cast<size_t>(i)] = clean_mode.u[static_cast<size_t>(i)] / p.scales.u_ref_m;
    }
    // Corrupt u_tilde to 1.5x (50% O(1) error in weak mechanical sector!)
    std::vector<Complex> ut_corrupt = ut;
    for (auto &v : ut_corrupt) v *= 1.5;
    const UnscaledModeCertification corrupt_cert =
        unscale_and_certify_mode(p, clean_mode.omega_rad_s, qt, pt, ut_corrupt, nullptr);
    ut_corrupt.front() = std::numeric_limits<double>::quiet_NaN();
    const auto invalid = unscale_and_certify_mode(p, clean_mode.omega_rad_s, qt, pt, ut_corrupt, nullptr);
    if (std::isfinite(invalid.max_block_residual)) {
        error = "a non-finite elastic block passed modal certification";
        return false;
    }

    // 2. C3: Non-uniform helical equilibrium m0(z) = (cos(Qz), sin(Qz), 0) with Q = 2*pi/Lz
    //    on periodic cube, A_ex > 0, H_ext = 0, B = 0:
    //    Goldstone rotation delta_m(z) = (-sin(Qz), cos(Qz), 0) satisfies
    //    E_ex^(2) = int A_ex (|grad delta_m|^2 - |grad m0|^2 |delta_m|^2) dV -> 0 as h -> 0!
    const int nz_helix = 24;
    const double Lz = 24.0e-9;
    const double Lxy = 2.0e-9;
    std::vector<double> z_nodes(static_cast<size_t>(nz_helix + 1));
    std::vector<uint32_t> markers(static_cast<size_t>(nz_helix), 1u);
    for (int i = 0; i <= nz_helix; ++i) {
        z_nodes[static_cast<size_t>(i)] = Lz * static_cast<double>(i) / nz_helix;
    }
    FemMeshRuntimeState hmesh = build_probe_layered_hex8(1, 1, Lxy, Lxy, z_nodes, markers);
    MechanicalSubMeshSpace hspace;
    if (!hspace.build_from_parent(hmesh, {1u}, {1u}, 1, error)) return false;
    ElasticRegionMaterial hmat = make_yig_material(1u, false, 0.0, 0.0);
    hmat.b1_j_m3 = 0.0;
    hmat.b2_j_m3 = 0.0;

    const double Q = kTwoPi / Lz;
    const uint32_t hnv = hmesh.n_nodes;
    std::vector<double> hm0(3u * hnv, 0.0);
    for (uint32_t pv = 0; pv < hnv; ++pv) {
        const double z = hmesh.nodes_xyz[3u * pv + 2u];
        hm0[0u * hnv + pv] = std::cos(Q * z);
        hm0[1u * hnv + pv] = std::sin(Q * z);
        hm0[2u * hnv + pv] = 0.0;
    }
    std::vector<double> hu0(3u * hspace.n_mech_vertices, 0.0);
    MechanicalConstraintSet hempty{};
    MagnonPolaron3DAssemblyOptions hopts{};
    hopts.gamma0_m_a_s = gamma0;
    hopts.aex_uniform_j_m = 3.7e-12;
    hopts.h_ext_a_m = {0.0, 0.0, 0.0};
    hopts.periodic_axis_mask = 0x7u;
    hopts.target_omega_rad_s = omega_star;

    CoupledMagnonPolaronPencil hp;
    if (!assemble_coupled_magnon_polaron_3d(
            hmesh, hspace, {hmat}, hempty, hm0.data(), hu0.data(), hopts, hp, error)) {
        return false;
    }
    // Project Goldstone rotation delta_m(z) = (-sin(Qz), cos(Qz), 0) into each reduced node's tangent frame
    std::vector<Complex> q_gold(static_cast<size_t>(hp.n_q), {0.0, 0.0});
    for (uint32_t pv = 0; pv < hnv; ++pv) {
        const int qr = hp.full_fm_node_to_reduced[pv];
        if (qr < 0) continue;
        const double z = hmesh.nodes_xyz[3u * pv + 2u];
        const Vec3 dm_g{-std::sin(Q * z), std::cos(Q * z), 0.0};
        const auto &fr = hp.tangent_frames[pv];
        const double d1 = dm_g[0] * fr.e1[0] + dm_g[1] * fr.e1[1] + dm_g[2] * fr.e1[2];
        const double d2 = dm_g[0] * fr.e2[0] + dm_g[1] * fr.e2[1] + dm_g[2] * fr.e2[2];
        q_gold[static_cast<size_t>(2 * qr + 0)] = {d1, 0.0};
        q_gold[static_cast<size_t>(2 * qr + 1)] = {d2, 0.0};
    }
    const double goldstone_energy = hp.A_qq.quadratic_form(q_gold, q_gold).real();
    // Reference gradient-only energy = 2 * A_ex * Q^2 * V_FM
    const double grad_only_ref = 2.0 * hopts.aex_uniform_j_m * Q * Q * hp.fm_volume_m3;
    const double goldstone_cancellation_ratio = std::abs(goldstone_energy) / std::max(grad_only_ref, 1.0e-30);

    // ------------------------------------------------------------------------
    // NB#3a: Non-box (radially spherical-projected) airbox outer shell with
    //        explicit boundary_marker = 99 & Robin beta > 0 (bounding-box
    //        fallback matches 0 faces -> fail closed; marker=99 matches ALL
    //        outer facets -> non-singular P_phi(k=0) and certified mode!)
    // ------------------------------------------------------------------------
    const double L_sph = 60.0e-9;
    const double R_sph = 30.0e-9;
    FemMeshRuntimeState sph_mesh = build_probe_tet4_box(
        3, 3, 3, -0.5 * L_sph, -0.5 * L_sph, -0.5 * L_sph, L_sph, L_sph, L_sph,
        [&](double cx, double cy, double cz) -> uint32_t {
            const bool inside = (std::abs(cx) < 10.0e-9 &&
                                 std::abs(cy) < 10.0e-9 &&
                                 std::abs(cz) < 10.0e-9);
            return inside ? 1u : 0u;
        });
    // Radially project outer-shell vertices onto sphere r = R_sph so ZERO outer faces lie
    // on axis-aligned bounding planes (testing canonical boundary_marker = 99 matching!).
    for (uint32_t i = 0; i < sph_mesh.n_nodes; ++i) {
        double x = sph_mesh.nodes_xyz[3u * i + 0u];
        double y = sph_mesh.nodes_xyz[3u * i + 1u];
        double z = sph_mesh.nodes_xyz[3u * i + 2u];
        const double mx = std::max({std::abs(x), std::abs(y), std::abs(z)});
        if (mx > 0.5 * L_sph - 1.0e-12) {
            const double r = std::sqrt(x * x + y * y + z * z);
            if (r > 0.0) {
                x *= (R_sph / r);
                y *= (R_sph / r);
                z *= (R_sph / r);
            }
        }
        sph_mesh.nodes_xyz[3u * i + 0u] = x;
        sph_mesh.nodes_xyz[3u * i + 1u] = y;
        sph_mesh.nodes_xyz[3u * i + 2u] = z;
    }
    // Extract outer triangular faces (boundary faces shared by only 1 tet) and stamp marker = 99!
    {
        struct TriKey {
            uint32_t a, b, c;
            bool operator<(const TriKey &o) const {
                return std::tie(a, b, c) < std::tie(o.a, o.b, o.c);
            }
        };
        std::map<TriKey, std::pair<int, std::array<uint32_t, 3>>> face_counts;
        constexpr int tf[4][3] = {{0, 1, 2}, {0, 1, 3}, {0, 2, 3}, {1, 2, 3}};
        for (uint32_t e = 0; e < sph_mesh.n_elements; ++e) {
            const uint32_t base = sph_mesh.cell_offsets[e];
            for (int f = 0; f < 4; ++f) {
                std::array<uint32_t, 3> tri{{
                    sph_mesh.cell_nodes[base + tf[f][0]],
                    sph_mesh.cell_nodes[base + tf[f][1]],
                    sph_mesh.cell_nodes[base + tf[f][2]],
                }};
                std::array<uint32_t, 3> sorted = tri;
                std::sort(sorted.begin(), sorted.end());
                TriKey key{sorted[0], sorted[1], sorted[2]};
                auto &ent = face_counts[key];
                ent.first += 1;
                ent.second = tri;
            }
        }
        sph_mesh.facet_offsets.push_back(0u);
        uint64_t ford = 0u;
        for (const auto &kv : face_counts) {
            if (kv.second.first != 1) continue;
            const auto &tri = kv.second.second;
            sph_mesh.facet_types.push_back(FULLMAG_FEM_FACET_TRI3);
            sph_mesh.facet_roles.push_back(FULLMAG_FEM_FACET_ROLE_EXTERIOR);
            for (uint32_t v : tri) sph_mesh.facet_nodes.push_back(v);
            sph_mesh.facet_offsets.push_back(static_cast<uint32_t>(sph_mesh.facet_nodes.size()));
            sph_mesh.facet_global_ordinals.push_back(ford++);
            sph_mesh.facet_markers.push_back(99u);
        }
        sph_mesh.n_boundary_faces = static_cast<uint32_t>(sph_mesh.facet_types.size());
    }

    MechanicalSubMeshSpace sph_space;
    if (!sph_space.build_from_parent(sph_mesh, {1u}, {1u}, 1, error)) {
        return false;
    }
    std::vector<double> sm0(3u * sph_mesh.n_nodes, 0.0);
    for (uint32_t i = 0; i < sph_mesh.n_nodes; ++i) sm0[2u * sph_mesh.n_nodes + i] = 1.0;
    std::vector<double> su0(3u * sph_space.n_mech_vertices, 0.0);
    mfem::FiniteElementSpace sph_u_fs(sph_space.submesh.get(), &u_fec, 3, mfem::Ordering::byVDIM);
    MechanicalConstraintSet sph_bcs{};
    if (!sph_space.resolve_boundary_conditions(sph_u_fs, {clamp}, sph_bcs, error)) {
        return false;
    }

    ElasticRegionMaterial smat = make_yig_material(1u, true, 0.0, 0.0);
    MagnonPolaron3DAssemblyOptions sopts{};
    sopts.gamma0_m_a_s = gamma0;
    sopts.aex_uniform_j_m = 3.7e-12;
    sopts.h_ext_a_m = {0.0, 0.0, 3.0e5};
    sopts.include_demag = true;
    sopts.airbox_dirichlet_outer = false;
    sopts.airbox_robin_beta = 1.0 / R_sph;
    sopts.airbox_outer_bdr_attr = 99;
    sopts.target_omega_rad_s = 0.0;

    CoupledMagnonPolaronPencil sp_ok;
    if (!assemble_coupled_magnon_polaron_3d(
            sph_mesh, sph_space, {smat}, sph_bcs, sm0.data(), su0.data(), sopts, sp_ok, error)) {
        return false;
    }
    MagnonPolaronEigenOptions seopts{};
    seopts.requested_mode_count = 1;
    seopts.target_omega_rad_s = std::min(0.01 * sp_ok.scales.omega_ref_rad_s, kTwoPi * 1.0e6);
    seopts.modal_residual_tol = 1.0e-8;
    seopts.slepc_tol = 1.0e-12;
    MagnonPolaronEigenResult seres{};
    if (!solve_magnon_polaron_slepc(
            sp_ok, seopts,
#if defined(MFEM_USE_MPI)
            MPI_COMM_SELF,
#endif
            seres, error) || seres.modes.empty()) {
        if (error.empty()) error = "NB#3 spherical airbox Robin solve returned no modes";
        return false;
    }

    // Verify unmatched boundary marker (777) on curved sphere fails closed cleanly (0 outer facets)!
    MagnonPolaron3DAssemblyOptions sopts_nomatch = sopts;
    sopts_nomatch.airbox_outer_bdr_attr = 777;
    CoupledMagnonPolaronPencil sp_fail;
    std::string sp_fail_err;
    const bool sphere_nomatch_rejected = !assemble_coupled_magnon_polaron_3d(
        sph_mesh, sph_space, {smat}, sph_bcs, sm0.data(), su0.data(), sopts_nomatch, sp_fail, sp_fail_err);
    // Also verify bounding-box fallback (attr=0) misses curved spherical faces compared to marker=99!
    MagnonPolaron3DAssemblyOptions sopts_bbox = sopts;
    sopts_bbox.airbox_outer_bdr_attr = 0;
    CoupledMagnonPolaronPencil sp_bbox;
    std::string sp_bbox_err;
    const bool bbox_assembled = assemble_coupled_magnon_polaron_3d(
        sph_mesh, sph_space, {smat}, sph_bcs, sm0.data(), su0.data(), sopts_bbox, sp_bbox, sp_bbox_err);
    const int sphere_bbox_facets = bbox_assembled ? sp_bbox.assembled_airbox_outer_facets : 0;

    // ------------------------------------------------------------------------
    // NB#3b: 3D-periodic (0x7) box with airbox_robin_beta > 0 at k = 0 ->
    //        0 outer Robin facets => automatic k=0 gauge pin => non-singular!
    // ------------------------------------------------------------------------
    MagnonPolaron3DAssemblyOptions p3opts{};
    p3opts.gamma0_m_a_s = gamma0;
    p3opts.aex_uniform_j_m = 3.7e-12;
    p3opts.h_ext_a_m = {0.0, 0.0, 3.0e5};
    p3opts.include_demag = true;
    p3opts.periodic_axis_mask = 0x7u;
    p3opts.airbox_dirichlet_outer = false;
    p3opts.airbox_robin_beta = 1.0 / 20.0e-9;
    p3opts.target_omega_rad_s = 0.0;

    CoupledMagnonPolaronPencil p3_ok;
    if (!assemble_coupled_magnon_polaron_3d(
            box, space, {yig}, bcs, m0_soa.data(), u0_zero.data(), p3opts, p3_ok, error)) {
        return false;
    }
    // Independently differentiate the cubic energy in laboratory coordinates. Magnetic axes
    // have a 3:4:5 rotation relative to the elastic crystal; use both a general and a symmetry direction.
    double cubic_derivative_error = 0.0;
    for (int term = -1; term < 3; ++term) {
        ElasticRegionMaterial crystal{};
        crystal.is_ferromagnet = crystal.include_lattice_rotation = true;
        crystal.crystal_rotation = {{{1,0,0},{0,1,0},{0,0,1}}};
        crystal.magnetic_cubic_axes = Mat3{{{0.6,-0.8,0},{0.8,0.6,0},{0,0,1}}};
        crystal.ku2_j_m3 = term == -1 ? 1.0 : 0.0;
        crystal.kc1_j_m3 = term == 0 ? 1.0 : 0.0;
        crystal.kc2_j_m3 = term == 1 ? 1.0 : 0.0;
        crystal.kc3_j_m3 = term == 2 ? 1.0 : 0.0;
        auto energy = [term](const Vec3 &m) {
            if (term == -1) return -std::pow(m[2], 4);
            const double x = 0.6 * m[0] + 0.8 * m[1], y = -0.8 * m[0] + 0.6 * m[1], z = m[2];
            const double sigma = x*x*y*y + y*y*z*z + z*z*x*x;
            return term == 0 ? sigma : (term == 1 ? x*x*y*y*z*z : sigma*sigma);
        };
        const Vec3 theta{0.11, -0.15, 0.06};
        for (const Vec3 m : {Vec3{0.36, -0.48, 0.80}, Vec3{0.0, 0.0, 1.0}}) {
            Vec3 neg_g{};
            Mat3 hessian{};
            evaluate_magnetic_anisotropy_field_and_hessian(crystal, m, neg_g, hessian);
            const auto rot = evaluate_melcher_rotational_coupling(crystal, m, theta);
            const auto mixed = evaluate_d_sigma_mag_dm(crystal, m, theta);
            const auto rot_h = evaluate_d2_e_mel_dm2(crystal, m, {}, theta);
            constexpr double h = 1e-4;
            for (int i = 0; i < 3; ++i) {
                Vec3 p = m, n = m;
                p[i] += h;
                n[i] -= h;
                auto rp = evaluate_melcher_rotational_coupling(crystal, p, theta);
                auto rn = evaluate_melcher_rotational_coupling(crystal, n, theta);
                cubic_derivative_error = std::max(cubic_derivative_error, std::abs(neg_g[i] + (energy(p)-energy(n))/(2*h)));
                cubic_derivative_error = std::max(cubic_derivative_error, std::abs(rot.neg_de_rot_dm[i] + (rp.energy_density_j_m3-rn.energy_density_j_m3)/(2*h)));
                for (int j = 0; j < 3; ++j) {
                    Vec3 pp=p, pn=p, np=n, nn=n;
                    pp[j]+=h; pn[j]-=h; np[j]+=h; nn[j]-=h;
                    const double curvature = (energy(pp)-energy(pn)-energy(np)+energy(nn))/(4*h*h);
                    cubic_derivative_error = std::max(cubic_derivative_error, std::abs(hessian[i][j]-curvature));
                    cubic_derivative_error = std::max(cubic_derivative_error, std::abs(rot_h[j][i] + (rp.neg_de_rot_dm[j]-rn.neg_de_rot_dm[j])/(2*h)));
                    for (int k = 0; k < 3; ++k) {
                        cubic_derivative_error = std::max(cubic_derivative_error, std::abs(mixed[i][j][k] - (rp.sigma_rot[j][k]-rn.sigma_rot[j][k])/(2*h)));
                    }
                }
            }
        }
    }
    // Uniform m = [111] in a rotated cubic frame. The tangent curvature is the same
    // along both perpendicular directions, so a constant q integrates the nodal inputs exactly.
    auto sample = yig;
    sample.mel_kind = MagnetostrictionKind::None;
    sample.include_lattice_rotation = false;
    sample.easy_axis_lab = {1, 0, 0};
    const double inv_sqrt3 = 1.0 / std::sqrt(3.0);
    sample.set_magnetic_cubic_frame(0.0, 0.0,
        {std::sqrt(2.0 / 3.0), 0.0, inv_sqrt3},
        {-1.0 / std::sqrt(6.0), 1.0 / std::sqrt(2.0), inv_sqrt3});
    MagnonPolaron3DAssemblyOptions local_opts{};
    local_opts.aex_uniform_j_m = 0.0;
    local_opts.h_ext_a_m = {};
    for (auto &axis : local_opts.nodal_easy_axis) axis.assign(nv, 0.0);
    local_opts.nodal_easy_axis[2].assign(nv, 1.0);
    for (uint32_t a = 0; a < nv; ++a) {
        const double x = box.nodes_xyz[3 * a] / L;
        local_opts.nodal_ku[1].push_back(4.0 + 2.0 * x);
        local_opts.nodal_kc[0].push_back(0.5 + x);
        local_opts.nodal_kc[1].push_back(1.0 + 2.0 * x);
        local_opts.nodal_kc[2].push_back(4.0 - 2.0 * x);
    }
    CoupledMagnonPolaronPencil local_pencil;
    if (!assemble_coupled_magnon_polaron_3d(box, space, {sample}, bcs, m0_soa.data(),
            u0_zero.data(), local_opts, local_pencil, error)) return false;
    const double mean_curvature = 4.0 * 5.0 - (4.0 / 3.0) * 1.0 - (4.0 / 9.0) * 2.0 - (8.0 / 9.0) * 3.0;
    double assembled_error = 0.0;
    for (int direction = 0; direction < 2; ++direction) {
        std::vector<Complex> q(local_pencil.n_q);
        for (int i = direction; i < local_pencil.n_q; i += 2) q[i] = 1.0;
        const Complex density = local_pencil.A_qq.quadratic_form(q, q) / (L * L * L);
        assembled_error = std::max(assembled_error, std::abs(density - mean_curvature));
    }
    bool seam_roundtrip = true;
    for (double kx : {0.0, 0.5 / L}) {
        auto seam_opts = p3opts;
        seam_opts.k_rad_per_m = {kx, 0.0, 0.0};
        CoupledMagnonPolaronPencil seam;
        if (!assemble_coupled_magnon_polaron_3d(
                box, space, {yig}, bcs, m0_soa.data(), u0_zero.data(), seam_opts, seam, error)) return false;
        // A complex constant periodic envelope exercises both components on every seam copy.
        std::vector<Complex> q(seam.n_q), phi(seam.n_phi), u(seam.n_u, Complex(1.0, -0.5));
        std::vector<Complex> f_q(seam.n_q), f_u(seam.n_u);
        const auto point = unscale_and_certify_driven_point(seam, omega_star, q, phi, u, f_q, f_u);
        int free_copies = 0;
        for (size_t full = 0; full < point.u_full.size(); ++full) {
            const bool free = seam.full_u_dof_to_free[full] >= 0;
            const Complex expected = free ? seam.scales.u_ref_m * Complex(1.0, -0.5) : Complex{};
            seam_roundtrip = seam_roundtrip && point.u_full[full] == expected;
            free_copies += free;
        }
        seam_roundtrip = seam_roundtrip && free_copies > seam.n_u;
    }
    MagnonPolaronEigenOptions p3eopts{};
    p3eopts.requested_mode_count = 1;
    p3eopts.target_omega_rad_s = std::min(0.01 * p3_ok.scales.omega_ref_rad_s, kTwoPi * 1.0e6);
    p3eopts.modal_residual_tol = 1.0e-8;
    p3eopts.slepc_tol = 1.0e-12;
    MagnonPolaronEigenResult p3res{};
    if (!solve_magnon_polaron_slepc(
            p3_ok, p3eopts,
#if defined(MFEM_USE_MPI)
            MPI_COMM_SELF,
#endif
            p3res, error) || p3res.modes.empty()) {
        if (error.empty()) error = "NB#3 3D-periodic k=0 Robin gauge-pin solve returned no modes";
        return false;
    }

    std::ostringstream oss;
    oss << std::setprecision(15)
        << "{"
        << "\"ok\":true,"
        << "\"c2_clean_eps_u\":" << clean_mode.eps_u << ","
        << "\"c2_clean_chi_ph\":" << clean_mode.chi_ph << ","
        << "\"c2_corrupted_weak_block_eps_u\":" << corrupt_cert.eps_u << ","
        << "\"c2_corrupted_weak_block_max_res\":" << corrupt_cert.max_block_residual << ","
        << "\"c3_helical_goldstone_energy_j\":" << goldstone_energy << ","
        << "\"c3_helical_grad_only_ref_j\":" << grad_only_ref << ","
        << "\"c3_helical_goldstone_cancellation_ratio\":" << goldstone_cancellation_ratio << ","
        << "\"nb3_sphere_outer_facets\":" << sp_ok.assembled_airbox_outer_facets << ","
        << "\"nb3_sphere_bbox_fallback_facets\":" << sphere_bbox_facets << ","
        << "\"nb3_sphere_gauge_pin_applied\":" << (sp_ok.phi_gauge_pin_applied ? "true" : "false") << ","
        << "\"nb3_sphere_mode0_freq_hz\":" << seres.modes[0].frequency_hz << ","
        << "\"nb3_sphere_mode0_res\":" << seres.modes[0].max_block_residual << ","
        << "\"nb3_sphere_unmatched_rejected_fail_closed\":" << (sphere_nomatch_rejected ? "true" : "false") << ","
        << "\"assembled_nodal_anisotropy_curvature_error_j_m3\":" << assembled_error << ","
        << "\"spatial_ms_magnetic_volume_moment_error\":" << moment_error << ","
        << "\"cubic_magnetic_and_rotational_derivative_error\":" << cubic_derivative_error << ","
        << "\"periodic_displacement_envelope_roundtrip\":" << (seam_roundtrip ? "true" : "false") << ","
        << "\"nb3_periodic3d_outer_facets\":" << p3_ok.assembled_airbox_outer_facets << ","
        << "\"nb3_periodic3d_gauge_pin_applied\":" << (p3_ok.phi_gauge_pin_applied ? "true" : "false") << ","
        << "\"nb3_periodic3d_mode0_freq_hz\":" << p3res.modes[0].frequency_hz << ","
        << "\"nb3_periodic3d_mode0_res\":" << p3res.modes[0].max_block_residual
        << "}";
    out_json = oss.str();
    return true;
}

// ============================================================================
// Task 13 Probe Router
// ============================================================================

static ComplexCsrMatrix probe_csr(
    int rows,
    int cols,
    std::initializer_list<std::tuple<int, int, Complex>> entries)
{
    ComplexCsrBuilder builder(rows, cols);
    builder.reserve(entries.size());
    for (const auto &[row, col, value] : entries) builder.add(row, col, value);
    return builder.finalize(true);
}

static ComplexCsrMatrix probe_zero_csr(int rows, int cols)
{
    ComplexCsrMatrix matrix{};
    matrix.n_rows = rows;
    matrix.n_cols = cols;
    matrix.row_offsets.assign(static_cast<size_t>(rows + 1), 0);
    return matrix;
}

static bool probe_dispersive_nep_poisson_factor_reuse(std::string &json, std::string &error)
{
    uint32_t candidate_count = 0u;
    uint32_t factorization_count = 0u;
    double max_potential_backward_error = 0.0;
    if (!dispersive_nep::run_poisson_factor_reuse_probe(
            candidate_count, factorization_count, max_potential_backward_error, error)) {
        return false;
    }
    std::ostringstream stream;
    stream << std::setprecision(16)
           << "{\"ok\":true"
           << ",\"candidate_count\":" << candidate_count
           << ",\"poisson_factorizations\":" << factorization_count
           << ",\"max_potential_backward_error\":" << max_potential_backward_error << "}";
    json = stream.str();
    return true;
}

static bool probe_dispersive_nep_synthetic(std::string &json, std::string &error)
{
    constexpr double omega0 = 1.0e9;
    CoupledMagnonPolaronPencil pencil{};
    pencil.n_q = 2;
    pencil.n_u = 2;
    pencil.u_fe_order = 1;
    pencil.lossless = false;
    pencil.fm_volume_m3 = 1.0e-24;
    pencil.equilibrium_torque_valid = true;
    pencil.A_qq = probe_csr(2, 2, {{0, 0, {1.0, 0.0}}, {1, 1, {1.0, 0.0}}});
    pencil.G_qq = probe_csr(2, 2, {{0, 1, {1.0e-9, 0.0}}, {1, 0, {-1.0e-9, 0.0}}});
    pencil.D_qq = probe_csr(2, 2, {{0, 0, {2.0e-11, 0.0}}, {1, 1, {2.0e-11, 0.0}}});
    pencil.A_qu = probe_csr(2, 2, {{0, 0, {0.08, 0.0}}});
    pencil.A_uq = pencil.A_qu.adjoint();
    pencil.D_qu_barnett = probe_zero_csr(2, 2);
    pencil.D_uq_barnett = probe_zero_csr(2, 2);
    pencil.K_uu = probe_csr(2, 2, {{0, 0, {1.0, 0.0}}, {1, 1, {1.0, 0.0}}});
    pencil.D_uu = probe_csr(2, 2, {{0, 0, {4.0e-11, 0.0}}, {1, 1, {4.0e-11, 0.0}}});
    pencil.M_uu = probe_csr(2, 2, {{0, 0, {1.0e-18, 0.0}}, {1, 1, {1.0e-18, 0.0}}});
    pencil.build_congruent_scaling(omega0);

    dispersive_nep::Options options{};
    options.frequency_min_hz = 1.2e8;
    options.frequency_max_hz = 2.0e8;
    options.backward_error_tol = 1.0e-7;
    options.min_magnetic_participation = 0.02;
    options.max_candidates = 8u;
    dispersive_nep::Result result{};
    if (!dispersive_nep::solve(pencil, options, result, error)) return false;

    if (result.modes.size() < 2u) {
        error = "dispersive NEP synthetic coupled oscillator did not retain both hybrid branches";
        return false;
    }
    const double uncoupled_hz = omega0 / kTwoPi;
    bool below_uncoupled = false;
    bool above_uncoupled = false;
    bool retained_hybrid = false;
    for (const auto &candidate : result.modes) {
        const auto &cert = candidate.certificate;
        const uint32_t required_flags =
            FULLMAG_FEM_DISPERSIVE_NEP_CERT_SCHUR_OK |
            FULLMAG_FEM_DISPERSIVE_NEP_CERT_ACOUSTIC_OK |
            FULLMAG_FEM_DISPERSIVE_NEP_CERT_POLE_SEPARATED |
            FULLMAG_FEM_DISPERSIVE_NEP_CERT_MAGNETIC |
            FULLMAG_FEM_DISPERSIVE_NEP_CERT_PASSIVE |
            FULLMAG_FEM_DISPERSIVE_NEP_CERT_REAL_SYMMETRY;
        if (cert.flags != required_flags || cert.backward_error > options.backward_error_tol ||
            cert.acoustic_backward_error > options.backward_error_tol ||
            cert.pole_separation < 1.0e-10 || cert.magnetic_participation < options.min_magnetic_participation ||
            candidate.mode.omega_rad_s.imag() < -1.0e-8) {
            error = "dispersive NEP synthetic mode failed a required original-operator, pole, reality, or passivity certificate";
            return false;
        }
        below_uncoupled = below_uncoupled || candidate.mode.frequency_hz < uncoupled_hz;
        above_uncoupled = above_uncoupled || candidate.mode.frequency_hz > uncoupled_hz;
        retained_hybrid = retained_hybrid || cert.magnetic_participation < 0.98;
    }
    if (!below_uncoupled || !above_uncoupled || !retained_hybrid) {
        error = "dispersive NEP synthetic roots do not show hybrid splitting around the uncoupled resonance";
        return false;
    }
    if (result.candidates_rejected == 0u) {
        error = "dispersive NEP synthetic dark acoustic pole was not rejected";
        return false;
    }

    std::ostringstream stream;
    stream << std::setprecision(16)
           << "{\"ok\":true,\"candidate_count\":" << result.candidates_found
           << ",\"retained_count\":" << result.modes.size()
           << ",\"rejected_count\":" << result.candidates_rejected
           << ",\"uncoupled_frequency_hz\":" << uncoupled_hz
           << ",\"lower_hybrid_frequency_hz\":" << result.modes.front().mode.frequency_hz
           << ",\"upper_hybrid_frequency_hz\":" << result.modes.back().mode.frequency_hz
           << ",\"max_schur_backward_error\":";
    double max_schur_error = 0.0;
    for (const auto &candidate : result.modes) max_schur_error = std::max(max_schur_error, candidate.certificate.backward_error);
    stream << max_schur_error << "}";
    json = stream.str();
    return true;
}

static bool probe_dispersive_nep_bloch_synthetic(std::string &json, std::string &error)
{
    constexpr double omega0 = 1.0e9;
    constexpr double kx = 2.5e7;
    constexpr double coupling_phase_rad = 0.63;
    const Complex coupling = 0.08 * Complex(std::cos(coupling_phase_rad), std::sin(coupling_phase_rad));

    CoupledMagnonPolaronPencil pencil{};
    pencil.n_q = 2;
    pencil.n_u = 2;
    pencil.u_fe_order = 1;
    pencil.lossless = false;
    pencil.k_rad_per_m = {kx, 0.0, 0.0};
    pencil.fm_volume_m3 = 1.0e-24;
    pencil.equilibrium_torque_valid = true;
    pencil.A_qq = probe_csr(2, 2, {{0, 0, {1.0, 0.0}}, {1, 1, {1.0, 0.0}}});
    pencil.G_qq = probe_csr(2, 2, {{0, 1, {1.0e-9, 0.0}}, {1, 0, {-1.0e-9, 0.0}}});
    pencil.D_qq = probe_csr(2, 2, {{0, 0, {2.0e-11, 0.0}}, {1, 1, {2.0e-11, 0.0}}});
    pencil.A_qu = probe_csr(2, 2, {{0, 0, coupling}});
    pencil.A_uq = pencil.A_qu.adjoint();
    pencil.D_qu_barnett = probe_zero_csr(2, 2);
    pencil.D_uq_barnett = probe_zero_csr(2, 2);
    pencil.K_uu = probe_csr(2, 2, {{0, 0, {1.0, 0.0}}, {1, 1, {1.0, 0.0}}});
    pencil.D_uu = probe_csr(2, 2, {{0, 0, {4.0e-11, 0.0}}, {1, 1, {4.0e-11, 0.0}}});
    pencil.M_uu = probe_csr(2, 2, {{0, 0, {1.0e-18, 0.0}}, {1, 1, {1.0e-18, 0.0}}});
    pencil.build_congruent_scaling(omega0);

    dispersive_nep::Options options{};
    options.frequency_min_hz = 1.2e8;
    options.frequency_max_hz = 2.0e8;
    options.backward_error_tol = 1.0e-7;
    options.min_magnetic_participation = 0.02;
    options.max_candidates = 8u;
    dispersive_nep::Result result{};
    if (!dispersive_nep::solve(pencil, options, result, error)) return false;

    if (result.modes.size() != 2u) {
        error = "dispersive NEP Bloch synthetic phase probe must retain each physical hybrid branch once";
        return false;
    }
    const uint32_t required_flags =
        FULLMAG_FEM_DISPERSIVE_NEP_CERT_SCHUR_OK |
        FULLMAG_FEM_DISPERSIVE_NEP_CERT_ACOUSTIC_OK |
        FULLMAG_FEM_DISPERSIVE_NEP_CERT_POLE_SEPARATED |
        FULLMAG_FEM_DISPERSIVE_NEP_CERT_MAGNETIC |
        FULLMAG_FEM_DISPERSIVE_NEP_CERT_PASSIVE;
    constexpr std::array<double, 2> expected_frequency_hz{{
        152608606.942,
        165350623.857,
    }};
    constexpr std::array<double, 2> expected_imag_omega{{
        19596012.843,
        20395990.356,
    }};
    double max_schur_error = 0.0;
    for (size_t i = 0; i < result.modes.size(); ++i) {
        const auto &candidate = result.modes[i];
        const auto &cert = candidate.certificate;
        if (cert.flags != required_flags || cert.backward_error > options.backward_error_tol ||
            cert.acoustic_backward_error > options.backward_error_tol ||
            cert.pole_separation < 1.0e-10 ||
            cert.magnetic_participation < options.min_magnetic_participation ||
            candidate.mode.omega_rad_s.real() <= 0.0 || candidate.mode.omega_rad_s.imag() < -1.0e-8 ||
            std::abs(candidate.mode.frequency_hz - expected_frequency_hz[i]) >
                1.0e-5 * expected_frequency_hz[i] ||
            std::abs(candidate.mode.omega_rad_s.imag() - expected_imag_omega[i]) >
                1.0e-5 * expected_imag_omega[i]) {
            error = "dispersive NEP Bloch synthetic mode failed current-k Schur, acoustic, pole, participation, or passivity certification";
            return false;
        }
        max_schur_error = std::max(max_schur_error, cert.backward_error);
    }

    std::ostringstream stream;
    stream << std::setprecision(16)
           << "{\"ok\":true,\"bloch_k_rad_per_m\":[" << kx << ",0,0]"
           << ",\"coupling_phase_rad\":" << coupling_phase_rad
           << ",\"complex_coupling_imag\":" << coupling.imag()
           << ",\"retained_count\":" << result.modes.size()
           << ",\"lower_frequency_hz\":" << result.modes[0].mode.frequency_hz
           << ",\"upper_frequency_hz\":" << result.modes[1].mode.frequency_hz
           << ",\"max_schur_backward_error\":" << max_schur_error << "}";
    json = stream.str();
    return true;
}

static bool probe_dispersive_nep_bloch_demag_synthetic(std::string &json, std::string &error)
{
    constexpr double omega0 = 1.0e9;
    constexpr double kx = -2.5e7;
    const Complex acoustic_coupling = 0.08 * Complex(std::cos(0.63), std::sin(0.63));

    CoupledMagnonPolaronPencil pencil{};
    pencil.n_q = 2;
    pencil.n_u = 2;
    pencil.n_phi = 1;
    pencil.n_phi_demag = 1;
    pencil.u_fe_order = 1;
    pencil.lossless = false;
    pencil.k_rad_per_m = {kx, 0.0, 0.0};
    pencil.fm_volume_m3 = 1.0e-24;
    pencil.equilibrium_torque_valid = true;
    pencil.A_qq = probe_csr(2, 2, {{0, 0, {1.0, 0.0}}, {1, 1, {1.0, 0.0}}});
    pencil.G_qq = probe_csr(2, 2, {{0, 1, {1.0e-9, 0.0}}, {1, 0, {-1.0e-9, 0.0}}});
    pencil.D_qq = probe_csr(2, 2, {{0, 0, {2.0e-11, 0.0}}, {1, 1, {2.0e-11, 0.0}}});
    pencil.A_qu = probe_csr(2, 2, {{0, 0, acoustic_coupling}});
    pencil.A_uq = pencil.A_qu.adjoint();
    pencil.D_qu_barnett = probe_zero_csr(2, 2);
    pencil.D_uq_barnett = probe_zero_csr(2, 2);
    pencil.K_uu = probe_csr(2, 2, {{0, 0, {1.0, 0.0}}, {1, 1, {1.0, 0.0}}});
    pencil.D_uu = probe_csr(2, 2, {{0, 0, {4.0e-11, 0.0}}, {1, 1, {4.0e-11, 0.0}}});
    pencil.M_uu = probe_csr(2, 2, {{0, 0, {1.0e-18, 0.0}}, {1, 1, {1.0e-18, 0.0}}});
    pencil.P_phi = probe_csr(1, 1, {{0, 0, {1.0, 0.0}}});
    pencil.A_phiq = probe_csr(1, 2, {{0, 0, {250.0, 80.0}}, {0, 1, {-100.0, 30.0}}});
    const ComplexCsrMatrix aphiq_adjoint = pencil.A_phiq.adjoint();
    ComplexCsrBuilder aqphi_builder(2, 1);
    aqphi_builder.reserve(static_cast<size_t>(aphiq_adjoint.nnz()));
    for (int row = 0; row < aphiq_adjoint.n_rows; ++row) {
        for (int offset = aphiq_adjoint.row_offsets[static_cast<size_t>(row)];
             offset < aphiq_adjoint.row_offsets[static_cast<size_t>(row + 1)]; ++offset) {
            aqphi_builder.add(
                row,
                aphiq_adjoint.col_indices[static_cast<size_t>(offset)],
                -kMu0 * aphiq_adjoint.values[static_cast<size_t>(offset)]);
        }
    }
    pencil.A_qphi = aqphi_builder.finalize(true);
    pencil.build_congruent_scaling(omega0);

    dispersive_nep::Options options{};
    options.frequency_min_hz = 1.2e8;
    options.frequency_max_hz = 2.0e8;
    options.backward_error_tol = 1.0e-7;
    options.min_magnetic_participation = 0.02;
    options.max_candidates = 8u;
    dispersive_nep::Result result{};
    if (!dispersive_nep::solve(pencil, options, result, error)) return false;
    if (result.modes.size() != 2u) {
        error = "dispersive NEP signed-k demagnetization synthetic probe must retain both hybrid branches";
        return false;
    }

    double max_schur_error = 0.0;
    double max_potential_error = 0.0;
    for (const auto &candidate : result.modes) {
        const auto &cert = candidate.certificate;
        const uint32_t required_flags =
            FULLMAG_FEM_DISPERSIVE_NEP_CERT_SCHUR_OK |
            FULLMAG_FEM_DISPERSIVE_NEP_CERT_ACOUSTIC_OK |
            FULLMAG_FEM_DISPERSIVE_NEP_CERT_POLE_SEPARATED |
            FULLMAG_FEM_DISPERSIVE_NEP_CERT_MAGNETIC |
            FULLMAG_FEM_DISPERSIVE_NEP_CERT_PASSIVE;
        if (cert.flags != required_flags ||
            cert.backward_error > options.backward_error_tol ||
            cert.acoustic_backward_error > options.backward_error_tol ||
            cert.potential_backward_error > options.backward_error_tol) {
            error = "dispersive NEP signed-k demagnetization failed original complex Schur, acoustic, or potential certification";
            return false;
        }
        max_schur_error = std::max(max_schur_error, cert.backward_error);
        max_potential_error = std::max(max_potential_error, cert.potential_backward_error);
    }

    std::ostringstream stream;
    stream << std::setprecision(16)
           << "{\"ok\":true,\"bloch_k_rad_per_m\":[" << kx << ",0,0]"
           << ",\"n_phi_demag\":" << pencil.n_phi_demag
           << ",\"max_schur_backward_error\":" << max_schur_error
           << ",\"max_potential_backward_error\":" << max_potential_error
           << ",\"retained_count\":" << result.modes.size() << "}";
    json = stream.str();
    return true;
}

static bool probe_dispersive_nep_periodic_demag_blocks(std::string &json, std::string &error)
{
    constexpr double length = 20.0e-9;
    constexpr double kx = 0.37 / length;
    auto mesh = build_probe_layered_hex8(
        3, 2, length, length, {0.0, 0.25 * length, 0.75 * length, length}, {0u, 1u, 0u});
    auto nid = [](int ix, int iy, int iz) -> uint32_t {
        constexpr int px = 4;
        constexpr int py = 3;
        return static_cast<uint32_t>(ix + px * (iy + py * iz));
    };
    for (int iz = 0; iz <= 3; ++iz) {
        for (int iy = 0; iy <= 2; ++iy) {
            mesh.periodic_node_pairs.push_back(nid(0, iy, iz));
            mesh.periodic_node_pairs.push_back(nid(3, iy, iz));
        }
        for (int ix = 0; ix <= 3; ++ix) {
            mesh.periodic_node_pairs.push_back(nid(ix, 0, iz));
            mesh.periodic_node_pairs.push_back(nid(ix, 2, iz));
        }
    }

    MechanicalSubMeshSpace space;
    if (!space.build_from_parent(mesh, {1u}, {1u}, 1, error)) return false;
    std::vector<double> m0(3u * mesh.n_nodes, 0.0);
    for (uint32_t node = 0; node < mesh.n_nodes; ++node) {
        m0[2u * mesh.n_nodes + node] = 1.0;
    }
    std::vector<double> u0(3u * space.n_mech_vertices, 0.0);
    const auto yig = make_yig_material(1u, false);

    auto assemble = [&](const std::array<double, 3> &k, CoupledMagnonPolaronPencil &p) {
        MagnonPolaron3DAssemblyOptions opts{};
        opts.k_rad_per_m = k;
        opts.periodic_axis_mask = 0x3u;
        opts.require_explicit_periodic_pair_equivalence = true;
        opts.include_demag = true;
        opts.airbox_dirichlet_outer = true;
        opts.airbox_outer_bdr_attr = 0; // Synthetic probe uses the nonperiodic z-cap fallback.
        opts.h_ext_a_m = {0.0, 0.0, 1.0e5};
        opts.aex_uniform_j_m = 3.7e-12;
        return assemble_coupled_magnon_polaron_3d(
            mesh, space, {yig}, MechanicalConstraintSet{}, m0.data(), u0.data(), opts, p, error);
    };

    CoupledMagnonPolaronPencil plus, minus, gamma;
    if (!assemble({kx, 0.0, 0.0}, plus)) return false;
    if (!assemble({-kx, 0.0, 0.0}, minus)) return false;
    if (!assemble({0.0, 0.0, 0.0}, gamma)) return false;
    if (plus.n_phi_demag <= 0 || plus.assembled_airbox_outer_facets <= 0 || plus.phi_gauge_pin_applied ||
        minus.n_phi_demag != plus.n_phi_demag || minus.assembled_airbox_outer_facets <= 0 ||
        minus.phi_gauge_pin_applied || gamma.n_phi_demag <= 0 ||
        gamma.assembled_airbox_outer_facets <= 0 || gamma.phi_gauge_pin_applied) {
        error = "periodic dynamic demagnetization assembly omitted the open Dirichlet airbox potential or applied a gauge pin";
        return false;
    }

    auto dense_conjugate_error = [](const ComplexCsrMatrix &a, const ComplexCsrMatrix &b) {
        if (a.n_rows != b.n_rows || a.n_cols != b.n_cols) return std::numeric_limits<double>::infinity();
        const auto av = a.to_dense_row_major();
        const auto bv = b.to_dense_row_major();
        long double diff_sq = 0.0L, scale_sq = 0.0L;
        for (size_t i = 0; i < av.size(); ++i) {
            diff_sq += static_cast<long double>(std::norm(av[i] - std::conj(bv[i])));
            scale_sq += static_cast<long double>(std::norm(av[i]) + std::norm(bv[i]));
        }
        return std::sqrt(static_cast<double>(diff_sq)) /
            (std::sqrt(static_cast<double>(scale_sq)) + 1.0e-300);
    };
    auto relative_reciprocity_error = [](const ComplexCsrMatrix &aqphi, const ComplexCsrMatrix &aphiq) {
        if (aqphi.n_rows != aphiq.n_cols || aqphi.n_cols != aphiq.n_rows) {
            return std::numeric_limits<double>::infinity();
        }
        const auto av = aqphi.to_dense_row_major();
        const auto hv = aphiq.adjoint().to_dense_row_major();
        long double diff_sq = 0.0L;
        for (size_t i = 0; i < av.size(); ++i) {
            diff_sq += static_cast<long double>(std::norm(av[i] + kMu0 * hv[i]));
        }
        return std::sqrt(static_cast<double>(diff_sq)) /
            (aqphi.frobenius_norm() + kMu0 * aphiq.frobenius_norm() + 1.0e-300);
    };
    auto imaginary_norm = [](const ComplexCsrMatrix &matrix) {
        long double imaginary_sq = 0.0L;
        for (const Complex &value : matrix.values) imaginary_sq += static_cast<long double>(value.imag() * value.imag());
        return std::sqrt(static_cast<double>(imaginary_sq));
    };
    auto imaginary_fraction = [&](const ComplexCsrMatrix &matrix) {
        return imaginary_norm(matrix) / (matrix.frobenius_norm() + 1.0e-300);
    };

    const double plus_hermitian_error = plus.P_phi.hermitian_rel_error();
    const double minus_hermitian_error = minus.P_phi.hermitian_rel_error();
    const double hermitian_error = std::max(plus_hermitian_error, minus_hermitian_error);
    const double plus_reciprocity_error = relative_reciprocity_error(plus.A_qphi, plus.A_phiq);
    const double minus_reciprocity_error = relative_reciprocity_error(minus.A_qphi, minus.A_phiq);
    const double reciprocity_error = std::max(plus_reciprocity_error, minus_reciprocity_error);
    const double p_opposite_sector_error = dense_conjugate_error(plus.P_phi, minus.P_phi);
    const double aphiq_opposite_sector_error = dense_conjugate_error(plus.A_phiq, minus.A_phiq);
    const double aqphi_opposite_sector_error = dense_conjugate_error(plus.A_qphi, minus.A_qphi);
    const double opposite_sector_error = std::max({
        p_opposite_sector_error,
        aphiq_opposite_sector_error,
        aqphi_opposite_sector_error});
    const double gamma_p_imaginary_fraction = imaginary_fraction(gamma.P_phi);
    const double gamma_a_imaginary_fraction = imaginary_fraction(gamma.A_phiq);
    const double gamma_aqphi_imaginary_fraction = imaginary_fraction(gamma.A_qphi);
    const double gamma_imaginary_fraction = std::max({
        gamma_p_imaginary_fraction,
        gamma_a_imaginary_fraction,
        gamma_aqphi_imaginary_fraction});
    const double plus_p_imaginary_fraction = imaginary_fraction(plus.P_phi);
    const double plus_a_imaginary_fraction = imaginary_fraction(plus.A_phiq);
    const double plus_aqphi_imaginary_fraction = imaginary_fraction(plus.A_qphi);
    if (!(hermitian_error <= 1.0e-10) || !(reciprocity_error <= 1.0e-10) ||
        !(opposite_sector_error <= 1.0e-10) || !(gamma_imaginary_fraction <= 1.0e-14) ||
        !(plus_p_imaginary_fraction > 1.0e-8) || !(plus_a_imaginary_fraction > 1.0e-8) ||
        !(plus_aqphi_imaginary_fraction > 1.0e-8)) {
        std::ostringstream failure;
        failure << std::setprecision(16)
                << "periodic dynamic demagnetization block check failed; metrics={"
                << "P_phi_hermitian_rel_error_plus:" << plus_hermitian_error
                << ",P_phi_hermitian_rel_error_minus:" << minus_hermitian_error
                << ",A_qphi_reciprocity_rel_error_plus:" << plus_reciprocity_error
                << ",A_qphi_reciprocity_rel_error_minus:" << minus_reciprocity_error
                << ",P_phi_opposite_sector_conjugation_rel_error:" << p_opposite_sector_error
                << ",A_phiq_opposite_sector_conjugation_rel_error:" << aphiq_opposite_sector_error
                << ",A_qphi_opposite_sector_conjugation_rel_error:" << aqphi_opposite_sector_error
                << ",Gamma_P_phi_imaginary_fraction:" << gamma_p_imaginary_fraction
                << ",Gamma_A_phiq_imaginary_fraction:" << gamma_a_imaginary_fraction
                << ",Gamma_A_qphi_imaginary_fraction:" << gamma_aqphi_imaginary_fraction
                << ",plus_k_P_phi_imaginary_fraction:" << plus_p_imaginary_fraction
                << ",plus_k_P_phi_imaginary_norm:" << imaginary_norm(plus.P_phi)
                << ",plus_k_P_phi_frobenius_norm:" << plus.P_phi.frobenius_norm()
                << ",plus_k_A_phiq_imaginary_fraction:" << plus_a_imaginary_fraction
                << ",plus_k_A_phiq_imaginary_norm:" << imaginary_norm(plus.A_phiq)
                << ",plus_k_A_phiq_frobenius_norm:" << plus.A_phiq.frobenius_norm()
                << ",plus_k_A_qphi_imaginary_fraction:" << plus_aqphi_imaginary_fraction
                << ",plus_k_A_qphi_imaginary_norm:" << imaginary_norm(plus.A_qphi)
                << ",plus_k_A_qphi_frobenius_norm:" << plus.A_qphi.frobenius_norm()
                << ",thresholds:{symmetry:1e-10,Gamma_imaginary_fraction:1e-14,nonzero_k_imaginary_fraction:1e-8}"
                << "}";
        error = failure.str();
        return false;
    }

    std::ostringstream stream;
    stream << std::setprecision(16)
           << "{\"ok\":true,\"periodic_axis_mask\":3"
           << ",\"n_phi_demag\":" << plus.n_phi_demag
           << ",\"assembled_outer_facets\":" << plus.assembled_airbox_outer_facets
           << ",\"phi_gauge_pin_applied\":false"
           << ",\"P_phi_hermitian_rel_error\":" << hermitian_error
           << ",\"P_phi_hermitian_rel_error_plus\":" << plus_hermitian_error
           << ",\"P_phi_hermitian_rel_error_minus\":" << minus_hermitian_error
           << ",\"A_qphi_reciprocity_rel_error\":" << reciprocity_error
           << ",\"A_qphi_reciprocity_rel_error_plus\":" << plus_reciprocity_error
           << ",\"A_qphi_reciprocity_rel_error_minus\":" << minus_reciprocity_error
           << ",\"opposite_sector_conjugation_rel_error\":" << opposite_sector_error
           << ",\"P_phi_opposite_sector_conjugation_rel_error\":" << p_opposite_sector_error
           << ",\"A_phiq_opposite_sector_conjugation_rel_error\":" << aphiq_opposite_sector_error
           << ",\"A_qphi_opposite_sector_conjugation_rel_error\":" << aqphi_opposite_sector_error
           << ",\"Gamma_imaginary_fraction\":" << gamma_imaginary_fraction
           << ",\"Gamma_P_phi_imaginary_fraction\":" << gamma_p_imaginary_fraction
           << ",\"Gamma_A_phiq_imaginary_fraction\":" << gamma_a_imaginary_fraction
           << ",\"Gamma_A_qphi_imaginary_fraction\":" << gamma_aqphi_imaginary_fraction
           << ",\"plus_k_P_phi_imaginary_fraction\":" << plus_p_imaginary_fraction
           << ",\"plus_k_P_phi_imaginary_norm\":" << imaginary_norm(plus.P_phi)
           << ",\"plus_k_P_phi_frobenius_norm\":" << plus.P_phi.frobenius_norm()
           << ",\"plus_k_A_phiq_imaginary_fraction\":" << plus_a_imaginary_fraction
           << ",\"plus_k_A_phiq_imaginary_norm\":" << imaginary_norm(plus.A_phiq)
           << ",\"plus_k_A_phiq_frobenius_norm\":" << plus.A_phiq.frobenius_norm()
           << ",\"plus_k_A_qphi_imaginary_fraction\":" << plus_aqphi_imaginary_fraction
           << ",\"plus_k_A_qphi_imaginary_norm\":" << imaginary_norm(plus.A_qphi)
           << ",\"plus_k_A_qphi_frobenius_norm\":" << plus.A_qphi.frobenius_norm() << "}";
    json = stream.str();
    return true;
}

static bool probe_dispersive_nep_periodic_quotient(std::string &json, std::string &error)
{
    constexpr double length = 20.0e-9;
    auto mesh = build_probe_tet4_box(1, 1, 1, 0.0, 0.0, 0.0, length, length, length);
    mesh.periodic_node_pairs = {0u, 1u}; // Deliberately omit most x/y seam pairs.

    auto make_space = [&](const FemMeshRuntimeState &source, MechanicalSubMeshSpace &space) {
        return space.build_from_parent(source, {1u}, {1u}, 1, error);
    };
    auto make_equilibrium = [](const FemMeshRuntimeState &source,
                               const MechanicalSubMeshSpace &space,
                               std::vector<double> &m0,
                               std::vector<double> &u0) {
        m0.assign(3u * source.n_nodes, 0.0);
        for (uint32_t node = 0; node < source.n_nodes; ++node) m0[2u * source.n_nodes + node] = 1.0;
        u0.assign(3u * space.n_mech_vertices, 0.0);
    };
    auto make_options = [&]() {
        MagnonPolaron3DAssemblyOptions opts{};
        opts.k_rad_per_m = {0.25 / length, 0.0, 0.0};
        opts.periodic_axis_mask = 0x3u;
        opts.aex_uniform_j_m = 3.7e-12;
        opts.h_ext_a_m = {0.0, 0.0, 1.0e5};
        opts.include_demag = false;
        opts.require_explicit_periodic_pair_equivalence = true;
        return opts;
    };

    MechanicalSubMeshSpace incomplete_space;
    if (!make_space(mesh, incomplete_space)) return false;
    std::vector<double> incomplete_m0, incomplete_u0;
    make_equilibrium(mesh, incomplete_space, incomplete_m0, incomplete_u0);
    CoupledMagnonPolaronPencil incomplete_pencil;
    const bool incomplete_accepted = assemble_coupled_magnon_polaron_3d(
        mesh, incomplete_space, {make_yig_material(1u, false)}, MechanicalConstraintSet{},
        incomplete_m0.data(), incomplete_u0.data(), make_options(), incomplete_pencil, error);
    if (incomplete_accepted || error.find("NEP exact periodic quotient") == std::string::npos) {
        error = "NEP periodic quotient guard failed to reject bbox joins absent from explicit parent pairs";
        return false;
    }

    error.clear();
    // Both x and y seam pairs exercise transitive corner classes.
    mesh.periodic_node_pairs = {
        0u, 1u, 2u, 3u, 4u, 5u, 6u, 7u,
        0u, 2u, 1u, 3u, 4u, 6u, 5u, 7u,
    };
    MechanicalSubMeshSpace complete_space;
    if (!make_space(mesh, complete_space)) return false;
    std::vector<double> complete_m0, complete_u0;
    make_equilibrium(mesh, complete_space, complete_m0, complete_u0);
    CoupledMagnonPolaronPencil complete_pencil;
    if (!assemble_coupled_magnon_polaron_3d(
            mesh, complete_space, {make_yig_material(1u, false)}, MechanicalConstraintSet{},
            complete_m0.data(), complete_u0.data(), make_options(), complete_pencil, error)) {
        error = "NEP periodic quotient guard rejected matching explicit parent and P1 displacement pairs: " + error;
        return false;
    }

    std::ostringstream stream;
    stream << "{\"ok\":true,\"rejected_unlisted_bbox_join\":true"
           << ",\"accepted_matching_parent_p1_quotients\":true"
           << ",\"mechanical_p1_dofs\":" << complete_pencil.n_u << "}";
    json = stream.str();
    return true;
}

// A sloped roof gives a non-affine isoparametric map, while the physical affine
// displacement remains exactly representable. The x-periodic seam folds its nodes.
static bool probe_driven_harmonic_element_tensors(std::string &json, std::string &error) {
    constexpr double length = 20e-9, slope = 0.6, kx = 0.7 / length, omega = kTwoPi * 5e9;
    const std::array<Complex, 3> dy{{{2e-6, -1e-6}, {3e-6, 4e-6}, {-3e-6, 1e-6}}};
    const std::array<Complex, 3> dz{{{1e-6, 2e-6}, {-2e-6, 3e-6}, {4e-6, -2e-6}}};
    const std::array<Complex, 3> bias{{{1e-6, 3e-6}, {-4e-6, 2e-6}, {2e-6, -1e-6}}};
    const Complex qx(0.002, -0.003), qy(-0.001, 0.004);
    double worst_eps = 0.0, worst_sigma = 0.0;
    for (bool prism : {false, true}) {
        auto mesh = build_probe_layered_hex8(1, 1, length, length, {0.0, length}, {1u});
        if (prism) {
            mesh.n_elements = 2;
            mesh.cell_nodes = {0, 1, 3, 4, 5, 7, 0, 3, 2, 4, 7, 6};
            mesh.cell_offsets = {0, 6, 12};
            mesh.cell_types.assign(2, FULLMAG_FEM_CELL_PRISM6);
            mesh.cell_global_ordinals = {0, 1};
            mesh.cell_markers.assign(2, 1);
        }
        for (size_t i = 0; i < mesh.n_nodes; ++i)
            mesh.nodes_xyz[3*i+2] *= 1.0 + slope * mesh.nodes_xyz[3*i+1] / length;
        MechanicalSubMeshSpace space;
        if (!space.build_from_parent(mesh, {1u}, {1u}, 1, error)) return false;
        MechanicalConstraintSet constraints{};
        std::vector<ElasticRegionMaterial> materials{make_yig_material(1u, false)};
        auto &mat = materials.front();
        mat.has_kelvin_voigt = true;
        mat.rayleigh_beta_s = 1.5e-12;
        for (int j = 0; j < 6; ++j) mat.eta_lab[j][j] = 0.1 * (j+1);
        mat.eta_lab[0][4] = mat.eta_lab[4][0] = 0.05;
        std::vector<double> m0(3*mesh.n_nodes), u0(3*space.n_mech_vertices);
        std::fill(m0.begin()+2*mesh.n_nodes, m0.end(), 1.0);
        MagnonPolaron3DAssemblyOptions opts{};
        opts.k_rad_per_m = {kx, 0.0, 0.0}; opts.periodic_axis_mask = 1;
        opts.include_damping = true; opts.h_ext_a_m = {0, 0, 1e5};
        HarmonicElementOperators fields{}; fields.need_stress = true;
        opts.harmonic_elements = &fields;
        CoupledMagnonPolaronPencil pencil;
        if (!assemble_coupled_magnon_polaron_3d(mesh, space, materials, constraints,
                m0.data(), u0.data(), opts, pencil, error)) return false;
        UnscaledDrivenResponsePoint point{};
        point.omega_rad_s = omega;
        point.q.resize(pencil.n_q); point.u.resize(pencil.n_u);
        for (int j = 0; j < pencil.n_q; j += 2) { point.q[j] = qx; point.q[j+1] = qy; }
        for (size_t i = 0; i < space.n_mech_vertices; ++i) {
            const size_t p = space.mech_vertex_to_parent[i];
            for (size_t j = 0; j < 3; ++j) {
                const int dof = pencil.full_u_dof_to_free[3*i+j];
                point.u[dof] = length * bias[j] + dy[j] * mesh.nodes_xyz[3*p+1] + dz[j] * mesh.nodes_xyz[3*p+2];
            }
        }
        std::vector<double> eps(12*mesh.n_elements), sigma(12*mesh.n_elements);
        if (!write_harmonic_element_tensors(fields, space, materials, point, true, eps.data(), sigma.data(), error)) return false;
        for (size_t e = 0; e < mesh.n_elements; ++e) {
            // Horizontal triangle/square moments of y and y². Integrate vertically to h(y).
            const double my = prism ? (e == 0 ? 1.0/3 : 2.0/3) : 0.5;
            const double my2 = prism ? (e == 0 ? 1.0/6 : 0.5) : 1.0/3;
            const double h = 1+slope*my;
            const double ybar = length*(my+slope*my2)/h;
            const double zbar = 0.5*length*(1+2*slope*my+slope*slope*my2)/h;
            Complex dx[3]{};
            for (int j = 0; j < 3; ++j) dx[j] = Complex(0, -kx)*(length*bias[j]+ybar*dy[j]+zbar*dz[j]);
            const std::array<Complex, 6> gamma{{dx[0], dy[1], dz[2], dy[2]+dz[1], dx[2]+dz[0], dx[1]+dy[0]}};
            for (int j = 0; j < 6; ++j) {
                Complex expected = j==3 ? mat.b2_j_m3*qy : (j==4 ? mat.b2_j_m3*qx : Complex{});
                for (int t = 0; t < 6; ++t) expected += Complex(mat.c_lab[j][t],
                    omega*(mat.eta_lab[j][t]+mat.rayleigh_beta_s*mat.c_lab[j][t]))*gamma[t];
                const size_t idx = 12*e+2*j;
                const Complex actual(sigma[idx], sigma[idx+1]);
                worst_eps = std::max(worst_eps, std::abs(Complex(eps[idx],eps[idx+1]) - (j<3?1.0:0.5)*gamma[j])/1e-5);
                worst_sigma = std::max(worst_sigma, std::abs(actual-expected)/1e6);
            }
        }
    }
    std::ostringstream stream;
    stream << std::setprecision(16) << "{\"scaled_strain_error\":" << worst_eps << ",\"scaled_stress_error\":" << worst_sigma << "}";
    json = stream.str();
    return true;
}

bool run_fem_magnon_polaron_probe_json(
    const char *case_name,
    std::string &out_json,
    std::string &error)
{
    error.clear();
    out_json.clear();
    if (case_name == nullptr || std::strlen(case_name) == 0u) {
        error = "run_fem_magnon_polaron_probe_json: empty case_name";
        return false;
    }
    const std::string c(case_name);
    if (c == "yig_anticrossing_cpu") {
        return probe_yig_anticrossing(false, out_json, error);
    }
    if (c == "yig_anticrossing_gpu") {
        return probe_yig_anticrossing(true, out_json, error);
    }
    if (c == "hbar_sylvester_inertia_mpi") {
        return probe_hbar_sylvester_inertia(false, out_json, error);
    }
    if (c == "hbar_sylvester_inertia_gpu") {
        return probe_hbar_sylvester_inertia(true, out_json, error);
    }
    if (c == "waveguide_2p5d_and_branch_tracking") {
        return probe_waveguide_2p5d_and_branch_tracking(out_json, error);
    }
    if (c == "floquet_airbox_dynamic_demag_audit") {
        return probe_floquet_airbox_dynamic_demag_audit(out_json, error);
    }
    if (c == "driven_harmonic_element_tensors") return probe_driven_harmonic_element_tensors(out_json, error);
    if (c == "fix_round1_audit_checks") {
        return probe_fix_round1_audit_checks(out_json, error);
    }
    if (c == "dispersive_nep_synthetic") {
        return probe_dispersive_nep_synthetic(out_json, error);
    }
    if (c == "dispersive_nep_poisson_factor_reuse") {
        return probe_dispersive_nep_poisson_factor_reuse(out_json, error);
    }
    if (c == "dispersive_nep_bloch_synthetic") {
        return probe_dispersive_nep_bloch_synthetic(out_json, error);
    }
    if (c == "dispersive_nep_bloch_demag_synthetic") {
        return probe_dispersive_nep_bloch_demag_synthetic(out_json, error);
    }
    if (c == "dispersive_nep_periodic_demag_blocks") {
        return probe_dispersive_nep_periodic_demag_blocks(out_json, error);
    }
    if (c == "dispersive_nep_periodic_quotient") {
        return probe_dispersive_nep_periodic_quotient(out_json, error);
    }
    error = "run_fem_magnon_polaron_probe_json: unknown case '" + c + "'";
    return false;
}

#endif // FULLMAG_HAS_MFEM_STACK

} // namespace fullmag::fem::magnon_polaron
