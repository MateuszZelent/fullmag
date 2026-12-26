#include "fullmag_fem_driven_orbit.h"
#include "orbit_phase_grid.hpp"

#include "nonlinear_execution.hpp"
#if FULLMAG_FEM_NONLINEAR_CUDA
#include "gpu/frequency_domain/nonlinear/harmonic_balance.hpp"
#endif

#include <algorithm>
#include <array>
#include <cmath>
#include <cstdio>
#include <limits>
#include <string>
#include <vector>

#if FULLMAG_HAS_MFEM_STACK && FULLMAG_FEM_WITH_SLEPC
#include "cpu/frequency_domain/nonlinear/driven_orbit.hpp"
#include "cpu/frequency_domain/nonlinear/fem_orbit_field.hpp"
#include "cpu/mfem/runtime/interrupt.hpp"

#include <exception>
#endif

void fullmag_fem_set_global_error(const std::string &message);
void fullmag_fem_set_handle_error(fullmag_fem_backend *handle, const std::string &message);

namespace {

void write_error(char *buffer, std::size_t capacity, const char *reason) noexcept {
    if (buffer != nullptr && capacity != 0) {
        std::snprintf(buffer, capacity, "%s", reason);
    }
}

bool finite_positive(double value) noexcept {
    return std::isfinite(value) && value > 0.0;
}

bool finite_vector(const double *values, std::size_t count) noexcept {
    return std::all_of(values, values + count, [](double value) { return std::isfinite(value); });
}

bool validate_request(const fullmag_fem_driven_orbit_request_v1 &request) noexcept {
    if (request.abi_version != FULLMAG_FEM_DRIVEN_ORBIT_ABI_V1 ||
        request.struct_size != sizeof(request) ||
        !fullmag::fem::valid_orbit_phase_grid(
            request.harmonics, request.phase_samples, request.validation_samples) ||
        request.output_phase_count == 0 || request.max_newton_iterations == 0 ||
        request.max_newton_iterations > 200 || request.drive_ramp_steps == 0 ||
        request.drive_ramp_steps > 10000 || request.max_branch_steps == 0 ||
        request.max_branch_steps > 10000 || request.node_count == 0 ||
        !finite_positive(request.newton_rtol) || request.newton_rtol >= 1.0 ||
        !finite_positive(request.llg_residual_rtol) || request.llg_residual_rtol >= 1.0 ||
        !finite_positive(request.first_frequency_rad_s) ||
        !finite_positive(request.second_frequency_rad_s) ||
        request.first_frequency_rad_s == request.second_frequency_rad_s ||
        !finite_positive(request.initial_arc_step) || !finite_positive(request.min_arc_step) ||
        !finite_positive(request.max_arc_step) || request.min_arc_step > request.initial_arc_step ||
        request.initial_arc_step > request.max_arc_step || request.max_arc_step > 2.0 ||
        !finite_vector(request.drive_cos_a_per_m_xyz, 3) ||
        !finite_vector(request.drive_sin_a_per_m_xyz, 3) ||
        std::none_of(request.physics_fingerprint, request.physics_fingerprint + 32,
                     [](uint8_t value) { return value != 0u; })) {
        return false;
    }
    const bool nonzero_cos = std::any_of(
        request.drive_cos_a_per_m_xyz,
        request.drive_cos_a_per_m_xyz + 3,
        [](double value) { return value != 0.0; });
    const bool nonzero_sin = std::any_of(
        request.drive_sin_a_per_m_xyz,
        request.drive_sin_a_per_m_xyz + 3,
        [](double value) { return value != 0.0; });
    return nonzero_cos || nonzero_sin;
}

#if FULLMAG_HAS_MFEM_STACK && FULLMAG_FEM_WITH_SLEPC
using namespace fullmag::fem;
using namespace fullmag::fem::fd;

struct DrivenFieldWorkspace {
    nonlinear::FemOrbitField &field;
    std::vector<double> input;
    std::vector<double> output;
    std::string error;
};

bool evaluate_driven_fields(
    void *user_context,
    std::size_t phase_count,
    std::size_t spin_count,
    const double *,
    const double *magnetization_aos,
    double *effective_field_aos,
    char *error_message,
    std::size_t error_capacity) noexcept {
    auto &workspace = *static_cast<DrivenFieldWorkspace *>(user_context);
    const auto stride = 3 * spin_count;
    try {
        workspace.input.resize(stride);
        for (std::size_t phase = 0; phase < phase_count; ++phase) {
            std::copy_n(magnetization_aos + phase * stride, stride, workspace.input.data());
            if (!workspace.field.evaluate(workspace.input, workspace.output, workspace.error)) {
                write_error(error_message, error_capacity,
                            workspace.error.empty() ? "Driven FEM field evaluation failed" : workspace.error.c_str());
                return false;
            }
            std::copy_n(workspace.output.data(), stride, effective_field_aos + phase * stride);
        }
        return true;
    } catch (const std::exception &exception) {
        write_error(error_message, error_capacity, exception.what());
        return false;
    } catch (...) {
        write_error(error_message, error_capacity, "Unknown driven FEM field evaluation failure");
        return false;
    }
}

bool interrupted(void *context) noexcept {
    return poll_interrupt(*static_cast<Context *>(context));
}

struct AcceptedPointWorkspace {
    const fullmag_fem_driven_orbit_request_v1 &request;
    fullmag_fem_driven_orbit_accepted_point_fn_v1 callback;
    void *callback_user_data;
    const std::vector<std::size_t> &magnetic_nodes;
    const std::vector<std::size_t> &orbit_nodes;
    const std::vector<std::size_t> &orbit_spin_index_by_node;
    Context &context;
    std::string error;
};

bool cancel_branch(void *user_context) noexcept {
    auto &workspace = *static_cast<AcceptedPointWorkspace *>(user_context);
    return poll_interrupt(workspace.context);
}

DrivenOrbitBranchDecision stream_accepted_point(
    void *user_context,
    const DrivenOrbitBranchPoint &branch_point,
    const DrivenOrbitResult &orbit,
    char *error_message,
    std::size_t error_capacity) noexcept {
    auto &workspace = *static_cast<AcceptedPointWorkspace *>(user_context);
    try {
        const auto &nodes = workspace.magnetic_nodes;
        const auto &orbit_nodes = workspace.orbit_nodes;
        const auto &spin_index_by_node = workspace.orbit_spin_index_by_node;
        const auto node_count = static_cast<std::size_t>(workspace.request.node_count);
        const auto output_phases = static_cast<std::size_t>(workspace.request.output_phase_count);
        const auto full_stride = 3 * node_count;
        const auto active_stride = 3 * orbit_nodes.size();
        if (orbit.seed_phase_count != output_phases ||
            orbit.output_phase_count != output_phases ||
            orbit.sampled_m_aos.size() != output_phases * active_stride ||
            orbit.phase_samples > std::numeric_limits<uint32_t>::max() ||
            orbit.validation_samples > std::numeric_limits<uint32_t>::max()) {
            write_error(error_message, error_capacity,
                        "Driven FEM accepted point has inconsistent phase or mesh dimensions");
            return DrivenOrbitBranchDecision::callback_error;
        }

        std::vector<double> full_samples(output_phases * full_stride, 0.0);
        for (std::size_t phase = 0; phase < output_phases; ++phase) {
            for (std::size_t active = 0; active < nodes.size(); ++active) {
                const auto node = nodes[active];
                if (node >= spin_index_by_node.size() ||
                    spin_index_by_node[node] >= orbit_nodes.size()) {
                    write_error(error_message, error_capacity,
                                "Driven FEM accepted point has a magnetic node without a periodic orbit class");
                    return DrivenOrbitBranchDecision::callback_error;
                }
                const auto full_offset = phase * full_stride + 3 * node;
                const auto active_offset = phase * active_stride +
                    3 * spin_index_by_node[node];
                std::copy_n(orbit.sampled_m_aos.data() + active_offset, 3,
                            full_samples.data() + full_offset);
            }
        }

        fullmag_fem_driven_orbit_point_v1 point{};
        point.abi_version = FULLMAG_FEM_DRIVEN_ORBIT_POINT_ABI_V1;
        point.struct_size = sizeof(point);
        point.point_index = static_cast<uint64_t>(branch_point.point_index);
        switch (branch_point.kind) {
        case DrivenOrbitPointKind::first_fixed_frequency_anchor:
            point.point_kind = FULLMAG_FEM_DRIVEN_ORBIT_POINT_FIRST_FIXED_FREQUENCY;
            break;
        case DrivenOrbitPointKind::second_fixed_frequency_anchor:
            point.point_kind = FULLMAG_FEM_DRIVEN_ORBIT_POINT_SECOND_FIXED_FREQUENCY;
            break;
        case DrivenOrbitPointKind::palc_corrector:
            point.point_kind = FULLMAG_FEM_DRIVEN_ORBIT_POINT_PALC_CORRECTOR;
            break;
        }
        point.frequency_direction = branch_point.frequency_direction;
        point.caller_may_complete = branch_point.caller_may_complete ? 1u : 0u;
        point.has_frequency_fold_bracket = branch_point.has_frequency_fold_bracket ? 1u : 0u;
        if (branch_point.has_frequency_fold_bracket) {
            const auto &fold = branch_point.frequency_fold_bracket;
            point.fold_kind = fold.kind == DrivenOrbitFoldKind::local_maximum
                ? FULLMAG_FEM_DRIVEN_ORBIT_FOLD_LOCAL_MAXIMUM
                : FULLMAG_FEM_DRIVEN_ORBIT_FOLD_LOCAL_MINIMUM;
            point.fold_left_point_index = static_cast<uint64_t>(fold.left_point_index);
            point.fold_turning_point_index = static_cast<uint64_t>(fold.turning_point_index);
            point.fold_right_point_index = static_cast<uint64_t>(fold.right_point_index);
            point.fold_arclength_lower = fold.arclength_lower;
            point.fold_arclength_upper = fold.arclength_upper;
            point.fold_frequency_lower_rad_s = fold.frequency_lower_rad_s;
            point.fold_frequency_upper_rad_s = fold.frequency_upper_rad_s;
        }
        point.accepted_arc_step = branch_point.accepted_arc_step;
        point.cumulative_arclength = branch_point.cumulative_arclength;
        point.angular_frequency_rad_s = orbit.angular_frequency_rad_s;
        point.drive_scale = orbit.drive_scale;
        point.relative_gilbert_residual = orbit.relative_gilbert_residual;
        point.projected_residual = orbit.projected_residual;
        point.harmonics = static_cast<uint32_t>(orbit.harmonics);
        point.phase_samples = static_cast<uint32_t>(orbit.phase_samples);
        point.validation_samples = static_cast<uint32_t>(orbit.validation_samples);
        point.output_phase_count = static_cast<uint32_t>(output_phases);
        point.node_count = static_cast<uint64_t>(node_count);

        const auto samples_len = static_cast<uint64_t>(full_samples.size());
        const int decision = workspace.callback(
            workspace.callback_user_data, &point, full_samples.data(), samples_len);
        if (decision == FULLMAG_FEM_DRIVEN_ORBIT_CALLBACK_CONTINUE) {
            return DrivenOrbitBranchDecision::continue_branch;
        }
        if (decision == FULLMAG_FEM_DRIVEN_ORBIT_CALLBACK_COMPLETE && branch_point.caller_may_complete) {
            return DrivenOrbitBranchDecision::complete_at_point;
        }
        workspace.error = decision == FULLMAG_FEM_DRIVEN_ORBIT_CALLBACK_COMPLETE
            ? "Driven FEM branch completion is allowed only after both fixed-frequency anchors"
            : "Driven FEM accepted-point callback failed";
        write_error(error_message, error_capacity, workspace.error.c_str());
        return DrivenOrbitBranchDecision::callback_error;
    } catch (const std::exception &exception) {
        write_error(error_message, error_capacity, exception.what());
        return DrivenOrbitBranchDecision::callback_error;
    } catch (...) {
        write_error(error_message, error_capacity, "Unknown driven FEM accepted-point callback failure");
        return DrivenOrbitBranchDecision::callback_error;
    }
}

fullmag_fem_driven_orbit_summary_v1 summarize(const DrivenOrbitBranchResult &branch) noexcept {
    fullmag_fem_driven_orbit_summary_v1 summary{};
    summary.abi_version = FULLMAG_FEM_DRIVEN_ORBIT_SUMMARY_ABI_V1;
    summary.struct_size = sizeof(summary);
    summary.branch_status = static_cast<uint32_t>(branch.status);
    summary.last_solver_status = static_cast<uint32_t>(branch.last_solver_status);
    summary.accepted_point_count = static_cast<uint64_t>(branch.accepted_point_count);
    summary.accepted_palc_step_count = static_cast<uint64_t>(branch.accepted_palc_step_count);
    summary.retry_count = static_cast<uint64_t>(branch.retry_count);
    summary.frequency_fold_count = static_cast<uint64_t>(branch.frequency_fold_brackets.size());
    summary.last_angular_frequency_rad_s = branch.last_angular_frequency_rad_s;
    summary.last_accepted_arc_step = branch.last_accepted_arc_step;
    summary.next_arc_step = branch.next_arc_step;
    summary.cumulative_arclength = branch.cumulative_arclength;
    return summary;
}
#endif

} // namespace

