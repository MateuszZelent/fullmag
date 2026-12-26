/*
 * Native C++ analytical verification suite for MTJ Full2x2 shared-domain
 * linearized eigenmodes on CPU (PETSc/SLEPc) and GPU (cuDSS + PETSc/SLEPc).
 *
 * Covers:
 *   0. Validation fail-closed guards (double-counting risk, missing non-Hermitian
 *      flags on DL-STT, forced-GPU zero CPU fallback, FULLMAG_REQUIRE_CUDA_TESTS=1,
 *      CUDSS_MTYPE_HERMITIAN preserved when conservative vs CUDSS_MTYPE_GENERAL
 *      when non-Hermitian).
 *   1. DG0 (Ms, A_ex) + RKKY SAF (J1, J2) optical & acoustic frequencies (< 0.5%).
 *   2. Exchange Bias (J_eb, K_rot) frequency shift (< 0.5%) + double-counting check.
 *   3. Interfacial PMA + VCMA Delta_f(V) frequency shift (< 0.5%).
 *   4. Linearized DL-STT Delta_Gamma(I) & critical threshold I_c (< 1.0%).
 */

#include "fullmag_fem.h"
#include "fullmag_fem_mtj_eigen.h"

#include "cpu/frequency_domain/operators/poisson_airbox_shared_domain.hpp"
#include "frequency_domain/mesh_symmetry_certificate.hpp"

#include <algorithm>
#include <array>
#include <cmath>
#include <cstdint>
#include <cstdio>
#include <cstdlib>
#include <cstring>
#include <limits>
#include <numeric>
#include <string>
#include <utility>
#include <vector>

#if defined(FULLMAG_HAS_MFEM_STACK) && FULLMAG_HAS_MFEM_STACK
#if defined(FULLMAG_HAS_CUDA_RUNTIME) && FULLMAG_HAS_CUDA_RUNTIME
#include <cuda_runtime.h>
#endif

namespace fd = fullmag::fem::frequency_domain;

namespace {

constexpr double kPi = 3.14159265358979323846;
constexpr double kMu0 = 4.0e-7 * kPi;
constexpr double kGamma0 = 2.211e5;

[[noreturn]] void fail(const char *msg)
{
    std::fprintf(stderr, "FAIL: %s\n", msg);
    std::exit(1);
}

void check(bool cond, const char *msg)
{
    if (!cond) {
        fail(msg);
    }
}

void check_rel(
    double actual,
    double expected,
    double rel_tol,
    double abs_tol,
    const char *label)
{
    const double diff = std::abs(actual - expected);
    const double limit = std::max(abs_tol, rel_tol * std::max(std::abs(expected), 1.0e-30));
    if (!std::isfinite(actual) || !std::isfinite(expected) || diff > limit) {
        std::fprintf(
            stderr,
            "FAIL (%s): actual=%.12g expected=%.12g rel_err=%.6g limit=%.6g\n",
            label,
            actual,
            expected,
            diff / std::max(std::abs(expected), 1.0e-30),
            limit);
        std::exit(1);
    }
}

bool require_cuda_tests_env()
{
    const char *raw = std::getenv("FULLMAG_REQUIRE_CUDA_TESTS");
    return raw != nullptr && std::strcmp(raw, "1") == 0;
}

bool has_usable_cuda_device()
{
#if defined(FULLMAG_HAS_CUDA_RUNTIME) && FULLMAG_HAS_CUDA_RUNTIME
    int count = 0;
    if (cudaGetDeviceCount(&count) != cudaSuccess || count <= 0) {
        return false;
    }
    return true;
#else
    return false;
#endif
}

bool gpu_modal_compiled()
{
#if defined(FULLMAG_HAS_CUDA_RUNTIME) && FULLMAG_HAS_CUDA_RUNTIME && \
    defined(FULLMAG_FEM_WITH_SLEPC) && FULLMAG_FEM_WITH_SLEPC && \
    defined(FULLMAG_FEM_CUDSS_SHIFT_ENABLED) && FULLMAG_FEM_CUDSS_SHIFT_ENABLED
    return true;
#else
    return false;
#endif
}

bool cpu_slepc_compiled()
{
#if defined(FULLMAG_FEM_WITH_SLEPC) && FULLMAG_FEM_WITH_SLEPC
    return true;
#else
    return false;
#endif
}

struct MtjSolveResultGuard {
    FullmagFemModalMtjSolveResultV1 value{};
    ~MtjSolveResultGuard()
    {
        fullmag_fem_modal_mtj_result_v1_destroy(&value);
    }
};

struct LayerSpec {
    double z_bot = 0.0;
    double z_top = 0.0;
    double ms = 8.0e5;
    double a_ex = 15.0e-12;
    std::array<double, 3> m0{{1.0, 0.0, 0.0}};
    std::array<double, 3> h_vol0{{0.0, 0.0, 0.0}};
    std::array<double, 3> h_eff0_override{{0.0, 0.0, 0.0}};
    bool use_h_eff0_override = false;
};

/*
 * Builds a periodic-xy multi-layer Prism6 MTJ stack embedded in top and bottom
 * airboxes with pure_neumann z-boundaries.
 *
 * Each layer slice has 4 vertices in [0, L] x [0, L]. Periodic xy identification
 * reduces each horizontal z-plane to 1 canonical equivalence class, making
 * in-plane fields strictly uniform while preserving exact 1D Poisson-airbox
 * dynamic demagnetization (H_demag,z = -M_z in every magnetic layer, zero in
 * spacers/air) and P1+DG0 thickness exchange across layers.
 */
struct PeriodicMtjStackFixture {
    double side_xy = 1.0e-8;
    double alpha = 0.0;

    std::vector<double> nodes_xyz;
    std::vector<std::uint32_t> cell_types;
    std::vector<std::uint32_t> cell_offsets;
    std::vector<std::uint32_t> cell_nodes;
    std::vector<std::uint64_t> cell_global_ordinals;
    std::vector<std::uint32_t> cell_markers;

    std::vector<std::uint32_t> facet_types;
    std::vector<std::uint32_t> facet_roles;
    std::vector<std::uint32_t> facet_offsets;
    std::vector<std::uint32_t> facet_nodes;
    std::vector<std::uint64_t> facet_global_ordinals;
    std::vector<std::uint32_t> facet_markers;

    std::vector<std::uint32_t> periodic_node_pairs;
    std::vector<std::uint32_t> periodic_boundary_pair_markers;

    std::vector<double> m0_xyz;
    std::vector<double> h_vol0_xyz;
    std::vector<double> h_eff0_xyz;
    std::vector<double> h_ext0_xyz;
    std::vector<double> h_demag0_xyz;
    std::vector<double> phi0;
    std::vector<double> tangent_frames_xyz;
    std::vector<double> alpha_per_node;
    std::vector<double> dg0_ms;
    std::vector<double> dg0_a_ex;
    std::vector<std::uint32_t> scalar_classes;
    std::vector<std::uint32_t> magnetic_classes;
    std::uint64_t scalar_class_count = 0;
    std::uint64_t magnetic_class_count = 0;
    std::uint64_t magnetic_pair_count = 0;
    std::uint64_t airbox_pair_count = 0;
    std::uint64_t magnetic_node_count = 0;

    std::vector<std::uint32_t> mag_region_ids;
    std::vector<std::uint32_t> mag_axis_masks;
    std::vector<std::uint32_t> scalar_region_ids;
    std::vector<std::uint32_t> scalar_axis_masks;
    std::vector<FullmagFemModalCertificateV6RegionRole> mag_roles;
    std::vector<FullmagFemModalCertificateV6RegionRole> scalar_roles;
    std::vector<FullmagFemModalCertificateV6Relation> mag_generators;
    std::vector<FullmagFemModalCertificateV6Relation> mag_closures;
    std::vector<FullmagFemModalCertificateV6Relation> scalar_generators;
    std::vector<FullmagFemModalCertificateV6Relation> scalar_closures;
    std::vector<std::uint64_t> mag_expected_ids;
    std::vector<std::uint64_t> scalar_expected_ids;
    std::vector<std::string> mag_digest_strings;
    std::vector<std::string> scalar_digest_strings;
    std::vector<FullmagFemModalCertificateV6ClassDigest> mag_digests;
    std::vector<FullmagFemModalCertificateV6ClassDigest> scalar_digests;

    std::string canonical_preimage;
    std::string canonical_preimage_sha256;
    std::string magnetic_class_digest_sha256;
    std::string scalar_class_digest_sha256;
    std::string map_binding_digest_sha256;

    FullmagFemModalCertificateV6BindingRequest cert_binding{};
    FullmagFemModalLinearizationDescriptor lin_desc{};
    FullmagFemModalExchangeMaterialView exchange_view{};
    fullmag_fem_mesh_desc mesh_desc{};
    FullmagFemModalSharedDomainPayload payload{};

    struct LayerSliceInfo {
        std::uint32_t bot_base = 0;
        std::uint32_t top_base = 0;
        std::array<std::uint32_t, 3> bot_tri0{};
        std::array<std::uint32_t, 3> bot_tri1{};
        std::array<std::uint32_t, 3> top_tri0{};
        std::array<std::uint32_t, 3> top_tri1{};
    };
    std::vector<LayerSliceInfo> layer_slices;

    double tri_area() const noexcept { return 0.5 * side_xy * side_xy; }

    void build(
        const std::vector<LayerSpec> &layers,
        double air_pad_m,
        double uniform_alpha,
        double scalar_ms_ref,
        double scalar_a_ref)
    {
        check(!layers.empty(), "PeriodicMtjStackFixture requires at least one layer");
        alpha = uniform_alpha;

        const std::uint32_t n_mag_slices = static_cast<std::uint32_t>(layers.size() * 2u);
        const std::uint32_t n_slices = n_mag_slices + 2u; // +2 airbox end slices
        magnetic_node_count = static_cast<std::uint64_t>(n_mag_slices) * 4u;
        const std::uint32_t n_nodes = n_slices * 4u;

        auto push_slice_coords = [&](double z) {
            const double pts[4][2] = {
                {0.0, 0.0},
                {side_xy, 0.0},
                {0.0, side_xy},
                {side_xy, side_xy},
            };
            for (int k = 0; k < 4; ++k) {
                nodes_xyz.push_back(pts[k][0]);
                nodes_xyz.push_back(pts[k][1]);
                nodes_xyz.push_back(z);
            }
        };

        auto make_tangent = [](const std::array<double, 3> &m_in, double out_frame[6]) {
            const double mn = std::sqrt(m_in[0]*m_in[0] + m_in[1]*m_in[1] + m_in[2]*m_in[2]);
            const double m[3] = {m_in[0] / mn, m_in[1] / mn, m_in[2] / mn};
            double ref[3] = {0.0, 1.0, 0.0};
            if (std::abs(m[0]*ref[0] + m[1]*ref[1] + m[2]*ref[2]) > 0.9) {
                ref[0] = 0.0;
                ref[1] = 0.0;
                ref[2] = 1.0;
            }
            // e1 = normalize(ref - (ref.m) m), e2 = m x e1 (right-handed: m . (e1 x e2) = +1)
            const double rd = ref[0]*m[0] + ref[1]*m[1] + ref[2]*m[2];
            double e1[3] = {ref[0] - rd*m[0], ref[1] - rd*m[1], ref[2] - rd*m[2]};
            const double n1 = std::sqrt(e1[0]*e1[0] + e1[1]*e1[1] + e1[2]*e1[2]);
            e1[0] /= n1; e1[1] /= n1; e1[2] /= n1;
            const double e2[3] = {
                m[1]*e1[2] - m[2]*e1[1],
                m[2]*e1[0] - m[0]*e1[2],
                m[0]*e1[1] - m[1]*e1[0],
            };
            out_frame[0] = e1[0]; out_frame[1] = e1[1]; out_frame[2] = e1[2];
            out_frame[3] = e2[0]; out_frame[4] = e2[1]; out_frame[5] = e2[2];
        };

        // Magnetic nodes MUST come first (indices 0 .. magnetic_node_count - 1).
        m0_xyz.assign(3u * n_nodes, 0.0);
        h_vol0_xyz.assign(3u * n_nodes, 0.0);
        h_eff0_xyz.assign(3u * n_nodes, 0.0);
        h_ext0_xyz.assign(3u * n_nodes, 0.0);
        h_demag0_xyz.assign(3u * n_nodes, 0.0);
        phi0.assign(n_nodes, 0.0);
        tangent_frames_xyz.assign(6u * n_nodes, 0.0);
        alpha_per_node.assign(n_nodes, alpha);

        layer_slices.reserve(layers.size());
        for (std::size_t li = 0; li < layers.size(); ++li) {
            const auto &L = layers[li];
            const std::uint32_t bot = static_cast<std::uint32_t>(2u * li) * 4u;
            const std::uint32_t top = bot + 4u;
            push_slice_coords(L.z_bot);
            push_slice_coords(L.z_top);
            layer_slices.push_back(LayerSliceInfo{
                bot,
                top,
                {bot + 0u, bot + 1u, bot + 3u},
                {bot + 0u, bot + 3u, bot + 2u},
                {top + 0u, top + 1u, top + 3u},
                {top + 0u, top + 3u, top + 2u},
            });
            for (std::uint32_t n = bot; n < top + 4u; ++n) {
                const double mn = std::sqrt(L.m0[0]*L.m0[0] + L.m0[1]*L.m0[1] + L.m0[2]*L.m0[2]);
                for (int ax = 0; ax < 3; ++ax) {
                    m0_xyz[3u * n + ax] = L.m0[ax] / mn;
                    h_vol0_xyz[3u * n + ax] = L.h_vol0[ax];
                    h_ext0_xyz[3u * n + ax] = L.h_vol0[ax];
                    h_eff0_xyz[3u * n + ax] = L.use_h_eff0_override ? L.h_eff0_override[ax] : L.h_vol0[ax];
                }
                make_tangent(L.m0, &tangent_frames_xyz[6u * n]);
            }
        }
        // Airbox end slices come AFTER all magnetic nodes.
        const std::uint32_t air_bot = n_mag_slices * 4u;
        const std::uint32_t air_top = air_bot + 4u;
        push_slice_coords(layers.front().z_bot - air_pad_m);
        push_slice_coords(layers.back().z_top + air_pad_m);
        for (std::uint32_t n = air_bot; n < n_nodes; ++n) {
            m0_xyz[3u * n + 2u] = 1.0;
            double frame[6]{};
            make_tangent({0.0, 0.0, 1.0}, frame);
            for (int k = 0; k < 6; ++k) {
                tangent_frames_xyz[6u * n + k] = frame[k];
            }
        }

        auto add_slab_cells = [&](
            std::uint32_t bot_base,
            std::uint32_t top_base,
            std::uint32_t marker,
            double ms_elem,
            double a_elem)
        {
            // Tri 0: {0, 1, 3}, Tri 1: {0, 3, 2} (both positive CCW +z area)
            const std::uint32_t tris[2][3] = {{0u, 1u, 3u}, {0u, 3u, 2u}};
            for (int t = 0; t < 2; ++t) {
                cell_offsets.push_back(static_cast<std::uint32_t>(cell_nodes.size()));
                cell_types.push_back(FULLMAG_FEM_CELL_PRISM6);
                for (int k = 0; k < 3; ++k) cell_nodes.push_back(bot_base + tris[t][k]);
                for (int k = 0; k < 3; ++k) cell_nodes.push_back(top_base + tris[t][k]);
                cell_global_ordinals.push_back(static_cast<std::uint64_t>(cell_types.size() - 1u));
                cell_markers.push_back(marker);
                dg0_ms.push_back(ms_elem);
                dg0_a_ex.push_back(a_elem);
            }
        };

        auto add_wall_quads = [&](std::uint32_t bot_base, std::uint32_t top_base) {
            // 4 outer boundary walls on x=0 (marker 1), x=L (2), y=0 (3), y=L (4)
            const std::uint32_t edges[4][3] = {
                {0u, 2u, 1u}, // x=0
                {1u, 3u, 2u}, // x=L
                {0u, 1u, 3u}, // y=0
                {2u, 3u, 4u}, // y=L
            };
            for (int e = 0; e < 4; ++e) {
                const std::uint32_t a = edges[e][0];
                const std::uint32_t b = edges[e][1];
                facet_offsets.push_back(static_cast<std::uint32_t>(facet_nodes.size()));
                facet_types.push_back(FULLMAG_FEM_FACET_QUAD4);
                facet_roles.push_back(FULLMAG_FEM_FACET_ROLE_PERIODIC_SEAM);
                facet_nodes.push_back(bot_base + a);
                facet_nodes.push_back(bot_base + b);
                facet_nodes.push_back(top_base + b);
                facet_nodes.push_back(top_base + a);
                facet_global_ordinals.push_back(static_cast<std::uint64_t>(facet_types.size() - 1u));
                facet_markers.push_back(edges[e][2]);
            }
        };

        auto add_cap_tris = [&](std::uint32_t base, std::uint32_t marker) {
            const std::uint32_t tris[2][3] = {{0u, 1u, 3u}, {0u, 3u, 2u}};
            for (int t = 0; t < 2; ++t) {
                facet_offsets.push_back(static_cast<std::uint32_t>(facet_nodes.size()));
                facet_types.push_back(FULLMAG_FEM_FACET_TRI3);
                facet_roles.push_back(FULLMAG_FEM_FACET_ROLE_EXTERIOR);
                facet_nodes.push_back(base + tris[t][0]);
                facet_nodes.push_back(base + tris[t][1]);
                facet_nodes.push_back(base + tris[t][2]);
                facet_global_ordinals.push_back(static_cast<std::uint64_t>(facet_types.size() - 1u));
                facet_markers.push_back(marker);
            }
        };

        // Bottom airbox slab [air_bot -> layer[0].bot]
        add_slab_cells(air_bot, layer_slices.front().bot_base, 0u, 0.0, 0.0);
        add_wall_quads(air_bot, layer_slices.front().bot_base);
        add_cap_tris(air_bot, 10u);

        // Magnetic layers + nonmagnetic inter-layer spacers
        for (std::size_t li = 0; li < layers.size(); ++li) {
            const auto &sl = layer_slices[li];
            add_slab_cells(sl.bot_base, sl.top_base, 1u, layers[li].ms, layers[li].a_ex);
            add_wall_quads(sl.bot_base, sl.top_base);
            if (li + 1u < layers.size()) {
                const auto &next_sl = layer_slices[li + 1u];
                add_slab_cells(sl.top_base, next_sl.bot_base, 0u, 0.0, 0.0);
                add_wall_quads(sl.top_base, next_sl.bot_base);
            }
        }

        // Top airbox slab [layer.back().top -> air_top]
        add_slab_cells(layer_slices.back().top_base, air_top, 0u, 0.0, 0.0);
        add_wall_quads(layer_slices.back().top_base, air_top);
        add_cap_tris(air_top, 10u);

        cell_offsets.push_back(static_cast<std::uint32_t>(cell_nodes.size()));
        facet_offsets.push_back(static_cast<std::uint32_t>(facet_nodes.size()));
        periodic_boundary_pair_markers = {1u, 2u, 3u, 4u};

        // Periodic xy pairs and v6 certificate classes/relations on every slice
        scalar_classes.resize(n_nodes);
        magnetic_classes.assign(n_nodes, std::numeric_limits<std::uint32_t>::max());
        scalar_class_count = n_slices;
        magnetic_class_count = n_mag_slices;

        mag_region_ids.assign(static_cast<std::size_t>(magnetic_node_count), 1u);
        mag_axis_masks.resize(static_cast<std::size_t>(magnetic_node_count));
        scalar_region_ids.assign(n_nodes, 2u);
        scalar_axis_masks.resize(n_nodes);
        mag_roles = {{1u, 1u}};
        scalar_roles = {{2u, 2u}};

        for (std::uint32_t s = 0; s < n_slices; ++s) {
            const std::uint32_t b = s * 4u;
            const std::uint32_t masks[4] = {0u, 1u, 2u, 3u};
            for (int k = 0; k < 4; ++k) {
                scalar_classes[b + k] = s;
                scalar_axis_masks[b + k] = masks[k];
                if (s < n_mag_slices) {
                    magnetic_classes[b + k] = s;
                    mag_axis_masks[b + k] = masks[k];
                }
            }
            const std::pair<std::uint32_t, std::uint32_t> pairs[6] = {
                {b + 0u, b + 1u}, {b + 0u, b + 2u}, {b + 0u, b + 3u},
                {b + 1u, b + 2u}, {b + 1u, b + 3u}, {b + 2u, b + 3u},
            };
            for (const auto &pr : pairs) {
                periodic_node_pairs.push_back(pr.first);
                periodic_node_pairs.push_back(pr.second);
                if (s < n_mag_slices) ++magnetic_pair_count;
                else ++airbox_pair_count;
            }
            const FullmagFemModalCertificateV6Relation gens[3] = {
                {b + 0u, b + 1u, 1u, 1u},
                {b + 0u, b + 2u, 2u, 1u},
                {b + 0u, b + 3u, 3u, 2u},
            };
            const FullmagFemModalCertificateV6Relation clos[6] = {
                {b + 0u, b + 1u, 1u, 1u},
                {b + 0u, b + 2u, 2u, 1u},
                {b + 0u, b + 3u, 3u, 2u},
                {b + 1u, b + 2u, 3u, 2u},
                {b + 1u, b + 3u, 2u, 1u},
                {b + 2u, b + 3u, 1u, 1u},
            };
            for (const auto &g : gens) {
                scalar_generators.push_back(g);
                if (s < n_mag_slices) mag_generators.push_back(g);
            }
            for (const auto &c : clos) {
                scalar_closures.push_back(c);
                if (s < n_mag_slices) mag_closures.push_back(c);
            }
        }

        // Mesh descriptor
        mesh_desc = fullmag_fem_mesh_desc{
            FULLMAG_FEM_MESH_DESC_ABI_VERSION,
            sizeof(fullmag_fem_mesh_desc),
            nodes_xyz.data(), nodes_xyz.size(),
            cell_types.data(), cell_types.size(),
            cell_offsets.data(), cell_offsets.size(),
            cell_nodes.data(), cell_nodes.size(),
            cell_global_ordinals.data(), cell_global_ordinals.size(),
            cell_markers.data(), cell_markers.size(),
            facet_types.data(), facet_types.size(),
            facet_roles.data(), facet_roles.size(),
            facet_offsets.data(), facet_offsets.size(),
            facet_nodes.data(), facet_nodes.size(),
            facet_global_ordinals.data(), facet_global_ordinals.size(),
            facet_markers.data(), facet_markers.size(),
            periodic_node_pairs.data(), periodic_node_pairs.size(),
            periodic_boundary_pair_markers.data(), periodic_boundary_pair_markers.size(),
        };

        // Bootstrap v6 certificate binding & canonical map_binding_digest
        auto make_v6_view = [&](
            std::uint32_t view_kind,
            std::uint32_t part_role,
            const char *part_id,
            const char *topo_fp,
            std::uint64_t count,
            const std::uint32_t *rids,
            const std::uint32_t *amasks,
            const FullmagFemModalCertificateV6RegionRole *roles,
            std::uint64_t role_cnt,
            const FullmagFemModalCertificateV6Relation *gens,
            std::uint64_t gen_cnt,
            const FullmagFemModalCertificateV6Relation *clos,
            std::uint64_t clos_cnt)
        {
            FullmagFemModalCertificateV6View v{};
            v.view_kind = view_kind;
            v.part_role = part_role;
            v.part_identity = part_id;
            v.topology_fingerprint = topo_fp;
            v.node_count = count;
            v.region_ids = rids;
            v.boundary_axis_masks = amasks;
            v.region_roles = roles;
            v.region_role_count = role_cnt;
            v.generator_relations = gens;
            v.generator_relation_count = gen_cnt;
            v.closure_relations = clos;
            v.closure_relation_count = clos_cnt;
            v.require_complete_closure = 1u;
            return v;
        };
        static constexpr const char *kMagTopo =
            "sha256:aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
        static constexpr const char *kAirTopo =
            "sha256:bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb";
        static constexpr const char *kGenId = "mesh-generation:mtj-analytical-v1";
        cert_binding.schema_version = "periodic_mesh_certificate.v6";
        cert_binding.mesh_magnetic = make_v6_view(
            1u, 1u, "magnetic:mtj", kMagTopo, magnetic_node_count,
            mag_region_ids.data(), mag_axis_masks.data(),
            mag_roles.data(), mag_roles.size(),
            mag_generators.data(), mag_generators.size(),
            mag_closures.data(), mag_closures.size());
        cert_binding.payload_magnetic = make_v6_view(
            2u, 1u, "magnetic:mtj", kMagTopo, magnetic_node_count,
            mag_region_ids.data(), mag_axis_masks.data(),
            mag_roles.data(), mag_roles.size(),
            mag_generators.data(), mag_generators.size(),
            mag_closures.data(), mag_closures.size());
        cert_binding.mesh_scalar = make_v6_view(
            1u, 2u, "airbox:mtj", kAirTopo, n_nodes,
            scalar_region_ids.data(), scalar_axis_masks.data(),
            scalar_roles.data(), scalar_roles.size(),
            scalar_generators.data(), scalar_generators.size(),
            scalar_closures.data(), scalar_closures.size());
        cert_binding.payload_scalar = make_v6_view(
            2u, 2u, "airbox:mtj", kAirTopo, n_nodes,
            scalar_region_ids.data(), scalar_axis_masks.data(),
            scalar_roles.data(), scalar_roles.size(),
            scalar_generators.data(), scalar_generators.size(),
            scalar_closures.data(), scalar_closures.size());

        auto to_cpp_view = [&](const FullmagFemModalCertificateV6View &src) {
            fd::MeshSymmetryCertificateV6View out{};
            out.schema_version = cert_binding.schema_version;
            out.view_kind = static_cast<fd::MeshSymmetryCertificateV6ViewKind>(src.view_kind);
            out.part_role = static_cast<fd::MeshSymmetryCertificatePartRole>(src.part_role);
            out.part_identity = src.part_identity;
            out.topology_fingerprint = src.topology_fingerprint;
            out.node_count = src.node_count;
            out.region_ids = src.region_ids;
            out.boundary_axis_masks = src.boundary_axis_masks;
            out.region_roles =
                reinterpret_cast<const fd::MeshSymmetryCertificateRegionRole *>(src.region_roles);
            out.region_role_count = src.region_role_count;
            out.generator_relations =
                reinterpret_cast<const fd::MeshSymmetryCertificateV6Relation *>(src.generator_relations);
            out.generator_relation_count = src.generator_relation_count;
            out.closure_relations =
                reinterpret_cast<const fd::MeshSymmetryCertificateV6Relation *>(src.closure_relations);
            out.closure_relation_count = src.closure_relation_count;
            out.require_complete_closure = src.require_complete_closure != 0u;
            out.expected_class_ids = src.expected_class_ids;
            out.expected_class_id_count = src.expected_class_id_count;
            out.expected_class_digests =
                reinterpret_cast<const fd::MeshSymmetryCertificateV6ClassDigest *>(src.expected_class_digests);
            out.expected_class_digest_count = src.expected_class_digest_count;
            return out;
        };

        fd::MeshSymmetryCertificateV6BindingRequest boot_req{};
        boot_req.schema_version = cert_binding.schema_version;
        boot_req.mesh_generation_identity = kGenId;
        boot_req.mesh_magnetic = to_cpp_view(cert_binding.mesh_magnetic);
        boot_req.payload_magnetic = to_cpp_view(cert_binding.payload_magnetic);
        boot_req.mesh_scalar = to_cpp_view(cert_binding.mesh_scalar);
        boot_req.payload_scalar = to_cpp_view(cert_binding.payload_scalar);
        boot_req.payload_binding_digest =
            "sha256:0000000000000000000000000000000000000000000000000000000000000000";
        fd::MeshSymmetryCertificateV6Binding boot_res{};
        (void)fd::verify_mesh_symmetry_certificate_v6(boot_req, boot_res);
        check(!boot_res.magnetic_canonical_class_ids.empty() &&
                  !boot_res.scalar_canonical_class_ids.empty(),
              "v6 bootstrap must expose canonical class IDs");

        mag_expected_ids = boot_res.magnetic_canonical_class_ids;
        scalar_expected_ids = boot_res.scalar_canonical_class_ids;
        mag_digest_strings = boot_res.magnetic_class_digests;
        scalar_digest_strings = boot_res.scalar_class_digests;
        for (std::size_t i = 0; i < mag_digest_strings.size(); ++i) {
            mag_digests.push_back({static_cast<std::uint64_t>(i) * 4u, 4u, mag_digest_strings[i].c_str()});
        }
        for (std::size_t i = 0; i < scalar_digest_strings.size(); ++i) {
            scalar_digests.push_back({static_cast<std::uint64_t>(i) * 4u, 4u, scalar_digest_strings[i].c_str()});
        }
        cert_binding.payload_magnetic.expected_class_ids = mag_expected_ids.data();
        cert_binding.payload_magnetic.expected_class_id_count = mag_expected_ids.size();
        cert_binding.payload_magnetic.expected_class_digests = mag_digests.data();
        cert_binding.payload_magnetic.expected_class_digest_count = mag_digests.size();
        cert_binding.payload_scalar.expected_class_ids = scalar_expected_ids.data();
        cert_binding.payload_scalar.expected_class_id_count = scalar_expected_ids.size();
        cert_binding.payload_scalar.expected_class_digests = scalar_digests.data();
        cert_binding.payload_scalar.expected_class_digest_count = scalar_digests.size();

        boot_req.payload_magnetic = to_cpp_view(cert_binding.payload_magnetic);
        boot_req.payload_scalar = to_cpp_view(cert_binding.payload_scalar);
        fd::MeshSymmetryCertificateV6Binding preimage_res{};
        (void)fd::verify_mesh_symmetry_certificate_v6(boot_req, preimage_res);
        check(!preimage_res.canonical_preimage.empty() &&
                  preimage_res.canonical_preimage_sha256[0] != '\0',
              "v6 preimage bootstrap must succeed");

        canonical_preimage = preimage_res.canonical_preimage;
        canonical_preimage_sha256 = preimage_res.canonical_preimage_sha256;
        magnetic_class_digest_sha256 = preimage_res.magnetic_class_digest_sha256;
        scalar_class_digest_sha256 = preimage_res.scalar_class_digest_sha256;

        boot_req.payload_binding_digest = canonical_preimage_sha256.c_str();
        fd::MeshSymmetryCertificateV6Binding accepted{};
        check(fd::verify_mesh_symmetry_certificate_v6(boot_req, accepted) ==
                      fd::FrequencyDomainStatus::ok &&
                  accepted.accepted,
              accepted.rejection_reason);

        static constexpr const char *kDummySha =
            "sha256:1111111111111111111111111111111111111111111111111111111111111111";
        static constexpr const char *kAccSha =
            "sha256:2222222222222222222222222222222222222222222222222222222222222222";

        lin_desc = FullmagFemModalLinearizationDescriptor{};
        lin_desc.abi_version = FULLMAG_FEM_MODAL_LINEARIZATION_DESCRIPTOR_V1_ABI_VERSION;
        lin_desc.struct_size = sizeof(lin_desc);
        lin_desc.schema_version = FULLMAG_FEM_MODAL_LINEARIZATION_DESCRIPTOR_SCHEMA;
        lin_desc.node_count = n_nodes;
        lin_desc.tangent_dof_count = 2u * n_nodes;
        lin_desc.coordinate_unit = "m";
        lin_desc.magnetisation_unit = "A/m";
        lin_desc.time_unit = "s";
        lin_desc.frequency_unit = "Hz";
        lin_desc.angular_frequency_unit = "rad/s";
        lin_desc.linearization_state_digest = kDummySha;
        lin_desc.equilibrium_digest = kDummySha;
        lin_desc.exchange_term_digest = kDummySha;
        lin_desc.field_term_digest = kDummySha;
        lin_desc.demag_term_digest = kDummySha;
        lin_desc.operator_input_digest = kDummySha;
        lin_desc.demag_provider_signature = kDummySha;
        lin_desc.term_presence_mask =
            FULLMAG_FEM_MODAL_LINEARIZATION_TERM_EXCHANGE |
            FULLMAG_FEM_MODAL_LINEARIZATION_TERM_FIELD |
            FULLMAG_FEM_MODAL_LINEARIZATION_TERM_DEMAG;
        lin_desc.tangent_frame_xyz = tangent_frames_xyz.data();
        lin_desc.tangent_frame_xyz_count = tangent_frames_xyz.size();
        lin_desc.equilibrium_m0_xyz = m0_xyz.data();
        lin_desc.equilibrium_m0_xyz_count = m0_xyz.size();
        lin_desc.effective_field_h_eff0_xyz = h_eff0_xyz.data();
        lin_desc.effective_field_h_eff0_xyz_count = h_eff0_xyz.size();
        lin_desc.external_field_h_ext0_xyz = h_ext0_xyz.data();
        lin_desc.external_field_h_ext0_xyz_count = h_ext0_xyz.size();
        lin_desc.alpha_per_node = alpha_per_node.data();
        lin_desc.alpha_per_node_count = alpha_per_node.size();
        lin_desc.uniform_saturation_magnetisation_a_per_m = scalar_ms_ref;

        exchange_view = FullmagFemModalExchangeMaterialView{};
        exchange_view.abi_version = FULLMAG_FEM_MODAL_EXCHANGE_MATERIAL_VIEW_V1_ABI_VERSION;
        exchange_view.struct_size = sizeof(exchange_view);
        exchange_view.schema_version = FULLMAG_FEM_MODAL_EXCHANGE_MATERIAL_VIEW_SCHEMA;
        exchange_view.material_kind = FULLMAG_FEM_MODAL_EXCHANGE_MATERIAL_KIND_AEX;
        exchange_view.exchange_stiffness_j_per_m = scalar_a_ref;

        payload = FullmagFemModalSharedDomainPayload{};
        payload.abi_version = FULLMAG_FEM_FREQUENCY_DOMAIN_ABI_VERSION;
        payload.struct_size = sizeof(payload);
        payload.mesh = &mesh_desc;
        payload.equilibrium_m0_xyz = m0_xyz.data();
        payload.equilibrium_m0_xyz_count = m0_xyz.size();
        payload.uniform_saturation_magnetisation_a_per_m = scalar_ms_ref;
        payload.gamma0_m_per_a_s = kGamma0;
        payload.scalar_reduced_node = scalar_classes.data();
        payload.scalar_reduced_node_count = scalar_class_count;
        payload.magnetic_reduced_node = magnetic_classes.data();
        payload.magnetic_reduced_node_count = magnetic_class_count;
        payload.magnetic_pair_count = magnetic_pair_count;
        payload.airbox_pair_count = airbox_pair_count;
        payload.boundary_kind = "robin";
        payload.robin_beta = 1.0;
        payload.boundary_marker = 10u;
        payload.equilibrium_digest = kDummySha;
        payload.mesh_certificate_digest = kDummySha;
        payload.mesh_certificate_schema = "periodic_mesh_certificate.v6";
        payload.linearization_state_digest = kDummySha;
        payload.linearization_m0_xyz = m0_xyz.data();
        payload.linearization_m0_xyz_count = m0_xyz.size();
        payload.linearization_h_eff0_xyz = h_eff0_xyz.data();
        payload.linearization_h_eff0_xyz_count = h_eff0_xyz.size();
        payload.linearization_h_demag0_xyz = h_demag0_xyz.data();
        payload.linearization_h_demag0_xyz_count = h_demag0_xyz.size();
        payload.linearization_phi0 = phi0.data();
        payload.linearization_phi0_count = phi0.size();
        payload.equilibrium_id = "equilibrium_artifact.v7:mtj-analytical";
        payload.mesh_snapshot_id = kDummySha;
        payload.material_snapshot_id = kDummySha;
        payload.physics_snapshot_id = kDummySha;
        payload.boundary_snapshot_id = kDummySha;
        payload.producer_run_id = "test:fem-eigen-mtj-analytical";
        payload.equilibrium_content_sha256 = kDummySha;
        payload.demag_model = "poisson_robin";
        payload.m0_norm_tolerance = 1.0e-8;
        payload.boundary_gauge_digest = kDummySha;
        payload.bias_field_sample_id = "bias:0";
        payload.bias_field_sample_signature = kDummySha;
        payload.magnetic_part_identity = "magnetic:mtj";
        payload.airbox_part_identity = "airbox:mtj";
        payload.mesh_generation_identity = kGenId;
        payload.canonical_preimage = canonical_preimage.c_str();
        payload.canonical_preimage_len = canonical_preimage.size();
        payload.canonical_preimage_sha256 = canonical_preimage_sha256.c_str();
        payload.magnetic_class_digest_sha256 = magnetic_class_digest_sha256.c_str();
        payload.scalar_class_digest_sha256 = scalar_class_digest_sha256.c_str();
        payload.certificate_binding_status = FULLMAG_FEM_MODAL_CERTIFICATE_BINDING_ACCEPTED;
        payload.certificate_binding_reason = "none";
        payload.certificate_binding_v6 = &cert_binding;
        payload.linearization_descriptor = &lin_desc;
        payload.exchange_material_view = &exchange_view;
        payload.acceptance_criterion = "energy";
        payload.acceptance_metric_kind = "total_energy_plateau_range_j";
        payload.acceptance_unit = "J";
        payload.acceptance_metric_value = 1.0e-20;
        payload.acceptance_threshold = 1.0e-18;
        payload.acceptance_certificate_sha256 = kAccSha;

        char map_err[256]{};
        check(fd::compute_modal_shared_domain_map_binding_digest(
                  payload, accepted, magnetic_node_count, map_binding_digest_sha256, map_err) ==
                  fd::FrequencyDomainStatus::ok,
              map_err);
        payload.mesh_certificate_map_binding_digest = map_binding_digest_sha256.c_str();
    }
};

struct MtjExtBuilder {
    FullmagFemModalDg0MaterialFieldV1 dg0{};
    std::vector<FullmagFemModalRkkyFacetPairV1> rkky;
    std::vector<FullmagFemModalExchangeBiasFacetV1> eb;
    std::vector<FullmagFemModalIpmaVcmaFacetV1> ipma;
    std::vector<FullmagFemModalSttFacetPairV1> stt;

