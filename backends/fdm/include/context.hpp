/*
 * context.hpp — Internal FDM backend context.
 *
 * Wraps device state, material constants, and GPU resources.
 * NOT part of the public ABI.
 */

#ifndef FULLMAG_FDM_CONTEXT_HPP
#define FULLMAG_FDM_CONTEXT_HPP

#include "fullmag_fdm.h"
#include "fullmag_time_expression.h"
#include "execution_receipt.hpp"
#include "multilayer_batch_contract.hpp"
#include "spin_torque.hpp"
#include "mtj_tier2_abi_v1.h"

#include <cstdint>
#include <cstddef>
#include <algorithm>
#include <array>
#include <atomic>
#include <cmath>
#include <cstring>
#include <limits>
#include <new>
#include <string>
#include <unordered_map>
#include <vector>

#if FULLMAG_HAS_CUDA
#include <cuda_runtime.h>
#include <cufft.h>
#endif

namespace fullmag {
namespace fdm {

inline constexpr double kFullmagPi =
    3.141592653589793238462643383279502884;

/// Per-component SoA device arrays for a 3D vector field.
struct DeviceVectorField {
    void *x = nullptr;
    void *y = nullptr;
    void *z = nullptr;
};

/// Device-side copy of one resolved regional-drive waveform descriptor.
/// Spatial bases are stored separately as flattened SoA arrays with layout
/// [drive][cell]. The native FDM clock is stage-local; the upload boundary
/// encodes the canonical waveform coordinate in `time_offset_s` so kernels do
/// not need a second host-side waveform evaluation.
struct RegionalFieldDriveParams {
    int waveform = FULLMAG_FDM_REGIONAL_FIELD_DRIVE_CONSTANT;
    /// Index into RegionalFieldDriveHostMultipliers for HOST_MULTIPLIER drives.
    int host_multiplier_slot = 0;
    uint64_t point_offset = 0;
    uint64_t point_count = 0;
    double time_offset_s = 0.0;
    double frequency_hz = 0.0;
    double phase_rad = 0.0;
    double offset = 0.0;
    double t_on_s = 0.0;
    double t_off_s = 0.0;
    double cutoff_hz = 0.0;
    double t0_s = 0.0;
    double amplitude = 1.0;
};

/// Values of the HOST_MULTIPLIER drives at one field-build time, evaluated on
/// the host and passed to the kernels by value (as mumax3 passes its time
/// multipliers), so no per-cell time evaluation and no upload per step.
inline constexpr uint32_t kMaxPrecomputedRegionalDriveMultipliers = 32;

struct RegionalFieldDriveHostMultipliers {
    double value[FULLMAG_FDM_MAX_HOST_MULTIPLIER_DRIVES] = {};
    double precomputed[kMaxPrecomputedRegionalDriveMultipliers] = {};
    uint32_t precomputed_count = 0;
    uint32_t pulse_left_limit = 0;
};

// Fixed-size CUDA transfer pool for observable snapshots.  The solver never
// allocates device or pinned-host transfer storage on the publication path;
// callers either lease one of these slots or receive bounded backpressure.
constexpr std::size_t kFdmAsyncFieldSnapshotPoolCapacity = 4;
constexpr std::size_t kFdmAsyncPreviewSnapshotPoolCapacity = 4;

struct AsyncFieldSnapshotPoolSlot {
    DeviceVectorField staging;
    void *host_soa = nullptr;
    void *stream = nullptr;      // cudaStream_t
    void *ready_event = nullptr; // cudaEvent_t
    void *staging_done_event = nullptr; // cudaEvent_t
    void *done_event = nullptr;  // cudaEvent_t
};

struct AsyncFieldSnapshotPool {
    AsyncFieldSnapshotPoolSlot slots[kFdmAsyncFieldSnapshotPoolCapacity]{};
    std::size_t component_bytes = 0;
    std::size_t host_soa_bytes = 0;
    uint64_t cell_count = 0;
    std::atomic<uint32_t> leased_slots{0};
    std::atomic<uint32_t> retired_slots{0};
    bool initialized = false;
};

struct AsyncPreviewSnapshotPoolSlot {
    void *device_xyz = nullptr;
    void *host_xyz = nullptr;
    void *stream = nullptr;      // cudaStream_t
    void *ready_event = nullptr; // cudaEvent_t
    void *staging_done_event = nullptr; // cudaEvent_t
    void *done_event = nullptr;  // cudaEvent_t
};

struct AsyncPreviewSnapshotPool {
    AsyncPreviewSnapshotPoolSlot slots[kFdmAsyncPreviewSnapshotPoolCapacity]{};
    std::size_t xyz_bytes = 0;
    uint64_t max_preview_count = 0;
    std::atomic<uint32_t> leased_slots{0};
    std::atomic<uint32_t> retired_slots{0};
    bool initialized = false;
};

namespace elastodynamics {
struct ElastodynamicsDeviceWorkspace;
} // namespace elastodynamics

struct Context;
struct DistributedFFT2D;

enum class GpuTransportStageRole { Rhs, EndpointCandidate };

using GpuTransportRhsEvaluator = bool (*)(
    Context &ctx,
    const DeviceVectorField &m_stage,
    double t_stage,
    uint64_t attempt_id,
    uint64_t stage_id,
    GpuTransportStageRole role,
    DeviceVectorField &torque_view);

struct GpuTransportRhsBinding {
    fullmag_fdm_gpu_transport_llg_binding_v1 descriptor{};
    GpuTransportRhsEvaluator evaluate = nullptr;
    DeviceVectorField torque_view{}; // non-owning view into transport-owned storage
    bool active = false;
};

struct DeviceDemagKernel {
    void *xx = nullptr;
    void *yy = nullptr;
    void *zz = nullptr;
    void *xy = nullptr;
    void *xz = nullptr;
    void *yz = nullptr;
};

struct DeviceMultilayerPushMap {
    uint64_t cell_count = 0;
    uint64_t entry_count = 0;
    uint64_t *offsets = nullptr;
    uint64_t *indices = nullptr;
    double *weights = nullptr;
    bool pre_normalized = false;
};

struct DeviceMultilayerPullMap {
    uint64_t cell_count = 0;
    uint64_t *indices = nullptr;
    double *weights = nullptr;
};

struct DeviceMultilayerPullCsrMap {
    uint64_t cell_count = 0;
    uint64_t entry_count = 0;
    uint64_t *offsets = nullptr;
    uint64_t *indices = nullptr;
    double *weights = nullptr;
    bool active = false;
};

// Lab-frame fixed-strain energy coefficients [J/m3], ordered xx,yy,zz,yz,xz,xy,constant.
struct DevicePrescribedMagneticEnergy {
    double *coefficients = nullptr;
    uint64_t count = 0;
};

struct DeviceMultilayerLayer {
    DevicePrescribedMagneticEnergy prescribed_mel;
    fullmag_fdm_grid_desc native_grid{};
    fullmag_fdm_grid_desc convolution_grid{};
    fullmag_fdm_transfer_kind transfer_kind = FULLMAG_FDM_TRANSFER_IDENTITY;
    uint32_t layer_index = 0;
    int32_t z_offset_cells = 0;
    fullmag_fdm_material_desc material{};
    bool has_uniaxial_anisotropy = false;
    double Ku1 = 0.0;
    double Ku2 = 0.0;
    double anisU[3] = {0.0, 0.0, 1.0};
    bool has_rotated_interfacial_dmi = false;
    double D_rotated_interfacial = 0.0;
    bool has_cubic_anisotropy = false;
    double Kc1 = 0.0;
    double Kc2 = 0.0;
    double Kc3 = 0.0;
    double cubic_axis1[3] = {1.0, 0.0, 0.0};
    double cubic_axis2[3] = {0.0, 1.0, 0.0};
    uint64_t cell_count = 0;
    uint64_t convolution_cell_count = 0;
    DeviceVectorField m;
    DeviceVectorField pre_step_m;
    DeviceVectorField h_ex;
    DeviceVectorField h_demag;
    DeviceVectorField h_dmi;
    DeviceVectorField h_rotated_dmi;
    DeviceVectorField h_ani;
    DeviceVectorField h_mtj;
    DeviceVectorField t_mtj;     // direct Gilbert torque source T_G [s^-1]
    DeviceVectorField h_oersted; // nonvariational Oersted H_oe,tot [A/m]
    DeviceVectorField tmp;
    DeviceVectorField k1;
    DeviceVectorField k2;
    DeviceVectorField k3;
    DeviceVectorField k4;
    DeviceVectorField thermal_noise;
    std::vector<DeviceVectorField> supervisor_ring_slots;
    uint8_t *active_mask = nullptr;
    bool has_active_mask = false;
    bool periodic_x = false;
    bool periodic_y = false;
    DeviceMultilayerPushMap push_map;
    DeviceMultilayerPullCsrMap pull_csr_map;
    uint64_t mtj_iec_row_count = 0;
    uint32_t *mtj_iec_target_cells = nullptr;
    uint32_t *mtj_iec_row_offsets = nullptr;
    uint32_t *mtj_iec_partner_layers = nullptr;
    uint32_t *mtj_iec_partner_cells = nullptr;
    double *mtj_iec_areas = nullptr;
    double *mtj_iec_j1 = nullptr;
    double *mtj_iec_j2 = nullptr;
    uint64_t mtj_eb_row_count = 0;
    uint32_t *mtj_eb_target_cells = nullptr;
    uint32_t *mtj_eb_row_offsets = nullptr;
    double *mtj_eb_areas = nullptr;
    double *mtj_eb_jeb = nullptr;
    double *mtj_eb_krot = nullptr;
    double *mtj_eb_dir_x = nullptr;
    double *mtj_eb_dir_y = nullptr;
    double *mtj_eb_dir_z = nullptr;
    uint64_t mtj_ipma_row_count = 0;
    uint32_t *mtj_ipma_target_cells = nullptr;
    uint32_t *mtj_ipma_row_offsets = nullptr;
    double *mtj_ipma_areas = nullptr;
    double *mtj_ipma_ks = nullptr;
    double *mtj_ipma_norm_x = nullptr;
    double *mtj_ipma_norm_y = nullptr;
    double *mtj_ipma_norm_z = nullptr;
    double *mtj_ipma_vcma_coeff = nullptr;
    int32_t *mtj_ipma_vcma_barrier_idx = nullptr;
    uint32_t *mtj_ipma_vcma_barrier_face = nullptr;
    std::vector<uint32_t> mtj_ipma_csr_src_ipma_index;
    std::vector<uint32_t> mtj_ipma_csr_src_face_index;
    double *ms_field = nullptr;
    double *alpha_field = nullptr;
    double *ku1_field = nullptr;
    double *ku2_field = nullptr;
    double *anisotropy_axis_x = nullptr;
    double *anisotropy_axis_y = nullptr;
    double *anisotropy_axis_z = nullptr;
    bool has_curvilinear_dmi = false;
    double dmi_interface_normal[3] = {0.0, 0.0, 1.0};
    double *dmi_vec_x = nullptr;
    double *dmi_vec_y = nullptr;
    double *dmi_vec_z = nullptr;
    std::vector<double> dmi_vec_host;
    double *exchange_face_xp = nullptr;
    double *exchange_face_yp = nullptr;
    double *exchange_face_zp = nullptr;
    bool has_exchange_faces = false;
    std::vector<uint8_t> active_mask_host;
};

struct DeviceMultilayerMtjIecInterface {
    // Optional resident per-overlap coefficients for the energy reduction.
    double *pair_j1 = nullptr;
    double *pair_j2 = nullptr;
    uint32_t lower_layer_index = 0;
    uint32_t upper_layer_index = 0;
    uint64_t pair_count = 0;
    double j1 = 0.0;
    double j2 = 0.0;
    uint32_t *lower_cells = nullptr;
    uint32_t *upper_cells = nullptr;
    double *face_areas = nullptr;
};

struct DeviceMultilayerMtjEbInterface {
    uint32_t target_layer_index = 0;
    uint64_t face_count = 0;
    double j_eb = 0.0;
    double k_rot = 0.0;
    double dir[3] = {1.0, 0.0, 0.0};
    uint32_t *target_cells = nullptr;
    double *face_areas = nullptr;
};

struct DeviceMultilayerMtjIpmaInterface {
    uint32_t target_layer_index = 0;
    uint64_t face_count = 0;
    double k_s = 0.0;
    double normal[3] = {0.0, 0.0, 1.0};
    uint32_t *target_cells = nullptr;
    double *face_areas = nullptr;
    bool vcma_enabled = false;
    double vcma_xi = 0.0;
    double barrier_thickness_m = 0.0;
    int32_t vcma_barrier_index = -1;
    uint32_t *vcma_barrier_face_map = nullptr;
};

struct MultilayerMtjTransportState;
struct MultilayerMtjCircuitState;
struct MultilayerMtjOerstedState;
struct MultilayerMtjObservablesState;

struct MtjDeviceObservableView {
    const fullmag_mtj_circuit_stage_state_v1 *d_circuit_stage_state = nullptr;
    const uint32_t *d_barrier_fl_cell_ids = nullptr;
    const uint32_t *d_barrier_rl_cell_ids = nullptr;
    const double *d_barrier_face_areas = nullptr;
    const double *d_barrier_delta_phi_v = nullptr;
    const double *d_barrier_g_local_spm2 = nullptr;
    uint32_t barrier_face_count = 0;
    uint32_t fl_layer_index = 0;
    uint32_t rl_layer_index = 0;
    double r_series_ohm = 0.0;
    double r_p_ref_ohm = 0.0;
    double v_breakdown_v = 0.0;
    double rf_power_w = 0.0;
    double v_dc_baseline_v = 0.0;
    bool valid = false;
};

struct DeviceMultilayerTensorKernel {
    fullmag_fdm_grid_desc fft_grid{};
    uint32_t dst_layer = 0;
    uint32_t src_layer = 0;
    double z_shift_meters = 0.0;
    uint64_t kernel_len = 0;
    uint32_t fft_half_nx = 0;
    uint64_t half_kernel_len = 0;
    DeviceDemagKernel tensor;
    DeviceMultilayerPullMap dst_pull_map;
};

struct AdaptiveErrorPolicy {
    double error = 0.0;
    double dt_candidate = 0.0;
    double ratio = 1.0;
    int accepted = 0;
    bool dt_min_exhausted = false;
    bool failed = false;
    uint32_t reason = 0;
    uint32_t rejected_attempts = 0;
};

enum AdaptiveDeviceDecision : uint32_t {
    ADAPTIVE_DEVICE_DECISION_ACCEPTED = 1,
    ADAPTIVE_DEVICE_DECISION_RETRY = 2,
    ADAPTIVE_DEVICE_DECISION_FAILED = 3,
};

enum AdaptiveDeviceReason : uint32_t {
    ADAPTIVE_DEVICE_REASON_WITHIN_TOLERANCE = 1,
    ADAPTIVE_DEVICE_REASON_ERROR_ABOVE_TOLERANCE = 2,
    ADAPTIVE_DEVICE_REASON_DT_MIN_EXHAUSTED = 3,
    ADAPTIVE_DEVICE_REASON_INVALID_TIMESTEP = 4,
    ADAPTIVE_DEVICE_REASON_INVALID_CURRENT_ERROR = 5,
    ADAPTIVE_DEVICE_REASON_INVALID_PREVIOUS_ERROR = 6,
    ADAPTIVE_DEVICE_REASON_RETRY_LIMIT_EXHAUSTED = 7,
};

struct AdaptiveDeviceControl {
    double error = 0.0;
    double embedded_error = 0.0;
    double dt_candidate = 0.0;
    double ratio = 1.0;
    double previous_error = 0.0;
    double dt_attempt = 0.0;
    uint32_t decision = ADAPTIVE_DEVICE_DECISION_FAILED;
    uint32_t reason = ADAPTIVE_DEVICE_REASON_INVALID_CURRENT_ERROR;
    uint32_t has_previous_error = 0;
    uint32_t attempt_index = 0;
    uint32_t next_rejected_attempts = 0;
    uint32_t reserved0 = 0;
    double last_max_norm_defect = 0.0;
    double last_max_spin_rotation_radians = 0.0;
    double max_attempt_norm_defect = 0.0;
    double max_attempt_spin_rotation_radians = 0.0;
    double decision_input_previous_error = 0.0;
    double max_attempt_error = 0.0;
    uint32_t decision_input_has_previous_error = 0;
    // Set only by the single-attempt, physical RK45 stage-end entry point.
    uint32_t bounded_rk45_endpoint = 0;
};

static_assert(sizeof(AdaptiveDeviceControl) == 128);
static_assert(sizeof(fullmag_fdm_adaptive_attempt_v1) == 56);

constexpr uint32_t ADAPTIVE_ACCEPTED_BATCH_CAPACITY = 64;

struct AdaptiveDeviceBatchState {
    double current_time = 0.0;
    double target_time = 0.0;
    uint32_t max_steps = 0;
    uint32_t accepted_count = 0;
    uint32_t failed = 0;
    uint32_t terminal_reason = 0;
    uint32_t active_step = 0;
    // Packed device-side FSAL state (bit 0 = fsal_valid, bits 1..15 = fsal_reuse_count,
    // bits 16..31 = k1_eval_count) preserving the 40-byte struct layout.
    uint32_t reserved0 = 0;
};

static_assert(sizeof(AdaptiveDeviceBatchState) == 40);

inline constexpr uint32_t ADAPTIVE_BATCH_FSAL_VALID_BIT = 1U;
inline constexpr uint32_t ADAPTIVE_BATCH_FSAL_REUSE_SHIFT = 1U;
inline constexpr uint32_t ADAPTIVE_BATCH_FSAL_REUSE_MASK = 0x7FFFU;
inline constexpr uint32_t ADAPTIVE_BATCH_K1_EVAL_SHIFT = 16U;
inline constexpr uint32_t ADAPTIVE_BATCH_K1_EVAL_MASK = 0xFFFFU;

#ifdef __CUDACC__
__host__ __device__
#endif
inline bool adaptive_batch_fsal_valid(uint32_t packed) {
    return (packed & ADAPTIVE_BATCH_FSAL_VALID_BIT) != 0U;
}

#ifdef __CUDACC__
__host__ __device__
#endif
inline uint32_t adaptive_batch_fsal_reuse_count(uint32_t packed) {
    return (packed >> ADAPTIVE_BATCH_FSAL_REUSE_SHIFT) &
        ADAPTIVE_BATCH_FSAL_REUSE_MASK;
}

#ifdef __CUDACC__
__host__ __device__
#endif
inline uint32_t adaptive_batch_k1_eval_count(uint32_t packed) {
    return (packed >> ADAPTIVE_BATCH_K1_EVAL_SHIFT) &
        ADAPTIVE_BATCH_K1_EVAL_MASK;
}

#ifdef __CUDACC__
__host__ __device__
#endif
inline uint32_t adaptive_batch_pack_fsal_state(
    bool fsal_valid,
    uint32_t fsal_reuse_count,
    uint32_t k1_eval_count)
{
    return (fsal_valid ? ADAPTIVE_BATCH_FSAL_VALID_BIT : 0U) |
        ((fsal_reuse_count & ADAPTIVE_BATCH_FSAL_REUSE_MASK) <<
         ADAPTIVE_BATCH_FSAL_REUSE_SHIFT) |
        ((k1_eval_count & ADAPTIVE_BATCH_K1_EVAL_MASK) <<
         ADAPTIVE_BATCH_K1_EVAL_SHIFT);
}

struct DeviceMultilayerFftWorkspace {
    fullmag_fdm_grid_desc fft_grid{};
    uint32_t half_nx = 0;
    uint64_t cell_count = 0;
    uint64_t half_cell_count = 0;
    uint64_t real_stride = 0;
    uint64_t component_stride = 0;
    void *fft_x = nullptr;
    void *fft_y = nullptr;
    void *fft_z = nullptr;
    void *work_area = nullptr;
    uint64_t work_area_bytes = 0;
#if FULLMAG_HAS_CUDA
    cufftHandle plan = 0;      // Forward plan (D2Z / R2C)
    cufftHandle plan_inv = 0;  // Inverse plan (Z2D / C2R)
#else
    void *plan = nullptr;
    void *plan_inv = nullptr;
#endif
    bool plan_valid = false;
    bool plan_inv_valid = false;
    bool components_share_allocation = false;
};

enum ObservableEndpointFieldMask : uint64_t {
    OBSERVABLE_ENDPOINT_H_EX = UINT64_C(1) << 0,
    OBSERVABLE_ENDPOINT_H_DEMAG = UINT64_C(1) << 1,
    OBSERVABLE_ENDPOINT_H_ANI = UINT64_C(1) << 2,
    OBSERVABLE_ENDPOINT_H_EFF = UINT64_C(1) << 3,
    OBSERVABLE_ENDPOINT_H_EFF_VISUAL = UINT64_C(1) << 4,
    OBSERVABLE_ENDPOINT_H_DEMAG_VISUAL = UINT64_C(1) << 5,
};

constexpr uint64_t OBSERVABLE_ENDPOINT_CORE_FIELDS =
    OBSERVABLE_ENDPOINT_H_EX |
    OBSERVABLE_ENDPOINT_H_DEMAG |
    OBSERVABLE_ENDPOINT_H_EFF;
constexpr uint64_t OBSERVABLE_ENDPOINT_ALL_FIELDS =
    OBSERVABLE_ENDPOINT_CORE_FIELDS |
    OBSERVABLE_ENDPOINT_H_ANI |
    OBSERVABLE_ENDPOINT_H_EFF_VISUAL |
    OBSERVABLE_ENDPOINT_H_DEMAG_VISUAL;

struct EndpointFieldCache {
    uint64_t accepted_state_revision = 0;
    uint64_t time_bits = 0;
    uint64_t source_revision = 0;
    uint64_t field_revision = 0;
    uint64_t transport_revision = 0;
    uint64_t projection_policy_identity = 0;
    uint64_t valid_field_mask = 0;
    bool stats_valid = false;
    uint64_t stats_quantity_mask = 0;
    fullmag_fdm_step_stats stats{};

    uint64_t refresh_request_count = 0;
    uint64_t refresh_execution_count = 0;
    uint64_t refresh_cache_hit_count = 0;
    uint64_t invalidation_count = 0;
    uint64_t stats_snapshot_request_count = 0;
    uint64_t stats_snapshot_cache_hit_count = 0;
    uint64_t field_snapshot_request_count = 0;
    uint64_t field_snapshot_latency_total_ns = 0;
    uint64_t field_snapshot_latency_max_ns = 0;

    uint64_t exchange_evaluation_count = 0;
    uint64_t demag_evaluation_count = 0;
    uint64_t demag_forward_fft_count = 0;
    uint64_t demag_inverse_fft_count = 0;
    uint64_t effective_field_evaluation_count = 0;
    uint64_t energy_reduction_count = 0;

    uint64_t step_exchange_evaluation_baseline = 0;
    uint64_t step_demag_evaluation_baseline = 0;
    uint64_t step_demag_forward_fft_baseline = 0;
    uint64_t step_demag_inverse_fft_baseline = 0;
    uint64_t step_effective_field_evaluation_baseline = 0;
    uint64_t step_energy_reduction_baseline = 0;
    uint64_t last_step_exchange_evaluation_count = 0;
    uint64_t last_step_demag_evaluation_count = 0;
    uint64_t last_step_demag_forward_fft_count = 0;
    uint64_t last_step_demag_inverse_fft_count = 0;
    uint64_t last_step_effective_field_evaluation_count = 0;
    uint64_t last_step_energy_reduction_count = 0;
};

struct Context {
    // Grid
    uint32_t nx, ny, nz;
    uint64_t cell_count;
    double dx, dy, dz;

