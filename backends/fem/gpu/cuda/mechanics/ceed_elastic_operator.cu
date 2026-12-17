/*
 * FEM GPU libCEED Partial Assembly (PA) elastic operator + LOR (Hex27 only)
 * and 2-level p-MG (P2 -> P1 for Tet10 / Prism15) implementation.
 */

#include "gpu/cuda/mechanics/ceed_elastic_operator.hpp"

#include "cpu/mfem/mechanics/elastic_operators.hpp"

#include <algorithm>
#include <array>
#include <cmath>
#include <cstdio>
#include <cstring>
#include <fstream>
#include <map>
#include <sstream>
#include <string>
#include <vector>

#if FULLMAG_HAS_LIBCEED
#include <unistd.h>
#endif

namespace fullmag::fem {

#if FULLMAG_HAS_MFEM_STACK && FULLMAG_HAS_CUDA_RUNTIME

namespace {

constexpr int kCeedBlockSize = 256;

bool check_cuda(cudaError_t rc, const char *what, std::string &error)
{
    if (rc == cudaSuccess) {
        return true;
    }
    error = std::string("CeedElasticOperator ") + what + " failed: " + cudaGetErrorString(rc);
    return false;
}

bool check_cusparse(cusparseStatus_t rc, const char *what, std::string &error)
{
    if (rc == CUSPARSE_STATUS_SUCCESS) {
        return true;
    }
    error = std::string("CeedElasticOperator cuSPARSE ") + what +
            " failed with status " + std::to_string(static_cast<int>(rc));
    return false;
}

#if FULLMAG_HAS_LIBCEED
bool check_ceed(Ceed ceed, int rc, const char *what, std::string &error)
{
    if (rc == 0) {
        return true;
    }
    const char *msg = "unknown libCEED error";
    if (ceed != nullptr) {
        CeedGetErrorMessage(ceed, &msg);
    }
    error = std::string("CeedElasticOperator libCEED ") + what + " failed: " +
            (msg != nullptr ? msg : "unknown");
    return false;
}

// Host C reference copy of the exact same QFunction (used as CeedQFunctionUser pointer
// and matched character-for-character by the NVRTC JIT source written for /gpu/cuda/gen).
static int fullmag_elastic_pa_apply_host(
    void * /*ctx*/,
    CeedInt Q,
    const CeedScalar *const *in,
    CeedScalar *const *out)
{
    const CeedScalar *du = in[0];
    const CeedScalar *u = in[1];
    const CeedScalar *qdata = in[2];
    CeedScalar *dv = out[0];
    CeedScalar *v = out[1];

    for (CeedInt q = 0; q < Q; ++q) {
        CeedScalar jinv[9];
        for (int k = 0; k < 9; ++k) {
            jinv[k] = qdata[k * Q + q];
        }
        const CeedScalar w_detJ = qdata[9 * Q + q];
        CeedScalar c21[21];
        for (int k = 0; k < 21; ++k) {
            c21[k] = qdata[(10 + k) * Q + q];
        }
        const CeedScalar rho_eff = qdata[31 * Q + q];

        // Physical displacement gradient G[i][j] = sum_d (du_i/dxi_d) * Jinv[d][j]
        CeedScalar G[3][3];
        for (int i = 0; i < 3; ++i) {
            const CeedScalar du0 = du[(0 * 3 + i) * Q + q];
            const CeedScalar du1 = du[(1 * 3 + i) * Q + q];
            const CeedScalar du2 = du[(2 * 3 + i) * Q + q];
            for (int j = 0; j < 3; ++j) {
                G[i][j] = du0 * jinv[0 * 3 + j] + du1 * jinv[1 * 3 + j] + du2 * jinv[2 * 3 + j];
            }
        }

        // Engineering Voigt strain [xx, yy, zz, 2*yz, 2*xz, 2*xy]
        const CeedScalar eps[6] = {
            G[0][0],
            G[1][1],
            G[2][2],
            G[1][2] + G[2][1],
            G[0][2] + G[2][0],
            G[0][1] + G[1][0],
        };

        // Symmetric 6x6 C_eff * eps
        CeedScalar sig_v[6];
        sig_v[0] = c21[0] * eps[0] + c21[1] * eps[1] + c21[2] * eps[2] + c21[3] * eps[3] + c21[4] * eps[4] + c21[5] * eps[5];
        sig_v[1] = c21[1] * eps[0] + c21[6] * eps[1] + c21[7] * eps[2] + c21[8] * eps[3] + c21[9] * eps[4] + c21[10] * eps[5];
        sig_v[2] = c21[2] * eps[0] + c21[7] * eps[1] + c21[11] * eps[2] + c21[12] * eps[3] + c21[13] * eps[4] + c21[14] * eps[5];
        sig_v[3] = c21[3] * eps[0] + c21[8] * eps[1] + c21[12] * eps[2] + c21[15] * eps[3] + c21[16] * eps[4] + c21[17] * eps[5];
        sig_v[4] = c21[4] * eps[0] + c21[9] * eps[1] + c21[13] * eps[2] + c21[16] * eps[3] + c21[18] * eps[4] + c21[19] * eps[5];
        sig_v[5] = c21[5] * eps[0] + c21[10] * eps[1] + c21[14] * eps[2] + c21[17] * eps[3] + c21[19] * eps[4] + c21[20] * eps[5];

        const CeedScalar S[3][3] = {
            {sig_v[0], sig_v[5], sig_v[4]},
            {sig_v[5], sig_v[1], sig_v[3]},
            {sig_v[4], sig_v[3], sig_v[2]},
        };

        // Pull-back to reference gradient test function: dv[(d*3 + i)*Q + q] = w_detJ * sum_j S[i][j] * Jinv[d][j]
        for (int d = 0; d < 3; ++d) {
            const CeedScalar j0 = jinv[d * 3 + 0];
            const CeedScalar j1 = jinv[d * 3 + 1];
            const CeedScalar j2 = jinv[d * 3 + 2];
            for (int i = 0; i < 3; ++i) {
                dv[(d * 3 + i) * Q + q] = w_detJ * (S[i][0] * j0 + S[i][1] * j1 + S[i][2] * j2);
            }
        }

        // Mass + mass-proportional damping
        const CeedScalar mfac = w_detJ * rho_eff;
        for (int i = 0; i < 3; ++i) {
            v[i * Q + q] = mfac * u[i * Q + q];
        }
    }
    return 0;
}

const char *kCeedElasticQfSource = R"CEEDQF(
CEED_QFUNCTION(fullmag_elastic_pa_apply)(void *ctx, CeedInt Q,
                                         const CeedScalar *const *in,
                                         CeedScalar *const *out) {
  const CeedScalar *du = in[0];
  const CeedScalar *u = in[1];
  const CeedScalar *qdata = in[2];
  CeedScalar *dv = out[0];
  CeedScalar *v = out[1];

  CeedPragmaSIMD
  for (CeedInt q = 0; q < Q; q++) {
    CeedScalar jinv[9];
    for (int k = 0; k < 9; k++) jinv[k] = qdata[k * Q + q];
    const CeedScalar w_detJ = qdata[9 * Q + q];
    CeedScalar c21[21];
    for (int k = 0; k < 21; k++) c21[k] = qdata[(10 + k) * Q + q];
    const CeedScalar rho_eff = qdata[31 * Q + q];

    CeedScalar G[3][3];
    for (int i = 0; i < 3; i++) {
      const CeedScalar du0 = du[(0 * 3 + i) * Q + q];
      const CeedScalar du1 = du[(1 * 3 + i) * Q + q];
      const CeedScalar du2 = du[(2 * 3 + i) * Q + q];
      for (int j = 0; j < 3; j++) {
        G[i][j] = du0 * jinv[0 * 3 + j] + du1 * jinv[1 * 3 + j] + du2 * jinv[2 * 3 + j];
      }
    }

    const CeedScalar eps0 = G[0][0];
    const CeedScalar eps1 = G[1][1];
    const CeedScalar eps2 = G[2][2];
    const CeedScalar eps3 = G[1][2] + G[2][1];
    const CeedScalar eps4 = G[0][2] + G[2][0];
    const CeedScalar eps5 = G[0][1] + G[1][0];

    const CeedScalar s0 = c21[0]*eps0 + c21[1]*eps1 + c21[2]*eps2 + c21[3]*eps3 + c21[4]*eps4 + c21[5]*eps5;
    const CeedScalar s1 = c21[1]*eps0 + c21[6]*eps1 + c21[7]*eps2 + c21[8]*eps3 + c21[9]*eps4 + c21[10]*eps5;
    const CeedScalar s2 = c21[2]*eps0 + c21[7]*eps1 + c21[11]*eps2 + c21[12]*eps3 + c21[13]*eps4 + c21[14]*eps5;
    const CeedScalar s3 = c21[3]*eps0 + c21[8]*eps1 + c21[12]*eps2 + c21[15]*eps3 + c21[16]*eps4 + c21[17]*eps5;
    const CeedScalar s4 = c21[4]*eps0 + c21[9]*eps1 + c21[13]*eps2 + c21[16]*eps3 + c21[18]*eps4 + c21[19]*eps5;
    const CeedScalar s5 = c21[5]*eps0 + c21[10]*eps1 + c21[14]*eps2 + c21[17]*eps3 + c21[19]*eps4 + c21[20]*eps5;

    for (int d = 0; d < 3; d++) {
      const CeedScalar j0 = jinv[d * 3 + 0];
      const CeedScalar j1 = jinv[d * 3 + 1];
      const CeedScalar j2 = jinv[d * 3 + 2];
      dv[(d * 3 + 0) * Q + q] = w_detJ * (s0 * j0 + s5 * j1 + s4 * j2);
      dv[(d * 3 + 1) * Q + q] = w_detJ * (s5 * j0 + s1 * j1 + s3 * j2);
      dv[(d * 3 + 2) * Q + q] = w_detJ * (s4 * j0 + s3 * j1 + s2 * j2);
    }

    const CeedScalar mfac = w_detJ * rho_eff;
    v[0 * Q + q] = mfac * u[0 * Q + q];
    v[1 * Q + q] = mfac * u[1 * Q + q];
    v[2 * Q + q] = mfac * u[2 * Q + q];
  }
  return 0;
}
)CEEDQF";

CeedElemTopology mfem_geom_to_ceed_topo(mfem::Geometry::Type g, bool &ok)
{
    ok = true;
    switch (g) {
        case mfem::Geometry::TETRAHEDRON:
            return CEED_TOPOLOGY_TET;
        case mfem::Geometry::CUBE:
            return CEED_TOPOLOGY_HEX;
        case mfem::Geometry::PRISM:
            return CEED_TOPOLOGY_PRISM;
        default:
            ok = false;
            return CEED_TOPOLOGY_HEX;
    }
}
#endif // FULLMAG_HAS_LIBCEED

__global__ void update_ceed_qdata_kernel(
    int num_elem,
    int nqpts,
    const double *__restrict__ base_geom,
    const double *__restrict__ base_C21,
    const double *__restrict__ base_E21,
    const double *__restrict__ base_rho,
    const double *__restrict__ base_etam,
    double cM,
    double cD,
    double cK,
    double *__restrict__ qdata)
{
    const int idx = blockIdx.x * blockDim.x + threadIdx.x;
    const int total = num_elem * nqpts;
    if (idx >= total) {
        return;
    }
    const int e = idx / nqpts;
    const int q = idx - e * nqpts;
    const int base_q = (e * nqpts + q) * 10;
    const int qd_elem_base = e * (32 * nqpts);

    for (int k = 0; k < 10; ++k) {
        qdata[qd_elem_base + k * nqpts + q] = base_geom[base_q + k];
    }
    const double *C = base_C21 + e * 21;
    const double *E = base_E21 + e * 21;
    for (int k = 0; k < 21; ++k) {
        qdata[qd_elem_base + (10 + k) * nqpts + q] = cK * C[k] + cD * E[k];
    }
    qdata[qd_elem_base + 31 * nqpts + q] = (cM + cD * base_etam[e]) * base_rho[e];
}

__global__ void ceed_mask_zero_ess_kernel(
    int n,
    const uint8_t *__restrict__ ess_mask,
    const double *__restrict__ x_in,
    double *__restrict__ x_out)
{
    const int i = blockIdx.x * blockDim.x + threadIdx.x;
    if (i < n) {
        x_out[i] = (ess_mask[i] != 0u) ? 0.0 : x_in[i];
    }
}

__global__ void ceed_restore_ess_identity_kernel(
    int n,
    const uint8_t *__restrict__ ess_mask,
    const double *__restrict__ x_in,
    double *__restrict__ y_io)
{
    const int i = blockIdx.x * blockDim.x + threadIdx.x;
    if (i < n && ess_mask[i] != 0u) {
        y_io[i] = x_in[i];
    }
}

__global__ void ceed_jacobi_smooth_kernel(
    int n,
    const uint8_t *__restrict__ ess_mask,
    const double *__restrict__ inv_diag,
    const double *__restrict__ b,
    const double *__restrict__ Ax,
    double omega,
    double *__restrict__ x)
{
    const int i = blockIdx.x * blockDim.x + threadIdx.x;
    if (i < n) {
        if (ess_mask[i] != 0u) {
            x[i] = b[i];
        } else {
            x[i] += omega * inv_diag[i] * (b[i] - Ax[i]);
        }
    }
}

__global__ void update_ceed_inv_diag_kernel(
    int n,
    const uint8_t *__restrict__ ess_mask,
    const double *__restrict__ diag_M,
    const double *__restrict__ diag_D,
    const double *__restrict__ diag_K,
    double cM,
    double cD,
    double cK,
    double *__restrict__ inv_diag)
{
    const int i = blockIdx.x * blockDim.x + threadIdx.x;
    if (i < n) {
        const double d = cM * diag_M[i] + cD * diag_D[i] + cK * diag_K[i];
        inv_diag[i] = (ess_mask[i] != 0u || d <= 1.0e-30) ? 1.0 : (1.0 / d);
    }
}

void mat6_to_upper21(const Mat6 &m, double out[21])
{
    int idx = 0;
    for (int r = 0; r < 6; ++r) {
        for (int c = r; c < 6; ++c) {
            out[idx++] = m[r][c];
        }
    }
}

// Assemble exact reference sparse matrix on any H1 vector FiniteElementSpace (used for LOR Q1 and P1 coarse!)
bool assemble_anisotropic_elastic_sparse_matrix(
    mfem::Mesh &mesh,
    mfem::FiniteElementSpace &fes,
    const std::unordered_map<uint32_t, ElasticRegionMaterial> &materials_by_marker,
    const std::vector<uint8_t> &ess_mask,
    double cM,
    double cD,
    double cK,
    std::unique_ptr<mfem::SparseMatrix> &out_mat,
    std::string &error)
{
    const int n_vdofs = fes.GetVSize();
    auto mat = std::make_unique<mfem::SparseMatrix>(n_vdofs, n_vdofs);
    mfem::Array<int> vdofs;
    mfem::Vector shape;
    mfem::DenseMatrix dshape;
    mfem::DenseMatrix dshape_phys;
    mfem::DenseMatrix ke;

    for (int e = 0; e < mesh.GetNE(); ++e) {
        const uint32_t marker = static_cast<uint32_t>(mesh.GetAttribute(e));
        auto it = materials_by_marker.find(marker);
        if (it == materials_by_marker.end()) {
            // Fallback to first material if LOR attribute shifted
            if (materials_by_marker.empty()) {
                error = "assemble_anisotropic_elastic_sparse_matrix: empty material map";
                return false;
            }
            it = materials_by_marker.begin();
        }
        const ElasticRegionMaterial &m = it->second;

        const mfem::FiniteElement *fe = fes.GetFE(e);
        mfem::ElementTransformation *tr = mesh.GetElementTransformation(e);
        const int nd = fe->GetDof();
        const int order = 2 * fe->GetOrder() + tr->OrderW();
        const mfem::IntegrationRule &ir = mfem::IntRules.Get(fe->GetGeomType(), order);

        shape.SetSize(nd);
        dshape.SetSize(nd, 3);
        dshape_phys.SetSize(nd, 3);
        ke.SetSize(3 * nd, 3 * nd);
        ke = 0.0;

        Mat6 c_eff{};
        for (int r = 0; r < 6; ++r) {
            for (int c = 0; c < 6; ++c) {
                const double eta_tot = (m.has_kelvin_voigt ? m.eta_lab[r][c] : 0.0) +
                                       m.rayleigh_beta_s * m.c_lab[r][c];
                c_eff[r][c] = cK * m.c_lab[r][c] + cD * eta_tot;
            }
        }
        const double rho_eff = (cM + cD * m.eta_m_per_s) * m.density_kg_m3;

        for (int q = 0; q < ir.GetNPoints(); ++q) {
            const mfem::IntegrationPoint &ip = ir.IntPoint(q);
            tr->SetIntPoint(&ip);
            const double w_detJ = ip.weight * std::abs(tr->Weight());
            fe->CalcShape(ip, shape);
            fe->CalcDShape(ip, dshape);
            mfem::Mult(dshape, tr->InverseJacobian(), dshape_phys);

            // Stiffness + KV/Rayleigh contribution: B^T * C_eff * B * w_detJ
            for (int a = 0; a < nd; ++a) {
                const double gx = dshape_phys(a, 0);
                const double gy = dshape_phys(a, 1);
                const double gz = dshape_phys(a, 2);
                // B_a (6x3) columns for ux, uy, uz:
                const double Ba[3][6] = {
                    {gx, 0.0, 0.0, 0.0, gz, gy},
                    {0.0, gy, 0.0, gz, 0.0, gx},
                    {0.0, 0.0, gz, gy, gx, 0.0},
                };
                double CBa[3][6];
                for (int ca = 0; ca < 3; ++ca) {
                    for (int r = 0; r < 6; ++r) {
                        double s = 0.0;
                        for (int k = 0; k < 6; ++k) {
                            s += c_eff[r][k] * Ba[ca][k];
                        }
                        CBa[ca][r] = s * w_detJ;
                    }
                }
                for (int b = 0; b < nd; ++b) {
                    const double bx = dshape_phys(b, 0);
                    const double by = dshape_phys(b, 1);
                    const double bz = dshape_phys(b, 2);
                    const double Bb[3][6] = {
                        {bx, 0.0, 0.0, 0.0, bz, by},
                        {0.0, by, 0.0, bz, 0.0, bx},
                        {0.0, 0.0, bz, by, bx, 0.0},
                    };
                    const double m_ab = w_detJ * rho_eff * shape(a) * shape(b);
                    for (int ca = 0; ca < 3; ++ca) {
                        for (int cb = 0; cb < 3; ++cb) {
                            double val = (ca == cb) ? m_ab : 0.0;
                            for (int r = 0; r < 6; ++r) {
                                val += Bb[cb][r] * CBa[ca][r];
                            }
                            ke(3 * a + ca, 3 * b + cb) += val;
                        }
                    }
                }
            }
        }
        get_element_interleaved_vdofs(fes, e, vdofs);
        mat->AddSubMatrix(vdofs, vdofs, ke, 0);
    }

    mat->Finalize();
    if (ess_mask.size() == static_cast<size_t>(n_vdofs)) {
        const int *I = mat->HostReadI();
        const int *J = mat->HostReadJ();
        double *A = mat->HostReadWriteData();
        for (int row = 0; row < n_vdofs; ++row) {
            const bool r_ess = (ess_mask[static_cast<size_t>(row)] != 0u);
            for (int p = I[row]; p < I[row + 1]; ++p) {
                const int col = J[p];
                const bool c_ess = (ess_mask[static_cast<size_t>(col)] != 0u);
                if (r_ess || c_ess) {
                    A[p] = (row == col) ? 1.0 : 0.0;
                }
            }
        }
    }
    out_mat = std::move(mat);
    return true;
}

} // namespace

