/* Manufactured SI-unit contract for native FEM relaxation operators. */

#include "src/relaxation_numerics.hpp"
#include "src/relaxation_operator_units.hpp"
#include "context.hpp"
#include "core/fem_field_buffers.hpp"
#include "core/fem_mesh.hpp"
#include "cpu/mfem/interactions/zeeman.hpp"
#include "cpu/mfem/relaxation/projected_gradient_bb.hpp"
#include "cpu/mfem/relaxation/relaxation_math.hpp"
#include "cpu/mfem/relaxation/tangent_plane_implicit.hpp"
#include "cpu/mfem/runtime/mfem_context.hpp"
#include "cpu/mfem/runtime/snapshot.hpp"

#include <mfem.hpp>

#include <cmath>
#include <cstdio>
#include <cstdlib>
#include <array>
#include <algorithm>
#include <limits>
#include <string>
#include <vector>

namespace {

constexpr double kMu0 = 1.25663706212e-6;

void check(bool condition, const char *message)
{
    if (!condition) {
        std::fprintf(stderr, "FAIL: %s\n", message);
        std::exit(1);
    }
}

void check_result(bool condition, const std::string &error, const char *label)
{
    if (!condition) {
        std::fprintf(stderr, "FAIL: %s: %s\n", label, error.c_str());
        std::exit(1);
    }
}

bool close(double actual, double expected)
{
    const double scale = std::max(std::abs(actual), std::abs(expected));
    return std::abs(actual - expected) <= 32.0 * std::numeric_limits<double>::epsilon() * scale;
}

void exchange_hessian_uses_si_field_scale()
{
    const double step_m_per_a = 2.5e-8;
    const double expected_exchange_scale = step_m_per_a * (2.0 / kMu0);
    const double production_exchange_scale =
        fullmag::fem::relaxation::exchange_hessian_scale_from_step_m_per_a(
            step_m_per_a);
    check(close(production_exchange_scale, expected_exchange_scale),
          "FEM relaxation exchange Hessian must use lambda*(2/mu0)*K_A");

    // Two-node manufactured action.  M_Ms deliberately has unequal diagonal
    // entries so replacing the heterogeneous Ms mass by a volume-only mass
    // cannot satisfy this oracle.
    const std::array<std::array<double, 2>, 2> mass_ms_entries = {{
        {{4.0e5 * 2.0e-25, 0.0}},
        {{0.0, 9.0e5 * 3.0e-25}},
    }};
    const std::array<std::array<double, 2>, 2> stiffness_a_entries = {{
        {{1.4e-19, -1.4e-19}},
        {{-1.4e-19, 1.4e-19}},
    }};
    const std::array<double, 2> tangent = {{0.6, -0.8}};
    mfem::SparseMatrix mass_ms(2, 2);
    mfem::SparseMatrix stiffness_a(2, 2);
    for (int row = 0; row < 2; ++row) {
        for (int col = 0; col < 2; ++col) {
            mass_ms.Add(row, col, mass_ms_entries[row][col]);
            stiffness_a.Add(row, col, stiffness_a_entries[row][col]);
        }
    }
    mass_ms.Finalize();
    stiffness_a.Finalize();
    const auto production_operator =
        fullmag::fem::relaxation::assemble_exchange_mass_preconditioner_for_step(
            mass_ms, stiffness_a, step_m_per_a);
    mfem::Vector tangent_vector(2);
    tangent_vector[0] = tangent[0];
    tangent_vector[1] = tangent[1];
    mfem::Vector production_action(2);
    production_operator->Mult(tangent_vector, production_action);
    for (std::size_t row = 0; row < 2; ++row) {
        double expected_action = 0.0;
        for (std::size_t col = 0; col < 2; ++col) {
            expected_action +=
                (mass_ms_entries[row][col] +
                 expected_exchange_scale * stiffness_a_entries[row][col]) *
                tangent[col];
        }
        check(close(production_action[static_cast<int>(row)], expected_action),
              "production FEM minimizer operator action must equal M_Ms + lambda*(2/mu0)*K_A");
    }
}

void local_field_curvature_uses_heterogeneous_ms_weight()
{
    const double step_m_per_a = 1.25e-8;
    const double ms_a_per_m = 4.0e5;
    const double nodal_volume_m3 = 3.0e-25;
    const double field_curvature_a_per_m = 7.0e4;
    const double expected = step_m_per_a * kMu0 * ms_a_per_m *
        nodal_volume_m3 * field_curvature_a_per_m;
    const double actual =
        fullmag::fem::relaxation::local_field_curvature_operator_entry(
            step_m_per_a,
            ms_a_per_m,
            nodal_volume_m3,
            field_curvature_a_per_m);
    check(close(actual, expected),
          "local FEM relaxation curvature must use lambda*mu0*Ms_i*V_i*dH/dm");

    const double second_ms_a_per_m = 9.0e5;
    const double second =
        fullmag::fem::relaxation::local_field_curvature_operator_entry(
            step_m_per_a,
            second_ms_a_per_m,
            nodal_volume_m3,
            field_curvature_a_per_m);
    check(close(second / actual, second_ms_a_per_m / ms_a_per_m),
          "local FEM relaxation curvature must preserve heterogeneous Ms");
}

struct ScopedEnvOverride {
    std::string name;
    bool had_value = false;
    std::string old_value;

