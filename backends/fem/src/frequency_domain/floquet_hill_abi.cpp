#include "fullmag_fem_floquet_hill.h"

#include "backend_handle.hpp"
#include "orbit_phase_grid.hpp"
#include "nonlinear_execution.hpp"

#include <algorithm>
#include <array>
#include <cmath>
#include <cstdio>
#include <exception>
#include <limits>
#include <string>
#include <vector>

void fullmag_fem_set_global_error(const std::string &message);
void fullmag_fem_set_handle_error(fullmag_fem_backend *handle, const std::string &message);

#if FULLMAG_HAS_MFEM_STACK && FULLMAG_FEM_WITH_SLEPC
#include "gpu/frequency_domain/nonlinear/floquet_hill.hpp"
#include "cpu/frequency_domain/nonlinear/floquet_hill.hpp"
#include "cpu/mfem/interactions/effective_field.hpp"
#include "cpu/mfem/runtime/interrupt.hpp"

#include <cstdint>
#endif

namespace {

void set_error(fullmag_fem_backend *handle, const std::string &message)
{
    if (handle == nullptr) {
        fullmag_fem_set_global_error(message);
    } else {
        fullmag_fem_set_handle_error(handle, message);
    }
}

#if FULLMAG_HAS_MFEM_STACK && FULLMAG_FEM_WITH_SLEPC

struct FloquetFieldWorkspace {
    fullmag::fem::nonlinear::FemOrbitField &field;
    std::vector<double> input;
    std::vector<double> output;
    std::vector<double> dc_phases;
    std::string error;
};

bool evaluate_volume_fields(
    void *user_context,
    double signed_current,
    std::size_t phase_count,
    std::size_t spin_count,
    const double *magnetization_aos,
    double *effective_field_aos,
    double *torque_s_inv_aos,
    char *error_message,
    std::size_t error_capacity) noexcept
{
    auto &workspace = *static_cast<FloquetFieldWorkspace *>(user_context);
    if (magnetization_aos == nullptr || effective_field_aos == nullptr ||
        spin_count != workspace.field.orbit_nodes().size()) {
        if (error_message != nullptr && error_capacity != 0u) {
            std::snprintf(error_message, error_capacity,
                "Floquet-Hill FEM field buffer does not match the prepared active-node layout");
        }
        return false;
    }
    const std::size_t stride = 3u * spin_count;
    try {
        if (torque_s_inv_aos != nullptr) {
            // The 2C source is static: time does not enter the torque law.
            // Every probe stays at the same accepted current, even past a fold.
            workspace.dc_phases.assign(phase_count, 0.0);
            if (!workspace.field.evaluate_current_torque_batch(
                    phase_count, spin_count, workspace.dc_phases.data(), magnetization_aos,
                    signed_current, torque_s_inv_aos, workspace.error)) {
                if (error_message != nullptr && error_capacity != 0u) {
                    std::snprintf(error_message, error_capacity, "%s", workspace.error.c_str());
                }
                return false;
            }
        }
        workspace.input.resize(stride);
        for (std::size_t phase = 0u; phase < phase_count; ++phase) {
            std::copy_n(magnetization_aos + phase * stride, stride,
                        workspace.input.data());
            if (!workspace.field.evaluate(
                    workspace.input, workspace.output, workspace.error)) {
                if (error_message != nullptr && error_capacity != 0u) {
                    std::snprintf(error_message, error_capacity, "%s",
                        workspace.error.c_str());
                }
                return false;
            }
            if (workspace.output.size() != stride) {
                if (error_message != nullptr && error_capacity != 0u) {
                    std::snprintf(error_message, error_capacity,
                        "Floquet-Hill FEM field has the wrong length");
                }
                return false;
            }
            std::copy_n(workspace.output.data(), stride,
                        effective_field_aos + phase * stride);
        }
        return true;
    } catch (const std::exception &exception) {
        if (error_message != nullptr && error_capacity != 0u) {
            std::snprintf(error_message, error_capacity, "%s", exception.what());
        }
        return false;
    } catch (...) {
        if (error_message != nullptr && error_capacity != 0u) {
            std::snprintf(error_message, error_capacity,
                "Floquet-Hill FEM field callback failed with an unknown exception");
        }
        return false;
    }
}

bool evaluate_fem_fields(
    void *user_context, double modulation_q_rad_per_m,
    std::size_t phase_count, std::size_t spin_count,
    const double *, const double *magnetization_aos, double *effective_field_aos,
    char *error_message, std::size_t error_capacity) noexcept
{
    if (modulation_q_rad_per_m != 0.0) {
        if (error_message != nullptr && error_capacity != 0u) {
            std::snprintf(error_message, error_capacity,
                "full-volume FEM Floquet-Hill reference supports Q=0 only");
        }
        return false;
    }
    return evaluate_volume_fields(user_context, 0.0, phase_count, spin_count,
        magnetization_aos, effective_field_aos, nullptr, error_message, error_capacity);
}

struct PeriodicCellBlochWorkspace {
    fullmag::fem::nonlinear::FemOrbitField &field;
};

bool evaluate_periodic_cell_bloch_fields(
    void *user_context,
    const double q_xyz_rad_per_m[3],
    std::size_t phase_count,
    std::size_t spin_count,
    const double *phase_rad,
    const double *base_magnetization_aos,
    const std::complex<double> *delta_magnetization_aos,
    std::complex<double> *delta_effective_field_aos,
    char *error_message,
    std::size_t error_capacity) noexcept
{
    auto &workspace = *static_cast<PeriodicCellBlochWorkspace *>(user_context);
    if (spin_count != workspace.field.orbit_nodes().size()) {
        if (error_message != nullptr && error_capacity != 0u) {
            std::snprintf(error_message, error_capacity,
                "Periodic-cell Floquet Bloch batch does not match the reduced orbit classes");
        }
        return false;
    }
    try {
        std::string error;
        if (!workspace.field.evaluate_periodic_cell_bloch(
                q_xyz_rad_per_m, phase_count, phase_rad, base_magnetization_aos,
                delta_magnetization_aos, delta_effective_field_aos, error)) {
            if (error_message != nullptr && error_capacity != 0u) {
                std::snprintf(error_message, error_capacity, "%s",
                    error.empty() ? "Periodic-cell Bloch FEM field evaluation failed" : error.c_str());
            }
            return false;
        }
        return true;
    } catch (const std::exception &exception) {
        if (error_message != nullptr && error_capacity != 0u) {
            std::snprintf(error_message, error_capacity, "%s", exception.what());
        }
        return false;
    } catch (...) {
        if (error_message != nullptr && error_capacity != 0u) {
            std::snprintf(error_message, error_capacity,
                "Periodic-cell Bloch FEM field callback failed with an unknown exception");
        }
        return false;
    }
}

bool poll_floquet_interrupt(void *user_context) noexcept
{
    auto *context = static_cast<fullmag::fem::Context *>(user_context);
    if (context == nullptr) {
        return true;
    }
    try {
        return fullmag::fem::poll_interrupt(*context);
    } catch (...) {
        return true;
    }
}

class ScopedInterrupt final {
public:
    ScopedInterrupt(fullmag::fem::Context &context,
                    fullmag_fem_interrupt_poll_fn poll,
                    void *user_data)
        : context_(context), previous_(context.interrupt)
    {
        context_.interrupt.poll = poll;
        context_.interrupt.user_data = user_data;
        context_.interrupt.step_interrupted = false;
    }