    // Material
    double Ms, A, alpha, gamma;
    bool enable_exchange = true;
    bool enable_demag = false;
    bool has_external_field = false;
    bool has_active_mask = false;
    bool has_frozen_mask = false;
    bool has_region_mask = false;
    bool has_demag_tensor_kernel = false;
    bool thin_film_2d_demag = false;
    // Private fixed-step Heun opt-in. Released before any primary FFT storage.
    DistributedFFT2D *distributed_fft_2d = nullptr;
    uint64_t distributed_fft_evaluations = 0;
    int distributed_fft_peer_pairs = 0;
    // Active magnetic Z-slab [demag_z_min, demag_z_min + demag_z_span) when
    // all nonzero magnetic moments reside in a strict contiguous Z subset.
    bool demag_z_slab_active = false;
    uint32_t demag_z_min = 0;
    uint32_t demag_z_span = 0;
    double external_field[3] = {0.0, 0.0, 0.0};
    uint64_t active_cell_count = 0;
    uint64_t frozen_cell_count = 0;

    // Uniaxial Anisotropy
    bool has_uniaxial_anisotropy = false;
    double Ku1 = 0.0;
    double Ku2 = 0.0;
    double anisU[3] = {0.0, 0.0, 1.0};
    double *ku1_field = nullptr;
    double *ku2_field = nullptr;
    double *anisotropy_axis_x = nullptr;
    double *anisotropy_axis_y = nullptr;
    double *anisotropy_axis_z = nullptr;
    std::vector<double> anisotropy_axis_host;

    // Cubic Anisotropy
    bool has_cubic_anisotropy = false;
    double Kc1 = 0.0;
    double Kc2 = 0.0;
    double Kc3 = 0.0;
    double cubic_axis1[3] = {1.0, 0.0, 0.0};
    double cubic_axis2[3] = {0.0, 1.0, 0.0};
    double *kc1_field = nullptr;
    double *kc2_field = nullptr;
    double *kc3_field = nullptr;

    // DMI
    bool has_interfacial_dmi = false;
    double D_interfacial = 0.0;
    bool has_curvilinear_dmi = false;
    double dmi_interface_normal[3] = {0.0, 0.0, 1.0};
    double *dmi_vec_x = nullptr;
    double *dmi_vec_y = nullptr;
    double *dmi_vec_z = nullptr;
    std::vector<double> dmi_vec_host;
    bool has_rotated_interfacial_dmi = false;
    double D_rotated_interfacial = 0.0;
    bool has_bulk_dmi = false;
    double D_bulk = 0.0;

    // Curvilinear vdW 18-neighbor anisotropic exchange, zero-Ms masking, and LLB (FP64 only)
    bool allow_zero_ms = false;
    std::vector<double> a_field_host;
    bool has_vdw_exchange = false;
    bool vdw_has_a_perp_scalar = false;
    double vdw_a_perp_scalar = 0.0;
    bool vdw_has_uniform_normal = false;
    double vdw_uniform_normal[3] = {0.0, 0.0, 1.0};
    double *vdw_a_par_field = nullptr;
    double *vdw_a_perp_field = nullptr;
    double *vdw_normal_x = nullptr;
    double *vdw_normal_y = nullptr;
    double *vdw_normal_z = nullptr;
    std::vector<double> vdw_a_perp_host;
    std::vector<double> vdw_normal_host;
    double vdw_min_axial_margin = 0.0;
    bool vdw_monotonic_all_nonnegative = true;

    bool has_llb = false;
    double llb_temperature_k = 0.0;
    double llb_spin_s = 1.5;
    double llb_lambda_damp = 0.02;
    double llb_mu_at_j_per_t = 0.0;
    double llb_curie_temperature_k = 0.0;
    double llb_m_reg = 1.0e-12;
    bool llb_enable_thermal_noise = false;
    uint64_t llb_thermal_seed = 0;
    double *llb_tc_field = nullptr;
    std::vector<double> llb_tc_host;
    std::vector<double> ms_field_override_host;

    // Magnetoelastic coupling (prescribed strain, B1/B2 model)
    bool has_magnetoelastic = false;
    DevicePrescribedMagneticEnergy prescribed_mel;
    double *prescribed_mel_scratch = nullptr;
    uint64_t prescribed_mel_scratch_len = 0;
    double mel_b1 = 0.0;          // B1 coupling constant [Pa]
    double mel_b2 = 0.0;          // B2 coupling constant [Pa]
    double mel_strain[6] = {0.0, 0.0, 0.0, 0.0, 0.0, 0.0};  // Voigt: [e11,e22,e33,2e23,2e13,2e12]

    // Thermal noise
    double temperature = 0.0;  // Kelvin
    double thermal_sigma = 0.0;  // Precomputed noise amplitude (A/m)
    double current_dt = 1e-13;   // Current timestep for thermal sigma computation
    double trial_dt = 0.0;       // Internal attempt dt; never authoritative/public
    uint64_t thermal_seed = 0;   // Resolved counter-based Brown-noise seed
    uint64_t thermal_interval_offset = 0;

    // Zhang-Li STT (CIP)
    bool has_zhang_li_stt = false;

    double current_density_x = 0.0;
    double current_density_y = 0.0;
    double current_density_z = 0.0;
    double stt_u_pf = 0.0;     // Precomputed coefficient: P * mu_B / (e * M_s * (1 + beta^2))
    double stt_degree = 0.0;   // P
    double stt_beta = 0.0;     // beta
    fullmag_fdm_zhang_li_formula zhang_li_formula =
        FULLMAG_FDM_ZHANG_LI_LEGACY_FULLMAG_V0;

    // Slonczewski STT (CPP / SOT)
    bool has_slonczewski_stt = false;
    double stt_p_x = 0.0;
    double stt_p_y = 0.0;
    double stt_p_z = 0.0;
    double stt_lambda = 0.0;
    double stt_epsilon_prime = 0.0;
    double stt_cpp_pf = 0.0;   // Precomputed Slonczewski Omega coefficient [1/s]
    std::vector<double> slonczewski_time_program;
    std::vector<double> slonczewski_time_events_s;
    double slonczewski_time_origin_s = 0.0;
    fullmag_fdm_slonczewski_formula slonczewski_formula =
        FULLMAG_FDM_SLONCZEWSKI_LEGACY_FULLMAG_V0;
    double stt_stack_normal[3] = {0.0, 0.0, 1.0};
    uint8_t *slonczewski_active_mask = nullptr;
    bool has_slonczewski_active_mask = false;

    // Spin-Orbit Torque (SOT) — Manchon-Zhang DL + FL model
    bool   has_sot        = false;
    fullmag_fdm_prescribed_sot_formula sot_formula =
        FULLMAG_FDM_PRESCRIBED_SOT_LEGACY_V0;
    double sot_je         = 0.0;          // signed conventional current density [A/m²]
    double sot_xi_dl      = 0.0;          // ξ_DL damping-like efficiency
    double sot_xi_fl      = 0.0;          // ξ_FL field-like efficiency
    double sot_sigma[3]   = {0.0, 0.0, 1.0}; // σ̂ spin polarisation vector (normalised on use)
    double sot_thickness  = 1.0e-9;       // t_F FM layer thickness [m]
    uint8_t *sot_active_mask = nullptr;    // device target mask, intersected with active_mask
    bool has_sot_active_mask = false;

    // Oersted field (cylindrical conductor)
    bool has_oersted_field = false;
    bool has_oersted_cylinder = false;
    // The shared device buffer may carry an Oersted or static H_ext profile;
    // the role is marked separately so observables never label H_ext as H_OE.
    bool has_static_external_field_profile = false;
    double oersted_current = 0.0;        // DC current [A]
    double oersted_radius = 0.0;         // cylinder radius [m]
    double oersted_center[3] = {0,0,0};  // cross-section centre [m]
    double oersted_axis[3] = {0,0,1};    // current-flow axis (unit vector)
    // Time dependence envelope
    uint32_t oersted_time_dep_kind = 0;  // 0=constant, 1=sinusoidal, 2=pulse
    double oersted_time_dep_freq = 0.0;  // sinusoidal: frequency [Hz]
    double oersted_time_dep_phase = 0.0; // sinusoidal: phase [rad]
    double oersted_time_dep_offset = 0.0;// sinusoidal: offset
    double oersted_time_dep_t_on = 0.0;  // pulse: t_on [s]
    double oersted_time_dep_t_off = 0.0; // pulse: t_off [s]
    // Precomputed static Oersted field profile for I = 1 A (SoA layout)
    DeviceVectorField h_oe_static;       // H_oe(x,y,z) for I=1A
    // Host-side immutable mirror of h_oe_static in solver precision so observable
    // snapshots avoid allocating temp host vectors and issuing sync D2H copies.
    std::vector<double> h_oe_static_host_f64_x;
    std::vector<double> h_oe_static_host_f64_y;
    std::vector<double> h_oe_static_host_f64_z;
    std::vector<float> h_oe_static_host_f32_x;
    std::vector<float> h_oe_static_host_f32_y;
    std::vector<float> h_oe_static_host_f32_z;
    bool h_oe_static_host_valid = false;

    // Resolved regional time-domain drives. Bases are flattened [drive][cell]
    // in the selected solver precision; waveform parameters and optional PWL
    // points remain double precision and are read by every RK substage.
    void *regional_field_drive_x = nullptr;
    void *regional_field_drive_y = nullptr;
    void *regional_field_drive_z = nullptr;
    RegionalFieldDriveParams *regional_field_drive_params = nullptr;
    double *regional_field_drive_points = nullptr;
    uint32_t regional_field_drive_count = 0;
    // True when any uploaded drive has a non-constant waveform.
    bool regional_field_drive_time_dependent = false;
    // True when any uploaded drive can jump discontinuously (PULSE or HOST_MULTIPLIER).
    bool regional_field_drive_has_discontinuity = false;
    bool regional_pulse_left_limit = false;
    std::vector<double> regional_pulse_edges_s;
    uint64_t regional_field_drive_point_count = 0;
    // Host copies of drive parameters/knots for once-per-stage host multiplier precomputation.
    std::vector<RegionalFieldDriveParams> regional_field_drive_params_host;
    std::vector<double> regional_field_drive_points_host;
    // Host copies for HOST_MULTIPLIER drives, indexed by their slot: the
    // validated time program and the clock offset of the drive.
    std::vector<std::vector<double>> regional_field_drive_host_programs;
    std::vector<double> regional_field_drive_host_time_offsets;

    // Execution
    fullmag_fdm_precision precision;
    fullmag_fdm_integrator integrator;
    // Chosen before resolving the required operators, never inferred from dt.
    bool static_field_probe = false;
    fullmag_fdm_stats_mode stats_mode = FULLMAG_FDM_STATS_FULL;
    uint32_t stats_stride = 1;
    uint64_t stats_quantity_mask = FULLMAG_FDM_STATS_QUANTITY_ALL;
    bool disable_precession = false;

    // Hot-loop host-boundary audit for scalar control/readback decisions.
    uint64_t hot_loop_d2h_bytes = 0;
    uint64_t hot_loop_host_sync_count = 0;
    uint64_t hot_loop_control_scalar_d2h_bytes = 0;
    uint64_t hot_loop_control_scalar_host_sync_count = 0;

    // FDM-GPU-PERF-003 local field/RHS pipeline accounting. These counters
    // record actual CUDA launch boundaries and never synchronize the device.
    uint64_t local_pipeline_fused_field_rhs_launch_count = 0;
    uint64_t local_pipeline_unfused_effective_field_launch_count = 0;
    uint64_t local_pipeline_unfused_rhs_launch_count = 0;
    uint64_t local_pipeline_captured_fused_field_rhs_node_count = 0;
    uint64_t local_pipeline_captured_unfused_effective_field_node_count = 0;
    uint64_t local_pipeline_captured_unfused_rhs_node_count = 0;
    uint64_t local_pipeline_graph_attempt_execution_count = 0;
    uint64_t local_pipeline_graph_fused_field_rhs_execution_count = 0;
    uint64_t local_pipeline_graph_unfused_effective_field_execution_count = 0;
    uint64_t local_pipeline_graph_unfused_rhs_execution_count = 0;
    uint64_t local_pipeline_graph_capture_fused_baseline = 0;
    uint64_t local_pipeline_graph_capture_unfused_field_baseline = 0;
    uint64_t local_pipeline_graph_capture_unfused_rhs_baseline = 0;
    uint64_t local_pipeline_pending_graph_fused_nodes = 0;
    uint64_t local_pipeline_pending_graph_unfused_field_nodes = 0;
    uint64_t local_pipeline_pending_graph_unfused_rhs_nodes = 0;
    uint64_t local_pipeline_pending_graph_k1_fused_nodes = 0;
    uint64_t local_pipeline_pending_graph_k1_unfused_field_nodes = 0;
    uint64_t local_pipeline_pending_graph_k1_unfused_rhs_nodes = 0;
    uint64_t local_pipeline_pending_graph_attempt_fused_nodes = 0;
    uint64_t local_pipeline_pending_graph_attempt_unfused_field_nodes = 0;
    uint64_t local_pipeline_pending_graph_attempt_unfused_rhs_nodes = 0;
    uint64_t local_pipeline_current_graph_fused_nodes = 0;
    uint64_t local_pipeline_current_graph_unfused_field_nodes = 0;
    uint64_t local_pipeline_current_graph_unfused_rhs_nodes = 0;
    uint64_t local_pipeline_current_graph_k1_fused_nodes = 0;
    uint64_t local_pipeline_current_graph_k1_unfused_field_nodes = 0;
    uint64_t local_pipeline_current_graph_k1_unfused_rhs_nodes = 0;
    uint64_t local_pipeline_current_graph_attempt_fused_nodes = 0;
    uint64_t local_pipeline_current_graph_attempt_unfused_field_nodes = 0;
    uint64_t local_pipeline_current_graph_attempt_unfused_rhs_nodes = 0;
    bool local_pipeline_accounting_valid = true;
    // Cheap mirror of the receipt phase boundary. CUDA launch sites use this
    // instead of taking the execution-receipt lock for every submission.
    bool local_pipeline_solver_phase_active = false;
    // Native parity contracts use this to retain the historical two-launch
    // realization as an oracle. Production callers never mutate this flag.
    bool local_pipeline_force_unfused_for_testing = false;

    // FDM-GPU-PERF-004 allocation/plan accounting. The live allocation map is
    // populated during setup. Any device allocation after setup is itself a
    // contract violation and makes the receipt fail closed.
    std::unordered_map<void *, uint64_t> gpu_workspace_live_allocations;
    uint64_t gpu_workspace_revision = 1;
    uint64_t gpu_workspace_current_device_bytes = 0;
    uint64_t gpu_workspace_peak_device_bytes = 0;
    uint64_t gpu_workspace_total_device_allocation_count = 0;
    uint64_t gpu_workspace_total_device_allocation_bytes = 0;
    uint64_t gpu_workspace_setup_device_allocation_count = 0;
    uint64_t gpu_workspace_setup_device_allocation_bytes = 0;
    uint64_t gpu_workspace_step_device_allocation_count = 0;
    uint64_t gpu_workspace_step_device_allocation_bytes = 0;
    uint64_t gpu_workspace_total_fft_plan_creation_count = 0;
    uint64_t gpu_workspace_setup_fft_plan_creation_count = 0;
    uint64_t gpu_workspace_step_fft_plan_creation_count = 0;
    uint64_t gpu_workspace_observed_step_count = 0;
    bool gpu_workspace_accounting_valid = true;
    bool gpu_workspace_setup_complete = false;
    bool gpu_workspace_step_active = false;

    // Keep transport binding changes outside the entire public step.
    std::atomic_flag gpu_step_transport_busy = ATOMIC_FLAG_INIT;

    // Measured host-boundary and operator realization receipt. Accounting is
    // allocation-free and never invokes CUDA APIs or synchronization.
    std::shared_ptr<ExecutionReceiptState> execution_receipt =
        std::make_shared<ExecutionReceiptState>();
    fullmag_cuda_wait_mode_provenance_v1 cuda_wait_mode_provenance{
        FULLMAG_CUDA_WAIT_MODE_PROVENANCE_ABI_V1,
        static_cast<uint32_t>(sizeof(fullmag_cuda_wait_mode_provenance_v1)),
        FULLMAG_CUDA_WAIT_MODE_REQUEST_DEFAULT,
        FULLMAG_CUDA_WAIT_MODE_RESOLUTION_CUDA_DEFAULT,
        FULLMAG_CUDA_WAIT_MODE_EFFECTIVE_UNKNOWN,
        0};
    bool cuda_wait_mode_provenance_valid = false;
    fullmag_fdm_checkpoint_execution_identity_v3 checkpoint_execution_identity_v3{};
    bool checkpoint_execution_identity_v3_valid = false;
    fullmag_fdm_workspace_dependency_identity_v1 workspace_dependency_identity_v1{};
    bool workspace_dependency_identity_v1_valid = false;


    // Step counter
    uint64_t step_count = 0;
    double current_time = 0.0;
    // Accepted stochastic interval identity is independent of retry attempts.
    uint64_t accepted_step_index = 0;
    uint64_t accepted_state_revision = 1;
    uint64_t rhs_source_revision = 1;
    uint64_t rhs_field_revision = 1;
    uint64_t rhs_transport_revision = 1;
    uint64_t projection_policy_identity = 1;

    // Non-owning adapter to transport-owned stage solve and torque storage.
    GpuTransportRhsBinding gpu_transport_rhs;
    uint64_t gpu_transport_owner_id = 0;
    // Monotonic per-context attempt identity.  Unlike step_count, this is not
    // rewound when a coupled transport attempt is rejected and retried.
    uint64_t gpu_transport_attempt_generation = 0;
    uint64_t gpu_transport_active_attempt_id = 0;
    // Test-only completion boundary selected by the bound transport owner.
    // Zero is the production path.
    uint32_t gpu_transport_test_completion_fault = 0;
    bool gpu_transport_test_force_adaptive_retry = false;
    // Test-only one-shot StepTransactionPhase value. Zero disables injection;
    // production code never sets this field.
    uint32_t step_transaction_test_failure_phase = 0;

    // Device state (SoA layout)
    DeviceVectorField m;      // magnetization
    // Device-resident Frozen Spins payload. The mask is consumed by every
    // LLG RHS kernel after all physical torque sources have been assembled;
    // the reference is retained for exact accepted-state restore/checkpoint
    // handling without a host round-trip.
    uint8_t *frozen_mask = nullptr;
    DeviceVectorField frozen_reference;
    DeviceVectorField h_ex;   // exchange field
    DeviceVectorField h_demag;// demag field
    // Full-domain observable demag field. Unlike h_demag, this is never
    // masked by active_mask and is not consumed by the LLG hot loop.
    DeviceVectorField h_demag_visual;
    // Full-domain observable effective field. The solver keeps `work` masked
    // for the LLG hot loop; this buffer combines the solver result on active
    // cells with the unmasked demag field in the Airbox.
    DeviceVectorField h_eff_visual;
    DeviceVectorField h_ani;  // anisotropy field
    DeviceVectorField h_rotated_dmi; // rotated interfacial DMI observable field
    // Per-cell energy-density observable scratch [J/m^3], one scalar/cell.
    void *energy_density = nullptr;
    DeviceVectorField k1;     // RHS stage 1 (all integrators)
    DeviceVectorField tmp;    // predictor state / scratch
    // Transaction-owned accepted m snapshot for an active bound transport
    // step.  Integrators may freely reuse tmp without weakening rollback.
    DeviceVectorField gpu_transport_pre_step_m;
    DeviceVectorField gpu_transport_pre_step_abm_f_n;
    DeviceVectorField gpu_transport_pre_step_abm_f_n1;
    DeviceVectorField gpu_transport_pre_step_abm_f_n2;
    // ABM history rotates field handles after a successful trial. Retain the
    // original handles for rollback; the history data remains untouched.
    DeviceVectorField gpu_transport_pre_step_abm_handles[4]{};
    bool gpu_transport_pre_step_m_valid = false;
    // The nonlinear/Verlet integrator owns this snapshot. Only the matching
    // transaction may restore it after a late failure.
    bool elasto_pre_step_valid = false;
    bool gpu_transport_pre_step_abm_valid = false;
    bool multilayer_pre_step_m_valid = false;
    uint64_t gpu_transport_pre_step_step_count = 0;
    uint64_t gpu_transport_pre_step_accepted_step_index = 0;
    uint64_t gpu_transport_pre_step_accepted_state_revision = 1;
    double gpu_transport_pre_step_current_time = 0.0;
    double gpu_transport_pre_step_current_dt = 0.0;
    bool gpu_transport_pre_step_adaptive_has_previous_error = false;
    double gpu_transport_pre_step_adaptive_previous_error = 0.0;
    uint32_t gpu_transport_pre_step_abm_startup = 0;
    double gpu_transport_pre_step_abm_last_dt = 0.0;
    DeviceVectorField work;   // effective field / scratch
    // Per-step cached stochastic thermal field H_th (allocated only when temperature > 0).
    DeviceVectorField thermal_noise;
    // Hysteresis supervisor pre-allocated VRAM ring buffer slots (single-grid).
    std::vector<DeviceVectorField> supervisor_ring_slots;
    uint32_t supervisor_ring_slot_count = 0;
    bool supervisor_has_saved_adaptive_enabled = false;
    bool supervisor_saved_adaptive_enabled = false;
    bool thermal_noise_cache_valid = false;
    uint64_t thermal_noise_cached_step_index = 0;
    uint64_t thermal_noise_cached_dt_bits = 0;
    uint64_t thermal_noise_cached_temperature_bits = 0;
    uint64_t thermal_noise_cached_seed = 0;

    // --- DP45-specific stage buffers ---
    DeviceVectorField k2, k3, k4, k5, k6;
    DeviceVectorField k_fsal; // FSAL: k7 from prev accepted step = k1 for next
    bool              fsal_valid = false;
    bool fsal_pending = false;
    uint64_t fsal_accepted_state_revision = 0;
    uint64_t fsal_accepted_time_bits = 0;
    uint64_t fsal_accepted_dt_bits = 0;
    uint64_t fsal_source_revision = 0;
    uint64_t fsal_field_revision = 0;
    uint64_t fsal_transport_revision = 0;
    uint64_t fsal_transport_state_identity = 0;
    uint64_t fsal_projection_policy_identity = 0;
    uint32_t fsal_integrator_identity = 0;
    uint32_t fsal_precision_identity = 0;
    uint64_t pending_fsal_accepted_state_revision = 0;
    uint64_t pending_fsal_accepted_time_bits = 0;
    uint64_t pending_fsal_accepted_dt_bits = 0;
    uint64_t pending_fsal_source_revision = 0;
    uint64_t pending_fsal_field_revision = 0;
    uint64_t pending_fsal_transport_revision = 0;
    uint64_t pending_fsal_transport_state_identity = 0;
    uint64_t pending_fsal_projection_policy_identity = 0;
    uint32_t pending_fsal_integrator_identity = 0;
    uint32_t pending_fsal_precision_identity = 0;
    struct MechanicalGrid {
        double origin = 0.0;
        double dt = 0.0;
        uint64_t steps = 0;
    } mechanical_grid, pending_mechanical_grid, gpu_transport_pre_step_mechanical_grid;
    bool accepted_step_pending = false;
    uint64_t pending_step_count = 0;
    double pending_time = 0.0;
    double pending_dt = 0.0;
    bool step_fsal_reused = false;
    fullmag_fdm_fsal_invalidation_reason fsal_invalidation_reason =
        FULLMAG_FDM_FSAL_INVALIDATION_CACHE_EMPTY;
    uint64_t fsal_invalidation_count = 0;
    uint64_t fsal_invalidation_reason_counts
        [FULLMAG_FDM_FSAL_INVALIDATION_REASON_COUNT]{};
    uint64_t rhs_evaluations_saved = 0;
    uint64_t thermal_rng_draws = 0;
    uint64_t stale_publication_count = 0;
    uint64_t transaction_commit_count = 0;
    bool step_transaction_accounting_valid = true;
    // Monotonic identity for every single-grid step transaction. This is
    // deliberately separate from the optional transport attempt identity.
    uint64_t step_transaction_attempt_generation = 0;
    uint64_t step_transaction_capture_count = 0;
    uint64_t step_transaction_rollback_count = 0;
    uint64_t step_transaction_capture_d2d_bytes = 0;
    uint64_t step_transaction_rollback_d2d_bytes = 0;
    uint64_t step_transaction_rollback_latency_total_ns = 0;
    uint64_t step_transaction_rollback_latency_max_ns = 0;
    bool step_transaction_rollback_sample_pending = false;
    uint64_t step_transaction_pending_rollback_d2d_bytes = 0;
    uint64_t step_transaction_pending_rollback_latency_ns = 0;
    bool observables_valid = false;
    EndpointFieldCache endpoint_field_cache{};