    explicit ScopedEnvOverride(const char *env_name) : name(env_name)
    {
        if (const char *current = std::getenv(name.c_str())) {
            had_value = true;
            old_value = current;
        }
    }

    ~ScopedEnvOverride()
    {
#if defined(_WIN32)
        _putenv_s(name.c_str(), had_value ? old_value.c_str() : "");
#else
        if (had_value) {
            setenv(name.c_str(), old_value.c_str(), 1);
        } else {
            unsetenv(name.c_str());
        }
#endif
    }

    void set(const char *value) const
    {
#if defined(_WIN32)
        _putenv_s(name.c_str(), value);
#else
        setenv(name.c_str(), value, 1);
#endif
    }

    void unset() const
    {
#if defined(_WIN32)
        _putenv_s(name.c_str(), "");
#else
        unsetenv(name.c_str());
#endif
    }
};

void populate_tet4_cube_context(
    fullmag::fem::Context &ctx,
    std::vector<double> &m_xyz)
{
    constexpr int nx = 2;
    constexpr int ny = 2;
    constexpr int nz = 2;
    constexpr double L = 20.0e-9;
    const auto vid = [](int ix, int iy, int iz) -> uint32_t {
        return static_cast<uint32_t>((iz * (ny + 1) + iy) * (nx + 1) + ix);
    };
    const uint32_t n_nodes = static_cast<uint32_t>((nx + 1) * (ny + 1) * (nz + 1));
    ctx.mesh.n_nodes = n_nodes;
    ctx.mesh.nodes_xyz.resize(static_cast<size_t>(n_nodes) * 3u);
    m_xyz.resize(static_cast<size_t>(n_nodes) * 3u);
    for (int iz = 0; iz <= nz; ++iz) {
        for (int iy = 0; iy <= ny; ++iy) {
            for (int ix = 0; ix <= nx; ++ix) {
                const uint32_t id = vid(ix, iy, iz);
                const size_t base = static_cast<size_t>(id) * 3u;
                const double x = L * static_cast<double>(ix) / static_cast<double>(nx);
                const double y = L * static_cast<double>(iy) / static_cast<double>(ny);
                const double z = L * static_cast<double>(iz) / static_cast<double>(nz);
                ctx.mesh.nodes_xyz[base + 0u] = x;
                ctx.mesh.nodes_xyz[base + 1u] = y;
                ctx.mesh.nodes_xyz[base + 2u] = z;
                const double theta = 0.45 + 0.35 * (x / L) - 0.25 * (y / L);
                const double phi = 0.2 + 0.4 * (z / L);
                m_xyz[base + 0u] = std::sin(theta) * std::cos(phi);
                m_xyz[base + 1u] = std::sin(theta) * std::sin(phi);
                m_xyz[base + 2u] = std::cos(theta);
            }
        }
    }
    ctx.mesh.cell_offsets.push_back(0u);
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
                const std::array<std::array<uint32_t, 4>, 6> tets = {{
                    {v000, v100, v110, v111},
                    {v000, v110, v010, v111},
                    {v000, v010, v011, v111},
                    {v000, v011, v001, v111},
                    {v000, v001, v101, v111},
                    {v000, v101, v100, v111},
                }};
                for (const auto &tet : tets) {
                    ctx.mesh.cell_types.push_back(FULLMAG_FEM_CELL_TET4);
                    ctx.mesh.cell_markers.push_back(1u);
                    for (uint32_t node : tet) {
                        ctx.mesh.cell_nodes.push_back(node);
                    }
                    ctx.mesh.cell_offsets.push_back(
                        static_cast<uint32_t>(ctx.mesh.cell_nodes.size()));
                }
            }
        }
    }
    ctx.mesh.n_elements = static_cast<uint32_t>(ctx.mesh.cell_types.size());
    ctx.mesh.magnetic_element_mask.assign(ctx.mesh.n_elements, 1u);
    ctx.mesh.magnetic_node_mask.assign(n_nodes, 1u);
    ctx.base_plan.fe_order = 1u;
    ctx.material_fields.material.saturation_magnetisation = 8.0e5;
    ctx.material_fields.material.exchange_stiffness = 1.3e-11;
    ctx.material_fields.material.damping = 0.5;
    ctx.material_fields.material.gyromagnetic_ratio = 2.211e5;
    ctx.exchange.enabled = true;
    ctx.anisotropy.uniaxial_enabled = true;
    ctx.anisotropy.uniaxial_Ku = 2.0e4;
    ctx.anisotropy.uniaxial_axis = {0.0, 0.0, 1.0};
    ctx.demag.enabled = false;
    ctx.demag.solver.preconditioner = FULLMAG_FEM_PRECONDITIONER_AMG;
    ctx.zeeman.has_external_field = true;
    ctx.zeeman.external_field_am[0] = 1.5e4;
    ctx.zeeman.external_field_am[1] = 0.0;
    ctx.zeeman.external_field_am[2] = 2.0e4;
    ctx.zeeman.h_ext_xyz.resize(static_cast<size_t>(n_nodes) * 3u);
    for (uint32_t i = 0; i < n_nodes; ++i) {
        const size_t base = static_cast<size_t>(i) * 3u;
        ctx.zeeman.h_ext_xyz[base + 0u] = ctx.zeeman.external_field_am[0];
        ctx.zeeman.h_ext_xyz[base + 1u] = ctx.zeeman.external_field_am[1];
        ctx.zeeman.h_ext_xyz[base + 2u] = ctx.zeeman.external_field_am[2];
    }
    ctx.state.m_xyz = m_xyz;
}