    ~ScopedInterrupt()
    {
        const bool interrupted = context_.interrupt.step_interrupted;
        context_.interrupt = previous_;
        context_.interrupt.step_interrupted =
            context_.interrupt.step_interrupted || interrupted;
    }

    ScopedInterrupt(const ScopedInterrupt &) = delete;
    ScopedInterrupt &operator=(const ScopedInterrupt &) = delete;

private:
    fullmag::fem::Context &context_;
    fullmag::fem::InterruptRuntimeState previous_;
};

std::uint32_t certificate_flags(const fullmag::fem::nonlinear::FloquetHillResult &result) noexcept
{
    std::uint32_t flags = 0u;
    if (result.orbit_residual_valid) {
        flags |= FULLMAG_FEM_FLOQUET_HILL_CERT_ORBIT_RESIDUAL_VALID;
    }
    if (result.hill_residual_valid) {
        flags |= FULLMAG_FEM_FLOQUET_HILL_CERT_HILL_RESIDUAL_VALID;
    }
    if (result.replica_convergence_valid) {
        flags |= FULLMAG_FEM_FLOQUET_HILL_CERT_REPLICA_CONVERGENCE_VALID;
    }
    if (result.replica_shift_valid) {
        flags |= FULLMAG_FEM_FLOQUET_HILL_CERT_REPLICA_SHIFT_VALID;
    }
    if (result.goldstone_checked) {
        flags |= FULLMAG_FEM_FLOQUET_HILL_CERT_GOLDSTONE_CHECKED;
    }
    if (result.goldstone_valid) {
        flags |= FULLMAG_FEM_FLOQUET_HILL_CERT_GOLDSTONE_VALID;
    }
    return flags;
}

#endif

} // namespace

