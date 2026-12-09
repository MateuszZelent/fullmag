/*
 * Stream-ordered device-resident OE-F2 H_0(curl) x H^1_0 vector-potential
 * solver (cuDSS LU S_beta + cuDSS SPD M_H1).
 *
 * Preassembles the constant sparse exact-sequence operators L_J, S_beta (or
 * SPD K_scaled), C_curl, P_{x,y,z}, and M_H1 once on setup, uploads them to
 * GPU memory, and factorizes S_beta and M_H1 via cuDSS. Each stage call
 * `evaluate_device()` runs entirely on the caller's CUDA stream with zero
 * host-device transfers and zero host synchronizations.
 */

#include "gpu/cuda/interactions/oersted/vector_potential_gpu.hpp"

#include <chrono>
#include <cmath>
#include <cstddef>
#include <cstdint>
#include <limits>
#include <map>
#include <string>
#include <utility>
#include <vector>

#if defined(FULLMAG_HAS_CUDA_RUNTIME) && FULLMAG_HAS_CUDA_RUNTIME && \
    defined(FULLMAG_FEM_CUDSS_ENABLED) && FULLMAG_FEM_CUDSS_ENABLED && \
    defined(FULLMAG_HAS_MFEM_STACK) && FULLMAG_HAS_MFEM_STACK
#define FULLMAG_GPU_OEF2_ENABLED 1
#include "cpu/mfem/common/sparse_linear_solver.hpp"
#include "cpu/mfem/interactions/oersted/vector_potential.hpp"
#include <cuda_runtime.h>
#include <cudss.h>
#include <mfem.hpp>
#else
#define FULLMAG_GPU_OEF2_ENABLED 0
#endif

namespace fullmag::fem::oersted {

#if FULLMAG_GPU_OEF2_ENABLED

namespace {

constexpr int kBlockSize = 256;

bool cuda_ok(cudaError_t rc, const char *what, std::string &error)
{
    if (rc == cudaSuccess) {
        return true;
    }
    error = std::string("GpuVectorPotentialSolver CUDA ") + what + " failed: " +
            cudaGetErrorString(rc);
    return false;
}

bool cudss_ok(cudssStatus_t st, const char *what, std::string &error)
{
    if (st == CUDSS_STATUS_SUCCESS) {
        return true;
    }
    error = std::string("GpuVectorPotentialSolver cuDSS ") + what +
            " failed with status " + std::to_string(static_cast<int>(st));
    return false;
}

template <typename T>
void free_dev(T *&ptr) noexcept
{
    if (ptr != nullptr) {
        cudaFree(ptr);
        ptr = nullptr;
    }
}

struct DeviceCsrMatrix {
    int rows = 0;
    int cols = 0;
    int nnz = 0;
    int *d_row_ptr = nullptr;
    int *d_col_idx = nullptr;
    double *d_vals = nullptr;

    void destroy() noexcept
    {
        free_dev(d_row_ptr);
        free_dev(d_col_idx);
        free_dev(d_vals);
        rows = 0;
        cols = 0;
        nnz = 0;
    }

