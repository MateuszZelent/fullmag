#pragma once

#include "fullmag/fdm/transport/gpu_abi_v1.h"

#include <cuda_runtime_api.h>

#include <array>
#include <cstdint>

namespace fullmag::fdm::gpu::transport::charge {

inline constexpr uint32_t kMaxAmgLevels = 16;

struct CudaFailurePolicy {
    uint32_t requested_boundary = 0;
    uint32_t failed_boundary = 0;
};

struct Buffers {
    uint8_t *active = nullptr;
    double *conductivity = nullptr;
    double *potential = nullptr;
    double *jx = nullptr;
    double *jy = nullptr;
    double *jz = nullptr;
    double *interface_from_trace_v = nullptr;
    double *interface_to_trace_v = nullptr;
    double *interface_delta_trace_v = nullptr;
    double *interface_charge_current_density = nullptr;
    uint64_t cells = 0;
    uint64_t jx_count = 0;
    uint64_t jy_count = 0;
    uint64_t jz_count = 0;
    uint64_t interface_count = 0;
};

struct PersistentStaging {
    uint8_t *device_digest = nullptr;
    uint32_t *device_validate_invalid = nullptr;
    uint32_t *device_seen_faces = nullptr;
    uint64_t seen_faces_capacity = 0;
    void *host_pinned = nullptr;
};

struct SolveWorkspace {
    double *r = nullptr;
    double *z = nullptr;
    double *p = nullptr;
    double *ap = nullptr;
    double *fine_tmp = nullptr;
    double *coarse_pool = nullptr;
    double *partials = nullptr;
    void *pcg_state = nullptr;
    uint32_t *device_gauge_invalid = nullptr;
    void *device_metrics = nullptr;
    uint64_t fine_capacity = 0;
    uint64_t coarse_pool_capacity = 0;
    uint64_t owned_bytes = 0;
};

struct CoarseLevel {
    uint64_t nx = 0;
    uint64_t ny = 0;
    uint64_t nz = 0;
    uint64_t cells = 0;
    double *diag = nullptr;
    double *gx = nullptr;
    double *gy = nullptr;
    double *gz = nullptr;
    uint8_t step_x = 2;
    uint8_t step_y = 2;
    uint8_t step_z = 2;
    uint8_t use_z_line_smoother = 0;
};

struct HierarchyCache {
    uint8_t *active = nullptr;
    double *conductivity = nullptr;
    double *diag = nullptr;
    double *rhs = nullptr;
    double *gx = nullptr;
    double *gy = nullptr;
    double *gz = nullptr;
    double *coarse_diag = nullptr;
    uint64_t *aggregate = nullptr;
    uint64_t *coarse_edge_a = nullptr;
    uint64_t *coarse_edge_b = nullptr;
    double *coarse_edge_weight = nullptr;
    void *hierarchy_info = nullptr;
    double *warm_potential = nullptr;
    double *warm_potential_staging = nullptr;
    // Multi-level geometric RAP hierarchy:
    // levels[0] aliases fine diag/gx/gy/gz;
    // levels[1] aliases coarse_diag and owns level-1 structured gx/gy/gz;
    // levels[2..level_count-1] own diag/gx/gy/gz.
    CoarseLevel levels[kMaxAmgLevels]{};
    uint32_t level_count = 0;
    uint64_t level1_edge_count = 0;
    // Cached connected-component topology & static gauge summary.
    uint64_t *component_labels = nullptr;
    uint8_t *component_anchored = nullptr;
    uint32_t *component_pin_cell = nullptr;
    uint32_t *free_component_ids = nullptr;
    uint64_t *free_component_sizes = nullptr;
    uint32_t *device_component_count = nullptr;
    uint32_t *device_free_component_count = nullptr;
    uint32_t *device_has_unanchored = nullptr;
    uint32_t *device_has_unbalanced_free = nullptr;
    // Opt-in cuDSS direct Cholesky realization (lazily constructed per cache).
    void *cudss_solver = nullptr;
    uint8_t *pinned_mask = nullptr;
    uint32_t *cudss_active_to_cell = nullptr;
    int32_t *cudss_cell_to_active = nullptr;
    double *cudss_rhs_compact = nullptr;
    double *cudss_sol_compact = nullptr;
    uint64_t cudss_active_rows = 0;
    uint64_t cudss_lower_nnz = 0;
    uint64_t cudss_aux_bytes = 0;
    bool cudss_compacted = false;
    // Persistent solver workspace reused across solves on the same context.
    SolveWorkspace workspace{};
    // Cached device/occupancy properties and static gauge/RHS state.
    int cached_device = -1;
    int cached_sm_count = 0;
    bool cached_coop_launch = false;
    uint32_t cached_pcg_blocks = 0;
    uint32_t cached_bal_blocks = 0;
    uint32_t cached_prep_blocks = 0;
    uint32_t cached_ir_blocks = 0;
    uint32_t cached_fin_blocks = 0;
    bool cached_gauge_valid = false;
    uint32_t cached_gauge_policy = 0;
    uint64_t cached_gauge_source_revision = 0;
    bool rhs_dirty = false;
    uint64_t rhs_source_revision = 0;
    bool thin_film_amg = false;
    uint64_t cached_bytes = 0;
    uint64_t cells = 0;
    uint64_t coarse_cells = 0;
    uint64_t warm_descriptor_revision = 0;
    uint64_t warm_source_revision = 0;
    uint64_t warm_promotion_count = 0;
    uint64_t warm_use_count = 0;
    bool warm_valid = false;
    bool valid = false;
};

struct ContentDigestIdentity {
    std::array<uint8_t, 16> device_uuid{};
    std::array<uint8_t, 32> build_digest{};
    std::array<uint8_t, 32> static_digest{};
    std::array<uint8_t, 16> lineage{};
    std::array<uint64_t, 3> grid{};
    std::array<double, 3> cell_size{};
    uint32_t compute_major = 0;
    uint32_t compute_minor = 0;
    uint32_t cuda_driver = 0;
    uint32_t cuda_runtime = 0;
    uint64_t descriptor_revision = 0;
    uint64_t source_revision = 0;
    uint64_t accepted_sequence = 0;
    uint64_t iterations = 0;
    double component_balance = 0.0;
    double physical_residual = 0.0;
};

struct SolveInput {
    std::array<uint64_t, 3> grid{};
    std::array<double, 3> cell_size{};
    std::array<void *, 6> payloads{};
    std::array<fullmag_fdm_gpu_transport_buffer_view_v1, 6> views{};
    cudaStream_t stream = nullptr;
    int device_ordinal = -1;
    int multi_processor_count = 0;
    bool cooperative_launch = false;
    uint64_t allocator_limit = 0;
    uint64_t static_owned_bytes = 0;
    uint64_t workspace_limit = 0;
    double relative_tolerance = 0.0;
    uint64_t max_iterations = 0;
    uint64_t descriptor_revision = 0;
    uint64_t source_revision = 0;
    uint32_t gauge_policy = FULLMAG_FDM_GPU_TRANSPORT_GAUGE_POLICY_INVALID;
    HierarchyCache *hierarchy_cache = nullptr;
    PersistentStaging *staging = nullptr;
    Buffers *reusable_candidate = nullptr;
    const ContentDigestIdentity *digest_identity = nullptr;
    uint32_t digest_copy_boundary = 0;
    uint32_t digest_sync_boundary = 0;
    CudaFailurePolicy *failure_policy = nullptr;
};

struct SolveOutput {
    Buffers buffers{};
    bool reused_candidate = false;
    bool digest_computed = false;
    uint8_t candidate_digest[32]{};
    uint64_t iterations = 0;
    uint64_t amg_apply_count = 0;
    uint64_t hierarchy_build_count = 0;
    uint64_t cache_hit_count = 0;
    uint64_t fine_unknown_count = 0;
    uint64_t coarse_unknown_count = 0;
    uint8_t hierarchy_digest[32]{};
    uint32_t reason = FULLMAG_FDM_GPU_TRANSPORT_CONVERGENCE_UNSET;
    uint32_t hierarchy_levels = 0;
    double algebraic_residual = 0.0;
    double physical_residual = 0.0;
    double component_balance = 0.0;
    double electrode_balance = 0.0;
    uint64_t transfer_count = 0;
    uint64_t transfer_bytes = 0;
    uint64_t sync_count = 0;
    uint64_t alloc_count = 0;
    uint64_t meminfo_count = 0;
    uint64_t prop_query_count = 0;
    uint64_t cudss_rows = 0;
    uint64_t cudss_nnz = 0;
    uint64_t peak_bytes = 0;
    bool warm_start_used = false;
    bool thin_film_amg_used = false;
};

// Bytes copied from the device-side solve metrics record for one charge
// attempt. The CUDA implementation owns the layout so all audit paths share
// one layout-derived value.
uint64_t solve_metrics_bytes() noexcept;

void release(Buffers &buffers) noexcept;
void release(PersistentStaging &staging) noexcept;
void release(SolveWorkspace &workspace) noexcept;
void release(HierarchyCache &cache) noexcept;
uint32_t solve_device(const SolveInput &input, SolveOutput *output) noexcept;
uint32_t materialize_static_state(
    const SolveInput &input, Buffers *buffers, uint32_t boundary = 0) noexcept;
uint32_t validate_static_payload_device(
    const SolveInput &input, uint32_t copy_boundary = 0,
    uint32_t sync_boundary = 0) noexcept;
uint32_t content_digest_device(
    const Buffers &buffers, const void *charge_faces, uint64_t charge_face_count,
    uint64_t charge_face_stride, const void *interfaces, uint64_t interface_stride,
    const ContentDigestIdentity &identity, cudaStream_t stream,
    uint8_t digest[32], CudaFailurePolicy *failure_policy = nullptr,
    uint32_t copy_boundary = 0, uint32_t sync_boundary = 0,
    PersistentStaging *staging = nullptr) noexcept;

} // namespace fullmag::fdm::gpu::transport::charge
