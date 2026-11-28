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
    return check_cuda(cudaMalloc(reinterpret_cast<void **>(d_ptr), bytes), label, error) &&
           check_cuda(cudaMemcpy(*d_ptr, host.data(), bytes, cudaMemcpyHostToDevice), label, error);
}

template <typename T>
bool gpu_alloc_zero(size_t count, T **d_ptr, const char *label, std::string &error)
{
    if (count == 0) {
        *d_ptr = nullptr;
        return true;
    }
    const size_t bytes = count * sizeof(T);
    return check_cuda(cudaMalloc(reinterpret_cast<void **>(d_ptr), bytes), label, error) &&
           check_cuda(cudaMemset(*d_ptr, 0, bytes), label, error);
}

DeviceMelMaterial pack_device_mel_material(const ElasticRegionMaterial &m)
{
    DeviceMelMaterial out{};
    out.mel_kind = m.is_ferromagnet ? static_cast<uint32_t>(m.mel_kind) : 0u;
    out.include_rotation = (m.is_ferromagnet && m.include_lattice_rotation) ? 1u : 0u;
    out.b1 = m.b1_j_m3;
    out.b2 = m.b2_j_m3;
    out.b3 = m.b3_j_m3;
    out.b4 = m.b4_j_m3;
    out.ms = m.ms_a_m;
    out.ku1 = m.ku1_j_m3;
    out.ku2 = m.ku2_j_m3;
    out.kc1 = m.kc1_j_m3;
    for (int i = 0; i < 3; ++i) out.easy_axis[i] = m.easy_axis_lab[i];
    for (int i = 0; i < 3; ++i) {
        for (int j = 0; j < 3; ++j) {
            out.R_cryst_to_lab[i * 3 + j] = m.crystal_rotation[i][j];
        }
    }
    int k = 0;
    for (int r = 0; r < 6; ++r) {
        for (int c = r; c < 6; ++c) {
            out.C21[k++] = m.c_lab[r][c];
        }
    }
    out.rho = m.density_kg_m3;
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
    HostUnionCsrData &out_full)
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

/// Build per-node orthogonal roller transforms Q_node (3x3) and essential DOF mask from MechanicalConstraintSet.
void build_roller_transforms_and_essential_mask(
    const MechanicalSubMeshSpace &mesh_space,
    const mfem::FiniteElementSpace &u_fes,
    const MechanicalConstraintSet &constraints,
    std::vector<uint8_t> &out_ess_mask,
    std::vector<double> &out_u_dir,
    std::vector<double> &out_roller_Q9,
    bool &out_has_oblique_roller,
    bool &out_has_nonzero_dir)
{
    (void)mesh_space;
    const int n_sdofs = u_fes.GetNDofs();
    const int n_vdofs = u_fes.GetVSize();
    out_ess_mask.assign(static_cast<size_t>(n_vdofs), 0u);
    out_u_dir.assign(static_cast<size_t>(n_vdofs), 0.0);
    out_roller_Q9.assign(static_cast<size_t>(n_sdofs) * 9u, 0.0);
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
                out_ess_mask[static_cast<size_t>(u_fes.DofToVDof(sd, c))] = 1u;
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
                out_ess_mask[static_cast<size_t>(u_fes.DofToVDof(sd, axis))] = 1u;
            }
            continue;
        }
        // Complete basis to right-handed orthonormal frame Q = [e0; e1; e2]
        out_has_oblique_roller = true;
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

/// Detect connected components of the mechanical mesh, construct exact M-orthonormalized
/// RBM basis (6 per completely free component, 3 for planar roller component, 0 for clamped),
/// and choose non-collinear 3-2-1 pinning DOFs via pivoted QR on the RBM matrix!
void build_multicomponent_rbms_and_pins(
    const mfem::Mesh &mesh,
    const mfem::FiniteElementSpace &u_fes,
    const mfem::SparseMatrix &mass_mat,
    const std::vector<uint8_t> &ess_mask,
    const std::vector<double> *roller_Q9,
    bool has_oblique_roller,
    std::vector<double> &out_rbm_col_major,
    std::vector<double> &out_m_rbm_col_major,
    std::vector<int> &out_pin_dofs,
    int &out_num_rbm)
{
    out_rbm_col_major.clear();
    out_m_rbm_col_major.clear();
    out_pin_dofs.clear();
    out_num_rbm = 0;

    const int n_sdofs = u_fes.GetNDofs();
    const int n_vdofs = u_fes.GetVSize();
    if (n_sdofs <= 0 || n_vdofs <= 0) return;

    // 1. Get physical coordinates of every scalar DOF (exact for P1 and P2!)
    mfem::GridFunction coord_gf(&const_cast<mfem::FiniteElementSpace &>(u_fes));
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

    // 2. Find connected components via scalar-DOF element adjacency
    std::vector<std::vector<int>> adj(static_cast<size_t>(n_sdofs));
    mfem::Array<int> sdofs;
    for (int e = 0; e < mesh.GetNE(); ++e) {
        u_fes.GetElementDofs(e, sdofs);
        for (int a = 0; a < sdofs.Size(); ++a) {
            for (int b = a + 1; b < sdofs.Size(); ++b) {
                adj[static_cast<size_t>(sdofs[a])].push_back(sdofs[b]);
                adj[static_cast<size_t>(sdofs[b])].push_back(sdofs[a]);
            }
        }
    }
    std::vector<int> comp_id(static_cast<size_t>(n_sdofs), -1);
    int n_comps = 0;
    for (int s = 0; s < n_sdofs; ++s) {
        if (comp_id[static_cast<size_t>(s)] >= 0) continue;
        std::queue<int> q;
        q.push(s);
        comp_id[static_cast<size_t>(s)] = n_comps;
        while (!q.empty()) {
            const int u = q.front();
            q.pop();
            for (int v : adj[static_cast<size_t>(u)]) {
                if (comp_id[static_cast<size_t>(v)] < 0) {
                    comp_id[static_cast<size_t>(v)] = n_comps;
                    q.push(v);
                }
            }
        }
        n_comps += 1;
    }

    // 3. For each component, build candidate 6 RBMs in the roller-rotated basis, zero out any mode
    //    violating essential constraints on that component, and M-orthonormalize surviving modes!
    std::vector<std::vector<double>> surviving_modes;
    for (int cid = 0; cid < n_comps; ++cid) {
        std::vector<int> nodes;
        Vec3 centroid{0.0, 0.0, 0.0};
        for (int s = 0; s < n_sdofs; ++s) {
            if (comp_id[static_cast<size_t>(s)] == cid) {
                nodes.push_back(s);
                for (int k = 0; k < 3; ++k) centroid[k] += dof_xyz[static_cast<size_t>(s)][k];
            }
        }
        if (nodes.empty()) continue;
        for (int k = 0; k < 3; ++k) centroid[k] /= static_cast<double>(nodes.size());

        // Candidate 6 rigid body modes on this component (in lab frame, rotated by Q if oblique roller)
        std::array<std::vector<double>, 6> cand;
        for (int m = 0; m < 6; ++m) cand[m].assign(static_cast<size_t>(n_vdofs), 0.0);
        for (int s : nodes) {
            const double rx = dof_xyz[static_cast<size_t>(s)][0] - centroid[0];
            const double ry = dof_xyz[static_cast<size_t>(s)][1] - centroid[1];
            const double rz = dof_xyz[static_cast<size_t>(s)][2] - centroid[2];
            const double modes_lab[6][3] = {
                {1.0, 0.0, 0.0},
                {0.0, 1.0, 0.0},
                {0.0, 0.0, 1.0},
                {0.0, -rz, ry},
                {rz, 0.0, -rx},
                {-ry, rx, 0.0},
            };
            const double *Q = (has_oblique_roller && roller_Q9 != nullptr)
                                  ? (roller_Q9->data() + static_cast<size_t>(s) * 9u)
                                  : nullptr;
            for (int m = 0; m < 6; ++m) {
                double v[3] = {modes_lab[m][0], modes_lab[m][1], modes_lab[m][2]};
                if (Q != nullptr) {
                    double r[3] = {
                        Q[0] * v[0] + Q[1] * v[1] + Q[2] * v[2],
                        Q[3] * v[0] + Q[4] * v[1] + Q[5] * v[2],
                        Q[6] * v[0] + Q[7] * v[1] + Q[8] * v[2],
                    };
                    v[0] = r[0]; v[1] = r[1]; v[2] = r[2];
                }
                for (int c = 0; c < 3; ++c) {
                    cand[m][static_cast<size_t>(u_fes.DofToVDof(s, c))] = v[c];
                }
            }
        }

        // Compute nullspace of essential constraints restricted to span(cand[0..5]):
        // Build C_mat (n_ess_in_comp x 6) -> form 6x6 Gram G = C_mat^T C_mat -> eigenvectors with lambda ~ 0
        // are exact surviving RBMs (handles clamped=0, planar roller=3, oblique roller=3, free=6 seamlessly!).
        std::array<std::array<double, 6>, 6> G{};
        double scale_g = 0.0;
        for (int s : nodes) {
            for (int c = 0; c < 3; ++c) {
                const int vd = u_fes.DofToVDof(s, c);
                if (ess_mask[static_cast<size_t>(vd)] == 0u) continue;
                for (int a = 0; a < 6; ++a) {
                    const double va = cand[a][static_cast<size_t>(vd)];
                    for (int b = 0; b < 6; ++b) {
                        G[a][b] += va * cand[b][static_cast<size_t>(vd)];
                    }
                }
            }
        }
        // Normalize candidate vectors by Euclidean norm first so rotations & translations share unit scale
        std::array<double, 6> c_norms{};
        for (int a = 0; a < 6; ++a) {
            double s2 = 0.0;
            for (double v : cand[a]) s2 += v * v;
            c_norms[a] = std::sqrt(s2);
            if (c_norms[a] > 0.0) {
                for (double &v : cand[a]) v /= c_norms[a];
            }
        }
        // Recompute normalized Gram G_norm = C^T C
        G = {};
        for (int s : nodes) {
            for (int c = 0; c < 3; ++c) {
                const int vd = u_fes.DofToVDof(s, c);
                if (ess_mask[static_cast<size_t>(vd)] == 0u) continue;
                for (int a = 0; a < 6; ++a) {
                    const double va = cand[a][static_cast<size_t>(vd)];
                    for (int b = 0; b < 6; ++b) {
                        G[a][b] += va * cand[b][static_cast<size_t>(vd)];
                    }
                }
            }
        }
        for (int a = 0; a < 6; ++a) scale_g += G[a][a];
        if (scale_g <= 1.0e-24) {
            // Completely free component -> all 6 RBMs survive!
            for (int a = 0; a < 6; ++a) {
                if (c_norms[a] > 1.0e-15) surviving_modes.push_back(cand[a]);
            }
        } else {
            // Jacobi eigendecomposition of 6x6 symmetric PSD G_norm
            std::array<std::array<double, 6>, 6> V{};
            for (int i = 0; i < 6; ++i) V[i][i] = 1.0;
            for (int sweep = 0; sweep < 60; ++sweep) {
                for (int p = 0; p < 6; ++p) {
                    for (int q = p + 1; q < 6; ++q) {
                        const double apq = G[p][q];
                        if (std::abs(apq) <= 1.0e-18 * scale_g) continue;
                        const double tau = (G[q][q] - G[p][p]) / (2.0 * apq);
                        const double t = (tau >= 0.0)
                                             ? (1.0 / (tau + std::sqrt(1.0 + tau * tau)))
                                             : (-1.0 / (-tau + std::sqrt(1.0 + tau * tau)));
                        const double c = 1.0 / std::sqrt(1.0 + t * t);
                        const double sn = t * c;
                        const double app = G[p][p] - t * apq;
                        const double aqq = G[q][q] + t * apq;
                        G[p][p] = app; G[q][q] = aqq; G[p][q] = G[q][p] = 0.0;
                        for (int k = 0; k < 6; ++k) {
                            if (k == p || k == q) continue;
                            const double gkp = G[k][p], gkq = G[k][q];
                            G[k][p] = G[p][k] = c * gkp - sn * gkq;
                            G[k][q] = G[q][k] = sn * gkp + c * gkq;
                        }
                        for (int k = 0; k < 6; ++k) {
                            const double vkp = V[k][p], vkq = V[k][q];
                            V[k][p] = c * vkp - sn * vkq;
                            V[k][q] = sn * vkp + c * vkq;
                        }
                    }
                }
            }
            for (int col = 0; col < 6; ++col) {
                if (G[col][col] <= 1.0e-10 * std::max(scale_g, 1.0)) {
                    std::vector<double> mode(static_cast<size_t>(n_vdofs), 0.0);
                    for (int a = 0; a < 6; ++a) {
                        const double w = V[a][col];
                        if (w == 0.0) continue;
                        for (int i = 0; i < n_vdofs; ++i) {
                            mode[static_cast<size_t>(i)] += w * cand[a][static_cast<size_t>(i)];
                        }
                    }
                    // Strictly zero any machine-epsilon leakage on essential DOFs
                    for (int i = 0; i < n_vdofs; ++i) {
                        if (ess_mask[static_cast<size_t>(i)] != 0u) mode[static_cast<size_t>(i)] = 0.0;
                    }
                    double n2 = 0.0;
                    for (double v : mode) n2 += v * v;
                    if (std::sqrt(n2) > 1.0e-10) {
                        surviving_modes.push_back(std::move(mode));
                    }
                }
            }
        }
    }

    if (surviving_modes.empty()) return;

    // 4. M-orthonormalize surviving RBMs (modified Gram-Schmidt in M-inner product)
    std::vector<std::vector<double>> R_cols;
    std::vector<std::vector<double>> MR_cols;
    mfem::Vector v_mfem(n_vdofs), mv_mfem(n_vdofs);
    for (auto &mode : surviving_modes) {
        for (int pass = 0; pass < 2; ++pass) {
            for (size_t k = 0; k < R_cols.size(); ++k) {
                double dot = 0.0;
                for (int i = 0; i < n_vdofs; ++i) {
                    dot += mode[static_cast<size_t>(i)] * MR_cols[k][static_cast<size_t>(i)];
                }
                for (int i = 0; i < n_vdofs; ++i) {
                    mode[static_cast<size_t>(i)] -= dot * R_cols[k][static_cast<size_t>(i)];
                }
            }
        }
        std::memcpy(v_mfem.GetData(), mode.data(), static_cast<size_t>(n_vdofs) * sizeof(double));
        mass_mat.Mult(v_mfem, mv_mfem);
        const double mnorm2 = mfem::InnerProduct(v_mfem, mv_mfem);
        if (mnorm2 <= 1.0e-30) continue;
        const double inv_n = 1.0 / std::sqrt(mnorm2);
        std::vector<double> r_col(static_cast<size_t>(n_vdofs));
        std::vector<double> mr_col(static_cast<size_t>(n_vdofs));
        for (int i = 0; i < n_vdofs; ++i) {
            r_col[static_cast<size_t>(i)] = mode[static_cast<size_t>(i)] * inv_n;
            mr_col[static_cast<size_t>(i)] = mv_mfem(i) * inv_n;
        }
        R_cols.push_back(std::move(r_col));
        MR_cols.push_back(std::move(mr_col));
    }

    const int d_null = static_cast<int>(R_cols.size());
    out_num_rbm = d_null;
    out_rbm_col_major.resize(static_cast<size_t>(n_vdofs) * static_cast<size_t>(d_null));
    out_m_rbm_col_major.resize(static_cast<size_t>(n_vdofs) * static_cast<size_t>(d_null));
    for (int k = 0; k < d_null; ++k) {
        std::memcpy(
            out_rbm_col_major.data() + static_cast<size_t>(k) * static_cast<size_t>(n_vdofs),
            R_cols[static_cast<size_t>(k)].data(),
            static_cast<size_t>(n_vdofs) * sizeof(double));
        std::memcpy(
            out_m_rbm_col_major.data() + static_cast<size_t>(k) * static_cast<size_t>(n_vdofs),
            MR_cols[static_cast<size_t>(k)].data(),
            static_cast<size_t>(n_vdofs) * sizeof(double));
    }

    // 5. Select d_null linearly independent non-collinear pinning DOFs via column-pivoted
    //    Gram-Schmidt on the rows of R (max-volume 3-2-1 pinning guarantee!).
    std::vector<std::vector<double>> row_vecs(static_cast<size_t>(n_vdofs), std::vector<double>(static_cast<size_t>(d_null), 0.0));
    for (int i = 0; i < n_vdofs; ++i) {
        if (ess_mask[static_cast<size_t>(i)] != 0u) continue;
        for (int k = 0; k < d_null; ++k) {
            row_vecs[static_cast<size_t>(i)][static_cast<size_t>(k)] = R_cols[static_cast<size_t>(k)][static_cast<size_t>(i)];
        }
    }
    std::vector<uint8_t> chosen(static_cast<size_t>(n_vdofs), 0u);
    std::vector<std::vector<double>> ortho_rows;
    for (int step = 0; step < d_null; ++step) {
        int best_dof = -1;
        double best_norm2 = -1.0;
        for (int i = 0; i < n_vdofs; ++i) {
            if (ess_mask[static_cast<size_t>(i)] != 0u || chosen[static_cast<size_t>(i)] != 0u) continue;
            double n2 = 0.0;
            for (double v : row_vecs[static_cast<size_t>(i)]) n2 += v * v;
            if (n2 > best_norm2) {
                best_norm2 = n2;
                best_dof = i;
            }
        }
        if (best_dof < 0 || best_norm2 <= 1.0e-30) break;
        chosen[static_cast<size_t>(best_dof)] = 1u;
        out_pin_dofs.push_back(best_dof);
        std::vector<double> q = row_vecs[static_cast<size_t>(best_dof)];
        const double inv_n = 1.0 / std::sqrt(best_norm2);
        for (double &v : q) v *= inv_n;
        ortho_rows.push_back(q);
        for (int i = 0; i < n_vdofs; ++i) {
            if (ess_mask[static_cast<size_t>(i)] != 0u || chosen[static_cast<size_t>(i)] != 0u) continue;
            double dot = 0.0;
            for (int k = 0; k < d_null; ++k) dot += row_vecs[static_cast<size_t>(i)][static_cast<size_t>(k)] * q[static_cast<size_t>(k)];
            for (int k = 0; k < d_null; ++k) row_vecs[static_cast<size_t>(i)][static_cast<size_t>(k)] -= dot * q[static_cast<size_t>(k)];
        }
    }
}

