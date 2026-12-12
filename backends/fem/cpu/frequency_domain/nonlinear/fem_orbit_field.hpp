#pragma once

#include <array>
#include <complex>
#include <cstddef>
#include <string>
#include <vector>

namespace fullmag::fem {
struct Context;

namespace nonlinear {

// The caller owns a dedicated FEM context for the duration of the solve.
// Field assembly may reuse its linear workspaces, but never advances time.
class FemOrbitField {
public:
    explicit FemOrbitField(Context &context);

    bool prepare(std::string &error);
    const std::vector<std::size_t> &magnetic_nodes() const noexcept { return magnetic_nodes_; }
    const std::vector<std::size_t> &orbit_nodes() const noexcept { return orbit_nodes_; }
    const std::vector<std::size_t> &orbit_spin_index_by_node() const noexcept { return orbit_spin_index_by_node_; }
    bool has_periodic_cell() const noexcept { return periodic_cell_; }
    // The ABI flag certifies the signed Bloch projection, not the source
    // periodic solve used at Gamma.
    bool uses_periodic_bloch_demag() const noexcept {
        return periodic_bloch_operator_ready_ && !periodic_demag_derivative_.empty() &&
               periodic_bloch_q_xyz_rad_per_m_ != std::array<double, 3>{};
    }
    const std::vector<double> &spin_weights_j_s() const noexcept { return weights_; }
    const std::vector<double> &alpha_by_spin() const noexcept { return alpha_by_spin_; }
    const std::vector<double> &reference_m_xyz() const noexcept { return reference_m_xyz_; }

    // Driven FRC uses the same fresh conservative H_eff binding as 2A, with
    // nodal Gilbert alpha supplied separately to the nonlinear LLG solver.
    bool prepare_driven(std::string &error);

    // Prepare current-driven autonomous 2C physics without relaxing 2A/2B gates.
    // Only one static CPP-v2 or prescribed-SOT-v1 source is admitted.
    bool prepare_autonomous(std::string &error);
    bool evaluate_current_torque_batch(
        std::size_t phase_count,
        std::size_t spin_count,
        const double *phase_rad,
        const double *magnetization_aos,
        double current_density_a_per_m2,
        double *direct_torque_aos,
        std::string &error);
    double autonomous_reference_current_a_per_m2() const noexcept {
        return autonomous_reference_current_a_per_m2_;
    }

    // Prepare the signed, independent spatial Bloch operator for a periodic 2B cell.
    bool prepare_periodic_cell_bloch(
        const double q_xyz_rad_per_m[3], std::string &error);

    // Evaluate the complex variational field for one periodic-cell Q. Inputs and
    // outputs are phase-major over orbit_nodes(); the saved base orbit is real.
    bool evaluate_periodic_cell_bloch(
        const double q_xyz_rad_per_m[3],
        std::size_t phase_count,
        const double *phase_rad,
        const double *base_magnetization_aos,
        const std::complex<double> *delta_magnetization_aos,
        std::complex<double> *delta_effective_field_aos,
        std::string &error);

    // AoS-3 buffers are restricted to periodic representatives in orbit_nodes() order.
    bool evaluate(
        const std::vector<double> &m_active, std::vector<double> &h_active, std::string &error);

private:
    bool prepare_driven_impl(std::string &error, bool allow_static_current_torque);

    Context &context_;
    bool autonomous_prepared_ = false;
    double autonomous_reference_current_a_per_m2_ = 0.0;
    std::vector<double> torque_m_full_, torque_rhs_full_;
    std::vector<std::size_t> magnetic_nodes_;
    std::vector<std::size_t> orbit_nodes_;
    std::vector<std::size_t> orbit_spin_index_by_node_;
    bool periodic_cell_ = false;
    std::vector<double> weights_;
    std::vector<double> alpha_by_spin_;
    std::vector<double> reference_m_xyz_;
    std::vector<double> m_full_, h_exchange_, h_demag_, h_full_;
    std::array<double, 3> periodic_bloch_q_xyz_rad_per_m_{};
    bool periodic_bloch_operator_ready_ = false;
    bool periodic_gamma_difference_ = false;
    // Per-Q field map -(2/mu0) M_Q^{-1} K_Q, applied to all three components.
    std::vector<std::complex<double>> periodic_bloch_exchange_;
    // Full 3N by 3N field derivative, real at Gamma and complex for signed Q.
    std::vector<std::complex<double>> periodic_demag_derivative_;
};

} // namespace nonlinear
} // namespace fullmag::fem