    // Complete v2 timestep policy (fixed unless explicitly enabled).
    bool adaptive_enabled = false;
    fullmag_fdm_adaptive_tolerance_mode adaptive_tolerance_mode = FULLMAG_FDM_ADAPTIVE_MAX_ERROR;
    double adaptive_atol = 0.0;
    double adaptive_rtol = 0.0;
    // Nonzero only inside a validated, single-step RK45 endpoint transaction.
    double single_rk45_stage_end_s = 0.0;
    double adaptive_dt_min    = 1e-18;
    double adaptive_dt_max    = 1e-10;
    double adaptive_safety = 0.8;
    double adaptive_growth_limit = 2.0;
    double adaptive_shrink_limit = 0.2;
    bool adaptive_canonical_controller = false;
    bool adaptive_has_previous_error = false;
    double adaptive_previous_error = 0.0;
    uint32_t adaptive_rejected_attempts = 0;
    fullmag_fdm_adaptive_attempt_v1 *adaptive_attempt_trace_device = nullptr;
    uint32_t adaptive_attempt_trace_count = 0;
#if FULLMAG_HAS_CUDA
    cudaGraph_t adaptive_step_graph = nullptr;
    cudaGraphExec_t adaptive_step_graph_exec = nullptr;
    cudaGraph_t adaptive_step_graph_body = nullptr;
    cudaGraph_t adaptive_step_graph_k1_body = nullptr;
    cudaGraphConditionalHandle adaptive_step_active_handle{};
    cudaGraphConditionalHandle adaptive_fsal_copy_handle{};
    cudaGraphConditionalHandle adaptive_k1_compute_handle{};
    cudaGraphConditionalHandle adaptive_loop_handle{};
    cudaStream_t adaptive_graph_capture_stream = nullptr;
#endif
    bool adaptive_graph_capture_active = false;
    bool adaptive_graph_has_k1_stage = false;
    uint32_t adaptive_graph_integrator = 0;
    uint32_t adaptive_graph_precision = 0;
    uint64_t adaptive_graph_source_revision = 0;
    uint64_t adaptive_graph_field_revision = 0;
    uint64_t adaptive_graph_transport_revision = 0;
    uint64_t adaptive_graph_projection_policy_identity = 0;
    uint64_t adaptive_graph_build_count = 0;
    uint64_t adaptive_graph_launch_count = 0;
    uint64_t adaptive_graph_recapture_count = 0;
    bool adaptive_graph_build_is_recapture = false;
    uint64_t adaptive_terminal_control_d2h_bytes = 0;
    uint64_t adaptive_terminal_control_host_sync_count = 0;
    uint64_t adaptive_step_completion_host_sync_count = 0;
    uint64_t adaptive_stats_none_host_sync_count = 0;
    uint64_t adaptive_public_batch_call_count = 0;
    bool adaptive_execution_accounting_valid = true;
    bool adaptive_numerics_accounting_valid = true;
    uint64_t adaptive_numerics_terminal_observation_count = 0;
    uint64_t adaptive_numerics_decision_comparison_count = 0;
    uint64_t adaptive_numerics_decision_divergence_count = 0;
    double adaptive_numerics_last_terminal_error = 0.0;
    double adaptive_numerics_last_terminal_norm_defect = 0.0;
    double adaptive_numerics_last_terminal_spin_rotation = 0.0;
    double adaptive_numerics_max_attempt_error = 0.0;
    double adaptive_numerics_max_attempt_norm_defect = 0.0;
    double adaptive_numerics_max_attempt_spin_rotation = 0.0;
    bool has_adaptive_max_spin_rotation = false;
    double adaptive_max_spin_rotation = 0.0;
    bool has_adaptive_norm_tolerance = false;
    double adaptive_norm_tolerance = 0.0;

    // --- ABM3-specific history buffers ---
    DeviceVectorField abm_f_n;       // RHS at step n
    DeviceVectorField abm_f_n1;      // RHS at step n-1
    DeviceVectorField abm_f_n2;      // RHS at step n-2
    uint32_t          abm_startup = 0; // counts 0..3 Heun warmup steps
    double            abm_last_dt = 0.0;

    uint8_t *active_mask = nullptr;
    uint32_t *region_mask = nullptr;
    // Per-connection exchange stiffness [J/m] on the +x/+y/+z connection of
    // each cell (note 0104, material-fdm-connection-coefficient). Null means
    // the uniform operator: every existing connection uses A.
    double *exchange_face_xp = nullptr;
    double *exchange_face_yp = nullptr;
    double *exchange_face_zp = nullptr;
    bool has_exchange_faces = false;
    // Optional cellwise saturation magnetization [A/m] and Gilbert damping.
    // Null means the scalar Ms / alpha above.
    double *ms_field = nullptr;
    double *alpha_field = nullptr;

    // Periodicity: per-axis PBC flags for exchange wrapping
    bool periodic_x = false;
    bool periodic_y = false;
    bool periodic_z = false;

    // Boundary correction (T0 / T1)
    uint8_t boundary_tier = 0;     // 0=none, 1=volume, 2=full
    double  phi_floor = 0.05;
    double  delta_min = 0.0;       // computed as 0.1*min(dx,dy,dz) if zero
    double *volume_fraction = nullptr;  // f64[cell_count]
    double *face_link_xp = nullptr;
    double *face_link_xm = nullptr;
    double *face_link_yp = nullptr;
    double *face_link_ym = nullptr;
    double *face_link_zp = nullptr;
    double *face_link_zm = nullptr;
    // T1 only: intersection distances
    double *delta_xp = nullptr;
    double *delta_xm = nullptr;
    double *delta_yp = nullptr;
    double *delta_ym = nullptr;
    double *delta_zp = nullptr;
    double *delta_zm = nullptr;
    // Sparse demag boundary correction
    bool     has_demag_boundary_corr = false;
    uint32_t demag_corr_target_count = 0;
    uint32_t demag_corr_stencil_size = 0;
    int32_t *demag_corr_target_idx = nullptr;
    int32_t *demag_corr_source_idx = nullptr;
    double  *demag_corr_tensor = nullptr;

    double *reduction_scratch = nullptr;
    uint64_t reduction_scratch_len = 0;
    double *reduction_scratch_aux = nullptr;
    uint64_t reduction_scratch_aux_len = 0;
    AdaptiveDeviceControl *adaptive_policy_scratch = nullptr;
    AdaptiveDeviceBatchState *adaptive_batch_state = nullptr;
    AdaptiveDeviceControl *adaptive_accepted_batch = nullptr;
    void *preview_download_scratch = nullptr;
    uint64_t preview_download_scratch_len_bytes = 0;
    std::vector<uint8_t> active_mask_host;
    std::vector<uint32_t> region_mask_host;
    // x_plus, y_plus, z_plus concatenated; feeds the workspace identity.
    std::vector<double> exchange_faces_host;

    // Demag FFT resources
    uint32_t fft_nx = 0;
    uint32_t fft_ny = 0;
    uint32_t fft_nz = 0;
    uint32_t fft_half_nx = 0;          // fft_nx / 2 + 1 (Hermitian half-spectrum X dim)
    uint64_t fft_cell_count = 0;       // fft_nx * fft_ny * fft_nz (logical transform size)
    uint64_t fft_half_cell_count = 0;  // fft_half_nx * fft_ny * fft_nz (complex elements per component)
    uint64_t fft_real_stride = 0;      // 2 * fft_half_cell_count (real elements per component, pitch = 2 * fft_half_nx)
    uint64_t fft_component_stride = 0;
    void *fft_x = nullptr;
    void *fft_y = nullptr;
    void *fft_z = nullptr;
    void *fft_work_area = nullptr;
    uint64_t fft_work_area_bytes = 0;
    DeviceDemagKernel demag_kernel;
#if FULLMAG_HAS_CUDA
    cufftHandle fft_plan = 0;          // Forward plan (D2Z / R2C)
    cufftHandle fft_plan_inv = 0;      // Inverse plan (Z2D / C2R)
#else
    void *fft_plan = nullptr;
    void *fft_plan_inv = nullptr;
#endif
    bool fft_plan_valid = false;
    bool fft_plan_inv_valid = false;
    bool fft_components_share_allocation = false;
    bool fft_workspace_bound_to_multilayer_cache = false;
    std::vector<DeviceMultilayerFftWorkspace> multilayer_fft_workspaces;
    // Device-resident D-07 source/destination spectra.  The component arrays
    // are laid out as [layer][component][fft_cell] and use the existing
    // batch=3 cuFFT plan one layer at a time, so one refresh has L forward and
    // L inverse transforms while all L^2 tensor products stay on the device.
    void *multilayer_batch_source_fft_x = nullptr;
    void *multilayer_batch_source_fft_y = nullptr;
    void *multilayer_batch_source_fft_z = nullptr;
    void *multilayer_batch_destination_fft_x = nullptr;
    void *multilayer_batch_destination_fft_y = nullptr;
    void *multilayer_batch_destination_fft_z = nullptr;
    uint64_t multilayer_batch_component_stride = 0;
    uint64_t multilayer_batch_layer_stride = 0;
    uint32_t multilayer_batch_layer_count = 0;
    bool multilayer_batch_components_share_allocation = false;
    MultilayerDemagStageCounters multilayer_demag_stage_counters;
    void *compute_stream = nullptr;      // cudaStream_t
    void *compute_ready_event = nullptr; // cudaEvent_t
    void *compute_done_event = nullptr;  // cudaEvent_t

    // Device info cache
    fullmag_fdm_device_info device_info_cache;
    bool device_info_valid = false;

    // Error state
    std::string last_error;

    std::shared_ptr<AsyncFieldSnapshotPool> async_field_snapshot_pool;
    bool enable_async_preview_pool = true;
    std::shared_ptr<AsyncPreviewSnapshotPool> async_preview_snapshot_pool;

    // Native FDM ABI v2 multilayer staging. These buffers are uploaded and
    // stepped separately from the legacy single-grid state.
    bool has_multilayer_plan_v2 = false;
    // Pending endpoint observable field mask produced by a multilayer step
    // attempt; published into endpoint_field_cache only on step commit.
    uint64_t multilayer_pending_endpoint_field_mask = 0;
    // Valid only after the DMI launcher has cleared every multilayer channel.
    // Active DMI invalidates it before writing any nonzero candidate field.
    bool multilayer_dmi_zero_fields_valid = false;
    bool multilayer_xy_periodic = false;
    // Lazily allocated once for FP64 multilayer PG-BB scalar reductions.
    bool multilayer_bb_history_valid = false;
    bool multilayer_bb_evaluation_valid = false;
    double *multilayer_bb_partials = nullptr;
    double *multilayer_bb_scalars = nullptr;
    double *multilayer_bb_host_pinned = nullptr;
    uint64_t multilayer_bb_partial_capacity = 0;
    uint64_t multilayer_bb_host_pinned_capacity = 0;
    // Lazily allocated once for lightweight GPU multilayer scalar snapshots.
    double *multilayer_scalar_partials = nullptr;
    double *multilayer_scalar_results = nullptr;
    double *multilayer_scalar_host_pinned = nullptr;
    uint64_t multilayer_scalar_partial_capacity = 0;
    uint32_t multilayer_scalar_layer_capacity = 0;
    // Lazily allocated once for single-layer PG-BB / NCG scalar reductions.
    bool single_layer_bb_history_valid = false;
    bool single_layer_bb_evaluation_valid = false;
    double *single_layer_bb_partials = nullptr;
    double *single_layer_bb_scalars = nullptr;
    uint64_t single_layer_bb_partial_capacity = 0;
    DeviceVectorField single_layer_ncg_dir{};
    std::vector<DeviceMultilayerLayer> multilayer_layers;
    std::vector<DeviceMultilayerTensorKernel> multilayer_kernels;
    bool has_multilayer_mtj = false;
    std::vector<DeviceMultilayerMtjIecInterface> mtj_iec_interfaces;
    std::vector<DeviceMultilayerMtjEbInterface> mtj_eb_interfaces;
    std::vector<DeviceMultilayerMtjIpmaInterface> mtj_ipma_interfaces;
    void **mtj_layer_mx = nullptr;
    void **mtj_layer_my = nullptr;
    void **mtj_layer_mz = nullptr;
    const uint8_t **mtj_layer_active_mask = nullptr;
    double *mtj_energy_partials = nullptr;
    uint64_t mtj_energy_partial_capacity = 0;
    double *mtj_layer_e_ex = nullptr;
    double *mtj_layer_e_ani = nullptr;
    MultilayerMtjTransportState *mtj_transport = nullptr;
    MultilayerMtjCircuitState *mtj_circuit = nullptr;
    MultilayerMtjOerstedState *mtj_oersted = nullptr;
    MultilayerMtjObservablesState *mtj_observables = nullptr;
    struct Tier2MultilayerTransportState *tier2_transport = nullptr;

    // Cooperative interrupt hook for interactive control-plane.
    fullmag_fdm_interrupt_poll_fn interrupt_poll = nullptr;
    void *interrupt_poll_user_data = nullptr;
    bool step_interrupted = false;

    // Native CUDA elastodynamics workspace (Task 8: fdm_gpu_cuda).
    elastodynamics::ElastodynamicsDeviceWorkspace *elasto_ws = nullptr;
    bool has_elastodynamics_v1 = false;
    bool has_piezoelectricity_v1 = false;
    uint32_t elasto_mode = 0;
    uint32_t elasto_scheme = 0;
    uint32_t elasto_solver_resolved = 0;
};

inline bool context_gpu_workspace_checked_add(
    Context &ctx,
    uint64_t &value,
    uint64_t increment)
{
    if (increment > std::numeric_limits<uint64_t>::max() - value) {
        ctx.gpu_workspace_accounting_valid = false;
        return false;
    }
    value += increment;
    return true;
}

inline void context_note_gpu_workspace_allocation(
    Context &ctx,
    void *pointer,
    uint64_t bytes)
{
    if (pointer == nullptr) {
        ctx.gpu_workspace_accounting_valid = false;
        return;
    }
    try {
        const auto inserted =
            ctx.gpu_workspace_live_allocations.emplace(pointer, bytes).second;
        if (!inserted) {
            ctx.gpu_workspace_accounting_valid = false;
            return;
        }
    } catch (const std::bad_alloc &) {
        ctx.gpu_workspace_accounting_valid = false;
        return;
    }
    context_gpu_workspace_checked_add(
        ctx, ctx.gpu_workspace_total_device_allocation_count, 1);
    context_gpu_workspace_checked_add(
        ctx, ctx.gpu_workspace_total_device_allocation_bytes, bytes);
    context_gpu_workspace_checked_add(
        ctx, ctx.gpu_workspace_current_device_bytes, bytes);
    if (ctx.gpu_workspace_step_active) {
        context_gpu_workspace_checked_add(
            ctx, ctx.gpu_workspace_step_device_allocation_count, 1);
        context_gpu_workspace_checked_add(
            ctx, ctx.gpu_workspace_step_device_allocation_bytes, bytes);
    }
    if (ctx.gpu_workspace_current_device_bytes >
        ctx.gpu_workspace_peak_device_bytes) {
        ctx.gpu_workspace_peak_device_bytes =
            ctx.gpu_workspace_current_device_bytes;
    }
    context_gpu_workspace_checked_add(ctx, ctx.gpu_workspace_revision, 1);
}

inline void context_note_gpu_workspace_free(Context &ctx, void *pointer) {
    if (pointer == nullptr) return;
    const auto allocation = ctx.gpu_workspace_live_allocations.find(pointer);
    if (allocation == ctx.gpu_workspace_live_allocations.end()) {
        ctx.gpu_workspace_accounting_valid = false;
        return;
    }
    if (allocation->second > ctx.gpu_workspace_current_device_bytes) {
        ctx.gpu_workspace_accounting_valid = false;
        return;
    }
    ctx.gpu_workspace_current_device_bytes -= allocation->second;
    ctx.gpu_workspace_live_allocations.erase(allocation);
    context_gpu_workspace_checked_add(ctx, ctx.gpu_workspace_revision, 1);
}

inline void context_note_gpu_workspace_fft_plan_creation(Context &ctx) {
    context_gpu_workspace_checked_add(
        ctx, ctx.gpu_workspace_total_fft_plan_creation_count, 1);
    if (ctx.gpu_workspace_step_active) {
        context_gpu_workspace_checked_add(
            ctx, ctx.gpu_workspace_step_fft_plan_creation_count, 1);
    }
    context_gpu_workspace_checked_add(ctx, ctx.gpu_workspace_revision, 1);
}

inline void context_mark_gpu_workspace_setup_complete(Context &ctx) {
    ctx.gpu_workspace_setup_device_allocation_count =
        ctx.gpu_workspace_total_device_allocation_count;
    ctx.gpu_workspace_setup_device_allocation_bytes =
        ctx.gpu_workspace_total_device_allocation_bytes;
    ctx.gpu_workspace_setup_fft_plan_creation_count =
        ctx.gpu_workspace_total_fft_plan_creation_count;
    ctx.gpu_workspace_setup_complete = true;
}

class GpuWorkspaceStepAccountingGuard {
public:
    explicit GpuWorkspaceStepAccountingGuard(Context &ctx) : ctx_(ctx) {
        if (ctx_.gpu_workspace_step_active) {
            ctx_.gpu_workspace_accounting_valid = false;
            return;
        }
        ctx_.gpu_workspace_step_active = true;
        owns_boundary_ = true;
    }

    ~GpuWorkspaceStepAccountingGuard() {
        if (!owns_boundary_) return;
        ctx_.gpu_workspace_step_active = false;
        context_gpu_workspace_checked_add(
            ctx_, ctx_.gpu_workspace_observed_step_count, 1);
    }

