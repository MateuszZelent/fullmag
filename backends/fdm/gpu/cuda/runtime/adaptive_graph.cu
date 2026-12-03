#include "context.hpp"
#include "../elastodynamics/elastodynamics_gpu.hpp"
#include "adaptive_controller.cuh"
#include "../integrators/fsal_policy.hpp"

#include <cuda_runtime.h>

#include <cmath>

namespace fullmag {
namespace fdm {

extern void set_cuda_error(Context &ctx, const char *operation, cudaError_t err);

namespace {

static cudaError_t add_graph_node_compat(
    cudaGraphNode_t *graph_node,
    cudaGraph_t graph,
    const cudaGraphNode_t *dependencies,
    size_t dependency_count,
    cudaGraphNodeParams *params)
{
#if CUDART_VERSION >= 13000
    return cudaGraphAddNode(
        graph_node, graph, dependencies, nullptr, dependency_count, params);
#else
    return cudaGraphAddNode(
        graph_node, graph, dependencies, dependency_count, params);
#endif
}

template <typename Scalar>
__global__ void copy_vector_field_graph_kernel(
    Scalar * __restrict__ dst_x,
    Scalar * __restrict__ dst_y,
    Scalar * __restrict__ dst_z,
    const Scalar * __restrict__ src_x,
    const Scalar * __restrict__ src_y,
    const Scalar * __restrict__ src_z,
    int n)
{
    int idx = blockIdx.x * blockDim.x + threadIdx.x;
    if (idx >= n) return;
    dst_x[idx] = src_x[idx];
    dst_y[idx] = src_y[idx];
    dst_z[idx] = src_z[idx];
}

__global__ void initialize_adaptive_batch_state_kernel(
    AdaptiveDeviceControl *control_out,
    AdaptiveDeviceControl initial_control,
    AdaptiveDeviceBatchState *batch_out,
    AdaptiveDeviceBatchState initial_batch)
{
    if (blockIdx.x == 0 && threadIdx.x == 0) {
        *control_out = initial_control;
        *batch_out = initial_batch;
    }
}

__device__ __forceinline__ bool prepare_adaptive_step_device(
    AdaptiveDeviceControl *control,
    AdaptiveDeviceBatchState *batch)
{
    if (control == nullptr || batch == nullptr || batch->failed != 0 ||
        batch->accepted_count >= batch->max_steps ||
        !(batch->current_time < batch->target_time)) {
        if (batch != nullptr) batch->active_step = 0;
        return false;
    }
    const double remaining = batch->target_time - batch->current_time;
    if (!(remaining > 0.0) || !isfinite(remaining) ||
        !(control->dt_candidate > 0.0) || !isfinite(control->dt_candidate)) {
        batch->failed = 1;
        batch->terminal_reason = ADAPTIVE_DEVICE_REASON_INVALID_TIMESTEP;
        batch->active_step = 0;
        return false;
    }
    const double endpoint_scale = fmax(
        fabs(control->dt_candidate), fabs(remaining));
    const bool same_endpoint_within_roundoff =
        fabs(remaining - control->dt_candidate) <=
            endpoint_scale * ADAPTIVE_DT_MIN_ULP_FACTOR;
    if (!same_endpoint_within_roundoff) {
        control->dt_candidate = fmin(control->dt_candidate, remaining);
    }
    control->error = 0.0;
    control->ratio = 1.0;
    control->dt_attempt = 0.0;
    control->decision = ADAPTIVE_DEVICE_DECISION_RETRY;
    control->reason = ADAPTIVE_DEVICE_REASON_ERROR_ABOVE_TOLERANCE;
    control->attempt_index = 0;
    control->next_rejected_attempts = 0;
    batch->active_step = 1;
    return true;
}

__global__ void reset_adaptive_loop_condition_kernel(
    cudaGraphConditionalHandle loop_handle,
    AdaptiveDeviceControl *control,
    AdaptiveDeviceBatchState *batch)
{
    if (!prepare_adaptive_step_device(control, batch)) {
        cudaGraphSetConditional(loop_handle, 0U);
        return;
    }
    cudaGraphSetConditional(loop_handle, 1U);
}

__global__ void reset_adaptive_loop_condition_fsal_kernel(
    cudaGraphConditionalHandle step_active_handle,
    cudaGraphConditionalHandle fsal_copy_handle,
    cudaGraphConditionalHandle k1_compute_handle,
    cudaGraphConditionalHandle loop_handle,
    AdaptiveDeviceControl *control,
    AdaptiveDeviceBatchState *batch)
{
    if (!prepare_adaptive_step_device(control, batch)) {
        cudaGraphSetConditional(step_active_handle, 0U);
        cudaGraphSetConditional(fsal_copy_handle, 0U);
        cudaGraphSetConditional(k1_compute_handle, 0U);
        cudaGraphSetConditional(loop_handle, 0U);
        return;
    }
    const bool fsal_valid = adaptive_batch_fsal_valid(batch->reserved0);
    uint32_t fsal_reuses = adaptive_batch_fsal_reuse_count(batch->reserved0);
    uint32_t k1_evals = adaptive_batch_k1_eval_count(batch->reserved0);
    cudaGraphSetConditional(step_active_handle, 1U);
    if (fsal_valid) {
        if (fsal_reuses < ADAPTIVE_BATCH_FSAL_REUSE_MASK) ++fsal_reuses;
        cudaGraphSetConditional(fsal_copy_handle, 1U);
        cudaGraphSetConditional(k1_compute_handle, 0U);
    } else {
        if (k1_evals < ADAPTIVE_BATCH_K1_EVAL_MASK) ++k1_evals;
        cudaGraphSetConditional(fsal_copy_handle, 0U);
        cudaGraphSetConditional(k1_compute_handle, 1U);
    }
    batch->reserved0 = adaptive_batch_pack_fsal_state(
        fsal_valid, fsal_reuses, k1_evals);
    cudaGraphSetConditional(loop_handle, 1U);
}

__global__ void finalize_adaptive_accepted_step_kernel(
    AdaptiveDeviceControl *control,
    AdaptiveDeviceBatchState *batch,
    AdaptiveDeviceControl *accepted_steps)
{
    if (control == nullptr || batch == nullptr || accepted_steps == nullptr ||
        batch->active_step == 0) {
        return;
    }
    batch->active_step = 0;
    const uint32_t fsal_reuses = adaptive_batch_fsal_reuse_count(batch->reserved0);
    const uint32_t k1_evals = adaptive_batch_k1_eval_count(batch->reserved0);
    if (control->decision != ADAPTIVE_DEVICE_DECISION_ACCEPTED) {
        if (batch->accepted_count < batch->max_steps &&
            batch->accepted_count < ADAPTIVE_ACCEPTED_BATCH_CAPACITY) {
            accepted_steps[batch->accepted_count] = *control;
        }
        batch->failed = 1;
        batch->terminal_reason = control->reason;
        batch->reserved0 = adaptive_batch_pack_fsal_state(
            false, fsal_reuses, k1_evals);
        return;
    }
    const uint32_t index = batch->accepted_count;
    if (index >= batch->max_steps ||
        index >= ADAPTIVE_ACCEPTED_BATCH_CAPACITY) {
        batch->failed = 1;
        batch->terminal_reason = ADAPTIVE_DEVICE_REASON_RETRY_LIMIT_EXHAUSTED;
        batch->reserved0 = adaptive_batch_pack_fsal_state(
            false, fsal_reuses, k1_evals);
        return;
    }
    accepted_steps[index] = *control;
    batch->current_time += control->dt_attempt;
    batch->accepted_count = index + 1;
    // Stage 7/4 wrote F(y_end) into k_fsal on acceptance, so the next step in
    // this batch can reuse k_fsal directly on device without recomputing k1.
    batch->reserved0 = adaptive_batch_pack_fsal_state(
        true, fsal_reuses, k1_evals);
}

bool graph_ok(Context &ctx, const char *operation, cudaError_t error) {
    if (error == cudaSuccess) return true;
    set_cuda_error(ctx, operation, error);
    return false;
}

bool add_copy_vector_field_node(
    Context &ctx,
    cudaGraph_t target_graph,
    DeviceVectorField &dst,
    const DeviceVectorField &src,
    const char *label)
{
    if (dst.x == nullptr || dst.y == nullptr || dst.z == nullptr ||
        src.x == nullptr || src.y == nullptr || src.z == nullptr ||
        ctx.cell_count == 0) {
        return true;
    }
    int n = static_cast<int>(ctx.cell_count);
    const int grid = (n + 255) / 256;
    cudaKernelNodeParams params{};
    params.gridDim = dim3(static_cast<unsigned int>(grid), 1, 1);
    params.blockDim = dim3(256, 1, 1);
    cudaGraphNode_t node = nullptr;
    if (ctx.precision == FULLMAG_FDM_PRECISION_DOUBLE) {
        auto *dx = static_cast<double *>(dst.x);
        auto *dy = static_cast<double *>(dst.y);
        auto *dz = static_cast<double *>(dst.z);
        auto *sx = static_cast<const double *>(src.x);
        auto *sy = static_cast<const double *>(src.y);
        auto *sz = static_cast<const double *>(src.z);
        void *args[] = {&dx, &dy, &dz, &sx, &sy, &sz, &n};
        params.func = reinterpret_cast<void *>(copy_vector_field_graph_kernel<double>);
        params.kernelParams = args;
        return graph_ok(
            ctx, label,
            cudaGraphAddKernelNode(&node, target_graph, nullptr, 0, &params));
    }
    auto *dx = static_cast<float *>(dst.x);
    auto *dy = static_cast<float *>(dst.y);
    auto *dz = static_cast<float *>(dst.z);
    auto *sx = static_cast<const float *>(src.x);
    auto *sy = static_cast<const float *>(src.y);
    auto *sz = static_cast<const float *>(src.z);
    void *args[] = {&dx, &dy, &dz, &sx, &sy, &sz, &n};
    params.func = reinterpret_cast<void *>(copy_vector_field_graph_kernel<float>);
    params.kernelParams = args;
    return graph_ok(
        ctx, label,
        cudaGraphAddKernelNode(&node, target_graph, nullptr, 0, &params));
}

bool begin_adaptive_step_graph_build_impl(
    Context &ctx,
    cudaGraph_t &conditional_body,
    cudaGraph_t *k1_body_out,
    bool with_fsal_k1_stage)
{
    const bool is_recapture = ctx.adaptive_step_graph_exec != nullptr;
    context_destroy_adaptive_step_graph(ctx);
    ctx.adaptive_graph_build_is_recapture = is_recapture;
    ctx.adaptive_graph_has_k1_stage = with_fsal_k1_stage;
    if (!graph_ok(
            ctx,
            "cudaGraphCreate(adaptive_step)",
            cudaGraphCreate(&ctx.adaptive_step_graph, 0))) {
        return false;
    }
    if (!graph_ok(
            ctx,
            "cudaGraphConditionalHandleCreate(adaptive_step)",
            cudaGraphConditionalHandleCreate(
                &ctx.adaptive_loop_handle,
                ctx.adaptive_step_graph,
                0,
                0))) {
        context_destroy_adaptive_step_graph(ctx);
        return false;
    }

    cudaGraphNode_t reset_node = nullptr;
    cudaGraphNode_t while_deps[2] = {nullptr, nullptr};
    size_t while_dep_count = 0;

    if (with_fsal_k1_stage) {
        if (!graph_ok(
                ctx,
                "cudaGraphConditionalHandleCreate(adaptive_step_active)",
                cudaGraphConditionalHandleCreate(
                    &ctx.adaptive_step_active_handle,
                    ctx.adaptive_step_graph,
                    0,
                    0)) ||
            !graph_ok(
                ctx,
                "cudaGraphConditionalHandleCreate(adaptive_fsal_copy)",
                cudaGraphConditionalHandleCreate(
                    &ctx.adaptive_fsal_copy_handle,
                    ctx.adaptive_step_graph,
                    0,
                    0)) ||
            !graph_ok(
                ctx,
                "cudaGraphConditionalHandleCreate(adaptive_k1_compute)",
                cudaGraphConditionalHandleCreate(
                    &ctx.adaptive_k1_compute_handle,
                    ctx.adaptive_step_graph,
                    0,
                    0))) {
            context_destroy_adaptive_step_graph(ctx);
            return false;
        }

        cudaKernelNodeParams reset_params{};
        void *reset_arguments[] = {
            &ctx.adaptive_step_active_handle,
            &ctx.adaptive_fsal_copy_handle,
            &ctx.adaptive_k1_compute_handle,
            &ctx.adaptive_loop_handle,
            &ctx.adaptive_policy_scratch,
            &ctx.adaptive_batch_state};
        reset_params.func = reinterpret_cast<void *>(
            reset_adaptive_loop_condition_fsal_kernel);
        reset_params.gridDim = dim3(1, 1, 1);
        reset_params.blockDim = dim3(1, 1, 1);
        reset_params.kernelParams = reset_arguments;
        if (!graph_ok(
                ctx,
                "cudaGraphAddKernelNode(adaptive_loop_reset_fsal)",
                cudaGraphAddKernelNode(
                    &reset_node,
                    ctx.adaptive_step_graph,
                    nullptr,
                    0,
                    &reset_params))) {
            context_destroy_adaptive_step_graph(ctx);
            return false;
        }

        // Snapshot tmp <- m ONLY when this step is active (current_time < target_time && !failed).
        cudaGraphNodeParams snapshot_if_params{};
        snapshot_if_params.type = cudaGraphNodeTypeConditional;
        snapshot_if_params.conditional.handle = ctx.adaptive_step_active_handle;
        snapshot_if_params.conditional.type = cudaGraphCondTypeIf;
        snapshot_if_params.conditional.size = 1;
        cudaGraphNode_t snapshot_if_node = nullptr;
        if (!graph_ok(
                ctx,
                "cudaGraphAddNode(adaptive_snapshot_if)",
                add_graph_node_compat(
                    &snapshot_if_node,
                    ctx.adaptive_step_graph,
                    &reset_node,
                    1,
                    &snapshot_if_params))) {
            context_destroy_adaptive_step_graph(ctx);
            return false;
        }
        if (!add_copy_vector_field_node(
                ctx,
                snapshot_if_params.conditional.phGraph_out[0],
                ctx.tmp,
                ctx.m,
                "cudaGraphAddKernelNode(adaptive_snapshot_copy)")) {
            context_destroy_adaptive_step_graph(ctx);
            return false;
        }

        // Reuse k_fsal -> k1 when valid (skips Stage 1 RHS on consecutive steps).
        cudaGraphNodeParams fsal_if_params{};
        fsal_if_params.type = cudaGraphNodeTypeConditional;
        fsal_if_params.conditional.handle = ctx.adaptive_fsal_copy_handle;
        fsal_if_params.conditional.type = cudaGraphCondTypeIf;
        fsal_if_params.conditional.size = 1;
        cudaGraphNode_t fsal_if_node = nullptr;
        if (!graph_ok(
                ctx,
                "cudaGraphAddNode(adaptive_fsal_copy_if)",
                add_graph_node_compat(
                    &fsal_if_node,
                    ctx.adaptive_step_graph,
                    &snapshot_if_node,
                    1,
                    &fsal_if_params))) {
            context_destroy_adaptive_step_graph(ctx);
            return false;
        }
        if (!add_copy_vector_field_node(
                ctx,
                fsal_if_params.conditional.phGraph_out[0],
                ctx.k1,
                ctx.k_fsal,
                "cudaGraphAddKernelNode(adaptive_fsal_copy)")) {
            context_destroy_adaptive_step_graph(ctx);
            return false;
        }

        // Otherwise compute Stage 1 k1 ONCE before the retry WHILE loop.
        cudaGraphNodeParams k1_if_params{};
        k1_if_params.type = cudaGraphNodeTypeConditional;
        k1_if_params.conditional.handle = ctx.adaptive_k1_compute_handle;
        k1_if_params.conditional.type = cudaGraphCondTypeIf;
        k1_if_params.conditional.size = 1;
        cudaGraphNode_t k1_if_node = nullptr;
        if (!graph_ok(
                ctx,
                "cudaGraphAddNode(adaptive_k1_compute_if)",
                add_graph_node_compat(
                    &k1_if_node,
                    ctx.adaptive_step_graph,
                    &snapshot_if_node,
                    1,
                    &k1_if_params))) {
            context_destroy_adaptive_step_graph(ctx);
            return false;
        }
        ctx.adaptive_step_graph_k1_body = k1_if_params.conditional.phGraph_out[0];
        if (k1_body_out != nullptr) *k1_body_out = ctx.adaptive_step_graph_k1_body;

        while_deps[0] = fsal_if_node;
        while_deps[1] = k1_if_node;
        while_dep_count = 2;
    } else {
        cudaKernelNodeParams reset_params{};
        void *reset_arguments[] = {
            &ctx.adaptive_loop_handle,
            &ctx.adaptive_policy_scratch,
            &ctx.adaptive_batch_state};
        reset_params.func = reinterpret_cast<void *>(
            reset_adaptive_loop_condition_kernel);
        reset_params.gridDim = dim3(1, 1, 1);
        reset_params.blockDim = dim3(1, 1, 1);
        reset_params.kernelParams = reset_arguments;
        if (!graph_ok(
                ctx,
                "cudaGraphAddKernelNode(adaptive_loop_reset)",
                cudaGraphAddKernelNode(
                    &reset_node,
                    ctx.adaptive_step_graph,
                    nullptr,
                    0,
                    &reset_params))) {
            context_destroy_adaptive_step_graph(ctx);
            return false;
        }
        while_deps[0] = reset_node;
        while_dep_count = 1;
    }

    cudaGraphNodeParams conditional_params{};
    conditional_params.type = cudaGraphNodeTypeConditional;
    conditional_params.conditional.handle = ctx.adaptive_loop_handle;
    conditional_params.conditional.type = cudaGraphCondTypeWhile;
    conditional_params.conditional.size = 1;
    cudaGraphNode_t conditional_node = nullptr;
    if (!graph_ok(
            ctx,
            "cudaGraphAddNode(adaptive_while)",
            add_graph_node_compat(
                &conditional_node,
                ctx.adaptive_step_graph,
                while_deps,
                while_dep_count,
                &conditional_params))) {
        context_destroy_adaptive_step_graph(ctx);
        return false;
    }
    ctx.adaptive_step_graph_body =
        conditional_params.conditional.phGraph_out[0];
    conditional_body = ctx.adaptive_step_graph_body;
    cudaKernelNodeParams finalize_params{};
    void *finalize_arguments[] = {
        &ctx.adaptive_policy_scratch,
        &ctx.adaptive_batch_state,
        &ctx.adaptive_accepted_batch};
    finalize_params.func = reinterpret_cast<void *>(
        finalize_adaptive_accepted_step_kernel);
    finalize_params.gridDim = dim3(1, 1, 1);
    finalize_params.blockDim = dim3(1, 1, 1);
    finalize_params.kernelParams = finalize_arguments;
    cudaGraphNode_t finalize_node = nullptr;
    if (!graph_ok(
            ctx,
            "cudaGraphAddKernelNode(adaptive_step_finalize)",
            cudaGraphAddKernelNode(
                &finalize_node,
                ctx.adaptive_step_graph,
                &conditional_node,
                1,
                &finalize_params))) {
        context_destroy_adaptive_step_graph(ctx);
        return false;
    }
    if (!graph_ok(
            ctx,
            "cudaStreamCreateWithFlags(adaptive_graph_capture)",
            cudaStreamCreateWithFlags(
                &ctx.adaptive_graph_capture_stream,
                cudaStreamNonBlocking))) {
        context_destroy_adaptive_step_graph(ctx);
        return false;
    }
    return true;
}

} // namespace

void context_destroy_adaptive_step_graph(Context &ctx) {
    if (ctx.adaptive_step_graph_exec != nullptr) {
        cudaGraphExecDestroy(ctx.adaptive_step_graph_exec);
        ctx.adaptive_step_graph_exec = nullptr;
    }
    if (ctx.adaptive_step_graph != nullptr) {
        cudaGraphDestroy(ctx.adaptive_step_graph);
        ctx.adaptive_step_graph = nullptr;
    }
    if (ctx.adaptive_graph_capture_stream != nullptr) {
        cudaStreamDestroy(ctx.adaptive_graph_capture_stream);
        ctx.adaptive_graph_capture_stream = nullptr;
    }
    ctx.adaptive_graph_capture_active = false;
    ctx.adaptive_graph_has_k1_stage = false;
    ctx.adaptive_step_graph_body = nullptr;
    ctx.adaptive_step_graph_k1_body = nullptr;
    ctx.adaptive_step_active_handle = {};
    ctx.adaptive_fsal_copy_handle = {};
    ctx.adaptive_k1_compute_handle = {};
    ctx.adaptive_loop_handle = {};
    ctx.adaptive_graph_integrator = 0;
    ctx.adaptive_graph_precision = 0;
    ctx.adaptive_graph_source_revision = 0;
    ctx.adaptive_graph_field_revision = 0;
    ctx.adaptive_graph_transport_revision = 0;
    ctx.adaptive_graph_projection_policy_identity = 0;
    ctx.adaptive_graph_build_is_recapture = false;
    context_clear_local_pipeline_graph_template(ctx);
}

bool context_begin_adaptive_step_graph_build(
    Context &ctx,
    cudaGraph_t &conditional_body)
{
    return begin_adaptive_step_graph_build_impl(
        ctx, conditional_body, nullptr, false);
}

bool context_adaptive_step_graph_key_matches(
    const Context &ctx,
    uint32_t integrator,
    uint32_t precision)
{
    return ctx.adaptive_step_graph_exec != nullptr &&
        ctx.adaptive_graph_integrator == integrator &&
        ctx.adaptive_graph_precision == precision &&
        ctx.adaptive_graph_source_revision == ctx.rhs_source_revision &&
        ctx.adaptive_graph_field_revision == ctx.rhs_field_revision &&
        ctx.adaptive_graph_transport_revision == ctx.rhs_transport_revision &&
        ctx.adaptive_graph_projection_policy_identity ==
            ctx.projection_policy_identity;
}

bool context_adaptive_step_graph_configuration_supported(Context &ctx) {
    if (ctx.elasto_ws != nullptr || ctx.has_elastodynamics_v1) {
        ctx.last_error = "adaptive_device_loop_elastodynamics_unsupported";
        return false;
    }
    if (ctx.temperature > 0.0) {
        ctx.last_error = "adaptive_device_loop_thermal_unsupported";
        return false;
    }
    if (ctx.has_oersted_field && ctx.oersted_time_dep_kind != 0) {
        ctx.last_error = "adaptive_device_loop_dynamic_oersted_unsupported";
        return false;
    }
    // Captured stage times are baked into the graph and its key carries no
    // time, so a time-dependent drive would be evaluated at a frozen time.
    if (ctx.regional_field_drive_time_dependent) {
        ctx.last_error = "adaptive_device_loop_time_dependent_regional_drive_unsupported";
        return false;
    }
    if (!ctx.slonczewski_time_program.empty()) {
        ctx.last_error = "adaptive_device_loop_slonczewski_time_expression_unsupported";
        return false;
    }
    if (ctx.gpu_transport_rhs.active) {
        ctx.last_error = "adaptive_device_loop_gpu_transport_unsupported";
        return false;
    }
    if (ctx.gpu_transport_test_force_adaptive_retry) {
        ctx.last_error = "adaptive_device_loop_host_fault_injection_unsupported";
        return false;
    }
    return true;
}

bool context_begin_adaptive_step_graph_body_capture(
    Context &ctx,
    cudaStream_t &capture_stream)
{
    cudaGraph_t conditional_body = nullptr;
    if (!context_begin_adaptive_step_graph_build(ctx, conditional_body)) {
        return false;
    }
    capture_stream = ctx.adaptive_graph_capture_stream;
    const cudaError_t error = cudaStreamBeginCaptureToGraph(
        capture_stream,
        conditional_body,
        nullptr,
        nullptr,
        0,
        cudaStreamCaptureModeRelaxed);
    if (!graph_ok(
            ctx,
            "cudaStreamBeginCaptureToGraph(adaptive_step)",
            error)) {
        context_destroy_adaptive_step_graph(ctx);
        return false;
    }
    context_begin_local_pipeline_graph_capture(ctx);
    ctx.adaptive_graph_capture_active = true;
    return true;
}

bool context_begin_adaptive_step_graph_fsal_capture(
    Context &ctx,
    cudaStream_t &capture_stream)
{
    cudaGraph_t conditional_body = nullptr;
    cudaGraph_t k1_body = nullptr;
    if (!begin_adaptive_step_graph_build_impl(
            ctx, conditional_body, &k1_body, true)) {
        return false;
    }
    capture_stream = ctx.adaptive_graph_capture_stream;
    const cudaError_t error = cudaStreamBeginCaptureToGraph(
        capture_stream,
        k1_body,
        nullptr,
        nullptr,
        0,
        cudaStreamCaptureModeRelaxed);
    if (!graph_ok(
            ctx,
            "cudaStreamBeginCaptureToGraph(adaptive_step_k1)",
            error)) {
        context_destroy_adaptive_step_graph(ctx);
        return false;
    }
    context_begin_local_pipeline_graph_capture(ctx);
    ctx.adaptive_graph_capture_active = true;
    return true;
}

bool context_switch_adaptive_step_graph_to_attempt_capture(
    Context &ctx,
    cudaStream_t capture_stream,
    bool k1_enqueued)
{
    const cudaError_t end_error = cudaStreamEndCapture(capture_stream, nullptr);
    ctx.adaptive_graph_capture_active = false;
    if (end_error != cudaSuccess || !k1_enqueued) {
        if (end_error != cudaSuccess) {
            set_cuda_error(ctx, "cudaStreamEndCapture(adaptive_step_k1)", end_error);
        } else if (ctx.last_error.empty()) {
            ctx.last_error = "adaptive_step_graph_k1_capture_failed";
        }
        context_destroy_adaptive_step_graph(ctx);
        return false;
    }
    if (!context_finish_local_pipeline_graph_k1_capture(ctx)) {
        if (ctx.last_error.empty()) {
            ctx.last_error = "adaptive_step_graph_local_pipeline_accounting_failed";
        }
        context_destroy_adaptive_step_graph(ctx);
        return false;
    }
    const cudaError_t begin_error = cudaStreamBeginCaptureToGraph(
        capture_stream,
        ctx.adaptive_step_graph_body,
        nullptr,
        nullptr,
        0,
        cudaStreamCaptureModeRelaxed);
    if (!graph_ok(
            ctx,
            "cudaStreamBeginCaptureToGraph(adaptive_step_attempt)",
            begin_error)) {
        context_destroy_adaptive_step_graph(ctx);
        return false;
    }
    ctx.adaptive_graph_capture_active = true;
    return true;
}

bool context_finish_adaptive_step_graph_body_capture(
    Context &ctx,
    cudaStream_t capture_stream,
    bool body_enqueued,
    uint32_t integrator,
    uint32_t precision)
{
    const cudaError_t error = cudaStreamEndCapture(capture_stream, nullptr);
    ctx.adaptive_graph_capture_active = false;
    if (error != cudaSuccess || !body_enqueued) {
        if (error != cudaSuccess) {
            set_cuda_error(ctx, "cudaStreamEndCapture(adaptive_step)", error);
        } else if (ctx.last_error.empty()) {
            ctx.last_error = "adaptive_step_graph_body_capture_failed";
        }
        context_destroy_adaptive_step_graph(ctx);
        return false;
    }
    if (!context_finish_local_pipeline_graph_capture(ctx)) {
        if (ctx.last_error.empty()) {
            ctx.last_error = "adaptive_step_graph_local_pipeline_accounting_failed";
        }
        context_destroy_adaptive_step_graph(ctx);
        return false;
    }
    if (!context_finish_adaptive_step_graph_build(ctx)) {
        context_destroy_adaptive_step_graph(ctx);
        return false;
    }
    ctx.adaptive_graph_integrator = integrator;
    ctx.adaptive_graph_precision = precision;
    ctx.adaptive_graph_source_revision = ctx.rhs_source_revision;
    ctx.adaptive_graph_field_revision = ctx.rhs_field_revision;
    ctx.adaptive_graph_transport_revision = ctx.rhs_transport_revision;
    ctx.adaptive_graph_projection_policy_identity =
        ctx.projection_policy_identity;
    return true;
}

const char *adaptive_device_terminal_reason(uint32_t reason) {
    switch (reason) {
        case ADAPTIVE_DEVICE_REASON_DT_MIN_EXHAUSTED:
            return "dt_min_exhausted";
        case ADAPTIVE_DEVICE_REASON_INVALID_TIMESTEP:
            return "invalid_timestep";
        case ADAPTIVE_DEVICE_REASON_INVALID_CURRENT_ERROR:
            return "invalid_current_error";
        case ADAPTIVE_DEVICE_REASON_INVALID_PREVIOUS_ERROR:
            return "invalid_previous_error";
        case ADAPTIVE_DEVICE_REASON_RETRY_LIMIT_EXHAUSTED:
            return "retry_limit_exhausted";
        default:
            return "invalid_adaptive_device_loop_terminal_reason";
    }
}

bool context_attach_adaptive_step_graph_body(
    Context &ctx,
    cudaGraph_t captured_body)
{
    if (ctx.adaptive_step_graph_body == nullptr || captured_body == nullptr) {
        ctx.last_error = "adaptive_step_graph_body_unavailable";
        return false;
    }
    cudaGraphNode_t child_node = nullptr;
    return graph_ok(
        ctx,
        "cudaGraphAddChildGraphNode(adaptive_attempt)",
        cudaGraphAddChildGraphNode(
            &child_node,
            ctx.adaptive_step_graph_body,
            nullptr,
            0,
            captured_body));
}

bool context_finish_adaptive_step_graph_build(Context &ctx) {
    if (ctx.adaptive_step_graph == nullptr) {
        ctx.last_error = "adaptive_step_graph_unavailable";
        return false;
    }
    if (!graph_ok(
            ctx,
            "cudaGraphInstantiate(adaptive_step)",
            cudaGraphInstantiate(
                &ctx.adaptive_step_graph_exec,
                ctx.adaptive_step_graph,
                0))) {
        context_destroy_adaptive_step_graph(ctx);
        return false;
    }
    context_record_adaptive_execution_counter(
        ctx, ctx.adaptive_graph_build_count);
    if (ctx.adaptive_graph_build_is_recapture) {
        context_record_adaptive_execution_counter(
            ctx, ctx.adaptive_graph_recapture_count);
    }
    context_commit_local_pipeline_graph_template(ctx);
    ctx.adaptive_graph_build_is_recapture = false;
    return true;
}

bool context_launch_adaptive_step_graph(
    Context &ctx,
    const AdaptiveDeviceControl &initial_control,
    AdaptiveDeviceControl &terminal_control)
{
    uint32_t accepted_step_count = 0;
    if (!context_launch_adaptive_step_graph_batch(
            ctx,
            initial_control,
            ctx.current_time,
            ctx.current_time + initial_control.dt_candidate,
            1,
            &terminal_control,
            1,
            accepted_step_count)) {
        return false;
    }
    if (accepted_step_count == 0 &&
        terminal_control.decision == ADAPTIVE_DEVICE_DECISION_FAILED) {
        return true;
    }
    if (accepted_step_count != 1) {
        ctx.last_error = "adaptive_step_graph_single_step_not_accepted";
        return false;
    }
    return true;
}

bool context_launch_adaptive_step_graph_batch(
    Context &ctx,
    const AdaptiveDeviceControl &initial_control,
    double current_time,
    double target_time,
    uint32_t max_steps,
    AdaptiveDeviceControl *accepted_steps,
    uint32_t accepted_steps_capacity,
    uint32_t &accepted_step_count)
{
    accepted_step_count = 0;
    if (ctx.adaptive_step_graph_exec == nullptr ||
        ctx.adaptive_policy_scratch == nullptr ||
        ctx.adaptive_batch_state == nullptr ||
        ctx.adaptive_accepted_batch == nullptr) {
        ctx.last_error = "adaptive_step_graph_not_ready";
        return false;
    }
    if (accepted_steps == nullptr || max_steps == 0 ||
        max_steps > ADAPTIVE_ACCEPTED_BATCH_CAPACITY ||
        accepted_steps_capacity < max_steps || !isfinite(current_time) ||
        !isfinite(target_time) || !(target_time > current_time)) {
        ctx.last_error = "adaptive_step_graph_batch_invalid";
        return false;
    }
    const FsalReuseDecision initial_fsal = ctx.adaptive_graph_has_k1_stage
        ? rhs_allows_fsal_reuse(ctx, initial_control.dt_candidate)
        : FsalReuseDecision{false, FULLMAG_FDM_FSAL_INVALIDATION_CACHE_EMPTY};
    AdaptiveDeviceBatchState initial_batch{};
    initial_batch.current_time = current_time;
    initial_batch.target_time = target_time;
    initial_batch.max_steps = max_steps;
    initial_batch.reserved0 = adaptive_batch_pack_fsal_state(
        initial_fsal.allowed, 0U, 0U);
    initialize_adaptive_batch_state_kernel<<<1, 1, 0, nullptr>>>(
        ctx.adaptive_policy_scratch,
        initial_control,
        ctx.adaptive_batch_state,
        initial_batch);
    cudaError_t error = cudaGetLastError();
    if (!graph_ok(ctx, "initialize_adaptive_batch_state_kernel", error)) {
        return false;
    }
    const bool needs_host_snapshot = !ctx.adaptive_graph_has_k1_stage &&
        ctx.m.x != nullptr && ctx.m.y != nullptr &&
        ctx.m.z != nullptr && ctx.tmp.x != nullptr && ctx.tmp.y != nullptr &&
        ctx.tmp.z != nullptr && ctx.cell_count != 0;
    const size_t snapshot_bytes = static_cast<size_t>(ctx.cell_count) *
        (ctx.precision == FULLMAG_FDM_PRECISION_DOUBLE
            ? sizeof(double) : sizeof(float));
    for (uint32_t step = 0; step < max_steps; ++step) {
        if (needs_host_snapshot) {
            error = fullmag_fdm_receipt_cuda_memcpy_async(
                ctx, ctx.tmp.x, ctx.m.x, snapshot_bytes,
                cudaMemcpyDeviceToDevice, nullptr);
            if (error == cudaSuccess) {
                error = fullmag_fdm_receipt_cuda_memcpy_async(
                    ctx, ctx.tmp.y, ctx.m.y, snapshot_bytes,
                    cudaMemcpyDeviceToDevice, nullptr);
            }
            if (error == cudaSuccess) {
                error = fullmag_fdm_receipt_cuda_memcpy_async(
                    ctx, ctx.tmp.z, ctx.m.z, snapshot_bytes,
                    cudaMemcpyDeviceToDevice, nullptr);
            }
            if (!graph_ok(
                    ctx,
                    "cudaMemcpyAsync(adaptive_batch_snapshot)",
                    error)) {
                return false;
            }
        }
        error = cudaGraphLaunch(ctx.adaptive_step_graph_exec, nullptr);
        if (!graph_ok(ctx, "cudaGraphLaunch(adaptive_step)", error)) {
            return false;
        }
        context_record_adaptive_execution_counter(
            ctx, ctx.adaptive_graph_launch_count);
    }
    AdaptiveDeviceBatchState terminal_batch{};
    error = fullmag_fdm_receipt_cuda_memcpy_async(
        ctx,
        &terminal_batch,
        ctx.adaptive_batch_state,
        sizeof(terminal_batch),
        cudaMemcpyDeviceToHost,
        nullptr);
    if (!graph_ok(ctx, "cudaMemcpyAsync(adaptive_batch_state D2H)", error)) {
        return false;
    }
    error = fullmag_fdm_receipt_cuda_memcpy_async(
        ctx,
        accepted_steps,
        ctx.adaptive_accepted_batch,
        max_steps * sizeof(AdaptiveDeviceControl),
        cudaMemcpyDeviceToHost,
        nullptr);
    if (!graph_ok(ctx, "cudaMemcpyAsync(adaptive_batch_records D2H)", error)) {
        return false;
    }
    error = cudaStreamSynchronize(nullptr);
    if (!graph_ok(ctx, "cudaStreamSynchronize(adaptive_step)", error)) {
        return false;
    }
    context_record_adaptive_execution_counter(
        ctx,
        ctx.adaptive_terminal_control_d2h_bytes,
        sizeof(terminal_batch) +
            max_steps * sizeof(AdaptiveDeviceControl));
    context_record_adaptive_execution_counter(
        ctx, ctx.adaptive_terminal_control_host_sync_count);
    if (ctx.stats_mode != FULLMAG_FDM_STATS_FULL) {
        context_record_adaptive_execution_counter(
            ctx, ctx.adaptive_stats_none_host_sync_count);
    }
    uint64_t graph_attempt_executions = 0;
    const uint64_t record_count =
        static_cast<uint64_t>(terminal_batch.accepted_count) +
        (terminal_batch.failed != 0 ? UINT64_C(1) : UINT64_C(0));
    if (record_count <= max_steps && record_count <= accepted_steps_capacity) {
        for (uint64_t index = 0; index < record_count; ++index) {
            const uint64_t attempts =
                static_cast<uint64_t>(accepted_steps[index].attempt_index) + 1;
            if (graph_attempt_executions > UINT64_MAX - attempts) {
                ctx.local_pipeline_accounting_valid = false;
                graph_attempt_executions = 0;
                break;
            }
            graph_attempt_executions += attempts;
        }
    } else {
        ctx.local_pipeline_accounting_valid = false;
    }
    const uint32_t fsal_reuses =
        adaptive_batch_fsal_reuse_count(terminal_batch.reserved0);
    const uint32_t k1_evals =
        adaptive_batch_k1_eval_count(terminal_batch.reserved0);
    if (ctx.adaptive_graph_has_k1_stage && (fsal_reuses + k1_evals) > 0) {
        context_note_fsal_decision(ctx, initial_fsal);
        const uint32_t initial_reused = initial_fsal.allowed ? 1U : 0U;
        if (fsal_reuses > initial_reused) {
            ctx.step_fsal_reused = true;
            ctx.fsal_invalidation_reason = FULLMAG_FDM_FSAL_INVALIDATION_NONE;
            ctx.rhs_evaluations_saved +=
                static_cast<uint64_t>(fsal_reuses - initial_reused);
        }
    }
    if (graph_attempt_executions != 0) {
        context_record_local_pipeline_graph_attempts(
            ctx,
            graph_attempt_executions,
            ctx.adaptive_graph_has_k1_stage
                ? static_cast<uint64_t>(k1_evals)
                : UINT64_MAX);
    }
    accepted_step_count = terminal_batch.accepted_count;
    if (terminal_batch.failed != 0) {
        ctx.last_error = adaptive_device_terminal_reason(
            terminal_batch.terminal_reason);
    }
    if (accepted_step_count > max_steps ||
        (accepted_step_count == 0 && terminal_batch.failed == 0)) {
        ctx.last_error = "adaptive_step_graph_batch_empty_or_overflow";
        return false;
    }
    return true;
}

namespace elastodynamics {

/* Coupled elastodynamics transactional rollback graph (cudaGraphAddNode / zero hot-loop allocs).
 * Captures the D2D mechanical rollback (u_pre_step -> u, v_pre_step -> v) into an instantiated
 * CUDA graph during setup so rejected coupled adaptive DP45 steps can replay rollback atomically! */
bool context_ensure_coupled_elasto_rollback_graph(Context &ctx) {
    auto *ws = ctx.elasto_ws;
    if (ws == nullptr) return true;
    if (ws->coupled_graph_valid && ws->coupled_verlet_step_exec != nullptr) return true;

    if (ws->coupled_verlet_step_exec != nullptr) {
        cudaGraphExecDestroy(ws->coupled_verlet_step_exec);
        ws->coupled_verlet_step_exec = nullptr;
    }
    if (ws->coupled_verlet_step_graph != nullptr) {
        cudaGraphDestroy(ws->coupled_verlet_step_graph);
        ws->coupled_verlet_step_graph = nullptr;
    }

    cudaError_t err = cudaGraphCreate(&ws->coupled_verlet_step_graph, 0);
    if (!graph_ok(ctx, "cudaGraphCreate(coupled_elasto_rollback)", err)) return false;

    auto add_d2d_node = [&](void *dst, const void *src, size_t bytes, cudaGraphNode_t *node_out) -> bool {
        if (bytes == 0 || dst == nullptr || src == nullptr) return true;
        cudaGraphNodeParams params{};
        params.type = cudaGraphNodeTypeMemcpy;
        params.memcpy.copyParams.srcPtr = make_cudaPitchedPtr(const_cast<void *>(src), bytes, bytes, 1);
        params.memcpy.copyParams.dstPtr = make_cudaPitchedPtr(dst, bytes, bytes, 1);
        params.memcpy.copyParams.extent = make_cudaExtent(bytes, 1, 1);
        params.memcpy.copyParams.kind = cudaMemcpyDeviceToDevice;
        const cudaError_t e = add_graph_node_compat(
            node_out, ws->coupled_verlet_step_graph, nullptr, 0, &params);
        return graph_ok(ctx, "cudaGraphAddNode(coupled_elasto_rollback_d2d)", e);
    };

    cudaGraphNode_t n_ux = nullptr, n_uy = nullptr, n_uz = nullptr;
    cudaGraphNode_t n_vx = nullptr, n_vy = nullptr, n_vz = nullptr;
    if (!add_d2d_node(ws->u.x, ws->u_pre_step.x, ws->padded_fx_count * sizeof(double), &n_ux) ||
        !add_d2d_node(ws->u.y, ws->u_pre_step.y, ws->padded_fy_count * sizeof(double), &n_uy) ||
        !add_d2d_node(ws->u.z, ws->u_pre_step.z, ws->padded_fz_count * sizeof(double), &n_uz) ||
        !add_d2d_node(ws->v.x, ws->v_pre_step.x, ws->padded_fx_count * sizeof(double), &n_vx) ||
        !add_d2d_node(ws->v.y, ws->v_pre_step.y, ws->padded_fy_count * sizeof(double), &n_vy) ||
        !add_d2d_node(ws->v.z, ws->v_pre_step.z, ws->padded_fz_count * sizeof(double), &n_vz)) {
        cudaGraphDestroy(ws->coupled_verlet_step_graph);
        ws->coupled_verlet_step_graph = nullptr;
        return false;
    }

    err = cudaGraphInstantiate(&ws->coupled_verlet_step_exec, ws->coupled_verlet_step_graph, 0);
    if (!graph_ok(ctx, "cudaGraphInstantiate(coupled_elasto_rollback)", err)) {
        cudaGraphDestroy(ws->coupled_verlet_step_graph);
        ws->coupled_verlet_step_graph = nullptr;
        return false;
    }
    ws->coupled_graph_bound_ux = ws->u.x;
    ws->coupled_graph_bound_vx = ws->v.x;
    ws->coupled_graph_valid = true;
    return true;
}

bool context_launch_coupled_elasto_rollback_graph(Context &ctx, cudaStream_t stream) {
    auto *ws = ctx.elasto_ws;
    if (ws == nullptr || !ws->coupled_graph_valid || ws->coupled_verlet_step_exec == nullptr) {
        return false;
    }
    /* Realign ping-pong parity before overwriting u/v from pre-step snapshot */
    if (ws->u.x != ws->coupled_graph_bound_ux) {
        std::swap(ws->u, ws->u_next);
    }
    if (ws->v.x != ws->coupled_graph_bound_vx) {
        std::swap(ws->v, ws->v_next);
    }
    const cudaError_t err = cudaGraphLaunch(ws->coupled_verlet_step_exec, stream);
    if (!graph_ok(ctx, "cudaGraphLaunch(coupled_elasto_rollback)", err)) return false;
    ++ws->coupled_graph_launch_count;
    return true;
}

} // namespace elastodynamics

} // namespace fdm
} // namespace fullmag
