#include "fullmag_fem.h"
#include "backend_handle.hpp"
#include "core/fem_mesh.hpp"
#include "cpu/mfem/interactions/demag_poisson_error_bound.hpp"
#include "core/fem_material_runtime.hpp"
#include "core/fem_field_buffers.hpp"
#include "cpu/frequency_domain/operators/bernstein_exchange_rows.hpp"
#include "cpu/mfem/interactions/demag_poisson_recovery.hpp"
#include "cpu/mfem/interactions/demag_poisson_rhs.hpp"
#include "cpu/mfem/interactions/demag_poisson_rf_blocks.hpp"
#include "cpu/mfem/interactions/zeeman.hpp"
#include "cpu/mfem/relaxation/projected_gradient_bb.hpp"
#include "cpu/mfem/runtime/snapshot.hpp"
#include "cpu/mfem/interactions/anisotropy_cubic.hpp"
#include "cpu/mfem/interactions/anisotropy_uniaxial.hpp"
#include "cpu/mfem/interactions/dmi.hpp"
#include "fem_common.hpp"
#include "cpu/mfem/runtime/curved_tet_quadrature.hpp"
#include "cpu/mfem/interactions/exchange_operator.hpp"
#include "cpu/mfem/interactions/operator_dependency.hpp"
#include "cpu/mfem/runtime/mfem_context.hpp"
#include "cpu/mfem/runtime/mfem_mesh_builder.hpp"

#include <mfem.hpp>

#include <array>
#include <algorithm>
#include <cmath>
#include <cstddef>
#include <cstdint>
#include <string>
#include <iostream>
#include <iomanip>
#include <sstream>
#include <limits>
#include <set>
#include <vector>