    ~DeviceCsrMatrix() { destroy(); }
};

struct HostCsrMatrix {
    int rows = 0;
    int cols = 0;
    std::vector<int> row_ptr;
    std::vector<int> col_idx;
    std::vector<double> vals;
};

bool upload_csr(const HostCsrMatrix &host, DeviceCsrMatrix &dev, std::string &error)
{
    dev.destroy();
    dev.rows = host.rows;
    dev.cols = host.cols;
    dev.nnz = static_cast<int>(host.vals.size());
    const size_t rp_bytes = static_cast<size_t>(host.rows + 1) * sizeof(int);
    if (!cuda_ok(cudaMalloc(&dev.d_row_ptr, rp_bytes), "cudaMalloc(row_ptr)", error) ||
        !cuda_ok(cudaMemcpy(dev.d_row_ptr, host.row_ptr.data(), rp_bytes, cudaMemcpyHostToDevice),
                 "cudaMemcpy(row_ptr)", error)) {
        dev.destroy();
        return false;
    }
    if (dev.nnz > 0) {
        const size_t ci_bytes = static_cast<size_t>(dev.nnz) * sizeof(int);
        const size_t v_bytes = static_cast<size_t>(dev.nnz) * sizeof(double);
        if (!cuda_ok(cudaMalloc(&dev.d_col_idx, ci_bytes), "cudaMalloc(col_idx)", error) ||
            !cuda_ok(cudaMalloc(&dev.d_vals, v_bytes), "cudaMalloc(vals)", error) ||
            !cuda_ok(cudaMemcpy(dev.d_col_idx, host.col_idx.data(), ci_bytes, cudaMemcpyHostToDevice),
                     "cudaMemcpy(col_idx)", error) ||
            !cuda_ok(cudaMemcpy(dev.d_vals, host.vals.data(), v_bytes, cudaMemcpyHostToDevice),
                     "cudaMemcpy(vals)", error)) {
            dev.destroy();
            return false;
        }
    }
    return true;
}

HostCsrMatrix mfem_csr_to_host(const mfem::SparseMatrix &mat, double scale = 1.0)
{
    HostCsrMatrix out;
    out.rows = mat.Height();
    out.cols = mat.Width();
    const int *I = mat.GetI();
    const int *J = mat.GetJ();
    const double *A = mat.GetData();
    const int nnz = I[out.rows];
    out.row_ptr.assign(I, I + out.rows + 1);
    out.col_idx.assign(J, J + nnz);
    out.vals.resize(static_cast<size_t>(nnz));
    for (int k = 0; k < nnz; ++k) {
        out.vals[static_cast<size_t>(k)] = A[k] * scale;
    }
    return out;
}

HostCsrMatrix extract_lower_triangular_csr(const mfem::SparseMatrix &mat)
{
    HostCsrMatrix out;
    out.rows = mat.Height();
    out.cols = mat.Width();
    out.row_ptr.resize(static_cast<size_t>(out.rows) + 1u, 0);
    const int *I = mat.GetI();
    const int *J = mat.GetJ();
    const double *A = mat.GetData();
    for (int r = 0; r < out.rows; ++r) {
        for (int k = I[r]; k < I[r + 1]; ++k) {
            if (J[k] <= r) {
                out.col_idx.push_back(J[k]);
                out.vals.push_back(A[k]);
            }
        }
        out.row_ptr[static_cast<size_t>(r + 1)] = static_cast<int>(out.col_idx.size());
    }
    return out;
}

mfem::SparseMatrix extract_submatrix_csr(
    const mfem::SparseMatrix &source,
    const std::vector<int> &row_int_to_full,
    const std::vector<int> &col_full_to_int,
    int n_cols_int,
    double scale)
{
    const int n_rows_int = static_cast<int>(row_int_to_full.size());
    const int *src_i = source.GetI();
    const int *src_j = source.GetJ();
    const double *src_a = source.GetData();

    std::vector<int> dst_i(static_cast<size_t>(n_rows_int) + 1u, 0);
    std::vector<int> dst_j;
    std::vector<double> dst_a;
    for (int r = 0; r < n_rows_int; ++r) {
        const int full_r = row_int_to_full[static_cast<size_t>(r)];
        for (int k = src_i[full_r]; k < src_i[full_r + 1]; ++k) {
            const int mapped_c = col_full_to_int[static_cast<size_t>(src_j[k])];
            if (mapped_c >= 0) {
                dst_j.push_back(mapped_c);
                dst_a.push_back(src_a[k] * scale);
            }
        }
        dst_i[static_cast<size_t>(r + 1)] = static_cast<int>(dst_j.size());
    }

    int *out_i = new int[dst_i.size()];
    int *out_j = new int[std::max<size_t>(1u, dst_j.size())];
    double *out_a = new double[std::max<size_t>(1u, dst_a.size())];
    std::copy(dst_i.begin(), dst_i.end(), out_i);
    std::copy(dst_j.begin(), dst_j.end(), out_j);
    std::copy(dst_a.begin(), dst_a.end(), out_a);
    return mfem::SparseMatrix(out_i, out_j, out_a, n_rows_int, n_cols_int);
}

HostCsrMatrix extract_rows_csr(
    const mfem::SparseMatrix &source,
    const std::vector<int> &row_int_to_full,
    double scale)
{
    HostCsrMatrix out;
    out.rows = static_cast<int>(row_int_to_full.size());
    out.cols = source.Width();
    out.row_ptr.resize(static_cast<size_t>(out.rows) + 1u, 0);
    const int *I = source.GetI();
    const int *J = source.GetJ();
    const double *A = source.GetData();
    for (int r = 0; r < out.rows; ++r) {
        const int full_r = row_int_to_full[static_cast<size_t>(r)];
        for (int k = I[full_r]; k < I[full_r + 1]; ++k) {
            out.col_idx.push_back(J[k]);
            out.vals.push_back(A[k] * scale);
        }
        out.row_ptr[static_cast<size_t>(r + 1)] = static_cast<int>(out.col_idx.size());
    }
    return out;
}

HostCsrMatrix extract_cols_csr(
    const mfem::SparseMatrix &source,
    const std::vector<int> &col_full_to_int,
    int n_cols_int,
    double scale)
{
    HostCsrMatrix out;
    out.rows = source.Height();
    out.cols = n_cols_int;
    out.row_ptr.resize(static_cast<size_t>(out.rows) + 1u, 0);
    const int *I = source.GetI();
    const int *J = source.GetJ();
    const double *A = source.GetData();
    for (int r = 0; r < out.rows; ++r) {
        for (int k = I[r]; k < I[r + 1]; ++k) {
            const int mapped_c = col_full_to_int[static_cast<size_t>(J[k])];
            if (mapped_c >= 0) {
                out.col_idx.push_back(mapped_c);
                out.vals.push_back(A[k] * scale);
            }
        }
        out.row_ptr[static_cast<size_t>(r + 1)] = static_cast<int>(out.col_idx.size());
    }
    return out;
}

void assemble_rt_to_h1_projection_matrices(
    mfem::Mesh &mesh,
    mfem::FiniteElementSpace &rt_space,
    mfem::FiniteElementSpace &scalar_h1_space,
    double inv_vol_scale,
    HostCsrMatrix &px_out,
    HostCsrMatrix &py_out,
    HostCsrMatrix &pz_out)
{
    const int n_h1 = scalar_h1_space.GetVSize();
    const int n_rt = rt_space.GetVSize();
    std::vector<std::map<int, double>> rows_x(static_cast<size_t>(n_h1));
    std::vector<std::map<int, double>> rows_y(static_cast<size_t>(n_h1));
    std::vector<std::map<int, double>> rows_z(static_cast<size_t>(n_h1));

    mfem::Array<int> h1_dofs;
    mfem::Array<int> rt_dofs;
    mfem::Vector h1_shape;
    mfem::DenseMatrix rt_vshape;

    for (int elem = 0; elem < mesh.GetNE(); ++elem) {
        const mfem::FiniteElement *fe_h1 = scalar_h1_space.GetFE(elem);
        const mfem::FiniteElement *fe_rt = rt_space.GetFE(elem);
        mfem::ElementTransformation *tr = mesh.GetElementTransformation(elem);
        scalar_h1_space.GetElementDofs(elem, h1_dofs);
        rt_space.GetElementDofs(elem, rt_dofs);
        const int n_loc_h1 = fe_h1->GetDof();
        const int n_loc_rt = fe_rt->GetDof();
        h1_shape.SetSize(n_loc_h1);
        rt_vshape.SetSize(n_loc_rt, 3);

        const int order = std::max(2, 2 * fe_h1->GetOrder() + tr->OrderW());
        const mfem::IntegrationRule &ir = mfem::IntRules.Get(fe_h1->GetGeomType(), order);
        for (int q = 0; q < ir.GetNPoints(); ++q) {
            const mfem::IntegrationPoint &ip = ir.IntPoint(q);
            tr->SetIntPoint(&ip);
            const double weight = tr->Weight() * ip.weight * inv_vol_scale;
            fe_h1->CalcShape(ip, h1_shape);
            fe_rt->CalcPhysVShape(*tr, rt_vshape);

            for (int i = 0; i < n_loc_h1; ++i) {
                const int row = h1_dofs[i];
                const double w_phi = h1_shape[i] * weight;
                auto &rx = rows_x[static_cast<size_t>(row)];
                auto &ry = rows_y[static_cast<size_t>(row)];
                auto &rz = rows_z[static_cast<size_t>(row)];
                for (int k = 0; k < n_loc_rt; ++k) {
                    const int raw_rt = rt_dofs[k];
                    const int col = raw_rt < 0 ? (-1 - raw_rt) : raw_rt;
                    const double sgn = raw_rt < 0 ? -1.0 : 1.0;
                    const double factor = w_phi * sgn;
                    rx[col] += factor * rt_vshape(k, 0);
                    ry[col] += factor * rt_vshape(k, 1);
                    rz[col] += factor * rt_vshape(k, 2);
                }
            }
        }
    }

    auto finalize = [n_h1, n_rt](const std::vector<std::map<int, double>> &rows, HostCsrMatrix &out) {
        out.rows = n_h1;
        out.cols = n_rt;
        out.row_ptr.assign(static_cast<size_t>(n_h1) + 1u, 0);
        out.col_idx.clear();
        out.vals.clear();
        for (int r = 0; r < n_h1; ++r) {
            for (const auto &kv : rows[static_cast<size_t>(r)]) {
                if (kv.second != 0.0) {
                    out.col_idx.push_back(kv.first);
                    out.vals.push_back(kv.second);
                }
            }
            out.row_ptr[static_cast<size_t>(r + 1)] = static_cast<int>(out.col_idx.size());
        }
    };
    finalize(rows_x, px_out);
    finalize(rows_y, py_out);
    finalize(rows_z, pz_out);
}

__global__ void csr_spmv_padded_kernel(
    int rows,
    int total_out_rows,
    const int * __restrict__ row_ptr,
    const int * __restrict__ col_idx,
    const double * __restrict__ vals,
    const double * __restrict__ x,
    double * __restrict__ y)
{
    const int r = blockIdx.x * blockDim.x + threadIdx.x;
    if (r >= total_out_rows) {
        return;
    }
    if (r >= rows) {
        y[r] = 0.0;
        return;
    }
    double sum = 0.0;
    const int start = row_ptr[r];
    const int end = row_ptr[r + 1];
    for (int k = start; k < end; ++k) {
        sum += vals[k] * x[col_idx[k]];
    }
    y[r] = sum;
}

__global__ void csr_spmv_3comp_kernel(
    int rows,
    const int * __restrict__ px_rp, const int * __restrict__ px_ci, const double * __restrict__ px_v,
    const int * __restrict__ py_rp, const int * __restrict__ py_ci, const double * __restrict__ py_v,
    const int * __restrict__ pz_rp, const int * __restrict__ pz_ci, const double * __restrict__ pz_v,
    const double * __restrict__ h_rt0,
    double * __restrict__ rhs_x,
    double * __restrict__ rhs_y,
    double * __restrict__ rhs_z)
{
    const int r = blockIdx.x * blockDim.x + threadIdx.x;
    if (r >= rows) {
        return;
    }
    double sx = 0.0;
    for (int k = px_rp[r]; k < px_rp[r + 1]; ++k) {
        sx += px_v[k] * h_rt0[px_ci[k]];
    }
    double sy = 0.0;
    for (int k = py_rp[r]; k < py_rp[r + 1]; ++k) {
        sy += py_v[k] * h_rt0[py_ci[k]];
    }
    double sz = 0.0;
    for (int k = pz_rp[r]; k < pz_rp[r + 1]; ++k) {
        sz += pz_v[k] * h_rt0[pz_ci[k]];
    }
    rhs_x[r] = sx;
    rhs_y[r] = sy;
    rhs_z[r] = sz;
}

struct CudssSystem {
    int n = 0;
    DeviceCsrMatrix matrix;
    cudssHandle_t handle = nullptr;
    cudssConfig_t config = nullptr;
    cudssData_t data = nullptr;
    cudssMatrix_t mat_desc = nullptr;
    cudssMatrix_t rhs_desc = nullptr;
    cudssMatrix_t sol_desc = nullptr;
    double *d_rhs = nullptr;
    double *d_sol = nullptr;

