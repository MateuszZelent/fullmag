/*
 * FEM state core source contract.
 *
 * This source owns initial magnetization pointer/length validation, state copy,
 * static-periodic magnetization projection, and time/step reset during native
 * FEM Context construction. It does not import mesh topology, material coefficients, field buffers, runtime devices, or interaction physics.
 */

#include "core/fem_state.hpp"

#include "context.hpp"
#include "cpu/mfem/runtime/aos_field.hpp"

#include <utility>
#include <vector>

namespace fullmag::fem {

bool initialize_state_plan_fields(
    Context &ctx,
    const fullmag_fem_plan_desc &plan,
    std::string &error)
{
    bool has_magnetic_element = false;
    for (uint8_t flag : ctx.mesh.magnetic_element_mask) {
        if (flag != 0u) {
            has_magnetic_element = true;
            break;
        }
    }
    if (!has_magnetic_element && plan.initial_magnetization_len == 0u) {
        ctx.state.step_count = 0;
        ctx.state.current_time = 0.0;
        ctx.state.m_xyz.assign(static_cast<size_t>(ctx.mesh.magnetization_dof_count()) * 3u, 0.0);
        return true;
    }
    if (plan.initial_magnetization_xyz == nullptr) {
        error = "initial magnetization pointer is null";
        return false;
    }
    const uint64_t expected_m_len = static_cast<uint64_t>(ctx.mesh.magnetization_dof_count()) * 3ull;
    if (plan.initial_magnetization_len != expected_m_len) {
        error = "initial magnetization length mismatch";
        return false;
    }

    std::vector<double> initial_m(
        plan.initial_magnetization_xyz,
        plan.initial_magnetization_xyz + static_cast<size_t>(plan.initial_magnetization_len));
    if (!project_static_periodic_aos_checked(ctx, initial_m, error)) {
        error = "initial magnetization periodic projection failed: " + error;
        return false;
    }
    if (ctx.base_plan.fe_order == 2u) {
        if (!validate_p2_magnetization_input(ctx, initial_m, error)) return false;
    } else if (!normalize_active_magnetization_aos(ctx, initial_m, error)) {
        error = "initial magnetization normalization failed: " + error;
        return false;
    }
    ctx.state.step_count = 0;
    ctx.state.current_time = 0.0;
    ctx.state.m_xyz = std::move(initial_m);
    return true;
}

} // namespace fullmag::fem
