/*
 * Effective-field composition source contract.
 *
 * This source owns the field/direct-torque enablement gate, eager initial
 * effective-field refresh policy, top-level H_eff composition, periodic
 * projection of composed local fields, and last-energy bookkeeping for local
 * interaction modules. It does not assemble exchange operators, implement demag solvers, define individual interaction physics, own state I/O, or publish step metrics.
 */

#include "cpu/mfem/interactions/effective_field.hpp"

#include "context.hpp"
#include "cpu/mfem/integrators/llb_integrator.hpp"
#include "cpu/mfem/interactions/anisotropy.hpp"
#include "cpu/mfem/interactions/demag.hpp"
#include "cpu/mfem/interactions/demag_poisson.hpp"
#include "cpu/mfem/interactions/demag_poisson_field.hpp"
#include "cpu/mfem/interactions/dmi.hpp"
#include "cpu/mfem/interactions/exchange.hpp"
#include "cpu/mfem/interactions/exchange_bias.hpp"
#include "cpu/mfem/interactions/exchange_runtime.hpp"
#include "cpu/mfem/interactions/interfacial_anisotropy.hpp"
#include "cpu/mfem/interactions/interlayer_exchange.hpp"
#include "cpu/mfem/interactions/magnetoelastic.hpp"
#include "cpu/mfem/mechanics/mechanics_runtime.hpp"
#if FULLMAG_HAS_CUDA_RUNTIME
#include "gpu/cuda/mechanics/mechanical_state.hpp"
#endif
#include "cpu/mfem/interactions/oersted.hpp"
#include "cpu/mfem/interactions/thermal_brown.hpp"
#include "cpu/mfem/interactions/zeeman.hpp"
#include "cpu/mfem/transport/tunnel_barrier_robin.hpp"
#include "cpu/mfem/runtime/aos_field.hpp"
#include "cpu/mfem/runtime/interrupt.hpp"
#include "cpu/mfem/runtime/phase_timings.hpp"
#include "fem_common.hpp"

