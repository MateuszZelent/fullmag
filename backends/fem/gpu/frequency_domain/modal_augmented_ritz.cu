#include "gpu/frequency_domain/modal_augmented_ritz.hpp"

#include "gpu/cuda/frequency_domain/modal_projected_pencil.cuh"
#include "gpu/frequency_domain/modal_augmented_pencil.hpp"
#include "gpu/frequency_domain/modal_augmented_qr.hpp"
#include "gpu/frequency_domain/modal_cudss_shift.hpp"
#include "fullmag_fem_cuda_trace.h"

#include <cusparse.h>
#include <math_constants.h>

#include <algorithm>
#include <array>
#include <atomic>
#include <utility>
#include <chrono>
#include <cmath>
#include <cstddef>
#include <cstdint>
#include <cstring>
#include <limits>
#include <random>
#include <thread>
#include <vector>

#if defined(__linux__)
#include <sys/mman.h>
#include <unistd.h>
#endif

namespace fullmag::fem::frequency_domain::gpu {
static_assert(max_augmented_projected_dimension == max_projected_pencil_dimension,
              "max_augmented_projected_dimension must match modal_projected_pencil.cuh");
namespace {

__device__ inline double2 dev_scale(double2 z, double factor)
{
    return make_double2(z.x * factor, z.y * factor);
}

__device__ inline double dev_abs(double2 z)
{
    return hypot(z.x, z.y);
}

__device__ inline double2 dev_div(double2 num, double2 den)
{
    return cuCdiv(num, den);
}

// R-4: Conditioned upper-triangular inverse / truncated-SVD pseudoinverse on device.
// Fast path: checks |R_jj| > 1e-10 * r_max, computes exact R^{-1} via back-substitution,
// and verifies ||R^{-1}||_max * r_max <= 1e10 (catches Kahan-style off-diagonal ill-conditioning).
// Fallback path: forms G = (R/r_max)^H (R/r_max), diagonalizes via Hermitian Jacobi,
// truncates sigma_i <= 1e-10 * sigma_max, and writes R^+ = (1/r_max) V_r Sigma_r^{-2} V_r^H S^H.
__global__ void safe_upper_triangular_pinv_kernel(
    int k,
    int ld_r,
    const double2 *r_mat,
    double2 *r_inv,
    double2 *scratch_a,
    double2 *scratch_b,
    int *fallback_flag)
{
    extern __shared__ unsigned char smem[];
    const int players = k + (k & 1);
    const int half_players = players / 2;
    double2 *sine = reinterpret_cast<double2 *>(smem);
    double *cosine = reinterpret_cast<double *>(sine + half_players);
    double *evals = cosine + half_players;

    constexpr int threads = projected_pencil_detail::block_size;
    __shared__ double red_max[threads];
    __shared__ double red_min[threads];
    __shared__ int bad_flag;
    __shared__ int rotated;

    const int lane = threadIdx.x;
    const int extent = k * k;
    if (lane == 0) {
        bad_flag = 0;
    }
    __syncthreads();

    double local_max = 0.0;
    double local_diag_min = DBL_MAX;
    for (int item = lane; item < extent; item += blockDim.x) {
        const int i = item % k;
        const int j = item / k;
        double2 val = (i <= j) ? r_mat[i + static_cast<std::size_t>(j) * ld_r] : make_double2(0.0, 0.0);
        if (!isfinite(val.x) || !isfinite(val.y)) {
            atomicExch(&bad_flag, 1);
            val = make_double2(0.0, 0.0);
        }
        scratch_a[item] = val;
        if (i <= j) {
            const double mag = dev_abs(val);
            if (mag > local_max) {
                local_max = mag;
            }
            if (i == j && mag < local_diag_min) {
                local_diag_min = mag;
            }
        }
    }
    red_max[lane] = local_max;
    red_min[lane] = local_diag_min;
    __syncthreads();
    for (int step = threads / 2; step > 0; step /= 2) {
        if (lane < step) {
            red_max[lane] = fmax(red_max[lane], red_max[lane + step]);
            red_min[lane] = fmin(red_min[lane], red_min[lane + step]);
        }
        __syncthreads();
    }

    const double r_max = red_max[0];
    const double diag_min = red_min[0];
    if (bad_flag || !(r_max > 0.0) || !isfinite(r_max)) {
        for (int item = lane; item < extent; item += blockDim.x) {
            r_inv[item] = make_double2(0.0, 0.0);
        }
        if (lane == 0) {
            atomicExch(fallback_flag, 1);
        }
        return;
    }

    constexpr double cond_tol = 1.0e-10;
    bool try_fast = (diag_min > cond_tol * r_max);
    if (try_fast) {
        for (int item = lane; item < extent; item += blockDim.x) {
            const int i = item % k;
            const int j = item / k;
            r_inv[item] = (i == j) ? make_double2(1.0, 0.0) : make_double2(0.0, 0.0);
        }
        __syncthreads();
        // Solve R * X = I by parallel upper-triangular back-substitution (rows k-1 down to 0).
        for (int i = k - 1; i >= 0; --i) {
            const double2 diag = scratch_a[i + i * k];
            for (int j = i + lane; j < k; j += blockDim.x) {
                double2 rhs_ij = (i == j) ? make_double2(1.0, 0.0) : make_double2(0.0, 0.0);
                for (int t = i + 1; t <= j; ++t) {
                    rhs_ij = cuCsub(rhs_ij, cuCmul(scratch_a[i + t * k], r_inv[t + j * k]));
                }
                r_inv[i + j * k] = dev_div(rhs_ij, diag);
            }
            __syncthreads();
        }
        double inv_max = 0.0;
        for (int item = lane; item < extent; item += blockDim.x) {
            const double2 val = r_inv[item];
            if (!isfinite(val.x) || !isfinite(val.y)) {
                atomicExch(&bad_flag, 1);
            } else {
                const double mag = dev_abs(val);
                if (mag > inv_max) {
                    inv_max = mag;
                }
            }
        }
        red_max[lane] = inv_max;
        __syncthreads();
        for (int step = threads / 2; step > 0; step /= 2) {
            if (lane < step) {
                red_max[lane] = fmax(red_max[lane], red_max[lane + step]);
            }
            __syncthreads();
        }
        if (!bad_flag && isfinite(red_max[0]) && red_max[0] * r_max <= 1.0e10) {
            return;
        }
    }

    // Fallback: truncated-SVD pseudoinverse R^+ = (1/r_max) * V_r * Sigma_r^{-2} * V_r^H * S^H.
    if (lane == 0) {
        atomicExch(fallback_flag, 1);
    }
    const double inv_r_max = 1.0 / r_max;
    for (int item = lane; item < extent; item += blockDim.x) {
        scratch_a[item] = dev_scale(scratch_a[item], inv_r_max);
    }
    __syncthreads();

    // Form G = S^H * S in scratch_b (Hermitian PSD).
    for (int item = lane; item < extent; item += blockDim.x) {
        const int p = item % k;
        const int q = item / k;
        double2 sum = make_double2(0.0, 0.0);
        for (int t = 0; t < k; ++t) {
            sum = cuCadd(sum, cuCmul(cuConj(scratch_a[t + p * k]), scratch_a[t + q * k]));
        }
        scratch_b[item] = sum;
    }
    __syncthreads();

    // Diagonalize G = V * Sigma^2 * V^H; V stored in r_inv.
    const bool converged = projected_pencil_detail::jacobi_hermitian_eigendecompose(
        k, scratch_b, r_inv, cosine, sine, red_max, &rotated);
    if (!converged) {
        for (int item = lane; item < extent; item += blockDim.x) {
            r_inv[item] = make_double2(0.0, 0.0);
        }
        return;
    }
    if (lane == 0) {
        double s2_max = 0.0;
        for (int j = 0; j < k; ++j) {
            const double val = scratch_b[j + j * k].x;
            evals[j] = (isfinite(val) && val > 0.0) ? val : 0.0;
            if (evals[j] > s2_max) {
                s2_max = evals[j];
            }
        }
        red_max[0] = s2_max;
    }
    __syncthreads();
    const double s2_max = red_max[0];
    const double s2_cut = fmax(1.0e-20 * s2_max, 1.0e-280);

    // T = V_r * Sigma_r^{-2} * V_r^H into scratch_b.
    for (int item = lane; item < extent; item += blockDim.x) {
        const int p = item % k;
        const int q = item / k;
        double2 sum = make_double2(0.0, 0.0);
        for (int t = 0; t < k; ++t) {
            if (evals[t] > s2_cut) {
                const double2 prod = cuCmul(r_inv[p + t * k], cuConj(r_inv[q + t * k]));
                sum = cuCadd(sum, dev_scale(prod, 1.0 / evals[t]));
            }
        }
        scratch_b[item] = sum;
    }
    __syncthreads();

    // R^+ = (1/r_max) * T * S^H into r_inv.
    for (int item = lane; item < extent; item += blockDim.x) {
        const int p = item % k;
        const int q = item / k;
        double2 sum = make_double2(0.0, 0.0);
        for (int t = 0; t < k; ++t) {
            sum = cuCadd(sum, cuCmul(scratch_b[p + t * k], cuConj(scratch_a[q + t * k])));
        }
        const double2 out = dev_scale(sum, inv_r_max);
        r_inv[item] = (isfinite(out.x) && isfinite(out.y)) ? out : make_double2(0.0, 0.0);
    }
}

template <class T>
class DeviceArray {
public:
    DeviceArray() = default;
    DeviceArray(const DeviceArray &) = delete;
    DeviceArray &operator=(const DeviceArray &) = delete;
    ~DeviceArray() { (void)close(); }

    bool close() noexcept
    {
        auto *current = std::exchange(pointer_, nullptr);
        return current == nullptr || cudaFree(current) == cudaSuccess;
    }

    bool allocate(std::size_t count)
    {
        return count > 0 && count <= std::numeric_limits<std::size_t>::max() / sizeof(T) &&
            cudaMalloc(&pointer_, count * sizeof(T)) == cudaSuccess;
    }

    bool upload(const void *source, std::size_t count, cudaStream_t stream,
                AugmentedRitzDeviceMeasurements &measured)
    {
        if (!allocate(count) ||
            cudaMemcpyAsync(pointer_, source, count * sizeof(T), cudaMemcpyHostToDevice, stream) != cudaSuccess) {
            return false;
        }
        ++measured.setup_host_upload_count;
        measured.setup_host_upload_bytes += count * sizeof(T);
        return true;
    }

    bool read(void *destination, std::size_t count) const
    {
        return cudaMemcpy(destination, pointer_, count * sizeof(T), cudaMemcpyDeviceToHost) == cudaSuccess;
    }

    T *get() const noexcept { return pointer_; }

private:
    T *pointer_ = nullptr;
};

class ModalIterationTrace {
public:
    explicit ModalIterationTrace(std::uint64_t vector_bytes)
    {
        const cuda_trace::ModalEpsSolveTraceConfigV1 config{0, vector_bytes};
        started_ = cuda_trace::begin_modal_eps_solve_v1(config, &token_);
#if defined(__linux__)
        if (!started_ && token_.flags == cuda_trace::modal_eps_trace_unavailable) {
            const int sample = memfd_create("fullmag-cudss-modal-sample", MFD_CLOEXEC);
            if (sample >= 0) {
                const int status = fullmag_fem_cuda_trace_start_modal_v1(
                    sample, 4096, 120000, &capture_token_);
                ::close(sample);
                if (status == FULLMAG_FEM_OK) {
                    started_ = cuda_trace::begin_modal_eps_solve_v1(config, &token_);
                }
            }
        }
#endif
    }

    ~ModalIterationTrace() { finish(); }

    void finish()
    {
        if (finished_) {
            return;
        }
        finished_ = true;
        if (started_) {
            cuda_trace::end_modal_eps_solve_v1(token_, &report_);
        } else {
            report_.flags = token_.flags;
        }
        if (capture_token_ != 0) {
            fullmag_fem_cuda_trace_stats_v1 stats{};
            if (fullmag_fem_cuda_trace_stop_v1(capture_token_, &stats) != FULLMAG_FEM_OK) {
                report_.flags = cuda_trace::modal_eps_trace_lost;
                report_.counter_coverage = 0;
                report_.native_trace_sha256[0] = '\0';
            }
        }
    }

    const auto &report() const noexcept { return report_; }

private:
    cuda_trace::PhaseTokenV1 token_{};
    cuda_trace::ModalEpsSolveTraceV1 report_{};
    std::uint64_t capture_token_ = 0;
    bool started_ = false;
    bool finished_ = false;
};

cudaError_t await_modal_batch(cudaStream_t stream, const PoissonAirboxEigenBlockProblem &problem)
{
    cudaError_t state = cudaSuccess;
    while ((state = cudaStreamQuery(stream)) == cudaErrorNotReady) {
        if (poisson_airbox_modal_cancel_requested(problem)) {
            return cudaErrorNotReady;
        }
        std::this_thread::sleep_for(std::chrono::milliseconds(1));
    }
    return state;
}

struct ModalCudaContext {
    cudaStream_t stream = nullptr;
    cublasHandle_t blas = nullptr;
    cusolverDnHandle_t solver = nullptr;
    cusparseHandle_t sparse = nullptr;
    DeviceArray<std::byte> blas_workspace;