void curved_exchange_zeeman_step_and_projection()
{
    constexpr double h = 20.e-9, cell_volume = .2*h*h*h;
    constexpr double mu0 = 4.e-7 * 3.14159265358979323846;
    constexpr double ms = 8.e5;
    for (unsigned order : {1u, 2u}) {
        fullmag::fem::Context ctx;
        ctx.base_plan.fe_order = order;
        ctx.mfem_device.device_string_override = "cpu";
        ctx.material_fields.material.saturation_magnetisation = ms;
        ctx.material_fields.material.exchange_stiffness = 1.3e-11;
        ctx.material_fields.material.damping = .5;
        ctx.material_fields.material.gyromagnetic_ratio = 2.211e5;
        ctx.exchange.enabled = true;
        ctx.exchange.mfem.use_consistent_mass = false;
        ctx.zeeman.has_external_field = true;
        ctx.zeeman.external_field_am = {2.e4, 8.e4, 0.};
        auto &mesh = ctx.mesh;
        mesh.n_nodes = 4;
        mesh.n_elements = 1;
        mesh.nodes_xyz = {0,0,0, h,0,0, 0,h,0, 0,0,h};
        mesh.cell_types = {FULLMAG_FEM_CELL_TET4};
        mesh.cell_offsets = {0,4};
        mesh.cell_nodes = {0,1,2,3};
        mesh.cell_markers = {7};
        mesh.geometry_edges = {0,1, 0,2, 0,3, 1,2, 1,3, 2,3};
        mesh.geometry_points_m = {
            .5*h,0,0, 0,.5*h,0, 0,0,.5*h, .7*h,.5*h,0, .5*h,0,.5*h, 0,.5*h,.5*h};
        std::string error;
        check_result(fullmag::fem::validate_quadratic_geometry(mesh, error), error,
                     "curved step fixture geometry");
        fullmag::fem::initialize_magnetic_masks(ctx);
        fullmag::fem::PreparedMfemMagnetization prepared;
        if (order == 2) {
            check_result(fullmag::fem::prepare_quadratic_magnetization(ctx, prepared, error),
                         error, "curved step P2 controls");
        } else {
            check_result(fullmag::fem::compute_node_volumes(ctx, &error), error,
                         "curved step startup volumes");
        }
        const unsigned n = order == 2 ? 10 : 4;
        check(mesh.magnetization_dof_count() == n, "curved step control count");
        ctx.state.m_xyz.assign(3*n, 0.);
        for (unsigned i = 0; i < n; ++i) ctx.state.m_xyz[3*i] = 1.;
        // Nonuniform state requires both the exchange and applied-field terms.
        ctx.state.m_xyz[0] = std::cos(.1);
        ctx.state.m_xyz[1] = std::sin(.1);
        fullmag::fem::initialize_uniform_zeeman_field(ctx);
        fullmag::fem::initialize_context_field_buffers(ctx);
        check_result(fullmag::fem::context_initialize_mfem(
            ctx, error, order == 2 ? &prepared : nullptr), error, "curved step MFEM setup");
        const auto &v = ctx.integration_weights.mfem_lumped_mass;
        check(v.size() == n && mesh.node_volumes == v, "same curved weights in every field");
        fullmag_fem_step_stats initial{}, accepted{};
        check_result(fullmag::fem::context_snapshot_stats_mfem(ctx, initial, error),
                     error, "curved initial field");
        const double v0 = (1. + .8/(order+4.))*h*h*h/(6.*n);
        const double expected = -mu0*ms*(2.e4*cell_volume +
            v0*(2.e4*(std::cos(.1)-1.) + 8.e4*std::sin(.1)));
        check(std::abs(initial.external_energy_joules/expected - 1.) < 2.e-12 &&
              initial.exchange_energy_joules > 0., "actual exchange and mapped Zeeman energy");
        ctx.relaxation.step_size = 1.e-8;
        check_result(fullmag::fem::run_projected_gradient_bb_step(ctx, accepted, error) ==
                     FULLMAG_FEM_OK, error, "curved exchange/Zeeman PG-BB step");
        const auto &proof = ctx.relaxation.accepted_energy_proof;
        check(accepted.step == 1 && accepted.total_energy_joules < initial.total_energy_joules &&
              proof.available && proof.delta_upper_j <= proof.armijo_rhs_j && proof.armijo_rhs_j < 0.,
              "mapped PG-BB requires strict Armijo descent");
        for (unsigned i = 0; i < n; ++i) {
            const double *m = ctx.state.m_xyz.data() + 3*i;
            check(std::abs(std::hypot(m[0],m[1],m[2])-1.) < 1.e-12,
                  "accepted controls are unit vectors");
        }

        // Test the local projection without changing stage admission rules.
        ctx.zeeman.regional_drives.emplace_back();
        auto &drive = ctx.zeeman.regional_drives.back();
        drive.target_kind = FULLMAG_FEM_FIELD_TARGET_ELEMENT_MARKERS;
        drive.target_element_markers = {7};
        drive.amplitude_b_t = mu0;
        drive.direction = {1., 0., 0.};
        check_result(fullmag::fem::project_regional_field_drive_bases(ctx, error),
                     error, "mapped full marker");
        for (unsigned i = 0; i < n; ++i) {
            check(std::abs(drive.basis_h_xyz[3*i] - 1.) < 1.e-12,
                  "uniform marker covers vertex and edge controls");
        }
        drive.spatial_profile_kind = FULLMAG_FEM_SPATIAL_PROFILE_GEOMETRY_MASK;
        fullmag_fem_geometry_mask_node box{};
        box.kind = FULLMAG_FEM_GEOMETRY_BOX;
        box.center_m[1] = .25*h;
        box.size_m[0] = box.size_m[2] = 4*h;
        box.size_m[1] = .5*h;
        drive.geometry_nodes = {box};
        check_result(fullmag::fem::project_regional_field_drive_bases(ctx, error),
                     error, "mapped clipped marker");
        double integral = 0.;
        for (unsigned i = 0; i < n; ++i) integral += v[i] * drive.basis_h_xyz[3*i];
        check(std::abs(integral/(h*h*h) - 27./160.) < 1.e-12, "curved clipped volume");

        // N=5 and N=7 both miss this tip at the root. Rejecting only
        // all-zero samples would incorrectly accept the full volume.
        constexpr double d = 1./32.;
        auto tip = box;
        tip.center_m[1] = (1.-.5*d)*h;
        tip.size_m[1] = d*h;
        box.center_m[1] = 0.;
        box.size_m[1] = 4.*h;
        fullmag_fem_geometry_mask_node cut{};
        cut.kind = FULLMAG_FEM_GEOMETRY_DIFFERENCE;
        cut.child_a = 0;
        cut.child_b = 1;
        drive.geometry_nodes = {box, tip, cut};
        drive.geometry_root_index = 2;
        check_result(fullmag::fem::project_regional_field_drive_bases(ctx, error),
                     error, "mapped excluded tip");
        integral = 0.;
        for (unsigned i = 0; i < n; ++i) integral += v[i] * drive.basis_h_xyz[3*i];
        const double tip_volume = (.3-.1*d)*d*d*d;
        check(std::abs(integral/(h*h*h) - (.2-tip_volume)) < 1.e-12,
              "a thin excluded region reduces the projected field");

        drive.spatial_profile_kind = FULLMAG_FEM_SPATIAL_PROFILE_SINC;
        drive.sinc_axis = {1.,0.,0.};
        drive.sinc_period_m = h;
        check_result(fullmag::fem::project_regional_field_drive_bases(ctx, error),
                     error, "mapped sinc");
        integral = 0.;
        for (unsigned i = 0; i < n; ++i) integral += v[i] * drive.basis_h_xyz[3*i];
        check(std::abs(integral/(h*h*h) - 0.16486567861973185483) < 1.e-10, "physical sinc moment");

        drive.spatial_profile_kind = FULLMAG_FEM_SPATIAL_PROFILE_PREPROJECTED_NODAL;
        drive.preprojected_h_xyz.assign(3*n-1, 0.);
        check(!fullmag::fem::project_regional_field_drive_bases(ctx, error),
              "a truncated preprojection is never accepted");
        fullmag::fem::context_destroy_mfem(ctx);
    }
}