    void destroy() noexcept
    {
        if (sol_desc != nullptr) { cudssMatrixDestroy(sol_desc); sol_desc = nullptr; }
        if (rhs_desc != nullptr) { cudssMatrixDestroy(rhs_desc); rhs_desc = nullptr; }
        if (mat_desc != nullptr) { cudssMatrixDestroy(mat_desc); mat_desc = nullptr; }
        if (data != nullptr && handle != nullptr) { cudssDataDestroy(handle, data); data = nullptr; }
        if (config != nullptr) { cudssConfigDestroy(config); config = nullptr; }
        if (handle != nullptr) { cudssDestroy(handle); handle = nullptr; }
        free_dev(d_rhs);
        free_dev(d_sol);
        matrix.destroy();
        n = 0;
    }

    ~CudssSystem() { destroy(); }

    bool init(
        const HostCsrMatrix &host_mat,
        bool is_spd_lower,
        double relative_tolerance,
        cudaStream_t stream,
        std::string &error)
    {
        destroy();
        n = host_mat.rows;
        if (n <= 0) {
            return true;
        }
        if (!upload_csr(host_mat, matrix, error)) {
            return false;
        }
        const size_t vec_bytes = static_cast<size_t>(n) * sizeof(double);
        if (!cuda_ok(cudaMalloc(&d_rhs, vec_bytes), "cudaMalloc(cudss rhs)", error) ||
            !cuda_ok(cudaMalloc(&d_sol, vec_bytes), "cudaMalloc(cudss sol)", error) ||
            !cuda_ok(cudaMemsetAsync(d_rhs, 0, vec_bytes, stream), "memset rhs", error) ||
            !cuda_ok(cudaMemsetAsync(d_sol, 0, vec_bytes, stream), "memset sol", error)) {
            destroy();
            return false;
        }

        const cudssMatrixType_t mtype = is_spd_lower ? CUDSS_MTYPE_SPD : CUDSS_MTYPE_GENERAL;
        const cudssMatrixViewType_t mview = is_spd_lower ? CUDSS_MVIEW_LOWER : CUDSS_MVIEW_FULL;

        if (!cudss_ok(cudssCreate(&handle), "create handle", error) ||
            !cudss_ok(cudssSetStream(handle, stream), "set stream", error) ||
            !cudss_ok(cudssConfigCreate(&config), "create config", error) ||
            !cudss_ok(cudssDataCreate(handle, &data), "create data", error)) {
            destroy();
            return false;
        }

        if (!is_spd_lower) {
            const auto pivot_eps_alg = CUDSS_PIVOT_EPSILON_ALG_SCALED;
            const int ir_n_steps = 5;
            const double ir_tol = std::max(1.0e-13, 0.1 * relative_tolerance);
            if (!cudss_ok(cudssConfigSet(config, CUDSS_CONFIG_PIVOT_EPSILON_ALG,
                                         &pivot_eps_alg, sizeof(pivot_eps_alg)),
                          "set pivot_eps_alg", error) ||
                !cudss_ok(cudssConfigSet(config, CUDSS_CONFIG_IR_N_STEPS,
                                         &ir_n_steps, sizeof(ir_n_steps)),
                          "set ir_n_steps", error) ||
                !cudss_ok(cudssConfigSet(config, CUDSS_CONFIG_IR_TOL,
                                         &ir_tol, sizeof(ir_tol)),
                          "set ir_tol", error)) {
                destroy();
                return false;
            }
        }

        const int64_t n64 = static_cast<int64_t>(n);
        const int64_t nnz64 = static_cast<int64_t>(matrix.nnz);
        if (!cudss_ok(cudssMatrixCreateCsr(&mat_desc, n64, n64, nnz64,
                                           matrix.d_row_ptr, nullptr,
                                           matrix.d_col_idx, matrix.d_vals,
                                           CUDSS_R_32I, CUDSS_R_32I, CUDSS_R_64F,
                                           mtype, mview, CUDSS_BASE_ZERO),
                      "create CSR matrix", error) ||
            !cudss_ok(cudssMatrixCreateDn(&rhs_desc, n64, 1, n64, d_rhs,
                                          CUDSS_R_64F, CUDSS_LAYOUT_COL_MAJOR),
                      "create RHS", error) ||
            !cudss_ok(cudssMatrixCreateDn(&sol_desc, n64, 1, n64, d_sol,
                                          CUDSS_R_64F, CUDSS_LAYOUT_COL_MAJOR),
                      "create SOL", error) ||
            !cudss_ok(cudssExecute(handle, CUDSS_PHASE_ANALYSIS, config, data,
                                   mat_desc, sol_desc, rhs_desc),
                      "analysis", error) ||
            !cudss_ok(cudssExecute(handle, CUDSS_PHASE_FACTORIZATION, config, data,
                                   mat_desc, sol_desc, rhs_desc),
                      "factorization", error) ||
            !cuda_ok(cudaStreamSynchronize(stream), "sync setup factorization", error)) {
            destroy();
            return false;
        }
        int info = -1;
        size_t written = 0;
        if (!cudss_ok(cudssDataGet(handle, data, CUDSS_DATA_INFO, &info, sizeof(info), &written),
                      "query factorization status", error)) {
            destroy();
            return false;
        }
        if (written != sizeof(info) || info != 0) {
            error = "OE-F2 cuDSS factorization reported invalid status: " + std::to_string(info);
            destroy();
            return false;
        }
        return true;
    }

