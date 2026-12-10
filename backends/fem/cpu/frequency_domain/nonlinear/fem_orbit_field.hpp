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

    // AoS-3 buffers are restricted to magnetic nodes in magnetic_nodes() order.
    bool evaluate(
        const std::vector<double> &m_active, std::vector<double> &h_active, std::string &error);

private:
    Context &context_;
    std::vector<std::size_t> magnetic_nodes_;
    std::vector<double> weights_;
    std::vector<double> m_full_, h_exchange_, h_demag_, h_full_;
};

} // namespace nonlinear
} // namespace fullmag::fem
