#ifndef FULLMAG_FEM_MTJ_INTERFACES_H
#define FULLMAG_FEM_MTJ_INTERFACES_H

#include "fullmag_fem.h"

#include <stddef.h>
#include <stdint.h>

#ifdef __cplusplus
extern "C" {
#endif

/*
 * M2.1 Native FEM MTJ Surface/Interface Interactions & Mixed-Body Certificate v3 ABI.
 *
 * Strictly additive ABI header keeping fullmag_fem_plan_desc and
 * fullmag_fem_step_stats byte-for-byte stable. Every top-level ABI record
 * begins with the frozen 32-byte `fullmag_abi_prefix_v1` header per §5.1 of
 * docs/specs/mtj-dynamics-runtime-contract-v1.md.
 */

#ifndef FULLMAG_MTJ_ALIGN8
#if defined(__cplusplus)
#define FULLMAG_MTJ_ALIGN8 alignas(8)
#define FULLMAG_MTJ_ALIGN8_FIELD
#else
#define FULLMAG_MTJ_ALIGN8
#define FULLMAG_MTJ_ALIGN8_FIELD _Alignas(8)
#endif
#endif

#ifndef FULLMAG_MTJ_ABI_V1
#define FULLMAG_MTJ_ABI_V1 UINT32_C(1)
#endif
#ifndef FULLMAG_MTJ_STRUCT_VERSION_V1
#define FULLMAG_MTJ_STRUCT_VERSION_V1 UINT32_C(1)
#endif
#ifndef FULLMAG_MTJ_PREFIX_V1_MIN_SIZE
#define FULLMAG_MTJ_PREFIX_V1_MIN_SIZE UINT32_C(32)
#endif

#ifndef FULLMAG_ABI_PREFIX_V1_DEFINED
#define FULLMAG_ABI_PREFIX_V1_DEFINED
typedef struct FULLMAG_MTJ_ALIGN8 fullmag_abi_prefix_v1 {
    FULLMAG_MTJ_ALIGN8_FIELD uint32_t abi_version;
    uint32_t struct_version;
    uint32_t struct_size;
    uint32_t reserved_flags;
    uint64_t required_features;
    uint64_t reserved0;
} fullmag_abi_prefix_v1; /* MIN_SIZE_V1 = 32 */

typedef uint64_t fullmag_mtj_feature_bits_v1;
#define FULLMAG_MTJ_FEAT_STRICT_RESIDENCY     (UINT64_C(1) << 0)
#define FULLMAG_MTJ_FEAT_INTERLAYER_EXCHANGE  (UINT64_C(1) << 1)
#define FULLMAG_MTJ_FEAT_EXCHANGE_BIAS        (UINT64_C(1) << 2)
#define FULLMAG_MTJ_FEAT_IPMA_VCMA            (UINT64_C(1) << 3)
#define FULLMAG_MTJ_FEAT_TUNNEL_BARRIER_ROBIN (UINT64_C(1) << 4)
#define FULLMAG_MTJ_FEAT_DYNAMIC_RL_STT       (UINT64_C(1) << 5)
#define FULLMAG_MTJ_FEAT_EXTERNAL_CIRCUIT_DAE (UINT64_C(1) << 6)
#define FULLMAG_MTJ_FEAT_MULTI_OERSTED_SUPER  (UINT64_C(1) << 7)
#define FULLMAG_MTJ_FEAT_VORONOI_GRANULAR     (UINT64_C(1) << 8)
#define FULLMAG_MTJ_FEAT_CHECKPOINT_V1        (UINT64_C(1) << 9)
#define FULLMAG_MTJ_KNOWN_FEATURES_V1         ((UINT64_C(1) << 10) - UINT64_C(1))
#define FULLMAG_MTJ_FEAT_VOLUMETRIC_BARRIER_2B (UINT64_C(1) << 10)
#define FULLMAG_MTJ_KNOWN_FEATURES_V2         ((UINT64_C(1) << 11) - UINT64_C(1))
#endif

#define FULLMAG_FEM_MTJ_INTERFACES_ABI_VERSION 1u
#define FULLMAG_FEM_MIXED_BODY_CERTIFICATE_V3_ABI_VERSION 1u
#define FULLMAG_FEM_MIXED_BODY_CERTIFICATE_V3_STRUCT_VERSION 1u

#define FULLMAG_FEM_MIXED_BODY_INTERFACE_V3_DESC_MIN_SIZE_V1 152u
#define FULLMAG_FEM_MIXED_BODY_CERTIFICATE_V3_MIN_SIZE_V1 272u
#define FULLMAG_FEM_MTJ_INTERLAYER_COUPLING_DESC_V1_MIN_SIZE_V1 104u
#define FULLMAG_FEM_MTJ_EXCHANGE_BIAS_DESC_V1_MIN_SIZE_V1 120u
#define FULLMAG_FEM_MTJ_BARRIER_VOLTAGE_VIEW_V1_MIN_SIZE_V1 72u
#define FULLMAG_FEM_MTJ_INTERFACIAL_ANISOTROPY_DESC_V1_MIN_SIZE_V1 144u
#define FULLMAG_FEM_MTJ_INTERFACES_CONFIG_V1_MIN_SIZE_V1 104u
#define FULLMAG_FEM_MTJ_INTERFACES_STATE_V1_MIN_SIZE_V1 136u

typedef enum {
    FULLMAG_FEM_MIXED_BODY_V3_CONTACT_SEPARATED = 1u,
    FULLMAG_FEM_MIXED_BODY_V3_CONTACT_SPACER_COUPLED = 2u,
    FULLMAG_FEM_MIXED_BODY_V3_CONTACT_TOUCHING_CONFORMAL = 3u,
    FULLMAG_FEM_MIXED_BODY_V3_CONTACT_TOUCHING_SPLIT_INTERFACE = 4u,
} fullmag_fem_mixed_body_v3_contact_state;

typedef enum {
    FULLMAG_FEM_MIXED_BODY_V3_BASIS_BODY_OWNED_P1 = 1u,
    FULLMAG_FEM_MIXED_BODY_V3_BASIS_ELEMENT_DG0 = 2u,
} fullmag_fem_mixed_body_v3_material_basis;

typedef enum {
    FULLMAG_FEM_INTERFACE_PAIRING_SINGLE_SIDED = 1u,
    FULLMAG_FEM_INTERFACE_PAIRING_CONFORMAL_SHARED = 2u,
    FULLMAG_FEM_INTERFACE_PAIRING_MATCHED_FACET_PAIR = 3u,
    FULLMAG_FEM_INTERFACE_PAIRING_SPLIT_COINCIDENT_PAIR = 4u,
} fullmag_fem_interface_pairing_kind_v3;

typedef enum {
    FULLMAG_FEM_SPACER_KIND_METALLIC_OHMIC = 1u,
    FULLMAG_FEM_SPACER_KIND_TUNNEL_BARRIER = 2u,
    FULLMAG_FEM_SPACER_KIND_INSULATING = 3u,
} fullmag_fem_spacer_kind_v3;

typedef enum {
    FULLMAG_FEM_EXCHANGE_BIAS_AF_STATIC_UNIDIRECTIONAL = 0u,
    FULLMAG_FEM_EXCHANGE_BIAS_AF_MAURI_DOMAIN_WALL = 1u,
    FULLMAG_FEM_EXCHANGE_BIAS_AF_GRANULAR_THERMAL_AF = 2u,
} fullmag_fem_exchange_bias_af_model;

typedef struct FULLMAG_MTJ_ALIGN8 {
    fullmag_abi_prefix_v1 prefix;
    uint32_t pairing_kind;
    uint32_t minus_body_index;
    uint32_t plus_body_index;
    uint32_t minus_facet_marker;
    uint32_t plus_facet_marker;
    uint32_t reserved0;
    double unit_normal[3];
    uint64_t facet_count;
    const uint32_t *minus_facet_nodes;
    uint64_t minus_facet_nodes_len;
    const uint32_t *plus_facet_nodes;
    uint64_t plus_facet_nodes_len;
    const double *facet_areas_m2;
    uint64_t facet_areas_m2_len;
    double total_area_m2;
    double max_in_plane_offset_m;
} fullmag_fem_mixed_body_interface_v3_desc;

typedef struct FULLMAG_MTJ_ALIGN8 {
    fullmag_abi_prefix_v1 prefix;
    uint64_t body_count;
    const uint32_t *body_markers;
    const uint32_t *body_material_basis;
    const uint64_t *body_node_offsets;
    uint64_t body_node_offsets_len;
    const uint32_t *body_node_indices;
    uint64_t body_node_index_count;
    uint64_t spacer_count;
    const uint32_t *spacer_kind;
    const uint32_t *spacer_lower_body_index;
    const uint32_t *spacer_upper_body_index;
    const uint64_t *spacer_element_offsets;
    uint64_t spacer_element_offsets_len;
    const uint32_t *spacer_element_indices;
    uint64_t spacer_element_index_count;
    uint64_t pair_count;
    const uint32_t *pair_body_a;
    const uint32_t *pair_body_b;
    const double *pair_min_gap_m;
    const uint32_t *pair_contact_state;
    const uint64_t *pair_shared_node_count;
    const uint32_t *pair_spacer_index;
    const uint32_t *pair_interface_index;
    uint64_t tie_pair_count;
    const uint32_t *tie_pairs;
    uint64_t tie_pairs_len;
    uint64_t interface_count;
    const fullmag_fem_mixed_body_interface_v3_desc *interfaces;
    double scaled_jacobian_p05;
    int32_t has_airbox;
    uint32_t reserved;
} fullmag_fem_mixed_body_certificate_v3;

typedef struct FULLMAG_MTJ_ALIGN8 {
    fullmag_abi_prefix_v1 prefix;
    double j1_j_per_m2;
    double j2_j_per_m2;
    uint64_t pair_count;
    const uint32_t *minus_nodes;
    uint64_t minus_nodes_len;
    const uint32_t *plus_nodes;
    uint64_t plus_nodes_len;
    const double *facet_areas_m2;
    uint64_t facet_areas_m2_len;
} fullmag_fem_mtj_interlayer_coupling_desc_v1;

typedef struct FULLMAG_MTJ_ALIGN8 {
    fullmag_abi_prefix_v1 prefix;
    uint32_t af_model;
    uint32_t reserved;
    double j_eb_j_per_m2;
    double k_rot_j_per_m2;
    double direction[3];
    uint64_t facet_count;
    const uint32_t *facet_nodes;
    uint64_t facet_nodes_len;
    const double *facet_areas_m2;
    uint64_t facet_areas_m2_len;
} fullmag_fem_mtj_exchange_bias_desc_v1;

/*
 * Read-only M2.1 <-> M2.2 tunnel barrier voltage drop view.
 *
 * M2.1 reads ΔΦ per facet without owning tunnel-barrier state. When
 * `m_dependent_nonvariational != 0` (voltage depends on m via TMR),
 * E_iPMA is excluded from conservative E_total and direct minimization
 * refuses non-variational biased sweeps unless static voltage is pinned.
 */
typedef struct FULLMAG_MTJ_ALIGN8 {
    fullmag_abi_prefix_v1 prefix;
    const double *host_delta_phi_per_facet;
    const double *device_delta_phi_per_facet;
    uint64_t facet_count;
    uint64_t revision;
    int32_t m_dependent_nonvariational;
    int32_t reserved;
} fullmag_fem_mtj_barrier_voltage_view_v1;

typedef struct FULLMAG_MTJ_ALIGN8 {
    fullmag_abi_prefix_v1 prefix;
    double ks0_j_per_m2;
    double xi_vcma_j_per_vm;
    double barrier_thickness_m;
    double normal[3];
    uint64_t facet_count;
    const uint32_t *facet_nodes;
    uint64_t facet_nodes_len;
    const double *facet_areas_m2;
    uint64_t facet_areas_m2_len;
    const double *static_delta_phi_per_facet;
    uint64_t static_delta_phi_len;
    int32_t m_dependent_nonvariational;
    int32_t reserved;
} fullmag_fem_mtj_interfacial_anisotropy_desc_v1;

typedef struct FULLMAG_MTJ_ALIGN8 {
    fullmag_abi_prefix_v1 prefix;
    uint64_t iec_count;
    const fullmag_fem_mtj_interlayer_coupling_desc_v1 *iec_terms;
    uint64_t eb_count;
    const fullmag_fem_mtj_exchange_bias_desc_v1 *eb_terms;
    uint64_t ipma_count;
    const fullmag_fem_mtj_interfacial_anisotropy_desc_v1 *ipma_terms;
    const fullmag_fem_mixed_body_certificate_v3 *mixed_certificate_v3;
    const fullmag_fem_mtj_barrier_voltage_view_v1 *barrier_voltage_view;
    int32_t refresh_effective_fields;
    int32_t reserved;
} fullmag_fem_mtj_interfaces_config_v1;

typedef struct FULLMAG_MTJ_ALIGN8 {
    fullmag_abi_prefix_v1 prefix;
    int32_t iec_enabled;
    int32_t eb_enabled;
    int32_t ipma_enabled;
    int32_t ipma_m_dependent_nonvariational;
    int32_t gpu_ready;
    uint32_t reserved;
    uint64_t iec_pair_count;
    uint64_t eb_facet_count;
    uint64_t ipma_facet_count;
    double iec_energy_j;
    double eb_energy_j;
    double ipma_energy_j;
    double variational_energy_j;
    double max_iec_field_apm;
    double max_eb_field_apm;
    double max_ipma_field_apm;
} fullmag_fem_mtj_interfaces_state_v1;

FULLMAG_FEM_API int fullmag_fem_validate_mixed_body_certificate_v3(
    const fullmag_fem_mesh_desc *mesh,
    const fullmag_fem_mixed_body_certificate_v3 *certificate,
    char *error_buf,
    uint64_t error_buf_len
);

FULLMAG_FEM_API int fullmag_fem_mtj_configure_interfaces_v1(
    fullmag_fem_backend *handle,
    const fullmag_fem_mtj_interfaces_config_v1 *config
);

/*
 * Configure IEC with spatially varying coefficients at the six Dunavant
 * quadrature points. Arrays are required, finite, and have exactly
 * 6 * sum(iec_terms[t].pair_count) entries in descriptor, pair, quadrature
 * order. The scalar J1/J2 fields in the v1 descriptors are ignored.
 * Quadrature barycentric order is (A1,B1,B1), (B1,A1,B1), (B1,B1,A1),
 * (A2,B2,B2), (B2,A2,B2), (B2,B2,A2), with A1=0.8168475729804585,
 * A2=0.10810301816807023, and B=(1-A)/2. At least one IEC pair is required.
 * Configuration is copied during the call. Other fields retain v1 semantics.
 */
FULLMAG_FEM_API int fullmag_fem_mtj_configure_interfaces_v2(
    fullmag_fem_backend *handle,
    const fullmag_fem_mtj_interfaces_config_v1 *config,
    uint64_t iec_quadrature_count,
    const double *iec_j1_j_per_m2,
    const double *iec_j2_j_per_m2
);

FULLMAG_FEM_API int fullmag_fem_mtj_set_barrier_voltage_view_v1(
    fullmag_fem_backend *handle,
    const fullmag_fem_mtj_barrier_voltage_view_v1 *view
);

FULLMAG_FEM_API int fullmag_fem_mtj_query_interfaces_state_v1(
    fullmag_fem_backend *handle,
    fullmag_fem_mtj_interfaces_state_v1 *out_state
);

FULLMAG_FEM_API int fullmag_fem_mtj_compute_effective_fields_v1(
    fullmag_fem_backend *handle
);

#ifdef __cplusplus
}