namespace {

int failures = 0;

void check(bool condition, const char *message)
{
    if (!condition) {
        std::cerr << "FAIL: " << message << '\n';
        ++failures;
    }
}

fullmag_fem_mesh_desc tetrahedron_mesh(
    const double *nodes,
    const std::uint32_t *cell_types,
    const std::uint32_t *cell_offsets,
    const std::uint32_t *cell_nodes,
    const std::uint64_t *cell_ordinals,
    const std::uint32_t *cell_markers,
    const std::uint32_t *facet_offsets)
{
    fullmag_fem_mesh_desc mesh{};
    mesh.abi_version = FULLMAG_FEM_MESH_DESC_ABI_VERSION;
    mesh.struct_size = sizeof(mesh);
    mesh.nodes_xyz = nodes;
    mesh.nodes_xyz_len = 12;
    mesh.cell_types = cell_types;
    mesh.cell_types_len = 1;
    mesh.cell_offsets = cell_offsets;
    mesh.cell_offsets_len = 2;
    mesh.cell_nodes = cell_nodes;
    mesh.cell_nodes_len = 4;
    mesh.cell_global_ordinals = cell_ordinals;
    mesh.cell_global_ordinals_len = 1;
    mesh.cell_markers = cell_markers;
    mesh.cell_markers_len = 1;
    mesh.facet_offsets = facet_offsets;
    mesh.facet_offsets_len = 1;
    return mesh;
}

bool valid_fingerprint(
    const char (&fingerprint)[FULLMAG_FEM_MESH_SPACE_PREPARATION_FINGERPRINT_CAPACITY])
{
    if (fingerprint[64] != '\0') {
        return false;
    }
    for (int index = 0; index < 64; ++index) {
        const char value = fingerprint[index];
        if (!((value >= '0' && value <= '9') || (value >= 'a' && value <= 'f'))) {
            return false;
        }
    }
    return true;
}

struct MagneticRows {
    std::vector<double> weights, stiffness;
    int calls = 0;
};

int collect_rows(void *data, uint64_t n, const double *weights, const int32_t *offsets,
                 const int32_t *columns, const double *entries, uint64_t nnz)
{
    auto &result = *static_cast<MagneticRows *>(data);
    ++result.calls;
    if (n > 14 || offsets[0] != 0 || static_cast<uint64_t>(offsets[n]) != nnz) return -1;
    result.weights.assign(weights, weights + n);
    result.stiffness.assign(n*n, 0.);
    for (uint64_t i = 0; i < n; ++i) {
        for (int j = offsets[i]; j < offsets[i+1]; ++j) {
            if (columns[j] < 0 || static_cast<uint64_t>(columns[j]) >= n) return -1;
            result.stiffness[i*n + columns[j]] += entries[j];
        }
    }
    return 0;
}

void curved_local_interactions_contract(
    const fullmag::fem::FemMeshRuntimeState &source, mfem::Mesh &mesh, double h)
{
    using namespace fullmag::fem;
    Context ctx;
    ctx.mesh = source;
    ctx.base_plan.fe_order = 1u;
    ctx.exchange.enabled = true;
    ctx.exchange.mfem.use_consistent_mass = false;
    initialize_magnetic_masks(ctx);
    std::string error;
    const double h3 = h*h*h;
    constexpr double ms = 400.e3;
    ctx.material_fields.Ms_element_field = {ms, 0.};
    ctx.material_fields.A_element_field = {8.e-12, 0.};
    ctx.material_fields.material.saturation_magnetisation = 7.*ms;
    ctx.anisotropy.uniaxial_enabled = ctx.anisotropy.cubic_enabled = true;
    ctx.anisotropy.uniaxial_axis = {1., 0., 0.};
    if (!initialize_material_runtime(ctx, error)) {
        check(false, error.c_str());
        return;
    }
    const auto &material = ctx.material_fields.runtime->realization();
    const auto weights = material.ms_weighted_nodal_mass();
    const std::vector<double> k = {1.,2.,1.,1.,9.};
    ctx.material_fields.Ku_field = ctx.material_fields.Ku2_field = k;
    ctx.material_fields.Kc1_field = ctx.material_fields.Kc2_field = ctx.material_fields.Kc3_field = k;
    // On the magnetic cell c=(x,x,x), K=1+x. Integrate each power
    // of reference x against the known det J/h^3=1+0.8y independently.
    const auto moment = [](int p) {
        return (1. + .8/(p+4.)) / ((p+1.)*(p+2.)*(p+3.));
    };
    const auto integral = [&](int p) { return moment(p) + moment(p+1); };
    std::vector<double> m(15, 0.), p(15, 0.), field;
    m[3] = m[4] = m[5] = 1.;
    m[12] = 17.;
    p[0] = .25;
    p[4] = -.45;
    p[7] = .1;
    p[11] = .6;
    const auto work = [&](const std::vector<double> &direction) {
        double value = 0.;
        for (std::size_t i = 0; i < field.size(); ++i)
            value -= kMu0 * weights.at(i/3) * field[i] * direction[i];
        return value;
    };
    const auto check_local = [&](bool cubic) {
        const auto evaluate = [&](const std::vector<double> &v) {
            double e = 0.;
            if (cubic) compute_cubic_anisotropy_field(ctx, v, field, &e);
            else compute_uniaxial_anisotropy_field(ctx, v, field, &e);
            return e;
        };
        const double energy = evaluate(m);
        const double expected = cubic
            ? 3.*integral(4) + integral(6) + 9.*integral(8)
            : -integral(2) - integral(4);
        const double derivative = cubic
            ? 12.*integral(4) + 6.*integral(6) + 72.*integral(8)
            : -2.*integral(2) - 4.*integral(4);
        check(std::abs(energy/h3 - expected) < 1.e-12, "anisotropy includes full mapped measure");
        check(std::abs(work(m)/h3 - derivative) < 1.e-12, "weighted field matches homogeneous variation");
        check(field.at(12) == 0. && field.at(13) == 0. && field.at(14) == 0.,
              "local field vanishes in air");
        const auto &axes = ctx.anisotropy;
        const double directional = cubic
            ? cubic_anisotropy_directional_derivative_from_material_realization(
                material, m, p, k, k, k, axes.cubic_axis1, axes.cubic_axis2)
            : uniaxial_anisotropy_directional_derivative_from_material_realization(
                material, m, p, k, k, axes.uniaxial_axis);
        const double pure = cubic
            ? cubic_anisotropy_energy_from_material_realization(
                material, m, k, k, k, axes.cubic_axis1, axes.cubic_axis2)
            : uniaxial_anisotropy_energy_from_material_realization(
                material, m, k, k, axes.uniaxial_axis);
        check(std::abs((pure-energy)/h3) < 1.e-12 && std::abs((work(p)-directional)/h3) < 1.e-12,
              "energy and derivative consume the same active material realization");
        auto plus = m, minus = m;
        constexpr double eps = 1.e-5;
        for (std::size_t i = 0; i < m.size(); ++i) {
            plus[i] += eps*p[i];
            minus[i] -= eps*p[i];
        }
        const double ep = evaluate(plus), em = evaluate(minus);
        check(std::abs(((ep-em)/(2.*eps)-directional)/h3) < 2.e-9,
              "mapped anisotropy field differentiates the assembled energy");
        if (!cubic) {
            const auto delta = uniaxial_anisotropy_energy_difference(ctx, minus, plus);
            // Exact odd part of -K(q^2+q^4), q=x+t*lambda_0/4.
            const auto term = [](int a, int b) {
                const auto monomial = [](int i, int j) {
                    return std::tgamma(i+1.)*std::tgamma(j+1.) / std::tgamma(i+j+4.) *
                        (1.+.8/(i+j+4.));
                };
                return monomial(a,b) + monomial(a+1,b);
            };
            const double exact = -eps*(term(1,1) + 2.*term(3,1) + .125*eps*eps*term(1,3));
            check(std::isfinite(delta.roundoff_bound_joules) &&
                  std::abs(delta.delta_joules - h3*exact) <= delta.roundoff_bound_joules,
                  "mapped anisotropy increment agrees with the independent chord integral");
        }
        return energy;
    };
    const double uniaxial = check_local(false);
    check_local(true);
    ctx.anisotropy.uniaxial_axis_x_field = {1., -1., 1., 1., 1.};
    ctx.anisotropy.uniaxial_axis_y_field.assign(5, 0.);
    ctx.anisotropy.uniaxial_axis_z_field.assign(5, 0.);
    double energy = 0.;
    compute_uniaxial_anisotropy_field(ctx, m, field, &energy);
    check(std::abs((uniaxial-energy)/h3) < 1.e-12,
          "changing one director sign cannot change anisotropy");

    {
        Context doubled;
        doubled.mesh = ctx.mesh;
        doubled.base_plan.fe_order = 1u;
        doubled.exchange.enabled = true;
        doubled.exchange.mfem.use_consistent_mass = false;
        doubled.material_fields.Ms_element_field = {2.*ms, 0.};
        doubled.material_fields.A_element_field = ctx.material_fields.A_element_field;
        doubled.material_fields.Ku_field = doubled.material_fields.Ku2_field = k;
        doubled.anisotropy = ctx.anisotropy;
        if (!initialize_material_runtime(doubled, error)) {
            check(false, error.c_str());
            return;
        }
        std::vector<double> scaled;
        double same = 0.;
        compute_uniaxial_anisotropy_field(doubled, m, scaled, &same);
        check(std::abs((energy-same)/h3) < 1.e-12, "DG0 Ms must not change anisotropy energy");
        for (std::size_t i = 0; i < field.size(); ++i) {
            check(std::abs(2.*scaled.at(i)-field[i]) < 1.e-12,
                  "doubling DG0 Ms halves the effective field");
        }
    }

    mfem::H1_FECollection collection(1, 3);
    mfem::FiniteElementSpace space(&mesh, &collection);
    ctx.mfem_context.mesh = &mesh;
    ctx.mfem_context.fes = &space;
    ctx.mfem_context.ready = true;
    // m=(x,1,1) has a physical x derivative 1/[h(1+.8y)] and
    // y derivative -.8 x/[h(1+.8y)]. All DMI integrals simplify.
    for (int i = 0; i < 5; ++i) {
        m[3*i] = i == 1;
        m[3*i+1] = m[3*i+2] = 1.;
    }
    ctx.material_fields.Dbulk_field = ctx.material_fields.Dind_field = k;
    ctx.dmi.rotated_interfacial_D = 1.;
    for (int variant = 0; variant < 4; ++variant) {
        ctx.dmi.bulk_enabled = variant == 0;
        ctx.dmi.interfacial_enabled = variant == 1 || variant == 3;
        ctx.dmi.rotated_interfacial_enabled = variant == 2;
        if (variant == 3) {
            ctx.dmi.interface_normal_z_field = {1., -1., 1., 1., 1.};
            ctx.dmi.interface_normal_x_field.assign(5, 0.);
            ctx.dmi.interface_normal_y_field.assign(5, 0.);
        }
        const auto compute = variant == 0 ? compute_bulk_dmi_field : compute_interfacial_dmi_field;
        if (!compute(ctx, m, field, &energy, error)) {
            check(false, error.c_str());
            continue;
        }
        const double exact[] = {.8*(1./24.+1./60.), 1./6.+1./24., 1./6.+.8/24., 1./24.};
        check(std::abs(energy/(h*h)-exact[variant]) < 1.e-12,
              "DMI uses mapped gradients, magnetic incidence and the actual coefficient");
        check(std::abs((.5*work(m)-energy)/(h*h)) < 1.e-12, "mapped DMI obeys Euler identity");
        check(field.at(12) == 0. && field.at(13) == 0. && field.at(14) == 0.,
              "DMI has no air DOF contribution");
        const double directional = work(p);
        auto plus = m, minus = m;
        constexpr double eps = 1.e-5;
        for (std::size_t i = 0; i < m.size(); ++i) {
            plus[i] += eps*p[i];
            minus[i] -= eps*p[i];
        }
        double ep = 0., em = 0.;
        check(compute(ctx, plus, field, &ep, error) && compute(ctx, minus, field, &em, error)
              && std::abs(((ep-em)/(2.*eps)-directional)/(h*h)) < 2.e-9,
              "DMI field agrees with independent directional variation");
    }
    ctx.base_plan.fe_order = 2u;
    ctx.dmi.bulk_enabled = true;
    check(!compute_bulk_dmi_field(ctx, m, field, &energy, error),
          "mapped DMI cannot silently fall back to P1");
    ctx.mfem_context.mesh = nullptr;
    ctx.mfem_context.fes = nullptr;
    ctx.mfem_context.ready = false;
}

void curved_magnetic_assembly_contract(
    const fullmag_fem_mesh_desc &descriptor,
    const fullmag::fem::FemMeshRuntimeState &source,
    mfem::Mesh &mesh, double h)
{
    using namespace fullmag::fem;
    constexpr double a = 8.e-12, ms = 400.e3;
    const double h3 = h*h*h;
    char message[512]{};
    const uint64_t vertices[] = {0, 1, 2, 3};
    std::array<double, 8> moments{};
    check(fullmag_fem_curved_p1_cell_weights_v1(&descriptor, 4u, moments.data(), 7u,
              message, sizeof(message)) != 0 && moments[0] == 0.,
          "partial element moment buffers cannot publish output");
    check(fullmag_fem_curved_p1_cell_weights_v1(&descriptor, 4u, moments.data(), moments.size(),
              message, sizeof(message)) == 0, "P1 projection receives every local moment");
    for (std::size_t i = 0; i < moments.size(); ++i) {
        const double ref = (1. + .8 * (1 + (source.cell_nodes[i] == 2u))/5.) / 24.;
        check(std::abs(moments[i]/h3 - ref) < 1.e-13,
              "permuted air and magnetic cell moments preserve source connectivity");
    }
    std::array<double, 20> packed{};
    check(fullmag_fem_curved_p1_cell_weights_v1(&descriptor, 4u, packed.data(), packed.size(),
              message, sizeof(message)) != 0 && packed[0] == 0.,
          "a malformed row sum request cannot change to a full matrix");
    check(fullmag_fem_curved_p1_cell_weights_v1(&descriptor, 10u, packed.data(), packed.size(),
              message, sizeof(message)) == 0, "P1 projection receives every mass entry");
    std::size_t next = 0;
    for (int e = 0; e < 2; ++e) {
        for (int i = 0; i < 4; ++i) {
            for (int j = i; j < 4; ++j) {
                const auto y = (source.cell_nodes[4*e+i] == 2u) + (source.cell_nodes[4*e+j] == 2u);
                const double ref = (1 + (i == j)) * (1. + .8 * (1 + y)/6.) / 120.;
                check(std::abs(packed[next++]/h3 - ref) < 1.e-13,
                      "packed P1 moments integrate every pair on each side of the interface");
            }
        }
    }
    MagneticRows rejected;
    check(fullmag_fem_bernstein_rf_rows_v1(&descriptor, a, vertices, 4, 5, collect_rows,
              &rejected, message, sizeof(message)) != 0,
          "v1 cannot reinterpret a truncated P2 field as P1");
    for (uint32_t order : {0u, 2u, 3u}) {
        check(fullmag_fem_bernstein_rf_rows_v2(&descriptor, order, a, vertices, 4, 5,
                  collect_rows, &rejected, message, sizeof(message)) != 0,
              "RF requires the full declared field order");
    }
    check(rejected.calls == 0, "invalid field layouts cannot publish rows");

    for (uint32_t p : {1u, 2u}) {
        Context ctx;
        ctx.mesh = source;
        ctx.base_plan.fe_order = p;
        ctx.exchange.enabled = true;
        initialize_magnetic_masks(ctx);
        std::string error;
        if (p == 1u) {
            check(compute_node_volumes(ctx, &error), "mapped startup moments are available");
            ctx.material_fields.Ms_element_field = {ms, 0.};
            ctx.material_fields.A_element_field = {a, 0.};
            if (!initialize_material_runtime(ctx, error)) {
                check(false, error.c_str());
                return;
            }
            const auto &dg0 = ctx.material_fields.runtime->realization();
            const auto weights = dg0.ms_weighted_nodal_mass();
            const std::vector<double> basis{1., 0., 0., 0., 0.};
            check(std::abs(dg0.ms_weighted_mass_bilinear(basis, basis)/(ms*h3)
                          - (1. + .8/6.) / 60.) < 1.e-13,
                  "DG0 consistent P1 mass integrates the displaced edge");
            check(weights.size() == 5 && weights[4] == 0. && ctx.mesh.node_volumes.size() == 5,
                  "DG0 and startup mass exclude the air cell");
            for (int i = 0; i < 4; ++i) {
                const double exact = (1. + .8 * (1 + (i == 2))/5.) / 24.;
                check(std::abs(weights.at(i)/(ms*h3) - exact) < 1.e-13 &&
                      std::abs(ctx.mesh.node_volumes.at(i)/h3 - exact) < 1.e-13,
                      "startup and DG0 use the P1 moments of the mapped element");
            }
        }
        mfem::H1_FECollection fec(p, 3, p == 2 ? mfem::BasisType::Positive : mfem::BasisType::GaussLobatto);
        mfem::FiniteElementSpace space(&mesh, &fec);
        mfem::Array<int> dofs;
        space.GetElementDofs(0, dofs);
        std::vector<uint64_t> magnetic(dofs.GetData(), dofs.GetData() + dofs.Size());
        std::sort(magnetic.begin(), magnetic.end());
        const int n = dofs.Size();
        const int full = space.GetNDofs();
        ctx.mesh.magnetization_edge_dofs = full - mesh.GetNV();
        ctx.mesh.magnetic_node_mask.assign(full, 0u);
        for (auto k : magnetic) ctx.mesh.magnetic_node_mask[k] = 1u;
        mfem::ConstantCoefficient exchange(a), saturation(ms);
        if (!initialize_exchange_operator_mfem(ctx, mesh, space, exchange, saturation, error)) {
            check(false, error.c_str());
            return;
        }
        MagneticRows rf;
        const int status = fullmag_fem_bernstein_rf_rows_v2(
            &descriptor, p, a, magnetic.data(), n, full, collect_rows, &rf, message, sizeof(message));
        if (status != 0 || rf.calls != 1 || rf.weights.size() != magnetic.size()) {
            check(false, message);
            context_destroy_mfem(ctx);
            return;
        }

        const auto &weights = ctx.integration_weights.mfem_lumped_mass;
        const auto &forms = ctx.exchange.mfem;
        std::vector<double> u(n, 0.);
        double volume = 0.;
        for (int i = 0; i < full; ++i) {
            if (!ctx.mesh.magnetic_node_mask[i]) check(weights.at(i) == 0., "zero mass on air-only DOFs");
        }
        for (int i = 0; i < n; ++i) {
            const int id = static_cast<int>(magnetic[i]);
            int lo = id, hi = id;
            if (id >= mesh.GetNV()) {
                mfem::Array<int> endpoints;
                mesh.GetEdgeVertices(id - mesh.GetNV(), endpoints);
                lo = endpoints[0];
                hi = endpoints[1];
            }
            // Integral of B_alpha y divided by integral B_alpha is
            // (alpha_2+1)/(p+4). The control field u is exactly lambda_1.
            const int alpha_y = p == 1 ? (id == 2) : (lo == 2) + (hi == 2);
            const double expected = (1. + .8*(1. + alpha_y)/(p + 4.)) / (6.*n);
            u[i] = .5 * ((lo == 1) + (hi == 1));
            check(std::abs(weights.at(id)/h3 - expected) < 1.e-13 &&
                  std::abs(rf.weights[i]/h3 - expected) < 1.e-13,
                  "each Bernstein row integrates its local Jacobian");
            volume += rf.weights[i];
        }
        check(std::abs(volume/h3 - .2) < 1.e-13, "mass is the magnetic volume, excluding air");
        mfem::Vector unit(full), response(full);
        unit = 0.;
        unit[0] = 1.;
        forms.mass_form->Mult(unit, response);
        const double diagonal = p == 1 ? (1. + .8/6.) / 60. : (1. + .8/8.) / 210.;
        check(std::abs(response[0]/(ms*h3) - diagonal) < 1.e-13,
              "consistent material mass integrates the square of a basis function");

        double energy = 0.;
        for (int i = 0; i < n; ++i) {
            unit = 0.;
            unit[magnetic[i]] = 1.;
            forms.exchange_form->Mult(unit, response);
            double sum = 0.;
            for (int j = 0; j < n; ++j) {
                const double kij = rf.stiffness[i*n+j]/(a*h);
                check(std::abs(kij - response[magnetic[j]]/(a*h)) < 2.e-12,
                      "curved RF and relaxation stiffness agree and are symmetric");
                sum += kij;
                energy += u[i]*kij*u[j];
            }
            check(std::abs(sum) < 2.e-12, "uniform spin has zero exchange residual");
        }
        // Integral from y=0 to 1 of ((1-y)^2/2 + .8^2(1-y)^4/12)/(1+.8y).
        check(std::abs(energy - .15054069973529915683) < 2.e-11,
              "mapped gradient exchange matches the independent rational integral");
        const auto original = make_exchange_operator_dependency_key(ctx, mesh, false);
        ctx.mesh.geometry_points_m[12] = .6*h;
        check(original.mesh_geometry_revision !=
              make_exchange_operator_dependency_key(ctx, mesh, false).mesh_geometry_revision,
              "changed geometry invalidates exchange even with unchanged corners");
        context_destroy_mfem(ctx);
    }

    // Three independent nonlinear coordinates yield a genuinely cubic
    // determinant. B_0^2 * (1+B_0) * det J then reaches total degree nine.
    auto cubic = source;
    for (std::size_t i = 0; i < cubic.geometry_points_m.size(); ++i) {
        const auto lo = cubic.geometry_edges[2 * (i/3)];
        const auto hi = cubic.geometry_edges[2 * (i/3) + 1];
        cubic.geometry_points_m[i] = .4*(cubic.nodes_xyz[3*lo + i%3] + cubic.nodes_xyz[3*hi + i%3]);
    }
    std::unique_ptr<mfem::Mesh> mapped;
    std::string error;
    if (!build_mfem_mesh(cubic, mapped, error)) {
        check(false, error.c_str());
        return;
    }
    mfem::H1_FECollection fec(2, 3, mfem::BasisType::Positive);
    mfem::FiniteElementSpace space(mapped.get(), &fec);
    mfem::GridFunction field(&space);
    field = 1.;
    field[0] = 2.;
    mfem::GridFunctionCoefficient material(&field);
    mfem::MassIntegrator mass(material);
    mass.SetIntRule(&curved_tet_mass_rule(2, true));
    mfem::DenseMatrix local;
    mass.AssembleElementMatrix(*space.GetFE(0), *space.GetElementTransformation(0), local);
    mfem::Array<int> dofs;
    space.GetElementDofs(0, dofs);
    const int vertex = dofs.Find(0);
    // Integrate lambda_0^k * product_{i=1..3}(.6 + .8 lambda_i) using
    // integral(lambda^alpha) = product(alpha_i!) / (3 + sum(alpha_i))!.
    check(vertex >= 0 && std::abs(local(vertex, vertex)/h3 -
              (3833./2362500. + 923./1485000.)) < 1.e-14,
          "P2 material mass integrates degree nine under a cubic determinant");

    const auto &face = curved_tri_rule<5>();
    double face_moment = 0.;
    for (int q = 0; q < face.GetNPoints(); ++q) {
        const auto &point = face.IntPoint(q);
        check(point.weight > 0., "triangle rule uses positive weights");
        face_moment += point.weight * std::pow(point.x, 8);
    }
    check(std::abs(face_moment - 1./90.) < 1.e-14,
          "five-point product rule integrates degree eight on the reference triangle");

    auto extreme = descriptor;
    std::vector<double> changed(source.geometry_points_m);
    changed[12] = .250000025*h; // det J/h^3 = 1 - .9999999 y, still positive.
    extreme.geometry_points_m = changed.data();
    // For b=-.9999999, integrate ((1-y)^2/2 + b^2(1-y)^4/12)/(1+b*y)
    // from 0 to 1. This corner now converges at 32 points per axis.
    MagneticRows resolved;
    check(fullmag_fem_bernstein_rf_rows_v2(&extreme, 1u, a, vertices, 4, 5,
              collect_rows, &resolved, message, sizeof(message)) == 0 &&
          resolved.calls == 1 && resolved.stiffness.size() == 16 &&
          std::abs(resolved.stiffness[5]/(a*h) - .27083330347229572939) < 2.e-9,
          "curved RF rows beyond 24 points agree with the exact gradient integral");

    // Map x to .002*x + .998*x^2 on both cells. The determinant stays
    // positive but is small along an entire face. Even 48 points fail.
    for (int i : {0, 12, 15, 18}) changed[i] = .2505*h;
    message[0] = '\0';
    check(fullmag_fem_bernstein_rf_rows_v2(&extreme, 1u, a, vertices, 4, 5,
              collect_rows, &rejected, message, sizeof(message)) != 0 &&
          std::string(message).find("did not converge at curved element 0") != std::string::npos &&
          std::string(message).find("40 to 48") != std::string::npos &&
          rejected.calls == 0, "inconclusive stiffness quadrature must not publish partial rows");
}

// A manufactured linear potential checks both sides of the transfer with
// a discontinuous Ms. The source is uniform, the material is not.
void curved_interface_poisson_contract(fullmag::fem::Context &ctx, double total_moment)
{
    using namespace fullmag::fem;
    mfem::H1_FECollection collection(2, 3);
    mfem::FiniteElementSpace space(ctx.mfem_context.mesh, &collection);
    mfem::GridFunction potential(&space);
    mfem::FunctionCoefficient x([](const mfem::Vector &v) { return v[0]; });
    potential.ProjectCoefficient(x);
    mfem::Vector u;
    potential.GetTrueDofs(u);
    std::string error;
    if (!initialize_demag_poisson_rhs_workspace(ctx, space, error) ||
        !initialize_demag_poisson_recovery_workspace(ctx, space, error)) {
        check(false, error.c_str());
    } else {
        const auto &m = ctx.state.m_xyz;
        for (bool cached : {false, true}) {
            mfem::Vector *rhs = nullptr;
            auto assemble = cached ? assemble_demag_poisson_rhs : assemble_demag_poisson_rhs_quadrature;
            auto recover = cached ? recover_demag_poisson_field : recover_demag_poisson_field_quadrature;
            if (!assemble(ctx, m, rhs, error) || !rhs) {
                check(false, error.c_str());
                break;
            }
            check(std::abs((*rhs * u)/total_moment - 1.) < 1.e-11, "two-material Poisson work");
            std::vector<double> field;
            double energy = 0.;
            uint64_t ns = 0;
            if (!recover(ctx, u, field, energy, m, &ns, error, rhs) || field.size() != m.size()) {
                check(false, error.c_str());
                break;
            }
            for (std::size_t i = 0; i < field.size(); ++i) {
                check(std::abs(field[i]+m[i]) < 1.e-11, "DG0 recovery of -grad(x) at the interface");
            }
        }
    }
    destroy_demag_poisson_recovery_workspace(ctx);
    destroy_demag_poisson_rhs_workspace(ctx);
}

struct Dg0RfResult {
    MagneticRows rows;
    std::vector<double> moments;
};

int collect_dg0_rows(void *data, uint64_t n, const double *volumes, const double *moments,
                     const int32_t *offsets, const int32_t *columns, const double *entries,
                     uint64_t nnz)
{
    auto &out = *static_cast<Dg0RfResult *>(data);
    if (!volumes || !moments || volumes == moments || n > 14) return -1;
    out.moments.assign(moments, moments+n);
    return collect_rows(&out.rows, n, volumes, offsets, columns, entries, nnz);
}

void curved_rf_v3_contract(
    const fullmag_fem_mesh_desc &descriptor, unsigned order, const std::vector<double> &a,
    const std::vector<double> &ms, const std::vector<uint64_t> &ids,
    const MagneticRows &reference, const std::vector<double> &expected_moments)
{
    char message[512]{};
    Dg0RfResult out;
    const auto run = [&](const fullmag_fem_mesh_desc &mesh, const std::vector<double> &exchange,
                         const std::vector<double> &saturation, const std::vector<uint64_t> &index) {
        return fullmag_fem_bernstein_rf_rows_v3(&mesh, order,
            exchange.data(), exchange.size(), saturation.data(), saturation.size(),
            index.data(), index.size(), ids.size(), collect_dg0_rows, &out, message, sizeof(message));
    };
    auto duplicate = ids;
    duplicate[1] = duplicate[0];
    auto incomplete = ids;
    incomplete.pop_back();
    auto invalid = descriptor;
    invalid.geometry_points_m_len -= 3;
    auto inactive = descriptor;
    const uint32_t markers[] = {3, 0};
    inactive.cell_markers = markers;
    check(fullmag_fem_bernstein_rf_rows_v3(&descriptor, order, a.data(), a.size(),
              nullptr, ms.size(), ids.data(), ids.size(), ids.size(),
              collect_dg0_rows, &out, message, sizeof(message)) != 0 &&
          fullmag_fem_bernstein_rf_rows_v3(&descriptor, order, a.data(), a.size(),
              ms.data(), ms.size(), ids.data(), ids.size(), ids.size(),
              nullptr, &out, message, sizeof(message)) != 0 &&
          run(descriptor, {a[0]}, ms, ids) != 0 &&
          run(descriptor, a, {ms[0]}, ids) != 0 &&
          run(descriptor, {a[0], -a[1]}, ms, ids) != 0 &&
          run(descriptor, a, {ms[0], 0.}, ids) != 0 &&
          run(descriptor, a, {ms[0], std::numeric_limits<double>::quiet_NaN()}, ids) != 0 &&
          run(descriptor, a, {ms[0], std::numeric_limits<double>::min()}, ids) != 0 &&
          run(descriptor, a, ms, duplicate) != 0 &&
          run(descriptor, a, ms, incomplete) != 0 &&
          run(invalid, a, ms, ids) != 0 &&
          run(inactive, a, ms, ids) != 0 &&
          out.rows.calls == 0 && out.moments.empty(),
          "v3 must not publish incomplete, unmapped, underflowed or stale DG0 data");
    check(run(descriptor, a, ms, ids) == 0 && out.rows.calls == 1 &&
          out.rows.weights == reference.weights && out.moments == expected_moments &&
          out.rows.stiffness == reference.stiffness,
          "v3 publishes V, W and the full two-material CSR together");
}

void curved_two_material_contract(fullmag_fem_mesh_desc descriptor, double h)
{
    using namespace fullmag::fem;
    const uint32_t markers[] = {3, 5};
    descriptor.cell_markers = markers;
    const double h3 = h*h*h;
    const std::vector<double> a{7.e-12, 22.e-12}, ms{4.e5, 8.e5};
    const double total_moment = (ms[0]+ms[1])*.2*h3;
    for (unsigned order : {1u, 2u}) {
        Context ctx;
        std::string error;
        if (!import_mesh_descriptor(descriptor, ctx.mesh, error)) {
            check(false, error.c_str());
            return;
        }
        ctx.base_plan.fe_order = order;
        ctx.mfem_device.device_string_override = "cpu";
        ctx.exchange.enabled = true;
        ctx.exchange.mfem.use_consistent_mass = false;
        ctx.demag.enabled = false;
        ctx.material_fields.material.saturation_magnetisation = 1.4e6;
        ctx.material_fields.material.exchange_stiffness = 3.e-12;
        ctx.material_fields.material.damping = .5;
        ctx.material_fields.material.gyromagnetic_ratio = 2.211e5;
        ctx.material_fields.Ms_element_field = ms;
        ctx.material_fields.A_element_field = a;
        ctx.zeeman.has_external_field = true;
        ctx.zeeman.external_field_am = {2.e4, 8.e4, 0.};
        initialize_magnetic_masks(ctx);
        PreparedMfemMagnetization prepared;
        if (order == 2) {
            ctx.exchange.mfem.use_consistent_mass = true;
            check(!initialize_material_runtime(ctx, error), "P2 DG0 does not imply a consistent projection");
            ctx.exchange.mfem.use_consistent_mass = false;
            ctx.material_fields.Ms_element_field.pop_back();
            check(!initialize_material_runtime(ctx, error), "reject incomplete DG0 Ms");
            ctx.material_fields.Ms_element_field = ms;
            error.clear();
        }
        if (!initialize_material_runtime(ctx, error)) {
            check(false, error.c_str());
            return;
        }
        std::vector<double> moments;
        if (order == 2) {
            check(!compute_ms_weighted_nodal_mass(ctx, moments, error),
                  "P2 must never publish provisional vertex-only material weights");
            error.clear();
            if (!prepare_quadratic_magnetization(ctx, prepared, error)) {
                check(false, error.c_str());
                return;
            }
            std::vector<uint32_t> aliased(9, 5);
            check(!ctx.material_fields.runtime->bind_bernstein_moments(ctx.mesh, aliased, error),
                  "reject aliased P2 control indices");
            error.clear();
        } else if (!compute_node_volumes(ctx, &error)) {
            check(false, error.c_str());
            return;
        }
        const unsigned n = ctx.mesh.magnetization_dof_count();
        ctx.state.m_xyz.assign(3*n, 0.);
        for (unsigned i = 0; i < n; ++i) ctx.state.m_xyz[3*i] = 1.;
        initialize_uniform_zeeman_field(ctx);
        initialize_context_field_buffers(ctx);
        if (!context_initialize_mfem(ctx, error, order == 2 ? &prepared : nullptr) ||
            !compute_ms_weighted_nodal_mass(ctx, moments, error) || moments.size() != n) {
            check(false, error.c_str());
            context_destroy_mfem(ctx);
            return;
        }
        fullmag_fem_step_stats stats{};
        check(context_snapshot_stats_mfem(ctx, stats, error) &&
              std::abs(stats.external_energy_joules/(-kMu0*2.e4*total_moment)-1.) < 2.e-12,
              "Zeeman energy uses both DG0 moments");
        curved_interface_poisson_contract(ctx, total_moment);
        std::vector<uint64_t> ids(n);
        for (unsigned i = 0; i < n; ++i) ids[i] = i;
        char message[512]{};
        MagneticRows rf;
        std::vector<double> rf_moments{42.};
        check(assemble_bernstein_dg0_rf_rows(descriptor, order, a, {ms[0]}, ids, n, collect_rows,
                  &rf, rf_moments, message, sizeof(message)) != 0 &&
                  rf.calls == 0 && rf_moments == std::vector<double>{42.},
              "incomplete material cannot publish RF rows or moments");
        if (assemble_bernstein_dg0_rf_rows(descriptor, order, a, ms, ids, n, collect_rows,
                &rf, rf_moments, message, sizeof(message)) != 0 ||
            rf.calls != 1 || rf_moments.size() != n || rf.weights.size() != n) {
            check(false, message);
            context_destroy_mfem(ctx);
            return;
        }
        curved_rf_v3_contract(descriptor, order, a, ms, ids, rf, rf_moments);
        ctx.zeeman.regional_drives.emplace_back();
        auto &drive = ctx.zeeman.regional_drives.back();
        drive.target_kind = FULLMAG_FEM_FIELD_TARGET_ELEMENT_MARKERS;
        drive.target_element_markers = {markers[0]};
        drive.amplitude_b_t = kMu0;
        drive.direction = {1., 0., 0.};
        if (!project_regional_field_drive_bases(ctx, error)) {
            check(false, error.c_str());
            context_destroy_mfem(ctx);
            return;
        }
        auto &mesh = *ctx.mfem_context.mesh;
        std::vector<double> u(n);
        mfem::Vector unit(n), column(n);
        const auto &forms = ctx.exchange.mfem;
        const double scale = (a[0]+a[1])*h;
        std::vector<double> upper_probe(3*n, 0.);
        std::vector<std::uint8_t> upper_vertices(n, 0);
        std::fill_n(upper_vertices.begin(), 4, 1);
        for (unsigned i = 0; i < n; ++i) {
            int lo = i, hi = i;
            if (i >= 5u) {
                mfem::Array<int> ends;
                mesh.GetEdgeVertices(static_cast<int>(i)-5, ends);
                lo = ends[0];
                hi = ends[1];
            }
            const bool upper = lo != 4 && hi != 4;
            const bool lower = lo != 3 && hi != 3;
            const double local_ms = ms[0]*upper + ms[1]*lower;
            const int alpha_y = order == 1 ? (i == 2u) : (lo == 2)+(hi == 2);
            const double share = h3*(1.+.8*(1.+alpha_y)/(4.+order))/(order == 1 ? 24. : 60.);
            const double w = local_ms*share;
            check(std::abs(moments[i]/w-1.) < 2.e-12 && std::abs(rf_moments[i]/w-1.) < 2.e-12,
                  "Ms-weighted exchange and RF control moment");
            check(std::abs(rf.weights[i]/share-(upper+lower)) < 2.e-12,
                  "RF volume must not contain Ms");
            check(std::abs(drive.basis_h_xyz[3*i] - (upper ? ms[0]/local_ms : 0.)) < 2.e-12,
                  "a drive in the upper material is one third at every shared control");
            u[i] = .5*((lo == 3)+(hi == 3)-(lo == 4)-(hi == 4));
            upper_probe[3*i] = u[i];
            unit = 0.;
            unit[i] = 1.;
            forms.exchange_form->Mult(unit, column);
            for (unsigned j = 0; j < n; ++j) {
                check(std::abs((rf.stiffness[n*i+j]-column[j])/scale) < 1.e-11,
                      "DG0 RF stiffness agrees with relaxation");
            }
        }
        double energy = 0.;
        for (unsigned i = 0; i < n; ++i) for (unsigned j = 0; j < n; ++j) {
            energy += u[i]*rf.stiffness[n*i+j]*u[j];
        }
        check(std::abs(energy/scale-.2) < 1.e-11, "DG0 energy of the physical coordinate z/h");
        const auto &runtime = *ctx.material_fields.runtime;
        const auto all = runtime.ms_weighted_aos3_average_reduction(upper_probe);
        const auto by_nodes = runtime.ms_weighted_aos3_average_reduction_for_node_set(
            upper_probe, upper_vertices);
        const auto by_cell = runtime.ms_weighted_aos3_average_reduction_for_element_set(
            upper_probe, {0, 0});
        const double upper_integral = (1./24.+.8/120.)*h3;
        check(std::abs(all.denominator/total_moment - 1.) < 2.e-12 &&
              std::abs(all.weighted_component_integrals[0]/((ms[0]-ms[1])*upper_integral)-1.) < 2.e-12 &&
              std::abs(by_cell.denominator/(ms[0]*.2*h3)-1.) < 2.e-12 &&
              std::abs(by_cell.weighted_component_integrals[0]/(ms[0]*upper_integral)-1.) < 2.e-12 &&
              std::abs(by_nodes.weighted_component_integrals[0]/(ms[0]*upper_integral)-1.) < 2.e-12,
              "global and selected averages preserve separate cell contributions");
        ctx.zeeman.regional_drives.clear();
        ctx.relaxation.step_size = 1.e-8;
        fullmag_fem_step_stats trial{};
        check(run_projected_gradient_bb_step(ctx, trial, error) == FULLMAG_FEM_OK &&
              trial.total_energy_joules < stats.total_energy_joules &&
              ctx.relaxation.accepted_energy_proof.available,
              "two-material exchange and Zeeman PG-BB step");
        context_destroy_mfem(ctx);
    }
}

// Build the RAS oracle by comparing vertex pairs against canonical Tet4
// corners. It does not use FE element DOFs or the numerical operator graphs.
void check_curved_ras_halo(
    fullmag::fem::Context &ctx,
    const fullmag::fem::frequency_domain::BernsteinPoissonBlocks &blocks,
    const std::vector<uint64_t> &map, const std::vector<uint32_t> &compact,
    const std::vector<uint32_t> &free_row, bool boundary_control)
{
    using Blocks = fullmag::fem::frequency_domain::BernsteinPoissonBlocks;
    const auto &source = ctx.mesh;
    auto &mesh = *ctx.mfem_context.mesh;
    const bool robin = ctx.demag.realization == FULLMAG_FEM_DEMAG_AIRBOX_ROBIN;
    const auto n = map.size();
    if (blocks.positions.size() != n || blocks.mag_ptr.size() != n+1 ||
        blocks.phi_ptr.size() != n+1 || blocks.mag_ptr.front() || blocks.phi_ptr.front() ||
        blocks.mag_ptr.back() != blocks.mag_neighbors.size() ||
        blocks.phi_ptr.back() != blocks.phi_neighbors.size() ||
        !std::is_sorted(blocks.mag_ptr.begin(), blocks.mag_ptr.end()) ||
        !std::is_sorted(blocks.phi_ptr.begin(), blocks.phi_ptr.end())) {
        check(false, "complete RAS positions and CSR offsets");
        return;
    }
    check(blocks.mag_neighbors.size() == (boundary_control ? 164u : 100u) &&
          blocks.phi_neighbors.size() == (boundary_control ? 231u : robin ? 196u : 162u),
          "RAS incidence counts include air and exclude prescribed scalar columns");

    std::vector<std::array<uint32_t,2>> entities(compact.size());
    mfem::Array<int> ends;
    for (uint32_t j = 0; j < entities.size(); ++j) {
        if (j < source.n_nodes) entities[j] = {j,j};
        else {
            mesh.GetEdgeVertices(static_cast<int>(j)-mesh.GetNV(), ends);
            entities[j] = {static_cast<uint32_t>(ends[0]), static_cast<uint32_t>(ends[1])};
        }
    }
    bool curved = false, on_boundary = false;
    for (size_t i = 0; i < n; ++i) {
        const auto entity = entities.at(map[i]);
        const auto a = entity[0], b = entity[1];
        const size_t site = a == b ? a : fullmag::fem::geometry_edge_index(source, a, b);
        for (size_t d = 0; d < 3; ++d) {
            const double x = (a == b ? source.nodes_xyz : source.geometry_points_m).at(3*site+d);
            check(blocks.positions[i][d] == x, "RAS site matches the canonical Q2 point in meters");
            const double chord = .5*(source.nodes_xyz[3*a+d]+source.nodes_xyz[3*b+d]);
            if (std::abs(x-chord) > 1.e-15) curved = true;
        }

        std::set<uint32_t> magnetic, potential;
        for (size_t e = 0; e < source.cell_types.size(); ++e) {
            const auto first = source.cell_nodes.begin()+source.cell_offsets[e];
            const auto last = source.cell_nodes.begin()+source.cell_offsets[e+1];
            const auto contains = [&](size_t j) {
                return std::find(first,last,entities[j][0]) != last &&
                       std::find(first,last,entities[j][1]) != last;
            };
            if (!contains(map[i])) continue;
            for (size_t j = 0; j < entities.size(); ++j) {
                if (!contains(j)) continue;
                if (source.cell_markers[e]) magnetic.insert(compact[j]);
                if (free_row[j] != Blocks::fixed) potential.insert(free_row[j]);
            }
        }
        check(magnetic.count(static_cast<uint32_t>(i)) &&
              std::equal(magnetic.begin(), magnetic.end(),
                  blocks.mag_neighbors.begin()+blocks.mag_ptr[i],
                  blocks.mag_neighbors.begin()+blocks.mag_ptr[i+1]),
              "RAS compact magnetic row includes self and only magnetic cell neighbors");
        check(std::equal(potential.begin(), potential.end(),
                  blocks.phi_neighbors.begin()+blocks.phi_ptr[i],
                  blocks.phi_neighbors.begin()+blocks.phi_ptr[i+1]),
              "RAS scalar row includes all incident cells in the full mesh");
        if (free_row.at(map[i]) == Blocks::fixed) {
            on_boundary = true;
            check(map[i] == 3 && potential.size() == 20,
                  "prescribed potential at control 3 must not remove its air neighbors");
        }
    }
    check(curved && (on_boundary == boundary_control), "RAS curved edge and boundary fixture coverage");
}

// Independent live MFEM actions on the 13-cell airbox, including a
// nonconstant potential and a different tangent basis at every coefficient.
void curved_rf_poisson_blocks_contract(fullmag::fem::Context &ctx, bool boundary_control = false)
{
    using namespace fullmag::fem;
    namespace fd = fullmag::fem::frequency_domain;
    using Blocks = fd::BernsteinPoissonBlocks;
    using Pair = fd::BernsteinTangentTransfer::Endpoints;
    auto &mesh = *ctx.mfem_context.mesh;
    auto &poisson = ctx.poisson_demag;
    auto &phi = *poisson.potential_fes;
    const bool robin = ctx.demag.realization == FULLMAG_FEM_DEMAG_AIRBOX_ROBIN;
    std::vector<uint64_t> map;
    std::vector<uint32_t> compact(ctx.mesh.magnetic_node_mask.size(), Blocks::fixed);
    std::vector<Pair> edges;
    std::vector<fd::TangentFrameNode> frames;
    fd::BernsteinTangentTransfer::Measures fine;
    mfem::Array<int> ends;
    for (size_t raw = 0; raw < compact.size(); ++raw) {
        if (!ctx.mesh.magnetic_node_mask[raw]) continue;
        compact[raw] = static_cast<uint32_t>(map.size());
        map.push_back(raw);
        if (raw >= static_cast<size_t>(mesh.GetNV())) {
            mesh.GetEdgeVertices(static_cast<int>(raw)-mesh.GetNV(), ends);
            Pair pair{compact.at(ends[0]), compact.at(ends[1])};
            std::sort(pair.begin(), pair.end());
            edges.push_back(pair);
        }
        const double a = .17 * map.size();
        frames.push_back({{1.,0.,0.}, {0.,std::cos(a),std::sin(a)}, {0.,-std::sin(a),std::cos(a)}});
        const double v = ctx.integration_weights.mfem_lumped_mass.at(raw);
        fine.volume_m3.push_back(v);
        fine.moment_am2.push_back(v * ctx.material_fields.material.saturation_magnetisation);
    }
    Blocks blocks;
    std::string error;
    const auto extract = [&](size_t budget, bool ras = false) {
        return extract_demag_poisson_rf_blocks(
            ctx, map.data(), map.size(), frames, edges, fine, blocks, error, budget, ras);
    };
    constexpr size_t budget = 1024u * 1024u;
    // The Rust response provider deliberately skips the eager field.
    poisson.cpu_transfer_persistent_limit_bytes = 0;
    const auto applies = poisson.operator_lifecycle.apply_count;
    const auto rhs_builds = poisson.rhs_transfer.build_count;
    const auto recovery_builds = poisson.recovery_transfer.build_count;
    if (!extract(budget)) {
        check(false, error.c_str());
        return;
    }
    check(rhs_builds == 0 && recovery_builds == 0 &&
          poisson.operator_lifecycle.apply_count == applies &&
          poisson.rhs_transfer.build_count == rhs_builds &&
          poisson.recovery_transfer.build_count == recovery_builds,
          "RF block setup may not solve or initialize the transfer caches");
    const auto n = blocks.q_vertices.size();
    const auto basic_bytes = blocks.storage_bytes;
    check(blocks.positions.empty() && blocks.mag_ptr.empty() && blocks.phi_ptr.empty() &&
          blocks.mag_neighbors.empty() && blocks.phi_neighbors.empty(),
          "the two-level route does not allocate RAS tables");
    if (map.size() != (boundary_control ? 14u : 10u) ||
        edges.size() != (boundary_control ? 9u : 6u) || n != (robin ? 30u : 20u) ||
        blocks.coarse_count != (robin ? 8u : 4u) || blocks.k_row_ptr.size() != n+1 ||
        blocks.s_row_ptr.size() != n+1 || blocks.k_row_ptr.back() != blocks.k_value.size() ||
        blocks.s_row_ptr.back() != blocks.s_value.size() ||
        blocks.s_value.size() != (boundary_control ? 154u : 100u) ||
        blocks.storage_bytes == 0 || blocks.storage_bytes >= budget) {
        check(false, "complete free K, S and Q dimensions on the curved P2 airbox");
        return;
    }

    // Obtain Q independently by interpolating a P1 grid function into the
    // actual Lagrange space on the reference cell, including air-only edges.
    mfem::H1_FECollection p1(1, 3);
    mfem::FiniteElementSpace coarse(&mesh, &p1);
    mfem::GridFunction linear(&coarse), interpolated(&phi);
    linear = 0.;
    std::vector<int> raw_potential;
    std::vector<double> coarse_values;
    std::vector<uint32_t> row(compact.size(), Blocks::fixed);
    mfem::Array<int> dofs;
    for (size_t i = 0; i < compact.size(); ++i) {
        const int v = static_cast<int>(i);
        if (v < mesh.GetNV()) phi.GetVertexDofs(v, dofs);
        else phi.GetEdgeInteriorDofs(v-mesh.GetNV(), dofs);
        const int raw = dofs[0];
        const auto &fixed = poisson.ess_tdof_list;
        if (std::find(fixed.begin(), fixed.end(), raw) != fixed.end()) continue;
        row[i] = static_cast<uint32_t>(raw_potential.size());
        raw_potential.push_back(raw);
        if (v < mesh.GetNV()) {
            coarse.GetVertexDofs(v, dofs);
            const double value = std::sin(.37*(v+1));
            linear[dofs[0]] = value;
            coarse_values.push_back(value);
        }
    }
    mfem::GridFunctionCoefficient coefficient(&linear);
    interpolated.ProjectCoefficient(coefficient);
    check(raw_potential.size() == n, "free P2 numbering");
    for (size_t i = 0; i < n; ++i) {
        double q = 0.;
        for (auto v : blocks.q_vertices.at(i)) {
            if (v == Blocks::fixed) continue;
            check(v < blocks.coarse_count, "Q columns are free vertices");
            q += .5 * coarse_values.at(v);
        }
        check(std::abs(q - interpolated[raw_potential.at(i)]) < 2.e-13, "Q agrees with MFEM P1 interpolation");
    }
    for (size_t j = 0; j < map.size(); ++j) {
        check(blocks.magnetic_to_potential.at(j) == row.at(map[j]),
              "magnetic control is paired to the same potential entity");
    }

    std::vector<double> dm(ctx.state.m_xyz.size(), 0.);
    std::vector<std::array<double,2>> u(map.size()), adjoint(map.size());
    for (size_t j = 0; j < map.size(); ++j) {
        u[j] = {std::cos(.7*(j+1)), std::sin(.23*(j+2))};
        for (size_t d = 0; d < 3; ++d) {
            dm[3*map[j]+d] = u[j][0]*frames[j].e1[d] + u[j][1]*frames[j].e2[d];
        }
    }
    mfem::Vector potential(phi.GetNDofs()), applied(phi.GetNDofs());
    potential = 0.;
    for (size_t i = 0; i < n; ++i) potential[raw_potential.at(i)] = .001*std::cos(.51*(i+3));
    poisson.poisson_bc_op->Mult(potential, applied);
    mfem::Vector *rhs = nullptr;
    if (!assemble_demag_poisson_rhs_quadrature(ctx, dm, rhs, error) || !rhs) {
        check(false, error.c_str());
        return;
    }
    double kd = 0., ks = 0., sd = 0., ss = 0.;
    for (size_t i = 0; i < n; ++i) {
        double k = 0., s = 0.;
        for (size_t p = blocks.k_row_ptr[i]; p < blocks.k_row_ptr[i+1]; ++p) {
            const auto col = blocks.k_col.at(p);
            check(p == blocks.k_row_ptr[i] || col > blocks.k_col[p-1], "K ordered CSR");
            k += blocks.k_value[p] * potential[raw_potential.at(col)];
        }
        for (size_t p = blocks.s_row_ptr[i]; p < blocks.s_row_ptr[i+1]; ++p) {
            const auto j = blocks.s_col.at(p);
            check(p == blocks.s_row_ptr[i] || j > blocks.s_col[p-1], "S ordered CSR");
            for (size_t d = 0; d < 2; ++d) {
                s += blocks.s_value[p][d] * u.at(j)[d];
                adjoint.at(j)[d] -= blocks.s_value[p][d] * potential[raw_potential.at(i)];
            }
        }
        const int r = raw_potential.at(i);
        kd += std::abs(k - applied[r]);
        ks += std::abs(applied[r]);
        sd += std::abs(s - (*rhs)[r]);
        ss += std::abs((*rhs)[r]);
    }
    check(ks > 0. && kd < 2.e-12*ks, "K equals the conditioned MFEM action");
    check(ss > 0. && sd < 2.e-12*ss, "S equals the curved MFEM source action");
    std::vector<double> field;
    double energy = 0.;
    if (!recover_demag_poisson_field_quadrature(
            ctx, potential, field, energy, dm, nullptr, error, rhs)) {
        check(false, error.c_str());
        return;
    }
    double hd = 0., hs = 0.;
    for (size_t j = 0; j < map.size(); ++j) {
        for (size_t d = 0; d < 2; ++d) {
            const double *axis = d == 0 ? frames[j].e1 : frames[j].e2;
            double projected = 0.;
            for (size_t k = 0; k < 3; ++k) projected += axis[k]*field.at(3*map[j]+k);
            hd += std::abs(adjoint[j][d]/fine.moment_am2[j] - projected);
            hs += std::abs(projected);
        }
    }
    check(hs > 0. && hd < 2.e-12*hs, "-W^-1 S^T equals physical demag recovery");

    const auto reject = [&](size_t limit, const char *why, bool ras = false) {
        check(!extract(limit, ras) && !error.empty() && blocks.k_value.empty() &&
              blocks.s_value.empty() && blocks.storage_bytes == 0 &&
              blocks.positions.empty() && blocks.mag_ptr.empty() && blocks.phi_ptr.empty() &&
              blocks.mag_neighbors.empty() && blocks.phi_neighbors.empty(), why);
    };
    if (!extract(budget, true)) {
        check(false, error.c_str());
        return;
    }
    check_curved_ras_halo(ctx, blocks, map, compact, row, boundary_control);
    const auto extra = map.size()*sizeof(blocks.positions.front()) +
        2*(map.size()+1)*sizeof(size_t) +
        (blocks.mag_neighbors.size()+blocks.phi_neighbors.size())*sizeof(uint32_t);
    check(blocks.storage_bytes == basic_bytes + extra, "RAS resident storage is charged once");
    const auto limited = blocks.storage_bytes - 1;
    reject(limited, "insufficient RAS budget must clear the whole graph", true);
    check(extract(limited) && blocks.storage_bytes == basic_bytes && blocks.positions.empty(),
          "the smaller budget still suffices without the RAS tables");
    reject(basic_bytes - 1, "reject insufficient workspace without stale output");
    std::swap(map[0], map[1]);
    reject(budget, "reject a reordered active map");
    reject(budget, "RAS cannot reuse a reordered magnetic map", true);
    std::swap(map[0], map[1]);
    const auto last = map.back();
    map.back() = map.front();
    reject(budget, "reject duplicate compact indices");
    map.back() = last;
    std::swap(edges[0], edges[1]);
    reject(budget, "reject a different edge ordering");
    std::swap(edges[0], edges[1]);
    const double v = fine.volume_m3[0], w = fine.moment_am2[0];
    fine.volume_m3[0] *= 2.;
    fine.moment_am2[0] *= 2.;
    reject(budget, "reject a stale volume even when W/V agrees");
    fine.volume_m3[0] = v;
    reject(budget, "reject a stale magnetic moment");
    fine.moment_am2[0] = w;
    std::swap(frames[0].e1, frames[0].e2);
    reject(budget, "reject a reversed tangent frame");
    std::swap(frames[0].e1, frames[0].e2);
    ++poisson.boundary_marker;
    reject(budget, "reject a stale Poisson operator");
    --poisson.boundary_marker;
    check(poisson.ready && extract(budget), "a rejected read does not invalidate the live operator");
}

void curved_cpu_admission_contract(const fullmag_fem_mesh_desc &mesh, double h)
{
    // Four successive barycentric splits leave the last tetrahedron
    // completely enclosed by air. Use the same polynomial map on all 13 cells.
    using Point = std::array<double,3>;
    std::array<Point,8> ref{};
    for (int i = 0; i < 3; ++i) ref[i+1][i] = 1.;
    std::array<uint32_t,4> inner{0,1,2,3};
    std::vector<uint32_t> corners;
    for (uint32_t k = 0; k < 4; ++k) {
        for (auto v : inner) {
            for (int j = 0; j < 3; ++j) ref[4+k][j] += .25*ref[v][j];
        }
        for (uint32_t i = 0; i < 4; ++i) {
            if (i == k) continue;
            auto cell = inner;
            cell[i] = 4+k;
            corners.insert(corners.end(), cell.begin(), cell.end());
        }
        inner[k] = 4+k;
    }
    corners.insert(corners.end(), inner.begin(), inner.end());
    std::array<uint32_t,13> cells{}, regions{};
    std::array<uint64_t,13> ids{};
    std::array<uint32_t,14> starts{};
    std::array<std::array<bool,8>,8> edges{};
    for (size_t t = 0; t < cells.size(); ++t) {
        cells[t] = FULLMAG_FEM_CELL_TET4;
        ids[t] = t;
        starts[t+1] = static_cast<uint32_t>(4*(t+1));
        for (int i = 0; i < 4; ++i) for (int j = 0; j < 4; ++j) {
            edges[corners[4*t+i]][corners[4*t+j]] = true;
        }
    }
    regions.back() = 3;
    std::vector<double> vertices, points;
    std::vector<uint32_t> pairs;
    auto append = [&](std::vector<double> &dst, double x, double y, double z) {
        dst.insert(dst.end(), {h*x*(1.+.2*y), h*y, h*z});
    };
    for (uint32_t i = 0; i < ref.size(); ++i) {
        const auto &a = ref[i];
        append(vertices, a[0], a[1], a[2]);
        for (uint32_t j = i+1; j < ref.size(); ++j) {
            if (!edges[i][j]) continue;
            const auto &b = ref[j];
            pairs.insert(pairs.end(), {i,j});
            append(points, .5*(a[0]+b[0]), .5*(a[1]+b[1]), .5*(a[2]+b[2]));
        }
    }
    const uint32_t tri = FULLMAG_FEM_FACET_TRI3, ext = FULLMAG_FEM_FACET_ROLE_EXTERIOR;
    const uint32_t material = FULLMAG_FEM_FACET_ROLE_MATERIAL_INTERFACE;
    const uint32_t types[] = {tri,tri,tri,tri,tri,tri,tri,tri};
    const uint32_t roles[] = {ext,ext,ext,ext,material,material,material,material};
    const uint32_t offsets[] = {0,3,6,9,12,15,18,21,24};
    const uint32_t faces[] = {1,2,3, 0,3,2, 0,1,3, 0,2,1, 5,6,7, 4,7,6, 4,5,7, 4,6,5};
    const uint32_t markers[] = {17,17,17,17,18,18,18,18};
    fullmag_fem_plan_desc_v4 request{};
    request.abi_version = FULLMAG_FEM_PLAN_DESC_V4_ABI_VERSION;
    request.struct_size = sizeof(request);
    request.poisson_boundary_marker = 17;
    request.base.abi_version = FULLMAG_FEM_PLAN_DESC_V3_ABI_VERSION;
    request.base.struct_size = sizeof(request.base);
    request.base.base.abi_version = FULLMAG_FEM_PLAN_DESC_V2_ABI_VERSION;
    request.base.base.struct_size = sizeof(request.base.base);
    auto &plan = request.base.base.base;
    plan.mesh = mesh;
    auto &sub = plan.mesh;
    sub.nodes_xyz = vertices.data();
    sub.nodes_xyz_len = vertices.size();
    sub.cell_types = cells.data();
    sub.cell_offsets = starts.data();
    sub.cell_nodes = corners.data();
    sub.cell_markers = regions.data();
    sub.cell_global_ordinals = ids.data();
    sub.cell_types_len = sub.cell_markers_len = sub.cell_global_ordinals_len = cells.size();
    sub.cell_offsets_len = starts.size();
    sub.cell_nodes_len = corners.size();
    sub.geometry_edges = pairs.data();
    sub.geometry_edges_len = pairs.size();
    sub.geometry_points_m = points.data();
    sub.geometry_points_m_len = points.size();
    sub.facet_types = types;
    sub.facet_roles = roles;
    sub.facet_offsets = offsets;
    sub.facet_global_ordinals = ids.data();
    sub.facet_markers = markers;
    sub.facet_nodes = faces;
    sub.facet_types_len = sub.facet_roles_len = 8;
    sub.facet_global_ordinals_len = sub.facet_markers_len = 8;
    sub.facet_offsets_len = 9;
    sub.facet_nodes_len = 24;
    plan.material.saturation_magnetisation = 400.e3;
    plan.material.exchange_stiffness = 8.e-12;
    plan.material.damping = .008;
    plan.material.gyromagnetic_ratio = 2.211e5;
    plan.precision = FULLMAG_FEM_PRECISION_DOUBLE;
    plan.integrator = FULLMAG_FEM_INTEGRATOR_HEUN;
    plan.gpu_device_index = -1;
    plan.mfem_device_string = "cpu";
    plan.hmax = h;
    plan.dt_seconds = 1.e-15;
    plan.has_precession_enabled = 1;
    plan.enable_exchange = plan.has_external_field = plan.enable_demag = 1;
    plan.external_field_am[0] = plan.external_field_am[1] =
        .7734693876390623 / (fullmag::fem::kMu0 * std::sqrt(2.));
    plan.demag_realization = FULLMAG_FEM_DEMAG_AIRBOX_ROBIN;
    plan.poisson_boundary_marker = 17;
    plan.robin_beta_mode = 2;
    plan.demag_solver.solver = FULLMAG_FEM_LINEAR_SOLVER_CG;
    plan.demag_solver.preconditioner = FULLMAG_FEM_PRECONDITIONER_JACOBI;
    plan.demag_solver.relative_tolerance = 1.e-12;
    plan.demag_solver.max_iterations = 500;

    uint32_t edge_dofs[13*6]{};
    char message[256]{};
    uint64_t count = 0;
    if (fullmag_fem_compute_p2_tet4_edge_dofs(&plan.mesh, edge_dofs, 13*6, &count,
            message, sizeof(message)) != 0 || count != 30) {
        check(false, "P2 edge map must survive the curved native import");
        return;
    }
    const auto rejected = [](const fullmag_fem_plan_desc_v4 &bad, const char *why) {
        auto *handle = fullmag_fem_backend_create_v5(&bad, nullptr);
        check(!handle && fullmag_fem_backend_last_error(nullptr) &&
              *fullmag_fem_backend_last_error(nullptr), why);
        if (handle) fullmag_fem_backend_destroy(handle);
    };
    for (const uint32_t order : {1u,2u}) {
        plan.fe_order = order;
        const size_t n = order == 2 ? count : 8u;
        std::vector<double> m(3*n, 0.);
        for (int i = 4; i < 8; ++i) m[3*i] = 1.;
        if (order == 2) {
            for (int i = 0; i < 6; ++i) m.at(3*edge_dofs[12*6+i]) = 1.;
        }
        plan.initial_magnetization_xyz = m.data();
        plan.initial_magnetization_len = m.size();
        auto bad = request;
        auto &base = bad.base.base.base;
        base.mfem_device_string = "cuda";
        rejected(bad, "explicit CUDA may not be routed to mapped CPU");
        bad = request;
        base.use_consistent_mass = 1;
        rejected(bad, "mapped CPU requires lumped mass");
        bad = request;
        base.enable_demag = 0;
        rejected(bad, "missing common Poisson operator");
        bad = request;
        base.has_uniaxial_anisotropy = 1;
        rejected(bad, "local operator tests must not widen admission");
        bad = request;
        bad.base.base.has_rotated_interfacial_dmi = 1;
        rejected(bad, "versioned physics extension must not bypass admission");
        bad = request;
        base.field_refresh.has_demag_interval_s = 1;
        base.field_refresh.demag_interval_s = 1.e-12;
        rejected(bad, "frozen demag cannot certify every chord endpoint");
        bad = request;
        base.robin_beta_mode = 4;
        rejected(bad, "a spatial Robin beta has no certified coercivity here");
        bad = request;
        base.initial_magnetization_len -= 3;
        rejected(bad, "incomplete coefficient table cannot change field order");
        bad = request;
        base.mesh.geometry_points_m_len -= 3;
        rejected(bad, "incomplete geometry cannot be flattened");
        bad = request;
        auto two_magnets = regions;
        two_magnets.front() = 4;
        base.mesh.cell_markers = two_magnets.data();
        rejected(bad, "a single magnetic material is required");
        two_magnets.fill(3);
        rejected(bad, "an air domain is required");

        bad = request;
        const uint32_t partial[] = {17,17,17,19,18,18,18,18};
        base.mesh.facet_markers = partial;
        rejected(bad, "RF and PG-BB both require complete exterior coverage");
        auto *legacy = fullmag_fem_backend_create_v4(&request.base, nullptr);
        check(!legacy, "legacy creation without a canonical Poisson selector must fail closed");
        if (legacy) fullmag_fem_backend_destroy(legacy);
#ifndef MFEM_USE_MPI
        rejected(request, "mapped Poisson requires an MPI/Hypre-enabled runtime");
        continue;
#endif
        // A second material occupies cell 11. Its face with cell 12 has
        // three shared P1 controls and six shared Bernstein P2 controls.
        {
            auto joint = request;
            auto &local = joint.base.base.base;
            auto marked = regions;
            marked[11] = 5;
            local.mesh.cell_markers = marked.data();
            // The common face {4,5,7} is already in the base descriptor.
            // Add all three remaining material boundaries of cell 11.
            const uint32_t joint_faces[] = {
                1,2,3, 0,3,2, 0,1,3, 0,2,1, 5,6,7, 4,7,6, 4,5,7, 4,6,5,
                5,7,3, 4,3,7, 4,5,3};
            const uint32_t joint_types[] = {tri,tri,tri,tri,tri,tri,tri,tri,tri,tri,tri};
            const uint32_t joint_roles[] = {
                ext,ext,ext,ext,material,material,material,material,material,material,material};
            const uint32_t joint_markers[] = {17,17,17,17,18,18,19,18,18,18,18};
            const uint32_t joint_offsets[] = {0,3,6,9,12,15,18,21,24,27,30,33};
            auto &topology = local.mesh;
            topology.facet_types = joint_types;
            topology.facet_roles = joint_roles;
            topology.facet_nodes = joint_faces;
            topology.facet_markers = joint_markers;
            topology.facet_offsets = joint_offsets;
            topology.facet_types_len = topology.facet_roles_len = topology.facet_markers_len = 11;
            topology.facet_global_ordinals_len = 11;
            topology.facet_nodes_len = 33;
            topology.facet_offsets_len = 12;
            std::array<double,13> ms{}, a{};
            ms[11] = 4.e5;  ms[12] = 8.e5;
            a[11] = 7.e-12; a[12] = 22.e-12;
            local.ms_element_field = ms.data();
            local.ms_element_field_len = ms.size();
            local.a_element_field = a.data();
            local.a_element_field_len = a.size();
            auto initial = m;
            for (int j = 0; j < 4; ++j) initial.at(3*corners[4*11+j]) = 1.;
            if (order == 2) {
                for (int i = 0; i < 6; ++i) initial.at(3*edge_dofs[11*6+i]) = 1.;
            }
            local.initial_magnetization_xyz = initial.data();
            local.ms_element_field_len--;
            rejected(joint, "mapped DG0 must not truncate an element field");
            local.ms_element_field_len++;
            a[0] = 4.e-12;
            rejected(joint, "mapped DG0 must exclude exchange from air");
            a[0] = 0.;
            enum class Measurement { Initial, Equilibrium, Perturbed, MissingBound };
            const auto measure = [&](fullmag_fem_backend *subject, const char *label,
                                     Measurement expected, bool requested) {
                if (!subject) return false;
                auto &poisson = subject->context.poisson_demag;
                const bool saved = poisson.residual_dual_norm_requested;
                const auto before = poisson.operator_lifecycle.apply_count;
                poisson.residual_dual_norm_requested = requested;
                poisson.last_residual_dual_norm = 1.; // A finite but stale certificate.
                double torque = -1., upper = -1.;
                const int rc = fullmag_fem_backend_mapped_dg0_stationarity_v1(
                    subject, &torque, &upper);
                const bool after = poisson.residual_dual_norm_requested;
                poisson.residual_dual_norm_requested = saved;
                const double residual = poisson.last_residual_dual_norm;
                const auto applies = poisson.operator_lifecycle.apply_count - before;
                const double initial_torque = order == 1 ? 442617.3848 : 479512.76105;
                const bool ok = after == requested && applies == 1 &&
                    (expected == Measurement::MissingBound
                        ? rc == FULLMAG_FEM_ERR_UNAVAILABLE && !std::isfinite(residual) &&
                          torque == -1. && upper == -1.
                        : rc == FULLMAG_FEM_OK && std::isfinite(residual) &&
                          residual >= 0. && residual != 1. &&
                          torque >= 0. && upper >= torque && std::isfinite(upper) &&
                          (expected == Measurement::Initial ? std::abs(torque-initial_torque) < .02
                           : expected == Measurement::Equilibrium ? upper <= .003 : torque > .003));
                if (!ok) {
                    const char *why = rc == FULLMAG_FEM_OK ? nullptr
                        : fullmag_fem_backend_last_error(subject);
                    std::ostringstream report;
                    report << std::setprecision(17) << "DG0 P" << order << ' ' << label
                           << " rc=" << rc << " torque_Apm=" << torque << " upper_Apm=" << upper
                           << " residual_dual_norm=" << residual << " applies=" << applies
                           << " request=" << requested << " restored=" << after
                           << " step=" << subject->context.state.step_count
                           << " error=" << (why ? why : "(none)");
                    std::cerr << report.str() << '\n';
                }
                return ok;
            };
            auto *aux = fullmag_fem_backend_create_v5(&joint, nullptr);
            if (!aux) {
                check(false, fullmag_fem_backend_last_error(nullptr));
            } else {
                auto &state = aux->context;
                std::vector<double> moment;
                std::string detail;
                std::vector<double> drive(3*n, 0.), image(3*n), probe(3*n, 0.), adjoint(3*n);
                for (size_t i = 0; i < n; ++i) drive[3*i+1] = initial[3*i];
                probe[3*4+1] = 1.;
                const int direct = fullmag_fem_backend_apply_demag_tangent_f64(
                    aux, drive.data(), drive.size(), image.data(), image.size());
                const int dual = fullmag_fem_backend_apply_demag_tangent_f64(
                    aux, probe.data(), probe.size(), adjoint.data(), adjoint.size());
                if (direct != FULLMAG_FEM_OK || dual != FULLMAG_FEM_OK ||
                    !fullmag::fem::compute_ms_weighted_nodal_mass(state, moment, detail) ||
                    moment.size() != n) {
                    check(false, "mapped two-material Poisson tangent must be available");
                } else {
                    double mutual = 0., self = 0., scale = 0., total = 0.;
                    for (size_t i = 0; i < n; ++i) {
                        total += moment[i];
                        mutual += moment[i]*drive[3*i+1]*adjoint[3*i+1];
                        self += moment[i]*drive[3*i+1]*image[3*i+1];
                        scale += moment[i]*(std::abs(image[3*i+1]) + std::abs(adjoint[3*i+1]));
                    }
                    check(self < 0. && scale > 0. && std::isfinite(scale) &&
                          std::abs(mutual - moment[4]*image[3*4+1]) < 1.e-8*scale,
                          "mapped DG0 tangent is reciprocal in W on the shared airbox");
                    // Independent 30x30 P2 Poisson solve on the reference
                    // simplex, beta=4/h. A nodal Ms interpolant changes Q
                    // at the interface even when the action is reciprocal.
                    check(total > 0. && std::abs(self / total + 49870.19781322892) < .005,
                          "the demag source must use the one-sided Ms of each cell");
                }
                std::vector<double> volume(n), weights(n);
                check(fullmag_fem_backend_copy_mapped_dg0_measures_v1(
                          aux, volume.data(), weights.data(), n-1) != FULLMAG_FEM_OK &&
                      fullmag_fem_backend_copy_mapped_dg0_measures_v1(
                          aux, volume.data(), weights.data(), n) == FULLMAG_FEM_OK &&
                      weights == moment && volume == state.integration_weights.mfem_lumped_mass &&
                      volume[0] == 0. && weights[0] == 0. &&
                      weights[4] > ms[11]*volume[4] && weights[4] < ms[12]*volume[4],
                      "full controls must preserve both independent interface moments");
                double torque = 0., upper = 0.;
                const auto inspect = [&]() {
                    return fullmag_fem_backend_mapped_dg0_stationarity_v1(aux, &torque, &upper);
                };
                for (bool requested : {false, true}) {
                    check(measure(aux, "initial", Measurement::Initial, requested) &&
                          state.state.m_xyz == initial && !state.state.step_count,
                          "fresh DG0 torque must agree with the independent dense solve");
                }
                fullmag_fem_step_stats stats{};
                state.relaxation.step_size = 1.e-8;
                check(fullmag::fem::context_snapshot_stats_mfem(state, stats, detail) &&
                      std::abs(stats.total_energy_joules / -7.0160785928264e-22 - 1.) < 1.e-8,
                      "DG0 initial energy must include both magnetic cells");
                const double initial_energy = stats.total_energy_joules;
                const auto pg = [&]() {
                    return fullmag_fem_backend_relax_step(
                        aux, FULLMAG_FEM_RELAX_PROJECTED_GRADIENT_BB, &stats);
                };
                auto &volumes = state.integration_weights.mfem_lumped_mass;
                const double shared_volume = volumes[4];
                volumes[4] = 0.;
                check(inspect() != FULLMAG_FEM_OK && pg() != FULLMAG_FEM_OK &&
                      !state.state.step_count && state.state.m_xyz == initial,
                      "zero DG0 mass cannot enter the PG-BB metric");
                volumes[4] = shared_volume;
                state.material_fields.Ms_element_field[11] *= 2.;
                check(inspect() != FULLMAG_FEM_OK && pg() != FULLMAG_FEM_OK &&
                      !state.state.step_count && state.state.m_xyz == initial,
                      "stale DG0 moments must not advance the producer");
                state.material_fields.Ms_element_field[11] = ms[11];
                const auto &proof = state.relaxation.accepted_energy_proof;
                check(pg() == FULLMAG_FEM_OK && stats.step == 1 && proof.available &&
                      stats.total_energy_joules < initial_energy &&
                      proof.delta_upper_j <= proof.armijo_rhs_j && proof.armijo_rhs_j < 0. &&
                      fullmag::fem::demag_poisson_error_norm_available(state),
                      "mapped DG0 PG-BB must prove strict descent");
                const auto accepted = state.state.m_xyz;
                state.poisson_demag.error_inverse_diagonal.clear();
                for (bool requested : {false, true}) {
                    check(measure(aux, "no bound", Measurement::MissingBound, requested) &&
                          state.state.step_count == 1 && state.state.m_xyz == accepted,
                          "DG0 handoff must reject stale evidence and restore the request on failure");
                }
                check(pg() != FULLMAG_FEM_OK && state.state.step_count == 1 &&
                      state.state.m_xyz == accepted && !proof.available,
                      "an unavailable Poisson bound forbids a new step");
                fullmag_fem_backend_destroy(aux);
            }

            // Independent tangent Newton solution with 14-point Duffy rules.
            // Global vertices 3..7 then 34,35,37,45,46,47,56,57,67.
            const double stationary_p1[] = {
                    0.68232329304731687, 0.72541550765690488, -0.090593956840069892,
                    0.6824183011895264, 0.72552604284567512, -0.088978780359682846,
                    0.68256414722809311, 0.72537710844685932, -0.089074325481922151,
                    0.68253517302735001, 0.72537261153998966, -0.089332592082513276,
                    0.68241904999155267, 0.72545263673387239, -0.089569593414836307};
            const double stationary_p2[] = {
                    0.68632230029018304, 0.72216808833222024, -0.08622616957153198,
                    0.68240356541093106, 0.72556197345627971, -0.088798629430178633,
                    0.68267258038392808, 0.72528276237221001, -0.089011586873202264,
                    0.68236119711962717, 0.72552668329985992, -0.089410449531217448,
                    0.68230142212502476, 0.72554156528762181, -0.089745230548238478,
                    0.68109187481320355, 0.72650612212000876, -0.09111922182274565,
                    0.68147993803775109, 0.72615790558803883, -0.090993352526741608,
                    0.6827060866639203, 0.72516762517490474, -0.08969010330144947,
                    0.68253580444916229, 0.72541423938669836, -0.088989083262795712,
                    0.682470285106893, 0.72542946816189258, -0.089366641810408348,
                    0.68220339514825923, 0.72566082537202103, -0.089525941316388982,
                    0.68231293574345231, 0.72557786579169914, -0.089363406326720171,
                    0.68225405103817593, 0.7256118425316781, -0.089536941090152491,
                    0.68237458335816459, 0.72549741128823675, -0.089545710119683361};
            std::vector<double> equilibrium(3*n, 0.);
            const double *reference = order == 1 ? stationary_p1 : stationary_p2;
            std::copy_n(reference, 15, equilibrium.data()+9);
            if (order == 2) {
                const int local_edges[] = {11*6+2,11*6+4,11*6+5,12*6+0,12*6+1,12*6+2,
                                           12*6+3,12*6+4,12*6+5};
                for (int i = 0; i < 9; ++i) {
                    std::copy_n(reference+15+3*i, 3,
                                equilibrium.data()+3*edge_dofs[local_edges[i]]);
                }
            }
            local.initial_magnetization_xyz = equilibrium.data();
            local.demag_solver.relative_tolerance = 1.e-14;
            const auto verify = [&](const char *label, bool stationary) {
                auto *candidate = fullmag_fem_backend_create_v5(&joint, nullptr);
                auto invalid = equilibrium;
                invalid[12] += 1.e-10;
                check(candidate && fullmag_fem_backend_upload_magnetization_f64(
                          candidate, invalid.data(), invalid.size()) == FULLMAG_FEM_ERR_INVALID,
                      "do not renormalize an incompatible handoff");
                invalid = equilibrium;
                invalid[0] = 1.e-24;
                check(candidate && fullmag_fem_backend_upload_magnetization_f64(
                          candidate, invalid.data(), invalid.size()) == FULLMAG_FEM_ERR_INVALID,
                      "nonzero coefficients in air must invalidate the handoff");
                check(candidate && fullmag_fem_backend_upload_magnetization_f64(
                          candidate, equilibrium.data(), equilibrium.size()) == FULLMAG_FEM_OK &&
                      candidate->context.state.m_xyz == equilibrium,
                      "an exact DG0 upload must preserve all control values");
                const auto expected = stationary ? Measurement::Equilibrium : Measurement::Perturbed;
                check(measure(candidate, label, expected, false) &&
                      candidate->context.state.m_xyz == equilibrium &&
                      candidate->context.state.step_count == 0,
                      "DG0 handoff requires stationarity for this field and this material");
                if (stationary) {
                    fullmag_fem_step_stats snapshot{};
                    std::string error;
                    const double target = order == 1 ? -1.019981616496171e-21 : -1.0199864973468238e-21;
                    check(candidate && fullmag::fem::context_snapshot_stats_mfem(
                              candidate->context, snapshot, error) &&
                          std::abs(snapshot.total_energy_joules/target-1.) < 1.e-8,
                          "DG0 stationary energy disagrees with the dense reference");
                }
                if (candidate) fullmag_fem_backend_destroy(candidate);
            };
            verify("equilibrium", true);
            local.external_field_am[2] += 100.;
            verify("Hz +100 A/m", false);
            local.external_field_am[2] -= 100.;
            a[11] *= 1.1;
            verify("A +10%", false);
            a[11] = 7.e-12;
            ms[12] *= .9;
            verify("Ms -10%", false);
            ms[12] = 8.e5;
            auto scaled_vertices = vertices;
            auto scaled_points = points;
            for (double &x : scaled_vertices) x *= 1.01;
            for (double &x : scaled_points) x *= 1.01;
            topology.nodes_xyz = scaled_vertices.data();
            topology.geometry_points_m = scaled_points.data();
            local.hmax *= 1.01;
            verify("geometry +1%", false);
        }
        // A uniform material is the constant case of the same V/W and
        // stationarity ABI. Only cell 12 is magnetic. Reference controls
        // solve the Dirichlet problem with 14-point Duffy rules per axis
        // and ten independent dense tangent Newton corrections. Vertices
        // 4..7 precede the Bernstein controls on 45,46,47,56,57,67.
        {
            const double stationary_p1[] = {
                0.70319676648215568, 0.71043818353519184, -0.028140628711134728,
                0.70318373897251252, 0.71044870164178942, -0.028200559925879748,
                0.70311076565554387, 0.71051193739577634, -0.028426009874326249,
                0.7030712595640124, 0.71054435997763676, -0.028592245085754593};
            const double stationary_p2[] = {
                0.70321005939033998, 0.71042728741196126, -0.028083476863044042,
                0.70318439353031714, 0.71044755437223017, -0.028213138462731546,
                0.70311198443957046, 0.71051173158036218, -0.028400996886104927,
                0.70303752967852051, 0.71057220617283767, -0.028729282590933759,
                0.70318543624353669, 0.71044751522848315, -0.028188124461578739,
                0.70314373938660601, 0.71048300433362876, -0.028333413392698518,
                0.70314121551616848, 0.71048541280712108, -0.028335652996536859,
                0.70314351518502305, 0.71048343941549708, -0.028328066816768017,
                0.70314082961435587, 0.71048593214953348, -0.02833220688269918,
                0.70310737038894189, 0.71051412684219362, -0.028455250173257694};
            const double *reference = order == 1 ? stationary_p1 : stationary_p2;
            std::vector<double> equilibrium(3*n, 0.), expected_v(n, 0.);
            // |det J| = h^3 (1 + 0.2 y) / 4^4 on the last simplex.
            // Under B_alpha, E[y] = sum((1+alpha_i)y_i)/(4+order).
            const double sum_y = ref[4][1]+ref[5][1]+ref[6][1]+ref[7][1];
            const double share = h*h*h/(6.*256.*(order == 1 ? 4. : 10.));
            const auto bind = [&](size_t i, double alpha_y) {
                std::copy_n(reference, 3, equilibrium.data()+3*i);
                reference += 3;
                expected_v.at(i) = share*(1.+.2*(sum_y+alpha_y)/(4.+order));
            };
            for (size_t i = 4; i < 8; ++i) bind(i, order*ref[i][1]);
            if (order == 2) {
                int edge = 12*6;
                for (size_t i = 4; i < 8; ++i) {
                    for (size_t j = i+1; j < 8; ++j) {
                        bind(edge_dofs[edge++], ref[i][1]+ref[j][1]);
                    }
                }
            }

            auto target = request;
            auto &local = target.base.base.base;
            local.demag_solver.relative_tolerance = 1.e-14;
            local.demag_realization = FULLMAG_FEM_DEMAG_AIRBOX_DIRICHLET;
            local.robin_beta_mode = 0;
            const auto verify = [&](const char *label, double expected_torque) {
                auto *candidate = fullmag_fem_backend_create_v5(&target, nullptr);
                if (!candidate) {
                    check(false, fullmag_fem_backend_last_error(nullptr));
                    return;
                }
                auto &state = candidate->context;
                auto &poisson = state.poisson_demag;
                std::vector<double> v(n), w(n);
                bool valid = fullmag_fem_backend_copy_mapped_dg0_measures_v1(
                    candidate, v.data(), w.data(), n) == FULLMAG_FEM_OK;
                for (size_t i = 0; i < n; ++i) {
                    const double vi = expected_v[i], wi = vi*local.material.saturation_magnetisation;
                    valid = valid && std::abs(v[i]-vi) <= 1.e-12*vi &&
                            std::abs(w[i]-wi) <= 1.e-12*wi;
                }
                check(valid, "uniform mapped V and W must agree on every active and air control");

                auto invalid = equilibrium;
                invalid[12] += 1.e-10;
                check(fullmag_fem_backend_upload_magnetization_f64(
                          candidate, invalid.data(), invalid.size()) == FULLMAG_FEM_ERR_INVALID,
                      "do not renormalize an incompatible uniform-material RF handoff");
                invalid = equilibrium;
                invalid[0] = 1.e-24;
                check(fullmag_fem_backend_upload_magnetization_f64(
                          candidate, invalid.data(), invalid.size()) == FULLMAG_FEM_ERR_INVALID &&
                      state.state.m_xyz == m, "nonzero air must not replace the previous state");
                const int uploaded = fullmag_fem_backend_upload_magnetization_f64(
                    candidate, equilibrium.data(), equilibrium.size());
                const auto before = poisson.operator_lifecycle.apply_count;
                poisson.last_residual_dual_norm = 1.;
                double torque = -1., upper = -1.;
                const int rc = uploaded == FULLMAG_FEM_OK
                    ? fullmag_fem_backend_mapped_dg0_stationarity_v1(candidate, &torque, &upper)
                    : uploaded;
                const bool ok = rc == FULLMAG_FEM_OK && state.state.m_xyz == equilibrium &&
                    !state.state.step_count && !poisson.residual_dual_norm_requested &&
                    poisson.operator_lifecycle.apply_count == before+1 &&
                    fullmag::fem::demag_poisson_error_norm_available(state) &&
                    poisson.last_residual_dual_norm != 1. &&
                    torque >= 0. && upper >= torque && std::isfinite(upper) &&
                    (expected_torque == 0. ? upper <= .003
                        : torque > .003 && std::abs(torque-expected_torque) < .02);
                if (!ok) {
                    const char *why = rc == FULLMAG_FEM_OK ? nullptr
                        : fullmag_fem_backend_last_error(candidate);
                    std::ostringstream report;
                    report << std::setprecision(17) << "uniform P" << order << ' ' << label
                           << " rc=" << rc << " torque_Apm=" << torque << " upper_Apm=" << upper
                           << " expected_Apm=" << expected_torque
                           << " residual_dual_norm=" << poisson.last_residual_dual_norm
                           << " error=" << (why ? why : "(none)");
                    check(false, report.str().c_str());
                }
                if (expected_torque == 0.) {
                    fullmag_fem_step_stats snapshot{};
                    std::string error;
                    const double energy = order == 1 ? -3.583944940101713e-22 : -3.5839453012534054e-22;
                    check(fullmag::fem::context_snapshot_stats_mfem(state, snapshot, error) &&
                          std::abs(snapshot.total_energy_joules/energy-1.) < 1.e-8,
                          "uniform stationary energy disagrees with the dense reference");
                    state.material_fields.A_element_field.assign(13, 0.);
                    check(fullmag_fem_backend_copy_mapped_dg0_measures_v1(
                              candidate, v.data(), w.data(), n) == FULLMAG_FEM_ERR_UNAVAILABLE,
                          "incomplete DG0 coefficients must not select uniform material");
                    state.material_fields.A_element_field.clear();
                    poisson.error_inverse_diagonal.clear();
                    torque = upper = -1.;
                    check(fullmag_fem_backend_mapped_dg0_stationarity_v1(
                              candidate, &torque, &upper) == FULLMAG_FEM_ERR_UNAVAILABLE &&
                          torque == -1. && upper == -1. && state.state.m_xyz == equilibrium &&
                          !state.state.step_count && !poisson.residual_dual_norm_requested,
                          "a uniform handoff also requires an independent residual bound");
                }
                fullmag_fem_backend_destroy(candidate);
            };
            verify("Dirichlet", 0.);
            local.external_field_am[2] += 100.;
            verify("Hz +100 A/m", order == 1 ? 99.960397 : 99.960558);
            local.external_field_am[2] -= 100.;
            local.material.exchange_stiffness = 8.8e-12;
            verify("A +10%", order == 1 ? 678.548484 : 1133.804217);
            local.material.exchange_stiffness = 8.e-12;
            local.material.saturation_magnetisation = 360.e3;
            verify("Ms -10%", order == 1 ? 3214.579437 : 4182.269970);
            local.material.saturation_magnetisation = 400.e3;
            local.demag_realization = FULLMAG_FEM_DEMAG_AIRBOX_ROBIN;
            local.robin_beta_mode = 2;
            verify("Robin", order == 1 ? 437.482828 : 451.594617);
        }

        auto *handle = fullmag_fem_backend_create_v5(&request, nullptr);
        if (!handle) {
            check(false, fullmag_fem_backend_last_error(nullptr));
            continue;
        }
        auto &ctx = handle->context;
        check(ctx.mesh.geometry_edges.size() == sub.geometry_edges_len &&
              ctx.mesh.magnetization_dof_count() == n && ctx.poisson_demag.potential_order == 2 &&
              ctx.poisson_demag.potential_true_dof_count == count, "independent geometry and field order");
        fullmag_fem_step_stats stats{};
        check(fullmag_fem_backend_step(handle, 1.e-15, &stats) != FULLMAG_FEM_OK &&
              fullmag_fem_backend_relax_step(handle, FULLMAG_FEM_RELAX_NONLINEAR_CG, &stats) != FULLMAG_FEM_OK &&
              fullmag_fem_backend_set_thermal_v1(handle, 2., 1u) != FULLMAG_FEM_OK &&
              fullmag_fem_backend_set_gpu_execution_request_v1(handle,
                  FULLMAG_FEM_GPU_EXECUTION_REQUEST_STRICT_DEVICE) != FULLMAG_FEM_OK &&
              ctx.state.step_count == 0 && ctx.state.m_xyz == m,
              "an admitted handle cannot be reused for unqualified physics");
        std::vector<double> delta(m.size(), 0.), response(m.size());
        for (size_t i = 0; i < n; ++i) delta[3*i+1] = m[3*i];
        check(fullmag_fem_backend_apply_demag_tangent_f64(handle, delta.data(), delta.size(),
                  response.data(), response.size()) == FULLMAG_FEM_OK &&
              std::all_of(response.begin(), response.end(), [](double x) { return std::isfinite(x); }) &&
              std::any_of(response.begin(), response.end(), [](double x) { return x != 0.; }),
              "mapped Poisson provides a nonzero RF tangent action");
        std::vector<double> localized(m.size(), 0.), image(m.size());
        localized[3*4+1] = 1.;
        const auto &weights = ctx.integration_weights.mfem_lumped_mass;
        const int action = fullmag_fem_backend_apply_demag_tangent_f64(
            handle, localized.data(), localized.size(), image.data(), image.size());
        double mutual = 0., self = 0., scale = 0.;
        for (size_t i = 0; i < n; ++i) {
            mutual += weights.at(i)*delta[3*i+1]*image[3*i+1];
            self += weights.at(i)*delta[3*i+1]*response[3*i+1];
            scale += weights.at(i)*(std::abs(response[3*i+1]) + std::abs(image[3*i+1]));
        }
        check(action == FULLMAG_FEM_OK && self < 0. && scale > 0. &&
              std::abs(mutual - weights.at(4)*response[3*4+1]) < 1.e-8*scale,
              "mapped Poisson tangent must be reciprocal in the same PG-BB measure");
        ctx.relaxation.step_size = 1.e-8;
        const int rc = fullmag_fem_backend_relax_step(
            handle, FULLMAG_FEM_RELAX_PROJECTED_GRADIENT_BB, &stats);
        const auto &proof = ctx.relaxation.accepted_energy_proof;
        check(rc == FULLMAG_FEM_OK && stats.step == 1 && proof.available &&
              proof.delta_upper_j <= proof.armijo_rhs_j && proof.armijo_rhs_j < 0. &&
              fullmag::fem::demag_poisson_error_norm_available(ctx),
              "mapped PG-BB accepts only a certified step with a bounded Poisson residual");
        const auto accepted = ctx.state.m_xyz;
        const auto step = ctx.state.step_count;
        ctx.poisson_demag.error_inverse_diagonal.clear();
        check(fullmag_fem_backend_relax_step(handle, FULLMAG_FEM_RELAX_PROJECTED_GRADIENT_BB,
                                            &stats) != FULLMAG_FEM_OK &&
              step == ctx.state.step_count && ctx.state.m_xyz == accepted && !proof.available,
              "losing the residual bound cannot downgrade the chord or advance PG-BB");
        fullmag_fem_backend_destroy(handle);

        if (order == 2u) {
            for (bool robin : {true, false}) {
                auto trial = request;
                auto &bc = trial.base.base.base;
                bc.demag_realization = robin ? FULLMAG_FEM_DEMAG_AIRBOX_ROBIN
                                             : FULLMAG_FEM_DEMAG_AIRBOX_DIRICHLET;
                bc.robin_beta_mode = robin ? 2 : 0;
                bc.eager_initial_effective_field = 0;
                auto *subject = fullmag_fem_backend_create_v5(&trial, nullptr);
                if (!subject) {
                    check(false, fullmag_fem_backend_last_error(nullptr));
                } else {
                    curved_rf_poisson_blocks_contract(subject->context);
                    fullmag_fem_backend_destroy(subject);
                }
            }
            // Cells 11 and 12 share a magnetic face. Vertex 3 is magnetic
            // and Dirichlet-fixed in phi, with additional incident air cells.
            auto adjacent = request;
            auto &local = adjacent.base.base.base;
            local.demag_realization = FULLMAG_FEM_DEMAG_AIRBOX_DIRICHLET;
            local.robin_beta_mode = 0;
            local.eager_initial_effective_field = 0;
            auto marks = regions;
            marks[11] = marks[12];
            auto initial = m;
            initial[3*3] = 1.;
            for (int i = 0; i < 6; ++i) initial.at(3*edge_dofs[11*6+i]) = 1.;
            local.initial_magnetization_xyz = initial.data();
            const uint32_t nodes[] = {
                1,2,3, 0,3,2, 0,1,3, 0,2,1, 5,6,7, 4,7,6, 4,6,5, 5,7,3, 4,3,7, 4,5,3};
            const uint32_t kind[] = {tri,tri,tri,tri,tri,tri,tri,tri,tri,tri};
            const uint32_t role[] = {
                ext,ext,ext,ext,material,material,material,material,material,material};
            const uint32_t marker[] = {17,17,17,17,18,18,18,18,18,18};
            const uint32_t offset[] = {0,3,6,9,12,15,18,21,24,27,30};
            auto &joint = local.mesh;
            joint.cell_markers = marks.data();
            joint.facet_nodes = nodes;
            joint.facet_types = kind;
            joint.facet_roles = role;
            joint.facet_markers = marker;
            joint.facet_offsets = offset;
            joint.facet_types_len = joint.facet_roles_len = joint.facet_markers_len = 10;
            joint.facet_global_ordinals_len = 10;
            joint.facet_nodes_len = 30;
            joint.facet_offsets_len = 11;
            auto *subject = fullmag_fem_backend_create_v5(&adjacent, nullptr);
            if (!subject) {
                check(false, fullmag_fem_backend_last_error(nullptr));
            } else {
                curved_rf_poisson_blocks_contract(subject->context, true);
                fullmag_fem_backend_destroy(subject);
            }
            // Accepted by the layout loader (1e-8), outside the sphere
            // roundoff budget. It must not be silently renormalized.
            m[3*4] += 3.e-9;
            handle = fullmag_fem_backend_create_v5(&request, nullptr);
            check(handle && fullmag_fem_backend_relax_step(
                      handle, FULLMAG_FEM_RELAX_PROJECTED_GRADIENT_BB, &stats) != FULLMAG_FEM_OK &&
                  !handle->context.relaxation.accepted_energy_proof.available &&
                  handle->context.state.m_xyz == m && handle->context.state.step_count == 0,
                  "mapped P2 may not take a stored-coordinate first step");
            if (handle) fullmag_fem_backend_destroy(handle);
        }
    }
#ifdef MFEM_USE_MPI
    // Dirichlet eliminates the four outer vertices and six outer edges.
    std::array<double,24> m{};
    for (size_t i = 0; i < 8; ++i) m[3*i] = 1.;
    plan.fe_order = 1;
    plan.initial_magnetization_xyz = m.data();
    plan.initial_magnetization_len = m.size();
    plan.demag_realization = FULLMAG_FEM_DEMAG_AIRBOX_DIRICHLET;
    plan.robin_beta_mode = 0;
    auto *handle = fullmag_fem_backend_create_v5(&request, nullptr);
    if (!handle) {
        check(false, fullmag_fem_backend_last_error(nullptr));
        return;
    }
    auto &ctx = handle->context;
    fullmag::fem::build_demag_poisson_error_weights(ctx);
    const auto &weights = ctx.poisson_demag.error_inverse_diagonal;
    std::vector<double> rhs(count, 0.), x(count, 0.);
    check(ctx.state.m_xyz.at(9) == 0. && weights.size() == count &&
          std::count(weights.begin(), weights.end(), 0.) == 10 &&
          fullmag::fem::demag_poisson_error_norm(ctx, rhs.data(), x.data()) == 0.,
          "separate twenty free and ten eliminated Dirichlet controls and zero inactive air");
    x[0] = 1.e-30;
    check(!std::isfinite(fullmag::fem::demag_poisson_error_norm(ctx, rhs.data(), x.data())),
          "a nonzero eliminated potential cannot carry a certificate");
    fullmag_fem_backend_destroy(handle);
#endif
}

void open_cpu_v3_rejects_mismatched_measures()
{
    fullmag_fem_frequency_domain_driven_response_request request{};
    request.abi_version = FULLMAG_FEM_FREQUENCY_DOMAIN_ABI_VERSION;
    request.struct_size = sizeof(request);
    request.requested_execution_lane = FULLMAG_FEM_FREQUENCY_DOMAIN_EXECUTION_PRODUCTION_CPU;
    request.phase_convention = FULLMAG_FEM_FREQUENCY_DOMAIN_PHASE_EXP_I_OMEGA_T;
    request.gamma0 = 2.211e5;
    request.mfem_operator_enabled = 1;
    request.node_count = 1;
    const double ms = 6.e5, v = 2.e-25, w = ms*v;
    const double longitudinal = 0., scale = 2./(fullmag::fem::kMu0*w);
    request.mfem_observable_ms_field = &ms;
    request.mfem_observable_ms_field_len = 1;
    const auto rejected = [&](double supplied_volume, double moment, double supplied_scale) {
        fullmag_fem_frequency_domain_solve_result result{};
        const int status = fullmag_fem_frequency_domain_solve_driven_response_open_cpu_v3(
            &request, nullptr, nullptr, nullptr, &supplied_scale, &longitudinal,
            &supplied_volume, &moment, 1, v, 0., &result);
        const char *why = fullmag_fem_backend_last_error(nullptr);
        const bool right_error = why && std::string(why).find("DG0 RF volume") != std::string::npos;
        fullmag_fem_frequency_domain_solve_result_release(&result);
        return status == FULLMAG_FEM_ERR_INVALID && right_error;
    };
    check(rejected(v, 0., scale) && rejected(2.*v, w, scale) && rejected(v, w, scale*2.),
          "RF v3 must check V, W and the row scale independently");
}

void quadratic_geometry_contract()
{
    // One magnetic cell and one air cell have opposite local ordering on 012.
    // Moving the global 12 midpoint to x=.7 maps x -> x+.8xy in units of h.
    // det J/h^3 = 1+.8y, so each volume is h^3/5 instead of h^3/6.
    constexpr double h = 12.e-9;
    const double points[] = {0,0,0, h,0,0, 0,h,0, 0,0,h, 0,0,-h};
    const uint32_t types[] = {FULLMAG_FEM_CELL_TET4, FULLMAG_FEM_CELL_TET4};
    const uint32_t offsets[] = {0,4,8}, vertices[] = {0,1,2,3, 0,2,1,4};
    const uint64_t ordinals[] = {0,1};
    const uint32_t markers[] = {3,0}, facets[] = {0};
    auto mesh = tetrahedron_mesh(points, types, offsets, vertices, ordinals, markers, facets);
    mesh.nodes_xyz_len = 15u;
    mesh.cell_types_len = mesh.cell_markers_len = mesh.cell_global_ordinals_len = 2u;
    mesh.cell_offsets_len = 3u;
    mesh.cell_nodes_len = 8u;
    std::array<uint32_t, 18> edges{0,1, 0,2, 0,3, 0,4, 1,2, 1,3, 1,4, 2,3, 2,4};
    std::array<double, 27> nodes{
        .5*h,0,0, 0,.5*h,0, 0,0,.5*h, 0,0,-.5*h,
        .7*h,.5*h,0, .5*h,0,.5*h, .5*h,0,-.5*h, 0,.5*h,.5*h, 0,.5*h,-.5*h};
    mesh.geometry_edges = edges.data();
    mesh.geometry_edges_len = edges.size();
    mesh.geometry_points_m = nodes.data();
    mesh.geometry_points_m_len = nodes.size();
    std::string error;
    fullmag::fem::FemMeshRuntimeState source;
    if (!fullmag::fem::import_mesh_descriptor(mesh, source, error)) {
        check(false, error.c_str());
        return;
    }
    std::unique_ptr<mfem::Mesh> realized;
    if (!fullmag::fem::build_mfem_mesh(source, realized, error)) {
        check(false, error.c_str());
        return;
    }
    check(realized->GetNV() == 5 && realized->GetNodes() &&
          realized->GetNodes()->Size() == 3*(5+9), "one geometry node per global edge");
    for (int e = 0; e < 2; ++e) {
        auto *transformation = realized->GetElementTransformation(e);
        mfem::IntegrationPoint midpoint;
        midpoint.Set3(.5, .5, 0.);
        mfem::Vector position(3);
        transformation->Transform(midpoint, position);
        check(std::abs(position[0]/h - .7) < 1.e-12 &&
              std::abs(position[1]/h - .5) < 1.e-12 && std::abs(position[2]/h) < 1.e-12,
              "permuted magnetic and air cells agree on the curved edge");
        check(std::abs(realized->GetElementVolume(e)/(h*h*h) - .2) < 1.e-12,
              "MFEM integrates the analytic mapped volume");
    }
    curved_two_material_contract(mesh, h);
    curved_magnetic_assembly_contract(mesh, source, *realized, h);
    curved_local_interactions_contract(source, *realized, h);
    curved_cpu_admission_contract(mesh, h);

    auto scaled = source;
    for (auto &x : scaled.nodes_xyz) x /= h;
    for (auto &x : scaled.geometry_points_m) x /= h;
    check(fullmag::fem::build_mfem_mesh(scaled, realized, error) &&
          std::abs(realized->GetElementVolume(1) - .2) < 1.e-12,
          "uniform rescaling preserves the relative geometry of the air cell");
    scaled.geometry_points_m[11] = -.751;
    check(!fullmag::fem::build_mfem_mesh(scaled, realized, error) && !realized,
          "a changed mapping is checked again before publication");

    fullmag_fem_mesh_space_preparation_request_v1 request{};
    request.abi_version = FULLMAG_FEM_MESH_SPACE_PREPARATION_ABI_VERSION;
    request.struct_size = sizeof(request);
    request.mesh = &mesh;
    request.fe_order = 1u;
    fullmag_fem_mesh_space_preparation_evidence_v1 evidence{};
    evidence.abi_version = FULLMAG_FEM_MESH_SPACE_PREPARATION_ABI_VERSION;
    evidence.struct_size = sizeof(evidence);
    char reason[512]{};
    const auto prepare = [&] {
        return fullmag_fem_prepare_mesh_space_v1(&request, &evidence, reason, sizeof(reason));
    };
    check(prepare() == FULLMAG_FEM_OK && evidence.true_dof_count == 5u,
          "P1 on a curved mesh keeps five field vertices");
    const auto first = evidence;
    nodes[12] = .6*h;
    check(prepare() == FULLMAG_FEM_OK &&
          !std::equal(first.topology_fingerprint, first.topology_fingerprint+64,
                      evidence.topology_fingerprint), "moving only an edge changes the mesh identity");
    request.fe_order = 2u;
    check(prepare() == FULLMAG_FEM_OK && evidence.true_dof_count == 14u,
          "P2 field order remains independent of the mapping");
    nodes[12] = .7*h;
    fullmag::fem::Context ctx;
    check(!fullmag::fem::initialize_mesh_plan_fields(ctx, mesh, error) &&
          error.find("quadratic geometry") != std::string::npos,
          "unqualified solver cannot consume a curved mesh as linear");

    const auto reject = [&](const char *why) {
        check(!fullmag::fem::import_mesh_descriptor(mesh, source, error), why);
        check(source.geometry_points_m.size() == nodes.size() && source.geometry_points_m[12] == .7*h,
              "a failed re-import preserves the last good geometry");
    };
    const auto good = mesh;
    mesh.geometry_edges = nullptr;
    reject("geometry edge pointer cannot be absent with a nonzero length");
    mesh = good;
    mesh.geometry_edges_len = mesh.geometry_points_m_len = 0;
    reject("linear geometry requires null pointers");
    mesh = good;
    const uint32_t periodic[] = {0, 3};
    mesh.periodic_node_pairs = periodic;
    mesh.periodic_node_pairs_len = 2;
    reject("unsupported periodic geometry");
    mesh = good;
    const uint32_t face_nodes[] = {1, 3, 4};
    const uint32_t face_types[] = {FULLMAG_FEM_FACET_TRI3};
    const uint32_t face_roles[] = {FULLMAG_FEM_FACET_ROLE_EXTERIOR};
    const uint32_t face_offsets[] = {0, 3};
    mesh.facet_nodes = face_nodes;
    mesh.facet_nodes_len = 3;
    mesh.facet_offsets = face_offsets;
    mesh.facet_offsets_len = 2;
    mesh.facet_types = face_types;
    mesh.facet_roles = face_roles;
    mesh.facet_markers = markers;
    mesh.facet_global_ordinals = ordinals;
    mesh.facet_types_len = mesh.facet_roles_len = mesh.facet_markers_len = 1;
    mesh.facet_global_ordinals_len = 1;
    reject("marked triangle absent from the topology");
    mesh = good;
    auto extra_edges = std::vector<uint32_t>(edges.begin(), edges.end());
    auto extra_points = std::vector<double>(nodes.begin(), nodes.end());
    extra_edges.insert(extra_edges.end(), {3u, 4u});
    extra_points.insert(extra_points.end(), {0., 0., 0.});
    mesh.geometry_edges = extra_edges.data();
    mesh.geometry_edges_len = extra_edges.size();
    mesh.geometry_points_m = extra_points.data();
    mesh.geometry_points_m_len = extra_points.size();
    reject("edge with no tetrahedral owner");
    mesh = good;
    mesh.geometry_edges_len -= 2u;
    mesh.geometry_points_m_len -= 3u;
    reject("cannot omit an air-only edge");
    mesh.geometry_edges_len += 2u;
    reject("point count must equal edge count");
    mesh.geometry_points_m_len += 3u;
    std::swap(edges[1], edges[3]);
    reject("unsorted edge records");
    std::swap(edges[1], edges[3]);
    edges[1] = 2u;
    reject("duplicate global edge");
    edges[1] = 1u;
    nodes[11] = std::numeric_limits<double>::quiet_NaN();
    reject("nonfinite air point");
    nodes[11] = -.751*h;
    reject("fold near an air vertex between quadrature points");
    nodes[11] = -.5*h;
    nodes[12] = .5*h;
    nodes[0] = std::nextafter(.75*h, .5*h);
    reject("roundoff margin excludes an almost collapsed corner");
    nodes[0] = .5*h;
    // det=(1-2x)^2+(.2x)^2 has positive corner samples but a negative
    // Bernstein coefficient. No local regularity certificate is possible here.
    nodes[13] = 0.;
    nodes[14] = -.05*h;
    nodes[16] = .05*h;
    nodes[17] = 0.;
    reject("an inconclusive lower bound cannot certify a positive map");
}

void quadratic_magnetization_contract()
{
    // Two straight tetrahedra share the face 012. Only the upper one is magnetic.
    constexpr double h = 12.e-9;
    constexpr double volume = h * h * h / 6.;
    const double points[] = {0,0,0, h,0,0, 0,h,0, 0,0,h, 0,0,-h};
    const uint32_t types[] = {FULLMAG_FEM_CELL_TET4, FULLMAG_FEM_CELL_TET4};
    const uint32_t offsets[] = {0,4,8}, vertices[] = {0,1,2,3, 0,2,1,4};
    const uint64_t ordinals[] = {0,1};
    const uint32_t markers[] = {1,0}, facets[] = {0};
    fullmag_fem_plan_desc plan{};
    plan.mesh = tetrahedron_mesh(points, types, offsets, vertices, ordinals, markers, facets);
    plan.mesh.nodes_xyz_len = 15u;
    plan.mesh.cell_types_len = plan.mesh.cell_markers_len = plan.mesh.cell_global_ordinals_len = 2u;
    plan.mesh.cell_offsets_len = 3u;
    plan.mesh.cell_nodes_len = 8u;
    plan.material.saturation_magnetisation = 400.e3;
    plan.material.exchange_stiffness = 8.e-12;
    plan.material.damping = .008;
    plan.material.gyromagnetic_ratio = 2.211e5;
    plan.precision = FULLMAG_FEM_PRECISION_DOUBLE;
    plan.integrator = FULLMAG_FEM_INTEGRATOR_HEUN;
    plan.has_precession_enabled = 1;
    plan.fe_order = 2u;
    plan.gpu_device_index = -1;
    plan.mfem_device_string = "cpu";
    plan.hmax = h;
    plan.dt_seconds = 1.e-15;
    plan.enable_exchange = 1;
    plan.has_external_field = 1;
    plan.external_field_am[1] = 5.e5;
    plan.enable_demag = 1;
    plan.demag_realization = FULLMAG_FEM_DEMAG_AIRBOX_ROBIN;
    plan.poisson_boundary_marker = 1;
    plan.robin_beta_mode = 2;
    plan.demag_solver.solver = FULLMAG_FEM_LINEAR_SOLVER_CG;
    plan.demag_solver.preconditioner = FULLMAG_FEM_PRECONDITIONER_JACOBI;
    plan.demag_solver.relative_tolerance = 1.e-11;
    plan.demag_solver.max_iterations = 500;
    plan.eager_initial_effective_field = 1;

    constexpr int n = 5 + 9;
    std::array<uint32_t, 12> edge_ids{};
    std::array<char, 256> message{};
    uint64_t potential_size = 0;
    if (fullmag_fem_compute_p2_tet4_edge_dofs(
            &plan.mesh, edge_ids.data(), edge_ids.size(), &potential_size,
            message.data(), message.size()) != 0 || potential_size != n ||
        !std::all_of(edge_ids.begin(), edge_ids.end(), [](uint32_t id) { return id >= 5u && id < n; })) {
        check(false, "the MFEM edge adapter must enumerate nine physical edges");
        return;
    }
    std::vector<double> state(3 * n, 0.);
    for (int i = 0; i < 4; ++i) state[3*i] = 1.;
    for (int i = 0; i < 6; ++i) state[3*edge_ids[i]] = 1.;
    state[3*edge_ids[3]] += 3.e-9;
    plan.initial_magnetization_xyz = state.data();
    plan.initial_magnetization_len = state.size();
    auto *handle = fullmag_fem_backend_create(&plan);
    if (!handle) {
        check(false, fullmag_fem_backend_last_error(nullptr));
        return;
    }
    auto &ctx = handle->context;
    check(ctx.state.m_xyz == state, "valid P2 handoff is not renormalized at startup");
    state[3*edge_ids[3]] = 1.;
    check(fullmag_fem_backend_upload_magnetization_f64(handle, state.data(), state.size()) ==
              FULLMAG_FEM_OK,
          "uniform P2 state with zero air coefficients is accepted");
    auto &space = *ctx.mfem_context.fes;
    const auto &weights = ctx.integration_weights.mfem_lumped_mass;
    check(!ctx.gpu_state.device.lifecycle.allocated &&
          ctx.gpu_state.device.lifecycle.node_count == n &&
          ctx.gpu_state.device.lifecycle.dof_len == 3*n,
          "host residency metadata describes all coefficients without allocating a GPU");
    check(ctx.mesh.n_nodes == 5 && space.GetNDofs() == n && space.GetTrueVSize() == n &&
          ctx.mesh.magnetic_node_mask.size() == n && weights.size() == n,
          "the live mesh keeps five vertices and fourteen independent scalar coefficients");
    if (weights.size() != n || ctx.mesh.magnetic_node_mask.size() != n || space.GetNDofs() != n) {
        fullmag_fem_backend_destroy(handle);
        return;
    }
    fullmag_fem_local_node_map_v1 map{};
    map.abi_version = FULLMAG_FEM_LOCAL_NODE_MAP_V1_ABI_VERSION;
    map.struct_size = sizeof(map);
    check(fullmag_fem_backend_snapshot_local_node_map_v1(handle, &map) == FULLMAG_FEM_OK &&
          map.local_node_count == n && map.mfem_true_dof_count == n,
          "live state map includes edge DOFs");
    std::array<double, 15> coordinates{};
    check(fullmag_fem_backend_copy_local_node_geometry_v1(
              handle, 5, 2, 0, 5, coordinates.data(), coordinates.size()) == FULLMAG_FEM_OK &&
          std::equal(coordinates.begin(), coordinates.end(), points),
          "live geometry still returns just the five physical vertices");
    mfem::Array<int> magnetic, air;
    space.GetElementDofs(0, magnetic);
    space.GetElementDofs(1, air);
    int shared = 0;
    double sum = 0.;
    for (int i = 0; i < n; ++i) {
        const bool active = magnetic.Find(i) >= 0;
        if (active && air.Find(i) >= 0) ++shared;
        check((ctx.mesh.magnetic_node_mask[i] != 0) == active, "mask follows element incidence");
        check(std::abs(weights[i] - (active ? volume / 10. : 0.)) < 1.e-13 * volume,
              "positive Bernstein magnetic mass is V/10 on all ten active coefficients");
        sum += weights[i];
        if (!active) check(ctx.state.m_xyz[3*i] == 0., "air-only coefficients remain zero");
    }
    check(shared == 6 && std::abs(sum - volume) < 1.e-13 * volume,
          "shared face has exactly three vertex and three edge DOFs");
    std::vector<double> exchange(3*n, 0.);
    check(fullmag_fem_backend_copy_linearization_field_f64(
              handle, FULLMAG_FEM_OBSERVABLE_H_EX, exchange.data(), exchange.size()) == FULLMAG_FEM_OK &&
          std::all_of(exchange.begin(), exchange.end(), [](double x) { return std::abs(x) < 1.e-6; }),
          "constant magnetization has zero exchange field");
    int edge = -1;
    for (int e = 0; e < space.GetMesh()->GetNEdges(); ++e) {
        mfem::Array<int> ends, dof;
        space.GetMesh()->GetEdgeVertices(e, ends);
        space.GetEdgeInteriorDofs(e, dof);
        if (ends.Find(1) >= 0 && ends.Find(2) >= 0) edge = dof[0];
    }
    if (edge < 5 || edge >= n) {
        check(false, "edge 12 is an independent scalar coefficient");
        fullmag_fem_backend_destroy(handle);
        return;
    }
    check(edge_ids[3] == static_cast<uint32_t>(edge) &&
          edge_ids[9] == edge_ids[3] && edge_ids[0] == edge_ids[7] && edge_ids[1] == edge_ids[6],
          "the scalar P2 edge adapter matches Bernstein controls on both tetrahedron orientations");
    mfem::IntegrationPoint ip;
    ip.Set3(.25, .375, .125);
    mfem::Vector shape(10);
    space.GetFE(0)->CalcShape(ip, shape);
    const int local = magnetic.Find(edge);
    check(local >= 0 && std::abs(shape[local] - 2.*ip.x*ip.y) < 1.e-14,
          "edge coefficient evaluates the quadratic Bernstein polynomial");
    // Integral of |grad(2*x*y/h^2)|^2 over the magnetic tetrahedron is 4V/(5h^2).
    const auto &K = ctx.exchange.mfem.exchange_form->SpMat();
    const double diagonal = plan.material.exchange_stiffness * .8 * volume / (h*h);
    check(std::abs(K(edge,edge) - diagonal) < 1.e-12 * diagonal,
          "assembled exchange acts on an edge-only perturbation with exact stiffness");
    std::vector<double> a(3*n), b(3*n), ha(3*n), hb(3*n);
    a[3*edge] = 1.;
    b[0] = 1.;
    check(fullmag_fem_backend_apply_demag_tangent_f64(
              handle, a.data(), a.size(), ha.data(), ha.size()) == FULLMAG_FEM_OK &&
          fullmag_fem_backend_apply_demag_tangent_f64(
              handle, b.data(), b.size(), hb.data(), hb.size()) == FULLMAG_FEM_OK &&
          ha[3*edge] < 0. && std::abs(ha[0] - hb[3*edge]) < 1.e-6,
          "magnetostatic weak coupling is nonzero and reciprocal on edge and vertex DOFs");
    check(fullmag_fem_backend_upload_magnetization_f64(handle, state.data(), 3*5) ==
          FULLMAG_FEM_ERR_INVALID, "a vertex trace cannot replace the complete state");
    auto invalid = state;
    invalid[3*4] = 1.;
    check(fullmag_fem_backend_upload_magnetization_f64(handle, invalid.data(), invalid.size()) ==
              FULLMAG_FEM_ERR_INVALID && ctx.state.m_xyz == state,
          "a nonzero air-only coefficient is rejected before changing the accepted state");
    invalid = state;
    invalid[3*edge] = .9;
    check(fullmag_fem_backend_upload_magnetization_f64(handle, invalid.data(), invalid.size()) ==
              FULLMAG_FEM_ERR_INVALID && ctx.state.m_xyz == state,
          "a nonunit magnetic coefficient is rejected before changing the accepted state");
    invalid[3*edge] = 1. - 3.e-9;
    check(fullmag_fem_backend_upload_magnetization_f64(handle, invalid.data(), invalid.size()) ==
              FULLMAG_FEM_OK && ctx.state.m_xyz == invalid,
          "a validated upload preserves the accepted P2 coefficients bit for bit");
    const auto sample = [&](double angle) {
        std::vector<double> trial = state;
        trial[3*edge] = std::cos(angle);
        trial[3*edge+1] = std::sin(angle);
        fullmag_fem_step_stats stats{};
        check(fullmag_fem_backend_upload_magnetization_f64(handle, trial.data(), trial.size()) ==
                  FULLMAG_FEM_OK &&
              fullmag_fem_backend_static_field_probe_v1(handle, &stats) == FULLMAG_FEM_OK,
              "upload and static probe accept an independent edge rotation");
        return stats;
    };
    constexpr double angle = .18, eps = 1.e-4;
    const auto plus = sample(angle + eps);
    const auto minus = sample(angle - eps);
    const auto center = sample(angle);
    std::array<uint32_t, 10> selected{};
    std::copy_n(magnetic.GetData(), 10, selected.begin());
    std::array<double, 3> average{};
    check(fullmag_fem_backend_average_m_for_nodes_f64(
              handle, selected.data(), selected.size(), average.data(), average.size()) == FULLMAG_FEM_OK &&
          std::abs(average[0] - (9. + std::cos(angle)) / 10.) < 1.e-13 &&
          std::abs(average[1] - std::sin(angle) / 10.) < 1.e-13 &&
          std::abs(center.my - average[1]) < 1.e-13,
          "an edge-only rotation contributes one tenth to the magnetic moment");
    check(std::abs(center.exchange_energy_joules - 2.*diagonal*(1.-std::cos(angle))) <
              1.e-11 * diagonal,
          "exchange energy includes the edge coefficient with exact Bernstein stiffness");
    const auto &field = ctx.effective_field.h_xyz;
    constexpr double mu0 = 1.2566370614359173e-6;
    const double derivative = -mu0 * plan.material.saturation_magnetisation * weights[edge] *
        (std::cos(angle)*field[3*edge+1] - std::sin(angle)*field[3*edge]);
    const double finite_difference = (plus.total_energy_joules - minus.total_energy_joules) / (2.*eps);
    check(std::abs(derivative - finite_difference) < 1.e-5 * std::abs(derivative),
          "exchange, Robin demag and uniform field agree with the total energy derivative");
    std::vector<double> roundtrip(3*n, 0.);
    check(fullmag_fem_backend_copy_field_f64(handle, FULLMAG_FEM_OBSERVABLE_M,
              roundtrip.data(), roundtrip.size()) == FULLMAG_FEM_OK &&
          std::abs(roundtrip[3*edge+1] - std::sin(angle)) < 1.e-14,
          "the accepted field contains the independent edge coefficient");
    sample(0.);
    fullmag_fem_step_stats initial{}, step{};
    check(fullmag_fem_backend_step(handle, plan.dt_seconds, &step) == FULLMAG_FEM_ERR_UNAVAILABLE &&
          fullmag_fem_backend_relax_step(handle, FULLMAG_FEM_RELAX_NONLINEAR_CG, &step) ==
              FULLMAG_FEM_ERR_UNAVAILABLE &&
          fullmag_fem_backend_set_gpu_execution_request_v1(
              handle, FULLMAG_FEM_GPU_EXECUTION_REQUEST_STRICT_DEVICE) == FULLMAG_FEM_ERR_INVALID &&
          ctx.state.step_count == 0u,
          "unsupported P2 dynamics, relaxation and GPU execution fail without changing state");
    check(fullmag_fem_backend_snapshot_stats(handle, &initial) == FULLMAG_FEM_OK &&
          fullmag_fem_backend_relax_step(handle, FULLMAG_FEM_RELAX_PROJECTED_GRADIENT_BB,
                                         &step) == FULLMAG_FEM_OK &&
          step.total_energy_joules < initial.total_energy_joules &&
          ctx.state.m_xyz[3*edge+1] != 0., "a projected-gradient step changes edge spins and lowers energy");
    check(ctx.poisson_demag.rhs_transfer.state == "ready" &&
          ctx.poisson_demag.recovery_transfer.state == "ready",
          "the reference Robin calculation exercised both sparse transfer matrices");
    fullmag_fem_backend_destroy(handle);

    // On larger meshes the optional transfer matrices can exceed their budget.
    // Integrate the same cubic coupling directly and compare its full action.
    plan.eager_initial_effective_field = 0;
    handle = fullmag_fem_backend_create(&plan);
    if (!handle) {
        check(false, fullmag_fem_backend_last_error(nullptr));
        return;
    }
    auto &poisson = handle->context.poisson_demag;
    poisson.cpu_transfer_persistent_limit_bytes = 0;
    std::vector<double> direct(3*n);
    check(fullmag_fem_backend_apply_demag_tangent_f64(
              handle, a.data(), a.size(), direct.data(), direct.size()) == FULLMAG_FEM_OK &&
          poisson.rhs_transfer.state == "quadrature" &&
          poisson.recovery_transfer.state == "quadrature" &&
          std::equal(ha.begin(), ha.end(), direct.begin(),
                     [](double x, double y) { return std::abs(x-y) < 1.e-5; }),
          "P2 Robin tangent is invariant under the CPU transfer memory budget");
    fullmag_fem_backend_destroy(handle);

    plan.enable_demag = 0;
    handle = fullmag_fem_backend_create(&plan);
    if (!handle) {
        check(false, fullmag_fem_backend_last_error(nullptr));
        return;
    }
    check(fullmag_fem_backend_restore_accepted_state_v1(
              handle, state.data(), state.size(), 1u, plan.dt_seconds, 0.) ==
              FULLMAG_FEM_ERR_INVALID && handle->context.state.step_count == 0u,
          "a P2 relaxation plan cannot restore a fixed-step LLG controller");
    fullmag_fem_backend_destroy(handle);

    // Every potential DOF in this two-cell fixture lies on the outer surface.
    // A homogeneous Dirichlet solve must therefore return zero even for an
    // edge-only source. This is also the lazy demag-only RF callback plan.
    plan.enable_demag = 1;
    plan.demag_realization = FULLMAG_FEM_DEMAG_AIRBOX_DIRICHLET;
    plan.robin_beta_mode = 0;
    plan.enable_exchange = 0;
    plan.material.exchange_stiffness = 0.;
    plan.has_external_field = 0;
    handle = fullmag_fem_backend_create(&plan);
    if (!handle) {
        check(false, fullmag_fem_backend_last_error(nullptr));
        return;
    }
    std::array<double, n> phi{};
    check(fullmag_fem_backend_apply_demag_tangent_with_potential_f64(
              handle, a.data(), a.size(), ha.data(), ha.size(), phi.data(), phi.size()) == FULLMAG_FEM_OK &&
          std::all_of(ha.begin(), ha.end(), [](double value) { return value == 0.; }) &&
          std::all_of(phi.begin(), phi.end(), [](double value) { return value == 0.; }),
          "Dirichlet RF callback enforces boundary conditions on vertex and edge potential DOFs");
    fullmag_fem_backend_destroy(handle);
}

} // namespace

