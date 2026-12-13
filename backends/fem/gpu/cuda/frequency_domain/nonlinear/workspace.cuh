#pragma once

#include "fullmag_fem_nonlinear_gpu.h"

#include <cublas_v2.h>
#include <cuda_runtime.h>
#include <cusolverDn.h>

#include <algorithm>
#include <chrono>
#include <cstddef>
#include <cstdint>
#include <cstring>
#include <limits>
#include <stdexcept>
#include <string>
#include <utility>

namespace fullmag::fem::nonlinear::gpu {

static_assert(sizeof(fullmag_fem_nonlinear_gpu_receipt_v1) == 128);
static_assert(offsetof(fullmag_fem_nonlinear_gpu_receipt_v1, kernel_count) == 40);

inline void check_cuda(cudaError_t status, const char *operation) {
    if (status != cudaSuccess) {
        throw std::runtime_error(std::string(operation) + ": " + cudaGetErrorString(status));
    }
}

inline void check_blas(cublasStatus_t status, const char *operation) {
    if (status != CUBLAS_STATUS_SUCCESS) {
        throw std::runtime_error(std::string(operation) + ": cuBLAS status " +
                                 std::to_string(static_cast<int>(status)));
    }
}

inline void check_solver(cusolverStatus_t status, const char *operation) {
    if (status != CUSOLVER_STATUS_SUCCESS) {
        throw std::runtime_error(std::string(operation) + ": cuSOLVER status " +
                                 std::to_string(static_cast<int>(status)));
    }
}

inline std::size_t checked_product(std::size_t a, std::size_t b) {
    if (a != 0 && b > std::numeric_limits<std::size_t>::max() / a) {
        throw std::overflow_error("FEM nonlinear CUDA workspace size overflow");
    }
    return a * b;
}

// Count simultaneously live device arrays before constructing a dense
// discretisation. Library workspaces are checked after their size query.
// cudaMalloc remains authoritative if another process uses memory meanwhile.
struct StorageEstimate {
    std::size_t bytes = 0;

    template <class T>
    void add(std::size_t count) {
        const auto extra = checked_product(sizeof(T), count);
        if (extra > std::numeric_limits<std::size_t>::max() - bytes) {
            throw std::overflow_error("nonlinear FEM GPU byte estimate overflow");
        }
        bytes += extra;
    }

    void require_available(const char *operation) const {
        std::size_t available = 0, total = 0;
        check_cuda(cudaMemGetInfo(&available, &total), "query nonlinear FEM GPU memory");
        if (bytes > available) {
            throw std::length_error(std::string(operation) + " needs at least " +
                std::to_string(bytes) + " device bytes, " + std::to_string(available) +
                " available; reduce the active mesh or harmonic order");
        }
    }
};

#if defined(__CUDACC__)
__device__ inline void mark_kernel(unsigned long long *counter) {
    if (blockIdx.x == 0 && blockIdx.y == 0 && blockIdx.z == 0 &&
        threadIdx.x == 0 && threadIdx.y == 0 && threadIdx.z == 0) {
        atomicAdd(counter, 1ULL);
    }
}
#endif

struct Interrupted final : std::runtime_error {
    Interrupted() : std::runtime_error("nonlinear FEM GPU execution interrupted") {}
};

// One call owns its stream, handles, live-byte ledger and device-side progress.
// External libraries have their own internal allocations and kernel launches.
struct Workspace final {
    using Clock = std::chrono::steady_clock;
    using Receipt = fullmag_fem_nonlinear_gpu_receipt_v1;

