/*
 * CUDA mapped-exchange qualification. The MFEM assembly owns integration
 * and control numbering. This device operator consumes its V, W and S only.
 * It never changes the selected backend or enables a GPU solve.
 */
#include "gpu/cuda/exchange/mapped_exchange.hpp"

#if FULLMAG_HAS_MFEM_STACK && FULLMAG_HAS_CUDA_RUNTIME

#include "context.hpp"
#include "core/fem_material_runtime.hpp"
#include "fem_common.hpp"
#include "cpu/mfem/interactions/exchange_legacy_gpu_upload.hpp"
#include "cpu/mfem/interactions/operator_dependency.hpp"
#include "cpu/mfem/runtime/mfem_mesh_builder.hpp"
#include "gpu/cuda/exchange/exchange_kernels.hpp"
#include "gpu/cuda/integrators/rk/rk_exchange_dispatch.hpp"
#include "gpu/cuda/interactions/zeeman/zeeman_kernels.hpp"
#include "gpu/cuda/reductions/reduction_kernels.hpp"
#include "gpu/cuda/reductions/reduction_workspace_memory.hpp"
#include "gpu/cuda/state/device_memory.hpp"
#include "gpu/cuda/state/magnetization_memory.hpp"
#include "gpu/cuda/state/magnetization_transfer.hpp"
#include "gpu/cuda/transfer/component_transfer.hpp"

#include <cuda_runtime.h>
#include <mfem.hpp>

#include <algorithm>
#include <cmath>
#include <limits>