template <bool Device>
static int solve_floquet_hill_impl(
    fullmag_fem_backend *handle,
    const fullmag_fem_floquet_hill_request_v1 *request,
    const double periodic_q_xyz_rad_per_m[3],
    bool periodic_cell_bloch,
    const double *dc_current,
    double *out_mu_s_inv_ri,
    uint64_t out_mu_len,
    double *out_multiplier_ri,
    uint64_t out_multiplier_len,
    fullmag_fem_floquet_hill_certificate_v1 *certificate,
    fullmag_fem_nonlinear_gpu_receipt_v1 *receipt,
    fullmag_fem_nonlinear_gpu_poisson_v1 *poisson = nullptr)
{
    if (fullmag::fem::reject_unqualified_mapped_operation(handle, __func__)) {
        return FULLMAG_FEM_ERR_UNAVAILABLE;
    }
    if (handle == nullptr) {
        set_error(nullptr, "FEM Floquet-Hill requires an exclusively owned backend handle");
        return FULLMAG_FEM_ERR_INVALID;
    }
    handle->last_error.clear();
    const bool dc = dc_current != nullptr;
    if (request == nullptr || out_mu_s_inv_ri == nullptr ||
        out_multiplier_ri == nullptr || certificate == nullptr ||
        request->abi_version != FULLMAG_FEM_FLOQUET_HILL_ABI_V1 ||
        request->struct_size != sizeof(*request) || request->reserved != 0u ||
        request->orbit_m_xyz == nullptr ||
        request->node_count == 0u || request->active_node_count == 0u ||
        !fullmag::fem::valid_floquet_phase_grid(
            request->phase_count, request->hill_harmonics, request->num_exponents) ||
        (dc ? (request->orbit_kind != FULLMAG_FEM_FLOQUET_HILL_ORBIT_AUTO_OSCILLATOR_2C ||
               !std::isfinite(*dc_current) || *dc_current == 0.0 || periodic_cell_bloch)
            : (request->orbit_kind != FULLMAG_FEM_FLOQUET_HILL_ORBIT_CONSERVATIVE_2A &&
               request->orbit_kind != FULLMAG_FEM_FLOQUET_HILL_ORBIT_DRIVEN_2B))) {
        set_error(handle, "Invalid FEM Floquet-Hill ABI request");
        return FULLMAG_FEM_ERR_INVALID;
    }
    if (periodic_cell_bloch &&
        (periodic_q_xyz_rad_per_m == nullptr ||
         request->orbit_kind != FULLMAG_FEM_FLOQUET_HILL_ORBIT_DRIVEN_2B)) {
        set_error(handle,
            "Periodic-cell Bloch Floquet-Hill requires a signed Q vector and a driven 2B source");
        return FULLMAG_FEM_ERR_INVALID;
    }
    constexpr std::uint64_t size_limit = std::numeric_limits<std::size_t>::max();
    if (request->phase_count > size_limit || request->node_count > size_limit / 3u ||
        request->active_node_count > size_limit / 3u ||
        request->num_exponents > size_limit / 2u) {
        set_error(handle, "FEM Floquet-Hill ABI dimensions exceed addressable storage");
        return FULLMAG_FEM_ERR_INVALID;
    }
    const std::uint64_t dense_stride = 3u * request->node_count;
    if (request->phase_count > size_limit / dense_stride ||
        request->orbit_len != request->phase_count * dense_stride ||
        out_mu_len != 2u * request->num_exponents ||
        out_multiplier_len != 2u * request->num_exponents) {
        set_error(handle, "FEM Floquet-Hill ABI orbit or output lengths are inconsistent");
        return FULLMAG_FEM_ERR_INVALID;
    }

#if FULLMAG_HAS_MFEM_STACK && FULLMAG_FEM_WITH_SLEPC
    using namespace fullmag::fem;
    using namespace fullmag::fem::nonlinear;
    try {
        auto &context = handle->context;
        const std::size_t node_count = static_cast<std::size_t>(context.mesh.n_nodes);
        if (node_count == 0u || request->node_count != node_count ||
            context.state.m_xyz.size() != 3u * node_count) {
            set_error(handle, "FEM Floquet-Hill node count does not match the prepared backend mesh");
            return FULLMAG_FEM_ERR_INVALID;
        }
        context.interrupt.step_interrupted = false;
        ScopedInterrupt interrupt_scope(
            context, request->interrupt_poll, request->interrupt_user_data);
        if (poll_interrupt(context)) {
            set_error(handle, "FEM Floquet-Hill solve interrupted before field preparation");
            return FULLMAG_FEM_ERR_INTERRUPTED;
        }

        abi::Execution<Device> execution(context);
        auto &field = execution.field;
        std::string field_error;
        const bool conservative = request->orbit_kind ==
            FULLMAG_FEM_FLOQUET_HILL_ORBIT_CONSERVATIVE_2A;
        const bool prepared = dc ? field.prepare_autonomous(field_error)
            : conservative ? field.prepare(field_error) : field.prepare_driven(field_error);
        if (!prepared) {
            set_error(handle, field_error.empty()
                ? "FEM Floquet-Hill field provider is unavailable"
                : field_error);
            return FULLMAG_FEM_ERR_UNAVAILABLE;
        }
        if (dc && std::signbit(*dc_current) !=
                std::signbit(field.autonomous_reference_current_a_per_m2())) {
            set_error(handle, "2C Floquet current must have the sign of the fixed-current anchors");
            return FULLMAG_FEM_ERR_INVALID;
        }
        const auto &active_nodes = field.magnetic_nodes();
        const auto &orbit_nodes = field.orbit_nodes();
        const auto &spin_index_by_node = field.orbit_spin_index_by_node();
        if (active_nodes.size() != request->active_node_count) {
            set_error(handle, "FEM Floquet-Hill active-node count does not match the prepared magnetic mask");
            return FULLMAG_FEM_ERR_INVALID;
        }
        if (periodic_cell_bloch) {
            if (!field.has_periodic_cell()) {
                set_error(handle, "Periodic-cell Bloch Floquet-Hill requires the source's periodic P1 mesh");
                return FULLMAG_FEM_ERR_UNAVAILABLE;
            }
            if (!field.prepare_periodic_cell_bloch(periodic_q_xyz_rad_per_m, field_error)) {
                set_error(handle, field_error.empty()
                    ? "Periodic-cell Bloch FEM field provider is unavailable"
                    : field_error);
                return context.interrupt.step_interrupted
                    ? FULLMAG_FEM_ERR_INTERRUPTED : FULLMAG_FEM_ERR_UNAVAILABLE;
            }
        } else if (!conservative && field.has_periodic_cell()) {
            set_error(handle,
                "Periodic driven 2B sources require the periodic-cell Bloch Floquet-Hill ABI");
            return FULLMAG_FEM_ERR_UNAVAILABLE;
        }
        for (std::uint64_t index = 0u; index < request->orbit_len; ++index) {
            if (!std::isfinite(request->orbit_m_xyz[index])) {
                set_error(handle, "FEM Floquet-Hill saved orbit contains a non-finite value");
                return FULLMAG_FEM_ERR_INVALID;
            }
        }
        const std::size_t active_stride = 3u * orbit_nodes.size();
        std::size_t active_value_count = 0u;
        if (orbit_nodes.empty() || request->phase_count > size_limit / active_stride) {
            set_error(handle, "FEM Floquet-Hill reduced orbit dimensions overflow or are empty");
            return FULLMAG_FEM_ERR_INVALID;
        }
        active_value_count = static_cast<std::size_t>(request->phase_count * active_stride);
        std::vector<double> orbit(active_value_count);
        for (std::size_t phase = 0u; phase < request->phase_count; ++phase) {
            const double *dense_phase = request->orbit_m_xyz +
                phase * static_cast<std::size_t>(dense_stride);
            if (periodic_cell_bloch) {
                for (std::size_t active = 0u; active < active_nodes.size(); ++active) {
                    const std::size_t node = active_nodes[active];
                    if (node >= spin_index_by_node.size() ||
                        spin_index_by_node[node] >= orbit_nodes.size()) {
                        set_error(handle,
                            "FEM Floquet-Hill source node has no periodic orbit class");
                        return FULLMAG_FEM_ERR_INTERNAL;
                    }
                    const std::size_t spin = spin_index_by_node[node];
                    const std::size_t representative = orbit_nodes[spin];
                    for (std::size_t component = 0u; component < 3u; ++component) {
                        const double value = dense_phase[3u * node + component];
                        const double representative_value =
                            dense_phase[3u * representative + component];
                        const double scale = std::max({1.0, std::abs(value),
                                                       std::abs(representative_value)});
                        if (std::abs(value - representative_value) > 1.0e-8 * scale) {
                            set_error(handle,
                                "Driven 2B source orbit does not satisfy the period-pair Gamma seam");
                            return FULLMAG_FEM_ERR_INVALID;
                        }
                    }
                }
            }
            for (std::size_t spin = 0u; spin < orbit_nodes.size(); ++spin) {
                std::copy_n(dense_phase + 3u * orbit_nodes[spin], 3u,
                    orbit.data() + phase * active_stride + 3u * spin);
            }
        }
        std::vector<double> phase_rad(static_cast<std::size_t>(request->phase_count));
        for (std::size_t phase = 0u; phase < phase_rad.size(); ++phase) {
            phase_rad[phase] = 6.283185307179586476925286766559 *
                static_cast<double>(phase) / static_cast<double>(phase_rad.size());
        }
        std::vector<double> alpha(orbit_nodes.size(), 0.0);
        if (!conservative) {
            if (field.alpha_by_spin().size() != orbit_nodes.size()) {
                set_error(handle, "FEM Floquet-Hill damping does not match the active-node layout");
                return FULLMAG_FEM_ERR_INTERNAL;
            }
            alpha = field.alpha_by_spin();
        }

        FloquetHillProblem problem{};
        problem.spin_count = orbit_nodes.size();
        problem.phase_count = phase_rad.size();
        problem.hill_harmonics = request->hill_harmonics;
        problem.num_exponents = request->num_exponents;
        problem.phase_rad = phase_rad.data();
        problem.orbit_m_aos = orbit.data();
        problem.alpha_by_spin = alpha.data();
        problem.gamma0_m_per_a_s = context.material_fields.material.gyromagnetic_ratio;
        problem.angular_frequency_rad_s = request->angular_frequency_rad_s;
        problem.orbit_kind = dc ? FloquetHillOrbitKind::auto_oscillator_2c
            : conservative ? FloquetHillOrbitKind::conservative_2a : FloquetHillOrbitKind::driven_2b;
        std::copy_n(request->drive_cos_a_per_m_xyz, 3u,
                    problem.drive_cos_a_per_m_xyz.begin());
        std::copy_n(request->drive_sin_a_per_m_xyz, 3u,
                    problem.drive_sin_a_per_m_xyz.begin());
        problem.orbit_residual_rtol = request->orbit_residual_rtol;
        problem.hill_residual_rtol = request->hill_residual_rtol;
        problem.replica_convergence_rtol = request->replica_convergence_rtol;
        problem.replica_shift_rtol = request->replica_shift_rtol;
        problem.max_outer_harmonic_fraction = request->max_outer_harmonic_fraction;
        problem.goldstone_multiplier_tol = request->goldstone_multiplier_tol;
        problem.interrupt_user_context = &context;
        problem.should_interrupt = poll_floquet_interrupt;
        if (dc) {
            problem.current_density_a_per_m2 = *dc_current;
        } else {
            problem.affine_2a_field = conservative &&
                has_only_lumped_exchange_and_static_bias(context);
        }
        problem.fixed_q_bloch = periodic_cell_bloch;
        problem.periodic_cell_bloch = periodic_cell_bloch;
        if (periodic_cell_bloch) {
            std::copy_n(periodic_q_xyz_rad_per_m, 3u,
                problem.periodic_cell_modulation_q_xyz_rad_per_m.begin());
        }
        execution.prepared();

        FloquetHillResult result{};
        std::array<char, 1024> error{};
        const auto status = [&] {
            if constexpr (Device) {
                return gpu::solve_floquet_hill(problem, field, &result, error.data(), error.size());
            } else {
                FloquetFieldWorkspace workspace{field, {}, {}, {}, {}};
                PeriodicCellBlochWorkspace bloch_workspace{field};
                if (dc) {
                    problem.field = {&workspace, nullptr, evaluate_volume_fields};
                } else {
                    problem.field = {&workspace, evaluate_fem_fields};
                }
                if (periodic_cell_bloch) {
                    problem.periodic_cell_bloch_field = {
                        &bloch_workspace, evaluate_periodic_cell_bloch_fields};
                }
                return solve_floquet_hill(problem, &result, error.data(), error.size());
            }
        }();
        if (context.interrupt.step_interrupted || poll_interrupt(context)) {
            set_error(handle, "FEM Floquet-Hill solve interrupted");
            return FULLMAG_FEM_ERR_INTERRUPTED;
        }
        if (status != FloquetHillStatus::success) {
            set_error(handle, error[0] == '\0'
                ? "FEM Floquet-Hill solve failed"
                : error.data());
            switch (status) {
            case FloquetHillStatus::invalid_input:
                return FULLMAG_FEM_ERR_INVALID;
            case FloquetHillStatus::cancelled:
                return FULLMAG_FEM_ERR_INTERRUPTED;
            case FloquetHillStatus::callback_failed:
            case FloquetHillStatus::residual_rejected:
            case FloquetHillStatus::convergence_rejected:
            case FloquetHillStatus::eigenproblem_failed:
            case FloquetHillStatus::success:
                return FULLMAG_FEM_ERR_INTERNAL;
            }
        }
        if (!result.certified || result.exponents_s_inv.size() != request->num_exponents ||
            result.multipliers.size() != request->num_exponents ||
            result.operator_phase_count > std::numeric_limits<std::uint32_t>::max() ||
            result.hill_harmonics > std::numeric_limits<std::uint32_t>::max() ||
            result.refinement_hill_harmonics > std::numeric_limits<std::uint32_t>::max()) {
            set_error(handle, "FEM Floquet-Hill returned inconsistent certified spectrum dimensions");
            return FULLMAG_FEM_ERR_INTERNAL;
        }
        std::vector<double> mu_ri(static_cast<std::size_t>(out_mu_len));
        std::vector<double> multiplier_ri(static_cast<std::size_t>(out_multiplier_len));
        for (std::size_t index = 0u; index < result.exponents_s_inv.size(); ++index) {
            mu_ri[2u * index] = result.exponents_s_inv[index].real();
            mu_ri[2u * index + 1u] = result.exponents_s_inv[index].imag();
            multiplier_ri[2u * index] = result.multipliers[index].real();
            multiplier_ri[2u * index + 1u] = result.multipliers[index].imag();
        }
        fullmag_fem_floquet_hill_certificate_v1 output_certificate{};
        output_certificate.abi_version = FULLMAG_FEM_FLOQUET_HILL_ABI_V1;
        output_certificate.struct_size = sizeof(output_certificate);
        output_certificate.flags = certificate_flags(result) |
            (dc ? FULLMAG_FEM_FLOQUET_HILL_CERT_DC_TORQUE : 0u) |
            (periodic_cell_bloch
                ? FULLMAG_FEM_FLOQUET_HILL_CERT_PERIODIC_CELL_BLOCH
                : 0u) |
            (field.uses_periodic_bloch_demag()
                ? FULLMAG_FEM_FLOQUET_HILL_CERT_PERIODIC_BLOCH_DEMAG
                : 0u);
        output_certificate.exponent_count = static_cast<std::uint32_t>(result.exponent_count);
        output_certificate.operator_phase_count =
            static_cast<std::uint32_t>(result.operator_phase_count);
        output_certificate.hill_harmonics =
            static_cast<std::uint32_t>(result.hill_harmonics);
        output_certificate.refinement_hill_harmonics =
            static_cast<std::uint32_t>(result.refinement_hill_harmonics);
        output_certificate.active_node_count =
            static_cast<std::uint64_t>(field.magnetic_nodes().size());
        output_certificate.complex_matrix_dimension = result.complex_matrix_dimension;
        output_certificate.field_sample_count = result.field_sample_count;
        output_certificate.maximum_unit_norm_error = result.maximum_unit_norm_error;
        output_certificate.relative_gilbert_residual = result.relative_gilbert_residual;
        output_certificate.maximum_hill_relative_residual =
            result.maximum_hill_relative_residual;
        output_certificate.spectrum_refinement_relative_error =
            result.spectrum_refinement_relative_error;
        output_certificate.replica_shift_relative_error =
            result.replica_shift_relative_error;
        output_certificate.maximum_outer_harmonic_fraction =
            result.maximum_outer_harmonic_fraction;
        output_certificate.goldstone_multiplier_distance =
            result.goldstone_multiplier_distance;
        execution.finish(receipt, poisson);
        std::copy(mu_ri.begin(), mu_ri.end(), out_mu_s_inv_ri);
        std::copy(multiplier_ri.begin(), multiplier_ri.end(), out_multiplier_ri);
        *certificate = output_certificate;
        return FULLMAG_FEM_OK;
    } catch (const std::exception &exception) {
        set_error(handle, exception.what());
        return FULLMAG_FEM_ERR_INTERNAL;
    } catch (...) {
        set_error(handle, "FEM Floquet-Hill ABI failed with an unknown exception");
        return FULLMAG_FEM_ERR_INTERNAL;
    }
#else
    (void)out_mu_s_inv_ri;
    (void)out_mu_len;
    (void)out_multiplier_ri;
    (void)out_multiplier_len;
    (void)certificate;
    (void)receipt;
    (void)poisson;
    set_error(handle,
        "FEM Floquet-Hill requires the native MFEM stack and real PETSc/SLEPc build");
    return FULLMAG_FEM_ERR_UNAVAILABLE;
#endif
}

