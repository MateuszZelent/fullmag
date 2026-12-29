#include "fullmag_fem_nonlinear_orbit.h"
#include "orbit_phase_grid.hpp"
#include "nonlinear_execution.hpp"

#include "backend_handle.hpp"

#include <string>

void fullmag_fem_set_global_error(const std::string &message);
void fullmag_fem_set_handle_error(fullmag_fem_backend *handle, const std::string &message);

#if FULLMAG_HAS_MFEM_STACK && FULLMAG_FEM_WITH_SLEPC
#include "cpu/frequency_domain/nonlinear/conservative_orbit.hpp"
#include "gpu/frequency_domain/nonlinear/harmonic_balance.hpp"
#include "cpu/mfem/runtime/interrupt.hpp"

#include <algorithm>
#include <array>
#include <cstdio>
#include <exception>
#include <limits>
#include <vector>

namespace {

struct OrbitFieldWorkspace {
    fullmag::fem::nonlinear::FemOrbitField &field;
    std::vector<double> input;
    std::vector<double> output;
    std::string error;
};

bool evaluate_orbit_fields(
    void *user_context, std::size_t phase_count, std::size_t spin_count,
    const double *, const double *m, double *h, char *error, std::size_t capacity) noexcept {
    auto &workspace = *static_cast<OrbitFieldWorkspace *>(user_context);
    const auto stride = 3 * spin_count;
    try {
        workspace.input.resize(stride);
        for (std::size_t i = 0; i < phase_count; ++i) {
            std::copy_n(m + i * stride, stride, workspace.input.data());
            if (!workspace.field.evaluate(workspace.input, workspace.output, workspace.error)) {
                if (error != nullptr && capacity > 0) {
                    std::snprintf(error, capacity, "%s", workspace.error.c_str());
                }
                return false;
            }
            std::copy_n(workspace.output.data(), stride, h + i * stride);
        }
        return true;
    } catch (const std::exception &exception) {
        if (error != nullptr && capacity > 0) {
            std::snprintf(error, capacity, "%s", exception.what());
        }
        return false;
    }
}

} // namespace
#endif

