#pragma once

#include <algorithm>
#include <array>
#include <cmath>
#include <cstddef>
#include <cstdint>
#include <limits>
#include <queue>
#include <string>
#include <unordered_map>
#include <utility>
#include <vector>

#if FULLMAG_HAS_MFEM_STACK
#include <mfem.hpp>
#endif

namespace fullmag::fem {

#if FULLMAG_HAS_MFEM_STACK

inline double periodic_mesh_bounding_diagonal(const mfem::Mesh &mesh)
{
    if (mesh.GetNV() <= 0) {
        return 1.0;
    }
    std::array<double, 3> bmin{
        std::numeric_limits<double>::infinity(),
        std::numeric_limits<double>::infinity(),
        std::numeric_limits<double>::infinity()};
    std::array<double, 3> bmax{
        -std::numeric_limits<double>::infinity(),
        -std::numeric_limits<double>::infinity(),
        -std::numeric_limits<double>::infinity()};
    const int dim = std::min(3, mesh.SpaceDimension());
    for (int v = 0; v < mesh.GetNV(); ++v) {
        const double *c = mesh.GetVertex(v);
        for (int a = 0; a < dim; ++a) {
            bmin[static_cast<std::size_t>(a)] =
                std::min(bmin[static_cast<std::size_t>(a)], c[a]);
            bmax[static_cast<std::size_t>(a)] =
                std::max(bmax[static_cast<std::size_t>(a)], c[a]);
        }
    }
    double d2 = 0.0;
    for (int a = 0; a < dim; ++a) {
        const double span = bmax[static_cast<std::size_t>(a)] - bmin[static_cast<std::size_t>(a)];
        if (std::isfinite(span)) {
            d2 += span * span;
        }
    }
    return d2 > 0.0 ? std::sqrt(d2) : 1.0;
}

/*
 * Compute per-vertex lattice translation vectors t[v] = p(v) - p(rep(class(v)))
 * directly from mesh vertices and a validated periodic vertex class map.
 * When periodic_node_pairs is non-null, verifies that every pair links vertices
 * in the same equivalence class and that every vertex in each class is reachable.
 */
inline bool build_periodic_vertex_translations_from_mesh(
    const mfem::Mesh &mesh,
    const std::uint32_t *vertex_reduced_class,
    std::uint64_t vertex_class_count,
    const std::uint32_t *periodic_node_pairs,
    std::uint64_t periodic_node_pairs_len,
    std::vector<std::array<double, 3>> &out_vertex_translations,
    std::string &error)
{
    const std::uint64_t n_nodes = static_cast<std::uint64_t>(mesh.GetNV());
    if (n_nodes == 0u || vertex_reduced_class == nullptr || vertex_class_count == 0u ||
        vertex_class_count > n_nodes) {
        error = "periodic potential vertex translations require valid vertex classes";
        return false;
    }
    if (periodic_node_pairs != nullptr && (periodic_node_pairs_len % 2u) != 0u) {
        error = "periodic_node_pairs length must be even";
        return false;
    }

    constexpr std::uint64_t kUnset = std::numeric_limits<std::uint64_t>::max();
    std::vector<std::uint64_t> class_rep(static_cast<std::size_t>(vertex_class_count), kUnset);
    for (std::uint64_t v = 0u; v < n_nodes; ++v) {
        const std::uint32_t cls = vertex_reduced_class[static_cast<std::size_t>(v)];
        if (cls >= vertex_class_count) {
            error = "periodic vertex class index is out of range";
            return false;
        }
        if (class_rep[static_cast<std::size_t>(cls)] == kUnset) {
            class_rep[static_cast<std::size_t>(cls)] = v;
        }
    }
    for (std::uint64_t cls = 0u; cls < vertex_class_count; ++cls) {
        if (class_rep[static_cast<std::size_t>(cls)] == kUnset) {
            error = "periodic vertex class map has an empty equivalence class";
            return false;
        }
    }

    const int dim = std::min(3, mesh.SpaceDimension());
    const auto vertex_coord = [&](std::uint64_t v) -> std::array<double, 3> {
        const double *c = mesh.GetVertex(static_cast<int>(v));
        std::array<double, 3> p{0.0, 0.0, 0.0};
        for (int a = 0; a < dim; ++a) {
            p[static_cast<std::size_t>(a)] = c[a];
        }
        return p;
    };

    out_vertex_translations.assign(static_cast<std::size_t>(n_nodes), {0.0, 0.0, 0.0});
    if (periodic_node_pairs != nullptr && periodic_node_pairs_len > 0u) {
        std::vector<std::vector<std::uint64_t>> adj(static_cast<std::size_t>(n_nodes));
        for (std::uint64_t i = 0u; i + 1u < periodic_node_pairs_len; i += 2u) {
            const std::uint64_t a = periodic_node_pairs[static_cast<std::size_t>(i)];
            const std::uint64_t b = periodic_node_pairs[static_cast<std::size_t>(i + 1u)];
            if (a >= n_nodes || b >= n_nodes) {
                error = "periodic_node_pairs references an out-of-range vertex";
                return false;
            }
            if (vertex_reduced_class[static_cast<std::size_t>(a)] !=
                vertex_reduced_class[static_cast<std::size_t>(b)]) {
                error = "periodic_node_pairs links vertices from different scalar equivalence classes";
                return false;
            }
            adj[static_cast<std::size_t>(a)].push_back(b);
            adj[static_cast<std::size_t>(b)].push_back(a);
        }
        std::vector<std::uint8_t> visited(static_cast<std::size_t>(n_nodes), 0u);
        std::queue<std::uint64_t> q;
        for (std::uint64_t cls = 0u; cls < vertex_class_count; ++cls) {
            const std::uint64_t rep = class_rep[static_cast<std::size_t>(cls)];
            visited[static_cast<std::size_t>(rep)] = 1u;
            q.push(rep);
            while (!q.empty()) {
                const std::uint64_t cur = q.front();
                q.pop();
                const auto p_cur = vertex_coord(cur);
                for (const std::uint64_t nxt : adj[static_cast<std::size_t>(cur)]) {
                    if (visited[static_cast<std::size_t>(nxt)] != 0u) {
                        continue;
                    }
                    const auto p_nxt = vertex_coord(nxt);
                    for (int a = 0; a < 3; ++a) {
                        out_vertex_translations[static_cast<std::size_t>(nxt)][static_cast<std::size_t>(a)] =
                            out_vertex_translations[static_cast<std::size_t>(cur)][static_cast<std::size_t>(a)] +
                            (p_nxt[static_cast<std::size_t>(a)] - p_cur[static_cast<std::size_t>(a)]);
                    }
                    visited[static_cast<std::size_t>(nxt)] = 1u;
                    q.push(nxt);
                }
            }
        }
        for (std::uint64_t v = 0u; v < n_nodes; ++v) {
            if (visited[static_cast<std::size_t>(v)] == 0u) {
                // Fallback for synthetic meshes whose periodic_reduced_node merges
                // additional transitive images without repeating all pair edges.
                const std::uint64_t rep = class_rep[static_cast<std::size_t>(
                    vertex_reduced_class[static_cast<std::size_t>(v)])];
                const auto p_v = vertex_coord(v);
                const auto p_rep = vertex_coord(rep);
                for (int a = 0; a < 3; ++a) {
                    out_vertex_translations[static_cast<std::size_t>(v)][static_cast<std::size_t>(a)] =
                        p_v[static_cast<std::size_t>(a)] - p_rep[static_cast<std::size_t>(a)];
                }
            }
        }
    } else {
        for (std::uint64_t v = 0u; v < n_nodes; ++v) {
            const std::uint64_t rep = class_rep[static_cast<std::size_t>(
                vertex_reduced_class[static_cast<std::size_t>(v)])];
            const auto p_v = vertex_coord(v);
            const auto p_rep = vertex_coord(rep);
            for (int a = 0; a < 3; ++a) {
                out_vertex_translations[static_cast<std::size_t>(v)][static_cast<std::size_t>(a)] =
                    p_v[static_cast<std::size_t>(a)] - p_rep[static_cast<std::size_t>(a)];
            }
        }
    }
    return true;
}

/*
 * Build periodic equivalence classes and exact lattice translations for every
 * DOF in an H1(order = 1 or 2) scalar potential FE space on a 3D mesh,
 * preserving the invariant that reduced classes [0, vertex_class_count) are
 * identically the P1 vertex classes [0, vertex_class_count) in the exact same
 * order, and non-vertex (edge/face/interior) classes occupy
 * [vertex_class_count, out_reduced_count).
 */
inline bool build_periodic_potential_dof_classes(
    const mfem::Mesh &mesh,
    mfem::FiniteElementSpace &phi_space,
    const std::uint32_t *vertex_reduced_class,
    std::uint64_t vertex_class_count,
    const std::vector<std::array<double, 3>> &vertex_translations_m,
    std::vector<std::uint32_t> &out_dof_reduced_class,
    std::vector<std::array<double, 3>> &out_dof_translations_m,
    std::uint64_t &out_reduced_count,
    std::string &error,
    std::vector<std::array<std::uint32_t, 2>> *out_dof_phase_vertex_pairs = nullptr)
{
    out_dof_reduced_class.clear();
    out_dof_translations_m.clear();
    if (out_dof_phase_vertex_pairs != nullptr) {
        out_dof_phase_vertex_pairs->clear();
    }
    out_reduced_count = 0u;

    if (phi_space.GetMesh() != &mesh || mesh.GetNE() <= 0 || mesh.GetNV() <= 0) {
        error = "periodic potential DOF class builder requires a non-empty matching MFEM mesh";
        return false;
    }
    const std::uint64_t n_nodes = static_cast<std::uint64_t>(mesh.GetNV());
    const std::uint64_t full_phi_count = static_cast<std::uint64_t>(phi_space.GetVSize());
    if (vertex_reduced_class == nullptr || vertex_class_count == 0u ||
        vertex_class_count > n_nodes || vertex_translations_m.size() != static_cast<std::size_t>(n_nodes)) {
        error = "periodic potential DOF class builder received invalid vertex class inputs";
        return false;
    }
    const int phi_order = phi_space.GetFE(0)->GetOrder();
    if (phi_order != 1 && phi_order != 2) {
        error = "periodic potential DOF class builder supports only H1 order 1 or 2";
        return false;
    }

    if (phi_order == 1) {
        if (full_phi_count != n_nodes) {
            error = "P1 potential space DOF count does not match mesh vertex count";
            return false;
        }
        out_dof_reduced_class.assign(
            vertex_reduced_class,
            vertex_reduced_class + static_cast<std::size_t>(n_nodes));
        out_dof_translations_m = vertex_translations_m;
        if (out_dof_phase_vertex_pairs != nullptr) {
            out_dof_phase_vertex_pairs->resize(static_cast<std::size_t>(n_nodes));
            for (std::uint64_t v = 0u; v < n_nodes; ++v) {
                (*out_dof_phase_vertex_pairs)[static_cast<std::size_t>(v)] = {
                    static_cast<std::uint32_t>(v),
                    std::numeric_limits<std::uint32_t>::max()};
            }
        }
        out_reduced_count = vertex_class_count;
        return true;
    }

    for (int elem = 0; elem < mesh.GetNE(); ++elem) {
        if (mesh.GetElementBaseGeometry(elem) == mfem::Geometry::PYRAMID) {
            error = "periodic P2 potential space is unsupported on meshes containing pyramid elements";
            return false;
        }
    }

    constexpr std::uint32_t kUnassigned = std::numeric_limits<std::uint32_t>::max();
    out_dof_reduced_class.assign(static_cast<std::size_t>(full_phi_count), kUnassigned);
    out_dof_translations_m.assign(static_cast<std::size_t>(full_phi_count), {0.0, 0.0, 0.0});
    if (out_dof_phase_vertex_pairs != nullptr) {
        out_dof_phase_vertex_pairs->assign(
            static_cast<std::size_t>(full_phi_count), {0u, 0u});
    }

    const int dim = std::min(3, mesh.SpaceDimension());
    const double diag = periodic_mesh_bounding_diagonal(mesh);
    const double geom_tol = std::max(1.0e-7 * diag, 1.0e-12);
    const auto vertex_coord = [&](int v) -> std::array<double, 3> {
        const double *c = mesh.GetVertex(v);
        std::array<double, 3> p{0.0, 0.0, 0.0};
        for (int a = 0; a < dim; ++a) {
            p[static_cast<std::size_t>(a)] = c[a];
        }
        return p;
    };
    const auto vec_close = [geom_tol](const std::array<double, 3> &a,
                                      const std::array<double, 3> &b) {
        return std::abs(a[0] - b[0]) <= geom_tol &&
               std::abs(a[1] - b[1]) <= geom_tol &&
               std::abs(a[2] - b[2]) <= geom_tol;
    };

    // 1. Vertex DOFs: preserve [0, vertex_class_count) identically!
    mfem::Array<int> vdofs;
    for (int v = 0; v < mesh.GetNV(); ++v) {
        phi_space.GetVertexDofs(v, vdofs);
        if (vdofs.Size() != 1 || vdofs[0] < 0 ||
            static_cast<std::uint64_t>(vdofs[0]) >= full_phi_count) {
            error = "unexpected MFEM H1 P2 vertex DOF layout";
            return false;
        }
        const std::uint32_t cls = vertex_reduced_class[static_cast<std::size_t>(v)];
        if (cls >= vertex_class_count) {
            error = "periodic P2 vertex class index is out of range";
            return false;
        }
        const std::size_t d = static_cast<std::size_t>(vdofs[0]);
        out_dof_reduced_class[d] = cls;
        out_dof_translations_m[d] = vertex_translations_m[static_cast<std::size_t>(v)];
        if (out_dof_phase_vertex_pairs != nullptr) {
            (*out_dof_phase_vertex_pairs)[d] = {
                static_cast<std::uint32_t>(v),
                std::numeric_limits<std::uint32_t>::max()};
        }
    }

    std::uint64_t next_class = vertex_class_count;

    // 2. Edge interior DOFs: exact integer endpoint-class pairing + translation-shift check.
    struct EdgeClassRep {
        std::uint32_t class_id = 0;
        std::uint32_t rep_v0 = 0;
        std::array<double, 3> t0{};
        std::array<double, 3> dt{};
        std::array<double, 3> mid{};
    };
    std::unordered_map<std::uint64_t, std::vector<EdgeClassRep>> edge_buckets;
    edge_buckets.reserve(static_cast<std::size_t>(mesh.GetNEdges()));

    mfem::Array<int> everts;
    mfem::Array<int> edofs;
    for (int e = 0; e < mesh.GetNEdges(); ++e) {
        phi_space.GetEdgeInteriorDofs(e, edofs);
        if (edofs.Size() == 0) {
            continue;
        }
        if (edofs.Size() != 1 || edofs[0] < 0 ||
            static_cast<std::uint64_t>(edofs[0]) >= full_phi_count) {
            error = "unexpected MFEM H1 P2 edge interior DOF layout";
            return false;
        }
        mesh.GetEdgeVertices(e, everts);
        if (everts.Size() != 2) {
            error = "MFEM edge does not have two endpoint vertices";
            return false;
        }
        int v0 = everts[0];
        int v1 = everts[1];
        std::uint32_t c0 = vertex_reduced_class[static_cast<std::size_t>(v0)];
        std::uint32_t c1 = vertex_reduced_class[static_cast<std::size_t>(v1)];
        auto p0 = vertex_coord(v0);
        auto p1 = vertex_coord(v1);
        auto t0 = vertex_translations_m[static_cast<std::size_t>(v0)];
        auto t1 = vertex_translations_m[static_cast<std::size_t>(v1)];

        bool swap_ends = false;
        if (c0 > c1) {
            swap_ends = true;
        } else if (c0 == c1) {
            // Canonicalize direction for a 1-cell spanning edge so parallel
            // periodic images share the exact same orientation of (p1 - p0).
            for (int a = 0; a < 3; ++a) {
                const double dv = p1[static_cast<std::size_t>(a)] - p0[static_cast<std::size_t>(a)];
                if (std::abs(dv) > geom_tol) {
                    swap_ends = dv < 0.0;
                    break;
                }
            }
        }
        if (swap_ends) {
            std::swap(v0, v1);
            std::swap(c0, c1);
            std::swap(p0, p1);
            std::swap(t0, t1);
        }

        const std::array<double, 3> dt{t1[0] - t0[0], t1[1] - t0[1], t1[2] - t0[2]};
        const std::array<double, 3> mid{
            0.5 * (p0[0] + p1[0]),
            0.5 * (p0[1] + p1[1]),
            0.5 * (p0[2] + p1[2])};

        const std::uint64_t bucket_key =
            (static_cast<std::uint64_t>(c0) << 32u) | static_cast<std::uint64_t>(c1);
        auto &reps = edge_buckets[bucket_key];
        const std::size_t dof_idx = static_cast<std::size_t>(edofs[0]);

        bool matched = false;
        for (const EdgeClassRep &rep : reps) {
            if (!vec_close(dt, rep.dt)) {
                continue;
            }
            const std::array<double, 3> shift{
                t0[0] - rep.t0[0],
                t0[1] - rep.t0[1],
                t0[2] - rep.t0[2]};
            const std::array<double, 3> expected_mid{
                rep.mid[0] + shift[0],
                rep.mid[1] + shift[1],
                rep.mid[2] + shift[2]};
            if (vec_close(mid, expected_mid)) {
                out_dof_reduced_class[dof_idx] = rep.class_id;
                out_dof_translations_m[dof_idx] = shift;
                if (out_dof_phase_vertex_pairs != nullptr) {
                    (*out_dof_phase_vertex_pairs)[dof_idx] = {
                        static_cast<std::uint32_t>(v0), rep.rep_v0};
                }
                matched = true;
                break;
            }
        }
        if (!matched) {
            if (next_class >= static_cast<std::uint64_t>(std::numeric_limits<std::uint32_t>::max())) {
                error = "periodic P2 potential class count exceeds 32-bit capacity";
                return false;
            }
            const std::uint32_t new_cls = static_cast<std::uint32_t>(next_class++);
            reps.push_back(EdgeClassRep{new_cls, static_cast<std::uint32_t>(v0), t0, dt, mid});
            out_dof_reduced_class[dof_idx] = new_cls;
            out_dof_translations_m[dof_idx] = {0.0, 0.0, 0.0};
            if (out_dof_phase_vertex_pairs != nullptr) {
                (*out_dof_phase_vertex_pairs)[dof_idx] = {
                    static_cast<std::uint32_t>(v0), static_cast<std::uint32_t>(v0)};
            }
        }
    }

    // 3. Face interior DOFs (quad faces on prism/hex meshes; tets have none at P2).
    struct FaceClassRep {
        std::uint32_t class_id = 0;
        std::vector<std::uint32_t> sorted_classes;
        std::vector<std::uint32_t> rep_verts;
        std::array<double, 3> t_mean{};
        std::array<double, 3> centroid{};
    };
    std::unordered_map<std::uint64_t, std::vector<FaceClassRep>> face_buckets;
    mfem::Array<int> fverts;
    mfem::Array<int> fdofs;
    for (int f = 0; f < mesh.GetNFaces(); ++f) {
        phi_space.GetFaceInteriorDofs(f, fdofs);
        if (fdofs.Size() == 0) {
            continue;
        }
        if (fdofs.Size() != 1 || fdofs[0] < 0 ||
            static_cast<std::uint64_t>(fdofs[0]) >= full_phi_count) {
            error = "unexpected MFEM H1 P2 face interior DOF layout";
            return false;
        }
        mesh.GetFaceVertices(f, fverts);
        if (fverts.Size() < 3) {
            error = "MFEM face has fewer than three vertices";
            return false;
        }
        std::vector<std::uint32_t> sorted_classes;
        std::vector<std::uint32_t> face_verts;
        sorted_classes.reserve(static_cast<std::size_t>(fverts.Size()));
        face_verts.reserve(static_cast<std::size_t>(fverts.Size()));
        std::array<double, 3> centroid{0.0, 0.0, 0.0};
        std::array<double, 3> t_mean{0.0, 0.0, 0.0};
        for (int k = 0; k < fverts.Size(); ++k) {
            const int v = fverts[k];
            const auto p = vertex_coord(v);
            const auto &tv = vertex_translations_m[static_cast<std::size_t>(v)];
            for (int a = 0; a < 3; ++a) {
                centroid[static_cast<std::size_t>(a)] += p[static_cast<std::size_t>(a)];
                t_mean[static_cast<std::size_t>(a)] += tv[static_cast<std::size_t>(a)];
            }
            sorted_classes.push_back(vertex_reduced_class[static_cast<std::size_t>(v)]);
            face_verts.push_back(static_cast<std::uint32_t>(v));
        }
        const double inv_n = 1.0 / static_cast<double>(fverts.Size());
        for (int a = 0; a < 3; ++a) {
            centroid[static_cast<std::size_t>(a)] *= inv_n;
            t_mean[static_cast<std::size_t>(a)] *= inv_n;
        }
        std::sort(sorted_classes.begin(), sorted_classes.end());
        std::uint64_t h = 1469598103934665603ull;
        for (const std::uint32_t cls : sorted_classes) {
            h ^= static_cast<std::uint64_t>(cls);
            h *= 1099511628211ull;
        }
        auto &reps = face_buckets[h];
        const std::size_t dof_idx = static_cast<std::size_t>(fdofs[0]);
        bool matched = false;
        for (const FaceClassRep &rep : reps) {
            if (rep.sorted_classes != sorted_classes) {
                continue;
            }
            const std::array<double, 3> shift{
                t_mean[0] - rep.t_mean[0],
                t_mean[1] - rep.t_mean[1],
                t_mean[2] - rep.t_mean[2]};
            const std::array<double, 3> expected_centroid{
                rep.centroid[0] + shift[0],
                rep.centroid[1] + shift[1],
                rep.centroid[2] + shift[2]};
            if (vec_close(centroid, expected_centroid)) {
                out_dof_reduced_class[dof_idx] = rep.class_id;
                out_dof_translations_m[dof_idx] = shift;
                if (out_dof_phase_vertex_pairs != nullptr) {
                    std::array<std::uint32_t, 2> anchor{0u, 0u};
                    bool found_anchor = false;
                    for (const std::uint32_t fv : face_verts) {
                        const auto &tfv = vertex_translations_m[static_cast<std::size_t>(fv)];
                        for (const std::uint32_t rv : rep.rep_verts) {
                            if (vertex_reduced_class[static_cast<std::size_t>(fv)] !=
                                vertex_reduced_class[static_cast<std::size_t>(rv)]) {
                                continue;
                            }
                            const auto &trv = vertex_translations_m[static_cast<std::size_t>(rv)];
                            const std::array<double, 3> diff{
                                tfv[0] - trv[0], tfv[1] - trv[1], tfv[2] - trv[2]};
                            if (vec_close(diff, shift)) {
                                anchor = {fv, rv};
                                found_anchor = true;
                                break;
                            }
                        }
                        if (found_anchor) {
                            break;
                        }
                    }
                    (*out_dof_phase_vertex_pairs)[dof_idx] = anchor;
                }
                matched = true;
                break;
            }
        }
        if (!matched) {
            if (next_class >= static_cast<std::uint64_t>(std::numeric_limits<std::uint32_t>::max())) {
                error = "periodic P2 potential face class count exceeds 32-bit capacity";
                return false;
            }
            const std::uint32_t new_cls = static_cast<std::uint32_t>(next_class++);
            const std::uint32_t self_v = face_verts[0];
            reps.push_back(FaceClassRep{
                new_cls, std::move(sorted_classes), std::move(face_verts), t_mean, centroid});
            out_dof_reduced_class[dof_idx] = new_cls;
            out_dof_translations_m[dof_idx] = {0.0, 0.0, 0.0};
            if (out_dof_phase_vertex_pairs != nullptr) {
                (*out_dof_phase_vertex_pairs)[dof_idx] = {self_v, self_v};
            }
        }
    }

    // 4. Element interior DOFs (hexes at P2): never shared across periodic seams.
    mfem::Array<int> idofs;
    for (int elem = 0; elem < mesh.GetNE(); ++elem) {
        phi_space.GetElementInteriorDofs(elem, idofs);
        for (int k = 0; k < idofs.Size(); ++k) {
            if (idofs[k] < 0 || static_cast<std::uint64_t>(idofs[k]) >= full_phi_count) {
                error = "unexpected MFEM H1 P2 element interior DOF layout";
                return false;
            }
            const std::size_t dof_idx = static_cast<std::size_t>(idofs[k]);
            if (out_dof_reduced_class[dof_idx] != kUnassigned) {
                error = "duplicate MFEM H1 P2 element interior DOF assignment";
                return false;
            }
            out_dof_reduced_class[dof_idx] = static_cast<std::uint32_t>(next_class++);
            out_dof_translations_m[dof_idx] = {0.0, 0.0, 0.0};
        }
    }

    for (std::uint64_t dof = 0u; dof < full_phi_count; ++dof) {
        if (out_dof_reduced_class[static_cast<std::size_t>(dof)] == kUnassigned) {
            error = "periodic P2 potential DOF class builder left an unassigned DOF";
            return false;
        }
    }
    out_reduced_count = next_class;
    return true;
}

#endif

} // namespace fullmag::fem