int fullmag_fem_backend_solve_floquet_hill_v1(
    fullmag_fem_backend *handle,
    const fullmag_fem_floquet_hill_request_v1 *request,
    double *out_mu_s_inv_ri,
    uint64_t out_mu_len,
    double *out_multiplier_ri,
    uint64_t out_multiplier_len,
    fullmag_fem_floquet_hill_certificate_v1 *certificate)
{
    return solve_floquet_hill_impl<false>(handle, request, nullptr, false, nullptr,
        out_mu_s_inv_ri, out_mu_len, out_multiplier_ri, out_multiplier_len,
        certificate, nullptr);
}

int fullmag_fem_backend_solve_dc_floquet_hill_v1(
    fullmag_fem_backend *handle,
    const fullmag_fem_floquet_hill_request_v1 *request,
    double current_density_a_per_m2,
    double *out_mu_s_inv_ri,
    uint64_t out_mu_len,
    double *out_multiplier_ri,
    uint64_t out_multiplier_len,
    fullmag_fem_floquet_hill_certificate_v1 *certificate)
{
    return solve_floquet_hill_impl<false>(handle, request, nullptr, false, &current_density_a_per_m2,
        out_mu_s_inv_ri, out_mu_len, out_multiplier_ri, out_multiplier_len,
        certificate, nullptr);
}

