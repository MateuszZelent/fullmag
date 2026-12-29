#ifndef FULLMAG_FEM_MTJ_EIGEN_H
#define FULLMAG_FEM_MTJ_EIGEN_H

#include "fullmag_fem.h"

#include <stddef.h>
#include <stdint.h>

#ifndef FULLMAG_FEM_API
#if defined(_WIN32) || defined(__CYGWIN__)
#define FULLMAG_FEM_API
#else
#define FULLMAG_FEM_API
#endif
#endif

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

#ifdef __cplusplus
extern "C" {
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
#endif

/*
 * Additive MTJ modal linearization term flags extending
 * FullmagFemModalLinearizationDescriptor::term_presence_mask (bits 0..4 live
 * in fullmag_fem.h).
 */
#define FULLMAG_FEM_MODAL_LINEARIZATION_TERM_INTERLAYER_EXCHANGE    (1u << 5)
#define FULLMAG_FEM_MODAL_LINEARIZATION_TERM_EXCHANGE_BIAS          (1u << 6)
#define FULLMAG_FEM_MODAL_LINEARIZATION_TERM_INTERFACIAL_ANISOTROPY (1u << 7)
#define FULLMAG_FEM_MODAL_LINEARIZATION_TERM_LINEARIZED_STT         (1u << 8)

#define FULLMAG_FEM_MODAL_LINEARIZATION_MTJ_SURFACE_TERMS                   \
    (FULLMAG_FEM_MODAL_LINEARIZATION_TERM_INTERLAYER_EXCHANGE |             \
     FULLMAG_FEM_MODAL_LINEARIZATION_TERM_EXCHANGE_BIAS |                   \
     FULLMAG_FEM_MODAL_LINEARIZATION_TERM_INTERFACIAL_ANISOTROPY |          \
     FULLMAG_FEM_MODAL_LINEARIZATION_TERM_LINEARIZED_STT)

#define FULLMAG_FEM_MODAL_LINEARIZATION_MTJ_KNOWN_TERMS                     \
    (FULLMAG_FEM_MODAL_LINEARIZATION_TERM_EXCHANGE |                        \
     FULLMAG_FEM_MODAL_LINEARIZATION_TERM_FIELD |                           \
     FULLMAG_FEM_MODAL_LINEARIZATION_TERM_ANISOTROPY |                      \
     FULLMAG_FEM_MODAL_LINEARIZATION_TERM_DMI |                             \
     FULLMAG_FEM_MODAL_LINEARIZATION_TERM_DEMAG |                           \
     FULLMAG_FEM_MODAL_LINEARIZATION_MTJ_SURFACE_TERMS)

#define FULLMAG_FEM_MODAL_MTJ_EXTENSION_V1_ABI_VERSION 1u
#define FULLMAG_FEM_MODAL_MTJ_EXTENSION_V1_SCHEMA "fullmag_fem_modal_mtj_extension.v1"

#define FULLMAG_FEM_MODAL_MTJ_FLAG_NONE                    0u
#define FULLMAG_FEM_MODAL_MTJ_FLAG_H_EFF0_EXCLUDES_SURFACE (1u << 0)
#define FULLMAG_FEM_MODAL_MTJ_FLAG_INCLUDE_DL_STT          (1u << 1)
#define FULLMAG_FEM_MODAL_MTJ_FLAG_INCLUDE_FL_STT          (1u << 2)
#define FULLMAG_FEM_MODAL_MTJ_FLAG_INCLUDE_GILBERT_DAMPING (1u << 3)
#define FULLMAG_FEM_MODAL_MTJ_FLAG_NON_HERMITIAN           (1u << 4)
#define FULLMAG_FEM_MODAL_MTJ_FLAG_REQUIRE_CUDSS_GENERAL   (1u << 5)
#define FULLMAG_FEM_MODAL_MTJ_FLAG_LUMPED_MASS             (1u << 6)
/*
 * RKKY carrier contains six consecutive records per physical facet, each
 * with the same nodes and area and the J1/J2 for one Dunavant point.
 * Order matches fullmag_fem_mtj_configure_interfaces_v2. Scalar facets
 * in a mixed map are broadcast across the six records.
 */
#define FULLMAG_FEM_MODAL_MTJ_FLAG_IEC_QUADRATURE          (1u << 7)
#define FULLMAG_FEM_MODAL_MTJ_IEC_QUADRATURE_COUNT 6u

#define FULLMAG_FEM_MODAL_MTJ_EXECUTION_AUTO 0
#define FULLMAG_FEM_MODAL_MTJ_EXECUTION_CPU  1
#define FULLMAG_FEM_MODAL_MTJ_EXECUTION_GPU  2

#define FULLMAG_FEM_CUDSS_MTYPE_NONE      0u
#define FULLMAG_FEM_CUDSS_MTYPE_GENERAL   1u
#define FULLMAG_FEM_CUDSS_MTYPE_HERMITIAN 2u
#define FULLMAG_FEM_CUDSS_MTYPE_SYMMETRIC 3u
#define FULLMAG_FEM_CUDSS_MTYPE_HPD       4u
#define FULLMAG_FEM_CUDSS_MTYPE_SPD       5u

#define FULLMAG_FEM_CUDSS_MVIEW_NONE  0u
#define FULLMAG_FEM_CUDSS_MVIEW_FULL  1u
#define FULLMAG_FEM_CUDSS_MVIEW_LOWER 2u
#define FULLMAG_FEM_CUDSS_MVIEW_UPPER 3u

#define FULLMAG_FEM_MODAL_DG0_MATERIAL_FIELD_V1_MIN_SIZE 56u
#define FULLMAG_FEM_MODAL_MTJ_EXTENSION_V1_MIN_SIZE 144u
#define FULLMAG_FEM_MODAL_MTJ_SOLVE_REQUEST_V1_MIN_SIZE 136u
#define FULLMAG_FEM_MODAL_MTJ_SOLVE_RESULT_V1_MIN_SIZE 8784u

/*
 * Per-element DG0 material coefficients [element_count] in SI units.
 * Any NULL array defers cleanly to the base scalar/nodal material path.
 */
typedef struct FULLMAG_MTJ_ALIGN8 FullmagFemModalDg0MaterialFieldV1 {
    fullmag_abi_prefix_v1 prefix;
    uint64_t element_count;
    const double *ms_per_element_a_per_m;
    const double *a_ex_per_element_j_per_m;
} FullmagFemModalDg0MaterialFieldV1;

/*
 * Bilinear + biquadratic RKKY interlayer exchange facet pair on tri3 surfaces:
 * u_iec = -J1 * (m1 . m2) - J2 * (m1 . m2)^2  [J/m^2].
 */
typedef struct FULLMAG_MTJ_ALIGN8 FullmagFemModalRkkyFacetPairV1 {
    uint32_t minus_nodes[3];
    uint32_t plus_nodes[3];
    double area_m2;
    double j1_j_per_m2;
    double j2_j_per_m2;
} FullmagFemModalRkkyFacetPairV1;

/*
 * Single-sided Exchange Bias tri3 facet with unidirectional J_eb and
 * rotatable K_rot anisotropy along unit direction u_eb:
 * u_eb_surf = -J_eb * (m . u_eb) - K_rot * (m . u_eb)^2  [J/m^2].
 */
typedef struct FULLMAG_MTJ_ALIGN8 FullmagFemModalExchangeBiasFacetV1 {
    uint32_t nodes[3];
    uint32_t reserved0;
    double area_m2;
    double j_eb_j_per_m2;
    double k_rot_j_per_m2;
    double u_eb_xyz[3];
} FullmagFemModalExchangeBiasFacetV1;

/*
 * Barrier tri3 interfacial PMA + linear VCMA facet:
 * u_ipma = -(Ks0 + xi_vcma * delta_phi0 / t_barrier) * (m . n_hat)^2  [J/m^2].
 */
typedef struct FULLMAG_MTJ_ALIGN8 FullmagFemModalIpmaVcmaFacetV1 {
    uint32_t nodes[3];
    uint32_t reserved0;
    double area_m2;
    double ks0_j_per_m2;
    double xi_vcma_j_per_v_m;
    double delta_phi0_v;
    double t_barrier_m;
    double n_hat_xyz[3];
} FullmagFemModalIpmaVcmaFacetV1;

/*
 * Barrier tri3 linearized FL/DL interfacial spin-transfer torque facet pair.
 * tau_fl, tau_dl and angle derivatives dtau_*_dc0 are expressed in [J/m^2].
 * fl_active / rl_active indicate whether the FL/RL layer has dynamical DOFs;
 * fl_receives_torque / rl_receives_torque independently control whether
 * torque acts on that layer. Equilibrium unit directions
 * fl_equilibrium_m0_xyz / rl_equilibrium_m0_xyz provide explicit fallback
 * directions when static layers lack nodal m0.
 */
typedef struct FULLMAG_MTJ_ALIGN8 FullmagFemModalSttFacetPairV1 {
    uint32_t fl_nodes[3];
    uint32_t rl_nodes[3];
    uint32_t fl_active;
    uint32_t rl_active;
    uint32_t fl_receives_torque;
    uint32_t rl_receives_torque;
    double area_m2;
    double tau_fl_j_per_m2;
    double tau_dl_j_per_m2;
    double dtau_fl_dc0_j_per_m2;
    double dtau_dl_dc0_j_per_m2;
    double fl_equilibrium_m0_xyz[3];
    double rl_equilibrium_m0_xyz[3];
} FullmagFemModalSttFacetPairV1;

/*
 * Append-only MTJ extension carrier consumed by the shared-domain P1/DG0
 * assembler and the CPU/GPU modal solvers.
 */
typedef struct FULLMAG_MTJ_ALIGN8 FullmagFemModalMtjExtensionV1 {
    fullmag_abi_prefix_v1 prefix;
    uint32_t mtj_flags;
    uint32_t reserved0;
    const char *schema_version;
    const char *mtj_extension_digest;
    const FullmagFemModalDg0MaterialFieldV1 *dg0_materials;
    const double *volume_only_h_eff0_xyz;
    uint64_t volume_only_h_eff0_xyz_count;
    const FullmagFemModalRkkyFacetPairV1 *rkky_facet_pairs;
    uint64_t rkky_facet_pair_count;
    const FullmagFemModalExchangeBiasFacetV1 *exchange_bias_facets;
    uint64_t exchange_bias_facet_count;
    const FullmagFemModalIpmaVcmaFacetV1 *ipma_vcma_facets;
    uint64_t ipma_vcma_facet_count;
    const FullmagFemModalSttFacetPairV1 *stt_facet_pairs;
    uint64_t stt_facet_pair_count;
} FullmagFemModalMtjExtensionV1;

typedef struct FULLMAG_MTJ_ALIGN8 FullmagFemModalMtjSolveRequestV1 {
    fullmag_abi_prefix_v1 prefix;
    const FullmagFemModalSharedDomainPayload *shared_domain_payload;
    const FullmagFemModalMtjExtensionV1 *mtj_extension;
    const char *target_kind;
    double target_frequency_hz;
    double frequency_min_hz;
    double frequency_max_hz;
    double residual_tolerance;
    uint32_t requested_mode_count;
    int32_t max_outer_iterations;
    int32_t max_linear_iterations;
    int32_t execution_target;
    int32_t include_gilbert_damping;
    int32_t export_eigenvectors;
    double alpha_uniform;
    double gamma0_m_per_a_s;
    double mu0_t_m_a;
} FullmagFemModalMtjSolveRequestV1;

typedef struct FULLMAG_MTJ_ALIGN8 FullmagFemModalMtjSolveResultV1 {
    fullmag_abi_prefix_v1 prefix;
    int32_t status;
    uint32_t accepted_mode_count;
    uint32_t is_non_hermitian;
    uint32_t used_cudss_mtype_general;
    uint32_t used_cudss_mtype_hermitian;
    uint32_t cpu_fallback_used;
    uint32_t cudss_matrix_type_code;
    uint32_t cudss_matrix_view_code;
    uint64_t q_dof_count;
    uint64_t phi_dof_count;
    double relative_residual;
    double magnetic_block_backward_error;
    double poisson_block_backward_error;
    double slepc_reported_backward_error;
    double *eigenvalue_real_per_s;
    double *eigenvalue_imag_rad_per_s;
    double *omega_rad_s;
    double *frequency_hz;
    double *decay_rate_per_s;
    double *mode_relative_residuals;
    double *mode_q_real_imag;
    uint64_t mode_q_real_imag_len;
    char error_message[256];
    char stop_reason[96];
    char solver_adapter[64];
    char diagnostics_json[8192];
} FullmagFemModalMtjSolveResultV1;

FULLMAG_FEM_API int32_t fullmag_fem_modal_mtj_extension_v1_validate(
    const FullmagFemModalMtjExtensionV1 *extension,
    uint32_t term_presence_mask,
    uint64_t node_count,
    uint64_t element_count,
    char *out_error_message,
    uint64_t out_error_message_capacity);

FULLMAG_FEM_API int32_t fullmag_fem_modal_mtj_shared_domain_solve_v1(
    const FullmagFemModalMtjSolveRequestV1 *request,
    FullmagFemModalMtjSolveResultV1 *out_result);

FULLMAG_FEM_API void fullmag_fem_modal_mtj_result_v1_destroy(
    FullmagFemModalMtjSolveResultV1 *result);

#ifdef __cplusplus
}

