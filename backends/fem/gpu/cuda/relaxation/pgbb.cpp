/*
 * GPU CUDA projected-gradient BB relaxation step source contract.
 *
 * Owns the native GPU projected-gradient BB relaxation entrypoint and preflight
 * boundary. The accepted-step Armijo loop remains here in the native backend
 * and uses the CUDA kernels in pgbb_kernels.cu. This module does not own
 * CPU/MFEM relaxation algorithms, Rust runner dispatch, effective-field
 * kernels, energy reductions, or public C ABI plumbing.
 */

#include "gpu/cuda/relaxation/pgbb.hpp"
#include "gpu/cuda/relaxation/bb_exchange_mass.hpp"

#include "context.hpp"
#include "gpu/cuda/interactions/mtj/interlayer_exchange_kernels.hpp"
#include "gpu/cuda/mechanics/mechanical_state.hpp"

#include <cstring>
#include "gpu/cuda/runtime/nvtx_ranges.hpp"

#if FULLMAG_HAS_CUDA_RUNTIME
#include "gpu/cuda/constraints/frozen_spins.cuh"
#include "gpu/cuda/integrators/rk/rk_component_copy.hpp"
#include "gpu/cuda/integrators/rk/rk_energy_reductions.hpp"
#include "gpu/cuda/integrators/rk/rk_field_metric_reductions.hpp"
#include "gpu/cuda/integrators/rk/rk.hpp"
#include "gpu/cuda/integrators/rk/rk_rhs_runtime.hpp"
#include "gpu/cuda/integrators/rk/rk_scalar_readback.hpp"
#include "gpu/cuda/integrators/rk/rk_step_stats.hpp"
#include "cpu/mfem/runtime/stage_completion.hpp"
#include "cpu/mfem/relaxation/relaxation_math.hpp"
#include "gpu/cuda/relaxation/direct_energy_increment.hpp"
#include "gpu/cuda/relaxation/pgbb_kernels.hpp"
#include "gpu/cuda/reductions/reduction_kernels.hpp"
#include "src/armijo_failure.hpp"
#include "src/relaxation_numerics.hpp"

#include <algorithm>
#include <chrono>
#include <cmath>
#include <cstddef>
#include <cstdint>
#include <iomanip>
#include <limits>
#include <sstream>
#include <string>
#endif

