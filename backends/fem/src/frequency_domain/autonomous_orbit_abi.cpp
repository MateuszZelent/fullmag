#include "fullmag_fem_autonomous_orbit.h"
#include "orbit_phase_grid.hpp"

#include "nonlinear_execution.hpp"
#if FULLMAG_FEM_NONLINEAR_CUDA
#include "gpu/frequency_domain/nonlinear/harmonic_balance.hpp"
#endif

#include <algorithm>
#include <array>
#include <cmath>
#include <cstdio>
#include <exception>
#include <limits>
#include <optional>
#include <string>
#include <vector>

#if FULLMAG_HAS_MFEM_STACK && FULLMAG_FEM_WITH_SLEPC
#include "cpu/frequency_domain/nonlinear/autonomous_orbit.hpp"
#include "cpu/frequency_domain/nonlinear/fem_orbit_field.hpp"
#include "cpu/mfem/interactions/sot.hpp"
#include "cpu/mfem/runtime/interrupt.hpp"
#endif

void fullmag_fem_set_global_error(const std::string &message);
void fullmag_fem_set_handle_error(fullmag_fem_backend *handle, const std::string &message);

namespace {

void write_error(char *buffer, std::size_t capacity, const char *reason) noexcept {
    if (buffer != nullptr && capacity != 0u) {
        std::snprintf(buffer, capacity, "%s", reason);
    }
}
bool finite_positive(double value) noexcept {
    return std::isfinite(value) && value > 0.0;
}

bool finite_nonzero(double value) noexcept {
    return std::isfinite(value) && value != 0.0;
}

bool current_matches_reference(double requested, double reference) noexcept {
    if (!std::isfinite(requested) || !std::isfinite(reference) ||
        requested == 0.0 || reference == 0.0) {
        return false;
    }
    const double scale = std::max(std::abs(requested), std::abs(reference));
    return std::abs(requested - reference) <=
        64.0 * std::numeric_limits<double>::epsilon() * scale;
}

bool nonzero_fingerprint(const uint8_t fingerprint[32]) noexcept {
    return std::any_of(fingerprint, fingerprint + 32u,
                       [](uint8_t value) { return value != 0u; });
}

bool validate_request(const fullmag_fem_autonomous_orbit_request_v1 &request) noexcept {
    if (request.abi_version != FULLMAG_FEM_AUTONOMOUS_ORBIT_ABI_V1 ||
        request.struct_size != sizeof(request) ||
        request.precision != FULLMAG_FEM_PRECISION_DOUBLE ||
        !fullmag::fem::valid_orbit_phase_grid(
            request.harmonics, request.phase_samples, request.validation_samples) ||
        request.seed_phase_count < 2ull * request.harmonics + 1ull ||
        request.output_phase_count < 2ull * request.harmonics + 1ull ||
        request.phase_samples == 0u || request.validation_samples == 0u ||
        request.max_iterations == 0u || request.max_iterations > 200u ||
        request.node_count == 0u ||
        request.reference_m_xyz == nullptr ||
        !finite_positive(request.newton_rtol) || request.newton_rtol >= 1.0 ||
        !finite_positive(request.llgs_residual_rtol) || request.llgs_residual_rtol >= 1.0 ||
        !finite_positive(request.power_balance_rtol) || request.power_balance_rtol >= 1.0 ||
        !finite_nonzero(request.first_current_density_a_per_m2) ||
        !finite_positive(request.first_frequency_seed_rad_s) ||
        !nonzero_fingerprint(request.physics_fingerprint_sha256) ||
        request.first_seed_m_xyz == nullptr) {
        return false;
    }

    if (request.max_branch_steps == 0u) {
        return request.second_seed_m_xyz == nullptr &&
            request.second_seed_len == 0u &&
            request.second_current_density_a_per_m2 == 0.0 &&
            request.second_frequency_seed_rad_s == 0.0 &&
            request.initial_arc_step == 0.0 &&
            request.min_arc_step == 0.0 &&
            request.max_arc_step == 0.0;
    }
    if (request.max_branch_steps > 10000u ||
        request.second_seed_m_xyz == nullptr ||
        request.second_seed_len == 0u ||
        !finite_nonzero(request.second_current_density_a_per_m2) ||
        !finite_positive(request.second_frequency_seed_rad_s) ||
        request.first_current_density_a_per_m2 == request.second_current_density_a_per_m2 ||
        std::signbit(request.first_current_density_a_per_m2) !=
            std::signbit(request.second_current_density_a_per_m2) ||
        !finite_positive(request.initial_arc_step) ||
        !finite_positive(request.min_arc_step) ||
        !finite_positive(request.max_arc_step) ||
        request.max_arc_step > 2.0 ||
        request.min_arc_step > request.initial_arc_step ||
        request.initial_arc_step > request.max_arc_step) {
        return false;
    }
    return true;
}

#if FULLMAG_HAS_MFEM_STACK && FULLMAG_FEM_WITH_SLEPC
using namespace fullmag::fem;
using namespace fullmag::fem::fd;
using fullmag::fem::nonlinear::FemOrbitField;

struct OrbitFieldWorkspace {
    FemOrbitField &field;
    std::vector<double> input;
    std::vector<double> output;
    std::string error;
};

bool evaluate_orbit_fields(
    void *user_context,
    std::size_t phase_count,
    std::size_t spin_count,
    const double *,
    const double *magnetization_aos,
    double *effective_field_aos,
    char *error_message,
    std::size_t error_capacity) noexcept {
    auto &workspace = *static_cast<OrbitFieldWorkspace *>(user_context);
    const auto stride = 3u * spin_count;
    try {
        workspace.error.clear();
        workspace.input.resize(stride);
        for (std::size_t phase = 0; phase < phase_count; ++phase) {
            std::copy_n(magnetization_aos + phase * stride, stride, workspace.input.data());
            if (!workspace.field.evaluate(workspace.input, workspace.output, workspace.error)) {
                write_error(error_message, error_capacity,
                    workspace.error.empty() ? "Autonomous FEM field evaluation failed" :
                                               workspace.error.c_str());
                return false;
            }
            std::copy_n(workspace.output.data(), stride,
                        effective_field_aos + phase * stride);
        }
        return true;
    } catch (const std::exception &exception) {
        write_error(error_message, error_capacity, exception.what());
        return false;
    } catch (...) {
        write_error(error_message, error_capacity, "Unknown autonomous FEM field evaluation failure");
        return false;
    }
}

struct TorqueWorkspace {
    FemOrbitField &field;
    std::string error;
};

bool evaluate_autonomous_torque(
    void *user_context,
    std::size_t phase_count,
    std::size_t spin_count,
    const double *phase_rad,
    const double *magnetization_aos,
    double current_density_a_per_m2,
    double *direct_torque_aos,
    char *error_message,
    std::size_t error_capacity) noexcept {
    auto &workspace = *static_cast<TorqueWorkspace *>(user_context);
    try {
        workspace.error.clear();
        if (!workspace.field.evaluate_current_torque_batch(
                phase_count, spin_count, phase_rad, magnetization_aos,
                current_density_a_per_m2, direct_torque_aos, workspace.error)) {
            write_error(error_message, error_capacity,
                workspace.error.empty() ? "Autonomous FEM current torque evaluation failed" :
                                           workspace.error.c_str());
            return false;
        }
        return true;
    } catch (const std::exception &exception) {
        write_error(error_message, error_capacity, exception.what());
        return false;
    } catch (...) {
        write_error(error_message, error_capacity, "Unknown autonomous FEM torque evaluation failure");
        return false;
    }
}

bool interrupted(void *context) noexcept {
    return poll_interrupt(*static_cast<Context *>(context));
}

struct AcceptedPointWorkspace {
    const fullmag_fem_autonomous_orbit_request_v1 &request;
    fullmag_fem_autonomous_orbit_accepted_point_fn_v1 callback;
    void *callback_user_data;
    const std::vector<std::size_t> &orbit_nodes;
    Context &context;
    bool single_point = false;
    std::vector<double> full_samples;
    std::string error;
};

bool cancel_branch(void *user_context) noexcept {
    auto &workspace = *static_cast<AcceptedPointWorkspace *>(user_context);
    return poll_interrupt(workspace.context);
}

AutonomousOrbitBranchDecision stream_accepted_point(
    void *user_context,
    const AutonomousOrbitBranchPoint &branch_point,
    const AutonomousOrbitResult &orbit,
    char *error_message,
    std::size_t error_capacity) noexcept {
    auto &workspace = *static_cast<AcceptedPointWorkspace *>(user_context);
    try {
        const auto &orbit_nodes = workspace.orbit_nodes;
        const auto node_count = static_cast<std::size_t>(workspace.request.node_count);
        const auto output_phases = static_cast<std::size_t>(workspace.request.output_phase_count);
        const auto size_limit = std::numeric_limits<std::size_t>::max();
        if (node_count == 0u || node_count > size_limit / 3u || orbit_nodes.empty() ||
            orbit_nodes.size() > size_limit / 3u || output_phases == 0u ||
            output_phases > size_limit / (3u * node_count) ||
            output_phases > size_limit / (3u * orbit_nodes.size())) {
            write_error(error_message, error_capacity,
                        "Autonomous FEM accepted point dimensions overflow the callback layout");
            return AutonomousOrbitBranchDecision::callback_error;
        }
        const auto full_stride = 3u * node_count;
        const auto active_stride = 3u * orbit_nodes.size();
        if (!orbit.certified || !orbit.fundamental_period_verified ||
            orbit.spin_count != orbit_nodes.size() ||
            orbit.output_phase_count != output_phases ||
            orbit.sampled_m_aos.size() != output_phases * active_stride ||
            orbit.phase_samples > std::numeric_limits<uint32_t>::max() ||
            orbit.validation_samples > std::numeric_limits<uint32_t>::max() ||
            orbit.harmonics > std::numeric_limits<uint32_t>::max()) {
            write_error(error_message, error_capacity,
                        "Autonomous FEM accepted point has incomplete certificates or inconsistent dimensions");
            return AutonomousOrbitBranchDecision::callback_error;
        }

        workspace.full_samples.assign(output_phases * full_stride, 0.0);
        for (std::size_t phase = 0; phase < output_phases; ++phase) {
            for (std::size_t spin = 0; spin < orbit_nodes.size(); ++spin) {
                const auto node = orbit_nodes[spin];
                if (node >= node_count) {
                    write_error(error_message, error_capacity,
                                "Autonomous FEM accepted point has a spin outside the parent mesh");
                    return AutonomousOrbitBranchDecision::callback_error;
                }
                std::copy_n(
                    orbit.sampled_m_aos.data() + phase * active_stride + 3u * spin,
                    3u,
                    workspace.full_samples.data() + phase * full_stride + 3u * node);
            }
        }

        fullmag_fem_autonomous_orbit_point_v1 point{};
        point.abi_version = FULLMAG_FEM_AUTONOMOUS_ORBIT_POINT_ABI_V1;
        point.struct_size = sizeof(point);
        point.point_index = static_cast<uint64_t>(branch_point.point_index);
        if (workspace.single_point) {
            point.point_kind = FULLMAG_FEM_AUTONOMOUS_ORBIT_POINT_SINGLE_FIXED_CURRENT;
            point.current_direction = 0;
            point.accepted_arc_step = 0.0;
            point.cumulative_arclength = 0.0;
            point.accepted_palc_step = 0u;
            point.attempt_count = 1u;
            point.retry_count = 0u;
        } else {
            point.accepted_palc_step =
                static_cast<uint64_t>(branch_point.accepted_palc_step);
            switch (branch_point.kind) {
            case AutonomousOrbitPointKind::first_fixed_current_anchor:
                point.point_kind = FULLMAG_FEM_AUTONOMOUS_ORBIT_POINT_FIRST_CURRENT_ANCHOR;
                break;
            case AutonomousOrbitPointKind::second_fixed_current_anchor:
                point.point_kind = FULLMAG_FEM_AUTONOMOUS_ORBIT_POINT_SECOND_CURRENT_ANCHOR;
                break;
            case AutonomousOrbitPointKind::palc_corrector:
                point.point_kind = FULLMAG_FEM_AUTONOMOUS_ORBIT_POINT_PALC_CORRECTOR;
                break;
            }
            point.current_direction = static_cast<int32_t>(branch_point.current_direction);
            point.accepted_arc_step = branch_point.accepted_arc_step;
            point.cumulative_arclength = branch_point.cumulative_arclength;
            point.attempt_count = static_cast<uint64_t>(branch_point.attempt_count);
            point.retry_count = static_cast<uint64_t>(branch_point.retry_count);
        }
        point.fundamental_period_verified = orbit.fundamental_period_verified ? 1u : 0u;
        point.harmonics = static_cast<uint32_t>(orbit.harmonics);
        point.phase_samples = static_cast<uint32_t>(orbit.phase_samples);
        point.validation_samples = static_cast<uint32_t>(orbit.validation_samples);
        point.output_phase_count = static_cast<uint32_t>(output_phases);
        point.node_count = static_cast<uint64_t>(node_count);
        point.active_spin_count = static_cast<uint64_t>(orbit.spin_count);
        point.angular_frequency_rad_s = orbit.angular_frequency_rad_s;
        point.current_density_a_per_m2 = orbit.current_density_a_per_m2;
        point.frequency_scale_rad_s = workspace.single_point
            ? orbit.angular_frequency_rad_s : orbit.frequency_scale_rad_s;
        point.current_scale_a_per_m2 = workspace.single_point
            ? std::abs(orbit.current_density_a_per_m2) : orbit.current_scale_a_per_m2;
        point.relative_llgs_residual = orbit.relative_llgs_residual;
        point.maximum_relative_tangency_tau = orbit.maximum_relative_tangency_tau;
        point.projected_residual = orbit.projected_residual;
        point.gilbert_work_power_w = orbit.gilbert_work_power_w;
        point.current_work_power_w = orbit.current_work_power_w;
        point.relative_power_imbalance = orbit.relative_power_imbalance;

        const auto samples_len = static_cast<uint64_t>(workspace.full_samples.size());
        const int decision = workspace.callback(
            workspace.callback_user_data, &point, workspace.full_samples.data(), samples_len);
        if (decision == FULLMAG_FEM_AUTONOMOUS_ORBIT_CALLBACK_CONTINUE) {
            return AutonomousOrbitBranchDecision::continue_branch;
        }
        write_error(error_message, error_capacity,
                    "Autonomous FEM accepted-point callback returned an error");
        return AutonomousOrbitBranchDecision::callback_error;
    } catch (const std::exception &exception) {
        write_error(error_message, error_capacity, exception.what());
        return AutonomousOrbitBranchDecision::callback_error;
    } catch (...) {
        write_error(error_message, error_capacity, "Unknown autonomous FEM callback failure");
        return AutonomousOrbitBranchDecision::callback_error;
    }
}

fullmag_fem_autonomous_orbit_summary_v1 summarize(
    const AutonomousOrbitBranchResult &branch) noexcept {
    fullmag_fem_autonomous_orbit_summary_v1 summary{};
    summary.abi_version = FULLMAG_FEM_AUTONOMOUS_ORBIT_SUMMARY_ABI_V1;
    summary.struct_size = sizeof(summary);
    summary.branch_status = static_cast<uint32_t>(branch.status);
    summary.last_solver_status = static_cast<uint32_t>(branch.last_solver_status);
    summary.accepted_point_count = static_cast<uint64_t>(branch.accepted_point_count);
    summary.accepted_palc_step_count = static_cast<uint64_t>(branch.accepted_palc_step_count);
    summary.retry_count = static_cast<uint64_t>(branch.retry_count);
    summary.has_certified_point = branch.has_certified_point ? 1u : 0u;
    summary.reserved = 0u;
    summary.last_angular_frequency_rad_s = branch.last_angular_frequency_rad_s;
    summary.last_current_density_a_per_m2 = branch.last_current_density_a_per_m2;
    summary.last_accepted_arc_step = branch.last_accepted_arc_step;
    summary.next_arc_step = branch.next_arc_step;
    summary.cumulative_arclength = branch.cumulative_arclength;
    return summary;
}
#endif

} // namespace