void CeedElasticOperator::release() noexcept
{
#if FULLMAG_HAS_CUDA_RUNTIME
#if FULLMAG_HAS_LIBCEED
    if (x_vec_ != nullptr) { CeedVectorDestroy(&x_vec_); x_vec_ = nullptr; }
    if (y_vec_ != nullptr) { CeedVectorDestroy(&y_vec_); y_vec_ = nullptr; }
    if (comp_op_ != nullptr) { CeedOperatorDestroy(&comp_op_); comp_op_ = nullptr; }
    for (auto &g : groups_) {
        if (g.sub_op != nullptr) { CeedOperatorDestroy(&g.sub_op); g.sub_op = nullptr; }
        if (g.qdata_vec != nullptr) { CeedVectorDestroy(&g.qdata_vec); g.qdata_vec = nullptr; }
        if (g.u_basis != nullptr) { CeedBasisDestroy(&g.u_basis); g.u_basis = nullptr; }
        if (g.qdata_rstr != nullptr) { CeedElemRestrictionDestroy(&g.qdata_rstr); g.qdata_rstr = nullptr; }
        if (g.u_rstr != nullptr) { CeedElemRestrictionDestroy(&g.u_rstr); g.u_rstr = nullptr; }
    }
    if (qf_apply_ != nullptr) { CeedQFunctionDestroy(&qf_apply_); qf_apply_ = nullptr; }
    if (ceed_ != nullptr) { CeedDestroy(&ceed_); ceed_ = nullptr; }
#endif
    for (auto &g : groups_) {
        if (g.d_base_geom != nullptr) { cudaFree(g.d_base_geom); g.d_base_geom = nullptr; }
        if (g.d_base_C21 != nullptr) { cudaFree(g.d_base_C21); g.d_base_C21 = nullptr; }
        if (g.d_base_E21 != nullptr) { cudaFree(g.d_base_E21); g.d_base_E21 = nullptr; }
        if (g.d_base_rho != nullptr) { cudaFree(g.d_base_rho); g.d_base_rho = nullptr; }
        if (g.d_base_etam != nullptr) { cudaFree(g.d_base_etam); g.d_base_etam = nullptr; }
        if (g.d_qdata != nullptr) { cudaFree(g.d_qdata); g.d_qdata = nullptr; }
    }
    groups_.clear();

    if (cusparse_fine_vec_ != nullptr) { cusparseDestroyDnVec(cusparse_fine_vec_); cusparse_fine_vec_ = nullptr; }
    if (cusparse_coarse_vec_ != nullptr) { cusparseDestroyDnVec(cusparse_coarse_vec_); cusparse_coarse_vec_ = nullptr; }
    if (cusparse_P_ != nullptr) { cusparseDestroySpMat(cusparse_P_); cusparse_P_ = nullptr; }
    if (cusparse_PT_ != nullptr) { cusparseDestroySpMat(cusparse_PT_); cusparse_PT_ = nullptr; }
    if (d_pmg_buf_ != nullptr) { cudaFree(d_pmg_buf_); d_pmg_buf_ = nullptr; }
    pmg_buf_bytes_ = 0;
    if (cusparse_handle_ != nullptr) { cusparseDestroy(cusparse_handle_); cusparse_handle_ = nullptr; }

    auto free_ptr = [](auto *&p) {
        if (p != nullptr) {
            cudaFree(p);
            p = nullptr;
        }
    };
    free_ptr(d_ess_mask_);
    free_ptr(d_work_in_);
    free_ptr(d_work_out_);
    free_ptr(d_diag_M_);
    free_ptr(d_diag_D_);
    free_ptr(d_diag_K_);
    free_ptr(d_inv_diag_);
    free_ptr(d_smooth_tmp_);
    free_ptr(d_P_offsets_);
    free_ptr(d_P_columns_);
    free_ptr(d_P_values_);
    free_ptr(d_PT_offsets_);
    free_ptr(d_PT_columns_);
    free_ptr(d_PT_values_);
    free_ptr(d_one_);
    free_ptr(d_zero_);
    if (ev_in_ != nullptr) { cudaEventDestroy(ev_in_); ev_in_ = nullptr; }
    if (ev_out_ != nullptr) { cudaEventDestroy(ev_out_); ev_out_ = nullptr; }
#endif
    if (!qf_temp_path_.empty()) {
        std::remove(qf_temp_path_.c_str());
        qf_temp_path_.clear();
    }
    initialized_ = false;
    uses_libceed_ = false;
    ceed_resource_.clear();
    n_dofs_ = 0;
    n_coarse_dofs_ = 0;
}

