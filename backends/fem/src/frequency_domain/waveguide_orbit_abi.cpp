#include "fullmag_fem_waveguide_orbit.h"
#include "fullmag_fem_floquet_hill.h"
#include "orbit_phase_grid.hpp"

#include <algorithm>
#include <array>
#include <cmath>
#include <cstdio>
#include <limits>

#if FULLMAG_HAS_MFEM_STACK && FULLMAG_FEM_WITH_SLEPC
#include "cpu/frequency_domain/nonlinear/conservative_orbit.hpp"
#include "cpu/frequency_domain/nonlinear/floquet_hill.hpp"
#include "cpu/frequency_domain/nonlinear/waveguide_orbit_field.hpp"
#include "cpu/mfem/runtime/mpi_init.hpp"

#include <exception>
#include <string>
#include <vector>
#endif

namespace {

void write_error(char *buffer, std::size_t capacity, const char *reason) noexcept {
    if (buffer != nullptr && capacity != 0) {
        std::snprintf(buffer, capacity, "%s", reason);
    }
}

#if FULLMAG_HAS_MFEM_STACK && FULLMAG_FEM_WITH_SLEPC
std::array<double, 3> vector3(const double *data) noexcept {
    return {data[0], data[1], data[2]};
}

bool interrupted(void *context) noexcept {
    const auto &request = *static_cast<const fullmag_fem_waveguide_orbit_request_v1 *>(context);
    return request.interrupt_poll != nullptr &&
        request.interrupt_poll(request.interrupt_user_data) != 0;
}

struct WaveguideHillInterruptPair {
    const fullmag_fem_waveguide_orbit_request_v1 *carrier = nullptr;
    const fullmag_fem_floquet_hill_request_v1 *hill = nullptr;
};

bool interrupted(void *context, int) noexcept {
    const auto &pair = *static_cast<const WaveguideHillInterruptPair *>(context);
    const auto poll = [](fullmag_fem_interrupt_poll_fn function, void *user_data) noexcept {
        return function != nullptr && function(user_data) != 0;
    };
    return poll(pair.carrier->interrupt_poll, pair.carrier->interrupt_user_data) ||
        poll(pair.hill->interrupt_poll, pair.hill->interrupt_user_data);
}
#endif

} // namespace