static_assert(sizeof(fullmag_abi_prefix_v1) == FULLMAG_MTJ_PREFIX_V1_MIN_SIZE,
              "fullmag_abi_prefix_v1 ABI layout mismatch");
static_assert(sizeof(fullmag_fem_mixed_body_interface_v3_desc) ==
                  FULLMAG_FEM_MIXED_BODY_INTERFACE_V3_DESC_MIN_SIZE_V1,
              "fullmag_fem_mixed_body_interface_v3_desc ABI layout mismatch");
static_assert(sizeof(fullmag_fem_mixed_body_certificate_v3) ==
                  FULLMAG_FEM_MIXED_BODY_CERTIFICATE_V3_MIN_SIZE_V1,
              "fullmag_fem_mixed_body_certificate_v3 ABI layout mismatch");
static_assert(sizeof(fullmag_fem_mtj_interlayer_coupling_desc_v1) ==
                  FULLMAG_FEM_MTJ_INTERLAYER_COUPLING_DESC_V1_MIN_SIZE_V1,
              "fullmag_fem_mtj_interlayer_coupling_desc_v1 ABI layout mismatch");
static_assert(sizeof(fullmag_fem_mtj_exchange_bias_desc_v1) ==
                  FULLMAG_FEM_MTJ_EXCHANGE_BIAS_DESC_V1_MIN_SIZE_V1,
              "fullmag_fem_mtj_exchange_bias_desc_v1 ABI layout mismatch");