template <bool Device>
static int solve_conservative_orbit_impl(
    fullmag_fem_backend *handle,
    const fullmag_fem_conservative_orbit_request_v1 *request,
    double *out_m_xyz,
    uint64_t out_m_len,
    fullmag_fem_conservative_orbit_certificate_v1 *certificate,
    fullmag_fem_nonlinear_gpu_receipt_v1 *receipt) {
    if (fullmag::fem::reject_unqualified_mapped_operation(handle, __func__)) {
        return FULLMAG_FEM_ERR_UNAVAILABLE;
    }
    if (handle == nullptr) {
        fullmag_fem_set_global_error("Conservative FEM orbit requires a backend handle");
        return FULLMAG_FEM_ERR_INVALID;
    }
    handle->last_error.clear();
    if (request == nullptr || out_m_xyz == nullptr || certificate == nullptr ||
        request->abi_version != FULLMAG_FEM_CONSERVATIVE_ORBIT_ABI_V1 ||
        request->struct_size != sizeof(*request) ||
        !fullmag::fem::valid_orbit_phase_grid(
            request->harmonics, request->phase_samples, request->validation_samples) ||
        request->reference_m_xyz == nullptr || request->seed_m_xyz == nullptr) {
        fullmag_fem_set_handle_error(handle, "Invalid conservative FEM orbit ABI request");
        return FULLMAG_FEM_ERR_INVALID;
    }

#if FULLMAG_HAS_MFEM_STACK && FULLMAG_FEM_WITH_SLEPC
    using namespace fullmag::fem;
    try {
        auto &ctx = handle->context;
        const auto stride = ctx.state.m_xyz.size();
        if (stride == 0 || request->seed_phase_count == 0 ||
            request->seed_phase_count > std::numeric_limits<std::size_t>::max() / stride ||
            request->reference_len != stride ||
            request->seed_len != stride * request->seed_phase_count || out_m_len != request->seed_len) {
            fullmag_fem_set_handle_error(handle, "Conservative FEM orbit mesh/frame lengths do not match");
            return FULLMAG_FEM_ERR_INVALID;
        }
        ctx.interrupt.step_interrupted = false;
        if (poll_interrupt(ctx)) {
            fullmag_fem_set_handle_error(handle, "Conservative FEM orbit interrupted");
            return FULLMAG_FEM_ERR_INTERRUPTED;
        }
        nonlinear::abi::Execution<Device> execution(ctx);
        auto &field = execution.field;
        std::string field_error;
        if (!field.prepare(field_error)) {
            fullmag_fem_set_handle_error(handle, field_error);
            return FULLMAG_FEM_ERR_UNAVAILABLE;
        }
        const auto &nodes = field.magnetic_nodes();
        const auto active_stride = 3 * nodes.size();
        std::vector<double> reference_active(active_stride);
        std::vector<double> seed_active(active_stride * request->seed_phase_count);
        for (std::size_t i = 0; i < nodes.size(); ++i) {
            std::copy_n(request->reference_m_xyz + 3 * nodes[i], 3, reference_active.data() + 3 * i);
        }
        for (std::size_t p = 0; p < request->seed_phase_count; ++p) {
            for (std::size_t i = 0; i < nodes.size(); ++i) {
                std::copy_n(request->seed_m_xyz + p * stride + 3 * nodes[i], 3,
                            seed_active.data() + p * active_stride + 3 * i);
            }
        }

        fd::ConservativeOrbitProblem problem{};
        problem.spin_count = nodes.size();
        problem.seed_phase_count = request->seed_phase_count;
        problem.harmonics = request->harmonics;
        problem.phase_samples = request->phase_samples;
        problem.validation_samples = request->validation_samples;
        problem.seed_m_aos = seed_active.data();
        problem.reference_m_aos = reference_active.data();
        problem.spin_action_j_s = field.spin_weights_j_s().data();
        problem.gamma0_m_per_a_s = ctx.material_fields.material.gyromagnetic_ratio;
        problem.frequency_seed_rad_s = request->frequency_seed_rad_s;
        problem.target_action_j_s = request->action_target_j_s;
        problem.residual_rtol = request->llg_residual_rtol;
        execution.prepared();

        fd::ConservativeOrbitResult result{};
        std::array<char, 1024> error{};
        const auto status = [&] {
            if constexpr (Device) {
                return nonlinear::gpu::solve_conservative_orbit(
                    problem, field, &result, error.data(), error.size());
            } else {
                OrbitFieldWorkspace workspace{field, {}, {}, {}};
                problem.field = {&workspace, evaluate_orbit_fields};
                return fd::solve_conservative_orbit(problem, &result, error.data(), error.size());
            }
        }();
        if (ctx.interrupt.step_interrupted || poll_interrupt(ctx)) {
            fullmag_fem_set_handle_error(handle, "Conservative FEM orbit interrupted");
            return FULLMAG_FEM_ERR_INTERRUPTED;
        }
        if (status != fd::ConservativeOrbitStatus::success) {
            fullmag_fem_set_handle_error(handle, error[0] == '\0' ? "Conservative FEM orbit solve failed" : error.data());
            return status == fd::ConservativeOrbitStatus::invalid_input
                ? FULLMAG_FEM_ERR_INVALID : FULLMAG_FEM_ERR_INTERNAL;
        }
        if (!result.certified || result.sampled_m_aos.size() != seed_active.size() ||
            result.phase_samples > std::numeric_limits<uint32_t>::max() ||
            result.validation_samples > std::numeric_limits<uint32_t>::max()) {
            fullmag_fem_set_handle_error(handle, "Conservative FEM orbit returned inconsistent sample dimensions");
            return FULLMAG_FEM_ERR_INTERNAL;
        }
        execution.finish(receipt);
        for (std::size_t p = 0; p < request->seed_phase_count; ++p) {
            std::copy_n(ctx.state.m_xyz.data(), stride, out_m_xyz + p * stride);
            for (std::size_t i = 0; i < nodes.size(); ++i) {
                std::copy_n(result.sampled_m_aos.data() + p * active_stride + 3 * i, 3,
                            out_m_xyz + p * stride + 3 * nodes[i]);
            }
        }
        *certificate = {
            FULLMAG_FEM_CONSERVATIVE_ORBIT_ABI_V1,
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
        fullmag_fem_set_handle_error(handle, exception.what());
        return FULLMAG_FEM_ERR_INTERNAL;
    }
#else
    (void)out_m_len;
    (void)receipt;
    fullmag_fem_set_handle_error(handle, "Conservative FEM orbit requires the native MFEM/PETSc build");
    return FULLMAG_FEM_ERR_UNAVAILABLE;
#endif
}

int fullmag_fem_backend_solve_conservative_orbit_v1(
    fullmag_fem_backend *handle,
    const fullmag_fem_conservative_orbit_request_v1 *request,
    double *out_m_xyz,
    uint64_t out_m_len,
    fullmag_fem_conservative_orbit_certificate_v1 *certificate) {
    return solve_conservative_orbit_impl<false>(
        handle, request, out_m_xyz, out_m_len, certificate, nullptr);
}

int fullmag_fem_backend_solve_conservative_orbit_gpu_v1(
    fullmag_fem_backend *handle,
    const fullmag_fem_conservative_orbit_request_v1 *request,
    double *out_m_xyz,
    uint64_t out_m_len,
    fullmag_fem_conservative_orbit_certificate_v1 *certificate,
    fullmag_fem_nonlinear_gpu_receipt_v1 *receipt) {
    return fullmag::fem::nonlinear::abi::invoke_gpu(handle, receipt, [&](auto device) {
        return solve_conservative_orbit_impl<decltype(device)::value>(
            handle, request, out_m_xyz, out_m_len, certificate, receipt);
    });
}