    void add_rkky(
        const std::array<std::uint32_t, 3> &m_tri,
        const std::array<std::uint32_t, 3> &p_tri,
        double area,
        double j1,
        double j2)
    {
        rkky.push_back(FullmagFemModalRkkyFacetPairV1{
            {m_tri[0], m_tri[1], m_tri[2]},
            {p_tri[0], p_tri[1], p_tri[2]},
            area,
            j1,
            j2});
    }

    void add_eb(
        const std::array<std::uint32_t, 3> &tri,
        double area,
        double j_eb,
        double k_rot,
        std::array<double, 3> u_eb)
    {
        eb.push_back(FullmagFemModalExchangeBiasFacetV1{
            {tri[0], tri[1], tri[2]},
            0u,
            area,
            j_eb,
            k_rot,
            {u_eb[0], u_eb[1], u_eb[2]}});
    }

    void add_ipma(
        const std::array<std::uint32_t, 3> &tri,
        double area,
        double ks0,
        double xi,
        double dphi,
        double tb,
        std::array<double, 3> n_hat)
    {
        ipma.push_back(FullmagFemModalIpmaVcmaFacetV1{
            {tri[0], tri[1], tri[2]},
            0u,
            area,
            ks0,
            xi,
            dphi,
            tb,
            {n_hat[0], n_hat[1], n_hat[2]}});
    }

    void add_stt(
        const std::array<std::uint32_t, 3> &fl_tri,
        const std::array<std::uint32_t, 3> &rl_tri,
        std::uint32_t fl_active,
        std::uint32_t rl_active,
        double area,
        double tau_fl,
        double tau_dl,
        double dtau_fl,
        double dtau_dl,
        std::array<double, 3> rl_m0,
        std::uint32_t fl_receives_torque,
        std::uint32_t rl_receives_torque,
        std::array<double, 3> fl_m0 = {1.0, 0.0, 0.0})
    {
        stt.push_back(FullmagFemModalSttFacetPairV1{
            {fl_tri[0], fl_tri[1], fl_tri[2]},
            {rl_tri[0], rl_tri[1], rl_tri[2]},
            fl_active,
            rl_active,
            fl_receives_torque,
            rl_receives_torque,
            area,
            tau_fl,
            tau_dl,
            dtau_fl,
            dtau_dl,
            {fl_m0[0], fl_m0[1], fl_m0[2]},
            {rl_m0[0], rl_m0[1], rl_m0[2]}});
    }

    void add_stt(
        const std::array<std::uint32_t, 3> &fl_tri,
        const std::array<std::uint32_t, 3> &rl_tri,
        std::uint32_t fl_active,
        std::uint32_t rl_active,
        double area,
        double tau_fl,
        double tau_dl,
        double dtau_fl,
        double dtau_dl,
        std::array<double, 3> rl_m0)
    {
        add_stt(
            fl_tri,
            rl_tri,
            fl_active,
            rl_active,
            area,
            tau_fl,
            tau_dl,
            dtau_fl,
            dtau_dl,
            rl_m0,
            fl_active,
            rl_active,
            {1.0, 0.0, 0.0});
    }