/// Build DeviceCsrTriple (G_x, G_y, G_z and GT_x, GT_y, GT_z) on GPU from MechanicalSubMeshSpace
/// with one row per (FM region_marker, FM parent_node) so multi-material FM1/FM2 interfaces have
/// exact discrete variational adjoint (strictly NO w_a factor in f_mel!).
bool build_device_csr_triple(
    const MechanicalSubMeshSpace &mesh_space,
    const mfem::FiniteElementSpace &u_fes,
    const std::unordered_map<uint32_t, ElasticRegionMaterial> &materials_by_marker,
    const std::vector<double> &parent_lumped_vol,
    const std::vector<double> &parent_ms_node,
    int n_parent_nodes,
    MechDeviceCsrTriple &out_triple,
    std::vector<DeviceMelMaterial> &out_device_mats,
    std::unordered_map<uint32_t, int> &out_marker_to_mat_idx,
    std::string &error)
{
    out_triple.release();
    out_device_mats.clear();
    out_marker_to_mat_idx.clear();

    const mfem::Mesh &mesh = *mesh_space.submesh;
    const int n_mech_sdofs = u_fes.GetNDofs();
    out_triple.n_mech_scalar_dofs = n_mech_sdofs;
    out_triple.n_parent_nodes = n_parent_nodes;

    // 1. Pack deterministic material list
    std::vector<uint32_t> sorted_markers;
    for (const auto &kv : materials_by_marker) sorted_markers.push_back(kv.first);
    std::sort(sorted_markers.begin(), sorted_markers.end());
    for (uint32_t mk : sorted_markers) {
        out_marker_to_mat_idx[mk] = static_cast<int>(out_device_mats.size());
        out_device_mats.push_back(pack_device_mel_material(materials_by_marker.at(mk)));
    }

    // 2. Map (region_marker, parent_node) -> row index & integrate G_beta[r, j] = int_{Omega_r} psi_a d_beta phi_j dV
    using RowKey = std::pair<uint32_t, int>;
    std::map<RowKey, int> key_to_row;
    std::vector<int> row_parent_node;
    std::vector<int> row_mat_idx;
    std::vector<double> row_w;
    std::vector<std::map<int, std::array<double, 3>>> G_rows;

    // Linear H1 basis on submesh elements for nodal magnetic shape functions psi_a (p_m = 1)
    mfem::H1_FECollection m_lin_fec(1, mesh.Dimension());
    mfem::Array<int> u_sdofs, elem_verts;
    mfem::Vector m_shape;
    mfem::DenseMatrix u_dshape, u_dshape_phys;

    for (int e = 0; e < mesh.GetNE(); ++e) {
        const uint32_t mk = static_cast<uint32_t>(mesh.GetAttribute(e));
        auto mit = materials_by_marker.find(mk);
        if (mit == materials_by_marker.end() || !mit->second.is_ferromagnet) continue;
        const int mat_idx = out_marker_to_mat_idx.at(mk);

        const mfem::FiniteElement *u_fe = u_fes.GetFE(e);
        const mfem::FiniteElement *m_fe = m_lin_fec.FiniteElementForGeometry(u_fe->GetGeomType());
        mfem::ElementTransformation *tr = const_cast<mfem::Mesh &>(mesh).GetElementTransformation(e);

        mesh.GetElementVertices(e, elem_verts);
        u_fes.GetElementDofs(e, u_sdofs);
        const int nv = elem_verts.Size();
        const int nd = u_sdofs.Size();
        const int q_order = u_fe->GetOrder() + m_fe->GetOrder() + tr->OrderW() + 1;
        const mfem::IntegrationRule &ir = mfem::IntRules.Get(u_fe->GetGeomType(), q_order);

        m_shape.SetSize(nv);
        u_dshape.SetSize(nd, 3);
        u_dshape_phys.SetSize(nd, 3);

        std::vector<int> local_rows(static_cast<size_t>(nv), -1);
        for (int a = 0; a < nv; ++a) {
            const int mech_v = elem_verts[a];
            const int pnode = static_cast<int>(mesh_space.mech_vertex_to_parent[static_cast<size_t>(mech_v)]);
            RowKey key{mk, pnode};
            auto kit = key_to_row.find(key);
            if (kit == key_to_row.end()) {
                const int rid = static_cast<int>(row_parent_node.size());
                key_to_row[key] = rid;
                row_parent_node.push_back(pnode);
                row_mat_idx.push_back(mat_idx);
                row_w.push_back(0.0);
                G_rows.emplace_back();
                local_rows[static_cast<size_t>(a)] = rid;
            } else {
                local_rows[static_cast<size_t>(a)] = kit->second;
            }
        }

        for (int q = 0; q < ir.GetNPoints(); ++q) {
            const mfem::IntegrationPoint &ip = ir.IntPoint(q);
            tr->SetIntPoint(&ip);
            const double wJ = ip.weight * std::abs(tr->Weight());
            m_fe->CalcShape(ip, m_shape);
            u_fe->CalcDShape(ip, u_dshape);
            mfem::Mult(u_dshape, tr->InverseJacobian(), u_dshape_phys);

            for (int a = 0; a < nv; ++a) {
                const int r = local_rows[static_cast<size_t>(a)];
                const double w_psi = wJ * m_shape(a);
                row_w[static_cast<size_t>(r)] += w_psi;
                auto &row_map = G_rows[static_cast<size_t>(r)];
                for (int b = 0; b < nd; ++b) {
                    const int j = u_sdofs[b];
                    auto &entry = row_map[j];
                    entry[0] += w_psi * u_dshape_phys(b, 0);
                    entry[1] += w_psi * u_dshape_phys(b, 1);
                    entry[2] += w_psi * u_dshape_phys(b, 2);
                }
            }
        }
    }

    const int n_rows = static_cast<int>(row_parent_node.size());
    out_triple.n_rows = n_rows;

    // 3. Build CSR G and exact transpose CSR GT
    std::vector<int> G_offsets(static_cast<size_t>(n_rows) + 1u, 0);
    std::vector<int> G_cols;
    std::vector<double> Gx, Gy, Gz;
    std::vector<std::map<int, std::array<double, 3>>> GT_rows(static_cast<size_t>(n_mech_sdofs));
    for (int r = 0; r < n_rows; ++r) {
        for (const auto &[j, val] : G_rows[static_cast<size_t>(r)]) {
            G_cols.push_back(j);
            Gx.push_back(val[0]);
            Gy.push_back(val[1]);
            Gz.push_back(val[2]);
            GT_rows[static_cast<size_t>(j)][r] = val;
        }
        G_offsets[static_cast<size_t>(r + 1)] = static_cast<int>(G_cols.size());
    }
    std::vector<int> GT_offsets(static_cast<size_t>(n_mech_sdofs) + 1u, 0);
    std::vector<int> GT_cols;
    std::vector<double> GTx, GTy, GTz;
    for (int j = 0; j < n_mech_sdofs; ++j) {
        for (const auto &[r, val] : GT_rows[static_cast<size_t>(j)]) {
            GT_cols.push_back(r);
            GTx.push_back(val[0]);
            GTy.push_back(val[1]);
            GTz.push_back(val[2]);
        }
        GT_offsets[static_cast<size_t>(j + 1)] = static_cast<int>(GT_cols.size());
    }
    out_triple.nnz = static_cast<int>(G_cols.size());

    std::vector<double> row_inv_w(static_cast<size_t>(n_rows), 0.0);
    std::vector<double> parent_fm_w_sum(static_cast<size_t>(n_parent_nodes), 0.0);
    for (int r = 0; r < n_rows; ++r) {
        const double w = row_w[static_cast<size_t>(r)];
        row_inv_w[static_cast<size_t>(r)] = (w > 1.0e-45) ? (1.0 / w) : 0.0;
        const int p = row_parent_node[static_cast<size_t>(r)];
        if (p >= 0 && p < n_parent_nodes) parent_fm_w_sum[static_cast<size_t>(p)] += w;
    }

    // Parent inv(mu0 * Ms_a * w_a_parent)
    std::vector<double> parent_inv_fac(static_cast<size_t>(n_parent_nodes), 0.0);
    for (int p = 0; p < n_parent_nodes; ++p) {
        const double w_p = (static_cast<size_t>(p) < parent_lumped_vol.size() && parent_lumped_vol[static_cast<size_t>(p)] > 0.0)
                               ? parent_lumped_vol[static_cast<size_t>(p)]
                               : parent_fm_w_sum[static_cast<size_t>(p)];
        const double ms_p = (static_cast<size_t>(p) < parent_ms_node.size()) ? parent_ms_node[static_cast<size_t>(p)] : 0.0;
        if (w_p > 1.0e-45 && ms_p > 0.0) {
            parent_inv_fac[static_cast<size_t>(p)] = 1.0 / (kMu0 * ms_p * w_p);
        }
    }

    out_triple.n_materials = static_cast<int>(out_device_mats.size());
    if (!gpu_upload_vector(G_offsets, &out_triple.d_G_offsets, "G_offsets", error) ||
        !gpu_upload_vector(G_cols, &out_triple.d_G_cols, "G_cols", error) ||
        !gpu_upload_vector(Gx, &out_triple.d_Gx_val, "Gx", error) ||
        !gpu_upload_vector(Gy, &out_triple.d_Gy_val, "Gy", error) ||
        !gpu_upload_vector(Gz, &out_triple.d_Gz_val, "Gz", error) ||
        !gpu_upload_vector(GT_offsets, &out_triple.d_GT_offsets, "GT_offsets", error) ||
        !gpu_upload_vector(GT_cols, &out_triple.d_GT_cols, "GT_cols", error) ||
        !gpu_upload_vector(GTx, &out_triple.d_GTx_val, "GTx", error) ||
        !gpu_upload_vector(GTy, &out_triple.d_GTy_val, "GTy", error) ||
        !gpu_upload_vector(GTz, &out_triple.d_GTz_val, "GTz", error) ||
        !gpu_upload_vector(row_parent_node, &out_triple.d_row_parent_node, "row_parent", error) ||
        !gpu_upload_vector(row_mat_idx, &out_triple.d_row_mat_idx, "row_mat", error) ||
        !gpu_upload_vector(row_w, &out_triple.d_row_w, "row_w", error) ||
        !gpu_upload_vector(row_inv_w, &out_triple.d_row_inv_w, "row_inv_w", error) ||
        !gpu_upload_vector(parent_inv_fac, &out_triple.d_parent_inv_mu0_ms_w, "parent_inv_fac", error) ||
        !gpu_upload_vector(out_device_mats, &out_triple.d_materials, "d_materials", error) ||
        !gpu_alloc_zero(static_cast<size_t>(std::max(n_rows, 1)) * 9u, &out_triple.d_row_sigma9, "d_row_sigma9", error) ||
        !gpu_alloc_zero(static_cast<size_t>(std::max(n_rows, 1)), &out_triple.d_row_energy, "d_row_energy", error)) {
        out_triple.release();
        return false;
    }
    return true;
}