    bool solve_stream(
        double *rhs_ptr,
        double *sol_ptr,
        cudaStream_t stream,
        std::string &error)
    {
        if (!cudss_ok(cudssSetStream(handle, stream), "set solve stream", error) ||
            !cudss_ok(cudssMatrixSetValues(rhs_desc, rhs_ptr), "set rhs ptr", error) ||
            !cudss_ok(cudssMatrixSetValues(sol_desc, sol_ptr), "set sol ptr", error) ||
            !cudss_ok(cudssExecute(handle, CUDSS_PHASE_SOLVE, config, data,
                                   mat_desc, sol_desc, rhs_desc),
                      "solve", error)) {
            return false;
        }
        return true;
    }
};

} // namespace

struct GpuVectorPotentialSolver::Impl {
    cudaStream_t stream = nullptr;
    GpuVectorPotentialDiagnostics diag{};
    bool trivial_zero = false;
    DeviceCsrMatrix l_j;
    DeviceCsrMatrix c_curl;
    DeviceCsrMatrix p_x;
    DeviceCsrMatrix p_y;
    DeviceCsrMatrix p_z;
    CudssSystem primary_solver;
    CudssSystem mass_solver;

    double *d_h_rt0 = nullptr;
    double *d_proj_rhs_x = nullptr;
    double *d_proj_rhs_y = nullptr;
    double *d_proj_rhs_z = nullptr;