    GpuWorkspaceStepAccountingGuard(
        const GpuWorkspaceStepAccountingGuard &) = delete;
    GpuWorkspaceStepAccountingGuard &operator=(
        const GpuWorkspaceStepAccountingGuard &) = delete;

private:
    Context &ctx_;
    bool owns_boundary_ = false;
};

#if FULLMAG_HAS_CUDA
cudaError_t context_gpu_workspace_cuda_malloc_raw(
    Context &ctx,
    void **destination,
    size_t bytes);

template <typename T>
inline cudaError_t context_gpu_workspace_cuda_malloc(
    Context &ctx,
    T **destination,
    size_t bytes)
{
    return context_gpu_workspace_cuda_malloc_raw(
        ctx, reinterpret_cast<void **>(destination), bytes);
}

cudaError_t context_gpu_workspace_cuda_free(Context &ctx, void *pointer);
cufftResult context_gpu_workspace_cufft_create(
    Context &ctx,
    cufftHandle *plan);
#endif

inline void context_record_local_pipeline_submission(
    Context &ctx,
    uint64_t &direct_counter,
    uint64_t &captured_node_counter)
{
    uint64_t *counter = nullptr;
    if (ctx.adaptive_graph_capture_active) {
        counter = &captured_node_counter;
    } else if (ctx.local_pipeline_solver_phase_active) {
        counter = &direct_counter;
    } else {
        return;
    }
    if (*counter == UINT64_MAX) {
        ctx.local_pipeline_accounting_valid = false;
        return;
    }
    ++(*counter);
}

inline bool context_local_pipeline_checked_add(
    Context &ctx,
    uint64_t &counter,
    uint64_t increment)
{
    if (counter > UINT64_MAX - increment) {
        ctx.local_pipeline_accounting_valid = false;
        return false;
    }
    counter += increment;
    return true;
}

inline bool context_local_pipeline_checked_product(
    Context &ctx,
    uint64_t left,
    uint64_t right,
    uint64_t &result)
{
    if (left != 0 && right > UINT64_MAX / left) {
        ctx.local_pipeline_accounting_valid = false;
        return false;
    }
    result = left * right;
    return true;
}

inline void context_begin_local_pipeline_graph_capture(Context &ctx) {
    ctx.local_pipeline_graph_capture_fused_baseline =
        ctx.local_pipeline_captured_fused_field_rhs_node_count;
    ctx.local_pipeline_graph_capture_unfused_field_baseline =
        ctx.local_pipeline_captured_unfused_effective_field_node_count;
    ctx.local_pipeline_graph_capture_unfused_rhs_baseline =
        ctx.local_pipeline_captured_unfused_rhs_node_count;
    ctx.local_pipeline_pending_graph_fused_nodes = 0;
    ctx.local_pipeline_pending_graph_unfused_field_nodes = 0;
    ctx.local_pipeline_pending_graph_unfused_rhs_nodes = 0;
    ctx.local_pipeline_pending_graph_k1_fused_nodes = 0;
    ctx.local_pipeline_pending_graph_k1_unfused_field_nodes = 0;
    ctx.local_pipeline_pending_graph_k1_unfused_rhs_nodes = 0;
    ctx.local_pipeline_pending_graph_attempt_fused_nodes = 0;
    ctx.local_pipeline_pending_graph_attempt_unfused_field_nodes = 0;
    ctx.local_pipeline_pending_graph_attempt_unfused_rhs_nodes = 0;
}

inline bool context_finish_local_pipeline_graph_k1_capture(Context &ctx) {
    if (ctx.local_pipeline_captured_fused_field_rhs_node_count <
            ctx.local_pipeline_graph_capture_fused_baseline ||
        ctx.local_pipeline_captured_unfused_effective_field_node_count <
            ctx.local_pipeline_graph_capture_unfused_field_baseline ||
        ctx.local_pipeline_captured_unfused_rhs_node_count <
            ctx.local_pipeline_graph_capture_unfused_rhs_baseline) {
        ctx.local_pipeline_accounting_valid = false;
        return false;
    }
    ctx.local_pipeline_pending_graph_k1_fused_nodes =
        ctx.local_pipeline_captured_fused_field_rhs_node_count -
        ctx.local_pipeline_graph_capture_fused_baseline;
    ctx.local_pipeline_pending_graph_k1_unfused_field_nodes =
        ctx.local_pipeline_captured_unfused_effective_field_node_count -
        ctx.local_pipeline_graph_capture_unfused_field_baseline;
    ctx.local_pipeline_pending_graph_k1_unfused_rhs_nodes =
        ctx.local_pipeline_captured_unfused_rhs_node_count -
        ctx.local_pipeline_graph_capture_unfused_rhs_baseline;
    ctx.local_pipeline_graph_capture_fused_baseline =
        ctx.local_pipeline_captured_fused_field_rhs_node_count;
    ctx.local_pipeline_graph_capture_unfused_field_baseline =
        ctx.local_pipeline_captured_unfused_effective_field_node_count;
    ctx.local_pipeline_graph_capture_unfused_rhs_baseline =
        ctx.local_pipeline_captured_unfused_rhs_node_count;
    return true;
}

inline bool context_finish_local_pipeline_graph_capture(Context &ctx) {
    if (ctx.local_pipeline_captured_fused_field_rhs_node_count <
            ctx.local_pipeline_graph_capture_fused_baseline ||
        ctx.local_pipeline_captured_unfused_effective_field_node_count <
            ctx.local_pipeline_graph_capture_unfused_field_baseline ||
        ctx.local_pipeline_captured_unfused_rhs_node_count <
            ctx.local_pipeline_graph_capture_unfused_rhs_baseline) {
        ctx.local_pipeline_accounting_valid = false;
        return false;
    }
    ctx.local_pipeline_pending_graph_attempt_fused_nodes =
        ctx.local_pipeline_captured_fused_field_rhs_node_count -
        ctx.local_pipeline_graph_capture_fused_baseline;
    ctx.local_pipeline_pending_graph_attempt_unfused_field_nodes =
        ctx.local_pipeline_captured_unfused_effective_field_node_count -
        ctx.local_pipeline_graph_capture_unfused_field_baseline;
    ctx.local_pipeline_pending_graph_attempt_unfused_rhs_nodes =
        ctx.local_pipeline_captured_unfused_rhs_node_count -
        ctx.local_pipeline_graph_capture_unfused_rhs_baseline;
    ctx.local_pipeline_pending_graph_fused_nodes =
        ctx.local_pipeline_pending_graph_k1_fused_nodes +
        ctx.local_pipeline_pending_graph_attempt_fused_nodes;
    ctx.local_pipeline_pending_graph_unfused_field_nodes =
        ctx.local_pipeline_pending_graph_k1_unfused_field_nodes +
        ctx.local_pipeline_pending_graph_attempt_unfused_field_nodes;
    ctx.local_pipeline_pending_graph_unfused_rhs_nodes =
        ctx.local_pipeline_pending_graph_k1_unfused_rhs_nodes +
        ctx.local_pipeline_pending_graph_attempt_unfused_rhs_nodes;
    return true;
}

inline void context_commit_local_pipeline_graph_template(Context &ctx) {
    ctx.local_pipeline_current_graph_fused_nodes =
        ctx.local_pipeline_pending_graph_fused_nodes;
    ctx.local_pipeline_current_graph_unfused_field_nodes =
        ctx.local_pipeline_pending_graph_unfused_field_nodes;
    ctx.local_pipeline_current_graph_unfused_rhs_nodes =
        ctx.local_pipeline_pending_graph_unfused_rhs_nodes;
    ctx.local_pipeline_current_graph_k1_fused_nodes =
        ctx.local_pipeline_pending_graph_k1_fused_nodes;
    ctx.local_pipeline_current_graph_k1_unfused_field_nodes =
        ctx.local_pipeline_pending_graph_k1_unfused_field_nodes;
    ctx.local_pipeline_current_graph_k1_unfused_rhs_nodes =
        ctx.local_pipeline_pending_graph_k1_unfused_rhs_nodes;
    ctx.local_pipeline_current_graph_attempt_fused_nodes =
        ctx.local_pipeline_pending_graph_attempt_fused_nodes;
    ctx.local_pipeline_current_graph_attempt_unfused_field_nodes =
        ctx.local_pipeline_pending_graph_attempt_unfused_field_nodes;
    ctx.local_pipeline_current_graph_attempt_unfused_rhs_nodes =
        ctx.local_pipeline_pending_graph_attempt_unfused_rhs_nodes;
}

inline void context_clear_local_pipeline_graph_template(Context &ctx) {
    ctx.local_pipeline_current_graph_fused_nodes = 0;
    ctx.local_pipeline_current_graph_unfused_field_nodes = 0;
    ctx.local_pipeline_current_graph_unfused_rhs_nodes = 0;
    ctx.local_pipeline_current_graph_k1_fused_nodes = 0;
    ctx.local_pipeline_current_graph_k1_unfused_field_nodes = 0;
    ctx.local_pipeline_current_graph_k1_unfused_rhs_nodes = 0;
    ctx.local_pipeline_current_graph_attempt_fused_nodes = 0;
    ctx.local_pipeline_current_graph_attempt_unfused_field_nodes = 0;
    ctx.local_pipeline_current_graph_attempt_unfused_rhs_nodes = 0;
    ctx.local_pipeline_pending_graph_fused_nodes = 0;
    ctx.local_pipeline_pending_graph_unfused_field_nodes = 0;
    ctx.local_pipeline_pending_graph_unfused_rhs_nodes = 0;
    ctx.local_pipeline_pending_graph_k1_fused_nodes = 0;
    ctx.local_pipeline_pending_graph_k1_unfused_field_nodes = 0;
    ctx.local_pipeline_pending_graph_k1_unfused_rhs_nodes = 0;
    ctx.local_pipeline_pending_graph_attempt_fused_nodes = 0;
    ctx.local_pipeline_pending_graph_attempt_unfused_field_nodes = 0;
    ctx.local_pipeline_pending_graph_attempt_unfused_rhs_nodes = 0;
}

inline void context_record_local_pipeline_graph_attempts(
    Context &ctx,
    uint64_t attempts,
    uint64_t k1_evals = UINT64_MAX)
{
    uint64_t fused_executions = 0;
    uint64_t unfused_field_executions = 0;
    uint64_t unfused_rhs_executions = 0;
    if (ctx.adaptive_graph_has_k1_stage && k1_evals != UINT64_MAX) {
        uint64_t k1_fused = 0;
        uint64_t k1_unfused_field = 0;
        uint64_t k1_unfused_rhs = 0;
        uint64_t attempt_fused = 0;
        uint64_t attempt_unfused_field = 0;
        uint64_t attempt_unfused_rhs = 0;
        if (!context_local_pipeline_checked_product(
                ctx, ctx.local_pipeline_current_graph_k1_fused_nodes,
                k1_evals, k1_fused) ||
            !context_local_pipeline_checked_product(
                ctx, ctx.local_pipeline_current_graph_k1_unfused_field_nodes,
                k1_evals, k1_unfused_field) ||
            !context_local_pipeline_checked_product(
                ctx, ctx.local_pipeline_current_graph_k1_unfused_rhs_nodes,
                k1_evals, k1_unfused_rhs) ||
            !context_local_pipeline_checked_product(
                ctx, ctx.local_pipeline_current_graph_attempt_fused_nodes,
                attempts, attempt_fused) ||
            !context_local_pipeline_checked_product(
                ctx, ctx.local_pipeline_current_graph_attempt_unfused_field_nodes,
                attempts, attempt_unfused_field) ||
            !context_local_pipeline_checked_product(
                ctx, ctx.local_pipeline_current_graph_attempt_unfused_rhs_nodes,
                attempts, attempt_unfused_rhs)) {
            return;
        }
        if (k1_fused > UINT64_MAX - attempt_fused ||
            k1_unfused_field > UINT64_MAX - attempt_unfused_field ||
            k1_unfused_rhs > UINT64_MAX - attempt_unfused_rhs) {
            ctx.local_pipeline_accounting_valid = false;
            return;
        }
        fused_executions = k1_fused + attempt_fused;
        unfused_field_executions = k1_unfused_field + attempt_unfused_field;
        unfused_rhs_executions = k1_unfused_rhs + attempt_unfused_rhs;
    } else if (!context_local_pipeline_checked_product(
                   ctx, ctx.local_pipeline_current_graph_fused_nodes,
                   attempts, fused_executions) ||
               !context_local_pipeline_checked_product(
                   ctx, ctx.local_pipeline_current_graph_unfused_field_nodes,
                   attempts, unfused_field_executions) ||
               !context_local_pipeline_checked_product(
                   ctx, ctx.local_pipeline_current_graph_unfused_rhs_nodes,
                   attempts, unfused_rhs_executions)) {
        return;
    }
    context_local_pipeline_checked_add(
        ctx, ctx.local_pipeline_graph_attempt_execution_count, attempts);
    context_local_pipeline_checked_add(
        ctx, ctx.local_pipeline_graph_fused_field_rhs_execution_count,
        fused_executions);
    context_local_pipeline_checked_add(
        ctx, ctx.local_pipeline_graph_unfused_effective_field_execution_count,
        unfused_field_executions);
    context_local_pipeline_checked_add(
        ctx, ctx.local_pipeline_graph_unfused_rhs_execution_count,
        unfused_rhs_executions);
}

inline void context_note_local_pipeline_fused_field_rhs(Context &ctx) {
    context_record_local_pipeline_submission(
        ctx,
        ctx.local_pipeline_fused_field_rhs_launch_count,
        ctx.local_pipeline_captured_fused_field_rhs_node_count);
}

inline void context_note_local_pipeline_unfused_effective_field(Context &ctx) {
    context_record_local_pipeline_submission(
        ctx,
        ctx.local_pipeline_unfused_effective_field_launch_count,
        ctx.local_pipeline_captured_unfused_effective_field_node_count);
}

inline void context_note_local_pipeline_unfused_rhs(Context &ctx) {
    // An unfused local pipeline is complete only when the field kernel is
    // followed by its matching RHS kernel.  Count the pair here so field-only
    // observable/diagnostic evaluations cannot contaminate solver telemetry.
    context_record_local_pipeline_submission(
        ctx,
        ctx.local_pipeline_unfused_effective_field_launch_count,
        ctx.local_pipeline_captured_unfused_effective_field_node_count);
    context_record_local_pipeline_submission(
        ctx,
        ctx.local_pipeline_unfused_rhs_launch_count,
        ctx.local_pipeline_captured_unfused_rhs_node_count);
}

inline uint64_t endpoint_cache_double_bits(double value) {
    uint64_t bits = 0;
    static_assert(sizeof(bits) == sizeof(value), "double bit width changed");
    std::memcpy(&bits, &value, sizeof(bits));
    return bits;
}

inline uint64_t endpoint_cache_target_state_revision(const Context &ctx) {
    return ctx.accepted_step_pending
        ? ctx.accepted_state_revision + 1
        : ctx.accepted_state_revision;
}

inline double endpoint_cache_target_time(const Context &ctx) {
    return ctx.accepted_step_pending ? ctx.pending_time : ctx.current_time;
}

inline bool context_endpoint_cache_identity_matches(const Context &ctx) {
    const auto &cache = ctx.endpoint_field_cache;
    return cache.accepted_state_revision == endpoint_cache_target_state_revision(ctx) &&
        cache.time_bits == endpoint_cache_double_bits(endpoint_cache_target_time(ctx)) &&
        cache.source_revision == ctx.rhs_source_revision &&
        cache.field_revision == ctx.rhs_field_revision &&
        cache.transport_revision == ctx.rhs_transport_revision &&
        cache.projection_policy_identity == ctx.projection_policy_identity;
}

inline void context_prepare_endpoint_cache_identity(Context &ctx) {
    if (context_endpoint_cache_identity_matches(ctx)) return;
    auto &cache = ctx.endpoint_field_cache;
    if (cache.valid_field_mask != 0 || cache.stats_valid) {
        ++cache.invalidation_count;
    }
    cache.accepted_state_revision = endpoint_cache_target_state_revision(ctx);
    cache.time_bits = endpoint_cache_double_bits(endpoint_cache_target_time(ctx));
    cache.source_revision = ctx.rhs_source_revision;
    cache.field_revision = ctx.rhs_field_revision;
    cache.transport_revision = ctx.rhs_transport_revision;
    cache.projection_policy_identity = ctx.projection_policy_identity;
    cache.valid_field_mask = 0;
    cache.stats_valid = false;
    cache.stats_quantity_mask = 0;
    ctx.observables_valid = false;
}

inline bool context_endpoint_fields_are_fresh(
    const Context &ctx,
    uint64_t required_mask)
{
    return context_endpoint_cache_identity_matches(ctx) &&
        (ctx.endpoint_field_cache.valid_field_mask & required_mask) == required_mask;
}

inline void context_publish_endpoint_fields(Context &ctx, uint64_t field_mask) {
    context_prepare_endpoint_cache_identity(ctx);
    ctx.endpoint_field_cache.valid_field_mask |= field_mask;
    ctx.observables_valid = context_endpoint_fields_are_fresh(
        ctx, OBSERVABLE_ENDPOINT_ALL_FIELDS);
}

inline void context_publish_endpoint_stats(
    Context &ctx,
    const fullmag_fdm_step_stats &stats,
    uint64_t quantity_mask = FULLMAG_FDM_STATS_QUANTITY_ALL)
{
    context_prepare_endpoint_cache_identity(ctx);
    ctx.endpoint_field_cache.stats = stats;
    ctx.endpoint_field_cache.stats_quantity_mask = quantity_mask;
    ctx.endpoint_field_cache.stats_valid = true;
}

inline bool context_copy_endpoint_stats(
    const Context &ctx,
    fullmag_fdm_step_stats *out_stats,
    uint64_t quantity_mask = FULLMAG_FDM_STATS_QUANTITY_ALL)
{
    if (out_stats == nullptr || !context_endpoint_cache_identity_matches(ctx) ||
        !ctx.endpoint_field_cache.stats_valid ||
        (ctx.endpoint_field_cache.stats_quantity_mask & quantity_mask) != quantity_mask) {
        return false;
    }
    *out_stats = ctx.endpoint_field_cache.stats;
    return true;
}

inline void context_clear_endpoint_cache(Context &ctx) {
    auto &cache = ctx.endpoint_field_cache;
    if (cache.valid_field_mask != 0 || cache.stats_valid) {
        ++cache.invalidation_count;
    }
    cache.valid_field_mask = 0;
    cache.stats_valid = false;
    cache.stats_quantity_mask = 0;
    ctx.observables_valid = false;
}

inline void context_begin_endpoint_step_accounting(Context &ctx) {
    auto &cache = ctx.endpoint_field_cache;
    cache.step_exchange_evaluation_baseline = cache.exchange_evaluation_count;
    cache.step_demag_evaluation_baseline = cache.demag_evaluation_count;
    cache.step_demag_forward_fft_baseline = cache.demag_forward_fft_count;
    cache.step_demag_inverse_fft_baseline = cache.demag_inverse_fft_count;
    cache.step_effective_field_evaluation_baseline =
        cache.effective_field_evaluation_count;
    cache.step_energy_reduction_baseline = cache.energy_reduction_count;
}

inline void context_finish_endpoint_step_accounting(Context &ctx) {
    auto &cache = ctx.endpoint_field_cache;
    cache.last_step_exchange_evaluation_count =
        cache.exchange_evaluation_count - cache.step_exchange_evaluation_baseline;
    cache.last_step_demag_evaluation_count =
        cache.demag_evaluation_count - cache.step_demag_evaluation_baseline;
    cache.last_step_demag_forward_fft_count =
        cache.demag_forward_fft_count - cache.step_demag_forward_fft_baseline;
    cache.last_step_demag_inverse_fft_count =
        cache.demag_inverse_fft_count - cache.step_demag_inverse_fft_baseline;
    cache.last_step_effective_field_evaluation_count =
        cache.effective_field_evaluation_count -
        cache.step_effective_field_evaluation_baseline;
    cache.last_step_energy_reduction_count =
        cache.energy_reduction_count - cache.step_energy_reduction_baseline;
}

#if FULLMAG_HAS_CUDA
bool context_create_compute_stream(Context &ctx);
void context_destroy_compute_stream(Context &ctx);
cudaStream_t context_compute_stream(Context &ctx);
cudaStream_t context_orchestration_stream(Context &ctx);
bool enqueue_adaptive_error_policy_device_loop(
    Context &ctx,
    double *device_values,
    uint64_t n,
    uint64_t metric_stride,
    double exponent,
    cudaGraphConditionalHandle loop_handle);
bool context_begin_adaptive_step_graph_build(
    Context &ctx,
    cudaGraph_t &conditional_body);
bool context_adaptive_step_graph_key_matches(
    const Context &ctx,
    uint32_t integrator,
    uint32_t precision);
bool context_adaptive_step_graph_configuration_supported(Context &ctx);
bool context_begin_adaptive_step_graph_body_capture(
    Context &ctx,
    cudaStream_t &capture_stream);
bool context_begin_adaptive_step_graph_fsal_capture(
    Context &ctx,
    cudaStream_t &capture_stream);
bool context_switch_adaptive_step_graph_to_attempt_capture(
    Context &ctx,
    cudaStream_t capture_stream,
    bool k1_enqueued);
bool context_finish_adaptive_step_graph_body_capture(
    Context &ctx,
    cudaStream_t capture_stream,
    bool body_enqueued,
    uint32_t integrator,
    uint32_t precision);
const char *adaptive_device_terminal_reason(uint32_t reason);
bool context_attach_adaptive_step_graph_body(
    Context &ctx,
    cudaGraph_t captured_body);
bool context_finish_adaptive_step_graph_build(Context &ctx);
bool context_launch_adaptive_step_graph(
    Context &ctx,
    const AdaptiveDeviceControl &initial_control,
    AdaptiveDeviceControl &terminal_control);
bool context_launch_adaptive_step_graph_batch(
    Context &ctx,
    const AdaptiveDeviceControl &initial_control,
    double current_time,
    double target_time,
    uint32_t max_steps,
    AdaptiveDeviceControl *accepted_steps,
    uint32_t accepted_steps_capacity,
    uint32_t &accepted_step_count);
void context_destroy_adaptive_step_graph(Context &ctx);
cudaError_t fullmag_fdm_receipt_cuda_memcpy(
    Context &ctx,
    void *destination,
    const void *source,
    size_t bytes,
    cudaMemcpyKind kind);
cudaError_t fullmag_fdm_receipt_cuda_memcpy_async(
    Context &ctx,
    void *destination,
    const void *source,
    size_t bytes,
    cudaMemcpyKind kind,
    cudaStream_t stream);
#endif
bool context_begin_compute_stream_work(Context &ctx, const char *operation);
bool context_end_compute_stream_work(Context &ctx, const char *operation);
bool context_complete_solver_receipt_attempt(Context &ctx, const char *operation);
bool context_test_copy_f64_on_compute_stream(
    Context &ctx, double *destination, const double *source, uint64_t values);
inline bool context_step_transaction_payload_bytes(
    uint64_t cell_count,
    uint64_t scalar_bytes,
    bool include_abm_history,
    uint64_t &out_bytes)
{
    uint64_t payload_bytes = 0;
    if (!fullmag_fdm_checked_vector_bytes(
            cell_count, scalar_bytes, payload_bytes)) {
        return false;
    }
    // ABM3 history is retained by handle rotation and requires no D2D copy.
    (void)include_abm_history;
    out_bytes = payload_bytes;
    return true;
}
inline bool context_begin_step_transaction_attempt(Context &ctx)
{
    if (ctx.step_transaction_attempt_generation ==
        std::numeric_limits<uint64_t>::max()) {
        ctx.step_transaction_accounting_valid = false;
        ctx.last_error = "step transaction attempt generation exhausted";
        return false;
    }
    ++ctx.step_transaction_attempt_generation;
    return true;
}
inline bool context_step_transaction_checked_add(
    Context &ctx, uint64_t &destination, uint64_t value)
{
    if (value > std::numeric_limits<uint64_t>::max() - destination) {
        ctx.step_transaction_accounting_valid = false;
        return false;
    }
    destination += value;
    return true;
}
inline bool context_commit_step_transaction_capture_sample(
    Context &ctx, uint64_t payload_bytes)
{
    uint64_t capture_bytes = ctx.step_transaction_capture_d2d_bytes;
    uint64_t capture_count = ctx.step_transaction_capture_count;
    const bool bytes_valid = context_step_transaction_checked_add(
        ctx, capture_bytes, payload_bytes);
    const bool count_valid = context_step_transaction_checked_add(
        ctx, capture_count, 1);
    if (!bytes_valid || !count_valid) return false;
    ctx.step_transaction_capture_d2d_bytes = capture_bytes;
    ctx.step_transaction_capture_count = capture_count;
    return true;
}
inline void context_discard_step_transaction_rollback_sample(Context &ctx)
{
    ctx.step_transaction_rollback_sample_pending = false;
    ctx.step_transaction_pending_rollback_d2d_bytes = 0;
    ctx.step_transaction_pending_rollback_latency_ns = 0;
    ctx.step_transaction_accounting_valid = false;
}
inline bool context_stage_step_transaction_rollback_sample(
    Context &ctx, uint64_t payload_bytes, uint64_t latency_ns)
{
    if (ctx.step_transaction_rollback_sample_pending) {
        context_discard_step_transaction_rollback_sample(ctx);
        return false;
    }
    ctx.step_transaction_pending_rollback_d2d_bytes = payload_bytes;
    ctx.step_transaction_pending_rollback_latency_ns = latency_ns;
    ctx.step_transaction_rollback_sample_pending = true;
    return true;
}
inline bool context_commit_step_transaction_rollback_sample(Context &ctx)
{
    if (!ctx.step_transaction_rollback_sample_pending) {
        ctx.step_transaction_accounting_valid = false;
        return false;
    }
    uint64_t latency_total =
        ctx.step_transaction_rollback_latency_total_ns;
    uint64_t rollback_bytes = ctx.step_transaction_rollback_d2d_bytes;
    uint64_t rollback_count = ctx.step_transaction_rollback_count;
    const bool total_valid = context_step_transaction_checked_add(
        ctx, latency_total,
        ctx.step_transaction_pending_rollback_latency_ns);
    const uint64_t latency_max =
        ctx.step_transaction_pending_rollback_latency_ns >
            ctx.step_transaction_rollback_latency_max_ns
        ? ctx.step_transaction_pending_rollback_latency_ns
        : ctx.step_transaction_rollback_latency_max_ns;
    const bool bytes_valid = context_step_transaction_checked_add(
        ctx, rollback_bytes,
        ctx.step_transaction_pending_rollback_d2d_bytes);
    const bool count_valid = context_step_transaction_checked_add(
        ctx, rollback_count, 1);
    const bool sample_valid = total_valid && bytes_valid && count_valid;
    if (sample_valid) {
        ctx.step_transaction_rollback_latency_total_ns = latency_total;
        ctx.step_transaction_rollback_latency_max_ns = latency_max;
        ctx.step_transaction_rollback_d2d_bytes = rollback_bytes;
        ctx.step_transaction_rollback_count = rollback_count;
    }
    ctx.step_transaction_rollback_sample_pending = false;
    ctx.step_transaction_pending_rollback_d2d_bytes = 0;
    ctx.step_transaction_pending_rollback_latency_ns = 0;
    return sample_valid;
}
inline bool context_get_step_transaction_telemetry_v1(
    const Context &ctx,
    fullmag_fdm_step_transaction_telemetry_v1 *out_telemetry)
{
    if (out_telemetry == nullptr ||
        out_telemetry->abi_version !=
            FULLMAG_FDM_STEP_TRANSACTION_TELEMETRY_ABI_V1 ||
        out_telemetry->struct_size !=
            sizeof(fullmag_fdm_step_transaction_telemetry_v1)) {
        return false;
    }
    fullmag_fdm_step_transaction_telemetry_v1 result{};
    result.abi_version = FULLMAG_FDM_STEP_TRANSACTION_TELEMETRY_ABI_V1;
    result.struct_size = sizeof(result);
    result.accounting_valid =
        ctx.step_transaction_accounting_valid ? 1U : 0U;
    result.capture_count = ctx.step_transaction_capture_count;
    result.rollback_count = ctx.step_transaction_rollback_count;
    result.capture_d2d_bytes = ctx.step_transaction_capture_d2d_bytes;
    result.rollback_d2d_bytes = ctx.step_transaction_rollback_d2d_bytes;
    result.rollback_latency_total_ns =
        ctx.step_transaction_rollback_latency_total_ns;
    result.rollback_latency_max_ns =
        ctx.step_transaction_rollback_latency_max_ns;
    result.accepted_step_index = ctx.accepted_step_index;
    result.attempt_generation = ctx.step_transaction_attempt_generation;
    result.thermal_rng_draws = ctx.thermal_rng_draws;
    result.stale_publication_count = ctx.stale_publication_count;
    *out_telemetry = result;
    return true;
}

inline bool context_get_endpoint_cache_telemetry_v1(
    const Context &ctx,
    fullmag_fdm_endpoint_cache_telemetry_v1 *out_telemetry)
{
    if (out_telemetry == nullptr ||
        out_telemetry->abi_version !=
            FULLMAG_FDM_ENDPOINT_CACHE_TELEMETRY_ABI_V1 ||
        out_telemetry->struct_size !=
            sizeof(fullmag_fdm_endpoint_cache_telemetry_v1)) {
        return false;
    }
    const auto &cache = ctx.endpoint_field_cache;
    fullmag_fdm_endpoint_cache_telemetry_v1 result{};
    result.abi_version = FULLMAG_FDM_ENDPOINT_CACHE_TELEMETRY_ABI_V1;
    result.struct_size = sizeof(result);
    result.cache_identity_valid =
        context_endpoint_cache_identity_matches(ctx) ? 1U : 0U;
    result.stats_valid = cache.stats_valid ? 1U : 0U;
    result.accepted_state_revision = cache.accepted_state_revision;
    result.accepted_time_bits = cache.time_bits;
    result.source_revision = cache.source_revision;
    result.field_revision = cache.field_revision;
    result.transport_revision = cache.transport_revision;
    result.projection_policy_identity = cache.projection_policy_identity;
    result.valid_field_mask = cache.valid_field_mask;
    result.refresh_request_count = cache.refresh_request_count;
    result.refresh_execution_count = cache.refresh_execution_count;
    result.refresh_cache_hit_count = cache.refresh_cache_hit_count;
    result.invalidation_count = cache.invalidation_count;
    result.stats_snapshot_request_count = cache.stats_snapshot_request_count;
    result.stats_snapshot_cache_hit_count = cache.stats_snapshot_cache_hit_count;
    result.field_snapshot_request_count = cache.field_snapshot_request_count;
    result.field_snapshot_latency_total_ns = cache.field_snapshot_latency_total_ns;
    result.field_snapshot_latency_max_ns = cache.field_snapshot_latency_max_ns;
    result.exchange_evaluation_count = cache.exchange_evaluation_count;
    result.demag_evaluation_count = cache.demag_evaluation_count;
    result.demag_forward_fft_count = cache.demag_forward_fft_count;
    result.demag_inverse_fft_count = cache.demag_inverse_fft_count;
    result.effective_field_evaluation_count =
        cache.effective_field_evaluation_count;
    result.energy_reduction_count = cache.energy_reduction_count;
    result.last_step_exchange_evaluation_count =
        cache.last_step_exchange_evaluation_count;
    result.last_step_demag_evaluation_count =
        cache.last_step_demag_evaluation_count;
    result.last_step_demag_forward_fft_count =
        cache.last_step_demag_forward_fft_count;
    result.last_step_demag_inverse_fft_count =
        cache.last_step_demag_inverse_fft_count;
    result.last_step_effective_field_evaluation_count =
        cache.last_step_effective_field_evaluation_count;
    result.last_step_energy_reduction_count =
        cache.last_step_energy_reduction_count;
    *out_telemetry = result;
    return true;
}

inline bool context_get_adaptive_execution_telemetry_v1(
    const Context &ctx,
    fullmag_fdm_adaptive_execution_telemetry_v1 *out_telemetry)
{
    if (out_telemetry == nullptr ||
        out_telemetry->abi_version !=
            FULLMAG_FDM_ADAPTIVE_EXECUTION_TELEMETRY_ABI_V1 ||
        out_telemetry->struct_size !=
            sizeof(fullmag_fdm_adaptive_execution_telemetry_v1)) {
        return false;
    }
    fullmag_fdm_adaptive_execution_telemetry_v1 result{};
    result.abi_version = FULLMAG_FDM_ADAPTIVE_EXECUTION_TELEMETRY_ABI_V1;
    result.struct_size = sizeof(result);
    if (!ctx.adaptive_enabled) {
        result.realization = FULLMAG_FDM_ADAPTIVE_CONTROL_NOT_APPLICABLE;
    } else if (ctx.adaptive_public_batch_call_count != 0 && ctx.adaptive_graph_launch_count != 0) {
        result.realization =
            FULLMAG_FDM_ADAPTIVE_CONTROL_CUDA_CONDITIONAL_GRAPH_BATCHED;
    } else if (ctx.adaptive_graph_launch_count != 0) {
        result.realization =
            FULLMAG_FDM_ADAPTIVE_CONTROL_CUDA_CONDITIONAL_GRAPH;
    } else {
        result.realization =
            FULLMAG_FDM_ADAPTIVE_CONTROL_LEGACY_HOST_READBACK;
    }
    result.accounting_valid =
        ctx.adaptive_execution_accounting_valid ? 1U : 0U;
    result.graph_build_count = ctx.adaptive_graph_build_count;
    result.graph_launch_count = ctx.adaptive_graph_launch_count;
    result.terminal_control_d2h_bytes =
        ctx.adaptive_terminal_control_d2h_bytes;
    result.terminal_control_host_sync_count =
        ctx.adaptive_terminal_control_host_sync_count;
    result.step_completion_host_sync_count =
        ctx.adaptive_step_completion_host_sync_count;
    result.stats_none_host_sync_count =
        ctx.adaptive_stats_none_host_sync_count;
    *out_telemetry = result;
    return true;
}

inline bool context_record_adaptive_execution_counter(
    Context &ctx,
    uint64_t &counter,
    uint64_t increment = 1)
{
    if (counter > std::numeric_limits<uint64_t>::max() - increment) {
        ctx.adaptive_execution_accounting_valid = false;
        return false;
    }
    counter += increment;
    return true;
}
void context_record_adaptive_numerics_terminal(
    Context &ctx,
    const AdaptiveDeviceControl &control,
    int order_estimate,
    bool bounded_rk45_endpoint = false);
bool context_capture_pre_step_state(Context &ctx);
bool context_rollback_pre_step_state(Context &ctx);
void context_discard_pre_step_state(Context &ctx);
bool context_prepare_checkpoint_import_staging(
    Context &ctx, bool include_fsal, bool include_abm_history);
void context_commit_checkpoint_import_staging(
    Context &ctx, bool include_fsal, bool include_abm_history);
int context_llg_checkpoint_query_size_v1(
    Context &ctx, uint64_t &out_required_bytes);
int context_llg_checkpoint_export_v1(
    Context &ctx,
    void *destination,
    uint64_t exact_capacity,
    fullmag_fdm_llg_checkpoint_info_v1 &out_info);
int context_llg_checkpoint_import_v1(
    Context &ctx,
    const void *source,
    uint64_t exact_bytes,
    const fullmag_fdm_llg_checkpoint_info_v1 &expected_info);
int context_llg_checkpoint_query_size_v2(
    Context &ctx, uint64_t &out_required_bytes);
int context_llg_checkpoint_export_v2(
    Context &ctx,
    void *destination,
    uint64_t exact_capacity,
    fullmag_fdm_llg_checkpoint_info_v2 &out_info);
int context_llg_checkpoint_import_v2(
    Context &ctx,
    const void *source,
    uint64_t exact_bytes,
    const fullmag_fdm_llg_checkpoint_info_v2 &expected_info);
bool context_set_checkpoint_execution_identity_v3(
    Context &ctx,
    const fullmag_fdm_checkpoint_execution_identity_v3 &identity);
int context_llg_checkpoint_query_size_v3(
    Context &ctx, uint64_t &out_required_bytes);
int context_llg_checkpoint_export_v3(
    Context &ctx,
    void *destination,
    uint64_t exact_capacity,
    fullmag_fdm_llg_checkpoint_info_v3 &out_info);
int context_llg_checkpoint_import_v3(
    Context &ctx,
    const void *source,
    uint64_t exact_bytes,
    const fullmag_fdm_llg_checkpoint_info_v3 &expected_info);
bool context_build_workspace_dependency_identity_v1(
    Context &ctx, const fullmag_fdm_plan_desc &plan);
int context_llg_checkpoint_query_size_v4(
    Context &ctx, uint64_t &out_required_bytes);
int context_llg_checkpoint_export_v4(
    Context &ctx,
    void *destination,
    uint64_t exact_capacity,
    fullmag_fdm_llg_checkpoint_info_v4 &out_info);
int context_llg_checkpoint_import_v4(
    Context &ctx,
    const void *source,
    uint64_t exact_bytes,
    const fullmag_fdm_llg_checkpoint_info_v4 &expected_info);

bool context_bind_gpu_transport_rhs(
    Context &ctx,
    const fullmag_fdm_gpu_transport_llg_binding_v1 &binding);
bool context_unbind_gpu_transport_rhs(Context &ctx);
bool context_evaluate_gpu_transport_rhs(
    Context &ctx,
    const DeviceVectorField &m_stage,
    double t_stage,
    uint64_t attempt_id,
    uint64_t stage_id,
    GpuTransportStageRole role = GpuTransportStageRole::Rhs);
bool context_complete_gpu_transport_rhs(Context &ctx);
bool context_begin_gpu_transport_step(Context &ctx, uint64_t attempt_id);
bool context_retry_gpu_transport_step(Context &ctx);
bool context_commit_gpu_transport_step(Context &ctx);
bool context_rollback_gpu_transport_step(Context &ctx);
bool launch_add_gpu_transport_torque_fp64(
    Context &ctx,
    const DeviceVectorField &m_stage,
    DeviceVectorField &rhs);

struct AsyncFieldSnapshot {
    fullmag_fdm_precision precision = FULLMAG_FDM_PRECISION_DOUBLE;
    uint64_t cell_count = 0;
    uint32_t component_count = 3;
    DeviceVectorField staging;
    void *host_soa = nullptr;
    size_t host_soa_len_bytes = 0;
    void *stream = nullptr;      // cudaStream_t
    void *ready_event = nullptr; // cudaEvent_t
    void *staging_done_event = nullptr; // cudaEvent_t
    void *done_event = nullptr;  // cudaEvent_t
    bool needs_wait = false;
    bool done_event_recorded = false;
    std::shared_ptr<AsyncFieldSnapshotPool> pool;
    std::size_t pool_slot = kFdmAsyncFieldSnapshotPoolCapacity;
    std::shared_ptr<AsyncTransferReceiptToken> receipt_token;
    EndpointFieldCache *telemetry_cache = nullptr;
    uint64_t telemetry_started_ns = 0;
};

struct AsyncPreviewSnapshot {
    fullmag_fdm_precision precision = FULLMAG_FDM_PRECISION_DOUBLE;
    uint64_t preview_count = 0;
    void *device_xyz = nullptr;
    void *host_xyz = nullptr;
    size_t host_xyz_len_bytes = 0;
    void *stream = nullptr;      // cudaStream_t
    void *ready_event = nullptr; // cudaEvent_t
    void *staging_done_event = nullptr; // cudaEvent_t
    void *done_event = nullptr;  // cudaEvent_t
    bool needs_wait = false;
    bool done_event_recorded = false;
    std::shared_ptr<AsyncPreviewSnapshotPool> pool;
    std::size_t pool_slot = kFdmAsyncPreviewSnapshotPoolCapacity;
    std::shared_ptr<AsyncTransferReceiptToken> receipt_token;
};

bool initialize_async_field_snapshot_pool(Context &ctx);
void destroy_async_field_snapshot_pool(Context &ctx);
bool acquire_async_field_snapshot_pool_slot(
    Context &ctx,
    std::size_t &slot_index,
    std::string &error);
void release_async_field_snapshot_pool_slot(
    AsyncFieldSnapshotPool &pool,
    std::size_t slot_index,
    bool work_complete);
bool initialize_async_preview_snapshot_pool(Context &ctx);
void destroy_async_preview_snapshot_pool(Context &ctx);
bool acquire_async_preview_snapshot_pool_slot(
    Context &ctx,
    uint64_t preview_count,
    std::size_t &slot_index,
    std::string &error);
void release_async_preview_snapshot_pool_slot(
    AsyncPreviewSnapshotPool &pool,
    std::size_t slot_index,
    bool work_complete);

/// Plain-old-data copy of STT-related fields from Context.
/// Passed by value to CUDA kernels so they don't need host-side Context access.
struct SttParams {
    const uint8_t *active_mask = nullptr;
    const uint8_t *frozen_mask = nullptr;
    int     has_frozen_mask     = 0;
    int     has_zhang_li_stt    = 0;
    double  current_density_x   = 0.0;
    double  current_density_y   = 0.0;
    double  current_density_z   = 0.0;
    double  stt_u_pf            = 0.0;
    double  stt_beta            = 0.0;
    double  stt_degree          = 0.0;
    int     zhang_li_formula    = FULLMAG_FDM_ZHANG_LI_LEGACY_FULLMAG_V0;
    int     nx = 1, ny = 1, nz = 1;
    double  dx = 1.0, dy = 1.0, dz = 1.0;
    int     periodic_x = 0, periodic_y = 0, periodic_z = 0;

