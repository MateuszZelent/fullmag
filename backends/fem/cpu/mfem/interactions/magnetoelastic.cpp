/*
 * Magnetoelastic aggregate source contract.
 *
 * This source owns prescribed-strain magnetoelastic ABI plan import for enable
 * state, B1/B2 constants, uniform-strain mode, strain buffers, and runtime
 * strain upload. It does not compute B1/B2 H_mel/energy or add H_mel to H_eff.
 */
#include "cpu/mfem/interactions/magnetoelastic.hpp"

#include "context.hpp"
#include "gpu/cuda/demag_fem_bem/fem_bem.hpp"
#include "gpu/cuda/demag_poisson/demag_predictor.hpp"
#include "gpu/cuda/state/gpu_state.hpp"

#include <limits>
#include <utility>

namespace fullmag::fem {

void initialize_magnetoelastic_plan_fields(
    Context &ctx,
    const fullmag_fem_plan_desc &plan)
{
    ctx.magnetoelastic.enabled = plan.has_magnetoelastic != 0;
    ctx.magnetoelastic.b1 = plan.mel_b1;
    ctx.magnetoelastic.b2 = plan.mel_b2;
    ctx.magnetoelastic.uniform_strain = plan.mel_uniform_strain != 0;
    ctx.magnetoelastic.strain_revision = 0;
    ctx.magnetoelastic.strain_voigt.clear();
    if (ctx.magnetoelastic.enabled && plan.mel_strain_voigt != nullptr && plan.mel_strain_len > 0) {
        ctx.magnetoelastic.strain_voigt.assign(
            plan.mel_strain_voigt,
            plan.mel_strain_voigt + static_cast<size_t>(plan.mel_strain_len));
    }
    ctx.magnetoelastic.energy_joules = 0.0;
}

bool upload_magnetoelastic_strain(
    Context &ctx,
    const double *strain_voigt,
    uint64_t len,
    bool uniform,
    std::string &error)
{
    if (strain_voigt == nullptr || len == 0) {
        error = "strain data pointer is null or length is zero";
        return false;
    }
    if (len > static_cast<uint64_t>(std::numeric_limits<size_t>::max())) {
        error = "strain data length exceeds host addressable size";
        return false;
    }

    const bool saved_uniform = ctx.magnetoelastic.uniform_strain;
    std::vector<double> saved_strain = ctx.magnetoelastic.strain_voigt;

    ctx.magnetoelastic.uniform_strain = uniform;
    ctx.magnetoelastic.strain_voigt.assign(
        strain_voigt,
        strain_voigt + static_cast<size_t>(len));

    if (ctx.gpu_state.device.lifecycle.allocated && !ctx.magnetoelastic.uniform_strain) {
        if (!gpu_state_upload_magnetoelastic_strain(
                ctx.gpu_state.device,
                ctx.magnetoelastic.strain_voigt.data(),
                static_cast<uint64_t>(ctx.magnetoelastic.strain_voigt.size()),
                ctx.transfer_audit.audit,
                error)) {
            ctx.magnetoelastic.uniform_strain = saved_uniform;
            ctx.magnetoelastic.strain_voigt = std::move(saved_strain);
            return false;
        }
    }

    ctx.magnetoelastic.strain_revision += 1;
    ctx.stepper.workspace.fsal_valid = false;
    ctx.gpu_state.device.rk.fsal_valid = false;
    ctx.gpu_state.device.rk.fsal_time_seconds = 0.0;
    ctx.gpu_state.device.rk.fsal_operator_signature = 0;
    ctx.gpu_state.device.rk.endpoint_valid = false;
    ctx.gpu_state.device.rk.endpoint_consumed = true;
    ctx.gpu_state.device.rk.endpoint_operator_signature = 0;
    gpu_relax_note_external_state_change(ctx.gpu_state.device.relaxation);
    gpu_demag_predictor_invalidate(ctx.gpu_state.device.demag_poisson.predictor);
    gpu_demag_fem_bem_predictor_invalidate(ctx);

    ctx.gpu_state.device.fields.accepted_observables_valid = false;
    const bool gpu_authoritative_host_stale =
        ctx.gpu_state.device.residency.source_of_truth ==
            FULLMAG_FEM_RESIDENCY_DEVICE_SOURCE_OF_TRUTH &&
        ctx.gpu_state.device.residency.host_state == FemGpuSyncState::HostStale;
    if (gpu_authoritative_host_stale) {
        ctx.magnetoelastic.h_xyz.clear();
        ctx.magnetoelastic.energy_joules = 0.0;
    } else if (ctx.magnetoelastic.enabled) {
        compute_magnetoelastic_field(ctx, ctx.state.m_xyz);
    }
    return true;
}

} // namespace fullmag::fem