    explicit Workspace(int ordinal) {
        try {
            int current = -1;
            check_cuda(cudaGetDevice(&current), "nonlinear GPU selection");
            if (ordinal < 0 || current != ordinal) {
                throw std::runtime_error("nonlinear FEM GPU differs from the active MFEM device");
            }
            cudaDeviceProp properties{};
            check_cuda(cudaGetDeviceProperties(&properties, ordinal), "nonlinear GPU identity");
            stats_.abi_version = FULLMAG_FEM_NONLINEAR_GPU_RECEIPT_ABI_V1;
            stats_.struct_size = sizeof(Receipt);
            stats_.device_ordinal = ordinal;
            stats_.precision = FULLMAG_FEM_PRECISION_DOUBLE;
            stats_.compute_major = properties.major;
            stats_.compute_minor = properties.minor;
            std::memcpy(stats_.device_uuid, properties.uuid.bytes, sizeof(stats_.device_uuid));
            check_cuda(cudaStreamCreateWithFlags(&stream_, cudaStreamNonBlocking),
                       "create nonlinear GPU stream");
            check_blas(cublasCreate(&blas_), "create nonlinear cuBLAS handle");
            check_blas(cublasSetStream(blas_, stream_), "bind nonlinear cuBLAS stream");
            check_solver(cusolverDnCreate(&solver_), "create nonlinear cuSOLVER handle");
            check_solver(cusolverDnSetStream(solver_, stream_), "bind nonlinear cuSOLVER stream");
            check_cuda(cudaMalloc(&counter_, sizeof(*counter_)), "allocate kernel counter");
            allocate(sizeof(*counter_));
            check_cuda(cudaMemsetAsync(counter_, 0, sizeof(*counter_), stream_),
                       "initialize kernel counter");
            synchronize();
            stats_.preparation_seconds = elapsed(start_);
        } catch (...) {
            release();
            throw;
        }
    }

    Workspace(const Workspace &) = delete;
    Workspace &operator=(const Workspace &) = delete;
    ~Workspace() { release(); }

    static double elapsed(Clock::time_point from) {
        return std::chrono::duration<double>(Clock::now() - from).count();
    }

    cudaStream_t stream() const noexcept { return stream_; }
    cublasHandle_t blas() const noexcept { return blas_; }
    cusolverDnHandle_t solver() const noexcept { return solver_; }
    unsigned long long *counter() const noexcept { return counter_; }
    Receipt &stats() noexcept { return stats_; }
    const Receipt &stats() const noexcept { return stats_; }

    void set_interrupt(bool (*poll)(void *) noexcept, void *owner) noexcept {
        poll_ = poll;
        interrupt_owner_ = owner;
    }
    void check_interrupt() const {
        if (poll_ && poll_(interrupt_owner_)) throw Interrupted{};
    }

    void launched(const char *name) {
        check_cuda(cudaGetLastError(), name);
        ++expected_;
    }
    void synchronize() {
        check_cuda(sticky_, "nonlinear GPU asynchronous operation");
        check_cuda(cudaStreamSynchronize(stream_), "synchronize nonlinear GPU stream");
    }
    void synchronize_noexcept() noexcept {
        if (sticky_ == cudaSuccess) {
            sticky_ = cudaStreamSynchronize(stream_);
        }
    }
    void allocate(std::size_t bytes) {
        active_ += bytes;
        stats_.peak_workspace_bytes = std::max(stats_.peak_workspace_bytes, active_);
    }
    void free(std::size_t bytes) noexcept { active_ -= bytes; }

    Receipt finish() {
        int current = -1;
        check_cuda(cudaGetDevice(&current), "confirm nonlinear GPU selection");
        if (current != stats_.device_ordinal) {
            throw std::runtime_error("nonlinear FEM GPU device changed during solve");
        }
        check_cuda(cudaMemcpyAsync(&stats_.kernel_count, counter_, sizeof(*counter_),
                                   cudaMemcpyDeviceToHost, stream_), "read nonlinear kernel counter");
        synchronize();
        stats_.d2h_bytes += sizeof(*counter_);
        if (!expected_ || stats_.kernel_count != expected_ || stats_.fallback_count) {
            throw std::runtime_error("nonlinear GPU kernel execution could not be verified");
        }
        stats_.total_seconds = elapsed(start_);
        return stats_;
    }

private:
    void release() noexcept {
        if (counter_) cudaFree(counter_);
        if (solver_) cusolverDnDestroy(solver_);
        if (blas_) cublasDestroy(blas_);
        if (stream_) cudaStreamDestroy(stream_);
    }