    bool initialize()
    {
        constexpr std::size_t workspace_bytes = 32 * 1024 * 1024;
        return cudaStreamCreateWithFlags(&stream, cudaStreamNonBlocking) == cudaSuccess &&
            cublasCreate(&blas) == CUBLAS_STATUS_SUCCESS &&
            cublasSetStream(blas, stream) == CUBLAS_STATUS_SUCCESS &&
            cublasSetPointerMode(blas, CUBLAS_POINTER_MODE_DEVICE) == CUBLAS_STATUS_SUCCESS &&
            blas_workspace.allocate(workspace_bytes) &&
            cublasSetWorkspace(blas, blas_workspace.get(), workspace_bytes) == CUBLAS_STATUS_SUCCESS &&
            cusolverDnCreate(&solver) == CUSOLVER_STATUS_SUCCESS &&
            cusolverDnSetStream(solver, stream) == CUSOLVER_STATUS_SUCCESS &&
            cusparseCreate(&sparse) == CUSPARSE_STATUS_SUCCESS &&
            cusparseSetStream(sparse, stream) == CUSPARSE_STATUS_SUCCESS &&
            cusparseSetPointerMode(sparse, CUSPARSE_POINTER_MODE_DEVICE) == CUSPARSE_STATUS_SUCCESS;
    }

    ~ModalCudaContext() { (void)close(); }

    bool close() noexcept
    {
        bool ok = !stream || cudaStreamSynchronize(stream) == cudaSuccess;
        if (auto library = std::exchange(sparse, nullptr)) {
            ok = (cusparseDestroy(library) == CUSPARSE_STATUS_SUCCESS) && ok;
        }
        if (auto library = std::exchange(solver, nullptr)) {
            ok = (cusolverDnDestroy(library) == CUSOLVER_STATUS_SUCCESS) && ok;
        }
        if (auto library = std::exchange(blas, nullptr)) {
            ok = (cublasDestroy(library) == CUBLAS_STATUS_SUCCESS) && ok;
        }
        ok = blas_workspace.close() && ok;
        if (auto active_stream = std::exchange(stream, nullptr)) {
            ok = (cudaStreamDestroy(active_stream) == cudaSuccess) && ok;
        }
        return ok;
    }
};

class ModalDeviceCsr {
public:
    ~ModalDeviceCsr() { (void)close(); }

    bool close() noexcept
    {
        auto current = std::exchange(descriptor, nullptr);
        const bool descriptor_closed = current == nullptr || cusparseDestroySpMat(current) == CUSPARSE_STATUS_SUCCESS;
        cached_row_count = 0;
        cached_column_count = 0;
        cached_rows.clear();
        cached_indices.clear();
        return descriptor_closed & rows.close() & indices.close() & entries.close();
    }

    bool upload_or_update(const PoissonAirboxSharedDomainComplexCsrMatrix &matrix, cudaStream_t stream,
                          AugmentedRitzDeviceMeasurements &measured)
    {
        static_assert(sizeof(double2) == sizeof(std::complex<double>));
        const bool same_pattern = descriptor != nullptr &&
            cached_row_count == matrix.row_count &&
            cached_column_count == matrix.column_count &&
            cached_rows == matrix.row_offsets &&
            cached_indices == matrix.column_indices;
        if (same_pattern) {
            const auto bytes = matrix.values.size() * sizeof(double2);
            if (cudaMemcpyAsync(entries.get(), matrix.values.data(), bytes, cudaMemcpyHostToDevice, stream) !=
                cudaSuccess) {
                return false;
            }
            ++measured.setup_host_upload_count;
            measured.setup_host_upload_bytes += bytes;
            return true;
        }
        if (!close()) {
            return false;
        }
        if (!rows.upload(matrix.row_offsets.data(), matrix.row_offsets.size(), stream, measured) ||
            !indices.upload(matrix.column_indices.data(), matrix.column_indices.size(), stream, measured) ||
            !entries.upload(matrix.values.data(), matrix.values.size(), stream, measured) ||
            cusparseCreateCsr(&descriptor, matrix.row_count, matrix.column_count, matrix.values.size(),
                              rows.get(), indices.get(), entries.get(), CUSPARSE_INDEX_32I, CUSPARSE_INDEX_32I,
                              CUSPARSE_INDEX_BASE_ZERO, CUDA_C_64F) != CUSPARSE_STATUS_SUCCESS) {
            return false;
        }
        cached_row_count = matrix.row_count;
        cached_column_count = matrix.column_count;
        cached_rows = matrix.row_offsets;
        cached_indices = matrix.column_indices;
        return true;
    }

    cusparseSpMatDescr_t descriptor = nullptr;
    DeviceArray<std::uint32_t> rows, indices;
    DeviceArray<double2> entries;
    std::uint64_t cached_row_count = 0;
    std::uint64_t cached_column_count = 0;
    std::vector<std::uint32_t> cached_rows;
    std::vector<std::uint32_t> cached_indices;
};

class BorrowedDeviceCsr {
public:
    ~BorrowedDeviceCsr() { (void)close(); }

    bool close() noexcept
    {
        auto current = std::exchange(descriptor, nullptr);
        rows = nullptr;
        indices = nullptr;
        entries = nullptr;
        return current == nullptr || cusparseDestroySpMat(current) == CUSPARSE_STATUS_SUCCESS;
    }

    bool bind(std::uint64_t dimension, std::size_t nnz,
              const std::uint32_t *row_offsets, const std::uint32_t *column_indices,
              const double2 *values)
    {
        if (!close() || dimension == 0 || nnz == 0 ||
            row_offsets == nullptr || column_indices == nullptr || values == nullptr) {
            return false;
        }
        rows = row_offsets;
        indices = column_indices;
        entries = values;
        return cusparseCreateCsr(
                   &descriptor, static_cast<std::int64_t>(dimension), static_cast<std::int64_t>(dimension),
                   static_cast<std::int64_t>(nnz),
                   const_cast<std::uint32_t *>(row_offsets),
                   const_cast<std::uint32_t *>(column_indices),
                   const_cast<double2 *>(values),
                   CUSPARSE_INDEX_32I, CUSPARSE_INDEX_32I,
                   CUSPARSE_INDEX_BASE_ZERO, CUDA_C_64F) == CUSPARSE_STATUS_SUCCESS;
    }

    cusparseSpMatDescr_t descriptor = nullptr;
    const std::uint32_t *rows = nullptr;
    const std::uint32_t *indices = nullptr;
    const double2 *entries = nullptr;
};

struct DenseBlockView {
    double2 *data;
    int rows;
    int stride;
};

class ModalSpmm {
public:
    ~ModalSpmm() { (void)close(); }

    bool close() noexcept
    {
        const auto destroy = [](cusparseDnMatDescr_t &owner) {
            auto descriptor = std::exchange(owner, nullptr);
            return descriptor == nullptr || cusparseDestroyDnMat(descriptor) == CUSPARSE_STATUS_SUCCESS;
        };
        const bool source_closed = destroy(source_);
        const bool target_closed = destroy(target_);
        return workspace_.close() && source_closed && target_closed;
    }

    bool initialize(cusparseHandle_t sparse, cusparseSpMatDescr_t matrix, int columns, DenseBlockView source,
                    DenseBlockView target, const double2 *alpha, const double2 *beta)
    {
        sparse_ = sparse;
        matrix_ = matrix;
        alpha_ = alpha;
        beta_ = beta;
        std::size_t bytes = 0;
        return cusparseCreateDnMat(&source_, source.rows, columns, source.stride, source.data, CUDA_C_64F,
                                   CUSPARSE_ORDER_COL) == CUSPARSE_STATUS_SUCCESS &&
            cusparseCreateDnMat(&target_, target.rows, columns, target.stride, target.data, CUDA_C_64F,
                                 CUSPARSE_ORDER_COL) == CUSPARSE_STATUS_SUCCESS &&
            cusparseSpMM_bufferSize(sparse_, CUSPARSE_OPERATION_NON_TRANSPOSE, CUSPARSE_OPERATION_NON_TRANSPOSE,
                                    alpha_, matrix_, source_, beta_, target_, CUDA_C_64F,
                                    CUSPARSE_SPMM_ALG_DEFAULT, &bytes) == CUSPARSE_STATUS_SUCCESS &&
            (bytes == 0 || workspace_.allocate(bytes));
    }

    bool set_source_pointer(double2 *source_data) const noexcept
    {
        return cusparseDnMatSetValues(source_, source_data) == CUSPARSE_STATUS_SUCCESS;
    }