    // Device-resident accepted snapshot buffers for RK rollback.
    double *d_saved_x = nullptr;
    double *d_saved_y = nullptr;
    double *d_saved_z = nullptr;
    bool has_saved_snapshot = false;

    ~Impl()
    {
        free_dev(d_h_rt0);
        free_dev(d_proj_rhs_x);
        free_dev(d_proj_rhs_y);
        free_dev(d_proj_rhs_z);
        free_dev(d_saved_x);
        free_dev(d_saved_y);
        free_dev(d_saved_z);
    }
};

GpuVectorPotentialSolver::GpuVectorPotentialSolver() = default;
GpuVectorPotentialSolver::~GpuVectorPotentialSolver() = default;
GpuVectorPotentialSolver::GpuVectorPotentialSolver(GpuVectorPotentialSolver &&) noexcept = default;
GpuVectorPotentialSolver &GpuVectorPotentialSolver::operator=(GpuVectorPotentialSolver &&) noexcept = default;

bool GpuVectorPotentialSolver::available() noexcept
{
    int count = 0;
    const cudaError_t rc = cudaGetDeviceCount(&count);
    if (rc != cudaSuccess) {
        (void)cudaGetLastError();
        return false;
    }
    return count > 0;
}

std::unique_ptr<GpuVectorPotentialSolver> GpuVectorPotentialSolver::create(
    const mfem::Mesh &input_mesh,
    const GpuVectorPotentialOptions &options,
    void *cuda_stream_ptr,
    std::string &error)
{
    const auto t0 = std::chrono::steady_clock::now();
    if (!available()) {
        error = "GpuVectorPotentialSolver requires an available CUDA GPU device";
        return nullptr;
    }
    if (options.boundary_gauge_variant != "tangential_A_h1_0.v1") {
        error = "GpuVectorPotentialSolver supports only tangential_A_h1_0.v1 gauge";
        return nullptr;
    }
    if (!std::isfinite(options.mu0_si) || options.mu0_si <= 0.0 ||
        !std::isfinite(options.relative_tolerance) || options.relative_tolerance <= 0.0) {
        error = "GpuVectorPotentialSolver options mu0_si/relative_tolerance must be finite and positive";
        return nullptr;
    }

    cudaStream_t stream = static_cast<cudaStream_t>(cuda_stream_ptr);
    mfem::Mesh mesh(input_mesh);
    if (mesh.Dimension() != 3 || mesh.SpaceDimension() != 3 || mesh.GetNE() == 0) {
        error = "GpuVectorPotentialSolver requires a non-empty 3D mesh";
        return nullptr;
    }

    if (!has_trivial_vector_potential_topology(mesh)) {
        error = "OE-F2 topology certificate requires one connected domain with a closed spherical boundary";
        return nullptr;
    }

    mfem::Vector bb_min(3), bb_max(3);
    mesh.GetBoundingBox(bb_min, bb_max);
    const double dx = bb_max[0] - bb_min[0];
    const double dy = bb_max[1] - bb_min[1];
    const double dz = bb_max[2] - bb_min[2];
    const double diameter = std::sqrt(dx * dx + dy * dy + dz * dz);
    if (!std::isfinite(diameter) || diameter <= 0.0) {
        error = "GpuVectorPotentialSolver mesh bounding-box diameter must be positive";
        return nullptr;
    }

    mfem::ND_FECollection nd_fec(1, 3);
    mfem::H1_FECollection h1_fec(1, 3);
    mfem::RT_FECollection rt_fec(0, 3);
    mfem::FiniteElementSpace nd_space(&mesh, &nd_fec);
    mfem::FiniteElementSpace h1_space(&mesh, &h1_fec);
    mfem::FiniteElementSpace rt_space(&mesh, &rt_fec);

    const int nd_dofs = nd_space.GetVSize();
    const int h1_dofs = h1_space.GetVSize();
    const int rt_dofs = rt_space.GetVSize();
    if (nd_dofs <= 0 || h1_dofs <= 0 || rt_dofs <= 0 ||
        nd_dofs > options.maximum_nd_dofs || h1_dofs > options.maximum_h1_dofs) {
        error = "GpuVectorPotentialSolver DOF counts are invalid or exceed configured maximums";
        return nullptr;
    }

    mfem::Array<int> essential_nd, essential_h1;
    nd_space.GetBoundaryTrueDofs(essential_nd);
    h1_space.GetBoundaryTrueDofs(essential_h1);

    std::vector<bool> ess_nd_mask(static_cast<size_t>(nd_dofs), false);
    std::vector<bool> ess_h1_mask(static_cast<size_t>(h1_dofs), false);
    for (int i = 0; i < essential_nd.Size(); ++i) {
        ess_nd_mask[static_cast<size_t>(essential_nd[i])] = true;
    }
    for (int i = 0; i < essential_h1.Size(); ++i) {
        ess_h1_mask[static_cast<size_t>(essential_h1[i])] = true;
    }

    std::vector<int> nd_full_to_int(static_cast<size_t>(nd_dofs), -1);
    std::vector<int> nd_int_to_full;
    for (int i = 0; i < nd_dofs; ++i) {
        if (!ess_nd_mask[static_cast<size_t>(i)]) {
            nd_full_to_int[static_cast<size_t>(i)] = static_cast<int>(nd_int_to_full.size());
            nd_int_to_full.push_back(i);
        }
    }
    std::vector<int> h1_full_to_int(static_cast<size_t>(h1_dofs), -1);
    std::vector<int> h1_int_to_full;
    for (int i = 0; i < h1_dofs; ++i) {
        if (!ess_h1_mask[static_cast<size_t>(i)]) {
            h1_full_to_int[static_cast<size_t>(i)] = static_cast<int>(h1_int_to_full.size());
            h1_int_to_full.push_back(i);
        }
    }

    const int n_nd_int = static_cast<int>(nd_int_to_full.size());
    const int n_h1_int = static_cast<int>(h1_int_to_full.size());

    auto solver = std::unique_ptr<GpuVectorPotentialSolver>(new GpuVectorPotentialSolver());
    solver->impl_ = std::make_unique<Impl>();
    auto &impl = *solver->impl_;
    impl.stream = stream;
    impl.diag.nd_dofs = nd_dofs;
    impl.diag.h1_dofs = h1_dofs;
    impl.diag.rt_dofs = rt_dofs;
    impl.diag.n_nd_int = n_nd_int;
    impl.diag.n_h1_int = n_h1_int;

    // Allocate saved rollback buffers for H1 nodal H_oe regardless of regime.
    const size_t h1_bytes = static_cast<size_t>(h1_dofs) * sizeof(double);
    if (!cuda_ok(cudaMalloc(&impl.d_saved_x, h1_bytes), "cudaMalloc(saved_x)", error) ||
        !cuda_ok(cudaMalloc(&impl.d_saved_y, h1_bytes), "cudaMalloc(saved_y)", error) ||
        !cuda_ok(cudaMalloc(&impl.d_saved_z, h1_bytes), "cudaMalloc(saved_z)", error)) {
        return nullptr;
    }

    if (n_nd_int == 0) {
        impl.trivial_zero = true;
        impl.diag.regime = "trivial_zero_interior";
        impl.diag.setup_ms = std::chrono::duration<double, std::milli>(
            std::chrono::steady_clock::now() - t0).count();
        return solver;
    }

    // 1. Assemble L_J: pairing of RT0 trial functions with ND test functions.
    mfem::MixedBilinearForm rt_nd_mass(&rt_space, &nd_space);
    rt_nd_mass.AddDomainIntegrator(new mfem::VectorFEMassIntegrator());
    rt_nd_mass.Assemble();
    rt_nd_mass.Finalize();

    // 2. Assemble CurlCurl and Gradient matrices.
    mfem::ConstantCoefficient inv_mu0_coeff(1.0 / options.mu0_si);
    mfem::BilinearForm curl_form(&nd_space);
    curl_form.AddDomainIntegrator(new mfem::CurlCurlIntegrator(inv_mu0_coeff));
    curl_form.Assemble();
    curl_form.Finalize();

    mfem::MixedBilinearForm grad_form(&h1_space, &nd_space);
    grad_form.AddDomainIntegrator(new mfem::MixedVectorGradientIntegrator());
    grad_form.Assemble();
    grad_form.Finalize();

    // 3. Build primary linear system (SPD interior-only OR equilibrated saddle-point LU).
    double l_j_scale = 1.0;
    if (n_h1_int == 0) {
        impl.diag.regime = "spd_interior_only_cudss";
        const double spd_alpha_a = options.mu0_si * diameter;
        l_j_scale = spd_alpha_a;
        const mfem::SparseMatrix k_scaled = extract_submatrix_csr(
            curl_form.SpMat(), nd_int_to_full, nd_full_to_int, n_nd_int, spd_alpha_a);
        const HostCsrMatrix k_lower = extract_lower_triangular_csr(k_scaled);
        if (!impl.primary_solver.init(k_lower, /*is_spd_lower=*/true,
                                      options.relative_tolerance, stream, error)) {
            return nullptr;
        }
    } else {
        impl.diag.regime = "saddle_point_lu_cudss";
        const mfem::SparseMatrix k_curl_int = extract_submatrix_csr(
            curl_form.SpMat(), nd_int_to_full, nd_full_to_int, n_nd_int, 1.0);
        const mfem::SparseMatrix g_int = extract_submatrix_csr(
            grad_form.SpMat(), nd_int_to_full, h1_full_to_int, n_h1_int, 1.0);
        const double beta =
            fullmag::fem::multiphysics::compute_saddle_point_equilibration_beta(k_curl_int, g_int);
        const mfem::SparseMatrix s_beta =
            fullmag::fem::multiphysics::assemble_equilibrated_saddle_point_csr(
                k_curl_int, g_int, beta);
        const HostCsrMatrix s_host = mfem_csr_to_host(s_beta, 1.0);
        if (!impl.primary_solver.init(s_host, /*is_spd_lower=*/false,
                                      options.relative_tolerance, stream, error)) {
            return nullptr;
        }
    }

    const HostCsrMatrix l_j_host = extract_rows_csr(rt_nd_mass.SpMat(), nd_int_to_full, l_j_scale);
    if (!upload_csr(l_j_host, impl.l_j, error)) {
        return nullptr;
    }

    // 4. Discrete curl C_curl: (1/mu0) * curl(ND_int -> RT0).
    mfem::DiscreteLinearOperator curl_to_rt(&nd_space, &rt_space);
    curl_to_rt.AddDomainInterpolator(new mfem::CurlInterpolator());
    curl_to_rt.Assemble();
    curl_to_rt.Finalize();
    const HostCsrMatrix c_curl_host = extract_cols_csr(
        curl_to_rt.SpMat(), nd_full_to_int, n_nd_int, 1.0 / options.mu0_si);
    if (!upload_csr(c_curl_host, impl.c_curl, error)) {
        return nullptr;
    }

    // 5. Nodal projection operators P_x, P_y, P_z and scaled H1 mass matrix M_H1.
    const double vol_scale = std::max(1.0e-30, diameter * diameter * diameter);
    const double inv_vol_scale = 1.0 / vol_scale;
    HostCsrMatrix px_host, py_host, pz_host;
    assemble_rt_to_h1_projection_matrices(
        mesh, rt_space, h1_space, inv_vol_scale, px_host, py_host, pz_host);
    if (!upload_csr(px_host, impl.p_x, error) ||
        !upload_csr(py_host, impl.p_y, error) ||
        !upload_csr(pz_host, impl.p_z, error)) {
        return nullptr;
    }

    mfem::ConstantCoefficient mass_coeff(inv_vol_scale);
    mfem::BilinearForm mass_form(&h1_space);
    mass_form.AddDomainIntegrator(new mfem::MassIntegrator(mass_coeff));
    mass_form.Assemble();
    mass_form.Finalize();
    const HostCsrMatrix m_h1_lower = extract_lower_triangular_csr(mass_form.SpMat());
    if (!impl.mass_solver.init(m_h1_lower, /*is_spd_lower=*/true,
                               std::max(options.relative_tolerance, 1.0e-12), stream, error)) {
        return nullptr;
    }

    const size_t rt_bytes = static_cast<size_t>(rt_dofs) * sizeof(double);
    if (!cuda_ok(cudaMalloc(&impl.d_h_rt0, rt_bytes), "cudaMalloc(d_h_rt0)", error) ||
        !cuda_ok(cudaMalloc(&impl.d_proj_rhs_x, h1_bytes), "cudaMalloc(d_proj_rhs_x)", error) ||
        !cuda_ok(cudaMalloc(&impl.d_proj_rhs_y, h1_bytes), "cudaMalloc(d_proj_rhs_y)", error) ||
        !cuda_ok(cudaMalloc(&impl.d_proj_rhs_z, h1_bytes), "cudaMalloc(d_proj_rhs_z)", error)) {
        return nullptr;
    }

    impl.diag.setup_ms = std::chrono::duration<double, std::milli>(
        std::chrono::steady_clock::now() - t0).count();
    return solver;
}

bool GpuVectorPotentialSolver::evaluate_device(
    const double *d_j_rt0,
    int rt0_len,
    double *d_h_oe_x,
    double *d_h_oe_y,
    double *d_h_oe_z,
    int n_nodes,
    void *cuda_stream_ptr,
    std::string &error)
{
    if (!impl_) {
        error = "GpuVectorPotentialSolver is uninitialized";
        return false;
    }
    auto &impl = *impl_;
    if (d_j_rt0 == nullptr || d_h_oe_x == nullptr || d_h_oe_y == nullptr || d_h_oe_z == nullptr) {
        error = "GpuVectorPotentialSolver::evaluate_device received null device buffer";
        return false;
    }
    if (rt0_len != impl.diag.rt_dofs || n_nodes != impl.diag.h1_dofs) {
        error = "GpuVectorPotentialSolver::evaluate_device dimension mismatch";
        return false;
    }
    cudaStream_t stream = static_cast<cudaStream_t>(cuda_stream_ptr);
    if (stream != impl.stream) {
        error = "GpuVectorPotentialSolver must be evaluated on its setup stream";
        return false;
    }
    if (impl.trivial_zero) {
        const size_t bytes = static_cast<size_t>(n_nodes) * sizeof(double);
        if (!cuda_ok(cudaMemsetAsync(d_h_oe_x, 0, bytes, stream), "zero h_oe_x", error) ||
            !cuda_ok(cudaMemsetAsync(d_h_oe_y, 0, bytes, stream), "zero h_oe_y", error) ||
            !cuda_ok(cudaMemsetAsync(d_h_oe_z, 0, bytes, stream), "zero h_oe_z", error)) {
            return false;
        }
        impl.diag.device_solve_count += 1;
        return true;
    }

    // 1. d_rhs_primary = [L_J * d_j_rt0 ; 0]
    const int primary_n = impl.primary_solver.n;
    const int blocks_primary = (primary_n + kBlockSize - 1) / kBlockSize;
    csr_spmv_padded_kernel<<<blocks_primary, kBlockSize, 0, stream>>>(
        impl.l_j.rows, primary_n,
        impl.l_j.d_row_ptr, impl.l_j.d_col_idx, impl.l_j.d_vals,
        d_j_rt0, impl.primary_solver.d_rhs);
    if (!cuda_ok(cudaPeekAtLastError(), "launch L_J SpMV", error)) {
        return false;
    }

    // 2. S_beta * d_sol = d_rhs_primary (stream-ordered cuDSS solve, zero sync)
    if (!impl.primary_solver.solve_stream(
            impl.primary_solver.d_rhs, impl.primary_solver.d_sol, stream, error)) {
        return false;
    }

    // 3. d_h_rt0 = (1/mu0) * C_curl * d_sol[0..n_nd_int)
    const int blocks_rt = (impl.c_curl.rows + kBlockSize - 1) / kBlockSize;
    csr_spmv_padded_kernel<<<blocks_rt, kBlockSize, 0, stream>>>(
        impl.c_curl.rows, impl.c_curl.rows,
        impl.c_curl.d_row_ptr, impl.c_curl.d_col_idx, impl.c_curl.d_vals,
        impl.primary_solver.d_sol, impl.d_h_rt0);
    if (!cuda_ok(cudaPeekAtLastError(), "launch C_curl SpMV", error)) {
        return false;
    }

    // 4. d_proj_rhs_{x,y,z} = P_{x,y,z} * d_h_rt0
    const int blocks_h1 = (n_nodes + kBlockSize - 1) / kBlockSize;
    csr_spmv_3comp_kernel<<<blocks_h1, kBlockSize, 0, stream>>>(
        n_nodes,
        impl.p_x.d_row_ptr, impl.p_x.d_col_idx, impl.p_x.d_vals,
        impl.p_y.d_row_ptr, impl.p_y.d_col_idx, impl.p_y.d_vals,
        impl.p_z.d_row_ptr, impl.p_z.d_col_idx, impl.p_z.d_vals,
        impl.d_h_rt0,
        impl.d_proj_rhs_x, impl.d_proj_rhs_y, impl.d_proj_rhs_z);
    if (!cuda_ok(cudaPeekAtLastError(), "launch P_{x,y,z} SpMV", error)) {
        return false;
    }

    // 5. M_H1 * d_h_oe_{x,y,z} = d_proj_rhs_{x,y,z} (writing directly into device SoA H_oe)
    if (!impl.mass_solver.solve_stream(impl.d_proj_rhs_x, d_h_oe_x, stream, error) ||
        !impl.mass_solver.solve_stream(impl.d_proj_rhs_y, d_h_oe_y, stream, error) ||
        !impl.mass_solver.solve_stream(impl.d_proj_rhs_z, d_h_oe_z, stream, error)) {
        return false;
    }

    impl.diag.device_solve_count += 1;
    return true;
}

bool GpuVectorPotentialSolver::save_accepted_field_device(
    const double *d_h_oe_x,
    const double *d_h_oe_y,
    const double *d_h_oe_z,
    int n_nodes,
    void *cuda_stream_ptr,
    std::string &error)
{
    cudaStream_t stream = static_cast<cudaStream_t>(cuda_stream_ptr);
    if (!impl_ || n_nodes != impl_->diag.h1_dofs || stream != impl_->stream ||
        d_h_oe_x == nullptr || d_h_oe_y == nullptr || d_h_oe_z == nullptr) {
        error = "OE-F2 snapshot requires valid field buffers, size and setup stream";
        return false;
    }
    impl_->has_saved_snapshot = false;
    const size_t bytes = static_cast<size_t>(n_nodes) * sizeof(double);
    if (!cuda_ok(cudaMemcpyAsync(impl_->d_saved_x, d_h_oe_x, bytes, cudaMemcpyDeviceToDevice, stream),
                 "save h_oe_x D2D", error) ||
        !cuda_ok(cudaMemcpyAsync(impl_->d_saved_y, d_h_oe_y, bytes, cudaMemcpyDeviceToDevice, stream),
                 "save h_oe_y D2D", error) ||
        !cuda_ok(cudaMemcpyAsync(impl_->d_saved_z, d_h_oe_z, bytes, cudaMemcpyDeviceToDevice, stream),
                 "save h_oe_z D2D", error)) {
        return false;
    }
    impl_->has_saved_snapshot = true;
    return true;
}

bool GpuVectorPotentialSolver::restore_accepted_field_device(
    double *d_h_oe_x,
    double *d_h_oe_y,
    double *d_h_oe_z,
    int n_nodes,
    void *cuda_stream_ptr,
    std::string &error)
{
    cudaStream_t stream = static_cast<cudaStream_t>(cuda_stream_ptr);
    if (!impl_ || !impl_->has_saved_snapshot || n_nodes != impl_->diag.h1_dofs ||
        stream != impl_->stream || d_h_oe_x == nullptr || d_h_oe_y == nullptr || d_h_oe_z == nullptr) {
        error = "OE-F2 restore requires an accepted snapshot, valid field buffers, size and setup stream";
        return false;
    }
    const size_t bytes = static_cast<size_t>(n_nodes) * sizeof(double);
    if (!cuda_ok(cudaMemcpyAsync(d_h_oe_x, impl_->d_saved_x, bytes, cudaMemcpyDeviceToDevice, stream),
                 "restore h_oe_x D2D", error) ||
        !cuda_ok(cudaMemcpyAsync(d_h_oe_y, impl_->d_saved_y, bytes, cudaMemcpyDeviceToDevice, stream),
                 "restore h_oe_y D2D", error) ||
        !cuda_ok(cudaMemcpyAsync(d_h_oe_z, impl_->d_saved_z, bytes, cudaMemcpyDeviceToDevice, stream),
                 "restore h_oe_z D2D", error)) {
        return false;
    }
    return true;
}

GpuVectorPotentialDiagnostics GpuVectorPotentialSolver::diagnostics() const noexcept
{
    return impl_ ? impl_->diag : GpuVectorPotentialDiagnostics{};
}

#else

struct GpuVectorPotentialSolver::Impl {};

GpuVectorPotentialSolver::GpuVectorPotentialSolver() = default;
GpuVectorPotentialSolver::~GpuVectorPotentialSolver() = default;
GpuVectorPotentialSolver::GpuVectorPotentialSolver(GpuVectorPotentialSolver &&) noexcept = default;
GpuVectorPotentialSolver &GpuVectorPotentialSolver::operator=(GpuVectorPotentialSolver &&) noexcept = default;

bool GpuVectorPotentialSolver::available() noexcept { return false; }

std::unique_ptr<GpuVectorPotentialSolver> GpuVectorPotentialSolver::create(
    const mfem::Mesh &,
    const GpuVectorPotentialOptions &,
    void *,
    std::string &error)
{
    error = "GpuVectorPotentialSolver requires CUDA runtime + cuDSS + MFEM build";
    return nullptr;
}

bool GpuVectorPotentialSolver::evaluate_device(
    const double *, int, double *, double *, double *, int, void *, std::string &error)
{
    error = "GpuVectorPotentialSolver requires CUDA runtime + cuDSS + MFEM build";
    return false;
}

bool GpuVectorPotentialSolver::save_accepted_field_device(
    const double *, const double *, const double *, int, void *, std::string &error)
{
    error = "GpuVectorPotentialSolver requires CUDA runtime + cuDSS + MFEM build";
    return false;
}

bool GpuVectorPotentialSolver::restore_accepted_field_device(
    double *, double *, double *, int, void *, std::string &error)
{
    error = "GpuVectorPotentialSolver requires CUDA runtime + cuDSS + MFEM build";
    return false;
}

GpuVectorPotentialDiagnostics GpuVectorPotentialSolver::diagnostics() const noexcept
{
    return {};
}

#endif

} // namespace fullmag::fem::oersted
