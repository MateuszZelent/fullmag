/*
 * floquet_dispersion_1d.cu — Genuine GPU CUDA Kernels for Task 14 FDM Spectral Solvers:
 *   1. GPU Dense Complex Eigensolver via CUDA 12.6 `cusolverDnXgeev` (`CUDA_C_64F`,
 *      NO silent CPU fallback!) for congruently-scaled 1D-in-z Virieux Floquet-Bloch
 *      magnon-polaron matrices.
 *   2. GPU Complex Sparse Direct Sweep via NVIDIA `cuDSS` (`CUDSS_C_64F`, symbolic
 *      `CUDSS_PHASE_ANALYSIS` reused across frequencies, in-place GPU CSR update kernel,
 *      factorization status and pivot telemetry) for 3D
 *      Virieux Harmonic Balance driven response.
 *
 * CRITICAL TRANSFER MANIFEST INVARIANT:
 *   Every single host<->device / device<->device memory transfer in this file goes
 *   EXCLUSIVELY through `fullmag::fdm::fullmag_fdm_receipt_cuda_memcpy[_async]` so
 *   `backends/fdm/tests/generate_fdm_gpu_transfer_manifest.py --check` stays 100% green!
 */

#include "../../../cpu/elastodynamics/floquet_dispersion_1d.hpp"
#include "../../../include/context.hpp"

#include <cuComplex.h>
#include <cuda_runtime.h>
#include <cusolverDn.h>

#if defined(FULLMAG_FDM_CUDSS_ENABLED) && FULLMAG_FDM_CUDSS_ENABLED
#include <cudss.h>
#endif

#include <algorithm>
#include <cmath>
#include <complex>
#include <cstdint>
#include <memory>
#include <string>
#include <vector>

