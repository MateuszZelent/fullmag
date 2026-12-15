/*
 * DMI aggregate source contract.
 *
 * This compatibility source owns ABI plan import for conventional interfacial,
 * rotated interfacial, and bulk DMI: enable flags, scalar constants, and the
 * normalized conventional-interface-normal fallback. It does not assemble DMI
 * residuals, project H_DMI, accumulate DMI energy, or own element-loop scratch
 * lifetime.
 */
#include "cpu/mfem/interactions/dmi.hpp"

#include "context.hpp"

#include <cmath>

namespace fullmag::fem {

void initialize_dmi_plan_fields(Context &ctx, const fullmag_fem_plan_desc &plan)
{
    ctx.dmi.interfacial_enabled = plan.has_interfacial_dmi != 0;
    ctx.dmi.interfacial_D = plan.dmi_constant;
    // Rotated DMI is carried only by fullmag_fem_plan_desc_v2. Preserve the
    // value imported by the versioned create entry point.

    const double nx = plan.dmi_interface_normal[0];
    const double ny = plan.dmi_interface_normal[1];
    const double nz = plan.dmi_interface_normal[2];
    const double len = std::sqrt(nx * nx + ny * ny + nz * nz);
    if (std::isfinite(len) && len > 1e-15) {
        ctx.dmi.interface_normal = {nx / len, ny / len, nz / len};
    } else {
        ctx.dmi.interface_normal = {0.0, 0.0, 1.0};
    }
    ctx.dmi.interface_normal_x_field.clear();
    ctx.dmi.interface_normal_y_field.clear();
    ctx.dmi.interface_normal_z_field.clear();

    ctx.dmi.bulk_enabled = plan.has_bulk_dmi != 0;
    ctx.dmi.bulk_D = plan.bulk_dmi_constant;
}

void initialize_rotated_dmi_plan_fields(
    Context &ctx,
    int has_rotated_interfacial_dmi,
    double rotated_interfacial_dmi_constant)
{
    ctx.dmi.rotated_interfacial_enabled = has_rotated_interfacial_dmi != 0;
    ctx.dmi.rotated_interfacial_D = rotated_interfacial_dmi_constant;
}

bool set_dmi_interface_normal_field(
    Context &ctx,
    const double *nx,
    const double *ny,
    const double *nz,
    uint64_t len,
    std::string &error)
{
    error.clear();
    if (nx == nullptr && ny == nullptr && nz == nullptr && len == 0u) {
        ctx.dmi.interface_normal_x_field.clear();
        ctx.dmi.interface_normal_y_field.clear();
        ctx.dmi.interface_normal_z_field.clear();
        return true;
    }
    if (nx == nullptr || ny == nullptr || nz == nullptr) {
        error = "FEM curvilinear DMI normal field requires non-null nx, ny, nz pointers";
        return false;
    }
    if (len != static_cast<uint64_t>(ctx.mesh.n_nodes)) {
        error = "FEM curvilinear DMI normal field length (" + std::to_string(len) +
            ") must match mesh node count (" + std::to_string(ctx.mesh.n_nodes) + ")";
        return false;
    }
    constexpr double kMinNorm = 1e-8;
    std::vector<double> norm_x(static_cast<size_t>(len), 0.0);
    std::vector<double> norm_y(static_cast<size_t>(len), 0.0);
    std::vector<double> norm_z(static_cast<size_t>(len), 0.0);
    for (size_t i = 0; i < static_cast<size_t>(len); ++i) {
        const double vx = nx[i];
        const double vy = ny[i];
        const double vz = nz[i];
        if (!std::isfinite(vx) || !std::isfinite(vy) || !std::isfinite(vz)) {
            error = "degenerate_normal_field: non-finite FEM DMI interface normal at node " +
                std::to_string(i);
            return false;
        }
        const double nrm = std::sqrt(vx * vx + vy * vy + vz * vz);
        if (!std::isfinite(nrm) || nrm <= kMinNorm) {
            error = "degenerate_normal_field: near-zero FEM DMI interface normal at node " +
                std::to_string(i);
            return false;
        }
        norm_x[i] = vx / nrm;
        norm_y[i] = vy / nrm;
        norm_z[i] = vz / nrm;
    }
    ctx.dmi.interface_normal_x_field = std::move(norm_x);
    ctx.dmi.interface_normal_y_field = std::move(norm_y);
    ctx.dmi.interface_normal_z_field = std::move(norm_z);
    return true;
}

// Umbrella translation unit retained for build systems that still list dmi.cpp.
} // namespace fullmag::fem