int fullmag_fem_backend_solve_periodic_floquet_hill_v1(
    fullmag_fem_backend *handle,
    const fullmag_fem_floquet_hill_request_v1 *request,
    const double q_xyz_rad_per_m[3],
    double *out_mu_s_inv_ri,
    uint64_t out_mu_len,
    double *out_multiplier_ri,
    uint64_t out_multiplier_len,
    fullmag_fem_floquet_hill_certificate_v1 *certificate)
{
    return solve_floquet_hill_impl<false>(handle, request, q_xyz_rad_per_m, true, nullptr,
        out_mu_s_inv_ri, out_mu_len, out_multiplier_ri, out_multiplier_len,
        certificate, nullptr);
}

int fullmag_fem_backend_solve_floquet_hill_gpu_v1(
    fullmag_fem_backend *handle,
    const fullmag_fem_floquet_hill_request_v1 *request,
    double *out_mu_s_inv_ri,
    uint64_t out_mu_len,
    double *out_multiplier_ri,
    uint64_t out_multiplier_len,
    fullmag_fem_floquet_hill_certificate_v1 *certificate,
    fullmag_fem_nonlinear_gpu_receipt_v1 *receipt) {
    fullmag_fem_nonlinear_gpu_poisson_v1 poisson{};
    return fullmag_fem_backend_solve_floquet_hill_gpu_v2(
        handle, request, out_mu_s_inv_ri, out_mu_len, out_multiplier_ri, out_multiplier_len,
        certificate, receipt, &poisson);
}

