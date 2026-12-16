/*
 * Dense generalized eigensolver runtime source contract.
 *
 * This source owns descriptor validation, unavailable-path reason strings, and
 * optional CUDA/cuSolverDN dispatch for dense generalized FEM eigenproblems.
 * It does not own exported C ABI entrypoint plumbing, backend handles, Context
 * construction, MFEM lifecycle, interaction physics, or time integration.
 */

#include "cpu/mfem/runtime/eigen_dense.hpp"

#include <cstdio>
#include <cstdlib>
#include <memory>
#include <mutex>
#include <unordered_map>
#include <utility>
#include <vector>

#if FULLMAG_HAS_CUDA_RUNTIME && FULLMAG_HAS_CUSOLVER
#include <cuda_runtime.h>
#include <cusolverDn.h>
#endif

namespace fullmag::fem {

namespace {

void eigen_dense_set_reason(fullmag_fem_eigen_dense_desc *desc, const char *msg) {
    if (desc != nullptr && desc->out_reason != nullptr && desc->reason_len > 0) {
        std::snprintf(desc->out_reason, static_cast<size_t>(desc->reason_len), "%s", msg);
    }
}

} // namespace

#if FULLMAG_HAS_CUDA_RUNTIME && FULLMAG_HAS_CUSOLVER

namespace {

struct CachedCusolverDeviceSlot {
    std::mutex use_mutex;
    cusolverDnHandle_t handle = nullptr;
    bool torn_down = false;
};

struct CachedCusolverRegistry {
    std::mutex map_mutex;
    bool torn_down = false;
    std::unordered_map<int, std::shared_ptr<CachedCusolverDeviceSlot>> slots;
};

CachedCusolverRegistry &cached_cusolver_registry() {
    // The host can drain this registry before CUDA driver teardown.
    static auto *registry = new CachedCusolverRegistry();
    return *registry;
}

void teardown_cached_cusolver_handles() noexcept {
    auto &registry = cached_cusolver_registry();
    std::vector<std::pair<int, std::shared_ptr<CachedCusolverDeviceSlot>>> drained;
    {
        std::lock_guard<std::mutex> map_lock(registry.map_mutex);
        registry.torn_down = true;
        drained.reserve(registry.slots.size());
        for (auto &entry : registry.slots) {
            drained.emplace_back(entry.first, std::move(entry.second));
        }
        registry.slots.clear();
    }
    // CPU-only runs and the atexit fallback must not initialize a CUDA context.
    if (drained.empty()) {
        return;
    }
    int previous_device = -1;
    const bool had_device = cudaGetDevice(&previous_device) == cudaSuccess;
    for (auto &entry : drained) {
        if (!entry.second) {
            continue;
        }
        std::lock_guard<std::mutex> slot_lock(entry.second->use_mutex);
        entry.second->torn_down = true;
        if (entry.second->handle != nullptr) {
            if (cudaSetDevice(entry.first) == cudaSuccess) {
                (void)cusolverDnDestroy(entry.second->handle);
            }
            entry.second->handle = nullptr;
        }
    }
    if (had_device && previous_device >= 0) {
        (void)cudaSetDevice(previous_device);
    }
}

class CusolverDnHandleLease {
public:
    CusolverDnHandleLease() = default;
    CusolverDnHandleLease(const CusolverDnHandleLease &) = delete;
    CusolverDnHandleLease &operator=(const CusolverDnHandleLease &) = delete;

    ~CusolverDnHandleLease() {
        if (owned_transient_ && handle_ != nullptr) {
            (void)cusolverDnDestroy(handle_);
        }
        if (slot_lock_.owns_lock()) {
            slot_lock_.unlock();
        }
    }

    cusolverStatus_t acquire(int device) {
        static std::once_flag register_atexit_once;
        std::call_once(register_atexit_once, [] {
            (void)std::atexit(teardown_cached_cusolver_handles);
        });
        auto &registry = cached_cusolver_registry();
        std::shared_ptr<CachedCusolverDeviceSlot> slot;
        {
            std::lock_guard<std::mutex> map_lock(registry.map_mutex);
            if (!registry.torn_down) {
                auto &entry = registry.slots[device];
                if (!entry) {
                    entry = std::make_shared<CachedCusolverDeviceSlot>();
                }
                slot = entry;
            }
        }
        if (slot) {
            slot_ = std::move(slot);
            slot_lock_ = std::unique_lock<std::mutex>(slot_->use_mutex);
            if (!slot_->torn_down) {
                if (slot_->handle == nullptr) {
                    const cusolverStatus_t status = cusolverDnCreate(&slot_->handle);
                    if (status != CUSOLVER_STATUS_SUCCESS) {
                        slot_lock_.unlock();
                        slot_.reset();
                        return status;
                    }
                }
                handle_ = slot_->handle;
                return CUSOLVER_STATUS_SUCCESS;
            }
            slot_lock_.unlock();
            slot_.reset();
        }
        const cusolverStatus_t status = cusolverDnCreate(&handle_);
        if (status == CUSOLVER_STATUS_SUCCESS) {
            owned_transient_ = true;
        }
        return status;
    }