bool CeedElasticOperator::initialize(
    mfem::Mesh &mech_mesh,
    mfem::FiniteElementSpace &u_fespace,
    const std::unordered_map<uint32_t, ElasticRegionMaterial> &materials_by_marker,
    const std::vector<uint8_t> &essential_mask,
    double cM,
    double cD,
    double cK,
    cudaStream_t stream,
    std::string &error)
{
    release();
    n_dofs_ = u_fespace.GetVSize();
    if (n_dofs_ <= 0 || mech_mesh.GetNE() <= 0) {
        error = "CeedElasticOperator::initialize empty mechanical mesh/space";
        return false;
    }

    // 1. Inspect element geometries & order to choose LOR (Hex27 ONLY) vs 2-level p-MG (Tet10/Prism15)
    int max_order = 1;
    bool all_hex = true;
    std::map<mfem::Geometry::Type, std::vector<int>> geom_elems;
    for (int e = 0; e < mech_mesh.GetNE(); ++e) {
        const mfem::FiniteElement *fe = u_fespace.GetFE(e);
        max_order = std::max(max_order, fe->GetOrder());
        const mfem::Geometry::Type g = fe->GetGeomType();
        if (g != mfem::Geometry::CUBE) {
            all_hex = false;
        }
        geom_elems[g].push_back(e);
    }
    if (max_order >= 2 && all_hex) {
        hierarchy_kind_ = CeedPreconditionerHierarchyKind::LorHex27;
        n_coarse_dofs_ = n_dofs_;
    } else if (max_order >= 2) {
        hierarchy_kind_ = CeedPreconditionerHierarchyKind::PMgP2ToP1;
        n_coarse_dofs_ = 3 * mech_mesh.GetNV();
    } else {
        hierarchy_kind_ = CeedPreconditionerHierarchyKind::DirectP1;
        n_coarse_dofs_ = n_dofs_;
    }

    // 2. Upload essential DOF mask & pre-allocate work buffers
    std::vector<uint8_t> ess_host(static_cast<size_t>(n_dofs_), 0u);
    if (essential_mask.size() == static_cast<size_t>(n_dofs_)) {
        ess_host = essential_mask;
    }
    const size_t vec_bytes = static_cast<size_t>(n_dofs_) * sizeof(double);
    if (!check_cuda(cudaMalloc(reinterpret_cast<void **>(&d_ess_mask_), static_cast<size_t>(n_dofs_)),
                    "alloc ess mask", error) ||
        !check_cuda(cudaMemcpy(d_ess_mask_, ess_host.data(), static_cast<size_t>(n_dofs_),
                               cudaMemcpyHostToDevice), "upload ess mask", error) ||
        !check_cuda(cudaMalloc(reinterpret_cast<void **>(&d_work_in_), vec_bytes), "alloc work_in", error) ||
        !check_cuda(cudaMalloc(reinterpret_cast<void **>(&d_work_out_), vec_bytes), "alloc work_out", error) ||
        !check_cuda(cudaMalloc(reinterpret_cast<void **>(&d_diag_M_), vec_bytes), "alloc diag_M", error) ||
        !check_cuda(cudaMalloc(reinterpret_cast<void **>(&d_diag_D_), vec_bytes), "alloc diag_D", error) ||
        !check_cuda(cudaMalloc(reinterpret_cast<void **>(&d_diag_K_), vec_bytes), "alloc diag_K", error) ||
        !check_cuda(cudaMalloc(reinterpret_cast<void **>(&d_inv_diag_), vec_bytes), "alloc inv_diag", error) ||
        !check_cuda(cudaMalloc(reinterpret_cast<void **>(&d_smooth_tmp_), vec_bytes), "alloc smooth_tmp", error) ||
        !check_cuda(cudaEventCreateWithFlags(&ev_in_, cudaEventDisableTiming), "create ev_in", error) ||
        !check_cuda(cudaEventCreateWithFlags(&ev_out_, cudaEventDisableTiming), "create ev_out", error)) {
        release();
        return false;
    }

    // 3. Initialize libCEED GPU backend: /gpu/cuda/ref supports arbitrary non-tensor CeedBasisCreateH1
    //    (Hex27, Tet10, Prism15, Hex8, Tet4, Prism6) via NVRTC CUDA JIT kernels on GPU!
#if FULLMAG_HAS_LIBCEED
    const char *candidates[] = {"/gpu/cuda/ref", "/gpu/cuda/shared"};
    int ceed_rc = -1;
    for (const char *res : candidates) {
        Ceed trial = nullptr;
        if (CeedInit(res, &trial) == 0 && trial != nullptr) {
            ceed_ = trial;
            ceed_resource_ = res;
            ceed_rc = 0;
            break;
        }
    }
    if (ceed_rc != 0 || ceed_ == nullptr) {
        error = "CeedElasticOperator::initialize failed to initialize any CUDA libCEED backend";
        release();
        return false;
    }

    // Materialize QFunction source file in /tmp for NVRTC JIT (self-contained, CWD-independent)
    {
        static uint64_t s_qf_counter = 0;
        std::ostringstream path_ss;
        path_ss << "/tmp/fullmag_ceed_elastic_qf_" << static_cast<long>(::getpid())
                << "_" << (++s_qf_counter) << ".h";
        qf_temp_path_ = path_ss.str();
        std::ofstream ofs(qf_temp_path_, std::ios::binary | std::ios::trunc);
        if (!ofs.is_open()) {
            error = "CeedElasticOperator::initialize failed to write temporary QFunction header";
            release();
            return false;
        }
        ofs << kCeedElasticQfSource << "\n";
        ofs.close();
    }
    const std::string qf_spec = qf_temp_path_ + ":fullmag_elastic_pa_apply";
    if (!check_ceed(ceed_, CeedQFunctionCreateInterior(
            ceed_, 1, &fullmag_elastic_pa_apply_host, qf_spec.c_str(), &qf_apply_),
            "create QFunction", error) ||
        !check_ceed(ceed_, CeedQFunctionAddInput(qf_apply_, "du", 9, CEED_EVAL_GRAD), "add in du", error) ||
        !check_ceed(ceed_, CeedQFunctionAddInput(qf_apply_, "u", 3, CEED_EVAL_INTERP), "add in u", error) ||
        !check_ceed(ceed_, CeedQFunctionAddInput(qf_apply_, "qdata", 32, CEED_EVAL_NONE), "add in qdata", error) ||
        !check_ceed(ceed_, CeedQFunctionAddOutput(qf_apply_, "dv", 9, CEED_EVAL_GRAD), "add out dv", error) ||
        !check_ceed(ceed_, CeedQFunctionAddOutput(qf_apply_, "v", 3, CEED_EVAL_INTERP), "add out v", error) ||
        !check_ceed(ceed_, CeedCompositeOperatorCreate(ceed_, &comp_op_), "create composite op", error) ||
        !check_ceed(ceed_, CeedVectorCreate(ceed_, n_dofs_, &x_vec_), "create x_vec", error) ||
        !check_ceed(ceed_, CeedVectorCreate(ceed_, n_dofs_, &y_vec_), "create y_vec", error)) {
        release();
        return false;
    }

    // Per-component diagonal accumulators on host for dynamic GPU Jacobi P2 smoother updates across dt changes
    std::vector<double> diag_M_host(static_cast<size_t>(n_dofs_), 0.0);
    std::vector<double> diag_D_host(static_cast<size_t>(n_dofs_), 0.0);
    std::vector<double> diag_K_host(static_cast<size_t>(n_dofs_), 0.0);

    // 4. Build one libCEED sub-operator per element geometry group
    groups_.reserve(geom_elems.size());
    for (const auto &[geom, elems] : geom_elems) {
        bool topo_ok = false;
        const CeedElemTopology topo = mfem_geom_to_ceed_topo(geom, topo_ok);
        if (!topo_ok) {
            error = "CeedElasticOperator::initialize unsupported element geometry type";
            release();
            return false;
        }
        GeomGroupCeed grp{};
        grp.num_elem = static_cast<int>(elems.size());
        const mfem::FiniteElement *fe0 = u_fespace.GetFE(elems[0]);
        mfem::ElementTransformation *tr0 = mech_mesh.GetElementTransformation(elems[0]);
        const int nd = fe0->GetDof();
        const int q_order = 2 * fe0->GetOrder() + tr0->OrderW();
        const mfem::IntegrationRule &ir = mfem::IntRules.Get(geom, q_order);
        const int nq = ir.GetNPoints();
        grp.nqpts = nq;

        // Build CeedBasis from MFEM FiniteElement shape functions and IntegrationRule!
        std::vector<CeedScalar> interp(static_cast<size_t>(nq) * static_cast<size_t>(nd));
        std::vector<CeedScalar> grad(3u * static_cast<size_t>(nq) * static_cast<size_t>(nd));
        std::vector<CeedScalar> q_ref(3u * static_cast<size_t>(nq));
        std::vector<CeedScalar> q_weights(static_cast<size_t>(nq));
        mfem::Vector shape(nd);
        mfem::DenseMatrix dshape(nd, 3);
        for (int q = 0; q < nq; ++q) {
            const mfem::IntegrationPoint &ip = ir.IntPoint(q);
            fe0->CalcShape(ip, shape);
            fe0->CalcDShape(ip, dshape);
            q_ref[0 * nq + q] = ip.x;
            q_ref[1 * nq + q] = ip.y;
            q_ref[2 * nq + q] = ip.z;
            q_weights[q] = ip.weight;
            for (int a = 0; a < nd; ++a) {
                interp[static_cast<size_t>(q) * static_cast<size_t>(nd) + static_cast<size_t>(a)] = shape(a);
                for (int d = 0; d < 3; ++d) {
                    grad[(static_cast<size_t>(d) * static_cast<size_t>(nq) + static_cast<size_t>(q)) *
                             static_cast<size_t>(nd) +
                         static_cast<size_t>(a)] = dshape(a, d);
                }
            }
        }
        if (!check_ceed(ceed_, CeedBasisCreateH1(
                ceed_, topo, 3, nd, nq,
                interp.data(), grad.data(), q_ref.data(), q_weights.data(), &grp.u_basis),
                "create H1 basis", error)) {
            release();
            return false;
        }

        // Build element restriction offsets for Ordering::byVDIM (comp_stride = 1, offset = 3 * scalar_dof)
        std::vector<CeedInt> offsets(static_cast<size_t>(grp.num_elem) * static_cast<size_t>(nd));
        std::vector<double> h_base_geom(static_cast<size_t>(grp.num_elem) * static_cast<size_t>(nq) * 10u);
        std::vector<double> h_base_C21(static_cast<size_t>(grp.num_elem) * 21u);
        std::vector<double> h_base_E21(static_cast<size_t>(grp.num_elem) * 21u);
        std::vector<double> h_base_rho(static_cast<size_t>(grp.num_elem));
        std::vector<double> h_base_etam(static_cast<size_t>(grp.num_elem));

        mfem::Array<int> sdofs;
        mfem::DenseMatrix dshape_phys(nd, 3);
        for (int ge = 0; ge < grp.num_elem; ++ge) {
            const int e = elems[static_cast<size_t>(ge)];
            u_fespace.GetElementDofs(e, sdofs);
            for (int a = 0; a < nd; ++a) {
                offsets[static_cast<size_t>(ge) * static_cast<size_t>(nd) + static_cast<size_t>(a)] =
                    static_cast<CeedInt>(u_fespace.DofToVDof(sdofs[a], 0));
            }
            const uint32_t marker = static_cast<uint32_t>(mech_mesh.GetAttribute(e));
            auto it = materials_by_marker.find(marker);
            if (it == materials_by_marker.end()) {
                it = materials_by_marker.begin();
            }
            const ElasticRegionMaterial &m = it->second;
            mat6_to_upper21(m.c_lab, h_base_C21.data() + static_cast<size_t>(ge) * 21u);
            Mat6 eta_tot{};
            for (int r = 0; r < 6; ++r) {
                for (int c = 0; c < 6; ++c) {
                    eta_tot[r][c] = (m.has_kelvin_voigt ? m.eta_lab[r][c] : 0.0) +
                                    m.rayleigh_beta_s * m.c_lab[r][c];
                }
            }
            mat6_to_upper21(eta_tot, h_base_E21.data() + static_cast<size_t>(ge) * 21u);
            h_base_rho[static_cast<size_t>(ge)] = m.density_kg_m3;
            h_base_etam[static_cast<size_t>(ge)] = m.eta_m_per_s;

            mfem::ElementTransformation *tr = mech_mesh.GetElementTransformation(e);
            for (int q = 0; q < nq; ++q) {
                const mfem::IntegrationPoint &ip = ir.IntPoint(q);
                tr->SetIntPoint(&ip);
                const mfem::DenseMatrix &jinv = tr->InverseJacobian();
                const double w_detJ = ip.weight * std::abs(tr->Weight());
                const size_t base = (static_cast<size_t>(ge) * static_cast<size_t>(nq) + static_cast<size_t>(q)) * 10u;
                // MFEM InverseJacobian(d, j) = dxi_d / dx_j!
                for (int d = 0; d < 3; ++d) {
                    for (int j = 0; j < 3; ++j) {
                        h_base_geom[base + static_cast<size_t>(d * 3 + j)] = jinv(d, j);
                    }
                }
                h_base_geom[base + 9u] = w_detJ;

                // Accumulate exact M, D, K diagonal components for GPU Jacobi smoother
                fe0->CalcShape(ip, shape);
                fe0->CalcDShape(ip, dshape);
                mfem::Mult(dshape, jinv, dshape_phys);
                for (int a = 0; a < nd; ++a) {
                    const double gx = dshape_phys(a, 0);
                    const double gy = dshape_phys(a, 1);
                    const double gz = dshape_phys(a, 2);
                    const double Ba[3][6] = {
                        {gx, 0.0, 0.0, 0.0, gz, gy},
                        {0.0, gy, 0.0, gz, 0.0, gx},
                        {0.0, 0.0, gz, gy, gx, 0.0},
                    };
                    const int v0 = u_fespace.DofToVDof(sdofs[a], 0);
                    const double sh2 = w_detJ * shape(a) * shape(a);
                    for (int comp = 0; comp < 3; ++comp) {
                        double dm_val = sh2 * m.density_kg_m3;
                        double dd_val = sh2 * m.eta_m_per_s * m.density_kg_m3;
                        double dk_val = 0.0;
                        for (int r = 0; r < 6; ++r) {
                            for (int c = 0; c < 6; ++c) {
                                const double bbc = w_detJ * Ba[comp][r] * Ba[comp][c];
                                dk_val += bbc * m.c_lab[r][c];
                                dd_val += bbc * eta_tot[r][c];
                            }
                        }
                        const size_t idx = static_cast<size_t>(v0 + comp);
                        diag_M_host[idx] += dm_val;
                        diag_D_host[idx] += dd_val;
                        diag_K_host[idx] += dk_val;
                    }
                }
            }
        }

        auto upload_arr = [&](const std::vector<double> &src, double *&dst, const char *lbl) -> bool {
            const size_t bytes = src.size() * sizeof(double);
            return check_cuda(cudaMalloc(reinterpret_cast<void **>(&dst), bytes), lbl, error) &&
                   check_cuda(cudaMemcpy(dst, src.data(), bytes, cudaMemcpyHostToDevice), lbl, error);
        };
        const size_t qdata_count = static_cast<size_t>(grp.num_elem) * 32u * static_cast<size_t>(nq);
        if (!upload_arr(h_base_geom, grp.d_base_geom, "base_geom") ||
            !upload_arr(h_base_C21, grp.d_base_C21, "base_C21") ||
            !upload_arr(h_base_E21, grp.d_base_E21, "base_E21") ||
            !upload_arr(h_base_rho, grp.d_base_rho, "base_rho") ||
            !upload_arr(h_base_etam, grp.d_base_etam, "base_etam") ||
            !check_cuda(cudaMalloc(reinterpret_cast<void **>(&grp.d_qdata), qdata_count * sizeof(double)),
                        "alloc qdata", error)) {
            groups_.push_back(grp);
            release();
            return false;
        }

        const CeedInt qd_strides[3] = {1, nq, 32 * nq};
        if (!check_ceed(ceed_, CeedElemRestrictionCreate(
                ceed_, grp.num_elem, nd, 3, 1, n_dofs_,
                CEED_MEM_HOST, CEED_COPY_VALUES, offsets.data(), &grp.u_rstr),
                "create u_rstr", error) ||
            !check_ceed(ceed_, CeedElemRestrictionCreateStrided(
                ceed_, grp.num_elem, nq, 32, static_cast<CeedSize>(qdata_count),
                qd_strides, &grp.qdata_rstr), "create qdata_rstr", error) ||
            !check_ceed(ceed_, CeedVectorCreate(ceed_, static_cast<CeedSize>(qdata_count), &grp.qdata_vec),
                "create qdata_vec", error) ||
            !check_ceed(ceed_, CeedVectorSetArray(
                grp.qdata_vec, CEED_MEM_DEVICE, CEED_USE_POINTER, grp.d_qdata),
                "bind qdata device ptr", error) ||
            !check_ceed(ceed_, CeedOperatorCreate(ceed_, qf_apply_, nullptr, nullptr, &grp.sub_op),
                "create sub_op", error) ||
            !check_ceed(ceed_, CeedOperatorSetField(grp.sub_op, "du", grp.u_rstr, grp.u_basis, CEED_VECTOR_ACTIVE),
                "set field du", error) ||
            !check_ceed(ceed_, CeedOperatorSetField(grp.sub_op, "u", grp.u_rstr, grp.u_basis, CEED_VECTOR_ACTIVE),
                "set field u", error) ||
            !check_ceed(ceed_, CeedOperatorSetField(grp.sub_op, "qdata", grp.qdata_rstr, CEED_BASIS_NONE, grp.qdata_vec),
                "set field qdata", error) ||
            !check_ceed(ceed_, CeedOperatorSetField(grp.sub_op, "dv", grp.u_rstr, grp.u_basis, CEED_VECTOR_ACTIVE),
                "set field dv", error) ||
            !check_ceed(ceed_, CeedOperatorSetField(grp.sub_op, "v", grp.u_rstr, grp.u_basis, CEED_VECTOR_ACTIVE),
                "set field v", error) ||
            !check_ceed(ceed_, CeedCompositeOperatorAddSub(comp_op_, grp.sub_op),
                "add sub_op", error)) {
            groups_.push_back(grp);
            release();
            return false;
        }
        groups_.push_back(grp);
    }

    // Upload per-component M, D, K diagonals once (d_inv_diag_ is updated on GPU by update_coefficients!)
    if (!check_cuda(cudaMemcpy(d_diag_M_, diag_M_host.data(), vec_bytes, cudaMemcpyHostToDevice),
                    "upload diag_M", error) ||
        !check_cuda(cudaMemcpy(d_diag_D_, diag_D_host.data(), vec_bytes, cudaMemcpyHostToDevice),
                    "upload diag_D", error) ||
        !check_cuda(cudaMemcpy(d_diag_K_, diag_K_host.data(), vec_bytes, cudaMemcpyHostToDevice),
                    "upload diag_K", error)) {
        release();
        return false;
    }

    // Populate initial qdata and d_inv_diag_ on GPU
    if (!update_coefficients(cM, cD, cK, stream, error) ||
        !check_cuda(cudaStreamSynchronize(stream), "sync initial qdata", error)) {
        release();
        return false;
    }
    uses_libceed_ = true;

    // 5. If Tet10/Prism15 (PMgP2ToP1), build exact P1 -> P2 prolongation P and P^T on GPU!
    if (hierarchy_kind_ == CeedPreconditionerHierarchyKind::PMgP2ToP1) {
        mfem::H1_FECollection p1_fec(1, mech_mesh.Dimension());
        mfem::FiniteElementSpace p1_fes(&mech_mesh, &p1_fec, 3, mfem::Ordering::byVDIM);
        n_coarse_dofs_ = p1_fes.GetVSize();

        mfem::DiscreteLinearOperator prolong(&p1_fes, &u_fespace);
        prolong.AddDomainInterpolator(new mfem::IdentityInterpolator());
        prolong.Assemble();
        prolong.Finalize();
        const mfem::SparseMatrix &P_mat = prolong.SpMat();
        std::unique_ptr<mfem::SparseMatrix> PT_mat(mfem::Transpose(P_mat));

        auto upload_csr = [&](const mfem::SparseMatrix &M, int *&d_I, int *&d_J, double *&d_V) -> bool {
            const int rows = M.Height();
            const int nnz = M.NumNonZeroElems();
            return check_cuda(cudaMalloc(reinterpret_cast<void **>(&d_I), static_cast<size_t>(rows + 1) * sizeof(int)),
                              "alloc P I", error) &&
                   check_cuda(cudaMalloc(reinterpret_cast<void **>(&d_J), static_cast<size_t>(nnz) * sizeof(int)),
                              "alloc P J", error) &&
                   check_cuda(cudaMalloc(reinterpret_cast<void **>(&d_V), static_cast<size_t>(nnz) * sizeof(double)),
                              "alloc P V", error) &&
                   check_cuda(cudaMemcpy(d_I, M.HostReadI(), static_cast<size_t>(rows + 1) * sizeof(int),
                                         cudaMemcpyHostToDevice), "upload P I", error) &&
                   check_cuda(cudaMemcpy(d_J, M.HostReadJ(), static_cast<size_t>(nnz) * sizeof(int),
                                         cudaMemcpyHostToDevice), "upload P J", error) &&
                   check_cuda(cudaMemcpy(d_V, M.HostReadData(), static_cast<size_t>(nnz) * sizeof(double),
                                         cudaMemcpyHostToDevice), "upload P V", error);
        };
        const double h_one = 1.0;
        const double h_zero = 0.0;
        if (!upload_csr(P_mat, d_P_offsets_, d_P_columns_, d_P_values_) ||
            !upload_csr(*PT_mat, d_PT_offsets_, d_PT_columns_, d_PT_values_) ||
            !check_cuda(cudaMalloc(reinterpret_cast<void **>(&d_one_), sizeof(double)), "alloc d_one", error) ||
            !check_cuda(cudaMalloc(reinterpret_cast<void **>(&d_zero_), sizeof(double)), "alloc d_zero", error) ||
            !check_cuda(cudaMemcpy(d_one_, &h_one, sizeof(double), cudaMemcpyHostToDevice), "up d_one", error) ||
            !check_cuda(cudaMemcpy(d_zero_, &h_zero, sizeof(double), cudaMemcpyHostToDevice), "up d_zero", error) ||
            !check_cusparse(cusparseCreate(&cusparse_handle_), "create pmg cusparse", error) ||
            !check_cusparse(cusparseSetPointerMode(cusparse_handle_, CUSPARSE_POINTER_MODE_DEVICE),
                            "pmg device ptr mode", error) ||
            !check_cusparse(cusparseCreateCsr(
                &cusparse_P_, P_mat.Height(), P_mat.Width(), P_mat.NumNonZeroElems(),
                d_P_offsets_, d_P_columns_, d_P_values_,
                CUSPARSE_INDEX_32I, CUSPARSE_INDEX_32I, CUSPARSE_INDEX_BASE_ZERO, CUDA_R_64F),
                "create P", error) ||
            !check_cusparse(cusparseCreateCsr(
                &cusparse_PT_, PT_mat->Height(), PT_mat->Width(), PT_mat->NumNonZeroElems(),
                d_PT_offsets_, d_PT_columns_, d_PT_values_,
                CUSPARSE_INDEX_32I, CUSPARSE_INDEX_32I, CUSPARSE_INDEX_BASE_ZERO, CUDA_R_64F),
                "create PT", error) ||
            !check_cusparse(cusparseCreateDnVec(&cusparse_fine_vec_, n_dofs_, d_work_in_, CUDA_R_64F),
                            "create fine vec", error) ||
            !check_cusparse(cusparseCreateDnVec(&cusparse_coarse_vec_, n_coarse_dofs_, d_work_out_, CUDA_R_64F),
                            "create coarse vec", error)) {
            release();
            return false;
        }
        size_t buf1 = 0, buf2 = 0;
        if (!check_cusparse(cusparseSpMV_bufferSize(
                cusparse_handle_, CUSPARSE_OPERATION_NON_TRANSPOSE,
                d_one_, cusparse_P_, cusparse_coarse_vec_, d_one_, cusparse_fine_vec_,
                CUDA_R_64F, CUSPARSE_SPMV_ALG_DEFAULT, &buf1), "P buf size", error) ||
            !check_cusparse(cusparseSpMV_bufferSize(
                cusparse_handle_, CUSPARSE_OPERATION_NON_TRANSPOSE,
                d_one_, cusparse_PT_, cusparse_fine_vec_, d_zero_, cusparse_coarse_vec_,
                CUDA_R_64F, CUSPARSE_SPMV_ALG_DEFAULT, &buf2), "PT buf size", error)) {
            release();
            return false;
        }
        pmg_buf_bytes_ = std::max(buf1, buf2);
        if (pmg_buf_bytes_ > 0 &&
            !check_cuda(cudaMalloc(&d_pmg_buf_, pmg_buf_bytes_), "alloc pmg buf", error)) {
            release();
            return false;
        }
    }

    // Warm up libCEED operator once outside hot loop so NVRTC compilation completes BEFORE hot loop!
    if (!check_cuda(cudaMemsetAsync(d_work_in_, 0, vec_bytes, stream), "warmup zero in", error) ||
        !check_cuda(cudaMemsetAsync(d_work_out_, 0, vec_bytes, stream), "warmup zero out", error) ||
        !apply(d_work_in_, d_work_out_, stream, error) ||
        !check_cuda(cudaStreamSynchronize(stream), "warmup sync", error)) {
        release();
        return false;
    }

    initialized_ = true;
    return true;
#else
    (void)materials_by_marker;
    (void)essential_mask;
    (void)cM;
    (void)cD;
    (void)cK;
    (void)stream;
    error = "CeedElasticOperator requires FULLMAG_HAS_LIBCEED";
    release();
    return false;
#endif
}