void lumped_preconditioner_uses_the_energy_metric_on_the_right()
{
    ScopedEnvOverride env_solver("FULLMAG_FEM_DIRECT_MINIMIZER_PRECONDITIONER_SOLVER");
    ScopedEnvOverride env_dir("FULLMAG_FEM_DIRECT_MINIMIZER_DIRECTION_POLICY");
    env_solver.unset();
    env_dir.unset();
    fullmag::fem::Context ctx;
    std::vector<double> m;
    populate_tet4_cube_context(ctx, m);
    ctx.exchange.mfem.use_consistent_mass = false;
    std::string error;
    check_result(fullmag::fem::context_initialize_mfem(ctx, error), error,
                 "lumped preconditioner context initialization");
    check(!ctx.exchange.mfem.use_consistent_mass, "fixture must exercise lumped magnetization");
    const auto &volume = ctx.integration_weights.mfem_lumped_mass;
    const auto ms = ctx.material_fields.material.saturation_magnetisation;
    const int n = static_cast<int>(ctx.mesh.n_nodes);
    // A common normal keeps the Cartesian tangent component unchanged by projection.
    std::vector<double> g(m.size(), 0.0), h(m.size(), 0.0);
    for (int i = 0; i < n; ++i) {
        m[3 * i] = 1.0;
        m[3 * i + 1] = m[3 * i + 2] = 0.0;
        g[3 * i + 1] = (i % 3 == 0 ? -1.0 : 1.0) * (1.0 + i);
        h[3 * i + 1] = 1.0 + (i % 5);
    }
    const auto solve = [&](const std::vector<double> &gradient) {
        bool used = false;
        std::vector<double> u;
        check_result(fullmag::fem::relaxation::exchange_mass_preconditioned_gradient(
                         ctx, m, gradient, 5.2e-8, u, error, nullptr, nullptr, nullptr, &used),
                     error, "lumped preconditioner solve");
        check(used && u.size() == m.size(), "a raw direction cannot verify the mass load");
        return u;
    };
    const auto u = solve(g);
    const auto v = solve(h);
    mfem::Vector component(n), applied(n);
    for (int i = 0; i < n; ++i) {
        component[i] = u[3 * i + 1];
    }
    ctx.relaxation.exchange_mass_preconditioner->Mult(component, applied);
    double scale = 0.0;
    double residual = 0.0;
    for (int i = 0; i < n; ++i) {
        const double expected = ms * volume[i] * g[3 * i + 1];
        scale = std::max(scale, std::abs(expected));
        residual = std::max(residual, std::abs(applied[i] - expected));
    }
    check(scale > 0.0 && residual <= 1.0e-8 * scale,
          "multiplying back must recover the lumped magnetic load, including corner volumes");
    using fullmag::fem::relaxation::energy_weighted_dot_fields;
    const double gu = energy_weighted_dot_fields(ctx, g, u);
    const double hv = energy_weighted_dot_fields(ctx, h, v);
    const double cross = energy_weighted_dot_fields(ctx, g, v) -
                         energy_weighted_dot_fields(ctx, h, u);
    check(gu > 0.0 && hv > 0.0 && std::abs(cross) <= 1.0e-8 * std::sqrt(gu * hv),
          "preconditioning must be positive and reciprocal in the magnetic moment metric");
    fullmag::fem::context_destroy_mfem(ctx);
}

