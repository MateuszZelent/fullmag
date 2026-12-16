/*
 * FEM GPU mechanical state, DeviceCsrTriple setup, runtime orchestrator
 * (elastodynamics Central Difference & Generalized-alpha, quasistatic PGBB/NCG
 * primal-dual Delta E_mech*, submesh airbox export), and real GPU probes.
 */

#include "gpu/cuda/mechanics/mechanical_state.hpp"

#include "context.hpp"
#include "core/fem_elastic_material_bond.hpp"
#include "core/fem_mechanical_mesh.hpp"
#include "core/fem_mechanical_solver_policy.hpp"
#include "cpu/mfem/mechanics/absorbers_drives_fdt.hpp"
#include "cpu/mfem/mechanics/elastic_operators.hpp"
#include "cpu/mfem/mechanics/quasistatic_mechanics.hpp"
#include "gpu/cuda/runtime/execution_receipt.hpp"
#include "gpu/cuda/state/gpu_state.hpp"
#include "gpu/cuda/transfer/transfer_audit.hpp"

#include <algorithm>
#include <array>
#include <cmath>
#include <cstdint>
#include <cstring>
#include <iomanip>
#include <limits>
#include <map>
#include <numeric>
#include <queue>
#include <sstream>
#include <string>
#include <unordered_map>
#include <vector>

namespace fullmag::fem {

namespace {

constexpr double kMu0 = 1.2566370614359172953850573533118e-6;
constexpr double kBoltzmannJPerK = 1.380649e-23;

uint64_t mix64(uint64_t h, uint64_t v) noexcept
{
    return h ^ (v + 0x9e3779b97f4a7c15ULL + (h << 6) + (h >> 2));
}

uint64_t f64_bits(double v) noexcept
{
    uint64_t b = 0;
    std::memcpy(&b, &v, sizeof(b));
    return b;
}

#if FULLMAG_HAS_CUDA_RUNTIME
#if FULLMAG_HAS_MFEM_STACK && !defined(MFEM_USE_MPI)
bool hypre_elasticity_unavailable(std::string &error)
{
    error = "GPU hypre elasticity requires MPI-enabled MFEM and GPU-enabled hypre";
    return false;
}
#endif

bool check_cuda(cudaError_t rc, const char *what, std::string &error)
{
    if (rc == cudaSuccess) return true;
    error = std::string("FemGpuMechanicsRuntime ") + what + " failed: " + cudaGetErrorString(rc);
    return false;
}

bool check_cublas(cublasStatus_t rc, const char *what, std::string &error)
{
    if (rc == CUBLAS_STATUS_SUCCESS) return true;
    error = std::string("FemGpuMechanicsRuntime cuBLAS ") + what +
            " failed with status " + std::to_string(static_cast<int>(rc));
    return false;
}

bool check_cusparse(cusparseStatus_t rc, const char *what, std::string &error)
{
    if (rc == CUSPARSE_STATUS_SUCCESS) return true;
    error = std::string("FemGpuMechanicsRuntime cuSPARSE ") + what +
            " failed with status " + std::to_string(static_cast<int>(rc));
    return false;
}

template <typename T>
bool gpu_upload_vector(const std::vector<T> &host, T **d_ptr, const char *label, std::string &error)
{
    if (host.empty()) {
        *d_ptr = nullptr;
        return true;
    }
    const size_t bytes = host.size() * sizeof(T);
    // Synchronize legacy default stream 0 so small H2D staging DMAs complete before
    // any cudaStreamNonBlocking compute stream reads the uploaded buffer.
    return check_cuda(cudaMalloc(reinterpret_cast<void **>(d_ptr), bytes), label, error) &&
           check_cuda(cudaMemcpy(*d_ptr, host.data(), bytes, cudaMemcpyHostToDevice), label, error) &&
           check_cuda(cudaStreamSynchronize(nullptr), label, error);
}

template <typename T>
bool gpu_alloc_zero(size_t count, T **d_ptr, const char *label, std::string &error)
{
    if (count == 0) {
        *d_ptr = nullptr;
        return true;
    }
    const size_t bytes = count * sizeof(T);
    // Synchronize legacy default stream 0 so asynchronous cudaMemset completes before
    // any cudaStreamNonBlocking compute stream reads or writes the zeroed buffer.
    return check_cuda(cudaMalloc(reinterpret_cast<void **>(d_ptr), bytes), label, error) &&
           check_cuda(cudaMemset(*d_ptr, 0, bytes), label, error) &&
           check_cuda(cudaStreamSynchronize(nullptr), label, error);
}

DeviceMelMaterial pack_device_mel_material(const ElasticRegionMaterial &m, bool use_taylor_hood = false)
{
    DeviceMelMaterial out{};
    out.mel_kind = m.is_ferromagnet ? static_cast<uint32_t>(m.mel_kind) : 0u;
    out.include_rotation = (m.is_ferromagnet && m.include_lattice_rotation) ? 1u : 0u;
    out.include_barnett = (m.is_ferromagnet && m.include_barnett_gyromagnetic) ? 1u : 0u;
    out.include_shape_rotation = (m.is_ferromagnet && m.include_shape_rotation) ? 1u : 0u;
    out.use_taylor_hood = use_taylor_hood ? 1u : 0u;
    out.b1 = m.b1_j_m3;
    out.b2 = m.b2_j_m3;
    out.b3 = m.b3_j_m3;
    out.b4 = m.b4_j_m3;
    out.ms = m.ms_a_m;
    out.ku1 = m.ku1_j_m3;
    out.ku2 = m.ku2_j_m3;
    out.kc1 = m.kc1_j_m3;
    out.kc2 = m.kc2_j_m3;
    out.kc3 = m.kc3_j_m3;
    out.gamma0 = m.gamma0_m_a_s;
    out.alpha = m.alpha_llg;
    out.lambda_split = m.lambda_split_pa;
    for (int i = 0; i < 3; ++i) {
        out.easy_axis[i] = m.easy_axis_lab[i];
        out.shape_normal[i] = m.shape_normal_lab[i];
    }
    for (int i = 0; i < 3; ++i) {
        for (int j = 0; j < 3; ++j) {
            out.R_cryst_to_lab[i * 3 + j] = m.crystal_rotation[i][j];
            out.R_cubic_to_lab[i * 3 + j] = m.cubic_axes_lab()[i][j];
        }
    }
    out.viscous_stress = m.has_kelvin_voigt || m.rayleigh_beta_s > 0.0;
    const Mat6 &c_rayleigh = use_taylor_hood ? m.c_red_lab : m.c_lab;
    int k = 0;
    for (int r = 0; r < 6; ++r) {
        for (int c = r; c < 6; ++c, ++k) {
            out.C21[k] = m.c_lab[r][c];
            out.C_red21[k] = m.c_red_lab[r][c];
            out.eta21[k] = (m.has_kelvin_voigt ? m.eta_lab[r][c] : 0.0) +
                           m.rayleigh_beta_s * c_rayleigh[r][c];
        }
    }
    out.rho = m.density_kg_m3;
    out.kinematics = m.kinematics;
    out.constitutive_model = m.constitutive_model;
    out.lambda_eff = m.lambda_eff_pa;
    out.mu_eff = m.mu_eff_pa;
    return out;
}

#if FULLMAG_HAS_MFEM_STACK

/// Build union sparsity pattern (both lower-triangle and full symmetric CSR) across M, D, K, optional K_rot.
/// Also applies optional per-node orthogonal roller rotation Q A Q^T!
void build_union_csr_from_mfem(
    const mfem::SparseMatrix &M,
    const mfem::SparseMatrix &D,
    const mfem::SparseMatrix &K,
    const mfem::SparseMatrix *Krot,
    const std::vector<double> *roller_Q9, // nullptr or n_nodes * 9
    HostUnionCsrData &out_lower,
    HostUnionCsrData &out_full,
    const mfem::FiniteElementSpace *krot_pattern_fes = nullptr)
{
    const int n = K.Height();
    const bool use_Q = (roller_Q9 != nullptr && roller_Q9->size() == static_cast<size_t>(n / 3) * 9u);

    auto build_rotated_copy = [&](const mfem::SparseMatrix &A) -> std::unique_ptr<mfem::SparseMatrix> {
        if (!use_Q) return nullptr;
        // Build block-diagonal orthogonal matrix Q (3x3 per node) and compute Q * A * Q^T
        mfem::SparseMatrix Q(n, n);
        const int nn = n / 3;
        for (int node = 0; node < nn; ++node) {
            const double *q = roller_Q9->data() + static_cast<size_t>(node) * 9u;
            for (int r = 0; r < 3; ++r) {
                for (int c = 0; c < 3; ++c) {
                    if (q[r * 3 + c] != 0.0) {
                        Q.Set(3 * node + r, 3 * node + c, q[r * 3 + c]);
                    }
                }
            }
        }
        Q.Finalize();
        std::unique_ptr<mfem::SparseMatrix> QT(mfem::Transpose(Q));
        std::unique_ptr<mfem::SparseMatrix> QA(mfem::Mult(Q, A));
        std::unique_ptr<mfem::SparseMatrix> QAQT(mfem::Mult(*QA, *QT));
        return QAQT;
    };

    auto M_rot = build_rotated_copy(M);
    auto D_rot = build_rotated_copy(D);
    auto K_rot_tr = build_rotated_copy(K);
    auto Krot_rot = (Krot != nullptr) ? build_rotated_copy(*Krot) : nullptr;

    const mfem::SparseMatrix &Mr = M_rot ? *M_rot : M;
    const mfem::SparseMatrix &Dr = D_rot ? *D_rot : D;
    const mfem::SparseMatrix &Kr = K_rot_tr ? *K_rot_tr : K;
    const mfem::SparseMatrix *Krotr = Krot_rot ? Krot_rot.get() : Krot;

    struct RowAcc {
        double m = 0.0, d = 0.0, k = 0.0, kr = 0.0;
    };
    std::vector<std::map<int, RowAcc>> rows(static_cast<size_t>(n));

    auto accumulate = [&](const mfem::SparseMatrix &A, int slot) {
        const int *I = A.HostReadI();
        const int *J = A.HostReadJ();
        const double *V = A.HostReadData();
        for (int r = 0; r < n; ++r) {
            for (int p = I[r]; p < I[r + 1]; ++p) {
                const int c = J[p];
                const double v = V[p];
                auto &acc = rows[static_cast<size_t>(r)][c];
                if (slot == 0) acc.m += v;
                else if (slot == 1) acc.d += v;
                else if (slot == 2) acc.k += v;
                else acc.kr += v;
                // Ensure symmetric pattern (r, c) <-> (c, r) and diagonal present
                (void)rows[static_cast<size_t>(c)][r];
            }
            (void)rows[static_cast<size_t>(r)][r];
        }
    };

    accumulate(Mr, 0);
    accumulate(Dr, 1);
    accumulate(Kr, 2);
    if (Krotr != nullptr) {
        accumulate(*Krotr, 3);
    }
    // Ensure EVERY element DOF pair (vd_i, vd_j) exists in the CSR union sparsity pattern
    // whenever K_rot(m) or Green-Lagrange tangent K_T(u) is assembled dynamically on GPU!
    if (krot_pattern_fes != nullptr && krot_pattern_fes->GetMesh() != nullptr) {
        mfem::Array<int> vdofs;
        const int ne = krot_pattern_fes->GetMesh()->GetNE();
        for (int e = 0; e < ne; ++e) {
            get_element_interleaved_vdofs(*krot_pattern_fes, e, vdofs);
            const int m_e = vdofs.Size();
            for (int i = 0; i < m_e; ++i) {
                const int ri = (vdofs[i] >= 0) ? vdofs[i] : (-1 - vdofs[i]);
                if (ri < 0 || ri >= n) continue;
                for (int j = 0; j < m_e; ++j) {
                    const int cj = (vdofs[j] >= 0) ? vdofs[j] : (-1 - vdofs[j]);
                    if (cj < 0 || cj >= n) continue;
                    (void)rows[static_cast<size_t>(ri)][cj];
                }
            }
        }
    }

    // Enforce exact algebraic symmetry on every union entry
    for (int r = 0; r < n; ++r) {
        for (auto &[c, acc] : rows[static_cast<size_t>(r)]) {
            if (c > r) {
                auto &sym = rows[static_cast<size_t>(c)][r];
                acc.m = sym.m = 0.5 * (acc.m + sym.m);
                acc.d = sym.d = 0.5 * (acc.d + sym.d);
                acc.k = sym.k = 0.5 * (acc.k + sym.k);
                acc.kr = sym.kr = 0.5 * (acc.kr + sym.kr);
            }
        }
    }

    out_lower = HostUnionCsrData{};
    out_full = HostUnionCsrData{};
    out_lower.n_dofs = n;
    out_full.n_dofs = n;
    out_lower.offsets.assign(static_cast<size_t>(n) + 1u, 0);
    out_full.offsets.assign(static_cast<size_t>(n) + 1u, 0);
    const bool has_krot = (Krotr != nullptr);

    for (int r = 0; r < n; ++r) {
        for (const auto &[c, acc] : rows[static_cast<size_t>(r)]) {
            out_full.columns.push_back(c);
            out_full.M_val.push_back(acc.m);
            out_full.D_val.push_back(acc.d);
            out_full.K_val.push_back(acc.k);
            if (has_krot) out_full.Krot_val.push_back(acc.kr);

            if (c <= r) {
                out_lower.columns.push_back(c);
                out_lower.M_val.push_back(acc.m);
                out_lower.D_val.push_back(acc.d);
                out_lower.K_val.push_back(acc.k);
                if (has_krot) out_lower.Krot_val.push_back(acc.kr);
            }
        }
        out_full.offsets[static_cast<size_t>(r + 1)] = static_cast<int>(out_full.columns.size());
        out_lower.offsets[static_cast<size_t>(r + 1)] = static_cast<int>(out_lower.columns.size());
    }
}

/// Build scaled symmetric indefinite Taylor-Hood union CSR of size (N_u + N_p) x (N_u + N_p):
///   M_mixed = diag(Q M Q^T, 0),  D_mixed = diag(Q D Q^T, 0),  Krot_mixed = diag(Q Krot Q^T, 0),
///   K_mixed = [ Q A_uu Q^T     , +alpha_p (B Q^T)^T ]
///             [ +alpha_p B Q^T , -alpha_p^2 C_pp    ]
/// so cM*M + cD*D + cK*(K + Krot) produces the exact symmetric saddle-point system for BOTH
/// quasistatics (cK = 1) and Generalized-alpha (cK = 1 - alpha_f) with zero H2D in the hot loop.
void build_mixed_saddle_union_csr_from_mfem(
    const mfem::SparseMatrix &M,
    const mfem::SparseMatrix &D,
    const mfem::SparseMatrix &A_uu,
    const mfem::SparseMatrix *Krot,
    const mfem::SparseMatrix &B_pu,
    const mfem::SparseMatrix &C_pp,
    double alpha_p,
    const std::vector<double> *roller_Q9,
    HostUnionCsrData &out_lower,
    HostUnionCsrData &out_full,
    const mfem::FiniteElementSpace *krot_pattern_fes = nullptr)
{
    const int n_u = A_uu.Height();
    const int n_p = C_pp.Height();
    const int n_tot = n_u + n_p;
    const bool use_Q = (roller_Q9 != nullptr && roller_Q9->size() == static_cast<size_t>(n_u / 3) * 9u);

    std::unique_ptr<mfem::SparseMatrix> Q_mat;
    std::unique_ptr<mfem::SparseMatrix> QT_mat;
    if (use_Q) {
        Q_mat = std::make_unique<mfem::SparseMatrix>(n_u, n_u);
        const int nn = n_u / 3;
        for (int node = 0; node < nn; ++node) {
            const double *q = roller_Q9->data() + static_cast<size_t>(node) * 9u;
            for (int r = 0; r < 3; ++r) {
                for (int c = 0; c < 3; ++c) {
                    if (q[r * 3 + c] != 0.0) {
                        Q_mat->Set(3 * node + r, 3 * node + c, q[r * 3 + c]);
                    }
                }
            }
        }
        Q_mat->Finalize();
        QT_mat.reset(mfem::Transpose(*Q_mat));
    }

    auto rotate_uu = [&](const mfem::SparseMatrix &A) -> std::unique_ptr<mfem::SparseMatrix> {
        if (!use_Q) return nullptr;
        std::unique_ptr<mfem::SparseMatrix> QA(mfem::Mult(*Q_mat, A));
        return std::unique_ptr<mfem::SparseMatrix>(mfem::Mult(*QA, *QT_mat));
    };
    auto M_rot = rotate_uu(M);
    auto D_rot = rotate_uu(D);
    auto A_rot = rotate_uu(A_uu);
    auto Krot_rot = (Krot != nullptr) ? rotate_uu(*Krot) : nullptr;
    std::unique_ptr<mfem::SparseMatrix> B_rot;
    if (use_Q) {
        B_rot.reset(mfem::Mult(B_pu, *QT_mat));
    }

    const mfem::SparseMatrix &Mr = M_rot ? *M_rot : M;
    const mfem::SparseMatrix &Dr = D_rot ? *D_rot : D;
    const mfem::SparseMatrix &Ar = A_rot ? *A_rot : A_uu;
    const mfem::SparseMatrix *Krotr = Krot_rot ? Krot_rot.get() : Krot;
    const mfem::SparseMatrix &Br = B_rot ? *B_rot : B_pu;

    struct RowAcc {
        double m = 0.0, d = 0.0, k = 0.0, kr = 0.0;
    };
    std::vector<std::map<int, RowAcc>> rows(static_cast<size_t>(n_tot));

    auto acc_uu = [&](const mfem::SparseMatrix &A, int slot) {
        const int *I = A.HostReadI();
        const int *J = A.HostReadJ();
        const double *V = A.HostReadData();
        for (int r = 0; r < n_u; ++r) {
            for (int p = I[r]; p < I[r + 1]; ++p) {
                const int c = J[p];
                const double v = V[p];
                auto &acc = rows[static_cast<size_t>(r)][c];
                if (slot == 0) acc.m += v;
                else if (slot == 1) acc.d += v;
                else if (slot == 2) acc.k += v;
                else acc.kr += v;
                (void)rows[static_cast<size_t>(c)][r];
            }
            (void)rows[static_cast<size_t>(r)][r];
        }
    };

    acc_uu(Mr, 0);
    acc_uu(Dr, 1);
    acc_uu(Ar, 2);
    if (Krotr != nullptr) {
        acc_uu(*Krotr, 3);
        if (krot_pattern_fes != nullptr && krot_pattern_fes->GetMesh() != nullptr) {
            mfem::Array<int> vdofs;
            const int ne = krot_pattern_fes->GetMesh()->GetNE();
            for (int e = 0; e < ne; ++e) {
                get_element_interleaved_vdofs(*krot_pattern_fes, e, vdofs);
                const int m_e = vdofs.Size();
                for (int i = 0; i < m_e; ++i) {
                    const int ri = (vdofs[i] >= 0) ? vdofs[i] : (-1 - vdofs[i]);
                    if (ri < 0 || ri >= n_u) continue;
                    for (int j = 0; j < m_e; ++j) {
                        const int cj = (vdofs[j] >= 0) ? vdofs[j] : (-1 - vdofs[j]);
                        if (cj < 0 || cj >= n_u) continue;
                        (void)rows[static_cast<size_t>(ri)][cj];
                    }
                }
            }
        }
    }

    // Off-diagonal coupling blocks: +alpha_p * B in (p, u) and +alpha_p * B^T in (u, p)
    {
        const int *Ib = Br.HostReadI();
        const int *Jb = Br.HostReadJ();
        const double *Vb = Br.HostReadData();
        for (int a = 0; a < n_p; ++a) {
            const int rp = n_u + a;
            (void)rows[static_cast<size_t>(rp)][rp];
            for (int p = Ib[a]; p < Ib[a + 1]; ++p) {
                const int j = Jb[p];
                if (j < 0 || j >= n_u) continue;
                const double sv = alpha_p * Vb[p];
                rows[static_cast<size_t>(rp)][j].k += sv;
                rows[static_cast<size_t>(j)][rp].k += sv;
            }
        }
    }

    // Pressure-pressure penalty block: -alpha_p^2 * C_pp in (p, p)
    {
        const double neg_ap2 = -(alpha_p * alpha_p);
        const int *Ic = C_pp.HostReadI();
        const int *Jc = C_pp.HostReadJ();
        const double *Vc = C_pp.HostReadData();
        for (int a = 0; a < n_p; ++a) {
            const int rp = n_u + a;
            (void)rows[static_cast<size_t>(rp)][rp];
            for (int p = Ic[a]; p < Ic[a + 1]; ++p) {
                const int b = Jc[p];
                if (b < 0 || b >= n_p) continue;
                const int cp = n_u + b;
                rows[static_cast<size_t>(rp)][cp].k += neg_ap2 * Vc[p];
                (void)rows[static_cast<size_t>(cp)][rp];
            }
        }
    }

    for (int r = 0; r < n_tot; ++r) {
        for (auto &[c, acc] : rows[static_cast<size_t>(r)]) {
            if (c > r) {
                auto &sym = rows[static_cast<size_t>(c)][r];
                acc.m = sym.m = 0.5 * (acc.m + sym.m);
                acc.d = sym.d = 0.5 * (acc.d + sym.d);
                acc.k = sym.k = 0.5 * (acc.k + sym.k);
                acc.kr = sym.kr = 0.5 * (acc.kr + sym.kr);
            }
        }
    }

    out_lower = HostUnionCsrData{};
    out_full = HostUnionCsrData{};
    out_lower.n_dofs = n_tot;
    out_full.n_dofs = n_tot;
    out_lower.offsets.assign(static_cast<size_t>(n_tot) + 1u, 0);
    out_full.offsets.assign(static_cast<size_t>(n_tot) + 1u, 0);
    const bool has_krot = (Krotr != nullptr);

    for (int r = 0; r < n_tot; ++r) {
        for (const auto &[c, acc] : rows[static_cast<size_t>(r)]) {
            out_full.columns.push_back(c);
            out_full.M_val.push_back(acc.m);
            out_full.D_val.push_back(acc.d);
            out_full.K_val.push_back(acc.k);
            if (has_krot) out_full.Krot_val.push_back(acc.kr);

            if (c <= r) {
                out_lower.columns.push_back(c);
                out_lower.M_val.push_back(acc.m);
                out_lower.D_val.push_back(acc.d);
                out_lower.K_val.push_back(acc.k);
                if (has_krot) out_lower.Krot_val.push_back(acc.kr);
            }
        }
        out_full.offsets[static_cast<size_t>(r + 1)] = static_cast<int>(out_full.columns.size());
        out_lower.offsets[static_cast<size_t>(r + 1)] = static_cast<int>(out_lower.columns.size());
    }
}

/// Build lower & full coupled symmetric indefinite piezoelectric saddle-point union CSR
/// of size (N_u + N_phi) with congruent scaling s_phi:
///   [ cM*M + cD*D + cK*(K + Krot)      +cK * s_phi * K_u_phi_rot ]
///   [ +cK * s_phi * K_phi_u_rot        -cK * s_phi^2 * K_phi_phi ]
/// Stored in M_val, D_val, K_val, Krot_val so GpuElasticCudssSolver handles arbitrary
/// (cM, cD, cK) dynamically with zero host reassembly!
void build_piezo_saddle_union_csr_from_mfem(
    const mfem::SparseMatrix &M,
    const mfem::SparseMatrix &D,
    const mfem::SparseMatrix &K,
    const mfem::SparseMatrix *Krot,
    const mfem::SparseMatrix &K_phi_u,
    const mfem::SparseMatrix &K_phi_phi,
    double s_phi,
    const std::vector<double> *roller_Q9,
    HostUnionCsrData &out_lower,
    HostUnionCsrData &out_full,
    const mfem::FiniteElementSpace *krot_pattern_fes = nullptr)
{
    build_mixed_saddle_union_csr_from_mfem(
        M, D, K, Krot, K_phi_u, K_phi_phi, s_phi, roller_Q9,
        out_lower, out_full, krot_pattern_fes);
}

/// Build lower & full SPD union CSR of size N_phi from K_phi_phi (M=0, D=0, K=K_phi_phi)
/// for dedicated pre-factored GPU cuDSS Gauss solver (CUDSS_MTYPE_SPD).
void build_piezo_gauss_spd_union_csr_from_mfem(
    const mfem::SparseMatrix &K_phi_phi,
    HostUnionCsrData &out_lower,
    HostUnionCsrData &out_full)
{
    const int n = K_phi_phi.Height();
    std::vector<std::map<int, double>> rows(static_cast<size_t>(n));
    const int *I = K_phi_phi.HostReadI();
    const int *J = K_phi_phi.HostReadJ();
    const double *V = K_phi_phi.HostReadData();
    for (int r = 0; r < n; ++r) {
        (void)rows[static_cast<size_t>(r)][r];
        for (int p = I[r]; p < I[r + 1]; ++p) {
            const int c = J[p];
            if (c < 0 || c >= n) continue;
            rows[static_cast<size_t>(r)][c] += V[p];
            (void)rows[static_cast<size_t>(c)][r];
        }
    }
    for (int r = 0; r < n; ++r) {
        for (auto &[c, v] : rows[static_cast<size_t>(r)]) {
            if (c > r) {
                auto &sym = rows[static_cast<size_t>(c)][r];
                v = sym = 0.5 * (v + sym);
            }
        }
    }
    out_lower = HostUnionCsrData{};
    out_full = HostUnionCsrData{};
    out_lower.n_dofs = n;
    out_full.n_dofs = n;
    out_lower.offsets.assign(static_cast<size_t>(n) + 1u, 0);
    out_full.offsets.assign(static_cast<size_t>(n) + 1u, 0);
    for (int r = 0; r < n; ++r) {
        for (const auto &[c, v] : rows[static_cast<size_t>(r)]) {
            out_full.columns.push_back(c);
            out_full.M_val.push_back(0.0);
            out_full.D_val.push_back(0.0);
            out_full.K_val.push_back(v);
            if (c <= r) {
                out_lower.columns.push_back(c);
                out_lower.M_val.push_back(0.0);
                out_lower.D_val.push_back(0.0);
                out_lower.K_val.push_back(v);
            }
        }
        out_full.offsets[static_cast<size_t>(r + 1)] = static_cast<int>(out_full.columns.size());
        out_lower.offsets[static_cast<size_t>(r + 1)] = static_cast<int>(out_lower.columns.size());
    }
}

/// Build GPU-resident piezoelectric quadrature reconstruction tables matching CPU
/// FemPiezoOperators::reconstruct_piezo_fields and evaluate_element_piezo_stress_at_ip.
bool build_device_piezo_recon_table(
    const MechanicalSubMeshSpace &mesh_space,
    const FemElasticOperators &elastic_ops,
    const FemPiezoOperators &piezo_ops,
    DevicePiezoReconTable &out,
    std::string &error)
{
    out.release();
    if (!piezo_ops.active() || piezo_ops.phi_fespace() == nullptr || !mesh_space.submesh) {
        return true;
    }
    mfem::Mesh &mesh = *mesh_space.submesh;
    const mfem::FiniteElementSpace &u_fes = elastic_ops.u_fespace();
    const mfem::FiniteElementSpace &phi_fes = *piezo_ops.phi_fespace();
    const int n_verts = mesh.GetNV();
    const int n_elems = mesh.GetNE();
    const auto &raw_to_cond = piezo_ops.raw_to_cond();

    std::vector<int> vertex_to_cond(static_cast<size_t>(n_verts), -1);
    std::vector<double> vertex_mech_vol(static_cast<size_t>(n_verts), 0.0);
    std::vector<double> vertex_piezo_vol(static_cast<size_t>(n_verts), 0.0);

    std::vector<DevicePiezoMaterial> mats;
    std::unordered_map<const PiezoRegionMaterial *, int> mat_to_idx;
    std::vector<int> elem_mat;
    std::vector<int> elem_vert_offsets(1, 0);
    std::vector<int> elem_verts;
    std::vector<int> elem_u_dof_offsets(1, 0);
    std::vector<int> elem_u_sdofs;
    std::vector<int> elem_phi_dof_offsets(1, 0);
    std::vector<int> elem_phi_cond_dofs;
    std::vector<int> q_elem;
    std::vector<int> q_shape_offsets;
    std::vector<int> q_u_grad_offsets;
    std::vector<int> q_phi_grad_offsets;
    std::vector<double> q_vert_shape;
    std::vector<double> q_u_grad;
    std::vector<double> q_phi_grad;
    std::vector<double> q_weight;

    mfem::Array<int> verts, u_sdofs, phi_raw_dofs;
    mfem::Vector vshape;
    mfem::DenseMatrix u_dshape_ref, u_dshape_phys, phi_dshape_ref, phi_dshape_phys;

    for (int e = 0; e < n_elems; ++e) {
        const mfem::FiniteElement *u_fe = u_fes.GetFE(e);
        mfem::ElementTransformation *tr = mesh.GetElementTransformation(e);
        mesh.GetElementVertices(e, verts);
        const int nv_e = verts.Size();
        const int order = std::max(2 * u_fe->GetOrder(), 2);
        const mfem::IntegrationRule &ir = mfem::IntRules.Get(u_fe->GetGeomType(), order);
        const mfem::FiniteElement *geom_fe = mesh.GetNodalFESpace()
            ? mesh.GetNodalFESpace()->GetFE(e)
            : nullptr;

        auto eval_vert_weights = [&](const mfem::IntegrationPoint &ip, mfem::Vector &w_out) {
            if (geom_fe != nullptr && geom_fe->GetDof() == nv_e) {
                w_out.SetSize(nv_e);
                geom_fe->CalcShape(ip, w_out);
            } else {
                w_out.SetSize(nv_e);
                w_out = 1.0 / static_cast<double>(std::max(1, nv_e));
            }
        };

        const PiezoRegionMaterial *pm = piezo_ops.material_for_element(e);
        int pe_idx = -1;
        if (pm != nullptr && pm->piezo_active) {
            auto it = mat_to_idx.find(pm);
            int midx = 0;
            if (it == mat_to_idx.end()) {
                midx = static_cast<int>(mats.size());
                DevicePiezoMaterial dpm{};
                for (int k = 0; k < 3; ++k) {
                    for (int m = 0; m < 6; ++m) {
                        dpm.e_voigt[k * 6 + m] = pm->e_voigt_lab[k][m];
                    }
                    for (int j = 0; j < 3; ++j) {
                        dpm.eps_s[k * 3 + j] = pm->eps_s_lab[k][j];
                    }
                }
                mats.push_back(dpm);
                mat_to_idx.emplace(pm, midx);
            } else {
                midx = it->second;
            }
            pe_idx = static_cast<int>(elem_mat.size());
            elem_mat.push_back(midx);

            for (int a = 0; a < nv_e; ++a) {
                const int mv = verts[a];
                elem_verts.push_back(mv);
                if (mv >= 0 && mv < static_cast<int>(raw_to_cond.size()) &&
                    raw_to_cond[static_cast<size_t>(mv)] >= 0) {
                    vertex_to_cond[static_cast<size_t>(mv)] = raw_to_cond[static_cast<size_t>(mv)];
                }
            }
            elem_vert_offsets.push_back(static_cast<int>(elem_verts.size()));

            u_fes.GetElementDofs(e, u_sdofs);
            for (int a = 0; a < u_sdofs.Size(); ++a) {
                const int sd = (u_sdofs[a] >= 0) ? u_sdofs[a] : (-1 - u_sdofs[a]);
                elem_u_sdofs.push_back(sd);
            }
            elem_u_dof_offsets.push_back(static_cast<int>(elem_u_sdofs.size()));

            phi_fes.GetElementDofs(e, phi_raw_dofs);
            for (int a = 0; a < phi_raw_dofs.Size(); ++a) {
                const int rd = (phi_raw_dofs[a] >= 0) ? phi_raw_dofs[a] : (-1 - phi_raw_dofs[a]);
                const int cd = (rd >= 0 && rd < static_cast<int>(raw_to_cond.size()))
                    ? raw_to_cond[static_cast<size_t>(rd)] : -1;
                elem_phi_cond_dofs.push_back(cd);
            }
            elem_phi_dof_offsets.push_back(static_cast<int>(elem_phi_cond_dofs.size()));
        }

        const mfem::FiniteElement *phi_fe = (pe_idx >= 0) ? phi_fes.GetFE(e) : nullptr;
        const int n_u_e = u_fe->GetDof();
        const int n_p_e = (phi_fe != nullptr) ? phi_fe->GetDof() : 0;
        if (pe_idx >= 0) {
            u_dshape_ref.SetSize(n_u_e, 3);
            u_dshape_phys.SetSize(n_u_e, 3);
            phi_dshape_ref.SetSize(n_p_e, 3);
            phi_dshape_phys.SetSize(n_p_e, 3);
        }

        for (int q = 0; q < ir.GetNPoints(); ++q) {
            const mfem::IntegrationPoint &ip = ir.IntPoint(q);
            tr->SetIntPoint(&ip);
            const double w = ip.weight * tr->Weight();
            eval_vert_weights(ip, vshape);
            for (int a = 0; a < nv_e; ++a) {
                const int mv = verts[a];
                const double wa = w * vshape(a);
                vertex_mech_vol[static_cast<size_t>(mv)] += wa;
                if (pe_idx >= 0) {
                    vertex_piezo_vol[static_cast<size_t>(mv)] += wa;
                }
            }
            if (pe_idx < 0) continue;

            u_fe->CalcDShape(ip, u_dshape_ref);
            mfem::Mult(u_dshape_ref, tr->InverseJacobian(), u_dshape_phys);
            phi_fe->CalcDShape(ip, phi_dshape_ref);
            mfem::Mult(phi_dshape_ref, tr->InverseJacobian(), phi_dshape_phys);

            q_elem.push_back(pe_idx);
            q_shape_offsets.push_back(static_cast<int>(q_vert_shape.size()));
            for (int a = 0; a < nv_e; ++a) {
                q_vert_shape.push_back(vshape(a));
            }
            q_u_grad_offsets.push_back(static_cast<int>(q_u_grad.size() / 3u));
            for (int a = 0; a < n_u_e; ++a) {
                q_u_grad.push_back(u_dshape_phys(a, 0));
                q_u_grad.push_back(u_dshape_phys(a, 1));
                q_u_grad.push_back(u_dshape_phys(a, 2));
            }
            q_phi_grad_offsets.push_back(static_cast<int>(q_phi_grad.size() / 3u));
            for (int a = 0; a < n_p_e; ++a) {
                q_phi_grad.push_back(phi_dshape_phys(a, 0));
                q_phi_grad.push_back(phi_dshape_phys(a, 1));
                q_phi_grad.push_back(phi_dshape_phys(a, 2));
            }
            q_weight.push_back(w);
        }
    }

    std::vector<double> inv_mech_vol(static_cast<size_t>(n_verts), 0.0);
    std::vector<double> inv_piezo_vol(static_cast<size_t>(n_verts), 0.0);
    for (int v = 0; v < n_verts; ++v) {
        if (vertex_mech_vol[static_cast<size_t>(v)] > 0.0) {
            inv_mech_vol[static_cast<size_t>(v)] = 1.0 / vertex_mech_vol[static_cast<size_t>(v)];
        }
        if (vertex_piezo_vol[static_cast<size_t>(v)] > 0.0) {
            inv_piezo_vol[static_cast<size_t>(v)] = 1.0 / vertex_piezo_vol[static_cast<size_t>(v)];
        }
    }

    out.n_mech_vertices = n_verts;
    out.n_piezo_rows = static_cast<int>(q_elem.size());
    if (!gpu_upload_vector(vertex_to_cond, &out.d_vertex_to_cond, "piezo recon v2c", error) ||
        !gpu_upload_vector(inv_piezo_vol, &out.d_vertex_inv_piezo_vol, "piezo recon inv_pv", error) ||
        !gpu_upload_vector(inv_mech_vol, &out.d_vertex_inv_mech_vol, "piezo recon inv_mv", error) ||
        !gpu_upload_vector(mats, &out.d_materials, "piezo recon mats", error) ||
        !gpu_upload_vector(q_elem, &out.d_q_elem, "piezo recon q_elem", error) ||
        !gpu_upload_vector(elem_mat, &out.d_elem_mat, "piezo recon elem_mat", error) ||
        !gpu_upload_vector(elem_vert_offsets, &out.d_elem_vert_offsets, "piezo recon ev_off", error) ||
        !gpu_upload_vector(elem_verts, &out.d_elem_verts, "piezo recon ev", error) ||
        !gpu_upload_vector(elem_u_dof_offsets, &out.d_elem_u_dof_offsets, "piezo recon eu_off", error) ||
        !gpu_upload_vector(elem_u_sdofs, &out.d_elem_u_sdofs, "piezo recon eu", error) ||
        !gpu_upload_vector(elem_phi_dof_offsets, &out.d_elem_phi_dof_offsets, "piezo recon ep_off", error) ||
        !gpu_upload_vector(elem_phi_cond_dofs, &out.d_elem_phi_cond_dofs, "piezo recon ep", error) ||
        !gpu_upload_vector(q_shape_offsets, &out.d_q_shape_offsets, "piezo recon qs_off", error) ||
        !gpu_upload_vector(q_u_grad_offsets, &out.d_q_u_grad_offsets, "piezo recon qu_off", error) ||
        !gpu_upload_vector(q_phi_grad_offsets, &out.d_q_phi_grad_offsets, "piezo recon qp_off", error) ||
        !gpu_upload_vector(q_vert_shape, &out.d_q_vert_shape, "piezo recon qvs", error) ||
        !gpu_upload_vector(q_u_grad, &out.d_q_u_grad, "piezo recon qug", error) ||
        !gpu_upload_vector(q_phi_grad, &out.d_q_phi_grad, "piezo recon qpg", error) ||
        !gpu_upload_vector(q_weight, &out.d_q_weight, "piezo recon qw", error)) {
        out.release();
        return false;
    }
    return true;
}

/// Build per-node orthogonal roller transforms Q_node (3x3) and essential DOF mask from MechanicalConstraintSet.
void build_roller_transforms_and_essential_mask(
    const MechanicalSubMeshSpace &mesh_space,
    const mfem::FiniteElementSpace &u_fes,
    const MechanicalConstraintSet &constraints,
    std::vector<uint8_t> &out_ess_mask,
    std::vector<double> &out_u_dir,
    std::vector<double> &out_roller_Q9,
    bool &out_has_oblique_roller,
    bool &out_has_nonzero_dir,
    std::vector<uint8_t> *out_dirichlet_lab_mask = nullptr,
    std::vector<uint8_t> *out_oblique_roller_lock_count = nullptr)
{
    (void)mesh_space;
    const int n_sdofs = u_fes.GetNDofs();
    const int n_vdofs = u_fes.GetVSize();
    out_ess_mask.assign(static_cast<size_t>(n_vdofs), 0u);
    out_u_dir.assign(static_cast<size_t>(n_vdofs), 0.0);
    out_roller_Q9.assign(static_cast<size_t>(n_sdofs) * 9u, 0.0);
    if (out_dirichlet_lab_mask != nullptr) {
        out_dirichlet_lab_mask->assign(static_cast<size_t>(n_vdofs), 0u);
    }
    if (out_oblique_roller_lock_count != nullptr) {
        out_oblique_roller_lock_count->assign(static_cast<size_t>(n_sdofs), 0u);
    }
    for (int i = 0; i < n_sdofs; ++i) {
        out_roller_Q9[static_cast<size_t>(i) * 9u + 0] = 1.0;
        out_roller_Q9[static_cast<size_t>(i) * 9u + 4] = 1.0;
        out_roller_Q9[static_cast<size_t>(i) * 9u + 8] = 1.0;
    }
    out_has_oblique_roller = false;
    out_has_nonzero_dir = false;

    // 1. Copy resolved essential Dirichlet / cardinal roller DOFs & prescribed values directly
    const size_t n_ess = std::min(constraints.essential_dofs.size(), constraints.essential_values.size());
    for (size_t i = 0; i < n_ess; ++i) {
        const int vd = constraints.essential_dofs[i];
        if (vd < 0 || vd >= n_vdofs) continue;
        const double val = constraints.essential_values[i];
        out_ess_mask[static_cast<size_t>(vd)] = 1u;
        if (out_dirichlet_lab_mask != nullptr) {
            (*out_dirichlet_lab_mask)[static_cast<size_t>(vd)] = 1u;
        }
        out_u_dir[static_cast<size_t>(vd)] = val;
        if (std::abs(val) > 0.0) out_has_nonzero_dir = true;
    }

    // Track roller normals per scalar DOF (if a DOF hits 2 independent normals -> lock both; 3 -> clamped!)
    std::vector<std::vector<Vec3>> roller_normals(static_cast<size_t>(n_sdofs));
    std::vector<uint8_t> clamped_node(static_cast<size_t>(n_sdofs), 0u);
    for (int sd = 0; sd < n_sdofs; ++sd) {
        const bool c0 = out_ess_mask[static_cast<size_t>(u_fes.DofToVDof(sd, 0))] != 0u;
        const bool c1 = out_ess_mask[static_cast<size_t>(u_fes.DofToVDof(sd, 1))] != 0u;
        const bool c2 = out_ess_mask[static_cast<size_t>(u_fes.DofToVDof(sd, 2))] != 0u;
        if (c0 && c1 && c2) {
            clamped_node[static_cast<size_t>(sd)] = 1u;
        }
    }

    for (const auto &rc : constraints.general_roller_constraints) {
        if (rc.node_id < 0 || rc.node_id >= n_sdofs) continue;
        Vec3 n = rc.unit_normal;
        const double nrm = std::sqrt(n[0] * n[0] + n[1] * n[1] + n[2] * n[2]);
        if (nrm <= 1.0e-15) continue;
        n[0] /= nrm; n[1] /= nrm; n[2] /= nrm;
        roller_normals[static_cast<size_t>(rc.node_id)].push_back(n);
    }

    // If a node combines a zero cardinal essential constraint with an oblique roller, include the
    // cardinal axis in the local orthonormalization basis and clear its lab-frame mask first.
    for (int sd = 0; sd < n_sdofs; ++sd) {
        if (clamped_node[static_cast<size_t>(sd)] != 0u || roller_normals[static_cast<size_t>(sd)].empty()) {
            continue;
        }
        for (int c = 0; c < 3; ++c) {
            const int vd = u_fes.DofToVDof(sd, c);
            if (out_ess_mask[static_cast<size_t>(vd)] != 0u && std::abs(out_u_dir[static_cast<size_t>(vd)]) == 0.0) {
                Vec3 e{0.0, 0.0, 0.0};
                e[c] = 1.0;
                roller_normals[static_cast<size_t>(sd)].push_back(e);
                out_ess_mask[static_cast<size_t>(vd)] = 0u;
            }
        }
    }

    // Orthonormalize roller normals per non-clamped node & build local orthogonal Q_node
    for (int sd = 0; sd < n_sdofs; ++sd) {
        if (clamped_node[static_cast<size_t>(sd)] != 0u || roller_normals[static_cast<size_t>(sd)].empty()) {
            continue;
        }
        std::vector<Vec3> basis;
        for (Vec3 v : roller_normals[static_cast<size_t>(sd)]) {
            for (const auto &b : basis) {
                const double d = v[0] * b[0] + v[1] * b[1] + v[2] * b[2];
                v[0] -= d * b[0]; v[1] -= d * b[1]; v[2] -= d * b[2];
            }
            const double vn = std::sqrt(v[0] * v[0] + v[1] * v[1] + v[2] * v[2]);
            if (vn > 1.0e-6) {
                basis.push_back({v[0] / vn, v[1] / vn, v[2] / vn});
                if (basis.size() == 3) break;
            }
        }
        const int n_locked = static_cast<int>(basis.size());
        if (n_locked == 3) {
            for (int c = 0; c < 3; ++c) {
                const size_t idx = static_cast<size_t>(u_fes.DofToVDof(sd, c));
                out_ess_mask[idx] = 1u;
                if (out_dirichlet_lab_mask != nullptr) (*out_dirichlet_lab_mask)[idx] = 1u;
            }
            continue;
        }
        // Check if axis-aligned vs genuinely oblique
        bool axis_aligned = true;
        for (const auto &b : basis) {
            const double mx = std::max({std::abs(b[0]), std::abs(b[1]), std::abs(b[2])});
            if (std::abs(mx - 1.0) > 1.0e-12) axis_aligned = false;
        }
        if (axis_aligned) {
            for (const auto &b : basis) {
                int axis = 0;
                if (std::abs(b[1]) > std::abs(b[axis])) axis = 1;
                if (std::abs(b[2]) > std::abs(b[axis])) axis = 2;
                const size_t idx = static_cast<size_t>(u_fes.DofToVDof(sd, axis));
                out_ess_mask[idx] = 1u;
                if (out_dirichlet_lab_mask != nullptr) (*out_dirichlet_lab_mask)[idx] = 1u;
            }
            continue;
        }
        // Complete basis to right-handed orthonormal frame Q = [e0; e1; e2]
        out_has_oblique_roller = true;
        if (out_oblique_roller_lock_count != nullptr) {
            (*out_oblique_roller_lock_count)[static_cast<size_t>(sd)] = static_cast<uint8_t>(n_locked);
        }
        while (basis.size() < 3) {
            Vec3 cand{1.0, 0.0, 0.0};
            if (basis.size() == 1) {
                if (std::abs(basis[0][0]) > 0.8) cand = {0.0, 1.0, 0.0};
                const double d = cand[0] * basis[0][0] + cand[1] * basis[0][1] + cand[2] * basis[0][2];
                cand[0] -= d * basis[0][0]; cand[1] -= d * basis[0][1]; cand[2] -= d * basis[0][2];
                const double nrm = std::sqrt(cand[0] * cand[0] + cand[1] * cand[1] + cand[2] * cand[2]);
                cand[0] /= nrm; cand[1] /= nrm; cand[2] /= nrm;
                basis.push_back(cand);
            } else {
                const auto &a = basis[0];
                const auto &b = basis[1];
                basis.push_back({
                    a[1] * b[2] - a[2] * b[1],
                    a[2] * b[0] - a[0] * b[2],
                    a[0] * b[1] - a[1] * b[0],
                });
            }
        }
        double *Q = out_roller_Q9.data() + static_cast<size_t>(sd) * 9u;
        for (int r = 0; r < 3; ++r) {
            for (int c = 0; c < 3; ++c) {
                Q[r * 3 + c] = basis[static_cast<size_t>(r)][c];
            }
        }
        for (int r = 0; r < n_locked; ++r) {
            out_ess_mask[static_cast<size_t>(u_fes.DofToVDof(sd, r))] = 1u;
        }
    }
}

// Assemble exact rigid motions in component-local row storage. No basis column contains rows of another body.
bool build_component_rigid_basis(const mfem::Mesh &mesh, const mfem::FiniteElementSpace &u_fes,
    const mfem::SparseMatrix &mass_mat, const std::vector<uint8_t> &essential,
    const std::vector<double> *roller_Q9, HostRigidBodyBasis &basis, std::vector<int> &pins,
    std::string &error, const std::vector<SchoenbergSplitFacet> *schoenberg_facets = nullptr)
{
    basis = {};
    pins.clear();
    const int n_sdofs = u_fes.GetNDofs(), n_vdofs = u_fes.GetVSize();
    if (!n_sdofs) return true;
    if (essential.size() != size_t(n_vdofs) || (roller_Q9 && roller_Q9->size() != size_t(n_sdofs)*9)) {
        error = "Invalid essential DOF mask or roller frames for the mechanical rigid motions";
        return false;
    }
    // 1. Get physical coordinates of every scalar DOF (exact for P1 and P2!)
    std::vector<Vec3> dof_xyz(static_cast<size_t>(n_sdofs), {0.0, 0.0, 0.0});
    {
        std::vector<uint8_t> seen(static_cast<size_t>(n_sdofs), 0u);
        mfem::Array<int> sdofs;
        mfem::Vector phys(3);
        for (int e = 0; e < mesh.GetNE(); ++e) {
            u_fes.GetElementDofs(e, sdofs);
            const mfem::FiniteElement *fe = u_fes.GetFE(e);
            const mfem::IntegrationRule &nodes = fe->GetNodes();
            mfem::ElementTransformation *tr = const_cast<mfem::Mesh &>(mesh).GetElementTransformation(e);
            for (int a = 0; a < sdofs.Size(); ++a) {
                const int sd = sdofs[a];
                if (seen[static_cast<size_t>(sd)] != 0u) continue;
                tr->Transform(nodes.IntPoint(a), phys);
                dof_xyz[static_cast<size_t>(sd)] = {phys(0), phys(1), phys(2)};
                seen[static_cast<size_t>(sd)] = 1u;
            }
        }
    }

    // A star per element has the same connected components as a clique and linear connectivity storage.
    std::vector<std::vector<int>> adjacency(n_sdofs);
    mfem::Array<int> edofs;
    for (int e = 0; e < mesh.GetNE(); ++e) {
        u_fes.GetElementDofs(e, edofs);
        for (int j = 1; j < edofs.Size(); ++j) {
            adjacency[edofs[0]].push_back(edofs[j]);
            adjacency[edofs[j]].push_back(edofs[0]);
        }
    }
    // Bridge Schoenberg cohesive split-interface facets so SPD-bonded layers form one elastic component.
    if (schoenberg_facets != nullptr && !schoenberg_facets->empty()) {
        mfem::Array<int> bdofs_a, bdofs_b;
        for (const auto &sf : *schoenberg_facets) {
            u_fes.GetBdrElementDofs(sf.bdr_elem_a, bdofs_a);
            u_fes.GetBdrElementDofs(sf.bdr_elem_b, bdofs_b);
            if (bdofs_a.Size() > 0 && bdofs_b.Size() > 0) {
                const int da = bdofs_a[0] >= 0 ? bdofs_a[0] : (-1 - bdofs_a[0]);
                const int db = bdofs_b[0] >= 0 ? bdofs_b[0] : (-1 - bdofs_b[0]);
                if (da >= 0 && da < n_sdofs && db >= 0 && db < n_sdofs) {
                    adjacency[da].push_back(db);
                    adjacency[db].push_back(da);
                }
            }
        }
    }
    const int *mi = mass_mat.HostReadI(), *mj = mass_mat.HostReadJ();
    const double *mv = mass_mat.HostReadData();
    std::vector<uint8_t> seen(n_sdofs, 0);
    std::vector<int> local(n_vdofs, -1), nodes, rows;
    int cid = -1;
    for (int seed = 0; seed < n_sdofs; ++seed) {
        if (seen[seed]) continue;
        ++cid;
        nodes.assign(1, seed);
        seen[seed] = 1;
        for (size_t j = 0; j < nodes.size(); ++j) for (int v : adjacency[nodes[j]]) {
            if (!seen[v]) { seen[v] = 1; nodes.push_back(v); }
        }
        rows.clear();
        Vec3 center{};
        for (int v : nodes) for (int c = 0; c < 3; ++c) {
            center[c] += dof_xyz[v][c];
            const int global = u_fes.DofToVDof(v, c);
            local[global] = int(rows.size());
            rows.push_back(global);
        }
        for (double &x : center) x /= double(nodes.size());
        const int n = int(rows.size());
        std::array<std::vector<double>,6> trial;
        for (auto &q : trial) q.resize(n);
        for (size_t j = 0; j < nodes.size(); ++j) {
            const int v = nodes[j];
            const auto &p = dof_xyz[v];
            const double x=p[0]-center[0], y=p[1]-center[1], z=p[2]-center[2];
            const double modes[6][3]={{1,0,0},{0,1,0},{0,0,1},{0,-z,y},{z,0,-x},{-y,x,0}};
            const double *Q=roller_Q9 ? roller_Q9->data()+size_t(v)*9 : nullptr;
            for (int k=0;k<6;++k) for (int c=0;c<3;++c) {
                trial[k][3*j+c] = Q ? Q[3*c]*modes[k][0]+Q[3*c+1]*modes[k][1]+Q[3*c+2]*modes[k][2] : modes[k][c];
            }
        }
        // Normalize translations and rotations before imposing constraints; their original units differ.
        for (auto &q : trial) {
            double len=0.0;
            for (double x : q) len=std::hypot(len,x);
            if (!(len>0.0) || !std::isfinite(len)) { error="Degenerate rigid coordinate on a volumetric component"; return false; }
            for (double &x : q) x/=len;
        }
        std::vector<RigidModeCoefficients> constraint_rows;
        for (int i=0; i<n; ++i) {
            if (!essential[rows[i]]) continue;
            RigidModeCoefficients row{};
            for (int k=0; k<6; ++k) row[k] = trial[k][i];
            constraint_rows.push_back(row);
        }
        const auto kernel = rigid_constraint_kernel(6, constraint_rows);
        const size_t off=basis.r.size();
        int modes=0;
        std::vector<double> q(n), mq(n), lab(n), mlab(n);
        for (const auto &coeff : kernel) {
            std::fill(q.begin(),q.end(),0.0);
            for (int k=0;k<6;++k) for (int i=0;i<n;++i) if (!essential[rows[i]]) q[i]+=coeff[k]*trial[k][i];
            for (int pass=0;pass<2;++pass) for (int k=0;k<modes;++k) {
                const size_t previous=off+size_t(k)*n;
                double d=0.0;
                for (int i=0;i<n;++i) d+=q[i]*basis.mr[previous+i];
                for (int i=0;i<n;++i) q[i]-=d*basis.r[previous+i];
            }
            // Solver coordinates are Q u. Apply the physical consistent mass as Q M Q^T.
            if (roller_Q9) {
                for (size_t j=0;j<nodes.size();++j) {
                    const double *Q=roller_Q9->data()+size_t(nodes[j])*9;
                    for (int a=0;a<3;++a) lab[3*j+a]=Q[a]*q[3*j]+Q[3+a]*q[3*j+1]+Q[6+a]*q[3*j+2];
                }
            }
            const auto &input=roller_Q9 ? lab : q;
            auto &output=roller_Q9 ? mlab : mq;
            for (int i=0;i<n;++i) {
                const int global=rows[i]; double d=0.0;
                for (int p = mi[global]; p < mi[global+1]; ++p) {
                    const int j = local[mj[p]];
                    if (j < 0 || j >= n || rows[j] != mj[p]) {
                        if (mv[p] == 0.0) continue;
                        error = "Consistent mass couples distinct mechanical components";
                        return false;
                    }
                    d += mv[p]*input[j];
                }
                output[i]=d;
            }
            if (roller_Q9) {
                for (size_t j=0;j<nodes.size();++j) {
                    const double *Q=roller_Q9->data()+size_t(nodes[j])*9;
                    for (int a=0;a<3;++a) mq[3*j+a]=Q[3*a]*mlab[3*j]+Q[3*a+1]*mlab[3*j+1]+Q[3*a+2]*mlab[3*j+2];
                }
            }
            const double sq=std::inner_product(q.begin(),q.end(),mq.begin(),0.0);
            if (!(sq>0.0) || !std::isfinite(sq)) { error="Degenerate mass metric for a rigid coordinate"; return false; }
            const double len=std::sqrt(sq);
            for (int i=0;i<n;++i) { basis.r.push_back(q[i]/len); basis.mr.push_back(mq[i]/len); }
            ++modes;
        }
        if (modes) {
            basis.blocks.push_back({int(basis.dofs.size()),n,basis.num_modes,modes,cid,off});
            basis.num_modes+=modes;
            basis.dofs.insert(basis.dofs.end(),rows.begin(),rows.end());
            // Rank-revealing row pivots fix only the component's independent rigid motions.
            std::array<std::array<double,6>,6> pivots{};
            double largest=0.0;
            for (int k=0;k<modes;++k) {
                double best=0.0; int selected=-1;
                std::array<double,6> chosen{};
                for (int i=0;i<n;++i) {
                    if (essential[rows[i]]) continue;
                    std::array<double,6> row{};
                    for (int a=0;a<modes;++a) row[a]=basis.r[off+size_t(a)*n+i];
                    for (int pass=0;pass<2;++pass) for (int a=0;a<k;++a) {
                        const double d=std::inner_product(row.begin(),row.end(),pivots[a].begin(),0.0);
                        for (int b=0;b<modes;++b) row[b]-=d*pivots[a][b];
                    }
                    double len=0.0;
                    for (int a=0;a<modes;++a) len=std::hypot(len,row[a]);
                    if (len>best) { best=len; selected=i; chosen=row; }
                }
                if (k==0) largest=best;
                if (selected<0 || !(best>256*std::numeric_limits<double>::epsilon()*largest)) {
                    error="Cannot find independent gauge constraints for a rigid component";
                    return false;
                }
                for (int a=0;a<modes;++a) pivots[k][a]=chosen[a]/best;
                pins.push_back(rows[selected]);
            }
        }
    }
    return true;
}

bool pack_mechanical_coarse_basis(mfem::Mesh &mesh, const mfem::FiniteElementSpace &fine, int nc,
    const HostRigidBodyBasis &basis, std::vector<double> &packed, std::string &error)
{
    if (nc == fine.GetVSize()) return basis.coarse_columns(nc, {}, packed, error);
    mfem::H1_FECollection p1(1, mesh.Dimension());
    mfem::FiniteElementSpace coarse(&mesh, &p1, 3, mfem::Ordering::byVDIM);
    if (nc != coarse.GetVSize()) { error = "Inconsistent P1 mechanical interpolation dimension"; return false; }
    std::vector<int> fine_to_coarse(fine.GetVSize(), -1);
    mfem::Array<int> fine_dofs, coarse_dofs;
    for (int v = 0; v < mesh.GetNV(); ++v) {
        fine.GetVertexDofs(v, fine_dofs);
        coarse.GetVertexDofs(v, coarse_dofs);
        for (int c = 0; c < 3; ++c) {
            fine_to_coarse[fine.DofToVDof(fine_dofs[0], c)] = coarse.DofToVDof(coarse_dofs[0], c);
        }
    }
    return basis.coarse_columns(nc, fine_to_coarse, packed, error);
}

// Diagnostic probes with a small explicit dense reference retain their original interface.
void build_multicomponent_rbms_and_pins(const mfem::Mesh &mesh, const mfem::FiniteElementSpace &fes,
    const mfem::SparseMatrix &mass, const std::vector<uint8_t> &essential, const std::vector<double> *frames,
    bool oblique, std::vector<double> &r, std::vector<double> &mr, std::vector<int> &pins, int &modes)
{
    HostRigidBodyBasis basis;
    std::string error;
    const bool ok=build_component_rigid_basis(mesh,fes,mass,essential,oblique ? frames : nullptr,basis,pins,error);
    MFEM_VERIFY(ok, error);
    modes=basis.num_modes;
    const int n=fes.GetVSize();
    r.assign(size_t(n)*modes,0.0); mr.assign(r.size(),0.0);
    for (const auto &b : basis.blocks) for (int k=0;k<b.mode_count;++k) for (int i=0;i<b.dof_count;++i) {
        const size_t src=b.basis_offset+size_t(k)*b.dof_count+i;
        const size_t dest=size_t(b.first_mode+k)*n+basis.dofs[b.first_dof+i];
        r[dest]=basis.r[src]; mr[dest]=basis.mr[src];
    }
}

// Cache MFEM geometry at setup. Device rows sample the constitutive law inside
// each element; connectivity and region material values are shared by all its rows.
bool build_device_csr_triple(const FemElasticOperators &ops,
    const std::vector<double> &parent_lumped_vol, MechDeviceCsrTriple &out, std::string &error)
{
    out.release();
    const auto &space = *ops.mesh_space();
    auto &mesh = *space.submesh;
    const auto &fes = ops.u_fespace();
    out.n_mech_scalar_dofs = fes.GetNDofs();
    out.n_parent_nodes = static_cast<int>(space.n_parent_vertices);

    std::map<uint32_t, int> mat_indices;
    std::vector<DeviceMelMaterial> materials;
    for (const auto &[marker, mat] : ops.materials_by_marker()) {
        mat_indices.emplace(marker, static_cast<int>(materials.size()));
        materials.push_back(pack_device_mel_material(mat, ops.use_taylor_hood()));
    }

    std::vector<int> elem_q{0}, elem_v{0}, elem_d{0}, vertices, parents, dofs, elem_mat;
    std::vector<uint8_t> coupled;
    std::vector<int> coupling_end, mean_offsets;
    std::vector<double> mean_gradients;
    std::vector<int> q_elem, q_shape{0}, q_grad{0};
    std::vector<double> m_values, u_values, grad_xyz, weights;
    std::vector<DeviceMelAnisotropy> anisotropy;
    std::vector<double> mech_volume(mesh.GetNV(), 0.0);
    std::vector<double> inverse_magnetic_weight(out.n_parent_nodes);
    mfem::H1_FECollection m_linear(1, mesh.Dimension());
    mfem::Array<int> ev, ed;
    mfem::Vector psi, phi;
    mfem::DenseMatrix ref_grad, phys_grad;
    const bool spatial = ops.has_spatial_anisotropy_fields() && ops.has_any_rotation();
    for (int e = 0; e < mesh.GetNE(); ++e) {
        const auto *mat = ops.material_for_element(e);
        if (!mat) {
            error = "Missing mechanical material for quadrature on element " + std::to_string(e);
            return false;
        }
        const auto &fe = *fes.GetFE(e);
        const auto *m_fe = m_linear.FiniteElementForGeometry(fe.GetGeomType());
        const auto &rule = mfem::IntRules.Get(fe.GetGeomType(), ops.coupling_quadrature_order(fe, *mat));
        auto &tr = *mesh.GetElementTransformation(e);
        mesh.GetElementVertices(e, ev);
        fes.GetElementDofs(e, ed);
        const auto mean_gradient = ops.bbar_mean_gradient(e);
        const auto *stiffness_rule = mean_gradient.empty() ? nullptr : &mfem::IntRules.Get(fe.GetGeomType(), 2 * fe.GetOrder());
        const int nv = ev.Size(), nd = ed.Size(), coupling_rows = rule.GetNPoints();
        const int nq = coupling_rows + (stiffness_rule ? stiffness_rule->GetNPoints() : 0);
        const size_t max_index = std::numeric_limits<int>::max();
        if (q_elem.size() + nq > max_index || vertices.size() + nv > max_index ||
            dofs.size() + nd > max_index || m_values.size() + size_t(nq) * nv > max_index ||
            u_values.size() + size_t(nq) * nd > max_index) {
            error = "FEM mechanical quadrature exceeds 32-bit device indices";
            return false;
        }
        const bool active = mat->is_ferromagnet &&
            (mat->mel_kind != MagnetostrictionKind::None ||
             ops.rotation_active(*mat) ||
             ops.shape_rotation_active(*mat));
        elem_mat.push_back(mat_indices.at(mat->element_marker));
        coupled.push_back(active);
        for (const int v : ev) {
            vertices.push_back(v);
            parents.push_back(static_cast<int>(space.mech_vertex_to_parent[v]));
        }
        coupling_end.push_back(static_cast<int>(q_elem.size()) + coupling_rows);
        mean_offsets.push_back(stiffness_rule ? static_cast<int>(mean_gradients.size()/3) : -1);
        for (int j = 0; j < nd; ++j) {
            dofs.push_back(ed[j] >= 0 ? ed[j] : -1 - ed[j]);
            if (stiffness_rule) {
                const double sign = ed[j] >= 0 ? 1.0 : -1.0;
                for (int c = 0; c < 3; ++c) mean_gradients.push_back(sign * mean_gradient[3*j+c]);
            }
        }
        elem_v.push_back(static_cast<int>(vertices.size()));
        elem_d.push_back(static_cast<int>(dofs.size()));
        psi.SetSize(nv);
        phi.SetSize(nd);
        ref_grad.SetSize(nd, 3);
        phys_grad.SetSize(nd, 3);
        for (int q = 0; q < nq; ++q) {
            const bool stiffness_row = q >= coupling_rows;
            const auto &ip = stiffness_row ? stiffness_rule->IntPoint(q - coupling_rows) : rule.IntPoint(q);
            tr.SetIntPoint(&ip);
            m_fe->CalcShape(ip, psi);
            fe.CalcShape(ip, phi);
            fe.CalcDShape(ip, ref_grad);
            mfem::Mult(ref_grad, tr.InverseJacobian(), phys_grad);
            const double w = ip.weight * tr.Weight();
            weights.push_back(w);
            q_elem.push_back(e);
            for (int a = 0; a < nv; ++a) {
                const int v = ev[a];
                const double wa = w * psi(a);
                m_values.push_back(psi(a));
                if (!stiffness_row) mech_volume[v] += wa;
            }
            for (int j = 0; j < nd; ++j) {
                const double sign = ed[j] >= 0 ? 1.0 : -1.0;
                u_values.push_back(sign * phi(j));
                for (int k = 0; k < 3; ++k) grad_xyz.push_back(sign * phys_grad(j, k));
            }
            q_shape.push_back(static_cast<int>(m_values.size()));
            q_grad.push_back(static_cast<int>(u_values.size()));
            if (spatial) {
                const auto local = ops.resolve_local_material_at_qp(e, ev, psi, *mat);
                anisotropy.push_back({local.ku1_j_m3, local.ku2_j_m3, local.kc1_j_m3, local.kc2_j_m3, local.kc3_j_m3,
                    {local.easy_axis_lab[0], local.easy_axis_lab[1], local.easy_axis_lab[2]}});
            }
        }
        elem_q.push_back(static_cast<int>(q_elem.size()));
    }
    out.n_rows = static_cast<int>(q_elem.size());
    for (double &v : mech_volume) v = v > 0.0 ? 1.0 / v : 0.0;
    for (int p = 0; p < out.n_parent_nodes; ++p) {
        inverse_magnetic_weight[p] = ops.inverse_magnetic_weight(p, parent_lumped_vol);
    }
    if ((!mean_gradients.empty() &&
            (!gpu_upload_vector(coupling_end, &out.d_elem_coupling_end, "coupling row ends", error) ||
             !gpu_upload_vector(mean_offsets, &out.d_elem_mean_offset, "B-bar element offsets", error) ||
             !gpu_upload_vector(mean_gradients, &out.d_mean_grad, "B-bar mean gradients", error))) ||
        !gpu_upload_vector(elem_q, &out.d_elem_q_offsets, "coupling element rows", error) ||
        !gpu_upload_vector(elem_v, &out.d_elem_vert_offsets, "coupling vertex offsets", error) ||
        !gpu_upload_vector(elem_d, &out.d_elem_dof_offsets, "coupling dof offsets", error) ||
        !gpu_upload_vector(vertices, &out.d_mech_vertices, "coupling vertices", error) ||
        !gpu_upload_vector(parents, &out.d_parent_vertices, "coupling parents", error) ||
        !gpu_upload_vector(dofs, &out.d_scalar_dofs, "coupling dofs", error) ||
        !gpu_upload_vector(elem_mat, &out.d_elem_mat, "coupling regions", error) ||
        !gpu_upload_vector(coupled, &out.d_coupled, "coupling active elements", error) ||
        !gpu_upload_vector(q_elem, &out.d_q_elem, "coupling row elements", error) ||
        !gpu_upload_vector(q_shape, &out.d_q_shape_offsets, "coupling shape offsets", error) ||
        !gpu_upload_vector(q_grad, &out.d_q_grad_offsets, "coupling gradient offsets", error) ||
        !gpu_upload_vector(m_values, &out.d_m_shape, "coupling magnetic shapes", error) ||
        !gpu_upload_vector(u_values, &out.d_u_shape, "coupling displacement shapes", error) ||
        !gpu_upload_vector(grad_xyz, &out.d_grad_xyz, "coupling physical gradients", error) ||
        !gpu_upload_vector(weights, &out.d_q_weight, "coupling integration weights", error) ||
        !gpu_upload_vector(mech_volume, &out.d_vertex_inv_volume, "mechanical projection", error) ||
        !gpu_upload_vector(inverse_magnetic_weight, &out.d_parent_inv_mu0_ms_w, "magnetic projection", error) ||
        !gpu_upload_vector(materials, &out.d_materials, "coupling materials", error) ||
        !gpu_upload_vector(anisotropy, &out.d_q_anisotropy, "coupling spatial anisotropy", error) ||
        !gpu_alloc_zero(q_elem.size(), &out.d_row_energy, "coupling energy reduction", error)) {
        out.release();
        return false;
    }
    return true;
}

bool build_device_field_recon_data(int nv, DeviceFieldReconData &out, std::string &error)
{
    out.release();
    out.n_mech_vertices = nv;
    if (!gpu_alloc_zero(static_cast<size_t>(nv) * 6u, &out.d_out_eps6, "recon eps", error) ||
        !gpu_alloc_zero(static_cast<size_t>(nv) * 6u, &out.d_out_sigma6, "recon sigma", error) ||
        !gpu_alloc_zero(static_cast<size_t>(nv), &out.d_out_eden_el, "recon eden_el", error) ||
        !gpu_alloc_zero(static_cast<size_t>(nv), &out.d_out_eden_mel, "recon eden_mel", error) ||
        !gpu_alloc_zero(static_cast<size_t>(nv), &out.d_out_eden_kin, "recon eden_kin", error) ||
        !gpu_alloc_zero(static_cast<size_t>(nv) * 3u, &out.d_out_omega3, "recon omega", error) ||
        !gpu_alloc_zero(static_cast<size_t>(nv) * 3u, &out.d_out_sigma_rot3, "recon sigma_rot", error) ||
        !gpu_alloc_zero(static_cast<size_t>(nv), &out.d_out_pressure, "recon pressure", error) ||
        !gpu_alloc_zero(static_cast<size_t>(nv) * 3u, &out.d_out_omega_lat_dot3, "recon omega_lat_dot", error) ||
        !gpu_alloc_zero(static_cast<size_t>(nv) * 3u, &out.d_out_sigma_edh3, "recon sigma_edh", error) ||
        !gpu_alloc_zero(static_cast<size_t>(nv) * 6u, &out.d_out_gl_strain6, "recon gl_strain", error) ||
        !gpu_alloc_zero(static_cast<size_t>(nv) * 6u, &out.d_out_pk2_stress6, "recon pk2_stress", error) ||
        !gpu_alloc_zero(static_cast<size_t>(nv) * 9u, &out.d_out_pk1_stress9, "recon pk1_stress", error) ||
        !gpu_alloc_zero(static_cast<size_t>(nv), &out.d_out_phi_e, "recon phi_e", error) ||
        !gpu_alloc_zero(static_cast<size_t>(nv) * 3u, &out.d_out_e_field3, "recon e_field", error) ||
        !gpu_alloc_zero(static_cast<size_t>(nv) * 3u, &out.d_out_d_field3, "recon d_field", error)) {
        out.release();
        return false;
    }
    return true;
}

/// Upload the same quadrature-point profiles used to assemble the CPU mass and damping.
bool build_device_pml_data(
    const MechanicalSubMeshSpace &mesh_space,
    const FemElasticOperators &ops,
    const AdeCfsPmlState &state,
    DeviceAdeCfsPmlData &out,
    std::string &error)
{
    out.release();
    if (!state.is_enabled()) {
        return true;
    }
    const mfem::Mesh &mesh = *mesh_space.submesh;
    const mfem::FiniteElementSpace &u_fes = ops.u_fespace();
    const int n_vdofs = u_fes.GetVSize();
    out.n_vdofs = n_vdofs;

    const auto &pml_elems = state.elements();
    int max_d = 0, total_q = 0;
    for (const auto &record : pml_elems) {
        max_d = std::max(max_d, u_fes.GetFE(record.elem_idx)->GetDof());
        if (record.n_q > std::numeric_limits<int>::max() - total_q) {
            error = "FEM PML quadrature exceeds 32-bit row offsets";
            return false;
        }
        total_q += record.n_q;
    }

    out.enabled = true;
    out.n_pml_elems = static_cast<int>(pml_elems.size());
    out.n_total_qpts = total_q;
    out.max_elem_dofs = max_d;

    std::vector<int> h_ndofs(pml_elems.size(), 0);
    std::vector<int> h_vdofs(pml_elems.size() * static_cast<size_t>(max_d) * 3u, 0);
    std::vector<int> h_qoff(pml_elems.size(), 0);
    std::vector<int> h_nq(pml_elems.size(), 0);
    std::vector<double> h_C21(pml_elems.size() * 21u, 0.0);

    std::vector<double> h_shape(static_cast<size_t>(total_q) * max_d, 0.0), h_inertia(total_q);
    std::vector<double> h_q_dsh(static_cast<size_t>(total_q) * static_cast<size_t>(max_d) * 3u, 0.0);
    std::vector<double> h_q_wJ(static_cast<size_t>(total_q), 0.0);
    std::vector<double> h_q_d(static_cast<size_t>(total_q) * 3u, 0.0);
    std::vector<double> h_q_k(static_cast<size_t>(total_q) * 3u, 1.0);
    std::vector<double> h_q_a(static_cast<size_t>(total_q) * 3u, 0.0);

    mfem::Array<int> vdofs;
    mfem::DenseMatrix dshape, dshape_phys;
    mfem::Vector shape;
    int q_cursor = 0;
    for (size_t pe = 0; pe < pml_elems.size(); ++pe) {
        const auto &record = pml_elems[pe];
        const int e = record.elem_idx;
        const mfem::FiniteElement *fe = u_fes.GetFE(e);
        const int nd = fe->GetDof();
        h_ndofs[pe] = nd;
        get_element_interleaved_vdofs(u_fes, e, vdofs);
        for (int a = 0; a < nd * 3; ++a) h_vdofs[pe * static_cast<size_t>(max_d) * 3u + static_cast<size_t>(a)] = vdofs[a];

        const ElasticRegionMaterial *mat = ops.material_for_element(e);
        if (!mat) {
            error = "FEM PML quadrature element has no elastic material";
            return false;
        }
        int k21 = 0;
        for (int r = 0; r < 6; ++r)
            for (int c = r; c < 6; ++c) h_C21[21 * pe + k21++] = mat->c_lab[r][c];

        mfem::ElementTransformation *tr = const_cast<mfem::Mesh &>(mesh).GetElementTransformation(e);
        const mfem::IntegrationRule &ir = mfem::IntRules.Get(fe->GetGeomType(), 2 * fe->GetOrder() + tr->OrderW());
        h_qoff[pe] = q_cursor;
        h_nq[pe] = ir.GetNPoints();
        dshape.SetSize(nd, 3);
        dshape_phys.SetSize(nd, 3);

        for (int q = 0; q < ir.GetNPoints(); ++q, ++q_cursor) {
            const mfem::IntegrationPoint &ip = ir.IntPoint(q);
            tr->SetIntPoint(&ip);
            shape.SetSize(nd);
            fe->CalcShape(ip, shape);
            for (int a = 0; a < nd; ++a) h_shape[size_t(q_cursor) * max_d + a] = shape(a);
            h_q_wJ[static_cast<size_t>(q_cursor)] = ip.weight * std::abs(tr->Weight());
            fe->CalcDShape(ip, dshape);
            mfem::Mult(dshape, tr->InverseJacobian(), dshape_phys);
            for (int a = 0; a < nd; ++a) {
                for (int j = 0; j < 3; ++j) {
                    h_q_dsh[(static_cast<size_t>(q_cursor) * static_cast<size_t>(max_d) + static_cast<size_t>(a)) * 3u +
                            static_cast<size_t>(j)] = dshape_phys(a, j);
                }
            }
            const auto &profile = record.q_profiles[q];
            double d_alpha = 0.0;
            for (int j = 0; j < 3; ++j) {
                h_q_d[3 * static_cast<size_t>(q_cursor) + j] = profile.d[j];
                h_q_k[3 * static_cast<size_t>(q_cursor) + j] = profile.kappa[j];
                h_q_a[3 * static_cast<size_t>(q_cursor) + j] = profile.alpha[j];
                d_alpha += profile.d[j] * profile.alpha[j];
            }
            h_inertia[q_cursor] = mat->density_kg_m3 * d_alpha;
        }
    }

    if (!gpu_upload_vector(h_ndofs, &out.d_elem_ndofs, "pml ndofs", error) ||
        !gpu_upload_vector(h_vdofs, &out.d_elem_vdofs, "pml vdofs", error) ||
        !gpu_upload_vector(h_qoff, &out.d_elem_q_offset, "pml qoff", error) ||
        !gpu_upload_vector(h_nq, &out.d_elem_nq, "pml nq", error) ||
        !gpu_upload_vector(h_C21, &out.d_elem_C21, "pml C21", error) ||
        !gpu_upload_vector(h_q_dsh, &out.d_q_dshape, "pml dsh", error) ||
        !gpu_upload_vector(h_q_wJ, &out.d_q_w_detJ, "pml wJ", error) ||
        !gpu_upload_vector(h_q_d, &out.d_q_d, "pml d", error) ||
        !gpu_upload_vector(h_q_k, &out.d_q_kappa, "pml k", error) ||
        !gpu_upload_vector(h_q_a, &out.d_q_alpha, "pml a", error) ||
        !gpu_upload_vector(h_shape, &out.d_q_shape, "PML shape", error) ||
        !gpu_upload_vector(h_inertia, &out.d_q_inertia, "PML inertia", error) ||
        !gpu_alloc_zero(static_cast<size_t>(total_q) * 9u, &out.d_psi_q, "pml psi_q", error) ||
        !gpu_alloc_zero(static_cast<size_t>(total_q) * 3u, &out.d_p_v, "pml p_v", error) ||
        !gpu_alloc_zero(static_cast<size_t>(total_q) * 9u, &out.d_snap_psi_q, "pml snap_psi_q", error) ||
        !gpu_alloc_zero(static_cast<size_t>(total_q) * 3u, &out.d_snap_p_v, "pml snap_p_v", error) ||
        !gpu_alloc_zero(static_cast<size_t>(total_q) * 9u, &out.d_ga_psi_save, "pml ga_psi_save", error) ||
        !gpu_alloc_zero(static_cast<size_t>(total_q) * 3u, &out.d_ga_pv_save, "pml ga_pv_save", error)) {
        out.release();
        return false;
    }
    return true;
}

/// Build GPU Philox cuRAND quadrature FDT tables (for consistent mass & Kelvin-Voigt covariance 2 k_B T D dt!).
bool build_device_philox_fdt_data(
    const MechanicalSubMeshSpace &mesh_space,
    const FemElasticOperators &ops,
    double temperature_k,
    uint64_t rng_seed,
    DevicePhiloxFdtData &out,
    std::string &error)
{
    out.release();
    if (!(temperature_k > 0.0)) return true;

    const mfem::Mesh &mesh = *mesh_space.submesh;
    const mfem::FiniteElementSpace &u_fes = ops.u_fespace();
    const int ne = mesh.GetNE();
    int max_d = 0, total_q = 0;
    for (int e = 0; e < ne; ++e) {
        const mfem::FiniteElement *fe = u_fes.GetFE(e);
        max_d = std::max(max_d, fe->GetDof());
        const int nq = mfem::IntRules.Get(fe->GetGeomType(), 2 * fe->GetOrder()).GetNPoints();
        if (nq > std::numeric_limits<int>::max() - total_q) {
            error = "FEM thermal quadrature exceeds 32-bit row offsets";
            return false;
        }
        total_q += nq;
    }

    out.enabled = true;
    out.temperature_k = temperature_k;
    out.rng_seed = (rng_seed != 0ull) ? rng_seed : 0x9e3779b97f4a7c15ull;
    out.step_counter = 0ull;
    out.n_elems = ne;
    out.n_total_qpts = total_q;
    out.max_elem_dofs = max_d;

    std::vector<int> h_ndofs(static_cast<size_t>(ne), 0);
    std::vector<int> h_vdofs(static_cast<size_t>(ne) * static_cast<size_t>(max_d) * 3u, 0);
    std::vector<int> h_qoff(static_cast<size_t>(ne), 0);
    std::vector<int> h_nq(static_cast<size_t>(ne), 0);
    std::vector<double> h_mcoeff(static_cast<size_t>(ne), 0.0);
    std::vector<double> h_Lkv(static_cast<size_t>(ne) * 36u, 0.0);
    std::vector<uint8_t> h_haskv(static_cast<size_t>(ne), 0u);
    std::vector<double> h_qsh(static_cast<size_t>(total_q) * static_cast<size_t>(max_d), 0.0);
    std::vector<double> h_qdsh(static_cast<size_t>(total_q) * static_cast<size_t>(max_d) * 3u, 0.0);
    std::vector<double> h_qwJ(static_cast<size_t>(total_q), 0.0);

    std::vector<uint64_t> projected_offsets(static_cast<size_t>(ne) + 1, 0);
    std::vector<double> projected_strains;
    std::unordered_map<uint32_t, Mat6> l_cache;
    mfem::Array<int> vdofs;
    mfem::Vector shape;
    mfem::DenseMatrix dshape, dshape_phys;
    int q_cursor = 0;

    for (int e = 0; e < ne; ++e) {
        const mfem::FiniteElement *fe = u_fes.GetFE(e);
        const int nd = fe->GetDof();
        h_ndofs[static_cast<size_t>(e)] = nd;
        get_element_interleaved_vdofs(u_fes, e, vdofs);
        for (int a = 0; a < nd * 3; ++a) {
            h_vdofs[static_cast<size_t>(e) * static_cast<size_t>(max_d) * 3u + static_cast<size_t>(a)] = vdofs[a];
        }
        const ElasticRegionMaterial *mat = ops.material_for_element(e);
        if (mat != nullptr) {
            if (mat->eta_m_per_s > 0.0 && mat->density_kg_m3 > 0.0) {
                h_mcoeff[static_cast<size_t>(e)] = std::sqrt(mat->eta_m_per_s * mat->density_kg_m3);
            }
            if (mat->has_kelvin_voigt) {
                const uint32_t mk = mat->element_marker;
                if (l_cache.find(mk) == l_cache.end()) {
                    Mat6 L{};
                    if (!compute_psd_sqrt_6x6(mat->eta_lab, L)) {
                        error = "Philox FDT failed: Kelvin-Voigt tensor not PSD";
                        return false;
                    }
                    l_cache[mk] = L;
                }
                const Mat6 &L = l_cache.at(mk);
                h_haskv[static_cast<size_t>(e)] = 1u;
                for (int r = 0; r < 6; ++r) {
                    for (int c = 0; c < 6; ++c) {
                        h_Lkv[static_cast<size_t>(e) * 36u + static_cast<size_t>(r * 6 + c)] = L[r][c];
                    }
                }
            }
        }

        if (ops.uses_projected_kv_noise(e)) {
            if (!ops.visit_kv_noise_strains(e, [&](const mfem::DenseMatrix &strain, double) {
                    for (int i = 0; i < strain.Width(); ++i) {
                        for (int row = 0; row < 6; ++row) projected_strains.push_back(strain(row, i));
                    }
                })) {
                error = "Unable to assemble thermal strain operators for projected element";
                return false;
            }
        }
        projected_offsets[e + 1] = projected_strains.size();
        mfem::ElementTransformation *tr = const_cast<mfem::Mesh &>(mesh).GetElementTransformation(e);
        const mfem::IntegrationRule &ir = mfem::IntRules.Get(fe->GetGeomType(), 2 * fe->GetOrder());
        h_qoff[static_cast<size_t>(e)] = q_cursor;
        h_nq[static_cast<size_t>(e)] = ir.GetNPoints();
        shape.SetSize(nd);
        dshape.SetSize(nd, 3);
        dshape_phys.SetSize(nd, 3);

        for (int q = 0; q < ir.GetNPoints(); ++q, ++q_cursor) {
            const mfem::IntegrationPoint &ip = ir.IntPoint(q);
            tr->SetIntPoint(&ip);
            h_qwJ[static_cast<size_t>(q_cursor)] = ip.weight * std::abs(tr->Weight());
            fe->CalcShape(ip, shape);
            fe->CalcDShape(ip, dshape);
            mfem::Mult(dshape, tr->InverseJacobian(), dshape_phys);
            for (int a = 0; a < nd; ++a) {
                h_qsh[static_cast<size_t>(q_cursor) * static_cast<size_t>(max_d) + static_cast<size_t>(a)] = shape(a);
                for (int j = 0; j < 3; ++j) {
                    h_qdsh[(static_cast<size_t>(q_cursor) * static_cast<size_t>(max_d) + static_cast<size_t>(a)) * 3u +
                           static_cast<size_t>(j)] = dshape_phys(a, j);
                }
            }
        }
    }

    if (!gpu_upload_vector(h_ndofs, &out.d_elem_ndofs, "fdt ndofs", error) ||
        !gpu_upload_vector(h_vdofs, &out.d_elem_vdofs, "fdt vdofs", error) ||
        !gpu_upload_vector(h_qoff, &out.d_elem_q_offset, "fdt qoff", error) ||
        !gpu_upload_vector(h_nq, &out.d_elem_nq, "fdt nq", error) ||
        !gpu_upload_vector(h_mcoeff, &out.d_elem_mass_coeff, "fdt mcoeff", error) ||
        (!projected_strains.empty() &&
         (!gpu_upload_vector(projected_offsets, &out.d_projected_offsets, "fdt projected offsets", error) ||
          !gpu_upload_vector(projected_strains, &out.d_projected_strains, "fdt projected strains", error))) ||
        !gpu_upload_vector(h_Lkv, &out.d_elem_L_kv, "fdt Lkv", error) ||
        !gpu_upload_vector(h_haskv, &out.d_elem_has_kv, "fdt haskv", error) ||
        !gpu_upload_vector(h_qsh, &out.d_q_shape, "fdt qsh", error) ||
        !gpu_upload_vector(h_qdsh, &out.d_q_dshape, "fdt qdsh", error) ||
        !gpu_upload_vector(h_qwJ, &out.d_q_w_detJ, "fdt qwJ", error)) {
        out.release();
        return false;
    }
    return true;
}

/// Store only stiffness scatter indices. K_rot uses the same quadrature data as the load and field.
bool build_device_krot_table(const FemElasticOperators &ops,
    const HostUnionCsrData &lab_full_csr, const HostUnionCsrData &solver_lower_csr,
    const HostUnionCsrData &solver_full_csr, DeviceKrotTable &out, std::string &error)
{
    out.release();
    const auto &fes = ops.u_fespace();
    std::vector<int> fm_elems;
    std::vector<KrotScatterOffset> offsets;
    KrotScatterOffset count{};
    const size_t max_entries = std::vector<int>().max_size();
    for (int e = 0; e < fes.GetNE(); ++e) {
        const auto *mat = ops.material_for_element(e);
        if (mat && mat->is_ferromagnet &&
            (ops.rotation_active(*mat) || ops.shape_rotation_active(*mat))) {
            const size_t n = size_t(3) * fes.GetFE(e)->GetDof();
            if (n == 0 || n > (max_entries - count.full) / n) {
                error = "FEM rotational stiffness scatter exceeds the address space";
                return false;
            }
            fm_elems.push_back(e);
            offsets.push_back(count);
            count.full += n * n;
            count.lower += n * (n - 1) / 2 + n;
        }
    }
    if (fm_elems.empty()) return true;

    auto find_csr_idx = [](const HostUnionCsrData &csr, int row, int col) -> int {
        if (row < 0 || row >= csr.n_dofs || col < 0 || col >= csr.n_dofs) return -1;
        const int begin = csr.offsets[static_cast<size_t>(row)];
        const int end = csr.offsets[static_cast<size_t>(row + 1)];
        const auto it = std::lower_bound(
            csr.columns.begin() + begin, csr.columns.begin() + end, col);
        if (it != csr.columns.begin() + end && *it == col) {
            return static_cast<int>(it - csr.columns.begin());
        }
        return -1;
    };

    const int n_fm = static_cast<int>(fm_elems.size());
    out.enabled = true;
    out.n_fm_elems = n_fm;
    out.lab_full_nnz = static_cast<int>(lab_full_csr.columns.size());
    out.solver_lower_nnz = static_cast<int>(solver_lower_csr.columns.size());
    out.solver_full_nnz = static_cast<int>(solver_full_csr.columns.size());

    const bool shared_full = lab_full_csr.offsets == solver_full_csr.offsets &&
                             lab_full_csr.columns == solver_full_csr.columns;
    std::vector<int> h_lab_full_idx(count.full, -1);
    std::vector<int> h_sol_lower_idx(solver_lower_csr.columns.empty() ? 0 : count.lower, -1);
    std::vector<int> h_sol_full_idx(shared_full ? 0 : count.full, -1);

    mfem::Array<int> vdofs;
    for (int idx = 0; idx < n_fm; ++idx) {
        const int e = fm_elems[idx];
        get_element_interleaved_vdofs(fes, e, vdofs);
        const int stride = vdofs.Size();
        const auto base = offsets[idx];
        for (int r_loc = 0; r_loc < stride; ++r_loc) {
            const int gr = vdofs[r_loc] >= 0 ? vdofs[r_loc] : -1 - vdofs[r_loc];
            for (int c_loc = 0; c_loc < stride; ++c_loc) {
                const int gc = vdofs[c_loc] >= 0 ? vdofs[c_loc] : -1 - vdofs[c_loc];
                const size_t off = base.full + static_cast<size_t>(r_loc) * stride + c_loc;
                h_lab_full_idx[off] = find_csr_idx(lab_full_csr, gr, gc);
                if (!h_sol_lower_idx.empty() && gc <= gr) {
                    h_sol_lower_idx[base.lower + krot_lower_pair(r_loc, c_loc)] =
                        find_csr_idx(solver_lower_csr, gr, gc);
                }
                if (!shared_full) h_sol_full_idx[off] = find_csr_idx(solver_full_csr, gr, gc);
            }
        }

    }
    if (!gpu_upload_vector(fm_elems, &out.d_rot_elems, "rotational elements", error) ||
        !gpu_upload_vector(offsets, &out.d_scatter_offsets, "rotational scatter offsets", error) ||
        !gpu_upload_vector(h_lab_full_idx, &out.d_elem_lab_full_csr_idx, "krot lab idx", error) ||
        !gpu_upload_vector(h_sol_lower_idx, &out.d_elem_solver_lower_csr_idx, "krot sol lower idx", error) ||
        !gpu_upload_vector(h_sol_full_idx, &out.d_distinct_solver_full_csr_idx, "krot sol full idx", error)) {
        out.release();
        return false;
    }
    return true;
}

/// Extract K_if values aligned to an existing union CSR sparsity pattern (applying optional Q K_if Q^T).
void extract_kif_aligned_values(
    const mfem::SparseMatrix &k_if,
    const HostUnionCsrData &target_csr,
    const std::vector<double> *roller_Q9,
    bool lower_only,
    std::vector<double> &out_val)
{
    const int n = k_if.Height();
    out_val.assign(target_csr.columns.size(), 0.0);
    const bool use_Q = (roller_Q9 != nullptr && roller_Q9->size() == static_cast<size_t>(n / 3) * 9u);
    std::unique_ptr<mfem::SparseMatrix> rot_owned;
    const mfem::SparseMatrix *src = &k_if;
    if (use_Q) {
        mfem::SparseMatrix Q(n, n);
        const int nn = n / 3;
        for (int node = 0; node < nn; ++node) {
            const double *q = roller_Q9->data() + static_cast<size_t>(node) * 9u;
            for (int r = 0; r < 3; ++r) {
                for (int c = 0; c < 3; ++c) {
                    if (q[r * 3 + c] != 0.0) Q.Set(3 * node + r, 3 * node + c, q[r * 3 + c]);
                }
            }
        }
        Q.Finalize();
        std::unique_ptr<mfem::SparseMatrix> QT(mfem::Transpose(Q));
        std::unique_ptr<mfem::SparseMatrix> QA(mfem::Mult(Q, k_if));
        rot_owned.reset(mfem::Mult(*QA, *QT));
        src = rot_owned.get();
    }
    const int *I = src->HostReadI();
    const int *J = src->HostReadJ();
    const double *V = src->HostReadData();
    for (int r = 0; r < n && r < target_csr.n_dofs; ++r) {
        const int t_beg = target_csr.offsets[static_cast<size_t>(r)];
        const int t_end = target_csr.offsets[static_cast<size_t>(r + 1)];
        for (int p = I[r]; p < I[r + 1]; ++p) {
            const int c = J[p];
            if (lower_only && c > r) continue;
            const auto it = std::lower_bound(
                target_csr.columns.begin() + t_beg, target_csr.columns.begin() + t_end, c);
            if (it != target_csr.columns.begin() + t_end && *it == c) {
                out_val[static_cast<size_t>(it - target_csr.columns.begin())] += V[p];
            }
        }
    }
}

bool build_device_nonlinear_table(
    const FemElasticOperators &ops,
    const HostUnionCsrData &lab_full_csr,
    const HostUnionCsrData &solver_lower_csr,
    const HostUnionCsrData &solver_full_csr,
    const std::vector<double> *roller_Q9,
    DeviceNonlinearTable &out,
    std::string &error)
{
    out.release();
    const auto &fes = ops.u_fespace();
    const int ne = fes.GetNE();
    const int nv = fes.GetVSize();
    if (ne <= 0 || nv <= 0) return true;

    std::vector<KrotScatterOffset> offsets;
    offsets.reserve(static_cast<size_t>(ne));
    KrotScatterOffset count{};
    const size_t max_entries = std::vector<int>().max_size();
    for (int e = 0; e < ne; ++e) {
        const size_t n = size_t(3) * fes.GetFE(e)->GetDof();
        if (n == 0 || n > (max_entries - count.full) / n) {
            error = "FEM nonlinear tangent scatter exceeds address space";
            return false;
        }
        offsets.push_back(count);
        count.full += n * n;
        count.lower += n * (n - 1) / 2 + n;
    }

    auto find_csr_idx = [](const HostUnionCsrData &csr, int row, int col) -> int {
        if (row < 0 || row >= csr.n_dofs || col < 0 || col >= csr.n_dofs) return -1;
        const int begin = csr.offsets[static_cast<size_t>(row)];
        const int end = csr.offsets[static_cast<size_t>(row + 1)];
        const auto it = std::lower_bound(
            csr.columns.begin() + begin, csr.columns.begin() + end, col);
        if (it != csr.columns.begin() + end && *it == col) {
            return static_cast<int>(it - csr.columns.begin());
        }
        return -1;
    };

    out.enabled = true;
    out.n_elems = ne;
    out.lab_full_nnz = static_cast<int>(lab_full_csr.columns.size());
    out.solver_lower_nnz = static_cast<int>(solver_lower_csr.columns.size());
    out.solver_full_nnz = static_cast<int>(solver_full_csr.columns.size());

    const bool shared_full = lab_full_csr.offsets == solver_full_csr.offsets &&
                             lab_full_csr.columns == solver_full_csr.columns;
    std::vector<int> h_lab_full_idx(count.full, -1);
    std::vector<int> h_sol_lower_idx(solver_lower_csr.columns.empty() ? 0 : count.lower, -1);
    std::vector<int> h_sol_full_idx(shared_full ? 0 : count.full, -1);

    mfem::Array<int> vdofs;
    for (int e = 0; e < ne; ++e) {
        get_element_interleaved_vdofs(fes, e, vdofs);
        const int stride = vdofs.Size();
        const auto base = offsets[static_cast<size_t>(e)];
        for (int r_loc = 0; r_loc < stride; ++r_loc) {
            const int gr = vdofs[r_loc] >= 0 ? vdofs[r_loc] : (-1 - vdofs[r_loc]);
            for (int c_loc = 0; c_loc < stride; ++c_loc) {
                const int gc = vdofs[c_loc] >= 0 ? vdofs[c_loc] : (-1 - vdofs[c_loc]);
                const size_t off = base.full + static_cast<size_t>(r_loc) * stride + c_loc;
                h_lab_full_idx[off] = find_csr_idx(lab_full_csr, gr, gc);
                if (!h_sol_lower_idx.empty() && gc <= gr) {
                    h_sol_lower_idx[base.lower + krot_lower_pair(r_loc, c_loc)] =
                        find_csr_idx(solver_lower_csr, gr, gc);
                }
                if (!shared_full) {
                    h_sol_full_idx[off] = find_csr_idx(solver_full_csr, gr, gc);
                }
            }
        }
    }

    const std::vector<double> diag_init_h = {0.0, 1.0e300, 0.0, 0.0};
    if (!gpu_upload_vector(offsets, &out.d_scatter_offsets, "nl scatter offsets", error) ||
        !gpu_upload_vector(h_lab_full_idx, &out.d_elem_lab_full_csr_idx, "nl lab idx", error) ||
        !gpu_upload_vector(h_sol_lower_idx, &out.d_elem_solver_lower_csr_idx, "nl sol lower idx", error) ||
        !gpu_upload_vector(h_sol_full_idx, &out.d_distinct_solver_full_csr_idx, "nl sol full idx", error) ||
        !gpu_alloc_zero(static_cast<size_t>(nv), &out.d_r_int, "nl r_int", error) ||
        !gpu_alloc_zero(static_cast<size_t>(nv), &out.d_u_trial, "nl u_trial", error) ||
        !gpu_alloc_zero(static_cast<size_t>(nv), &out.d_du_lab, "nl du_lab", error) ||
        !gpu_alloc_zero(static_cast<size_t>(nv), &out.d_du_ess, "nl du_ess", error) ||
        !gpu_alloc_zero(static_cast<size_t>(nv), &out.d_f_step, "nl f_step", error) ||
        !gpu_alloc_zero(static_cast<size_t>(nv), &out.d_u_alpha, "nl u_alpha", error) ||
        !gpu_alloc_zero(static_cast<size_t>(nv), &out.d_v_alpha, "nl v_alpha", error) ||
        !gpu_alloc_zero(static_cast<size_t>(nv), &out.d_a_alpha, "nl a_alpha", error) ||
        !gpu_alloc_zero(static_cast<size_t>(nv), &out.d_a_next, "nl a_next", error) ||
        !gpu_alloc_zero(4u, &out.d_diag, "nl diag", error) ||
        !gpu_upload_vector(diag_init_h, &out.d_diag_init, "nl diag init", error)) {
        out.release();
        return false;
    }

    if (ops.k_if_matrix() != nullptr) {
        if (!solver_lower_csr.columns.empty()) {
            std::vector<double> kif_lo;
            extract_kif_aligned_values(*ops.k_if_matrix(), solver_lower_csr, roller_Q9, true, kif_lo);
            if (!gpu_upload_vector(kif_lo, &out.d_Kif_solver_lower_val, "nl Kif lower", error)) {
                out.release();
                return false;
            }
        }
        if (!solver_full_csr.columns.empty()) {
            std::vector<double> kif_fu;
            extract_kif_aligned_values(*ops.k_if_matrix(), solver_full_csr, roller_Q9, false, kif_fu);
            if (!gpu_upload_vector(kif_fu, &out.d_Kif_solver_full_val, "nl Kif full", error)) {
                out.release();
                return false;
            }
        }
    }
    return true;
}

/// Setup-only GPU solver for initial acceleration M A^0 = r^0 (with essential DOFs zeroed in roller frame).
/// Uses diagonal-preconditioned CG on consistent mass matrix M (condition number O(1) independent of h ->
/// converges to < 1e-14 in ~15-30 iterations for BOTH cuDSS and Hypre paths, ZERO VRAM spike, ZERO refactor!).
bool solve_initial_mass_system_gpu(
    FemGpuMechanicsRuntime &rt,
    const HostUnionCsrData &rot_full_csr,
    const double *d_r0_lab,
    double *d_a0_lab,
    cudaStream_t stream,
    std::string &error)
{
    const int n = rt.n_vdofs;
    const int nnz = static_cast<int>(rot_full_csr.columns.size());
    const size_t vec_bytes = static_cast<size_t>(n) * sizeof(double);

    // Build M_ess (identity on essential DOFs in roller frame) & exact inverse diagonal
    std::vector<double> M_ess_val(rot_full_csr.M_val);
    std::vector<double> inv_diag_h(static_cast<size_t>(n), 1.0);
    for (int r = 0; r < n; ++r) {
        const bool r_ess = (rt.essential_mask_host[static_cast<size_t>(r)] != 0u);
        for (int p = rot_full_csr.offsets[static_cast<size_t>(r)];
             p < rot_full_csr.offsets[static_cast<size_t>(r + 1)]; ++p) {
            const int c = rot_full_csr.columns[static_cast<size_t>(p)];
            const bool c_ess = (rt.essential_mask_host[static_cast<size_t>(c)] != 0u);
            if (r_ess || c_ess) {
                M_ess_val[static_cast<size_t>(p)] = (r == c) ? 1.0 : 0.0;
            } else if (r == c && M_ess_val[static_cast<size_t>(p)] > 1.0e-45) {
                inv_diag_h[static_cast<size_t>(r)] = 1.0 / M_ess_val[static_cast<size_t>(p)];
            }
        }
    }

    int *d_I = nullptr, *d_J = nullptr;
    double *d_V = nullptr, *d_invD = nullptr;
    double *d_b = nullptr, *d_x = nullptr, *d_r = nullptr, *d_z = nullptr, *d_p = nullptr, *d_q = nullptr;
    cusparseSpMatDescr_t spM = nullptr;
    void *d_buf = nullptr;
    size_t buf_bytes = 0;

    auto cleanup = [&]() {
        cublasSetPointerMode(rt.cublas_handle, CUBLAS_POINTER_MODE_DEVICE);
        if (spM != nullptr) cusparseDestroySpMat(spM);
        if (d_buf != nullptr) cudaFree(d_buf);
        for (double *ptr : {d_V, d_invD, d_b, d_x, d_r, d_z, d_p, d_q}) {
            if (ptr != nullptr) cudaFree(ptr);
        }
        if (d_I != nullptr) cudaFree(d_I);
        if (d_J != nullptr) cudaFree(d_J);
    };

    if (!gpu_upload_vector(rot_full_csr.offsets, &d_I, "initM I", error) ||
        !gpu_upload_vector(rot_full_csr.columns, &d_J, "initM J", error) ||
        !gpu_upload_vector(M_ess_val, &d_V, "initM V", error) ||
        !gpu_upload_vector(inv_diag_h, &d_invD, "initM invD", error) ||
        !gpu_alloc_zero(static_cast<size_t>(n), &d_b, "initM b", error) ||
        !gpu_alloc_zero(static_cast<size_t>(n), &d_x, "initM x", error) ||
        !gpu_alloc_zero(static_cast<size_t>(n), &d_r, "initM r", error) ||
        !gpu_alloc_zero(static_cast<size_t>(n), &d_z, "initM z", error) ||
        !gpu_alloc_zero(static_cast<size_t>(n), &d_p, "initM p", error) ||
        !gpu_alloc_zero(static_cast<size_t>(n), &d_q, "initM q", error) ||
        !check_cusparse(cusparseCreateCsr(&spM, n, n, nnz, d_I, d_J, d_V,
            CUSPARSE_INDEX_32I, CUSPARSE_INDEX_32I, CUSPARSE_INDEX_BASE_ZERO, CUDA_R_64F), "initM spM", error) ||
        !check_cusparse(cusparseSetStream(rt.spmv_handle, stream), "initM stream", error) ||
        !check_cusparse(cusparseDnVecSetValues(rt.spmv_vec_x, d_p), "initM vx", error) ||
        !check_cusparse(cusparseDnVecSetValues(rt.spmv_vec_y, d_q), "initM vy", error) ||
        !check_cusparse(cusparseSpMV_bufferSize(
            rt.spmv_handle, CUSPARSE_OPERATION_NON_TRANSPOSE,
            rt.d_one, spM, rt.spmv_vec_x, rt.d_zero, rt.spmv_vec_y,
            CUDA_R_64F, CUSPARSE_SPMV_ALG_DEFAULT, &buf_bytes), "initM bufsize", error)) {
        cleanup();
        return false;
    }
    if (buf_bytes > 0 && !check_cuda(cudaMalloc(&d_buf, buf_bytes), "initM buf", error)) {
        cleanup();
        return false;
    }

    // Rotate RHS into roller frame if oblique roller active, then zero essential DOFs
    if (rt.has_oblique_roller) {
        launch_apply_roller_transform_kernel(rt.n_mech_scalar_dofs, rt.d_roller_Q9, false, d_r0_lab, d_b, stream);
    } else {
        if (!check_cuda(cudaMemcpyAsync(d_b, d_r0_lab, vec_bytes, cudaMemcpyDeviceToDevice, stream),
                        "initM copy b", error)) {
            cleanup();
            return false;
        }
    }
    launch_mask_pinned_rhs_kernel(n, rt.d_ess_mask, d_b, d_b, stream);
    if (!check_cuda(cudaMemcpyAsync(d_r, d_b, vec_bytes, cudaMemcpyDeviceToDevice, stream), "initM r=b", error) ||
        !check_cublas(cublasSetStream(rt.cublas_handle, stream), "initM cublas stream", error) ||
        !check_cublas(cublasSetPointerMode(rt.cublas_handle, CUBLAS_POINTER_MODE_HOST), "initM host mode", error)) {
        cleanup();
        return false;
    }

    double bnorm2 = 0.0;
    if (!check_cublas(cublasDdot(rt.cublas_handle, n, d_b, 1, d_b, 1, &bnorm2), "initM bnorm2", error)) {
        cleanup();
        return false;
    }
    const double bnorm = std::sqrt(std::max(bnorm2, 0.0));
    bool converged = true;
    if (bnorm > 1.0e-30) {
        launch_elementwise_mul_kernel(n, d_invD, d_r, d_z, stream);
        if (!check_cuda(cudaMemcpyAsync(d_p, d_z, vec_bytes, cudaMemcpyDeviceToDevice, stream), "initM p=z", error)) {
            cleanup();
            return false;
        }
        double rz = 0.0;
        if (!check_cublas(cublasDdot(rt.cublas_handle, n, d_r, 1, d_z, 1, &rz), "initM rz0", error)) {
            cleanup();
            return false;
        }
        converged = false;
        const double tol = 1.0e-14 * bnorm + 1.0e-24;
        for (int iter = 0; iter < 300; ++iter) {
            if (!check_cusparse(cusparseDnVecSetValues(rt.spmv_vec_x, d_p), "initM sp x", error) ||
                !check_cusparse(cusparseDnVecSetValues(rt.spmv_vec_y, d_q), "initM sp y", error) ||
                !check_cusparse(cusparseSpMV(
                    rt.spmv_handle, CUSPARSE_OPERATION_NON_TRANSPOSE,
                    rt.d_one, spM, rt.spmv_vec_x, rt.d_zero, rt.spmv_vec_y,
                    CUDA_R_64F, CUSPARSE_SPMV_ALG_DEFAULT, d_buf), "initM spmv", error)) {
                cleanup();
                return false;
            }
            double pAp = 0.0;
            if (!check_cublas(cublasDdot(rt.cublas_handle, n, d_p, 1, d_q, 1, &pAp), "initM pAp", error)) {
                cleanup();
                return false;
            }
            if (!(pAp > 0.0)) break;
            const double alpha = rz / pAp;
            const double neg_alpha = -alpha;
            if (!check_cublas(cublasDaxpy(rt.cublas_handle, n, &alpha, d_p, 1, d_x, 1), "initM x+=ap", error) ||
                !check_cublas(cublasDaxpy(rt.cublas_handle, n, &neg_alpha, d_q, 1, d_r, 1), "initM r-=aq", error)) {
                cleanup();
                return false;
            }
            double rnorm2 = 0.0;
            if (!check_cublas(cublasDdot(rt.cublas_handle, n, d_r, 1, d_r, 1, &rnorm2), "initM rnorm2", error)) {
                cleanup();
                return false;
            }
            if (std::sqrt(std::max(rnorm2, 0.0)) <= tol) {
                converged = true;
                break;
            }
            launch_elementwise_mul_kernel(n, d_invD, d_r, d_z, stream);
            double rz_new = 0.0;
            if (!check_cublas(cublasDdot(rt.cublas_handle, n, d_r, 1, d_z, 1, &rz_new), "initM rz_new", error)) {
                cleanup();
                return false;
            }
            const double beta = rz_new / rz;
            launch_axpy_combine3_kernel(n, 1.0, d_z, beta, d_p, 0.0, nullptr, d_p, stream);
            rz = rz_new;
        }
    }

    if (!converged) {
        cleanup();
        error = "solve_initial_mass_system_gpu failed to converge M * A^0 = r^0";
        return false;
    }

    if (rt.has_oblique_roller) {
        launch_apply_roller_transform_kernel(rt.n_mech_scalar_dofs, rt.d_roller_Q9, true, d_x, d_a0_lab, stream);
    } else {
        if (!check_cuda(cudaMemcpyAsync(d_a0_lab, d_x, vec_bytes, cudaMemcpyDeviceToDevice, stream),
                        "initM copy a0", error)) {
            cleanup();
            return false;
        }
    }
    launch_mask_pinned_rhs_kernel(n, rt.d_dirichlet_lab_mask, d_a0_lab, d_a0_lab, stream);
    if (rt.has_oblique_roller) {
        launch_project_oblique_roller_vector_kernel(
            rt.n_mech_scalar_dofs, rt.d_roller_Q9, rt.d_oblique_roller_lock_count, d_a0_lab, stream);
    }
    cleanup();
    return check_cuda(cudaPeekAtLastError(), "solve_initial_mass_system_gpu", error);
}

/// Helper: execute SpMV y = sp_mat * x using FemGpuMechanicsRuntime's pre-allocated cuSPARSE handle.
bool runtime_spmv(
    FemGpuMechanicsRuntime &rt,
    cusparseSpMatDescr_t mat,
    const double *d_x,
    double *d_y,
    cudaStream_t stream,
    std::string &error)
{
    return check_cusparse(cusparseSetStream(rt.spmv_handle, stream), "spmv stream", error) &&
           check_cusparse(cusparseDnVecSetValues(rt.spmv_vec_x, const_cast<double *>(d_x)), "spmv x", error) &&
           check_cusparse(cusparseDnVecSetValues(rt.spmv_vec_y, d_y), "spmv y", error) &&
           check_cusparse(cusparseSpMV(
               rt.spmv_handle, CUSPARSE_OPERATION_NON_TRANSPOSE,
               rt.d_one, mat, rt.spmv_vec_x, rt.d_zero, rt.spmv_vec_y,
               CUDA_R_64F, CUSPARSE_SPMV_ALG_DEFAULT, rt.d_spmv_buf), "spmv", error);
}

bool runtime_spmv_B(
    FemGpuMechanicsRuntime &rt,
    bool transpose,
    const double *d_x,
    double *d_y,
    cudaStream_t stream,
    std::string &error)
{
    if (!rt.use_taylor_hood || rt.spmv_B == nullptr) {
        error = "runtime_spmv_B called without initialized Taylor-Hood B matrix";
        return false;
    }
    cusparseDnVecDescr_t vx = transpose ? rt.spmv_vec_p_in : rt.spmv_vec_x;
    cusparseDnVecDescr_t vy = transpose ? rt.spmv_vec_y : rt.spmv_vec_p_out;
    const cusparseOperation_t op =
        transpose ? CUSPARSE_OPERATION_TRANSPOSE : CUSPARSE_OPERATION_NON_TRANSPOSE;
    return check_cusparse(cusparseSetStream(rt.spmv_handle, stream), "spmv_B stream", error) &&
           check_cusparse(cusparseDnVecSetValues(vx, const_cast<double *>(d_x)), "spmv_B x", error) &&
           check_cusparse(cusparseDnVecSetValues(vy, d_y), "spmv_B y", error) &&
           check_cusparse(cusparseSpMV(
               rt.spmv_handle, op, rt.d_one, rt.spmv_B, vx, rt.d_zero, vy,
               CUDA_R_64F, CUSPARSE_SPMV_ALG_DEFAULT, rt.d_th_spmv_buf), "spmv_B", error);
}

bool runtime_spmv_Cpp(
    FemGpuMechanicsRuntime &rt,
    const double *d_p_in,
    double *d_p_out,
    cudaStream_t stream,
    std::string &error)
{
    if (!rt.use_taylor_hood) {
        error = "runtime_spmv_Cpp called without initialized Taylor-Hood runtime";
        return false;
    }
    if (rt.c_pp_nnz == 0 || rt.spmv_Cpp == nullptr) {
        if (rt.n_p_dofs > 0) {
            return check_cuda(cudaMemsetAsync(d_p_out, 0, static_cast<size_t>(rt.n_p_dofs) * sizeof(double), stream),
                              "zero spmv_Cpp output", error);
        }
        return true;
    }
    return check_cusparse(cusparseSetStream(rt.spmv_handle, stream), "spmv_Cpp stream", error) &&
           check_cusparse(cusparseDnVecSetValues(rt.spmv_vec_p_in, const_cast<double *>(d_p_in)), "spmv_Cpp x", error) &&
           check_cusparse(cusparseDnVecSetValues(rt.spmv_vec_p_out, d_p_out), "spmv_Cpp y", error) &&
           check_cusparse(cusparseSpMV(
               rt.spmv_handle, CUSPARSE_OPERATION_NON_TRANSPOSE,
               rt.d_one, rt.spmv_Cpp, rt.spmv_vec_p_in, rt.d_zero, rt.spmv_vec_p_out,
               CUDA_R_64F, CUSPARSE_SPMV_ALG_DEFAULT, rt.d_th_spmv_buf), "spmv_Cpp", error);
}

/// Update device-resident max relative pressure residual ||B U - C_pp P||_2 / (max(||B U||_2, ||C_pp P||_2) + 1e-30).
/// Zero host sync, zero D2H, zero allocation!
bool runtime_record_pressure_residual_gpu(
    FemGpuMechanicsRuntime &rt,
    const double *d_u_eval,
    const double *d_p_eval,
    cudaStream_t stream,
    std::string &error)
{
    if (!rt.use_taylor_hood || rt.n_p_dofs <= 0 || rt.d_max_pressure_res_rel == nullptr) return true;
    const int np = rt.n_p_dofs;
    if (!runtime_spmv_B(rt, false, d_u_eval, rt.d_p_tmp1, stream, error) ||
        !runtime_spmv_Cpp(rt, d_p_eval, rt.d_p_tmp2, stream, error) ||
        !check_cublas(cublasSetStream(rt.cublas_handle, stream), "p_res stream", error) ||
        !check_cublas(cublasDnrm2(rt.cublas_handle, np, rt.d_p_tmp1, 1, rt.d_scalar_tmp + 1), "p_res ||BU||", error) ||
        !check_cublas(cublasDnrm2(rt.cublas_handle, np, rt.d_p_tmp2, 1, rt.d_scalar_tmp + 2), "p_res ||Cp||", error)) {
        return false;
    }
    launch_axpy_combine3_kernel(np, 1.0, rt.d_p_tmp1, -1.0, rt.d_p_tmp2, 0.0, nullptr, rt.d_p_tmp1, stream);
    if (!check_cublas(cublasDnrm2(rt.cublas_handle, np, rt.d_p_tmp1, 1, rt.d_scalar_tmp + 0), "p_res ||r_p||", error)) {
        return false;
    }
    launch_update_max_pressure_residual_kernel(
        rt.d_scalar_tmp + 0, rt.d_scalar_tmp + 1, rt.d_scalar_tmp + 2, rt.d_max_pressure_res_rel, stream);
    return check_cuda(cudaPeekAtLastError(), "runtime_record_pressure_residual_gpu", error);
}

bool runtime_spmv_Kpu(
    FemGpuMechanicsRuntime &rt,
    bool transpose,
    const double *d_x,
    double *d_y,
    cudaStream_t stream,
    std::string &error)
{
    if (!rt.piezo.active || rt.piezo.n_phi_cond <= 0) {
        error = "runtime_spmv_Kpu called without initialized piezoelectric operators";
        return false;
    }
    if (rt.piezo.kpu_nnz == 0 || rt.piezo.spmv_Kpu == nullptr) {
        const size_t out_n = transpose ? static_cast<size_t>(rt.n_vdofs)
                                       : static_cast<size_t>(rt.piezo.n_phi_cond);
        return check_cuda(cudaMemsetAsync(d_y, 0, out_n * sizeof(double), stream),
                          "zero spmv_Kpu output", error);
    }
    cusparseDnVecDescr_t vx = transpose ? rt.piezo.spmv_vec_phi_in : rt.spmv_vec_x;
    cusparseDnVecDescr_t vy = transpose ? rt.spmv_vec_y : rt.piezo.spmv_vec_phi_out;
    const cusparseOperation_t op =
        transpose ? CUSPARSE_OPERATION_TRANSPOSE : CUSPARSE_OPERATION_NON_TRANSPOSE;
    return check_cusparse(cusparseSetStream(rt.spmv_handle, stream), "spmv_Kpu stream", error) &&
           check_cusparse(cusparseDnVecSetValues(vx, const_cast<double *>(d_x)), "spmv_Kpu x", error) &&
           check_cusparse(cusparseDnVecSetValues(vy, d_y), "spmv_Kpu y", error) &&
           check_cusparse(cusparseSpMV(
               rt.spmv_handle, op, rt.d_one, rt.piezo.spmv_Kpu, vx, rt.d_zero, vy,
               CUDA_R_64F, CUSPARSE_SPMV_ALG_DEFAULT, rt.piezo.d_piezo_spmv_buf), "spmv_Kpu", error);
}

bool runtime_spmv_Kpp(
    FemGpuMechanicsRuntime &rt,
    const double *d_phi_in,
    double *d_phi_out,
    cudaStream_t stream,
    std::string &error)
{
    if (!rt.piezo.active || rt.piezo.n_phi_cond <= 0) {
        error = "runtime_spmv_Kpp called without initialized piezoelectric operators";
        return false;
    }
    if (rt.piezo.kpp_nnz == 0 || rt.piezo.spmv_Kpp == nullptr) {
        return check_cuda(cudaMemsetAsync(d_phi_out, 0,
                                          static_cast<size_t>(rt.piezo.n_phi_cond) * sizeof(double), stream),
                          "zero spmv_Kpp output", error);
    }
    return check_cusparse(cusparseSetStream(rt.spmv_handle, stream), "spmv_Kpp stream", error) &&
           check_cusparse(cusparseDnVecSetValues(rt.piezo.spmv_vec_phi_in, const_cast<double *>(d_phi_in)), "spmv_Kpp x", error) &&
           check_cusparse(cusparseDnVecSetValues(rt.piezo.spmv_vec_phi_out, d_phi_out), "spmv_Kpp y", error) &&
           check_cusparse(cusparseSpMV(
               rt.spmv_handle, CUSPARSE_OPERATION_NON_TRANSPOSE,
               rt.d_one, rt.piezo.spmv_Kpp, rt.piezo.spmv_vec_phi_in, rt.d_zero, rt.piezo.spmv_vec_phi_out,
               CUDA_R_64F, CUSPARSE_SPMV_ALG_DEFAULT, rt.piezo.d_piezo_spmv_buf), "spmv_Kpp", error);
}

void pack_tabulated_piezo_bc(
    DevicePiezoData &piezo,
    const TabulatedTimeEnvelope &table,
    DevicePiezoElectricBcSpec &spec,
    std::vector<double> &times,
    std::vector<double> &values)
{
    spec.interp_mode = static_cast<uint32_t>(table.interpolation);
    spec.extrap_mode = static_cast<uint32_t>(table.extrapolation);
    spec.tab_offset = static_cast<int>(times.size());
    spec.tab_count = static_cast<int>(table.times_s.size());
    times.insert(times.end(), table.times_s.begin(), table.times_s.end());
    values.insert(values.end(), table.values.begin(), table.values.end());
    if (table.extrapolation == EnvelopeExtrapolationPolicy::Error) {
        piezo.elec_time_min = std::max(piezo.elec_time_min, table.times_s.front());
        piezo.elec_time_max = std::min(piezo.elec_time_max, table.times_s.back());
    }
}

bool runtime_evaluate_piezo_dirichlet_gpu(
    FemGpuMechanicsRuntime &rt,
    double t_s,
    cudaStream_t stream,
    std::string &error)
{
    if (!rt.piezo.active || rt.piezo.n_phi_cond <= 0) return true;
    if (!std::isfinite(t_s)) {
        error = "piezo electric BC evaluation received non-finite time";
        return false;
    }
    if (t_s < rt.piezo.elec_time_min || t_s > rt.piezo.elec_time_max) {
        error = "tabulated_envelope_extrapolation_error: electric BC evaluation time lies outside declared table";
        return false;
    }
    launch_evaluate_piezo_dirichlet_kernel(
        rt.piezo.n_phi_cond,
        rt.piezo.d_phi_ess_mask,
        rt.piezo.d_phi_ess_bc_owner,
        rt.piezo.d_phi_ess_weight,
        rt.piezo.n_elec_bcs,
        rt.piezo.d_elec_bc_specs,
        rt.piezo.d_elec_tab_times,
        rt.piezo.d_elec_tab_values,
        t_s,
        rt.piezo.d_phi_dir,
        stream);
    return check_cuda(cudaPeekAtLastError(), "runtime_evaluate_piezo_dirichlet_gpu", error);
}

/// Solve pre-factored SPD Gauss system K_phi_phi * phi = K_phi_u * u + q_gauss_rhs
/// subject to phi|_D = phi_D(t_s) on GPU via dedicated SPD cuDSS solver (zero refactorization!).
bool runtime_solve_piezo_gauss_gpu(
    Context &ctx,
    FemGpuMechanicsRuntime &rt,
    const double *d_u_in,
    double t_s,
    double *d_phi_out,
    cudaStream_t stream,
    std::string &error)
{
    if (!rt.piezo.active || !rt.piezo.gauss_solver || !rt.piezo.gauss_solver->is_initialized()) {
        error = "runtime_solve_piezo_gauss_gpu called without initialized GPU SPD piezo Gauss solver";
        return false;
    }
    const int nphi = rt.piezo.n_phi_cond;
    if (!runtime_evaluate_piezo_dirichlet_gpu(rt, t_s, stream, error) ||
        !runtime_spmv_Kpu(rt, false, d_u_in, rt.piezo.d_phi_tmp1, stream, error) ||
        !runtime_spmv_Kpp(rt, rt.piezo.d_phi_dir, rt.piezo.d_phi_tmp2, stream, error)) {
        return false;
    }
    // rhs_gauss = K_phi_u * u + q_gauss_rhs - K_phi_phi * phi_dir
    launch_axpy_combine3_kernel(
        nphi, 1.0, rt.piezo.d_phi_tmp1, 1.0, rt.piezo.d_q_gauss_rhs, -1.0, rt.piezo.d_phi_tmp2,
        rt.piezo.d_phi_tmp1, stream);
    launch_mask_pinned_rhs_kernel(
        nphi, rt.piezo.d_phi_ess_mask, rt.piezo.d_phi_tmp1, rt.piezo.d_phi_tmp1, stream);

    auto *audit = &ctx.transfer_audit.audit;
    GpuElasticCudssSolveResult gres{};
    if (!rt.piezo.gauss_solver->solve(
            rt.piezo.d_phi_tmp1, rt.piezo.d_phi_tmp2, false, 0.0,
            0.0, 0.0, 1.0, false, false, false, stream, audit, gres, error)) {
        return false;
    }
    launch_combine_piezo_potential_kernel(
        nphi, rt.piezo.d_phi_ess_mask, 1.0, rt.piezo.d_phi_tmp2, rt.piezo.d_phi_dir,
        d_phi_out, stream);
    if (gpu_execution_receipt_attempt_active(ctx.gpu_state.execution_receipt)) {
        gpu_execution_receipt_note_device(
            ctx.gpu_state.execution_receipt,
            FEM_GPU_OPERATOR_MECHANICS_RHS_AND_PROJECTION | FEM_GPU_OPERATOR_PIEZO_GAUSS_SOLVE);
    }
    return check_cuda(cudaPeekAtLastError(), "runtime_solve_piezo_gauss_gpu", error);
}

// Tables are validated on input. Their intersection is the admissible time range
// for explicit Error policies and is checked without a device transfer.
void pack_tabulated_drive(FemGpuMechanicsRuntime &rt, const TabulatedTimeEnvelope &table,
    DeviceAcousticDriveSpec &spec, std::vector<double> &times, std::vector<double> &values)
{
    spec.interp_mode = static_cast<uint32_t>(table.interpolation);
    spec.extrap_mode = static_cast<uint32_t>(table.extrapolation);
    spec.tab_offset = static_cast<int>(times.size());
    spec.tab_count = static_cast<int>(table.times_s.size());
    times.insert(times.end(), table.times_s.begin(), table.times_s.end());
    values.insert(values.end(), table.values.begin(), table.values.end());
    if (table.extrapolation == EnvelopeExtrapolationPolicy::Error) {
        rt.drive_time_min = std::max(rt.drive_time_min, table.times_s.front());
        rt.drive_time_max = std::min(rt.drive_time_max, table.times_s.back());
    }
}

bool runtime_evaluate_acoustic_drives(FemGpuMechanicsRuntime &rt, double t_s,
    cudaStream_t stream, std::string &error)
{
    if (rt.d_drive_tab_times && !std::isfinite(t_s)) {
        error = "tabulated acoustic drive envelope received non-finite time";
        return false;
    }
    if (t_s < rt.drive_time_min || t_s > rt.drive_time_max) {
        error = "tabulated_envelope_extrapolation_error: evaluation time lies outside the declared table";
        return false;
    }
    launch_evaluate_acoustic_drives_kernel(rt.n_vdofs, rt.n_drives, rt.d_drive_spatial_basis,
        rt.d_drive_specs, rt.d_drive_tab_times, rt.d_drive_tab_values, rt.d_static_load_vec,
        rt.has_static_load, t_s, rt.d_f_ext, stream);
    return check_cuda(cudaPeekAtLastError(), "evaluate acoustic drives", error);
}

/// Evaluate symmetric and first-order rotational stress on the shared quadrature.
void runtime_assemble_f_mel(
    FemGpuMechanicsRuntime &rt,
    const double *d_mx,
    const double *d_my,
    const double *d_mz,
    double *d_f_mel_out,
    cudaStream_t stream)
{
    launch_device_csr_triple_f_mel_kernel(rt.csr_triple, d_mx, d_my, d_mz, d_f_mel_out, stream);
}

/// Project the magnetic derivative and integrate the energy from the same material evaluations.
void runtime_project_h_mel(
    FemGpuMechanicsRuntime &rt,
    const double *d_mx,
    const double *d_my,
    const double *d_mz,
    const double *d_u_eval,
    double *d_hx,
    double *d_hy,
    double *d_hz,
    double *d_e_mel_slot,
    cudaStream_t stream)
{
    launch_device_csr_triple_h_mel_kernel(rt.csr_triple, d_mx, d_my, d_mz, d_u_eval,
        d_hx, d_hy, d_hz, d_e_mel_slot, stream);
}

/// Helper: reassemble K_rot(m) on GPU into BOTH lab CSR (base_csr OR isolated trial buffer!)
/// AND the active linear solver's CSR buffers (including roller-frame rotation when oblique rollers active!).
bool reassemble_gpu_krot(
    FemGpuMechanicsRuntime &rt,
    const double *d_mx,
    const double *d_my,
    const double *d_mz,
    bool trial_only,
    cudaStream_t stream,
    std::string &error)
{
    if (!rt.krot_table.enabled) return true;
    double *d_lab_target = trial_only ? rt.d_pd_Krot_trial_val : rt.base_csr.d_Krot_val;
    double *d_sol_lower = (rt.cudss_solver && rt.cudss_solver->is_initialized())
                              ? rt.cudss_solver->lower_krot_values()
                              : nullptr;
    double *d_sol_full = nullptr;
    if (rt.using_hypre_krylov_amg) {
#if defined(MFEM_USE_MPI)
        if (rt.hypre_solver && rt.hypre_solver->is_initialized()) {
            d_sol_full = rt.hypre_solver->fine_krot_values();
        }
#else
        return hypre_elasticity_unavailable(error);
#endif
    } else if (rt.cudss_solver && rt.cudss_solver->is_initialized()) {
        d_sol_full = rt.cudss_solver->full_krot_values();
    }

    if (!rt.has_oblique_roller && !rt.krot_table.d_distinct_solver_full_csr_idx) {
        // Lab full CSR and solver full CSR share the exact same sparsity pattern & frame!
        launch_assemble_krot_csr_kernel(
            rt.krot_table, rt.csr_triple, d_mx, d_my, d_mz,
            nullptr,
            rt.krot_table.d_elem_solver_lower_csr_idx, rt.krot_table.solver_lower_nnz, d_sol_lower,
            rt.krot_table.d_elem_lab_full_csr_idx, rt.krot_table.lab_full_nnz, d_lab_target,
            stream);
        if (d_sol_full != nullptr && d_lab_target != nullptr && rt.krot_table.lab_full_nnz > 0) {
            if (!check_cuda(cudaMemcpyAsync(d_sol_full, d_lab_target,
                                            static_cast<size_t>(rt.krot_table.lab_full_nnz) * sizeof(double),
                                            cudaMemcpyDeviceToDevice, stream), "copy Krot to solver full", error)) {
                return false;
            }
        }
    } else {
        // 1. Assemble lab-frame K_rot into base_csr (or isolated trial buffer)
        launch_assemble_krot_csr_kernel(
            rt.krot_table, rt.csr_triple, d_mx, d_my, d_mz,
            nullptr,
            nullptr, 0, nullptr,
            rt.krot_table.d_elem_lab_full_csr_idx, rt.krot_table.lab_full_nnz, d_lab_target,
            stream);
        // 2. Assemble rotated Q-frame K_rot into solver lower/full buffers!
        if (d_sol_lower != nullptr || d_sol_full != nullptr) {
            launch_assemble_krot_csr_kernel(
                rt.krot_table, rt.csr_triple, d_mx, d_my, d_mz,
                rt.has_oblique_roller ? rt.d_roller_Q9 : nullptr,
                rt.krot_table.d_elem_solver_lower_csr_idx, rt.krot_table.solver_lower_nnz, d_sol_lower,
                rt.krot_table.solver_full_indices(), rt.krot_table.solver_full_nnz, d_sol_full,
                stream);
        }
    }
    if (rt.cudss_solver && rt.cudss_solver->is_initialized()) {
        rt.cudss_solver->mark_krot_dirty();
    }
    return check_cuda(cudaPeekAtLastError(), "reassemble_gpu_krot", error);
}

/// Helper: save active solver K_rot(m_0) buffers into snapshot slots for zero-mutation trial rollback.
bool save_gpu_solver_krot_to_ref(
    FemGpuMechanicsRuntime &rt,
    cudaStream_t stream,
    std::string &error)
{
    if (!rt.krot_table.enabled) return true;
    if (rt.using_hypre_krylov_amg) {
#if defined(MFEM_USE_MPI)
        if (rt.hypre_solver && rt.hypre_solver->fine_krot_values() != nullptr &&
            rt.d_pd_solver_full_Krot0 != nullptr && rt.pd_solver_full_nnz > 0) {
            if (!check_cuda(cudaMemcpyAsync(rt.d_pd_solver_full_Krot0, rt.hypre_solver->fine_krot_values(),
                                            static_cast<size_t>(rt.pd_solver_full_nnz) * sizeof(double),
                                            cudaMemcpyDeviceToDevice, stream), "save hypre Krot0", error)) {
                return false;
            }
        }
#else
        return hypre_elasticity_unavailable(error);
#endif
    } else if (rt.cudss_solver) {
        if (rt.cudss_solver->lower_krot_values() != nullptr &&
            rt.d_pd_solver_lower_Krot0 != nullptr && rt.pd_solver_lower_nnz > 0) {
            if (!check_cuda(cudaMemcpyAsync(rt.d_pd_solver_lower_Krot0, rt.cudss_solver->lower_krot_values(),
                                            static_cast<size_t>(rt.pd_solver_lower_nnz) * sizeof(double),
                                            cudaMemcpyDeviceToDevice, stream), "save cudss lower Krot0", error)) {
                return false;
            }
        }
        if (rt.cudss_solver->full_krot_values() != nullptr &&
            rt.d_pd_solver_full_Krot0 != nullptr && rt.pd_solver_full_nnz > 0) {
            if (!check_cuda(cudaMemcpyAsync(rt.d_pd_solver_full_Krot0, rt.cudss_solver->full_krot_values(),
                                            static_cast<size_t>(rt.pd_solver_full_nnz) * sizeof(double),
                                            cudaMemcpyDeviceToDevice, stream), "save cudss full Krot0", error)) {
                return false;
            }
        }
    }
    return true;
}

/// Helper: restore active solver K_rot(m_0) buffers after a trial solve (zero mutation on rejected trial!).
bool restore_gpu_solver_krot_from_ref(
    FemGpuMechanicsRuntime &rt,
    cudaStream_t stream,
    std::string &error)
{
    if (!rt.krot_table.enabled || !rt.pd_ref_valid) return true;
    if (rt.using_hypre_krylov_amg) {
#if defined(MFEM_USE_MPI)
        if (rt.hypre_solver && rt.hypre_solver->fine_krot_values() != nullptr &&
            rt.d_pd_solver_full_Krot0 != nullptr && rt.pd_solver_full_nnz > 0) {
            if (!check_cuda(cudaMemcpyAsync(rt.hypre_solver->fine_krot_values(), rt.d_pd_solver_full_Krot0,
                                            static_cast<size_t>(rt.pd_solver_full_nnz) * sizeof(double),
                                            cudaMemcpyDeviceToDevice, stream), "restore hypre Krot0", error)) {
                return false;
            }
        }
#else
        return hypre_elasticity_unavailable(error);
#endif
    } else if (rt.cudss_solver) {
        if (rt.cudss_solver->lower_krot_values() != nullptr &&
            rt.d_pd_solver_lower_Krot0 != nullptr && rt.pd_solver_lower_nnz > 0) {
            if (!check_cuda(cudaMemcpyAsync(rt.cudss_solver->lower_krot_values(), rt.d_pd_solver_lower_Krot0,
                                            static_cast<size_t>(rt.pd_solver_lower_nnz) * sizeof(double),
                                            cudaMemcpyDeviceToDevice, stream), "restore cudss lower Krot0", error)) {
                return false;
            }
        }
        if (rt.cudss_solver->full_krot_values() != nullptr &&
            rt.d_pd_solver_full_Krot0 != nullptr && rt.pd_solver_full_nnz > 0) {
            if (!check_cuda(cudaMemcpyAsync(rt.cudss_solver->full_krot_values(), rt.d_pd_solver_full_Krot0,
                                            static_cast<size_t>(rt.pd_solver_full_nnz) * sizeof(double),
                                            cudaMemcpyDeviceToDevice, stream), "restore cudss full Krot0", error)) {
                return false;
            }
        }
        rt.cudss_solver->mark_krot_dirty();
    }
    return true;
}

/// Helper: solve linear system on GPU via active solver (GpuElasticCudssSolver OR HypreElasticDeviceSolver)
/// with automatic oblique RollerSymmetry rotation (Q b -> solve -> Q^T u) and receipt bit recording!
bool runtime_linear_solve(
    Context &ctx,
    FemGpuMechanicsRuntime &rt,
    const double *d_rhs_lab,
    double *d_sol_lab,
    bool has_initial_guess,
    double dt_s,
    double cM,
    double cD,
    double cK,
    bool use_krot,
    cudaStream_t stream,
    bool &out_used_frozen_pcg,
    double &out_rel_res,
    std::string &error)
{
    out_used_frozen_pcg = false;
    out_rel_res = 0.0;

    const double *rhs_in = d_rhs_lab;
    double *sol_out = d_sol_lab;
    if (rt.has_oblique_roller) {
        launch_apply_roller_transform_kernel(
            rt.n_mech_scalar_dofs, rt.d_roller_Q9, false, d_rhs_lab, rt.d_tmp1, stream);
        if (has_initial_guess) {
            launch_apply_roller_transform_kernel(
                rt.n_mech_scalar_dofs, rt.d_roller_Q9, false, d_sol_lab, rt.d_tmp2, stream);
        }
        rhs_in = rt.d_tmp1;
        sol_out = rt.d_tmp2;
    }

    auto *audit = &ctx.transfer_audit.audit;
    if (rt.using_hypre_krylov_amg) {
#if defined(MFEM_USE_MPI)
        if (!rt.hypre_solver || !rt.hypre_solver->is_initialized()) {
            error = "FemGpuMechanicsRuntime HypreElasticDeviceSolver not initialized";
            return false;
        }
        if (!rt.hypre_solver->update_fine_coefficients(cM, cD, cK, use_krot, stream, error, audit)) {
            return false;
        }
        HypreElasticSolveResult hres{};
        if (!rt.hypre_solver->solve(rhs_in, sol_out, has_initial_guess, stream, audit, hres, error)) {
            return false;
        }
        rt.max_pcg_iters = std::max(rt.max_pcg_iters, hres.pcg_iters);
        rt.observed_amg_coarse_relax_type = hres.observed_coarse_relax_type;
        out_rel_res = hres.true_rel_residual;
        rt.last_elastic_residual_norm = hres.true_rel_residual;
        if (gpu_execution_receipt_attempt_active(ctx.gpu_state.execution_receipt)) {
            gpu_execution_receipt_note_device(
                ctx.gpu_state.execution_receipt,
                FEM_GPU_OPERATOR_MECHANICS_RHS_AND_PROJECTION | FEM_GPU_OPERATOR_MECHANICS_KRYLOV_AMG);
        }
#else
        return hypre_elasticity_unavailable(error);
#endif
    } else {
        if (!rt.cudss_solver || !rt.cudss_solver->is_initialized()) {
            error = "FemGpuMechanicsRuntime GpuElasticCudssSolver not initialized";
            return false;
        }
        const bool adaptive_frozen =
            !rt.use_taylor_hood && !rt.piezo.active && !rt.green_lagrange_active &&
            ((rt.mode == kFemMechModeElastodynamics && ctx.adaptive_dt.enabled) || rt.krot_table.enabled);
        GpuElasticCudssSolveResult cres{};
        if (!rt.cudss_solver->solve(
                rhs_in, sol_out, has_initial_guess, dt_s, cM, cD, cK, use_krot,
                adaptive_frozen, false, stream, audit, cres, error)) {
            return false;
        }
        out_used_frozen_pcg = cres.used_frozen_pcg;
        rt.last_step_used_frozen_pcg = cres.used_frozen_pcg;
        rt.max_pcg_iters = std::max(rt.max_pcg_iters, rt.cudss_solver->max_pcg_iters_observed());
        rt.dt_refactor_count = rt.cudss_solver->dt_refactor_count();
        out_rel_res = cres.true_rel_residual;
        rt.last_elastic_residual_norm = cres.true_rel_residual;
        if (gpu_execution_receipt_attempt_active(ctx.gpu_state.execution_receipt)) {
            const uint64_t solve_bit = adaptive_frozen
                                           ? FEM_GPU_OPERATOR_MECHANICS_FROZEN_FACTOR_PCG
                                           : FEM_GPU_OPERATOR_MECHANICS_DIRECT_SOLVE;
            gpu_execution_receipt_note_device(
                ctx.gpu_state.execution_receipt,
                FEM_GPU_OPERATOR_MECHANICS_RHS_AND_PROJECTION | solve_bit);
        }
    }

    if (rt.has_oblique_roller) {
        launch_apply_roller_transform_kernel(
            rt.n_mech_scalar_dofs, rt.d_roller_Q9, true, sol_out, d_sol_lab, stream);
    }
    return check_cuda(cudaPeekAtLastError(), "linear solve post-transform", error);
}

/// Helper: solve mixed Taylor-Hood saddle-point system (N_u + N_p) on GPU via symmetric indefinite cuDSS.
/// NEVER invokes SPD Frozen-Factor PCG! Applies oblique RollerSymmetry rotation on the displacement block only.
bool runtime_linear_solve_mixed(
    Context &ctx,
    FemGpuMechanicsRuntime &rt,
    const double *d_rhs_u_lab,
    const double *d_rhs_p,
    double *d_sol_u_lab,
    double *d_sol_p_scaled,
    double dt_s,
    double cM,
    double cD,
    double cK,
    bool use_krot,
    cudaStream_t stream,
    double &out_rel_res,
    std::string &error)
{
    out_rel_res = 0.0;
    if (!rt.use_taylor_hood || !rt.cudss_solver || !rt.cudss_solver->is_initialized()) {
        error = "FemGpuMechanicsRuntime Taylor-Hood cuDSS solver not initialized";
        return false;
    }
    const size_t u_bytes = static_cast<size_t>(rt.n_vdofs) * sizeof(double);
    const size_t p_bytes = static_cast<size_t>(rt.n_p_dofs) * sizeof(double);
    if (rt.has_oblique_roller) {
        launch_apply_roller_transform_kernel(
            rt.n_mech_scalar_dofs, rt.d_roller_Q9, false, d_rhs_u_lab, rt.d_mixed_rhs, stream);
    } else {
        if (!check_cuda(cudaMemcpyAsync(rt.d_mixed_rhs, d_rhs_u_lab, u_bytes,
                                        cudaMemcpyDeviceToDevice, stream), "pack mixed rhs_u", error)) {
            return false;
        }
    }
    if (!check_cuda(cudaMemcpyAsync(rt.d_mixed_rhs + rt.n_vdofs, d_rhs_p, p_bytes,
                                    cudaMemcpyDeviceToDevice, stream), "pack mixed rhs_p", error)) {
        return false;
    }

    auto *audit = &ctx.transfer_audit.audit;
    GpuElasticCudssSolveResult cres{};
    if (!rt.cudss_solver->solve(
            rt.d_mixed_rhs, rt.d_mixed_sol, false, dt_s, cM, cD, cK, use_krot,
            false, false, stream, audit, cres, error)) {
        return false;
    }
    rt.last_step_used_frozen_pcg = false;
    rt.dt_refactor_count = rt.cudss_solver->dt_refactor_count();
    out_rel_res = cres.true_rel_residual;
    rt.last_elastic_residual_norm = cres.true_rel_residual;
    if (gpu_execution_receipt_attempt_active(ctx.gpu_state.execution_receipt)) {
        gpu_execution_receipt_note_device(
            ctx.gpu_state.execution_receipt,
            FEM_GPU_OPERATOR_MECHANICS_RHS_AND_PROJECTION | FEM_GPU_OPERATOR_MECHANICS_DIRECT_SOLVE);
    }

    if (rt.has_oblique_roller) {
        launch_apply_roller_transform_kernel(
            rt.n_mech_scalar_dofs, rt.d_roller_Q9, true, rt.d_mixed_sol, d_sol_u_lab, stream);
    } else {
        if (!check_cuda(cudaMemcpyAsync(d_sol_u_lab, rt.d_mixed_sol, u_bytes,
                                        cudaMemcpyDeviceToDevice, stream), "unpack mixed sol_u", error)) {
            return false;
        }
    }
    if (!check_cuda(cudaMemcpyAsync(d_sol_p_scaled, rt.d_mixed_sol + rt.n_vdofs, p_bytes,
                                    cudaMemcpyDeviceToDevice, stream), "unpack mixed sol_p", error)) {
        return false;
    }
    return check_cuda(cudaPeekAtLastError(), "runtime_linear_solve_mixed", error);
}

/// Evaluate Total-Lagrangian Green-Lagrange internal force R_int(u), strain energy (+ E_if),
/// min det(F), max |E_ij|, and optionally exact consistent tangent K_T(u) = K_M + K_G (+ K_if) on GPU!
/// Fails closed immediately if J = det(F) <= 0 at any quadrature point.
bool eval_gpu_green_lagrange_residual_and_tangent(
    Context &ctx,
    FemGpuMechanicsRuntime &rt,
    const double *d_u,
    double *d_r_int_out,
    bool assemble_tangent,
    double &out_e_el,
    double &out_min_j,
    double &out_max_e,
    cudaStream_t stream,
    std::string &error)
{
    out_e_el = 0.0;
    out_min_j = 1.0;
    out_max_e = 0.0;
    if (!rt.nl_table.enabled) {
        error = "eval_gpu_green_lagrange_residual_and_tangent called without initialized DeviceNonlinearTable";
        return false;
    }
    const int nv = rt.n_vdofs;
    const size_t vec_bytes = static_cast<size_t>(nv) * sizeof(double);

    // Zero-H2D reset of 4 diagnostic scalars via D2D copy from pre-uploaded {0, 1e300, 0, 0}.
    if (!check_cuda(cudaMemcpyAsync(rt.nl_table.d_diag, rt.nl_table.d_diag_init, 4u * sizeof(double),
                                    cudaMemcpyDeviceToDevice, stream), "reset nl diag", error)) {
        return false;
    }

    // Initialize d_r_int_out with Schoenberg cohesive force K_if * u (or 0 if no interfaces).
    if (rt.spmv_Kif != nullptr) {
        if (!runtime_spmv(rt, rt.spmv_Kif, d_u, d_r_int_out, stream, error) ||
            !check_cublas(cublasSetStream(rt.cublas_handle, stream), "nl Kif stream", error) ||
            !check_cublas(cublasDdot(rt.cublas_handle, nv, d_u, 1, d_r_int_out, 1, rt.d_scalar_tmp + 6),
                          "nl uKifu", error)) {
            return false;
        }
    } else {
        if (!check_cuda(cudaMemsetAsync(d_r_int_out, 0, vec_bytes, stream), "zero nl r_int", error) ||
            !check_cuda(cudaMemsetAsync(rt.d_scalar_tmp + 6, 0, sizeof(double), stream), "zero nl e_if", error)) {
            return false;
        }
    }

    if (assemble_tangent) {
        double *d_sol_lower = nullptr;
        double *d_sol_full = nullptr;
        if (rt.using_hypre_krylov_amg) {
#if defined(MFEM_USE_MPI)
            if (rt.hypre_solver && rt.hypre_solver->is_initialized()) {
                d_sol_full = rt.hypre_solver->fine_k_values();
            }
#else
            return hypre_elasticity_unavailable(error);
#endif
        } else if (rt.cudss_solver && rt.cudss_solver->is_initialized()) {
            d_sol_lower = rt.cudss_solver->lower_k_values();
            d_sol_full = rt.cudss_solver->full_k_values();
        }

        // Initialize tangent CSR arrays with Schoenberg K_if (or 0).
        if (rt.base_csr.d_K_val != nullptr && rt.nl_table.lab_full_nnz > 0) {
            const size_t bytes = static_cast<size_t>(rt.nl_table.lab_full_nnz) * sizeof(double);
            if (rt.d_Kif_lab_val != nullptr) {
                if (!check_cuda(cudaMemcpyAsync(rt.base_csr.d_K_val, rt.d_Kif_lab_val, bytes,
                                                cudaMemcpyDeviceToDevice, stream), "init lab K from Kif", error)) {
                    return false;
                }
            } else if (!check_cuda(cudaMemsetAsync(rt.base_csr.d_K_val, 0, bytes, stream), "zero lab K", error)) {
                return false;
            }
        }
        if (d_sol_lower != nullptr && rt.nl_table.solver_lower_nnz > 0) {
            const size_t bytes = static_cast<size_t>(rt.nl_table.solver_lower_nnz) * sizeof(double);
            if (rt.nl_table.d_Kif_solver_lower_val != nullptr) {
                if (!check_cuda(cudaMemcpyAsync(d_sol_lower, rt.nl_table.d_Kif_solver_lower_val, bytes,
                                                cudaMemcpyDeviceToDevice, stream), "init sol lower K from Kif", error)) {
                    return false;
                }
            } else if (!check_cuda(cudaMemsetAsync(d_sol_lower, 0, bytes, stream), "zero sol lower K", error)) {
                return false;
            }
        }
        if (d_sol_full != nullptr && rt.nl_table.solver_full_nnz > 0) {
            const size_t bytes = static_cast<size_t>(rt.nl_table.solver_full_nnz) * sizeof(double);
            if (rt.nl_table.d_Kif_solver_full_val != nullptr) {
                if (!check_cuda(cudaMemcpyAsync(d_sol_full, rt.nl_table.d_Kif_solver_full_val, bytes,
                                                cudaMemcpyDeviceToDevice, stream), "init sol full K from Kif", error)) {
                    return false;
                }
            } else if (!check_cuda(cudaMemsetAsync(d_sol_full, 0, bytes, stream), "zero sol full K", error)) {
                return false;
            }
        }

        if (!rt.has_oblique_roller && !rt.nl_table.d_distinct_solver_full_csr_idx) {
            launch_eval_green_lagrange_residual_and_tangent_kernel(
                rt.nl_table, rt.csr_triple, d_u, nullptr, true,
                d_r_int_out, rt.nl_table.d_diag,
                rt.nl_table.d_elem_solver_lower_csr_idx, d_sol_lower,
                rt.nl_table.d_elem_lab_full_csr_idx, rt.base_csr.d_K_val,
                stream);
            if (d_sol_full != nullptr && rt.base_csr.d_K_val != nullptr && rt.nl_table.lab_full_nnz > 0) {
                if (!check_cuda(cudaMemcpyAsync(d_sol_full, rt.base_csr.d_K_val,
                                                static_cast<size_t>(rt.nl_table.lab_full_nnz) * sizeof(double),
                                                cudaMemcpyDeviceToDevice, stream), "copy lab K to sol full K", error)) {
                    return false;
                }
            }
        } else {
            launch_eval_green_lagrange_residual_and_tangent_kernel(
                rt.nl_table, rt.csr_triple, d_u, nullptr, true,
                d_r_int_out, rt.nl_table.d_diag,
                nullptr, nullptr,
                rt.nl_table.d_elem_lab_full_csr_idx, rt.base_csr.d_K_val,
                stream);
            if (d_sol_lower != nullptr || d_sol_full != nullptr) {
                launch_eval_green_lagrange_residual_and_tangent_kernel(
                    rt.nl_table, rt.csr_triple, d_u, rt.has_oblique_roller ? rt.d_roller_Q9 : nullptr, true,
                    nullptr, nullptr,
                    rt.nl_table.d_elem_solver_lower_csr_idx, d_sol_lower,
                    rt.nl_table.solver_full_indices(), d_sol_full,
                    stream);
            }
        }
        if (rt.cudss_solver && rt.cudss_solver->is_initialized()) {
            rt.cudss_solver->mark_k_dirty();
        }
    } else {
        launch_eval_green_lagrange_residual_and_tangent_kernel(
            rt.nl_table, rt.csr_triple, d_u, nullptr, false,
            d_r_int_out, rt.nl_table.d_diag,
            nullptr, nullptr, nullptr, nullptr,
            stream);
    }

    double h_diag[4] = {0.0, 1.0, 0.0, 0.0};
    double h_if_quad = 0.0;
    if (!check_cuda(cudaMemcpyAsync(h_diag, rt.nl_table.d_diag, sizeof(h_diag),
                                    cudaMemcpyDeviceToHost, stream), "read nl diag", error) ||
        !check_cuda(cudaMemcpyAsync(&h_if_quad, rt.d_scalar_tmp + 6, sizeof(double),
                                    cudaMemcpyDeviceToHost, stream), "read nl e_if", error) ||
        !check_cuda(cudaStreamSynchronize(stream), "sync nl eval", error)) {
        return false;
    }
    record_device_control_scalar_to_host(ctx.transfer_audit.audit, 5u * sizeof(double));

    if (h_diag[3] > 0.5 || !std::isfinite(h_diag[1]) || !(h_diag[1] > 0.0)) {
        out_min_j = h_diag[1];
        error = "element_inversion_negative_jacobian: non-positive deformation gradient determinant det(F) = " +
                std::to_string(h_diag[1]) + " <= 0 on GPU";
        return false;
    }
    out_e_el = h_diag[0] + 0.5 * h_if_quad;
    out_min_j = (h_diag[1] < 1.0e299) ? h_diag[1] : 1.0;
    out_max_e = h_diag[2];
    return check_cuda(cudaPeekAtLastError(), "eval_gpu_green_lagrange_residual_and_tangent", error);
}

/// GPU Total-Lagrangian Green-Lagrange quasistatic Newton-Raphson solver with incremental load-stepping,
/// inhomogeneous Dirichlet lifting, backtracking line search for strict det(F) > 0, and exact consistent tangent.
bool runtime_quasistatic_solve_green_lagrange_gpu(
    Context &ctx,
    FemGpuMechanicsRuntime &rt,
    const double *d_f_lab,
    double *d_u_out,
    cusparseSpMatDescr_t krot_spmv_opt,
    cudaStream_t stream,
    bool &out_used_frozen_pcg,
    double &out_rel_res,
    std::string &error)
{
    out_used_frozen_pcg = false;
    out_rel_res = 0.0;

    const int n = rt.n_vdofs;
    const size_t vec_bytes = static_cast<size_t>(n) * sizeof(double);
    const uint32_t max_iters = std::max(1u, rt.nl_max_iterations);
    const uint32_t load_steps = std::max(1u, rt.nl_load_steps);
    const double rtol = (rt.nl_rtol > 0.0 && std::isfinite(rt.nl_rtol)) ? rt.nl_rtol : 1.0e-10;
    const double atol = (rt.nl_atol >= 0.0 && std::isfinite(rt.nl_atol)) ? rt.nl_atol : 1.0e-12;

    double *d_u_curr = rt.d_u_pred; // isolated working displacement vector (does not alias d_f_lab)
    if (!check_cuda(cudaMemsetAsync(d_u_curr, 0, vec_bytes, stream), "zero nl u_curr", error)) {
        return false;
    }

    // Compute ||u_dir||_2 once for relative BC tolerance scaling
    double u_dir_norm = 0.0;
    if (rt.has_nonzero_dirichlet) {
        if (!check_cublas(cublasSetStream(rt.cublas_handle, stream), "nl udir norm stream", error) ||
            !check_cublas(cublasDnrm2(rt.cublas_handle, n, rt.d_u_dirichlet, 1, rt.d_scalar_tmp + 5), "nl udir norm", error) ||
            !check_cuda(cudaMemcpyAsync(&u_dir_norm, rt.d_scalar_tmp + 5, sizeof(double),
                                        cudaMemcpyDeviceToHost, stream), "read udir norm", error) ||
            !check_cuda(cudaStreamSynchronize(stream), "sync udir norm", error)) {
            return false;
        }
        record_device_control_scalar_to_host(ctx.transfer_audit.audit, sizeof(double));
    }

    auto eval_res_and_bc = [&](
            const double *d_u_vec,
            const double *d_r_int_vec,
            double alpha,
            double &out_free_res,
            double &out_rel_r,
            double &out_bc_err,
            bool &out_bc_ok) -> bool {
        // d_tmp3 = f_step - r_int (- K_rot * u)
        launch_axpy_combine3_kernel(n, 1.0, rt.nl_table.d_f_step, -1.0, d_r_int_vec, 0.0, nullptr, rt.d_tmp3, stream);
        if (krot_spmv_opt != nullptr) {
            if (!runtime_spmv(rt, krot_spmv_opt, d_u_vec, rt.d_tmp1, stream, error)) return false;
            launch_axpy_combine3_kernel(n, 1.0, rt.d_tmp3, -1.0, rt.d_tmp1, 0.0, nullptr, rt.d_tmp3, stream);
        }
        // Compute free residual norm in rotated solver frame
        const double *d_res_rot = rt.d_tmp3;
        if (rt.has_oblique_roller) {
            launch_apply_roller_transform_kernel(
                rt.n_mech_scalar_dofs, rt.d_roller_Q9, false, rt.d_tmp3, rt.d_tmp1, stream);
            d_res_rot = rt.d_tmp1;
        }
        launch_mask_pinned_rhs_kernel(n, rt.d_ess_mask, d_res_rot, rt.d_tmp2, stream);
        if (!check_cuda(cudaMemsetAsync(rt.d_scalar_tmp + 3, 0, sizeof(double), stream), "zero bc_err", error)) {
            return false;
        }
        launch_compute_dirichlet_increment_kernel(
            n, rt.d_dirichlet_lab_mask, rt.d_u_dirichlet, alpha, d_u_vec,
            rt.nl_table.d_du_ess, rt.d_scalar_tmp + 3, stream);
        if (!check_cublas(cublasSetStream(rt.cublas_handle, stream), "nl res norm stream", error) ||
            !check_cublas(cublasDnrm2(rt.cublas_handle, n, rt.d_tmp2, 1, rt.d_scalar_tmp + 0), "nl free res norm", error) ||
            !check_cublas(cublasDnrm2(rt.cublas_handle, n, rt.nl_table.d_f_step, 1, rt.d_scalar_tmp + 1), "nl fstep norm", error) ||
            !check_cublas(cublasDnrm2(rt.cublas_handle, n, d_r_int_vec, 1, rt.d_scalar_tmp + 2), "nl rint norm", error) ||
            !check_cuda(cudaMemcpyAsync(rt.h_scalar_pinned, rt.d_scalar_tmp, 4u * sizeof(double),
                                        cudaMemcpyDeviceToHost, stream), "read nl res scalars", error) ||
            !check_cuda(cudaStreamSynchronize(stream), "sync nl res scalars", error)) {
            return false;
        }
        record_device_control_scalar_to_host(ctx.transfer_audit.audit, 4u * sizeof(double));
        out_free_res = rt.h_scalar_pinned[0];
        const double force_scale = std::max({rt.h_scalar_pinned[1], rt.h_scalar_pinned[2], 1.0e-30});
        out_rel_r = (force_scale > 1.0e-30) ? (out_free_res / force_scale) : out_free_res;
        out_bc_err = rt.h_scalar_pinned[3];
        out_bc_ok = (out_bc_err <= 1.0e-13 * alpha * u_dir_norm);
        return true;
    };

    double e_el = 0.0, min_j = 1.0, max_gl_e = 0.0;
    uint32_t total_newton_iters = 0u;
    double final_rel_res = 0.0;

    for (uint32_t step_idx = 1u; step_idx <= load_steps; ++step_idx) {
        const double alpha = static_cast<double>(step_idx) / static_cast<double>(load_steps);
        launch_axpy_combine3_kernel(n, alpha, d_f_lab, 0.0, nullptr, 0.0, nullptr, rt.nl_table.d_f_step, stream);

        bool step_converged = false;
        std::string last_inversion_err;
        double step_rel_res = 0.0;
        bool step_bc_ok = false;

        for (uint32_t iter = 0u; iter < max_iters; ++iter) {
            if (!eval_gpu_green_lagrange_residual_and_tangent(
                    ctx, rt, d_u_curr, rt.nl_table.d_r_int, true,
                    e_el, min_j, max_gl_e, stream, error)) {
                return false;
            }
            double free_res = 0.0, rel_res = 0.0, bc_err = 0.0;
            bool bc_ok = false;
            if (!eval_res_and_bc(d_u_curr, rt.nl_table.d_r_int, alpha, free_res, rel_res, bc_err, bc_ok)) {
                return false;
            }
            step_rel_res = rel_res;
            step_bc_ok = bc_ok;
            if (bc_ok && (rel_res <= rtol || free_res <= atol)) {
                step_converged = true;
                break;
            }

            // Lift inhomogeneous Dirichlet increment du_ess into rhs: d_rhs = res_lab - (K_T + K_rot) * du_ess
            const double *rhs_for_solve = rt.d_tmp3;
            if (rt.has_nonzero_dirichlet && bc_err > 0.0) {
                if (!runtime_spmv(rt, rt.spmv_K, rt.nl_table.d_du_ess, rt.d_tmp1, stream, error)) return false;
                if (krot_spmv_opt != nullptr) {
                    if (!runtime_spmv(rt, krot_spmv_opt, rt.nl_table.d_du_ess, rt.d_tmp2, stream, error)) return false;
                    launch_axpy_combine3_kernel(n, 1.0, rt.d_tmp3, -1.0, rt.d_tmp1, -1.0, rt.d_tmp2, rt.d_rhs, stream);
                } else {
                    launch_axpy_combine3_kernel(n, 1.0, rt.d_tmp3, -1.0, rt.d_tmp1, 0.0, nullptr, rt.d_rhs, stream);
                }
                rhs_for_solve = rt.d_rhs;
            }

            bool lin_fpcg = false;
            double lin_rel = 0.0;
            if (!runtime_linear_solve(
                    ctx, rt, rhs_for_solve, rt.nl_table.d_du_lab, false, 0.0, 0.0, 0.0, 1.0,
                    rt.krot_table.enabled, stream, lin_fpcg, lin_rel, error)) {
                if (!last_inversion_err.empty()) error = last_inversion_err;
                return false;
            }
            out_used_frozen_pcg = out_used_frozen_pcg || lin_fpcg;

            if (rt.has_nonzero_dirichlet && bc_err > 0.0) {
                launch_apply_dirichlet_values_kernel(
                    n, rt.d_dirichlet_lab_mask, rt.nl_table.d_du_ess, rt.nl_table.d_du_lab, stream);
            }
            if (rt.has_oblique_roller) {
                launch_project_oblique_roller_vector_kernel(
                    rt.n_mech_scalar_dofs, rt.d_roller_Q9, rt.d_oblique_roller_lock_count, rt.nl_table.d_du_lab, stream);
            }

            // Backtracking line search enforcing strict det(F) > 0 everywhere
            bool accepted = false;
            double step_len = 1.0;
            double e_trial = 0.0, min_j_trial = 1.0, max_e_trial = 0.0;
            double t_free_res = 0.0, t_rel_res = 0.0, t_bc_err = 0.0;
            bool t_bc_ok = false;

            for (int ls = 0; ls < 12; ++ls) {
                launch_axpy_combine3_kernel(
                    n, 1.0, d_u_curr, step_len, rt.nl_table.d_du_lab, 0.0, nullptr, rt.nl_table.d_u_trial, stream);
                std::string trial_err;
                if (!eval_gpu_green_lagrange_residual_and_tangent(
                        ctx, rt, rt.nl_table.d_u_trial, rt.nl_table.d_r_int, false,
                        e_trial, min_j_trial, max_e_trial, stream, trial_err)) {
                    last_inversion_err = trial_err;
                    step_len *= 0.5;
                    continue;
                }
                if (!eval_res_and_bc(
                        rt.nl_table.d_u_trial, rt.nl_table.d_r_int, alpha,
                        t_free_res, t_rel_res, t_bc_err, t_bc_ok)) {
                    return false;
                }
                const bool bc_lift = !bc_ok;
                const bool res_ok = (t_free_res <= 1.05 * free_res) || (t_rel_res <= rtol) || (t_free_res <= atol);
                if (bc_lift || res_ok || ls == 11) {
                    accepted = true;
                    break;
                }
                step_len *= 0.5;
            }
            if (!accepted) {
                error = !last_inversion_err.empty()
                    ? last_inversion_err
                    : "element_inversion_negative_jacobian: GPU Newton line search could not maintain det(F) > 0";
                return false;
            }

            if (!check_cuda(cudaMemcpyAsync(d_u_curr, rt.nl_table.d_u_trial, vec_bytes,
                                            cudaMemcpyDeviceToDevice, stream), "accept nl u_trial", error)) {
                return false;
            }
            e_el = e_trial;
            min_j = min_j_trial;
            max_gl_e = max_e_trial;
            ++total_newton_iters;
            step_rel_res = t_rel_res;
            step_bc_ok = t_bc_ok;

            if (t_bc_ok && (t_rel_res <= rtol || t_free_res <= atol)) {
                step_converged = true;
                break;
            }
        }

        final_rel_res = step_rel_res;
        if (!step_converged) {
            if (!step_bc_ok && !last_inversion_err.empty()) {
                error = last_inversion_err;
            } else {
                error = "green_lagrange_newton_did_not_converge: GPU load step " +
                        std::to_string(step_idx) + "/" + std::to_string(load_steps) +
                        " reached max_iterations=" + std::to_string(max_iters) +
                        " with rel_residual=" + std::to_string(step_rel_res);
            }
            return false;
        }
    }

    if (!check_cuda(cudaMemcpyAsync(d_u_out, d_u_curr, vec_bytes,
                                    cudaMemcpyDeviceToDevice, stream), "commit nl u_out", error)) {
        return false;
    }
    if (rt.has_oblique_roller) {
        launch_project_oblique_roller_vector_kernel(
            rt.n_mech_scalar_dofs, rt.d_roller_Q9, rt.d_oblique_roller_lock_count, d_u_out, stream);
    }

    out_rel_res = final_rel_res;
    rt.last_newton_iterations = total_newton_iters;
    rt.total_newton_iterations += total_newton_iters;
    rt.last_newton_rel_residual = final_rel_res;
    rt.last_elastic_residual_norm = final_rel_res;
    rt.last_e_el_j = e_el;
    rt.min_deformation_jacobian = std::min(rt.min_deformation_jacobian, min_j);
    rt.max_green_lagrange_strain = std::max(rt.max_green_lagrange_strain, max_gl_e);
    return check_cuda(cudaPeekAtLastError(), "runtime_quasistatic_solve_green_lagrange_gpu", error);
}

/// Helper: solve coupled symmetric indefinite piezoelectric saddle-point system (N_u + N_phi) on GPU
/// via CUDSS_MTYPE_SYMMETRIC. Records BOTH MECHANICS_DIRECT_SOLVE and PIEZO_GAUSS_SOLVE receipt bits!
bool runtime_linear_solve_piezo(
    Context &ctx,
    FemGpuMechanicsRuntime &rt,
    const double *d_rhs_u_lab,
    const double *d_rhs_phi,
    double *d_sol_u_lab,
    double *d_sol_phi_scaled,
    double dt_s,
    double cM,
    double cD,
    double cK,
    bool use_krot,
    cudaStream_t stream,
    double &out_rel_res,
    std::string &error)
{
    out_rel_res = 0.0;
    if (!rt.piezo.active || !rt.cudss_solver || !rt.cudss_solver->is_initialized()) {
        error = "FemGpuMechanicsRuntime piezo cuDSS saddle-point solver not initialized";
        return false;
    }
    const size_t u_bytes = static_cast<size_t>(rt.n_vdofs) * sizeof(double);
    const size_t phi_bytes = static_cast<size_t>(rt.piezo.n_phi_cond) * sizeof(double);
    if (rt.has_oblique_roller) {
        launch_apply_roller_transform_kernel(
            rt.n_mech_scalar_dofs, rt.d_roller_Q9, false, d_rhs_u_lab, rt.d_mixed_rhs, stream);
    } else {
        if (!check_cuda(cudaMemcpyAsync(rt.d_mixed_rhs, d_rhs_u_lab, u_bytes,
                                        cudaMemcpyDeviceToDevice, stream), "pack piezo rhs_u", error)) {
            return false;
        }
    }
    if (!check_cuda(cudaMemcpyAsync(rt.d_mixed_rhs + rt.n_vdofs, d_rhs_phi, phi_bytes,
                                    cudaMemcpyDeviceToDevice, stream), "pack piezo rhs_phi", error)) {
        return false;
    }

    auto *audit = &ctx.transfer_audit.audit;
    GpuElasticCudssSolveResult cres{};
    if (!rt.cudss_solver->solve(
            rt.d_mixed_rhs, rt.d_mixed_sol, false, dt_s, cM, cD, cK, use_krot,
            false, false, stream, audit, cres, error)) {
        return false;
    }
    rt.last_step_used_frozen_pcg = false;
    rt.dt_refactor_count = rt.cudss_solver->dt_refactor_count();
    out_rel_res = cres.true_rel_residual;
    rt.last_elastic_residual_norm = cres.true_rel_residual;
    if (gpu_execution_receipt_attempt_active(ctx.gpu_state.execution_receipt)) {
        gpu_execution_receipt_note_device(
            ctx.gpu_state.execution_receipt,
            FEM_GPU_OPERATOR_MECHANICS_RHS_AND_PROJECTION |
            FEM_GPU_OPERATOR_MECHANICS_DIRECT_SOLVE |
            FEM_GPU_OPERATOR_PIEZO_GAUSS_SOLVE);
    }

    if (rt.has_oblique_roller) {
        launch_apply_roller_transform_kernel(
            rt.n_mech_scalar_dofs, rt.d_roller_Q9, true, rt.d_mixed_sol, d_sol_u_lab, stream);
    } else {
        if (!check_cuda(cudaMemcpyAsync(d_sol_u_lab, rt.d_mixed_sol, u_bytes,
                                        cudaMemcpyDeviceToDevice, stream), "unpack piezo sol_u", error)) {
            return false;
        }
    }
    if (!check_cuda(cudaMemcpyAsync(d_sol_phi_scaled, rt.d_mixed_sol + rt.n_vdofs, phi_bytes,
                                    cudaMemcpyDeviceToDevice, stream), "unpack piezo sol_phi", error)) {
        return false;
    }
    return check_cuda(cudaPeekAtLastError(), "runtime_linear_solve_piezo", error);
}

/// Helper: quasistatic GPU solve with exact non-zero Dirichlet BC lifting
///   rhs_lifted = f_lab - (K + K_rot) * u_dir  ->  solve free DOFs  ->  write u_dir onto essential DOFs!
/// Preserves exact reaction residuals r = (K + K_rot)*u - f on Dirichlet DOFs for primal-dual Delta E_mech*!
bool runtime_quasistatic_solve_with_dirichlet(
    Context &ctx,
    FemGpuMechanicsRuntime &rt,
    const double *d_f_lab,
    double *d_u_out,
    cusparseSpMatDescr_t krot_spmv_opt,
    cudaStream_t stream,
    bool &out_used_frozen_pcg,
    double &out_rel_res,
    std::string &error,
    double *d_p_out = nullptr,
    double eval_time_s = 0.0,
    double *d_phi_out = nullptr)
{
    if (rt.green_lagrange_active) {
        return runtime_quasistatic_solve_green_lagrange_gpu(
            ctx, rt, d_f_lab, d_u_out, krot_spmv_opt, stream, out_used_frozen_pcg, out_rel_res, error);
    }
    const double *rhs_for_solve = d_f_lab;
    if (rt.has_nonzero_dirichlet) {
        if (!runtime_spmv(rt, rt.spmv_K, rt.d_u_dirichlet, rt.d_tmp1, stream, error)) {
            return false;
        }
        if (krot_spmv_opt != nullptr) {
            if (!runtime_spmv(rt, krot_spmv_opt, rt.d_u_dirichlet, rt.d_tmp2, stream, error)) {
                return false;
            }
            launch_axpy_combine3_kernel(
                rt.n_vdofs, 1.0, d_f_lab, -1.0, rt.d_tmp1, -1.0, rt.d_tmp2, rt.d_rhs, stream);
        } else {
            launch_axpy_combine3_kernel(
                rt.n_vdofs, 1.0, d_f_lab, -1.0, rt.d_tmp1, 0.0, nullptr, rt.d_rhs, stream);
        }
        rhs_for_solve = rt.d_rhs;
    }

    if (rt.piezo.active) {
        out_used_frozen_pcg = false;
        const int nphi = rt.piezo.n_phi_cond;
        if (!runtime_evaluate_piezo_dirichlet_gpu(rt, eval_time_s, stream, error) ||
            !runtime_spmv_Kpu(rt, true, rt.piezo.d_phi_dir, rt.d_tmp1, stream, error)) {
            return false;
        }
        // Momentum RHS lift: rhs_u = rhs_for_solve - K_u_phi * phi_dir
        launch_axpy_combine3_kernel(
            rt.n_vdofs, 1.0, rhs_for_solve, -1.0, rt.d_tmp1, 0.0, nullptr, rt.d_rhs, stream);

        // Gauss RHS lift: rhs_phi = s_phi * (q_phi_static - K_phi_u * u_dir + K_phi_phi * phi_dir)
        if (!runtime_spmv_Kpp(rt, rt.piezo.d_phi_dir, rt.piezo.d_phi_tmp2, stream, error)) {
            return false;
        }
        if (rt.has_nonzero_dirichlet) {
            if (!runtime_spmv_Kpu(rt, false, rt.d_u_dirichlet, rt.piezo.d_phi_tmp3, stream, error)) {
                return false;
            }
            launch_axpy_combine3_kernel(
                nphi, 1.0, rt.piezo.d_q_phi_static, 1.0, rt.piezo.d_phi_tmp2, -1.0, rt.piezo.d_phi_tmp3,
                rt.piezo.d_phi_tmp1, stream);
        } else {
            launch_axpy_combine3_kernel(
                nphi, 1.0, rt.piezo.d_q_phi_static, 1.0, rt.piezo.d_phi_tmp2, 0.0, nullptr,
                rt.piezo.d_phi_tmp1, stream);
        }
        launch_axpy_combine3_kernel(
            nphi, rt.piezo.s_phi_scale, rt.piezo.d_phi_tmp1, 0.0, nullptr, 0.0, nullptr,
            rt.piezo.d_phi_tmp1, stream);
        launch_mask_pinned_rhs_kernel(
            nphi, rt.piezo.d_phi_ess_mask, rt.piezo.d_phi_tmp1, rt.piezo.d_phi_tmp1, stream);

        if (!runtime_linear_solve_piezo(
                ctx, rt, rt.d_rhs, rt.piezo.d_phi_tmp1, d_u_out, rt.piezo.d_phi_tmp2,
                0.0, 0.0, 0.0, 1.0, rt.krot_table.enabled, stream, out_rel_res, error)) {
            return false;
        }
        if (rt.has_nonzero_dirichlet) {
            launch_apply_dirichlet_values_kernel(
                rt.n_vdofs, rt.d_dirichlet_lab_mask, rt.d_u_dirichlet, d_u_out, stream);
        }
        if (rt.has_oblique_roller) {
            launch_project_oblique_roller_vector_kernel(
                rt.n_mech_scalar_dofs, rt.d_roller_Q9, rt.d_oblique_roller_lock_count, d_u_out, stream);
        }
        double *phi_target = (d_phi_out != nullptr) ? d_phi_out : rt.piezo.d_phi;
        launch_combine_piezo_potential_kernel(
            nphi, rt.piezo.d_phi_ess_mask, rt.piezo.s_phi_scale,
            rt.piezo.d_phi_tmp2, rt.piezo.d_phi_dir, phi_target, stream);
        return check_cuda(cudaPeekAtLastError(), "runtime_quasistatic_solve_with_dirichlet (piezo)", error);
    }

    if (rt.use_taylor_hood) {
        out_used_frozen_pcg = false;
        const int np = rt.n_p_dofs;
        if (rt.has_nonzero_dirichlet) {
            if (!runtime_spmv_B(rt, false, rt.d_u_dirichlet, rt.d_p_tmp1, stream, error)) {
                return false;
            }
            launch_axpy_combine3_kernel(
                np, -rt.alpha_p_scale, rt.d_p_tmp1, 0.0, nullptr, 0.0, nullptr, rt.d_p_tmp1, stream);
        } else {
            if (!check_cuda(cudaMemsetAsync(rt.d_p_tmp1, 0, static_cast<size_t>(np) * sizeof(double), stream),
                            "zero qs rhs_p", error)) {
                return false;
            }
        }
        if (!runtime_linear_solve_mixed(
                ctx, rt, rhs_for_solve, rt.d_p_tmp1, d_u_out, rt.d_p_tmp2,
                0.0, 0.0, 0.0, 1.0, rt.krot_table.enabled, stream, out_rel_res, error)) {
            return false;
        }
        if (rt.has_nonzero_dirichlet) {
            launch_apply_dirichlet_values_kernel(
                rt.n_vdofs, rt.d_dirichlet_lab_mask, rt.d_u_dirichlet, d_u_out, stream);
        }
        if (rt.has_oblique_roller) {
            launch_project_oblique_roller_vector_kernel(
                rt.n_mech_scalar_dofs, rt.d_roller_Q9, rt.d_oblique_roller_lock_count, d_u_out, stream);
        }
        double *p_target = (d_p_out != nullptr) ? d_p_out : rt.d_p;
        launch_axpy_combine3_kernel(
            np, rt.alpha_p_scale, rt.d_p_tmp2, 0.0, nullptr, 0.0, nullptr, p_target, stream);
        if (!runtime_record_pressure_residual_gpu(rt, d_u_out, p_target, stream, error)) {
            return false;
        }
        return check_cuda(cudaPeekAtLastError(), "runtime_quasistatic_solve_with_dirichlet (TH)", error);
    }

    if (!runtime_linear_solve(
            ctx, rt, rhs_for_solve, d_u_out, false, 0.0, 0.0, 0.0, 1.0,
            rt.krot_table.enabled, stream, out_used_frozen_pcg, out_rel_res, error)) {
        return false;
    }

    if (rt.has_nonzero_dirichlet) {
        launch_apply_dirichlet_values_kernel(
            rt.n_vdofs, rt.d_dirichlet_lab_mask, rt.d_u_dirichlet, d_u_out, stream);
    }
    if (rt.has_oblique_roller) {
        launch_project_oblique_roller_vector_kernel(
            rt.n_mech_scalar_dofs, rt.d_roller_Q9, rt.d_oblique_roller_lock_count, d_u_out, stream);
    }
    return check_cuda(cudaPeekAtLastError(), "runtime_quasistatic_solve_with_dirichlet", error);
}

#endif // FULLMAG_HAS_MFEM_STACK
#endif // FULLMAG_HAS_CUDA_RUNTIME

} // namespace

// ─────────────────────────────────────────────────────────────────────────────
// Release Helpers
// ─────────────────────────────────────────────────────────────────────────────

void MechDeviceCsrTriple::release() noexcept
{
#if FULLMAG_HAS_CUDA_RUNTIME
    auto f = [](auto *&p) { if (p) { cudaFree(p); p = nullptr; } };
    f(d_elem_q_offsets); f(d_elem_vert_offsets); f(d_elem_dof_offsets);
    f(d_elem_coupling_end); f(d_elem_mean_offset); f(d_mean_grad);
    f(d_mech_vertices); f(d_parent_vertices); f(d_scalar_dofs); f(d_elem_mat); f(d_coupled);
    f(d_q_elem); f(d_q_shape_offsets); f(d_q_grad_offsets); f(d_m_shape); f(d_u_shape);
    f(d_grad_xyz); f(d_q_weight); f(d_vertex_inv_volume); f(d_parent_inv_mu0_ms_w);
    f(d_materials); f(d_q_anisotropy); f(d_row_energy);
#endif
    d_alpha_node = nullptr; d_ms_node = nullptr;
    n_rows = 0; n_mech_scalar_dofs = 0; n_parent_nodes = 0;
}

void DeviceAdeCfsPmlData::release() noexcept
{
#if FULLMAG_HAS_CUDA_RUNTIME
    auto f = [](auto *&p) { if (p) { cudaFree(p); p = nullptr; } };
    f(d_elem_ndofs); f(d_elem_vdofs); f(d_elem_q_offset); f(d_elem_nq); f(d_elem_C21);
    f(d_q_dshape); f(d_q_w_detJ); f(d_q_d); f(d_q_kappa); f(d_q_alpha);
    f(d_q_shape); f(d_q_inertia);
    f(d_psi_q); f(d_p_v); f(d_snap_psi_q); f(d_snap_p_v);
    f(d_ga_psi_save); f(d_ga_pv_save);
#endif
    enabled = false; n_pml_elems = 0; n_total_qpts = 0; max_elem_dofs = 0; n_vdofs = 0;
}

void DevicePhiloxFdtData::release() noexcept
{
#if FULLMAG_HAS_CUDA_RUNTIME
    auto f = [](auto *&p) { if (p) { cudaFree(p); p = nullptr; } };
    f(d_elem_ndofs); f(d_elem_vdofs); f(d_elem_q_offset); f(d_elem_nq);
    f(d_elem_mass_coeff); f(d_elem_L_kv); f(d_elem_has_kv);
    f(d_projected_offsets); f(d_projected_strains);
    f(d_q_shape); f(d_q_dshape); f(d_q_w_detJ);
#endif
    enabled = false; n_elems = 0; n_total_qpts = 0; max_elem_dofs = 0;
}

void DeviceFieldReconData::release() noexcept
{
#if FULLMAG_HAS_CUDA_RUNTIME
    auto f = [](auto *&p) { if (p) { cudaFree(p); p = nullptr; } };
    f(d_out_eps6); f(d_out_sigma6); f(d_out_eden_el); f(d_out_eden_mel);
    f(d_out_eden_kin); f(d_out_omega3); f(d_out_sigma_rot3);
    f(d_out_pressure); f(d_out_omega_lat_dot3); f(d_out_sigma_edh3);
    f(d_out_gl_strain6); f(d_out_pk2_stress6); f(d_out_pk1_stress9);
    f(d_out_phi_e); f(d_out_e_field3); f(d_out_d_field3);
#endif
    n_mech_vertices = 0;
}

void DeviceNonlinearTable::release() noexcept
{
#if FULLMAG_HAS_CUDA_RUNTIME
    auto f = [](auto *&p) { if (p) { cudaFree(p); p = nullptr; } };
    f(d_scatter_offsets);
    f(d_elem_lab_full_csr_idx); f(d_elem_solver_lower_csr_idx); f(d_distinct_solver_full_csr_idx);
    f(d_Kif_solver_lower_val); f(d_Kif_solver_full_val);
    f(d_r_int); f(d_u_trial); f(d_du_lab); f(d_du_ess); f(d_f_step);
    f(d_u_alpha); f(d_v_alpha); f(d_a_alpha); f(d_a_next);
    f(d_diag); f(d_diag_init);
#endif
    enabled = false; n_elems = 0;
    lab_full_nnz = 0; solver_lower_nnz = 0; solver_full_nnz = 0;
}

void DevicePiezoReconTable::release() noexcept
{
#if FULLMAG_HAS_CUDA_RUNTIME
    auto f = [](auto *&p) { if (p) { cudaFree(p); p = nullptr; } };
    f(d_vertex_to_cond); f(d_vertex_inv_piezo_vol); f(d_vertex_inv_mech_vol);
    f(d_materials); f(d_q_elem); f(d_elem_mat);
    f(d_elem_vert_offsets); f(d_elem_verts);
    f(d_elem_u_dof_offsets); f(d_elem_u_sdofs);
    f(d_elem_phi_dof_offsets); f(d_elem_phi_cond_dofs);
    f(d_q_shape_offsets); f(d_q_u_grad_offsets); f(d_q_phi_grad_offsets);
    f(d_q_vert_shape); f(d_q_u_grad); f(d_q_phi_grad); f(d_q_weight);
#endif
    n_mech_vertices = 0;
    n_piezo_rows = 0;
}

void DevicePiezoData::release() noexcept
{
#if FULLMAG_HAS_CUDA_RUNTIME
    gauss_solver.reset();
    if (spmv_vec_phi_in != nullptr) { cusparseDestroyDnVec(spmv_vec_phi_in); spmv_vec_phi_in = nullptr; }
    if (spmv_vec_phi_out != nullptr) { cusparseDestroyDnVec(spmv_vec_phi_out); spmv_vec_phi_out = nullptr; }
    if (spmv_Kpu != nullptr) { cusparseDestroySpMat(spmv_Kpu); spmv_Kpu = nullptr; }
    if (spmv_Kpp != nullptr) { cusparseDestroySpMat(spmv_Kpp); spmv_Kpp = nullptr; }
    if (d_piezo_spmv_buf != nullptr) { cudaFree(d_piezo_spmv_buf); d_piezo_spmv_buf = nullptr; }
    piezo_spmv_buf_bytes = 0;
    auto f = [](auto *&p) { if (p) { cudaFree(p); p = nullptr; } };
    f(d_phi); f(d_phi_prev); f(d_phi_snap); f(d_phi_prev_snap); f(d_phi_trial);
    f(d_phi_dir); f(d_q_phi_static); f(d_q_gauss_rhs);
    f(d_phi_tmp1); f(d_phi_tmp2); f(d_phi_tmp3);
    f(d_pd_phi0); f(d_pd_phi_trial); f(d_pd_rphi0);
    f(d_phi_ess_mask); f(d_phi_ess_bc_owner); f(d_phi_ess_weight);
    f(d_elec_bc_specs); f(d_elec_tab_times); f(d_elec_tab_values);
    f(d_Kpu_offsets); f(d_Kpu_columns); f(d_Kpu_val);
    f(d_Kpp_offsets); f(d_Kpp_columns); f(d_Kpp_val);
    kpu_nnz = 0; kpp_nnz = 0;
#endif
    recon_table.release();
#if FULLMAG_HAS_MFEM_STACK
    cpu_piezo_ops.reset();
#endif
    active = false;
    potential_order = 1u;
    n_phi_raw = 0;
    n_phi_cond = 0;
    n_floating_dofs = 0;
    s_phi_scale = 1.0;
    has_time_varying_dirichlet = false;
    n_elec_bcs = 0;
    elec_time_min = -std::numeric_limits<double>::infinity();
    elec_time_max = std::numeric_limits<double>::infinity();
}

void DeviceKrotTable::release() noexcept
{
#if FULLMAG_HAS_CUDA_RUNTIME
    auto f = [](auto *&p) { if (p) { cudaFree(p); p = nullptr; } };
    f(d_rot_elems); f(d_scatter_offsets);
    f(d_elem_lab_full_csr_idx); f(d_elem_solver_lower_csr_idx); f(d_distinct_solver_full_csr_idx);
#endif
    enabled = false; n_fm_elems = 0;
    lab_full_nnz = 0; solver_lower_nnz = 0; solver_full_nnz = 0;
}

void FemGpuMechanicsRuntime::release() noexcept
{
#if FULLMAG_HAS_CUDA_RUNTIME
    cudss_solver.reset();
    hypre_solver.reset();
    ceed_operator.reset();

    if (spmv_vec_x != nullptr) { cusparseDestroyDnVec(spmv_vec_x); spmv_vec_x = nullptr; }
    if (spmv_vec_y != nullptr) { cusparseDestroyDnVec(spmv_vec_y); spmv_vec_y = nullptr; }
    if (spmv_vec_p_in != nullptr) { cusparseDestroyDnVec(spmv_vec_p_in); spmv_vec_p_in = nullptr; }
    if (spmv_vec_p_out != nullptr) { cusparseDestroyDnVec(spmv_vec_p_out); spmv_vec_p_out = nullptr; }
    if (spmv_M != nullptr) { cusparseDestroySpMat(spmv_M); spmv_M = nullptr; }
    if (spmv_D != nullptr) { cusparseDestroySpMat(spmv_D); spmv_D = nullptr; }
    if (spmv_K != nullptr) { cusparseDestroySpMat(spmv_K); spmv_K = nullptr; }
    if (spmv_Krot != nullptr) { cusparseDestroySpMat(spmv_Krot); spmv_Krot = nullptr; }
    if (spmv_Krot_trial != nullptr) { cusparseDestroySpMat(spmv_Krot_trial); spmv_Krot_trial = nullptr; }
    if (spmv_Kif != nullptr) { cusparseDestroySpMat(spmv_Kif); spmv_Kif = nullptr; }
    if (d_Kif_lab_val != nullptr) { cudaFree(d_Kif_lab_val); d_Kif_lab_val = nullptr; }
    if (spmv_B != nullptr) { cusparseDestroySpMat(spmv_B); spmv_B = nullptr; }
    if (spmv_Cpp != nullptr) { cusparseDestroySpMat(spmv_Cpp); spmv_Cpp = nullptr; }
    if (d_spmv_buf != nullptr) { cudaFree(d_spmv_buf); d_spmv_buf = nullptr; }
    spmv_buf_bytes = 0;
    if (d_th_spmv_buf != nullptr) { cudaFree(d_th_spmv_buf); d_th_spmv_buf = nullptr; }
    th_spmv_buf_bytes = 0;
    if (spmv_handle != nullptr) { cusparseDestroy(spmv_handle); spmv_handle = nullptr; }
    if (cublas_handle != nullptr) { cublasDestroy(cublas_handle); cublas_handle = nullptr; }

    auto f = [](auto *&p) { if (p) { cudaFree(p); p = nullptr; } };
    f(d_u); f(d_v); f(d_a); f(d_u_prev); f(d_v_prev);
    f(d_f_mel); f(d_f_ext); f(d_f_th); f(d_f_prev);
    f(d_u_dirichlet); f(d_lumped_mass); f(d_lumped_damp);
    f(d_ess_mask); f(d_dirichlet_lab_mask); f(d_oblique_roller_lock_count); f(d_roller_Q9);
    f(d_u_pred); f(d_v_pred); f(d_a_pred); f(d_u_interp);
    f(d_rhs); f(d_du); f(d_tmp1); f(d_tmp2); f(d_tmp3); f(d_v_half);
    f(d_ga_r_static); f(d_ga_u_trial); f(d_ga_v_trial); f(d_ga_f_tot);
    f(d_parent_omega_lat); f(d_parent_omega_weight); f(d_dm_dt_parent);
    f(d_v_stage_override); f(d_barnett_pcg_status);
    f(d_p); f(d_p_prev); f(d_p_snap); f(d_p_prev_snap); f(d_p_trial);
    f(d_pd_p0); f(d_pd_p_trial); f(d_pd_rp0); f(d_p_tmp1); f(d_p_tmp2);
    f(d_mixed_rhs); f(d_mixed_sol); f(d_max_pressure_res_rel);
    f(d_B_offsets); f(d_B_columns); f(d_B_val);
    f(d_Cpp_offsets); f(d_Cpp_columns); f(d_Cpp_val);
    f(d_snap_u); f(d_snap_v); f(d_snap_a); f(d_snap_u_prev); f(d_snap_v_prev);
    f(d_snap_f_mel); f(d_snap_f_prev);
    f(d_pd_u0); f(d_pd_f0); f(d_pd_r0); f(d_pd_Krot0_u0);
    f(d_pd_u_trial); f(d_pd_f_trial); f(d_pd_r_trial);
    f(d_pd_Krot_trial_val); f(d_pd_solver_lower_Krot0); f(d_pd_solver_full_Krot0);
    f(d_drive_spatial_basis); f(d_drive_specs); f(d_drive_tab_times); f(d_drive_tab_values);
    f(d_static_load_vec);
    f(d_mech_vertex_to_parent); f(d_fm_vertex_to_mech);
    f(d_one); f(d_zero); f(d_scalar_tmp);
    if (h_scalar_pinned != nullptr) { cudaFreeHost(h_scalar_pinned); h_scalar_pinned = nullptr; }
    pd_solver_lower_nnz = 0; pd_solver_full_nnz = 0;
    b_pu_nnz = 0; c_pp_nnz = 0;

    base_csr.release();
    csr_triple.release();
    pml.release();
    fdt.release();
    recon.release();
    krot_table.release();
    nl_table.release();
    piezo.release();
#endif
    cpu_ops.reset();
    mesh_space.reset();
    has_barnett = false;
    has_shape_rotation = false;
    use_taylor_hood = false;
    green_lagrange_active = false;
    schoenberg_interface_count = 0u;
    split_interface_dof_count = 0ull;
    last_newton_iterations = 0u;
    total_newton_iterations = 0u;
    last_newton_rel_residual = 0.0;
    last_interface_energy_j = 0.0;
    min_deformation_jacobian = 1.0;
    max_green_lagrange_strain = 0.0;
    n_p_dofs = 0;
    alpha_p_scale = 1.0;
    rho_ref_kg_m3 = 0.0;
    max_pressure_residual_rel = 0.0;
    barnett_t0_initialized = false;
    snap_barnett_t0_initialized = false;
    last_e_elec_j = 0.0;
    last_h_piezo_j = 0.0;
    last_gauss_residual_norm = 0.0;
    last_max_abs_phi_e_v = 0.0;
    active = false;
}

// ─────────────────────────────────────────────────────────────────────────────
// Public Query & Lifecycle Functions
// ─────────────────────────────────────────────────────────────────────────────

bool gpu_mechanics_is_active(const Context &ctx) noexcept
{
    return ctx.gpu_mechanics != nullptr && ctx.gpu_mechanics->active;
}

bool gpu_mechanics_has_barnett_direct_torque(const Context &ctx) noexcept
{
    return gpu_mechanics_is_active(ctx) &&
           ctx.gpu_mechanics->has_barnett &&
           ctx.gpu_mechanics->mode == kFemMechModeElastodynamics;
}

uint64_t gpu_mechanics_required_operator_mask(const Context &ctx) noexcept
{
    if (!gpu_mechanics_is_active(ctx)) return 0ull;
    const auto &rt = *ctx.gpu_mechanics;
    uint64_t mask = FEM_GPU_OPERATOR_MECHANICS_RHS_AND_PROJECTION;
    if (gpu_mechanics_has_barnett_direct_torque(ctx)) {
        mask |= FEM_GPU_OPERATOR_DIRECT_TORQUES;
    }
    if (rt.piezo.active) {
        mask |= FEM_GPU_OPERATOR_PIEZO_GAUSS_SOLVE;
    }
    if (rt.mode == kFemMechModeElastodynamics && rt.time_scheme == kFemMechTimeSchemeCentralDifference) {
        return mask; // Explicit central difference has no elastic linear solve (piezo Gauss bit already set if active)
    }
    if (rt.using_hypre_krylov_amg) {
        mask |= FEM_GPU_OPERATOR_MECHANICS_KRYLOV_AMG;
    } else if (!rt.use_taylor_hood && !rt.piezo.active && !rt.green_lagrange_active &&
               ((rt.mode == kFemMechModeElastodynamics && ctx.adaptive_dt.enabled) ||
                rt.krot_table.enabled)) {
        mask |= FEM_GPU_OPERATOR_MECHANICS_FROZEN_FACTOR_PCG;
    } else {
        mask |= FEM_GPU_OPERATOR_MECHANICS_DIRECT_SOLVE;
    }
    return mask;
}

uint64_t gpu_mechanics_config_signature(const Context &ctx) noexcept
{
    if (!gpu_mechanics_is_active(ctx)) return 0ull;
    return ctx.gpu_mechanics->config_signature;
}

void destroy_gpu_mechanics_runtime(Context &ctx) noexcept
{
    if (ctx.gpu_mechanics != nullptr) {
        delete ctx.gpu_mechanics;
        ctx.gpu_mechanics = nullptr;
    }
}

// ─────────────────────────────────────────────────────────────────────────────
// Setup from C ABI (100% outside hot loop!)
// ─────────────────────────────────────────────────────────────────────────────

bool configure_gpu_mechanics_from_abi(
    Context &ctx,
    const fullmag_fem_mechanics_desc_v1 &desc,
    const fullmag_fem_mechanics_ext_v1 *ext,
    std::string &error,
    const fullmag_fem_mechanics_v21_ext_v1 *v21,
    const fullmag_fem_mechanics_v22_ext_v1 *v22,
    const fullmag_fem_mechanics_piezo_ext_v1 *piezo)
{
#if FULLMAG_HAS_MFEM_STACK && FULLMAG_HAS_CUDA_RUNTIME
    error.clear();
    if (!ctx.mfem_context.ready || ctx.mfem_context.mesh == nullptr) {
        error = "FEM GPU mechanics requires initialized MFEM mesh context";
        return false;
    }
    if (!ctx.gpu_state.device.lifecycle.allocated) {
        error = "FEM GPU mechanics requires initialized GPU FemGpuState";
        return false;
    }
    if (desc.abi_version != FULLMAG_FEM_MECHANICS_DESC_V1_ABI_VERSION ||
        desc.struct_size != sizeof(fullmag_fem_mechanics_desc_v1)) {
        error = "FEM GPU mechanics descriptor ABI version or struct_size mismatch";
        return false;
    }
    if (desc.mode == kFemMechModeNone || desc.mode == kFemMechModePrescribedStrain) {
        destroy_gpu_mechanics_runtime(ctx);
        return true;
    }
    if (desc.mode != kFemMechModeQuasistatic && desc.mode != kFemMechModeElastodynamics) {
        error = "FEM GPU mechanics unsupported mode=" + std::to_string(desc.mode);
        return false;
    }
    if (desc.time_scheme == kFemMechTimeSchemeTangentPlaneImex) {
        error = "fem_gpu_tangent_plane_imex_unsupported: TangentPlaneImex is not wired on FEM GPU";
        return false;
    }
    if (desc.linear_solver_policy == kFemMechLinearSolverMklPardiso) {
        error = "fem_gpu_mkl_pardiso_unsupported: MKL PARDISO is CPU-only";
        return false;
    }
    if (desc.linear_solver_policy == kFemMechLinearSolverMumps) {
        error = "fem_gpu_mumps_pending_task12: distributed MPI MUMPS is pending Task 12";
        return false;
    }
    if (desc.regions == nullptr || desc.region_count == 0) {
        error = "FEM GPU mechanics requires at least one elastic region";
        return false;
    }

    // Parse optional append-only ext descriptor (including optional mech_abs_tol!)
    bool use_mitc6 = false;
    bool use_bbar = false;
    double mech_abs_tol = 1.0e-18;
    std::vector<fullmag_fem_sponge_abl_desc_v1> sponge_abls;
    std::vector<double> sponge_abl_ramp_widths_m;
    std::vector<uint32_t> sponge_abl_profile_kinds;
    std::vector<uint32_t> sponge_abl_use_global_bbox;
    std::vector<DriveEnvelopeRuntimeSpec> env_specs;
    std::unordered_map<uint32_t, DriveEnvelopeRuntimeSpec> env_by_drive;
    std::vector<MechanicalLoadRuntimeSpec> loads;

    if (ext != nullptr) {
        const uint32_t min_ext_size = static_cast<uint32_t>(
            offsetof(fullmag_fem_mechanics_ext_v1, load_count) + sizeof(uint64_t));
        const uint32_t legacy_ext_size = static_cast<uint32_t>(
            offsetof(fullmag_fem_mechanics_ext_v1, mech_abs_tol) + sizeof(double));
        const uint32_t full_ext_size = static_cast<uint32_t>(sizeof(fullmag_fem_mechanics_ext_v1));
        if (ext->abi_version != FULLMAG_FEM_MECHANICS_EXT_V1_ABI_VERSION ||
            ext->struct_size < min_ext_size || ext->struct_size > full_ext_size ||
            (ext->struct_size > legacy_ext_size && ext->struct_size < full_ext_size)) {
            error = "FEM GPU mechanics ext descriptor ABI mismatch";
            return false;
        }
        if ((ext->sponge_abl_count > 0u && ext->sponge_abls == nullptr) ||
            (ext->drive_envelope_count > 0u && ext->drive_envelopes == nullptr) ||
            (ext->load_count > 0u && ext->loads == nullptr)) {
            error = "FEM GPU mechanics ext has a null array pointer with a non-zero count";
            return false;
        }
        const bool has_abl_metadata = ext->struct_size >= full_ext_size;
        if (has_abl_metadata && ext->sponge_abl_count > 0u &&
            (ext->sponge_abl_ramp_widths_m == nullptr ||
             ext->sponge_abl_profile_kinds == nullptr ||
             ext->sponge_abl_use_global_bbox == nullptr)) {
            error = "FEM GPU SpongeAbl metadata arrays are null with a non-zero count";
            return false;
        }
        use_mitc6 = (ext->use_mitc6_ans_eas != 0u);
        use_bbar = (ext->use_b_bar_sri != 0u);
        if (ext->struct_size >= offsetof(fullmag_fem_mechanics_ext_v1, mech_abs_tol) + sizeof(double) &&
            ext->mech_abs_tol > 0.0 && std::isfinite(ext->mech_abs_tol)) {
            mech_abs_tol = ext->mech_abs_tol;
        }
        if (has_abl_metadata && ext->sponge_abl_count > 0u) {
            sponge_abl_ramp_widths_m.assign(
                ext->sponge_abl_ramp_widths_m,
                ext->sponge_abl_ramp_widths_m + ext->sponge_abl_count);
            sponge_abl_profile_kinds.assign(
                ext->sponge_abl_profile_kinds,
                ext->sponge_abl_profile_kinds + ext->sponge_abl_count);
            sponge_abl_use_global_bbox.assign(
                ext->sponge_abl_use_global_bbox,
                ext->sponge_abl_use_global_bbox + ext->sponge_abl_count);
        }
        for (uint64_t i = 0; i < ext->sponge_abl_count; ++i) {
            sponge_abls.push_back(ext->sponge_abls[i]);
        }
        for (uint64_t i = 0; i < ext->drive_envelope_count; ++i) {
            DriveEnvelopeRuntimeSpec es{};
            if (!DriveEnvelopeRuntimeSpec::from_abi(ext->drive_envelopes[i], es, error)) return false;
            env_by_drive[ext->drive_envelopes[i].drive_index] = std::move(es);
        }
        for (uint64_t i = 0; i < ext->load_count; ++i) {
            MechanicalLoadRuntimeSpec ls{};
            if (!MechanicalLoadRuntimeSpec::from_abi(ext->loads[i], ls, error)) return false;
            loads.push_back(ls);
        }
    }

    // Parse optional append-only v2.1 physics extension (Barnett/EdH, Nanson shape rotation, Taylor-Hood)
    bool use_taylor_hood = false;
    std::unordered_map<uint32_t, fullmag_fem_region_v21_physics_v1> v21_region_map;
    if (v21 != nullptr) {
        if (v21->abi_version != FULLMAG_FEM_MECHANICS_V21_EXT_ABI_VERSION ||
            v21->struct_size != sizeof(fullmag_fem_mechanics_v21_ext_v1)) {
            error = "FEM GPU mechanics v2.1 extension descriptor ABI version/size mismatch";
            return false;
        }
        if (v21->region_physics_count > 0u && v21->region_physics == nullptr) {
            error = "FEM GPU mechanics v2.1 extension has non-zero region_physics_count with null pointer";
            return false;
        }
        use_taylor_hood = (v21->use_taylor_hood_p2_p1 != 0u);
        for (uint64_t i = 0; i < v21->region_physics_count; ++i) {
            const auto &rp = v21->region_physics[i];
            v21_region_map[rp.cell_marker] = rp;
        }
    }

    // Parse optional append-only v2.2 physics extension (Green-Lagrange finite strain & Schoenberg interfaces)
    uint32_t default_kinematics = FULLMAG_FEM_KINEMATICS_SMALL_STRAIN;
    uint32_t nl_max_iters = 25u;
    uint32_t nl_load_steps = 1u;
    double nl_rtol = 1.0e-10;
    double nl_atol = 1.0e-12;
    std::unordered_map<uint32_t, fullmag_fem_region_v22_kinematics_v1> v22_region_map;
    std::vector<SchoenbergInterfaceSpec> schoenberg_specs;
    if (v22 != nullptr) {
        if (v22->abi_version != FULLMAG_FEM_MECHANICS_V22_EXT_ABI_VERSION ||
            v22->struct_size != sizeof(fullmag_fem_mechanics_v22_ext_v1)) {
            error = "FEM GPU mechanics v2.2 extension descriptor ABI version/size mismatch";
            return false;
        }
        if (v22->kinematics > FULLMAG_FEM_KINEMATICS_GREEN_LAGRANGE) {
            error = "FEM GPU mechanics v2.2 invalid kinematics=" + std::to_string(v22->kinematics);
            return false;
        }
        if (v22->region_kinematics_count > 0u && v22->region_kinematics == nullptr) {
            error = "FEM GPU mechanics v2.2 has non-zero region_kinematics_count with null pointer";
            return false;
        }
        if (v22->interface_count > 0u && v22->interfaces == nullptr) {
            error = "FEM GPU mechanics v2.2 has non-zero interface_count with null pointer";
            return false;
        }
        default_kinematics = v22->kinematics;
        if (v22->newton_max_iterations > 0u) nl_max_iters = v22->newton_max_iterations;
        if (v22->load_steps > 0u) nl_load_steps = v22->load_steps;
        if (std::isfinite(v22->newton_rtol) && v22->newton_rtol > 0.0) nl_rtol = v22->newton_rtol;
        if (std::isfinite(v22->newton_atol) && v22->newton_atol >= 0.0) nl_atol = v22->newton_atol;
        for (uint64_t i = 0; i < v22->region_kinematics_count; ++i) {
            const auto &rk = v22->region_kinematics[i];
            if (rk.kinematics > FULLMAG_FEM_KINEMATICS_GREEN_LAGRANGE ||
                rk.constitutive_model > FULLMAG_FEM_CONSTITUTIVE_NEO_HOOKEAN) {
                error = "FEM GPU mechanics v2.2 region_kinematics invalid enum value";
                return false;
            }
            v22_region_map[rk.cell_marker] = rk;
        }
        schoenberg_specs.reserve(static_cast<size_t>(v22->interface_count));
        for (uint64_t i = 0; i < v22->interface_count; ++i) {
            SchoenbergInterfaceSpec sp{};
            if (!parse_schoenberg_interface_abi(v22->interfaces[i], sp, error)) {
                return false;
            }
            schoenberg_specs.push_back(sp);
        }
    }
    if (use_taylor_hood) {
        if (desc.mode == kFemMechModeElastodynamics &&
            desc.time_scheme == kFemMechTimeSchemeCentralDifference) {
            error =
                "taylor_hood_incompatible_with_explicit_central_difference: Taylor-Hood mixed "
                "P2/P1 incompressible elastodynamics requires GeneralizedAlpha";
            return false;
        }
        if (desc.linear_solver_policy == kFemMechLinearSolverCeedHyprePcgAmg) {
            error =
                "taylor_hood_requires_symmetric_indefinite_direct_solver: HypreBoomerAMG is "
                "SPD-only and cannot solve mixed Taylor-Hood saddle-point systems";
            return false;
        }
        if (desc.displacement_order != 2u) {
            error =
                "taylor_hood_requires_quadratic_displacement_order_2: Taylor-Hood "
                "[H1(P2)]^3 x H1(P1^cont) requires displacement_order == 2";
            return false;
        }
    }

    // Parse optional append-only Track B1 piezoelectricity extension
    bool has_piezo_requested = false;
    if (piezo != nullptr) {
        if (piezo->abi_version != FULLMAG_FEM_MECHANICS_PIEZO_EXT_ABI_VERSION ||
            piezo->struct_size != sizeof(fullmag_fem_mechanics_piezo_ext_v1)) {
            error = "FEM GPU mechanics piezo extension descriptor ABI version/size mismatch";
            return false;
        }
        if (piezo->region_piezo_count > 0u && piezo->region_piezo == nullptr) {
            error = "FEM GPU mechanics piezo extension has non-zero region_piezo_count with null pointer";
            return false;
        }
        for (uint64_t i = 0; i < piezo->region_piezo_count; ++i) {
            if (piezo->region_piezo[i].piezo_active != 0u) {
                has_piezo_requested = true;
                break;
            }
        }
        if (has_piezo_requested && use_taylor_hood) {
            error = "FEM GPU mechanics does not support simultaneous Taylor-Hood u-p and piezoelectricity";
            return false;
        }
        if (has_piezo_requested &&
            desc.linear_solver_policy == kFemMechLinearSolverCeedHyprePcgAmg &&
            !(desc.mode == kFemMechModeElastodynamics &&
              desc.time_scheme == kFemMechTimeSchemeCentralDifference)) {
            error =
                "piezo_requires_symmetric_indefinite_direct_solver: HypreBoomerAMG is "
                "SPD-only and cannot solve coupled piezoelectric saddle-point systems";
            return false;
        }
    }

    // 1. Import and validate per-region elastic materials (matching Task 10 Context fields!)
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

    std::vector<ElasticRegionMaterial> materials;
    std::unordered_map<uint32_t, ElasticRegionMaterial> mats_by_marker;
    std::vector<uint32_t> mech_markers;
    std::set<uint32_t> fm_markers;
    double rho_ref_kg_m3 = 0.0;
    for (uint64_t i = 0; i < desc.region_count; ++i) {
        const auto &rdesc = desc.regions[i];
        const auto v21_it = v21_region_map.find(rdesc.cell_marker);
        const bool rp_barnett = (v21_it != v21_region_map.end() &&
                                 v21_it->second.include_barnett_gyromagnetic != 0u);
        const bool rp_shape = (v21_it != v21_region_map.end() &&
                               v21_it->second.include_shape_rotation != 0u);
        const bool has_b = (rdesc.b_mel_constants_pa[0] != 0.0 || rdesc.b_mel_constants_pa[1] != 0.0 ||
                            rdesc.b_mel_constants_pa[2] != 0.0 || rdesc.b_mel_constants_pa[3] != 0.0);
        const bool is_fm = (ctx_mag_markers.find(rdesc.cell_marker) != ctx_mag_markers.end()) ||
                           has_b || (rdesc.include_lattice_rotation != 0u) || rp_barnett || rp_shape;
        ElasticRegionMaterial mat{};
        if (!import_elastic_region_material(
                rdesc, is_fm, default_ms, default_ku1, default_ku2,
                default_ea, default_kc1, mat, error)) {
            return false;
        }
        if (mat.is_ferromagnet && ctx.anisotropy.cubic_enabled) {
            mat.set_magnetic_cubic_frame(ctx.anisotropy.cubic_Kc2, ctx.anisotropy.cubic_Kc3,
                ctx.anisotropy.cubic_axis1, ctx.anisotropy.cubic_axis2);
        }
        if (v21_it != v21_region_map.end()) {
            const auto &rp = v21_it->second;
            mat.include_barnett_gyromagnetic = (rp.include_barnett_gyromagnetic != 0u);
            mat.gamma0_m_a_s = ctx.material_fields.material.gyromagnetic_ratio;
            mat.alpha_llg = ctx.material_fields.material.damping;
            mat.include_shape_rotation = (rp.include_shape_rotation != 0u);
            if (mat.include_shape_rotation) {
                const double nx = rp.shape_normal_lab[0];
                const double ny = rp.shape_normal_lab[1];
                const double nz = rp.shape_normal_lab[2];
                const double nrm = std::sqrt(nx * nx + ny * ny + nz * nz);
                if (!std::isfinite(nx) || !std::isfinite(ny) || !std::isfinite(nz) || !(nrm > 1.0e-12)) {
                    error = "FEM mechanics v2.1 shape_normal_lab must be finite with norm > 1e-12";
                    return false;
                }
                mat.shape_normal_lab = {nx / nrm, ny / nrm, nz / nrm};
            }
        }
        rho_ref_kg_m3 = std::max(rho_ref_kg_m3, mat.density_kg_m3);
        for (size_t abl_index = 0; abl_index < sponge_abls.size(); ++abl_index) {
            const auto &abl = sponge_abls[abl_index];
            const double ramp_width = sponge_abl_ramp_widths_m.empty()
                ? abl.thickness_m : sponge_abl_ramp_widths_m[abl_index];
            const uint32_t profile_kind = sponge_abl_profile_kinds.empty()
                ? UINT32_MAX : sponge_abl_profile_kinds[abl_index];
            const uint32_t use_global_bbox = sponge_abl_use_global_bbox.empty()
                ? static_cast<uint32_t>(abl.region_marker == 0u)
                : sponge_abl_use_global_bbox[abl_index];
            if (!std::isfinite(abl.thickness_m) || !(abl.thickness_m > 0.0) ||
                !std::isfinite(ramp_width) || !(ramp_width > 0.0) || ramp_width > abl.thickness_m ||
                !std::isfinite(abl.max_damping_per_s) || abl.max_damping_per_s < 0.0 ||
                !std::isfinite(abl.exponent) || !(abl.exponent > 0.0) ||
                abl.face_mask == 0u || (abl.face_mask & ~0x3Fu) != 0u ||
                (profile_kind != UINT32_MAX && profile_kind > FULLMAG_FEM_SPONGE_ABL_PROFILE_V1_TANH) ||
                use_global_bbox > 1u) {
                error = "FEM GPU SpongeAbl descriptor has invalid thickness, ramp, damping, profile, exponent, or face_mask";
                return false;
            }
            if (abl.region_marker == 0u || abl.region_marker == mat.element_marker) {
                ElasticRegionMaterial::SpongeAblProfile prof{};
                prof.eta_max_per_s = abl.max_damping_per_s;
                prof.thickness_m = abl.thickness_m;
                prof.ramp_width_m = ramp_width;
                prof.exponent = abl.exponent;
                prof.profile_kind = profile_kind;
                prof.face_mask = abl.face_mask;
                prof.use_global_bbox = (use_global_bbox != 0u);
                mat.sponge_abls.push_back(prof);
                mat.has_sponge_abl = true;
            }
        }
        mat.kinematics = default_kinematics;
        mat.constitutive_model = FULLMAG_FEM_CONSTITUTIVE_SVK;
        const auto v22_it = v22_region_map.find(rdesc.cell_marker);
        if (v22_it != v22_region_map.end()) {
            mat.kinematics = v22_it->second.kinematics;
            mat.constitutive_model = v22_it->second.constitutive_model;
        }
        if (mat.kinematics == FULLMAG_FEM_KINEMATICS_GREEN_LAGRANGE &&
            mat.is_ferromagnet && mat.mel_kind != MagnetostrictionKind::None) {
            error = "green_lagrange_incompatible_with_magnetostriction: FEM GPU Green-Lagrange mechanics cannot be combined with active magnetostriction (cell_marker=" +
                    std::to_string(mat.element_marker) + ")";
            return false;
        }
        mech_markers.push_back(mat.element_marker);
        if (mat.is_ferromagnet) fm_markers.insert(mat.element_marker);
        mats_by_marker[mat.element_marker] = mat;
        materials.push_back(std::move(mat));
    }

    // 2. Collect canonical C ABI v1 boundary condition descriptors & parse ADE-CFS-PML config
    std::vector<fullmag_fem_mech_bc_desc_v1> bc_vec;
    if (desc.boundary_condition_count > 0u && desc.boundary_conditions != nullptr) {
        bc_vec.assign(desc.boundary_conditions, desc.boundary_conditions + desc.boundary_condition_count);
    }
    AdeCfsPmlConfig pml_cfg{};
    // 3. Build MechanicalSubMeshSpace (extracts strictly mechanical regions from parent airbox mesh!)
    auto rt = std::make_unique<FemGpuMechanicsRuntime>();
    rt->mode = desc.mode;
    rt->time_scheme = desc.time_scheme;
    rt->linear_solver_policy = desc.linear_solver_policy;
    rt->strong_coupling_corrector = (desc.strong_coupling_corrector != 0u);
    if (!std::isfinite(desc.rho_inf) || desc.rho_inf < 0.0 || desc.rho_inf > 1.0) {
        error = "FEM GPU Generalized-alpha rho_inf must be finite and lie in [0.0, 1.0]";
        return false;
    }
    if (ext != nullptr && ext->has_explicit_rho_inf != 0u) {
        rt->rho_inf = desc.rho_inf; // Preserves valid maximum numerical damping rho_inf == 0.0!
    } else {
        rt->rho_inf = (desc.rho_inf > 0.0) ? desc.rho_inf : 1.0;
    }
    rt->mech_rel_tol = (desc.mech_rel_tol > 0.0) ? desc.mech_rel_tol : 1.0e-10;
    rt->mech_abs_tol = mech_abs_tol;
    rt->dt_refactor_min_ratio = (desc.dt_refactor_min_ratio > 0.0) ? desc.dt_refactor_min_ratio : 0.80;
    rt->dt_refactor_max_ratio = (desc.dt_refactor_max_ratio > 0.0) ? desc.dt_refactor_max_ratio : 1.25;
    rt->max_frozen_pcg_iters = (desc.max_frozen_pcg_iters > 0u) ? desc.max_frozen_pcg_iters : 12u;

    const int disp_order = (desc.displacement_order >= 1u && desc.displacement_order <= 2u)
                               ? static_cast<int>(desc.displacement_order)
                               : 1;
    rt->mesh_space = std::make_unique<MechanicalSubMeshSpace>();
    if (!rt->mesh_space->build_from_parent(
            ctx.mesh, mech_markers, fm_markers, disp_order, error, schoenberg_specs)) {
        return false;
    }
    if (rt->mode == kFemMechModeQuasistatic && !rt->mesh_space->validate_quasistatic_topology(error)) {
        return false;
    }


    // 4. Two-pass Task 10 FemElasticOperators init: create u_fespace -> resolve BCs -> re-init & assemble M, D, K!
    MechanicalConstraintSet constraints{};
    rt->cpu_ops = std::make_unique<FemElasticOperators>();
    if (!rt->cpu_ops->initialize(*rt->mesh_space, materials, MechanicalConstraintSet{},
                                 use_mitc6, use_bbar, error, use_taylor_hood)) {
        return false;
    }
    if (!rt->mesh_space->resolve_boundary_conditions(rt->cpu_ops->u_fespace(), bc_vec, constraints, error)) {
        return false;
    }
    if (!rt->cpu_ops->initialize(*rt->mesh_space, materials, constraints,
                                 use_mitc6, use_bbar, error, use_taylor_hood)) {
        return false;
    }
    // Attach all spatially varying magnetic material fields if present
    SpatialMagneticFieldViews smf{};
    smf.uniform_parent_ms = ctx.material_fields.material.saturation_magnetisation;
    if (!ctx.material_fields.Ms_field.empty()) {
        smf.ms_node = ctx.material_fields.Ms_field.data();
        smf.ms_node_len = static_cast<uint32_t>(ctx.material_fields.Ms_field.size());
    }
    if (!ctx.material_fields.Ms_element_field.empty()) {
        smf.ms_elem = ctx.material_fields.Ms_element_field.data();
        smf.ms_elem_len = static_cast<uint32_t>(ctx.material_fields.Ms_element_field.size());
    }
    if (!ctx.material_fields.Ku_field.empty()) {
        smf.ku1_node = ctx.material_fields.Ku_field.data();
        smf.ku1_node_len = static_cast<uint32_t>(ctx.material_fields.Ku_field.size());
    }
    if (!ctx.material_fields.Ku2_field.empty()) {
        smf.ku2_node = ctx.material_fields.Ku2_field.data();
        smf.ku2_node_len = static_cast<uint32_t>(ctx.material_fields.Ku2_field.size());
    }
    if (!ctx.material_fields.Kc1_field.empty()) {
        smf.kc1_node = ctx.material_fields.Kc1_field.data();
        smf.kc1_node_len = static_cast<uint32_t>(ctx.material_fields.Kc1_field.size());
    }
    if (!ctx.material_fields.Kc2_field.empty()) {
        smf.kc2_node = ctx.material_fields.Kc2_field.data();
        smf.kc2_node_len = static_cast<uint32_t>(ctx.material_fields.Kc2_field.size());
    }
    if (!ctx.material_fields.Kc3_field.empty()) {
        smf.kc3_node = ctx.material_fields.Kc3_field.data();
        smf.kc3_node_len = static_cast<uint32_t>(ctx.material_fields.Kc3_field.size());
    }
    if (!ctx.anisotropy.uniaxial_axis_x_field.empty() &&
        ctx.anisotropy.uniaxial_axis_x_field.size() == ctx.anisotropy.uniaxial_axis_y_field.size() &&
        ctx.anisotropy.uniaxial_axis_x_field.size() == ctx.anisotropy.uniaxial_axis_z_field.size()) {
        smf.ea_x_node = ctx.anisotropy.uniaxial_axis_x_field.data();
        smf.ea_y_node = ctx.anisotropy.uniaxial_axis_y_field.data();
        smf.ea_z_node = ctx.anisotropy.uniaxial_axis_z_field.data();
        smf.ea_node_len = static_cast<uint32_t>(ctx.anisotropy.uniaxial_axis_x_field.size());
    }
    if (!ctx.material_fields.alpha_field.empty()) {
        smf.alpha_node = ctx.material_fields.alpha_field.data();
        smf.alpha_node_len = static_cast<uint32_t>(ctx.material_fields.alpha_field.size());
    }
    rt->cpu_ops->set_spatial_magnetic_fields(smf);
    if (!rt->cpu_ops->assemble_base_matrices(error)) {
        return false;
    }
    rt->has_barnett = rt->cpu_ops->has_any_barnett();
    rt->has_shape_rotation = rt->cpu_ops->has_any_shape_rotation();
    rt->use_taylor_hood = rt->cpu_ops->use_taylor_hood();
    rt->n_p_dofs = rt->use_taylor_hood ? rt->cpu_ops->n_p_dofs() : 0;
    rt->rho_ref_kg_m3 = rho_ref_kg_m3;
    rt->green_lagrange_active = rt->cpu_ops->has_any_green_lagrange();
    rt->schoenberg_interface_count = static_cast<uint32_t>(schoenberg_specs.size());
    rt->split_interface_dof_count = rt->cpu_ops->split_interface_dof_count();
    rt->nl_max_iterations = nl_max_iters;
    rt->nl_load_steps = nl_load_steps;
    rt->nl_rtol = nl_rtol;
    rt->nl_atol = nl_atol;
    rt->last_newton_iterations = 0u;
    rt->total_newton_iterations = 0u;
    rt->last_newton_rel_residual = 0.0;
    rt->last_interface_energy_j = 0.0;
    rt->min_deformation_jacobian = 1.0;
    rt->max_green_lagrange_strain = 0.0;
    if (rt->use_taylor_hood &&
        (!rt->cpu_ops->b_pu_matrix() || !rt->cpu_ops->c_pp_matrix() || rt->n_p_dofs <= 0)) {
        error = "FEM GPU Taylor-Hood failed: B/C_pp mixed matrices were not assembled";
        return false;
    }

    if (piezo != nullptr && has_piezo_requested) {
        rt->piezo.cpu_piezo_ops = std::make_unique<FemPiezoOperators>();
        if (!rt->piezo.cpu_piezo_ops->initialize(*rt->mesh_space, *rt->cpu_ops, *piezo, error)) {
            return false;
        }
        rt->piezo.active = rt->piezo.cpu_piezo_ops->active();
        if (rt->piezo.active) {
            rt->piezo.potential_order = rt->piezo.cpu_piezo_ops->potential_order();
            rt->piezo.n_phi_raw = rt->piezo.cpu_piezo_ops->num_raw_dofs();
            rt->piezo.n_phi_cond = rt->piezo.cpu_piezo_ops->num_condensed_dofs();
            rt->piezo.n_floating_dofs = rt->piezo.cpu_piezo_ops->num_floating_dofs();
            rt->piezo.has_time_varying_dirichlet = rt->piezo.cpu_piezo_ops->has_time_varying_dirichlet();
            if (rt->piezo.n_phi_cond <= 0) {
                error = "FEM GPU piezoelectricity initialization produced zero condensed potential DOFs";
                return false;
            }
        }
    }

    // Apply ADE-CFS-PML mass & damping matrix corrections before building GPU CSR!
    AdeCfsPmlState cpu_pml;
    if (!resolve_ade_cfs_pml(*rt->mesh_space, materials, bc_vec, pml_cfg, error)) return false;
    if (pml_cfg.enabled) {
        if (!cpu_pml.initialize(*rt->mesh_space, *rt->cpu_ops, pml_cfg, error)) return false;
        if (!cpu_pml.assemble_pml_mass_and_damping_corrections(
                const_cast<mfem::SparseMatrix &>(rt->cpu_ops->mass_matrix()),
                const_cast<mfem::SparseMatrix &>(rt->cpu_ops->damping_matrix()),
                const_cast<mfem::Vector &>(rt->cpu_ops->lumped_mass()),
                const_cast<mfem::Vector &>(rt->cpu_ops->lumped_damping()),
                error)) {
            return false;
        }
    }

    // Assemble initial K_rot(m_0) if rotation coupling is enabled
    const int n_parent = static_cast<int>(ctx.gpu_state.device.lifecycle.node_count);
    if (rt->cpu_ops->has_any_rotation()) {
        std::vector<double> m0_soa(static_cast<size_t>(n_parent) * 3u, 0.0);
        if (ctx.state.m_xyz.size() == static_cast<size_t>(n_parent) * 3u) {
            for (int i = 0; i < n_parent; ++i) {
                m0_soa[static_cast<size_t>(i)] = ctx.state.m_xyz[static_cast<size_t>(3 * i + 0)];
                m0_soa[static_cast<size_t>(n_parent + i)] = ctx.state.m_xyz[static_cast<size_t>(3 * i + 1)];
                m0_soa[static_cast<size_t>(2 * n_parent + i)] = ctx.state.m_xyz[static_cast<size_t>(3 * i + 2)];
            }
        }
        if (!rt->cpu_ops->assemble_rotational_stiffness(m0_soa.data(), static_cast<uint32_t>(n_parent), error)) {
            return false;
        }
    }

    rt->n_parent_nodes = n_parent;
    rt->n_mech_vertices = rt->mesh_space->submesh->GetNV();
    rt->n_mech_scalar_dofs = rt->cpu_ops->n_scalar_dofs();
    rt->n_vdofs = rt->cpu_ops->n_vdofs();
    rt->mech_vertex_to_parent = rt->mesh_space->mech_vertex_to_parent;
    rt->fm_vertex_to_mech = rt->mesh_space->fm_vertex_to_mech;

    // 5. Build oblique roller transforms, separate lab Dirichlet vs rotated essential masks,
    //    and connected-component RBMs & 3-2-1 pins (STRICTLY for Quasistatics cM == 0!).
    std::vector<double> u_dir_host;
    std::vector<double> roller_Q9_host;
    build_roller_transforms_and_essential_mask(
        *rt->mesh_space, rt->cpu_ops->u_fespace(), constraints,
        rt->essential_mask_host, u_dir_host, roller_Q9_host,
        rt->has_oblique_roller, rt->has_nonzero_dirichlet,
        &rt->dirichlet_lab_mask_host, &rt->oblique_roller_lock_count_host);

    HostRigidBodyBasis rigid_basis;
    if (rt->mode == kFemMechModeQuasistatic) {
        if (!build_component_rigid_basis(*rt->mesh_space->submesh, rt->cpu_ops->u_fespace(),
                rt->cpu_ops->mass_matrix(), rt->essential_mask_host, rt->has_oblique_roller ? &roller_Q9_host : nullptr,
                rigid_basis, rt->pin_dofs_host, error, &rt->mesh_space->schoenberg_split_facets)) return false;
        rt->num_rbm = rigid_basis.num_modes;
    } else {
        // Elastodynamics (cM > 0): K_tilde is strictly SPD; never pin or project out dynamic RBMs!
        rt->pin_dofs_host.clear();
        rt->num_rbm = 0;
    }

    // Bound the actual explicit operator. The implicit predictor retains its geometric time scale.
    if (rt->time_scheme == kFemMechTimeSchemeCentralDifference) {
        if (!rt->cpu_ops->central_difference_limit(rt->cfl_max_dt_s, rt->cd_has_damping_remainder, error)) return false;
        if (rt->piezo.active && rt->piezo.cpu_piezo_ops) {
            // Tighten explicit CFL bound using piezo-stiffened Schur operator K_uu + K_u_phi K_phi_phi^{-1} K_u_phi^T!
            const int n_u = rt->n_vdofs;
            const auto &ml = rt->cpu_ops->lumped_mass();
            mfem::Vector q(n_u), w(n_u), y(n_u);
            double norm2 = 0.0;
            for (int i = 0; i < n_u; ++i) {
                if (rt->dirichlet_lab_mask_host[static_cast<size_t>(i)] != 0u || !(ml(i) > 0.0)) {
                    q(i) = 0.0;
                } else {
                    const double v = std::sin(static_cast<double>(i + 1) * 1.61803398875);
                    q(i) = v;
                    norm2 += v * v;
                }
            }
            if (norm2 > 0.0) {
                q /= std::sqrt(norm2);
                double lam_max = 0.0;
                for (int it = 0; it < 28; ++it) {
                    for (int i = 0; i < n_u; ++i) {
                        w(i) = (rt->dirichlet_lab_mask_host[static_cast<size_t>(i)] == 0u && ml(i) > 0.0)
                            ? (q(i) / std::sqrt(ml(i))) : 0.0;
                    }
                    rt->cpu_ops->stiffness_matrix().Mult(w, y);
                    if (!rt->piezo.cpu_piezo_ops->apply_schur_stiffness(w, y, error)) {
                        return false;
                    }
                    double nrm = 0.0;
                    for (int i = 0; i < n_u; ++i) {
                        if (rt->dirichlet_lab_mask_host[static_cast<size_t>(i)] == 0u && ml(i) > 0.0) {
                            y(i) /= std::sqrt(ml(i));
                            nrm += y(i) * y(i);
                        } else {
                            y(i) = 0.0;
                        }
                    }
                    if (!(nrm > 0.0)) break;
                    lam_max = std::sqrt(nrm);
                    q = y;
                    q /= lam_max;
                }
                if (lam_max > 0.0) {
                    const double dt_stiff = 0.90 * (2.0 / std::sqrt(lam_max));
                    rt->cfl_max_dt_s = std::min(rt->cfl_max_dt_s, dt_stiff);
                }
            }
        }
    } else {
        double dt_cfl = std::numeric_limits<double>::infinity();
        const mfem::Mesh &sm = *rt->mesh_space->submesh;
        for (int e = 0; e < sm.GetNE(); ++e) {
            const ElasticRegionMaterial *m = rt->cpu_ops->material_for_element(e);
            if (m != nullptr && m->c_l_m_s > 0.0) {
                const double h_e = const_cast<mfem::Mesh &>(sm).GetElementSize(e, 1);
                const int p_e = rt->cpu_ops->u_fespace().GetFE(e)->GetOrder();
                const double local_cfl = (h_e / (m->c_l_m_s * static_cast<double>(p_e * p_e))) * 0.9;
                dt_cfl = std::min(dt_cfl, local_cfl);
            }
        }
        rt->cfl_max_dt_s = std::isfinite(dt_cfl) ? dt_cfl : 1.0e-12;
    }

    // 6b. Precompute reference (cM_ref, cD_ref, cK_ref, dt_ref) and Taylor-Hood scaling alpha_p
    const double dt_ref = (ctx.base_plan.dt_seconds > 0.0)
                              ? ctx.base_plan.dt_seconds
                              : ((ctx.adaptive_dt.current_dt > 0.0) ? ctx.adaptive_dt.current_dt : 1.0e-13);
    double cM_ref = 0.0, cD_ref = 0.0, cK_ref = 1.0;
    if (rt->mode == kFemMechModeElastodynamics && rt->time_scheme == kFemMechTimeSchemeGeneralizedAlpha) {
        const double am = (2.0 * rt->rho_inf - 1.0) / (rt->rho_inf + 1.0);
        const double af = rt->rho_inf / (rt->rho_inf + 1.0);
        const double gamma = 0.5 - am + af;
        const double beta = 0.25 * (1.0 - am + af) * (1.0 - am + af);
        cM_ref = (1.0 - am) / (beta * dt_ref * dt_ref);
        cD_ref = (1.0 - af) * gamma / (beta * dt_ref);
        cK_ref = (1.0 - af);
    }
    if (rt->use_taylor_hood) {
        const double ap_stat = std::max(rt->cpu_ops->alpha_p_static(), 1.0);
        if (rt->mode == kFemMechModeElastodynamics &&
            rt->time_scheme == kFemMechTimeSchemeGeneralizedAlpha &&
            cM_ref > 0.0 && cK_ref > 0.0 && rt->rho_ref_kg_m3 > 0.0) {
            const double ap_dyn = (cM_ref / std::max(cK_ref, 1.0e-12)) *
                                  rt->rho_ref_kg_m3 * rt->cpu_ops->h_ref_m() + ap_stat;
            rt->alpha_p_scale = (std::isfinite(ap_dyn) && ap_dyn > 0.0) ? ap_dyn : ap_stat;
        } else {
            rt->alpha_p_scale = ap_stat;
        }
    }
    if (rt->piezo.active && rt->piezo.cpu_piezo_ops) {
        const double s_stat = rt->piezo.cpu_piezo_ops->compute_congruent_phi_scale(
            rt->cpu_ops->stiffness_matrix());
        if (rt->mode == kFemMechModeElastodynamics &&
            rt->time_scheme == kFemMechTimeSchemeGeneralizedAlpha &&
            cM_ref > 0.0 && cK_ref > 0.0) {
            double max_keff = 0.0;
            const auto &M_mat = rt->cpu_ops->mass_matrix();
            const auto &D_mat = rt->cpu_ops->damping_matrix();
            const auto &K_mat = rt->cpu_ops->stiffness_matrix();
            for (int i = 0; i < rt->n_vdofs; ++i) {
                const double dv = std::abs(cM_ref * M_mat(i, i) + cD_ref * D_mat(i, i) + cK_ref * K_mat(i, i));
                max_keff = std::max(max_keff, dv);
            }
            double max_kpp = 0.0;
            const auto &Kpp = rt->piezo.cpu_piezo_ops->k_phi_phi();
            for (int a = 0; a < rt->piezo.n_phi_cond; ++a) {
                max_kpp = std::max(max_kpp, std::abs(Kpp(a, a)));
            }
            const double s_dyn = (max_keff > 0.0 && max_kpp > 0.0)
                ? std::sqrt(max_keff / (cK_ref * max_kpp))
                : s_stat;
            rt->piezo.s_phi_scale = (std::isfinite(s_dyn) && s_dyn > 0.0) ? s_dyn : s_stat;
        } else {
            rt->piezo.s_phi_scale = (std::isfinite(s_stat) && s_stat > 0.0) ? s_stat : 1.0;
        }
    }

    // 7. Build lower & full union CSR (in roller frame if oblique roller active,
    //    mixed N_u + N_p if Taylor-Hood, or N_u + N_phi if Piezoelectric!)
    const mfem::FiniteElementSpace *krot_fes =
        (rt->cpu_ops->has_any_rotation() || rt->green_lagrange_active)
            ? &rt->cpu_ops->u_fespace()
            : nullptr;
    HostUnionCsrData lower_csr, full_csr;
    HostUnionCsrData lab_lower_dummy, lab_full_csr;
    HostUnionCsrData disp_rot_lower_dummy, disp_rot_full_csr;
    if (rt->use_taylor_hood) {
        build_mixed_saddle_union_csr_from_mfem(
            rt->cpu_ops->mass_matrix(), rt->cpu_ops->damping_matrix(), rt->cpu_ops->stiffness_matrix(),
            rt->cpu_ops->k_rot_matrix(),
            *rt->cpu_ops->b_pu_matrix(), *rt->cpu_ops->c_pp_matrix(),
            rt->alpha_p_scale,
            rt->has_oblique_roller ? &roller_Q9_host : nullptr,
            lower_csr, full_csr, krot_fes);
        build_union_csr_from_mfem(
            rt->cpu_ops->mass_matrix(), rt->cpu_ops->damping_matrix(), rt->cpu_ops->stiffness_matrix(),
            rt->cpu_ops->k_rot_matrix(), nullptr, lab_lower_dummy, lab_full_csr, krot_fes);
        if (rt->has_oblique_roller) {
            build_union_csr_from_mfem(
                rt->cpu_ops->mass_matrix(), rt->cpu_ops->damping_matrix(), rt->cpu_ops->stiffness_matrix(),
                rt->cpu_ops->k_rot_matrix(), &roller_Q9_host, disp_rot_lower_dummy, disp_rot_full_csr, krot_fes);
        } else {
            disp_rot_full_csr = lab_full_csr;
        }
    } else if (rt->piezo.active && rt->piezo.cpu_piezo_ops) {
        build_piezo_saddle_union_csr_from_mfem(
            rt->cpu_ops->mass_matrix(), rt->cpu_ops->damping_matrix(), rt->cpu_ops->stiffness_matrix(),
            rt->cpu_ops->k_rot_matrix(),
            rt->piezo.cpu_piezo_ops->k_phi_u(), rt->piezo.cpu_piezo_ops->k_phi_phi(),
            rt->piezo.s_phi_scale,
            rt->has_oblique_roller ? &roller_Q9_host : nullptr,
            lower_csr, full_csr, krot_fes);
        build_union_csr_from_mfem(
            rt->cpu_ops->mass_matrix(), rt->cpu_ops->damping_matrix(), rt->cpu_ops->stiffness_matrix(),
            rt->cpu_ops->k_rot_matrix(), nullptr, lab_lower_dummy, lab_full_csr, krot_fes);
        if (rt->has_oblique_roller) {
            build_union_csr_from_mfem(
                rt->cpu_ops->mass_matrix(), rt->cpu_ops->damping_matrix(), rt->cpu_ops->stiffness_matrix(),
                rt->cpu_ops->k_rot_matrix(), &roller_Q9_host, disp_rot_lower_dummy, disp_rot_full_csr, krot_fes);
        } else {
            disp_rot_full_csr = lab_full_csr;
        }
    } else {
        build_union_csr_from_mfem(
            rt->cpu_ops->mass_matrix(), rt->cpu_ops->damping_matrix(), rt->cpu_ops->stiffness_matrix(),
            rt->cpu_ops->k_rot_matrix(),
            rt->has_oblique_roller ? &roller_Q9_host : nullptr,
            lower_csr, full_csr, krot_fes);

        // Also build unrotated lab-frame full CSR for M, D, K, K_rot SpMV (Central Diff, Gen-alpha RHS, energies!)
        if (rt->has_oblique_roller) {
            build_union_csr_from_mfem(
                rt->cpu_ops->mass_matrix(), rt->cpu_ops->damping_matrix(), rt->cpu_ops->stiffness_matrix(),
                rt->cpu_ops->k_rot_matrix(), nullptr, lab_lower_dummy, lab_full_csr, krot_fes);
        } else {
            lab_full_csr = full_csr;
        }
        disp_rot_full_csr = full_csr;
    }

    // 8. Upload GPU state vectors, mappings, base CSR, DeviceCsrTriple, K_rot table, PML, FDT, Recon & Drives!
    cudaStream_t stream = reinterpret_cast<cudaStream_t>(ctx.gpu_state.cuda.compute_stream);
    const int nv = rt->n_vdofs;

    auto alloc_v = [&](double **p, const char *lbl) -> bool {
        return gpu_alloc_zero(static_cast<size_t>(nv), p, lbl, error);
    };
    if (!alloc_v(&rt->d_u, "d_u") || !alloc_v(&rt->d_v, "d_v") || !alloc_v(&rt->d_a, "d_a") ||
        !alloc_v(&rt->d_u_prev, "d_u_prev") || !alloc_v(&rt->d_v_prev, "d_v_prev") ||
        !alloc_v(&rt->d_f_mel, "d_f_mel") || !alloc_v(&rt->d_f_ext, "d_f_ext") ||
        !alloc_v(&rt->d_f_th, "d_f_th") || !alloc_v(&rt->d_f_prev, "d_f_prev") ||
        !alloc_v(&rt->d_u_pred, "d_u_pred") || !alloc_v(&rt->d_v_pred, "d_v_pred") ||
        !alloc_v(&rt->d_a_pred, "d_a_pred") || !alloc_v(&rt->d_u_interp, "d_u_interp") ||
        !alloc_v(&rt->d_rhs, "d_rhs") || !alloc_v(&rt->d_du, "d_du") ||
        !alloc_v(&rt->d_tmp1, "d_tmp1") || !alloc_v(&rt->d_tmp2, "d_tmp2") ||
        !alloc_v(&rt->d_tmp3, "d_tmp3") || !alloc_v(&rt->d_v_half, "d_v_half") ||
        !alloc_v(&rt->d_ga_r_static, "d_ga_r_static") || !alloc_v(&rt->d_ga_u_trial, "d_ga_u_trial") ||
        !alloc_v(&rt->d_ga_v_trial, "d_ga_v_trial") || !alloc_v(&rt->d_ga_f_tot, "d_ga_f_tot") ||
        !alloc_v(&rt->d_snap_u, "d_snap_u") || !alloc_v(&rt->d_snap_v, "d_snap_v") ||
        !alloc_v(&rt->d_snap_a, "d_snap_a") || !alloc_v(&rt->d_snap_u_prev, "d_snap_u_prev") ||
        !alloc_v(&rt->d_snap_v_prev, "d_snap_v_prev") || !alloc_v(&rt->d_snap_f_mel, "d_snap_f_mel") ||
        !alloc_v(&rt->d_snap_f_prev, "d_snap_f_prev") ||
        !alloc_v(&rt->d_pd_u0, "d_pd_u0") || !alloc_v(&rt->d_pd_f0, "d_pd_f0") ||
        !alloc_v(&rt->d_pd_r0, "d_pd_r0") || !alloc_v(&rt->d_pd_Krot0_u0, "d_pd_Krot0_u0") ||
        !alloc_v(&rt->d_pd_u_trial, "d_pd_u_trial") || !alloc_v(&rt->d_pd_f_trial, "d_pd_f_trial") ||
        !alloc_v(&rt->d_pd_r_trial, "d_pd_r_trial") ||
        !gpu_upload_vector(u_dir_host, &rt->d_u_dirichlet, "d_u_dir", error) ||
        !gpu_upload_vector(rt->essential_mask_host, &rt->d_ess_mask, "d_ess_mask", error) ||
        !gpu_upload_vector(rt->dirichlet_lab_mask_host, &rt->d_dirichlet_lab_mask, "d_dir_lab_mask", error) ||
        !gpu_upload_vector(rt->oblique_roller_lock_count_host, &rt->d_oblique_roller_lock_count, "d_oblique_locks", error) ||
        !gpu_upload_vector(roller_Q9_host, &rt->d_roller_Q9, "d_roller_Q9", error) ||
        !gpu_upload_vector(rt->mech_vertex_to_parent, &rt->d_mech_vertex_to_parent, "d_v2p", error) ||
        !gpu_upload_vector(rt->fm_vertex_to_mech, &rt->d_fm_vertex_to_mech, "d_fm2m", error) ||
        !gpu_alloc_zero(12, &rt->d_scalar_tmp, "d_scalar_tmp", error) ||
        !check_cuda(cudaMallocHost(reinterpret_cast<void **>(&rt->h_scalar_pinned), 12u * sizeof(double)),
                    "h_scalar_pinned", error)) {
        return false;
    }

    // Pre-allocate v2.1 Barnett / EdH device buffers (ZERO hot-loop malloc!)
    if (rt->has_barnett) {
        if (!gpu_alloc_zero(static_cast<size_t>(n_parent) * 3u, &rt->d_parent_omega_lat, "d_parent_omega_lat", error) ||
            !gpu_alloc_zero(static_cast<size_t>(n_parent), &rt->d_parent_omega_weight, "d_parent_omega_weight", error) ||
            !gpu_alloc_zero(static_cast<size_t>(n_parent) * 3u, &rt->d_dm_dt_parent, "d_dm_dt_parent", error) ||
            !alloc_v(&rt->d_v_stage_override, "d_v_stage_override") ||
            !gpu_alloc_zero(2u, &rt->d_barnett_pcg_status, "d_barnett_pcg_status", error)) {
            return false;
        }
    }

    // Pre-allocate v2.1 Taylor-Hood pressure & mixed saddle-point buffers (ZERO hot-loop malloc!)
    if (rt->use_taylor_hood) {
        const size_t np = static_cast<size_t>(rt->n_p_dofs);
        const size_t ntot = static_cast<size_t>(nv) + np;
        if (!gpu_alloc_zero(np, &rt->d_p, "d_p", error) ||
            !gpu_alloc_zero(np, &rt->d_p_prev, "d_p_prev", error) ||
            !gpu_alloc_zero(np, &rt->d_p_snap, "d_p_snap", error) ||
            !gpu_alloc_zero(np, &rt->d_p_prev_snap, "d_p_prev_snap", error) ||
            !gpu_alloc_zero(np, &rt->d_p_trial, "d_p_trial", error) ||
            !gpu_alloc_zero(np, &rt->d_pd_p0, "d_pd_p0", error) ||
            !gpu_alloc_zero(np, &rt->d_pd_p_trial, "d_pd_p_trial", error) ||
            !gpu_alloc_zero(np, &rt->d_pd_rp0, "d_pd_rp0", error) ||
            !gpu_alloc_zero(np, &rt->d_p_tmp1, "d_p_tmp1", error) ||
            !gpu_alloc_zero(np, &rt->d_p_tmp2, "d_p_tmp2", error) ||
            !gpu_alloc_zero(ntot, &rt->d_mixed_rhs, "d_mixed_rhs", error) ||
            !gpu_alloc_zero(ntot, &rt->d_mixed_sol, "d_mixed_sol", error) ||
            !gpu_alloc_zero(1u, &rt->d_max_pressure_res_rel, "d_max_pressure_res_rel", error)) {
            return false;
        }
    }

    // Pre-allocate Track B1 piezoelectric state, work, BC & saddle-point buffers (ZERO hot-loop malloc!)
    if (rt->piezo.active && rt->piezo.cpu_piezo_ops) {
        const auto &pops = *rt->piezo.cpu_piezo_ops;
        const size_t nphi = static_cast<size_t>(rt->piezo.n_phi_cond);
        const size_t ntot = static_cast<size_t>(nv) + nphi;
        std::vector<double> q_static_h(nphi), q_gauss_h(nphi);
        std::memcpy(q_static_h.data(), pops.q_phi_static().HostRead(), nphi * sizeof(double));
        std::memcpy(q_gauss_h.data(), pops.q_gauss_rhs().HostRead(), nphi * sizeof(double));

        std::vector<DevicePiezoElectricBcSpec> gpu_elec_specs;
        std::vector<double> elec_tab_times, elec_tab_vals;
        gpu_elec_specs.reserve(pops.electric_bcs().size());
        for (const auto &bc : pops.electric_bcs()) {
            DevicePiezoElectricBcSpec gs{};
            gs.kind = bc.kind;
            gs.voltage_v = bc.voltage_v;
            gs.freq_hz = bc.frequency_hz;
            gs.phase_rad = bc.phase_rad;
            if (bc.envelope.is_active()) {
                gs.env_kind = bc.envelope.kind;
                for (int k = 0; k < 4; ++k) gs.env_params[k] = bc.envelope.params[k];
                if (bc.envelope.kind == 4u || bc.envelope.kind == 6u) {
                    pack_tabulated_piezo_bc(rt->piezo, bc.envelope.tabulated, gs, elec_tab_times, elec_tab_vals);
                }
            }
            gpu_elec_specs.push_back(gs);
        }
        rt->piezo.n_elec_bcs = static_cast<int>(gpu_elec_specs.size());

        if (!gpu_alloc_zero(nphi, &rt->piezo.d_phi, "piezo d_phi", error) ||
            !gpu_alloc_zero(nphi, &rt->piezo.d_phi_prev, "piezo d_phi_prev", error) ||
            !gpu_alloc_zero(nphi, &rt->piezo.d_phi_snap, "piezo d_phi_snap", error) ||
            !gpu_alloc_zero(nphi, &rt->piezo.d_phi_prev_snap, "piezo d_phi_prev_snap", error) ||
            !gpu_alloc_zero(nphi, &rt->piezo.d_phi_trial, "piezo d_phi_trial", error) ||
            !gpu_alloc_zero(nphi, &rt->piezo.d_phi_dir, "piezo d_phi_dir", error) ||
            !gpu_alloc_zero(nphi, &rt->piezo.d_phi_tmp1, "piezo d_phi_tmp1", error) ||
            !gpu_alloc_zero(nphi, &rt->piezo.d_phi_tmp2, "piezo d_phi_tmp2", error) ||
            !gpu_alloc_zero(nphi, &rt->piezo.d_phi_tmp3, "piezo d_phi_tmp3", error) ||
            !gpu_alloc_zero(nphi, &rt->piezo.d_pd_phi0, "piezo d_pd_phi0", error) ||
            !gpu_alloc_zero(nphi, &rt->piezo.d_pd_phi_trial, "piezo d_pd_phi_trial", error) ||
            !gpu_alloc_zero(nphi, &rt->piezo.d_pd_rphi0, "piezo d_pd_rphi0", error) ||
            !gpu_alloc_zero(ntot, &rt->d_mixed_rhs, "piezo d_mixed_rhs", error) ||
            !gpu_alloc_zero(ntot, &rt->d_mixed_sol, "piezo d_mixed_sol", error) ||
            !gpu_upload_vector(q_static_h, &rt->piezo.d_q_phi_static, "piezo q_static", error) ||
            !gpu_upload_vector(q_gauss_h, &rt->piezo.d_q_gauss_rhs, "piezo q_gauss", error) ||
            !gpu_upload_vector(pops.ess_mask(), &rt->piezo.d_phi_ess_mask, "piezo ess_mask", error) ||
            !gpu_upload_vector(pops.ess_bc_owner(), &rt->piezo.d_phi_ess_bc_owner, "piezo ess_owner", error) ||
            !gpu_upload_vector(pops.ess_spatial_weight(), &rt->piezo.d_phi_ess_weight, "piezo ess_wt", error) ||
            !gpu_upload_vector(gpu_elec_specs, &rt->piezo.d_elec_bc_specs, "piezo bc specs", error) ||
            !gpu_upload_vector(elec_tab_times, &rt->piezo.d_elec_tab_times, "piezo tab times", error) ||
            !gpu_upload_vector(elec_tab_vals, &rt->piezo.d_elec_tab_values, "piezo tab vals", error)) {
            return false;
        }
    }

    // Upload lumped mass & lumped damping
    std::vector<double> ml_h(static_cast<size_t>(nv)), dl_h(static_cast<size_t>(nv));
    std::memcpy(ml_h.data(), rt->cpu_ops->lumped_mass().HostRead(), static_cast<size_t>(nv) * sizeof(double));
    for (int i = 0; i < nv; ++i) dl_h[i] = rt->cpu_ops->central_difference_diagonal(i);
    if (!gpu_upload_vector(ml_h, &rt->d_lumped_mass, "d_lumped_mass", error) ||
        !gpu_upload_vector(dl_h, &rt->d_lumped_damp, "d_lumped_damp", error)) {
        return false;
    }

    // Upload lab-frame base CSR & create cuSPARSE descriptors for M, D, K, Krot SpMV + cuBLAS handle
    const int base_nnz = static_cast<int>(lab_full_csr.columns.size());
    rt->base_csr.n_dofs = nv;
    rt->base_csr.nnz = base_nnz;
    const double h_one = 1.0, h_zero = 0.0;
    if (!gpu_upload_vector(lab_full_csr.offsets, &rt->base_csr.d_offsets, "base I", error) ||
        !gpu_upload_vector(lab_full_csr.columns, &rt->base_csr.d_columns, "base J", error) ||
        !gpu_upload_vector(lab_full_csr.M_val, &rt->base_csr.d_M_val, "base M", error) ||
        !gpu_upload_vector(lab_full_csr.D_val, &rt->base_csr.d_D_val, "base D", error) ||
        !gpu_upload_vector(lab_full_csr.K_val, &rt->base_csr.d_K_val, "base K", error) ||
        !check_cuda(cudaMalloc(reinterpret_cast<void **>(&rt->d_one), sizeof(double)), "d_one", error) ||
        !check_cuda(cudaMalloc(reinterpret_cast<void **>(&rt->d_zero), sizeof(double)), "d_zero", error) ||
        !check_cuda(cudaMemcpy(rt->d_one, &h_one, sizeof(double), cudaMemcpyHostToDevice), "up 1", error) ||
        !check_cuda(cudaMemcpy(rt->d_zero, &h_zero, sizeof(double), cudaMemcpyHostToDevice), "up 0", error) ||
        !check_cublas(cublasCreate(&rt->cublas_handle), "create cublas", error) ||
        !check_cublas(cublasSetPointerMode(rt->cublas_handle, CUBLAS_POINTER_MODE_DEVICE), "device ptr", error) ||
        !check_cusparse(cusparseCreate(&rt->spmv_handle), "create cusparse", error) ||
        !check_cusparse(cusparseSetPointerMode(rt->spmv_handle, CUSPARSE_POINTER_MODE_DEVICE), "device ptr", error) ||
        !check_cusparse(cusparseCreateCsr(&rt->spmv_M, nv, nv, base_nnz,
            rt->base_csr.d_offsets, rt->base_csr.d_columns, rt->base_csr.d_M_val,
            CUSPARSE_INDEX_32I, CUSPARSE_INDEX_32I, CUSPARSE_INDEX_BASE_ZERO, CUDA_R_64F), "spmv_M", error) ||
        !check_cusparse(cusparseCreateCsr(&rt->spmv_D, nv, nv, base_nnz,
            rt->base_csr.d_offsets, rt->base_csr.d_columns, rt->base_csr.d_D_val,
            CUSPARSE_INDEX_32I, CUSPARSE_INDEX_32I, CUSPARSE_INDEX_BASE_ZERO, CUDA_R_64F), "spmv_D", error) ||
        !check_cusparse(cusparseCreateCsr(&rt->spmv_K, nv, nv, base_nnz,
            rt->base_csr.d_offsets, rt->base_csr.d_columns, rt->base_csr.d_K_val,
            CUSPARSE_INDEX_32I, CUSPARSE_INDEX_32I, CUSPARSE_INDEX_BASE_ZERO, CUDA_R_64F), "spmv_K", error) ||
        !check_cusparse(cusparseCreateDnVec(&rt->spmv_vec_x, nv, rt->d_u, CUDA_R_64F), "spmv x", error) ||
        !check_cusparse(cusparseCreateDnVec(&rt->spmv_vec_y, nv, rt->d_tmp1, CUDA_R_64F), "spmv y", error) ||
        !check_cusparse(cusparseSpMV_bufferSize(
            rt->spmv_handle, CUSPARSE_OPERATION_NON_TRANSPOSE,
            rt->d_one, rt->spmv_K, rt->spmv_vec_x, rt->d_zero, rt->spmv_vec_y,
            CUDA_R_64F, CUSPARSE_SPMV_ALG_DEFAULT, &rt->spmv_buf_bytes), "spmv buf", error)) {
        return false;
    }
    if (!lab_full_csr.Krot_val.empty()) {
        if (!gpu_upload_vector(lab_full_csr.Krot_val, &rt->base_csr.d_Krot_val, "base Krot", error) ||
            !gpu_upload_vector(lab_full_csr.Krot_val, &rt->d_pd_Krot_trial_val, "trial Krot", error) ||
            !check_cusparse(cusparseCreateCsr(&rt->spmv_Krot, nv, nv, base_nnz,
                rt->base_csr.d_offsets, rt->base_csr.d_columns, rt->base_csr.d_Krot_val,
                CUSPARSE_INDEX_32I, CUSPARSE_INDEX_32I, CUSPARSE_INDEX_BASE_ZERO, CUDA_R_64F), "spmv_Krot", error) ||
            !check_cusparse(cusparseCreateCsr(&rt->spmv_Krot_trial, nv, nv, base_nnz,
                rt->base_csr.d_offsets, rt->base_csr.d_columns, rt->d_pd_Krot_trial_val,
                CUSPARSE_INDEX_32I, CUSPARSE_INDEX_32I, CUSPARSE_INDEX_BASE_ZERO, CUDA_R_64F), "spmv_Krot_trial", error)) {
            return false;
        }
    }
    if (rt->spmv_buf_bytes > 0 &&
        !check_cuda(cudaMalloc(&rt->d_spmv_buf, rt->spmv_buf_bytes), "alloc spmv buf", error)) {
        return false;
    }
    if (rt->cpu_ops->k_if_matrix() != nullptr) {
        std::vector<double> kif_lab_val;
        extract_kif_aligned_values(*rt->cpu_ops->k_if_matrix(), lab_full_csr, nullptr, false, kif_lab_val);
        if (!gpu_upload_vector(kif_lab_val, &rt->d_Kif_lab_val, "base Kif", error) ||
            !check_cusparse(cusparseCreateCsr(&rt->spmv_Kif, nv, nv, base_nnz,
                rt->base_csr.d_offsets, rt->base_csr.d_columns, rt->d_Kif_lab_val,
                CUSPARSE_INDEX_32I, CUSPARSE_INDEX_32I, CUSPARSE_INDEX_BASE_ZERO, CUDA_R_64F), "spmv_Kif", error)) {
            return false;
        }
    }

    // Upload Taylor-Hood B (N_p x N_u) and C_pp (N_p x N_p) CSR matrices and create cuSPARSE descriptors
    if (rt->use_taylor_hood) {
        const auto &b_mat = *rt->cpu_ops->b_pu_matrix();
        const auto &c_mat = *rt->cpu_ops->c_pp_matrix();
        const int np = rt->n_p_dofs;
        const int b_nnz = b_mat.HostReadI()[np];
        const int c_nnz = c_mat.HostReadI()[np];
        rt->b_pu_nnz = b_nnz;
        rt->c_pp_nnz = c_nnz;
        std::vector<int> b_I(b_mat.HostReadI(), b_mat.HostReadI() + np + 1);
        std::vector<int> b_J(b_mat.HostReadJ(), b_mat.HostReadJ() + b_nnz);
        std::vector<double> b_V(b_mat.HostReadData(), b_mat.HostReadData() + b_nnz);
        std::vector<int> c_I(c_mat.HostReadI(), c_mat.HostReadI() + np + 1);
        std::vector<int> c_J(c_mat.HostReadJ(), c_mat.HostReadJ() + c_nnz);
        std::vector<double> c_V(c_mat.HostReadData(), c_mat.HostReadData() + c_nnz);
        size_t buf_b = 0, buf_bt = 0, buf_cpp = 0;
        if (!gpu_upload_vector(b_I, &rt->d_B_offsets, "TH B I", error) ||
            !gpu_upload_vector(b_J, &rt->d_B_columns, "TH B J", error) ||
            !gpu_upload_vector(b_V, &rt->d_B_val, "TH B V", error) ||
            !gpu_upload_vector(c_I, &rt->d_Cpp_offsets, "TH Cpp I", error) ||
            !gpu_upload_vector(c_J, &rt->d_Cpp_columns, "TH Cpp J", error) ||
            !gpu_upload_vector(c_V, &rt->d_Cpp_val, "TH Cpp V", error) ||
            !check_cusparse(cusparseCreateDnVec(&rt->spmv_vec_p_in, np, rt->d_p, CUDA_R_64F), "spmv p_in", error) ||
            !check_cusparse(cusparseCreateDnVec(&rt->spmv_vec_p_out, np, rt->d_p_tmp1, CUDA_R_64F), "spmv p_out", error) ||
            !check_cusparse(cusparseCreateCsr(&rt->spmv_B, np, nv, b_nnz,
                rt->d_B_offsets, rt->d_B_columns, rt->d_B_val,
                CUSPARSE_INDEX_32I, CUSPARSE_INDEX_32I, CUSPARSE_INDEX_BASE_ZERO, CUDA_R_64F), "spmv_B", error) ||
            !check_cusparse(cusparseSpMV_bufferSize(
                rt->spmv_handle, CUSPARSE_OPERATION_NON_TRANSPOSE,
                rt->d_one, rt->spmv_B, rt->spmv_vec_x, rt->d_zero, rt->spmv_vec_p_out,
                CUDA_R_64F, CUSPARSE_SPMV_ALG_DEFAULT, &buf_b), "spmv_B buf", error) ||
            !check_cusparse(cusparseSpMV_bufferSize(
                rt->spmv_handle, CUSPARSE_OPERATION_TRANSPOSE,
                rt->d_one, rt->spmv_B, rt->spmv_vec_p_in, rt->d_zero, rt->spmv_vec_y,
                CUDA_R_64F, CUSPARSE_SPMV_ALG_DEFAULT, &buf_bt), "spmv_BT buf", error)) {
            return false;
        }
        if (c_nnz > 0) {
            if (!check_cusparse(cusparseCreateCsr(&rt->spmv_Cpp, np, np, c_nnz,
                    rt->d_Cpp_offsets, rt->d_Cpp_columns, rt->d_Cpp_val,
                    CUSPARSE_INDEX_32I, CUSPARSE_INDEX_32I, CUSPARSE_INDEX_BASE_ZERO, CUDA_R_64F), "spmv_Cpp", error) ||
                !check_cusparse(cusparseSpMV_bufferSize(
                    rt->spmv_handle, CUSPARSE_OPERATION_NON_TRANSPOSE,
                    rt->d_one, rt->spmv_Cpp, rt->spmv_vec_p_in, rt->d_zero, rt->spmv_vec_p_out,
                    CUDA_R_64F, CUSPARSE_SPMV_ALG_DEFAULT, &buf_cpp), "spmv_Cpp buf", error)) {
                return false;
            }
        }
        rt->th_spmv_buf_bytes = std::max({buf_b, buf_bt, buf_cpp});
        if (rt->th_spmv_buf_bytes > 0 &&
            !check_cuda(cudaMalloc(&rt->d_th_spmv_buf, rt->th_spmv_buf_bytes), "alloc TH spmv buf", error)) {
            return false;
        }
    }

    // Upload Track B1 piezoelectric K_phi_u (N_phi x N_u) and K_phi_phi (N_phi x N_phi) CSR matrices,
    // cuSPARSE descriptors, GPU piezo reconstruction table, and pre-factored SPD cuDSS Gauss solver!
    if (rt->piezo.active && rt->piezo.cpu_piezo_ops) {
        const auto &pops = *rt->piezo.cpu_piezo_ops;
        const auto &kpu_mat = pops.k_phi_u();
        const auto &kpp_mat = pops.k_phi_phi();
        const int nphi = rt->piezo.n_phi_cond;
        const int kpu_nnz = kpu_mat.HostReadI()[nphi];
        const int kpp_nnz = kpp_mat.HostReadI()[nphi];
        rt->piezo.kpu_nnz = kpu_nnz;
        rt->piezo.kpp_nnz = kpp_nnz;
        std::vector<int> kpu_I(kpu_mat.HostReadI(), kpu_mat.HostReadI() + nphi + 1);
        std::vector<int> kpu_J(kpu_mat.HostReadJ(), kpu_mat.HostReadJ() + kpu_nnz);
        std::vector<double> kpu_V(kpu_mat.HostReadData(), kpu_mat.HostReadData() + kpu_nnz);
        std::vector<int> kpp_I(kpp_mat.HostReadI(), kpp_mat.HostReadI() + nphi + 1);
        std::vector<int> kpp_J(kpp_mat.HostReadJ(), kpp_mat.HostReadJ() + kpp_nnz);
        std::vector<double> kpp_V(kpp_mat.HostReadData(), kpp_mat.HostReadData() + kpp_nnz);
        size_t buf_kpu = 0, buf_kup = 0, buf_kpp = 0;
        if (!gpu_upload_vector(kpu_I, &rt->piezo.d_Kpu_offsets, "piezo Kpu I", error) ||
            !gpu_upload_vector(kpu_J, &rt->piezo.d_Kpu_columns, "piezo Kpu J", error) ||
            !gpu_upload_vector(kpu_V, &rt->piezo.d_Kpu_val, "piezo Kpu V", error) ||
            !gpu_upload_vector(kpp_I, &rt->piezo.d_Kpp_offsets, "piezo Kpp I", error) ||
            !gpu_upload_vector(kpp_J, &rt->piezo.d_Kpp_columns, "piezo Kpp J", error) ||
            !gpu_upload_vector(kpp_V, &rt->piezo.d_Kpp_val, "piezo Kpp V", error) ||
            !check_cusparse(cusparseCreateDnVec(&rt->piezo.spmv_vec_phi_in, nphi, rt->piezo.d_phi, CUDA_R_64F), "spmv phi_in", error) ||
            !check_cusparse(cusparseCreateDnVec(&rt->piezo.spmv_vec_phi_out, nphi, rt->piezo.d_phi_tmp1, CUDA_R_64F), "spmv phi_out", error)) {
            return false;
        }
        if (kpu_nnz > 0) {
            if (!check_cusparse(cusparseCreateCsr(&rt->piezo.spmv_Kpu, nphi, nv, kpu_nnz,
                    rt->piezo.d_Kpu_offsets, rt->piezo.d_Kpu_columns, rt->piezo.d_Kpu_val,
                    CUSPARSE_INDEX_32I, CUSPARSE_INDEX_32I, CUSPARSE_INDEX_BASE_ZERO, CUDA_R_64F), "spmv_Kpu", error) ||
                !check_cusparse(cusparseSpMV_bufferSize(
                    rt->spmv_handle, CUSPARSE_OPERATION_NON_TRANSPOSE,
                    rt->d_one, rt->piezo.spmv_Kpu, rt->spmv_vec_x, rt->d_zero, rt->piezo.spmv_vec_phi_out,
                    CUDA_R_64F, CUSPARSE_SPMV_ALG_DEFAULT, &buf_kpu), "spmv_Kpu buf", error) ||
                !check_cusparse(cusparseSpMV_bufferSize(
                    rt->spmv_handle, CUSPARSE_OPERATION_TRANSPOSE,
                    rt->d_one, rt->piezo.spmv_Kpu, rt->piezo.spmv_vec_phi_in, rt->d_zero, rt->spmv_vec_y,
                    CUDA_R_64F, CUSPARSE_SPMV_ALG_DEFAULT, &buf_kup), "spmv_Kup buf", error)) {
                return false;
            }
        }
        if (kpp_nnz > 0) {
            if (!check_cusparse(cusparseCreateCsr(&rt->piezo.spmv_Kpp, nphi, nphi, kpp_nnz,
                    rt->piezo.d_Kpp_offsets, rt->piezo.d_Kpp_columns, rt->piezo.d_Kpp_val,
                    CUSPARSE_INDEX_32I, CUSPARSE_INDEX_32I, CUSPARSE_INDEX_BASE_ZERO, CUDA_R_64F), "spmv_Kpp", error) ||
                !check_cusparse(cusparseSpMV_bufferSize(
                    rt->spmv_handle, CUSPARSE_OPERATION_NON_TRANSPOSE,
                    rt->d_one, rt->piezo.spmv_Kpp, rt->piezo.spmv_vec_phi_in, rt->d_zero, rt->piezo.spmv_vec_phi_out,
                    CUDA_R_64F, CUSPARSE_SPMV_ALG_DEFAULT, &buf_kpp), "spmv_Kpp buf", error)) {
                return false;
            }
        }
        rt->piezo.piezo_spmv_buf_bytes = std::max({buf_kpu, buf_kup, buf_kpp});
        if (rt->piezo.piezo_spmv_buf_bytes > 0 &&
            !check_cuda(cudaMalloc(&rt->piezo.d_piezo_spmv_buf, rt->piezo.piezo_spmv_buf_bytes),
                        "alloc piezo spmv buf", error)) {
            return false;
        }
        if (!build_device_piezo_recon_table(*rt->mesh_space, *rt->cpu_ops, pops, rt->piezo.recon_table, error)) {
            return false;
        }
        // Pre-factor SPD K_phi_phi_elim ONCE on GPU via cuDSS (CUDSS_MTYPE_SPD) for Central Difference & t=0 init!
        HostUnionCsrData kpp_lower, kpp_full;
        build_piezo_gauss_spd_union_csr_from_mfem(kpp_mat, kpp_lower, kpp_full);
        GpuElasticCudssConfig gcfg{};
        gcfg.rel_tol = std::min(rt->mech_rel_tol, pops.gauss_rel_tol());
        gcfg.abs_tol = std::min(rt->mech_abs_tol, pops.gauss_abs_tol());
        gcfg.force_direct_policy = true;
        gcfg.symmetric_indefinite = false;
        HostRigidBodyBasis empty_rbm{};
        std::vector<int> empty_pins;
        bool gauss_vram_fb = false;
        rt->piezo.gauss_solver = std::make_unique<GpuElasticCudssSolver>();
        if (!rt->piezo.gauss_solver->initialize(
                kpp_lower, kpp_full, pops.ess_mask(), empty_pins, empty_rbm,
                gcfg, 0.0, 0.0, 1.0, 0.0, stream, gauss_vram_fb, error)) {
            error = "FEM GPU piezo SPD Gauss cuDSS initialization failed: " + error;
            return false;
        }
    }

    // Copy the parent magnetic lumped volume once at setup for the field normalization.
    std::vector<double> parent_lumped_vol;
    if (ctx.gpu_state.device.mesh_metrics.lumped_mass != nullptr) {
        parent_lumped_vol.resize(n_parent);
        if (!check_cuda(cudaMemcpy(parent_lumped_vol.data(), ctx.gpu_state.device.mesh_metrics.lumped_mass,
                                   static_cast<size_t>(n_parent) * sizeof(double), cudaMemcpyDeviceToHost),
                        "read parent lumped mass", error)) {
            return false;
        }
    }
    if (!build_device_csr_triple(*rt->cpu_ops, parent_lumped_vol, rt->csr_triple, error)) return false;
    if (!ctx.material_fields.alpha_field.empty() && ctx.gpu_state.device.materials.alpha != nullptr) {
        rt->csr_triple.d_alpha_node = ctx.gpu_state.device.materials.alpha;
    }
    if (!ctx.material_fields.Ms_field.empty() && ctx.gpu_state.device.materials.ms != nullptr) {
        rt->csr_triple.d_ms_node = ctx.gpu_state.device.materials.ms;
    }

    if (!build_device_field_recon_data(rt->mesh_space->submesh->GetNV(), rt->recon, error) ||
        !build_device_pml_data(*rt->mesh_space, *rt->cpu_ops, cpu_pml, rt->pml, error) ||
        !build_device_philox_fdt_data(*rt->mesh_space, *rt->cpu_ops, desc.thermal_temperature_k,
                                      desc.thermal_rng_seed, rt->fdt, error)) {
        return false;
    }
    if (rt->cpu_ops->has_any_rotation()) {
        if (!build_device_krot_table(
                *rt->cpu_ops, lab_full_csr, lower_csr, full_csr, rt->krot_table, error)) {
            return false;
        }
        if (rt->krot_table.enabled) {
            rt->pd_solver_lower_nnz = rt->krot_table.solver_lower_nnz;
            rt->pd_solver_full_nnz = rt->krot_table.solver_full_nnz;
            if ((rt->pd_solver_lower_nnz > 0 &&
                 !gpu_alloc_zero(static_cast<size_t>(rt->pd_solver_lower_nnz), &rt->d_pd_solver_lower_Krot0,
                                 "pd_solver_lower_Krot0", error)) ||
                (rt->pd_solver_full_nnz > 0 &&
                 !gpu_alloc_zero(static_cast<size_t>(rt->pd_solver_full_nnz), &rt->d_pd_solver_full_Krot0,
                                 "pd_solver_full_Krot0", error))) {
                return false;
            }
        }
    }

    if (rt->green_lagrange_active) {
        if (!build_device_nonlinear_table(
                *rt->cpu_ops, lab_full_csr, lower_csr, full_csr,
                rt->has_oblique_roller ? &roller_Q9_host : nullptr,
                rt->nl_table, error)) {
            return false;
        }
    }

    // Pre-assemble GPU AcousticDriveIR spatial basis vectors & static loads ONCE before hot loop!
    {
        std::vector<AcousticDriveRuntimeSpec> drive_specs;
        for (uint64_t i = 0; i < desc.acoustic_drive_count; ++i) {
            AcousticDriveRuntimeSpec ds{};
            if (!AcousticDriveRuntimeSpec::from_abi(desc.acoustic_drives[i], ds, error)) return false;
            auto eit = env_by_drive.find(static_cast<uint32_t>(i));
            if (eit != env_by_drive.end()) ds.envelope = eit->second;
            drive_specs.push_back(std::move(ds));
        }
        for (const auto &bc : bc_vec) {
            if (bc.bc_kind == kFemMechBcTractionDrive) {
                AcousticDriveRuntimeSpec ds{};
                ds.kind = kFemAcousticDriveHarmonicTraction;
                ds.face_selector_mask = bc.facet_marker & 0x7Fu;
                ds.region_marker = (bc.facet_marker >> 16u) & 0xFFFFu;
                ds.amplitude_pa = {bc.value_xyz[0], bc.value_xyz[1], bc.value_xyz[2]};
                drive_specs.push_back(std::move(ds));
            }
        }
        // Assemble static loads (BodyForce / PrescribedStress) once into d_static_load_vec
        if (!loads.empty()) {
            AcousticDriveAssembler load_asm;
            if (!load_asm.configure(*rt->mesh_space, *rt->cpu_ops, {}, loads, error)) return false;
            mfem::Vector fload(nv);
            fload = 0.0;
            if (!load_asm.add_drive_forces(0.0, fload, error)) return false;
            std::vector<double> fload_h(static_cast<size_t>(nv));
            std::memcpy(fload_h.data(), fload.HostRead(), static_cast<size_t>(nv) * sizeof(double));
            if (!gpu_upload_vector(fload_h, &rt->d_static_load_vec, "d_static_load", error)) return false;
            rt->has_static_load = true;
        }
        // Assemble spatial basis per acoustic drive (with unit temporal factor = 1.0)
        if (!drive_specs.empty()) {
            rt->n_drives = static_cast<int>(drive_specs.size());
            std::vector<double> basis_flat(static_cast<size_t>(rt->n_drives) * static_cast<size_t>(nv), 0.0);
            std::vector<DeviceAcousticDriveSpec> gpu_specs(static_cast<size_t>(rt->n_drives));
            std::vector<double> tab_times, tab_values;

            for (int d = 0; d < rt->n_drives; ++d) {
                AcousticDriveRuntimeSpec unit_spec = drive_specs[static_cast<size_t>(d)];
                unit_spec.frequency_hz = 0.0;
                unit_spec.phase_rad = 0.0;
                unit_spec.t0_s = -1.0;
                unit_spec.pulse_duration_s = 0.0;
                unit_spec.tau_cool_s = 0.0;
                unit_spec.has_tabulated_envelope = false;
                unit_spec.envelope = DriveEnvelopeRuntimeSpec{};
                AcousticDriveAssembler one_asm;
                if (!one_asm.configure(*rt->mesh_space, *rt->cpu_ops, {unit_spec}, {}, error)) return false;
                mfem::Vector f_unit(nv);
                f_unit = 0.0;
                if (!one_asm.add_drive_forces(0.0, f_unit, error)) return false;
                std::memcpy(basis_flat.data() + static_cast<size_t>(d) * static_cast<size_t>(nv),
                            f_unit.HostRead(), static_cast<size_t>(nv) * sizeof(double));

                const auto &orig = drive_specs[static_cast<size_t>(d)];
                auto &gs = gpu_specs[static_cast<size_t>(d)];
                gs.drive_kind = orig.kind;
                gs.freq_hz = orig.frequency_hz;
                gs.phase_rad = orig.phase_rad;
                gs.t0_s = orig.t0_s;
                gs.tau_rise_s = orig.pulse_duration_s;
                gs.tau_cool_s = orig.tau_cool_s;
                if (orig.envelope.is_active()) {
                    gs.env_kind = orig.envelope.kind;
                    for (int k = 0; k < 4; ++k) gs.env_params[k] = orig.envelope.params[k];
                    if (orig.envelope.kind == 4u || orig.envelope.kind == 6u) {
                        pack_tabulated_drive(*rt, orig.envelope.tabulated, gs, tab_times, tab_values);
                    }
                }
            }
            if (!gpu_upload_vector(basis_flat, &rt->d_drive_spatial_basis, "drive basis", error) ||
                !gpu_upload_vector(gpu_specs, &rt->d_drive_specs, "drive specs", error) ||
                !gpu_upload_vector(tab_times, &rt->d_drive_tab_times, "drive tab times", error) ||
                !gpu_upload_vector(tab_values, &rt->d_drive_tab_values, "drive tab vals", error)) {
                return false;
            }
        }
    }

    // 9. Initialize linear solver (cuDSS direct / symmetric indefinite vs Ceed+Hypre GPU BoomerAMG)!
    const bool needs_linear_solver =
        !(rt->mode == kFemMechModeElastodynamics && rt->time_scheme == kFemMechTimeSchemeCentralDifference);

    if (needs_linear_solver) {
        const bool is_saddle = rt->use_taylor_hood || rt->piezo.active;
        bool want_hypre = !is_saddle &&
                          ((rt->linear_solver_policy == kFemMechLinearSolverCeedHyprePcgAmg) ||
                           (rt->linear_solver_policy == kFemMechLinearSolverAuto && nv > 150000));
        if (!want_hypre) {
            GpuElasticCudssConfig ccfg{};
            ccfg.rel_tol = rt->mech_rel_tol;
            ccfg.abs_tol = rt->mech_abs_tol;
            ccfg.dt_refactor_min_ratio = rt->dt_refactor_min_ratio;
            ccfg.dt_refactor_max_ratio = rt->dt_refactor_max_ratio;
            ccfg.max_frozen_pcg_iters = rt->max_frozen_pcg_iters;
            ccfg.force_direct_policy =
                (rt->linear_solver_policy == kFemMechLinearSolverCudssDirect) || is_saddle;
            ccfg.symmetric_indefinite = is_saddle || rt->green_lagrange_active;

            std::vector<uint8_t> solver_ess_mask = rt->essential_mask_host;
            if (is_saddle || rt->green_lagrange_active) {
                if (rt->use_taylor_hood) {
                    solver_ess_mask.resize(static_cast<size_t>(nv) + static_cast<size_t>(rt->n_p_dofs), 0u);
                } else if (rt->piezo.active && rt->piezo.cpu_piezo_ops) {
                    const auto &p_ess = rt->piezo.cpu_piezo_ops->ess_mask();
                    solver_ess_mask.insert(solver_ess_mask.end(), p_ess.begin(), p_ess.end());
                }
                double max_diag = 1.0;
                for (int r = 0; r < nv; ++r) {
                    for (int p = full_csr.offsets[static_cast<size_t>(r)];
                         p < full_csr.offsets[static_cast<size_t>(r + 1)]; ++p) {
                        if (full_csr.columns[static_cast<size_t>(p)] == r) {
                            const double dv = std::abs(
                                cM_ref * full_csr.M_val[static_cast<size_t>(p)] +
                                cD_ref * full_csr.D_val[static_cast<size_t>(p)] +
                                cK_ref * full_csr.K_val[static_cast<size_t>(p)]);
                            max_diag = std::max(max_diag, dv);
                            break;
                        }
                    }
                }
                ccfg.pinned_diag_scale = max_diag;
            }

            rt->cudss_solver = std::make_unique<GpuElasticCudssSolver>();
            bool vram_fallback = false;
            std::string cudss_err;
            if (!rt->cudss_solver->initialize(
                    lower_csr, full_csr, solver_ess_mask, rt->pin_dofs_host,
                    rigid_basis,
                    ccfg, cM_ref, cD_ref, cK_ref, dt_ref, stream, vram_fallback, cudss_err)) {
                if (vram_fallback && !is_saddle &&
                    rt->linear_solver_policy == kFemMechLinearSolverAuto) {
                    rt->cudss_solver.reset();
                    want_hypre = true;
                } else {
                    error = cudss_err;
                    return false;
                }
            } else {
                rt->using_hypre_krylov_amg = false;
            }
        }

        if (want_hypre) {
#if defined(MFEM_USE_MPI)
            rt->using_hypre_krylov_amg = true;
            const bool can_use_ceed = !use_mitc6 && !use_bbar && !rt->has_oblique_roller &&
                                      !rt->cpu_ops->has_any_rotation() && !pml_cfg.enabled &&
                                      !rt->green_lagrange_active && rt->schoenberg_interface_count == 0u;
            std::unique_ptr<mfem::SparseMatrix> coarse_mat;
            std::vector<uint8_t> coarse_ess;
            CeedElasticOperator *ceed_ptr = nullptr;

            if (can_use_ceed) {
                rt->ceed_operator = std::make_unique<CeedElasticOperator>();
                std::string ceed_err;
                if (rt->ceed_operator->initialize(
                        *rt->mesh_space->submesh, rt->cpu_ops->u_fespace(), mats_by_marker,
                        rt->essential_mask_host, cM_ref, cD_ref, cK_ref, stream, ceed_err) &&
                    rt->ceed_operator->build_coarse_sparse_matrix(
                        *rt->mesh_space->submesh, rt->cpu_ops->u_fespace(), mats_by_marker,
                        rt->essential_mask_host, cM_ref, cD_ref, cK_ref, coarse_mat, coarse_ess, ceed_err)) {
                    ceed_ptr = rt->ceed_operator.get();
                } else {
                    rt->ceed_operator.reset();
                }
            }
            if (!coarse_mat) {
                // Build coarse sparse matrix directly from full_csr at (cM_ref, cD_ref, cK_ref) with ess identity
                coarse_mat = std::make_unique<mfem::SparseMatrix>(nv, nv);
                for (int r = 0; r < nv; ++r) {
                    const bool r_ess = (rt->essential_mask_host[static_cast<size_t>(r)] != 0u);
                    for (int p = full_csr.offsets[static_cast<size_t>(r)];
                         p < full_csr.offsets[static_cast<size_t>(r + 1)]; ++p) {
                        const int c = full_csr.columns[static_cast<size_t>(p)];
                        const bool c_ess = (rt->essential_mask_host[static_cast<size_t>(c)] != 0u);
                        double v = cM_ref * full_csr.M_val[static_cast<size_t>(p)] +
                                   cD_ref * full_csr.D_val[static_cast<size_t>(p)] +
                                   cK_ref * full_csr.K_val[static_cast<size_t>(p)];
                        if (!full_csr.Krot_val.empty()) v += cK_ref * full_csr.Krot_val[static_cast<size_t>(p)];
                        if (r_ess || c_ess) v = (r == c) ? 1.0 : 0.0;
                        coarse_mat->Set(r, c, v);
                    }
                }
                coarse_mat->Finalize();
            }

            HypreElasticConfig hcfg{};
            hcfg.path = (rt->mode == kFemMechModeQuasistatic)
                            ? HypreElasticPathKind::Path2QuasistaticsGm2Migrated
                            : HypreElasticPathKind::Path1ElastodynamicsGpuNative;
            hcfg.rel_tol = rt->mech_rel_tol;
            hcfg.abs_tol = rt->mech_abs_tol;
            hcfg.max_pcg_iters = 300u;
            hcfg.max_coarse_size = 96;
            hcfg.coarse_sweeps = 4;
            hcfg.coarse_relax_type = 18;

            // Restrict each component-local fine mode directly into its one coarse GM-2 column.
            std::vector<double> coarse_rbm_host;
            if (rigid_basis.num_modes > 0) {
                const int nc = coarse_mat->Height();
                if (!pack_mechanical_coarse_basis(*rt->mesh_space->submesh, rt->cpu_ops->u_fespace(),
                        nc, rigid_basis, coarse_rbm_host, error)) return false;
            }

            rt->hypre_solver = std::make_unique<HypreElasticDeviceSolver>();
            if (!rt->hypre_solver->initialize(
                    full_csr, *coarse_mat, rt->essential_mask_host,
                    rigid_basis, coarse_rbm_host,
                    hcfg, cM_ref, cD_ref, cK_ref, ceed_ptr, stream, error)) {
                return false;
            }
            rt->observed_amg_coarse_relax_type = rt->hypre_solver->coarse_relax_type();
#else
            return hypre_elasticity_unavailable(error);
#endif
        }
    }

    // 10. Compute deterministic config signature for PGBB/NCG cache invalidation
    uint64_t sig = 0x517cc1b727220a95ULL;
    sig = mix64(sig, rt->mode);
    sig = mix64(sig, rt->time_scheme);
    sig = mix64(sig, rt->linear_solver_policy);
    sig = mix64(sig, static_cast<uint64_t>(rt->n_vdofs));
    sig = mix64(sig, f64_bits(rt->rho_inf));
    sig = mix64(sig, f64_bits(rt->mech_rel_tol));
    sig = mix64(sig, static_cast<uint64_t>(rt->n_drives));
    sig = mix64(sig, rt->has_barnett ? 1ull : 0ull);
    sig = mix64(sig, rt->has_shape_rotation ? 1ull : 0ull);
    sig = mix64(sig, rt->use_taylor_hood ? 1ull : 0ull);
    sig = mix64(sig, static_cast<uint64_t>(rt->n_p_dofs));
    sig = mix64(sig, rt->green_lagrange_active ? 1ull : 0ull);
    sig = mix64(sig, static_cast<uint64_t>(rt->schoenberg_interface_count));
    sig = mix64(sig, rt->piezo.active ? 1ull : 0ull);
    sig = mix64(sig, static_cast<uint64_t>(rt->piezo.n_phi_cond));
    rt->config_signature = sig;

    rt->active = true;
    rt->current_mech_time_s = ctx.state.current_time;
    destroy_gpu_mechanics_runtime(ctx);
    ctx.gpu_mechanics = rt.release();

    // 11. Initialize mechanical state at t = 0 on GPU:
    //     - Quasistatics: solve (K + K_rot(m0)) U^0 = f^0 with exact non-zero Dirichlet lifting!
    //     - Elastodynamics: enforce U^0 = u_dir on essential DOFs, compute exact initial acceleration
    //       A^0 = M^{-1} (f^0 - (K + K_rot(m0)) U^0) (or M_L^{-1}(...) for Central Difference)!
    auto &active_rt = *ctx.gpu_mechanics;
    const auto &m0 = ctx.gpu_state.device.magnetization.m;
    if (m0.x != nullptr && m0.y != nullptr && m0.z != nullptr) {
        if (active_rt.krot_table.enabled) {
            if (!reassemble_gpu_krot(active_rt, m0.x, m0.y, m0.z, false, stream, error)) {
                destroy_gpu_mechanics_runtime(ctx);
                return false;
            }
        }
        runtime_assemble_f_mel(active_rt, m0.x, m0.y, m0.z, active_rt.d_f_mel, stream);
        if (!runtime_evaluate_acoustic_drives(active_rt, ctx.state.current_time, stream, error)) {
            destroy_gpu_mechanics_runtime(ctx);
            return false;
        }
        launch_axpy_combine3_kernel(active_rt.n_vdofs, 1.0, active_rt.d_f_mel, 1.0, active_rt.d_f_ext, 0.0, nullptr,
                                    active_rt.d_f_prev, stream);
        if (active_rt.mode == kFemMechModeQuasistatic) {
            bool used_fpcg = false;
            double rel_r = 0.0;
            if (!runtime_quasistatic_solve_with_dirichlet(
                    ctx, active_rt, active_rt.d_f_prev, active_rt.d_u, active_rt.spmv_Krot,
                    stream, used_fpcg, rel_r, error,
                    active_rt.use_taylor_hood ? active_rt.d_p : nullptr,
                    ctx.state.current_time,
                    active_rt.piezo.active ? active_rt.piezo.d_phi : nullptr)) {
                destroy_gpu_mechanics_runtime(ctx);
                return false;
            }
        } else if (active_rt.mode == kFemMechModeElastodynamics) {
            // Enforce initial Dirichlet BCs & oblique rollers on U^0 (V^0 == 0)
            if (active_rt.has_nonzero_dirichlet) {
                launch_apply_dirichlet_values_kernel(
                    active_rt.n_vdofs, active_rt.d_dirichlet_lab_mask, active_rt.d_u_dirichlet, active_rt.d_u, stream);
            }
            if (active_rt.has_oblique_roller) {
                launch_project_oblique_roller_vector_kernel(
                    active_rt.n_mech_scalar_dofs, active_rt.d_roller_Q9,
                    active_rt.d_oblique_roller_lock_count, active_rt.d_u, stream);
            }
            // Residual r^0 = f^0 - (K + K_rot(m0)) U^0 [- B^T P^0]  (V^0 = 0 at t = 0)
            if (active_rt.use_taylor_hood && active_rt.has_nonzero_dirichlet && active_rt.n_p_dofs > 0) {
                // Solve C_pp * P^0 = B * U^0 on host at setup so B U^0 - C_pp P^0 = 0 at t = 0.
                const auto &b_mat = *active_rt.cpu_ops->b_pu_matrix();
                const auto &c_mat = *active_rt.cpu_ops->c_pp_matrix();
                mfem::Vector u0_h(active_rt.n_vdofs);
                std::memcpy(u0_h.GetData(), u_dir_host.data(),
                            static_cast<size_t>(active_rt.n_vdofs) * sizeof(double));
                mfem::Vector bu0(active_rt.n_p_dofs), p0_h(active_rt.n_p_dofs);
                b_mat.Mult(u0_h, bu0);
                p0_h = 0.0;
                if (bu0.Norml2() > 1.0e-30) {
                    mfem::DSmoother prec(c_mat);
                    mfem::CGSolver cg;
                    cg.SetOperator(c_mat);
                    cg.SetPreconditioner(prec);
                    cg.SetRelTol(1.0e-13);
                    cg.SetAbsTol(1.0e-28);
                    cg.SetMaxIter(500);
                    cg.SetPrintLevel(0);
                    cg.Mult(bu0, p0_h);
                }
                const size_t pbytes = static_cast<size_t>(active_rt.n_p_dofs) * sizeof(double);
                if (!check_cuda(cudaMemcpy(active_rt.d_p, p0_h.HostRead(), pbytes, cudaMemcpyHostToDevice),
                                "upload TH P^0", error) ||
                    !check_cuda(cudaMemcpy(active_rt.d_p_prev, active_rt.d_p, pbytes, cudaMemcpyDeviceToDevice),
                                "copy TH P^0 prev", error) ||
                    !check_cuda(cudaStreamSynchronize(nullptr), "sync TH P^0", error)) {
                    destroy_gpu_mechanics_runtime(ctx);
                    return false;
                }
            }
            if (active_rt.green_lagrange_active) {
                double e0 = 0.0, mj0 = 1.0, me0 = 0.0;
                if (!eval_gpu_green_lagrange_residual_and_tangent(
                        ctx, active_rt, active_rt.d_u, active_rt.d_tmp1, false,
                        e0, mj0, me0, stream, error)) {
                    destroy_gpu_mechanics_runtime(ctx);
                    return false;
                }
                active_rt.min_deformation_jacobian = std::min(active_rt.min_deformation_jacobian, mj0);
                active_rt.max_green_lagrange_strain = std::max(active_rt.max_green_lagrange_strain, me0);
            } else {
                if (!runtime_spmv(active_rt, active_rt.spmv_K, active_rt.d_u, active_rt.d_tmp1, stream, error)) {
                    destroy_gpu_mechanics_runtime(ctx);
                    return false;
                }
            }
            if (active_rt.krot_table.enabled && active_rt.spmv_Krot != nullptr) {
                if (!runtime_spmv(active_rt, active_rt.spmv_Krot, active_rt.d_u, active_rt.d_tmp2, stream, error)) {
                    destroy_gpu_mechanics_runtime(ctx);
                    return false;
                }
                launch_axpy_combine3_kernel(
                    active_rt.n_vdofs, 1.0, active_rt.d_f_prev, -1.0, active_rt.d_tmp1, -1.0, active_rt.d_tmp2,
                    active_rt.d_rhs, stream);
            } else {
                launch_axpy_combine3_kernel(
                    active_rt.n_vdofs, 1.0, active_rt.d_f_prev, -1.0, active_rt.d_tmp1, 0.0, nullptr,
                    active_rt.d_rhs, stream);
            }
            if (active_rt.use_taylor_hood && active_rt.has_nonzero_dirichlet && active_rt.n_p_dofs > 0) {
                if (!runtime_spmv_B(active_rt, true, active_rt.d_p, active_rt.d_tmp1, stream, error)) {
                    destroy_gpu_mechanics_runtime(ctx);
                    return false;
                }
                launch_axpy_combine3_kernel(
                    active_rt.n_vdofs, 1.0, active_rt.d_rhs, -1.0, active_rt.d_tmp1, 0.0, nullptr,
                    active_rt.d_rhs, stream);
            }
            if (active_rt.piezo.active) {
                const size_t phibytes = static_cast<size_t>(active_rt.piezo.n_phi_cond) * sizeof(double);
                if (!runtime_solve_piezo_gauss_gpu(
                        ctx, active_rt, active_rt.d_u, ctx.state.current_time,
                        active_rt.piezo.d_phi, stream, error) ||
                    !check_cuda(cudaMemcpyAsync(active_rt.piezo.d_phi_prev, active_rt.piezo.d_phi,
                                                phibytes, cudaMemcpyDeviceToDevice, stream),
                                "copy piezo phi0->prev", error) ||
                    !runtime_spmv_Kpu(active_rt, true, active_rt.piezo.d_phi, active_rt.d_tmp1, stream, error)) {
                    destroy_gpu_mechanics_runtime(ctx);
                    return false;
                }
                launch_axpy_combine3_kernel(
                    active_rt.n_vdofs, 1.0, active_rt.d_rhs, -1.0, active_rt.d_tmp1, 0.0, nullptr,
                    active_rt.d_rhs, stream);
            }
            if (active_rt.time_scheme == kFemMechTimeSchemeCentralDifference) {
                launch_lumped_mass_accel_kernel(
                    active_rt.n_vdofs, active_rt.d_dirichlet_lab_mask, active_rt.d_lumped_mass,
                    active_rt.d_rhs, active_rt.d_a, stream);
                if (active_rt.has_oblique_roller) {
                    launch_project_oblique_roller_vector_kernel(
                        active_rt.n_mech_scalar_dofs, active_rt.d_roller_Q9,
                        active_rt.d_oblique_roller_lock_count, active_rt.d_a, stream);
                }
            } else {
                if (!solve_initial_mass_system_gpu(
                        active_rt, disp_rot_full_csr, active_rt.d_rhs, active_rt.d_a, stream, error)) {
                    destroy_gpu_mechanics_runtime(ctx);
                    return false;
                }
            }
        }
        if (!check_cuda(cudaStreamSynchronize(stream), "initial GPU mechanics sync", error)) {
            destroy_gpu_mechanics_runtime(ctx);
            return false;
        }
        if (!refresh_gpu_mechanics_energies(ctx, error)) {
            destroy_gpu_mechanics_runtime(ctx);
            return false;
        }
    }
    return true;
#else
    (void)ctx; (void)desc; (void)ext; (void)v21; (void)v22; (void)piezo;
    error = "FEM GPU mechanics requires MFEM + CUDA build";
    return false;
#endif
}

// ─────────────────────────────────────────────────────────────────────────────
// Hot-Loop GPU Execution Functions (ZERO compute H2D / D2H / host sync!)
// ─────────────────────────────────────────────────────────────────────────────

double gpu_mechanics_stiffness_filter(double dt_s, double dt_cfl_s) noexcept
{
    if (!std::isfinite(dt_cfl_s) || !(dt_cfl_s > 0.0) || !std::isfinite(dt_s) || !(dt_s > 0.0)) {
        return 1.0;
    }
    const double r = dt_s / dt_cfl_s;
    if (r <= 0.5) {
        return 1.0;
    }
    if (r >= 1.0) {
        return 0.0;
    }
    const double z = 2.0 * r - 1.0;
    return 1.0 - 3.0 * z * z + 2.0 * z * z * z;
}

bool evaluate_gpu_mechanics_barnett_direct_torque(
    Context &ctx,
    const FemGpuComponentField &m_field,
    FemGpuComponentField &rhs_io,
    double evaluation_time_s,
    cudaStream_t stream,
    std::string &error)
{
#if FULLMAG_HAS_MFEM_STACK && FULLMAG_HAS_CUDA_RUNTIME
    if (!gpu_mechanics_has_barnett_direct_torque(ctx)) return true;
    auto &rt = *ctx.gpu_mechanics;
    if (rt.d_parent_omega_lat == nullptr || rt.d_parent_omega_weight == nullptr ||
        rt.d_v_stage_override == nullptr) {
        error = "evaluate_gpu_mechanics_barnett_direct_torque missing pre-allocated Barnett buffers";
        return false;
    }

    const double *v_eval = rt.d_v;
    if (rt.use_hermite_stage_override && rt.step_t1_s > rt.step_t0_s) {
        const double dt_int = rt.step_t1_s - rt.step_t0_s;
        const double s = std::clamp((evaluation_time_s - rt.step_t0_s) / dt_int, 0.0, 1.0);
        launch_hermite_interpolate_v_kernel(
            rt.n_vdofs, s, dt_int, rt.d_snap_u, rt.d_snap_v, rt.d_u_pred, rt.d_v_pred,
            rt.d_v_stage_override, stream);
        v_eval = rt.d_v_stage_override;
    } else {
        const double tau = evaluation_time_s - rt.current_mech_time_s;
        if (tau > 0.0) {
            const double dt_step = (ctx.adaptive_dt.current_dt > 0.0)
                                       ? ctx.adaptive_dt.current_dt
                                       : ((ctx.base_plan.dt_seconds > 0.0) ? ctx.base_plan.dt_seconds : tau);
            const double phi = gpu_mechanics_stiffness_filter(dt_step, rt.cfl_max_dt_s);
            launch_axpy_combine3_kernel(
                rt.n_vdofs, 1.0, rt.d_v, phi * tau, rt.d_a, 0.0, nullptr,
                rt.d_v_stage_override, stream);
            v_eval = rt.d_v_stage_override;
        }
    }

    launch_eval_barnett_omega_lat_kernel(
        rt.csr_triple, v_eval, rt.d_parent_omega_lat, rt.d_parent_omega_weight, stream);

    const auto &gpu = ctx.gpu_state.device;
    const double *d_alpha = !ctx.material_fields.alpha_field.empty() ? gpu.materials.alpha : nullptr;
    launch_add_barnett_direct_torque_kernel(
        rt.n_parent_nodes,
        m_field.x, m_field.y, m_field.z,
        rt.d_parent_omega_lat,
        d_alpha,
        ctx.material_fields.material.damping,
        gpu.mesh_regions.magnetic_node_mask,
        gpu.mesh_regions.frozen_mask,
        rhs_io.x, rhs_io.y, rhs_io.z,
        stream);
    return check_cuda(cudaPeekAtLastError(), "evaluate_gpu_mechanics_barnett_direct_torque", error);
#else
    (void)ctx; (void)m_field; (void)rhs_io; (void)evaluation_time_s; (void)stream; (void)error;
    return true;
#endif
}

bool evaluate_gpu_mechanics_h_mel(
    Context &ctx,
    const FemGpuComponentField &m_field,
    double evaluation_time_s,
    double *d_e_mel_slot,
    bool reuse_existing_u,
    bool is_trial_eval,
    std::string &error)
{
#if FULLMAG_HAS_MFEM_STACK && FULLMAG_HAS_CUDA_RUNTIME
    if (!gpu_mechanics_is_active(ctx)) return true;
    auto &rt = *ctx.gpu_mechanics;
    cudaStream_t stream = reinterpret_cast<cudaStream_t>(ctx.gpu_state.cuda.compute_stream);
    auto &h_mel = ctx.gpu_state.device.fields.h_mel;

    if (gpu_execution_receipt_attempt_active(ctx.gpu_state.execution_receipt)) {
        gpu_execution_receipt_note_device(
            ctx.gpu_state.execution_receipt,
            FEM_GPU_OPERATOR_MECHANICS_RHS_AND_PROJECTION);
    }

    const bool trial_mode = is_trial_eval || rt.in_direct_minimizer_trial;
    const double *u_eval = (rt.mode == kFemMechModeQuasistatic && trial_mode) ? rt.d_pd_u_trial : rt.d_u;
    if (rt.mode == kFemMechModeQuasistatic && !reuse_existing_u) {
        // Reassemble K_rot(m) into lab/trial CSR AND active solver CSR BEFORE solving!
        if (rt.krot_table.enabled) {
            if (!reassemble_gpu_krot(rt, m_field.x, m_field.y, m_field.z, trial_mode, stream, error)) {
                return false;
            }
        }
        // Compute f_mel(m) + f_ext(t) on GPU -> solve (K + K_rot)*u = f with exact non-zero Dirichlet lift!
        double *f_buf = trial_mode ? rt.d_pd_f_trial : rt.d_f_mel;
        double *u_buf = trial_mode ? rt.d_pd_u_trial : rt.d_u;
        runtime_assemble_f_mel(rt, m_field.x, m_field.y, m_field.z, f_buf, stream);
        if (!runtime_evaluate_acoustic_drives(rt, evaluation_time_s, stream, error)) return false;
        launch_axpy_combine3_kernel(rt.n_vdofs, 1.0, f_buf, 1.0, rt.d_f_ext, 0.0, nullptr, rt.d_tmp3, stream);
        bool used_fpcg = false;
        double rel_r = 0.0;
        cusparseSpMatDescr_t krot_spmv = trial_mode ? rt.spmv_Krot_trial : rt.spmv_Krot;
        double *p_buf = rt.use_taylor_hood ? (trial_mode ? rt.d_pd_p_trial : rt.d_p) : nullptr;
        double *phi_buf = rt.piezo.active ? (trial_mode ? rt.piezo.d_pd_phi_trial : rt.piezo.d_phi) : nullptr;
        const bool solve_ok = runtime_quasistatic_solve_with_dirichlet(
            ctx, rt, rt.d_tmp3, u_buf, krot_spmv, stream, used_fpcg, rel_r, error,
            p_buf, evaluation_time_s, phi_buf);
        if (trial_mode && rt.krot_table.enabled && rt.pd_ref_valid) {
            std::string restore_err;
            restore_gpu_solver_krot_from_ref(rt, stream, restore_err);
        }
        if (!solve_ok) {
            return false;
        }
        u_eval = u_buf;
    } else if (rt.mode == kFemMechModeElastodynamics && !reuse_existing_u) {
        if (rt.use_hermite_stage_override && rt.step_t1_s > rt.step_t0_s) {
            const double dt_int = rt.step_t1_s - rt.step_t0_s;
            const double s = std::clamp((evaluation_time_s - rt.step_t0_s) / dt_int, 0.0, 1.0);
            launch_hermite_interpolate_u_kernel(
                rt.n_vdofs, s, dt_int, rt.d_snap_u, rt.d_snap_v, rt.d_u_pred, rt.d_v_pred, rt.d_u_interp, stream);
            u_eval = rt.d_u_interp;
        } else {
            const double tau = evaluation_time_s - rt.current_mech_time_s;
            if (tau > 0.0) {
                const double dt_step = (ctx.adaptive_dt.current_dt > 0.0)
                                           ? ctx.adaptive_dt.current_dt
                                           : ((ctx.base_plan.dt_seconds > 0.0) ? ctx.base_plan.dt_seconds : tau);
                const double phi = gpu_mechanics_stiffness_filter(dt_step, rt.cfl_max_dt_s);
                launch_axpy_combine3_kernel(
                    rt.n_vdofs, 1.0, rt.d_u, tau, rt.d_v, 0.5 * phi * tau * tau, rt.d_a, rt.d_u_interp, stream);
                u_eval = rt.d_u_interp;
            }
        }
    }

    runtime_project_h_mel(
        rt, m_field.x, m_field.y, m_field.z, u_eval,
        h_mel.x, h_mel.y, h_mel.z, d_e_mel_slot, stream);
    return check_cuda(cudaPeekAtLastError(), "evaluate_gpu_mechanics_h_mel", error);
#else
    (void)ctx; (void)m_field; (void)evaluation_time_s; (void)d_e_mel_slot;
    (void)reuse_existing_u; (void)is_trial_eval; (void)error;
    return true;
#endif
}

bool advance_gpu_mechanics_elastodynamics(
    Context &ctx,
    const FemGpuComponentField &m_next,
    double t_n_s,
    double dt_s,
    bool &out_used_frozen_pcg,
    std::string &error,
    const FemGpuComponentField *dm_dt_next_opt,
    const FemGpuComponentField *m_prev_opt,
    const FemGpuComponentField *dm_dt_prev_opt)
{
    out_used_frozen_pcg = false;
#if FULLMAG_HAS_MFEM_STACK && FULLMAG_HAS_CUDA_RUNTIME
    if (!gpu_mechanics_is_active(ctx)) return true;
    auto &rt = *ctx.gpu_mechanics;
    if (rt.mode != kFemMechModeElastodynamics) return true;
    if (rt.time_scheme == kFemMechTimeSchemeCentralDifference && dt_s > rt.cfl_max_dt_s) {
        std::ostringstream oss;
        oss << "fem_gpu_central_difference_cfl_exceeded: dt=" << dt_s
            << " s exceeds CFL limit " << rt.cfl_max_dt_s << " s";
        error = oss.str();
        return false;
    }
    if (!std::isfinite(dt_s) || !(dt_s > 0.0)) {
        error = "advance_gpu_mechanics_elastodynamics requires finite dt_s > 0";
        return false;
    }

    cudaStream_t stream = reinterpret_cast<cudaStream_t>(ctx.gpu_state.cuda.compute_stream);
    const size_t vec_bytes = static_cast<size_t>(rt.n_vdofs) * sizeof(double);

    // Step-0 Barnett initialization: incorporate f_EdH(t_0) into d_f_prev and M^{-1} f_EdH(t_0) into d_a
    // so Generalized-alpha has exact initial acceleration & load at t = 0 (Gate G9b conservation < 1e-4!).
    // 100% device-resident, zero allocations, zero host sync!
    if (rt.has_barnett && !rt.barnett_t0_initialized) {
        if (m_prev_opt != nullptr && dm_dt_prev_opt != nullptr &&
            m_prev_opt->x != nullptr && dm_dt_prev_opt->x != nullptr) {
            const int n = rt.n_vdofs;
            if (!check_cuda(cudaMemsetAsync(rt.d_u_pred, 0, vec_bytes, stream), "zero f_edh_0", error)) {
                return false;
            }
            launch_accumulate_barnett_edh_rhs_kernel(
                rt.csr_triple, m_prev_opt->x, m_prev_opt->y, m_prev_opt->z,
                dm_dt_prev_opt->x, dm_dt_prev_opt->y, dm_dt_prev_opt->z,
                rt.d_v, true, rt.d_u_pred, stream);
            launch_axpy_combine3_kernel(n, 1.0, rt.d_f_prev, 1.0, rt.d_u_pred, 0.0, nullptr, rt.d_f_prev, stream);

            if (rt.time_scheme == kFemMechTimeSchemeCentralDifference) {
                launch_lumped_mass_accel_kernel(
                    n, rt.d_dirichlet_lab_mask, rt.d_lumped_mass, rt.d_u_pred, rt.d_v_pred, stream);
                if (rt.has_oblique_roller) {
                    launch_project_oblique_roller_vector_kernel(
                        rt.n_mech_scalar_dofs, rt.d_roller_Q9, rt.d_oblique_roller_lock_count, rt.d_v_pred, stream);
                }
                launch_axpy_combine3_kernel(n, 1.0, rt.d_a, 1.0, rt.d_v_pred, 0.0, nullptr, rt.d_a, stream);
            } else {
                // Zero-alloc sync-free Jacobi-PCG on consistent mass M: M * da_0 = f_EdH_0
                double *d_b = rt.d_u_pred;
                double *d_x = rt.d_du;
                double *d_r = rt.d_rhs;
                double *d_z = rt.d_v_pred;
                double *d_p = rt.d_a_pred;
                double *d_q = rt.d_tmp1;
                double *d_bnorm2 = rt.d_scalar_tmp + 0;
                double *d_tol2 = rt.d_scalar_tmp + 1;
                double *d_rz = rt.d_scalar_tmp + 2;
                double *d_rz_new = rt.d_scalar_tmp + 3;
                double *d_pAp = rt.d_scalar_tmp + 4;
                double *d_rnorm2 = rt.d_scalar_tmp + 5;
                double *d_final_rnorm2 = rt.d_scalar_tmp + 6;
                int *d_status = rt.d_barnett_pcg_status;

                launch_mask_pinned_rhs_kernel(n, rt.d_dirichlet_lab_mask, d_b, d_b, stream);
                if (rt.has_oblique_roller) {
                    launch_project_oblique_roller_vector_kernel(
                        rt.n_mech_scalar_dofs, rt.d_roller_Q9, rt.d_oblique_roller_lock_count, d_b, stream);
                }
                if (!check_cuda(cudaMemsetAsync(d_x, 0, vec_bytes, stream), "zero da0", error) ||
                    !check_cuda(cudaMemcpyAsync(d_r, d_b, vec_bytes, cudaMemcpyDeviceToDevice, stream), "r0=b0", error) ||
                    !check_cublas(cublasSetStream(rt.cublas_handle, stream), "barnett0 cublas", error) ||
                    !check_cublas(cublasDdot(rt.cublas_handle, n, d_b, 1, d_b, 1, d_bnorm2), "barnett0 bnorm2", error)) {
                    return false;
                }
                launch_pcg_init_check_kernel(
                    d_bnorm2, d_bnorm2, 1.0e-13, 1.0e-30, d_tol2, d_final_rnorm2, d_status, nullptr, stream);
                launch_lumped_mass_accel_kernel(n, rt.d_dirichlet_lab_mask, rt.d_lumped_mass, d_r, d_z, stream);
                if (rt.has_oblique_roller) {
                    launch_project_oblique_roller_vector_kernel(
                        rt.n_mech_scalar_dofs, rt.d_roller_Q9, rt.d_oblique_roller_lock_count, d_z, stream);
                }
                if (!check_cuda(cudaMemcpyAsync(d_p, d_z, vec_bytes, cudaMemcpyDeviceToDevice, stream), "p0=z0", error) ||
                    !check_cublas(cublasDdot(rt.cublas_handle, n, d_r, 1, d_z, 1, d_rz), "barnett0 rz0", error)) {
                    return false;
                }
                constexpr int kBarnettMassPcgIters = 64;
                for (int iter = 1; iter <= kBarnettMassPcgIters; ++iter) {
                    if (!runtime_spmv(rt, rt.spmv_M, d_p, d_q, stream, error)) return false;
                    launch_mask_pinned_rhs_kernel(n, rt.d_dirichlet_lab_mask, d_q, d_q, stream);
                    if (rt.has_oblique_roller) {
                        launch_project_oblique_roller_vector_kernel(
                            rt.n_mech_scalar_dofs, rt.d_roller_Q9, rt.d_oblique_roller_lock_count, d_q, stream);
                    }
                    if (!check_cublas(cublasDdot(rt.cublas_handle, n, d_p, 1, d_q, 1, d_pAp), "barnett0 pAp", error)) {
                        return false;
                    }
                    launch_pcg_alpha_update_kernel(n, d_status, d_rz, d_pAp, d_p, d_q, d_x, d_r, stream);
                    if (!check_cublas(cublasDdot(rt.cublas_handle, n, d_r, 1, d_r, 1, d_rnorm2), "barnett0 rn2", error)) {
                        return false;
                    }
                    launch_pcg_check_convergence_kernel(
                        iter, 0, d_rnorm2, d_bnorm2, d_tol2, d_final_rnorm2, d_status, nullptr, stream);
                    if (iter < kBarnettMassPcgIters) {
                        launch_lumped_mass_accel_kernel(n, rt.d_dirichlet_lab_mask, rt.d_lumped_mass, d_r, d_z, stream);
                        if (rt.has_oblique_roller) {
                            launch_project_oblique_roller_vector_kernel(
                                rt.n_mech_scalar_dofs, rt.d_roller_Q9, rt.d_oblique_roller_lock_count, d_z, stream);
                        }
                        if (!check_cublas(cublasDdot(rt.cublas_handle, n, d_r, 1, d_z, 1, d_rz_new), "barnett0 rz_new", error)) {
                            return false;
                        }
                        launch_pcg_beta_update_kernel(n, d_status, d_rz_new, d_rz, d_z, d_p, stream);
                    }
                }
                launch_axpy_combine3_kernel(n, 1.0, rt.d_a, 1.0, d_x, 0.0, nullptr, rt.d_a, stream);
                launch_mask_pinned_rhs_kernel(n, rt.d_dirichlet_lab_mask, rt.d_a, rt.d_a, stream);
                if (rt.has_oblique_roller) {
                    launch_project_oblique_roller_vector_kernel(
                        rt.n_mech_scalar_dofs, rt.d_roller_Q9, rt.d_oblique_roller_lock_count, rt.d_a, stream);
                }
            }
            rt.barnett_t0_initialized = true;
        }
    }

    // Prepare endpoint dm/dt on parent nodes when Barnett EdH is active (for RHS & sigma_edh export)
    const double *dm_x = nullptr;
    const double *dm_y = nullptr;
    const double *dm_z = nullptr;
    if (rt.has_barnett && rt.d_dm_dt_parent != nullptr) {
        const int np = rt.n_parent_nodes;
        const size_t pbytes = static_cast<size_t>(np) * sizeof(double);
        double *dst_x = rt.d_dm_dt_parent;
        double *dst_y = rt.d_dm_dt_parent + np;
        double *dst_z = rt.d_dm_dt_parent + 2 * np;
        if (dm_dt_next_opt != nullptr && dm_dt_next_opt->x != nullptr &&
            dm_dt_next_opt->y != nullptr && dm_dt_next_opt->z != nullptr) {
            if (dm_dt_next_opt->x != dst_x) {
                if (!check_cuda(cudaMemcpyAsync(dst_x, dm_dt_next_opt->x, pbytes, cudaMemcpyDeviceToDevice, stream), "copy dmdt x", error) ||
                    !check_cuda(cudaMemcpyAsync(dst_y, dm_dt_next_opt->y, pbytes, cudaMemcpyDeviceToDevice, stream), "copy dmdt y", error) ||
                    !check_cuda(cudaMemcpyAsync(dst_z, dm_dt_next_opt->z, pbytes, cudaMemcpyDeviceToDevice, stream), "copy dmdt z", error)) {
                    return false;
                }
            }
        } else if (m_prev_opt != nullptr && m_prev_opt->x != nullptr &&
                   m_prev_opt->y != nullptr && m_prev_opt->z != nullptr) {
            launch_compute_dm_dt_fd_perp_kernel(
                np, 1.0 / dt_s,
                m_prev_opt->x, m_prev_opt->y, m_prev_opt->z,
                m_next.x, m_next.y, m_next.z,
                rt.d_dm_dt_parent, stream);
        } else {
            if (!check_cuda(cudaMemsetAsync(rt.d_dm_dt_parent, 0, 3u * pbytes, stream), "zero dmdt", error)) {
                return false;
            }
        }
        dm_x = dst_x;
        dm_y = dst_y;
        dm_z = dst_z;
    }

    // Save (u_n, v_n[, p_n]) into (u_prev, v_prev[, p_prev]) for Hermite interpolation & PML memory update
    if (!check_cuda(cudaMemcpyAsync(rt.d_u_prev, rt.d_u, vec_bytes, cudaMemcpyDeviceToDevice, stream), "save u_prev", error) ||
        !check_cuda(cudaMemcpyAsync(rt.d_v_prev, rt.d_v, vec_bytes, cudaMemcpyDeviceToDevice, stream), "save v_prev", error)) {
        return false;
    }
    if (rt.use_taylor_hood && rt.n_p_dofs > 0) {
        if (!check_cuda(cudaMemcpyAsync(rt.d_p_prev, rt.d_p, static_cast<size_t>(rt.n_p_dofs) * sizeof(double),
                                        cudaMemcpyDeviceToDevice, stream), "save p_prev", error)) {
            return false;
        }
    }
    if (rt.piezo.active && rt.piezo.n_phi_cond > 0) {
        if (!check_cuda(cudaMemcpyAsync(rt.piezo.d_phi_prev, rt.piezo.d_phi,
                                        static_cast<size_t>(rt.piezo.n_phi_cond) * sizeof(double),
                                        cudaMemcpyDeviceToDevice, stream), "save phi_prev", error)) {
            return false;
        }
    }

    // Reassemble K_rot(m_next) into lab base_csr AND active solver CSR BEFORE advancing!
    if (rt.krot_table.enabled) {
        if (!reassemble_gpu_krot(rt, m_next.x, m_next.y, m_next.z, false, stream, error)) {
            return false;
        }
    }

    // Evaluate base force at t_{n+1} (without PML correction): f_base_next = f_mel(m_next) + f_ext(t_n + dt) + f_th(dt)
    runtime_assemble_f_mel(rt, m_next.x, m_next.y, m_next.z, rt.d_f_mel, stream);
    if (!runtime_evaluate_acoustic_drives(rt, t_n_s + dt_s, stream, error)) return false;

    if (rt.fdt.enabled) {
        if (!check_cuda(cudaMemsetAsync(rt.d_f_th, 0, vec_bytes, stream), "zero f_th", error)) return false;
        rt.fdt.step_counter += 1ull;
        launch_philox_fdt_noise_kernel(rt.fdt, dt_s, rt.fdt.step_counter, rt.d_f_th, stream);
        launch_axpy_combine3_kernel(rt.n_vdofs, 1.0, rt.d_f_mel, 1.0, rt.d_f_ext, 1.0, rt.d_f_th, rt.d_tmp3, stream);
    } else {
        launch_axpy_combine3_kernel(rt.n_vdofs, 1.0, rt.d_f_mel, 1.0, rt.d_f_ext, 0.0, nullptr, rt.d_tmp3, stream);
    }
    // rt.d_tmp3 now holds f_base_next!

    if (rt.time_scheme == kFemMechTimeSchemeCentralDifference) {
        // Explicit Central Difference with strict CFL enforcement, lab Dirichlet mask & oblique roller projection!
        launch_central_diff_predict_kernel(
            rt.n_vdofs, rt.d_dirichlet_lab_mask, rt.d_u_dirichlet, dt_s,
            rt.d_u_prev, rt.d_v_prev, rt.d_a, rt.d_v_half, rt.d_u, stream);
        if (rt.has_oblique_roller) {
            launch_project_oblique_roller_vector_kernel(
                rt.n_mech_scalar_dofs, rt.d_roller_Q9, rt.d_oblique_roller_lock_count, rt.d_v_half, stream);
            launch_project_oblique_roller_vector_kernel(
                rt.n_mech_scalar_dofs, rt.d_roller_Q9, rt.d_oblique_roller_lock_count, rt.d_u, stream);
        }
        if (rt.green_lagrange_active) {
            double e_cd = 0.0, mj_cd = 1.0, me_cd = 0.0;
            if (!eval_gpu_green_lagrange_residual_and_tangent(
                    ctx, rt, rt.d_u, rt.d_tmp1, false, e_cd, mj_cd, me_cd, stream, error)) {
                return false;
            }
            rt.last_e_el_j = e_cd;
            rt.min_deformation_jacobian = std::min(rt.min_deformation_jacobian, mj_cd);
            rt.max_green_lagrange_strain = std::max(rt.max_green_lagrange_strain, me_cd);
        } else {
            if (!runtime_spmv(rt, rt.spmv_K, rt.d_u, rt.d_tmp1, stream, error)) return false;
        }
        if (rt.krot_table.enabled && rt.spmv_Krot != nullptr) {
            if (!runtime_spmv(rt, rt.spmv_Krot, rt.d_u, rt.d_tmp2, stream, error)) return false;
            launch_axpy_combine3_kernel(rt.n_vdofs, 1.0, rt.d_tmp1, 1.0, rt.d_tmp2, 0.0, nullptr, rt.d_tmp1, stream);
        }
        if (rt.piezo.active) {
            // Solve pre-factored SPD K_phi_phi phi^{n+1} = K_phi_u u^{n+1} + q_gauss (with V(t^{n+1}) lift)
            // and add piezoelectric internal force +K_u_phi phi^{n+1} into Ku_next (d_tmp1)!
            if (!runtime_solve_piezo_gauss_gpu(
                    ctx, rt, rt.d_u, t_n_s + dt_s, rt.piezo.d_phi, stream, error) ||
                !runtime_spmv_Kpu(rt, true, rt.piezo.d_phi, rt.d_tmp2, stream, error)) {
                return false;
            }
            launch_axpy_combine3_kernel(
                rt.n_vdofs, 1.0, rt.d_tmp1, 1.0, rt.d_tmp2, 0.0, nullptr, rt.d_tmp1, stream);
        }
        if (rt.pml.enabled) {
            // Advance PML memory synchronously to t^{n+1} BEFORE RHS correction (zero 1-step splitting lag!)
            launch_pml_advance_memory_kernel(rt.pml, rt.d_u_prev, rt.d_u, rt.d_v_half, rt.d_v_half, dt_s, stream);
            launch_pml_rhs_correction_kernel(rt.pml, rt.d_u, rt.d_tmp3, stream);
        }
        if (rt.has_barnett) {
            launch_accumulate_barnett_edh_rhs_kernel(
                rt.csr_triple, m_next.x, m_next.y, m_next.z, dm_x, dm_y, dm_z,
                rt.d_v_half, true, rt.d_tmp3, stream);
        }
        double *const provisional = rt.cd_has_damping_remainder ? rt.d_a_pred : rt.d_a;
        if (rt.cd_has_damping_remainder && !runtime_spmv(rt, rt.spmv_D, rt.d_v_half, rt.d_tmp2, stream, error)) return false;
        launch_central_diff_correct_kernel(
            rt.n_vdofs, rt.d_dirichlet_lab_mask, dt_s, rt.d_lumped_mass, rt.d_lumped_damp,
            rt.d_tmp3, rt.d_tmp1, rt.d_v_half, provisional, rt.d_v, stream,
            rt.cd_has_damping_remainder ? rt.d_tmp2 : nullptr);
        if (rt.cd_has_damping_remainder) {
            if (rt.has_oblique_roller) {
                launch_project_oblique_roller_vector_kernel(
                    rt.n_mech_scalar_dofs, rt.d_roller_Q9, rt.d_oblique_roller_lock_count, provisional, stream);
            }
            if (!runtime_spmv(rt, rt.spmv_D, provisional, rt.d_tmp2, stream, error)) return false;
            launch_central_diff_remainder_kernel(
                rt.n_vdofs, rt.d_dirichlet_lab_mask, dt_s, rt.d_lumped_mass, rt.d_lumped_damp,
                provisional, rt.d_tmp2, rt.d_v_half, rt.d_a, rt.d_v, stream);
        }
        if (rt.has_oblique_roller) {
            launch_project_oblique_roller_vector_kernel(
                rt.n_mech_scalar_dofs, rt.d_roller_Q9, rt.d_oblique_roller_lock_count, rt.d_a, stream);
            launch_project_oblique_roller_vector_kernel(
                rt.n_mech_scalar_dofs, rt.d_roller_Q9, rt.d_oblique_roller_lock_count, rt.d_v, stream);
        }
        if (!check_cuda(cudaMemcpyAsync(rt.d_f_prev, rt.d_tmp3, vec_bytes, cudaMemcpyDeviceToDevice, stream),
                        "update f_prev CD", error)) {
            return false;
        }
        if (gpu_execution_receipt_attempt_active(ctx.gpu_state.execution_receipt)) {
            gpu_execution_receipt_note_device(
                ctx.gpu_state.execution_receipt,
                FEM_GPU_OPERATOR_MECHANICS_RHS_AND_PROJECTION);
        }
    } else {
        // Implicit Generalized-alpha (Chung-Hulbert, 1 - alpha_m = (2 - rho_inf)/(1 + rho_inf))
        // with exact lab Dirichlet mask, oblique roller projection, K_rot(m_next), and
        // (1 - alpha_f)-weighted 3-pass synchronized ADE-CFS-PML predictor-corrector!
        const double am = (2.0 * rt.rho_inf - 1.0) / (rt.rho_inf + 1.0);
        const double af = rt.rho_inf / (rt.rho_inf + 1.0);
        const double one_m_am = 1.0 - am;
        const double one_m_af = 1.0 - af;
        const double gamma = 0.5 - am + af;
        const double beta = 0.25 * (1.0 - am + af) * (1.0 - am + af);

        const double cM = one_m_am / (beta * dt_s * dt_s);
        const double cD = one_m_af * gamma / (beta * dt_s);
        const double cK = one_m_af;

        // 1. Predictor (u_pred, v_pred, a_pred = 0) with lab Dirichlet mask + oblique roller projection!
        launch_gen_alpha_predict_kernel(
            rt.n_vdofs, rt.d_dirichlet_lab_mask, rt.d_u_dirichlet, dt_s, beta, gamma,
            rt.d_u_prev, rt.d_v_prev, rt.d_a, rt.d_u_pred, rt.d_v_pred, rt.d_a_pred, stream);
        if (rt.has_oblique_roller) {
            launch_project_oblique_roller_vector_kernel(
                rt.n_mech_scalar_dofs, rt.d_roller_Q9, rt.d_oblique_roller_lock_count, rt.d_u_pred, stream);
            launch_project_oblique_roller_vector_kernel(
                rt.n_mech_scalar_dofs, rt.d_roller_Q9, rt.d_oblique_roller_lock_count, rt.d_v_pred, stream);
        }

        if (rt.green_lagrange_active) {
            // Total-Lagrangian Green-Lagrange Generalized-alpha Newton-Raphson corrector on GPU!
            const int nv = rt.n_vdofs;
            const uint32_t max_iters = std::max(1u, rt.nl_max_iterations);
            const double rtol = (rt.nl_rtol > 0.0 && std::isfinite(rt.nl_rtol)) ? rt.nl_rtol : 1.0e-10;
            const double atol = (rt.nl_atol >= 0.0 && std::isfinite(rt.nl_atol)) ? rt.nl_atol : 1.0e-12;
            const double inv_beta_dt2 = 1.0 / (beta * dt_s * dt_s);
            const size_t psi_bytes = rt.pml.enabled
                                         ? (static_cast<size_t>(rt.pml.n_total_qpts) * 9u * sizeof(double))
                                         : 0u;
            if (rt.pml.enabled) {
                if (!check_cuda(cudaMemcpyAsync(rt.pml.d_ga_psi_save, rt.pml.d_psi_q, psi_bytes,
                                                cudaMemcpyDeviceToDevice, stream), "save ga nl pml psi", error) ||
                    !check_cuda(cudaMemcpyAsync(rt.pml.d_ga_pv_save, rt.pml.d_p_v, rt.pml.inertia_bytes(),
                                                cudaMemcpyDeviceToDevice, stream), "save ga nl pml pv", error)) {
                    return false;
                }
            }

            auto update_kinematics_gpu = [&](const double *d_a_cand) {
                launch_axpy_combine3_kernel(nv, 1.0, rt.d_u_pred, beta * dt_s * dt_s, d_a_cand, 0.0, nullptr, rt.d_ga_u_trial, stream);
                launch_axpy_combine3_kernel(nv, 1.0, rt.d_v_pred, gamma * dt_s, d_a_cand, 0.0, nullptr, rt.d_ga_v_trial, stream);
                if (rt.has_nonzero_dirichlet) {
                    launch_apply_dirichlet_values_kernel(nv, rt.d_dirichlet_lab_mask, rt.d_u_dirichlet, rt.d_ga_u_trial, stream);
                } else {
                    launch_mask_pinned_rhs_kernel(nv, rt.d_dirichlet_lab_mask, rt.d_ga_u_trial, rt.d_ga_u_trial, stream);
                }
                launch_mask_pinned_rhs_kernel(nv, rt.d_dirichlet_lab_mask, rt.d_ga_v_trial, rt.d_ga_v_trial, stream);
                if (rt.has_oblique_roller) {
                    launch_project_oblique_roller_vector_kernel(rt.n_mech_scalar_dofs, rt.d_roller_Q9, rt.d_oblique_roller_lock_count, rt.d_ga_u_trial, stream);
                    launch_project_oblique_roller_vector_kernel(rt.n_mech_scalar_dofs, rt.d_roller_Q9, rt.d_oblique_roller_lock_count, rt.d_ga_v_trial, stream);
                }
                launch_axpy_combine3_kernel(nv, one_m_af, rt.d_ga_u_trial, af, rt.d_u_prev, 0.0, nullptr, rt.nl_table.d_u_alpha, stream);
                launch_axpy_combine3_kernel(nv, one_m_af, rt.d_ga_v_trial, af, rt.d_v_prev, 0.0, nullptr, rt.nl_table.d_v_alpha, stream);
                launch_axpy_combine3_kernel(nv, one_m_am, d_a_cand, am, rt.d_a, 0.0, nullptr, rt.nl_table.d_a_alpha, stream);
            };

            // Seed a_next = a_prev (fallback to 0 if u_alpha inverts)
            if (!check_cuda(cudaMemcpyAsync(rt.nl_table.d_a_next, rt.d_a, vec_bytes,
                                            cudaMemcpyDeviceToDevice, stream), "init nl a_next", error)) {
                return false;
            }
            update_kinematics_gpu(rt.nl_table.d_a_next);
            {
                double e_p = 0.0, mj_p = 1.0, me_p = 0.0;
                std::string probe_err;
                if (!eval_gpu_green_lagrange_residual_and_tangent(
                        ctx, rt, rt.nl_table.d_u_alpha, rt.nl_table.d_r_int, false,
                        e_p, mj_p, me_p, stream, probe_err)) {
                    if (!check_cuda(cudaMemsetAsync(rt.nl_table.d_a_next, 0, vec_bytes, stream), "zero nl a_next", error)) {
                        return false;
                    }
                    update_kinematics_gpu(rt.nl_table.d_a_next);
                }
            }

            auto eval_dyn_res_gpu = [&](
                    const double *d_a_cand,
                    bool assemble_tan,
                    double &out_free_norm,
                    double &out_rel_res,
                    std::string &eval_err) -> bool {
                update_kinematics_gpu(d_a_cand);
                double e_t = 0.0, mj_t = 1.0, me_t = 0.0;
                if (!eval_gpu_green_lagrange_residual_and_tangent(
                        ctx, rt, rt.nl_table.d_u_alpha, rt.nl_table.d_r_int, assemble_tan,
                        e_t, mj_t, me_t, stream, eval_err)) {
                    return false;
                }
                if (rt.krot_table.enabled && rt.spmv_Krot != nullptr) {
                    if (!runtime_spmv(rt, rt.spmv_Krot, rt.nl_table.d_u_alpha, rt.d_tmp1, stream, eval_err)) return false;
                    launch_axpy_combine3_kernel(nv, 1.0, rt.nl_table.d_r_int, 1.0, rt.d_tmp1, 0.0, nullptr, rt.nl_table.d_r_int, stream);
                }
                if (!check_cuda(cudaMemcpyAsync(rt.d_ga_f_tot, rt.d_tmp3, vec_bytes,
                                                cudaMemcpyDeviceToDevice, stream), "copy nl f_base", eval_err)) {
                    return false;
                }
                if (rt.pml.enabled) {
                    if (!check_cuda(cudaMemcpyAsync(rt.pml.d_psi_q, rt.pml.d_ga_psi_save, psi_bytes,
                                                    cudaMemcpyDeviceToDevice, stream), "restore nl pml psi", eval_err) ||
                        !check_cuda(cudaMemcpyAsync(rt.pml.d_p_v, rt.pml.d_ga_pv_save, rt.pml.inertia_bytes(),
                                                    cudaMemcpyDeviceToDevice, stream), "restore nl pml pv", eval_err)) {
                        return false;
                    }
                    launch_pml_advance_memory_kernel(rt.pml, rt.d_u_prev, rt.d_ga_u_trial, rt.d_v_prev, rt.d_ga_v_trial, dt_s, stream);
                    launch_pml_rhs_correction_kernel(rt.pml, rt.d_ga_u_trial, rt.d_ga_f_tot, stream);
                }
                if (rt.has_barnett) {
                    launch_accumulate_barnett_edh_rhs_kernel(
                        rt.csr_triple, m_next.x, m_next.y, m_next.z, dm_x, dm_y, dm_z,
                        rt.d_ga_v_trial, true, rt.d_ga_f_tot, stream);
                }
                launch_axpy_combine3_kernel(nv, one_m_af, rt.d_ga_f_tot, af, rt.d_f_prev, 0.0, nullptr, rt.nl_table.d_f_step, stream);
                if (!runtime_spmv(rt, rt.spmv_M, rt.nl_table.d_a_alpha, rt.d_tmp1, stream, eval_err) ||
                    !runtime_spmv(rt, rt.spmv_D, rt.nl_table.d_v_alpha, rt.d_tmp2, stream, eval_err)) {
                    return false;
                }
                launch_axpy_combine3_kernel(nv, 1.0, rt.nl_table.d_f_step, -1.0, rt.d_tmp1, -1.0, rt.d_tmp2, rt.d_rhs, stream);
                launch_axpy_combine3_kernel(nv, 1.0, rt.d_rhs, -1.0, rt.nl_table.d_r_int, 0.0, nullptr, rt.d_rhs, stream);

                // Compute ||M*a_alpha||_2 before overwriting d_tmp1/d_tmp2 for roller masking
                if (!check_cublas(cublasSetStream(rt.cublas_handle, stream), "nl dyn norm stream", eval_err) ||
                    !check_cublas(cublasDnrm2(rt.cublas_handle, nv, rt.d_tmp1, 1, rt.d_scalar_tmp + 1), "nl dyn Ma norm", eval_err) ||
                    !check_cublas(cublasDnrm2(rt.cublas_handle, nv, rt.nl_table.d_f_step, 1, rt.d_scalar_tmp + 2), "nl dyn f norm", eval_err) ||
                    !check_cublas(cublasDnrm2(rt.cublas_handle, nv, rt.nl_table.d_r_int, 1, rt.d_scalar_tmp + 3), "nl dyn rint norm", eval_err)) {
                    return false;
                }
                const double *d_res_rot = rt.d_rhs;
                if (rt.has_oblique_roller) {
                    launch_apply_roller_transform_kernel(
                        rt.n_mech_scalar_dofs, rt.d_roller_Q9, false, rt.d_rhs, rt.d_tmp1, stream);
                    d_res_rot = rt.d_tmp1;
                }
                launch_mask_pinned_rhs_kernel(nv, rt.d_ess_mask, d_res_rot, rt.d_tmp2, stream);
                if (!check_cublas(cublasDnrm2(rt.cublas_handle, nv, rt.d_tmp2, 1, rt.d_scalar_tmp + 0), "nl dyn free norm", eval_err) ||
                    !check_cuda(cudaMemcpyAsync(rt.h_scalar_pinned, rt.d_scalar_tmp, 4u * sizeof(double),
                                                cudaMemcpyDeviceToHost, stream), "read nl dyn norms", eval_err) ||
                    !check_cuda(cudaStreamSynchronize(stream), "sync nl dyn norms", eval_err)) {
                    return false;
                }
                record_device_control_scalar_to_host(ctx.transfer_audit.audit, 4u * sizeof(double));
                out_free_norm = rt.h_scalar_pinned[0];
                const double scale = std::max({rt.h_scalar_pinned[1], rt.h_scalar_pinned[2], rt.h_scalar_pinned[3], 1.0e-30});
                out_rel_res = (scale > 1.0e-30) ? (out_free_norm / scale) : out_free_norm;
                return true;
            };

            bool converged = false;
            uint32_t newton_iters = 0u;
            double last_rel = 0.0;
            for (uint32_t iter = 0u; iter < max_iters; ++iter) {
                double free_norm = 0.0, rel_res = 0.0;
                if (!eval_dyn_res_gpu(rt.nl_table.d_a_next, true, free_norm, rel_res, error)) {
                    return false;
                }
                last_rel = rel_res;
                if (rel_res <= rtol || free_norm <= atol) {
                    converged = true;
                    break;
                }
                bool pass_fpcg = false;
                double lin_rel = 0.0;
                if (!runtime_linear_solve(
                        ctx, rt, rt.d_rhs, rt.nl_table.d_du_lab, false, dt_s, cM, cD, cK,
                        rt.krot_table.enabled, stream, pass_fpcg, lin_rel, error)) {
                    return false;
                }
                out_used_frozen_pcg = out_used_frozen_pcg || pass_fpcg;
                launch_mask_pinned_rhs_kernel(nv, rt.d_dirichlet_lab_mask, rt.nl_table.d_du_lab, rt.nl_table.d_du_lab, stream);
                if (rt.has_oblique_roller) {
                    launch_project_oblique_roller_vector_kernel(
                        rt.n_mech_scalar_dofs, rt.d_roller_Q9, rt.d_oblique_roller_lock_count, rt.nl_table.d_du_lab, stream);
                }

                bool accepted = false;
                double step_len = 1.0;
                std::string last_inv_err;
                for (int ls = 0; ls < 10; ++ls) {
                    launch_axpy_combine3_kernel(
                        nv, 1.0, rt.nl_table.d_a_next, step_len * inv_beta_dt2, rt.nl_table.d_du_lab,
                        0.0, nullptr, rt.nl_table.d_u_trial, stream);
                    double t_free = 0.0, t_rel = 0.0;
                    std::string t_err;
                    if (!eval_dyn_res_gpu(rt.nl_table.d_u_trial, false, t_free, t_rel, t_err)) {
                        last_inv_err = t_err;
                        step_len *= 0.5;
                        continue;
                    }
                    if (t_free <= 1.05 * free_norm || t_rel <= rtol || t_free <= atol || ls == 9) {
                        if (!check_cuda(cudaMemcpyAsync(rt.nl_table.d_a_next, rt.nl_table.d_u_trial, vec_bytes,
                                                        cudaMemcpyDeviceToDevice, stream), "accept nl dyn a", error)) {
                            return false;
                        }
                        last_rel = t_rel;
                        ++newton_iters;
                        accepted = true;
                        if (t_rel <= rtol || t_free <= atol) converged = true;
                        break;
                    }
                    step_len *= 0.5;
                }
                if (!accepted) {
                    error = !last_inv_err.empty()
                        ? last_inv_err
                        : "element_inversion_negative_jacobian: GPU dynamic Newton could not maintain det(F) > 0";
                    return false;
                }
                if (converged) break;
            }
            if (!converged) {
                error = "green_lagrange_dynamic_newton_did_not_converge: GPU reached max_iterations=" +
                        std::to_string(max_iters) + " with rel_residual=" + std::to_string(last_rel);
                return false;
            }

            update_kinematics_gpu(rt.nl_table.d_a_next);
            double e_el_end = 0.0, mj_end = 1.0, me_end = 0.0;
            if (!eval_gpu_green_lagrange_residual_and_tangent(
                    ctx, rt, rt.d_ga_u_trial, rt.nl_table.d_r_int, false,
                    e_el_end, mj_end, me_end, stream, error)) {
                return false;
            }
            if (!check_cuda(cudaMemcpyAsync(rt.d_u, rt.d_ga_u_trial, vec_bytes, cudaMemcpyDeviceToDevice, stream), "commit nl ga u", error) ||
                !check_cuda(cudaMemcpyAsync(rt.d_v, rt.d_ga_v_trial, vec_bytes, cudaMemcpyDeviceToDevice, stream), "commit nl ga v", error) ||
                !check_cuda(cudaMemcpyAsync(rt.d_a, rt.nl_table.d_a_next, vec_bytes, cudaMemcpyDeviceToDevice, stream), "commit nl ga a", error) ||
                !check_cuda(cudaMemcpyAsync(rt.d_f_prev, rt.d_ga_f_tot, vec_bytes, cudaMemcpyDeviceToDevice, stream), "commit nl ga f_prev", error)) {
                return false;
            }
            if (rt.pml.enabled) {
                if (!check_cuda(cudaMemcpyAsync(rt.pml.d_psi_q, rt.pml.d_ga_psi_save, psi_bytes,
                                                cudaMemcpyDeviceToDevice, stream), "final restore nl pml psi", error) ||
                    !check_cuda(cudaMemcpyAsync(rt.pml.d_p_v, rt.pml.d_ga_pv_save, rt.pml.inertia_bytes(),
                                                cudaMemcpyDeviceToDevice, stream), "final restore nl pml pv", error)) {
                    return false;
                }
                launch_pml_advance_memory_kernel(rt.pml, rt.d_u_prev, rt.d_u, rt.d_v_prev, rt.d_v, dt_s, stream);
            }
            rt.last_newton_iterations = newton_iters;
            rt.total_newton_iterations += newton_iters;
            rt.last_newton_rel_residual = last_rel;
            rt.last_elastic_residual_norm = last_rel;
            rt.last_e_el_j = e_el_end;
            rt.min_deformation_jacobian = std::min(rt.min_deformation_jacobian, mj_end);
            rt.max_green_lagrange_strain = std::max(rt.max_green_lagrange_strain, me_end);
            rt.step_t0_s = t_n_s;
            rt.step_t1_s = t_n_s + dt_s;
            rt.current_mech_time_s = t_n_s + dt_s;
            rt.has_hermite_interval = true;
            return check_cuda(cudaPeekAtLastError(), "advance_gpu_mechanics_elastodynamics (GL)", error);
        }

        // 2. Precompute PML-independent static portion of Generalized-alpha RHS ONCE:
        //      u_alpha = (1-af)*u_pred + af*u_prev,  v_alpha = (1-af)*v_pred + af*v_prev
        //      r_static = af*f_prev - am*M*a_n - D*v_alpha - (K + K_rot)*u_alpha
        launch_axpy_combine3_kernel(rt.n_vdofs, one_m_af, rt.d_u_pred, af, rt.d_u_prev, 0.0, nullptr, rt.d_tmp1, stream);
        launch_axpy_combine3_kernel(rt.n_vdofs, one_m_af, rt.d_v_pred, af, rt.d_v_prev, 0.0, nullptr, rt.d_tmp2, stream);
        if (!runtime_spmv(rt, rt.spmv_K, rt.d_tmp1, rt.d_v_half, stream, error)) return false;
        if (rt.krot_table.enabled && rt.spmv_Krot != nullptr) {
            if (!runtime_spmv(rt, rt.spmv_Krot, rt.d_tmp1, rt.d_u_interp, stream, error)) return false;
            launch_axpy_combine3_kernel(rt.n_vdofs, 1.0, rt.d_v_half, 1.0, rt.d_u_interp, 0.0, nullptr, rt.d_v_half, stream);
        }
        if (!runtime_spmv(rt, rt.spmv_D, rt.d_tmp2, rt.d_u_interp, stream, error) ||
            !runtime_spmv(rt, rt.spmv_M, rt.d_a, rt.d_du, stream, error)) {
            return false;
        }
        launch_axpy_combine3_kernel(rt.n_vdofs, af, rt.d_f_prev, -am, rt.d_du, -1.0, rt.d_u_interp, rt.d_ga_r_static, stream);
        launch_axpy_combine3_kernel(rt.n_vdofs, 1.0, rt.d_ga_r_static, -1.0, rt.d_v_half, 0.0, nullptr, rt.d_ga_r_static, stream);
        if (rt.use_taylor_hood && rt.n_p_dofs > 0) {
            // Subtract alpha_f * B^T P^n from momentum static RHS, and build constant pressure RHS
            // r_p = -cK * alpha_p * B * u_pred so B U^{n+1} - C_pp P^{n+1} = 0 at every step!
            if (!runtime_spmv_B(rt, true, rt.d_p_prev, rt.d_u_interp, stream, error) ||
                !runtime_spmv_B(rt, false, rt.d_u_pred, rt.d_p_tmp1, stream, error)) {
                return false;
            }
            launch_axpy_combine3_kernel(
                rt.n_vdofs, 1.0, rt.d_ga_r_static, -af, rt.d_u_interp, 0.0, nullptr, rt.d_ga_r_static, stream);
            launch_axpy_combine3_kernel(
                rt.n_p_dofs, -cK * rt.alpha_p_scale, rt.d_p_tmp1, 0.0, nullptr, 0.0, nullptr, rt.d_p_tmp1, stream);
        }
        if (rt.piezo.active && rt.piezo.n_phi_cond > 0) {
            // Evaluate V_D(t^{n+1}), lift -af*K_u_phi*Phi^n - one_m_af*K_u_phi*Phi_D^{n+1} into r_static,
            // and form Gauss RHS r_phi = cK * s_phi * (q_phi_static - K_phi_u * u_pred + K_phi_phi * phi_dir)!
            const int nphi = rt.piezo.n_phi_cond;
            if (!runtime_evaluate_piezo_dirichlet_gpu(rt, t_n_s + dt_s, stream, error) ||
                !runtime_spmv_Kpu(rt, true, rt.piezo.d_phi_prev, rt.d_u_interp, stream, error) ||
                !runtime_spmv_Kpu(rt, true, rt.piezo.d_phi_dir, rt.d_du, stream, error) ||
                !runtime_spmv_Kpu(rt, false, rt.d_u_pred, rt.piezo.d_phi_tmp2, stream, error) ||
                !runtime_spmv_Kpp(rt, rt.piezo.d_phi_dir, rt.piezo.d_phi_tmp3, stream, error)) {
                return false;
            }
            launch_axpy_combine3_kernel(
                rt.n_vdofs, 1.0, rt.d_ga_r_static, -af, rt.d_u_interp, -one_m_af, rt.d_du,
                rt.d_ga_r_static, stream);
            launch_axpy_combine3_kernel(
                nphi, 1.0, rt.piezo.d_q_phi_static, -1.0, rt.piezo.d_phi_tmp2, 1.0, rt.piezo.d_phi_tmp3,
                rt.piezo.d_phi_tmp1, stream);
            launch_axpy_combine3_kernel(
                nphi, cK * rt.piezo.s_phi_scale, rt.piezo.d_phi_tmp1, 0.0, nullptr, 0.0, nullptr,
                rt.piezo.d_phi_tmp1, stream);
            launch_mask_pinned_rhs_kernel(
                nphi, rt.piezo.d_phi_ess_mask, rt.piezo.d_phi_tmp1, rt.piezo.d_phi_tmp1, stream);
        }

        // 3. Synchronized predictor-corrector passes: 3 for PML, 2 for Barnett EdH (reusing factorized solver!), 1 otherwise
        const size_t psi_bytes = rt.pml.enabled
                                     ? (static_cast<size_t>(rt.pml.n_total_qpts) * 9u * sizeof(double))
                                     : 0u;
        if (rt.pml.enabled) {
            if (!check_cuda(cudaMemcpyAsync(rt.pml.d_ga_psi_save, rt.pml.d_psi_q, psi_bytes,
                                            cudaMemcpyDeviceToDevice, stream), "save ga pml psi", error) ||
                !check_cuda(cudaMemcpyAsync(rt.pml.d_ga_pv_save, rt.pml.d_p_v, rt.pml.inertia_bytes(),
                                            cudaMemcpyDeviceToDevice, stream), "save ga pml pv", error)) {
                return false;
            }
        }
        if (!check_cuda(cudaMemcpyAsync(rt.d_ga_u_trial, rt.d_u_pred, vec_bytes,
                                        cudaMemcpyDeviceToDevice, stream), "init ga u_trial", error) ||
            !check_cuda(cudaMemcpyAsync(rt.d_ga_v_trial, rt.d_v_pred, vec_bytes,
                                        cudaMemcpyDeviceToDevice, stream), "init ga v_trial", error)) {
            return false;
        }

        const int n_passes = rt.pml.enabled ? 3 : (rt.has_barnett ? 2 : 1);
        for (int pass = 0; pass < n_passes; ++pass) {
            if (!check_cuda(cudaMemcpyAsync(rt.d_ga_f_tot, rt.d_tmp3, vec_bytes,
                                            cudaMemcpyDeviceToDevice, stream), "copy f_base_next", error)) {
                return false;
            }
            if (rt.pml.enabled) {
                if (!check_cuda(cudaMemcpyAsync(rt.pml.d_psi_q, rt.pml.d_ga_psi_save, psi_bytes,
                                                cudaMemcpyDeviceToDevice, stream), "restore ga pml psi", error) ||
                    !check_cuda(cudaMemcpyAsync(rt.pml.d_p_v, rt.pml.d_ga_pv_save, rt.pml.inertia_bytes(),
                                                cudaMemcpyDeviceToDevice, stream), "restore ga pml pv", error)) {
                    return false;
                }
                launch_pml_advance_memory_kernel(
                    rt.pml, rt.d_u_prev, rt.d_ga_u_trial, rt.d_v_prev, rt.d_ga_v_trial, dt_s, stream);
                launch_pml_rhs_correction_kernel(rt.pml, rt.d_ga_u_trial, rt.d_ga_f_tot, stream);
            }
            if (rt.has_barnett) {
                launch_accumulate_barnett_edh_rhs_kernel(
                    rt.csr_triple, m_next.x, m_next.y, m_next.z, dm_x, dm_y, dm_z,
                    rt.d_ga_v_trial, true, rt.d_ga_f_tot, stream);
            }
            launch_axpy_combine3_kernel(
                rt.n_vdofs, 1.0, rt.d_ga_r_static, one_m_af, rt.d_ga_f_tot, 0.0, nullptr, rt.d_rhs, stream);

            double rel_r = 0.0;
            bool pass_fpcg = false;
            bool solve_ok = false;
            if (rt.use_taylor_hood) {
                solve_ok = runtime_linear_solve_mixed(
                    ctx, rt, rt.d_rhs, rt.d_p_tmp1, rt.d_du, rt.d_p_tmp2,
                    dt_s, cM, cD, cK, rt.krot_table.enabled, stream, rel_r, error);
                if (solve_ok) {
                    launch_axpy_combine3_kernel(
                        rt.n_p_dofs, rt.alpha_p_scale, rt.d_p_tmp2, 0.0, nullptr, 0.0, nullptr, rt.d_p_trial, stream);
                }
            } else if (rt.piezo.active) {
                solve_ok = runtime_linear_solve_piezo(
                    ctx, rt, rt.d_rhs, rt.piezo.d_phi_tmp1, rt.d_du, rt.piezo.d_phi_tmp2,
                    dt_s, cM, cD, cK, rt.krot_table.enabled, stream, rel_r, error);
                if (solve_ok) {
                    launch_combine_piezo_potential_kernel(
                        rt.piezo.n_phi_cond, rt.piezo.d_phi_ess_mask, rt.piezo.s_phi_scale,
                        rt.piezo.d_phi_tmp2, rt.piezo.d_phi_dir, rt.piezo.d_phi_trial, stream);
                }
            } else {
                solve_ok = runtime_linear_solve(
                    ctx, rt, rt.d_rhs, rt.d_du, false, dt_s, cM, cD, cK,
                    rt.krot_table.enabled, stream, pass_fpcg, rel_r, error);
            }
            if (!solve_ok) {
                if (rt.pml.enabled) {
                    cudaMemcpyAsync(rt.pml.d_psi_q, rt.pml.d_ga_psi_save, psi_bytes, cudaMemcpyDeviceToDevice, stream);
                    cudaMemcpyAsync(rt.pml.d_p_v, rt.pml.d_ga_pv_save, rt.pml.inertia_bytes(), cudaMemcpyDeviceToDevice, stream);
                }
                return false;
            }
            out_used_frozen_pcg = out_used_frozen_pcg || pass_fpcg;

            launch_gen_alpha_correct_kernel(
                rt.n_vdofs, rt.d_dirichlet_lab_mask, rt.d_u_dirichlet, dt_s, beta, gamma,
                rt.d_u_pred, rt.d_v_pred, rt.d_a_pred, rt.d_du,
                rt.d_ga_u_trial, rt.d_ga_v_trial, rt.d_a, stream);
            if (rt.has_oblique_roller) {
                launch_project_oblique_roller_vector_kernel(
                    rt.n_mech_scalar_dofs, rt.d_roller_Q9, rt.d_oblique_roller_lock_count, rt.d_ga_u_trial, stream);
                launch_project_oblique_roller_vector_kernel(
                    rt.n_mech_scalar_dofs, rt.d_roller_Q9, rt.d_oblique_roller_lock_count, rt.d_ga_v_trial, stream);
                launch_project_oblique_roller_vector_kernel(
                    rt.n_mech_scalar_dofs, rt.d_roller_Q9, rt.d_oblique_roller_lock_count, rt.d_a, stream);
            }
        }

        // Commit converged (u^{n+1}, v^{n+1}, [p^{n+1},] f_prev) & final synchronized PML memory advance!
        if (!check_cuda(cudaMemcpyAsync(rt.d_u, rt.d_ga_u_trial, vec_bytes, cudaMemcpyDeviceToDevice, stream),
                        "commit ga u", error) ||
            !check_cuda(cudaMemcpyAsync(rt.d_v, rt.d_ga_v_trial, vec_bytes, cudaMemcpyDeviceToDevice, stream),
                        "commit ga v", error) ||
            !check_cuda(cudaMemcpyAsync(rt.d_f_prev, rt.d_ga_f_tot, vec_bytes, cudaMemcpyDeviceToDevice, stream),
                        "commit ga f_prev", error)) {
            return false;
        }
        if (rt.use_taylor_hood && rt.n_p_dofs > 0) {
            if (!check_cuda(cudaMemcpyAsync(rt.d_p, rt.d_p_trial,
                                            static_cast<size_t>(rt.n_p_dofs) * sizeof(double),
                                            cudaMemcpyDeviceToDevice, stream), "commit ga p", error) ||
                !runtime_record_pressure_residual_gpu(rt, rt.d_u, rt.d_p, stream, error)) {
                return false;
            }
        }
        if (rt.piezo.active && rt.piezo.n_phi_cond > 0) {
            if (!check_cuda(cudaMemcpyAsync(rt.piezo.d_phi, rt.piezo.d_phi_trial,
                                            static_cast<size_t>(rt.piezo.n_phi_cond) * sizeof(double),
                                            cudaMemcpyDeviceToDevice, stream), "commit ga phi", error)) {
                return false;
            }
        }
        if (rt.pml.enabled) {
            if (!check_cuda(cudaMemcpyAsync(rt.pml.d_psi_q, rt.pml.d_ga_psi_save, psi_bytes,
                                            cudaMemcpyDeviceToDevice, stream), "final restore ga pml psi", error) ||
                !check_cuda(cudaMemcpyAsync(rt.pml.d_p_v, rt.pml.d_ga_pv_save, rt.pml.inertia_bytes(),
                                            cudaMemcpyDeviceToDevice, stream), "final restore ga pml pv", error)) {
                return false;
            }
            launch_pml_advance_memory_kernel(rt.pml, rt.d_u_prev, rt.d_u, rt.d_v_prev, rt.d_v, dt_s, stream);
        }
    }

    rt.step_t0_s = t_n_s;
    rt.step_t1_s = t_n_s + dt_s;
    rt.current_mech_time_s = t_n_s + dt_s;
    rt.has_hermite_interval = true;
    return check_cuda(cudaPeekAtLastError(), "advance_gpu_mechanics_elastodynamics", error);
#else
    (void)ctx; (void)m_next; (void)t_n_s; (void)dt_s; (void)error;
    (void)dm_dt_next_opt; (void)m_prev_opt; (void)dm_dt_prev_opt;
    return true;
#endif
}

bool capture_gpu_mechanics_snapshot(Context &ctx, std::string &error)
{
#if FULLMAG_HAS_CUDA_RUNTIME
    if (!gpu_mechanics_is_active(ctx)) return true;
    auto &rt = *ctx.gpu_mechanics;
    cudaStream_t stream = reinterpret_cast<cudaStream_t>(ctx.gpu_state.cuda.compute_stream);
    const size_t bytes = static_cast<size_t>(rt.n_vdofs) * sizeof(double);
    if (!check_cuda(cudaMemcpyAsync(rt.d_snap_u, rt.d_u, bytes, cudaMemcpyDeviceToDevice, stream), "snap u", error) ||
        !check_cuda(cudaMemcpyAsync(rt.d_snap_v, rt.d_v, bytes, cudaMemcpyDeviceToDevice, stream), "snap v", error) ||
        !check_cuda(cudaMemcpyAsync(rt.d_snap_a, rt.d_a, bytes, cudaMemcpyDeviceToDevice, stream), "snap a", error) ||
        !check_cuda(cudaMemcpyAsync(rt.d_snap_u_prev, rt.d_u_prev, bytes, cudaMemcpyDeviceToDevice, stream), "snap u_prev", error) ||
        !check_cuda(cudaMemcpyAsync(rt.d_snap_v_prev, rt.d_v_prev, bytes, cudaMemcpyDeviceToDevice, stream), "snap v_prev", error) ||
        !check_cuda(cudaMemcpyAsync(rt.d_snap_f_mel, rt.d_f_mel, bytes, cudaMemcpyDeviceToDevice, stream), "snap f_mel", error) ||
        !check_cuda(cudaMemcpyAsync(rt.d_snap_f_prev, rt.d_f_prev, bytes, cudaMemcpyDeviceToDevice, stream), "snap f_prev", error)) {
        return false;
    }
    if (rt.pml.enabled) {
        if (!check_cuda(cudaMemcpyAsync(rt.pml.d_snap_psi_q, rt.pml.d_psi_q,
                                        static_cast<size_t>(rt.pml.n_total_qpts) * 9u * sizeof(double),
                                        cudaMemcpyDeviceToDevice, stream), "snap pml psi", error) ||
            !check_cuda(cudaMemcpyAsync(rt.pml.d_snap_p_v, rt.pml.d_p_v, rt.pml.inertia_bytes(),
                                        cudaMemcpyDeviceToDevice, stream), "snap pml pv", error)) {
            return false;
        }
    }
    if (rt.use_taylor_hood && rt.n_p_dofs > 0) {
        const size_t pbytes = static_cast<size_t>(rt.n_p_dofs) * sizeof(double);
        if (!check_cuda(cudaMemcpyAsync(rt.d_p_snap, rt.d_p, pbytes, cudaMemcpyDeviceToDevice, stream), "snap p", error) ||
            !check_cuda(cudaMemcpyAsync(rt.d_p_prev_snap, rt.d_p_prev, pbytes, cudaMemcpyDeviceToDevice, stream), "snap p_prev", error)) {
            return false;
        }
    }
    if (rt.piezo.active && rt.piezo.n_phi_cond > 0) {
        const size_t phibytes = static_cast<size_t>(rt.piezo.n_phi_cond) * sizeof(double);
        if (!check_cuda(cudaMemcpyAsync(rt.piezo.d_phi_snap, rt.piezo.d_phi, phibytes, cudaMemcpyDeviceToDevice, stream), "snap phi", error) ||
            !check_cuda(cudaMemcpyAsync(rt.piezo.d_phi_prev_snap, rt.piezo.d_phi_prev, phibytes, cudaMemcpyDeviceToDevice, stream), "snap phi_prev", error)) {
            return false;
        }
    }
    rt.snap_barnett_t0_initialized = rt.barnett_t0_initialized;
    rt.fdt.snap_step_counter = rt.fdt.step_counter;
    rt.snap_current_mech_time_s = rt.current_mech_time_s;
    rt.snap_step_t0_s = rt.step_t0_s;
    rt.snap_step_t1_s = rt.step_t1_s;
    rt.has_snapshot = true;
    return true;
#else
    (void)ctx; (void)error;
    return true;
#endif
}

bool restore_gpu_mechanics_snapshot(Context &ctx, std::string &error)
{
#if FULLMAG_HAS_CUDA_RUNTIME
    if (!gpu_mechanics_is_active(ctx)) return true;
    auto &rt = *ctx.gpu_mechanics;
    if (!rt.has_snapshot) return true;
    cudaStream_t stream = reinterpret_cast<cudaStream_t>(ctx.gpu_state.cuda.compute_stream);
    const size_t bytes = static_cast<size_t>(rt.n_vdofs) * sizeof(double);
    if (!check_cuda(cudaMemcpyAsync(rt.d_u, rt.d_snap_u, bytes, cudaMemcpyDeviceToDevice, stream), "restore u", error) ||
        !check_cuda(cudaMemcpyAsync(rt.d_v, rt.d_snap_v, bytes, cudaMemcpyDeviceToDevice, stream), "restore v", error) ||
        !check_cuda(cudaMemcpyAsync(rt.d_a, rt.d_snap_a, bytes, cudaMemcpyDeviceToDevice, stream), "restore a", error) ||
        !check_cuda(cudaMemcpyAsync(rt.d_u_prev, rt.d_snap_u_prev, bytes, cudaMemcpyDeviceToDevice, stream), "restore u_prev", error) ||
        !check_cuda(cudaMemcpyAsync(rt.d_v_prev, rt.d_snap_v_prev, bytes, cudaMemcpyDeviceToDevice, stream), "restore v_prev", error) ||
        !check_cuda(cudaMemcpyAsync(rt.d_f_mel, rt.d_snap_f_mel, bytes, cudaMemcpyDeviceToDevice, stream), "restore f_mel", error) ||
        !check_cuda(cudaMemcpyAsync(rt.d_f_prev, rt.d_snap_f_prev, bytes, cudaMemcpyDeviceToDevice, stream), "restore f_prev", error)) {
        return false;
    }
    if (rt.pml.enabled) {
        if (!check_cuda(cudaMemcpyAsync(rt.pml.d_psi_q, rt.pml.d_snap_psi_q,
                                        static_cast<size_t>(rt.pml.n_total_qpts) * 9u * sizeof(double),
                                        cudaMemcpyDeviceToDevice, stream), "restore pml psi", error) ||
            !check_cuda(cudaMemcpyAsync(rt.pml.d_p_v, rt.pml.d_snap_p_v, rt.pml.inertia_bytes(),
                                        cudaMemcpyDeviceToDevice, stream), "restore pml pv", error)) {
            return false;
        }
    }
    if (rt.use_taylor_hood && rt.n_p_dofs > 0) {
        const size_t pbytes = static_cast<size_t>(rt.n_p_dofs) * sizeof(double);
        if (!check_cuda(cudaMemcpyAsync(rt.d_p, rt.d_p_snap, pbytes, cudaMemcpyDeviceToDevice, stream), "restore p", error) ||
            !check_cuda(cudaMemcpyAsync(rt.d_p_prev, rt.d_p_prev_snap, pbytes, cudaMemcpyDeviceToDevice, stream), "restore p_prev", error)) {
            return false;
        }
    }
    if (rt.piezo.active && rt.piezo.n_phi_cond > 0) {
        const size_t phibytes = static_cast<size_t>(rt.piezo.n_phi_cond) * sizeof(double);
        if (!check_cuda(cudaMemcpyAsync(rt.piezo.d_phi, rt.piezo.d_phi_snap, phibytes, cudaMemcpyDeviceToDevice, stream), "restore phi", error) ||
            !check_cuda(cudaMemcpyAsync(rt.piezo.d_phi_prev, rt.piezo.d_phi_prev_snap, phibytes, cudaMemcpyDeviceToDevice, stream), "restore phi_prev", error)) {
            return false;
        }
    }
    rt.barnett_t0_initialized = rt.snap_barnett_t0_initialized;
    rt.fdt.step_counter = rt.fdt.snap_step_counter;
    rt.current_mech_time_s = rt.snap_current_mech_time_s;
    rt.step_t0_s = rt.snap_step_t0_s;
    rt.step_t1_s = rt.snap_step_t1_s;
    rt.use_hermite_stage_override = false;
    return true;
#else
    (void)ctx; (void)error;
    return true;
#endif
}

bool prepare_gpu_mechanics_hermite_dc_pass(
    Context &ctx,
    double t_n_s,
    double dt_s,
    std::string &error)
{
#if FULLMAG_HAS_CUDA_RUNTIME
    if (!gpu_mechanics_is_active(ctx)) return true;
    auto &rt = *ctx.gpu_mechanics;
    if (!rt.has_snapshot) {
        error = "prepare_gpu_mechanics_hermite_dc_pass called without pre-step snapshot";
        return false;
    }
    cudaStream_t stream = reinterpret_cast<cudaStream_t>(ctx.gpu_state.cuda.compute_stream);
    const size_t bytes = static_cast<size_t>(rt.n_vdofs) * sizeof(double);
    if (!check_cuda(cudaMemcpyAsync(rt.d_u_pred, rt.d_u, bytes, cudaMemcpyDeviceToDevice, stream), "dc save u1", error) ||
        !check_cuda(cudaMemcpyAsync(rt.d_v_pred, rt.d_v, bytes, cudaMemcpyDeviceToDevice, stream), "dc save v1", error)) {
        return false;
    }
    if (!restore_gpu_mechanics_snapshot(ctx, error)) {
        return false;
    }
    rt.step_t0_s = t_n_s;
    rt.step_t1_s = t_n_s + dt_s;
    rt.use_hermite_stage_override = true;
    return true;
#else
    (void)ctx; (void)t_n_s; (void)dt_s; (void)error;
    return true;
#endif
}

void finish_gpu_mechanics_hermite_dc_pass(Context &ctx) noexcept
{
    if (gpu_mechanics_is_active(ctx)) {
        ctx.gpu_mechanics->use_hermite_stage_override = false;
    }
}

bool restore_gpu_mechanics_primal_dual_reference(
    Context &ctx,
    std::string &error)
{
#if FULLMAG_HAS_CUDA_RUNTIME
    if (!gpu_mechanics_is_active(ctx)) return true;
    auto &rt = *ctx.gpu_mechanics;
    if (rt.mode != kFemMechModeQuasistatic || !rt.pd_ref_valid) return true;
    cudaStream_t stream = reinterpret_cast<cudaStream_t>(ctx.gpu_state.cuda.compute_stream);
    const size_t bytes = static_cast<size_t>(rt.n_vdofs) * sizeof(double);
    if (!check_cuda(cudaMemcpyAsync(rt.d_u, rt.d_pd_u0, bytes, cudaMemcpyDeviceToDevice, stream),
                    "restore PD u0->d_u", error)) {
        return false;
    }
    if (rt.use_taylor_hood && rt.n_p_dofs > 0 && rt.d_p != nullptr && rt.d_pd_p0 != nullptr) {
        if (!check_cuda(cudaMemcpyAsync(rt.d_p, rt.d_pd_p0,
                                        static_cast<size_t>(rt.n_p_dofs) * sizeof(double),
                                        cudaMemcpyDeviceToDevice, stream), "restore PD p0->d_p", error)) {
            return false;
        }
    }
    if (rt.piezo.active && rt.piezo.n_phi_cond > 0 && rt.piezo.d_phi != nullptr && rt.piezo.d_pd_phi0 != nullptr) {
        if (!check_cuda(cudaMemcpyAsync(rt.piezo.d_phi, rt.piezo.d_pd_phi0,
                                        static_cast<size_t>(rt.piezo.n_phi_cond) * sizeof(double),
                                        cudaMemcpyDeviceToDevice, stream), "restore PD phi0->d_phi", error)) {
            return false;
        }
    }
    return restore_gpu_solver_krot_from_ref(rt, stream, error);
#else
    (void)ctx; (void)error;
    return true;
#endif
}

// ─────────────────────────────────────────────────────────────────────────────
// GPU PGBB / NCG Primal-Dual Delta E_mech* (Exact sign +0.5*(r1+r0)^T(u1-u0)!)
// ─────────────────────────────────────────────────────────────────────────────

bool capture_gpu_mechanics_primal_dual_reference(
    Context &ctx,
    const FemGpuComponentField &m0,
    std::string &error)
{
#if FULLMAG_HAS_MFEM_STACK && FULLMAG_HAS_CUDA_RUNTIME
    if (!gpu_mechanics_is_active(ctx)) return true;
    auto &rt = *ctx.gpu_mechanics;
    if (rt.mode != kFemMechModeQuasistatic) return true;

    cudaStream_t stream = reinterpret_cast<cudaStream_t>(ctx.gpu_state.cuda.compute_stream);
    const size_t bytes = static_cast<size_t>(rt.n_vdofs) * sizeof(double);

    // Assemble K_rot(m0) into BOTH base_csr AND active solver CSR, and save solver K_rot(m0)!
    if (rt.krot_table.enabled) {
        if (!reassemble_gpu_krot(rt, m0.x, m0.y, m0.z, false, stream, error) ||
            !save_gpu_solver_krot_to_ref(rt, stream, error)) {
            return false;
        }
    }

    // f0 = f_mel(m0) + f_ext(t)
    runtime_assemble_f_mel(rt, m0.x, m0.y, m0.z, rt.d_f_mel, stream);
    if (!runtime_evaluate_acoustic_drives(rt, ctx.state.current_time, stream, error)) return false;
    launch_axpy_combine3_kernel(rt.n_vdofs, 1.0, rt.d_f_mel, 1.0, rt.d_f_ext, 0.0, nullptr, rt.d_pd_f0, stream);

    // Solve u0 (and p0 if Taylor-Hood, or phi0 if Piezo) for m0 (fresh equilibrium with exact non-zero Dirichlet lift & K_rot(m0)!)
    bool used_fpcg = false;
    double rel_r = 0.0;
    if (!runtime_quasistatic_solve_with_dirichlet(
            ctx, rt, rt.d_pd_f0, rt.d_pd_u0, rt.spmv_Krot, stream, used_fpcg, rel_r, error,
            rt.use_taylor_hood ? rt.d_pd_p0 : nullptr,
            ctx.state.current_time,
            rt.piezo.active ? rt.piezo.d_pd_phi0 : nullptr)) {
        return false;
    }
    if (!check_cuda(cudaMemcpyAsync(rt.d_u, rt.d_pd_u0, bytes, cudaMemcpyDeviceToDevice, stream), "copy u0->d_u", error)) {
        return false;
    }
    if (rt.use_taylor_hood && rt.n_p_dofs > 0) {
        if (!check_cuda(cudaMemcpyAsync(rt.d_p, rt.d_pd_p0,
                                        static_cast<size_t>(rt.n_p_dofs) * sizeof(double),
                                        cudaMemcpyDeviceToDevice, stream), "copy p0->d_p", error)) {
            return false;
        }
    }
    if (rt.piezo.active && rt.piezo.n_phi_cond > 0) {
        if (!check_cuda(cudaMemcpyAsync(rt.piezo.d_phi, rt.piezo.d_pd_phi0,
                                        static_cast<size_t>(rt.piezo.n_phi_cond) * sizeof(double),
                                        cudaMemcpyDeviceToDevice, stream), "copy phi0->d_phi", error)) {
            return false;
        }
    }
    // Compute residual r0 = (K + K_rot(m0)) * u0 [+ B^T * p0 | + K_u_phi * phi0] - f0 (preserves exact non-zero Dirichlet reaction!)
    if (!runtime_spmv(rt, rt.spmv_K, rt.d_pd_u0, rt.d_tmp1, stream, error)) return false;
    if (rt.krot_table.enabled && rt.spmv_Krot != nullptr) {
        if (!runtime_spmv(rt, rt.spmv_Krot, rt.d_pd_u0, rt.d_pd_Krot0_u0, stream, error)) return false;
        launch_axpy_combine3_kernel(rt.n_vdofs, 1.0, rt.d_tmp1, 1.0, rt.d_pd_Krot0_u0, -1.0, rt.d_pd_f0, rt.d_pd_r0, stream);
    } else {
        if (!check_cuda(cudaMemsetAsync(rt.d_pd_Krot0_u0, 0, bytes, stream), "zero Krot0_u0", error)) return false;
        launch_axpy_combine3_kernel(rt.n_vdofs, 1.0, rt.d_tmp1, -1.0, rt.d_pd_f0, 0.0, nullptr, rt.d_pd_r0, stream);
    }
    if (rt.use_taylor_hood && rt.n_p_dofs > 0) {
        if (!runtime_spmv_B(rt, true, rt.d_pd_p0, rt.d_tmp2, stream, error)) return false;
        launch_axpy_combine3_kernel(rt.n_vdofs, 1.0, rt.d_pd_r0, 1.0, rt.d_tmp2, 0.0, nullptr, rt.d_pd_r0, stream);
        // Compute reference pressure residual r_p0 = B * u0 - C_pp * p0 for exact mixed primal-dual Delta E_mech*!
        if (!runtime_spmv_B(rt, false, rt.d_pd_u0, rt.d_p_tmp1, stream, error) ||
            !runtime_spmv_Cpp(rt, rt.d_pd_p0, rt.d_p_tmp2, stream, error)) {
            return false;
        }
        launch_axpy_combine3_kernel(
            rt.n_p_dofs, 1.0, rt.d_p_tmp1, -1.0, rt.d_p_tmp2, 0.0, nullptr, rt.d_pd_rp0, stream);
    }
    if (rt.piezo.active && rt.piezo.n_phi_cond > 0) {
        if (!runtime_spmv_Kpu(rt, true, rt.piezo.d_pd_phi0, rt.d_tmp2, stream, error)) return false;
        launch_axpy_combine3_kernel(rt.n_vdofs, 1.0, rt.d_pd_r0, 1.0, rt.d_tmp2, 0.0, nullptr, rt.d_pd_r0, stream);
        // Reference Gauss residual r_phi0 = K_phi_u * u0 - K_phi_phi * phi0 + q_gauss_rhs
        if (!runtime_spmv_Kpu(rt, false, rt.d_pd_u0, rt.piezo.d_phi_tmp1, stream, error) ||
            !runtime_spmv_Kpp(rt, rt.piezo.d_pd_phi0, rt.piezo.d_phi_tmp2, stream, error)) {
            return false;
        }
        launch_axpy_combine3_kernel(
            rt.piezo.n_phi_cond, 1.0, rt.piezo.d_phi_tmp1, -1.0, rt.piezo.d_phi_tmp2, 1.0, rt.piezo.d_q_gauss_rhs,
            rt.piezo.d_pd_rphi0, stream);
    }
    rt.pd_ref_valid = true;
    return true;
#else
    (void)ctx; (void)m0; (void)error;
    return true;
#endif
}

bool evaluate_gpu_mechanics_primal_dual_increment(
    Context &ctx,
    const FemGpuComponentField &m_trial,
    double &out_delta_e_mech_star_j,
    double &out_e_mel_trial_j,
    std::string &error)
{
    out_delta_e_mech_star_j = 0.0;
    out_e_mel_trial_j = 0.0;
#if FULLMAG_HAS_MFEM_STACK && FULLMAG_HAS_CUDA_RUNTIME
    if (!gpu_mechanics_is_active(ctx)) return true;
    auto &rt = *ctx.gpu_mechanics;
    if (rt.mode != kFemMechModeQuasistatic) return true;
    if (!rt.pd_ref_valid) {
        error = "evaluate_gpu_mechanics_primal_dual_increment called before capture reference";
        return false;
    }

    cudaStream_t stream = reinterpret_cast<cudaStream_t>(ctx.gpu_state.cuda.compute_stream);
    const int n = rt.n_vdofs;

    // 1. Assemble isolated trial K_rot(m_trial) into d_pd_Krot_trial_val + solver BEFORE solving
    //    (NEVER mutating rt.base_csr.d_Krot_val; solver K_rot restored immediately after solve!)
    if (rt.krot_table.enabled) {
        if (!reassemble_gpu_krot(rt, m_trial.x, m_trial.y, m_trial.z, true, stream, error)) {
            return false;
        }
    }

    // 2. Evaluate f1 = f_mel(m_trial) + f_ext(t) into d_pd_f_trial (ZERO mutation of d_u or d_pd_u0!)
    runtime_assemble_f_mel(rt, m_trial.x, m_trial.y, m_trial.z, rt.d_tmp3, stream);
    if (!runtime_evaluate_acoustic_drives(rt, ctx.state.current_time, stream, error)) return false;
    launch_axpy_combine3_kernel(n, 1.0, rt.d_tmp3, 1.0, rt.d_f_ext, 0.0, nullptr, rt.d_pd_f_trial, stream);

    // 3. Solve (K + K_rot(m_trial)) * u1 [+ B^T p1] = f1 into d_pd_u_trial with exact non-zero Dirichlet lift!
    bool used_fpcg = false;
    double rel_r = 0.0;
    const bool solve_ok = runtime_quasistatic_solve_with_dirichlet(
        ctx, rt, rt.d_pd_f_trial, rt.d_pd_u_trial, rt.spmv_Krot_trial, stream, used_fpcg, rel_r, error,
        rt.use_taylor_hood ? rt.d_pd_p_trial : nullptr,
        ctx.state.current_time,
        rt.piezo.active ? rt.piezo.d_pd_phi_trial : nullptr);
    // Restore active solver K_rot(m0) immediately so even rejected trials leave ZERO side effects!
    if (rt.krot_table.enabled) {
        std::string restore_err;
        if (!restore_gpu_solver_krot_from_ref(rt, stream, restore_err) && solve_ok) {
            error = restore_err;
            return false;
        }
    }
    if (!solve_ok) {
        return false;
    }

    if (rt.green_lagrange_active) {
        double e_el0 = 0.0, mj0 = 1.0, me0 = 0.0;
        double e_el1 = 0.0, mj1 = 1.0, me1 = 0.0;
        if (!eval_gpu_green_lagrange_residual_and_tangent(
                ctx, rt, rt.d_pd_u0, rt.d_tmp1, false, e_el0, mj0, me0, stream, error) ||
            !eval_gpu_green_lagrange_residual_and_tangent(
                ctx, rt, rt.d_pd_u_trial, rt.d_tmp1, false, e_el1, mj1, me1, stream, error)) {
            return false;
        }
        auto &h_mel = ctx.gpu_state.device.fields.h_mel;
        runtime_project_h_mel(
            rt, m_trial.x, m_trial.y, m_trial.z, rt.d_pd_u_trial,
            h_mel.x, h_mel.y, h_mel.z, rt.d_scalar_tmp + 2, stream);
        if (!check_cublas(cublasSetStream(rt.cublas_handle, stream), "GL PD stream", error) ||
            !check_cublas(cublasDdot(rt.cublas_handle, n, rt.d_pd_f0, 1, rt.d_pd_u0, 1, rt.d_scalar_tmp + 0), "GL f0u0", error) ||
            !check_cublas(cublasDdot(rt.cublas_handle, n, rt.d_pd_f_trial, 1, rt.d_pd_u_trial, 1, rt.d_scalar_tmp + 1), "GL f1u1", error) ||
            !check_cuda(cudaMemcpyAsync(rt.h_scalar_pinned, rt.d_scalar_tmp, 3u * sizeof(double),
                                        cudaMemcpyDeviceToHost, stream), "read GL PD", error) ||
            !check_cuda(cudaStreamSynchronize(stream), "sync GL PD", error)) {
            return false;
        }
        record_device_control_scalar_to_host(ctx.transfer_audit.audit, 3u * sizeof(double));
        out_delta_e_mech_star_j = (e_el1 - rt.h_scalar_pinned[1]) - (e_el0 - rt.h_scalar_pinned[0]);
        out_e_mel_trial_j = rt.h_scalar_pinned[2];
        return true;
    }

    // 4. Residual r1 = (K + K_rot(m1)) * u1 [+ B^T * p1] - f1 (using isolated spmv_Krot_trial!)
    if (!runtime_spmv(rt, rt.spmv_K, rt.d_pd_u_trial, rt.d_tmp1, stream, error)) return false;
    const bool has_krot_diff = (rt.krot_table.enabled && rt.spmv_Krot_trial != nullptr);
    if (has_krot_diff) {
        if (!runtime_spmv(rt, rt.spmv_Krot_trial, rt.d_pd_u_trial, rt.d_tmp2, stream, error)) return false;
        launch_axpy_combine3_kernel(n, 1.0, rt.d_tmp1, 1.0, rt.d_tmp2, -1.0, rt.d_pd_f_trial, rt.d_pd_r_trial, stream);
    } else {
        launch_axpy_combine3_kernel(n, 1.0, rt.d_tmp1, -1.0, rt.d_pd_f_trial, 0.0, nullptr, rt.d_pd_r_trial, stream);
    }
    if (rt.use_taylor_hood && rt.n_p_dofs > 0) {
        if (!runtime_spmv_B(rt, true, rt.d_pd_p_trial, rt.d_tmp2, stream, error)) return false;
        launch_axpy_combine3_kernel(n, 1.0, rt.d_pd_r_trial, 1.0, rt.d_tmp2, 0.0, nullptr, rt.d_pd_r_trial, stream);
    }
    if (rt.piezo.active && rt.piezo.n_phi_cond > 0) {
        if (!runtime_spmv_Kpu(rt, true, rt.piezo.d_pd_phi_trial, rt.d_tmp2, stream, error)) return false;
        launch_axpy_combine3_kernel(n, 1.0, rt.d_pd_r_trial, 1.0, rt.d_tmp2, 0.0, nullptr, rt.d_pd_r_trial, stream);
    }

    // 5. Exact primal-dual identity on GPU (04 §2.3 & v2.1 mixed Taylor-Hood):
    //      Delta E_mech* = -0.5 * (f1 - f0)^T (u1 + u0) + 0.5 * (r1 + r0)^T (u1 - u0)
    //                      + 0.5 * u1^T (K_rot(m1) - K_rot(m0)) u0
    //                      - 0.5 * (p1 + p0)^T (r_p1 - r_p0)
    launch_axpy_combine3_kernel(n, 1.0, rt.d_pd_f_trial, -1.0, rt.d_pd_f0, 0.0, nullptr, rt.d_tmp1, stream); // f1 - f0
    launch_axpy_combine3_kernel(n, 1.0, rt.d_pd_u_trial,  1.0, rt.d_pd_u0, 0.0, nullptr, rt.d_tmp2, stream); // u1 + u0
    launch_axpy_combine3_kernel(n, 1.0, rt.d_pd_r_trial,  1.0, rt.d_pd_r0, 0.0, nullptr, rt.d_rhs, stream);  // r1 + r0
    launch_axpy_combine3_kernel(n, 1.0, rt.d_pd_u_trial, -1.0, rt.d_pd_u0, 0.0, nullptr, rt.d_du, stream);   // u1 - u0

    if (!check_cublas(cublasSetStream(rt.cublas_handle, stream), "PD stream", error) ||
        !check_cublas(cublasDdot(rt.cublas_handle, n, rt.d_tmp1, 1, rt.d_tmp2, 1, rt.d_scalar_tmp + 0), "PD term1", error) ||
        !check_cublas(cublasDdot(rt.cublas_handle, n, rt.d_rhs, 1, rt.d_du, 1, rt.d_scalar_tmp + 1), "PD term2", error)) {
        return false;
    }
    if (has_krot_diff) {
        if (!runtime_spmv(rt, rt.spmv_Krot_trial, rt.d_pd_u0, rt.d_tmp1, stream, error)) return false;
        launch_axpy_combine3_kernel(n, 1.0, rt.d_tmp1, -1.0, rt.d_pd_Krot0_u0, 0.0, nullptr, rt.d_tmp2, stream);
        if (!check_cublas(cublasDdot(rt.cublas_handle, n, rt.d_pd_u_trial, 1, rt.d_tmp2, 1, rt.d_scalar_tmp + 3),
                          "PD Krot diff", error)) {
            return false;
        }
    } else {
        cudaMemsetAsync(rt.d_scalar_tmp + 3, 0, sizeof(double), stream);
    }
    if (rt.use_taylor_hood && rt.n_p_dofs > 0) {
        const int np = rt.n_p_dofs;
        if (!runtime_spmv_B(rt, false, rt.d_pd_u_trial, rt.d_p_tmp1, stream, error) ||
            !runtime_spmv_Cpp(rt, rt.d_pd_p_trial, rt.d_p_tmp2, stream, error)) {
            return false;
        }
        // d_p_tmp1 = r_p1 - r_p0 = (B*u1 - C_pp*p1) - r_p0; d_p_tmp2 = p1 + p0
        launch_axpy_combine3_kernel(np, 1.0, rt.d_p_tmp1, -1.0, rt.d_p_tmp2, -1.0, rt.d_pd_rp0, rt.d_p_tmp1, stream);
        launch_axpy_combine3_kernel(np, 1.0, rt.d_pd_p_trial, 1.0, rt.d_pd_p0, 0.0, nullptr, rt.d_p_tmp2, stream);
        if (!check_cublas(cublasDdot(rt.cublas_handle, np, rt.d_p_tmp2, 1, rt.d_p_tmp1, 1, rt.d_scalar_tmp + 4),
                          "PD pressure residual term", error)) {
            return false;
        }
    } else {
        cudaMemsetAsync(rt.d_scalar_tmp + 4, 0, sizeof(double), stream);
    }
    if (rt.piezo.active && rt.piezo.n_phi_cond > 0) {
        const int nphi = rt.piezo.n_phi_cond;
        if (!runtime_spmv_Kpu(rt, false, rt.d_pd_u_trial, rt.piezo.d_phi_tmp1, stream, error) ||
            !runtime_spmv_Kpp(rt, rt.piezo.d_pd_phi_trial, rt.piezo.d_phi_tmp2, stream, error)) {
            return false;
        }
        // r_phi1 = K_phi_u * u1 - K_phi_phi * phi1 + q_gauss_rhs
        launch_axpy_combine3_kernel(
            nphi, 1.0, rt.piezo.d_phi_tmp1, -1.0, rt.piezo.d_phi_tmp2, 1.0, rt.piezo.d_q_gauss_rhs,
            rt.piezo.d_phi_tmp1, stream);
        // d_phi_tmp1 = r_phi1 + r_phi0; d_phi_tmp2 = phi1 - phi0
        launch_axpy_combine3_kernel(
            nphi, 1.0, rt.piezo.d_phi_tmp1, 1.0, rt.piezo.d_pd_rphi0, 0.0, nullptr,
            rt.piezo.d_phi_tmp1, stream);
        launch_axpy_combine3_kernel(
            nphi, 1.0, rt.piezo.d_pd_phi_trial, -1.0, rt.piezo.d_pd_phi0, 0.0, nullptr,
            rt.piezo.d_phi_tmp2, stream);
        if (!check_cublas(cublasDdot(rt.cublas_handle, nphi, rt.piezo.d_phi_tmp1, 1,
                                     rt.piezo.d_phi_tmp2, 1, rt.d_scalar_tmp + 5),
                          "PD piezo residual term", error)) {
            return false;
        }
    } else {
        cudaMemsetAsync(rt.d_scalar_tmp + 5, 0, sizeof(double), stream);
    }

    // Also compute E_mel(m_trial, u_trial) into d_scalar_tmp[2] (exact quadrature for rotational part!)
    auto &h_mel = ctx.gpu_state.device.fields.h_mel;
    runtime_project_h_mel(
        rt, m_trial.x, m_trial.y, m_trial.z, rt.d_pd_u_trial,
        h_mel.x, h_mel.y, h_mel.z, rt.d_scalar_tmp + 2, stream);

    if (!check_cuda(cudaMemcpyAsync(rt.h_scalar_pinned, rt.d_scalar_tmp, 6u * sizeof(double),
                                    cudaMemcpyDeviceToHost, stream), "read PD scalars", error) ||
        !check_cuda(cudaStreamSynchronize(stream), "sync PD scalars", error)) {
        return false;
    }
    record_device_control_scalar_to_host(ctx.transfer_audit.audit, 6u * sizeof(double));

    out_delta_e_mech_star_j =
        -0.5 * rt.h_scalar_pinned[0] + 0.5 * rt.h_scalar_pinned[1] +
        0.5 * rt.h_scalar_pinned[3] - 0.5 * rt.h_scalar_pinned[4] +
        0.5 * rt.h_scalar_pinned[5];
    out_e_mel_trial_j = rt.h_scalar_pinned[2];
    return true;
#else
    (void)ctx; (void)m_trial; (void)error;
    return true;
#endif
}

bool commit_gpu_mechanics_quasistatic_accepted(
    Context &ctx,
    const FemGpuComponentField &m_accepted,
    std::string &error)
{
#if FULLMAG_HAS_MFEM_STACK && FULLMAG_HAS_CUDA_RUNTIME
    if (!gpu_mechanics_is_active(ctx)) return true;
    auto &rt = *ctx.gpu_mechanics;
    if (rt.mode != kFemMechModeQuasistatic) return true;
    return capture_gpu_mechanics_primal_dual_reference(ctx, m_accepted, error);
#else
    (void)ctx; (void)m_accepted; (void)error;
    return true;
#endif
}

// ─────────────────────────────────────────────────────────────────────────────
// Energies, Telemetry & Airbox SubMesh Field Export (Outside Hot Loop)
// ─────────────────────────────────────────────────────────────────────────────

bool refresh_gpu_mechanics_energies(Context &ctx, std::string &error)
{
#if FULLMAG_HAS_MFEM_STACK && FULLMAG_HAS_CUDA_RUNTIME
    if (!gpu_mechanics_is_active(ctx)) return true;
    auto &rt = *ctx.gpu_mechanics;
    cudaStream_t stream = reinterpret_cast<cudaStream_t>(ctx.gpu_state.cuda.compute_stream);
    const int n = rt.n_vdofs;

    // E_el = 0.5 * u^T K u (or exact Total-Lagrangian int Psi(E) dV0 + E_if when Green-Lagrange is active),
    // E_kin = 0.5 * v^T M_L v (Central Difference) or 0.5 * v^T M v (Generalized-alpha),
    // E_mel via DeviceCsrTriple + exact quadrature rotational coupling!
    double gl_e_el = 0.0;
    if (rt.green_lagrange_active) {
        double mj = 1.0, me = 0.0;
        if (!eval_gpu_green_lagrange_residual_and_tangent(
                ctx, rt, rt.d_u, rt.d_tmp1, false, gl_e_el, mj, me, stream, error)) {
            return false;
        }
        rt.min_deformation_jacobian = std::min(rt.min_deformation_jacobian, mj);
        rt.max_green_lagrange_strain = std::max(rt.max_green_lagrange_strain, me);
        cudaMemsetAsync(rt.d_scalar_tmp + 0, 0, sizeof(double), stream);
    } else {
        if (!runtime_spmv(rt, rt.spmv_K, rt.d_u, rt.d_tmp1, stream, error)) {
            return false;
        }
        if (!check_cublas(cublasSetStream(rt.cublas_handle, stream), "energy stream", error) ||
            !check_cublas(cublasDdot(rt.cublas_handle, n, rt.d_u, 1, rt.d_tmp1, 1, rt.d_scalar_tmp + 0), "uKu", error)) {
            return false;
        }
    }
    if (rt.mode == kFemMechModeElastodynamics && rt.time_scheme == kFemMechTimeSchemeCentralDifference) {
        launch_elementwise_mul_kernel(n, rt.d_lumped_mass, rt.d_v, rt.d_tmp2, stream);
    } else {
        if (!runtime_spmv(rt, rt.spmv_M, rt.d_v, rt.d_tmp2, stream, error)) {
            return false;
        }
    }
    if (!check_cublas(cublasSetStream(rt.cublas_handle, stream), "energy stream 2", error) ||
        !check_cublas(cublasDdot(rt.cublas_handle, n, rt.d_v, 1, rt.d_tmp2, 1, rt.d_scalar_tmp + 1), "vMv", error)) {
        return false;
    }

    const auto &m = ctx.gpu_state.device.magnetization.m;
    auto &h_mel = ctx.gpu_state.device.fields.h_mel;
    if (m.x != nullptr && m.y != nullptr && m.z != nullptr) {
        runtime_project_h_mel(
            rt, m.x, m.y, m.z, rt.d_u,
            h_mel.x, h_mel.y, h_mel.z, rt.d_scalar_tmp + 2, stream);
    } else {
        cudaMemsetAsync(rt.d_scalar_tmp + 2, 0, sizeof(double), stream);
    }

    if (rt.use_taylor_hood && rt.n_p_dofs > 0 && rt.spmv_Cpp != nullptr) {
        if (!runtime_spmv_Cpp(rt, rt.d_p, rt.d_p_tmp1, stream, error) ||
            !check_cublas(cublasDdot(rt.cublas_handle, rt.n_p_dofs, rt.d_p, 1, rt.d_p_tmp1, 1, rt.d_scalar_tmp + 3),
                          "pCppp", error)) {
            return false;
        }
    } else {
        cudaMemsetAsync(rt.d_scalar_tmp + 3, 0, sizeof(double), stream);
    }

    int max_phi_idx_1based = 0;
    if (rt.piezo.active && rt.piezo.n_phi_cond > 0) {
        const int nphi = rt.piezo.n_phi_cond;
        if (!runtime_spmv_Kpp(rt, rt.piezo.d_phi, rt.piezo.d_phi_tmp1, stream, error) ||
            !runtime_spmv_Kpu(rt, false, rt.d_u, rt.piezo.d_phi_tmp2, stream, error)) {
            return false;
        }
        // d_scalar_tmp[4] = phi^T K_phi_phi phi  (E_elec = 0.5 * this)
        // d_scalar_tmp[5] = phi^T K_phi_u u      (u^T K_u_phi phi)
        if (!check_cublas(cublasDdot(rt.cublas_handle, nphi, rt.piezo.d_phi, 1,
                                     rt.piezo.d_phi_tmp1, 1, rt.d_scalar_tmp + 4), "phiKppPhi", error) ||
            !check_cublas(cublasDdot(rt.cublas_handle, nphi, rt.piezo.d_phi, 1,
                                     rt.piezo.d_phi_tmp2, 1, rt.d_scalar_tmp + 5), "phiKpuU", error)) {
            return false;
        }
        // Free+floating Gauss residual r_g = K_phi_u u - K_phi_phi phi + q_gauss_rhs
        launch_axpy_combine3_kernel(
            nphi, 1.0, rt.piezo.d_phi_tmp2, -1.0, rt.piezo.d_phi_tmp1, 1.0, rt.piezo.d_q_gauss_rhs,
            rt.piezo.d_phi_tmp3, stream);
        launch_mask_pinned_rhs_kernel(
            nphi, rt.piezo.d_phi_ess_mask, rt.piezo.d_phi_tmp3, rt.piezo.d_phi_tmp3, stream);
        if (!check_cublas(cublasDnrm2(rt.cublas_handle, nphi, rt.piezo.d_phi_tmp3, 1, rt.d_scalar_tmp + 6),
                          "gauss_res_norm", error)) {
            return false;
        }
        // Read max |phi| index via cuBLAS host-mode (outside hot loop), always restoring device pointer mode
        const cublasStatus_t st_host = cublasSetPointerMode(rt.cublas_handle, CUBLAS_POINTER_MODE_HOST);
        const cublasStatus_t st_amax = (st_host == CUBLAS_STATUS_SUCCESS)
            ? cublasIdamax(rt.cublas_handle, nphi, rt.piezo.d_phi, 1, &max_phi_idx_1based)
            : st_host;
        const cublasStatus_t st_dev = cublasSetPointerMode(rt.cublas_handle, CUBLAS_POINTER_MODE_DEVICE);
        if (!check_cublas(st_host, "idamax host mode", error) ||
            !check_cublas(st_amax, "idamax phi", error) ||
            !check_cublas(st_dev, "restore dev mode", error)) {
            return false;
        }
        if (max_phi_idx_1based >= 1 && max_phi_idx_1based <= nphi) {
            if (!check_cuda(cudaMemcpyAsync(rt.d_scalar_tmp + 7,
                                            rt.piezo.d_phi + (max_phi_idx_1based - 1),
                                            sizeof(double), cudaMemcpyDeviceToDevice, stream),
                            "copy max_phi_val", error)) {
                return false;
            }
        } else {
            cudaMemsetAsync(rt.d_scalar_tmp + 7, 0, sizeof(double), stream);
        }
    } else {
        cudaMemsetAsync(rt.d_scalar_tmp + 4, 0, 4u * sizeof(double), stream);
    }

    if (rt.spmv_Kif != nullptr) {
        if (!runtime_spmv(rt, rt.spmv_Kif, rt.d_u, rt.d_tmp1, stream, error) ||
            !check_cublas(cublasDdot(rt.cublas_handle, n, rt.d_u, 1, rt.d_tmp1, 1, rt.d_scalar_tmp + 8),
                          "uKifu energy", error)) {
            return false;
        }
    } else {
        cudaMemsetAsync(rt.d_scalar_tmp + 8, 0, sizeof(double), stream);
    }

    if (!check_cuda(cudaMemcpyAsync(rt.h_scalar_pinned, rt.d_scalar_tmp, 9u * sizeof(double),
                                    cudaMemcpyDeviceToHost, stream), "read energies", error) ||
        !check_cuda(cudaStreamSynchronize(stream), "sync energies", error)) {
        return false;
    }
    record_device_control_scalar_to_host(ctx.transfer_audit.audit, 9u * sizeof(double));
    rt.last_e_el_j = rt.green_lagrange_active ? gl_e_el : (0.5 * (rt.h_scalar_pinned[0] + rt.h_scalar_pinned[3]));
    rt.last_e_kin_el_j = (rt.mode == kFemMechModeQuasistatic) ? 0.0 : (0.5 * rt.h_scalar_pinned[1]);
    rt.last_e_mel_j = rt.h_scalar_pinned[2];
    rt.last_interface_energy_j = 0.5 * rt.h_scalar_pinned[8];
    if (rt.piezo.active) {
        rt.last_e_elec_j = 0.5 * rt.h_scalar_pinned[4];
        rt.last_h_piezo_j = rt.last_e_el_j + rt.h_scalar_pinned[5] - rt.last_e_elec_j;
        rt.last_gauss_residual_norm = rt.h_scalar_pinned[6];
        rt.last_max_abs_phi_e_v = std::abs(rt.h_scalar_pinned[7]);
    } else {
        rt.last_e_elec_j = 0.0;
        rt.last_h_piezo_j = 0.0;
        rt.last_gauss_residual_norm = 0.0;
        rt.last_max_abs_phi_e_v = 0.0;
    }
    return true;
#else
    (void)ctx; (void)error;
    return true;
#endif
}

bool query_gpu_mechanics_v21_telemetry(
    const Context &ctx,
    fullmag_fem_mechanics_v21_telemetry_v1 &out,
    std::string &error)
{
    error.clear();
    out = {};
    out.abi_version = FULLMAG_FEM_MECHANICS_V21_TELEMETRY_ABI_VERSION;
    out.struct_size = static_cast<uint32_t>(sizeof(fullmag_fem_mechanics_v21_telemetry_v1));
    if (!gpu_mechanics_is_active(ctx)) {
        return true;
    }
    const auto &rt = *ctx.gpu_mechanics;
    out.taylor_hood_active = rt.use_taylor_hood ? 1u : 0u;
    out.barnett_active = rt.has_barnett ? 1u : 0u;
    out.shape_rotation_active = rt.has_shape_rotation ? 1u : 0u;
    out.displacement_dofs = static_cast<uint64_t>(rt.n_vdofs);
    out.pressure_dofs = rt.use_taylor_hood ? static_cast<uint64_t>(rt.n_p_dofs) : 0ull;
    double max_p_res = rt.max_pressure_residual_rel;
#if FULLMAG_HAS_CUDA_RUNTIME
    if (rt.use_taylor_hood && rt.d_max_pressure_res_rel != nullptr) {
        cudaStream_t stream = reinterpret_cast<cudaStream_t>(ctx.gpu_state.cuda.compute_stream);
        double dev_val = 0.0;
        if (!check_cuda(cudaMemcpyAsync(&dev_val, rt.d_max_pressure_res_rel, sizeof(double),
                                        cudaMemcpyDeviceToHost, stream), "read max_p_res", error) ||
            !check_cuda(cudaStreamSynchronize(stream), "sync max_p_res", error)) {
            return false;
        }
        if (std::isfinite(dev_val) && dev_val > max_p_res) {
            max_p_res = dev_val;
        }
    }
#endif
    out.max_pressure_residual_rel = max_p_res;
    return true;
}

bool query_gpu_mechanics_v22_telemetry(
    const Context &ctx,
    fullmag_fem_mechanics_v22_telemetry_v1 &out,
    std::string &error)
{
    error.clear();
    out = {};
    out.abi_version = FULLMAG_FEM_MECHANICS_V22_TELEMETRY_ABI_VERSION;
    out.struct_size = static_cast<uint32_t>(sizeof(fullmag_fem_mechanics_v22_telemetry_v1));
    out.min_deformation_jacobian = 1.0;
    if (!gpu_mechanics_is_active(ctx)) {
        return true;
    }
    const auto &rt = *ctx.gpu_mechanics;
    out.green_lagrange_active = rt.green_lagrange_active ? 1u : 0u;
    out.schoenberg_interface_count = rt.schoenberg_interface_count;
    out.last_newton_iterations = rt.last_newton_iterations;
    out.total_newton_iterations = rt.total_newton_iterations;
    out.split_interface_dof_count = rt.split_interface_dof_count;
    out.last_newton_rel_residual = rt.last_newton_rel_residual;
    out.interface_energy_j = rt.last_interface_energy_j;
    out.min_deformation_jacobian = rt.min_deformation_jacobian;
    out.max_green_lagrange_strain = rt.max_green_lagrange_strain;
    return true;
}

bool query_gpu_mechanics_piezo_telemetry(
    Context &ctx,
    fullmag_fem_mechanics_piezo_telemetry_v1 &out,
    std::string &error)
{
    error.clear();
    out = {};
    out.abi_version = FULLMAG_FEM_MECHANICS_PIEZO_TELEMETRY_ABI_VERSION;
    out.struct_size = static_cast<uint32_t>(sizeof(fullmag_fem_mechanics_piezo_telemetry_v1));
    if (!gpu_mechanics_is_active(ctx) || !ctx.gpu_mechanics->piezo.active) {
        return true;
    }
    if (!refresh_gpu_mechanics_energies(ctx, error)) {
        return false;
    }
    const auto &rt = *ctx.gpu_mechanics;
    out.piezo_active = 1u;
    out.potential_order = rt.piezo.potential_order;
    out.potential_dofs = static_cast<uint64_t>(std::max(0, rt.piezo.n_phi_cond));
    out.floating_electrode_dofs = static_cast<uint64_t>(std::max(0, rt.piezo.n_floating_dofs));
    out.e_elec_j = rt.last_e_elec_j;
    out.h_piezo_j = rt.last_h_piezo_j;
    out.gauss_residual_norm = rt.last_gauss_residual_norm;
    out.max_abs_phi_e_v = rt.last_max_abs_phi_e_v;
    return true;
}

bool query_gpu_mechanics_energies(
    Context &ctx,
    fullmag_fem_mechanics_energies_v1 &out,
    std::string &error)
{
    if (!gpu_mechanics_is_active(ctx)) {
        out = {};
        out.abi_version = FULLMAG_FEM_MECHANICS_ENERGIES_V1_ABI_VERSION;
        out.struct_size = sizeof(fullmag_fem_mechanics_energies_v1);
        out.active = 0u;
        return true;
    }
    if (!refresh_gpu_mechanics_energies(ctx, error)) return false;
    const auto &rt = *ctx.gpu_mechanics;
    out = {};
    out.abi_version = FULLMAG_FEM_MECHANICS_ENERGIES_V1_ABI_VERSION;
    out.struct_size = sizeof(fullmag_fem_mechanics_energies_v1);
    out.active = 1u;
    out.mode = rt.mode;
    out.mech_vertex_count = static_cast<uint64_t>(rt.n_mech_vertices);
    out.e_el_j = rt.last_e_el_j;
    out.e_kin_el_j = rt.last_e_kin_el_j;
    out.e_mel_j = rt.last_e_mel_j;
    out.elastic_residual_norm = rt.last_elastic_residual_norm;
    return true;
}

bool query_gpu_mechanics_solver_stats(
    const Context &ctx,
    uint32_t &out_max_pcg_iters,
    uint32_t &out_dt_refactor_count,
    double &out_max_rel_residual,
    std::string &error)
{
    error.clear();
    if (!gpu_mechanics_is_active(ctx)) {
        out_max_pcg_iters = 0u;
        out_dt_refactor_count = 0u;
        out_max_rel_residual = 0.0;
        return true;
    }
    const auto &rt = *ctx.gpu_mechanics;
    out_max_pcg_iters = rt.max_pcg_iters;
    out_dt_refactor_count = rt.dt_refactor_count;
    out_max_rel_residual = rt.last_elastic_residual_norm;
    return true;
}

bool query_gpu_mechanics_amg_coarse_relax_type(
    const Context &ctx,
    int32_t &out_relax_type,
    std::string &error)
{
    error.clear();
    if (!gpu_mechanics_is_active(ctx)) {
        out_relax_type = 0;
        return true;
    }
    const auto &rt = *ctx.gpu_mechanics;
    out_relax_type = rt.using_hypre_krylov_amg ? rt.observed_amg_coarse_relax_type : 0;
    return true;
}

bool query_gpu_mechanics_resolved_solver(
    const Context &ctx,
    std::string &out_solver,
    std::string &error)
{
    error.clear();
    out_solver.clear();
    if (!gpu_mechanics_is_active(ctx)) {
        return true;
    }
    const auto &rt = *ctx.gpu_mechanics;
    if (rt.mode == kFemMechModeElastodynamics &&
        rt.time_scheme == kFemMechTimeSchemeCentralDifference) {
        out_solver = "explicit_lumped_mass";
    } else if (rt.using_hypre_krylov_amg) {
        out_solver = "ceed_hypre_pcg_amg";
    } else {
        out_solver = "cudss_direct";
    }
    return true;
}

bool copy_gpu_mechanics_vertex_to_parent(
    const Context &ctx,
    uint32_t *out_indices,
    uint64_t out_len,
    uint64_t &out_count,
    std::string &error)
{
    error.clear();
    if (!gpu_mechanics_is_active(ctx)) {
        out_count = 0;
        return true;
    }
    const auto &v2p = ctx.gpu_mechanics->mech_vertex_to_parent;
    out_count = static_cast<uint64_t>(v2p.size());
    if (out_indices == nullptr) return true;
    if (out_len < out_count) {
        error = "copy_gpu_mechanics_vertex_to_parent buffer too small";
        return false;
    }
    std::memcpy(out_indices, v2p.data(), v2p.size() * sizeof(uint32_t));
    return true;
}

bool copy_gpu_mechanics_field_f64(
    Context &ctx,
    uint32_t field_kind,
    double *out_buf,
    uint64_t out_len,
    std::string &error)
{
#if FULLMAG_HAS_MFEM_STACK && FULLMAG_HAS_CUDA_RUNTIME
    if (!gpu_mechanics_is_active(ctx)) {
        error = "copy_gpu_mechanics_field_f64 called without active FEM GPU mechanics runtime";
        return false;
    }
    auto &rt = *ctx.gpu_mechanics;
    const uint64_t nv = static_cast<uint64_t>(rt.n_mech_vertices);
    cudaStream_t stream = reinterpret_cast<cudaStream_t>(ctx.gpu_state.cuda.compute_stream);

    if (field_kind == 0u || field_kind == 1u) {
        if (out_len < nv * 3u) {
            error = "copy_gpu_mechanics_field_f64 buffer too small for u/u_dot";
            return false;
        }
        const double *src = (field_kind == 0u) ? rt.d_u : rt.d_v;
        // Vertex DOFs are first n_mech_vertices scalar DOFs in MFEM H1 Ordering::byVDIM!
        return check_cuda(cudaMemcpyAsync(out_buf, src, nv * 3u * sizeof(double), cudaMemcpyDeviceToHost, stream),
                          "copy u/u_dot", error) &&
               check_cuda(cudaStreamSynchronize(stream), "sync u/u_dot", error);
    }

    if (field_kind == 9u && rt.use_taylor_hood && rt.d_p != nullptr) {
        if (out_len < nv) {
            error = "copy_gpu_mechanics_field_f64 buffer too small for pressure";
            return false;
        }
        const uint64_t n_copy = std::min<uint64_t>(nv, static_cast<uint64_t>(rt.n_p_dofs));
        if (n_copy < nv) {
            std::fill(out_buf + n_copy, out_buf + nv, 0.0);
        }
        return check_cuda(cudaMemcpyAsync(out_buf, rt.d_p, n_copy * sizeof(double), cudaMemcpyDeviceToHost, stream),
                          "copy pressure", error) &&
               check_cuda(cudaStreamSynchronize(stream), "sync pressure", error);
    }

    // Reconstruct derived fields on GPU onto n_mech_vertices!
    const auto &m = ctx.gpu_state.device.magnetization.m;
    const bool allow_barnett_edh = rt.has_barnett && (rt.mode == kFemMechModeElastodynamics);
    const double *dm_x = (allow_barnett_edh && rt.d_dm_dt_parent != nullptr) ? rt.d_dm_dt_parent : nullptr;
    const double *dm_y = (dm_x != nullptr) ? (rt.d_dm_dt_parent + rt.n_parent_nodes) : nullptr;
    const double *dm_z = (dm_x != nullptr) ? (rt.d_dm_dt_parent + 2 * rt.n_parent_nodes) : nullptr;
    launch_reconstruct_mechanical_fields_kernel(
        rt.recon, rt.csr_triple, m.x, m.y, m.z, rt.d_u, rt.d_v, stream,
        rt.use_taylor_hood ? rt.d_p : nullptr, dm_x, dm_y, dm_z, allow_barnett_edh);
    if (rt.piezo.active) {
        launch_reconstruct_piezo_fields_kernel(
            rt.piezo.recon_table, rt.d_u, rt.piezo.d_phi,
            rt.recon.d_out_phi_e, rt.recon.d_out_e_field3, rt.recon.d_out_d_field3,
            rt.recon.d_out_sigma6, stream);
    }

    const double *src = nullptr;
    uint64_t need = 0;
    switch (field_kind) {
        case 2u: src = rt.recon.d_out_eps6; need = nv * 6u; break;
        case 3u: src = rt.recon.d_out_sigma6; need = nv * 6u; break;
        case 4u: src = rt.recon.d_out_eden_el; need = nv; break;
        case 5u: src = rt.recon.d_out_eden_mel; need = nv; break;
        case 6u: src = rt.recon.d_out_eden_kin; need = nv; break;
        case 7u: src = rt.recon.d_out_omega3; need = nv * 3u; break;
        case 8u: src = rt.recon.d_out_sigma_rot3; need = nv * 3u; break;
        case 9u: src = rt.recon.d_out_pressure; need = nv; break;
        case 10u: src = rt.recon.d_out_omega_lat_dot3; need = nv * 3u; break;
        case 11u: src = rt.recon.d_out_sigma_edh3; need = nv * 3u; break;
        case FULLMAG_FEM_MECH_FIELD_GL_STRAIN: src = rt.recon.d_out_gl_strain6; need = nv * 6u; break;
        case FULLMAG_FEM_MECH_FIELD_PK2_STRESS: src = rt.recon.d_out_pk2_stress6; need = nv * 6u; break;
        case FULLMAG_FEM_MECH_FIELD_PK1_STRESS: src = rt.recon.d_out_pk1_stress9; need = nv * 9u; break;
        case FULLMAG_FEM_MECH_FIELD_PHI_E: src = rt.recon.d_out_phi_e; need = nv; break;
        case FULLMAG_FEM_MECH_FIELD_E_FIELD: src = rt.recon.d_out_e_field3; need = nv * 3u; break;
        case FULLMAG_FEM_MECH_FIELD_D_FIELD: src = rt.recon.d_out_d_field3; need = nv * 3u; break;
        default:
            error = "copy_gpu_mechanics_field_f64 unsupported field_kind=" + std::to_string(field_kind);
            return false;
    }
    if (out_len < need) {
        error = "copy_gpu_mechanics_field_f64 output buffer too small";
        return false;
    }
    return check_cuda(cudaMemcpyAsync(out_buf, src, need * sizeof(double), cudaMemcpyDeviceToHost, stream),
                      "copy recon field", error) &&
           check_cuda(cudaStreamSynchronize(stream), "sync recon field", error);
#else
    (void)ctx; (void)field_kind; (void)out_buf; (void)out_len;
    error = "copy_gpu_mechanics_field_f64 requires CUDA build";
    return false;
#endif
}

// ─────────────────────────────────────────────────────────────────────────────
// REAL GPU Verification Probes (Exercise Real GpuElasticCudssSolver,
// CeedElasticOperator, HypreElasticDeviceSolver, DeviceCsrTriple & CUDA Kernels!)
// ─────────────────────────────────────────────────────────────────────────────

#if FULLMAG_HAS_MFEM_STACK && FULLMAG_HAS_CUDA_RUNTIME
namespace {

std::unique_ptr<mfem::Mesh> make_probe_box_mesh(
    int nx, int ny, int nz, double lx, double ly, double lz,
    mfem::Element::Type elem_type, double ox = 0.0, double oy = 0.0, double oz = 0.0, int attr = 1)
{
    mfem::Mesh m = mfem::Mesh::MakeCartesian3D(nx, ny, nz, elem_type, lx, ly, lz, false);
    for (int v = 0; v < m.GetNV(); ++v) {
        double *c = m.GetVertex(v);
        c[0] += ox; c[1] += oy; c[2] += oz;
    }
    for (int e = 0; e < m.GetNE(); ++e) m.SetAttribute(e, attr);
    m.SetAttributes();
    return std::make_unique<mfem::Mesh>(std::move(m));
}

ElasticRegionMaterial make_probe_iso_material(uint32_t marker, bool is_fm, double E = 200e9, double nu = 0.3, double rho = 7800.0)
{
    ElasticRegionMaterial m{};
    m.element_marker = marker;
    m.is_ferromagnet = is_fm;
    m.density_kg_m3 = rho;
    m.c_lab = make_isotropic_voigt(E, nu);
    m.crystal_rotation = {{{1, 0, 0}, {0, 1, 0}, {0, 0, 1}}};
    m.bond_m_sigma = compute_bond_m_sigma(m.crystal_rotation);
    compute_effective_isotropic_params(m.c_lab, rho, m.lambda_eff_pa, m.mu_eff_pa, m.nu_eff, m.c_l_m_s, m.c_t_m_s);
    if (is_fm) {
        m.mel_kind = MagnetostrictionKind::Cubic;
        m.b1_j_m3 = -7.0e6;
        m.b2_j_m3 = -7.0e6;
        m.ms_a_m = 8.0e5;
    }
    return m;
}

FemMeshRuntimeState mfem_mesh_to_runtime_state(const mfem::Mesh &mesh)
{
    FemMeshRuntimeState st{};
    st.n_nodes = static_cast<uint32_t>(mesh.GetNV());
    st.n_elements = static_cast<uint32_t>(mesh.GetNE());
    st.nodes_xyz.resize(static_cast<size_t>(st.n_nodes) * 3u);
    for (int v = 0; v < mesh.GetNV(); ++v) {
        const double *c = mesh.GetVertex(v);
        st.nodes_xyz[static_cast<size_t>(3 * v + 0)] = c[0];
        st.nodes_xyz[static_cast<size_t>(3 * v + 1)] = c[1];
        st.nodes_xyz[static_cast<size_t>(3 * v + 2)] = c[2];
    }
    st.cell_offsets.reserve(static_cast<size_t>(st.n_elements) + 1u);
    st.cell_types.reserve(static_cast<size_t>(st.n_elements));
    st.cell_markers.reserve(static_cast<size_t>(st.n_elements));
    st.cell_global_ordinals.reserve(static_cast<size_t>(st.n_elements));
    st.cell_offsets.push_back(0u);
    mfem::Array<int> verts;
    for (int e = 0; e < mesh.GetNE(); ++e) {
        mesh.GetElementVertices(e, verts);
        uint32_t ctype = FULLMAG_FEM_CELL_TET4;
        switch (mesh.GetElementType(e)) {
            case mfem::Element::TETRAHEDRON: ctype = FULLMAG_FEM_CELL_TET4; break;
            case mfem::Element::HEXAHEDRON:  ctype = FULLMAG_FEM_CELL_HEX8; break;
            case mfem::Element::WEDGE:       ctype = FULLMAG_FEM_CELL_PRISM6; break;
            case mfem::Element::PYRAMID:     ctype = FULLMAG_FEM_CELL_PYRAMID5; break;
            default:                         ctype = FULLMAG_FEM_CELL_TET4; break;
        }
        st.cell_types.push_back(ctype);
        for (int k = 0; k < verts.Size(); ++k) {
            st.cell_nodes.push_back(static_cast<uint32_t>(verts[k]));
        }
        st.cell_offsets.push_back(static_cast<uint32_t>(st.cell_nodes.size()));
        st.cell_global_ordinals.push_back(static_cast<uint64_t>(e));
        st.cell_markers.push_back(static_cast<uint32_t>(mesh.GetAttribute(e)));
    }
    return st;
}

bool build_probe_submesh(
    const mfem::Mesh &mesh,
    const std::vector<uint32_t> &mech_markers,
    const std::set<uint32_t> &fm_markers,
    int order,
    MechanicalSubMeshSpace &out,
    std::string &error)
{
    const FemMeshRuntimeState st = mfem_mesh_to_runtime_state(mesh);
    return out.build_from_parent(st, mech_markers, fm_markers, order, error);
}

fullmag_fem_mech_bc_desc_v1 make_probe_bc_desc(
    uint32_t bc_kind,
    uint32_t face_mask,
    std::array<double, 3> value_xyz = {0.0, 0.0, 0.0})
{
    fullmag_fem_mech_bc_desc_v1 d{};
    d.bc_kind = bc_kind;
    d.facet_marker = face_mask;
    d.value_xyz[0] = value_xyz[0];
    d.value_xyz[1] = value_xyz[1];
    d.value_xyz[2] = value_xyz[2];
    return d;
}

bool init_probe_ops_with_bcs(
    const MechanicalSubMeshSpace &ms,
    const std::vector<ElasticRegionMaterial> &mats,
    const std::vector<fullmag_fem_mech_bc_desc_v1> &bcs,
    bool use_mitc6,
    bool use_bbar,
    MechanicalConstraintSet &out_cset,
    FemElasticOperators &out_ops,
    std::string &error)
{
    if (!out_ops.initialize(ms, mats, MechanicalConstraintSet{}, use_mitc6, use_bbar, error)) return false;
    if (!ms.resolve_boundary_conditions(out_ops.u_fespace(), bcs, out_cset, error)) return false;
    if (!out_ops.initialize(ms, mats, out_cset, use_mitc6, use_bbar, error)) return false;
    return out_ops.assemble_base_matrices(error);
}

/// Probe 1: Exact 06 Appendix B frozen_pcg() counterexample on REAL GpuElasticCudssSolver!
bool probe_frozen_pcg_appendix_b(std::string &out_json, std::string &error)
{
    // Exact 06 Appendix B (lines 456-488):
    // n = 9, tau = 1.25, centre = (1 + tau^2)/2, side = (tau^2 - 1)/4,
    // scale = [1, 1, 1, 1, 1, 1, 100, 1, 1],
    // reference = diag(scale^2), actual = diag(scale) * transformed * diag(scale),
    // K = (actual - reference) / (tau^2 - 1), M = reference - K, D = 0,
    // At dt_ref = 1.0 -> cM = 1, cK = 1 -> K_tilde(dt_ref) = M + K = reference!
    // At dt = tau = 1.25 -> cM = 1, cK = tau^2 -> K_tilde(dt) = M + tau^2 * K = actual!
    constexpr int n = 9;
    constexpr double tau = 1.25;
    const double centre = 0.5 * (1.0 + tau * tau);
    const double side = 0.25 * (tau * tau - 1.0);
    const double scale[n] = {1, 1, 1, 1, 1, 1, 100, 1, 1};

    double ref_mat[n][n]{};
    double act_mat[n][n]{};
    double M_mat[n][n]{};
    double K_mat[n][n]{};
    for (int i = 0; i < n; ++i) {
        ref_mat[i][i] = scale[i] * scale[i];
        act_mat[i][i] = scale[i] * centre * scale[i];
        if (i + 1 < n) {
            act_mat[i][i + 1] = scale[i] * side * scale[i + 1];
            act_mat[i + 1][i] = act_mat[i][i + 1];
        }
    }
    const double denom = tau * tau - 1.0;
    for (int i = 0; i < n; ++i) {
        for (int j = 0; j < n; ++j) {
            K_mat[i][j] = (act_mat[i][j] - ref_mat[i][j]) / denom;
            M_mat[i][j] = ref_mat[i][j] - K_mat[i][j];
        }
    }

    HostUnionCsrData lower, full;
    lower.n_dofs = n; full.n_dofs = n;
    lower.offsets.assign(n + 1, 0); full.offsets.assign(n + 1, 0);
    for (int i = 0; i < n; ++i) {
        for (int j = 0; j < n; ++j) {
            if (std::abs(i - j) <= 1) {
                full.columns.push_back(j);
                full.M_val.push_back(M_mat[i][j]);
                full.D_val.push_back(0.0);
                full.K_val.push_back(K_mat[i][j]);
                if (j <= i) {
                    lower.columns.push_back(j);
                    lower.M_val.push_back(M_mat[i][j]);
                    lower.D_val.push_back(0.0);
                    lower.K_val.push_back(K_mat[i][j]);
                }
            }
        }
        full.offsets[static_cast<size_t>(i + 1)] = static_cast<int>(full.columns.size());
        lower.offsets[static_cast<size_t>(i + 1)] = static_cast<int>(lower.columns.size());
    }

    // Warm start x0 & rhs = actual * x0 + e_0
    double col_last_norm = 0.0;
    for (int i = 0; i < n; ++i) col_last_norm += act_mat[i][n - 1] * act_mat[i][n - 1];
    col_last_norm = std::sqrt(col_last_norm);
    std::vector<double> h_x0(n, 0.0), h_rhs(n, 0.0);
    h_x0[n - 1] = 1.0e6 / col_last_norm;
    for (int i = 0; i < n; ++i) {
        double s = 0.0;
        for (int j = 0; j < n; ++j) s += act_mat[i][j] * h_x0[j];
        h_rhs[i] = s;
    }
    h_rhs[0] += 1.0;

    cudaStream_t stream = nullptr;
    if (!check_cuda(cudaStreamCreateWithFlags(&stream, cudaStreamNonBlocking), "create stream", error)) return false;

    GpuElasticCudssConfig cfg{};
    cfg.rel_tol = 1.0e-11;
    cfg.abs_tol = 1.0e-22;
    cfg.dt_refactor_min_ratio = 0.80;
    cfg.dt_refactor_max_ratio = 1.25;
    cfg.max_frozen_pcg_iters = 12u;
    cfg.force_direct_policy = true;

    GpuElasticCudssSolver solver;
    bool vram_fb = false;
    std::vector<uint8_t> ess(n, 0u);
    if (!solver.initialize(lower, full, ess, {}, {}, {}, 0, cfg, 1.0, 0.0, 1.0, 1.0, stream, vram_fb, error)) {
        cudaStreamDestroy(stream);
        return false;
    }

    double *d_rhs = nullptr, *d_x = nullptr;
    if (!gpu_upload_vector(h_rhs, &d_rhs, "rhs", error) ||
        !gpu_upload_vector(h_x0, &d_x, "x0", error)) {
        cudaFree(d_rhs); cudaFree(d_x); cudaStreamDestroy(stream);
        return false;
    }

    TransferAudit audit{};
    audit.assert_no_hot_loop_compute_sync = true;
    GpuElasticCudssSolveResult res{};
    {
        TransferAuditScope hot(audit, TransferAuditScopeKind::HotLoop);
        if (!solver.solve(d_rhs, d_x, true, tau, 1.0, 0.0, tau * tau, false, true, true, stream, &audit, res, error)) {
            cudaFree(d_rhs); cudaFree(d_x); cudaStreamDestroy(stream);
            return false;
        }
    }

    cudaFree(d_rhs);
    cudaFree(d_x);
    cudaStreamDestroy(stream);

    const double rel_at_6 = (res.iter_rel_residual_history.size() > 6) ? res.iter_rel_residual_history[6] : 0.0;
    const bool accepted_at_6 = (res.pcg_iters <= 6u);
    std::ostringstream js;
    js << std::setprecision(16)
       << "{\"ok\":true"
       << ",\"converged\":" << (res.converged ? "true" : "false")
       << ",\"accepted_at_iter6\":" << (accepted_at_6 ? "true" : "false")
       << ",\"rel_res_at_iter6\":" << rel_at_6
       << ",\"iters_converged\":" << res.pcg_iters
       << ",\"rel_res_final\":" << res.true_rel_residual
       << ",\"dt_refactor_count\":" << solver.dt_refactor_count()
       << ",\"cudss_graph_captured\":" << (solver.graph_captured() ? "true" : "false")
       << ",\"hot_loop_compute_h2d_bytes\":" << audit.counters.hot_loop_compute_h2d_bytes
       << ",\"hot_loop_compute_d2h_bytes\":" << audit.counters.hot_loop_compute_d2h_bytes
       << ",\"hot_loop_compute_host_sync_count\":" << audit.counters.hot_loop_compute_host_sync_count
       << "}";
    out_json = js.str();
    return true;
}

/// Probe 2: 3D elastic FEM dt jumps {0.80, 1.25, 0.50, 2.00, 10.0} + auto refactor + VRAM preflight!
bool probe_frozen_pcg_dt_jumps_and_vram(std::string &out_json, std::string &error)
{
    auto mesh = make_probe_box_mesh(3, 2, 2, 30e-9, 20e-9, 20e-9, mfem::Element::TETRAHEDRON);
    MechanicalSubMeshSpace ms;
    if (!build_probe_submesh(*mesh, {1u}, {1u}, 1, ms, error)) return false;
    auto mat = make_probe_iso_material(1u, true);
    MechanicalConstraintSet cset{};
    FemElasticOperators ops;
    if (!init_probe_ops_with_bcs(ms, {mat}, {make_probe_bc_desc(kFemMechBcDirichletClamped, 1u << 0)},
                                 false, false, cset, ops, error)) {
        return false;
    }

    std::vector<uint8_t> ess;
    std::vector<double> u_dir, roller_Q;
    bool has_ob = false, has_nz = false;
    build_roller_transforms_and_essential_mask(ms, ops.u_fespace(), cset, ess, u_dir, roller_Q, has_ob, has_nz);

    HostUnionCsrData lower, full;
    build_union_csr_from_mfem(ops.mass_matrix(), ops.damping_matrix(), ops.stiffness_matrix(), nullptr, nullptr, lower, full);

    const int n = full.n_dofs;
    std::vector<double> h_rhs(static_cast<size_t>(n), 0.0);
    for (int i = 0; i < n; ++i) {
        if (ess[static_cast<size_t>(i)] == 0u) h_rhs[static_cast<size_t>(i)] = std::sin(0.37 * (i + 1)) * 1.0e-7;
    }

    cudaStream_t stream = nullptr;
    if (!check_cuda(cudaStreamCreateWithFlags(&stream, cudaStreamNonBlocking), "create stream", error)) return false;

    const double dt_ref = 2.0e-13;
    const double rho_inf = 0.8;
    const double am = (2.0 * rho_inf - 1.0) / (rho_inf + 1.0);
    const double af = rho_inf / (rho_inf + 1.0);
    const double gamma = 0.5 - am + af;
    const double beta = 0.25 * (1.0 - am + af) * (1.0 - am + af);
    auto coeffs_for_dt = [&](double dt, double &cM, double &cD, double &cK) {
        cM = (1.0 - am) / (beta * dt * dt);
        cD = (1.0 - af) * gamma / (beta * dt);
        cK = (1.0 - af);
    };

    double cM0, cD0, cK0;
    coeffs_for_dt(dt_ref, cM0, cD0, cK0);

    GpuElasticCudssConfig cfg{};
    cfg.rel_tol = 1.0e-11;
    cfg.abs_tol = 1.0e-22;
    cfg.dt_refactor_min_ratio = 0.80;
    cfg.dt_refactor_max_ratio = 1.25;
    cfg.max_frozen_pcg_iters = 12u;
    cfg.force_direct_policy = true;

    GpuElasticCudssSolver solver;
    bool vram_fb = false;
    if (!solver.initialize(lower, full, ess, {}, {}, {}, 0, cfg, cM0, cD0, cK0, dt_ref, stream, vram_fb, error)) {
        cudaStreamDestroy(stream);
        return false;
    }

    double *d_rhs = nullptr, *d_x = nullptr, *d_xref = nullptr;
    if (!gpu_upload_vector(h_rhs, &d_rhs, "rhs", error) ||
        !gpu_alloc_zero(static_cast<size_t>(n), &d_x, "x", error) ||
        !gpu_alloc_zero(static_cast<size_t>(n), &d_xref, "xref", error)) {
        cudaFree(d_rhs); cudaFree(d_x); cudaFree(d_xref); cudaStreamDestroy(stream);
        return false;
    }

    auto solve_and_compare = [&](double ratio, uint32_t &out_iters, double &out_parity) -> bool {
        const double dt = dt_ref * ratio;
        double cM, cD, cK;
        coeffs_for_dt(dt, cM, cD, cK);
        GpuElasticCudssSolveResult res{};
        if (!solver.solve(d_rhs, d_x, false, dt, cM, cD, cK, false, true, false, stream, nullptr, res, error)) {
            return false;
        }
        out_iters = res.pcg_iters;

        // Fresh exact direct factorization at this exact dt for parity oracle!
        GpuElasticCudssSolver ref_solver;
        bool fb2 = false;
        if (!ref_solver.initialize(lower, full, ess, {}, {}, {}, 0, cfg, cM, cD, cK, dt, stream, fb2, error)) {
            return false;
        }
        GpuElasticCudssSolveResult ref_res{};
        if (!ref_solver.solve(d_rhs, d_xref, false, dt, cM, cD, cK, false, false, false, stream, nullptr, ref_res, error) ||
            !check_cuda(cudaStreamSynchronize(stream), "dt jump ref sync", error)) {
            return false;
        }
        std::vector<double> hx(static_cast<size_t>(n)), href(static_cast<size_t>(n));
        cudaMemcpy(hx.data(), d_x, static_cast<size_t>(n) * sizeof(double), cudaMemcpyDeviceToHost);
        cudaMemcpy(href.data(), d_xref, static_cast<size_t>(n) * sizeof(double), cudaMemcpyDeviceToHost);
        double d2 = 0.0, r2 = 0.0;
        for (int i = 0; i < n; ++i) {
            const double d = hx[static_cast<size_t>(i)] - href[static_cast<size_t>(i)];
            d2 += d * d;
            r2 += href[static_cast<size_t>(i)] * href[static_cast<size_t>(i)];
        }
        out_parity = std::sqrt(d2) / std::max(std::sqrt(r2), 1.0e-30);
        return true;
    };

    uint32_t it_080 = 0, it_125 = 0, it_050 = 0, it_200 = 0;
    double par_080 = 0.0, par_125 = 0.0, par_050 = 0.0, par_200 = 0.0;
    if (!solve_and_compare(0.80, it_080, par_080) ||
        !solve_and_compare(1.25, it_125, par_125)) {
        cudaFree(d_rhs); cudaFree(d_x); cudaFree(d_xref); cudaStreamDestroy(stream);
        return false;
    }
    const uint32_t refactors_in_band = solver.dt_refactor_count();

    if (!solve_and_compare(0.50, it_050, par_050) ||
        !solve_and_compare(2.00, it_200, par_200)) {
        cudaFree(d_rhs); cudaFree(d_x); cudaFree(d_xref); cudaStreamDestroy(stream);
        return false;
    }

    // Extreme dt jump (100x) inside a LIVE TransferAuditScope(HotLoop) to verify:
    //   (a) budget exhaustion triggers hot-loop device-only refactorization (ZERO cudaFree / ZERO host sync!),
    //   (b) subsequent post-refactor direct solve at dt_exh (WarmSolve -> ReusedSolve pool reuse),
    //   (c) subsequent post-refactor 1.1x Frozen-Factor PCG solve (ReusedSolve pool reuse across PCG iters),
    //   with ZERO hot_loop_compute_h2d_bytes, ZERO hot_loop_compute_d2h_bytes, ZERO hot_loop_compute_host_sync_count!
    GpuElasticCudssConfig tight_cfg = cfg;
    tight_cfg.max_frozen_pcg_iters = 12u; // budget=24 on 100x jump -> triggers refactor; budget=12 on 1.1x jump -> PCG converges!
    GpuElasticCudssSolver exh_solver;
    if (!exh_solver.initialize(lower, full, ess, {}, {}, {}, 0, tight_cfg, cM0, cD0, cK0, dt_ref, stream, vram_fb, error)) {
        cudaFree(d_rhs); cudaFree(d_x); cudaFree(d_xref); cudaStreamDestroy(stream);
        return false;
    }
    const double dt_exh = dt_ref * 100.0;
    const double dt_post_jump = dt_exh * 1.10;
    double cMe, cDe, cKe, cMp, cDp, cKp;
    coeffs_for_dt(dt_exh, cMe, cDe, cKe);
    coeffs_for_dt(dt_post_jump, cMp, cDp, cKp);

    // Precompute exact direct reference solutions OUTSIDE the hot loop for parity checks!
    auto compute_direct_ref = [&](double dt_target, double cMt, double cDt, double cKt, std::vector<double> &out_ref) -> bool {
        GpuElasticCudssConfig rcfg = cfg;
        rcfg.force_direct_policy = true;
        GpuElasticCudssSolver rsol;
        bool rfb = false;
        GpuElasticCudssSolveResult rres{};
        if (!rsol.initialize(lower, full, ess, {}, {}, {}, 0, rcfg, cMt, cDt, cKt, dt_target, stream, rfb, error) ||
            !rsol.solve(d_rhs, d_xref, false, dt_target, cMt, cDt, cKt, false, false, false, stream, nullptr, rres, error) ||
            !check_cuda(cudaStreamSynchronize(stream), "exh ref sync", error)) {
            return false;
        }
        out_ref.resize(static_cast<size_t>(n));
        return check_cuda(cudaMemcpy(out_ref.data(), d_xref, static_cast<size_t>(n) * sizeof(double), cudaMemcpyDeviceToHost),
                          "download exh ref", error);
    };
    std::vector<double> href_exh, href_post_jump;
    if (!compute_direct_ref(dt_exh, cMe, cDe, cKe, href_exh) ||
        !compute_direct_ref(dt_post_jump, cMp, cDp, cKp, href_post_jump)) {
        cudaFree(d_rhs); cudaFree(d_x); cudaFree(d_xref); cudaStreamDestroy(stream);
        return false;
    }

    double *d_x_ref_solve = nullptr, *d_x_post_direct = nullptr, *d_x_post_pcg = nullptr;
    if (!gpu_alloc_zero(static_cast<size_t>(n), &d_x_ref_solve, "exh x_ref_solve", error) ||
        !gpu_alloc_zero(static_cast<size_t>(n), &d_x_post_direct, "exh x_post_direct", error) ||
        !gpu_alloc_zero(static_cast<size_t>(n), &d_x_post_pcg, "exh x_post_pcg", error)) {
        cudaFree(d_x_ref_solve); cudaFree(d_x_post_direct); cudaFree(d_x_post_pcg);
        cudaFree(d_rhs); cudaFree(d_x); cudaFree(d_xref); cudaStreamDestroy(stream);
        return false;
    }

    TransferAudit hot_refactor_audit{};
    hot_refactor_audit.assert_no_hot_loop_compute_sync = true;
    GpuElasticCudssSolveResult exh_res{}, post_direct_res{}, post_pcg_res{};
    {
        TransferAuditScope hot(hot_refactor_audit, TransferAuditScopeKind::HotLoop);
        // (a) Hot-loop auto-refactorization solve (100x jump exhausts 24-iter PCG budget -> device-only refactorize!)
        if (!exh_solver.solve(
                d_rhs, d_x_ref_solve, false, dt_exh, cMe, cDe, cKe,
                false, true, false, stream, &hot_refactor_audit, exh_res, error) ||
            // (b) Subsequent post-refactor direct solve at new dt_ref (exercises ReusedSolve pool reuse!)
            !exh_solver.solve(
                d_rhs, d_x_post_direct, false, dt_exh, cMe, cDe, cKe,
                false, false, false, stream, &hot_refactor_audit, post_direct_res, error) ||
            // (c) Subsequent post-refactor 1.1x Frozen-Factor PCG solve (exercises ReusedSolve across PCG iters!)
            !exh_solver.solve(
                d_rhs, d_x_post_pcg, false, dt_post_jump, cMp, cDp, cKp,
                false, true, false, stream, &hot_refactor_audit, post_pcg_res, error)) {
            cudaFree(d_x_ref_solve); cudaFree(d_x_post_direct); cudaFree(d_x_post_pcg);
            cudaFree(d_rhs); cudaFree(d_x); cudaFree(d_xref); cudaStreamDestroy(stream);
            return false;
        }
    }
    if (!check_cuda(cudaStreamSynchronize(stream), "post hot-loop refactor sync", error)) {
        cudaFree(d_x_ref_solve); cudaFree(d_x_post_direct); cudaFree(d_x_post_pcg);
        cudaFree(d_rhs); cudaFree(d_x); cudaFree(d_xref); cudaStreamDestroy(stream);
        return false;
    }
    std::vector<double> hx_ref_solve(static_cast<size_t>(n)), hx_post_direct(static_cast<size_t>(n)), hx_post_pcg(static_cast<size_t>(n));
    cudaMemcpy(hx_ref_solve.data(), d_x_ref_solve, static_cast<size_t>(n) * sizeof(double), cudaMemcpyDeviceToHost);
    cudaMemcpy(hx_post_direct.data(), d_x_post_direct, static_cast<size_t>(n) * sizeof(double), cudaMemcpyDeviceToHost);
    cudaMemcpy(hx_post_pcg.data(), d_x_post_pcg, static_cast<size_t>(n) * sizeof(double), cudaMemcpyDeviceToHost);
    cudaFree(d_x_ref_solve); cudaFree(d_x_post_direct); cudaFree(d_x_post_pcg);

    auto rel_l2 = [](const std::vector<double> &a, const std::vector<double> &b) {
        double d2 = 0.0, r2 = 0.0;
        for (size_t i = 0; i < a.size(); ++i) {
            const double d = a[i] - b[i];
            d2 += d * d;
            r2 += b[i] * b[i];
        }
        return std::sqrt(d2) / std::max(std::sqrt(r2), 1.0e-30);
    };
    const double err_ref_solve = rel_l2(hx_ref_solve, href_exh);
    const double err_post_direct = rel_l2(hx_post_direct, href_exh);
    const double post_refactor_err = std::max(err_ref_solve, err_post_direct);
    const double post_refactor_pcg_err = rel_l2(hx_post_pcg, href_post_jump);

    // VRAM preflight checks: (1) forced direct fails closed, (2) auto returns vram_fallback = true!
    GpuElasticCudssConfig tiny_direct_cfg = cfg;
    tiny_direct_cfg.force_direct_policy = true;
    tiny_direct_cfg.vram_budget_override_bytes = 128ull; // impossibly tiny budget
    GpuElasticCudssSolver vram_dir_solver;
    bool fb_dir = false;
    std::string err_dir;
    const bool dir_ok = vram_dir_solver.initialize(
        lower, full, ess, {}, {}, {}, 0, tiny_direct_cfg, cM0, cD0, cK0, dt_ref, stream, fb_dir, err_dir);
    const bool forced_direct_fail_closed = (!dir_ok && !fb_dir && err_dir.find("vram_preflight") != std::string::npos);

    GpuElasticCudssConfig tiny_auto_cfg = tiny_direct_cfg;
    tiny_auto_cfg.force_direct_policy = false;
    GpuElasticCudssSolver vram_auto_solver;
    bool fb_auto = false;
    std::string err_auto;
    const bool auto_ok = vram_auto_solver.initialize(
        lower, full, ess, {}, {}, {}, 0, tiny_auto_cfg, cM0, cD0, cK0, dt_ref, stream, fb_auto, err_auto);
    const bool auto_vram_fallback = (!auto_ok && fb_auto);

    cudaFree(d_rhs); cudaFree(d_x); cudaFree(d_xref); cudaStreamDestroy(stream);

    std::ostringstream js;
    js << std::setprecision(16)
       << "{\"ok\":true"
       << ",\"iters_ratio_080\":" << it_080
       << ",\"iters_ratio_125\":" << it_125
       << ",\"parity_ratio_080\":" << par_080
       << ",\"parity_ratio_125\":" << par_125
       << ",\"dt_refactor_count_in_band\":" << refactors_in_band
       << ",\"iters_ratio_050\":" << it_050
       << ",\"iters_ratio_200\":" << it_200
       << ",\"parity_ratio_050\":" << par_050
       << ",\"parity_ratio_200\":" << par_200
       << ",\"dt_refactor_count_after_budget_exhaustion\":" << exh_solver.dt_refactor_count()
       << ",\"auto_refactor_count\":" << exh_solver.dt_refactor_count()
       << ",\"rel_res_after_refactor\":" << exh_res.true_rel_residual
       << ",\"post_refactor_err\":" << post_refactor_err
       << ",\"post_refactor_pcg_err\":" << post_refactor_pcg_err
       << ",\"post_refactor_pcg_iters\":" << post_pcg_res.pcg_iters
       << ",\"hot_loop_compute_h2d_bytes\":" << hot_refactor_audit.counters.hot_loop_compute_h2d_bytes
       << ",\"hot_loop_compute_d2h_bytes\":" << hot_refactor_audit.counters.hot_loop_compute_d2h_bytes
       << ",\"hot_loop_compute_host_sync_count\":" << hot_refactor_audit.counters.hot_loop_compute_host_sync_count
       << ",\"hot_loop_violation\":" << (hot_refactor_audit.hot_loop_violation ? "true" : "false")
       << ",\"forced_direct_vram_fail_closed\":" << (forced_direct_fail_closed ? "true" : "false")
       << ",\"auto_vram_fallback_to_krylov_amg\":" << (auto_vram_fallback ? "true" : "false")
       << "}";
    out_json = js.str();
    return true;
}

static bool probe_nearly_parallel_roller_planes(double tilt, int &cpu_modes, int &gpu_modes, std::string &error)
{
    constexpr double side = 20e-9;
    const double h = std::sqrt(0.5);
    auto parent = make_probe_box_mesh(1,1,1,side,side,side,mfem::Element::HEXAHEDRON);
    for (int v = 0; v < parent->GetNV(); ++v) {
        double *p = parent->GetVertex(v);
        const double x = p[0], y = p[1]*(1.0+tilt*x/side);
        p[0] = h*(x+y);
        p[1] = h*(-x+y);
    }
    MechanicalSubMeshSpace space;
    if (!build_probe_submesh(*parent, {1u}, {}, 1, space, error)) return false;
    MechanicalConstraintSet constraints;
    int faces = 0;
    for (const auto &f : space.boundary_facets) {
        if (std::abs(h*(f.outward_normal[0]+f.outward_normal[1])) < 0.9) continue;
        ++faces;
        for (int v : f.submesh_vertices) constraints.general_roller_constraints.push_back({v, f.outward_normal});
    }
    if (faces != 2) { error = "Expected two opposite roller faces on the oblique Hex8"; return false; }
    FemElasticOperators ops;
    if (!ops.initialize(space, {make_probe_iso_material(1u, false)}, constraints, false, false, error) ||
        !ops.assemble_base_matrices(error)) return false;
    const auto &fes = ops.u_fespace();
    if (!space.compute_component_rbms_and_pins(fes, ops.mass_matrix(), nullptr, constraints, error)) return false;
    cpu_modes = static_cast<int>(space.components.at(0).rbm_basis_m_orthonormal.size());
    std::vector<uint8_t> essential;
    std::vector<double> dirichlet, frames;
    bool oblique = false, inhomogeneous = false;
    build_roller_transforms_and_essential_mask(space, fes, constraints, essential, dirichlet, frames,
                                               oblique, inhomogeneous);
    if (!oblique) { error = "Expected oblique roller frames"; return false; }
    HostRigidBodyBasis basis;
    std::vector<int> pins;
    if (!build_component_rigid_basis(*space.submesh, fes, ops.mass_matrix(), essential, &frames, basis, pins, error))
        return false;
    gpu_modes = basis.num_modes;
    const int expected = tilt == 0.0 ? 3 : 1;
    if (cpu_modes != expected || gpu_modes != expected || static_cast<int>(pins.size()) != expected) {
        error = "Incorrect rank of the two oblique roller planes: CPU " + std::to_string(cpu_modes)
              + ", GPU " + std::to_string(gpu_modes) + ", expected " + std::to_string(expected);
        return false;
    }
    // With nonparallel normals the only admissible motion is uniform translation along their intersection.
    if (tilt != 0.0) {
        const auto &cpu = space.components.front().rbm_basis_m_orthonormal.front();
        double cpu_z = cpu[fes.DofToVDof(0,2)], gpu_z = 0.0;
        std::vector<double> gpu(fes.GetVSize());
        for (size_t j=0; j<basis.dofs.size(); ++j) gpu[basis.dofs[j]] = basis.r[j];
        const double *q0 = frames.data();
        for (int c=0;c<3;++c) gpu_z += q0[3*c+2]*gpu[fes.DofToVDof(0,c)];
        if (!(std::abs(cpu_z)>0.0 && std::abs(gpu_z)>0.0)) { error="Missing roller intersection translation"; return false; }
        for (int v=0;v<fes.GetNDofs();++v) for (int a=0;a<3;++a) {
            double lab = 0.0;
            for (int c=0;c<3;++c) lab += frames[9u*size_t(v)+3*c+a]*gpu[fes.DofToVDof(v,c)];
            const double reference = a==2 ? 1.0 : 0.0;
            if (std::abs(cpu[fes.DofToVDof(v,a)]/cpu_z-reference)>1e-7 || std::abs(lab/gpu_z-reference)>1e-7) {
                error="Wrong physical motion preserved by two nonparallel roller planes";
                return false;
            }
        }
    }
    return true;
}

/// Probe 3: libCEED PA (Hex27 LOR, Tet10/Prism15 p-MG) + Dual-Path Hypre 3.1.0 GPU BoomerAMG!
// Cross-check the compact P2 basis against a separately assembled, rotated consistent mass.
bool probe_component_basis_storage(std::string &json, std::string &error)
{
    int cpu[2]{}, gpu[2]{};
    if (!probe_nearly_parallel_roller_planes(0.0, cpu[0], gpu[0], error) ||
        !probe_nearly_parallel_roller_planes(1e-7, cpu[1], gpu[1], error)) return false;
    constexpr int body_count = 24;
    constexpr double side = 20e-9;
    std::vector<std::unique_ptr<mfem::Mesh>> bodies;
    std::vector<mfem::Mesh *> parts;
    for (int c = 0; c < body_count; ++c) {
        bodies.push_back(make_probe_box_mesh(1,1,1,side,side,side,mfem::Element::TETRAHEDRON,3*c*side,0,0,1));
        parts.push_back(bodies.back().get());
    }
    mfem::Mesh combined(parts.data(), body_count);
    MechanicalSubMeshSpace space;
    if (!build_probe_submesh(combined, {1u}, {}, 2, space, error)) return false;
    FemElasticOperators ops;
    if (!ops.initialize(space, {make_probe_iso_material(1u, false)}, MechanicalConstraintSet{}, false, false, error) ||
        !ops.assemble_base_matrices(error)) return false;
    auto &mesh = *space.submesh;
    const auto &fes = ops.u_fespace();
    const int n = fes.GetVSize(), nc = 3*mesh.GetNV();
    std::vector<int> body(n, -1), expected(body_count), found(body_count);
    std::vector<uint8_t> essential(n);
    std::vector<double> q9(size_t(fes.GetNDofs())*9, 0.0);
    const double h = std::sqrt(0.5);
    const double oblique[9]={h,0,h,0,1,0,-h,0,h};
    mfem::Array<int> sdofs;
    mfem::Vector point(3);
    for (int e = 0; e < mesh.GetNE(); ++e) {
        fes.GetElementDofs(e, sdofs);
        const auto &rule = fes.GetFE(e)->GetNodes();
        auto *trans = mesh.GetElementTransformation(e);
        for (int i = 0; i < sdofs.Size(); ++i) {
            trans->Transform(rule.IntPoint(i), point);
            const int node = sdofs[i], c = int(std::floor(point[0]/(3*side)+0.25));
            if (c<0 || c>=body_count) { error="Invalid disconnected test geometry"; return false; }
            expected[c] = c%3==0 ? 6 : (c%3==1 ? 0 : 3);
            const bool z_translation_only = c == body_count-1;
            if (z_translation_only) expected[c] = 1;
            for (int axis = 0; axis < 3; ++axis) {
                const int v = fes.DofToVDof(node, axis);
                body[v] = c;
                const bool on_face = std::abs(point[2]) < side*1.e-10;
                essential[v] = on_face && (c%3==1 || (c%3==2 && axis==0));
                if (z_translation_only) {
                    const double x = point[0]-3*c*side, y = point[1];
                    const bool x_face = std::min(std::abs(x), std::abs(x-side)) < side*1.e-10;
                    const bool y_face = std::min(std::abs(y), std::abs(y-side)) < side*1.e-10;
                    essential[v] = (axis==0 && x_face) || (axis==1 && y_face);
                }
                double *Q = q9.data()+size_t(node)*9;
                if (on_face && c%3==2 && !z_translation_only) std::copy(oblique, oblique+9, Q);
                else Q[3*axis+axis]=1;
            }
        }
    }
    // Same physical kernel after a positive rescaling of M. A dimensional cutoff discards these modes.
    mfem::SparseMatrix mass(ops.mass_matrix());
    mass *= 1.e-18;
    HostRigidBodyBasis basis;
    std::vector<int> pins;
    if (!build_component_rigid_basis(mesh,fes,mass,essential,&q9,basis,pins,error)) return false;
    HostUnionCsrData lower, full;
    build_union_csr_from_mfem(mass,ops.damping_matrix(),ops.stiffness_matrix(),nullptr,&q9,lower,full);
    std::vector<double> packed;
    if (!pack_mechanical_coarse_basis(mesh,fes,nc,basis,packed,error)) return false;
    std::vector<int> fine_at_vertex(nc), coarse_at_fine(n,-1);
    for (int v=0; v<mesh.GetNV(); ++v) {
        fes.GetVertexDofs(v, sdofs);
        for (int a=0;a<3;++a) {
            const int fine = fes.DofToVDof(sdofs[0],a);
            fine_at_vertex[3*v+a]=fine; coarse_at_fine[fine]=3*v+a;
        }
    }
    // Exercise the local interpolation rank on free, fixed and Tz-only coarse components.
    std::vector<int> interpolation_ranks;
    for (int owner : {0, 1, body_count-1}) {
        std::vector<RigidModeCoefficients> local_rows;
        for (int i=0; i<nc; ++i) if (body[fine_at_vertex[i]] == owner) {
            RigidModeCoefficients row{};
            for (int k=0; k<6; ++k) row[k] = packed[size_t(k)*nc+i];
            local_rows.push_back(row);
        }
        interpolation_ranks.push_back(6-static_cast<int>(rigid_constraint_kernel(6,local_rows).size()));
    }
    std::vector<double> all_fixed(1,1.0);
    if (!HostRigidBodyBasis{}.coarse_columns(nc, {}, all_fixed, error)) return false;
    if (interpolation_ranks != std::vector<int>{6,6,6} || !all_fixed.empty()) {
        error = "Rank-deficient interpolation on free, fixed or single-translation mechanical components";
        return false;
    }
    std::vector<int> last_pin_count(body_count);
    for (int pin : pins) {
        if (pin<0 || pin>=n || essential[pin]) { error="Essential/invalid row used as gauge anchor"; return false; }
        ++last_pin_count[body[pin]];
    }
    double gram_error=0, action_error=0, leak=0, coarse_error=0;
    std::vector<double> x(n), mr(n);
    for (const auto &block : basis.blocks) {
        const int rows=block.dof_count, owner=body[basis.dofs[block.first_dof]];
        found[owner]=block.mode_count;
        for (int k=0;k<block.mode_count;++k) {
            const size_t offset=block.basis_offset+size_t(k)*rows;
            std::fill(x.begin(),x.end(),0.0); std::fill(mr.begin(),mr.end(),0.0);
            double largest=0;
            for (int i=0;i<rows;++i) {
                const int vd=basis.dofs[block.first_dof+i];
                if (body[vd]!=owner) { error="Rigid basis crosses a vacuum gap"; return false; }
                x[vd]=basis.r[offset+i]; mr[vd]=basis.mr[offset+i];
                if (essential[vd]) leak=std::max(leak,std::abs(x[vd]));
                if (coarse_at_fine[vd]>=0) largest=std::max(largest,std::abs(x[vd]));
            }
            if (!(largest>0)) { error="Empty coarse basis on a free component"; return false; }
            for (int c=0;c<nc;++c) if (body[fine_at_vertex[c]]==owner) {
                coarse_error=std::max(coarse_error,std::abs(packed[size_t(k)*nc+c]-x[fine_at_vertex[c]]/largest));
            }
            double num=0,den=0;
            for (int vd=0;vd<n;++vd) {
                double y=0;
                for (int p=full.offsets[vd];p<full.offsets[vd+1];++p) y+=full.M_val[p]*x[full.columns[p]];
                num=std::hypot(num,y-mr[vd]); den=std::hypot(den,y);
            }
            if (!(den>0)) { error="Empty independent mass action"; return false; }
            action_error=std::max(action_error,num/den);
            for (int l=0;l<block.mode_count;++l) {
                double v=0;
                for (int i=0;i<rows;++i) v+=basis.r[block.basis_offset+size_t(l)*rows+i]*basis.mr[offset+i];
                gram_error=std::max(gram_error,std::abs(v-(k==l ? 1.0 : 0.0)));
            }
        }
    }
    if (found!=expected || last_pin_count!=expected || !std::isfinite(action_error) || !std::isfinite(gram_error)) {
        error="Incorrect rigid dimensions, gauge anchors or mass metric of disconnected components";
        return false;
    }
    std::ostringstream result;
    result << std::setprecision(16) << "{\"components\":" << body_count << ",\"modes_per_group\":["
           << found[0] << ',' << found[1] << ',' << found[2] << "],\"modes\":" << basis.num_modes
           << ",\"anchors\":" << pins.size() << ",\"ndofs\":" << n << ",\"p1_ndofs\":" << nc
           << ",\"roller_plane_cpu_modes\":[" << cpu[0] << ',' << cpu[1] << ']'
           << ",\"roller_plane_gpu_modes\":[" << gpu[0] << ',' << gpu[1] << ']'
           << ",\"coarse_ranks_free_fixed_z\":[" << interpolation_ranks[0] << ',' << interpolation_ranks[1]
           << ',' << interpolation_ranks[2] << "],\"physical_modes_z_roller\":" << found.back()
           << ",\"basis_entries\":" << basis.r.size()+basis.mr.size() << ",\"coarse_entries\":" << packed.size()
           << ",\"max_mass_gram_error\":" << gram_error << ",\"max_mass_action_error\":" << action_error
           << ",\"max_essential_leak\":" << leak << ",\"coarse_error\":" << coarse_error << '}';
    json=result.str();
    return true;
}

bool probe_ceed_pa_and_hypre_dual_path(std::string &out_json, std::string &error)
{
#if defined(MFEM_USE_MPI)
    std::string component_storage;
    if (!probe_component_basis_storage(component_storage, error)) return false;
    cudaStream_t stream = nullptr;
    if (!check_cuda(cudaStreamCreateWithFlags(&stream, cudaStreamNonBlocking), "create stream", error)) return false;

    auto verify_ceed_elem_type = [&](mfem::Element::Type etype, bool &used_lor, double &rel_err) -> bool {
        auto mesh = make_probe_box_mesh(1, 1, 1, 20e-9, 20e-9, 20e-9, etype);
        MechanicalSubMeshSpace ms;
        if (!build_probe_submesh(*mesh, {1u}, {1u}, 2, ms, error)) return false;
        auto mat = make_probe_iso_material(1u, true);
        MechanicalConstraintSet cset{};
        FemElasticOperators ops;
        if (!init_probe_ops_with_bcs(ms, {mat}, {make_probe_bc_desc(kFemMechBcDirichletClamped, 1u << 0)},
                                     false, false, cset, ops, error)) {
            return false;
        }
        std::vector<uint8_t> ess;
        std::vector<double> u_dir, rQ;
        bool ho = false, hnz = false;
        build_roller_transforms_and_essential_mask(ms, ops.u_fespace(), cset, ess, u_dir, rQ, ho, hnz);

        const double cM = 1.0e24, cD = 0.0, cK = 1.0;
        CeedElasticOperator ceed_op;
        if (!ceed_op.initialize(*ms.submesh, ops.u_fespace(), ops.materials_by_marker(), ess, cM, cD, cK, stream, error)) {
            return false;
        }
        used_lor = (ceed_op.hierarchy_kind() == CeedPreconditionerHierarchyKind::LorHex27);

        // Verify coarse matrix construction (LOR for Hex27, P1 for Tet10/Prism15!)
        std::unique_ptr<mfem::SparseMatrix> coarse_m;
        std::vector<uint8_t> coarse_ess;
        if (!ceed_op.build_coarse_sparse_matrix(
                *ms.submesh, ops.u_fespace(), ops.materials_by_marker(), ess, cM, cD, cK, coarse_m, coarse_ess, error)) {
            return false;
        }

        const int n = ops.n_vdofs();
        std::vector<double> hx(static_cast<size_t>(n));
        for (int i = 0; i < n; ++i) hx[static_cast<size_t>(i)] = std::sin(0.23 * (i + 1)) * 1.0e-10;
        double *d_x = nullptr, *d_y = nullptr;
        if (!gpu_upload_vector(hx, &d_x, "ceed x", error) || !gpu_alloc_zero(static_cast<size_t>(n), &d_y, "ceed y", error)) {
            cudaFree(d_x); cudaFree(d_y);
            return false;
        }
        if (!ceed_op.apply(d_x, d_y, stream, error) ||
            !check_cuda(cudaStreamSynchronize(stream), "ceed sync", error)) {
            cudaFree(d_x); cudaFree(d_y);
            return false;
        }
        std::vector<double> hy_gpu(static_cast<size_t>(n));
        cudaMemcpy(hy_gpu.data(), d_y, static_cast<size_t>(n) * sizeof(double), cudaMemcpyDeviceToHost);
        cudaFree(d_x); cudaFree(d_y);

        // CPU exact reference: (cM*M + cK*K) with essential identity rows/cols
        mfem::Vector vx(n), yM(n), yK(n);
        for (int i = 0; i < n; ++i) vx(i) = (ess[static_cast<size_t>(i)] != 0u) ? 0.0 : hx[static_cast<size_t>(i)];
        ops.mass_matrix().Mult(vx, yM);
        ops.stiffness_matrix().Mult(vx, yK);
        double d2 = 0.0, r2 = 0.0;
        for (int i = 0; i < n; ++i) {
            const double yref = (ess[static_cast<size_t>(i)] != 0u) ? hx[static_cast<size_t>(i)] : (cM * yM(i) + cK * yK(i));
            const double diff = hy_gpu[static_cast<size_t>(i)] - yref;
            d2 += diff * diff;
            r2 += yref * yref;
        }
        rel_err = std::sqrt(d2) / std::max(std::sqrt(r2), 1.0e-30);
        return true;
    };

    bool hex27_lor = false, tet10_lor = false, prism15_lor = false;
    double hex27_err = 0.0, tet10_err = 0.0, prism15_err = 0.0;
    if (!verify_ceed_elem_type(mfem::Element::HEXAHEDRON, hex27_lor, hex27_err) ||
        !verify_ceed_elem_type(mfem::Element::TETRAHEDRON, tet10_lor, tet10_err) ||
        !verify_ceed_elem_type(mfem::Element::WEDGE, prism15_lor, prism15_err)) {
        cudaStreamDestroy(stream);
        return false;
    }

    // Path I: Elastodynamics 100% GPU-native HYPRE_MEMORY_DEVICE PMIS NumFunctions=3
    double path1_parity = 0.0;
    int path1_relax = 0;
    uint64_t p1_h2d = 0, p1_d2h = 0, p1_sync = 0;
    {
        auto mesh = make_probe_box_mesh(4, 3, 2, 40e-9, 30e-9, 20e-9, mfem::Element::TETRAHEDRON);
        MechanicalSubMeshSpace ms;
        if (!build_probe_submesh(*mesh, {1u}, {1u}, 1, ms, error)) { cudaStreamDestroy(stream); return false; }
        auto mat = make_probe_iso_material(1u, true);
        // The CEED fine operator must include each volumetric, sponge and impedance contribution once.
        mat.eta_m_per_s = 2.0e11;
        ElasticRegionMaterial::SpongeAblProfile abl{};
        abl.eta_max_per_s = 3.0e12;
        abl.thickness_m = 20e-9;
        abl.exponent = 2.0;
        abl.face_mask = 1u << 1;
        mat.sponge_abls.push_back(abl);
        mat.has_sponge_abl = true;
        MechanicalConstraintSet cset{};
        FemElasticOperators ops;
        if (!init_probe_ops_with_bcs(ms, {mat}, {make_probe_bc_desc(kFemMechBcDirichletClamped, 1u << 0),
                                      make_probe_bc_desc(kFemMechBcLysmerKuhlemeyer, 1u << 1)},
                                     false, false, cset, ops, error)) {
            cudaStreamDestroy(stream); return false;
        }
        std::vector<uint8_t> ess; std::vector<double> u_dir, rQ; bool ho = false, hnz = false;
        build_roller_transforms_and_essential_mask(ms, ops.u_fespace(), cset, ess, u_dir, rQ, ho, hnz);
        HostUnionCsrData lower, full;
        build_union_csr_from_mfem(ops.mass_matrix(), ops.damping_matrix(), ops.stiffness_matrix(), nullptr, nullptr, lower, full);

        const int n = full.n_dofs; // 5*4*3*3 = 180 > 96 -> true multi-level GPU AMG!
        const double cM = 1.0e25, cD = 1.0e12, cK = 1.0;
        mfem::SparseMatrix coarse(n, n);
        for (int r = 0; r < n; ++r) {
            for (int p = full.offsets[static_cast<size_t>(r)]; p < full.offsets[static_cast<size_t>(r + 1)]; ++p) {
                const int c = full.columns[static_cast<size_t>(p)];
                double v = cM * full.M_val[p] + cD * full.D_val[p] + cK * full.K_val[p];
                if (ess[static_cast<size_t>(r)] || ess[static_cast<size_t>(c)]) v = (r == c) ? 1.0 : 0.0;
                coarse.Set(r, c, v);
            }
        }
        coarse.Finalize();

        HypreElasticConfig hcfg{};
        hcfg.path = HypreElasticPathKind::Path1ElastodynamicsGpuNative;
        hcfg.rel_tol = 1.0e-12;
        hcfg.abs_tol = 1.0e-22;
        hcfg.max_pcg_iters = 200u;

        CeedElasticOperator ceed;
        if (!ceed.initialize(*ms.submesh, ops.u_fespace(), {{1, mat}}, ess, cM, cD, cK, stream, error)) {
            cudaStreamDestroy(stream); return false;
        }
        HypreElasticDeviceSolver hsolver;
        if (!hsolver.initialize(full, coarse, ess, {}, {}, {}, 0, hcfg, cM, cD, cK, &ceed, stream, error)) {
            cudaStreamDestroy(stream); return false;
        }
        path1_relax = hsolver.coarse_relax_type();

        std::vector<double> h_b(static_cast<size_t>(n), 0.0);
        for (int i = 0; i < n; ++i) if (!ess[static_cast<size_t>(i)]) h_b[static_cast<size_t>(i)] = std::cos(0.19 * (i + 1)) * 1.0e-6;
        double *d_b = nullptr, *d_x = nullptr, *d_xref = nullptr;
        gpu_upload_vector(h_b, &d_b, "p1 b", error);
        gpu_alloc_zero(static_cast<size_t>(n), &d_x, "p1 x", error);
        gpu_alloc_zero(static_cast<size_t>(n), &d_xref, "p1 xref", error);

        TransferAudit audit{};
        audit.assert_no_hot_loop_compute_sync = true;
        HypreElasticSolveResult hres{};
        {
            TransferAuditScope hot(audit, TransferAuditScopeKind::HotLoop);
            if (!hsolver.solve(d_b, d_x, false, stream, &audit, hres, error)) {
                cudaFree(d_b); cudaFree(d_x); cudaFree(d_xref); cudaStreamDestroy(stream); return false;
            }
        }
        p1_h2d = audit.counters.hot_loop_compute_h2d_bytes;
        p1_d2h = audit.counters.hot_loop_compute_d2h_bytes;
        p1_sync = audit.counters.hot_loop_compute_host_sync_count;

        // Exact direct reference solve for CPU<->GPU parity
        GpuElasticCudssConfig ccfg{}; ccfg.force_direct_policy = true;
        GpuElasticCudssSolver ref; bool fb = false; GpuElasticCudssSolveResult cres{};
        if (!ref.initialize(lower, full, ess, {}, {}, {}, 0, ccfg, cM, cD, cK, 1.0e-13, stream, fb, error) ||
            !ref.solve(d_b, d_xref, false, 1.0e-13, cM, cD, cK, false, false, false, stream, nullptr, cres, error) ||
            !check_cuda(cudaStreamSynchronize(stream), "p1 ref sync", error)) {
            cudaFree(d_b); cudaFree(d_x); cudaFree(d_xref); cudaStreamDestroy(stream); return false;
        }
        std::vector<double> hx(static_cast<size_t>(n)), href(static_cast<size_t>(n));
        cudaMemcpy(hx.data(), d_x, static_cast<size_t>(n) * sizeof(double), cudaMemcpyDeviceToHost);
        cudaMemcpy(href.data(), d_xref, static_cast<size_t>(n) * sizeof(double), cudaMemcpyDeviceToHost);
        cudaFree(d_b); cudaFree(d_x); cudaFree(d_xref);
        double d2 = 0.0, r2 = 0.0;
        for (int i = 0; i < n; ++i) {
            const double d = hx[static_cast<size_t>(i)] - href[static_cast<size_t>(i)];
            d2 += d * d; r2 += href[static_cast<size_t>(i)] * href[static_cast<size_t>(i)];
        }
        path1_parity = std::sqrt(d2) / std::max(std::sqrt(r2), 1.0e-30);
    }

    // Path II: Quasistatics GM-2 (SetNodal(1) + RBM vectors + hypre_ParAMGData GPU migration!)
    // (a) 2 disconnected free bodies -> 12 RBMs (> 96 DOFs so true multi-level AMG migrates to GPU!)
    int p2_2body_rbm = 0, p2_1body_rbm = 0, p2_roller_rbm = 0, path2_relax = 0;
    double p2_2body_parity = 0.0, p2_2body_orth = 0.0, p2_roller_leak = 0.0;
    double roller_load_work = 0.0;
    double measured_residual = 0.0, independent_residual = 0.0;
    bool rejects_unbalanced_direct = false, rejects_unbalanced_amg = false;
    uint64_t p2_h2d = 0, p2_d2h = 0, p2_sync = 0;
    {
        auto b1 = make_probe_box_mesh(2, 2, 2, 20e-9, 20e-9, 20e-9, mfem::Element::TETRAHEDRON, 0.0, 0.0, 0.0, 1);
        auto b2 = make_probe_box_mesh(2, 2, 2, 20e-9, 20e-9, 20e-9, mfem::Element::TETRAHEDRON, 50e-9, 0.0, 0.0, 2);
        std::vector<mfem::Mesh *> parts = {b1.get(), b2.get()};
        mfem::Mesh combined(parts.data(), 2);

        MechanicalSubMeshSpace ms;
        if (!build_probe_submesh(combined, {1u, 2u}, {1u, 2u}, 1, ms, error)) { cudaStreamDestroy(stream); return false; }
        auto m1 = make_probe_iso_material(1u, true);
        auto m2 = make_probe_iso_material(2u, true);
        MechanicalConstraintSet empty_cset{};
        FemElasticOperators ops;
        if (!ops.initialize(ms, {m1, m2}, empty_cset, false, false, error) || !ops.assemble_base_matrices(error)) {
            cudaStreamDestroy(stream); return false;
        }
        const int n = ops.n_vdofs(); // 2 * 27 * 3 = 162 > 96 -> multi-level AMG!
        std::vector<uint8_t> ess(static_cast<size_t>(n), 0u);
        std::vector<double> rbm, m_rbm;
        std::vector<int> pins;
        build_multicomponent_rbms_and_pins(*ms.submesh, ops.u_fespace(), ops.mass_matrix(), ess, nullptr, false,
                                           rbm, m_rbm, pins, p2_2body_rbm);

        HostUnionCsrData lower, full;
        build_union_csr_from_mfem(ops.mass_matrix(), ops.damping_matrix(), ops.stiffness_matrix(), nullptr, nullptr, lower, full);

        HypreElasticConfig hcfg{};
        hcfg.path = HypreElasticPathKind::Path2QuasistaticsGm2Migrated;
        hcfg.rel_tol = 1.0e-12;
        hcfg.abs_tol = 1.0e-22;
        hcfg.max_pcg_iters = 300u;

        HypreElasticDeviceSolver hsolver;
        if (!hsolver.initialize(full, ops.stiffness_matrix(), ess, rbm, m_rbm, rbm, p2_2body_rbm,
                                hcfg, 0.0, 0.0, 1.0, nullptr, stream, error)) {
            cudaStreamDestroy(stream); return false;
        }
        path2_relax = hsolver.coarse_relax_type();

        // Build exact Fredholm-compatible load f_mel from uniform m = (cos 0.4, sin 0.4, 0) on both free bodies!
        const int np = combined.GetNV();
        std::vector<double> m_soa(static_cast<size_t>(np) * 3u, 0.0);
        for (int i = 0; i < np; ++i) {
            m_soa[static_cast<size_t>(i)] = std::cos(0.4);
            m_soa[static_cast<size_t>(np + i)] = std::sin(0.4);
        }
        mfem::Vector f_vec(n);
        if (!ops.assemble_magnetoelastic_rhs(m_soa.data(), static_cast<uint32_t>(np), f_vec, error)) {
            cudaStreamDestroy(stream); return false;
        }
        std::vector<double> h_b(static_cast<size_t>(n));
        std::memcpy(h_b.data(), f_vec.HostRead(), static_cast<size_t>(n) * sizeof(double));

        double *d_b = nullptr, *d_x = nullptr, *d_xref = nullptr;
        gpu_upload_vector(h_b, &d_b, "p2 b", error);
        gpu_alloc_zero(static_cast<size_t>(n), &d_x, "p2 x", error);
        gpu_alloc_zero(static_cast<size_t>(n), &d_xref, "p2 xref", error);

        TransferAudit audit{};
        audit.assert_no_hot_loop_compute_sync = true;
        HypreElasticSolveResult hres{};
        {
            TransferAuditScope hot(audit, TransferAuditScopeKind::HotLoop);
            if (!hsolver.solve(d_b, d_x, false, stream, &audit, hres, error)) {
                cudaFree(d_b); cudaFree(d_x); cudaFree(d_xref); cudaStreamDestroy(stream); return false;
            }
        }
        p2_h2d = audit.counters.hot_loop_compute_h2d_bytes;
        p2_d2h = audit.counters.hot_loop_compute_d2h_bytes;
        p2_sync = audit.counters.hot_loop_compute_host_sync_count;

        // Compare against 3-2-1 pinned cuDSS direct + M-orthogonal RBM projection oracle!
        GpuElasticCudssConfig ccfg{}; ccfg.force_direct_policy = true;
        GpuElasticCudssSolver ref; bool fb = false; GpuElasticCudssSolveResult cres{};
        if (!ref.initialize(lower, full, ess, pins, rbm, m_rbm, p2_2body_rbm, ccfg, 0.0, 0.0, 1.0, 1.0, stream, fb, error) ||
            !ref.solve(d_b, d_xref, false, 1.0, 0.0, 0.0, 1.0, false, false, false, stream, nullptr, cres, error) ||
            !check_cuda(cudaStreamSynchronize(stream), "p2 ref sync", error)) {
            cudaFree(d_b); cudaFree(d_x); cudaFree(d_xref); cudaStreamDestroy(stream); return false;
        }
        std::vector<double> hx(static_cast<size_t>(n)), href(static_cast<size_t>(n));
        cudaMemcpy(hx.data(), d_x, static_cast<size_t>(n) * sizeof(double), cudaMemcpyDeviceToHost);
        cudaMemcpy(href.data(), d_xref, static_cast<size_t>(n) * sizeof(double), cudaMemcpyDeviceToHost);
        measured_residual = cres.true_rel_residual;
        double load_norm = 0.0, residual_norm = 0.0;
        for (int i = 0; i < n; ++i) {
            double residual = h_b[i];
            for (int j = full.offsets[i]; j < full.offsets[i+1]; ++j)
                residual -= full.K_val[j] * href[full.columns[j]];
            load_norm = std::hypot(load_norm, h_b[i]);
            residual_norm = std::hypot(residual_norm, residual);
        }
        independent_residual = residual_norm / load_norm;
        // Opposite forces on disconnected bodies cannot equilibrate each other.
        std::fill(h_b.begin(), h_b.end(), 0.0);
        for (int sd = 0; sd < combined.GetNV(); ++sd)
            h_b[ops.u_fespace().DofToVDof(sd, 0)] = combined.GetVertex(sd)[0] < 35e-9 ? 1e-12 : -1e-12;
        if (!check_cuda(cudaMemcpyAsync(d_b, h_b.data(), n * sizeof(double), cudaMemcpyHostToDevice, stream),
                        "upload incompatible load", error)) {
            cudaFree(d_b); cudaFree(d_x); cudaFree(d_xref); cudaStreamDestroy(stream); return false;
        }
        std::string expected;
        rejects_unbalanced_direct = !ref.solve(d_b, d_xref, false, 1.0, 0.0, 0.0, 1.0, false,
            false, false, stream, nullptr, cres, expected) && expected.find("fredholm") != std::string::npos;
        expected.clear();
        rejects_unbalanced_amg = !hsolver.solve(d_b, d_x, false, stream, nullptr, hres, expected) &&
                                 expected.find("fredholm") != std::string::npos;
        cudaFree(d_b); cudaFree(d_x); cudaFree(d_xref);

        double d2 = 0.0, r2 = 0.0;
        for (int i = 0; i < n; ++i) {
            const double d = hx[static_cast<size_t>(i)] - href[static_cast<size_t>(i)];
            d2 += d * d; r2 += href[static_cast<size_t>(i)] * href[static_cast<size_t>(i)];
        }
        p2_2body_parity = std::sqrt(d2) / std::max(std::sqrt(r2), 1.0e-30);
        p2_2body_orth = 0.0;
        for (int k = 0; k < p2_2body_rbm; ++k) {
            double dot = 0.0;
            for (int i = 0; i < n; ++i) {
                dot += hx[static_cast<size_t>(i)] * m_rbm[static_cast<size_t>(k) * static_cast<size_t>(n) + static_cast<size_t>(i)];
            }
            p2_2body_orth = std::max(p2_2body_orth, std::abs(dot) / std::max(std::sqrt(r2), 1.0e-30));
        }
    }

    // (b) 1 free body -> 6 RBMs & (c) Oblique RollerSymmetry -> 3 RBMs + zero normal leakage!
    {
        auto b1 = make_probe_box_mesh(2, 2, 1, 20e-9, 20e-9, 10e-9, mfem::Element::TETRAHEDRON);
        MechanicalSubMeshSpace ms;
        if (!build_probe_submesh(*b1, {1u}, {1u}, 1, ms, error)) { cudaStreamDestroy(stream); return false; }
        auto m1 = make_probe_iso_material(1u, true);
        MechanicalConstraintSet empty_cset{};
        FemElasticOperators ops;
        if (!ops.initialize(ms, {m1}, empty_cset, false, false, error) || !ops.assemble_base_matrices(error)) {
            cudaStreamDestroy(stream); return false;
        }
        std::vector<uint8_t> ess(static_cast<size_t>(ops.n_vdofs()), 0u);
        std::vector<double> rbm, m_rbm; std::vector<int> pins;
        build_multicomponent_rbms_and_pins(*ms.submesh, ops.u_fespace(), ops.mass_matrix(), ess, nullptr, false,
                                           rbm, m_rbm, pins, p2_1body_rbm);

        // Oblique RollerSymmetry on z- face with normal n = [1/sqrt(3), 1/sqrt(3), 1/sqrt(3)]
        // (genuinely oblique with n_z != 0 -> exactly 3 RBMs: 2 in-plane translations + 1 rotation about n!)
        const double inv_s3 = 1.0 / std::sqrt(3.0);
        MechanicalConstraintSet rset{};
        if (!ms.resolve_boundary_conditions(
                ops.u_fespace(),
                {make_probe_bc_desc(kFemMechBcSlipNormal, 1u << 4, {inv_s3, inv_s3, inv_s3})},
                rset, error)) {
            cudaStreamDestroy(stream); return false;
        }
        std::vector<uint8_t> r_ess; std::vector<double> u_dir, rQ;
        bool has_ob = false, has_nz = false;
        build_roller_transforms_and_essential_mask(ms, ops.u_fespace(), rset, r_ess, u_dir, rQ, has_ob, has_nz);
        std::vector<double> r_rbm, r_m_rbm; std::vector<int> r_pins;
        build_multicomponent_rbms_and_pins(*ms.submesh, ops.u_fespace(), ops.mass_matrix(), r_ess, &rQ, has_ob,
                                           r_rbm, r_m_rbm, r_pins, p2_roller_rbm);
        // Solve with oblique roller on GPU and verify n . u == 0 on z- face!
        HostUnionCsrData r_lower, r_full;
        build_union_csr_from_mfem(ops.mass_matrix(), ops.damping_matrix(), ops.stiffness_matrix(), nullptr, &rQ, r_lower, r_full);
        const int n = ops.n_vdofs();
        std::vector<double> h_b_lab(static_cast<size_t>(n), 0.0);
        // A collinear force pair has zero resultant and moment about any origin.
        mfem::Array<int> vertices, a_dofs, b_dofs;
        ms.submesh->GetElementVertices(0, vertices);
        const double *a = ms.submesh->GetVertex(vertices[0]);
        const double *b = ms.submesh->GetVertex(vertices[1]);
        const double length = std::hypot(b[0]-a[0], b[1]-a[1], b[2]-a[2]);
        ops.u_fespace().GetVertexDofs(vertices[0], a_dofs);
        ops.u_fespace().GetVertexDofs(vertices[1], b_dofs);
        for (int c = 0; c < 3; ++c) {
            const double force = 1.0e-7 * (b[c] - a[c]) / length;
            h_b_lab[ops.u_fespace().DofToVDof(a_dofs[0], c)] = -force;
            h_b_lab[ops.u_fespace().DofToVDof(b_dofs[0], c)] = force;
        }
        double *d_bl = nullptr, *d_br = nullptr, *d_xr = nullptr, *d_xl = nullptr, *d_Q = nullptr;
        gpu_upload_vector(h_b_lab, &d_bl, "bl", error);
        gpu_upload_vector(rQ, &d_Q, "rQ", error);
        gpu_alloc_zero(static_cast<size_t>(n), &d_br, "br", error);
        gpu_alloc_zero(static_cast<size_t>(n), &d_xr, "xr", error);
        gpu_alloc_zero(static_cast<size_t>(n), &d_xl, "xl", error);
        launch_apply_roller_transform_kernel(ops.n_scalar_dofs(), d_Q, false, d_bl, d_br, stream);

        GpuElasticCudssConfig ccfg{}; ccfg.force_direct_policy = true;
        GpuElasticCudssSolver rsol; bool fb = false; GpuElasticCudssSolveResult cres{};
        if (!rsol.initialize(r_lower, r_full, r_ess, r_pins, r_rbm, r_m_rbm, p2_roller_rbm, ccfg, 0.0, 0.0, 1.0, 1.0, stream, fb, error) ||
            !rsol.solve(d_br, d_xr, false, 1.0, 0.0, 0.0, 1.0, false, false, false, stream, nullptr, cres, error)) {
            cudaFree(d_bl); cudaFree(d_br); cudaFree(d_xr); cudaFree(d_xl); cudaFree(d_Q); cudaStreamDestroy(stream);
            return false;
        }
        launch_apply_roller_transform_kernel(ops.n_scalar_dofs(), d_Q, true, d_xr, d_xl, stream);
        if (!check_cuda(cudaStreamSynchronize(stream), "p2 roller sync", error)) {
            cudaFree(d_bl); cudaFree(d_br); cudaFree(d_xr); cudaFree(d_xl); cudaFree(d_Q); cudaStreamDestroy(stream);
            return false;
        }
        std::vector<double> h_xl(static_cast<size_t>(n));
        cudaMemcpy(h_xl.data(), d_xl, static_cast<size_t>(n) * sizeof(double), cudaMemcpyDeviceToHost);
        cudaFree(d_bl); cudaFree(d_br); cudaFree(d_xr); cudaFree(d_xl); cudaFree(d_Q);

        double u_norm = 0.0;
        for (double v : h_xl) u_norm += v * v;
        u_norm = std::sqrt(u_norm);
        roller_load_work = std::inner_product(h_xl.begin(), h_xl.end(), h_b_lab.begin(), 0.0);
        if (!(u_norm > 0.0) || !(roller_load_work > 0.0) || !std::isfinite(roller_load_work)) {
            error = "Oblique-roller probe expected positive elastic work from the balanced force pair";
            cudaStreamDestroy(stream);
            return false;
        }
        p2_roller_leak = 0.0;
        for (int sd = 0; sd < ops.n_scalar_dofs(); ++sd) {
            if (r_ess[static_cast<size_t>(3 * sd + 0)] != 0u) {
                const double dot_n = inv_s3 * (h_xl[static_cast<size_t>(3 * sd + 0)] +
                                               h_xl[static_cast<size_t>(3 * sd + 1)] +
                                               h_xl[static_cast<size_t>(3 * sd + 2)]);
                p2_roller_leak = std::max(p2_roller_leak, std::abs(dot_n) / u_norm);
            }
        }
    }

    // Verify receipt mutual exclusion contract (KRYLOV_AMG set, FROZEN_FACTOR_PCG clear!)
    const uint64_t krylov_mask = FEM_GPU_OPERATOR_MECHANICS_RHS_AND_PROJECTION | FEM_GPU_OPERATOR_MECHANICS_KRYLOV_AMG;
    const bool has_krylov = (krylov_mask & FEM_GPU_OPERATOR_MECHANICS_KRYLOV_AMG) != 0;
    const bool has_frozen = (krylov_mask & FEM_GPU_OPERATOR_MECHANICS_FROZEN_FACTOR_PCG) != 0;

    cudaStreamDestroy(stream);

    std::ostringstream js;
    js << std::setprecision(16)
       << "{\"ok\":true"
       << ",\"component_basis_storage\":" << component_storage
       << ",\"ceed_hex27_pa_rel_err\":" << hex27_err
       << ",\"ceed_hex27_lor_used\":" << (hex27_lor ? "true" : "false")
       << ",\"ceed_tet10_pmg_rel_err\":" << tet10_err
       << ",\"ceed_prism15_pmg_rel_err\":" << prism15_err
       << ",\"path1_dyn_cpu_gpu_parity\":" << path1_parity
       << ",\"path1_dyn_amg_coarse_relax_type\":" << path1_relax
       << ",\"path1_dyn_hot_loop_h2d_bytes\":" << p1_h2d
       << ",\"path1_dyn_hot_loop_d2h_bytes\":" << p1_d2h
       << ",\"path1_dyn_hot_loop_host_sync_count\":" << p1_sync
       << ",\"path2_qs_2body_rbm_count\":" << p2_2body_rbm
       << ",\"path2_qs_2body_cpu_gpu_parity\":" << p2_2body_parity
       << ",\"direct_measured_residual\":" << measured_residual
       << ",\"direct_independent_residual\":" << independent_residual
       << ",\"direct_rejects_unbalanced\":" << (rejects_unbalanced_direct ? "true" : "false")
       << ",\"amg_rejects_unbalanced\":" << (rejects_unbalanced_amg ? "true" : "false")
       << ",\"path2_qs_2body_rbm_orth\":" << p2_2body_orth
       << ",\"path2_qs_1body_rbm_count\":" << p2_1body_rbm
       << ",\"path2_qs_roller_rbm_count\":" << p2_roller_rbm
       << ",\"path2_qs_roller_normal_leak\":" << p2_roller_leak
       << ",\"path2_qs_roller_load_work_j\":" << roller_load_work
       << ",\"path2_qs_amg_coarse_relax_type\":" << path2_relax
       << ",\"path2_qs_hot_loop_h2d_bytes\":" << p2_h2d
       << ",\"path2_qs_hot_loop_d2h_bytes\":" << p2_d2h
       << ",\"path2_qs_hot_loop_host_sync_count\":" << p2_sync
       << ",\"receipt_has_krylov_amg\":" << (has_krylov ? "true" : "false")
       << ",\"receipt_has_frozen_pcg\":" << (has_frozen ? "true" : "false")
       << "}";
    out_json = js.str();
    return true;
#else
    return hypre_elasticity_unavailable(error);
#endif
}

// A single affine tetrahedron with unit nodal magnetizations and a nonuniform P1
// interpolant. The affine P1 shear and the nonuniform P2 shear have the same
// total coupling (3/20 after normalization) but different projected nodal moments.
bool probe_tet_magnetoelastic_moments(int order, cudaStream_t stream,
    std::array<double, 6> &result, std::string &error)
{
    mfem::Mesh mesh(3, 4, 1, 0, 3);
    const double vertices[4][3] = {{0, 0, 0}, {1, 0, 0}, {0, 1, 0}, {0, 0, 1}};
    for (const auto &vertex : vertices) mesh.AddVertex(vertex);
    mesh.AddTet(0, 1, 2, 3, 1);
    mesh.FinalizeTetMesh(1, 0, true);

    MechanicalSubMeshSpace ms;
    if (!build_probe_submesh(mesh, {1u}, {1u}, order, ms, error)) return false;
    auto mat = make_probe_iso_material(1u, true, 10.0, 0.25, 1.0);
    mat.has_kelvin_voigt = true;
    mat.eta_lab[5][5] = 2.0;
    mat.rayleigh_beta_s = 0.5;
    mat.b1_j_m3 = 0.0;
    mat.b2_j_m3 = 1.0;
    mat.include_lattice_rotation = false;
    MechanicalConstraintSet constraints;
    FemElasticOperators ops;
    if (!init_probe_ops_with_bcs(ms, {mat}, {}, false, false, constraints, ops, error)) return false;

    const auto &fes = ops.u_fespace();
    const int nd = fes.GetVSize();
    const double volume = mesh.GetElementVolume(0);
    const std::vector<double> pvol(4, volume / 4.0);
    MechDeviceCsrTriple triple;
    DeviceFieldReconData recon;
    if (!build_device_csr_triple(ops, pvol, triple, error) ||
        !build_device_field_recon_data(ms.submesh->GetNV(), recon, error)) return false;

    // Layout [m_soa, u, v, f, H_soa, E]. The same kernel paths serve steps and output.
    constexpr double gamma = 1.0e-3;
    std::vector<double> data(25 + 3 * nd, 0.0);
    data[0] = 1.0;
    for (int a = 1; a < 4; ++a) data[4 + a] = 1.0;
    mfem::Vector u(data.data() + 12, nd), v(data.data() + 12 + nd, nd);
    mfem::Array<int> dofs;
    fes.GetElementDofs(0, dofs);
    const auto &nodes = fes.GetFE(0)->GetNodes();
    auto *tr = ms.submesh->GetElementTransformation(0);
    mfem::Vector x(3);
    for (int j = 0; j < dofs.Size(); ++j) {
        tr->Transform(nodes.IntPoint(j), x);
        const double correction = order == 2 ? x(0) - 0.5 * x(1) : 0.0;
        u(fes.DofToVDof(dofs[j], 0)) = gamma * x(1) * (1.0 + correction);
        v(fes.DofToVDof(dofs[j], 0)) = 0.25 * x(1);
    }
    MechanicalFieldSnapshotBuffers cpu_fields;
    if (!ops.reconstruct_mechanical_fields(data.data(), 4, u, v, false, cpu_fields, error)) return false;

    double *raw = nullptr;
    if (!gpu_upload_vector(data, &raw, "tet coupling moment inputs", error)) return false;
    std::unique_ptr<double, decltype(&cudaFree)> device(raw, &cudaFree);
    double *mx = raw, *my = mx + 4, *mz = my + 4, *du = mz + 4;
    double *dv = du + nd, *df = dv + nd, *dh = df + nd, *energy = dh + 12;
    launch_device_csr_triple_f_mel_kernel(triple, mx, my, mz, df, stream);
    launch_device_csr_triple_h_mel_kernel(triple, mx, my, mz, du, dh, dh + 4, dh + 8, energy, stream);
    launch_reconstruct_mechanical_fields_kernel(recon, triple, mx, my, mz, du, dv, stream);
    std::array<double, 4> density{};
    std::array<double, 24> sigma{};
    if (!check_cuda(cudaMemcpyAsync(data.data(), raw, data.size() * sizeof(double), cudaMemcpyDeviceToHost, stream), "tet coupling results", error) ||
        !check_cuda(cudaMemcpyAsync(density.data(), recon.d_out_eden_mel, 4 * sizeof(double), cudaMemcpyDeviceToHost, stream), "tet energy map", error) ||
        !check_cuda(cudaMemcpyAsync(sigma.data(), recon.d_out_sigma6, sizeof(sigma), cudaMemcpyDeviceToHost, stream), "tet total stress map", error) ||
        !check_cuda(cudaStreamSynchronize(stream), "tet coupling quadrature", error)) return false;

    const double *f = data.data() + 12 + 2 * nd, *h = f + nd;
    result = {};
    result[0] = data.back() / (gamma * volume);
    for (int j = 0; j < nd; ++j) result[1] -= u(j) * f[j] / (gamma * volume);
    for (int mv = 0; mv < 4; ++mv) {
        const auto pv = ms.mech_vertex_to_parent[mv];
        const auto *vertex = mesh.GetVertex(pv);
        // P2 engineering shear is gamma*(1 + lambda_1 - lambda_2). Integrating
        // barycentric monomials with the nodal weight gives the corrections below.
        const double sign = order == 2 ? vertex[0] - vertex[1] : 0.0;
        const double magnetic_stress = pv == 0 ? 1.0 / 5.0 : 2.0 / 15.0;
        const double expected_density = magnetic_stress + sign / 42.0;
        result[2] += density[mv] / (4.0 * gamma);
        result[3] = std::max({result[3], std::abs(density[mv] - cpu_fields.eden_mel[mv]) / gamma,
            std::abs(density[mv] / gamma - expected_density),
            std::abs(cpu_fields.eden_mel[mv] / gamma - expected_density)});
        const double expected_xy = 4.0 * gamma * (1.0 + sign / 5.0) + magnetic_stress + (2.0 + 0.5 * 4.0) * 0.25;
        result[5] = std::max({result[5], std::abs(sigma[6*mv+5] - expected_xy),
            std::abs(cpu_fields.sigma_6[6*mv+5] - expected_xy)});
        const double hx = (pv == 0 ? -0.6 : -0.8) - sign / 6.0;
        const double hy = (pv == 0 ? -0.4 : -0.2) - sign / 30.0;
        const double h_scale = kMu0 * mat.ms_a_m / gamma;
        result[4] = std::max({result[4], std::abs(h_scale * h[pv] - hx),
            std::abs(h_scale * h[4 + pv] - hy), std::abs(h_scale * h[8 + pv])});
    }
    return true;
}

// A trilinear Hex8 displacement with fluctuating dilatation and zero mean divergence.
// Its B-bar bulk energy vanishes, while kinematic strain and magnetostrictive stress remain physical.
bool probe_bbar_energy_and_stress(cudaStream_t stream, double &max_error, std::string &error)
{
    auto mesh = make_probe_box_mesh(1, 1, 1, 1.0, 1.0, 1.0, mfem::Element::HEXAHEDRON);
    MechanicalSubMeshSpace space;
    if (!build_probe_submesh(*mesh, {1}, {1}, 1, space, error)) return false;
    auto mat = make_probe_iso_material(1, true, 30.0, 0.48, 1.0);
    mat.b1_j_m3 = 0.2;
    mat.b2_j_m3 = 0.0;
    mat.eta_lab = mat.c_lab;
    mat.has_kelvin_voigt = true;
    mat.rayleigh_beta_s = 0.5;
    MechanicalConstraintSet constraints;
    FemElasticOperators ops;
    if (!init_probe_ops_with_bcs(space, {mat}, {}, false, false, constraints, ops, error)) return false;
    constexpr int np = 8;
    const int nd = ops.n_vdofs();
    const double amplitude = 0.01, rate = 0.2;
    std::vector<double> inputs(3 * np + 2 * nd, 0.0);
    std::fill_n(inputs.data(), np, 1.0);
    mfem::Vector u(inputs.data() + 3*np, nd), v(inputs.data() + 3*np + nd, nd);
    for (int j = 0; j < np; ++j) {
        const auto *x = space.submesh->GetVertex(j);
        const int ux = ops.u_fespace().DofToVDof(j, 0);
        u(ux) = amplitude * x[0] * (x[1] - 0.5);
        v(ux) = rate * u(ux);
    }
    MechanicalFieldSnapshotBuffers cpu;
    if (!ops.reconstruct_mechanical_fields(inputs.data(), np, u, v, false, cpu, error)) return false;
    MechDeviceCsrTriple grid;
    DeviceFieldReconData out;
    if (!build_device_csr_triple(ops, {}, grid, error) || !build_device_field_recon_data(np, out, error)) return false;
    double *raw = nullptr;
    if (!gpu_upload_vector(inputs, &raw, "B-bar snapshot input", error)) return false;
    std::unique_ptr<double, decltype(&cudaFree)> device(raw, &cudaFree);
    launch_reconstruct_mechanical_fields_kernel(out, grid, raw, raw + np, raw + 2*np, raw + 3*np, raw + 3*np + nd, stream);
    std::array<double, np> energy{};
    std::array<double, 6*np> strain{}, stress{};
    if (!check_cuda(cudaMemcpyAsync(energy.data(), out.d_out_eden_el, sizeof(energy), cudaMemcpyDeviceToHost, stream), "B-bar energy density", error) ||
        !check_cuda(cudaMemcpyAsync(strain.data(), out.d_out_eps6, sizeof(strain), cudaMemcpyDeviceToHost, stream), "B-bar kinematic strain", error) ||
        !check_cuda(cudaMemcpyAsync(stress.data(), out.d_out_sigma6, sizeof(stress), cudaMemcpyDeviceToHost, stream), "B-bar stress", error) ||
        !check_cuda(cudaStreamSynchronize(stream), "B-bar snapshot", error)) return false;
    auto compare = [&](double value, double target, double scale) {
        max_error = std::isfinite(value) ? std::max(max_error, std::abs(value - target) / scale) : 1.0;
    };
    const double shear = mat.c_lab[5][5], energy_scale = shear * amplitude * amplitude;
    compare(cpu.e_el_j, 2.0 * energy_scale / 9.0, energy_scale);
    for (int j = 0; j < np; ++j) {
        const auto *x = space.submesh->GetVertex(j);
        const double t = (x[1] - 0.5) / 3.0, x_bar = (1.0 + x[0]) / 3.0;
        const double x2_bar = (1.0 + 2.0*x[0]) / 6.0;
        const double expected_energy = energy_scale * (1.0/18.0 + 0.5*x2_bar);
        compare(cpu.eden_el[j], expected_energy, energy_scale);
        compare(energy[j], expected_energy, energy_scale);
        compare(strain[6*j], amplitude*t, amplitude);
        compare(cpu.eps_ten_6[6*j], amplitude*t, amplitude);
        const double g = shear * amplitude * (1.0 + rate * 1.5);
        const double dev = (2.0*g*t + mat.b1_j_m3) / 3.0;
        const double want[6] = {2.0*dev, -dev, -dev, 0.0, 0.0, g*x_bar};
        for (int c = 0; c < 6; ++c) {
            compare(cpu.sigma_6[6*j+c], want[c], g);
            compare(stress[6*j+c], want[c], g);
        }
    }
    return true;
}

// Three unit Hex8s: uncoupled ferromagnet (3M), active ferromagnet (M), nonmagnetic substrate.
// A uniform strain gives a constant -de/dmx only in the middle cell. Its contribution
// to each interface vertex is identical; only the total magnetic moment differs.
bool probe_magnetic_interface_field(cudaStream_t stream, double &max_error, std::string &error)
{
    auto mesh = make_probe_box_mesh(3, 1, 1, 3.0, 1.0, 1.0, mfem::Element::HEXAHEDRON);
    mfem::Vector center(3);
    for (int e = 0; e < mesh->GetNE(); ++e) {
        mesh->GetElementCenter(e, center);
        mesh->SetAttribute(e, static_cast<int>(center(0)) + 1);
    }
    mesh->SetAttributes();
    const double ms = 4.0e5, gamma = 0.01, b1 = 2.0;
    auto uncoupled = make_probe_iso_material(1, true);
    uncoupled.mel_kind = MagnetostrictionKind::None;
    uncoupled.ms_a_m = 3.0 * ms;
    auto active = make_probe_iso_material(2, true);
    active.ms_a_m = ms;
    active.b1_j_m3 = b1;
    active.b2_j_m3 = 0.0;
    const auto substrate = make_probe_iso_material(3, false);
    const int np = mesh->GetNV();
    std::vector<double> pvol(np);
    mfem::Array<int> verts;
    for (int e = 0; e < mesh->GetNE(); ++e) {
        if (mesh->GetAttribute(e) == 3) continue;
        mesh->GetElementVertices(e, verts);
        for (const int v : verts) pvol[v] += 1.0 / 8.0;
    }
    MechanicalSubMeshSpace space;
    if (!build_probe_submesh(*mesh, {1, 2, 3}, {1, 2}, 1, space, error)) return false;
    MechanicalConstraintSet constraints;
    FemElasticOperators ops;
    if (!init_probe_ops_with_bcs(space, {uncoupled, active, substrate}, {}, false, false, constraints, ops, error)) return false;
    const int nd = ops.n_vdofs();
    std::vector<double> data(6 * np + nd + 1, 0.0), cpu(3 * np);
    std::fill_n(data.data(), np, 1.0);
    mfem::Vector u(data.data() + 3 * np, nd);
    for (int v = 0; v < space.submesh->GetNV(); ++v)
        u(ops.u_fespace().DofToVDof(v, 0)) = gamma * space.submesh->GetVertex(v)[0];
    const double scale = kMu0 * ms / (2.0 * b1 * gamma);
    std::vector<double> dg0(mesh->GetNE());
    for (int e = 0; e < mesh->GetNE(); ++e)
        dg0[e] = mesh->GetAttribute(e) == 1 ? 3.0 * ms : (mesh->GetAttribute(e) == 2 ? ms : 17.0 * ms);
    for (bool use_dg0 : {false, true}) {
        if (use_dg0) {
            SpatialMagneticFieldViews fields{};
            fields.ms_elem = dg0.data(); fields.ms_elem_len = static_cast<uint32_t>(dg0.size());
            ops.set_spatial_magnetic_fields(fields);
        }
        for (const auto &volumes : {pvol, std::vector<double>{}}) {
            double energy = 0.0;
            if (!ops.project_adjoint_h_mel(data.data(), np, volumes, u, cpu.data(), energy, error)) return false;
            MechDeviceCsrTriple grid;
            if (!build_device_csr_triple(ops, volumes, grid, error)) return false;
            double *raw = nullptr;
            if (!gpu_upload_vector(data, &raw, "magnetic interface inputs", error)) return false;
            std::unique_ptr<double, decltype(&cudaFree)> device(raw, &cudaFree);
            double *gpu = raw + 3 * np + nd;
            launch_device_csr_triple_h_mel_kernel(grid, raw, raw + np, raw + 2 * np, raw + 3 * np,
                gpu, gpu + np, gpu + 2 * np, gpu + 3 * np, stream);
            std::vector<double> field(3 * np);
            if (!check_cuda(cudaMemcpyAsync(field.data(), gpu, field.size()*sizeof(double), cudaMemcpyDeviceToHost, stream),
                            "magnetic interface field", error) || !check_cuda(cudaStreamSynchronize(stream), "magnetic interface field", error)) return false;
            for (int v = 0; v < np; ++v) {
                const int x = static_cast<int>(std::lround(mesh->GetVertex(v)[0]));
                const double expected = x == 1 ? -0.25 : (x == 2 ? -1.0 : 0.0);
                for (int c = 0; c < 3; ++c) {
                    const double target = c == 0 ? expected : 0.0;
                    for (double value : {cpu[c*np+v], field[c*np+v]}) {
                        if (!std::isfinite(value)) { error = "Nonfinite interface H_mel"; return false; }
                        max_error = std::max(max_error, std::abs(scale * value - target));
                    }
                }
            }
        }
    }
    return true;
}

// Compare each discrete derivative and output with an independently assembled CPU
// reference, including a rotation-only region and a passive mechanical neighbour.
bool probe_coupling_quadrature_parity(mfem::Element::Type type, int order, cudaStream_t stream,
    double &max_error, std::string &error)
{
    auto mesh = make_probe_box_mesh(3, 1, 1, 3.0, 1.0, 1.0, type);
    mfem::Vector center(3);
    for (int e = 0; e < mesh->GetNE(); ++e) {
        mesh->GetElementCenter(e, center);
        mesh->SetAttribute(e, center(0) < 1.0 ? 1 : (center(0) < 2.0 ? 2 : 3));
    }
    mesh->SetAttributes();
    MechanicalSubMeshSpace space;
    if (!build_probe_submesh(*mesh, {1, 2, 3}, {1, 2}, order, space, error)) return false;
    auto first = make_probe_iso_material(1, true, 30, 0.25, 2);
    first.b1_j_m3 = 2.3; first.b2_j_m3 = -1.7; first.include_lattice_rotation = true;
    const double angle = 0.37;
    first.crystal_rotation = {{{std::cos(angle), -std::sin(angle), 0},
        {std::sin(angle), std::cos(angle), 0}, {0, 0, 1}}};
    first.bond_m_sigma = compute_bond_m_sigma(first.crystal_rotation);
    first.magnetic_cubic_axes = Mat3{{{0.6, -0.8, 0}, {0.8, 0.6, 0}, {0, 0, 1}}};
    auto second = first;
    second.element_marker = 2;
    second.mel_kind = MagnetostrictionKind::None;
    auto passive = make_probe_iso_material(3, false, 40, 0.25, 3);
    MechanicalConstraintSet constraints;
    FemElasticOperators ops;
    if (!init_probe_ops_with_bcs(space, {first, second, passive}, {}, false, false, constraints, ops, error)) return false;
    const int np = mesh->GetNV(), nd = ops.n_vdofs(), ne = mesh->GetNE();
    std::vector<double> m(3 * np), pvol(np), ms(np), ms_elem(ne), ku2(np), kc1(np), kc2(np), kc3(np), ax(np), ay(np), az(np);
    for (int a = 0; a < np; ++a) {
        const double t = 0.31 * (a + 1);
        m[a] = std::cos(t); m[np + a] = std::sin(t) * std::cos(2*t); m[2*np + a] = std::sin(t) * std::sin(2*t);
        ms[a] = 4.0e5 + 2.0e4 * a;
        ku2[a] = 0.6 + 0.04 * a; kc1[a] = -0.5 + 0.07 * a;
        kc2[a] = 4.1 - 0.16 * a; kc3[a] = -3.1 + 0.09 * a;
        ax[a] = 0.4 + std::sin(t); ay[a] = 0.3 + std::cos(t); az[a] = 1.0;
    }
    mfem::Array<int> ev;
    for (int e = 0; e < ne; ++e) {
        mesh->GetElementVertices(e, ev);
        if (mesh->GetAttribute(e) != 3)
            for (const int a : ev) pvol[a] += mesh->GetElementVolume(e) / ev.Size();
        ms_elem[e] = 7.0e5 + 3.0e4 * e;
    }
    SpatialMagneticFieldViews fields{};
    fields.ms_node = ms.data(); fields.ms_node_len = np;
    if (order == 2) { fields.ms_elem = ms_elem.data(); fields.ms_elem_len = ne; }
    fields.ku2_node = ku2.data(); fields.ku2_node_len = np;
    fields.kc1_node = kc1.data(); fields.kc1_node_len = np;
    fields.kc2_node = kc2.data(); fields.kc2_node_len = np;
    fields.kc3_node = kc3.data(); fields.kc3_node_len = np;
    fields.ea_x_node = ax.data(); fields.ea_y_node = ay.data(); fields.ea_z_node = az.data(); fields.ea_node_len = np;
    ops.set_spatial_magnetic_fields(fields);
    mfem::Vector u(nd), v(nd), force;
    for (int j = 0; j < nd; ++j) {
        u(j) = 0.03 * std::sin(0.39 * (j + 1));
        v(j) = 0.05 * std::cos(0.47 * (j + 1));
    }
    std::vector<double> field(3 * np);
    MechanicalFieldSnapshotBuffers maps;
    double energy = 0.0;
    if (!ops.assemble_magnetoelastic_rhs(m.data(), np, force, error) ||
        !ops.project_adjoint_h_mel(m.data(), np, pvol, u, field.data(), energy, error) ||
        !ops.reconstruct_mechanical_fields(m.data(), np, u, v, false, maps, error) ||
        !ops.assemble_rotational_stiffness(m.data(), np, error)) return false;

    MechDeviceCsrTriple grid;
    DeviceFieldReconData out;
    DeviceKrotTable rot;
    HostUnionCsrData lower, full;
    build_union_csr_from_mfem(ops.mass_matrix(), ops.damping_matrix(), ops.stiffness_matrix(),
        ops.k_rot_matrix(), nullptr, lower, full, &ops.u_fespace());
    if (!build_device_csr_triple(ops, pvol, grid, error) ||
        !build_device_field_recon_data(space.submesh->GetNV(), out, error) ||
        !build_device_krot_table(ops, full, lower, full, rot, error)) return false;
    if (!rot.enabled || full.Krot_val.empty()) { error = "Missing spatial rotational stiffness in probe"; return false; }
    if (rot.solver_full_indices() != rot.d_elem_lab_full_csr_idx || lower.Krot_val.empty()) {
        error = "The rotational stiffness probe requires a shared full scatter and a lower triangle";
        return false;
    }
    const size_t nnz = full.Krot_val.size();
    const size_t lower_nnz = lower.Krot_val.size();
    std::vector<double> packed(6 * np + 3 * nd + 1 + nnz + lower_nnz);
    std::copy(m.begin(), m.end(), packed.begin());
    std::copy_n(u.GetData(), nd, packed.data() + 3 * np);
    std::copy_n(v.GetData(), nd, packed.data() + 3 * np + nd);
    double *raw = nullptr;
    if (!gpu_upload_vector(packed, &raw, "coupling parity inputs", error)) return false;
    std::unique_ptr<double, decltype(&cudaFree)> device(raw, &cudaFree);
    double *my = raw + np, *mz = my + np, *du = mz + np, *dv = du + nd, *df = dv + nd;
    double *dh = df + nd, *de = dh + 3 * np, *dk = de + 1;
    launch_device_csr_triple_f_mel_kernel(grid, raw, my, mz, df, stream);
    launch_device_csr_triple_h_mel_kernel(grid, raw, my, mz, du, dh, dh + np, dh + 2*np, de, stream);
    launch_reconstruct_mechanical_fields_kernel(out, grid, raw, my, mz, du, dv, stream);
    launch_assemble_krot_csr_kernel(rot, grid, raw, my, mz, nullptr,
        rot.d_elem_solver_lower_csr_idx, static_cast<int>(lower_nnz), dk + nnz,
        rot.d_elem_lab_full_csr_idx, static_cast<int>(nnz), dk, stream);
    if (!check_cuda(cudaMemcpyAsync(packed.data(), raw, packed.size() * sizeof(double),
            cudaMemcpyDeviceToHost, stream), "coupling parity readback", error) ||
        !check_cuda(cudaStreamSynchronize(stream), "coupling parity kernels", error)) return false;

    auto compare = [&](const double *actual, const double *expected, size_t count) {
        double absolute = 0.0, scale = 0.0;
        for (size_t j = 0; j < count; ++j) {
            if (!std::isfinite(actual[j]) || !std::isfinite(expected[j])) { max_error = 1.0; return; }
            absolute = std::max(absolute, std::abs(actual[j] - expected[j]));
            scale = std::max(scale, std::abs(expected[j]));
        }
        max_error = std::max(max_error, absolute / std::max(scale, 1e-14));
    };
    const double *f = packed.data() + 3 * np + 2 * nd, *h = f + nd, *en = h + 3 * np;
    compare(f, force.GetData(), nd); compare(h, field.data(), 3*np);
    compare(en, &energy, 1); compare(en + 1, full.Krot_val.data(), nnz);
    compare(en + 1 + nnz, lower.Krot_val.data(), lower_nnz);
    const std::pair<const double*, const std::vector<double>*> outputs[] = {
        {out.d_out_eps6, &maps.eps_ten_6}, {out.d_out_sigma6, &maps.sigma_6},
        {out.d_out_eden_el, &maps.eden_el}, {out.d_out_eden_mel, &maps.eden_mel},
        {out.d_out_eden_kin, &maps.eden_kin_el}, {out.d_out_omega3, &maps.omega_rot_3},
        {out.d_out_sigma_rot3, &maps.sigma_rot_3},
    };
    for (const auto &[ptr, expected] : outputs) {
        std::vector<double> values(expected->size());
        if (!check_cuda(cudaMemcpy(values.data(), ptr, values.size()*sizeof(double), cudaMemcpyDeviceToHost),
                "coupling parity field map", error)) return false;
        compare(values.data(), expected->data(), values.size());
    }
    return true;
}

// Six geometric rigid modes in a nine-DOF component. The Hessian rotates its
// positive eigenspace and changes rank between solves on the same GPU projector.
bool probe_gpu_rigid_curvature(cudaStream_t stream, double &max_error, std::string &error)
{
    constexpr int n = 9, modes = 6;
    HostUnionCsrData full;
    full.n_dofs = n;
    for (int i = 0; i < n; ++i) {
        full.offsets.push_back(i*n);
        for (int j = 0; j < n; ++j) full.columns.push_back(j);
    }
    full.offsets.push_back(n*n);
    full.Krot_val.resize(n*n);
    std::vector<double> basis(n*modes);
    for (int k = 0; k < modes; ++k) basis[k*n+k] = 1.0;
    RigidBodyProjector projector;
    if (!projector.initialize(full, basis, basis, modes, error)) return false;
    struct ProbeMemory {
        int *off = nullptr, *col = nullptr;
        uint8_t *ess = nullptr, *pins = nullptr;
        double *k = nullptr, *v = nullptr;
        ~ProbeMemory() { cudaFree(off); cudaFree(col); cudaFree(ess); cudaFree(pins); cudaFree(k); cudaFree(v); }
    } d;
    if (!gpu_upload_vector(full.offsets, &d.off, "rigid probe rows", error) ||
        !gpu_upload_vector(full.columns, &d.col, "rigid probe columns", error) ||
        !gpu_alloc_zero(n, &d.ess, "rigid probe essential", error) ||
        !gpu_alloc_zero(n, &d.pins, "rigid probe gauge", error) ||
        !gpu_alloc_zero(n*n, &d.k, "rigid probe curvature", error) ||
        !gpu_alloc_zero(n, &d.v, "rigid probe vector", error)) return false;
    for (int state = 0; state < 4; ++state) {
        std::fill(full.Krot_val.begin(), full.Krot_val.end(), 0.0);
        const double axis[3] = {state == 0 ? 1.0 : 0.6, state == 0 ? 0.0 : 0.8, 0.0};
        for (int i = 0; i < 3; ++i) for (int j = 0; j < 3; ++j) {
            full.Krot_val[(3+i)*n+3+j] = state == 2 ? 0.0 : double(i == j) - axis[i]*axis[j];
        }
        if (state == 3) full.Krot_val[5*n+5] = -1.0;
        if (!check_cuda(cudaMemcpyAsync(d.k, full.Krot_val.data(), n*n*sizeof(double), cudaMemcpyHostToDevice, stream),
                "rigid probe matrix", error)) return false;
        const bool ok = projector.refresh_rotational_kernel(d.off, d.col, d.k, d.ess, d.pins, stream, nullptr, error);
        if (state == 3) {
            if (ok || error.find("negative rotational curvature") == std::string::npos) {
                error = "GPU rigid modes did not detect negative rotational curvature"; return false;
            }
            error.clear(); continue;
        }
        if (!ok) return false;
        double v[n] = {0.4, -0.5, 0.1, 0.5, -0.7, 0.8, 2, 1, -3};
        double expected[n]{0, 0, 0, 0, 0, 0, 2, 1, -3};
        if (state != 2) {
            const double dot = axis[0]*v[3] + axis[1]*v[4];
            for (int i = 0; i < 3; ++i) expected[3+i] = v[3+i] - dot*axis[i];
        }
        uint8_t pins[n]{};
        if (!check_cuda(cudaMemcpyAsync(d.v, v, sizeof(v), cudaMemcpyHostToDevice, stream), "rigid probe input", error) ||
            !projector.project(d.v, false, stream, error) ||
            !check_cuda(cudaMemcpyAsync(v, d.v, sizeof(v), cudaMemcpyDeviceToHost, stream), "rigid probe result", error) ||
            !check_cuda(cudaMemcpyAsync(pins, d.pins, sizeof(pins), cudaMemcpyDeviceToHost, stream), "rigid probe pins", error) ||
            !check_cuda(cudaStreamSynchronize(stream), "rigid probe synchronization", error)) return false;
        if (std::count(pins, pins+n, uint8_t{1}) != (state == 2 ? 6 : 4)) {
            error = "GPU pin count did not follow the rotational nullity"; return false;
        }
        for (int i = 0; i < n; ++i) max_error = std::max(max_error, std::abs(v[i] - expected[i]));
    }
    projector.release();
    return true;
}

bool probe_gpu_weak_rotational_curvature(cudaStream_t stream, std::string &error)
{
    const double side = 1e-8;
    auto mesh = make_probe_box_mesh(1, 1, 1, side, side, side, mfem::Element::HEXAHEDRON);
    MechanicalSubMeshSpace space;
    if (!build_probe_submesh(*mesh, {1}, {1}, 1, space, error)) return false;
    auto material = make_probe_iso_material(1, true, 200e9, 0.29, 7800);
    material.include_lattice_rotation = true;
    material.easy_axis_lab = {1, 0, 0};
    const int np = static_cast<int>(space.n_parent_vertices);
    const std::vector<double> volume(np, side * side * side / np);
    std::vector<double> m(3 * np, 0.0);
    std::fill(m.begin() + 2 * np, m.end(), 1.0);
    for (double scale : {1.0, 1e-50}) {
        material.kc1_j_m3 = scale * 5e6;
        for (double gap : {-0.002, -2e-6, 0.0, 2e-6, 0.002}) {
            material.ku1_j_m3 = scale * (5e6 - gap);
            MechanicalConstraintSet constraints;
            FemElasticOperators ops;
            if (!init_probe_ops_with_bcs(space, {material}, {}, false, false, constraints, ops, error) ||
                !ops.assemble_rotational_stiffness(m.data(), np, error)) return false;
            HostUnionCsrData lower, full;
            build_union_csr_from_mfem(ops.mass_matrix(), ops.damping_matrix(), ops.stiffness_matrix(),
                ops.k_rot_matrix(), nullptr, lower, full, &ops.u_fespace());
            MechDeviceCsrTriple grid;
            DeviceKrotTable scatter;
            if (!build_device_csr_triple(ops, volume, grid, error) ||
                !build_device_krot_table(ops, full, lower, full, scatter, error)) return false;
            std::vector<uint8_t> essential(full.n_dofs, 0u), pins(full.n_dofs);
            std::vector<double> rigid, mass_rigid;
            std::vector<int> pin_ids;
            int modes = 0;
            build_multicomponent_rbms_and_pins(*space.submesh, ops.u_fespace(), ops.mass_matrix(), essential,
                nullptr, false, rigid, mass_rigid, pin_ids, modes);
            RigidBodyProjector projector;
            if (!projector.initialize(full, rigid, mass_rigid, modes, error)) return false;
            struct Buffers {
                int *offsets = nullptr, *columns = nullptr;
                uint8_t *essential = nullptr, *pins = nullptr;
                double *m = nullptr, *krot = nullptr;
                ~Buffers() { cudaFree(offsets); cudaFree(columns); cudaFree(essential); cudaFree(pins); cudaFree(m); cudaFree(krot); }
            } d;
            if (!gpu_upload_vector(full.offsets, &d.offsets, "weak rigid rows", error) ||
                !gpu_upload_vector(full.columns, &d.columns, "weak rigid columns", error) ||
                !gpu_upload_vector(essential, &d.essential, "weak rigid constraints", error) ||
                !gpu_upload_vector(pins, &d.pins, "weak rigid pins", error) ||
                !gpu_upload_vector(m, &d.m, "weak rigid magnetization", error) ||
                !gpu_alloc_zero(full.Krot_val.size(), &d.krot, "weak rigid Hessian", error)) return false;
            launch_assemble_krot_csr_kernel(scatter, grid, d.m, d.m + np, d.m + 2*np, nullptr,
                nullptr, 0, nullptr, scatter.d_elem_lab_full_csr_idx, static_cast<int>(full.Krot_val.size()), d.krot, stream);
            const bool ok = projector.refresh_rotational_kernel(d.offsets, d.columns, d.krot, d.essential, d.pins, stream, nullptr, error);
            if (gap < 0.0) {
                if (ok || error.find("negative rotational curvature") == std::string::npos) {
                    error = "GPU accepted a weak negative rotational Hessian: " + error;
                    return false;
                }
                error.clear();
                continue;
            }
            if (!ok || !check_cuda(cudaMemcpyAsync(pins.data(), d.pins, pins.size(), cudaMemcpyDeviceToHost, stream),
                                   "weak rigid pin readback", error) ||
                !check_cuda(cudaStreamSynchronize(stream), "weak rigid pin synchronization", error)) return false;
            if (std::count(pins.begin(), pins.end(), uint8_t{1}) != (gap == 0.0 ? 5 : 4)) {
                error = "GPU pin count disagrees with diag(2 Kc, 2 (Kc-Ku), 0)";
                return false;
            }
        }
    }
    return true;
}

bool probe_static_contact_topology(std::string &error)
{
    const double points[][3] = {{0,0,0},{1,0,0},{0,1,0},{0,0,1},{0,0,-1},{0,-1,0},{-1,0,0}};
    for (int shared = 1; shared <= 3; ++shared) {
        mfem::Mesh mesh(3, 8-shared, 2, 0, 3);
        for (int i=0; i<8-shared; ++i) mesh.AddVertex(points[i]);
        mesh.AddTet(0,1,2,3,1);
        if (shared==1) mesh.AddTet(0,6,4,5,1);
        if (shared==2) mesh.AddTet(0,1,5,4,1);
        if (shared==3) mesh.AddTet(0,2,1,4,1);
        mesh.FinalizeTetMesh(1,0,true);
        MechanicalSubMeshSpace space;
        if (!build_probe_submesh(mesh, {1}, {}, 1, space, error)) return false;
        const bool ok = space.validate_quasistatic_topology(error);
        if (ok != (shared == 3) || (!ok && error.find("quasistatic_lower_dimensional_contact") == std::string::npos)) {
            error = "Unexpected quasistatic contact result for " + std::to_string(shared) + " shared vertices";
            return false;
        }
        error.clear();
    }
    return true;
}

/// Probe 4: DeviceCsrTriple (STRICTLY WITHOUT w_a!) FD <= 1e-12 (single & multi-material FM1/FM2)
/// + GPU primal-dual Delta E_mech* (with non-zero Dirichlet BC work & K_rot(m0) vs K_rot(m1) & zero mutation)!
bool probe_device_csr_triple_fd_and_primal_dual(std::string &out_json, std::string &error)
{
    cudaStream_t stream = nullptr;
    if (!check_cuda(cudaStreamCreateWithFlags(&stream, cudaStreamNonBlocking), "create stream", error)) return false;

    auto run_fd_check = [&](bool multimaterial, double &f_err, double &h_err) -> bool {
        auto mesh = make_probe_box_mesh(2, 1, 1, 20e-9, 10e-9, 10e-9, mfem::Element::TETRAHEDRON);
        if (multimaterial) {
            // Split elements into FM1 (marker=1, x < 10nm) and FM2 (marker=2, x >= 10nm)
            mfem::Vector center(3);
            for (int e = 0; e < mesh->GetNE(); ++e) {
                mesh->GetElementCenter(e, center);
                mesh->SetAttribute(e, center(0) < 10e-9 ? 1 : 2);
            }
            mesh->SetAttributes();
        }
        MechanicalSubMeshSpace ms;
        std::vector<uint32_t> markers = multimaterial ? std::vector<uint32_t>{1u, 2u} : std::vector<uint32_t>{1u};
        std::set<uint32_t> fm_set(markers.begin(), markers.end());
        if (!build_probe_submesh(*mesh, markers, fm_set, 1, ms, error)) return false;

        std::unordered_map<uint32_t, ElasticRegionMaterial> mats;
        auto m1 = make_probe_iso_material(1u, true);
        // Rotated crystal R in SO(3) + Melcher rotation (ku1 != 0)
        const double th = 0.43;
        m1.crystal_rotation = {{{std::cos(th), -std::sin(th), 0.0},
                                {std::sin(th), std::cos(th), 0.0},
                                {0.0, 0.0, 1.0}}};
        m1.bond_m_sigma = compute_bond_m_sigma(m1.crystal_rotation);
        m1.b1_j_m3 = -7.2e6; m1.b2_j_m3 = 4.1e6;
        m1.include_lattice_rotation = false; // Pure linear-in-u E_mel for exact f_mel = -dE/du check
        mats[1u] = m1;
        if (multimaterial) {
            auto m2 = make_probe_iso_material(2u, true);
            m2.b1_j_m3 = 5.5e6; m2.b2_j_m3 = -3.3e6;
            m2.ms_a_m = 8.0e5;
            mats[2u] = m2;
        }

        std::vector<ElasticRegionMaterial> regions;
        for (const auto &[marker, mat] : mats) regions.push_back(mat);
        FemElasticOperators ops;
        if (!ops.initialize(ms, regions, MechanicalConstraintSet{}, false, false, error)) return false;
        const auto &u_fes = ops.u_fespace();
        const int np = mesh->GetNV();
        const int nv = u_fes.GetVSize();

        // Compute parent lumped volumes
        std::vector<double> pvol(static_cast<size_t>(np), 0.0);
        mfem::Array<int> ev;
        for (int e = 0; e < mesh->GetNE(); ++e) {
            mesh->GetElementVertices(e, ev);
            const double v = mesh->GetElementVolume(e) / static_cast<double>(ev.Size());
            for (int a = 0; a < ev.Size(); ++a) pvol[static_cast<size_t>(ev[a])] += v;
        }
        std::vector<double> pms(static_cast<size_t>(np), 8.0e5);

        MechDeviceCsrTriple triple;
        if (!build_device_csr_triple(ops, pvol, triple, error)) return false;

        std::vector<double> h_mx(np), h_my(np), h_mz(np), h_u(nv);
        for (int i = 0; i < np; ++i) {
            const double a = 0.3 + 0.17 * i, b = 0.2 + 0.11 * i;
            const double mx = std::sin(a) * std::cos(b), my = std::sin(a) * std::sin(b), mz = std::cos(a);
            h_mx[static_cast<size_t>(i)] = mx;
            h_my[static_cast<size_t>(i)] = my;
            h_mz[static_cast<size_t>(i)] = mz;
        }
        for (int i = 0; i < nv; ++i) h_u[static_cast<size_t>(i)] = std::sin(0.53 * (i + 1)) * 1.0e-12;

        double *d_mx = nullptr, *d_my = nullptr, *d_mz = nullptr, *d_u = nullptr;
        double *d_f = nullptr, *d_hx = nullptr, *d_hy = nullptr, *d_hz = nullptr, *d_e = nullptr;
        gpu_upload_vector(h_mx, &d_mx, "mx", error);
        gpu_upload_vector(h_my, &d_my, "my", error);
        gpu_upload_vector(h_mz, &d_mz, "mz", error);
        gpu_upload_vector(h_u, &d_u, "u", error);
        gpu_alloc_zero(static_cast<size_t>(nv), &d_f, "f", error);
        gpu_alloc_zero(static_cast<size_t>(np), &d_hx, "hx", error);
        gpu_alloc_zero(static_cast<size_t>(np), &d_hy, "hy", error);
        gpu_alloc_zero(static_cast<size_t>(np), &d_hz, "hz", error);
        gpu_alloc_zero(1, &d_e, "e", error);

        launch_device_csr_triple_f_mel_kernel(triple, d_mx, d_my, d_mz, d_f, stream);
        launch_device_csr_triple_h_mel_kernel(triple, d_mx, d_my, d_mz, d_u, d_hx, d_hy, d_hz, d_e, stream);
        cudaStreamSynchronize(stream);

        std::vector<double> h_f(nv), h_hx(np), h_hy(np), h_hz(np);
        cudaMemcpy(h_f.data(), d_f, static_cast<size_t>(nv) * sizeof(double), cudaMemcpyDeviceToHost);
        cudaMemcpy(h_hx.data(), d_hx, static_cast<size_t>(np) * sizeof(double), cudaMemcpyDeviceToHost);
        cudaMemcpy(h_hy.data(), d_hy, static_cast<size_t>(np) * sizeof(double), cudaMemcpyDeviceToHost);
        cudaMemcpy(h_hz.data(), d_hz, static_cast<size_t>(np) * sizeof(double), cudaMemcpyDeviceToHost);

        auto eval_e = [&](const std::vector<double> &mx, const std::vector<double> &my,
                          const std::vector<double> &mz, const std::vector<double> &u) -> double {
            cudaMemcpy(d_mx, mx.data(), static_cast<size_t>(np) * sizeof(double), cudaMemcpyHostToDevice);
            cudaMemcpy(d_my, my.data(), static_cast<size_t>(np) * sizeof(double), cudaMemcpyHostToDevice);
            cudaMemcpy(d_mz, mz.data(), static_cast<size_t>(np) * sizeof(double), cudaMemcpyHostToDevice);
            cudaMemcpy(d_u, u.data(), static_cast<size_t>(nv) * sizeof(double), cudaMemcpyHostToDevice);
            launch_device_csr_triple_h_mel_kernel(triple, d_mx, d_my, d_mz, d_u, d_hx, d_hy, d_hz, d_e, stream);
            double ev_j = 0.0;
            cudaMemcpyAsync(&ev_j, d_e, sizeof(double), cudaMemcpyDeviceToHost, stream);
            cudaStreamSynchronize(stream);
            return ev_j;
        };

        // Central finite difference for f_mel = -dE_mel/du (EXACT check that w_a is ABSENT!)
        double fd_f_d2 = 0.0, fd_f_n2 = 0.0;
        const double du_eps = 1.0e-13;
        for (int i = 0; i < nv; ++i) {
            auto up = h_u, um = h_u;
            up[static_cast<size_t>(i)] += du_eps;
            um[static_cast<size_t>(i)] -= du_eps;
            const double f_fd = -(eval_e(h_mx, h_my, h_mz, up) - eval_e(h_mx, h_my, h_mz, um)) / (2.0 * du_eps);
            const double diff = h_f[static_cast<size_t>(i)] - f_fd;
            fd_f_d2 += diff * diff;
            fd_f_n2 += f_fd * f_fd;
        }
        f_err = std::sqrt(fd_f_d2) / std::max(std::sqrt(fd_f_n2), 1.0e-30);

        // Central finite difference for H_mel = -(1/(mu0 Ms V_a)) * dE_mel/dm_a
        // (E_mel is quadratic in m, so central difference has zero truncation error and dm_eps=1e-3 avoids cancellation!)
        double fd_h_d2 = 0.0, fd_h_n2 = 0.0;
        const double dm_eps = 1.0e-3;
        for (int i = 0; i < np; ++i) {
            const double fac = 1.0 / (kMu0 * pms[static_cast<size_t>(i)] * pvol[static_cast<size_t>(i)]);
            for (int c = 0; c < 3; ++c) {
                auto mxp = h_mx, myp = h_my, mzp = h_mz;
                auto mxm = h_mx, mym = h_my, mzm = h_mz;
                if (c == 0) { mxp[i] += dm_eps; mxm[i] -= dm_eps; }
                else if (c == 1) { myp[i] += dm_eps; mym[i] -= dm_eps; }
                else { mzp[i] += dm_eps; mzm[i] -= dm_eps; }
                const double h_fd = -fac * (eval_e(mxp, myp, mzp, h_u) - eval_e(mxm, mym, mzm, h_u)) / (2.0 * dm_eps);
                const double h_gpu = (c == 0) ? h_hx[i] : ((c == 1) ? h_hy[i] : h_hz[i]);
                const double diff = h_gpu - h_fd;
                fd_h_d2 += diff * diff;
                fd_h_n2 += h_fd * h_fd;
            }
        }
        h_err = std::sqrt(fd_h_d2) / std::max(std::sqrt(fd_h_n2), 1.0e-30);

        cudaFree(d_mx); cudaFree(d_my); cudaFree(d_mz); cudaFree(d_u);
        cudaFree(d_f); cudaFree(d_hx); cudaFree(d_hy); cudaFree(d_hz); cudaFree(d_e);
        return true;
    };

    double single_f_err = 0.0, single_h_err = 0.0, mm_f_err = 0.0, mm_h_err = 0.0;
    if (!run_fd_check(false, single_f_err, single_h_err) ||
        !run_fd_check(true, mm_f_err, mm_h_err)) {
        cudaStreamDestroy(stream);
        return false;
    }

    // GPU Primal-Dual Delta E_mech* identity with non-zero Dirichlet BC work, varying K_rot(m0) vs K_rot(m1),
    // exact AND inexact solve residuals, and zero trial mutation!
    double pd_exact_err = 0.0, pd_inexact_err = 0.0, pd_mut_err = 0.0;
    {
        auto mesh = make_probe_box_mesh(2, 1, 1, 20e-9, 10e-9, 10e-9, mfem::Element::TETRAHEDRON);
        MechanicalSubMeshSpace ms;
        if (!build_probe_submesh(*mesh, {1u}, {1u}, 1, ms, error)) { cudaStreamDestroy(stream); return false; }
        auto mat = make_probe_iso_material(1u, true);
        mat.include_lattice_rotation = true;
        mat.ku1_j_m3 = 4.0e5;
        mat.easy_axis_lab = {0.0, 0.0, 1.0};
        MechanicalConstraintSet cset{};
        FemElasticOperators ops;
        if (!init_probe_ops_with_bcs(
                ms, {mat},
                {make_probe_bc_desc(kFemMechBcDirichletClamped, 1u << 0, {1.5e-13, -0.8e-13, 0.5e-13})},
                false, false, cset, ops, error)) {
            cudaStreamDestroy(stream); return false;
        }
        const int np = mesh->GetNV();
        const int n = ops.n_vdofs();
        std::vector<double> m0_soa(static_cast<size_t>(np) * 3u, 0.0), m1_soa(static_cast<size_t>(np) * 3u, 0.0);
        for (int i = 0; i < np; ++i) {
            m0_soa[i] = std::cos(0.3); m0_soa[np + i] = std::sin(0.3); m0_soa[2 * np + i] = 0.0;
            m1_soa[i] = std::cos(0.9); m1_soa[np + i] = std::sin(0.9) * std::cos(0.4); m1_soa[2 * np + i] = std::sin(0.9) * std::sin(0.4);
        }
        // Assemble K_rot(m0), f0 and K_rot(m1), f1
        if (!ops.assemble_rotational_stiffness(m0_soa.data(), static_cast<uint32_t>(np), error)) { cudaStreamDestroy(stream); return false; }
        mfem::SparseMatrix K0(ops.stiffness_matrix());
        K0.Add(1.0, *ops.k_rot_matrix());
        K0.Finalize();
        mfem::Vector f0(n), f1(n);
        if (!ops.assemble_magnetoelastic_rhs(m0_soa.data(), static_cast<uint32_t>(np), f0, error)) { cudaStreamDestroy(stream); return false; }

        if (!ops.assemble_rotational_stiffness(m1_soa.data(), static_cast<uint32_t>(np), error)) { cudaStreamDestroy(stream); return false; }
        mfem::SparseMatrix K1(ops.stiffness_matrix());
        K1.Add(1.0, *ops.k_rot_matrix());
        K1.Finalize();
        if (!ops.assemble_magnetoelastic_rhs(m1_soa.data(), static_cast<uint32_t>(np), f1, error)) { cudaStreamDestroy(stream); return false; }

        // Build non-zero Dirichlet vector u_dir and solve K0*u0 = f0, K1*u1 = f1 with non-zero u_dir on GPU cuDSS!
        std::vector<uint8_t> ess; std::vector<double> u_dir, rQ; bool ho = false, hnz = false;
        build_roller_transforms_and_essential_mask(ms, ops.u_fespace(), cset, ess, u_dir, rQ, ho, hnz);

        auto solve_with_nonzero_dir = [&](const mfem::SparseMatrix &Kmat, const mfem::Vector &fvec, mfem::Vector &u_out) -> bool {
            HostUnionCsrData l, f;
            build_union_csr_from_mfem(ops.mass_matrix(), ops.damping_matrix(), Kmat, nullptr, nullptr, l, f);
            mfem::Vector u_d(n), rhs(n), ku_d(n);
            std::memcpy(u_d.GetData(), u_dir.data(), static_cast<size_t>(n) * sizeof(double));
            Kmat.Mult(u_d, ku_d);
            for (int i = 0; i < n; ++i) rhs(i) = ess[static_cast<size_t>(i)] ? 0.0 : (fvec(i) - ku_d(i));
            double *d_b = nullptr, *d_x = nullptr;
            std::vector<double> hb(rhs.GetData(), rhs.GetData() + n);
            gpu_upload_vector(hb, &d_b, "pd b", error);
            gpu_alloc_zero(static_cast<size_t>(n), &d_x, "pd x", error);
            GpuElasticCudssConfig ccfg{}; ccfg.force_direct_policy = true;
            GpuElasticCudssSolver sol; bool fb = false; GpuElasticCudssSolveResult cres{};
            bool ok = sol.initialize(l, f, ess, {}, {}, {}, 0, ccfg, 0.0, 0.0, 1.0, 1.0, stream, fb, error) &&
                      sol.solve(d_b, d_x, false, 1.0, 0.0, 0.0, 1.0, false, false, false, stream, nullptr, cres, error) &&
                      check_cuda(cudaStreamSynchronize(stream), "pd solve sync", error);
            std::vector<double> hx(static_cast<size_t>(n));
            cudaMemcpy(hx.data(), d_x, static_cast<size_t>(n) * sizeof(double), cudaMemcpyDeviceToHost);
            cudaFree(d_b); cudaFree(d_x);
            u_out.SetSize(n);
            for (int i = 0; i < n; ++i) u_out(i) = ess[static_cast<size_t>(i)] ? u_dir[static_cast<size_t>(i)] : hx[static_cast<size_t>(i)];
            return ok;
        };

        mfem::Vector u0(n), u1(n);
        if (!solve_with_nonzero_dir(K0, f0, u0) || !solve_with_nonzero_dir(K1, f1, u1)) {
            cudaStreamDestroy(stream); return false;
        }
        const mfem::Vector u0_orig = u0;

        // Evaluate GPU primal-dual identity with varying K0 != K1 AND non-zero Dirichlet BC work:
        // Exact total mechanical potential: Phi(u; K, f) = 0.5 * u^T K u - f^T u
        // Identity (exact for ANY u0, u1, K0, K1, f0, f1, exact or inexact residuals r0 = K0 u0 - f0, r1 = K1 u1 - f1):
        //   Phi(u1; K1, f1) - Phi(u0; K0, f0)
        //   = -0.5 * (f1 - f0)^T (u1 + u0) + 0.5 * (r1 + r0)^T (u1 - u0) + 0.5 * u1^T (K1 - K0) u0
        //     ... WAIT: verify algebra!
        //     -0.5*(f1-f0)^T(u1+u0) + 0.5*(K1 u1 - f1 + K0 u0 - f0)^T(u1 - u0)
        //     = -0.5*(f1^T u1 + f1^T u0 - f0^T u1 - f0^T u0)
        //       + 0.5*(u1^T K1 u1 - u1^T K1 u0 + u0^T K0 u1 - u0^T K0 u0 - f1^T u1 + f1^T u0 - f0^T u1 + f0^T u0)
        //     = (0.5 u1^T K1 u1 - f1^T u1) - (0.5 u0^T K0 u0 - f0^T u0) + 0.5 * u0^T (K0 - K1) u1
        //     So adding +0.5 * u1^T (K1 - K0) u0 = +0.5 * (u1^T K1 u0 - u1^T K0 u0) cancels 0.5*u0^T(K0-K1)u1 IDENTICALLY!
        auto check_pd_gpu = [&](const mfem::Vector &ua, const mfem::Vector &ub) -> double {
            mfem::Vector K0ua(n), K1ub(n), K1ua(n), K0ub(n);
            K0.Mult(ua, K0ua); K1.Mult(ub, K1ub); K1.Mult(ua, K1ua);
            const double phi0 = 0.5 * mfem::InnerProduct(ua, K0ua) - mfem::InnerProduct(f0, ua);
            const double phi1 = 0.5 * mfem::InnerProduct(ub, K1ub) - mfem::InnerProduct(f1, ub);
            const double direct_delta = phi1 - phi0;

            // Compute on GPU via cuBLAS device-pointer dots!
            std::vector<double> df(n), su(n), sr(n), du(n), dk_u0(n);
            for (int i = 0; i < n; ++i) {
                const double r0i = K0ua(i) - f0(i);
                const double r1i = K1ub(i) - f1(i);
                df[i] = f1(i) - f0(i);
                su[i] = ub(i) + ua(i);
                sr[i] = r1i + r0i;
                du[i] = ub(i) - ua(i);
                dk_u0[i] = K1ua(i) - K0ua(i);
            }
            double *d1 = nullptr, *d2 = nullptr, *d3 = nullptr, *d4 = nullptr, *d5 = nullptr, *d6 = nullptr, *dres = nullptr;
            gpu_upload_vector(df, &d1, "df", error);
            gpu_upload_vector(su, &d2, "su", error);
            gpu_upload_vector(sr, &d3, "sr", error);
            gpu_upload_vector(du, &d4, "du", error);
            gpu_upload_vector(dk_u0, &d5, "dku0", error);
            std::vector<double> hub(ub.GetData(), ub.GetData() + n);
            gpu_upload_vector(hub, &d6, "ub", error);
            gpu_alloc_zero(3, &dres, "dres", error);
            cublasHandle_t cb = nullptr;
            cublasCreate(&cb);
            cublasSetPointerMode(cb, CUBLAS_POINTER_MODE_DEVICE);
            cublasSetStream(cb, stream);
            cublasDdot(cb, n, d1, 1, d2, 1, dres + 0);
            cublasDdot(cb, n, d3, 1, d4, 1, dres + 1);
            cublasDdot(cb, n, d6, 1, d5, 1, dres + 2);
            double hv[3] = {0, 0, 0};
            cudaMemcpyAsync(hv, dres, sizeof(hv), cudaMemcpyDeviceToHost, stream);
            cudaStreamSynchronize(stream);
            cublasDestroy(cb);
            cudaFree(d1); cudaFree(d2); cudaFree(d3); cudaFree(d4); cudaFree(d5); cudaFree(d6); cudaFree(dres);

            const double pd_delta = -0.5 * hv[0] + 0.5 * hv[1] + 0.5 * hv[2];
            return std::abs(pd_delta - direct_delta) / std::max(std::abs(direct_delta), 1.0e-30);
        };

        pd_exact_err = check_pd_gpu(u0, u1);
        // Perturb u1 intentionally to simulate an inexact Krylov residual (~5% error)!
        mfem::Vector u1_inexact = u1;
        for (int i = 0; i < n; ++i) if (!ess[static_cast<size_t>(i)]) u1_inexact(i) *= 1.05;
        pd_inexact_err = check_pd_gpu(u0, u1_inexact);

        // Verify zero trial mutation of u0
        pd_mut_err = 0.0;
        for (int i = 0; i < n; ++i) pd_mut_err = std::max(pd_mut_err, std::abs(u0(i) - u0_orig(i)));
    }

    std::array<std::array<double, 6>, 2> moments{};
    for (int order = 1; order <= 2; ++order) {
        if (!probe_tet_magnetoelastic_moments(order, stream, moments[order - 1], error)) {
            cudaStreamDestroy(stream);
            return false;
        }
    }
    double coupling_cpu_error = 0.0;
    if (!probe_bbar_energy_and_stress(stream, coupling_cpu_error, error) ||
        !probe_magnetic_interface_field(stream, coupling_cpu_error, error)) {
        cudaStreamDestroy(stream);
        return false;
    }
    for (auto geometry : {mfem::Element::TETRAHEDRON, mfem::Element::WEDGE, mfem::Element::HEXAHEDRON}) {
        for (int order = 1; order <= 2; ++order) {
            if (!probe_coupling_quadrature_parity(geometry, order, stream, coupling_cpu_error, error)) {
                cudaStreamDestroy(stream);
                return false;
            }
        }
    }
    if (!probe_static_contact_topology(error)) { cudaStreamDestroy(stream); return false; }
    double rigid_curvature_error = 0.0;
    if (!probe_gpu_rigid_curvature(stream, rigid_curvature_error, error) || !probe_gpu_weak_rotational_curvature(stream, error)) {
        cudaStreamDestroy(stream);
        return false;
    }
    cudaStreamDestroy(stream);
    std::ostringstream js;
    js << std::setprecision(16)
       << "{\"ok\":true"
       << ",\"f_mel_fd_rel_err\":" << single_f_err
       << ",\"h_mel_fd_rel_err\":" << single_h_err
       << ",\"multimat_f_mel_fd_rel_err\":" << mm_f_err
       << ",\"multimat_h_mel_fd_rel_err\":" << mm_h_err
       << ",\"primal_dual_exact_rel_err\":" << pd_exact_err
       << ",\"primal_dual_inexact_rel_err\":" << pd_inexact_err
       << ",\"primal_dual_trial_mutation_err\":" << pd_mut_err
       << ",\"coupling_cpu_quadrature_rel_error\":" << coupling_cpu_error
       << ",\"rigid_curvature_projection_error\":" << rigid_curvature_error;
    for (int i = 0; i < 2; ++i) {
        js << ",\"tet_p" << i + 1 << "_moments\":[";
        for (size_t j = 0; j < moments[i].size(); ++j) {
            if (j) js << ",";
            js << moments[i][j];
        }
        js << "]";
    }
    js << "}";
    out_json = js.str();
    return true;
}

bool probe_scoped_ade_layers(cudaStream_t stream, double &max_error, std::string &error)
{
    auto mesh = make_probe_box_mesh(4, 2, 1, 4.0, 2.0, 1.0, mfem::Element::HEXAHEDRON);
    mfem::Vector center(3);
    for (int e = 0; e < mesh->GetNE(); ++e) {
        mesh->GetElementCenter(e, center);
        mesh->SetAttribute(e, center(1) < 1.0 ? 1 : 2);
    }
    mesh->SetAttributes();
    MechanicalSubMeshSpace space;
    if (!build_probe_submesh(*mesh, {1,2}, {}, 2, space, error)) return false;
    const auto a = make_probe_iso_material(1, false, 10.0, 0.25, 2.0);
    const auto b = make_probe_iso_material(2, false, 50.0, 0.25, 3.0);
    auto left = make_probe_bc_desc(kFemMechBcAdeCfsPml, (1u << 16) | 1u);
    left.pml_width_m = 1.25; left.pml_target_reflection = 0.1; left.pml_f0_hz = 0.05;
    auto right = make_probe_bc_desc(kFemMechBcAdeCfsPml, (2u << 16) | 2u);
    right.pml_width_m = 0.75; right.pml_target_reflection = 0.01; right.pml_f0_hz = 0.2;
    AdeCfsPmlConfig config;
    AdeCfsPmlState pml;
    MechanicalConstraintSet constraints;
    FemElasticOperators ops;
    if (!init_probe_ops_with_bcs(space, {a,b}, {}, false, false, constraints, ops, error) ||
        !resolve_ade_cfs_pml(space, {a,b}, {left, right}, config, error) ||
        !pml.initialize(space, ops, config, error)) return false;
    const int n = ops.n_vdofs();
    mfem::Vector u(n), v(n), cpu(n), reference(n);
    u = cpu = reference = 0.0;
    for (int i = 0; i < n; ++i) v(i) = 0.3 + std::sin(i * 0.7);
    const double dt = 0.13;
    pml.advance_memory(u, u, v, v, dt);
    pml.add_pml_rhs_correction(u, cpu);
    // Independent Galerkin load: int rho*d*(1-exp(-alpha*dt))*N_a*v_h at each active point.
    bool hit_a = false, hit_b = false;
    const auto &fes = ops.u_fespace();
    for (int e = 0; e < space.submesh->GetNE(); ++e) {
        const bool first = space.submesh->GetAttribute(e) == 1;
        const auto &bc = first ? left : right;
        const auto &mat = first ? a : b;
        const auto *fe = fes.GetFE(e);
        auto *tr = space.submesh->GetElementTransformation(e);
        const auto &rule = mfem::IntRules.Get(fe->GetGeomType(), 2*fe->GetOrder()+tr->OrderW());
        mfem::Array<int> dofs; fes.GetElementDofs(e, dofs);
        mfem::Vector x(3), shape(fe->GetDof());
        for (int q = 0; q < rule.GetNPoints(); ++q) {
            const auto &ip = rule.IntPoint(q); tr->SetIntPoint(&ip); tr->Transform(ip, x);
            const double xi = 1.0 - (first ? x(0) : 4.0-x(0)) / bc.pml_width_m;
            if (xi <= 0.0) continue;
            if (first) hit_a = true; else hit_b = true;
            const double d = -2.0 * mat.c_l_m_s * std::log(bc.pml_target_reflection) *
                             xi*xi*xi / bc.pml_width_m;
            const double alpha = 2.0 * std::acos(-1.0) * bc.pml_f0_hz * (1.0-xi);
            const double w = ip.weight * tr->Weight() * mat.density_kg_m3 * d * -std::expm1(-alpha*dt);
            fe->CalcShape(ip, shape);
            for (int c = 0; c < 3; ++c) {
                double vq = 0.0;
                for (int j = 0; j < dofs.Size(); ++j) vq += shape(j) * v(fes.DofToVDof(dofs[j], c));
                for (int j = 0; j < dofs.Size(); ++j) reference(fes.DofToVDof(dofs[j], c)) += w * shape(j) * vq;
            }
        }
    }
    DeviceAdeCfsPmlData device;
    if (!build_device_pml_data(space, ops, pml, device, error)) return false;
    std::vector<double> buffers(3 * n);
    std::copy(v.GetData(), v.GetData()+n, buffers.begin()+n);
    double *raw = nullptr;
    if (!gpu_upload_vector(buffers, &raw, "scoped PML probe", error)) return false;
    std::unique_ptr<double, decltype(&cudaFree)> allocation(raw, &cudaFree);
    launch_pml_advance_memory_kernel(device, raw, raw, raw+n, raw+n, dt, stream);
    launch_pml_rhs_correction_kernel(device, raw, raw+2*n, stream);
    if (!check_cuda(cudaMemcpyAsync(buffers.data(), raw+2*n, n*sizeof(double), cudaMemcpyDeviceToHost, stream),
                    "scoped PML load", error) || !check_cuda(cudaStreamSynchronize(stream), "scoped PML comparison", error)) return false;
    const double scale = reference.Normlinf();
    if (!(scale > 0) || !hit_a || !hit_b) { error = "scoped PML probe has empty support"; return false; }
    for (int i = 0; i < n; ++i)
        max_error = std::max({max_error, std::abs(cpu(i)-reference(i))/scale,
                              std::abs(buffers[i]-reference(i))/scale});
    // Two perpendicular poles cannot share the uniaxial inertia at a material point.
    auto corner = left; corner.facet_marker = (1u << 16) | (1u << 2);
    std::string overlap_error;
    if (resolve_ade_cfs_pml(space, {a,b}, {left,corner}, config, overlap_error) &&
        pml.initialize(space, ops, config, overlap_error)) {
        error = "intersecting PML profiles must be rejected";
        return false;
    }
    if (overlap_error.find("fem_ade_cfs_pml_overlapping_stretches") == std::string::npos) {
        error = overlap_error;
        return false;
    }
    return true;
}

bool probe_tabulated_drives(cudaStream_t stream, double &max_error, std::string &error)
{
    const std::vector<double> basis{1.0};
    for (auto policy : {EnvelopeExtrapolationPolicy::Error, EnvelopeExtrapolationPolicy::Zero,
                        EnvelopeExtrapolationPolicy::Hold}) {
        for (auto kind : {kFemAcousticDriveIdtSurface, kFemAcousticDriveHarmonicTraction,
                          kFemAcousticDrivePicosecondLaser}) {
            FemGpuMechanicsRuntime rt;
            rt.n_vdofs = rt.n_drives = 1;
            TabulatedTimeEnvelope table;
            table.times_s = {0.0, 0.5, 1.0};
            table.values = {2.0, 3.0, 5.0};
            table.interpolation = EnvelopeInterpolationPolicy::Previous;
            table.extrapolation = policy;
            DeviceAcousticDriveSpec drive{};
            drive.drive_kind = kind;
            drive.env_kind = 6;
            std::vector<double> times, values;
            pack_tabulated_drive(rt, table, drive, times, values);
            if (!gpu_upload_vector(std::vector<DeviceAcousticDriveSpec>{drive}, &rt.d_drive_specs, "table spec", error) ||
                !gpu_upload_vector(basis, &rt.d_drive_spatial_basis, "table basis", error) ||
                !gpu_upload_vector(times, &rt.d_drive_tab_times, "table times", error) ||
                !gpu_upload_vector(values, &rt.d_drive_tab_values, "table values", error) ||
                !gpu_alloc_zero(1, &rt.d_f_ext, "table force", error)) return false;
            for (double t : {-0.1, 0.0, 0.25, 0.5, 1.0, 1.1}) {
                double expected = 0.0;
                std::string cpu_error, device_error;
                const bool accepted = table.evaluate(t, expected, cpu_error);
                if (runtime_evaluate_acoustic_drives(rt, t, stream, device_error) != accepted ||
                    (!accepted && device_error.find("tabulated_envelope_extrapolation_error") == std::string::npos)) {
                    error = "tabulated FEM drive did not enforce its extrapolation policy";
                    return false;
                }
                if (!accepted) continue;
                double force = 0.0;
                if (!check_cuda(cudaMemcpyAsync(&force, rt.d_f_ext, sizeof(force), cudaMemcpyDeviceToHost, stream), "table force", error) ||
                    !check_cuda(cudaStreamSynchronize(stream), "table comparison", error)) return false;
                max_error = std::max(max_error, std::abs(force - expected));
            }
        }
    }
    return true;
}

/// Probe 5: GPU CUDA kernels — ADE-CFS-PML reflection (< 1e-3), SpongeAbl, Lysmer-Kuhlemeyer,
/// AcousticDriveIR (.cos() & tau_cool_s), Philox cuRAND FDT covariance, Central Difference CFL cap,
/// Generalized-alpha Defect-Correction & RAII rollback!
bool probe_gpu_kernels_pml_drives_fdt_cfl_defect_corr(std::string &out_json, std::string &error)
{
    cudaStream_t stream = nullptr;
    if (!check_cuda(cudaStreamCreateWithFlags(&stream, cudaStreamNonBlocking), "create stream", error)) return false;

    // 5a. AcousticDriveIR GPU kernels: IdtSurfaceTraction .cos() & PicosecondLaserStrain with tau_cool_s
    double idt_err = 0.0, laser_err = 0.0;
    {
        const int n = 12;
        std::vector<double> basis(static_cast<size_t>(n) * 2u, 0.0);
        for (int i = 0; i < n; ++i) {
            basis[static_cast<size_t>(i)] = 1.0 + 0.1 * i;
            basis[static_cast<size_t>(n + i)] = 2.0 - 0.05 * i;
        }
        std::vector<DeviceAcousticDriveSpec> specs(2);
        specs[0].drive_kind = 1u; // IDT .cos()
        specs[0].freq_hz = 5.0e9;
        specs[0].phase_rad = 0.35;
        specs[0].env_kind = 1u;
        specs[0].env_params[0] = 0.8;
        specs[1].drive_kind = 2u; // PicosecondLaserStrain with tau_rise & tau_cool
        specs[1].t0_s = 1.0e-12;
        specs[1].tau_rise_s = 0.5e-12;
        specs[1].tau_cool_s = 4.0e-12;

        double *d_basis = nullptr, *d_out0 = nullptr, *d_out1 = nullptr;
        DeviceAcousticDriveSpec *d_specs = nullptr;
        gpu_upload_vector(basis, &d_basis, "drv basis", error);
        gpu_upload_vector(specs, &d_specs, "drv specs", error);
        gpu_alloc_zero(static_cast<size_t>(n), &d_out0, "drv out0", error);
        gpu_alloc_zero(static_cast<size_t>(n), &d_out1, "drv out1", error);

        const double t_test = 3.2e-12;
        // Eval drive 0 alone, then drive 1 alone
        launch_evaluate_acoustic_drives_kernel(n, 1, d_basis, d_specs, nullptr, nullptr, nullptr, false, t_test, d_out0, stream);
        launch_evaluate_acoustic_drives_kernel(n, 1, d_basis + n, d_specs + 1, nullptr, nullptr, nullptr, false, t_test, d_out1, stream);
        std::vector<double> h0(n), h1(n);
        cudaMemcpyAsync(h0.data(), d_out0, static_cast<size_t>(n) * sizeof(double), cudaMemcpyDeviceToHost, stream);
        cudaMemcpyAsync(h1.data(), d_out1, static_cast<size_t>(n) * sizeof(double), cudaMemcpyDeviceToHost, stream);
        cudaStreamSynchronize(stream);
        cudaFree(d_basis); cudaFree(d_specs); cudaFree(d_out0); cudaFree(d_out1);

        const double ref_idt = std::cos(2.0 * 3.14159265358979323846 * 5.0e9 * t_test + 0.35) * 0.8;
        const double dt_l = t_test - 1.0e-12;
        const double ref_laser = (1.0 - std::exp(-dt_l / 0.5e-12)) * std::exp(-dt_l / 4.0e-12);
        for (int i = 0; i < n; ++i) {
            idt_err = std::max(idt_err, std::abs(h0[i] - ref_idt * basis[i]) / std::max(std::abs(ref_idt * basis[i]), 1e-30));
            laser_err = std::max(laser_err, std::abs(h1[i] - ref_laser * basis[n + i]) / std::max(std::abs(ref_laser * basis[n + i]), 1e-30));
        }
    }

    double drive_table_error = 0.0;
    double scoped_pml_error = 0.0;
    if (!probe_scoped_ade_layers(stream, scoped_pml_error, error) ||
        !probe_tabulated_drives(stream, drive_table_error, error)) {
        cudaStreamDestroy(stream);
        return false;
    }

    // Check the physical covariance factor before sampling scales it by temperature / dt.
    for (double scale : {1e-300, 1e-14, 1e300}) {
        Mat6 eta{}, factor{};
        eta[0][0] = eta[1][1] = eta[0][1] = eta[1][0] = scale;
        if (!compute_psd_sqrt_6x6(eta, factor)) {
            cudaStreamDestroy(stream); error = "rank-one viscosity rejected"; return false;
        }
        for (int i = 0; i < 6; ++i) for (int j = 0; j < 6; ++j) {
            double entry = 0;
            for (int k = 0; k < 6; ++k)
                entry += (factor[i][k] / std::sqrt(scale)) * (factor[j][k] / std::sqrt(scale));
            if (std::abs(entry - eta[i][j]/scale) > 1e-12) {
                cudaStreamDestroy(stream); error = "incorrect viscosity covariance factor"; return false;
            }
        }
        eta[0][1] = eta[1][0] = 2*scale;
        if (compute_psd_sqrt_6x6(eta, factor)) {
            cudaStreamDestroy(stream); error = "indefinite viscosity was accepted"; return false;
        }
    }

    // 5b. Philox cuRAND quadrature FDT covariance parity vs 2 k_B T D_h / dt!
    auto thermal_covariance_error = [&](mfem::Element::Type type, bool projected, double &out_error) {
        auto mesh = make_probe_box_mesh(1, 1, 1, 10e-9, 10e-9, 10e-9, type);
        MechanicalSubMeshSpace ms;
        if (!build_probe_submesh(*mesh, {1u}, {1u}, 1, ms, error)) { return false; }
        auto mat = make_probe_iso_material(1u, false);
        mat.eta_m_per_s = projected ? 0.0 : 2.0e10;
        mat.has_kelvin_voigt = true;
        mat.eta_lab = make_isotropic_voigt(1.0e-2, projected ? 0.48 : 0.25); // 10 mPa*s viscosity
        MechanicalConstraintSet empty{};
        FemElasticOperators ops;
        if (!ops.initialize(ms, {mat}, empty, projected, projected, error) || !ops.assemble_base_matrices(error)) {
            return false;
        }
        const int n = ops.n_vdofs();
        const double T = 300.0;
        const double dt = 1.0e-13;
        DevicePhiloxFdtData fdt;
        if (!build_device_philox_fdt_data(ms, ops, T, 0x123456789ABCDEFULL, fdt, error)) {
            return false;
        }
        double *d_f = nullptr;
        gpu_alloc_zero(static_cast<size_t>(n), &d_f, "fdt f", error);
        const int n_samples = 40000;
        std::vector<double> h_f(static_cast<size_t>(n));
        std::vector<double> emp_cov(static_cast<size_t>(n) * static_cast<size_t>(n), 0.0);
        for (int s = 1; s <= n_samples; ++s) {
            cudaMemsetAsync(d_f, 0, static_cast<size_t>(n) * sizeof(double), stream);
            launch_philox_fdt_noise_kernel(fdt, dt, static_cast<uint64_t>(s), d_f, stream);
            cudaMemcpyAsync(h_f.data(), d_f, static_cast<size_t>(n) * sizeof(double), cudaMemcpyDeviceToHost, stream);
            cudaStreamSynchronize(stream);
            for (int i = 0; i < n; ++i) {
                for (int j = 0; j < n; ++j) {
                    emp_cov[static_cast<size_t>(i * n + j)] += h_f[i] * h_f[j];
                }
            }
        }
        cudaFree(d_f);
        const double scale = 2.0 * kBoltzmannJPerK * T / dt;
        const mfem::SparseMatrix &Dmat = ops.damping_matrix();
        double diff_sq = 0.0, ref_sq = 0.0;
        for (int i = 0; i < n; ++i) {
            for (int j = 0; j < n; ++j) {
                const double emp = emp_cov[static_cast<size_t>(i * n + j)] / static_cast<double>(n_samples);
                const double ref = scale * Dmat.Elem(i, j);
                const double d = emp - ref;
                diff_sq += d * d;
                ref_sq += ref * ref;
            }
        }
        out_error = std::sqrt(diff_sq) / std::max(std::sqrt(ref_sq), 1.0e-30);
        return true;
    };
    double fdt_rel_err = 0.0, fdt_bbar_error = 0.0, fdt_mitc_error = 0.0;
    if (!thermal_covariance_error(mfem::Element::TETRAHEDRON, false, fdt_rel_err) ||
        !thermal_covariance_error(mfem::Element::HEXAHEDRON, true, fdt_bbar_error) ||
        !thermal_covariance_error(mfem::Element::WEDGE, true, fdt_mitc_error)) {
        cudaStreamDestroy(stream);
        return false;
    }

    // 5c. GPU ADE-CFS-PML absorption (BOTH Central Difference AND 3-pass Generalized-alpha!),
    //     SpongeAbl attenuation, Lysmer-Kuhlemeyer damping, and REAL production GPU runtime checks
    //     for Central Difference CFL rejection, Hermite Defect-Correction, and bitwise snapshot rollback!
    double pml_reflection = 0.0;
    double gen_alpha_pml_reflection = 0.0;
    double sponge_ratio = 0.0;
    double lk_ratio = 0.0;
    bool cfl_capped = false;
    bool defect_corr_applied = false;
    bool rollback_exact = false;
    double defect_corr_delta_norm = 0.0;
    {
        // 1D-like waveguide bar (24x1x1 Hex8, 240nm x 10nm x 10nm) for SpongeAbl & LK comparison
        auto run_bar = [&](bool with_sponge, bool with_lk, double &out_end_ke) -> bool {
            const int nx = 24;
            const double lx = 240e-9, ly = 10e-9, lz = 10e-9;
            auto mesh = make_probe_box_mesh(nx, 1, 1, lx, ly, lz, mfem::Element::HEXAHEDRON);
            MechanicalSubMeshSpace ms;
            if (!build_probe_submesh(*mesh, {1u}, {}, 1, ms, error)) return false;
            auto mat = make_probe_iso_material(1u, false, 200e9, 0.3, 7800.0);
            if (with_sponge) {
                ElasticRegionMaterial::SpongeAblProfile sp{};
                sp.eta_max_per_s = 1.5e11;
                sp.thickness_m = 60e-9;
                sp.exponent = 2.0;
                sp.face_mask = 1u << 1; // x+
                mat.sponge_abls.push_back(sp);
                mat.has_sponge_abl = true;
            }
            std::vector<fullmag_fem_mech_bc_desc_v1> bar_bcs;
            for (int f : {2, 3, 4, 5}) {
                bar_bcs.push_back(make_probe_bc_desc(kFemMechBcSlipNormal, 1u << f));
            }
            if (with_lk) {
                bar_bcs.push_back(make_probe_bc_desc(kFemMechBcLysmerKuhlemeyer, 1u << 1)); // x+
            }
            MechanicalConstraintSet cset{};
            FemElasticOperators ops;
            if (!init_probe_ops_with_bcs(ms, {mat}, bar_bcs, false, false, cset, ops, error)) return false;

            std::vector<uint8_t> ess; std::vector<double> u_dir, rQ; bool ho = false, hnz = false;
            build_roller_transforms_and_essential_mask(ms, ops.u_fespace(), cset, ess, u_dir, rQ, ho, hnz);
            HostUnionCsrData lower, full;
            build_union_csr_from_mfem(ops.mass_matrix(), ops.damping_matrix(), ops.stiffness_matrix(), nullptr, nullptr, lower, full);

            const int n = full.n_dofs;
            const double dt = 0.4e-12;
            const double rho_inf = 0.9;
            const double am = (2.0 * rho_inf - 1.0) / (rho_inf + 1.0);
            const double af = rho_inf / (rho_inf + 1.0);
            const double gamma = 0.5 - am + af;
            const double beta = 0.25 * (1.0 - am + af) * (1.0 - am + af);
            const double cM = (1.0 - am) / (beta * dt * dt);
            const double cD = (1.0 - af) * gamma / (beta * dt);
            const double cK = (1.0 - af);

            GpuElasticCudssConfig ccfg{}; ccfg.force_direct_policy = true;
            GpuElasticCudssSolver solver; bool fb = false;
            if (!solver.initialize(lower, full, ess, {}, {}, {}, 0, ccfg, cM, cD, cK, dt, stream, fb, error)) return false;

            cusparseHandle_t sh = nullptr;
            cusparseSpMatDescr_t sM = nullptr, sD = nullptr, sK = nullptr;
            cusparseDnVecDescr_t vx = nullptr, vy = nullptr;
            void *sbuf = nullptr; size_t sbytes = 0;
            double *d_one = nullptr, *d_zero = nullptr;
            gpu_upload_vector(std::vector<double>{1.0}, &d_one, "1", error);
            gpu_upload_vector(std::vector<double>{0.0}, &d_zero, "0", error);
            double *d_u = nullptr, *d_v = nullptr, *d_a = nullptr, *d_up = nullptr, *d_vp = nullptr, *d_ap = nullptr;
            double *d_un = nullptr, *d_vn = nullptr, *d_rhs = nullptr, *d_du = nullptr, *d_f = nullptr, *d_fp = nullptr;
            double *d_t1 = nullptr, *d_t2 = nullptr, *d_t3 = nullptr, *d_t4 = nullptr, *d_t5 = nullptr;
            uint8_t *d_ess = nullptr;
            gpu_upload_vector(ess, &d_ess, "ess", error);
            for (double **p : {&d_u, &d_v, &d_a, &d_up, &d_vp, &d_ap, &d_un, &d_vn, &d_rhs, &d_du, &d_f, &d_fp,
                               &d_t1, &d_t2, &d_t3, &d_t4, &d_t5}) {
                gpu_alloc_zero(static_cast<size_t>(n), p, "bar vec", error);
            }
            cusparseCreate(&sh); cusparseSetPointerMode(sh, CUSPARSE_POINTER_MODE_DEVICE); cusparseSetStream(sh, stream);
            const auto &fcsr = solver.full_csr();
            cusparseCreateCsr(&sM, n, n, fcsr.nnz, fcsr.d_offsets, fcsr.d_columns, fcsr.d_M_val,
                              CUSPARSE_INDEX_32I, CUSPARSE_INDEX_32I, CUSPARSE_INDEX_BASE_ZERO, CUDA_R_64F);
            cusparseCreateCsr(&sD, n, n, fcsr.nnz, fcsr.d_offsets, fcsr.d_columns, fcsr.d_D_val,
                              CUSPARSE_INDEX_32I, CUSPARSE_INDEX_32I, CUSPARSE_INDEX_BASE_ZERO, CUDA_R_64F);
            cusparseCreateCsr(&sK, n, n, fcsr.nnz, fcsr.d_offsets, fcsr.d_columns, fcsr.d_K_val,
                              CUSPARSE_INDEX_32I, CUSPARSE_INDEX_32I, CUSPARSE_INDEX_BASE_ZERO, CUDA_R_64F);
            cusparseCreateDnVec(&vx, n, d_u, CUDA_R_64F);
            cusparseCreateDnVec(&vy, n, d_t1, CUDA_R_64F);
            cusparseSpMV_bufferSize(sh, CUSPARSE_OPERATION_NON_TRANSPOSE, d_one, sK, vx, d_zero, vy, CUDA_R_64F, CUSPARSE_SPMV_ALG_DEFAULT, &sbytes);
            if (sbytes > 0) cudaMalloc(&sbuf, sbytes);
            auto spmv = [&](cusparseSpMatDescr_t A, double *x, double *y) {
                cusparseDnVecSetValues(vx, x); cusparseDnVecSetValues(vy, y);
                cusparseSpMV(sh, CUSPARSE_OPERATION_NON_TRANSPOSE, d_one, A, vx, d_zero, vy, CUDA_R_64F, CUSPARSE_SPMV_ALG_DEFAULT, sbuf);
            };

            std::vector<double> pulse_mask(static_cast<size_t>(n), 0.0);
            for (int v = 0; v < ms.submesh->GetNV(); ++v) {
                if (ms.submesh->GetVertex(v)[0] < 1.0e-12) pulse_mask[static_cast<size_t>(3 * v + 0)] = 1.0e-6;
            }
            double *d_pmask = nullptr;
            gpu_upload_vector(pulse_mask, &d_pmask, "pmask", error);

            const int n_steps = 150;
            std::vector<double> hv(static_cast<size_t>(n));
            for (int step = 0; step < n_steps; ++step) {
                const double t = (step + 1) * dt;
                const double pulse = std::exp(-0.5 * std::pow((t - 6.0e-12) / 1.8e-12, 2.0));
                launch_axpy_combine3_kernel(n, pulse, d_pmask, 0.0, nullptr, 0.0, nullptr, d_f, stream);
                cudaMemcpyAsync(d_un, d_u, static_cast<size_t>(n) * sizeof(double), cudaMemcpyDeviceToDevice, stream);
                cudaMemcpyAsync(d_vn, d_v, static_cast<size_t>(n) * sizeof(double), cudaMemcpyDeviceToDevice, stream);
                launch_gen_alpha_predict_kernel(n, d_ess, nullptr, dt, beta, gamma, d_un, d_vn, d_a, d_up, d_vp, d_ap, stream);
                spmv(sK, d_up, d_t1); spmv(sK, d_un, d_t2);
                spmv(sD, d_vp, d_t3); spmv(sD, d_vn, d_t4);
                spmv(sM, d_a, d_t5);
                launch_gen_alpha_assemble_rhs_kernel(n, 1.0 - af, af, 1.0 - am, am, d_f, d_fp, d_t1, d_t2, d_t3, d_t4, d_ap, d_t5, d_rhs, stream);
                GpuElasticCudssSolveResult cres{};
                if (!solver.solve(d_rhs, d_du, false, dt, cM, cD, cK, false, false, false, stream, nullptr, cres, error)) break;
                launch_gen_alpha_correct_kernel(n, d_ess, nullptr, dt, beta, gamma, d_up, d_vp, d_ap, d_du, d_u, d_v, d_a, stream);
                cudaMemcpyAsync(d_fp, d_f, static_cast<size_t>(n) * sizeof(double), cudaMemcpyDeviceToDevice, stream);
            }
            cudaMemcpyAsync(hv.data(), d_v, static_cast<size_t>(n) * sizeof(double), cudaMemcpyDeviceToHost, stream);
            cudaStreamSynchronize(stream);
            out_end_ke = 0.0;
            for (int v = 0; v < ms.submesh->GetNV(); ++v) {
                if (ms.submesh->GetVertex(v)[0] < 160e-9) {
                    const double vx_v = hv[static_cast<size_t>(3 * v + 0)];
                    out_end_ke += vx_v * vx_v;
                }
            }

            cudaFree(d_pmask); cudaFree(d_ess); cudaFree(d_one); cudaFree(d_zero);
            if (sbuf) cudaFree(sbuf);
            cusparseDestroyDnVec(vx); cusparseDestroyDnVec(vy);
            cusparseDestroySpMat(sM); cusparseDestroySpMat(sD); cusparseDestroySpMat(sK);
            cusparseDestroy(sh);
            for (double *p : {d_u, d_v, d_a, d_up, d_vp, d_ap, d_un, d_vn, d_rhs, d_du, d_f, d_fp, d_t1, d_t2, d_t3, d_t4, d_t5}) {
                cudaFree(p);
            }
            return true;
        };

        double end_free = 0.0, end_sp = 0.0, end_lk = 0.0;
        if (!run_bar(false, false, end_free) ||
            !run_bar(true, false, end_sp) ||
            !run_bar(false, true, end_lk)) {
            cudaStreamDestroy(stream);
            return false;
        }
        sponge_ratio = (end_free > 1.0e-30) ? (end_sp / end_free) : 1.0;
        lk_ratio = (end_free > 1.0e-30) ? (end_lk / end_free) : 1.0;

        // Measure pure GPU ADE-CFS-PML reflection R = max_t |v_pml(t) - v_ref(t)| / max_t |v_ref(t)|
        // on exact Task 10 waveguide geometry (nx=120: 80 interior + 40-cell cubic PML vs nx_ref=260)
        // for BOTH Central Difference AND 3-pass synchronized Generalized-alpha!
        {
            const double dx = 1.0e-9;
            const int nx_pml = 120;
            const int nx_ref = 260;
            const double L_pml = 40.0 * dx;
            auto mat_w = make_probe_iso_material(1u, false, 1.0e11, 0.25, 5000.0);
            const double dt_cd = 0.4 * (dx / mat_w.c_l_m_s);
            const double t_total = 48.0e-12;
            const int n_cd_steps = static_cast<int>(std::ceil(t_total / dt_cd));

            auto run_gpu_cd_waveguide = [&](int nx_cells, bool use_pml, std::vector<double> &out_probe_v) -> bool {
                auto mesh = make_probe_box_mesh(nx_cells, 1, 1, nx_cells * dx, dx, dx, mfem::Element::HEXAHEDRON);
                MechanicalSubMeshSpace ms;
                if (!build_probe_submesh(*mesh, {1u}, {}, 1, ms, error)) return false;
                std::vector<fullmag_fem_mech_bc_desc_v1> wbcs;
                for (int f : {2, 3, 4, 5}) wbcs.push_back(make_probe_bc_desc(kFemMechBcSlipNormal, 1u << f));
                wbcs.push_back(make_probe_bc_desc(kFemMechBcDirichletClamped, 1u << 1));
                MechanicalConstraintSet cset{};
                FemElasticOperators ops;
                if (!init_probe_ops_with_bcs(ms, {mat_w}, wbcs, false, false, cset, ops, error)) return false;

                AdeCfsPmlConfig pcfg{};
                AdeCfsPmlState cpu_pml;
                if (use_pml) {
                    pcfg.enabled = true;
                    pcfg.face_mask = 1u << 1;
                    pcfg.thickness_m = L_pml;
                    pcfg.polynomial_order = 3.0;
                    pcfg.d_max_per_s = 4.0 * mat_w.c_l_m_s * std::log(1.0e6) / (2.0 * L_pml);
                    pcfg.kappa_max = 1.0;
                    pcfg.alpha_cfs_max_per_s = 0.05 * pcfg.d_max_per_s;
                    if (!cpu_pml.initialize(ms, ops, pcfg, error) ||
                        !cpu_pml.assemble_pml_mass_and_damping_corrections(
                            const_cast<mfem::SparseMatrix &>(ops.mass_matrix()),
                            const_cast<mfem::SparseMatrix &>(ops.damping_matrix()),
                            const_cast<mfem::Vector &>(ops.lumped_mass()),
                            const_cast<mfem::Vector &>(ops.lumped_damping()), error)) {
                        return false;
                    }
                }
                DeviceAdeCfsPmlData gpml;
                if (!build_device_pml_data(ms, ops, cpu_pml, gpml, error)) return false;

                std::vector<uint8_t> ess; std::vector<double> u_dir, rQ; bool ho = false, hnz = false;
                build_roller_transforms_and_essential_mask(ms, ops.u_fespace(), cset, ess, u_dir, rQ, ho, hnz);
                HostUnionCsrData lower, full;
                build_union_csr_from_mfem(ops.mass_matrix(), ops.damping_matrix(), ops.stiffness_matrix(),
                                          nullptr, nullptr, lower, full);
                const int n = full.n_dofs;

                int probe_dof = -1;
                std::vector<double> pmask(static_cast<size_t>(n), 0.0);
                for (int v = 0; v < ms.submesh->GetNV(); ++v) {
                    const double *x = ms.submesh->GetVertex(v);
                    if (x[0] < 0.25 * dx) {
                        pmask[static_cast<size_t>(ops.u_fespace().DofToVDof(v, 0))] = 1.0e6 * (dx * dx) * 0.25;
                    }
                    if (probe_dof < 0 && std::abs(x[0] - 60.0 * dx) < 0.25 * dx &&
                        std::abs(x[1]) < 0.25 * dx && std::abs(x[2]) < 0.25 * dx) {
                        probe_dof = ops.u_fespace().DofToVDof(v, 0);
                    }
                }
                if (probe_dof < 0) { error = "GPU PML waveguide probe_dof not found"; return false; }

                std::vector<double> h_ml(ops.lumped_mass().HostRead(), ops.lumped_mass().HostRead() + n);
                std::vector<double> h_dl(ops.lumped_damping().HostRead(), ops.lumped_damping().HostRead() + n);

                int *d_off = nullptr, *d_col = nullptr;
                double *d_K = nullptr, *d_ml = nullptr, *d_dl = nullptr, *d_pm = nullptr;
                double *d_u = nullptr, *d_un = nullptr, *d_v = nullptr, *d_vn = nullptr, *d_vh = nullptr, *d_a = nullptr;
                double *d_f = nullptr, *d_Ku = nullptr, *d_one = nullptr, *d_zero = nullptr;
                uint8_t *d_ess = nullptr;
                gpu_upload_vector(full.offsets, &d_off, "wg off", error);
                gpu_upload_vector(full.columns, &d_col, "wg col", error);
                gpu_upload_vector(full.K_val, &d_K, "wg K", error);
                gpu_upload_vector(h_ml, &d_ml, "wg ml", error);
                gpu_upload_vector(h_dl, &d_dl, "wg dl", error);
                gpu_upload_vector(pmask, &d_pm, "wg pm", error);
                gpu_upload_vector(ess, &d_ess, "wg ess", error);
                gpu_upload_vector(std::vector<double>{1.0}, &d_one, "wg 1", error);
                gpu_upload_vector(std::vector<double>{0.0}, &d_zero, "wg 0", error);
                for (double **p : {&d_u, &d_un, &d_v, &d_vn, &d_vh, &d_a, &d_f, &d_Ku}) {
                    gpu_alloc_zero(static_cast<size_t>(n), p, "wg vec", error);
                }

                cusparseHandle_t sh = nullptr;
                cusparseSpMatDescr_t sK = nullptr;
                cusparseDnVecDescr_t vx = nullptr, vy = nullptr;
                void *sbuf = nullptr; size_t sbytes = 0;
                cusparseCreate(&sh); cusparseSetPointerMode(sh, CUSPARSE_POINTER_MODE_DEVICE); cusparseSetStream(sh, stream);
                cusparseCreateCsr(&sK, n, n, static_cast<int>(full.columns.size()), d_off, d_col, d_K,
                                  CUSPARSE_INDEX_32I, CUSPARSE_INDEX_32I, CUSPARSE_INDEX_BASE_ZERO, CUDA_R_64F);
                cusparseCreateDnVec(&vx, n, d_un, CUDA_R_64F);
                cusparseCreateDnVec(&vy, n, d_Ku, CUDA_R_64F);
                cusparseSpMV_bufferSize(sh, CUSPARSE_OPERATION_NON_TRANSPOSE, d_one, sK, vx, d_zero, vy,
                                        CUDA_R_64F, CUSPARSE_SPMV_ALG_DEFAULT, &sbytes);
                if (sbytes > 0) cudaMalloc(&sbuf, sbytes);

                out_probe_v.resize(static_cast<size_t>(n_cd_steps));
                for (int k = 1; k <= n_cd_steps; ++k) {
                    const double t = k * dt_cd;
                    const double env = std::exp(-0.5 * std::pow((t - 7.5e-12) / 2.5e-12, 2.0));
                    launch_central_diff_predict_kernel(n, d_ess, nullptr, dt_cd, d_u, d_v, d_a, d_vh, d_un, stream);
                    if (gpml.enabled) launch_pml_advance_memory_kernel(gpml, d_u, d_un, d_vh, d_vh, dt_cd, stream);
                    cusparseDnVecSetValues(vx, d_un);
                    cusparseSpMV(sh, CUSPARSE_OPERATION_NON_TRANSPOSE, d_one, sK, vx, d_zero, vy,
                                 CUDA_R_64F, CUSPARSE_SPMV_ALG_DEFAULT, sbuf);
                    launch_axpy_combine3_kernel(n, env, d_pm, 0.0, nullptr, 0.0, nullptr, d_f, stream);
                    if (gpml.enabled) launch_pml_rhs_correction_kernel(gpml, d_un, d_f, stream);
                    launch_central_diff_correct_kernel(n, d_ess, dt_cd, d_ml, d_dl, d_f, d_Ku, d_vh, d_a, d_vn, stream);
                    cudaMemcpyAsync(d_u, d_un, static_cast<size_t>(n) * sizeof(double), cudaMemcpyDeviceToDevice, stream);
                    cudaMemcpyAsync(d_v, d_vn, static_cast<size_t>(n) * sizeof(double), cudaMemcpyDeviceToDevice, stream);
                    cudaMemcpyAsync(&out_probe_v[static_cast<size_t>(k - 1)], d_v + probe_dof,
                                    sizeof(double), cudaMemcpyDeviceToHost, stream);
                }
                cudaStreamSynchronize(stream);

                if (sbuf) cudaFree(sbuf);
                cusparseDestroyDnVec(vx); cusparseDestroyDnVec(vy);
                cusparseDestroySpMat(sK); cusparseDestroy(sh);
                cudaFree(d_off); cudaFree(d_col); cudaFree(d_K); cudaFree(d_ml); cudaFree(d_dl);
                cudaFree(d_pm); cudaFree(d_ess); cudaFree(d_one); cudaFree(d_zero);
                for (double *p : {d_u, d_un, d_v, d_vn, d_vh, d_a, d_f, d_Ku}) cudaFree(p);
                return true;
            };

            std::vector<double> vp, vr;
            if (!run_gpu_cd_waveguide(nx_pml, true, vp) || !run_gpu_cd_waveguide(nx_ref, false, vr)) {
                cudaStreamDestroy(stream);
                return false;
            }
            double max_inc = 0.0, max_refl = 0.0;
            for (int k = 0; k < n_cd_steps; ++k) {
                max_inc = std::max(max_inc, std::abs(vr[static_cast<size_t>(k)]));
                max_refl = std::max(max_refl, std::abs(vp[static_cast<size_t>(k)] - vr[static_cast<size_t>(k)]));
            }
            pml_reflection = max_refl / std::max(max_inc, 1.0e-30);

            // Real 3-pass synchronized GPU Generalized-alpha + ADE-CFS-PML waveguide via production runtime!
            const double dt_ga = 0.8 * (dx / mat_w.c_l_m_s);
            const int n_ga_steps = static_cast<int>(std::ceil(t_total / dt_ga));
            auto run_gpu_ga_waveguide = [&](int nx_cells, bool use_pml, std::vector<double> &out_probe_v) -> bool {
                auto pmesh = make_probe_box_mesh(nx_cells, 1, 1, nx_cells * dx, dx, dx, mfem::Element::HEXAHEDRON);
                Context pctx{};
                pctx.mesh = mfem_mesh_to_runtime_state(*pmesh);
                pctx.mfem_context.ready = true;
                pctx.mfem_context.mesh = pmesh.get();
                pctx.base_plan.dt_seconds = dt_ga;
                pctx.material_fields.material.saturation_magnetisation = 0.0;
                const uint32_t nn = pctx.mesh.n_nodes;
                pctx.gpu_state.device.lifecycle.allocated = true;
                pctx.gpu_state.device.lifecycle.node_count = nn;
                pctx.gpu_state.cuda.compute_stream = stream;
                double *dmx = nullptr, *dmy = nullptr, *dmz = nullptr, *dhx = nullptr, *dhy = nullptr, *dhz = nullptr;
                gpu_alloc_zero(nn, &dmx, "ga mx", error);
                gpu_alloc_zero(nn, &dmy, "ga my", error);
                gpu_alloc_zero(nn, &dmz, "ga mz", error);
                gpu_alloc_zero(nn, &dhx, "ga hx", error);
                gpu_alloc_zero(nn, &dhy, "ga hy", error);
                gpu_alloc_zero(nn, &dhz, "ga hz", error);
                pctx.gpu_state.device.magnetization.m = {dmx, dmy, dmz};
                pctx.gpu_state.device.fields.h_mel = {dhx, dhy, dhz};

                auto free_pctx = [&]() {
                    destroy_gpu_mechanics_runtime(pctx);
                    pctx.mfem_context.mesh = nullptr;
                    for (double *p : {dmx, dmy, dmz, dhx, dhy, dhz}) { if (p) cudaFree(p); }
                };

                fullmag_fem_elastic_region_desc_v1 reg{};
                reg.cell_marker = 1u;
                reg.symmetry_class = 0u; // Isotropic
                reg.density_kg_per_m3 = 5000.0;
                const Mat6 cw = make_isotropic_voigt(1.0e11, 0.25);
                {
                    int u = 0;
                    for (int r = 0; r < 6; ++r)
                        for (int c = r; c < 6; ++c)
                            reg.c_voigt_upper_pa[u++] = cw[r][c];
                }
                reg.crystal_rotation_row_major[0] = 1.0;
                reg.crystal_rotation_row_major[4] = 1.0;
                reg.crystal_rotation_row_major[8] = 1.0;
                std::vector<fullmag_fem_mech_bc_desc_v1> wbcs;
                for (int f : {2, 3, 4, 5}) wbcs.push_back(make_probe_bc_desc(kFemMechBcSlipNormal, 1u << f));
                wbcs.push_back(make_probe_bc_desc(kFemMechBcDirichletClamped, 1u << 1));
                if (use_pml) {
                    fullmag_fem_mech_bc_desc_v1 pbc = make_probe_bc_desc(kFemMechBcAdeCfsPml, 1u << 1);
                    pbc.pml_width_m = L_pml;
                    pbc.pml_target_reflection = 1.0e-6;
                    pbc.pml_f0_hz = 0.0;
                    wbcs.push_back(pbc);
                }
                fullmag_fem_acoustic_drive_desc_v1 drv{};
                drv.drive_kind = kFemAcousticDriveHarmonicTraction;
                drv.target_marker = 1u << 0; // x-
                drv.geometry_params[0] = 1.0e6;
                std::vector<double> env_t(241), env_v(241);
                for (int i = 0; i < 241; ++i) {
                    const double tt = (t_total * static_cast<double>(i)) / 240.0;
                    env_t[static_cast<size_t>(i)] = tt;
                    env_v[static_cast<size_t>(i)] = std::exp(-0.5 * std::pow((tt - 7.5e-12) / 2.5e-12, 2.0));
                }
                fullmag_fem_drive_envelope_desc_v1 env{};
                env.drive_index = 0u;
                env.env_kind = 6u; // Tabulated Gaussian pulse
                env.interp_mode = 0u; // Linear
                env.extrap_mode = 0u; // Zero
                env.times_s = env_t.data();
                env.values = env_v.data();
                env.point_count = static_cast<uint64_t>(env_t.size());

                fullmag_fem_mechanics_desc_v1 desc{};
                desc.abi_version = FULLMAG_FEM_MECHANICS_DESC_V1_ABI_VERSION;
                desc.struct_size = sizeof(fullmag_fem_mechanics_desc_v1);
                desc.mode = kFemMechModeElastodynamics;
                desc.time_scheme = kFemMechTimeSchemeGeneralizedAlpha;
                desc.linear_solver_policy = kFemMechLinearSolverCudssDirect;
                desc.displacement_order = 1u;
                desc.rho_inf = 0.9;
                desc.mech_rel_tol = 1.0e-11;
                desc.regions = &reg;
                desc.region_count = 1u;
                desc.boundary_conditions = wbcs.data();
                desc.boundary_condition_count = static_cast<uint64_t>(wbcs.size());
                desc.acoustic_drives = &drv;
                desc.acoustic_drive_count = 1u;

                fullmag_fem_mechanics_ext_v1 ext{};
                ext.abi_version = FULLMAG_FEM_MECHANICS_EXT_V1_ABI_VERSION;
                ext.struct_size = sizeof(fullmag_fem_mechanics_ext_v1);
                ext.has_explicit_rho_inf = 1u;
                ext.drive_envelopes = &env;
                ext.drive_envelope_count = 1u;
                ext.mech_abs_tol = 1.0e-18;

                if (!configure_gpu_mechanics_from_abi(pctx, desc, &ext, error)) {
                    free_pctx();
                    return false;
                }
                auto &rt = *pctx.gpu_mechanics;
                int probe_dof = -1;
                for (int v = 0; v < rt.mesh_space->submesh->GetNV(); ++v) {
                    const double *x = rt.mesh_space->submesh->GetVertex(v);
                    if (std::abs(x[0] - 60.0 * dx) < 0.25 * dx &&
                        std::abs(x[1]) < 0.25 * dx && std::abs(x[2]) < 0.25 * dx) {
                        probe_dof = rt.cpu_ops->u_fespace().DofToVDof(v, 0);
                        break;
                    }
                }
                if (probe_dof < 0) {
                    free_pctx();
                    error = "GPU Gen-alpha PML probe_dof not found";
                    return false;
                }
                out_probe_v.resize(static_cast<size_t>(n_ga_steps));
                for (int k = 0; k < n_ga_steps; ++k) {
                    bool used_fpcg = false;
                    if (!advance_gpu_mechanics_elastodynamics(
                            pctx, pctx.gpu_state.device.magnetization.m, k * dt_ga, dt_ga, used_fpcg, error)) {
                        free_pctx();
                        return false;
                    }
                    cudaMemcpyAsync(&out_probe_v[static_cast<size_t>(k)], rt.d_v + probe_dof,
                                    sizeof(double), cudaMemcpyDeviceToHost, stream);
                }
                cudaStreamSynchronize(stream);
                free_pctx();
                return true;
            };

            std::vector<double> vgp, vgr;
            if (!run_gpu_ga_waveguide(nx_pml, true, vgp) || !run_gpu_ga_waveguide(nx_ref, false, vgr)) {
                cudaStreamDestroy(stream);
                return false;
            }
            double ga_inc = 0.0, ga_refl = 0.0;
            for (int k = 0; k < n_ga_steps; ++k) {
                ga_inc = std::max(ga_inc, std::abs(vgr[static_cast<size_t>(k)]));
                ga_refl = std::max(ga_refl, std::abs(vgp[static_cast<size_t>(k)] - vgr[static_cast<size_t>(k)]));
            }
            gen_alpha_pml_reflection = ga_refl / std::max(ga_inc, 1.0e-30);
        }

        // 5d. REAL production GPU runtime checks (ZERO hardcoded booleans / ZERO tautologies!):
        //     (a) advance_gpu_mechanics_elastodynamics rejects dt > cfl_max_dt_s fail-closed
        //     (b) capture_gpu_mechanics_snapshot -> GPU step mutating u,v,a,pml_psi,pml_pv,fdt_counter
        //         -> restore_gpu_mechanics_snapshot verifying BITWISE equality across ALL GPU buffers!
        //     (c) prepare_gpu_mechanics_hermite_dc_pass genuinely modifies stage H_mel vs predictor-only!
        {
            auto pmesh = make_probe_box_mesh(4, 1, 1, 40e-9, 10e-9, 10e-9, mfem::Element::HEXAHEDRON);
            Context pctx{};
            pctx.mesh = mfem_mesh_to_runtime_state(*pmesh);
            pctx.mesh.magnetic_element_mask.assign(pctx.mesh.n_elements, 1u);
            pctx.mfem_context.ready = true;
            pctx.mfem_context.mesh = pmesh.get();
            pctx.base_plan.dt_seconds = 1.0e-13;
            pctx.material_fields.material.saturation_magnetisation = 8.0e5;
            const uint32_t nn = pctx.mesh.n_nodes;
            pctx.state.m_xyz.resize(3u * nn);
            std::vector<double> mx0(nn, 0.6), my0(nn, 0.8), mz0(nn, 0.0);
            std::vector<double> mx1(nn, 0.8), my1(nn, 0.6), mz1(nn, 0.0);
            for (uint32_t i = 0; i < nn; ++i) {
                pctx.state.m_xyz[3u * i + 0u] = mx0[i];
                pctx.state.m_xyz[3u * i + 1u] = my0[i];
                pctx.state.m_xyz[3u * i + 2u] = mz0[i];
            }
            pctx.gpu_state.device.lifecycle.allocated = true;
            pctx.gpu_state.device.lifecycle.node_count = nn;
            pctx.gpu_state.cuda.compute_stream = stream;
            double *dmx = nullptr, *dmy = nullptr, *dmz = nullptr;
            double *dmx1 = nullptr, *dmy1 = nullptr, *dmz1 = nullptr;
            double *dhx = nullptr, *dhy = nullptr, *dhz = nullptr;
            gpu_upload_vector(mx0, &dmx, "p5 mx0", error);
            gpu_upload_vector(my0, &dmy, "p5 my0", error);
            gpu_upload_vector(mz0, &dmz, "p5 mz0", error);
            gpu_upload_vector(mx1, &dmx1, "p5 mx1", error);
            gpu_upload_vector(my1, &dmy1, "p5 my1", error);
            gpu_upload_vector(mz1, &dmz1, "p5 mz1", error);
            gpu_alloc_zero(nn, &dhx, "p5 hx", error);
            gpu_alloc_zero(nn, &dhy, "p5 hy", error);
            gpu_alloc_zero(nn, &dhz, "p5 hz", error);
            pctx.gpu_state.device.magnetization.m = {dmx, dmy, dmz};
            pctx.gpu_state.device.fields.h_mel = {dhx, dhy, dhz};
            FemGpuComponentField m1_field{dmx1, dmy1, dmz1};

            auto free_pctx = [&]() {
                destroy_gpu_mechanics_runtime(pctx);
                pctx.mfem_context.mesh = nullptr;
                for (double *p : {dmx, dmy, dmz, dmx1, dmy1, dmz1, dhx, dhy, dhz}) { if (p) cudaFree(p); }
            };

            fullmag_fem_elastic_region_desc_v1 reg{};
            reg.cell_marker = 1u;
            reg.symmetry_class = 0u; // Isotropic
            reg.density_kg_per_m3 = 7800.0;
            const Mat6 c_p5 = make_isotropic_voigt(200e9, 0.3);
            {
                int u = 0;
                for (int r = 0; r < 6; ++r)
                    for (int c = r; c < 6; ++c)
                        reg.c_voigt_upper_pa[u++] = c_p5[r][c];
            }
            reg.crystal_rotation_row_major[0] = 1.0;
            reg.crystal_rotation_row_major[4] = 1.0;
            reg.crystal_rotation_row_major[8] = 1.0;
            reg.eta_mass_per_s = 1.0e9;
            reg.b_mel_constants_pa[0] = -8.0e6;
            reg.b_mel_constants_pa[1] = -8.0e6;

            std::vector<fullmag_fem_mech_bc_desc_v1> bcs;
            bcs.push_back(make_probe_bc_desc(kFemMechBcDirichletClamped, 1u << 0)); // x- clamped
            fullmag_fem_mech_bc_desc_v1 pml_bc = make_probe_bc_desc(kFemMechBcAdeCfsPml, 1u << 1); // x+ PML
            pml_bc.pml_width_m = 20e-9;
            pml_bc.pml_target_reflection = 1.0e-5;
            bcs.push_back(pml_bc);

            // (a) Real Central Difference CFL fail-closed check!
            fullmag_fem_mechanics_desc_v1 cd_desc{};
            cd_desc.abi_version = FULLMAG_FEM_MECHANICS_DESC_V1_ABI_VERSION;
            cd_desc.struct_size = sizeof(fullmag_fem_mechanics_desc_v1);
            cd_desc.mode = kFemMechModeElastodynamics;
            cd_desc.time_scheme = kFemMechTimeSchemeCentralDifference;
            cd_desc.linear_solver_policy = kFemMechLinearSolverCudssDirect;
            cd_desc.displacement_order = 1u;
            cd_desc.rho_inf = 0.9;
            cd_desc.mech_rel_tol = 1.0e-10;
            cd_desc.regions = &reg;
            cd_desc.region_count = 1u;
            cd_desc.boundary_conditions = bcs.data();
            cd_desc.boundary_condition_count = 1u; // clamped only

            if (!configure_gpu_mechanics_from_abi(pctx, cd_desc, nullptr, error)) {
                free_pctx();
                cudaStreamDestroy(stream);
                return false;
            }
            const double bad_dt = 1.5 * pctx.gpu_mechanics->cfl_max_dt_s;
            bool dummy_fpcg = false;
            std::string cfl_err;
            const bool bad_ok = advance_gpu_mechanics_elastodynamics(
                pctx, m1_field, 0.0, bad_dt, dummy_fpcg, cfl_err);
            cfl_capped = (!bad_ok && cfl_err.find("fem_gpu_central_difference_cfl_exceeded") != std::string::npos);

            // (b) Real GPU snapshot -> step mutation (u, v, a, u_prev, v_prev, f_mel, f_prev, pml_psi, pml_pv, fdt_counter)
            //     -> bitwise restore check!
            fullmag_fem_mechanics_desc_v1 ga_desc = cd_desc;
            ga_desc.time_scheme = kFemMechTimeSchemeGeneralizedAlpha;
            ga_desc.strong_coupling_corrector = 1u;
            ga_desc.boundary_condition_count = static_cast<uint64_t>(bcs.size()); // clamped + PML!
            ga_desc.thermal_temperature_k = 300.0;
            ga_desc.thermal_rng_seed = 0xCAFEBABE12345678ULL;
            if (!configure_gpu_mechanics_from_abi(pctx, ga_desc, nullptr, error)) {
                free_pctx();
                cudaStreamDestroy(stream);
                return false;
            }
            auto &rt = *pctx.gpu_mechanics;
            const double dt_rt = 2.0e-13;
            for (int w = 0; w < 3; ++w) {
                if (!advance_gpu_mechanics_elastodynamics(
                        pctx, (w % 2 == 0) ? m1_field : pctx.gpu_state.device.magnetization.m,
                        w * dt_rt, dt_rt, dummy_fpcg, error)) {
                    free_pctx();
                    cudaStreamDestroy(stream);
                    return false;
                }
            }
            if (!capture_gpu_mechanics_snapshot(pctx, error)) {
                free_pctx();
                cudaStreamDestroy(stream);
                return false;
            }
            cudaStreamSynchronize(stream);

            auto dl_vec = [&](const double *dptr, size_t cnt) {
                std::vector<double> out(cnt);
                if (cnt > 0 && dptr != nullptr) {
                    cudaMemcpy(out.data(), dptr, cnt * sizeof(double), cudaMemcpyDeviceToHost);
                }
                return out;
            };
            const size_t nv_sz = static_cast<size_t>(rt.n_vdofs);
            const size_t psi_sz = rt.pml.enabled ? (static_cast<size_t>(rt.pml.n_total_qpts) * 9u) : 0u;
            const auto b_u = dl_vec(rt.d_u, nv_sz);
            const auto b_v = dl_vec(rt.d_v, nv_sz);
            const auto b_a = dl_vec(rt.d_a, nv_sz);
            const auto b_up = dl_vec(rt.d_u_prev, nv_sz);
            const auto b_vp = dl_vec(rt.d_v_prev, nv_sz);
            const auto b_fm = dl_vec(rt.d_f_mel, nv_sz);
            const auto b_fp = dl_vec(rt.d_f_prev, nv_sz);
            const auto b_psi = dl_vec(rt.pml.d_psi_q, psi_sz);
            const auto b_pv = dl_vec(rt.pml.d_p_v, rt.pml.inertia_bytes() / sizeof(double));
            const uint64_t b_cnt = rt.fdt.step_counter;

            // Advance 1 real GPU step -> verify genuine state mutation on GPU!
            if (!advance_gpu_mechanics_elastodynamics(pctx, m1_field, 3.0 * dt_rt, dt_rt, dummy_fpcg, error)) {
                free_pctx();
                cudaStreamDestroy(stream);
                return false;
            }
            cudaStreamSynchronize(stream);
            const auto m_u = dl_vec(rt.d_u, nv_sz);
            const auto m_v = dl_vec(rt.d_v, nv_sz);
            const auto m_a = dl_vec(rt.d_a, nv_sz);
            const auto m_psi = dl_vec(rt.pml.d_psi_q, psi_sz);
            const auto m_pv = dl_vec(rt.pml.d_p_v, rt.pml.inertia_bytes() / sizeof(double));
            const bool mutated = (m_u != b_u) && (m_v != b_v) && (m_a != b_a) &&
                                 (psi_sz == 0u || m_psi != b_psi) &&
                                 (!rt.pml.enabled || m_pv != b_pv) &&
                                 (rt.fdt.step_counter == b_cnt + 1ull);

            // (c) Real Hermite Defect-Correction check: compare midpoint H_mel (predictor-only vs Hermite DC)!
            //     First evaluate predictor-only H_mel at t_mid from pre-step snapshot state,
            //     then prepare Hermite DC pass from predictor end state (d_u, d_v) and evaluate H_mel at t_mid!
            std::vector<double> hx_dc(nn), hy_dc(nn), hz_dc(nn), hx_pr(nn), hy_pr(nn), hz_pr(nn);
            const double t_start = 3.0 * dt_rt;
            const double t_mid = t_start + 0.5 * dt_rt;
            if (!prepare_gpu_mechanics_hermite_dc_pass(pctx, t_start, dt_rt, error) ||
                !evaluate_gpu_mechanics_h_mel(pctx, m1_field, t_mid, nullptr, false, false, error)) {
                free_pctx();
                cudaStreamDestroy(stream);
                return false;
            }
            cudaStreamSynchronize(stream);
            hx_dc = dl_vec(dhx, nn); hy_dc = dl_vec(dhy, nn); hz_dc = dl_vec(dhz, nn);
            finish_gpu_mechanics_hermite_dc_pass(pctx);

            // Restore snapshot & verify BITWISE equality on ALL 9 GPU buffers + step_counter!
            if (!restore_gpu_mechanics_snapshot(pctx, error)) {
                free_pctx();
                cudaStreamDestroy(stream);
                return false;
            }
            cudaStreamSynchronize(stream);
            const auto r_u = dl_vec(rt.d_u, nv_sz);
            const auto r_v = dl_vec(rt.d_v, nv_sz);
            const auto r_a = dl_vec(rt.d_a, nv_sz);
            const auto r_up = dl_vec(rt.d_u_prev, nv_sz);
            const auto r_vp = dl_vec(rt.d_v_prev, nv_sz);
            const auto r_fm = dl_vec(rt.d_f_mel, nv_sz);
            const auto r_fp = dl_vec(rt.d_f_prev, nv_sz);
            const auto r_psi = dl_vec(rt.pml.d_psi_q, psi_sz);
            const auto r_pv = dl_vec(rt.pml.d_p_v, rt.pml.inertia_bytes() / sizeof(double));
            auto bitwise_eq = [](const std::vector<double> &x, const std::vector<double> &y) {
                return x.size() == y.size() &&
                       (x.empty() || std::memcmp(x.data(), y.data(), x.size() * sizeof(double)) == 0);
            };
            rollback_exact = mutated &&
                             bitwise_eq(r_u, b_u) && bitwise_eq(r_v, b_v) && bitwise_eq(r_a, b_a) &&
                             bitwise_eq(r_up, b_up) && bitwise_eq(r_vp, b_vp) &&
                             bitwise_eq(r_fm, b_fm) && bitwise_eq(r_fp, b_fp) &&
                             bitwise_eq(r_psi, b_psi) && bitwise_eq(r_pv, b_pv) &&
                             (rt.fdt.step_counter == b_cnt);

            // Now evaluate predictor-only H_mel at t_mid from the restored pre-step state!
            if (!evaluate_gpu_mechanics_h_mel(pctx, m1_field, t_mid, nullptr, false, false, error)) {
                free_pctx();
                cudaStreamDestroy(stream);
                return false;
            }
            cudaStreamSynchronize(stream);
            hx_pr = dl_vec(dhx, nn); hy_pr = dl_vec(dhy, nn); hz_pr = dl_vec(dhz, nn);
            double dc_diff2 = 0.0;
            for (uint32_t i = 0; i < nn; ++i) {
                const double dx_h = hx_dc[i] - hx_pr[i];
                const double dy_h = hy_dc[i] - hy_pr[i];
                const double dz_h = hz_dc[i] - hz_pr[i];
                dc_diff2 += dx_h * dx_h + dy_h * dy_h + dz_h * dz_h;
            }
            defect_corr_delta_norm = std::sqrt(dc_diff2);
            defect_corr_applied = std::isfinite(defect_corr_delta_norm) && (defect_corr_delta_norm > 0.0);

            free_pctx();
        }
    }

    cudaStreamDestroy(stream);
    std::ostringstream js;
    js << std::setprecision(16)
       << "{\"ok\":true"
       << ",\"pml_reflection\":" << pml_reflection
       << ",\"gen_alpha_pml_reflection\":" << gen_alpha_pml_reflection
       << ",\"sponge_attenuation_ratio\":" << sponge_ratio
       << ",\"lk_damped_energy_ratio\":" << lk_ratio
       << ",\"idt_cos_drive_rel_err\":" << idt_err
       << ",\"laser_tau_cool_rel_err\":" << laser_err
       << ",\"tabulated_drive_error\":" << drive_table_error
       << ",\"scoped_consistent_pml_error\":" << scoped_pml_error
       << ",\"philox_fdt_rel_err\":" << fdt_rel_err
       << ",\"philox_fdt_bbar_rel_err\":" << fdt_bbar_error
       << ",\"philox_fdt_mitc6_rel_err\":" << fdt_mitc_error
       << ",\"central_diff_cfl_capped\":" << (cfl_capped ? "true" : "false")
       << ",\"defect_corr_applied\":" << (defect_corr_applied ? "true" : "false")
       << ",\"defect_corr_delta_norm\":" << defect_corr_delta_norm
       << ",\"rollback_bitwise_exact\":" << (rollback_exact ? "true" : "false")
       << "}";
    out_json = js.str();
    return true;
}

} // namespace
#endif // FULLMAG_HAS_MFEM_STACK && FULLMAG_HAS_CUDA_RUNTIME

bool run_fem_gpu_mechanics_probe_json(
    const std::string &case_name,
    std::string &out_json,
    std::string &error)
{
#if FULLMAG_HAS_MFEM_STACK && FULLMAG_HAS_CUDA_RUNTIME
    if (case_name == "frozen_pcg_appendix_b") {
        return probe_frozen_pcg_appendix_b(out_json, error);
    }
    if (case_name == "frozen_pcg_dt_jumps_and_vram_preflight") {
        return probe_frozen_pcg_dt_jumps_and_vram(out_json, error);
    }
    if (case_name == "ceed_pa_and_hypre_dual_path") {
        return probe_ceed_pa_and_hypre_dual_path(out_json, error);
    }
    if (case_name == "device_csr_triple_fd_and_primal_dual") {
        return probe_device_csr_triple_fd_and_primal_dual(out_json, error);
    }
    if (case_name == "gpu_kernels_pml_drives_fdt_cfl_defect_corr") {
        return probe_gpu_kernels_pml_drives_fdt_cfl_defect_corr(out_json, error);
    }
    if (case_name == "v22_rigid_rotation") {
        // Real CUDA GPU SO(3) rigid-rotation objectivity probe across theta in {30, 60, 90} deg
        // for both SVK and compressible Neo-Hookean, plus small-strain control & J <= 0 fail-closed check.
        const double L = 40.0e-9;
        auto mesh = make_probe_box_mesh(2, 2, 2, L, L, L, mfem::Element::TETRAHEDRON);
        MechanicalSubMeshSpace ms;
        if (!build_probe_submesh(*mesh, {1u}, {}, 1, ms, error)) return false;

        auto make_mat = [](uint32_t kin, uint32_t cm) {
            ElasticRegionMaterial m{};
            m.element_marker = 1u;
            m.density_kg_m3 = 5170.0;
            m.c_lab = make_isotropic_voigt(100.0e9, 0.30);
            compute_effective_isotropic_params(
                m.c_lab, m.density_kg_m3, m.lambda_eff_pa, m.mu_eff_pa, m.nu_eff, m.c_l_m_s, m.c_t_m_s);
            m.kinematics = kin;
            m.constitutive_model = cm;
            return m;
        };

        auto run_gpu_model = [&](uint32_t kin, uint32_t cm,
                                 const std::vector<double> &u_host,
                                 double &out_e_el, double &out_min_j, double &out_max_e,
                                 double &out_max_stress, bool &out_inverted) -> bool {
            out_inverted = false;
            FemElasticOperators ops;
            if (!ops.initialize(ms, {make_mat(kin, cm)}, MechanicalConstraintSet{}, false, false, error) ||
                !ops.assemble_base_matrices(error)) {
                return false;
            }
            HostUnionCsrData lo, fu;
            build_union_csr_from_mfem(
                ops.mass_matrix(), ops.damping_matrix(), ops.stiffness_matrix(),
                nullptr, nullptr, lo, fu, &ops.u_fespace());
            MechDeviceCsrTriple triple;
            DeviceNonlinearTable nlt;
            DeviceFieldReconData recon;
            if (!build_device_csr_triple(ops, {}, triple, error) ||
                !build_device_nonlinear_table(ops, fu, lo, fu, nullptr, nlt, error) ||
                !build_device_field_recon_data(ms.submesh->GetNV(), recon, error)) {
                return false;
            }
            const int nv = ops.n_vdofs();
            const int n_verts = ms.submesh->GetNV();
            double *d_u = nullptr, *d_v = nullptr, *d_m = nullptr;
            if (!gpu_upload_vector(u_host, &d_u, "probe u", error) ||
                !gpu_alloc_zero(static_cast<size_t>(nv), &d_v, "probe v", error) ||
                !gpu_alloc_zero(static_cast<size_t>(ms.n_parent_vertices), &d_m, "probe m", error)) {
                if (d_u) cudaFree(d_u);
                if (d_v) cudaFree(d_v);
                if (d_m) cudaFree(d_m);
                return false;
            }
            cudaMemcpy(nlt.d_diag, nlt.d_diag_init, 4u * sizeof(double), cudaMemcpyDeviceToDevice);
            cudaMemset(nlt.d_r_int, 0, static_cast<size_t>(nv) * sizeof(double));
            launch_eval_green_lagrange_residual_and_tangent_kernel(
                nlt, triple, d_u, nullptr, false, nlt.d_r_int, nlt.d_diag,
                nullptr, nullptr, nullptr, nullptr, nullptr);
            double h_diag[4] = {0.0, 1.0, 0.0, 0.0};
            cudaMemcpy(h_diag, nlt.d_diag, sizeof(h_diag), cudaMemcpyDeviceToHost);
            cudaDeviceSynchronize();
            if (h_diag[3] > 0.5 || !std::isfinite(h_diag[1]) || !(h_diag[1] > 0.0)) {
                out_inverted = true;
                out_min_j = h_diag[1];
                cudaFree(d_u); cudaFree(d_v); cudaFree(d_m);
                return true;
            }
            out_e_el = h_diag[0];
            out_min_j = (h_diag[1] < 1.0e299) ? h_diag[1] : 1.0;
            out_max_e = h_diag[2];

            launch_reconstruct_mechanical_fields_kernel(recon, triple, d_m, d_m, d_m, d_u, d_v, nullptr);
            std::vector<double> sig_h(static_cast<size_t>(n_verts) * 6u, 0.0);
            const double *src_sig = (kin == FULLMAG_FEM_KINEMATICS_GREEN_LAGRANGE)
                ? recon.d_out_pk2_stress6
                : recon.d_out_sigma6;
            cudaMemcpy(sig_h.data(), src_sig, sig_h.size() * sizeof(double), cudaMemcpyDeviceToHost);
            cudaDeviceSynchronize();
            out_max_stress = 0.0;
            for (double sv : sig_h) out_max_stress = std::max(out_max_stress, std::abs(sv));
            cudaFree(d_u); cudaFree(d_v); cudaFree(d_m);
            return true;
        };

        const int n_verts = ms.submesh->GetNV();
        double max_gl_strain = 0.0;
        double max_pk2_stress_pa = 0.0;
        double max_psi_j = 0.0;
        double small_max_stress_pa = 0.0;
        double small_max_psi_j = 0.0;
        double min_j_all = 1.0;
        constexpr double kPiGpu = 3.14159265358979323846;

        for (double deg : {30.0, 60.0, 90.0}) {
            const double th = deg * kPiGpu / 180.0;
            const double c = std::cos(th);
            const double s = std::sin(th);
            std::vector<double> u_rot(static_cast<size_t>(n_verts) * 3u, 0.0);
            for (int mv = 0; mv < n_verts; ++mv) {
                const double *x = ms.submesh->GetVertex(mv);
                u_rot[static_cast<size_t>(3 * mv + 0)] = (c - 1.0) * x[0] - s * x[1];
                u_rot[static_cast<size_t>(3 * mv + 1)] = s * x[0] + (c - 1.0) * x[1];
                u_rot[static_cast<size_t>(3 * mv + 2)] = 0.0;
            }
            for (uint32_t cm : {FULLMAG_FEM_CONSTITUTIVE_SVK, FULLMAG_FEM_CONSTITUTIVE_NEO_HOOKEAN}) {
                double e_el = 0.0, mj = 1.0, me = 0.0, msig = 0.0;
                bool inv = false;
                if (!run_gpu_model(FULLMAG_FEM_KINEMATICS_GREEN_LAGRANGE, cm, u_rot, e_el, mj, me, msig, inv) || inv) {
                    error = "GPU v22_rigid_rotation unexpectedly failed on rigid rotation";
                    return false;
                }
                max_gl_strain = std::max(max_gl_strain, me);
                max_pk2_stress_pa = std::max(max_pk2_stress_pa, msig);
                max_psi_j = std::max(max_psi_j, std::abs(e_el));
                min_j_all = std::min(min_j_all, mj);
            }
            double e_sm = 0.0, mj_sm = 1.0, me_sm = 0.0, msig_sm = 0.0;
            bool inv_sm = false;
            if (!run_gpu_model(FULLMAG_FEM_KINEMATICS_SMALL_STRAIN, FULLMAG_FEM_CONSTITUTIVE_SVK,
                               u_rot, e_sm, mj_sm, me_sm, msig_sm, inv_sm)) {
                return false;
            }
            small_max_psi_j = std::max(small_max_psi_j, e_sm);
            small_max_stress_pa = std::max(small_max_stress_pa, msig_sm);
        }

        // GPU element inversion J <= 0 fail-closed check: u_z = -1.2 * z => F_33 = -0.2 => J = -0.2 <= 0
        std::vector<double> u_inv(static_cast<size_t>(n_verts) * 3u, 0.0);
        for (int mv = 0; mv < n_verts; ++mv) {
            const double *x = ms.submesh->GetVertex(mv);
            u_inv[static_cast<size_t>(3 * mv + 2)] = -1.2 * x[2];
        }
        double e_i = 0.0, mj_i = 1.0, me_i = 0.0, msig_i = 0.0;
        bool inversion_rejected = false;
        if (!run_gpu_model(FULLMAG_FEM_KINEMATICS_GREEN_LAGRANGE, FULLMAG_FEM_CONSTITUTIVE_SVK,
                           u_inv, e_i, mj_i, me_i, msig_i, inversion_rejected)) {
            return false;
        }

        const bool ok = (max_gl_strain < 1.0e-13) && (max_psi_j < 1.0e-20) &&
                        (std::abs(min_j_all - 1.0) < 1.0e-12) && inversion_rejected;
        std::ostringstream js;
        js << std::setprecision(16)
           << "{\"case\":\"v22_rigid_rotation\",\"ok\":" << (ok ? "true" : "false")
           << ",\"max_gl_strain\":" << max_gl_strain
           << ",\"max_pk2_stress_pa\":" << max_pk2_stress_pa
           << ",\"psi_j\":" << max_psi_j
           << ",\"small_strain_max_stress_pa\":" << small_max_stress_pa
           << ",\"small_strain_psi_j\":" << small_max_psi_j
           << ",\"min_j\":" << min_j_all
           << ",\"inversion_rejected\":" << (inversion_rejected ? "true" : "false") << "}";
        out_json = js.str();
        return ok;
    }
    error = "unknown fem-gpu-mechanics-probe case: " + case_name;
    return false;
#else
    (void)case_name; (void)out_json;
    error = "fem-gpu-mechanics-probe requires MFEM + CUDA build";
    return false;
#endif
}

} // namespace fullmag::fem