static_assert(sizeof(FullmagFemModalDg0MaterialFieldV1) ==
                  FULLMAG_FEM_MODAL_DG0_MATERIAL_FIELD_V1_MIN_SIZE,
              "FullmagFemModalDg0MaterialFieldV1 ABI layout mismatch");
static_assert(sizeof(FullmagFemModalRkkyFacetPairV1) == 48,
              "FullmagFemModalRkkyFacetPairV1 ABI layout mismatch");
static_assert(sizeof(FullmagFemModalExchangeBiasFacetV1) == 64,
              "FullmagFemModalExchangeBiasFacetV1 ABI layout mismatch");
static_assert(sizeof(FullmagFemModalIpmaVcmaFacetV1) == 80,
              "FullmagFemModalIpmaVcmaFacetV1 ABI layout mismatch");
static_assert(sizeof(FullmagFemModalSttFacetPairV1) == 128,
              "FullmagFemModalSttFacetPairV1 ABI layout mismatch");
static_assert(sizeof(FullmagFemModalMtjExtensionV1) ==
                  FULLMAG_FEM_MODAL_MTJ_EXTENSION_V1_MIN_SIZE,
              "FullmagFemModalMtjExtensionV1 ABI layout mismatch");
static_assert(sizeof(FullmagFemModalMtjSolveRequestV1) ==
                  FULLMAG_FEM_MODAL_MTJ_SOLVE_REQUEST_V1_MIN_SIZE,
              "FullmagFemModalMtjSolveRequestV1 ABI layout mismatch");