    const Clock::time_point start_ = Clock::now();
    cudaStream_t stream_ = nullptr;
    cublasHandle_t blas_ = nullptr;
    cusolverDnHandle_t solver_ = nullptr;
    unsigned long long *counter_ = nullptr;
    cudaError_t sticky_ = cudaSuccess;
    std::uint64_t active_ = 0;
    std::uint64_t expected_ = 0;
    Receipt stats_{};
    void *interrupt_owner_ = nullptr;
    bool (*poll_)(void *) noexcept = nullptr;
};

class ScopedTimer final {
public:
    ScopedTimer(Workspace &workspace, double &seconds) : ws_(workspace), seconds_(seconds) {
        ws_.synchronize();
        start_ = Workspace::Clock::now();
    }
    ScopedTimer(const ScopedTimer &) = delete;
    ScopedTimer &operator=(const ScopedTimer &) = delete;
    ~ScopedTimer() {
        ws_.synchronize_noexcept();
        seconds_ += Workspace::elapsed(start_);
    }

private:
    Workspace &ws_;
    double &seconds_;
    Workspace::Clock::time_point start_;
};

template <typename T>
class Buffer final {
public:
    Buffer() = default;
    Buffer(Workspace &workspace, std::size_t count) : ws_(&workspace), size_(count) {
        if (size_) {
            const auto bytes = checked_product(sizeof(T), size_);
            check_cuda(cudaMalloc(&data_, bytes), "allocate nonlinear GPU buffer");
            ws_->allocate(bytes);
        }
    }
    Buffer(const Buffer &) = delete;
    Buffer &operator=(const Buffer &) = delete;
    Buffer(Buffer &&other) noexcept { swap(other); }
    Buffer &operator=(Buffer &&other) noexcept {
        Buffer owned(std::move(other));
        swap(owned);
        return *this;
    }
    ~Buffer() {
        if (data_) {
            cudaFree(data_);
            ws_->free(size_ * sizeof(T));
        }
    }

    T *data() noexcept { return data_; }
    const T *data() const noexcept { return data_; }
    std::size_t size() const noexcept { return size_; }

    void zero() {
        if (size_) {
            check_cuda(cudaMemsetAsync(data_, 0, size_ * sizeof(T), ws_->stream()),
                       "zero nonlinear GPU buffer");
        }
    }
    void upload(const T *host, std::size_t count) {
        if (!count) return;
        validate(host, count);
        check_cuda(cudaMemcpyAsync(data_, host, count * sizeof(T), cudaMemcpyHostToDevice,
                                   ws_->stream()), "upload nonlinear GPU buffer");
        ws_->synchronize();
        ws_->stats().h2d_bytes += count * sizeof(T);
    }
    void download(T *host, std::size_t count) const {
        if (!count) return;
        validate(host, count);
        check_cuda(cudaMemcpyAsync(host, data_, count * sizeof(T), cudaMemcpyDeviceToHost,
                                   ws_->stream()), "download nonlinear GPU buffer");
        ws_->synchronize();
        ws_->stats().d2h_bytes += count * sizeof(T);
    }
    void copy_from(const T *device, std::size_t count) {
        if (!count) return;
        validate(device, count);
        check_cuda(cudaMemcpyAsync(data_, device, count * sizeof(T), cudaMemcpyDeviceToDevice,
                                   ws_->stream()), "copy nonlinear GPU buffer");
    }
    void swap(Buffer &other) noexcept {
        std::swap(data_, other.data_);
        std::swap(ws_, other.ws_);
        std::swap(size_, other.size_);
    }

private:
    void validate(const T *source, std::size_t count) const {
        if (count > size_ || !source) {
            throw std::out_of_range("invalid nonlinear GPU transfer extent");
        }
    }

    T *data_ = nullptr;
    Workspace *ws_ = nullptr;
    std::size_t size_ = 0;
};

} // namespace fullmag::fem::nonlinear::gpu
