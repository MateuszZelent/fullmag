/*
 * FEM CPU bidirectional mechanics runtime controller and production-operator
 * verification probes implementation.
 */

#include "cpu/mfem/mechanics/mechanics_runtime.hpp"

#include "context.hpp"
#include "cpu/mfem/runtime/mfem_device.hpp"

#include <algorithm>
#include <cmath>
#include <cstddef>
#include <iomanip>
#include <limits>
#include <memory>
#include <set>
#include <sstream>
#include <string>
#include <vector>

namespace fullmag::fem {

namespace {

#if FULLMAG_HAS_MFEM_STACK

constexpr double kPi = 3.14159265358979323846;
constexpr double kMu0 = 4.0 * kPi * 1e-7;
constexpr double kBoltzmann = 1.380649e-23;

void aos_to_soa(const std::vector<double> &aos, std::vector<double> &soa) {
    const size_t n = aos.size() / 3u;
    soa.resize(3u * n);
    for (size_t i = 0; i < n; ++i) {
        soa[0u * n + i] = aos[3u * i + 0u];
        soa[1u * n + i] = aos[3u * i + 1u];
        soa[2u * n + i] = aos[3u * i + 2u];
    }
}

void soa_to_aos(const std::vector<double> &soa, std::vector<double> &aos) {
    const size_t n = soa.size() / 3u;
    aos.resize(3u * n);
    for (size_t i = 0; i < n; ++i) {
        aos[3u * i + 0u] = soa[0u * n + i];
        aos[3u * i + 1u] = soa[1u * n + i];
        aos[3u * i + 2u] = soa[2u * n + i];
    }
}

const std::vector<double> &parent_volumes_for_ctx(const Context &ctx) {
    return !ctx.integration_weights.mfem_lumped_mass.empty()
        ? ctx.integration_weights.mfem_lumped_mass
        : ctx.mesh.node_volumes;
}

// Helper: Jacobi eigenvalues of an N x N dense symmetric matrix (for probe rank=12 verification).
std::vector<double> symmetric_eigenvalues_dense(int n, std::vector<double> a) {
    for (int iter = 0; iter < 5000; ++iter) {
        double max_off = 0.0;
        int p = 0;
        int q = 1;
        for (int i = 0; i < n; ++i) {
            for (int j = i + 1; j < n; ++j) {
                const double v = std::abs(a[static_cast<size_t>(i) * n + j]);
                if (v > max_off) {
                    max_off = v;
                    p = i;
                    q = j;
                }
            }
        }
        if (max_off <= 1e-14 * std::max(1.0,
                std::abs(a[static_cast<size_t>(p) * n + p]) +
                std::abs(a[static_cast<size_t>(q) * n + q]))) {
            break;
        }
        const double app = a[static_cast<size_t>(p) * n + p];
        const double aqq = a[static_cast<size_t>(q) * n + q];
        const double apq = a[static_cast<size_t>(p) * n + q];
        const double diff = aqq - app;
        double t = 0.0;
        if (std::abs(apq) < 1e-30 * std::abs(diff)) {
            t = apq / diff;
        } else {
            const double phi = diff / (2.0 * apq);
            t = 1.0 / (std::abs(phi) + std::sqrt(phi * phi + 1.0));
            if (phi < 0.0) {
                t = -t;
            }
        }
        const double c = 1.0 / std::sqrt(1.0 + t * t);
        const double s = t * c;
        const double tau = s / (1.0 + c);
        const double h = t * apq;
        a[static_cast<size_t>(p) * n + p] -= h;
        a[static_cast<size_t>(q) * n + q] += h;
        a[static_cast<size_t>(p) * n + q] = 0.0;
        a[static_cast<size_t>(q) * n + p] = 0.0;
        for (int r = 0; r < n; ++r) {
            if (r == p || r == q) {
                continue;
            }
            const double arp = a[static_cast<size_t>(r) * n + p];
            const double arq = a[static_cast<size_t>(r) * n + q];
            const double nrp = arp - s * (arq + tau * arp);
            const double nrq = arq + s * (arp - tau * arq);
            a[static_cast<size_t>(r) * n + p] = nrp;
            a[static_cast<size_t>(p) * n + r] = nrp;
            a[static_cast<size_t>(r) * n + q] = nrq;
            a[static_cast<size_t>(q) * n + r] = nrq;
        }
    }
    std::vector<double> evals(static_cast<size_t>(n));
    for (int i = 0; i < n; ++i) {
        evals[static_cast<size_t>(i)] = a[static_cast<size_t>(i) * n + i];
    }
    std::sort(evals.begin(), evals.end());
    return evals;
}

// Helper: build a structured Tet4 box FemMeshRuntimeState with optional marker callback.
FemMeshRuntimeState build_tet4_box_state(
    int nx, int ny, int nz,
    double ox, double oy, double oz,
    double lx, double ly, double lz,
    uint32_t (*marker_fn)(double cx, double cy, double cz) = nullptr)
{
    FemMeshRuntimeState st{};
    const int px = nx + 1, py = ny + 1, pz = nz + 1;
    st.n_nodes = static_cast<uint32_t>(px * py * pz);
    st.nodes_xyz.reserve(3u * st.n_nodes);
    for (int iz = 0; iz < pz; ++iz) {
        const double z = oz + lz * static_cast<double>(iz) / nz;
        for (int iy = 0; iy < py; ++iy) {
            const double y = oy + ly * static_cast<double>(iy) / ny;
            for (int ix = 0; ix < px; ++ix) {
                const double x = ox + lx * static_cast<double>(ix) / nx;
                st.nodes_xyz.push_back(x);
                st.nodes_xyz.push_back(y);
                st.nodes_xyz.push_back(z);
            }
        }
    }
    auto nid = [&](int ix, int iy, int iz) -> uint32_t {
        return static_cast<uint32_t>(ix + px * (iy + py * iz));
    };
    auto orient = [&](uint32_t a, uint32_t b, uint32_t c, uint32_t d) -> std::array<uint32_t, 4> {
        auto pt = [&](uint32_t v) -> Vec3 {
            return {st.nodes_xyz[3u * v], st.nodes_xyz[3u * v + 1u], st.nodes_xyz[3u * v + 2u]};
        };
        const Vec3 pa = pt(a), pb = pt(b), pc = pt(c), pd = pt(d);
        const double ax = pb[0] - pa[0], ay = pb[1] - pa[1], az = pb[2] - pa[2];
        const double bx = pc[0] - pa[0], by = pc[1] - pa[1], bz = pc[2] - pa[2];
        const double cx = pd[0] - pa[0], cy = pd[1] - pa[1], cz = pd[2] - pa[2];
        const double det = ax * (by * cz - bz * cy) - ay * (bx * cz - bz * cx) + az * (bx * cy - by * cx);
        return (det > 0.0) ? std::array<uint32_t, 4>{a, b, c, d}
                           : std::array<uint32_t, 4>{a, c, b, d};
    };
    constexpr int kuhn[6][4] = {
        {0, 1, 3, 7}, {0, 1, 7, 5}, {0, 5, 7, 4},
        {0, 2, 7, 3}, {0, 2, 6, 7}, {0, 4, 7, 6},
    };
    st.cell_offsets.push_back(0u);
    uint64_t ord = 0u;
    for (int iz = 0; iz < nz; ++iz) {
        for (int iy = 0; iy < ny; ++iy) {
            for (int ix = 0; ix < nx; ++ix) {
                const uint32_t v[8] = {
                    nid(ix, iy, iz), nid(ix + 1, iy, iz),
                    nid(ix, iy + 1, iz), nid(ix + 1, iy + 1, iz),
                    nid(ix, iy, iz + 1), nid(ix + 1, iy, iz + 1),
                    nid(ix, iy + 1, iz + 1), nid(ix + 1, iy + 1, iz + 1),
                };
                const double cx = ox + lx * (ix + 0.5) / nx;
                const double cy = oy + ly * (iy + 0.5) / ny;
                const double cz = oz + lz * (iz + 0.5) / nz;
                const uint32_t marker = marker_fn ? marker_fn(cx, cy, cz) : 1u;
                for (int t = 0; t < 6; ++t) {
                    const auto tet = orient(v[kuhn[t][0]], v[kuhn[t][1]], v[kuhn[t][2]], v[kuhn[t][3]]);
                    st.cell_types.push_back(FULLMAG_FEM_CELL_TET4);
                    for (uint32_t n : tet) {
                        st.cell_nodes.push_back(n);
                    }
                    st.cell_offsets.push_back(static_cast<uint32_t>(st.cell_nodes.size()));
                    st.cell_global_ordinals.push_back(ord++);
                    st.cell_markers.push_back(marker);
                }
            }
        }
    }
    st.n_elements = static_cast<uint32_t>(st.cell_types.size());
    return st;
}

// Helper: build a structured Prism6 box FemMeshRuntimeState (2 prisms per brick, positive Jacobian).
FemMeshRuntimeState build_prism6_box_state(
    int nx, int ny, int nz,
    double ox, double oy, double oz,
    double lx, double ly, double lz,
    uint32_t marker = 1u)
{
    FemMeshRuntimeState st{};
    const int px = nx + 1, py = ny + 1, pz = nz + 1;
    st.n_nodes = static_cast<uint32_t>(px * py * pz);
    st.nodes_xyz.reserve(3u * st.n_nodes);
    for (int iz = 0; iz < pz; ++iz) {
        const double z = oz + lz * static_cast<double>(iz) / nz;
        for (int iy = 0; iy < py; ++iy) {
            const double y = oy + ly * static_cast<double>(iy) / ny;
            for (int ix = 0; ix < px; ++ix) {
                const double x = ox + lx * static_cast<double>(ix) / nx;
                st.nodes_xyz.push_back(x);
                st.nodes_xyz.push_back(y);
                st.nodes_xyz.push_back(z);
            }
        }
    }
    auto nid = [&](int ix, int iy, int iz) -> uint32_t {
        return static_cast<uint32_t>(ix + px * (iy + py * iz));
    };
    st.cell_offsets.push_back(0u);
    uint64_t ord = 0u;
    for (int iz = 0; iz < nz; ++iz) {
        for (int iy = 0; iy < ny; ++iy) {
            for (int ix = 0; ix < nx; ++ix) {
                const uint32_t v000 = nid(ix, iy, iz);
                const uint32_t v100 = nid(ix + 1, iy, iz);
                const uint32_t v110 = nid(ix + 1, iy + 1, iz);
                const uint32_t v010 = nid(ix, iy + 1, iz);
                const uint32_t v001 = nid(ix, iy, iz + 1);
                const uint32_t v101 = nid(ix + 1, iy, iz + 1);
                const uint32_t v111 = nid(ix + 1, iy + 1, iz + 1);
                const uint32_t v011 = nid(ix, iy + 1, iz + 1);
                const uint32_t p1[6] = {v000, v100, v110, v001, v101, v111};
                const uint32_t p2[6] = {v000, v110, v010, v001, v111, v011};
                for (const uint32_t *pr : {p1, p2}) {
                    st.cell_types.push_back(FULLMAG_FEM_CELL_PRISM6);
                    for (int k = 0; k < 6; ++k) {
                        st.cell_nodes.push_back(pr[k]);
                    }
                    st.cell_offsets.push_back(static_cast<uint32_t>(st.cell_nodes.size()));
                    st.cell_global_ordinals.push_back(ord++);
                    st.cell_markers.push_back(marker);
                }
            }
        }
    }
    st.n_elements = static_cast<uint32_t>(st.cell_types.size());
    return st;
}

// Helper: build a structured Hex8 box FemMeshRuntimeState.
FemMeshRuntimeState build_hex8_box_state(
    int nx, int ny, int nz,
    double ox, double oy, double oz,
    double lx, double ly, double lz,
    uint32_t marker = 1u)
{
    FemMeshRuntimeState st{};
    const int px = nx + 1, py = ny + 1, pz = nz + 1;
    st.n_nodes = static_cast<uint32_t>(px * py * pz);
    st.nodes_xyz.reserve(3u * st.n_nodes);
    for (int iz = 0; iz < pz; ++iz) {
        const double z = oz + lz * static_cast<double>(iz) / nz;
        for (int iy = 0; iy < py; ++iy) {
            const double y = oy + ly * static_cast<double>(iy) / ny;
            for (int ix = 0; ix < px; ++ix) {
                const double x = ox + lx * static_cast<double>(ix) / nx;
                st.nodes_xyz.push_back(x);
                st.nodes_xyz.push_back(y);
                st.nodes_xyz.push_back(z);
            }
        }
    }
    auto nid = [&](int ix, int iy, int iz) -> uint32_t {
        return static_cast<uint32_t>(ix + px * (iy + py * iz));
    };
    st.cell_offsets.push_back(0u);
    uint64_t ord = 0u;
    for (int iz = 0; iz < nz; ++iz) {
        for (int iy = 0; iy < ny; ++iy) {
            for (int ix = 0; ix < nx; ++ix) {
                const uint32_t h[8] = {
                    nid(ix, iy, iz), nid(ix + 1, iy, iz),
                    nid(ix + 1, iy + 1, iz), nid(ix, iy + 1, iz),
                    nid(ix, iy, iz + 1), nid(ix + 1, iy, iz + 1),
                    nid(ix + 1, iy + 1, iz + 1), nid(ix, iy + 1, iz + 1),
                };
                st.cell_types.push_back(FULLMAG_FEM_CELL_HEX8);
                for (int k = 0; k < 8; ++k) {
                    st.cell_nodes.push_back(h[k]);
                }
                st.cell_offsets.push_back(static_cast<uint32_t>(st.cell_nodes.size()));
                st.cell_global_ordinals.push_back(ord++);
                st.cell_markers.push_back(marker);
            }
        }
    }
    st.n_elements = static_cast<uint32_t>(st.cell_types.size());
    return st;
}

// Helper: merge two disjoint FemMeshRuntimeStates into one multi-component mesh.
FemMeshRuntimeState merge_disjoint_states(const FemMeshRuntimeState &a, const FemMeshRuntimeState &b) {
    FemMeshRuntimeState out = a;
    const uint32_t node_off = a.n_nodes;
    out.nodes_xyz.insert(out.nodes_xyz.end(), b.nodes_xyz.begin(), b.nodes_xyz.end());
    out.n_nodes = a.n_nodes + b.n_nodes;
    uint64_t ord = out.cell_global_ordinals.size();
    for (uint32_t e = 0; e < b.n_elements; ++e) {
        out.cell_types.push_back(b.cell_types[e]);
        const uint32_t s = b.cell_offsets[e];
        const uint32_t en = b.cell_offsets[e + 1u];
        for (uint32_t c = s; c < en; ++c) {
            out.cell_nodes.push_back(b.cell_nodes[c] + node_off);
        }
        out.cell_offsets.push_back(static_cast<uint32_t>(out.cell_nodes.size()));
        out.cell_global_ordinals.push_back(ord++);
        out.cell_markers.push_back(b.cell_markers[e]);
    }
    out.n_elements = static_cast<uint32_t>(out.cell_types.size());
    return out;
}

std::string json_escape(const std::string &s) {
    std::string out;
    out.reserve(s.size() + 8u);
    for (char ch : s) {
        if (ch == '"' || ch == '\\') {
            out.push_back('\\');
            out.push_back(ch);
        } else if (ch == '\n') {
            out += "\\n";
        } else {
            out.push_back(ch);
        }
    }
    return out;
}

// ---------------------------------------------------------------------------
// Production Probe 1: Airbox SubMesh (CoFeB/SiO2 + Pyramid5 + Tet4) & Audit #2 §2
// ---------------------------------------------------------------------------
bool probe_submesh_airbox_and_nonconforming(std::string &out_json, std::string &error) {
    // Build conforming CoFeB (marker=1, Prism6, z in [1,2]) + SiO2 (marker=2, Prism6, z in [0,1])
    // surrounded by air: Pyramid5 transition cells on the 4 quad side walls + Tet4 caps on top/bottom (marker=0)!
    FemMeshRuntimeState st{};
    // 12 solid vertices (4 per z-layer at z=0, 1, 2) + 6 air apex vertices (at x=-1, x=2, y=-1, y=2, z=-1, z=3).
    const double coords[18][3] = {
        {0, 0, 0}, {1, 0, 0}, {1, 1, 0}, {0, 1, 0}, // 0..3: z=0
        {0, 0, 1}, {1, 0, 1}, {1, 1, 1}, {0, 1, 1}, // 4..7: z=1 (CoFeB/SiO2 interface)
        {0, 0, 2}, {1, 0, 2}, {1, 1, 2}, {0, 1, 2}, // 8..11: z=2
        {0.5, -1.0, 0.5}, {0.5, -1.0, 1.5},         // 12, 13: air y- apices
        {2.0, 0.5, 0.5},  {2.0, 0.5, 1.5},          // 14, 15: air x+ apices
        {0.5, 0.5, -1.0}, {0.5, 0.5, 3.0},          // 16, 17: air z-, z+ apices
    };
    st.n_nodes = 18u;
    for (int i = 0; i < 18; ++i) {
        st.nodes_xyz.push_back(coords[i][0]);
        st.nodes_xyz.push_back(coords[i][1]);
        st.nodes_xyz.push_back(coords[i][2]);
    }
    st.cell_offsets.push_back(0u);
    uint64_t ord = 0u;
    auto add_cell = [&](uint32_t type, std::initializer_list<uint32_t> nodes, uint32_t marker) {
        st.cell_types.push_back(type);
        for (uint32_t n : nodes) st.cell_nodes.push_back(n);
        st.cell_offsets.push_back(static_cast<uint32_t>(st.cell_nodes.size()));
        st.cell_global_ordinals.push_back(ord++);
        st.cell_markers.push_back(marker);
    };
    // SiO2 (marker=2, 2 Prism6)
    add_cell(FULLMAG_FEM_CELL_PRISM6, {0, 1, 2, 4, 5, 6}, 2u);
    add_cell(FULLMAG_FEM_CELL_PRISM6, {0, 2, 3, 4, 6, 7}, 2u);
    // CoFeB (marker=1, 2 Prism6)
    add_cell(FULLMAG_FEM_CELL_PRISM6, {4, 5, 6, 8, 9, 10}, 1u);
    add_cell(FULLMAG_FEM_CELL_PRISM6, {4, 6, 7, 8, 10, 11}, 1u);
    // Airbox Pyramid5 transition elements on quad faces (marker=0)
    add_cell(FULLMAG_FEM_CELL_PYRAMID5, {0, 1, 5, 4, 12}, 0u);
    add_cell(FULLMAG_FEM_CELL_PYRAMID5, {4, 5, 9, 8, 13}, 0u);
    add_cell(FULLMAG_FEM_CELL_PYRAMID5, {1, 2, 6, 5, 14}, 0u);
    add_cell(FULLMAG_FEM_CELL_PYRAMID5, {5, 6, 10, 9, 15}, 0u);
    // Airbox Tet4 elements on top & bottom triangular faces (marker=0)
    add_cell(FULLMAG_FEM_CELL_TET4, {0, 2, 1, 16}, 0u);
    add_cell(FULLMAG_FEM_CELL_TET4, {0, 3, 2, 16}, 0u);
    add_cell(FULLMAG_FEM_CELL_TET4, {8, 9, 10, 17}, 0u);
    add_cell(FULLMAG_FEM_CELL_TET4, {8, 10, 11, 17}, 0u);
    st.n_elements = static_cast<uint32_t>(st.cell_types.size());

    // Record MATERIAL_INTERFACE facets on dOmega_mech cap dOmega_air with distinct custom markers (101, 102, 103).
    st.facet_offsets.push_back(0u);
    uint64_t ford = 0u;
    auto add_facet = [&](uint32_t type, std::initializer_list<uint32_t> nodes, uint32_t role, uint32_t marker) {
        st.facet_types.push_back(type);
        st.facet_roles.push_back(role);
        for (uint32_t n : nodes) st.facet_nodes.push_back(n);
        st.facet_offsets.push_back(static_cast<uint32_t>(st.facet_nodes.size()));
        st.facet_global_ordinals.push_back(ford++);
        st.facet_markers.push_back(marker);
    };
    add_facet(FULLMAG_FEM_FACET_QUAD4, {0, 1, 5, 4}, FULLMAG_FEM_FACET_ROLE_MATERIAL_INTERFACE, 101u);
    add_facet(FULLMAG_FEM_FACET_QUAD4, {4, 5, 9, 8}, FULLMAG_FEM_FACET_ROLE_MATERIAL_INTERFACE, 102u);
    add_facet(FULLMAG_FEM_FACET_QUAD4, {1, 2, 6, 5}, FULLMAG_FEM_FACET_ROLE_MATERIAL_INTERFACE, 101u);
    add_facet(FULLMAG_FEM_FACET_QUAD4, {5, 6, 10, 9}, FULLMAG_FEM_FACET_ROLE_MATERIAL_INTERFACE, 102u);
    add_facet(FULLMAG_FEM_FACET_TRI3, {0, 2, 1}, FULLMAG_FEM_FACET_ROLE_MATERIAL_INTERFACE, 103u);
    add_facet(FULLMAG_FEM_FACET_TRI3, {0, 3, 2}, FULLMAG_FEM_FACET_ROLE_MATERIAL_INTERFACE, 103u);
    add_facet(FULLMAG_FEM_FACET_TRI3, {8, 9, 10}, FULLMAG_FEM_FACET_ROLE_MATERIAL_INTERFACE, 104u);
    add_facet(FULLMAG_FEM_FACET_TRI3, {8, 10, 11}, FULLMAG_FEM_FACET_ROLE_MATERIAL_INTERFACE, 104u);
    st.n_boundary_faces = static_cast<uint32_t>(st.facet_types.size());

    MechanicalSubMeshSpace space;
    if (!space.build_from_parent(st, {1u, 2u}, {1u}, 1, error)) {
        return false;
    }

    // Verify exact bijections.
    bool mech_v2p_ok = (space.n_mech_vertices == 12u);
    for (uint32_t mv = 0; mv < space.n_mech_vertices; ++mv) {
        const uint32_t pv = space.mech_vertex_to_parent[mv];
        if (pv >= 12u || space.parent_vertex_to_mech[pv] != static_cast<int32_t>(mv)) {
            mech_v2p_ok = false;
        }
    }
    bool fm_v2m_ok = true;
    for (uint32_t pv = 0; pv < 18u; ++pv) {
        const bool expect_fm = (pv >= 4u && pv <= 11u);
        if (expect_fm && space.fm_vertex_to_mech[pv] < 0) fm_v2m_ok = false;
        if (!expect_fm && space.fm_vertex_to_mech[pv] >= 0) fm_v2m_ok = false;
    }

    // Audit #2 §2 non-conforming touching-interface check:
    // Body A = 1 Hex8 in [0,1]^3 (right face at x=1 is 1 Quad4);
    // Body B = 2 Prism6 in [1,2]x[0,1]^2 (left face at x=1 is 2 coplanar Tri3 covering the same area, unshared vertices!).
    FemMeshRuntimeState body_a = build_hex8_box_state(1, 1, 1, 0.0, 0.0, 0.0, 1.0, 1.0, 1.0, 1u);
    FemMeshRuntimeState body_b = build_prism6_box_state(1, 1, 1, 1.0, 0.0, 0.0, 1.0, 1.0, 1.0, 2u);
    FemMeshRuntimeState nonconf = merge_disjoint_states(body_a, body_b);
    MechanicalSubMeshSpace bad_space;
    std::string nc_err;
    const bool nc_accepted = bad_space.build_from_parent(nonconf, {1u, 2u}, {1u}, 1, nc_err);

    std::ostringstream oss;
    oss << std::setprecision(16)
        << "{"
        << "\"ok\":true,"
        << "\"mech_element_count\":" << space.n_mech_elements << ","
        << "\"mech_vertex_count\":" << space.n_mech_vertices << ","
        << "\"mech_pyramid5_count\":" << space.mech_pyramid5_count << ","
        << "\"mech_air_only_vertex_count\":" << space.mech_air_only_vertex_count << ","
        << "\"reconstructed_interface_face_count\":" << space.reconstructed_interface_face_count << ","
        << "\"facekey_attribute_mismatch_count\":" << space.facekey_attribute_mismatch_count << ","
        << "\"mech_vertex_to_parent_bijection_ok\":" << (mech_v2p_ok ? "true" : "false") << ","
        << "\"fm_vertex_to_mech_bijection_ok\":" << (fm_v2m_ok ? "true" : "false") << ","
        << "\"nonconforming_interface_rejected\":" << (!nc_accepted ? "true" : "false") << ","
        << "\"nonconforming_error\":\"" << json_escape(nc_err) << "\""
        << "}";
    out_json = oss.str();
    return true;
}

// ---------------------------------------------------------------------------
// Production Probe 2: 3D Rotated-Crystal Patch Test, Multi-Component RBMs,
//                     Easy-Axis 6->4 Stiffening, Collinear Equilibrium & Tet10 B-bar
// ---------------------------------------------------------------------------
bool probe_patch_test_rbms_and_tet10_bbar(std::string &out_json, std::string &error) {
    // 2a. 3D Patch test with arbitrary rotated crystal R in SO(3) (Euler Z-Y-X: 35, 25, 15 deg).
    const double a1 = 0.6108652381980153;
    const double a2 = 0.4363323129985824;
    const double a3 = 0.2617993877991494;
    const double c1 = std::cos(a1), s1 = std::sin(a1);
    const double c2 = std::cos(a2), s2 = std::sin(a2);
    const double c3 = std::cos(a3), s3 = std::sin(a3);
    const Mat3 r_rot{{
        {c1 * c2, c1 * s2 * s3 - s1 * c3, c1 * s2 * c3 + s1 * s3},
        {s1 * c2, s1 * s2 * s3 + c1 * c3, s1 * s2 * c3 - c1 * s3},
        {-s2,     c2 * s3,                c2 * c3},
    }};
    const Mat6 m_sig = compute_bond_m_sigma(r_rot);
    const Mat6 c_cryst = make_cubic_voigt(269.0e9, 107.7e9, 76.4e9);
    const Mat6 c_lab = rotate_voigt_tensor_to_lab(c_cryst, m_sig);

    ElasticRegionMaterial mat{};
    mat.element_marker = 1u;
    mat.is_ferromagnet = true;
    mat.include_lattice_rotation = false;
    mat.density_kg_m3 = 5170.0;
    mat.c_lab = c_lab;
    mat.crystal_rotation = r_rot;
    mat.bond_m_sigma = m_sig;
    compute_effective_isotropic_params(
        mat.c_lab, mat.density_kg_m3,
        mat.lambda_eff_pa, mat.mu_eff_pa, mat.nu_eff, mat.c_l_m_s, mat.c_t_m_s);
    mat.mel_kind = MagnetostrictionKind::Cubic;
    mat.b1_j_m3 = 3.48e5;
    mat.b2_j_m3 = 6.96e5;
    mat.ms_a_m = 1.4e5;

    const double L = 20e-9;
    FemMeshRuntimeState cube = build_tet4_box_state(2, 2, 2, 0.0, 0.0, 0.0, L, L, L);
    MechanicalSubMeshSpace space;
    if (!space.build_from_parent(cube, {1u}, {1u}, 1, error)) return false;

    MechanicalConstraintSet free_bcs{};
    FemElasticOperators ops;
    if (!ops.initialize(space, {mat}, free_bcs, false, false, error)) return false;
    if (!ops.assemble_base_matrices(error)) return false;

    FemMechanicalSolverPolicy policy{};
    policy.resolved_kind = FemMechanicalCpuSolverKind::SparseDirectCpuFallback;
    QuasistaticMechanicsSolver qs;
    if (!qs.initialize(space, ops, free_bcs, policy, error)) return false;

    // Uniform arbitrary unit magnetization m0.
    const Vec3 m0{0.3, -0.5, std::sqrt(1.0 - 0.09 - 0.25)};
    std::vector<double> m_soa(3u * cube.n_nodes);
    for (uint32_t i = 0; i < cube.n_nodes; ++i) {
        m_soa[0u * cube.n_nodes + i] = m0[0];
        m_soa[1u * cube.n_nodes + i] = m0[1];
        m_soa[2u * cube.n_nodes + i] = m0[2];
    }

    mfem::Vector u_sol, f_tot;
    QuasistaticSolveDiagnostics diag{};
    if (!qs.solve_equilibrium(m_soa.data(), cube.n_nodes, nullptr, u_sol, f_tot, diag, error)) {
        return false;
    }

    // Compare recovered FEM strain at every node against exact stress-free eigenstrain.
    Vec6 eps_exact_v{};
    if (!compute_stress_free_eigenstrain_lab(mat, m0, eps_exact_v)) {
        error = "failed to compute exact eigenstrain";
        return false;
    }
    const Vec6 eps_exact_ten{
        eps_exact_v[0], eps_exact_v[1], eps_exact_v[2],
        0.5 * eps_exact_v[3], 0.5 * eps_exact_v[4], 0.5 * eps_exact_v[5],
    };
    mfem::Vector v_zero(ops.n_vdofs());
    v_zero = 0.0;
    MechanicalFieldSnapshotBuffers fields{};
    if (!ops.reconstruct_mechanical_fields(
            m_soa.data(), cube.n_nodes, u_sol, v_zero, false, fields, error)) {
        return false;
    }
    double max_eps_err = 0.0;
    for (uint32_t i = 0; i < fields.n_mech_vertices; ++i) {
        for (int r = 0; r < 6; ++r) {
            max_eps_err = std::max(
                max_eps_err,
                std::abs(fields.eps_ten_6[6u * i + static_cast<size_t>(r)] - eps_exact_ten[static_cast<size_t>(r)]));
        }
    }
    const double vol = L * L * L;
    double e_scale_mel = 0.0;
    for (int i = 0; i < 6; ++i) {
        for (int j = 0; j < 6; ++j) {
            e_scale_mel += 0.5 * vol * eps_exact_v[static_cast<size_t>(i)] * mat.c_lab[i][j] * eps_exact_v[static_cast<size_t>(j)];
        }
    }
    // Cancellation-free excess strain energy:
    //   Delta E_excess = (1/2) * (V/N) * sum_i (eps_h(i) - eps_mag)^T C (eps_h(i) - eps_mag)
    // Mathematically identical to E_el + E_mel + E_scale without FP64 (+E - E) cancellation!
    double excess_e_quad = 0.0;
    for (uint32_t i = 0; i < fields.n_mech_vertices; ++i) {
        Vec6 de{};
        de[0] = fields.eps_ten_6[6u * i + 0u] - eps_exact_v[0];
        de[1] = fields.eps_ten_6[6u * i + 1u] - eps_exact_v[1];
        de[2] = fields.eps_ten_6[6u * i + 2u] - eps_exact_v[2];
        de[3] = 2.0 * fields.eps_ten_6[6u * i + 3u] - eps_exact_v[3];
        de[4] = 2.0 * fields.eps_ten_6[6u * i + 4u] - eps_exact_v[4];
        de[5] = 2.0 * fields.eps_ten_6[6u * i + 5u] - eps_exact_v[5];
        double q_i = 0.0;
        for (int a = 0; a < 6; ++a) {
            for (int b = 0; b < 6; ++b) {
                q_i += 0.5 * de[static_cast<size_t>(a)] * mat.c_lab[a][b] * de[static_cast<size_t>(b)];
            }
        }
        excess_e_quad += q_i * (vol / static_cast<double>(cube.n_nodes));
    }
    const double raw_energy_closure =
        std::abs(fields.e_el_j + fields.e_mel_j + e_scale_mel) / std::max(e_scale_mel, 1e-30);
    if (raw_energy_closure > 1e-12) {
        error = "3D patch test raw energy closure failed: " + std::to_string(raw_energy_closure);
        return false;
    }
    const double excess_ratio = excess_e_quad / std::max(e_scale_mel, 1e-30);

    // 2b. Two disconnected bodies: 12 RBMs both free, 6 RBMs clamped + free.
    FemMeshRuntimeState b1 = build_tet4_box_state(1, 1, 1, 0.0, 0.0, 0.0, 10e-9, 10e-9, 10e-9);
    FemMeshRuntimeState b2 = build_tet4_box_state(1, 1, 1, 30e-9, 0.0, 0.0, 10e-9, 10e-9, 10e-9);
    for (auto &mk : b2.cell_markers) mk = 2u;
    FemMeshRuntimeState two_bodies = merge_disjoint_states(b1, b2);
    ElasticRegionMaterial mat2 = mat;
    mat2.element_marker = 2u;
    mat2.is_ferromagnet = false;

    MechanicalSubMeshSpace space2;
    if (!space2.build_from_parent(two_bodies, {1u, 2u}, {1u}, 1, error)) return false;
    FemElasticOperators ops2;
    if (!ops2.initialize(space2, {mat, mat2}, free_bcs, false, false, error)) return false;
    if (!ops2.assemble_base_matrices(error)) return false;
    if (!space2.compute_component_rbms_and_pins(ops2.u_fespace(), ops2.mass_matrix(), nullptr, free_bcs, error)) {
        return false;
    }
    int rbm_two_free = 0;
    for (const auto &c : space2.components) rbm_two_free += static_cast<int>(c.rbm_basis_m_orthonormal.size());

    // Clamp region 1 on x- (region_marker=1 in upper 16 bits, face x- => bit 0).
    fullmag_fem_mech_bc_desc_v1 clamp_r1{};
    clamp_r1.facet_marker = (1u << 16u) | (1u << 0u);
    clamp_r1.bc_kind = kFemMechBcDirichletClamped;
    MechanicalConstraintSet clamped_free_cs{};
    if (!space2.resolve_boundary_conditions(ops2.u_fespace(), {clamp_r1}, clamped_free_cs, error)) return false;
    if (!space2.compute_component_rbms_and_pins(ops2.u_fespace(), ops2.mass_matrix(), nullptr, clamped_free_cs, error)) {
        return false;
    }
    int rbm_clamped_free = 0;
    for (const auto &c : space2.components) rbm_clamped_free += static_cast<int>(c.rbm_basis_m_orthonormal.size());

    // 2c. RollerSymmetry on z- (bit 4) => exact 3 RBMs (Tx, Ty, Rz).
    fullmag_fem_mech_bc_desc_v1 roller_zm{};
    roller_zm.facet_marker = (1u << 4u);
    roller_zm.bc_kind = kFemMechBcSlipNormal;
    roller_zm.value_xyz[2] = -1.0;
    MechanicalConstraintSet roller_cs{};
    if (!space.resolve_boundary_conditions(ops.u_fespace(), {roller_zm}, roller_cs, error)) return false;
    if (!space.compute_component_rbms_and_pins(ops.u_fespace(), ops.mass_matrix(), nullptr, roller_cs, error)) return false;
    const int rbm_roller = static_cast<int>(space.components[0].rbm_basis_m_orthonormal.size());

    // 2d. Easy-axis stiffening 6 -> 4 under K_rot_2 > 0, collinear accepted, unbalanced torque rejected!
    ElasticRegionMaterial mat_rot = mat;
    mat_rot.include_lattice_rotation = true;
    mat_rot.ku1_j_m3 = 5.0e5;
    mat_rot.easy_axis_lab = {0.0, 0.0, 1.0};
    FemElasticOperators ops_rot;
    if (!ops_rot.initialize(space, {mat_rot}, free_bcs, false, false, error)) return false;
    if (!ops_rot.assemble_base_matrices(error)) return false;

    std::vector<double> m_z_soa(3u * cube.n_nodes, 0.0);
    for (uint32_t i = 0; i < cube.n_nodes; ++i) m_z_soa[2u * cube.n_nodes + i] = 1.0;
    QuasistaticMechanicsSolver qs_rot;
    if (!qs_rot.initialize(space, ops_rot, free_bcs, policy, error)) return false;
    mfem::Vector u_col, f_col;
    QuasistaticSolveDiagnostics diag_col{};
    const bool collinear_ok = qs_rot.solve_equilibrium(
        m_z_soa.data(), cube.n_nodes, nullptr, u_col, f_col, diag_col, error);
    const int rbm_easy_krot = diag_col.total_rbm_nullspace_dim;

    // Misaligned m = (1/sqrt(2), 0, 1/sqrt(2)) creates nonzero magnetic torque on free body -> MUST fail closed!
    std::vector<double> m_tilt_soa(3u * cube.n_nodes, 0.0);
    const double inv_s2 = 1.0 / std::sqrt(2.0);
    for (uint32_t i = 0; i < cube.n_nodes; ++i) {
        m_tilt_soa[0u * cube.n_nodes + i] = inv_s2;
        m_tilt_soa[2u * cube.n_nodes + i] = inv_s2;
    }
    mfem::Vector u_bad, f_bad;
    QuasistaticSolveDiagnostics diag_bad{};
    std::string bad_err;
    const bool unbalanced_accepted = qs_rot.solve_equilibrium(
        m_tilt_soa.data(), cube.n_nodes, nullptr, u_bad, f_bad, diag_bad, bad_err);

    // 2e. Tet10 B-bar (P2/P0) at nu = 0.495 and nu = 0.498 SPD & locking-free,
    //     and fail-closed guards for Tet4 (nu=0.48) and Tet10 (nu=0.499).
    auto check_tet10_bbar = [&](double nu, bool &is_spd, double &lock_err) -> bool {
        ElasticRegionMaterial m_inc{};
        m_inc.element_marker = 1u;
        m_inc.density_kg_m3 = 1000.0;
        m_inc.c_lab = make_isotropic_voigt(1.0e9, nu);
        m_inc.crystal_rotation = {{{1, 0, 0}, {0, 1, 0}, {0, 0, 1}}};
        m_inc.bond_m_sigma = compute_bond_m_sigma(m_inc.crystal_rotation);
        compute_effective_isotropic_params(
            m_inc.c_lab, m_inc.density_kg_m3,
            m_inc.lambda_eff_pa, m_inc.mu_eff_pa, m_inc.nu_eff, m_inc.c_l_m_s, m_inc.c_t_m_s);

        FemMeshRuntimeState box = build_tet4_box_state(2, 1, 1, 0.0, 0.0, 0.0, 2.0, 1.0, 1.0);
        MechanicalSubMeshSpace sp2;
        std::string err2;
        if (!sp2.build_from_parent(box, {1u}, {}, 2, err2)) return false;
        fullmag_fem_mech_bc_desc_v1 cl{};
        cl.facet_marker = (1u << 0u);
        cl.bc_kind = kFemMechBcDirichletClamped;
        FemElasticOperators op2;
        if (!op2.initialize(sp2, {m_inc}, {}, false, true, err2)) return false;
        MechanicalConstraintSet cs2{};
        if (!sp2.resolve_boundary_conditions(op2.u_fespace(), {cl}, cs2, err2)) return false;
        if (!op2.assemble_base_matrices(err2)) return false;

        // Solve uniaxial tension traction T_x = 1e6 Pa on x+ face.
        const int ndofs = op2.n_vdofs();
        mfem::Vector rhs(ndofs);
        rhs = 0.0;
        AcousticDriveRuntimeSpec tr_spec{};
        tr_spec.kind = kFemAcousticDriveHarmonicTraction;
        tr_spec.face_selector_mask = (1u << 1u);
        tr_spec.amplitude_pa = {1.0e6, 0.0, 0.0}; // axial tension along x
        AcousticDriveAssembler da;
        if (!da.configure(sp2, op2, {tr_spec}, err2)) return false;
        if (!da.add_drive_forces(0.0, rhs, err2)) return false;

        // Roller on x-, y-, z- (exact 1D stress state).
        std::vector<fullmag_fem_mech_bc_desc_v1> rollers(3);
        const uint32_t masks[3] = {1u << 0u, 1u << 2u, 1u << 4u};
        const double norms[3][3] = {{-1, 0, 0}, {0, -1, 0}, {0, 0, -1}};
        for (int k = 0; k < 3; ++k) {
            rollers[k].facet_marker = masks[k];
            rollers[k].bc_kind = kFemMechBcSlipNormal;
            rollers[k].value_xyz[0] = norms[k][0];
            rollers[k].value_xyz[1] = norms[k][1];
            rollers[k].value_xyz[2] = norms[k][2];
        }
        MechanicalConstraintSet rcs{};
        if (!sp2.resolve_boundary_conditions(op2.u_fespace(), rollers, rcs, err2)) return false;

        mfem::Vector u2;
        double rel_res = 0.0;
        int iters = 0;
        is_spd = solve_cpu_spd_linear_system(
            op2.stiffness_matrix(), rhs, rcs.essential_dofs, rcs.essential_values,
            policy, &op2.u_fespace(), u2, rel_res, iters, err2);
        if (!is_spd) return true;
        // Exact axial elongation u_x(x=2) = (sigma / E) * L = (1e6 / 1e9) * 2.0 = 2e-3 m.
        const double expected_ux = (1.0e6 / 1.0e9) * 2.0;
        double max_ux = 0.0;
        for (int s = 0; s < op2.n_scalar_dofs(); ++s) {
            max_ux = std::max(max_ux, u2(op2.u_fespace().DofToVDof(s, 0)));
        }
        lock_err = std::abs(max_ux - expected_ux) / expected_ux;
        return true;
    };

    bool spd_0495 = false, spd_0498 = false;
    double lock_0495 = 1.0, lock_0498 = 1.0;
    if (!check_tet10_bbar(0.495, spd_0495, lock_0495)) return false;
    if (!check_tet10_bbar(0.498, spd_0498, lock_0498)) return false;

    // Check fail-closed guards: Tet4 nu=0.48 and Tet10 nu=0.499.
    auto check_rejected = [&](int order, double nu) -> bool {
        ElasticRegionMaterial m_bad{};
        m_bad.element_marker = 1u;
        m_bad.density_kg_m3 = 1000.0;
        m_bad.c_lab = make_isotropic_voigt(1.0e9, nu);
        m_bad.crystal_rotation = {{{1, 0, 0}, {0, 1, 0}, {0, 0, 1}}};
        m_bad.bond_m_sigma = compute_bond_m_sigma(m_bad.crystal_rotation);
        compute_effective_isotropic_params(
            m_bad.c_lab, m_bad.density_kg_m3,
            m_bad.lambda_eff_pa, m_bad.mu_eff_pa, m_bad.nu_eff, m_bad.c_l_m_s, m_bad.c_t_m_s);
        FemMeshRuntimeState box = build_tet4_box_state(1, 1, 1, 0.0, 0.0, 0.0, 1.0, 1.0, 1.0);
        MechanicalSubMeshSpace sp;
        std::string err_tmp;
        if (!sp.build_from_parent(box, {1u}, {}, order, err_tmp)) return true;
        FemElasticOperators op;
        return !op.initialize(sp, {m_bad}, {}, false, true, err_tmp);
    };
    const bool tet4_048_rej = check_rejected(1, 0.48);
    const bool tet10_0499_rej = check_rejected(2, 0.499);

    std::ostringstream oss;
    oss << std::setprecision(16)
        << "{"
        << "\"ok\":true,"
        << "\"patch_eigenstrain_max_err\":" << max_eps_err << ","
        << "\"patch_excess_energy_ratio\":" << excess_ratio << ","
        << "\"patch_rbm_orthogonality\":" << diag.max_rbm_orthogonality << ","
        << "\"two_free_bodies_rbm_dim\":" << rbm_two_free << ","
        << "\"clamped_plus_free_rbm_dim\":" << rbm_clamped_free << ","
        << "\"roller_symmetry_rbm_dim\":" << rbm_roller << ","
        << "\"easy_axis_krot_rbm_dim\":" << rbm_easy_krot << ","
        << "\"collinear_equilibrium_accepted\":" << (collinear_ok ? "true" : "false") << ","
        << "\"unbalanced_torque_rejected\":" << (!unbalanced_accepted ? "true" : "false") << ","
        << "\"tet10_nu0495_spd\":" << (spd_0495 ? "true" : "false") << ","
        << "\"tet10_nu0498_spd\":" << (spd_0498 ? "true" : "false") << ","
        << "\"tet10_nu0498_locking_error\":" << lock_0498 << ","
        << "\"tet4_nu048_rejected\":" << (tet4_048_rej ? "true" : "false") << ","
        << "\"tet10_nu0499_rejected\":" << (tet10_0499_rej ? "true" : "false")
        << "}";
    out_json = oss.str();
    return true;
}

// ---------------------------------------------------------------------------
// Production Probe 3: Prism6 MITC6/ANS+EAS-1 Rank=12, Torsion=1/36,
//                     12-pt Quadrature L1^3=0.05, Exact Adjoint & Cantilever L/t=33
// ---------------------------------------------------------------------------
bool probe_prism6_mitc6_eas1_quadrature_and_cantilever(std::string &out_json, std::string &error) {
    // 3a. Single unit affine Prism6: rank == 12, torsion energy == 1/36 (06-audyt Appendix B).
    mfem::Mesh unit_prism(3, 6, 1, 0, 3);
    const double pts[6][3] = {
        {0, 0, 0}, {1, 0, 0}, {0, 1, 0},
        {0, 0, 1}, {1, 0, 1}, {0, 1, 1},
    };
    for (int i = 0; i < 6; ++i) unit_prism.AddVertex(pts[i]);
    const int wv[6] = {0, 1, 2, 3, 4, 5};
    unit_prism.AddWedge(wv, 1);
    unit_prism.FinalizeMesh(1, true);

    mfem::H1_FECollection fec1(1, 3);
    mfem::FiniteElementSpace fes1(&unit_prism, &fec1, 3, mfem::Ordering::byVDIM);
    Mat6 c_id{};
    for (int i = 0; i < 6; ++i) c_id[i][i] = 1.0;

    mfem::DenseMatrix ke;
    if (!FemElasticOperators::compute_prism6_mitc6_eas1_element_stiffness(
            *unit_prism.GetElementTransformation(0), *fes1.GetFE(0), c_id, ke)) {
        error = "compute_prism6_mitc6_eas1_element_stiffness failed on unit prism";
        return false;
    }

    std::vector<double> ke_vec(18u * 18u, 0.0);
    for (int i = 0; i < 18; ++i) {
        for (int j = 0; j < 18; ++j) {
            ke_vec[static_cast<size_t>(i) * 18u + static_cast<size_t>(j)] = ke(i, j);
        }
    }
    const std::vector<double> evals = symmetric_eigenvalues_dense(18, ke_vec);
    const double max_ev = evals.back();
    int rank = 0;
    for (double ev : evals) {
        if (ev > 1e-10 * max_ev) ++rank;
    }

    // Exact twist displacement u = [-(y - 1/3)*z, (x - 1/3)*z, 0] at the 6 prism vertices.
    double twist[18] = {};
    for (int a = 0; a < 6; ++a) {
        const double x = pts[a][0], y = pts[a][1], z = pts[a][2];
        twist[3 * a + 0] = -(y - 1.0 / 3.0) * z;
        twist[3 * a + 1] = +(x - 1.0 / 3.0) * z;
        twist[3 * a + 2] = 0.0;
    }
    double torsion_e = 0.0;
    for (int i = 0; i < 18; ++i) {
        for (int j = 0; j < 18; ++j) {
            torsion_e += 0.5 * twist[i] * ke(i, j) * twist[j];
        }
    }

    // 3b. 12-pt split quadrature IntRules.Get(PRISM, 3) integrates L1^3 = (1 - r - s)^3 to exact 1/20 = 0.05!
    const int q_ord = FemElasticOperators::magnetoelastic_quadrature_order(
        mfem::Geometry::PRISM, 1, 1, false);
    const mfem::IntegrationRule &ir12 = mfem::IntRules.Get(mfem::Geometry::PRISM, q_ord);
    double integral_l1_cubed = 0.0;
    mfem::ElementTransformation &tr0 = *unit_prism.GetElementTransformation(0);
    for (int q = 0; q < ir12.GetNPoints(); ++q) {
        const mfem::IntegrationPoint &ip = ir12.IntPoint(q);
        tr0.SetIntPoint(&ip);
        const double l1 = 1.0 - ip.x - ip.y;
        integral_l1_cubed += ip.weight * tr0.Weight() * (l1 * l1 * l1);
    }

    // 3c. Exact discrete variational adjoint check (both symmetric mel AND Melcher rotational coupling!).
    FemMeshRuntimeState pr_box = build_prism6_box_state(2, 1, 1, 0.0, 0.0, 0.0, 20e-9, 10e-9, 5e-9);
    MechanicalSubMeshSpace sp_adj;
    if (!sp_adj.build_from_parent(pr_box, {1u}, {1u}, 1, error)) return false;

    auto check_adjoint_fd = [&](bool with_rotation) -> double {
        ElasticRegionMaterial m_adj{};
        m_adj.element_marker = 1u;
        m_adj.is_ferromagnet = true;
        m_adj.include_lattice_rotation = with_rotation;
        m_adj.density_kg_m3 = 7800.0;
        m_adj.c_lab = make_cubic_voigt(2.8e11, 1.4e11, 0.7e11);
        const double th = 0.37;
        m_adj.crystal_rotation = {{{std::cos(th), -std::sin(th), 0.0},
                                   {std::sin(th), std::cos(th), 0.0},
                                   {0.0, 0.0, 1.0}}};
        m_adj.bond_m_sigma = compute_bond_m_sigma(m_adj.crystal_rotation);
        compute_effective_isotropic_params(
            m_adj.c_lab, m_adj.density_kg_m3,
            m_adj.lambda_eff_pa, m_adj.mu_eff_pa, m_adj.nu_eff, m_adj.c_l_m_s, m_adj.c_t_m_s);
        m_adj.mel_kind = with_rotation ? MagnetostrictionKind::None : MagnetostrictionKind::Cubic;
        m_adj.b1_j_m3 = -7.0e6;
        m_adj.b2_j_m3 = +5.0e6;
        m_adj.ms_a_m = 8.0e5;
        m_adj.ku1_j_m3 = with_rotation ? 3.0e5 : 0.0;
        m_adj.ku2_j_m3 = with_rotation ? 0.5e5 : 0.0;
        m_adj.kc1_j_m3 = with_rotation ? 1.2e5 : 0.0;
        m_adj.easy_axis_lab = {0.2, 0.3, std::sqrt(1.0 - 0.13)};

        FemElasticOperators op_adj;
        std::string e_tmp;
        op_adj.initialize(sp_adj, {m_adj}, {}, true, false, e_tmp);
        op_adj.assemble_base_matrices(e_tmp);

        const uint32_t nn = pr_box.n_nodes;
        std::vector<double> m_soa(3u * nn);
        for (uint32_t i = 0; i < nn; ++i) {
            const double phi = 0.31 * i + 0.2;
            const double psi = 0.23 * i + 0.4;
            m_soa[0u * nn + i] = std::sin(psi) * std::cos(phi);
            m_soa[1u * nn + i] = std::sin(psi) * std::sin(phi);
            m_soa[2u * nn + i] = std::cos(psi);
        }
        mfem::Vector u_arb(op_adj.n_vdofs());
        for (int i = 0; i < u_arb.Size(); ++i) {
            u_arb(i) = 1e-12 * std::sin(0.73 * i + 0.5);
        }
        // Compute nodal volumes via lumped mass / rho.
        std::vector<double> node_vols(nn, 0.0);
        for (uint32_t mv = 0; mv < sp_adj.n_mech_vertices; ++mv) {
            const uint32_t pv = sp_adj.mech_vertex_to_parent[mv];
            node_vols[pv] = op_adj.lumped_mass()(op_adj.u_fespace().DofToVDof(static_cast<int>(mv), 0)) / m_adj.density_kg_m3;
        }
        std::vector<double> h_ana(3u * nn, 0.0);
        double e0 = 0.0;
        op_adj.project_adjoint_h_mel(m_soa.data(), nn, node_vols, u_arb, h_ana.data(), e0, e_tmp);

        double max_rel = 0.0;
        double max_h = 0.0;
        for (double v : h_ana) max_h = std::max(max_h, std::abs(v));
        const double eps_fd = 1e-6;
        std::vector<double> h_scratch(3u * nn, 0.0);
        for (uint32_t i = 0; i < nn; ++i) {
            for (int c = 0; c < 3; ++c) {
                const size_t idx = static_cast<size_t>(c) * nn + i;
                const double orig = m_soa[idx];
                double ep = 0.0, em = 0.0;
                m_soa[idx] = orig + eps_fd;
                op_adj.project_adjoint_h_mel(m_soa.data(), nn, node_vols, u_arb, h_scratch.data(), ep, e_tmp);
                m_soa[idx] = orig - eps_fd;
                op_adj.project_adjoint_h_mel(m_soa.data(), nn, node_vols, u_arb, h_scratch.data(), em, e_tmp);
                m_soa[idx] = orig;
                const double h_fd = -((ep - em) / (2.0 * eps_fd)) / (kMu0 * m_adj.ms_a_m * node_vols[i]);
                max_rel = std::max(max_rel, std::abs(h_ana[idx] - h_fd) / std::max(max_h, 1e-30));
            }
        }
        return max_rel;
    };
    const double sym_adj_err = check_adjoint_fd(false);
    const double rot_adj_err = check_adjoint_fd(true);

    // 3d. Slender cantilever L/t = 33 (L = 33, b = 1, t = 1, E = 1e11, nu = 0.3, tip shear F_z = 1e3 N).
    const double L_beam = 33.0;
    const double b_beam = 1.0;
    const double t_beam = 1.0;
    const double E_beam = 1.0e11;
    const double nu_beam = 0.3;
    const double G_beam = E_beam / (2.0 * (1.0 + nu_beam));
    const double I_beam = b_beam * t_beam * t_beam * t_beam / 12.0;
    const double A_beam = b_beam * t_beam;
    const double F_tip = 1.0e3;
    // Timoshenko reference tip deflection: F L^3 / (3 E I) + F L / (kappa G A) with kappa = 5/6.
    const double w_ref = (F_tip * L_beam * L_beam * L_beam) / (3.0 * E_beam * I_beam) +
                         (F_tip * L_beam) / ((5.0 / 6.0) * G_beam * A_beam);

    auto run_cantilever = [&](int fe_order, int nx, bool use_mitc6, double &out_err) -> bool {
        ElasticRegionMaterial m_b{};
        m_b.element_marker = 1u;
        m_b.density_kg_m3 = 7800.0;
        m_b.c_lab = make_isotropic_voigt(E_beam, nu_beam);
        m_b.crystal_rotation = {{{1, 0, 0}, {0, 1, 0}, {0, 0, 1}}};
        m_b.bond_m_sigma = compute_bond_m_sigma(m_b.crystal_rotation);
        compute_effective_isotropic_params(
            m_b.c_lab, m_b.density_kg_m3,
            m_b.lambda_eff_pa, m_b.mu_eff_pa, m_b.nu_eff, m_b.c_l_m_s, m_b.c_t_m_s);

        FemMeshRuntimeState beam = build_prism6_box_state(nx, 1, 1, 0.0, 0.0, 0.0, L_beam, b_beam, t_beam);
        MechanicalSubMeshSpace sp;
        std::string err_b;
        if (!sp.build_from_parent(beam, {1u}, {}, fe_order, err_b)) {
            error = "cantilever build_from_parent(p=" + std::to_string(fe_order) + "): " + err_b;
            return false;
        }
        FemElasticOperators op;
        if (!op.initialize(sp, {m_b}, {}, use_mitc6, false, err_b)) {
            error = "cantilever initialize(p=" + std::to_string(fe_order) + "): " + err_b;
            return false;
        }
        fullmag_fem_mech_bc_desc_v1 clamp_x0{};
        clamp_x0.facet_marker = (1u << 0u);
        clamp_x0.bc_kind = kFemMechBcDirichletClamped;
        MechanicalConstraintSet cs{};
        if (!sp.resolve_boundary_conditions(op.u_fespace(), {clamp_x0}, cs, err_b)) {
            error = "cantilever resolve_bc(p=" + std::to_string(fe_order) + "): " + err_b;
            return false;
        }
        if (!op.assemble_base_matrices(err_b)) {
            error = "cantilever assemble(p=" + std::to_string(fe_order) + "): " + err_b;
            return false;
        }

        // Tip shear traction T_z = F_tip / A_beam on x+ face (bit 1).
        AcousticDriveRuntimeSpec tip_tr{};
        tip_tr.kind = kFemAcousticDriveHarmonicTraction;
        tip_tr.face_selector_mask = (1u << 1u);
        tip_tr.amplitude_pa = {0.0, 0.0, F_tip / A_beam};
        AcousticDriveAssembler da;
        if (!da.configure(sp, op, {tip_tr}, err_b)) {
            error = "cantilever drive configure(p=" + std::to_string(fe_order) + "): " + err_b;
            return false;
        }
        mfem::Vector f_tip_vec(op.n_vdofs());
        f_tip_vec = 0.0;
        if (!da.add_drive_forces(0.0, f_tip_vec, err_b)) {
            error = "cantilever drive force(p=" + std::to_string(fe_order) + "): " + err_b;
            return false;
        }

        FemMechanicalSolverPolicy pol{};
        pol.resolved_kind = FemMechanicalCpuSolverKind::SparseDirectCpuFallback;
        mfem::Vector u_b;
        double rel_res = 0.0;
        int iters = 0;
        if (!solve_cpu_spd_linear_system(
                op.stiffness_matrix(), f_tip_vec, cs.essential_dofs, cs.essential_values,
                pol, &op.u_fespace(), u_b, rel_res, iters, err_b)) {
            error = "cantilever solve(p=" + std::to_string(fe_order) + "): " + err_b;
            return false;
        }
        // Average z-deflection across tip face x == L_beam vertices.
        double w_sum = 0.0;
        int cnt = 0;
        for (uint32_t mv = 0; mv < sp.n_mech_vertices; ++mv) {
            const double *x = sp.submesh->GetVertex(static_cast<int>(mv));
            if (std::abs(x[0] - L_beam) < 1e-6) {
                w_sum += u_b(op.u_fespace().DofToVDof(static_cast<int>(mv), 2));
                ++cnt;
            }
        }
        const double w_tip = (cnt > 0) ? (w_sum / cnt) : 0.0;
        out_err = std::abs(w_tip - w_ref) / w_ref;
        return true;
    };

    double err_prism6 = 1.0;
    double err_p2 = 1.0;
    if (!run_cantilever(1, 20, true, err_prism6)) return false;
    if (!run_cantilever(2, 16, false, err_p2)) return false;

    std::ostringstream oss;
    oss << std::setprecision(16)
        << "{"
        << "\"ok\":true,"
        << "\"unit_prism6_rank\":" << rank << ","
        << "\"unit_prism6_torsion_energy\":" << torsion_e << ","
        << "\"quad_12pt_npoints\":" << ir12.GetNPoints() << ","
        << "\"quad_12pt_L1_cubed\":" << integral_l1_cubed << ","
        << "\"discrete_adjoint_max_rel_err\":" << sym_adj_err << ","
        << "\"rotational_adjoint_max_rel_err\":" << rot_adj_err << ","
        << "\"cantilever_prism6_rel_err\":" << err_prism6 << ","
        << "\"cantilever_p2_rel_err\":" << err_p2
        << "}";
    out_json = oss.str();
    return true;
}

// ---------------------------------------------------------------------------
// Production Probe 4: Central Difference O(dt^2), Lossless Gen-alpha <= 1e-13,
//                     Coupled RK4+Newmark O(dt^2), Consistent-Mass FDT, ADE-CFS-PML & Drives
// ---------------------------------------------------------------------------
bool probe_elastodynamics_fdt_pml_drives(std::string &out_json, std::string &error) {
    // 4a. Central Difference with -D_L V^{n+1/2}: error ratio ~ 4.0 vs exact exp(-1.0) & CFL fail-closed!
    auto run_cd_drag = [&](int n_steps, double &v_final) -> bool {
        ElasticRegionMaterial m{};
        m.element_marker = 1u;
        m.density_kg_m3 = 1000.0;
        m.eta_m_per_s = 1.0; // exact decay exp(-1 * t) for rigid translation!
        // Soft modulus so dt=1/8 is well below CFL!
        m.c_lab = make_isotropic_voigt(10.0, 0.25);
        m.crystal_rotation = {{{1, 0, 0}, {0, 1, 0}, {0, 0, 1}}};
        m.bond_m_sigma = compute_bond_m_sigma(m.crystal_rotation);
        compute_effective_isotropic_params(
            m.c_lab, m.density_kg_m3,
            m.lambda_eff_pa, m.mu_eff_pa, m.nu_eff, m.c_l_m_s, m.c_t_m_s);

        FemMeshRuntimeState box = build_hex8_box_state(1, 1, 1, 0.0, 0.0, 0.0, 1.0, 1.0, 1.0);
        MechanicalSubMeshSpace sp;
        std::string err_cd;
        if (!sp.build_from_parent(box, {1u}, {}, 1, err_cd)) return false;
        FemElasticOperators op;
        if (!op.initialize(sp, {m}, {}, false, false, err_cd)) return false;
        if (!op.assemble_base_matrices(err_cd)) return false;

        FemMechanicalSolverPolicy pol{};
        pol.resolved_kind = FemMechanicalCpuSolverKind::ExplicitLumpedMass;
        GeneralizedAlphaStepper stepper;
        if (!stepper.initialize(sp, op, {}, pol, kFemMechSchemeCentralDifference, 1.0,
                                nullptr, nullptr, nullptr, err_cd)) return false;

        mfem::Vector u0(op.n_vdofs()), v0(op.n_vdofs());
        u0 = 0.0;
        v0 = 0.0;
        for (int s = 0; s < op.n_scalar_dofs(); ++s) {
            v0(op.u_fespace().DofToVDof(s, 0)) = 1.0;
        }
        stepper.set_initial_state(u0, v0);
        if (!stepper.initialize_acceleration(0.0, nullptr, 0u, nullptr, err_cd)) return false;

        const double dt = 1.0 / static_cast<double>(n_steps);
        ElastodynamicsStepDiagnostics sd{};
        for (int k = 1; k <= n_steps; ++k) {
            if (!stepper.advance_step(k * dt, dt, nullptr, 0u, nullptr, sd, err_cd)) return false;
        }
        v_final = stepper.v()(op.u_fespace().DofToVDof(0, 0));
        return true;
    };
    double v8 = 0.0, v16 = 0.0;
    if (!run_cd_drag(8, v8) || !run_cd_drag(16, v16)) {
        error = "Central Difference drag test failed";
        return false;
    }
    const double exact_v = std::exp(-1.0);
    const double cd_ratio = std::abs(v8 - exact_v) / std::abs(v16 - exact_v);

    // Check Central Difference CFL violation fails closed.
    bool cd_cfl_rejected = false;
    {
        ElasticRegionMaterial m{};
        m.element_marker = 1u;
        m.density_kg_m3 = 7800.0;
        m.c_lab = make_isotropic_voigt(2.0e11, 0.3);
        m.crystal_rotation = {{{1, 0, 0}, {0, 1, 0}, {0, 0, 1}}};
        m.bond_m_sigma = compute_bond_m_sigma(m.crystal_rotation);
        compute_effective_isotropic_params(
            m.c_lab, m.density_kg_m3,
            m.lambda_eff_pa, m.mu_eff_pa, m.nu_eff, m.c_l_m_s, m.c_t_m_s);
        FemMeshRuntimeState box = build_hex8_box_state(2, 1, 1, 0.0, 0.0, 0.0, 20e-9, 10e-9, 10e-9);
        MechanicalSubMeshSpace sp;
        std::string err_cfl;
        sp.build_from_parent(box, {1u}, {}, 1, err_cfl);
        FemElasticOperators op;
        op.initialize(sp, {m}, {}, false, false, err_cfl);
        op.assemble_base_matrices(err_cfl);
        FemMechanicalSolverPolicy pol{};
        pol.resolved_kind = FemMechanicalCpuSolverKind::ExplicitLumpedMass;
        GeneralizedAlphaStepper stp;
        stp.initialize(sp, op, {}, pol, kFemMechSchemeCentralDifference, 1.0,
                       nullptr, nullptr, nullptr, err_cfl);
        ElastodynamicsStepDiagnostics sd{};
        cd_cfl_rejected = !stp.advance_step(2.0 * stp.dt_cfl_s(), 2.0 * stp.dt_cfl_s(), nullptr, 0u, nullptr, sd, err_cfl);
    }

    // 4b. Lossless frozen-m0 Generalized-alpha (rho_inf = 1.0, D = 0): energy drift <= 1e-13!
    double ga_drift = 1.0;
    {
        ElasticRegionMaterial m{};
        m.element_marker = 1u;
        m.density_kg_m3 = 5170.0;
        m.c_lab = make_cubic_voigt(269e9, 107.7e9, 76.4e9);
        m.crystal_rotation = {{{1, 0, 0}, {0, 1, 0}, {0, 0, 1}}};
        m.bond_m_sigma = compute_bond_m_sigma(m.crystal_rotation);
        compute_effective_isotropic_params(
            m.c_lab, m.density_kg_m3,
            m.lambda_eff_pa, m.mu_eff_pa, m.nu_eff, m.c_l_m_s, m.c_t_m_s);
        FemMeshRuntimeState box = build_tet4_box_state(2, 1, 1, 0.0, 0.0, 0.0, 20e-9, 10e-9, 10e-9);
        MechanicalSubMeshSpace sp;
        std::string err_ga;
        if (!sp.build_from_parent(box, {1u}, {}, 1, err_ga)) return false;
        FemElasticOperators op;
        if (!op.initialize(sp, {m}, {}, false, false, err_ga)) return false;
        fullmag_fem_mech_bc_desc_v1 cl{};
        cl.facet_marker = (1u << 0u);
        cl.bc_kind = kFemMechBcDirichletClamped;
        MechanicalConstraintSet cs{};
        if (!sp.resolve_boundary_conditions(op.u_fespace(), {cl}, cs, err_ga)) return false;
        if (!op.assemble_base_matrices(err_ga)) return false;

        FemMechanicalSolverPolicy pol{};
        pol.resolved_kind = FemMechanicalCpuSolverKind::SparseDirectCpuFallback;
        GeneralizedAlphaStepper stp;
        if (!stp.initialize(sp, op, cs, pol, kFemMechSchemeGeneralizedAlpha, 1.0,
                            nullptr, nullptr, nullptr, err_ga)) return false;

        mfem::Vector u0(op.n_vdofs()), v0(op.n_vdofs());
        u0 = 0.0;
        v0 = 0.0;
        for (int s = 0; s < op.n_scalar_dofs(); ++s) {
            const double *x = sp.submesh->GetVertex(s);
            u0(op.u_fespace().DofToVDof(s, 0)) = 1e-12 * (x[0] / 20e-9);
            v0(op.u_fespace().DofToVDof(s, 1)) = 0.2 * (x[0] / 20e-9);
        }
        stp.set_initial_state(u0, v0);
        if (!stp.initialize_acceleration(0.0, nullptr, 0u, nullptr, err_ga)) return false;

        const double e0 = op.compute_elastic_energy(stp.u()) + op.compute_kinetic_energy(stp.v(), false);
        double max_drift = 0.0;
        const double dt = 2.0e-13;
        ElastodynamicsStepDiagnostics sd{};
        for (int k = 1; k <= 40; ++k) {
            if (!stp.advance_step(k * dt, dt, nullptr, 0u, nullptr, sd, err_ga)) return false;
            const double ek = sd.e_el_j + sd.e_kin_el_j;
            max_drift = std::max(max_drift, std::abs(ek - e0) / std::max(e0, 1e-30));
        }
        ga_drift = max_drift;
    }

    // 4c. Nonlinearly coupled RK4 + Newmark (rho_inf=1, alpha=0, D=0) with 1-iter Defect Correction:
    //     total coupled energy (E_zeeman + E_el + E_kin + E_mel) converges at O(dt^2)!
    auto run_coupled_rk4_newmark_drift = [&](int n_steps) -> double {
        ElasticRegionMaterial m{};
        m.element_marker = 1u;
        m.is_ferromagnet = true;
        m.density_kg_m3 = 5170.0;
        m.c_lab = make_cubic_voigt(269e9, 107.7e9, 76.4e9);
        m.crystal_rotation = {{{1, 0, 0}, {0, 1, 0}, {0, 0, 1}}};
        m.bond_m_sigma = compute_bond_m_sigma(m.crystal_rotation);
        compute_effective_isotropic_params(
            m.c_lab, m.density_kg_m3,
            m.lambda_eff_pa, m.mu_eff_pa, m.nu_eff, m.c_l_m_s, m.c_t_m_s);
        m.mel_kind = MagnetostrictionKind::Cubic;
        // Amplified magnetoelastic coupling so coupled energy exchange dominates float noise!
        m.b1_j_m3 = 5.0e7;
        m.b2_j_m3 = 5.0e7;
        m.ms_a_m = 8.0e5;

        const double L = 10e-9;
        FemMeshRuntimeState box = build_tet4_box_state(1, 1, 1, 0.0, 0.0, 0.0, L, L, L);
        MechanicalSubMeshSpace sp;
        std::string err_c;
        sp.build_from_parent(box, {1u}, {1u}, 1, err_c);
        FemElasticOperators op;
        op.initialize(sp, {m}, {}, false, false, err_c);
        fullmag_fem_mech_bc_desc_v1 cl{};
        cl.facet_marker = (1u << 0u);
        cl.bc_kind = kFemMechBcDirichletClamped;
        MechanicalConstraintSet cs{};
        sp.resolve_boundary_conditions(op.u_fespace(), {cl}, cs, err_c);
        op.assemble_base_matrices(err_c);

        FemMechanicalSolverPolicy pol{};
        pol.resolved_kind = FemMechanicalCpuSolverKind::SparseDirectCpuFallback;
        GeneralizedAlphaStepper stp;
        stp.initialize(sp, op, cs, pol, kFemMechSchemeGeneralizedAlpha, 1.0,
                       nullptr, nullptr, nullptr, err_c);

        const uint32_t nn = box.n_nodes;
        std::vector<double> node_vols(nn, 0.0);
        for (uint32_t mv = 0; mv < sp.n_mech_vertices; ++mv) {
            node_vols[sp.mech_vertex_to_parent[mv]] =
                op.lumped_mass()(op.u_fespace().DofToVDof(static_cast<int>(mv), 0)) / m.density_kg_m3;
        }
        std::vector<double> m_soa(3u * nn);
        for (uint32_t i = 0; i < nn; ++i) {
            m_soa[0u * nn + i] = std::cos(0.7);
            m_soa[1u * nn + i] = std::sin(0.7);
            m_soa[2u * nn + i] = 0.0;
        }
        const double gamma_llg = 1.760859644e11;
        const Vec3 h_ext{0.0, 0.0, 2.0 / kMu0}; // 2 T external field along z -> fast precession!

        // Start with nonzero initial displacement so exchange between elastic and magnetic energy is large.
        mfem::Vector u0(op.n_vdofs()), v0(op.n_vdofs());
        u0 = 0.0;
        v0 = 0.0;
        for (int s = 0; s < op.n_scalar_dofs(); ++s) {
            const double *x = sp.submesh->GetVertex(s);
            u0(op.u_fespace().DofToVDof(s, 0)) = 2e-12 * (x[0] / L);
            u0(op.u_fespace().DofToVDof(s, 1)) = 1e-12 * (x[0] / L);
        }
        stp.set_initial_state(u0, v0);
        stp.initialize_acceleration(0.0, m_soa.data(), nn, nullptr, err_c);

        auto total_energy = [&](const std::vector<double> &ms, const mfem::Vector &u, const mfem::Vector &v) -> double {
            std::vector<double> h_mel(3u * nn, 0.0);
            double e_mel = 0.0;
            op.project_adjoint_h_mel(ms.data(), nn, node_vols, u, h_mel.data(), e_mel, err_c);
            double e_zee = 0.0;
            for (uint32_t i = 0; i < nn; ++i) {
                e_zee -= kMu0 * m.ms_a_m * node_vols[i] *
                    (ms[0u * nn + i] * h_ext[0] + ms[1u * nn + i] * h_ext[1] + ms[2u * nn + i] * h_ext[2]);
            }
            return e_zee + op.compute_elastic_energy(u) + op.compute_kinetic_energy(v, false) + e_mel;
        };

        auto llg_rhs = [&](const std::vector<double> &ms, const mfem::Vector &u, std::vector<double> &dm) {
            std::vector<double> h_mel(3u * nn, 0.0);
            double e_mel = 0.0;
            op.project_adjoint_h_mel(ms.data(), nn, node_vols, u, h_mel.data(), e_mel, err_c);
            dm.assign(3u * nn, 0.0);
            for (uint32_t i = 0; i < nn; ++i) {
                const double mx = ms[0u * nn + i], my = ms[1u * nn + i], mz = ms[2u * nn + i];
                const double hx = h_ext[0] + h_mel[0u * nn + i];
                const double hy = h_ext[1] + h_mel[1u * nn + i];
                const double hz = h_ext[2] + h_mel[2u * nn + i];
                // Undamped LLG: dm/dt = -gamma * mu0 * (m x H)
                const double fac = -gamma_llg * kMu0;
                dm[0u * nn + i] = fac * (my * hz - mz * hy);
                dm[1u * nn + i] = fac * (mz * hx - mx * hz);
                dm[2u * nn + i] = fac * (mx * hy - my * hx);
            }
        };

        const double t_end = 1.6e-12;
        const double dt = t_end / static_cast<double>(n_steps);
        const double e_init = total_energy(m_soa, stp.u(), stp.v());
        double max_err = 0.0;

        for (int step = 1; step <= n_steps; ++step) {
            const ElastodynamicsStateBackup bk = stp.save_state();
            const std::vector<double> m0 = m_soa;

            auto do_rk4 = [&](bool use_hermite, const mfem::Vector &u1, const mfem::Vector &v1, std::vector<double> &m_out) {
                mfem::Vector us;
                auto get_u = [&](double c) {
                    if (use_hermite) {
                        GeneralizedAlphaStepper::hermite_interpolate_displacement(bk.u, bk.v, u1, v1, c, dt, us);
                    } else {
                        stp.predict_displacement_at_stage(c, dt, us);
                    }
                };
                std::vector<double> k1, k2, k3, k4, mt(3u * nn);
                get_u(0.0); llg_rhs(m0, us, k1);
                for (size_t i = 0; i < mt.size(); ++i) mt[i] = m0[i] + 0.5 * dt * k1[i];
                get_u(0.5); llg_rhs(mt, us, k2);
                for (size_t i = 0; i < mt.size(); ++i) mt[i] = m0[i] + 0.5 * dt * k2[i];
                get_u(0.5); llg_rhs(mt, us, k3);
                for (size_t i = 0; i < mt.size(); ++i) mt[i] = m0[i] + dt * k3[i];
                get_u(1.0); llg_rhs(mt, us, k4);
                m_out.resize(3u * nn);
                for (size_t i = 0; i < m_out.size(); ++i) {
                    m_out[i] = m0[i] + (dt / 6.0) * (k1[i] + 2.0 * k2[i] + 2.0 * k3[i] + k4[i]);
                }
                for (uint32_t i = 0; i < nn; ++i) {
                    const double nrm = std::sqrt(
                        m_out[0u * nn + i] * m_out[0u * nn + i] +
                        m_out[1u * nn + i] * m_out[1u * nn + i] +
                        m_out[2u * nn + i] * m_out[2u * nn + i]);
                    if (nrm > 0.0) {
                        m_out[0u * nn + i] /= nrm;
                        m_out[1u * nn + i] /= nrm;
                        m_out[2u * nn + i] /= nrm;
                    }
                }
            };

            // Pass 1: predictor RK4 + Newmark advance.
            std::vector<double> m_pred;
            do_rk4(false, bk.u, bk.v, m_pred);
            ElastodynamicsStepDiagnostics sd{};
            stp.advance_step(step * dt, dt, m_pred.data(), nn, nullptr, sd, err_c);
            const mfem::Vector u_pred_end(stp.u());
            const mfem::Vector v_pred_end(stp.v());

            // Pass 2: 1-iteration Defect Correction with cubic Hermite U(s)!
            stp.restore_state(bk);
            do_rk4(true, u_pred_end, v_pred_end, m_soa);
            stp.advance_step(step * dt, dt, m_soa.data(), nn, nullptr, sd, err_c);

            const double e_cur = total_energy(m_soa, stp.u(), stp.v());
            max_err = std::max(max_err, std::abs(e_cur - e_init));
        }
        return max_err;
    };
    const double e_err_coarse = run_coupled_rk4_newmark_drift(8);
    const double e_err_fine = run_coupled_rk4_newmark_drift(16);
    const double coupled_order_ratio = e_err_coarse / std::max(e_err_fine, 1e-300);

    // 4d. Quadrature-sampled consistent-mass + Kelvin-Voigt FDT covariance == 2 k_B T D_h dt!
    double fdt_diag_err = 1.0, fdt_off_err = 1.0;
    bool fdt_has_off = false;
    {
        ElasticRegionMaterial m{};
        m.element_marker = 1u;
        m.density_kg_m3 = 5000.0;
        m.eta_m_per_s = 1.0e9;
        m.c_lab = make_isotropic_voigt(1.0e11, 0.3);
        m.eta_lab = make_isotropic_voigt(2.0e-2, 0.25);
        m.has_kelvin_voigt = true;
        m.crystal_rotation = {{{1, 0, 0}, {0, 1, 0}, {0, 0, 1}}};
        m.bond_m_sigma = compute_bond_m_sigma(m.crystal_rotation);
        compute_effective_isotropic_params(
            m.c_lab, m.density_kg_m3,
            m.lambda_eff_pa, m.mu_eff_pa, m.nu_eff, m.c_l_m_s, m.c_t_m_s);

        FemMeshRuntimeState box = build_tet4_box_state(1, 1, 1, 0.0, 0.0, 0.0, 10e-9, 10e-9, 10e-9);
        MechanicalSubMeshSpace sp;
        std::string err_fdt;
        if (!sp.build_from_parent(box, {1u}, {}, 1, err_fdt)) return false;
        FemElasticOperators op;
        if (!op.initialize(sp, {m}, {}, false, false, err_fdt)) return false;
        if (!op.assemble_base_matrices(err_fdt)) return false;

        const double temp_k = 300.0;
        const double dt_fdt = 1.0e-12;
        QuadratureFdtLangevin fdt;
        if (!fdt.initialize(sp, op, temp_k, 424242ull, err_fdt)) return false;

        const int nd = op.n_vdofs();
        std::vector<double> cov(static_cast<size_t>(nd) * static_cast<size_t>(nd), 0.0);
        mfem::Vector f_th(nd);
        const int n_samples = 16000;
        for (int s = 0; s < n_samples; ++s) {
            fdt.sample_thermal_force(dt_fdt, f_th);
            for (int i = 0; i < nd; ++i) {
                const double pi = dt_fdt * f_th(i);
                for (int j = 0; j < nd; ++j) {
                    cov[static_cast<size_t>(i) * nd + j] += pi * (dt_fdt * f_th(j));
                }
            }
        }
        const double inv_ns = 1.0 / static_cast<double>(n_samples);
        for (double &v : cov) v *= inv_ns;

        // Exact target covariance = 2 k_B T dt D_h (includes BOTH consistent-mass off-diagonals and KV!).
        const double pref = 2.0 * kBoltzmann * temp_k * dt_fdt;
        const mfem::SparseMatrix &d_mat = op.damping_matrix();
        double diag_num = 0.0, diag_den = 0.0;
        double off_num = 0.0, off_den = 0.0;
        for (int i = 0; i < nd; ++i) {
            for (int j = 0; j < nd; ++j) {
                const double exact = pref * d_mat(i, j);
                const double emp = cov[static_cast<size_t>(i) * nd + j];
                if (i == j) {
                    diag_num += (emp - exact) * (emp - exact);
                    diag_den += exact * exact;
                } else if (std::abs(exact) > 1e-12 * pref * d_mat(i, i)) {
                    fdt_has_off = true;
                    off_num += (emp - exact) * (emp - exact);
                    off_den += exact * exact;
                }
            }
        }
        fdt_diag_err = std::sqrt(diag_num / std::max(diag_den, 1e-300));
        fdt_off_err = std::sqrt(off_num / std::max(off_den, 1e-300));
    }

    // 4e. Displacement-form ADE-CFS-PML reflection R < 1e-3 on longitudinal elastic waveguide!
    double pml_refl = 1.0;
    {
        ElasticRegionMaterial m{};
        m.element_marker = 1u;
        m.density_kg_m3 = 5000.0;
        m.c_lab = make_isotropic_voigt(1.0e11, 0.25);
        m.crystal_rotation = {{{1, 0, 0}, {0, 1, 0}, {0, 0, 1}}};
        m.bond_m_sigma = compute_bond_m_sigma(m.crystal_rotation);
        compute_effective_isotropic_params(
            m.c_lab, m.density_kg_m3,
            m.lambda_eff_pa, m.mu_eff_pa, m.nu_eff, m.c_l_m_s, m.c_t_m_s);

        // 1D waveguide along x: nx = 120 elements (80 interior + 40 PML), dx = 1 nm, L = 120 nm.
        const int nx_int = 80;
        const int nx_pml = 40;
        const int nx = nx_int + nx_pml;
        const double dx = 1.0e-9;
        const double L_tot = nx * dx;
        const double L_pml = nx_pml * dx;
        FemMeshRuntimeState wg = build_hex8_box_state(nx, 1, 1, 0.0, 0.0, 0.0, L_tot, dx, dx);
        MechanicalSubMeshSpace sp;
        std::string err_pml;
        if (!sp.build_from_parent(wg, {1u}, {}, 1, err_pml)) return false;
        FemElasticOperators op;
        if (!op.initialize(sp, {m}, {}, false, false, err_pml)) return false;

        // Roller symmetry on y-, y+, z-, z+ (pure 1D P-wave along x!) + clamped right end of PML (x+).
        std::vector<fullmag_fem_mech_bc_desc_v1> bcs(5);
        const uint32_t rmasks[4] = {1u << 2u, 1u << 3u, 1u << 4u, 1u << 5u};
        const double rnorms[4][3] = {{0, -1, 0}, {0, 1, 0}, {0, 0, -1}, {0, 0, 1}};
        for (int k = 0; k < 4; ++k) {
            bcs[k].facet_marker = rmasks[k];
            bcs[k].bc_kind = kFemMechBcSlipNormal;
            bcs[k].value_xyz[0] = rnorms[k][0];
            bcs[k].value_xyz[1] = rnorms[k][1];
            bcs[k].value_xyz[2] = rnorms[k][2];
        }
        bcs[4].facet_marker = (1u << 1u); // x+ outer end of PML
        bcs[4].bc_kind = kFemMechBcDirichletClamped;

        MechanicalConstraintSet cs{};
        if (!sp.resolve_boundary_conditions(op.u_fespace(), bcs, cs, err_pml)) return false;
        if (!op.assemble_base_matrices(err_pml)) return false;

        // Optimal cubic ADE-CFS-PML profile: d_max = -(p+1)*c_L*ln(R0)/(2*L_pml) with R0 = 1e-6!
        AdeCfsPmlConfig pml_cfg{};
        pml_cfg.enabled = true;
        pml_cfg.face_mask = (1u << 1u); // x+
        pml_cfg.thickness_m = L_pml;
        pml_cfg.polynomial_order = 3.0;
        pml_cfg.d_max_per_s = 4.0 * m.c_l_m_s * std::log(1.0e6) / (2.0 * L_pml);
        pml_cfg.kappa_max = 1.0;
        pml_cfg.alpha_cfs_max_per_s = 0.05 * pml_cfg.d_max_per_s;

        AdeCfsPmlState pml;
        if (!pml.initialize(sp, op, pml_cfg, err_pml)) return false;
        if (!pml.assemble_pml_mass_and_damping_corrections(
                const_cast<mfem::SparseMatrix &>(op.mass_matrix()),
                const_cast<mfem::SparseMatrix &>(op.damping_matrix()),
                const_cast<mfem::Vector &>(op.lumped_mass()),
                const_cast<mfem::Vector &>(op.lumped_damping()),
                err_pml)) {
            return false;
        }

        // Launch smooth Gaussian pulse from x- face (bit 0) using Central Difference.
        AcousticDriveRuntimeSpec pulse{};
        pulse.kind = kFemAcousticDriveHarmonicTraction;
        pulse.face_selector_mask = (1u << 0u);
        pulse.amplitude_pa = {1.0e6, 0.0, 0.0};
        pulse.frequency_hz = 0.0;
        pulse.pulse_duration_s = 2.5e-12;
        pulse.t0_s = 7.5e-12;
        AcousticDriveAssembler drv;
        if (!drv.configure(sp, op, {pulse}, err_pml)) return false;

        FemMechanicalSolverPolicy pol{};
        pol.resolved_kind = FemMechanicalCpuSolverKind::ExplicitLumpedMass;
        GeneralizedAlphaStepper stp;
        if (!stp.initialize(sp, op, cs, pol, kFemMechSchemeCentralDifference, 1.0,
                            &drv, &pml, nullptr, err_pml)) return false;
        if (!stp.initialize_acceleration(0.0, nullptr, 0u, nullptr, err_pml)) return false;

        // Locate probe node at x = 60 nm (well inside interior, 20 nm before PML entrance at 80 nm).
        int probe_dof = -1;
        for (uint32_t mv = 0; mv < sp.n_mech_vertices; ++mv) {
            const double *x = sp.submesh->GetVertex(static_cast<int>(mv));
            if (std::abs(x[0] - 60.0 * dx) < 0.25 * dx &&
                std::abs(x[1]) < 0.25 * dx && std::abs(x[2]) < 0.25 * dx) {
                probe_dof = op.u_fespace().DofToVDof(static_cast<int>(mv), 0);
                break;
            }
        }
        // Compare PML waveguide against an identical reflection-free long reference waveguide
        // (nx_ref = 260, so the x+ boundary is unreachable during [0, t_total]) to measure pure
        // PML reflection R = max_t |v_pml(t) - v_ref(t)| / max_t |v_ref(t)| with zero tail leakage!
        const int nx_ref = 260;
        FemMeshRuntimeState wg_ref = build_hex8_box_state(nx_ref, 1, 1, 0.0, 0.0, 0.0, nx_ref * dx, dx, dx);
        MechanicalSubMeshSpace sp_ref;
        if (!sp_ref.build_from_parent(wg_ref, {1u}, {}, 1, err_pml)) return false;
        FemElasticOperators op_ref;
        if (!op_ref.initialize(sp_ref, {m}, {}, false, false, err_pml)) return false;
        MechanicalConstraintSet cs_ref{};
        if (!sp_ref.resolve_boundary_conditions(op_ref.u_fespace(), bcs, cs_ref, err_pml)) return false;
        if (!op_ref.assemble_base_matrices(err_pml)) return false;
        AcousticDriveAssembler drv_ref;
        if (!drv_ref.configure(sp_ref, op_ref, {pulse}, err_pml)) return false;
        GeneralizedAlphaStepper stp_ref;
        if (!stp_ref.initialize(sp_ref, op_ref, cs_ref, pol, kFemMechSchemeCentralDifference, 1.0,
                                &drv_ref, nullptr, nullptr, err_pml)) return false;
        if (!stp_ref.initialize_acceleration(0.0, nullptr, 0u, nullptr, err_pml)) return false;

        int probe_dof_ref = -1;
        for (uint32_t mv = 0; mv < sp_ref.n_mech_vertices; ++mv) {
            const double *x = sp_ref.submesh->GetVertex(static_cast<int>(mv));
            if (std::abs(x[0] - 60.0 * dx) < 0.25 * dx &&
                std::abs(x[1]) < 0.25 * dx && std::abs(x[2]) < 0.25 * dx) {
                probe_dof_ref = op_ref.u_fespace().DofToVDof(static_cast<int>(mv), 0);
                break;
            }
        }
        const double dt = 0.4 * std::min(stp.dt_cfl_s(), stp_ref.dt_cfl_s());
        const double t_total = 48.0e-12;
        const int n_steps = static_cast<int>(std::ceil(t_total / dt));
        double max_inc_v = 0.0;
        double max_refl_v = 0.0;
        ElastodynamicsStepDiagnostics sd{}, sd_ref{};
        for (int k = 1; k <= n_steps; ++k) {
            const double t = k * dt;
            if (!stp.advance_step(t, dt, nullptr, 0u, nullptr, sd, err_pml)) {
                error = "PML waveguide step failed: " + err_pml;
                return false;
            }
            if (!stp_ref.advance_step(t, dt, nullptr, 0u, nullptr, sd_ref, err_pml)) {
                error = "Reference waveguide step failed: " + err_pml;
                return false;
            }
            const double vp = stp.v()(probe_dof);
            const double vr = stp_ref.v()(probe_dof_ref);
            max_inc_v = std::max(max_inc_v, std::abs(vr));
            max_refl_v = std::max(max_refl_v, std::abs(vp - vr));
        }
        pml_refl = max_refl_v / std::max(max_inc_v, 1e-30);
    }

    // 4f. IDT (.cos()), Thomsen laser, Lysmer-Kuhlemeyer passivity, SpongeAbl, Tabulated Extrapolation::Error.
    bool idt_cos_ok = false, thomsen_ok = false, lk_ok = false, abl_ok = false, tab_err_rejected = false;
    {
        ElasticRegionMaterial m{};
        m.element_marker = 1u;
        m.density_kg_m3 = 5000.0;
        m.c_lab = make_isotropic_voigt(1.0e11, 0.3);
        m.crystal_rotation = {{{1, 0, 0}, {0, 1, 0}, {0, 0, 1}}};
        m.bond_m_sigma = compute_bond_m_sigma(m.crystal_rotation);
        compute_effective_isotropic_params(
            m.c_lab, m.density_kg_m3,
            m.lambda_eff_pa, m.mu_eff_pa, m.nu_eff, m.c_l_m_s, m.c_t_m_s);

        FemMeshRuntimeState box = build_hex8_box_state(2, 1, 1, 0.0, 0.0, 0.0, 20e-9, 10e-9, 10e-9);
        MechanicalSubMeshSpace sp;
        std::string err_d;
        sp.build_from_parent(box, {1u}, {}, 1, err_d);
        FemElasticOperators op;
        op.initialize(sp, {m}, {}, false, false, err_d);
        op.assemble_base_matrices(err_d);

        // IDT at t=0, k=0, phase=0 => cos(0) == 1.0 => exact integral of traction = A * area!
        AcousticDriveRuntimeSpec idt{};
        idt.kind = kFemAcousticDriveIdtSurface;
        idt.face_selector_mask = (1u << 5u); // z+ (area = 20nm * 10nm = 2e-16 m^2)
        idt.amplitude_pa = {0.0, 0.0, 1.0e6};
        idt.frequency_hz = 5.0e9;
        idt.phase_rad = 0.0;
        AcousticDriveAssembler drv_idt;
        drv_idt.configure(sp, op, {idt}, err_d);
        mfem::Vector f_idt(op.n_vdofs());
        f_idt = 0.0;
        drv_idt.add_drive_forces(0.0, f_idt, err_d);
        double fz_sum = 0.0;
        for (int s = 0; s < op.n_scalar_dofs(); ++s) {
            fz_sum += f_idt(op.u_fespace().DofToVDof(s, 2));
        }
        const double expected_fz = 1.0e6 * (20e-9 * 10e-9);
        idt_cos_ok = (std::abs(fz_sum - expected_fz) <= 1e-12 * expected_fz);

        // Thomsen picosecond laser pulse: nonzero load for t > t0, zero for t << t0.
        AcousticDriveRuntimeSpec laser{};
        laser.kind = kFemAcousticDrivePicosecondLaser;
        laser.face_selector_mask = (1u << 5u);
        laser.optical_absorption_depth_m = 5.0e-9;
        laser.fluence_j_m2 = 1.0;
        laser.pulse_duration_s = 0.1e-12;
        laser.t0_s = 1.0e-12;
        AcousticDriveAssembler drv_las;
        drv_las.configure(sp, op, {laser}, err_d);
        mfem::Vector f_las_pre(op.n_vdofs()), f_las_post(op.n_vdofs());
        f_las_pre = 0.0;
        f_las_post = 0.0;
        drv_las.add_drive_forces(0.0, f_las_pre, err_d);
        drv_las.add_drive_forces(2.0e-12, f_las_post, err_d);
        thomsen_ok = (f_las_pre.Norml2() < 1e-6 * f_las_post.Norml2()) && (f_las_post.Norml2() > 0.0);

        // Tabulated envelope with Extrapolation::Error fails closed out-of-range.
        AcousticDriveRuntimeSpec tab_drv = idt;
        tab_drv.has_tabulated_envelope = true;
        tab_drv.tabulated_envelope.times_s = {0.0, 1.0e-12};
        tab_drv.tabulated_envelope.values = {0.0, 1.0};
        tab_drv.tabulated_envelope.extrapolation = EnvelopeExtrapolationPolicy::Error;
        AcousticDriveAssembler drv_tab;
        drv_tab.configure(sp, op, {tab_drv}, err_d);
        mfem::Vector f_tab(op.n_vdofs());
        f_tab = 0.0;
        std::string tab_err;
        tab_err_rejected = !drv_tab.add_drive_forces(2.0e-12, f_tab, tab_err);

        // Lysmer-Kuhlemeyer passive energy dissipation check.
        fullmag_fem_mech_bc_desc_v1 lk_bc{};
        lk_bc.facet_marker = (1u << 1u); // x+
        lk_bc.bc_kind = kFemMechBcLysmerKuhlemeyer;
        MechanicalConstraintSet lk_cs{};
        sp.resolve_boundary_conditions(op.u_fespace(), {lk_bc}, lk_cs, err_d);
        FemElasticOperators op_lk;
        op_lk.initialize(sp, {m}, lk_cs, false, false, err_d);
        op_lk.assemble_base_matrices(err_d);
        FemMechanicalSolverPolicy pol_imp{};
        pol_imp.resolved_kind = FemMechanicalCpuSolverKind::SparseDirectCpuFallback;
        GeneralizedAlphaStepper stp_lk;
        stp_lk.initialize(sp, op_lk, lk_cs, pol_imp, kFemMechSchemeGeneralizedAlpha, 1.0,
                          nullptr, nullptr, nullptr, err_d);
        mfem::Vector u0(op_lk.n_vdofs()), v0(op_lk.n_vdofs());
        u0 = 0.0;
        v0 = 1.0;
        stp_lk.set_initial_state(u0, v0);
        stp_lk.initialize_acceleration(0.0, nullptr, 0u, nullptr, err_d);
        const double e_lk0 = op_lk.compute_kinetic_energy(stp_lk.v(), false);
        ElastodynamicsStepDiagnostics sd{};
        stp_lk.advance_step(5e-13, 5e-13, nullptr, 0u, nullptr, sd, err_d);
        const double e_lk1 = sd.e_el_j + sd.e_kin_el_j;
        lk_ok = (e_lk1 < e_lk0 && e_lk1 >= 0.0);

        // SpongeAbl per-object dissipation check.
        ElasticRegionMaterial m_abl = m;
        m_abl.has_sponge_abl = true;
        m_abl.abl_eta_max_per_s = 1.0e11;
        m_abl.abl_thickness_m = 10e-9;
        m_abl.abl_exponent = 2.0;
        m_abl.abl_face_mask = (1u << 1u);
        FemElasticOperators op_abl;
        op_abl.initialize(sp, {m_abl}, {}, false, false, err_d);
        op_abl.assemble_base_matrices(err_d);
        GeneralizedAlphaStepper stp_abl;
        stp_abl.initialize(sp, op_abl, {}, pol_imp, kFemMechSchemeGeneralizedAlpha, 1.0,
                           nullptr, nullptr, nullptr, err_d);
        stp_abl.set_initial_state(u0, v0);
        stp_abl.initialize_acceleration(0.0, nullptr, 0u, nullptr, err_d);
        const double e_abl0 = op_abl.compute_kinetic_energy(stp_abl.v(), false);
        stp_abl.advance_step(5e-13, 5e-13, nullptr, 0u, nullptr, sd, err_d);
        const double e_abl1 = sd.e_el_j + sd.e_kin_el_j;
        abl_ok = (e_abl1 < e_abl0 && e_abl1 >= 0.0);
    }

    std::ostringstream oss;
    oss << std::setprecision(16)
        << "{"
        << "\"ok\":true,"
        << "\"central_diff_order_ratio\":" << cd_ratio << ","
        << "\"central_diff_cfl_violation_rejected\":" << (cd_cfl_rejected ? "true" : "false") << ","
        << "\"gen_alpha_lossless_drift\":" << ga_drift << ","
        << "\"coupled_rk4_newmark_energy_order_ratio\":" << coupled_order_ratio << ","
        << "\"fdt_consistent_mass_diag_rel_err\":" << fdt_diag_err << ","
        << "\"fdt_consistent_mass_offdiag_rel_err\":" << fdt_off_err << ","
        << "\"fdt_has_nonzero_offdiag\":" << (fdt_has_off ? "true" : "false") << ","
        << "\"pml_reflection_coeff\":" << pml_refl << ","
        << "\"idt_cos_t0_ok\":" << (idt_cos_ok ? "true" : "false") << ","
        << "\"thomsen_laser_ok\":" << (thomsen_ok ? "true" : "false") << ","
        << "\"lysmer_kuhlemeyer_passive_ok\":" << (lk_ok ? "true" : "false") << ","
        << "\"sponge_abl_dissipative_ok\":" << (abl_ok ? "true" : "false") << ","
        << "\"tabulated_extrapolation_error_rejected\":" << (tab_err_rejected ? "true" : "false")
        << "}";
    out_json = oss.str();
    return true;
}

// ---------------------------------------------------------------------------
// Production Probe 5: Audit #2 §4.1 Active/Passive Bar Jump Test
// ---------------------------------------------------------------------------
bool probe_audit2_active_passive_bar_jump(std::string &out_json, std::string &error) {
    const double L = 40e-9;
    const double W = 10e-9;
    auto marker_fn = [](double cx, double, double) -> uint32_t {
        return (cx < 20e-9) ? 1u : 2u;
    };
    FemMeshRuntimeState bar = build_tet4_box_state(4, 1, 1, 0.0, 0.0, 0.0, L, W, W, marker_fn);

    const double c11 = 2.8e11, c12 = 1.4e11, c44 = 0.7e11;
    const double b1 = -7.0e6;
    ElasticRegionMaterial m_act{};
    m_act.element_marker = 1u;
    m_act.is_ferromagnet = true;
    m_act.density_kg_m3 = 7800.0;
    m_act.c_lab = make_cubic_voigt(c11, c12, c44);
    m_act.crystal_rotation = {{{1, 0, 0}, {0, 1, 0}, {0, 0, 1}}};
    m_act.bond_m_sigma = compute_bond_m_sigma(m_act.crystal_rotation);
    compute_effective_isotropic_params(
        m_act.c_lab, m_act.density_kg_m3,
        m_act.lambda_eff_pa, m_act.mu_eff_pa, m_act.nu_eff, m_act.c_l_m_s, m_act.c_t_m_s);
    m_act.mel_kind = MagnetostrictionKind::Cubic;
    m_act.b1_j_m3 = b1;
    m_act.b2_j_m3 = b1;
    m_act.ms_a_m = 8.0e5;

    ElasticRegionMaterial m_pas = m_act;
    m_pas.element_marker = 2u;
    m_pas.is_ferromagnet = false;
    m_pas.mel_kind = MagnetostrictionKind::None;

    MechanicalSubMeshSpace sp;
    if (!sp.build_from_parent(bar, {1u, 2u}, {1u}, 1, error)) return false;
    FemElasticOperators op;
    if (!op.initialize(sp, {m_act, m_pas}, {}, false, false, error)) return false;

    // RollerSymmetry on y-, y+, z-, z+ (exact 1D uniaxial strain along x, traction-free at x=0 and x=L!).
    std::vector<fullmag_fem_mech_bc_desc_v1> bcs(4);
    const uint32_t rmasks[4] = {1u << 2u, 1u << 3u, 1u << 4u, 1u << 5u};
    const double rnorms[4][3] = {{0, -1, 0}, {0, 1, 0}, {0, 0, -1}, {0, 0, 1}};
    for (int k = 0; k < 4; ++k) {
        bcs[k].facet_marker = rmasks[k];
        bcs[k].bc_kind = kFemMechBcSlipNormal;
        bcs[k].value_xyz[0] = rnorms[k][0];
        bcs[k].value_xyz[1] = rnorms[k][1];
        bcs[k].value_xyz[2] = rnorms[k][2];
    }
    MechanicalConstraintSet cs{};
    if (!sp.resolve_boundary_conditions(op.u_fespace(), bcs, cs, error)) return false;
    if (!op.assemble_base_matrices(error)) return false;

    FemMechanicalSolverPolicy pol{};
    pol.resolved_kind = FemMechanicalCpuSolverKind::SparseDirectCpuFallback;
    QuasistaticMechanicsSolver qs;
    if (!qs.initialize(sp, op, cs, pol, error)) return false;

    // Uniform m = e_x => sigma_mel_xx = B1*(1 - 1/3) = (2/3)*B1 in active half, 0 in passive half!
    // Exact 1D uniaxial equilibrium: sigma_tot_xx = C11*eps_xx + sigma_mel_xx = 0 everywhere!
    //   active half:  eps_xx = -(2/3)*B1 / C11
    //   passive half: eps_xx = 0
    std::vector<double> m_soa(3u * bar.n_nodes, 0.0);
    for (uint32_t i = 0; i < bar.n_nodes; ++i) m_soa[0u * bar.n_nodes + i] = 1.0;

    mfem::Vector u_sol, f_tot;
    QuasistaticSolveDiagnostics diag{};
    if (!qs.solve_equilibrium(m_soa.data(), bar.n_nodes, nullptr, u_sol, f_tot, diag, error)) {
        return false;
    }

    const double p_active = (2.0 / 3.0) * b1;
    const double expected_eps_active = -p_active / c11;

    // Evaluate elementwise strain & total stress directly on every element of the bar!
    double max_stress_rel = 0.0;
    double max_act_eps_rel = 0.0;
    double max_pas_eps_abs = 0.0;

    mfem::Mesh &sub = *sp.submesh;
    mfem::Array<int> vdofs;
    mfem::DenseMatrix dshape_ref, dshape_phys;
    for (int e = 0; e < sub.GetNE(); ++e) {
        const mfem::FiniteElement &fe = *op.u_fespace().GetFE(e);
        mfem::ElementTransformation &tr = *sub.GetElementTransformation(e);
        get_element_interleaved_vdofs(op.u_fespace(), e, vdofs);
        const int nd = fe.GetDof();
        dshape_ref.SetSize(nd, 3);
        dshape_phys.SetSize(nd, 3);
        const mfem::IntegrationPoint &ip = mfem::Geometries.GetCenter(fe.GetGeomType());
        tr.SetIntPoint(&ip);
        fe.CalcDShape(ip, dshape_ref);
        mfem::Mult(dshape_ref, tr.InverseJacobian(), dshape_phys);
        double eps_xx = 0.0;
        for (int a = 0; a < nd; ++a) {
            eps_xx += dshape_phys(a, 0) * u_sol(vdofs[3 * a + 0]);
        }
        const bool is_active = (sub.GetAttribute(e) == 1);
        const double sig_mel = is_active ? p_active : 0.0;
        const double sig_tot = c11 * eps_xx + sig_mel;
        max_stress_rel = std::max(max_stress_rel, std::abs(sig_tot) / std::abs(p_active));
        if (is_active) {
            max_act_eps_rel = std::max(
                max_act_eps_rel,
                std::abs(eps_xx - expected_eps_active) / std::abs(expected_eps_active));
        } else {
            max_pas_eps_abs = std::max(max_pas_eps_abs, std::abs(eps_xx));
        }
    }

    std::ostringstream oss;
    oss << std::setprecision(16)
        << "{"
        << "\"ok\":true,"
        << "\"max_total_stress_rel\":" << max_stress_rel << ","
        << "\"active_strain_rel_err\":" << max_act_eps_rel << ","
        << "\"passive_strain_abs_max\":" << max_pas_eps_abs
        << "}";
    out_json = oss.str();
    return true;
}

// ---------------------------------------------------------------------------
// Production Probe 6: Audit #2 §8 B = 0, +B, -B Cross-Response Sign-Flip
// ---------------------------------------------------------------------------
bool probe_audit2_b_sign_flip(std::string &out_json, std::string &error) {
    FemMeshRuntimeState box = build_tet4_box_state(2, 2, 1, 0.0, 0.0, 0.0, 20e-9, 20e-9, 10e-9);
    MechanicalSubMeshSpace sp;
    if (!sp.build_from_parent(box, {1u}, {1u}, 1, error)) return false;

    std::vector<double> m_soa(3u * box.n_nodes, 0.0);
    for (uint32_t i = 0; i < box.n_nodes; ++i) {
        m_soa[0u * box.n_nodes + i] = std::cos(0.6);
        m_soa[1u * box.n_nodes + i] = std::sin(0.6);
        m_soa[2u * box.n_nodes + i] = 0.0;
    }

    auto solve_for_b = [&](double b_val, mfem::Vector &u_out) -> bool {
        ElasticRegionMaterial m{};
        m.element_marker = 1u;
        m.is_ferromagnet = true;
        m.density_kg_m3 = 7800.0;
        m.c_lab = make_cubic_voigt(2.8e11, 1.4e11, 0.7e11);
        m.crystal_rotation = {{{1, 0, 0}, {0, 1, 0}, {0, 0, 1}}};
        m.bond_m_sigma = compute_bond_m_sigma(m.crystal_rotation);
        compute_effective_isotropic_params(
            m.c_lab, m.density_kg_m3,
            m.lambda_eff_pa, m.mu_eff_pa, m.nu_eff, m.c_l_m_s, m.c_t_m_s);
        m.mel_kind = MagnetostrictionKind::Cubic;
        m.b1_j_m3 = b_val;
        m.b2_j_m3 = b_val;
        m.ms_a_m = 8.0e5;

        FemElasticOperators op;
        std::string err_b;
        if (!op.initialize(sp, {m}, {}, false, false, err_b)) return false;
        fullmag_fem_mech_bc_desc_v1 cl{};
        cl.facet_marker = (1u << 0u);
        cl.bc_kind = kFemMechBcDirichletClamped;
        MechanicalConstraintSet cs{};
        if (!sp.resolve_boundary_conditions(op.u_fespace(), {cl}, cs, err_b)) return false;
        if (!op.assemble_base_matrices(err_b)) return false;

        FemMechanicalSolverPolicy pol{};
        pol.resolved_kind = FemMechanicalCpuSolverKind::SparseDirectCpuFallback;
        QuasistaticMechanicsSolver qs;
        if (!qs.initialize(sp, op, cs, pol, err_b)) return false;
        mfem::Vector f_tot;
        QuasistaticSolveDiagnostics diag{};
        return qs.solve_equilibrium(m_soa.data(), box.n_nodes, nullptr, u_out, f_tot, diag, err_b);
    };

    mfem::Vector u0, up, um;
    if (!solve_for_b(0.0, u0) || !solve_for_b(+8.0e6, up) || !solve_for_b(-8.0e6, um)) {
        error = "B=0/+B/-B sign flip solve failed";
        return false;
    }
    mfem::Vector sum_pm(up);
    sum_pm += um;
    const double u0_norm = u0.Norml2();
    const double rel_err = sum_pm.Norml2() / std::max(up.Norml2(), 1e-30);

    std::ostringstream oss;
    oss << std::setprecision(16)
        << "{"
        << "\"ok\":true,"
        << "\"u_zero_norm\":" << u0_norm << ","
        << "\"u_sign_flip_rel_err\":" << rel_err
        << "}";
    out_json = oss.str();
    return true;
}

// ---------------------------------------------------------------------------
// Production Probe 7: Task 10 Fix Round 1 Comprehensive Verification
// (Primal-dual Delta E_mech* w/ non-zero Dirichlet + varying K_rot + inexact residual,
//  Sparse HyprePCG+BoomerAMG on floating d=6 & roller d=3 bodies, Oblique RollerSymmetry,
//  Generalized-alpha ADE-CFS-PML R<1e-3 & Tet10 HRZ positive lumping, Prism6 MITC6/EAS-1
//  KV FDT covariance parity, and strict C ABI validation guards.)
// ---------------------------------------------------------------------------
bool probe_fix_round1_verification(std::string &out_json, std::string &error) {
    // 7a. Primal-dual Delta E_mech* with non-zero Dirichlet u_D != 0, varying K_rot(m), AND inexact trial!
    double pd_exact_rel_err = 1.0;
    double pd_inexact_rel_err = 1.0;
    {
        FemMeshRuntimeState box = build_hex8_box_state(2, 2, 2, 0.0, 0.0, 0.0, 20e-9, 20e-9, 20e-9);
        MechanicalSubMeshSpace sp;
        if (!sp.build_from_parent(box, {1u}, {1u}, 1, error)) return false;

        ElasticRegionMaterial mat{};
        mat.element_marker = 1u;
        mat.is_ferromagnet = true;
        mat.include_lattice_rotation = true;
        mat.density_kg_m3 = 7800.0;
        mat.c_lab = make_isotropic_voigt(1.8e11, 0.3);
        mat.crystal_rotation = {{{1, 0, 0}, {0, 1, 0}, {0, 0, 1}}};
        mat.bond_m_sigma = compute_bond_m_sigma(mat.crystal_rotation);
        compute_effective_isotropic_params(
            mat.c_lab, mat.density_kg_m3,
            mat.lambda_eff_pa, mat.mu_eff_pa, mat.nu_eff, mat.c_l_m_s, mat.c_t_m_s);
        mat.mel_kind = MagnetostrictionKind::Cubic;
        mat.b1_j_m3 = -6.0e6;
        mat.b2_j_m3 = 5.0e6;
        mat.ms_a_m = 8.0e5;
        mat.ku1_j_m3 = 4.0e5;
        mat.easy_axis_lab = {0.0, 0.0, 1.0};

        FemElasticOperators op;
        if (!op.initialize(sp, {mat}, {}, false, false, error)) return false;
        fullmag_fem_mech_bc_desc_v1 bc{};
        bc.facet_marker = (1u << 0u); // x-
        bc.bc_kind = kFemMechBcDirichletClamped;
        bc.value_xyz[0] = 2.0e-12;
        bc.value_xyz[1] = -1.0e-12;
        bc.value_xyz[2] = 0.5e-12;
        MechanicalConstraintSet cs{};
        if (!sp.resolve_boundary_conditions(op.u_fespace(), {bc}, cs, error)) return false;
        if (!op.initialize(sp, {mat}, cs, false, false, error)) return false;
        if (!op.assemble_base_matrices(error)) return false;

        FemMechanicalSolverPolicy pol{};
        pol.resolved_kind = FemMechanicalCpuSolverKind::SparseDirectCpuFallback;
        QuasistaticMechanicsSolver qs;
        if (!qs.initialize(sp, op, cs, pol, error)) return false;

        std::vector<double> m0(3u * box.n_nodes, 0.0), m1(3u * box.n_nodes, 0.0);
        for (uint32_t i = 0; i < box.n_nodes; ++i) {
            m0[0u * box.n_nodes + i] = std::sin(0.3);
            m0[1u * box.n_nodes + i] = 0.0;
            m0[2u * box.n_nodes + i] = std::cos(0.3);
            m1[0u * box.n_nodes + i] = std::sin(0.7) * std::cos(0.4);
            m1[1u * box.n_nodes + i] = std::sin(0.7) * std::sin(0.4);
            m1[2u * box.n_nodes + i] = std::cos(0.7);
        }

        mfem::Vector u0, f0, u1, f1;
        QuasistaticSolveDiagnostics d0{}, d1{};
        if (!qs.solve_equilibrium(m0.data(), box.n_nodes, nullptr, u0, f0, d0, error)) return false;
        mfem::Vector kr0_u0(op.n_vdofs());
        op.k_rot_matrix()->Mult(u0, kr0_u0);
        auto eval_direct_energy = [&](const mfem::Vector &u, const mfem::Vector &f, const mfem::Vector &kr_u) {
            mfem::Vector ku(op.n_vdofs());
            op.stiffness_matrix().Mult(u, ku);
            return 0.5 * (u * ku) + 0.5 * (u * kr_u) - (f * u);
        };
        const double e0_direct = eval_direct_energy(u0, f0, kr0_u0);

        if (!qs.solve_equilibrium(m1.data(), box.n_nodes, nullptr, u1, f1, d1, error)) return false;
        mfem::Vector kr1_u1(op.n_vdofs());
        op.k_rot_matrix()->Mult(u1, kr1_u1);
        const double e1_direct = eval_direct_energy(u1, f1, kr1_u1);

        const double de_pd_exact = qs.compute_primal_dual_energy_increment(
            u0, f0, u1, f1, op.k_rot_matrix(), 0.0, &kr0_u0, &kr1_u1);
        const double de_ref_exact = e1_direct - e0_direct;
        pd_exact_rel_err = std::abs(de_pd_exact - de_ref_exact) / std::max(std::abs(de_ref_exact), 1e-30);

        // Now perturb u1 on free DOFs so residual r1 != 0 (tests exact +0.5*(r1+r0)^T(u1-u0) sign!).
        mfem::Vector u1_inexact(u1);
        std::vector<uint8_t> em(static_cast<size_t>(op.n_vdofs()), 0u);
        for (int d : cs.essential_dofs) em[static_cast<size_t>(d)] = 1u;
        for (int i = 0; i < op.n_vdofs(); ++i) {
            if (em[static_cast<size_t>(i)] == 0u) {
                u1_inexact(i) += 0.25 * (u1(i) - u0(i)) + 1e-13 * ((i % 2 == 0) ? 1.0 : -1.0);
            }
        }
        mfem::Vector kr1_u1_inex(op.n_vdofs());
        op.k_rot_matrix()->Mult(u1_inexact, kr1_u1_inex);
        const double e1_inex_direct = eval_direct_energy(u1_inexact, f1, kr1_u1_inex);
        const double de_pd_inex = qs.compute_primal_dual_energy_increment(
            u0, f0, u1_inexact, f1, op.k_rot_matrix(), 0.0, &kr0_u0, &kr1_u1_inex);
        const double de_ref_inex = e1_inex_direct - e0_direct;
        pd_inexact_rel_err = std::abs(de_pd_inex - de_ref_inex) / std::max(std::abs(de_ref_inex), 1e-30);
    }

    // 7b. Sparse HyprePCG + BoomerAMG on floating d=6 body AND RollerSymmetry d=3 body.
    int hypre_float_iters = 0;
    double hypre_float_res = 1.0;
    double hypre_float_rbm_orth = 1.0;
    double hypre_float_strain_err = 1.0;
    int hypre_roller_iters = 0;
    double hypre_roller_res = 1.0;
    {
        FemMeshRuntimeState cube = build_hex8_box_state(3, 3, 3, 0.0, 0.0, 0.0, 30e-9, 30e-9, 30e-9);
        MechanicalSubMeshSpace sp;
        if (!sp.build_from_parent(cube, {1u}, {1u}, 1, error)) return false;

        ElasticRegionMaterial mat{};
        mat.element_marker = 1u;
        mat.is_ferromagnet = true;
        mat.density_kg_m3 = 7800.0;
        mat.c_lab = make_isotropic_voigt(2.0e11, 0.3);
        mat.crystal_rotation = {{{1, 0, 0}, {0, 1, 0}, {0, 0, 1}}};
        mat.bond_m_sigma = compute_bond_m_sigma(mat.crystal_rotation);
        compute_effective_isotropic_params(
            mat.c_lab, mat.density_kg_m3,
            mat.lambda_eff_pa, mat.mu_eff_pa, mat.nu_eff, mat.c_l_m_s, mat.c_t_m_s);
        mat.mel_kind = MagnetostrictionKind::Cubic;
        mat.b1_j_m3 = -7.0e6;
        mat.b2_j_m3 = -7.0e6;
        mat.ms_a_m = 8.0e5;

        FemElasticOperators op;
        if (!op.initialize(sp, {mat}, {}, false, false, error)) return false;
        if (!op.assemble_base_matrices(error)) return false;

        std::vector<double> m_soa(3u * cube.n_nodes, 0.0);
        for (uint32_t i = 0; i < cube.n_nodes; ++i) {
            m_soa[0u * cube.n_nodes + i] = 1.0;
        }
        Vec6 eps_exact_v{};
        compute_stress_free_eigenstrain_lab(mat, {1.0, 0.0, 0.0}, eps_exact_v);

        FemMechanicalSolverPolicy pol{};
        pol.resolved_kind = FemMechanicalCpuSolverKind::HyprePcgBoomerAmgElasticity;
        pol.use_amg_elasticity_options = true;
        pol.rtol = 1e-12;
        pol.max_iterations = 500;

        QuasistaticMechanicsSolver qs_float;
        if (!qs_float.initialize(sp, op, {}, pol, error)) return false;
        mfem::Vector u_fl, f_fl;
        QuasistaticSolveDiagnostics d_fl{};
        if (!qs_float.solve_equilibrium(m_soa.data(), cube.n_nodes, nullptr, u_fl, f_fl, d_fl, error)) {
            return false;
        }
        hypre_float_iters = d_fl.linear_iterations;
        hypre_float_res = d_fl.relative_residual;
        hypre_float_rbm_orth = d_fl.max_rbm_orthogonality;

        mfem::Vector v_zero(op.n_vdofs());
        v_zero = 0.0;
        MechanicalFieldSnapshotBuffers fl_fields{};
        if (!op.reconstruct_mechanical_fields(m_soa.data(), cube.n_nodes, u_fl, v_zero, false, fl_fields, error)) {
            return false;
        }
        hypre_float_strain_err = 0.0;
        for (uint32_t mv = 0; mv < fl_fields.n_mech_vertices; ++mv) {
            hypre_float_strain_err = std::max(
                hypre_float_strain_err,
                std::abs(fl_fields.eps_ten_6[6u * mv + 0u] - eps_exact_v[0]) / std::abs(eps_exact_v[0]));
        }

        // Now RollerSymmetry on z- (d_null == 3) via sparse RBM-augmented HypreBoomerAMG CG!
        fullmag_fem_mech_bc_desc_v1 rbc{};
        rbc.facet_marker = (1u << 4u); // z-
        rbc.bc_kind = kFemMechBcSlipNormal;
        MechanicalConstraintSet rcs{};
        if (!sp.resolve_boundary_conditions(op.u_fespace(), {rbc}, rcs, error)) return false;
        QuasistaticMechanicsSolver qs_roll;
        if (!qs_roll.initialize(sp, op, rcs, pol, error)) return false;
        mfem::Vector u_rl, f_rl;
        QuasistaticSolveDiagnostics d_rl{};
        if (!qs_roll.solve_equilibrium(m_soa.data(), cube.n_nodes, nullptr, u_rl, f_rl, d_rl, error)) {
            return false;
        }
        hypre_roller_iters = d_rl.linear_iterations;
        hypre_roller_res = d_rl.relative_residual;
    }

    // 7c. Oblique RollerSymmetry (n = [1/sqrt(2), 1/sqrt(2), 0]) in Quasistatics & Generalized-alpha!
    double oblique_qs_normal_leak = 1.0;
    double oblique_qs_tangent_norm = 0.0;
    double oblique_dyn_normal_leak = 1.0;
    {
        FemMeshRuntimeState box = build_hex8_box_state(2, 2, 2, 0.0, 0.0, 0.0, 20e-9, 20e-9, 20e-9);
        MechanicalSubMeshSpace sp;
        if (!sp.build_from_parent(box, {1u}, {1u}, 1, error)) return false;

        ElasticRegionMaterial mat{};
        mat.element_marker = 1u;
        mat.is_ferromagnet = true;
        mat.density_kg_m3 = 7800.0;
        mat.c_lab = make_isotropic_voigt(1.8e11, 0.3);
        mat.crystal_rotation = {{{1, 0, 0}, {0, 1, 0}, {0, 0, 1}}};
        mat.bond_m_sigma = compute_bond_m_sigma(mat.crystal_rotation);
        compute_effective_isotropic_params(
            mat.c_lab, mat.density_kg_m3,
            mat.lambda_eff_pa, mat.mu_eff_pa, mat.nu_eff, mat.c_l_m_s, mat.c_t_m_s);
        mat.mel_kind = MagnetostrictionKind::Cubic;
        mat.b1_j_m3 = -6.0e6;
        mat.b2_j_m3 = 5.0e6;
        mat.ms_a_m = 8.0e5;

        FemElasticOperators op;
        if (!op.initialize(sp, {mat}, {}, false, false, error)) return false;
        // Clamp x- face; apply oblique roller n = (1/sqrt(2), 1/sqrt(2), 0) on x+ face!
        fullmag_fem_mech_bc_desc_v1 bc_clamp{};
        bc_clamp.facet_marker = (1u << 0u);
        bc_clamp.bc_kind = kFemMechBcDirichletClamped;
        fullmag_fem_mech_bc_desc_v1 bc_oblique{};
        bc_oblique.facet_marker = (1u << 1u); // x+
        bc_oblique.bc_kind = kFemMechBcSlipNormal;
        const double inv_s2 = 1.0 / std::sqrt(2.0);
        bc_oblique.value_xyz[0] = inv_s2;
        bc_oblique.value_xyz[1] = inv_s2;
        bc_oblique.value_xyz[2] = 0.0;
        MechanicalConstraintSet cs{};
        if (!sp.resolve_boundary_conditions(op.u_fespace(), {bc_clamp, bc_oblique}, cs, error)) {
            return false;
        }
        if (cs.general_roller_constraints.empty()) {
            error = "expected non-empty general_roller_constraints for oblique roller";
            return false;
        }
        if (!op.initialize(sp, {mat}, cs, false, false, error)) return false;
        if (!op.assemble_base_matrices(error)) return false;

        std::vector<double> m_soa(3u * box.n_nodes, 0.0);
        for (uint32_t i = 0; i < box.n_nodes; ++i) {
            m_soa[0u * box.n_nodes + i] = 0.8;
            m_soa[1u * box.n_nodes + i] = 0.6;
        }

        FemMechanicalSolverPolicy pol{};
        pol.resolved_kind = FemMechanicalCpuSolverKind::HyprePcgBoomerAmgElasticity;
        pol.use_amg_elasticity_options = true;
        QuasistaticMechanicsSolver qs;
        if (!qs.initialize(sp, op, cs, pol, error)) return false;
        mfem::Vector u_qs, f_qs;
        QuasistaticSolveDiagnostics d_qs{};
        if (!qs.solve_equilibrium(m_soa.data(), box.n_nodes, nullptr, u_qs, f_qs, d_qs, error)) {
            return false;
        }
        oblique_qs_normal_leak = 0.0;
        oblique_qs_tangent_norm = 0.0;
        for (const auto &rc : cs.general_roller_constraints) {
            const int d0 = 3 * rc.node_id;
            const double ux = u_qs(d0 + 0), uy = u_qs(d0 + 1), uz = u_qs(d0 + 2);
            const double un = inv_s2 * (ux + uy);
            const double ut = inv_s2 * (-ux + uy);
            oblique_qs_normal_leak = std::max(oblique_qs_normal_leak, std::abs(un));
            oblique_qs_tangent_norm = std::max(oblique_qs_tangent_norm, std::hypot(ut, uz));
        }
        oblique_qs_normal_leak /= std::max(u_qs.Norml2(), 1e-30);

        // Now verify oblique roller in implicit Generalized-alpha elastodynamics!
        GeneralizedAlphaStepper stp;
        if (!stp.initialize(sp, op, cs, pol, kFemMechSchemeGeneralizedAlpha, 0.8,
                            nullptr, nullptr, nullptr, error)) return false;
        if (!stp.initialize_acceleration(0.0, m_soa.data(), box.n_nodes, nullptr, error)) return false;
        ElastodynamicsStepDiagnostics sd{};
        for (int k = 1; k <= 5; ++k) {
            if (!stp.advance_step(k * 2e-13, 2e-13, m_soa.data(), box.n_nodes, nullptr, sd, error)) {
                return false;
            }
        }
        oblique_dyn_normal_leak = 0.0;
        for (const auto &rc : cs.general_roller_constraints) {
            const int d0 = 3 * rc.node_id;
            const double un = inv_s2 * (stp.u()(d0 + 0) + stp.u()(d0 + 1));
            oblique_dyn_normal_leak = std::max(oblique_dyn_normal_leak, std::abs(un));
        }
        oblique_dyn_normal_leak /= std::max(stp.u().Norml2(), 1e-30);
    }

    // 7d. Implicit Generalized-alpha ADE-CFS-PML waveguide reflection R < 1e-3 AND Tet10 PML HRZ positive lumping!
    double ga_pml_refl = 1.0;
    double tet10_pml_min_lumped_mass = -1.0;
    double tet10_pml_min_lumped_damp = -1.0;
    {
        const double dx = 1.0e-9;
        const int nx_pml = 120;
        const int nx_ref = 260;
        const double L_pml = 40.0 * dx;

        ElasticRegionMaterial m{};
        m.element_marker = 1u;
        m.density_kg_m3 = 5000.0;
        m.c_lab = make_isotropic_voigt(1.25e11, 0.0);
        m.crystal_rotation = {{{1, 0, 0}, {0, 1, 0}, {0, 0, 1}}};
        m.bond_m_sigma = compute_bond_m_sigma(m.crystal_rotation);
        compute_effective_isotropic_params(
            m.c_lab, m.density_kg_m3,
            m.lambda_eff_pa, m.mu_eff_pa, m.nu_eff, m.c_l_m_s, m.c_t_m_s);

        std::vector<fullmag_fem_mech_bc_desc_v1> bcs(4);
        bcs[0].facet_marker = (1u << 2u); bcs[0].bc_kind = kFemMechBcSlipNormal;
        bcs[1].facet_marker = (1u << 3u); bcs[1].bc_kind = kFemMechBcSlipNormal;
        bcs[2].facet_marker = (1u << 4u); bcs[2].bc_kind = kFemMechBcSlipNormal;
        bcs[3].facet_marker = (1u << 5u); bcs[3].bc_kind = kFemMechBcSlipNormal;

        FemMeshRuntimeState wg = build_hex8_box_state(nx_pml, 1, 1, 0.0, 0.0, 0.0, nx_pml * dx, dx, dx);
        MechanicalSubMeshSpace sp;
        if (!sp.build_from_parent(wg, {1u}, {}, 1, error)) return false;
        FemElasticOperators op;
        if (!op.initialize(sp, {m}, {}, false, false, error)) return false;
        MechanicalConstraintSet cs{};
        if (!sp.resolve_boundary_conditions(op.u_fespace(), bcs, cs, error)) return false;
        if (!op.assemble_base_matrices(error)) return false;

        AdeCfsPmlConfig pml_cfg{};
        pml_cfg.enabled = true;
        pml_cfg.face_mask = (1u << 1u);
        pml_cfg.thickness_m = L_pml;
        pml_cfg.polynomial_order = 3.0;
        pml_cfg.d_max_per_s = 4.0 * m.c_l_m_s * std::log(1.0e6) / (2.0 * L_pml);
        pml_cfg.kappa_max = 1.0;
        pml_cfg.alpha_cfs_max_per_s = 0.05 * pml_cfg.d_max_per_s;
        AdeCfsPmlState pml;
        if (!pml.initialize(sp, op, pml_cfg, error)) return false;
        if (!pml.assemble_pml_mass_and_damping_corrections(
                const_cast<mfem::SparseMatrix &>(op.mass_matrix()),
                const_cast<mfem::SparseMatrix &>(op.damping_matrix()),
                const_cast<mfem::Vector &>(op.lumped_mass()),
                const_cast<mfem::Vector &>(op.lumped_damping()),
                error)) return false;

        AcousticDriveRuntimeSpec pulse{};
        pulse.kind = kFemAcousticDriveHarmonicTraction;
        pulse.face_selector_mask = (1u << 0u);
        pulse.amplitude_pa = {1.0e6, 0.0, 0.0};
        pulse.frequency_hz = 0.0;
        pulse.pulse_duration_s = 2.5e-12;
        pulse.t0_s = 7.5e-12;
        AcousticDriveAssembler drv;
        if (!drv.configure(sp, op, {pulse}, error)) return false;

        FemMechanicalSolverPolicy pol{};
        pol.resolved_kind = FemMechanicalCpuSolverKind::HyprePcgBoomerAmgElasticity;
        pol.use_amg_elasticity_options = true;
        pol.rtol = 1e-11;
        GeneralizedAlphaStepper stp;
        if (!stp.initialize(sp, op, cs, pol, kFemMechSchemeGeneralizedAlpha, 0.9,
                            &drv, &pml, nullptr, error)) return false;
        if (!stp.initialize_acceleration(0.0, nullptr, 0u, nullptr, error)) return false;

        FemMeshRuntimeState wg_ref = build_hex8_box_state(nx_ref, 1, 1, 0.0, 0.0, 0.0, nx_ref * dx, dx, dx);
        MechanicalSubMeshSpace sp_ref;
        if (!sp_ref.build_from_parent(wg_ref, {1u}, {}, 1, error)) return false;
        FemElasticOperators op_ref;
        if (!op_ref.initialize(sp_ref, {m}, {}, false, false, error)) return false;
        MechanicalConstraintSet cs_ref{};
        if (!sp_ref.resolve_boundary_conditions(op_ref.u_fespace(), bcs, cs_ref, error)) return false;
        if (!op_ref.assemble_base_matrices(error)) return false;
        AcousticDriveAssembler drv_ref;
        if (!drv_ref.configure(sp_ref, op_ref, {pulse}, error)) return false;
        GeneralizedAlphaStepper stp_ref;
        if (!stp_ref.initialize(sp_ref, op_ref, cs_ref, pol, kFemMechSchemeGeneralizedAlpha, 0.9,
                                &drv_ref, nullptr, nullptr, error)) return false;
        if (!stp_ref.initialize_acceleration(0.0, nullptr, 0u, nullptr, error)) return false;

        int probe_dof = -1, probe_dof_ref = -1;
        for (uint32_t mv = 0; mv < sp.n_mech_vertices; ++mv) {
            const double *x = sp.submesh->GetVertex(static_cast<int>(mv));
            if (std::abs(x[0] - 60.0 * dx) < 0.25 * dx &&
                std::abs(x[1]) < 0.25 * dx && std::abs(x[2]) < 0.25 * dx) {
                probe_dof = op.u_fespace().DofToVDof(static_cast<int>(mv), 0);
                break;
            }
        }
        for (uint32_t mv = 0; mv < sp_ref.n_mech_vertices; ++mv) {
            const double *x = sp_ref.submesh->GetVertex(static_cast<int>(mv));
            if (std::abs(x[0] - 60.0 * dx) < 0.25 * dx &&
                std::abs(x[1]) < 0.25 * dx && std::abs(x[2]) < 0.25 * dx) {
                probe_dof_ref = op_ref.u_fespace().DofToVDof(static_cast<int>(mv), 0);
                break;
            }
        }
        // Implicit Generalized-alpha runs with dt ~ 1.0 * dt_CFL (much larger than explicit!)
        const double dt = 0.20e-12;
        const int n_steps = 240; // 48 ps
        double max_inc_v = 0.0, max_refl_v = 0.0;
        ElastodynamicsStepDiagnostics sd{}, sd_ref{};
        for (int k = 1; k <= n_steps; ++k) {
            const double t = k * dt;
            if (!stp.advance_step(t, dt, nullptr, 0u, nullptr, sd, error)) return false;
            if (!stp_ref.advance_step(t, dt, nullptr, 0u, nullptr, sd_ref, error)) return false;
            max_inc_v = std::max(max_inc_v, std::abs(stp_ref.v()(probe_dof_ref)));
            max_refl_v = std::max(max_refl_v, std::abs(stp.v()(probe_dof) - stp_ref.v()(probe_dof_ref)));
        }
        ga_pml_refl = max_refl_v / std::max(max_inc_v, 1e-30);

        // Tet10 (fe_order = 2) PML positive HRZ lumping check!
        FemMeshRuntimeState tet_box = build_tet4_box_state(2, 2, 2, 0.0, 0.0, 0.0, 20e-9, 20e-9, 20e-9);
        MechanicalSubMeshSpace sp2;
        if (!sp2.build_from_parent(tet_box, {1u}, {}, 2, error)) return false;
        FemElasticOperators op2;
        if (!op2.initialize(sp2, {m}, {}, false, true, error)) return false;
        if (!op2.assemble_base_matrices(error)) return false;
        AdeCfsPmlConfig pml2_cfg{};
        pml2_cfg.enabled = true;
        pml2_cfg.face_mask = (1u << 1u);
        pml2_cfg.thickness_m = 10e-9;
        pml2_cfg.polynomial_order = 2.0;
        pml2_cfg.d_max_per_s = 1.0e12;
        pml2_cfg.kappa_max = 2.0;
        pml2_cfg.alpha_cfs_max_per_s = 1.0e10;
        AdeCfsPmlState pml2;
        if (!pml2.initialize(sp2, op2, pml2_cfg, error)) return false;
        if (!pml2.assemble_pml_mass_and_damping_corrections(
                const_cast<mfem::SparseMatrix &>(op2.mass_matrix()),
                const_cast<mfem::SparseMatrix &>(op2.damping_matrix()),
                const_cast<mfem::Vector &>(op2.lumped_mass()),
                const_cast<mfem::Vector &>(op2.lumped_damping()),
                error)) return false;
        tet10_pml_min_lumped_mass = op2.lumped_mass().Min();
        tet10_pml_min_lumped_damp = op2.lumped_damping().Min();
    }

    // 7e. Prism6 MITC6/ANS + EAS-1 Kelvin-Voigt FDT covariance parity!
    double prism6_kv_fdt_rel_err = 1.0;
    {
        FemMeshRuntimeState pbox = build_prism6_box_state(1, 1, 1, 0.0, 0.0, 0.0, 10e-9, 10e-9, 5e-9);
        MechanicalSubMeshSpace sp;
        if (!sp.build_from_parent(pbox, {1u}, {}, 1, error)) return false;

        ElasticRegionMaterial mat{};
        mat.element_marker = 1u;
        mat.density_kg_m3 = 7800.0;
        mat.c_lab = make_isotropic_voigt(2.0e11, 0.3);
        mat.eta_lab = make_isotropic_voigt(5.0e-3, 0.35);
        mat.has_kelvin_voigt = true;
        mat.crystal_rotation = {{{1, 0, 0}, {0, 1, 0}, {0, 0, 1}}};
        mat.bond_m_sigma = compute_bond_m_sigma(mat.crystal_rotation);
        compute_effective_isotropic_params(
            mat.c_lab, mat.density_kg_m3,
            mat.lambda_eff_pa, mat.mu_eff_pa, mat.nu_eff, mat.c_l_m_s, mat.c_t_m_s);

        FemElasticOperators op;
        if (!op.initialize(sp, {mat}, {}, true, false, error)) return false; // MITC6/ANS + EAS-1 ON!
        if (!op.assemble_base_matrices(error)) return false;

        const double temp_k = 300.0;
        const double dt_s = 1.0e-13;
        QuadratureFdtLangevin fdt;
        if (!fdt.initialize(sp, op, temp_k, 987654321ull, error)) return false;

        const int n = op.n_vdofs();
        std::vector<double> emp_cov(static_cast<size_t>(n * n), 0.0);
        mfem::Vector f_th(n);
        const int n_samples = 6000;
        for (int s = 0; s < n_samples; ++s) {
            fdt.sample_thermal_force(dt_s, f_th);
            for (int i = 0; i < n; ++i) {
                const double fi = dt_s * f_th(i);
                for (int j = 0; j < n; ++j) {
                    emp_cov[static_cast<size_t>(i * n + j)] += fi * (dt_s * f_th(j));
                }
            }
        }
        for (double &v : emp_cov) {
            v /= static_cast<double>(n_samples);
        }
        const double k_b = 1.380649e-23;
        const double scale_ref = 2.0 * k_b * temp_k * dt_s;
        double diff2 = 0.0, ref2 = 0.0;
        const mfem::SparseMatrix &d_mat = op.damping_matrix();
        for (int i = 0; i < n; ++i) {
            for (int j = 0; j < n; ++j) {
                const double ref_v = scale_ref * d_mat(i, j);
                const double err_v = emp_cov[static_cast<size_t>(i * n + j)] - ref_v;
                diff2 += err_v * err_v;
                ref2 += ref_v * ref_v;
            }
        }
        prism6_kv_fdt_rel_err = std::sqrt(diff2) / std::max(std::sqrt(ref2), 1e-60);
    }

    // 7f. Strict C ABI validation guards (SO(3) non-orthogonal / det=-1, unknown bc_kind, MklPardiso, TangentPlaneImex).
    bool bad_rot_rejected = false;
    bool det_neg_rot_rejected = false;
    bool unknown_bc_rejected = false;
    bool mkl_pardiso_rejected = false;
    bool tangent_imex_rejected = false;
    {
        fullmag_fem_elastic_region_desc_v1 rd{};
        rd.cell_marker = 1u;
        rd.density_kg_per_m3 = 7800.0;
        const Mat6 c_iso = make_isotropic_voigt(2e11, 0.3);
        int idx = 0;
        for (int i = 0; i < 6; ++i) {
            for (int j = i; j < 6; ++j) {
                rd.c_voigt_upper_pa[idx++] = c_iso[i][j];
            }
        }
        // Non-orthogonal R
        rd.crystal_rotation_row_major[0] = 2.0;
        rd.crystal_rotation_row_major[4] = 1.0;
        rd.crystal_rotation_row_major[8] = 1.0;
        ElasticRegionMaterial m_out{};
        std::string v_err;
        bad_rot_rejected = !import_elastic_region_material(
            rd, false, 0.0, 0.0, 0.0, {0, 0, 1}, 0.0, m_out, v_err);
        // Reflection det(R) = -1
        rd.crystal_rotation_row_major[0] = -1.0;
        det_neg_rot_rejected = !import_elastic_region_material(
            rd, false, 0.0, 0.0, 0.0, {0, 0, 1}, 0.0, m_out, v_err);

        FemMeshRuntimeState b1 = build_hex8_box_state(1, 1, 1, 0, 0, 0, 10e-9, 10e-9, 10e-9);
        MechanicalSubMeshSpace sp1;
        sp1.build_from_parent(b1, {1u}, {}, 1, v_err);
        ElasticRegionMaterial m_ok{};
        rd.crystal_rotation_row_major[0] = 1.0;
        import_elastic_region_material(rd, false, 0.0, 0.0, 0.0, {0, 0, 1}, 0.0, m_ok, v_err);
        FemElasticOperators op1;
        op1.initialize(sp1, {m_ok}, {}, false, false, v_err);
        fullmag_fem_mech_bc_desc_v1 bad_bc{};
        bad_bc.facet_marker = (1u << 0u);
        bad_bc.bc_kind = 99u;
        MechanicalConstraintSet cs1{};
        unknown_bc_rejected = !sp1.resolve_boundary_conditions(op1.u_fespace(), {bad_bc}, cs1, v_err);

        FemMechanicalSolverPolicy pol{};
        mkl_pardiso_rejected = !resolve_fem_mechanical_cpu_solver_policy(
            kFemMechModeQuasistatic, kFemMechSchemeQuasistatic, kFemMechSolverMklPardiso, false, 300, pol, v_err);
        tangent_imex_rejected = !resolve_fem_mechanical_cpu_solver_policy(
            kFemMechModeElastodynamic, kFemMechSchemeTangentPlaneImex, kFemMechSolverAuto, false, 300, pol, v_err);
    }

    std::ostringstream oss;
    oss << std::setprecision(16)
        << "{"
        << "\"ok\":true,"
        << "\"primal_dual_exact_rel_err\":" << pd_exact_rel_err << ","
        << "\"primal_dual_inexact_rel_err\":" << pd_inexact_rel_err << ","
        << "\"hypre_floating_iters\":" << hypre_float_iters << ","
        << "\"hypre_floating_rel_res\":" << hypre_float_res << ","
        << "\"hypre_floating_rbm_orth\":" << hypre_float_rbm_orth << ","
        << "\"hypre_floating_strain_err\":" << hypre_float_strain_err << ","
        << "\"hypre_roller_iters\":" << hypre_roller_iters << ","
        << "\"hypre_roller_rel_res\":" << hypre_roller_res << ","
        << "\"oblique_qs_normal_leak\":" << oblique_qs_normal_leak << ","
        << "\"oblique_qs_tangent_norm\":" << oblique_qs_tangent_norm << ","
        << "\"oblique_dyn_normal_leak\":" << oblique_dyn_normal_leak << ","
        << "\"ga_pml_reflection\":" << ga_pml_refl << ","
        << "\"tet10_pml_min_lumped_mass\":" << tet10_pml_min_lumped_mass << ","
        << "\"tet10_pml_min_lumped_damp\":" << tet10_pml_min_lumped_damp << ","
        << "\"prism6_kv_fdt_rel_err\":" << prism6_kv_fdt_rel_err << ","
        << "\"bad_rot_rejected\":" << (bad_rot_rejected ? "true" : "false") << ","
        << "\"det_neg_rot_rejected\":" << (det_neg_rot_rejected ? "true" : "false") << ","
        << "\"unknown_bc_rejected\":" << (unknown_bc_rejected ? "true" : "false") << ","
        << "\"mkl_pardiso_rejected\":" << (mkl_pardiso_rejected ? "true" : "false") << ","
        << "\"tangent_imex_rejected\":" << (tangent_imex_rejected ? "true" : "false")
        << "}";
    out_json = oss.str();
    return true;
}

#endif // FULLMAG_HAS_MFEM_STACK

} // namespace

bool configure_cpu_mechanics_from_abi(
    Context &ctx,
    const fullmag_fem_mechanics_desc_v1 &desc,
    const fullmag_fem_mechanics_ext_v1 *ext_opt,
    std::string &error)
{
    error.clear();
#if !FULLMAG_HAS_MFEM_STACK
    (void)ctx;
    (void)desc;
    (void)ext_opt;
    error = "FEM CPU bidirectional mechanics requires MFEM stack";
    return false;
#else
    if (desc.abi_version != FULLMAG_FEM_MECHANICS_DESC_V1_ABI_VERSION ||
        desc.struct_size != sizeof(fullmag_fem_mechanics_desc_v1)) {
        error = "FEM mechanics descriptor ABI version/size mismatch";
        return false;
    }
    if (ext_opt != nullptr) {
        const uint32_t min_ext_size = static_cast<uint32_t>(
            offsetof(fullmag_fem_mechanics_ext_v1, load_count) + sizeof(uint64_t));
        if (ext_opt->abi_version != FULLMAG_FEM_MECHANICS_EXT_V1_ABI_VERSION ||
            ext_opt->struct_size < min_ext_size) {
            error = "FEM mechanics extension descriptor ABI version/size mismatch";
            return false;
        }
    }

    const bool gpu_requested = mfem_device_requests_gpu(ctx);
    FemMechanicalSolverPolicy policy{};
    if (!resolve_fem_mechanical_cpu_solver_policy(
            desc.mode,
            desc.time_scheme,
            desc.linear_solver_policy,
            gpu_requested,
            static_cast<uint64_t>(ctx.mesh.n_nodes) * 3u,
            policy,
            error)) {
        return false;
    }

    if (desc.region_count == 0u || desc.regions == nullptr) {
        error = "FEM mechanics configuration requires at least one elastic region";
        return false;
    }

    auto rt = std::make_unique<FemCpuMechanicsRuntime>();
    rt->mode = desc.mode;
    rt->time_scheme = desc.time_scheme;
    rt->strong_coupling_corrector = (desc.strong_coupling_corrector != 0u);

    const double default_ms = ctx.material_fields.material.saturation_magnetisation;
    const double default_ku1 = ctx.anisotropy.uniaxial_enabled ? ctx.anisotropy.uniaxial_Ku : 0.0;
    const double default_ku2 = ctx.anisotropy.uniaxial_enabled ? ctx.anisotropy.uniaxial_Ku2 : 0.0;
    const Vec3 default_ea{
        ctx.anisotropy.uniaxial_axis[0],
        ctx.anisotropy.uniaxial_axis[1],
        ctx.anisotropy.uniaxial_axis[2],
    };
    const double default_kc1 = ctx.anisotropy.cubic_enabled ? ctx.anisotropy.cubic_Kc1 : 0.0;

    // Infer magnetic markers from ctx.mesh.magnetic_element_mask.
    std::set<uint32_t> ctx_mag_markers;
    for (size_t e = 0; e < ctx.mesh.cell_markers.size() && e < ctx.mesh.magnetic_element_mask.size(); ++e) {
        if (ctx.mesh.magnetic_element_mask[e] != 0u && ctx.mesh.cell_markers[e] != 0u) {
            ctx_mag_markers.insert(ctx.mesh.cell_markers[e]);
        }
    }

    std::vector<uint32_t> mech_markers;
    std::set<uint32_t> fm_markers;
    rt->materials.reserve(static_cast<size_t>(desc.region_count));
    for (uint64_t i = 0; i < desc.region_count; ++i) {
        const auto &rd = desc.regions[i];
        const bool has_b = (rd.b_mel_constants_pa[0] != 0.0 || rd.b_mel_constants_pa[1] != 0.0 ||
                            rd.b_mel_constants_pa[2] != 0.0 || rd.b_mel_constants_pa[3] != 0.0);
        const bool is_fm = (ctx_mag_markers.find(rd.cell_marker) != ctx_mag_markers.end()) ||
                           has_b || (rd.include_lattice_rotation != 0u);
        ElasticRegionMaterial mat{};
        if (!import_elastic_region_material(
                rd,
                is_fm,
                default_ms,
                default_ku1,
                default_ku2,
                default_ea,
                default_kc1,
                mat,
                error)) {
            return false;
        }
        mech_markers.push_back(mat.element_marker);
        if (mat.is_ferromagnet) {
            fm_markers.insert(mat.element_marker);
        }
        rt->materials.push_back(std::move(mat));
    }

    // Apply optional SpongeAbl profiles from ext_opt onto matching ElasticRegionMaterial(s).
    if (ext_opt != nullptr && ext_opt->sponge_abl_count > 0u && ext_opt->sponge_abls != nullptr) {
        for (uint64_t i = 0; i < ext_opt->sponge_abl_count; ++i) {
            const auto &sab = ext_opt->sponge_abls[i];
            if (!std::isfinite(sab.thickness_m) || !(sab.thickness_m > 0.0) ||
                !std::isfinite(sab.max_damping_per_s) || sab.max_damping_per_s < 0.0 ||
                !std::isfinite(sab.exponent) || !(sab.exponent > 0.0) ||
                sab.face_mask == 0u) {
                error = "FEM SpongeAbl descriptor has invalid thickness, damping, exponent, or face_mask";
                return false;
            }
            ElasticRegionMaterial::SpongeAblProfile prof{};
            prof.eta_max_per_s = sab.max_damping_per_s;
            prof.thickness_m = sab.thickness_m;
            prof.exponent = sab.exponent;
            prof.face_mask = sab.face_mask & 0x3fu;
            prof.use_global_bbox = (sab.region_marker == 0u);

            bool matched_any = false;
            for (auto &mat : rt->materials) {
                if (sab.region_marker == 0u || mat.element_marker == sab.region_marker) {
                    mat.sponge_abls.push_back(prof);
                    matched_any = true;
                }
            }
            if (!matched_any) {
                error = "FEM SpongeAbl targets unknown region_marker=" +
                        std::to_string(sab.region_marker);
                return false;
            }
        }
    }

    const int disp_order = (desc.displacement_order >= 1u && desc.displacement_order <= 2u)
        ? static_cast<int>(desc.displacement_order)
        : 1;
    if (!rt->mesh_space.build_from_parent(
            ctx.mesh, mech_markers, fm_markers, disp_order, error)) {
        return false;
    }

    // Re-evaluate solver policy with exact mechanical DOF count on SubMesh.
    if (!resolve_fem_mechanical_cpu_solver_policy(
            desc.mode,
            desc.time_scheme,
            desc.linear_solver_policy,
            gpu_requested,
            static_cast<uint64_t>(rt->mesh_space.n_mech_vertices) * 3u,
            rt->solver_policy,
            error)) {
        return false;
    }
    if (std::isfinite(desc.mech_rel_tol) && desc.mech_rel_tol > 0.0) {
        rt->solver_policy.rtol = desc.mech_rel_tol;
    }

    std::vector<fullmag_fem_mech_bc_desc_v1> bc_vec;
    if (desc.boundary_condition_count > 0u && desc.boundary_conditions != nullptr) {
        bc_vec.assign(desc.boundary_conditions, desc.boundary_conditions + desc.boundary_condition_count);
    }

    // Honor authored MITC6/ANS+EAS-1 and B-bar/SRI flags when provided via ext_opt.
    const bool use_mitc6 = (ext_opt != nullptr) ? (ext_opt->use_mitc6_ans_eas != 0u) : (disp_order == 1);
    const bool use_bbar = (ext_opt != nullptr) ? (ext_opt->use_b_bar_sri != 0u) : true;

    // Attach spatially varying magnetic material fields (Ms, Ku1, Ku2, Kc1, easy_axis) from Context!
    SpatialMagneticFieldViews spatial_views{};
    if (!ctx.material_fields.Ms_field.empty()) {
        spatial_views.ms_node = ctx.material_fields.Ms_field.data();
        spatial_views.ms_node_len = static_cast<uint32_t>(ctx.material_fields.Ms_field.size());
    }
    if (!ctx.material_fields.Ms_element_field.empty()) {
        spatial_views.ms_elem = ctx.material_fields.Ms_element_field.data();
        spatial_views.ms_elem_len = static_cast<uint32_t>(ctx.material_fields.Ms_element_field.size());
    }
    if (!ctx.material_fields.Ku_field.empty()) {
        spatial_views.ku1_node = ctx.material_fields.Ku_field.data();
        spatial_views.ku1_node_len = static_cast<uint32_t>(ctx.material_fields.Ku_field.size());
    }
    if (!ctx.material_fields.Ku2_field.empty()) {
        spatial_views.ku2_node = ctx.material_fields.Ku2_field.data();
        spatial_views.ku2_node_len = static_cast<uint32_t>(ctx.material_fields.Ku2_field.size());
    }
    if (!ctx.material_fields.Kc1_field.empty()) {
        spatial_views.kc1_node = ctx.material_fields.Kc1_field.data();
        spatial_views.kc1_node_len = static_cast<uint32_t>(ctx.material_fields.Kc1_field.size());
    }
    if (!ctx.anisotropy.uniaxial_axis_x_field.empty() &&
        ctx.anisotropy.uniaxial_axis_x_field.size() == ctx.anisotropy.uniaxial_axis_y_field.size() &&
        ctx.anisotropy.uniaxial_axis_x_field.size() == ctx.anisotropy.uniaxial_axis_z_field.size()) {
        spatial_views.ea_x_node = ctx.anisotropy.uniaxial_axis_x_field.data();
        spatial_views.ea_y_node = ctx.anisotropy.uniaxial_axis_y_field.data();
        spatial_views.ea_z_node = ctx.anisotropy.uniaxial_axis_z_field.data();
        spatial_views.ea_node_len = static_cast<uint32_t>(ctx.anisotropy.uniaxial_axis_x_field.size());
    }

    // First initialize operators to create u_fespace, then resolve BCs onto u_fespace, then assemble matrices!
    if (!rt->operators.initialize(
            rt->mesh_space,
            rt->materials,
            MechanicalConstraintSet{},
            use_mitc6,
            use_bbar,
            error)) {
        return false;
    }
    if (!rt->mesh_space.resolve_boundary_conditions(
            rt->operators.u_fespace(), bc_vec, rt->constraints, error)) {
        return false;
    }
    if (!rt->operators.initialize(
            rt->mesh_space,
            rt->materials,
            rt->constraints,
            use_mitc6,
            use_bbar,
            error)) {
        return false;
    }
    rt->operators.set_spatial_magnetic_fields(spatial_views);
    if (!rt->operators.assemble_base_matrices(error)) {
        return false;
    }

    // Configure acoustic drives (IDT, Harmonic traction, Thomsen laser), drive envelopes,
    // static mechanical loads (BodyForce, PrescribedStress), and any bc_kind==3 traction BCs.
    std::vector<AcousticDriveRuntimeSpec> drive_specs;
    if (desc.acoustic_drive_count > 0u && desc.acoustic_drives != nullptr) {
        drive_specs.reserve(static_cast<size_t>(desc.acoustic_drive_count));
        for (uint64_t i = 0; i < desc.acoustic_drive_count; ++i) {
            AcousticDriveRuntimeSpec ds{};
            if (!AcousticDriveRuntimeSpec::from_abi(desc.acoustic_drives[i], ds, error)) {
                return false;
            }
            drive_specs.push_back(std::move(ds));
        }
    }
    if (ext_opt != nullptr && ext_opt->drive_envelope_count > 0u && ext_opt->drive_envelopes != nullptr) {
        for (uint64_t i = 0; i < ext_opt->drive_envelope_count; ++i) {
            const auto &env_desc = ext_opt->drive_envelopes[i];
            if (env_desc.drive_index >= drive_specs.size()) {
                error = "FEM drive envelope drive_index out of range";
                return false;
            }
            DriveEnvelopeRuntimeSpec env_rt{};
            if (!DriveEnvelopeRuntimeSpec::from_abi(env_desc, env_rt, error)) {
                return false;
            }
            drive_specs[env_desc.drive_index].envelope = std::move(env_rt);
        }
    }
    for (const auto &bc : bc_vec) {
        if (bc.bc_kind == kFemMechBcTractionDrive) {
            AcousticDriveRuntimeSpec ds{};
            ds.kind = kFemAcousticDriveHarmonicTraction;
            ds.face_selector_mask = bc.facet_marker & 0x7fu;
            ds.region_marker = (bc.facet_marker >> 16u) & 0xffffu;
            ds.amplitude_pa = {bc.value_xyz[0], bc.value_xyz[1], bc.value_xyz[2]};
            drive_specs.push_back(std::move(ds));
        }
    }
    std::vector<MechanicalLoadRuntimeSpec> load_specs;
    if (ext_opt != nullptr && ext_opt->load_count > 0u && ext_opt->loads != nullptr) {
        load_specs.reserve(static_cast<size_t>(ext_opt->load_count));
        for (uint64_t i = 0; i < ext_opt->load_count; ++i) {
            MechanicalLoadRuntimeSpec ls{};
            if (!MechanicalLoadRuntimeSpec::from_abi(ext_opt->loads[i], ls, error)) {
                return false;
            }
            load_specs.push_back(ls);
        }
    }
    if (!rt->drives.configure(rt->mesh_space, rt->operators, drive_specs, load_specs, error)) {
        return false;
    }

    // Configure displacement-form ADE-CFS-PML if any PML BC is present.
    AdeCfsPmlConfig pml_cfg{};
    double max_c_l = 0.0;
    for (const auto &m : rt->materials) {
        max_c_l = std::max(max_c_l, m.c_l_m_s);
    }
    for (const auto &bc : bc_vec) {
        if (bc.bc_kind == kFemMechBcAdeCfsPml) {
            pml_cfg.enabled = true;
            pml_cfg.face_mask |= (bc.facet_marker & 0x7fu);
            const double w = (bc.pml_width_m > 0.0) ? bc.pml_width_m : 10e-9;
            pml_cfg.thickness_m = std::max(pml_cfg.thickness_m, w);
            const double r0 = (bc.pml_target_reflection > 0.0 && bc.pml_target_reflection < 1.0)
                ? bc.pml_target_reflection
                : 1e-6;
            const double d_max = 4.0 * std::max(max_c_l, 1000.0) * (-std::log(r0)) / (2.0 * w);
            pml_cfg.d_max_per_s = std::max(pml_cfg.d_max_per_s, d_max);
            pml_cfg.kappa_max = 1.0;
            pml_cfg.alpha_cfs_max_per_s = std::max(
                pml_cfg.alpha_cfs_max_per_s,
                (bc.pml_f0_hz > 0.0) ? (2.0 * kPi * bc.pml_f0_hz) : (0.05 * d_max));
        }
    }
    if (!rt->pml_state.initialize(rt->mesh_space, rt->operators, pml_cfg, error)) {
        return false;
    }
    if (rt->pml_state.is_enabled()) {
        if (!rt->pml_state.assemble_pml_mass_and_damping_corrections(
                const_cast<mfem::SparseMatrix &>(rt->operators.mass_matrix()),
                const_cast<mfem::SparseMatrix &>(rt->operators.damping_matrix()),
                const_cast<mfem::Vector &>(rt->operators.lumped_mass()),
                const_cast<mfem::Vector &>(rt->operators.lumped_damping()),
                error)) {
            return false;
        }
    }

    // Configure quadrature-point FDT Langevin thermal noise if T > 0.
    if (!rt->fdt_noise.initialize(
            rt->mesh_space,
            rt->operators,
            desc.thermal_temperature_k,
            desc.thermal_rng_seed,
            error)) {
        return false;
    }

    const int n_vdofs = rt->operators.n_vdofs();
    rt->u_curr.SetSize(n_vdofs);
    rt->v_curr.SetSize(n_vdofs);
    rt->f_curr.SetSize(n_vdofs);
    rt->u_curr = 0.0;
    rt->v_curr = 0.0;
    rt->f_curr = 0.0;

    std::vector<double> m_soa;
    aos_to_soa(ctx.state.m_xyz, m_soa);

    if (rt->mode == kFemMechModeQuasistatic) {
        if (!rt->quasistatic_solver.initialize(
                rt->mesh_space, rt->operators, rt->constraints, rt->solver_policy, error)) {
            return false;
        }
        mfem::Vector f_ext(n_vdofs);
        f_ext = 0.0;
        if (rt->drives.has_drives()) {
            if (!rt->drives.add_drive_forces(ctx.state.current_time, f_ext, error)) {
                return false;
            }
        }
        QuasistaticSolveDiagnostics diag{};
        if (!rt->quasistatic_solver.solve_equilibrium(
                m_soa.data(), ctx.mesh.n_nodes,
                rt->drives.has_drives() ? &f_ext : nullptr,
                rt->u_curr, rt->f_curr, diag, error)) {
            return false;
        }
        rt->e_el_j = diag.e_el_j;
        rt->e_kin_el_j = 0.0;
        rt->elastic_residual_norm = diag.relative_residual;
        rt->max_pcg_iters = std::max(
            rt->max_pcg_iters, static_cast<uint32_t>(std::max(0, diag.linear_iterations)));
    } else if (rt->mode == kFemMechModeElastodynamic) {
        double rho_inf = 0.8;
        if (ext_opt != nullptr && ext_opt->has_explicit_rho_inf != 0u) {
            if (!std::isfinite(desc.rho_inf) || desc.rho_inf < 0.0 || desc.rho_inf > 1.0) {
                error = "FEM Generalized-alpha rho_inf must be finite and lie in [0.0, 1.0]";
                return false;
            }
            rho_inf = desc.rho_inf; // Preserves valid maximum numerical damping rho_inf == 0.0!
        } else {
            if (!std::isfinite(desc.rho_inf) || desc.rho_inf < 0.0 || desc.rho_inf > 1.0) {
                error = "FEM Generalized-alpha rho_inf must be finite and lie in [0.0, 1.0]";
                return false;
            }
            rho_inf = (desc.rho_inf > 0.0) ? desc.rho_inf : 1.0;
        }
        const uint32_t scheme = rt->time_scheme;
        if (!rt->dynamic_stepper.initialize(
                rt->mesh_space,
                rt->operators,
                rt->constraints,
                rt->solver_policy,
                scheme,
                rho_inf,
                &rt->drives,
                &rt->pml_state,
                &rt->fdt_noise,
                error)) {
            return false;
        }
        if (!rt->dynamic_stepper.initialize_acceleration(
                ctx.state.current_time, m_soa.data(), ctx.mesh.n_nodes, nullptr, error)) {
            return false;
        }
        rt->u_curr = rt->dynamic_stepper.u();
        rt->v_curr = rt->dynamic_stepper.v();
        rt->e_el_j = rt->operators.compute_elastic_energy(rt->u_curr);
        rt->e_kin_el_j = rt->operators.compute_kinetic_energy(rt->v_curr, rt->dynamic_stepper.is_explicit());
        rt->dt_refactor_count = rt->dynamic_stepper.dt_refactor_count();
    }

    rt->active = true;
    destroy_cpu_mechanics_runtime(ctx);
    ctx.cpu_mechanics = rt.release();

    // Populate initial H_mel and energy on Context.
    std::vector<double> h_scratch(ctx.state.m_xyz.size(), 0.0);
    if (!evaluate_cpu_mechanics_h_mel(
            ctx, ctx.state.m_xyz, ctx.state.current_time, h_scratch, error)) {
        destroy_cpu_mechanics_runtime(ctx);
        return false;
    }
    return true;
#endif
}

void destroy_cpu_mechanics_runtime(Context &ctx) {
    delete ctx.cpu_mechanics;
    ctx.cpu_mechanics = nullptr;
}

bool evaluate_cpu_mechanics_h_mel(
    Context &ctx,
    const std::vector<double> &m_aos,
    double evaluation_time_s,
    std::vector<double> &h_eff_aos,
    std::string &error)
{
    error.clear();
#if !FULLMAG_HAS_MFEM_STACK
    (void)ctx;
    (void)m_aos;
    (void)evaluation_time_s;
    (void)h_eff_aos;
    return true;
#else
    if (ctx.cpu_mechanics == nullptr || !ctx.cpu_mechanics->active) {
        return true;
    }
    auto &rt = *ctx.cpu_mechanics;
    const uint32_t n_nodes = ctx.mesh.n_nodes;
    if (m_aos.size() != 3u * static_cast<size_t>(n_nodes)) {
        error = "evaluate_cpu_mechanics_h_mel: magnetization buffer size mismatch";
        return false;
    }

    std::vector<double> m_soa;
    aos_to_soa(m_aos, m_soa);

    const mfem::Vector *u_eval = &rt.u_curr;
    if (rt.mode == kFemMechModeQuasistatic) {
        mfem::Vector f_ext(rt.operators.n_vdofs());
        f_ext = 0.0;
        if (rt.drives.has_drives()) {
            if (!rt.drives.add_drive_forces(evaluation_time_s, f_ext, error)) {
                return false;
            }
        }
        QuasistaticSolveDiagnostics diag{};
        if (!rt.quasistatic_solver.solve_equilibrium(
                m_soa.data(), n_nodes,
                rt.drives.has_drives() ? &f_ext : nullptr,
                rt.u_curr, rt.f_curr, diag, error)) {
            return false;
        }
        rt.e_el_j = diag.e_el_j;
        rt.e_kin_el_j = 0.0;
        rt.elastic_residual_norm = diag.relative_residual;
        rt.max_pcg_iters = std::max(
            rt.max_pcg_iters, static_cast<uint32_t>(std::max(0, diag.linear_iterations)));
        u_eval = &rt.u_curr;
    } else if (rt.mode == kFemMechModeElastodynamic) {
        if (rt.has_stage_u_override) {
            u_eval = &rt.u_stage_override;
        } else {
            rt.u_curr = rt.dynamic_stepper.u();
            rt.v_curr = rt.dynamic_stepper.v();
            u_eval = &rt.u_curr;
        }
        rt.e_el_j = rt.operators.compute_elastic_energy(*u_eval);
        rt.e_kin_el_j = rt.operators.compute_kinetic_energy(
            rt.dynamic_stepper.v(), rt.dynamic_stepper.is_explicit());
    }

    std::vector<double> h_mel_soa(3u * static_cast<size_t>(n_nodes), 0.0);
    double e_mel_j = 0.0;
    if (!rt.operators.project_adjoint_h_mel(
            m_soa.data(),
            n_nodes,
            parent_volumes_for_ctx(ctx),
            *u_eval,
            h_mel_soa.data(),
            e_mel_j,
            error)) {
        return false;
    }

    rt.e_mel_j = e_mel_j;
    ctx.magnetoelastic.energy_joules = e_mel_j;
    soa_to_aos(h_mel_soa, ctx.magnetoelastic.h_xyz);

    const size_t count = std::min(h_eff_aos.size(), ctx.magnetoelastic.h_xyz.size());
    for (size_t i = 0; i < count; ++i) {
        h_eff_aos[i] += ctx.magnetoelastic.h_xyz[i];
    }
    return true;
#endif
}

bool compute_cpu_mechanics_primal_dual_increment(
    Context &ctx,
    const std::vector<double> &previous_m_aos,
    const std::vector<double> &trial_m_aos,
    double &out_delta_mech_j,
    double &out_operand_abs_j,
    std::string &error)
{
    error.clear();
    out_delta_mech_j = 0.0;
    out_operand_abs_j = 0.0;
#if !FULLMAG_HAS_MFEM_STACK
    (void)ctx;
    (void)previous_m_aos;
    (void)trial_m_aos;
    return true;
#else
    if (ctx.cpu_mechanics == nullptr || !ctx.cpu_mechanics->active ||
        ctx.cpu_mechanics->mode != kFemMechModeQuasistatic) {
        return true;
    }
    auto &rt = *ctx.cpu_mechanics;
    const uint32_t n_nodes = ctx.mesh.n_nodes;
    const int n_vdofs = rt.operators.n_vdofs();
    std::vector<double> m0_soa, m1_soa;
    aos_to_soa(previous_m_aos, m0_soa);
    aos_to_soa(trial_m_aos, m1_soa);

    mfem::Vector f_ext(n_vdofs);
    f_ext = 0.0;
    if (rt.drives.has_drives()) {
        if (!rt.drives.add_drive_forces(ctx.state.current_time, f_ext, error)) {
            return false;
        }
    }

    // Solve at previous_m and trial_m WITHOUT mutating accepted rt.u_curr / rt.f_curr / rt.e_el_j!
    // Capture K_rot(m0)*u0 before solving at m1 so varying K_rot(m0) != K_rot(m1) is exact,
    // and restore K_rot(accepted_m) before returning so rejected trials have zero side effects.
    mfem::Vector u0, f0, u1, f1;
    QuasistaticSolveDiagnostics d0{}, d1{};
    if (!rt.quasistatic_solver.solve_equilibrium(
            m0_soa.data(), n_nodes, rt.drives.has_drives() ? &f_ext : nullptr, u0, f0, d0, error)) {
        return false;
    }
    const bool has_krot = (rt.operators.k_rot_matrix() != nullptr);
    mfem::Vector kr0_u0, kr1_u1;
    if (has_krot) {
        kr0_u0.SetSize(n_vdofs);
        rt.operators.k_rot_matrix()->Mult(u0, kr0_u0);
    }

    if (!rt.quasistatic_solver.solve_equilibrium(
            m1_soa.data(), n_nodes, rt.drives.has_drives() ? &f_ext : nullptr, u1, f1, d1, error)) {
        if (has_krot) {
            std::vector<double> m_acc_soa;
            aos_to_soa(ctx.state.m_xyz, m_acc_soa);
            std::string restore_err;
            rt.operators.assemble_rotational_stiffness(m_acc_soa.data(), n_nodes, restore_err);
        }
        return false;
    }
    if (has_krot) {
        kr1_u1.SetSize(n_vdofs);
        rt.operators.k_rot_matrix()->Mult(u1, kr1_u1);
    }

    out_delta_mech_j = rt.quasistatic_solver.compute_primal_dual_energy_increment(
        u0, f0, u1, f1, rt.operators.k_rot_matrix(), 0.0,
        has_krot ? &kr0_u0 : nullptr,
        has_krot ? &kr1_u1 : nullptr);
    out_operand_abs_j = std::abs(d0.e_el_j) + std::abs(d1.e_el_j);

    // Restore K_rot to the currently accepted magnetization so trial evaluations never pollute accepted state!
    if (has_krot) {
        std::vector<double> m_acc_soa;
        aos_to_soa(ctx.state.m_xyz, m_acc_soa);
        std::string restore_err;
        rt.operators.assemble_rotational_stiffness(m_acc_soa.data(), n_nodes, restore_err);
    }
    return true;
#endif
}

bool copy_cpu_mechanics_field_f64(
    Context &ctx,
    uint32_t field_kind,
    double *out_buf,
    uint64_t out_len,
    std::string &error)
{
    error.clear();
#if !FULLMAG_HAS_MFEM_STACK
    (void)ctx;
    (void)field_kind;
    (void)out_buf;
    (void)out_len;
    error = "FEM CPU mechanics field copy requires MFEM stack";
    return false;
#else
    if (ctx.cpu_mechanics == nullptr || !ctx.cpu_mechanics->active) {
        error = "FEM CPU bidirectional mechanics is not configured on this backend";
        return false;
    }
    if (out_buf == nullptr) {
        error = "FEM CPU mechanics field copy received null output buffer";
        return false;
    }
    auto &rt = *ctx.cpu_mechanics;
    std::vector<double> m_soa;
    aos_to_soa(ctx.state.m_xyz, m_soa);

    const mfem::Vector &u_cur = (rt.mode == kFemMechModeElastodynamic)
        ? rt.dynamic_stepper.u()
        : rt.u_curr;
    const mfem::Vector &v_cur = (rt.mode == kFemMechModeElastodynamic)
        ? rt.dynamic_stepper.v()
        : rt.v_curr;

    MechanicalFieldSnapshotBuffers fields{};
    if (!rt.operators.reconstruct_mechanical_fields(
            m_soa.data(),
            ctx.mesh.n_nodes,
            u_cur,
            v_cur,
            rt.mode == kFemMechModeElastodynamic && rt.dynamic_stepper.is_explicit(),
            fields,
            error)) {
        return false;
    }

    const std::vector<double> *src = nullptr;
    switch (field_kind) {
        case 0u: src = &fields.u_xyz; break;
        case 1u: src = &fields.u_dot_xyz; break;
        case 2u: src = &fields.eps_ten_6; break;
        case 3u: src = &fields.sigma_6; break;
        case 4u: src = &fields.eden_el; break;
        case 5u: src = &fields.eden_mel; break;
        case 6u: src = &fields.eden_kin_el; break;
        case 7u: src = &fields.omega_rot_3; break;
        case 8u: src = &fields.sigma_rot_3; break;
        default:
            error = "unknown FEM CPU mechanics field_kind";
            return false;
    }
    if (out_len < src->size()) {
        error = "FEM CPU mechanics output buffer is too small";
        return false;
    }
    std::copy(src->begin(), src->end(), out_buf);
    return true;
#endif
}

bool copy_cpu_mechanics_vertex_to_parent(
    const Context &ctx,
    uint32_t *out_indices,
    uint64_t out_len,
    uint64_t &out_count,
    std::string &error)
{
    error.clear();
    out_count = 0u;
#if !FULLMAG_HAS_MFEM_STACK
    (void)ctx;
    (void)out_indices;
    (void)out_len;
    error = "FEM CPU mechanics vertex map requires MFEM stack";
    return false;
#else
    if (ctx.cpu_mechanics == nullptr || !ctx.cpu_mechanics->active) {
        error = "FEM CPU bidirectional mechanics is not configured";
        return false;
    }
    const auto &map = ctx.cpu_mechanics->mesh_space.mech_vertex_to_parent;
    out_count = static_cast<uint64_t>(map.size());
    if (out_indices != nullptr) {
        if (out_len < map.size()) {
            error = "FEM CPU mechanics vertex map output buffer is too small";
            return false;
        }
        std::copy(map.begin(), map.end(), out_indices);
    }
    return true;
#endif
}

bool run_fem_cpu_mechanics_probe_json(
    const char *case_name,
    std::string &out_json,
    std::string &error)
{
    error.clear();
    out_json.clear();
#if !FULLMAG_HAS_MFEM_STACK
    (void)case_name;
    error = "fem-cpu-mechanics-probe requires MFEM stack";
    return false;
#else
    if (case_name == nullptr) {
        error = "fem-cpu-mechanics-probe case_name is null";
        return false;
    }
    const std::string name(case_name);
    if (name == "submesh_airbox_and_nonconforming") {
        return probe_submesh_airbox_and_nonconforming(out_json, error);
    }
    if (name == "patch_test_rbms_and_tet10_bbar") {
        return probe_patch_test_rbms_and_tet10_bbar(out_json, error);
    }
    if (name == "prism6_mitc6_eas1_quadrature_and_cantilever") {
        return probe_prism6_mitc6_eas1_quadrature_and_cantilever(out_json, error);
    }
    if (name == "elastodynamics_fdt_pml_drives") {
        return probe_elastodynamics_fdt_pml_drives(out_json, error);
    }
    if (name == "audit2_active_passive_bar_jump") {
        return probe_audit2_active_passive_bar_jump(out_json, error);
    }
    if (name == "audit2_b_sign_flip") {
        return probe_audit2_b_sign_flip(out_json, error);
    }
    if (name == "fix_round1_verification") {
        return probe_fix_round1_verification(out_json, error);
    }
    error = "unknown fem-cpu-mechanics-probe case: " + name;
    return false;
#endif
}

} // namespace fullmag::fem