static_assert(sizeof(FullmagFemModalMtjSolveResultV1) ==
                  FULLMAG_FEM_MODAL_MTJ_SOLVE_RESULT_V1_MIN_SIZE,
              "FullmagFemModalMtjSolveResultV1 ABI layout mismatch");
#elif defined(__STDC_VERSION__) && __STDC_VERSION__ >= 201112L
_Static_assert(sizeof(FullmagFemModalDg0MaterialFieldV1) ==
                   FULLMAG_FEM_MODAL_DG0_MATERIAL_FIELD_V1_MIN_SIZE,
               "FullmagFemModalDg0MaterialFieldV1 ABI layout mismatch");
_Static_assert(sizeof(FullmagFemModalRkkyFacetPairV1) == 48,
               "FullmagFemModalRkkyFacetPairV1 ABI layout mismatch");
_Static_assert(sizeof(FullmagFemModalExchangeBiasFacetV1) == 64,
               "FullmagFemModalExchangeBiasFacetV1 ABI layout mismatch");
_Static_assert(sizeof(FullmagFemModalIpmaVcmaFacetV1) == 80,
               "FullmagFemModalIpmaVcmaFacetV1 ABI layout mismatch");
_Static_assert(sizeof(FullmagFemModalSttFacetPairV1) == 128,
               "FullmagFemModalSttFacetPairV1 ABI layout mismatch");
_Static_assert(sizeof(FullmagFemModalMtjExtensionV1) ==
                   FULLMAG_FEM_MODAL_MTJ_EXTENSION_V1_MIN_SIZE,
               "FullmagFemModalMtjExtensionV1 ABI layout mismatch");
_Static_assert(sizeof(FullmagFemModalMtjSolveRequestV1) ==
                   FULLMAG_FEM_MODAL_MTJ_SOLVE_REQUEST_V1_MIN_SIZE,
               "FullmagFemModalMtjSolveRequestV1 ABI layout mismatch");
_Static_assert(sizeof(FullmagFemModalMtjSolveResultV1) ==
                   FULLMAG_FEM_MODAL_MTJ_SOLVE_RESULT_V1_MIN_SIZE,
               "FullmagFemModalMtjSolveResultV1 ABI layout mismatch");
#endif

#endif /* FULLMAG_FEM_MTJ_EIGEN_H */
