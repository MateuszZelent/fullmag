#pragma once

#include "frequency_domain/tangent_frame.hpp"

#include <array>
#include <cstddef>
#include <cstdint>
#include <vector>

namespace fullmag::fem::frequency_domain {

// Non-periodic magnetic Tet4 subspace. Rebuild whenever the equilibrium,
// materials, geometry, active set or MFEM numbering changes.
class BernsteinTangentTransfer {
public:
    using Endpoints = std::array<std::uint32_t, 2>;
    struct Measures {
        std::vector<double> volume_m3;
        std::vector<double> moment_am2;
    };

    // The ordered active vertex prefix supplies the coarse frames. Each
    // subsequent row corresponds to one active edge, in MFEM DOF order.
    // Endpoints are compact vertex indices, sorted within each pair only.
    FrequencyDomainStatus prepare(
        const std::vector<Endpoints> &edge_vertices,
        const std::vector<TangentFrameNode> &frames,
        const std::vector<double> &volume_m3,
        const std::vector<double> &moment_am2,
        char error[128]) noexcept;

    // Check peak transfer storage before copying inputs, then reserve the
    // pairs and completed transfer while extracting the Poisson blocks.
    static bool block_budget(std::uint64_t rows, std::uint64_t edges,
                             std::uint64_t limit, std::uint64_t &available) noexcept;

    const Measures &fine() const noexcept { return fine_; }
    const Measures &coarse() const noexcept { return coarse_; }

    enum class Restriction {
        weak,       // already a covector: P*
        field,      // strong field: D1^-1 P* D2
        native_rf   // precessed GMRES residual: -J D1^-1 P* D2 J
    };

    // Counts are numbers of doubles: Re(x0,y0,...), Im(x0,y0,...).
    // Input and output must be disjoint. Only use the output on success.
    FrequencyDomainStatus prolong(
        const double *coarse, std::size_t coarse_len,
        double *fine, std::size_t fine_len, char error[128]) const noexcept;
    FrequencyDomainStatus restrict_residual(
        Restriction kind, const double *fine, std::size_t fine_len,
        double *coarse, std::size_t coarse_len, char error[128]) const noexcept;

private:
    friend class BernsteinRfTwoLevel;
    friend class BernsteinRfPoisson;
    struct Edge {
        Endpoints vertices;
        double block[2][4]; // row-major E_edge^T E_vertex / 2
    };

    Measures coarse_, fine_;
    std::vector<Edge> edges_;
};

} // namespace fullmag::fem::frequency_domain