template <bool Device>
static int trace_autonomous_orbit_impl(
    fullmag_fem_backend *handle,
    const fullmag_fem_autonomous_orbit_request_v1 *request,
    fullmag_fem_autonomous_orbit_accepted_point_fn_v1 on_accepted_point,
    void *callback_user_data,
    fullmag_fem_autonomous_orbit_summary_v1 *summary,
    fullmag_fem_nonlinear_gpu_receipt_v1 *receipt,
    fullmag_fem_nonlinear_gpu_poisson_v1 *poisson = nullptr) {
    if (fullmag::fem::reject_unqualified_mapped_operation(handle, __func__)) {
        return FULLMAG_FEM_ERR_UNAVAILABLE;
    }
    if (handle == nullptr) {
        fullmag_fem_set_global_error("Autonomous FEM orbit requires a backend handle");
        return FULLMAG_FEM_ERR_INVALID;
    }
    handle->last_error.clear();
    if (summary != nullptr) {
        *summary = {};
        summary->abi_version = FULLMAG_FEM_AUTONOMOUS_ORBIT_SUMMARY_ABI_V1;
        summary->struct_size = sizeof(*summary);
        summary->branch_status = FULLMAG_FEM_AUTONOMOUS_ORBIT_BRANCH_INVALID_INPUT;
        summary->last_solver_status = FULLMAG_FEM_AUTONOMOUS_ORBIT_SOLVER_INVALID_INPUT;
    }
    if (request == nullptr || on_accepted_point == nullptr || summary == nullptr ||
        !validate_request(*request)) {
        fullmag_fem_set_handle_error(handle, "Invalid autonomous FEM orbit ABI request");
        return FULLMAG_FEM_ERR_INVALID;
    }

#if FULLMAG_HAS_MFEM_STACK && FULLMAG_FEM_WITH_SLEPC
    using namespace fullmag::fem;
    using namespace fullmag::fem::fd;
    try {
        auto &ctx = handle->context;
        const std::size_t size_limit = std::numeric_limits<std::size_t>::max();
        if (ctx.mesh.n_nodes == 0u || ctx.mesh.n_nodes > size_limit / 3u ||
            request->node_count != static_cast<uint64_t>(ctx.mesh.n_nodes)) {
            fullmag_fem_set_handle_error(handle,
                "Autonomous FEM orbit request mesh does not match the backend");
            return FULLMAG_FEM_ERR_INVALID;
        }
        const auto node_count = static_cast<std::size_t>(ctx.mesh.n_nodes);
        const auto full_stride = 3u * node_count;
        if (request->seed_phase_count > size_limit / full_stride ||
            request->output_phase_count > size_limit / full_stride ||
            request->reference_len != full_stride ||
            request->first_seed_len != request->seed_phase_count * full_stride ||
            (request->max_branch_steps != 0u &&
             request->second_seed_len != request->seed_phase_count * full_stride)) {
            fullmag_fem_set_handle_error(handle,
                "Autonomous FEM orbit mesh/frame lengths do not match");
            return FULLMAG_FEM_ERR_INVALID;
        }
        ctx.interrupt.step_interrupted = false;
        if (poll_interrupt(ctx)) {
            summary->branch_status = FULLMAG_FEM_AUTONOMOUS_ORBIT_BRANCH_CANCELLED;
            summary->last_solver_status = FULLMAG_FEM_AUTONOMOUS_ORBIT_SOLVER_CANCELLED;
            fullmag_fem_set_handle_error(handle, "Autonomous FEM orbit interrupted");
            return FULLMAG_FEM_ERR_INTERRUPTED;
        }

        nonlinear::abi::Execution<Device> execution(ctx);
        auto &field = execution.field;
        std::string field_error;
        if (!field.prepare_autonomous(field_error)) {
            fullmag_fem_set_handle_error(handle, field_error);
            return FULLMAG_FEM_ERR_UNAVAILABLE;
        }
        if (!current_matches_reference(
                request->first_current_density_a_per_m2,
                field.autonomous_reference_current_a_per_m2())) {
            fullmag_fem_set_handle_error(handle,
                "Autonomous FEM first requested current does not match the backend CPP/SOT J0");
            return FULLMAG_FEM_ERR_INVALID;
        }
        const auto &orbit_nodes = field.orbit_nodes();
        if (orbit_nodes.empty() ||
            orbit_nodes.size() > size_limit / 3u ||
            request->output_phase_count >
                size_limit / (3u * orbit_nodes.size())) {
            fullmag_fem_set_handle_error(handle,
                "Autonomous FEM orbit active-node or output dimensions overflow");
            return FULLMAG_FEM_ERR_INVALID;
        }
        for (std::size_t node = 0; node < node_count; ++node) {
            if (!std::isfinite(request->reference_m_xyz[3u * node]) ||
                !std::isfinite(request->reference_m_xyz[3u * node + 1u]) ||
                !std::isfinite(request->reference_m_xyz[3u * node + 2u])) {
                fullmag_fem_set_handle_error(handle,
                    "Autonomous FEM reference magnetization contains a non-finite value");
                return FULLMAG_FEM_ERR_INVALID;
            }
        }

        const auto active_stride = 3u * orbit_nodes.size();
        std::vector<double> reference_active(active_stride);
        std::vector<double> first_seed_active(
            static_cast<std::size_t>(request->seed_phase_count) * active_stride);
        std::vector<double> second_seed_active;
        for (std::size_t spin = 0; spin < orbit_nodes.size(); ++spin) {
            const auto node = orbit_nodes[spin];
            std::copy_n(request->reference_m_xyz + 3u * node, 3u,
                        reference_active.data() + 3u * spin);
        }
        for (std::size_t phase = 0; phase < request->seed_phase_count; ++phase) {
            for (std::size_t spin = 0; spin < orbit_nodes.size(); ++spin) {
                const auto node = orbit_nodes[spin];
                std::copy_n(request->first_seed_m_xyz + phase * full_stride + 3u * node,
                            3u,
                            first_seed_active.data() + phase * active_stride + 3u * spin);
            }
        }
        if (request->max_branch_steps != 0u) {
            second_seed_active.resize(
                static_cast<std::size_t>(request->seed_phase_count) * active_stride);
            for (std::size_t phase = 0; phase < request->seed_phase_count; ++phase) {
                for (std::size_t spin = 0; spin < orbit_nodes.size(); ++spin) {
                    const auto node = orbit_nodes[spin];
                    std::copy_n(
                        request->second_seed_m_xyz + phase * full_stride + 3u * node,
                        3u,
                        second_seed_active.data() + phase * active_stride + 3u * spin);
                }
            }
        }

        AutonomousOrbitProblem problem{};
        problem.spin_count = orbit_nodes.size();
        problem.seed_phase_count = request->seed_phase_count;
        problem.harmonics = request->harmonics;
        problem.phase_samples = request->phase_samples;
        problem.validation_samples = request->validation_samples;
        problem.output_phase_count = request->output_phase_count;
        problem.max_iterations = request->max_iterations;
        problem.reference_m_aos = reference_active.data();
        problem.spin_action_j_s = field.spin_weights_j_s().data();
        problem.alpha_by_spin = field.alpha_by_spin().data();
        problem.gamma0_m_per_a_s = ctx.material_fields.material.gyromagnetic_ratio;
        problem.newton_rtol = request->newton_rtol;
        problem.llg_residual_rtol = request->llgs_residual_rtol;
        problem.power_balance_rtol = request->power_balance_rtol;
        std::copy_n(request->physics_fingerprint_sha256,
                    problem.physics_fingerprint.size(),
                    problem.physics_fingerprint.begin());
        std::optional<OrbitFieldWorkspace> field_workspace;
        std::optional<TorqueWorkspace> torque_workspace;
        if constexpr (!Device) {
            field_workspace.emplace(OrbitFieldWorkspace{field, {}, {}, {}});
            torque_workspace.emplace(TorqueWorkspace{field, {}});
            problem.field = {&*field_workspace, evaluate_orbit_fields};
            problem.torque = {&*torque_workspace, evaluate_autonomous_torque};
        }
        // Fresh static FEM fields and DC torque have no inter-phase memory.
        problem.field_and_torque_are_phase_local = true;
        problem.interrupt_user_context = &ctx;
        problem.should_interrupt = interrupted;

        AcceptedPointWorkspace accepted_workspace{
            *request, on_accepted_point, callback_user_data, orbit_nodes, ctx, false, {}, {}};
        AutonomousOrbitBranchCallbacks callbacks{};
        callbacks.user_context = &accepted_workspace;
        callbacks.cancel_requested = cancel_branch;
        callbacks.on_certified_point = stream_accepted_point;

        execution.prepared();
        if (request->max_branch_steps == 0u) {
            AutonomousOrbitResult orbit{};
            std::array<char, 1024> error{};
            const auto status = [&] {
#if FULLMAG_FEM_NONLINEAR_CUDA
                if constexpr (Device) {
                    return nonlinear::gpu::solve_autonomous_orbit_at_current(
                        problem, first_seed_active.data(), request->first_current_density_a_per_m2,
                        request->first_frequency_seed_rad_s, field, &orbit, error.data(), error.size());
                } else
#endif
                {
                    return fd::solve_autonomous_orbit_at_current(
                        problem, first_seed_active.data(), request->first_current_density_a_per_m2,
                        request->first_frequency_seed_rad_s, &orbit, error.data(), error.size());
                }
            }();
            if (ctx.interrupt.step_interrupted || poll_interrupt(ctx) ||
                status == AutonomousOrbitStatus::cancelled) {
                summary->branch_status = FULLMAG_FEM_AUTONOMOUS_ORBIT_BRANCH_CANCELLED;
                summary->last_solver_status = FULLMAG_FEM_AUTONOMOUS_ORBIT_SOLVER_CANCELLED;
                fullmag_fem_set_handle_error(handle, "Autonomous FEM orbit interrupted");
                return FULLMAG_FEM_ERR_INTERRUPTED;
            }
            if (status != AutonomousOrbitStatus::success) {
                summary->branch_status = status == AutonomousOrbitStatus::invalid_input
                    ? FULLMAG_FEM_AUTONOMOUS_ORBIT_BRANCH_INVALID_INPUT
                    : FULLMAG_FEM_AUTONOMOUS_ORBIT_BRANCH_INCOMPLETE;
                summary->last_solver_status = static_cast<uint32_t>(status);
                fullmag_fem_set_handle_error(handle,
                    error[0] == '\0' ? "Autonomous FEM orbit solve failed" : error.data());
                return status == AutonomousOrbitStatus::invalid_input
                    ? FULLMAG_FEM_ERR_INVALID : FULLMAG_FEM_ERR_INTERNAL;
            }
            if (!orbit.certified || !orbit.fundamental_period_verified) {
                summary->branch_status = FULLMAG_FEM_AUTONOMOUS_ORBIT_BRANCH_INCOMPLETE;
                summary->last_solver_status =
                    FULLMAG_FEM_AUTONOMOUS_ORBIT_SOLVER_RESIDUAL_REJECTED;
                fullmag_fem_set_handle_error(handle,
                    "Autonomous FEM orbit did not pass its independent certificates");
                return FULLMAG_FEM_ERR_INTERNAL;
            }
            accepted_workspace.single_point = true;
            AutonomousOrbitBranchPoint point{};
            point.point_index = 0u;
            point.kind = AutonomousOrbitPointKind::first_fixed_current_anchor;
            point.attempt_count = 1u;
            const auto callback_status = stream_accepted_point(
                &accepted_workspace, point, orbit, error.data(), error.size());
            if (callback_status != AutonomousOrbitBranchDecision::continue_branch) {
                summary->branch_status =
                    FULLMAG_FEM_AUTONOMOUS_ORBIT_BRANCH_CALLBACK_FAILED;
                summary->last_solver_status =
                    FULLMAG_FEM_AUTONOMOUS_ORBIT_SOLVER_CALLBACK_FAILED;
                fullmag_fem_set_handle_error(handle,
                    error[0] == '\0' ? "Autonomous FEM callback failed" : error.data());
                return FULLMAG_FEM_ERR_INTERNAL;
            }
            summary->branch_status = FULLMAG_FEM_AUTONOMOUS_ORBIT_BRANCH_COMPLETED;
            summary->last_solver_status = FULLMAG_FEM_AUTONOMOUS_ORBIT_SOLVER_SUCCESS;
            summary->accepted_point_count = 1u;
            summary->has_certified_point = 1u;
            summary->last_angular_frequency_rad_s = orbit.angular_frequency_rad_s;
            summary->last_current_density_a_per_m2 =
                orbit.current_density_a_per_m2;
            summary->last_accepted_arc_step = 0.0;
            summary->next_arc_step = 0.0;
            summary->cumulative_arclength = 0.0;
            execution.finish(receipt, poisson);
            return FULLMAG_FEM_OK;
        }

        AutonomousOrbitBranchPolicy policy{};
        policy.initial_arc_step = request->initial_arc_step;
        policy.min_arc_step = request->min_arc_step;
        policy.max_arc_step = request->max_arc_step;
        policy.max_steps = request->max_branch_steps;
        const auto branch = [&] {
#if FULLMAG_FEM_NONLINEAR_CUDA
            if constexpr (Device) {
                return nonlinear::gpu::continue_autonomous_current_branch(
                    problem, first_seed_active.data(), request->first_current_density_a_per_m2,
                    request->first_frequency_seed_rad_s, second_seed_active.data(),
                    request->second_current_density_a_per_m2, request->second_frequency_seed_rad_s,
                    policy, callbacks, field);
            } else
#endif
            {
                return fd::continue_autonomous_current_branch(
                    problem, first_seed_active.data(), request->first_current_density_a_per_m2,
                    request->first_frequency_seed_rad_s, second_seed_active.data(),
                    request->second_current_density_a_per_m2, request->second_frequency_seed_rad_s,
                    policy, callbacks);
            }
        }();
        *summary = summarize(branch);
        if (ctx.interrupt.step_interrupted || poll_interrupt(ctx) ||
            branch.status == AutonomousOrbitBranchStatus::cancelled) {
            summary->branch_status = FULLMAG_FEM_AUTONOMOUS_ORBIT_BRANCH_CANCELLED;
            summary->last_solver_status = FULLMAG_FEM_AUTONOMOUS_ORBIT_SOLVER_CANCELLED;
            fullmag_fem_set_handle_error(handle, "Autonomous FEM orbit interrupted");
            return FULLMAG_FEM_ERR_INTERRUPTED;
        }
        if (branch.status == AutonomousOrbitBranchStatus::completed) {
            execution.finish(receipt, poisson);
            return FULLMAG_FEM_OK;
        }
        const char *message = branch.message[0] == '\0'
            ? "Autonomous FEM branch did not complete successfully"
            : branch.message.data();
        fullmag_fem_set_handle_error(handle, message);
        if (branch.status == AutonomousOrbitBranchStatus::invalid_input) {
            return FULLMAG_FEM_ERR_INVALID;
        }
        return FULLMAG_FEM_ERR_INTERNAL;
    } catch (const std::exception &exception) {
        fullmag_fem_set_handle_error(handle, exception.what());
        return FULLMAG_FEM_ERR_INTERNAL;
    } catch (...) {
        fullmag_fem_set_handle_error(handle, "Unknown native FEM autonomous-orbit failure");
        return FULLMAG_FEM_ERR_INTERNAL;
    }
#else
    (void)receipt;
    (void)poisson;
    fullmag_fem_set_handle_error(handle,
        "Autonomous FEM orbit requires native MFEM and real PETSc/SLEPc");
    return FULLMAG_FEM_ERR_UNAVAILABLE;
#endif
}

