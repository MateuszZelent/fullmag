/*
 * FEM GPU cuDSS direct & Frozen-Factor PCG elastic solver implementation.
 *
 * Implements:
 *   - UnionLowerCsrDevice + UnionFullCsrDevice GPU storage
 *   - VRAM preflight (C_3D = 25 heuristic + CUDSS_DATA_MEMORY_ESTIMATES[0..1],
 *     fail-closed for forced direct, clean fallback flag for auto)
 *   - Custom cudssDeviceMemHandler_t workspace pool (Factorization / WarmSolve / ReusedSolve)
 *   - CudssElasticDeviceGraph (rewrites <= 64 B cuDSS control H2D copies into D2D copies)
 *   - Sync-free Frozen-Factor PCG on CUBLAS_POINTER_MODE_DEVICE with ONLY explicit
 *     Euclidean residual acceptance ||b - K_tilde * x_k||_2 <= rel_tol * ||b||_2 + abs_tol
 *     and automatic refactorization (dt_refactor_count++) on budget exhaustion.
 */

#include "gpu/cuda/mechanics/cudss_elastic_solver.hpp"

#include "gpu/cuda/transfer/transfer_audit.hpp"

#include <algorithm>
#include <array>
#include <cmath>
#include <cstdint>
#include <cstring>
#include <sstream>
#include <string>
#include <vector>