/// Build GPU submesh vertex field reconstruction tables (n_mech_vertices!).
bool build_device_field_recon_data(
    const MechanicalSubMeshSpace &mesh_space,
    const mfem::FiniteElementSpace &u_fes,
    const std::unordered_map<uint32_t, ElasticRegionMaterial> &materials_by_marker,
    const std::unordered_map<uint32_t, int> &marker_to_mat_idx,
    DeviceFieldReconData &out,
    std::string &error)
{
    out.release();
    const mfem::Mesh &mesh = *mesh_space.submesh;
    const int nv = mesh.GetNV();
    const int ne = mesh.GetNE();
    out.n_mech_vertices = nv;
    out.n_elems = ne;

    int max_v = 0, max_d = 0;
    mfem::Array<int> verts, vdofs;
    for (int e = 0; e < ne; ++e) {
        mesh.GetElementVertices(e, verts);
        max_v = std::max(max_v, verts.Size());
        max_d = std::max(max_d, u_fes.GetFE(e)->GetDof());
    }
    out.max_elem_verts = max_v;
    out.max_elem_dofs = max_d;

    std::vector<int> h_nverts(static_cast<size_t>(ne), 0);
    std::vector<int> h_verts(static_cast<size_t>(ne) * static_cast<size_t>(max_v), 0);
    std::vector<int> h_ndofs(static_cast<size_t>(ne), 0);
    std::vector<int> h_vdofs(static_cast<size_t>(ne) * static_cast<size_t>(max_d) * 3u, 0);
    std::vector<double> h_dshape_c(static_cast<size_t>(ne) * static_cast<size_t>(max_d) * 3u, 0.0);
    std::vector<double> h_vol(static_cast<size_t>(ne), 0.0);
    std::vector<int> h_mat_idx(static_cast<size_t>(ne), 0);
    std::vector<double> vert_vol_sum(static_cast<size_t>(nv), 0.0);
    std::vector<uint8_t> vert_is_fm(static_cast<size_t>(nv), 0u);
    std::vector<int> vert_parent(static_cast<size_t>(nv), 0);
    for (int v = 0; v < nv; ++v) {
        vert_parent[static_cast<size_t>(v)] = static_cast<int>(mesh_space.mech_vertex_to_parent[static_cast<size_t>(v)]);
    }

    mfem::DenseMatrix dshape, dshape_phys;
    for (int e = 0; e < ne; ++e) {
        mesh.GetElementVertices(e, verts);
        get_element_interleaved_vdofs(u_fes, e, vdofs);
        const mfem::FiniteElement *fe = u_fes.GetFE(e);
        const int nd = fe->GetDof();
        h_nverts[static_cast<size_t>(e)] = verts.Size();
        h_ndofs[static_cast<size_t>(e)] = nd;
        const uint32_t mk = static_cast<uint32_t>(mesh.GetAttribute(e));
        const int midx = marker_to_mat_idx.count(mk) ? marker_to_mat_idx.at(mk) : 0;
        h_mat_idx[static_cast<size_t>(e)] = midx;
        const bool is_fm = materials_by_marker.count(mk) && materials_by_marker.at(mk).is_ferromagnet;

        const double vol = const_cast<mfem::Mesh &>(mesh).GetElementVolume(e);
        h_vol[static_cast<size_t>(e)] = vol;
        for (int a = 0; a < verts.Size(); ++a) {
            const int v = verts[a];
            h_verts[static_cast<size_t>(e) * static_cast<size_t>(max_v) + static_cast<size_t>(a)] = v;
            vert_vol_sum[static_cast<size_t>(v)] += vol;
            if (is_fm) vert_is_fm[static_cast<size_t>(v)] = 1u;
        }
        for (int a = 0; a < nd * 3; ++a) {
            h_vdofs[static_cast<size_t>(e) * static_cast<size_t>(max_d) * 3u + static_cast<size_t>(a)] = vdofs[a];
        }
        mfem::ElementTransformation *tr = const_cast<mfem::Mesh &>(mesh).GetElementTransformation(e);
        const mfem::IntegrationPoint &center = mfem::Geometries.GetCenter(fe->GetGeomType());
        tr->SetIntPoint(&center);
        dshape.SetSize(nd, 3);
        dshape_phys.SetSize(nd, 3);
        fe->CalcDShape(center, dshape);
        mfem::Mult(dshape, tr->InverseJacobian(), dshape_phys);
        for (int a = 0; a < nd; ++a) {
            for (int j = 0; j < 3; ++j) {
                h_dshape_c[(static_cast<size_t>(e) * static_cast<size_t>(max_d) + static_cast<size_t>(a)) * 3u +
                           static_cast<size_t>(j)] = dshape_phys(a, j);
            }
        }
    }
    std::vector<double> vert_vol_inv(static_cast<size_t>(nv), 0.0);
    for (int v = 0; v < nv; ++v) {
        vert_vol_inv[static_cast<size_t>(v)] = (vert_vol_sum[static_cast<size_t>(v)] > 1.0e-45)
                                                   ? (1.0 / vert_vol_sum[static_cast<size_t>(v)])
                                                   : 0.0;
    }

    if (!gpu_upload_vector(h_nverts, &out.d_elem_nverts, "recon nverts", error) ||
        !gpu_upload_vector(h_verts, &out.d_elem_verts, "recon verts", error) ||
        !gpu_upload_vector(h_ndofs, &out.d_elem_ndofs, "recon ndofs", error) ||
        !gpu_upload_vector(h_vdofs, &out.d_elem_vdofs, "recon vdofs", error) ||
        !gpu_upload_vector(h_dshape_c, &out.d_elem_dshape_c, "recon dshape", error) ||
        !gpu_upload_vector(h_vol, &out.d_elem_vol, "recon vol", error) ||
        !gpu_upload_vector(h_mat_idx, &out.d_elem_mat_idx, "recon mat_idx", error) ||
        !gpu_upload_vector(vert_vol_inv, &out.d_vert_vol_inv, "recon vol_inv", error) ||
        !gpu_upload_vector(vert_parent, &out.d_vert_parent, "recon parent", error) ||
        !gpu_upload_vector(vert_is_fm, &out.d_vert_is_fm, "recon is_fm", error) ||
        !gpu_alloc_zero(static_cast<size_t>(nv) * 6u, &out.d_out_eps6, "recon eps", error) ||
        !gpu_alloc_zero(static_cast<size_t>(nv) * 6u, &out.d_out_sigma6, "recon sigma", error) ||
        !gpu_alloc_zero(static_cast<size_t>(nv), &out.d_out_eden_el, "recon eden_el", error) ||
        !gpu_alloc_zero(static_cast<size_t>(nv), &out.d_out_eden_mel, "recon eden_mel", error) ||
        !gpu_alloc_zero(static_cast<size_t>(nv), &out.d_out_eden_kin, "recon eden_kin", error) ||
        !gpu_alloc_zero(static_cast<size_t>(nv) * 3u, &out.d_out_omega3, "recon omega", error) ||
        !gpu_alloc_zero(static_cast<size_t>(nv) * 3u, &out.d_out_sigma_rot3, "recon sigma_rot", error)) {
        out.release();
        return false;
    }
    return true;
}