int fullmag_fem_backend_trace_autonomous_orbit_v1(
    fullmag_fem_backend *handle,
    const fullmag_fem_autonomous_orbit_request_v1 *request,
    fullmag_fem_autonomous_orbit_accepted_point_fn_v1 on_accepted_point,
    void *callback_user_data,
    fullmag_fem_autonomous_orbit_summary_v1 *summary) {
    return trace_autonomous_orbit_impl<false>(
        handle, request, on_accepted_point, callback_user_data, summary, nullptr);
}

int fullmag_fem_backend_trace_autonomous_orbit_gpu_v1(
    fullmag_fem_backend *handle,
    const fullmag_fem_autonomous_orbit_request_v1 *request,
    fullmag_fem_autonomous_orbit_accepted_point_fn_v1 on_accepted_point,
    void *callback_user_data,
    fullmag_fem_autonomous_orbit_summary_v1 *summary,
    fullmag_fem_nonlinear_gpu_receipt_v1 *receipt) {
    fullmag_fem_nonlinear_gpu_poisson_v1 poisson{};
    return fullmag_fem_backend_trace_autonomous_orbit_gpu_v2(
        handle, request, on_accepted_point, callback_user_data, summary, receipt, &poisson);
}

int fullmag_fem_backend_trace_autonomous_orbit_gpu_v2(
    fullmag_fem_backend *handle,
    const fullmag_fem_autonomous_orbit_request_v1 *request,
    fullmag_fem_autonomous_orbit_accepted_point_fn_v1 on_accepted_point,
    void *callback_user_data,
    fullmag_fem_autonomous_orbit_summary_v1 *summary,
    fullmag_fem_nonlinear_gpu_receipt_v1 *receipt,
    fullmag_fem_nonlinear_gpu_poisson_v1 *poisson) {
    return fullmag::fem::nonlinear::abi::invoke_gpu(handle, receipt, poisson, [&](auto device) {
        return trace_autonomous_orbit_impl<decltype(device)::value>(
            handle, request, on_accepted_point, callback_user_data, summary, receipt, poisson);
    });
}
