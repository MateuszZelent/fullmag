#pragma once

#include <algorithm>
#include <array>
#include <cstddef>
#include <cstdint>
#include <limits>
#include <vector>

namespace fullmag::fdm {

struct PmlFaceProfile {
    uint32_t owner;
    bool plus;
    double boundary, width, d_max, alpha_max;
};

struct PmlProfileView {
    PmlFaceProfile *profiles = nullptr;
    uint32_t count = 0;
};

struct PmlOwners {
    uint16_t ids[4]{};
};

#ifdef __CUDACC__
#define FULLMAG_PML_INLINE __host__ __device__ inline
#else
#define FULLMAG_PML_INLINE inline
#endif

template <class Edge>
FULLMAG_PML_INLINE PmlOwners pml_edge_owners(const Edge &edge, const uint16_t *mask) {
    PmlOwners owners{};
    for (unsigned j = 0; j < edge.n_mech; ++j) owners.ids[j] = mask[edge.cells[j]];
    return owners;
}

template <class Face>
FULLMAG_PML_INLINE PmlOwners pml_face_owners(const Face &face, const uint16_t *mask) {
    PmlOwners owners{};
    if (face.c_minus >= 0) owners.ids[0] = mask[face.c_minus];
    if (face.c_plus >= 0) owners.ids[1] = mask[face.c_plus];
    return owners;
}

FULLMAG_PML_INLINE void eval_pml_profiles(const PmlFaceProfile *profiles, uint32_t count,
    double coordinate, PmlOwners owners, double &damping, double &kappa, double &alpha) {
    damping = 0.0;
    kappa = 1.0;
    alpha = 0.0;
    for (uint32_t j = 0; j < count; ++j) {
        const auto &p = profiles[j];
        if (p.owner && p.owner != owners.ids[0] && p.owner != owners.ids[1]
            && p.owner != owners.ids[2] && p.owner != owners.ids[3]) continue;
        const double inside = p.plus ? p.boundary - coordinate : coordinate - p.boundary;
        const double depth = 1.0 - inside / p.width;
        const double xi = depth < 0.0 ? 0.0 : (depth > 1.0 ? 1.0 : depth);
        const double d = p.d_max * xi * xi * xi;
        const double a = p.alpha_max * (1.0 - xi);
        if (d > damping || (d > 0.0 && d == damping && a > alpha)) {
            damping = d;
            alpha = a;
        }
    }
}

#undef FULLMAG_PML_INLINE

// Entry zero describes the grid exterior. Each other entry is indexed by the material id.
using PmlBounds = std::array<std::array<double, 3>, 2>;
inline std::vector<PmlBounds> pml_bounds(const std::vector<uint16_t> &mask, std::size_t materials,
    const double origin[3], const std::array<uint32_t, 3> dims,
    const std::array<double, 3> h, bool scoped) {
    const double inf = std::numeric_limits<double>::infinity();
    const PmlBounds empty = {{{inf, inf, inf}, {-inf, -inf, -inf}}};
    std::vector<PmlBounds> bounds(materials + 1, empty);
    for (int a = 0; a < 3; ++a) {
        bounds[0][0][a] = origin[a];
        bounds[0][1][a] = origin[a] + dims[a] * h[a];
    }
    if (!scoped) return bounds;
    for (std::size_t c = 0; c < mask.size(); ++c) {
        const unsigned id = mask[c];
        if (id == 0 || id >= bounds.size()) continue;
        const std::size_t coord[3] = {c % dims[0], (c / dims[0]) % dims[1], c / dims[0] / dims[1]};
        for (int a = 0; a < 3; ++a) {
            bounds[id][0][a] = std::min(bounds[id][0][a], origin[a] + coord[a] * h[a]);
            bounds[id][1][a] = std::max(bounds[id][1][a], origin[a] + (coord[a] + 1) * h[a]);
        }
    }
    return bounds;
}

} // namespace fullmag::fdm