bool CeedElasticOperator::update_coefficients(
    double cM,
    double cD,
    double cK,
    cudaStream_t stream,
    std::string &error, bool assembled_damping)
{
    // Order stream 0 (libCEED's CUDA execution stream) after caller non-blocking stream via GPU event (zero host sync!)
    if (stream != nullptr && ev_in_ != nullptr) {
        if (!check_cuda(cudaEventRecord(ev_in_, stream), "record ev_in update", error) ||
            !check_cuda(cudaStreamWaitEvent(nullptr, ev_in_, 0), "wait ev_in update", error)) {
            return false;
        }
    }
    for (auto &g : groups_) {
        const int total = g.num_elem * g.nqpts;
        if (total <= 0) {
            continue;
        }
        const int blocks = (total + kCeedBlockSize - 1) / kCeedBlockSize;
        update_ceed_qdata_kernel<<<blocks, kCeedBlockSize, 0, nullptr>>>(
            g.num_elem, g.nqpts,
            g.d_base_geom, g.d_base_C21, g.d_base_E21, g.d_base_rho, g.d_base_etam,
            cM, assembled_damping ? 0.0 : cD, cK, g.d_qdata);
    }
    if (!check_cuda(cudaPeekAtLastError(), "update_ceed_qdata_kernel", error)) {
        return false;
    }
    if (stream != nullptr && ev_out_ != nullptr) {
        if (!check_cuda(cudaEventRecord(ev_out_, nullptr), "record ev_out update", error) ||
            !check_cuda(cudaStreamWaitEvent(stream, ev_out_, 0), "wait ev_out update", error)) {
            return false;
        }
    }
    if (n_dofs_ > 0 && d_inv_diag_ != nullptr && d_diag_M_ != nullptr &&
        d_diag_D_ != nullptr && d_diag_K_ != nullptr) {
        const int blocks = (n_dofs_ + kCeedBlockSize - 1) / kCeedBlockSize;
        update_ceed_inv_diag_kernel<<<blocks, kCeedBlockSize, 0, stream>>>(
            n_dofs_, d_ess_mask_, d_diag_M_, d_diag_D_, d_diag_K_, cM, cD, cK, d_inv_diag_);
        if (!check_cuda(cudaPeekAtLastError(), "update_ceed_inv_diag_kernel", error)) {
            return false;
        }
    }
    return true;
}

