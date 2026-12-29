#include "fullmag_fem_mtj_interfaces.h"

#include "backend_handle.hpp"
#include "context.hpp"
#include "core/fem_material_runtime.hpp"
#include "core/fem_mesh.hpp"
#include "cpu/mfem/interactions/exchange_bias.hpp"
#include "cpu/mfem/interactions/interfacial_anisotropy.hpp"
#include "cpu/mfem/interactions/interlayer_exchange.hpp"
#include "gpu/cuda/interactions/mtj/interlayer_exchange_kernels.hpp"
#include "gpu/cuda/relaxation/relaxation_state.hpp"

#include <algorithm>
#include <cmath>
#include <cstring>
#include <string>
#include <unordered_set>
#include <vector>

#if FULLMAG_HAS_CUDA_RUNTIME
#include <cuda_runtime.h>
#endif

void fullmag_fem_set_global_error(const std::string &message);
void fullmag_fem_clear_global_error();
void fullmag_fem_set_handle_error(fullmag_fem_backend *handle, const std::string &message);

namespace fullmag::fem {

namespace {

// Only call after a successful change. The retained spin state and exchange
// matrix are still valid, but descent directions, secant information and
// cached observables were computed for a different objective.
void invalidate_mtj_objective_history(Context &ctx) noexcept
{
    auto &cpu = ctx.relaxation;
    cpu.nonlinear_cg_direction.clear();
    cpu.tangent_plane_prev_direction_xyz.clear();
    cpu.cached_current_stats_valid = false;
    cpu.pgbb_accepted_guard.valid = false;
    cpu.accepted_energy_proof = {};
    cpu.use_bb1 = true;
    cpu.reset_consecutive = 0;
    auto &gpu = ctx.gpu_state.device;
    gpu_relax_note_external_state_change(gpu.relaxation);
    gpu.relaxation.nonlinear_cg_direction_valid = false;
    gpu.fields.accepted_observables_valid = false;
    ctx.stepper.workspace.fsal_valid = false;
    gpu.rk.fsal_valid = false;
}

bool gpu_lane_requested(const Context &ctx) noexcept
{
    return ctx.mfem_device.device_info_cache.is_gpu_enabled != 0 ||
        ctx.gpu_state.execution_request == FULLMAG_FEM_GPU_EXECUTION_REQUEST_STRICT_DEVICE;
}

bool gpu_execution_active(const Context &ctx) noexcept
{
    return ctx.gpu_state.device.lifecycle.allocated &&
        (ctx.gpu_state.device.residency.source_of_truth ==
             FULLMAG_FEM_RESIDENCY_DEVICE_SOURCE_OF_TRUTH ||
         gpu_lane_requested(ctx));
}

void write_error_buffer(char *error_buf, uint64_t error_buf_len, const std::string &msg)
{
    if (error_buf == nullptr || error_buf_len == 0u) {
        return;
    }
    const size_t cap = static_cast<size_t>(error_buf_len);
    const size_t copy_len = std::min(msg.size(), cap - 1u);
    if (copy_len > 0u) {
        std::memcpy(error_buf, msg.data(), copy_len);
    }
    error_buf[copy_len] = '\0';
}

fullmag_fem_mesh_desc mesh_desc_from_context(const Context &ctx)
{
    const auto &m = ctx.mesh;
    fullmag_fem_mesh_desc desc{};
    desc.abi_version = FULLMAG_FEM_MESH_DESC_ABI_VERSION;
    desc.struct_size = sizeof(fullmag_fem_mesh_desc);
    desc.nodes_xyz = m.nodes_xyz.empty() ? nullptr : m.nodes_xyz.data();
    desc.nodes_xyz_len = static_cast<uint64_t>(m.nodes_xyz.size());
    desc.cell_types = m.cell_types.empty() ? nullptr : m.cell_types.data();
    desc.cell_types_len = static_cast<uint64_t>(m.cell_types.size());
    desc.cell_offsets = m.cell_offsets.empty() ? nullptr : m.cell_offsets.data();
    desc.cell_offsets_len = static_cast<uint64_t>(m.cell_offsets.size());
    desc.cell_nodes = m.cell_nodes.empty() ? nullptr : m.cell_nodes.data();
    desc.cell_nodes_len = static_cast<uint64_t>(m.cell_nodes.size());
    desc.cell_global_ordinals =
        m.cell_global_ordinals.empty() ? nullptr : m.cell_global_ordinals.data();
    desc.cell_global_ordinals_len = static_cast<uint64_t>(m.cell_global_ordinals.size());
    desc.cell_markers = m.cell_markers.empty() ? nullptr : m.cell_markers.data();
    desc.cell_markers_len = static_cast<uint64_t>(m.cell_markers.size());
    desc.facet_types = m.facet_types.empty() ? nullptr : m.facet_types.data();
    desc.facet_types_len = static_cast<uint64_t>(m.facet_types.size());
    desc.facet_roles = m.facet_roles.empty() ? nullptr : m.facet_roles.data();
    desc.facet_roles_len = static_cast<uint64_t>(m.facet_roles.size());
    desc.facet_offsets = m.facet_offsets.empty() ? nullptr : m.facet_offsets.data();
    desc.facet_offsets_len = static_cast<uint64_t>(m.facet_offsets.size());
    desc.facet_nodes = m.facet_nodes.empty() ? nullptr : m.facet_nodes.data();
    desc.facet_nodes_len = static_cast<uint64_t>(m.facet_nodes.size());
    desc.facet_global_ordinals =
        m.facet_global_ordinals.empty() ? nullptr : m.facet_global_ordinals.data();
    desc.facet_global_ordinals_len = static_cast<uint64_t>(m.facet_global_ordinals.size());
    desc.facet_markers = m.facet_markers.empty() ? nullptr : m.facet_markers.data();
    desc.facet_markers_len = static_cast<uint64_t>(m.facet_markers.size());
    desc.periodic_node_pairs =
        m.periodic_node_pairs.empty() ? nullptr : m.periodic_node_pairs.data();
    desc.periodic_node_pairs_len = static_cast<uint64_t>(m.periodic_node_pairs.size());
    desc.periodic_boundary_pair_markers =
        m.periodic_boundary_pair_markers.empty() ? nullptr : m.periodic_boundary_pair_markers.data();
    desc.periodic_boundary_pair_markers_len =
        static_cast<uint64_t>(m.periodic_boundary_pair_markers.size());
    desc.geometry_edges = m.geometry_edges.empty() ? nullptr : m.geometry_edges.data();
    desc.geometry_edges_len = m.geometry_edges.size();
    desc.geometry_points_m = m.geometry_points_m.empty() ? nullptr : m.geometry_points_m.data();
    desc.geometry_points_m_len = m.geometry_points_m.size();
    return desc;
}

bool validate_split_interface_demag_tie_contract(
    const Context &ctx,
    const fullmag_fem_mixed_body_certificate_v3 *cert,
    std::string &error)
{
    if (!ctx.demag.enabled || cert == nullptr || cert->pair_contact_state == nullptr) {
        return true;
    }
    bool has_split_pair = false;
    for (uint64_t p_idx = 0; p_idx < cert->pair_count; ++p_idx) {
        if (cert->pair_contact_state[p_idx] ==
            FULLMAG_FEM_MIXED_BODY_V3_CONTACT_TOUCHING_SPLIT_INTERFACE) {
            has_split_pair = true;
            break;
        }
    }
    if (!has_split_pair) {
        return true;
    }
#if !FULLMAG_HAS_MFEM_STACK
    error =
        "touching_split_interface with magnetostatic demag requires FULLMAG_HAS_MFEM_STACK=1";
    return false;
#else
    if (gpu_lane_requested(ctx) &&
        (ctx.poisson_demag.gpu_demag_mode != FULLMAG_FEM_GPU_DEMAG_DEVICE_HYPRE_POISSON ||
         !ctx.poisson_demag.gpu_workspace_ready)) {
        error =
            "touching_split_interface scalar-potential tie demag on FEM GPU requires gpu_demag_mode=DEVICE_HYPRE_POISSON and initialized GPU workspace; fallback=none";
        return false;
    }
    if (ctx.demag.realization == FULLMAG_FEM_DEMAG_FREDKIN_KOEHLER) {
        error =
            "touching_split_interface with Fredkin-Koehler FEM/BEM demag is unsupported; use Airbox Poisson";
        return false;
    }
    if (!ctx.poisson_demag.tie_reduced_ready ||
        ctx.mesh.scalar_potential_tie_reduced_node.size() !=
            static_cast<size_t>(ctx.mesh.n_nodes)) {
        error =
            "touching_split_interface with magnetostatic demag requires scalar-potential tie "
            "reduction initialized via fullmag_fem_backend_create_v6_with_mtj_ties_v1";
        return false;
    }
#endif
    if (cert->tie_pair_count == 0u || cert->tie_pairs == nullptr) {
        error = "touching_split_interface certificate is missing scalar_potential_tie_pairs";
        return false;
    }
    for (uint64_t t = 0u; t < cert->tie_pair_count; ++t) {
        const uint32_t u = cert->tie_pairs[2u * t + 0u];
        const uint32_t v = cert->tie_pairs[2u * t + 1u];
        if (u >= ctx.mesh.n_nodes || v >= ctx.mesh.n_nodes ||
            ctx.mesh.scalar_potential_tie_reduced_node[u] !=
                ctx.mesh.scalar_potential_tie_reduced_node[v]) {
            error =
                "touching_split_interface certificate tie_pairs do not match initialized "
                "scalar-potential tie reduction classes";
            return false;
        }
    }
    return true;
}

bool validate_iec_not_touching_conformal(
    const fullmag_fem_mixed_body_certificate_v3 *cert,
    const fullmag_fem_mtj_interlayer_coupling_desc_v1 *iec_terms,
    uint64_t iec_count,
    std::string &error)
{
    if (cert == nullptr || iec_count == 0u || iec_terms == nullptr) {
        return true;
    }
    std::vector<std::unordered_set<uint32_t>> body_nodes(static_cast<size_t>(cert->body_count));
    for (uint64_t b = 0; b < cert->body_count; ++b) {
        const uint64_t begin = cert->body_node_offsets[b];
        const uint64_t end = cert->body_node_offsets[b + 1u];
        for (uint64_t idx = begin; idx < end; ++idx) {
            body_nodes[static_cast<size_t>(b)].insert(cert->body_node_indices[idx]);
        }
    }
    for (uint64_t p_idx = 0; p_idx < cert->pair_count; ++p_idx) {
        if (cert->pair_contact_state[p_idx] !=
            FULLMAG_FEM_MIXED_BODY_V3_CONTACT_TOUCHING_CONFORMAL) {
            continue;
        }
        const uint32_t ba = cert->pair_body_a[p_idx];
        const uint32_t bb = cert->pair_body_b[p_idx];
        if (ba >= cert->body_count || bb >= cert->body_count) {
            continue;
        }
        const auto &nodes_a = body_nodes[ba];
        const auto &nodes_b = body_nodes[bb];
        for (uint64_t t = 0; t < iec_count; ++t) {
            const auto &term = iec_terms[t];
            if (term.minus_nodes == nullptr || term.plus_nodes == nullptr) {
                continue;
            }
            for (uint64_t k = 0; k < term.pair_count; ++k) {
                const uint32_t u0 = term.minus_nodes[k * 3u];
                const uint32_t v0 = term.plus_nodes[k * 3u];
                const bool ab =
                    (nodes_a.count(u0) > 0u && nodes_b.count(v0) > 0u) ||
                    (nodes_b.count(u0) > 0u && nodes_a.count(v0) > 0u);
                if (ab) {
                    error =
                        "RKKY interlayer exchange is forbidden across mixed-body v3 touching_conformal pair";
                    return false;
                }
            }
        }
    }
    return true;
}

bool evaluate_mtj_fields_and_energies_internal(Context &ctx, std::string &error)
{
    if (gpu_lane_requested(ctx) && !ctx.gpu_state.device.lifecycle.allocated) {
        error = "GPU MTJ effective field evaluation requires allocated GPU device state";
        return false;
    }

    if (gpu_execution_active(ctx)) {
#if FULLMAG_HAS_CUDA_RUNTIME
        auto &gpu = ctx.gpu_state.device;
        const int n = static_cast<int>(gpu.lifecycle.node_count);
        cudaStream_t stream = reinterpret_cast<cudaStream_t>(ctx.gpu_state.cuda.compute_stream);
        if (!gpu_mtj_compute_fields(ctx, gpu.magnetization.m, stream, n, error)) {
            return false;
        }
        if (!gpu_mtj_reduce_energies(ctx, stream, n, error)) {
            return false;
        }
        fullmag_fem_mtj_interfaces_state_v1 state{};
        state.prefix.abi_version = FULLMAG_MTJ_ABI_V1;
        state.prefix.struct_version = FULLMAG_MTJ_STRUCT_VERSION_V1;
        state.prefix.struct_size = sizeof(fullmag_fem_mtj_interfaces_state_v1);
        return gpu_mtj_query_state(ctx, state, error);
#else
        error = "GPU MTJ execution requested without CUDA runtime support";
        return false;
#endif
    }

    double energy = 0.0;
    if (ctx.interlayer_exchange.enabled) {
        if (!compute_interlayer_exchange_field(
                ctx,
                ctx.state.m_xyz,
                ctx.interlayer_exchange.h_xyz,
                energy,
                error)) {
            return false;
        }
    } else {
        ctx.interlayer_exchange.energy_joules = 0.0;
        ctx.interlayer_exchange.max_field_apm = 0.0;
    }
    if (ctx.exchange_bias.enabled) {
        if (!compute_exchange_bias_field(
                ctx,
                ctx.state.m_xyz,
                ctx.exchange_bias.h_xyz,
                energy,
                error)) {
            return false;
        }
    } else {
        ctx.exchange_bias.energy_joules = 0.0;
        ctx.exchange_bias.max_field_apm = 0.0;
    }
    if (ctx.interfacial_anisotropy.enabled) {
        if (!compute_interfacial_anisotropy_field(
                ctx,
                ctx.state.m_xyz,
                ctx.interfacial_anisotropy.h_xyz,
                energy,
                error)) {
            return false;
        }
    } else {
        ctx.interfacial_anisotropy.energy_joules = 0.0;
        ctx.interfacial_anisotropy.max_field_apm = 0.0;
    }
    return true;
}

} // namespace

bool gpu_mtj_any_enabled(const Context &ctx) noexcept
{
    return gpu_mtj_any_enabled_flags(
        ctx.interlayer_exchange.enabled,
        ctx.exchange_bias.enabled,
        ctx.interfacial_anisotropy.enabled);
}

bool gpu_mtj_any_variational_active(const Context &ctx) noexcept
{
    return ctx.interlayer_exchange.enabled ||
        ctx.exchange_bias.enabled ||
        (ctx.interfacial_anisotropy.enabled &&
         !ctx.interfacial_anisotropy.m_dependent_nonvariational);
}

size_t gpu_mtj_direct_energy_term_count(const Context &ctx) noexcept
{
    size_t count = 0;
    if (ctx.interlayer_exchange.enabled) {
        count += ctx.interlayer_exchange.facet_pairs.size() * 16u;
    }
    if (ctx.exchange_bias.enabled) {
        count += ctx.exchange_bias.facets.size() * 8u;
    }
    if (ctx.interfacial_anisotropy.enabled &&
        !ctx.interfacial_anisotropy.m_dependent_nonvariational) {
        count += ctx.interfacial_anisotropy.facets.size() * 8u;
    }
    return count;
}

bool gpu_mtj_has_nonzero_vcma(const Context &ctx) noexcept
{
    if (!ctx.interfacial_anisotropy.enabled) {
        return false;
    }
    for (const auto &facet : ctx.interfacial_anisotropy.facets) {
        if (facet.xi_over_t_j_per_vm2 != 0.0) {
            return true;
        }
    }
    return false;
}

bool gpu_mtj_host_only_voltage_blocks_gpu(const Context &ctx) noexcept
{
    if (!gpu_mtj_has_nonzero_vcma(ctx)) {
        return false;
    }
    const auto &view = ctx.interfacial_anisotropy.barrier_voltage_view;
    return view.host_delta_phi != nullptr && view.device_delta_phi == nullptr;
}

uint64_t gpu_mtj_interfaces_signature(const Context &ctx) noexcept
{
    uint64_t seed = 0x71d67fffad92c3e1ULL;
    seed = gpu_mtj_mix_u64(seed, ctx.interlayer_exchange.enabled ? 1u : 0u);
    seed = gpu_mtj_mix_u64(seed, ctx.interlayer_exchange.config_revision);
    seed = gpu_mtj_mix_u64(seed, ctx.interlayer_exchange.coefficient_fingerprint);
    seed = gpu_mtj_mix_u64(seed, ctx.interlayer_exchange.facet_pairs.size());
    seed = gpu_mtj_mix_u64(seed, ctx.exchange_bias.enabled ? 1u : 0u);
    seed = gpu_mtj_mix_u64(seed, ctx.exchange_bias.config_revision);
    seed = gpu_mtj_mix_u64(seed, ctx.exchange_bias.facets.size());
    seed = gpu_mtj_mix_u64(seed, ctx.interfacial_anisotropy.enabled ? 1u : 0u);
    seed = gpu_mtj_mix_u64(seed, ctx.interfacial_anisotropy.config_revision);
    seed = gpu_mtj_mix_u64(
        seed, ctx.interfacial_anisotropy.m_dependent_nonvariational ? 1u : 0u);
    seed = gpu_mtj_mix_u64(seed, ctx.interfacial_anisotropy.facets.size());
    seed = gpu_mtj_mix_u64(
        seed, ctx.interfacial_anisotropy.barrier_voltage_view.revision);
    seed = gpu_mtj_mix_u64(
        seed,
        reinterpret_cast<uint64_t>(
            ctx.interfacial_anisotropy.barrier_voltage_view.device_delta_phi));
    seed = gpu_mtj_mix_u64(
        seed,
        reinterpret_cast<uint64_t>(
            ctx.interfacial_anisotropy.barrier_voltage_view.host_delta_phi));
    return seed;
}

#if !FULLMAG_HAS_CUDA_RUNTIME
bool gpu_mtj_upload_interfaces(Context &ctx, std::string &error)
{
    ctx.interlayer_exchange.gpu.reset();
    ctx.exchange_bias.gpu.reset();
    ctx.interfacial_anisotropy.gpu.reset();
    if (!gpu_mtj_any_enabled(ctx)) {
        return true;
    }
    error = "GPU MTJ upload requested without FULLMAG_HAS_CUDA_RUNTIME=1";
    return false;
}
#endif

} // namespace fullmag::fem

