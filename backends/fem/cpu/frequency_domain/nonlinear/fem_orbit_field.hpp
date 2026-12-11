#pragma once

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
    const std::vector<double> &spin_weights_j_s() const noexcept { return weights_; }
    const std::vector<double> &alpha_by_spin() const noexcept { return alpha_by_spin_; }
    const std::vector<double> &reference_m_xyz() const noexcept { return reference_m_xyz_; }

    // Driven FRC uses the same fresh conservative H_eff binding as 2A, with
    // nodal Gilbert alpha supplied separately to the nonlinear LLG solver.
    bool prepare_driven(std::string &error);

    // AoS-3 buffers are restricted to magnetic nodes in magnetic_nodes() order.
    bool evaluate(
        const std::vector<double> &m_active, std::vector<double> &h_active, std::string &error);

private:
    Context &context_;
    std::vector<std::size_t> magnetic_nodes_;
    std::vector<double> weights_;
    std::vector<double> alpha_by_spin_;
    std::vector<double> reference_m_xyz_;
    std::vector<double> m_full_, h_exchange_, h_demag_, h_full_;
};

} // namespace nonlinear
} // namespace fullmag::fem