bool CeedElasticOperator::apply(
    const double *d_x,
    double *d_y,
    cudaStream_t stream,
    std::string &error) const
{
#if FULLMAG_HAS_LIBCEED
    if (!uses_libceed_ || comp_op_ == nullptr) {
        error = "CeedElasticOperator::apply called before initialize";
        return false;
    }
    // Order stream 0 (libCEED's CUDA execution stream) after caller non-blocking stream via GPU event (zero host sync!)
    if (stream != nullptr && ev_in_ != nullptr) {
        if (!check_cuda(cudaEventRecord(ev_in_, stream), "record ev_in apply", error) ||
            !check_cuda(cudaStreamWaitEvent(nullptr, ev_in_, 0), "wait ev_in apply", error)) {
            return false;
        }
    }
    const int blocks = (n_dofs_ + kCeedBlockSize - 1) / kCeedBlockSize;
    ceed_mask_zero_ess_kernel<<<blocks, kCeedBlockSize, 0, nullptr>>>(n_dofs_, d_ess_mask_, d_x, d_work_in_);
    if (!check_cuda(cudaPeekAtLastError(), "ceed_mask_zero_ess_kernel", error)) {
        return false;
    }
    // Bind existing GPU pointers directly (ZERO H2D/D2H copies!)
    if (!check_ceed(ceed_, CeedVectorSetArray(x_vec_, CEED_MEM_DEVICE, CEED_USE_POINTER, d_work_in_),
                    "bind x_vec", error) ||
        !check_ceed(ceed_, CeedVectorSetArray(y_vec_, CEED_MEM_DEVICE, CEED_USE_POINTER, d_y),
                    "bind y_vec", error) ||
        !check_ceed(ceed_, CeedOperatorApply(comp_op_, x_vec_, y_vec_, CEED_REQUEST_IMMEDIATE),
                    "CeedOperatorApply", error)) {
        return false;
    }
    ceed_restore_ess_identity_kernel<<<blocks, kCeedBlockSize, 0, nullptr>>>(n_dofs_, d_ess_mask_, d_x, d_y);
    if (!check_cuda(cudaPeekAtLastError(), "ceed_restore_ess_identity_kernel", error)) {
        return false;
    }
    if (stream != nullptr && ev_out_ != nullptr) {
        if (!check_cuda(cudaEventRecord(ev_out_, nullptr), "record ev_out apply", error) ||
            !check_cuda(cudaStreamWaitEvent(stream, ev_out_, 0), "wait ev_out apply", error)) {
            return false;
        }
    }
    return true;
#else
    (void)d_x;
    (void)d_y;
    (void)stream;
    error = "CeedElasticOperator::apply requires FULLMAG_HAS_LIBCEED";
    return false;
#endif
}