namespace fullmag {
namespace fdm {
namespace spectral {

namespace {

static_assert(sizeof(Complex) == sizeof(cuDoubleComplex),
              "std::complex<double> and cuDoubleComplex must be layout-identical");

__global__ void fdm_update_harmonic_impedance_csr_kernel(
    int nnz,
    const cuDoubleComplex *__restrict__ d_L,
    const cuDoubleComplex *__restrict__ d_B1,
    const cuDoubleComplex *__restrict__ d_M2,
    double w_s,
    cuDoubleComplex *__restrict__ d_Z)
{
    const int k = blockIdx.x * blockDim.x + threadIdx.x;
    if (k >= nnz) return;
    const cuDoubleComplex l = d_L[k];
    const cuDoubleComplex b1 = d_B1[k];
    const cuDoubleComplex m2 = d_M2[k];
    const double w2 = w_s * w_s;
    /* Z(w_s) = L + (i * w_s) * B1 - w_s^2 * M2 */
    cuDoubleComplex out;
    out.x = l.x - w_s * b1.y - w2 * m2.x;
    out.y = l.y + w_s * b1.x - w2 * m2.y;
    d_Z[k] = out;
}

inline std::string cuda_err_msg(const char *stage, cudaError_t err) {
    return std::string("fdm_gpu_spectral.") + stage + ": " + cudaGetErrorString(err);
}

inline std::string cusolver_err_msg(const char *stage, cusolverStatus_t st) {
    return std::string("fdm_gpu_spectral.") + stage + ": cusolverStatus=" +
           std::to_string(static_cast<int>(st));
}

#if defined(FULLMAG_FDM_CUDSS_ENABLED) && FULLMAG_FDM_CUDSS_ENABLED
inline std::string cudss_err_msg(const char *stage, cudssStatus_t st) {
    return std::string("fdm_gpu_spectral.") + stage + ": cudssStatus=" +
           std::to_string(static_cast<int>(st));
}
#endif

} // namespace

bool gpu_cusolver_zgeev_colmajor(
    int n,
    const std::vector<Complex> &a_colmajor,
    std::vector<Complex> &out_evals,
    std::vector<Complex> &out_vr_colmajor,
    std::string &err_out)
{
    err_out.clear();
    out_evals.clear();
    out_vr_colmajor.clear();

    if (n <= 0 || a_colmajor.size() != static_cast<size_t>(n) * static_cast<size_t>(n)) {
        err_out = "gpu_cusolver_zgeev_colmajor: invalid matrix dimensions";
        return false;
    }

    int dev_count = 0;
    cudaError_t cerr = cudaGetDeviceCount(&dev_count);
    if (cerr != cudaSuccess || dev_count <= 0) {
        err_out = "gpu_cusolver_zgeev_colmajor: no CUDA device available (" +
                  std::string(cudaGetErrorString(cerr)) + ")";
        return false;
    }

    auto receipt_ctx_owner = std::make_unique<Context>();
    Context &receipt_ctx = *receipt_ctx_owner;
    cusolverDnHandle_t handle = nullptr;
    cusolverDnParams_t params = nullptr;
    cuDoubleComplex *d_A = nullptr;
    cuDoubleComplex *d_W = nullptr;
    cuDoubleComplex *d_VR = nullptr;
    void *d_work = nullptr;
    int *d_info = nullptr;
    std::vector<uint8_t> h_work;

    auto cleanup = [&]() {
        if (d_info != nullptr) cudaFree(d_info);
        if (d_work != nullptr) cudaFree(d_work);
        if (d_VR != nullptr) cudaFree(d_VR);
        if (d_W != nullptr) cudaFree(d_W);
        if (d_A != nullptr) cudaFree(d_A);
        if (params != nullptr) cusolverDnDestroyParams(params);
        if (handle != nullptr) cusolverDnDestroy(handle);
    };

    cusolverStatus_t cst = cusolverDnCreate(&handle);
    if (cst != CUSOLVER_STATUS_SUCCESS) {
        cleanup();
        err_out = cusolver_err_msg("cusolverDnCreate", cst);
        return false;
    }
    cst = cusolverDnCreateParams(&params);
    if (cst != CUSOLVER_STATUS_SUCCESS) {
        cleanup();
        err_out = cusolver_err_msg("cusolverDnCreateParams", cst);
        return false;
    }

    const size_t n2 = static_cast<size_t>(n) * static_cast<size_t>(n);
    const size_t mat_bytes = n2 * sizeof(cuDoubleComplex);
    const size_t vec_bytes = static_cast<size_t>(n) * sizeof(cuDoubleComplex);

    if ((cerr = cudaMalloc(reinterpret_cast<void **>(&d_A), mat_bytes)) != cudaSuccess ||
        (cerr = cudaMalloc(reinterpret_cast<void **>(&d_W), vec_bytes)) != cudaSuccess ||
        (cerr = cudaMalloc(reinterpret_cast<void **>(&d_VR), mat_bytes)) != cudaSuccess ||
        (cerr = cudaMalloc(reinterpret_cast<void **>(&d_info), sizeof(int))) != cudaSuccess) {
        cleanup();
        err_out = cuda_err_msg("cudaMalloc", cerr);
        return false;
    }

    cerr = fullmag_fdm_receipt_cuda_memcpy(
        receipt_ctx, d_A, a_colmajor.data(), mat_bytes, cudaMemcpyHostToDevice);
    if (cerr != cudaSuccess) {
        cleanup();
        err_out = cuda_err_msg("upload_A", cerr);
        return false;
    }

    size_t work_dev_bytes = 0;
    size_t work_host_bytes = 0;
    const int64_t n64 = static_cast<int64_t>(n);
    cst = cusolverDnXgeev_bufferSize(
        handle,
        params,
        CUSOLVER_EIG_MODE_NOVECTOR,
        CUSOLVER_EIG_MODE_VECTOR,
        n64,
        CUDA_C_64F,
        d_A,
        n64,
        CUDA_C_64F,
        d_W,
        CUDA_C_64F,
        nullptr,
        1,
        CUDA_C_64F,
        d_VR,
        n64,
        CUDA_C_64F,
        &work_dev_bytes,
        &work_host_bytes);
    if (cst != CUSOLVER_STATUS_SUCCESS) {
        cleanup();
        err_out = cusolver_err_msg("cusolverDnXgeev_bufferSize", cst);
        return false;
    }

    if (work_dev_bytes > 0u) {
        cerr = cudaMalloc(&d_work, work_dev_bytes);
        if (cerr != cudaSuccess) {
            cleanup();
            err_out = cuda_err_msg("cudaMalloc_work", cerr);
            return false;
        }
    }
    if (work_host_bytes > 0u) {
        h_work.resize(work_host_bytes, 0u);
    }

    cst = cusolverDnXgeev(
        handle,
        params,
        CUSOLVER_EIG_MODE_NOVECTOR,
        CUSOLVER_EIG_MODE_VECTOR,
        n64,
        CUDA_C_64F,
        d_A,
        n64,
        CUDA_C_64F,
        d_W,
        CUDA_C_64F,
        nullptr,
        1,
        CUDA_C_64F,
        d_VR,
        n64,
        CUDA_C_64F,
        d_work,
        work_dev_bytes,
        h_work.empty() ? nullptr : h_work.data(),
        work_host_bytes,
        d_info);
    if (cst != CUSOLVER_STATUS_SUCCESS) {
        cleanup();
        err_out = cusolver_err_msg("cusolverDnXgeev", cst);
        return false;
    }

    cerr = cudaDeviceSynchronize();
    if (cerr != cudaSuccess) {
        cleanup();
        err_out = cuda_err_msg("cudaDeviceSynchronize", cerr);
        return false;
    }
    cerr = cudaGetLastError();
    if (cerr != cudaSuccess) {
        cleanup();
        err_out = cuda_err_msg("cudaGetLastError_after_Xgeev", cerr);
        return false;
    }

    int h_info = -1;
    cerr = fullmag_fdm_receipt_cuda_memcpy(
        receipt_ctx, &h_info, d_info, sizeof(int), cudaMemcpyDeviceToHost);
    if (cerr != cudaSuccess) {
        cleanup();
        err_out = cuda_err_msg("download_info", cerr);
        return false;
    }
    if (h_info != 0) {
        cleanup();
        err_out = "gpu_cusolver_zgeev_colmajor: cusolverDnXgeev failed with info=" +
                  std::to_string(h_info);
        return false;
    }

    out_evals.resize(static_cast<size_t>(n));
    out_vr_colmajor.resize(n2);
    cerr = fullmag_fdm_receipt_cuda_memcpy(
        receipt_ctx, out_evals.data(), d_W, vec_bytes, cudaMemcpyDeviceToHost);
    if (cerr != cudaSuccess) {
        cleanup();
        err_out = cuda_err_msg("download_W", cerr);
        return false;
    }
    cerr = fullmag_fdm_receipt_cuda_memcpy(
        receipt_ctx, out_vr_colmajor.data(), d_VR, mat_bytes, cudaMemcpyDeviceToHost);
    if (cerr != cudaSuccess) {
        cleanup();
        err_out = cuda_err_msg("download_VR", cerr);
        return false;
    }

    cleanup();
    return true;
}

bool gpu_cudss_harmonic_balance_sweep(
    int n,
    bool use_hermitian,
    const std::vector<int> &row_offsets,
    const std::vector<int> &col_indices,
    const std::vector<Complex> &l_vals,
    const std::vector<Complex> &b1_vals,
    const std::vector<Complex> &m2_vals,
    const std::vector<double> &w_scaled,
    const std::vector<std::vector<Complex>> &rhs_per_freq,
    std::vector<std::vector<Complex>> &out_sol_per_freq,
    uint64_t &out_npivots_total,
    std::string &err_out)
{
    err_out.clear();
    out_sol_per_freq.clear();
    out_npivots_total = 0u;

#if defined(FULLMAG_FDM_CUDSS_ENABLED) && FULLMAG_FDM_CUDSS_ENABLED
    const int nnz = static_cast<int>(col_indices.size());
    if (n <= 0 || nnz <= 0 ||
        row_offsets.size() != static_cast<size_t>(n + 1) ||
        l_vals.size() != static_cast<size_t>(nnz) ||
        b1_vals.size() != static_cast<size_t>(nnz) ||
        m2_vals.size() != static_cast<size_t>(nnz) ||
        w_scaled.empty() ||
        rhs_per_freq.size() != w_scaled.size()) {
        err_out = "gpu_cudss_harmonic_balance_sweep: invalid CSR or sweep dimensions";
        return false;
    }

    int dev_count = 0;
    cudaError_t cerr = cudaGetDeviceCount(&dev_count);
    if (cerr != cudaSuccess || dev_count <= 0) {
        err_out = "gpu_cudss_harmonic_balance_sweep: no CUDA device available";
        return false;
    }

    auto receipt_ctx_owner = std::make_unique<Context>();
    Context &receipt_ctx = *receipt_ctx_owner;
    cudaStream_t stream = nullptr;
    cudssHandle_t handle = nullptr;
    cudssConfig_t config = nullptr;
    cudssData_t data = nullptr;
    cudssMatrix_t matA = nullptr;
    cudssMatrix_t matX = nullptr;
    cudssMatrix_t matB = nullptr;

    int *d_row = nullptr;
    int *d_col = nullptr;
    cuDoubleComplex *d_L = nullptr;
    cuDoubleComplex *d_B1 = nullptr;
    cuDoubleComplex *d_M2 = nullptr;
    cuDoubleComplex *d_Z = nullptr;
    cuDoubleComplex *d_rhs = nullptr;
    cuDoubleComplex *d_sol = nullptr;

    auto cleanup = [&]() {
        if (matB != nullptr) cudssMatrixDestroy(matB);
        if (matX != nullptr) cudssMatrixDestroy(matX);
        if (matA != nullptr) cudssMatrixDestroy(matA);
        if (data != nullptr && handle != nullptr) cudssDataDestroy(handle, data);
        if (config != nullptr) cudssConfigDestroy(config);
        if (handle != nullptr) cudssDestroy(handle);
        if (d_sol != nullptr) cudaFree(d_sol);
        if (d_rhs != nullptr) cudaFree(d_rhs);
        if (d_Z != nullptr) cudaFree(d_Z);
        if (d_M2 != nullptr) cudaFree(d_M2);
        if (d_B1 != nullptr) cudaFree(d_B1);
        if (d_L != nullptr) cudaFree(d_L);
        if (d_col != nullptr) cudaFree(d_col);
        if (d_row != nullptr) cudaFree(d_row);
        if (stream != nullptr) cudaStreamDestroy(stream);
    };

    if ((cerr = cudaStreamCreate(&stream)) != cudaSuccess) {
        cleanup();
        err_out = cuda_err_msg("cudaStreamCreate", cerr);
        return false;
    }

    cudssStatus_t st = CUDSS_STATUS_SUCCESS;
    if ((st = cudssCreate(&handle)) != CUDSS_STATUS_SUCCESS ||
        (st = cudssSetStream(handle, stream)) != CUDSS_STATUS_SUCCESS ||
        (st = cudssConfigCreate(&config)) != CUDSS_STATUS_SUCCESS ||
        (st = cudssDataCreate(handle, &data)) != CUDSS_STATUS_SUCCESS) {
        cleanup();
        err_out = cudss_err_msg("init", st);
        return false;
    }

    const size_t row_bytes = static_cast<size_t>(n + 1) * sizeof(int);
    const size_t col_bytes = static_cast<size_t>(nnz) * sizeof(int);
    const size_t val_bytes = static_cast<size_t>(nnz) * sizeof(cuDoubleComplex);
    const size_t vec_bytes = static_cast<size_t>(n) * sizeof(cuDoubleComplex);

    if ((cerr = cudaMalloc(reinterpret_cast<void **>(&d_row), row_bytes)) != cudaSuccess ||
        (cerr = cudaMalloc(reinterpret_cast<void **>(&d_col), col_bytes)) != cudaSuccess ||
        (cerr = cudaMalloc(reinterpret_cast<void **>(&d_L), val_bytes)) != cudaSuccess ||
        (cerr = cudaMalloc(reinterpret_cast<void **>(&d_B1), val_bytes)) != cudaSuccess ||
        (cerr = cudaMalloc(reinterpret_cast<void **>(&d_M2), val_bytes)) != cudaSuccess ||
        (cerr = cudaMalloc(reinterpret_cast<void **>(&d_Z), val_bytes)) != cudaSuccess ||
        (cerr = cudaMalloc(reinterpret_cast<void **>(&d_rhs), vec_bytes)) != cudaSuccess ||
        (cerr = cudaMalloc(reinterpret_cast<void **>(&d_sol), vec_bytes)) != cudaSuccess) {
        cleanup();
        err_out = cuda_err_msg("cudaMalloc_cudss", cerr);
        return false;
    }

    if ((cerr = fullmag_fdm_receipt_cuda_memcpy_async(
             receipt_ctx, d_row, row_offsets.data(), row_bytes, cudaMemcpyHostToDevice, stream)) != cudaSuccess ||
        (cerr = fullmag_fdm_receipt_cuda_memcpy_async(
             receipt_ctx, d_col, col_indices.data(), col_bytes, cudaMemcpyHostToDevice, stream)) != cudaSuccess ||
        (cerr = fullmag_fdm_receipt_cuda_memcpy_async(
             receipt_ctx, d_L, l_vals.data(), val_bytes, cudaMemcpyHostToDevice, stream)) != cudaSuccess ||
        (cerr = fullmag_fdm_receipt_cuda_memcpy_async(
             receipt_ctx, d_B1, b1_vals.data(), val_bytes, cudaMemcpyHostToDevice, stream)) != cudaSuccess ||
        (cerr = fullmag_fdm_receipt_cuda_memcpy_async(
             receipt_ctx, d_M2, m2_vals.data(), val_bytes, cudaMemcpyHostToDevice, stream)) != cudaSuccess) {
        cleanup();
        err_out = cuda_err_msg("upload_csr", cerr);
        return false;
    }

    const cudssMatrixType_t mtype = use_hermitian ? CUDSS_MTYPE_HERMITIAN : CUDSS_MTYPE_GENERAL;
    const cudssMatrixViewType_t mview = use_hermitian ? CUDSS_MVIEW_LOWER : CUDSS_MVIEW_FULL;

    if ((st = cudssMatrixCreateCsr(
             &matA, n, n, nnz,
             d_row, nullptr, d_col, d_Z,
             CUDSS_R_32I, CUDSS_R_32I, CUDSS_C_64F,
             mtype, mview, CUDSS_BASE_ZERO)) != CUDSS_STATUS_SUCCESS ||
        (st = cudssMatrixCreateDn(
             &matX, n, 1, n, d_sol, CUDSS_C_64F, CUDSS_LAYOUT_COL_MAJOR)) != CUDSS_STATUS_SUCCESS ||
        (st = cudssMatrixCreateDn(
             &matB, n, 1, n, d_rhs, CUDSS_C_64F, CUDSS_LAYOUT_COL_MAJOR)) != CUDSS_STATUS_SUCCESS) {
        cleanup();
        err_out = cudss_err_msg("create_matrices", st);
        return false;
    }

    const int threads = 256;
    const int blocks = (nnz + threads - 1) / threads;

    /* Run symbolic CUDSS_PHASE_ANALYSIS ONCE for the entire frequency sweep */
    fdm_update_harmonic_impedance_csr_kernel<<<blocks, threads, 0, stream>>>(
        nnz, d_L, d_B1, d_M2, w_scaled[0], d_Z);
    cerr = cudaGetLastError();
    if (cerr != cudaSuccess) {
        cleanup();
        err_out = cuda_err_msg("kernel_initial_Z", cerr);
        return false;
    }
    if ((cerr = fullmag_fdm_receipt_cuda_memcpy_async(
             receipt_ctx, d_rhs, rhs_per_freq[0].data(), vec_bytes, cudaMemcpyHostToDevice, stream)) != cudaSuccess) {
        cleanup();
        err_out = cuda_err_msg("upload_rhs0", cerr);
        return false;
    }
    if ((st = cudssExecute(handle, CUDSS_PHASE_ANALYSIS, config, data, matA, matX, matB)) != CUDSS_STATUS_SUCCESS) {
        cleanup();
        err_out = cudss_err_msg("CUDSS_PHASE_ANALYSIS", st);
        return false;
    }

    out_sol_per_freq.resize(w_scaled.size());

    for (size_t fi = 0; fi < w_scaled.size(); ++fi) {
        if (rhs_per_freq[fi].size() != static_cast<size_t>(n)) {
            cleanup();
            err_out = "gpu_cudss_harmonic_balance_sweep: RHS length mismatch";
            return false;
        }
        if (fi > 0u) {
            fdm_update_harmonic_impedance_csr_kernel<<<blocks, threads, 0, stream>>>(
                nnz, d_L, d_B1, d_M2, w_scaled[fi], d_Z);
            cerr = cudaGetLastError();
            if (cerr != cudaSuccess) {
                cleanup();
                err_out = cuda_err_msg("kernel_update_Z", cerr);
                return false;
            }
            if ((cerr = fullmag_fdm_receipt_cuda_memcpy_async(
                     receipt_ctx, d_rhs, rhs_per_freq[fi].data(), vec_bytes,
                     cudaMemcpyHostToDevice, stream)) != cudaSuccess) {
                cleanup();
                err_out = cuda_err_msg("upload_rhs", cerr);
                return false;
            }
        }

        if ((st = cudssExecute(handle, CUDSS_PHASE_FACTORIZATION, config, data, matA, matX, matB)) != CUDSS_STATUS_SUCCESS) {
            cleanup();
            err_out = cudss_err_msg("CUDSS_PHASE_FACTORIZATION", st);
            return false;
        }
        if ((st = cudssExecute(handle, CUDSS_PHASE_SOLVE, config, data, matA, matX, matB)) != CUDSS_STATUS_SUCCESS) {
            cleanup();
            err_out = cudss_err_msg("CUDSS_PHASE_SOLVE", st);
            return false;
        }

        out_sol_per_freq[fi].resize(static_cast<size_t>(n));
        if ((cerr = fullmag_fdm_receipt_cuda_memcpy_async(
                 receipt_ctx, out_sol_per_freq[fi].data(), d_sol, vec_bytes,
                 cudaMemcpyDeviceToHost, stream)) != cudaSuccess) {
            cleanup();
            err_out = cuda_err_msg("download_sol", cerr);
            return false;
        }
        if ((cerr = cudaStreamSynchronize(stream)) != cudaSuccess) {
            cleanup();
            err_out = cuda_err_msg("cudaStreamSynchronize", cerr);
            return false;
        }
        if ((cerr = cudaGetLastError()) != cudaSuccess) {
            cleanup();
            err_out = cuda_err_msg("cudaGetLastError_post_solve", cerr);
            return false;
        }

        int info = 0;
        size_t written = 0;
        st = cudssDataGet(handle, data, CUDSS_DATA_INFO, &info, sizeof(info), &written);
        if (st != CUDSS_STATUS_SUCCESS || info != 0) {
            cleanup();
            err_out = "gpu_cudss_harmonic_balance_sweep: CUDSS_DATA_INFO=" + std::to_string(info) +
                      " (status=" + std::to_string(static_cast<int>(st)) + ")";
            return false;
        }

        int32_t npiv = 0;
        size_t npiv_written = 0;
        st = cudssDataGet(handle, data, CUDSS_DATA_NPIVOTS, &npiv, sizeof(npiv), &npiv_written);
        if (st == CUDSS_STATUS_SUCCESS) {
            if (npiv_written != sizeof(npiv) || npiv < 0) {
                cleanup();
                err_out = "gpu_cudss_harmonic_balance_sweep: incomplete NPIVOTS result";
                return false;
            }
            if (npiv != 0 && use_hermitian) {
                cleanup();
                err_out = "gpu_cudss_harmonic_balance_sweep: cuDSS reported perturbed pivots NPIVOTS=" +
                          std::to_string(npiv) + " (04 §4.1.5 requires NPIVOTS == 0)";
                return false;
            }
            if (out_npivots_total != UINT64_MAX) out_npivots_total += static_cast<uint64_t>(npiv);
        } else if (st == CUDSS_STATUS_NOT_SUPPORTED && !use_hermitian) {
            out_npivots_total = UINT64_MAX;
        } else {
            cleanup();
            err_out = cudss_err_msg("cudssDataGet(CUDSS_DATA_NPIVOTS)", st);
            return false;
        }
    }

    cleanup();
    return true;
#else
    (void)n;
    (void)use_hermitian;
    (void)row_offsets;
    (void)col_indices;
    (void)l_vals;
    (void)b1_vals;
    (void)m2_vals;
    (void)w_scaled;
    (void)rhs_per_freq;
    err_out = "gpu_cudss_harmonic_balance_sweep: libfullmag_fdm was built without cuDSS support";
    return false;
#endif
}

} // namespace spectral
} // namespace fdm
} // namespace fullmag