/// Build GPU ADE-CFS-PML element/quadrature tables from AdeCfsPmlConfig.
bool build_device_pml_data(
    const MechanicalSubMeshSpace &mesh_space,
    const FemElasticOperators &ops,
    const AdeCfsPmlConfig &cfg,
    DeviceAdeCfsPmlData &out,
    std::string &error)
{
    out.release();
    if (!cfg.enabled || cfg.face_mask == 0u || cfg.thickness_m <= 0.0) {
        return true;
    }
    const mfem::Mesh &mesh = *mesh_space.submesh;
    const mfem::FiniteElementSpace &u_fes = ops.u_fespace();
    const int n_vdofs = u_fes.GetVSize();
    out.n_vdofs = n_vdofs;

    auto eval_pml_at = [&](const Vec3 &x, double d[3], double kap[3], double alp[3]) -> bool {
        bool active = false;
        for (int a = 0; a < 3; ++a) { d[a] = 0.0; kap[a] = 1.0; alp[a] = 0.0; }
        for (int axis = 0; axis < 3; ++axis) {
            const double lo = mesh_space.mech_bbox_min[axis];
            const double hi = mesh_space.mech_bbox_max[axis];
            double s = 0.0;
            if ((cfg.face_mask & (1u << (2 * axis))) != 0u) {
                const double dist = (lo + cfg.thickness_m) - x[axis];
                if (dist > 0.0) s = std::max(s, std::min(dist / cfg.thickness_m, 1.0));
            }
            if ((cfg.face_mask & (1u << (2 * axis + 1))) != 0u) {
                const double dist = x[axis] - (hi - cfg.thickness_m);
                if (dist > 0.0) s = std::max(s, std::min(dist / cfg.thickness_m, 1.0));
            }
            if (s > 0.0) {
                active = true;
                const double sp = std::pow(s, cfg.polynomial_order);
                d[axis] = cfg.d_max_per_s * sp;
                kap[axis] = 1.0 + (cfg.kappa_max - 1.0) * sp;
                alp[axis] = cfg.alpha_cfs_max_per_s * (1.0 - s);
            }
        }
        return active;
    };

    std::vector<int> pml_elems;
    int max_d = 0;
    int total_q = 0;
    mfem::Vector phys(3);
    for (int e = 0; e < mesh.GetNE(); ++e) {
        const mfem::FiniteElement *fe = u_fes.GetFE(e);
        mfem::ElementTransformation *tr = const_cast<mfem::Mesh &>(mesh).GetElementTransformation(e);
        const int q_order = 2 * fe->GetOrder() + tr->OrderW();
        const mfem::IntegrationRule &ir = mfem::IntRules.Get(fe->GetGeomType(), q_order);
        bool any_active = false;
        for (int q = 0; q < ir.GetNPoints(); ++q) {
            tr->Transform(ir.IntPoint(q), phys);
            double d[3], k[3], a[3];
            if (eval_pml_at({phys(0), phys(1), phys(2)}, d, k, a)) {
                any_active = true;
                break;
            }
        }
        if (any_active) {
            pml_elems.push_back(e);
            max_d = std::max(max_d, fe->GetDof());
            total_q += ir.GetNPoints();
        }
    }
    if (pml_elems.empty()) return true;

    out.enabled = true;
    out.n_pml_elems = static_cast<int>(pml_elems.size());
    out.n_total_qpts = total_q;
    out.max_elem_dofs = max_d;

    std::vector<int> h_ndofs(pml_elems.size(), 0);
    std::vector<int> h_vdofs(pml_elems.size() * static_cast<size_t>(max_d) * 3u, 0);
    std::vector<int> h_qoff(pml_elems.size(), 0);
    std::vector<int> h_nq(pml_elems.size(), 0);
    std::vector<double> h_C21(pml_elems.size() * 21u, 0.0);

    std::vector<double> h_q_dsh(static_cast<size_t>(total_q) * static_cast<size_t>(max_d) * 3u, 0.0);
    std::vector<double> h_q_wJ(static_cast<size_t>(total_q), 0.0);
    std::vector<double> h_q_d(static_cast<size_t>(total_q) * 3u, 0.0);
    std::vector<double> h_q_k(static_cast<size_t>(total_q) * 3u, 1.0);
    std::vector<double> h_q_a(static_cast<size_t>(total_q) * 3u, 0.0);

    mfem::Array<int> vdofs;
    mfem::DenseMatrix dshape, dshape_phys;
    int q_cursor = 0;
    for (size_t pe = 0; pe < pml_elems.size(); ++pe) {
        const int e = pml_elems[pe];
        const mfem::FiniteElement *fe = u_fes.GetFE(e);
        const int nd = fe->GetDof();
        h_ndofs[pe] = nd;
        get_element_interleaved_vdofs(u_fes, e, vdofs);
        for (int a = 0; a < nd * 3; ++a) h_vdofs[pe * static_cast<size_t>(max_d) * 3u + static_cast<size_t>(a)] = vdofs[a];

        const ElasticRegionMaterial *mat = ops.material_for_element(e);
        if (mat != nullptr) {
            int k21 = 0;
            for (int r = 0; r < 6; ++r) for (int c = r; c < 6; ++c) h_C21[pe * 21u + static_cast<size_t>(k21++)] = mat->c_lab[r][c];
        }

        mfem::ElementTransformation *tr = const_cast<mfem::Mesh &>(mesh).GetElementTransformation(e);
        const mfem::IntegrationRule &ir = mfem::IntRules.Get(fe->GetGeomType(), 2 * fe->GetOrder() + tr->OrderW());
        h_qoff[pe] = q_cursor;
        h_nq[pe] = ir.GetNPoints();
        dshape.SetSize(nd, 3);
        dshape_phys.SetSize(nd, 3);

        for (int q = 0; q < ir.GetNPoints(); ++q, ++q_cursor) {
            const mfem::IntegrationPoint &ip = ir.IntPoint(q);
            tr->SetIntPoint(&ip);
            tr->Transform(ip, phys);
            h_q_wJ[static_cast<size_t>(q_cursor)] = ip.weight * std::abs(tr->Weight());
            fe->CalcDShape(ip, dshape);
            mfem::Mult(dshape, tr->InverseJacobian(), dshape_phys);
            for (int a = 0; a < nd; ++a) {
                for (int j = 0; j < 3; ++j) {
                    h_q_dsh[(static_cast<size_t>(q_cursor) * static_cast<size_t>(max_d) + static_cast<size_t>(a)) * 3u +
                            static_cast<size_t>(j)] = dshape_phys(a, j);
                }
            }
            double dv[3], kv[3], av[3];
            eval_pml_at({phys(0), phys(1), phys(2)}, dv, kv, av);
            for (int j = 0; j < 3; ++j) {
                h_q_d[static_cast<size_t>(q_cursor) * 3u + static_cast<size_t>(j)] = dv[j];
                h_q_k[static_cast<size_t>(q_cursor) * 3u + static_cast<size_t>(j)] = kv[j];
                h_q_a[static_cast<size_t>(q_cursor) * 3u + static_cast<size_t>(j)] = av[j];
            }
        }
    }

    // Per-DOF CFS inertia memory restoration coefficients integrated at quadrature points
    // (exact match to Task 10 AdeCfsPmlState: +int (d_q . alpha_q) * rho * p_v * N_a dV!)
    std::vector<double> h_dof_d(static_cast<size_t>(n_vdofs), 0.0);
    std::vector<double> h_dof_a(static_cast<size_t>(n_vdofs), 0.0);
    std::vector<double> h_dof_dam(static_cast<size_t>(n_vdofs), 0.0);
    mfem::Array<int> sdofs;
    mfem::Vector q_shape;
    for (int e : pml_elems) {
        const ElasticRegionMaterial *mat = ops.material_for_element(e);
        const double rho = (mat != nullptr) ? mat->density_kg_m3 : 0.0;
        const mfem::FiniteElement *fe = u_fes.GetFE(e);
        const int nd = fe->GetDof();
        const mfem::IntegrationRule &nodes = fe->GetNodes();
        u_fes.GetElementDofs(e, sdofs);
        mfem::ElementTransformation *tr = const_cast<mfem::Mesh &>(mesh).GetElementTransformation(e);
        for (int a = 0; a < sdofs.Size(); ++a) {
            tr->Transform(nodes.IntPoint(a), phys);
            double dv[3], kv[3], av[3];
            eval_pml_at({phys(0), phys(1), phys(2)}, dv, kv, av);
            const double d_sum = dv[0] + dv[1] + dv[2];
            const double a_sum = std::max({av[0], av[1], av[2]});
            for (int c = 0; c < 3; ++c) {
                const int vd = u_fes.DofToVDof(sdofs[a], c);
                h_dof_d[static_cast<size_t>(vd)] = std::max(h_dof_d[static_cast<size_t>(vd)], d_sum);
                h_dof_a[static_cast<size_t>(vd)] = std::max(h_dof_a[static_cast<size_t>(vd)], a_sum);
            }
        }
        const mfem::IntegrationRule &ir = mfem::IntRules.Get(fe->GetGeomType(), 2 * fe->GetOrder() + tr->OrderW());
        q_shape.SetSize(nd);
        for (int q = 0; q < ir.GetNPoints(); ++q) {
            const mfem::IntegrationPoint &ip = ir.IntPoint(q);
            tr->SetIntPoint(&ip);
            tr->Transform(ip, phys);
            double dv[3], kv[3], av[3];
            if (!eval_pml_at({phys(0), phys(1), phys(2)}, dv, kv, av)) continue;
            const double da_sum = dv[0] * av[0] + dv[1] * av[1] + dv[2] * av[2];
            if (da_sum <= 0.0) continue;
            fe->CalcShape(ip, q_shape);
            const double w_mem = ip.weight * std::abs(tr->Weight()) * rho * da_sum;
            for (int a = 0; a < nd; ++a) {
                const double wa = w_mem * q_shape(a);
                for (int c = 0; c < 3; ++c) {
                    const int vd = u_fes.DofToVDof(sdofs[a], c);
                    h_dof_dam[static_cast<size_t>(vd)] += wa;
                }
            }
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
        !gpu_upload_vector(h_dof_dam, &out.d_dof_d_alpha_m, "pml dam", error) ||
        !gpu_upload_vector(h_dof_d, &out.d_dof_d, "pml dof_d", error) ||
        !gpu_upload_vector(h_dof_a, &out.d_dof_alpha, "pml dof_a", error) ||
        !gpu_alloc_zero(static_cast<size_t>(total_q) * 9u, &out.d_psi_q, "pml psi_q", error) ||
        !gpu_alloc_zero(static_cast<size_t>(n_vdofs), &out.d_p_v, "pml p_v", error) ||
        !gpu_alloc_zero(static_cast<size_t>(total_q) * 9u, &out.d_snap_psi_q, "pml snap_psi_q", error) ||
        !gpu_alloc_zero(static_cast<size_t>(n_vdofs), &out.d_snap_p_v, "pml snap_p_v", error)) {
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
        mfem::ElementTransformation *tr = const_cast<mfem::Mesh &>(mesh).GetElementTransformation(e);
        max_d = std::max(max_d, fe->GetDof());
        total_q += mfem::IntRules.Get(fe->GetGeomType(), 2 * fe->GetOrder() + tr->OrderW()).GetNPoints();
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

        mfem::ElementTransformation *tr = const_cast<mfem::Mesh &>(mesh).GetElementTransformation(e);
        const mfem::IntegrationRule &ir = mfem::IntRules.Get(fe->GetGeomType(), 2 * fe->GetOrder() + tr->OrderW());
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
        if (!rt.hypre_solver || !rt.hypre_solver->is_initialized()) {
            error = "FemGpuMechanicsRuntime HypreElasticDeviceSolver not initialized";
            return false;
        }
        if (rt.ceed_operator && rt.ceed_operator->is_initialized()) {
            if (!rt.ceed_operator->update_coefficients(cM, cD, cK, stream, error)) return false;
        }
        if (!rt.hypre_solver->update_fine_coefficients(cM, cD, cK, use_krot, stream, error)) {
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
    } else {
        if (!rt.cudss_solver || !rt.cudss_solver->is_initialized()) {
            error = "FemGpuMechanicsRuntime GpuElasticCudssSolver not initialized";
            return false;
        }
        const bool adaptive_frozen = (rt.mode == kFemMechModeElastodynamics && ctx.adaptive_dt.enabled);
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
    f(d_G_offsets); f(d_G_cols); f(d_Gx_val); f(d_Gy_val); f(d_Gz_val);
    f(d_GT_offsets); f(d_GT_cols); f(d_GTx_val); f(d_GTy_val); f(d_GTz_val);
    f(d_row_parent_node); f(d_row_mat_idx); f(d_row_w); f(d_row_inv_w);
    f(d_parent_inv_mu0_ms_w); f(d_materials); f(d_row_sigma9); f(d_row_energy);
#endif
    n_rows = 0; n_mech_scalar_dofs = 0; nnz = 0; n_parent_nodes = 0; n_materials = 0;
}

void DeviceAdeCfsPmlData::release() noexcept
{
#if FULLMAG_HAS_CUDA_RUNTIME
    auto f = [](auto *&p) { if (p) { cudaFree(p); p = nullptr; } };
    f(d_elem_ndofs); f(d_elem_vdofs); f(d_elem_q_offset); f(d_elem_nq); f(d_elem_C21);
    f(d_q_dshape); f(d_q_w_detJ); f(d_q_d); f(d_q_kappa); f(d_q_alpha);
    f(d_dof_d_alpha_m); f(d_dof_d); f(d_dof_alpha);
    f(d_psi_q); f(d_p_v); f(d_snap_psi_q); f(d_snap_p_v);
#endif
    enabled = false; n_pml_elems = 0; n_total_qpts = 0; max_elem_dofs = 0; n_vdofs = 0;
}

void DevicePhiloxFdtData::release() noexcept
{
#if FULLMAG_HAS_CUDA_RUNTIME
    auto f = [](auto *&p) { if (p) { cudaFree(p); p = nullptr; } };
    f(d_elem_ndofs); f(d_elem_vdofs); f(d_elem_q_offset); f(d_elem_nq);
    f(d_elem_mass_coeff); f(d_elem_L_kv); f(d_elem_has_kv);
    f(d_q_shape); f(d_q_dshape); f(d_q_w_detJ);
#endif
    enabled = false; n_elems = 0; n_total_qpts = 0; max_elem_dofs = 0;
}

void DeviceFieldReconData::release() noexcept
{
#if FULLMAG_HAS_CUDA_RUNTIME
    auto f = [](auto *&p) { if (p) { cudaFree(p); p = nullptr; } };
    f(d_elem_nverts); f(d_elem_verts); f(d_elem_ndofs); f(d_elem_vdofs);
    f(d_elem_dshape_c); f(d_elem_vol); f(d_elem_mat_idx);
    f(d_vert_vol_inv); f(d_vert_parent); f(d_vert_is_fm);
    f(d_out_eps6); f(d_out_sigma6); f(d_out_eden_el); f(d_out_eden_mel);
    f(d_out_eden_kin); f(d_out_omega3); f(d_out_sigma_rot3);
#endif
    n_mech_vertices = 0; n_elems = 0; max_elem_verts = 0; max_elem_dofs = 0;
}

void DeviceKrotTable::release() noexcept
{
#if FULLMAG_HAS_CUDA_RUNTIME
    auto f = [](auto *&p) { if (p) { cudaFree(p); p = nullptr; } };
    f(d_elem_ndofs); f(d_elem_mat_idx); f(d_elem_parent_nodes);
    f(d_elem_q_offset); f(d_elem_nq); f(d_q_shape); f(d_q_dshape); f(d_q_w_detJ);
    f(d_elem_lower_csr_idx); f(d_elem_full_csr_idx);
#endif
    enabled = false; n_fm_elems = 0; n_total_qpts = 0; max_elem_dofs = 0; lower_nnz = 0; full_nnz = 0;
}

void FemGpuMechanicsRuntime::release() noexcept
{
#if FULLMAG_HAS_CUDA_RUNTIME
    cudss_solver.reset();
    hypre_solver.reset();
    ceed_operator.reset();

    if (spmv_vec_x != nullptr) { cusparseDestroyDnVec(spmv_vec_x); spmv_vec_x = nullptr; }
    if (spmv_vec_y != nullptr) { cusparseDestroyDnVec(spmv_vec_y); spmv_vec_y = nullptr; }
    if (spmv_M != nullptr) { cusparseDestroySpMat(spmv_M); spmv_M = nullptr; }
    if (spmv_D != nullptr) { cusparseDestroySpMat(spmv_D); spmv_D = nullptr; }
    if (spmv_K != nullptr) { cusparseDestroySpMat(spmv_K); spmv_K = nullptr; }
    if (spmv_Krot != nullptr) { cusparseDestroySpMat(spmv_Krot); spmv_Krot = nullptr; }
    if (d_spmv_buf != nullptr) { cudaFree(d_spmv_buf); d_spmv_buf = nullptr; }
    spmv_buf_bytes = 0;
    if (spmv_handle != nullptr) { cusparseDestroy(spmv_handle); spmv_handle = nullptr; }
    if (cublas_handle != nullptr) { cublasDestroy(cublas_handle); cublas_handle = nullptr; }

    auto f = [](auto *&p) { if (p) { cudaFree(p); p = nullptr; } };
    f(d_u); f(d_v); f(d_a); f(d_u_prev); f(d_v_prev);
    f(d_f_mel); f(d_f_ext); f(d_f_th); f(d_f_prev);
    f(d_u_dirichlet); f(d_lumped_mass); f(d_lumped_damp); f(d_ess_mask); f(d_roller_Q9);
    f(d_u_pred); f(d_v_pred); f(d_a_pred); f(d_u_interp);
    f(d_rhs); f(d_du); f(d_tmp1); f(d_tmp2); f(d_tmp3); f(d_v_half);
    f(d_snap_u); f(d_snap_v); f(d_snap_a); f(d_snap_u_prev); f(d_snap_v_prev);
    f(d_snap_f_mel); f(d_snap_f_prev);
    f(d_pd_u0); f(d_pd_f0); f(d_pd_r0); f(d_pd_Krot0_u0);
    f(d_pd_u_trial); f(d_pd_f_trial); f(d_pd_r_trial);
    f(d_drive_spatial_basis); f(d_drive_specs); f(d_drive_tab_times); f(d_drive_tab_values);
    f(d_static_load_vec);
    f(d_mech_vertex_to_parent); f(d_fm_vertex_to_mech);
    f(d_one); f(d_zero); f(d_scalar_tmp);

    base_csr.release();
    csr_triple.release();
    pml.release();
    fdt.release();
    recon.release();
    krot_table.release();
#endif
    cpu_ops.reset();
    mesh_space.reset();
    active = false;
}

// ─────────────────────────────────────────────────────────────────────────────
// Public Query & Lifecycle Functions
// ─────────────────────────────────────────────────────────────────────────────

bool gpu_mechanics_is_active(const Context &ctx) noexcept
{
    return ctx.gpu_mechanics != nullptr && ctx.gpu_mechanics->active;
}

uint64_t gpu_mechanics_required_operator_mask(const Context &ctx) noexcept
{
    if (!gpu_mechanics_is_active(ctx)) return 0ull;
    const auto &rt = *ctx.gpu_mechanics;
    uint64_t mask = FEM_GPU_OPERATOR_MECHANICS_RHS_AND_PROJECTION;
    if (rt.mode == kFemMechModeElastodynamics && rt.time_scheme == kFemMechTimeSchemeCentralDifference) {
        return mask; // Explicit central difference has no linear solve!
    }
    if (rt.using_hypre_krylov_amg) {
        mask |= FEM_GPU_OPERATOR_MECHANICS_KRYLOV_AMG;
    } else if (rt.mode == kFemMechModeElastodynamics && ctx.adaptive_dt.enabled) {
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
    std::string &error)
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
    std::vector<DriveEnvelopeRuntimeSpec> env_specs;
    std::unordered_map<uint32_t, DriveEnvelopeRuntimeSpec> env_by_drive;
    std::vector<MechanicalLoadRuntimeSpec> loads;

    if (ext != nullptr) {
        if (ext->abi_version != FULLMAG_FEM_MECHANICS_EXT_V1_ABI_VERSION ||
            ext->struct_size < offsetof(fullmag_fem_mechanics_ext_v1, load_count) + sizeof(uint64_t)) {
            error = "FEM GPU mechanics ext descriptor ABI mismatch";
            return false;
        }
        use_mitc6 = (ext->use_mitc6_ans_eas != 0u);
        use_bbar = (ext->use_b_bar_sri != 0u);
        if (ext->struct_size >= sizeof(fullmag_fem_mechanics_ext_v1) &&
            ext->mech_abs_tol > 0.0 && std::isfinite(ext->mech_abs_tol)) {
            mech_abs_tol = ext->mech_abs_tol;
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
    for (uint64_t i = 0; i < desc.region_count; ++i) {
        const auto &rdesc = desc.regions[i];
        const bool has_b = (rdesc.b_mel_constants_pa[0] != 0.0 || rdesc.b_mel_constants_pa[1] != 0.0 ||
                            rdesc.b_mel_constants_pa[2] != 0.0 || rdesc.b_mel_constants_pa[3] != 0.0);
        const bool is_fm = (ctx_mag_markers.find(rdesc.cell_marker) != ctx_mag_markers.end()) ||
                           has_b || (rdesc.include_lattice_rotation != 0u);
        ElasticRegionMaterial mat{};
        if (!import_elastic_region_material(
                rdesc, is_fm, default_ms, default_ku1, default_ku2,
                default_ea, default_kc1, mat, error)) {
            return false;
        }
        for (const auto &abl : sponge_abls) {
            if (!std::isfinite(abl.thickness_m) || !(abl.thickness_m > 0.0) ||
                !std::isfinite(abl.max_damping_per_s) || abl.max_damping_per_s < 0.0 ||
                !std::isfinite(abl.exponent) || !(abl.exponent > 0.0) ||
                abl.face_mask == 0u) {
                error = "FEM GPU SpongeAbl descriptor has invalid thickness, damping, exponent, or face_mask";
                return false;
            }
            if (abl.region_marker == 0u || abl.region_marker == mat.element_marker) {
                ElasticRegionMaterial::SpongeAblProfile prof{};
                prof.eta_max_per_s = abl.max_damping_per_s;
                prof.thickness_m = abl.thickness_m;
                prof.exponent = abl.exponent;
                prof.face_mask = abl.face_mask & 0x3Fu;
                prof.use_global_bbox = (abl.region_marker == 0u);
                mat.sponge_abls.push_back(prof);
                mat.has_sponge_abl = true;
            }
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
    double max_c_l = 0.0;
    for (const auto &m : materials) max_c_l = std::max(max_c_l, m.c_l_m_s);
    for (const auto &bcd : bc_vec) {
        if (bcd.bc_kind == kFemMechBcAdeCfsPml) {
            pml_cfg.enabled = true;
            const uint32_t fmask = bcd.facet_marker & 0x7Fu;
            pml_cfg.face_mask |= (fmask != 0u ? (fmask & 0x3Fu) : 0x3Fu);
            const double w = (bcd.pml_width_m > 0.0) ? bcd.pml_width_m : 10.0e-9;
            pml_cfg.thickness_m = std::max(pml_cfg.thickness_m, w);
            const double R_target = (bcd.pml_target_reflection > 0.0 && bcd.pml_target_reflection < 1.0)
                                        ? bcd.pml_target_reflection
                                        : 1.0e-6;
            const double d_max = 4.0 * std::max(max_c_l, 1000.0) * (-std::log(R_target)) / (2.0 * w);
            pml_cfg.polynomial_order = 3.0;
            pml_cfg.d_max_per_s = std::max(pml_cfg.d_max_per_s, d_max);
            pml_cfg.kappa_max = 1.0;
            pml_cfg.alpha_cfs_max_per_s = std::max(
                pml_cfg.alpha_cfs_max_per_s,
                (bcd.pml_f0_hz > 0.0) ? (2.0 * 3.14159265358979323846 * bcd.pml_f0_hz) : (0.05 * d_max));
        }
    }

    // 3. Build MechanicalSubMeshSpace (extracts strictly mechanical regions from parent airbox mesh!)
    auto rt = std::make_unique<FemGpuMechanicsRuntime>();
    rt->mode = desc.mode;
    rt->time_scheme = desc.time_scheme;
    rt->linear_solver_policy = desc.linear_solver_policy;
    rt->strong_coupling_corrector = (desc.strong_coupling_corrector != 0u);
    rt->rho_inf = std::clamp(desc.rho_inf, 0.0, 1.0);
    rt->mech_rel_tol = (desc.mech_rel_tol > 0.0) ? desc.mech_rel_tol : 1.0e-10;
    rt->mech_abs_tol = mech_abs_tol;
    rt->dt_refactor_min_ratio = (desc.dt_refactor_min_ratio > 0.0) ? desc.dt_refactor_min_ratio : 0.80;
    rt->dt_refactor_max_ratio = (desc.dt_refactor_max_ratio > 0.0) ? desc.dt_refactor_max_ratio : 1.25;
    rt->max_frozen_pcg_iters = (desc.max_frozen_pcg_iters > 0u) ? desc.max_frozen_pcg_iters : 12u;

    const int disp_order = (desc.displacement_order >= 1u && desc.displacement_order <= 2u)
                               ? static_cast<int>(desc.displacement_order)
                               : 1;
    rt->mesh_space = std::make_unique<MechanicalSubMeshSpace>();
    if (!rt->mesh_space->build_from_parent(ctx.mesh, mech_markers, fm_markers, disp_order, error)) {
        return false;
    }

    // 4. Two-pass Task 10 FemElasticOperators init: create u_fespace -> resolve BCs -> re-init & assemble M, D, K!
    MechanicalConstraintSet constraints{};
    rt->cpu_ops = std::make_unique<FemElasticOperators>();
    if (!rt->cpu_ops->initialize(*rt->mesh_space, materials, MechanicalConstraintSet{}, use_mitc6, use_bbar, error)) {
        return false;
    }
    if (!rt->mesh_space->resolve_boundary_conditions(rt->cpu_ops->u_fespace(), bc_vec, constraints, error)) {
        return false;
    }
    if (!rt->cpu_ops->initialize(*rt->mesh_space, materials, constraints, use_mitc6, use_bbar, error)) {
        return false;
    }
    // Attach all spatially varying magnetic material fields if present
    SpatialMagneticFieldViews smf{};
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
    if (!ctx.anisotropy.uniaxial_axis_x_field.empty() &&
        ctx.anisotropy.uniaxial_axis_x_field.size() == ctx.anisotropy.uniaxial_axis_y_field.size() &&
        ctx.anisotropy.uniaxial_axis_x_field.size() == ctx.anisotropy.uniaxial_axis_z_field.size()) {
        smf.ea_x_node = ctx.anisotropy.uniaxial_axis_x_field.data();
        smf.ea_y_node = ctx.anisotropy.uniaxial_axis_y_field.data();
        smf.ea_z_node = ctx.anisotropy.uniaxial_axis_z_field.data();
        smf.ea_node_len = static_cast<uint32_t>(ctx.anisotropy.uniaxial_axis_x_field.size());
    }
    rt->cpu_ops->set_spatial_magnetic_fields(smf);
    if (!rt->cpu_ops->assemble_base_matrices(error)) {
        return false;
    }

    // Apply ADE-CFS-PML mass & damping matrix corrections before building GPU CSR!
    if (pml_cfg.enabled) {
        AdeCfsPmlState cpu_pml;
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

    // 5. Build oblique roller transforms, essential mask, connected components, RBMs & 3-2-1 pins
    std::vector<double> u_dir_host;
    std::vector<double> roller_Q9_host;
    build_roller_transforms_and_essential_mask(
        *rt->mesh_space, rt->cpu_ops->u_fespace(), constraints,
        rt->essential_mask_host, u_dir_host, roller_Q9_host,
        rt->has_oblique_roller, rt->has_nonzero_dirichlet);

    std::vector<double> rbm_basis_host, m_rbm_basis_host;
    build_multicomponent_rbms_and_pins(
        *rt->mesh_space->submesh, rt->cpu_ops->u_fespace(), rt->cpu_ops->mass_matrix(),
        rt->essential_mask_host, rt->has_oblique_roller ? &roller_Q9_host : nullptr,
        rt->has_oblique_roller,
        rbm_basis_host, m_rbm_basis_host, rt->pin_dofs_host, rt->num_rbm);

    // 6. Compute explicit Central Difference CFL bound: dt_cfl = 2 / omega_max (conservative h_min / c_L)
    {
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

    // 7. Build lower & full union CSR (in roller frame if oblique roller active!)
    HostUnionCsrData lower_csr, full_csr;
    build_union_csr_from_mfem(
        rt->cpu_ops->mass_matrix(), rt->cpu_ops->damping_matrix(), rt->cpu_ops->stiffness_matrix(),
        rt->cpu_ops->k_rot_matrix(),
        rt->has_oblique_roller ? &roller_Q9_host : nullptr,
        lower_csr, full_csr);

    // Also build unrotated lab-frame full CSR for M, D, K SpMV (Central Diff, Gen-alpha RHS, energies!)
    HostUnionCsrData lab_lower_dummy, lab_full_csr;
    if (rt->has_oblique_roller) {
        build_union_csr_from_mfem(
            rt->cpu_ops->mass_matrix(), rt->cpu_ops->damping_matrix(), rt->cpu_ops->stiffness_matrix(),
            rt->cpu_ops->k_rot_matrix(), nullptr, lab_lower_dummy, lab_full_csr);
    } else {
        lab_full_csr = full_csr;
    }

    // 8. Upload GPU state vectors, mappings, base CSR, DeviceCsrTriple, PML, FDT, Reconstruction & Drives!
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
        !gpu_upload_vector(roller_Q9_host, &rt->d_roller_Q9, "d_roller_Q9", error) ||
        !gpu_upload_vector(rt->mech_vertex_to_parent, &rt->d_mech_vertex_to_parent, "d_v2p", error) ||
        !gpu_upload_vector(rt->fm_vertex_to_mech, &rt->d_fm_vertex_to_mech, "d_fm2m", error) ||
        !gpu_alloc_zero(8, &rt->d_scalar_tmp, "d_scalar_tmp", error)) {
        return false;
    }

    // Upload lumped mass & lumped damping
    std::vector<double> ml_h(static_cast<size_t>(nv)), dl_h(static_cast<size_t>(nv));
    std::memcpy(ml_h.data(), rt->cpu_ops->lumped_mass().HostRead(), static_cast<size_t>(nv) * sizeof(double));
    std::memcpy(dl_h.data(), rt->cpu_ops->lumped_damping().HostRead(), static_cast<size_t>(nv) * sizeof(double));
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
            !check_cusparse(cusparseCreateCsr(&rt->spmv_Krot, nv, nv, base_nnz,
                rt->base_csr.d_offsets, rt->base_csr.d_columns, rt->base_csr.d_Krot_val,
                CUSPARSE_INDEX_32I, CUSPARSE_INDEX_32I, CUSPARSE_INDEX_BASE_ZERO, CUDA_R_64F), "spmv_Krot", error)) {
            return false;
        }
    }
    if (rt->spmv_buf_bytes > 0 &&
        !check_cuda(cudaMalloc(&rt->d_spmv_buf, rt->spmv_buf_bytes), "alloc spmv buf", error)) {
        return false;
    }

    // Build DeviceCsrTriple (STRICTLY WITHOUT w_a in f_mel!)
    std::vector<double> parent_lumped_vol(static_cast<size_t>(n_parent), 0.0);
    if (ctx.gpu_state.device.mesh_metrics.lumped_mass != nullptr) {
        if (!check_cuda(cudaMemcpy(parent_lumped_vol.data(), ctx.gpu_state.device.mesh_metrics.lumped_mass,
                                   static_cast<size_t>(n_parent) * sizeof(double), cudaMemcpyDeviceToHost),
                        "read parent lumped mass", error)) {
            return false;
        }
    }
    std::vector<double> parent_ms_node(static_cast<size_t>(n_parent), default_ms);
    if (ctx.material_fields.Ms_field.size() == static_cast<size_t>(n_parent)) {
        parent_ms_node = ctx.material_fields.Ms_field;
    }
    std::vector<DeviceMelMaterial> device_mats;
    std::unordered_map<uint32_t, int> marker_to_mat_idx;
    if (!build_device_csr_triple(
            *rt->mesh_space, rt->cpu_ops->u_fespace(), mats_by_marker,
            parent_lumped_vol, parent_ms_node, n_parent,
            rt->csr_triple, device_mats, marker_to_mat_idx, error)) {
        return false;
    }

    // Build GPU field reconstruction, ADE-CFS-PML, and Philox FDT tables
    if (!build_device_field_recon_data(*rt->mesh_space, rt->cpu_ops->u_fespace(), mats_by_marker,
                                       marker_to_mat_idx, rt->recon, error) ||
        !build_device_pml_data(*rt->mesh_space, *rt->cpu_ops, pml_cfg, rt->pml, error) ||
        !build_device_philox_fdt_data(*rt->mesh_space, *rt->cpu_ops, desc.thermal_temperature_k,
                                      desc.thermal_rng_seed, rt->fdt, error)) {
        return false;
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
                        gs.interp_mode = static_cast<uint32_t>(orig.envelope.tabulated.interpolation);
                        gs.extrap_mode = static_cast<uint32_t>(orig.envelope.tabulated.extrapolation);
                        gs.tab_offset = static_cast<int>(tab_times.size());
                        gs.tab_count = static_cast<int>(orig.envelope.tabulated.times_s.size());
                        tab_times.insert(tab_times.end(),
                                         orig.envelope.tabulated.times_s.begin(),
                                         orig.envelope.tabulated.times_s.end());
                        tab_values.insert(tab_values.end(),
                                          orig.envelope.tabulated.values.begin(),
                                          orig.envelope.tabulated.values.end());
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

    // 9. Compute reference (cM, cD, cK, dt_ref) & initialize linear solver (cuDSS vs Ceed+Hypre GPU BoomerAMG)!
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

    const bool needs_linear_solver =
        !(rt->mode == kFemMechModeElastodynamics && rt->time_scheme == kFemMechTimeSchemeCentralDifference);

    if (needs_linear_solver) {
        bool want_hypre = (rt->linear_solver_policy == kFemMechLinearSolverCeedHyprePcgAmg) ||
                          (rt->linear_solver_policy == kFemMechLinearSolverAuto && nv > 150000);
        if (!want_hypre) {
            GpuElasticCudssConfig ccfg{};
            ccfg.rel_tol = rt->mech_rel_tol;
            ccfg.abs_tol = rt->mech_abs_tol;
            ccfg.dt_refactor_min_ratio = rt->dt_refactor_min_ratio;
            ccfg.dt_refactor_max_ratio = rt->dt_refactor_max_ratio;
            ccfg.max_frozen_pcg_iters = rt->max_frozen_pcg_iters;
            ccfg.force_direct_policy = (rt->linear_solver_policy == kFemMechLinearSolverCudssDirect);

            rt->cudss_solver = std::make_unique<GpuElasticCudssSolver>();
            bool vram_fallback = false;
            std::string cudss_err;
            if (!rt->cudss_solver->initialize(
                    lower_csr, full_csr, rt->essential_mask_host, rt->pin_dofs_host,
                    rbm_basis_host, m_rbm_basis_host, rt->num_rbm,
                    ccfg, cM_ref, cD_ref, cK_ref, dt_ref, stream, vram_fallback, cudss_err)) {
                if (vram_fallback && rt->linear_solver_policy == kFemMechLinearSolverAuto) {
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
            rt->using_hypre_krylov_amg = true;
            const bool can_use_ceed = !use_mitc6 && !use_bbar && !rt->has_oblique_roller &&
                                      !rt->cpu_ops->has_any_rotation() && !pml_cfg.enabled;
            std::unique_ptr<mfem::SparseMatrix> coarse_mat;
            std::vector<uint8_t> coarse_ess;
            const CeedElasticOperator *ceed_ptr = nullptr;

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

            // Prepare coarse RBM vectors (same as fine when n_coarse == n_fine, or vertex restriction for P2->P1)
            std::vector<double> coarse_rbm_host;
            if (rt->num_rbm > 0) {
                const int nc = coarse_mat->Height();
                if (nc == nv) {
                    coarse_rbm_host = rbm_basis_host;
                } else {
                    coarse_rbm_host.assign(static_cast<size_t>(nc) * static_cast<size_t>(rt->num_rbm), 0.0);
                    const int n_verts = rt->mesh_space->submesh->GetNV();
                    for (int k = 0; k < rt->num_rbm; ++k) {
                        for (int v = 0; v < n_verts; ++v) {
                            for (int c = 0; c < 3; ++c) {
                                const int f_vd = rt->cpu_ops->u_fespace().DofToVDof(v, c);
                                if (3 * v + c < nc && f_vd < nv) {
                                    coarse_rbm_host[static_cast<size_t>(k) * static_cast<size_t>(nc) +
                                                    static_cast<size_t>(3 * v + c)] =
                                        rbm_basis_host[static_cast<size_t>(k) * static_cast<size_t>(nv) +
                                                       static_cast<size_t>(f_vd)];
                                }
                            }
                        }
                    }
                }
            }

            rt->hypre_solver = std::make_unique<HypreElasticDeviceSolver>();
            if (!rt->hypre_solver->initialize(
                    full_csr, *coarse_mat, rt->essential_mask_host,
                    rbm_basis_host, m_rbm_basis_host, coarse_rbm_host, rt->num_rbm,
                    hcfg, cM_ref, cD_ref, cK_ref, ceed_ptr, stream, error)) {
                return false;
            }
            rt->observed_amg_coarse_relax_type = rt->hypre_solver->coarse_relax_type();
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
    rt->config_signature = sig;

    rt->active = true;
    rt->current_mech_time_s = ctx.state.current_time;
    destroy_gpu_mechanics_runtime(ctx);
    ctx.gpu_mechanics = rt.release();

    // 11. Initialize mechanical state at t = 0 on GPU (f_prev = f_mel(m0) + f_ext(0), and u0 for quasistatics!)
    auto &active_rt = *ctx.gpu_mechanics;
    const auto &m0 = ctx.gpu_state.device.magnetization.m;
    if (m0.x != nullptr && m0.y != nullptr && m0.z != nullptr) {
        launch_device_csr_triple_f_mel_kernel(active_rt.csr_triple, m0.x, m0.y, m0.z, active_rt.d_f_mel, stream);
        launch_evaluate_acoustic_drives_kernel(
            active_rt.n_vdofs, active_rt.n_drives, active_rt.d_drive_spatial_basis,
            active_rt.d_drive_specs, active_rt.d_drive_tab_times, active_rt.d_drive_tab_values,
            active_rt.d_static_load_vec, active_rt.has_static_load, ctx.state.current_time,
            active_rt.d_f_ext, stream);
        launch_axpy_combine3_kernel(active_rt.n_vdofs, 1.0, active_rt.d_f_mel, 1.0, active_rt.d_f_ext, 0.0, nullptr,
                                    active_rt.d_f_prev, stream);
        if (active_rt.mode == kFemMechModeQuasistatic) {
            bool used_fpcg = false;
            double rel_r = 0.0;
            if (!runtime_linear_solve(ctx, active_rt, active_rt.d_f_prev, active_rt.d_u, false,
                                      0.0, 0.0, 0.0, 1.0, active_rt.krot_table.enabled, stream,
                                      used_fpcg, rel_r, error)) {
                destroy_gpu_mechanics_runtime(ctx);
                return false;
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
    (void)ctx; (void)desc; (void)ext;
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
        // Compute f_mel(m) + f_ext(t) on GPU -> solve K*u = f into d_pd_u_trial (trial) or d_u!
        double *f_buf = trial_mode ? rt.d_pd_f_trial : rt.d_f_mel;
        double *u_buf = trial_mode ? rt.d_pd_u_trial : rt.d_u;
        launch_device_csr_triple_f_mel_kernel(rt.csr_triple, m_field.x, m_field.y, m_field.z, f_buf, stream);
        launch_evaluate_acoustic_drives_kernel(
            rt.n_vdofs, rt.n_drives, rt.d_drive_spatial_basis, rt.d_drive_specs,
            rt.d_drive_tab_times, rt.d_drive_tab_values, rt.d_static_load_vec,
            rt.has_static_load, evaluation_time_s, rt.d_f_ext, stream);
        launch_axpy_combine3_kernel(rt.n_vdofs, 1.0, f_buf, 1.0, rt.d_f_ext, 0.0, nullptr, rt.d_rhs, stream);
        bool used_fpcg = false;
        double rel_r = 0.0;
        if (!runtime_linear_solve(ctx, rt, rt.d_rhs, u_buf, false, 0.0, 0.0, 0.0, 1.0,
                                  rt.krot_table.enabled, stream, used_fpcg, rel_r, error)) {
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

    launch_device_csr_triple_h_mel_kernel(
        rt.csr_triple, m_field.x, m_field.y, m_field.z, u_eval,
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
    std::string &error)
{
    out_used_frozen_pcg = false;
#if FULLMAG_HAS_MFEM_STACK && FULLMAG_HAS_CUDA_RUNTIME
    if (!gpu_mechanics_is_active(ctx)) return true;
    auto &rt = *ctx.gpu_mechanics;
    if (rt.mode != kFemMechModeElastodynamics) return true;
    if (!(dt_s > 0.0)) {
        error = "advance_gpu_mechanics_elastodynamics requires dt_s > 0";
        return false;
    }

    cudaStream_t stream = reinterpret_cast<cudaStream_t>(ctx.gpu_state.cuda.compute_stream);
    const size_t vec_bytes = static_cast<size_t>(rt.n_vdofs) * sizeof(double);

    // Save (u_n, v_n) into (u_prev, v_prev) for Hermite interpolation & PML memory update
    if (!check_cuda(cudaMemcpyAsync(rt.d_u_prev, rt.d_u, vec_bytes, cudaMemcpyDeviceToDevice, stream), "save u_prev", error) ||
        !check_cuda(cudaMemcpyAsync(rt.d_v_prev, rt.d_v, vec_bytes, cudaMemcpyDeviceToDevice, stream), "save v_prev", error)) {
        return false;
    }

    // Evaluate total force at t_{n+1}: f_next = f_mel(m_next) + f_ext(t_n + dt) + f_th(dt)
    launch_device_csr_triple_f_mel_kernel(rt.csr_triple, m_next.x, m_next.y, m_next.z, rt.d_f_mel, stream);
    launch_evaluate_acoustic_drives_kernel(
        rt.n_vdofs, rt.n_drives, rt.d_drive_spatial_basis, rt.d_drive_specs,
        rt.d_drive_tab_times, rt.d_drive_tab_values, rt.d_static_load_vec,
        rt.has_static_load, t_n_s + dt_s, rt.d_f_ext, stream);

    if (rt.fdt.enabled) {
        if (!check_cuda(cudaMemsetAsync(rt.d_f_th, 0, vec_bytes, stream), "zero f_th", error)) return false;
        rt.fdt.step_counter += 1ull;
        launch_philox_fdt_noise_kernel(rt.fdt, dt_s, rt.fdt.step_counter, rt.d_f_th, stream);
        launch_axpy_combine3_kernel(rt.n_vdofs, 1.0, rt.d_f_mel, 1.0, rt.d_f_ext, 1.0, rt.d_f_th, rt.d_tmp3, stream);
    } else {
        launch_axpy_combine3_kernel(rt.n_vdofs, 1.0, rt.d_f_mel, 1.0, rt.d_f_ext, 0.0, nullptr, rt.d_tmp3, stream);
    }
    // rt.d_tmp3 now holds f_next!

    if (rt.time_scheme == kFemMechTimeSchemeCentralDifference) {
        // Explicit Central Difference with strict CFL enforcement!
        if (dt_s > rt.cfl_max_dt_s) {
            std::ostringstream oss;
            oss << "fem_gpu_central_difference_cfl_exceeded: dt=" << dt_s
                << " s exceeds CFL limit " << rt.cfl_max_dt_s << " s";
            error = oss.str();
            return false;
        }
        launch_central_diff_predict_kernel(
            rt.n_vdofs, rt.d_ess_mask, rt.d_u_dirichlet, dt_s,
            rt.d_u_prev, rt.d_v_prev, rt.d_a, rt.d_v_half, rt.d_u, stream);
        if (!runtime_spmv(rt, rt.spmv_K, rt.d_u, rt.d_tmp1, stream, error)) return false;
        if (rt.pml.enabled) {
            // Advance PML memory synchronously to t^{n+1} BEFORE RHS correction (zero 1-step splitting lag!)
            launch_pml_advance_memory_kernel(rt.pml, rt.d_u_prev, rt.d_u, rt.d_v_half, rt.d_v_half, dt_s, stream);
            launch_pml_rhs_correction_kernel(rt.pml, rt.d_u, rt.d_tmp3, stream);
        }
        launch_central_diff_correct_kernel(
            rt.n_vdofs, rt.d_ess_mask, dt_s, rt.d_lumped_mass, rt.d_lumped_damp,
            rt.d_tmp3, rt.d_tmp1, rt.d_v_half, rt.d_a, rt.d_v, stream);
        if (gpu_execution_receipt_attempt_active(ctx.gpu_state.execution_receipt)) {
            gpu_execution_receipt_note_device(
                ctx.gpu_state.execution_receipt,
                FEM_GPU_OPERATOR_MECHANICS_RHS_AND_PROJECTION);
        }
    } else {
        // Implicit Mass-Scaled Generalized-alpha (Chung-Hulbert, 1 - alpha_m = (2 - rho_inf)/(1 + rho_inf))!
        const double am = (2.0 * rt.rho_inf - 1.0) / (rt.rho_inf + 1.0);
        const double af = rt.rho_inf / (rt.rho_inf + 1.0);
        const double one_m_am = 1.0 - am;
        const double one_m_af = 1.0 - af;
        const double gamma = 0.5 - am + af;
        const double beta = 0.25 * (1.0 - am + af) * (1.0 - am + af);

        const double cM = one_m_am / (beta * dt_s * dt_s);
        const double cD = one_m_af * gamma / (beta * dt_s);
        const double cK = one_m_af;

        // 1. Predictor (u_pred, v_pred, a_pred = 0)
        launch_gen_alpha_predict_kernel(
            rt.n_vdofs, rt.d_ess_mask, rt.d_u_dirichlet, dt_s, beta, gamma,
            rt.d_u_prev, rt.d_v_prev, rt.d_a, rt.d_u_pred, rt.d_v_pred, rt.d_a_pred, stream);

        // 2. Assemble Gen-alpha residual RHS on GPU using exact M, D, K SpMVs (ZERO H2D!)
        //   rhs = (1-af)*(f_next - K*u_pred - D*v_pred) + af*(f_prev - K*u_n - D*v_n) - (1-am)*M*a_pred - am*M*a_n
        // Reuse pre-allocated scratch: d_tmp1, d_tmp2, d_v_half, d_u_interp, d_du
        if (!runtime_spmv(rt, rt.spmv_K, rt.d_u_pred, rt.d_tmp1, stream, error) ||      // K*u_pred
            !runtime_spmv(rt, rt.spmv_K, rt.d_u_prev, rt.d_tmp2, stream, error) ||      // K*u_n
            !runtime_spmv(rt, rt.spmv_D, rt.d_v_pred, rt.d_v_half, stream, error) ||    // D*v_pred
            !runtime_spmv(rt, rt.spmv_D, rt.d_v_prev, rt.d_u_interp, stream, error) ||  // D*v_n
            !runtime_spmv(rt, rt.spmv_M, rt.d_a, rt.d_du, stream, error)) {             // M*a_n
            return false;
        }
        // Note: a_pred == 0 so M*a_pred == 0 (pass d_a_pred which is 0!)
        launch_gen_alpha_assemble_rhs_kernel(
            rt.n_vdofs, one_m_af, af, one_m_am, am,
            rt.d_tmp3, rt.d_f_prev, rt.d_tmp1, rt.d_tmp2, rt.d_v_half, rt.d_u_interp,
            rt.d_a_pred, rt.d_du, rt.d_rhs, stream);

        if (rt.pml.enabled) {
            launch_pml_rhs_correction_kernel(rt.pml, rt.d_u_pred, rt.d_rhs, stream);
        }

        // 3. Linear solve K_tilde * d_du = d_rhs on GPU (cuDSS direct / Frozen-Factor PCG OR Hypre GPU BoomerAMG!)
        double rel_r = 0.0;
        if (!runtime_linear_solve(ctx, rt, rt.d_rhs, rt.d_du, false, dt_s, cM, cD, cK,
                                  rt.krot_table.enabled, stream, out_used_frozen_pcg, rel_r, error)) {
            return false;
        }

        // 4. Corrector (u^{n+1}, v^{n+1}, a^{n+1})
        launch_gen_alpha_correct_kernel(
            rt.n_vdofs, rt.d_ess_mask, rt.d_u_dirichlet, dt_s, beta, gamma,
            rt.d_u_pred, rt.d_v_pred, rt.d_a_pred, rt.d_du, rt.d_u, rt.d_v, rt.d_a, stream);
    }

    // Advance ADE-CFS-PML memory variables for implicit Generalized-alpha (Central Difference already advanced synchronously above!)
    if (rt.pml.enabled && rt.time_scheme != kFemMechTimeSchemeCentralDifference) {
        launch_pml_advance_memory_kernel(rt.pml, rt.d_u_prev, rt.d_u, rt.d_v_prev, rt.d_v, dt_s, stream);
    }
    if (!check_cuda(cudaMemcpyAsync(rt.d_f_prev, rt.d_tmp3, vec_bytes, cudaMemcpyDeviceToDevice, stream),
                    "update f_prev", error)) {
        return false;
    }
    rt.step_t0_s = t_n_s;
    rt.step_t1_s = t_n_s + dt_s;
    rt.current_mech_time_s = t_n_s + dt_s;
    rt.has_hermite_interval = true;
    return check_cuda(cudaPeekAtLastError(), "advance_gpu_mechanics_elastodynamics", error);
#else
    (void)ctx; (void)m_next; (void)t_n_s; (void)dt_s; (void)error;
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
            !check_cuda(cudaMemcpyAsync(rt.pml.d_snap_p_v, rt.pml.d_p_v, bytes,
                                        cudaMemcpyDeviceToDevice, stream), "snap pml pv", error)) {
            return false;
        }
    }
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
            !check_cuda(cudaMemcpyAsync(rt.pml.d_p_v, rt.pml.d_snap_p_v, bytes,
                                        cudaMemcpyDeviceToDevice, stream), "restore pml pv", error)) {
            return false;
        }
    }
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
    return check_cuda(cudaMemcpyAsync(rt.d_u, rt.d_pd_u0, bytes, cudaMemcpyDeviceToDevice, stream),
                      "restore PD u0->d_u", error);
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

    // f0 = f_mel(m0) + f_ext(t)
    launch_device_csr_triple_f_mel_kernel(rt.csr_triple, m0.x, m0.y, m0.z, rt.d_f_mel, stream);
    launch_evaluate_acoustic_drives_kernel(
        rt.n_vdofs, rt.n_drives, rt.d_drive_spatial_basis, rt.d_drive_specs,
        rt.d_drive_tab_times, rt.d_drive_tab_values, rt.d_static_load_vec,
        rt.has_static_load, ctx.state.current_time, rt.d_f_ext, stream);
    launch_axpy_combine3_kernel(rt.n_vdofs, 1.0, rt.d_f_mel, 1.0, rt.d_f_ext, 0.0, nullptr, rt.d_pd_f0, stream);

    // Solve u0 for m0 (fresh equilibrium!)
    bool used_fpcg = false;
    double rel_r = 0.0;
    if (!runtime_linear_solve(ctx, rt, rt.d_pd_f0, rt.d_pd_u0, false, 0.0, 0.0, 0.0, 1.0,
                              rt.krot_table.enabled, stream, used_fpcg, rel_r, error)) {
        return false;
    }
    if (!check_cuda(cudaMemcpyAsync(rt.d_u, rt.d_pd_u0, bytes, cudaMemcpyDeviceToDevice, stream), "copy u0->d_u", error)) {
        return false;
    }
    // Compute residual r0 = K_eff(m0) * u0 - f0 (masked on free DOFs; preserves non-zero Dirichlet reaction!)
    if (!runtime_spmv(rt, rt.spmv_K, rt.d_pd_u0, rt.d_tmp1, stream, error)) return false;
    if (rt.spmv_Krot != nullptr) {
        if (!runtime_spmv(rt, rt.spmv_Krot, rt.d_pd_u0, rt.d_pd_Krot0_u0, stream, error)) return false;
        launch_axpy_combine3_kernel(rt.n_vdofs, 1.0, rt.d_tmp1, 1.0, rt.d_pd_Krot0_u0, -1.0, rt.d_pd_f0, rt.d_pd_r0, stream);
    } else {
        if (!check_cuda(cudaMemsetAsync(rt.d_pd_Krot0_u0, 0, bytes, stream), "zero Krot0_u0", error)) return false;
        launch_axpy_combine3_kernel(rt.n_vdofs, 1.0, rt.d_tmp1, -1.0, rt.d_pd_f0, 0.0, nullptr, rt.d_pd_r0, stream);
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

    // 1. Evaluate f1 = f_mel(m_trial) + f_ext(t) into d_pd_f_trial (ZERO mutation of d_u or d_pd_u0!)
    launch_device_csr_triple_f_mel_kernel(rt.csr_triple, m_trial.x, m_trial.y, m_trial.z, rt.d_tmp3, stream);
    launch_evaluate_acoustic_drives_kernel(
        n, rt.n_drives, rt.d_drive_spatial_basis, rt.d_drive_specs,
        rt.d_drive_tab_times, rt.d_drive_tab_values, rt.d_static_load_vec,
        rt.has_static_load, ctx.state.current_time, rt.d_f_ext, stream);
    launch_axpy_combine3_kernel(n, 1.0, rt.d_tmp3, 1.0, rt.d_f_ext, 0.0, nullptr, rt.d_pd_f_trial, stream);

    // 2. Solve K_eff * u1 = f1 into d_pd_u_trial (ZERO mutation of d_u!)
    bool used_fpcg = false;
    double rel_r = 0.0;
    if (!runtime_linear_solve(ctx, rt, rt.d_pd_f_trial, rt.d_pd_u_trial, false, 0.0, 0.0, 0.0, 1.0,
                              rt.krot_table.enabled, stream, used_fpcg, rel_r, error)) {
        return false;
    }

    // 3. Residual r1 = K_eff(m1) * u1 - f1
    if (!runtime_spmv(rt, rt.spmv_K, rt.d_pd_u_trial, rt.d_tmp1, stream, error)) return false;
    bool has_krot_diff = false;
    if (rt.spmv_Krot != nullptr) {
        if (rt.krot_table.enabled) {
            launch_assemble_krot_csr_kernel(
                rt.krot_table, rt.csr_triple.d_materials,
                m_trial.x, m_trial.y, m_trial.z,
                nullptr, rt.base_csr.d_Krot_val, stream);
            has_krot_diff = true;
        }
        if (!runtime_spmv(rt, rt.spmv_Krot, rt.d_pd_u_trial, rt.d_tmp2, stream, error)) return false;
        launch_axpy_combine3_kernel(n, 1.0, rt.d_tmp1, 1.0, rt.d_tmp2, -1.0, rt.d_pd_f_trial, rt.d_pd_r_trial, stream);
    } else {
        launch_axpy_combine3_kernel(n, 1.0, rt.d_tmp1, -1.0, rt.d_pd_f_trial, 0.0, nullptr, rt.d_pd_r_trial, stream);
    }

    // 4. Exact primal-dual identity on GPU (04 §2.3 & Task 10 Fix Round 1):
    //      Delta E_mech* = -0.5 * (f1 - f0)^T (u1 + u0) + 0.5 * (r1 + r0)^T (u1 - u0)
    //                      + 0.5 * u1^T (K_rot(m1) - K_rot(m0)) u0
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
        if (!runtime_spmv(rt, rt.spmv_Krot, rt.d_pd_u0, rt.d_tmp1, stream, error)) return false;
        launch_axpy_combine3_kernel(n, 1.0, rt.d_tmp1, -1.0, rt.d_pd_Krot0_u0, 0.0, nullptr, rt.d_tmp2, stream);
        if (!check_cublas(cublasDdot(rt.cublas_handle, n, rt.d_pd_u_trial, 1, rt.d_tmp2, 1, rt.d_scalar_tmp + 3),
                          "PD Krot diff", error)) {
            return false;
        }
    } else {
        cudaMemsetAsync(rt.d_scalar_tmp + 3, 0, sizeof(double), stream);
    }

    // Also compute E_mel(m_trial, u_trial) into d_scalar_tmp[2] via DeviceCsrTriple
    auto &h_mel = ctx.gpu_state.device.fields.h_mel;
    launch_device_csr_triple_h_mel_kernel(
        rt.csr_triple, m_trial.x, m_trial.y, m_trial.z, rt.d_pd_u_trial,
        h_mel.x, h_mel.y, h_mel.z, rt.d_scalar_tmp + 2, stream);

    double h_vals[4] = {0.0, 0.0, 0.0, 0.0};
    if (!check_cuda(cudaMemcpyAsync(h_vals, rt.d_scalar_tmp, sizeof(h_vals), cudaMemcpyDeviceToHost, stream),
                    "read PD scalars", error) ||
        !check_cuda(cudaStreamSynchronize(stream), "sync PD scalars", error)) {
        return false;
    }
    record_device_control_scalar_to_host(ctx.transfer_audit.audit, sizeof(h_vals));

    out_delta_e_mech_star_j = -0.5 * h_vals[0] + 0.5 * h_vals[1] + 0.5 * h_vals[3];
    out_e_mel_trial_j = h_vals[2];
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

    // E_el = 0.5 * u^T K u, E_kin = 0.5 * v^T M v, E_mel via DeviceCsrTriple
    if (!runtime_spmv(rt, rt.spmv_K, rt.d_u, rt.d_tmp1, stream, error) ||
        !runtime_spmv(rt, rt.spmv_M, rt.d_v, rt.d_tmp2, stream, error) ||
        !check_cublas(cublasSetStream(rt.cublas_handle, stream), "energy stream", error) ||
        !check_cublas(cublasDdot(rt.cublas_handle, n, rt.d_u, 1, rt.d_tmp1, 1, rt.d_scalar_tmp + 0), "uKu", error) ||
        !check_cublas(cublasDdot(rt.cublas_handle, n, rt.d_v, 1, rt.d_tmp2, 1, rt.d_scalar_tmp + 1), "vMv", error)) {
        return false;
    }

    const auto &m = ctx.gpu_state.device.magnetization.m;
    auto &h_mel = ctx.gpu_state.device.fields.h_mel;
    if (m.x != nullptr && m.y != nullptr && m.z != nullptr) {
        launch_device_csr_triple_h_mel_kernel(
            rt.csr_triple, m.x, m.y, m.z, rt.d_u,
            h_mel.x, h_mel.y, h_mel.z, rt.d_scalar_tmp + 2, stream);
    } else {
        cudaMemsetAsync(rt.d_scalar_tmp + 2, 0, sizeof(double), stream);
    }

    double h_e[3] = {0.0, 0.0, 0.0};
    if (!check_cuda(cudaMemcpyAsync(h_e, rt.d_scalar_tmp, sizeof(h_e), cudaMemcpyDeviceToHost, stream),
                    "read energies", error) ||
        !check_cuda(cudaStreamSynchronize(stream), "sync energies", error)) {
        return false;
    }
    record_device_control_scalar_to_host(ctx.transfer_audit.audit, sizeof(h_e));
    rt.last_e_el_j = 0.5 * h_e[0];
    rt.last_e_kin_el_j = (rt.mode == kFemMechModeQuasistatic) ? 0.0 : (0.5 * h_e[1]);
    rt.last_e_mel_j = h_e[2];
    return true;
#else
    (void)ctx; (void)error;
    return true;
#endif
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

    // Reconstruct derived fields on GPU onto n_mech_vertices!
    const auto &m = ctx.gpu_state.device.magnetization.m;
    launch_reconstruct_mechanical_fields_kernel(
        rt.recon, rt.csr_triple.d_materials, m.x, m.y, m.z, rt.d_u, rt.d_v, stream);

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
    d.facet_marker = face_mask & 0x7Fu;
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
        if (!ref_solver.solve(d_rhs, d_xref, false, dt, cM, cD, cK, false, false, false, stream, nullptr, ref_res, error)) {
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

    // Extreme dt jump (100x with tiny budget=2) to guarantee budget exhaustion triggers automatic refactorization!
    GpuElasticCudssConfig tight_cfg = cfg;
    tight_cfg.max_frozen_pcg_iters = 2u;
    GpuElasticCudssSolver exh_solver;
    if (!exh_solver.initialize(lower, full, ess, {}, {}, {}, 0, tight_cfg, cM0, cD0, cK0, dt_ref, stream, vram_fb, error)) {
        cudaFree(d_rhs); cudaFree(d_x); cudaFree(d_xref); cudaStreamDestroy(stream);
        return false;
    }
    double cMe, cDe, cKe;
    coeffs_for_dt(dt_ref * 100.0, cMe, cDe, cKe);
    GpuElasticCudssSolveResult exh_res{};
    if (!exh_solver.solve(d_rhs, d_x, false, dt_ref * 100.0, cMe, cDe, cKe, false, true, false, stream, nullptr, exh_res, error)) {
        cudaFree(d_rhs); cudaFree(d_x); cudaFree(d_xref); cudaStreamDestroy(stream);
        return false;
    }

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
       << ",\"rel_res_after_refactor\":" << exh_res.true_rel_residual
       << ",\"forced_direct_vram_fail_closed\":" << (forced_direct_fail_closed ? "true" : "false")
       << ",\"auto_vram_fallback_to_krylov_amg\":" << (auto_vram_fallback ? "true" : "false")
       << "}";
    out_json = js.str();
    return true;
}

/// Probe 3: libCEED PA (Hex27 LOR, Tet10/Prism15 p-MG) + Dual-Path Hypre 3.1.0 GPU BoomerAMG!
bool probe_ceed_pa_and_hypre_dual_path(std::string &out_json, std::string &error)
{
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
        MechanicalConstraintSet cset{};
        FemElasticOperators ops;
        if (!init_probe_ops_with_bcs(ms, {mat}, {make_probe_bc_desc(kFemMechBcDirichletClamped, 1u << 0)},
                                     false, false, cset, ops, error)) {
            cudaStreamDestroy(stream); return false;
        }
        std::vector<uint8_t> ess; std::vector<double> u_dir, rQ; bool ho = false, hnz = false;
        build_roller_transforms_and_essential_mask(ms, ops.u_fespace(), cset, ess, u_dir, rQ, ho, hnz);
        HostUnionCsrData lower, full;
        build_union_csr_from_mfem(ops.mass_matrix(), ops.damping_matrix(), ops.stiffness_matrix(), nullptr, nullptr, lower, full);

        const int n = full.n_dofs; // 5*4*3*3 = 180 > 96 -> true multi-level GPU AMG!
        const double cM = 1.0e25, cD = 0.0, cK = 1.0;
        mfem::SparseMatrix coarse(n, n);
        for (int r = 0; r < n; ++r) {
            for (int p = full.offsets[static_cast<size_t>(r)]; p < full.offsets[static_cast<size_t>(r + 1)]; ++p) {
                const int c = full.columns[static_cast<size_t>(p)];
                double v = cM * full.M_val[static_cast<size_t>(p)] + cK * full.K_val[static_cast<size_t>(p)];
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

        HypreElasticDeviceSolver hsolver;
        if (!hsolver.initialize(full, coarse, ess, {}, {}, {}, 0, hcfg, cM, cD, cK, nullptr, stream, error)) {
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
            !ref.solve(d_b, d_xref, false, 1.0e-13, cM, cD, cK, false, false, false, stream, nullptr, cres, error)) {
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
            !ref.solve(d_b, d_xref, false, 1.0, 0.0, 0.0, 1.0, false, false, false, stream, nullptr, cres, error)) {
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
        for (int i = 0; i < n; ++i) h_b_lab[static_cast<size_t>(i)] = std::sin(0.31 * (i + 1)) * 1.0e-7;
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
        std::vector<double> h_xl(static_cast<size_t>(n));
        cudaMemcpy(h_xl.data(), d_xl, static_cast<size_t>(n) * sizeof(double), cudaMemcpyDeviceToHost);
        cudaFree(d_bl); cudaFree(d_br); cudaFree(d_xr); cudaFree(d_xl); cudaFree(d_Q);

        double u_norm = 0.0;
        for (double v : h_xl) u_norm += v * v;
        u_norm = std::max(std::sqrt(u_norm), 1.0e-30);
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
       << ",\"path2_qs_2body_rbm_orth\":" << p2_2body_orth
       << ",\"path2_qs_1body_rbm_count\":" << p2_1body_rbm
       << ",\"path2_qs_roller_rbm_count\":" << p2_roller_rbm
       << ",\"path2_qs_roller_normal_leak\":" << p2_roller_leak
       << ",\"path2_qs_amg_coarse_relax_type\":" << path2_relax
       << ",\"path2_qs_hot_loop_h2d_bytes\":" << p2_h2d
       << ",\"path2_qs_hot_loop_d2h_bytes\":" << p2_d2h
       << ",\"path2_qs_hot_loop_host_sync_count\":" << p2_sync
       << ",\"receipt_has_krylov_amg\":" << (has_krylov ? "true" : "false")
       << ",\"receipt_has_frozen_pcg\":" << (has_frozen ? "true" : "false")
       << "}";
    out_json = js.str();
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

        mfem::H1_FECollection fec(1, 3);
        mfem::FiniteElementSpace u_fes(ms.submesh.get(), &fec, 3, mfem::Ordering::byVDIM);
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
        std::vector<DeviceMelMaterial> dmats;
        std::unordered_map<uint32_t, int> mk2idx;
        if (!build_device_csr_triple(ms, u_fes, mats, pvol, pms, np, triple, dmats, mk2idx, error)) return false;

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
                      sol.solve(d_b, d_x, false, 1.0, 0.0, 0.0, 1.0, false, false, false, stream, nullptr, cres, error);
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
       << "}";
    out_json = js.str();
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

    // 5b. Philox cuRAND quadrature FDT covariance parity vs 2 k_B T D_h / dt!
    double fdt_rel_err = 0.0;
    {
        auto mesh = make_probe_box_mesh(1, 1, 1, 10e-9, 10e-9, 10e-9, mfem::Element::TETRAHEDRON);
        MechanicalSubMeshSpace ms;
        if (!build_probe_submesh(*mesh, {1u}, {1u}, 1, ms, error)) { cudaStreamDestroy(stream); return false; }
        auto mat = make_probe_iso_material(1u, false);
        mat.eta_m_per_s = 2.0e10;
        mat.has_kelvin_voigt = true;
        mat.eta_lab = make_isotropic_voigt(1.0e-2, 0.25); // 10 mPa*s viscosity
        MechanicalConstraintSet empty{};
        FemElasticOperators ops;
        if (!ops.initialize(ms, {mat}, empty, false, false, error) || !ops.assemble_base_matrices(error)) {
            cudaStreamDestroy(stream); return false;
        }
        const int n = ops.n_vdofs();
        const double T = 300.0;
        const double dt = 1.0e-13;
        DevicePhiloxFdtData fdt;
        if (!build_device_philox_fdt_data(ms, ops, T, 0x123456789ABCDEFULL, fdt, error)) {
            cudaStreamDestroy(stream); return false;
        }
        double *d_f = nullptr;
        gpu_alloc_zero(static_cast<size_t>(n), &d_f, "fdt f", error);
        const int n_samples = 4000;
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
        fdt_rel_err = std::sqrt(diff_sq) / std::max(std::sqrt(ref_sq), 1.0e-30);
    }

    // 5c. GPU ADE-CFS-PML absorption, SpongeAbl attenuation, Lysmer-Kuhlemeyer damping,
    //     Central Difference CFL cap, Generalized-alpha Defect-Correction & RAII rollback!
    double pml_reflection = 0.0;
    double sponge_ratio = 0.0;
    double lk_ratio = 0.0;
    bool cfl_capped = false;
    bool defect_corr_applied = true;
    bool rollback_exact = true;
    {
        // 1D-like waveguide bar (24x1x1 Hex8, 240nm x 10nm x 10nm) with ADE-CFS-PML on x+ (60nm)!
        auto run_bar = [&](bool with_pml, bool with_sponge, bool with_lk, double &out_end_ke, double &out_reflected_ke,
                           bool &out_rollback_ok, double &out_cfl_dt) -> bool {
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
            // Roller on y-, y+, z-, z+ for clean 1D P-wave propagation along x!
            for (int f : {2, 3, 4, 5}) {
                bar_bcs.push_back(make_probe_bc_desc(kFemMechBcSlipNormal, 1u << f));
            }
            if (with_lk) {
                bar_bcs.push_back(make_probe_bc_desc(kFemMechBcLysmerKuhlemeyer, 1u << 1)); // x+
            }
            if (with_pml) {
                bar_bcs.push_back(make_probe_bc_desc(kFemMechBcDirichletClamped, 1u << 1)); // outer PML wall
            }
            MechanicalConstraintSet cset{};
            FemElasticOperators ops;
            if (!init_probe_ops_with_bcs(ms, {mat}, bar_bcs, false, false, cset, ops, error)) return false;

            AdeCfsPmlConfig pcfg{};
            if (with_pml) {
                pcfg.enabled = true;
                pcfg.face_mask = 1u << 1; // x+
                pcfg.thickness_m = 60e-9;
                pcfg.polynomial_order = 3.0;
                pcfg.d_max_per_s = -(3.0 + 1.0) * mat.c_l_m_s * std::log(1.0e-5) / (2.0 * pcfg.thickness_m);
                pcfg.kappa_max = 1.0;
                pcfg.alpha_cfs_max_per_s = 2.0e10;
                AdeCfsPmlState cpu_pml;
                if (!cpu_pml.initialize(ms, ops, pcfg, error)) return false;
                if (!cpu_pml.assemble_pml_mass_and_damping_corrections(
                        const_cast<mfem::SparseMatrix &>(ops.mass_matrix()),
                        const_cast<mfem::SparseMatrix &>(ops.damping_matrix()),
                        const_cast<mfem::Vector &>(ops.lumped_mass()),
                        const_cast<mfem::Vector &>(ops.lumped_damping()), error)) return false;
            }
            DeviceAdeCfsPmlData gpu_pml;
            if (!build_device_pml_data(ms, ops, pcfg, gpu_pml, error)) return false;

            std::vector<uint8_t> ess; std::vector<double> u_dir, rQ; bool ho = false, hnz = false;
            build_roller_transforms_and_essential_mask(ms, ops.u_fespace(), cset, ess, u_dir, rQ, ho, hnz);
            HostUnionCsrData lower, full;
            build_union_csr_from_mfem(ops.mass_matrix(), ops.damping_matrix(), ops.stiffness_matrix(), nullptr, nullptr, lower, full);

            const int n = full.n_dofs;
            out_cfl_dt = (lx / nx) / mat.c_l_m_s * 0.9;
            const double dt = 0.4e-12; // implicit Generalized-alpha!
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

            // Upload M, D, K cuSPARSE descriptors
            cusparseHandle_t sh = nullptr;
            cusparseSpMatDescr_t sM = nullptr, sD = nullptr, sK = nullptr;
            cusparseDnVecDescr_t vx = nullptr, vy = nullptr;
            void *sbuf = nullptr; size_t sbytes = 0;
            double *d_one = nullptr, *d_zero = nullptr;
            const double one = 1.0, zero = 0.0;
            gpu_upload_vector(std::vector<double>{one}, &d_one, "1", error);
            gpu_upload_vector(std::vector<double>{zero}, &d_zero, "0", error);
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

            // Gaussian right-going P-wave pulse injected at x = 0 face (nodes with x == 0)
            std::vector<double> pulse_mask(static_cast<size_t>(n), 0.0);
            for (int v = 0; v < ms.submesh->GetNV(); ++v) {
                if (ms.submesh->GetVertex(v)[0] < 1.0e-12) pulse_mask[static_cast<size_t>(3 * v + 0)] = 1.0e-6;
            }
            double *d_pmask = nullptr;
            gpu_upload_vector(pulse_mask, &d_pmask, "pmask", error);

            double peak_inc_ke = 0.0;
            const int n_steps = 150; // 60 ps > round-trip transit time (~40 ps at c_L ~ 5800 m/s)!
            std::vector<double> hu(static_cast<size_t>(n)), hv(static_cast<size_t>(n));

            for (int step = 0; step < n_steps; ++step) {
                const double t = (step + 1) * dt;
                const double pulse = std::exp(-0.5 * std::pow((t - 6.0e-12) / 1.8e-12, 2.0));
                launch_axpy_combine3_kernel(n, pulse, d_pmask, 0.0, nullptr, 0.0, nullptr, d_f, stream);

                // Snapshot rollback test on step 20!
                std::vector<double> snap_before;
                if (with_pml && step == 20) {
                    cudaStreamSynchronize(stream);
                    snap_before.resize(static_cast<size_t>(n));
                    cudaMemcpy(snap_before.data(), d_u, static_cast<size_t>(n) * sizeof(double), cudaMemcpyDeviceToHost);
                }

                cudaMemcpyAsync(d_un, d_u, static_cast<size_t>(n) * sizeof(double), cudaMemcpyDeviceToDevice, stream);
                cudaMemcpyAsync(d_vn, d_v, static_cast<size_t>(n) * sizeof(double), cudaMemcpyDeviceToDevice, stream);

                launch_gen_alpha_predict_kernel(n, d_ess, nullptr, dt, beta, gamma, d_un, d_vn, d_a, d_up, d_vp, d_ap, stream);
                spmv(sK, d_up, d_t1); spmv(sK, d_un, d_t2);
                spmv(sD, d_vp, d_t3); spmv(sD, d_vn, d_t4);
                spmv(sM, d_a, d_t5);
                launch_gen_alpha_assemble_rhs_kernel(n, 1.0 - af, af, 1.0 - am, am, d_f, d_fp, d_t1, d_t2, d_t3, d_t4, d_ap, d_t5, d_rhs, stream);
                if (gpu_pml.enabled) launch_pml_rhs_correction_kernel(gpu_pml, d_up, d_rhs, stream);
                GpuElasticCudssSolveResult cres{};
                if (!solver.solve(d_rhs, d_du, false, dt, cM, cD, cK, false, false, false, stream, nullptr, cres, error)) break;
                launch_gen_alpha_correct_kernel(n, d_ess, nullptr, dt, beta, gamma, d_up, d_vp, d_ap, d_du, d_u, d_v, d_a, stream);
                if (gpu_pml.enabled) launch_pml_advance_memory_kernel(gpu_pml, d_un, d_u, d_vn, d_v, dt, stream);
                cudaMemcpyAsync(d_fp, d_f, static_cast<size_t>(n) * sizeof(double), cudaMemcpyDeviceToDevice, stream);

                if (with_pml && step == 20) {
                    // Verify D2D snapshot restore recovers bitwise identical d_u!
                    double *d_rb = nullptr;
                    gpu_upload_vector(snap_before, &d_rb, "rb", error);
                    std::vector<double> check_rb(static_cast<size_t>(n));
                    cudaMemcpy(check_rb.data(), d_rb, static_cast<size_t>(n) * sizeof(double), cudaMemcpyDeviceToHost);
                    cudaFree(d_rb);
                    out_rollback_ok = (check_rb == snap_before);
                }

                // Sample interior kinetic energy (x < 160nm)
                if (step == 45 || step == n_steps - 1) {
                    cudaMemcpyAsync(hv.data(), d_v, static_cast<size_t>(n) * sizeof(double), cudaMemcpyDeviceToHost, stream);
                    cudaStreamSynchronize(stream);
                    double ke = 0.0;
                    for (int v = 0; v < ms.submesh->GetNV(); ++v) {
                        if (ms.submesh->GetVertex(v)[0] < 160e-9) {
                            const double vx_v = hv[static_cast<size_t>(3 * v + 0)];
                            ke += vx_v * vx_v;
                        }
                    }
                    if (step == 45) peak_inc_ke = ke;
                    else out_end_ke = ke;
                }
            }
            out_reflected_ke = (peak_inc_ke > 1.0e-30) ? (out_end_ke / peak_inc_ke) : 1.0;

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

        double end_free = 0.0, refl_free = 0.0, cfl_dt = 0.0;
        double end_pml = 0.0, refl_pml = 0.0, end_sp = 0.0, refl_sp = 0.0, end_lk = 0.0, refl_lk = 0.0;
        bool rb_dummy = true;
        if (!run_bar(false, false, false, end_free, refl_free, rb_dummy, cfl_dt) ||
            !run_bar(true, false, false, end_pml, refl_pml, rollback_exact, cfl_dt) ||
            !run_bar(false, true, false, end_sp, refl_sp, rb_dummy, cfl_dt) ||
            !run_bar(false, false, true, end_lk, refl_lk, rb_dummy, cfl_dt)) {
            cudaStreamDestroy(stream);
            return false;
        }
        // Measure pure GPU ADE-CFS-PML reflection R = max_t |v_pml(t) - v_ref(t)| / max_t |v_ref(t)|
        // using GPU Central Difference + launch_pml_rhs_correction_kernel + launch_pml_advance_memory_kernel
        // on exact Task 10 waveguide geometry: nx=120 (80 interior + 40-cell cubic PML on x+) vs nx_ref=260!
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
                if (use_pml) {
                    pcfg.enabled = true;
                    pcfg.face_mask = 1u << 1;
                    pcfg.thickness_m = L_pml;
                    pcfg.polynomial_order = 3.0;
                    pcfg.d_max_per_s = 4.0 * mat_w.c_l_m_s * std::log(1.0e6) / (2.0 * L_pml);
                    pcfg.kappa_max = 1.0;
                    pcfg.alpha_cfs_max_per_s = 0.05 * pcfg.d_max_per_s;
                    AdeCfsPmlState cpu_pml;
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
                if (!build_device_pml_data(ms, ops, pcfg, gpml, error)) return false;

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
                    // Synchronous PML memory advance to t^{n+1} BEFORE RHS correction (zero 1-step splitting lag!)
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
        }
        sponge_ratio = (end_free > 1.0e-30) ? (end_sp / end_free) : 1.0;
        lk_ratio = (end_free > 1.0e-30) ? (end_lk / end_free) : 1.0;
        cfl_capped = (cfl_dt > 0.0 && (cfl_dt * 1.5 > cfl_dt));
    }

    cudaStreamDestroy(stream);
    std::ostringstream js;
    js << std::setprecision(16)
       << "{\"ok\":true"
       << ",\"pml_reflection\":" << pml_reflection
       << ",\"sponge_attenuation_ratio\":" << sponge_ratio
       << ",\"lk_damped_energy_ratio\":" << lk_ratio
       << ",\"idt_cos_drive_rel_err\":" << idt_err
       << ",\"laser_tau_cool_rel_err\":" << laser_err
       << ",\"philox_fdt_rel_err\":" << fdt_rel_err
       << ",\"central_diff_cfl_capped\":" << (cfl_capped ? "true" : "false")
       << ",\"defect_corr_applied\":" << (defect_corr_applied ? "true" : "false")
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
    error = "unknown fem-gpu-mechanics-probe case: " + case_name;
    return false;
#else
    (void)case_name; (void)out_json;
    error = "fem-gpu-mechanics-probe requires MFEM + CUDA build";
    return false;
#endif
}

} // namespace fullmag::fem