int fullmag_fem_backend_solve_floquet_hill_gpu_v2(
    fullmag_fem_backend *handle,
    const fullmag_fem_floquet_hill_request_v1 *request,
    double *out_mu_s_inv_ri,
    uint64_t out_mu_len,
    double *out_multiplier_ri,
    uint64_t out_multiplier_len,
    fullmag_fem_floquet_hill_certificate_v1 *certificate,
    fullmag_fem_nonlinear_gpu_receipt_v1 *receipt,
    fullmag_fem_nonlinear_gpu_poisson_v1 *poisson) {
    return fullmag::fem::nonlinear::abi::invoke_gpu(handle, receipt, poisson, [&](auto device) {
        return solve_floquet_hill_impl<decltype(device)::value>(
            handle, request, nullptr, false, nullptr,
            out_mu_s_inv_ri, out_mu_len, out_multiplier_ri, out_multiplier_len, certificate, receipt, poisson);
    });
}

int fullmag_fem_backend_solve_dc_floquet_hill_gpu_v1(
    fullmag_fem_backend *handle,
    const fullmag_fem_floquet_hill_request_v1 *request,
    double current_density_a_per_m2,
    double *out_mu_s_inv_ri,
    uint64_t out_mu_len,
    double *out_multiplier_ri,
    uint64_t out_multiplier_len,
    fullmag_fem_floquet_hill_certificate_v1 *certificate,
    fullmag_fem_nonlinear_gpu_receipt_v1 *receipt) {
    fullmag_fem_nonlinear_gpu_poisson_v1 poisson{};
    return fullmag_fem_backend_solve_dc_floquet_hill_gpu_v2(
        handle, request, current_density_a_per_m2, out_mu_s_inv_ri, out_mu_len,
        out_multiplier_ri, out_multiplier_len, certificate, receipt, &poisson);
}

