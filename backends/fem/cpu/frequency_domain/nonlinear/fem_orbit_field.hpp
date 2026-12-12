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
    bool uses_periodic_bloch_demag() const noexcept { return periodic_bloch_operator_ready_ && !periodic_bloch_demag_.empty(); }
    const std::vector<double> &spin_weights_j_s() const noexcept { return weights_; }
    const std::vector<double> &alpha_by_spin() const noexcept { return alpha_by_spin_; }
    const std::vector<double> &reference_m_xyz() const noexcept { return reference_m_xyz_; }

    // Driven FRC uses the same fresh conservative H_eff binding as 2A, with
    // nodal Gilbert alpha supplied separately to the nonlinear LLG solver.
    bool prepare_driven(std::string &error);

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
    Context &context_;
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
    // Full 3N by 3N field derivative from the signed Dirichlet Poisson solve.
    std::vector<std::complex<double>> periodic_bloch_demag_;
};

} // namespace nonlinear
} // namespace fullmag::fem