namespace fullmag::fem {

namespace {

bool has_terms_beyond_exchange_and_static_bias(const Context &ctx)
{
    return ctx.demag.enabled
        || !ctx.zeeman.regional_drives.empty()
        || ctx.anisotropy.uniaxial_enabled
        || ctx.dmi.interfacial_enabled || ctx.dmi.rotated_interfacial_enabled
        || ctx.dmi.bulk_enabled
        || ctx.anisotropy.cubic_enabled
        || ctx.oersted.has_cylinder
        || ctx.oersted.has_explicit_field
        || ctx.oersted.has_scaled_basis_field
        || ctx.oersted.has_stage_callback
        || ctx.stage_transport.has_stage_callback
        || ctx.tunnel_transport.enabled
        || ctx.tier2_spin_transport.enabled
        || ctx.magnetoelastic.enabled
        || ctx.interlayer_exchange.enabled
        || ctx.exchange_bias.enabled
        || ctx.interfacial_anisotropy.enabled
        || (ctx.cpu_mechanics != nullptr && ctx.cpu_mechanics->active)
#if FULLMAG_HAS_CUDA_RUNTIME
        || gpu_mechanics_is_active(ctx)
#endif
        || ctx.stt.zhang_li_enabled
        || ctx.stt.slonczewski_enabled
        || ctx.sot.enabled
        || (ctx.thermal_brown.temperature > 0.0)
        || ctx.llb.enabled;
}

} // namespace

bool has_any_field_or_direct_torque_term(const Context &ctx)
{
    return ctx.exchange.enabled || ctx.zeeman.has_external_field ||
        has_terms_beyond_exchange_and_static_bias(ctx);
}

bool has_only_lumped_exchange_and_static_bias(const Context &ctx)
{
    return ctx.exchange.enabled && !ctx.exchange.mfem.use_consistent_mass &&
        !has_terms_beyond_exchange_and_static_bias(ctx);
}

#if FULLMAG_HAS_MFEM_STACK
bool refresh_initial_effective_field_from_plan(
    Context &ctx,
    const fullmag_fem_plan_desc &plan,
    std::string &error)
{
    if (plan.eager_initial_effective_field == 0) {
        return true;
    }
    if (plan.gpu_demag_mode == FULLMAG_FEM_GPU_DEMAG_DEVICE_HYPRE_POISSON ||
        plan.gpu_demag_mode == FULLMAG_FEM_GPU_DEMAG_DEVICE_HYPRE_FEM_BEM) {
        return true;
    }
    return context_refresh_exchange_field_mfem(ctx, error);
}

bool compute_effective_fields_for_magnetization(
    Context &ctx,
    const std::vector<double> &m_xyz,
    double evaluation_time_s,
    std::vector<double> &h_ex_xyz,
    std::vector<double> &h_demag_xyz,
    std::vector<double> &h_eff_xyz,
    double *exchange_energy,
    double *demag_energy,
    bool allow_interrupt,
    PhaseTimings *timings,
    std::string &error,
    uint64_t stage_identity,
    DemagFieldEvaluation demag_evaluation,
    bool incoming)
{
    if (ctx.exchange.enabled) {
        h_ex_xyz.resize(m_xyz.size());
    } else {
        h_ex_xyz.assign(m_xyz.size(), 0.0);
    }
    if (ctx.demag.enabled) {
        h_demag_xyz.resize(m_xyz.size());
    } else {
        h_demag_xyz.assign(m_xyz.size(), 0.0);
    }
    h_eff_xyz.resize(m_xyz.size());

    double exchange = 0.0;
    if (ctx.exchange.enabled) {
        ScopedPhaseTimer timer(timings != nullptr ? &timings->exchange_wall_time_ns : nullptr);
        if (!compute_exchange_for_magnetization(
                ctx,
                m_xyz,
                h_ex_xyz,
                nullptr,
                exchange_energy != nullptr ? &exchange : nullptr,
                allow_interrupt,
                error))
        {
            return false;
        }
        if (allow_interrupt && poll_interrupt(ctx)) {
            return false;
        }
    }

    double demag = 0.0;
    if (ctx.demag.enabled) {
        ScopedPhaseTimer timer(timings != nullptr ? &timings->demag.wall_time_ns : nullptr);
        const bool computed = demag_evaluation == DemagFieldEvaluation::Fresh
            ? compute_fresh_demag_field_for_magnetization(
                  ctx, m_xyz, h_demag_xyz, demag, allow_interrupt, timings, error)
            : compute_demag_field_for_magnetization(
                  ctx, m_xyz, h_demag_xyz, demag, allow_interrupt, timings, error,
                  demag_evaluation == DemagFieldEvaluation::RefreshUnchangedState);
        if (!computed) {
            return false;
        }
        if (allow_interrupt && poll_interrupt(ctx)) {
            return false;
        }
    }

    {
        ScopedPhaseTimer timer(timings != nullptr ? &timings->extra_energy_wall_time_ns : nullptr);
        double anisotropy_energy = 0.0;
        if (ctx.anisotropy.uniaxial_enabled) {
            compute_uniaxial_anisotropy_field(
                ctx, m_xyz, ctx.anisotropy.h_uniaxial_xyz,
                &anisotropy_energy);
            if (!project_static_periodic_aos_checked(
                    ctx, ctx.anisotropy.h_uniaxial_xyz, error)) {
                error = "uniaxial anisotropy periodic projection failed: " + error;
                return false;
            }
        } else {
            ctx.anisotropy.h_uniaxial_xyz.assign(m_xyz.size(), 0.0);
        }

        double dmi = 0.0;
        if (ctx.dmi.interfacial_enabled || ctx.dmi.rotated_interfacial_enabled) {
            if (!compute_interfacial_dmi_field(
                    ctx, m_xyz, ctx.dmi.h_interfacial_xyz, &dmi, error)) {
                return false;
            }
            if (!project_static_periodic_aos_checked(
                    ctx, ctx.dmi.h_interfacial_xyz, error)) {
                error = "interfacial DMI periodic projection failed: " + error;
                return false;
            }
        } else {
            ctx.dmi.h_interfacial_xyz.assign(m_xyz.size(), 0.0);
        }

        if (ctx.anisotropy.cubic_enabled) {
            double cubic_energy = 0.0;
            compute_cubic_anisotropy_field(
                ctx, m_xyz, ctx.anisotropy.h_cubic_xyz, &cubic_energy);
            anisotropy_energy += cubic_energy;
            if (!project_static_periodic_aos_checked(
                    ctx, ctx.anisotropy.h_cubic_xyz, error)) {
                error = "cubic anisotropy periodic projection failed: " + error;
                return false;
            }
        } else {
            ctx.anisotropy.h_cubic_xyz.assign(m_xyz.size(), 0.0);
        }

        double bulk_dmi = 0.0;
        if (ctx.dmi.bulk_enabled) {
            if (!compute_bulk_dmi_field(
                    ctx, m_xyz, ctx.dmi.h_bulk_xyz, &bulk_dmi, error)) {
                return false;
            }
            if (!project_static_periodic_aos_checked(
                    ctx, ctx.dmi.h_bulk_xyz, error)) {
                error = "bulk DMI periodic projection failed: " + error;
                return false;
            }
        } else {
            ctx.dmi.h_bulk_xyz.assign(m_xyz.size(), 0.0);
        }

        for (size_t i = 0; i < h_eff_xyz.size(); ++i) {
            h_eff_xyz[i] = h_ex_xyz[i] + h_demag_xyz[i] +
                           ctx.anisotropy.h_uniaxial_xyz[i] + ctx.dmi.h_interfacial_xyz[i] +
                           ctx.anisotropy.h_cubic_xyz[i];
        }
        add_zeeman_field(ctx, h_eff_xyz);
        if (!ctx.zeeman.regional_drives.empty()) {
            materialize_regional_field_drive(ctx, evaluation_time_s, incoming);
            for (size_t i = 0; i < h_eff_xyz.size(); ++i) {
                h_eff_xyz[i] += ctx.zeeman.h_drive_xyz[i];
            }
        }

        if (ctx.dmi.bulk_enabled && !ctx.dmi.h_bulk_xyz.empty()) {
            for (size_t i = 0; i < h_eff_xyz.size(); ++i) {
                h_eff_xyz[i] += ctx.dmi.h_bulk_xyz[i];
            }
        }

        if (!materialize_oersted_stage_field(
                ctx,
                m_xyz,
                evaluation_time_s,
                stage_identity,
                error)) {
            return false;
        }
        add_materialized_oersted_field(ctx, h_eff_xyz);
        add_tunnel_transport_oersted_field(ctx, h_eff_xyz);

        if (ctx.thermal_brown.temperature > 0.0) {
            refresh_thermal_brown_field(ctx);
            add_thermal_brown_field(ctx, h_eff_xyz);
        }

        if (ctx.cpu_mechanics != nullptr && ctx.cpu_mechanics->active) {
            if (!evaluate_cpu_mechanics_h_mel(ctx, m_xyz, evaluation_time_s, h_eff_xyz, error)) {
                return false;
            }
        } else if (ctx.magnetoelastic.enabled) {
            compute_magnetoelastic_field(ctx, m_xyz);
            add_magnetoelastic_field(ctx, h_eff_xyz);
        } else {
            ctx.magnetoelastic.energy_joules = 0.0;
        }
        const auto add_mtj_field = [&](const std::vector<double> &term_h) {
            const size_t limit = std::min(h_eff_xyz.size(), term_h.size());
            for (size_t i = 0; i < limit; ++i) {
                h_eff_xyz[i] += term_h[i];
            }
        };
        if (ctx.interlayer_exchange.enabled) {
            double iec_energy = 0.0;
            if (!compute_interlayer_exchange_field(
                    ctx, m_xyz, ctx.interlayer_exchange.h_xyz, iec_energy, error)) {
                return false;
            }
            add_mtj_field(ctx.interlayer_exchange.h_xyz);
        } else {
            ctx.interlayer_exchange.energy_joules = 0.0;
            ctx.interlayer_exchange.max_field_apm = 0.0;
        }
        if (ctx.exchange_bias.enabled) {
            double eb_energy = 0.0;
            if (!compute_exchange_bias_field(
                    ctx, m_xyz, ctx.exchange_bias.h_xyz, eb_energy, error)) {
                return false;
            }
            add_mtj_field(ctx.exchange_bias.h_xyz);
        } else {
            ctx.exchange_bias.energy_joules = 0.0;
            ctx.exchange_bias.max_field_apm = 0.0;
        }
        if (ctx.interfacial_anisotropy.enabled) {
            double ipma_energy = 0.0;
            if (!compute_interfacial_anisotropy_field(
                    ctx, m_xyz, ctx.interfacial_anisotropy.h_xyz, ipma_energy, error)) {
                return false;
            }
            add_mtj_field(ctx.interfacial_anisotropy.h_xyz);
        } else {
            ctx.interfacial_anisotropy.energy_joules = 0.0;
            ctx.interfacial_anisotropy.max_field_apm = 0.0;
        }
        if (ctx.llb.enabled) {
            add_llb_longitudinal_field_aos(ctx, m_xyz, h_eff_xyz);
        }
        if (ctx.material_fields.allow_zero_ms) {
            const size_t node_count = h_eff_xyz.size() / 3u;
            const double uniform_ms = ctx.material_fields.material.saturation_magnetisation;
            for (size_t node = 0; node < node_count; ++node) {
                const double ms_i = scalar_field_value(
                    ctx.material_fields.Ms_field, node, uniform_ms);
                if (!(ms_i > 0.0)) {
                    const size_t base = node * 3u;
                    h_eff_xyz[base + 0] = 0.0;
                    h_eff_xyz[base + 1] = 0.0;
                    h_eff_xyz[base + 2] = 0.0;
                }
            }
        }
        if (!project_static_periodic_aos_checked(ctx, h_eff_xyz, error)) {
            error = "effective-field periodic projection failed: " + error;
            return false;
        }
        if (allow_interrupt && poll_interrupt(ctx)) {
            return false;
        }
        ctx.anisotropy.energy_joules = anisotropy_energy;
        ctx.dmi.energy_joules = dmi + bulk_dmi;
    }

    update_demag_poisson_visual_effective_field(ctx, h_eff_xyz, h_demag_xyz);

    if (exchange_energy != nullptr) {
        *exchange_energy = exchange;
    }
    if (demag_energy != nullptr) {
        *demag_energy = demag;
    }

    return true;
}
#endif

} // namespace fullmag::fem