bool CeedElasticOperator::restrict_p2_to_p1(
    const double *d_fine,
    double *d_coarse,
    cudaStream_t stream,
    std::string &error) const
{
    if (hierarchy_kind_ != CeedPreconditionerHierarchyKind::PMgP2ToP1 || cusparse_PT_ == nullptr) {
        error = "CeedElasticOperator::restrict_p2_to_p1 called on non-p-MG operator";
        return false;
    }
    return check_cusparse(cusparseSetStream(cusparse_handle_, stream), "PT stream", error) &&
           check_cusparse(cusparseDnVecSetValues(cusparse_fine_vec_, const_cast<double *>(d_fine)), "PT x", error) &&
           check_cusparse(cusparseDnVecSetValues(cusparse_coarse_vec_, d_coarse), "PT y", error) &&
           check_cusparse(cusparseSpMV(
               cusparse_handle_, CUSPARSE_OPERATION_NON_TRANSPOSE,
               d_one_, cusparse_PT_, cusparse_fine_vec_, d_zero_, cusparse_coarse_vec_,
               CUDA_R_64F, CUSPARSE_SPMV_ALG_DEFAULT, d_pmg_buf_), "PT SpMV", error);
}

bool CeedElasticOperator::prolongate_p1_to_p2_add(
    const double *d_coarse,
    double *d_fine,
    cudaStream_t stream,
    std::string &error) const
{
    if (hierarchy_kind_ != CeedPreconditionerHierarchyKind::PMgP2ToP1 || cusparse_P_ == nullptr) {
        error = "CeedElasticOperator::prolongate_p1_to_p2_add called on non-p-MG operator";
        return false;
    }
    return check_cusparse(cusparseSetStream(cusparse_handle_, stream), "P stream", error) &&
           check_cusparse(cusparseDnVecSetValues(cusparse_coarse_vec_, const_cast<double *>(d_coarse)), "P x", error) &&
           check_cusparse(cusparseDnVecSetValues(cusparse_fine_vec_, d_fine), "P y", error) &&
           check_cusparse(cusparseSpMV(
               cusparse_handle_, CUSPARSE_OPERATION_NON_TRANSPOSE,
               d_one_, cusparse_P_, cusparse_coarse_vec_, d_one_, cusparse_fine_vec_,
               CUDA_R_64F, CUSPARSE_SPMV_ALG_DEFAULT, d_pmg_buf_), "P SpMV", error);
}