    FullmagFemModalMtjExtensionV1 build(
        PeriodicMtjStackFixture &fix,
        std::uint32_t extra_term_mask,
        std::uint32_t mtj_flags,
        bool provide_volume_only_h_eff0,
        bool use_dg0 = true)
    {
        fix.lin_desc.term_presence_mask =
            FULLMAG_FEM_MODAL_LINEARIZATION_TERM_EXCHANGE |
            FULLMAG_FEM_MODAL_LINEARIZATION_TERM_FIELD |
            FULLMAG_FEM_MODAL_LINEARIZATION_TERM_DEMAG |
            extra_term_mask;

        dg0 = FullmagFemModalDg0MaterialFieldV1{};
        dg0.prefix.abi_version = FULLMAG_MTJ_ABI_V1;
        dg0.prefix.struct_version = FULLMAG_MTJ_STRUCT_VERSION_V1;
        dg0.prefix.struct_size = sizeof(dg0);
        dg0.element_count = fix.cell_types.size();
        dg0.ms_per_element_a_per_m = fix.dg0_ms.data();
        dg0.a_ex_per_element_j_per_m = fix.dg0_a_ex.data();

        FullmagFemModalMtjExtensionV1 ext{};
        ext.prefix.abi_version = FULLMAG_MTJ_ABI_V1;
        ext.prefix.struct_version = FULLMAG_MTJ_STRUCT_VERSION_V1;
        ext.prefix.struct_size = sizeof(ext);
        ext.mtj_flags = mtj_flags;
        ext.schema_version = FULLMAG_FEM_MODAL_MTJ_EXTENSION_V1_SCHEMA;
        ext.mtj_extension_digest =
            "sha256:3333333333333333333333333333333333333333333333333333333333333333";
        ext.dg0_materials = use_dg0 ? &dg0 : nullptr;
        if (provide_volume_only_h_eff0) {
            ext.volume_only_h_eff0_xyz = fix.h_vol0_xyz.data();
            ext.volume_only_h_eff0_xyz_count = fix.h_vol0_xyz.size();
        }
        ext.rkky_facet_pairs = rkky.empty() ? nullptr : rkky.data();
        ext.rkky_facet_pair_count = rkky.size();
        ext.exchange_bias_facets = eb.empty() ? nullptr : eb.data();
        ext.exchange_bias_facet_count = eb.size();
        ext.ipma_vcma_facets = ipma.empty() ? nullptr : ipma.data();
        ext.ipma_vcma_facet_count = ipma.size();
        ext.stt_facet_pairs = stt.empty() ? nullptr : stt.data();
        ext.stt_facet_pair_count = stt.size();
        return ext;
    }
};

struct SolvedMode {
    double freq_hz = 0.0;
    double lambda_real_per_s = 0.0;
    double decay_rate_per_s = 0.0;
};

std::vector<SolvedMode> run_solve_target(
    const PeriodicMtjStackFixture &fix,
    const FullmagFemModalMtjExtensionV1 &ext,
    int32_t exec_target,
    const char *target_kind,
    double target_freq_hz,
    double freq_min_hz,
    double freq_max_hz,
    std::uint32_t req_modes,
    int32_t include_damping,
    bool expect_non_hermitian)
{
    FullmagFemModalMtjSolveRequestV1 req{};
    req.prefix.abi_version = FULLMAG_MTJ_ABI_V1;
    req.prefix.struct_version = FULLMAG_MTJ_STRUCT_VERSION_V1;
    req.prefix.struct_size = sizeof(req);
    req.shared_domain_payload = &fix.payload;
    req.mtj_extension = &ext;
    req.target_kind = target_kind;
    req.target_frequency_hz = target_freq_hz;
    req.frequency_min_hz = freq_min_hz;
    req.frequency_max_hz = freq_max_hz;
    req.residual_tolerance = 1.0e-9;
    req.requested_mode_count = req_modes;
    req.max_outer_iterations = 256;
    req.max_linear_iterations = 512;
    req.execution_target = exec_target;
    req.include_gilbert_damping = include_damping;
    req.export_eigenvectors = 1;
    req.alpha_uniform = fix.alpha;
    req.gamma0_m_per_a_s = kGamma0;
    req.mu0_t_m_a = kMu0;

    MtjSolveResultGuard out{};
    const int32_t rc = fullmag_fem_modal_mtj_shared_domain_solve_v1(&req, &out.value);
    if (rc != FULLMAG_FEM_OK || out.value.status != FULLMAG_FEM_OK) {
        std::fprintf(
            stderr,
            "Solve failed (target=%d, rc=%d, status=%d): %s [diag=%s]\n",
            exec_target,
            rc,
            out.value.status,
            out.value.error_message,
            out.value.diagnostics_json);
        std::exit(1);
    }
    check(out.value.accepted_mode_count >= req_modes, "expected at least requested_mode_count modes");
    check((out.value.is_non_hermitian != 0u) == expect_non_hermitian,
          "result is_non_hermitian flag must match request physics");
    if (exec_target == FULLMAG_FEM_MODAL_MTJ_EXECUTION_GPU) {
        check(out.value.cpu_fallback_used == 0u,
              "forced GPU MTJ eigen solve must never silently fall back to CPU");
        if (expect_non_hermitian) {
            check(out.value.used_cudss_mtype_general == 1u &&
                      out.value.used_cudss_mtype_hermitian == 0u &&
                      out.value.cudss_matrix_type_code == FULLMAG_FEM_CUDSS_MTYPE_GENERAL &&
                      out.value.cudss_matrix_view_code == FULLMAG_FEM_CUDSS_MVIEW_FULL,
                  "non-Hermitian GPU MTJ solve must use CUDSS_MTYPE_GENERAL, CUDSS_MVIEW_FULL");
        } else {
            check(out.value.used_cudss_mtype_hermitian == 1u &&
                      out.value.used_cudss_mtype_general == 0u &&
                      out.value.cudss_matrix_type_code == FULLMAG_FEM_CUDSS_MTYPE_HERMITIAN &&
                      out.value.cudss_matrix_view_code == FULLMAG_FEM_CUDSS_MVIEW_LOWER,
                  "conservative GPU MTJ solve must preserve CUDSS_MTYPE_HERMITIAN, CUDSS_MVIEW_LOWER");
        }
    }

    std::vector<SolvedMode> modes;
    modes.reserve(out.value.accepted_mode_count);
    for (std::uint32_t i = 0u; i < out.value.accepted_mode_count; ++i) {
        modes.push_back(SolvedMode{
            out.value.frequency_hz[i],
            out.value.eigenvalue_real_per_s[i],
            out.value.decay_rate_per_s[i],
        });
    }
    std::sort(modes.begin(), modes.end(), [](const SolvedMode &a, const SolvedMode &b) {
        return a.freq_hz < b.freq_hz;
    });
    return modes;
}

template <typename CheckFn>
void verify_cpu_and_gpu(
    const PeriodicMtjStackFixture &fix,
    const FullmagFemModalMtjExtensionV1 &ext,
    const char *target_kind,
    double target_freq_hz,
    double freq_min_hz,
    double freq_max_hz,
    std::uint32_t req_modes,
    int32_t include_damping,
    bool expect_non_hermitian,
    CheckFn &&check_fn)
{
    std::vector<SolvedMode> cpu_modes;
    if (cpu_slepc_compiled()) {
        cpu_modes = run_solve_target(
            fix, ext, FULLMAG_FEM_MODAL_MTJ_EXECUTION_CPU,
            target_kind, target_freq_hz, freq_min_hz, freq_max_hz,
            req_modes, include_damping, expect_non_hermitian);
        check_fn("CPU", cpu_modes);
    }

    const bool req_cuda = require_cuda_tests_env();
    if (gpu_modal_compiled() && has_usable_cuda_device()) {
        const auto gpu_modes = run_solve_target(
            fix, ext, FULLMAG_FEM_MODAL_MTJ_EXECUTION_GPU,
            target_kind, target_freq_hz, freq_min_hz, freq_max_hz,
            req_modes, include_damping, expect_non_hermitian);
        check_fn("GPU", gpu_modes);
        if (!cpu_modes.empty()) {
            check(gpu_modes.size() >= req_modes && cpu_modes.size() >= req_modes,
                  "CPU and GPU must return comparable mode counts");
            for (std::uint32_t i = 0u; i < req_modes; ++i) {
                check_rel(gpu_modes[i].freq_hz, cpu_modes[i].freq_hz, 1.0e-5, 1.0,
                          "GPU vs CPU modal frequency parity");
                if (expect_non_hermitian) {
                    check_rel(gpu_modes[i].decay_rate_per_s, cpu_modes[i].decay_rate_per_s,
                              1.0e-4, 1.0e4, "GPU vs CPU modal decay rate parity");
                }
            }
        }
    } else if (req_cuda) {
        fail("FULLMAG_REQUIRE_CUDA_TESTS=1 requires a CUDA device + SLEPc + cuDSS GPU modal runtime");
    }
}

void test_validation_guards()
{
    PeriodicMtjStackFixture fix;
    fix.build({LayerSpec{0.0, 2.0e-9, 8.0e5, 13.0e-12, {1.0, 0.0, 0.0}, {8.0e4, 0.0, 0.0}}},
              1.0e-8, 0.01, 8.0e5, 13.0e-12);
    MtjExtBuilder builder;
    const auto &sl = fix.layer_slices[0];
    builder.add_eb(sl.bot_tri0, fix.tri_area(), 1.0e-4, 0.0, {1.0, 0.0, 0.0});

    // 1. Reject double-counting risk when volume_only_h_eff0_xyz == nullptr and flag absent.
    const auto bad_dc = builder.build(
        fix,
        FULLMAG_FEM_MODAL_LINEARIZATION_TERM_EXCHANGE_BIAS,
        FULLMAG_FEM_MODAL_MTJ_FLAG_NONE,
        /*provide_volume_only_h_eff0=*/false);
    char err[256]{};
    const int32_t rc_dc = fullmag_fem_modal_mtj_extension_v1_validate(
        &bad_dc,
        fix.lin_desc.term_presence_mask,
        fix.nodes_xyz.size() / 3u,
        fix.cell_types.size(),
        err,
        sizeof(err));
    check(rc_dc != FULLMAG_FEM_OK && std::strstr(err, "mtj_surface_double_counting_risk") != nullptr,
          "must reject surface MTJ terms without volume_only_h_eff0_xyz or H_EFF0_EXCLUDES_SURFACE");

    // 2. Reject non-zero DL-STT missing INCLUDE_DL_STT / NON_HERMITIAN flags.
    MtjExtBuilder stt_builder;
    stt_builder.add_stt(sl.top_tri0, {0u, 0u, 0u}, 1u, 0u, fix.tri_area(), 0.0, 1.0e-5, 0.0, 0.0, {1.0, 0.0, 0.0});
    const auto bad_stt = stt_builder.build(
        fix,
        FULLMAG_FEM_MODAL_LINEARIZATION_TERM_LINEARIZED_STT,
        FULLMAG_FEM_MODAL_MTJ_FLAG_H_EFF0_EXCLUDES_SURFACE,
        /*provide_volume_only_h_eff0=*/true);
    std::memset(err, 0, sizeof(err));
    const int32_t rc_stt = fullmag_fem_modal_mtj_extension_v1_validate(
        &bad_stt,
        fix.lin_desc.term_presence_mask,
        fix.nodes_xyz.size() / 3u,
        fix.cell_types.size(),
        err,
        sizeof(err));
    check(rc_stt != FULLMAG_FEM_OK,
          "must fail closed if non-zero DL-STT lacks INCLUDE_DL_STT/NON_HERMITIAN flags");

    // 3. Forced GPU without CUDA runtime must NEVER fall back to CPU.
    if (!gpu_modal_compiled() || !has_usable_cuda_device()) {
        if (require_cuda_tests_env()) {
            fail("FULLMAG_REQUIRE_CUDA_TESTS=1 is set but GPU modal/CUDA runtime is unavailable");
        }
        const auto valid_stt = stt_builder.build(
            fix,
            FULLMAG_FEM_MODAL_LINEARIZATION_TERM_LINEARIZED_STT,
            FULLMAG_FEM_MODAL_MTJ_FLAG_H_EFF0_EXCLUDES_SURFACE |
                FULLMAG_FEM_MODAL_MTJ_FLAG_INCLUDE_DL_STT |
                FULLMAG_FEM_MODAL_MTJ_FLAG_NON_HERMITIAN |
                FULLMAG_FEM_MODAL_MTJ_FLAG_REQUIRE_CUDSS_GENERAL |
                FULLMAG_FEM_MODAL_MTJ_FLAG_LUMPED_MASS,
            true);
        FullmagFemModalMtjSolveRequestV1 gpu_req{};
        gpu_req.prefix.abi_version = FULLMAG_MTJ_ABI_V1;
        gpu_req.prefix.struct_version = FULLMAG_MTJ_STRUCT_VERSION_V1;
        gpu_req.prefix.struct_size = sizeof(gpu_req);
        gpu_req.shared_domain_payload = &fix.payload;
        gpu_req.mtj_extension = &valid_stt;
        gpu_req.target_kind = "nearest_frequency";
        gpu_req.target_frequency_hz = 5.0e9;
        gpu_req.residual_tolerance = 1.0e-9;
        gpu_req.requested_mode_count = 1u;
        gpu_req.max_outer_iterations = 128;
        gpu_req.max_linear_iterations = 256;
        gpu_req.execution_target = FULLMAG_FEM_MODAL_MTJ_EXECUTION_GPU;
        gpu_req.include_gilbert_damping = 1;
        gpu_req.alpha_uniform = fix.alpha;
        gpu_req.gamma0_m_per_a_s = kGamma0;
        gpu_req.mu0_t_m_a = kMu0;
        MtjSolveResultGuard out{};
        const int32_t rc_gpu = fullmag_fem_modal_mtj_shared_domain_solve_v1(&gpu_req, &out.value);
        check(rc_gpu != FULLMAG_FEM_OK && out.value.cpu_fallback_used == 0u,
              "forced GPU must fail closed without silent CPU fallback when CUDA is unavailable");
    }
    std::printf("[PASS] validation & zero-fallback guards\n");
}

void test_rkky_quadrature_contract()
{
    PeriodicMtjStackFixture fix;
    fix.build(
        {LayerSpec{0.0, 2.0e-9, 8.0e5, 16.0e-12, {1.0, 0.0, 0.0}, {0.0, 0.0, 0.0}},
         LayerSpec{3.0e-9, 5.0e-9, 8.0e5, 16.0e-12, {-1.0, 0.0, 0.0}, {0.0, 0.0, 0.0}}},
        1.0e-8, 0.0, 8.0e5, 16.0e-12);
    const auto &s1 = fix.layer_slices[0];
    const auto &s2 = fix.layer_slices[1];
    constexpr double j1 = -0.6e-3;
    constexpr double j2 = -0.1e-3;
    MtjExtBuilder scalar_builder;
    scalar_builder.add_rkky(s1.top_tri0, s2.bot_tri0, fix.tri_area(), j1, j2);
    scalar_builder.add_rkky(s1.top_tri1, s2.bot_tri1, fix.tri_area(), j1, j2);
    const auto scalar = scalar_builder.build(
        fix, FULLMAG_FEM_MODAL_LINEARIZATION_TERM_INTERLAYER_EXCHANGE,
        FULLMAG_FEM_MODAL_MTJ_FLAG_LUMPED_MASS |
            FULLMAG_FEM_MODAL_MTJ_FLAG_H_EFF0_EXCLUDES_SURFACE, false);

    std::vector<FullmagFemModalRkkyFacetPairV1> samples;
    for (const auto &pair : scalar_builder.rkky) {
        for (unsigned q = 0u; q < FULLMAG_FEM_MODAL_MTJ_IEC_QUADRATURE_COUNT; ++q) {
            samples.push_back(pair);
        }
    }
    auto mapped = scalar;
    mapped.mtj_flags |= FULLMAG_FEM_MODAL_MTJ_FLAG_IEC_QUADRATURE;
    mapped.rkky_facet_pairs = samples.data();
    mapped.rkky_facet_pair_count = samples.size();
    char err[256]{};
    const auto validate = [&](const FullmagFemModalMtjExtensionV1 &ext, std::uint32_t mask) {
        return fullmag_fem_modal_mtj_extension_v1_validate(
            &ext, mask, fix.nodes_xyz.size() / 3u, fix.cell_types.size(), err, sizeof(err));
    };
    check(validate(mapped, fix.lin_desc.term_presence_mask) == FULLMAG_FEM_OK, err);
    auto bad = mapped;
    --bad.rkky_facet_pair_count;
    check(validate(bad, fix.lin_desc.term_presence_mask) != FULLMAG_FEM_OK,
          "reject incomplete IEC quadrature group");
    check(validate(mapped, fix.lin_desc.term_presence_mask &
                             ~FULLMAG_FEM_MODAL_LINEARIZATION_TERM_INTERLAYER_EXCHANGE) != FULLMAG_FEM_OK,
          "reject unadvertised IEC quadrature flag");
    samples[1].area_m2 *= 2.0;
    check(validate(mapped, fix.lin_desc.term_presence_mask) != FULLMAG_FEM_OK,
          "reject inconsistent IEC quadrature areas");
    samples[1].area_m2 = samples[0].area_m2;
    std::swap(samples[1].minus_nodes[0], samples[1].minus_nodes[1]);
    check(validate(mapped, fix.lin_desc.term_presence_mask) != FULLMAG_FEM_OK,
          "reject inconsistent IEC quadrature nodes");
    std::swap(samples[1].minus_nodes[0], samples[1].minus_nodes[1]);
    samples[1].j2_j_per_m2 = std::numeric_limits<double>::quiet_NaN();
    check(validate(mapped, fix.lin_desc.term_presence_mask) != FULLMAG_FEM_OK,
          "reject non-finite IEC quadrature coefficient");
    samples[1].j2_j_per_m2 = j2;

    const auto assemble = [&](const FullmagFemModalMtjExtensionV1 &ext) {
        fd::PoissonAirboxSharedDomainAssemblyResult out{};
        check(fd::assemble_poisson_airbox_shared_domain_payload(
                  fix.payload, &out, nullptr, 0u, nullptr, nullptr, true, &ext) ==
                  fd::FrequencyDomainStatus::ok,
              out.error_message);
        std::vector<double> dense(static_cast<size_t>(out.q_dof_count * out.q_dof_count), 0.0);
        for (std::uint64_t r = 0u; r < out.a_qq.row_count; ++r) {
            for (std::uint32_t k = out.a_qq.row_offsets[r]; k < out.a_qq.row_offsets[r + 1u]; ++k) {
                dense[r * out.q_dof_count + out.a_qq.column_indices[k]] += out.a_qq.values[k];
            }
        }
        return dense;
    };
    const auto scalar_matrix = assemble(scalar);
    const auto broadcast_matrix = assemble(mapped);
    check(scalar_matrix.size() == broadcast_matrix.size(), "mapped IEC matrix extent");
    for (size_t i = 0; i < scalar_matrix.size(); ++i) {
        check_rel(broadcast_matrix[i], scalar_matrix[i], 1.0e-12, 1.0e-30,
                  "broadcast IEC quadrature matches scalar");
    }
    // Change a single point on one facet. The Hessian must respond to its local J1/J2.
    samples[0].j1_j_per_m2 *= 2.0;
    samples[0].j2_j_per_m2 *= 3.0;
    const auto varied_matrix = assemble(mapped);
    bool changed = false;
    for (size_t i = 0; i < scalar_matrix.size(); ++i) {
        changed |= std::abs(varied_matrix[i] - scalar_matrix[i]) > 1.0e-28;
    }
    check(changed, "local IEC quadrature changes magnetic Hessian");
}

void test_rkky_saf_and_dg0_analytical()
{
    // Symmetric AP SAF: m10 = +x, m20 = -x, stabilized by J_eb = H_a * mu0 * Ms * t along +/-x,
    // coupled via J1 = -0.60 mJ/m^2, J2 = -0.10 mJ/m^2 -> H_J = -(J1 - 2*J2)/(mu0*Ms*t).
    const double t = 2.0e-9;
    const double gap = 1.0e-9;
    const double ms = 8.0e5;
    const double h_a = 1.0e5;
    const double j_eb_pin = h_a * kMu0 * ms * t;
    const double j1 = -0.60e-3;
    const double j2 = -0.10e-3;
    const double h_j = -(j1 - 2.0 * j2) / (kMu0 * ms * t);

    // Closed-form AP SAF optical & acoustic frequencies:
    const double omega_op_exact = kGamma0 * std::sqrt(h_a * (h_a + ms + 2.0 * h_j));
    const double omega_ac_exact = kGamma0 * std::sqrt((h_a + ms) * (h_a + 2.0 * h_j));
    const double f_op_exact = omega_op_exact / (2.0 * kPi);
    const double f_ac_exact = omega_ac_exact / (2.0 * kPi);

    PeriodicMtjStackFixture fix;
    fix.build(
        {
            LayerSpec{0.0, t, ms, 22.0e-12, {1.0, 0.0, 0.0}, {0.0, 0.0, 0.0}},
            LayerSpec{t + gap, 2.0 * t + gap, ms, 16.0e-12, {-1.0, 0.0, 0.0}, {0.0, 0.0, 0.0}},
        },
        1.0e-8, 0.0, ms, 19.0e-12);

    MtjExtBuilder b;
    const auto &s1 = fix.layer_slices[0];
    const auto &s2 = fix.layer_slices[1];
    b.add_rkky(s1.top_tri0, s2.bot_tri0, fix.tri_area(), j1, j2);
    b.add_rkky(s1.top_tri1, s2.bot_tri1, fix.tri_area(), j1, j2);
    b.add_eb(s1.bot_tri0, fix.tri_area(), j_eb_pin, 0.0, {1.0, 0.0, 0.0});
    b.add_eb(s1.bot_tri1, fix.tri_area(), j_eb_pin, 0.0, {1.0, 0.0, 0.0});
    b.add_eb(s2.top_tri0, fix.tri_area(), j_eb_pin, 0.0, {-1.0, 0.0, 0.0});
    b.add_eb(s2.top_tri1, fix.tri_area(), j_eb_pin, 0.0, {-1.0, 0.0, 0.0});

    const auto ext = b.build(
        fix,
        FULLMAG_FEM_MODAL_LINEARIZATION_TERM_INTERLAYER_EXCHANGE |
            FULLMAG_FEM_MODAL_LINEARIZATION_TERM_EXCHANGE_BIAS,
        FULLMAG_FEM_MODAL_MTJ_FLAG_LUMPED_MASS,
        /*provide_volume_only_h_eff0=*/true);

    const double saf_f_min = 0.5 * std::min(f_op_exact, f_ac_exact);
    const double saf_f_max = 1.3 * std::max(f_op_exact, f_ac_exact);
    verify_cpu_and_gpu(
        fix, ext, "frequency_window", 0.5 * (saf_f_min + saf_f_max),
        saf_f_min, saf_f_max,
        2u, 0, false,
        [&](const char *lane, const std::vector<SolvedMode> &modes) {
            const double f_lo = std::min(f_op_exact, f_ac_exact);
            const double f_hi = std::max(f_op_exact, f_ac_exact);
            check_rel(modes[0].freq_hz, f_lo, 5.0e-3, 1.0e5, "AP SAF lower mode (<0.5%)");
            check_rel(modes[1].freq_hz, f_hi, 5.0e-3, 1.0e5, "AP SAF upper mode (<0.5%)");
            std::printf(
                "[PASS] %s AP SAF (J1,J2): FEM=(%.4f, %.4f) GHz vs exact=(%.4f, %.4f) GHz\n",
                lane, modes[0].freq_hz * 1e-9, modes[1].freq_hz * 1e-9,
                f_lo * 1e-9, f_hi * 1e-9);
        });

    // Asymmetric DG0 (Ms1 != Ms2, A1 != A2, t1 != t2) parallel-x under large external bias H0:
    // Analytical 2-macrospin P-state frequencies:
    //   w_a = g0*H0 + g0*J_eff/(mu0*Ms1*t1), w_b = g0*H0 + g0*J_eff/(mu0*Ms2*t2)
    //   m_ab_1 = -g0*J_eff/(mu0*Ms1*t1), m_ab_2 = -g0*J_eff/(mu0*Ms2*t2)
    // Exact uniform+gap P-SAF optical frequency for equal/unequal Ms:
    //   Trace/det of 4x4 gives optical splitting:
    //   In P state along +x: omega_ac = g0 * sqrt(H0*(H0 + Ms_avg?)) when J1=0;
    //   For J_eff > 0 FM coupling, omega_op satisfies:
    //   (w^2 - w0_1^2)(w^2 - w0_2^2) - cross terms -> simple 2x2 matrix for m_y, m_z!
    const double t1 = 2.0e-9;
    const double t2 = 3.0e-9;
    const double ms1 = 1.15e6;
    const double ms2 = 6.00e5;
    const double h0 = 1.8e5;
    const double j1_fm = +0.50e-3;
    const double j2_fm = +0.05e-3;
    const double j_eff_fm = j1_fm + 2.0 * j2_fm;
    const double hj1 = j_eff_fm / (kMu0 * ms1 * t1);
    const double hj2 = j_eff_fm / (kMu0 * ms2 * t2);
    // Exact P-state analytical roots via quadratic in omega^2:
    // M_z_diag = (H0 + hj1 + ms1, H0 + hj2 + ms2), off = (-hj1, -hj2)
    // M_y_diag = (H0 + hj1, H0 + hj2), off = (-hj1, -hj2)
    // Product Q = g0^2 * M_y * M_z has 2x2 eigenvalues omega^2!
    const double ky11 = h0 + hj1, ky12 = -hj1, ky21 = -hj2, ky22 = h0 + hj2;
    const double kz11 = h0 + hj1 + ms1, kz12 = -hj1, kz21 = -hj2, kz22 = h0 + hj2 + ms2;
    const double q11 = (ky11 * kz11 + ky12 * kz21) * kGamma0 * kGamma0;
    const double q12 = (ky11 * kz12 + ky12 * kz22) * kGamma0 * kGamma0;
    const double q21 = (ky21 * kz11 + ky22 * kz21) * kGamma0 * kGamma0;
    const double q22 = (ky21 * kz12 + ky22 * kz22) * kGamma0 * kGamma0;
    const double tr = q11 + q22;
    const double disc = std::sqrt((q11 - q22) * (q11 - q22) + 4.0 * q12 * q21);
    const double f_dg0_lo = std::sqrt(0.5 * (tr - disc)) / (2.0 * kPi);
    const double f_dg0_hi = std::sqrt(0.5 * (tr + disc)) / (2.0 * kPi);

    // Use 10x stiffer exchange (still distinct A1 != A2, Ms1 != Ms2, t1 != t2) so
    // finite-thickness Rado-Weertman surface pinning bends < 0.15% relative to the 0D 2-macrospin limit.
    PeriodicMtjStackFixture fix_dg0;
    fix_dg0.build(
        {
            LayerSpec{0.0, t1, ms1, 220.0e-12, {1.0, 0.0, 0.0}, {h0, 0.0, 0.0}},
            LayerSpec{t1 + gap, t1 + gap + t2, ms2, 130.0e-12, {1.0, 0.0, 0.0}, {h0, 0.0, 0.0}},
        },
        1.0e-8, 0.0, ms1, 170.0e-12);
    MtjExtBuilder b_dg0;
    const auto &d1 = fix_dg0.layer_slices[0];
    const auto &d2 = fix_dg0.layer_slices[1];
    b_dg0.add_rkky(d1.top_tri0, d2.bot_tri0, fix_dg0.tri_area(), j1_fm, j2_fm);
    b_dg0.add_rkky(d1.top_tri1, d2.bot_tri1, fix_dg0.tri_area(), j1_fm, j2_fm);
    const auto ext_dg0 = b_dg0.build(
        fix_dg0,
        FULLMAG_FEM_MODAL_LINEARIZATION_TERM_INTERLAYER_EXCHANGE,
        FULLMAG_FEM_MODAL_MTJ_FLAG_LUMPED_MASS,
        /*provide_volume_only_h_eff0=*/true);
    const double dg0_f_min = 0.5 * f_dg0_lo;
    const double dg0_f_max = 1.3 * f_dg0_hi;
    verify_cpu_and_gpu(
        fix_dg0, ext_dg0, "frequency_window", 0.5 * (dg0_f_min + dg0_f_max),
        dg0_f_min, dg0_f_max, 2u, 0, false,
        [&](const char *lane, const std::vector<SolvedMode> &modes) {
            check_rel(modes[0].freq_hz, f_dg0_lo, 5.0e-3, 1.0e5, "DG0 unequal Ms P-SAF lower mode (<0.5%)");
            check_rel(modes[1].freq_hz, f_dg0_hi, 5.0e-3, 1.0e5, "DG0 unequal Ms P-SAF upper mode (<0.5%)");
            std::printf(
                "[PASS] %s DG0 (Ms1!=Ms2, A1!=A2): FEM=(%.4f, %.4f) GHz vs exact=(%.4f, %.4f) GHz\n",
                lane, modes[0].freq_hz * 1e-9, modes[1].freq_hz * 1e-9,
                f_dg0_lo * 1e-9, f_dg0_hi * 1e-9);
        });
}

void test_exchange_bias_analytical()
{
    const double t = 2.0e-9;
    const double ms = 8.0e5;
    const double h0 = 8.0e4;
    const double j_eb = 0.25e-3;
    const double k_rot = 0.08e-3;
    const double h_eb = (j_eb + 2.0 * k_rot) / (kMu0 * ms * t);

    const double f0_exact = (kGamma0 / (2.0 * kPi)) * std::sqrt(h0 * (h0 + ms));
    const double feb_exact = (kGamma0 / (2.0 * kPi)) * std::sqrt((h0 + h_eb) * (h0 + h_eb + ms));
    const double df_exact = feb_exact - f0_exact;

    // Deliberately set h_eff0_override != h_vol0 to prove volume_only_h_eff0_xyz prevents double counting!
    PeriodicMtjStackFixture fix_base;
    fix_base.build(
        {LayerSpec{0.0, t, ms, 130.0e-12, {1.0, 0.0, 0.0}, {h0, 0.0, 0.0}}},
        1.0e-8, 0.0, ms, 130.0e-12);
    MtjExtBuilder b_base;
    const auto ext_base = b_base.build(fix_base, 0u, FULLMAG_FEM_MODAL_MTJ_FLAG_NONE, false);

    PeriodicMtjStackFixture fix_eb;
    fix_eb.build(
        {LayerSpec{0.0, t, ms, 130.0e-12, {1.0, 0.0, 0.0}, {h0, 0.0, 0.0}, {h0 + 10.0 * h_eb, 0.0, 0.0}, true}},
        1.0e-8, 0.0, ms, 130.0e-12);
    MtjExtBuilder b_eb;
    const auto &s = fix_eb.layer_slices[0];
    b_eb.add_eb(s.bot_tri0, fix_eb.tri_area(), j_eb, k_rot, {1.0, 0.0, 0.0});
    b_eb.add_eb(s.bot_tri1, fix_eb.tri_area(), j_eb, k_rot, {1.0, 0.0, 0.0});
    const auto ext_eb = b_eb.build(
        fix_eb,
        FULLMAG_FEM_MODAL_LINEARIZATION_TERM_EXCHANGE_BIAS,
        FULLMAG_FEM_MODAL_MTJ_FLAG_LUMPED_MASS,
        /*provide_volume_only_h_eff0=*/true);

    // Offset shift-invert search target strictly off the exact eigenvalue so (S - tau M) stays nonsingular.
    if (cpu_slepc_compiled()) {
        const auto m0 = run_solve_target(fix_base, ext_base, FULLMAG_FEM_MODAL_MTJ_EXECUTION_CPU,
                                         "nearest_frequency", 0.95 * f0_exact, 0.0, 0.0, 1u, 0, false);
        const auto m1 = run_solve_target(fix_eb, ext_eb, FULLMAG_FEM_MODAL_MTJ_EXECUTION_CPU,
                                         "nearest_frequency", 0.95 * feb_exact, 0.0, 0.0, 1u, 0, false);
        check_rel(m0[0].freq_hz, f0_exact, 5.0e-3, 1.0e5, "CPU EB baseline f0 (<0.5%)");
        check_rel(m1[0].freq_hz, feb_exact, 5.0e-3, 1.0e5, "CPU EB biased f(J_eb,K_rot) (<0.5%)");
        check_rel(m1[0].freq_hz - m0[0].freq_hz, df_exact, 5.0e-3, 1.0e5,
                  "CPU EB Delta_f(J_eb,K_rot) without double counting (<0.5%)");
        std::printf("[PASS] CPU EB (J_eb,K_rot): Delta_f=%.4f GHz vs exact=%.4f GHz\n",
                    (m1[0].freq_hz - m0[0].freq_hz) * 1e-9, df_exact * 1e-9);
    }
    if (gpu_modal_compiled() && has_usable_cuda_device()) {
        const auto g0 = run_solve_target(fix_base, ext_base, FULLMAG_FEM_MODAL_MTJ_EXECUTION_GPU,
                                         "nearest_frequency", 0.95 * f0_exact, 0.0, 0.0, 1u, 0, false);
        const auto g1 = run_solve_target(fix_eb, ext_eb, FULLMAG_FEM_MODAL_MTJ_EXECUTION_GPU,
                                         "nearest_frequency", 0.95 * feb_exact, 0.0, 0.0, 1u, 0, false);
        check_rel(g1[0].freq_hz - g0[0].freq_hz, df_exact, 5.0e-3, 1.0e5,
                  "GPU EB Delta_f(J_eb,K_rot) (<0.5%)");
        std::printf("[PASS] GPU EB (J_eb,K_rot): Delta_f=%.4f GHz vs exact=%.4f GHz\n",
                    (g1[0].freq_hz - g0[0].freq_hz) * 1e-9, df_exact * 1e-9);
    } else if (require_cuda_tests_env()) {
        fail("FULLMAG_REQUIRE_CUDA_TESTS=1 requires CUDA GPU execution in EB test");
    }
}

void test_ipma_vcma_analytical()
{
    const double t_fl = 2.0e-9;
    const double ms = 8.0e5;
    const double h0 = 2.0e5;
    const double ks0 = 0.20e-3;
    const double xi = 50.0e-15;
    const double t_b = 1.0e-9;

    auto kittel_v = [&](double delta_phi_v) {
        const double ks_eff = ks0 + xi * delta_phi_v / t_b;
        const double h_k_perp = 2.0 * ks_eff / (kMu0 * ms * t_fl);
        return (kGamma0 / (2.0 * kPi)) * std::sqrt(h0 * (h0 + ms - h_k_perp));
    };
    const double f_v0 = kittel_v(0.0);
    const double f_vp1 = kittel_v(1.0);
    const double df_vcma_exact = f_vp1 - f_v0;

    auto run_vcma_voltage = [&](int32_t exec_target, double delta_phi_v) {
        PeriodicMtjStackFixture fix;
        fix.build(
            {LayerSpec{0.0, t_fl, ms, 130.0e-12, {1.0, 0.0, 0.0}, {h0, 0.0, 0.0}}},
            1.0e-8, 0.0, ms, 130.0e-12);
        MtjExtBuilder b;
        const auto &s = fix.layer_slices[0];
        b.add_ipma(s.top_tri0, fix.tri_area(), ks0, xi, delta_phi_v, t_b, {0.0, 0.0, 1.0});
        b.add_ipma(s.top_tri1, fix.tri_area(), ks0, xi, delta_phi_v, t_b, {0.0, 0.0, 1.0});
        const auto ext = b.build(
            fix,
            FULLMAG_FEM_MODAL_LINEARIZATION_TERM_INTERFACIAL_ANISOTROPY,
            FULLMAG_FEM_MODAL_MTJ_FLAG_LUMPED_MASS,
            /*provide_volume_only_h_eff0=*/true);
        // Keep shift-invert search target strictly off the exact eigenvalue.
        const double target = 0.95 * kittel_v(delta_phi_v);
        return run_solve_target(fix, ext, exec_target, "nearest_frequency", target, 0.0, 0.0, 1u, 0, false)[0].freq_hz;
    };

    if (cpu_slepc_compiled()) {
        const double fem_0 = run_vcma_voltage(FULLMAG_FEM_MODAL_MTJ_EXECUTION_CPU, 0.0);
        const double fem_p1 = run_vcma_voltage(FULLMAG_FEM_MODAL_MTJ_EXECUTION_CPU, 1.0);
        check_rel(fem_0, f_v0, 5.0e-3, 1.0e5, "CPU iPMA V=0 frequency (<0.5%)");
        check_rel(fem_p1, f_vp1, 5.0e-3, 1.0e5, "CPU iPMA+VCMA V=+1V frequency (<0.5%)");
        check_rel(fem_p1 - fem_0, df_vcma_exact, 5.0e-3, 1.0e5, "CPU VCMA Delta_f(V) (<0.5%)");
        std::printf("[PASS] CPU VCMA: Delta_f(1V)=%.4f GHz vs exact=%.4f GHz\n",
                    (fem_p1 - fem_0) * 1e-9, df_vcma_exact * 1e-9);
    }
    if (gpu_modal_compiled() && has_usable_cuda_device()) {
        const double gpu_0 = run_vcma_voltage(FULLMAG_FEM_MODAL_MTJ_EXECUTION_GPU, 0.0);
        const double gpu_p1 = run_vcma_voltage(FULLMAG_FEM_MODAL_MTJ_EXECUTION_GPU, 1.0);
        check_rel(gpu_p1 - gpu_0, df_vcma_exact, 5.0e-3, 1.0e5, "GPU VCMA Delta_f(V) (<0.5%)");
        std::printf("[PASS] GPU VCMA: Delta_f(1V)=%.4f GHz vs exact=%.4f GHz\n",
                    (gpu_p1 - gpu_0) * 1e-9, df_vcma_exact * 1e-9);
    } else if (require_cuda_tests_env()) {
        fail("FULLMAG_REQUIRE_CUDA_TESTS=1 requires CUDA GPU execution in VCMA test");
    }
}

void test_dl_stt_linewidth_and_threshold_analytical()
{
    const double t_fl = 2.0e-9;
    const double ms = 8.0e5;
    const double h0 = 8.0e4;
    const double alpha = 0.015;
    const double f0_approx = (kGamma0 / (2.0 * kPi)) * std::sqrt(h0 * (h0 + ms));

    // Critical DL torque (c0 = +1 along +x): Gamma(tau_dl_c) == 0.
    const double tau_dl_c = 0.5 * alpha * kMu0 * ms * t_fl * (2.0 * h0 + ms);
    const double gamma_0_exact =
        alpha * kGamma0 * (2.0 * h0 + ms) / (2.0 * (1.0 + alpha * alpha));

    auto exact_gamma = [&](double tau_dl) {
        return (alpha * kGamma0 * (2.0 * h0 + ms) -
                2.0 * kGamma0 * tau_dl / (kMu0 * ms * t_fl)) /
            (2.0 * (1.0 + alpha * alpha));
    };

    auto solve_stt = [&](int32_t exec_target, double tau_dl) {
        PeriodicMtjStackFixture fix;
        fix.build(
            {LayerSpec{0.0, t_fl, ms, 130.0e-12, {1.0, 0.0, 0.0}, {h0, 0.0, 0.0}}},
            1.0e-8, alpha, ms, 130.0e-12);
        MtjExtBuilder b;
        const auto &s = fix.layer_slices[0];
        if (tau_dl != 0.0) {
            b.add_stt(s.top_tri0, {0u, 0u, 0u}, 1u, 0u, fix.tri_area(), 0.0, tau_dl, 0.0, 0.0, {1.0, 0.0, 0.0});
            b.add_stt(s.top_tri1, {0u, 0u, 0u}, 1u, 0u, fix.tri_area(), 0.0, tau_dl, 0.0, 0.0, {1.0, 0.0, 0.0});
        }
        const std::uint32_t term_mask = tau_dl != 0.0
            ? FULLMAG_FEM_MODAL_LINEARIZATION_TERM_LINEARIZED_STT
            : 0u;
        std::uint32_t flags =
            FULLMAG_FEM_MODAL_MTJ_FLAG_INCLUDE_GILBERT_DAMPING |
            FULLMAG_FEM_MODAL_MTJ_FLAG_NON_HERMITIAN |
            FULLMAG_FEM_MODAL_MTJ_FLAG_REQUIRE_CUDSS_GENERAL |
            FULLMAG_FEM_MODAL_MTJ_FLAG_LUMPED_MASS;
        if (tau_dl != 0.0) {
            flags |= FULLMAG_FEM_MODAL_MTJ_FLAG_INCLUDE_DL_STT;
        }
        const auto ext = b.build(fix, term_mask, flags, /*provide_volume_only_h_eff0=*/true);
        // Keep shift-invert search target strictly off the exact eigenvalue (including critical Gamma == 0).
        return run_solve_target(
            fix, ext, exec_target, "nearest_frequency", 0.95 * f0_approx, 0.0, 0.0, 1u, 1, true)[0];
    };

    auto run_sweep_lane = [&](const char *lane, int32_t exec_target) {
        const auto m_zero = solve_stt(exec_target, 0.0);
        check_rel(m_zero.decay_rate_per_s, gamma_0_exact, 5.0e-3, 1.0e4,
                  "Gilbert baseline Gamma(0) (<0.5%)");

        const auto m_neg = solve_stt(exec_target, -0.5 * tau_dl_c);
        const auto m_pos = solve_stt(exec_target, +0.5 * tau_dl_c);
        const auto m_crit = solve_stt(exec_target, +1.0 * tau_dl_c);
        const auto m_over = solve_stt(exec_target, +1.5 * tau_dl_c);

        check_rel(m_neg.decay_rate_per_s - m_zero.decay_rate_per_s,
                  exact_gamma(-0.5 * tau_dl_c) - gamma_0_exact,
                  1.0e-2, 1.0e4, "DL-STT Delta_Gamma(-0.5 I_c) (<1%)");
        check_rel(m_pos.decay_rate_per_s - m_zero.decay_rate_per_s,
                  exact_gamma(+0.5 * tau_dl_c) - gamma_0_exact,
                  1.0e-2, 1.0e4, "DL-STT Delta_Gamma(+0.5 I_c) (<1%)");
        check(m_pos.decay_rate_per_s > 0.0 && m_over.decay_rate_per_s < 0.0,
              "DL-STT decay rate must cross zero between 0.5*I_c and 1.5*I_c");
        check(std::abs(m_crit.decay_rate_per_s) <= 0.01 * gamma_0_exact,
              "DL-STT decay rate at exact analytical I_c must vanish within 1% of Gamma(0)");

        // Interpolate I_c / I_c_exact from linear Gamma(I/Ic) across [0.5, 1.5]:
        const double ratio_ic =
            0.5 + m_pos.decay_rate_per_s / (m_pos.decay_rate_per_s - m_over.decay_rate_per_s);
        check_rel(ratio_ic, 1.0, 1.0e-2, 1.0e-4, "DL-STT threshold I_c (<1%)");
        std::printf(
            "[PASS] %s DL-STT: Gamma(0)=%.4e, I_c/I_c_exact=%.6f, Gamma(1.5*I_c)=%.4e s^-1\n",
            lane, m_zero.decay_rate_per_s, ratio_ic, m_over.decay_rate_per_s);
    };

    if (cpu_slepc_compiled()) {
        run_sweep_lane("CPU", FULLMAG_FEM_MODAL_MTJ_EXECUTION_CPU);
    }
    if (gpu_modal_compiled() && has_usable_cuda_device()) {
        run_sweep_lane("GPU", FULLMAG_FEM_MODAL_MTJ_EXECUTION_GPU);
    } else if (require_cuda_tests_env()) {
        fail("FULLMAG_REQUIRE_CUDA_TESTS=1 requires CUDA GPU + CUDSS_MTYPE_GENERAL in DL-STT test");
    }
}

void test_lumped_eb_hessian_gyro_skew_and_nonuniform_stt()
{
    // Non-periodic single-triangle prism6 mesh (2 magnetic slabs with distinct DG0 Ms + 1 airbox slab)
    // testing:
    //   1. Exact lumped EB Hessian eigenvalue J_EB * S / 3 on q = (1, -1, 0) (vs J_EB * S / 12 consistent)
    //   2. Strictly block-diagonal skew-symmetric B_qq (B^T = -B) at alpha = 0 with DG0 nodal weights
    //   3. Non-uniform fl_equilibrium_m0_xyz and one-sided dual-layer FL-STT validation guards
    const double side = 1.0e-8;
    const double area_s = 0.5 * side * side;
    const double h_mag = 2.0e-9;
    const double ms0 = 6.0e5;
    const double ms1 = 1.0e6;
    const double j_eb = 2.5e-3;
    const std::uint32_t n_nodes = 12u;
    const std::uint32_t n_mag = 9u;
    const double z_levels[4] = {0.0, h_mag, 2.0 * h_mag, 2.0 * h_mag + 1.0e-8};

    std::vector<double> nodes_xyz;
    nodes_xyz.reserve(3u * n_nodes);
    for (int s = 0; s < 4; ++s) {
        const double pts[3][2] = {{0.0, 0.0}, {side, 0.0}, {0.0, side}};
        for (int k = 0; k < 3; ++k) {
            nodes_xyz.push_back(pts[k][0]);
            nodes_xyz.push_back(pts[k][1]);
            nodes_xyz.push_back(z_levels[s]);
        }
    }

    std::vector<std::uint32_t> cell_types = {
        FULLMAG_FEM_CELL_PRISM6,
        FULLMAG_FEM_CELL_PRISM6,
        FULLMAG_FEM_CELL_PRISM6,
    };
    std::vector<std::uint32_t> cell_offsets = {0u, 6u, 12u, 18u};
    std::vector<std::uint32_t> cell_nodes = {
        0u, 1u, 2u, 3u, 4u, 5u,
        3u, 4u, 5u, 6u, 7u, 8u,
        6u, 7u, 8u, 9u, 10u, 11u,
    };
    std::vector<std::uint64_t> cell_globals = {0u, 1u, 2u};
    std::vector<std::uint32_t> cell_markers = {1u, 1u, 0u};
    std::vector<double> dg0_ms = {ms0, ms1, 0.0};
    std::vector<double> dg0_a_ex = {0.0, 0.0, 0.0};

    std::vector<std::uint32_t> facet_types;
    std::vector<std::uint32_t> facet_roles;
    std::vector<std::uint32_t> facet_offsets;
    std::vector<std::uint32_t> facet_nodes;
    std::vector<std::uint64_t> facet_globals;
    std::vector<std::uint32_t> facet_markers;

    auto push_tri_cap = [&](std::uint32_t a, std::uint32_t b, std::uint32_t c) {
        facet_offsets.push_back(static_cast<std::uint32_t>(facet_nodes.size()));
        facet_types.push_back(FULLMAG_FEM_FACET_TRI3);
        facet_roles.push_back(FULLMAG_FEM_FACET_ROLE_EXTERIOR);
        facet_nodes.push_back(a);
        facet_nodes.push_back(b);
        facet_nodes.push_back(c);
        facet_globals.push_back(static_cast<std::uint64_t>(facet_types.size() - 1u));
        facet_markers.push_back(10u);
    };
    push_tri_cap(0u, 2u, 1u);
    push_tri_cap(9u, 10u, 11u);
    const std::uint32_t wall_edges[3][2] = {{0u, 1u}, {1u, 2u}, {2u, 0u}};
    for (int s = 0; s < 3; ++s) {
        const std::uint32_t b0 = static_cast<std::uint32_t>(3 * s);
        const std::uint32_t b1 = static_cast<std::uint32_t>(3 * (s + 1));
        for (int e = 0; e < 3; ++e) {
            facet_offsets.push_back(static_cast<std::uint32_t>(facet_nodes.size()));
            facet_types.push_back(FULLMAG_FEM_FACET_QUAD4);
            facet_roles.push_back(FULLMAG_FEM_FACET_ROLE_EXTERIOR);
            facet_nodes.push_back(b0 + wall_edges[e][0]);
            facet_nodes.push_back(b0 + wall_edges[e][1]);
            facet_nodes.push_back(b1 + wall_edges[e][1]);
            facet_nodes.push_back(b1 + wall_edges[e][0]);
            facet_globals.push_back(static_cast<std::uint64_t>(facet_types.size() - 1u));
            facet_markers.push_back(10u);
        }
    }
    facet_offsets.push_back(static_cast<std::uint32_t>(facet_nodes.size()));

    fullmag_fem_mesh_desc mesh_desc{
        FULLMAG_FEM_MESH_DESC_ABI_VERSION,
        sizeof(fullmag_fem_mesh_desc),
        nodes_xyz.data(), nodes_xyz.size(),
        cell_types.data(), cell_types.size(),
        cell_offsets.data(), cell_offsets.size(),
        cell_nodes.data(), cell_nodes.size(),
        cell_globals.data(), cell_globals.size(),
        cell_markers.data(), cell_markers.size(),
        facet_types.data(), facet_types.size(),
        facet_roles.data(), facet_roles.size(),
        facet_offsets.data(), facet_offsets.size(),
        facet_nodes.data(), facet_nodes.size(),
        facet_globals.data(), facet_globals.size(),
        facet_markers.data(), facet_markers.size(),
        nullptr, 0u,
        nullptr, 0u,
    };

    std::vector<double> m0_xyz(3u * n_nodes, 0.0);
    std::vector<double> zeros_3n(3u * n_nodes, 0.0);
    std::vector<double> zeros_n(n_nodes, 0.0);
    std::vector<double> frames_xyz(6u * n_nodes, 0.0);
    for (std::uint32_t i = 0u; i < n_nodes; ++i) {
        m0_xyz[3u * i + 0u] = 1.0;
        frames_xyz[6u * i + 1u] = 1.0; // e1 = +y
        frames_xyz[6u * i + 5u] = 1.0; // e2 = +z
    }

    std::vector<std::uint32_t> scalar_classes(n_nodes);
    std::vector<std::uint32_t> magnetic_classes(n_nodes, std::numeric_limits<std::uint32_t>::max());
    for (std::uint32_t i = 0u; i < n_nodes; ++i) {
        scalar_classes[i] = i;
        if (i < n_mag) {
            magnetic_classes[i] = i;
        }
    }
    std::vector<std::uint32_t> mag_region_ids(n_mag, 1u);
    std::vector<std::uint32_t> mag_axis_masks(n_mag, 0u);
    std::vector<std::uint32_t> scl_region_ids(n_nodes, 2u);
    std::vector<std::uint32_t> scl_axis_masks(n_nodes, 0u);
    std::vector<FullmagFemModalCertificateV6RegionRole> mag_roles = {{1u, 1u}};
    std::vector<FullmagFemModalCertificateV6RegionRole> scl_roles = {{2u, 2u}};

    static constexpr const char *kMagTopo =
        "sha256:cccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccc";
    static constexpr const char *kAirTopo =
        "sha256:dddddddddddddddddddddddddddddddddddddddddddddddddddddddddddddddd";
    static constexpr const char *kGenId = "mesh-generation:lumped-eb-check-v1";
    static constexpr const char *kDummySha =
        "sha256:1111111111111111111111111111111111111111111111111111111111111111";
    static constexpr const char *kAccSha =
        "sha256:2222222222222222222222222222222222222222222222222222222222222222";

    auto make_view = [&](std::uint32_t vk, std::uint32_t pr, const char *pid, const char *tfp,
                         std::uint64_t cnt, const std::uint32_t *rids, const std::uint32_t *amasks,
                         const FullmagFemModalCertificateV6RegionRole *roles) {
        FullmagFemModalCertificateV6View v{};
        v.view_kind = vk;
        v.part_role = pr;
        v.part_identity = pid;
        v.topology_fingerprint = tfp;
        v.node_count = cnt;
        v.region_ids = rids;
        v.boundary_axis_masks = amasks;
        v.region_roles = roles;
        v.region_role_count = 1u;
        v.require_complete_closure = 1u;
        return v;
    };

    FullmagFemModalCertificateV6BindingRequest cert{};
    cert.schema_version = "periodic_mesh_certificate.v6";
    cert.mesh_magnetic = make_view(1u, 1u, "magnetic:eb", kMagTopo, n_mag, mag_region_ids.data(), mag_axis_masks.data(), mag_roles.data());
    cert.payload_magnetic = make_view(2u, 1u, "magnetic:eb", kMagTopo, n_mag, mag_region_ids.data(), mag_axis_masks.data(), mag_roles.data());
    cert.mesh_scalar = make_view(1u, 2u, "airbox:eb", kAirTopo, n_nodes, scl_region_ids.data(), scl_axis_masks.data(), scl_roles.data());
    cert.payload_scalar = make_view(2u, 2u, "airbox:eb", kAirTopo, n_nodes, scl_region_ids.data(), scl_axis_masks.data(), scl_roles.data());

    auto to_cpp_view = [&](const FullmagFemModalCertificateV6View &src) {
        fd::MeshSymmetryCertificateV6View out{};
        out.schema_version = cert.schema_version;
        out.view_kind = static_cast<fd::MeshSymmetryCertificateV6ViewKind>(src.view_kind);
        out.part_role = static_cast<fd::MeshSymmetryCertificatePartRole>(src.part_role);
        out.part_identity = src.part_identity;
        out.topology_fingerprint = src.topology_fingerprint;
        out.node_count = src.node_count;
        out.region_ids = src.region_ids;
        out.boundary_axis_masks = src.boundary_axis_masks;
        out.region_roles = reinterpret_cast<const fd::MeshSymmetryCertificateRegionRole *>(src.region_roles);
        out.region_role_count = src.region_role_count;
        out.require_complete_closure = true;
        out.expected_class_ids = src.expected_class_ids;
        out.expected_class_id_count = src.expected_class_id_count;
        out.expected_class_digests =
            reinterpret_cast<const fd::MeshSymmetryCertificateV6ClassDigest *>(src.expected_class_digests);
        out.expected_class_digest_count = src.expected_class_digest_count;
        return out;
    };

    fd::MeshSymmetryCertificateV6BindingRequest boot{};
    boot.schema_version = cert.schema_version;
    boot.mesh_generation_identity = kGenId;
    boot.mesh_magnetic = to_cpp_view(cert.mesh_magnetic);
    boot.payload_magnetic = to_cpp_view(cert.payload_magnetic);
    boot.mesh_scalar = to_cpp_view(cert.mesh_scalar);
    boot.payload_scalar = to_cpp_view(cert.payload_scalar);
    boot.payload_binding_digest = "sha256:0000000000000000000000000000000000000000000000000000000000000000";
    fd::MeshSymmetryCertificateV6Binding boot_res{};
    (void)fd::verify_mesh_symmetry_certificate_v6(boot, boot_res);

    std::vector<std::uint64_t> mag_eids = boot_res.magnetic_canonical_class_ids;
    std::vector<std::uint64_t> scl_eids = boot_res.scalar_canonical_class_ids;
    std::vector<std::string> mag_dstrs = boot_res.magnetic_class_digests;
    std::vector<std::string> scl_dstrs = boot_res.scalar_class_digests;
    std::vector<FullmagFemModalCertificateV6ClassDigest> mag_digs, scl_digs;
    for (std::size_t i = 0; i < mag_dstrs.size(); ++i) {
        mag_digs.push_back({mag_eids[i], 1u, mag_dstrs[i].c_str()});
    }
    for (std::size_t i = 0; i < scl_dstrs.size(); ++i) {
        scl_digs.push_back({scl_eids[i], 1u, scl_dstrs[i].c_str()});
    }
    cert.payload_magnetic.expected_class_ids = mag_eids.data();
    cert.payload_magnetic.expected_class_id_count = mag_eids.size();
    cert.payload_magnetic.expected_class_digests = mag_digs.data();
    cert.payload_magnetic.expected_class_digest_count = mag_digs.size();
    cert.payload_scalar.expected_class_ids = scl_eids.data();
    cert.payload_scalar.expected_class_id_count = scl_eids.size();
    cert.payload_scalar.expected_class_digests = scl_digs.data();
    cert.payload_scalar.expected_class_digest_count = scl_digs.size();

    boot.payload_magnetic = to_cpp_view(cert.payload_magnetic);
    boot.payload_scalar = to_cpp_view(cert.payload_scalar);
    fd::MeshSymmetryCertificateV6Binding preimage{};
    (void)fd::verify_mesh_symmetry_certificate_v6(boot, preimage);
    boot.payload_binding_digest = preimage.canonical_preimage_sha256;
    fd::MeshSymmetryCertificateV6Binding accepted{};
    check(fd::verify_mesh_symmetry_certificate_v6(boot, accepted) == fd::FrequencyDomainStatus::ok &&
              accepted.accepted,
          accepted.rejection_reason);

    FullmagFemModalLinearizationDescriptor lin{};
    lin.abi_version = FULLMAG_FEM_MODAL_LINEARIZATION_DESCRIPTOR_V1_ABI_VERSION;
    lin.struct_size = sizeof(lin);
    lin.schema_version = FULLMAG_FEM_MODAL_LINEARIZATION_DESCRIPTOR_SCHEMA;
    lin.node_count = n_nodes;
    lin.tangent_dof_count = 2u * n_nodes;
    lin.coordinate_unit = "m";
    lin.magnetisation_unit = "A/m";
    lin.time_unit = "s";
    lin.frequency_unit = "Hz";
    lin.angular_frequency_unit = "rad/s";
    lin.linearization_state_digest = kDummySha;
    lin.equilibrium_digest = kDummySha;
    lin.operator_input_digest = kDummySha;
    lin.term_presence_mask = FULLMAG_FEM_MODAL_LINEARIZATION_TERM_EXCHANGE_BIAS;
    lin.tangent_frame_xyz = frames_xyz.data();
    lin.tangent_frame_xyz_count = frames_xyz.size();
    lin.equilibrium_m0_xyz = m0_xyz.data();
    lin.equilibrium_m0_xyz_count = m0_xyz.size();
    lin.effective_field_h_eff0_xyz = zeros_3n.data();
    lin.effective_field_h_eff0_xyz_count = zeros_3n.size();
    lin.external_field_h_ext0_xyz = zeros_3n.data();
    lin.external_field_h_ext0_xyz_count = zeros_3n.size();
    lin.alpha_per_node = zeros_n.data();
    lin.alpha_per_node_count = zeros_n.size();
    lin.uniform_saturation_magnetisation_a_per_m = ms0;

    FullmagFemModalSharedDomainPayload payload{};
    payload.abi_version = FULLMAG_FEM_FREQUENCY_DOMAIN_ABI_VERSION;
    payload.struct_size = sizeof(payload);
    payload.mesh = &mesh_desc;
    payload.equilibrium_m0_xyz = m0_xyz.data();
    payload.equilibrium_m0_xyz_count = m0_xyz.size();
    payload.uniform_saturation_magnetisation_a_per_m = ms0;
    payload.gamma0_m_per_a_s = kGamma0;
    payload.scalar_reduced_node = scalar_classes.data();
    payload.scalar_reduced_node_count = n_nodes;
    payload.magnetic_reduced_node = magnetic_classes.data();
    payload.magnetic_reduced_node_count = n_mag;
    payload.boundary_kind = "robin";
    payload.robin_beta = 1.0;
    payload.boundary_marker = 10u;
    payload.equilibrium_digest = kDummySha;
    payload.mesh_certificate_digest = kDummySha;
    payload.mesh_certificate_schema = "periodic_mesh_certificate.v6";
    payload.linearization_state_digest = kDummySha;
    payload.linearization_m0_xyz = m0_xyz.data();
    payload.linearization_m0_xyz_count = m0_xyz.size();
    payload.linearization_h_eff0_xyz = zeros_3n.data();
    payload.linearization_h_eff0_xyz_count = zeros_3n.size();
    payload.linearization_h_demag0_xyz = zeros_3n.data();
    payload.linearization_h_demag0_xyz_count = zeros_3n.size();
    payload.linearization_phi0 = zeros_n.data();
    payload.linearization_phi0_count = zeros_n.size();
    payload.equilibrium_id = "equilibrium_artifact.v7:lumped-eb";
    payload.mesh_snapshot_id = kDummySha;
    payload.material_snapshot_id = kDummySha;
    payload.physics_snapshot_id = kDummySha;
    payload.boundary_snapshot_id = kDummySha;
    payload.producer_run_id = "test:lumped-eb";
    payload.equilibrium_content_sha256 = kDummySha;
    payload.demag_model = "poisson_robin";
    payload.m0_norm_tolerance = 1.0e-8;
    payload.boundary_gauge_digest = kDummySha;
    payload.bias_field_sample_id = "bias:0";
    payload.bias_field_sample_signature = kDummySha;
    payload.magnetic_part_identity = "magnetic:eb";
    payload.airbox_part_identity = "airbox:eb";
    payload.mesh_generation_identity = kGenId;
    payload.canonical_preimage = preimage.canonical_preimage.c_str();
    payload.canonical_preimage_len = preimage.canonical_preimage.size();
    payload.canonical_preimage_sha256 = preimage.canonical_preimage_sha256;
    payload.magnetic_class_digest_sha256 = preimage.magnetic_class_digest_sha256;
    payload.scalar_class_digest_sha256 = preimage.scalar_class_digest_sha256;
    payload.certificate_binding_status = FULLMAG_FEM_MODAL_CERTIFICATE_BINDING_ACCEPTED;
    payload.certificate_binding_reason = "none";
    payload.certificate_binding_v6 = &cert;
    payload.linearization_descriptor = &lin;
    payload.exchange_material_view = nullptr;
    payload.acceptance_criterion = "energy";
    payload.acceptance_metric_kind = "total_energy_plateau_range_j";
    payload.acceptance_unit = "J";
    payload.acceptance_metric_value = 1.0e-20;
    payload.acceptance_threshold = 1.0e-18;
    payload.acceptance_certificate_sha256 = kAccSha;

    std::string map_digest;
    char map_err[256]{};
    check(fd::compute_modal_shared_domain_map_binding_digest(
              payload, accepted, n_mag, map_digest, map_err) == fd::FrequencyDomainStatus::ok,
          map_err);
    payload.mesh_certificate_map_binding_digest = map_digest.c_str();

    FullmagFemModalDg0MaterialFieldV1 dg0{};
    dg0.prefix.abi_version = FULLMAG_MTJ_ABI_V1;
    dg0.prefix.struct_version = FULLMAG_MTJ_STRUCT_VERSION_V1;
    dg0.prefix.struct_size = sizeof(dg0);
    dg0.element_count = cell_types.size();
    dg0.ms_per_element_a_per_m = dg0_ms.data();
    dg0.a_ex_per_element_j_per_m = dg0_a_ex.data();

    FullmagFemModalExchangeBiasFacetV1 eb_facet{
        {0u, 1u, 2u},
        0u,
        area_s,
        j_eb,
        0.0,
        {1.0, 0.0, 0.0},
    };

    FullmagFemModalMtjExtensionV1 ext{};
    ext.prefix.abi_version = FULLMAG_MTJ_ABI_V1;
    ext.prefix.struct_version = FULLMAG_MTJ_STRUCT_VERSION_V1;
    ext.prefix.struct_size = sizeof(ext);
    ext.mtj_flags =
        FULLMAG_FEM_MODAL_MTJ_FLAG_H_EFF0_EXCLUDES_SURFACE |
        FULLMAG_FEM_MODAL_MTJ_FLAG_LUMPED_MASS;
    ext.schema_version = FULLMAG_FEM_MODAL_MTJ_EXTENSION_V1_SCHEMA;
    ext.mtj_extension_digest =
        "sha256:4444444444444444444444444444444444444444444444444444444444444444";
    ext.dg0_materials = &dg0;
    ext.exchange_bias_facets = &eb_facet;
    ext.exchange_bias_facet_count = 1u;

    fd::PoissonAirboxSharedDomainAssemblyResult asm_res{};
    check(fd::assemble_poisson_airbox_shared_domain_payload(
              payload, &asm_res, nullptr, 0u, nullptr, nullptr, true, &ext) ==
              fd::FrequencyDomainStatus::ok,
          asm_res.error_message);

    check(asm_res.q_dof_count == 2u * n_mag, "expected 2*n_mag DOFs");
    std::vector<double> q(asm_res.q_dof_count, 0.0);
    q[0] = 1.0;
    q[2] = -1.0;
    std::vector<double> aq(asm_res.q_dof_count, 0.0);
    for (std::uint64_t r = 0u; r < asm_res.a_qq.row_count; ++r) {
        for (std::uint32_t k = asm_res.a_qq.row_offsets[r]; k < asm_res.a_qq.row_offsets[r + 1u]; ++k) {
            aq[r] += asm_res.a_qq.values[k] * q[asm_res.a_qq.column_indices[k]];
        }
    }
    const double eb_expected_diag = j_eb * area_s / 3.0;
    check_rel(aq[0], +eb_expected_diag, 1.0e-12, 1.0e-30, "Lumped EB A_qq q[0] == J_EB*S/3");
    check_rel(aq[2], -eb_expected_diag, 1.0e-12, 1.0e-30, "Lumped EB A_qq q[2] == -J_EB*S/3");
    check(std::abs(aq[4]) <= 1.0e-14 * eb_expected_diag, "Lumped EB A_qq q[4] == 0");
    const double rayleigh_num = q[0] * aq[0] + q[2] * aq[2];
    check_rel(rayleigh_num, 2.0 * eb_expected_diag, 1.0e-12, 1.0e-30, "q^T A_qq q == 2*J_EB*S/3");

    // Verify B_qq at alpha = 0 is strictly block-diagonal, skew-symmetric (B^T = -B),
    // and uses exact lumped DG0 nodal weights W_i = sum_e M_{s,e} int_e N_i dV.
    const std::size_t q_dim = static_cast<std::size_t>(asm_res.q_dof_count);
    std::vector<double> b_dense(q_dim * q_dim, 0.0);
    double max_b = 0.0;
    for (std::uint64_t r = 0u; r < asm_res.b_qq.row_count; ++r) {
        for (std::uint32_t k = asm_res.b_qq.row_offsets[r]; k < asm_res.b_qq.row_offsets[r + 1u]; ++k) {
            const std::uint32_t c = asm_res.b_qq.column_indices[k];
            const double v = asm_res.b_qq.values[k];
            b_dense[static_cast<std::size_t>(r) * q_dim + c] += v;
            max_b = std::max(max_b, std::abs(v));
        }
    }
    for (std::size_t r = 0; r < q_dim; ++r) {
        for (std::size_t c = 0; c < q_dim; ++c) {
            const double val = b_dense[r * q_dim + c];
            if ((r / 2u) != (c / 2u)) {
                check(std::abs(val) <= 1.0e-14 * max_b, "lumped B_qq must have zero off-node blocks");
            }
            check(std::abs(val + b_dense[c * q_dim + r]) <= 1.0e-14 * max_b,
                  "alpha=0 lumped B_qq must satisfy B^T = -B");
        }
    }
    for (std::uint32_t node = 0u; node < n_mag; ++node) {
        const double w_node =
            (node < 3u ? ms0 : (node < 6u ? (ms0 + ms1) : ms1)) * (area_s * h_mag / 6.0);
        const double expected_b01 = kMu0 * w_node / kGamma0;
        const std::size_t r0 = 2u * node;
        check_rel(
            std::abs(b_dense[r0 * q_dim + (r0 + 1u)]),
            expected_b01,
            1.0e-12,
            1.0e-35,
            "DG0 nodal lumped gyrotropic weight mu0*W_i/gamma0");
    }

    // Verify non-uniform fl_equilibrium_m0_xyz + one-sided dual-layer FL-STT guards.
    MtjExtBuilder nonuniform_stt;
    nonuniform_stt.add_stt(
        {0u, 1u, 2u}, {3u, 4u, 5u},
        0u, 1u, area_s, 1.0e-5, 0.0, 0.0, 0.0,
        {1.0, 0.0, 0.0}, 0u, 1u, {0.0, 1.0, 0.0});
    nonuniform_stt.add_stt(
        {0u, 1u, 2u}, {3u, 4u, 5u},
        0u, 1u, area_s, 1.0e-5, 0.0, 0.0, 0.0,
        {1.0, 0.0, 0.0}, 0u, 1u, {0.0, 0.0, 1.0});
    PeriodicMtjStackFixture val_fix;
    val_fix.build({LayerSpec{0.0, 2.0e-9, 8.0e5, 13.0e-12, {1.0, 0.0, 0.0}, {8.0e4, 0.0, 0.0}}},
                  1.0e-8, 0.0, 8.0e5, 13.0e-12);
    const auto stt_ok = nonuniform_stt.build(
        val_fix,
        FULLMAG_FEM_MODAL_LINEARIZATION_TERM_LINEARIZED_STT,
        FULLMAG_FEM_MODAL_MTJ_FLAG_H_EFF0_EXCLUDES_SURFACE |
            FULLMAG_FEM_MODAL_MTJ_FLAG_INCLUDE_FL_STT |
            FULLMAG_FEM_MODAL_MTJ_FLAG_LUMPED_MASS,
        true);
    char err_msg[256]{};
    check(fullmag_fem_modal_mtj_extension_v1_validate(
              &stt_ok, val_fix.lin_desc.term_presence_mask,
              val_fix.nodes_xyz.size() / 3u, val_fix.cell_types.size(),
              err_msg, sizeof(err_msg)) == FULLMAG_FEM_OK,
          err_msg);

    MtjExtBuilder bad_zero_fl;
    bad_zero_fl.add_stt(
        {0u, 1u, 2u}, {3u, 4u, 5u},
        0u, 1u, area_s, 1.0e-5, 0.0, 0.0, 0.0,
        {1.0, 0.0, 0.0}, 0u, 1u, {0.0, 0.0, 0.0});
    const auto stt_bad_fl = bad_zero_fl.build(
        val_fix,
        FULLMAG_FEM_MODAL_LINEARIZATION_TERM_LINEARIZED_STT,
        FULLMAG_FEM_MODAL_MTJ_FLAG_H_EFF0_EXCLUDES_SURFACE |
            FULLMAG_FEM_MODAL_MTJ_FLAG_INCLUDE_FL_STT |
            FULLMAG_FEM_MODAL_MTJ_FLAG_LUMPED_MASS,
        true);
    check(fullmag_fem_modal_mtj_extension_v1_validate(
              &stt_bad_fl, val_fix.lin_desc.term_presence_mask,
              val_fix.nodes_xyz.size() / 3u, val_fix.cell_types.size(),
              err_msg, sizeof(err_msg)) != FULLMAG_FEM_OK,
          "must reject zero fl_equilibrium_m0_xyz when fl_active == 0");

    MtjExtBuilder asym_dual;
    asym_dual.add_stt(
        {0u, 1u, 2u}, {3u, 4u, 5u},
        1u, 1u, area_s, 1.0e-5, 0.0, 0.0, 0.0,
        {1.0, 0.0, 0.0}, 1u, 0u, {1.0, 0.0, 0.0});
    const auto stt_asym_no_nh = asym_dual.build(
        val_fix,
        FULLMAG_FEM_MODAL_LINEARIZATION_TERM_LINEARIZED_STT,
        FULLMAG_FEM_MODAL_MTJ_FLAG_H_EFF0_EXCLUDES_SURFACE |
            FULLMAG_FEM_MODAL_MTJ_FLAG_INCLUDE_FL_STT |
            FULLMAG_FEM_MODAL_MTJ_FLAG_LUMPED_MASS,
        true);
    check(fullmag_fem_modal_mtj_extension_v1_validate(
              &stt_asym_no_nh, val_fix.lin_desc.term_presence_mask,
              val_fix.nodes_xyz.size() / 3u, val_fix.cell_types.size(),
              err_msg, sizeof(err_msg)) != FULLMAG_FEM_OK,
          "must reject one-sided dual-layer FL-STT without NON_HERMITIAN flag");
    const auto stt_asym_ok = asym_dual.build(
        val_fix,
        FULLMAG_FEM_MODAL_LINEARIZATION_TERM_LINEARIZED_STT,
        FULLMAG_FEM_MODAL_MTJ_FLAG_H_EFF0_EXCLUDES_SURFACE |
            FULLMAG_FEM_MODAL_MTJ_FLAG_INCLUDE_FL_STT |
            FULLMAG_FEM_MODAL_MTJ_FLAG_NON_HERMITIAN |
            FULLMAG_FEM_MODAL_MTJ_FLAG_LUMPED_MASS,
        true);
    check(fullmag_fem_modal_mtj_extension_v1_validate(
              &stt_asym_ok, val_fix.lin_desc.term_presence_mask,
              val_fix.nodes_xyz.size() / 3u, val_fix.cell_types.size(),
              err_msg, sizeof(err_msg)) == FULLMAG_FEM_OK,
          err_msg);

    MtjExtBuilder no_recv;
    no_recv.add_stt(
        {0u, 1u, 2u}, {3u, 4u, 5u},
        1u, 1u, area_s, 1.0e-5, 0.0, 0.0, 0.0,
        {1.0, 0.0, 0.0}, 0u, 0u, {1.0, 0.0, 0.0});
    const auto stt_no_recv = no_recv.build(
        val_fix,
        FULLMAG_FEM_MODAL_LINEARIZATION_TERM_LINEARIZED_STT,
        FULLMAG_FEM_MODAL_MTJ_FLAG_H_EFF0_EXCLUDES_SURFACE |
            FULLMAG_FEM_MODAL_MTJ_FLAG_INCLUDE_FL_STT |
            FULLMAG_FEM_MODAL_MTJ_FLAG_LUMPED_MASS,
        true);
    check(fullmag_fem_modal_mtj_extension_v1_validate(
              &stt_no_recv, val_fix.lin_desc.term_presence_mask,
              val_fix.nodes_xyz.size() / 3u, val_fix.cell_types.size(),
              err_msg, sizeof(err_msg)) != FULLMAG_FEM_OK,
          "must reject nonzero STT torque with fl_receives_torque=0 and rl_receives_torque=0");

    std::printf("[PASS] Lumped EB Hessian (J_EB*S/3), DG0 B^T=-B, and non-uniform/one-sided STT guards\n");
}

void test_pure_eb_and_consistent_mass_guards()
{
    const double side = 1.0e-8;
    const double area_s = 0.5 * side * side;
    const double h_mag = 2.0e-9;
    const double ms0 = 8.0e5;
    const double j_eb = 2.0e-3;
    const std::uint32_t n_nodes = 9u;
    const std::uint32_t n_mag = 6u;
    const double z_levels[3] = {0.0, h_mag, h_mag + 1.0e-8};

    std::vector<double> nodes_xyz;
    nodes_xyz.reserve(3u * n_nodes);
    const double pts[3][2] = {{0.0, 0.0}, {side, 0.0}, {0.0, side}};
    for (int s = 0; s < 3; ++s) {
        for (int k = 0; k < 3; ++k) {
            nodes_xyz.push_back(pts[k][0]);
            nodes_xyz.push_back(pts[k][1]);
            nodes_xyz.push_back(z_levels[s]);
        }
    }

    std::vector<std::uint32_t> cell_types = {FULLMAG_FEM_CELL_PRISM6, FULLMAG_FEM_CELL_PRISM6};
    std::vector<std::uint32_t> cell_offsets = {0u, 6u, 12u};
    std::vector<std::uint32_t> cell_nodes = {0u, 1u, 2u, 3u, 4u, 5u, 3u, 4u, 5u, 6u, 7u, 8u};
    std::vector<std::uint64_t> cell_globals = {0u, 1u};
    std::vector<std::uint32_t> cell_markers = {1u, 0u};

    std::vector<std::uint32_t> facet_types;
    std::vector<std::uint32_t> facet_roles;
    std::vector<std::uint32_t> facet_offsets;
    std::vector<std::uint32_t> facet_nodes;
    std::vector<std::uint64_t> facet_globals;
    std::vector<std::uint32_t> facet_markers;
    auto push_tri_cap = [&](std::uint32_t a, std::uint32_t b, std::uint32_t c) {
        facet_offsets.push_back(static_cast<std::uint32_t>(facet_nodes.size()));
        facet_types.push_back(FULLMAG_FEM_FACET_TRI3);
        facet_roles.push_back(FULLMAG_FEM_FACET_ROLE_EXTERIOR);
        facet_nodes.push_back(a);
        facet_nodes.push_back(b);
        facet_nodes.push_back(c);
        facet_globals.push_back(static_cast<std::uint64_t>(facet_types.size() - 1u));
        facet_markers.push_back(10u);
    };
    push_tri_cap(0u, 2u, 1u);
    push_tri_cap(6u, 7u, 8u);
    const std::uint32_t wall_edges[3][2] = {{0u, 1u}, {1u, 2u}, {2u, 0u}};
    for (int s = 0; s < 2; ++s) {
        const std::uint32_t b0 = static_cast<std::uint32_t>(3 * s);
        const std::uint32_t b1 = static_cast<std::uint32_t>(3 * (s + 1));
        for (int e = 0; e < 3; ++e) {
            facet_offsets.push_back(static_cast<std::uint32_t>(facet_nodes.size()));
            facet_types.push_back(FULLMAG_FEM_FACET_QUAD4);
            facet_roles.push_back(FULLMAG_FEM_FACET_ROLE_EXTERIOR);
            facet_nodes.push_back(b0 + wall_edges[e][0]);
            facet_nodes.push_back(b0 + wall_edges[e][1]);
            facet_nodes.push_back(b1 + wall_edges[e][1]);
            facet_nodes.push_back(b1 + wall_edges[e][0]);
            facet_globals.push_back(static_cast<std::uint64_t>(facet_types.size() - 1u));
            facet_markers.push_back(10u);
        }
    }
    facet_offsets.push_back(static_cast<std::uint32_t>(facet_nodes.size()));

    fullmag_fem_mesh_desc mesh_desc{
        FULLMAG_FEM_MESH_DESC_ABI_VERSION,
        sizeof(fullmag_fem_mesh_desc),
        nodes_xyz.data(), nodes_xyz.size(),
        cell_types.data(), cell_types.size(),
        cell_offsets.data(), cell_offsets.size(),
        cell_nodes.data(), cell_nodes.size(),
        cell_globals.data(), cell_globals.size(),
        cell_markers.data(), cell_markers.size(),
        facet_types.data(), facet_types.size(),
        facet_roles.data(), facet_roles.size(),
        facet_offsets.data(), facet_offsets.size(),
        facet_nodes.data(), facet_nodes.size(),
        facet_globals.data(), facet_globals.size(),
        facet_markers.data(), facet_markers.size(),
        nullptr, 0u,
        nullptr, 0u,
    };

    std::vector<double> m0_xyz(3u * n_nodes, 0.0);
    std::vector<double> frames_xyz(6u * n_nodes, 0.0);
    std::vector<double> zeros_3n(3u * n_nodes, 0.0);
    std::vector<double> zeros_n(n_nodes, 0.0);
    for (std::uint32_t i = 0u; i < n_nodes; ++i) {
        m0_xyz[3u * i + 0u] = 1.0;
        frames_xyz[6u * i + 1u] = 1.0;
        frames_xyz[6u * i + 5u] = 1.0;
    }

    std::vector<std::uint32_t> scalar_classes(n_nodes);
    std::vector<std::uint32_t> magnetic_classes(n_nodes, std::numeric_limits<std::uint32_t>::max());
    for (std::uint32_t i = 0u; i < n_nodes; ++i) {
        scalar_classes[i] = i;
        if (i < n_mag) {
            magnetic_classes[i] = i;
        }
    }
    std::vector<std::uint32_t> mag_region_ids(n_mag, 1u);
    std::vector<std::uint32_t> mag_axis_masks(n_mag, 0u);
    std::vector<std::uint32_t> scl_region_ids(n_nodes, 2u);
    std::vector<std::uint32_t> scl_axis_masks(n_nodes, 0u);
    std::vector<FullmagFemModalCertificateV6RegionRole> mag_roles = {{1u, 1u}};
    std::vector<FullmagFemModalCertificateV6RegionRole> scl_roles = {{2u, 2u}};

    static constexpr const char *kMagTopo =
        "sha256:eeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeeee";
    static constexpr const char *kAirTopo =
        "sha256:ffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffffff";
    static constexpr const char *kGenId = "mesh-generation:pure-eb-guard-v1";
    static constexpr const char *kDummySha =
        "sha256:1111111111111111111111111111111111111111111111111111111111111111";
    static constexpr const char *kAccSha =
        "sha256:2222222222222222222222222222222222222222222222222222222222222222";

    auto make_view = [&](std::uint32_t vk, std::uint32_t pr, const char *pid, const char *tfp,
                         std::uint64_t cnt, const std::uint32_t *rids, const std::uint32_t *amasks,
                         const FullmagFemModalCertificateV6RegionRole *roles) {
        FullmagFemModalCertificateV6View v{};
        v.view_kind = vk;
        v.part_role = pr;
        v.part_identity = pid;
        v.topology_fingerprint = tfp;
        v.node_count = cnt;
        v.region_ids = rids;
        v.boundary_axis_masks = amasks;
        v.region_roles = roles;
        v.region_role_count = 1u;
        v.require_complete_closure = 1u;
        return v;
    };

    FullmagFemModalCertificateV6BindingRequest cert{};
    cert.schema_version = "periodic_mesh_certificate.v6";
    cert.mesh_magnetic = make_view(1u, 1u, "magnetic:ebg", kMagTopo, n_mag, mag_region_ids.data(), mag_axis_masks.data(), mag_roles.data());
    cert.payload_magnetic = make_view(2u, 1u, "magnetic:ebg", kMagTopo, n_mag, mag_region_ids.data(), mag_axis_masks.data(), mag_roles.data());
    cert.mesh_scalar = make_view(1u, 2u, "airbox:ebg", kAirTopo, n_nodes, scl_region_ids.data(), scl_axis_masks.data(), scl_roles.data());
    cert.payload_scalar = make_view(2u, 2u, "airbox:ebg", kAirTopo, n_nodes, scl_region_ids.data(), scl_axis_masks.data(), scl_roles.data());

    auto to_cpp_view = [&](const FullmagFemModalCertificateV6View &src) {
        fd::MeshSymmetryCertificateV6View out{};
        out.schema_version = cert.schema_version;
        out.view_kind = static_cast<fd::MeshSymmetryCertificateV6ViewKind>(src.view_kind);
        out.part_role = static_cast<fd::MeshSymmetryCertificatePartRole>(src.part_role);
        out.part_identity = src.part_identity;
        out.topology_fingerprint = src.topology_fingerprint;
        out.node_count = src.node_count;
        out.region_ids = src.region_ids;
        out.boundary_axis_masks = src.boundary_axis_masks;
        out.region_roles = reinterpret_cast<const fd::MeshSymmetryCertificateRegionRole *>(src.region_roles);
        out.region_role_count = src.region_role_count;
        out.require_complete_closure = true;
        out.expected_class_ids = src.expected_class_ids;
        out.expected_class_id_count = src.expected_class_id_count;
        out.expected_class_digests =
            reinterpret_cast<const fd::MeshSymmetryCertificateV6ClassDigest *>(src.expected_class_digests);
        out.expected_class_digest_count = src.expected_class_digest_count;
        return out;
    };

    fd::MeshSymmetryCertificateV6BindingRequest boot{};
    boot.schema_version = cert.schema_version;
    boot.mesh_generation_identity = kGenId;
    boot.mesh_magnetic = to_cpp_view(cert.mesh_magnetic);
    boot.payload_magnetic = to_cpp_view(cert.payload_magnetic);
    boot.mesh_scalar = to_cpp_view(cert.mesh_scalar);
    boot.payload_scalar = to_cpp_view(cert.payload_scalar);
    boot.payload_binding_digest = "sha256:0000000000000000000000000000000000000000000000000000000000000000";
    fd::MeshSymmetryCertificateV6Binding boot_res{};
    (void)fd::verify_mesh_symmetry_certificate_v6(boot, boot_res);

    std::vector<std::uint64_t> mag_eids = boot_res.magnetic_canonical_class_ids;
    std::vector<std::uint64_t> scl_eids = boot_res.scalar_canonical_class_ids;
    std::vector<std::string> mag_dstrs = boot_res.magnetic_class_digests;
    std::vector<std::string> scl_dstrs = boot_res.scalar_class_digests;
    std::vector<FullmagFemModalCertificateV6ClassDigest> mag_digs, scl_digs;
    for (std::size_t i = 0; i < mag_dstrs.size(); ++i) {
        mag_digs.push_back({mag_eids[i], 1u, mag_dstrs[i].c_str()});
    }
    for (std::size_t i = 0; i < scl_dstrs.size(); ++i) {
        scl_digs.push_back({scl_eids[i], 1u, scl_dstrs[i].c_str()});
    }
    cert.payload_magnetic.expected_class_ids = mag_eids.data();
    cert.payload_magnetic.expected_class_id_count = mag_eids.size();
    cert.payload_magnetic.expected_class_digests = mag_digs.data();
    cert.payload_magnetic.expected_class_digest_count = mag_digs.size();
    cert.payload_scalar.expected_class_ids = scl_eids.data();
    cert.payload_scalar.expected_class_id_count = scl_eids.size();
    cert.payload_scalar.expected_class_digests = scl_digs.data();
    cert.payload_scalar.expected_class_digest_count = scl_digs.size();

    boot.payload_magnetic = to_cpp_view(cert.payload_magnetic);
    boot.payload_scalar = to_cpp_view(cert.payload_scalar);
    fd::MeshSymmetryCertificateV6Binding preimage{};
    (void)fd::verify_mesh_symmetry_certificate_v6(boot, preimage);
    boot.payload_binding_digest = preimage.canonical_preimage_sha256;
    fd::MeshSymmetryCertificateV6Binding accepted{};
    check(fd::verify_mesh_symmetry_certificate_v6(boot, accepted) == fd::FrequencyDomainStatus::ok &&
              accepted.accepted,
          accepted.rejection_reason);

    FullmagFemModalLinearizationDescriptor lin{};
    lin.abi_version = FULLMAG_FEM_MODAL_LINEARIZATION_DESCRIPTOR_V1_ABI_VERSION;
    lin.struct_size = sizeof(lin);
    lin.schema_version = FULLMAG_FEM_MODAL_LINEARIZATION_DESCRIPTOR_SCHEMA;
    lin.node_count = n_nodes;
    lin.tangent_dof_count = 2u * n_nodes;
    lin.coordinate_unit = "m";
    lin.magnetisation_unit = "A/m";
    lin.time_unit = "s";
    lin.frequency_unit = "Hz";
    lin.angular_frequency_unit = "rad/s";
    lin.linearization_state_digest = kDummySha;
    lin.equilibrium_digest = kDummySha;
    lin.operator_input_digest = kDummySha;
    lin.term_presence_mask = FULLMAG_FEM_MODAL_LINEARIZATION_TERM_EXCHANGE_BIAS;
    lin.tangent_frame_xyz = frames_xyz.data();
    lin.tangent_frame_xyz_count = frames_xyz.size();
    lin.equilibrium_m0_xyz = m0_xyz.data();
    lin.equilibrium_m0_xyz_count = m0_xyz.size();
    lin.effective_field_h_eff0_xyz = zeros_3n.data();
    lin.effective_field_h_eff0_xyz_count = zeros_3n.size();
    lin.external_field_h_ext0_xyz = zeros_3n.data();
    lin.external_field_h_ext0_xyz_count = zeros_3n.size();
    lin.alpha_per_node = zeros_n.data();
    lin.alpha_per_node_count = zeros_n.size();
    lin.uniform_saturation_magnetisation_a_per_m = ms0;

    FullmagFemModalSharedDomainPayload payload{};
    payload.abi_version = FULLMAG_FEM_FREQUENCY_DOMAIN_ABI_VERSION;
    payload.struct_size = sizeof(payload);
    payload.mesh = &mesh_desc;
    payload.equilibrium_m0_xyz = m0_xyz.data();
    payload.equilibrium_m0_xyz_count = m0_xyz.size();
    payload.uniform_saturation_magnetisation_a_per_m = ms0;
    payload.gamma0_m_per_a_s = kGamma0;
    payload.scalar_reduced_node = scalar_classes.data();
    payload.scalar_reduced_node_count = n_nodes;
    payload.magnetic_reduced_node = magnetic_classes.data();
    payload.magnetic_reduced_node_count = n_mag;
    payload.boundary_kind = "robin";
    payload.robin_beta = 1.0;
    payload.boundary_marker = 10u;
    payload.equilibrium_digest = kDummySha;
    payload.mesh_certificate_digest = kDummySha;
    payload.mesh_certificate_schema = "periodic_mesh_certificate.v6";
    payload.linearization_state_digest = kDummySha;
    payload.linearization_m0_xyz = m0_xyz.data();
    payload.linearization_m0_xyz_count = m0_xyz.size();
    payload.linearization_h_eff0_xyz = zeros_3n.data();
    payload.linearization_h_eff0_xyz_count = zeros_3n.size();
    payload.linearization_h_demag0_xyz = zeros_3n.data();
    payload.linearization_h_demag0_xyz_count = zeros_3n.size();
    payload.linearization_phi0 = zeros_n.data();
    payload.linearization_phi0_count = zeros_n.size();
    payload.equilibrium_id = "equilibrium_artifact.v7:pure-eb-guard";
    payload.mesh_snapshot_id = kDummySha;
    payload.material_snapshot_id = kDummySha;
    payload.physics_snapshot_id = kDummySha;
    payload.boundary_snapshot_id = kDummySha;
    payload.producer_run_id = "test:pure-eb-guard";
    payload.equilibrium_content_sha256 = kDummySha;
    payload.demag_model = "poisson_robin";
    payload.m0_norm_tolerance = 1.0e-8;
    payload.boundary_gauge_digest = kDummySha;
    payload.bias_field_sample_id = "bias:0";
    payload.bias_field_sample_signature = kDummySha;
    payload.magnetic_part_identity = "magnetic:ebg";
    payload.airbox_part_identity = "airbox:ebg";
    payload.mesh_generation_identity = kGenId;
    payload.canonical_preimage = preimage.canonical_preimage.c_str();
    payload.canonical_preimage_len = preimage.canonical_preimage.size();
    payload.canonical_preimage_sha256 = preimage.canonical_preimage_sha256;
    payload.magnetic_class_digest_sha256 = preimage.magnetic_class_digest_sha256;
    payload.scalar_class_digest_sha256 = preimage.scalar_class_digest_sha256;
    payload.certificate_binding_status = FULLMAG_FEM_MODAL_CERTIFICATE_BINDING_ACCEPTED;
    payload.certificate_binding_reason = "none";
    payload.certificate_binding_v6 = &cert;
    payload.linearization_descriptor = &lin;
    payload.acceptance_criterion = "energy";
    payload.acceptance_metric_kind = "total_energy_plateau_range_j";
    payload.acceptance_unit = "J";
    payload.acceptance_metric_value = 1.0e-20;
    payload.acceptance_threshold = 1.0e-18;
    payload.acceptance_certificate_sha256 = kAccSha;

    std::string map_digest;
    char map_err[256]{};
    check(fd::compute_modal_shared_domain_map_binding_digest(
              payload, accepted, n_mag, map_digest, map_err) == fd::FrequencyDomainStatus::ok,
          map_err);
    payload.mesh_certificate_map_binding_digest = map_digest.c_str();

    FullmagFemModalExchangeBiasFacetV1 eb_facet{
        {0u, 1u, 2u},
        0u,
        area_s,
        j_eb,
        0.0,
        {1.0, 0.0, 0.0},
    };
    FullmagFemModalMtjExtensionV1 ext_no_lumped{};
    ext_no_lumped.prefix.abi_version = FULLMAG_MTJ_ABI_V1;
    ext_no_lumped.prefix.struct_version = FULLMAG_MTJ_STRUCT_VERSION_V1;
    ext_no_lumped.prefix.struct_size = sizeof(ext_no_lumped);
    ext_no_lumped.mtj_flags = FULLMAG_FEM_MODAL_MTJ_FLAG_H_EFF0_EXCLUDES_SURFACE;
    ext_no_lumped.schema_version = FULLMAG_FEM_MODAL_MTJ_EXTENSION_V1_SCHEMA;
    ext_no_lumped.mtj_extension_digest =
        "sha256:5555555555555555555555555555555555555555555555555555555555555555";
    ext_no_lumped.exchange_bias_facets = &eb_facet;
    ext_no_lumped.exchange_bias_facet_count = 1u;

    // 1. Consistent-mass MTJ surface request must fail closed at both validation and assembly.
    char err[256]{};
    check(fullmag_fem_modal_mtj_extension_v1_validate(
              &ext_no_lumped, lin.term_presence_mask, n_nodes, cell_types.size(),
              err, sizeof(err)) != FULLMAG_FEM_OK &&
              std::strstr(err, "mtj_consistent_mass_surface_unsupported") != nullptr,
          "must reject MTJ surface terms without LUMPED_MASS at validate()");
    fd::PoissonAirboxSharedDomainAssemblyResult asm_res{};
    check(fd::assemble_poisson_airbox_shared_domain_payload(
              payload, &asm_res, nullptr, 0u, nullptr, nullptr, true, &ext_no_lumped) ==
              fd::FrequencyDomainStatus::validation_error,
          "must reject MTJ surface terms without LUMPED_MASS at assembly");

    // 2. Pure-EB non-stationary tilted state (m0 at 45 deg from u_eb, h_eff0 == 0,
    // H_EFF0_EXCLUDES_SURFACE | LUMPED_MASS) must fail equilibrium stationarity check.
    const double s45 = std::sqrt(0.5);
    for (std::uint32_t i = 0u; i < n_mag; ++i) {
        m0_xyz[3u * i + 0u] = s45;
        m0_xyz[3u * i + 1u] = s45;
        m0_xyz[3u * i + 2u] = 0.0;
        frames_xyz[6u * i + 0u] = -s45;
        frames_xyz[6u * i + 1u] = s45;
        frames_xyz[6u * i + 2u] = 0.0;
        frames_xyz[6u * i + 3u] = 0.0;
        frames_xyz[6u * i + 4u] = 0.0;
        frames_xyz[6u * i + 5u] = 1.0;
    }
    payload.linearization_m0_xyz = m0_xyz.data();
    FullmagFemModalMtjExtensionV1 ext_tilted = ext_no_lumped;
    ext_tilted.mtj_flags =
        FULLMAG_FEM_MODAL_MTJ_FLAG_H_EFF0_EXCLUDES_SURFACE |
        FULLMAG_FEM_MODAL_MTJ_FLAG_LUMPED_MASS;
    fd::PoissonAirboxSharedDomainAssemblyResult asm_tilted{};
    const auto st_tilted = fd::assemble_poisson_airbox_shared_domain_payload(
        payload, &asm_tilted, nullptr, 0u, nullptr, nullptr, true, &ext_tilted);
    check(st_tilted == fd::FrequencyDomainStatus::unavailable,
          "pure-EB non-stationary state must be rejected by equilibrium torque check");
    std::printf("[PASS] consistent-mass MTJ surface rejection & pure-EB non-stationary rejection\n");
}

struct Cube3x3x3MixedP1Fixture {
    std::uint32_t n_nodes = 66u;
    std::uint32_t n_mag = 0u;
    std::vector<double> nodes_xyz;
    std::vector<std::uint32_t> cell_types;
    std::vector<std::uint32_t> cell_offsets;
    std::vector<std::uint32_t> cell_nodes;
    std::vector<std::uint64_t> cell_globals;
    std::vector<std::uint32_t> cell_markers;
    std::vector<double> dg0_ms;
    std::vector<double> dg0_a_ex;
    std::vector<std::uint32_t> facet_types;
    std::vector<std::uint32_t> facet_roles;
    std::vector<std::uint32_t> facet_offsets;
    std::vector<std::uint32_t> facet_nodes;
    std::vector<std::uint64_t> facet_globals;
    std::vector<std::uint32_t> facet_markers;

