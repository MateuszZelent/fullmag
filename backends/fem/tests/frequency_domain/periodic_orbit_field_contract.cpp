#include "context.hpp"
#include "cpu/frequency_domain/nonlinear/fem_orbit_field.hpp"
#include "cpu/mfem/interactions/anisotropy.hpp"

#include <algorithm>
#include <array>
#include <cmath>
#include <complex>
#include <cstdio>
#include <cstdlib>
#include <limits>
#include <string>
#include <vector>

namespace {
using Complex = std::complex<double>;
using fullmag::fem::Context;
using fullmag::fem::nonlinear::FemOrbitField;

void check(bool condition, const std::string &message)
{
    if (!condition) {
        std::fprintf(stderr, "periodic_orbit_field_contract: %s\n", message.c_str());
        std::exit(1);
    }
}

void make_local_cell(Context &ctx)
{
    // Isolate the local term from the separately tested MFEM exchange solve.
    // Nodes 0 and 2 are the same spin, with opposite (equivalent) easy axes.
    ctx.mfem_context.ready = true;
    ctx.mfem_device.device_string_override = "cpu";
    ctx.base_plan.fe_order = 1;
    ctx.base_plan.precision = FULLMAG_FEM_PRECISION_DOUBLE;
    ctx.base_plan.precession_enabled = true;
    ctx.material_fields.material.saturation_magnetisation = 8.0e5;
    ctx.material_fields.material.gyromagnetic_ratio = 2.211e5;
    ctx.material_fields.material.damping = 0.02;
    ctx.material_fields.Ms_field = {8.0e5, 6.1e5, 8.0e5};
    ctx.mesh.n_nodes = 3;
    ctx.mesh.nodes_xyz = {0, 0, 0, 4e-9, 0, 0, 8e-9, 0, 0};
    ctx.mesh.magnetic_node_mask = {1, 1, 1};
    ctx.mesh.periodic_node_pairs = {0, 2};
    ctx.mesh.periodic_reduced_node_count = 2;
    ctx.mesh.periodic_reduced_node = {0, 1, 0};
    ctx.mesh.periodic_representative_nodes = {0, 1};
    ctx.mesh.periodic_map_revision = 1;
    ctx.integration_weights.mfem_lumped_mass = {1e-27, 2e-27, 1e-27};
    ctx.state.m_xyz = {0, 0, 1, 0, 0, 1, 0, 0, 1};
    ctx.exchange.enabled = false;
    ctx.demag.enabled = false;
    ctx.anisotropy.uniaxial_enabled = true;
    ctx.anisotropy.uniaxial_Ku = 6.0e4;
    ctx.material_fields.Ku2_field = {6e3, -9e3, 6e3};
    ctx.anisotropy.uniaxial_axis_x_field = {0.6, 0, -0.6};
    ctx.anisotropy.uniaxial_axis_y_field = {0.8, 1, -0.8};
    ctx.anisotropy.uniaxial_axis_z_field = {0, 0, 0};
    ctx.anisotropy.cubic_enabled = true;
    ctx.anisotropy.cubic_axis1 = {0.8, 0, 0.6};
    ctx.anisotropy.cubic_axis2 = {0, 1, 0};
    ctx.anisotropy.cubic_Kc1 = -1.7e4;
    ctx.anisotropy.cubic_Kc2 = 9.0e3;
    ctx.material_fields.Kc3_field = {5e3, -7e3, 5e3};
}

std::vector<double> local_field(const Context &ctx, std::vector<double> m)
{
    m.resize(9);
    std::copy_n(m.begin(), 3, m.begin() + 6);
    std::vector<double> uniaxial, cubic;
    fullmag::fem::compute_uniaxial_anisotropy_field(ctx, m, uniaxial, nullptr);
    fullmag::fem::compute_cubic_anisotropy_field(ctx, m, cubic, nullptr);
    uniaxial.resize(6);
    for (std::size_t i = 0; i < 6; ++i) {
        uniaxial[i] += cubic[i];
    }
    return uniaxial;
}

void complex_local_tangent()
{
    Context ctx{};
    make_local_cell(ctx);
    FemOrbitField field(ctx);
    std::string error;
    check(field.prepare_driven(error), error);
    const double q[3]{-2.0e7, 0, 0};
    check(field.prepare_periodic_cell_bloch(q, error), error);
    const double phase = 0.37;
    const std::vector<double> m{0.6, 0, 0.8, 0, -0.8, 0.6};
    const std::array<Complex, 6> dm{{
        {0.8, 0}, {0, 1}, {-0.6, 0}, {0, 1}, {0.6, 0}, {0.8, 0}}};
    std::array<Complex, 6> reference{};
    // Differentiate the independent primal fields with real unit-scale probes.
    for (int part = 0; part < 2; ++part) {
        constexpr double h = 2e-5;
        auto plus = m, minus = m;
        for (std::size_t i = 0; i < dm.size(); ++i) {
            const double step = h * (part == 0 ? dm[i].real() : dm[i].imag());
            plus[i] += step;
            minus[i] -= step;
        }
        plus = local_field(ctx, plus);
        minus = local_field(ctx, minus);
        for (std::size_t i = 0; i < dm.size(); ++i) {
            const double derivative = (plus[i] - minus[i]) / (2 * h);
            reference[i] += part == 0 ? Complex(derivative, 0) : Complex(0, derivative);
        }
    }
    for (Complex scale : {Complex(1, 0), Complex(-1e-15, 2e-15), Complex(1e4, -2e4)}) {
        auto direction = dm;
        for (auto &value : direction) {
            value *= scale;
        }
        std::array<Complex, 6> result{};
        check(field.evaluate_periodic_cell_bloch(
            q, 1, &phase, m.data(), direction.data(), result.data(), error), error);
        for (std::size_t i = 0; i < result.size(); ++i) {
            check(std::abs(result[i] / scale - reference[i]) < 2e-4,
                  "finite-Q field must be complex-linear and match the primal derivative");
        }
    }
    ctx.interfacial_anisotropy.enabled = true;
    check(!field.prepare_periodic_cell_bloch(q, error) &&
              error.find("interfacial anisotropy") != std::string::npos,
          "the surface mass operator cannot use the local finite-Q rule");
    std::array<Complex, 6> result{};
    check(!field.evaluate_periodic_cell_bloch(
        q, 1, &phase, m.data(), dm.data(), result.data(), error),
        "failed preparation must invalidate the preceding operator");
}

void inconsistent_periodic_axis()
{
    Context ctx{};
    make_local_cell(ctx);
    ctx.anisotropy.uniaxial_axis_x_field[2] = 0.6;
    std::string error;
    FemOrbitField field(ctx);
    check(!field.prepare_driven(error) && error.find("axis") != std::string::npos,
          "a periodic class must not silently discard a different easy axis");
}

void rejects_nonvariational_interfacial_anisotropy_in_driven_orbit()
{
    Context ctx{};
    make_local_cell(ctx);
    ctx.interfacial_anisotropy.enabled = true;
    ctx.interfacial_anisotropy.m_dependent_nonvariational = true;
    std::string error;
    FemOrbitField field(ctx);
    check(!field.prepare_driven(error) &&
              error.find("variational") != std::string::npos,
          "driven FEM orbit must reject nonvariational m-dependent interfacial anisotropy");
}

void inconsistent_periodic_material_fields()
{
    const auto expect_rejected = [](const char *label, auto mutate) {
        Context ctx{};
        make_local_cell(ctx);
        mutate(ctx);
        std::string error;
        FemOrbitField field(ctx);
        check(!field.prepare_driven(error),
              std::string("periodic driven orbit must reject inconsistent ") + label);
    };
    expect_rejected("Ms_field", [](Context &ctx) {
        ctx.material_fields.Ms_field[2] = 7.0e5;
    });
    expect_rejected("Ku_field", [](Context &ctx) {
        ctx.material_fields.Ku_field = {6.0e4, 6.0e4, 7.0e4};
    });
    expect_rejected("Ku2_field", [](Context &ctx) {
        ctx.material_fields.Ku2_field[2] = 9.0e3;
    });
    expect_rejected("Kc1_field", [](Context &ctx) {
        ctx.material_fields.Kc1_field = {-1.7e4, -1.7e4, -2.0e4};
    });
    expect_rejected("Kc2_field", [](Context &ctx) {
        ctx.material_fields.Kc2_field = {9.0e3, 9.0e3, 1.2e4};
    });
    expect_rejected("Kc3_field", [](Context &ctx) {
        ctx.material_fields.Kc3_field[2] = 8.0e3;
    });
}
} // namespace

int main()
{
    complex_local_tangent();
    inconsistent_periodic_axis();
    rejects_nonvariational_interfacial_anisotropy_in_driven_orbit();
    inconsistent_periodic_material_fields();
    return 0;
}
