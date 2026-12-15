/*
 * FEM CPU bidirectional mechanics runtime controller and production-operator
 * verification probes implementation.
 */

#include "cpu/mfem/mechanics/mechanics_runtime.hpp"

#include "context.hpp"
#include "cpu/mfem/mechanics/hypre_elastic_amg_solver.hpp"
#include "cpu/mfem/mechanics/mkl_pardiso_solver.hpp"
#include "cpu/mfem/mechanics/mumps_elastic_solver.hpp"
#include "cpu/mfem/runtime/hypre_host_policy.hpp"
#include "cpu/mfem/runtime/mfem_device.hpp"
#include "cpu/mfem/runtime/mpi_init.hpp"
#if FULLMAG_HAS_CUDA_RUNTIME && defined(FULLMAG_FEM_CUDSS_ENABLED) && FULLMAG_FEM_CUDSS_ENABLED
#include "gpu/cuda/mechanics/cudss_elastic_solver.hpp"
#include <cuda_runtime.h>
#endif

#include <algorithm>
#include <array>
#include <cmath>
#include <cstddef>
#include <filesystem>
#include <iomanip>
#include <limits>
#include <map>
#include <memory>
#include <set>
#include <sstream>
#include <string>
#include <unordered_map>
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

    // The opposing z faces have overlapping bounding boxes. Only offsets below 1/2
    // have positive intersection area. Scaling the same pair to nm must preserve that result.
    for (double side : {1.0, 1.0e-8}) {
        for (double shift : {0.25, 0.5, 0.8}) {
            FemMeshRuntimeState pair{};
            pair.n_nodes = 8;
            pair.n_elements = 2;
            pair.nodes_xyz = {0,0,0, 1,0,0, 0,1,0, 0,0,-1,
                              shift,shift,0, 1+shift,shift,0, shift,1+shift,0, shift,shift,1};
            for (double &x : pair.nodes_xyz) x *= side;
            pair.cell_types = {FULLMAG_FEM_CELL_TET4, FULLMAG_FEM_CELL_TET4};
            pair.cell_nodes = {0,2,1,3, 4,5,6,7};
            pair.cell_offsets = {0,4,8};
            pair.cell_markers = {1,2};
            pair.cell_global_ordinals = {0,1};
            MechanicalSubMeshSpace pair_space;
            std::string pair_error;
            const bool accepted = pair_space.build_from_parent(pair, {1u,2u}, {1u}, 1, pair_error);
            if (accepted != (shift >= 0.5) || (!accepted && pair_error.find("non-conforming") == std::string::npos)) {
                error = "opposing triangle contact changed with scale or accepted a false overlap: " + pair_error;
                return false;
            }
        }
    }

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
bool probe_weak_rotational_curvature(std::string &error)
{
    const auto box = build_hex8_box_state(1, 1, 1, 0, 0, 0, 1e-8, 1e-8, 1e-8);
    MechanicalSubMeshSpace space;
    if (!space.build_from_parent(box, {1u}, {1u}, 1, error)) return false;
    std::vector<double> magnetization(3 * box.n_nodes, 0.0);
    std::fill(magnetization.begin() + 2 * box.n_nodes, magnetization.end(), 1.0);
    ElasticRegionMaterial material{};
    material.element_marker = 1u;
    material.is_ferromagnet = material.include_lattice_rotation = true;
    material.density_kg_m3 = 7800.0;
    material.c_lab = make_isotropic_voigt(200e9, 0.29);
    material.crystal_rotation = {{{1,0,0}, {0,1,0}, {0,0,1}}};
    material.easy_axis_lab = {1,0,0};
    for (double scale : {1.0, 1e-50}) {
        material.kc1_j_m3 = scale * 5e6;
        for (double gap : {-0.002, -2e-6, 0.0, 2e-6, 0.002}) {
            material.ku1_j_m3 = scale * (5e6 - gap);
            FemElasticOperators ops;
            if (!ops.initialize(space, {material}, {}, false, false, error) || !ops.assemble_base_matrices(error) ||
                !ops.assemble_rotational_stiffness(magnetization.data(), box.n_nodes, error)) return false;
            const bool ok = space.compute_component_rbms_and_pins(ops.u_fespace(), ops.mass_matrix(), ops.k_rot_matrix(), {}, error);
            if (gap < 0.0) {
                if (ok || error.find("negative rotational curvature") == std::string::npos) {
                    error = "CPU accepted a weak negative rotational Hessian: " + error;
                    return false;
                }
                error.clear();
            } else if (!ok || space.components.size() != 1 ||
                       space.components.front().rbm_basis_m_orthonormal.size() != (gap == 0.0 ? 5u : 4u)) {
                error = "CPU rotational gauges disagree with diag(2 Kc, 2 (Kc-Ku), 0): " + error;
                return false;
            }
        }
    }
    // Equal volumes have opposite local anisotropy torques on a common rigid rotation.
    // Their restricted form vanishes, but the internal and boundary test loads do not.
    auto pair = build_hex8_box_state(2, 1, 1, 0, 0, 0, 2e-8, 1e-8, 1e-8);
    pair.cell_markers[1] = 2;
    MechanicalSubMeshSpace pair_space;
    if (!pair_space.build_from_parent(pair, {1, 2}, {1, 2}, 1, error)) return false;
    material.kc1_j_m3 = 0.0;
    material.ku1_j_m3 = 1.0;
    material.easy_axis_lab = {0, 0, 1};
    auto other = material;
    other.element_marker = 2u;
    other.ku1_j_m3 = -material.ku1_j_m3;
    FemElasticOperators pair_ops;
    FemMechanicalSolverPolicy policy{};
    policy.resolved_kind = FemMechanicalCpuSolverKind::SparseDirectCpuFallback;
    QuasistaticMechanicsSolver solver;
    if (!pair_ops.initialize(pair_space, {material,other}, {}, false, false, error) || !pair_ops.assemble_base_matrices(error) ||
        !solver.initialize(pair_space, pair_ops, {}, policy, error)) return false;
    std::vector<double> pair_m(3 * pair.n_nodes, 0.0);
    std::fill(pair_m.begin() + 2 * pair.n_nodes, pair_m.end(), 1.0);
    mfem::Vector displacement, load;
    QuasistaticSolveDiagnostics diag{};
    if (solver.solve_equilibrium(pair_m.data(), pair.n_nodes, nullptr, displacement, load, diag, error) ||
        error.find("zero rigid curvature with nonzero stiffness action") == std::string::npos) {
        error = "CPU mechanical gauge accepted opposing local rotational torques: " + error;
        return false;
    }
    error.clear();
    return true;
}