template <bool Device>
static int trace_driven_orbit_impl(
    fullmag_fem_backend *handle,
    const fullmag_fem_driven_orbit_request_v1 *request,
    fullmag_fem_driven_orbit_accepted_point_fn_v1 on_accepted_point,
    void *callback_user_data,
    fullmag_fem_driven_orbit_summary_v1 *summary,
    fullmag_fem_nonlinear_gpu_receipt_v1 *receipt,
    fullmag_fem_nonlinear_gpu_poisson_v1 *poisson = nullptr) {
    if (fullmag::fem::reject_unqualified_mapped_operation(handle, __func__)) {
        return FULLMAG_FEM_ERR_UNAVAILABLE;
    }
    if (handle == nullptr) {
        fullmag_fem_set_global_error("Driven FEM orbit requires a backend handle");
        return FULLMAG_FEM_ERR_INVALID;
    }
    if (summary != nullptr) {
        *summary = {};
        summary->abi_version = FULLMAG_FEM_DRIVEN_ORBIT_SUMMARY_ABI_V1;
        summary->struct_size = sizeof(*summary);
        summary->branch_status = FULLMAG_FEM_DRIVEN_ORBIT_BRANCH_INVALID_INPUT;
        summary->last_solver_status = FULLMAG_FEM_DRIVEN_ORBIT_SOLVER_INVALID_INPUT;
    }
    handle->last_error.clear();
    if (request == nullptr || on_accepted_point == nullptr || summary == nullptr ||
        !validate_request(*request)) {
        fullmag_fem_set_handle_error(handle, "Invalid driven FEM orbit ABI request");
        return FULLMAG_FEM_ERR_INVALID;
    }

#if FULLMAG_HAS_MFEM_STACK && FULLMAG_FEM_WITH_SLEPC
    using namespace fullmag::fem;
    using namespace fullmag::fem::fd;
    try {
        auto &ctx = handle->context;
        const auto size_limit = std::numeric_limits<std::size_t>::max();
        if (ctx.mesh.n_nodes == 0 || ctx.mesh.n_nodes > size_limit / 3 ||
            request->node_count != static_cast<uint64_t>(ctx.mesh.n_nodes)) {
            fullmag_fem_set_handle_error(handle, "Driven FEM orbit request mesh does not match the backend");
            return FULLMAG_FEM_ERR_INVALID;
        }
        const auto node_count = static_cast<std::size_t>(ctx.mesh.n_nodes);
        if (request->output_phase_count > size_limit / (3 * node_count)) {
            fullmag_fem_set_handle_error(handle, "Driven FEM orbit request mesh or phase dimensions do not match the backend");
            return FULLMAG_FEM_ERR_INVALID;
        }
        ctx.interrupt.step_interrupted = false;
        if (poll_interrupt(ctx)) {
            if (summary != nullptr) {
                summary->branch_status = FULLMAG_FEM_DRIVEN_ORBIT_BRANCH_CANCELLED;
                summary->last_solver_status = FULLMAG_FEM_DRIVEN_ORBIT_SOLVER_CANCELLED;
            }
            fullmag_fem_set_handle_error(handle, "Driven FEM orbit interrupted");
            return FULLMAG_FEM_ERR_INTERRUPTED;
        }

        nonlinear::abi::Execution<Device> execution(ctx);
        auto &field = execution.field;
        std::string field_error;
        if (!field.prepare_driven(field_error)) {
            fullmag_fem_set_handle_error(handle, field_error);
            return FULLMAG_FEM_ERR_UNAVAILABLE;
        }
        const auto &nodes = field.magnetic_nodes();
        const auto &orbit_nodes = field.orbit_nodes();
        const auto full_stride = 3 * node_count;
        const auto active_stride = 3 * orbit_nodes.size();
        const auto output_phases = static_cast<std::size_t>(request->output_phase_count);
        if (nodes.size() == 0 || orbit_nodes.empty() ||
            output_phases > size_limit / active_stride) {
            fullmag_fem_set_handle_error(handle, "Driven FEM orbit active-node or output dimensions overflow");
            return FULLMAG_FEM_ERR_INVALID;
        }

        std::vector<double> reference_active(active_stride);
        std::vector<double> seed_active(output_phases * active_stride);
        const auto &reference_full = field.reference_m_xyz();
        if (reference_full.size() != full_stride) {
            fullmag_fem_set_handle_error(handle, "Driven FEM orbit reference state does not match the FEM mesh");
            return FULLMAG_FEM_ERR_INTERNAL;
        }
        for (std::size_t active = 0; active < orbit_nodes.size(); ++active) {
            std::copy_n(reference_full.data() + 3 * orbit_nodes[active], 3,
                        reference_active.data() + 3 * active);
        }
        for (std::size_t phase = 0; phase < output_phases; ++phase) {
            std::copy_n(reference_active.data(), active_stride,
                        seed_active.data() + phase * active_stride);
        }

        DrivenOrbitProblem problem{};
        problem.spin_count = orbit_nodes.size();
        problem.seed_phase_count = output_phases;
        problem.harmonics = request->harmonics;
        problem.phase_samples = request->phase_samples;
        problem.validation_samples = request->validation_samples;
        problem.output_phase_count = request->output_phase_count;
        problem.max_iterations = request->max_newton_iterations;
        problem.periodic_cell = field.has_periodic_cell();
        problem.seed_m_aos = seed_active.data();
        problem.reference_m_aos = reference_active.data();
        problem.spin_action_j_s = field.spin_weights_j_s().data();
        problem.alpha_by_spin = field.alpha_by_spin().data();
        problem.gamma0_m_per_a_s = ctx.material_fields.material.gyromagnetic_ratio;
        problem.drive_cos_a_per_m_xyz = {
            request->drive_cos_a_per_m_xyz[0],
            request->drive_cos_a_per_m_xyz[1],
            request->drive_cos_a_per_m_xyz[2],
        };
        problem.drive_sin_a_per_m_xyz = {
            request->drive_sin_a_per_m_xyz[0],
            request->drive_sin_a_per_m_xyz[1],
            request->drive_sin_a_per_m_xyz[2],
        };
        problem.newton_rtol = request->newton_rtol;
        problem.llg_residual_rtol = request->llg_residual_rtol;
        std::copy_n(request->physics_fingerprint, problem.physics_fingerprint.size(),
                    problem.physics_fingerprint.begin());
        problem.field_is_phase_local = true;
        problem.interrupt_user_context = &ctx;
        problem.should_interrupt = interrupted;

        DrivenOrbitBranchPolicy policy{};
        policy.first_frequency_rad_s = request->first_frequency_rad_s;
        policy.second_frequency_rad_s = request->second_frequency_rad_s;
        policy.drive_ramp_steps = request->drive_ramp_steps;
        policy.initial_arc_step = request->initial_arc_step;
        policy.min_arc_step = request->min_arc_step;
        policy.max_arc_step = request->max_arc_step;
        policy.max_steps = request->max_branch_steps;

        AcceptedPointWorkspace accepted_workspace{
            *request, on_accepted_point, callback_user_data, nodes, orbit_nodes,
            field.orbit_spin_index_by_node(), ctx, {}};
        DrivenOrbitBranchCallbacks callbacks{};
        callbacks.user_context = &accepted_workspace;
        callbacks.cancel_requested = cancel_branch;
        callbacks.on_certified_point = stream_accepted_point;

        execution.prepared();
        const auto branch = [&]() {
#if FULLMAG_FEM_NONLINEAR_CUDA
            if constexpr (Device) {
                return nonlinear::gpu::continue_driven_orbit_branch(problem, policy, callbacks, field);
            } else
#endif
            {
                DrivenFieldWorkspace field_workspace{field, {}, {}, {}};
                problem.field = {&field_workspace, evaluate_driven_fields};
                return fd::continue_driven_orbit_branch(problem, policy, callbacks);
            }
        }();
        *summary = summarize(branch);
        if (ctx.interrupt.step_interrupted || poll_interrupt(ctx) || branch.status == DrivenOrbitBranchStatus::cancelled) {
            fullmag_fem_set_handle_error(handle, "Driven FEM orbit interrupted");
            return FULLMAG_FEM_ERR_INTERRUPTED;
        }
        if (branch.status == DrivenOrbitBranchStatus::completed) {
            execution.finish(receipt, poisson);
            return FULLMAG_FEM_OK;
        }
        const char *message = branch.message[0] == '\0'
            ? "Driven FEM orbit branch did not complete successfully"
            : branch.message.data();
        fullmag_fem_set_handle_error(handle, message);
        if (branch.status == DrivenOrbitBranchStatus::invalid_input) {
            return FULLMAG_FEM_ERR_INVALID;
        }
        if (branch.status == DrivenOrbitBranchStatus::callback_failed) {
            return FULLMAG_FEM_ERR_INTERNAL;
        }
        return FULLMAG_FEM_ERR_INTERNAL;
    } catch (const std::exception &exception) {
        fullmag_fem_set_handle_error(handle, exception.what());
        return FULLMAG_FEM_ERR_INTERNAL;
    } catch (...) {
        fullmag_fem_set_handle_error(handle, "Unknown native FEM driven-orbit failure");
        return FULLMAG_FEM_ERR_INTERNAL;
    }
#else
    (void)receipt;
    (void)poisson;
    fullmag_fem_set_handle_error(handle, "Driven FEM orbit requires native MFEM and real PETSc/SLEPc");
    return FULLMAG_FEM_ERR_UNAVAILABLE;
#endif
}

