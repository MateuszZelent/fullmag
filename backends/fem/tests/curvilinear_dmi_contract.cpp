/*
 * curvilinear_dmi_contract.cpp - Variational, analytical, and CPU/GPU parity
 * tests for curvilinear spatially varying interfacial DMI on tet4 and prism6
 * FEM meshes.
 */

#include "context.hpp"
#include "cpu/mfem/interactions/dmi.hpp"
#include "cpu/mfem/interactions/dmi_interfacial.hpp"

#include <cmath>
#include <cstdio>
#include <cstdlib>
#include <string>
#include <vector>

#if defined(FULLMAG_HAS_MFEM_STACK) && FULLMAG_HAS_MFEM_STACK

#include "core/fem_material_runtime.hpp"
#include "cpu/mfem/runtime/mfem_context.hpp"
#include "fem_common.hpp"
#include "gpu/cuda/interactions/dmi/dmi_csr_operator.hpp"

#if defined(FULLMAG_HAS_CUDA_RUNTIME) && FULLMAG_HAS_CUDA_RUNTIME
#include "gpu/cuda/integrators/rk/rk_dmi_energy_reductions.hpp"
#include "gpu/cuda/integrators/rk/rk_dmi_fields.hpp"
#include "gpu/cuda/integrators/rk/rk_step_stats.hpp"
#include "gpu/cuda/state/gpu_state.hpp"
#include <cuda_runtime.h>
#endif

#include <algorithm>
#include <array>
#include <cstdint>
#include <map>