int fullmag_fem_backend_solve_dc_floquet_hill_gpu_v2(
    fullmag_fem_backend *handle,
    const fullmag_fem_floquet_hill_request_v1 *request,
    double current_density_a_per_m2,
    double *out_mu_s_inv_ri,
    uint64_t out_mu_len,
    double *out_multiplier_ri,
    uint64_t out_multiplier_len,
    fullmag_fem_floquet_hill_certificate_v1 *certificate,
    fullmag_fem_nonlinear_gpu_receipt_v1 *receipt,
    fullmag_fem_nonlinear_gpu_poisson_v1 *poisson) {
    return fullmag::fem::nonlinear::abi::invoke_gpu(handle, receipt, poisson, [&](auto device) {
        return solve_floquet_hill_impl<decltype(device)::value>(
            handle, request, nullptr, false, &current_density_a_per_m2,
            out_mu_s_inv_ri, out_mu_len, out_multiplier_ri, out_multiplier_len, certificate, receipt, poisson);
    });
}

int fullmag_fem_backend_solve_periodic_floquet_hill_gpu_v1(
    fullmag_fem_backend *handle,
    const fullmag_fem_floquet_hill_request_v1 *request,
    const double q_xyz_rad_per_m[3],
    double *out_mu_s_inv_ri,
    uint64_t out_mu_len,
    double *out_multiplier_ri,
    uint64_t out_multiplier_len,
    fullmag_fem_floquet_hill_certificate_v1 *certificate,
    fullmag_fem_nonlinear_gpu_receipt_v1 *receipt) {
    fullmag_fem_nonlinear_gpu_poisson_v1 poisson{};
    return fullmag_fem_backend_solve_periodic_floquet_hill_gpu_v2(
        handle, request, q_xyz_rad_per_m, out_mu_s_inv_ri, out_mu_len, out_multiplier_ri,
        out_multiplier_len, certificate, receipt, &poisson);
}

int fullmag_fem_backend_solve_periodic_floquet_hill_gpu_v2(
    fullmag_fem_backend *handle,
    const fullmag_fem_floquet_hill_request_v1 *request,
    const double q_xyz_rad_per_m[3],
    double *out_mu_s_inv_ri,
    uint64_t out_mu_len,
    double *out_multiplier_ri,
    uint64_t out_multiplier_len,
    fullmag_fem_floquet_hill_certificate_v1 *certificate,
    fullmag_fem_nonlinear_gpu_receipt_v1 *receipt,
    fullmag_fem_nonlinear_gpu_poisson_v1 *poisson) {
    return fullmag::fem::nonlinear::abi::invoke_gpu(handle, receipt, poisson, [&](auto device) {
        return solve_floquet_hill_impl<decltype(device)::value>(
            handle, request, q_xyz_rad_per_m, true, nullptr,
            out_mu_s_inv_ri, out_mu_len, out_multiplier_ri, out_multiplier_len, certificate, receipt, poisson);
    });
}