    int     has_slonczewski_stt = 0;
    double  stt_p_x             = 0.0;
    double  stt_p_y             = 0.0;
    double  stt_p_z             = 0.0;
    double  stt_lambda          = 1.0;
    double  stt_epsilon_prime   = 0.0;
    double  stt_cpp_pf          = 0.0;
    int     slonczewski_formula = FULLMAG_FDM_SLONCZEWSKI_LEGACY_FULLMAG_V0;
    double  stt_stack_normal_x = 0.0;
    double  stt_stack_normal_y = 0.0;
    double  stt_stack_normal_z = 1.0;
    const uint8_t *slonczewski_active_mask = nullptr;
    int     has_slonczewski_active_mask = 0;
};

inline double oersted_field_scale(const Context &ctx, double evaluation_time) {
    if (!ctx.has_oersted_field) {
        return 0.0;
    }
    if (!ctx.has_oersted_cylinder) {
        return 1.0;
    }

    double scale = ctx.oersted_current;
    const double t = evaluation_time;
    switch (ctx.oersted_time_dep_kind) {
        case 1: {
            const double f = ctx.oersted_time_dep_freq;
            const double phi = ctx.oersted_time_dep_phase;
            const double off = ctx.oersted_time_dep_offset;
            constexpr double pi = 3.141592653589793238462643383279502884;
            scale *= sin(2.0 * pi * f * t + phi) + off;
            break;
        }
        case 2: {
            const double t_on = ctx.oersted_time_dep_t_on;
            const double t_off = ctx.oersted_time_dep_t_off;
            scale *= (t >= t_on && t < t_off) ? 1.0 : 0.0;
            break;
        }
        default:
            break;
    }
    return scale;
}

/// Build an SttParams from a Context.
inline SttParams stt_params_from_ctx(const Context &ctx) {
    SttParams p;
    p.active_mask = ctx.active_mask;
    p.frozen_mask = ctx.frozen_mask;
    p.has_frozen_mask = ctx.has_frozen_mask ? 1 : 0;
    p.has_zhang_li_stt  = ctx.has_zhang_li_stt  ? 1 : 0;
    p.current_density_x = ctx.current_density_x;
    p.current_density_y = ctx.current_density_y;
    p.current_density_z = ctx.current_density_z;
    p.stt_u_pf          = ctx.stt_u_pf;
    p.stt_beta          = ctx.stt_beta;
    p.stt_degree        = ctx.stt_degree;
    p.zhang_li_formula  = static_cast<int>(ctx.zhang_li_formula);
    p.nx = static_cast<int>(ctx.nx);
    p.ny = static_cast<int>(ctx.ny);
    p.nz = static_cast<int>(ctx.nz);
    p.dx = ctx.dx; p.dy = ctx.dy; p.dz = ctx.dz;
    p.periodic_x = ctx.periodic_x ? 1 : 0;
    p.periodic_y = ctx.periodic_y ? 1 : 0;
    p.periodic_z = ctx.periodic_z ? 1 : 0;
    p.has_slonczewski_stt = ctx.has_slonczewski_stt ? 1 : 0;
    p.stt_p_x             = ctx.stt_p_x;
    p.stt_p_y             = ctx.stt_p_y;
    p.stt_p_z             = ctx.stt_p_z;
    p.stt_lambda          = ctx.stt_lambda;
    p.stt_epsilon_prime   = ctx.stt_epsilon_prime;
    p.stt_cpp_pf          = ctx.stt_cpp_pf;
    p.slonczewski_formula = static_cast<int>(ctx.slonczewski_formula);
    p.stt_stack_normal_x = ctx.stt_stack_normal[0];
    p.stt_stack_normal_y = ctx.stt_stack_normal[1];
    p.stt_stack_normal_z = ctx.stt_stack_normal[2];
    p.slonczewski_active_mask = ctx.slonczewski_active_mask;
    p.has_slonczewski_active_mask = ctx.has_slonczewski_active_mask ? 1 : 0;
    return p;
}

/// State replacement invalidates every multistep/FSAL derivative cache.
inline void context_reset_integrator_history(Context &ctx) {
    ctx.fsal_valid = false;
    ctx.fsal_pending = false;
    ctx.accepted_step_pending = false;
    ++ctx.accepted_state_revision;
    ctx.adaptive_has_previous_error = false;
    ctx.adaptive_previous_error = 0.0;
    ctx.abm_startup = 0;
    ctx.abm_last_dt = 0.0;
    ctx.single_layer_bb_history_valid = false;
    ctx.single_layer_bb_evaluation_valid = false;
    ctx.multilayer_bb_history_valid = false;
    ctx.multilayer_bb_evaluation_valid = false;
    ctx.thermal_noise_cache_valid = false;
}

inline bool fullmag_fdm_should_fill_step_stats_for_step(const Context &ctx, uint64_t step) {
    if (ctx.stats_mode != FULLMAG_FDM_STATS_FULL) {
        return false;
    }
    const uint32_t stride = ctx.stats_stride == 0 ? 1 : ctx.stats_stride;
    return stride <= 1 || (step % stride) == 0;
}

inline bool fullmag_fdm_should_fill_step_stats(const Context &ctx) {
    return fullmag_fdm_should_fill_step_stats_for_step(
        ctx, ctx.accepted_step_pending ? ctx.pending_step_count : ctx.step_count);
}

// CONTROL diagnostics are deliberately limited to fixed-step integrations.
// Adaptive paths use their own device-side control flow and must not turn the
// lightweight policy into the full energy-reduction path.
inline bool fullmag_fdm_should_fill_control_stats_for_step(
    const Context &ctx,
    uint64_t step)
{
    if (ctx.stats_mode != FULLMAG_FDM_STATS_CONTROL || ctx.adaptive_enabled) {
        return false;
    }
    const uint32_t stride = ctx.stats_stride == 0 ? 1 : ctx.stats_stride;
    return stride <= 1 || (step % stride) == 0;
}

inline bool fullmag_fdm_should_fill_control_stats(const Context &ctx) {
    return fullmag_fdm_should_fill_control_stats_for_step(
        ctx, ctx.accepted_step_pending ? ctx.pending_step_count : ctx.step_count);
}

inline void fullmag_fdm_reset_hot_loop_audit(Context &ctx) {
    ctx.hot_loop_d2h_bytes = 0;
    ctx.hot_loop_host_sync_count = 0;
    ctx.hot_loop_control_scalar_d2h_bytes = 0;
    ctx.hot_loop_control_scalar_host_sync_count = 0;
}

inline void fullmag_fdm_record_control_scalar_d2h(Context &ctx, uint64_t bytes) {
    std::lock_guard<std::mutex> lock(ctx.execution_receipt->accounting_mutex);
    fullmag_fdm_checked_add(
        *ctx.execution_receipt, ctx.hot_loop_d2h_bytes, bytes);
    fullmag_fdm_checked_add(
        *ctx.execution_receipt, ctx.hot_loop_control_scalar_d2h_bytes, bytes);
}

inline void fullmag_fdm_record_control_scalar_host_sync(
    Context &ctx,
    uint64_t count = 1)
{
    std::lock_guard<std::mutex> lock(ctx.execution_receipt->accounting_mutex);
    fullmag_fdm_checked_add(
        *ctx.execution_receipt, ctx.hot_loop_host_sync_count, count);
    fullmag_fdm_checked_add(
        *ctx.execution_receipt, ctx.hot_loop_control_scalar_host_sync_count, count);
}

inline void fullmag_fdm_publish_hot_loop_audit(
    const Context &ctx,
    fullmag_fdm_step_stats *stats)
{
    if (stats == nullptr) {
        return;
    }
    stats->hot_loop_d2h_bytes = ctx.hot_loop_d2h_bytes;
    stats->hot_loop_host_sync_count = ctx.hot_loop_host_sync_count;
    stats->hot_loop_control_scalar_d2h_bytes = ctx.hot_loop_control_scalar_d2h_bytes;
    stats->hot_loop_control_scalar_host_sync_count =
        ctx.hot_loop_control_scalar_host_sync_count;
}

inline void fullmag_fdm_accumulate_execution_receipt_audit(Context &ctx) {
    auto &state = *ctx.execution_receipt;
    std::lock_guard<std::mutex> lock(state.accounting_mutex);
    fullmag_fdm_checked_add(state, state.hot_loop_host_sync_count,
                            ctx.hot_loop_host_sync_count);
    fullmag_fdm_checked_add(state, state.hot_loop_control_scalar_d2h_bytes,
                            ctx.hot_loop_control_scalar_d2h_bytes);
    fullmag_fdm_checked_add(state, state.hot_loop_control_scalar_host_sync_count,
                            ctx.hot_loop_control_scalar_host_sync_count);
}

inline void fullmag_fdm_record_counted_bytes(
    ExecutionReceiptState &state,
    uint64_t &count,
    uint64_t &bytes_total,
    uint64_t bytes)
{
    fullmag_fdm_checked_add(state, count, 1);
    fullmag_fdm_checked_add(state, bytes_total, bytes);
}

inline void fullmag_fdm_record_setup_full_vector_h2d(Context &ctx, uint64_t bytes) {
    auto &state = *ctx.execution_receipt;
    std::lock_guard<std::mutex> lock(state.accounting_mutex);
    fullmag_fdm_record_counted_bytes(
        state, state.setup_full_vector_h2d_count,
        state.setup_full_vector_h2d_bytes, bytes);
}

inline void fullmag_fdm_record_setup_full_vector_d2h(Context &ctx, uint64_t bytes) {
    auto &state = *ctx.execution_receipt;
    std::lock_guard<std::mutex> lock(state.accounting_mutex);
    fullmag_fdm_record_counted_bytes(
        state, state.setup_full_vector_d2h_count,
        state.setup_full_vector_d2h_bytes, bytes);
}

inline void fullmag_fdm_record_observation_full_vector_h2d(Context &ctx, uint64_t bytes) {
    auto &state = *ctx.execution_receipt;
    std::lock_guard<std::mutex> lock(state.accounting_mutex);
    fullmag_fdm_record_counted_bytes(
        state, state.observation_full_vector_h2d_count,
        state.observation_full_vector_h2d_bytes, bytes);
}

inline void fullmag_fdm_record_observation_full_vector_d2h(Context &ctx, uint64_t bytes) {
    auto &state = *ctx.execution_receipt;
    std::lock_guard<std::mutex> lock(state.accounting_mutex);
    fullmag_fdm_record_counted_bytes(
        state, state.observation_full_vector_d2h_count,
        state.observation_full_vector_d2h_bytes, bytes);
}

inline void fullmag_fdm_record_hot_loop_full_vector_h2d(Context &, uint64_t);
inline void fullmag_fdm_record_hot_loop_full_vector_d2h(Context &, uint64_t);

inline void fullmag_fdm_record_cuda_transfer_success(
    Context &ctx,
    bool host_to_device,
    uint64_t bytes)
{
    auto &state = *ctx.execution_receipt;
    std::lock_guard<std::mutex> lock(state.accounting_mutex);
    if (state.solver_phase_active) {
        if (host_to_device) {
            fullmag_fdm_record_counted_bytes(
                state, state.hot_loop_full_vector_h2d_count,
                state.hot_loop_full_vector_h2d_bytes, bytes);
        } else {
            fullmag_fdm_record_counted_bytes(
                state, state.hot_loop_full_vector_d2h_count,
                state.hot_loop_full_vector_d2h_bytes, bytes);
        }
        return;
    }
    if (!state.setup_complete) {
        if (host_to_device) {
            fullmag_fdm_record_counted_bytes(
                state, state.setup_full_vector_h2d_count,
                state.setup_full_vector_h2d_bytes, bytes);
        } else {
            fullmag_fdm_record_counted_bytes(
                state, state.setup_full_vector_d2h_count,
                state.setup_full_vector_d2h_bytes, bytes);
        }
        return;
    }
    if (host_to_device) {
        fullmag_fdm_record_counted_bytes(
            state, state.observation_full_vector_h2d_count,
            state.observation_full_vector_h2d_bytes, bytes);
    } else {
        fullmag_fdm_record_counted_bytes(
            state, state.observation_full_vector_d2h_count,
            state.observation_full_vector_d2h_bytes, bytes);
    }
}

inline void fullmag_fdm_record_hot_loop_full_vector_h2d(
    Context &ctx,
    uint64_t bytes)
{
    auto &state = *ctx.execution_receipt;
    std::lock_guard<std::mutex> lock(state.accounting_mutex);
    fullmag_fdm_record_counted_bytes(
        state, state.hot_loop_full_vector_h2d_count,
        state.hot_loop_full_vector_h2d_bytes, bytes);
}

inline void fullmag_fdm_record_hot_loop_full_vector_d2h(
    Context &ctx,
    uint64_t bytes)
{
    auto &state = *ctx.execution_receipt;
    std::lock_guard<std::mutex> lock(state.accounting_mutex);
    fullmag_fdm_record_counted_bytes(
        state, state.hot_loop_full_vector_d2h_count,
        state.hot_loop_full_vector_d2h_bytes, bytes);
}

inline void fullmag_fdm_record_hot_loop_host_compute(Context &ctx) {
    std::lock_guard<std::mutex> lock(ctx.execution_receipt->accounting_mutex);
    fullmag_fdm_checked_add(
        *ctx.execution_receipt,
        ctx.execution_receipt->hot_loop_host_compute_count,
        1);
}

enum class TransportReceiptCategory : uint8_t {
    Ignore,
    SetupH2D,
    ScalarD2H,
    SolverHotLoopH2D,
    SolverHotLoopD2H,
    ScalarHostSync,
    ObservationH2D,
    ObservationD2H,
    ObservationHostSync,
    DeviceExecution,
    Invalid,
};

inline TransportReceiptCategory fullmag_fdm_classify_transport_telemetry(
    const fullmag_fdm_gpu_transport_telemetry_v1 &record)
{
    if (record.status != FULLMAG_FDM_GPU_TRANSPORT_TELEMETRY_STATUS_SUCCESS) {
        return TransportReceiptCategory::Ignore;
    }
    const bool transfer =
        (record.event_flags & FULLMAG_FDM_GPU_TRANSPORT_TELEMETRY_EVENT_TRANSFER) != 0;
    const bool synchronization =
        (record.event_flags &
         FULLMAG_FDM_GPU_TRANSPORT_TELEMETRY_EVENT_SYNCHRONIZATION) != 0;
    const bool cadence =
        (record.event_flags &
         FULLMAG_FDM_GPU_TRANSPORT_TELEMETRY_EVENT_CADENCE_AUTHORIZED) != 0;
    const bool provisional =
        (record.event_flags &
         FULLMAG_FDM_GPU_TRANSPORT_TELEMETRY_EVENT_PROVISIONAL) != 0;
    switch (record.reason) {
        case FULLMAG_FDM_GPU_TRANSPORT_TELEMETRY_REASON_STATIC_UPLOAD_H2D:
            return transfer && record.direction ==
                       FULLMAG_FDM_GPU_TRANSPORT_TELEMETRY_DIRECTION_H2D
                ? TransportReceiptCategory::SetupH2D
                : TransportReceiptCategory::Invalid;
        case FULLMAG_FDM_GPU_TRANSPORT_TELEMETRY_REASON_SCALAR_REDUCTION_D2H:
            if (!transfer || record.direction !=
                    FULLMAG_FDM_GPU_TRANSPORT_TELEMETRY_DIRECTION_D2H) {
                return TransportReceiptCategory::Invalid;
            }
            return cadence ? TransportReceiptCategory::ObservationD2H
                           : TransportReceiptCategory::ScalarD2H;
        case FULLMAG_FDM_GPU_TRANSPORT_TELEMETRY_REASON_ARTIFACT_READBACK_D2H:
        case FULLMAG_FDM_GPU_TRANSPORT_TELEMETRY_REASON_CHECKPOINT_EXPORT_D2H:
            return transfer && cadence && record.direction ==
                       FULLMAG_FDM_GPU_TRANSPORT_TELEMETRY_DIRECTION_D2H
                ? TransportReceiptCategory::ObservationD2H
                : TransportReceiptCategory::Invalid;
        case FULLMAG_FDM_GPU_TRANSPORT_TELEMETRY_REASON_CHECKPOINT_IMPORT_H2D:
            if (!transfer || record.direction !=
                    FULLMAG_FDM_GPU_TRANSPORT_TELEMETRY_DIRECTION_H2D) {
                return TransportReceiptCategory::Invalid;
            }
            if (cadence) return TransportReceiptCategory::ObservationH2D;
            // An exact checkpoint import is recorded before binding the LLG
            // and has no time-step or sample cadence.
            return !provisional && record.attempt_id == 0 && record.stage_id == 0
                ? TransportReceiptCategory::SetupH2D
                : TransportReceiptCategory::Invalid;
        case FULLMAG_FDM_GPU_TRANSPORT_TELEMETRY_REASON_CONTROL_STATE_H2D:
            return transfer && provisional && record.direction ==
                       FULLMAG_FDM_GPU_TRANSPORT_TELEMETRY_DIRECTION_H2D
                ? TransportReceiptCategory::SolverHotLoopH2D
                : TransportReceiptCategory::Invalid;
        case FULLMAG_FDM_GPU_TRANSPORT_TELEMETRY_REASON_STREAM_SYNCHRONIZE:
        case FULLMAG_FDM_GPU_TRANSPORT_TELEMETRY_REASON_EVENT_WAIT:
            if (!synchronization || record.direction !=
                    FULLMAG_FDM_GPU_TRANSPORT_TELEMETRY_DIRECTION_DEVICE_INTERNAL) {
                return TransportReceiptCategory::Invalid;
            }
            return cadence ? TransportReceiptCategory::ObservationHostSync
                 : TransportReceiptCategory::ScalarHostSync;
        case FULLMAG_FDM_GPU_TRANSPORT_TELEMETRY_REASON_SOLVE_STATE_D2D:
            return record.direction ==
                       FULLMAG_FDM_GPU_TRANSPORT_TELEMETRY_DIRECTION_D2D
                ? TransportReceiptCategory::Ignore
                : TransportReceiptCategory::Invalid;
        case FULLMAG_FDM_GPU_TRANSPORT_TELEMETRY_REASON_SOLVED_TRANSPORT_RHS:
            return record.direction ==
                       FULLMAG_FDM_GPU_TRANSPORT_TELEMETRY_DIRECTION_DEVICE_INTERNAL
                ? TransportReceiptCategory::DeviceExecution
                : TransportReceiptCategory::Invalid;
        case FULLMAG_FDM_GPU_TRANSPORT_TELEMETRY_REASON_REJECTED_ATTEMPT:
            return TransportReceiptCategory::Ignore;
        default:
            return TransportReceiptCategory::Invalid;
    }
}

inline bool fullmag_fdm_multilayer_has_active_mask(const Context &ctx) {
    for (const auto &layer : ctx.multilayer_layers) {
        if (layer.has_active_mask) return true;
    }
    return false;
}

#if FULLMAG_HAS_CUDA
bool context_mtj_has_interface_stt(const Context &ctx);
bool context_tier2_has_torque(const Context &ctx);
#else
inline bool context_mtj_has_interface_stt(const Context &) { return false; }
inline bool context_tier2_has_torque(const Context &) { return false; }
#endif

inline uint64_t fullmag_fdm_required_operator_mask(const Context &ctx) {
    const bool elastic_only_ctx =
        ctx.cell_count == 0u && !ctx.has_multilayer_plan_v2 && ctx.has_elastodynamics_v1;
    uint64_t required_operator_mask =
        (elastic_only_ctx || ctx.static_field_probe) ? 0ULL : FULLMAG_FDM_OPERATOR_LLG_INTEGRATOR;
    if (ctx.static_field_probe || ctx.adaptive_enabled ||
        ctx.stats_mode == FULLMAG_FDM_STATS_FULL ||
        ctx.stats_mode == FULLMAG_FDM_STATS_CONTROL) {
        required_operator_mask |= FULLMAG_FDM_OPERATOR_REDUCTION;
    }
    if (ctx.enable_exchange) required_operator_mask |= FULLMAG_FDM_OPERATOR_EXCHANGE;
    if (ctx.enable_demag) required_operator_mask |= FULLMAG_FDM_OPERATOR_DEMAG;
    if (ctx.has_interfacial_dmi || ctx.has_rotated_interfacial_dmi || ctx.has_bulk_dmi) {
        required_operator_mask |= FULLMAG_FDM_OPERATOR_DMI;
    }
    if (ctx.has_uniaxial_anisotropy || ctx.has_cubic_anisotropy) {
        required_operator_mask |= FULLMAG_FDM_OPERATOR_ANISOTROPY;
    }
    if (ctx.has_external_field || ctx.has_static_external_field_profile ||
        ctx.regional_field_drive_count != 0) {
        required_operator_mask |= FULLMAG_FDM_OPERATOR_EXTERNAL_FIELD;
    }
    if (ctx.has_active_mask || ctx.has_frozen_mask || ctx.has_region_mask ||
        fullmag_fdm_multilayer_has_active_mask(ctx) ||
        ctx.has_slonczewski_active_mask || ctx.has_sot_active_mask) {
        required_operator_mask |= FULLMAG_FDM_OPERATOR_MASKS;
    }
    if (ctx.has_magnetoelastic) required_operator_mask |= FULLMAG_FDM_OPERATOR_MAGNETOELASTIC;
    if (ctx.temperature > 0.0) required_operator_mask |= FULLMAG_FDM_OPERATOR_THERMAL;
    if (ctx.has_zhang_li_stt) required_operator_mask |= FULLMAG_FDM_OPERATOR_ZHANG_LI_STT;
    if (ctx.has_slonczewski_stt || context_mtj_has_interface_stt(ctx)) {
        required_operator_mask |= FULLMAG_FDM_OPERATOR_SLONCZEWSKI_STT;
    }
    if (ctx.has_sot) required_operator_mask |= FULLMAG_FDM_OPERATOR_SOT;
    if (ctx.has_oersted_field || ctx.mtj_oersted != nullptr) {
        required_operator_mask |= FULLMAG_FDM_OPERATOR_OERSTED;
    }
    if (ctx.boundary_tier != 0 || ctx.has_demag_boundary_corr) {
        required_operator_mask |= FULLMAG_FDM_OPERATOR_BOUNDARY_CORRECTION;
    }
    if (ctx.has_multilayer_plan_v2) {
        if (!ctx.multilayer_layers.empty()) {
            required_operator_mask |= FULLMAG_FDM_OPERATOR_MULTILAYER_INTERACTIONS;
        }
        if (ctx.enable_demag && !ctx.multilayer_kernels.empty()) {
            required_operator_mask |= FULLMAG_FDM_OPERATOR_MULTILAYER_TRANSFER |
                                      FULLMAG_FDM_OPERATOR_MULTILAYER_DEMAG;
        }
    }
    if (ctx.gpu_transport_rhs.active || ctx.mtj_transport != nullptr ||
        ctx.tier2_transport != nullptr) {
        required_operator_mask |= FULLMAG_FDM_OPERATOR_GPU_TRANSPORT;
    }
    if (ctx.has_elastodynamics_v1) {
        if (!elastic_only_ctx) {
            required_operator_mask |= FULLMAG_FDM_OPERATOR_MAGNETOELASTIC;
        }
        if (ctx.elasto_mode == FULLMAG_FDM_MECH_MODE_VERLET_SUBCYC) {
            required_operator_mask |= FULLMAG_FDM_OPERATOR_ELASTODYNAMICS_VERLET;
        } else if (ctx.elasto_mode == FULLMAG_FDM_MECH_MODE_IMEX_Z_HEVI) {
            required_operator_mask |= FULLMAG_FDM_OPERATOR_ELASTODYNAMICS_IMEX_Z;
        } else if (ctx.elasto_mode == FULLMAG_FDM_MECH_MODE_IMPLICIT_HHT) {
            required_operator_mask |= FULLMAG_FDM_OPERATOR_MECH_ITERATIVE_SOLVE;
        } else if (ctx.elasto_mode == FULLMAG_FDM_MECH_MODE_QUASISTATIC) {
            if (ctx.elasto_solver_resolved == FULLMAG_FDM_LINEAR_SOLVER_DIRECT_CUDSS_MKL) {
                required_operator_mask |= FULLMAG_FDM_OPERATOR_MECH_DIRECT_SOLVE;
            } else {
                required_operator_mask |= FULLMAG_FDM_OPERATOR_MECH_ITERATIVE_SOLVE;
            }
        }
        if (ctx.has_piezoelectricity_v1) {
            required_operator_mask |= FULLMAG_FDM_OPERATOR_PIEZO_GAUSS_SOLVE;
        }
    }
    return required_operator_mask;
}

inline uint64_t context_local_pipeline_active_feature_mask(const Context &ctx) {
    uint64_t mask = 0;
    if (ctx.enable_exchange) {
        mask |= FULLMAG_FDM_LOCAL_PIPELINE_FEATURE_EXCHANGE_INPUT;
    }
    if (ctx.enable_demag) {
        mask |= FULLMAG_FDM_LOCAL_PIPELINE_FEATURE_DEMAG_INPUT;
    }
    if (ctx.has_external_field) {
        mask |= FULLMAG_FDM_LOCAL_PIPELINE_FEATURE_UNIFORM_ZEEMAN;
    }
    if (ctx.has_static_external_field_profile) {
        mask |= FULLMAG_FDM_LOCAL_PIPELINE_FEATURE_STATIC_FIELD_PROFILE;
    }
    if (ctx.regional_field_drive_count != 0) {
        mask |= FULLMAG_FDM_LOCAL_PIPELINE_FEATURE_REGIONAL_FIELD_DRIVE;
    }
    if (ctx.has_oersted_field) {
        mask |= FULLMAG_FDM_LOCAL_PIPELINE_FEATURE_OERSTED;
    }
    if (ctx.has_uniaxial_anisotropy || ctx.has_cubic_anisotropy) {
        mask |= FULLMAG_FDM_LOCAL_PIPELINE_FEATURE_ANISOTROPY;
    }
    if (ctx.has_magnetoelastic) {
        mask |= FULLMAG_FDM_LOCAL_PIPELINE_FEATURE_MAGNETOELASTIC;
    }
    if (ctx.temperature > 0.0) {
        mask |= FULLMAG_FDM_LOCAL_PIPELINE_FEATURE_THERMAL;
    }
    if (ctx.has_zhang_li_stt) {
        mask |= FULLMAG_FDM_LOCAL_PIPELINE_FEATURE_ZHANG_LI_STT;
    }
    if (ctx.has_slonczewski_stt) {
        mask |= FULLMAG_FDM_LOCAL_PIPELINE_FEATURE_SLONCZEWSKI_STT;
    }
    if (ctx.has_sot) {
        mask |= FULLMAG_FDM_LOCAL_PIPELINE_FEATURE_SOT;
    }
    return mask;
}

inline bool context_local_pipeline_graph_is_resolved(const Context &ctx) {
    return ctx.elasto_ws == nullptr &&
        !ctx.has_elastodynamics_v1 &&
        ctx.adaptive_enabled &&
        (ctx.stats_mode == FULLMAG_FDM_STATS_NONE ||
         (ctx.adaptive_public_batch_call_count != 0 &&
          ctx.stats_mode != FULLMAG_FDM_STATS_FULL)) &&
        (ctx.integrator == FULLMAG_FDM_INTEGRATOR_RK23 ||
         ctx.integrator == FULLMAG_FDM_INTEGRATOR_DP45) &&
        ctx.temperature <= 0.0 &&
        !(ctx.has_oersted_field && ctx.oersted_time_dep_kind != 0) &&
        !ctx.regional_field_drive_time_dependent &&
        ctx.slonczewski_time_program.empty() &&
        !ctx.gpu_transport_rhs.active &&
        !ctx.gpu_transport_test_force_adaptive_retry;
}

inline bool context_local_pipeline_fusion_is_resolved(const Context &ctx) {
    const bool local_spin_fusion =
        ctx.precision == FULLMAG_FDM_PRECISION_DOUBLE &&
        (ctx.integrator == FULLMAG_FDM_INTEGRATOR_HEUN ||
         ctx.integrator == FULLMAG_FDM_INTEGRATOR_RK4 ||
         ctx.integrator == FULLMAG_FDM_INTEGRATOR_RK23 ||
         ctx.integrator == FULLMAG_FDM_INTEGRATOR_DP45 ||
         ctx.integrator == FULLMAG_FDM_INTEGRATOR_ABM3);
    return !ctx.local_pipeline_force_unfused_for_testing &&
        !ctx.has_zhang_li_stt &&
        (local_spin_fusion || (!ctx.has_slonczewski_stt && !ctx.has_sot));
}

enum class SlonczewskiEventLimit {
    None,
    RightLimit,
    LeftLimit,
};

// Compare against the same stage-local projection used by the scheduler.
// Adding the origin back can round a distinct substep onto a switch.
inline double next_local_current_event(const Context &ctx, double start) {
    const auto &events = ctx.slonczewski_time_events_s;
    const double origin = ctx.slonczewski_time_origin_s;
    const auto next = std::upper_bound(
        events.begin(), events.end(), start,
        [origin](double t, double event) { return t < event - origin; });
    return next != events.end() ? *next - origin : INFINITY;
}

inline double context_slonczewski_time_factor(
    const Context &ctx,
    double evaluation_time,
    SlonczewskiEventLimit event_limit = SlonczewskiEventLimit::None)
{
    if (ctx.slonczewski_time_program.empty()) return 1.0;
    double physical_time = ctx.slonczewski_time_origin_s + evaluation_time;
    const auto &events = ctx.slonczewski_time_events_s;
    if (!events.empty()) {
        const double origin = ctx.slonczewski_time_origin_s;
        const auto next = std::lower_bound(
            events.begin(), events.end(), evaluation_time,
            [origin](double event, double t) { return event - origin < t; });
        const bool at_event = next != events.end() && *next - origin == evaluation_time;
        const double boundary = at_event ? *next : physical_time;
        if (at_event) {
            physical_time = boundary;
            if (event_limit == SlonczewskiEventLimit::RightLimit) {
                physical_time = std::nextafter(*next, INFINITY);
            } else if (event_limit == SlonczewskiEventLimit::LeftLimit) {
                physical_time = std::nextafter(*next, -INFINITY);
            }
        } else if (next != events.end() && *next == physical_time) {
            physical_time = std::nextafter(physical_time, -INFINITY);
        } else if (next != events.begin() && *(next - 1) == physical_time) {
            physical_time = std::nextafter(physical_time, INFINITY);
        }
        if (physical_time != boundary &&
            std::binary_search(events.begin(), events.end(), physical_time)) {
            return fullmag_time_expression_eval_adjacent(
                ctx.slonczewski_time_program.data(),
                ctx.slonczewski_time_program.size(),
                boundary, physical_time);
        }
    }
    return fullmag_time_expression_eval(
        ctx.slonczewski_time_program.data(),
        ctx.slonczewski_time_program.size(),
        physical_time);
}

inline bool context_stt_params_at_stage_time(
    Context &ctx,
    double evaluation_time,
    SlonczewskiEventLimit event_limit,
    SttParams &out_stt)
{
    out_stt = stt_params_from_ctx(ctx);
    if (!ctx.slonczewski_time_program.empty()) {
        out_stt.stt_cpp_pf *= context_slonczewski_time_factor(ctx, evaluation_time, event_limit);
        if (!std::isfinite(out_stt.stt_cpp_pf)) {
            ctx.last_error =
                "Slonczewski time expression produced a non-finite current at an RK stage";
            return false;
        }
    }
    return true;
}

inline fullmag_fdm_local_pipeline_realization_v1
context_local_pipeline_resolved_realization(const Context &ctx) {
    if (ctx.has_multilayer_plan_v2) {
        return FULLMAG_FDM_LOCAL_PIPELINE_REALIZATION_NONE;
    }
    const bool fused = context_local_pipeline_fusion_is_resolved(ctx);
    if (context_local_pipeline_graph_is_resolved(ctx)) {
        return fused
            ? FULLMAG_FDM_LOCAL_PIPELINE_REALIZATION_CUDA_GRAPH_FUSED
            : FULLMAG_FDM_LOCAL_PIPELINE_REALIZATION_CUDA_GRAPH_UNFUSED;
    }
    return fused
        ? FULLMAG_FDM_LOCAL_PIPELINE_REALIZATION_DIRECT_FUSED
        : FULLMAG_FDM_LOCAL_PIPELINE_REALIZATION_DIRECT_UNFUSED;
}

inline fullmag_fdm_local_pipeline_realization_v1
context_local_pipeline_executed_realization(const Context &ctx) {
    fullmag_fdm_local_pipeline_realization_v1 realization =
        FULLMAG_FDM_LOCAL_PIPELINE_REALIZATION_NONE;
    uint32_t realization_count = 0;
    const auto note = [&](bool executed,
                          fullmag_fdm_local_pipeline_realization_v1 candidate) {
        if (!executed) return;
        realization = candidate;
        ++realization_count;
    };
    note(ctx.local_pipeline_fused_field_rhs_launch_count != 0,
         FULLMAG_FDM_LOCAL_PIPELINE_REALIZATION_DIRECT_FUSED);
    note(ctx.local_pipeline_unfused_effective_field_launch_count != 0 ||
             ctx.local_pipeline_unfused_rhs_launch_count != 0,
         FULLMAG_FDM_LOCAL_PIPELINE_REALIZATION_DIRECT_UNFUSED);
    note(ctx.local_pipeline_graph_fused_field_rhs_execution_count != 0,
         FULLMAG_FDM_LOCAL_PIPELINE_REALIZATION_CUDA_GRAPH_FUSED);
    note(ctx.local_pipeline_graph_unfused_effective_field_execution_count != 0 ||
             ctx.local_pipeline_graph_unfused_rhs_execution_count != 0,
         FULLMAG_FDM_LOCAL_PIPELINE_REALIZATION_CUDA_GRAPH_UNFUSED);
    return realization_count > 1
        ? FULLMAG_FDM_LOCAL_PIPELINE_REALIZATION_MIXED
        : realization;
}

inline bool context_get_precision_policy_telemetry_v1(
    const Context &ctx,
    fullmag_fdm_precision_policy_telemetry_v1 *out_telemetry)
{
    if (out_telemetry == nullptr ||
        out_telemetry->abi_version !=
            FULLMAG_FDM_PRECISION_POLICY_TELEMETRY_ABI_V1 ||
        out_telemetry->struct_size !=
            sizeof(fullmag_fdm_precision_policy_telemetry_v1)) {
        return false;
    }

    fullmag_fdm_precision_policy_telemetry_v1 result{};
    result.abi_version = FULLMAG_FDM_PRECISION_POLICY_TELEMETRY_ABI_V1;
    result.struct_size = sizeof(result);
    result.accounting_valid = 1U;
    result.storage_precision = ctx.precision;
    result.compute_precision = ctx.precision;
    result.fft_precision = ctx.precision;
    result.reduction_precision = FULLMAG_FDM_PRECISION_DOUBLE;
    result.realization = ctx.precision == FULLMAG_FDM_PRECISION_SINGLE
        ? FULLMAG_FDM_PRECISION_POLICY_SINGLE_STORAGE_FP64_REDUCTION
        : FULLMAG_FDM_PRECISION_POLICY_FULL_DOUBLE;
    result.metric_valid_mask = FULLMAG_FDM_PRECISION_POLICY_METRIC_IDENTITY;
    *out_telemetry = result;
    return true;
}

inline bool context_get_local_pipeline_telemetry_v1(
    const Context &ctx,
    fullmag_fdm_local_pipeline_telemetry_v1 *out_telemetry)
{
    if (out_telemetry == nullptr ||
        out_telemetry->abi_version !=
            FULLMAG_FDM_LOCAL_PIPELINE_TELEMETRY_ABI_V1 ||
        out_telemetry->struct_size !=
            sizeof(fullmag_fdm_local_pipeline_telemetry_v1)) {
        return false;
    }
    fullmag_fdm_local_pipeline_telemetry_v1 result{};
    result.abi_version = FULLMAG_FDM_LOCAL_PIPELINE_TELEMETRY_ABI_V1;
    result.struct_size = sizeof(result);
    result.requested_policy = FULLMAG_FDM_LOCAL_PIPELINE_POLICY_AUTO_SAFE;
    result.resolved_realization =
        context_local_pipeline_resolved_realization(ctx);
    result.executed_realization =
        context_local_pipeline_executed_realization(ctx);
    result.accounting_valid = ctx.local_pipeline_accounting_valid &&
            ctx.adaptive_execution_accounting_valid
        ? 1U : 0U;
    result.precision = ctx.precision;
    result.integrator = ctx.integrator;
    result.metric_valid_mask =
        FULLMAG_FDM_LOCAL_PIPELINE_METRIC_IDENTITY |
        FULLMAG_FDM_LOCAL_PIPELINE_METRIC_DIRECT_SUBMISSIONS |
        FULLMAG_FDM_LOCAL_PIPELINE_METRIC_CAPTURED_NODES |
        FULLMAG_FDM_LOCAL_PIPELINE_METRIC_GRAPH_LIFECYCLE |
        FULLMAG_FDM_LOCAL_PIPELINE_METRIC_GRAPH_EXECUTIONS;
    // The counters describe the execution lifetime, including a transport
    // operator that was detached after its final accepted step. Keep this
    // identity aligned with the strict execution receipt; active features
    // are reported independently below.
    {
        const auto &receipt = *ctx.execution_receipt;
        std::lock_guard<std::mutex> lock(receipt.accounting_mutex);
        result.required_operator_mask = receipt.required_operator_mask;
    }
    result.active_feature_mask =
        context_local_pipeline_active_feature_mask(ctx);
    result.source_revision = ctx.rhs_source_revision;
    result.field_revision = ctx.rhs_field_revision;
    result.direct_fused_field_rhs_launch_count =
        ctx.local_pipeline_fused_field_rhs_launch_count;
    result.direct_unfused_effective_field_launch_count =
        ctx.local_pipeline_unfused_effective_field_launch_count;
    result.direct_unfused_rhs_launch_count =
        ctx.local_pipeline_unfused_rhs_launch_count;
    result.captured_fused_field_rhs_node_count =
        ctx.local_pipeline_captured_fused_field_rhs_node_count;
    result.captured_unfused_effective_field_node_count =
        ctx.local_pipeline_captured_unfused_effective_field_node_count;
    result.captured_unfused_rhs_node_count =
        ctx.local_pipeline_captured_unfused_rhs_node_count;
    result.graph_build_count = ctx.adaptive_graph_build_count;
    result.graph_replay_count = ctx.adaptive_graph_launch_count;
    result.graph_recapture_count = ctx.adaptive_graph_recapture_count;
    result.graph_attempt_execution_count =
        ctx.local_pipeline_graph_attempt_execution_count;
    result.graph_fused_field_rhs_execution_count =
        ctx.local_pipeline_graph_fused_field_rhs_execution_count;
    result.graph_unfused_effective_field_execution_count =
        ctx.local_pipeline_graph_unfused_effective_field_execution_count;
    result.graph_unfused_rhs_execution_count =
        ctx.local_pipeline_graph_unfused_rhs_execution_count;
    *out_telemetry = result;
    return true;
}

inline bool context_get_gpu_workspace_telemetry_v1(
    const Context &ctx,
    fullmag_fdm_gpu_workspace_telemetry_v1 *out_telemetry)
{
    if (out_telemetry == nullptr ||
        out_telemetry->abi_version !=
            FULLMAG_FDM_GPU_WORKSPACE_TELEMETRY_ABI_V1 ||
        out_telemetry->struct_size !=
            sizeof(fullmag_fdm_gpu_workspace_telemetry_v1)) {
        return false;
    }
    // This telemetry covers Context-owned LLG workspace allocations, including
    // setup-preallocated rollback buffers. M1 transport storage belongs to its
    // registry Slot and separate allocator, so binding it does not invalidate
    // these LLG counters.
    const bool accounting_valid =
        ctx.gpu_workspace_accounting_valid &&
        !ctx.gpu_workspace_step_active;
    fullmag_fdm_gpu_workspace_telemetry_v1 result{};
    result.abi_version = FULLMAG_FDM_GPU_WORKSPACE_TELEMETRY_ABI_V1;
    result.struct_size = sizeof(result);
    result.accounting_valid = accounting_valid ? 1U : 0U;
    result.setup_complete = ctx.gpu_workspace_setup_complete ? 1U : 0U;
    result.precision = ctx.precision;
    result.integrator = ctx.integrator;
    result.metric_valid_mask =
        FULLMAG_FDM_GPU_WORKSPACE_METRIC_IDENTITY |
        FULLMAG_FDM_GPU_WORKSPACE_METRIC_REVISIONS;
    if (accounting_valid) {
        result.metric_valid_mask |=
            FULLMAG_FDM_GPU_WORKSPACE_METRIC_ALLOCATIONS |
            FULLMAG_FDM_GPU_WORKSPACE_METRIC_FFT_PLANS |
            FULLMAG_FDM_GPU_WORKSPACE_METRIC_FOOTPRINT;
    }
    result.workspace_revision = ctx.gpu_workspace_revision;
    result.source_revision = ctx.rhs_source_revision;
    result.field_revision = ctx.rhs_field_revision;
    result.setup_device_allocation_count =
        ctx.gpu_workspace_setup_device_allocation_count;
    result.setup_device_allocation_bytes =
        ctx.gpu_workspace_setup_device_allocation_bytes;
    result.total_device_allocation_count =
        ctx.gpu_workspace_total_device_allocation_count;
    result.total_device_allocation_bytes =
        ctx.gpu_workspace_total_device_allocation_bytes;
    result.step_device_allocation_count =
        ctx.gpu_workspace_step_device_allocation_count;
    result.step_device_allocation_bytes =
        ctx.gpu_workspace_step_device_allocation_bytes;
    result.setup_fft_plan_creation_count =
        ctx.gpu_workspace_setup_fft_plan_creation_count;
    result.total_fft_plan_creation_count =
        ctx.gpu_workspace_total_fft_plan_creation_count;
    result.step_fft_plan_creation_count =
        ctx.gpu_workspace_step_fft_plan_creation_count;
    result.prepared_fft_workspace_count = ctx.has_multilayer_plan_v2
        ? static_cast<uint64_t>(ctx.multilayer_fft_workspaces.size())
        : (ctx.fft_plan_valid && ctx.fft_plan_inv_valid) ? 1U : 0U;
    result.workspace_bytes = ctx.gpu_workspace_current_device_bytes;
    result.peak_vram_bytes = ctx.gpu_workspace_peak_device_bytes;
    result.observed_step_count = ctx.gpu_workspace_observed_step_count;
    *out_telemetry = result;
    return true;
}

inline void fullmag_fdm_commit_operator_residency(Context &ctx) {
    auto &state = *ctx.execution_receipt;
    std::lock_guard<std::mutex> lock(state.accounting_mutex);
    const uint64_t required = fullmag_fdm_required_operator_mask(ctx);
    state.required_operator_mask |= required;
    for (uint64_t bit = 1; bit <= FULLMAG_FDM_OPERATOR_PIEZO_GAUSS_SOLVE; bit <<= 1) {
        if ((required & bit) != 0) {
            state.device_operator_mask |= bit;
            state.host_operator_mask &= ~bit;
        }
    }
    state.reduction_location = FULLMAG_FDM_LOCATION_DEVICE;
    state.setup_complete = true;
}

inline void fullmag_fdm_note_operator_device_execution(
    Context &ctx,
    uint64_t operator_mask)
{
    fullmag_fdm_note_operator_device_launch(
        *ctx.execution_receipt, operator_mask);
}

inline void fullmag_fdm_note_multilayer_rhs_device_execution(Context &ctx) {
    fullmag_fdm_note_operator_device_execution(
        ctx, FULLMAG_FDM_OPERATOR_MULTILAYER_INTERACTIONS);
    if (ctx.has_interfacial_dmi || ctx.has_rotated_interfacial_dmi || ctx.has_bulk_dmi) {
        fullmag_fdm_note_operator_device_execution(ctx, FULLMAG_FDM_OPERATOR_DMI);
    }
    if (ctx.has_uniaxial_anisotropy || ctx.has_cubic_anisotropy) {
        fullmag_fdm_note_operator_device_execution(
            ctx, FULLMAG_FDM_OPERATOR_ANISOTROPY);
    }
    if (ctx.has_external_field) {
        fullmag_fdm_note_operator_device_execution(
            ctx, FULLMAG_FDM_OPERATOR_EXTERNAL_FIELD);
    }
    if (fullmag_fdm_multilayer_has_active_mask(ctx)) {
        fullmag_fdm_note_operator_device_execution(ctx, FULLMAG_FDM_OPERATOR_MASKS);
    }
    if (ctx.mtj_transport != nullptr) {
        fullmag_fdm_note_operator_device_execution(ctx, FULLMAG_FDM_OPERATOR_GPU_TRANSPORT);
        if (context_mtj_has_interface_stt(ctx)) {
            fullmag_fdm_note_operator_device_execution(
                ctx, FULLMAG_FDM_OPERATOR_SLONCZEWSKI_STT);
        }
    }
    if (ctx.tier2_transport != nullptr) {
        fullmag_fdm_note_operator_device_execution(ctx, FULLMAG_FDM_OPERATOR_GPU_TRANSPORT);
        if (context_tier2_has_torque(ctx)) {
            fullmag_fdm_note_operator_device_execution(
                ctx, FULLMAG_FDM_OPERATOR_SLONCZEWSKI_STT);
        }
    }
    if (ctx.mtj_oersted != nullptr) {
        fullmag_fdm_note_operator_device_execution(ctx, FULLMAG_FDM_OPERATOR_OERSTED);
    }
}

inline bool fullmag_fdm_note_llg_rhs_torque_device_launch(
    Context &ctx,
    const char *operation)
{
#if FULLMAG_HAS_CUDA
    const cudaError_t launch_error = cudaGetLastError();
    if (launch_error != cudaSuccess) {
        ctx.last_error = std::string(operation) + ": " + cudaGetErrorString(launch_error);
        return false;
    }
#else
    (void)operation;
#endif
    if (ctx.has_zhang_li_stt) {
        fullmag_fdm_note_operator_device_execution(
            ctx, FULLMAG_FDM_OPERATOR_ZHANG_LI_STT);
    }
    if (ctx.has_slonczewski_stt) {
        fullmag_fdm_note_operator_device_execution(
            ctx, FULLMAG_FDM_OPERATOR_SLONCZEWSKI_STT);
    }
    if (ctx.has_sot) {
        fullmag_fdm_note_operator_device_execution(
            ctx, FULLMAG_FDM_OPERATOR_SOT);
    }
    return true;
}

inline void fullmag_fdm_mark_actual_operator_host(Context &ctx, uint64_t operator_mask) {
    fullmag_fdm_commit_operator_host_execution(*ctx.execution_receipt, operator_mask);
}

inline fullmag_fdm_execution_class_v1 fullmag_fdm_execution_class_locked(
    const ExecutionReceiptState &state)
{
    if (state.required_operator_mask == 0 ||
        fullmag_fdm_resolved_unknown_operator_mask_locked(state) != 0) {
        return FULLMAG_FDM_EXECUTION_UNKNOWN;
    }
    if (state.host_operator_mask == 0 &&
        (state.device_operator_mask & state.required_operator_mask) ==
            state.required_operator_mask) {
        return FULLMAG_FDM_EXECUTION_DEVICE_RESIDENT;
    }
    if (state.device_operator_mask == 0) return FULLMAG_FDM_EXECUTION_CPU;
    return FULLMAG_FDM_EXECUTION_HYBRID;
}

inline fullmag_fdm_execution_receipt_v2 fullmag_fdm_make_execution_receipt_v2(
    const Context &ctx)
{
    const auto &state = *ctx.execution_receipt;
    std::lock_guard<std::mutex> lock(state.accounting_mutex);

    fullmag_fdm_execution_receipt_v2 receipt{};
    receipt.abi_version = FULLMAG_FDM_EXECUTION_RECEIPT_ABI_V2;
    receipt.struct_size = sizeof(receipt);
    receipt.execution_class = fullmag_fdm_execution_class_locked(state);
    receipt.executed_backend =
        fullmag_fdm_executed_unknown_operator_mask_locked(state) == 0 &&
                state.executed_host_operator_mask == 0
            ? FULLMAG_FDM_EXECUTED_CUDA_FDM
            : FULLMAG_FDM_EXECUTED_UNKNOWN;
    receipt.device_ordinal = state.device_ordinal;
    receipt.precision = ctx.precision;
    receipt.integrator = ctx.integrator;
    receipt.required_operator_mask = state.required_operator_mask;
    receipt.device_operator_mask = state.device_operator_mask;
    receipt.host_operator_mask = state.host_operator_mask;
    receipt.resolved_unknown_operator_mask =
        fullmag_fdm_resolved_unknown_operator_mask_locked(state);
    receipt.executed_device_operator_mask = state.executed_device_operator_mask;
    receipt.executed_host_operator_mask = state.executed_host_operator_mask;
    receipt.executed_unknown_operator_mask =
        fullmag_fdm_executed_unknown_operator_mask_locked(state);
    receipt.reduction_location = state.reduction_location;
    receipt.control_location = state.control_location;
    receipt.fallback_count = state.fallback_count;
    receipt.setup_full_vector_h2d_count = state.setup_full_vector_h2d_count;
    receipt.setup_full_vector_h2d_bytes = state.setup_full_vector_h2d_bytes;
    receipt.hot_loop_full_vector_h2d_count = state.hot_loop_full_vector_h2d_count;
    receipt.hot_loop_full_vector_h2d_bytes = state.hot_loop_full_vector_h2d_bytes;
    receipt.hot_loop_full_vector_d2h_count = state.hot_loop_full_vector_d2h_count;
    receipt.hot_loop_full_vector_d2h_bytes = state.hot_loop_full_vector_d2h_bytes;
    receipt.hot_loop_host_compute_count = state.hot_loop_host_compute_count;
    receipt.hot_loop_host_sync_count = state.hot_loop_host_sync_count;
    receipt.hot_loop_control_scalar_d2h_bytes = state.hot_loop_control_scalar_d2h_bytes;
    receipt.hot_loop_control_scalar_host_sync_count =
        state.hot_loop_control_scalar_host_sync_count;
    receipt.setup_full_vector_d2h_count = state.setup_full_vector_d2h_count;
    receipt.setup_full_vector_d2h_bytes = state.setup_full_vector_d2h_bytes;
    receipt.observation_full_vector_h2d_count = state.observation_full_vector_h2d_count;
    receipt.observation_full_vector_h2d_bytes = state.observation_full_vector_h2d_bytes;
    receipt.observation_full_vector_d2h_count = state.observation_full_vector_d2h_count;
    receipt.observation_full_vector_d2h_bytes = state.observation_full_vector_d2h_bytes;
    receipt.accounting_valid = state.accounting_valid ? 1u : 0u;
    return receipt;
}

inline fullmag_fdm_execution_receipt_v1 fullmag_fdm_make_execution_receipt(
    const Context &ctx)
{
    const auto source = fullmag_fdm_make_execution_receipt_v2(ctx);
    fullmag_fdm_execution_receipt_v1 receipt{};
    receipt.abi_version = FULLMAG_FDM_EXECUTION_RECEIPT_ABI_V1;
    receipt.struct_size = sizeof(receipt);
    receipt.execution_class = source.execution_class;
    receipt.executed_backend = source.executed_backend;
    receipt.device_ordinal = source.device_ordinal;
    receipt.precision = source.precision;
    receipt.integrator = source.integrator;
    receipt.required_operator_mask = source.required_operator_mask;
    receipt.device_operator_mask = source.device_operator_mask;
    receipt.host_operator_mask = source.host_operator_mask;
    receipt.reduction_location = source.reduction_location;
    receipt.control_location = source.control_location;
    receipt.fallback_count = source.fallback_count;
    receipt.setup_full_vector_h2d_count = source.setup_full_vector_h2d_count;
    receipt.setup_full_vector_h2d_bytes = source.setup_full_vector_h2d_bytes;
    receipt.hot_loop_full_vector_h2d_count = source.hot_loop_full_vector_h2d_count;
    receipt.hot_loop_full_vector_h2d_bytes = source.hot_loop_full_vector_h2d_bytes;
    receipt.hot_loop_full_vector_d2h_count = source.hot_loop_full_vector_d2h_count;
    receipt.hot_loop_full_vector_d2h_bytes = source.hot_loop_full_vector_d2h_bytes;
    receipt.hot_loop_host_compute_count = source.hot_loop_host_compute_count;
    receipt.hot_loop_host_sync_count = source.hot_loop_host_sync_count;
    receipt.hot_loop_control_scalar_d2h_bytes = source.hot_loop_control_scalar_d2h_bytes;
    receipt.hot_loop_control_scalar_host_sync_count =
        source.hot_loop_control_scalar_host_sync_count;
    receipt.setup_full_vector_d2h_count = source.setup_full_vector_d2h_count;
    receipt.setup_full_vector_d2h_bytes = source.setup_full_vector_d2h_bytes;
    receipt.observation_full_vector_h2d_count = source.observation_full_vector_h2d_count;
    receipt.observation_full_vector_h2d_bytes = source.observation_full_vector_h2d_bytes;
    receipt.observation_full_vector_d2h_count = source.observation_full_vector_d2h_count;
    receipt.observation_full_vector_d2h_bytes = source.observation_full_vector_d2h_bytes;
    receipt.accounting_valid = source.accounting_valid;
    return receipt;
}

inline void fullmag_fdm_publish_multilayer_demag_stage_counters(
    const Context &ctx,
    fullmag_fdm_step_stats *stats)
{
    if (stats == nullptr) {
        return;
    }
    const MultilayerDemagStageCounters &counters =
        ctx.multilayer_demag_stage_counters;
    stats->multilayer_refresh_count = counters.refresh_count;
    stats->multilayer_forward_fft_count = counters.forward_fft_count;
    stats->multilayer_inverse_fft_count = counters.inverse_fft_count;
    stats->multilayer_pair_accumulation_count = counters.pair_accumulation_count;
}

inline void fullmag_fdm_fill_step_stats_metadata(
    const Context &ctx,
    fullmag_fdm_step_stats *stats,
    double dt,
    double suggested_next_dt = 0.0)
{
    if (stats == nullptr) {
        return;
    }
    std::memset(stats, 0, sizeof(*stats));
    stats->step = ctx.accepted_step_pending ? ctx.pending_step_count : ctx.step_count;
    stats->time_seconds = ctx.accepted_step_pending ? ctx.pending_time : ctx.current_time;
    stats->dt_seconds = dt;
    stats->suggested_next_dt = suggested_next_dt;
    fullmag_fdm_publish_hot_loop_audit(ctx, stats);
    fullmag_fdm_publish_multilayer_demag_stage_counters(ctx, stats);
}

/// Plain-old-data copy of SOT fields from Context.
/// Passed by value to CUDA kernels so they don't need host-side Context access.
struct SotParams {
    int    has_sot = 0;
    int    formula = FULLMAG_FDM_PRESCRIBED_SOT_LEGACY_V0;
    double xi_dl   = 0.0;  // ξ_DL damping-like efficiency
    double xi_fl   = 0.0;  // ξ_FL field-like efficiency
    double sx      = 0.0;  // σ̂_x (normalised)
    double sy      = 0.0;  // σ̂_y
    double sz      = 1.0;  // σ̂_z
    double amp     = 0.0;  // gamma_e ℏ J_signed/(2e Ms t_F) [1/s]
    const uint8_t *active_mask = nullptr;
    int has_active_mask = 0;
    const uint8_t *target_mask = nullptr;
    int has_target_mask = 0;
};

/// Build a SotParams from a Context.
inline SotParams sot_params_from_ctx(const Context &ctx) {
    SotParams p;
    if (!ctx.has_sot || ctx.Ms <= 0.0 || ctx.sot_thickness <= 0.0) return p;
    p.has_sot = 1;
    p.formula = static_cast<int>(ctx.sot_formula);
    p.xi_dl   = ctx.sot_xi_dl;
    p.xi_fl   = ctx.sot_xi_fl;
    double len = sqrt(ctx.sot_sigma[0]*ctx.sot_sigma[0] +
                      ctx.sot_sigma[1]*ctx.sot_sigma[1] +
                      ctx.sot_sigma[2]*ctx.sot_sigma[2]);
    double inv = (len > 1e-30) ? 1.0 / len : 0.0;
    p.sx = ctx.sot_sigma[0] * inv;
    p.sy = ctx.sot_sigma[1] * inv;
    p.sz = ctx.sot_sigma[2] * inv;
    if (ctx.sot_formula == FULLMAG_FDM_PRESCRIBED_SOT_V1) {
        p.amp = prescribed_sot_rate_prefactor(
            ctx.gamma, ctx.sot_je, ctx.Ms, ctx.sot_thickness);
    } else {
        constexpr double hbar_legacy = 1.054571817e-34;
        constexpr double elementary_charge_legacy = 1.60217662e-19;
        constexpr double mu0_legacy = 1.2566370614359173e-6;
        p.amp = fabs(ctx.sot_je) * hbar_legacy /
                (2.0 * elementary_charge_legacy * mu0_legacy * ctx.Ms * ctx.sot_thickness);
    }
    p.active_mask = ctx.active_mask;
    p.has_active_mask = ctx.has_active_mask ? 1 : 0;
    p.target_mask = ctx.sot_active_mask;
    p.has_target_mask = ctx.has_sot_active_mask ? 1 : 0;
    return p;
}

#if FULLMAG_HAS_CUDA
inline bool poll_interrupt(Context &ctx) {
    if (ctx.interrupt_poll == nullptr) {
        return false;
    }
    if (ctx.interrupt_poll(ctx.interrupt_poll_user_data) == 0) {
        return false;
    }
    ctx.step_interrupted = true;
    return true;
}

inline void restore_m_from_tmp(Context &ctx) {
    const size_t bytes =
        static_cast<size_t>(ctx.cell_count) *
        (ctx.precision == FULLMAG_FDM_PRECISION_DOUBLE ? sizeof(double) : sizeof(float));
    const DeviceVectorField &original =
        ctx.integrator == FULLMAG_FDM_INTEGRATOR_ABM3 && ctx.gpu_transport_pre_step_m_valid
            ? ctx.gpu_transport_pre_step_m : ctx.tmp;
    cudaMemcpy(ctx.m.x, original.x, bytes, cudaMemcpyDeviceToDevice);
    cudaMemcpy(ctx.m.y, original.y, bytes, cudaMemcpyDeviceToDevice);
    cudaMemcpy(ctx.m.z, original.z, bytes, cudaMemcpyDeviceToDevice);
}

namespace elastodynamics {
bool elasto_restore_state_from_pre_step(Context &ctx, cudaStream_t stream);
} // namespace elastodynamics

inline void abort_step_after_interrupt(Context &ctx, bool invalidate_fsal = true) {
    ctx.step_interrupted = true;
    if (invalidate_fsal) {
        ctx.fsal_valid = false;
    }
    restore_m_from_tmp(ctx);
    if (ctx.elasto_ws != nullptr) {
        (void)elastodynamics::elasto_restore_state_from_pre_step(ctx, nullptr);
    }
}

inline bool abort_step_from_tmp(Context &ctx, bool invalidate_fsal = true) {
    if (!poll_interrupt(ctx)) {
        return false;
    }
    abort_step_after_interrupt(ctx, invalidate_fsal);
    return true;
}
#endif

#if FULLMAG_HAS_CUDA

/// Allocate all device buffers.
bool context_alloc_device(Context &ctx);
bool context_preflight_single_grid_workspace(
    Context &ctx,
    const fullmag_fdm_plan_desc &plan,
    bool reserve_rotated_dmi);

/// Materialize the optional rotated-DMI observable storage after a v2 plan has
/// been imported.  When setup accounting is already sealed this may extend the
/// baseline exactly once, before the first public step.
bool context_ensure_rotated_dmi_workspace(Context &ctx);

/// Reject a v2 multilayer plan whose complete setup-owned CUDA workspace does
/// not fit before the first device allocation or cuFFT plan creation.
bool context_preflight_multilayer_workspace_v2(
    Context &ctx,
    const fullmag_fdm_multilayer_plan_desc_v2 &plan);

/// Free all device buffers.
void context_free_device(Context &ctx);

/// Upload initial magnetization (AoS f64 host → SoA device).
bool context_upload_magnetization_f64(Context &ctx, const double *m_xyz, uint64_t len);

/// Upload initial magnetization (AoS f32 host → SoA device).
bool context_upload_magnetization_f32(Context &ctx, const float *m_xyz, uint64_t len);

/// Upload a v2 multilayer layer magnetization from host f64 AoS storage.
bool context_upload_layer_magnetization_f64(
    Context &ctx,
    uint32_t layer_index,
    const double *m_xyz,
    uint64_t len);

/// Upload a v2 multilayer layer magnetization from host f32 AoS storage.
bool context_upload_layer_magnetization_f32(
    Context &ctx,
    uint32_t layer_index,
    const float *m_xyz,
    uint64_t len);

/// Upload active cell mask (host u8 -> device u8).
bool context_upload_active_mask(Context &ctx, const uint8_t *mask, uint64_t len);

/// Upload the Frozen Spins mask and activation reference. The reference is
/// supplied as AoS f64 host storage and converted to the selected device
/// precision for the resident checkpoint/restore buffer.
bool context_upload_frozen_spins(
    Context &ctx,
    const uint8_t *mask,
    uint64_t mask_len,
    const double *reference_xyz,
    uint64_t reference_len);

/// Upload prescribed-SOT target mask (host u8 -> device u8).
bool context_upload_sot_active_mask(Context &ctx, const uint8_t *mask, uint64_t len);

/// Upload canonical Slonczewski target mask (host u8 -> device u8).
bool context_upload_slonczewski_active_mask(Context &ctx, const uint8_t *mask, uint64_t len);

/// Upload region ids (host u32 -> device u32).
bool context_upload_region_mask(Context &ctx, const uint32_t *mask, uint64_t len);

/// Upload per-connection exchange coefficients (host f64[cell_count] per axis).
bool context_upload_exchange_faces(
    Context &ctx,
    const double *x_plus,
    const double *y_plus,
    const double *z_plus,
    uint64_t len);

/// Upload optional cellwise Ms and alpha (host f64[cell_count]; null keeps the scalar).
bool context_prescribed_mel_observables(Context &ctx, unsigned field_id, double *out, uint64_t len, double &energy);
bool context_upload_prescribed_mel(Context &ctx, uint32_t layer, const double *forms, uint64_t count);

bool context_upload_material_fields(
    Context &ctx,
    const double *ms_field,
    const double *alpha_field,
    uint64_t len);

/// Upload precomputed Newell tensor spectra (host f64 interleaved complex -> device complex).
bool context_upload_demag_kernel_spectra(
    Context &ctx,
    const double *kxx,
    const double *kyy,
    const double *kzz,
    const double *kxy,
    const double *kxz,
    const double *kyz,
    uint64_t len);

/// Upload v2 multilayer layer state and tensor-kernel payloads.
bool context_upload_multilayer_plan_v2(
    Context &ctx,
    const fullmag_fdm_multilayer_plan_desc_v2 &plan);

/// Prepare the initial cuFFT workspace used by staged v2 multilayer tensor kernels.
bool context_prepare_multilayer_fft_workspace_v2(Context &ctx);

/// Allocate the device-resident D-07 source/destination spectra for a
/// validated identity-transfer multilayer plan.  Push/pull plans deliberately
/// remain on the assisted path and do not allocate these buffers.
bool context_prepare_multilayer_batch_fft_workspace_v2(Context &ctx);

/// Prepare/re-plan the cuFFT workspace for one staged v2 multilayer tensor kernel.
bool context_prepare_multilayer_fft_workspace_for_kernel(
    Context &ctx,
    const DeviceMultilayerTensorKernel &kernel);

/// Upload boundary correction geometry data (T0/T1).
bool context_upload_boundary_correction(
    Context &ctx,
    uint8_t tier,
    double phi_floor,
    double delta_min,
    const double *volume_fraction,
    const double *face_link_xp, const double *face_link_xm,
    const double *face_link_yp, const double *face_link_ym,
    const double *face_link_zp, const double *face_link_zm,
    const double *delta_xp, const double *delta_xm,
    const double *delta_yp, const double *delta_ym,
    const double *delta_zp, const double *delta_zm,
    uint64_t cell_count);

/// Upload spatially varying uniaxial anisotropy constants (host f64 -> device f64).
bool context_upload_anisotropy_fields(
    Context &ctx,
    const double *ku1,
    const double *ku2,
    uint64_t len);

/// Upload spatially varying single-grid uniaxial anisotropy axis (host interleaved AoS f64 -> device SoA unit f64).
bool context_upload_single_grid_anisotropy_axis_field(
    Context &ctx,
    const double *axis_xyz,
    uint64_t cell_count);
bool context_upload_single_grid_curvilinear_dmi(
    Context &ctx,
    bool has_uniform_normal,
    const double uniform_normal_xyz[3],
    const double *dmi_vector_xyz,
    uint64_t cell_count);
bool context_upload_single_grid_vdw_thermo_llb_v1(
    Context &ctx,
    const fullmag_fdm_vdw_thermo_llb_desc_v1 &desc);
bool context_upload_layer_curvilinear_dmi(
    Context &ctx,
    DeviceMultilayerLayer &layer,
    const fullmag_fdm_layer_curvilinear_dmi_v1 &spec);

/// Validate and upload per-layer spatial material fields and exchange face coefficients (host f64 -> device f64).
bool context_upload_layer_spatial_material_fields(
    Context &ctx,
    DeviceMultilayerLayer &layer,
    const fullmag_fdm_layer_spatial_material_v1 &spec);

/// Allocate and initialize per-layer FP64 thermal noise device buffers and seed on a multilayer context.
bool context_configure_multilayer_thermal(
    Context &ctx,
    double temperature,
    uint64_t thermal_seed);

/// Pre-allocate VRAM ring buffer slots for the Hysteresis Supervisor (single-grid & multilayer).
bool context_supervisor_alloc_ring(Context &ctx, uint32_t slot_count);

/// Async D2D copy of current d_m into supervisor ring[slot] (single-grid & multilayer).
bool context_supervisor_save_slot(Context &ctx, uint32_t slot);

/// Async D2D copy of supervisor ring[slot] into d_m + invalidate caches (single-grid & multilayer).
bool context_supervisor_restore_slot(Context &ctx, uint32_t slot);

/// Pre-allocate thermal_noise device buffer(s) during setup while keeping temperature == 0.
bool context_supervisor_prepare_thermal(Context &ctx);

/// Launch deterministic Philox-4x32-10 + low-k periodic transverse perturbation on d_m.
bool launch_supervisor_perturb(
    Context &ctx,
    double angle_rad,
    uint32_t mode_flags,
    uint64_t seed);

/// Upload spatially varying cubic anisotropy constants (host f64 -> device f64).
bool context_upload_cubic_anisotropy_fields(
    Context &ctx,
    const double *kc1,
    const double *kc2,
    const double *kc3,
    uint64_t len);

/// Precompute static Oersted field profile for I = 1 A (host → device).
/// Must be called after context_alloc_device when has_oersted_cylinder is set.
bool context_precompute_oersted_field(Context &ctx);

/// Upload precomputed AoS Oersted field H_oe(x) [A/m] to the Oersted device buffer.
bool context_upload_oersted_field(Context &ctx, const double *field_xyz, uint64_t len);

/// Upload and mark a cell-wise profile as static external field H_ext [A/m].
bool context_mark_static_external_field_profile(
    Context &ctx,
    const double *field_xyz,
    uint64_t len);

/// Upload resolved cell-wise regional field bases and waveform descriptors.
bool context_upload_regional_field_drives(
    Context &ctx,
    const fullmag_fdm_regional_field_drive_desc_v1 *drives,
    uint32_t drive_count);
bool context_upload_regional_field_drives(
    Context &ctx,
    const fullmag_fdm_regional_field_drive_desc_v2 *drives,
    uint32_t drive_count);
bool context_upload_regional_field_drives(
    Context &ctx,
    const fullmag_fdm_regional_field_drive_desc_v3 *drives,
    uint32_t drive_count);

/// Values of the HOST_MULTIPLIER drives at `evaluation_time_s` (the solver
/// clock of the kernels). A non-finite value records
/// `mask_expression_non_finite` in ctx.last_error and is passed as 0.
RegionalFieldDriveHostMultipliers context_regional_field_drive_host_multipliers(
    Context &ctx,
    double evaluation_time_s);

/// Upload sparse demag boundary correction tensors.
bool context_upload_demag_boundary_corr(
    Context &ctx,
    const int32_t *target_idx,
    const int32_t *source_idx,
    const double *tensor,
    uint32_t target_count,
    uint32_t stencil_size);

/// Download a field observable from device to host as f64 AoS.
bool context_download_field_f64(
    Context &ctx,
    fullmag_fdm_observable observable,
    double *out_xyz,
    uint64_t out_len);

/// Download a field observable from device to host as f32 AoS.
bool context_download_field_f32(
    Context &ctx,
    fullmag_fdm_observable observable,
    float *out_xyz,
    uint64_t out_len);

/// Download a per-cell scalar energy-density observable as f64.
bool context_download_scalar_f64(
    Context &ctx,
    fullmag_fdm_observable observable,
    double *out_values,
    uint64_t out_len);

/// Download a per-cell scalar energy-density observable as f32.
bool context_download_scalar_f32(
    Context &ctx,
    fullmag_fdm_observable observable,
    float *out_values,
    uint64_t out_len);

// FP64 PG-BB: op 0 evaluates, 1 captures accepted m/g/H, 2 retracts a
// trial from accepted state, 3 restores accepted m. Scalars are layer-major.
bool context_multilayer_bb(Context &, uint32_t, double, double *, uint64_t);
// GPU scalar-only snapshot for staged v2 multilayer or region-masked stacked handles.
bool context_prepare_multilayer_scalar_workspace(
    Context &ctx,
    uint32_t layer_count);
bool context_snapshot_multilayer_scalars_v1(
    Context &ctx,
    fullmag_fdm_multilayer_layer_scalars_v1 *out_layers,
    uint32_t layer_count,
    double *out_e_mel);
bool launch_rotated_interfacial_dmi_field_fp64(Context &ctx);
bool launch_rotated_interfacial_dmi_field_fp32(Context &ctx);
// Single-layer PG-BB: op 0 evaluates, 1 captures accepted m/g/H, 2 retracts a
// trial from accepted state, 3 restores accepted m.
bool context_single_layer_bb(Context &, uint32_t, double, double *, uint64_t);

/// Download a v2 multilayer layer field observable from device to host as f64 AoS.
bool context_download_layer_field_f64(
    Context &ctx,
    uint32_t layer_index,
    fullmag_fdm_observable observable,
    double *out_xyz,
    uint64_t out_len);

/// Download a v2 multilayer layer field observable from device to host as f32 AoS.
bool context_download_layer_field_f32(
    Context &ctx,
    uint32_t layer_index,
    fullmag_fdm_observable observable,
    float *out_xyz,
    uint64_t out_len);

/// Download a downsampled preview of a field observable from device to host.
bool context_download_field_preview_f64(
    Context &ctx,
    fullmag_fdm_observable observable,
    uint32_t preview_nx,
    uint32_t preview_ny,
    uint32_t preview_nz,
    uint32_t z_origin,
    uint32_t z_stride,
    double *out_xyz,
    uint64_t out_len);

/// Download a downsampled preview of a field observable from device to host as f32.
bool context_download_field_preview_f32(
    Context &ctx,
    fullmag_fdm_observable observable,
    uint32_t preview_nx,
    uint32_t preview_ny,
    uint32_t preview_nz,
    uint32_t z_origin,
    uint32_t z_stride,
    float *out_xyz,
    uint64_t out_len);

/// Populate device info cache.
bool context_query_device_info(Context &ctx);

/// Populate H_ex / H_demag / H_eff for the current state without advancing time.
bool context_refresh_observables(Context &ctx);
bool context_ensure_observable_fields(Context &ctx, uint64_t required_mask);
void context_invalidate_observables(Context &ctx);

/// Stage multilayer MTJ interface tables (IEC, EB, iPMA) on device before step 0.
bool context_configure_multilayer_mtj_v1(
    Context &ctx,
    const fullmag_fdm_mtj_iec_desc_v1 *iecs,
    uint32_t iec_count,
    const fullmag_fdm_mtj_eb_desc_v1 *ebs,
    uint32_t eb_count,
    const fullmag_fdm_mtj_ipma_desc_v1 *ipmas,
    uint32_t ipma_count,
    bool &out_abi_error,
    const double *pair_j1 = nullptr,
    const double *pair_j2 = nullptr);

/// Slice M1.2A+B multilayer MTJ transport, circuit, STT, VCMA, and Oersted entrypoints.
bool context_configure_multilayer_mtj_transport_v1(
    Context &ctx,
    const fullmag_fdm_mtj_transport_stack_desc_v1 *desc,
    bool &out_abi_error);
bool context_configure_multilayer_mtj_circuit_v1(
    Context &ctx,
    const fullmag_fdm_mtj_circuit_attach_desc_v1 *desc,
    bool &out_abi_error);
bool context_reconfigure_multilayer_mtj_circuit_v1(
    Context &ctx,
    const fullmag_fdm_mtj_circuit_attach_desc_v1 *desc,
    const double *external_field_am_opt,
    bool reset_lockin,
    bool reset_reactive_state,
    bool &out_abi_error);
bool context_get_multilayer_mtj_electrical_v1(
    Context &ctx,
    fullmag_mtj_circuit_stage_state_v1 *out_stage_state,
    fullmag_mtj_electrical_observables_v1 *out_observables,
    fullmag_fdm_mtj_breakdown_info_v1 *out_breakdown,
    bool &out_abi_error);
bool context_set_multilayer_mtj_circuit_state_v1(
    Context &ctx,
    const fullmag_mtj_circuit_stage_state_v1 *state,
    bool &out_abi_error);
void context_destroy_multilayer_mtj_transport_and_circuit(Context &ctx);
bool context_capture_multilayer_mtj_pre_step_state(Context &ctx);
bool context_rollback_multilayer_mtj_pre_step_state(Context &ctx);
const double *context_mtj_barrier_delta_phi_ptr(const Context &ctx, uint32_t barrier_index);
const double *const *context_mtj_barrier_delta_phi_table(const Context &ctx);
bool context_mtj_circuit_is_initialized(const Context &ctx);
MtjDeviceObservableView context_mtj_observable_view(const Context &ctx);

bool launch_multilayer_mtj_stage_eval_fp64(
    Context &ctx,
    double t_stage,
    double dt_stage,
    uint32_t stage_idx);
bool launch_multilayer_mtj_commit_step_fp64(
    Context &ctx,
    double t_n,
    double dt);
bool launch_multilayer_interface_stt_fp64(Context &ctx);
bool context_configure_multilayer_mtj_oersted_v1(
    Context &ctx,
    const fullmag_fdm_mtj_transport_stack_desc_v1 &desc);
void context_destroy_multilayer_mtj_oersted(Context &ctx);
bool launch_multilayer_oersted_fp64(Context &ctx);

/// Slice M1.2C device-resident MTJ electrical & vortex core observable reductions.
bool context_configure_multilayer_mtj_observables_v1(
    Context &ctx,
    const fullmag_mtj_vortex_tracker_config_v1 *config,
    bool &out_abi_error);
bool context_mtj_observables_vortex_enabled(const Context &ctx);
bool context_snapshot_multilayer_mtj_observables_v1(
    Context &ctx,
    fullmag_mtj_electrical_observables_v1 *out_electrical,
    fullmag_vortex_core_state_v1 *out_vortex);

#if FULLMAG_HAS_CUDA
void context_destroy_multilayer_tier2_transport(Context &ctx);
bool context_configure_multilayer_tier2_transport_v1(
    Context &ctx,
    const fullmag_fdm_tier2_transport_desc_v1 *desc,
    bool &out_abi_error);
bool launch_multilayer_tier2_stage_eval_fp64(
    Context &ctx,
    double t_stage,
    double dt_stage,
    unsigned int stage_idx);
bool context_evaluate_multilayer_tier2_transport_v1(
    Context &ctx,
    double evaluation_time_s,
    double *out_potential_v,
    uint64_t potential_len,
    double *out_mu_s_xyz,
    uint64_t mu_s_len,
    double *out_torque_g_xyz,
    uint64_t torque_len,
    fullmag_fdm_tier2_interface_obs_v1 *out_iface_obs,
    uint64_t iface_obs_len,
    fullmag_fdm_tier2_telemetry_v1 *out_telemetry,
    bool &out_abi_error);
bool context_get_multilayer_tier2_telemetry_v1(
    Context &ctx,
    fullmag_fdm_tier2_interface_obs_v1 *out_iface_obs,
    uint64_t iface_obs_len,
    fullmag_fdm_tier2_telemetry_v1 *out_telemetry,
    bool &out_abi_error);
#endif
void context_destroy_multilayer_mtj_observables(Context &ctx);

/// Replace a v2 multilayer layer's push/pull maps with exact volume-weighted CSR.
bool context_set_multilayer_layer_volume_transfer_v1(
    Context &ctx,
    uint32_t layer_index,
    const uint64_t *push_offsets,
    const uint64_t *push_indices,
    const double *push_weights,
    uint64_t push_cell_count,
    uint64_t push_entry_count,
    const uint64_t *pull_offsets,
    const uint64_t *pull_indices,
    const double *pull_weights,
    uint64_t pull_cell_count,
    uint64_t pull_entry_count);

/// Populate only H_demag for the current state without advancing time.
bool context_refresh_demag_observable(Context &ctx);

/// Materialize one per-cell energy-density observable from current device state.
bool context_refresh_energy_density_observable(
    Context &ctx,
    fullmag_fdm_observable observable);

/// Populate full current-step diagnostics from the current device state.
bool context_fill_current_stats(Context &ctx, fullmag_fdm_step_stats *out_stats);

/// Compute moment-weighted average magnetization (<mx>, <my>, <mz>) on GPU.
bool reduce_average_m_fp64(Context &ctx, double out_avg_m[3]);
bool reduce_average_m_fp32(Context &ctx, double out_avg_m[3]);

/// Lazily materialize full-domain h_demag_visual when active Z-slab demag is used.
bool launch_demag_visual_full_grid_fp64(Context &ctx);
bool launch_demag_visual_full_grid_fp32(Context &ctx);

/// Begin an asynchronous field snapshot with private staging + pinned host storage.
AsyncFieldSnapshot *context_begin_async_field_snapshot(
    Context &ctx,
    fullmag_fdm_observable observable);

/// Wait for an asynchronous field snapshot to complete and expose the pinned payload.
bool context_wait_async_field_snapshot(
    AsyncFieldSnapshot &snapshot,
    const void **out_data,
    uint64_t &out_len_bytes,
    fullmag_fdm_snapshot_desc &out_desc,
    std::string &error);

/// Destroy an asynchronous field snapshot and free all owned resources.
void context_destroy_async_field_snapshot(AsyncFieldSnapshot *snapshot);

/// Begin an asynchronous downsampled preview snapshot.
AsyncPreviewSnapshot *context_begin_async_preview_snapshot(
    Context &ctx,
    fullmag_fdm_observable observable,
    uint32_t preview_nx,
    uint32_t preview_ny,
    uint32_t preview_nz,
    uint32_t z_origin,
    uint32_t z_stride);

/// Wait for an asynchronous preview snapshot to complete and expose the payload.
bool context_wait_async_preview_snapshot(
    AsyncPreviewSnapshot &snapshot,
    const void **out_data,
    uint64_t &out_len_bytes,
    fullmag_fdm_snapshot_desc &out_desc,
    std::string &error);

/// Destroy an asynchronous preview snapshot and free all owned resources.
void context_destroy_async_preview_snapshot(AsyncPreviewSnapshot *snapshot);

#endif // FULLMAG_HAS_CUDA

} // namespace fdm
} // namespace fullmag

#endif // FULLMAG_FDM_CONTEXT_HPP