    bool apply() const
    {
        return cusparseSpMM(sparse_, CUSPARSE_OPERATION_NON_TRANSPOSE, CUSPARSE_OPERATION_NON_TRANSPOSE,
                            alpha_, matrix_, source_, beta_, target_, CUDA_C_64F, CUSPARSE_SPMM_ALG_DEFAULT,
                            workspace_.get()) == CUSPARSE_STATUS_SUCCESS;
    }

private:
    cusparseHandle_t sparse_ = nullptr;
    cusparseSpMatDescr_t matrix_ = nullptr;
    cusparseDnMatDescr_t source_ = nullptr;
    cusparseDnMatDescr_t target_ = nullptr;
    const double2 *alpha_ = nullptr;
    const double2 *beta_ = nullptr;
    DeviceArray<std::byte> workspace_;
};

bool sample_device_usage(std::uint64_t &bytes) noexcept
{
    std::size_t free = 0, total = 0;
    if (cudaMemGetInfo(&free, &total) != cudaSuccess || free > total) {
        return false;
    }
    bytes = total - free;
    return true;
}

std::optional<PoissonAirboxSharedDomainComplexCsrMatrix> assemble_scaled_gyro(
    const CsrMatrixView &gyro, const std::vector<double> &diagonal, double mass_scale)
{
    if (gyro.values_len == 0 || gyro.values_len > std::numeric_limits<std::int32_t>::max() ||
        !std::isfinite(mass_scale) || mass_scale <= 0.0) {
        return std::nullopt;
    }
    PoissonAirboxSharedDomainComplexCsrMatrix matrix;
    matrix.row_count = gyro.row_count;
    matrix.column_count = gyro.column_count;
    matrix.row_offsets.assign(gyro.row_offsets, gyro.row_offsets + gyro.row_offsets_len);
    matrix.column_indices.assign(gyro.column_indices, gyro.column_indices + gyro.column_indices_len);
    matrix.values.resize(gyro.values_len);
    for (std::size_t row = 0; row < gyro.row_count; ++row) {
        for (auto entry = gyro.row_offsets[row]; entry < gyro.row_offsets[row + 1]; ++entry) {
            const double value = mass_scale * gyro.values[entry] * diagonal[row] *
                diagonal[gyro.column_indices[entry]];
            if (!std::isfinite(value)) {
                return std::nullopt;
            }
            matrix.values[entry] = {0.0, value};
        }
    }
    return matrix;
}

std::optional<PoissonAirboxSharedDomainComplexCsrMatrix> assemble_scaled_gyro(
    const PoissonAirboxSharedDomainComplexCsrMatrix &gyro,
    const std::vector<double> &diagonal,
    double mass_scale)
{
    if (gyro.row_count == 0u || gyro.row_count != gyro.column_count || gyro.values.empty() ||
        gyro.values.size() > std::numeric_limits<std::int32_t>::max() ||
        gyro.row_offsets.size() != gyro.row_count + 1u ||
        gyro.column_indices.size() != gyro.values.size() || diagonal.size() < gyro.row_count ||
        !std::isfinite(mass_scale) || mass_scale <= 0.0) {
        return std::nullopt;
    }
    PoissonAirboxSharedDomainComplexCsrMatrix matrix;
    matrix.row_count = gyro.row_count;
    matrix.column_count = gyro.column_count;
    matrix.row_offsets = gyro.row_offsets;
    matrix.column_indices = gyro.column_indices;
    matrix.values.resize(gyro.values.size());
    for (std::size_t row = 0; row < gyro.row_count; ++row) {
        if (matrix.row_offsets[row] > matrix.row_offsets[row + 1u] ||
            matrix.row_offsets[row + 1u] > matrix.values.size()) {
            return std::nullopt;
        }
        for (auto entry = matrix.row_offsets[row]; entry < matrix.row_offsets[row + 1u]; ++entry) {
            const auto index = static_cast<std::size_t>(entry);
            const auto column = matrix.column_indices[index];
            if (column >= gyro.column_count ||
                !std::isfinite(gyro.values[index].real()) || !std::isfinite(gyro.values[index].imag())) {
                return std::nullopt;
            }
            auto value = std::complex<double>(0.0, mass_scale) * gyro.values[index];
            value *= diagonal[row];
            value *= diagonal[column];
            if (!std::isfinite(value.real()) || !std::isfinite(value.imag())) {
                return std::nullopt;
            }
            matrix.values[index] = value;
        }
    }
    return matrix;
}

__global__ void roundoff_hermitian(int columns, double2 *g, double2 *h)
{
    const int index = blockIdx.x * blockDim.x + threadIdx.x;
    if (index >= columns * columns) {
        return;
    }
    const int row = index % columns;
    const int column = index / columns;
    if (row > column) {
        return;
    }
    const int adjoint = column + row * columns;
    const auto g_mean = make_double2(0.5 * g[index].x + 0.5 * g[adjoint].x,
                                     0.5 * g[index].y - 0.5 * g[adjoint].y);
    const auto h_mean = make_double2(0.5 * h[index].x + 0.5 * h[adjoint].x,
                                     0.5 * h[index].y - 0.5 * h[adjoint].y);
    g[index] = g_mean;
    h[index] = h_mean;
    if (row != column) {
        g[adjoint] = cuConj(g_mean);
        h[adjoint] = cuConj(h_mean);
    }
}

// Pre-normalize each column of block [X_q; X_phi] (n x columns) by its q-block
// Euclidean norm, cleanly zeroing any column whose residual norm collapsed below
// 1e-12 relative to orig_opt (if provided) so spectral orthonormalization sees
// unit-norm active directions and exact-zero deflated directions.
__global__ void pre_normalize_krylov_columns(
    int q,
    int n,
    int columns,
    const double2 *orig_opt,
    double2 *block)
{
    const int col = blockIdx.x;
    if (col >= columns) {
        return;
    }
    const int lane = threadIdx.x;
    double local_sq = 0.0;
    double orig_sq = 0.0;
    double2 *col_ptr = block + static_cast<std::size_t>(col) * n;
    const double2 *orig_ptr = orig_opt ? (orig_opt + static_cast<std::size_t>(col) * n) : nullptr;
    for (int row = lane; row < q; row += blockDim.x) {
        const double2 v = col_ptr[row];
        local_sq += v.x * v.x + v.y * v.y;
        if (orig_ptr != nullptr) {
            const double2 o = orig_ptr[row];
            orig_sq += o.x * o.x + o.y * o.y;
        }
    }
    __shared__ double s_local[128];
    __shared__ double s_orig[128];
    s_local[lane] = local_sq;
    s_orig[lane] = orig_sq;
    __syncthreads();
    for (int stride = blockDim.x / 2; stride > 0; stride /= 2) {
        if (lane < stride) {
            s_local[lane] += s_local[lane + stride];
            s_orig[lane] += s_orig[lane + stride];
        }
        __syncthreads();
    }
    const double norm_val = sqrt(s_local[0]);
    const double ref_norm = orig_ptr != nullptr ? sqrt(s_orig[0]) : 1.0;
    // Deflate post-DGKS residuals below 1e-6 * ||orig|| so converged directions
    // cannot amplify O(eps) cuDSS Poisson roundoff into M_H = V^H H V while
    // retaining high-frequency clustered companions next to a dominant pole.
    const double threshold = orig_ptr != nullptr ? fmax(1.0e-6 * ref_norm, 1.0e-300) : 1.0e-300;
    const bool keep = isfinite(norm_val) && norm_val > threshold && isfinite(1.0 / norm_val);
    const double inv_norm = keep ? (1.0 / norm_val) : 0.0;
    for (int row = lane; row < n; row += blockDim.x) {
        const double2 v = col_ptr[row];
        col_ptr[row] = keep ? make_double2(v.x * inv_norm, v.y * inv_norm) : make_double2(0.0, 0.0);
    }
}

// Mirror upper block column (rows 0..col_offset+block_cols-1, cols col_offset..col_offset+block_cols-1)
// into lower block row and symmetrize diagonal block in column-major stride ld.
__global__ void mirror_single_krylov_block_column(int ld, int col_offset, int block_cols, double2 *m)
{
    const int rows = col_offset + block_cols;
    const int total = rows * block_cols;
    const int idx = blockIdx.x * blockDim.x + threadIdx.x;
    if (idx >= total) {
        return;
    }
    const int r = idx % rows;
    const int c = col_offset + idx / rows;
    const int upper = r + c * ld;
    const int lower = c + r * ld;
    if (r < col_offset) {
        m[lower] = cuConj(m[upper]);
    } else if (r <= c) {
        const auto mean = make_double2(0.5 * m[upper].x + 0.5 * m[lower].x,
                                       0.5 * m[upper].y - 0.5 * m[lower].y);
        m[upper] = (r == c) ? make_double2(mean.x, 0.0) : mean;
        if (r != c) {
            m[lower] = cuConj(mean);
        }
    }
}

// Pack upper-left cur_m x cur_m submatrix (from stride src_ld) into contiguous dst (stride cur_m)
// while enforcing exact Hermitian symmetry.
__global__ void pack_hermitian_submatrix(
    int src_ld, int cur_m, const double2 *src_g, const double2 *src_h, double2 *dst_g, double2 *dst_h)
{
    const int idx = blockIdx.x * blockDim.x + threadIdx.x;
    if (idx >= cur_m * cur_m) {
        return;
    }
    const int r = idx % cur_m;
    const int c = idx / cur_m;
    const int s_rc = r + c * src_ld;
    const int s_cr = c + r * src_ld;
    const auto gm = make_double2(0.5 * src_g[s_rc].x + 0.5 * src_g[s_cr].x,
                                 0.5 * src_g[s_rc].y - 0.5 * src_g[s_cr].y);
    const auto hm = make_double2(0.5 * src_h[s_rc].x + 0.5 * src_h[s_cr].x,
                                 0.5 * src_h[s_rc].y - 0.5 * src_h[s_cr].y);
    dst_g[idx] = (r == c) ? make_double2(gm.x, 0.0) : gm;
    dst_h[idx] = (r == c) ? make_double2(hm.x, 0.0) : hm;
}

// Select top `keep` Ritz columns from `cur_m` Hermitian H-inner-product shift-invert
// eigenpairs (M_T z = theta M_H z, where theta = 1 / (omega - shift)).
// Because M_H > 0 and M_T = V^H H T V is Hermitian, wanted modes near `shift` are
// strictly the largest-|theta| extreme eigenvalues — interior ghost modes cannot arise!
__global__ void select_shift_invert_ritz(
    int cur_m,
    int keep,
    double shift,
    int expected_in_window,
    double lower_hz_guarded,
    double upper_hz_guarded,
    double angular_frequency_scale,
    const double *all_theta,
    const double2 *all_z,
    double *selected_inverse,
    double2 *selected_z)
{
    extern __shared__ unsigned char smem[];
    double *scores = reinterpret_cast<double *>(smem);
    double *inv_vals = scores + cur_m;
    int *perm = reinterpret_cast<int *>(inv_vals + cur_m);

    const int lane = threadIdx.x;
    constexpr double kTwoPi = 6.283185307179586476925286766559;
    for (int i = lane; i < cur_m; i += blockDim.x) {
        const double th = all_theta[i];
        double score = -1.0;
        double inv = 0.0;
        if (isfinite(th) && th != 0.0) {
            const double abs_th = fabs(th);
            // omega = shift + 1 / th => inv = 1 / omega = th / (1 + shift * th)
            const double candidate_inv = (abs_th > 1.0)
                ? (1.0 / (shift + 1.0 / th))
                : (th / (1.0 + shift * th));
            if (isfinite(candidate_inv) && candidate_inv != 0.0) {
                inv = candidate_inv;
                score = abs_th;
                if (expected_in_window > 0 && inv > 0.0 && angular_frequency_scale > 0.0) {
                    const double freq = (angular_frequency_scale / inv) / kTwoPi;
                    if (isfinite(freq) && freq > lower_hz_guarded && freq < upper_hz_guarded) {
                        score = 1.0e40 + abs_th;
                    }
                }
            }
        }
        scores[i] = score;
        inv_vals[i] = inv;
        perm[i] = i;
    }
    __syncthreads();
    if (lane == 0) {
        // Insertion sort descending by score (cur_m <= 512).
        for (int j = 1; j < cur_m; ++j) {
            const int key = perm[j];
            const double key_score = scores[key];
            int i = j - 1;
            while (i >= 0 && scores[perm[i]] < key_score) {
                perm[i + 1] = perm[i];
                --i;
            }
            perm[i + 1] = key;
        }
    }
    __syncthreads();
    for (int j = lane; j < keep; j += blockDim.x) {
        selected_inverse[j] = inv_vals[perm[j]];
    }
    for (int item = lane; item < cur_m * keep; item += blockDim.x) {
        const int r = item % cur_m;
        const int c = item / cur_m;
        selected_z[item] = all_z[r + perm[c] * cur_m];
    }
}

__device__ double square_norm(double2 value)
{
    return value.x * value.x + value.y * value.y;
}

__device__ double2 divide(double2 value, double divisor)
{
    return make_double2(value.x / divisor, value.y / divisor);
}

struct ResidualCsrView {
    const std::uint32_t *rows;
    const std::uint32_t *indices;
    const double2 *values;
};

constexpr int residual_threads = 128;

__global__ void modal_residuals(int q, int dimension, const double *scale, double operator_scale,
                                double potential_row_scale, double a_phiq_frobenius,
                                const double *inverse, const double2 *vectors,
                                ResidualCsrView shifted, ResidualCsrView mass, AugmentedRitzCandidate *output)
{
    const int mode = blockIdx.x;
    const int lane = threadIdx.x;
    const double inv_val = inverse[mode];
    if (!isfinite(inv_val) || inv_val == 0.0) {
        if (lane == 0) {
            output[mode] = {0.0, CUDART_INF, CUDART_INF, CUDART_INF, CUDART_INF, 0.0};
        }
        return;
    }
    const double lambda = 1.0 / inv_val;
    const auto *vector = vectors + static_cast<std::size_t>(mode) * dimension;
    double magnetic[4]{}, poisson[3]{};
    double q_orig_sq = 0.0;
    for (int row = lane; row < q; row += residual_threads) {
        const double s_row = scale[row];
        q_orig_sq += square_norm(vector[row]) * s_row * s_row;
        double2 local{}, demag{}, gyro{};
        for (auto entry = shifted.rows[row]; entry < shifted.rows[row + 1]; ++entry) {
            const auto column = shifted.indices[entry];
            const auto value = cuCmul(make_double2(shifted.values[entry].x, 0.0), vector[column]);
            if (column < static_cast<std::uint32_t>(q)) {
                local = cuCadd(local, value);
            } else {
                demag = cuCadd(demag, value);
            }
        }
        for (auto entry = mass.rows[row]; entry < mass.rows[row + 1]; ++entry) {
            gyro = cuCadd(gyro, cuCmul(mass.values[entry], vector[mass.indices[entry]]));
        }
        const double row_scale = operator_scale * s_row;
        local = divide(local, row_scale);
        demag = divide(demag, row_scale);
        gyro = cuCmul(divide(gyro, row_scale), make_double2(lambda, 0.0));
        magnetic[0] += square_norm(cuCsub(cuCadd(local, demag), gyro));
        magnetic[1] += square_norm(local);
        magnetic[2] += square_norm(demag);
        magnetic[3] += square_norm(gyro);
    }
    for (int row = q + lane; row < dimension; row += residual_threads) {
        double2 source{}, potential{};
        for (auto entry = shifted.rows[row]; entry < shifted.rows[row + 1]; ++entry) {
            const auto column = shifted.indices[entry];
            const auto value = cuCmul(shifted.values[entry], vector[column]);
            if (column < static_cast<std::uint32_t>(q)) {
                source = cuCadd(source, value);
            } else {
                potential = cuCadd(potential, value);
            }
        }
        const double row_scale = potential_row_scale * scale[row];
        source = divide(source, row_scale);
        potential = divide(potential, row_scale);
        poisson[0] += square_norm(cuCadd(source, potential));
        poisson[1] += square_norm(source);
        poisson[2] += square_norm(potential);
    }
    __shared__ double sums[8][residual_threads];
    for (int i = 0; i < 4; ++i) {
        sums[i][lane] = magnetic[i];
    }
    for (int i = 0; i < 3; ++i) {
        sums[i + 4][lane] = poisson[i];
    }
    sums[7][lane] = q_orig_sq;
    __syncthreads();
    for (int stride = residual_threads / 2; stride > 0; stride /= 2) {
        if (lane < stride) {
            for (int i = 0; i < 8; ++i) {
                sums[i][lane] += sums[i][lane + stride];
            }
        }
        __syncthreads();
    }
    if (lane == 0) {
        const double q_vec_norm = sqrt(sums[7][0]);
        const double q_l2 = sqrt(sums[0][0]);
        const double phi_l2 = sqrt(sums[4][0]);
        const double q_norm = sqrt(sums[1][0]) + sqrt(sums[2][0]) + sqrt(sums[3][0]) + 1.0e-30;
        // Include a small coupling-matrix backward-error floor (1e-4 * ||A_phiq||_F * ||q||)
        // so genuinely divergence-free / solenoidal modes with A_phiq*q == 0 and phi == 0
        // do not divide O(eps) roundoff by O(eps).
        const double solenoidal_floor = 1.0e-4 * a_phiq_frobenius * q_vec_norm;
        const double phi_norm = sqrt(sums[5][0]) + sqrt(sums[6][0]) + solenoidal_floor + 1.0e-30;
        const bool nontrivial_q = isfinite(q_vec_norm) && q_vec_norm > 1.0e-15;
        const double q_residual = (nontrivial_q && isfinite(q_norm)) ? q_l2 / q_norm : CUDART_INF;
        const double phi_residual = (nontrivial_q && isfinite(phi_norm)) ? phi_l2 / phi_norm : CUDART_INF;
        output[mode] = {inv_val, q_residual, phi_residual, q_l2, phi_l2, 0.0};
    }
}

__global__ void floquet_modal_residuals(int q, int dimension, const double *scale, double operator_scale,
                                        double shift, double potential_row_scale, double a_phiq_frobenius,
                                        const double *inverse, const double2 *vectors,
                                        ResidualCsrView shifted, ResidualCsrView mass,
                                        AugmentedRitzCandidate *output)
{
    const int mode = blockIdx.x;
    const int lane = threadIdx.x;
    const double inv_val = inverse[mode];
    if (!isfinite(inv_val) || inv_val == 0.0) {
        if (lane == 0) {
            output[mode] = {0.0, CUDART_INF, CUDART_INF, CUDART_INF, CUDART_INF, 0.0};
        }
        return;
    }
    const double lambda_scaled = 1.0 / inv_val;
    const auto *vector = vectors + static_cast<std::size_t>(mode) * dimension;
    double magnetic[4]{}, poisson[3]{};
    double q_orig_sq = 0.0;
    for (int row = lane; row < q; row += residual_threads) {
        const double s_row = scale[row];
        q_orig_sq += square_norm(vector[row]) * s_row * s_row;
        double2 shifted_stiffness{}, demag{}, gyro{};
        for (auto entry = shifted.rows[row]; entry < shifted.rows[row + 1]; ++entry) {
            const auto column = shifted.indices[entry];
            const auto value = cuCmul(shifted.values[entry], vector[column]);
            if (column < static_cast<std::uint32_t>(q)) {
                shifted_stiffness = cuCadd(shifted_stiffness, value);
            } else {
                demag = cuCadd(demag, value);
            }
        }
        for (auto entry = mass.rows[row]; entry < mass.rows[row + 1]; ++entry) {
            gyro = cuCadd(gyro, cuCmul(mass.values[entry], vector[mass.indices[entry]]));
        }
        const auto local = divide(cuCadd(shifted_stiffness, cuCmul(make_double2(shift, 0.0), gyro)),
                                  operator_scale * s_row);
        const auto coupling = divide(demag, operator_scale * s_row);
        const auto gyro_term = cuCmul(
            divide(gyro, operator_scale * s_row), make_double2(lambda_scaled, 0.0));
        magnetic[0] += square_norm(cuCsub(cuCadd(local, coupling), gyro_term));
        magnetic[1] += square_norm(local);
        magnetic[2] += square_norm(coupling);
        magnetic[3] += square_norm(gyro_term);
    }
    for (int row = q + lane; row < dimension; row += residual_threads) {
        double2 source{}, potential{};
        for (auto entry = shifted.rows[row]; entry < shifted.rows[row + 1]; ++entry) {
            const auto column = shifted.indices[entry];
            const auto value = cuCmul(shifted.values[entry], vector[column]);
            if (column < static_cast<std::uint32_t>(q)) {
                source = cuCadd(source, value);
            } else {
                potential = cuCadd(potential, value);
            }
        }
        const double row_scale = potential_row_scale * scale[row];
        source = divide(source, row_scale);
        potential = divide(potential, row_scale);
        poisson[0] += square_norm(cuCadd(source, potential));
        poisson[1] += square_norm(source);
        poisson[2] += square_norm(potential);
    }
    __shared__ double sums[8][residual_threads];
    for (int i = 0; i < 4; ++i) {
        sums[i][lane] = magnetic[i];
    }
    for (int i = 0; i < 3; ++i) {
        sums[i + 4][lane] = poisson[i];
    }
    sums[7][lane] = q_orig_sq;
    __syncthreads();
    for (int stride = residual_threads / 2; stride > 0; stride /= 2) {
        if (lane < stride) {
            for (int i = 0; i < 8; ++i) {
                sums[i][lane] += sums[i][lane + stride];
            }
        }
        __syncthreads();
    }
    if (lane == 0) {
        const double q_vec_norm = sqrt(sums[7][0]);
        const double q_l2 = sqrt(sums[0][0]);
        const double phi_l2 = sqrt(sums[4][0]);
        const double q_norm = sqrt(sums[1][0]) + sqrt(sums[2][0]) + sqrt(sums[3][0]) + 1.0e-30;
        const double solenoidal_floor = 1.0e-4 * a_phiq_frobenius * q_vec_norm;
        const double phi_norm = sqrt(sums[5][0]) + sqrt(sums[6][0]) + solenoidal_floor + 1.0e-30;
        const bool nontrivial_q = isfinite(q_vec_norm) && q_vec_norm > 1.0e-15;
        const double q_residual = (nontrivial_q && isfinite(q_norm)) ? q_l2 / q_norm : CUDART_INF;
        const double phi_residual = (nontrivial_q && isfinite(phi_norm)) ? phi_l2 / phi_norm : CUDART_INF;
        output[mode] = {inv_val, q_residual, phi_residual, q_l2, phi_l2, 0.0};
    }
}

__global__ void evaluate_ritz_convergence(
    int columns,
    const ProjectedPencilStatus *status,
    const AugmentedRitzCandidate *candidates,
    int expected_in_window_count,
    double lower_hz_guarded,
    double upper_hz_guarded,
    double angular_frequency_scale,
    double residual_tolerance,
    int *converged_out)
{
    if (threadIdx.x != 0 || blockIdx.x != 0) {
        return;
    }
    if (*status != ProjectedPencilStatus::converged) {
        *converged_out = 0;
        __threadfence_system();
        return;
    }
    constexpr double kTwoPi = 6.283185307179586476925286766559;
    int converged_count = 0;
    for (int i = 0; i < columns; ++i) {
        const auto &c = candidates[i];
        if (!isfinite(c.inverse_scaled_eigenvalue) ||
            !isfinite(c.magnetic_relative_residual) || c.magnetic_relative_residual < 0.0 ||
            !isfinite(c.poisson_relative_residual) || c.poisson_relative_residual < 0.0 ||
            !isfinite(c.magnetic_residual_l2) || !isfinite(c.poisson_residual_l2)) {
            continue;
        }
        const double residual = c.magnetic_relative_residual > c.poisson_relative_residual
            ? c.magnetic_relative_residual
            : c.poisson_relative_residual;
        if (residual > residual_tolerance) {
            continue;
        }
        if (expected_in_window_count > 0) {
            if (c.inverse_scaled_eigenvalue <= 0.0) {
                continue;
            }
            const double frequency = (angular_frequency_scale / c.inverse_scaled_eigenvalue) / kTwoPi;
            if (isfinite(frequency) && frequency > lower_hz_guarded && frequency < upper_hz_guarded) {
                ++converged_count;
            }
        } else if (c.inverse_scaled_eigenvalue != 0.0) {
            ++converged_count;
        }
    }
    const int target = expected_in_window_count > 0 ? expected_in_window_count : columns;
    *converged_out = (converged_count >= target) ? 1 : 0;
    __threadfence_system();
}

// C-1: For pure_neumann k=0, subtract the weighted mean from phi so w^T phi == 0
// and certify residuals against the ORIGINAL unpinned CSR blocks (including the
// grounded DOF row v0!).
void apply_pure_neumann_mean_gauge_and_certify_residuals(
    const PoissonAirboxEigenBlockProblem &problem,
    double operator_scale,
    double mass_scale,
    std::vector<AugmentedRitzCandidate> &candidates,
    std::vector<std::complex<double>> &vectors)
{
    using Complex = std::complex<double>;
    const auto q = static_cast<std::size_t>(problem.q_dof_count);
    const auto phi = static_cast<std::size_t>(problem.phi_dof_count);
    const auto n = q + phi;
    const auto kb = candidates.size();
    double weight_sum = 0.0;
    for (std::size_t j = 0; j < phi; ++j) {
        weight_sum += problem.phi_mean_weights[j];
    }
    if (!(weight_sum > 0.0) || !std::isfinite(weight_sum)) {
        return;
    }
    const double omega_scale = mass_scale / operator_scale;
    double a_phiq_frob2 = 0.0;
    for (std::size_t e = 0; e < static_cast<std::size_t>(problem.A_phiq.values_len); ++e) {
        const double v = problem.A_phiq.values[e];
        a_phiq_frob2 += v * v;
    }
    const double a_phiq_frob = std::sqrt(a_phiq_frob2);
    for (std::size_t col = 0; col < kb; ++col) {
        auto &cand = candidates[col];
        if (!std::isfinite(cand.inverse_scaled_eigenvalue) || cand.inverse_scaled_eigenvalue == 0.0) {
            continue;
        }
        Complex *vec = vectors.data() + col * n;
        Complex *q_vec = vec;
        Complex *phi_vec = vec + q;

        Complex weighted_phi{};
        for (std::size_t j = 0; j < phi; ++j) {
            weighted_phi += problem.phi_mean_weights[j] * phi_vec[j];
        }
        const Complex mean_phi = weighted_phi / weight_sum;
        for (std::size_t j = 0; j < phi; ++j) {
            phi_vec[j] -= mean_phi;
        }
        Complex post_mean{};
        for (std::size_t j = 0; j < phi; ++j) {
            post_mean += problem.phi_mean_weights[j] * phi_vec[j];
        }
        cand.gauge_mean_abs = std::abs(post_mean);

        const double omega = omega_scale / cand.inverse_scaled_eigenvalue;
        const Complex i_omega(0.0, omega);
        double q_res2 = 0.0, a_norm2 = 0.0, demag_norm2 = 0.0, gyro_norm2 = 0.0;
        for (std::size_t row = 0; row < q; ++row) {
            Complex local{}, demag{}, gyro{};
            for (auto e = problem.A_qq.row_offsets[row]; e < problem.A_qq.row_offsets[row + 1]; ++e) {
                local += problem.A_qq.values[e] * q_vec[problem.A_qq.column_indices[e]];
            }
            for (auto e = problem.A_qphi.row_offsets[row]; e < problem.A_qphi.row_offsets[row + 1]; ++e) {
                demag += problem.A_qphi.values[e] * phi_vec[problem.A_qphi.column_indices[e]];
            }
            for (auto e = problem.B_qq.row_offsets[row]; e < problem.B_qq.row_offsets[row + 1]; ++e) {
                gyro += problem.B_qq.values[e] * q_vec[problem.B_qq.column_indices[e]];
            }
            const Complex gyro_term = i_omega * gyro;
            q_res2 += std::norm(local + demag - gyro_term);
            a_norm2 += std::norm(local);
            demag_norm2 += std::norm(demag);
            gyro_norm2 += std::norm(gyro_term);
        }
        double phi_res2 = 0.0, src_norm2 = 0.0, pot_norm2 = 0.0;
        for (std::size_t row = 0; row < phi; ++row) {
            Complex src{}, pot{};
            for (auto e = problem.A_phiq.row_offsets[row]; e < problem.A_phiq.row_offsets[row + 1]; ++e) {
                src += problem.A_phiq.values[e] * q_vec[problem.A_phiq.column_indices[e]];
            }
            for (auto e = problem.A_phiphi.row_offsets[row]; e < problem.A_phiphi.row_offsets[row + 1]; ++e) {
                pot += problem.A_phiphi.values[e] * phi_vec[problem.A_phiphi.column_indices[e]];
            }
            phi_res2 += std::norm(src + pot);
            src_norm2 += std::norm(src);
            pot_norm2 += std::norm(pot);
        }
        double q_vec_norm2 = 0.0;
        for (std::size_t row = 0; row < q; ++row) {
            q_vec_norm2 += std::norm(q_vec[row]);
        }
        const double q_vec_norm = std::sqrt(q_vec_norm2);
        const double q_l2 = std::sqrt(q_res2);
        const double phi_l2 = std::sqrt(phi_res2);
        const double q_denom = std::sqrt(a_norm2) + std::sqrt(demag_norm2) + std::sqrt(gyro_norm2) + 1.0e-30;
        const double phi_denom = std::sqrt(src_norm2) + std::sqrt(pot_norm2) +
            1.0e-4 * a_phiq_frob * q_vec_norm + 1.0e-30;
        const bool nontrivial_q = std::isfinite(q_vec_norm) && q_vec_norm > 1.0e-15;
        cand.magnetic_residual_l2 = q_l2;
        cand.poisson_residual_l2 = phi_l2;
        cand.magnetic_relative_residual = (nontrivial_q && std::isfinite(q_denom))
            ? q_l2 / q_denom : std::numeric_limits<double>::infinity();
        cand.poisson_relative_residual = (nontrivial_q && std::isfinite(phi_denom))
            ? phi_l2 / phi_denom : std::numeric_limits<double>::infinity();
    }
}

} // namespace

cudaError_t launch_safe_upper_triangular_pinv(
    int k,
    int ld_r,
    const double2 *r_matrix,
    double2 *r_inv,
    double2 *scratch_a,
    double2 *scratch_b,
    int *fallback_flag,
    cudaStream_t stream) noexcept
{
    if (k < 1 || k > max_projected_pencil_dimension || ld_r < k ||
        !r_matrix || !r_inv || !scratch_a || !scratch_b || !fallback_flag) {
        return cudaErrorInvalidValue;
    }
    const int players = k + (k & 1);
    const std::size_t half_players = static_cast<std::size_t>(players / 2);
    const std::size_t smem_bytes =
        half_players * (sizeof(double2) + sizeof(double)) +
        static_cast<std::size_t>(k) * sizeof(double);
    safe_upper_triangular_pinv_kernel<<<1, projected_pencil_detail::block_size, smem_bytes, stream>>>(
        k, ld_r, r_matrix, r_inv, scratch_a, scratch_b, fallback_flag);
    return cudaGetLastError();
}

struct AugmentedModalGpuSession::Impl {
    ModalCudaContext cuda;
    std::unique_ptr<CudssModalShift> shift_factor;
    ModalDeviceCsr mass_matrix;
    int *host_converged_flag = nullptr;
    int *device_converged_flag = nullptr;
    std::size_t retired_analysis_count = 0;
    std::size_t retired_factorization_count = 0;
    std::size_t retired_warm_solve_count = 0;
    bool open = false;

