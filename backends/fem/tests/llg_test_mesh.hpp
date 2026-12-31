#pragma once

/* Conforming Kuhn tetrahedra and exterior facets for LLG qualification. */
#include "fullmag_fem.h"

#include <cstdint>
#include <vector>

namespace llg_test {

struct OwnedTetMesh {
    std::vector<double> nodes_xyz;
    std::vector<uint32_t> cell_types;
    std::vector<uint32_t> cell_offsets;
    std::vector<uint32_t> cell_nodes;
    std::vector<uint64_t> cell_ordinals;
    std::vector<uint32_t> cell_markers;
    std::vector<uint32_t> facet_types;
    std::vector<uint32_t> facet_roles;
    std::vector<uint32_t> facet_offsets;
    std::vector<uint32_t> facet_nodes;
    std::vector<uint64_t> facet_ordinals;
    std::vector<uint32_t> facet_markers;
    std::vector<uint32_t> periodic_node_pairs;
    std::vector<uint32_t> periodic_boundary_pair_markers;

    uint64_t node_count() const
    {
        return static_cast<uint64_t>(nodes_xyz.size() / 3u);
    }

    fullmag_fem_mesh_desc to_desc() const
    {
        fullmag_fem_mesh_desc desc{};
        desc.abi_version = FULLMAG_FEM_MESH_DESC_ABI_VERSION;
        desc.struct_size = sizeof(fullmag_fem_mesh_desc);
        desc.nodes_xyz = nodes_xyz.data();
        desc.nodes_xyz_len = static_cast<uint64_t>(nodes_xyz.size());
        desc.cell_types = cell_types.data();
        desc.cell_types_len = static_cast<uint64_t>(cell_types.size());
        desc.cell_offsets = cell_offsets.data();
        desc.cell_offsets_len = static_cast<uint64_t>(cell_offsets.size());
        desc.cell_nodes = cell_nodes.data();
        desc.cell_nodes_len = static_cast<uint64_t>(cell_nodes.size());
        desc.cell_global_ordinals = cell_ordinals.data();
        desc.cell_global_ordinals_len = static_cast<uint64_t>(cell_ordinals.size());
        desc.cell_markers = cell_markers.data();
        desc.cell_markers_len = static_cast<uint64_t>(cell_markers.size());
        desc.facet_types = facet_types.data();
        desc.facet_types_len = static_cast<uint64_t>(facet_types.size());
        desc.facet_roles = facet_roles.data();
        desc.facet_roles_len = static_cast<uint64_t>(facet_roles.size());
        desc.facet_offsets = facet_offsets.data();
        desc.facet_offsets_len = static_cast<uint64_t>(facet_offsets.size());
        desc.facet_nodes = facet_nodes.data();
        desc.facet_nodes_len = static_cast<uint64_t>(facet_nodes.size());
        desc.facet_global_ordinals = facet_ordinals.data();
        desc.facet_global_ordinals_len = static_cast<uint64_t>(facet_ordinals.size());
        desc.facet_markers = facet_markers.data();
        desc.facet_markers_len = static_cast<uint64_t>(facet_markers.size());
        desc.periodic_node_pairs =
            periodic_node_pairs.empty() ? nullptr : periodic_node_pairs.data();
        desc.periodic_node_pairs_len =
            static_cast<uint64_t>(periodic_node_pairs.size());
        desc.periodic_boundary_pair_markers =
            periodic_boundary_pair_markers.empty()
                ? nullptr
                : periodic_boundary_pair_markers.data();
        desc.periodic_boundary_pair_markers_len =
            static_cast<uint64_t>(periodic_boundary_pair_markers.size());
        return desc;
    }
};

inline OwnedTetMesh make_kuhn_cube_mesh(
    uint32_t nx,
    uint32_t ny,
    uint32_t nz,
    double lx,
    double ly,
    double lz,
    uint32_t exterior_marker = 99u)
{
    OwnedTetMesh mesh;
    const auto vid = [nx, ny](uint32_t ix, uint32_t iy, uint32_t iz) -> uint32_t {
        return (iz * (ny + 1u) + iy) * (nx + 1u) + ix;
    };
    const double dx = lx / static_cast<double>(nx);
    const double dy = ly / static_cast<double>(ny);
    const double dz = lz / static_cast<double>(nz);
    for (uint32_t iz = 0; iz <= nz; ++iz) {
        for (uint32_t iy = 0; iy <= ny; ++iy) {
            for (uint32_t ix = 0; ix <= nx; ++ix) {
                mesh.nodes_xyz.push_back(static_cast<double>(ix) * dx);
                mesh.nodes_xyz.push_back(static_cast<double>(iy) * dy);
                mesh.nodes_xyz.push_back(static_cast<double>(iz) * dz);
            }
        }
    }

    mesh.cell_offsets.push_back(0u);
    mesh.facet_offsets.push_back(0u);
    auto push_tet = [&mesh](uint32_t a, uint32_t b, uint32_t c, uint32_t d) {
        const uint64_t ordinal = static_cast<uint64_t>(mesh.cell_types.size());
        mesh.cell_types.push_back(FULLMAG_FEM_CELL_TET4);
        mesh.cell_nodes.push_back(a);
        mesh.cell_nodes.push_back(b);
        mesh.cell_nodes.push_back(c);
        mesh.cell_nodes.push_back(d);
        mesh.cell_offsets.push_back(static_cast<uint32_t>(mesh.cell_nodes.size()));
        mesh.cell_ordinals.push_back(ordinal);
        mesh.cell_markers.push_back(1u);
    };
    auto push_facet = [&mesh](uint32_t a, uint32_t b, uint32_t c, uint32_t marker) {
        const uint64_t ordinal = static_cast<uint64_t>(mesh.facet_types.size());
        mesh.facet_types.push_back(FULLMAG_FEM_FACET_TRI3);
        mesh.facet_roles.push_back(FULLMAG_FEM_FACET_ROLE_EXTERIOR);
        mesh.facet_nodes.push_back(a);
        mesh.facet_nodes.push_back(b);
        mesh.facet_nodes.push_back(c);
        mesh.facet_offsets.push_back(static_cast<uint32_t>(mesh.facet_nodes.size()));
        mesh.facet_ordinals.push_back(ordinal);
        mesh.facet_markers.push_back(marker);
    };

    for (uint32_t iz = 0; iz < nz; ++iz) {
        for (uint32_t iy = 0; iy < ny; ++iy) {
            for (uint32_t ix = 0; ix < nx; ++ix) {
                const uint32_t p000 = vid(ix, iy, iz);
                const uint32_t p100 = vid(ix + 1u, iy, iz);
                const uint32_t p010 = vid(ix, iy + 1u, iz);
                const uint32_t p110 = vid(ix + 1u, iy + 1u, iz);
                const uint32_t p001 = vid(ix, iy, iz + 1u);
                const uint32_t p101 = vid(ix + 1u, iy, iz + 1u);
                const uint32_t p011 = vid(ix, iy + 1u, iz + 1u);
                const uint32_t p111 = vid(ix + 1u, iy + 1u, iz + 1u);
                push_tet(p000, p100, p110, p111);
                push_tet(p000, p110, p010, p111);
                push_tet(p000, p010, p011, p111);
                push_tet(p000, p011, p001, p111);
                push_tet(p000, p001, p101, p111);
                push_tet(p000, p101, p100, p111);

                if (iz == 0u) {
                    push_facet(p000, p110, p100, exterior_marker);
                    push_facet(p000, p010, p110, exterior_marker);
                }
                if (iz + 1u == nz) {
                    push_facet(p001, p101, p111, exterior_marker);
                    push_facet(p001, p111, p011, exterior_marker);
                }
                if (iy == 0u) {
                    push_facet(p000, p100, p101, exterior_marker);
                    push_facet(p000, p101, p001, exterior_marker);
                }
                if (iy + 1u == ny) {
                    push_facet(p010, p111, p110, exterior_marker);
                    push_facet(p010, p011, p111, exterior_marker);
                }
                if (ix == 0u) {
                    push_facet(p000, p001, p011, exterior_marker);
                    push_facet(p000, p011, p010, exterior_marker);
                }
                if (ix + 1u == nx) {
                    push_facet(p100, p110, p111, exterior_marker);
                    push_facet(p100, p111, p101, exterior_marker);
                }
            }
        }
    }
    return mesh;
}


} // namespace llg_test