namespace fullmag::fem {
namespace {

bool cuda_ok(cudaError_t result, const char *label, std::string &error)
{
    if (result == cudaSuccess) return true;
    error = std::string(label) + ": " + cudaGetErrorString(result);
    return false;
}

bool mapped_measures(const Context &ctx, std::vector<double> &moments,
                     std::vector<double> &effective_ms, std::string &error)
{
    const auto &mesh = ctx.mesh;
    const auto &assembly = ctx.mfem_context;
    const auto &exchange = ctx.exchange.mfem;
    const auto &material = ctx.material_fields;
    const auto &volumes = ctx.integration_weights.mfem_lumped_mass;
    const auto order = ctx.base_plan.fe_order;
    const std::size_t n = mesh.magnetization_dof_count();
    if (ctx.base_plan.precision != FULLMAG_FEM_PRECISION_DOUBLE ||
        (order != 1 && order != 2) || !n ||
        n > static_cast<std::size_t>(std::numeric_limits<int>::max() - 255) ||
        mesh.geometry_edges.empty() || mesh.geometry_points_m.empty() ||
        !mesh.periodic_reduced_node.empty() || !mesh.periodic_node_pairs.empty() ||
        !mesh.periodic_representative_nodes.empty() ||
        !mesh.periodic_boundary_pair_markers.empty() || mesh.periodic_reduced_node_count ||
        !mesh.scalar_potential_tie_pairs.empty() ||
        !ctx.exchange.enabled || exchange.use_consistent_mass ||
        !assembly.ready || !assembly.mesh || !assembly.mesh->GetNodes() ||
        !assembly.fes || assembly.fes->GetMesh() != assembly.mesh ||
        assembly.fes->GetNDofs() != static_cast<int>(n) ||
        !exchange.exchange_form || !exchange.operator_lifecycle.setup_complete ||
        !ctx.gpu_state.legacy_exchange.legacy_sparse_metadata_ready ||
        mesh.magnetic_node_mask.size() != n || volumes.size() != n ||
        mesh.node_volumes != volumes || mesh.magnetic_element_mask.size() != mesh.n_elements) {
        error = "CUDA mapped exchange requires a complete nonperiodic lumped FP64 assembly";
        return false;
    }
    if (make_exchange_operator_dependency_key(ctx, *assembly.mesh, mfem::Device::IsEnabled()) !=
        exchange.operator_lifecycle.active_key) {
        error = "CUDA mapped exchange assembly is stale";
        return false;
    }
    if (!verify_mfem_magnetization_ordering(mesh, *assembly.fes, order, error)) return false;

    const auto &ms = material.Ms_element_field;
    const auto &a = material.A_element_field;
    const auto positive = [](double x) { return x > 0. && std::isfinite(x); };
    if (material.allow_zero_ms || material.has_exchange_stiffness_perp ||
        !material.A_perp_field.empty() || !material.Ms_field.empty() || !material.A_field.empty() ||
        !ctx.zeeman.regional_drives.empty() || ctx.zeeman.h_ext_xyz.size() != 3*n) {
        error = "CUDA mapped exchange requires scalar or DG0 materials and a uniform external field";
        return false;
    }
    if (ms.empty() && a.empty()) {
        if (material.runtime || !positive(material.material.saturation_magnetisation) ||
            !positive(material.material.exchange_stiffness)) {
            error = "Invalid uniform CUDA mapped exchange material";
            return false;
        }
    } else {
        if (!material.runtime || !material.runtime->has_elementwise_ms() ||
            ms.size() != mesh.n_elements || a.size() != ms.size() ||
            ms != material.runtime->realization().ms_values() ||
            a != material.runtime->realization().a_values()) {
            error = "CUDA mapped exchange requires paired DG0 coefficients from the assembly";
            return false;
        }
        for (std::size_t e = 0; e < ms.size(); ++e) {
            if (mesh.magnetic_element_mask[e] ? (!positive(ms[e]) || !positive(a[e]))
                                             : (ms[e] != 0. || a[e] != 0.)) {
                error = "CUDA mapped DG0 coefficients must be positive in magnets and zero in air";
                return false;
            }
        }
    }
    if (!compute_ms_weighted_nodal_mass(ctx, moments, error)) return false;
    if (moments.size() != n) {
        error = "Incomplete CUDA mapped magnetic moments";
        return false;
    }
    effective_ms.assign(n, 0.);
    for (std::size_t i = 0; i < n; ++i) {
        for (int j = 0; j < 3; ++j) {
            const double h = ctx.zeeman.has_external_field ? ctx.zeeman.external_field_am[j] : 0.;
            if (!std::isfinite(h) || ctx.zeeman.h_ext_xyz[3*i+j] != h) {
                error = "CUDA mapped Zeeman field is not the selected uniform field";
                return false;
            }
        }
        const double v = volumes[i], w = moments[i];
        if (mesh.magnetic_node_mask[i] == 0 ? (v != 0. || w != 0.)
                                            : (!positive(v) || !positive(w) ||
                                               !positive(1./v) || !positive(w/v) ||
                                               !positive(2./(kMu0*(w/v))))) {
            error = "Invalid mapped V or W at control " + std::to_string(i);
            return false;
        }
        // The existing exchange and Zeeman kernels use Ms_eff * V = W.
        // Cellwise A is already in S and must never be averaged here.
        if (mesh.magnetic_node_mask[i]) effective_ms[i] = w/v;
    }
    return true;
}

bool initialize_buffers(FemGpuState &gpu, const Context &ctx,
                        const std::vector<double> &moments, const std::vector<double> &effective_ms,
                        TransferAudit &audit, std::string &error)
{
    auto &life = gpu.lifecycle;
    auto &bytes = life.device_bytes;
    const auto n = moments.size();
    life.node_count = n;
    life.dof_len = 3*n;
    life.initialized = true;
    if (!gpu_magnetization_allocate(gpu.magnetization, n, bytes, error) ||
        !gpu_device_allocate_component(gpu.fields.h_ex, n, bytes, error) ||
        !gpu_device_allocate_component(gpu.fields.h_ext, n, bytes, error) ||
        !gpu_device_allocate_double(gpu.materials.ms, n, bytes, error) ||
        !gpu_device_allocate_double(gpu.mesh_metrics.ms_weighted_node_volumes, n, bytes, error) ||
        !gpu_device_allocate_u8(gpu.mesh_regions.magnetic_node_mask, n, bytes, error) ||
        !gpu_reduction_workspace_allocate(gpu.reductions, n, bytes, life.reduction_workspace_bytes, error)) {
        return false;
    }
    if (!gpu.reductions.temp_storage || !gpu.reductions.temp_storage_bytes) {
        error = "Missing CUDA reduction scratch for mapped energies";
        return false;
    }
    life.allocated = true;
    gpu.materials.node_count = gpu.mesh_regions.node_count = n;
    const auto copy = [&](void *dst, const void *src, std::size_t length, const char *label) {
        if (!cuda_ok(cudaMemcpy(dst, src, length, cudaMemcpyHostToDevice), label, error)) return false;
        record_host_to_device(audit, length);
        return true;
    };
    return copy(gpu.materials.ms, effective_ms.data(), n*sizeof(double), "upload mapped W/V") &&
        copy(gpu.mesh_regions.magnetic_node_mask, ctx.mesh.magnetic_node_mask.data(),
             n*sizeof(uint8_t), "upload mapped magnetic mask") &&
        gpu_component_upload_aos(life, gpu.fields.h_ext, ctx.zeeman.h_ext_xyz.data(),
                                 life.dof_len, "uniform external field", audit, error) &&
        gpu_state_upload_ms_weighted_node_volumes(gpu, moments.data(), n, audit, error) &&
        upload_mapped_exchange_csr(ctx, gpu, audit, error);
}

} // namespace

MappedGpuExchange::~MappedGpuExchange()
{
    gpu_state_destroy(gpu_);
}

bool MappedGpuExchange::prepare(const Context &ctx, std::string &error)
{
    ready_ = input_ready_ = applied_ = false;
    gpu_state_destroy(gpu_);
    std::vector<double> moments, effective_ms;
    if (!mapped_measures(ctx, moments, effective_ms, error)) return false;
    if (!initialize_buffers(gpu_, ctx, moments, effective_ms, audit_, error)) {
        gpu_state_destroy(gpu_);
        return false;
    }
    ready_ = true;
    return true;
}

bool MappedGpuExchange::upload_input(const std::vector<double> &xyz, std::string &error)
{
    applied_ = input_ready_ = false;
    if (!ready_ || xyz.size() != gpu_.lifecycle.dof_len ||
        !std::all_of(xyz.begin(), xyz.end(), [](double v) { return std::isfinite(v); })) {
        error = "Mapped exchange requires a prepared operator and one finite vector per control";
        return false;
    }
    input_ready_ = gpu_magnetization_upload_aos(
        gpu_.lifecycle, gpu_.magnetization, xyz.data(), xyz.size(), audit_, error);
    return input_ready_;
}

bool MappedGpuExchange::apply(std::string &error)
{
    applied_ = false;
    if (!input_ready_) {
        error = "Missing mapped CUDA operator or magnetization";
        return false;
    }
    TransferAuditScope scope(audit_, TransferAuditScopeKind::HotLoop);
    const auto &m = gpu_.magnetization.m;
    if (!gpu_rk_compute_legacy_sparse_exchange(gpu_, m, nullptr, error)) return false;

    const auto &csr = gpu_.legacy_exchange;
    auto &r = gpu_.reductions;
    const int n = static_cast<int>(gpu_.lifecycle.node_count);
    const int blocks = (n + 255)/256;
    const auto reduce = [&](int slot) {
        if (!cuda_ok(cudaPeekAtLastError(), "mapped energy blocks", error)) return false;
        std::size_t bytes = r.temp_storage_bytes;
        fullmag_cuda_device_sum(r.scalar_workspace, blocks, r.scalar_result + slot,
                                r.temp_storage, bytes);
        return cuda_ok(cudaPeekAtLastError(), "mapped energy sum", error);
    };
    fullmag_cuda_legacy_sparse_exchange_energy_blocks(
        csr.csr_row_offsets, csr.csr_col_indices, csr.csr_values,
        m.x, m.y, m.z, r.scalar_workspace, n);
    if (!reduce(0)) return false;
    const auto &h = gpu_.fields.h_ext;
    fullmag_cuda_external_energy_blocks(
        m.x, m.y, m.z, h.x, h.y, h.z,
        gpu_.materials.ms, gpu_.mesh_metrics.lumped_mass, gpu_.mesh_regions.magnetic_node_mask,
        r.scalar_workspace, n);
    if (!reduce(1)) return false;
    applied_ = true;
    return true;
}

} // namespace fullmag::fem

#endif
