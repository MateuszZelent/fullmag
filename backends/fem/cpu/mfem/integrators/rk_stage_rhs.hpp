#pragma once

#include <cstdint>
#include <string>
#include <vector>

namespace fullmag::fem {

struct Context;
struct PhaseTimings;
struct StepperWorkspace;
struct SttWorkspace;

// Compose the same constrained RHS for a stage or a current-state snapshot.
// Transport sources must already be materialized for the requested state.
void compose_rk_rhs_from_fields(
    Context &ctx, const std::vector<double> &m_state,
    const std::vector<double> &h_eff, double evaluation_time_s,
    SttWorkspace &stt_workspace, std::vector<double> &out_k, double &max_rhs,
    bool incoming = false);

/*
 * Evaluate one explicit Runge-Kutta RHS stage for the native FEM LLG solver.
 *
 * The caller supplies the stage magnetization state. This module owns the
 * stage-local effective-field assembly, LLG RHS conversion, direct STT RHS
 * addition, non-magnetic node masking, optional max-RHS output, optional
 * exchange/demag energy outputs, and RHS phase timing accumulation.
 *
 * It does not define RK tableau coefficients, allocate stepper workspace,
 * accept/reject adaptive steps, or publish final step metrics.
 */
#if FULLMAG_HAS_MFEM_STACK
bool evaluate_rk_stage_rhs(
    Context &ctx,
    const std::vector<double> &m_state,
    double evaluation_time_s,
    uint64_t stage_identity,
    StepperWorkspace &ws,
    std::vector<double> &out_k,
    double *out_max_rhs,
    double *out_exchange_energy,
    double *out_demag_energy,
    PhaseTimings *timings,
    std::string &error, bool incoming = false);
#endif

} // namespace fullmag::fem