static_assert(sizeof(fullmag_fem_mtj_barrier_voltage_view_v1) ==
                  FULLMAG_FEM_MTJ_BARRIER_VOLTAGE_VIEW_V1_MIN_SIZE_V1,
              "fullmag_fem_mtj_barrier_voltage_view_v1 ABI layout mismatch");
static_assert(sizeof(fullmag_fem_mtj_interfacial_anisotropy_desc_v1) ==
                  FULLMAG_FEM_MTJ_INTERFACIAL_ANISOTROPY_DESC_V1_MIN_SIZE_V1,
              "fullmag_fem_mtj_interfacial_anisotropy_desc_v1 ABI layout mismatch");
static_assert(sizeof(fullmag_fem_mtj_interfaces_config_v1) ==
                  FULLMAG_FEM_MTJ_INTERFACES_CONFIG_V1_MIN_SIZE_V1,
              "fullmag_fem_mtj_interfaces_config_v1 ABI layout mismatch");
static_assert(sizeof(fullmag_fem_mtj_interfaces_state_v1) ==
                  FULLMAG_FEM_MTJ_INTERFACES_STATE_V1_MIN_SIZE_V1,
              "fullmag_fem_mtj_interfaces_state_v1 ABI layout mismatch");
#elif defined(__STDC_VERSION__) && __STDC_VERSION__ >= 201112L
_Static_assert(sizeof(fullmag_abi_prefix_v1) == FULLMAG_MTJ_PREFIX_V1_MIN_SIZE,
               "fullmag_abi_prefix_v1 ABI layout mismatch");
