#ifndef FULLMAG_FEM_H
#define FULLMAG_FEM_H

#include <stddef.h>
#include <stdint.h>
#include "fullmag_cuda_wait_mode.h"

/* Export only the public C ABI when building the Windows shared library. */
#if defined(_WIN32)
#if defined(FULLMAG_FEM_BUILD_SHARED)
#define FULLMAG_FEM_API __declspec(dllexport)
#else
#define FULLMAG_FEM_API __declspec(dllimport)
#endif
#else
#define FULLMAG_FEM_API
#endif

#ifdef __cplusplus
extern "C" {
#endif

#define FULLMAG_FEM_OK 0
#define FULLMAG_FEM_ERR_INVALID -1
#define FULLMAG_FEM_ERR_UNAVAILABLE -2
#define FULLMAG_FEM_ERR_INTERNAL -3
#define FULLMAG_FEM_ERR_INTERRUPTED -4

/* v4: fullmag_fem_time_dependence_desc carries the time program of a
 * FULLMAG_FEM_TIME_HOST_EXPRESSION waveform (mask terms, ADR 0081). */
#define FULLMAG_FEM_REGIONAL_FIELD_DRIVE_ABI_VERSION 4u
/* At most this many HOST_EXPRESSION drives per backend on the GPU lane. */
#define FULLMAG_FEM_MAX_HOST_EXPRESSION_DRIVES 8u

typedef enum {
    FULLMAG_FEM_PRECISION_SINGLE = 1,
    FULLMAG_FEM_PRECISION_DOUBLE = 2,
} fullmag_fem_precision;

typedef enum {
    FULLMAG_FEM_INTEGRATOR_HEUN = 1,
    FULLMAG_FEM_INTEGRATOR_RK4 = 2,
    FULLMAG_FEM_INTEGRATOR_RK23_BS = 3,
    FULLMAG_FEM_INTEGRATOR_RK45_DP54 = 4,
} fullmag_fem_integrator;

typedef enum {
    FULLMAG_FEM_HOST_THREAD_POLICY_NONE = 0,
    FULLMAG_FEM_HOST_THREAD_POLICY_EXTERNAL_AUTO_RESOLVED = 1,
    FULLMAG_FEM_HOST_THREAD_POLICY_SMALL_MESH = 2,
    FULLMAG_FEM_HOST_THREAD_POLICY_MEDIUM_MESH = 3,
    FULLMAG_FEM_HOST_THREAD_POLICY_GPU_DEFAULT_ONE = 4,
    FULLMAG_FEM_HOST_THREAD_POLICY_AUTO_UNCAPPED = 5,
} fullmag_fem_host_thread_policy_reason;

typedef enum {
    FULLMAG_FEM_STT_FORMULA_LEGACY_FULLMAG_V0 = 0,
    /* Historical canonical evaluator; read-only provenance only. */
    FULLMAG_FEM_STT_FORMULA_SLONCZEWSKI_V1 = 1,
    FULLMAG_FEM_STT_FORMULA_ZHANG_LI_V1 = 2,
    /* Corrected canonical Slonczewski evaluator (Omega_J uses hbar/e). */
    FULLMAG_FEM_STT_FORMULA_SLONCZEWSKI_V2 = 3,
    /* Corrected canonical Zhang-Li evaluator: electron-drift sign for conventional J_c
     * (u_e = -(g mu_B P / (2 e Ms)) J_c, equivalent to T_G = +(u.grad)m - beta m x (u.grad)m). */
    FULLMAG_FEM_STT_FORMULA_ZHANG_LI_V2 = 4,
} fullmag_fem_stt_formula_version;

typedef enum {
    FULLMAG_FEM_STT_REALIZATION_NONE = 0,
    FULLMAG_FEM_STT_REALIZATION_SLONCZEWSKI_THIN_LAYER_V1 = 1,
    FULLMAG_FEM_STT_REALIZATION_SLONCZEWSKI_INTERFACE_FLUX_V1 = 2,
} fullmag_fem_stt_realization_version;

typedef enum {
    FULLMAG_FEM_STT_OPERATOR_NONE = 0,
    FULLMAG_FEM_STT_OPERATOR_ZL_CENTRAL_REFERENCE_V1 = 1,
} fullmag_fem_stt_operator_version;

typedef enum {
    FULLMAG_FEM_SOT_FORMULA_NONE = 0,
    FULLMAG_FEM_SOT_FORMULA_PRESCRIBED_V1 = 1,
} fullmag_fem_sot_formula_version;

typedef struct {
    double atol;
    double rtol;
    double dt_initial;
    double dt_min;
    double dt_max;
    double safety;
    double growth_limit;
    double shrink_limit;
    uint32_t max_reject;
} fullmag_fem_adaptive_config;

#define FULLMAG_FEM_ADAPTIVE_CONFIG_V2_ABI_VERSION 2u

typedef struct {
    uint32_t abi_version;
    uint32_t struct_size;
    fullmag_fem_adaptive_config base;
    int has_max_spin_rotation;
    double max_spin_rotation;
    int has_norm_tolerance;
    double norm_tolerance;
} fullmag_fem_adaptive_config_v2;

typedef enum {
    FULLMAG_FEM_OBSERVABLE_M = 1,
    FULLMAG_FEM_OBSERVABLE_H_EX = 2,
    FULLMAG_FEM_OBSERVABLE_H_DEMAG = 3,
    FULLMAG_FEM_OBSERVABLE_H_EXT = 4,
    FULLMAG_FEM_OBSERVABLE_H_EFF = 5,
    FULLMAG_FEM_OBSERVABLE_H_ANI = 6,
    FULLMAG_FEM_OBSERVABLE_H_DMI = 7,
    FULLMAG_FEM_OBSERVABLE_H_MEL = 8,
    // F-12: added observables for cubic anisotropy, bulk DMI, Oersted, thermal
    FULLMAG_FEM_OBSERVABLE_H_ANI_CUBIC = 9,
    FULLMAG_FEM_OBSERVABLE_H_DMI_BULK = 10,
    FULLMAG_FEM_OBSERVABLE_H_OE = 11,
    FULLMAG_FEM_OBSERVABLE_H_THERM = 12,
    FULLMAG_FEM_OBSERVABLE_TORQUE = 13,
    FULLMAG_FEM_OBSERVABLE_DEMAG_PHI = 14,
    FULLMAG_FEM_OBSERVABLE_H_DRIVE = 15,
    FULLMAG_FEM_OBSERVABLE_TORQUE_STT = 16,
    FULLMAG_FEM_OBSERVABLE_TORQUE_SOT = 17,
} fullmag_fem_observable;

typedef enum {
    FULLMAG_FEM_TIME_CONSTANT = 0,
    FULLMAG_FEM_TIME_SINUSOIDAL = 1,
    FULLMAG_FEM_TIME_PULSE = 2,
    FULLMAG_FEM_TIME_PIECEWISE_LINEAR = 3,
    FULLMAG_FEM_TIME_SINC_PULSE = 4,
    /* The multiplier is the value of the descriptor's time program
     * (fullmag_time_expr.v1, native/include/fullmag_time_expression.h),
     * evaluated on the host once per field build at the drive's clock. */
    FULLMAG_FEM_TIME_HOST_EXPRESSION = 5,
} fullmag_fem_time_dependence_kind;

typedef enum {
    FULLMAG_FEM_TIME_STAGE_LOCAL = 0,
    FULLMAG_FEM_TIME_ABSOLUTE = 1,
} fullmag_fem_time_origin;

typedef enum {
    FULLMAG_FEM_FIELD_TARGET_GLOBAL = 0,
    FULLMAG_FEM_FIELD_TARGET_ELEMENT_MARKERS = 1,
} fullmag_fem_field_target_kind;

typedef enum {
    FULLMAG_FEM_SPATIAL_PROFILE_UNIFORM = 0,
    FULLMAG_FEM_SPATIAL_PROFILE_SINC = 1,
    FULLMAG_FEM_SPATIAL_PROFILE_GEOMETRY_MASK = 2,
    FULLMAG_FEM_SPATIAL_PROFILE_GAUSSIAN_PLANE_WAVE = 3,
    FULLMAG_FEM_SPATIAL_PROFILE_PREPROJECTED_NODAL = 4,
} fullmag_fem_spatial_profile_kind;

typedef enum {
    FULLMAG_FEM_SPATIAL_WINDOW_NONE = 0,
    FULLMAG_FEM_SPATIAL_WINDOW_HANN = 1,
} fullmag_fem_spatial_window_kind;

typedef enum {
    FULLMAG_FEM_GEOMETRY_BOX = 1,
    FULLMAG_FEM_GEOMETRY_CYLINDER = 2,
    FULLMAG_FEM_GEOMETRY_TRANSLATE = 3,
    FULLMAG_FEM_GEOMETRY_DIFFERENCE = 4,
    FULLMAG_FEM_GEOMETRY_UNION = 5,
    FULLMAG_FEM_GEOMETRY_INTERSECTION = 6,
} fullmag_fem_geometry_mask_kind;

typedef struct {
    double time_s;
    double value;
} fullmag_fem_time_point;

typedef struct {
    double frequency_hz;
    double phase_rad;
    double offset;
} fullmag_fem_sinusoidal_time_desc;

typedef struct {
    double t_on_s;
    double t_off_s;
} fullmag_fem_pulse_time_desc;

typedef struct {
    double cutoff_hz;
    double t0_s;
    double amplitude;
} fullmag_fem_sinc_pulse_time_desc;

typedef union {
    fullmag_fem_sinusoidal_time_desc sinusoidal;
    fullmag_fem_pulse_time_desc pulse;
    fullmag_fem_sinc_pulse_time_desc sinc_pulse;
} fullmag_fem_time_dependence_parameters;

typedef struct {
    uint32_t abi_version;
    uint32_t struct_size;
    uint32_t kind;
    fullmag_fem_time_dependence_parameters parameters;
    const fullmag_fem_time_point *points;
    uint64_t point_count;
    /* HOST_EXPRESSION only: fullmag_time_expr.v1 words; null and 0 otherwise. */
    const double *time_program;
    uint64_t time_program_len;
} fullmag_fem_time_dependence_desc;

/*
 * Append-only prescribed-SOT envelope descriptor.  Unlike the regional-field
 * waveform, this descriptor carries the dimensionless amplitude explicitly so
 * all canonical TimeEnvelopeIR variants retain their SI multiplier semantics.
 * The envelope is evaluated at the RK stage time; time_origin is retained for
 * the ABI so direct C callers can request stage-local evaluation explicitly.
 */
#define FULLMAG_FEM_SOT_ENVELOPE_ABI_VERSION 1u
typedef struct {
    uint32_t abi_version;
    uint32_t struct_size;
    uint32_t kind;
    uint32_t time_origin;
    double amplitude;
    double frequency_hz;
    double phase_rad;
    double offset;
    double t_on_s;
    double t_off_s;
    double center_s;
    double bandwidth_hz;
    const fullmag_fem_time_point *points;
    uint64_t point_count;
} fullmag_fem_sot_envelope_desc;

typedef struct {
    uint32_t abi_version;
    uint32_t struct_size;
    uint32_t kind;
    const uint32_t *element_markers;
    uint64_t element_marker_count;
} fullmag_fem_field_target_desc;

typedef struct {
    uint32_t kind;
    uint32_t child_a;
    uint32_t child_b;
    double center_m[3];
    double size_m[3];
    double axis[3];
    double radius_m;
    double height_m;
    double translation_m[3];
} fullmag_fem_geometry_mask_node;

typedef struct {
    uint32_t abi_version;
    uint32_t struct_size;
    const fullmag_fem_geometry_mask_node *nodes;
    uint64_t node_count;
    uint32_t root_index;
} fullmag_fem_geometry_mask_desc;

typedef struct {
    uint32_t abi_version;
    uint32_t struct_size;
    uint32_t kind;
    double sinc_axis[3];
    double sinc_period_m;
    double sinc_center_m;
    double sinc_width_m;
    uint32_t sinc_window;
    const fullmag_fem_geometry_mask_desc *geometry_mask;
    double gaussian_center_x_m;
    double gaussian_center_y_m;
    double gaussian_carrier_origin_x_m;
    double gaussian_sigma_x_m;
    double gaussian_sigma_y_m;
    double gaussian_wavelength_m;
    double gaussian_carrier_phase_rad;
    const double *preprojected_h_xyz_a_per_m;
    uint64_t preprojected_h_value_count;
} fullmag_fem_spatial_profile_desc;

typedef struct {
    uint32_t abi_version;
    uint32_t struct_size;
    uint64_t stable_id_hash;
    fullmag_fem_field_target_desc target;
    fullmag_fem_spatial_profile_desc spatial_profile;
    double amplitude_b_t;
    double direction[3];
    fullmag_fem_time_dependence_desc waveform;
    uint32_t time_origin;
} fullmag_fem_regional_field_drive_desc;

typedef struct {
    uint32_t abi_version;
    uint32_t struct_size;
    uint64_t time_dependence_desc_size;
    uint64_t field_target_desc_size;
    uint64_t spatial_profile_desc_size;
    uint64_t regional_field_drive_desc_size;
    uint64_t plan_desc_size;
    uint64_t plan_regional_field_drives_offset;
    uint64_t plan_regional_field_drive_count_offset;
    uint64_t plan_stage_start_time_s_offset;
    uint64_t step_stats_size;
    uint64_t step_stats_drive_energy_joules_offset;
    uint64_t step_stats_rk_transaction_capture_host_wall_time_ns_offset;
    uint64_t step_stats_demag_hypre_timed_solve_count_offset;
} fullmag_fem_regional_field_drive_abi_layout;

typedef enum {
    FULLMAG_FEM_LINEAR_SOLVER_CG = 1,
    FULLMAG_FEM_LINEAR_SOLVER_GMRES = 2,
} fullmag_fem_linear_solver;

typedef enum {
    FULLMAG_FEM_PRECONDITIONER_NONE = 0,
    FULLMAG_FEM_PRECONDITIONER_JACOBI = 1,
    FULLMAG_FEM_PRECONDITIONER_AMG = 2,
} fullmag_fem_preconditioner;

typedef enum {
    FULLMAG_FEM_DEMAG_AIRBOX_DIRICHLET = 1,
    FULLMAG_FEM_DEMAG_AIRBOX_ROBIN     = 2,
    FULLMAG_FEM_DEMAG_FREDKIN_KOEHLER  = 3,
} fullmag_fem_demag_realization;

typedef enum {
    FULLMAG_FEM_STAGE_STOP_REASON_TORQUE = 1,
    FULLMAG_FEM_STAGE_STOP_REASON_ENERGY = 2,
    FULLMAG_FEM_STAGE_STOP_REASON_MAX_STEPS = 3,
    FULLMAG_FEM_STAGE_STOP_REASON_MAX_PSEUDOTIME = 4,
    FULLMAG_FEM_STAGE_STOP_REASON_MAX_PHYSICAL_TIME = 5,
    FULLMAG_FEM_STAGE_STOP_REASON_USER_CANCELLED = 6,
    FULLMAG_FEM_STAGE_STOP_REASON_BACKEND_ERROR = 7,
    FULLMAG_FEM_STAGE_STOP_REASON_GRADIENT = 8,
} fullmag_fem_stage_stop_reason;

typedef enum {
    FULLMAG_FEM_RELAX_PROJECTED_GRADIENT_BB = 1,
    FULLMAG_FEM_RELAX_NONLINEAR_CG = 2,
    FULLMAG_FEM_RELAX_TANGENT_PLANE_IMPLICIT = 3,
} fullmag_fem_relax_algorithm;

typedef int (*fullmag_fem_interrupt_poll_fn)(void *user_data);

/*
 * Append-only native CPU RK hook for a magnetization-dependent Oersted
 * source.  The callback is deliberately independent of the v1 plan and step
 * ABI: it receives the exact stage magnetization and time, returns a complete
 * nodal H_oe field in A/m, and may maintain a transactional solved-current
 * cache through the optional attempt hooks.  GPU execution rejects this hook
 * until a device-resident implementation is qualified.
 */
#define FULLMAG_FEM_STAGE_OERSTED_CALLBACK_ABI_VERSION 1u
#define FULLMAG_FEM_STAGE_OERSTED_CALLBACK_ERROR_CAPACITY 256u

typedef int (*fullmag_fem_stage_oersted_evaluate_fn)(
    void *user_data,
    const double *m_xyz,
    uint64_t m_xyz_len,
    double evaluation_time_s,
    uint64_t stage_identity,
    double *out_h_xyz_apm,
    uint64_t out_h_xyz_len,
    uint64_t *out_source_state_revision,
    char *error_message,
    uint64_t error_message_capacity);

typedef int (*fullmag_fem_stage_oersted_attempt_fn)(
    void *user_data,
    uint64_t target_step,
    uint64_t attempt_identity,
    double time_start_s,
    double dt_seconds,
    char *error_message,
    uint64_t error_message_capacity);

typedef struct {
    uint32_t abi_version;
    uint32_t reserved_flags;
    uint64_t struct_size;
    void *user_data;
    fullmag_fem_stage_oersted_evaluate_fn evaluate;
    fullmag_fem_stage_oersted_attempt_fn begin_attempt;
    fullmag_fem_stage_oersted_attempt_fn commit_attempt;
    fullmag_fem_stage_oersted_attempt_fn rollback_attempt;
} fullmag_fem_stage_oersted_callback_v1;

/* Append-only native CPU RK hook for a reciprocal charge--spin solve.  The
 * callback receives the exact stage magnetization and returns the raw
 * Gilbert-form transport source T_G in 1/s.  The native RHS adds
 * (T_G + alpha m x T_G) / (1 + alpha^2) with the local damping after the
 * standard LLG, STT and SOT terms; GPU execution rejects this hook until a
 * device-resident implementation is qualified. */
#define FULLMAG_FEM_STAGE_TRANSPORT_CALLBACK_ABI_VERSION 1u
#define FULLMAG_FEM_STAGE_TRANSPORT_CALLBACK_ERROR_CAPACITY 256u

typedef int (*fullmag_fem_stage_transport_evaluate_fn)(
    void *user_data,
    const double *m_xyz,
    uint64_t m_xyz_len,
    double evaluation_time_s,
    uint64_t stage_identity,
    double *out_torque_xyz_per_s,
    uint64_t out_torque_xyz_len,
    uint64_t *out_source_state_revision,
    char *error_message,
    uint64_t error_message_capacity);

typedef int (*fullmag_fem_stage_transport_attempt_fn)(
    void *user_data,
    uint64_t target_step,
    uint64_t attempt_identity,
    double time_start_s,
    double dt_seconds,
    char *error_message,
    uint64_t error_message_capacity);

typedef struct {
    uint32_t abi_version;
    uint32_t reserved_flags;
    uint64_t struct_size;
    void *user_data;
    fullmag_fem_stage_transport_evaluate_fn evaluate;
    fullmag_fem_stage_transport_attempt_fn begin_attempt;
    fullmag_fem_stage_transport_attempt_fn commit_attempt;
    fullmag_fem_stage_transport_attempt_fn rollback_attempt;
} fullmag_fem_stage_transport_callback_v1;

/* Canonical typed mesh descriptor. Wire values are stable ABI, not Gmsh IDs. */
#define FULLMAG_FEM_MESH_DESC_ABI_VERSION 3u
#define FULLMAG_FEM_MESH_DESC_ABI_LAYOUT_FINGERPRINT \
    "fullmag:fem-mesh-desc:abi:v3:lp64:size264:typed-csr-quadratic-geometry"

#define FULLMAG_FEM_CELL_TET4 1u
#define FULLMAG_FEM_CELL_PRISM6 2u
#define FULLMAG_FEM_CELL_PYRAMID5 3u
#define FULLMAG_FEM_CELL_HEX8 4u

#define FULLMAG_FEM_FACET_TRI3 1u
#define FULLMAG_FEM_FACET_QUAD4 2u

#define FULLMAG_FEM_FACET_ROLE_EXTERIOR 1u
#define FULLMAG_FEM_FACET_ROLE_MATERIAL_INTERFACE 2u
#define FULLMAG_FEM_FACET_ROLE_PERIODIC_SEAM 3u

typedef struct {
    uint32_t abi_version;
    uint32_t struct_size;

    const double *nodes_xyz;
    uint64_t nodes_xyz_len;

    const uint32_t *cell_types;
    uint64_t cell_types_len;
    const uint32_t *cell_offsets;
    uint64_t cell_offsets_len;
    const uint32_t *cell_nodes;
    uint64_t cell_nodes_len;
    const uint64_t *cell_global_ordinals;
    uint64_t cell_global_ordinals_len;
    const uint32_t *cell_markers;
    uint64_t cell_markers_len;

    const uint32_t *facet_types;
    uint64_t facet_types_len;
    const uint32_t *facet_roles;
    uint64_t facet_roles_len;
    const uint32_t *facet_offsets;
    uint64_t facet_offsets_len;
    const uint32_t *facet_nodes;
    uint64_t facet_nodes_len;
    const uint64_t *facet_global_ordinals;
    uint64_t facet_global_ordinals_len;
    const uint32_t *facet_markers;
    uint64_t facet_markers_len;

    /* Static periodic node pairs as [node_a0,node_b0,node_a1,node_b1,...].
       Supported native CPU/MFEM static-reduction paths consume these to build
       periodic node classes for k=0 local operators, demag Poisson reduction,
       and static-periodic driven-response projection.  Unsupported lanes must
       reject them explicitly rather than silently treating seams as open. */
    const uint32_t *periodic_node_pairs;
    uint64_t periodic_node_pairs_len;

    /* MFEM boundary attribute markers for periodic seam face pairs,
       stored as [marker_a0, marker_b0, marker_a1, marker_b1, ...].
       Used to exclude periodic seam faces from Robin boundary mass
       when demag PBC is enabled.  Pass NULL / 0 when not applicable. */
    const uint32_t *periodic_boundary_pair_markers;
    uint64_t periodic_boundary_pair_markers_len;

    /* Optional quadratic Tet4 geometry. Both pairs must be NULL/0 for
       linear geometry. Otherwise include all E edges, even straight and air
       edges. List zero-based (a,b), a < b, in strict lexicographic order.
       The corresponding xyz triple is the physical image in metres of the
       reference edge midpoint (Lagrange geometry, not a field coefficient). */
    const uint32_t *geometry_edges;
    uint64_t geometry_edges_len;    /* scalar count = 2E */
    const double *geometry_points_m;
    uint64_t geometry_points_m_len; /* scalar count = 3E */
} fullmag_fem_mesh_desc;

/*
 * Stateless MFEM mesh/function-space preparation.
 *
 * The producer imports the canonical mesh, builds and validates an MFEM Mesh
 * and H1 FiniteElementSpace, and returns versioned evidence. It must not
 * initialize a solver Context or configure a runtime device.
 */
#define FULLMAG_FEM_MESH_SPACE_PREPARATION_ABI_VERSION 1u
#define FULLMAG_FEM_MESH_SPACE_PREPARATION_PRODUCER_ID "fullmag.mfem.mesh_space"
#define FULLMAG_FEM_MESH_SPACE_PREPARATION_SCHEMA_VERSION "mfem_mesh_space_evidence.v1"
#define FULLMAG_FEM_MESH_SPACE_PREPARATION_PRODUCER_VERSION "1"
#define FULLMAG_FEM_MESH_SPACE_PREPARATION_FINGERPRINT_CAPACITY 65u

#define FULLMAG_FEM_FE_FAMILY_H1 1u

typedef struct {
    uint32_t abi_version;
    uint32_t struct_size;
    const fullmag_fem_mesh_desc *mesh;
    uint32_t fe_order;
    uint32_t reserved_flags;
} fullmag_fem_mesh_space_preparation_request_v1;

typedef struct {
    uint32_t abi_version;
    uint32_t struct_size;
    uint32_t mesh_dimension;
    uint32_t fe_family;
    uint32_t fe_order;
    uint32_t mesh_matches_canonical_input;
    uint64_t node_count;
    uint64_t cell_count;
    uint64_t boundary_element_count;
    uint64_t local_dof_count;
    uint64_t true_dof_count;
    uint64_t quality_sample_count;
    uint64_t invalid_cell_count;
    double min_jacobian_determinant;
    double max_jacobian_determinant;
    char topology_fingerprint[FULLMAG_FEM_MESH_SPACE_PREPARATION_FINGERPRINT_CAPACITY];
    char marker_map_fingerprint[FULLMAG_FEM_MESH_SPACE_PREPARATION_FINGERPRINT_CAPACITY];
    char quality_fingerprint[FULLMAG_FEM_MESH_SPACE_PREPARATION_FINGERPRINT_CAPACITY];
    char space_fingerprint[FULLMAG_FEM_MESH_SPACE_PREPARATION_FINGERPRINT_CAPACITY];
} fullmag_fem_mesh_space_preparation_evidence_v1;

#define FULLMAG_FEM_MESH_ABI_LAYOUT_VERSION 2u
#define FULLMAG_FEM_MESH_ABI_FIELD_COUNT 34u
#define FULLMAG_FEM_MESH_ABI_FINGERPRINT_CAPACITY 96u
#define FULLMAG_FEM_MESH_ABI_RECORD_VERSION 1u
#define FULLMAG_FEM_MESH_ABI_RECORD_MAGIC_CAPACITY 40u
#define FULLMAG_FEM_MESH_ABI_RECORD_MAGIC "FULLMAG_FEM_MESH_ABI_RECORD_V1"
#define FULLMAG_FEM_MESH_ABI_RECORD_ENDIAN_TAG 0x01020304u

typedef struct {
    uint32_t abi_version;
    uint32_t struct_size;
    uint32_t mesh_desc_abi_version;
    uint32_t mesh_desc_struct_size;
    uint32_t field_count;
    uint32_t reserved;
    uint64_t field_offsets[FULLMAG_FEM_MESH_ABI_FIELD_COUNT];
    char layout_fingerprint[FULLMAG_FEM_MESH_ABI_FINGERPRINT_CAPACITY];
} fullmag_fem_mesh_abi_layout;

typedef struct {
    char magic[FULLMAG_FEM_MESH_ABI_RECORD_MAGIC_CAPACITY];
    uint32_t record_version;
    uint32_t record_size;
    uint32_t endian_tag;
    uint32_t reserved;
    fullmag_fem_mesh_abi_layout layout;
} fullmag_fem_mesh_abi_record;

extern FULLMAG_FEM_API const fullmag_fem_mesh_abi_record fullmag_fem_mesh_abi_record_v1;

typedef struct {
    double saturation_magnetisation;
    double exchange_stiffness;
    double damping;
    double gyromagnetic_ratio;
} fullmag_fem_material_desc;

typedef struct {
    fullmag_fem_linear_solver solver;
    fullmag_fem_preconditioner preconditioner;
    double relative_tolerance;
    int has_absolute_tolerance;
    double absolute_tolerance;
    uint32_t max_iterations;
    uint32_t print_level;
} fullmag_fem_solver_config;

typedef struct {
    int has_demag_interval_s;
    double demag_interval_s;
} fullmag_fem_field_refresh_policy;

typedef struct {
    int has_torque_tolerance_apm;
    double torque_tolerance_apm;
    int has_energy_tolerance_j;
    double energy_tolerance_j;
    int has_max_steps;
    uint64_t max_steps;
    int has_max_pseudotime_s;
    double max_pseudotime_s;
    int has_max_physical_time_s;
    double max_physical_time_s;
} fullmag_fem_relax_stop;

typedef struct {
    int has_reason;
    fullmag_fem_stage_stop_reason reason;
    int has_metric_name;
    char metric_name[64];
    double metric_value;
    double threshold;
    uint32_t relaxation_controller_policy_version;
    uint32_t torque_confirmation_samples_required;
    uint32_t torque_confirmation_samples_current;
    uint64_t energy_rejected_attempts;
    uint64_t controller_tightening_count;
    int controller_at_floor;
    double energy_increase_relative_tolerance;
    double energy_increase_absolute_tolerance_j;
    double controller_tightening_factor;
    double max_error_floor;
} fullmag_fem_stage_completion;

typedef struct {
    fullmag_fem_mesh_desc mesh;
    fullmag_fem_material_desc material;
    uint32_t fe_order;
    double hmax;
    fullmag_fem_precision precision;
    fullmag_fem_integrator integrator;
    int enable_exchange;
    int enable_demag;
    int has_external_field;
    double external_field_am[3];
    fullmag_fem_solver_config demag_solver;
    double air_box_factor;
    fullmag_fem_demag_realization demag_realization;
    int poisson_boundary_marker;
    int robin_beta_mode;        /* 0=off(Dirichlet), 1=legacy(c=1), 2=dipole(c=2), 3=user */
    double robin_beta_factor;   /* user c in β = c/R* */
    const double *initial_magnetization_xyz;
    uint64_t initial_magnetization_len;
    double dt_seconds;
    const fullmag_fem_adaptive_config *adaptive_config;
    fullmag_fem_field_refresh_policy field_refresh;
    fullmag_fem_relax_stop relax_stop;
    int has_uniaxial_anisotropy;
    double uniaxial_anisotropy_constant;
    double uniaxial_anisotropy_k2;
    double anisotropy_axis[3];
    int has_interfacial_dmi;
    double dmi_constant;
    double dmi_interface_normal[3]; /* FND-009: interface normal for iDMI, default {0,0,1} */
    int has_bulk_dmi;
    double bulk_dmi_constant;
    int has_cubic_anisotropy;
    double cubic_kc1;
    double cubic_kc2;
    double cubic_kc3;
    double cubic_axis1[3];
    double cubic_axis2[3];
    /* Per-node spatially varying fields (NULL + 0 = uniform, use scalar). */
    const double *ms_field;           uint64_t ms_field_len;
    const double *a_field;            uint64_t a_field_len;
    const double *alpha_field;        uint64_t alpha_field_len;
    const double *ku_field;           uint64_t ku_field_len;
    const double *ku2_field;          uint64_t ku2_field_len;
    const double *anisotropy_axis_x_field; uint64_t anisotropy_axis_x_field_len;
    const double *anisotropy_axis_y_field; uint64_t anisotropy_axis_y_field_len;
    const double *anisotropy_axis_z_field; uint64_t anisotropy_axis_z_field_len;
    const double *dind_field;         uint64_t dind_field_len;
    const double *dbulk_field;        uint64_t dbulk_field_len;
    const double *kc1_field;          uint64_t kc1_field_len;
    const double *kc2_field;          uint64_t kc2_field_len;
    const double *kc3_field;          uint64_t kc3_field_len;

    /* Per-element material coefficients for discontinuous conformal domains.
       NULL + 0 = use per-node field/scalar fallback. When present, length must
       equal mesh.cell_types_len. These fields preserve one shared H1 magnetization
       space while allowing discontinuous A/Ms coefficients across conformal
       internal domain boundaries. */
    const double *ms_element_field;    uint64_t ms_element_field_len;
    const double *a_element_field;     uint64_t a_element_field_len;

    /* Spin-transfer torque */
    int                        has_zhang_li_stt;
    int                        has_slonczewski_stt;
    double                     stt_current_density_am2[3];
    double                     stt_degree;
    double                     stt_beta;
    double                     stt_spin_polarization[3];
    double                     stt_lambda;
    double                     stt_epsilon_prime;
    double                     stt_free_layer_thickness; /* free layer thickness [m]; 0 = geometry-derived */
    double                     stt_current_sign;         /* +1 top, -1 bottom for Slonczewski */
    /* Oersted field from cylindrical conductor */
    int                        has_oersted_cylinder;
    double                     oersted_current;
    double                     oersted_radius;
    double                     oersted_center[3];
    double                     oersted_axis[3];
    const double              *oersted_field_xyz;
    uint64_t                   oersted_field_len;
    uint32_t                   oersted_time_dep_kind;
    double                     oersted_time_dep_freq;
    double                     oersted_time_dep_phase;
    double                     oersted_time_dep_offset;
    double                     oersted_time_dep_t_on;
    double                     oersted_time_dep_t_off;

    /* Thermal noise */
    double                     temperature;            /* Temperature in K (0 = no thermal noise) */

    /* Magnetoelastic coupling (prescribed-strain mode) */
    int                        has_magnetoelastic;
    double                     mel_b1;                 /* First magnetoelastic coupling constant B₁ [Pa] */
    double                     mel_b2;                 /* Second magnetoelastic coupling constant B₂ [Pa] */
    int                        mel_uniform_strain;     /* 1 = uniform (6 doubles), 0 = per-node (6*n_nodes) */
    const double              *mel_strain_voigt;       /* Voigt strain [ε₁₁,ε₂₂,ε₃₃,2ε₂₃,2ε₁₃,2ε₁₂] */
    uint64_t                   mel_strain_len;         /* Length of strain array (6 or 6*n_nodes) */

    /* FEM-029: explicit GPU device index from plan (-1 = env / default) */
    int32_t                    gpu_device_index;
    /* Thermal noise seed (0 = system entropy) */
    uint64_t                   thermal_seed;
    /* FEM-030: explicit MFEM device string (null = env / compiled default) */
    const char                *mfem_device_string;
    /* Strict FEM GPU demag policy. 0 = runner/default policy. */
    int                        gpu_demag_mode;
    /* FND-013: use consistent (full) mass matrix instead of lumped for exchange.
       0 = lumped (default), 1 = consistent (CG solve). */
    int                        use_consistent_mass;
    /* Compute initial effective field during backend creation.
       0 = lazy, 1 = eager (default for interactive/live paths). */
    int                        eager_initial_effective_field;
    /* Explicit LLG mode.
       has_precession_enabled=0 defaults to precessional mode for legacy ABI callers.
       precession_enabled=1 = full Gilbert LLG, 0 = pure damping relaxation. */
    int                        has_precession_enabled;
    int                        precession_enabled;

    /* Time-aware regional field drives. These fields are part of the
       established plan ABI prefix and must remain before later extensions. */
    const fullmag_fem_regional_field_drive_desc *regional_field_drives;
    uint64_t                   regional_field_drive_count;
    double                     stage_start_time_s;

    /* Append-only versioned STT extension. Keep after the established plan prefix. */
    uint32_t                   stt_formula_version;
    uint32_t                   stt_realization_version;
    uint32_t                   stt_operator_version;
    double                     stt_stack_normal[3];
    double                     stt_lande_g;
    const uint8_t             *stt_active_node_mask;
    uint64_t                   stt_active_node_mask_len;
    const uint8_t             *stt_active_element_mask;
    uint64_t                   stt_active_element_mask_len;

    /* Append-only prescribed spin-orbit torque extension. */
    int                        has_prescribed_sot;
    uint32_t                   sot_formula_version;
    double                     sot_current_density_am2;
    double                     sot_xi_dl;
    double                     sot_xi_fl;
    double                     sot_thickness;
    double                     sot_envelope_value;
    double                     sot_sigma[3];
    const uint8_t             *sot_active_node_mask;
    uint64_t                   sot_active_node_mask_len;
    /* Append-only stage-time envelope extension. */
    fullmag_fem_sot_envelope_desc sot_envelope;

    /* Append-only frozen-spins descriptor. The native FEM runtime must either
       consume both arrays as one activation snapshot or fail closed. */
    const uint8_t *frozen_mask;
    uint64_t frozen_mask_len;
    const double *frozen_reference_xyz;
    uint64_t frozen_reference_len;
} fullmag_fem_plan_desc;

/* Versioned plan wrapper for physics extensions that cannot be appended to the
   unversioned legacy descriptor without breaking existing binary clients. */
#define FULLMAG_FEM_PLAN_DESC_V2_ABI_VERSION 2u
typedef struct {
    uint32_t abi_version;
    uint32_t struct_size;
    fullmag_fem_plan_desc base;
    int has_rotated_interfacial_dmi;
    double rotated_interfacial_dmi_constant; /* D_21 = D_32 (J/m^2) */
} fullmag_fem_plan_desc_v2;

/*
 * Native ownership/separation attestation for disconnected mixed-P1 magnetic
 * bodies.  The runner derives node ownership from the realized cell markers;
 * native validation recomputes ownership, magnetic bridge cells, and the
 * exact positive AABB separation recorded by the producer before accepting
 * the mixed operator route.  Air cells may join boundary nodes from multiple
 * bodies because they remain part of the shared Poisson domain.
 */
#define FULLMAG_FEM_MIXED_BODY_CERTIFICATE_V2_ABI_VERSION 2u
#define FULLMAG_FEM_MIXED_BODY_CONTACT_SEPARATED 1u
#define FULLMAG_FEM_MIXED_BODY_CONTACT_TOUCHING_SPLIT_INTERFACE 2u
typedef struct {
    uint32_t abi_version;
    uint32_t struct_size;
    uint64_t body_count;
    const uint32_t *body_markers;
    const uint64_t *body_node_offsets;
    uint64_t body_node_offsets_len;
    const uint32_t *body_node_indices;
    uint64_t body_node_index_count;
    uint64_t pair_count;
    const uint32_t *pair_body_a;
    const uint32_t *pair_body_b;
    /* Exact positive distance between the realized body AABBs, in metres. */
    const double *pair_min_gap_m;
    const uint32_t *pair_contact_state;
} fullmag_fem_mixed_body_certificate_v2;

/* Versioned wrapper for the mixed-body ownership extension.  The v2 prefix is
   retained byte-for-byte so existing v3 clients remain source/binary stable. */
#define FULLMAG_FEM_PLAN_DESC_V3_ABI_VERSION 3u
typedef struct {
    uint32_t abi_version;
    uint32_t struct_size;
    fullmag_fem_plan_desc_v2 base;
    const fullmag_fem_mixed_body_certificate_v2 *mixed_body_certificate_v2;
} fullmag_fem_plan_desc_v3;

/* Full-width canonical Poisson selector. Legacy signed fields/layouts retain
   their meaning; this explicit extension always takes precedence over base. */
#define FULLMAG_FEM_PLAN_DESC_V4_ABI_VERSION 4u
typedef struct {
    uint32_t abi_version;
    uint32_t struct_size;
    fullmag_fem_plan_desc_v3 base;
    uint32_t poisson_boundary_marker;
    uint32_t reserved; /* Must be zero. */
} fullmag_fem_plan_desc_v4;

/* GPU demag linear-solver strategy requested at backend creation time
   (docs/physics/0997). */
typedef enum {
    FULLMAG_FEM_GPU_DEMAG_SOLVER_STRATEGY_AUTO = 0,
    FULLMAG_FEM_GPU_DEMAG_SOLVER_STRATEGY_CG_AMG = 1,
    FULLMAG_FEM_GPU_DEMAG_SOLVER_STRATEGY_CUDSS = 2,
    FULLMAG_FEM_GPU_DEMAG_SOLVER_STRATEGY_CUDSS_FP32 = 3,
} fullmag_fem_gpu_demag_solver_strategy_v1;

/* Explicit fallback reason when AUTO falls back from cuDSS to HYPRE Krylov. */
typedef enum {
    FULLMAG_FEM_GPU_DEMAG_FALLBACK_NONE = 0,
    FULLMAG_FEM_GPU_DEMAG_FALLBACK_CUDSS_UNAVAILABLE = 1,
    FULLMAG_FEM_GPU_DEMAG_FALLBACK_CUDSS_FACTOR_EXCEEDS_VRAM_BUDGET = 2,
    FULLMAG_FEM_GPU_DEMAG_FALLBACK_CUDSS_MEMORY_ESTIMATE_UNAVAILABLE = 3,
} fullmag_fem_gpu_demag_fallback_reason_v1;

/* Versioned plan wrapper delivering gpu_demag_solver_strategy BEFORE
   gpu_demag_poisson_initialize runs during backend creation. */
#define FULLMAG_FEM_PLAN_DESC_V5_ABI_VERSION 5u
typedef struct fullmag_fem_plan_desc_v5 {
    uint32_t abi_version;               /* FULLMAG_FEM_PLAN_DESC_V5_ABI_VERSION */
    uint32_t struct_size;               /* sizeof(fullmag_fem_plan_desc_v5) */
    uint32_t gpu_demag_solver_strategy; /* fullmag_fem_gpu_demag_solver_strategy_v1 */
    uint32_t reserved;                  /* Must be zero. */
    fullmag_fem_plan_desc_v4 base;
} fullmag_fem_plan_desc_v5;

/* Versioned extension for curvilinear van der Waals anisotropic exchange
   (A_par / A_perp + local normal), zero-Ms paramagnetic subdomain masking,
   and singularity-free Brillouin-Landau LLB thermodynamics (docs/physics/1070).
   Exact LP64 size = 200 bytes, alignment = 8 bytes, zero implicit padding. */
#define FULLMAG_FEM_VDW_THERMO_LLB_EXT_V1_ABI_VERSION 1u
typedef struct fullmag_fem_vdw_thermo_llb_ext_v1 {
    uint32_t abi_version;                  /* FULLMAG_FEM_VDW_THERMO_LLB_EXT_V1_ABI_VERSION */
    uint32_t struct_size;                  /* sizeof(fullmag_fem_vdw_thermo_llb_ext_v1) == 200 */
    int32_t has_exchange_stiffness_perp;   /* 0 or 1 */
    int32_t has_exchange_normal;           /* 0 or 1 */
    double exchange_stiffness_perp;        /* A_perp [J/m] (>= 0) */
    double exchange_normal[3];             /* uniform unit normal n_hat */
    const double *a_perp_field;            /* optional per-node A_perp(r) [J/m] */
    uint64_t a_perp_field_len;
    const double *exchange_normal_x_field; /* optional per-node n_x(r) */
    uint64_t exchange_normal_x_field_len;
    const double *exchange_normal_y_field; /* optional per-node n_y(r) */
    uint64_t exchange_normal_y_field_len;
    const double *exchange_normal_z_field; /* optional per-node n_z(r) */
    uint64_t exchange_normal_z_field_len;
    int32_t allow_zero_ms;                 /* 0 or 1: allow Ms_i >= 0 paramagnetic masking */
    int32_t enable_llb;                    /* 0 or 1: Brillouin-Landau LLB in R^3 (FP64 only) */
    double llb_temperature_k;              /* bath temperature T [K] (>= 0) */
    double llb_spin_s;                     /* atomic spin quantum number S > 0 */
    double llb_lambda_damp;                /* microscopic bath coupling lambda > 0 */
    double llb_mu_at_j_per_t;              /* atomic magnetic moment mu_at [J/T] > 0 */
    double llb_curie_temperature_k;        /* uniform Curie temperature Tc [K] > 0 */
    double llb_m_reg;                      /* regularization epsilon_m (0 => default 1e-12) */
    int32_t llb_enable_thermal_noise;      /* 0 or 1: Evans FDT transverse + longitudinal noise */
    uint32_t reserved0;                    /* Must be zero. */
    uint64_t llb_thermal_seed;             /* deterministic PRNG seed for LLB thermal noise */
    const double *tc_field;                /* optional per-node Curie temperature Tc(r) [K] */
    uint64_t tc_field_len;
} fullmag_fem_vdw_thermo_llb_ext_v1;

/* Versioned plan wrapper delivering vdw_thermo_llb_ext BEFORE backend
   material validation, exchange operator assembly, and GPU bootstrap.
   Exact LP64 size = 1736 bytes, alignment = 8 bytes. */
#define FULLMAG_FEM_PLAN_DESC_V6_ABI_VERSION 6u
typedef struct fullmag_fem_plan_desc_v6 {
    uint32_t abi_version;                                       /* FULLMAG_FEM_PLAN_DESC_V6_ABI_VERSION */
    uint32_t struct_size;                                       /* sizeof(fullmag_fem_plan_desc_v6) == 1736 */
    const fullmag_fem_vdw_thermo_llb_ext_v1 *vdw_thermo_llb_ext;/* nullable => defaults */
    fullmag_fem_plan_desc_v5 base;
} fullmag_fem_plan_desc_v6;

/*
 * Standalone M1 steady charge/spin transport ABI.
 *
 * This is intentionally separate from fullmag_fem_plan_desc and Context: the
 * transport workflow owns its MFEM spaces, operators, fields and diagnostics.
 * Future revisions append fields after the v1 tails and bump abi_version.
 */
#define FULLMAG_FEM_STEADY_TRANSPORT_ABI_VERSION 1u

typedef enum {
    FULLMAG_FEM_STEADY_TRANSPORT_CPU_DOUBLE = 1,
    FULLMAG_FEM_STEADY_TRANSPORT_GPU_DOUBLE = 2,
} fullmag_fem_steady_transport_execution_lane;

typedef enum {
    FULLMAG_FEM_STEADY_TRANSPORT_TRANSPARENT_CONFORMING_H1 = 1,
    FULLMAG_FEM_STEADY_TRANSPORT_MIXING_BROKEN_H1 = 2,
} fullmag_fem_steady_transport_interface_model;

typedef enum {
    FULLMAG_FEM_STEADY_TRANSPORT_BOUNDARY_REFERENCE = 1,
    FULLMAG_FEM_STEADY_TRANSPORT_ZERO_MEAN_POTENTIAL = 2,
} fullmag_fem_steady_transport_charge_gauge;

typedef struct {
    uint32_t abi_version;
    uint32_t reserved_flags;
    uint64_t struct_size;
    fullmag_fem_steady_transport_execution_lane execution_lane;
    fullmag_fem_steady_transport_interface_model interface_model;
    fullmag_fem_steady_transport_charge_gauge charge_gauge;
    const char *constitutive_version;
    const char *operator_version;
    const char *physical_residual_version;
    fullmag_fem_mesh_desc mesh;
    const double *charge_conductivity_spm_per_element;
    uint64_t charge_conductivity_spm_per_element_len;
    const double *magnetization_xyz;
    uint64_t magnetization_xyz_len;
    double sigma_s_spm;
    double polarization_p;
    double theta_sh;
    double lambda_sf_m;
    int has_lambda_j;
    double lambda_j_m;
    int has_lambda_phi;
    double lambda_phi_m;
    double gamma_e_per_ts;
    double saturation_magnetization_apm;
    double relative_tolerance;
    double absolute_tolerance;
    uint32_t maximum_iterations;
    const uint32_t *charge_dirichlet_boundary_attributes;
    const double *charge_dirichlet_values_v;
    uint64_t charge_dirichlet_count;
    const uint32_t *spin_dirichlet_boundary_attributes;
    const double *spin_dirichlet_values_v;
    uint64_t spin_dirichlet_count;
} fullmag_fem_steady_transport_request_v1;

/*
 * Bounded reciprocal M2 reference lane.  The v1 M1 request above is kept
 * byte-for-byte stable; this wrapper is a separate symbol and carries the
 * same mesh/BC/result contract plus the symmetric charge conductivities and
 * anomalous-Hall coefficient required by the Onsager block.
 */
#define FULLMAG_FEM_STEADY_TRANSPORT_M2_ABI_VERSION 1u
typedef struct {
    fullmag_fem_steady_transport_request_v1 base;
    double sigma_parallel_spm;
    double sigma_perpendicular_spm;
    double sigma_ahe_spm;
} fullmag_fem_steady_transport_m2_request_v1;

/*
 * Append-only solved-current extension for the conservative FEM Oersted
 * source.  The legacy M1/M2 request/result structs above are intentionally
 * not extended: their nodal H1/P1 current remains a visualization/reference
 * projection and can never be reinterpreted as an RT0/H(div) field.
 */
#define FULLMAG_FEM_STEADY_TRANSPORT_RT0_ABI_VERSION 1u
#define FULLMAG_FEM_STEADY_TRANSPORT_RT0_ABI_LAYOUT_FINGERPRINT \
    "fullmag:fem-steady-transport-rt0:abi:v1:closure-identity-records"
#define FULLMAG_FEM_STEADY_TRANSPORT_RT0_STRING_CAPACITY 96u
#define FULLMAG_FEM_STEADY_TRANSPORT_RT0_DIGEST_CAPACITY 65u

typedef enum {
    FULLMAG_FEM_STEADY_TRANSPORT_RT0_CLOSURE_CLOSED_GEOMETRY = 1,
    FULLMAG_FEM_STEADY_TRANSPORT_RT0_CLOSURE_EXTERNAL_LEAD = 2,
} fullmag_fem_steady_transport_rt0_closure_kind;

typedef enum {
    FULLMAG_FEM_STEADY_TRANSPORT_RT0_BOUNDARY_INSULATING_OUTER = 1,
    FULLMAG_FEM_STEADY_TRANSPORT_RT0_BOUNDARY_SOURCE_CUT = 2,
    FULLMAG_FEM_STEADY_TRANSPORT_RT0_BOUNDARY_CLOSURE_INTERFACE = 3,
} fullmag_fem_steady_transport_rt0_boundary_role;

typedef struct {
    uint64_t minus_face_vertex_ids[3];
    uint64_t plus_face_vertex_ids[3];
} fullmag_fem_steady_transport_rt0_source_cut_face_pair_v1;

typedef struct {
    const char *id;
    double translation_m[3];
    double potential_drop_v;
    const fullmag_fem_steady_transport_rt0_source_cut_face_pair_v1 *face_pairs;
    uint64_t face_pair_count;
} fullmag_fem_steady_transport_rt0_source_cut_v1;

typedef struct {
    uint64_t face_vertex_ids[3];
    uint32_t role;
    const char *circuit_id;
} fullmag_fem_steady_transport_rt0_boundary_face_v1;

typedef struct {
    const char *version;
    const uint64_t *local_to_stable_vertex_ids;
    uint64_t local_to_stable_vertex_ids_len;
} fullmag_fem_steady_transport_rt0_stable_vertex_identities_v1;

typedef struct {
    const char *source_module_id;
    const char *source_state_revision;
    const char *source_field_digest;
    const char *conductivity_digest;
    const char *mesh_revision;
    const char *topology_revision;
    const char *geometry_digest;
    const char *envelope_revision;
    const char *envelope_digest;
    double evaluated_envelope_multiplier;
    double evaluation_time_s;
    uint64_t stage_identity;
} fullmag_fem_steady_transport_rt0_identity_v1;

typedef struct {
    const char *operator_version;
    const char *revision;
    const char *digest;
    const fullmag_fem_steady_transport_rt0_source_cut_v1 *source_cuts;
    uint64_t source_cut_count;
} fullmag_fem_steady_transport_rt0_closed_geometry_closure_v1;

typedef struct {
    uint64_t transport_face_vertex_ids[3];
    uint64_t lead_face_vertex_ids[3];
} fullmag_fem_steady_transport_rt0_interface_pair_v1;

typedef struct {
    const char *operator_version;
    const char *revision;
    const char *digest;
    const char *drive_id;
    double outer_electrode_potential_drop_v;
    fullmag_fem_mesh_desc lead_mesh;
    const double *lead_conductivity_spm_per_element;
    uint64_t lead_conductivity_spm_per_element_len;
    fullmag_fem_steady_transport_rt0_stable_vertex_identities_v1
        lead_stable_vertex_identities;
    const fullmag_fem_steady_transport_rt0_interface_pair_v1 *interface_pairs;
    uint64_t interface_pair_count;
    const uint64_t *minus_outer_electrode_face_vertex_ids;
    uint64_t minus_outer_electrode_face_count;
    const uint64_t *plus_outer_electrode_face_vertex_ids;
    uint64_t plus_outer_electrode_face_count;
    const char *lead_conductivity_digest;
} fullmag_fem_steady_transport_rt0_external_lead_closure_v1;

typedef struct {
    uint32_t abi_version;
    uint32_t reserved_flags;
    uint64_t struct_size;
    fullmag_fem_steady_transport_request_v1 base;
    uint32_t closure_kind;
    uint32_t reserved_closure;
    fullmag_fem_steady_transport_rt0_identity_v1 identity;
    fullmag_fem_steady_transport_rt0_identity_v1 pins;
    fullmag_fem_steady_transport_rt0_stable_vertex_identities_v1
        stable_vertex_identities;
    const fullmag_fem_steady_transport_rt0_boundary_face_v1 *boundary_faces;
    uint64_t boundary_face_count;
    const fullmag_fem_steady_transport_rt0_closed_geometry_closure_v1
        *closed_geometry;
    const fullmag_fem_steady_transport_rt0_external_lead_closure_v1
        *external_lead;
    double algebraic_relative_tolerance;
    double physical_relative_gate;
    double physical_absolute_gate_a;
    int reference_mpi_gather_broadcast;
} fullmag_fem_steady_transport_rt0_request_v1;

typedef struct {
    uint64_t face_vertex_ids[3];
    double flux_a;
} fullmag_fem_steady_transport_rt0_face_flux_record_v1;

typedef struct {
    uint32_t abi_version;
    uint32_t reserved_flags;
    uint64_t struct_size;
    double *rt0_dof_values;
    uint64_t rt0_dof_values_capacity;
    uint64_t rt0_dof_values_len;
    fullmag_fem_steady_transport_rt0_face_flux_record_v1 *canonical_face_records;
    uint64_t canonical_face_records_capacity;
    uint64_t canonical_face_records_len;
    int converged;
    double max_element_divergence_a;
    double max_internal_face_jump_a;
    double net_outer_flux_a;
    double electrode_balance_relative;
    double max_closure_interface_mismatch_a;
    double scaled_kkt_residual;
    double correction_norm_mw;
    char operator_version[FULLMAG_FEM_STEADY_TRANSPORT_RT0_STRING_CAPACITY];
    char fe_space[32];
    char flux_unit[16];
    char canonical_face_digest[FULLMAG_FEM_STEADY_TRANSPORT_RT0_DIGEST_CAPACITY];
    char balance_certificate_digest[FULLMAG_FEM_STEADY_TRANSPORT_RT0_DIGEST_CAPACITY];
    char view_identity_digest[FULLMAG_FEM_STEADY_TRANSPORT_RT0_DIGEST_CAPACITY];
    char error_message[256];
    char diagnostics_json[1024];
} fullmag_fem_steady_transport_rt0_result_v1;

/* Optional charge payload from the SAME solve as the RT0 result. New entry
 * points below preserve every existing request/result layout. Vertex order
 * belongs to the RT0 mesh, including volumetric leads; V is in volts, xyz in
 * metres. On any error all published lengths and the source digest are reset.
 * This payload does not certify prescribed integral port currents. */
#define FULLMAG_FEM_STEADY_TRANSPORT_RT0_CHARGE_SNAPSHOT_ABI_VERSION 1u
typedef struct {
    uint32_t abi_version;
    uint32_t reserved_flags;
    uint64_t struct_size;
    double *electric_potential_v;
    uint64_t electric_potential_v_capacity;
    uint64_t electric_potential_v_len;
    uint64_t *stable_vertex_ids;
    uint64_t stable_vertex_ids_capacity;
    uint64_t stable_vertex_ids_len;
    double *vertex_xyz_m;
    uint64_t vertex_xyz_m_capacity;
    uint64_t vertex_xyz_m_len;
    char stable_vertex_id_version[FULLMAG_FEM_STEADY_TRANSPORT_RT0_STRING_CAPACITY];
    char source_view_identity_digest[FULLMAG_FEM_STEADY_TRANSPORT_RT0_DIGEST_CAPACITY];
    char error_message[256];
} fullmag_fem_steady_transport_rt0_charge_snapshot_result_v1;

/* Independently versioned closed-loop V/RT0 source output. No v1 layout changes.
 * J is cell-local, evaluated on the live accepted RT0 used by Oersted.
 * Source current is signed outward through the authored minus seam.
 * These raw outputs do not attest physical basis/LLG qualification. */
#define FULLMAG_FEM_CLOSED_LOOP_SOURCE_SNAPSHOT_ABI_VERSION 2u
#define FULLMAG_FEM_CLOSED_LOOP_SOURCE_SNAPSHOT_MAX_CELLS 1048576u
typedef struct {
    uint64_t minus_vertex_id, plus_vertex_id;
    double minus_reaction_a, plus_reaction_a;
} fullmag_fem_paired_charge_weak_reaction_v2;
typedef struct {
    uint64_t source_element_index;
    uint64_t vertex_ids[4];
    double vertex_xyz_m[12];
    double center_xyz_m[3];
    double vertex_current_xyz_apm2[12];
    double center_current_xyz_apm2[3];
} fullmag_fem_closed_loop_current_cell_v2;
typedef struct {
    uint32_t abi_version;
    uint32_t reserved_flags;
    uint64_t struct_size;
    fullmag_fem_closed_loop_current_cell_v2 *cells;
    uint64_t cells_capacity;
    uint64_t cells_len;
    double source_current_a;
    double source_absolute_flux_a;
    double charge_relative_residual;
    double potential_jump_v;
    double gauge_mean_v;
    double max_paired_weak_flux_mismatch_a;
    char source_view_identity_digest[65];
    char periodic_operator_version[96];
    char closure_operator_version[96];
    char error_message[256];
    fullmag_fem_paired_charge_weak_reaction_v2 *paired_weak_reactions;
    uint64_t paired_weak_reactions_capacity;
    uint64_t paired_weak_reactions_len;
    char weak_reaction_ledger_version[96];
} fullmag_fem_closed_loop_source_snapshot_result_v2;

/* Direct OE-F1 evaluation on the exact immutable RT0 view produced by the
 * closure-aware transport extension.  This is a new symbol; the RT0 result
 * above remains byte-for-byte stable. */
#define FULLMAG_FEM_STEADY_TRANSPORT_RT0_OERSTED_ABI_VERSION 1u
typedef struct {
    uint32_t abi_version;
    uint32_t reserved_flags;
    uint64_t struct_size;
    fullmag_fem_steady_transport_rt0_request_v1 rt0;
    const double *target_points_xyz;
    uint64_t target_points_xyz_len;
    int32_t base_quadrature_order;
    int32_t maximum_subdivision_depth;
    double absolute_tolerance_apm;
    double relative_tolerance;
    uint64_t maximum_source_target_pairs;
} fullmag_fem_steady_transport_rt0_oersted_request_v1;

typedef struct {
    uint32_t abi_version;
    uint32_t reserved_flags;
    uint64_t struct_size;
    fullmag_fem_steady_transport_rt0_result_v1 rt0;
    double *h_xyz_apm;
    uint64_t h_xyz_apm_capacity;
    uint64_t h_xyz_apm_len;
    uint64_t source_target_pairs;
    uint64_t refined_pairs;
    uint64_t unconverged_pair_count;
    double maximum_pair_error_apm;
    char operator_version[FULLMAG_FEM_STEADY_TRANSPORT_RT0_STRING_CAPACITY];
    char source_view_identity_digest[FULLMAG_FEM_STEADY_TRANSPORT_RT0_DIGEST_CAPACITY];
    char error_message[256];
    char diagnostics_json[1024];
} fullmag_fem_steady_transport_rt0_oersted_result_v1;

/* Append-only companion to OE-F1. Caller-owned, disjoint writable records
 * retain the exact input xyz, raw H and final target ledger from the SAME
 * solve. Existing OE-F1 layouts and their 1024-byte summary are unchanged.
 * On failure sufficiently sized non-null outputs have zero published lengths;
 * undersized headers are not written and no output may be consumed on error.
 * Record bytes beyond a zero published length are not results.
 * This evidence is not a rigorous error bound or a per-ampere certificate. */
#define FULLMAG_FEM_DIRECT_OERSTED_SNAPSHOT_ABI_VERSION 1u
#define FULLMAG_FEM_DIRECT_OERSTED_SNAPSHOT_MAX_TARGETS 1000000u
typedef struct {
    double target_xyz_m[3];
    double h_xyz_apm[3];
    double estimated_error_apm;
    double tolerance_apm;
    double roundoff_indicator_apm;
    uint64_t final_leaf_count;
    uint64_t kernel_evaluations;
    uint64_t ledger_leaf_visits;
} fullmag_fem_direct_oersted_target_record_v1;

typedef struct {
    uint32_t abi_version;
    uint32_t reserved_flags;
    uint64_t struct_size;
    fullmag_fem_direct_oersted_target_record_v1 *target_records;
    uint64_t target_records_capacity;
    uint64_t target_records_len;
    uint64_t source_target_pairs;
    uint64_t refined_pairs;
    uint64_t unconverged_pair_count;
    double maximum_pair_error_apm;
    uint64_t kernel_evaluations;
    uint64_t ledger_leaf_visits;
    int32_t base_quadrature_order;
    int32_t maximum_subdivision_depth;
    double absolute_tolerance_apm;
    double relative_tolerance;
    double relative_scale_floor_apm;
    uint64_t maximum_source_target_pairs;
    uint64_t maximum_final_leaves_per_target;
    uint64_t maximum_kernel_evaluations;
    uint64_t maximum_ledger_leaf_visits;
    char schema_version[FULLMAG_FEM_STEADY_TRANSPORT_RT0_STRING_CAPACITY];
    char operator_version[FULLMAG_FEM_STEADY_TRANSPORT_RT0_STRING_CAPACITY];
    char quadrature_scope[32];
    char estimated_error_policy[FULLMAG_FEM_STEADY_TRANSPORT_RT0_STRING_CAPACITY];
    char roundoff_indicator_policy[FULLMAG_FEM_STEADY_TRANSPORT_RT0_STRING_CAPACITY];
    char source_view_identity_digest[FULLMAG_FEM_STEADY_TRANSPORT_RT0_DIGEST_CAPACITY];
    char error_message[256];
} fullmag_fem_direct_oersted_snapshot_result_v1;

/* Mixed H(curl) x H1 OE-F2 evaluation on the exact immutable RT0 view.  This
 * is an append-only wrapper: the nested RT0 request/result and all legacy
 * transport layouts remain byte-for-byte stable. */
#define FULLMAG_FEM_STEADY_TRANSPORT_RT0_OERSTED_VECTOR_POTENTIAL_ABI_VERSION 1u
typedef struct {
    uint32_t abi_version;
    uint32_t reserved_flags;
    uint64_t struct_size;
    fullmag_fem_steady_transport_rt0_request_v1 rt0;
    double mu0_si;
    double relative_tolerance;
    int32_t maximum_nd_dofs;
    int32_t maximum_h1_dofs;
    const char *boundary_gauge_variant;
} fullmag_fem_steady_transport_rt0_oersted_vector_potential_request_v1;

typedef struct {
    uint32_t abi_version;
    uint32_t reserved_flags;
    uint64_t struct_size;
    fullmag_fem_steady_transport_rt0_result_v1 rt0;
    double *a_dofs_t_m;
    uint64_t a_dofs_t_m_capacity;
    uint64_t a_dofs_t_m_len;
    double *gauge_dofs_apm;
    uint64_t gauge_dofs_apm_capacity;
    uint64_t gauge_dofs_apm_len;
    double *compatible_b_dofs_t;
    uint64_t compatible_b_dofs_t_capacity;
    uint64_t compatible_b_dofs_t_len;
    double *compatible_h_dofs_apm;
    uint64_t compatible_h_dofs_apm_capacity;
    uint64_t compatible_h_dofs_apm_len;
    int converged;
    int32_t harmonic_count;
    int32_t essential_nd_dof_count;
    int32_t essential_h1_dof_count;
    double first_block_residual;
    double constraint_residual;
    double weak_ampere_residual;
    double compatible_divergence_residual;
    double source_pairing_norm;
    char operator_version[FULLMAG_FEM_STEADY_TRANSPORT_RT0_STRING_CAPACITY];
    char source_view_identity_digest[FULLMAG_FEM_STEADY_TRANSPORT_RT0_DIGEST_CAPACITY];
    char boundary_gauge_variant[64];
    char error_message[256];
    char diagnostics_json[1024];
    /* AoS-3 continuous H1 projection for the nodal LLG field. */
    double *nodal_h_xyz_apm;
    uint64_t nodal_h_xyz_apm_capacity;
    uint64_t nodal_h_xyz_apm_len;
} fullmag_fem_steady_transport_rt0_oersted_vector_potential_result_v1;

typedef struct {
    uint32_t abi_version;
    uint32_t reserved_flags;
    uint64_t struct_size;
    double *electric_potential_v;
    uint64_t electric_potential_v_len;
    /*
     * This is an H1/P1 nodal visualization/reference projection. It is not a conservative RT0/H(div) current view and must not be consumed by a
     * production solved-current Oersted operator. The immutable
     * ConservativeCurrentView requires a separate closure-aware ABI.
     */
    double *charge_current_density_xyz_apm2;
    uint64_t charge_current_density_xyz_apm2_len;
    double *spin_potential_xyz_v;
    uint64_t spin_potential_xyz_v_len;
    double *spin_current_tensor_row_major_qia_apm2;
    uint64_t spin_current_tensor_row_major_qia_apm2_len;
    double *torque_xyz_per_s;
    uint64_t torque_xyz_len;
    int charge_converged;
    uint32_t charge_iterations;
    double charge_relative_residual;
    double net_boundary_current_a;
    double current_density_volume_average_apm2[3];
    int spin_converged;
    uint32_t spin_iterations;
    double spin_relative_residual;
    double boundary_spin_flux_a[3];
    double reaction_integral_a[3];
    double angular_momentum_balance_apm2[3];
    double torque_volume_average_per_s[3];
    double torque_l2_per_s;
    char error_message[256];
    char diagnostics_json[1024];
} fullmag_fem_steady_transport_result_v1;

/*
 * Standalone Ohmic charge-only FEM solve.  This is an append-only ABI and
 * does not reinterpret or extend the charge/spin transport v1 layouts.
 * The implementation reuses the existing conforming H1/P1 charge operator,
 * but never evaluates the spin equation.
 */
#define FULLMAG_FEM_CHARGE_TRANSPORT_ABI_VERSION 1u
#define FULLMAG_FEM_CHARGE_TRANSPORT_CONSTITUTIVE_VERSION \
    "transport_constitutive.one_way.fullmag.v1"
#define FULLMAG_FEM_CHARGE_TRANSPORT_OPERATOR_VERSION \
    "fem_charge_conforming_h1_p1.transparent.v1"
#define FULLMAG_FEM_CHARGE_TRANSPORT_PHYSICAL_RESIDUAL_VERSION \
    "charge_balance_integrated_l2.v1"

typedef struct {
    uint32_t abi_version;
    uint32_t reserved_flags;
    uint64_t struct_size;
    fullmag_fem_steady_transport_execution_lane execution_lane;
    fullmag_fem_steady_transport_charge_gauge charge_gauge;
    const char *constitutive_version;
    const char *operator_version;
    const char *physical_residual_version;
    fullmag_fem_mesh_desc mesh;
    const double *charge_conductivity_spm_per_element;
    uint64_t charge_conductivity_spm_per_element_len;
    double relative_tolerance;
    double absolute_tolerance;
    uint32_t maximum_iterations;
    const uint32_t *dirichlet_boundary_attributes;
    const double *dirichlet_boundary_values_v;
    uint64_t dirichlet_boundary_count;
} fullmag_fem_charge_transport_request_v1;

typedef struct {
    uint32_t abi_version;
    uint32_t reserved_flags;
    uint64_t struct_size;
    double *electric_potential_v;
    uint64_t electric_potential_v_capacity;
    uint64_t electric_potential_v_len;
    double *charge_current_density_xyz_apm2;
    uint64_t charge_current_density_xyz_apm2_capacity;
    uint64_t charge_current_density_xyz_apm2_len;
    int charge_converged;
    uint32_t charge_iterations;
    double charge_relative_residual;
    double net_boundary_current_a;
    double current_density_volume_average_apm2[3];
    char error_message[256];
    char diagnostics_json[1024];
} fullmag_fem_charge_transport_result_v1;

/* Append-only charge result extension. The v1 prefix remains byte-for-byte
 * stable; one current integral is returned for each requested Dirichlet
 * boundary attribute in request order. */
typedef struct {
    fullmag_fem_charge_transport_result_v1 base;
    double *dirichlet_boundary_currents_a;
    uint64_t dirichlet_boundary_currents_a_capacity;
    uint64_t dirichlet_boundary_currents_a_len;
} fullmag_fem_charge_transport_result_v2;

/* Prescribed signed outward terminal currents. V1/V2 fixed-potential calls
 * retain their original layouts and semantics. The embedded V1 request has
 * no Dirichlet attributes; terminal faces and currents are specified here.
 * Offsets delimit nonempty per-terminal groups in boundary_attributes.
 * One gauge terminal index is returned per connected conductor component. */
#define FULLMAG_FEM_CHARGE_TERMINAL_CURRENT_ABI_VERSION 3u
typedef struct {
    uint32_t abi_version;
    uint32_t reserved_flags;
    uint64_t struct_size;
    fullmag_fem_charge_transport_request_v1 base;
    const uint64_t *terminal_attribute_offsets;
    uint64_t terminal_attribute_offsets_len;
    const uint32_t *terminal_boundary_attributes;
    uint64_t terminal_boundary_attributes_len;
    const double *requested_outward_currents_a;
    uint64_t terminal_count;
} fullmag_fem_charge_transport_request_v3;

/* Prepared closed-loop input carries no accepted field identity or output pins. */
#define FULLMAG_FEM_PREPARED_CLOSED_LOOP_ABI_VERSION 2u
#define FULLMAG_FEM_PREPARED_CLOSED_LOOP_CERTIFICATE_MAX_BYTES (UINT64_C(128) << 20)
typedef struct {
    uint32_t abi_version, reserved_flags;
    uint64_t struct_size;
    const char *source_revision, *object_id, *geometry_id, *source_module_id;
    const char *mesh_revision, *topology_revision, *mesh_digest;
    const char *authored_input_digest, *materials_digest;
    const char *envelope_revision, *envelope_digest, *expected_prepared_execution_digest;
    uint64_t stage_identity;
    double evaluation_time_s, evaluated_envelope_multiplier;
} fullmag_fem_prepared_closed_loop_binding_v2;
typedef struct {
    const char *part_id;
    uint32_t material_assignment_index, reserved;
    const uint64_t *element_ordinals;
    uint64_t element_count;
} fullmag_fem_prepared_closed_loop_material_part_v2;
typedef struct {
    uint64_t face_vertex_ids[3], part_cell_ordinal, bridge_cell_ordinal;
} fullmag_fem_prepared_closed_loop_observation_face_v2;
typedef struct {
    const char *id, *part_id, *selector, *normal_convention;
    const fullmag_fem_prepared_closed_loop_observation_face_v2 *faces;
    uint64_t face_count;
} fullmag_fem_prepared_closed_loop_observation_v2;
typedef struct {
    uint32_t abi_version, reserved_flags;
    uint64_t struct_size;
    fullmag_fem_charge_transport_request_v1 base;
    fullmag_fem_prepared_closed_loop_binding_v2 binding;
    fullmag_fem_steady_transport_rt0_stable_vertex_identities_v1 stable_vertex_identities;
    const fullmag_fem_steady_transport_rt0_boundary_face_v1 *boundary_faces;
    uint64_t boundary_face_count;
    const fullmag_fem_steady_transport_rt0_closed_geometry_closure_v1 *closed_geometry;
    uint64_t material_assignment_count;
    const fullmag_fem_prepared_closed_loop_material_part_v2 *material_parts;
    uint64_t material_part_count;
    const fullmag_fem_prepared_closed_loop_observation_v2 *observations;
    uint64_t observation_count;
    double algebraic_relative_tolerance, physical_relative_gate, physical_absolute_gate_a;
} fullmag_fem_prepared_closed_loop_request_v2;
typedef struct {
    uint32_t abi_version, reserved_flags;
    uint64_t struct_size;
    fullmag_fem_prepared_closed_loop_request_v2 rt0;
    const double *target_points_xyz;
    uint64_t target_points_xyz_len;
    int32_t base_quadrature_order, maximum_subdivision_depth;
    double absolute_tolerance_apm, relative_tolerance;
    uint64_t maximum_source_target_pairs;
} fullmag_fem_prepared_closed_loop_oersted_request_v2;
typedef struct {
    fullmag_fem_closed_loop_source_snapshot_result_v2 source;
    char prepared_execution_digest[65], accepted_charge_field_digest[65], accepted_source_state_digest[65];
    char digest_encoding_version[96], prepared_digest_version[96], accepted_charge_digest_version[96], accepted_source_digest_version[96];
    uint8_t *canonical_balance_certificate_bytes;
    uint64_t canonical_balance_certificate_capacity, canonical_balance_certificate_len;
} fullmag_fem_prepared_closed_loop_source_snapshot_result_v2;
#if defined(__cplusplus) && INTPTR_MAX == INT64_MAX
static_assert(sizeof(fullmag_fem_prepared_closed_loop_binding_v2) == 136, "prepared binding ABI");
static_assert(sizeof(fullmag_fem_prepared_closed_loop_material_part_v2) == 32, "prepared part ABI");
static_assert(sizeof(fullmag_fem_prepared_closed_loop_observation_face_v2) == 40, "prepared observation face ABI");
static_assert(sizeof(fullmag_fem_prepared_closed_loop_observation_v2) == 48, "prepared observation ABI");
static_assert(sizeof(fullmag_fem_prepared_closed_loop_request_v2) == 640, "prepared request ABI");
static_assert(sizeof(fullmag_fem_prepared_closed_loop_oersted_request_v2) == 704, "prepared Oersted ABI");
static_assert(sizeof(fullmag_fem_prepared_closed_loop_source_snapshot_result_v2) == 1336, "prepared source outer ABI");
static_assert(offsetof(fullmag_fem_prepared_closed_loop_source_snapshot_result_v2, canonical_balance_certificate_bytes) == 1312, "prepared certificate pointer ABI");
#endif
FULLMAG_FEM_API int fullmag_fem_solve_prepared_closed_loop_rt0_v2(
    const fullmag_fem_prepared_closed_loop_request_v2 *request,
    fullmag_fem_steady_transport_rt0_result_v1 *result,
    fullmag_fem_steady_transport_rt0_charge_snapshot_result_v1 *charge,
    fullmag_fem_prepared_closed_loop_source_snapshot_result_v2 *source);
FULLMAG_FEM_API int fullmag_fem_solve_prepared_closed_loop_rt0_oersted_v2(
    const fullmag_fem_prepared_closed_loop_oersted_request_v2 *request,
    fullmag_fem_steady_transport_rt0_oersted_result_v1 *result,
    fullmag_fem_steady_transport_rt0_charge_snapshot_result_v1 *charge,
    fullmag_fem_direct_oersted_snapshot_result_v1 *quadrature,
    fullmag_fem_prepared_closed_loop_source_snapshot_result_v2 *source);


/* Additive inspection-only surface RT0 ABI. All numeric limits are caller-owned. */
#define FULLMAG_FEM_SURFACE_RT0_ABI_VERSION 1u
#define FULLMAG_FEM_SURFACE_RT0_WORK_KIND_COUNT 14u
typedef struct {
    uint64_t total[14], per_target[14];
    uint64_t maximum_raw_integer_bits, maximum_reduced_fraction_bits;
    uint64_t maximum_lifetime_peak_rss_bytes, guard_interval_events;
    double maximum_total_seconds, maximum_target_seconds;
} fullmag_fem_surface_rt0_work_limits_v1;
typedef struct {
    double absolute_field_apm, relative_field, cancellation_floor_apm;
    double scalar_relative_80, scalar_relative_120;
    double angle_relative_80, angle_relative_120;
    double binary_scalar_epsilon_factor, binary_roundoff_epsilon_factor;
    double binary_cancellation_limit, highprecision_cancellation_limit;
} fullmag_fem_surface_rt0_tolerances_v1;
typedef struct {
    fullmag_fem_surface_rt0_work_limits_v1 work_limits;
    fullmag_fem_surface_rt0_tolerances_v1 tolerances;
    const char *policy_version;
} fullmag_fem_surface_rt0_options_v1;
typedef struct {
    uint32_t abi_version, reserved_flags;
    uint64_t struct_size;
    fullmag_fem_prepared_closed_loop_request_v2 rt0;
    const double *target_points_xyz;
    uint64_t target_points_xyz_len;
    fullmag_fem_surface_rt0_options_v1 options;
} fullmag_fem_prepared_closed_loop_rt0_surface_request_v1;
typedef struct {
    uint32_t abi_version, reserved_flags;
    uint64_t struct_size;
    fullmag_fem_steady_transport_rt0_result_v1 rt0;
    double *h_xyz_apm;
    uint64_t h_xyz_apm_capacity, h_xyz_apm_len;
    uint8_t *evidence_json;
    uint64_t evidence_json_capacity, evidence_json_len;
    char error_message[256];
} fullmag_fem_prepared_closed_loop_rt0_surface_result_v1;
#if defined(__cplusplus) && INTPTR_MAX == INT64_MAX
static_assert(sizeof(fullmag_fem_surface_rt0_work_limits_v1) == 272, "surface limits ABI");
static_assert(sizeof(fullmag_fem_surface_rt0_tolerances_v1) == 88, "surface tolerances ABI");
static_assert(sizeof(fullmag_fem_surface_rt0_options_v1) == 368, "surface options ABI");
static_assert(sizeof(fullmag_fem_prepared_closed_loop_rt0_surface_request_v1) == 1040, "surface request ABI");
static_assert(sizeof(fullmag_fem_prepared_closed_loop_rt0_surface_result_v1) == 2072, "surface result ABI");
static_assert(offsetof(fullmag_fem_prepared_closed_loop_rt0_surface_result_v1, evidence_json) == 1792, "surface evidence pointer ABI");
#endif
FULLMAG_FEM_API int fullmag_fem_solve_prepared_closed_loop_rt0_surface_v1(
    const fullmag_fem_prepared_closed_loop_rt0_surface_request_v1 *request,
    fullmag_fem_prepared_closed_loop_rt0_surface_result_v1 *result,
    fullmag_fem_steady_transport_rt0_charge_snapshot_result_v1 *charge,
    fullmag_fem_prepared_closed_loop_source_snapshot_result_v2 *source);

/* Optional caller-owned diagnostics, separate from scientific surface evidence.
 * The legacy symbol remains unprofiled. A profile is available after kernel
 * entry even when the native call refuses; no partial H is thereby published.
 * Phase order: source_prepare, exact_geometry, binary64, precision80,
 * precision120, consistency, reduction, serialization, unattributed. */
#define FULLMAG_FEM_SURFACE_RT0_PROFILE_ABI_VERSION 1u
#define FULLMAG_FEM_SURFACE_RT0_PROFILE_PHASE_COUNT 9u
typedef struct {
    uint32_t abi_version, reserved_flags;
    uint64_t struct_size;
    uint64_t available, accounting_issue;
    uint64_t operator_wall_time_ns;
    uint64_t phase_wall_time_ns[9];
} fullmag_fem_surface_rt0_profile_result_v1;
#if defined(__cplusplus) && INTPTR_MAX == INT64_MAX
static_assert(sizeof(fullmag_fem_surface_rt0_profile_result_v1) == 112, "surface profile ABI");
static_assert(offsetof(fullmag_fem_surface_rt0_profile_result_v1, phase_wall_time_ns) == 40, "surface profile phase ABI");
#endif
FULLMAG_FEM_API int fullmag_fem_solve_prepared_closed_loop_rt0_surface_profiled_v1(
    const fullmag_fem_prepared_closed_loop_rt0_surface_request_v1 *request,
    fullmag_fem_prepared_closed_loop_rt0_surface_result_v1 *result,
    fullmag_fem_steady_transport_rt0_charge_snapshot_result_v1 *charge,
    fullmag_fem_prepared_closed_loop_source_snapshot_result_v2 *source,
    fullmag_fem_surface_rt0_profile_result_v1 *profile);


/* Optional thin operation diagnostics. The callback must not block, allocate,
 * access the session store, throw, or retain the transient progress pointer.
 * Completed targets count only fully validated field values, never LLG steps. */
#define FULLMAG_FEM_ANTENNA_OPERATION_PROGRESS_ABI_VERSION 1u
#define FULLMAG_FEM_ANTENNA_PREPARING_SOURCE 0u
#define FULLMAG_FEM_ANTENNA_SOLVING_POTENTIAL 1u
#define FULLMAG_FEM_ANTENNA_RECONSTRUCTING_CURRENT 2u
#define FULLMAG_FEM_ANTENNA_EVALUATING_FIELD 3u
#define FULLMAG_FEM_ANTENNA_VALIDATING_RESULT 4u
#define FULLMAG_FEM_ANTENNA_PUBLISHING_RESULT 5u
typedef struct {
    uint32_t abi_version, reserved_flags;
    uint64_t struct_size;
    uint32_t phase, reserved;
    uint64_t completed_targets, total_targets, source_cells;
    double elapsed_seconds;
} fullmag_fem_antenna_operation_progress_v1;
typedef struct {
    uint32_t abi_version, reserved_flags;
    uint64_t struct_size;
    void (*callback)(void *user_data, const fullmag_fem_antenna_operation_progress_v1 *progress);
    void *user_data;
} fullmag_fem_antenna_operation_observer_v1;
#if defined(__cplusplus) && INTPTR_MAX == INT64_MAX
static_assert(sizeof(fullmag_fem_antenna_operation_progress_v1) == 56, "antenna progress ABI");
static_assert(sizeof(fullmag_fem_antenna_operation_observer_v1) == 32, "antenna observer ABI");
#endif
FULLMAG_FEM_API int fullmag_fem_solve_prepared_closed_loop_rt0_oersted_observed_v1(
    const fullmag_fem_prepared_closed_loop_oersted_request_v2 *request,
    fullmag_fem_steady_transport_rt0_oersted_result_v1 *result,
    fullmag_fem_steady_transport_rt0_charge_snapshot_result_v1 *charge,
    fullmag_fem_direct_oersted_snapshot_result_v1 *quadrature,
    fullmag_fem_prepared_closed_loop_source_snapshot_result_v2 *source,
    const fullmag_fem_antenna_operation_observer_v1 *observer);

FULLMAG_FEM_API int fullmag_fem_solve_prepared_closed_loop_rt0_surface_observed_v1(
    const fullmag_fem_prepared_closed_loop_rt0_surface_request_v1 *request,
    fullmag_fem_prepared_closed_loop_rt0_surface_result_v1 *result,
    fullmag_fem_steady_transport_rt0_charge_snapshot_result_v1 *charge,
    fullmag_fem_prepared_closed_loop_source_snapshot_result_v2 *source,
    fullmag_fem_surface_rt0_profile_result_v1 *profile,
    const fullmag_fem_antenna_operation_observer_v1 *observer);

/* Additive H-only binding for canonically verified retained RT0. Neither these
 * digests nor the private kernel authenticate a saved source. The canonical
 * runtime must validate its owner/Completed/preparation/journal/CAS first.
 * Caller owns all storage through this synchronous call. No charge solve,
 * MFEM view, V/J output, current scaling, or implicit device fallback. */
#define FULLMAG_FEM_FROZEN_RT0_SURFACE_ABI_VERSION 1u
typedef struct {
    double vertices_m[12];
    /* Generic local coefficients in A, with DOF sign applied exactly once.
     * These are NOT physical integrated face currents. */
    double signed_coefficients_a[4];
} fullmag_fem_frozen_rt0_element_v1;
typedef struct {
    uint32_t abi_version, reserved_flags;
    uint64_t struct_size;
    fullmag_fem_steady_transport_execution_lane execution_lane;
    uint32_t reserved;
    const fullmag_fem_frozen_rt0_element_v1 *source;
    uint64_t source_count;
    const double *target_points_xyz;
    uint64_t target_points_xyz_len;
    const char *source_view_identity_digest;
    const char *accepted_source_state_digest;
    fullmag_fem_surface_rt0_options_v1 options;
} fullmag_fem_frozen_rt0_surface_request_v1;
typedef struct {
    uint32_t abi_version, reserved_flags;
    uint64_t struct_size;
    double *h_xyz_apm;
    uint64_t h_xyz_apm_capacity, h_xyz_apm_len;
    uint8_t *evidence_json;
    uint64_t evidence_json_capacity, evidence_json_len;
    char error_message[256];
} fullmag_fem_frozen_rt0_surface_result_v1;
#if defined(__cplusplus) && INTPTR_MAX == INT64_MAX
static_assert(sizeof(fullmag_fem_frozen_rt0_element_v1) == 128, "frozen RT0 element ABI");
static_assert(alignof(fullmag_fem_frozen_rt0_element_v1) == 8, "frozen RT0 element alignment");
static_assert(offsetof(fullmag_fem_frozen_rt0_element_v1, signed_coefficients_a) == 96, "frozen RT0 coefficients ABI");
static_assert(sizeof(fullmag_fem_frozen_rt0_surface_request_v1) == 440, "frozen RT0 request ABI");
static_assert(alignof(fullmag_fem_frozen_rt0_surface_request_v1) == 8, "frozen RT0 request alignment");
static_assert(offsetof(fullmag_fem_frozen_rt0_surface_request_v1, source) == 24, "frozen RT0 source ABI");
static_assert(offsetof(fullmag_fem_frozen_rt0_surface_request_v1, target_points_xyz) == 40, "frozen RT0 targets ABI");
static_assert(offsetof(fullmag_fem_frozen_rt0_surface_request_v1, source_view_identity_digest) == 56, "frozen RT0 digest ABI");
static_assert(offsetof(fullmag_fem_frozen_rt0_surface_request_v1, accepted_source_state_digest) == 64, "frozen RT0 accepted digest ABI");
static_assert(offsetof(fullmag_fem_frozen_rt0_surface_request_v1, options) == 72, "frozen RT0 options ABI");
static_assert(sizeof(fullmag_fem_frozen_rt0_surface_result_v1) == 320, "frozen RT0 result ABI");
static_assert(alignof(fullmag_fem_frozen_rt0_surface_result_v1) == 8, "frozen RT0 result alignment");
static_assert(offsetof(fullmag_fem_frozen_rt0_surface_result_v1, evidence_json) == 40, "frozen RT0 evidence ABI");
static_assert(offsetof(fullmag_fem_frozen_rt0_surface_result_v1, error_message) == 64, "frozen RT0 error ABI");
#endif
/* A non-null profile/observer uses the unchanged versioned diagnostic structs.
 * Callbacks must obey the existing nonblocking/no-throw lifetime contract.
 * Aliasing or malformed descriptor rejection is mutation-free, even for errors.
 * Profile remains available after kernel entry on refusal; H/evidence never do. */
FULLMAG_FEM_API int fullmag_fem_evaluate_frozen_rt0_surface_observed_v1(
    const fullmag_fem_frozen_rt0_surface_request_v1 *request,
    fullmag_fem_frozen_rt0_surface_result_v1 *result,
    fullmag_fem_surface_rt0_profile_result_v1 *profile,
    const fullmag_fem_antenna_operation_observer_v1 *observer);




/* Numeric-only retained direct RT0 adapter. No digest, source authentication,
 * current normalization, transport solve, or device fallback. All buffers remain
 * caller-owned through this synchronous call. Invalid descriptors/aliasing are
 * rejected without mutation; failed numerical work publishes no target records. */
#define FULLMAG_FEM_FROZEN_RT0_DIRECT_ABI_VERSION 1u
typedef struct {
    uint32_t abi_version, reserved_flags;
    uint64_t struct_size;
    fullmag_fem_steady_transport_execution_lane execution_lane;
    uint32_t reserved;
    const fullmag_fem_frozen_rt0_element_v1 *source;
    uint64_t source_count;
    const double *target_points_xyz;
    uint64_t target_points_xyz_len;
    int32_t base_quadrature_order, maximum_subdivision_depth;
    double absolute_tolerance_apm, relative_tolerance;
    uint64_t maximum_source_target_pairs;
} fullmag_fem_frozen_rt0_direct_request_v1;
typedef struct {
    uint32_t abi_version, reserved_flags;
    uint64_t struct_size;
    fullmag_fem_direct_oersted_target_record_v1 *target_records;
    uint64_t target_records_capacity, target_records_len;
    uint64_t source_target_pairs, refined_pairs, unconverged_pair_count;
    double maximum_pair_error_apm;
    uint64_t kernel_evaluations, ledger_leaf_visits;
    int32_t base_quadrature_order, maximum_subdivision_depth;
    double absolute_tolerance_apm, relative_tolerance, relative_scale_floor_apm;
    uint64_t maximum_source_target_pairs, maximum_final_leaves_per_target;
    uint64_t maximum_kernel_evaluations, maximum_ledger_leaf_visits;
    char error_message[256];
} fullmag_fem_frozen_rt0_direct_result_v1;
#if defined(__cplusplus) && INTPTR_MAX == INT64_MAX
static_assert(sizeof(fullmag_fem_frozen_rt0_direct_request_v1)==88, "frozen direct request ABI");
static_assert(alignof(fullmag_fem_frozen_rt0_direct_request_v1)==8, "frozen direct request alignment");
static_assert(offsetof(fullmag_fem_frozen_rt0_direct_request_v1,source)==24, "frozen direct source ABI");
static_assert(offsetof(fullmag_fem_frozen_rt0_direct_request_v1,target_points_xyz)==40, "frozen direct targets ABI");
static_assert(offsetof(fullmag_fem_frozen_rt0_direct_request_v1,base_quadrature_order)==56, "frozen direct options ABI");
static_assert(offsetof(fullmag_fem_frozen_rt0_direct_request_v1,maximum_source_target_pairs)==80, "frozen direct pair budget ABI");
static_assert(sizeof(fullmag_fem_frozen_rt0_direct_result_v1)==408, "frozen direct result ABI");
static_assert(alignof(fullmag_fem_frozen_rt0_direct_result_v1)==8, "frozen direct result alignment");
static_assert(offsetof(fullmag_fem_frozen_rt0_direct_result_v1,target_records)==16, "frozen direct records ABI");
static_assert(offsetof(fullmag_fem_frozen_rt0_direct_result_v1,source_target_pairs)==40, "frozen direct diagnostics ABI");
static_assert(offsetof(fullmag_fem_frozen_rt0_direct_result_v1,base_quadrature_order)==88, "frozen direct result options ABI");
static_assert(offsetof(fullmag_fem_frozen_rt0_direct_result_v1,error_message)==152, "frozen direct error ABI");
#endif
FULLMAG_FEM_API int fullmag_fem_evaluate_frozen_rt0_direct_observed_v1(
    const fullmag_fem_frozen_rt0_direct_request_v1 *request,
    fullmag_fem_frozen_rt0_direct_result_v1 *result,
    const fullmag_fem_antenna_operation_observer_v1 *observer);

typedef struct {
    uint32_t abi_version;
    uint32_t reserved_flags;
    uint64_t struct_size;
    fullmag_fem_charge_transport_result_v1 base;
    double *terminal_voltages_v;
    uint64_t terminal_voltages_v_capacity;
    uint64_t terminal_voltages_v_len;
    double *measured_outward_currents_a;
    uint64_t measured_outward_currents_a_capacity;
    uint64_t measured_outward_currents_a_len;
    uint32_t *gauge_terminal_indices;
    uint64_t gauge_terminal_indices_capacity;
    uint64_t gauge_terminal_indices_len;
} fullmag_fem_charge_transport_result_v3;

/* One current-driven owned H1/material/RT0 record. This does not certify
 * closure or publish H; all previous charge/RT0 layouts remain unchanged. */
#define FULLMAG_FEM_ACCEPTED_TERMINAL_CHARGE_ABI_VERSION 1u
#define FULLMAG_FEM_ACCEPTED_TERMINAL_CHARGE_TEXT_CAPACITY 96u
#define FULLMAG_FEM_ACCEPTED_TERMINAL_CHARGE_MAX_PAYLOAD_BYTES (UINT64_C(128) << 20)
#define FULLMAG_FEM_ACCEPTED_TERMINAL_CHARGE_LAYOUT_FINGERPRINT \
    "fullmag:fem-accepted-terminal-charge:abi:v1:canonical-owned-record"

typedef struct {
    const char *id;
    const uint64_t *boundary_face_vertex_ids;
    uint64_t face_count;
    double requested_outward_current_a;
} fullmag_fem_accepted_terminal_charge_terminal_v1;

typedef struct {
    const char *id;
    uint64_t first_face_vertex_ids[3];
    uint64_t second_face_vertex_ids[3];
    uint64_t vertex_pairs[3][2];
} fullmag_fem_accepted_terminal_charge_interface_v1;

typedef struct {
    uint32_t abi_version;
    uint32_t reserved_flags;
    uint64_t struct_size;
    fullmag_fem_steady_transport_execution_lane execution_lane;
    uint32_t reserved_execution;
    fullmag_fem_mesh_desc mesh;
    fullmag_fem_steady_transport_rt0_stable_vertex_identities_v1 stable_vertex_identities;
    const double *conductivity_spm_per_element;
    uint64_t conductivity_spm_per_element_len;
    const fullmag_fem_accepted_terminal_charge_terminal_v1 *terminals;
    uint64_t terminal_count;
    const fullmag_fem_accepted_terminal_charge_interface_v1 *interfaces;
    uint64_t interface_count;
    double absolute_jump_tolerance_v;
    double relative_jump_tolerance;
    double algebraic_relative_tolerance;
    uint32_t maximum_iterations;
    uint32_t reserved_solver;
} fullmag_fem_accepted_terminal_charge_request_v1;

typedef struct {
    uint32_t abi_version;
    uint32_t reserved_flags;
    uint64_t struct_size;
    uint8_t *canonical_payload;
    uint64_t canonical_payload_capacity;
    uint64_t canonical_payload_len;
    char digest_schema[FULLMAG_FEM_ACCEPTED_TERMINAL_CHARGE_TEXT_CAPACITY];
    char operator_version[FULLMAG_FEM_ACCEPTED_TERMINAL_CHARGE_TEXT_CAPACITY];
    char layout_fingerprint[FULLMAG_FEM_ACCEPTED_TERMINAL_CHARGE_TEXT_CAPACITY];
    char content_sha256[65];
    char error_message[256];
} fullmag_fem_accepted_terminal_charge_result_v1;

/* One current-driven charge -> finite device+lead source -> H bundle.
 * Scope is external_electrode_truncation, never a full closed circuit.
 * J is represented by owned RT0 face-flux moments, not legacy nodal raw J. */
#define FULLMAG_FEM_ACCEPTED_EXTERNAL_LEAD_ABI_VERSION 1u
#define FULLMAG_FEM_ACCEPTED_EXTERNAL_LEAD_TEXT_CAPACITY 96u
#define FULLMAG_FEM_ACCEPTED_EXTERNAL_LEAD_MAX_PAYLOAD_BYTES (UINT64_C(128) << 20)
#define FULLMAG_FEM_ACCEPTED_EXTERNAL_LEAD_LAYOUT_FINGERPRINT \
    "fullmag:fem-accepted-external-lead:abi:v1:canonical-owned-bundle"
#define FULLMAG_FEM_ACCEPTED_EXTERNAL_LEAD_BOUNDARY_INSULATING 1u
#define FULLMAG_FEM_ACCEPTED_EXTERNAL_LEAD_BOUNDARY_OUTER_ELECTRODE 2u
#define FULLMAG_FEM_ACCEPTED_EXTERNAL_LEAD_BOUNDARY_DEVICE_INTERFACE 3u

typedef struct {
    uint64_t vertex_ids[3];
    uint32_t role;
    uint32_t reserved;
    const char *circuit_id;
} fullmag_fem_accepted_external_lead_boundary_v1;

typedef struct {
    const char *id;
    const char *const *interface_pair_ids;
    uint64_t interface_pair_count;
    double requested_device_outward_current_a;
} fullmag_fem_accepted_external_lead_branch_v1;

typedef struct {
    uint32_t abi_version;
    uint32_t reserved_flags;
    uint64_t struct_size;
    fullmag_fem_accepted_terminal_charge_request_v1 charge;
    const char *closure_revision;
    const uint64_t *device_vertex_ids;
    uint64_t device_vertex_count;
    const uint64_t *lead_vertex_ids;
    uint64_t lead_vertex_count;
    const fullmag_fem_accepted_external_lead_boundary_v1 *boundary_faces;
    uint64_t boundary_face_count;
    const fullmag_fem_accepted_external_lead_branch_v1 *branches;
    uint64_t branch_count;
    const double *target_xyz_m;
    uint64_t target_count;
    int32_t base_quadrature_order;
    int32_t maximum_subdivision_depth;
    double absolute_tolerance_apm;
    double relative_tolerance;
    uint64_t maximum_source_target_pairs;
} fullmag_fem_accepted_external_lead_request_v1;

typedef struct {
    uint32_t abi_version;
    uint32_t reserved_flags;
    uint64_t struct_size;
    uint8_t *canonical_payload;
    uint64_t canonical_payload_capacity;
    uint64_t canonical_payload_len;
    char digest_schema[FULLMAG_FEM_ACCEPTED_EXTERNAL_LEAD_TEXT_CAPACITY];
    char operator_version[FULLMAG_FEM_ACCEPTED_EXTERNAL_LEAD_TEXT_CAPACITY];
    char layout_fingerprint[FULLMAG_FEM_ACCEPTED_EXTERNAL_LEAD_TEXT_CAPACITY];
    char content_sha256[65];
    char error_message[256];
} fullmag_fem_accepted_external_lead_result_v1;

/* Same legacy canonical bundle plus device-cell J sampled from its live RT0.
 * Both caller buffers must be disjoint and bounded; failures publish neither.
 * The unchanged v1 request is used with this independently versioned result. */
#define FULLMAG_FEM_ACCEPTED_EXTERNAL_LEAD_DISPLAY_ABI_VERSION 2u
#define FULLMAG_FEM_ACCEPTED_EXTERNAL_LEAD_DISPLAY_LAYOUT_FINGERPRINT \
    "fullmag:fem-accepted-external-lead:abi:v2:owned-current-display"

typedef struct {
    uint32_t abi_version;
    uint32_t reserved_flags;
    uint64_t struct_size;
    uint8_t *canonical_payload;
    uint64_t canonical_payload_capacity;
    uint64_t canonical_payload_len;
    char digest_schema[FULLMAG_FEM_ACCEPTED_EXTERNAL_LEAD_TEXT_CAPACITY];
    char operator_version[FULLMAG_FEM_ACCEPTED_EXTERNAL_LEAD_TEXT_CAPACITY];
    char layout_fingerprint[FULLMAG_FEM_ACCEPTED_EXTERNAL_LEAD_TEXT_CAPACITY];
    char content_sha256[65];
    char error_message[256];
    uint8_t *current_display_payload;
    uint64_t current_display_payload_capacity;
    uint64_t current_display_payload_len;
    char current_display_digest_schema[FULLMAG_FEM_ACCEPTED_EXTERNAL_LEAD_TEXT_CAPACITY];
    char current_display_operator_version[FULLMAG_FEM_ACCEPTED_EXTERNAL_LEAD_TEXT_CAPACITY];
    char current_display_content_sha256[65];
} fullmag_fem_accepted_external_lead_result_v2;

typedef struct {
    uint64_t step;
    double time_seconds;
    double dt_seconds;
    double mx;
    double my;
    double mz;
    double exchange_energy_joules;
    double demag_energy_joules;
    double external_energy_joules;
    double drive_energy_joules;
    double anisotropy_energy_joules;
    double dmi_energy_joules;
    double total_energy_joules;
    double magnetoelastic_energy_joules;
    double max_effective_field_amplitude;
    double max_demag_field_amplitude;
    double max_rhs_amplitude;
    double max_torque_Apm;                 /* max |m × H_eff|  (A/m) */
    uint32_t demag_solve_count;
    uint32_t demag_linear_iterations;
    double demag_linear_residual;
    uint64_t wall_time_ns;
    uint64_t exchange_wall_time_ns;
    uint64_t demag_wall_time_ns;
    uint64_t demag_assemble_wall_time_ns;
    uint64_t demag_solve_wall_time_ns;
    uint64_t demag_solver_setup_wall_time_ns;
    uint64_t demag_solver_apply_wall_time_ns;
    int demag_solver_setup_reused;
    uint64_t demag_recover_wall_time_ns;
    uint64_t demag_energy_wall_time_ns;
    uint64_t rhs_wall_time_ns;
    uint64_t extra_energy_wall_time_ns;
    uint64_t snapshot_wall_time_ns;
    uint64_t relaxation_preconditioner_wall_time_ns;
    uint64_t relaxation_state_copy_wall_time_ns;
    uint64_t relaxation_state_upload_wall_time_ns;
    uint64_t relaxation_retraction_wall_time_ns;
    uint64_t relaxation_gradient_wall_time_ns;
    uint64_t relaxation_metric_wall_time_ns;
    uint64_t relaxation_line_search_wall_time_ns;
    uint64_t relaxation_update_wall_time_ns;
    uint32_t relaxation_preconditioner_cache_hits;
    uint32_t relaxation_preconditioner_cache_misses;
    double error_estimate;
    uint32_t rejected_attempts;
    double dt_suggested;
    uint32_t rhs_evaluations;
    int fsal_reused;
    /* Thread provenance (filled from context each step) */
    int32_t requested_omp_threads;
    int32_t effective_omp_threads;
    /* fullmag_fem_host_thread_policy_reason; field name retained for ABI stability. */
    int32_t cpu_thread_cap_reason;
    /* Effective native BoomerAMG policy, including optional override presence. */
    int32_t demag_amg_relax_type;
    int32_t demag_amg_coarsening;
    int32_t demag_amg_interpolation;
    int32_t demag_amg_aggressive_coarsening;
    double demag_amg_strength_threshold;
    int32_t demag_amg_strength_threshold_is_set;
    int32_t demag_amg_max_levels;
    int32_t demag_amg_max_levels_is_set;
    /* Optional profiler-only RK transaction telemetry. */
    uint64_t rk_transaction_capture_host_wall_time_ns;
    uint64_t rk_transaction_capture_device_elapsed_time_ns;
    uint64_t rk_transaction_capture_bytes;
    uint64_t rk_transaction_restore_host_wall_time_ns;
    uint64_t rk_transaction_restore_device_elapsed_time_ns;
    uint64_t rk_transaction_restore_bytes;
    uint64_t rk_transaction_rollback_count;
    uint64_t rk_transaction_commit_count;
    /* Optional profiler-only HYPRE stream timing telemetry. */
    uint64_t demag_hypre_wait_in_enqueue_wall_time_ns;
    uint64_t demag_hypre_host_api_wall_time_ns;
    uint64_t demag_hypre_device_elapsed_time_ns;
    uint64_t demag_hypre_wait_out_enqueue_wall_time_ns;
    uint64_t demag_hypre_event_wait_count;
    uint64_t demag_hypre_timed_solve_count;
    /* Resolved Poisson demag provenance; energies are in J. */
    int32_t demag_potential_order;
    uint64_t demag_potential_true_dof_count;
    double demag_variational_energy_joules;
    double demag_recovered_field_energy_joules;
    /* Append-only CPU RK minimal-journal performance telemetry. */
    uint64_t rk_transaction_cpu_snapshot_allocation_count;
    uint64_t rk_transaction_peak_rss_bytes;
} fullmag_fem_step_stats;

/*
 * Versioned CPU explicit-RK accepted-endpoint cache telemetry.  This is an
 * additive query rather than an extension of fullmag_fem_step_stats so older
 * callers never receive writes past the struct they allocated.
 */
#define FULLMAG_FEM_ENDPOINT_CACHE_TELEMETRY_V1_ABI_VERSION 1u

typedef enum {
    FULLMAG_FEM_ENDPOINT_REFRESH_NOT_EVALUATED = 0,
    FULLMAG_FEM_ENDPOINT_REFRESH_CACHE_HIT = 1,
    FULLMAG_FEM_ENDPOINT_REFRESH_NON_FSAL_TABLEAU = 2,
    FULLMAG_FEM_ENDPOINT_REFRESH_CANDIDATE_STATE_MISMATCH = 3,
    FULLMAG_FEM_ENDPOINT_REFRESH_ENDPOINT_TIME_MISMATCH = 4,
    FULLMAG_FEM_ENDPOINT_REFRESH_DYNAMIC_SOURCE_CHANGED = 5,
    FULLMAG_FEM_ENDPOINT_REFRESH_TRANSPORT_SOURCE_CHANGED = 6,
    FULLMAG_FEM_ENDPOINT_REFRESH_PROJECTION_MISMATCH = 7,
    FULLMAG_FEM_ENDPOINT_REFRESH_CACHE_UNAVAILABLE = 8,
} fullmag_fem_endpoint_refresh_reason;

typedef struct {
    uint32_t abi_version;
    uint32_t struct_size;
    uint64_t final_rhs_evaluations;
    uint64_t extra_poisson_solves;
    uint64_t endpoint_cache_hits;
    uint64_t endpoint_refreshes;
    uint64_t accepted_step_wall_time_ns;
    uint32_t available;
    uint32_t final_refresh_reason;
    uint32_t cache_state_valid;
    uint32_t cache_time_valid;
    uint32_t cache_dynamic_sources_valid;
    uint32_t cache_transport_valid;
    uint32_t cache_projection_valid;
} fullmag_fem_endpoint_cache_telemetry_v1;

/* Additive query of the CPU-owned fixed Poisson transfer workspaces. */
#define FULLMAG_FEM_CPU_FIXED_COUPLING_V1_ABI_VERSION 1u
typedef struct {
    uint32_t state; /* 0 not-built, 1 ready, 2 quadrature */
    char reason[256];
    uint64_t build_count;
    uint64_t reuse_count;
    uint64_t nnz;
    uint64_t persistent_bytes;
    uint64_t setup_wall_time_ns;
    uint64_t setup_rss_baseline_bytes;
    uint64_t setup_observed_peak_rss_bytes;
    uint64_t setup_observed_peak_delta_bytes;
    uint64_t setup_estimated_peak_delta_bytes;
} fullmag_fem_cpu_transfer_diagnostics_v1;

typedef struct {
    uint32_t abi_version;
    uint32_t struct_size;
    uint32_t available;
    fullmag_fem_cpu_transfer_diagnostics_v1 rhs;
    fullmag_fem_cpu_transfer_diagnostics_v1 recovery;
} fullmag_fem_cpu_fixed_coupling_v1;

#define FULLMAG_FEM_REPRESENTATION_RECEIPT_V1_ABI_VERSION 1u

typedef enum {
    FULLMAG_FEM_REPRESENTATION_SPACE_LOCAL_NODE_AOS = 1,
} fullmag_fem_representation_space;

typedef enum {
    FULLMAG_FEM_MATERIAL_LOCATION_SCALAR = 1,
    FULLMAG_FEM_MATERIAL_LOCATION_NODAL_P1 = 2,
    FULLMAG_FEM_MATERIAL_LOCATION_ELEMENT_DG0 = 3,
} fullmag_fem_material_location;

typedef struct {
    uint32_t abi_version;
    uint32_t struct_size;
    uint32_t state_space;
    uint32_t ms_location;
    uint32_t a_location;
    uint32_t reserved0;
    uint64_t local_node_count;
    uint64_t true_node_count;
    uint64_t periodic_map_revision;
    uint64_t representation_copy_count;
    uint64_t gather_scatter_bytes;
    uint64_t invalid_space_assertion_count;
    uint64_t hot_loop_representation_copy_count;
    uint64_t hot_loop_gather_scatter_bytes;
} fullmag_fem_representation_receipt_v1;

/*
 * Append-only native local-node index map.  The MFEM true-DOF extent is
 * reported separately from the core periodic-class extent; this ABI does not
 * claim that either numbering is the other one.  The map-copy entrypoint
 * returns caller-owned u32 arrays with exact lengths declared by the receipt.
 */
#define FULLMAG_FEM_LOCAL_NODE_MAP_V1_ABI_VERSION 1u

typedef struct {
    uint32_t abi_version;
    uint32_t struct_size;
    uint32_t state_space;
    uint32_t reserved0;
    uint64_t local_node_count;
    uint64_t mfem_local_dof_count;
    uint64_t mfem_true_dof_count;
    uint64_t core_periodic_class_count;
    uint64_t core_periodic_map_revision;
} fullmag_fem_local_node_map_v1;

#define FULLMAG_FEM_ACCEPTED_ENERGY_PROOF_V1_ABI_VERSION 1u

typedef struct {
    uint32_t abi_version;
    uint32_t struct_size;
    int32_t accepted_energy_proof_available;
    double accepted_energy_delta_j;
    double accepted_energy_roundoff_bound_j;
    double accepted_energy_delta_upper_j;
    double armijo_increment_rhs_j;
} fullmag_fem_accepted_energy_proof_v1;

#define FULLMAG_FEM_SOLVER_ATTEMPT_RECORD_V1_ABI_VERSION 1u

typedef enum {
    FULLMAG_FEM_SOLVER_ATTEMPT_ACCEPTED = 1,
    FULLMAG_FEM_SOLVER_ATTEMPT_RETRY = 2,
    FULLMAG_FEM_SOLVER_ATTEMPT_FAILED = 3,
} fullmag_fem_solver_attempt_decision;

typedef struct {
    uint32_t abi_version;
    uint32_t struct_size;
    uint64_t attempt;
    uint64_t target_step;
    double time_seconds;
    double dt_attempt_seconds;
    double eta;
    double max_norm_defect;
    double max_spin_rotation;
    uint32_t decision;
    uint32_t reason;
    double dt_next_seconds;
    uint32_t demag_solve_count;
    uint32_t demag_linear_iterations;
    double demag_linear_residual;
    uint32_t rhs_evaluations;
    int32_t estimator_order;
} fullmag_fem_solver_attempt_record_v1;

#define FULLMAG_FEM_SOLVER_ATTEMPT_RECORD_V2_ABI_VERSION 2u

typedef enum {
    FULLMAG_FEM_SOLVER_ERROR_NORM_NONE = 0,
    FULLMAG_FEM_SOLVER_ERROR_NORM_MAX = 1,
    FULLMAG_FEM_SOLVER_ERROR_NORM_MASS_WEIGHTED_RMS = 2,
} fullmag_fem_solver_error_norm_type;

typedef struct {
    uint32_t abi_version;
    uint32_t struct_size;
    uint64_t attempt;
    uint64_t target_step;
    double time_seconds;
    double dt_attempt_seconds;
    double eta;
    double max_norm_defect;
    double max_spin_rotation;
    uint32_t decision;
    uint32_t reason;
    double dt_next_seconds;
    uint32_t demag_solve_count;
    uint32_t demag_linear_iterations;
    double demag_linear_residual;
    uint32_t rhs_evaluations;
    int32_t estimator_order;
    uint32_t error_norm_type;
    uint64_t active_node_count;
    double active_measure;
    double normalization_denominator;
    double max_scaled_error;
    double weighted_rms_error;
} fullmag_fem_solver_attempt_record_v2;

typedef struct {
    char name[128];
    int is_gpu_enabled;
    int compute_capability_major;
    int compute_capability_minor;
    int driver_version;
    int runtime_version;
    uint64_t gpu_memory_free_bytes;
    uint64_t gpu_memory_total_bytes;
} fullmag_fem_device_info;

#define FULLMAG_FEM_RUNTIME_BUILD_INFO_V1_ABI_VERSION 1u
#define FULLMAG_FEM_RUNTIME_BUILD_INFO_MFEM_VERSION_CAPACITY 32u
#define FULLMAG_FEM_RUNTIME_BUILD_INFO_HYPRE_VERSION_CAPACITY 32u

typedef struct {
    uint32_t abi_version;
    uint32_t struct_size;
    char mfem_version[FULLMAG_FEM_RUNTIME_BUILD_INFO_MFEM_VERSION_CAPACITY];
} fullmag_fem_runtime_build_info;

#define FULLMAG_FEM_RUNTIME_BUILD_INFO_V2_ABI_VERSION 2u
typedef struct {
    uint32_t abi_version;
    uint32_t struct_size;
    char mfem_version[FULLMAG_FEM_RUNTIME_BUILD_INFO_MFEM_VERSION_CAPACITY];
    char hypre_version[FULLMAG_FEM_RUNTIME_BUILD_INFO_HYPRE_VERSION_CAPACITY];
} fullmag_fem_runtime_build_info_v2;

typedef struct {
    int available;
    int built_with_mfem_stack;
    int built_with_cuda_runtime;
    int built_with_ceed;
    int native_fem_cpu_available;
    int native_fem_gpu_available;
    int native_fem_gpu_full_demag_available;
    int mfem_cuda_available;
    int hypre_gpu_available;
    int libceed_used_hot_path;
    int visible_cuda_device_count;
    int requested_gpu_index;
    int resolved_gpu_index;
    uint64_t gpu_memory_free_bytes;
    uint64_t gpu_memory_total_bytes;
    char reason[256];
    int available_any;
    int available_cpu;
    int available_gpu;
    char reason_cpu[256];
    char reason_gpu[256];
} fullmag_fem_availability_info;

typedef enum {
    FULLMAG_FEM_FREQUENCY_DOMAIN_STATUS_OK = 0,
    FULLMAG_FEM_FREQUENCY_DOMAIN_STATUS_UNAVAILABLE = 1,
    FULLMAG_FEM_FREQUENCY_DOMAIN_STATUS_VALIDATION_ERROR = 2,
    FULLMAG_FEM_FREQUENCY_DOMAIN_STATUS_OPERATOR_ERROR = 3,
    FULLMAG_FEM_FREQUENCY_DOMAIN_STATUS_SOLVE_ERROR = 4,
    FULLMAG_FEM_FREQUENCY_DOMAIN_STATUS_ARTIFACT_ERROR = 5,
    FULLMAG_FEM_FREQUENCY_DOMAIN_STATUS_INTERRUPTED = 6,
} fullmag_fem_frequency_domain_status;

typedef fullmag_fem_frequency_domain_status (*fullmag_fem_frequency_domain_apply_callback)(
    void *user_data,
    const double *in,
    double *out,
    char error_message[128]
);

typedef fullmag_fem_frequency_domain_status (*fullmag_fem_frequency_domain_complex_apply_callback)(
    void *user_data,
    const double *in_real,
    const double *in_imag,
    double *out_real,
    double *out_imag,
    char error_message[128]
);

typedef fullmag_fem_frequency_domain_status (*fullmag_fem_frequency_domain_apply_with_potential_callback)(
    void *user_data,
    const double *in,
    double *out,
    double *out_phi,
    uint64_t out_phi_len,
    char error_message[128]
);

typedef enum {
    FULLMAG_FEM_FREQUENCY_DOMAIN_STUDY_RESPONSE = 1,
    FULLMAG_FEM_FREQUENCY_DOMAIN_STUDY_EIGENMODES = 2,
} fullmag_fem_frequency_domain_study_kind;

typedef enum {
    FULLMAG_FEM_FREQUENCY_DOMAIN_EXECUTION_VALIDATION = 0,
    FULLMAG_FEM_FREQUENCY_DOMAIN_EXECUTION_PRODUCTION_CPU = 1,
    FULLMAG_FEM_FREQUENCY_DOMAIN_EXECUTION_PRODUCTION_GPU = 2,
} fullmag_fem_frequency_domain_execution_lane;

typedef enum {
    FULLMAG_FEM_FREQUENCY_DOMAIN_PHASE_EXP_I_OMEGA_T = 0,
    FULLMAG_FEM_FREQUENCY_DOMAIN_PHASE_EXP_MINUS_I_OMEGA_T = 1,
} fullmag_fem_frequency_domain_phase_convention;

typedef enum {
    FULLMAG_FEM_MODAL_EXECUTION_AUTO = 0,
    FULLMAG_FEM_MODAL_EXECUTION_PRODUCTION_CPU = 1,
    FULLMAG_FEM_MODAL_EXECUTION_PRODUCTION_GPU = 2,
    FULLMAG_FEM_MODAL_EXECUTION_VALIDATION = 3,
} fullmag_fem_modal_execution_target;

typedef enum {
    FULLMAG_FEM_MODAL_SCALAR_REAL_SPLIT = 0,
    FULLMAG_FEM_MODAL_SCALAR_COMPLEX_DOUBLE = 1,
} fullmag_fem_modal_scalar_representation;

typedef enum {
    FULLMAG_FEM_MODAL_RESULT_TANGENT_Q = 0,
    FULLMAG_FEM_MODAL_RESULT_CARTESIAN_DELTA_M = 1,
    FULLMAG_FEM_MODAL_RESULT_TANGENT_Q_AND_CARTESIAN_DELTA_M = 2,
} fullmag_fem_modal_result_field_representation;

typedef enum {
    FULLMAG_FEM_MODAL_SPECTRAL_TRANSFORM_AUTO = 0,
    FULLMAG_FEM_MODAL_SPECTRAL_TRANSFORM_SHIFT_INVERT = 1,
} fullmag_fem_modal_spectral_transform_kind;

typedef enum {
    FULLMAG_FEM_FREQUENCY_DOMAIN_DRIVE_UNSPECIFIED = 0,
    FULLMAG_FEM_FREQUENCY_DOMAIN_DRIVE_DYNAMIC_FIELD_PHASOR_A_PER_M = 1,
    FULLMAG_FEM_FREQUENCY_DOMAIN_DRIVE_TANGENT_RHS = 2,
    FULLMAG_FEM_FREQUENCY_DOMAIN_DRIVE_CARTESIAN_TORQUE_PHASOR = 3,
    FULLMAG_FEM_FREQUENCY_DOMAIN_DRIVE_STT_CURRENT_PHASOR = 4,
    FULLMAG_FEM_FREQUENCY_DOMAIN_DRIVE_COUPLED_EXTERNAL_PROVIDER = 5,
} fullmag_fem_frequency_domain_drive_kind;

typedef struct {
    fullmag_fem_frequency_domain_study_kind study_kind;
    int requires_driven_solver;
    int requires_modal_solver;
    int requires_static_periodic_boundary;
    int requires_floquet_boundary;
    int requires_nonzero_k_dynamic_demag;
    int requires_gpu;
    int strict_device;
    int has_floquet_k_vector;
    double floquet_k_vector_rad_per_m[3];
    fullmag_fem_frequency_domain_phase_convention phase_convention;
} fullmag_fem_frequency_domain_availability_request;

typedef struct {
    fullmag_fem_frequency_domain_status status;
    int driven_response_available;
    int modal_solver_available;
    int static_periodic_response_available;
    int floquet_modal_available;
    int floquet_response_available;
    int dynamic_demag_k_available;
    int gpu_available;
    char status_name[64];
    char study_kind_name[64];
    char reason[256];
    char diagnostics_json[512];
} fullmag_fem_frequency_domain_availability_info;

typedef struct {
    int petsc_available;
    int slepc_available;
    int modal_eigen_native_cpu_slepc_available;
    char petsc_version[64];
    char slepc_version[64];
    char petsc_pkgconfig_dir[256];
    char slepc_pkgconfig_dir[256];
    char petsc_find_module_file[256];
    char slepc_find_module_file[256];
    char petsc_library_path[256];
    char slepc_library_path[256];
    char reason[256];
    char diagnostics_json[1024];
} fullmag_fem_frequency_domain_dependency_info;

typedef struct {
    uint64_t total_frequency_points;
    uint64_t completed_frequency_points;
    uint64_t written_frequency_point_artifacts;
    double current_frequency_hz;
    int partial_artifacts_available;
    char latest_artifact_manifest_path[256];
    char progress_json[512];
} fullmag_fem_frequency_domain_sweep_progress;

typedef struct {
    uint64_t frequency_index;
    uint64_t completed_frequency_count;
    uint64_t total_frequency_count;
    uint64_t iteration_count;
    double frequency_hz;
    double residual_l2_norm;
    double relative_residual_l2_norm;
    int converged;
} fullmag_fem_frequency_domain_progress;

typedef struct {
    uint64_t node_i;
    uint64_t node_j;
    double stiffness;
} fullmag_fem_frequency_domain_exchange_edge;

typedef struct {
    uint64_t node_a;
    uint64_t node_b;
} fullmag_fem_frequency_domain_periodic_node_pair;

typedef struct {
    const char *pair_id;
    uint64_t node_a;
    uint64_t node_b;
    int has_translation;
    double translation_m[3];
    int has_phase;
    double phase_rad;
} fullmag_fem_frequency_domain_floquet_periodic_pair;

typedef enum {
    FULLMAG_FEM_FREQUENCY_DOMAIN_DMI_INTERFACIAL = 0,
    FULLMAG_FEM_FREQUENCY_DOMAIN_DMI_BULK = 1,
} fullmag_fem_frequency_domain_dmi_kind;

typedef struct {
    fullmag_fem_frequency_domain_dmi_kind kind;
    uint32_t node_indices[4];
    double shape[4];
    double grad_shape[12]; /* flat [local_node][xyz] */
    double weight;
    double d;
    double normal[3];
} fullmag_fem_frequency_domain_dmi_element;

typedef struct {
    uint64_t node_count;
    uint64_t tangent_dof_count;
    double alpha;
    double gamma0;
    fullmag_fem_frequency_domain_execution_lane requested_execution_lane;
    const double *frequencies_hz;
    uint64_t frequency_count;
    const char *output_directory;
    int write_response_fields;
    int write_partial_artifacts;
    const char *operator_diagnostics_json;
    int (*cancel_requested)(void *user_data);
    void *cancel_user_data;
    void (*progress_callback)(void *user_data, const fullmag_fem_frequency_domain_progress *progress);
    void *progress_user_data;
    int tiny_validation_enabled;
    uint64_t tiny_validation_tangent_dof_count;
    const double *tiny_validation_stiffness_matrix_row_major;
    const double *tiny_validation_mass_matrix_row_major;
    const double *tiny_validation_stiffness_diagonal;
    const double *tiny_validation_mass_diagonal;
    const double *tiny_validation_drive_real;
    int mfem_operator_enabled;
    int mfem_include_zeeman;
    const double *mfem_equilibrium_m;
    const double *mfem_h_ext_a_per_m;
    const double *mfem_uniaxial_anisotropy_axis;
    double mfem_uniaxial_anisotropy_field_a_per_m;
    const double *mfem_alpha_per_node;
    const double *mfem_drive_real;
    const fullmag_fem_frequency_domain_exchange_edge *mfem_exchange_edges;
    uint64_t mfem_exchange_edge_count;
    const fullmag_fem_frequency_domain_dmi_element *mfem_dmi_elements;
    uint64_t mfem_dmi_element_count;
    const double *mfem_dmi_lumped_mass;
    const double *mfem_dmi_ms_field;
    double mfem_dmi_uniform_ms;
    const double *tiny_validation_drive_imag;
    const double *mfem_drive_imag;
    const fullmag_fem_frequency_domain_periodic_node_pair *mfem_static_periodic_node_pairs;
    uint64_t mfem_static_periodic_node_pair_count;
    int has_floquet_k_vector;
    double floquet_k_vector_rad_per_m[3];
    fullmag_fem_frequency_domain_phase_convention phase_convention;
    fullmag_fem_frequency_domain_drive_kind drive_kind;
    int require_nonzero_rhs;
    const fullmag_fem_frequency_domain_floquet_periodic_pair *mfem_floquet_periodic_pairs;
    uint64_t mfem_floquet_periodic_pair_count;
    int requires_periodic_airbox_dynamic_demag;
    int requires_floquet_airbox_dynamic_demag;
    uint64_t magnetic_periodic_constraint_set_count;
    uint64_t magnetostatic_periodic_constraint_set_count;
    uint64_t periodic_airbox_delta_m_tangent_dof_count;
    uint64_t periodic_airbox_delta_phi_dof_count;
    const fullmag_fem_frequency_domain_periodic_node_pair *periodic_airbox_magnetostatic_periodic_node_pairs;
    uint64_t periodic_airbox_magnetostatic_periodic_node_pair_count;
    int periodic_airbox_coupled_block_enabled;
    uint64_t periodic_airbox_coupled_block_delta_m_tangent_dof_count;
    uint64_t periodic_airbox_coupled_block_delta_phi_dof_count;
    const double *periodic_airbox_coupled_block_stiffness_matrix_row_major;
    const double *periodic_airbox_coupled_block_mass_matrix_row_major;
    fullmag_fem_frequency_domain_apply_callback periodic_airbox_coupled_block_apply_stiffness;
    fullmag_fem_frequency_domain_apply_callback periodic_airbox_coupled_block_apply_mass;
    fullmag_fem_frequency_domain_complex_apply_callback periodic_airbox_coupled_block_apply_complex_stiffness;
    fullmag_fem_frequency_domain_complex_apply_callback periodic_airbox_coupled_block_apply_complex_mass;
    void *periodic_airbox_coupled_block_operator_user_data;
    const double *periodic_airbox_coupled_block_drive_real;
    const double *periodic_airbox_coupled_block_drive_imag;
    fullmag_fem_frequency_domain_apply_callback mfem_apply_demag_tangent;
    void *mfem_demag_tangent_user_data;
    const double *mfem_demag_tangent_matrix_row_major;
    const double *mfem_observable_ms_field;
    uint64_t mfem_observable_ms_field_len;
    double mfem_observable_uniform_ms;
    uint32_t abi_version;
    uint32_t reserved_contract_flags;
    uint64_t struct_size;
    double solver_relative_tolerance;
    double solver_absolute_tolerance;
    uint64_t solver_max_iterations;
    uint64_t solver_restart_iterations;
    uint64_t solver_progress_interval_iterations;
    uint64_t tiny_validation_stiffness_matrix_value_count;
    uint64_t tiny_validation_mass_matrix_value_count;
    uint64_t tiny_validation_stiffness_diagonal_value_count;
    uint64_t tiny_validation_mass_diagonal_value_count;
    uint64_t tiny_validation_drive_real_value_count;
    uint64_t tiny_validation_drive_imag_value_count;
    uint64_t mfem_equilibrium_m_value_count;
    uint64_t mfem_h_ext_value_count;
    uint64_t mfem_uniaxial_anisotropy_axis_value_count;
    uint64_t mfem_alpha_value_count;
    uint64_t mfem_drive_real_value_count;
    uint64_t mfem_drive_imag_value_count;
    uint64_t mfem_dmi_lumped_mass_value_count;
    uint64_t mfem_dmi_ms_field_value_count;
    uint64_t mfem_demag_tangent_matrix_value_count;
    uint64_t periodic_airbox_coupled_block_stiffness_matrix_value_count;
    uint64_t periodic_airbox_coupled_block_mass_matrix_value_count;
    uint64_t periodic_airbox_coupled_block_drive_real_value_count;
    uint64_t periodic_airbox_coupled_block_drive_imag_value_count;
} fullmag_fem_frequency_domain_driven_response_request;

/* Backward-compatible bitfield encodings inside
 * fullmag_fem_frequency_domain_driven_response_request.reserved_contract_flags
 * (0 = unspecified / use runtime default or environment fallback). */
#define FULLMAG_FEM_FREQUENCY_RESPONSE_PRECONDITIONER_MASK 0x0000000Fu
#define FULLMAG_FEM_FREQUENCY_RESPONSE_PRECONDITIONER_SHIFT 0u
#define FULLMAG_FEM_FREQUENCY_RESPONSE_PRECONDITIONER_UNSPECIFIED 0u
#define FULLMAG_FEM_FREQUENCY_RESPONSE_PRECONDITIONER_AUTO 1u
#define FULLMAG_FEM_FREQUENCY_RESPONSE_PRECONDITIONER_GRAPH_DEMAG_COARSE 2u
#define FULLMAG_FEM_FREQUENCY_RESPONSE_PRECONDITIONER_DEMAG_COARSE 3u
#define FULLMAG_FEM_FREQUENCY_RESPONSE_PRECONDITIONER_BLOCK_JACOBI 4u
#define FULLMAG_FEM_FREQUENCY_RESPONSE_PRECONDITIONER_NONE 5u
#define FULLMAG_FEM_FREQUENCY_RESPONSE_PRECONDITIONER_BERNSTEIN_TWO_LEVEL 6u
#define FULLMAG_FEM_FREQUENCY_RESPONSE_PRECONDITIONER_BERNSTEIN_POISSON 7u
#define FULLMAG_FEM_FREQUENCY_RESPONSE_PRECONDITIONER_BERNSTEIN_POISSON_RAS 8u
#define FULLMAG_FEM_FREQUENCY_RESPONSE_PRECONDITIONER_BERNSTEIN_POISSON_FP32 9u

#define FULLMAG_FEM_FREQUENCY_RESPONSE_GPU_DEMAG_MODE_MASK 0x000000F0u
#define FULLMAG_FEM_FREQUENCY_RESPONSE_GPU_DEMAG_MODE_SHIFT 4u
#define FULLMAG_FEM_FREQUENCY_RESPONSE_GPU_DEMAG_MODE_UNSPECIFIED 0u
#define FULLMAG_FEM_FREQUENCY_RESPONSE_GPU_DEMAG_MODE_DEVICE 1u
#define FULLMAG_FEM_FREQUENCY_RESPONSE_GPU_DEMAG_MODE_HYBRID_CPU_POISSON 2u

typedef struct {
    fullmag_fem_frequency_domain_status status;
    uint64_t total_frequency_count;
    uint64_t completed_frequency_count;
    uint64_t written_frequency_point_artifacts;
    char *error_message;
    char *diagnostics_json;
    char *result_json;
    char *artifact_manifest_path;
} fullmag_fem_frequency_domain_solve_result;

#define FULLMAG_FEM_FREQUENCY_DOMAIN_LEGACY_ABI_VERSION 12u
#define FULLMAG_FEM_FREQUENCY_DOMAIN_PRIOR_ABI_VERSION 13u
#define FULLMAG_FEM_FREQUENCY_DOMAIN_PREVIOUS_ABI_VERSION 14u
#define FULLMAG_FEM_FREQUENCY_DOMAIN_V15_ABI_VERSION 15u
#define FULLMAG_FEM_FREQUENCY_DOMAIN_V16_ABI_VERSION 16u
#define FULLMAG_FEM_FREQUENCY_DOMAIN_V17_ABI_VERSION 17u
#define FULLMAG_FEM_FREQUENCY_DOMAIN_V18_ABI_VERSION 18u
#define FULLMAG_FEM_FREQUENCY_DOMAIN_ABI_VERSION 19u
#define FULLMAG_FEM_FREQUENCY_DOMAIN_RESULT_ABI_VERSION 18u
#define FULLMAG_FEM_FREQUENCY_DOMAIN_RESULT_V20_ABI_VERSION 20u
#define FULLMAG_FEM_MODAL_GPU_ATTESTATION_V1_ABI_VERSION 1u

typedef enum {
    FULLMAG_FEM_FD_OK = 0,
    FULLMAG_FEM_FD_UNAVAILABLE = 1,
    FULLMAG_FEM_FD_VALIDATION_ERROR = 2,
    FULLMAG_FEM_FD_OPERATOR_ERROR = 3,
    FULLMAG_FEM_FD_SOLVE_ERROR = 4,
    FULLMAG_FEM_FD_ARTIFACT_ERROR = 5,
    FULLMAG_FEM_FD_INTERRUPTED = 6,
} FullmagFemFrequencyDomainStatus;

typedef enum {
    FULLMAG_FEM_MODAL_GPU_MEASUREMENT_UNSPECIFIED = 0,
    FULLMAG_FEM_MODAL_GPU_MEASUREMENT_MEASURED = 1,
    FULLMAG_FEM_MODAL_GPU_MEASUREMENT_UNAVAILABLE = 2,
    FULLMAG_FEM_MODAL_GPU_MEASUREMENT_FAILED = 3,
} FullmagFemModalGpuMeasurementState;

typedef enum {
    FULLMAG_FEM_MODAL_GPU_FALLBACK_UNSPECIFIED = 0,
    FULLMAG_FEM_MODAL_GPU_FALLBACK_NONE = 1,
    FULLMAG_FEM_MODAL_GPU_FALLBACK_ATTEMPTED = 2,
} FullmagFemModalGpuFallbackState;

typedef enum {
    FULLMAG_FEM_MODAL_OPERATOR_UNSPECIFIED = 0,
    FULLMAG_FEM_MODAL_OPERATOR_MATRIX_FREE_SCHUR_CUDA = 1,
    FULLMAG_FEM_MODAL_OPERATOR_MATERIALIZED_VALIDATION_CUDA = 2,
    FULLMAG_FEM_MODAL_OPERATOR_AUGMENTED_ROBIN_CUDSS_CUDA = 3,
    FULLMAG_FEM_MODAL_OPERATOR_AUGMENTED_FLOQUET_CUDSS_CUDA = 4,
} FullmagFemModalOperatorKind;

typedef enum {
    FULLMAG_FEM_MODAL_HYPRE_MEMORY_UNSPECIFIED = 0,
    FULLMAG_FEM_MODAL_HYPRE_MEMORY_HOST = 1,
    FULLMAG_FEM_MODAL_HYPRE_MEMORY_DEVICE = 2,
    FULLMAG_FEM_MODAL_HYPRE_MEMORY_UNIFIED = 3,
} FullmagFemModalHypreMemoryLocation;

typedef enum {
    FULLMAG_FEM_MODAL_HYPRE_EXEC_UNSPECIFIED = 0,
    FULLMAG_FEM_MODAL_HYPRE_EXEC_HOST = 1,
    FULLMAG_FEM_MODAL_HYPRE_EXEC_DEVICE = 2,
} FullmagFemModalHypreExecutionPolicy;

#define FULLMAG_FEM_MODAL_GPU_COVERAGE_SETUP UINT64_C(1)
#define FULLMAG_FEM_MODAL_GPU_COVERAGE_FULLMAG_HOT_LOOP UINT64_C(2)
#define FULLMAG_FEM_MODAL_GPU_COVERAGE_OBJECT_GRAPH UINT64_C(4)
#define FULLMAG_FEM_MODAL_GPU_COVERAGE_SCALAR_TELEMETRY UINT64_C(8)
#define FULLMAG_FEM_MODAL_GPU_COVERAGE_EXPORT UINT64_C(16)

typedef struct {
    uint32_t abi_version;
    const char *mesh_asset_id;
    const char *equilibrium_source_kind;
    double gamma_rad_s_T;
    double mu0_T_m_A;
    double alpha;
    int include_exchange;
    int include_demag;
    const char *demag_realization;
    const char *damping_policy;
    const char *spin_wave_bc_kind;
    const double *k_vector_rad_m;
    int k_vector_len;
    const char *operator_diagnostics_json;
} FullmagFemLinearizedOperatorRequest;

typedef struct {
    uint64_t row_count;
    uint64_t column_count;
    const uint32_t *row_offsets;
    uint64_t row_offsets_len;
    const uint32_t *column_indices;
    uint64_t column_indices_len;
    const double *values;
    uint64_t values_len;
} FullmagFemCsrMatrixView;

/*
 * Append-only v6 periodic certificate handoff used by the shared-domain
 * modal boundary.  These records intentionally use fixed-width integer
 * fields and pointers only; the C++ verifier converts them to its
 * backend-neutral MeshSymmetryCertificateV6* model before any MFEM assembly.
 */
typedef struct {
    uint64_t source_node;
    uint64_t destination_node;
    uint32_t axis_mask;
    uint32_t kind;
} FullmagFemModalCertificateV6Relation;

typedef struct {
    uint32_t region_id;
    uint32_t part_role;
} FullmagFemModalCertificateV6RegionRole;

typedef struct {
    uint64_t canonical_class_id;
    uint64_t member_count;
    const char *sha256;
} FullmagFemModalCertificateV6ClassDigest;

typedef struct {
    uint32_t view_kind;
    uint32_t part_role;
    const char *part_identity;
    const char *topology_fingerprint;
    uint64_t node_count;
    const uint32_t *region_ids;
    const uint32_t *boundary_axis_masks;
    const FullmagFemModalCertificateV6RegionRole *region_roles;
    uint64_t region_role_count;
    const FullmagFemModalCertificateV6Relation *generator_relations;
    uint64_t generator_relation_count;
    const FullmagFemModalCertificateV6Relation *closure_relations;
    uint64_t closure_relation_count;
    uint8_t require_complete_closure;
    const uint64_t *expected_class_ids;
    uint64_t expected_class_id_count;
    const FullmagFemModalCertificateV6ClassDigest *expected_class_digests;
    uint64_t expected_class_digest_count;
} FullmagFemModalCertificateV6View;

typedef struct {
    const char *schema_version;
    FullmagFemModalCertificateV6View mesh_magnetic;
    FullmagFemModalCertificateV6View payload_magnetic;
    FullmagFemModalCertificateV6View mesh_scalar;
    FullmagFemModalCertificateV6View payload_scalar;
} FullmagFemModalCertificateV6BindingRequest;

/*
 * Append-only backend-neutral physical handoff for the native modal
 * linearization.  This descriptor names the accepted state and term views;
 * it deliberately does not carry a preassembled A_qq matrix or solver/UI
 * policy.  ABI v18 producers must provide the complete v1 descriptor.
 */
#define FULLMAG_FEM_MODAL_LINEARIZATION_DESCRIPTOR_V1_ABI_VERSION 1u
#define FULLMAG_FEM_MODAL_LINEARIZATION_DESCRIPTOR_SCHEMA \
    "modal_linearization_descriptor.v1"
#define FULLMAG_FEM_MODAL_EXCHANGE_MATERIAL_VIEW_V1_ABI_VERSION 1u
#define FULLMAG_FEM_MODAL_EXCHANGE_MATERIAL_VIEW_SCHEMA \
    "modal_exchange_material_view.v1"
#define FULLMAG_FEM_MODAL_EXCHANGE_MATERIAL_KIND_AEX 1u
#define FULLMAG_FEM_MODAL_LINEARIZATION_TERM_EXCHANGE (1u << 0)
#define FULLMAG_FEM_MODAL_LINEARIZATION_TERM_FIELD (1u << 1)
#define FULLMAG_FEM_MODAL_LINEARIZATION_TERM_ANISOTROPY (1u << 2)
#define FULLMAG_FEM_MODAL_LINEARIZATION_TERM_DMI (1u << 3)
#define FULLMAG_FEM_MODAL_LINEARIZATION_TERM_DEMAG (1u << 4)
/* Bits 5..8 are reserved by native/include/fullmag_fem_mtj_eigen.h
 * (FULLMAG_FEM_MODAL_LINEARIZATION_MTJ_SURFACE_TERMS). */
#define FULLMAG_FEM_MODAL_LINEARIZATION_TERM_SURFACE_ANISOTROPY (1u << 9)
#define FULLMAG_FEM_MODAL_LINEARIZATION_TERM_IEC (1u << 10)
#define FULLMAG_FEM_MODAL_LINEARIZATION_TERM_DAMPING (1u << 11)

#define FULLMAG_FEM_MODAL_INTERACTIONS_EXTENSION_V1_ABI_VERSION 1u
#define FULLMAG_FEM_MODAL_INTERACTIONS_EXTENSION_V1_SCHEMA \
    "modal_interactions_extension.v1"

#define FULLMAG_FEM_MODAL_INTERACTIONS_FLAG_LOCAL_ROBIN (1u << 0)
#define FULLMAG_FEM_MODAL_INTERACTIONS_FLAG_HAS_ROBIN_ORIGIN (1u << 1)
#define FULLMAG_FEM_MODAL_INTERACTIONS_FLAG_DAMPING_PERTURBATIVE_FIRST_ORDER (1u << 2)
#define FULLMAG_FEM_MODAL_INTERACTIONS_FLAG_ENFORCE_STATIC_DEMAG_P1_TORQUE (1u << 3)
#define FULLMAG_FEM_MODAL_INTERACTIONS_FLAG_CONSISTENT_STATIC_EXCHANGE (1u << 4)
#define FULLMAG_FEM_MODAL_INTERACTIONS_FLAG_DTN_ROBIN_STATIC_PURE_NEUMANN (1u << 5)
#define FULLMAG_FEM_MODAL_INTERACTIONS_FLAG_POTENTIAL_ORDER_P2 (1u << 6)
#define FULLMAG_FEM_MODAL_INTERACTIONS_FLAG_POTENTIAL_ORDER_P1 (1u << 7)
#define FULLMAG_FEM_MODAL_INTERACTIONS_FLAG_LUMPED_NODAL_LLG (1u << 8)

typedef struct {
    uint32_t node_a;
    uint32_t node_b;
    double area_m2;
    double j1_j_per_m2;
    double j2_j_per_m2;
} FullmagFemModalIecPair;

/*
 * Optional append-only physical interactions & boundary extension carried by
 * FullmagFemModalSharedDomainPayload.interactions_extension.  All fields are
 * naturally aligned with zero implicit padding.
 */
typedef struct {
    uint32_t abi_version;
    uint32_t flags;
    uint64_t struct_size;
    const char *schema_version;

    /* Spatial exchange stiffness A_ex(r) [J/m]; overrides scalar exchange_material_view when non-null. */
    const double *exchange_stiffness_per_node_j_per_m;
    uint64_t exchange_stiffness_per_node_count;

    /* Full uniaxial anisotropy: e_u = -Ku1*(m.u)^2 - Ku2*(m.u)^4 [J/m^3].
       When active, takes precedence over legacy descriptor.uniaxial_anisotropy_field_a_per_m. */
    double uniform_ku1_j_per_m3;
    double uniform_ku2_j_per_m3;
    const double *ku1_per_node_j_per_m3;
    uint64_t ku1_per_node_count;
    const double *ku2_per_node_j_per_m3;
    uint64_t ku2_per_node_count;
    double uniform_uniaxial_axis_xyz[3];
    const double *uniaxial_axis_per_node_xyz;
    uint64_t uniaxial_axis_per_node_xyz_count;

    /* Full cubic anisotropy: e_c = Kc1*sigma + Kc2*m1^2*m2^2*m3^2 + Kc3*sigma^2 [J/m^3]. */
    double uniform_kc1_j_per_m3;
    double uniform_kc2_j_per_m3;
    double uniform_kc3_j_per_m3;
    const double *kc1_per_node_j_per_m3;
    uint64_t kc1_per_node_count;
    const double *kc2_per_node_j_per_m3;
    uint64_t kc2_per_node_count;
    const double *kc3_per_node_j_per_m3;
    uint64_t kc3_per_node_count;
    double cubic_axis1_xyz[3];
    double cubic_axis2_xyz[3];

    /* Bulk, interfacial, and rotated-interfacial DMI [J/m^2].
       Assembled as real symmetric full-domain weak form so Bloch projection
       C_q(k)^H A_qq^DMI C_q(k) stays strictly Hermitian for CPU LDLT and GPU cuDSS. */
    double uniform_interfacial_dmi_j_per_m2;
    double uniform_bulk_dmi_j_per_m2;
    double uniform_rotated_interfacial_dmi_j_per_m2;
    double dmi_interface_normal_xyz[3];
    const double *interfacial_dmi_per_node_j_per_m2;
    uint64_t interfacial_dmi_per_node_count;
    const double *bulk_dmi_per_node_j_per_m2;
    uint64_t bulk_dmi_per_node_count;

    /* Surface anisotropy Ks [J/m^2]: E_s = -int_{Gamma_FM} Ks*(m.u_s)^2 dS.
       Zero axis vector selects local outward FM boundary face normal;
       marker == 0 applies to all non-periodic FM-to-air / FM exterior faces. */
    double surface_anisotropy_ks_j_per_m2;
    double surface_anisotropy_axis_xyz[3];
    uint32_t surface_anisotropy_boundary_marker;
    uint32_t reserved0;

    /* Optional IEC / RKKY bilinear+biquadratic interface pairs. */
    const FullmagFemModalIecPair *iec_pairs;
    uint64_t iec_pair_count;

    /* Optional local dipole Robin origin [m] (when FLAG_HAS_ROBIN_ORIGIN set). */
    double robin_origin_xyz[3];

    /* Optional static demag P1 transverse torque check threshold [A/m].
       When <= 0.0 and FLAG_ENFORCE_STATIC_DEMAG_P1_TORQUE is set, defaults
       to payload.acceptance_threshold. */
    double static_demag_p1_transverse_torque_tolerance_a_per_m;
} FullmagFemModalInteractionsExtensionV1;

typedef struct {
    uint32_t abi_version;
    uint32_t reserved0;
    uint64_t struct_size;
    const char *schema_version;
    uint64_t node_count;
    uint64_t tangent_dof_count;
    const char *coordinate_unit;
    const char *magnetisation_unit;
    const char *time_unit;
    const char *frequency_unit;
    const char *angular_frequency_unit;
    const char *linearization_state_digest;
    const char *equilibrium_digest;
    const char *exchange_term_digest;
    const char *field_term_digest;
    const char *anisotropy_term_digest;
    const char *dmi_term_digest;
    const char *demag_term_digest;
    const char *operator_input_digest;
    const char *demag_provider_signature;
    uint32_t term_presence_mask;
    uint32_t reserved_contract_flags;
    const double *tangent_frame_xyz;
    uint64_t tangent_frame_xyz_count;
    const double *equilibrium_m0_xyz;
    uint64_t equilibrium_m0_xyz_count;
    const double *effective_field_h_eff0_xyz;
    uint64_t effective_field_h_eff0_xyz_count;
    const double *external_field_h_ext0_xyz;
    uint64_t external_field_h_ext0_xyz_count;
    const double *alpha_per_node;
    uint64_t alpha_per_node_count;
    const double *uniaxial_axis_xyz;
    uint64_t uniaxial_axis_xyz_count;
    const double *uniaxial_anisotropy_field_a_per_m;
    uint64_t uniaxial_anisotropy_field_count;
    const double *saturation_magnetisation_a_per_m;
    uint64_t saturation_magnetisation_count;
    double uniform_saturation_magnetisation_a_per_m;
    const fullmag_fem_frequency_domain_exchange_edge *exchange_edges;
    uint64_t exchange_edge_count;
    const fullmag_fem_frequency_domain_dmi_element *dmi_elements;
    uint64_t dmi_element_count;
    const double *dmi_lumped_mass;
    uint64_t dmi_lumped_mass_count;
    const double *dmi_ms_field;
    uint64_t dmi_ms_field_count;
    double dmi_uniform_ms;
} FullmagFemModalLinearizationDescriptor;

/*
 * Append-only scalar material carrier for the v18 modal shared-domain path.
 * It carries no node endpoints: native MFEM assembly owns topology and
 * quadrature.  The older exchange_edges view remains validation-only
 * compatibility until producers publish this sidecar.
 */
typedef struct {
    uint32_t abi_version;
    uint32_t reserved0;
    uint64_t struct_size;
    const char *schema_version;
    uint32_t material_kind;
    uint32_t reserved1;
    double exchange_stiffness_j_per_m;
} FullmagFemModalExchangeMaterialView;

/*
 * Versioned native modal payload for the physical shared-domain Poisson
 * airbox lane.  The payload is append-only and is referenced by the modal
 * request; all pointed-to storage remains owned by the caller for the
 * duration of fullmag_fem_modal_eigen_solve().
 */
typedef struct {
    uint32_t abi_version;
    /* The payload prefix must cover each identity field consumed by the
       requested modal ABI before any pointed-to tail is dereferenced. */
    uint32_t struct_size;
    const fullmag_fem_mesh_desc *mesh;
    const double *equilibrium_m0_xyz;
    uint64_t equilibrium_m0_xyz_count;
    const double *saturation_magnetisation_a_per_m;
    uint64_t saturation_magnetisation_count;
    double uniform_saturation_magnetisation_a_per_m;
    double gamma0_m_per_a_s;
    FullmagFemCsrMatrixView magnetic_a_qq_csr;
    const uint32_t *scalar_reduced_node;
    uint64_t scalar_reduced_node_count;
    const uint32_t *magnetic_reduced_node;
    uint64_t magnetic_reduced_node_count;
    uint64_t magnetic_pair_count;
    uint64_t airbox_pair_count;
    const char *boundary_kind;
    double robin_beta;
    uint32_t boundary_marker;
    const char *equilibrium_digest;
    const char *mesh_certificate_digest;
    const char *mesh_certificate_schema;
    /* v15: exact accepted LinearizationState.v6 identity. */
    const char *linearization_state_digest;
    /* v16: accepted equilibrium fields consumed by native linearization. */
    const double *linearization_m0_xyz;
    uint64_t linearization_m0_xyz_count;
    const double *linearization_h_eff0_xyz;
    uint64_t linearization_h_eff0_xyz_count;
    const double *linearization_h_demag0_xyz;
    uint64_t linearization_h_demag0_xyz_count;
    const double *linearization_phi0;
    uint64_t linearization_phi0_count;
    const char *equilibrium_id;
    const char *mesh_snapshot_id;
    const char *material_snapshot_id;
    const char *physics_snapshot_id;
    const char *boundary_snapshot_id;
    const char *producer_run_id;
    const char *equilibrium_content_sha256;
    const char *demag_model;
    double m0_norm_tolerance;
    /* Frozen v16 field retained only to preserve the historical ABI prefix.
       ABI v19 producers set it to zero and native code never treats it as an
       equilibrium-acceptance threshold. */
    double equilibrium_torque_relative_tolerance;
    /* v16 append-only certificate binding.  Every identity is required by
       the modal boundary before the payload may enter a shared-domain solve. */
    const char *mesh_certificate_map_binding_digest;
    const char *boundary_gauge_digest;
    uint64_t bias_field_sample_index;
    const char *bias_field_sample_id;
    const char *bias_field_sample_signature;
    const char *magnetic_part_identity;
    const char *airbox_part_identity;
    /* v17: canonical certificate preimage binding.  These fields are
       append-only and may only be read when struct_size covers this tail. */
    const char *mesh_generation_identity;
    const char *canonical_preimage;
    uint64_t canonical_preimage_len;
    const char *canonical_preimage_sha256;
    const char *magnetic_class_digest_sha256;
    const char *scalar_class_digest_sha256;
    uint32_t certificate_binding_status;
    const char *certificate_binding_reason;
    /* Append-only v6 relation views.  The modal boundary must reject a
       payload whose prefix does not cover this pointer or whose views cannot
       be verified against the canonical binding digest. */
    const FullmagFemModalCertificateV6BindingRequest *certificate_binding_v6;
    /* v18: backend-neutral physical linearization descriptor. */
    const FullmagFemModalLinearizationDescriptor *linearization_descriptor;
    /* v18 append-only scalar material carrier for native exchange. */
    const FullmagFemModalExchangeMaterialView *exchange_material_view;
    /* v19: immutable user-owned relaxation acceptance certificate. */
    const char *acceptance_criterion;
    const char *acceptance_metric_kind;
    const char *acceptance_unit;
    double acceptance_metric_value;
    double acceptance_threshold;
    const char *acceptance_certificate_sha256;
    /* Append-only optional full-interactions & boundary extension.  May only be
       dereferenced when struct_size covers this field and the pointer is non-null. */
    const FullmagFemModalInteractionsExtensionV1 *interactions_extension;
} FullmagFemModalSharedDomainPayload;

typedef struct {
    uint32_t abi_version;
    FullmagFemLinearizedOperatorRequest operator_request;
    int requested_mode_count;
    const char *target_kind;
    double target_frequency_hz;
    double frequency_min_hz;
    double frequency_max_hz;
    double residual_tolerance;
    int max_outer_iterations;
    int max_linear_iterations;
    const char *output_directory;
    int write_partial_artifacts;
    int completeness_policy;
    int eigensolver_family;
    fullmag_fem_modal_spectral_transform_kind spectral_transform_kind;
    void *cancel_user_data;
    int (*cancel_requested)(void *user_data);
    void *progress_user_data;
    void (*progress_callback)(void *user_data, const char *progress_json);
    int tiny_validation_enabled;
    uint64_t tiny_validation_tangent_dof_count;
    const double *tiny_validation_stiffness_matrix_row_major;
    const double *tiny_validation_mass_matrix_row_major;
    const double *tiny_validation_stiffness_diagonal;
    const double *tiny_validation_mass_diagonal;
    int mfem_operator_enabled;
    uint64_t mfem_tangent_dof_count;
    const double *mfem_stiffness_matrix_row_major;
    const double *mfem_gyrotropic_matrix_row_major;
    const double *mfem_mass_matrix_row_major;
    const char *mfem_linearized_pencil_dependency_digest;
    double mfem_linearized_pencil_gamma0_m_per_a_s;
    int mfem_sparse_operator_enabled;
    FullmagFemCsrMatrixView mfem_sparse_stiffness_csr;
    FullmagFemCsrMatrixView mfem_sparse_gyrotropic_csr;
    FullmagFemCsrMatrixView mfem_sparse_mass_csr;
    int has_floquet_k_vector;
    double floquet_k_vector_rad_per_m[3];
    fullmag_fem_frequency_domain_phase_convention phase_convention;
    const fullmag_fem_frequency_domain_floquet_periodic_pair *mfem_floquet_periodic_pairs;
    uint64_t mfem_floquet_periodic_pair_count;
    int poisson_airbox_block_enabled;
    uint64_t poisson_airbox_q_dof_count;
    uint64_t poisson_airbox_phi_dof_count;
    FullmagFemCsrMatrixView poisson_airbox_a_qq_csr;
    FullmagFemCsrMatrixView poisson_airbox_a_qphi_csr;
    FullmagFemCsrMatrixView poisson_airbox_a_phiq_csr;
    FullmagFemCsrMatrixView poisson_airbox_a_phiphi_csr;
    FullmagFemCsrMatrixView poisson_airbox_b_qq_csr;
    const double *poisson_airbox_phi_mean_weights;
    uint64_t poisson_airbox_phi_mean_weights_count;
    double poisson_airbox_target_frequency_hz;
    double poisson_airbox_expected_reference_frequency_hz;
    const char *poisson_airbox_periodic_mesh_certificate_schema;
    uint64_t poisson_airbox_magnetic_pair_count;
    uint64_t poisson_airbox_airbox_pair_count;
    int poisson_airbox_shift_invert_action_enabled;
    int poisson_airbox_shift_invert_action_device;
    double poisson_airbox_shift_sigma_real;
    double poisson_airbox_shift_sigma_imag;
    const double *poisson_airbox_shift_action_vector_real;
    const double *poisson_airbox_shift_action_vector_imag;
    uint64_t poisson_airbox_shift_action_vector_count;
    const char *poisson_airbox_outer_boundary_kind;
    double poisson_airbox_robin_beta;
    const char *poisson_airbox_gauge_policy;
    const char *poisson_airbox_gauge_reason;
    const char *poisson_airbox_assembly_kind;
    const double *dynamic_demag_k_tangent_matrix_row_major;
    uint64_t dynamic_demag_k_tangent_matrix_value_count;
    /* v15+ append-only tail gate.  A known ABI version at or above v15
       requires this byte count to cover every field consumed by that version;
       callers must not rely on an implicit full-size default. */
    uint64_t struct_size;
    fullmag_fem_modal_execution_target execution_target;
    fullmag_fem_modal_scalar_representation scalar_representation;
    fullmag_fem_modal_result_field_representation result_field_representation;
    uint32_t reserved_modal_contract_flags;
    const FullmagFemModalSharedDomainPayload *shared_domain_payload;
    /* v17: producer expectations for the canonical certificate binding. */
    const char *mesh_generation_identity;
    const char *canonical_preimage_sha256;
} FullmagFemModalEigenRequest;

typedef struct {
    uint32_t abi_version;
    FullmagFemLinearizedOperatorRequest operator_request;
    const double *frequencies_hz;
    int frequency_count;
    const double *excitation_field_A_m;
    int excitation_field_len;
    double excitation_phase_rad;
    double residual_tolerance;
    int max_linear_iterations;
    const char *output_directory;
    int write_partial_artifacts;
    void *cancel_user_data;
    int (*cancel_requested)(void *user_data);
    void *progress_user_data;
    void (*progress_callback)(void *user_data, const char *progress_json);
} FullmagFemDrivenResponseRequest;

typedef struct {
    double real;
    double imag;
} FullmagFemComplex64;

typedef struct {
    uint32_t abi_version;
    FullmagFemFrequencyDomainStatus status;
    char *error_message;
    char *diagnostics_json;
    char *result_json;
    char *artifact_manifest_path;
    uint64_t mode_count;
    uint64_t q_dof_count;
    uint64_t phi_dof_count;
    uint64_t mode_lambda_count;
    uint64_t mode_q_complex_count;
    uint64_t mode_phi_complex_count;
    uint64_t mode_delta_m_xyz_complex_count;
    uint64_t mode_residual_count;
    uint64_t mode_cluster_id_count;
    FullmagFemComplex64 *mode_lambda;
    FullmagFemComplex64 *mode_q_complex;
    FullmagFemComplex64 *mode_phi_complex;
    FullmagFemComplex64 *mode_delta_m_xyz_complex;
    double *mode_residuals;
    uint64_t *mode_cluster_ids;
    fullmag_fem_modal_execution_target resolved_execution_target;
    fullmag_fem_modal_scalar_representation resolved_scalar_representation;
    fullmag_fem_modal_spectral_transform_kind resolved_spectral_transform_kind;
    uint32_t result_flags;
    uint64_t struct_size;
    /* v16 append-only executed-path provenance. */
    uint32_t resolved_fallback_state;
    char *resolved_engine_id;
    char *resolved_fallback_reason;
    /* v17: resolved canonical certificate binding provenance. */
    char *resolved_canonical_preimage_sha256;
    uint32_t resolved_certificate_binding_status;
    char *resolved_certificate_binding_reason;
} FullmagFemFrequencyDomainResult;

/* Caller-sized GPU execution evidence. V1 is deliberately complete-prefix:
   readers reject a shorter record before dereferencing any tail field. */
typedef struct {
    uint32_t abi_version;
    uint32_t struct_size;
    uint32_t measurement_state;
    uint32_t fallback_state;
    uint64_t measurement_coverage_flags;
    uint32_t device_residency_verified;
    uint32_t production_shared_domain;
    uint32_t validation_only;
    uint32_t operator_kind;
    uint32_t hypre_memory_location;
    uint32_t hypre_execution_policy;
    uint32_t compute_capability_major;
    uint32_t compute_capability_minor;
    uint32_t cuda_driver_version;
    uint32_t cuda_runtime_version;
    char *device_name;
    char *mfem_version;
    char *hypre_version;
    char *petsc_version;
    char *slepc_version;
    char *petsc_vec_type;
    char *petsc_matrix_type;
    char *matshell_vec_type;
    char *slepc_bv_type;
    char *eps_type;
    char *st_type;
    char *ksp_type;
    char *poisson_pc_type;
    char *shift_pc_type;
    char *last_invalidation_reason;
    uint8_t device_uuid[16];
    uint8_t object_graph_sha256[32];
    uint8_t native_trace_sha256[32];
    uint8_t source_snapshot_sha256[32];
    uint8_t runtime_manifest_sha256[32];
    uint8_t mesh_identity_sha256[32];
    uint8_t equilibrium_sha256[32];
    uint8_t certificate_sha256[32];
    uint8_t linearization_sha256[32];
    uint8_t material_sha256[32];
    uint8_t physics_sha256[32];
    uint8_t boundary_sha256[32];
    uint8_t gauge_sha256[32];
    uint8_t operator_terms_sha256[32];
    uint8_t solver_policy_sha256[32];
    uint8_t operator_key_sha256[32];
    uint8_t target_key_sha256[32];
    uint8_t session_context_sha256[32];
    uint64_t setup_h2d_count;
    uint64_t setup_h2d_bytes;
    uint64_t hot_loop_computational_h2d_count;
    uint64_t hot_loop_computational_h2d_bytes;
    uint64_t hot_loop_computational_d2h_count;
    uint64_t hot_loop_computational_d2h_bytes;
    uint64_t hot_loop_scalar_telemetry_d2h_count;
    uint64_t hot_loop_scalar_telemetry_d2h_bytes;
    uint64_t hot_loop_full_vector_crossings;
    uint64_t hot_loop_computational_host_syncs;
    uint64_t hot_loop_scalar_telemetry_syncs;
    uint64_t hot_loop_allocations;
    uint64_t export_d2h_count;
    uint64_t export_d2h_bytes;
    uint64_t device_memory_baseline_bytes;
    uint64_t device_memory_peak_bytes;
    uint64_t device_memory_final_bytes;
    uint64_t operator_dimension;
    uint64_t operator_apply_count;
    uint64_t poisson_solve_count;
    uint64_t poisson_iteration_count;
    uint64_t eps_iteration_count;
    uint64_t eps_restart_count;
    int64_t eps_converged_reason;
    uint64_t operator_state_generation;
    uint64_t target_state_generation;
    uint64_t operator_reuse_count;
    uint64_t target_rebuild_count;
    uint64_t invalidation_flags;
} FullmagFemModalGpuAttestationV1;

typedef struct {
    uint32_t abi_version;
    uint32_t struct_size;
    FullmagFemFrequencyDomainResult scientific_result_v18;
    FullmagFemModalGpuAttestationV1 *gpu_attestation;
} FullmagFemFrequencyDomainResultV20;

#define FULLMAG_FEM_MODAL_GPU_ATTESTATION_V1_FIELD_LIST(X) \
    X(abi_version) X(struct_size) X(measurement_state) X(fallback_state) \
    X(measurement_coverage_flags) X(device_residency_verified) \
    X(production_shared_domain) X(validation_only) X(operator_kind) \
    X(hypre_memory_location) X(hypre_execution_policy) \
    X(compute_capability_major) X(compute_capability_minor) \
    X(cuda_driver_version) X(cuda_runtime_version) X(device_name) \
    X(mfem_version) X(hypre_version) X(petsc_version) X(slepc_version) \
    X(petsc_vec_type) X(petsc_matrix_type) X(matshell_vec_type) \
    X(slepc_bv_type) X(eps_type) X(st_type) X(ksp_type) X(poisson_pc_type) \
    X(shift_pc_type) X(last_invalidation_reason) X(device_uuid) \
    X(object_graph_sha256) X(native_trace_sha256) X(source_snapshot_sha256) \
    X(runtime_manifest_sha256) X(mesh_identity_sha256) X(equilibrium_sha256) \
    X(certificate_sha256) X(linearization_sha256) X(material_sha256) \
    X(physics_sha256) X(boundary_sha256) X(gauge_sha256) \
    X(operator_terms_sha256) X(solver_policy_sha256) X(operator_key_sha256) \
    X(target_key_sha256) X(session_context_sha256) X(setup_h2d_count) \
    X(setup_h2d_bytes) X(hot_loop_computational_h2d_count) \
    X(hot_loop_computational_h2d_bytes) X(hot_loop_computational_d2h_count) \
    X(hot_loop_computational_d2h_bytes) X(hot_loop_scalar_telemetry_d2h_count) \
    X(hot_loop_scalar_telemetry_d2h_bytes) X(hot_loop_full_vector_crossings) \
    X(hot_loop_computational_host_syncs) X(hot_loop_scalar_telemetry_syncs) \
    X(hot_loop_allocations) X(export_d2h_count) X(export_d2h_bytes) \
    X(device_memory_baseline_bytes) X(device_memory_peak_bytes) \
    X(device_memory_final_bytes) X(operator_dimension) X(operator_apply_count) \
    X(poisson_solve_count) X(poisson_iteration_count) X(eps_iteration_count) \
    X(eps_restart_count) X(eps_converged_reason) X(operator_state_generation) \
    X(target_state_generation) X(operator_reuse_count) X(target_rebuild_count) \
    X(invalidation_flags)

#define FULLMAG_FEM_MODAL_GPU_ATTESTATION_V1_COUNT_ONE(member) + 1u
#define FULLMAG_FEM_MODAL_GPU_ATTESTATION_V1_FIELD_COUNT \
    (0u FULLMAG_FEM_MODAL_GPU_ATTESTATION_V1_FIELD_LIST( \
        FULLMAG_FEM_MODAL_GPU_ATTESTATION_V1_COUNT_ONE))

typedef enum {
    FULLMAG_FEM_MODAL_CERTIFICATE_BINDING_UNSPECIFIED = 0,
    FULLMAG_FEM_MODAL_CERTIFICATE_BINDING_ACCEPTED = 1,
    FULLMAG_FEM_MODAL_CERTIFICATE_BINDING_UNVERIFIABLE = 2,
    FULLMAG_FEM_MODAL_CERTIFICATE_BINDING_INVALID = 3,
} fullmag_fem_modal_certificate_binding_status;

/*
 * Modal ABI manifest order.  These lists are append-only contract metadata:
 * every entry names one directly addressable public member of the matching
 * modal envelope.  `fullmag_fem_frequency_domain_abi_layout` publishes the
 * corresponding sizeof/offsetof sequence below for C++/Rust ABI checks.
 */
#define FULLMAG_FEM_MODAL_LINEARIZED_OPERATOR_REQUEST_FIELD_LIST(X) \
    X(abi_version) \
    X(mesh_asset_id) \
    X(equilibrium_source_kind) \
    X(gamma_rad_s_T) \
    X(mu0_T_m_A) \
    X(alpha) \
    X(include_exchange) \
    X(include_demag) \
    X(demag_realization) \
    X(damping_policy) \
    X(spin_wave_bc_kind) \
    X(k_vector_rad_m) \
    X(k_vector_len) \
    X(operator_diagnostics_json)

#define FULLMAG_FEM_MODAL_EIGEN_REQUEST_FIELD_LIST(X) \
    X(abi_version) \
    X(operator_request) \
    X(requested_mode_count) \
    X(target_kind) \
    X(target_frequency_hz) \
    X(frequency_min_hz) \
    X(frequency_max_hz) \
    X(residual_tolerance) \
    X(max_outer_iterations) \
    X(max_linear_iterations) \
    X(output_directory) \
    X(write_partial_artifacts) \
    X(completeness_policy) \
    X(eigensolver_family) \
    X(spectral_transform_kind) \
    X(cancel_user_data) \
    X(cancel_requested) \
    X(progress_user_data) \
    X(progress_callback) \
    X(tiny_validation_enabled) \
    X(tiny_validation_tangent_dof_count) \
    X(tiny_validation_stiffness_matrix_row_major) \
    X(tiny_validation_mass_matrix_row_major) \
    X(tiny_validation_stiffness_diagonal) \
    X(tiny_validation_mass_diagonal) \
    X(mfem_operator_enabled) \
    X(mfem_tangent_dof_count) \
    X(mfem_stiffness_matrix_row_major) \
    X(mfem_gyrotropic_matrix_row_major) \
    X(mfem_mass_matrix_row_major) \
    X(mfem_linearized_pencil_dependency_digest) \
    X(mfem_linearized_pencil_gamma0_m_per_a_s) \
    X(mfem_sparse_operator_enabled) \
    X(mfem_sparse_stiffness_csr) \
    X(mfem_sparse_gyrotropic_csr) \
    X(mfem_sparse_mass_csr) \
    X(has_floquet_k_vector) \
    X(floquet_k_vector_rad_per_m) \
    X(phase_convention) \
    X(mfem_floquet_periodic_pairs) \
    X(mfem_floquet_periodic_pair_count) \
    X(poisson_airbox_block_enabled) \
    X(poisson_airbox_q_dof_count) \
    X(poisson_airbox_phi_dof_count) \
    X(poisson_airbox_a_qq_csr) \
    X(poisson_airbox_a_qphi_csr) \
    X(poisson_airbox_a_phiq_csr) \
    X(poisson_airbox_a_phiphi_csr) \
    X(poisson_airbox_b_qq_csr) \
    X(poisson_airbox_phi_mean_weights) \
    X(poisson_airbox_phi_mean_weights_count) \
    X(poisson_airbox_target_frequency_hz) \
    X(poisson_airbox_expected_reference_frequency_hz) \
    X(poisson_airbox_periodic_mesh_certificate_schema) \
    X(poisson_airbox_magnetic_pair_count) \
    X(poisson_airbox_airbox_pair_count) \
    X(poisson_airbox_shift_invert_action_enabled) \
    X(poisson_airbox_shift_invert_action_device) \
    X(poisson_airbox_shift_sigma_real) \
    X(poisson_airbox_shift_sigma_imag) \
    X(poisson_airbox_shift_action_vector_real) \
    X(poisson_airbox_shift_action_vector_imag) \
    X(poisson_airbox_shift_action_vector_count) \
    X(poisson_airbox_outer_boundary_kind) \
    X(poisson_airbox_robin_beta) \
    X(poisson_airbox_gauge_policy) \
    X(poisson_airbox_gauge_reason) \
    X(poisson_airbox_assembly_kind) \
    X(dynamic_demag_k_tangent_matrix_row_major) \
    X(dynamic_demag_k_tangent_matrix_value_count) \
    X(struct_size) \
    X(execution_target) \
    X(scalar_representation) \
    X(result_field_representation) \
    X(reserved_modal_contract_flags) \
    X(shared_domain_payload) \
    X(mesh_generation_identity) \
    X(canonical_preimage_sha256)

#define FULLMAG_FEM_MODAL_SHARED_DOMAIN_PAYLOAD_FIELD_LIST(X) \
    X(abi_version) \
    X(struct_size) \
    X(mesh) \
    X(equilibrium_m0_xyz) \
    X(equilibrium_m0_xyz_count) \
    X(saturation_magnetisation_a_per_m) \
    X(saturation_magnetisation_count) \
    X(uniform_saturation_magnetisation_a_per_m) \
    X(gamma0_m_per_a_s) \
    X(magnetic_a_qq_csr) \
    X(scalar_reduced_node) \
    X(scalar_reduced_node_count) \
    X(magnetic_reduced_node) \
    X(magnetic_reduced_node_count) \
    X(magnetic_pair_count) \
    X(airbox_pair_count) \
    X(boundary_kind) \
    X(robin_beta) \
    X(boundary_marker) \
    X(equilibrium_digest) \
    X(mesh_certificate_digest) \
    X(mesh_certificate_schema) \
    X(linearization_state_digest) \
    X(linearization_m0_xyz) \
    X(linearization_m0_xyz_count) \
    X(linearization_h_eff0_xyz) \
    X(linearization_h_eff0_xyz_count) \
    X(linearization_h_demag0_xyz) \
    X(linearization_h_demag0_xyz_count) \
    X(linearization_phi0) \
    X(linearization_phi0_count) \
    X(equilibrium_id) \
    X(mesh_snapshot_id) \
    X(material_snapshot_id) \
    X(physics_snapshot_id) \
    X(boundary_snapshot_id) \
    X(producer_run_id) \
    X(equilibrium_content_sha256) \
    X(demag_model) \
    X(m0_norm_tolerance) \
    X(equilibrium_torque_relative_tolerance) \
    X(mesh_certificate_map_binding_digest) \
    X(boundary_gauge_digest) \
    X(bias_field_sample_index) \
    X(bias_field_sample_id) \
    X(bias_field_sample_signature) \
    X(magnetic_part_identity) \
    X(airbox_part_identity) \
    X(mesh_generation_identity) \
    X(canonical_preimage) \
    X(canonical_preimage_len) \
    X(canonical_preimage_sha256) \
    X(magnetic_class_digest_sha256) \
    X(scalar_class_digest_sha256) \
    X(certificate_binding_status) \
    X(certificate_binding_reason) \
    X(certificate_binding_v6)

#define FULLMAG_FEM_MODAL_FREQUENCY_DOMAIN_RESULT_FIELD_LIST(X) \
    X(abi_version) \
    X(status) \
    X(error_message) \
    X(diagnostics_json) \
    X(result_json) \
    X(artifact_manifest_path) \
    X(mode_count) \
    X(q_dof_count) \
    X(phi_dof_count) \
    X(mode_lambda_count) \
    X(mode_q_complex_count) \
    X(mode_phi_complex_count) \
    X(mode_delta_m_xyz_complex_count) \
    X(mode_residual_count) \
    X(mode_cluster_id_count) \
    X(mode_lambda) \
    X(mode_q_complex) \
    X(mode_phi_complex) \
    X(mode_delta_m_xyz_complex) \
    X(mode_residuals) \
    X(mode_cluster_ids) \
    X(resolved_execution_target) \
    X(resolved_scalar_representation) \
    X(resolved_spectral_transform_kind) \
    X(result_flags) \
    X(struct_size) \
    X(resolved_fallback_state) \
    X(resolved_engine_id) \
    X(resolved_fallback_reason) \
    X(resolved_canonical_preimage_sha256) \
    X(resolved_certificate_binding_status) \
    X(resolved_certificate_binding_reason)

#define FULLMAG_FEM_MODAL_CSR_MATRIX_VIEW_FIELD_LIST(X) \
    X(row_count) \
    X(column_count) \
    X(row_offsets) \
    X(row_offsets_len) \
    X(column_indices) \
    X(column_indices_len) \
    X(values) \
    X(values_len)

/* Nested v6 certificate records are public C ABI types as well.  Keep these
   field lists append-only so the v2 manifest can prove their cross-language
   sizeof/offsetof contract without dereferencing caller-owned arrays. */
#define FULLMAG_FEM_MODAL_CERTIFICATE_V6_RELATION_FIELD_LIST(X) \
    X(source_node) \
    X(destination_node) \
    X(axis_mask) \
    X(kind)

#define FULLMAG_FEM_MODAL_CERTIFICATE_V6_REGION_ROLE_FIELD_LIST(X) \
    X(region_id) \
    X(part_role)

#define FULLMAG_FEM_MODAL_CERTIFICATE_V6_CLASS_DIGEST_FIELD_LIST(X) \
    X(canonical_class_id) \
    X(member_count) \
    X(sha256)

#define FULLMAG_FEM_MODAL_CERTIFICATE_V6_VIEW_FIELD_LIST(X) \
    X(view_kind) \
    X(part_role) \
    X(part_identity) \
    X(topology_fingerprint) \
    X(node_count) \
    X(region_ids) \
    X(boundary_axis_masks) \
    X(region_roles) \
    X(region_role_count) \
    X(generator_relations) \
    X(generator_relation_count) \
    X(closure_relations) \
    X(closure_relation_count) \
    X(require_complete_closure) \
    X(expected_class_ids) \
    X(expected_class_id_count) \
    X(expected_class_digests) \
    X(expected_class_digest_count)

#define FULLMAG_FEM_MODAL_CERTIFICATE_V6_BINDING_REQUEST_FIELD_LIST(X) \
    X(schema_version) \
    X(mesh_magnetic) \
    X(payload_magnetic) \
    X(mesh_scalar) \
    X(payload_scalar)

#define FULLMAG_FEM_MODAL_LINEARIZATION_DESCRIPTOR_FIELD_LIST(X) \
    X(abi_version) \
    X(reserved0) \
    X(struct_size) \
    X(schema_version) \
    X(node_count) \
    X(tangent_dof_count) \
    X(coordinate_unit) \
    X(magnetisation_unit) \
    X(time_unit) \
    X(frequency_unit) \
    X(angular_frequency_unit) \
    X(linearization_state_digest) \
    X(equilibrium_digest) \
    X(exchange_term_digest) \
    X(field_term_digest) \
    X(anisotropy_term_digest) \
    X(dmi_term_digest) \
    X(demag_term_digest) \
    X(operator_input_digest) \
    X(demag_provider_signature) \
    X(term_presence_mask) \
    X(reserved_contract_flags) \
    X(tangent_frame_xyz) \
    X(tangent_frame_xyz_count) \
    X(equilibrium_m0_xyz) \
    X(equilibrium_m0_xyz_count) \
    X(effective_field_h_eff0_xyz) \
    X(effective_field_h_eff0_xyz_count) \
    X(external_field_h_ext0_xyz) \
    X(external_field_h_ext0_xyz_count) \
    X(alpha_per_node) \
    X(alpha_per_node_count) \
    X(uniaxial_axis_xyz) \
    X(uniaxial_axis_xyz_count) \
    X(uniaxial_anisotropy_field_a_per_m) \
    X(uniaxial_anisotropy_field_count) \
    X(saturation_magnetisation_a_per_m) \
    X(saturation_magnetisation_count) \
    X(uniform_saturation_magnetisation_a_per_m) \
    X(exchange_edges) \
    X(exchange_edge_count) \
    X(dmi_elements) \
    X(dmi_element_count) \
    X(dmi_lumped_mass) \
    X(dmi_lumped_mass_count) \
    X(dmi_ms_field) \
    X(dmi_ms_field_count) \
    X(dmi_uniform_ms)

#define FULLMAG_FEM_MODAL_EXCHANGE_MATERIAL_VIEW_FIELD_LIST(X) \
    X(abi_version) \
    X(reserved0) \
    X(struct_size) \
    X(schema_version) \
    X(material_kind) \
    X(reserved1) \
    X(exchange_stiffness_j_per_m)

#define FULLMAG_FEM_MODAL_IEC_PAIR_FIELD_LIST(X) \
    X(node_a) \
    X(node_b) \
    X(area_m2) \
    X(j1_j_per_m2) \
    X(j2_j_per_m2)

#define FULLMAG_FEM_MODAL_INTERACTIONS_EXTENSION_V1_FIELD_LIST(X) \
    X(abi_version) \
    X(flags) \
    X(struct_size) \
    X(schema_version) \
    X(exchange_stiffness_per_node_j_per_m) \
    X(exchange_stiffness_per_node_count) \
    X(uniform_ku1_j_per_m3) \
    X(uniform_ku2_j_per_m3) \
    X(ku1_per_node_j_per_m3) \
    X(ku1_per_node_count) \
    X(ku2_per_node_j_per_m3) \
    X(ku2_per_node_count) \
    X(uniform_uniaxial_axis_xyz) \
    X(uniaxial_axis_per_node_xyz) \
    X(uniaxial_axis_per_node_xyz_count) \
    X(uniform_kc1_j_per_m3) \
    X(uniform_kc2_j_per_m3) \
    X(uniform_kc3_j_per_m3) \
    X(kc1_per_node_j_per_m3) \
    X(kc1_per_node_count) \
    X(kc2_per_node_j_per_m3) \
    X(kc2_per_node_count) \
    X(kc3_per_node_j_per_m3) \
    X(kc3_per_node_count) \
    X(cubic_axis1_xyz) \
    X(cubic_axis2_xyz) \
    X(uniform_interfacial_dmi_j_per_m2) \
    X(uniform_bulk_dmi_j_per_m2) \
    X(uniform_rotated_interfacial_dmi_j_per_m2) \
    X(dmi_interface_normal_xyz) \
    X(interfacial_dmi_per_node_j_per_m2) \
    X(interfacial_dmi_per_node_count) \
    X(bulk_dmi_per_node_j_per_m2) \
    X(bulk_dmi_per_node_count) \
    X(surface_anisotropy_ks_j_per_m2) \
    X(surface_anisotropy_axis_xyz) \
    X(surface_anisotropy_boundary_marker) \
    X(reserved0) \
    X(iec_pairs) \
    X(iec_pair_count) \
    X(robin_origin_xyz) \
    X(static_demag_p1_transverse_torque_tolerance_a_per_m)

#define FULLMAG_FEM_ABI_FIELD_COUNT_MEMBER(name) + 1
enum {
    FULLMAG_FEM_MODAL_LINEARIZED_OPERATOR_REQUEST_FIELD_COUNT =
        0 FULLMAG_FEM_MODAL_LINEARIZED_OPERATOR_REQUEST_FIELD_LIST(FULLMAG_FEM_ABI_FIELD_COUNT_MEMBER),
    FULLMAG_FEM_MODAL_EIGEN_REQUEST_FIELD_COUNT =
        0 FULLMAG_FEM_MODAL_EIGEN_REQUEST_FIELD_LIST(FULLMAG_FEM_ABI_FIELD_COUNT_MEMBER),
    FULLMAG_FEM_MODAL_SHARED_DOMAIN_PAYLOAD_FIELD_COUNT =
        0 FULLMAG_FEM_MODAL_SHARED_DOMAIN_PAYLOAD_FIELD_LIST(FULLMAG_FEM_ABI_FIELD_COUNT_MEMBER),
    FULLMAG_FEM_MODAL_FREQUENCY_DOMAIN_RESULT_FIELD_COUNT =
        0 FULLMAG_FEM_MODAL_FREQUENCY_DOMAIN_RESULT_FIELD_LIST(FULLMAG_FEM_ABI_FIELD_COUNT_MEMBER),
    FULLMAG_FEM_MODAL_CSR_MATRIX_VIEW_FIELD_COUNT =
        0 FULLMAG_FEM_MODAL_CSR_MATRIX_VIEW_FIELD_LIST(FULLMAG_FEM_ABI_FIELD_COUNT_MEMBER),
    FULLMAG_FEM_MODAL_CERTIFICATE_V6_RELATION_FIELD_COUNT =
        0 FULLMAG_FEM_MODAL_CERTIFICATE_V6_RELATION_FIELD_LIST(FULLMAG_FEM_ABI_FIELD_COUNT_MEMBER),
    FULLMAG_FEM_MODAL_CERTIFICATE_V6_REGION_ROLE_FIELD_COUNT =
        0 FULLMAG_FEM_MODAL_CERTIFICATE_V6_REGION_ROLE_FIELD_LIST(FULLMAG_FEM_ABI_FIELD_COUNT_MEMBER),
    FULLMAG_FEM_MODAL_CERTIFICATE_V6_CLASS_DIGEST_FIELD_COUNT =
        0 FULLMAG_FEM_MODAL_CERTIFICATE_V6_CLASS_DIGEST_FIELD_LIST(FULLMAG_FEM_ABI_FIELD_COUNT_MEMBER),
    FULLMAG_FEM_MODAL_CERTIFICATE_V6_VIEW_FIELD_COUNT =
        0 FULLMAG_FEM_MODAL_CERTIFICATE_V6_VIEW_FIELD_LIST(FULLMAG_FEM_ABI_FIELD_COUNT_MEMBER),
    FULLMAG_FEM_MODAL_CERTIFICATE_V6_BINDING_REQUEST_FIELD_COUNT =
        0 FULLMAG_FEM_MODAL_CERTIFICATE_V6_BINDING_REQUEST_FIELD_LIST(FULLMAG_FEM_ABI_FIELD_COUNT_MEMBER),
    FULLMAG_FEM_MODAL_LINEARIZATION_DESCRIPTOR_FIELD_COUNT =
        0 FULLMAG_FEM_MODAL_LINEARIZATION_DESCRIPTOR_FIELD_LIST(FULLMAG_FEM_ABI_FIELD_COUNT_MEMBER),
    FULLMAG_FEM_MODAL_EXCHANGE_MATERIAL_VIEW_FIELD_COUNT =
        0 FULLMAG_FEM_MODAL_EXCHANGE_MATERIAL_VIEW_FIELD_LIST(FULLMAG_FEM_ABI_FIELD_COUNT_MEMBER),
    FULLMAG_FEM_MODAL_IEC_PAIR_FIELD_COUNT =
        0 FULLMAG_FEM_MODAL_IEC_PAIR_FIELD_LIST(FULLMAG_FEM_ABI_FIELD_COUNT_MEMBER),
    FULLMAG_FEM_MODAL_INTERACTIONS_EXTENSION_V1_FIELD_COUNT =
        0 FULLMAG_FEM_MODAL_INTERACTIONS_EXTENSION_V1_FIELD_LIST(FULLMAG_FEM_ABI_FIELD_COUNT_MEMBER),
};
#undef FULLMAG_FEM_ABI_FIELD_COUNT_MEMBER

typedef struct {
    uint64_t availability_request_size;
    uint64_t availability_request_phase_convention_offset;
    uint64_t availability_info_size;
    uint64_t availability_info_diagnostics_json_offset;
    uint64_t dependency_info_size;
    uint64_t dependency_info_modal_eigen_native_cpu_slepc_available_offset;
    uint64_t dependency_info_diagnostics_json_offset;
    uint64_t sweep_progress_size;
    uint64_t sweep_progress_progress_json_offset;
    uint64_t progress_size;
    uint64_t progress_converged_offset;
    uint64_t exchange_edge_size;
    uint64_t exchange_edge_stiffness_offset;
    uint64_t periodic_node_pair_size;
    uint64_t periodic_node_pair_node_b_offset;
    uint64_t floquet_periodic_pair_size;
    uint64_t floquet_periodic_pair_phase_rad_offset;
    uint64_t dmi_element_size;
    uint64_t dmi_element_normal_offset;
    uint64_t driven_response_request_size;
    uint64_t driven_response_request_abi_version_offset;
    uint64_t driven_response_request_struct_size_offset;
    uint64_t driven_response_request_requested_execution_lane_offset;
    uint64_t driven_response_request_progress_callback_offset;
    uint64_t driven_response_request_tiny_validation_drive_imag_offset;
    uint64_t driven_response_request_phase_convention_offset;
    uint64_t driven_response_request_drive_kind_offset;
    uint64_t driven_response_request_require_nonzero_rhs_offset;
    uint64_t driven_response_request_mfem_floquet_periodic_pair_count_offset;
    uint64_t driven_response_request_periodic_airbox_magnetostatic_periodic_node_pairs_offset;
    uint64_t driven_response_request_periodic_airbox_coupled_block_enabled_offset;
    uint64_t driven_response_request_periodic_airbox_coupled_block_apply_stiffness_offset;
    uint64_t driven_response_request_periodic_airbox_coupled_block_apply_complex_stiffness_offset;
    uint64_t driven_response_request_periodic_airbox_coupled_block_operator_user_data_offset;
    uint64_t driven_response_request_mfem_apply_demag_tangent_offset;
    uint64_t driven_response_request_mfem_demag_tangent_user_data_offset;
    uint64_t driven_response_request_mfem_demag_tangent_matrix_row_major_offset;
    uint64_t driven_response_request_solver_relative_tolerance_offset;
    uint64_t driven_response_request_solver_absolute_tolerance_offset;
    uint64_t driven_response_request_solver_max_iterations_offset;
    uint64_t driven_response_request_solver_restart_iterations_offset;
    uint64_t driven_response_request_solver_progress_interval_iterations_offset;
    uint64_t driven_response_request_tiny_validation_drive_real_value_count_offset;
    uint64_t driven_response_request_mfem_equilibrium_m_value_count_offset;
    uint64_t driven_response_request_mfem_drive_real_value_count_offset;
    uint64_t driven_response_request_periodic_airbox_coupled_block_drive_real_value_count_offset;
    uint64_t solve_result_size;
    uint64_t solve_result_artifact_manifest_path_offset;
    /* Legacy modal manifest fields are retained in the v1 envelope.  New
       complete manifests use fullmag_fem_frequency_domain_modal_abi_layout_v2
       below; removing these fields would break existing Rust/C consumers. */
    uint64_t modal_abi_schema;
    uint64_t modal_abi_version;
    uint64_t modal_eigen_request_size;
    uint64_t modal_eigen_request_struct_size_offset;
    uint64_t modal_eigen_request_shared_domain_payload_offset;
    uint64_t modal_shared_domain_payload_size;
    uint64_t modal_shared_domain_payload_struct_size_offset;
    uint64_t modal_shared_domain_payload_mesh_certificate_digest_offset;
    uint64_t modal_shared_domain_payload_map_binding_digest_offset;
    uint64_t modal_shared_domain_payload_bias_field_sample_id_offset;
    uint64_t modal_frequency_domain_result_size;
    uint64_t modal_frequency_domain_result_struct_size_offset;
    uint64_t modal_frequency_domain_result_resolved_engine_id_offset;
    uint64_t modal_csr_matrix_view_size;
    uint64_t modal_csr_matrix_view_values_len_offset;
    uint64_t modal_eigen_request_abi_version_offset;
    uint64_t modal_eigen_request_operator_request_offset;
    uint64_t modal_eigen_request_spectral_transform_kind_offset;
    uint64_t modal_eigen_request_execution_target_offset;
    uint64_t modal_eigen_request_scalar_representation_offset;
    uint64_t modal_eigen_request_result_field_representation_offset;
    uint64_t modal_shared_domain_payload_abi_version_offset;
    uint64_t modal_shared_domain_payload_mesh_offset;
    uint64_t modal_shared_domain_payload_magnetic_a_qq_csr_offset;
    uint64_t modal_shared_domain_payload_scalar_reduced_node_offset;
    uint64_t modal_shared_domain_payload_magnetic_reduced_node_offset;
    uint64_t modal_shared_domain_payload_magnetic_pair_count_offset;
    uint64_t modal_shared_domain_payload_airbox_pair_count_offset;
    uint64_t modal_shared_domain_payload_boundary_marker_offset;
    uint64_t modal_shared_domain_payload_mesh_certificate_schema_offset;
    uint64_t modal_shared_domain_payload_equilibrium_digest_offset;
    uint64_t modal_shared_domain_payload_linearization_state_digest_offset;
    uint64_t modal_shared_domain_payload_boundary_gauge_digest_offset;
    uint64_t modal_shared_domain_payload_bias_field_sample_index_offset;
    uint64_t modal_shared_domain_payload_bias_field_sample_signature_offset;
    uint64_t modal_shared_domain_payload_magnetic_part_identity_offset;
    uint64_t modal_shared_domain_payload_airbox_part_identity_offset;
    uint64_t modal_frequency_domain_result_abi_version_offset;
    uint64_t modal_frequency_domain_result_status_offset;
    uint64_t modal_frequency_domain_result_error_message_offset;
    uint64_t modal_frequency_domain_result_mode_lambda_offset;
    uint64_t modal_frequency_domain_result_resolved_execution_target_offset;
    uint64_t modal_frequency_domain_result_resolved_scalar_representation_offset;
    uint64_t modal_frequency_domain_result_resolved_spectral_transform_kind_offset;
    uint64_t modal_frequency_domain_result_resolved_fallback_state_offset;
    uint64_t modal_frequency_domain_result_resolved_fallback_reason_offset;
    uint64_t modal_csr_matrix_view_row_count_offset;
    uint64_t modal_csr_matrix_view_column_count_offset;
    uint64_t modal_csr_matrix_view_row_offsets_offset;
    uint64_t modal_csr_matrix_view_row_offsets_len_offset;
    uint64_t modal_csr_matrix_view_column_indices_offset;
    uint64_t modal_csr_matrix_view_column_indices_len_offset;
    uint64_t modal_csr_matrix_view_values_offset;
} fullmag_fem_frequency_domain_abi_layout;

#define FULLMAG_FEM_FREQUENCY_DOMAIN_MODAL_ABI_LAYOUT_V2 2u
typedef struct {
    uint32_t abi_version;
    uint32_t reserved0;
    uint64_t struct_size;
    uint64_t modal_abi_schema;
    uint64_t modal_eigen_request_size;
    uint64_t modal_linearized_operator_request_size;
    uint64_t modal_shared_domain_payload_size;
    uint64_t modal_frequency_domain_result_size;
    uint64_t modal_csr_matrix_view_size;
    uint64_t modal_eigen_request_field_count;
    uint64_t modal_eigen_request_field_offsets[128];
    uint64_t modal_linearized_operator_request_field_count;
    uint64_t modal_linearized_operator_request_field_offsets[32];
    uint64_t modal_shared_domain_payload_field_count;
    uint64_t modal_shared_domain_payload_field_offsets[128];
    uint64_t modal_frequency_domain_result_field_count;
    uint64_t modal_frequency_domain_result_field_offsets[64];
    uint64_t modal_csr_matrix_view_field_count;
    uint64_t modal_csr_matrix_view_field_offsets[8];
    uint64_t modal_certificate_v6_relation_size;
    uint64_t modal_certificate_v6_relation_field_count;
    uint64_t modal_certificate_v6_relation_field_offsets[8];
    uint64_t modal_certificate_v6_region_role_size;
    uint64_t modal_certificate_v6_region_role_field_count;
    uint64_t modal_certificate_v6_region_role_field_offsets[4];
    uint64_t modal_certificate_v6_class_digest_size;
    uint64_t modal_certificate_v6_class_digest_field_count;
    uint64_t modal_certificate_v6_class_digest_field_offsets[8];
    uint64_t modal_certificate_v6_view_size;
    uint64_t modal_certificate_v6_view_field_count;
    uint64_t modal_certificate_v6_view_field_offsets[32];
    uint64_t modal_certificate_v6_binding_request_size;
    uint64_t modal_certificate_v6_binding_request_field_count;
    uint64_t modal_certificate_v6_binding_request_field_offsets[8];
} fullmag_fem_frequency_domain_modal_abi_layout_v2;

#define FULLMAG_FEM_FREQUENCY_DOMAIN_MODAL_ABI_LAYOUT_V3 3u
typedef struct {
    /* v2 remains the legacy V17-prefix manifest.  This wrapper publishes the
       V18 payload tail and its descriptor offsets without changing v2.  The
       caller supplies `v2.struct_size >= sizeof(v3)` as the wrapper prefix
       guard; the returned nested v2 record reports its own sizeof(v2). */
    fullmag_fem_frequency_domain_modal_abi_layout_v2 v2;
    uint64_t modal_linearization_descriptor_size;
    uint64_t modal_linearization_descriptor_field_count;
    uint64_t modal_linearization_descriptor_field_offsets[128];
    uint64_t modal_exchange_material_view_size;
    uint64_t modal_exchange_material_view_field_count;
    uint64_t modal_exchange_material_view_field_offsets[16];
} fullmag_fem_frequency_domain_modal_abi_layout_v3;

#define FULLMAG_FEM_FREQUENCY_DOMAIN_MODAL_ABI_LAYOUT_V4 4u
typedef struct {
    /* v3 remains the frozen V18 descriptor/material manifest.  This wrapper
       publishes the six append-only V19 acceptance-certificate fields. */
    fullmag_fem_frequency_domain_modal_abi_layout_v3 v3;
    uint64_t modal_acceptance_certificate_field_count;
    uint64_t modal_acceptance_certificate_field_offsets[8];
} fullmag_fem_frequency_domain_modal_abi_layout_v4;

#define FULLMAG_FEM_FREQUENCY_DOMAIN_MODAL_ABI_LAYOUT_V5 5u
typedef struct {
    /* v4 remains the frozen request/shared-payload v19 manifest. */
    fullmag_fem_frequency_domain_modal_abi_layout_v4 v4;
    uint64_t modal_frequency_domain_result_v20_size;
    uint64_t modal_frequency_domain_result_v20_align;
    uint64_t modal_frequency_domain_result_v20_field_count;
    uint64_t modal_frequency_domain_result_v20_field_offsets[4];
    uint64_t modal_gpu_attestation_v1_size;
    uint64_t modal_gpu_attestation_v1_align;
    uint64_t modal_gpu_attestation_v1_field_count;
    uint64_t modal_gpu_attestation_v1_field_offsets[128];
} fullmag_fem_frequency_domain_modal_abi_layout_v5;

#define FULLMAG_FEM_FREQUENCY_DOMAIN_MODAL_ABI_LAYOUT_V6 6u
typedef struct {
    /* v5 remains the frozen request/shared-payload v19 + GPU attestation v1 manifest. */
    fullmag_fem_frequency_domain_modal_abi_layout_v5 v5;
    uint64_t modal_shared_domain_payload_full_size;
    uint64_t modal_shared_domain_payload_interactions_extension_offset;
    uint64_t modal_iec_pair_size;
    uint64_t modal_iec_pair_align;
    uint64_t modal_iec_pair_field_count;
    uint64_t modal_iec_pair_field_offsets[8];
    uint64_t modal_interactions_extension_v1_size;
    uint64_t modal_interactions_extension_v1_align;
    uint64_t modal_interactions_extension_v1_field_count;
    uint64_t modal_interactions_extension_v1_field_offsets[64];
} fullmag_fem_frequency_domain_modal_abi_layout_v6;

typedef struct {
    uint64_t h2d_bytes;
    uint64_t d2h_bytes;
    uint64_t host_read_count;
    uint64_t host_write_count;
    uint64_t host_read_write_count;
    uint64_t hot_loop_h2d_bytes;
    uint64_t hot_loop_d2h_bytes;
    uint64_t hot_loop_host_read_count;
    uint64_t hot_loop_host_write_count;
    uint64_t hot_loop_host_read_write_count;
    uint64_t hot_loop_host_sync_count;
    uint64_t hot_loop_exchange_h2d_bytes;
    uint64_t hot_loop_exchange_d2h_bytes;
    uint64_t hot_loop_exchange_host_sync_count;
    uint64_t hot_loop_compute_h2d_bytes;
    uint64_t hot_loop_compute_d2h_bytes;
    uint64_t hot_loop_compute_host_sync_count;
    uint64_t hot_loop_control_scalar_d2h_bytes;
    uint64_t hot_loop_control_scalar_host_sync_count;
} fullmag_fem_transfer_audit;

typedef enum {
    FULLMAG_FEM_RESIDENCY_HOST_SOURCE_OF_TRUTH = 0,
    FULLMAG_FEM_RESIDENCY_MIXED = 1,
    FULLMAG_FEM_RESIDENCY_DEVICE_SOURCE_OF_TRUTH = 2,
} fullmag_fem_data_residency;

typedef enum {
    FULLMAG_FEM_GPU_DEMAG_UNSPECIFIED = 0,
    FULLMAG_FEM_GPU_DEMAG_DEVICE_HYPRE_POISSON = 1,
    FULLMAG_FEM_GPU_DEMAG_HYBRID_CPU_POISSON = 2,
    FULLMAG_FEM_GPU_DEMAG_DEVICE_HYPRE_FEM_BEM = 3,
} fullmag_fem_gpu_demag_mode;

/*
 * Public policy for the native FEM GPU RK preflight. Compatibility preserves
 * the existing executable hybrid/operator-acceleration lanes; strict_device
 * must resolve every required operator to the device before a step begins.
 */
typedef enum {
    FULLMAG_FEM_GPU_EXECUTION_REQUEST_COMPATIBILITY = 0,
    FULLMAG_FEM_GPU_EXECUTION_REQUEST_STRICT_DEVICE = 1,
} fullmag_fem_gpu_execution_request_v1;

typedef struct {
    int allocated;
    uint64_t node_count;
    uint64_t dof_len;
    uint32_t stage_count;
    uint64_t device_bytes;
    uint64_t reduction_workspace_bytes;
    fullmag_fem_data_residency source_of_truth;
} fullmag_fem_gpu_state_info;

typedef struct {
    /* Legacy ABI name for device-resident GPU RK eligibility. */
    int exchange_only_enabled;
    uint32_t stage_count;
    int uses_cuda_kernels;
    int allows_exchange_host_sync;
    int stage_exchange_device_resident;
    int uses_gpu_poisson;
    char exchange_operator_mode[64];
    char demag_operator_mode[64];
    char hypre_execution_policy[32];
    char demag_residency[32];
    char reason[256];
} fullmag_fem_gpu_rk_plan_info;

#define FULLMAG_FEM_GPU_EXECUTION_RECEIPT_ABI_V1 1u

typedef enum {
    FULLMAG_FEM_GPU_EXECUTION_UNKNOWN = 0,
    FULLMAG_FEM_GPU_EXECUTION_DEVICE_RESIDENT = 1,
    FULLMAG_FEM_GPU_EXECUTION_GPU_OPERATOR_HOST_SOLVER = 2,
    FULLMAG_FEM_GPU_EXECUTION_HYBRID_CPU_POISSON = 3,
    FULLMAG_FEM_GPU_EXECUTION_CPU = 4,
} fullmag_fem_gpu_execution_class_v1;

#define FULLMAG_FEM_GPU_OPERATOR_EXCHANGE (UINT64_C(1) << 0)
#define FULLMAG_FEM_GPU_OPERATOR_DEMAG_RHS (UINT64_C(1) << 1)
#define FULLMAG_FEM_GPU_OPERATOR_DEMAG_SOLVE (UINT64_C(1) << 2)
#define FULLMAG_FEM_GPU_OPERATOR_DEMAG_RECOVERY (UINT64_C(1) << 3)
#define FULLMAG_FEM_GPU_OPERATOR_LOCAL_FIELDS (UINT64_C(1) << 4)
#define FULLMAG_FEM_GPU_OPERATOR_DIRECT_TORQUES (UINT64_C(1) << 5)
#define FULLMAG_FEM_GPU_OPERATOR_LLG_RHS (UINT64_C(1) << 6)
#define FULLMAG_FEM_GPU_OPERATOR_RK_STEPPER (UINT64_C(1) << 7)
#define FULLMAG_FEM_GPU_OPERATOR_REDUCTIONS (UINT64_C(1) << 8)
#define FULLMAG_FEM_GPU_OPERATOR_PRECONDITIONER (UINT64_C(1) << 9)
#define FULLMAG_FEM_GPU_OPERATOR_PROJECTED_GRADIENT_BB (UINT64_C(1) << 10)
#define FULLMAG_FEM_GPU_OPERATOR_NONLINEAR_CG (UINT64_C(1) << 11)
/*
 * The linear solve applied a sparse direct factorization; no Krylov iteration
 * and no preconditioner ran. Excludes FULLMAG_FEM_GPU_OPERATOR_PRECONDITIONER
 * and requires FULLMAG_FEM_GPU_OPERATOR_DEMAG_SOLVE (docs/physics/0997).
 */
#define FULLMAG_FEM_GPU_OPERATOR_DIRECT_SOLVE (UINT64_C(1) << 12)
/*
 * Append-only coupled mechanics GPU operators (bits 13..16).
 * FULLMAG_FEM_GPU_OPERATOR_MECHANICS_DIRECT_SOLVE excludes
 * FULLMAG_FEM_GPU_OPERATOR_MECHANICS_KRYLOV_AMG.
 */
#define FULLMAG_FEM_GPU_OPERATOR_MECHANICS_RHS_AND_PROJECTION (UINT64_C(1) << 13)
#define FULLMAG_FEM_GPU_OPERATOR_MECHANICS_DIRECT_SOLVE (UINT64_C(1) << 14)
#define FULLMAG_FEM_GPU_OPERATOR_MECHANICS_FROZEN_FACTOR_PCG (UINT64_C(1) << 15)
#define FULLMAG_FEM_GPU_OPERATOR_MECHANICS_KRYLOV_AMG (UINT64_C(1) << 16)
#define FULLMAG_FEM_GPU_OPERATOR_PIEZO_GAUSS_SOLVE (UINT64_C(1) << 17)

typedef struct {
    uint32_t abi_version;
    uint32_t struct_size;
    uint32_t execution_class;
    uint32_t precision;
    uint32_t integrator;
    int32_t device_ordinal;
    uint64_t required_operator_mask;
    uint64_t resolved_device_operator_mask;
    uint64_t resolved_host_operator_mask;
    uint64_t resolved_unknown_operator_mask;
    uint64_t executed_device_operator_mask;
    uint64_t executed_host_operator_mask;
    uint64_t executed_unknown_operator_mask;
    uint64_t fallback_count;
    uint64_t accepted_step_count;
    uint64_t rejected_attempt_count;
    uint64_t failed_attempt_count;
    uint64_t hot_loop_compute_h2d_bytes;
    uint64_t hot_loop_compute_d2h_bytes;
    uint64_t hot_loop_compute_host_sync_count;
} fullmag_fem_gpu_execution_receipt_v1;

/*
 * Append-only Fredkin-Koehler FEM/BEM operator provenance.  The query reports
 * the operator that was actually assembled/uploaded for the current backend
 * handle; it never infers readiness from the requested plan alone.
 */
#define FULLMAG_FEM_DEMAG_FEM_BEM_PROVENANCE_V1_ABI_VERSION 1u

typedef struct {
    uint32_t abi_version;
    uint32_t struct_size;
    uint32_t available;
    uint32_t reserved;
    char operator_mode[64];
    char operator_fingerprint[256];
    uint64_t boundary_node_count;
    uint64_t boundary_triangle_count;
    uint64_t near_block_count;
    uint64_t far_block_count;
    uint64_t near_entry_count;
    uint64_t far_row_count;
    uint32_t max_rank;
    uint32_t reserved2;
    double relative_error_estimate;
    uint64_t resident_bytes;
    uint64_t device_bytes;
    uint64_t operator_build_count;
    uint64_t operator_upload_count;
    uint64_t apply_count;
} fullmag_fem_demag_fem_bem_provenance_v1;

/*
 * Append-only host-owned performance snapshot.  The physical counters include
 * rejected and failed attempts; accepted counters include all attempts that
 * belong to a committed logical step, including retries.  A snapshot is
 * published atomically at commit and therefore never exposes an active attempt.
 */
#define FULLMAG_FEM_GPU_PERFORMANCE_SNAPSHOT_V1_ABI_VERSION 1u

typedef struct {
    uint32_t abi_version;
    uint32_t struct_size;
    uint32_t available;
    uint32_t execution_class;
    uint32_t precision;
    uint32_t integrator;
    int32_t device_ordinal;
    uint64_t completed_step;
    uint64_t completed_execution_id;
    uint64_t completed_operator_id;
    uint64_t completed_attempt_count;
    uint64_t rejected_attempt_count;
    uint64_t failed_attempt_count;

    uint64_t physical_rhs_evaluations;
    uint64_t physical_exchange_applies;
    uint64_t physical_exchange_launches;
    uint64_t physical_exchange_nnz_visited;
    uint64_t physical_demag_solves;
    uint64_t physical_demag_iterations;
    uint64_t physical_demag_rhs_norm_evaluations;
    uint64_t physical_demag_stage_energy_evaluations;
    uint64_t physical_normalization_launches;
    uint64_t physical_normalization_readbacks;
    uint64_t physical_adaptive_readbacks;
    uint64_t physical_control_fences;
    uint64_t physical_endpoint_cache_hits;
    uint64_t physical_endpoint_cache_misses;
    uint64_t physical_endpoint_cache_invalidations;
    uint64_t physical_device_to_device_bytes;
    uint64_t physical_control_d2h_bytes;
    uint64_t physical_bulk_d2h_bytes;
    double physical_demag_rhs_norm_sum;
    double physical_demag_stage_energy_sum_joules;

    uint64_t accepted_rhs_evaluations;
    uint64_t accepted_exchange_applies;
    uint64_t accepted_exchange_launches;
    uint64_t accepted_exchange_nnz_visited;
    uint64_t accepted_demag_solves;
    uint64_t accepted_demag_iterations;
    uint64_t accepted_demag_rhs_norm_evaluations;
    uint64_t accepted_demag_stage_energy_evaluations;
    uint64_t accepted_normalization_launches;
    uint64_t accepted_normalization_readbacks;
    uint64_t accepted_adaptive_readbacks;
    uint64_t accepted_control_fences;
    uint64_t accepted_endpoint_cache_hits;
    uint64_t accepted_endpoint_cache_misses;
    uint64_t accepted_endpoint_cache_invalidations;
    uint64_t accepted_device_to_device_bytes;
    uint64_t accepted_control_d2h_bytes;
    uint64_t accepted_bulk_d2h_bytes;
    double accepted_demag_rhs_norm_sum;
    double accepted_demag_stage_energy_sum_joules;

    uint64_t physical_exchange_elapsed_ns;
    uint64_t physical_demag_assemble_elapsed_ns;
    uint64_t physical_demag_recover_elapsed_ns;
    uint64_t physical_demag_energy_elapsed_ns;
    uint64_t physical_rhs_elapsed_ns;
    uint64_t accepted_exchange_elapsed_ns;
    uint64_t accepted_demag_assemble_elapsed_ns;
    uint64_t accepted_demag_recover_elapsed_ns;
    uint64_t accepted_demag_energy_elapsed_ns;
    uint64_t accepted_rhs_elapsed_ns;
} fullmag_fem_gpu_performance_snapshot_v1;

typedef struct fullmag_fem_backend fullmag_fem_backend;
typedef struct fullmag_fem_field_snapshot fullmag_fem_field_snapshot;
typedef struct fullmag_fem_preview_snapshot fullmag_fem_preview_snapshot;

typedef enum {
    FULLMAG_FEM_SNAPSHOT_SCALAR_F64 = 2,
} fullmag_fem_snapshot_scalar_type;

typedef struct {
    uint64_t node_count;
    uint32_t component_count;
    uint32_t scalar_bytes;
    fullmag_fem_snapshot_scalar_type scalar_type;
} fullmag_fem_snapshot_desc;

FULLMAG_FEM_API int fullmag_fem_is_available(void);
FULLMAG_FEM_API int fullmag_fem_solve_steady_transport_v1(
    const fullmag_fem_steady_transport_request_v1 *request,
    fullmag_fem_steady_transport_result_v1 *result
);
FULLMAG_FEM_API int fullmag_fem_solve_charge_transport_v1(
    const fullmag_fem_charge_transport_request_v1 *request,
    fullmag_fem_charge_transport_result_v1 *result
);

FULLMAG_FEM_API int fullmag_fem_solve_charge_transport_v2(
    const fullmag_fem_charge_transport_request_v1 *request,
    fullmag_fem_charge_transport_result_v2 *result
);
FULLMAG_FEM_API int fullmag_fem_solve_charge_transport_v3(
    const fullmag_fem_charge_transport_request_v3 *request,
    fullmag_fem_charge_transport_result_v3 *result
);
FULLMAG_FEM_API int fullmag_fem_solve_accepted_terminal_charge_v1(
    const fullmag_fem_accepted_terminal_charge_request_v1 *request,
    fullmag_fem_accepted_terminal_charge_result_v1 *result
);
FULLMAG_FEM_API int fullmag_fem_solve_accepted_external_lead_field_v1(
    const fullmag_fem_accepted_external_lead_request_v1 *request,
    fullmag_fem_accepted_external_lead_result_v1 *result
);
FULLMAG_FEM_API int fullmag_fem_solve_accepted_external_lead_field_v2(
    const fullmag_fem_accepted_external_lead_request_v1 *request,
    fullmag_fem_accepted_external_lead_result_v2 *result
);
FULLMAG_FEM_API int fullmag_fem_solve_steady_transport_m2_v1(
    const fullmag_fem_steady_transport_m2_request_v1 *request,
    fullmag_fem_steady_transport_result_v1 *result
);
FULLMAG_FEM_API int fullmag_fem_solve_steady_transport_rt0_v1(
    const fullmag_fem_steady_transport_rt0_request_v1 *request,
    fullmag_fem_steady_transport_rt0_result_v1 *result
);
FULLMAG_FEM_API int fullmag_fem_solve_steady_transport_rt0_oersted_v1(
    const fullmag_fem_steady_transport_rt0_oersted_request_v1 *request,
    fullmag_fem_steady_transport_rt0_oersted_result_v1 *result
);
FULLMAG_FEM_API int fullmag_fem_solve_steady_transport_rt0_oersted_vector_potential_v1(
    const fullmag_fem_steady_transport_rt0_oersted_vector_potential_request_v1 *request,
    fullmag_fem_steady_transport_rt0_oersted_vector_potential_result_v1 *result
);
FULLMAG_FEM_API int fullmag_fem_solve_steady_transport_rt0_with_charge_snapshot_v1(
    const fullmag_fem_steady_transport_rt0_request_v1 *request,
    fullmag_fem_steady_transport_rt0_result_v1 *result,
    fullmag_fem_steady_transport_rt0_charge_snapshot_result_v1 *charge_snapshot
);
FULLMAG_FEM_API int fullmag_fem_solve_steady_transport_rt0_oersted_with_charge_snapshot_v1(
    const fullmag_fem_steady_transport_rt0_oersted_request_v1 *request,
    fullmag_fem_steady_transport_rt0_oersted_result_v1 *result,
    fullmag_fem_steady_transport_rt0_charge_snapshot_result_v1 *charge_snapshot
);
FULLMAG_FEM_API int fullmag_fem_solve_steady_transport_rt0_oersted_with_snapshots_v1(
    const fullmag_fem_steady_transport_rt0_oersted_request_v1 *request,
    fullmag_fem_steady_transport_rt0_oersted_result_v1 *result,
    fullmag_fem_steady_transport_rt0_charge_snapshot_result_v1 *charge_snapshot,
    fullmag_fem_direct_oersted_snapshot_result_v1 *quadrature_snapshot
);
FULLMAG_FEM_API int fullmag_fem_solve_steady_transport_rt0_with_source_snapshot_v2(
    const fullmag_fem_steady_transport_rt0_request_v1 *request,
    fullmag_fem_steady_transport_rt0_result_v1 *result,
    fullmag_fem_steady_transport_rt0_charge_snapshot_result_v1 *charge_snapshot,
    fullmag_fem_closed_loop_source_snapshot_result_v2 *source_snapshot
);
FULLMAG_FEM_API int fullmag_fem_solve_steady_transport_rt0_oersted_with_source_snapshot_v2(
    const fullmag_fem_steady_transport_rt0_oersted_request_v1 *request,
    fullmag_fem_steady_transport_rt0_oersted_result_v1 *result,
    fullmag_fem_steady_transport_rt0_charge_snapshot_result_v1 *charge_snapshot,
    fullmag_fem_direct_oersted_snapshot_result_v1 *quadrature_snapshot,
    fullmag_fem_closed_loop_source_snapshot_result_v2 *source_snapshot
);
FULLMAG_FEM_API int fullmag_fem_solve_steady_transport_rt0_oersted_vector_potential_with_charge_snapshot_v1(
    const fullmag_fem_steady_transport_rt0_oersted_vector_potential_request_v1 *request,
    fullmag_fem_steady_transport_rt0_oersted_vector_potential_result_v1 *result,
    fullmag_fem_steady_transport_rt0_charge_snapshot_result_v1 *charge_snapshot
);
FULLMAG_FEM_API int fullmag_fem_get_availability_info(fullmag_fem_availability_info *out_info);
FULLMAG_FEM_API int fullmag_fem_get_frequency_domain_availability_info(
    const fullmag_fem_frequency_domain_availability_request *request,
    fullmag_fem_frequency_domain_availability_info *out_info
);
FULLMAG_FEM_API int fullmag_fem_get_frequency_domain_dependency_info(
    fullmag_fem_frequency_domain_dependency_info *out_info
);
FULLMAG_FEM_API int fullmag_fem_get_frequency_domain_abi_layout(
    fullmag_fem_frequency_domain_abi_layout *out_layout
);
FULLMAG_FEM_API int fullmag_fem_get_frequency_domain_modal_abi_layout_v2(
    fullmag_fem_frequency_domain_modal_abi_layout_v2 *out_layout
);
FULLMAG_FEM_API int fullmag_fem_get_frequency_domain_modal_abi_layout_v3(
    fullmag_fem_frequency_domain_modal_abi_layout_v3 *out_layout
);
FULLMAG_FEM_API int fullmag_fem_get_frequency_domain_modal_abi_layout_v4(
    fullmag_fem_frequency_domain_modal_abi_layout_v4 *out_layout
);
FULLMAG_FEM_API int fullmag_fem_get_frequency_domain_modal_abi_layout_v5(
    fullmag_fem_frequency_domain_modal_abi_layout_v5 *out_layout
);
FULLMAG_FEM_API int fullmag_fem_get_frequency_domain_modal_abi_layout_v6(
    fullmag_fem_frequency_domain_modal_abi_layout_v6 *out_layout
);
/* Initialize abi_version and struct_size on entry. Stale buffers are rejected. */
FULLMAG_FEM_API int fullmag_fem_get_mesh_abi_layout(fullmag_fem_mesh_abi_layout *out_layout);
FULLMAG_FEM_API int fullmag_fem_prepare_mesh_space_v1(
    const fullmag_fem_mesh_space_preparation_request_v1 *request,
    fullmag_fem_mesh_space_preparation_evidence_v1 *out_evidence,
    char *error_message,
    uint64_t error_message_capacity
);
FULLMAG_FEM_API int fullmag_fem_frequency_domain_initial_sweep_progress(
    uint64_t total_frequency_points,
    fullmag_fem_frequency_domain_sweep_progress *out_progress
);
FULLMAG_FEM_API int fullmag_fem_frequency_domain_interrupted_sweep_progress(
    uint64_t total_frequency_points,
    uint64_t completed_frequency_points,
    uint64_t written_frequency_point_artifacts,
    double current_frequency_hz,
    const char *latest_artifact_manifest_path,
    fullmag_fem_frequency_domain_sweep_progress *out_progress
);
FULLMAG_FEM_API int fullmag_fem_frequency_domain_cancelling_sweep_progress(
    uint64_t total_frequency_points,
    uint64_t completed_frequency_points,
    uint64_t written_frequency_point_artifacts,
    double current_frequency_hz,
    const char *latest_artifact_manifest_path,
    fullmag_fem_frequency_domain_sweep_progress *out_progress
);
FULLMAG_FEM_API int fullmag_fem_frequency_domain_completed_sweep_progress(
    uint64_t total_frequency_points,
    uint64_t completed_frequency_points,
    uint64_t written_frequency_point_artifacts,
    double current_frequency_hz,
    const char *latest_artifact_manifest_path,
    fullmag_fem_frequency_domain_sweep_progress *out_progress
);
#define FULLMAG_FEM_FREQUENCY_DOMAIN_ARTIFACT_IDENTITY_V1 1u
/* Separate metadata ABI: existing driven-response request layouts stay intact.
 * Strings are borrowed NUL-terminated UTF-8 and must remain valid during calls.
 * Set abi_version to V1 and struct_size to sizeof(this structure).
 */
typedef struct FullmagFemFrequencyDomainArtifactIdentityV1 {
    uint32_t abi_version;
    uint32_t struct_size;
    const char *session_id;
    const char *run_id;
    const char *stage_id;
    const char *runtime_id;
} FullmagFemFrequencyDomainArtifactIdentityV1;

FULLMAG_FEM_API int fullmag_fem_frequency_domain_validate_artifact_identity_v1(
    const FullmagFemFrequencyDomainArtifactIdentityV1 *identity
);
FULLMAG_FEM_API int fullmag_fem_frequency_domain_solve_driven_response_with_identity_v1(
    const fullmag_fem_frequency_domain_driven_response_request *request,
    const FullmagFemFrequencyDomainArtifactIdentityV1 *identity,
    fullmag_fem_frequency_domain_apply_with_potential_callback mfem_apply_demag_tangent_with_potential,
    fullmag_fem_frequency_domain_solve_result *out_result
);

typedef struct fullmag_fem_sparse_csr_f64_view {
    uint64_t num_rows;
    uint64_t num_cols;
    uint64_t nnz;
    const uint32_t *row_ptr;     /* length num_rows + 1 */
    const uint32_t *col_indices; /* length nnz */
    const double *values;        /* length nnz */
} fullmag_fem_sparse_csr_f64_view;

#define FULLMAG_FEM_DEMAG_POISSON_SPARSE_BLOCKS_ABI_VERSION 1u

typedef struct fullmag_fem_demag_poisson_sparse_blocks {
    uint32_t abi_version;         /* FULLMAG_FEM_DEMAG_POISSON_SPARSE_BLOCKS_ABI_VERSION */
    uint32_t struct_size;         /* sizeof(fullmag_fem_demag_poisson_sparse_blocks) */
    uint32_t is_periodic_reduced; /* 0=open-airbox, 1=periodic_airbox_k0 */
    uint32_t reserved;            /* 0 */
    uint64_t full_node_count;     /* total mesh scalar potential DOFs */
    uint64_t phi_dof_count;       /* poisson_matrix.num_rows */
    uint64_t magnetic_node_count;
    uint64_t ess_tdof_count;
    fullmag_fem_sparse_csr_f64_view poisson_matrix; /* periodic_matrix or poisson_bc_op */
    fullmag_fem_sparse_csr_f64_view rhs_x;          /* ess_tdofs rows explicitly zeroed */
    fullmag_fem_sparse_csr_f64_view rhs_y;          /* ess_tdofs rows explicitly zeroed */
    fullmag_fem_sparse_csr_f64_view rhs_z;          /* ess_tdofs rows explicitly zeroed */
    fullmag_fem_sparse_csr_f64_view recovery_x;
    fullmag_fem_sparse_csr_f64_view recovery_y;
    fullmag_fem_sparse_csr_f64_view recovery_z;
    const uint32_t *magnetic_node_indices; /* length magnetic_node_count */
    const uint32_t *ess_tdofs;             /* length ess_tdof_count */
    const uint32_t *periodic_reduced_node; /* length full_node_count if periodic, else NULL */
    void *owner_state;                     /* opaque allocation freed by destroy() */
} fullmag_fem_demag_poisson_sparse_blocks;

typedef enum {
    FULLMAG_FEM_FREQUENCY_DOMAIN_GPU_DIRECT_POLICY_AUTO = 0,
    FULLMAG_FEM_FREQUENCY_DOMAIN_GPU_DIRECT_POLICY_DISABLED = 1,
    FULLMAG_FEM_FREQUENCY_DOMAIN_GPU_DIRECT_POLICY_REQUIRED = 2,
} fullmag_fem_frequency_domain_gpu_direct_policy;

#define FULLMAG_FEM_FREQUENCY_DOMAIN_GPU_DIRECT_OPTIONS_ABI_VERSION 1u

typedef struct fullmag_fem_frequency_domain_gpu_direct_options {
    uint32_t abi_version;        /* FULLMAG_FEM_FREQUENCY_DOMAIN_GPU_DIRECT_OPTIONS_ABI_VERSION */
    uint32_t struct_size;        /* sizeof(fullmag_fem_frequency_domain_gpu_direct_options) */
    uint32_t gpu_direct_policy;  /* fullmag_fem_frequency_domain_gpu_direct_policy */
    uint32_t reserved;           /* 0 */
    const fullmag_fem_demag_poisson_sparse_blocks *demag_sparse_blocks; /* nullable */
} fullmag_fem_frequency_domain_gpu_direct_options;

/* Additive ABI v14 entrypoint carrying optional GPU sparse-direct (cuDSS)
 * policy and pre-exported Poisson demag CSR blocks without mutating the
 * layout of fullmag_fem_frequency_domain_driven_response_request. */
FULLMAG_FEM_API int fullmag_fem_frequency_domain_solve_driven_response_v14(
    const fullmag_fem_frequency_domain_driven_response_request *request,
    const FullmagFemFrequencyDomainArtifactIdentityV1 *identity,
    fullmag_fem_frequency_domain_apply_with_potential_callback mfem_apply_demag_tangent_with_potential,
    const fullmag_fem_frequency_domain_gpu_direct_options *direct_options,
    fullmag_fem_frequency_domain_solve_result *out_result
);

#define FULLMAG_FEM_FREQUENCY_DOMAIN_LINEARIZATION_PHYSICS_V1_ABI_VERSION 1u

/* Optional additive linearization physics payload for driven frequency response
 * (ABI v15): per-node inverse exchange lumped mass 1/(mu0*Ms*V_eff),
 * static equilibrium parallel restoring field m0.(H_ex0 + H_dmi0 + H_demag0),
 * tangent RF drive field phasor h_rf [A/m], nodal volumes [m^3] for physical
 * volume-weighted susceptibility and W/m^3 absorbed power density, and
 * excitation kind provenance ("uniform_field" or "spatial_rf_profile").
 * Exact LP64 size = 104 bytes, alignment = 8 bytes, zero implicit padding. */
typedef struct fullmag_fem_frequency_domain_linearization_physics_v1 {
    uint32_t abi_version;   /* FULLMAG_FEM_FREQUENCY_DOMAIN_LINEARIZATION_PHYSICS_V1_ABI_VERSION */
    uint32_t struct_size;   /* sizeof(fullmag_fem_frequency_domain_linearization_physics_v1) == 104 */
    uint32_t flags;         /* Reserved, must be 0. */
    uint32_t reserved;      /* Reserved, must be 0. */
    /* Per-node exchange dual-to-field conversion factor:
     *   inv_w[u] = |C(u)| / (sum_{v in C(u)} mu_0 * M_{s,v} * V_v)   [m/(A*J)]
     * where C(u) is the periodic equivalence class of node u (|C(u)| == 1 for interior/open nodes).
     * Combined with the native periodic seam average (1 / |C(u)|) * sum_{v in C(u)} inv_w[v] * r_v,
     * this divides the summed class dual residual by the exact total class magnetic moment M_C. */
    const double *exchange_inv_mu0_ms_volume;        /* nullable; len == node_count [m/(A*J)] */
    uint64_t exchange_inv_mu0_ms_volume_len;
    const double *static_h_eff_parallel_a_per_m;     /* nullable; len == node_count [A/m] */
    uint64_t static_h_eff_parallel_a_per_m_len;
    const double *h_drive_tangent_real;              /* nullable; len == 2*node_count [A/m] */
    uint64_t h_drive_tangent_real_len;
    const double *h_drive_tangent_imag;              /* nullable; len == 2*node_count [A/m] */
    uint64_t h_drive_tangent_imag_len;
    const double *observable_node_volumes_m3;        /* nullable; len == node_count [m^3] */
    uint64_t observable_node_volumes_m3_len;
    const char *excitation_kind;                     /* nullable UTF-8 */
} fullmag_fem_frequency_domain_linearization_physics_v1;

#if defined(__cplusplus)
static_assert(sizeof(fullmag_fem_frequency_domain_linearization_physics_v1) == 104,
              "fullmag_fem_frequency_domain_linearization_physics_v1 size mismatch");
static_assert(alignof(fullmag_fem_frequency_domain_linearization_physics_v1) == 8,
              "fullmag_fem_frequency_domain_linearization_physics_v1 align mismatch");
#endif

/* Additive ABI v15 entrypoint extending v14 with optional linearization physics
 * payload (exact P1 exchange inverse mass, static equilibrium restoring field,
 * physical RF drive phasor, nodal volumes, and excitation kind provenance). */
FULLMAG_FEM_API int fullmag_fem_frequency_domain_solve_driven_response_v15(
    const fullmag_fem_frequency_domain_driven_response_request *request,
    const FullmagFemFrequencyDomainArtifactIdentityV1 *identity,
    fullmag_fem_frequency_domain_apply_with_potential_callback mfem_apply_demag_tangent_with_potential,
    const fullmag_fem_frequency_domain_gpu_direct_options *direct_options,
    const fullmag_fem_frequency_domain_linearization_physics_v1 *linearization_physics,
    fullmag_fem_frequency_domain_solve_result *out_result
);

/* As v15, with the integrated norm of the full applied RF field
 * sum_i V_i |h_i|^2 [A^2 m], including the part parallel to m0. V_i are the
 * observable_node_volumes_m3, which are required together with the tangent
 * drive field. The published susceptibility then uses the same applied-field
 * normalization as the open CPU entry points. v15 normalizes by the tangent
 * field only. The phase convention is exp(+i omega t). */
FULLMAG_FEM_API int fullmag_fem_frequency_domain_solve_driven_response_v16(
    const fullmag_fem_frequency_domain_driven_response_request *request,
    const FullmagFemFrequencyDomainArtifactIdentityV1 *identity,
    fullmag_fem_frequency_domain_apply_with_potential_callback mfem_apply_demag_tangent_with_potential,
    const fullmag_fem_frequency_domain_gpu_direct_options *direct_options,
    const fullmag_fem_frequency_domain_linearization_physics_v1 *linearization_physics,
    double applied_field_norm_sq_a2_m,
    fullmag_fem_frequency_domain_solve_result *out_result
);

/* Nonperiodic production CPU P1 only, without DMI. Both arrays are borrowed
 * for this call and have node_count entries in compact magnetic node order.
 * Exchange edge stiffness is the signed off-diagonal K_A,ij [J]. Row scales
 * are 2/(mu0 Ms_i V_i), and the longitudinal shift is m0 dot
 * (H_ex0 + H_demag0 + H_ani0) [A/m]. The Zeeman block handles H_ext. The
 * adapter removes m0 dot H_ani0 from the row again, because the anisotropy
 * block built from the request already subtracts it. */
FULLMAG_FEM_API int fullmag_fem_frequency_domain_solve_driven_response_p1_cpu_v1(
    const fullmag_fem_frequency_domain_driven_response_request *request,
    const FullmagFemFrequencyDomainArtifactIdentityV1 *identity,
    fullmag_fem_frequency_domain_apply_with_potential_callback mfem_apply_demag_tangent_with_potential,
    const fullmag_fem_frequency_domain_gpu_direct_options *direct_options,
    const double *exchange_row_scale,
    const double *internal_longitudinal_a_per_m,
    uint64_t row_count,
    fullmag_fem_frequency_domain_solve_result *out_result
);

/* Open CPU P1/P2. Same borrowed rows as v1, with physical normalization
 * also required when exchange is disabled. Pass b = -gamma0 T^T(m0 x h)
 * in the drive arrays, sum_i w_i |h_i|^2 [A^2 m] on the magnetic domain
 * (including longitudinal components), and the source phase [rad].
 * The phase convention is exp(+i omega t). */
FULLMAG_FEM_API int fullmag_fem_frequency_domain_solve_driven_response_open_cpu_v2(
    const fullmag_fem_frequency_domain_driven_response_request *request,
    const FullmagFemFrequencyDomainArtifactIdentityV1 *identity,
    fullmag_fem_frequency_domain_apply_with_potential_callback mfem_apply_demag_tangent_with_potential,
    const fullmag_fem_frequency_domain_gpu_direct_options *direct_options,
    const double *exchange_row_scale,
    const double *internal_longitudinal_a_per_m,
    uint64_t row_count,
    double field_norm_sq_a2_m,
    double excitation_phase_rad,
    fullmag_fem_frequency_domain_solve_result *out_result
);

/* Mapped DG0, current ABI request with full struct_size required.
 * All four row arrays have row_count entries in the same compact
 * magnetic order. The observable Ms field is W/V. Pass the original V and W
 * to validate that both the response and exchange use the same material. */
FULLMAG_FEM_API int fullmag_fem_frequency_domain_solve_driven_response_open_cpu_v3(
    const fullmag_fem_frequency_domain_driven_response_request *request,
    const FullmagFemFrequencyDomainArtifactIdentityV1 *identity,
    fullmag_fem_frequency_domain_apply_with_potential_callback mfem_apply_demag_tangent_with_potential,
    const fullmag_fem_frequency_domain_gpu_direct_options *direct_options,
    const double *exchange_row_scale,
    const double *internal_longitudinal_a_per_m,
    const double *node_volumes_m3,
    const double *node_moments_am2,
    uint64_t row_count,
    double field_norm_sq_a2_m,
    double excitation_phase_rad,
    fullmag_fem_frequency_domain_solve_result *out_result
);

/* Explicit Bernstein two-level CPU preconditioner (code 6), P2/Q2 only.
 * V, W, exchange scales and longitudinal fields have row_count entries.
 * Use scalar Ms or a full W/V array. In the compact magnetic order the
 * first active_vertex_count rows are vertices. For each following row
 * pass its two compact endpoints a<b in MFEM row order. edge_vertices_len
 * counts u32 scalars (2 per edge). All pointers are borrowed synchronously.
 * The caller must bind the map and all arrays to the same validated space. */
FULLMAG_FEM_API int fullmag_fem_frequency_domain_solve_driven_response_open_cpu_v4(
    const fullmag_fem_frequency_domain_driven_response_request *request,
    const FullmagFemFrequencyDomainArtifactIdentityV1 *identity,
    fullmag_fem_frequency_domain_apply_with_potential_callback mfem_apply_demag_tangent_with_potential,
    const fullmag_fem_frequency_domain_gpu_direct_options *direct_options,
    const double *exchange_row_scale,
    const double *internal_longitudinal_a_per_m,
    const double *node_volumes_m3,
    const double *node_moments_am2,
    uint64_t row_count,
    uint32_t magnetic_order,
    uint32_t geometry_order,
    uint64_t active_vertex_count,
    const uint32_t *edge_vertices,
    uint64_t edge_vertices_len,
    double field_norm_sq_a2_m,
    double excitation_phase_rad,
    fullmag_fem_frequency_domain_solve_result *out_result
);

/* Coupled correction on a single mapped, uniform CPU point.
 * Code 7 selects the P2/P1 cycle. Code 8 selects in-core oneMKL RAS.
 * v5 retains its 5 GiB correction limit and 1536 MiB block extraction limit.
 * Caller must revalidate stationarity and supply matching physical callbacks.
 * Borrow the live backend of the demag callbacks and one full scalar MFEM
 * index per active row. Preparation copies the free
 * Poisson blocks before invoking the callbacks. No ownership is transferred. */
FULLMAG_FEM_API int fullmag_fem_frequency_domain_solve_driven_response_open_cpu_v5(
    const fullmag_fem_frequency_domain_driven_response_request *request,
    const FullmagFemFrequencyDomainArtifactIdentityV1 *identity,
    fullmag_fem_frequency_domain_apply_with_potential_callback mfem_apply_demag_tangent_with_potential,
    const fullmag_fem_frequency_domain_gpu_direct_options *direct_options,
    const double *exchange_row_scale,
    const double *internal_longitudinal_a_per_m,
    const double *node_volumes_m3,
    const double *node_moments_am2,
    uint64_t row_count,
    uint32_t magnetic_order,
    uint32_t geometry_order,
    uint64_t active_vertex_count,
    const uint32_t *edge_vertices,
    uint64_t edge_vertices_len,
    fullmag_fem_backend *poisson_backend,
    const uint64_t *compact_to_full,
    uint64_t compact_to_full_len,
    double field_norm_sq_a2_m,
    double excitation_phase_rad,
    fullmag_fem_frequency_domain_solve_result *out_result
);

/* As v5, with a required in-core correction budget in [1, 2^36] bytes.
 * Only codes 7, 8 and 9 are valid. Code 9 uses one scaled complex FP32
 * factorization, with the physical operator and GMRES remaining FP64.
 * The budget covers Poisson block extraction and the coupled correction,
 * separately from Krylov storage. No implicit default at the C boundary. */
FULLMAG_FEM_API int fullmag_fem_frequency_domain_solve_driven_response_open_cpu_v6(
    const fullmag_fem_frequency_domain_driven_response_request *request,
    const FullmagFemFrequencyDomainArtifactIdentityV1 *identity,
    fullmag_fem_frequency_domain_apply_with_potential_callback mfem_apply_demag_tangent_with_potential,
    const fullmag_fem_frequency_domain_gpu_direct_options *direct_options,
    const double *exchange_row_scale,
    const double *internal_longitudinal_a_per_m,
    const double *node_volumes_m3,
    const double *node_moments_am2,
    uint64_t row_count,
    uint32_t magnetic_order,
    uint32_t geometry_order,
    uint64_t active_vertex_count,
    const uint32_t *edge_vertices,
    uint64_t edge_vertices_len,
    fullmag_fem_backend *poisson_backend,
    const uint64_t *compact_to_full,
    uint64_t compact_to_full_len,
    double field_norm_sq_a2_m,
    double excitation_phase_rad,
    uint64_t preconditioner_workspace_bytes,
    fullmag_fem_frequency_domain_solve_result *out_result
);

FULLMAG_FEM_API int fullmag_fem_frequency_domain_solve_driven_response(
    const fullmag_fem_frequency_domain_driven_response_request *request,
    fullmag_fem_frequency_domain_solve_result *out_result
);
FULLMAG_FEM_API int fullmag_fem_frequency_domain_solve_driven_response_v9(
    const fullmag_fem_frequency_domain_driven_response_request *request,
    fullmag_fem_frequency_domain_apply_with_potential_callback mfem_apply_demag_tangent_with_potential,
    fullmag_fem_frequency_domain_solve_result *out_result
);
FULLMAG_FEM_API int fullmag_fem_frequency_domain_solve_driven_response_v10(
    const fullmag_fem_frequency_domain_driven_response_request *request,
    fullmag_fem_frequency_domain_apply_with_potential_callback mfem_apply_demag_tangent_with_potential,
    fullmag_fem_frequency_domain_solve_result *out_result
);
FULLMAG_FEM_API void fullmag_fem_frequency_domain_solve_result_release(
    fullmag_fem_frequency_domain_solve_result *result
);
FULLMAG_FEM_API FullmagFemFrequencyDomainResult fullmag_fem_modal_eigen_solve(
    const FullmagFemModalEigenRequest *request
);
FULLMAG_FEM_API int fullmag_fem_modal_eigen_solve_v20(
    const FullmagFemModalEigenRequest *request,
    FullmagFemFrequencyDomainResultV20 *out_result
);
FULLMAG_FEM_API void fullmag_fem_frequency_domain_result_v20_destroy(
    FullmagFemFrequencyDomainResultV20 *result
);
/* Finalize after the last modal job and before process teardown. If Fullmag
 * initialized SLEPc, call on the runtime owner thread. An externally managed
 * SLEPc runtime remains owned by the caller. */
FULLMAG_FEM_API int fullmag_fem_modal_eigen_gpu_runtime_finalize(void);
/* Call on the owner thread after the last job and backend handle, before
 * unloading the DLL. Standalone MFEM releases its device here. Builds with
 * SLEPc defer exclusively to the modal runtime's ownership rules, since
 * PETSc can finalize MPI. No further solves are permitted. */
FULLMAG_FEM_API int fullmag_fem_process_runtime_finalize_v1(void);
FULLMAG_FEM_API FullmagFemFrequencyDomainResult fullmag_fem_driven_response_solve(
    const FullmagFemDrivenResponseRequest *request
);
FULLMAG_FEM_API void fullmag_fem_frequency_domain_result_destroy(
    FullmagFemFrequencyDomainResult *result
);

FULLMAG_FEM_API fullmag_fem_backend *fullmag_fem_backend_create(
    const fullmag_fem_plan_desc *plan
);

FULLMAG_FEM_API fullmag_fem_backend *fullmag_fem_backend_create_v2(
    const fullmag_fem_plan_desc *plan,
    const fullmag_fem_adaptive_config_v2 *adaptive_config
);

FULLMAG_FEM_API fullmag_fem_backend *fullmag_fem_backend_create_v3(
    const fullmag_fem_plan_desc_v2 *plan,
    const fullmag_fem_adaptive_config_v2 *adaptive_config
);

FULLMAG_FEM_API fullmag_fem_backend *fullmag_fem_backend_create_v4(
    const fullmag_fem_plan_desc_v3 *plan,
    const fullmag_fem_adaptive_config_v2 *adaptive_config
);

FULLMAG_FEM_API fullmag_fem_backend *fullmag_fem_backend_create_v5(
    const fullmag_fem_plan_desc_v4 *plan,
    const fullmag_fem_adaptive_config_v2 *adaptive_config
);

FULLMAG_FEM_API fullmag_fem_backend *fullmag_fem_backend_create_v6(
    const fullmag_fem_plan_desc_v5 *plan,
    const fullmag_fem_adaptive_config_v2 *adaptive_config
);

FULLMAG_FEM_API fullmag_fem_backend *fullmag_fem_backend_create_v7(
    const fullmag_fem_plan_desc_v6 *plan,
    const fullmag_fem_adaptive_config_v2 *adaptive_config
);

FULLMAG_FEM_API int fullmag_fem_get_regional_field_drive_abi_layout(
    fullmag_fem_regional_field_drive_abi_layout *out_layout
);

/* Value of a fullmag_time_expr.v1 program at t_s, by the interpreter the
 * library uses for HOST_EXPRESSION drives (NaN for a malformed program). */
FULLMAG_FEM_API double fullmag_fem_time_expression_eval_v1(
    const double *code,
    uint64_t len,
    double t_s
);

FULLMAG_FEM_API int fullmag_fem_backend_begin_stage(
    fullmag_fem_backend *handle,
    double stage_start_time_s
);
FULLMAG_FEM_API int fullmag_fem_backend_begin_stage_v2(
    fullmag_fem_backend *handle,
    double segment_start_time_s,
    double waveform_origin_time_s
);

#define FULLMAG_FEM_HYSTERESIS_STAGE_CONFIG_V1_ABI_VERSION 1u

typedef struct {
    uint32_t abi_version;
    uint32_t struct_size;
    int32_t has_external_field;
    int32_t precession_enabled;
    int32_t adaptive_enabled;
    int32_t reserved0;
    double external_field_am[3];
    double stage_start_time_s;
    double waveform_origin_time_s;
    double dt_seconds;
    fullmag_fem_relax_stop relax_stop;
    const fullmag_fem_adaptive_config *adaptive_config;
    const fullmag_fem_adaptive_config_v2 *adaptive_config_v2;
} fullmag_fem_hysteresis_stage_config_v1;

/* Reconfigure a persistent native FEM backend handle for the next hysteresis
 * field point or settle step without rebuilding the MFEM mesh, CSR operators,
 * demag solvers (BoomerAMG/cuDSS/FEM-BEM), or preconditioner workspaces.
 * Preserves resident magnetization; updates uniform H_ext, resets stage clock,
 * step counter, completion state, and relaxation/FSAL caches. Rejects calls
 * during an active GPU step attempt. */
FULLMAG_FEM_API int fullmag_fem_backend_reconfigure_hysteresis_stage_v1(
    fullmag_fem_backend *handle,
    const fullmag_fem_hysteresis_stage_config_v1 *config
);

/* Update uniform Gilbert damping `alpha` in-place on a persistent native FEM
 * handle without rebuilding the MFEM mesh, CSR operators, or demag solvers.
 * Rejects handles configured with a per-node `alpha_field` or during an active
 * GPU step attempt. No-op when `alpha` is unchanged. */
FULLMAG_FEM_API int fullmag_fem_backend_set_uniform_damping_v1(
    fullmag_fem_backend *handle,
    double alpha
);

/* ── Hysteresis Supervisor (Zero-Rebuild GPU/CPU Ring Buffer, Perturbation & Thermal Toggle) ── */

#define FULLMAG_FEM_SUPERVISOR_MAX_RING_SLOTS 5u
#define FULLMAG_FEM_SUPERVISOR_PERTURB_RANDOM_TRANSVERSE (1u << 0)
#define FULLMAG_FEM_SUPERVISOR_PERTURB_LOW_K_PERIODIC    (1u << 1)

/* Pre-allocate `slot_count` ring-buffer slots ONCE during session setup
 * (0..=FULLMAG_FEM_SUPERVISOR_MAX_RING_SLOTS; 0 is a clean no-op). On FEM GPU,
 * allocates VRAM slots and ensures nodal coordinates + magnetic bounding box
 * are device-resident at setup; on FEM CPU, pre-allocates host vectors. */
FULLMAG_FEM_API int fullmag_fem_backend_supervisor_alloc_ring_v1(
    fullmag_fem_backend *handle,
    uint32_t slot_count
);

/* Save current authoritative magnetization `m` into `ring[slot]` (async D2D on
 * FEM GPU; memcpy into pre-allocated buffer on FEM CPU). Zero host<->device
 * transfers on the GPU lane. */
FULLMAG_FEM_API int fullmag_fem_backend_supervisor_save_slot_v1(
    fullmag_fem_backend *handle,
    uint32_t slot
);

/* Restore `ring[slot]` into authoritative magnetization `m` (async D2D on FEM
 * GPU; memcpy on FEM CPU), resetting relaxation/FSAL/predictor/adaptive caches. */
FULLMAG_FEM_API int fullmag_fem_backend_supervisor_restore_slot_v1(
    fullmag_fem_backend *handle,
    uint32_t slot
);

/* Apply deterministic Philox-4x32-10 transverse perturbation `(e1, e2) ⊥ m`
 * (mode_flags & 1) and/or vertex-coordinate low-k periodic spatial modes
 * (mode_flags & 2) directly on authoritative magnetization `m` (fused CUDA
 * kernel on FEM GPU; host loop on FEM CPU). Strictly skips non-magnetic,
 * zero-Ms, and frozen DOFs, preserves periodic node classes, re-normalizes `m`,
 * and invalidates cached relaxation/FSAL/predictor/observable state. */
FULLMAG_FEM_API int fullmag_fem_backend_supervisor_perturb_v1(
    fullmag_fem_backend *handle,
    double angle_rad,
    uint32_t mode_flags,
    uint64_t seed
);

/* Pre-allocate thermal brown host/device buffers and variational Ms-weighted
 * nodal volumes ONCE during session setup while keeping `temperature == 0.0`,
 * so subsequent runtime `set_thermal_v1` toggles perform zero allocations. */
FULLMAG_FEM_API int fullmag_fem_backend_supervisor_prepare_thermal_v1(
    fullmag_fem_backend *handle
);

/* In-place runtime thermal bath toggle on FEM GPU & FEM CPU.
 * `temperature_k == 0.0` disables thermal field generation with 0 runtime cost
 * while retaining pre-allocated buffers. `temperature_k > 0.0` enables Brown
 * thermal noise with `thermal_seed` without rebuilding mesh/operators/demag. */
FULLMAG_FEM_API int fullmag_fem_backend_set_thermal_v1(
    fullmag_fem_backend *handle,
    double temperature_k,
    uint64_t thermal_seed
);

/* Bind the first thermal interval of a continuing trajectory before stepping.
 * Local step and physical clocks remain unchanged. */
FULLMAG_FEM_API int fullmag_fem_backend_set_thermal_interval_offset_v1(
    fullmag_fem_backend *handle, uint64_t interval_offset);

/* In-place integrator switch on FEM GPU & FEM CPU without rebuilding operators
 * or reallocating GPU stage buffers. Always permits FULLMAG_FEM_INTEGRATOR_HEUN
 * or any integrator fitting within the pre-allocated RK stage workspace. */
FULLMAG_FEM_API int fullmag_fem_backend_set_integrator_v1(
    fullmag_fem_backend *handle,
    fullmag_fem_integrator integrator
);

FULLMAG_FEM_API int fullmag_fem_backend_set_gpu_execution_request_v1(
    fullmag_fem_backend *handle,
    fullmag_fem_gpu_execution_request_v1 request
);

FULLMAG_FEM_API int fullmag_fem_backend_reconfigure_regional_field_drives(
    fullmag_fem_backend *handle,
    const fullmag_fem_regional_field_drive_desc *drives,
    uint64_t drive_count,
    double stage_start_time_s
);

FULLMAG_FEM_API int fullmag_fem_backend_invalidate_fsal(fullmag_fem_backend *handle);

/* Install or clear a per-node curvilinear interface normal field for
 * conventional interfacial DMI. Passing all NULL pointers with len == 0 clears
 * the spatial field and restores the uniform plan normal. When len > 0, len
 * must match the mesh node count and every vector must be finite with
 * norm > 1e-8 (normalized on upload). Rebuilds GPU CSR state when allocated. */
FULLMAG_FEM_API int fullmag_fem_backend_set_dmi_normal_field_v1(
    fullmag_fem_backend *handle,
    const double *nx,
    const double *ny,
    const double *nz,
    uint64_t len);

/* Install or clear the append-only CPU stage Oersted callback. Passing NULL
 * clears the hook and invalidates FSAL. The callback is never used by the
 * GPU RK path. */
FULLMAG_FEM_API int fullmag_fem_backend_set_stage_oersted_callback_v1(
    fullmag_fem_backend *handle,
    const fullmag_fem_stage_oersted_callback_v1 *callback);

/* Install or clear a separable scaled Oersted basis field H_oe(t) = I(t) * H_0
 * for GPU or CPU RK evaluation at the stage time.
 * Passing basis_h_xyz == NULL clears the scaled basis field and invalidates
 * FSAL. When envelope == NULL, a constant multiplier of 1.0 is used. */
FULLMAG_FEM_API int fullmag_fem_backend_set_oersted_scaled_field_v1(
    fullmag_fem_backend *handle,
    const double *basis_h_xyz,
    uint64_t basis_h_len,
    const fullmag_fem_sot_envelope_desc *envelope);

/* Install or clear the append-only CPU reciprocal transport torque callback.
 * Passing NULL clears the hook and invalidates FSAL. */
FULLMAG_FEM_API int fullmag_fem_backend_set_stage_transport_callback_v1(
    fullmag_fem_backend *handle,
    const fullmag_fem_stage_transport_callback_v1 *callback);

FULLMAG_FEM_API int fullmag_fem_backend_step(
    fullmag_fem_backend *handle,
    double dt_seconds,
    fullmag_fem_step_stats *out_stats
);

/* A single RK45 attempt bounded by the physical stage end. The interval must
 * be positive and shorter than dt_min. A rejected attempt restores state. */
FULLMAG_FEM_API int fullmag_fem_backend_step_bounded_rk45_stage_end(
    fullmag_fem_backend *handle,
    double dt_seconds,
    fullmag_fem_step_stats *out_stats
);

FULLMAG_FEM_API int fullmag_fem_backend_relax_step(
    fullmag_fem_backend *handle,
    fullmag_fem_relax_algorithm algorithm,
    fullmag_fem_step_stats *out_stats
);

/* Full magnetic control order, including zeros on air-only DOFs.
 * The two count-sized output buffers must be disjoint. */
FULLMAG_FEM_API int fullmag_fem_backend_copy_mapped_dg0_measures_v1(
    fullmag_fem_backend *handle,
    double *out_volumes_m3,
    double *out_moments_am2,
    uint64_t count
);

/* Fresh field evaluation on the current state without advancing time or PG-BB.
 * On success returns max |m x H| and its Poisson-error upper bound, both A/m.
 * A successful measurement alone is not a stationarity decision. */
FULLMAG_FEM_API int fullmag_fem_backend_mapped_dg0_stationarity_v1(
    fullmag_fem_backend *handle,
    double *out_max_torque_apm,
    double *out_upper_apm
);

FULLMAG_FEM_API int fullmag_fem_backend_set_interrupt_poll(
    fullmag_fem_backend *handle,
    fullmag_fem_interrupt_poll_fn poll_fn,
    void *user_data
);

/* Per-context FEM GPU projected-gradient BB direction. Set before stepping.
 * 0=auto (qualified cooperative exchange-mass PCG when eligible),
 * 1=raw tangent gradient, 2=exchange mass (fail closed if unavailable).
 * This does not alter Poisson policy, physical gradients or convergence. */
FULLMAG_FEM_API int fullmag_fem_backend_set_gpu_bb_preconditioner(
    fullmag_fem_backend *handle, uint32_t policy);

#define FULLMAG_FEM_GPU_BB_PRECONDITIONER_STATUS_ABI_VERSION 1u

typedef struct fullmag_fem_gpu_bb_preconditioner_status {
    uint32_t abi_version;         /* FULLMAG_FEM_GPU_BB_PRECONDITIONER_STATUS_ABI_VERSION */
    uint32_t struct_size;         /* sizeof(fullmag_fem_gpu_bb_preconditioner_status) */
    uint32_t requested_policy;    /* 0=auto, 1=none, 2=exchange_mass */
    uint32_t resolved_enabled;    /* 0=false, 1=true */
    uint64_t last_iterations;
    double last_relative_residual;
    const char *solver_kind;         /* static literal: "cooperative_device_pcg" | "not_used" */
    const char *preconditioner_kind; /* static literal: "device_jacobi" | "not_used" */
    const char *fallback_reason;     /* static literal: "" | "policy_none" | ... */
} fullmag_fem_gpu_bb_preconditioner_status;

FULLMAG_FEM_API int fullmag_fem_backend_get_gpu_bb_preconditioner_status(
    const fullmag_fem_backend *handle,
    fullmag_fem_gpu_bb_preconditioner_status *out_status);

FULLMAG_FEM_API int fullmag_fem_backend_export_demag_poisson_sparse_blocks(
    fullmag_fem_backend *handle,
    fullmag_fem_demag_poisson_sparse_blocks *out_blocks);

FULLMAG_FEM_API void fullmag_fem_demag_poisson_sparse_blocks_destroy(
    fullmag_fem_demag_poisson_sparse_blocks *blocks);

FULLMAG_FEM_API int fullmag_fem_backend_set_step_profile(
    fullmag_fem_backend *handle,
    int enabled
);

FULLMAG_FEM_API int fullmag_fem_backend_copy_field_f64(
    fullmag_fem_backend *handle,
    fullmag_fem_observable observable,
    double *out_xyz,
    uint64_t out_len
);

/* Internal scientific handoff: copy the magnetic-domain LLG field, never the
 * full-domain visualization field used by the public observable API. */
FULLMAG_FEM_API int fullmag_fem_backend_copy_linearization_field_f64(
    fullmag_fem_backend *handle,
    fullmag_fem_observable observable,
    double *out_xyz,
    uint64_t out_len
);

FULLMAG_FEM_API int fullmag_fem_backend_average_m_for_nodes_f64(
    fullmag_fem_backend *handle,
    const uint32_t *node_indices,
    uint64_t node_count,
    double *out_xyz,
    uint64_t out_len
);

/* Exact element-set average for element-DG0 Ms. Element indices are zero-based
 * positions in the cell_types/CSR arrays, not cell_global_ordinals.
 * Inactive elements are ignored and duplicate
 * indices have set semantics. Requires a non-empty element set and an
 * element-DG0 Ms realization. */
FULLMAG_FEM_API int fullmag_fem_backend_average_m_for_elements_f64(
    fullmag_fem_backend *handle,
    const uint32_t *element_indices,
    uint64_t element_count,
    double *out_xyz,
    uint64_t out_len
);

/*
 * Begin a native FEM field snapshot.
 *
 * GPU-backed observables are staged through private device buffers and pinned
 * host memory on a snapshot stream before `wait` exposes an AoS f64 payload:
 *   [x0,y0,z0, x1,y1,z1, ...]
 *
 * CPU-only or host-only observables fall back to the synchronous host field
 * copy path while preserving the same payload layout.
 */
FULLMAG_FEM_API fullmag_fem_field_snapshot *fullmag_fem_backend_begin_field_snapshot(
    fullmag_fem_backend *handle,
    fullmag_fem_observable observable
);

/*
 * Begin a native FEM preview snapshot.
 *
 * FEM previews currently expose the full mesh-node vector payload in the same
 * AoS f64 layout as field snapshots. GPU-backed observables use the same
 * private staging/pinned-host path as field snapshots.
 */
FULLMAG_FEM_API fullmag_fem_preview_snapshot *fullmag_fem_backend_begin_preview_snapshot(
    fullmag_fem_backend *handle,
    fullmag_fem_observable observable
);

/*
 * Wait for a native FEM field snapshot and expose the owned payload pointer.
 * The returned pointer remains valid until the snapshot handle is destroyed.
 */
FULLMAG_FEM_API int fullmag_fem_field_snapshot_wait(
    fullmag_fem_field_snapshot *snapshot,
    const void **out_data,
    uint64_t *out_len_bytes,
    fullmag_fem_snapshot_desc *out_desc
);

/*
 * Wait for a native FEM preview snapshot and expose the owned payload pointer.
 * The returned pointer remains valid until the snapshot handle is destroyed.
 */
FULLMAG_FEM_API int fullmag_fem_preview_snapshot_wait(
    fullmag_fem_preview_snapshot *snapshot,
    const void **out_data,
    uint64_t *out_len_bytes,
    fullmag_fem_snapshot_desc *out_desc
);

/*
 * Return nonzero when a native FEM preview snapshot can be consumed without
 * blocking in `fullmag_fem_preview_snapshot_wait`.
 */
FULLMAG_FEM_API int fullmag_fem_preview_snapshot_ready(fullmag_fem_preview_snapshot *snapshot);

/*
 * Return nonzero when a native FEM field snapshot can be consumed without
 * blocking in `fullmag_fem_field_snapshot_wait`.
 */
FULLMAG_FEM_API int fullmag_fem_field_snapshot_ready(fullmag_fem_field_snapshot *snapshot);

FULLMAG_FEM_API void fullmag_fem_field_snapshot_destroy(fullmag_fem_field_snapshot *snapshot);
FULLMAG_FEM_API void fullmag_fem_preview_snapshot_destroy(fullmag_fem_preview_snapshot *snapshot);

FULLMAG_FEM_API int fullmag_fem_backend_upload_magnetization_f64(
    fullmag_fem_backend *handle,
    const double *m_xyz,
    uint64_t len
);

/*
 * Restore one exact accepted state for deterministic fixed-step LLG
 * continuation. The magnetization is validated and installed without
 * normalization or periodic projection. This ABI is restricted to FP64,
 * fixed-step Heun/RK4, without adaptive stepping, demag warm-start, thermal
 * noise, periodic/frozen constraints, or stateful interaction callbacks.
 * Call only on a fresh stage before its first accepted step. V1 accepts
 * stages without Relax stop criteria. Relax requires the control record in V2.
 */
FULLMAG_FEM_API int fullmag_fem_backend_restore_accepted_state_v1(
    fullmag_fem_backend *handle,
    const double *m_xyz,
    uint64_t len,
    uint64_t accepted_step,
    double accepted_time_s,
    double waveform_origin_time_s
);

#define FULLMAG_FEM_ACCEPTED_CONTROL_MAX_BYTES_V1 1024u

/*
 * Export the controller at exactly the supplied accepted step and
 * absolute time. Pass a buffer of FULLMAG_FEM_ACCEPTED_CONTROL_MAX_BYTES_V1
 * bytes. On success, written is the number of portable opaque bytes to retain
 * with this step's magnetization. On error, written is zero when supplied.
 */
FULLMAG_FEM_API int fullmag_fem_backend_export_accepted_control_v1(
    fullmag_fem_backend *handle,
    uint64_t accepted_step,
    double accepted_time_s,
    uint8_t *out,
    uint64_t capacity,
    uint64_t *written
);

/*
 * Restore the field and the matching control record to a fresh stage.
 * Fixed Heun/RK4 keeps the original record for simple stages and Relax.
 * Time stages can also use deterministic adaptive RK23, fresh airbox demag,
 * prescribed regional drives, or fixed-step Brown noise with a fixed seed.
 * The caller must bind the full plan, mesh and drives. Step, absolute time,
 * waveform origin, integrator and stop policy must match the captured stage.
 * All input validation precedes installation. The caller retains the field
 * and control from a single checkpoint as one unit.
 */
FULLMAG_FEM_API int fullmag_fem_backend_restore_accepted_state_v2(
    fullmag_fem_backend *handle,
    const double *m_xyz,
    uint64_t len,
    uint64_t accepted_step,
    double accepted_time_s,
    double waveform_origin_time_s,
    const uint8_t *control,
    uint64_t control_len
);

/*
 * Retain the CPU Poisson initial guess and any reusable RK23 derivative
 * in the same checkpoint as the accepted state. Query the byte count with
 * a null output and zero capacity. Restore after the initial snapshot and
 * before the next step on the same mesh, plan and build.
 */
FULLMAG_FEM_API int fullmag_fem_backend_export_cpu_poisson_v1(
    fullmag_fem_backend *handle,
    uint8_t *out,
    uint64_t capacity,
    uint64_t *written
);
FULLMAG_FEM_API int fullmag_fem_backend_restore_cpu_poisson_v1(
    fullmag_fem_backend *handle,
    const uint8_t *data,
    uint64_t len
);

/*
 * Apply the native demag tangent operator to the supplied tangent
 * magnetization field.
 *
 * The returned AoS field is the direct fresh demag solve:
 *   H_demag(delta_m)
 *
 * This entrypoint is intended for frequency-domain matrix-free providers. It
 * uses the backend's fresh demag solver path rather than frozen-field cache
 * reuse.
 */
FULLMAG_FEM_API int fullmag_fem_backend_apply_demag_tangent_f64(
    fullmag_fem_backend *handle,
    const double *delta_m_xyz,
    uint64_t delta_m_len,
    double *out_delta_h_demag_xyz,
    uint64_t out_len
);

FULLMAG_FEM_API int fullmag_fem_backend_apply_demag_tangent_with_potential_f64(
    fullmag_fem_backend *handle,
    const double *delta_m_xyz,
    uint64_t delta_m_len,
    double *out_delta_h_demag_xyz,
    uint64_t out_len,
    double *out_delta_phi,
    uint64_t out_phi_len
);

/* Explicit managed OpenMPI/PMIx default configuration passed across FFI
 * before MPI initialization without process-global Rust env mutation. */
#define FULLMAG_FEM_MANAGED_OPENMPI_CONFIG_ABI_VERSION 1u
typedef struct {
    const char *key;
    const char *value;
} fullmag_fem_env_default_kv_v1;

typedef struct {
    uint32_t abi_version;
    uint32_t struct_size;
    const fullmag_fem_env_default_kv_v1 *defaults;
    uint64_t default_count;
} fullmag_fem_managed_openmpi_config_v1;

FULLMAG_FEM_API int fullmag_fem_configure_managed_openmpi_v1(
    const fullmag_fem_managed_openmpi_config_v1 *config
);

/* Read the backend's current physical time in seconds directly from host state
 * with zero GPU synchronization, field evaluation, or device-to-host transfer. */
FULLMAG_FEM_API int fullmag_fem_backend_current_time(
    const fullmag_fem_backend *handle,
    double *out_time_seconds
);

FULLMAG_FEM_API int fullmag_fem_backend_snapshot_stats(
    fullmag_fem_backend *handle,
    fullmag_fem_step_stats *out_stats
);

/* Observe CPU stages with reciprocal transport and/or Oersted callbacks.
 * Supply one independent evaluator for each installed source, NULL otherwise.
 * These evaluators borrow their user_data only until this call returns. Their
 * attempt hooks are never invoked. No time, history or stream index advances. */
FULLMAG_FEM_API int fullmag_fem_backend_snapshot_stats_with_sources_v1(
    fullmag_fem_backend *handle,
    fullmag_fem_step_stats *out_stats,
    const fullmag_fem_stage_transport_callback_v1 *transport,
    const fullmag_fem_stage_oersted_callback_v1 *oersted
);

/* Evaluate the prescribed initial magnetic state without integration. A
 * device context must provide a complete static operator receipt. Read the
 * requested field through fullmag_fem_backend_copy_linearization_field_f64. */
FULLMAG_FEM_API int fullmag_fem_backend_static_field_probe_v1(
    fullmag_fem_backend *handle,
    fullmag_fem_step_stats *out_stats
);

FULLMAG_FEM_API int fullmag_fem_backend_snapshot_endpoint_cache_telemetry_v1(
    fullmag_fem_backend *handle,
    fullmag_fem_endpoint_cache_telemetry_v1 *out_telemetry
);

FULLMAG_FEM_API int fullmag_fem_backend_snapshot_cpu_fixed_coupling_v1(
    fullmag_fem_backend *handle,
    fullmag_fem_cpu_fixed_coupling_v1 *out_telemetry
);

FULLMAG_FEM_API int fullmag_fem_backend_snapshot_representation_receipt_v1(
    fullmag_fem_backend *handle,
    fullmag_fem_representation_receipt_v1 *out_receipt
);

/*
 * Snapshot the complete native local-node index map metadata from one live
 * backend handle.  The caller must initialize abi_version and struct_size;
 * the function writes the output only after the MFEM and periodic maps have
 * both passed their fail-closed validation.
 */
FULLMAG_FEM_API int fullmag_fem_backend_snapshot_local_node_map_v1(
    fullmag_fem_backend *handle,
    fullmag_fem_local_node_map_v1 *out_map
);

/*
 * Copy the complete native local-node index maps.  Every length must exactly
 * match the metadata from the same handle and expected_revision must equal
 * core_periodic_map_revision.  No output array is written when validation
 * fails.  Arrays are respectively canonical-node -> MFEM local DOF,
 * local-node -> core periodic class, and core class -> representative node;
 * the caller must provide distinct non-overlapping output buffers.
 */
FULLMAG_FEM_API int fullmag_fem_backend_copy_local_node_map_v1(
    fullmag_fem_backend *handle,
    uint64_t expected_revision,
    uint32_t *local_to_mfem_dof,
    uint64_t local_to_mfem_dof_len,
    uint32_t *local_to_core_class,
    uint64_t local_to_core_class_len,
    uint32_t *class_representatives,
    uint64_t class_representatives_len
);

/*
 * Copy a bounded chunk of the actual finalized MFEM vertex coordinates from
 * one live backend handle.  The caller supplies the expected complete node
 * and cell counts, a node range, and an output length in doubles (exactly
 * node_count * 3).  The producer validates the live scalar H1/P1 space and
 * the coordinates against the handle's canonical Context before writing.
 * This is a cold terminal snapshot API: callers must exclude concurrent
 * solver/context mutation and must consume every chunk before publishing a
 * digest.  It exposes a projection, not a complete MeshIR/v3 artifact.
 */
FULLMAG_FEM_API int fullmag_fem_backend_copy_local_node_geometry_v1(
    fullmag_fem_backend *handle,
    uint64_t expected_total_nodes,
    uint64_t expected_total_cells,
    uint64_t first_node,
    uint64_t node_count,
    double *out_nodes_xyz,
    uint64_t out_nodes_xyz_len
);

/*
 * Copy a bounded chunk of actual MFEM cell geometry/connectivity.  Each cell
 * occupies nine u32 values: the stable Fullmag cell type followed by eight
 * vertex slots; unused slots are zero.  The output length is exactly
 * cell_count * 9.  The same cold terminal and caller-owned snapshot rules as
 * the node projection apply.
 */
FULLMAG_FEM_API int fullmag_fem_backend_copy_local_cell_geometry_v1(
    fullmag_fem_backend *handle,
    uint64_t expected_total_nodes,
    uint64_t expected_total_cells,
    uint64_t first_cell,
    uint64_t cell_count,
    uint32_t *out_cells,
    uint64_t out_cells_len
);

FULLMAG_FEM_API int fullmag_fem_backend_solver_attempt_count_v1(
    fullmag_fem_backend *handle,
    uint64_t *out_count
);

FULLMAG_FEM_API int fullmag_fem_backend_copy_solver_attempts_v1(
    fullmag_fem_backend *handle,
    fullmag_fem_solver_attempt_record_v1 *out_records,
    uint64_t capacity,
    uint64_t *out_count
);

FULLMAG_FEM_API int fullmag_fem_backend_copy_solver_attempts_v2(
    fullmag_fem_backend *handle,
    fullmag_fem_solver_attempt_record_v2 *out_records,
    uint64_t capacity,
    uint64_t *out_count
);

FULLMAG_FEM_API int fullmag_fem_backend_take_accepted_energy_proof_v1(
    fullmag_fem_backend *handle,
    fullmag_fem_accepted_energy_proof_v1 *out_proof
);

FULLMAG_FEM_API int fullmag_fem_backend_stage_completion(
    fullmag_fem_backend *handle,
    fullmag_fem_stage_completion *out_completion
);

FULLMAG_FEM_API int fullmag_fem_backend_get_device_info(
    fullmag_fem_backend *handle,
    fullmag_fem_device_info *out_info
);

FULLMAG_FEM_API int fullmag_fem_get_runtime_build_info(
    fullmag_fem_runtime_build_info *out_info
);
FULLMAG_FEM_API int fullmag_fem_get_runtime_build_info_v2(
    fullmag_fem_runtime_build_info_v2 *out_info
);

FULLMAG_FEM_API int fullmag_fem_backend_get_transfer_audit(
    fullmag_fem_backend *handle,
    fullmag_fem_transfer_audit *out_audit
);

FULLMAG_FEM_API int fullmag_fem_backend_get_gpu_state_info(
    fullmag_fem_backend *handle,
    fullmag_fem_gpu_state_info *out_info
);

/*
 * Returns the initialized GPU Poisson AMG coarse-cycle relax type, or -1
 * when not applicable.
 */
FULLMAG_FEM_API int fullmag_fem_backend_get_gpu_demag_amg_coarse_relax_type_v1(
    fullmag_fem_backend *handle,
    int32_t *out_relax_type
);

/*
 * Linear-solver realization of the initialized device GPU demag workspace
 * (`device_hypre_poisson` or `device_hypre_fem_bem`, docs/physics/0997).
 * UNAVAILABLE when no such workspace is ready: demag disabled, FEM CPU, or
 * the explicit hybrid CPU-Poisson mode.
 */
typedef enum {
    FULLMAG_FEM_GPU_DEMAG_LINEAR_SOLVER_UNAVAILABLE = 0,
    FULLMAG_FEM_GPU_DEMAG_LINEAR_SOLVER_HYPRE_KRYLOV = 1,
    FULLMAG_FEM_GPU_DEMAG_LINEAR_SOLVER_CUDSS_DIRECT = 2,
    FULLMAG_FEM_GPU_DEMAG_LINEAR_SOLVER_CUDSS_FP32_REFINED = 3,
} fullmag_fem_gpu_demag_linear_solver_v1;

FULLMAG_FEM_API int fullmag_fem_backend_get_gpu_demag_linear_solver_v1(
    fullmag_fem_backend *handle,
    uint32_t *out_linear_solver
);

typedef struct fullmag_fem_gpu_demag_linear_solver_provenance_v1 {
    uint32_t requested_strategy;     /* fullmag_fem_gpu_demag_solver_strategy_v1 */
    uint32_t resolved_linear_solver; /* fullmag_fem_gpu_demag_linear_solver_v1 */
    uint32_t fallback_reason;        /* fullmag_fem_gpu_demag_fallback_reason_v1 */
    uint32_t reserved;               /* zero */
    uint64_t estimated_device_peak_bytes;
    uint64_t device_budget_bytes;
    uint64_t factor_nnz;
    uint64_t factor_device_bytes;
} fullmag_fem_gpu_demag_linear_solver_provenance_v1;

FULLMAG_FEM_API int fullmag_fem_backend_get_gpu_demag_linear_solver_provenance_v1(
    const fullmag_fem_backend *handle,
    fullmag_fem_gpu_demag_linear_solver_provenance_v1 *out_provenance
);

FULLMAG_FEM_API int fullmag_fem_backend_get_gpu_rk_plan_info(
    fullmag_fem_backend *handle,
    fullmag_fem_gpu_rk_plan_info *out_info
);

/*
 * Validate the complete native GPU RK operator plan before a stage starts.
 * This is intentionally separate from the descriptive plan-info query: strict
 * callers need the same mask-level validation used by the CUDA step preflight.
 */
FULLMAG_FEM_API int fullmag_fem_backend_validate_strict_gpu_rk_plan(
    fullmag_fem_backend *handle
);

FULLMAG_FEM_API int fullmag_fem_backend_gpu_execution_receipt_v1(
    fullmag_fem_backend *handle,
    fullmag_fem_gpu_execution_receipt_v1 *out_receipt
);

/* Effective CUDA wait scheduling mode captured during GPU context setup. */
FULLMAG_FEM_API int fullmag_fem_backend_get_cuda_wait_mode_provenance_v1(
    fullmag_fem_backend *handle,
    fullmag_cuda_wait_mode_provenance_v1 *out_provenance
);

FULLMAG_FEM_API int fullmag_fem_backend_demag_fem_bem_provenance_v1(
    fullmag_fem_backend *handle,
    fullmag_fem_demag_fem_bem_provenance_v1 *out_provenance
);

FULLMAG_FEM_API int fullmag_fem_backend_gpu_performance_snapshot_v1(
    fullmag_fem_backend *handle,
    fullmag_fem_gpu_performance_snapshot_v1 *out_snapshot
);

FULLMAG_FEM_API int fullmag_fem_backend_upload_strain(
    fullmag_fem_backend *handle,
    const double *strain_voigt,
    uint64_t len,
    int uniform
);

FULLMAG_FEM_API const char *fullmag_fem_backend_last_error(fullmag_fem_backend *handle);

FULLMAG_FEM_API void fullmag_fem_backend_destroy(fullmag_fem_backend *handle);

/* ── GPU Dense Generalized Eigenvalue Solver (Etap A4) ────────────────────
 *
 * Solves the real symmetric generalized eigenproblem  K·x = λ·M·x  on the
 * GPU using cuSolverDN `cusolverDnDsygvd`.  Both K and M must be supplied
 * as packed, column-major, lower-triangular dense arrays of n×n doubles.
 *
 * On output, `out_eigenvalues` receives n eigenvalues in ascending order and
 * `out_eigenvectors` receives the corresponding eigenvectors stored as
 * column-major n×n matrix (column i = eigenvector i).
 *
 * When CUDA + cuSolver are not available at build time or at runtime this
 * function returns FULLMAG_FEM_ERR_UNAVAILABLE, filling `out_reason` with a
 * human-readable explanation (up to reason_len bytes including null terminator).
 *
 * Returns FULLMAG_FEM_OK on success, or a negative error code otherwise.
 */
typedef struct {
    const double *k_lower_col_major;  /* stiffness matrix, lower triangle, col-major, n*n doubles */
    const double *m_lower_col_major;  /* mass matrix,      lower triangle, col-major, n*n doubles */
    uint32_t      n;                  /* matrix dimension (number of active DOF) */
    uint32_t      n_eigenvalues;      /* how many eigenvalues/vectors to return (≤ n) */
    double       *out_eigenvalues;    /* caller-allocated, n_eigenvalues doubles    */
    double       *out_eigenvectors;   /* caller-allocated, n * n_eigenvalues doubles, col-major */
    char         *out_reason;         /* optional: human-readable error/warning, may be NULL */
    uint32_t      reason_len;         /* capacity of out_reason buffer (including null) */
} fullmag_fem_eigen_dense_desc;

FULLMAG_FEM_API int fullmag_fem_eigen_dense(fullmag_fem_eigen_dense_desc *desc);

/* ── Append-only FEM Mechanics & Coupled Magnon-Polaron ABI v1 ── */

#define FULLMAG_FEM_MECHANICS_DESC_V1_ABI_VERSION 1u

typedef struct fullmag_fem_elastic_region_desc_v1 {
    uint32_t cell_marker;              /* canonical region marker in Omega_mech (> 0) */
    uint32_t symmetry_class;           /* 0=Isotropic, 1=Cubic, 2=Hexagonal, 3=Trigonal3m, 4=Tetragonal, 5=Orthorhombic, 6=AnisotropicVoigt21 */
    double density_kg_per_m3;
    double c_voigt_upper_pa[21];       /* row-major upper triangle of 6x6 Voigt stiffness [11,22,33,23,13,12] */
    double crystal_rotation_row_major[9]; /* R in SO(3): crystal axes -> lab frame */
    double eta_mass_per_s;             /* mass-proportional damping eta_M >= 0 */
    double eta_kv_voigt_upper_pa_s[21];/* Kelvin-Voigt viscosity eta_KV >= 0 */
    double b_mel_constants_pa[4];      /* [B1, B2, 0, 0] for cubic or [B1..B4] for hexagonal */
    uint32_t include_lattice_rotation; /* 0 or 1 (Melcher rotational stress sigma^rot) */
    uint32_t reserved_pad;
} fullmag_fem_elastic_region_desc_v1;

typedef struct fullmag_fem_mech_bc_desc_v1 {
    uint32_t facet_marker;
    uint32_t bc_kind;                  /* 1=DirichletClamped, 2=SlipNormal, 3=TractionDrive, 4=LysmerKuhlemeyer, 5=AdeCfsPml */
    double value_xyz[3];               /* u_D [m] or t_drive [Pa] */
    double pml_width_m;                /* for bc_kind == 5 (AdeCfsPml) */
    double pml_target_reflection;      /* R_0 */
    double pml_f0_hz;                  /* f_0 [Hz] */
    uint32_t waveform_drive_index;
    uint32_t reserved_pad;
} fullmag_fem_mech_bc_desc_v1;

typedef struct fullmag_fem_acoustic_drive_desc_v1 {
    uint32_t drive_kind;               /* 1=IdtSurface, 2=PicosecondLaserStrain, 3=HarmonicTraction */
    uint32_t target_marker;            /* facet_marker or cell_marker */
    double geometry_params[8];
    double waveform_params[8];
} fullmag_fem_acoustic_drive_desc_v1;

typedef struct fullmag_fem_mechanics_desc_v1 {
    uint32_t abi_version;              /* FULLMAG_FEM_MECHANICS_DESC_V1_ABI_VERSION */
    uint32_t struct_size;              /* sizeof(fullmag_fem_mechanics_desc_v1) */
    uint32_t mode;                     /* 0=Disabled, 1=PrescribedStrain, 2=Quasistatic, 3=Elastodynamic */
    uint32_t displacement_order;       /* p_u in {1, 2} */
    uint32_t time_scheme;              /* 1=GeneralizedAlpha, 2=CentralDifference, 3=TangentPlaneImex */
    uint32_t linear_solver_policy;     /* 0=Auto, 1=CudssDirect, 2=MklPardiso, 3=Mumps, 4=HypreBoomerAmg */
    double rho_inf;
    double mech_rel_tol;
    double dt_refactor_min_ratio;      /* default 0.80 (opt. 0.50) */
    double dt_refactor_max_ratio;      /* default 1.25 (opt. 2.00) */
    uint32_t max_frozen_pcg_iters;     /* budget 12 for [0.80,1.25] or 24 for [0.50,2.00]; explicit ||b-Ax||_2 acceptance */
    uint32_t strong_coupling_corrector;
    double thermal_temperature_k;
    uint64_t thermal_rng_seed;
    const fullmag_fem_elastic_region_desc_v1 *regions;
    uint64_t region_count;
    const fullmag_fem_mech_bc_desc_v1 *boundary_conditions;
    uint64_t boundary_condition_count;
    const fullmag_fem_acoustic_drive_desc_v1 *acoustic_drives;
    uint64_t acoustic_drive_count;
} fullmag_fem_mechanics_desc_v1;

typedef struct fullmag_fem_magnon_polaron_desc_v1 {
    uint32_t abi_version;
    uint32_t struct_size;
    fullmag_fem_backend *backend_handle;
    const fullmag_fem_mechanics_desc_v1 *mechanics;
    const double *m0_nodal_soa;
    const double *u0_mech_nodal;
    const double *k_vectors_rad_per_m; /* 3 * k_point_count */
    const double *frequencies_hz;      /* freq_count (for driven_response; NULL for modal_eigen) */
    double target_omega_rad_s;
    double modal_residual_tol;         /* default 1e-8 */
    uint32_t k_point_count;
    uint32_t freq_count;
    uint32_t requested_mode_count;
    uint32_t waveguide_2p5d_axis_z;    /* 0=3D Floquet, 1=2.5D xy cross-section with e^{-i k_z z} */
} fullmag_fem_magnon_polaron_desc_v1;

typedef struct fullmag_fem_magnon_polaron_result_v1 {
    double *out_omega_re_rad_s;
    double *out_omega_im_rad_s;
    double *out_hybridization_chi_ph;
    double *out_max_block_residual;
    double *out_modes_q_u_re_im;       /* optional eigenmodes / driven-response buffer */
} fullmag_fem_magnon_polaron_result_v1;

#if defined(__cplusplus)
static_assert(sizeof(fullmag_fem_gpu_execution_receipt_v1) == 136,
              "frozen fullmag_fem_gpu_execution_receipt_v1 size changed");

static_assert(sizeof(fullmag_fem_elastic_region_desc_v1) == 472,
              "fullmag_fem_elastic_region_desc_v1 size mismatch");
static_assert(alignof(fullmag_fem_elastic_region_desc_v1) == 8,
              "fullmag_fem_elastic_region_desc_v1 align mismatch");
static_assert(offsetof(fullmag_fem_elastic_region_desc_v1, cell_marker) == 0, "cell_marker offset");
static_assert(offsetof(fullmag_fem_elastic_region_desc_v1, symmetry_class) == 4, "symmetry_class offset");
static_assert(offsetof(fullmag_fem_elastic_region_desc_v1, density_kg_per_m3) == 8, "density_kg_per_m3 offset");
static_assert(offsetof(fullmag_fem_elastic_region_desc_v1, c_voigt_upper_pa) == 16, "c_voigt_upper_pa offset");
static_assert(offsetof(fullmag_fem_elastic_region_desc_v1, crystal_rotation_row_major) == 184, "crystal_rotation_row_major offset");
static_assert(offsetof(fullmag_fem_elastic_region_desc_v1, eta_mass_per_s) == 256, "eta_mass_per_s offset");
static_assert(offsetof(fullmag_fem_elastic_region_desc_v1, eta_kv_voigt_upper_pa_s) == 264, "eta_kv_voigt_upper_pa_s offset");
static_assert(offsetof(fullmag_fem_elastic_region_desc_v1, b_mel_constants_pa) == 432, "b_mel_constants_pa offset");
static_assert(offsetof(fullmag_fem_elastic_region_desc_v1, include_lattice_rotation) == 464, "include_lattice_rotation offset");
static_assert(offsetof(fullmag_fem_elastic_region_desc_v1, reserved_pad) == 468, "reserved_pad offset");

static_assert(sizeof(fullmag_fem_mech_bc_desc_v1) == 64,
              "fullmag_fem_mech_bc_desc_v1 size mismatch");
static_assert(alignof(fullmag_fem_mech_bc_desc_v1) == 8,
              "fullmag_fem_mech_bc_desc_v1 align mismatch");
static_assert(offsetof(fullmag_fem_mech_bc_desc_v1, facet_marker) == 0, "facet_marker offset");
static_assert(offsetof(fullmag_fem_mech_bc_desc_v1, bc_kind) == 4, "bc_kind offset");
static_assert(offsetof(fullmag_fem_mech_bc_desc_v1, value_xyz) == 8, "value_xyz offset");
static_assert(offsetof(fullmag_fem_mech_bc_desc_v1, pml_width_m) == 32, "pml_width_m offset");
static_assert(offsetof(fullmag_fem_mech_bc_desc_v1, pml_target_reflection) == 40, "pml_target_reflection offset");
static_assert(offsetof(fullmag_fem_mech_bc_desc_v1, pml_f0_hz) == 48, "pml_f0_hz offset");
static_assert(offsetof(fullmag_fem_mech_bc_desc_v1, waveform_drive_index) == 56, "waveform_drive_index offset");
static_assert(offsetof(fullmag_fem_mech_bc_desc_v1, reserved_pad) == 60, "reserved_pad offset");

static_assert(sizeof(fullmag_fem_acoustic_drive_desc_v1) == 136,
              "fullmag_fem_acoustic_drive_desc_v1 size mismatch");
static_assert(alignof(fullmag_fem_acoustic_drive_desc_v1) == 8,
              "fullmag_fem_acoustic_drive_desc_v1 align mismatch");
static_assert(offsetof(fullmag_fem_acoustic_drive_desc_v1, drive_kind) == 0, "drive_kind offset");
static_assert(offsetof(fullmag_fem_acoustic_drive_desc_v1, target_marker) == 4, "target_marker offset");
static_assert(offsetof(fullmag_fem_acoustic_drive_desc_v1, geometry_params) == 8, "geometry_params offset");
static_assert(offsetof(fullmag_fem_acoustic_drive_desc_v1, waveform_params) == 72, "waveform_params offset");

static_assert(sizeof(fullmag_fem_mechanics_desc_v1) == 128,
              "fullmag_fem_mechanics_desc_v1 size mismatch");
static_assert(alignof(fullmag_fem_mechanics_desc_v1) == 8,
              "fullmag_fem_mechanics_desc_v1 align mismatch");
static_assert(offsetof(fullmag_fem_mechanics_desc_v1, abi_version) == 0, "abi_version offset");
static_assert(offsetof(fullmag_fem_mechanics_desc_v1, struct_size) == 4, "struct_size offset");
static_assert(offsetof(fullmag_fem_mechanics_desc_v1, mode) == 8, "mode offset");
static_assert(offsetof(fullmag_fem_mechanics_desc_v1, displacement_order) == 12, "displacement_order offset");
static_assert(offsetof(fullmag_fem_mechanics_desc_v1, time_scheme) == 16, "time_scheme offset");
static_assert(offsetof(fullmag_fem_mechanics_desc_v1, linear_solver_policy) == 20, "linear_solver_policy offset");
static_assert(offsetof(fullmag_fem_mechanics_desc_v1, rho_inf) == 24, "rho_inf offset");
static_assert(offsetof(fullmag_fem_mechanics_desc_v1, mech_rel_tol) == 32, "mech_rel_tol offset");
static_assert(offsetof(fullmag_fem_mechanics_desc_v1, dt_refactor_min_ratio) == 40, "dt_refactor_min_ratio offset");
static_assert(offsetof(fullmag_fem_mechanics_desc_v1, dt_refactor_max_ratio) == 48, "dt_refactor_max_ratio offset");
static_assert(offsetof(fullmag_fem_mechanics_desc_v1, max_frozen_pcg_iters) == 56, "max_frozen_pcg_iters offset");
static_assert(offsetof(fullmag_fem_mechanics_desc_v1, strong_coupling_corrector) == 60, "strong_coupling_corrector offset");
static_assert(offsetof(fullmag_fem_mechanics_desc_v1, thermal_temperature_k) == 64, "thermal_temperature_k offset");
static_assert(offsetof(fullmag_fem_mechanics_desc_v1, thermal_rng_seed) == 72, "thermal_rng_seed offset");
static_assert(offsetof(fullmag_fem_mechanics_desc_v1, regions) == 80, "regions offset");
static_assert(offsetof(fullmag_fem_mechanics_desc_v1, region_count) == 88, "region_count offset");
static_assert(offsetof(fullmag_fem_mechanics_desc_v1, boundary_conditions) == 96, "boundary_conditions offset");
static_assert(offsetof(fullmag_fem_mechanics_desc_v1, boundary_condition_count) == 104, "boundary_condition_count offset");
static_assert(offsetof(fullmag_fem_mechanics_desc_v1, acoustic_drives) == 112, "acoustic_drives offset");
static_assert(offsetof(fullmag_fem_mechanics_desc_v1, acoustic_drive_count) == 120, "acoustic_drive_count offset");

static_assert(sizeof(fullmag_fem_magnon_polaron_desc_v1) == 88,
              "fullmag_fem_magnon_polaron_desc_v1 size mismatch");
static_assert(alignof(fullmag_fem_magnon_polaron_desc_v1) == 8,
              "fullmag_fem_magnon_polaron_desc_v1 align mismatch");
static_assert(offsetof(fullmag_fem_magnon_polaron_desc_v1, abi_version) == 0, "abi_version offset");
static_assert(offsetof(fullmag_fem_magnon_polaron_desc_v1, struct_size) == 4, "struct_size offset");
static_assert(offsetof(fullmag_fem_magnon_polaron_desc_v1, backend_handle) == 8, "backend_handle offset");
static_assert(offsetof(fullmag_fem_magnon_polaron_desc_v1, mechanics) == 16, "mechanics offset");
static_assert(offsetof(fullmag_fem_magnon_polaron_desc_v1, m0_nodal_soa) == 24, "m0_nodal_soa offset");
static_assert(offsetof(fullmag_fem_magnon_polaron_desc_v1, u0_mech_nodal) == 32, "u0_mech_nodal offset");
static_assert(offsetof(fullmag_fem_magnon_polaron_desc_v1, k_vectors_rad_per_m) == 40, "k_vectors_rad_per_m offset");
static_assert(offsetof(fullmag_fem_magnon_polaron_desc_v1, frequencies_hz) == 48, "frequencies_hz offset");
static_assert(offsetof(fullmag_fem_magnon_polaron_desc_v1, target_omega_rad_s) == 56, "target_omega_rad_s offset");
static_assert(offsetof(fullmag_fem_magnon_polaron_desc_v1, modal_residual_tol) == 64, "modal_residual_tol offset");
static_assert(offsetof(fullmag_fem_magnon_polaron_desc_v1, k_point_count) == 72, "k_point_count offset");
static_assert(offsetof(fullmag_fem_magnon_polaron_desc_v1, freq_count) == 76, "freq_count offset");
static_assert(offsetof(fullmag_fem_magnon_polaron_desc_v1, requested_mode_count) == 80, "requested_mode_count offset");
static_assert(offsetof(fullmag_fem_magnon_polaron_desc_v1, waveguide_2p5d_axis_z) == 84, "waveguide_2p5d_axis_z offset");

static_assert(sizeof(fullmag_fem_magnon_polaron_result_v1) == 40,
              "fullmag_fem_magnon_polaron_result_v1 size mismatch");
static_assert(alignof(fullmag_fem_magnon_polaron_result_v1) == 8,
              "fullmag_fem_magnon_polaron_result_v1 align mismatch");
static_assert(offsetof(fullmag_fem_magnon_polaron_result_v1, out_omega_re_rad_s) == 0, "out_omega_re_rad_s offset");
static_assert(offsetof(fullmag_fem_magnon_polaron_result_v1, out_omega_im_rad_s) == 8, "out_omega_im_rad_s offset");
static_assert(offsetof(fullmag_fem_magnon_polaron_result_v1, out_hybridization_chi_ph) == 16, "out_hybridization_chi_ph offset");
static_assert(offsetof(fullmag_fem_magnon_polaron_result_v1, out_max_block_residual) == 24, "out_max_block_residual offset");
static_assert(offsetof(fullmag_fem_magnon_polaron_result_v1, out_modes_q_u_re_im) == 32, "out_modes_q_u_re_im offset");
#endif

FULLMAG_FEM_API int fullmag_fem_backend_configure_mechanics_v1(
    fullmag_fem_backend *handle,
    const fullmag_fem_mechanics_desc_v1 *desc
);
FULLMAG_FEM_API int fullmag_fem_backend_get_gpu_mechanics_amg_coarse_relax_type_v1(
    fullmag_fem_backend *handle,
    int32_t *out_relax_type
);
FULLMAG_FEM_API int fullmag_fem_backend_get_mechanics_solver_stats_v1(
    fullmag_fem_backend *handle,
    uint32_t *out_max_pcg_iters,
    uint32_t *out_dt_refactor_count,
    double *out_max_rel_residual
);
FULLMAG_FEM_API int fullmag_fem_solve_coupled_magnon_polaron_v1(
    const fullmag_fem_magnon_polaron_desc_v1 *desc,
    fullmag_fem_magnon_polaron_result_v1 *out
);

/* ── Append-only Task 10 FEM CPU Mechanics Ext, Energies, Field Export & Probe ABI ── */
#define FULLMAG_FEM_MECHANICS_EXT_V1_ABI_VERSION 1u
#define FULLMAG_FEM_MECHANICS_ENERGIES_V1_ABI_VERSION 1u

typedef struct fullmag_fem_sponge_abl_desc_v1 {
    uint32_t region_marker;            /* 0 = all mechanical regions, else specific cell_marker */
    uint32_t face_mask;                /* low 6 bits: x-,x+,y-,y+,z-,z+ */
    double thickness_m;
    double max_damping_per_s;
    double exponent;                   /* legacy fallback for ext clients without ABL metadata */
} fullmag_fem_sponge_abl_desc_v1;

typedef enum fullmag_fem_sponge_abl_profile_v1 {
    FULLMAG_FEM_SPONGE_ABL_PROFILE_V1_LINEAR = 0u,
    FULLMAG_FEM_SPONGE_ABL_PROFILE_V1_QUADRATIC = 1u,
    FULLMAG_FEM_SPONGE_ABL_PROFILE_V1_SMOOTHERSTEP = 2u,
    FULLMAG_FEM_SPONGE_ABL_PROFILE_V1_LOGARITHMIC = 3u,
    FULLMAG_FEM_SPONGE_ABL_PROFILE_V1_TANH = 4u
} fullmag_fem_sponge_abl_profile_v1;

typedef struct fullmag_fem_drive_envelope_desc_v1 {
    uint32_t drive_index;              /* index into desc->acoustic_drives */
    uint32_t env_kind;                 /* 0=None, 1=Constant, 2=Sinusoidal, 3=Pulse, 4=PiecewiseLinear, 5=Sinc, 6=Tabulated */
    uint32_t interp_mode;              /* 0=Linear, 1=Previous */
    uint32_t extrap_mode;              /* 0=Zero, 1=Hold, 2=Error */
    double params[4];                  /* kind-specific parameters */
    const double *times_s;             /* for PiecewiseLinear / Tabulated */
    const double *values;              /* for PiecewiseLinear / Tabulated */
    uint64_t point_count;
} fullmag_fem_drive_envelope_desc_v1;

typedef struct fullmag_fem_mech_load_desc_v1 {
    uint32_t load_kind;                /* 1=BodyForce [fx,fy,fz], 2=PrescribedStress [sxx,syy,szz,syz,sxz,sxy] */
    uint32_t region_marker;            /* 0 = all mechanical regions */
    double values[6];
} fullmag_fem_mech_load_desc_v1;

typedef struct fullmag_fem_mechanics_ext_v1 {
    uint32_t abi_version;              /* FULLMAG_FEM_MECHANICS_EXT_V1_ABI_VERSION */
    uint32_t struct_size;              /* sizeof(fullmag_fem_mechanics_ext_v1) */
    uint32_t use_mitc6_ans_eas;        /* 0 or 1 */
    uint32_t use_b_bar_sri;            /* 0 or 1 */
    uint32_t has_explicit_rho_inf;     /* 1 if desc->rho_inf is explicitly authored (allows 0.0!) */
    uint32_t reserved_pad;
    const fullmag_fem_sponge_abl_desc_v1 *sponge_abls;
    uint64_t sponge_abl_count;
    const fullmag_fem_drive_envelope_desc_v1 *drive_envelopes;
    uint64_t drive_envelope_count;
    const fullmag_fem_mech_load_desc_v1 *loads;
    uint64_t load_count;
    double mech_abs_tol;               /* Task 11 append-only: tau_abs (<= 0 => default 1e-18) */
    /* Append-only ABL metadata. Full-size clients supply one entry per sponge_abls element. */
    const double *sponge_abl_ramp_widths_m; /* 0 < ramp_width <= thickness */
    const uint32_t *sponge_abl_profile_kinds; /* fullmag_fem_sponge_abl_profile_v1 */
    const uint32_t *sponge_abl_use_global_bbox; /* 0 = owner bbox, 1 = universe bbox; owner region remains independent */
} fullmag_fem_mechanics_ext_v1;

FULLMAG_FEM_API int fullmag_fem_backend_configure_mechanics_ext_v1(
    fullmag_fem_backend *handle,
    const fullmag_fem_mechanics_desc_v1 *desc,
    const fullmag_fem_mechanics_ext_v1 *ext
);

typedef struct fullmag_fem_mechanics_energies_v1 {
    uint32_t abi_version;
    uint32_t struct_size;
    uint32_t active;
    uint32_t mode;
    uint64_t mech_vertex_count;
    double e_el_j;
    double e_kin_el_j;
    double e_mel_j;
    double elastic_residual_norm;
} fullmag_fem_mechanics_energies_v1;

FULLMAG_FEM_API int fullmag_fem_backend_get_mechanics_energies_v1(
    fullmag_fem_backend *handle,
    fullmag_fem_mechanics_energies_v1 *out_energies
);

/* field_kind: 0=u(3), 1=u_dot(3), 2=eps(6), 3=sigma(6), 4=eden_el(1),
 *             5=eden_mel(1), 6=eden_kin_el(1), 7=omega_rot(3), 8=sigma_rot(3). */
FULLMAG_FEM_API int fullmag_fem_backend_copy_mechanics_field_f64_v1(
    fullmag_fem_backend *handle,
    uint32_t field_kind,
    double *out_buf,
    uint64_t out_len
);

FULLMAG_FEM_API int fullmag_fem_backend_copy_mech_vertex_to_parent_v1(
    fullmag_fem_backend *handle,
    uint32_t *out_indices,
    uint64_t out_len,
    uint64_t *out_count
);

FULLMAG_FEM_API int fullmag_fem_cpu_mechanics_probe_v1(
    const char *case_name,
    char *out_json,
    uint64_t out_json_capacity
);

/* ── Append-only Task 11 FEM GPU Mechanics Probe ABI ── */
FULLMAG_FEM_API int fullmag_fem_gpu_mechanics_probe_v1(
    const char *case_name,
    char *out_json,
    uint64_t out_json_capacity
);

/* ── Append-only Task 12 FEM CPU HPC Probe & Resolved Linear Solver Query ABI ── */
FULLMAG_FEM_API int fullmag_fem_backend_get_mechanics_resolved_solver_v1(
    fullmag_fem_backend *handle,
    char *out_buf,
    uint64_t out_capacity
);

FULLMAG_FEM_API int fullmag_fem_cpu_hpc_probe_v1(
    const char *case_name,
    char *out_json,
    uint64_t out_json_capacity
);

/* ── Append-only Task 13 Coupled Magnon-Polaron Ext & Probe ABI ── */
#define FULLMAG_FEM_MAGNON_POLARON_EXT_V1_ABI_VERSION 1u

typedef struct fullmag_fem_magnon_polaron_ext_v1 {
    uint32_t abi_version;              /* FULLMAG_FEM_MAGNON_POLARON_EXT_V1_ABI_VERSION */
    uint32_t struct_size;              /* sizeof(fullmag_fem_magnon_polaron_ext_v1) */
    uint32_t include_damping;          /* 0 = lossless, 1 = include alpha & D_uu */
    uint32_t use_gpu;                  /* 0 = CPU (SLEPc/PARDISO), 1 = GPU (cuDSS) */
    uint32_t use_sylvester_inertia;    /* 1 = lossless HBAR MUMPS Sylvester inertia windowing */
    uint32_t periodic_axis_mask;       /* bit 0=x, bit 1=y, bit 2=z */
    uint64_t u0_value_count;           /* 0 = 3*n_mech; else 3*n_mech or 3*n_parent (validated!) */
    double omega_min_rad_s;            /* optional frequency window lower bound */
    double omega_max_rad_s;            /* optional frequency window upper bound */
    double h_rf_re_a_m[3];             /* uniform harmonic RF field real part [A/m] */
    double h_rf_im_a_m[3];             /* uniform harmonic RF field imag part [A/m] */
    double *out_absorbed_power_w;      /* optional [freq_count] */
    double *out_disp_amplitude_m;      /* optional [freq_count] */
    double *out_mean_delta_u_re_im;    /* optional [6 * freq_count] */
    uint32_t *out_mode_count_found;    /* optional scalar */
} fullmag_fem_magnon_polaron_ext_v1;

/* Optional, size-tagged extension. Each frequency writes 22 doubles:
 * 3x3 Cartesian chi [response, drive, real/imag], 3 SI block residuals and magnetic volume [m^3].
 * The base prefix keeps the original descriptor and all v1 entrypoints ABI compatible. */
typedef struct fullmag_fem_magnon_polaron_ext_susceptibility_v1 {
    fullmag_fem_magnon_polaron_ext_v1 base;
    double *out_susceptibility;
    uint64_t susceptibility_double_count;
} fullmag_fem_magnon_polaron_ext_susceptibility_v1;

FULLMAG_FEM_API int fullmag_fem_solve_coupled_magnon_polaron_ext_v1(
    const fullmag_fem_magnon_polaron_desc_v1 *desc,
    const fullmag_fem_magnon_polaron_ext_v1 *ext,
    fullmag_fem_magnon_polaron_result_v1 *out
);

/* Maximum cuDSS pivot count, -1 if unavailable, -2 when the algorithm did not use cuDSS. */
FULLMAG_FEM_API int fullmag_fem_solve_coupled_magnon_polaron_diagnostics_v1(
    const fullmag_fem_magnon_polaron_desc_v1 *desc,
    const fullmag_fem_magnon_polaron_ext_v1 *ext,
    fullmag_fem_magnon_polaron_result_v1 *out,
    int32_t *out_max_cudss_pivots
);

/* Optional k-major labels from assembled magnetic and mechanical mass products.
 * branch_id_capacity counts uint32_t slots (k points times requested modes).
 * Missing modes receive UINT32_MAX. The fixed sweep reference is in rad/s.
 * Pass null label/reference outputs for driven response. Existing v1 layouts remain valid. */
FULLMAG_FEM_API int fullmag_fem_solve_coupled_magnon_polaron_tracked_v1(
    const fullmag_fem_magnon_polaron_desc_v1 *desc,
    const fullmag_fem_magnon_polaron_ext_v1 *ext,
    fullmag_fem_magnon_polaron_result_v1 *out,
    int32_t *out_max_cudss_pivots,
    uint32_t *out_branch_ids,
    uint64_t branch_id_capacity,
    double *out_tracking_omega_ref_rad_s
);

/* Optional strain/stress [frequency][parent element][xx,yy,zz,yz,xz,xy][real,imag].
 * tensor_capacity counts doubles for each non-null output. Shear strain is tensorial.
 * Inactive elements are zero. The requested backend performs the original driven solve. */
FULLMAG_FEM_API int fullmag_fem_solve_coupled_magnon_polaron_tensors_v1(
    const fullmag_fem_magnon_polaron_desc_v1 *desc,
    const fullmag_fem_magnon_polaron_ext_v1 *ext,
    fullmag_fem_magnon_polaron_result_v1 *out,
    int32_t *out_max_cudss_pivots,
    uint32_t *out_branch_ids,
    uint64_t branch_id_capacity,
    double *out_tracking_omega_ref_rad_s,
    double *out_strain, double *out_stress, uint64_t tensor_capacity
);

FULLMAG_FEM_API int fullmag_fem_magnon_polaron_probe_v1(
    const char *case_name,
    char *out_json,
    uint64_t out_json_capacity
);

FULLMAG_FEM_API int fullmag_fem_backend_solve_mech_quasistatic_v1(
    fullmag_fem_backend *handle,
    double time_s
);

FULLMAG_FEM_API int fullmag_fem_backend_step_mech_only_v1(
    fullmag_fem_backend *handle,
    double start_time_s,
    double dt_s
);

FULLMAG_FEM_API fullmag_fem_backend *fullmag_fem_backend_create_with_nm_markers_v1(
    const fullmag_fem_plan_desc_v4 *plan,
    const fullmag_fem_adaptive_config_v2 *adaptive_config,
    const uint32_t *non_magnetic_solid_markers,
    uint64_t non_magnetic_solid_marker_count
);

FULLMAG_FEM_API fullmag_fem_backend *fullmag_fem_backend_create_v6_with_nm_markers_v1(
    const fullmag_fem_plan_desc_v5 *plan,
    const fullmag_fem_adaptive_config_v2 *adaptive_config,
    const uint32_t *non_magnetic_solid_markers,
    uint64_t non_magnetic_solid_marker_count
);

FULLMAG_FEM_API fullmag_fem_backend *fullmag_fem_backend_create_v6_with_mtj_ties_v1(
    const fullmag_fem_plan_desc_v5 *plan,
    const fullmag_fem_adaptive_config_v2 *adaptive_config,
    const uint32_t *non_magnetic_solid_markers,
    uint64_t non_magnetic_solid_marker_count,
    const uint32_t *scalar_potential_tie_pairs,
    uint64_t scalar_potential_tie_pair_count
);

FULLMAG_FEM_API fullmag_fem_backend *fullmag_fem_backend_create_v7_with_nm_markers_v1(
    const fullmag_fem_plan_desc_v6 *plan,
    const fullmag_fem_adaptive_config_v2 *adaptive_config,
    const uint32_t *non_magnetic_solid_markers,
    uint64_t non_magnetic_solid_marker_count
);

FULLMAG_FEM_API fullmag_fem_backend *fullmag_fem_backend_create_v7_with_mtj_ties_v1(
    const fullmag_fem_plan_desc_v6 *plan,
    const fullmag_fem_adaptive_config_v2 *adaptive_config,
    const uint32_t *non_magnetic_solid_markers,
    uint64_t non_magnetic_solid_marker_count,
    const uint32_t *scalar_potential_tie_pairs,
    uint64_t scalar_potential_tie_pair_count
);

/*
 * Persistent steady-transport session ABI (v1).
 *
 * Caches imported mesh, FE spaces, DOF maps, static charge solution,
 * BilinearForm/SparseLinearSolver workspace, and the project_torque mass
 * matrix across repeated evaluations (e.g. RK substeps).  Warm-starts spin
 * (M1) / coupled_state (M2) from the previous accepted solution.
 *
 * The session is an opaque handle.  It is Send but not Sync: the owning
 * thread must hold exclusive access.  Destroy with
 * fullmag_fem_steady_transport_session_destroy_v1 (idempotent for NULL).
 *
 * All existing one-shot fullmag_fem_solve_steady_transport_v1 / _m2_v1
 * symbols remain byte-for-byte backward-compatible and unchanged.
 */
#define FULLMAG_FEM_STEADY_TRANSPORT_SESSION_ABI_VERSION 1u

typedef struct fullmag_fem_steady_transport_session_v1
    fullmag_fem_steady_transport_session_v1;

typedef struct {
    uint32_t abi_version;
    uint32_t reserved_flags;
    uint64_t struct_size;
    fullmag_fem_steady_transport_request_v1 base;
    uint32_t is_reciprocal_m2; /* 0 = OneWay M1, 1 = Reciprocal M2 */
    uint32_t reserved_model;   /* Must be 0. */
    double sigma_parallel_spm;
    double sigma_perpendicular_spm;
    double sigma_ahe_spm;
    uint64_t session_flags;    /* Reserved, must be 0. */
} fullmag_fem_steady_transport_session_create_request_v1;

typedef struct {
    uint32_t abi_version;
    uint32_t reserved_flags;
    uint64_t struct_size;
    uint64_t session_id;
    uint64_t charge_cache_hits;
    uint64_t charge_solve_count;
    uint64_t mesh_rebuild_count;
    int32_t warm_start_iterations;
    int32_t warm_start_used;
    int32_t charge_scaled_from_cache;
    int32_t reserved;
    char error_message[256];
} fullmag_fem_steady_transport_session_diagnostics_v1;

/*
 * Create a persistent session for M1 (is_reciprocal_m2 == 0) or M2
 * (is_reciprocal_m2 == 1).  The mesh, FE spaces, and static operators are
 * built once.  Returns FULLMAG_FEM_OK on success and writes the opaque handle
 * to *out_session.  On failure *out_session is NULL and error_message (if
 * non-NULL and capacity > 0) receives a NUL-terminated explanation.
 */
FULLMAG_FEM_API int fullmag_fem_steady_transport_session_create_v1(
    const fullmag_fem_steady_transport_session_create_request_v1 *request,
    fullmag_fem_steady_transport_session_v1 **out_session,
    char *error_message,
    uint64_t error_message_capacity);

/*
 * Evaluate the M1 transport solve using a previously created session.
 * Magnetization and boundary values in request are applied on the cached mesh
 * and FE spaces; static charge is reused or affinely scaled when possible, and
 * spin is warm-started from the previous solution.  diagnostics may be NULL.
 */
FULLMAG_FEM_API int fullmag_fem_steady_transport_session_evaluate_v1(
    fullmag_fem_steady_transport_session_v1 *session,
    const fullmag_fem_steady_transport_request_v1 *request,
    fullmag_fem_steady_transport_result_v1 *result,
    fullmag_fem_steady_transport_session_diagnostics_v1 *diagnostics);

/*
 * Evaluate the M2 reciprocal transport solve using a previously created M2
 * session with warm-start defect correction.  diagnostics may be NULL.
 */
FULLMAG_FEM_API int fullmag_fem_steady_transport_session_evaluate_m2_v1(
    fullmag_fem_steady_transport_session_v1 *session,
    const fullmag_fem_steady_transport_m2_request_v1 *request,
    fullmag_fem_steady_transport_result_v1 *result,
    fullmag_fem_steady_transport_session_diagnostics_v1 *diagnostics);

/*
 * Reset warm-start state (e.g. after a rejected RK step).
 */
FULLMAG_FEM_API void fullmag_fem_steady_transport_session_invalidate_v1(
    fullmag_fem_steady_transport_session_v1 *session);

/*
 * Destroy a session and release all resources.  Idempotent for NULL.
 */
FULLMAG_FEM_API void fullmag_fem_steady_transport_session_destroy_v1(
    fullmag_fem_steady_transport_session_v1 *session);

/* ── Append-only PR 2 (v2.1) FEM Mechanics Extensions (Barnett/EdH,
 *    Nanson Shape Rotation, Mixed u-p Taylor-Hood P2/P1) ── */
#define FULLMAG_FEM_MECHANICS_V21_EXT_ABI_VERSION 1u
#define FULLMAG_FEM_MECHANICS_V21_TELEMETRY_ABI_VERSION 1u
/* Append-only field_kind IDs for fullmag_fem_backend_copy_mechanics_field_f64_v1:
 *   9=pressure(1) [Pa], 10=omega_lat_dot(3) [rad/s], 11=sigma_edh(3) [Pa]. */

typedef struct fullmag_fem_region_v21_physics_v1 {
    uint32_t cell_marker;
    uint32_t include_barnett_gyromagnetic;     /* 0 or 1 */
    uint32_t include_shape_rotation;           /* 0 or 1 */
    uint32_t reserved0;
    double   shape_normal_lab[3];              /* unit vector, default {0,0,1} */
} fullmag_fem_region_v21_physics_v1;

typedef struct fullmag_fem_mechanics_v21_ext_v1 {
    uint32_t abi_version;                      /* FULLMAG_FEM_MECHANICS_V21_EXT_ABI_VERSION */
    uint32_t struct_size;                      /* sizeof(fullmag_fem_mechanics_v21_ext_v1) */
    uint32_t use_taylor_hood_p2_p1;            /* 0 or 1: [H1(P2)]^3 x H1(P1^cont) */
    uint32_t reserved0;
    const fullmag_fem_region_v21_physics_v1 *region_physics;
    uint64_t region_physics_count;
} fullmag_fem_mechanics_v21_ext_v1;

typedef struct fullmag_fem_mechanics_v21_telemetry_v1 {
    uint32_t abi_version;                      /* FULLMAG_FEM_MECHANICS_V21_TELEMETRY_ABI_VERSION */
    uint32_t struct_size;
    uint32_t taylor_hood_active;
    uint32_t barnett_active;
    uint32_t shape_rotation_active;
    uint32_t reserved0;
    uint64_t displacement_dofs;
    uint64_t pressure_dofs;
    double   max_pressure_residual_rel;
} fullmag_fem_mechanics_v21_telemetry_v1;

FULLMAG_FEM_API int fullmag_fem_backend_configure_mechanics_v21_v1(
    fullmag_fem_backend *handle,
    const fullmag_fem_mechanics_desc_v1 *desc,
    const fullmag_fem_mechanics_ext_v1 *ext,
    const fullmag_fem_mechanics_v21_ext_v1 *v21);

FULLMAG_FEM_API int fullmag_fem_backend_get_mechanics_v21_telemetry_v1(
    fullmag_fem_backend *handle,
    fullmag_fem_mechanics_v21_telemetry_v1 *out_telemetry);

FULLMAG_FEM_API int fullmag_fem_solve_coupled_magnon_polaron_v21_v1(
    const fullmag_fem_magnon_polaron_desc_v1 *desc,
    const fullmag_fem_magnon_polaron_ext_v1 *ext,
    const fullmag_fem_mechanics_v21_ext_v1 *v21,
    fullmag_fem_magnon_polaron_result_v1 *out,
    int32_t *out_max_cudss_pivots,
    uint32_t *out_branch_ids, uint64_t branch_id_capacity,
    double *out_tracking_omega_ref_rad_s,
    double *out_strain, double *out_stress, uint64_t tensor_capacity);

#if defined(__cplusplus)
static_assert(sizeof(fullmag_fem_sponge_abl_desc_v1) == 32,
              "fullmag_fem_sponge_abl_desc_v1 size mismatch");
static_assert(alignof(fullmag_fem_sponge_abl_desc_v1) == 8,
              "fullmag_fem_sponge_abl_desc_v1 align mismatch");
static_assert(offsetof(fullmag_fem_sponge_abl_desc_v1, exponent) == 24,
              "exponent offset mismatch");
static_assert(sizeof(fullmag_fem_mechanics_ext_v1) == 104,
              "fullmag_fem_mechanics_ext_v1 size mismatch");
static_assert(alignof(fullmag_fem_mechanics_ext_v1) == 8,
              "fullmag_fem_mechanics_ext_v1 align mismatch");
static_assert(offsetof(fullmag_fem_mechanics_ext_v1, mech_abs_tol) == 72,
              "mech_abs_tol offset mismatch");
static_assert(offsetof(fullmag_fem_mechanics_ext_v1, sponge_abl_ramp_widths_m) == 80,
              "sponge_abl_ramp_widths_m offset mismatch");
static_assert(offsetof(fullmag_fem_mechanics_ext_v1, sponge_abl_profile_kinds) == 88,
              "sponge_abl_profile_kinds offset mismatch");
static_assert(offsetof(fullmag_fem_mechanics_ext_v1, sponge_abl_use_global_bbox) == 96,
              "sponge_abl_use_global_bbox offset mismatch");
static_assert(sizeof(fullmag_fem_region_v21_physics_v1) == 40,
              "fullmag_fem_region_v21_physics_v1 size mismatch");
static_assert(alignof(fullmag_fem_region_v21_physics_v1) == 8,
              "fullmag_fem_region_v21_physics_v1 align mismatch");
static_assert(offsetof(fullmag_fem_region_v21_physics_v1, shape_normal_lab) == 16,
              "shape_normal_lab offset mismatch");
static_assert(sizeof(fullmag_fem_mechanics_v21_ext_v1) == 32,
              "fullmag_fem_mechanics_v21_ext_v1 size mismatch");
static_assert(alignof(fullmag_fem_mechanics_v21_ext_v1) == 8,
              "fullmag_fem_mechanics_v21_ext_v1 align mismatch");
static_assert(offsetof(fullmag_fem_mechanics_v21_ext_v1, region_physics) == 16,
              "region_physics offset mismatch");
static_assert(sizeof(fullmag_fem_mechanics_v21_telemetry_v1) == 48,
              "fullmag_fem_mechanics_v21_telemetry_v1 size mismatch");
static_assert(alignof(fullmag_fem_mechanics_v21_telemetry_v1) == 8,
              "fullmag_fem_mechanics_v21_telemetry_v1 align mismatch");
static_assert(offsetof(fullmag_fem_mechanics_v21_telemetry_v1, displacement_dofs) == 24,
              "displacement_dofs offset mismatch");
static_assert(offsetof(fullmag_fem_mechanics_v21_telemetry_v1, max_pressure_residual_rel) == 40,
              "max_pressure_residual_rel offset mismatch");
#endif

/* ── Append-only Track B2 (v2.2) FEM Mechanics Extensions
 *    (Taylor-Hood P2/P1 Coupled Spectral, Compliant Schoenberg Interfaces,
 *     Finite-Strain Green-Lagrange Total-Lagrangian Nonlinear Elasticity) ── */
#define FULLMAG_FEM_MECHANICS_V22_EXT_ABI_VERSION       1u
#define FULLMAG_FEM_MECHANICS_V22_TELEMETRY_ABI_VERSION 1u
#define FULLMAG_FEM_KINEMATICS_SMALL_STRAIN             0u
#define FULLMAG_FEM_KINEMATICS_GREEN_LAGRANGE           1u
#define FULLMAG_FEM_CONSTITUTIVE_SVK                    0u
#define FULLMAG_FEM_CONSTITUTIVE_NEO_HOOKEAN            1u
/* Append-only field_kind IDs for fullmag_fem_backend_copy_mechanics_field_f64_v1:
 *   12 = green_lagrange_strain E (6 Voigt doubles/node),
 *   13 = pk2_stress S (6 Voigt doubles/node) [Pa],
 *   14 = pk1_stress P (9 row-major doubles/node) [Pa]. */
#define FULLMAG_FEM_MECH_FIELD_GL_STRAIN                12u
#define FULLMAG_FEM_MECH_FIELD_PK2_STRESS               13u
#define FULLMAG_FEM_MECH_FIELD_PK1_STRESS               14u

typedef struct fullmag_fem_region_v22_kinematics_v1 {
    uint32_t cell_marker;               /* canonical region marker in Omega_mech (> 0) */
    uint32_t kinematics;                /* 0=SmallStrain, 1=GreenLagrange */
    uint32_t constitutive_model;        /* 0=SVK, 1=NeoHookean */
    uint32_t reserved0;
} fullmag_fem_region_v22_kinematics_v1;

typedef struct fullmag_fem_schoenberg_interface_v1 {
    uint32_t cell_marker_a;             /* canonical region marker on side A (> 0) */
    uint32_t cell_marker_b;             /* canonical region marker on side B (> 0) */
    uint32_t interface_facet_marker;    /* optional mesh facet marker (0 = infer from A/B shared faces) */
    uint32_t reserved0;
    double   normal_lab[3];             /* unit normal pointing A -> B */
    double   tangent1_lab[3];           /* orthonormal tangent t1 */
    double   tangent2_lab[3];           /* orthonormal tangent t2 = n x t1 */
    double   k_principal_pa_per_m[3];   /* [K_n, K_t1, K_t2] > 0 [N/m^3] */
    double   d_principal_pa_s_per_m[3]; /* [D_n, D_t1, D_t2] >= 0 [Pa*s/m] */
    double   k_lab_upper6_pa_per_m[6];  /* SPD K_if upper6 [Kxx,Kxy,Kxz,Kyy,Kyz,Kzz] */
    double   d_lab_upper6_pa_s_per_m[6];/* PSD D_if upper6 [Dxx,Dxy,Dxz,Dyy,Dyz,Dzz] */
} fullmag_fem_schoenberg_interface_v1;

typedef struct fullmag_fem_mechanics_v22_ext_v1 {
    uint32_t abi_version;               /* FULLMAG_FEM_MECHANICS_V22_EXT_ABI_VERSION */
    uint32_t struct_size;               /* sizeof(fullmag_fem_mechanics_v22_ext_v1) */
    uint32_t kinematics;                /* 0=SmallStrain, 1=GreenLagrange */
    uint32_t newton_max_iterations;     /* default 25 */
    uint32_t load_steps;                /* default 1 */
    uint32_t enable_taylor_hood_spectral;/* 0 or 1: mixed u-p spectral saddle-point */
    double   newton_rtol;               /* default 1e-10 */
    double   newton_atol;               /* default 1e-12 */
    const fullmag_fem_region_v22_kinematics_v1 *region_kinematics;
    uint64_t region_kinematics_count;
    const fullmag_fem_schoenberg_interface_v1 *interfaces;
    uint64_t interface_count;
} fullmag_fem_mechanics_v22_ext_v1;

typedef struct fullmag_fem_mechanics_v22_telemetry_v1 {
    uint32_t abi_version;               /* FULLMAG_FEM_MECHANICS_V22_TELEMETRY_ABI_VERSION */
    uint32_t struct_size;               /* sizeof(fullmag_fem_mechanics_v22_telemetry_v1) */
    uint32_t green_lagrange_active;
    uint32_t schoenberg_interface_count;
    uint32_t last_newton_iterations;
    uint32_t total_newton_iterations;
    uint64_t split_interface_dof_count;
    double   last_newton_rel_residual;
    double   interface_energy_j;
    double   min_deformation_jacobian;
    double   max_green_lagrange_strain;
} fullmag_fem_mechanics_v22_telemetry_v1;

FULLMAG_FEM_API int fullmag_fem_backend_configure_mechanics_v22_v1(
    fullmag_fem_backend *handle,
    const fullmag_fem_mechanics_desc_v1 *desc,
    const fullmag_fem_mechanics_ext_v1 *ext,
    const fullmag_fem_mechanics_v21_ext_v1 *v21,
    const fullmag_fem_mechanics_v22_ext_v1 *v22);

FULLMAG_FEM_API int fullmag_fem_backend_get_mechanics_v22_telemetry_v1(
    fullmag_fem_backend *handle,
    fullmag_fem_mechanics_v22_telemetry_v1 *out_telemetry);

FULLMAG_FEM_API int fullmag_fem_solve_coupled_magnon_polaron_v22_v1(
    const fullmag_fem_magnon_polaron_desc_v1 *desc,
    const fullmag_fem_magnon_polaron_ext_v1 *ext,
    const fullmag_fem_mechanics_v21_ext_v1 *v21,
    const fullmag_fem_mechanics_v22_ext_v1 *v22,
    fullmag_fem_magnon_polaron_result_v1 *out,
    int32_t *out_max_cudss_pivots,
    uint32_t *out_branch_ids, uint64_t branch_id_capacity,
    double *out_tracking_omega_ref_rad_s,
    double *out_strain, double *out_stress, uint64_t tensor_capacity);

#if defined(__cplusplus)
static_assert(sizeof(fullmag_fem_region_v22_kinematics_v1) == 16,
              "fullmag_fem_region_v22_kinematics_v1 size mismatch");
static_assert(alignof(fullmag_fem_region_v22_kinematics_v1) == 4,
              "fullmag_fem_region_v22_kinematics_v1 align mismatch");
static_assert(offsetof(fullmag_fem_region_v22_kinematics_v1, constitutive_model) == 8,
              "fullmag_fem_region_v22_kinematics_v1.constitutive_model offset mismatch");

static_assert(sizeof(fullmag_fem_schoenberg_interface_v1) == 232,
              "fullmag_fem_schoenberg_interface_v1 size mismatch");
static_assert(alignof(fullmag_fem_schoenberg_interface_v1) == 8,
              "fullmag_fem_schoenberg_interface_v1 align mismatch");
static_assert(offsetof(fullmag_fem_schoenberg_interface_v1, normal_lab) == 16,
              "fullmag_fem_schoenberg_interface_v1.normal_lab offset mismatch");
static_assert(offsetof(fullmag_fem_schoenberg_interface_v1, k_principal_pa_per_m) == 88,
              "fullmag_fem_schoenberg_interface_v1.k_principal_pa_per_m offset mismatch");
static_assert(offsetof(fullmag_fem_schoenberg_interface_v1, k_lab_upper6_pa_per_m) == 136,
              "fullmag_fem_schoenberg_interface_v1.k_lab_upper6_pa_per_m offset mismatch");
static_assert(offsetof(fullmag_fem_schoenberg_interface_v1, d_lab_upper6_pa_s_per_m) == 184,
              "fullmag_fem_schoenberg_interface_v1.d_lab_upper6_pa_s_per_m offset mismatch");

static_assert(sizeof(fullmag_fem_mechanics_v22_ext_v1) == 72,
              "fullmag_fem_mechanics_v22_ext_v1 size mismatch");
static_assert(alignof(fullmag_fem_mechanics_v22_ext_v1) == 8,
              "fullmag_fem_mechanics_v22_ext_v1 align mismatch");
static_assert(offsetof(fullmag_fem_mechanics_v22_ext_v1, newton_rtol) == 24,
              "fullmag_fem_mechanics_v22_ext_v1.newton_rtol offset mismatch");
static_assert(offsetof(fullmag_fem_mechanics_v22_ext_v1, region_kinematics) == 40,
              "fullmag_fem_mechanics_v22_ext_v1.region_kinematics offset mismatch");
static_assert(offsetof(fullmag_fem_mechanics_v22_ext_v1, interfaces) == 56,
              "fullmag_fem_mechanics_v22_ext_v1.interfaces offset mismatch");
static_assert(offsetof(fullmag_fem_mechanics_v22_ext_v1, interface_count) == 64,
              "fullmag_fem_mechanics_v22_ext_v1.interface_count offset mismatch");

static_assert(sizeof(fullmag_fem_mechanics_v22_telemetry_v1) == 64,
              "fullmag_fem_mechanics_v22_telemetry_v1 size mismatch");
static_assert(alignof(fullmag_fem_mechanics_v22_telemetry_v1) == 8,
              "fullmag_fem_mechanics_v22_telemetry_v1 align mismatch");
static_assert(offsetof(fullmag_fem_mechanics_v22_telemetry_v1, split_interface_dof_count) == 24,
              "fullmag_fem_mechanics_v22_telemetry_v1.split_interface_dof_count offset mismatch");
static_assert(offsetof(fullmag_fem_mechanics_v22_telemetry_v1, last_newton_rel_residual) == 32,
              "fullmag_fem_mechanics_v22_telemetry_v1.last_newton_rel_residual offset mismatch");
static_assert(offsetof(fullmag_fem_mechanics_v22_telemetry_v1, max_green_lagrange_strain) == 56,
              "fullmag_fem_mechanics_v22_telemetry_v1.max_green_lagrange_strain offset mismatch");
#endif

/* ── Tier 4 FEM CPU dispersive nonlinear eigenproblem ABI ── */
#define FULLMAG_FEM_DISPERSIVE_NEP_V1_ABI_VERSION 1u
#define FULLMAG_FEM_DISPERSIVE_NEP_CERT_SCHUR_OK       (1u << 0)
#define FULLMAG_FEM_DISPERSIVE_NEP_CERT_ACOUSTIC_OK    (1u << 1)
#define FULLMAG_FEM_DISPERSIVE_NEP_CERT_POLE_SEPARATED (1u << 2)
#define FULLMAG_FEM_DISPERSIVE_NEP_CERT_MAGNETIC       (1u << 3)
#define FULLMAG_FEM_DISPERSIVE_NEP_CERT_PASSIVE        (1u << 4)
#define FULLMAG_FEM_DISPERSIVE_NEP_CERT_REAL_SYMMETRY  (1u << 5)

typedef struct fullmag_fem_dispersive_nep_options_v1 {
    uint32_t abi_version;
    uint32_t struct_size;
    double frequency_min_hz;
    double frequency_max_hz;
    double backward_error_tol;
    double min_magnetic_participation;
    uint32_t max_candidates;
    uint32_t reserved;
} fullmag_fem_dispersive_nep_options_v1;

typedef struct fullmag_fem_dispersive_nep_mode_certificate_v1 {
    double backward_error;
    double acoustic_backward_error;
    double pole_separation;             /* estimated sigma_min(Z_u)/||Z_u||_F; zero at an acoustic pole */
    double magnetic_participation;
    uint32_t flags;                     /* REAL_SYMMETRY is specific to the k=0 sector. */
    uint32_t reserved;
} fullmag_fem_dispersive_nep_mode_certificate_v1;

typedef struct fullmag_fem_dispersive_nep_certificate_v1 {
    uint32_t abi_version;
    uint32_t struct_size;
    uint64_t mode_capacity;
    fullmag_fem_dispersive_nep_mode_certificate_v1 *modes;
    uint32_t modes_written;
    uint32_t candidates_found;
    uint32_t candidates_rejected;
    uint32_t reserved;
    double equilibrium_max_torque_apm;
    double equilibrium_rms_torque_apm;
    double equilibrium_rms_relative_torque;
} fullmag_fem_dispersive_nep_certificate_v1;

#if defined(__cplusplus)
static_assert(sizeof(fullmag_fem_dispersive_nep_options_v1) == 48,
              "fullmag_fem_dispersive_nep_options_v1 size mismatch");
static_assert(offsetof(fullmag_fem_dispersive_nep_options_v1, frequency_min_hz) == 8,
              "fullmag_fem_dispersive_nep_options_v1.frequency_min_hz offset mismatch");
static_assert(offsetof(fullmag_fem_dispersive_nep_options_v1, max_candidates) == 40,
              "fullmag_fem_dispersive_nep_options_v1.max_candidates offset mismatch");
static_assert(sizeof(fullmag_fem_dispersive_nep_mode_certificate_v1) == 40,
              "fullmag_fem_dispersive_nep_mode_certificate_v1 size mismatch");
static_assert(offsetof(fullmag_fem_dispersive_nep_mode_certificate_v1, flags) == 32,
              "fullmag_fem_dispersive_nep_mode_certificate_v1.flags offset mismatch");
static_assert(sizeof(fullmag_fem_dispersive_nep_certificate_v1) == 64,
              "fullmag_fem_dispersive_nep_certificate_v1 size mismatch");
static_assert(offsetof(fullmag_fem_dispersive_nep_certificate_v1, modes) == 16,
              "fullmag_fem_dispersive_nep_certificate_v1.modes offset mismatch");
static_assert(offsetof(fullmag_fem_dispersive_nep_certificate_v1, equilibrium_max_torque_apm) == 40,
              "fullmag_fem_dispersive_nep_certificate_v1.equilibrium_max_torque_apm offset mismatch");
#endif

FULLMAG_FEM_API int fullmag_fem_solve_dispersive_nep_v1(
    const fullmag_fem_magnon_polaron_desc_v1 *desc,
    const fullmag_fem_magnon_polaron_ext_v1 *ext,
    const fullmag_fem_mechanics_v21_ext_v1 *v21,
    const fullmag_fem_mechanics_v22_ext_v1 *v22,
    const fullmag_fem_dispersive_nep_options_v1 *options,
    fullmag_fem_magnon_polaron_result_v1 *modes,
    fullmag_fem_dispersive_nep_certificate_v1 *certificate);

/* ── Append-only Track B1 Coupled 2D/3D Piezoelectricity & IDT Electrodes ABI (v1) ── */
#define FULLMAG_FEM_MECHANICS_PIEZO_EXT_ABI_VERSION 1u
#define FULLMAG_FEM_MECHANICS_PIEZO_TELEMETRY_ABI_VERSION 1u
/* Append-only field_kind IDs for fullmag_fem_backend_copy_mechanics_field_f64_v1
 * (12..14 reserved for Track B2 v2.2 finite-strain tensors):
 *   15=phi_e(1) [V], 16=e_field(3) [V/m], 17=d_field(3) [C/m^2]. */
#define FULLMAG_FEM_MECH_FIELD_PHI_E   15u
#define FULLMAG_FEM_MECH_FIELD_E_FIELD 16u
#define FULLMAG_FEM_MECH_FIELD_D_FIELD 17u

#define FULLMAG_FEM_ELECTRIC_BC_OPEN_CIRCUIT        0u
#define FULLMAG_FEM_ELECTRIC_BC_GROUNDED            1u
#define FULLMAG_FEM_ELECTRIC_BC_DIRICHLET_POTENTIAL 2u
#define FULLMAG_FEM_ELECTRIC_BC_FLOATING_ELECTRODE  3u
#define FULLMAG_FEM_ELECTRIC_BC_IDT_VOLTAGE         4u

#define FULLMAG_FEM_PIEZO_GAUSS_SOLVER_AUTO   0u
#define FULLMAG_FEM_PIEZO_GAUSS_SOLVER_DIRECT 1u
#define FULLMAG_FEM_PIEZO_GAUSS_SOLVER_PCG    2u

typedef struct fullmag_fem_region_piezo_v1 {
    uint32_t cell_marker;              /* canonical region marker in Omega_mech (> 0) */
    uint32_t piezo_active;             /* 0 = non-piezoelectric, 1 = active piezoelectric */
    double   e_voigt_lab_c_m2[18];     /* row-major 3x6 lab-frame e_{kI} [C/m^2], Voigt [11,22,33,23,13,12] */
    double   epsilon_s_lab_upper[6];   /* lab-frame SPD clamped permittivity row-major upper triangle [xx,xy,xz,yy,yz,zz] [F/m] */
    double   free_charge_density_c_m3; /* prescribed rho_free [C/m^3] */
} fullmag_fem_region_piezo_v1;

typedef struct fullmag_fem_electric_bc_desc_v1 {
    uint32_t facet_marker;             /* 0 = select via face_mask / geometry on region_marker, > 0 = boundary attribute */
    uint32_t kind;                     /* FULLMAG_FEM_ELECTRIC_BC_* */
    uint32_t face_mask;                /* low 6 bits: x-,x+,y-,y+,z-,z+ */
    uint32_t region_marker;            /* 0 = all piezo regions, else specific cell_marker */
    uint32_t electrode_index;          /* 0-based floating electrode index, or UINT32_MAX */
    uint32_t finger_pairs;             /* for IDT_VOLTAGE */
    uint32_t bipolar;                  /* 1 = alternating +/-V/2, 0 = unipolar 0/+V */
    uint32_t env_kind;                 /* 0=None, 1=Constant, 2=Sinusoidal, 3=Pulse, 4=PiecewiseLinear, 5=Sinc, 6=Tabulated */
    uint32_t env_table_offset;
    uint32_t env_table_count;
    uint32_t env_interp_extrap;        /* low 16 bits = interp_mode, high 16 bits = extrap_mode */
    uint32_t reserved0;
    double   voltage_v;                /* DC / real amplitude [V] */
    double   voltage_phasor_re_im[2];  /* harmonic complex phasor [Re(V), Im(V)] [V] */
    double   total_charge_c;           /* prescribed Q_0 = -int D.n_out dS [C] */
    double   center_m[3];              /* IDT center [x, y, z] [m] */
    double   direction_unit[3];        /* IDT wavevector unit direction [dx, dy, dz] */
    double   pitch_m;                  /* IDT spatial period Lambda [m] */
    double   metallization_ratio;      /* finger width / half-pitch ratio a/p in (0, 1) */
    double   aperture_m;               /* IDT transverse aperture W [m] (<= 0 => full width) */
    double   frequency_hz;             /* carrier frequency f_0 [Hz] */
    double   phase_rad;                /* carrier phase [rad] */
    double   env_params[4];            /* envelope parameters [p0, p1, p2, p3] */
} fullmag_fem_electric_bc_desc_v1;

typedef struct fullmag_fem_mechanics_piezo_ext_v1 {
    uint32_t abi_version;              /* FULLMAG_FEM_MECHANICS_PIEZO_EXT_ABI_VERSION */
    uint32_t struct_size;              /* sizeof(fullmag_fem_mechanics_piezo_ext_v1) */
    uint32_t potential_order;          /* p_phi in {1, 2} */
    uint32_t floating_electrode_count;
    uint32_t gauss_solver_policy;      /* FULLMAG_FEM_PIEZO_GAUSS_SOLVER_* */
    uint32_t reserved0;
    double   gauss_rel_tol;
    double   gauss_abs_tol;
    const fullmag_fem_region_piezo_v1 *region_piezo;
    uint64_t region_piezo_count;
    const fullmag_fem_electric_bc_desc_v1 *electric_bcs;
    uint64_t electric_bc_count;
    const double *env_times_s;
    const double *env_values;
    uint64_t env_table_len;
} fullmag_fem_mechanics_piezo_ext_v1;

typedef struct fullmag_fem_mechanics_piezo_telemetry_v1 {
    uint32_t abi_version;              /* FULLMAG_FEM_MECHANICS_PIEZO_TELEMETRY_ABI_VERSION */
    uint32_t struct_size;              /* sizeof(fullmag_fem_mechanics_piezo_telemetry_v1) */
    uint32_t piezo_active;
    uint32_t potential_order;
    uint64_t potential_dofs;
    uint64_t floating_electrode_dofs;
    double   e_elec_j;
    double   h_piezo_j;
    double   gauss_residual_norm;
    double   max_abs_phi_e_v;
} fullmag_fem_mechanics_piezo_telemetry_v1;

FULLMAG_FEM_API int fullmag_fem_backend_configure_mechanics_piezo_v1(
    fullmag_fem_backend *handle,
    const fullmag_fem_mechanics_desc_v1 *desc,
    const fullmag_fem_mechanics_ext_v1 *ext,
    const fullmag_fem_mechanics_piezo_ext_v1 *piezo);

FULLMAG_FEM_API int fullmag_fem_backend_get_mechanics_piezo_telemetry_v1(
    fullmag_fem_backend *handle,
    fullmag_fem_mechanics_piezo_telemetry_v1 *out_telemetry);

FULLMAG_FEM_API int fullmag_fem_solve_coupled_magnon_polaron_piezo_v1(
    const fullmag_fem_magnon_polaron_desc_v1 *desc,
    const fullmag_fem_magnon_polaron_ext_v1 *ext,
    const fullmag_fem_mechanics_piezo_ext_v1 *piezo,
    fullmag_fem_magnon_polaron_result_v1 *out,
    int32_t *out_max_cudss_pivots,
    uint32_t *out_branch_ids,
    uint64_t branch_id_capacity,
    double *out_tracking_omega_ref_rad_s,
    double *out_phi_e_re_im,
    uint64_t phi_e_capacity,
    double *out_strain,
    double *out_stress,
    uint64_t tensor_capacity);

/* Compact magnetic control DOFs in ascending MFEM order. The sink borrows
 * the complete symmetric CSR and positive volume weights for one call only. */
typedef int (*fullmag_fem_rf_rows_sink_v1)(
    void *user_data, uint64_t n, const double *volume_m3,
    const int32_t *offsets, const int32_t *columns, const double *stiffness_j,
    uint64_t nnz);
/* P1 volume moments (m^3) per curved cell in canonical cell_nodes order.
 * entries_per_cell: 4 row sums or 10 row-major upper-triangle mass entries.
 * Includes air. weights_len counts scalars. Only success publishes weights. */
FULLMAG_FEM_API int fullmag_fem_curved_p1_cell_weights_v1(
    const fullmag_fem_mesh_desc *mesh, uint32_t entries_per_cell,
    double *weights_m3, uint64_t weights_len,
    char *error_buffer, size_t error_buffer_len);

FULLMAG_FEM_API int fullmag_fem_bernstein_rf_rows_v1(
    const fullmag_fem_mesh_desc *mesh, double exchange_j_per_m,
    const uint64_t *compact_to_full, uint64_t compact_count, uint64_t full_count,
    fullmag_fem_rf_rows_sink_v1 sink, void *user_data,
    char *error_buffer, size_t error_buffer_len);

/* P1 or Bernstein P2 on the same geometry. v1 always requests P2.
 * full_count is checked against the declared order, including air DOFs.
 * The scalar stiffness is uniform. Zero cell markers are nonmagnetic. */
FULLMAG_FEM_API int fullmag_fem_bernstein_rf_rows_v2(
    const fullmag_fem_mesh_desc *mesh, uint32_t fe_order, double exchange_j_per_m,
    const uint64_t *compact_to_full, uint64_t compact_count, uint64_t full_count,
    fullmag_fem_rf_rows_sink_v1 sink, void *user_data,
    char *error_buffer, size_t error_buffer_len);

/* v3 assembles cellwise DG0 on open quadratic tetrahedra (P1 or P2).
 * The two material arrays follow all mesh cells in their packed order.
 * A >= 0 and Ms > 0 on active cells. Both are zero for marker 0.
 * A single synchronous callback borrows all three outputs together:
 * geometric volume [m^3], magnetic moment [A m^2] and symmetric CSR [J].
 * The map must contain exactly the active MFEM indices, strictly ascending.
 * Callers must discard all outputs on error, including callback rejection. */
typedef int (*fullmag_fem_rf_rows_sink_v3)(
    void *user_data, uint64_t n, const double *volume_m3, const double *moment_am2,
    const int32_t *offsets, const int32_t *columns, const double *stiffness_j,
    uint64_t nnz);
FULLMAG_FEM_API int fullmag_fem_bernstein_rf_rows_v3(
    const fullmag_fem_mesh_desc *mesh, uint32_t fe_order,
    const double *exchange_j_per_m, uint64_t exchange_count,
    const double *ms_a_per_m, uint64_t ms_count,
    const uint64_t *compact_to_full, uint64_t compact_count, uint64_t full_count,
    fullmag_fem_rf_rows_sink_v3 sink, void *user_data,
    char *error_buffer, size_t error_buffer_len);

FULLMAG_FEM_API int fullmag_fem_compute_p2_tet4_edge_dofs(
    const fullmag_fem_mesh_desc *mesh,
    uint32_t *out_edge_dofs,
    uint64_t out_edge_dof_count,
    uint64_t *out_phi_dof_count,
    char *error_buffer,
    size_t error_buffer_len);

/*
 * Reusable MFEM H1(P2) element-average gradient evaluator for physical
 * potential sidecars.  The workspace preserves the complete FE basis on each
 * admitted non-pyramid 3D element (including prism/hex face and cell DOFs).
 * Output is element-major [x.re,x.im,y.re,y.im,z.re,z.im] in A/m.
 */
FULLMAG_FEM_API int fullmag_fem_p2_volume_average_gradient_workspace_create_v1(
    const fullmag_fem_mesh_desc *mesh,
    void **out_workspace,
    uint64_t *out_phi_dof_count,
    uint64_t *out_element_count,
    char *error_buffer,
    size_t error_buffer_len);
FULLMAG_FEM_API int fullmag_fem_p2_volume_average_gradient_workspace_evaluate_v1(
    void *workspace,
    const double *phi_re,
    const double *phi_im,
    uint64_t phi_dof_count,
    double *out_element_field_re_im,
    uint64_t out_element_field_re_im_count,
    char *error_buffer,
    size_t error_buffer_len);
FULLMAG_FEM_API int fullmag_fem_p2_volume_average_gradient_workspace_periodic_dof_map_v1(
    void *workspace,
    const uint32_t *vertex_reduced_class,
    uint64_t vertex_class_count,
    const uint32_t *periodic_node_pairs,
    uint64_t periodic_node_pairs_len,
    uint32_t *out_dof_reduced_class,
    uint32_t *out_dof_phase_vertex_pair,
    uint64_t out_dof_count,
    uint64_t *out_reduced_phi_dof_count,
    char *error_buffer,
    size_t error_buffer_len);
FULLMAG_FEM_API void fullmag_fem_p2_volume_average_gradient_workspace_destroy_v1(
    void *workspace);

#if defined(__cplusplus)
static_assert(sizeof(fullmag_fem_region_piezo_v1) == 208,
              "fullmag_fem_region_piezo_v1 size mismatch");
static_assert(alignof(fullmag_fem_region_piezo_v1) == 8,
              "fullmag_fem_region_piezo_v1 align mismatch");
static_assert(offsetof(fullmag_fem_region_piezo_v1, e_voigt_lab_c_m2) == 8,
              "fem e_voigt_lab_c_m2 offset mismatch");
static_assert(offsetof(fullmag_fem_region_piezo_v1, epsilon_s_lab_upper) == 152,
              "fem epsilon_s_lab_upper offset mismatch");
static_assert(offsetof(fullmag_fem_region_piezo_v1, free_charge_density_c_m3) == 200,
              "fem free_charge_density_c_m3 offset mismatch");

static_assert(sizeof(fullmag_fem_electric_bc_desc_v1) == 200,
              "fullmag_fem_electric_bc_desc_v1 size mismatch");
static_assert(alignof(fullmag_fem_electric_bc_desc_v1) == 8,
              "fullmag_fem_electric_bc_desc_v1 align mismatch");
static_assert(offsetof(fullmag_fem_electric_bc_desc_v1, voltage_v) == 48,
              "fem voltage_v offset mismatch");
static_assert(offsetof(fullmag_fem_electric_bc_desc_v1, total_charge_c) == 72,
              "fem total_charge_c offset mismatch");
static_assert(offsetof(fullmag_fem_electric_bc_desc_v1, pitch_m) == 128,
              "fem pitch_m offset mismatch");
static_assert(offsetof(fullmag_fem_electric_bc_desc_v1, env_params) == 168,
              "fem env_params offset mismatch");

static_assert(sizeof(fullmag_fem_mechanics_piezo_ext_v1) == 96,
              "fullmag_fem_mechanics_piezo_ext_v1 size mismatch");
static_assert(alignof(fullmag_fem_mechanics_piezo_ext_v1) == 8,
              "fullmag_fem_mechanics_piezo_ext_v1 align mismatch");
static_assert(offsetof(fullmag_fem_mechanics_piezo_ext_v1, gauss_rel_tol) == 24,
              "fem gauss_rel_tol offset mismatch");
static_assert(offsetof(fullmag_fem_mechanics_piezo_ext_v1, region_piezo) == 40,
              "fem region_piezo offset mismatch");
static_assert(offsetof(fullmag_fem_mechanics_piezo_ext_v1, electric_bcs) == 56,
              "fem electric_bcs offset mismatch");
static_assert(offsetof(fullmag_fem_mechanics_piezo_ext_v1, env_table_len) == 88,
              "fem env_table_len offset mismatch");

static_assert(sizeof(fullmag_fem_mechanics_piezo_telemetry_v1) == 64,
              "fullmag_fem_mechanics_piezo_telemetry_v1 size mismatch");
static_assert(alignof(fullmag_fem_mechanics_piezo_telemetry_v1) == 8,
              "fullmag_fem_mechanics_piezo_telemetry_v1 align mismatch");
static_assert(offsetof(fullmag_fem_mechanics_piezo_telemetry_v1, potential_dofs) == 16,
              "fem potential_dofs offset mismatch");
static_assert(offsetof(fullmag_fem_mechanics_piezo_telemetry_v1, e_elec_j) == 32,
              "fem e_elec_j offset mismatch");
static_assert(offsetof(fullmag_fem_mechanics_piezo_telemetry_v1, max_abs_phi_e_v) == 56,
              "fem max_abs_phi_e_v offset mismatch");
#endif

#ifdef __cplusplus
}
#endif

#include "fullmag_fem_mtj_interfaces.h"
#include "fullmag_fem_mtj_eigen.h"

#endif
