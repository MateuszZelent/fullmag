/*
 * Native FEM relaxation-step dispatch.
 *
 * Owns algorithm selection for production native FEM minimizer steps. Concrete
 * algorithms live in sibling files; C ABI and backend runtime facades delegate
 * here instead of embedding minimizer loops.
 */

#include "cpu/mfem/relaxation/relaxation_step.hpp"

#include "context.hpp"
#include "cpu/mfem/relaxation/nonlinear_cg.hpp"
#include "cpu/mfem/relaxation/projected_gradient_bb.hpp"
#include "cpu/mfem/relaxation/tangent_plane_implicit.hpp"

namespace fullmag::fem {

int run_native_relaxation_step(
    Context &ctx,
    fullmag_fem_relax_algorithm algorithm,
    fullmag_fem_step_stats &out_stats,
    std::string &error)
{
    ctx.relaxation.accepted_energy_proof = {};
    if (ctx.interfacial_anisotropy.enabled &&
        ctx.interfacial_anisotropy.m_dependent_nonvariational) {
        error =
            "native FEM direct minimizer rejects non-variational m-dependent VCMA interfacial anisotropy";
        return FULLMAG_FEM_ERR_INVALID;
    }
    if (ctx.tunnel_transport.enabled &&
        (ctx.tunnel_transport.interface_stt_enabled ||
         ctx.tunnel_transport.oersted_enabled ||
         ctx.tunnel_transport.circuit_enabled ||
         ctx.tunnel_transport.vcma_bound)) {
        error =
            "native FEM direct minimizer rejects non-variational MTJ tunnel transport terms";
        return FULLMAG_FEM_ERR_INVALID;
    }
    if (ctx.tier2_spin_transport.enabled && ctx.tier2_spin_transport.apply_torque_in_rk) {
        error =
            "native FEM direct minimizer rejects non-conservative Tier-2 Valet-Fert spin torque";
        return FULLMAG_FEM_ERR_INVALID;
    }
    switch (algorithm) {
        case FULLMAG_FEM_RELAX_PROJECTED_GRADIENT_BB:
            return run_projected_gradient_bb_step(ctx, out_stats, error);
        case FULLMAG_FEM_RELAX_NONLINEAR_CG:
            return run_nonlinear_cg_step(ctx, out_stats, error);
        case FULLMAG_FEM_RELAX_TANGENT_PLANE_IMPLICIT:
            return run_tangent_plane_implicit_step(ctx, out_stats, error);
        default:
            error = "unsupported native FEM relaxation algorithm";
            return FULLMAG_FEM_ERR_INVALID;
    }
}

} // namespace fullmag::fem