namespace fullmag::fem {

bool gpu_relax_pgbb_field_reuse_key(
    const Context &ctx, FemGpuPgbbFieldKey &key) noexcept
{
    key = {};
#if FULLMAG_HAS_MFEM_STACK
    const auto &gpu = ctx.gpu_state.device;
    // Allow accepted H_eff reuse across all stationary GPU-supported
    // interactions (Poisson or FEM/BEM demag, demag-disabled, uniaxial/cubic
    // anisotropy, interfacial/rotated/bulk DMI, magnetoelasticity, frozen
    // spins, PBC, static DC Oersted, and static DC regional Zeeman drives).
    // Fail closed for non-stationary, stochastic, callback-driven, or
    // torque-confirmation evaluations.
    if (ctx.state.current_time != 0.0 ||
        ctx.stage_completion.relax_torque_confirmation_count != 0 ||
        ctx.thermal_brown.temperature > 0.0 ||
        ctx.llb.enabled ||
        ctx.oersted.has_stage_callback ||
        ctx.stage_transport.has_stage_callback ||
        (ctx.oersted.has_cylinder && ctx.oersted.time_dep_kind != 0u) ||
        (ctx.sot.enabled && ctx.sot.envelope_kind != FULLMAG_FEM_TIME_CONSTANT) ||
        (ctx.interfacial_anisotropy.enabled &&
         ctx.interfacial_anisotropy.m_dependent_nonvariational) ||
        ctx.tunnel_transport.enabled ||
        ctx.tier2_spin_transport.enabled ||
        gpu_mechanics_is_active(ctx)) {
        return false;
    }
    if (ctx.demag.enabled &&
        ctx.poisson_demag.gpu_demag_mode != FULLMAG_FEM_GPU_DEMAG_DEVICE_HYPRE_POISSON &&
        ctx.poisson_demag.gpu_demag_mode != FULLMAG_FEM_GPU_DEMAG_DEVICE_HYPRE_FEM_BEM) {
        return false;
    }
    for (const auto &drive : ctx.zeeman.regional_drives) {
        if (drive.waveform.kind != FULLMAG_FEM_TIME_CONSTANT) {
            return false;
        }
    }

    auto number = [](auto value) { return static_cast<uint64_t>(value); };
    auto bits = [](double value) {
        if (value == 0.0) {
            value = 0.0;
        }
        uint64_t result = 0;
        static_assert(sizeof(result) == sizeof(value));
        std::memcpy(&result, &value, sizeof(result));
        return result;
    };
    auto mix = [](uint64_t seed, uint64_t value) noexcept {
        return seed ^ (value + 0x9e3779b97f4a7c15ULL + (seed << 6u) + (seed >> 2u));
    };
    auto digest_doubles = [&](uint64_t seed, const std::vector<double> &values) noexcept {
        seed = mix(seed, static_cast<uint64_t>(values.size()));
        for (double v : values) {
            seed = mix(seed, bits(v));
        }
        return seed;
    };
    auto digest_u32s = [&](uint64_t seed, const std::vector<uint32_t> &values) noexcept {
        seed = mix(seed, static_cast<uint64_t>(values.size()));
        for (uint32_t v : values) {
            seed = mix(seed, static_cast<uint64_t>(v));
        }
        return seed;
    };
    auto digest_bytes = [&](uint64_t seed, const std::vector<uint8_t> &values) noexcept {
        seed = mix(seed, static_cast<uint64_t>(values.size()));
        size_t offset = 0;
        while (offset + sizeof(uint64_t) <= values.size()) {
            uint64_t word = 0;
            std::memcpy(&word, values.data() + offset, sizeof(word));
            seed = mix(seed, word);
            offset += sizeof(uint64_t);
        }
        if (offset < values.size()) {
            uint64_t tail = 0;
            std::memcpy(&tail, values.data() + offset, values.size() - offset);
            seed = mix(seed, tail);
        }
        return seed;
    };

    uint64_t fem_bem_digest = 0x517cc1b727220a95ULL;
    fem_bem_digest = mix(fem_bem_digest, number(ctx.demag_fem_bem.ready));
    if (ctx.demag_fem_bem.workspace != nullptr) {
        const auto &opt = ctx.demag_fem_bem.workspace->boundary_operator_options;
        fem_bem_digest = mix(fem_bem_digest, number(opt.leaf_size));
        fem_bem_digest = mix(fem_bem_digest, bits(opt.admissibility_eta));
        fem_bem_digest = mix(fem_bem_digest, bits(opt.relative_tolerance));
        fem_bem_digest = mix(fem_bem_digest, number(opt.max_rank));
        fem_bem_digest = mix(fem_bem_digest, number(ctx.demag_fem_bem.workspace->gpu_workspace_ready));
    }

    uint64_t regional_drives_digest = 0x9e3779b97f4a7c15ULL;
    regional_drives_digest = mix(regional_drives_digest, number(ctx.zeeman.regional_drives.size()));
    for (const auto &drive : ctx.zeeman.regional_drives) {
        regional_drives_digest = mix(regional_drives_digest, drive.stable_id_hash);
        regional_drives_digest = mix(regional_drives_digest, number(drive.time_origin));
        regional_drives_digest = mix(regional_drives_digest, number(drive.waveform.kind));
        regional_drives_digest = mix(regional_drives_digest, number(drive.target_kind));
        regional_drives_digest = mix(regional_drives_digest, number(drive.spatial_profile_kind));
        regional_drives_digest = mix(regional_drives_digest, bits(drive.direction[0]));
        regional_drives_digest = mix(regional_drives_digest, bits(drive.direction[1]));
        regional_drives_digest = mix(regional_drives_digest, bits(drive.direction[2]));
        regional_drives_digest = mix(regional_drives_digest, bits(drive.amplitude_b_t));
        regional_drives_digest = digest_u32s(regional_drives_digest, drive.target_element_markers);
        regional_drives_digest = digest_u32s(regional_drives_digest, drive.active_nodes);
        regional_drives_digest = digest_doubles(regional_drives_digest, drive.basis_h_xyz);
        regional_drives_digest = digest_doubles(regional_drives_digest, drive.preprojected_h_xyz);
    }

    uint64_t periodic_digest = 0xbf58476d1ce4e5b9ULL;
    periodic_digest = mix(periodic_digest, number(gpu.mesh_regions.has_periodic_reduced_nodes));
    periodic_digest = mix(periodic_digest, number(ctx.mesh.periodic_node_pairs.size()));
    periodic_digest = mix(periodic_digest, number(ctx.mesh.periodic_reduced_node_count));
    periodic_digest = digest_u32s(periodic_digest, ctx.mesh.periodic_reduced_node);
    periodic_digest = digest_u32s(periodic_digest, ctx.mesh.periodic_representative_nodes);

    uint64_t frozen_digest = 0x94d049bb133111ebULL;
    frozen_digest = mix(frozen_digest, number(ctx.frozen_spins.enabled()));
    frozen_digest = mix(frozen_digest, number(ctx.frozen_spins.frozen_count()));
    frozen_digest = mix(frozen_digest, ctx.frozen_spins.activation_epoch());
    frozen_digest = digest_bytes(frozen_digest, ctx.frozen_spins.mask());
    frozen_digest = digest_doubles(frozen_digest, ctx.frozen_spins.reference());

    uint64_t anisotropy_fields_digest = 0x243f6a8885a308d3ULL;
    anisotropy_fields_digest = digest_doubles(anisotropy_fields_digest, ctx.anisotropy.uniaxial_axis_x_field);
    anisotropy_fields_digest = digest_doubles(anisotropy_fields_digest, ctx.anisotropy.uniaxial_axis_y_field);
    anisotropy_fields_digest = digest_doubles(anisotropy_fields_digest, ctx.anisotropy.uniaxial_axis_z_field);
    anisotropy_fields_digest = mix(anisotropy_fields_digest, bits(ctx.anisotropy.cubic_axis1[0]));
    anisotropy_fields_digest = mix(anisotropy_fields_digest, bits(ctx.anisotropy.cubic_axis1[1]));
    anisotropy_fields_digest = mix(anisotropy_fields_digest, bits(ctx.anisotropy.cubic_axis1[2]));
    anisotropy_fields_digest = mix(anisotropy_fields_digest, bits(ctx.anisotropy.cubic_axis2[0]));
    anisotropy_fields_digest = mix(anisotropy_fields_digest, bits(ctx.anisotropy.cubic_axis2[1]));
    anisotropy_fields_digest = mix(anisotropy_fields_digest, bits(ctx.anisotropy.cubic_axis2[2]));

    uint64_t magnetoelastic_digest = 0x13198a2e03707344ULL;
    magnetoelastic_digest = digest_doubles(magnetoelastic_digest, ctx.magnetoelastic.strain_voigt);

    uint64_t oersted_digest = 0xa4093822299f31d0ULL;
    oersted_digest = mix(oersted_digest, bits(ctx.oersted.radius));
    oersted_digest = mix(oersted_digest, bits(ctx.oersted.center[0]));
    oersted_digest = mix(oersted_digest, bits(ctx.oersted.center[1]));
    oersted_digest = mix(oersted_digest, bits(ctx.oersted.center[2]));
    oersted_digest = mix(oersted_digest, bits(ctx.oersted.axis[0]));
    oersted_digest = mix(oersted_digest, bits(ctx.oersted.axis[1]));
    oersted_digest = mix(oersted_digest, bits(ctx.oersted.axis[2]));
    oersted_digest = mix(oersted_digest, bits(ctx.oersted.time_dep_offset));
    oersted_digest = digest_doubles(oersted_digest, ctx.oersted.h_xyz);
    oersted_digest = digest_doubles(oersted_digest, ctx.oersted.h_basis_per_ampere_xyz);

    uint64_t material_fields_digest = 0x082efa98ec4e6c89ULL;
    material_fields_digest = mix(material_fields_digest, bits(ctx.material_fields.material.saturation_magnetisation));
    material_fields_digest = mix(material_fields_digest, bits(ctx.material_fields.material.exchange_stiffness));
    material_fields_digest = digest_doubles(material_fields_digest, ctx.material_fields.Ms_field);
    material_fields_digest = digest_doubles(material_fields_digest, ctx.material_fields.Ms_element_field);
    material_fields_digest = digest_doubles(material_fields_digest, ctx.material_fields.A_field);
    material_fields_digest = digest_doubles(material_fields_digest, ctx.material_fields.A_element_field);
    material_fields_digest = mix(material_fields_digest, number(ctx.material_fields.allow_zero_ms));
    material_fields_digest = mix(material_fields_digest, number(ctx.material_fields.has_exchange_stiffness_perp));
    material_fields_digest = mix(material_fields_digest, bits(ctx.material_fields.exchange_stiffness_perp));
    material_fields_digest = digest_doubles(material_fields_digest, ctx.material_fields.A_perp_field);
    material_fields_digest = mix(material_fields_digest, number(ctx.material_fields.has_exchange_normal));
    material_fields_digest = mix(material_fields_digest, bits(ctx.material_fields.exchange_normal[0]));
    material_fields_digest = mix(material_fields_digest, bits(ctx.material_fields.exchange_normal[1]));
    material_fields_digest = mix(material_fields_digest, bits(ctx.material_fields.exchange_normal[2]));
    material_fields_digest = digest_doubles(material_fields_digest, ctx.material_fields.exchange_normal_x_field);
    material_fields_digest = digest_doubles(material_fields_digest, ctx.material_fields.exchange_normal_y_field);
    material_fields_digest = digest_doubles(material_fields_digest, ctx.material_fields.exchange_normal_z_field);
    material_fields_digest = digest_doubles(material_fields_digest, ctx.material_fields.Ku_field);
    material_fields_digest = digest_doubles(material_fields_digest, ctx.material_fields.Ku2_field);
    material_fields_digest = digest_doubles(material_fields_digest, ctx.material_fields.Kc1_field);
    material_fields_digest = digest_doubles(material_fields_digest, ctx.material_fields.Kc2_field);
    material_fields_digest = digest_doubles(material_fields_digest, ctx.material_fields.Kc3_field);
    material_fields_digest = digest_doubles(material_fields_digest, ctx.material_fields.Dind_field);
    material_fields_digest = digest_doubles(material_fields_digest, ctx.material_fields.Dbulk_field);
    material_fields_digest = digest_doubles(material_fields_digest, ctx.dmi.interface_normal_x_field);
    material_fields_digest = digest_doubles(material_fields_digest, ctx.dmi.interface_normal_y_field);
    material_fields_digest = digest_doubles(material_fields_digest, ctx.dmi.interface_normal_z_field);

    // Aggregate initialization provides a compile-time bound on the key size.
    key.values = {
        number(gpu.relaxation.state_generation),
        number(ctx.state.step_count),
        number(ctx.relaxation.accepted_steps),
        number(ctx.stage_completion.relax_stop.has_torque_tolerance_apm),
        bits(ctx.stage_completion.relax_stop.torque_tolerance_apm),
        number(ctx.stage_completion.relax_torque_confirmation_count),
        bits(ctx.state.current_time),
        number(ctx.base_plan.precision),
        number(ctx.demag.enabled),
        number(ctx.demag.realization),
        number(ctx.poisson_demag.gpu_demag_mode),
        number(ctx.poisson_demag.boundary_marker),
        number(ctx.poisson_demag.robin_beta_mode),
        bits(ctx.poisson_demag.robin_beta_factor),
        bits(ctx.poisson_demag.robin_effective_beta),
        number(ctx.demag.solver.solver),
        number(ctx.demag.solver.preconditioner),
        bits(ctx.demag.solver.relative_tolerance),
        number(ctx.demag.solver.has_absolute_tolerance),
        bits(ctx.demag.solver.absolute_tolerance),
        number(ctx.demag.solver.max_iterations),
        number(ctx.demag.solver.print_level),
        number(ctx.demag.amg_policy.relax_type),
        number(ctx.demag.amg_policy.coarsening),
        number(ctx.demag.amg_policy.interpolation),
        number(ctx.demag.amg_policy.aggressive_coarsening),
        bits(ctx.demag.amg_policy.strength_threshold),
        number(ctx.demag.amg_policy.strength_threshold_is_set),
        number(ctx.demag.amg_policy.max_levels),
        number(ctx.demag.amg_policy.max_levels_is_set),
        number(ctx.demag.field_refresh.has_demag_interval_s),
        bits(ctx.demag.field_refresh.demag_interval_s),
        bits(ctx.demag.cached_robin_boundary_energy),
        fem_bem_digest,
        number(ctx.zeeman.has_external_field),
        bits(ctx.zeeman.external_field_am[0]),
        bits(ctx.zeeman.external_field_am[1]),
        bits(ctx.zeeman.external_field_am[2]),
        number(ctx.zeeman.regional_drive_revision),
        bits(ctx.zeeman.stage_start_time_s),
        regional_drives_digest,
        number(ctx.exchange.enabled),
        number(ctx.exchange.mfem.use_consistent_mass),
        number(ctx.exchange.mfem.ready),
        number(gpu.legacy_exchange.nnz),
        number(gpu.legacy_exchange.periodic_reduced_nnz),
        number(gpu.lifecycle.node_count),
        number(gpu.lifecycle.dof_len),
        periodic_digest,
        frozen_digest,
        number(ctx.anisotropy.uniaxial_enabled),
        bits(ctx.anisotropy.uniaxial_Ku),
        bits(ctx.anisotropy.uniaxial_Ku2),
        bits(ctx.anisotropy.uniaxial_axis[0]),
        bits(ctx.anisotropy.uniaxial_axis[1]),
        bits(ctx.anisotropy.uniaxial_axis[2]),
        number(ctx.anisotropy.cubic_enabled),
        bits(ctx.anisotropy.cubic_Kc1),
        bits(ctx.anisotropy.cubic_Kc2),
        bits(ctx.anisotropy.cubic_Kc3),
        anisotropy_fields_digest,
        number(ctx.dmi.interfacial_enabled),
        bits(ctx.dmi.interfacial_D),
        bits(ctx.dmi.interface_normal[0]),
        bits(ctx.dmi.interface_normal[1]),
        bits(ctx.dmi.interface_normal[2]),
        number(ctx.dmi.rotated_interfacial_enabled),
        bits(ctx.dmi.rotated_interfacial_D),
        number(ctx.dmi.bulk_enabled),
        bits(ctx.dmi.bulk_D),
        number(ctx.magnetoelastic.enabled),
        number(ctx.magnetoelastic.uniform_strain),
        number(ctx.magnetoelastic.strain_revision),
        bits(ctx.magnetoelastic.b1),
        bits(ctx.magnetoelastic.b2),
        magnetoelastic_digest,
        number(ctx.oersted.has_cylinder),
        number(ctx.oersted.has_explicit_field),
        number(ctx.oersted.time_dep_kind),
        bits(ctx.oersted.current),
        oersted_digest,
        material_fields_digest,
        gpu_mtj_interfaces_signature(ctx),
    };
    return true;
#else
    (void)ctx;
    return false;
#endif
}

#if FULLMAG_HAS_CUDA_RUNTIME
namespace {

constexpr int kBlockSize = 256;
constexpr double kDefaultStepSize = 1.0e-6;
constexpr double kMinStepSize = 1.0e-15;
constexpr double kMaxStepSize = 1.0e-3;
constexpr double kArmijoCoefficient = 1.0e-4;
constexpr uint32_t kMaxBacktracks = 20;
constexpr size_t kGpuPgbbAcceptedTailSlots = 7;
static_assert(kGpuFinalScalarSlots + kGpuPgbbAcceptedTailSlots <= kGpuMtjVariationalEnergySlot);
static_assert(
    kFemGpuAcceptedEnergyTermSlots == kGpuFinalScalarSlots,
    "GPU PG-BB cached energy term buffer must match final scalar slot count");
static_assert(
    kGpuFinalScalarSlots + kGpuPgbbAcceptedTailSlots <= FEM_GPU_SCALAR_RESULT_SLOTS,
    "GPU PG-BB accepted curvature and next-norm tail must fit in scalar result slots");

const uint8_t *gpu_relax_pgbb_node_mask(const Context &ctx)
{
    const auto &regions = ctx.gpu_state.device.mesh_regions;
    if (ctx.material_fields.allow_zero_ms &&
        regions.active_nonzero_ms_node_mask != nullptr &&
        regions.active_nonzero_ms_node_count == regions.node_count) {
        return regions.active_nonzero_ms_node_mask;
    }
    return ctx.frozen_spins.enabled()
        ? regions.free_node_mask
        : regions.magnetic_node_mask;
}

void gpu_relax_pgbb_project_frozen_reference(
    Context &ctx,
    FemGpuComponentField &field,
    cudaStream_t stream)
{
    if (!ctx.frozen_spins.enabled()) {
        return;
    }
    const auto &regions = ctx.gpu_state.device.mesh_regions;
    gpu_project_frozen_reference(
        field,
        regions.frozen_mask,
        regions.frozen_reference_x,
        regions.frozen_reference_y,
        regions.frozen_reference_z,
        static_cast<int>(ctx.gpu_state.device.lifecycle.node_count),
        stream);
}

struct GpuRelaxPgbbRollbackState {
    double step_size = kDefaultStepSize;
    bool use_bb1 = true;
    uint64_t reset_consecutive = 0;
    uint64_t accepted_steps = 0;
    uint64_t step_count = 0;
    double current_time = 0.0;
};

GpuRelaxPgbbRollbackState capture_gpu_relax_pgbb_rollback_state(
    const Context &ctx)
{
    return {
        ctx.relaxation.step_size,
        ctx.relaxation.use_bb1,
        ctx.relaxation.reset_consecutive,
        ctx.relaxation.accepted_steps,
        ctx.state.step_count,
        ctx.state.current_time,
    };
}

void restore_gpu_relax_pgbb_metadata(
    Context &ctx,
    const GpuRelaxPgbbRollbackState &rollback)
{
    ctx.relaxation.step_size = rollback.step_size;
    ctx.relaxation.use_bb1 = rollback.use_bb1;
    ctx.relaxation.reset_consecutive = rollback.reset_consecutive;
    ctx.relaxation.accepted_steps = rollback.accepted_steps;
    ctx.state.step_count = rollback.step_count;
    ctx.state.current_time = rollback.current_time;
}

void mark_gpu_relax_pgbb_device_source_of_truth(Context &ctx)
{
    auto &gpu = ctx.gpu_state.device;
    gpu.residency.source_of_truth = FULLMAG_FEM_RESIDENCY_DEVICE_SOURCE_OF_TRUTH;
    gpu.residency.device_state = FemGpuSyncState::DeviceDirty;
    gpu.residency.host_state = FemGpuSyncState::HostStale;
}

std::string format_gpu_relax_pgbb_scalar(double value)
{
    std::ostringstream out;
    out << std::scientific << std::setprecision(17) << value;
    return out.str();
}

bool cuda_ok(cudaError_t rc, const char *operation, std::string &reason)
{
    if (rc == cudaSuccess) {
        return true;
    }
    reason = std::string(operation) + " failed: " + cudaGetErrorString(rc);
    return false;
}

bool cuda_launch_ok(const char *operation, std::string &reason)
{
    return cuda_ok(cudaPeekAtLastError(), operation, reason);
}

bool gpu_relax_pgbb_preflight(
    Context &ctx,
    std::string &reason)
{
    const auto plan = gpu_rk_plan_device_resident(ctx, reason);
    if (!plan.enabled) {
        reason = "GPU projected-gradient BB requires device-resident effective-field pipeline: " +
            reason;
        return false;
    }
    if (plan.exchange_operator_mode == nullptr ||
        std::string(plan.exchange_operator_mode) != "legacy_sparse_gpu") {
        reason = "GPU projected-gradient BB requires legacy_sparse_gpu exchange operator mode";
        return false;
    }
    const auto &gpu = ctx.gpu_state.device;
    if (gpu.lifecycle.node_count == 0 ||
        gpu.lifecycle.dof_len != gpu.lifecycle.node_count * 3ull) {
        reason = "GPU projected-gradient BB requires a non-empty vector FEM state";
        return false;
    }
    if (gpu.lifecycle.node_count >
        static_cast<uint64_t>(std::numeric_limits<int>::max())) {
        reason = "GPU projected-gradient BB node count exceeds CUDA kernel launch index range";
        return false;
    }
    if (gpu.mesh_metrics.lumped_mass == nullptr) {
        reason = "GPU projected-gradient BB requires a device FEM lumped-mass metric";
        return false;
    }
    if (gpu.materials.ms == nullptr) {
        reason = "GPU projected-gradient BB requires a device Ms energy metric";
        return false;
    }
    if (gpu.mesh_regions.magnetic_node_mask == nullptr ||
        gpu.mesh_regions.node_count != gpu.lifecycle.node_count) {
        reason = "GPU projected-gradient BB requires a device magnetic-node mask matching the FEM state";
        return false;
    }
    if (ctx.frozen_spins.enabled() &&
        (gpu.mesh_regions.free_node_mask == nullptr ||
         gpu.mesh_regions.free_node_mask_count != gpu.lifecycle.node_count ||
         gpu.mesh_regions.frozen_mask == nullptr ||
         gpu.mesh_regions.frozen_node_count != gpu.lifecycle.node_count ||
         gpu.mesh_regions.frozen_reference_x == nullptr ||
         gpu.mesh_regions.frozen_reference_y == nullptr ||
         gpu.mesh_regions.frozen_reference_z == nullptr)) {
        reason = "GPU projected-gradient BB requires complete device Frozen Spins masks and reference matching the FEM state";
        return false;
    }
    if (gpu.reductions.scalar_workspace == nullptr ||
        gpu.reductions.scalar_result == nullptr ||
        gpu.reductions.temp_storage == nullptr ||
        gpu.reductions.temp_storage_bytes == 0) {
        reason = "GPU projected-gradient BB requires preallocated scalar reduction workspace";
        return false;
    }
    if (gpu.rk.m_backup.x == nullptr ||
        gpu.rk.m_backup.y == nullptr ||
        gpu.rk.m_backup.z == nullptr) {
        reason = "GPU projected-gradient BB requires RK backup scratch for rollback";
        return false;
    }
    if (gpu.rk.k[0].x == nullptr ||
        gpu.rk.k[0].y == nullptr ||
        gpu.rk.k[0].z == nullptr ||
        gpu.rk.m_stage.x == nullptr ||
        gpu.rk.m_stage.y == nullptr ||
        gpu.rk.m_stage.z == nullptr) {
        reason = "GPU projected-gradient BB requires RK scratch fields for gradient and trial magnetization";
        return false;
    }
    if (gpu.rk.k[1].x == nullptr ||
        gpu.rk.k[1].y == nullptr ||
        gpu.rk.k[1].z == nullptr) {
        reason = "GPU projected-gradient BB requires a second RK scratch field for accepted-step BB curvature";
        return false;
    }
    if (gpu.relaxation.projected_gradient_accepted_h_eff.x == nullptr ||
        gpu.relaxation.projected_gradient_accepted_h_eff.y == nullptr ||
        gpu.relaxation.projected_gradient_accepted_h_eff.z == nullptr) {
        reason =
            "GPU projected-gradient BB requires persistent accepted-state H_eff storage";
        return false;
    }
    return true;
}

bool gpu_relax_reduce_scalar_sum(
    Context &ctx,
    cudaStream_t stream,
    const double *block_values,
    int blocks,
    double *result_slot,
    const char *operation,
    std::string &reason)
{
    auto &gpu = ctx.gpu_state.device;
    size_t reduce_bytes = static_cast<size_t>(gpu.reductions.temp_storage_bytes);
    fullmag_cuda_device_sum(
        block_values,
        blocks,
        result_slot,
        gpu.reductions.temp_storage,
        reduce_bytes,
        stream);
    return cuda_launch_ok(operation, reason);
}

bool gpu_relax_compute_current_metrics(
    Context &ctx,
    cudaStream_t stream,
    int n,
    int blocks,
    FemGpuComponentField &gradient,
    GpuPgbbCurrentMetrics &metrics,
    std::string &reason)
{
    auto &gpu = ctx.gpu_state.device;
    const FemGpuPgbbFieldToken cached_token = gpu.relaxation.pgbb_accepted_field;
    FemGpuPgbbFieldKey key{};
    const bool eligible = gpu_relax_pgbb_field_reuse_key(ctx, key);
    const bool reused_field = gpu_relax_consume_pgbb_field(
        gpu.relaxation.pgbb_accepted_field, key, eligible);
    if (reused_field) {
        gpu.relaxation.accepted_evaluation_cache_hits_current_step += 1;
    } else {
        gpu.relaxation.accepted_evaluation_cache_misses_current_step += 1;
    }
    if (reused_field && cached_token.has_cached_metrics) {
        // Zero-sync entry: H_eff, energy terms, field metrics, and tangent
        // gradient norms were already reduced and validated on the accepted
        // endpoint of the previous step. Materialize k[0] on stream only.
        fullmag_cuda_relax_tangent_gradient_and_norm_blocks(
            gpu.magnetization.m.x,
            gpu.magnetization.m.y,
            gpu.magnetization.m.z,
            gpu.fields.h_eff.x,
            gpu.fields.h_eff.y,
            gpu.fields.h_eff.z,
            gpu.mesh_metrics.lumped_mass,
            gpu_relax_pgbb_node_mask(ctx),
            gradient.x,
            gradient.y,
            gradient.z,
            gpu.reductions.scalar_workspace,
            n,
            stream);
        if (!cuda_launch_ok(
                "launch GPU projected-gradient BB tangent-gradient blocks",
                reason)) {
            return false;
        }
        metrics = {};
        metrics.energy_snapshot.total_energy_j = cached_token.cached_total_energy_j;
        metrics.energy_snapshot.terms_j = cached_token.cached_energy_terms_j;
        metrics.energy_snapshot.terms_j[static_cast<size_t>(GpuFinalScalarSlot::MaxHEff)] =
            cached_token.cached_max_effective_field_amplitude;
        metrics.energy_snapshot.terms_j[static_cast<size_t>(GpuFinalScalarSlot::MaxHDemag)] =
            cached_token.cached_max_demag_field_amplitude;
        metrics.energy_snapshot.terms_j[static_cast<size_t>(GpuFinalScalarSlot::MaxTorque)] =
            cached_token.cached_max_torque_apm;
        metrics.max_speed_sq = cached_token.cached_max_speed_sq;
        metrics.max_inward = cached_token.cached_max_inward;
        metrics.gradient_norm_sq = cached_token.cached_gradient_norm_sq;
        metrics.projected_gradient_norm_sq =
            cached_token.cached_projected_gradient_norm_sq;
        metrics.energy_snapshot_finite = true;
        metrics.gradient_norm_finite = true;
        metrics.projected_gradient_norm_finite = true;
        return true;
    }
    if (!reused_field) {
        const bool require_fresh_demag =
            ctx.poisson_demag.fresh_initial_guess_required;
        const bool field_ok = require_fresh_demag
            ? gpu_rk_compute_effective_field_for_magnetization_fresh_demag(
                  ctx,
                  gpu.magnetization.m,
                  stream,
                  n,
                  ctx.state.current_time,
                  "launch GPU projected-gradient BB h_eff accumulation",
                  reason)
            : gpu_rk_compute_effective_field_for_magnetization(
                  ctx,
                  gpu.magnetization.m,
                  stream,
                  n,
                  ctx.state.current_time,
                  "launch GPU projected-gradient BB h_eff accumulation",
                  reason);
        if (!field_ok) {
            ctx.poisson_demag.fresh_initial_guess_required = true;
            return false;
        }
        ctx.poisson_demag.fresh_initial_guess_required = false;
    }
    if (!gpu_rk_reduce_final_energy_terms(ctx, stream, n, blocks, reason)) {
        return false;
    }
    fullmag_cuda_relax_tangent_gradient_and_norm_blocks(
        gpu.magnetization.m.x,
        gpu.magnetization.m.y,
        gpu.magnetization.m.z,
        gpu.fields.h_eff.x,
        gpu.fields.h_eff.y,
        gpu.fields.h_eff.z,
        gpu.mesh_metrics.lumped_mass,
        gpu_relax_pgbb_node_mask(ctx),
        gradient.x,
        gradient.y,
        gradient.z,
        gpu.reductions.scalar_workspace,
        n,
        stream);
    if (fullmag_cuda_relax_pgbb_angle_maxima(
            gpu.magnetization.m.x, gpu.magnetization.m.y, gpu.magnetization.m.z,
            gradient.x, gradient.y, gradient.z,
            gpu_relax_pgbb_node_mask(ctx), gpu.reductions.scalar_result + kGpuPgbbCurrentSpeedSqSlot, n, stream) != cudaSuccess) {
        reason = "failed to reduce GPU PG-BB angular step bounds";
        return false;
    }
    fullmag_cuda_relax_energy_weighted_dot_blocks(
        gradient.x,
        gradient.y,
        gradient.z,
        gradient.x,
        gradient.y,
        gradient.z,
        gpu.materials.ms,
        gpu.mesh_metrics.lumped_mass,
        gpu_relax_pgbb_node_mask(ctx),
        gpu.rk.error.x,
        n,
        stream);
    if (!cuda_launch_ok("launch GPU projected-gradient BB tangent-gradient blocks", reason) ||
        !gpu_relax_reduce_scalar_sum(
            ctx,
            stream,
            gpu.reductions.scalar_workspace,
            blocks,
            gpu.reductions.scalar_result + kGpuPgbbCurrentGradientNormSlot,
            "launch GPU projected-gradient BB volume gradient norm reduction",
            reason) ||
        !gpu_relax_reduce_scalar_sum(
            ctx,
            stream,
            gpu.rk.error.x,
            blocks,
            gpu.reductions.scalar_result +
                kGpuPgbbCurrentProjectedGradientNormSlot,
            "launch GPU projected-gradient BB energy gradient norm reduction",
            reason)) {
        return false;
    }

    // The energy reduction does not own MaxTorque. Refresh the field metrics
    // here so the torque-only completion gate cannot consume the previous
    // accepted step's scalar slot while the current gradient is already fresh.
    if (!gpu_rk_reduce_final_field_metric_terms(
            ctx, stream, n, blocks, reason)) {
        return false;
    }

    constexpr int first_energy_slot =
        static_cast<int>(GpuFinalScalarSlot::ExchangeEnergy);
    constexpr int energy_slot_count =
        static_cast<int>(GpuFinalScalarSlot::MagnetoelasticEnergy) -
        first_energy_slot + 1;
    fullmag_cuda_relax_pgbb_current_metrics_finite_flags(
        gpu.reductions.scalar_result + first_energy_slot,
        energy_slot_count,
        gpu.reductions.scalar_result + kGpuPgbbCurrentGradientNormSlot,
        gpu.reductions.scalar_result + kGpuPgbbCurrentProjectedGradientNormSlot,
        gpu.reductions.scalar_result + kGpuPgbbCurrentFiniteFlagsSlot,
        stream);
    if (!cuda_launch_ok(
            "launch GPU projected-gradient BB current metrics finite flags",
            reason)) {
        return false;
    }

    std::array<double, FEM_GPU_SCALAR_RESULT_SLOTS> packed_scalars{};
    const size_t current_read_count = gpu_mtj_any_variational_active(ctx)
        ? FEM_GPU_SCALAR_RESULT_SLOTS
        : kGpuPgbbCurrentPackedScalarCount;
    if (!gpu_rk_read_control_scalar_results(
            ctx,
            stream,
            "cudaMemcpyAsync GPU projected-gradient BB packed current snapshot/gradient metrics device->host",
            packed_scalars.data(),
            current_read_count,
            reason)) {
        return false;
    }
    return gpu_unpack_pgbb_current_metrics(ctx, packed_scalars, metrics, reason);
}

bool gpu_relax_restore_previous_magnetization(
    Context &ctx,
    cudaStream_t stream,
    std::string &reason)
{
    auto &gpu = ctx.gpu_state.device;
    gpu_relax_invalidate_accepted_evaluation(gpu.relaxation);
    // Never expose trial-derived data, even when the restore itself fails.
    gpu.rk.fsal_valid = false;
    gpu.fields.accepted_observables_valid = false;
    gpu.fields.accepted_observables_step = ctx.state.step_count;
    ctx.poisson_demag.fresh_initial_guess_required = true;
    if (!gpu_rk_copy_component_device(
            gpu.rk.m_backup,
            gpu.magnetization.m,
            gpu.lifecycle.node_count,
            stream,
            "cudaMemcpyAsync GPU projected-gradient BB restore previous m",
            reason)) {
        return false;
    }
    if (gpu_mechanics_is_active(ctx) &&
        !restore_gpu_mechanics_primal_dual_reference(ctx, reason)) {
        return false;
    }
    if (!cuda_ok(
            cudaStreamSynchronize(stream),
            "GPU projected-gradient BB rollback synchronization",
            reason)) {
        return false;
    }
    mark_gpu_relax_pgbb_device_source_of_truth(ctx);
    return true;
}

int gpu_relax_restore_previous_magnetization_after_failure(
    Context &ctx,
    cudaStream_t stream,
    const char *failure_context,
    const std::string &original_reason,
    std::string &error)
{
    std::string restore_reason;
    if (!gpu_relax_restore_previous_magnetization(ctx, stream, restore_reason)) {
        error =
            "GPU projected-gradient BB failed to restore previous device state after " +
            std::string(failure_context) + ": " + restore_reason +
            "; original error: " + original_reason;
        return FULLMAG_FEM_ERR_INTERNAL;
    }
    error = original_reason + "; previous device state restored";
    return FULLMAG_FEM_ERR_INTERNAL;
}

int gpu_relax_restore_accepted_step_after_finalize_failure(
    Context &ctx,
    cudaStream_t stream,
    const GpuRelaxPgbbRollbackState &rollback,
    const std::string &original_reason,
    std::string &error)
{
    restore_gpu_relax_pgbb_metadata(ctx, rollback);
    return gpu_relax_restore_previous_magnetization_after_failure(
        ctx,
        stream,
        "accepted-step stats finalization failure",
        original_reason,
        error);
}

bool gpu_relax_apply_bb_step_size_from_curvature(
    Context &ctx,
    const double curvature[3],
    std::string &reason)
{
    const double s_dot_s = curvature[0];
    const double s_dot_y = curvature[1];
    const double y_dot_y = curvature[2];
    if (!std::isfinite(s_dot_s) || !std::isfinite(s_dot_y) ||
        !std::isfinite(y_dot_y) || s_dot_s < 0.0 || y_dot_y < 0.0) {
        reason = "GPU projected-gradient BB produced invalid BB curvature scalars";
        return false;
    }

    const relaxation::BbStepDecision decision = relaxation::bb_step_decision(
        s_dot_s,
        s_dot_y,
        y_dot_y,
        3u * ctx.mesh.n_nodes,
        ctx.relaxation.use_bb1,
        ctx.relaxation.reset_consecutive,
        kDefaultStepSize,
        kMinStepSize,
        kMaxStepSize);
    ctx.relaxation.reset_consecutive = decision.reset_consecutive;
    ctx.relaxation.step_size = decision.step_size;
    ctx.relaxation.use_bb1 = !ctx.relaxation.use_bb1;
    return true;
}

bool gpu_relax_enqueue_accepted_bb_curvature_and_next_norms(
    Context &ctx,
    cudaStream_t stream,
    int n,
    int blocks,
    std::string &reason)
{
    auto &gpu = ctx.gpu_state.device;
    double *const tail = gpu.reductions.scalar_result + kGpuFinalScalarSlots;

    fullmag_cuda_relax_tangent_gradient_and_norm_blocks(
        gpu.magnetization.m.x,
        gpu.magnetization.m.y,
        gpu.magnetization.m.z,
        gpu.fields.h_eff.x,
        gpu.fields.h_eff.y,
        gpu.fields.h_eff.z,
        gpu.mesh_metrics.lumped_mass,
        gpu_relax_pgbb_node_mask(ctx),
        gpu.rk.k[1].x,
        gpu.rk.k[1].y,
        gpu.rk.k[1].z,
        gpu.reductions.scalar_workspace,
        n,
        stream);
    if (fullmag_cuda_relax_pgbb_angle_maxima(
            gpu.magnetization.m.x, gpu.magnetization.m.y, gpu.magnetization.m.z,
            gpu.rk.k[1].x, gpu.rk.k[1].y, gpu.rk.k[1].z,
            gpu_relax_pgbb_node_mask(ctx), tail + 5, n, stream) != cudaSuccess) {
        reason = "failed to reduce GPU PG-BB angular step bounds";
        return false;
    }
    fullmag_cuda_relax_energy_weighted_dot_blocks(
        gpu.rk.k[1].x,
        gpu.rk.k[1].y,
        gpu.rk.k[1].z,
        gpu.rk.k[1].x,
        gpu.rk.k[1].y,
        gpu.rk.k[1].z,
        gpu.materials.ms,
        gpu.mesh_metrics.lumped_mass,
        gpu_relax_pgbb_node_mask(ctx),
        gpu.rk.error.x,
        n,
        stream);
    if (!cuda_launch_ok(
            "launch GPU projected-gradient BB accepted tangent-gradient blocks",
            reason) ||
        !gpu_relax_reduce_scalar_sum(
            ctx,
            stream,
            gpu.reductions.scalar_workspace,
            blocks,
            tail + 3,
            "launch GPU projected-gradient BB next volume gradient norm reduction",
            reason) ||
        !gpu_relax_reduce_scalar_sum(
            ctx,
            stream,
            gpu.rk.error.x,
            blocks,
            tail + 4,
            "launch GPU projected-gradient BB next energy gradient norm reduction",
            reason)) {
        return false;
    }

    fullmag_cuda_relax_bb_curvature_blocks(
        gpu.rk.m_backup.x,
        gpu.rk.m_backup.y,
        gpu.rk.m_backup.z,
        gpu.magnetization.m.x,
        gpu.magnetization.m.y,
        gpu.magnetization.m.z,
        gpu.rk.k[0].x,
        gpu.rk.k[0].y,
        gpu.rk.k[0].z,
        gpu.rk.k[1].x,
        gpu.rk.k[1].y,
        gpu.rk.k[1].z,
        gpu.materials.ms,
        gpu.mesh_metrics.lumped_mass,
        gpu_relax_pgbb_node_mask(ctx),
        gpu.reductions.scalar_workspace,
        gpu.rk.error.x,
        gpu.rk.error.y,
        n,
        stream);
    if (!cuda_launch_ok("launch GPU projected-gradient BB curvature blocks", reason) ||
        !gpu_relax_reduce_scalar_sum(
            ctx,
            stream,
            gpu.reductions.scalar_workspace,
            blocks,
            tail + 0,
            "launch GPU projected-gradient BB s_dot_s reduction",
            reason) ||
        !gpu_relax_reduce_scalar_sum(
            ctx,
            stream,
            gpu.rk.error.x,
            blocks,
            tail + 1,
            "launch GPU projected-gradient BB s_dot_y reduction",
            reason) ||
        !gpu_relax_reduce_scalar_sum(
            ctx,
            stream,
            gpu.rk.error.y,
            blocks,
            tail + 2,
            "launch GPU projected-gradient BB y_dot_y reduction",
            reason)) {
        return false;
    }

    return true;
}

} // namespace
#endif

int gpu_relax_projected_gradient_bb_step(
    Context &ctx,
    fullmag_fem_step_stats &out_stats,
    std::string &error)
{
    out_stats = {};
#if FULLMAG_HAS_CUDA_RUNTIME
    std::string reason;
    if (!gpu_relax_pgbb_preflight(ctx, reason)) {
        error = reason;
        return FULLMAG_FEM_ERR_UNAVAILABLE;
    }
    if (!gpu_check_variational_relaxation(ctx, "GPU projected-gradient BB", error)) {
        return FULLMAG_FEM_ERR_INVALID;
    }

    auto &gpu = ctx.gpu_state.device;
    gpu_relax_reset_step_diagnostics(gpu.relaxation);
    cudaStream_t stream = reinterpret_cast<cudaStream_t>(ctx.gpu_state.cuda.compute_stream);
    const int n = static_cast<int>(gpu.lifecycle.node_count);
    const int blocks = (n + kBlockSize - 1) / kBlockSize;

    gpu_rk_forget_demag_field(gpu.rk);
    gpu_relax_pgbb_project_frozen_reference(
        ctx, gpu.magnetization.m, stream);
    if (!cuda_launch_ok(
            "launch GPU projected-gradient BB entry Frozen Spins restore",
            reason)) {
        error = reason;
        return FULLMAG_FEM_ERR_INTERNAL;
    }

    if (!gpu_rk_copy_component_device(
            gpu.magnetization.m,
            gpu.rk.m_backup,
            gpu.lifecycle.node_count,
            stream,
            "cudaMemcpyAsync GPU projected-gradient BB backup current m",
            reason)) {
        error = reason;
        return FULLMAG_FEM_ERR_INTERNAL;
    }
    if (gpu_mechanics_is_active(ctx) &&
        !capture_gpu_mechanics_primal_dual_reference(ctx, gpu.rk.m_backup, reason)) {
        error = reason;
        return FULLMAG_FEM_ERR_INTERNAL;
    }

    GpuPgbbCurrentMetrics current_metrics{};
    const double field_evaluation_time_s = ctx.state.current_time;
    if (!gpu_relax_compute_current_metrics(
            ctx,
            stream,
            n,
            blocks,
            gpu.rk.k[0],
            current_metrics,
            reason)) {
        return gpu_relax_restore_previous_magnetization_after_failure(
            ctx,
            stream,
            "current effective-field/energy/gradient evaluation failure",
            reason,
            error);
    }
    const GpuDirectEnergySnapshot &current_snapshot =
        current_metrics.energy_snapshot;
    const double current_energy = current_snapshot.total_energy_j;
    const double current_torque_apm =
        current_snapshot.terms_j[static_cast<size_t>(GpuFinalScalarSlot::MaxTorque)];
    const double gradient_norm_sq = current_metrics.gradient_norm_sq;
    const double energy_gradient_norm_sq =
        current_metrics.projected_gradient_norm_sq;
    if (relaxation_torque_confirmation_pending(ctx, current_torque_apm)) {
        mark_gpu_relax_pgbb_device_source_of_truth(ctx);
        out_stats.step = ctx.state.step_count;
        out_stats.time_seconds = 0.0;
        out_stats.dt_seconds = 0.0;
        if (!gpu_rk_finalize_step_stats_control_readback(ctx, out_stats, reason)) {
            error = reason;
            return FULLMAG_FEM_ERR_INTERNAL;
        }
        if (gpu_mtj_any_variational_active(ctx)) {
            out_stats.total_energy_joules = current_snapshot.total_energy_j;
        }
        gpu_rk_note_completed_final_reductions(ctx);
        out_stats.step = ctx.state.step_count;
        out_stats.time_seconds = 0.0;
        out_stats.dt_seconds = 0.0;
        out_stats.max_rhs_amplitude = 0.0;
        return FULLMAG_FEM_OK;
    }
    if (!gpu_rk_copy_component_device(
            gpu.fields.h_demag, gpu.rk.error, gpu.lifecycle.node_count, stream,
            "cudaMemcpyAsync GPU projected-gradient BB backup current H_demag", reason)) {
        return gpu_relax_restore_previous_magnetization_after_failure(
            ctx, stream, "current direct-energy snapshot failure", reason, error);
    }
    if (!gpu_rk_copy_component_device(
            gpu.fields.h_eff, gpu.relaxation.projected_gradient_accepted_h_eff,
            gpu.lifecycle.node_count, stream,
            "cudaMemcpyAsync GPU projected-gradient BB backup accepted H_eff", reason)) {
        return gpu_relax_restore_previous_magnetization_after_failure(
            ctx, stream, "current accepted H_eff snapshot failure", reason, error);
    }
    if (gradient_norm_sq == 0.0) {
        out_stats.step = ctx.state.step_count;
        out_stats.time_seconds = 0.0;
        out_stats.dt_seconds = 0.0;
        mark_gpu_relax_pgbb_device_source_of_truth(ctx);
        if (!gpu_rk_finalize_step_stats_control_readback(ctx, out_stats, reason)) {
            error = reason;
            return FULLMAG_FEM_ERR_INTERNAL;
        }
        if (gpu_mtj_any_variational_active(ctx)) {
            out_stats.total_energy_joules = current_snapshot.total_energy_j;
        }
        out_stats.max_rhs_amplitude = 0.0;
        const bool degenerate_gradient_stagnation =
            relaxation_degenerate_gradient_requires_stagnation(
                ctx,
                current_torque_apm);
        set_stage_completion(
            ctx,
            FULLMAG_FEM_STAGE_STOP_REASON_GRADIENT,
            degenerate_gradient_stagnation
                ? "numerical_stagnation"
                : "tangent_gradient_norm_sq",
            degenerate_gradient_stagnation
                ? 1.0
                : gradient_norm_sq,
            0.0);
        return FULLMAG_FEM_OK;
    }

    double trial_step = kDefaultStepSize;
    if (std::isfinite(ctx.relaxation.step_size) &&
        ctx.relaxation.step_size > 0.0) {
        trial_step =
            std::clamp(ctx.relaxation.step_size, kMinStepSize, kMaxStepSize);
    }
    double last_trial_energy_j = current_energy;
    // Preserve k[0] as the physical gradient for transported BB curvature
    // and stopping. Only the retraction direction is preconditioned.
    const FemGpuComponentField *trial_gradient = &gpu.rk.k[0];
    double active_descent_dot_gradient = energy_gradient_norm_sq;
    double angle_maxima[2] = {current_metrics.max_speed_sq, current_metrics.max_inward};
    GpuBbExchangeMassStatus bb_status{};
    gpu_bb_exchange_mass_resolve(ctx, bb_status);
    if (bb_status.requested_policy == 2u && !bb_status.resolved_enabled) {
        reason = std::string("FEM GPU BB exchange_mass preconditioner unavailable: ") +
            (bb_status.fallback_reason != nullptr && bb_status.fallback_reason[0] != '\0'
                ? bb_status.fallback_reason
                : "unavailable");
        return gpu_relax_restore_previous_magnetization_after_failure(
            ctx, stream, "exchange-mass direction unavailable", reason, error);
    }
    const bool precondition = bb_status.resolved_enabled;
    if (precondition) {
#if FULLMAG_HAS_MFEM_STACK
        const auto begin = std::chrono::steady_clock::now();
        auto &workspace = gpu.relaxation.bb_exchange_mass;
        if (!workspace) {
            return gpu_relax_restore_previous_magnetization_after_failure(
                ctx, stream, "exchange-mass direction unavailable",
                "the backend did not prepare its BB workspace", error);
        }
        double direction_dot_gradient = 0.0;
        if (!gpu_bb_exchange_mass_solve_and_project(
                *workspace,
                gpu.rk.m_backup,
                gpu.rk.k[0],
                gpu.materials.ms,
                gpu.mesh_metrics.lumped_mass,
                gpu_relax_pgbb_node_mask(ctx),
                gpu.mesh_regions.has_periodic_reduced_nodes,
                gpu.mesh_regions.periodic_representative_nodes,
                gpu.reductions.scalar_workspace,
                gpu.reductions.scalar_result,
                gpu.reductions.temp_storage,
                static_cast<size_t>(gpu.reductions.temp_storage_bytes),
                blocks,
                trial_step,
                reinterpret_cast<void *>(stream),
                ctx.transfer_audit.audit,
                direction_dot_gradient,
                reason,
                angle_maxima)) {
            return gpu_relax_restore_previous_magnetization_after_failure(
                ctx, stream, "exchange-mass direction solve failure", reason, error);
        }
        const auto &z = gpu_bb_exchange_mass_direction(*workspace);
        if (direction_dot_gradient > 0.0) {
            trial_gradient = &z;
            active_descent_dot_gradient = direction_dot_gradient;
        }
        // Same safeguard as CPU: a non-descent projected direction restarts
        // with the raw GPU gradient. This never invokes a CPU operator.
        gpu.relaxation.bb_preconditioner_wall_time_ns = static_cast<uint64_t>(
            std::chrono::duration_cast<std::chrono::nanoseconds>(
                std::chrono::steady_clock::now() - begin).count());
#else
        reason = "FEM GPU BB exchange-mass requires the MFEM stack";
        return gpu_relax_restore_previous_magnetization_after_failure(
            ctx, stream, "exchange-mass unavailable", reason, error);
#endif
    }
    trial_step = relaxation::pgbb_step_from_maxima(trial_step, angle_maxima[0], angle_maxima[1]);
    if (!std::isfinite(trial_step) || trial_step <= 0.0) {
        return gpu_relax_restore_previous_magnetization_after_failure(
            ctx, stream, "invalid GPU PG-BB direction", "invalid angular step bound", error);
    }
    uint32_t backtracks = 0;
    uint32_t logical_rhs_evaluations = 1u;
    uint32_t refinement_rhs_evaluations = 0u;
    bool line_search_accepted = false;
    GpuDirectEnergySnapshot accepted_trial_snapshot{};
    relaxation::EnergyDifference last_direct_difference{};
    double accepted_armijo_increment_rhs_j = 0.0;
    double last_armijo_increment_rhs_j = 0.0;
    relaxation::ArmijoDifferenceDecision last_armijo_decision =
        relaxation::ArmijoDifferenceDecision::Reject;
    bool last_refinement_attempted = false;
    bool last_refinement_accepted = false;
    double last_local_direct_delta = 0.0;
    double last_endpoint_residual_delta = 0.0;
    double last_endpoint_residual_operand_absolute_sum = 0.0;
    double last_direct_local_component = 0.0;
    double last_direct_exchange_component = 0.0;
    double last_direct_interfacial_dmi_component = 0.0;
    double last_direct_bulk_dmi_component = 0.0;
    bool last_unchanged = false;
    bool every_permitted_trial_unchanged = true;
    {
        FULLMAG_NVTX_RANGE("fem.relax.armijo");
        struct GpuMechTrialScope {
            Context &c;
            explicit GpuMechTrialScope(Context &ctx_in) : c(ctx_in) {
                if (gpu_mechanics_is_active(c)) c.gpu_mechanics->in_direct_minimizer_trial = true;
            }
            ~GpuMechTrialScope() {
                if (gpu_mechanics_is_active(c)) c.gpu_mechanics->in_direct_minimizer_trial = false;
            }
        } mech_trial_scope(ctx);
        while (true) {
            fullmag_cuda_relax_retract_field(
                gpu.rk.m_backup.x,
                gpu.rk.m_backup.y,
                gpu.rk.m_backup.z,
                trial_gradient->x,
                trial_gradient->y,
                trial_gradient->z,
                gpu_relax_pgbb_node_mask(ctx),
                -trial_step,
                gpu.rk.m_stage.x,
                gpu.rk.m_stage.y,
                gpu.rk.m_stage.z,
                n,
                stream);
            if (gpu.mesh_regions.has_periodic_reduced_nodes) {
                fullmag_cuda_relax_project_static_periodic_field(
                    gpu.rk.m_stage.x,
                    gpu.rk.m_stage.y,
                    gpu.rk.m_stage.z,
                    gpu.mesh_regions.periodic_representative_nodes,
                    n,
                    stream);
            }
            gpu_relax_pgbb_project_frozen_reference(
                ctx, gpu.rk.m_stage, stream);
            if (!cuda_launch_ok("launch GPU projected-gradient BB trial retraction", reason)) {
                return gpu_relax_restore_previous_magnetization_after_failure(
                    ctx,
                    stream,
                    "trial retraction failure",
                    reason,
                    error);
            }
            if (!gpu_direct_minimizer_precompute_representable_chord_increment(
                    ctx,
                    stream,
                    n,
                    blocks,
                    gpu.rk.m_backup,
                    gpu.rk.m_stage,
                    gpu.relaxation.projected_gradient_accepted_h_eff,
                    reason)) {
                return gpu_relax_restore_previous_magnetization_after_failure(
                    ctx,
                    stream,
                    "trial representable-chord reduction failure",
                    reason,
                    error);
            }
            bool armijo = false;
            if (!gpu_rk_copy_component_device(
                    gpu.rk.m_stage,
                    gpu.magnetization.m,
                    gpu.lifecycle.node_count,
                    stream,
                    "cudaMemcpyAsync GPU projected-gradient BB trial m",
                    reason) ||
                !gpu_relax_compute_effective_field_and_energy_terms(
                    ctx,
                    stream,
                    n,
                    blocks,
                    reason)) {
                return gpu_relax_restore_previous_magnetization_after_failure(
                    ctx,
                    stream,
                    "trial effective-field/energy evaluation failure",
                    reason,
                    error);
            }
            logical_rhs_evaluations += 1u;

            GpuDirectArmijoResult armijo_result{};
            if (!gpu_direct_minimizer_armijo_evaluate(
                    ctx, stream, n, blocks, gpu.rk.m_backup, gpu.rk.error,
                    current_snapshot, kArmijoCoefficient, true, armijo_result,
                    reason)) {
                return gpu_relax_restore_previous_magnetization_after_failure(
                    ctx, stream, "trial direct-energy evaluation failure", reason, error);
            }
            last_direct_difference = armijo_result.difference;
            const double armijo_rhs = armijo_result.armijo_rhs_j;
            last_armijo_increment_rhs_j = armijo_rhs;
            last_local_direct_delta = armijo_result.local_delta_j;
            last_endpoint_residual_delta =
                armijo_result.endpoint_residual_delta_j;
            last_endpoint_residual_operand_absolute_sum =
                armijo_result.endpoint_residual_operand_absolute_sum_j;
            last_direct_local_component = armijo_result.local_delta_j;
            last_direct_exchange_component = armijo_result.exchange_delta_j;
            last_direct_interfacial_dmi_component =
                armijo_result.interfacial_dmi_delta_j;
            last_direct_bulk_dmi_component = armijo_result.bulk_dmi_delta_j;
            last_armijo_decision = armijo_result.decision;
            last_refinement_attempted = armijo_result.refinement_attempted;
            last_refinement_accepted = false;
            if (last_refinement_attempted &&
                !gpu_direct_armijo_refine(
                    ctx,
                    stream,
                    n,
                    blocks,
                    gpu.rk.m_backup,
                    gpu.rk.m_stage,
                    gpu.rk.error,
                    armijo_rhs,
                    armijo_result,
                    reason)) {
                return gpu_relax_restore_previous_magnetization_after_failure(
                    ctx, stream, "trial direct-energy refinement failure", reason, error);
            }
            last_refinement_accepted = armijo_result.refinement_accepted;
            refinement_rhs_evaluations +=
                armijo_result.refinement_rhs_evaluations;
            last_trial_energy_j = armijo_result.trial_snapshot.total_energy_j;
            if (!std::isfinite(last_trial_energy_j)) {
                return gpu_relax_restore_previous_magnetization_after_failure(
                    ctx,
                    stream,
                    "trial direct-energy validation failure",
                    "GPU projected-gradient BB produced non-finite total energy",
                    error);
            }
            const bool trial_unchanged =
                armijo_result.trial_active_state_unchanged;
            last_unchanged = trial_unchanged;
            every_permitted_trial_unchanged =
                every_permitted_trial_unchanged && trial_unchanged;
            armijo = !trial_unchanged &&
                (armijo_result.decision == relaxation::ArmijoDifferenceDecision::Accept ||
                 last_refinement_accepted);
            if (armijo) {
                last_direct_difference = armijo_result.difference;
                accepted_armijo_increment_rhs_j = armijo_rhs;
                accepted_trial_snapshot = armijo_result.trial_snapshot;
            }
            if (armijo) {
                line_search_accepted = true;
                break;
            }
            if (backtracks >= kMaxBacktracks) {
                break;
            }
            trial_step *= 0.5;
            backtracks += 1;
        }
    }
    if (!line_search_accepted) {
        if (every_permitted_trial_unchanged) {
            mark_gpu_relax_pgbb_device_source_of_truth(ctx);
            out_stats.step = ctx.state.step_count;
            out_stats.time_seconds = 0.0;
            out_stats.dt_seconds = 0.0;
            out_stats.rejected_attempts = backtracks;
            out_stats.rhs_evaluations = logical_rhs_evaluations;
            if (!gpu_rk_finalize_step_stats_control_readback(ctx, out_stats, reason)) {
                error = reason;
                return FULLMAG_FEM_ERR_INTERNAL;
            }
            if (gpu_mtj_any_variational_active(ctx)) {
                out_stats.total_energy_joules = current_snapshot.total_energy_j;
            }
            out_stats.step = ctx.state.step_count;
            out_stats.time_seconds = 0.0;
            out_stats.dt_seconds = 0.0;
            out_stats.max_rhs_amplitude = 0.0;
            out_stats.rejected_attempts = backtracks;
            out_stats.rhs_evaluations = logical_rhs_evaluations;
            relaxation::publish_representability_stationary_completion(ctx);
            return FULLMAG_FEM_OK;
        }
        const double armijo_rhs =
            current_energy + last_armijo_increment_rhs_j;
        const double torque_tolerance_apm =
            ctx.stage_completion.relax_stop.has_torque_tolerance_apm != 0
            ? ctx.stage_completion.relax_stop.torque_tolerance_apm
            : std::numeric_limits<double>::quiet_NaN();
        const std::string original_error =
            "GPU projected-gradient BB failed Armijo line search after " +
            std::to_string(backtracks) +
            " backtracks; " +
            relaxation::armijo_failure_summary(
                "gpu", ctx.state.step_count, last_unchanged,
                last_direct_difference, last_armijo_increment_rhs_j) +
            " current_energy_j=" +
            format_gpu_relax_pgbb_scalar(current_energy) +
            " last_trial_energy_j=" +
            format_gpu_relax_pgbb_scalar(last_trial_energy_j) +
            " armijo_rhs_j=" + format_gpu_relax_pgbb_scalar(armijo_rhs) +
            " direct_delta_j=" +
            format_gpu_relax_pgbb_scalar(last_direct_difference.delta_joules) +
            " direct_local_component_j=" +
            format_gpu_relax_pgbb_scalar(last_direct_local_component) +
            " direct_exchange_component_j=" +
            format_gpu_relax_pgbb_scalar(last_direct_exchange_component) +
            " direct_interfacial_dmi_component_j=" +
            format_gpu_relax_pgbb_scalar(
                last_direct_interfacial_dmi_component) +
            " direct_bulk_dmi_component_j=" +
            format_gpu_relax_pgbb_scalar(last_direct_bulk_dmi_component) +
            " endpoint_residual_delta_j=" +
            format_gpu_relax_pgbb_scalar(
                last_endpoint_residual_delta) +
            " endpoint_residual_operand_absolute_sum_j=" +
            format_gpu_relax_pgbb_scalar(
                last_endpoint_residual_operand_absolute_sum) +
            " direct_roundoff_bound_j=" +
            format_gpu_relax_pgbb_scalar(last_direct_difference.roundoff_bound_joules) +
            " direct_armijo_decision=" +
            std::to_string(static_cast<int>(last_armijo_decision)) +
            " direct_refinement_attempted=" +
            std::to_string(last_refinement_attempted) +
            " direct_refinement_accepted=" +
            std::to_string(last_refinement_accepted) +
            " last_trial_step=" + format_gpu_relax_pgbb_scalar(trial_step) +
            " gradient_norm_sq=" +
            format_gpu_relax_pgbb_scalar(gradient_norm_sq) +
            " energy_gradient_norm_sq=" +
            format_gpu_relax_pgbb_scalar(energy_gradient_norm_sq) +
            " current_torque_apm=" +
            format_gpu_relax_pgbb_scalar(current_torque_apm) +
            " torque_tolerance_apm=" +
            format_gpu_relax_pgbb_scalar(torque_tolerance_apm) +
            " torque_confirmation_count=" +
            std::to_string(ctx.stage_completion.relax_torque_confirmation_count) +
            " armijo_increment_rhs_j=" +
            format_gpu_relax_pgbb_scalar(last_armijo_increment_rhs_j) +
            " direct_delta_over_step_j_per_m_per_a=" +
            format_gpu_relax_pgbb_scalar(
                last_direct_difference.delta_joules / trial_step) +
            " predicted_directional_derivative_j_per_m_per_a=" +
            format_gpu_relax_pgbb_scalar(-active_descent_dot_gradient) +
            " direct_local_delta_j=" +
            format_gpu_relax_pgbb_scalar(last_local_direct_delta) +
            " residual_delta_j=" +
            format_gpu_relax_pgbb_scalar(last_endpoint_residual_delta);
        return gpu_relax_restore_previous_magnetization_after_failure(
            ctx,
            stream,
            "exhausted Armijo line search",
            original_error,
            error);
    }

    // Rollback captured *after* the accepted line search (unlike NCG which
    // captures before).  PGBB only needs metadata rollback (step_size, use_bb1,
    // reset_consecutive) if the post-acceptance BB curvature or stats finalization
    // fails — the magnetization is already correct on device from the line search
    // and m_backup still holds the pre-step state for device-level restore.
    const GpuRelaxPgbbRollbackState rollback =
        capture_gpu_relax_pgbb_rollback_state(ctx);
    if (gpu_mechanics_is_active(ctx) &&
        !commit_gpu_mechanics_quasistatic_accepted(ctx, gpu.magnetization.m, reason)) {
        return gpu_relax_restore_previous_magnetization_after_failure(
            ctx,
            stream,
            "accepted-step GPU mechanics commit failure",
            reason,
            error);
    }
    if (!gpu_relax_enqueue_accepted_bb_curvature_and_next_norms(
            ctx,
            stream,
            n,
            blocks,
            reason)) {
        return gpu_relax_restore_previous_magnetization_after_failure(
            ctx,
            stream,
            "accepted-step BB update failure",
            reason,
            error);
    }

    mark_gpu_relax_pgbb_device_source_of_truth(ctx);
    gpu.rk.fsal_valid = false;
    ctx.relaxation.accepted_steps += 1;
    ctx.state.step_count += 1;
    ctx.state.current_time = 0.0;

    out_stats.step = ctx.state.step_count;
    out_stats.time_seconds = 0.0;
    out_stats.dt_seconds = 0.0;
    out_stats.rejected_attempts = backtracks;
    out_stats.rhs_evaluations =
        logical_rhs_evaluations + refinement_rhs_evaluations;
    double accepted_tail[kGpuPgbbAcceptedTailSlots] = {};
    if (!gpu_rk_finalize_step_stats_control_readback_with_scalar_tail_reuse_energy(
            ctx,
            out_stats,
            accepted_tail,
            kGpuPgbbAcceptedTailSlots,
            reason)) {
        return gpu_relax_restore_accepted_step_after_finalize_failure(
            ctx,
            stream,
            rollback,
            reason,
            error);
    }
    if (!gpu_relax_apply_bb_step_size_from_curvature(ctx, accepted_tail, reason)) {
        return gpu_relax_restore_accepted_step_after_finalize_failure(
            ctx,
            stream,
            rollback,
            reason,
            error);
    }
    out_stats.step = ctx.state.step_count;
    out_stats.time_seconds = 0.0;
    out_stats.dt_seconds = 0.0;
    out_stats.max_rhs_amplitude = 0.0;
    out_stats.rejected_attempts = backtracks;
    out_stats.rhs_evaluations =
        logical_rhs_evaluations + refinement_rhs_evaluations;
    if (gpu_mtj_any_variational_active(ctx)) {
        out_stats.total_energy_joules = accepted_trial_snapshot.total_energy_j;
    }
    const double accepted_energy_delta_upper_j =
        last_direct_difference.delta_joules +
        last_direct_difference.roundoff_bound_joules;
    const double armijo_increment_rhs_j = accepted_armijo_increment_rhs_j;
    if (!std::isfinite(accepted_energy_delta_upper_j) ||
        !std::isfinite(armijo_increment_rhs_j) ||
        !(accepted_energy_delta_upper_j <= armijo_increment_rhs_j &&
          armijo_increment_rhs_j <= 0.0)) {
        return gpu_relax_restore_accepted_step_after_finalize_failure(
            ctx,
            stream,
            rollback,
            "GPU projected-gradient BB accepted Armijo proof is invalid",
            error);
    }
    ctx.relaxation.accepted_energy_proof.available = true;
    ctx.relaxation.accepted_energy_proof.delta_j =
        last_direct_difference.delta_joules;
    ctx.relaxation.accepted_energy_proof.roundoff_bound_j =
        last_direct_difference.roundoff_bound_joules;
    ctx.relaxation.accepted_energy_proof.delta_upper_j =
        accepted_energy_delta_upper_j;
    ctx.relaxation.accepted_energy_proof.armijo_rhs_j = armijo_increment_rhs_j;
    // The direct minimizer already evaluated its device energy, gradient and
    // field reductions. Its finalizer only reads those control scalars, unlike
    // the RK finalizer that both evaluates and records the reductions.
    gpu_rk_note_completed_final_reductions(ctx);
    if (precondition) {
        out_stats.relaxation_preconditioner_wall_time_ns = gpu.relaxation.bb_preconditioner_wall_time_ns;
        out_stats.relaxation_preconditioner_cache_hits = gpu.relaxation.bb_preconditioner_cache_hits;
        out_stats.relaxation_preconditioner_cache_misses = gpu.relaxation.bb_preconditioner_cache_misses;
    }
    // Refinement restores the ordinary solver configuration, but leaves fields
    // evaluated at the refined tolerance. Never publish those as ordinary.
    FemGpuPgbbFieldKey accepted_key{};
    const auto &stop = ctx.stage_completion.relax_stop;
    const bool torque_confirmation_due = stop.has_torque_tolerance_apm != 0 &&
        out_stats.max_torque_Apm <= stop.torque_tolerance_apm;
    if (!last_refinement_attempted && !torque_confirmation_due && field_evaluation_time_s == 0.0 &&
        gpu_relax_pgbb_field_reuse_key(ctx, accepted_key)) {
        auto &token = gpu.relaxation.pgbb_accepted_field;
        token.key = accepted_key;
        token.valid = true;
        const double next_gradient_norm_sq = accepted_tail[3];
        const double next_projected_gradient_norm_sq = accepted_tail[4];
        const bool cached_metrics_valid =
            std::isfinite(accepted_trial_snapshot.total_energy_j) &&
            std::isfinite(out_stats.max_torque_Apm) &&
            out_stats.max_torque_Apm >= 0.0 &&
            std::isfinite(out_stats.max_effective_field_amplitude) &&
            out_stats.max_effective_field_amplitude >= 0.0 &&
            std::isfinite(out_stats.max_demag_field_amplitude) &&
            out_stats.max_demag_field_amplitude >= 0.0 &&
            std::isfinite(next_gradient_norm_sq) &&
            next_gradient_norm_sq >= 0.0 &&
            std::isfinite(next_projected_gradient_norm_sq) &&
            next_projected_gradient_norm_sq >= 0.0 &&
            std::all_of(
                accepted_trial_snapshot.terms_j.begin() +
                    static_cast<size_t>(GpuFinalScalarSlot::ExchangeEnergy),
                accepted_trial_snapshot.terms_j.begin() +
                    static_cast<size_t>(GpuFinalScalarSlot::MagnetoelasticEnergy) + 1,
                [](double value) { return std::isfinite(value); });
        token.has_cached_metrics = cached_metrics_valid;
        if (cached_metrics_valid) {
            token.cached_total_energy_j = accepted_trial_snapshot.total_energy_j;
            token.cached_energy_terms_j = accepted_trial_snapshot.terms_j;
            token.cached_energy_terms_j[static_cast<size_t>(GpuFinalScalarSlot::MaxHEff)] =
                out_stats.max_effective_field_amplitude;
            token.cached_energy_terms_j[static_cast<size_t>(GpuFinalScalarSlot::MaxHDemag)] =
                out_stats.max_demag_field_amplitude;
            token.cached_energy_terms_j[static_cast<size_t>(GpuFinalScalarSlot::MaxTorque)] =
                out_stats.max_torque_Apm;
            token.cached_max_torque_apm = out_stats.max_torque_Apm;
            token.cached_max_effective_field_amplitude =
                out_stats.max_effective_field_amplitude;
            token.cached_max_demag_field_amplitude =
                out_stats.max_demag_field_amplitude;
            token.cached_max_speed_sq = accepted_tail[5];
            token.cached_max_inward = accepted_tail[6];
            token.cached_gradient_norm_sq = next_gradient_norm_sq;
            token.cached_projected_gradient_norm_sq = next_projected_gradient_norm_sq;
        }
    }
    return FULLMAG_FEM_OK;
#else
    (void)ctx;
    error = "GPU projected-gradient BB relaxation requires FULLMAG_HAS_CUDA_RUNTIME=1";
    return FULLMAG_FEM_ERR_UNAVAILABLE;
#endif
}

} // namespace fullmag::fem