int fullmag_fem_solve_waveguide_orbit_v1(
    const fullmag_fem_waveguide_orbit_request_v1 *request,
    double *out_m_xyz,
    uint64_t out_m_len,
    fullmag_fem_waveguide_orbit_certificate_v1 *certificate,
    char *error_message,
    uint64_t error_capacity) {
    constexpr auto size_limit = std::numeric_limits<std::size_t>::max();
    const auto error_size = static_cast<std::size_t>(
        std::min<uint64_t>(error_capacity, size_limit));
    if (request == nullptr || out_m_xyz == nullptr || certificate == nullptr ||
        request->abi_version != FULLMAG_FEM_WAVEGUIDE_ORBIT_ABI_V1 ||
        request->struct_size != sizeof(*request) ||
        !fullmag::fem::valid_orbit_phase_grid(
            request->harmonics, request->phase_samples, request->validation_samples) ||
        request->reference_m_xyz == nullptr || request->seed_m_xyz == nullptr ||
        request->node_count == 0 || request->node_count > size_limit / 3 ||
        request->triangle_count > size_limit / 3 ||
        request->outer_dirichlet_edge_count > size_limit / 2 ||
        (request->demag_enabled != 0 && request->demag_enabled != 1)) {
        write_error(error_message, error_size, "Invalid FEM waveguide orbit ABI request");
        return FULLMAG_FEM_ERR_INVALID;
    }
    const auto stride = static_cast<std::size_t>(3 * request->node_count);
    if (request->seed_phase_count == 0 || request->seed_phase_count > size_limit / stride ||
        request->reference_len != stride ||
        request->seed_len != stride * request->seed_phase_count || out_m_len != request->seed_len) {
        write_error(error_message, error_size, "Waveguide orbit mesh and phase dimensions disagree");
        return FULLMAG_FEM_ERR_INVALID;
    }

#if FULLMAG_HAS_MFEM_STACK && FULLMAG_FEM_WITH_SLEPC
    using fullmag::fem::nonlinear::WaveguideOrbitField;
    using fullmag::fem::nonlinear::WaveguideOrbitFieldProblem;
    using namespace fullmag::fem::fd;

    try {
        auto *interrupt_context = const_cast<fullmag_fem_waveguide_orbit_request_v1 *>(request);
        if (interrupted(interrupt_context)) {
            write_error(error_message, error_size, "Waveguide orbit interrupted");
            return FULLMAG_FEM_ERR_INTERRUPTED;
        }
#ifdef MFEM_USE_MPI
        fullmag::fem::ensure_mpi_initialized();
#endif
        WaveguideOrbitFieldProblem field_problem{};
        field_problem.node_count = static_cast<std::size_t>(request->node_count);
        field_problem.triangle_count = static_cast<std::size_t>(request->triangle_count);
        field_problem.outer_dirichlet_edge_count =
            static_cast<std::size_t>(request->outer_dirichlet_edge_count);
        field_problem.nodes_uv_m = request->nodes_uv_m;
        field_problem.triangle_nodes = request->triangle_nodes;
        field_problem.magnetic_element_mask = request->magnetic_element_mask;
        field_problem.outer_dirichlet_edges = request->outer_dirichlet_edges;
        field_problem.saturation_magnetization_a_per_m_by_element =
            request->saturation_magnetization_a_per_m_by_element;
        field_problem.exchange_a_j_per_m_by_element = request->exchange_a_j_per_m_by_element;
        field_problem.uniaxial_k1_j_per_m3_by_element = request->uniaxial_k1_j_per_m3_by_element;
        field_problem.uniaxial_axis_xyz_by_element = request->uniaxial_axis_xyz_by_element;
        field_problem.frame_e_u_xyz = vector3(request->frame_e_u_xyz);
        field_problem.frame_e_v_xyz = vector3(request->frame_e_v_xyz);
        field_problem.frame_axis_xyz = vector3(request->frame_axis_xyz);
        field_problem.uniform_bias_a_per_m_xyz = vector3(request->bias_field_a_per_m_xyz);
        field_problem.wave_number_rad_per_m = request->wave_number_rad_per_m;
        field_problem.gamma0_m_per_a_s = request->gamma0_m_per_a_s;
        field_problem.demag_enabled = request->demag_enabled != 0;
        field_problem.interrupt_user_context = interrupt_context;
        field_problem.should_interrupt = interrupted;

        WaveguideOrbitField field(field_problem);
        std::string field_error;
        if (!field.prepare(field_error)) {
            write_error(error_message, error_size, field_error.c_str());
            return interrupted(interrupt_context) ? FULLMAG_FEM_ERR_INTERRUPTED : FULLMAG_FEM_ERR_INVALID;
        }
        const auto &nodes = field.magnetic_nodes();
        const auto width = 3 * nodes.size();
        std::vector<double> reference(width);
        std::vector<double> seed(width * request->seed_phase_count);
        for (std::size_t i = 0; i < nodes.size(); ++i) {
            const auto dense = 3 * static_cast<std::size_t>(nodes[i]);
            std::copy_n(request->reference_m_xyz + dense, 3, reference.data() + 3 * i);
            for (std::size_t p = 0; p < request->seed_phase_count; ++p) {
                std::copy_n(request->seed_m_xyz + p * stride + dense, 3,
                            seed.data() + p * width + 3 * i);
            }
        }

        ConservativeOrbitProblem problem{};
        problem.spin_count = nodes.size();
        problem.seed_phase_count = request->seed_phase_count;
        problem.harmonics = request->harmonics;
        problem.phase_samples = request->phase_samples;
        problem.validation_samples = request->validation_samples;
        problem.seed_m_aos = seed.data();
        problem.reference_m_aos = reference.data();
        problem.spin_action_j_s = field.spin_action_per_length_j_s_per_m().data();
        problem.gamma0_m_per_a_s = request->gamma0_m_per_a_s;
        problem.frequency_seed_rad_s = request->frequency_seed_rad_s;
        problem.target_action_j_s = request->action_target_j_s_per_m;
        problem.residual_rtol = request->llg_residual_rtol;
        problem.field = field.callback();

        ConservativeOrbitResult result{};
        const auto status = solve_conservative_orbit(problem, &result, error_message, error_size);
        if (interrupted(interrupt_context)) {
            write_error(error_message, error_size, "Waveguide orbit interrupted");
            return FULLMAG_FEM_ERR_INTERRUPTED;
        }
        if (status != ConservativeOrbitStatus::success) {
            return status == ConservativeOrbitStatus::invalid_input
                ? FULLMAG_FEM_ERR_INVALID : FULLMAG_FEM_ERR_INTERNAL;
        }
        if (result.sampled_m_aos.size() != seed.size() ||
            result.phase_samples > std::numeric_limits<uint32_t>::max() ||
            result.validation_samples > std::numeric_limits<uint32_t>::max()) {
            write_error(error_message, error_size, "Waveguide orbit returned invalid phase dimensions");
            return FULLMAG_FEM_ERR_INTERNAL;
        }

        std::fill_n(out_m_xyz, static_cast<std::size_t>(out_m_len), 0.0);
        for (std::size_t p = 0; p < request->seed_phase_count; ++p) {
            for (std::size_t i = 0; i < nodes.size(); ++i) {
                const auto dense = 3 * static_cast<std::size_t>(nodes[i]);
                std::copy_n(result.sampled_m_aos.data() + p * width + 3 * i, 3,
                            out_m_xyz + p * stride + dense);
            }
        }
        *certificate = {
            FULLMAG_FEM_WAVEGUIDE_ORBIT_ABI_V1,
            static_cast<uint32_t>(sizeof(*certificate)),
            request->harmonics,
            static_cast<uint32_t>(result.phase_samples),
            static_cast<uint32_t>(result.validation_samples),
            request->seed_phase_count,
            result.angular_frequency_rad_s,
            result.action_j_s,
            result.relative_llg_residual,
            result.projected_residual,
            result.unfolding_parameter,
        };
        return FULLMAG_FEM_OK;
    } catch (const std::exception &exception) {
        write_error(error_message, error_size, exception.what());
        return FULLMAG_FEM_ERR_INTERNAL;
    } catch (...) {
        write_error(error_message, error_size, "Unknown native FEM waveguide orbit failure");
        return FULLMAG_FEM_ERR_INTERNAL;
    }
#else
    write_error(error_message, error_size, "Waveguide orbit requires native MFEM and real PETSc");
    return FULLMAG_FEM_ERR_UNAVAILABLE;
#endif
}


