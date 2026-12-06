/*
 * FEM material-fields core source contract.
 *
 * This source owns scalar material import, optional per-node material field
 * copies, optional per-element coefficient copies, field length checks,
 * finite-value checks, and scalar material convention validation. It does not import mesh topology, initialize magnetization, size field buffers, choose runtime devices, or compute interaction fields.
 */

#include "core/fem_material_fields.hpp"

#include "context.hpp"

#include <cmath>
#include <cstdint>
#include <limits>
#include <string>
#include <vector>

namespace fullmag::fem {
namespace {

void copy_field(std::vector<double> &dst, const double *src, uint64_t len) {
    if (src != nullptr && len > 0) {
        dst.assign(src, src + len);
    }
}

bool check_field_len(
    const std::vector<double> &field,
    const char *name,
    uint64_t expected_len,
    const char *expected_name,
    std::string &error)
{
    if (!field.empty() && field.size() != static_cast<size_t>(expected_len)) {
        error = std::string("material field '") + name + "' has length " +
                std::to_string(field.size()) + " but " + expected_name + "=" +
                std::to_string(expected_len);
        return false;
    }
    return true;
}

bool check_node_field_len(
    const Context &ctx,
    const std::vector<double> &field,
    const char *name,
    std::string &error)
{
    return check_field_len(field, name, ctx.mesh.n_nodes, "n_nodes", error);
}

bool check_element_field_len(
    const Context &ctx,
    const std::vector<double> &field,
    const char *name,
    std::string &error)
{
    return check_field_len(field, name, ctx.mesh.n_elements, "n_elements", error);
}

bool validate_field_values(
    const std::vector<double> &field,
    const char *name,
    bool require_positive,
    bool allow_zero,
    std::string &error)
{
    for (size_t i = 0; i < field.size(); ++i) {
        const double value = field[i];
        if (!std::isfinite(value)) {
            error = std::string("material field '") + name +
                    "' contains NaN/Inf at index " + std::to_string(i);
            return false;
        }
        if (require_positive) {
            const bool valid = allow_zero ? value >= 0.0 : value > 0.0;
            if (!valid) {
                error = std::string("material field '") + name +
                        "' contains invalid value " + std::to_string(value) +
                        " at index " + std::to_string(i);
                return false;
            }
        }
    }
    return true;
}

bool validate_elementwise_ms_values(const Context &ctx, std::string &error)
{
    const std::vector<double> &field = ctx.material_fields.Ms_element_field;
    if (field.empty()) {
        return true;
    }
    const std::vector<uint8_t> &magnetic_mask = ctx.mesh.magnetic_element_mask;
    if (!magnetic_mask.empty() && magnetic_mask.size() != field.size()) {
        error = "FEM mesh magnetic element mask does not match Ms_element_field extent";
        return false;
    }
    for (size_t i = 0; i < field.size(); ++i) {
        const double value = field[i];
        if (!std::isfinite(value)) {
            error = std::string("material field 'Ms_element_field'") +
                    " contains NaN/Inf at index " + std::to_string(i);
            return false;
        }
        const bool active = magnetic_mask.empty() || magnetic_mask[i] != 0u;
        if ((active && value <= 0.0) || (!active && value < 0.0)) {
            error = std::string("material field 'Ms_element_field'") +
                    " contains invalid value " + std::to_string(value) +
                    " at index " + std::to_string(i);
            return false;
        }
    }
    return true;
}

const char *first_unsupported_elementwise_ms_owner(const Context &ctx, bool gpu)
{
    // Keep this order aligned with the planner. Both CPU and GPU support
    // lumped-moment DG0 Ms across exchange, Poisson demag, Zeeman, relaxation,
    // MTJ interfaces, and observable reductions; consistent-mass DG0 Ms remains
    // CPU-only.
    if (!ctx.exchange.enabled) {
        return "exchange-disabled plan";
    }
    if (gpu && ctx.exchange.mfem.use_consistent_mass) {
        return "GPU consistent-mass exchange projection";
    }
    const bool fem_bem_demag = ctx.demag.enabled && (
        ctx.demag.realization == FULLMAG_FEM_DEMAG_FREDKIN_KOEHLER
#if FULLMAG_HAS_MFEM_STACK
        || ctx.poisson_demag.gpu_demag_mode == FULLMAG_FEM_GPU_DEMAG_DEVICE_HYPRE_FEM_BEM
#endif
    );
    if (fem_bem_demag) {
        return "FEM-BEM demag";
    }
    if (ctx.anisotropy.uniaxial_enabled) {
        return "uniaxial anisotropy";
    }
    if (ctx.anisotropy.cubic_enabled) {
        return "cubic anisotropy";
    }
    if (ctx.dmi.interfacial_enabled) {
        return "interfacial DMI";
    }
    if (ctx.dmi.rotated_interfacial_enabled) {
        return "rotated interfacial DMI";
    }
    if (ctx.dmi.bulk_enabled) {
        return "bulk DMI";
    }
    if (ctx.thermal_brown.temperature > 0.0) {
        return "thermal Brown interaction";
    }
    if (ctx.stt.zhang_li_enabled) {
        return "Zhang-Li STT";
    }
    if (ctx.stt.slonczewski_enabled) {
        return "Slonczewski STT";
    }
    // The prescribed-SOT RHS divides by a nodal Ms (or the scalar); a node
    // shared by two DG0 elements has no single Ms value.
    if (ctx.sot.enabled) {
        return "prescribed SOT";
    }
    if (ctx.oersted.has_cylinder || ctx.oersted.has_explicit_field) {
        return "Oersted interaction";
    }
    if (ctx.magnetoelastic.enabled) {
        return "magnetoelastic interaction";
    }
    return nullptr;
}

} // namespace

bool validate_material_field_spans(
    const fullmag_fem_plan_desc &plan,
    std::string &error)
{
    struct Span {
        const double *pointer;
        uint64_t length;
        const char *name;
    };
    const Span spans[] = {
        {plan.ms_field, plan.ms_field_len, "Ms_field"},
        {plan.a_field, plan.a_field_len, "A_field"},
        {plan.alpha_field, plan.alpha_field_len, "alpha_field"},
        {plan.ku_field, plan.ku_field_len, "Ku_field"},
        {plan.ku2_field, plan.ku2_field_len, "Ku2_field"},
        {plan.anisotropy_axis_x_field, plan.anisotropy_axis_x_field_len,
         "anisotropy_axis_x_field"},
        {plan.anisotropy_axis_y_field, plan.anisotropy_axis_y_field_len,
         "anisotropy_axis_y_field"},
        {plan.anisotropy_axis_z_field, plan.anisotropy_axis_z_field_len,
         "anisotropy_axis_z_field"},
        {plan.dind_field, plan.dind_field_len, "Dind_field"},
        {plan.dbulk_field, plan.dbulk_field_len, "Dbulk_field"},
        {plan.kc1_field, plan.kc1_field_len, "Kc1_field"},
        {plan.kc2_field, plan.kc2_field_len, "Kc2_field"},
        {plan.kc3_field, plan.kc3_field_len, "Kc3_field"},
        {plan.ms_element_field, plan.ms_element_field_len, "Ms_element_field"},
        {plan.a_element_field, plan.a_element_field_len, "A_element_field"},
    };
    for (const Span &span : spans) {
        if (span.length > static_cast<uint64_t>(std::numeric_limits<size_t>::max())) {
            error = std::string("material field '") + span.name +
                " length exceeds addressable memory";
            return false;
        }
        if (span.length != 0u && span.pointer == nullptr) {
            error = std::string("material field '") + span.name +
                "' pointer is null for non-zero length";
            return false;
        }
    }
    return true;
}

void initialize_material_plan_fields(Context &ctx, const fullmag_fem_plan_desc &plan) {
    ctx.material_fields.material = plan.material;
    copy_plan_material_fields(ctx, plan);
}

void copy_plan_material_fields(Context &ctx, const fullmag_fem_plan_desc &plan) {
    copy_field(ctx.material_fields.Ms_field, plan.ms_field, plan.ms_field_len);
    copy_field(ctx.material_fields.A_field, plan.a_field, plan.a_field_len);
    copy_field(ctx.material_fields.alpha_field, plan.alpha_field, plan.alpha_field_len);
    copy_field(ctx.material_fields.Ku_field, plan.ku_field, plan.ku_field_len);
    copy_field(ctx.material_fields.Ku2_field, plan.ku2_field, plan.ku2_field_len);
    copy_field(ctx.material_fields.Dind_field, plan.dind_field, plan.dind_field_len);
    copy_field(ctx.material_fields.Dbulk_field, plan.dbulk_field, plan.dbulk_field_len);
    copy_field(ctx.material_fields.Kc1_field, plan.kc1_field, plan.kc1_field_len);
    copy_field(ctx.material_fields.Kc2_field, plan.kc2_field, plan.kc2_field_len);
    copy_field(ctx.material_fields.Kc3_field, plan.kc3_field, plan.kc3_field_len);
    copy_field(
        ctx.material_fields.Ms_element_field,
        plan.ms_element_field,
        plan.ms_element_field_len);
    copy_field(
        ctx.material_fields.A_element_field,
        plan.a_element_field,
        plan.a_element_field_len);
}

bool validate_material_fields(const Context &ctx, std::string &error) {
    if (!check_node_field_len(ctx, ctx.material_fields.Ms_field, "Ms_field", error) ||
        !check_node_field_len(ctx, ctx.material_fields.A_field, "A_field", error) ||
        !check_node_field_len(ctx, ctx.material_fields.alpha_field, "alpha_field", error) ||
        !check_node_field_len(ctx, ctx.material_fields.Ku_field, "Ku_field", error) ||
        !check_node_field_len(ctx, ctx.material_fields.Ku2_field, "Ku2_field", error) ||
        !check_node_field_len(ctx, ctx.material_fields.Dind_field, "Dind_field", error) ||
        !check_node_field_len(ctx, ctx.material_fields.Dbulk_field, "Dbulk_field", error) ||
        !check_node_field_len(ctx, ctx.material_fields.Kc1_field, "Kc1_field", error) ||
        !check_node_field_len(ctx, ctx.material_fields.Kc2_field, "Kc2_field", error) ||
        !check_node_field_len(ctx, ctx.material_fields.Kc3_field, "Kc3_field", error) ||
        !check_element_field_len(
            ctx,
            ctx.material_fields.Ms_element_field,
            "Ms_element_field",
            error) ||
        !check_element_field_len(
            ctx,
            ctx.material_fields.A_element_field,
            "A_element_field",
            error)) {
        return false;
    }
    if (!ctx.material_fields.Ms_field.empty() &&
        !ctx.material_fields.Ms_element_field.empty()) {
        error = "FEM material coefficient 'Ms' has conflicting nodal P1 'ms_field' and element DG0 'ms_element_field' realizations";
        return false;
    }
    if (!ctx.material_fields.A_field.empty() &&
        !ctx.material_fields.A_element_field.empty()) {
        error = "FEM material coefficient 'A' has conflicting nodal P1 'a_field' and element DG0 'a_element_field' realizations";
        return false;
    }
    if (!validate_field_values(ctx.material_fields.Ms_field, "Ms_field", true, false, error) ||
        !validate_field_values(ctx.material_fields.A_field, "A_field", true, true, error) ||
        !validate_field_values(ctx.material_fields.alpha_field, "alpha_field", true, true, error) ||
        !validate_field_values(ctx.material_fields.Ku_field, "Ku_field", false, true, error) ||
        !validate_field_values(ctx.material_fields.Ku2_field, "Ku2_field", false, true, error) ||
        !validate_field_values(ctx.material_fields.Dind_field, "Dind_field", false, true, error) ||
        !validate_field_values(ctx.material_fields.Dbulk_field, "Dbulk_field", false, true, error) ||
        !validate_field_values(ctx.material_fields.Kc1_field, "Kc1_field", false, true, error) ||
        !validate_field_values(ctx.material_fields.Kc2_field, "Kc2_field", false, true, error) ||
        !validate_field_values(ctx.material_fields.Kc3_field, "Kc3_field", false, true, error) ||
        !validate_elementwise_ms_values(ctx, error) ||
        !validate_field_values(
            ctx.material_fields.A_element_field,
            "A_element_field",
            true,
            true,
            error)) {
        return false;
    }
    const bool has_magnetic_element = std::any_of(
        ctx.mesh.magnetic_element_mask.begin(),
        ctx.mesh.magnetic_element_mask.end(),
        [](uint8_t value) { return value != 0u; });
    if (!std::isfinite(ctx.material_fields.material.saturation_magnetisation) ||
        (has_magnetic_element && ctx.material_fields.material.saturation_magnetisation <= 0.0) ||
        ctx.material_fields.material.saturation_magnetisation < 0.0) {
        error = "material.saturation_magnetisation must be finite and > 0";
        return false;
    }
    if (!std::isfinite(ctx.material_fields.material.exchange_stiffness) ||
        ctx.material_fields.material.exchange_stiffness < 0.0) {
        error = "material.exchange_stiffness must be finite and >= 0";
        return false;
    }
    if (!std::isfinite(ctx.material_fields.material.damping) || ctx.material_fields.material.damping < 0.0) {
        error = "material.damping must be finite and >= 0";
        return false;
    }
    if (!std::isfinite(ctx.material_fields.material.gyromagnetic_ratio) ||
        (has_magnetic_element && ctx.material_fields.material.gyromagnetic_ratio <= 0.0) ||
        ctx.material_fields.material.gyromagnetic_ratio < 0.0) {
        error = "material.gyromagnetic_ratio must be finite and > 0; native FEM expects gamma_mu0 in m/(A s), not gamma in rad/(T s)";
        return false;
    }
    return true;
}

bool validate_elementwise_ms_runtime_support(const Context &ctx, std::string &error) {
    const bool has_ms = !ctx.material_fields.Ms_element_field.empty();
    const bool has_a = !ctx.material_fields.A_element_field.empty();
    if (!has_ms && !has_a) {
        return true;
    }

    const bool gpu = mfem_device_requests_gpu(ctx);
    const char *device = gpu ? "gpu" : "cpu";
    if (has_ms) {
        const char *owner = first_unsupported_elementwise_ms_owner(ctx, gpu);
        if (owner != nullptr) {
            error = std::string("Ms_element_field") + " is unsupported for " + owner +
                " on resolved device '" +
                device +
                "': this owner does not consume the common element/quadrature material accessor";
            return false;
        }
    }

    // A_e enters only the exchange weak form (and its assembled CSR matrix on
    // GPU). Unlike Ms_e it is not read by local-field, torque, or observable
    // owners.
    if (has_a && !ctx.exchange.enabled) {
        error = std::string("A_element_field") + " is unsupported for exchange-disabled plan" +
            " on resolved device '" + device +
            "': this runtime has no exchange weak form to consume the sharp coefficient";
        return false;
    }
    if (has_a && gpu && ctx.exchange.mfem.use_consistent_mass) {
        error = std::string("A_element_field") +
            " is unsupported for GPU consistent-mass exchange projection" +
            " on resolved device '" + device +
            "': consistent-mass exchange is CPU-only";
        return false;
    }
    return true;
}

bool validate_elementwise_ms_relaxation_support(const Context &ctx, std::string &error) {
    if (ctx.material_fields.Ms_element_field.empty() || !ctx.exchange.mfem.use_consistent_mass) {
        return true;
    }
    error =
        "Ms_element_field with consistent-mass exchange is unsupported for native FEM relaxation: "
        "consistent-mass DG0 Ms is qualified only for ordinary explicit-RK time evolution";
    return false;
}

} // namespace fullmag::fem