_Static_assert(sizeof(fullmag_fem_mixed_body_interface_v3_desc) ==
                   FULLMAG_FEM_MIXED_BODY_INTERFACE_V3_DESC_MIN_SIZE_V1,
               "fullmag_fem_mixed_body_interface_v3_desc ABI layout mismatch");
_Static_assert(sizeof(fullmag_fem_mixed_body_certificate_v3) ==
                   FULLMAG_FEM_MIXED_BODY_CERTIFICATE_V3_MIN_SIZE_V1,
               "fullmag_fem_mixed_body_certificate_v3 ABI layout mismatch");
_Static_assert(sizeof(fullmag_fem_mtj_interlayer_coupling_desc_v1) ==
                   FULLMAG_FEM_MTJ_INTERLAYER_COUPLING_DESC_V1_MIN_SIZE_V1,
               "fullmag_fem_mtj_interlayer_coupling_desc_v1 ABI layout mismatch");
_Static_assert(sizeof(fullmag_fem_mtj_exchange_bias_desc_v1) ==
                   FULLMAG_FEM_MTJ_EXCHANGE_BIAS_DESC_V1_MIN_SIZE_V1,
               "fullmag_fem_mtj_exchange_bias_desc_v1 ABI layout mismatch");
_Static_assert(sizeof(fullmag_fem_mtj_barrier_voltage_view_v1) ==
                   FULLMAG_FEM_MTJ_BARRIER_VOLTAGE_VIEW_V1_MIN_SIZE_V1,
               "fullmag_fem_mtj_barrier_voltage_view_v1 ABI layout mismatch");
_Static_assert(sizeof(fullmag_fem_mtj_interfacial_anisotropy_desc_v1) ==
                   FULLMAG_FEM_MTJ_INTERFACIAL_ANISOTROPY_DESC_V1_MIN_SIZE_V1,
               "fullmag_fem_mtj_interfacial_anisotropy_desc_v1 ABI layout mismatch");
_Static_assert(sizeof(fullmag_fem_mtj_interfaces_config_v1) ==
                   FULLMAG_FEM_MTJ_INTERFACES_CONFIG_V1_MIN_SIZE_V1,
               "fullmag_fem_mtj_interfaces_config_v1 ABI layout mismatch");
_Static_assert(sizeof(fullmag_fem_mtj_interfaces_state_v1) ==
                   FULLMAG_FEM_MTJ_INTERFACES_STATE_V1_MIN_SIZE_V1,
               "fullmag_fem_mtj_interfaces_state_v1 ABI layout mismatch");
#endif

#endif /* FULLMAG_FEM_MTJ_INTERFACES_H */
