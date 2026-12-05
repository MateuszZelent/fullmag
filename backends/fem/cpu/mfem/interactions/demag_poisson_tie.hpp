#pragma once

#include <cstdint>
#include <string>

namespace mfem {
class Vector;
} // namespace mfem

namespace fullmag::fem {

struct Context;

/*
 * Scalar-potential continuity tie reduction predicate for split MTJ interfaces.
 *
 * Enabled only when magnetostatic demag is active on a mesh carrying
 * scalar_potential_tie_pairs and its disjoint tie map has been constructed.
 * This reduces ONLY the H1 scalar potential phi_m across split coincident
 * facets while keeping magnetization m, exchange, and H_demag recovery uncoupled.
 */
bool demag_scalar_potential_tie_reduction_requested(const Context &ctx);

#if FULLMAG_HAS_MFEM_STACK
bool initialize_demag_tie_poisson_reduction(
    Context &ctx,
    std::string &error);

void destroy_demag_tie_poisson_reduction(Context &ctx);

bool solve_demag_tie_poisson_reduced(
    Context &ctx,
    const mfem::Vector &rhs,
    mfem::Vector *&full_solution,
    uint64_t &solve_wall_time_ns,
    std::string &error);
#endif

} // namespace fullmag::fem