namespace fullmag::fem {

void UnionLowerCsrDevice::release() noexcept
{
#if FULLMAG_HAS_CUDA_RUNTIME
    if (d_offsets != nullptr) { cudaFree(d_offsets); d_offsets = nullptr; }
    if (d_columns != nullptr) { cudaFree(d_columns); d_columns = nullptr; }
    if (d_M_val != nullptr) { cudaFree(d_M_val); d_M_val = nullptr; }
    if (d_D_val != nullptr) { cudaFree(d_D_val); d_D_val = nullptr; }
    if (d_K_val != nullptr) { cudaFree(d_K_val); d_K_val = nullptr; }
    if (d_Krot_val != nullptr) { cudaFree(d_Krot_val); d_Krot_val = nullptr; }
    if (d_Ktilde_val != nullptr) { cudaFree(d_Ktilde_val); d_Ktilde_val = nullptr; }
#endif
    n_dofs = 0;
    nnz = 0;
}

void UnionFullCsrDevice::release() noexcept
{
#if FULLMAG_HAS_CUDA_RUNTIME
    if (d_offsets != nullptr) { cudaFree(d_offsets); d_offsets = nullptr; }
    if (d_columns != nullptr) { cudaFree(d_columns); d_columns = nullptr; }
    if (d_M_val != nullptr) { cudaFree(d_M_val); d_M_val = nullptr; }
    if (d_D_val != nullptr) { cudaFree(d_D_val); d_D_val = nullptr; }
    if (d_K_val != nullptr) { cudaFree(d_K_val); d_K_val = nullptr; }
    if (d_Krot_val != nullptr) { cudaFree(d_Krot_val); d_Krot_val = nullptr; }
    if (d_Ktilde_val != nullptr) { cudaFree(d_Ktilde_val); d_Ktilde_val = nullptr; }
#endif
    n_dofs = 0;
    nnz = 0;
}

#if FULLMAG_HAS_CUDA_RUNTIME

namespace {

bool check_cuda(cudaError_t rc, const char *what, std::string &error)
{
    if (rc == cudaSuccess) {
        return true;
    }
    error = std::string("GpuElasticCudssSolver ") + what + " failed: " + cudaGetErrorString(rc);
    return false;
}

bool check_cudss(cudssStatus_t rc, const char *what, std::string &error)
{
    if (rc == CUDSS_STATUS_SUCCESS) {
        return true;
    }
    error = std::string("GpuElasticCudssSolver cuDSS ") + what +
            " failed with status " + std::to_string(static_cast<int>(rc));
    return false;
}

bool check_cublas(cublasStatus_t rc, const char *what, std::string &error)
{
    if (rc == CUBLAS_STATUS_SUCCESS) {
        return true;
    }
    error = std::string("GpuElasticCudssSolver cuBLAS ") + what +
            " failed with status " + std::to_string(static_cast<int>(rc));
    return false;
}

bool check_cusparse(cusparseStatus_t rc, const char *what, std::string &error)
{
    if (rc == CUSPARSE_STATUS_SUCCESS) {
        return true;
    }
    error = std::string("GpuElasticCudssSolver cuSPARSE ") + what +
            " failed with status " + std::to_string(static_cast<int>(rc));
    return false;
}

bool local_device_pointer(const void *addr, int device)
{
    cudaPointerAttributes attr{};
    return addr != nullptr &&
           cudaPointerGetAttributes(&attr, addr) == cudaSuccess &&
           attr.type == cudaMemoryTypeDevice &&
           attr.device == device;
}

bool host_pointer(const void *addr)
{
    cudaPointerAttributes attr{};
    return addr != nullptr &&
           cudaPointerGetAttributes(&attr, addr) == cudaSuccess &&
           (attr.type == cudaMemoryTypeHost || attr.type == cudaMemoryTypeUnregistered);
}

bool disjoint_ranges(const void *a_ptr, size_t a_bytes, const void *b_ptr, size_t b_bytes)
{
    const auto a = reinterpret_cast<uintptr_t>(a_ptr);
    const auto b = reinterpret_cast<uintptr_t>(b_ptr);
    return a <= b ? a_bytes <= b - a : b_bytes <= a - b;
}

struct GraphControlCopy {
    cudaGraphNode_t original_node = nullptr;
    void *destination = nullptr;
    size_t bytes = 0;
    size_t offset = 0;
};

constexpr size_t kMaxControlBytes = 64u;

bool inspect_graph_control_copies(
    cudaGraph_t graph,
    int device,
    const double *d_rhs,
    const double *d_sol,
    size_t vec_bytes,
    std::vector<GraphControlCopy> &copies,
    size_t &total_bytes)
{
    size_t count = 0;
    if (cudaGraphGetNodes(graph, nullptr, &count) != cudaSuccess || count == 0) {
        return false;
    }
    std::vector<cudaGraphNode_t> nodes(count);
    if (cudaGraphGetNodes(graph, nodes.data(), &count) != cudaSuccess || count != nodes.size()) {
        return false;
    }
    bool has_kernel = false;
    for (cudaGraphNode_t node : nodes) {
        cudaGraphNodeType type{};
        if (cudaGraphNodeGetType(node, &type) != cudaSuccess) {
            return false;
        }
        switch (type) {
            case cudaGraphNodeTypeKernel:
                has_kernel = true;
                break;
            case cudaGraphNodeTypeEmpty:
                break;
            case cudaGraphNodeTypeMemset: {
                cudaMemsetParams params{};
                if (cudaGraphMemsetNodeGetParams(node, &params) != cudaSuccess ||
                    !local_device_pointer(params.dst, device)) {
                    return false;
                }
                break;
            }
            case cudaGraphNodeTypeMemcpy: {
                cudaMemcpy3DParms params{};
                if (cudaGraphMemcpyNodeGetParams(node, &params) != cudaSuccess ||
                    params.srcArray != nullptr || params.dstArray != nullptr ||
                    !local_device_pointer(params.dstPtr.ptr, device)) {
                    return false;
                }
                if (local_device_pointer(params.srcPtr.ptr, device)) {
                    if (params.kind != cudaMemcpyDeviceToDevice &&
                        params.kind != cudaMemcpyDefault) {
                        return false;
                    }
                    break;
                }
                const size_t bytes = params.extent.width;
                if (!host_pointer(params.srcPtr.ptr) ||
                    (params.kind != cudaMemcpyHostToDevice &&
                     params.kind != cudaMemcpyDefault) ||
                    params.extent.height != 1 || params.extent.depth != 1 ||
                    params.srcPos.x != 0 || params.srcPos.y != 0 || params.srcPos.z != 0 ||
                    params.dstPos.x != 0 || params.dstPos.y != 0 || params.dstPos.z != 0 ||
                    bytes == 0 || bytes > kMaxControlBytes - total_bytes ||
                    !disjoint_ranges(params.dstPtr.ptr, bytes, d_rhs, vec_bytes) ||
                    !disjoint_ranges(params.dstPtr.ptr, bytes, d_sol, vec_bytes)) {
                    return false;
                }
                copies.push_back({node, params.dstPtr.ptr, bytes, total_bytes});
                total_bytes += bytes;
                break;
            }
            default:
                return false;
        }
    }
    return has_kernel;
}

bool attach_control_probe(cudaGraph_t graph, const GraphControlCopy &copy, std::byte *d_probe)
{
    size_t dep_count = 0;
    if (cudaGraphNodeGetDependentNodes(copy.original_node, nullptr, &dep_count) != cudaSuccess) {
        return false;
    }
    std::vector<cudaGraphNode_t> consumers(dep_count);
    if (dep_count > 0 &&
        (cudaGraphNodeGetDependentNodes(copy.original_node, consumers.data(), &dep_count) != cudaSuccess ||
         dep_count != consumers.size())) {
        return false;
    }
    cudaGraphNode_t probe_node = nullptr;
    if (cudaGraphAddMemcpyNode1D(
            &probe_node,
            graph,
            &copy.original_node,
            1,
            d_probe + copy.offset,
            copy.destination,
            copy.bytes,
            cudaMemcpyDeviceToDevice) != cudaSuccess) {
        return false;
    }
    if (dep_count == 0) {
        return true;
    }
    std::vector<cudaGraphNode_t> preds(dep_count, probe_node);
    return cudaGraphAddDependencies(graph, preds.data(), consumers.data(), dep_count) == cudaSuccess;
}

void fill_probe_rhs(std::vector<double> &rhs, int n, uint32_t seed)
{
    rhs.resize(static_cast<size_t>(n));
    for (int i = 0; i < n; ++i) {
        const double x = static_cast<double>((i * 13 + static_cast<int>(seed) * 7) % 97) - 48.0;
        rhs[static_cast<size_t>(i)] = x * 1.0e-3;
    }
}

int cudss_elastic_mem_alloc(void *ctx, void **ptr, size_t bytes, cudaStream_t stream) noexcept
{
    if (ctx == nullptr || ptr == nullptr) {
        return static_cast<int>(cudaErrorInvalidValue);
    }
    auto *solver = static_cast<GpuElasticCudssSolver *>(ctx);
    if (bytes == 0) {
        *ptr = nullptr;
        return static_cast<int>(cudaSuccess);
    }
    void *mem = solver->allocate_workspace_bytes(bytes, stream);
    if (mem == nullptr) {
        return static_cast<int>(cudaErrorMemoryAllocation);
    }
    *ptr = mem;
    return static_cast<int>(cudaSuccess);
}

int cudss_elastic_mem_free(void *ctx, void *ptr, size_t bytes, cudaStream_t stream) noexcept
{
    if (ctx == nullptr) {
        return static_cast<int>(cudaErrorInvalidValue);
    }
    if (ptr == nullptr) {
        return static_cast<int>(cudaSuccess);
    }
    auto *solver = static_cast<GpuElasticCudssSolver *>(ctx);
    solver->free_workspace_bytes(ptr, bytes, stream);
    return static_cast<int>(cudaSuccess);
}

} // namespace

// ─────────────────────────────────────────────────────────────────────────────
// CudssElasticDeviceGraph
// ─────────────────────────────────────────────────────────────────────────────

void CudssElasticDeviceGraph::reset() noexcept
{
    active_ = false;
    if (graph_exec_ != nullptr) {
        cudaGraphExecDestroy(graph_exec_);
        graph_exec_ = nullptr;
    }
    if (d_control_bytes_ != nullptr) {
        cudaFree(d_control_bytes_);
        d_control_bytes_ = nullptr;
    }
    control_bytes_size_ = 0;
}

bool CudssElasticDeviceGraph::capture(
    cudssHandle_t handle,
    cudssConfig_t config,
    cudssData_t data,
    cudssMatrix_t matrix,
    cudssMatrix_t x_mat,
    cudssMatrix_t b_mat,
    double *d_rhs,
    double *d_sol,
    int n_dofs,
    cudaStream_t stream,
    std::string &error)
{
    reset();
    if (n_dofs <= 0 || d_rhs == nullptr || d_sol == nullptr || stream == nullptr) {
        error = "CudssElasticDeviceGraph::capture invalid arguments";
        return false;
    }
    int device = 0;
    if (!check_cuda(cudaGetDevice(&device), "get device", error)) {
        return false;
    }
    const size_t vec_bytes = static_cast<size_t>(n_dofs) * sizeof(double);

    // 1. Capture raw CUDSS_PHASE_SOLVE on dedicated stream
    if (!check_cuda(cudaStreamBeginCapture(stream, cudaStreamCaptureModeThreadLocal),
                    "begin graph capture", error)) {
        return false;
    }
    const cudssStatus_t exec_rc = cudssExecute(
        handle, CUDSS_PHASE_SOLVE, config, data, matrix, x_mat, b_mat);
    cudaGraph_t captured = nullptr;
    const cudaError_t end_rc = cudaStreamEndCapture(stream, &captured);
    if (exec_rc != CUDSS_STATUS_SUCCESS || end_rc != cudaSuccess || captured == nullptr) {
        if (captured != nullptr) {
            cudaGraphDestroy(captured);
        }
        error = "CudssElasticDeviceGraph::capture failed during cuDSS solve stream capture";
        return false;
    }

    std::vector<GraphControlCopy> copies;
    size_t control_total = 0;
    if (!inspect_graph_control_copies(
            captured, device, d_rhs, d_sol, vec_bytes, copies, control_total)) {
        cudaGraphDestroy(captured);
        error = "CudssElasticDeviceGraph::capture rejected unsupported host/alloc nodes in cuDSS solve graph";
        return false;
    }

    // 2. If cuDSS emitted <=64 B internal H2D control copies, probe their invariant bytes across 2 seeds
    //    and rewrite them into pure D2D copies from persistent device memory.
    if (!copies.empty()) {
        std::byte *d_probe = nullptr;
        if (!check_cuda(cudaMalloc(reinterpret_cast<void **>(&d_probe), control_total),
                        "alloc control probe", error)) {
            cudaGraphDestroy(captured);
            return false;
        }
        for (const auto &copy : copies) {
            if (!attach_control_probe(captured, copy, d_probe)) {
                cudaFree(d_probe);
                cudaGraphDestroy(captured);
                error = "CudssElasticDeviceGraph::capture failed attaching control probe";
                return false;
            }
        }
        cudaGraphExec_t probe_exec = nullptr;
        if (!check_cuda(cudaGraphInstantiate(&probe_exec, captured, nullptr, nullptr, 0),
                        "instantiate probe graph", error)) {
            cudaFree(d_probe);
            cudaGraphDestroy(captured);
            return false;
        }

        std::vector<double> h_rhs;
        std::vector<std::byte> sample0(control_total);
        std::vector<std::byte> sample1(control_total);
        bool probe_ok = true;
        for (int s = 0; s < 2 && probe_ok; ++s) {
            fill_probe_rhs(h_rhs, n_dofs, static_cast<uint32_t>(s + 1));
            if (cudaMemcpyAsync(d_rhs, h_rhs.data(), vec_bytes, cudaMemcpyHostToDevice, stream) != cudaSuccess ||
                cudaGraphLaunch(probe_exec, stream) != cudaSuccess ||
                cudaMemcpyAsync(s == 0 ? sample0.data() : sample1.data(),
                                d_probe, control_total, cudaMemcpyDeviceToHost, stream) != cudaSuccess ||
                cudaStreamSynchronize(stream) != cudaSuccess) {
                probe_ok = false;
            }
        }
        cudaGraphExecDestroy(probe_exec);
        cudaFree(d_probe);
        if (!probe_ok || sample0 != sample1) {
            cudaGraphDestroy(captured);
            error = "CudssElasticDeviceGraph::capture control copy bytes were not invariant";
            return false;
        }

        // Re-capture clean graph (without probe nodes), allocate persistent device control buffer,
        // and rewrite each H2D copy node to D2D!
        cudaGraphDestroy(captured);
        captured = nullptr;
        if (!check_cuda(cudaStreamBeginCapture(stream, cudaStreamCaptureModeThreadLocal),
                        "begin clean graph capture", error)) {
            return false;
        }
        const cudssStatus_t exec2 = cudssExecute(
            handle, CUDSS_PHASE_SOLVE, config, data, matrix, x_mat, b_mat);
        const cudaError_t end2 = cudaStreamEndCapture(stream, &captured);
        if (exec2 != CUDSS_STATUS_SUCCESS || end2 != cudaSuccess || captured == nullptr) {
            if (captured != nullptr) {
                cudaGraphDestroy(captured);
            }
            error = "CudssElasticDeviceGraph::capture clean re-capture failed";
            return false;
        }
        copies.clear();
        control_total = 0;
        if (!inspect_graph_control_copies(
                captured, device, d_rhs, d_sol, vec_bytes, copies, control_total) ||
            control_total != sample0.size()) {
            cudaGraphDestroy(captured);
            error = "CudssElasticDeviceGraph::capture clean re-capture topology changed";
            return false;
        }
        if (!check_cuda(cudaMalloc(&d_control_bytes_, control_total),
                        "alloc persistent control buffer", error) ||
            !check_cuda(cudaMemcpy(d_control_bytes_, sample0.data(), control_total, cudaMemcpyHostToDevice),
                        "upload persistent control buffer", error)) {
            cudaGraphDestroy(captured);
            reset();
            return false;
        }
        control_bytes_size_ = control_total;
        auto *ctrl_base = static_cast<std::byte *>(d_control_bytes_);
        for (const auto &copy : copies) {
            cudaMemcpy3DParms params{};
            if (!check_cuda(cudaGraphMemcpyNodeGetParams(copy.original_node, &params),
                            "get memcpy node params", error)) {
                cudaGraphDestroy(captured);
                reset();
                return false;
            }
            params.srcPtr = make_cudaPitchedPtr(ctrl_base + copy.offset, copy.bytes, copy.bytes, 1);
            params.kind = cudaMemcpyDeviceToDevice;
            if (!check_cuda(cudaGraphMemcpyNodeSetParams(copy.original_node, &params),
                            "rewrite H2D control node to D2D", error)) {
                cudaGraphDestroy(captured);
                reset();
                return false;
            }
        }
    }

    if (!check_cuda(cudaGraphInstantiate(&graph_exec_, captured, nullptr, nullptr, 0),
                    "instantiate final solve graph", error)) {
        cudaGraphDestroy(captured);
        reset();
        return false;
    }
    cudaGraphDestroy(captured);

    // 3. Two-seed equivalence check: verify captured graph matches direct cuDSS solve to machine precision!
    std::vector<double> h_rhs;
    std::vector<double> h_sol_ref(static_cast<size_t>(n_dofs));
    std::vector<double> h_sol_graph(static_cast<size_t>(n_dofs));
    for (uint32_t seed = 1; seed <= 2; ++seed) {
        fill_probe_rhs(h_rhs, n_dofs, seed + 10u);
        if (!check_cuda(cudaMemcpyAsync(d_rhs, h_rhs.data(), vec_bytes, cudaMemcpyHostToDevice, stream),
                        "verify upload rhs ref", error) ||
            !check_cudss(cudssExecute(handle, CUDSS_PHASE_SOLVE, config, data, matrix, x_mat, b_mat),
                         "verify direct solve", error) ||
            !check_cuda(cudaMemcpyAsync(h_sol_ref.data(), d_sol, vec_bytes, cudaMemcpyDeviceToHost, stream),
                        "verify download ref", error) ||
            !check_cuda(cudaStreamSynchronize(stream), "verify sync ref", error)) {
            reset();
            return false;
        }
        if (!check_cuda(cudaMemsetAsync(d_sol, 0, vec_bytes, stream), "verify clear sol", error) ||
            !check_cuda(cudaMemcpyAsync(d_rhs, h_rhs.data(), vec_bytes, cudaMemcpyHostToDevice, stream),
                        "verify upload rhs graph", error) ||
            !check_cuda(cudaGraphLaunch(graph_exec_, stream), "verify graph launch", error) ||
            !check_cuda(cudaMemcpyAsync(h_sol_graph.data(), d_sol, vec_bytes, cudaMemcpyDeviceToHost, stream),
                        "verify download graph", error) ||
            !check_cuda(cudaStreamSynchronize(stream), "verify sync graph", error)) {
            reset();
            return false;
        }
        double diff_sq = 0.0;
        double ref_sq = 0.0;
        for (int i = 0; i < n_dofs; ++i) {
            const double d = h_sol_graph[static_cast<size_t>(i)] - h_sol_ref[static_cast<size_t>(i)];
            diff_sq += d * d;
            ref_sq += h_sol_ref[static_cast<size_t>(i)] * h_sol_ref[static_cast<size_t>(i)];
        }
        const double rel = std::sqrt(diff_sq) / std::max(std::sqrt(ref_sq), 1.0e-30);
        if (!std::isfinite(rel) || rel > 1.0e-12) {
            error = "CudssElasticDeviceGraph verification mismatch vs direct cuDSS solve: rel=" +
                    std::to_string(rel);
            reset();
            return false;
        }
    }
    active_ = true;
    return true;
}

bool CudssElasticDeviceGraph::launch(cudaStream_t stream, std::string &error) const
{
    if (!active_ || graph_exec_ == nullptr) {
        error = "CudssElasticDeviceGraph::launch called when graph is inactive or uncaptured";
        return false;
    }
    return check_cuda(cudaGraphLaunch(graph_exec_, stream), "launch cuDSS graph", error);
}

// ─────────────────────────────────────────────────────────────────────────────
// GpuElasticCudssSolver
// ─────────────────────────────────────────────────────────────────────────────

void *GpuElasticCudssSolver::allocate_workspace_bytes(size_t bytes, cudaStream_t stream)
{
    if (workspace_phase_ == WorkspacePhase::ReusedSolve ||
        workspace_phase_ == WorkspacePhase::WarmSolve) {
        for (auto &block : workspace_pool_) {
            if (!block.in_use && block.bytes >= bytes) {
                block.in_use = true;
                return block.ptr;
            }
        }
        if (workspace_phase_ == WorkspacePhase::ReusedSolve) {
            // Should not happen when warm_solve has warmed all solve slots; fail closed!
            return nullptr;
        }
    }
    void *ptr = nullptr;
    if (cudaMallocAsync(&ptr, bytes, stream) != cudaSuccess || ptr == nullptr) {
        return nullptr;
    }
    if (workspace_phase_ == WorkspacePhase::WarmSolve) {
        try {
            workspace_pool_.push_back({ptr, bytes, true});
        } catch (...) {
            cudaFreeAsync(ptr, stream);
            return nullptr;
        }
    }
    return ptr;
}

void GpuElasticCudssSolver::free_workspace_bytes(void *ptr, size_t /*bytes*/, cudaStream_t stream)
{
    if (ptr == nullptr) {
        return;
    }
    for (auto &block : workspace_pool_) {
        if (block.ptr == ptr) {
            block.in_use = false;
            return;
        }
    }
    if (workspace_phase_ == WorkspacePhase::Releasing) {
        cudaFree(ptr);
    } else if (workspace_phase_ == WorkspacePhase::Factorization) {
        cudaFreeAsync(ptr, stream);
    }
}

void GpuElasticCudssSolver::release() noexcept
{
    device_graph_.reset();
    workspace_phase_ = WorkspacePhase::Releasing;
    if (cudss_handle_ != nullptr) {
        cudssSetStream(cudss_handle_, nullptr);
    }
    if (cudss_data_ != nullptr && cudss_handle_ != nullptr) {
        cudssDataDestroy(cudss_handle_, cudss_data_);
        cudss_data_ = nullptr;
    }
    for (cudssMatrix_t *mat : {&cudss_A_, &cudss_x_, &cudss_b_}) {
        if (*mat != nullptr) {
            cudssMatrixDestroy(*mat);
            *mat = nullptr;
        }
    }
    if (cudss_config_ != nullptr) {
        cudssConfigDestroy(cudss_config_);
        cudss_config_ = nullptr;
    }
    if (cudss_handle_ != nullptr) {
        cudssDestroy(cudss_handle_);
        cudss_handle_ = nullptr;
    }
    for (auto &block : workspace_pool_) {
        if (block.ptr != nullptr) {
            cudaFree(block.ptr);
            block.ptr = nullptr;
        }
    }
    workspace_pool_.clear();

    if (cusparse_vec_x_ != nullptr) { cusparseDestroyDnVec(cusparse_vec_x_); cusparse_vec_x_ = nullptr; }
    if (cusparse_vec_y_ != nullptr) { cusparseDestroyDnVec(cusparse_vec_y_); cusparse_vec_y_ = nullptr; }
    if (cusparse_A_ != nullptr) { cusparseDestroySpMat(cusparse_A_); cusparse_A_ = nullptr; }
    if (d_cusparse_buf_ != nullptr) { cudaFree(d_cusparse_buf_); d_cusparse_buf_ = nullptr; }
    cusparse_buf_bytes_ = 0;
    if (cusparse_handle_ != nullptr) { cusparseDestroy(cusparse_handle_); cusparse_handle_ = nullptr; }
    if (cublas_handle_ != nullptr) { cublasDestroy(cublas_handle_); cublas_handle_ = nullptr; }

    auto free_ptr = [](auto *&p) {
        if (p != nullptr) {
            cudaFree(p);
            p = nullptr;
        }
    };
    free_ptr(d_pinned_mask_);
    free_ptr(d_essential_mask_);
    rigid_bodies_.release();
    free_ptr(d_graph_b_);
    free_ptr(d_graph_x_);
    free_ptr(d_b_masked_);
    free_ptr(d_r_rec_);
    free_ptr(d_r_true_);
    free_ptr(d_z_);
    free_ptr(d_p_);
    free_ptr(d_q_);
    free_ptr(d_Ax_);
    free_ptr(d_scalars_);
    free_ptr(d_one_);
    free_ptr(d_zero_);
    free_ptr(d_neg_one_);
    free_ptr(d_pcg_status_);
    free_ptr(d_res_history_);
    if (h_pcg_control_pinned_ != nullptr) {
        cudaFreeHost(h_pcg_control_pinned_);
        h_pcg_control_pinned_ = nullptr;
    }

    lower_.release();
    full_.release();
    reference_has_krot_ = false;
    krot_dirty_ = false;
    num_rbm_ = 0;
    initialized_ = false;
}

bool GpuElasticCudssSolver::initialize(
    const HostUnionCsrData &lower_csr,
    const HostUnionCsrData &full_csr,
    const std::vector<uint8_t> &essential_mask,
    const std::vector<int> &pin_dofs,
    const std::vector<double> &rbm_basis_col_major,
    const std::vector<double> &m_rbm_basis_col_major,
    int num_rbm,
    const GpuElasticCudssConfig &config,
    double cM_ref,
    double cD_ref,
    double cK_ref,
    double dt_ref,
    cudaStream_t stream,
    bool &out_vram_fallback_recommended,
    std::string &error)
{
    HostRigidBodyBasis basis;
    if (!basis.from_dense(full_csr.n_dofs, full_csr.offsets.data(), full_csr.columns.data(),
            rbm_basis_col_major, m_rbm_basis_col_major, num_rbm, error)) return false;
    return initialize(lower_csr, full_csr, essential_mask, pin_dofs, basis, config,
        cM_ref, cD_ref, cK_ref, dt_ref, stream, out_vram_fallback_recommended, error);
}

bool GpuElasticCudssSolver::initialize(
    const HostUnionCsrData &lower_csr,
    const HostUnionCsrData &full_csr,
    const std::vector<uint8_t> &essential_mask,
    const std::vector<int> &pin_dofs,
    const HostRigidBodyBasis &basis,
    const GpuElasticCudssConfig &config,
    double cM_ref,
    double cD_ref,
    double cK_ref,
    double dt_ref,
    cudaStream_t stream,
    bool &out_vram_fallback_recommended,
    std::string &error)
{
    release();
    out_vram_fallback_recommended = false;
    config_ = config;
    const int n = lower_csr.n_dofs;
    const int lower_nnz = static_cast<int>(lower_csr.columns.size());
    const int full_nnz = static_cast<int>(full_csr.columns.size());
    if (n <= 0 || lower_nnz <= 0 || full_nnz <= 0 ||
        static_cast<int>(lower_csr.offsets.size()) != n + 1 ||
        static_cast<int>(full_csr.offsets.size()) != n + 1 ||
        full_csr.n_dofs != n) {
        error = "GpuElasticCudssSolver::initialize invalid CSR dimensions";
        return false;
    }

    // 1. Query VRAM budget BEFORE large allocations (C_3D = 25 heuristic preflight!)
    size_t free_bytes = 0;
    size_t total_bytes = 0;
    if (!check_cuda(cudaMemGetInfo(&free_bytes, &total_bytes), "VRAM info query", error)) {
        return false;
    }
    const uint64_t margin = std::max<uint64_t>(512ull << 20, static_cast<uint64_t>(total_bytes) / 20ull);
    vram_budget_bytes_ = free_bytes > margin ? free_bytes - margin : 0;
    if (config_.vram_budget_override_bytes > 0) {
        vram_budget_bytes_ = std::min(vram_budget_bytes_, config_.vram_budget_override_bytes);
    }
    const uint64_t heuristic_bytes = static_cast<uint64_t>(25.0 * static_cast<double>(lower_nnz) * 16.0);
    if (heuristic_bytes > vram_budget_bytes_) {
        estimated_peak_bytes_ = heuristic_bytes;
        if (!config_.force_direct_policy) {
            out_vram_fallback_recommended = true;
            error = "vram_preflight_fallback: heuristic cuDSS fill-in estimate exceeds VRAM budget";
            return false;
        }
        std::ostringstream oss;
        oss << "vram_preflight_exceeded: forced cuDSS direct solve heuristic peak "
            << heuristic_bytes << " B exceeds VRAM budget " << vram_budget_bytes_ << " B";
        error = oss.str();
        return false;
    }

    // 2. Upload lower & full union CSR matrices to GPU ONCE (before hot loop)
    lower_.n_dofs = n;
    lower_.nnz = lower_nnz;
    full_.n_dofs = n;
    full_.nnz = full_nnz;
    auto upload_vec = [&](const auto &vec, auto **d_ptr, const char *label) -> bool {
        const size_t bytes = vec.size() * sizeof(vec[0]);
        if (bytes == 0) {
            *d_ptr = nullptr;
            return true;
        }
        return check_cuda(cudaMalloc(reinterpret_cast<void **>(d_ptr), bytes), label, error) &&
               check_cuda(cudaMemcpy(*d_ptr, vec.data(), bytes, cudaMemcpyHostToDevice), label, error);
    };
    const bool has_krot_lower = lower_csr.Krot_val.size() == static_cast<size_t>(lower_nnz);
    const bool has_krot_full = full_csr.Krot_val.size() == static_cast<size_t>(full_nnz);
    if (!upload_vec(lower_csr.offsets, &lower_.d_offsets, "lower offsets") ||
        !upload_vec(lower_csr.columns, &lower_.d_columns, "lower columns") ||
        !upload_vec(lower_csr.M_val, &lower_.d_M_val, "lower M") ||
        !upload_vec(lower_csr.D_val, &lower_.d_D_val, "lower D") ||
        !upload_vec(lower_csr.K_val, &lower_.d_K_val, "lower K") ||
        !check_cuda(cudaMalloc(reinterpret_cast<void **>(&lower_.d_Ktilde_val),
                               static_cast<size_t>(lower_nnz) * sizeof(double)), "lower Ktilde", error) ||
        !upload_vec(full_csr.offsets, &full_.d_offsets, "full offsets") ||
        !upload_vec(full_csr.columns, &full_.d_columns, "full columns") ||
        !upload_vec(full_csr.M_val, &full_.d_M_val, "full M") ||
        !upload_vec(full_csr.D_val, &full_.d_D_val, "full D") ||
        !upload_vec(full_csr.K_val, &full_.d_K_val, "full K") ||
        !check_cuda(cudaMalloc(reinterpret_cast<void **>(&full_.d_Ktilde_val),
                               static_cast<size_t>(full_nnz) * sizeof(double)), "full Ktilde", error)) {
        release();
        return false;
    }
    if (has_krot_lower && has_krot_full) {
        if (!upload_vec(lower_csr.Krot_val, &lower_.d_Krot_val, "lower Krot") ||
            !upload_vec(full_csr.Krot_val, &full_.d_Krot_val, "full Krot")) {
            release();
            return false;
        }
    }

    // 3. Build combined essential + 3-2-1 pinned DOF mask on GPU & RBM basis.
    //    CRITICAL: 3-2-1 pinning and RBM projection apply STRICTLY to quasistatics (cM == 0)!
    //    In elastodynamics (cM > 0), K_tilde = cM*M + cD*D + cK*K is already strictly SPD and
    //    dynamic rigid-body translation/rotation MUST NOT be clamped or projected out!
    const bool allow_rbm_pinning = !(cM_ref > 0.0);
    std::vector<uint8_t> pinned_mask(static_cast<size_t>(n), 0u);
    if (essential_mask.size() == static_cast<size_t>(n)) {
        pinned_mask = essential_mask;
    }
    if (!upload_vec(pinned_mask, &d_essential_mask_, "physical essential DOF mask")) {
        release();
        return false;
    }
    if (allow_rbm_pinning) {
        for (int d : pin_dofs) {
            if (d >= 0 && d < n) {
                pinned_mask[static_cast<size_t>(d)] = 1u;
            }
        }
    }
    if (!upload_vec(pinned_mask, &d_pinned_mask_, "pinned DOF mask")) {
        release();
        return false;
    }
    num_rbm_ = allow_rbm_pinning ? basis.num_modes : 0;
    if (num_rbm_ && !rigid_bodies_.initialize(full_csr, basis, error)) {
        release();
        return false;
    }

    // 4. Pre-allocate ALL PCG & cuDSS work vectors BEFORE hot loop (ZERO hot-loop malloc!)
    const size_t vec_bytes = static_cast<size_t>(n) * sizeof(double);
    auto alloc_vec = [&](double *&ptr, const char *label) -> bool {
        return check_cuda(cudaMalloc(reinterpret_cast<void **>(&ptr), vec_bytes), label, error) &&
               check_cuda(cudaMemset(ptr, 0, vec_bytes), label, error);
    };
    if (!alloc_vec(d_graph_b_, "d_graph_b") ||
        !alloc_vec(d_graph_x_, "d_graph_x") ||
        !alloc_vec(d_b_masked_, "d_b_masked") ||
        !alloc_vec(d_r_rec_, "d_r_rec") ||
        !alloc_vec(d_r_true_, "d_r_true") ||
        !alloc_vec(d_z_, "d_z") ||
        !alloc_vec(d_p_, "d_p") ||
        !alloc_vec(d_q_, "d_q") ||
        !alloc_vec(d_Ax_, "d_Ax") ||
        !check_cuda(cudaMalloc(reinterpret_cast<void **>(&d_scalars_), 8 * sizeof(double)), "d_scalars", error) ||
        !check_cuda(cudaMalloc(reinterpret_cast<void **>(&d_one_), sizeof(double)), "d_one", error) ||
        !check_cuda(cudaMalloc(reinterpret_cast<void **>(&d_zero_), sizeof(double)), "d_zero", error) ||
        !check_cuda(cudaMalloc(reinterpret_cast<void **>(&d_neg_one_), sizeof(double)), "d_neg_one", error) ||
        !check_cuda(cudaMalloc(reinterpret_cast<void **>(&d_pcg_status_), 2 * sizeof(int)), "d_pcg_status", error) ||
        !check_cuda(cudaMalloc(reinterpret_cast<void **>(&d_res_history_),
                               (kMaxHistoryIters + 1u) * sizeof(double)), "d_res_history", error) ||
        !check_cuda(cudaMallocHost(reinterpret_cast<void **>(&h_pcg_control_pinned_),
                                   sizeof(HostPcgControlReadback)), "h_pcg_control_pinned", error)) {
        release();
        return false;
    }
    const double h_one = 1.0;
    const double h_zero = 0.0;
    const double h_neg_one = -1.0;
    if (!check_cuda(cudaMemcpy(d_one_, &h_one, sizeof(double), cudaMemcpyHostToDevice), "upload 1.0", error) ||
        !check_cuda(cudaMemcpy(d_zero_, &h_zero, sizeof(double), cudaMemcpyHostToDevice), "upload 0.0", error) ||
        !check_cuda(cudaMemcpy(d_neg_one_, &h_neg_one, sizeof(double), cudaMemcpyHostToDevice), "upload -1.0", error)) {
        release();
        return false;
    }

    // 5. Create cuBLAS (DEVICE POINTER MODE!) + cuSPARSE descriptors
    if (!check_cublas(cublasCreate(&cublas_handle_), "create", error) ||
        !check_cublas(cublasSetPointerMode(cublas_handle_, CUBLAS_POINTER_MODE_DEVICE), "device ptr mode", error) ||
        !check_cusparse(cusparseCreate(&cusparse_handle_), "create", error) ||
        !check_cusparse(cusparseSetPointerMode(cusparse_handle_, CUSPARSE_POINTER_MODE_DEVICE), "device ptr mode", error) ||
        !check_cusparse(cusparseCreateCsr(
            &cusparse_A_, n, n, full_nnz,
            full_.d_offsets, full_.d_columns, full_.d_Ktilde_val,
            CUSPARSE_INDEX_32I, CUSPARSE_INDEX_32I, CUSPARSE_INDEX_BASE_ZERO, CUDA_R_64F),
            "create CSR", error) ||
        !check_cusparse(cusparseCreateDnVec(&cusparse_vec_x_, n, d_p_, CUDA_R_64F), "create vec x", error) ||
        !check_cusparse(cusparseCreateDnVec(&cusparse_vec_y_, n, d_q_, CUDA_R_64F), "create vec y", error)) {
        release();
        return false;
    }
    // Query and pre-allocate cuSPARSE SpMV buffer ONCE!
    if (!check_cusparse(cusparseSetStream(cusparse_handle_, stream), "set stream", error) ||
        !check_cusparse(cusparseSpMV_bufferSize(
            cusparse_handle_, CUSPARSE_OPERATION_NON_TRANSPOSE,
            d_one_, cusparse_A_, cusparse_vec_x_, d_zero_, cusparse_vec_y_,
            CUDA_R_64F, CUSPARSE_SPMV_ALG_DEFAULT, &cusparse_buf_bytes_),
            "SpMV bufferSize", error)) {
        release();
        return false;
    }
    if (cusparse_buf_bytes_ > 0) {
        if (!check_cuda(cudaMalloc(&d_cusparse_buf_, cusparse_buf_bytes_), "alloc cuSPARSE buf", error)) {
            release();
            return false;
        }
    }

    // 6. Assemble initial K_tilde at (cM_ref, cD_ref, cK_ref) with pinned/Dirichlet identity rows
    if (!rigid_bodies_.refresh_rotational_kernel(full_.d_offsets, full_.d_columns, full_.d_Krot_val,
            d_essential_mask_, d_pinned_mask_, stream, nullptr, error) ||
        !assemble_effective_matrix(cM_ref, cD_ref, cK_ref, has_krot_lower && has_krot_full, stream, error) ||
        !check_cuda(cudaStreamSynchronize(stream), "sync initial K_tilde", error)) {
        release();
        return false;
    }

    // 7. Create cuDSS handle, custom device mem handler, strict pure-GPU config (no hybrid memory/execute!)
    if (!check_cudss(cudssCreate(&cudss_handle_), "create", error) ||
        !check_cudss(cudssSetStream(cudss_handle_, stream), "set stream", error) ||
        !check_cudss(cudssConfigCreate(&cudss_config_), "config create", error) ||
        !check_cudss(cudssDataCreate(cudss_handle_, &cudss_data_), "data create", error)) {
        release();
        return false;
    }
    const int zero_opt = 0;
    cudssConfigSet(cudss_config_, CUDSS_CONFIG_HYBRID_MEMORY_MODE, &zero_opt, sizeof(zero_opt));
    cudssConfigSet(cudss_config_, CUDSS_CONFIG_HYBRID_EXECUTE_MODE, &zero_opt, sizeof(zero_opt));
    if (config_.symmetric_indefinite) {
        // Scaled pivot epsilon + device iterative refinement for zero-diagonal saddle-point
        // Taylor-Hood systems under cuDSS symmetric indefinite LDL^T static pivoting.
        const auto pivot_eps_alg = CUDSS_PIVOT_EPSILON_ALG_SCALED;
        const int ir_n_steps = 2;
        const double ir_tol = std::min(1.0e-12, std::max(1.0e-13, 0.1 * config_.rel_tol));
        if (!check_cudss(cudssConfigSet(cudss_config_, CUDSS_CONFIG_PIVOT_EPSILON_ALG,
                                        &pivot_eps_alg, sizeof(pivot_eps_alg)),
                         "set pivot epsilon alg", error) ||
            !check_cudss(cudssConfigSet(cudss_config_, CUDSS_CONFIG_IR_N_STEPS,
                                        &ir_n_steps, sizeof(ir_n_steps)),
                         "set IR n steps", error) ||
            !check_cudss(cudssConfigSet(cudss_config_, CUDSS_CONFIG_IR_TOL,
                                        &ir_tol, sizeof(ir_tol)),
                         "set IR tol", error)) {
            release();
            return false;
        }
    } else {
        cudssConfigSet(cudss_config_, CUDSS_CONFIG_IR_N_STEPS, &zero_opt, sizeof(zero_opt));
    }

    workspace_phase_ = WorkspacePhase::Factorization;
    mem_handler_.ctx = this;
    mem_handler_.device_alloc = &cudss_elastic_mem_alloc;
    mem_handler_.device_free = &cudss_elastic_mem_free;
    std::strncpy(mem_handler_.name, "fullmag_elastic_pool", sizeof(mem_handler_.name) - 1);
    mem_handler_.name[sizeof(mem_handler_.name) - 1] = '\0';
    if (!check_cudss(cudssSetDeviceMemHandler(cudss_handle_, &mem_handler_), "set mem handler", error)) {
        release();
        return false;
    }

    const cudssMatrixType_t mtype = config_.symmetric_indefinite ? CUDSS_MTYPE_SYMMETRIC : CUDSS_MTYPE_SPD;
    if (!check_cudss(cudssMatrixCreateCsr(
            &cudss_A_, n, n, lower_nnz,
            lower_.d_offsets, nullptr, lower_.d_columns, lower_.d_Ktilde_val,
            CUDSS_R_32I, CUDSS_R_32I, CUDSS_R_64F,
            mtype, CUDSS_MVIEW_LOWER, CUDSS_BASE_ZERO), "create CSR", error) ||
        !check_cudss(cudssMatrixCreateDn(
            &cudss_b_, n, 1, n, d_graph_b_, CUDSS_R_64F, CUDSS_LAYOUT_COL_MAJOR), "create b", error) ||
        !check_cudss(cudssMatrixCreateDn(
            &cudss_x_, n, 1, n, d_graph_x_, CUDSS_R_64F, CUDSS_LAYOUT_COL_MAJOR), "create x", error)) {
        release();
        return false;
    }

    // 8. Symbolic Analysis + exact cuDSS VRAM preflight (CUDSS_DATA_MEMORY_ESTIMATES[0..1])!
    if (!check_cudss(cudssExecute(
            cudss_handle_, CUDSS_PHASE_ANALYSIS, cudss_config_, cudss_data_,
            cudss_A_, cudss_x_, cudss_b_), "analysis", error) ||
        !check_cuda(cudaStreamSynchronize(stream), "sync analysis", error)) {
        release();
        return false;
    }
    int64_t mem_est[16] = {0};
    size_t written = 0;
    if (!check_cudss(cudssDataGet(
            cudss_handle_, cudss_data_, CUDSS_DATA_MEMORY_ESTIMATES,
            mem_est, sizeof(mem_est), &written), "memory estimates", error)) {
        release();
        return false;
    }
    if (written < 2 * sizeof(mem_est[0]) || mem_est[0] < 0 || mem_est[1] < mem_est[0]) {
        error = "GpuElasticCudssSolver received incomplete or invalid device memory estimates";
        release();
        return false;
    }
    const uint64_t peak_bytes = static_cast<uint64_t>(mem_est[1]);
    estimated_peak_bytes_ = peak_bytes;
    if (!check_cuda(cudaMemGetInfo(&free_bytes, &total_bytes), "post-analysis VRAM info query", error)) {
        release();
        return false;
    }
    const uint64_t available_after_analysis = free_bytes > margin ? free_bytes - margin : 0;
    vram_budget_bytes_ = std::min(vram_budget_bytes_, available_after_analysis);
    if (peak_bytes > vram_budget_bytes_) {
        if (!config_.force_direct_policy) {
            out_vram_fallback_recommended = true;
            error = "vram_preflight_fallback: cuDSS peak memory estimate exceeds VRAM budget";
            release();
            return false;
        }
        std::ostringstream oss;
        oss << "vram_preflight_exceeded: forced cuDSS direct factorization peak "
            << peak_bytes << " B exceeds VRAM budget " << vram_budget_bytes_ << " B";
        error = oss.str();
        release();
        return false;
    }

    // 9. Initial numerical Cholesky factorization (CUDSS_PHASE_FACTORIZATION)
    if (!check_cudss(cudssExecute(
            cudss_handle_, CUDSS_PHASE_FACTORIZATION, cudss_config_, cudss_data_,
            cudss_A_, cudss_x_, cudss_b_), "factorization", error) ||
        !check_cuda(cudaStreamSynchronize(stream), "sync factorization", error)) {
        release();
        return false;
    }
    int info = -1;
    if (!check_cudss(cudssDataGet(cudss_handle_, cudss_data_, CUDSS_DATA_INFO, &info, sizeof(info), &written),
                     "query info", error)) {
        release();
        return false;
    }
    if (written != sizeof(info) || info != 0) {
        error = "GpuElasticCudssSolver initial factorization failed with cuDSS info=" +
                std::to_string(info) +
                (config_.symmetric_indefinite ? " (singular or indefinite pivot failure)" : " (matrix not SPD)");
        release();
        return false;
    }

    // 10. Warm solve (populates workspace_pool_) + capture CudssElasticDeviceGraph + lock ReusedSolve!
    // Keep h_warm_rhs alive past cudaStreamSynchronize(stream) so async H2D never dangles!
    std::vector<double> h_warm_rhs;
    if (config_.symmetric_indefinite) {
        // Use a non-zero masked probe RHS during WarmSolve so cuDSS allocates any iterative
        // refinement scratch slots into workspace_pool_ before locking ReusedSolve.
        fill_probe_rhs(h_warm_rhs, n, 1u);
        if (!check_cuda(cudaMemcpyAsync(d_graph_b_, h_warm_rhs.data(), vec_bytes,
                                        cudaMemcpyHostToDevice, stream), "upload warm probe rhs", error)) {
            release();
            return false;
        }
        launch_mask_pinned_rhs_kernel(n, d_pinned_mask_, d_graph_b_, d_graph_b_, stream);
        if (!check_cuda(cudaPeekAtLastError(), "mask warm probe rhs", error)) {
            release();
            return false;
        }
    }
    workspace_phase_ = WorkspacePhase::WarmSolve;
    if (!check_cudss(cudssExecute(
            cudss_handle_, CUDSS_PHASE_SOLVE, cudss_config_, cudss_data_,
            cudss_A_, cudss_x_, cudss_b_), "warm solve", error) ||
        !check_cuda(cudaStreamSynchronize(stream), "sync warm solve", error)) {
        release();
        return false;
    }
    workspace_phase_ = WorkspacePhase::ReusedSolve;
    if (config_.symmetric_indefinite) {
        // cuDSS symmetric-indefinite iterative refinement (IR_N_STEPS = 2) performs host
        // convergence checks incompatible with CUDA stream capture and would invalidate `stream`
        // if capture were attempted; keep direct-stream cudssExecute(CUDSS_PHASE_SOLVE) reusing
        // workspace_pool_ instead.
        device_graph_.reset();
        if (!check_cuda(cudaMemsetAsync(d_graph_b_, 0, vec_bytes, stream), "clear warm graph b", error) ||
            !check_cuda(cudaMemsetAsync(d_graph_x_, 0, vec_bytes, stream), "clear warm graph x", error) ||
            !check_cuda(cudaStreamSynchronize(stream), "sync clear warm buffers", error)) {
            release();
            return false;
        }
    } else if (!device_graph_.capture(
            cudss_handle_, cudss_config_, cudss_data_, cudss_A_, cudss_x_, cudss_b_,
            d_graph_b_, d_graph_x_, n, stream, error)) {
        // Note: if graph capture fails on an exotic small/driver edge case, fail closed cleanly
        // so we never silently perform hidden host transfers in the hot loop.
        release();
        return false;
    }

    dt_ref_ = dt_ref;
    cM_ref_ = cM_ref;
    cD_ref_ = cD_ref;
    cK_ref_ = cK_ref;
    reference_has_krot_ = config_.symmetric_indefinite ? (has_krot_lower && has_krot_full) : false;
    krot_dirty_ = false;
    k_dirty_ = false;
    max_pcg_iters_observed_ = 0u;
    dt_refactor_count_ = 0u;
    max_rel_residual_observed_ = 0.0;
    initialized_ = true;
    return true;
}

bool GpuElasticCudssSolver::assemble_effective_matrix(
    double cM,
    double cD,
    double cK,
    bool use_krot,
    cudaStream_t stream,
    std::string &error)
{
    if (lower_.n_dofs <= 0) {
        error = "GpuElasticCudssSolver::assemble_effective_matrix not initialized";
        return false;
    }
    const bool krot_avail = use_krot && lower_.d_Krot_val != nullptr && full_.d_Krot_val != nullptr;
    const double pinned_diag = config_.symmetric_indefinite
                                   ? std::max(1.0, config_.pinned_diag_scale)
                                   : 1.0;
    launch_assemble_effective_csr_kernel(
        lower_.nnz, lower_.d_M_val, lower_.d_D_val, lower_.d_K_val, lower_.d_Krot_val,
        cM, cD, cK, krot_avail, lower_.d_Ktilde_val, stream);
    launch_apply_pinned_dirichlet_csr_kernel(
        lower_.n_dofs, lower_.d_offsets, lower_.d_columns, d_pinned_mask_, lower_.d_Ktilde_val, stream, pinned_diag);

    launch_assemble_effective_csr_kernel(
        full_.nnz, full_.d_M_val, full_.d_D_val, full_.d_K_val, full_.d_Krot_val,
        cM, cD, cK, krot_avail, full_.d_Ktilde_val, stream);
    launch_apply_pinned_dirichlet_csr_kernel(
        full_.n_dofs, full_.d_offsets, full_.d_columns, d_pinned_mask_, full_.d_Ktilde_val, stream, pinned_diag);

    return check_cuda(cudaPeekAtLastError(), "assemble effective CSR", error);
}

bool GpuElasticCudssSolver::refactorize(
    double new_dt_ref,
    double cM,
    double cD,
    double cK,
    cudaStream_t stream,
    std::string &error,
    TransferAudit *transfer_audit,
    bool force_full_factorization)
{
    if (!initialized_) {
        error = "GpuElasticCudssSolver::refactorize called before initialize";
        return false;
    }

    const cudssPhase_t primary_phase =
        (force_full_factorization && config_.symmetric_indefinite)
            ? CUDSS_PHASE_FACTORIZATION
            : CUDSS_PHASE_REFACTORIZATION;

    const bool in_hot_loop = (transfer_audit != nullptr && transfer_audit->hot_loop_depth > 0);
    if (in_hot_loop) {
        // Hot-loop device-only numerical refactorization:
        //   - Deactivate stale CUDA graph without synchronous cudaGraphExecDestroy / cudaFree
        //     (destruction is deferred to release() or the next non-hot-loop refactorize()).
        //   - ZERO full-vector H2D/D2H, ZERO host-staged graph probe copies, ZERO host sync!
        //   - Subsequent preconditioner solves fall back to direct device-stream cudssExecute(SOLVE)
        //     reusing workspace_pool_ slots (WarmSolve -> ReusedSolve).
        device_graph_.deactivate();
        if (!check_cudss(cudssSetStream(cudss_handle_, stream), "set stream", error)) {
            return false;
        }
        workspace_phase_ = WorkspacePhase::Factorization;
        std::string refact_err;
        const bool primary_ok = check_cudss(cudssExecute(
                cudss_handle_, primary_phase, cudss_config_, cudss_data_,
                cudss_A_, cudss_x_, cudss_b_), "hot-loop refactorization", refact_err);
        if (!primary_ok) {
            if (config_.symmetric_indefinite && primary_phase == CUDSS_PHASE_REFACTORIZATION) {
                if (!check_cudss(cudssExecute(
                        cudss_handle_, CUDSS_PHASE_FACTORIZATION, cudss_config_, cudss_data_,
                        cudss_A_, cudss_x_, cudss_b_), "hot-loop symmetric-indefinite full factorization fallback", error)) {
                    return false;
                }
            } else {
                error = refact_err;
                return false;
            }
        }
        workspace_phase_ = WorkspacePhase::WarmSolve;
        dt_ref_ = new_dt_ref;
        cM_ref_ = cM;
        cD_ref_ = cD;
        cK_ref_ = cK;
        dt_refactor_count_ += 1u;
        return true;
    }

    device_graph_.reset();
    if (!check_cudss(cudssSetStream(cudss_handle_, stream), "set stream", error)) {
        return false;
    }

    // Outside hot loop: full synchronized refactorization + CUDSS_DATA_INFO check + CUDA Graph recompile!
    // For symmetric indefinite systems, fall back once to CUDSS_PHASE_FACTORIZATION if stale pivoting fails.
    auto run_factor_phase = [&](cudssPhase_t phase, const char *label, int &out_info, std::string &phase_err) -> bool {
        workspace_phase_ = WorkspacePhase::Factorization;
        if (!check_cudss(cudssExecute(
                cudss_handle_, phase, cudss_config_, cudss_data_,
                cudss_A_, cudss_x_, cudss_b_), label, phase_err) ||
            !check_cuda(cudaStreamSynchronize(stream), "sync factorization phase", phase_err)) {
            return false;
        }
        out_info = -1;
        size_t written = 0;
        if (!check_cudss(cudssDataGet(cudss_handle_, cudss_data_, CUDSS_DATA_INFO, &out_info, sizeof(out_info), &written),
                         "query refactor info", phase_err)) {
            return false;
        }
        if (written != sizeof(out_info) || out_info != 0) {
            phase_err = "GpuElasticCudssSolver refactorization failed with cuDSS info=" + std::to_string(out_info);
            return false;
        }
        return true;
    };

    int info = -1;
    std::string primary_err;
    if (!run_factor_phase(primary_phase, "refactorization", info, primary_err)) {
        if (config_.symmetric_indefinite && primary_phase == CUDSS_PHASE_REFACTORIZATION) {
            if (!run_factor_phase(CUDSS_PHASE_FACTORIZATION,
                                  "symmetric-indefinite full factorization fallback", info, error)) {
                return false;
            }
        } else {
            error = primary_err;
            return false;
        }
    }

    // Free stale solve pool slots & warm-solve to repopulate exact workspace before recapturing graph.
    // Under symmetric_indefinite (IR_N_STEPS = 2), cudss_data_ retains live internal solve buffers
    // allocated from workspace_pool_; keep workspace_pool_ intact across refactorizations and free
    // only after cudssDataDestroy() in release().
    if (!config_.symmetric_indefinite) {
        for (auto &block : workspace_pool_) {
            if (block.ptr != nullptr) {
                cudaFree(block.ptr);
                block.ptr = nullptr;
            }
        }
        workspace_pool_.clear();
    }

    const size_t vec_bytes = static_cast<size_t>(lower_.n_dofs) * sizeof(double);
    // Keep h_warm_rhs alive past cudaStreamSynchronize(stream) so async H2D never dangles!
    std::vector<double> h_warm_rhs;
    if (config_.symmetric_indefinite) {
        fill_probe_rhs(h_warm_rhs, lower_.n_dofs, 2u);
        if (!check_cuda(cudaMemcpyAsync(d_graph_b_, h_warm_rhs.data(), vec_bytes,
                                        cudaMemcpyHostToDevice, stream), "upload post-refactor probe rhs", error)) {
            return false;
        }
        launch_mask_pinned_rhs_kernel(lower_.n_dofs, d_pinned_mask_, d_graph_b_, d_graph_b_, stream);
        if (!check_cuda(cudaPeekAtLastError(), "mask post-refactor probe rhs", error)) {
            return false;
        }
    }
    workspace_phase_ = WorkspacePhase::WarmSolve;
    if (!check_cudss(cudssExecute(
            cudss_handle_, CUDSS_PHASE_SOLVE, cudss_config_, cudss_data_,
            cudss_A_, cudss_x_, cudss_b_), "post-refactor warm solve", error) ||
        !check_cuda(cudaStreamSynchronize(stream), "sync post-refactor warm solve", error)) {
        return false;
    }
    workspace_phase_ = WorkspacePhase::ReusedSolve;
    if (config_.symmetric_indefinite) {
        // Skip CUDA stream capture under symmetric-indefinite IR_N_STEPS=2 so `stream` is never
        // invalidated; direct-stream cudssExecute(CUDSS_PHASE_SOLVE) reuses workspace_pool_.
        device_graph_.reset();
        if (!check_cuda(cudaMemsetAsync(d_graph_b_, 0, vec_bytes, stream), "clear post-refactor graph b", error) ||
            !check_cuda(cudaMemsetAsync(d_graph_x_, 0, vec_bytes, stream), "clear post-refactor graph x", error) ||
            !check_cuda(cudaStreamSynchronize(stream), "sync post-refactor clear", error)) {
            return false;
        }
    } else if (!device_graph_.capture(
            cudss_handle_, cudss_config_, cudss_data_, cudss_A_, cudss_x_, cudss_b_,
            d_graph_b_, d_graph_x_, lower_.n_dofs, stream, error)) {
        return false;
    }

    dt_ref_ = new_dt_ref;
    cM_ref_ = cM;
    cD_ref_ = cD;
    cK_ref_ = cK;
    dt_refactor_count_ += 1u;
    return true;
}

bool GpuElasticCudssSolver::apply_k_tilde(
    const double *d_x,
    double *d_y,
    cudaStream_t stream,
    std::string &error) const
{
    if (!initialized_) {
        error = "GpuElasticCudssSolver::apply_k_tilde called before initialize";
        return false;
    }
    if (!check_cusparse(cusparseSetStream(cusparse_handle_, stream), "SpMV stream", error) ||
        !check_cusparse(cusparseDnVecSetValues(cusparse_vec_x_, const_cast<double *>(d_x)), "SpMV set x", error) ||
        !check_cusparse(cusparseDnVecSetValues(cusparse_vec_y_, d_y), "SpMV set y", error) ||
        !check_cusparse(cusparseSpMV(
            cusparse_handle_, CUSPARSE_OPERATION_NON_TRANSPOSE,
            d_one_, cusparse_A_, cusparse_vec_x_, d_zero_, cusparse_vec_y_,
            CUDA_R_64F, CUSPARSE_SPMV_ALG_DEFAULT, d_cusparse_buf_), "SpMV", error)) {
        return false;
    }
    return true;
}

bool GpuElasticCudssSolver::project_out_rbms(
    double *d_x, cudaStream_t stream, std::string &error) const
{
    return rigid_bodies_.project(d_x, false, stream, error);
}

bool GpuElasticCudssSolver::certify_solution(const double *b, const double *x,
    double cM, double cD, double cK, bool use_krot, cudaStream_t stream, TransferAudit *audit,
    GpuElasticCudssSolveResult &result, std::string &error)
{
    // b includes the Dirichlet lift. Factorization pins are physically free equations.
    launch_physical_residual(full_, d_essential_mask_, b, x, cM, cD, cK, use_krot, d_b_masked_, d_r_true_, stream);
    const int n = full_.n_dofs;
    double norms[2];
    if (!check_cuda(cudaPeekAtLastError(), "physical equilibrium residual", error) ||
        !check_cublas(cublasSetStream(cublas_handle_, stream), "certificate stream", error) ||
        !check_cublas(cublasDnrm2(cublas_handle_, n, d_r_true_, 1, d_scalars_), "residual norm", error) ||
        !check_cublas(cublasDnrm2(cublas_handle_, n, d_b_masked_, 1, d_scalars_ + 1), "load norm", error) ||
        !check_cuda(cudaMemcpyAsync(norms, d_scalars_, sizeof(norms), cudaMemcpyDeviceToHost, stream), "certificate readback", error) ||
        !check_cuda(cudaStreamSynchronize(stream), "certificate sync", error)) return false;
    if (audit) record_device_control_scalar_to_host(*audit, sizeof(norms));
    result.true_abs_residual = norms[0];
    result.true_rel_residual = norms[1] > 0.0 ? norms[0] / norms[1] : norms[0];
    result.converged = std::isfinite(norms[0]) && std::isfinite(norms[1]) &&
                       std::isfinite(result.true_rel_residual) && norms[0] <= config_.rel_tol * norms[1] + config_.abs_tol;
    if (std::isfinite(result.true_rel_residual))
        max_rel_residual_observed_ = std::max(max_rel_residual_observed_, result.true_rel_residual);
    return true;
}

bool GpuElasticCudssSolver::apply_preconditioner_on_stream(
    const double *d_in,
    double *d_out,
    cudaStream_t stream,
    std::string &error)
{
    const size_t vec_bytes = static_cast<size_t>(lower_.n_dofs) * sizeof(double);
    if (!check_cuda(cudaMemcpyAsync(d_graph_b_, d_in, vec_bytes, cudaMemcpyDeviceToDevice, stream),
                    "copy to graph b", error)) {
        return false;
    }
    if (device_graph_.ready()) {
        if (!device_graph_.launch(stream, error)) {
            return false;
        }
    } else {
        if (!check_cudss(cudssSetStream(cudss_handle_, stream), "direct solve stream", error) ||
            !check_cudss(cudssExecute(
                cudss_handle_, CUDSS_PHASE_SOLVE, cudss_config_, cudss_data_,
                cudss_A_, cudss_x_, cudss_b_), "direct device solve", error)) {
            return false;
        }
    }
    return check_cuda(cudaMemcpyAsync(d_out, d_graph_x_, vec_bytes, cudaMemcpyDeviceToDevice, stream),
                      "copy from graph x", error);
}

bool GpuElasticCudssSolver::run_direct_solve_device(
    const double *d_b,
    double *d_x,
    cudaStream_t stream,
    std::string &error)
{
    launch_mask_pinned_rhs_kernel(lower_.n_dofs, d_pinned_mask_, d_b, d_b_masked_, stream);
    if (!check_cuda(cudaPeekAtLastError(), "mask RHS", error)) {
        return false;
    }
    if (!apply_preconditioner_on_stream(d_b_masked_, d_x, stream, error)) {
        return false;
    }
    return project_out_rbms(d_x, stream, error);
}

bool GpuElasticCudssSolver::run_frozen_pcg_device(
    const double *d_b,
    double *d_x,
    bool has_initial_guess,
    uint32_t max_iters,
    bool record_history,
    cudaStream_t stream,
    TransferAudit *transfer_audit,
    GpuElasticCudssSolveResult &out_result,
    std::string &error)
{
    const int n = lower_.n_dofs;
    const size_t vec_bytes = static_cast<size_t>(n) * sizeof(double);
    const uint32_t clamped_iters = std::min(std::max(max_iters, 1u), kMaxHistoryIters);

    if (!check_cublas(cublasSetStream(cublas_handle_, stream), "PCG cublas stream", error)) {
        return false;
    }

    // 1. Mask RHS for pinned/Dirichlet DOFs (0 on pinned entries)
    launch_mask_pinned_rhs_kernel(n, d_pinned_mask_, d_b, d_b_masked_, stream);
    if (!has_initial_guess) {
        if (!check_cuda(cudaMemsetAsync(d_x, 0, vec_bytes, stream), "zero x0", error)) {
            return false;
        }
    } else {
        launch_mask_pinned_rhs_kernel(n, d_pinned_mask_, d_x, d_x, stream);
    }

    // Device scalar slots in d_scalars_[0..7]:
    double *d_bnorm2 = d_scalars_ + 0;
    double *d_tol2 = d_scalars_ + 1;
    double *d_rz = d_scalars_ + 2;
    double *d_rz_new = d_scalars_ + 3;
    double *d_pAp = d_scalars_ + 4;
    double *d_true_rnorm2 = d_scalars_ + 5;
    double *d_final_rnorm2 = d_scalars_ + 6;

    // 2. r_0 = b - K_tilde * x_0 (explicit Euclidean residual at iter 0)
    if (!apply_k_tilde(d_x, d_Ax_, stream, error)) {
        return false;
    }
    launch_pcg_subtract_residual_kernel(n, d_b_masked_, d_Ax_, d_r_rec_, stream);
    if (!check_cublas(cublasDdot(cublas_handle_, n, d_b_masked_, 1, d_b_masked_, 1, d_bnorm2),
                      "bnorm2", error) ||
        !check_cublas(cublasDdot(cublas_handle_, n, d_r_rec_, 1, d_r_rec_, 1, d_true_rnorm2),
                      "r0norm2", error)) {
        return false;
    }
    launch_pcg_init_check_kernel(
        d_bnorm2, d_true_rnorm2, config_.rel_tol, config_.abs_tol,
        d_tol2, d_final_rnorm2, d_pcg_status_, d_res_history_, stream);

    // 3. z_0 = P^{-1} r_0 via captured CudssElasticDeviceGraph, p_0 = z_0, rz = r_0^T z_0
    if (!apply_preconditioner_on_stream(d_r_rec_, d_z_, stream, error) ||
        !check_cuda(cudaMemcpyAsync(d_p_, d_z_, vec_bytes, cudaMemcpyDeviceToDevice, stream),
                    "p0 = z0", error) ||
        !check_cublas(cublasDdot(cublas_handle_, n, d_r_rec_, 1, d_z_, 1, d_rz), "rz0", error)) {
        return false;
    }

    // 4. Sync-free fixed-budget Frozen-Factor PCG loop on GPU (ZERO host syncs inside loop!)
    for (uint32_t k = 1u; k <= clamped_iters; ++k) {
        // q = K_tilde * p
        if (!apply_k_tilde(d_p_, d_q_, stream, error) ||
            !check_cublas(cublasDdot(cublas_handle_, n, d_p_, 1, d_q_, 1, d_pAp), "pAp", error)) {
            return false;
        }
        // Conditional device update: if (!converged) { x += alpha*p; r_rec -= alpha*q; }
        launch_pcg_alpha_update_kernel(
            n, d_pcg_status_, d_rz, d_pAp, d_p_, d_q_, d_x, d_r_rec_, stream);

        // EXPLICIT EUCLIDEAN RESIDUAL (06 §3.1 & Appendix B mandatory):
        //   r_true = b - K_tilde * x_k,  ||r_true||_2 <= rel_tol * ||b||_2 + abs_tol
        if (!apply_k_tilde(d_x, d_Ax_, stream, error)) {
            return false;
        }
        launch_pcg_subtract_residual_kernel(n, d_b_masked_, d_Ax_, d_r_true_, stream);
        if (!check_cublas(cublasDdot(cublas_handle_, n, d_r_true_, 1, d_r_true_, 1, d_true_rnorm2),
                          "true_rnorm2", error)) {
            return false;
        }
        launch_pcg_check_convergence_kernel(
            static_cast<int>(k), static_cast<int>(kMaxHistoryIters),
            d_true_rnorm2, d_bnorm2, d_tol2, d_final_rnorm2, d_pcg_status_, d_res_history_, stream);

        if (k < clamped_iters) {
            // z = P^{-1} r_rec via captured cuDSS graph
            if (!apply_preconditioner_on_stream(d_r_rec_, d_z_, stream, error) ||
                !check_cublas(cublasDdot(cublas_handle_, n, d_r_rec_, 1, d_z_, 1, d_rz_new),
                              "rz_new", error)) {
                return false;
            }
            // Conditional device update: if (!converged) { p = z + beta*p; rz = rz_new; }
            launch_pcg_beta_update_kernel(n, d_pcg_status_, d_rz_new, d_rz, d_z_, d_p_, stream);
        }
    }

    if (!check_cuda(cudaPeekAtLastError(), "PCG kernels", error)) {
        return false;
    }

    // 5. Project out RBMs if floating/roller body
    if (!project_out_rbms(d_x, stream, error)) {
        return false;
    }

    // 6. Single tiny pinned control-scalar readback (24 bytes!) AFTER the sync-free GPU loop completes.
    //    Recorded strictly as control-scalar readback (zero compute D2H / zero compute host sync!).
    h_pcg_control_pinned_->converged = 0;
    h_pcg_control_pinned_->iters = 0;
    h_pcg_control_pinned_->final_rnorm2 = 0.0;
    h_pcg_control_pinned_->bnorm2 = 0.0;
    if (!check_cuda(cudaMemcpyAsync(&h_pcg_control_pinned_->converged, d_pcg_status_, 2 * sizeof(int),
                                    cudaMemcpyDeviceToHost, stream), "read PCG status", error) ||
        !check_cuda(cudaMemcpyAsync(&h_pcg_control_pinned_->final_rnorm2, d_final_rnorm2, sizeof(double),
                                    cudaMemcpyDeviceToHost, stream), "read final_rnorm2", error) ||
        !check_cuda(cudaMemcpyAsync(&h_pcg_control_pinned_->bnorm2, d_bnorm2, sizeof(double),
                                    cudaMemcpyDeviceToHost, stream), "read bnorm2", error) ||
        !check_cuda(cudaStreamSynchronize(stream), "sync PCG control", error)) {
        return false;
    }
    if (transfer_audit != nullptr) {
        record_device_control_scalar_to_host(*transfer_audit, sizeof(HostPcgControlReadback));
    }

    const double abs_res = std::sqrt(std::max(h_pcg_control_pinned_->final_rnorm2, 0.0));
    const double b_norm = std::sqrt(std::max(h_pcg_control_pinned_->bnorm2, 0.0));
    const double rel_res = (b_norm > 0.0) ? (abs_res / b_norm) : abs_res;

    out_result.converged = (h_pcg_control_pinned_->converged != 0);
    out_result.used_frozen_pcg = true;
    out_result.triggered_refactor = false;
    out_result.pcg_iters = static_cast<uint32_t>(std::max(h_pcg_control_pinned_->iters, 0));
    out_result.true_abs_residual = abs_res;
    out_result.true_rel_residual = rel_res;

    if (record_history) {
        out_result.iter_rel_residual_history.assign(clamped_iters + 1u, 0.0);
        if (!check_cuda(cudaMemcpy(
                out_result.iter_rel_residual_history.data(),
                d_res_history_,
                (clamped_iters + 1u) * sizeof(double),
                cudaMemcpyDeviceToHost), "read residual history", error)) {
            return false;
        }
    }

    if (out_result.pcg_iters > max_pcg_iters_observed_) {
        max_pcg_iters_observed_ = out_result.pcg_iters;
    }
    if (std::isfinite(rel_res) && rel_res > max_rel_residual_observed_) {
        max_rel_residual_observed_ = rel_res;
    }
    return true;
}

bool GpuElasticCudssSolver::solve(
    const double *d_b,
    double *d_x,
    bool has_initial_guess,
    double dt_s,
    double cM,
    double cD,
    double cK,
    bool use_krot,
    bool force_pcg,
    bool record_history,
    cudaStream_t stream,
    TransferAudit *transfer_audit,
    GpuElasticCudssSolveResult &out_result,
    std::string &error)
{
    out_result = GpuElasticCudssSolveResult{};
    if (!initialized_) {
        error = "GpuElasticCudssSolver::solve called before initialize";
        return false;
    }

    if (num_rbm_ > 0) {
        if (!rigid_bodies_.refresh_rotational_kernel(full_.d_offsets, full_.d_columns,
                use_krot ? full_.d_Krot_val : nullptr, d_essential_mask_, d_pinned_mask_,
                stream, transfer_audit, error)) return false;
        launch_mask_pinned_rhs_kernel(full_.n_dofs, d_essential_mask_, d_b, d_b_masked_, stream);
        if (!rigid_bodies_.check_load(d_b_masked_, stream, transfer_audit, error)) return false;
    }
    auto refine_direct_solution = [&]() -> bool {
        // Device-resident iterative refinement on the certified physical residual (matching
        // CpuMklPardisoSolver): up to 2 steps for SPD and up to 4 steps for symmetric-indefinite
        // Taylor-Hood saddle-point systems to eliminate direct LDL^T rounding error on
        // ill-conditioned incompressible domains (e.g. nu = 0.49999 cantilevers).
        const int max_ref_iters = config_.symmetric_indefinite ? 4 : 2;
        for (int ref_it = 0;
             ref_it < max_ref_iters && !out_result.converged && std::isfinite(out_result.true_rel_residual);
             ++ref_it) {
            launch_mask_pinned_rhs_kernel(lower_.n_dofs, d_pinned_mask_, d_r_true_, d_b_masked_, stream);
            if (!check_cuda(cudaPeekAtLastError(), "mask refinement residual", error) ||
                !apply_preconditioner_on_stream(d_b_masked_, d_z_, stream, error) ||
                !check_cublas(cublasSetStream(cublas_handle_, stream), "refine axpy stream", error) ||
                !check_cublas(cublasDaxpy(cublas_handle_, lower_.n_dofs, d_one_, d_z_, 1, d_x, 1),
                              "refine x += dx", error) ||
                !project_out_rbms(d_x, stream, error) ||
                !certify_solution(d_b, d_x, cM, cD, cK, use_krot, stream, transfer_audit, out_result, error)) {
                return false;
            }
        }
        return true;
    };

    if (config_.symmetric_indefinite) {
        // Saddle-point [H1(P2)]^3 x H1(P1^cont) matrix is symmetric indefinite (CUDSS_MTYPE_SYMMETRIC):
        // NEVER invoke SPD Frozen-Factor PCG! Reuse the factorized LDL^T matrix whenever
        // (cM, cD, cK, use_krot) match and K_rot has not changed; otherwise assemble and refactorize.
        const bool krot_avail = use_krot && lower_.d_Krot_val != nullptr && full_.d_Krot_val != nullptr;
        const bool same_matrix =
            (cM == cM_ref_ && cD == cD_ref_ && cK == cK_ref_ &&
             krot_avail == reference_has_krot_ &&
             !k_dirty_ &&
             (!krot_avail || !krot_dirty_));
        if (same_matrix) {
            if (!run_direct_solve_device(d_b, d_x, stream, error) ||
                !certify_solution(d_b, d_x, cM, cD, cK, krot_avail, stream, transfer_audit, out_result, error) ||
                !refine_direct_solution()) {
                return false;
            }
            if (out_result.converged) {
                return true;
            }
        }
        if (!assemble_effective_matrix(cM, cD, cK, krot_avail, stream, error) ||
            !refactorize(dt_s > 0.0 ? dt_s : dt_ref_, cM, cD, cK, stream, error, transfer_audit)) {
            return false;
        }
        reference_has_krot_ = krot_avail;
        krot_dirty_ = false;
        k_dirty_ = false;
        if (!run_direct_solve_device(d_b, d_x, stream, error) ||
            !certify_solution(d_b, d_x, cM, cD, cK, krot_avail, stream, transfer_audit, out_result, error) ||
            !refine_direct_solution()) {
            return false;
        }
        if (!out_result.converged) {
            // Dynamic RBM pin or stiffness-sign change can invalidate stale refactorization pivots;
            // retry once with full CUDSS_PHASE_FACTORIZATION before failing closed.
            error.clear();
            if (!refactorize(dt_s > 0.0 ? dt_s : dt_ref_, cM, cD, cK, stream, error, transfer_audit,
                             /*force_full_factorization=*/true) ||
                !run_direct_solve_device(d_b, d_x, stream, error) ||
                !certify_solution(d_b, d_x, cM, cD, cK, krot_avail, stream, transfer_audit, out_result, error) ||
                !refine_direct_solution()) {
                return false;
            }
        }
        if (workspace_phase_ == WorkspacePhase::WarmSolve) {
            workspace_phase_ = WorkspacePhase::ReusedSolve;
        }
        out_result.triggered_refactor = true;
        if (!out_result.converged && error.empty()) {
            std::ostringstream oss;
            oss << "GpuElasticCudssSolver (symmetric indefinite) failed to converge after refactorization (rel_res="
                << out_result.true_rel_residual << ", abs_res=" << out_result.true_abs_residual << ")";
            error = oss.str();
        }
        return out_result.converged;
    }

    // cK can be of order dt^2. An absolute tolerance here aliases distinct time steps.
    if (!force_pcg && !use_krot && !reference_has_krot_ && !k_dirty_ &&
        cM == cM_ref_ && cD == cD_ref_ && cK == cK_ref_) {
        if (!run_direct_solve_device(d_b, d_x, stream, error) ||
            !certify_solution(d_b, d_x, cM, cD, cK, use_krot, stream, transfer_audit, out_result, error) ||
            !refine_direct_solution()) return false;
        if (out_result.converged) return true;
    }

    // Assemble updated K_tilde on GPU (zero H2D!)
    if (!assemble_effective_matrix(cM, cD, cK, use_krot, stream, error)) {
        return false;
    }

    // Determine PCG iteration budget based on dt / dt_ref ratio (04 §2.3 & 06 §3.1)
    const double dt_ratio = (dt_ref_ > 0.0 && dt_s > 0.0) ? (dt_s / dt_ref_) : 1.0;
    uint32_t budget = config_.max_frozen_pcg_iters;
    if (dt_ratio < config_.dt_refactor_min_ratio || dt_ratio > config_.dt_refactor_max_ratio) {
        budget = std::max<uint32_t>(24u, 2u * config_.max_frozen_pcg_iters);
    }

    if (!run_frozen_pcg_device(
            d_b, d_x, has_initial_guess, budget, record_history,
            stream, transfer_audit, out_result, error)) {
        return false;
    }

    if (out_result.converged && !certify_solution(
            d_b, d_x, cM, cD, cK, use_krot, stream, transfer_audit, out_result, error)) return false;

    if (!out_result.converged) {
        if (!refactorize(dt_s > 0.0 ? dt_s : dt_ref_, cM, cD, cK, stream, error, transfer_audit)) return false;
        reference_has_krot_ = use_krot;
        if (!run_direct_solve_device(d_b, d_x, stream, error) ||
            !certify_solution(d_b, d_x, cM, cD, cK, use_krot, stream, transfer_audit, out_result, error) ||
            !refine_direct_solution()) return false;
        if (workspace_phase_ == WorkspacePhase::WarmSolve) workspace_phase_ = WorkspacePhase::ReusedSolve;
        out_result.triggered_refactor = true;
    }

    if (!out_result.converged && error.empty()) {
        std::ostringstream oss;
        oss << "GpuElasticCudssSolver failed to converge after refactorization (rel_res="
            << out_result.true_rel_residual << ", abs_res=" << out_result.true_abs_residual << ")";
        error = oss.str();
    }
    return out_result.converged;
}

#endif // FULLMAG_HAS_CUDA_RUNTIME

} // namespace fullmag::fem