    ~Impl() { (void)close(); }

    void retire_shift_counts() noexcept
    {
        if (shift_factor) {
            retired_analysis_count += shift_factor->analysis_count();
            retired_factorization_count += shift_factor->factorization_count();
            retired_warm_solve_count += shift_factor->warm_solve_count();
        }
    }

    bool initialize(const char **failure)
    {
        if (!cuda.initialize()) {
            if (failure) {
                *failure = "cudss_ritz_cuda_context_failed";
            }
            return false;
        }
        if (cudaHostAlloc(reinterpret_cast<void **>(&host_converged_flag), sizeof(int),
                          cudaHostAllocMapped) == cudaSuccess) {
            if (cudaHostGetDevicePointer(reinterpret_cast<void **>(&device_converged_flag),
                                         host_converged_flag, 0) == cudaSuccess) {
                *host_converged_flag = 0;
            } else {
                cudaFreeHost(host_converged_flag);
                host_converged_flag = nullptr;
                device_converged_flag = nullptr;
            }
        }
        open = true;
        return true;
    }

    bool close() noexcept
    {
        if (!open && !shift_factor && !host_converged_flag && cuda.stream == nullptr) {
            return true;
        }
        bool closed = true;
        retire_shift_counts();
        if (shift_factor) {
            closed = shift_factor->close() && closed;
            shift_factor.reset();
        }
        closed = mass_matrix.close() && closed;
        if (host_converged_flag != nullptr) {
            if (cuda.stream != nullptr) {
                closed = (cudaStreamSynchronize(cuda.stream) == cudaSuccess) && closed;
            }
            closed = (cudaFreeHost(host_converged_flag) == cudaSuccess) && closed;
            host_converged_flag = nullptr;
            device_converged_flag = nullptr;
        }
        closed = cuda.close() && closed;
        open = false;
        return closed;
    }

