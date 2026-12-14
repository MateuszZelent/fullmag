#ifndef FULLMAG_FEM_FLOQUET_HILL_H
#define FULLMAG_FEM_FLOQUET_HILL_H

#include "fullmag_fem.h"
#include "fullmag_fem_waveguide_orbit.h"

#ifdef __cplusplus
extern "C" {
#endif

#define FULLMAG_FEM_FLOQUET_HILL_ABI_V1 1u

typedef enum fullmag_fem_floquet_hill_orbit_kind_v1 {
    FULLMAG_FEM_FLOQUET_HILL_ORBIT_CONSERVATIVE_2A = 1,
    FULLMAG_FEM_FLOQUET_HILL_ORBIT_DRIVEN_2B = 2,
    FULLMAG_FEM_FLOQUET_HILL_ORBIT_AUTO_OSCILLATOR_2C = 3,
} fullmag_fem_floquet_hill_orbit_kind_v1;

typedef struct fullmag_fem_floquet_hill_request_v1 {
    uint32_t abi_version;
    uint32_t struct_size;
    uint32_t orbit_kind;
    uint32_t hill_harmonics;
    uint32_t num_exponents;
    uint32_t reserved;
    uint64_t phase_count;
    uint64_t node_count;
    uint64_t active_node_count;
    const double *orbit_m_xyz; /* full dense [phase][node][xyz], dimensionless */
    uint64_t orbit_len;
    double angular_frequency_rad_s;
    double drive_cos_a_per_m_xyz[3];
    double drive_sin_a_per_m_xyz[3];
    double orbit_residual_rtol;
    double hill_residual_rtol;
    double replica_convergence_rtol;
    double replica_shift_rtol;
    double max_outer_harmonic_fraction;
    double goldstone_multiplier_tol;
    fullmag_fem_interrupt_poll_fn interrupt_poll;
    void *interrupt_user_data;
} fullmag_fem_floquet_hill_request_v1;

typedef struct fullmag_fem_floquet_hill_certificate_v1 {
    uint32_t abi_version;
    uint32_t struct_size;
    uint32_t flags;
    uint32_t exponent_count;
    uint32_t operator_phase_count;
    uint32_t hill_harmonics;
    uint32_t refinement_hill_harmonics;
    uint32_t reserved;
    uint64_t active_node_count;
    uint64_t complex_matrix_dimension;
    uint64_t field_sample_count;
    double maximum_unit_norm_error;
    double relative_gilbert_residual;
    double maximum_hill_relative_residual;
    double spectrum_refinement_relative_error;
    /* -1 when fixed-Q sidebands make a same-Q replica-shift check inapplicable. */
    double replica_shift_relative_error;
    double maximum_outer_harmonic_fraction;
    /* -1 when no autonomous Goldstone check is applicable. */
    double goldstone_multiplier_distance;
} fullmag_fem_floquet_hill_certificate_v1;

enum {
    FULLMAG_FEM_FLOQUET_HILL_CERT_ORBIT_RESIDUAL_VALID = 1u << 0,
    FULLMAG_FEM_FLOQUET_HILL_CERT_HILL_RESIDUAL_VALID = 1u << 1,
    FULLMAG_FEM_FLOQUET_HILL_CERT_REPLICA_CONVERGENCE_VALID = 1u << 2,
    FULLMAG_FEM_FLOQUET_HILL_CERT_REPLICA_SHIFT_VALID = 1u << 3,
    FULLMAG_FEM_FLOQUET_HILL_CERT_GOLDSTONE_CHECKED = 1u << 4,
    FULLMAG_FEM_FLOQUET_HILL_CERT_GOLDSTONE_VALID = 1u << 5,
    FULLMAG_FEM_FLOQUET_HILL_CERT_FIXED_Q_SIDEBANDS = 1u << 6,
    FULLMAG_FEM_FLOQUET_HILL_CERT_PERIODIC_CELL_BLOCH = 1u << 7,
    FULLMAG_FEM_FLOQUET_HILL_CERT_PERIODIC_BLOCH_DEMAG = 1u << 8,
    FULLMAG_FEM_FLOQUET_HILL_CERT_DC_TORQUE = 1u << 9,
};

/*
 * Solve the real FEM P1 full-orbit Hill problem on an exclusively owned
 * backend handle. orbit_m_xyz is the complete saved period, with no duplicated
 * endpoint, and uses dense mesh order [phase][node][xyz]. The solver checks
 * node_count and active_node_count against the prepared FEM context, compacts
 * its magnetic nodes, and independently certifies the full Gilbert residual.
 * RF quadratures are laboratory-frame vectors in A/m and must be zero for 2A.
 *
 * Each output buffer contains `2*num_exponents` doubles arranged as
 * [real(mu_0),imag(mu_0),...] in s^-1 and [real(rho_0),imag(rho_0),...] in
 * dimensionless units. Both arrays and the certificate are committed only
 * after orbit, Hill, K-refinement, replica-shift, and applicable Goldstone
 * checks pass. This entry point accepts 2A (with a phase check) and 2B
 * (phase locked). Autonomous 2C uses the DC entry point below. Fixed-Q
 * traveling-wave stability and signed-Q periodic-cell 2B stability use their
 * separate Bloch operators and entrypoints below.
 */
FULLMAG_FEM_API int fullmag_fem_backend_solve_floquet_hill_v1(
    fullmag_fem_backend *handle,
    const fullmag_fem_floquet_hill_request_v1 *request,
    double *out_mu_s_inv_ri,
    uint64_t out_mu_len,
    double *out_multiplier_ri,
    uint64_t out_multiplier_len,
    fullmag_fem_floquet_hill_certificate_v1 *certificate
);

/*
 * Linearize full LLGS at one accepted, autonomous 2C period on a finite
 * nonperiodic P1 mesh. Both RF quadratures must vanish. The backend retains
 * the signed CPP or SOT current of the original plan. Pass the signed
 * current [A/m^2] of this specific accepted orbit for its residual and all
 * perturbations. The DC torque, its derivative and time-translation mode
 * are mandatory. The request layout and output order are as above.
 */
FULLMAG_FEM_API int fullmag_fem_backend_solve_dc_floquet_hill_v1(
    fullmag_fem_backend *handle,
    const fullmag_fem_floquet_hill_request_v1 *request,
    double current_density_a_per_m2,
    double *out_mu_s_inv_ri,
    uint64_t out_mu_len,
    double *out_multiplier_ri,
    uint64_t out_multiplier_len,
    fullmag_fem_floquet_hill_certificate_v1 *certificate
);

/*
 * Solve signed-Q Bloch stability of a phase-locked 2B orbit on the exact
 * periodic P1 source cell. The orbit is full dense [phase][node][xyz] data
 * and must be equal on every period-pair class (the driven Gamma source).
 * `q_xyz_rad_per_m` is a signed Cartesian vector in the span of the source
 * period-pair translations. The native provider uses full nodal C(Q), with
 * C_i=exp(-i Q dot (r_i-r_rep)), for every temporal Hill harmonic. The same
 * source mesh, active mask, materials, and selected Ms mass operator are used
 * to evaluate the complete driven-2B LLG residual and complex perturbation.
 * This route performs principal-strip and same-Q temporal-replica
 * certification. Phase-locked 2B has no Goldstone multiplier check, including
 * at Q=0. The nonzero-Q demag route uses the source Dirichlet airbox and
 * the source potential's periodic DOF classes. Nonzero-Q DMI, interlayer
 * exchange, and exchange bias require separate native operators.
 */
FULLMAG_FEM_API int fullmag_fem_backend_solve_periodic_floquet_hill_v1(
    fullmag_fem_backend *handle,
    const fullmag_fem_floquet_hill_request_v1 *request,
    const double q_xyz_rad_per_m[3],
    double *out_mu_s_inv_ri,
    uint64_t out_mu_len,
    double *out_multiplier_ri,
    uint64_t out_multiplier_len,
    fullmag_fem_floquet_hill_certificate_v1 *certificate
);

/*
 * Solve fixed-Q TW-Bloch-S2 2A stability on a waveguide P1 cross section.
 * `carrier` supplies geometry, materials, frame, bias, k0, gamma, and the
 * finite-air policy; its seed/reference/action/frequency fields are ignored.
 * `request` supplies the complete saved cross-section orbit in dense
 * [phase][node][xyz] order. The operator uses kappa_h = Q + h*k0 after
 * Cartesian W multiplication and returns raw fixed-Q exponents. K/K+1
 * certification is performed at the same Q without a same-Q replica-shift
 * test. The existing full-volume Q=0 ABI remains unchanged.
 */
FULLMAG_FEM_API int fullmag_fem_solve_waveguide_floquet_hill_v1(
    const fullmag_fem_waveguide_orbit_request_v1 *carrier,
    const fullmag_fem_floquet_hill_request_v1 *request,
    double modulation_q_rad_per_m,
    double *out_mu_s_inv_ri,
    uint64_t out_mu_len,
    double *out_multiplier_ri,
    uint64_t out_multiplier_len,
    fullmag_fem_floquet_hill_certificate_v1 *certificate,
    char *error_message,
    uint64_t error_capacity
);

#ifdef __cplusplus
}
#endif

#endif
