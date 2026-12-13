#pragma once

#include "cpu/frequency_domain/nonlinear/conservative_orbit.hpp"

#include <array>
#include <complex>
#include <cstddef>
#include <cstdint>
#include <memory>
#include <string>
#include <vector>

namespace fullmag::fem::nonlinear {

/**
 * Input view for the native CPU P1 cross-section field operator.
 *
 * Nodes are local (u,v) coordinates in metres and the longitudinal waveguide
 * direction is the third axis of the supplied right-handed orthonormal frame.
 * Magnetization, bias fields, and returned effective fields use global xyz
 * components. The provider transforms full 3-component vectors to and from
 * the local (u,v,axis) frame; it does not project them onto a tangent plane.
 *
 * Triangle material coefficients are elementwise constants. Air elements
 * remain in the scalar-potential mesh but do not contribute magnetic sources,
 * exchange, or magnetic mass. For demagnetization, all supplied triangles
 * participate in the finite-air P1 potential solve, with homogeneous
 * Dirichlet values on exactly the supplied outer boundary edges.
 */
struct WaveguideOrbitFieldProblem {
    std::size_t node_count = 0;
    std::size_t triangle_count = 0;
    std::size_t outer_dirichlet_edge_count = 0;

    const double *nodes_uv_m = nullptr;                 // [node][u,v]
    const std::uint32_t *triangle_nodes = nullptr;      // [triangle][3]
    const std::uint8_t *magnetic_element_mask = nullptr; // [triangle], 0 or 1
    const std::uint32_t *outer_dirichlet_edges = nullptr; // [edge][node_a,node_b]

    const double *saturation_magnetization_a_per_m_by_element = nullptr; // [triangle]
    const double *exchange_a_j_per_m_by_element = nullptr;               // [triangle]
    double gamma0_m_per_a_s = 0.0; // uniform scalar required by ConservativeOrbitProblem

    // Signed projection of the requested global wave vector onto frame_axis_xyz.
    double wave_number_rad_per_m = 0.0;
    std::array<double, 3> frame_e_u_xyz{};
    std::array<double, 3> frame_e_v_xyz{};
    std::array<double, 3> frame_axis_xyz{};

    // The total static bias is the sum of this uniform field and an optional
    // nodal P1 field. Both are given in global xyz components and A/m.
    std::array<double, 3> uniform_bias_a_per_m_xyz{};
    const double *nodal_bias_a_per_m_xyz = nullptr; // optional [node][xyz]

    // Optional uniaxial K1 coefficient (J/m^3) and global unit-axis vector
    // [triangle][xyz]. The axis is normalized after checking that it is finite
    // and nonzero. Null K1 and axis pointers disable this local interaction.
    const double *uniaxial_k1_j_per_m3_by_element = nullptr;
    const double *uniaxial_axis_xyz_by_element = nullptr;

    // DMI is deliberately rejected until its finite-k variational form is
    // implemented and independently validated. Null or exactly-zero fields
    // are accepted; nonzero values are reported as unsupported.
    const double *interfacial_dmi_j_per_m2_by_element = nullptr;
    const double *bulk_dmi_j_per_m2_by_element = nullptr;

    // Optional cancellation poller, called between harmonic solves and after
    // each sparse solve. It must not throw and must be safe on the callback
    // thread. MFEM's individual CG iterations are not interruptible here.
    void *interrupt_user_context = nullptr;
    bool (*should_interrupt)(void *user_context) noexcept = nullptr;

    // When false, skip the scalar-potential solve. This is useful for isolated
    // Zeeman, anisotropy, and exchange operator checks and does not change the
    // requested demag model implicitly.
    bool demag_enabled = true;
};

/**
 * Full-vector FEM CPU field evaluator for conservative finite-k waveguide
 * orbits on a triangular P1 cross-section.
 *
 * The class owns copies of all view data after prepare(). Its callback has the
 * same phase-major AoS-3 contract as ConservativeOrbitFieldCallback:
 * [phase][active magnetic node][global xyz], with H in A/m. The provider is
 * intentionally initial-scope: P1 tri3, elementwise-constant Ms/A/K1, one
 * uniform gamma0, static bias, optional uniaxial K1, exchange, and optional
 * finite-air Dirichlet magnetostatics. DMI and other dynamic/nonconservative
 * interactions are not silently omitted; callers must reject them before
 * admission.
 */
class WaveguideOrbitField {
public:
    explicit WaveguideOrbitField(const WaveguideOrbitFieldProblem &problem);
    ~WaveguideOrbitField();

    WaveguideOrbitField(const WaveguideOrbitField &) = delete;
    WaveguideOrbitField &operator=(const WaveguideOrbitField &) = delete;
    WaveguideOrbitField(WaveguideOrbitField &&) = delete;
    WaveguideOrbitField &operator=(WaveguideOrbitField &&) = delete;

    bool prepare(std::string &error);

    // Number of distinct finite-air operators assembled since prepare().
    std::size_t poisson_assembly_count() const noexcept;

    // Global cross-section node indices in the stable AoS spin order.
    const std::vector<std::uint32_t> &magnetic_nodes() const noexcept;

    // Mu0*Ms/gamma0 times the P1 nodal integration weight. Units are J s/m,
    // the spin action per unit longitudinal length.
    const std::vector<double> &spin_action_per_length_j_s_per_m() const noexcept;

    // Evaluates all phases in one call. phase_rad must be a uniform periodic
    // grid (the orbit solver's phase and validation grids satisfy this).
    bool evaluate_batch(
        std::size_t phase_count,
        std::size_t spin_count,
        const double *phase_rad,
        const double *magnetization_aos,
        double *effective_field_aos,
        char *error_message,
        std::size_t error_capacity) noexcept;

    // Applies the exact linear FEM field operator to a complex periodic
    // perturbation with axial Bloch modulation Q. After Fourier transforming
    // the Cartesian perturbation, harmonic h uses the physical sideband
    // kappa_h = Q + h * wave_number_rad_per_m. Unlike evaluate_batch(), this
    // operation does not impose conjugate symmetry between positive and
    // negative harmonics at fixed Q.
    bool evaluate_bloch_linearized_batch(
        double modulation_q_rad_per_m,
        std::size_t phase_count,
        std::size_t spin_count,
        const double *phase_rad,
        const std::complex<double> *delta_magnetization_aos,
        std::complex<double> *delta_effective_field_aos,
        char *error_message,
        std::size_t error_capacity) noexcept;

    static bool evaluate_bloch_callback(
        void *user_context,
        double modulation_q_rad_per_m,
        std::size_t phase_count,
        std::size_t spin_count,
        const double *phase_rad,
        const std::complex<double> *delta_magnetization_aos,
        std::complex<double> *delta_effective_field_aos,
        char *error_message,
        std::size_t error_capacity) noexcept;

    static bool evaluate_callback(
        void *user_context,
        std::size_t phase_count,
        std::size_t spin_count,
        const double *phase_rad,
        const double *magnetization_aos,
        double *effective_field_aos,
        char *error_message,
        std::size_t error_capacity) noexcept;

    fd::ConservativeOrbitFieldCallback callback() noexcept;

private:
    struct Impl;
    std::unique_ptr<Impl> impl_;
};

} // namespace fullmag::fem::nonlinear