void cached_exchange_mass_updates_in_place_and_hypre_identity_safe()
{
    ScopedEnvOverride env_solver("FULLMAG_FEM_DIRECT_MINIMIZER_PRECONDITIONER_SOLVER");
    ScopedEnvOverride env_precond("FULLMAG_FEM_DIRECT_MINIMIZER_PRECONDITIONER");
    ScopedEnvOverride env_dir("FULLMAG_FEM_DIRECT_MINIMIZER_DIRECTION_POLICY");
    env_solver.unset();
    env_precond.unset();
    env_dir.unset();

    fullmag::fem::Context ctx;
    std::vector<double> m_xyz;
    populate_tet4_cube_context(ctx, m_xyz);
    std::string error;
    check_result(
        fullmag::fem::context_initialize_mfem(ctx, error),
        error,
        "cached exchange-mass context_initialize_mfem");
    ctx.mesh.node_volumes = ctx.integration_weights.mfem_lumped_mass;

    std::vector<double> grad(m_xyz.size(), 0.0);
    for (size_t i = 0; i < ctx.mesh.n_nodes; ++i) {
        const size_t base = 3u * i;
        grad[base + 0u] = -m_xyz[base + 1u] * 1.0e4;
        grad[base + 1u] = m_xyz[base + 0u] * 1.0e4;
        grad[base + 2u] = 0.0;
    }

    uint32_t hits = 0u;
    uint32_t misses = 0u;
    std::vector<double> pg1;
    bool used_exchange_preconditioner = false;
    check_result(
        fullmag::fem::relaxation::exchange_mass_preconditioned_gradient(
            ctx, m_xyz, grad, 1.0e-9, pg1, error, nullptr, &hits, &misses,
            &used_exchange_preconditioner),
        error,
        "cached exchange-mass first solve");
    check(used_exchange_preconditioner, "the CPU solve must mark a preconditioned direction");
    env_dir.set("raw_tangent_gradient");
    std::vector<double> raw;
    check_result(
        fullmag::fem::relaxation::exchange_mass_preconditioned_gradient(
            ctx, m_xyz, grad, 1.0e-9, raw, error, nullptr, &hits, &misses,
            &used_exchange_preconditioner),
        error,
        "explicit raw direction after an exchange-mass solve");
    check(!used_exchange_preconditioner,
          "an explicit raw policy must clear stale PG-BB restart eligibility");
    env_dir.unset();
    const mfem::SparseMatrix *cached_ptr = ctx.relaxation.exchange_mass_preconditioner;
    check(cached_ptr != nullptr && misses == 1u && hits == 0u,
          "first preconditioner solve must populate cached SparseMatrix once");

    std::vector<double> pg2;
    std::vector<double> pg3;
    std::vector<double> pg4;
    check_result(
        fullmag::fem::relaxation::exchange_mass_preconditioned_gradient(
            ctx, m_xyz, grad, 2.5e-8, pg2, error, nullptr, &hits, &misses),
        error,
        "cached exchange-mass second solve");
    check_result(
        fullmag::fem::relaxation::exchange_mass_preconditioned_gradient(
            ctx, m_xyz, grad, 4.0e-7, pg3, error, nullptr, &hits, &misses),
        error,
        "cached exchange-mass third solve");
    check_result(
        fullmag::fem::relaxation::exchange_mass_preconditioned_gradient(
            ctx, m_xyz, grad, 4.0e-7, pg4, error, nullptr, &hits, &misses),
        error,
        "cached exchange-mass fourth solve");
    check(ctx.relaxation.exchange_mass_preconditioner == cached_ptr &&
              misses == 1u && hits == 3u,
          "changing step_m_per_a must update cached preconditioner in-place without SparseMatrix rebuild");

    auto *mass_form = static_cast<mfem::BilinearForm *>(ctx.exchange.mfem.mass_form);
    auto *exchange_form = static_cast<mfem::BilinearForm *>(ctx.exchange.mfem.exchange_form);
    const auto fresh_op =
        fullmag::fem::relaxation::assemble_exchange_mass_preconditioner_for_step(
            mass_form->SpMat(), exchange_form->SpMat(), 4.0e-7);
    mfem::Vector probe(static_cast<int>(ctx.mesh.n_nodes));
    for (int i = 0; i < probe.Size(); ++i) {
        probe[i] = 0.3 + 0.1 * static_cast<double>(i % 7);
    }
    mfem::Vector cached_action(probe.Size());
    mfem::Vector fresh_action(probe.Size());
    ctx.relaxation.exchange_mass_preconditioner->Mult(probe, cached_action);
    fresh_op->Mult(probe, fresh_action);
    for (int i = 0; i < probe.Size(); ++i) {
        check(close(cached_action[i], fresh_action[i]),
              "in-place updated cached preconditioner action must match fresh assembly");
    }

#ifdef MFEM_USE_MPI
    env_solver.set("hypre");
    env_precond.set("none");
    std::vector<double> pg_hypre_none;
    error.clear();
    const bool hypre_none_ok =
        fullmag::fem::relaxation::exchange_mass_preconditioned_gradient(
            ctx, m_xyz, grad, 4.0e-7, pg_hypre_none, error, nullptr, nullptr, nullptr);
    if (!hypre_none_ok) {
        check(error.find("requires OpenMPI singleton socket support") != std::string::npos,
              "Hypre none preconditioner may only fail when OpenMPI singleton sockets are unavailable");
    } else {
        double max_diff = 0.0;
        double max_ref = 0.0;
        for (size_t i = 0; i < pg3.size(); ++i) {
            max_diff = std::max(max_diff, std::abs(pg_hypre_none[i] - pg3[i]));
            max_ref = std::max(max_ref, std::abs(pg3[i]));
        }
        check(max_diff <= 1.0e-6 * std::max(1.0, max_ref),
              "Hypre none preconditioner solve must match serial MFEM CG without MPI_Abort");
    }
#endif

    fullmag::fem::context_destroy_mfem(ctx);
}

