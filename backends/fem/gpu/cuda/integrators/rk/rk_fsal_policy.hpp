/*
 * GPU CUDA RK FSAL policy module header.
 *
 * Declares the source-state policy used by GPU RK methods with FSAL stages.
 * The policy is host-side and does not own RHS assembly or CUDA kernel launch.
 */
#pragma once

#include <cstdint>

namespace fullmag::fem {

struct Context;

bool gpu_rk_has_discontinuous_or_host_drive(const Context &ctx);

bool gpu_rk_rhs_allows_fsal_k0_reuse(const Context &ctx);

bool gpu_rk_allows_endpoint_rhs_shortcut(const Context &ctx);

bool gpu_rk_rhs_allows_fsal_reuse(const Context &ctx);

// Records that fields.h_demag was just solved for the current magnetization.m.
// Call only after a complete RHS evaluation at magnetization.m.
void gpu_rk_mark_demag_field_current(Context &ctx);

// True when another solve for magnetization.m would return the field that is
// already in fields.h_demag. Only direct demag solvers qualify.
bool gpu_rk_demag_field_is_current(const Context &ctx);

// Call only after the accepted m/k0 checkpoint has been restored. This never
// promotes an invalid derivative or revalidates derived-field endpoint tokens.
void gpu_rk_retain_restored_fsal_on_retry(Context &ctx);

/* Stable identity for the resolved field/RHS operator.  Runtime uploads that
 * change coefficient buffers invalidate the endpoint explicitly; this hash
 * covers the remaining plan-level switches and revisions used by the token
 * check in accepted-step finalization. */
uint64_t gpu_rk_fsal_operator_signature(const Context &ctx) noexcept;

} // namespace fullmag::fem