    fullmag_fem_mesh_desc mesh_desc() const
    {
        return fullmag_fem_mesh_desc{
            FULLMAG_FEM_MESH_DESC_ABI_VERSION,
            sizeof(fullmag_fem_mesh_desc),
            nodes_xyz.data(), nodes_xyz.size(),
            cell_types.data(), cell_types.size(),
            cell_offsets.data(), cell_offsets.size(),
            cell_nodes.data(), cell_nodes.size(),
            cell_globals.data(), cell_globals.size(),
            cell_markers.data(), cell_markers.size(),
            facet_types.data(), facet_types.size(),
            facet_roles.data(), facet_roles.size(),
            facet_offsets.data(), facet_offsets.size(),
            facet_nodes.data(), facet_nodes.size(),
            facet_globals.data(), facet_globals.size(),
            facet_markers.data(), facet_markers.size(),
            nullptr, 0u,
            nullptr, 0u,
        };
    }
};

// Build a conformal 3x3x3 cube grid in [0, 3a]^3 whose interior magnetic tet(s)
// remain exact TET4 (so nodal P1 Ms quadrature matches modal assembly), while
// air corner (0,0,0) uses 2 PRISM6 and (1,0,0)/(0,1,0) use PYRAMID5+TET4
// transitions so TD open-boundary Poisson uses P1 scalar potential identically
// to the shared-domain modal assembler.
Cube3x3x3MixedP1Fixture build_cube_3x3x3_mixed_p1_fixture(
    double a,
    double ms0,
    double a_ex,
    bool include_second_mag_tet)
{
    Cube3x3x3MixedP1Fixture out{};
    auto grid_pos = [](int i, int j, int k) { return i + 4 * j + 16 * k; };
    std::vector<int> grid_to_node(64, -1);
    std::vector<std::array<double, 3>> node_pos(66);
    const std::array<int, 3> mag_ijk[5] = {
        {1, 1, 1}, {2, 1, 1}, {2, 2, 1}, {2, 2, 2}, {2, 1, 2},
    };
    const int n_mag_int = include_second_mag_tet ? 5 : 4;
    out.n_mag = static_cast<std::uint32_t>(n_mag_int);
    for (int m = 0; m < n_mag_int; ++m) {
        grid_to_node[grid_pos(mag_ijk[m][0], mag_ijk[m][1], mag_ijk[m][2])] = m;
        node_pos[static_cast<std::size_t>(m)] = {
            mag_ijk[m][0] * a, mag_ijk[m][1] * a, mag_ijk[m][2] * a};
    }
    int next_id = n_mag_int;
    for (int k = 0; k < 4; ++k) {
        for (int j = 0; j < 4; ++j) {
            for (int i = 0; i < 4; ++i) {
                const int gp = grid_pos(i, j, k);
                if (grid_to_node[gp] < 0) {
                    grid_to_node[gp] = next_id;
                    node_pos[static_cast<std::size_t>(next_id)] = {i * a, j * a, k * a};
                    ++next_id;
                }
            }
        }
    }
    const std::uint32_t c_100 = 64u;
    const std::uint32_t c_010 = 65u;
    node_pos[c_100] = {1.5 * a, 0.5 * a, 0.5 * a};
    node_pos[c_010] = {0.5 * a, 1.5 * a, 0.5 * a};

    out.nodes_xyz.resize(3u * out.n_nodes, 0.0);
    for (std::uint32_t n = 0u; n < out.n_nodes; ++n) {
        out.nodes_xyz[3u * n + 0u] = node_pos[n][0];
        out.nodes_xyz[3u * n + 1u] = node_pos[n][1];
        out.nodes_xyz[3u * n + 2u] = node_pos[n][2];
    }

    auto g = [&](int i, int j, int k) -> std::uint32_t {
        return static_cast<std::uint32_t>(grid_to_node[grid_pos(i, j, k)]);
    };
    auto signed_tet_det = [&](std::uint32_t v0, std::uint32_t v1, std::uint32_t v2, std::uint32_t v3) {
        const auto d = [&](std::uint32_t idx, int c) {
            return out.nodes_xyz[3u * idx + c] - out.nodes_xyz[3u * v0 + c];
        };
        const double ux = d(v1, 0), uy = d(v1, 1), uz = d(v1, 2);
        const double vx = d(v2, 0), vy = d(v2, 1), vz = d(v2, 2);
        const double wx = d(v3, 0), wy = d(v3, 1), wz = d(v3, 2);
        return ux * (vy * wz - vz * wy) - uy * (vx * wz - vz * wx) + uz * (vx * wy - vy * wx);
    };
    auto push_cell = [&](std::uint32_t type, const std::vector<std::uint32_t> &nodes,
                         std::uint32_t marker, double ms_e, double a_e) {
        out.cell_offsets.push_back(static_cast<std::uint32_t>(out.cell_nodes.size()));
        out.cell_types.push_back(type);
        out.cell_nodes.insert(out.cell_nodes.end(), nodes.begin(), nodes.end());
        out.cell_globals.push_back(static_cast<std::uint64_t>(out.cell_types.size() - 1u));
        out.cell_markers.push_back(marker);
        out.dg0_ms.push_back(ms_e);
        out.dg0_a_ex.push_back(a_e);
    };
    auto push_tet = [&](std::uint32_t a0, std::uint32_t a1, std::uint32_t a2, std::uint32_t a3,
                        std::uint32_t marker, double ms_e, double a_e) {
        if (signed_tet_det(a0, a1, a2, a3) < 0.0) {
            std::swap(a2, a3);
        }
        push_cell(FULLMAG_FEM_CELL_TET4, {a0, a1, a2, a3}, marker, ms_e, a_e);
    };
    auto push_pyramid = [&](std::uint32_t b0, std::uint32_t b1, std::uint32_t b2, std::uint32_t b3,
                            std::uint32_t apex) {
        if (signed_tet_det(b0, b1, b2, apex) < 0.0) {
            std::swap(b1, b3);
        }
        push_cell(FULLMAG_FEM_CELL_PYRAMID5, {b0, b1, b2, b3, apex}, 0u, 0.0, 0.0);
    };
    auto push_air_quad_tets = [&](std::uint32_t q0, std::uint32_t q1, std::uint32_t q2,
                                  std::uint32_t q3, std::uint32_t apex) {
        // Split quad along q0--q2 matching Freudenthal face diagonals.
        push_tet(q0, q1, q2, apex, 0u, 0.0, 0.0);
        push_tet(q0, q2, q3, apex, 0u, 0.0, 0.0);
    };

    const int perms[6][3] = {
        {0, 1, 2}, {0, 2, 1}, {1, 0, 2}, {1, 2, 0}, {2, 0, 1}, {2, 1, 0},
    };
    for (int k = 0; k < 3; ++k) {
        for (int j = 0; j < 3; ++j) {
            for (int i = 0; i < 3; ++i) {
                if (i == 0 && j == 0 && k == 0) {
                    push_cell(FULLMAG_FEM_CELL_PRISM6,
                              {g(0, 0, 0), g(1, 0, 0), g(1, 1, 0),
                               g(0, 0, 1), g(1, 0, 1), g(1, 1, 1)},
                              0u, 0.0, 0.0);
                    push_cell(FULLMAG_FEM_CELL_PRISM6,
                              {g(0, 0, 0), g(1, 1, 0), g(0, 1, 0),
                               g(0, 0, 1), g(1, 1, 1), g(0, 1, 1)},
                              0u, 0.0, 0.0);
                    continue;
                }
                if (i == 1 && j == 0 && k == 0) {
                    push_pyramid(g(1, 0, 0), g(1, 1, 0), g(1, 1, 1), g(1, 0, 1), c_100);
                    push_air_quad_tets(g(2, 0, 0), g(2, 1, 0), g(2, 1, 1), g(2, 0, 1), c_100);
                    push_air_quad_tets(g(1, 0, 0), g(2, 0, 0), g(2, 0, 1), g(1, 0, 1), c_100);
                    push_air_quad_tets(g(1, 1, 0), g(2, 1, 0), g(2, 1, 1), g(1, 1, 1), c_100);
                    push_air_quad_tets(g(1, 0, 0), g(1, 1, 0), g(2, 1, 0), g(2, 0, 0), c_100);
                    push_air_quad_tets(g(1, 0, 1), g(1, 1, 1), g(2, 1, 1), g(2, 0, 1), c_100);
                    continue;
                }
                if (i == 0 && j == 1 && k == 0) {
                    push_pyramid(g(0, 1, 0), g(0, 1, 1), g(1, 1, 1), g(1, 1, 0), c_010);
                    push_air_quad_tets(g(0, 1, 0), g(0, 1, 1), g(0, 2, 1), g(0, 2, 0), c_010);
                    push_air_quad_tets(g(1, 1, 0), g(1, 1, 1), g(1, 2, 1), g(1, 2, 0), c_010);
                    push_air_quad_tets(g(0, 2, 0), g(1, 2, 0), g(1, 2, 1), g(0, 2, 1), c_010);
                    push_air_quad_tets(g(0, 1, 0), g(0, 2, 0), g(1, 2, 0), g(1, 1, 0), c_010);
                    push_air_quad_tets(g(0, 1, 1), g(0, 2, 1), g(1, 2, 1), g(1, 1, 1), c_010);
                    continue;
                }
                for (int p = 0; p < 6; ++p) {
                    std::array<int, 3> c[4];
                    c[0] = {i, j, k};
                    for (int step = 0; step < 3; ++step) {
                        c[step + 1] = c[step];
                        c[step + 1][perms[p][step]] += 1;
                    }
                    const bool is_tet0 = (i == 1 && j == 1 && k == 1 && p == 0);
                    const bool is_tet1 = include_second_mag_tet && (i == 1 && j == 1 && k == 1 && p == 1);
                    const bool is_mag_tet = is_tet0 || is_tet1;
                    const double ms_e = is_tet0 ? (2.0 * ms0) : (is_tet1 ? ms0 : 0.0);
                    const double a_e = is_mag_tet ? a_ex : 0.0;
                    push_tet(g(c[0][0], c[0][1], c[0][2]),
                             g(c[1][0], c[1][1], c[1][2]),
                             g(c[2][0], c[2][1], c[2][2]),
                             g(c[3][0], c[3][1], c[3][2]),
                             is_mag_tet ? 1u : 0u, ms_e, a_e);
                }
            }
        }
    }
    out.cell_offsets.push_back(static_cast<std::uint32_t>(out.cell_nodes.size()));

    auto push_facet = [&](std::uint32_t type, std::uint32_t role, std::uint32_t marker,
                          const std::vector<std::uint32_t> &nodes) {
        out.facet_offsets.push_back(static_cast<std::uint32_t>(out.facet_nodes.size()));
        out.facet_types.push_back(type);
        out.facet_roles.push_back(role);
        out.facet_nodes.insert(out.facet_nodes.end(), nodes.begin(), nodes.end());
        out.facet_globals.push_back(static_cast<std::uint64_t>(out.facet_types.size() - 1u));
        out.facet_markers.push_back(marker);
    };
    auto push_bnd_quad = [&](int i0, int j0, int k0, int i1, int j1, int k1,
                             int i2, int j2, int k2, int i3, int j3, int k3,
                             bool single_quad) {
        const std::uint32_t q[4] = {
            g(i0, j0, k0), g(i1, j1, k1), g(i2, j2, k2), g(i3, j3, k3),
        };
        if (single_quad) {
            push_facet(FULLMAG_FEM_FACET_QUAD4, FULLMAG_FEM_FACET_ROLE_EXTERIOR, 10u,
                       {q[0], q[1], q[2], q[3]});
            return;
        }
        push_facet(FULLMAG_FEM_FACET_TRI3, FULLMAG_FEM_FACET_ROLE_EXTERIOR, 10u,
                   {q[0], q[1], q[2]});
        push_facet(FULLMAG_FEM_FACET_TRI3, FULLMAG_FEM_FACET_ROLE_EXTERIOR, 10u,
                   {q[0], q[2], q[3]});
    };
    for (int u = 0; u < 3; ++u) {
        for (int v = 0; v < 3; ++v) {
            const bool prism_side = (u == 0 && v == 0);
            push_bnd_quad(0, u, v, 0, u, v + 1, 0, u + 1, v + 1, 0, u + 1, v, prism_side);
            push_bnd_quad(3, u, v, 3, u + 1, v, 3, u + 1, v + 1, 3, u, v + 1, false);
            push_bnd_quad(u, 0, v, u + 1, 0, v, u + 1, 0, v + 1, u, 0, v + 1, prism_side);
            push_bnd_quad(u, 3, v, u, 3, v + 1, u + 1, 3, v + 1, u + 1, 3, v, false);
            push_bnd_quad(u, v, 0, u, v + 1, 0, u + 1, v + 1, 0, u + 1, v, 0, false);
            push_bnd_quad(u, v, 3, u + 1, v, 3, u + 1, v + 1, 3, u, v + 1, 3, false);
        }
    }
    push_facet(FULLMAG_FEM_FACET_TRI3, FULLMAG_FEM_FACET_ROLE_MATERIAL_INTERFACE, 20u,
               {g(1, 1, 1), g(2, 1, 1), g(2, 2, 1)});
    out.facet_offsets.push_back(static_cast<std::uint32_t>(out.facet_nodes.size()));
    return out;
}

void test_inhomogeneous_nodal_ms_full_equation_jacobian_fd()
{
    // 3x3x3 mixed-P1 cube grid in [0, 3a]^3 with ONE interior center tet
    // indexed first [0, 1, 2, 3] carrying inhomogeneous nodal Ms = (2, 1, 1, 1) * ms0.
    const double a = 5.0e-9;
    const double ms0 = 8.0e5;
    const double a_ex = 13.0e-12;
    const double v_tet = (a * a * a) / 6.0;
    const double v_node_lumped = 0.25 * v_tet;

    const Cube3x3x3MixedP1Fixture fx =
        build_cube_3x3x3_mixed_p1_fixture(a, ms0, a_ex, false);
    const std::uint32_t n_nodes = fx.n_nodes;
    const std::uint32_t n_mag = fx.n_mag;
    const fullmag_fem_mesh_desc mesh_desc = fx.mesh_desc();

    // Inhomogeneous nodal Ms = (2, 1, 1, 1) * ms0 across the 4 corners of the magnetic tet.
    std::vector<double> ms_node(n_nodes, ms0);
    ms_node[0] = 2.0 * ms0;
    std::vector<double> m_init(3u * n_nodes, 0.0);
    for (std::uint32_t i = 0u; i < n_nodes; ++i) {
        m_init[3u * i + 0u] = 1.0;
    }

    fullmag_fem_plan_desc plan{};
    plan.mesh = mesh_desc;
    // Overdamped LLG for relaxation on inhomogeneous nodal P1 Ms (where E_demag has O(grad Ms * h)
    // non-variational residual relative to volume-weighted H_demag); conservative modal solve uses alpha=0.
    plan.material = {ms0, a_ex, 1.0, kGamma0};
    plan.fe_order = 1u;
    plan.hmax = a;
    plan.precision = FULLMAG_FEM_PRECISION_DOUBLE;
    plan.integrator = FULLMAG_FEM_INTEGRATOR_RK4;
    plan.enable_exchange = 1;
    plan.enable_demag = 1;
    plan.has_external_field = 1;
    plan.external_field_am[0] = 4.0e4;
    plan.external_field_am[1] = 1.5e4;
    plan.external_field_am[2] = 2.0e4;
    plan.demag_solver = {FULLMAG_FEM_LINEAR_SOLVER_CG, FULLMAG_FEM_PRECONDITIONER_NONE, 1.0e-12, 0, 0.0, 500, 0};
    plan.demag_realization = FULLMAG_FEM_DEMAG_AIRBOX_ROBIN;
    plan.poisson_boundary_marker = 10;
    plan.robin_beta_mode = 1;
    plan.robin_beta_factor = 1.0;
    plan.initial_magnetization_xyz = m_init.data();
    plan.initial_magnetization_len = m_init.size();
    plan.dt_seconds = 5.0e-13;
    plan.ms_field = ms_node.data();
    plan.ms_field_len = ms_node.size();
    plan.mfem_device_string = "cpu";
    plan.eager_initial_effective_field = 1;

    fullmag_fem_backend *td = fullmag_fem_backend_create(&plan);
    check(td != nullptr, fullmag_fem_backend_last_error(nullptr));
    fullmag_fem_step_stats rel_stats{};
    for (int step = 0; step < 12000; ++step) {
        if (fullmag_fem_backend_step(td, plan.dt_seconds, &rel_stats) != FULLMAG_FEM_OK) {
            check(false, fullmag_fem_backend_last_error(td));
        }
        if (rel_stats.max_torque_Apm <= 1.0e-5) {
            break;
        }
    }
    check(rel_stats.max_torque_Apm <= 1.0e-4, "inhomogeneous nodal Ms relaxation must converge to <= 1e-4 A/m");
    check(rel_stats.demag_potential_order == 1u, "inhomogeneous nodal Ms mixed-P1 TD must use P1 demag potential");

    std::vector<double> m0_xyz(3u * n_nodes, 0.0);
    std::vector<double> h_eff0_xyz(3u * n_nodes, 0.0);
    std::vector<double> h_demag0_xyz(3u * n_nodes, 0.0);
    std::vector<double> zeros_n(n_nodes, 0.0);
    std::vector<double> h_ext0_xyz(3u * n_nodes, 0.0);
    for (std::uint32_t i = 0u; i < n_nodes; ++i) {
        h_ext0_xyz[3u * i + 0u] = plan.external_field_am[0];
        h_ext0_xyz[3u * i + 1u] = plan.external_field_am[1];
        h_ext0_xyz[3u * i + 2u] = plan.external_field_am[2];
    }
    check(fullmag_fem_backend_copy_field_f64(td, FULLMAG_FEM_OBSERVABLE_M, m0_xyz.data(), m0_xyz.size()) == FULLMAG_FEM_OK, "copy m0");
    check(fullmag_fem_backend_copy_linearization_field_f64(td, FULLMAG_FEM_OBSERVABLE_H_EFF, h_eff0_xyz.data(), h_eff0_xyz.size()) == FULLMAG_FEM_OK, "copy h_eff0");
    check(fullmag_fem_backend_copy_linearization_field_f64(td, FULLMAG_FEM_OBSERVABLE_H_DEMAG, h_demag0_xyz.data(), h_demag0_xyz.size()) == FULLMAG_FEM_OK, "copy h_demag0");

    // Orthonormal tangent frames per node for 2D local linearization coordinates.
    std::vector<double> frames_xyz(6u * n_nodes, 0.0);
    auto dot3 = [](const double *u, const double *v) {
        return u[0] * v[0] + u[1] * v[1] + u[2] * v[2];
    };
    for (std::uint32_t i = 0u; i < n_nodes; ++i) {
        double *m = &m0_xyz[3u * i];
        const double mn = std::sqrt(dot3(m, m));
        if (i < n_mag) {
            check(mn > 0.5, "magnetic equilibrium m0 must be unit-normalized");
        }
        if (i >= n_mag && mn < 0.5) {
            m[0] = 1.0;
            m[1] = 0.0;
            m[2] = 0.0;
        } else {
            m[0] /= mn;
            m[1] /= mn;
            m[2] /= mn;
        }
        double ref[3] = {std::abs(m[0]) < 0.8 ? 1.0 : 0.0, std::abs(m[0]) < 0.8 ? 0.0 : 1.0, 0.0};
        const double proj = dot3(ref, m);
        double e1[3] = {ref[0] - proj * m[0], ref[1] - proj * m[1], ref[2] - proj * m[2]};
        const double e1n = std::sqrt(dot3(e1, e1));
        e1[0] /= e1n; e1[1] /= e1n; e1[2] /= e1n;
        double e2[3] = {
            m[1] * e1[2] - m[2] * e1[1],
            m[2] * e1[0] - m[0] * e1[2],
            m[0] * e1[1] - m[1] * e1[0],
        };
        for (int c = 0; c < 3; ++c) {
            frames_xyz[6u * i + c] = e1[c];
            frames_xyz[6u * i + 3u + c] = e2[c];
        }
    }

    std::vector<std::uint32_t> scalar_classes(n_nodes);
    std::vector<std::uint32_t> magnetic_classes(n_nodes, std::numeric_limits<std::uint32_t>::max());
    for (std::uint32_t i = 0u; i < n_nodes; ++i) {
        scalar_classes[i] = i;
        if (i < n_mag) {
            magnetic_classes[i] = i;
        }
    }
    std::vector<std::uint32_t> mag_region_ids(n_mag, 1u);
    std::vector<std::uint32_t> mag_axis_masks(n_mag, 0u);
    std::vector<std::uint32_t> scl_region_ids(n_nodes, 2u);
    std::vector<std::uint32_t> scl_axis_masks(n_nodes, 0u);
    std::vector<FullmagFemModalCertificateV6RegionRole> mag_roles = {{1u, 1u}};
    std::vector<FullmagFemModalCertificateV6RegionRole> scl_roles = {{2u, 2u}};

    static constexpr const char *kMagTopo =
        "sha256:1212121212121212121212121212121212121212121212121212121212121212";
    static constexpr const char *kAirTopo =
        "sha256:3434343434343434343434343434343434343434343434343434343434343434";
    static constexpr const char *kGenId = "mesh-generation:nodal-ms-fd-v1";
    static constexpr const char *kDummySha =
        "sha256:1111111111111111111111111111111111111111111111111111111111111111";
    static constexpr const char *kAccSha =
        "sha256:2222222222222222222222222222222222222222222222222222222222222222";

    auto make_view = [&](std::uint32_t vk, std::uint32_t pr, const char *pid, const char *tfp,
                         std::uint64_t cnt, const std::uint32_t *rids, const std::uint32_t *amasks,
                         const FullmagFemModalCertificateV6RegionRole *roles) {
        FullmagFemModalCertificateV6View v{};
        v.view_kind = vk;
        v.part_role = pr;
        v.part_identity = pid;
        v.topology_fingerprint = tfp;
        v.node_count = cnt;
        v.region_ids = rids;
        v.boundary_axis_masks = amasks;
        v.region_roles = roles;
        v.region_role_count = 1u;
        v.require_complete_closure = 1u;
        return v;
    };

    FullmagFemModalCertificateV6BindingRequest cert{};
    cert.schema_version = "periodic_mesh_certificate.v6";
    cert.mesh_magnetic = make_view(1u, 1u, "magnetic:fd", kMagTopo, n_mag, mag_region_ids.data(), mag_axis_masks.data(), mag_roles.data());
    cert.payload_magnetic = make_view(2u, 1u, "magnetic:fd", kMagTopo, n_mag, mag_region_ids.data(), mag_axis_masks.data(), mag_roles.data());
    cert.mesh_scalar = make_view(1u, 2u, "airbox:fd", kAirTopo, n_nodes, scl_region_ids.data(), scl_axis_masks.data(), scl_roles.data());
    cert.payload_scalar = make_view(2u, 2u, "airbox:fd", kAirTopo, n_nodes, scl_region_ids.data(), scl_axis_masks.data(), scl_roles.data());

    auto to_cpp_view = [&](const FullmagFemModalCertificateV6View &src) {
        fd::MeshSymmetryCertificateV6View out{};
        out.schema_version = cert.schema_version;
        out.view_kind = static_cast<fd::MeshSymmetryCertificateV6ViewKind>(src.view_kind);
        out.part_role = static_cast<fd::MeshSymmetryCertificatePartRole>(src.part_role);
        out.part_identity = src.part_identity;
        out.topology_fingerprint = src.topology_fingerprint;
        out.node_count = src.node_count;
        out.region_ids = src.region_ids;
        out.boundary_axis_masks = src.boundary_axis_masks;
        out.region_roles = reinterpret_cast<const fd::MeshSymmetryCertificateRegionRole *>(src.region_roles);
        out.region_role_count = src.region_role_count;
        out.require_complete_closure = true;
        out.expected_class_ids = src.expected_class_ids;
        out.expected_class_id_count = src.expected_class_id_count;
        out.expected_class_digests =
            reinterpret_cast<const fd::MeshSymmetryCertificateV6ClassDigest *>(src.expected_class_digests);
        out.expected_class_digest_count = src.expected_class_digest_count;
        return out;
    };

    fd::MeshSymmetryCertificateV6BindingRequest boot{};
    boot.schema_version = cert.schema_version;
    boot.mesh_generation_identity = kGenId;
    boot.mesh_magnetic = to_cpp_view(cert.mesh_magnetic);
    boot.payload_magnetic = to_cpp_view(cert.payload_magnetic);
    boot.mesh_scalar = to_cpp_view(cert.mesh_scalar);
    boot.payload_scalar = to_cpp_view(cert.payload_scalar);
    boot.payload_binding_digest = "sha256:0000000000000000000000000000000000000000000000000000000000000000";
    fd::MeshSymmetryCertificateV6Binding boot_res{};
    (void)fd::verify_mesh_symmetry_certificate_v6(boot, boot_res);

    std::vector<std::uint64_t> mag_eids = boot_res.magnetic_canonical_class_ids;
    std::vector<std::uint64_t> scl_eids = boot_res.scalar_canonical_class_ids;
    std::vector<std::string> mag_dstrs = boot_res.magnetic_class_digests;
    std::vector<std::string> scl_dstrs = boot_res.scalar_class_digests;
    std::vector<FullmagFemModalCertificateV6ClassDigest> mag_digs, scl_digs;
    for (std::size_t i = 0; i < mag_dstrs.size(); ++i) {
        mag_digs.push_back({mag_eids[i], 1u, mag_dstrs[i].c_str()});
    }
    for (std::size_t i = 0; i < scl_dstrs.size(); ++i) {
        scl_digs.push_back({scl_eids[i], 1u, scl_dstrs[i].c_str()});
    }
    cert.payload_magnetic.expected_class_ids = mag_eids.data();
    cert.payload_magnetic.expected_class_id_count = mag_eids.size();
    cert.payload_magnetic.expected_class_digests = mag_digs.data();
    cert.payload_magnetic.expected_class_digest_count = mag_digs.size();
    cert.payload_scalar.expected_class_ids = scl_eids.data();
    cert.payload_scalar.expected_class_id_count = scl_eids.size();
    cert.payload_scalar.expected_class_digests = scl_digs.data();
    cert.payload_scalar.expected_class_digest_count = scl_digs.size();

    boot.payload_magnetic = to_cpp_view(cert.payload_magnetic);
    boot.payload_scalar = to_cpp_view(cert.payload_scalar);
    fd::MeshSymmetryCertificateV6Binding preimage{};
    (void)fd::verify_mesh_symmetry_certificate_v6(boot, preimage);
    boot.payload_binding_digest = preimage.canonical_preimage_sha256;
    fd::MeshSymmetryCertificateV6Binding accepted{};
    check(fd::verify_mesh_symmetry_certificate_v6(boot, accepted) == fd::FrequencyDomainStatus::ok &&
              accepted.accepted,
          accepted.rejection_reason);

    FullmagFemModalLinearizationDescriptor lin{};
    lin.abi_version = FULLMAG_FEM_MODAL_LINEARIZATION_DESCRIPTOR_V1_ABI_VERSION;
    lin.struct_size = sizeof(lin);
    lin.schema_version = FULLMAG_FEM_MODAL_LINEARIZATION_DESCRIPTOR_SCHEMA;
    lin.node_count = n_nodes;
    lin.tangent_dof_count = 2u * n_nodes;
    lin.coordinate_unit = "m";
    lin.magnetisation_unit = "A/m";
    lin.time_unit = "s";
    lin.frequency_unit = "Hz";
    lin.angular_frequency_unit = "rad/s";
    lin.linearization_state_digest = kDummySha;
    lin.equilibrium_digest = kDummySha;
    lin.exchange_term_digest = kDummySha;
    lin.field_term_digest = kDummySha;
    lin.demag_term_digest = kDummySha;
    lin.operator_input_digest = kDummySha;
    lin.demag_provider_signature = kDummySha;
    lin.term_presence_mask =
        FULLMAG_FEM_MODAL_LINEARIZATION_TERM_EXCHANGE |
        FULLMAG_FEM_MODAL_LINEARIZATION_TERM_FIELD |
        FULLMAG_FEM_MODAL_LINEARIZATION_TERM_DEMAG;
    lin.tangent_frame_xyz = frames_xyz.data();
    lin.tangent_frame_xyz_count = frames_xyz.size();
    lin.equilibrium_m0_xyz = m0_xyz.data();
    lin.equilibrium_m0_xyz_count = m0_xyz.size();
    lin.effective_field_h_eff0_xyz = h_eff0_xyz.data();
    lin.effective_field_h_eff0_xyz_count = h_eff0_xyz.size();
    lin.external_field_h_ext0_xyz = h_ext0_xyz.data();
    lin.external_field_h_ext0_xyz_count = h_ext0_xyz.size();
    lin.alpha_per_node = zeros_n.data();
    lin.alpha_per_node_count = zeros_n.size();
    lin.saturation_magnetisation_a_per_m = ms_node.data();
    lin.saturation_magnetisation_count = ms_node.size();
    lin.uniform_saturation_magnetisation_a_per_m = ms0;

    FullmagFemModalExchangeMaterialView exch_view{};
    exch_view.abi_version = FULLMAG_FEM_MODAL_EXCHANGE_MATERIAL_VIEW_V1_ABI_VERSION;
    exch_view.struct_size = sizeof(exch_view);
    exch_view.schema_version = FULLMAG_FEM_MODAL_EXCHANGE_MATERIAL_VIEW_SCHEMA;
    exch_view.material_kind = FULLMAG_FEM_MODAL_EXCHANGE_MATERIAL_KIND_AEX;
    exch_view.exchange_stiffness_j_per_m = a_ex;

    FullmagFemModalSharedDomainPayload payload{};
    payload.abi_version = FULLMAG_FEM_FREQUENCY_DOMAIN_ABI_VERSION;
    payload.struct_size = sizeof(payload);
    payload.mesh = &mesh_desc;
    payload.equilibrium_m0_xyz = m0_xyz.data();
    payload.equilibrium_m0_xyz_count = m0_xyz.size();
    payload.saturation_magnetisation_a_per_m = ms_node.data();
    payload.saturation_magnetisation_count = ms_node.size();
    payload.uniform_saturation_magnetisation_a_per_m = ms0;
    payload.gamma0_m_per_a_s = kGamma0;
    payload.scalar_reduced_node = scalar_classes.data();
    payload.scalar_reduced_node_count = n_nodes;
    payload.magnetic_reduced_node = magnetic_classes.data();
    payload.magnetic_reduced_node_count = n_mag;
    payload.boundary_kind = "robin";
    payload.robin_beta = 1.0 / (1.5 * a);
    payload.boundary_marker = 10u;
    payload.equilibrium_digest = kDummySha;
    payload.mesh_certificate_digest = kDummySha;
    payload.mesh_certificate_schema = "periodic_mesh_certificate.v6";
    payload.linearization_state_digest = kDummySha;
    payload.linearization_m0_xyz = m0_xyz.data();
    payload.linearization_m0_xyz_count = m0_xyz.size();
    payload.linearization_h_eff0_xyz = h_eff0_xyz.data();
    payload.linearization_h_eff0_xyz_count = h_eff0_xyz.size();
    payload.linearization_h_demag0_xyz = h_demag0_xyz.data();
    payload.linearization_h_demag0_xyz_count = h_demag0_xyz.size();
    payload.linearization_phi0 = zeros_n.data();
    payload.linearization_phi0_count = zeros_n.size();
    payload.equilibrium_id = "equilibrium_artifact.v7:nodal-ms-fd";
    payload.mesh_snapshot_id = kDummySha;
    payload.material_snapshot_id = kDummySha;
    payload.physics_snapshot_id = kDummySha;
    payload.boundary_snapshot_id = kDummySha;
    payload.producer_run_id = "test:nodal-ms-fd";
    payload.equilibrium_content_sha256 = kDummySha;
    payload.demag_model = "poisson_robin";
    payload.m0_norm_tolerance = 1.0e-8;
    payload.boundary_gauge_digest = kDummySha;
    payload.bias_field_sample_id = "bias:0";
    payload.bias_field_sample_signature = kDummySha;
    payload.magnetic_part_identity = "magnetic:fd";
    payload.airbox_part_identity = "airbox:fd";
    payload.mesh_generation_identity = kGenId;
    payload.canonical_preimage = preimage.canonical_preimage.c_str();
    payload.canonical_preimage_len = preimage.canonical_preimage.size();
    payload.canonical_preimage_sha256 = preimage.canonical_preimage_sha256;
    payload.magnetic_class_digest_sha256 = preimage.magnetic_class_digest_sha256;
    payload.scalar_class_digest_sha256 = preimage.scalar_class_digest_sha256;
    payload.certificate_binding_status = FULLMAG_FEM_MODAL_CERTIFICATE_BINDING_ACCEPTED;
    payload.certificate_binding_reason = "none";
    payload.certificate_binding_v6 = &cert;
    payload.linearization_descriptor = &lin;
    payload.exchange_material_view = &exch_view;
    payload.acceptance_criterion = "torque";
    payload.acceptance_metric_kind = "max_torque_apm";
    payload.acceptance_unit = "A/m";
    payload.acceptance_metric_value = rel_stats.max_torque_Apm;
    payload.acceptance_threshold = std::max(1.0e-4, rel_stats.max_torque_Apm * 10.0);
    payload.acceptance_certificate_sha256 = kAccSha;

    std::string map_digest;
    char map_err[256]{};
    check(fd::compute_modal_shared_domain_map_binding_digest(
              payload, accepted, n_mag, map_digest, map_err) == fd::FrequencyDomainStatus::ok,
          map_err);
    payload.mesh_certificate_map_binding_digest = map_digest.c_str();

    FullmagFemModalMtjExtensionV1 ext_lumped{};
    ext_lumped.prefix.abi_version = FULLMAG_MTJ_ABI_V1;
    ext_lumped.prefix.struct_version = FULLMAG_MTJ_STRUCT_VERSION_V1;
    ext_lumped.prefix.struct_size = sizeof(ext_lumped);
    ext_lumped.mtj_flags = FULLMAG_FEM_MODAL_MTJ_FLAG_LUMPED_MASS;
    ext_lumped.schema_version = FULLMAG_FEM_MODAL_MTJ_EXTENSION_V1_SCHEMA;
    ext_lumped.mtj_extension_digest =
        "sha256:6666666666666666666666666666666666666666666666666666666666666666";

    fd::PoissonAirboxSharedDomainAssemblyResult asm_res{};
    check(fd::assemble_poisson_airbox_shared_domain_payload(
              payload, &asm_res, nullptr, 0u, nullptr, nullptr, true, &ext_lumped) ==
              fd::FrequencyDomainStatus::ok,
          asm_res.error_message);
    check(asm_res.q_dof_count == 2u * n_mag && asm_res.phi_dof_count == n_nodes,
          "nodal Ms (2,1,1,1) DOF count mismatch");

    auto csr_matvec = [](const fd::PoissonAirboxSharedDomainCsrMatrix &mat,
                         const std::vector<double> &x) {
        std::vector<double> y(static_cast<std::size_t>(mat.row_count), 0.0);
        for (std::uint64_t r = 0u; r < mat.row_count; ++r) {
            for (std::uint32_t k = mat.row_offsets[r]; k < mat.row_offsets[r + 1u]; ++k) {
                y[r] += mat.values[k] * x[mat.column_indices[k]];
            }
        }
        return y;
    };
    auto solve_dense_linear = [](std::vector<double> A, std::vector<double> b, std::size_t dim) {
        for (std::size_t col = 0; col < dim; ++col) {
            std::size_t piv = col;
            double best = std::abs(A[col * dim + col]);
            for (std::size_t row = col + 1u; row < dim; ++row) {
                const double cand = std::abs(A[row * dim + col]);
                if (cand > best) {
                    best = cand;
                    piv = row;
                }
            }
            check(best > 0.0, "singular Poisson matrix in nodal Ms FD test");
            if (piv != col) {
                for (std::size_t c = col; c < dim; ++c) {
                    std::swap(A[col * dim + c], A[piv * dim + c]);
                }
                std::swap(b[col], b[piv]);
            }
            const double inv = 1.0 / A[col * dim + col];
            for (std::size_t row = col + 1u; row < dim; ++row) {
                const double factor = A[row * dim + col] * inv;
                if (factor == 0.0) {
                    continue;
                }
                for (std::size_t c = col; c < dim; ++c) {
                    A[row * dim + c] -= factor * A[col * dim + c];
                }
                b[row] -= factor * b[col];
            }
        }
        std::vector<double> x(dim, 0.0);
        for (std::size_t idx = dim; idx-- > 0;) {
            double rhs = b[idx];
            for (std::size_t c = idx + 1u; c < dim; ++c) {
                rhs -= A[idx * dim + c] * x[c];
            }
            x[idx] = rhs / A[idx * dim + idx];
        }
        return x;
    };

    const std::size_t phi_dim = static_cast<std::size_t>(asm_res.phi_dof_count);
    std::vector<double> a_phiphi_dense(phi_dim * phi_dim, 0.0);
    for (std::uint64_t r = 0u; r < asm_res.p.row_count; ++r) {
        for (std::uint32_t k = asm_res.p.row_offsets[r];
             k < asm_res.p.row_offsets[r + 1u]; ++k) {
            a_phiphi_dense[static_cast<std::size_t>(r) * phi_dim +
                           asm_res.p.column_indices[k]] += asm_res.p.values[k];
        }
    }

    // Check k0_demag_probe quadratic potential vs magnetic energy parity on inhomogeneous Ms=(2,1,1,1).
    {
        const auto &probe = asm_res.k0_demag_probe;
        const std::vector<double> minus_rhs = csr_matvec(asm_res.a_phiq, probe.q_global_y);
        std::vector<double> rhs(phi_dim, 0.0);
        for (std::size_t i = 0; i < phi_dim; ++i) {
            rhs[i] = -minus_rhs[i];
        }
        const std::vector<double> phi_probe = solve_dense_linear(a_phiphi_dense, rhs, phi_dim);
        const std::vector<double> p_phi = csr_matvec(asm_res.p, phi_probe);
        const std::vector<double> aq_phi = csr_matvec(asm_res.a_qphi, phi_probe);
        double pot_e = 0.0;
        double mag_e = 0.0;
        for (std::size_t i = 0; i < phi_dim; ++i) {
            pot_e += 0.5 * kMu0 * phi_probe[i] * p_phi[i];
        }
        for (std::size_t i = 0; i < probe.q_global_y.size(); ++i) {
            mag_e += 0.5 * probe.q_global_y[i] * aq_phi[i];
        }
        check_rel(pot_e, mag_e, 1.0e-12, 1.0e-30, "k0_demag_probe energy form on inhomogeneous (2,1,1,1) Ms");
    }

    // Full coupled equation Jacobian check:
    // (A_qq q + A_qphi delta_phi) vs central FD of TD force at m0 +/- eps * T * q.
    const std::vector<double> q = {0.7, -0.4, 0.3, 0.9, -0.5, 0.6, -0.8, 0.2};
    std::vector<double> dq_xyz(3u * n_nodes, 0.0);
    for (std::uint32_t i = 0u; i < n_mag; ++i) {
        const double *e1 = &frames_xyz[6u * i + 0u];
        const double *e2 = &frames_xyz[6u * i + 3u];
        for (int c = 0; c < 3; ++c) {
            dq_xyz[3u * i + c] = q[2u * i + 0u] * e1[c] + q[2u * i + 1u] * e2[c];
        }
    }

    std::vector<double> td_dh(3u * n_nodes, 0.0);
    std::vector<double> td_dphi(n_nodes, 0.0);
    check(fullmag_fem_backend_apply_demag_tangent_with_potential_f64(
              td, dq_xyz.data(), dq_xyz.size(),
              td_dh.data(), td_dh.size(),
              td_dphi.data(), td_dphi.size()) == FULLMAG_FEM_OK,
          "TD demag tangent with potential failed");

    const std::vector<double> neg_a_phiq_q = csr_matvec(asm_res.a_phiq, q);
    std::vector<double> phi_rhs(phi_dim, 0.0);
    for (std::size_t i = 0; i < phi_dim; ++i) {
        phi_rhs[i] = -neg_a_phiq_q[i];
    }
    const std::vector<double> modal_dphi = solve_dense_linear(a_phiphi_dense, phi_rhs, phi_dim);
    for (std::uint32_t i = 0u; i < n_mag; ++i) {
        check_rel(modal_dphi[i], td_dphi[i], 1.0e-8, 1.0e-30, "nodal Ms=(2,1,1,1) delta_phi parity vs TD");
    }

    // Verify CSR adjoint symmetry A_qphi == -mu0 * A_phiq^T explicitly.
    {
        std::vector<double> a_qphi_dense(static_cast<std::size_t>(asm_res.q_dof_count) * phi_dim, 0.0);
        for (std::uint64_t r = 0u; r < asm_res.a_qphi.row_count; ++r) {
            for (std::uint32_t k = asm_res.a_qphi.row_offsets[r]; k < asm_res.a_qphi.row_offsets[r + 1u]; ++k) {
                a_qphi_dense[static_cast<std::size_t>(r) * phi_dim + asm_res.a_qphi.column_indices[k]] +=
                    asm_res.a_qphi.values[k];
            }
        }
        std::vector<double> minus_mu0_aphiq_t(static_cast<std::size_t>(asm_res.q_dof_count) * phi_dim, 0.0);
        for (std::uint64_t r = 0u; r < asm_res.a_phiq.row_count; ++r) {
            for (std::uint32_t k = asm_res.a_phiq.row_offsets[r]; k < asm_res.a_phiq.row_offsets[r + 1u]; ++k) {
                const std::uint32_t c = asm_res.a_phiq.column_indices[k];
                minus_mu0_aphiq_t[static_cast<std::size_t>(c) * phi_dim + static_cast<std::size_t>(r)] +=
                    -kMu0 * asm_res.a_phiq.values[k];
            }
        }
        for (std::size_t idx = 0; idx < a_qphi_dense.size(); ++idx) {
            check_rel(a_qphi_dense[idx], minus_mu0_aphiq_t[idx], 1.0e-12, 1.0e-30,
                      "nodal Ms=(2,1,1,1) A_qphi == -mu0 * A_phiq^T adjoint symmetry");
        }
    }

    const double eps = 1.0e-6;
    auto eval_td_non_demag_h = [&](double sign) {
        std::vector<double> m_pert = m0_xyz;
        for (std::uint32_t i = 0u; i < n_mag; ++i) {
            for (int c = 0; c < 3; ++c) {
                m_pert[3u * i + c] += sign * eps * dq_xyz[3u * i + c];
            }
            const double mn = std::sqrt(dot3(&m_pert[3u * i], &m_pert[3u * i]));
            for (int c = 0; c < 3; ++c) {
                m_pert[3u * i + c] /= mn;
            }
        }
        check(fullmag_fem_backend_upload_magnetization_f64(td, m_pert.data(), m_pert.size()) == FULLMAG_FEM_OK,
              "TD upload_magnetization failed");
        std::vector<double> h_eff_out(3u * n_nodes, 0.0);
        std::vector<double> h_demag_out(3u * n_nodes, 0.0);
        check(fullmag_fem_backend_copy_linearization_field_f64(
                  td, FULLMAG_FEM_OBSERVABLE_H_EFF, h_eff_out.data(), h_eff_out.size()) == FULLMAG_FEM_OK,
              "TD copy perturbed H_eff failed");
        check(fullmag_fem_backend_copy_linearization_field_f64(
                  td, FULLMAG_FEM_OBSERVABLE_H_DEMAG, h_demag_out.data(), h_demag_out.size()) == FULLMAG_FEM_OK,
              "TD copy perturbed H_demag failed");
        std::vector<double> h_non_demag(3u * n_nodes, 0.0);
        for (std::size_t idx = 0; idx < h_non_demag.size(); ++idx) {
            h_non_demag[idx] = h_eff_out[idx] - h_demag_out[idx];
        }
        return h_non_demag;
    };
    const std::vector<double> h_plus = eval_td_non_demag_h(+1.0);
    const std::vector<double> h_minus = eval_td_non_demag_h(-1.0);

    const std::vector<double> aqq_q = csr_matvec(asm_res.a_qq, q);
    for (std::uint32_t i = 0u; i < n_mag; ++i) {
        const double w_i = ms_node[i] * v_node_lumped;
        const double *m = &m0_xyz[3u * i];
        const double *h0 = &h_eff0_xyz[3u * i];
        const double m_dot_h0 = dot3(m, h0);
        double dh_non_demag[3] = {
            (h_plus[3u * i + 0u] - h_minus[3u * i + 0u]) / (2.0 * eps),
            (h_plus[3u * i + 1u] - h_minus[3u * i + 1u]) / (2.0 * eps),
            (h_plus[3u * i + 2u] - h_minus[3u * i + 2u]) / (2.0 * eps),
        };
        for (int comp = 0; comp < 2; ++comp) {
            const double *e = &frames_xyz[6u * i + 3u * comp];
            const std::size_t dof = static_cast<std::size_t>(2u * i + comp);
            const double modal_val = aqq_q[dof];
            const double fd_val = -kMu0 * w_i * dot3(e, dh_non_demag) + kMu0 * w_i * m_dot_h0 * q[dof];
            check_rel(modal_val, fd_val, 1.0e-6, 1.0e-30,
                      "inhomogeneous nodal Ms=(2,1,1,1) A_qq + curvature vs TD FD");
        }
    }

    fullmag_fem_backend_destroy(td);
    std::printf("[PASS] inhomogeneous nodal Ms=(2,1,1,1) delta_phi, adjoint symmetry & A_qq FD parity (<1e-6)\n");
}

void test_dg0_touching_ms_full_equation_jacobian_fd()
{
    // 3x3x3 mixed-P1 cube grid with TWO touching interior magnetic tets
    // (p=0: nodes {0,1,2,3} with Ms=2*ms0, p=1: nodes {0,1,4,3} with Ms=ms0),
    // verifying full coupled (A_qq q + A_qphi delta_phi) vs TD full H_eff central FD.
    const double a = 5.0e-9;
    const double ms0 = 8.0e5;
    const double a_ex = 13.0e-12;
    const double v_tet = (a * a * a) / 6.0;

    const Cube3x3x3MixedP1Fixture fx =
        build_cube_3x3x3_mixed_p1_fixture(a, ms0, a_ex, true);
    const std::uint32_t n_nodes = fx.n_nodes;
    const std::uint32_t n_mag = fx.n_mag;
    const fullmag_fem_mesh_desc mesh_desc = fx.mesh_desc();
    const std::vector<double> &dg0_ms = fx.dg0_ms;
    const std::vector<double> &dg0_a_ex = fx.dg0_a_ex;

    const std::vector<double> ms_uniform(n_nodes, ms0);
    std::vector<double> m_init(3u * n_nodes, 0.0);
    for (std::uint32_t i = 0u; i < n_nodes; ++i) {
        m_init[3u * i + 0u] = 1.0;
    }
    // Exact lumped moment weights w_i = sum_{e ni i} Ms_e V_e / 4:
    // nodes {0,1,3} shared by tet0 (2*ms0) & tet1 (1*ms0); node 2 in tet0 only; node 4 in tet1 only.
    const double w_dg0_expected[5] = {
        3.0 * ms0 * (0.25 * v_tet),
        3.0 * ms0 * (0.25 * v_tet),
        2.0 * ms0 * (0.25 * v_tet),
        3.0 * ms0 * (0.25 * v_tet),
        1.0 * ms0 * (0.25 * v_tet),
    };

    fullmag_fem_plan_desc plan{};
    plan.mesh = mesh_desc;
    plan.material = {ms0, a_ex, 0.05, kGamma0};
    plan.fe_order = 1u;
    plan.hmax = a;
    plan.precision = FULLMAG_FEM_PRECISION_DOUBLE;
    plan.integrator = FULLMAG_FEM_INTEGRATOR_RK4;
    plan.enable_exchange = 1;
    plan.enable_demag = 1;
    plan.has_external_field = 1;
    plan.external_field_am[0] = 4.0e4;
    plan.external_field_am[1] = 1.5e4;
    plan.external_field_am[2] = 2.0e4;
    plan.demag_solver = {FULLMAG_FEM_LINEAR_SOLVER_CG, FULLMAG_FEM_PRECONDITIONER_NONE, 1.0e-12, 0, 0.0, 500, 0};
    plan.demag_realization = FULLMAG_FEM_DEMAG_AIRBOX_ROBIN;
    plan.poisson_boundary_marker = 10;
    plan.robin_beta_mode = 1;
    plan.robin_beta_factor = 1.0;
    plan.initial_magnetization_xyz = m_init.data();
    plan.initial_magnetization_len = m_init.size();
    plan.dt_seconds = 1.0e-13;
    plan.ms_element_field = dg0_ms.data();
    plan.ms_element_field_len = dg0_ms.size();
    plan.a_element_field = dg0_a_ex.data();
    plan.a_element_field_len = dg0_a_ex.size();
    plan.use_consistent_mass = 0;
    plan.mfem_device_string = "cpu";
    plan.eager_initial_effective_field = 1;

    fullmag_fem_backend *td = fullmag_fem_backend_create(&plan);
    check(td != nullptr, fullmag_fem_backend_last_error(nullptr));
    fullmag_fem_step_stats rel_stats{};
    for (int step = 0; step < 1500; ++step) {
        if (fullmag_fem_backend_relax_step(td, FULLMAG_FEM_RELAX_PROJECTED_GRADIENT_BB, &rel_stats) != FULLMAG_FEM_OK) {
            check(false, fullmag_fem_backend_last_error(td));
        }
        if (rel_stats.max_torque_Apm <= 1.0e-2) {
            break;
        }
    }
    check(rel_stats.max_torque_Apm <= 1.0e-2, "DG0 touching Ms relaxation must converge to <= 1e-2 A/m");
    check(rel_stats.demag_potential_order == 1u, "DG0 touching Ms mixed-P1 TD must use P1 demag potential");

    std::vector<double> m0_xyz(3u * n_nodes, 0.0);
    std::vector<double> h_eff0_xyz(3u * n_nodes, 0.0);
    std::vector<double> h_demag0_xyz(3u * n_nodes, 0.0);
    std::vector<double> zeros_n(n_nodes, 0.0);
    std::vector<double> h_ext0_xyz(3u * n_nodes, 0.0);
    for (std::uint32_t i = 0u; i < n_nodes; ++i) {
        h_ext0_xyz[3u * i + 0u] = plan.external_field_am[0];
        h_ext0_xyz[3u * i + 1u] = plan.external_field_am[1];
        h_ext0_xyz[3u * i + 2u] = plan.external_field_am[2];
    }
    check(fullmag_fem_backend_copy_field_f64(td, FULLMAG_FEM_OBSERVABLE_M, m0_xyz.data(), m0_xyz.size()) == FULLMAG_FEM_OK, "copy m0");
    check(fullmag_fem_backend_copy_linearization_field_f64(td, FULLMAG_FEM_OBSERVABLE_H_EFF, h_eff0_xyz.data(), h_eff0_xyz.size()) == FULLMAG_FEM_OK, "copy h_eff0");
    check(fullmag_fem_backend_copy_linearization_field_f64(td, FULLMAG_FEM_OBSERVABLE_H_DEMAG, h_demag0_xyz.data(), h_demag0_xyz.size()) == FULLMAG_FEM_OK, "copy h_demag0");

    std::vector<double> frames_xyz(6u * n_nodes, 0.0);
    auto dot3 = [](const double *u, const double *v) {
        return u[0] * v[0] + u[1] * v[1] + u[2] * v[2];
    };
    for (std::uint32_t i = 0u; i < n_nodes; ++i) {
        double *m = &m0_xyz[3u * i];
        const double mn = std::sqrt(dot3(m, m));
        if (i < n_mag) {
            check(mn > 0.5, "DG0 magnetic equilibrium m0 must be unit-normalized");
        }
        if (i >= n_mag && mn < 0.5) {
            m[0] = 1.0;
            m[1] = 0.0;
            m[2] = 0.0;
        } else {
            m[0] /= mn; m[1] /= mn; m[2] /= mn;
        }
        double ref[3] = {std::abs(m[0]) < 0.8 ? 1.0 : 0.0, std::abs(m[0]) < 0.8 ? 0.0 : 1.0, 0.0};
        const double proj = dot3(ref, m);
        double e1[3] = {ref[0] - proj * m[0], ref[1] - proj * m[1], ref[2] - proj * m[2]};
        const double e1n = std::sqrt(dot3(e1, e1));
        e1[0] /= e1n; e1[1] /= e1n; e1[2] /= e1n;
        double e2[3] = {
            m[1] * e1[2] - m[2] * e1[1],
            m[2] * e1[0] - m[0] * e1[2],
            m[0] * e1[1] - m[1] * e1[0],
        };
        for (int c = 0; c < 3; ++c) {
            frames_xyz[6u * i + c] = e1[c];
            frames_xyz[6u * i + 3u + c] = e2[c];
        }
    }

    std::vector<std::uint32_t> scalar_classes(n_nodes);
    std::vector<std::uint32_t> magnetic_classes(n_nodes, std::numeric_limits<std::uint32_t>::max());
    for (std::uint32_t i = 0u; i < n_nodes; ++i) {
        scalar_classes[i] = i;
        if (i < n_mag) {
            magnetic_classes[i] = i;
        }
    }
    std::vector<std::uint32_t> mag_region_ids(n_mag, 1u);
    std::vector<std::uint32_t> mag_axis_masks(n_mag, 0u);
    std::vector<std::uint32_t> scl_region_ids(n_nodes, 2u);
    std::vector<std::uint32_t> scl_axis_masks(n_nodes, 0u);
    std::vector<FullmagFemModalCertificateV6RegionRole> mag_roles = {{1u, 1u}};
    std::vector<FullmagFemModalCertificateV6RegionRole> scl_roles = {{2u, 2u}};

    static constexpr const char *kMagTopo =
        "sha256:4141414141414141414141414141414141414141414141414141414141414141";
    static constexpr const char *kAirTopo =
        "sha256:4242424242424242424242424242424242424242424242424242424242424242";
    static constexpr const char *kGenId = "mesh-generation:dg0-touching-fd-v1";
    static constexpr const char *kDummySha =
        "sha256:1111111111111111111111111111111111111111111111111111111111111111";
    static constexpr const char *kAccSha =
        "sha256:2222222222222222222222222222222222222222222222222222222222222222";

    auto make_view = [&](std::uint32_t vk, std::uint32_t pr, const char *pid, const char *tfp,
                         std::uint64_t cnt, const std::uint32_t *rids, const std::uint32_t *amasks,
                         const FullmagFemModalCertificateV6RegionRole *roles) {
        FullmagFemModalCertificateV6View v{};
        v.view_kind = vk; v.part_role = pr; v.part_identity = pid; v.topology_fingerprint = tfp;
        v.node_count = cnt; v.region_ids = rids; v.boundary_axis_masks = amasks;
        v.region_roles = roles; v.region_role_count = 1u; v.require_complete_closure = 1u;
        return v;
    };
    FullmagFemModalCertificateV6BindingRequest cert{};
    cert.schema_version = "periodic_mesh_certificate.v6";
    cert.mesh_magnetic = make_view(1u, 1u, "magnetic:dg0fd", kMagTopo, n_mag, mag_region_ids.data(), mag_axis_masks.data(), mag_roles.data());
    cert.payload_magnetic = make_view(2u, 1u, "magnetic:dg0fd", kMagTopo, n_mag, mag_region_ids.data(), mag_axis_masks.data(), mag_roles.data());
    cert.mesh_scalar = make_view(1u, 2u, "airbox:dg0fd", kAirTopo, n_nodes, scl_region_ids.data(), scl_axis_masks.data(), scl_roles.data());
    cert.payload_scalar = make_view(2u, 2u, "airbox:dg0fd", kAirTopo, n_nodes, scl_region_ids.data(), scl_axis_masks.data(), scl_roles.data());
    auto to_cpp_view = [&](const FullmagFemModalCertificateV6View &src) {
        fd::MeshSymmetryCertificateV6View out{};
        out.schema_version = cert.schema_version;
        out.view_kind = static_cast<fd::MeshSymmetryCertificateV6ViewKind>(src.view_kind);
        out.part_role = static_cast<fd::MeshSymmetryCertificatePartRole>(src.part_role);
        out.part_identity = src.part_identity; out.topology_fingerprint = src.topology_fingerprint;
        out.node_count = src.node_count; out.region_ids = src.region_ids; out.boundary_axis_masks = src.boundary_axis_masks;
        out.region_roles = reinterpret_cast<const fd::MeshSymmetryCertificateRegionRole *>(src.region_roles);
        out.region_role_count = src.region_role_count; out.require_complete_closure = true;
        out.expected_class_ids = src.expected_class_ids; out.expected_class_id_count = src.expected_class_id_count;
        out.expected_class_digests = reinterpret_cast<const fd::MeshSymmetryCertificateV6ClassDigest *>(src.expected_class_digests);
        out.expected_class_digest_count = src.expected_class_digest_count;
        return out;
    };
    fd::MeshSymmetryCertificateV6BindingRequest boot{};
    boot.schema_version = cert.schema_version; boot.mesh_generation_identity = kGenId;
    boot.mesh_magnetic = to_cpp_view(cert.mesh_magnetic); boot.payload_magnetic = to_cpp_view(cert.payload_magnetic);
    boot.mesh_scalar = to_cpp_view(cert.mesh_scalar); boot.payload_scalar = to_cpp_view(cert.payload_scalar);
    boot.payload_binding_digest = "sha256:0000000000000000000000000000000000000000000000000000000000000000";
    fd::MeshSymmetryCertificateV6Binding boot_res{};
    (void)fd::verify_mesh_symmetry_certificate_v6(boot, boot_res);
    std::vector<std::uint64_t> mag_eids = boot_res.magnetic_canonical_class_ids;
    std::vector<std::uint64_t> scl_eids = boot_res.scalar_canonical_class_ids;
    std::vector<std::string> mag_dstrs = boot_res.magnetic_class_digests;
    std::vector<std::string> scl_dstrs = boot_res.scalar_class_digests;
    std::vector<FullmagFemModalCertificateV6ClassDigest> mag_digs, scl_digs;
    for (std::size_t i = 0; i < mag_dstrs.size(); ++i) mag_digs.push_back({mag_eids[i], 1u, mag_dstrs[i].c_str()});
    for (std::size_t i = 0; i < scl_dstrs.size(); ++i) scl_digs.push_back({scl_eids[i], 1u, scl_dstrs[i].c_str()});
    cert.payload_magnetic.expected_class_ids = mag_eids.data(); cert.payload_magnetic.expected_class_id_count = mag_eids.size();
    cert.payload_magnetic.expected_class_digests = mag_digs.data(); cert.payload_magnetic.expected_class_digest_count = mag_digs.size();
    cert.payload_scalar.expected_class_ids = scl_eids.data(); cert.payload_scalar.expected_class_id_count = scl_eids.size();
    cert.payload_scalar.expected_class_digests = scl_digs.data(); cert.payload_scalar.expected_class_digest_count = scl_digs.size();
    boot.payload_magnetic = to_cpp_view(cert.payload_magnetic); boot.payload_scalar = to_cpp_view(cert.payload_scalar);
    fd::MeshSymmetryCertificateV6Binding preimage{};
    (void)fd::verify_mesh_symmetry_certificate_v6(boot, preimage);
    boot.payload_binding_digest = preimage.canonical_preimage_sha256;
    fd::MeshSymmetryCertificateV6Binding accepted{};
    check(fd::verify_mesh_symmetry_certificate_v6(boot, accepted) == fd::FrequencyDomainStatus::ok && accepted.accepted,
          accepted.rejection_reason);

    FullmagFemModalLinearizationDescriptor lin{};
    lin.abi_version = FULLMAG_FEM_MODAL_LINEARIZATION_DESCRIPTOR_V1_ABI_VERSION;
    lin.struct_size = sizeof(lin); lin.schema_version = FULLMAG_FEM_MODAL_LINEARIZATION_DESCRIPTOR_SCHEMA;
    lin.node_count = n_nodes; lin.tangent_dof_count = 2u * n_nodes;
    lin.coordinate_unit = "m"; lin.magnetisation_unit = "A/m"; lin.time_unit = "s";
    lin.frequency_unit = "Hz"; lin.angular_frequency_unit = "rad/s";
    lin.linearization_state_digest = kDummySha; lin.equilibrium_digest = kDummySha;
    lin.exchange_term_digest = kDummySha; lin.field_term_digest = kDummySha; lin.demag_term_digest = kDummySha;
    lin.operator_input_digest = kDummySha; lin.demag_provider_signature = kDummySha;
    lin.term_presence_mask = FULLMAG_FEM_MODAL_LINEARIZATION_TERM_EXCHANGE |
        FULLMAG_FEM_MODAL_LINEARIZATION_TERM_FIELD | FULLMAG_FEM_MODAL_LINEARIZATION_TERM_DEMAG;
    lin.tangent_frame_xyz = frames_xyz.data(); lin.tangent_frame_xyz_count = frames_xyz.size();
    lin.equilibrium_m0_xyz = m0_xyz.data(); lin.equilibrium_m0_xyz_count = m0_xyz.size();
    lin.effective_field_h_eff0_xyz = h_eff0_xyz.data(); lin.effective_field_h_eff0_xyz_count = h_eff0_xyz.size();
    lin.external_field_h_ext0_xyz = h_ext0_xyz.data(); lin.external_field_h_ext0_xyz_count = h_ext0_xyz.size();
    lin.alpha_per_node = zeros_n.data(); lin.alpha_per_node_count = zeros_n.size();
    lin.saturation_magnetisation_a_per_m = ms_uniform.data(); lin.saturation_magnetisation_count = ms_uniform.size();
    lin.uniform_saturation_magnetisation_a_per_m = ms0;

    FullmagFemModalExchangeMaterialView exch_view{};
    exch_view.abi_version = FULLMAG_FEM_MODAL_EXCHANGE_MATERIAL_VIEW_V1_ABI_VERSION;
    exch_view.struct_size = sizeof(exch_view); exch_view.schema_version = FULLMAG_FEM_MODAL_EXCHANGE_MATERIAL_VIEW_SCHEMA;
    exch_view.material_kind = FULLMAG_FEM_MODAL_EXCHANGE_MATERIAL_KIND_AEX; exch_view.exchange_stiffness_j_per_m = a_ex;

    FullmagFemModalSharedDomainPayload payload{};
    payload.abi_version = FULLMAG_FEM_FREQUENCY_DOMAIN_ABI_VERSION;
    payload.struct_size = sizeof(payload); payload.mesh = &mesh_desc;
    payload.equilibrium_m0_xyz = m0_xyz.data(); payload.equilibrium_m0_xyz_count = m0_xyz.size();
    payload.saturation_magnetisation_a_per_m = ms_uniform.data(); payload.saturation_magnetisation_count = ms_uniform.size();
    payload.uniform_saturation_magnetisation_a_per_m = ms0; payload.gamma0_m_per_a_s = kGamma0;
    payload.scalar_reduced_node = scalar_classes.data(); payload.scalar_reduced_node_count = n_nodes;
    payload.magnetic_reduced_node = magnetic_classes.data(); payload.magnetic_reduced_node_count = n_mag;
    payload.boundary_kind = "robin"; payload.robin_beta = 1.0 / (1.5 * a); payload.boundary_marker = 10u;
    payload.equilibrium_digest = kDummySha; payload.mesh_certificate_digest = kDummySha;
    payload.mesh_certificate_schema = "periodic_mesh_certificate.v6"; payload.linearization_state_digest = kDummySha;
    payload.linearization_m0_xyz = m0_xyz.data(); payload.linearization_m0_xyz_count = m0_xyz.size();
    payload.linearization_h_eff0_xyz = h_eff0_xyz.data(); payload.linearization_h_eff0_xyz_count = h_eff0_xyz.size();
    payload.linearization_h_demag0_xyz = h_demag0_xyz.data(); payload.linearization_h_demag0_xyz_count = h_demag0_xyz.size();
    payload.linearization_phi0 = zeros_n.data(); payload.linearization_phi0_count = zeros_n.size();
    payload.equilibrium_id = "equilibrium_artifact.v7:dg0-touching-fd";
    payload.mesh_snapshot_id = kDummySha; payload.material_snapshot_id = kDummySha;
    payload.physics_snapshot_id = kDummySha; payload.boundary_snapshot_id = kDummySha;
    payload.producer_run_id = "test:dg0-touching-fd"; payload.equilibrium_content_sha256 = kDummySha;
    payload.demag_model = "poisson_robin"; payload.m0_norm_tolerance = 1.0e-8;
    payload.boundary_gauge_digest = kDummySha; payload.bias_field_sample_id = "bias:0";
    payload.bias_field_sample_signature = kDummySha; payload.magnetic_part_identity = "magnetic:dg0fd";
    payload.airbox_part_identity = "airbox:dg0fd"; payload.mesh_generation_identity = kGenId;
    payload.canonical_preimage = preimage.canonical_preimage.c_str();
    payload.canonical_preimage_len = preimage.canonical_preimage.size();
    payload.canonical_preimage_sha256 = preimage.canonical_preimage_sha256;
    payload.magnetic_class_digest_sha256 = preimage.magnetic_class_digest_sha256;
    payload.scalar_class_digest_sha256 = preimage.scalar_class_digest_sha256;
    payload.certificate_binding_status = FULLMAG_FEM_MODAL_CERTIFICATE_BINDING_ACCEPTED;
    payload.certificate_binding_reason = "none"; payload.certificate_binding_v6 = &cert;
    payload.linearization_descriptor = &lin; payload.exchange_material_view = &exch_view;
    payload.acceptance_criterion = "torque"; payload.acceptance_metric_kind = "max_torque_apm";
    payload.acceptance_unit = "A/m"; payload.acceptance_metric_value = rel_stats.max_torque_Apm;
    payload.acceptance_threshold = std::max(1.0e-4, rel_stats.max_torque_Apm * 10.0);
    payload.acceptance_certificate_sha256 = kAccSha;

    std::string map_digest;
    char map_err[256]{};
    check(fd::compute_modal_shared_domain_map_binding_digest(
              payload, accepted, n_mag, map_digest, map_err) == fd::FrequencyDomainStatus::ok,
          map_err);
    payload.mesh_certificate_map_binding_digest = map_digest.c_str();

    FullmagFemModalDg0MaterialFieldV1 dg0{};
    dg0.prefix.abi_version = FULLMAG_MTJ_ABI_V1;
    dg0.prefix.struct_version = FULLMAG_MTJ_STRUCT_VERSION_V1;
    dg0.prefix.struct_size = sizeof(dg0);
    dg0.element_count = fx.cell_types.size();
    dg0.ms_per_element_a_per_m = dg0_ms.data();
    dg0.a_ex_per_element_j_per_m = dg0_a_ex.data();

    FullmagFemModalMtjExtensionV1 ext_dg0{};
    ext_dg0.prefix.abi_version = FULLMAG_MTJ_ABI_V1;
    ext_dg0.prefix.struct_version = FULLMAG_MTJ_STRUCT_VERSION_V1;
    ext_dg0.prefix.struct_size = sizeof(ext_dg0);
    ext_dg0.mtj_flags = FULLMAG_FEM_MODAL_MTJ_FLAG_LUMPED_MASS;
    ext_dg0.schema_version = FULLMAG_FEM_MODAL_MTJ_EXTENSION_V1_SCHEMA;
    ext_dg0.mtj_extension_digest = "sha256:7777777777777777777777777777777777777777777777777777777777777777";
    ext_dg0.dg0_materials = &dg0;

    fd::PoissonAirboxSharedDomainAssemblyResult asm_res{};
    check(fd::assemble_poisson_airbox_shared_domain_payload(
              payload, &asm_res, nullptr, 0u, nullptr, nullptr, true, &ext_dg0) ==
              fd::FrequencyDomainStatus::ok,
          asm_res.error_message);

    auto csr_matvec = [](const fd::PoissonAirboxSharedDomainCsrMatrix &mat, const std::vector<double> &x) {
        std::vector<double> y(static_cast<std::size_t>(mat.row_count), 0.0);
        for (std::uint64_t r = 0u; r < mat.row_count; ++r) {
            for (std::uint32_t k = mat.row_offsets[r]; k < mat.row_offsets[r + 1u]; ++k) {
                y[r] += mat.values[k] * x[mat.column_indices[k]];
            }
        }
        return y;
    };
    const std::size_t phi_dim = static_cast<std::size_t>(asm_res.phi_dof_count);
    std::vector<double> a_phiphi_dense(phi_dim * phi_dim, 0.0);
    for (std::uint64_t r = 0u; r < asm_res.p.row_count; ++r) {
        for (std::uint32_t k = asm_res.p.row_offsets[r]; k < asm_res.p.row_offsets[r + 1u]; ++k) {
            a_phiphi_dense[static_cast<std::size_t>(r) * phi_dim + asm_res.p.column_indices[k]] +=
                asm_res.p.values[k];
        }
    }
    auto solve_dense_linear = [](std::vector<double> A, std::vector<double> b, std::size_t dim) {
        for (std::size_t col = 0; col < dim; ++col) {
            std::size_t piv = col;
            double best = std::abs(A[col * dim + col]);
            for (std::size_t row = col + 1u; row < dim; ++row) {
                const double cand = std::abs(A[row * dim + col]);
                if (cand > best) { best = cand; piv = row; }
            }
            if (piv != col) {
                for (std::size_t c = col; c < dim; ++c) std::swap(A[col * dim + c], A[piv * dim + c]);
                std::swap(b[col], b[piv]);
            }
            const double inv = 1.0 / A[col * dim + col];
            for (std::size_t row = col + 1u; row < dim; ++row) {
                const double factor = A[row * dim + col] * inv;
                if (factor == 0.0) continue;
                for (std::size_t c = col; c < dim; ++c) A[row * dim + c] -= factor * A[col * dim + c];
                b[row] -= factor * b[col];
            }
        }
        std::vector<double> x(dim, 0.0);
        for (std::size_t idx = dim; idx-- > 0;) {
            double rhs = b[idx];
            for (std::size_t c = idx + 1u; c < dim; ++c) rhs -= A[idx * dim + c] * x[c];
            x[idx] = rhs / A[idx * dim + idx];
        }
        return x;
    };

    const std::vector<double> q = {0.7, -0.4, 0.3, 0.9, -0.5, 0.6, -0.8, 0.2, -0.3, 0.5};
    std::vector<double> dq_xyz(3u * n_nodes, 0.0);
    for (std::uint32_t i = 0u; i < n_mag; ++i) {
        const double *e1 = &frames_xyz[6u * i + 0u];
        const double *e2 = &frames_xyz[6u * i + 3u];
        for (int c = 0; c < 3; ++c) {
            dq_xyz[3u * i + c] = q[2u * i + 0u] * e1[c] + q[2u * i + 1u] * e2[c];
        }
    }
    const std::vector<double> neg_a_phiq_q = csr_matvec(asm_res.a_phiq, q);
    std::vector<double> phi_rhs(phi_dim, 0.0);
    for (std::size_t i = 0; i < phi_dim; ++i) phi_rhs[i] = -neg_a_phiq_q[i];
    const std::vector<double> modal_dphi = solve_dense_linear(a_phiphi_dense, phi_rhs, phi_dim);

    const double eps = 1.0e-6;
    auto eval_td_h_eff = [&](double sign) {
        std::vector<double> m_pert = m0_xyz;
        for (std::uint32_t i = 0u; i < n_mag; ++i) {
            for (int c = 0; c < 3; ++c) m_pert[3u * i + c] += sign * eps * dq_xyz[3u * i + c];
            const double mn = std::sqrt(dot3(&m_pert[3u * i], &m_pert[3u * i]));
            for (int c = 0; c < 3; ++c) m_pert[3u * i + c] /= mn;
        }
        check(fullmag_fem_backend_upload_magnetization_f64(td, m_pert.data(), m_pert.size()) == FULLMAG_FEM_OK,
              "DG0 TD upload_magnetization failed");
        std::vector<double> h_out(3u * n_nodes, 0.0);
        check(fullmag_fem_backend_copy_linearization_field_f64(
                  td, FULLMAG_FEM_OBSERVABLE_H_EFF, h_out.data(), h_out.size()) == FULLMAG_FEM_OK,
              "DG0 TD copy perturbed H_eff failed");
        return h_out;
    };
    const std::vector<double> h_plus = eval_td_h_eff(+1.0);
    const std::vector<double> h_minus = eval_td_h_eff(-1.0);

    const std::vector<double> aqq_q = csr_matvec(asm_res.a_qq, q);
    const std::vector<double> aqphi_phi = csr_matvec(asm_res.a_qphi, modal_dphi);
    for (std::uint32_t i = 0u; i < n_mag; ++i) {
        const double w_i = w_dg0_expected[i];
        const double *m = &m0_xyz[3u * i];
        const double *h0 = &h_eff0_xyz[3u * i];
        const double m_dot_h0 = dot3(m, h0);
        double dh[3] = {
            (h_plus[3u * i + 0u] - h_minus[3u * i + 0u]) / (2.0 * eps),
            (h_plus[3u * i + 1u] - h_minus[3u * i + 1u]) / (2.0 * eps),
            (h_plus[3u * i + 2u] - h_minus[3u * i + 2u]) / (2.0 * eps),
        };
        for (int comp = 0; comp < 2; ++comp) {
            const double *e = &frames_xyz[6u * i + 3u * comp];
            const std::size_t dof = static_cast<std::size_t>(2u * i + comp);
            const double modal_val = aqq_q[dof] + aqphi_phi[dof];
            const double fd_val = -kMu0 * w_i * dot3(e, dh) + kMu0 * w_i * m_dot_h0 * q[dof];
            check_rel(modal_val, fd_val, 1.0e-6, 1.0e-30,
                      "full-equation touching DG0 Ms=(2,1) Jacobian FD parity");
        }
    }

    fullmag_fem_backend_destroy(td);
    std::printf("[PASS] full-equation touching DG0 Ms=(2,1) Jacobian FD parity (<1e-6)\n");
}

} // namespace

int main()
{
    test_validation_guards();
    test_lumped_eb_hessian_gyro_skew_and_nonuniform_stt();
    test_pure_eb_and_consistent_mass_guards();
    test_inhomogeneous_nodal_ms_full_equation_jacobian_fd();
    test_dg0_touching_ms_full_equation_jacobian_fd();
    test_rkky_quadrature_contract();
    test_rkky_saf_and_dg0_analytical();
    test_exchange_bias_analytical();
    test_ipma_vcma_analytical();
    test_dl_stt_linewidth_and_threshold_analytical();
    std::printf("ALL MTJ FEM EIGEN ANALYTICAL TESTS PASSED\n");
    return 0;
}
#else
int main()
{
    if (const char *req = std::getenv("FULLMAG_REQUIRE_CUDA_TESTS");
        req != nullptr && std::strcmp(req, "1") == 0) {
        std::fprintf(stderr, "FAIL: FULLMAG_REQUIRE_CUDA_TESTS=1 requires FULLMAG_HAS_MFEM_STACK=1\n");
        return 1;
    }
    std::printf("SKIP: fem_eigen_mtj_analytical_test requires FULLMAG_HAS_MFEM_STACK=1\n");
    return 0;
}
#endif
