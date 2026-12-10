#include "fullmag_fem_waveguide_orbit.h"

#include <algorithm>
#include <array>
#include <cstdio>
#include <limits>

#if FULLMAG_HAS_MFEM_STACK && FULLMAG_FEM_WITH_SLEPC
#include "cpu/frequency_domain/nonlinear/conservative_orbit.hpp"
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