    cusolverDnHandle_t get() const noexcept { return handle_; }

private:
    // Keep slot_ declared before slot_lock_ so the lock is released before slot_ is destroyed.
    std::shared_ptr<CachedCusolverDeviceSlot> slot_;
    std::unique_lock<std::mutex> slot_lock_;
    cusolverDnHandle_t handle_ = nullptr;
    bool owned_transient_ = false;
};

template <typename T>
struct CudaDeviceBuffer {
    T *ptr = nullptr;
    ~CudaDeviceBuffer() {
        if (ptr != nullptr) {
            (void)cudaFree(ptr);
        }
    }
    cudaError_t allocate_bytes(size_t bytes) {
        return cudaMalloc(reinterpret_cast<void **>(&ptr), bytes);
    }
};

} // namespace

int solve_dense_generalized_eigenproblem(fullmag_fem_eigen_dense_desc *desc) {
    if (desc == nullptr) {
        return FULLMAG_FEM_ERR_INVALID;
    }
    const uint32_t n = desc->n;
    const uint32_t ne = desc->n_eigenvalues;
    if (n == 0 || ne == 0 || ne > n) {
        eigen_dense_set_reason(desc, "fullmag_fem_eigen_dense: invalid dimensions (n=0 or n_eigenvalues>n)");
        return FULLMAG_FEM_ERR_INVALID;
    }
    if (desc->k_lower_col_major == nullptr || desc->m_lower_col_major == nullptr ||
        desc->out_eigenvalues == nullptr || desc->out_eigenvectors == nullptr) {
        eigen_dense_set_reason(desc, "fullmag_fem_eigen_dense: null pointer in descriptor");
        return FULLMAG_FEM_ERR_INVALID;
    }

    int device = 0;
    if (cudaGetDevice(&device) != cudaSuccess) {
        eigen_dense_set_reason(desc, "fullmag_fem_eigen_dense: cusolverDnCreate failed");
        return FULLMAG_FEM_ERR_INTERNAL;
    }

    CusolverDnHandleLease solver_lease;
    cusolverStatus_t status = solver_lease.acquire(device);
    if (status != CUSOLVER_STATUS_SUCCESS) {
        eigen_dense_set_reason(desc, "fullmag_fem_eigen_dense: cusolverDnCreate failed");
        return FULLMAG_FEM_ERR_INTERNAL;
    }
    cusolverDnHandle_t solver_handle = solver_lease.get();

    // cusolverDnDsygvd operates on full column-major matrices, using the lower triangle.
    const size_t mat_bytes = static_cast<size_t>(n) * static_cast<size_t>(n) * sizeof(double);
    CudaDeviceBuffer<double> d_K;
    CudaDeviceBuffer<double> d_M;
    CudaDeviceBuffer<double> d_W;
    cudaError_t cerr = d_K.allocate_bytes(mat_bytes);
    if (cerr != cudaSuccess) {
        eigen_dense_set_reason(desc, "fullmag_fem_eigen_dense: cudaMalloc K failed");
        return FULLMAG_FEM_ERR_INTERNAL;
    }
    cerr = d_M.allocate_bytes(mat_bytes);
    if (cerr != cudaSuccess) {
        eigen_dense_set_reason(desc, "fullmag_fem_eigen_dense: cudaMalloc M failed");
        return FULLMAG_FEM_ERR_INTERNAL;
    }
    cerr = d_W.allocate_bytes(static_cast<size_t>(n) * sizeof(double));
    if (cerr != cudaSuccess) {
        eigen_dense_set_reason(desc, "fullmag_fem_eigen_dense: cudaMalloc W failed");
        return FULLMAG_FEM_ERR_INTERNAL;
    }

    cerr = cudaMemcpy(d_K.ptr, desc->k_lower_col_major, mat_bytes, cudaMemcpyHostToDevice);
    if (cerr != cudaSuccess) {
        eigen_dense_set_reason(desc, "fullmag_fem_eigen_dense: cudaMemcpy K host->device failed");
        return FULLMAG_FEM_ERR_INTERNAL;
    }
    cerr = cudaMemcpy(d_M.ptr, desc->m_lower_col_major, mat_bytes, cudaMemcpyHostToDevice);
    if (cerr != cudaSuccess) {
        eigen_dense_set_reason(desc, "fullmag_fem_eigen_dense: cudaMemcpy M host->device failed");
        return FULLMAG_FEM_ERR_INTERNAL;
    }

    int lwork = 0;
    status = cusolverDnDsygvd_bufferSize(
        solver_handle,
        CUSOLVER_EIG_TYPE_1,
        CUSOLVER_EIG_MODE_VECTOR,
        CUBLAS_FILL_MODE_LOWER,
        static_cast<int>(n),
        d_K.ptr,
        static_cast<int>(n),
        d_M.ptr,
        static_cast<int>(n),
        d_W.ptr,
        &lwork);
    if (status != CUSOLVER_STATUS_SUCCESS) {
        eigen_dense_set_reason(desc, "fullmag_fem_eigen_dense: cusolverDnDsygvd_bufferSize failed");
        return FULLMAG_FEM_ERR_INTERNAL;
    }

    CudaDeviceBuffer<double> d_work;
    cerr = d_work.allocate_bytes(static_cast<size_t>(lwork) * sizeof(double));
    if (cerr != cudaSuccess) {
        eigen_dense_set_reason(desc, "fullmag_fem_eigen_dense: cudaMalloc work failed");
        return FULLMAG_FEM_ERR_INTERNAL;
    }

    CudaDeviceBuffer<int> d_info;
    cerr = d_info.allocate_bytes(sizeof(int));
    if (cerr != cudaSuccess) {
        eigen_dense_set_reason(desc, "fullmag_fem_eigen_dense: cudaMalloc info failed");
        return FULLMAG_FEM_ERR_INTERNAL;
    }

    status = cusolverDnDsygvd(
        solver_handle,
        CUSOLVER_EIG_TYPE_1,
        CUSOLVER_EIG_MODE_VECTOR,
        CUBLAS_FILL_MODE_LOWER,
        static_cast<int>(n),
        d_K.ptr,
        static_cast<int>(n),
        d_M.ptr,
        static_cast<int>(n),
        d_W.ptr,
        d_work.ptr,
        lwork,
        d_info.ptr);

    int h_info = 0;
    cudaMemcpy(&h_info, d_info.ptr, sizeof(int), cudaMemcpyDeviceToHost);

    if (status != CUSOLVER_STATUS_SUCCESS || h_info != 0) {
        char buf[128];
        std::snprintf(
            buf,
            sizeof(buf),
            "fullmag_fem_eigen_dense: cusolverDnDsygvd failed (status=%d, info=%d)",
            static_cast<int>(status),
            h_info);
        eigen_dense_set_reason(desc, buf);
        return FULLMAG_FEM_ERR_INTERNAL;
    }

    cerr = cudaMemcpy(
        desc->out_eigenvalues,
        d_W.ptr,
        static_cast<size_t>(ne) * sizeof(double),
        cudaMemcpyDeviceToHost);
    if (cerr != cudaSuccess) {
        eigen_dense_set_reason(desc, "fullmag_fem_eigen_dense: cudaMemcpy eigenvalues device->host failed");
        return FULLMAG_FEM_ERR_INTERNAL;
    }

    cerr = cudaMemcpy(
        desc->out_eigenvectors,
        d_K.ptr,
        static_cast<size_t>(n) * static_cast<size_t>(ne) * sizeof(double),
        cudaMemcpyDeviceToHost);
    if (cerr != cudaSuccess) {
        eigen_dense_set_reason(desc, "fullmag_fem_eigen_dense: cudaMemcpy eigenvectors device->host failed");
        return FULLMAG_FEM_ERR_INTERNAL;
    }

    if (desc->out_reason != nullptr && desc->reason_len > 0) {
        std::snprintf(
            desc->out_reason,
            static_cast<size_t>(desc->reason_len),
            "fullmag_fem_eigen_dense: solved %ux%u in cuSolverDN (Dsygvd)",
            n,
            n);
    }
    return FULLMAG_FEM_OK;
}

#else

int solve_dense_generalized_eigenproblem(fullmag_fem_eigen_dense_desc *desc) {
    static const char *kMsg =
        "fullmag_fem_eigen_dense: GPU dense eigensolver unavailable - "
        "rebuild with CUDA runtime and cuSolver support "
        "(FULLMAG_HAS_CUDA_RUNTIME + FULLMAG_HAS_CUSOLVER)";
    eigen_dense_set_reason(desc, kMsg);
    return FULLMAG_FEM_ERR_UNAVAILABLE;
}

#endif

void finalize_dense_eigen_runtime() noexcept {
#if FULLMAG_HAS_CUDA_RUNTIME && FULLMAG_HAS_CUSOLVER
    teardown_cached_cusolver_handles();
#endif
}

} // namespace fullmag::fem