void tangent_plane_implicit_warm_starts_from_previous_direction()
{
    ScopedEnvOverride env_tpi_solver("FULLMAG_FEM_TPI_LINEAR_SOLVER");
    for (const char *solver_mode : {static_cast<const char *>(nullptr), "mfem_serial"}) {
        if (solver_mode != nullptr) {
            env_tpi_solver.set(solver_mode);
        } else {
            env_tpi_solver.unset();
        }

        fullmag::fem::Context warm_ctx;
        std::vector<double> m0;
        populate_tet4_cube_context(warm_ctx, m0);
        std::string error;
        check_result(
            fullmag::fem::context_initialize_mfem(warm_ctx, error),
            error,
            "TPI warm_ctx context_initialize_mfem");
        warm_ctx.mesh.node_volumes = warm_ctx.integration_weights.mfem_lumped_mass;

        fullmag_fem_step_stats init_stats{};
        check_result(
            fullmag::fem::context_snapshot_stats_mfem(warm_ctx, init_stats, error),
            error,
            "TPI warm_ctx initial snapshot");
        double prev_energy = init_stats.total_energy_joules;

        fullmag_fem_step_stats step1_stats{};
        check_result(
            fullmag::fem::run_tangent_plane_implicit_step(
                warm_ctx, step1_stats, error) == FULLMAG_FEM_OK,
            error,
            "TPI warm_ctx step 1");
        check(step1_stats.total_energy_joules < prev_energy,
              "TPI step 1 must strictly decrease energy");
        check(warm_ctx.relaxation.tangent_plane_prev_direction_xyz.size() == m0.size(),
              "TPI step 1 must record tangent_plane_prev_direction_xyz for warm-start");
        const std::vector<double> step1_direction =
            warm_ctx.relaxation.tangent_plane_prev_direction_xyz;
        double prev_dir_norm = 0.0;
        for (double v : step1_direction) {
            prev_dir_norm += v * v;
        }
        check(prev_dir_norm > 0.0,
              "TPI recorded previous tangent direction must be nonzero");
        prev_energy = step1_stats.total_energy_joules;

        // Build an identical cold-start context at step 1's accepted state to verify
        // step 2 warm-start actually solves the nanoscale linear system (||b|| ~ 1e-18)
        // and matches cold-start direction & magnetization tightly.
        fullmag::fem::Context cold_ctx;
        std::vector<double> dummy_m;
        populate_tet4_cube_context(cold_ctx, dummy_m);
        cold_ctx.state.m_xyz = warm_ctx.state.m_xyz;
        check_result(
            fullmag::fem::context_initialize_mfem(cold_ctx, error),
            error,
            "TPI cold_ctx context_initialize_mfem");
        cold_ctx.mesh.node_volumes = cold_ctx.integration_weights.mfem_lumped_mass;
        cold_ctx.relaxation.step_size = warm_ctx.relaxation.step_size;
        fullmag_fem_step_stats cold_init{};
        check_result(
            fullmag::fem::context_snapshot_stats_mfem(cold_ctx, cold_init, error),
            error,
            "TPI cold_ctx initial snapshot");

        fullmag_fem_step_stats warm_step2{};
        fullmag_fem_step_stats cold_step2{};
        check_result(
            fullmag::fem::run_tangent_plane_implicit_step(
                warm_ctx, warm_step2, error) == FULLMAG_FEM_OK,
            error,
            "TPI warm_ctx step 2");
        check_result(
            fullmag::fem::run_tangent_plane_implicit_step(
                cold_ctx, cold_step2, error) == FULLMAG_FEM_OK,
            error,
            "TPI cold_ctx step 2");
        check(warm_step2.total_energy_joules < prev_energy,
              "TPI warm-started step 2 must decrease energy monotonically");

        // Verify the linear solve ran (direction updated relative to step 1) and
        // matches the cold-start linear solve solution within tolerance.
        double dir_diff_vs_step1 = 0.0;
        double dir_diff_vs_cold = 0.0;
        double cold_dir_max = 0.0;
        for (size_t i = 0; i < cold_ctx.relaxation.tangent_plane_prev_direction_xyz.size(); ++i) {
            const double d_warm = warm_ctx.relaxation.tangent_plane_prev_direction_xyz[i];
            const double d_cold = cold_ctx.relaxation.tangent_plane_prev_direction_xyz[i];
            dir_diff_vs_step1 = std::max(dir_diff_vs_step1, std::abs(d_warm - step1_direction[i]));
            dir_diff_vs_cold = std::max(dir_diff_vs_cold, std::abs(d_warm - d_cold));
            cold_dir_max = std::max(cold_dir_max, std::abs(d_cold));
        }
        check(dir_diff_vs_step1 > 1.0e-6 * std::max(1.0, cold_dir_max),
              "TPI warm-started step 2 must solve the updated linear system rather than reusing step 1 direction");
        check(dir_diff_vs_cold <= 1.0e-6 * std::max(1.0, cold_dir_max),
              "TPI warm-started linear solution must match cold-start solution within 1e-6 relative error");

        double max_m_diff = 0.0;
        for (size_t i = 0; i < warm_ctx.state.m_xyz.size(); ++i) {
            max_m_diff = std::max(
                max_m_diff,
                std::abs(warm_ctx.state.m_xyz[i] - cold_ctx.state.m_xyz[i]));
        }
        check(max_m_diff <= 1.0e-8,
              "TPI warm-started step 2 must match cold-start magnetization within 1e-8");

        fullmag::fem::context_destroy_mfem(cold_ctx);
        fullmag::fem::context_destroy_mfem(warm_ctx);
    }
}

} // namespace

int main()
{
    exchange_hessian_uses_si_field_scale();
    local_field_curvature_uses_heterogeneous_ms_weight();
    curved_exchange_zeeman_step_and_projection();
    lumped_preconditioner_uses_the_energy_metric_on_the_right();
    cached_exchange_mass_updates_in_place_and_hypre_identity_safe();
    tangent_plane_implicit_warm_starts_from_previous_direction();
    std::puts("PASS: fem_relaxation_operator_contract");
    return 0;
}