int fullmag_fem_backend_trace_driven_orbit_v1(
    fullmag_fem_backend *handle,
    const fullmag_fem_driven_orbit_request_v1 *request,
    fullmag_fem_driven_orbit_accepted_point_fn_v1 on_accepted_point,
    void *callback_user_data,
    fullmag_fem_driven_orbit_summary_v1 *summary) {
    return trace_driven_orbit_impl<false>(
        handle, request, on_accepted_point, callback_user_data, summary, nullptr);
}

int fullmag_fem_backend_trace_driven_orbit_gpu_v1(
    fullmag_fem_backend *handle,
    const fullmag_fem_driven_orbit_request_v1 *request,
    fullmag_fem_driven_orbit_accepted_point_fn_v1 on_accepted_point,
    void *callback_user_data,
    fullmag_fem_driven_orbit_summary_v1 *summary,
    fullmag_fem_nonlinear_gpu_receipt_v1 *receipt) {
    fullmag_fem_nonlinear_gpu_poisson_v1 poisson{};
    return fullmag_fem_backend_trace_driven_orbit_gpu_v2(
        handle, request, on_accepted_point, callback_user_data, summary, receipt, &poisson);
}

int fullmag_fem_backend_trace_driven_orbit_gpu_v2(
    fullmag_fem_backend *handle,
    const fullmag_fem_driven_orbit_request_v1 *request,
    fullmag_fem_driven_orbit_accepted_point_fn_v1 on_accepted_point,
    void *callback_user_data,
    fullmag_fem_driven_orbit_summary_v1 *summary,
    fullmag_fem_nonlinear_gpu_receipt_v1 *receipt,
    fullmag_fem_nonlinear_gpu_poisson_v1 *poisson) {
    return fullmag::fem::nonlinear::abi::invoke_gpu(handle, receipt, poisson, [&](auto device) {
        return trace_driven_orbit_impl<decltype(device)::value>(
            handle, request, on_accepted_point, callback_user_data, summary, receipt, poisson);
    });
}