namespace {

using fullmag::fem::Context;
using fullmag::fem::FemMeshRuntimeState;
using fullmag::fem::GpuDmiCsrHostData;

void check(bool condition, const char *msg)
{
    if (!condition) {
        std::fprintf(stderr, "FAIL: %s\n", msg);
        std::exit(1);
    }
}

void check_ok(bool condition, const std::string &err, const char *context)
{
    if (!condition) {
        std::fprintf(stderr, "FAIL (%s): %s\n", context, err.c_str());
        std::exit(1);
    }
}

struct ScopedFemContext {
    Context ctx{};
    ~ScopedFemContext()
    {
#if defined(FULLMAG_HAS_CUDA_RUNTIME) && FULLMAG_HAS_CUDA_RUNTIME
        fullmag::fem::gpu_state_destroy(ctx.gpu_state.device);
#endif
        fullmag::fem::context_destroy_mfem(ctx);
    }
};

void populate_magnetic_masks(FemMeshRuntimeState &mesh)
{
    mesh.magnetic_element_mask.assign(mesh.n_elements, 0u);
    mesh.magnetic_node_mask.assign(mesh.n_nodes, 0u);
    for (uint32_t e = 0; e < mesh.n_elements; ++e) {
        const bool is_mag = mesh.cell_markers[e] != 0u;
        mesh.magnetic_element_mask[e] = is_mag ? 1u : 0u;
        if (is_mag) {
            for (uint32_t p = mesh.cell_offsets[e]; p < mesh.cell_offsets[e + 1u]; ++p) {
                mesh.magnetic_node_mask[mesh.cell_nodes[p]] = 1u;
            }
        }
    }
}

FemMeshRuntimeState make_tet4_box(int nx, int ny, int nz, double lx, double ly, double lz)
{
    FemMeshRuntimeState mesh{};
    const auto vid = [nx, ny](int ix, int iy, int iz) -> uint32_t {
        return static_cast<uint32_t>((iz * (ny + 1) + iy) * (nx + 1) + ix);
    };
    const int n_nodes = (nx + 1) * (ny + 1) * (nz + 1);
    mesh.n_nodes = static_cast<uint32_t>(n_nodes);
    mesh.nodes_xyz.resize(static_cast<size_t>(n_nodes) * 3u);
    for (int iz = 0; iz <= nz; ++iz) {
        for (int iy = 0; iy <= ny; ++iy) {
            for (int ix = 0; ix <= nx; ++ix) {
                const size_t base = static_cast<size_t>(vid(ix, iy, iz)) * 3u;
                mesh.nodes_xyz[base + 0u] = lx * static_cast<double>(ix) / static_cast<double>(nx);
                mesh.nodes_xyz[base + 1u] = ly * static_cast<double>(iy) / static_cast<double>(ny);
                mesh.nodes_xyz[base + 2u] = lz * static_cast<double>(iz) / static_cast<double>(nz);
            }
        }
    }
    mesh.cell_offsets.push_back(0u);
    for (int iz = 0; iz < nz; ++iz) {
        for (int iy = 0; iy < ny; ++iy) {
            for (int ix = 0; ix < nx; ++ix) {
                const uint32_t v000 = vid(ix, iy, iz);
                const uint32_t v100 = vid(ix + 1, iy, iz);
                const uint32_t v010 = vid(ix, iy + 1, iz);
                const uint32_t v110 = vid(ix + 1, iy + 1, iz);
                const uint32_t v001 = vid(ix, iy, iz + 1);
                const uint32_t v101 = vid(ix + 1, iy, iz + 1);
                const uint32_t v011 = vid(ix, iy + 1, iz + 1);
                const uint32_t v111 = vid(ix + 1, iy + 1, iz + 1);
                const uint32_t tets[6][4] = {
                    {v000, v100, v110, v111},
                    {v000, v110, v010, v111},
                    {v000, v010, v011, v111},
                    {v000, v011, v001, v111},
                    {v000, v001, v101, v111},
                    {v000, v101, v100, v111},
                };
                for (const auto &tet : tets) {
                    mesh.cell_types.push_back(FULLMAG_FEM_CELL_TET4);
                    mesh.cell_markers.push_back(1u);
                    for (uint32_t node : tet) {
                        mesh.cell_nodes.push_back(node);
                    }
                    mesh.cell_offsets.push_back(static_cast<uint32_t>(mesh.cell_nodes.size()));
                }
            }
        }
    }
    mesh.n_elements = static_cast<uint32_t>(mesh.cell_types.size());
    populate_magnetic_masks(mesh);
    return mesh;
}

FemMeshRuntimeState make_prism6_spherical_shell(
    double radius_m,
    double thickness_m,
    int n_theta,
    int n_phi)
{
    // Extruded spherical shell of prism6 elements built from a subdivided
    // latitude-longitude surface grid (poles collapsed cleanly to triangles,
    // mid-bands split into two triangles per quad).
    FemMeshRuntimeState mesh{};
    const double r_in = radius_m - 0.5 * thickness_m;
    const double r_out = radius_m + 0.5 * thickness_m;
    constexpr double kPi = 3.14159265358979323846;

    std::vector<std::array<double, 3>> unit_pts;
    // Index 0: north pole (0, 0, 1)
    unit_pts.push_back({0.0, 0.0, 1.0});
    for (int it = 1; it < n_theta; ++it) {
        const double theta = kPi * static_cast<double>(it) / static_cast<double>(n_theta);
        const double st = std::sin(theta);
        const double ct = std::cos(theta);
        for (int ip = 0; ip < n_phi; ++ip) {
            const double phi = 2.0 * kPi * static_cast<double>(ip) / static_cast<double>(n_phi);
            unit_pts.push_back({st * std::cos(phi), st * std::sin(phi), ct});
        }
    }
    // Last index: south pole (0, 0, -1)
    const uint32_t south_pole = static_cast<uint32_t>(unit_pts.size());
    unit_pts.push_back({0.0, 0.0, -1.0});

    const uint32_t n_surf = static_cast<uint32_t>(unit_pts.size());
    mesh.n_nodes = 2u * n_surf;
    mesh.nodes_xyz.resize(static_cast<size_t>(mesh.n_nodes) * 3u);
    for (uint32_t i = 0; i < n_surf; ++i) {
        const auto &u = unit_pts[i];
        mesh.nodes_xyz[static_cast<size_t>(i) * 3u + 0u] = r_in * u[0];
        mesh.nodes_xyz[static_cast<size_t>(i) * 3u + 1u] = r_in * u[1];
        mesh.nodes_xyz[static_cast<size_t>(i) * 3u + 2u] = r_in * u[2];
        mesh.nodes_xyz[static_cast<size_t>(n_surf + i) * 3u + 0u] = r_out * u[0];
        mesh.nodes_xyz[static_cast<size_t>(n_surf + i) * 3u + 1u] = r_out * u[1];
        mesh.nodes_xyz[static_cast<size_t>(n_surf + i) * 3u + 2u] = r_out * u[2];
    }

    auto ring_node = [n_phi](int it, int ip) -> uint32_t {
        return 1u + static_cast<uint32_t>((it - 1) * n_phi + (ip % n_phi));
    };

    mesh.cell_offsets.push_back(0u);
    auto add_prism = [&](uint32_t a, uint32_t b, uint32_t c) {
        // Ensure outward normal matches (b - a) x (c - a) · r_mid > 0 so prism
        // Jacobian is positive from inner shell (a,b,c) to outer shell (+n_surf).
        const auto &ua = unit_pts[a];
        const auto &ub = unit_pts[b];
        const auto &uc = unit_pts[c];
        const double e1[3] = {ub[0] - ua[0], ub[1] - ua[1], ub[2] - ua[2]};
        const double e2[3] = {uc[0] - ua[0], uc[1] - ua[1], uc[2] - ua[2]};
        const double cx = e1[1] * e2[2] - e1[2] * e2[1];
        const double cy = e1[2] * e2[0] - e1[0] * e2[2];
        const double cz = e1[0] * e2[1] - e1[1] * e2[0];
        const double dot = cx * (ua[0] + ub[0] + uc[0]) +
            cy * (ua[1] + ub[1] + uc[1]) + cz * (ua[2] + ub[2] + uc[2]);
        if (dot < 0.0) {
            std::swap(b, c);
        }
        mesh.cell_types.push_back(FULLMAG_FEM_CELL_PRISM6);
        mesh.cell_markers.push_back(1u);
        const uint32_t prism[6] = {a, b, c, a + n_surf, b + n_surf, c + n_surf};
        for (uint32_t node : prism) {
            mesh.cell_nodes.push_back(node);
        }
        mesh.cell_offsets.push_back(static_cast<uint32_t>(mesh.cell_nodes.size()));
    };

    // North cap
    for (int ip = 0; ip < n_phi; ++ip) {
        add_prism(0u, ring_node(1, ip), ring_node(1, ip + 1));
    }
    // Middle latitude bands
    for (int it = 1; it < n_theta - 1; ++it) {
        for (int ip = 0; ip < n_phi; ++ip) {
            const uint32_t a = ring_node(it, ip);
            const uint32_t b = ring_node(it + 1, ip);
            const uint32_t c = ring_node(it + 1, ip + 1);
            const uint32_t d = ring_node(it, ip + 1);
            add_prism(a, b, c);
            add_prism(a, c, d);
        }
    }
    // South cap
    for (int ip = 0; ip < n_phi; ++ip) {
        add_prism(south_pole, ring_node(n_theta - 1, ip + 1), ring_node(n_theta - 1, ip));
    }

    mesh.n_elements = static_cast<uint32_t>(mesh.cell_types.size());
    populate_magnetic_masks(mesh);
    return mesh;
}

void init_context(
    ScopedFemContext &scoped,
    const FemMeshRuntimeState &mesh,
    double d_interfacial,
    const std::vector<double> &m_xyz)
{
    auto &ctx = scoped.ctx;
    ctx.mesh = mesh;
    ctx.base_plan.fe_order = 1u;
    ctx.exchange.enabled = true;
    ctx.material_fields.material.saturation_magnetisation = 8.0e5;
    ctx.material_fields.material.exchange_stiffness = 13.0e-12;
    ctx.material_fields.material.damping = 0.02;
    ctx.material_fields.material.gyromagnetic_ratio = 2.211e5;
    ctx.state.m_xyz = m_xyz;
    ctx.mfem_device.device_string_override = "cpu";
    ctx.dmi.interfacial_enabled = true;
    ctx.dmi.interfacial_D = d_interfacial;
    ctx.dmi.interface_normal = {0.0, 0.0, 1.0};

    std::string error;
    check(fullmag::fem::initialize_material_runtime(ctx, error), error.c_str());
    check(fullmag::fem::context_initialize_mfem(ctx, error), error.c_str());
}

void verify_csr_skew_symmetry(const GpuDmiCsrHostData &csr)
{
    std::map<std::pair<uint32_t, uint32_t>, std::array<double, 3>> entries;
    for (uint32_t row = 0; row < csr.rows; ++row) {
        for (uint32_t p = csr.row_offsets[row]; p < csr.row_offsets[row + 1u]; ++p) {
            const uint32_t col = csr.col_indices[p];
            check(col != row, "curvilinear DMI CSR must have zero diagonal");
            entries[{row, col}] = {csr.dx[p], csr.dy[p], csr.dz[p]};
        }
    }
    for (const auto &[edge, vec] : entries) {
        auto rev = entries.find({edge.second, edge.first});
        check(rev != entries.end(), "curvilinear DMI CSR missing symmetric reverse edge");
        for (int c = 0; c < 3; ++c) {
            check(
                std::abs(vec[c] + rev->second[c]) == 0.0,
                "curvilinear DMI CSR must be exactly skew-symmetric");
        }
    }
}

void test_validation_fail_closed()
{
    ScopedFemContext scoped;
    const auto mesh = make_tet4_box(2, 2, 1, 20e-9, 20e-9, 4e-9);
    std::vector<double> m_xyz(static_cast<size_t>(mesh.n_nodes) * 3u, 0.0);
    for (uint32_t i = 0; i < mesh.n_nodes; ++i) {
        m_xyz[static_cast<size_t>(i) * 3u + 2u] = 1.0;
    }
    init_context(scoped, mesh, 1.5e-3, m_xyz);

    std::vector<double> nx(mesh.n_nodes, 0.0);
    std::vector<double> ny(mesh.n_nodes, 0.0);
    std::vector<double> nz(mesh.n_nodes, 1.0);
    nz[0] = 0.0; // degenerate zero normal at node 0

    std::string error;
    check(
        !fullmag::fem::set_dmi_interface_normal_field(
            scoped.ctx, nx.data(), ny.data(), nz.data(), mesh.n_nodes, error),
        "zero normal must fail closed");
    check(
        error.find("degenerate_normal_field") != std::string::npos,
        "degenerate normal error must contain degenerate_normal_field tag");

    check(
        !fullmag::fem::set_dmi_interface_normal_field(
            scoped.ctx, nx.data(), ny.data(), nz.data(), mesh.n_nodes - 1u, error),
        "mismatched normal field length must fail closed");

    check(
        fullmag::fem::set_dmi_interface_normal_field(
            scoped.ctx, nullptr, nullptr, nullptr, 0u, error),
        "clearing normal field with all-null and len=0 must succeed");
}

void test_uniform_and_variational_parity()
{
    const auto mesh = make_tet4_box(3, 3, 2, 30e-9, 30e-9, 8e-9);
    const size_t n = mesh.n_nodes;
    std::vector<double> m_xyz(n * 3u, 0.0);
    std::vector<double> delta_m(n * 3u, 0.0);
    std::vector<double> unif_nx(n), unif_ny(n), unif_nz(n);
    std::vector<double> curv_nx(n), curv_ny(n), curv_nz(n);

    const double u0[3] = {0.3, -0.4, 0.8660254037844386};
    const double u_norm = std::sqrt(u0[0] * u0[0] + u0[1] * u0[1] + u0[2] * u0[2]);
    for (size_t i = 0; i < n; ++i) {
        const double x = mesh.nodes_xyz[i * 3u + 0u];
        const double y = mesh.nodes_xyz[i * 3u + 1u];
        const double z = mesh.nodes_xyz[i * 3u + 2u];
        const double mx = std::sin(1.2e8 * x + 0.3) * std::cos(0.7e8 * y);
        const double my = std::cos(0.9e8 * y - 0.5) * std::cos(0.5e8 * z);
        const double mz = 0.6 + 0.3 * std::sin(0.8e8 * (x + y));
        const double m_len = std::sqrt(mx * mx + my * my + mz * mz);
        m_xyz[i * 3u + 0u] = mx / m_len;
        m_xyz[i * 3u + 1u] = my / m_len;
        m_xyz[i * 3u + 2u] = mz / m_len;

        delta_m[i * 3u + 0u] = std::cos(1.7e8 * x - 0.4 * static_cast<double>(i));
        delta_m[i * 3u + 1u] = std::sin(1.1e8 * y + 0.2 * static_cast<double>(i));
        delta_m[i * 3u + 2u] = std::cos(1.3e8 * z + 0.9 * static_cast<double>(i));

        unif_nx[i] = u0[0] / u_norm;
        unif_ny[i] = u0[1] / u_norm;
        unif_nz[i] = u0[2] / u_norm;

        curv_nx[i] = 0.25 + 1.5e7 * (x - 15e-9);
        curv_ny[i] = -0.15 + 1.8e7 * (y - 15e-9);
        curv_nz[i] = 0.95 + 0.5e7 * (z - 4e-9);
    }

    // 1. Uniform normal parity between legacy uniform normal and spatial normal field
    ScopedFemContext s_unif, s_spatial;
    init_context(s_unif, mesh, 2.0e-3, m_xyz);
    s_unif.ctx.dmi.interface_normal = {u0[0] / u_norm, u0[1] / u_norm, u0[2] / u_norm};
    init_context(s_spatial, mesh, 2.0e-3, m_xyz);
    std::string error;
    check(
        fullmag::fem::set_dmi_interface_normal_field(
            s_spatial.ctx, unif_nx.data(), unif_ny.data(), unif_nz.data(), n, error),
        error.c_str());

    std::vector<double> h_unif, h_spatial;
    double e_unif = 0.0, e_spatial = 0.0;
    check(
        fullmag::fem::compute_interfacial_dmi_field(s_unif.ctx, m_xyz, h_unif, &e_unif, error),
        error.c_str());
    check(
        fullmag::fem::compute_interfacial_dmi_field(
            s_spatial.ctx, m_xyz, h_spatial, &e_spatial, error),
        error.c_str());

    double max_h_diff = 0.0;
    double max_h = 0.0;
    for (size_t i = 0; i < h_unif.size(); ++i) {
        max_h_diff = std::max(max_h_diff, std::abs(h_unif[i] - h_spatial[i]));
        max_h = std::max(max_h, std::abs(h_unif[i]));
    }
    check(max_h > 0.0, "uniform DMI field must be non-zero");
    check(max_h_diff / max_h < 1e-13, "uniform spatial normal must match uniform normal field");
    check(
        std::abs(e_unif - e_spatial) <= 1e-13 * std::max(1e-30, std::abs(e_unif)),
        "uniform spatial normal energy must match uniform normal energy");

    // 2. Spatially varying curvilinear normal: skew-symmetry + exact directional derivative
    check(
        fullmag::fem::set_dmi_interface_normal_field(
            s_spatial.ctx, curv_nx.data(), curv_ny.data(), curv_nz.data(), n, error),
        error.c_str());

    GpuDmiCsrHostData csr;
    check(fullmag::fem::build_gpu_dmi_csr_from_mfem(s_spatial.ctx, false, csr, error), error.c_str());
    verify_csr_skew_symmetry(csr);

    std::vector<double> h_curv;
    double e0 = 0.0;
    check(
        fullmag::fem::compute_interfacial_dmi_field(s_spatial.ctx, m_xyz, h_curv, &e0, error),
        error.c_str());

    // Because E_i[m] is purely quadratic in m, the central difference
    // (E(m + eps*dm) - E(m - eps*dm)) / (2*eps) has zero analytical truncation
    // error; using eps = 1e-3 avoids FP64 cancellation loss.
    const double eps = 1e-3;
    std::vector<double> m_plus(n * 3u), m_minus(n * 3u), h_tmp;
    for (size_t i = 0; i < n * 3u; ++i) {
        m_plus[i] = m_xyz[i] + eps * delta_m[i];
        m_minus[i] = m_xyz[i] - eps * delta_m[i];
    }
    double e_plus = 0.0, e_minus = 0.0;
    check(
        fullmag::fem::compute_interfacial_dmi_field(s_spatial.ctx, m_plus, h_tmp, &e_plus, error),
        error.c_str());
    check(
        fullmag::fem::compute_interfacial_dmi_field(s_spatial.ctx, m_minus, h_tmp, &e_minus, error),
        error.c_str());

    const double fd_deriv = (e_plus - e_minus) / (2.0 * eps);
    double field_deriv = 0.0;
    const double ms = s_spatial.ctx.material_fields.material.saturation_magnetisation;
    for (size_t i = 0; i < n; ++i) {
        const double vol = s_spatial.ctx.integration_weights.mfem_lumped_mass[i];
        const double h_dot_dm =
            h_curv[i * 3u + 0u] * delta_m[i * 3u + 0u] +
            h_curv[i * 3u + 1u] * delta_m[i * 3u + 1u] +
            h_curv[i * 3u + 2u] * delta_m[i * 3u + 2u];
        field_deriv += -fullmag::fem::kMu0 * ms * vol * h_dot_dm;
    }
    const double rel_err = std::abs(fd_deriv - field_deriv) / std::max(1e-30, std::abs(fd_deriv));
    check(rel_err < 1e-12, "curvilinear FEM iDMI directional derivative must match H = -dE/dm");
}

void test_simultaneous_nodal_dind_and_curvilinear_normal()
{
    const auto mesh = make_tet4_box(3, 3, 2, 30e-9, 30e-9, 8e-9);
    const size_t n = mesh.n_nodes;
    std::vector<double> m_xyz(n * 3u, 0.0);
    std::vector<double> delta_m(n * 3u, 0.0);
    std::vector<double> dind_field(n, 0.0);
    std::vector<double> nx(n), ny(n), nz(n);

    for (size_t i = 0; i < n; ++i) {
        const double x = mesh.nodes_xyz[i * 3u + 0u];
        const double y = mesh.nodes_xyz[i * 3u + 1u];
        const double z = mesh.nodes_xyz[i * 3u + 2u];
        const double mx = std::sin(1.1e8 * x + 0.2) * std::cos(0.8e8 * y);
        const double my = std::cos(0.7e8 * y - 0.3) * std::cos(0.6e8 * z);
        const double mz = 0.55 + 0.35 * std::sin(0.9e8 * (x - y));
        const double m_len = std::sqrt(mx * mx + my * my + mz * mz);
        m_xyz[i * 3u + 0u] = mx / m_len;
        m_xyz[i * 3u + 1u] = my / m_len;
        m_xyz[i * 3u + 2u] = mz / m_len;

        delta_m[i * 3u + 0u] = std::sin(1.3e8 * x + 0.5 * static_cast<double>(i));
        delta_m[i * 3u + 1u] = std::cos(0.9e8 * y - 0.3 * static_cast<double>(i));
        delta_m[i * 3u + 2u] = std::sin(1.4e8 * z + 0.7 * static_cast<double>(i));

        // Nodal spatially varying D_ind(r) = D_0 * (1 + 0.8 * x / Lx - 0.4 * y / Ly)
        dind_field[i] = 1.6e-3 * (1.0 + 0.8 * (x / 30e-9) - 0.4 * (y / 30e-9));
        // Simultaneously varying curvilinear surface normal n_hat(r)
        const double vx = 0.30 * std::sin(3.14159265358979323846 * x / 30e-9);
        const double vy = -0.25 * std::cos(3.14159265358979323846 * y / 30e-9);
        const double vz = 0.92;
        const double vn = std::sqrt(vx * vx + vy * vy + vz * vz);
        nx[i] = vx / vn;
        ny[i] = vy / vn;
        nz[i] = vz / vn;
    }

    ScopedFemContext scoped;
    init_context(scoped, mesh, 1.6e-3, m_xyz);
    scoped.ctx.material_fields.Dind_field = dind_field;
    std::string error;
    check(
        fullmag::fem::set_dmi_interface_normal_field(
            scoped.ctx, nx.data(), ny.data(), nz.data(), n, error),
        error.c_str());

    GpuDmiCsrHostData csr;
    check(fullmag::fem::build_gpu_dmi_csr_from_mfem(scoped.ctx, false, csr, error), error.c_str());
    verify_csr_skew_symmetry(csr);

    std::vector<double> h_cpu;
    double e_cpu = 0.0;
    check(
        fullmag::fem::compute_interfacial_dmi_field(scoped.ctx, m_xyz, h_cpu, &e_cpu, error),
        error.c_str());

    const double eps = 1e-3;
    std::vector<double> m_plus(n * 3u), m_minus(n * 3u), h_tmp;
    for (size_t i = 0; i < n * 3u; ++i) {
        m_plus[i] = m_xyz[i] + eps * delta_m[i];
        m_minus[i] = m_xyz[i] - eps * delta_m[i];
    }
    double e_plus = 0.0, e_minus = 0.0;
    check(
        fullmag::fem::compute_interfacial_dmi_field(scoped.ctx, m_plus, h_tmp, &e_plus, error),
        error.c_str());
    check(
        fullmag::fem::compute_interfacial_dmi_field(scoped.ctx, m_minus, h_tmp, &e_minus, error),
        error.c_str());
    const double fd_deriv = (e_plus - e_minus) / (2.0 * eps);
    double field_deriv = 0.0;
    const double ms = scoped.ctx.material_fields.material.saturation_magnetisation;
    for (size_t i = 0; i < n; ++i) {
        const double vol = scoped.ctx.integration_weights.mfem_lumped_mass[i];
        const double h_dot_dm =
            h_cpu[i * 3u + 0u] * delta_m[i * 3u + 0u] +
            h_cpu[i * 3u + 1u] * delta_m[i * 3u + 1u] +
            h_cpu[i * 3u + 2u] * delta_m[i * 3u + 2u];
        field_deriv += -fullmag::fem::kMu0 * ms * vol * h_dot_dm;
    }
    const double rel_err = std::abs(fd_deriv - field_deriv) / std::max(1e-30, std::abs(fd_deriv));
    check(
        rel_err < 1e-12,
        "simultaneous nodal Dind_field + curvilinear normal directional derivative must match H = -dE/dm");

#if defined(FULLMAG_HAS_CUDA_RUNTIME) && FULLMAG_HAS_CUDA_RUNTIME
    int device_count = 0;
    if (cudaGetDeviceCount(&device_count) == cudaSuccess && device_count > 0) {
        auto &ctx = scoped.ctx;
        check_ok(
            fullmag::fem::gpu_state_initialize(
                ctx.gpu_state.device,
                ctx.mesh.n_nodes,
                FULLMAG_FEM_INTEGRATOR_HEUN,
                true,
                false,
                m_xyz.data(),
                static_cast<uint64_t>(m_xyz.size()),
                ctx.transfer_audit.audit,
                error),
            error,
            "simultaneous Dind+normal gpu_state_initialize");
        check_ok(
            fullmag::fem::gpu_state_upload_runtime_coefficients(
                ctx.gpu_state.device,
                ctx.integration_weights.mfem_lumped_mass.data(),
                static_cast<uint64_t>(ctx.integration_weights.mfem_lumped_mass.size()),
                nullptr, 0u, ctx.material_fields.material.saturation_magnetisation,
                nullptr, 0u, ctx.material_fields.material.exchange_stiffness,
                nullptr, 0u, ctx.material_fields.material.damping,
                nullptr, 0u,
                nullptr, 0u,
                nullptr, 0u, 0.0,
                nullptr, 0u, 0.0,
                nullptr, 0u, 1.0,
                dind_field.data(), static_cast<uint64_t>(dind_field.size()),
                nullptr, 0u,
                nullptr, 0u,
                nullptr, 0u,
                nullptr, 0u,
                ctx.mesh.magnetic_node_mask.data(),
                static_cast<uint64_t>(ctx.mesh.magnetic_node_mask.size()),
                nullptr, 0u,
                nullptr, 0u,
                ctx.transfer_audit.audit,
                error),
            error,
            "simultaneous Dind+normal gpu_state_upload_runtime_coefficients");
        check_ok(
            fullmag::fem::context_upload_mfem_exchange_to_gpu_state(ctx, error),
            error,
            "simultaneous Dind+normal exchange upload");
        check_ok(
            fullmag::fem::context_upload_mfem_dmi_to_gpu_state(ctx, error),
            error,
            "simultaneous Dind+normal DMI CSR upload");
        check_ok(
            fullmag::fem::gpu_rk_reduce_final_dmi_energy_terms(
                ctx, nullptr, static_cast<uint64_t>(n), error),
            error,
            "simultaneous Dind+normal gpu_rk_reduce_final_dmi_energy_terms");
        check(cudaDeviceSynchronize() == cudaSuccess, "cudaDeviceSynchronize failed");

        std::vector<double> h_gpu;
        check_ok(
            fullmag::fem::gpu_state_download_component_aos(
                ctx.gpu_state.device,
                ctx.gpu_state.device.fields.h_dmi,
                h_gpu,
                ctx.transfer_audit.audit,
                "simultaneous_dind_normal_h_dmi_gpu",
                error),
            error,
            "download simultaneous Dind+normal h_dmi");
        double e_gpu = 0.0;
        check(
            cudaMemcpy(
                &e_gpu,
                fullmag::fem::gpu_rk_final_scalar_result(
                    ctx.gpu_state.device,
                    fullmag::fem::GpuFinalScalarSlot::DmiEnergy),
                sizeof(double),
                cudaMemcpyDeviceToHost) == cudaSuccess,
            "cudaMemcpy e_gpu failed");

        double max_h_diff = 0.0;
        double max_h = 0.0;
        for (size_t i = 0; i < h_cpu.size(); ++i) {
            max_h_diff = std::max(max_h_diff, std::abs(h_cpu[i] - h_gpu[i]));
            max_h = std::max(max_h, std::abs(h_cpu[i]));
        }
        check(
            max_h_diff / std::max(1.0, max_h) < 1e-12,
            "simultaneous nodal Dind_field + curvilinear normal CPU/GPU field parity");
        check(
            std::abs(e_cpu - e_gpu) / std::max(1e-30, std::abs(e_cpu)) < 1e-12,
            "simultaneous nodal Dind_field + curvilinear normal CPU/GPU energy parity");
    }
#endif
}

void test_spherical_shell_radial_hedgehog_and_gpu_parity()
{
    constexpr double kPi = 3.14159265358979323846;
    const double R = 30e-9;
    const double h = 3e-9;
    const double D = 2.0e-3;
    const auto mesh = make_prism6_spherical_shell(R, h, 16, 32);
    const size_t n = mesh.n_nodes;

    std::vector<double> m_radial(n * 3u, 0.0);
    std::vector<double> nx(n), ny(n), nz(n);
    for (size_t i = 0; i < n; ++i) {
        const double x = mesh.nodes_xyz[i * 3u + 0u];
        const double y = mesh.nodes_xyz[i * 3u + 1u];
        const double z = mesh.nodes_xyz[i * 3u + 2u];
        const double r = std::sqrt(x * x + y * y + z * z);
        nx[i] = x / r;
        ny[i] = y / r;
        nz[i] = z / r;
        m_radial[i * 3u + 0u] = nx[i];
        m_radial[i * 3u + 1u] = ny[i];
        m_radial[i * 3u + 2u] = nz[i];
    }

    ScopedFemContext scoped;
    init_context(scoped, mesh, D, m_radial);
    std::string error;
    check(
        fullmag::fem::set_dmi_interface_normal_field(
            scoped.ctx, nx.data(), ny.data(), nz.data(), n, error),
        error.c_str());

    std::vector<double> h_cpu;
    double e_cpu = 0.0;
    check(
        fullmag::fem::compute_interfacial_dmi_field(scoped.ctx, m_radial, h_cpu, &e_cpu, error),
        error.c_str());

    // Exact continuum energy of a radial hedgehog (m = n_hat = r_hat) on a
    // spherical shell of mean radius R and thickness h:
    //   E_i = \int D (2/r) dV = 8 * pi * R * h * D.
    const double e_analytic = 8.0 * kPi * R * h * D;
    const double rel_analytic = std::abs(e_cpu - e_analytic) / std::abs(e_analytic);
    check(
        rel_analytic < 0.03,
        "spherical shell radial hedgehog FEM iDMI energy must match 8*pi*R*h*D within 3%");

#if defined(FULLMAG_HAS_CUDA_RUNTIME) && FULLMAG_HAS_CUDA_RUNTIME
    int device_count = 0;
    if (cudaGetDeviceCount(&device_count) == cudaSuccess && device_count > 0) {
        auto &ctx = scoped.ctx;
        check_ok(
            fullmag::fem::gpu_state_initialize(
                ctx.gpu_state.device,
                ctx.mesh.n_nodes,
                FULLMAG_FEM_INTEGRATOR_HEUN,
                true,
                false,
                m_radial.data(),
                static_cast<uint64_t>(m_radial.size()),
                ctx.transfer_audit.audit,
                error),
            error,
            "gpu_state_initialize");
        check_ok(
            fullmag::fem::gpu_state_upload_runtime_coefficients(
                ctx.gpu_state.device,
                ctx.integration_weights.mfem_lumped_mass.data(),
                static_cast<uint64_t>(ctx.integration_weights.mfem_lumped_mass.size()),
                nullptr, 0u, ctx.material_fields.material.saturation_magnetisation,
                nullptr, 0u, ctx.material_fields.material.exchange_stiffness,
                nullptr, 0u, ctx.material_fields.material.damping,
                nullptr, 0u,
                nullptr, 0u,
                nullptr, 0u, 0.0,
                nullptr, 0u, 0.0,
                nullptr, 0u, 1.0,
                nullptr, 0u,
                nullptr, 0u,
                nullptr, 0u,
                nullptr, 0u,
                nullptr, 0u,
                ctx.mesh.magnetic_node_mask.data(),
                static_cast<uint64_t>(ctx.mesh.magnetic_node_mask.size()),
                nullptr, 0u,
                nullptr, 0u,
                ctx.transfer_audit.audit,
                error),
            error,
            "gpu_state_upload_runtime_coefficients");
        check_ok(
            fullmag::fem::context_upload_mfem_exchange_to_gpu_state(ctx, error),
            error,
            "context_upload_mfem_exchange_to_gpu_state");
        check_ok(
            fullmag::fem::context_upload_mfem_dmi_to_gpu_state(ctx, error),
            error,
            "context_upload_mfem_dmi_to_gpu_state");

        check_ok(
            fullmag::fem::gpu_rk_reduce_final_dmi_energy_terms(
                ctx, nullptr, static_cast<uint64_t>(n), error),
            error,
            "gpu_rk_reduce_final_dmi_energy_terms");
        check(cudaDeviceSynchronize() == cudaSuccess, "cudaDeviceSynchronize failed");

        std::vector<double> h_gpu;
        check_ok(
            fullmag::fem::gpu_state_download_component_aos(
                ctx.gpu_state.device,
                ctx.gpu_state.device.fields.h_dmi,
                h_gpu,
                ctx.transfer_audit.audit,
                "curvilinear_h_dmi_gpu",
                error),
            error,
            "gpu_state_download_component_aos");
        double e_gpu = 0.0;
        check(
            cudaMemcpy(
                &e_gpu,
                fullmag::fem::gpu_rk_final_scalar_result(
                    ctx.gpu_state.device,
                    fullmag::fem::GpuFinalScalarSlot::DmiEnergy),
                sizeof(double),
                cudaMemcpyDeviceToHost) == cudaSuccess,
            "cudaMemcpy e_gpu failed");

        double max_h_diff = 0.0;
        double max_h = 0.0;
        for (size_t i = 0; i < h_cpu.size(); ++i) {
            max_h_diff = std::max(max_h_diff, std::abs(h_cpu[i] - h_gpu[i]));
            max_h = std::max(max_h, std::abs(h_cpu[i]));
        }
        check(max_h_diff / std::max(1.0, max_h) < 1e-12, "FEM curvilinear DMI CPU/GPU field parity");
        check(
            std::abs(e_cpu - e_gpu) / std::max(1e-30, std::abs(e_cpu)) < 1e-12,
            "FEM curvilinear DMI CPU/GPU energy parity");
    }
#endif
}

} // namespace

int main()
{
    test_validation_fail_closed();
    test_uniform_and_variational_parity();
    test_simultaneous_nodal_dind_and_curvilinear_normal();
    test_spherical_shell_radial_hedgehog_and_gpu_parity();
    std::printf("PASS: fem_curvilinear_dmi_contract\n");
    return 0;
}

#else

int main()
{
    std::printf("SKIP: fem_curvilinear_dmi_contract (MFEM stack not enabled)\n");
    return 0;
}

#endif