extern "C" {

int fullmag_fem_validate_mixed_body_certificate_v3(
    const fullmag_fem_mesh_desc *mesh,
    const fullmag_fem_mixed_body_certificate_v3 *certificate,
    char *error_buf,
    uint64_t error_buf_len)
{
    fullmag_fem_clear_global_error();
    if (mesh == nullptr) {
        const std::string err =
            "fullmag_fem_validate_mixed_body_certificate_v3 received null mesh";
        fullmag::fem::write_error_buffer(error_buf, error_buf_len, err);
        fullmag_fem_set_global_error(err);
        return FULLMAG_FEM_ERR_INVALID;
    }
    std::string error;
    if (!fullmag::fem::validate_mixed_body_certificate_v3(*mesh, certificate, error)) {
        fullmag::fem::write_error_buffer(error_buf, error_buf_len, error);
        fullmag_fem_set_global_error(error);
        return FULLMAG_FEM_ERR_INVALID;
    }
    fullmag::fem::write_error_buffer(error_buf, error_buf_len, std::string());
    return FULLMAG_FEM_OK;
}

static int configure_mtj_interfaces_impl(
    fullmag_fem_backend *handle,
    const fullmag_fem_mtj_interfaces_config_v1 *config,
    uint64_t iec_quadrature_count,
    const double *iec_j1_j_per_m2,
    const double *iec_j2_j_per_m2)
{
    if (fullmag::fem::reject_unqualified_mapped_operation(handle, __func__)) {
        return FULLMAG_FEM_ERR_UNAVAILABLE;
    }
    if (handle == nullptr) {
        fullmag_fem_set_global_error("fullmag_fem_mtj_configure_interfaces_v1 received null handle");
        return FULLMAG_FEM_ERR_INVALID;
    }
    handle->last_error.clear();
    fullmag_fem_clear_global_error();
    if (config == nullptr) {
        const std::string err = "fullmag_fem_mtj_configure_interfaces_v1 received null config";
        fullmag_fem_set_handle_error(handle, err);
        return FULLMAG_FEM_ERR_INVALID;
    }
    std::string prefix_error;
    if (!fullmag::fem::validate_mtj_abi_prefix_v1(
            config->prefix,
            FULLMAG_FEM_MTJ_INTERFACES_CONFIG_V1_MIN_SIZE_V1,
            FULLMAG_MTJ_KNOWN_FEATURES_V1,
            "fullmag_fem_mtj_interfaces_config_v1",
            prefix_error)) {
        fullmag_fem_set_handle_error(handle, prefix_error);
        return FULLMAG_FEM_ERR_INVALID;
    }

    auto &ctx = handle->context;
    std::string error;

    if (config->iec_count > 0u && config->iec_terms == nullptr) {
        fullmag_fem_set_handle_error(handle, "IEC terms pointer is required");
        return FULLMAG_FEM_ERR_INVALID;
    }
    const bool any_terms_requested =
        config->iec_count > 0u || config->eb_count > 0u || config->ipma_count > 0u;
    if (ctx.base_plan.fe_order == 2u && any_terms_requested) {
        fullmag_fem_set_handle_error(handle, "P2 magnetization does not support MTJ interfaces");
        return FULLMAG_FEM_ERR_UNAVAILABLE;
    }
    if (any_terms_requested && config->mixed_certificate_v3 == nullptr) {
        const std::string err =
            "fullmag_fem_mtj_configure_interfaces_v1 requires non-null mixed_certificate_v3 when MTJ interface terms are configured";
        fullmag_fem_set_handle_error(handle, err);
        return FULLMAG_FEM_ERR_INVALID;
    }

    if (config->mixed_certificate_v3 != nullptr) {
        const auto mesh_desc = fullmag::fem::mesh_desc_from_context(ctx);
        if (!fullmag::fem::validate_mixed_body_certificate_v3(
                mesh_desc, config->mixed_certificate_v3, error)) {
            fullmag_fem_set_handle_error(handle, error);
            return FULLMAG_FEM_ERR_INVALID;
        }
        if (!fullmag::fem::validate_split_interface_demag_tie_contract(
                ctx, config->mixed_certificate_v3, error)) {
            fullmag_fem_set_handle_error(handle, error);
            return FULLMAG_FEM_ERR_INVALID;
        }
    }

    std::vector<double> ms_weighted_node_volumes;
    if (!fullmag::fem::compute_ms_weighted_nodal_mass(ctx, ms_weighted_node_volumes, error)) {
        fullmag_fem_set_handle_error(handle, error);
        return FULLMAG_FEM_ERR_INTERNAL;
    }

    // Snapshot previous MTJ state so any validation, upload, or evaluation failure
    // leaves existing MTJ fields, scalars, and GPU handles completely intact.
    const auto prev_iec = ctx.interlayer_exchange;
    const auto prev_eb = ctx.exchange_bias;
    const auto prev_ipma = ctx.interfacial_anisotropy;
    const auto prev_h_iec = ctx.gpu_state.device.fields.h_iec;
    const auto prev_h_eb = ctx.gpu_state.device.fields.h_eb;
    const auto prev_h_ipma = ctx.gpu_state.device.fields.h_ipma;
    const auto prev_relax = ctx.gpu_state.device.relaxation;
    const bool prev_cpu_fsal = ctx.stepper.workspace.fsal_valid;
    const bool prev_gpu_fsal = ctx.gpu_state.device.rk.fsal_valid;
    bool committed = false;
    struct AtomicRollbackGuard {
        fullmag::fem::Context &ctx;
        const decltype(prev_iec) &prev_iec;
        const decltype(prev_eb) &prev_eb;
        const decltype(prev_ipma) &prev_ipma;
        const decltype(prev_h_iec) &prev_h_iec;
        const decltype(prev_h_eb) &prev_h_eb;
        const decltype(prev_h_ipma) &prev_h_ipma;
        const decltype(prev_relax) &prev_relax;
        bool prev_cpu_fsal;
        bool prev_gpu_fsal;
        bool &committed;
        ~AtomicRollbackGuard()
        {
            if (!committed) {
                ctx.interlayer_exchange = prev_iec;
                ctx.exchange_bias = prev_eb;
                ctx.interfacial_anisotropy = prev_ipma;
                ctx.gpu_state.device.fields.h_iec = prev_h_iec;
                ctx.gpu_state.device.fields.h_eb = prev_h_eb;
                ctx.gpu_state.device.fields.h_ipma = prev_h_ipma;
                ctx.gpu_state.device.relaxation = prev_relax;
                ctx.stepper.workspace.fsal_valid = prev_cpu_fsal;
                ctx.gpu_state.device.rk.fsal_valid = prev_gpu_fsal;
            }
        }
    } rollback_guard{
        ctx,
        prev_iec,
        prev_eb,
        prev_ipma,
        prev_h_iec,
        prev_h_eb,
        prev_h_ipma,
        prev_relax,
        prev_cpu_fsal,
        prev_gpu_fsal,
        committed,
    };
    (void)rollback_guard;

    if (!fullmag::fem::configure_interlayer_exchange(
            ctx, config->iec_terms, config->iec_count, ms_weighted_node_volumes, error,
            iec_quadrature_count, iec_j1_j_per_m2, iec_j2_j_per_m2) ||
        !fullmag::fem::validate_iec_not_touching_conformal(
            config->mixed_certificate_v3, config->iec_terms, config->iec_count, error) ||
        !fullmag::fem::configure_exchange_bias(
            ctx, config->eb_terms, config->eb_count, ms_weighted_node_volumes, error) ||
        !fullmag::fem::configure_interfacial_anisotropy(
            ctx,
            config->ipma_terms,
            config->ipma_count,
            ms_weighted_node_volumes,
            config->barrier_voltage_view,
            error)) {
        fullmag_fem_set_handle_error(handle, error);
        return FULLMAG_FEM_ERR_INVALID;
    }

    const bool gpu_req = fullmag::fem::gpu_lane_requested(ctx);
    if (gpu_req && fullmag::fem::gpu_mtj_any_enabled(ctx)) {
#if !FULLMAG_HAS_CUDA_RUNTIME
        const std::string err =
            "GPU MTJ interfaces requested but fullmag_fem was built without CUDA runtime support";
        fullmag_fem_set_handle_error(handle, err);
        return FULLMAG_FEM_ERR_UNAVAILABLE;
#else
        if (!ctx.gpu_state.device.lifecycle.allocated) {
            const std::string err =
                "GPU MTJ interfaces requested without allocated GPU device state (no silent CPU fallback)";
            fullmag_fem_set_handle_error(handle, err);
            return FULLMAG_FEM_ERR_UNAVAILABLE;
        }
#endif
    }

    if (ctx.gpu_state.device.lifecycle.allocated) {
        if (fullmag::fem::gpu_mtj_host_only_voltage_blocks_gpu(ctx)) {
            const std::string err =
                "GPU interfacial anisotropy with dynamic BarrierVoltageView requires device_delta_phi_per_facet (zero warm host->device transfers)";
            fullmag_fem_set_handle_error(handle, err);
            return FULLMAG_FEM_ERR_UNAVAILABLE;
        }
        if (!fullmag::fem::gpu_mtj_upload_interfaces(ctx, error)) {
            fullmag_fem_set_handle_error(handle, error);
            return FULLMAG_FEM_ERR_INTERNAL;
        }
    }

    if (config->refresh_effective_fields != 0) {
        if (!fullmag::fem::evaluate_mtj_fields_and_energies_internal(ctx, error)) {
            fullmag_fem_set_handle_error(handle, error);
            return FULLMAG_FEM_ERR_UNAVAILABLE;
        }
    }
    fullmag::fem::invalidate_mtj_objective_history(ctx);
    committed = true;
    return FULLMAG_FEM_OK;
}

int fullmag_fem_mtj_configure_interfaces_v1(
    fullmag_fem_backend *handle,
    const fullmag_fem_mtj_interfaces_config_v1 *config)
{
    return configure_mtj_interfaces_impl(handle, config, 0u, nullptr, nullptr);
}

int fullmag_fem_mtj_configure_interfaces_v2(
    fullmag_fem_backend *handle,
    const fullmag_fem_mtj_interfaces_config_v1 *config,
    uint64_t iec_quadrature_count,
    const double *iec_j1_j_per_m2,
    const double *iec_j2_j_per_m2)
{
    if (handle == nullptr) {
        fullmag_fem_set_global_error("fullmag_fem_mtj_configure_interfaces_v2 received null handle");
        return FULLMAG_FEM_ERR_INVALID;
    }
    if (iec_quadrature_count == 0u || iec_j1_j_per_m2 == nullptr || iec_j2_j_per_m2 == nullptr) {
        fullmag_fem_set_handle_error(handle, "IEC quadrature arrays and nonzero count are required");
        return FULLMAG_FEM_ERR_INVALID;
    }
    return configure_mtj_interfaces_impl(
        handle, config, iec_quadrature_count, iec_j1_j_per_m2, iec_j2_j_per_m2);
}

int fullmag_fem_mtj_set_barrier_voltage_view_v1(
    fullmag_fem_backend *handle,
    const fullmag_fem_mtj_barrier_voltage_view_v1 *view)
{
    if (handle == nullptr) {
        fullmag_fem_set_global_error(
            "fullmag_fem_mtj_set_barrier_voltage_view_v1 received null handle");
        return FULLMAG_FEM_ERR_INVALID;
    }
    handle->last_error.clear();
    fullmag_fem_clear_global_error();

    auto &ctx = handle->context;
    const auto prev_view = ctx.interfacial_anisotropy.barrier_voltage_view;
    const bool prev_nonvar = ctx.interfacial_anisotropy.m_dependent_nonvariational;
    std::string error;
    if (!fullmag::fem::set_interfacial_anisotropy_barrier_voltage_view(ctx, view, error)) {
        ctx.interfacial_anisotropy.barrier_voltage_view = prev_view;
        ctx.interfacial_anisotropy.m_dependent_nonvariational = prev_nonvar;
        fullmag_fem_set_handle_error(handle, error);
        return FULLMAG_FEM_ERR_INVALID;
    }
    if ((fullmag::fem::gpu_lane_requested(ctx) || ctx.gpu_state.device.lifecycle.allocated) &&
        fullmag::fem::gpu_mtj_host_only_voltage_blocks_gpu(ctx)) {
        ctx.interfacial_anisotropy.barrier_voltage_view = prev_view;
        ctx.interfacial_anisotropy.m_dependent_nonvariational = prev_nonvar;
        const std::string err =
            "GPU BarrierVoltageView update with dynamic VCMA requires device_delta_phi_per_facet (zero warm host->device transfers)";
        fullmag_fem_set_handle_error(handle, err);
        return FULLMAG_FEM_ERR_UNAVAILABLE;
    }
    fullmag::fem::invalidate_mtj_objective_history(ctx);
    return FULLMAG_FEM_OK;
}

int fullmag_fem_mtj_query_interfaces_state_v1(
    fullmag_fem_backend *handle,
    fullmag_fem_mtj_interfaces_state_v1 *out_state)
{
    if (handle == nullptr || out_state == nullptr) {
        fullmag_fem_set_global_error(
            "fullmag_fem_mtj_query_interfaces_state_v1 received null handle or out_state");
        if (handle != nullptr) {
            fullmag_fem_set_handle_error(
                handle, "fullmag_fem_mtj_query_interfaces_state_v1 received null out_state");
        }
        return FULLMAG_FEM_ERR_INVALID;
    }
    handle->last_error.clear();
    fullmag_fem_clear_global_error();
    std::string prefix_error;
    if (!fullmag::fem::validate_mtj_abi_prefix_v1(
            out_state->prefix,
            FULLMAG_FEM_MTJ_INTERFACES_STATE_V1_MIN_SIZE_V1,
            FULLMAG_MTJ_KNOWN_FEATURES_V1,
            "fullmag_fem_mtj_query_interfaces_state_v1",
            prefix_error)) {
        fullmag_fem_set_handle_error(handle, prefix_error);
        return FULLMAG_FEM_ERR_INVALID;
    }

    auto &ctx = handle->context;
    if (fullmag::fem::gpu_lane_requested(ctx) &&
        fullmag::fem::gpu_mtj_any_enabled(ctx) &&
        !ctx.gpu_state.device.lifecycle.allocated) {
        const std::string err =
            "GPU MTJ query requires allocated GPU device state";
        fullmag_fem_set_handle_error(handle, err);
        return FULLMAG_FEM_ERR_UNAVAILABLE;
    }

    if (fullmag::fem::gpu_execution_active(ctx)) {
#if FULLMAG_HAS_CUDA_RUNTIME
        std::string error;
        if (!fullmag::fem::gpu_mtj_query_state(ctx, *out_state, error)) {
            fullmag_fem_set_handle_error(handle, error);
            return FULLMAG_FEM_ERR_INTERNAL;
        }
        return FULLMAG_FEM_OK;
#else
        const std::string err =
            "GPU MTJ query requested without CUDA runtime support";
        fullmag_fem_set_handle_error(handle, err);
        return FULLMAG_FEM_ERR_UNAVAILABLE;
#endif
    }

    out_state->iec_enabled = ctx.interlayer_exchange.enabled ? 1 : 0;
    out_state->eb_enabled = ctx.exchange_bias.enabled ? 1 : 0;
    out_state->ipma_enabled = ctx.interfacial_anisotropy.enabled ? 1 : 0;
    out_state->ipma_m_dependent_nonvariational =
        (ctx.interfacial_anisotropy.enabled &&
         ctx.interfacial_anisotropy.m_dependent_nonvariational)
            ? 1
            : 0;
    out_state->gpu_ready = ctx.gpu_state.device.lifecycle.allocated ? 1 : 0;
    out_state->reserved = 0u;
    out_state->iec_pair_count =
        static_cast<uint64_t>(ctx.interlayer_exchange.facet_pairs.size());
    out_state->eb_facet_count = static_cast<uint64_t>(ctx.exchange_bias.facets.size());
    out_state->ipma_facet_count =
        static_cast<uint64_t>(ctx.interfacial_anisotropy.facets.size());
    out_state->iec_energy_j = ctx.interlayer_exchange.energy_joules;
    out_state->eb_energy_j = ctx.exchange_bias.energy_joules;
    out_state->ipma_energy_j = ctx.interfacial_anisotropy.energy_joules;
    out_state->variational_energy_j =
        (ctx.interlayer_exchange.enabled ? ctx.interlayer_exchange.energy_joules : 0.0) +
        (ctx.exchange_bias.enabled ? ctx.exchange_bias.energy_joules : 0.0) +
        ((ctx.interfacial_anisotropy.enabled &&
          !ctx.interfacial_anisotropy.m_dependent_nonvariational)
             ? ctx.interfacial_anisotropy.energy_joules
             : 0.0);
    out_state->max_iec_field_apm = ctx.interlayer_exchange.max_field_apm;
    out_state->max_eb_field_apm = ctx.exchange_bias.max_field_apm;
    out_state->max_ipma_field_apm = ctx.interfacial_anisotropy.max_field_apm;
    return FULLMAG_FEM_OK;
}

int fullmag_fem_mtj_compute_effective_fields_v1(fullmag_fem_backend *handle)
{
    if (handle == nullptr) {
        fullmag_fem_set_global_error(
            "fullmag_fem_mtj_compute_effective_fields_v1 received null handle");
        return FULLMAG_FEM_ERR_INVALID;
    }
    handle->last_error.clear();
    fullmag_fem_clear_global_error();

    std::string error;
    if (!fullmag::fem::evaluate_mtj_fields_and_energies_internal(handle->context, error)) {
        const int code = fullmag::fem::gpu_lane_requested(handle->context)
            ? FULLMAG_FEM_ERR_UNAVAILABLE
            : FULLMAG_FEM_ERR_INVALID;
        fullmag_fem_set_handle_error(handle, error);
        return code;
    }
    return FULLMAG_FEM_OK;
}

} // extern "C"
