#pragma once

#include <array>
#include <cstddef>
#include <cstdint>
#include <limits>
#include <vector>

namespace fullmag::fem::frequency_domain {

// Immutable after extraction. Both CSRs use compact free scalar potential
// rows (all air and magnetic elements), with sorted unique columns.
// Dirichlet DOFs do not occupy a row or column of K, S or Q.
struct BernsteinPoissonBlocks {
    static constexpr std::uint32_t fixed = std::numeric_limits<std::uint32_t>::max();

    std::vector<std::size_t> k_row_ptr;
    std::vector<std::uint32_t> k_col;
    std::vector<double> k_value; // K [m], after BC

    std::vector<std::size_t> s_row_ptr;
    std::vector<std::uint32_t> s_col; // compact magnetic Bernstein index
    std::vector<std::array<double, 2>> s_value; // S [A m], in (e1,e2)

    // q_vertices.size() is the number of free P2 potential DOFs. For row i,
    // Q contributes 1/2 per listed free P1 endpoint; skip each fixed entry.
    // The free vertices are the first coarse_count rows, each with {i,i}.
    std::uint32_t coarse_count = 0;
    std::vector<std::array<std::uint32_t, 2>> q_vertices;
    std::vector<std::uint32_t> magnetic_to_potential; // free P2 row or fixed
    std::size_t storage_bytes = 0; // logical owned vector bytes

    // Optional RAS partition input. One row per active magnetic control,
    // including controls on prescribed potential entities. Sorted, unique
    // columns never depend on the numerical sparsity of K or S.
    std::vector<std::array<double, 3>> positions; // Q2 nodal sites [m]
    std::vector<std::size_t> mag_ptr, phi_ptr;
    std::vector<std::uint32_t> mag_neighbors; // magnetic cells, includes self
    std::vector<std::uint32_t> phi_neighbors; // free potential in all incident cells
};

} // namespace fullmag::fem::frequency_domain