int fullmag_fem_solve_waveguide_floquet_hill_v1(
    const fullmag_fem_waveguide_orbit_request_v1 *carrier,
    const fullmag_fem_floquet_hill_request_v1 *request,
    double modulation_q_rad_per_m,
    double *out_mu_s_inv_ri,
    uint64_t out_mu_len,
    double *out_multiplier_ri,
    uint64_t out_multiplier_len,
    fullmag_fem_floquet_hill_certificate_v1 *certificate,
    char *error_message,
    uint64_t error_capacity)
{
    constexpr auto size_limit = std::numeric_limits<std::size_t>::max();
    const auto error_size = static_cast<std::size_t>(
        std::min<uint64_t>(error_capacity, size_limit));
    if (carrier == nullptr || request == nullptr || out_mu_s_inv_ri == nullptr ||
        out_multiplier_ri == nullptr || certificate == nullptr ||
        carrier->abi_version != FULLMAG_FEM_WAVEGUIDE_ORBIT_ABI_V1 ||
        carrier->struct_size != sizeof(*carrier) ||
        request->abi_version != FULLMAG_FEM_FLOQUET_HILL_ABI_V1 ||
        request->struct_size != sizeof(*request) || request->reserved != 0u ||
        request->orbit_kind != FULLMAG_FEM_FLOQUET_HILL_ORBIT_CONSERVATIVE_2A ||
        request->orbit_m_xyz == nullptr ||
        request->node_count == 0u || request->active_node_count == 0u ||
        !fullmag::fem::valid_floquet_phase_grid(
            request->phase_count, request->hill_harmonics, request->num_exponents) ||
        !std::isfinite(modulation_q_rad_per_m) ||
        carrier->node_count == 0u || carrier->node_count > size_limit / 3u ||
        carrier->triangle_count == 0u || carrier->triangle_count > size_limit / 3u ||
        carrier->outer_dirichlet_edge_count > size_limit / 2u ||
        carrier->nodes_uv_m == nullptr || carrier->triangle_nodes == nullptr ||
        carrier->magnetic_element_mask == nullptr ||
        carrier->saturation_magnetization_a_per_m_by_element == nullptr ||
        carrier->exchange_a_j_per_m_by_element == nullptr ||
        (carrier->outer_dirichlet_edge_count != 0u &&
         carrier->outer_dirichlet_edges == nullptr) ||
        (carrier->demag_enabled != 0 && carrier->demag_enabled != 1)) {
        write_error(error_message, static_cast<std::size_t>(error_size),
                    "Invalid fixed-Q TW-Bloch Floquet-Hill ABI request");
        return FULLMAG_FEM_ERR_INVALID;
    }
    if (carrier->wave_number_rad_per_m == 0.0) {
        write_error(error_message, error_size,
                    "fixed-Q TW-Bloch Floquet-Hill requires nonzero carrier k0 so temporal gauge shifts change Q");
        return FULLMAG_FEM_ERR_INVALID;
    }
    if (!std::isfinite(carrier->wave_number_rad_per_m) ||
        !std::isfinite(carrier->gamma0_m_per_a_s) ||
        carrier->gamma0_m_per_a_s <= 0.0) {
        write_error(error_message, error_size,
                    "fixed-Q TW-Bloch Floquet-Hill carrier k0 and gamma0 must be finite, with gamma0 positive");
        return FULLMAG_FEM_ERR_INVALID;
    }
    if (carrier->node_count != request->node_count ||
        carrier->phase_samples > std::numeric_limits<uint32_t>::max() ||
        request->phase_count > size_limit || request->node_count > size_limit / 3u ||
        request->active_node_count > size_limit / 3u ||
        request->num_exponents > size_limit / 2u) {
        write_error(error_message, error_size,
                    "fixed-Q TW-Bloch carrier and Hill mesh dimensions disagree");
        return FULLMAG_FEM_ERR_INVALID;
    }
    const uint64_t dense_stride = 3u * request->node_count;
    if (request->phase_count > size_limit / dense_stride ||
        request->orbit_len != request->phase_count * dense_stride ||
        out_mu_len != 2u * request->num_exponents ||
        out_multiplier_len != 2u * request->num_exponents) {
        write_error(error_message, error_size,
                    "fixed-Q TW-Bloch orbit or output buffer lengths are inconsistent");
        return FULLMAG_FEM_ERR_INVALID;
    }

#if FULLMAG_HAS_MFEM_STACK && FULLMAG_FEM_WITH_SLEPC
    using fullmag::fem::nonlinear::FloquetHillOrbitKind;
    using fullmag::fem::nonlinear::FloquetHillProblem;
    using fullmag::fem::nonlinear::FloquetHillResult;
    using fullmag::fem::nonlinear::FloquetHillStatus;
    using fullmag::fem::nonlinear::WaveguideOrbitField;
    using fullmag::fem::nonlinear::WaveguideOrbitFieldProblem;
    using fullmag::fem::nonlinear::solve_floquet_hill;

    try {
        WaveguideHillInterruptPair interrupt_pair{carrier, request};
        if (interrupted(&interrupt_pair, 0)) {
            write_error(error_message, error_size,
                        "fixed-Q TW-Bloch Floquet-Hill solve interrupted before field preparation");
            return FULLMAG_FEM_ERR_INTERRUPTED;
        }
#ifdef MFEM_USE_MPI
        fullmag::fem::ensure_mpi_initialized();
#endif
        WaveguideOrbitFieldProblem field_problem{};
        field_problem.node_count = static_cast<std::size_t>(carrier->node_count);
        field_problem.triangle_count = static_cast<std::size_t>(carrier->triangle_count);
        field_problem.outer_dirichlet_edge_count =
            static_cast<std::size_t>(carrier->outer_dirichlet_edge_count);
        field_problem.nodes_uv_m = carrier->nodes_uv_m;
        field_problem.triangle_nodes = carrier->triangle_nodes;
        field_problem.magnetic_element_mask = carrier->magnetic_element_mask;
        field_problem.outer_dirichlet_edges = carrier->outer_dirichlet_edges;
        field_problem.saturation_magnetization_a_per_m_by_element =
            carrier->saturation_magnetization_a_per_m_by_element;
        field_problem.exchange_a_j_per_m_by_element = carrier->exchange_a_j_per_m_by_element;
        field_problem.uniaxial_k1_j_per_m3_by_element =
            carrier->uniaxial_k1_j_per_m3_by_element;
        field_problem.uniaxial_axis_xyz_by_element = carrier->uniaxial_axis_xyz_by_element;
        field_problem.frame_e_u_xyz = vector3(carrier->frame_e_u_xyz);
        field_problem.frame_e_v_xyz = vector3(carrier->frame_e_v_xyz);
        field_problem.frame_axis_xyz = vector3(carrier->frame_axis_xyz);
        field_problem.uniform_bias_a_per_m_xyz = vector3(carrier->bias_field_a_per_m_xyz);
        field_problem.wave_number_rad_per_m = carrier->wave_number_rad_per_m;
        field_problem.gamma0_m_per_a_s = carrier->gamma0_m_per_a_s;
        field_problem.demag_enabled = carrier->demag_enabled != 0;
        field_problem.interrupt_user_context = &interrupt_pair;
        field_problem.should_interrupt = [](void *context) noexcept {
            return interrupted(context, 0);
        };

        WaveguideOrbitField field(field_problem);
        std::string field_error;
        if (!field.prepare(field_error)) {
            write_error(error_message, error_size, field_error.c_str());
            return interrupted(&interrupt_pair, 0)
                ? FULLMAG_FEM_ERR_INTERRUPTED : FULLMAG_FEM_ERR_INVALID;
        }
        const auto &nodes = field.magnetic_nodes();
        if (nodes.size() != request->active_node_count) {
            write_error(error_message, error_size,
                        "fixed-Q TW-Bloch active-node count does not match the carrier magnetic mask");
            return FULLMAG_FEM_ERR_INVALID;
        }
        for (std::uint64_t index = 0u; index < request->orbit_len; ++index) {
            if (!std::isfinite(request->orbit_m_xyz[index])) {
                write_error(error_message, error_size,
                            "fixed-Q TW-Bloch saved orbit contains a non-finite value");
                return FULLMAG_FEM_ERR_INVALID;
            }
        }
        const std::size_t active_stride = 3u * nodes.size();
        std::size_t active_value_count = 0u;
        if (request->phase_count > size_limit / active_stride) {
            write_error(error_message, error_size,
                        "fixed-Q TW-Bloch active orbit dimensions overflow");
            return FULLMAG_FEM_ERR_INVALID;
        }
        active_value_count = static_cast<std::size_t>(
            request->phase_count * static_cast<uint64_t>(active_stride));
        std::vector<double> orbit(active_value_count);
        const std::size_t dense_stride_size = static_cast<std::size_t>(dense_stride);
        for (std::size_t phase = 0u;
             phase < static_cast<std::size_t>(request->phase_count); ++phase) {
            const double *dense_phase = request->orbit_m_xyz + phase * dense_stride_size;
            for (std::size_t spin = 0u; spin < nodes.size(); ++spin) {
                const std::size_t dense = 3u * static_cast<std::size_t>(nodes[spin]);
                std::copy_n(dense_phase + dense, 3u,
                    orbit.data() + phase * active_stride + 3u * spin);
            }
        }
        std::vector<double> phase_rad(static_cast<std::size_t>(request->phase_count));
        for (std::size_t phase = 0u; phase < phase_rad.size(); ++phase) {
            phase_rad[phase] = 6.283185307179586476925286766559 *
                static_cast<double>(phase) / static_cast<double>(phase_rad.size());
        }
        std::vector<double> alpha(nodes.size(), 0.0);

        FloquetHillProblem problem{};
        problem.spin_count = nodes.size();
        problem.phase_count = phase_rad.size();
        problem.hill_harmonics = request->hill_harmonics;
        problem.num_exponents = request->num_exponents;
        problem.phase_rad = phase_rad.data();
        problem.orbit_m_aos = orbit.data();
        problem.alpha_by_spin = alpha.data();
        problem.gamma0_m_per_a_s = carrier->gamma0_m_per_a_s;
        problem.angular_frequency_rad_s = request->angular_frequency_rad_s;
        problem.orbit_kind = FloquetHillOrbitKind::conservative_2a;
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
        problem.interrupt_user_context = &interrupt_pair;
        problem.should_interrupt = [](void *context) noexcept {
            return interrupted(context, 0);
        };
        problem.field = {
            &field,
            [](void *context, double q, std::size_t phases, std::size_t spins,
               const double *phase_rad, const double *magnetization,
               double *effective_field, char *message, std::size_t capacity) noexcept {
                if (q != 0.0) {
                    write_error(message, capacity, "TW orbit background uses the Q=0 field");
                    return false;
                }
                return WaveguideOrbitField::evaluate_callback(
                    context, phases, spins, phase_rad, magnetization,
                    effective_field, message, capacity);
            }};
        problem.fixed_q_bloch = true;
        problem.modulation_q_rad_per_m = modulation_q_rad_per_m;
        problem.bloch_field = {
            &field,
            &WaveguideOrbitField::evaluate_bloch_callback};

        FloquetHillResult result{};
        const auto status = solve_floquet_hill(
            problem, &result, error_message, error_size);
        if (interrupted(&interrupt_pair, 0)) {
            write_error(error_message, error_size,
                        "fixed-Q TW-Bloch Floquet-Hill solve interrupted");
            return FULLMAG_FEM_ERR_INTERRUPTED;
        }
        if (status != FloquetHillStatus::success) {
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
            result.operator_phase_count > std::numeric_limits<uint32_t>::max() ||
            result.hill_harmonics > std::numeric_limits<uint32_t>::max() ||
            result.refinement_hill_harmonics > std::numeric_limits<uint32_t>::max()) {
            write_error(error_message, error_size,
                        "fixed-Q TW-Bloch Floquet-Hill returned inconsistent certified spectrum dimensions");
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
        output_certificate.flags =
            FULLMAG_FEM_FLOQUET_HILL_CERT_ORBIT_RESIDUAL_VALID |
            FULLMAG_FEM_FLOQUET_HILL_CERT_HILL_RESIDUAL_VALID |
            FULLMAG_FEM_FLOQUET_HILL_CERT_REPLICA_CONVERGENCE_VALID |
            FULLMAG_FEM_FLOQUET_HILL_CERT_FIXED_Q_SIDEBANDS;
        if (result.goldstone_checked) {
            output_certificate.flags |= FULLMAG_FEM_FLOQUET_HILL_CERT_GOLDSTONE_CHECKED;
        }
        if (result.goldstone_valid) {
            output_certificate.flags |= FULLMAG_FEM_FLOQUET_HILL_CERT_GOLDSTONE_VALID;
        }
        output_certificate.exponent_count =
            static_cast<uint32_t>(result.exponent_count);
        output_certificate.operator_phase_count =
            static_cast<uint32_t>(result.operator_phase_count);
        output_certificate.hill_harmonics =
            static_cast<uint32_t>(result.hill_harmonics);
        output_certificate.refinement_hill_harmonics =
            static_cast<uint32_t>(result.refinement_hill_harmonics);
        output_certificate.active_node_count = result.spin_count;
        output_certificate.complex_matrix_dimension = result.complex_matrix_dimension;
        output_certificate.field_sample_count = result.field_sample_count;
        output_certificate.maximum_unit_norm_error = result.maximum_unit_norm_error;
        output_certificate.relative_gilbert_residual = result.relative_gilbert_residual;
        output_certificate.maximum_hill_relative_residual =
            result.maximum_hill_relative_residual;
        output_certificate.spectrum_refinement_relative_error =
            result.spectrum_refinement_relative_error;
        output_certificate.replica_shift_relative_error = -1.0;
        output_certificate.maximum_outer_harmonic_fraction =
            result.maximum_outer_harmonic_fraction;
        output_certificate.goldstone_multiplier_distance =
            result.goldstone_multiplier_distance;

        std::copy(mu_ri.begin(), mu_ri.end(), out_mu_s_inv_ri);
        std::copy(multiplier_ri.begin(), multiplier_ri.end(), out_multiplier_ri);
        *certificate = output_certificate;
        if (error_message != nullptr && error_size != 0u) {
            error_message[0] = '\0';
        }
        return FULLMAG_FEM_OK;
    } catch (const std::exception &exception) {
        write_error(error_message, error_size, exception.what());
        return FULLMAG_FEM_ERR_INTERNAL;
    } catch (...) {
        write_error(error_message, error_size,
                    "Unknown native FEM fixed-Q TW-Bloch Floquet-Hill failure");
        return FULLMAG_FEM_ERR_INTERNAL;
    }
#else
    write_error(error_message, error_size,
                "fixed-Q TW-Bloch Floquet-Hill requires native MFEM and real PETSc/SLEPc");
    return FULLMAG_FEM_ERR_UNAVAILABLE;
#endif
}
