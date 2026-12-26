#include "fullmag_fem.h"
#include "backend_handle.hpp"
#include "core/fem_mesh.hpp"
#include "core/fem_material_runtime.hpp"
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
#include <limits>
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
    if (n > 10 || offsets[0] != 0 || static_cast<uint64_t>(offsets[n]) != nnz) return -1;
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
    check(fullmag_fem_bernstein_rf_rows_v2(&extreme, 1u, a, vertices, 4, 5,
              collect_rows, &rejected, message, sizeof(message)) != 0 &&
          std::string(message).find("did not converge at curved element 0") != std::string::npos &&
          rejected.calls == 0, "inconclusive stiffness quadrature must not publish partial rows");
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
    curved_magnetic_assembly_contract(mesh, source, *realized, h);
    curved_local_interactions_contract(source, *realized, h);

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

    quadratic_geometry_contract();
    quadratic_magnetization_contract();
    if (failures != 0) {
        return 1;
    }
    std::cout << "PASS: fem_mesh_space_preparation_contract\n";
    return 0;
}