bool probe_patch_test_rbms_and_tet10_bbar(std::string &out_json, std::string &error) {
    if (!probe_weak_rotational_curvature(error)) return false;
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
        m_adj.kc2_j_m3 = with_rotation ? 2.4e5 : 0.0;
        m_adj.kc3_j_m3 = with_rotation ? -1.6e5 : 0.0;
        m_adj.magnetic_cubic_axes = Mat3{{{0.6, -0.8, 0}, {0.8, 0.6, 0}, {0, 0, 1}}};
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

bool probe_pml_face_quadrature_coverage(const ElasticRegionMaterial &material, std::string &error)
{
    constexpr uint32_t x_minus = 1u, z_minus = 1u << 4, z_plus = 1u << 5, owner = 1u << 16;
    auto box = build_hex8_box_state(1, 1, 1, 0, 0, 0, 100, 1, 1);
    MechanicalSubMeshSpace space;
    FemElasticOperators ops;
    if (!space.build_from_parent(box, {1u}, {}, 1, error) ||
        !ops.initialize(space, {material}, {}, false, false, error)) return false;
    auto bc = [](uint32_t faces, double width) {
        fullmag_fem_mech_bc_desc_v1 value{};
        value.bc_kind = kFemMechBcAdeCfsPml;
        value.facet_marker = faces;
        value.pml_width_m = width;
        value.pml_target_reflection = 0.1;
        return value;
    };
    auto check = [&](const std::vector<fullmag_fem_mech_bc_desc_v1> &bcs, const char *missing) {
        AdeCfsPmlConfig config;
        AdeCfsPmlState pml;
        if (!resolve_ade_cfs_pml(space, {material}, bcs, config, error)) return false;
        const bool ok = pml.initialize(space, ops, config, error);
        if (missing == nullptr) return ok;
        if (ok || error.find("fem_ade_cfs_pml_unresolved_width") == std::string::npos ||
            error.find(missing) == std::string::npos) {
            error = std::string("PML probe expected an unresolved ") + missing + ", got: " + error;
            return false;
        }
        error.clear();
        return true;
    };
    const auto thin = bc(owner | z_minus, 0.01), wide = bc(owner | z_plus, 0.45);
    if (!check({wide}, nullptr) || !check({thin, wide}, "z- (owner 1)") ||
        !check({wide, thin}, "z- (owner 1)") || !check({thin}, "z- (owner 1)") ||
        !check({bc(owner | z_minus | z_plus, 0.45)}, nullptr) ||
        !check({bc(x_minus | z_plus, 0.45)}, "x- (owner 0)") ||
        !check({wide, bc(z_plus, 0.45)}, nullptr)) return false;

    // A global x- layer extends 0.01 m into material 2; only material 1 contains a sample.
    auto pair = build_hex8_box_state(2, 1, 1, 0, 0, 0, 2, 1, 1);
    pair.cell_markers[1] = 2u;
    auto second = material;
    second.element_marker = 2u;
    MechanicalSubMeshSpace pair_space;
    FemElasticOperators pair_ops;
    AdeCfsPmlConfig pair_config;
    AdeCfsPmlState pair_pml;
    return pair_space.build_from_parent(pair, {1u, 2u}, {}, 1, error) &&
        pair_ops.initialize(pair_space, {material, second}, {}, false, false, error) &&
        resolve_ade_cfs_pml(pair_space, {material, second}, {bc(x_minus, 1.01)}, pair_config, error) &&
        pair_pml.initialize(pair_space, pair_ops, pair_config, error);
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
        const double limit = stp.dt_cfl_s();
        cd_cfl_rejected = !stp.advance_step(2.0 * limit, 2.0 * limit, nullptr, 0u, nullptr, sd, err_cfl)
            && err_cfl.find("central_difference_cfl_violation") != std::string::npos
            && !stp.save_state().initialized_accel;
        // Retry the same initial state with the reported admissible step.
        cd_cfl_rejected = cd_cfl_rejected && stp.advance_step(limit, limit, nullptr, 0u, nullptr, sd, err_cfl);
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

        if (!probe_pml_face_quadrature_coverage(m, error)) return false;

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
    bool mkl_pardiso_resolved_ok = false;
    bool cudss_on_cpu_rejected = false;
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
        mkl_pardiso_resolved_ok = resolve_fem_mechanical_cpu_solver_policy(
            kFemMechModeQuasistatic, kFemMechSchemeQuasistatic, kFemMechSolverMklPardiso, false, 300, pol, v_err) &&
            (pol.resolved_kind == FemMechanicalCpuSolverKind::MklPardisoDirect);
        cudss_on_cpu_rejected = !resolve_fem_mechanical_cpu_solver_policy(
            kFemMechModeQuasistatic, kFemMechSchemeQuasistatic, kFemMechSolverCudssDirect, false, 300, pol, v_err);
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
        << "\"mkl_pardiso_resolved_ok\":" << (mkl_pardiso_resolved_ok ? "true" : "false") << ","
        << "\"cudss_on_cpu_rejected\":" << (cudss_on_cpu_rejected ? "true" : "false") << ","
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
    std::string &error,
    const fullmag_fem_mechanics_v21_ext_v1 *v21_opt,
    const fullmag_fem_mechanics_v22_ext_v1 *v22_opt,
    const fullmag_fem_mechanics_piezo_ext_v1 *piezo_opt)
{
    error.clear();
#if !FULLMAG_HAS_MFEM_STACK
    (void)ctx;
    (void)desc;
    (void)ext_opt;
    (void)v21_opt;
    (void)v22_opt;
    (void)piezo_opt;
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
        const uint32_t legacy_ext_size = static_cast<uint32_t>(
            offsetof(fullmag_fem_mechanics_ext_v1, mech_abs_tol) + sizeof(double));
        const uint32_t abl_meta_size = static_cast<uint32_t>(sizeof(fullmag_fem_mechanics_ext_v1));
        if (ext_opt->abi_version != FULLMAG_FEM_MECHANICS_EXT_V1_ABI_VERSION ||
            ext_opt->struct_size < min_ext_size || ext_opt->struct_size > abl_meta_size ||
            (ext_opt->struct_size > legacy_ext_size && ext_opt->struct_size < abl_meta_size)) {
            error = "FEM mechanics extension descriptor ABI version/size mismatch";
            return false;
        }
        if ((ext_opt->sponge_abl_count > 0u && ext_opt->sponge_abls == nullptr) ||
            (ext_opt->drive_envelope_count > 0u && ext_opt->drive_envelopes == nullptr) ||
            (ext_opt->load_count > 0u && ext_opt->loads == nullptr)) {
            error = "FEM mechanics extension has a null array pointer with a non-zero count";
            return false;
        }
        if (ext_opt->struct_size >= abl_meta_size && ext_opt->sponge_abl_count > 0u &&
            (ext_opt->sponge_abl_ramp_widths_m == nullptr ||
             ext_opt->sponge_abl_profile_kinds == nullptr ||
             ext_opt->sponge_abl_use_global_bbox == nullptr)) {
            error = "FEM SpongeAbl metadata arrays are null with a non-zero count";
            return false;
        }
    }
    bool use_taylor_hood = false;
    std::unordered_map<uint32_t, fullmag_fem_region_v21_physics_v1> v21_region_map;
    if (v21_opt != nullptr) {
        if (v21_opt->abi_version != FULLMAG_FEM_MECHANICS_V21_EXT_ABI_VERSION ||
            v21_opt->struct_size != sizeof(fullmag_fem_mechanics_v21_ext_v1)) {
            error = "FEM mechanics v2.1 extension descriptor ABI version/size mismatch";
            return false;
        }
        if (v21_opt->region_physics_count > 0u && v21_opt->region_physics == nullptr) {
            error = "FEM mechanics v2.1 extension has non-zero region_physics_count with null pointer";
            return false;
        }
        use_taylor_hood = (v21_opt->use_taylor_hood_p2_p1 != 0u);
        for (uint64_t i = 0; i < v21_opt->region_physics_count; ++i) {
            const auto &rp = v21_opt->region_physics[i];
            v21_region_map[rp.cell_marker] = rp;
        }
    }

    uint32_t default_kinematics = FULLMAG_FEM_KINEMATICS_SMALL_STRAIN;
    NonlinearMechanicsConfig nonlinear_cfg{};
    std::unordered_map<uint32_t, fullmag_fem_region_v22_kinematics_v1> v22_region_map;
    std::vector<SchoenbergInterfaceSpec> schoenberg_specs;
    if (v22_opt != nullptr) {
        if (v22_opt->abi_version != FULLMAG_FEM_MECHANICS_V22_EXT_ABI_VERSION ||
            v22_opt->struct_size != sizeof(fullmag_fem_mechanics_v22_ext_v1)) {
            error = "FEM mechanics v2.2 extension descriptor ABI version/size mismatch";
            return false;
        }
        if (v22_opt->kinematics > FULLMAG_FEM_KINEMATICS_GREEN_LAGRANGE) {
            error = "FEM mechanics v2.2 extension invalid kinematics=" +
                    std::to_string(v22_opt->kinematics);
            return false;
        }
        if (v22_opt->region_kinematics_count > 0u && v22_opt->region_kinematics == nullptr) {
            error = "FEM mechanics v2.2 extension has non-zero region_kinematics_count with null pointer";
            return false;
        }
        if (v22_opt->interface_count > 0u && v22_opt->interfaces == nullptr) {
            error = "FEM mechanics v2.2 extension has non-zero interface_count with null pointer";
            return false;
        }
        default_kinematics = v22_opt->kinematics;
        if (v22_opt->newton_max_iterations > 0u) {
            nonlinear_cfg.max_iterations = v22_opt->newton_max_iterations;
        }
        if (v22_opt->load_steps > 0u) {
            nonlinear_cfg.load_steps = v22_opt->load_steps;
        }
        if (std::isfinite(v22_opt->newton_rtol) && v22_opt->newton_rtol > 0.0) {
            nonlinear_cfg.rtol = v22_opt->newton_rtol;
        }
        if (std::isfinite(v22_opt->newton_atol) && v22_opt->newton_atol >= 0.0) {
            nonlinear_cfg.atol = v22_opt->newton_atol;
        }
        for (uint64_t i = 0; i < v22_opt->region_kinematics_count; ++i) {
            const auto &rk = v22_opt->region_kinematics[i];
            if (rk.kinematics > FULLMAG_FEM_KINEMATICS_GREEN_LAGRANGE ||
                rk.constitutive_model > FULLMAG_FEM_CONSTITUTIVE_NEO_HOOKEAN) {
                error = "FEM mechanics v2.2 region_kinematics invalid enum value";
                return false;
            }
            v22_region_map[rk.cell_marker] = rk;
        }
        schoenberg_specs.reserve(static_cast<size_t>(v22_opt->interface_count));
        for (uint64_t i = 0; i < v22_opt->interface_count; ++i) {
            SchoenbergInterfaceSpec sp{};
            if (!parse_schoenberg_interface_abi(v22_opt->interfaces[i], sp, error)) {
                return false;
            }
            schoenberg_specs.push_back(sp);
        }
    }

    bool has_piezo_requested = false;
    if (piezo_opt != nullptr) {
        if (piezo_opt->abi_version != FULLMAG_FEM_MECHANICS_PIEZO_EXT_ABI_VERSION ||
            piezo_opt->struct_size != sizeof(fullmag_fem_mechanics_piezo_ext_v1)) {
            error = "FEM mechanics piezo extension descriptor ABI version/size mismatch";
            return false;
        }
        if (piezo_opt->region_piezo_count > 0u && piezo_opt->region_piezo == nullptr) {
            error = "FEM mechanics piezo extension has non-zero region_piezo_count with null pointer";
            return false;
        }
        for (uint64_t i = 0; i < piezo_opt->region_piezo_count; ++i) {
            if (piezo_opt->region_piezo[i].piezo_active != 0u) {
                has_piezo_requested = true;
                break;
            }
        }
        if (has_piezo_requested && use_taylor_hood) {
            error = "FEM mechanics does not support simultaneous Taylor-Hood u-p and piezoelectricity";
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
            error,
            use_taylor_hood,
            has_piezo_requested)) {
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
        const auto v21_it = v21_region_map.find(rd.cell_marker);
        const bool rp_barnett = (v21_it != v21_region_map.end() &&
                                 v21_it->second.include_barnett_gyromagnetic != 0u);
        const bool rp_shape = (v21_it != v21_region_map.end() &&
                               v21_it->second.include_shape_rotation != 0u);
        const bool has_b = (rd.b_mel_constants_pa[0] != 0.0 || rd.b_mel_constants_pa[1] != 0.0 ||
                            rd.b_mel_constants_pa[2] != 0.0 || rd.b_mel_constants_pa[3] != 0.0);
        const bool is_fm = (ctx_mag_markers.find(rd.cell_marker) != ctx_mag_markers.end()) ||
                           has_b || (rd.include_lattice_rotation != 0u) || rp_barnett || rp_shape;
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
        if (mat.is_ferromagnet && ctx.anisotropy.cubic_enabled) {
            mat.set_magnetic_cubic_frame(ctx.anisotropy.cubic_Kc2, ctx.anisotropy.cubic_Kc3,
                ctx.anisotropy.cubic_axis1, ctx.anisotropy.cubic_axis2);
        }
        if (v21_it != v21_region_map.end()) {
            const auto &rp = v21_it->second;
            mat.include_barnett_gyromagnetic = (rp.include_barnett_gyromagnetic != 0u);
            mat.gamma0_m_a_s = ctx.material_fields.material.gyromagnetic_ratio;
            mat.alpha_llg = ctx.material_fields.material.damping;
            mat.include_shape_rotation = (rp.include_shape_rotation != 0u);
            if (mat.include_shape_rotation) {
                const double nx = rp.shape_normal_lab[0];
                const double ny = rp.shape_normal_lab[1];
                const double nz = rp.shape_normal_lab[2];
                const double nrm = std::sqrt(nx * nx + ny * ny + nz * nz);
                if (!std::isfinite(nx) || !std::isfinite(ny) || !std::isfinite(nz) || !(nrm > 1e-12)) {
                    error = "FEM mechanics v2.1 shape_normal_lab must be finite with norm > 1e-12";
                    return false;
                }
                mat.shape_normal_lab = {nx / nrm, ny / nrm, nz / nrm};
            }
        }
        mat.kinematics = default_kinematics;
        mat.constitutive_model = FULLMAG_FEM_CONSTITUTIVE_SVK;
        const auto v22_it = v22_region_map.find(rd.cell_marker);
        if (v22_it != v22_region_map.end()) {
            mat.kinematics = v22_it->second.kinematics;
            mat.constitutive_model = v22_it->second.constitutive_model;
        }
        if (mat.kinematics == FULLMAG_FEM_KINEMATICS_GREEN_LAGRANGE &&
            mat.is_ferromagnet && mat.mel_kind != MagnetostrictionKind::None) {
            error = "green_lagrange_incompatible_with_magnetostriction: FEM Green-Lagrange mechanics cannot be combined with active magnetostriction (cell_marker=" +
                    std::to_string(mat.element_marker) + ")";
            return false;
        }
        mech_markers.push_back(mat.element_marker);
        if (mat.is_ferromagnet) {
            fm_markers.insert(mat.element_marker);
        }
        rt->materials.push_back(std::move(mat));
    }

    // Apply optional SpongeAbl profiles from ext_opt onto matching ElasticRegionMaterial(s).
    if (ext_opt != nullptr && ext_opt->sponge_abl_count > 0u) {
        const bool has_abl_metadata = ext_opt->struct_size >= sizeof(fullmag_fem_mechanics_ext_v1);
        for (uint64_t i = 0; i < ext_opt->sponge_abl_count; ++i) {
            const auto &sab = ext_opt->sponge_abls[i];
            const double ramp_width = has_abl_metadata ? ext_opt->sponge_abl_ramp_widths_m[i] : sab.thickness_m;
            const uint32_t profile_kind = has_abl_metadata
                ? ext_opt->sponge_abl_profile_kinds[i]
                : UINT32_MAX;
            const uint32_t use_global_bbox = has_abl_metadata
                ? ext_opt->sponge_abl_use_global_bbox[i]
                : static_cast<uint32_t>(sab.region_marker == 0u);
            if (!std::isfinite(sab.thickness_m) || !(sab.thickness_m > 0.0) ||
                !std::isfinite(ramp_width) || !(ramp_width > 0.0) || ramp_width > sab.thickness_m ||
                !std::isfinite(sab.max_damping_per_s) || sab.max_damping_per_s < 0.0 ||
                !std::isfinite(sab.exponent) || !(sab.exponent > 0.0) ||
                sab.face_mask == 0u || (sab.face_mask & ~0x3fu) != 0u ||
                (profile_kind != UINT32_MAX && profile_kind > FULLMAG_FEM_SPONGE_ABL_PROFILE_V1_TANH) ||
                use_global_bbox > 1u) {
                error = "FEM SpongeAbl descriptor has invalid thickness, ramp, damping, profile, exponent, or face_mask";
                return false;
            }
            ElasticRegionMaterial::SpongeAblProfile prof{};
            prof.eta_max_per_s = sab.max_damping_per_s;
            prof.thickness_m = sab.thickness_m;
            prof.ramp_width_m = ramp_width;
            prof.exponent = sab.exponent;
            prof.profile_kind = profile_kind;
            prof.face_mask = sab.face_mask;
            prof.use_global_bbox = (use_global_bbox != 0u);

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
            ctx.mesh, mech_markers, fm_markers, disp_order, error, schoenberg_specs)) {
        return false;
    }

    // Re-evaluate solver policy with exact mechanical DOF count on SubMesh.
    const auto resolve_and_apply_solver_policy = [&](uint64_t total_mech_dofs) -> bool {
        if (!resolve_fem_mechanical_cpu_solver_policy(
                desc.mode,
                desc.time_scheme,
                desc.linear_solver_policy,
                gpu_requested,
                total_mech_dofs,
                rt->solver_policy,
                error,
                use_taylor_hood,
                has_piezo_requested)) {
            return false;
        }
        if (std::isfinite(desc.mech_rel_tol) && desc.mech_rel_tol > 0.0) {
            rt->solver_policy.rtol = desc.mech_rel_tol;
        }
        if (std::isfinite(desc.dt_refactor_min_ratio) && desc.dt_refactor_min_ratio > 0.0 &&
            desc.dt_refactor_min_ratio <= 1.0) {
            rt->solver_policy.dt_refactor_min_ratio = desc.dt_refactor_min_ratio;
        }
        if (std::isfinite(desc.dt_refactor_max_ratio) && desc.dt_refactor_max_ratio >= 1.0) {
            rt->solver_policy.dt_refactor_max_ratio = desc.dt_refactor_max_ratio;
        }
        if (desc.max_frozen_pcg_iters > 0u) {
            rt->solver_policy.max_frozen_pcg_iters = desc.max_frozen_pcg_iters;
        }
        if (ext_opt != nullptr &&
            ext_opt->struct_size >=
                static_cast<uint32_t>(offsetof(fullmag_fem_mechanics_ext_v1, mech_abs_tol) + sizeof(double)) &&
            std::isfinite(ext_opt->mech_abs_tol) && ext_opt->mech_abs_tol > 0.0) {
            rt->solver_policy.atol = ext_opt->mech_abs_tol;
        }
        rt->resolved_linear_solver = rt->solver_policy.label;
        return true;
    };
    if (!resolve_and_apply_solver_policy(
            static_cast<uint64_t>(rt->mesh_space.n_mech_vertices) * 3u)) {
        return false;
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
    spatial_views.uniform_parent_ms = ctx.material_fields.material.saturation_magnetisation;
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
    if (!ctx.material_fields.Kc2_field.empty()) {
        spatial_views.kc2_node = ctx.material_fields.Kc2_field.data();
        spatial_views.kc2_node_len = static_cast<uint32_t>(ctx.material_fields.Kc2_field.size());
    }
    if (!ctx.material_fields.Kc3_field.empty()) {
        spatial_views.kc3_node = ctx.material_fields.Kc3_field.data();
        spatial_views.kc3_node_len = static_cast<uint32_t>(ctx.material_fields.Kc3_field.size());
    }
    if (!ctx.anisotropy.uniaxial_axis_x_field.empty() &&
        ctx.anisotropy.uniaxial_axis_x_field.size() == ctx.anisotropy.uniaxial_axis_y_field.size() &&
        ctx.anisotropy.uniaxial_axis_x_field.size() == ctx.anisotropy.uniaxial_axis_z_field.size()) {
        spatial_views.ea_x_node = ctx.anisotropy.uniaxial_axis_x_field.data();
        spatial_views.ea_y_node = ctx.anisotropy.uniaxial_axis_y_field.data();
        spatial_views.ea_z_node = ctx.anisotropy.uniaxial_axis_z_field.data();
        spatial_views.ea_node_len = static_cast<uint32_t>(ctx.anisotropy.uniaxial_axis_x_field.size());
    }
    if (!ctx.material_fields.alpha_field.empty()) {
        spatial_views.alpha_node = ctx.material_fields.alpha_field.data();
        spatial_views.alpha_node_len = static_cast<uint32_t>(ctx.material_fields.alpha_field.size());
    }

    // First initialize operators to create u_fespace, then resolve BCs onto u_fespace, then assemble matrices!
    if (!rt->operators.initialize(
            rt->mesh_space,
            rt->materials,
            MechanicalConstraintSet{},
            use_mitc6,
            use_bbar,
            error,
            use_taylor_hood)) {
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
            error,
            use_taylor_hood)) {
        return false;
    }
    rt->operators.set_spatial_magnetic_fields(spatial_views);
    // Re-evaluate solver policy with exact FE DOF count (including P2 displacement + P1 pressure DOFs).
    const uint64_t exact_mech_dofs =
        static_cast<uint64_t>(std::max(0, rt->operators.n_vdofs())) +
        (use_taylor_hood ? static_cast<uint64_t>(std::max(0, rt->operators.n_p_dofs())) : 0u);
    if (!resolve_and_apply_solver_policy(exact_mech_dofs)) {
        return false;
    }
    if (!rt->operators.assemble_base_matrices(error)) {
        return false;
    }
    rt->taylor_hood_active = rt->operators.use_taylor_hood();
    rt->barnett_active = rt->operators.has_any_barnett();
    rt->shape_rotation_active = rt->operators.has_any_shape_rotation();
    rt->max_pressure_residual_rel = 0.0;
    rt->green_lagrange_active = rt->operators.has_any_green_lagrange();
    rt->schoenberg_interface_count = static_cast<uint32_t>(schoenberg_specs.size());
    rt->split_interface_dof_count = rt->operators.split_interface_dof_count();
    rt->last_newton_iterations = 0u;
    rt->total_newton_iterations = 0u;
    rt->last_newton_rel_residual = 0.0;
    rt->interface_energy_j = 0.0;
    rt->min_deformation_jacobian = 1.0;
    rt->max_green_lagrange_strain = 0.0;

    if (piezo_opt != nullptr && has_piezo_requested) {
        if (!rt->piezo_ops.initialize(rt->mesh_space, rt->operators, *piezo_opt, error)) {
            return false;
        }
        rt->piezo_active = rt->piezo_ops.active();
        if (rt->piezo_active) {
            rt->piezo_potential_order = rt->piezo_ops.potential_order();
            rt->piezo_potential_dofs = static_cast<uint64_t>(std::max(0, rt->piezo_ops.num_condensed_dofs()));
            rt->piezo_floating_dofs = static_cast<uint64_t>(std::max(0, rt->piezo_ops.num_floating_dofs()));
            const uint64_t exact_coupled_dofs =
                exact_mech_dofs + rt->piezo_potential_dofs;
            if (!resolve_and_apply_solver_policy(exact_coupled_dofs)) {
                return false;
            }
        }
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
    if (!resolve_ade_cfs_pml(rt->mesh_space, rt->materials, bc_vec, pml_cfg, error)) return false;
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
    rt->p_curr.SetSize(rt->taylor_hood_active ? rt->operators.n_p_dofs() : 0);
    rt->phi_curr.SetSize(rt->piezo_active ? rt->piezo_ops.num_condensed_dofs() : 0);
    rt->f_curr.SetSize(n_vdofs);
    rt->u_curr = 0.0;
    rt->v_curr = 0.0;
    rt->p_curr = 0.0;
    rt->phi_curr = 0.0;
    rt->f_curr = 0.0;

    std::vector<double> m_soa;
    aos_to_soa(ctx.state.m_xyz, m_soa);

    if (rt->mode == kFemMechModeQuasistatic) {
        if (!rt->quasistatic_solver.initialize(
                rt->mesh_space, rt->operators, rt->constraints, rt->solver_policy, error,
                rt->piezo_active ? &rt->piezo_ops : nullptr)) {
            return false;
        }
        rt->quasistatic_solver.set_nonlinear_config(nonlinear_cfg);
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
                rt->u_curr, rt->f_curr, diag, error,
                rt->taylor_hood_active ? &rt->p_curr : nullptr,
                ctx.state.current_time,
                rt->piezo_active ? &rt->phi_curr : nullptr)) {
            return false;
        }
        rt->e_el_j = diag.e_el_j;
        rt->e_kin_el_j = 0.0;
        rt->elastic_residual_norm = diag.relative_residual;
        rt->max_pressure_residual_rel = std::max(rt->max_pressure_residual_rel, diag.pressure_residual_rel);
        rt->interface_energy_j = diag.interface_energy_j;
        if (rt->green_lagrange_active) {
            rt->last_newton_iterations = diag.newton_iterations;
            rt->total_newton_iterations += diag.newton_iterations;
            rt->last_newton_rel_residual = diag.newton_rel_residual;
            rt->min_deformation_jacobian = diag.min_deformation_jacobian;
            rt->max_green_lagrange_strain = diag.max_green_lagrange_strain;
        }
        if (rt->piezo_active) {
            rt->e_elec_j = diag.e_elec_j;
            rt->h_piezo_j = diag.h_piezo_j;
            rt->gauss_residual_norm = diag.gauss_residual_norm;
            rt->max_abs_phi_e_v = diag.max_abs_phi_e_v;
        }
        rt->max_pcg_iters = std::max(
            rt->max_pcg_iters, static_cast<uint32_t>(std::max(0, diag.linear_iterations)));
        if (!diag.resolved_linear_solver.empty()) {
            rt->resolved_linear_solver = diag.resolved_linear_solver;
        }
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
                error,
                rt->piezo_active ? &rt->piezo_ops : nullptr)) {
            return false;
        }
        rt->dynamic_stepper.set_nonlinear_config(nonlinear_cfg);
        if (!rt->dynamic_stepper.initialize_acceleration(
                ctx.state.current_time, m_soa.data(), ctx.mesh.n_nodes, nullptr, error)) {
            return false;
        }
        rt->u_curr = rt->dynamic_stepper.u();
        rt->v_curr = rt->dynamic_stepper.v();
        if (rt->taylor_hood_active) {
            rt->p_curr = rt->dynamic_stepper.p();
        }
        if (rt->piezo_active) {
            rt->phi_curr = rt->dynamic_stepper.phi();
        }
        rt->e_el_j = rt->operators.compute_elastic_energy(
            rt->u_curr, rt->taylor_hood_active ? &rt->p_curr : nullptr);
        rt->e_kin_el_j = rt->operators.compute_kinetic_energy(rt->v_curr, rt->dynamic_stepper.is_explicit());
        rt->interface_energy_j = rt->operators.compute_interface_energy(rt->u_curr);
        if (rt->piezo_active) {
            const PiezoTelemetrySnapshot pt = rt->piezo_ops.evaluate_telemetry(
                rt->u_curr, rt->phi_curr, rt->e_el_j);
            rt->e_elec_j = pt.e_elec_j;
            rt->h_piezo_j = pt.h_piezo_j;
            rt->gauss_residual_norm = pt.gauss_residual_norm;
            rt->max_abs_phi_e_v = pt.max_abs_phi_e_v;
        }
        rt->dt_refactor_count = rt->dynamic_stepper.dt_refactor_count();
        if (!rt->dynamic_stepper.resolved_linear_solver().empty()) {
            rt->resolved_linear_solver = rt->dynamic_stepper.resolved_linear_solver();
        }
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
                rt.u_curr, rt.f_curr, diag, error,
                rt.taylor_hood_active ? &rt.p_curr : nullptr,
                evaluation_time_s,
                rt.piezo_active ? &rt.phi_curr : nullptr)) {
            return false;
        }
        rt.e_el_j = diag.e_el_j;
        rt.e_kin_el_j = 0.0;
        rt.elastic_residual_norm = diag.relative_residual;
        rt.max_pressure_residual_rel = std::max(rt.max_pressure_residual_rel, diag.pressure_residual_rel);
        rt.interface_energy_j = diag.interface_energy_j;
        if (rt.green_lagrange_active) {
            rt.last_newton_iterations = diag.newton_iterations;
            rt.total_newton_iterations += diag.newton_iterations;
            rt.last_newton_rel_residual = diag.newton_rel_residual;
            rt.min_deformation_jacobian = std::min(rt.min_deformation_jacobian, diag.min_deformation_jacobian);
            rt.max_green_lagrange_strain = std::max(rt.max_green_lagrange_strain, diag.max_green_lagrange_strain);
        }
        if (rt.piezo_active) {
            rt.e_elec_j = diag.e_elec_j;
            rt.h_piezo_j = diag.h_piezo_j;
            rt.gauss_residual_norm = diag.gauss_residual_norm;
            rt.max_abs_phi_e_v = diag.max_abs_phi_e_v;
        }
        rt.max_pcg_iters = std::max(
            rt.max_pcg_iters, static_cast<uint32_t>(std::max(0, diag.linear_iterations)));
        if (!diag.resolved_linear_solver.empty()) {
            rt.resolved_linear_solver = diag.resolved_linear_solver;
        }
        u_eval = &rt.u_curr;
    } else if (rt.mode == kFemMechModeElastodynamic) {
        if (rt.has_stage_u_override) {
            u_eval = &rt.u_stage_override;
        } else {
            rt.u_curr = rt.dynamic_stepper.u();
            rt.v_curr = rt.dynamic_stepper.v();
            if (rt.taylor_hood_active) {
                rt.p_curr = rt.dynamic_stepper.p();
            }
            if (rt.piezo_active) {
                rt.phi_curr = rt.dynamic_stepper.phi();
            }
            u_eval = &rt.u_curr;
        }
        const mfem::Vector *p_eval = rt.taylor_hood_active ? &rt.dynamic_stepper.p() : nullptr;
        rt.e_el_j = rt.operators.compute_elastic_energy(*u_eval, p_eval);
        rt.e_kin_el_j = rt.operators.compute_kinetic_energy(
            rt.dynamic_stepper.v(), rt.dynamic_stepper.is_explicit());
        if (rt.piezo_active && !rt.has_stage_u_override) {
            const PiezoTelemetrySnapshot pt = rt.piezo_ops.evaluate_telemetry(
                *u_eval, rt.phi_curr, rt.e_el_j);
            rt.e_elec_j = pt.e_elec_j;
            rt.h_piezo_j = pt.h_piezo_j;
            rt.gauss_residual_norm = pt.gauss_residual_norm;
            rt.max_abs_phi_e_v = pt.max_abs_phi_e_v;
        }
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

bool step_cpu_mechanics_elastodynamics_only(
    Context &ctx,
    double start_time_s,
    double dt_s,
    std::string &error)
{
    error.clear();
#if !FULLMAG_HAS_MFEM_STACK
    (void)ctx;
    (void)start_time_s;
    (void)dt_s;
    error = "FEM CPU elastodynamics requires MFEM stack";
    return false;
#else
    if (ctx.cpu_mechanics == nullptr || !ctx.cpu_mechanics->active) {
        error = "step_cpu_mechanics_elastodynamics_only requires active CPU mechanics runtime";
        return false;
    }
    auto &rt = *ctx.cpu_mechanics;
    if (rt.mode != kFemMechModeElastodynamic) {
        error = "step_cpu_mechanics_elastodynamics_only requires Elastodynamics mode";
        return false;
    }
    if (!(dt_s > 0.0) || !std::isfinite(start_time_s) || !std::isfinite(dt_s)) {
        error = "step_cpu_mechanics_elastodynamics_only requires finite start_time_s and dt_s > 0";
        return false;
    }
    const uint32_t n_nodes = ctx.mesh.n_nodes;
    std::vector<double> m_soa(3u * static_cast<size_t>(n_nodes), 0.0);
    ElastodynamicsStepDiagnostics mech_diag{};
    if (!rt.dynamic_stepper.advance_step(
            start_time_s + dt_s,
            dt_s,
            m_soa.data(),
            n_nodes,
            nullptr,
            mech_diag,
            error)) {
        return false;
    }
    rt.u_curr = rt.dynamic_stepper.u();
    rt.v_curr = rt.dynamic_stepper.v();
    if (rt.taylor_hood_active) {
        rt.p_curr = rt.dynamic_stepper.p();
    }
    if (rt.piezo_active) {
        rt.phi_curr = rt.dynamic_stepper.phi();
    }
    rt.e_el_j = rt.operators.compute_elastic_energy(
        rt.u_curr, rt.taylor_hood_active ? &rt.p_curr : nullptr);
    rt.e_kin_el_j = rt.operators.compute_kinetic_energy(rt.v_curr, rt.dynamic_stepper.is_explicit());
    rt.e_mel_j = 0.0;
    rt.interface_energy_j = mech_diag.interface_energy_j;
    if (rt.green_lagrange_active) {
        rt.last_newton_iterations = mech_diag.newton_iterations;
        rt.total_newton_iterations += mech_diag.newton_iterations;
        rt.last_newton_rel_residual = mech_diag.newton_rel_residual;
        rt.min_deformation_jacobian = std::min(rt.min_deformation_jacobian, mech_diag.min_deformation_jacobian);
        rt.max_green_lagrange_strain = std::max(rt.max_green_lagrange_strain, mech_diag.max_green_lagrange_strain);
    }
    if (rt.piezo_active) {
        rt.e_elec_j = mech_diag.e_elec_j;
        rt.h_piezo_j = mech_diag.h_piezo_j;
        rt.gauss_residual_norm = mech_diag.gauss_residual_norm;
        rt.max_abs_phi_e_v = mech_diag.max_abs_phi_e_v;
    }
    rt.max_pcg_iters = std::max(rt.max_pcg_iters, rt.dynamic_stepper.max_pcg_iters());
    rt.dt_refactor_count = rt.dynamic_stepper.dt_refactor_count();
    rt.elastic_residual_norm = mech_diag.linear_rel_residual;
    rt.max_pressure_residual_rel = std::max(rt.max_pressure_residual_rel, mech_diag.pressure_residual_rel);
    if (!mech_diag.resolved_linear_solver.empty()) {
        rt.resolved_linear_solver = mech_diag.resolved_linear_solver;
    }
    ctx.state.current_time = start_time_s + dt_s;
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
    mfem::Vector u0, f0, u1, f1, p0, p1, phi0, phi1;
    QuasistaticSolveDiagnostics d0{}, d1{};
    if (!rt.quasistatic_solver.solve_equilibrium(
            m0_soa.data(), n_nodes, rt.drives.has_drives() ? &f_ext : nullptr, u0, f0, d0, error,
            rt.taylor_hood_active ? &p0 : nullptr,
            ctx.state.current_time,
            rt.piezo_active ? &phi0 : nullptr)) {
        return false;
    }
    const bool has_krot = (rt.operators.k_rot_matrix() != nullptr);
    mfem::Vector kr0_u0, kr1_u1;
    if (has_krot) {
        kr0_u0.SetSize(n_vdofs);
        rt.operators.k_rot_matrix()->Mult(u0, kr0_u0);
    }

    if (!rt.quasistatic_solver.solve_equilibrium(
            m1_soa.data(), n_nodes, rt.drives.has_drives() ? &f_ext : nullptr, u1, f1, d1, error,
            rt.taylor_hood_active ? &p1 : nullptr,
            ctx.state.current_time,
            rt.piezo_active ? &phi1 : nullptr)) {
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
        has_krot ? &kr1_u1 : nullptr,
        rt.taylor_hood_active ? &p0 : nullptr,
        rt.taylor_hood_active ? &p1 : nullptr,
        rt.piezo_active ? &phi0 : nullptr,
        rt.piezo_active ? &phi1 : nullptr);
    out_operand_abs_j = std::abs(d0.e_el_j) + std::abs(d1.e_el_j) +
                        std::abs(d0.e_elec_j) + std::abs(d1.e_elec_j);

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
    const mfem::Vector *p_cur_ptr = rt.taylor_hood_active
        ? ((rt.mode == kFemMechModeElastodynamic) ? &rt.dynamic_stepper.p() : &rt.p_curr)
        : nullptr;
    const mfem::Vector *phi_cur_ptr = rt.piezo_active
        ? ((rt.mode == kFemMechModeElastodynamic) ? &rt.dynamic_stepper.phi() : &rt.phi_curr)
        : nullptr;
    const double *dm_dt_ptr =
        (rt.dm_dt_curr_soa.size() == 3u * static_cast<size_t>(ctx.mesh.n_nodes))
            ? rt.dm_dt_curr_soa.data()
            : nullptr;

    MechanicalFieldSnapshotBuffers fields{};
    if (!rt.operators.reconstruct_mechanical_fields(
            m_soa.data(),
            ctx.mesh.n_nodes,
            u_cur,
            v_cur,
            rt.mode == kFemMechModeElastodynamic && rt.dynamic_stepper.is_explicit(),
            fields,
            error,
            p_cur_ptr,
            dm_dt_ptr,
            rt.piezo_active ? &rt.piezo_ops : nullptr,
            phi_cur_ptr)) {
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
        case 9u: src = &fields.pressure; break;
        case 10u: src = &fields.omega_lat_dot_3; break;
        case 11u: src = &fields.sigma_edh_3; break;
        case FULLMAG_FEM_MECH_FIELD_GL_STRAIN: src = &fields.gl_strain_6; break;
        case FULLMAG_FEM_MECH_FIELD_PK2_STRESS: src = &fields.pk2_stress_6; break;
        case FULLMAG_FEM_MECH_FIELD_PK1_STRESS: src = &fields.pk1_stress_9; break;
        case FULLMAG_FEM_MECH_FIELD_PHI_E: src = &fields.phi_e; break;
        case FULLMAG_FEM_MECH_FIELD_E_FIELD: src = &fields.e_field_3; break;
        case FULLMAG_FEM_MECH_FIELD_D_FIELD: src = &fields.d_field_3; break;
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

bool query_cpu_mechanics_resolved_solver(
    const Context &ctx,
    std::string &out_solver,
    std::string &error)
{
    error.clear();
    out_solver.clear();
    if (ctx.cpu_mechanics == nullptr || !ctx.cpu_mechanics->active) {
        return true;
    }
    const auto &rt = *ctx.cpu_mechanics;
    if (!rt.resolved_linear_solver.empty()) {
        out_solver = rt.resolved_linear_solver;
    } else {
#if FULLMAG_HAS_MFEM_STACK
        out_solver = rt.solver_policy.label;
#endif
    }
    return true;
}

bool query_cpu_mechanics_v21_telemetry(
    const Context &ctx,
    fullmag_fem_mechanics_v21_telemetry_v1 &out_telemetry,
    std::string &error)
{
    error.clear();
    out_telemetry = {};
    out_telemetry.abi_version = FULLMAG_FEM_MECHANICS_V21_TELEMETRY_ABI_VERSION;
    out_telemetry.struct_size = sizeof(fullmag_fem_mechanics_v21_telemetry_v1);
    if (ctx.cpu_mechanics == nullptr || !ctx.cpu_mechanics->active) {
        return true;
    }
    const auto &rt = *ctx.cpu_mechanics;
    out_telemetry.taylor_hood_active = rt.taylor_hood_active ? 1u : 0u;
    out_telemetry.barnett_active = rt.barnett_active ? 1u : 0u;
    out_telemetry.shape_rotation_active = rt.shape_rotation_active ? 1u : 0u;
    out_telemetry.reserved0 = 0u;
#if FULLMAG_HAS_MFEM_STACK
    out_telemetry.displacement_dofs = static_cast<uint64_t>(std::max(0, rt.operators.n_vdofs()));
    out_telemetry.pressure_dofs =
        rt.taylor_hood_active ? static_cast<uint64_t>(std::max(0, rt.operators.n_p_dofs())) : 0u;
#else
    out_telemetry.displacement_dofs = 0u;
    out_telemetry.pressure_dofs = 0u;
#endif
    out_telemetry.max_pressure_residual_rel = rt.max_pressure_residual_rel;
    return true;
}

bool query_cpu_mechanics_v22_telemetry(
    const Context &ctx,
    fullmag_fem_mechanics_v22_telemetry_v1 &out_telemetry,
    std::string &error)
{
    error.clear();
    out_telemetry = {};
    out_telemetry.abi_version = FULLMAG_FEM_MECHANICS_V22_TELEMETRY_ABI_VERSION;
    out_telemetry.struct_size = sizeof(fullmag_fem_mechanics_v22_telemetry_v1);
    out_telemetry.min_deformation_jacobian = 1.0;
    if (ctx.cpu_mechanics == nullptr || !ctx.cpu_mechanics->active) {
        return true;
    }
    const auto &rt = *ctx.cpu_mechanics;
    out_telemetry.green_lagrange_active = rt.green_lagrange_active ? 1u : 0u;
    out_telemetry.schoenberg_interface_count = rt.schoenberg_interface_count;
    out_telemetry.last_newton_iterations = rt.last_newton_iterations;
    out_telemetry.total_newton_iterations = rt.total_newton_iterations;
    out_telemetry.split_interface_dof_count = rt.split_interface_dof_count;
    out_telemetry.last_newton_rel_residual = rt.last_newton_rel_residual;
    out_telemetry.interface_energy_j = rt.interface_energy_j;
    out_telemetry.min_deformation_jacobian = rt.min_deformation_jacobian;
    out_telemetry.max_green_lagrange_strain = rt.max_green_lagrange_strain;
    return true;
}

bool query_cpu_mechanics_piezo_telemetry(
    const Context &ctx,
    fullmag_fem_mechanics_piezo_telemetry_v1 &out_telemetry,
    std::string &error)
{
    error.clear();
    out_telemetry = {};
    out_telemetry.abi_version = FULLMAG_FEM_MECHANICS_PIEZO_TELEMETRY_ABI_VERSION;
    out_telemetry.struct_size = sizeof(fullmag_fem_mechanics_piezo_telemetry_v1);
    if (ctx.cpu_mechanics == nullptr || !ctx.cpu_mechanics->active ||
        !ctx.cpu_mechanics->piezo_active) {
        return true;
    }
    const auto &rt = *ctx.cpu_mechanics;
    out_telemetry.piezo_active = 1u;
    out_telemetry.potential_order = rt.piezo_potential_order;
    out_telemetry.potential_dofs = rt.piezo_potential_dofs;
    out_telemetry.floating_electrode_dofs = rt.piezo_floating_dofs;
    out_telemetry.e_elec_j = rt.e_elec_j;
    out_telemetry.h_piezo_j = rt.h_piezo_j;
    out_telemetry.gauss_residual_norm = rt.gauss_residual_norm;
    out_telemetry.max_abs_phi_e_v = rt.max_abs_phi_e_v;
    return true;
}

void add_cpu_barnett_direct_torque_aos(
    Context &ctx,
    const std::vector<double> &m_aos,
    std::vector<double> &in_out_k_aos,
    double &in_out_max_rhs)
{
#if !FULLMAG_HAS_MFEM_STACK
    (void)ctx;
    (void)m_aos;
    (void)in_out_k_aos;
    (void)in_out_max_rhs;
#else
    if (ctx.cpu_mechanics == nullptr || !ctx.cpu_mechanics->active ||
        ctx.cpu_mechanics->mode != kFemMechModeElastodynamic ||
        !ctx.cpu_mechanics->operators.has_any_barnett()) {
        return;
    }
    auto &rt = *ctx.cpu_mechanics;
    const uint32_t n_nodes = ctx.mesh.n_nodes;
    if (m_aos.size() != 3u * static_cast<size_t>(n_nodes) ||
        in_out_k_aos.size() != 3u * static_cast<size_t>(n_nodes)) {
        return;
    }

    const mfem::Vector &v_eval = rt.has_stage_v_override
        ? rt.v_stage_override
        : rt.dynamic_stepper.v();

    std::vector<double> omega_soa(3u * static_cast<size_t>(n_nodes), 0.0);
    std::string proj_err;
    if (!rt.operators.project_barnett_omega_lat(v_eval, n_nodes, omega_soa.data(), proj_err)) {
        return;
    }

    const double uniform_alpha = ctx.material_fields.material.damping;
    const bool has_alpha_field = (ctx.material_fields.alpha_field.size() == static_cast<size_t>(n_nodes));
    const bool has_mag_mask = (ctx.mesh.magnetic_node_mask.size() == static_cast<size_t>(n_nodes));

    for (uint32_t i = 0; i < n_nodes; ++i) {
        if (has_mag_mask && ctx.mesh.magnetic_node_mask[i] == 0u) {
            continue;
        }
        const double alpha_i = has_alpha_field ? ctx.material_fields.alpha_field[i] : uniform_alpha;
        if (!(alpha_i > 0.0)) {
            continue;
        }
        const Vec3 om{
            omega_soa[0u * n_nodes + i],
            omega_soa[1u * n_nodes + i],
            omega_soa[2u * n_nodes + i],
        };
        if (om[0] == 0.0 && om[1] == 0.0 && om[2] == 0.0) {
            continue;
        }
        const Vec3 m_i{
            m_aos[3u * i + 0u],
            m_aos[3u * i + 1u],
            m_aos[3u * i + 2u],
        };
        const Vec3 tau = evaluate_barnett_direct_torque(m_i, om, alpha_i);
        in_out_k_aos[3u * i + 0u] += tau[0];
        in_out_k_aos[3u * i + 1u] += tau[1];
        in_out_k_aos[3u * i + 2u] += tau[2];
        const double norm = std::sqrt(
            in_out_k_aos[3u * i + 0u] * in_out_k_aos[3u * i + 0u] +
            in_out_k_aos[3u * i + 1u] * in_out_k_aos[3u * i + 1u] +
            in_out_k_aos[3u * i + 2u] * in_out_k_aos[3u * i + 2u]);
        in_out_max_rhs = std::max(in_out_max_rhs, norm);
    }
#endif
}

#if FULLMAG_HAS_MFEM_STACK
namespace {

ElasticRegionMaterial make_hpc_probe_material(
    uint32_t marker,
    bool is_fm,
    bool include_rotation = false,
    double b1 = -7.0e6,
    double b2 = -7.0e6,
    double ku1 = 0.0,
    Vec3 easy_axis = {0.0, 0.0, 1.0})
{
    fullmag_fem_elastic_region_desc_v1 rd{};
    rd.cell_marker = marker;
    rd.symmetry_class = 0u; // isotropic
    rd.density_kg_per_m3 = 7800.0;
    const double E = 200.0e9;
    const double nu = 0.30;
    const double lam = E * nu / ((1.0 + nu) * (1.0 - 2.0 * nu));
    const double mu = E / (2.0 * (1.0 + nu));
    const double c11 = lam + 2.0 * mu;
    rd.c_voigt_upper_pa[0] = c11;
    rd.c_voigt_upper_pa[1] = lam;
    rd.c_voigt_upper_pa[2] = lam;
    rd.c_voigt_upper_pa[6] = c11;
    rd.c_voigt_upper_pa[7] = lam;
    rd.c_voigt_upper_pa[11] = c11;
    rd.c_voigt_upper_pa[15] = mu;
    rd.c_voigt_upper_pa[18] = mu;
    rd.c_voigt_upper_pa[20] = mu;
    rd.crystal_rotation_row_major[0] = 1.0;
    rd.crystal_rotation_row_major[4] = 1.0;
    rd.crystal_rotation_row_major[8] = 1.0;
    rd.eta_mass_per_s = 1.0e8;
    rd.eta_kv_voigt_upper_pa_s[0] = 1.0e-14 * c11;
    rd.eta_kv_voigt_upper_pa_s[1] = 1.0e-14 * lam;
    rd.eta_kv_voigt_upper_pa_s[2] = 1.0e-14 * lam;
    rd.eta_kv_voigt_upper_pa_s[6] = 1.0e-14 * c11;
    rd.eta_kv_voigt_upper_pa_s[7] = 1.0e-14 * lam;
    rd.eta_kv_voigt_upper_pa_s[11] = 1.0e-14 * c11;
    rd.eta_kv_voigt_upper_pa_s[15] = 1.0e-14 * mu;
    rd.eta_kv_voigt_upper_pa_s[18] = 1.0e-14 * mu;
    rd.eta_kv_voigt_upper_pa_s[20] = 1.0e-14 * mu;
    if (is_fm) {
        rd.b_mel_constants_pa[0] = b1;
        rd.b_mel_constants_pa[1] = b2;
    }
    rd.include_lattice_rotation = include_rotation ? 1u : 0u;
    ElasticRegionMaterial mat{};
    std::string err;
    import_elastic_region_material(rd, is_fm, 8.0e5, ku1, 0.0, easy_axis, 0.0, mat, err);
    return mat;
}

double vec_rel_diff(const mfem::Vector &a, const mfem::Vector &b) {
    double d2 = 0.0;
    double b2 = 0.0;
    const int n = a.Size();
    for (int i = 0; i < n; ++i) {
        const double d = a(i) - b(i);
        d2 += d * d;
        b2 += b(i) * b(i);
    }
    return std::sqrt(d2) / std::max(std::sqrt(b2), 1.0e-30);
}

#if FULLMAG_HAS_CUDA_RUNTIME && defined(FULLMAG_FEM_CUDSS_ENABLED) && FULLMAG_FEM_CUDSS_ENABLED
bool solve_spd_system_with_gpu_cudss(
    const mfem::SparseMatrix &a_elim,
    const mfem::Vector &b_elim,
    mfem::Vector &out_x,
    std::string &error)
{
    const int n = a_elim.Height();
    HostUnionCsrData lower, full;
    lower.n_dofs = n;
    full.n_dofs = n;
    lower.offsets.assign(static_cast<size_t>(n + 1), 0);
    full.offsets.assign(static_cast<size_t>(n + 1), 0);

    const int *I = a_elim.GetI();
    const int *J = a_elim.GetJ();
    const double *D = a_elim.GetData();

    std::vector<std::pair<int, double>> row_entries;
    for (int i = 0; i < n; ++i) {
        row_entries.clear();
        bool has_diag = false;
        for (int k = I[i]; k < I[i + 1]; ++k) {
            const int j = J[k];
            const double v = D[k];
            if (j == i) has_diag = true;
            if (v != 0.0 || j == i) {
                row_entries.emplace_back(j, v);
            }
        }
        if (!has_diag) {
            row_entries.emplace_back(i, 0.0);
        }
        std::sort(row_entries.begin(), row_entries.end(),
            [](const auto &a, const auto &b) { return a.first < b.first; });
        // Merge duplicate column indices if any
        size_t out_idx = 0;
        for (size_t k = 0; k < row_entries.size(); ++k) {
            if (out_idx > 0 && row_entries[out_idx - 1].first == row_entries[k].first) {
                row_entries[out_idx - 1].second += row_entries[k].second;
            } else {
                row_entries[out_idx++] = row_entries[k];
            }
        }
        row_entries.resize(out_idx);

        for (const auto &kv : row_entries) {
            full.columns.push_back(kv.first);
            full.M_val.push_back(0.0);
            full.D_val.push_back(0.0);
            full.K_val.push_back(kv.second);
            if (kv.first <= i) {
                lower.columns.push_back(kv.first);
                lower.M_val.push_back(0.0);
                lower.D_val.push_back(0.0);
                lower.K_val.push_back(kv.second);
            }
        }
        full.offsets[static_cast<size_t>(i + 1)] = static_cast<int>(full.columns.size());
        lower.offsets[static_cast<size_t>(i + 1)] = static_cast<int>(lower.columns.size());
    }

    cudaStream_t stream = nullptr;
    if (cudaStreamCreateWithFlags(&stream, cudaStreamNonBlocking) != cudaSuccess) {
        error = "solve_spd_system_with_gpu_cudss: cudaStreamCreateWithFlags failed";
        return false;
    }

    GpuElasticCudssConfig cfg{};
    cfg.rel_tol = 1.0e-12;
    cfg.abs_tol = 1.0e-22;
    cfg.force_direct_policy = true;

    std::vector<uint8_t> ess(static_cast<size_t>(n), 0u);
    GpuElasticCudssSolver solver;
    bool vram_fb = false;
    if (!solver.initialize(lower, full, ess, {}, {}, {}, 0, cfg, 0.0, 0.0, 1.0, 1.0, stream, vram_fb, error)) {
        cudaStreamDestroy(stream);
        return false;
    }

    double *d_rhs = nullptr;
    double *d_x = nullptr;
    if (cudaMalloc(&d_rhs, static_cast<size_t>(n) * sizeof(double)) != cudaSuccess ||
        cudaMalloc(&d_x, static_cast<size_t>(n) * sizeof(double)) != cudaSuccess) {
        if (d_rhs) cudaFree(d_rhs);
        if (d_x) cudaFree(d_x);
        cudaStreamDestroy(stream);
        error = "solve_spd_system_with_gpu_cudss: cudaMalloc failed";
        return false;
    }
    cudaMemcpyAsync(d_rhs, b_elim.GetData(), static_cast<size_t>(n) * sizeof(double), cudaMemcpyHostToDevice, stream);
    cudaMemsetAsync(d_x, 0, static_cast<size_t>(n) * sizeof(double), stream);

    GpuElasticCudssSolveResult sres{};
    bool ok = solver.solve(d_rhs, d_x, false, 1.0, 0.0, 0.0, 1.0, false, false, false, stream, nullptr, sres, error);
    if (ok && cudaStreamSynchronize(stream) != cudaSuccess) {
        ok = false;
        error = "solve_spd_system_with_gpu_cudss: cudaStreamSynchronize failed";
    }
    if (ok) {
        out_x.SetSize(n);
        if (cudaMemcpy(out_x.GetData(), d_x, static_cast<size_t>(n) * sizeof(double), cudaMemcpyDeviceToHost) != cudaSuccess) {
            ok = false;
            error = "solve_spd_system_with_gpu_cudss: D2H copy failed";
        }
    }
    cudaFree(d_rhs);
    cudaFree(d_x);
    solver.release();
    cudaStreamDestroy(stream);
    return ok;
}
#endif

// Build a 100% topologically conforming YIG(50 nm) / GGG(4 um) Prism6 bilayer inside a
// Pyramid5 + Tet4 airbox with exact MATERIAL_INTERFACE facets for Task 12 ParMETIS ncon=3 test.
FemMeshRuntimeState build_conforming_yig_ggg_airbox_state(
    int nx_solid,
    int ny_solid,
    int nz_nm,
    int nz_fm)
{
    FemMeshRuntimeState st{};
    const int nz_solid = nz_nm + nz_fm;
    const int nx_tot = nx_solid + 2; // 1 air cell on x-, 1 on x+
    const int ny_tot = ny_solid + 2; // 1 air cell on y-, 1 on y+
    const int nz_bot = 2;            // 2 air layers below GGG
    const int nz_top = 2;            // 2 air layers above YIG
    const int nz_tot = nz_bot + nz_solid + nz_top;

    // Physical coordinates [m]: YIG = 50 nm, GGG = 4 um, lateral = 6 um x 6 um, air padding = 2 um.
    std::vector<double> xs(static_cast<size_t>(nx_tot + 1));
    std::vector<double> ys(static_cast<size_t>(ny_tot + 1));
    std::vector<double> zs(static_cast<size_t>(nz_tot + 1));
    const double lx = 6.0e-6;
    const double ly = 6.0e-6;
    const double pad_xy = 2.0e-6;
    xs[0] = -pad_xy;
    for (int i = 0; i <= nx_solid; ++i) {
        xs[static_cast<size_t>(i + 1)] = lx * static_cast<double>(i) / static_cast<double>(nx_solid);
    }
    xs[static_cast<size_t>(nx_tot)] = lx + pad_xy;

    ys[0] = -pad_xy;
    for (int j = 0; j <= ny_solid; ++j) {
        ys[static_cast<size_t>(j + 1)] = ly * static_cast<double>(j) / static_cast<double>(ny_solid);
    }
    ys[static_cast<size_t>(ny_tot)] = ly + pad_xy;

    const double h_ggg = 4.0e-6;
    const double h_yig = 50.0e-9;
    zs[0] = -2.0e-6;
    zs[1] = -1.0e-6;
    for (int k = 0; k <= nz_nm; ++k) {
        zs[static_cast<size_t>(nz_bot + k)] = h_ggg * static_cast<double>(k) / static_cast<double>(nz_nm);
    }
    for (int k = 1; k <= nz_fm; ++k) {
        zs[static_cast<size_t>(nz_bot + nz_nm + k)] =
            h_ggg + h_yig * static_cast<double>(k) / static_cast<double>(nz_fm);
    }
    zs[static_cast<size_t>(nz_bot + nz_solid + 1)] = h_ggg + h_yig + 1.0e-6;
    zs[static_cast<size_t>(nz_bot + nz_solid + 2)] = h_ggg + h_yig + 2.0e-6;

    const int px = nx_tot + 1;
    const int py = ny_tot + 1;
    const int pz = nz_tot + 1;
    st.nodes_xyz.reserve(static_cast<size_t>(px * py * pz + 512) * 3u);
    for (int iz = 0; iz < pz; ++iz) {
        for (int iy = 0; iy < py; ++iy) {
            for (int ix = 0; ix < px; ++ix) {
                st.nodes_xyz.push_back(xs[static_cast<size_t>(ix)]);
                st.nodes_xyz.push_back(ys[static_cast<size_t>(iy)]);
                st.nodes_xyz.push_back(zs[static_cast<size_t>(iz)]);
            }
        }
    }
    auto nid = [&](int ix, int iy, int iz) -> uint32_t {
        return static_cast<uint32_t>(ix + px * (iy + py * iz));
    };
    auto pt = [&](uint32_t v) -> Vec3 {
        return {st.nodes_xyz[3u * v], st.nodes_xyz[3u * v + 1u], st.nodes_xyz[3u * v + 2u]};
    };
    auto add_node = [&](double x, double y, double z) -> uint32_t {
        const uint32_t id = static_cast<uint32_t>(st.nodes_xyz.size() / 3u);
        st.nodes_xyz.push_back(x);
        st.nodes_xyz.push_back(y);
        st.nodes_xyz.push_back(z);
        return id;
    };

    st.cell_offsets.push_back(0u);
    uint64_t ord = 0u;
    auto add_tet = [&](uint32_t a, uint32_t b, uint32_t c, uint32_t d, uint32_t marker) {
        const Vec3 pa = pt(a), pb = pt(b), pc = pt(c), pd = pt(d);
        const double ax = pb[0] - pa[0], ay = pb[1] - pa[1], az = pb[2] - pa[2];
        const double bx = pc[0] - pa[0], by = pc[1] - pa[1], bz = pc[2] - pa[2];
        const double cx = pd[0] - pa[0], cy = pd[1] - pa[1], cz = pd[2] - pa[2];
        const double det = ax * (by * cz - bz * cy) - ay * (bx * cz - bz * cx) + az * (bx * cy - by * cx);
        const uint32_t t0 = a;
        const uint32_t t1 = (det > 0.0) ? b : c;
        const uint32_t t2 = (det > 0.0) ? c : b;
        const uint32_t t3 = d;
        st.cell_types.push_back(FULLMAG_FEM_CELL_TET4);
        st.cell_nodes.push_back(t0);
        st.cell_nodes.push_back(t1);
        st.cell_nodes.push_back(t2);
        st.cell_nodes.push_back(t3);
        st.cell_offsets.push_back(static_cast<uint32_t>(st.cell_nodes.size()));
        st.cell_global_ordinals.push_back(ord++);
        st.cell_markers.push_back(marker);
    };
    auto add_pyramid = [&](uint32_t q0, uint32_t q1, uint32_t q2, uint32_t q3, uint32_t apex, uint32_t marker) {
        // Ensure positive Jacobian: dot((p1 - p0) x (p3 - p0), apex - p0) > 0.
        const Vec3 p0 = pt(q0), p1 = pt(q1), p3 = pt(q3), p4 = pt(apex);
        const double ux = p1[0] - p0[0], uy = p1[1] - p0[1], uz = p1[2] - p0[2];
        const double vx = p3[0] - p0[0], vy = p3[1] - p0[1], vz = p3[2] - p0[2];
        const double wx = p4[0] - p0[0], wy = p4[1] - p0[1], wz = p4[2] - p0[2];
        const double dot = (uy * vz - uz * vy) * wx + (uz * vx - ux * vz) * wy + (ux * vy - uy * vx) * wz;
        st.cell_types.push_back(FULLMAG_FEM_CELL_PYRAMID5);
        if (dot >= 0.0) {
            st.cell_nodes.push_back(q0);
            st.cell_nodes.push_back(q1);
            st.cell_nodes.push_back(q2);
            st.cell_nodes.push_back(q3);
        } else {
            st.cell_nodes.push_back(q0);
            st.cell_nodes.push_back(q3);
            st.cell_nodes.push_back(q2);
            st.cell_nodes.push_back(q1);
        }
        st.cell_nodes.push_back(apex);
        st.cell_offsets.push_back(static_cast<uint32_t>(st.cell_nodes.size()));
        st.cell_global_ordinals.push_back(ord++);
        st.cell_markers.push_back(marker);
    };

    st.facet_offsets.push_back(0u);
    uint64_t ford = 0u;
    auto add_iface_quad = [&](uint32_t a, uint32_t b, uint32_t c, uint32_t d, uint32_t marker) {
        st.facet_types.push_back(FULLMAG_FEM_FACET_QUAD4);
        st.facet_roles.push_back(FULLMAG_FEM_FACET_ROLE_MATERIAL_INTERFACE);
        st.facet_nodes.push_back(a);
        st.facet_nodes.push_back(b);
        st.facet_nodes.push_back(c);
        st.facet_nodes.push_back(d);
        st.facet_offsets.push_back(static_cast<uint32_t>(st.facet_nodes.size()));
        st.facet_global_ordinals.push_back(ford++);
        st.facet_markers.push_back(marker);
    };
    auto add_iface_tri = [&](uint32_t a, uint32_t b, uint32_t c, uint32_t marker) {
        st.facet_types.push_back(FULLMAG_FEM_FACET_TRI3);
        st.facet_roles.push_back(FULLMAG_FEM_FACET_ROLE_MATERIAL_INTERFACE);
        st.facet_nodes.push_back(a);
        st.facet_nodes.push_back(b);
        st.facet_nodes.push_back(c);
        st.facet_offsets.push_back(static_cast<uint32_t>(st.facet_nodes.size()));
        st.facet_global_ordinals.push_back(ford++);
        st.facet_markers.push_back(marker);
    };

    constexpr int kuhn[6][4] = {
        {0, 1, 3, 7}, {0, 1, 7, 5}, {0, 5, 7, 4},
        {0, 2, 7, 3}, {0, 2, 6, 7}, {0, 4, 7, 6},
    };
    // 6 brick faces with exact Kuhn cube vertex indices:
    //   0:000, 1:100, 2:010, 3:110, 4:001, 5:101, 6:011, 7:111
    // Face quads in cyclic order (q0,q1,q2,q3) and their exact Kuhn diagonal triangles!
    struct FaceSpec {
        int q[4];
        int tri1[3];
        int tri2[3];
    };
    constexpr FaceSpec faces[6] = {
        {{0, 2, 6, 4}, {0, 2, 6}, {0, 6, 4}}, // 0: x- (diag 0-6)
        {{1, 3, 7, 5}, {1, 3, 7}, {1, 7, 5}}, // 1: x+ (diag 1-7)
        {{0, 1, 5, 4}, {0, 1, 5}, {0, 5, 4}}, // 2: y- (diag 0-5)
        {{2, 3, 7, 6}, {2, 3, 7}, {2, 7, 6}}, // 3: y+ (diag 2-7)
        {{0, 1, 3, 2}, {0, 1, 3}, {0, 3, 2}}, // 4: z- (diag 0-3)
        {{4, 5, 7, 6}, {4, 5, 7}, {4, 7, 6}}, // 5: z+ (diag 4-7)
    };

    for (int iz = 0; iz < nz_tot; ++iz) {
        const bool in_z = (iz >= nz_bot && iz < nz_bot + nz_solid);
        for (int iy = 0; iy < ny_tot; ++iy) {
            const bool in_y = (iy >= 1 && iy <= ny_solid);
            for (int ix = 0; ix < nx_tot; ++ix) {
                const bool in_x = (ix >= 1 && ix <= nx_solid);
                const uint32_t v[8] = {
                    nid(ix, iy, iz),         nid(ix + 1, iy, iz),
                    nid(ix, iy + 1, iz),     nid(ix + 1, iy + 1, iz),
                    nid(ix, iy, iz + 1),     nid(ix + 1, iy, iz + 1),
                    nid(ix, iy + 1, iz + 1), nid(ix + 1, iy + 1, iz + 1),
                };

                if (in_x && in_y && in_z) {
                    // Solid Prism6 bilayer: marker=2 (GGG NM), marker=1 (YIG FM).
                    const uint32_t marker = (iz >= nz_bot + nz_nm) ? 1u : 2u;
                    const uint32_t p1[6] = {v[0], v[1], v[3], v[4], v[5], v[7]};
                    const uint32_t p2[6] = {v[0], v[3], v[2], v[4], v[7], v[6]};
                    for (const uint32_t *pr : {p1, p2}) {
                        st.cell_types.push_back(FULLMAG_FEM_CELL_PRISM6);
                        for (int k = 0; k < 6; ++k) st.cell_nodes.push_back(pr[k]);
                        st.cell_offsets.push_back(static_cast<uint32_t>(st.cell_nodes.size()));
                        st.cell_global_ordinals.push_back(ord++);
                        st.cell_markers.push_back(marker);
                    }
                    // Record MATERIAL_INTERFACE facets on dOmega_mech cap dOmega_air.
                    if (ix == 1) add_iface_quad(v[0], v[2], v[6], v[4], 101u);
                    if (ix == nx_solid) add_iface_quad(v[1], v[3], v[7], v[5], 102u);
                    if (iy == 1) add_iface_quad(v[0], v[1], v[5], v[4], 103u);
                    if (iy == ny_solid) add_iface_quad(v[2], v[3], v[7], v[6], 104u);
                    if (iz == nz_bot) {
                        add_iface_tri(v[0], v[1], v[3], 105u);
                        add_iface_tri(v[0], v[3], v[2], 105u);
                    }
                    if (iz == nz_bot + nz_solid - 1) {
                        add_iface_tri(v[4], v[5], v[7], 106u);
                        add_iface_tri(v[4], v[7], v[6], 106u);
                    }
                    continue;
                }

                // Determine if this air cell shares a quad wall with the solid Prism6 core.
                int quad_face = -1;
                if (in_z && in_y && ix == 0) quad_face = 1;                // air cell's x+ touches solid x-
                else if (in_z && in_y && ix == nx_tot - 1) quad_face = 0;  // air cell's x- touches solid x+
                else if (in_z && in_x && iy == 0) quad_face = 3;           // air cell's y+ touches solid y-
                else if (in_z && in_x && iy == ny_tot - 1) quad_face = 2;  // air cell's y- touches solid y+

                if (quad_face >= 0) {
                    // Conforming Pyramid5 transition on quad_face + 10 conforming Kuhn-diagonal Tet4s!
                    const double cx = 0.5 * (xs[static_cast<size_t>(ix)] + xs[static_cast<size_t>(ix + 1)]);
                    const double cy = 0.5 * (ys[static_cast<size_t>(iy)] + ys[static_cast<size_t>(iy + 1)]);
                    const double cz = 0.5 * (zs[static_cast<size_t>(iz)] + zs[static_cast<size_t>(iz + 1)]);
                    const uint32_t c_id = add_node(cx, cy, cz);
                    const FaceSpec &qf = faces[quad_face];
                    add_pyramid(v[qf.q[0]], v[qf.q[1]], v[qf.q[2]], v[qf.q[3]], c_id, 0u);
                    for (int f = 0; f < 6; ++f) {
                        if (f == quad_face) continue;
                        const FaceSpec &fs = faces[f];
                        add_tet(v[fs.tri1[0]], v[fs.tri1[1]], v[fs.tri1[2]], c_id, 0u);
                        add_tet(v[fs.tri2[0]], v[fs.tri2[1]], v[fs.tri2[2]], c_id, 0u);
                    }
                } else {
                    // Pure air Kuhn Tet4 decomposition (conforming with Prism6 top/bottom & lateral faces).
                    for (int t = 0; t < 6; ++t) {
                        add_tet(v[kuhn[t][0]], v[kuhn[t][1]], v[kuhn[t][2]], v[kuhn[t][3]], 0u);
                    }
                }
            }
        }
    }

    st.n_nodes = static_cast<uint32_t>(st.nodes_xyz.size() / 3u);
    st.n_elements = static_cast<uint32_t>(st.cell_types.size());
    st.n_boundary_faces = static_cast<uint32_t>(st.facet_types.size());
    return st;
}

// ---------------------------------------------------------------------------
// Task 12 HPC Probe 1: CpuMklPardisoSolver contracts, OOC, 12/6/3/4 RBMs,
//                      /proc/self/maps hygiene & GPU cuDSS parity <= 1e-11
// ---------------------------------------------------------------------------
bool probe_hpc_mkl_pardiso_contracts_and_parity(std::string &out_json, std::string &error) {
    // 1. Clamped 3x2x2 Tet4 system for mtype=2 In-Core, mtype=-2, Forced OOC, Auto OOC
    FemMeshRuntimeState box_st = build_tet4_box_state(3, 2, 2, 0.0, 0.0, 0.0, 30e-9, 20e-9, 20e-9);
    ElasticRegionMaterial mat_fm = make_hpc_probe_material(1u, true, false);
    MechanicalSubMeshSpace sp;
    if (!sp.build_from_parent(box_st, {1u}, {1u}, 1, error)) return false;
    FemElasticOperators ops;
    if (!ops.initialize(sp, {mat_fm}, {}, false, false, error)) return false;
    fullmag_fem_mech_bc_desc_v1 bc_clamp{};
    bc_clamp.facet_marker = (1u << 0u); // x-
    bc_clamp.bc_kind = kFemMechBcDirichletClamped;
    MechanicalConstraintSet cs{};
    if (!sp.resolve_boundary_conditions(ops.u_fespace(), {bc_clamp}, cs, error)) return false;
    if (!ops.initialize(sp, {mat_fm}, cs, false, false, error)) return false;
    if (!ops.assemble_base_matrices(error)) return false;

    const int n = ops.n_vdofs();
    std::vector<uint8_t> ess_mask(static_cast<size_t>(n), 0u);
    for (int d : cs.essential_dofs) {
        if (d >= 0 && d < n) ess_mask[static_cast<size_t>(d)] = 1u;
    }
    double diag_scale = 0.0;
    for (int i = 0; i < n; ++i) {
        diag_scale = std::max(diag_scale, std::abs(ops.stiffness_matrix()(i, i)));
    }
    if (!(diag_scale > 0.0)) diag_scale = 1.0;

    // 1a. SPD mtype=2 In-Core
    CpuMklPardisoSolver s_m2;
    if (!s_m2.factorize_sparse_matrix(ops.stiffness_matrix(), 2, 0, &ess_mask, diag_scale, error)) {
        return false;
    }
    const int64_t m2_mtype = s_m2.mtype();
    const int64_t m2_ip1 = s_m2.iparm(1);
    const int64_t m2_ip7 = s_m2.iparm(7);
    const int64_t m2_ip10 = s_m2.iparm(10);
    const int64_t m2_ip12 = s_m2.iparm(12);
    const int64_t m2_ip23 = s_m2.iparm(23);
    const int64_t m2_ip24 = s_m2.iparm(24);
    const int64_t m2_ip34 = s_m2.iparm(34);
    const int64_t m2_ip59 = s_m2.iparm(59);
    const std::string m2_storage = s_m2.storage_kind_label();
    const std::string m2_resolved = s_m2.resolved_linear_solver_label();
    s_m2.release();

    // 1b. Complex general mtype=13 In-Core (full_csr_with_diagonal, iparm[23]=10)
    constexpr int nc = 48;
    std::vector<int64_t> c_ia(static_cast<size_t>(nc + 1), 0);
    std::vector<int64_t> c_ja;
    std::vector<double> c_vals;
    std::vector<double> c_xref(2u * nc, 0.0);
    std::vector<double> c_rhs(2u * nc, 0.0);
    for (int i = 0; i < nc; ++i) {
        c_xref[2u * i + 0u] = std::cos(0.31 * i + 0.17);
        c_xref[2u * i + 1u] = std::sin(0.53 * i - 0.29);
    }
    for (int i = 0; i < nc; ++i) {
        std::vector<std::tuple<int64_t, double, double>> row;
        if (i > 0) row.emplace_back(i - 1, -0.70, -0.55);
        row.emplace_back(i, 4.50 + 0.05 * i, 1.20 + 0.03 * i);
        if (i + 1 < nc) row.emplace_back(i + 1, -1.10, 0.35);
        if (i == 0) row.emplace_back(nc - 1, 0.25, 0.15);
        if (i == nc - 1) row.emplace_back(0, -0.30, 0.40);
        std::sort(row.begin(), row.end(),
            [](const auto &a, const auto &b) { return std::get<0>(a) < std::get<0>(b); });
        double bre = 0.0, bim = 0.0;
        for (const auto &ent : row) {
            const int64_t j = std::get<0>(ent);
            const double ar = std::get<1>(ent);
            const double ai = std::get<2>(ent);
            c_ja.push_back(j);
            c_vals.push_back(ar);
            c_vals.push_back(ai);
            const double xr = c_xref[2u * static_cast<size_t>(j) + 0u];
            const double xi = c_xref[2u * static_cast<size_t>(j) + 1u];
            bre += ar * xr - ai * xi;
            bim += ar * xi + ai * xr;
        }
        c_rhs[2u * static_cast<size_t>(i) + 0u] = bre;
        c_rhs[2u * static_cast<size_t>(i) + 1u] = bim;
        c_ia[static_cast<size_t>(i + 1)] = static_cast<int64_t>(c_ja.size());
    }
    CpuMklPardisoSolver s_m13;
    if (!s_m13.factorize_csr(nc, 13, 0, c_ia, c_ja, c_vals, error)) return false;
    std::vector<double> c_sol(2u * nc, 0.0);
    if (!s_m13.solve_csr(c_rhs.data(), c_sol.data(), error)) return false;
    double c_err2 = 0.0, c_ref2 = 0.0;
    for (size_t k = 0; k < c_xref.size(); ++k) {
        const double d = c_sol[k] - c_xref[k];
        c_err2 += d * d;
        c_ref2 += c_xref[k] * c_xref[k];
    }
    const double m13_rel_err = std::sqrt(c_err2) / std::sqrt(c_ref2);
    const int64_t m13_mtype = s_m13.mtype();
    const int64_t m13_ip23 = s_m13.iparm(23);
    const std::string m13_storage = s_m13.storage_kind_label();
    s_m13.release();

    // 1c. Symmetric indefinite mtype=-2 (K - sigma * M)
    double tr_k = 0.0, tr_m = 0.0;
    for (int i = 0; i < n; ++i) {
        if (ess_mask[static_cast<size_t>(i)] == 0u) {
            tr_k += ops.stiffness_matrix()(i, i);
            tr_m += ops.mass_matrix()(i, i);
        }
    }
    const double sigma_indef = 0.27 * (tr_k / std::max(tr_m, 1e-30));
    std::unique_ptr<mfem::SparseMatrix> a_indef(
        mfem::Add(1.0, ops.stiffness_matrix(), -sigma_indef, ops.mass_matrix()));
    a_indef->Finalize();
    // Apply symmetric essential elimination on a_indef
    {
        const int *I = a_indef->GetI();
        const int *J = a_indef->GetJ();
        double *D = a_indef->GetData();
        for (int i = 0; i < n; ++i) {
            for (int k = I[i]; k < I[i + 1]; ++k) {
                const int j = J[k];
                if (ess_mask[static_cast<size_t>(i)] != 0u || ess_mask[static_cast<size_t>(j)] != 0u) {
                    D[k] = (i == j) ? diag_scale : 0.0;
                }
            }
        }
    }
    mfem::Vector x_indef_ref(n), b_indef(n);
    for (int i = 0; i < n; ++i) {
        x_indef_ref(i) = (ess_mask[static_cast<size_t>(i)] == 0u) ? std::sin(0.41 * i + 0.3) : 0.0;
    }
    a_indef->Mult(x_indef_ref, b_indef);
    CpuMklPardisoSolver s_mneg2;
    if (!s_mneg2.factorize_sparse_matrix(*a_indef, -2, 0, nullptr, 1.0, error)) return false;
    mfem::Vector x_indef_sol(n);
    if (!s_mneg2.solve_csr(b_indef.GetData(), x_indef_sol.GetData(), error)) return false;
    const double mneg2_rel_err = vec_rel_diff(x_indef_sol, x_indef_ref);
    const int64_t mneg2_mtype = s_mneg2.mtype();
    const int64_t mneg2_ip23 = s_mneg2.iparm(23);
    const int64_t mneg2_ip10 = s_mneg2.iparm(10);
    const int64_t mneg2_ip12 = s_mneg2.iparm(12);
    const std::string mneg2_storage = s_mneg2.storage_kind_label();
    s_mneg2.release();

    // 1d. Forced NVMe OOC (iparm[59]=2) + scratch cleanup + Auto OOC (iparm[59]=1)
    CpuMklPardisoSolver s_ooc;
    if (!s_ooc.factorize_sparse_matrix(ops.stiffness_matrix(), 2, 2, &ess_mask, diag_scale, error)) {
        return false;
    }
    const int64_t ooc_ip59 = s_ooc.iparm(59);
    const int64_t ooc_ip23 = s_ooc.iparm(23);
    const int64_t ooc_ip24 = s_ooc.iparm(24);
    const std::string ooc_resolved = s_ooc.resolved_linear_solver_label();
    const std::string ooc_dir = s_ooc.ooc_temp_dir();
    s_ooc.release();
    const bool ooc_scratch_cleaned = (!ooc_dir.empty() && !std::filesystem::exists(ooc_dir));

    CpuMklPardisoSolver s_auto_ooc;
    if (!s_auto_ooc.factorize_sparse_matrix(ops.stiffness_matrix(), 2, 1, &ess_mask, diag_scale, error)) {
        return false;
    }
    const int64_t auto_ip59 = s_auto_ooc.iparm(59);
    const int64_t auto_ip23 = s_auto_ooc.iparm(23);
    const int64_t auto_ip24 = s_auto_ooc.iparm(24);
    const bool auto_no_16mb = !s_auto_ooc.ooc_cfg_had_16mb_cap();
    s_auto_ooc.release();

    // 1e. 7 Quasistatic Physics Cases: In-Core vs Forced OOC AND vs GPU cuDSS!
    bool cudss_executed = false;
    auto run_qs_parity = [&](
        const FemMeshRuntimeState &st_in,
        const std::vector<uint32_t> &mech_markers,
        const std::set<uint32_t> &fm_markers,
        const std::vector<ElasticRegionMaterial> &mats,
        const std::vector<fullmag_fem_mech_bc_desc_v1> &bcs,
        const std::vector<MechanicalConstraintSet::NodalNormalConstraint> *oblique_rollers_opt,
        const std::vector<double> &m_soa,
        double &out_ooc_vs_incore,
        double &out_incore_vs_cudss,
        double &out_ooc_vs_cudss) -> bool
    {
        MechanicalSubMeshSpace ms;
        if (!ms.build_from_parent(st_in, mech_markers, fm_markers, 1, error)) return false;
        FemElasticOperators op;
        if (!op.initialize(ms, mats, {}, false, false, error)) return false;
        MechanicalConstraintSet cset{};
        if (!ms.resolve_boundary_conditions(op.u_fespace(), bcs, cset, error)) return false;
        if (oblique_rollers_opt != nullptr) {
            for (const auto &rc : *oblique_rollers_opt) {
                cset.general_roller_constraints.push_back(rc);
            }
        }
        if (!op.initialize(ms, mats, cset, false, false, error)) return false;
        if (!op.assemble_base_matrices(error)) return false;

        FemMechanicalSolverPolicy pol_in{};
        pol_in.resolved_kind = FemMechanicalCpuSolverKind::MklPardisoDirect;
        pol_in.mkl_ooc_mode = 0;
        pol_in.rtol = 1e-12;
        pol_in.label = "mkl_pardiso_incore";

        FemMechanicalSolverPolicy pol_ooc = pol_in;
        pol_ooc.mkl_ooc_mode = 2;
        pol_ooc.label = "mkl_pardiso_ooc";

        QuasistaticMechanicsSolver qs_in, qs_ooc;
        if (!qs_in.initialize(ms, op, cset, pol_in, error)) return false;
        if (!qs_ooc.initialize(ms, op, cset, pol_ooc, error)) return false;

        mfem::Vector u_in, f_in, u_ooc, f_ooc;
        QuasistaticSolveDiagnostics d_in{}, d_ooc{};
        if (!qs_in.solve_equilibrium(m_soa.data(), st_in.n_nodes, nullptr, u_in, f_in, d_in, error)) {
            return false;
        }
        if (!qs_ooc.solve_equilibrium(m_soa.data(), st_in.n_nodes, nullptr, u_ooc, f_ooc, d_ooc, error)) {
            return false;
        }
        out_ooc_vs_incore = vec_rel_diff(u_ooc, u_in);
        out_incore_vs_cudss = 0.0;
        out_ooc_vs_cudss = 0.0;

#if FULLMAG_HAS_CUDA_RUNTIME && defined(FULLMAG_FEM_CUDSS_ENABLED) && FULLMAG_FEM_CUDSS_ENABLED
        // Solve the exact same rotated + pinned SPD system on CUDA GPU via GpuElasticCudssSolver!
        const int nv = op.n_vdofs();
        std::unique_ptr<mfem::SparseMatrix> k_tot_owned;
        const mfem::SparseMatrix *k_tot = &op.stiffness_matrix();
        if (op.k_rot_matrix() != nullptr) {
            k_tot_owned.reset(mfem::Add(1.0, op.stiffness_matrix(), 1.0, *op.k_rot_matrix()));
            k_tot_owned->Finalize();
            k_tot = k_tot_owned.get();
        }
        NodalRotationConstraintPlan plan;
        if (!build_oblique_roller_rotation_plan(nv, cset, plan, error)) return false;
        std::unordered_map<int, double> emap;
        for (size_t k = 0; k < plan.rotated_ess_dofs.size(); ++k) {
            emap[plan.rotated_ess_dofs[k]] = plan.rotated_ess_vals[k];
        }
        for (const auto &comp : ms.components) {
            const int d_null = static_cast<int>(comp.rbm_basis_m_orthonormal.size());
            if (d_null == 6 && comp.isostatic_pin.valid) {
                const auto &pin = comp.isostatic_pin;
                for (int p = 0; p < 3; ++p) {
                    plan.node_rotations[pin.node_ids[static_cast<size_t>(p)]] = pin.q_s;
                }
                const int p0 = 3 * pin.node_ids[0];
                const int p1 = 3 * pin.node_ids[1];
                const int p2 = 3 * pin.node_ids[2];
                emap[p0 + 0] = 0.0; emap[p0 + 1] = 0.0; emap[p0 + 2] = 0.0;
                emap[p1 + 1] = 0.0; emap[p1 + 2] = 0.0; emap[p2 + 2] = 0.0;
            }
        }
        std::vector<uint8_t> emask(static_cast<size_t>(nv), 0u);
        for (const auto &kv : emap) emask[static_cast<size_t>(kv.first)] = 1u;
        for (const auto &comp : ms.components) {
            const int d_null = static_cast<int>(comp.rbm_basis_m_orthonormal.size());
            if (d_null > 0 && !(d_null == 6 && comp.isostatic_pin.valid)) {
                std::vector<std::vector<double>> rbm_rot(static_cast<size_t>(d_null));
                for (int m = 0; m < d_null; ++m) {
                    if (!plan.node_rotations.empty()) {
                        mfem::Vector rv(
                            const_cast<double *>(comp.rbm_basis_m_orthonormal[static_cast<size_t>(m)].data()),
                            nv);
                        mfem::Vector rr(nv);
                        rotate_vector_lab_to_local(plan.node_rotations, rv, rr);
                        rbm_rot[static_cast<size_t>(m)].assign(rr.GetData(), rr.GetData() + nv);
                    } else {
                        rbm_rot[static_cast<size_t>(m)] = comp.rbm_basis_m_orthonormal[static_cast<size_t>(m)];
                    }
                }
                std::vector<int> pins;
                if (!select_pivoted_rbm_pin_dofs(nv, comp.vector_dof_indices, rbm_rot, emask, pins, error)) {
                    return false;
                }
                for (int pd : pins) {
                    emap[pd] = 0.0;
                    emask[static_cast<size_t>(pd)] = 1u;
                }
            }
        }
        mfem::SparseMatrix k_rot;
        const mfem::SparseMatrix *k_use = k_tot;
        mfem::Vector f_rot;
        const mfem::Vector *f_use = &f_in;
        if (!plan.node_rotations.empty()) {
            apply_nodal_rotations_to_sparse_matrix(*k_tot, plan.node_rotations, k_rot);
            rotate_vector_lab_to_local(plan.node_rotations, f_in, f_rot);
            k_use = &k_rot;
            f_use = &f_rot;
        }
        mfem::SparseMatrix a_el(*k_use);
        a_el.Finalize();
        mfem::Vector b_el(*f_use);
        mfem::Vector u_ess(nv);
        u_ess = 0.0;
        for (const auto &kv : emap) u_ess(kv.first) = kv.second;
        mfem::Vector au_ess(nv);
        k_use->Mult(u_ess, au_ess);
        b_el -= au_ess;
        double ds = 0.0;
        for (int i = 0; i < nv; ++i) ds = std::max(ds, std::abs(a_el(i, i)));
        if (!(ds > 0.0)) ds = 1.0;
        {
            const int *I = a_el.GetI();
            const int *J = a_el.GetJ();
            double *D = a_el.GetData();
            for (int i = 0; i < nv; ++i) {
                for (int k = I[i]; k < I[i + 1]; ++k) {
                    const int j = J[k];
                    if (emask[static_cast<size_t>(i)] != 0u || emask[static_cast<size_t>(j)] != 0u) {
                        D[k] = (i == j) ? ds : 0.0;
                    }
                }
            }
        }
        for (const auto &kv : emap) b_el(kv.first) = ds * kv.second;

        mfem::Vector u_gpu_rot(nv), u_gpu(nv);
        if (!solve_spd_system_with_gpu_cudss(a_el, b_el, u_gpu_rot, error)) return false;
        if (!plan.node_rotations.empty()) {
            rotate_vector_local_to_lab(plan.node_rotations, u_gpu_rot, u_gpu);
        } else {
            u_gpu = u_gpu_rot;
        }
        qs_in.project_rbm_m_orthogonal(u_gpu);
        for (size_t k = 0; k < cset.essential_dofs.size(); ++k) {
            const int d = cset.essential_dofs[k];
            if (d >= 0 && d < nv) {
                u_gpu(d) = (k < cset.essential_values.size()) ? cset.essential_values[k] : 0.0;
            }
        }
        if (!plan.node_roller_normals.empty()) {
            project_vector_oblique_rollers(plan, u_gpu);
        }
        cudss_executed = true;
        out_incore_vs_cudss = vec_rel_diff(u_in, u_gpu);
        out_ooc_vs_cudss = vec_rel_diff(u_ooc, u_gpu);
#endif
        return true;
    };

    auto make_uniform_m_soa = [](uint32_t n_nodes, double mx, double my, double mz) {
        std::vector<double> m(3u * n_nodes, 0.0);
        for (uint32_t i = 0; i < n_nodes; ++i) {
            m[0u * n_nodes + i] = mx;
            m[1u * n_nodes + i] = my;
            m[2u * n_nodes + i] = mz;
        }
        return m;
    };

    const double inv_s2 = 1.0 / std::sqrt(2.0);
    double d_1b_ooc = 0, d_1b_gpu = 0, d_1b_og = 0;
    if (!run_qs_parity(box_st, {1u}, {1u}, {mat_fm}, {}, nullptr,
            make_uniform_m_soa(box_st.n_nodes, inv_s2, inv_s2, 0.0), d_1b_ooc, d_1b_gpu, d_1b_og)) {
        return false;
    }

    // Two disjoint free bodies (12 RBMs)
    FemMeshRuntimeState box_b = build_tet4_box_state(2, 2, 2, 60e-9, 0.0, 0.0, 25e-9, 20e-9, 20e-9,
        [](double, double, double) -> uint32_t { return 2u; });
    FemMeshRuntimeState two_st = merge_disjoint_states(box_st, box_b);
    ElasticRegionMaterial mat_fm2 = make_hpc_probe_material(2u, true, false, -5.0e6, -6.0e6);
    double d_2b_ooc = 0, d_2b_gpu = 0, d_2b_og = 0;
    if (!run_qs_parity(two_st, {1u, 2u}, {1u, 2u}, {mat_fm, mat_fm2}, {}, nullptr,
            make_uniform_m_soa(two_st.n_nodes, inv_s2, 0.5, 0.5), d_2b_ooc, d_2b_gpu, d_2b_og)) {
        return false;
    }

    // Clamped body 1 + free body 2 (6 RBMs)
    fullmag_fem_mech_bc_desc_v1 bc_clamp_r1{};
    bc_clamp_r1.facet_marker = (1u << 0u) | (1u << 16u); // x- of region 1
    bc_clamp_r1.bc_kind = kFemMechBcDirichletClamped;
    double d_cf_ooc = 0, d_cf_gpu = 0, d_cf_og = 0;
    if (!run_qs_parity(two_st, {1u, 2u}, {1u, 2u}, {mat_fm, mat_fm2}, {bc_clamp_r1}, nullptr,
            make_uniform_m_soa(two_st.n_nodes, inv_s2, inv_s2, 0.0), d_cf_ooc, d_cf_gpu, d_cf_og)) {
        return false;
    }

    // Cardinal RollerSymmetry on z- (3 RBMs)
    fullmag_fem_mech_bc_desc_v1 bc_roller_z{};
    bc_roller_z.facet_marker = (1u << 4u); // z-
    bc_roller_z.bc_kind = kFemMechBcSlipNormal;
    double d_rol_ooc = 0, d_rol_gpu = 0, d_rol_og = 0;
    if (!run_qs_parity(box_st, {1u}, {1u}, {mat_fm}, {bc_roller_z}, nullptr,
            make_uniform_m_soa(box_st.n_nodes, inv_s2, inv_s2, 0.0), d_rol_ooc, d_rol_gpu, d_rol_og)) {
        return false;
    }

    // Oblique RollerSymmetry (n = (1,1,0)/sqrt(2) on x+ face, clamped on x- face)
    std::vector<MechanicalConstraintSet::NodalNormalConstraint> ob_rollers;
    for (uint32_t v = 0; v < box_st.n_nodes; ++v) {
        if (std::abs(box_st.nodes_xyz[3u * v] - 30e-9) < 1e-12) {
            MechanicalConstraintSet::NodalNormalConstraint rc{};
            rc.node_id = static_cast<int>(v);
            rc.unit_normal = {inv_s2, inv_s2, 0.0};
            ob_rollers.push_back(rc);
        }
    }
    double d_ob_ooc = 0, d_ob_gpu = 0, d_ob_og = 0;
    if (!run_qs_parity(box_st, {1u}, {1u}, {mat_fm}, {bc_clamp}, &ob_rollers,
            make_uniform_m_soa(box_st.n_nodes, inv_s2, inv_s2, 0.0), d_ob_ooc, d_ob_gpu, d_ob_og)) {
        return false;
    }

    // Free uniaxial body with K_rot(m) on easy axis z (exact 4 RBMs!)
    ElasticRegionMaterial mat_krot = make_hpc_probe_material(
        1u, true, true, -7.0e6, -7.0e6, 5.0e6, {0.0, 0.0, 1.0});
    double d_kr_ooc = 0, d_kr_gpu = 0, d_kr_og = 0;
    if (!run_qs_parity(box_st, {1u}, {1u}, {mat_krot}, {}, nullptr,
            make_uniform_m_soa(box_st.n_nodes, 0.0, 0.0, 1.0), d_kr_ooc, d_kr_gpu, d_kr_og)) {
        return false;
    }

    // Non-zero Dirichlet on x+ (u_x = 1e-11) + clamped on x-
    fullmag_fem_mech_bc_desc_v1 bc_nz{};
    bc_nz.facet_marker = (1u << 1u); // x+
    bc_nz.bc_kind = kFemMechBcDirichletClamped;
    bc_nz.value_xyz[0] = 1.0e-11;
    bc_nz.value_xyz[1] = 0.0;
    bc_nz.value_xyz[2] = 0.0;
    double d_nz_ooc = 0, d_nz_gpu = 0, d_nz_og = 0;
    if (!run_qs_parity(box_st, {1u}, {1u}, {mat_fm}, {bc_clamp, bc_nz}, nullptr,
            make_uniform_m_soa(box_st.n_nodes, inv_s2, inv_s2, 0.0), d_nz_ooc, d_nz_gpu, d_nz_og)) {
        return false;
    }

    // Live /proc/self/maps check inside running MKL PARDISO process!
    const FemOmpRuntimeMapsReport maps = inspect_fem_proc_self_maps_omp_hygiene();

    std::ostringstream oss;
    oss << std::setprecision(16)
        << "{"
        << "\"ok\":true,"
        << "\"mtype2_incore_mtype\":" << m2_mtype << ","
        << "\"mtype2_incore_iparm1\":" << m2_ip1 << ","
        << "\"mtype2_incore_iparm7\":" << m2_ip7 << ","
        << "\"mtype2_incore_iparm10\":" << m2_ip10 << ","
        << "\"mtype2_incore_iparm12\":" << m2_ip12 << ","
        << "\"mtype2_incore_iparm23\":" << m2_ip23 << ","
        << "\"mtype2_incore_iparm24\":" << m2_ip24 << ","
        << "\"mtype2_incore_iparm34\":" << m2_ip34 << ","
        << "\"mtype2_incore_iparm59\":" << m2_ip59 << ","
        << "\"mtype2_incore_storage\":\"" << m2_storage << "\","
        << "\"mtype2_incore_resolved_solver\":\"" << m2_resolved << "\","
        << "\"mtype13_complex_mtype\":" << m13_mtype << ","
        << "\"mtype13_complex_iparm23\":" << m13_ip23 << ","
        << "\"mtype13_complex_storage\":\"" << m13_storage << "\","
        << "\"mtype13_complex_rel_err\":" << m13_rel_err << ","
        << "\"mtype_neg2_mtype\":" << mneg2_mtype << ","
        << "\"mtype_neg2_iparm23\":" << mneg2_ip23 << ","
        << "\"mtype_neg2_iparm10\":" << mneg2_ip10 << ","
        << "\"mtype_neg2_iparm12\":" << mneg2_ip12 << ","
        << "\"mtype_neg2_storage\":\"" << mneg2_storage << "\","
        << "\"mtype_neg2_rel_err\":" << mneg2_rel_err << ","
        << "\"ooc_forced_iparm59\":" << ooc_ip59 << ","
        << "\"ooc_forced_iparm23\":" << ooc_ip23 << ","
        << "\"ooc_forced_iparm24\":" << ooc_ip24 << ","
        << "\"ooc_forced_resolved_solver\":\"" << ooc_resolved << "\","
        << "\"ooc_scratch_cleaned\":" << (ooc_scratch_cleaned ? "true" : "false") << ","
        << "\"auto_ooc_iparm59\":" << auto_ip59 << ","
        << "\"auto_ooc_iparm23\":" << auto_ip23 << ","
        << "\"auto_ooc_iparm24\":" << auto_ip24 << ","
        << "\"auto_ooc_no_16mb_cap\":" << (auto_no_16mb ? "true" : "false") << ","
        << "\"free_1body_6rbm_ooc_vs_incore\":" << d_1b_ooc << ","
        << "\"two_free_bodies_12rbm_ooc_vs_incore\":" << d_2b_ooc << ","
        << "\"clamped_plus_free_6rbm_ooc_vs_incore\":" << d_cf_ooc << ","
        << "\"roller_3rbm_ooc_vs_incore\":" << d_rol_ooc << ","
        << "\"oblique_roller_ooc_vs_incore\":" << d_ob_ooc << ","
        << "\"krot_easy_axis_4rbm_ooc_vs_incore\":" << d_kr_ooc << ","
        << "\"nonzero_dirichlet_ooc_vs_incore\":" << d_nz_ooc << ","
        << "\"cudss_parity_executed\":" << (cudss_executed ? "true" : "false") << ","
        << "\"free_1body_6rbm_vs_cudss\":" << d_1b_gpu << ","
        << "\"two_free_bodies_12rbm_vs_cudss\":" << d_2b_gpu << ","
        << "\"clamped_plus_free_6rbm_vs_cudss\":" << d_cf_gpu << ","
        << "\"oblique_roller_vs_cudss\":" << d_ob_gpu << ","
        << "\"krot_easy_axis_4rbm_vs_cudss\":" << d_kr_gpu << ","
        << "\"nonzero_dirichlet_vs_cudss\":" << d_nz_gpu << ","
        << "\"ooc_two_free_bodies_12rbm_vs_cudss\":" << d_2b_og << ","
        << "\"proc_maps_has_libgomp\":" << (maps.has_libgomp ? "true" : "false") << ","
        << "\"proc_maps_has_libiomp5\":" << (maps.has_libiomp5 ? "true" : "false") << ","
        << "\"proc_maps_has_mkl_gnu_thread\":" << (maps.has_mkl_gnu_thread ? "true" : "false") << ","
        << "\"proc_maps_has_mkl_intel_thread\":" << (maps.has_mkl_intel_thread ? "true" : "false") << ","
        << "\"proc_maps_libgomp_path\":\"" << json_escape(maps.libgomp_path) << "\""
        << "}";
    out_json = oss.str();
    return true;
}

// ---------------------------------------------------------------------------
// Task 12 HPC Probe 2: Frozen-Factor PCG + mkl_sparse_d_mv Inspector-Executor
//                      + Audit 06 Appendix B + free-body elastodynamics cM > 0
// ---------------------------------------------------------------------------
bool probe_hpc_mkl_frozen_pcg_and_spmv(std::string &out_json, std::string &error) {
    // 1. MklInspectorExecutorSpMV accuracy check vs mfem::SparseMatrix::Mult
    FemMeshRuntimeState box_st = build_tet4_box_state(4, 3, 2, 0.0, 0.0, 0.0, 40e-9, 30e-9, 20e-9);
    ElasticRegionMaterial mat_fm = make_hpc_probe_material(1u, true, false);
    MechanicalSubMeshSpace sp;
    if (!sp.build_from_parent(box_st, {1u}, {1u}, 1, error)) return false;
    FemElasticOperators ops;
    if (!ops.initialize(sp, {mat_fm}, {}, false, false, error)) return false;
    fullmag_fem_mech_bc_desc_v1 bc_clamp{};
    bc_clamp.facet_marker = (1u << 0u);
    bc_clamp.bc_kind = kFemMechBcDirichletClamped;
    MechanicalConstraintSet cs{};
    if (!sp.resolve_boundary_conditions(ops.u_fespace(), {bc_clamp}, cs, error)) return false;
    if (!ops.initialize(sp, {mat_fm}, cs, false, false, error)) return false;
    if (!ops.assemble_base_matrices(error)) return false;

    const int n = ops.n_vdofs();
    MklCsrMatrixData k_upper;
    if (!upper_triangle_csr_with_diagonal(ops.stiffness_matrix(), nullptr, 1.0, k_upper, error)) {
        return false;
    }
    MklInspectorExecutorSpMV spmv;
    if (!spmv.initialize(k_upper.n, k_upper.storage, k_upper.ia, k_upper.ja, k_upper.values, 1000, error)) {
        return false;
    }
    mfem::Vector x_test(n), y_mfem(n), y_mkl(n);
    for (int i = 0; i < n; ++i) x_test(i) = std::sin(0.29 * i + 0.11);
    ops.stiffness_matrix().Mult(x_test, y_mfem);
    if (!spmv.apply(x_test.GetData(), y_mkl.GetData(), 1.0, 0.0, error)) return false;
    const double spmv_rel_err = vec_rel_diff(y_mkl, y_mfem);
    spmv.release();

    // 2. Exact 06 Appendix B frozen_pcg() counterexample on CpuMklPardisoSolver
    double appb_res6 = 0.0;
    double appb_res_final = 0.0;
    {
        constexpr int na = 9;
        constexpr double tau = 1.25;
        const double centre = 0.5 * (1.0 + tau * tau);
        const double side = 0.25 * (tau * tau - 1.0);
        const double scale[na] = {1, 1, 1, 1, 1, 1, 100, 1, 1};
        double ref_m[na][na]{}, act_m[na][na]{}, M_m[na][na]{}, K_m[na][na]{};
        for (int i = 0; i < na; ++i) {
            ref_m[i][i] = scale[i] * scale[i];
            act_m[i][i] = scale[i] * centre * scale[i];
            if (i + 1 < na) {
                act_m[i][i + 1] = scale[i] * side * scale[i + 1];
                act_m[i + 1][i] = act_m[i][i + 1];
            }
        }
        const double denom = tau * tau - 1.0;
        for (int i = 0; i < na; ++i) {
            for (int j = 0; j < na; ++j) {
                K_m[i][j] = (act_m[i][j] - ref_m[i][j]) / denom;
                M_m[i][j] = ref_m[i][j] - K_m[i][j];
            }
        }
        MklUnionUpperCsrTriple tr{};
        tr.n = na;
        tr.ia.assign(static_cast<size_t>(na + 1), 0);
        for (int i = 0; i < na; ++i) {
            for (int j = i; j < na; ++j) {
                if (j - i <= 1) {
                    tr.ja.push_back(j);
                    tr.m_val.push_back(M_m[i][j]);
                    tr.d_val.push_back(0.0);
                    tr.k_val.push_back(K_m[i][j]);
                }
            }
            tr.ia[static_cast<size_t>(i + 1)] = static_cast<int64_t>(tr.ja.size());
        }
        double col_last_norm = 0.0;
        for (int i = 0; i < na; ++i) col_last_norm += act_m[i][na - 1] * act_m[i][na - 1];
        col_last_norm = std::sqrt(col_last_norm);
        std::vector<double> x0(na, 0.0), rhs(na, 0.0);
        x0[na - 1] = 1.0e6 / col_last_norm;
        for (int i = 0; i < na; ++i) {
            double s = 0.0;
            for (int j = 0; j < na; ++j) s += act_m[i][j] * x0[j];
            rhs[i] = s;
        }
        rhs[0] += 1.0;

        CpuMklPardisoConfig cfg{};
        cfg.rel_tol = 1.0e-11;
        cfg.abs_tol = 1.0e-22;
        cfg.dt_refactor_min_ratio = 0.80;
        cfg.dt_refactor_max_ratio = 1.25;
        cfg.max_frozen_pcg_iters = 12u;

        CpuMklPardisoSolver appb_solver;
        if (!appb_solver.initialize_dynamic_operators(tr, cfg, 1.0, 0.0, 1.0, 1.0, false, error)) {
            return false;
        }
        CpuMklFrozenPcgResult fres{};
        if (!appb_solver.solve_dynamic_frozen_pcg(
                rhs.data(), x0.data(), true, tau, 1.0, 0.0, tau * tau, false, true, true, fres, error)) {
            return false;
        }
        if (fres.iter_rel_residual_history.size() > 6u) {
            appb_res6 = fres.iter_rel_residual_history[6];
        }
        appb_res_final = fres.true_rel_residual;
    }

    // 3. Real 3D FEM (M, D, K) dt jumps: [0.80, 1.25] (budget 12), [0.50, 2.00] (budget 24),
    //    and budget exhaustion automatic refactorization!
    std::vector<uint8_t> ess_mask(static_cast<size_t>(n), 0u);
    for (int d : cs.essential_dofs) {
        if (d >= 0 && d < n) ess_mask[static_cast<size_t>(d)] = 1u;
    }
    MklUnionUpperCsrTriple fem_triple;
    double ess_diag_m = 1.0;
    if (!build_union_upper_csr_triple(
            ops.mass_matrix(), ops.damping_matrix(), ops.stiffness_matrix(),
            nullptr, ess_mask, fem_triple, ess_diag_m, error)) {
        return false;
    }
    std::vector<double> dyn_rhs(static_cast<size_t>(n), 0.0);
    for (int i = 0; i < n; ++i) {
        if (ess_mask[static_cast<size_t>(i)] == 0u) {
            dyn_rhs[static_cast<size_t>(i)] = std::sin(0.37 * (i + 1)) * 1.0e-7;
        }
    }
    const double dt_ref = 2.0e-13;
    const double rho_inf = 0.8;
    const double am = (2.0 * rho_inf - 1.0) / (rho_inf + 1.0);
    const double af = rho_inf / (rho_inf + 1.0);
    const double gamma = 0.5 - am + af;
    const double beta = 0.25 * (1.0 - am + af) * (1.0 - am + af);
    auto ga_coeffs = [&](double dt, double &cM, double &cD, double &cK) {
        cM = 1.0 - am;
        cD = (1.0 - af) * gamma * dt;
        cK = (1.0 - af) * beta * dt * dt;
    };
    double cM0, cD0, cK0;
    ga_coeffs(dt_ref, cM0, cD0, cK0);

    // 3a. Window [0.80, 1.25], budget 12
    CpuMklPardisoConfig cfg12{};
    cfg12.rel_tol = 1.0e-11;
    cfg12.abs_tol = 1.0e-22;
    cfg12.dt_refactor_min_ratio = 0.80;
    cfg12.dt_refactor_max_ratio = 1.25;
    cfg12.max_frozen_pcg_iters = 12u;
    CpuMklPardisoSolver dyn12;
    if (!dyn12.initialize_dynamic_operators(fem_triple, cfg12, cM0, cD0, cK0, dt_ref, false, error)) {
        return false;
    }
    std::vector<double> sol_tmp(static_cast<size_t>(n), 0.0);
    auto run_jump = [&](CpuMklPardisoSolver &slv, double ratio, CpuMklFrozenPcgResult &out_r, uint32_t &out_dref) -> bool {
        const uint32_t before = slv.dt_refactor_count();
        const double dt = dt_ref * ratio;
        double cM, cD, cK;
        ga_coeffs(dt, cM, cD, cK);
        std::fill(sol_tmp.begin(), sol_tmp.end(), 0.0);
        if (!slv.solve_dynamic_frozen_pcg(
                dyn_rhs.data(), sol_tmp.data(), false, dt, cM, cD, cK, false, true, false, out_r, error)) {
            return false;
        }
        out_dref = slv.dt_refactor_count() - before;
        return true;
    };
    CpuMklFrozenPcgResult r080{}, r125{}, r050{}, r200{}, rexh{};
    uint32_t ref080 = 0, ref125 = 0, ref050 = 0, ref200 = 0, refexh = 0;
    if (!run_jump(dyn12, 0.80, r080, ref080) || !run_jump(dyn12, 1.25, r125, ref125)) return false;

    // 3b. Window [0.50, 2.00], budget 24
    CpuMklPardisoConfig cfg24 = cfg12;
    cfg24.dt_refactor_min_ratio = 0.50;
    cfg24.dt_refactor_max_ratio = 2.00;
    cfg24.max_frozen_pcg_iters = 24u;
    CpuMklPardisoSolver dyn24;
    if (!dyn24.initialize_dynamic_operators(fem_triple, cfg24, cM0, cD0, cK0, dt_ref, false, error)) {
        return false;
    }
    if (!run_jump(dyn24, 0.50, r050, ref050) || !run_jump(dyn24, 2.00, r200, ref200)) return false;

    // 3c. Budget exhaustion auto-refactor (budget=1 inside wide window [0.2, 5.0])
    CpuMklPardisoConfig cfg_exh = cfg12;
    cfg_exh.dt_refactor_min_ratio = 0.20;
    cfg_exh.dt_refactor_max_ratio = 5.00;
    cfg_exh.max_frozen_pcg_iters = 1u;
    CpuMklPardisoSolver dyn_exh;
    if (!dyn_exh.initialize_dynamic_operators(fem_triple, cfg_exh, cM0, cD0, cK0, dt_ref, false, error)) {
        return false;
    }
    if (!run_jump(dyn_exh, 2.00, rexh, refexh)) return false;
    const bool exh_triggered = (rexh.triggered_refactor && refexh >= 1u);

    // 3d. Femtosecond dt_ref = 1.0e-14 s (10 fs) jump test:
    //     cK ~ 0.17 * dt^2 ~ 1.7e-29 << 1e-15; verifies pure-relative coeffs_changed
    //     genuinely updates K_tilde(dt) and spmv_ (NOT stale 1-iter convergence!) and
    //     matches an independent freshly-factorized direct solve to <= 1e-11!
    const double dt_fs_ref = 1.0e-14; // 10 fs
    double cM_fs0, cD_fs0, cK_fs0;
    ga_coeffs(dt_fs_ref, cM_fs0, cD_fs0, cK_fs0);
    CpuMklPardisoConfig cfg_fs = cfg24;
    cfg_fs.abs_tol = 1.0e-30;
    CpuMklPardisoSolver dyn_fs;
    if (!dyn_fs.initialize_dynamic_operators(fem_triple, cfg_fs, cM_fs0, cD_fs0, cK_fs0, dt_fs_ref, false, error)) {
        return false;
    }
    auto solve_exact_direct_at_dt = [&](double dt, std::vector<double> &out_x_exact) -> bool {
        double cM, cD, cK;
        ga_coeffs(dt, cM, cD, cK);
        std::vector<double> k_vals(fem_triple.ja.size(), 0.0);
        for (size_t k = 0; k < fem_triple.ja.size(); ++k) {
            k_vals[k] = cM * fem_triple.m_val[k] + cD * fem_triple.d_val[k] + cK * fem_triple.k_val[k];
        }
        CpuMklPardisoSolver exact_slv;
        if (!exact_slv.factorize_csr(n, 2, 0, fem_triple.ia, fem_triple.ja, k_vals, error)) {
            return false;
        }
        out_x_exact.assign(static_cast<size_t>(n), 0.0);
        return exact_slv.solve_csr(dyn_rhs.data(), out_x_exact.data(), error);
    };
    auto rel_vec_diff = [&](const std::vector<double> &a, const std::vector<double> &b) -> double {
        double d2 = 0.0, b2 = 0.0;
        for (size_t i = 0; i < a.size(); ++i) {
            const double d = a[i] - b[i];
            d2 += d * d;
            b2 += b[i] * b[i];
        }
        return std::sqrt(d2) / std::max(std::sqrt(b2), 1e-300);
    };
    auto run_fs_jump = [&](CpuMklPardisoSolver &slv, double dt_jump, CpuMklFrozenPcgResult &out_r,
                           double &out_vs_exact, uint32_t &out_dref) -> bool {
        const uint32_t before = slv.dt_refactor_count();
        double cM, cD, cK;
        ga_coeffs(dt_jump, cM, cD, cK);
        std::vector<double> x_frozen(static_cast<size_t>(n), 0.0);
        if (!slv.solve_dynamic_frozen_pcg(
                dyn_rhs.data(), x_frozen.data(), false, dt_jump, cM, cD, cK, false, true, false, out_r, error)) {
            return false;
        }
        out_dref = slv.dt_refactor_count() - before;
        std::vector<double> x_exact;
        if (!solve_exact_direct_at_dt(dt_jump, x_exact)) return false;
        out_vs_exact = rel_vec_diff(x_frozen, x_exact);
        return true;
    };
    CpuMklFrozenPcgResult fs_r125{}, fs_r050{}, fs_r200{}, fs_rexh{};
    double fs_err125 = 1.0, fs_err050 = 1.0, fs_err200 = 1.0, fs_errexh = 1.0;
    uint32_t fs_ref125 = 0, fs_ref050 = 0, fs_ref200 = 0, fs_refexh = 0;
    if (!run_fs_jump(dyn_fs, 1.25e-14, fs_r125, fs_err125, fs_ref125)) return false;
    if (!run_fs_jump(dyn_fs, 0.50e-14, fs_r050, fs_err050, fs_ref050)) return false;
    if (!run_fs_jump(dyn_fs, 2.00e-14, fs_r200, fs_err200, fs_ref200)) return false;

    CpuMklPardisoConfig cfg_fs_exh = cfg_fs;
    cfg_fs_exh.dt_refactor_min_ratio = 0.20;
    cfg_fs_exh.dt_refactor_max_ratio = 5.00;
    cfg_fs_exh.max_frozen_pcg_iters = 1u;
    CpuMklPardisoSolver dyn_fs_exh;
    if (!dyn_fs_exh.initialize_dynamic_operators(
            fem_triple, cfg_fs_exh, cM_fs0, cD_fs0, cK_fs0, dt_fs_ref, false, error)) {
        return false;
    }
    if (!run_fs_jump(dyn_fs_exh, 2.00e-14, fs_rexh, fs_errexh, fs_refexh)) return false;
    const bool fs_exh_triggered = (fs_rexh.triggered_refactor && fs_refexh >= 1u);

    // 4. Free-body elastodynamics (cM > 0): ZERO essential BCs, ZERO RBM pinning!
    // Apply uniform unbalanced net force F_x -> verify exact center-of-mass momentum M * v_cm == F_net * t!
    bool free_dyn_ok = false;
    {
        FemMeshRuntimeState free_st = build_tet4_box_state(2, 2, 2, 0.0, 0.0, 0.0, 20e-9, 20e-9, 20e-9);
        ElasticRegionMaterial mat_nodamp = make_hpc_probe_material(1u, false, false);
        mat_nodamp.eta_m_per_s = 0.0;
        mat_nodamp.eta_lab = {};
        mat_nodamp.has_kelvin_voigt = false;
        MechanicalSubMeshSpace sp_free;
        if (!sp_free.build_from_parent(free_st, {1u}, {}, 1, error)) return false;
        FemElasticOperators op_free;
        if (!op_free.initialize(sp_free, {mat_nodamp}, {}, false, false, error)) return false;
        if (!op_free.assemble_base_matrices(error)) return false;

        FemMechanicalSolverPolicy pol_mkl{};
        pol_mkl.resolved_kind = FemMechanicalCpuSolverKind::MklPardisoDirect;
        pol_mkl.mkl_ooc_mode = 0;
        pol_mkl.rtol = 1e-12;
        pol_mkl.label = "mkl_pardiso_incore";

        GeneralizedAlphaStepper stepper;
        if (!stepper.initialize(
                sp_free, op_free, MechanicalConstraintSet{}, pol_mkl,
                kFemMechSchemeGeneralizedAlpha, 1.0, nullptr, nullptr, nullptr, error)) {
            return false;
        }
        const int nf = op_free.n_vdofs();
        // Consistent body force along +x: f_ext = M * a_const (so exact analytic solution is pure rigid-body acceleration!)
        mfem::Vector a_const(nf), f_unbal(nf);
        a_const = 0.0;
        const double a0 = 1.0e14; // m/s^2
        for (int i = 0; i < nf; i += 3) a_const(i) = a0;
        op_free.mass_matrix().Mult(a_const, f_unbal);

        if (!stepper.initialize_acceleration(0.0, nullptr, 0u, &f_unbal, error)) return false;
        const double dt_f = 1.0e-13;
        ElastodynamicsStepDiagnostics sdiag{};
        for (int step = 1; step <= 4; ++step) {
            if (!stepper.advance_step(step * dt_f, dt_f, nullptr, 0u, &f_unbal, sdiag, error)) {
                return false;
            }
        }
        const double t_end = 4.0 * dt_f;
        const double u_exact = 0.5 * a0 * t_end * t_end;
        const double v_exact = a0 * t_end;
        double max_u_err = 0.0, max_v_err = 0.0;
        for (int i = 0; i < nf; i += 3) {
            max_u_err = std::max(max_u_err, std::abs(stepper.u()(i) - u_exact) / u_exact);
            max_v_err = std::max(max_v_err, std::abs(stepper.v()(i) - v_exact) / v_exact);
        }
        free_dyn_ok = (max_u_err <= 1e-11 && max_v_err <= 1e-11);
    }

    std::ostringstream oss;
    oss << std::setprecision(16)
        << "{"
        << "\"ok\":true,"
        << "\"spmv_inspector_executor_ok\":" << (spmv_rel_err <= 1e-14 ? "true" : "false") << ","
        << "\"spmv_rel_err\":" << spmv_rel_err << ","
        << "\"audit_b_counterexample_6iter_res\":" << appb_res6 << ","
        << "\"audit_b_counterexample_converged_res\":" << appb_res_final << ","
        << "\"jump_080_refactors\":" << ref080 << ","
        << "\"jump_080_iters\":" << r080.pcg_iters << ","
        << "\"jump_080_true_rel_res\":" << r080.true_rel_residual << ","
        << "\"jump_125_refactors\":" << ref125 << ","
        << "\"jump_125_iters\":" << r125.pcg_iters << ","
        << "\"jump_125_true_rel_res\":" << r125.true_rel_residual << ","
        << "\"jump_050_refactors\":" << ref050 << ","
        << "\"jump_050_iters\":" << r050.pcg_iters << ","
        << "\"jump_050_true_rel_res\":" << r050.true_rel_residual << ","
        << "\"jump_200_refactors\":" << ref200 << ","
        << "\"jump_200_iters\":" << r200.pcg_iters << ","
        << "\"jump_200_true_rel_res\":" << r200.true_rel_residual << ","
        << "\"budget_exhaustion_triggered_refactor\":" << (exh_triggered ? "true" : "false") << ","
        << "\"budget_exhaustion_true_rel_res\":" << rexh.true_rel_residual << ","
        << "\"fs10_jump_125_iters\":" << fs_r125.pcg_iters << ","
        << "\"fs10_jump_125_refactors\":" << fs_ref125 << ","
        << "\"fs10_jump_125_vs_exact\":" << fs_err125 << ","
        << "\"fs10_jump_050_iters\":" << fs_r050.pcg_iters << ","
        << "\"fs10_jump_050_refactors\":" << fs_ref050 << ","
        << "\"fs10_jump_050_vs_exact\":" << fs_err050 << ","
        << "\"fs10_jump_200_iters\":" << fs_r200.pcg_iters << ","
        << "\"fs10_jump_200_refactors\":" << fs_ref200 << ","
        << "\"fs10_jump_200_vs_exact\":" << fs_err200 << ","
        << "\"fs10_budget_exhaustion_triggered_refactor\":" << (fs_exh_triggered ? "true" : "false") << ","
        << "\"fs10_budget_exhaustion_vs_exact\":" << fs_errexh << ","
        << "\"elastodynamics_free_body_no_rbm_pin_ok\":" << (free_dyn_ok ? "true" : "false")
        << "}";
    out_json = oss.str();
    return true;
}

// ---------------------------------------------------------------------------
// Task 12 HPC Probe 3: 4-Rank MPI 3-Constraint ParMETIS (ncon = 3) +
//                      mfem::ParSubMesh::CreateFromDomain on YIG(50nm)/GGG(4um) + Airbox
// ---------------------------------------------------------------------------
bool probe_hpc_parmetis_ncon3_yig_ggg_airbox(std::string &out_json, std::string &error) {
#ifndef MFEM_USE_MPI
    error = "parmetis_ncon3_yig_ggg_airbox requires MFEM built with MPI";
    return false;
#else
    ensure_mpi_initialized();
    if (!configure_hypre_host_policy(error)) return false;
    mfem::Hypre::Init();

    FemMeshRuntimeState st = build_conforming_yig_ggg_airbox_state(12, 12, 6, 2);
    DistributedMultidomainPartitionResult pres{};
    if (!partition_multidomain_mesh_parmetis_ncon3(
            MPI_COMM_WORLD, st, {1u}, {1u, 2u}, 1, 1, pres, error)) {
        return false;
    }

    if (pres.mpi_rank != 0) {
        out_json.clear();
        return true;
    }
    const double iface_cut_ratio = (pres.interface_faces_total > 0)
        ? (static_cast<double>(pres.interface_faces_cut) / static_cast<double>(pres.interface_faces_total))
        : 0.0;
    auto write_int_array = [](std::ostringstream &os, const std::vector<int> &v) {
        os << "[";
        for (size_t i = 0; i < v.size(); ++i) {
            if (i > 0) os << ",";
            os << v[i];
        }
        os << "]";
    };
    std::ostringstream oss;
    oss << std::setprecision(16)
        << "{"
        << "\"ok\":true,"
        << "\"case\":\"parmetis_ncon3_yig_ggg_airbox\","
        << "\"mpi_size\":" << pres.mpi_size << ","
        << "\"ncon\":" << pres.ncon << ","
        << "\"interface_adjwgt\":" << pres.interface_adjwgt << ","
        << "\"ubvec\":[" << pres.ubvec[0] << "," << pres.ubvec[1] << "," << pres.ubvec[2] << "],"
        << "\"rank_fm_elems\":";
    write_int_array(oss, pres.rank_fm_elems);
    oss << ",\"rank_mech_elems\":";
    write_int_array(oss, pres.rank_mech_elems);
    oss << ",\"rank_total_elems\":";
    write_int_array(oss, pres.rank_total_elems);
    oss << ",\"fm_max_rel_dev\":" << pres.fm_max_rel_dev << ","
        << "\"mech_max_rel_dev\":" << pres.mech_max_rel_dev << ","
        << "\"par_submesh_pyramid5_count\":" << pres.par_submesh_pyramid5_count << ","
        << "\"par_submesh_air_only_vertex_count\":" << pres.par_submesh_air_only_vertex_count << ","
        << "\"reconstructed_interface_face_count\":" << pres.reconstructed_interface_face_count << ","
        << "\"facekey_mismatch_count\":" << pres.facekey_mismatch_count << ","
        << "\"interface_faces_total\":" << pres.interface_faces_total << ","
        << "\"interface_faces_cut\":" << pres.interface_faces_cut << ","
        << "\"interface_cut_ratio\":" << iface_cut_ratio
        << "}";
    out_json = oss.str();
    return true;
#endif
}

#ifdef MFEM_USE_MPI
// The global true-DOF numbers change with the partition. Bind each P1 owner
// to the same parent vertex and Cartesian component on every communicator.
struct MumpsProbeDisplacement {
    std::vector<uint32_t> parent_ids;
    std::vector<int> owned_dofs;
    std::vector<double> values;
};

static bool collect_mumps_probe_displacement(
    const FemMeshRuntimeState &parent, mfem::ParFiniteElementSpace &fes,
    const mfem::HypreParVector &solution, MumpsProbeDisplacement &out, std::string &error
) {
    std::set<uint32_t> active;
    for (uint32_t e = 0; e < parent.n_elements; ++e) {
        if (parent.cell_markers[e] == 1u || parent.cell_markers[e] == 2u) {
            active.insert(parent.cell_nodes.begin() + parent.cell_offsets[e],
                          parent.cell_nodes.begin() + parent.cell_offsets[e + 1]);
        }
    }
    out.parent_ids.assign(active.begin(), active.end());
    const int size = static_cast<int>(3 * active.size()); // fixed 6 x 4 x 3 probe
    int local_ok = size == fes.GlobalTrueVSize() && solution.Size() == fes.GetTrueVSize();
    std::map<std::array<double, 3>, size_t> by_point;
    for (size_t i = 0; i < out.parent_ids.size(); ++i) {
        const double *p = &parent.nodes_xyz[3u * out.parent_ids[i]];
        if (!by_point.emplace(std::array<double, 3>{p[0], p[1], p[2]}, i).second) local_ok = 0;
    }
    std::vector<int> hits(size, 0), seen(solution.Size(), 0);
    out.values.assign(size, 0.0);
    mfem::Array<int> scalar;
    const auto &mesh = *fes.GetParMesh();
    for (int v = 0; v < mesh.GetNV(); ++v) {
        const auto *p = mesh.GetVertex(v);
        const auto slot = by_point.find({p[0], p[1], p[2]});
        fes.GetVertexDofs(v, scalar);
        if (slot == by_point.end() || scalar.Size() != 1 || scalar[0] < 0) {
            local_ok = 0;
            continue;
        }
        for (int d = 0; d < 3; ++d) {
            const int tdof = fes.GetLocalTDofNumber(fes.DofToVDof(scalar[0], d));
            if (tdof < 0) continue; // a different rank owns this component
            if (tdof >= solution.Size() || !std::isfinite(solution(tdof))) {
                local_ok = 0;
                continue;
            }
            const size_t j = 3 * slot->second + d;
            ++seen[tdof];
            ++hits[j];
            out.values[j] = solution(tdof);
        }
    }
    const int owned = static_cast<int>(std::count(seen.begin(), seen.end(), 1));
    if (owned != solution.Size()) local_ok = 0;
    const MPI_Comm comm = fes.GetComm();
    int all_ok;
    MPI_Allreduce(&local_ok, &all_ok, 1, MPI_INT, MPI_MIN, comm);
    if (!all_ok) {
        error = "MUMPS probe could not map every owned P1 displacement DOF to a unique parent vertex";
        return false;
    }
    MPI_Allreduce(MPI_IN_PLACE, hits.data(), size, MPI_INT, MPI_SUM, comm);
    if (std::count(hits.begin(), hits.end(), 1) != size) {
        error = "MUMPS probe displacement has missing or multiply owned global DOFs";
        return false;
    }
    MPI_Allreduce(MPI_IN_PLACE, out.values.data(), size, MPI_DOUBLE, MPI_SUM, comm);
    out.owned_dofs.resize(fes.GetNRanks());
    MPI_Allgather(&owned, 1, MPI_INT, out.owned_dofs.data(), 1, MPI_INT, comm);
    return true;
}
#endif

// ---------------------------------------------------------------------------
// Task 12 HPC Probe 4: Distributed MpiMumpsElasticSolver (BLR + Exact Sylvester Inertia)
//                      & MpiHypreElasticAmgSolver (SetElasticityOptions) across N=1,2,4
// ---------------------------------------------------------------------------
bool probe_hpc_mpi_mumps_blr_and_inertia_and_hypre_amg(std::string &out_json, std::string &error) {
#ifndef MFEM_USE_MPI
    error = "mpi_mumps_blr_and_inertia_and_hypre_amg requires MFEM built with MPI";
    return false;
#else
    ensure_mpi_initialized();
    if (!configure_hypre_host_policy(error)) return false;
    mfem::Hypre::Init();

    int rank = 0, mpi_size = 1;
    MPI_Comm_rank(MPI_COMM_WORLD, &rank);
    MPI_Comm_size(MPI_COMM_WORLD, &mpi_size);

    // 1. Build conforming 6x4x3 bilayer + airbox and partition across MPI_COMM_WORLD via ParMETIS ncon=3
    FemMeshRuntimeState parent_st = build_conforming_yig_ggg_airbox_state(6, 4, 2, 1);
    DistributedMultidomainPartitionResult pres{};
    if (!partition_multidomain_mesh_parmetis_ncon3(
            MPI_COMM_WORLD, parent_st, {1u}, {1u, 2u}, 1, 1, pres, error)) {
        return false;
    }

    mfem::ParSubMesh &pmesh = *pres.par_mech_submesh;
    mfem::H1_FECollection fec(1, 3);
    mfem::ParFiniteElementSpace par_fespace(&pmesh, &fec, 3, mfem::Ordering::byVDIM);
    const int64_t global_ndofs = static_cast<int64_t>(par_fespace.GlobalTrueVSize());

    // Homogeneous isotropic elasticity parameters (scaled to SI [Pa, kg/m^3])
    const double E = 200.0e9;
    const double nu = 0.30;
    const double lam_val = E * nu / ((1.0 + nu) * (1.0 - 2.0 * nu));
    const double mu_val = E / (2.0 * (1.0 + nu));
    const double rho_val = 5170.0;
    mfem::ConstantCoefficient lam_coeff(lam_val);
    mfem::ConstantCoefficient mu_coeff(mu_val);
    mfem::ConstantCoefficient rho_coeff(rho_val);

    mfem::ParBilinearForm k_form(&par_fespace);
    k_form.AddDomainIntegrator(new mfem::ElasticityIntegrator(lam_coeff, mu_coeff));
    k_form.Assemble();
    k_form.Finalize();
    std::unique_ptr<mfem::HypreParMatrix> K_free(k_form.ParallelAssemble());

    mfem::ParBilinearForm m_form(&par_fespace);
    m_form.AddDomainIntegrator(new mfem::VectorMassIntegrator(rho_coeff));
    m_form.Assemble();
    m_form.Finalize();
    std::unique_ptr<mfem::HypreParMatrix> M_free(m_form.ParallelAssemble());

    // Deterministic spatially-varying body force (strictly rank-count invariant!)
    mfem::VectorFunctionCoefficient f_coeff(3, [](const mfem::Vector &x, mfem::Vector &f) {
        const double sx = x(0) / 6.0e-6;
        const double sy = x(1) / 6.0e-6;
        const double sz = x(2) / 4.05e-6;
        f.SetSize(3);
        f(0) = 1.0e13 * (0.6 + std::sin(2.0 * kPi * sx) * std::cos(kPi * sy));
        f(1) = 1.0e13 * (0.4 * std::cos(kPi * sx) + 0.5 * std::sin(2.0 * kPi * sz));
        f(2) = 1.0e13 * (-0.5 + 0.7 * std::sin(kPi * sx) * std::sin(kPi * sy));
    });
    mfem::ParLinearForm b_form(&par_fespace);
    b_form.AddDomainIntegrator(new mfem::VectorDomainLFIntegrator(f_coeff));
    b_form.Assemble();
    std::unique_ptr<mfem::HypreParVector> b_free(b_form.ParallelAssemble());

    // Collect essential true DOFs on x == 0 plane (clamped face, independent of MPI rank decomposition!)
    mfem::Array<int> ess_tdof_list;
    {
        mfem::ParGridFunction x_gf(&par_fespace);
        mfem::VectorFunctionCoefficient id_coeff(3, [](const mfem::Vector &p, mfem::Vector &v) { v = p; });
        x_gf.ProjectCoefficient(id_coeff);
        std::unique_ptr<mfem::HypreParVector> coords_tv(x_gf.GetTrueDofs());
        const int n_loc_tdofs = par_fespace.GetTrueVSize();
        for (int td = 0; td < n_loc_tdofs; td += 3) {
            if (std::abs((*coords_tv)(td)) <= 1.0e-11) {
                ess_tdof_list.Append(td + 0);
                ess_tdof_list.Append(td + 1);
                ess_tdof_list.Append(td + 2);
            }
        }
    }

    auto par_vec_norm = [](const mfem::HypreParVector &v) -> double {
        return std::sqrt(std::max(0.0, mfem::InnerProduct(MPI_COMM_WORLD, v, v)));
    };
    auto par_rel_diff = [&](const mfem::HypreParVector &a, const mfem::HypreParVector &b) -> double {
        mfem::HypreParVector diff(a);
        diff -= b;
        return par_vec_norm(diff) / std::max(par_vec_norm(b), 1.0e-30);
    };

    // Helper: eliminate essential true DOFs and scale eliminated diagonals to global_max_diag
    // so both MUMPS and HypreBoomerAMG see O(1) diagonal conditioning across all SI unit scales!
    auto eliminate_scaled = [](mfem::HypreParMatrix &mat, const mfem::Array<int> &tdofs) {
        mfem::Vector diag_loc;
        mat.GetDiag(diag_loc);
        double loc_max = 0.0;
        for (int i = 0; i < diag_loc.Size(); ++i) {
            loc_max = std::max(loc_max, std::abs(diag_loc(i)));
        }
        double glob_max = 0.0;
        MPI_Allreduce(&loc_max, &glob_max, 1, MPI_DOUBLE, MPI_MAX, mat.GetComm());
        std::unique_ptr<mfem::HypreParMatrix> elim_unused(mat.EliminateRowsCols(tdofs));
        if (glob_max > 0.0 && tdofs.Size() > 0) {
            mfem::SparseMatrix diag_blk;
            mat.GetDiag(diag_blk);
            const int *I = diag_blk.GetI();
            const int *J = diag_blk.GetJ();
            double *D = diag_blk.GetData();
            for (int k = 0; k < tdofs.Size(); ++k) {
                const int row = tdofs[k];
                for (int p = I[row]; p < I[row + 1]; ++p) {
                    if (J[p] == row) {
                        D[p] = glob_max;
                        break;
                    }
                }
            }
        }
    };

    // (A) Clamped Quasistatic Solve with MpiMumpsElasticSolver BLR
    std::unique_ptr<mfem::HypreParMatrix> K_clamped(new mfem::HypreParMatrix(*K_free));
    mfem::HypreParVector b_clamped(*b_free);
    eliminate_scaled(*K_clamped, ess_tdof_list);
    for (int k = 0; k < ess_tdof_list.Size(); ++k) {
        b_clamped(ess_tdof_list[k]) = 0.0;
    }

    MumpsElasticConfig mcfg_blr{};
    mcfg_blr.symmetry = MumpsSymmetryKind::Spd;
    mcfg_blr.use_blr = true;
    mcfg_blr.blr_tol = 1.0e-9;
    mcfg_blr.rel_tol = 1.0e-10;

    MpiMumpsElasticSolver mumps_qs;
    if (!mumps_qs.factorize_hypre_par_matrix(*K_clamped, mcfg_blr, error)) return false;
    mfem::HypreParVector u_qs_mumps(*b_free);
    u_qs_mumps = 0.0;
    MumpsSolveDiagnostics diag_qs{};
    if (!mumps_qs.solve_hypre_par_vector(*K_clamped, b_clamped, u_qs_mumps, diag_qs, error)) return false;

    MumpsProbeDisplacement displacement;
    if (!collect_mumps_probe_displacement(parent_st, par_fespace, u_qs_mumps, displacement, error)) return false;
    const double u_qs_l2 = par_vec_norm(u_qs_mumps);
    mfem::HypreParVector ku_qs(*b_free);
    K_clamped->Mult(u_qs_mumps, ku_qs);
    const double e_el_qs = 0.5 * mfem::InnerProduct(MPI_COMM_WORLD, u_qs_mumps, ku_qs);

    // Deterministic physical probe displacements at 3 fixed coordinates (rank-invariant via MPI_Allreduce!)
    const double probe_pts[3][3] = {
        {6.0e-6, 3.0e-6, 4.05e-6},
        {3.0e-6, 6.0e-6, 2.00e-6},
        {6.0e-6, 6.0e-6, 0.00e-6},
    };
    double probe_u[9]{};
    {
        mfem::ParGridFunction u_gf(&par_fespace);
        u_gf.SetFromTrueDofs(u_qs_mumps);
        mfem::ParGridFunction x_gf(&par_fespace);
        mfem::VectorFunctionCoefficient id_coeff(3, [](const mfem::Vector &p, mfem::Vector &v) { v = p; });
        x_gf.ProjectCoefficient(id_coeff);
        const int nv_loc = pmesh.GetNV();
        for (int p = 0; p < 3; ++p) {
            double best_d2 = std::numeric_limits<double>::infinity();
            double best_u[3] = {0.0, 0.0, 0.0};
            for (int v = 0; v < nv_loc; ++v) {
                const double dx = x_gf(3 * v + 0) - probe_pts[p][0];
                const double dy = x_gf(3 * v + 1) - probe_pts[p][1];
                const double dz = x_gf(3 * v + 2) - probe_pts[p][2];
                const double d2 = dx * dx + dy * dy + dz * dz;
                if (d2 < best_d2) {
                    best_d2 = d2;
                    best_u[0] = u_gf(3 * v + 0);
                    best_u[1] = u_gf(3 * v + 1);
                    best_u[2] = u_gf(3 * v + 2);
                }
            }
            struct { double val; int rank; } loc_in{best_d2, rank}, glob_out{0.0, 0};
            MPI_Allreduce(&loc_in, &glob_out, 1, MPI_DOUBLE_INT, MPI_MINLOC, MPI_COMM_WORLD);
            MPI_Bcast(best_u, 3, MPI_DOUBLE, glob_out.rank, MPI_COMM_WORLD);
            probe_u[3 * p + 0] = best_u[0];
            probe_u[3 * p + 1] = best_u[1];
            probe_u[3 * p + 2] = best_u[2];
        }
    }

    // (B) Clamped Elastodynamics K_eff = (cM / cK) * M + K (cM > 0, stiffness-scaled [N/m]
    //     so eliminated diagonals = 1.0 are well-conditioned relative to free diagonals!):
    //     MpiMumpsElasticSolver BLR vs MpiHypreElasticAmgSolver (SetElasticityOptions)!
    const double dt_dyn = 5.0e-11; // ~0.5 acoustic transit across 4 um GGG
    const double cM_scaled = 1.0 / (0.25 * dt_dyn * dt_dyn);
    std::unique_ptr<mfem::HypreParMatrix> Keff_par(mfem::Add(cM_scaled, *M_free, 1.0, *K_free));
    eliminate_scaled(*Keff_par, ess_tdof_list);

    MpiMumpsElasticSolver mumps_dyn;
    if (!mumps_dyn.factorize_hypre_par_matrix(*Keff_par, mcfg_blr, error)) return false;
    mfem::HypreParVector u_dyn_mumps(*b_free);
    u_dyn_mumps = 0.0;
    MumpsSolveDiagnostics diag_dyn{};
    if (!mumps_dyn.solve_hypre_par_vector(*Keff_par, b_clamped, u_dyn_mumps, diag_dyn, error)) return false;

    MpiHypreElasticAmgConfig hcfg{};
    hcfg.rtol = 1.0e-12;
    hcfg.max_iterations = 2000;
    hcfg.use_elasticity_options = true;
    MpiHypreElasticAmgSolver hypre_solver;
    mfem::HypreParVector u_dyn_hypre(*b_free);
    u_dyn_hypre = 0.0;
    MpiHypreElasticAmgDiagnostics hdiag_dyn{};
    if (!hypre_solver.solve_spd(*Keff_par, b_clamped, par_fespace, hcfg, u_dyn_hypre, hdiag_dyn, error)) {
        return false;
    }
    const double hypre_dyn_vs_mumps = par_rel_diff(u_dyn_hypre, u_dyn_mumps);
    const double dyn_mumps_l2 = par_vec_norm(u_dyn_mumps);
    const double dyn_hypre_l2 = par_vec_norm(u_dyn_hypre);

    // (C) Free-Body Distributed Quasistatic Solve: MpiHypreElasticAmgSolver vs MpiMumpsElasticSolver!
    std::vector<std::unique_ptr<mfem::HypreParVector>> rbms;
    if (!MpiHypreElasticAmgSolver::build_distributed_rbm_basis(par_fespace, *M_free, rbms, error)) {
        return false;
    }
    // Project b_free into Range(K) (self-equilibrated load: R_m^T b_bal == 0!)
    mfem::HypreParVector b_bal(*b_free);
    mfem::HypreParVector mr_tmp(*b_free);
    for (int pass = 0; pass < 2; ++pass) {
        for (const auto &r : rbms) {
            const double alpha = mfem::InnerProduct(MPI_COMM_WORLD, *r, b_bal);
            M_free->Mult(*r, mr_tmp);
            b_bal.Add(-alpha, mr_tmp);
        }
    }

    mfem::HypreParVector u_free_hypre(*b_free);
    u_free_hypre = 0.0;
    MpiHypreElasticAmgDiagnostics hdiag_free{};
    if (!hypre_solver.solve_free_body_quasistatic(
            *K_free, *M_free, b_bal, par_fespace, hcfg, u_free_hypre, hdiag_free, error)) {
        return false;
    }

    // Same free-body problem solved with distributed MUMPS BLR (using the exact same 6 distributed pins!)
    mfem::Array<int> pin_tdofs;
    if (!MpiHypreElasticAmgSolver::select_distributed_rbm_pin_tdofs(MPI_COMM_WORLD, rbms, pin_tdofs, error)) {
        return false;
    }
    std::unique_ptr<mfem::HypreParMatrix> K_pinned(new mfem::HypreParMatrix(*K_free));
    eliminate_scaled(*K_pinned, pin_tdofs);
    mfem::HypreParVector b_pinned(b_bal);
    for (int k = 0; k < pin_tdofs.Size(); ++k) b_pinned(pin_tdofs[k]) = 0.0;
    MpiMumpsElasticSolver mumps_free;
    if (!mumps_free.factorize_hypre_par_matrix(*K_pinned, mcfg_blr, error)) return false;
    mfem::HypreParVector u_free_mumps(*b_free);
    u_free_mumps = 0.0;
    MumpsSolveDiagnostics diag_free_mumps{};
    if (!mumps_free.solve_hypre_par_vector(*K_pinned, b_pinned, u_free_mumps, diag_free_mumps, error)) {
        return false;
    }
    MpiHypreElasticAmgSolver::project_distributed_rbms_m_orthogonal(
        MPI_COMM_WORLD, *M_free, rbms, u_free_mumps);
    const double hypre_free_vs_mumps = par_rel_diff(u_free_hypre, u_free_mumps);

    // (D) Exact Sylvester Inertia Check (ICNTL(13)=1, ICNTL(24)=1, ICNTL(35)=0)
    //     on a real 3D FEM stiffness-mass pencil K_small - sigma * M_small vs dense eigenvalues!
    FemMeshRuntimeState small_st = build_tet4_box_state(2, 2, 1, 0.0, 0.0, 0.0, 20e-9, 20e-9, 10e-9);
    ElasticRegionMaterial mat_s = make_hpc_probe_material(1u, false, false);
    MechanicalSubMeshSpace sp_s;
    if (!sp_s.build_from_parent(small_st, {1u}, {}, 1, error)) return false;
    FemElasticOperators op_s;
    if (!op_s.initialize(sp_s, {mat_s}, {}, false, false, error)) return false;
    fullmag_fem_mech_bc_desc_v1 bc_s{};
    bc_s.facet_marker = (1u << 0u);
    bc_s.bc_kind = kFemMechBcDirichletClamped;
    MechanicalConstraintSet cs_s{};
    if (!sp_s.resolve_boundary_conditions(op_s.u_fespace(), {bc_s}, cs_s, error)) return false;
    if (!op_s.initialize(sp_s, {mat_s}, cs_s, false, false, error)) return false;
    if (!op_s.assemble_base_matrices(error)) return false;

    const int ns = op_s.n_vdofs();
    std::vector<uint8_t> em_s(static_cast<size_t>(ns), 0u);
    for (int d : cs_s.essential_dofs) if (d >= 0 && d < ns) em_s[static_cast<size_t>(d)] = 1u;
    double trk_s = 0.0, trm_s = 0.0, dscale_s = 0.0;
    for (int i = 0; i < ns; ++i) {
        dscale_s = std::max(dscale_s, std::abs(op_s.stiffness_matrix()(i, i)));
        if (em_s[static_cast<size_t>(i)] == 0u) {
            trk_s += op_s.stiffness_matrix()(i, i);
            trm_s += op_s.mass_matrix()(i, i);
        }
    }
    const double sigma_s = 0.22 * (trk_s / std::max(trm_s, 1e-30));
    std::unique_ptr<mfem::SparseMatrix> A_inert(
        mfem::Add(1.0, op_s.stiffness_matrix(), -sigma_s, op_s.mass_matrix()));
    A_inert->Finalize();
    {
        const int *I = A_inert->GetI();
        const int *J = A_inert->GetJ();
        double *D = A_inert->GetData();
        for (int i = 0; i < ns; ++i) {
            for (int k = I[i]; k < I[i + 1]; ++k) {
                const int j = J[k];
                if (em_s[static_cast<size_t>(i)] != 0u || em_s[static_cast<size_t>(j)] != 0u) {
                    D[k] = (i == j) ? dscale_s : 0.0;
                }
            }
        }
    }
    // Exact dense reference eigenvalues of A_inert
    std::vector<double> dense_a(static_cast<size_t>(ns) * static_cast<size_t>(ns), 0.0);
    {
        const int *I = A_inert->GetI();
        const int *J = A_inert->GetJ();
        const double *D = A_inert->GetData();
        for (int i = 0; i < ns; ++i) {
            for (int k = I[i]; k < I[i + 1]; ++k) {
                dense_a[static_cast<size_t>(i) * static_cast<size_t>(ns) + static_cast<size_t>(J[k])] += D[k];
            }
        }
    }
    const std::vector<double> evals = symmetric_eigenvalues_dense(ns, dense_a);
    int64_t exp_neg = 0, exp_zero = 0, exp_pos = 0;
    const double zero_tol = 1e-10 * dscale_s;
    for (double ev : evals) {
        if (ev < -zero_tol) exp_neg++;
        else if (ev > zero_tol) exp_pos++;
        else exp_zero++;
    }

    MumpsElasticConfig mcfg_inert{};
    mcfg_inert.symmetry = MumpsSymmetryKind::SymmetricIndefinite;
    mcfg_inert.exact_sylvester_inertia = true;
    mcfg_inert.use_blr = false;
    MpiMumpsElasticSolver mumps_inert;
    if (!mumps_inert.factorize_sparse_matrix(MPI_COMM_WORLD, *A_inert, mcfg_inert, error)) {
        return false;
    }

    // (D2) Non-exact BLR SymmetricIndefinite solve MUST report inertia().valid == false!
    MumpsElasticConfig mcfg_blr_indef{};
    mcfg_blr_indef.symmetry = MumpsSymmetryKind::SymmetricIndefinite;
    mcfg_blr_indef.exact_sylvester_inertia = false;
    mcfg_blr_indef.use_blr = true;
    mcfg_blr_indef.blr_tol = 1.0e-9;
    MpiMumpsElasticSolver mumps_blr_indef;
    if (!mumps_blr_indef.factorize_sparse_matrix(MPI_COMM_WORLD, *A_inert, mcfg_blr_indef, error)) {
        return false;
    }
    const bool blr_indef_inertia_valid = mumps_blr_indef.inertia().valid;

    // (E) Nanometer-scale (100 nm x 100 nm x 50 nm) free-body 6-RBM MpiHypreElasticAmgSolver:
    //     Unscaled rotational inertia I ~ 1e-33 kg*m^2 << 1e-30; verifies L_char normalization
    //     preserves ALL 6 RBMs (num_rbms == 6), rejects unbalanced torque via Fredholm, and
    //     matches distributed MUMPS BLR to <= 1e-9!
    mfem::Mesh serial_nano = mfem::Mesh::MakeCartesian3D(
        4, 4, 2, mfem::Element::HEXAHEDRON, 100.0e-9, 100.0e-9, 50.0e-9);
    mfem::ParMesh par_nano(MPI_COMM_WORLD, serial_nano);
    mfem::ParFiniteElementSpace par_fespace_nano(&par_nano, &fec, 3, mfem::Ordering::byVDIM);

    mfem::ParBilinearForm k_nano_form(&par_fespace_nano);
    k_nano_form.AddDomainIntegrator(new mfem::ElasticityIntegrator(lam_coeff, mu_coeff));
    k_nano_form.Assemble();
    k_nano_form.Finalize();
    std::unique_ptr<mfem::HypreParMatrix> K_nano(k_nano_form.ParallelAssemble());

    mfem::ParBilinearForm m_nano_form(&par_fespace_nano);
    m_nano_form.AddDomainIntegrator(new mfem::VectorMassIntegrator(rho_coeff));
    m_nano_form.Assemble();
    m_nano_form.Finalize();
    std::unique_ptr<mfem::HypreParMatrix> M_nano(m_nano_form.ParallelAssemble());

    // E1. Pure unbalanced torque load (zero net force, non-zero net torque about center) MUST fail Fredholm!
    mfem::VectorFunctionCoefficient torque_coeff(3, [](const mfem::Vector &x, mfem::Vector &f) {
        f.SetSize(3);
        const double rx = (x(0) - 50.0e-9) / 50.0e-9;
        const double ry = (x(1) - 50.0e-9) / 50.0e-9;
        f(0) = -1.0e14 * ry;
        f(1) =  1.0e14 * rx;
        f(2) =  0.0;
    });
    mfem::ParLinearForm b_torque_form(&par_fespace_nano);
    b_torque_form.AddDomainIntegrator(new mfem::VectorDomainLFIntegrator(torque_coeff));
    b_torque_form.Assemble();
    std::unique_ptr<mfem::HypreParVector> b_nano_torque(b_torque_form.ParallelAssemble());
    mfem::HypreParVector u_nano_torque(*b_nano_torque);
    u_nano_torque = 0.0;
    MpiHypreElasticAmgDiagnostics hdiag_torque{};
    std::string torque_err;
    const bool torque_ok = hypre_solver.solve_free_body_quasistatic(
        *K_nano, *M_nano, *b_nano_torque, par_fespace_nano, hcfg, u_nano_torque, hdiag_torque, torque_err);
    const bool nano_torque_fredholm_rejected =
        (!torque_ok && torque_err.find("fredholm") != std::string::npos);

    // E2. Balanced nanometer free-body load: verify num_rbms == 6, rbm_orth <= 1e-12, and parity vs MUMPS <= 1e-9!
    mfem::VectorFunctionCoefficient f_nano_coeff(3, [](const mfem::Vector &x, mfem::Vector &f) {
        f.SetSize(3);
        const double sx = x(0) / 100.0e-9;
        const double sy = x(1) / 100.0e-9;
        const double sz = x(2) / 50.0e-9;
        f(0) = 1.0e14 * std::cos(2.0 * kPi * sx) * (0.5 + sy);
        f(1) = 1.0e14 * std::sin(2.0 * kPi * sy) * (0.3 + sz);
        f(2) = 1.0e14 * std::cos(2.0 * kPi * sz) * (0.4 + sx);
    });
    mfem::ParLinearForm b_nano_form(&par_fespace_nano);
    b_nano_form.AddDomainIntegrator(new mfem::VectorDomainLFIntegrator(f_nano_coeff));
    b_nano_form.Assemble();
    std::unique_ptr<mfem::HypreParVector> b_nano_raw(b_nano_form.ParallelAssemble());

    std::vector<std::unique_ptr<mfem::HypreParVector>> rbms_nano;
    if (!MpiHypreElasticAmgSolver::build_distributed_rbm_basis(
            par_fespace_nano, *M_nano, rbms_nano, error)) {
        return false;
    }
    mfem::HypreParVector b_nano_bal(*b_nano_raw);
    mfem::HypreParVector mr_nano(*b_nano_raw);
    for (int pass = 0; pass < 2; ++pass) {
        for (const auto &r : rbms_nano) {
            const double alpha = mfem::InnerProduct(MPI_COMM_WORLD, *r, b_nano_bal);
            M_nano->Mult(*r, mr_nano);
            b_nano_bal.Add(-alpha, mr_nano);
        }
    }

    mfem::HypreParVector u_nano_hypre(*b_nano_raw);
    u_nano_hypre = 0.0;
    MpiHypreElasticAmgDiagnostics hdiag_nano{};
    if (!hypre_solver.solve_free_body_quasistatic(
            *K_nano, *M_nano, b_nano_bal, par_fespace_nano, hcfg, u_nano_hypre, hdiag_nano, error)) {
        return false;
    }

    mfem::Array<int> pin_nano_tdofs;
    if (!MpiHypreElasticAmgSolver::select_distributed_rbm_pin_tdofs(
            MPI_COMM_WORLD, rbms_nano, pin_nano_tdofs, error)) {
        return false;
    }
    std::unique_ptr<mfem::HypreParMatrix> K_nano_pinned(new mfem::HypreParMatrix(*K_nano));
    eliminate_scaled(*K_nano_pinned, pin_nano_tdofs);
    mfem::HypreParVector b_nano_pinned(b_nano_bal);
    for (int k = 0; k < pin_nano_tdofs.Size(); ++k) b_nano_pinned(pin_nano_tdofs[k]) = 0.0;
    MpiMumpsElasticSolver mumps_nano;
    if (!mumps_nano.factorize_hypre_par_matrix(*K_nano_pinned, mcfg_blr, error)) return false;
    mfem::HypreParVector u_nano_mumps(*b_nano_raw);
    u_nano_mumps = 0.0;
    MumpsSolveDiagnostics diag_nano_mumps{};
    if (!mumps_nano.solve_hypre_par_vector(*K_nano_pinned, b_nano_pinned, u_nano_mumps, diag_nano_mumps, error)) {
        return false;
    }
    MpiHypreElasticAmgSolver::project_distributed_rbms_m_orthogonal(
        MPI_COMM_WORLD, *M_nano, rbms_nano, u_nano_mumps);
    const double nano_hypre_vs_mumps = par_rel_diff(u_nano_hypre, u_nano_mumps);

    if (rank != 0) {
        out_json.clear();
        return true;
    }

    std::ostringstream oss;
    oss << std::setprecision(std::numeric_limits<double>::max_digits10)
        << "{"
        << "\"ok\":true,"
        << "\"case\":\"mpi_mumps_blr_and_inertia_and_hypre_amg\","
        << "\"mpi_size\":" << mpi_size << ","
        << "\"global_ndofs\":" << global_ndofs << ","
        << "\"mumps_blr_icntl28\":" << mumps_qs.applied_icntl28() << ","
        << "\"mumps_blr_icntl29\":" << mumps_qs.applied_icntl29() << ","
        << "\"mumps_blr_icntl35\":" << mumps_qs.applied_icntl35() << ","
        << "\"mumps_blr_cntl7\":" << mumps_qs.applied_cntl7() << ","
        << "\"mumps_blr_rel_residual\":" << diag_qs.rel_residual << ","
        << "\"mumps_blr_force_balance_rel\":" << diag_qs.force_balance_rel << ","
        << "\"mumps_blr_u_l2_norm\":" << u_qs_l2 << ","
        << "\"mumps_blr_elastic_energy_j\":" << e_el_qs << ","
        << "\"mumps_blr_displacement\":{\"layout\":\"parent_vertex_id_ascending_xyz\",\"unit\":\"m\",";
    auto write_array = [&](const char *name, const auto &v) {
        oss << "\"" << name << "\":[";
        for (size_t i = 0; i < v.size(); ++i) {
            if (i) oss << ",";
            oss << v[i];
        }
        oss << "]";
    };
    write_array("parent_vertex_ids", displacement.parent_ids);
    oss << ",";
    std::vector<double> parent_xyz;
    for (const uint32_t v : displacement.parent_ids) {
        const auto first = parent_st.nodes_xyz.begin() + 3u * v;
        parent_xyz.insert(parent_xyz.end(), first, first + 3);
    }
    write_array("xyz_m", parent_xyz);
    oss << ",";
    write_array("owned_dofs_per_rank", displacement.owned_dofs);
    oss << ",";
    write_array("values_m", displacement.values);
    oss << "},"
        << "\"mumps_blr_probe_u\":[";
    for (int k = 0; k < 9; ++k) {
        if (k > 0) oss << ",";
        oss << probe_u[k];
    }
    oss << "],"
        << "\"mumps_blr_dyn_u_l2_norm\":" << dyn_mumps_l2 << ","
        << "\"hypre_dyn_u_l2_norm\":" << dyn_hypre_l2 << ","
        << "\"hypre_used_elasticity_options\":" << (hdiag_dyn.used_elasticity_options ? "true" : "false") << ","
        << "\"hypre_dyn_iterations\":" << hdiag_dyn.iterations << ","
        << "\"hypre_dyn_vs_mumps_rel_diff\":" << hypre_dyn_vs_mumps << ","
        << "\"hypre_qs_free_iterations\":" << hdiag_free.iterations << ","
        << "\"hypre_qs_free_rbm_orth\":" << hdiag_free.rbm_orthogonality << ","
        << "\"hypre_qs_free_vs_mumps_rel_diff\":" << hypre_free_vs_mumps << ","
        << "\"inertia_icntl13\":" << mumps_inert.applied_icntl13() << ","
        << "\"inertia_icntl24\":" << mumps_inert.applied_icntl24() << ","
        << "\"inertia_icntl35\":" << mumps_inert.applied_icntl35() << ","
        << "\"inertia_valid\":" << (mumps_inert.inertia().valid ? "true" : "false") << ","
        << "\"blr_indef_inertia_valid\":" << (blr_indef_inertia_valid ? "true" : "false") << ","
        << "\"inertia_n_neg\":" << mumps_inert.inertia().n_neg << ","
        << "\"inertia_n_zero\":" << mumps_inert.inertia().n_zero << ","
        << "\"inertia_n_pos\":" << mumps_inert.inertia().n_pos << ","
        << "\"inertia_expected_n_neg\":" << exp_neg << ","
        << "\"inertia_expected_n_zero\":" << exp_zero << ","
        << "\"inertia_expected_n_pos\":" << exp_pos << ","
        << "\"nano_hypre_num_rbms\":" << hdiag_nano.num_rbms << ","
        << "\"nano_torque_fredholm_rejected\":" << (nano_torque_fredholm_rejected ? "true" : "false") << ","
        << "\"nano_hypre_rbm_orth\":" << hdiag_nano.rbm_orthogonality << ","
        << "\"nano_hypre_vs_mumps_rel_diff\":" << nano_hypre_vs_mumps
        << "}";
    out_json = oss.str();
    return true;
#endif
}

} // namespace
#endif // FULLMAG_HAS_MFEM_STACK

bool run_fem_cpu_hpc_probe_json(
    const char *case_name,
    std::string &out_json,
    std::string &error)
{
    error.clear();
    out_json.clear();
#if !FULLMAG_HAS_MFEM_STACK
    (void)case_name;
    error = "fem-cpu-hpc-probe requires MFEM stack";
    return false;
#else
    if (case_name == nullptr) {
        error = "fem-cpu-hpc-probe case_name is null";
        return false;
    }
    const std::string name(case_name);
    if (name == "mkl_pardiso_contracts_and_parity") {
        return probe_hpc_mkl_pardiso_contracts_and_parity(out_json, error);
    }
    if (name == "mkl_frozen_pcg_and_spmv") {
        return probe_hpc_mkl_frozen_pcg_and_spmv(out_json, error);
    }
    if (name == "parmetis_ncon3_yig_ggg_airbox") {
        return probe_hpc_parmetis_ncon3_yig_ggg_airbox(out_json, error);
    }
    if (name == "mpi_mumps_blr_and_inertia_and_hypre_amg") {
        return probe_hpc_mpi_mumps_blr_and_inertia_and_hypre_amg(out_json, error);
    }
    error = "unknown fem-cpu-hpc-probe case: " + name;
    return false;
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
    if (name == "v22_rigid_rotation") {
        // Exact SO(3) rigid-rotation objectivity probe across theta in {30, 60, 90} deg
        // for both SVK and compressible Neo-Hookean, plus small-strain control & J <= 0 fail-closed check.
        const double L = 40.0e-9;
        FemMeshRuntimeState parent = build_tet4_box_state(2, 2, 2, 0.0, 0.0, 0.0, L, L, L);
        MechanicalSubMeshSpace space;
        if (!space.build_from_parent(parent, {1u}, {}, 1, error)) {
            return false;
        }
        auto make_mat = [](uint32_t kin, uint32_t cm) {
            ElasticRegionMaterial m{};
            m.element_marker = 1u;
            m.density_kg_m3 = 5170.0;
            m.c_lab = make_isotropic_voigt(100.0e9, 0.30);
            compute_effective_isotropic_params(
                m.c_lab, m.density_kg_m3, m.lambda_eff_pa, m.mu_eff_pa, m.nu_eff, m.c_l_m_s, m.c_t_m_s);
            m.kinematics = kin;
            m.constitutive_model = cm;
            return m;
        };

        FemElasticOperators ops_svk, ops_nh, ops_small;
        if (!ops_svk.initialize(space, {make_mat(FULLMAG_FEM_KINEMATICS_GREEN_LAGRANGE, FULLMAG_FEM_CONSTITUTIVE_SVK)},
                                MechanicalConstraintSet{}, false, false, error) ||
            !ops_svk.assemble_base_matrices(error) ||
            !ops_nh.initialize(space, {make_mat(FULLMAG_FEM_KINEMATICS_GREEN_LAGRANGE, FULLMAG_FEM_CONSTITUTIVE_NEO_HOOKEAN)},
                               MechanicalConstraintSet{}, false, false, error) ||
            !ops_nh.assemble_base_matrices(error) ||
            !ops_small.initialize(space, {make_mat(FULLMAG_FEM_KINEMATICS_SMALL_STRAIN, FULLMAG_FEM_CONSTITUTIVE_SVK)},
                                  MechanicalConstraintSet{}, false, false, error) ||
            !ops_small.assemble_base_matrices(error)) {
            return false;
        }

        const int n_vdofs = ops_svk.n_vdofs();
        const uint32_t n_mech = space.n_mech_vertices;
        mfem::Vector v_zero(n_vdofs);
        v_zero = 0.0;
        std::vector<double> m_zero(3u * static_cast<size_t>(parent.n_nodes), 0.0);

        double max_gl_strain = 0.0;
        double max_pk2_stress_pa = 0.0;
        double max_psi_j = 0.0;
        double small_max_stress_pa = 0.0;
        double small_max_psi_j = 0.0;
        double min_j_all = 1.0;

        for (double deg : {30.0, 60.0, 90.0}) {
            const double th = deg * kPi / 180.0;
            const double c = std::cos(th);
            const double s = std::sin(th);
            mfem::Vector u_rot(n_vdofs);
            for (uint32_t mv = 0; mv < n_mech; ++mv) {
                const double *x = space.submesh->GetVertex(static_cast<int>(mv));
                const double ux = (c - 1.0) * x[0] - s * x[1];
                const double uy = s * x[0] + (c - 1.0) * x[1];
                const double uz = 0.0;
                u_rot(ops_svk.u_fespace().DofToVDof(static_cast<int>(mv), 0)) = ux;
                u_rot(ops_svk.u_fespace().DofToVDof(static_cast<int>(mv), 1)) = uy;
                u_rot(ops_svk.u_fespace().DofToVDof(static_cast<int>(mv), 2)) = uz;
            }
            for (const FemElasticOperators *op : {&ops_svk, &ops_nh}) {
                mfem::Vector r_int;
                double e_el = 0.0, min_j = 1.0, max_e = 0.0;
                if (!op->assemble_green_lagrange_internal_force_and_tangent(
                        u_rot, r_int, nullptr, e_el, min_j, max_e, error)) {
                    return false;
                }
                MechanicalFieldSnapshotBuffers fields{};
                if (!op->reconstruct_mechanical_fields(
                        m_zero.data(), parent.n_nodes, u_rot, v_zero, false, fields, error)) {
                    return false;
                }
                max_gl_strain = std::max(max_gl_strain, max_e);
                max_psi_j = std::max(max_psi_j, std::abs(e_el));
                min_j_all = std::min(min_j_all, min_j);
                for (double sv : fields.pk2_stress_6) {
                    max_pk2_stress_pa = std::max(max_pk2_stress_pa, std::abs(sv));
                }
            }
            const double e_small = ops_small.compute_elastic_energy(u_rot);
            small_max_psi_j = std::max(small_max_psi_j, e_small);
            MechanicalFieldSnapshotBuffers sf{};
            if (!ops_small.reconstruct_mechanical_fields(
                    m_zero.data(), parent.n_nodes, u_rot, v_zero, false, sf, error)) {
                return false;
            }
            for (double sv : sf.sigma_6) {
                small_max_stress_pa = std::max(small_max_stress_pa, std::abs(sv));
            }
        }

        // Element inversion J <= 0 fail-closed verification: u_z = -1.2 * z => F_33 = -0.2 => J = -0.2 <= 0
        mfem::Vector u_inv(n_vdofs);
        u_inv = 0.0;
        for (uint32_t mv = 0; mv < n_mech; ++mv) {
            const double *x = space.submesh->GetVertex(static_cast<int>(mv));
            u_inv(ops_svk.u_fespace().DofToVDof(static_cast<int>(mv), 2)) = -1.2 * x[2];
        }
        mfem::Vector r_inv;
        double e_inv = 0.0, mj_inv = 1.0, me_inv = 0.0;
        std::string inv_err;
        const bool inversion_rejected = !ops_svk.assemble_green_lagrange_internal_force_and_tangent(
            u_inv, r_inv, nullptr, e_inv, mj_inv, me_inv, inv_err);

        const bool ok = (max_gl_strain < 1.0e-13) && (max_psi_j < 1.0e-20) &&
                        (std::abs(min_j_all - 1.0) < 1.0e-12) && inversion_rejected;
        std::ostringstream oss;
        oss << std::setprecision(16)
            << "{\"case\":\"v22_rigid_rotation\",\"ok\":" << (ok ? "true" : "false")
            << ",\"max_gl_strain\":" << max_gl_strain
            << ",\"max_pk2_stress_pa\":" << max_pk2_stress_pa
            << ",\"psi_j\":" << max_psi_j
            << ",\"small_strain_max_stress_pa\":" << small_max_stress_pa
            << ",\"small_strain_psi_j\":" << small_max_psi_j
            << ",\"min_j\":" << min_j_all
            << ",\"inversion_rejected\":" << (inversion_rejected ? "true" : "false") << "}";
        out_json = oss.str();
        return ok;
    }
    error = "unknown fem-cpu-mechanics-probe case: " + name;
    return false;
#endif
}

} // namespace fullmag::fem