    std::size_t total_analysis_count() const noexcept
    {
        return retired_analysis_count + (shift_factor ? shift_factor->analysis_count() : 0u);
    }

    std::size_t total_factorization_count() const noexcept
    {
        return retired_factorization_count + (shift_factor ? shift_factor->factorization_count() : 0u);
    }

    std::size_t total_warm_solve_count() const noexcept
    {
        return retired_warm_solve_count + (shift_factor ? shift_factor->warm_solve_count() : 0u);
    }

    std::optional<int> factor_inertia_probe(
        const OpenAirboxAugmentedPencil &pencil,
        const char **failure,
        std::optional<std::size_t> device_budget_cap_bytes)
    {
        if (!failure) {
            return std::nullopt;
        }
        *failure = nullptr;
        if (!open) {
            *failure = "cudss_session_not_open";
            return std::nullopt;
        }
        if (!shift_factor) {
            shift_factor = CudssModalShift::create(
                pencil, 1, cuda.stream, failure, device_budget_cap_bytes, /*prepare_for_solve=*/false);
            if (!shift_factor) {
                return std::nullopt;
            }
        } else {
            if (!shift_factor->refactor_for_shift(
                    pencil, 1, failure, device_budget_cap_bytes, /*prepare_for_solve=*/false)) {
                if (*failure == nullptr ||
                    (std::strcmp(*failure, "cudss_factorization_info_failed") != 0 &&
                     std::strcmp(*failure, "cudss_peak_memory_budget_exceeded") != 0)) {
                    retire_shift_counts();
                    (void)shift_factor->close();
                    shift_factor.reset();
                }
                return std::nullopt;
            }
        }
        const auto inertia = shift_factor->negative_inertia();
        if (!inertia) {
            *failure = "cudss_window_inertia_unavailable_or_perturbed";
        }
        return inertia;
    }
};

AugmentedModalGpuSession::AugmentedModalGpuSession() : impl_(std::make_unique<Impl>()) {}
AugmentedModalGpuSession::~AugmentedModalGpuSession() = default;

std::unique_ptr<AugmentedModalGpuSession> AugmentedModalGpuSession::create(const char **failure)
{
    if (failure) {
        *failure = nullptr;
    }
    auto session = std::unique_ptr<AugmentedModalGpuSession>(new AugmentedModalGpuSession);
    if (!session->impl_->initialize(failure)) {
        return nullptr;
    }
    return session;
}

std::optional<int> AugmentedModalGpuSession::factor_inertia_probe(
    const OpenAirboxAugmentedPencil &pencil,
    const char **failure,
    std::optional<std::size_t> device_budget_cap_bytes)
{
    return impl_->factor_inertia_probe(pencil, failure, device_budget_cap_bytes);
}

std::size_t AugmentedModalGpuSession::analysis_count() const noexcept { return impl_->total_analysis_count(); }
std::size_t AugmentedModalGpuSession::factorization_count() const noexcept { return impl_->total_factorization_count(); }
std::size_t AugmentedModalGpuSession::warm_solve_count() const noexcept { return impl_->total_warm_solve_count(); }
bool AugmentedModalGpuSession::close() noexcept { return impl_->close(); }
bool AugmentedModalGpuSession::sample_device_memory_bytes(std::uint64_t &bytes) noexcept
{
    return sample_device_usage(bytes);
}

static std::optional<AugmentedRitzBlock> solve_augmented_ritz_impl(
    AugmentedModalGpuSession *external_session,
    const PoissonAirboxEigenBlockProblem &problem,
    const FloquetAirboxAugmentedPencilView *floquet_blocks,
    bool allow_periodic_robin,
    double operator_scale, double mass_scale, double shift, double mu0, int columns,
    const AugmentedRitzEarlyStop &early_stop,
    const char **failure)
{
    if (!failure) {
        return std::nullopt;
    }
    *failure = nullptr;
    const auto fail = [&](const char *reason) -> std::optional<AugmentedRitzBlock> {
        *failure = reason;
        return std::nullopt;
    };
    const std::uint64_t q_dofs = floquet_blocks != nullptr
        ? floquet_blocks->a_qq.row_count
        : problem.q_dof_count;
    const std::uint64_t phi_dofs = floquet_blocks != nullptr
        ? floquet_blocks->p.row_count
        : problem.phi_dof_count;
    if (columns < 1 || columns > max_projected_pencil_dimension ||
        q_dofs == 0u || phi_dofs == 0u ||
        q_dofs > static_cast<std::uint64_t>(std::numeric_limits<int>::max()) ||
        phi_dofs > static_cast<std::uint64_t>(std::numeric_limits<int>::max()) - q_dofs ||
        static_cast<std::uint64_t>(columns) > q_dofs ||
        (floquet_blocks != nullptr &&
         (problem.q_dof_count != q_dofs || problem.phi_dof_count != phi_dofs)) ||
        problem.max_outer_iterations == 0 ||
        problem.max_outer_iterations >= std::numeric_limits<int>::max() / 4 ||
        !std::isfinite(mass_scale) || mass_scale <= 0.0 || !std::isfinite(shift)) {
        return fail("cudss_ritz_invalid_configuration");
    }
    auto pencil = floquet_blocks != nullptr
        ? assemble_floquet_airbox_augmented_pencil(*floquet_blocks, operator_scale, shift * mass_scale, mu0)
        : (allow_periodic_robin
               ? assemble_k0_airbox_augmented_pencil(problem, operator_scale, shift * mass_scale, mu0)
               : assemble_open_airbox_augmented_pencil(problem, operator_scale, shift * mass_scale, mu0));
    if (!pencil) {
        return fail("cudss_ritz_invalid_augmented_pencil");
    }
    const auto gyro = floquet_blocks != nullptr
        ? assemble_scaled_gyro(floquet_blocks->b_qq, pencil->equilibration, mass_scale)
        : assemble_scaled_gyro(problem.B_qq, pencil->equilibration, mass_scale);
    if (!gyro) {
        return fail("cudss_ritz_invalid_gyrotropic_mass");
    }
    const int q = static_cast<int>(q_dofs);
    const int n = static_cast<int>(pencil->complex_csr.row_count);
    const auto kb = static_cast<std::size_t>(columns);
    const auto sweeps = static_cast<int>(problem.max_outer_iterations);
    const auto cancelled = [&] {
        return problem.cancel_requested && problem.cancel_requested(problem.cancel_user_data) != 0;
    };
    if (cancelled()) {
        return fail("cudss_ritz_cancelled");
    }
    AugmentedRitzDeviceMeasurements measured;
    measured.memory_sampled = sample_device_usage(measured.memory_at_setup_bytes);

    std::unique_ptr<AugmentedModalGpuSession> owned_session;
    AugmentedModalGpuSession *session = external_session;
    if (session == nullptr) {
        owned_session = AugmentedModalGpuSession::create(failure);
        if (!owned_session) {
            return std::nullopt;
        }
        session = owned_session.get();
    }
    auto &impl = session->impl();
    auto &cuda = impl.cuda;
    if (!impl.shift_factor) {
        impl.shift_factor = CudssModalShift::create(
            *pencil, columns, cuda.stream, failure, std::nullopt, /*prepare_for_solve=*/true);
        if (!impl.shift_factor) {
            return std::nullopt;
        }
    } else if (!impl.shift_factor->refactor_for_shift(
                   *pencil, columns, failure, std::nullopt, /*prepare_for_solve=*/true)) {
        if (*failure == nullptr ||
            (std::strcmp(*failure, "cudss_factorization_info_failed") != 0 &&
             std::strcmp(*failure, "cudss_peak_memory_budget_exceeded") != 0)) {
            impl.retire_shift_counts();
            (void)impl.shift_factor->close();
            impl.shift_factor.reset();
        }
        return std::nullopt;
    }
    auto *factor = impl.shift_factor.get();
    measured.cudss_symbolic_memory_observation = factor->symbolic_memory_observation();
    if (!factor->prepare_device_replay(failure)) {
        return std::nullopt;
    }
    measured.setup_host_upload_count = factor->last_csr_upload_count();
    measured.setup_host_upload_bytes = factor->last_csr_upload_bytes();
    measured.qualified_graph_nodes = factor->device_replay_nodes();

    // O-3: Choose Thick-Restart Block Krylov depth p (1..4) adaptively while
    // capping the single-block projected Jacobi dimension at 64 so consumer GPUs
    // (1:64 FP64 ratio) complete each projected solve in ~1-2 ms instead of
    // spending seconds on a 256x256 single-SM Jacobi pass.
    constexpr int max_fast_krylov_projected_dim = 64;
    int krylov_blocks = 1;
    if (sweeps >= 2 && q >= 2 * columns && max_fast_krylov_projected_dim >= 2 * columns) {
        const int max_by_dim = std::min({
            4,
            sweeps,
            q / columns,
            max_fast_krylov_projected_dim / columns,
        });
        std::size_t free_bytes = 0, total_bytes = 0;
        int max_by_vram = max_by_dim;
        if (cudaMemGetInfo(&free_bytes, &total_bytes) == cudaSuccess) {
            const std::size_t single_block_bytes = static_cast<std::size_t>(n) * kb * sizeof(double2);
            const std::size_t krylov_budget = std::max<std::size_t>(free_bytes / 6u, 32u * 1024u * 1024u);
            if (single_block_bytes > 0) {
                max_by_vram = static_cast<int>(std::max<std::size_t>(1u, krylov_budget / single_block_bytes));
            }
        }
        krylov_blocks = std::max(1, std::min(max_by_dim, max_by_vram));
    }
    const int krylov_dim = krylov_blocks * columns;
    const auto km = static_cast<std::size_t>(krylov_dim);
    const bool use_thick_krylov = krylov_blocks >= 2;

    // O-3: mode_vectors aliases stiffness_q (disjoint lifetimes), saving a full n*kb VRAM buffer!
    DeviceArray<double> diagonal, inverse, inverse_m;
    DeviceArray<ProjectedPencilStatus> projected_status;
    DeviceArray<AugmentedRitzCandidate> residuals;
    DeviceArray<double2> basis, lift, stiffness_q, gyro_q, constants;
    DeviceArray<double2> projected_g, projected_h, work_g, work_h, coefficients;
    DeviceArray<double2> packed_g, packed_h, gram_scratch, selected_z;
    const std::size_t lift_elements = static_cast<std::size_t>(n) * km;
    bool buffers_ok =
        basis.allocate(q * kb) &&
        lift.allocate(lift_elements) &&
        stiffness_q.allocate(static_cast<std::size_t>(n) * kb) &&
        gyro_q.allocate(q * kb) &&
        projected_g.allocate(km * km) &&
        projected_h.allocate(km * km) &&
        work_g.allocate(km * km) &&
        work_h.allocate(km * km) &&
        coefficients.allocate(km * km) &&
        inverse.allocate(kb) &&
        residuals.allocate(kb) &&
        projected_status.allocate(1) &&
        diagonal.upload(pencil->equilibration.data(), n, cuda.stream, measured);
    if (buffers_ok && use_thick_krylov) {
        buffers_ok =
            inverse_m.allocate(km) &&
            packed_g.allocate(km * km) &&
            packed_h.allocate(km * km) &&
            gram_scratch.allocate(km * kb) &&
            selected_z.allocate(km * kb);
    }
    if (!buffers_ok) {
        return fail("cudss_ritz_device_buffers_failed");
    }
    const std::array<double2, 4> scalars{{{1.0, 0.0}, {0.0, 0.0}, {shift, 0.0}, {-1.0, 0.0}}};
    if (!constants.upload(scalars.data(), scalars.size(), cuda.stream, measured)) {
        return fail("cudss_ritz_device_scalars_failed");
    }
    const double2 *one = constants.get();
    const double2 *zero = one + 1;
    const double2 *theta = one + 2;
    const double2 *minus_one = one + 3;

    std::vector<double2> seed(q * kb);
    std::mt19937_64 generator(8006);
    const auto sample = [&] { return 2.0 * static_cast<double>(generator() >> 11) * 0x1.0p-53 - 1.0; };
    for (auto &entry : seed) {
        entry = {sample(), sample()};
    }
    if (use_thick_krylov) {
        for (std::size_t col = 0; col < kb; ++col) {
            double norm_sq = 0.0;
            for (int row = 0; row < q; ++row) {
                const auto &v = seed[col * q + row];
                norm_sq += v.x * v.x + v.y * v.y;
            }
            const double inv = norm_sq > 0.0 ? (1.0 / std::sqrt(norm_sq)) : 0.0;
            for (int row = 0; row < q; ++row) {
                seed[col * q + row].x *= inv;
                seed[col * q + row].y *= inv;
            }
        }
    }
    if (cudaMemcpyAsync(basis.get(), seed.data(), seed.size() * sizeof(double2),
                        cudaMemcpyHostToDevice, cuda.stream) != cudaSuccess ||
        cudaStreamSynchronize(cuda.stream) != cudaSuccess) {
        return fail("cudss_ritz_seed_upload_failed");
    }
    ++measured.setup_host_upload_count;
    measured.setup_host_upload_bytes += seed.size() * sizeof(double2);

    // Zero duplicate CSR upload: bind cuSPARSE directly to cuDSS's device CSR buffers.
    BorrowedDeviceCsr shifted_matrix;
    ModalSpmm build_rhs, apply_shifted, add_shift_back, apply_gyro;
    const DenseBlockView basis_view{basis.get(), q, q};
    if (!shifted_matrix.bind(factor->dimension(), factor->nnz(),
                             factor->device_row_offsets(), factor->device_columns(),
                             factor->device_entries()) ||
        !impl.mass_matrix.upload_or_update(*gyro, cuda.stream, measured) ||
        !build_rhs.initialize(cuda.sparse, impl.mass_matrix.descriptor, columns, basis_view,
                              {factor->rhs(), q, n}, one, zero) ||
        !apply_shifted.initialize(cuda.sparse, shifted_matrix.descriptor, columns, {lift.get(), n, n},
                                   {stiffness_q.get(), n, n}, one, zero) ||
        !add_shift_back.initialize(cuda.sparse, impl.mass_matrix.descriptor, columns, basis_view,
                                   {stiffness_q.get(), q, n}, theta, one) ||
        !apply_gyro.initialize(cuda.sparse, impl.mass_matrix.descriptor, columns, basis_view,
                              {gyro_q.get(), q, q}, one, zero)) {
        return fail("cudss_ritz_sparse_apply_setup_failed");
    }
    std::unique_ptr<AugmentedModalQr> qr;
    if (!use_thick_krylov) {
        qr = AugmentedModalQr::create(q, n - q, columns, sweeps + 2, basis.get(), cuda.solver, cuda.blas, cuda.stream);
        if (!qr || cudaStreamSynchronize(cuda.stream) != cudaSuccess) {
            return fail("cudss_ritz_iteration_setup_failed");
        }
        if (!qr->enqueue(nullptr) || !build_rhs.apply() || cudaStreamSynchronize(cuda.stream) != cudaSuccess) {
            return fail("cudss_ritz_initial_action_failed");
        }
    } else if (!build_rhs.apply() || cudaStreamSynchronize(cuda.stream) != cudaSuccess) {
        return fail("cudss_ritz_initial_action_failed");
    }

    // Pre-trace warmup of ALL cuSPARSE SpMM descriptors and cuBLAS ZGEMM kernel
    // shapes executed inside ModalIterationTrace. Under CUDA 12 lazy module loading,
    // first invocation of a CUTLASS ZGEMM tile (e.g. cutlass_80_tensorop_z884gemm)
    // triggers 16-byte static device allocations inside cuLibraryGetKernel; running
    // one zeroed warmup pass per distinct shape before trace start guarantees zero
    // allocations, zero H2D/D2H, and zero host syncs inside the timed CUPTI window.
    {
        bool warmup_ok =
            cudaMemsetAsync(lift.get(), 0, lift_elements * sizeof(double2), cuda.stream) == cudaSuccess &&
            cudaMemsetAsync(stiffness_q.get(), 0, static_cast<std::size_t>(n) * kb * sizeof(double2), cuda.stream) == cudaSuccess &&
            cudaMemsetAsync(gyro_q.get(), 0, static_cast<std::size_t>(q) * kb * sizeof(double2), cuda.stream) == cudaSuccess &&
            cudaMemsetAsync(projected_g.get(), 0, km * km * sizeof(double2), cuda.stream) == cudaSuccess &&
            cudaMemsetAsync(projected_h.get(), 0, km * km * sizeof(double2), cuda.stream) == cudaSuccess &&
            cudaMemsetAsync(work_g.get(), 0, km * km * sizeof(double2), cuda.stream) == cudaSuccess &&
            cudaMemsetAsync(coefficients.get(), 0, km * km * sizeof(double2), cuda.stream) == cudaSuccess;
        if (warmup_ok && use_thick_krylov) {
            warmup_ok =
                cudaMemsetAsync(gram_scratch.get(), 0, km * kb * sizeof(double2), cuda.stream) == cudaSuccess &&
                cudaMemsetAsync(selected_z.get(), 0, km * kb * sizeof(double2), cuda.stream) == cudaSuccess;
        }
        if (warmup_ok) {
            warmup_ok =
                apply_shifted.set_source_pointer(lift.get()) &&
                apply_shifted.apply() &&
                add_shift_back.apply() &&
                apply_gyro.apply();
        }
        if (warmup_ok) {
            if (!use_thick_krylov) {
                warmup_ok =
                    cublasZgemm(cuda.blas, CUBLAS_OP_C, CUBLAS_OP_N, columns, columns, q, one,
                                basis.get(), q, gyro_q.get(), q, zero, projected_g.get(), columns) == CUBLAS_STATUS_SUCCESS &&
                    cublasZgemm(cuda.blas, CUBLAS_OP_C, CUBLAS_OP_N, columns, columns, q, one,
                                basis.get(), q, stiffness_q.get(), n, zero, projected_h.get(), columns) == CUBLAS_STATUS_SUCCESS &&
                    cublasZgemm(cuda.blas, CUBLAS_OP_N, CUBLAS_OP_N, n, columns, columns, one,
                                lift.get(), n, coefficients.get(), columns, zero, stiffness_q.get(), n) == CUBLAS_STATUS_SUCCESS &&
                    cublasZgemm(cuda.blas, CUBLAS_OP_N, CUBLAS_OP_N, n - q, columns, columns, one,
                                lift.get() + q, n, coefficients.get(), columns, zero, stiffness_q.get() + q, n) == CUBLAS_STATUS_SUCCESS;
            } else {
                for (int b = 1; warmup_ok && b <= krylov_blocks; ++b) {
                    const int m_rows = b * columns;
                    warmup_ok =
                        cublasZgemm(cuda.blas, CUBLAS_OP_C, CUBLAS_OP_N, m_rows, columns, q, one,
                                    lift.get(), n, stiffness_q.get(), n, zero,
                                    gram_scratch.get(), m_rows) == CUBLAS_STATUS_SUCCESS &&
                        cublasZgemm(cuda.blas, CUBLAS_OP_C, CUBLAS_OP_N, m_rows, columns, q, one,
                                    lift.get(), n, stiffness_q.get(), n, zero,
                                    projected_h.get(), krylov_dim) == CUBLAS_STATUS_SUCCESS &&
                        cublasZgemm(cuda.blas, CUBLAS_OP_N, CUBLAS_OP_N, n, columns, m_rows, one,
                                    lift.get(), n, selected_z.get(), m_rows, zero,
                                    stiffness_q.get(), n) == CUBLAS_STATUS_SUCCESS &&
                        cublasZgemm(cuda.blas, CUBLAS_OP_N, CUBLAS_OP_N, n, columns, m_rows, minus_one,
                                    lift.get(), n, gram_scratch.get(), m_rows, one,
                                    stiffness_q.get(), n) == CUBLAS_STATUS_SUCCESS;
                }
            }
        }
        if (!warmup_ok || cudaStreamSynchronize(cuda.stream) != cudaSuccess) {
            return fail("cudss_ritz_warmup_failed");
        }
    }

    double a_phiq_frob2 = 0.0;
    if (floquet_blocks != nullptr) {
        for (const auto &v : floquet_blocks->a_phiq.values) {
            a_phiq_frob2 += std::norm(v);
        }
    } else {
        for (std::size_t e = 0; e < static_cast<std::size_t>(problem.A_phiq.values_len); ++e) {
            const double v = problem.A_phiq.values[e];
            a_phiq_frob2 += v * v;
        }
    }
    const double a_phiq_frobenius = std::sqrt(a_phiq_frob2);

    double2 *const mode_vectors_ptr = stiffness_q.get();
    const auto launch_residuals_kernel = [&]() -> bool {
        if (floquet_blocks != nullptr) {
            floquet_modal_residuals<<<columns, residual_threads, 0, cuda.stream>>>(
                q, n, diagonal.get(), operator_scale, shift, pencil->potential_row_scale,
                a_phiq_frobenius, inverse.get(), mode_vectors_ptr,
                {shifted_matrix.rows, shifted_matrix.indices, shifted_matrix.entries},
                {impl.mass_matrix.rows.get(), impl.mass_matrix.indices.get(), impl.mass_matrix.entries.get()},
                residuals.get());
        } else {
            modal_residuals<<<columns, residual_threads, 0, cuda.stream>>>(
                q, n, diagonal.get(), operator_scale, pencil->potential_row_scale,
                a_phiq_frobenius, inverse.get(), mode_vectors_ptr,
                {shifted_matrix.rows, shifted_matrix.indices, shifted_matrix.entries},
                {impl.mass_matrix.rows.get(), impl.mass_matrix.indices.get(), impl.mass_matrix.entries.get()},
                residuals.get());
        }
        return cudaGetLastError() == cudaSuccess;
    };

    const auto project_single_block = [&](const char *&stage_failure) -> bool {
        if (!apply_shifted.set_source_pointer(lift.get()) ||
            !apply_shifted.apply() || !add_shift_back.apply() || !apply_gyro.apply()) {
            stage_failure = "cudss_ritz_projected_actions_failed";
            return false;
        }
        if (cublasZgemm(cuda.blas, CUBLAS_OP_C, CUBLAS_OP_N, columns, columns, q, one,
                        basis.get(), q, gyro_q.get(), q, zero, projected_g.get(), columns) != CUBLAS_STATUS_SUCCESS ||
            cublasZgemm(cuda.blas, CUBLAS_OP_C, CUBLAS_OP_N, columns, columns, q, one,
                        basis.get(), q, stiffness_q.get(), n, zero, projected_h.get(), columns) != CUBLAS_STATUS_SUCCESS) {
            stage_failure = "cudss_ritz_projection_failed";
            return false;
        }
        constexpr int symmetrize_threads = 128;
        roundoff_hermitian<<<(columns * columns + symmetrize_threads - 1) / symmetrize_threads,
                             symmetrize_threads, 0, cuda.stream>>>(columns, projected_g.get(), projected_h.get());
        if (cudaGetLastError() != cudaSuccess ||
            launch_projected_pencil(columns, projected_g.get(), projected_h.get(), work_g.get(), work_h.get(),
                                    coefficients.get(), inverse.get(), projected_status.get(), cuda.stream,
                                    /*allow_deflation=*/true) != cudaSuccess) {
            stage_failure = "cudss_ritz_projected_eigensolve_launch_failed";
            return false;
        }
        if (cublasZgemm(cuda.blas, CUBLAS_OP_N, CUBLAS_OP_N, n, columns, columns, one,
                        lift.get(), n, coefficients.get(), columns, zero, mode_vectors_ptr, n) !=
            CUBLAS_STATUS_SUCCESS) {
            stage_failure = "cudss_ritz_modal_reconstruction_failed";
            return false;
        }
        if (!launch_residuals_kernel()) {
            stage_failure = "cudss_ritz_residual_execution_failed";
            return false;
        }
        return true;
    };

    const std::size_t q_pitch = static_cast<std::size_t>(q) * sizeof(double2);
    const std::size_t n_pitch = static_cast<std::size_t>(n) * sizeof(double2);

    // Fill column/row block `block_idx` of M_H = V^H H V in `projected_h`.
    // Precondition: lift[block_idx] holds V_{block_idx} (n x k) and basis holds V_{block_idx}[0..q].
    const auto project_h_block_column = [&](int block_idx, const char *&stage_failure) -> bool {
        double2 *const v_block = lift.get() + static_cast<std::size_t>(block_idx) * static_cast<std::size_t>(n) * kb;
        if (!apply_shifted.set_source_pointer(v_block) ||
            !apply_shifted.apply() || !add_shift_back.apply()) {
            stage_failure = "cudss_ritz_projected_actions_failed";
            return false;
        }
        const int rows_active = (block_idx + 1) * columns;
        const int col_offset = block_idx * columns;
        if (cublasZgemm(cuda.blas, CUBLAS_OP_C, CUBLAS_OP_N, rows_active, columns, q, one,
                        lift.get(), n, stiffness_q.get(), n, zero,
                        projected_h.get() + static_cast<std::size_t>(col_offset) * km, krylov_dim) !=
                CUBLAS_STATUS_SUCCESS) {
            stage_failure = "cudss_ritz_projection_failed";
            return false;
        }
        constexpr int threads = 128;
        const int total = rows_active * columns;
        mirror_single_krylov_block_column<<<(total + threads - 1) / threads, threads, 0, cuda.stream>>>(
            krylov_dim, col_offset, columns, projected_h.get());
        if (cudaGetLastError() != cudaSuccess) {
            stage_failure = "cudss_ritz_projection_failed";
            return false;
        }
        return true;
    };

    // Fill column/row block `block_idx` of M_T = V^H (H T V) in `projected_g`,
    // using the exact Hermitian identity H T V_j = G V_j + shift * G (T V_j).
    // Precondition: gyro_q holds G * V_{block_idx}, factor->solution() holds W = T * V_{block_idx}.
    const auto project_mt_block_column = [&](int block_idx, const char *&stage_failure) -> bool {
        if (cudaMemcpy2DAsync(stiffness_q.get(), n_pitch, gyro_q.get(), q_pitch, q_pitch, columns,
                              cudaMemcpyDeviceToDevice, cuda.stream) != cudaSuccess ||
            cudaMemcpy2DAsync(basis.get(), q_pitch, factor->solution(), n_pitch, q_pitch, columns,
                              cudaMemcpyDeviceToDevice, cuda.stream) != cudaSuccess ||
            !add_shift_back.apply()) {
            stage_failure = "cudss_ritz_projected_actions_failed";
            return false;
        }
        const int rows_active = (block_idx + 1) * columns;
        const int col_offset = block_idx * columns;
        if (cublasZgemm(cuda.blas, CUBLAS_OP_C, CUBLAS_OP_N, rows_active, columns, q, one,
                        lift.get(), n, stiffness_q.get(), n, zero,
                        projected_g.get() + static_cast<std::size_t>(col_offset) * km, krylov_dim) !=
                CUBLAS_STATUS_SUCCESS) {
            stage_failure = "cudss_ritz_projection_failed";
            return false;
        }
        constexpr int threads = 128;
        const int total = rows_active * columns;
        mirror_single_krylov_block_column<<<(total + threads - 1) / threads, threads, 0, cuda.stream>>>(
            krylov_dim, col_offset, columns, projected_g.get());
        if (cudaGetLastError() != cudaSuccess) {
            stage_failure = "cudss_ritz_projection_failed";
            return false;
        }
        return true;
    };

    const auto solve_krylov_cycle = [&](int active_blocks, const char *&stage_failure) -> bool {
        const int cur_m = active_blocks * columns;
        constexpr int threads = 128;
        pack_hermitian_submatrix<<<(cur_m * cur_m + threads - 1) / threads, threads, 0, cuda.stream>>>(
            krylov_dim, cur_m, projected_g.get(), projected_h.get(), packed_g.get(), packed_h.get());
        if (cudaGetLastError() != cudaSuccess ||
            launch_projected_pencil(cur_m, packed_g.get(), packed_h.get(), work_g.get(), work_h.get(),
                                    coefficients.get(), inverse_m.get(), projected_status.get(), cuda.stream,
                                    /*allow_deflation=*/true) != cudaSuccess) {
            stage_failure = "cudss_ritz_projected_eigensolve_launch_failed";
            return false;
        }
        const std::size_t select_smem = static_cast<std::size_t>(cur_m) * (2u * sizeof(double) + sizeof(int));
        select_shift_invert_ritz<<<1, 256, select_smem, cuda.stream>>>(
            cur_m, columns, shift,
            early_stop.expected_in_window_count,
            early_stop.lower_hz_guarded,
            early_stop.upper_hz_guarded,
            early_stop.angular_frequency_scale,
            inverse_m.get(), coefficients.get(), inverse.get(), selected_z.get());
        if (cudaGetLastError() != cudaSuccess ||
            cublasZgemm(cuda.blas, CUBLAS_OP_N, CUBLAS_OP_N, n, columns, cur_m, one,
                        lift.get(), n, selected_z.get(), cur_m, zero, mode_vectors_ptr, n) !=
                CUBLAS_STATUS_SUCCESS) {
            stage_failure = "cudss_ritz_modal_reconstruction_failed";
            return false;
        }
        if (!launch_residuals_kernel()) {
            stage_failure = "cudss_ritz_residual_execution_failed";
            return false;
        }
        return true;
    };

    const bool can_early_stop = early_stop.enabled && sweeps > 4 &&
        impl.host_converged_flag != nullptr && impl.device_converged_flag != nullptr &&
        std::isfinite(early_stop.residual_tolerance) && early_stop.residual_tolerance > 0.0;
    // For pure_neumann ground-gauge, tighten the on-device early-stop check slightly
    // so the unpinned row-v0 residual is also safely below residual_tolerance.
    const double neumann_safety = pencil->grounded_phi_dof.has_value()
        ? (1.0 / std::max(2.0, std::sqrt(static_cast<double>(phi_dofs))))
        : 0.95;
    const double stop_tolerance = can_early_stop
        ? std::max(1.0e-14, neumann_safety * early_stop.residual_tolerance)
        : 0.0;
    if (impl.host_converged_flag != nullptr) {
        *impl.host_converged_flag = 0;
    }

    measured.memory_sampled =
        sample_device_usage(measured.memory_before_iteration_bytes) && measured.memory_sampled;
    ModalIterationTrace trace(static_cast<std::uint64_t>(n) * sizeof(double2));
    // Pure-CPU 1 ms guard band absorbs sub-ms GPU-to-CLOCK_MONOTONIC timestamp
    // interpolation skew in CUPTI on WSL2 without issuing any CUDA calls.
    std::this_thread::sleep_for(std::chrono::milliseconds(1));
    const auto iteration_start = std::chrono::steady_clock::now();
    auto last_progress = iteration_start;
    int completed_sweeps = sweeps;
    bool converged_early = false;
    bool residuals_evaluated = false;

    if (!use_thick_krylov) {
        for (int sweep = 1; sweep <= sweeps; ++sweep) {
            if (cancelled()) {
                return fail("cudss_ritz_cancelled");
            }
            const bool last = sweep == sweeps;
            const bool check_now = !last && can_early_stop && (sweep % 4 == 0);
            if (!build_rhs.apply()) {
                return fail("cudss_ritz_block_rhs_failed");
            }
            if (!factor->enqueue_device_replay()) {
                return fail("cudss_ritz_device_replay_failed");
            }
            if (!qr->enqueue(factor->solution(), (last || check_now) ? lift.get() : nullptr,
                             (last || check_now) ? one : nullptr)) {
                return fail("cudss_ritz_block_qr_failed");
            }
            if (check_now) {
                const char *stage_failure = nullptr;
                if (!project_single_block(stage_failure)) {
                    return fail(stage_failure);
                }
                evaluate_ritz_convergence<<<1, 1, 0, cuda.stream>>>(
                    columns, projected_status.get(), residuals.get(),
                    early_stop.expected_in_window_count,
                    early_stop.lower_hz_guarded,
                    early_stop.upper_hz_guarded,
                    early_stop.angular_frequency_scale,
                    stop_tolerance,
                    impl.device_converged_flag);
                if (cudaGetLastError() != cudaSuccess) {
                    return fail("cudss_ritz_convergence_check_launch_failed");
                }
            }
            if (sweep % 4 == 0 || last) {
                if (await_modal_batch(cuda.stream, problem) != cudaSuccess) {
                    return fail(cancelled() ? "cudss_ritz_cancelled" : "cudss_ritz_block_sweep_execution_failed");
                }
                const auto now = std::chrono::steady_clock::now();
                if (now - last_progress >= std::chrono::milliseconds(250) || last) {
                    auto progress = poisson_airbox_modal_progress_with_elapsed(
                        problem, std::chrono::duration<double>(now - iteration_start).count());
                    poisson_airbox_modal_emit_progress(
                        progress, "eigensolve_block_iteration", "production_gpu", sweep, columns, 0u, 0u,
                        std::numeric_limits<double>::quiet_NaN());
                    last_progress = now;
                }
                if (check_now) {
                    std::atomic_thread_fence(std::memory_order_acquire);
                    const int flag = *static_cast<const volatile int *>(impl.host_converged_flag);
                    if (flag != 0) {
                        converged_early = true;
                        residuals_evaluated = true;
                        completed_sweeps = sweep;
                        break;
                    }
                }
            }
        }
        if (cancelled()) {
            return fail("cudss_ritz_cancelled");
        }
        if (!residuals_evaluated) {
            const char *stage_failure = nullptr;
            if (!project_single_block(stage_failure)) {
                return fail(stage_failure);
            }
            if (await_modal_batch(cuda.stream, problem) != cudaSuccess) {
                return fail(cancelled() ? "cudss_ritz_cancelled" : "cudss_ritz_residual_execution_failed");
            }
        }
    } else {
        // O-3: Thick-Restart Hermitian H-Inner-Product Shift-Invert Block Krylov.
        // Solves M_T z = theta M_H z where M_H = V^H H V > 0 and M_T = V^H H T V
        // (with H T V = G V + shift * G (T V)) so target modes near `shift` are
        // strictly extreme |theta| = 1 / |omega - shift| eigenvalues — mathematically
        // eliminating indefinite interior ghost modes on stiff thin-film spectra!
        const std::size_t block_bytes = static_cast<std::size_t>(n) * kb * sizeof(double2);
        const auto orthonormalize_krylov_block =
            [&](double2 *src, const double2 *orig_for_tol, double2 *dst, int prev_cols) -> bool {
            if (prev_cols > 0) {
                for (int pass = 0; pass < 2; ++pass) {
                    if (cublasZgemm(cuda.blas, CUBLAS_OP_C, CUBLAS_OP_N, prev_cols, columns, q, one,
                                    lift.get(), n, src, n, zero,
                                    gram_scratch.get(), prev_cols) != CUBLAS_STATUS_SUCCESS ||
                        cublasZgemm(cuda.blas, CUBLAS_OP_N, CUBLAS_OP_N, n, columns, prev_cols, minus_one,
                                    lift.get(), n, gram_scratch.get(), prev_cols, one,
                                    src, n) != CUBLAS_STATUS_SUCCESS) {
                        return false;
                    }
                }
            }
            pre_normalize_krylov_columns<<<columns, 128, 0, cuda.stream>>>(q, n, columns, orig_for_tol, src);
            if (cudaGetLastError() != cudaSuccess) {
                return false;
            }
            // Pass 1 spectral orthonormalization: dst = src * T1
            if (cublasZgemm(cuda.blas, CUBLAS_OP_C, CUBLAS_OP_N, columns, columns, q, one,
                            src, n, src, n, zero, work_g.get(), columns) != CUBLAS_STATUS_SUCCESS ||
                launch_hermitian_gram_orthonormalizer(
                    columns, work_g.get(), work_h.get(), coefficients.get(),
                    gram_scratch.get(), cuda.stream) != cudaSuccess ||
                cublasZgemm(cuda.blas, CUBLAS_OP_N, CUBLAS_OP_N, n, columns, columns, one,
                            src, n, gram_scratch.get(), columns, zero, dst, n) != CUBLAS_STATUS_SUCCESS) {
                return false;
            }
            // Pass 2 re-orthogonalization (DGKS + Spectral-QR2) for 1e-15 accuracy
            if (prev_cols > 0) {
                if (cublasZgemm(cuda.blas, CUBLAS_OP_C, CUBLAS_OP_N, prev_cols, columns, q, one,
                                lift.get(), n, dst, n, zero,
                                gram_scratch.get(), prev_cols) != CUBLAS_STATUS_SUCCESS ||
                    cublasZgemm(cuda.blas, CUBLAS_OP_N, CUBLAS_OP_N, n, columns, prev_cols, minus_one,
                                lift.get(), n, gram_scratch.get(), prev_cols, one,
                                dst, n) != CUBLAS_STATUS_SUCCESS) {
                    return false;
                }
            }
            if (cublasZgemm(cuda.blas, CUBLAS_OP_C, CUBLAS_OP_N, columns, columns, q, one,
                            dst, n, dst, n, zero, work_g.get(), columns) != CUBLAS_STATUS_SUCCESS ||
                launch_hermitian_gram_orthonormalizer(
                    columns, work_g.get(), work_h.get(), coefficients.get(),
                    gram_scratch.get(), cuda.stream) != cudaSuccess ||
                cublasZgemm(cuda.blas, CUBLAS_OP_N, CUBLAS_OP_N, n, columns, columns, one,
                            dst, n, gram_scratch.get(), columns, zero, src, n) != CUBLAS_STATUS_SUCCESS ||
                cudaMemcpyAsync(dst, src, block_bytes, cudaMemcpyDeviceToDevice, cuda.stream) != cudaSuccess ||
                cudaMemcpy2DAsync(basis.get(), q_pitch, dst, n_pitch, q_pitch, columns,
                                  cudaMemcpyDeviceToDevice, cuda.stream) != cudaSuccess) {
                return false;
            }
            return true;
        };

        int active_blocks = 0;
        for (int sweep = 1; sweep <= sweeps; ++sweep) {
            if (cancelled()) {
                return fail("cudss_ritz_cancelled");
            }
            const bool last = sweep == sweeps;
            const char *stage_failure = nullptr;
            if (active_blocks == 0) {
                // Sweep 1: filter initial seed once by T to form V_0 and M_H(0, 0).
                if (!build_rhs.apply()) {
                    return fail("cudss_ritz_block_rhs_failed");
                }
                if (!factor->enqueue_device_replay()) {
                    return fail("cudss_ritz_device_replay_failed");
                }
                if (cudaMemcpyAsync(stiffness_q.get(), factor->solution(), block_bytes,
                                    cudaMemcpyDeviceToDevice, cuda.stream) != cudaSuccess ||
                    !orthonormalize_krylov_block(stiffness_q.get(), nullptr, lift.get(), 0)) {
                    return fail("cudss_ritz_block_qr_failed");
                }
                if (!project_h_block_column(0, stage_failure)) {
                    return fail(stage_failure);
                }
                active_blocks = 1;
                continue;
            }

            // Sweeps >= 2: apply T to V_{prev} (prev = active_blocks - 1) to populate
            // column/row `prev` of M_T = V^H (H T V), then either solve the cycle
            // (and thick-restart) or expand the Krylov basis to V_{active_blocks}.
            const int prev = active_blocks - 1;
            if (!build_rhs.apply() || !apply_gyro.apply()) {
                return fail("cudss_ritz_block_rhs_failed");
            }
            if (!factor->enqueue_device_replay()) {
                return fail("cudss_ritz_device_replay_failed");
            }
            if (!project_mt_block_column(prev, stage_failure)) {
                return fail(stage_failure);
            }

            const bool cycle_end = (active_blocks == krylov_blocks) || last;
            if (cycle_end) {
                if (!solve_krylov_cycle(active_blocks, stage_failure)) {
                    return fail(stage_failure);
                }
                const bool check_now = !last && can_early_stop;
                if (check_now) {
                    evaluate_ritz_convergence<<<1, 1, 0, cuda.stream>>>(
                        columns, projected_status.get(), residuals.get(),
                        early_stop.expected_in_window_count,
                        early_stop.lower_hz_guarded,
                        early_stop.upper_hz_guarded,
                        early_stop.angular_frequency_scale,
                        stop_tolerance,
                        impl.device_converged_flag);
                    if (cudaGetLastError() != cudaSuccess) {
                        return fail("cudss_ritz_convergence_check_launch_failed");
                    }
                }
                if (await_modal_batch(cuda.stream, problem) != cudaSuccess) {
                    return fail(cancelled() ? "cudss_ritz_cancelled" : "cudss_ritz_block_sweep_execution_failed");
                }
                const auto now = std::chrono::steady_clock::now();
                if (now - last_progress >= std::chrono::milliseconds(250) || last) {
                    auto progress = poisson_airbox_modal_progress_with_elapsed(
                        problem, std::chrono::duration<double>(now - iteration_start).count());
                    poisson_airbox_modal_emit_progress(
                        progress, "eigensolve_block_iteration", "production_gpu", sweep, columns, 0u, 0u,
                        std::numeric_limits<double>::quiet_NaN());
                    last_progress = now;
                }
                if (check_now) {
                    std::atomic_thread_fence(std::memory_order_acquire);
                    const int flag = *static_cast<const volatile int *>(impl.host_converged_flag);
                    if (flag != 0) {
                        converged_early = true;
                        residuals_evaluated = true;
                        completed_sweeps = sweep;
                        break;
                    }
                }
                if (last) {
                    residuals_evaluated = true;
                } else {
                    // Thick restart: orthonormalize best `columns` shift-invert Ritz vectors
                    // into `basis`. When at least 2 sweeps remain, reset active_blocks = 0 so
                    // the next sweep forms V_0 = orth(T * basis) directly from cuDSS with fresh
                    // machine-precision Poisson constraint (eliminating any multi-cycle phi drift).
                    if (!orthonormalize_krylov_block(stiffness_q.get(), nullptr, lift.get(), 0)) {
                        return fail("cudss_ritz_block_qr_failed");
                    }
                    if (sweep + 2 <= sweeps) {
                        active_blocks = 0;
                    } else {
                        if (!project_h_block_column(0, stage_failure)) {
                            return fail(stage_failure);
                        }
                        active_blocks = 1;
                    }
                }
            } else {
                // Expand Krylov subspace: orthonormalize W = T V_{prev} against V_{0..prev}
                // into V_{active_blocks} and project M_H(:, active_blocks).
                double2 *const v_target =
                    lift.get() + static_cast<std::size_t>(active_blocks) * static_cast<std::size_t>(n) * kb;
                if (cudaMemcpyAsync(stiffness_q.get(), factor->solution(), block_bytes,
                                    cudaMemcpyDeviceToDevice, cuda.stream) != cudaSuccess ||
                    !orthonormalize_krylov_block(
                        stiffness_q.get(), factor->solution(), v_target, active_blocks * columns)) {
                    return fail("cudss_ritz_block_qr_failed");
                }
                if (!project_h_block_column(active_blocks, stage_failure)) {
                    return fail(stage_failure);
                }
                ++active_blocks;
                if (sweep % 4 == 0) {
                    if (await_modal_batch(cuda.stream, problem) != cudaSuccess) {
                        return fail(cancelled() ? "cudss_ritz_cancelled" : "cudss_ritz_block_sweep_execution_failed");
                    }
                }
            }
        }
        if (cancelled()) {
            return fail("cudss_ritz_cancelled");
        }
    }

    // Pure-CPU 1 ms guard band after await_modal_batch confirmed the stream is
    // idle so CUPTI's interpolated kernel end_ns stays strictly below end_ns.
    std::this_thread::sleep_for(std::chrono::milliseconds(1));
    trace.finish();
    measured.first_export_ns = cuda_trace::host_activity_timestamp_ns();
    if (qr && !qr->complete()) {
        return fail("cudss_ritz_qr_status_failed");
    }
    ProjectedPencilStatus status{};
    if (!projected_status.read(&status, 1)) {
        return fail("cudss_ritz_projected_status_readback_failed");
    }
    switch (status) {
    case ProjectedPencilStatus::converged:
        break;
    case ProjectedPencilStatus::invalid_pencil:
        return fail("cudss_ritz_projected_pencil_invalid");
    case ProjectedPencilStatus::not_positive_definite:
        return fail("cudss_ritz_projected_stiffness_not_positive_definite");
    case ProjectedPencilStatus::iteration_limit:
        return fail("cudss_ritz_projected_eigensolve_iteration_limit");
    default:
        return fail("cudss_ritz_projected_eigensolve_status_unknown");
    }
    AugmentedRitzBlock result;
    result.negative_shift_inertia = factor->negative_inertia();
    result.native_trace = trace.report();
    result.completed_sweeps = completed_sweeps;
    result.converged_early = converged_early;
    result.candidates.resize(kb);
    result.vectors.resize(static_cast<std::size_t>(n) * kb);
    if (!residuals.read(result.candidates.data(), kb) ||
        cudaMemcpy(result.vectors.data(), mode_vectors_ptr,
                   static_cast<std::size_t>(n) * kb * sizeof(double2), cudaMemcpyDeviceToHost) != cudaSuccess) {
        return fail("cudss_ritz_terminal_readback_failed");
    }
    measured.last_export_ns = cuda_trace::host_activity_timestamp_ns();
    // QR status + fallback flag (when QR used), projection status, modal residuals, and vector block.
    measured.vector_export_count = qr ? 5 : 3;
    measured.vector_export_bytes =
        (qr ? (2u * static_cast<std::uint64_t>(qr->submitted_steps()) + 1u) * sizeof(int) : 0u) +
        sizeof(status) + kb * sizeof(AugmentedRitzCandidate) + static_cast<std::size_t>(n) * kb * sizeof(double2);
    bool closed = true;
    if (qr) {
        closed = qr->close() && closed;
    }
    const auto close = [&](auto &...objects) {
        ((closed = objects.close() && closed), ...);
    };
    close(build_rhs, apply_shifted, add_shift_back, apply_gyro,
          shifted_matrix, diagonal, inverse, inverse_m, projected_status, residuals,
          basis, lift, stiffness_q, gyro_q, constants, projected_g, projected_h,
          work_g, work_h, coefficients, packed_g, packed_h, gram_scratch, selected_z);
    if (owned_session) {
        closed = owned_session->close() && closed;
    }
    if (!closed) {
        return fail("cudss_ritz_resource_release_failed");
    }
    measured.checked_release = true;
    measured.memory_sampled =
        sample_device_usage(measured.memory_after_release_bytes) && measured.memory_sampled;
    result.measurements = measured;
    for (std::size_t column = 0; column < kb; ++column) {
        for (int row = 0; row < n; ++row) {
            result.vectors[column * n + row] *= pencil->equilibration[row];
        }
    }
    if (floquet_blocks == nullptr && pencil->grounded_phi_dof.has_value()) {
        apply_pure_neumann_mean_gauge_and_certify_residuals(
            problem, operator_scale, mass_scale, result.candidates, result.vectors);
    }
    return result;
}

std::optional<AugmentedRitzBlock> solve_open_airbox_augmented_ritz(
    const PoissonAirboxEigenBlockProblem &problem, double operator_scale,
    double mass_scale, double shift, double mu0, int columns, const char **failure)
{
    const AugmentedRitzEarlyStop early_stop{
        /*enabled=*/problem.max_outer_iterations > 4,
        /*expected_in_window_count=*/0,
        /*lower_hz_guarded=*/0.0,
        /*upper_hz_guarded=*/0.0,
        /*angular_frequency_scale=*/0.0,
        /*residual_tolerance=*/problem.residual_tolerance,
    };
    return solve_augmented_ritz_impl(
        nullptr, problem, nullptr, /*allow_periodic_robin=*/false,
        operator_scale, mass_scale, shift, mu0, columns, early_stop, failure);
}

std::optional<AugmentedRitzBlock> solve_floquet_airbox_augmented_ritz(
    const PoissonAirboxEigenBlockProblem &controls,
    const FloquetAirboxAugmentedPencilView &blocks,
    double operator_scale,
    double mass_scale,
    double shift,
    double mu0,
    int columns,
    const char **failure)
{
    const AugmentedRitzEarlyStop early_stop{
        /*enabled=*/controls.max_outer_iterations > 4,
        /*expected_in_window_count=*/0,
        /*lower_hz_guarded=*/0.0,
        /*upper_hz_guarded=*/0.0,
        /*angular_frequency_scale=*/0.0,
        /*residual_tolerance=*/controls.residual_tolerance,
    };
    return solve_augmented_ritz_impl(
        nullptr, controls, &blocks, /*allow_periodic_robin=*/false,
        operator_scale, mass_scale, shift, mu0, columns, early_stop, failure);
}

std::optional<AugmentedRitzBlock> solve_k0_airbox_augmented_ritz_with_session(
    AugmentedModalGpuSession &session,
    const PoissonAirboxEigenBlockProblem &problem,
    double operator_scale,
    double mass_scale,
    double shift,
    double mu0,
    int columns,
    const AugmentedRitzEarlyStop &early_stop,
    const char **failure,
    bool allow_periodic_robin)
{
    return solve_augmented_ritz_impl(
        &session, problem, nullptr, allow_periodic_robin,
        operator_scale, mass_scale, shift, mu0, columns, early_stop, failure);
}

std::optional<AugmentedRitzBlock> solve_floquet_airbox_augmented_ritz_with_session(
    AugmentedModalGpuSession &session,
    const PoissonAirboxEigenBlockProblem &controls,
    const FloquetAirboxAugmentedPencilView &blocks,
    double operator_scale,
    double mass_scale,
    double shift,
    double mu0,
    int columns,
    const AugmentedRitzEarlyStop &early_stop,
    const char **failure)
{
    return solve_augmented_ritz_impl(
        &session, controls, &blocks, /*allow_periodic_robin=*/false,
        operator_scale, mass_scale, shift, mu0, columns, early_stop, failure);
}

} // namespace fullmag::fem::frequency_domain::gpu