int main()
{
    const std::array<double, 12> nodes{
        0.0, 0.0, 0.0,
        1.0, 0.0, 0.0,
        0.0, 1.0, 0.0,
        0.0, 0.0, 1.0,
    };
    const std::array<std::uint32_t, 1> cell_types{FULLMAG_FEM_CELL_TET4};
    const std::array<std::uint32_t, 2> cell_offsets{0u, 4u};
    const std::array<std::uint32_t, 4> cell_nodes{0u, 1u, 2u, 3u};
    const std::array<std::uint64_t, 1> cell_ordinals{17u};
    const std::array<std::uint32_t, 1> cell_markers{3u};
    const std::array<std::uint32_t, 1> facet_offsets{0u};
    auto mesh = tetrahedron_mesh(
        nodes.data(),
        cell_types.data(),
        cell_offsets.data(),
        cell_nodes.data(),
        cell_ordinals.data(),
        cell_markers.data(),
        facet_offsets.data());

    fullmag_fem_mesh_space_preparation_request_v1 request{};
    request.abi_version = FULLMAG_FEM_MESH_SPACE_PREPARATION_ABI_VERSION;
    request.struct_size = sizeof(request);
    request.mesh = &mesh;
    request.fe_order = 1u;

    fullmag_fem_mesh_space_preparation_evidence_v1 evidence{};
    evidence.abi_version = FULLMAG_FEM_MESH_SPACE_PREPARATION_ABI_VERSION;
    evidence.struct_size = sizeof(evidence);
    std::array<char, 512> error_message{};
    const bool device_was_configured = mfem::Device::IsConfigured();
    const int status = fullmag_fem_prepare_mesh_space_v1(
        &request, &evidence, error_message.data(), error_message.size());
    check(status == FULLMAG_FEM_OK, "standalone producer builds a valid MFEM mesh and H1 space");
    check(mfem::Device::IsConfigured() == device_was_configured,
        "preparation does not configure or alter MFEM device state");
    check(evidence.mesh_matches_canonical_input == 1u,
        "evidence confirms canonical mesh and marker-map correspondence");
    check(evidence.mesh_dimension == 3u && evidence.fe_family == FULLMAG_FEM_FE_FAMILY_H1 &&
        evidence.fe_order == 1u, "evidence records the realized H1 family and order");
    check(evidence.node_count == 4u && evidence.cell_count == 1u &&
        evidence.boundary_element_count == 4u, "evidence records actual MFEM mesh cardinalities");
    check(evidence.local_dof_count == 4u && evidence.true_dof_count == 4u,
        "evidence records actual local and true H1 DOFs");

#if FULLMAG_HAS_MFEM_STACK
    fullmag::fem::FemMeshRuntimeState imported;
    std::string ordering_error;
    check(fullmag::fem::import_mesh_descriptor(mesh, imported, ordering_error),
        "ordering fixture imports canonical topology");
    std::unique_ptr<mfem::Mesh> realized_mesh;
    check(fullmag::fem::build_mfem_mesh(imported, realized_mesh, ordering_error),
        "ordering fixture realizes canonical vertices");
    if (realized_mesh) {
        mfem::H1_FECollection p1(1, 3);
        mfem::FiniteElementSpace scalar(realized_mesh.get(), &p1);
        check(fullmag::fem::verify_mfem_local_node_ordering(imported, scalar, ordering_error),
            "actual scalar P1 vertex DOFs preserve canonical local indices");
        mfem::FiniteElementSpace vector(realized_mesh.get(), &p1, 3);
        check(!fullmag::fem::verify_mfem_local_node_ordering(imported, vector, ordering_error),
            "vector space cannot masquerade as scalar node ordering");
        mfem::H1_FECollection p2(2, 3);
        mfem::FiniteElementSpace higher_order(realized_mesh.get(), &p2);
        check(!fullmag::fem::verify_mfem_local_node_ordering(imported, higher_order, ordering_error),
            "higher-order space cannot masquerade as local P1 node ordering");
        check(!fullmag::fem::verify_mfem_magnetization_ordering(imported, higher_order, 2u, ordering_error),
            "ordinary Lagrange P2 has the same cardinality but invalid lumped magnetic mass");
        std::vector<fullmag::fem::MfemBoundaryRecord> records;
        for (int face = 0; face < realized_mesh->GetNBE(); ++face) {
            mfem::Array<int> ids;
            realized_mesh->GetBdrElementVertices(face, ids);
            fullmag::fem::MfemBoundaryRecord record{};
            record.type = FULLMAG_FEM_FACET_TRI3;
            std::copy_n(ids.GetData(), 3, record.nodes.begin());
            record.attribute = realized_mesh->GetBdrAttribute(face);
            records.push_back(record);
        }
        std::reverse(records.begin(), records.end());
        const auto verify_boundaries = [&] {
            return fullmag::fem::verify_mfem_boundary_records(records, *realized_mesh, ordering_error);
        };
        check(verify_boundaries(), "boundary matching is independent of facet enumeration");
        std::swap(records[0].nodes[0], records[0].nodes[1]);
        check(!verify_boundaries(), "boundary index preserves oriented owner connectivity");
        std::swap(records[0].nodes[0], records[0].nodes[1]);
        ++records[0].attribute;
        check(!verify_boundaries(), "boundary index verifies the marker on each oriented face");
        records[0] = records[1];
        check(!verify_boundaries(), "a duplicate face cannot substitute for a missing face");
        records.pop_back();
        check(!verify_boundaries(), "boundary index rejects a different facet count");
        auto wrong_extent = imported;
        wrong_extent.n_nodes = 3u;
        check(!fullmag::fem::verify_mfem_local_node_ordering(wrong_extent, scalar, ordering_error),
            "matching space must retain canonical vertex extent");

        // Cold ABI fixture borrows stack-owned MFEM handles; no solver runs.
        fullmag_fem_backend geometry_handle{};
        geometry_handle.context.mesh = imported;
        geometry_handle.context.base_plan.fe_order = 1u;
        geometry_handle.context.mfem_context.ready = true;
        geometry_handle.context.mfem_context.mesh = realized_mesh.get();
        geometry_handle.context.mfem_context.fes = &scalar;
        std::array<double, 12> observed_nodes{};
        std::array<uint32_t, 9> observed_cell{};
        check(fullmag_fem_backend_copy_local_node_geometry_v1(
            &geometry_handle, 4, 1, 0, 4, observed_nodes.data(), observed_nodes.size()) == FULLMAG_FEM_OK,
            "node ABI reads actual scalar P1 geometry");
        check(std::equal(observed_nodes.begin(), observed_nodes.end(), imported.nodes_xyz.begin()),
            "actual MFEM coordinates retain canonical order");
        check(fullmag_fem_backend_copy_local_cell_geometry_v1(
            &geometry_handle, 4, 1, 0, 1, observed_cell.data(), observed_cell.size()) == FULLMAG_FEM_OK,
            "cell ABI reads actual geometry and ordered connectivity");
        check(observed_cell == std::array<uint32_t, 9>{{1, 0, 1, 2, 3, 0, 0, 0, 0}},
            "Tet4 ABI has exact vertices and zero unused slots");
        observed_nodes.fill(91.);
        realized_mesh->GetVertex(3)[0] = std::numeric_limits<double>::quiet_NaN();
        check(fullmag_fem_backend_copy_local_node_geometry_v1(
            &geometry_handle, 4, 1, 0, 4, observed_nodes.data(), observed_nodes.size()) == FULLMAG_FEM_ERR_INVALID,
            "invalid later node rejects the entire ABI chunk");
        check(std::all_of(observed_nodes.begin(), observed_nodes.end(), [](double value) { return value == 91.; }),
            "failed later node leaves every caller output value untouched");
        realized_mesh->GetVertex(3)[0] = imported.nodes_xyz[9];
        realized_mesh->GetVertex(0)[0] = -0.;
        check(fullmag_fem_backend_copy_local_node_geometry_v1(
            &geometry_handle, 4, 1, 0, 4, observed_nodes.data(), observed_nodes.size()) == FULLMAG_FEM_ERR_INVALID,
            "signed zero mismatch cannot masquerade as exact native coordinates");
        realized_mesh->GetVertex(0)[0] = imported.nodes_xyz[0];
        observed_cell.fill(91u);
        geometry_handle.context.mesh.cell_nodes[1] = imported.cell_nodes[2];
        check(fullmag_fem_backend_copy_local_cell_geometry_v1(
            &geometry_handle, 4, 1, 0, 1, observed_cell.data(), observed_cell.size()) == FULLMAG_FEM_ERR_INVALID,
            "changed canonical connectivity rejects observed cell chunk");
        check(std::all_of(observed_cell.begin(), observed_cell.end(), [](uint32_t value) { return value == 91u; }),
            "invalid cell leaves every caller output value untouched");
        check(fullmag_fem_backend_copy_local_node_geometry_v1(
            &geometry_handle, 4, 1, 0, 4097, observed_nodes.data(), observed_nodes.size()) == FULLMAG_FEM_ERR_INVALID,
            "native geometry chunk cannot exceed its declared bound");
        // The fixture never transfers ownership to native teardown.
        geometry_handle.context.mfem_context.ready = false;
        geometry_handle.context.mfem_context.mesh = nullptr;
        geometry_handle.context.mfem_context.fes = nullptr;
    }
#endif
    check(evidence.quality_sample_count > 0u && evidence.invalid_cell_count == 0u &&
        evidence.min_jacobian_determinant > 0.0 &&
        evidence.max_jacobian_determinant >= evidence.min_jacobian_determinant,
        "evidence includes accepted order-two Jacobian quality");
    check(valid_fingerprint(evidence.topology_fingerprint), "topology fingerprint is SHA-256 hex");
    check(valid_fingerprint(evidence.marker_map_fingerprint), "marker-map fingerprint is SHA-256 hex");
    check(valid_fingerprint(evidence.quality_fingerprint), "quality fingerprint is SHA-256 hex");
    check(valid_fingerprint(evidence.space_fingerprint), "space fingerprint is SHA-256 hex");

    fullmag_fem_mesh_space_preparation_evidence_v1 untouched{};
    untouched.abi_version = FULLMAG_FEM_MESH_SPACE_PREPARATION_ABI_VERSION;
    untouched.struct_size = sizeof(untouched) - 1u;
    untouched.node_count = 91u;
    check(fullmag_fem_prepare_mesh_space_v1(
        &request, &untouched, error_message.data(), error_message.size()) == FULLMAG_FEM_ERR_INVALID,
        "evidence ABI size mismatch fails closed");
    check(untouched.node_count == 91u, "failed preparation does not publish partial evidence");

    const auto linear = evidence;
    request.fe_order = 2u;
    check(fullmag_fem_prepare_mesh_space_v1(
        &request, &evidence, error_message.data(), error_message.size()) == FULLMAG_FEM_OK,
        "a conforming Tet4 admits the quadratic magnetization space");
    check(evidence.fe_order == 2u && evidence.node_count == 4u &&
        evidence.cell_count == 1u && evidence.local_dof_count == 10u &&
        evidence.true_dof_count == 10u,
        "quadratic magnetization adds six coefficients without changing geometry");
    check(std::equal(linear.topology_fingerprint, linear.topology_fingerprint + 64,
                     evidence.topology_fingerprint) &&
          std::equal(linear.quality_fingerprint, linear.quality_fingerprint + 64,
                     evidence.quality_fingerprint) &&
          !std::equal(linear.space_fingerprint, linear.space_fingerprint + 64,
                      evidence.space_fingerprint),
          "only the field space changes when the order changes");
    check(mfem::Device::IsConfigured() == device_was_configured,
          "quadratic preparation does not select a runtime device");

    request.fe_order = 3u;
    evidence.abi_version = FULLMAG_FEM_MESH_SPACE_PREPARATION_ABI_VERSION;
    evidence.struct_size = sizeof(evidence);
    evidence.node_count = 91u;
    check(fullmag_fem_prepare_mesh_space_v1(
        &request, &evidence, error_message.data(), error_message.size()) == FULLMAG_FEM_ERR_INVALID,
        "unsupported H1 order fails closed");
    check(evidence.node_count == 91u, "unsupported order does not publish partial evidence");

    open_cpu_v3_rejects_mismatched_measures();
    quadratic_geometry_contract();
    quadratic_magnetization_contract();
    if (failures != 0) {
        return 1;
    }
    std::cout << "PASS: fem_mesh_space_preparation_contract\n";
    return 0;
}
