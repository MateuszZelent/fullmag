#pragma once

#include <cstddef>
#include <cstdint>
#include <vector>

namespace fullmag::fem {

struct Context;

/*
 * Precomputed static nodal CSR gradient stencil for CPU Zhang-Li CIP STT.
 * Built once per geometry/mask/Ms configuration and reused across RK stages
 * to avoid per-stage tetrahedral Jacobian recomputation and element scatter.
 */
struct ZhangLiSttStencilCache {
    bool valid = false;
    std::size_t n_nodes = 0;
    std::size_t n_elements = 0;
    const double *nodes_xyz_ptr = nullptr;
    std::size_t nodes_xyz_len = 0;
    const uint32_t *cell_nodes_ptr = nullptr;
    std::size_t cell_nodes_len = 0;
    const uint8_t *mag_elem_mask_ptr = nullptr;
    std::size_t mag_elem_mask_len = 0;
    const uint8_t *active_elem_mask_ptr = nullptr;
    std::size_t active_elem_mask_len = 0;
    const double *ms_field_ptr = nullptr;
    std::size_t ms_field_len = 0;
    double uniform_ms = 0.0;
    double first_coord_x = 0.0;
    double last_coord_z = 0.0;
    uint8_t first_active_mask = 0;
    uint8_t last_active_mask = 0;
    double first_ms = 0.0;
    double last_ms = 0.0;
    uint64_t cache_builds = 0;
    std::vector<uint32_t> row_offsets;
    std::vector<uint32_t> col_indices;
    std::vector<double> grad_x;
    std::vector<double> grad_y;
    std::vector<double> grad_z;
};

/*
 * Reusable Zhang-Li CIP scratch buffers.
 *
 * The torque projection first accumulates an element-weighted nodal RHS and
 * normalizes it by nodal weights before adding it to the caller's LLG RHS.
 * Keeping both arrays and the precomputed nodal CSR stencil here avoids
 * hot-path allocations, per-stage Jacobian recomputation, and scaling of
 * pre-existing RHS terms.
 */
struct ZhangLiSttWorkspace {
    std::vector<double> rhs_xyz;
    std::vector<double> node_weight;
    ZhangLiSttStencilCache stencil;
};

void prepare_zhang_li_stt_workspace(
    ZhangLiSttWorkspace &workspace,
    std::size_t dof_len,
    std::size_t n_nodes);

/*
 * Add Zhang-Li CIP spin-transfer torque directly to the LLG RHS.
 *
 * This module owns the current-in-plane torque contribution in dm/dt units. It
 * estimates one P1 tetrahedral gradient of reduced magnetization per magnetic
 * element, projects the element torque back to nodes with lumped P1 weights,
 * and applies the configured current-density vector, spin-polarization degree,
 * non-adiabatic beta, and Ms overrides. It does not own Slonczewski CPP torque, aggregate family dispatch, plan import, or effective-field composition.
 */
void add_zhang_li_stt_rhs_aos(
    const Context &ctx,
    const std::vector<double> &m_xyz,
    std::vector<double> &rhs_xyz);

void add_zhang_li_stt_rhs_aos(
    const Context &ctx,
    const std::vector<double> &m_xyz,
    std::vector<double> &rhs_xyz,
    ZhangLiSttWorkspace &workspace);

} // namespace fullmag::fem