bool CeedElasticOperator::apply_p2_smoother(
    const double *d_b,
    double *d_x,
    double omega,
    cudaStream_t stream,
    std::string &error) const
{
    if (!apply(d_x, d_smooth_tmp_, stream, error)) {
        return false;
    }
    const int blocks = (n_dofs_ + kCeedBlockSize - 1) / kCeedBlockSize;
    ceed_jacobi_smooth_kernel<<<blocks, kCeedBlockSize, 0, stream>>>(
        n_dofs_, d_ess_mask_, d_inv_diag_, d_b, d_smooth_tmp_, omega, d_x);
    return check_cuda(cudaPeekAtLastError(), "ceed_jacobi_smooth_kernel", error);
}

bool CeedElasticOperator::build_coarse_sparse_matrix(
    mfem::Mesh &mech_mesh,
    mfem::FiniteElementSpace &u_fespace,
    const std::unordered_map<uint32_t, ElasticRegionMaterial> &materials_by_marker,
    const std::vector<uint8_t> &essential_mask,
    double cM,
    double cD,
    double cK,
    std::unique_ptr<mfem::SparseMatrix> &out_coarse_mat,
    std::vector<uint8_t> &out_coarse_ess_mask,
    std::string &error) const
{
    if (hierarchy_kind_ == CeedPreconditionerHierarchyKind::LorHex27) {
        // Strictly tensor-product Hex27: use MFEM's LORDiscretization (Gauss-Lobatto Q1 refined mesh)!
        mfem::LORDiscretization lor(u_fespace, mfem::BasisType::GaussLobatto);
        mfem::FiniteElementSpace &lor_fes = lor.GetFESpace();
        mfem::Mesh *lor_mesh = lor_fes.GetMesh();
        if (lor_mesh == nullptr || lor_fes.GetVSize() != u_fespace.GetVSize()) {
            error = "CeedElasticOperator LORDiscretization DOF count mismatch with Hex27 space";
            return false;
        }
        out_coarse_ess_mask = essential_mask;
        return assemble_anisotropic_elastic_sparse_matrix(
            *lor_mesh, lor_fes, materials_by_marker, out_coarse_ess_mask, cM, cD, cK, out_coarse_mat, error);
    }

    if (hierarchy_kind_ == CeedPreconditionerHierarchyKind::PMgP2ToP1) {
        // Tet10 / Prism15: assemble P1 coarse matrix on vertex space!
        mfem::H1_FECollection p1_fec(1, mech_mesh.Dimension());
        mfem::FiniteElementSpace p1_fes(&mech_mesh, &p1_fec, 3, mfem::Ordering::byVDIM);
        const int nc = p1_fes.GetVSize();
        out_coarse_ess_mask.assign(static_cast<size_t>(nc), 0u);
        if (essential_mask.size() == static_cast<size_t>(u_fespace.GetVSize())) {
            // Map P2 essential vertex DOFs cleanly to P1 vertex DOFs (first nv scalar DOFs in MFEM H1!)
            const int nv = mech_mesh.GetNV();
            for (int v = 0; v < nv; ++v) {
                for (int comp = 0; comp < 3; ++comp) {
                    const int p2_vd = u_fespace.DofToVDof(v, comp);
                    const int p1_vd = p1_fes.DofToVDof(v, comp);
                    if (p2_vd >= 0 && p2_vd < static_cast<int>(essential_mask.size()) &&
                        p1_vd >= 0 && p1_vd < nc &&
                        essential_mask[static_cast<size_t>(p2_vd)] != 0u) {
                        out_coarse_ess_mask[static_cast<size_t>(p1_vd)] = 1u;
                    }
                }
            }
        }
        return assemble_anisotropic_elastic_sparse_matrix(
            mech_mesh, p1_fes, materials_by_marker, out_coarse_ess_mask, cM, cD, cK, out_coarse_mat, error);
    }

    // DirectP1: standard sparse assembly on u_fespace
    out_coarse_ess_mask = essential_mask;
    return assemble_anisotropic_elastic_sparse_matrix(
        mech_mesh, u_fespace, materials_by_marker, out_coarse_ess_mask, cM, cD, cK, out_coarse_mat, error);
}

#else // !(FULLMAG_HAS_MFEM_STACK && FULLMAG_HAS_CUDA_RUNTIME)

void CeedElasticOperator::release() noexcept
{
    initialized_ = false;
    uses_libceed_ = false;
    n_dofs_ = 0;
    n_coarse_dofs_ = 0;
}

#endif // FULLMAG_HAS_MFEM_STACK && FULLMAG_HAS_CUDA_RUNTIME

} // namespace fullmag::fem
