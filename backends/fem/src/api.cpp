/*
 * FEM C ABI facade source contract.
 *
 * This source owns the exported fullmag_fem_* ABI entrypoints, handle/global
 * error propagation, high-level backend lifetime calls, step/observe/state C
 * wrappers, ABI snapshot handle scheduling/destruction, and ABI-level
 * unavailable-path errors. It does not own Context construction internals, MFEM runtime lifecycle, interaction physics, integrator stages, or transfer-audit policy.
 */

#include "core/demag_linear_solve_validation.hpp"
#include "gpu/cuda/reductions/object_average.hpp"
#include "fullmag_fem.h"
#include "fullmag_fem_mtj_eigen.h"
#include "fullmag_time_expression.h"

#include "backend_handle.hpp"
#include "context.hpp"
#include "core/fem_mesh.hpp"
#include "core/fem_material_runtime.hpp"
#include "cpu/mfem/relaxation/direct_energy_increment.hpp"
#include "cpu/mfem/interactions/demag.hpp"
#include "cpu/mfem/interactions/demag_poisson_sparse_export.hpp"
#include "cpu/mfem/interactions/demag_poisson_rf_blocks.hpp"
#include "cpu/mfem/interactions/dmi.hpp"
#include "cpu/mfem/interactions/dmi_workspace.hpp"
#include "cpu/mfem/interactions/exchange_runtime.hpp"
#include "cpu/mfem/interactions/magnetoelastic.hpp"
#include "cpu/mfem/mechanics/mechanics_runtime.hpp"
#include "cpu/mfem/interactions/transport_stage.hpp"
#include "cpu/mfem/runtime/availability.hpp"
#include "cpu/mfem/runtime/backend_lifecycle.hpp"
#include "cpu/mfem/integrators/adaptive_dt.hpp"
#include "cpu/mfem/runtime/backend_step.hpp"
#include "cpu/mfem/runtime/eigen_dense.hpp"
#include "cpu/mfem/runtime/hysteresis_supervisor.hpp"
#include "cpu/mfem/runtime/interrupt.hpp"
#include "cpu/mfem/runtime/mfem_host_access.hpp"
#include "cpu/mfem/runtime/mfem_device.hpp"
#include "cpu/mfem/runtime/mfem_mesh_builder.hpp"
#include "cpu/mfem/runtime/mpi_init.hpp"
#include "cpu/mfem/runtime/indexed_geometry.hpp"
#include "cpu/mfem/runtime/runtime_build_info.hpp"
#include "cpu/mfem/runtime/snapshot.hpp"
#include "cpu/mfem/runtime/stage_completion.hpp"
#include "cpu/mfem/runtime/state_io.hpp"
#include "frequency_domain/driven_response_solver.hpp"
#include "cpu/frequency_domain/operators/bernstein_tangent_transfer.hpp"
#include "frequency_domain/artifact_identity.hpp"
#include "frequency_domain/frequency_domain_contract.hpp"
#include "frequency_domain/linearization_state.hpp"
#include "frequency_domain/modal_gpu_krylov.hpp"
#include "frequency_domain/modal_eigen_solver.hpp"
#include "frequency_domain/canonical_digest.hpp"
#include "frequency_domain/modal_gpu_attestation_policy.hpp"
#include "frequency_domain/modal_gpu_attestation_runtime_identity.hpp"
#include "frequency_domain/mesh_symmetry_certificate.hpp"
#include "frequency_domain/operator_terms.hpp"
#include "frequency_domain/tangent_frame.hpp"
#include "cpu/frequency_domain/dispersive_nep/frequency_window.hpp"
#include "cpu/frequency_domain/operators/poisson_airbox_shared_domain.hpp"
#if FULLMAG_HAS_MFEM_STACK && defined(FULLMAG_FEM_WITH_SLEPC) && FULLMAG_FEM_WITH_SLEPC
#include "cpu/frequency_domain/magnon_polaron/magnon_polaron_slepc.hpp"
#endif
#include "gpu/cuda/demag_poisson/demag_predictor.hpp"
#include "gpu/cuda/demag_poisson/operators.hpp"
#include "gpu/cuda/demag_poisson/hypre_device_solver.hpp"
#include "gpu/cuda/demag_poisson/poisson.hpp"
#include "gpu/cuda/demag_poisson/stage_compute.hpp"
#include "gpu/cuda/fields/vector_field_kernels.hpp"
#include "gpu/cuda/integrators/rk/rk.hpp"
#include "gpu/cuda/interactions/dmi/dmi_csr_operator.hpp"
#include "gpu/cuda/relaxation/bb_exchange_mass.hpp"
#include "gpu/cuda/relaxation/relaxation_state.hpp"
#include "gpu/cuda/runtime/execution_receipt.hpp"
#include "gpu/cuda/runtime/gpu_state_runtime.hpp"
#include "gpu/cuda/runtime/performance_counters.hpp"
#include "gpu/cuda/interactions/zeeman/regional_field_kernels.cuh"
#include "gpu/cuda/state/gpu_state.hpp"
#if FULLMAG_HAS_CUDA_RUNTIME
#include "gpu/cuda/mechanics/mechanical_state.hpp"
#endif
#include "gpu/cuda/transfer/component_transfer.hpp"
#include "gpu/cuda/transfer/snapshot_pool.hpp"
#include "gpu/cuda/transfer/transfer_audit.hpp"
#if FULLMAG_HAS_MFEM_STACK
#include "gpu/cuda/demag_fem_bem/fem_bem.hpp"
#endif

#if FULLMAG_HAS_CUDA_RUNTIME
#include <cuda_runtime.h>
#endif

#if FULLMAG_HAS_MFEM_STACK
#include <mfem.hpp>
#endif

#include <algorithm>
#include <cctype>
#include <cmath>
#include <complex>
#include <cstddef>
#include <cstdio>
#include <cstdlib>
#include <cstdint>
#include <exception>
#include <iterator>
#include <limits>
#include <memory>
#include <mutex>
#include <new>
#include <string>
#include <string_view>
#include <utility>
#include <vector>

void fullmag_fem_set_global_error(const std::string &message);
void fullmag_fem_clear_global_error();
const char *fullmag_fem_get_global_error();
void fullmag_fem_set_handle_error(fullmag_fem_backend *handle, const std::string &message);

namespace {

struct DrivenResponseCAbiDemagTangentContext {
    const fullmag_fem_frequency_domain_driven_response_request *request;
    fullmag_fem_frequency_domain_apply_with_potential_callback apply_with_potential;
};

constexpr const char *kUnavailableMessage =
    "fullmag_fem native backend was built without the MFEM stack; rebuild with FULLMAG_USE_MFEM_STACK=ON and an installed MFEM toolchain";

#if FULLMAG_HAS_MFEM_STACK

constexpr std::uint64_t kMaxLocalNodeMapNodes = 4ull * 1024ull * 1024ull;
constexpr std::uint64_t kMaxLiveGeometryChunk = 4096ull;
constexpr std::uint64_t kLiveCellRecordWidth = 9ull;

struct LocalNodeMapSnapshot {
    std::uint64_t local_node_count = 0;
    std::uint64_t mfem_local_dof_count = 0;
    std::uint64_t mfem_true_dof_count = 0;
    std::uint64_t core_periodic_class_count = 0;
    std::uint64_t core_periodic_map_revision = 0;
    std::vector<std::uint32_t> local_to_mfem_dof;
    std::vector<std::uint32_t> local_to_core_class;
    std::vector<std::uint32_t> class_representatives;
};

static_assert(sizeof(fullmag_fem_local_node_map_v1) == 56u,
    "local-node map ABI layout changed");
static_assert(alignof(fullmag_fem_local_node_map_v1) == 8u,
    "local-node map ABI alignment changed");
static_assert(offsetof(fullmag_fem_local_node_map_v1, local_node_count) == 16u,
    "local-node map ABI count offset changed");
static_assert(offsetof(fullmag_fem_local_node_map_v1, core_periodic_map_revision) == 48u,
    "local-node map ABI revision offset changed");

static_assert(sizeof(fullmag_fem_vdw_thermo_llb_ext_v1) == 200u,
    "vdw_thermo_llb_ext_v1 ABI size changed");
static_assert(alignof(fullmag_fem_vdw_thermo_llb_ext_v1) == 8u,
    "vdw_thermo_llb_ext_v1 ABI alignment changed");
static_assert(offsetof(fullmag_fem_vdw_thermo_llb_ext_v1, exchange_stiffness_perp) == 16u,
    "vdw_thermo_llb_ext_v1 exchange_stiffness_perp offset changed");
static_assert(offsetof(fullmag_fem_vdw_thermo_llb_ext_v1, a_perp_field) == 48u,
    "vdw_thermo_llb_ext_v1 a_perp_field offset changed");
static_assert(offsetof(fullmag_fem_vdw_thermo_llb_ext_v1, allow_zero_ms) == 112u,
    "vdw_thermo_llb_ext_v1 allow_zero_ms offset changed");
static_assert(offsetof(fullmag_fem_vdw_thermo_llb_ext_v1, enable_llb) == 116u,
    "vdw_thermo_llb_ext_v1 enable_llb offset changed");
static_assert(offsetof(fullmag_fem_vdw_thermo_llb_ext_v1, tc_field) == 184u,
    "vdw_thermo_llb_ext_v1 tc_field offset changed");
static_assert(sizeof(fullmag_fem_plan_desc_v6) == 1736u,
    "fullmag_fem_plan_desc_v6 ABI size changed");
static_assert(alignof(fullmag_fem_plan_desc_v6) == 8u,
    "fullmag_fem_plan_desc_v6 ABI alignment changed");
static_assert(offsetof(fullmag_fem_plan_desc_v6, base) == 16u,
    "fullmag_fem_plan_desc_v6 base offset changed");

bool collect_local_node_map(
    const fullmag::fem::Context &ctx,
    LocalNodeMapSnapshot &snapshot,
    std::string &error)
{
    snapshot = {};
    error.clear();

    const std::uint64_t local_node_count = ctx.mesh.magnetization_dof_count();
    if (local_node_count == 0u ||
        local_node_count > kMaxLocalNodeMapNodes ||
        local_node_count > static_cast<std::uint64_t>(std::numeric_limits<int>::max()) ||
        local_node_count > static_cast<std::uint64_t>(std::numeric_limits<std::size_t>::max())) {
        error = "native local-node map requires a positive bounded MFEM-addressable node extent";
        return false;
    }
    if (ctx.base_plan.fe_order != 1u && ctx.base_plan.fe_order != 2u) {
        error = "native local-node map requires scalar H1 P1 or P2 magnetization";
        return false;
    }
    if (!ctx.mfem_context.ready || ctx.mfem_context.fes == nullptr) {
        error = "native local-node map requires a ready MFEM finite element space";
        return false;
    }

    mfem::FiniteElementSpace *fes = ctx.mfem_context.fes;
    if (ctx.mfem_context.mesh == nullptr || fes->GetMesh() != ctx.mfem_context.mesh) {
        error = "native local-node map MFEM space is not bound to the live context mesh";
        return false;
    }
    if (!fullmag::fem::verify_mfem_magnetization_ordering(ctx.mesh, *fes, ctx.base_plan.fe_order, error)) {
        return false;
    }

    const int mfem_local_dof_count = fes->GetNDofs();
    const int mfem_true_dof_count = fes->GetTrueVSize();
    if (mfem_local_dof_count <= 0 || mfem_true_dof_count <= 0 ||
        mfem_true_dof_count > mfem_local_dof_count ||
        static_cast<std::uint64_t>(mfem_local_dof_count) != local_node_count) {
        error = "native local-node map has invalid MFEM local/true DOF extents";
        return false;
    }

    fullmag::fem::PeriodicNodeMapView periodic_map;
    if (!fullmag::fem::bind_periodic_node_map(ctx, periodic_map, error)) {
        return false;
    }
    const std::uint64_t core_periodic_class_count =
        static_cast<std::uint64_t>(periodic_map.true_node_count);
    if (periodic_map.local_node_count != static_cast<std::size_t>(local_node_count) ||
        core_periodic_class_count == 0u ||
        core_periodic_class_count > local_node_count ||
        core_periodic_class_count >
            static_cast<std::uint64_t>(std::numeric_limits<std::uint32_t>::max()) ||
        (!periodic_map.reduced() &&
            (periodic_map.revision != 0u || core_periodic_class_count != local_node_count)) ||
        (periodic_map.reduced() &&
            (periodic_map.local_to_true == nullptr ||
             periodic_map.true_representatives == nullptr ||
             periodic_map.revision == 0u))) {
        error = "native local-node map has invalid core periodic map extents or revision";
        return false;
    }

    snapshot.local_node_count = local_node_count;
    snapshot.mfem_local_dof_count = static_cast<std::uint64_t>(mfem_local_dof_count);
    snapshot.mfem_true_dof_count = static_cast<std::uint64_t>(mfem_true_dof_count);
    snapshot.core_periodic_class_count = core_periodic_class_count;
    snapshot.core_periodic_map_revision = periodic_map.revision;
    snapshot.local_to_mfem_dof.resize(static_cast<std::size_t>(local_node_count));
    snapshot.local_to_core_class.resize(static_cast<std::size_t>(local_node_count));
    snapshot.class_representatives.resize(static_cast<std::size_t>(core_periodic_class_count));

    std::vector<std::uint8_t> seen_mfem_dofs(static_cast<std::size_t>(mfem_local_dof_count), 0u);
    mfem::Array<int> entity_dofs;
    for (std::uint64_t node = 0u; node < local_node_count; ++node) {
        if (node < ctx.mesh.n_nodes) {
            fes->GetVertexDofs(static_cast<int>(node), entity_dofs);
        } else {
            fes->GetEdgeInteriorDofs(static_cast<int>(node - ctx.mesh.n_nodes), entity_dofs);
        }
        if (entity_dofs.Size() != 1) {
            error = "native local-node map requires one scalar DOF per magnetic control";
            return false;
        }
        const int dof = entity_dofs[0];
        if (dof < 0 || dof >= mfem_local_dof_count ||
            dof != static_cast<int>(node) || seen_mfem_dofs[static_cast<std::size_t>(dof)] != 0u) {
            error = "native local-node map MFEM DOF ordering is not canonical identity";
            return false;
        }
        seen_mfem_dofs[static_cast<std::size_t>(dof)] = 1u;
        snapshot.local_to_mfem_dof[static_cast<std::size_t>(node)] =
            static_cast<std::uint32_t>(dof);
    }

    if (periodic_map.reduced()) {
        std::copy_n(
            periodic_map.local_to_true,
            static_cast<std::size_t>(local_node_count),
            snapshot.local_to_core_class.begin());
        std::copy_n(
            periodic_map.true_representatives,
            static_cast<std::size_t>(core_periodic_class_count),
            snapshot.class_representatives.begin());
    } else {
        for (std::uint32_t node = 0u; node < local_node_count; ++node) {
            snapshot.local_to_core_class[static_cast<std::size_t>(node)] = node;
            snapshot.class_representatives[static_cast<std::size_t>(node)] = node;
        }
    }

    std::vector<std::uint8_t> seen_core_classes(
        static_cast<std::size_t>(core_periodic_class_count), 0u);
    for (std::uint32_t core_class : snapshot.local_to_core_class) {
        if (static_cast<std::uint64_t>(core_class) >= core_periodic_class_count) {
            error = "native local-node map contains an out-of-range core periodic class";
            return false;
        }
        seen_core_classes[static_cast<std::size_t>(core_class)] = 1u;
    }
    for (std::size_t core_class = 0u;
         core_class < static_cast<std::size_t>(core_periodic_class_count);
         ++core_class) {
        const std::uint32_t representative = snapshot.class_representatives[core_class];
        if (static_cast<std::uint64_t>(representative) >= local_node_count ||
            snapshot.local_to_core_class[static_cast<std::size_t>(representative)] !=
                static_cast<std::uint32_t>(core_class) ||
            seen_core_classes[core_class] == 0u) {
            error = "native local-node map core periodic representative is inconsistent";
            return false;
        }
    }
    return true;
}

bool map_output_buffers_overlap(
    const std::uint32_t *first,
    std::uint64_t first_len,
    const std::uint32_t *second,
    std::uint64_t second_len)
{
    const std::uintptr_t first_address = reinterpret_cast<std::uintptr_t>(first);
    const std::uintptr_t second_address = reinterpret_cast<std::uintptr_t>(second);
    const std::uintptr_t first_bytes =
        static_cast<std::uintptr_t>(first_len * sizeof(std::uint32_t));
    const std::uintptr_t second_bytes =
        static_cast<std::uintptr_t>(second_len * sizeof(std::uint32_t));
    if (first_address <= second_address) {
        return second_address - first_address < first_bytes;
    }
    return first_address - second_address < second_bytes;
}

fullmag_fem_local_node_map_v1 local_node_map_metadata(const LocalNodeMapSnapshot &snapshot)
{
    fullmag_fem_local_node_map_v1 metadata{};
    metadata.abi_version = FULLMAG_FEM_LOCAL_NODE_MAP_V1_ABI_VERSION;
    metadata.struct_size = sizeof(metadata);
    metadata.state_space = FULLMAG_FEM_REPRESENTATION_SPACE_LOCAL_NODE_AOS;
    metadata.reserved0 = 0u;
    metadata.local_node_count = snapshot.local_node_count;
    metadata.mfem_local_dof_count = snapshot.mfem_local_dof_count;
    metadata.mfem_true_dof_count = snapshot.mfem_true_dof_count;
    metadata.core_periodic_class_count = snapshot.core_periodic_class_count;
    metadata.core_periodic_map_revision = snapshot.core_periodic_map_revision;
    return metadata;
}

template <typename T>
bool valid_geometry_output_span(const T *pointer, std::uint64_t length)
{
    const auto address = reinterpret_cast<std::uintptr_t>(pointer);
    return pointer != nullptr && address % alignof(T) == 0u &&
        length <= (std::numeric_limits<std::uintptr_t>::max() - address) / sizeof(T);
}

#endif

uint32_t gpu_execution_class_to_abi(fullmag::fem::FemGpuExecutionClass execution_class) {
    switch (execution_class) {
    case fullmag::fem::FemGpuExecutionClass::Unknown:
        return FULLMAG_FEM_GPU_EXECUTION_UNKNOWN;
    case fullmag::fem::FemGpuExecutionClass::DeviceResident:
        return FULLMAG_FEM_GPU_EXECUTION_DEVICE_RESIDENT;
    case fullmag::fem::FemGpuExecutionClass::GpuOperatorHostSolver:
        return FULLMAG_FEM_GPU_EXECUTION_GPU_OPERATOR_HOST_SOLVER;
    case fullmag::fem::FemGpuExecutionClass::HybridCpuPoisson:
        return FULLMAG_FEM_GPU_EXECUTION_HYBRID_CPU_POISSON;
    case fullmag::fem::FemGpuExecutionClass::Cpu:
        return FULLMAG_FEM_GPU_EXECUTION_CPU;
    default:
        return FULLMAG_FEM_GPU_EXECUTION_UNKNOWN;
    }
}

void apply_demag_solver_policy_to_step_stats(
    const fullmag::fem::Context &ctx,
    fullmag_fem_step_stats &stats)
{
    // No AMG profile when no AMG ran: the cuDSS direct solve builds none.
    if (!ctx.demag.enabled ||
        ctx.demag.solver.preconditioner != FULLMAG_FEM_PRECONDITIONER_AMG ||
        fullmag::fem::gpu_demag_is_direct(fullmag::fem::gpu_demag_poisson_linear_solver(ctx))) {
        stats.demag_amg_relax_type = 0;
        stats.demag_amg_coarsening = 0;
        stats.demag_amg_interpolation = 0;
        stats.demag_amg_aggressive_coarsening = 0;
        stats.demag_amg_strength_threshold = 0.0;
        stats.demag_amg_strength_threshold_is_set = 0;
        stats.demag_amg_max_levels = 0;
        stats.demag_amg_max_levels_is_set = 0;
        return;
    }
    const auto &policy = ctx.demag.amg_policy;
    stats.demag_amg_relax_type = policy.relax_type;
    stats.demag_amg_coarsening = policy.coarsening;
    stats.demag_amg_interpolation = policy.interpolation;
    stats.demag_amg_aggressive_coarsening = policy.aggressive_coarsening;
    stats.demag_amg_strength_threshold = policy.strength_threshold;
    stats.demag_amg_strength_threshold_is_set = policy.strength_threshold_is_set ? 1 : 0;
    stats.demag_amg_max_levels = policy.max_levels;
    stats.demag_amg_max_levels_is_set = policy.max_levels_is_set ? 1 : 0;
}

bool apply_device_demag_tangent_with_potential_f64(
    fullmag::fem::Context &ctx,
    const double *delta_m_xyz,
    uint64_t delta_m_len,
    double *out_delta_h_demag_xyz,
    uint64_t out_len,
    double *out_delta_phi,
    uint64_t out_phi_len,
    std::string &error)
{
#if FULLMAG_HAS_CUDA_RUNTIME
    const uint64_t node_count = static_cast<uint64_t>(ctx.mesh.n_nodes);
    const uint64_t expected_vector_len = node_count * 3ull;
    if (!ctx.gpu_state.device.lifecycle.allocated ||
        ctx.poisson_demag.gpu_demag_mode != FULLMAG_FEM_GPU_DEMAG_DEVICE_HYPRE_POISSON) {
        error = "device demag tangent-with-potential requires allocated strict GPU device_hypre_poisson state";
        return false;
    }
    if (delta_m_xyz == nullptr || out_delta_h_demag_xyz == nullptr || out_delta_phi == nullptr) {
        error = "device demag tangent-with-potential received null buffers";
        return false;
    }
    if (delta_m_len != expected_vector_len ||
        out_len < expected_vector_len ||
        out_phi_len != node_count) {
        error = "device demag tangent-with-potential buffer lengths must match the backend mesh";
        return false;
    }
    if (ctx.gpu_state.device.demag_poisson.poisson_solution == nullptr) {
        error = "device demag tangent-with-potential requires a device scalar-potential buffer";
        return false;
    }
    if (ctx.gpu_state.device.rk.m_stage.x == nullptr ||
        ctx.gpu_state.device.rk.m_stage.y == nullptr ||
        ctx.gpu_state.device.rk.m_stage.z == nullptr) {
        error = "device demag tangent-with-potential requires allocated GPU RK scratch for delta_m";
        return false;
    }
    if (!fullmag::fem::gpu_component_upload_aos(
            ctx.gpu_state.device.lifecycle,
            ctx.gpu_state.device.rk.m_stage,
            delta_m_xyz,
            delta_m_len,
            "frequency-domain delta_m",
            ctx.transfer_audit.audit,
            error)) {
        error = "device demag tangent-with-potential delta_m upload failed: " + error;
        return false;
    }
    const cudaError_t upload_status = cudaDeviceSynchronize();
    if (upload_status != cudaSuccess) {
        error = std::string("device demag tangent-with-potential delta_m upload synchronize failed: ") +
            cudaGetErrorString(upload_status);
        return false;
    }
    if (!fullmag::fem::compute_device_demag_for_device_stage_fresh(
            ctx,
            ctx.gpu_state.device.rk.m_stage,
            ctx.gpu_state.cuda.compute_stream,
            fullmag::fem::GpuDemagApplyRequest{
                true,
                fullmag::fem::GpuDemagEvaluationMode::FieldOnly,
                fullmag::fem::GpuDemagSolvePurpose::FrequencyTangent},
            error)) {
        error = "device demag tangent-with-potential Poisson solve failed: " + error;
        return false;
    }
    ctx.gpu_state.device.rk.fsal_valid = false;
    std::vector<double> delta_h_demag;
    const bool use_packed_download =
        ctx.gpu_state.cuda.compute_stream != nullptr &&
        (ctx.gpu_state.device.lifecycle.dof_len == 0 ||
            (ctx.gpu_state.device.packed_field_download.aos_device != nullptr &&
             ctx.gpu_state.device.packed_field_download.dof_len ==
                 ctx.gpu_state.device.lifecycle.dof_len));
    if (use_packed_download) {
        if (!fullmag::fem::gpu_state_download_component_aos_packed(
                ctx.gpu_state.device,
                ctx.gpu_state.device.fields.h_demag,
                delta_h_demag,
                ctx.transfer_audit.audit,
                ctx.gpu_state.cuda.compute_stream,
                "frequency-domain delta_H_demag",
                error)) {
            error = "device demag tangent-with-potential H_demag download failed: " + error;
            return false;
        }
    } else {
        const cudaError_t stream_status =
            cudaStreamSynchronize(reinterpret_cast<cudaStream_t>(ctx.gpu_state.cuda.compute_stream));
        if (stream_status != cudaSuccess) {
            error = std::string("device demag tangent-with-potential stream synchronize failed: ") +
                cudaGetErrorString(stream_status);
            return false;
        }
        if (!fullmag::fem::gpu_state_download_component_aos(
                ctx.gpu_state.device,
                ctx.gpu_state.device.fields.h_demag,
                delta_h_demag,
                ctx.transfer_audit.audit,
                "frequency-domain delta_H_demag",
                error)) {
            error = "device demag tangent-with-potential H_demag download failed: " + error;
            return false;
        }
    }
    if (delta_h_demag.size() != static_cast<std::size_t>(expected_vector_len)) {
        error = "device demag tangent-with-potential H_demag download returned mismatched length";
        return false;
    }
    const double *phi_source = nullptr;
#if FULLMAG_HAS_MFEM_STACK && defined(MFEM_USE_MPI)
    auto *workspace = fullmag::fem::workspace_ptr(ctx);
    if (workspace == nullptr || workspace->x_par == nullptr) {
        error = "device demag tangent-with-potential requires a solved Hypre true-DOF potential";
        return false;
    }
    auto *gf_potential =
        static_cast<mfem::GridFunction *>(ctx.poisson_demag.gf_potential);
    if (gf_potential == nullptr) {
        error = "device demag tangent-with-potential requires an initialized nodal scalar-potential field";
        return false;
    }
    mfem::Vector full_phi;
    full_phi.SetSize(static_cast<int>(node_count));
    const double *reduced_phi = fullmag::fem::audited_host_read(*workspace->x_par);
    if (ctx.mesh.periodic_reduced_node.size() == static_cast<std::size_t>(node_count) &&
        ((!ctx.poisson_demag.periodic_potential_reduced_dof.empty() &&
          ctx.poisson_demag.periodic_potential_reduced_dof_count == workspace->rhs.rows) ||
         ctx.mesh.periodic_reduced_node_count == workspace->rhs.rows)) {
        for (uint64_t node = 0; node < node_count; ++node) {
            const uint32_t reduced = ctx.mesh.periodic_reduced_node[static_cast<std::size_t>(node)];
            if (reduced >= workspace->rhs.rows) {
                error = "device demag tangent-with-potential periodic scalar-potential lift map is invalid";
                return false;
            }
            full_phi[static_cast<int>(node)] = reduced_phi[static_cast<int>(reduced)];
        }
        phi_source = full_phi.HostRead();
    } else if (workspace->rhs.rows == static_cast<uint64_t>(gf_potential->Size()) &&
               workspace->rhs.rows >= node_count) {
        for (uint64_t node = 0; node < node_count; ++node) {
            full_phi[static_cast<int>(node)] = reduced_phi[static_cast<int>(node)];
        }
        if (workspace->rhs.rows == node_count) {
            gf_potential->SetFromTrueDofs(full_phi);
            phi_source = fullmag::fem::audited_host_read(*gf_potential);
        } else {
            phi_source = full_phi.HostRead();
        }
    } else {
        error = "device demag tangent-with-potential cannot lift scalar potential: "
            "scalar_rows=" + std::to_string(workspace->rhs.rows) +
            " periodic_reduced_node_count=" + std::to_string(ctx.mesh.periodic_reduced_node_count) +
            " mesh_nodes=" + std::to_string(node_count);
        return false;
    }
#else
    error = "device demag tangent-with-potential phi recovery requires MFEM MPI true-DOF support";
    return false;
#endif
    std::memcpy(
        out_delta_h_demag_xyz,
        delta_h_demag.data(),
        static_cast<std::size_t>(sizeof(double) * expected_vector_len));
    std::memcpy(
        out_delta_phi,
        phi_source,
        static_cast<std::size_t>(sizeof(double) * out_phi_len));
    fullmag::fem::record_device_to_host(
        ctx.transfer_audit.audit,
        static_cast<uint64_t>(sizeof(double) * out_phi_len));
    return true;
#else
    (void)ctx;
    (void)delta_m_xyz;
    (void)delta_m_len;
    (void)out_delta_h_demag_xyz;
    (void)out_len;
    (void)out_delta_phi;
    (void)out_phi_len;
    error = "device demag tangent-with-potential requires CUDA runtime support";
    return false;
#endif
}

#ifndef FULLMAG_FEM_WITH_SLEPC
#define FULLMAG_FEM_WITH_SLEPC 0
#endif

#ifndef FULLMAG_FEM_PETSC_VERSION
#define FULLMAG_FEM_PETSC_VERSION ""
#endif

#ifndef FULLMAG_FEM_SLEPC_VERSION
#define FULLMAG_FEM_SLEPC_VERSION ""
#endif

#ifndef FULLMAG_FEM_PETSC_PKGCONFIG_DIR
#define FULLMAG_FEM_PETSC_PKGCONFIG_DIR ""
#endif

#ifndef FULLMAG_FEM_SLEPC_PKGCONFIG_DIR
#define FULLMAG_FEM_SLEPC_PKGCONFIG_DIR ""
#endif

#ifndef FULLMAG_FEM_PETSC_FIND_MODULE_FILE
#define FULLMAG_FEM_PETSC_FIND_MODULE_FILE ""
#endif

#ifndef FULLMAG_FEM_SLEPC_FIND_MODULE_FILE
#define FULLMAG_FEM_SLEPC_FIND_MODULE_FILE ""
#endif

#ifndef FULLMAG_FEM_PETSC_LIBRARY_PATH
#define FULLMAG_FEM_PETSC_LIBRARY_PATH ""
#endif

#ifndef FULLMAG_FEM_SLEPC_LIBRARY_PATH
#define FULLMAG_FEM_SLEPC_LIBRARY_PATH ""
#endif

struct FemSnapshotPayload {
    std::vector<double> data;
    void *host_aos = nullptr;
    size_t host_aos_len_bytes = 0;
    fullmag::fem::FemGpuComponentField staging{};
    void *stream = nullptr;
    void *ready_event = nullptr;
    void *staging_done_event = nullptr;
    void *done_event = nullptr;
    std::shared_ptr<fullmag::fem::FemGpuSnapshotPoolState> pool{};
    size_t pool_slot = fullmag::fem::kFemGpuSnapshotPoolCapacity;
    bool needs_wait = false;
    fullmag_fem_snapshot_desc desc{};
};

void destroy_snapshot_payload(FemSnapshotPayload &snapshot)
{
    if (snapshot.pool) {
        fullmag::fem::gpu_snapshot_pool_release(
            *snapshot.pool,
            snapshot.pool_slot,
            !snapshot.needs_wait);
        snapshot.pool.reset();
        snapshot.pool_slot = fullmag::fem::kFemGpuSnapshotPoolCapacity;
    }
    snapshot.host_aos = nullptr;
    snapshot.host_aos_len_bytes = 0;
    snapshot.staging = {};
    snapshot.stream = nullptr;
    snapshot.ready_event = nullptr;
    snapshot.staging_done_event = nullptr;
    snapshot.done_event = nullptr;
    snapshot.needs_wait = false;
}

const fullmag::fem::FemGpuComponentField *gpu_snapshot_source_field(
    fullmag::fem::Context &context,
    fullmag_fem_observable observable)
{
    if (!context.gpu_state.device.lifecycle.allocated) {
        return nullptr;
    }
    switch (observable) {
    case FULLMAG_FEM_OBSERVABLE_M:
        return &context.gpu_state.device.magnetization.m;
    case FULLMAG_FEM_OBSERVABLE_H_EX:
        return &context.gpu_state.device.fields.h_ex;
    case FULLMAG_FEM_OBSERVABLE_H_DEMAG:
#if FULLMAG_HAS_MFEM_STACK
        if (context.demag.enabled &&
            (context.poisson_demag.gpu_demag_mode ==
                 FULLMAG_FEM_GPU_DEMAG_DEVICE_HYPRE_POISSON ||
             context.poisson_demag.gpu_demag_mode ==
                 FULLMAG_FEM_GPU_DEMAG_DEVICE_HYPRE_FEM_BEM)) {
            return &context.gpu_state.device.demag_poisson.poisson_gradient;
        }
#endif
        return nullptr;
    case FULLMAG_FEM_OBSERVABLE_H_EXT:
        return &context.gpu_state.device.fields.h_ext;
    case FULLMAG_FEM_OBSERVABLE_H_ANI:
        return &context.gpu_state.device.fields.h_ani;
    case FULLMAG_FEM_OBSERVABLE_H_ANI_CUBIC:
        return &context.gpu_state.device.fields.h_cubic_ani;
    case FULLMAG_FEM_OBSERVABLE_H_DMI:
        return &context.gpu_state.device.fields.h_dmi;
    case FULLMAG_FEM_OBSERVABLE_H_DMI_BULK:
        return &context.gpu_state.device.fields.h_bulk_dmi;
    case FULLMAG_FEM_OBSERVABLE_H_OE:
        return &context.gpu_state.device.fields.h_oe;
    case FULLMAG_FEM_OBSERVABLE_H_THERM:
        return &context.gpu_state.device.fields.h_therm;
    case FULLMAG_FEM_OBSERVABLE_H_MEL:
        return &context.gpu_state.device.fields.h_mel;
    case FULLMAG_FEM_OBSERVABLE_H_EFF:
        if (!context.demag.enabled) {
            return &context.gpu_state.device.fields.h_eff;
        }
#if FULLMAG_HAS_MFEM_STACK
        if (context.poisson_demag.gpu_demag_mode ==
                FULLMAG_FEM_GPU_DEMAG_DEVICE_HYPRE_POISSON ||
            context.poisson_demag.gpu_demag_mode ==
                FULLMAG_FEM_GPU_DEMAG_DEVICE_HYPRE_FEM_BEM) {
            return &context.gpu_state.device.fields.h_eff;
        }
#endif
        return nullptr;
    case FULLMAG_FEM_OBSERVABLE_DEMAG_PHI:
        return nullptr;
    default:
        return nullptr;
    }
}

#if FULLMAG_HAS_CUDA_RUNTIME
bool prepare_gpu_full_domain_snapshot(
    fullmag_fem_backend &handle,
    fullmag_fem_observable observable)
{
    auto &context = handle.context;
    const bool needs_full_domain_demag =
        observable == FULLMAG_FEM_OBSERVABLE_H_DEMAG ||
        observable == FULLMAG_FEM_OBSERVABLE_H_EFF;
    if (context.gpu_state.device.lifecycle.allocated &&
        needs_full_domain_demag &&
        !context.gpu_state.device.fields.accepted_observables_valid) {
        handle.last_error =
            "GPU accepted-endpoint observable cache is invalid; refresh a snapshot before reading fields";
        return false;
    }
    if (!context.gpu_state.device.lifecycle.allocated ||
        !context.demag.enabled ||
        !needs_full_domain_demag ||
        context.poisson_demag.gpu_demag_mode !=
            FULLMAG_FEM_GPU_DEMAG_DEVICE_HYPRE_POISSON &&
        context.poisson_demag.gpu_demag_mode !=
            FULLMAG_FEM_GPU_DEMAG_DEVICE_HYPRE_FEM_BEM) {
        return true;
    }
    if (!fullmag::fem::recover_device_demag_full_domain_field_device(
            context,
            context.gpu_state.cuda.compute_stream,
            handle.last_error)) {
        handle.last_error = "GPU full-domain snapshot demag recovery failed: " +
            handle.last_error;
        return false;
    }
    return true;
}

bool schedule_gpu_snapshot_payload(
    fullmag_fem_backend &handle,
    fullmag_fem_observable observable,
    FemSnapshotPayload &snapshot)
{
    auto &context = handle.context;
    const auto *source = gpu_snapshot_source_field(context, observable);
    if (source == nullptr) {
        return false;
    }
    if (source->x == nullptr || source->y == nullptr || source->z == nullptr) {
        handle.last_error = "FEM GPU snapshot requires allocated source component buffers";
        return false;
    }

    const uint64_t node_count = context.gpu_state.device.lifecycle.node_count;
    if (node_count == 0 || node_count != context.mesh.n_nodes) {
        handle.last_error = "FEM GPU snapshot node count mismatch";
        return false;
    }
    if (node_count > static_cast<uint64_t>(std::numeric_limits<int>::max())) {
        handle.last_error = "FEM GPU snapshot node count exceeds CUDA kernel index range";
        return false;
    }
    const size_t component_bytes = static_cast<size_t>(node_count) * sizeof(double);
    snapshot.host_aos_len_bytes = component_bytes * 3u;

    auto &cuda_runtime = context.gpu_state.cuda;
    if (cuda_runtime.compute_stream == nullptr || cuda_runtime.io_stream == nullptr ||
        !cuda_runtime.snapshot_pool) {
        handle.last_error = "FEM GPU snapshot requires initialized compute and I/O streams";
        return false;
    }
    fullmag::fem::FemGpuSnapshotPoolLease lease{};
    if (!fullmag::fem::gpu_snapshot_pool_acquire(
            *cuda_runtime.snapshot_pool,
            lease,
            handle.last_error)) {
        return false;
    }
    snapshot.pool = cuda_runtime.snapshot_pool;
    snapshot.pool_slot = lease.slot_index;
    snapshot.host_aos = lease.host_aos;
    snapshot.staging = lease.staging;
    snapshot.stream = cuda_runtime.io_stream;
    snapshot.ready_event = lease.ready_event;
    snapshot.staging_done_event = lease.staging_done_event;
    snapshot.done_event = lease.done_event;
    if (cuda_runtime.snapshot_pool->component_bytes != component_bytes ||
        cuda_runtime.snapshot_pool->host_aos_bytes != snapshot.host_aos_len_bytes) {
        handle.last_error = "FEM GPU snapshot pool size does not match backend node count";
        destroy_snapshot_payload(snapshot);
        return false;
    }

    auto io_stream = reinterpret_cast<cudaStream_t>(snapshot.stream);
    auto ready_event = reinterpret_cast<cudaEvent_t>(snapshot.ready_event);
    auto staging_done_event =
        reinterpret_cast<cudaEvent_t>(snapshot.staging_done_event);
    auto done_event = reinterpret_cast<cudaEvent_t>(snapshot.done_event);
    auto cleanup_failed_submission = [&]() {
        const cudaError_t record_status = cudaEventRecord(done_event, io_stream);
        if (record_status == cudaSuccess) {
            snapshot.needs_wait = true;
            destroy_snapshot_payload(snapshot);
            return;
        }
        const cudaError_t stream_status = cudaStreamSynchronize(io_stream);
        if (stream_status == cudaSuccess || cudaDeviceSynchronize() == cudaSuccess) {
            snapshot.needs_wait = false;
            destroy_snapshot_payload(snapshot);
            return;
        }
        // Preserve safety after an unrecoverable CUDA failure: do not return
        // this slot to the pool because queued work may still reference it.
        snapshot.pool.reset();
        snapshot.pool_slot = fullmag::fem::kFemGpuSnapshotPoolCapacity;
        snapshot.needs_wait = false;
        destroy_snapshot_payload(snapshot);
    };
    auto fail = [&](const char *label, cudaError_t status) -> bool {
        handle.last_error = std::string(label) + ": " + cudaGetErrorString(status);
        cleanup_failed_submission();
        return false;
    };
    auto fail_message = [&](const char *message) -> bool {
        handle.last_error = message;
        cleanup_failed_submission();
        return false;
    };
    cudaError_t err = cudaSuccess;

    cudaStream_t compute_stream =
        reinterpret_cast<cudaStream_t>(context.gpu_state.cuda.compute_stream);
    err = cudaEventRecord(ready_event, compute_stream);
    if (err != cudaSuccess) return fail("cudaEventRecord(FEM snapshot.ready_event)", err);
    err = cudaStreamWaitEvent(io_stream, ready_event, 0);
    if (err != cudaSuccess) return fail("cudaStreamWaitEvent(FEM snapshot.ready_event)", err);

    err = cudaMemcpyAsync(
        snapshot.staging.x, source->x, component_bytes, cudaMemcpyDeviceToDevice, io_stream);
    if (err != cudaSuccess) return fail("cudaMemcpyAsync(FEM snapshot.x)", err);
    err = cudaMemcpyAsync(
        snapshot.staging.y, source->y, component_bytes, cudaMemcpyDeviceToDevice, io_stream);
    if (err != cudaSuccess) return fail("cudaMemcpyAsync(FEM snapshot.y)", err);
    err = cudaMemcpyAsync(
        snapshot.staging.z, source->z, component_bytes, cudaMemcpyDeviceToDevice, io_stream);
    if (err != cudaSuccess) return fail("cudaMemcpyAsync(FEM snapshot.z)", err);

    const bool compose_full_domain_h_eff =
        observable == FULLMAG_FEM_OBSERVABLE_H_EFF &&
        context.demag.enabled &&
        (context.poisson_demag.gpu_demag_mode ==
             FULLMAG_FEM_GPU_DEMAG_DEVICE_HYPRE_POISSON ||
         context.poisson_demag.gpu_demag_mode ==
             FULLMAG_FEM_GPU_DEMAG_DEVICE_HYPRE_FEM_BEM);
    if (compose_full_domain_h_eff) {
        const auto &h_demag_full = context.gpu_state.device.demag_poisson.poisson_gradient;
        const auto &h_demag_magnetic = context.gpu_state.device.fields.h_demag;
        const auto *magnetic_node_mask =
            context.gpu_state.device.mesh_regions.magnetic_node_mask;
        if (h_demag_full.x == nullptr || h_demag_full.y == nullptr ||
            h_demag_full.z == nullptr || h_demag_magnetic.x == nullptr ||
            h_demag_magnetic.y == nullptr || h_demag_magnetic.z == nullptr ||
            magnetic_node_mask == nullptr) {
            return fail_message(
                "FEM GPU full-domain H_eff snapshot requires allocated demag and magnetic-mask buffers");
        }
        fullmag::fem::fullmag_cuda_apply_full_domain_demag_correction(
            h_demag_full.x,
            h_demag_magnetic.x,
            snapshot.staging.x,
            magnetic_node_mask,
            static_cast<int>(node_count),
            io_stream);
        fullmag::fem::fullmag_cuda_apply_full_domain_demag_correction(
            h_demag_full.y,
            h_demag_magnetic.y,
            snapshot.staging.y,
            magnetic_node_mask,
            static_cast<int>(node_count),
            io_stream);
        fullmag::fem::fullmag_cuda_apply_full_domain_demag_correction(
            h_demag_full.z,
            h_demag_magnetic.z,
            snapshot.staging.z,
            magnetic_node_mask,
            static_cast<int>(node_count),
            io_stream);
        err = cudaGetLastError();
        if (err != cudaSuccess) return fail("launch FEM full-domain H_eff snapshot", err);
    }

    err = cudaEventRecord(staging_done_event, io_stream);
    if (err != cudaSuccess) return fail("cudaEventRecord(FEM snapshot.staging_done_event)", err);
    err = cudaStreamWaitEvent(compute_stream, staging_done_event, 0);
    if (err != cudaSuccess) return fail("cudaStreamWaitEvent(FEM snapshot.staging_done_event)", err);

    auto *host = static_cast<double *>(snapshot.host_aos);
    const size_t host_pitch = 3u * sizeof(double);
    err = cudaMemcpy2DAsync(
        host + 0u,
        host_pitch,
        snapshot.staging.x,
        sizeof(double),
        sizeof(double),
        static_cast<size_t>(node_count),
        cudaMemcpyDeviceToHost,
        io_stream);
    if (err != cudaSuccess) return fail("cudaMemcpy2DAsync(FEM snapshot.host_x)", err);
    err = cudaMemcpy2DAsync(
        host + 1u,
        host_pitch,
        snapshot.staging.y,
        sizeof(double),
        sizeof(double),
        static_cast<size_t>(node_count),
        cudaMemcpyDeviceToHost,
        io_stream);
    if (err != cudaSuccess) return fail("cudaMemcpy2DAsync(FEM snapshot.host_y)", err);
    err = cudaMemcpy2DAsync(
        host + 2u,
        host_pitch,
        snapshot.staging.z,
        sizeof(double),
        sizeof(double),
        static_cast<size_t>(node_count),
        cudaMemcpyDeviceToHost,
        io_stream);
    if (err != cudaSuccess) return fail("cudaMemcpy2DAsync(FEM snapshot.host_z)", err);

    err = cudaEventRecord(done_event, io_stream);
    if (err != cudaSuccess) return fail("cudaEventRecord(FEM snapshot.done_event)", err);

    snapshot.needs_wait = true;
    return true;
}
#endif

FemSnapshotPayload *begin_snapshot_payload(
    fullmag_fem_backend *handle,
    fullmag_fem_observable observable)
{
    if (handle == nullptr) {
        fullmag_fem_set_global_error("fullmag_fem_backend_begin_snapshot received null handle");
        return nullptr;
    }
    handle->last_error.clear();
#if FULLMAG_HAS_CUDA_RUNTIME
    if (!prepare_gpu_full_domain_snapshot(*handle, observable)) {
        fullmag_fem_set_handle_error(handle, handle->last_error);
        return nullptr;
    }
#endif
    if (observable == FULLMAG_FEM_OBSERVABLE_TORQUE &&
        !fullmag::fem::context_sync_gpu_magnetization_to_host(
            handle->context,
            handle->last_error)) {
        fullmag_fem_set_handle_error(handle, handle->last_error);
        return nullptr;
    }

    const bool scalar_snapshot = observable == FULLMAG_FEM_OBSERVABLE_DEMAG_PHI;
    const uint32_t component_count = scalar_snapshot ? 1u : 3u;
    const uint64_t len =
        static_cast<uint64_t>(handle->context.mesh.magnetization_dof_count()) *
        static_cast<uint64_t>(component_count);
    auto *snapshot = new (std::nothrow) FemSnapshotPayload();
    if (snapshot == nullptr) {
        fullmag_fem_set_handle_error(handle, "failed to allocate FEM snapshot payload");
        return nullptr;
    }

    snapshot->desc.node_count = handle->context.mesh.magnetization_dof_count();
    if (scalar_snapshot) {
        snapshot->desc.component_count = 1;
    } else {
        snapshot->desc.component_count = 3;
    }
    snapshot->desc.scalar_bytes = sizeof(double);
    snapshot->desc.scalar_type = FULLMAG_FEM_SNAPSHOT_SCALAR_F64;

#if FULLMAG_HAS_CUDA_RUNTIME
    if (schedule_gpu_snapshot_payload(*handle, observable, *snapshot)) {
        return snapshot;
    }
    if (!handle->last_error.empty()) {
        fullmag_fem_set_handle_error(handle, handle->last_error);
        delete snapshot;
        return nullptr;
    }
#endif

    if (observable == FULLMAG_FEM_OBSERVABLE_M &&
        !fullmag::fem::context_sync_gpu_magnetization_to_host(
            handle->context,
            handle->last_error)) {
        fullmag_fem_set_handle_error(handle, handle->last_error);
        delete snapshot;
        return nullptr;
    }

    snapshot->data.assign(static_cast<size_t>(len), 0.0);
    const int rc = fullmag::fem::context_copy_field_f64(
        handle->context,
        observable,
        snapshot->data.data(),
        len,
        handle->last_error);
    if (rc != FULLMAG_FEM_OK) {
        fullmag_fem_set_handle_error(handle, handle->last_error);
        delete snapshot;
        return nullptr;
    }
    return snapshot;
}

int wait_snapshot_payload(
    FemSnapshotPayload *snapshot,
    const void **out_data,
    uint64_t *out_len_bytes,
    fullmag_fem_snapshot_desc *out_desc)
{
    if (snapshot == nullptr || out_data == nullptr || out_len_bytes == nullptr ||
        out_desc == nullptr) {
        return FULLMAG_FEM_ERR_INVALID;
    }
    if (snapshot->host_aos != nullptr) {
#if FULLMAG_HAS_CUDA_RUNTIME
        if (snapshot->needs_wait) {
            cudaError_t err =
                cudaEventSynchronize(reinterpret_cast<cudaEvent_t>(snapshot->done_event));
            if (err != cudaSuccess) {
                return FULLMAG_FEM_ERR_INTERNAL;
            }
            snapshot->needs_wait = false;
        }
        *out_data = snapshot->host_aos;
        *out_len_bytes = static_cast<uint64_t>(snapshot->host_aos_len_bytes);
        *out_desc = snapshot->desc;
        return FULLMAG_FEM_OK;
#else
        return FULLMAG_FEM_ERR_INTERNAL;
#endif
    }
    *out_data = snapshot->data.data();
    *out_len_bytes =
        static_cast<uint64_t>(snapshot->data.size() * sizeof(double));
    *out_desc = snapshot->desc;
    return FULLMAG_FEM_OK;
}

int snapshot_payload_ready(FemSnapshotPayload *snapshot)
{
    if (snapshot == nullptr) {
        return 0;
    }
    if (!snapshot->needs_wait || snapshot->host_aos == nullptr) {
        return 1;
    }
#if FULLMAG_HAS_CUDA_RUNTIME
    cudaError_t err = cudaEventQuery(reinterpret_cast<cudaEvent_t>(snapshot->done_event));
    if (err == cudaSuccess) {
        snapshot->needs_wait = false;
        return 1;
    }
    if (err == cudaErrorNotReady) {
        return 0;
    }
    return 0;
#else
    return 0;
#endif
}

fullmag_fem_frequency_domain_status to_abi_status(
    fullmag::fem::frequency_domain::FrequencyDomainStatus status)
{
    namespace fd = fullmag::fem::frequency_domain;
    switch (status) {
    case fd::FrequencyDomainStatus::ok:
        return FULLMAG_FEM_FREQUENCY_DOMAIN_STATUS_OK;
    case fd::FrequencyDomainStatus::unavailable:
        return FULLMAG_FEM_FREQUENCY_DOMAIN_STATUS_UNAVAILABLE;
    case fd::FrequencyDomainStatus::validation_error:
        return FULLMAG_FEM_FREQUENCY_DOMAIN_STATUS_VALIDATION_ERROR;
    case fd::FrequencyDomainStatus::operator_error:
        return FULLMAG_FEM_FREQUENCY_DOMAIN_STATUS_OPERATOR_ERROR;
    case fd::FrequencyDomainStatus::solve_error:
        return FULLMAG_FEM_FREQUENCY_DOMAIN_STATUS_SOLVE_ERROR;
    case fd::FrequencyDomainStatus::artifact_error:
        return FULLMAG_FEM_FREQUENCY_DOMAIN_STATUS_ARTIFACT_ERROR;
    case fd::FrequencyDomainStatus::interrupted:
        return FULLMAG_FEM_FREQUENCY_DOMAIN_STATUS_INTERRUPTED;
    }
    return FULLMAG_FEM_FREQUENCY_DOMAIN_STATUS_VALIDATION_ERROR;
}

fullmag::fem::frequency_domain::FrequencyDomainStatus from_abi_status(
    fullmag_fem_frequency_domain_status status)
{
    namespace fd = fullmag::fem::frequency_domain;
    switch (status) {
    case FULLMAG_FEM_FREQUENCY_DOMAIN_STATUS_OK:
        return fd::FrequencyDomainStatus::ok;
    case FULLMAG_FEM_FREQUENCY_DOMAIN_STATUS_UNAVAILABLE:
        return fd::FrequencyDomainStatus::unavailable;
    case FULLMAG_FEM_FREQUENCY_DOMAIN_STATUS_VALIDATION_ERROR:
        return fd::FrequencyDomainStatus::validation_error;
    case FULLMAG_FEM_FREQUENCY_DOMAIN_STATUS_OPERATOR_ERROR:
        return fd::FrequencyDomainStatus::operator_error;
    case FULLMAG_FEM_FREQUENCY_DOMAIN_STATUS_SOLVE_ERROR:
        return fd::FrequencyDomainStatus::solve_error;
    case FULLMAG_FEM_FREQUENCY_DOMAIN_STATUS_ARTIFACT_ERROR:
        return fd::FrequencyDomainStatus::artifact_error;
    case FULLMAG_FEM_FREQUENCY_DOMAIN_STATUS_INTERRUPTED:
        return fd::FrequencyDomainStatus::interrupted;
    }
    return fd::FrequencyDomainStatus::validation_error;
}

FullmagFemFrequencyDomainStatus to_frequency_domain_contract_status(
    fullmag::fem::frequency_domain::FrequencyDomainStatus status)
{
    namespace fd = fullmag::fem::frequency_domain;
    switch (status) {
    case fd::FrequencyDomainStatus::ok:
        return FULLMAG_FEM_FD_OK;
    case fd::FrequencyDomainStatus::unavailable:
        return FULLMAG_FEM_FD_UNAVAILABLE;
    case fd::FrequencyDomainStatus::validation_error:
        return FULLMAG_FEM_FD_VALIDATION_ERROR;
    case fd::FrequencyDomainStatus::operator_error:
        return FULLMAG_FEM_FD_OPERATOR_ERROR;
    case fd::FrequencyDomainStatus::solve_error:
        return FULLMAG_FEM_FD_SOLVE_ERROR;
    case fd::FrequencyDomainStatus::artifact_error:
        return FULLMAG_FEM_FD_ARTIFACT_ERROR;
    case fd::FrequencyDomainStatus::interrupted:
        return FULLMAG_FEM_FD_INTERRUPTED;
    }
    return FULLMAG_FEM_FD_VALIDATION_ERROR;
}

bool from_abi_study_kind(
    fullmag_fem_frequency_domain_study_kind study_kind,
    fullmag::fem::frequency_domain::FrequencyDomainStudyKind *out_study_kind)
{
    namespace fd = fullmag::fem::frequency_domain;
    if (out_study_kind == nullptr) {
        return false;
    }
    switch (study_kind) {
    case FULLMAG_FEM_FREQUENCY_DOMAIN_STUDY_RESPONSE:
        *out_study_kind = fd::FrequencyDomainStudyKind::driven_frequency_response;
        return true;
    case FULLMAG_FEM_FREQUENCY_DOMAIN_STUDY_EIGENMODES:
        *out_study_kind = fd::FrequencyDomainStudyKind::modal_dynamic_matrix;
        return true;
    }
    return false;
}

bool from_abi_frequency_domain_execution_lane(
    fullmag_fem_frequency_domain_execution_lane execution_lane,
    fullmag::fem::frequency_domain::DrivenFrequencyResponseExecutionLane *out_lane)
{
    namespace fd = fullmag::fem::frequency_domain;
    if (out_lane == nullptr) {
        return false;
    }
    switch (execution_lane) {
    case FULLMAG_FEM_FREQUENCY_DOMAIN_EXECUTION_VALIDATION:
        *out_lane = fd::DrivenFrequencyResponseExecutionLane::validation;
        return true;
    case FULLMAG_FEM_FREQUENCY_DOMAIN_EXECUTION_PRODUCTION_CPU:
        *out_lane = fd::DrivenFrequencyResponseExecutionLane::production_cpu;
        return true;
    case FULLMAG_FEM_FREQUENCY_DOMAIN_EXECUTION_PRODUCTION_GPU:
        *out_lane = fd::DrivenFrequencyResponseExecutionLane::production_gpu;
        return true;
    }
    return false;
}

bool from_abi_frequency_domain_phase_convention(
    fullmag_fem_frequency_domain_phase_convention phase_convention,
    fullmag::fem::frequency_domain::FrequencyDomainPhaseConvention *out_phase_convention)
{
    namespace fd = fullmag::fem::frequency_domain;
    if (out_phase_convention == nullptr) {
        return false;
    }
    switch (phase_convention) {
    case FULLMAG_FEM_FREQUENCY_DOMAIN_PHASE_EXP_I_OMEGA_T:
        *out_phase_convention = fd::FrequencyDomainPhaseConvention::exp_i_omega_t;
        return true;
    case FULLMAG_FEM_FREQUENCY_DOMAIN_PHASE_EXP_MINUS_I_OMEGA_T:
        *out_phase_convention = fd::FrequencyDomainPhaseConvention::exp_minus_i_omega_t;
        return true;
    }
    return false;
}

bool from_abi_frequency_domain_drive_kind(
    fullmag_fem_frequency_domain_drive_kind drive_kind,
    fullmag::fem::frequency_domain::FrequencyDriveKind *out_drive_kind)
{
    namespace fd = fullmag::fem::frequency_domain;
    if (out_drive_kind == nullptr) {
        return false;
    }
    switch (drive_kind) {
    case FULLMAG_FEM_FREQUENCY_DOMAIN_DRIVE_UNSPECIFIED:
    case FULLMAG_FEM_FREQUENCY_DOMAIN_DRIVE_DYNAMIC_FIELD_PHASOR_A_PER_M:
        *out_drive_kind = fd::FrequencyDriveKind::dynamic_field_phasor_a_per_m;
        return true;
    case FULLMAG_FEM_FREQUENCY_DOMAIN_DRIVE_TANGENT_RHS:
        *out_drive_kind = fd::FrequencyDriveKind::tangent_rhs;
        return true;
    case FULLMAG_FEM_FREQUENCY_DOMAIN_DRIVE_CARTESIAN_TORQUE_PHASOR:
        *out_drive_kind = fd::FrequencyDriveKind::cartesian_torque_phasor;
        return true;
    case FULLMAG_FEM_FREQUENCY_DOMAIN_DRIVE_STT_CURRENT_PHASOR:
        *out_drive_kind = fd::FrequencyDriveKind::stt_current_phasor;
        return true;
    case FULLMAG_FEM_FREQUENCY_DOMAIN_DRIVE_COUPLED_EXTERNAL_PROVIDER:
        *out_drive_kind = fd::FrequencyDriveKind::coupled_external_provider;
        return true;
    }
    return false;
}

char *duplicate_c_string(const char *value) noexcept
{
    if (value == nullptr) {
        value = "";
    }
    const std::size_t size = std::strlen(value) + 1;
    char *copy = new (std::nothrow) char[size];
    if (copy == nullptr) {
        return nullptr;
    }
    std::memcpy(copy, value, size);
    return copy;
}

FullmagFemComplex64 *duplicate_complex_values(
    const std::vector<std::complex<double>> &values) noexcept
{
    if (values.empty()) {
        return nullptr;
    }
    auto *copy = new (std::nothrow) FullmagFemComplex64[values.size()];
    if (copy == nullptr) {
        return nullptr;
    }
    for (std::size_t index = 0; index < values.size(); ++index) {
        copy[index].real = values[index].real();
        copy[index].imag = values[index].imag();
    }
    return copy;
}

double *duplicate_double_values(const std::vector<double> &values) noexcept
{
    if (values.empty()) {
        return nullptr;
    }
    auto *copy = new (std::nothrow) double[values.size()];
    if (copy == nullptr) {
        return nullptr;
    }
    std::copy(values.begin(), values.end(), copy);
    return copy;
}

std::uint64_t *duplicate_u64_values(const std::vector<std::uint64_t> &values) noexcept
{
    if (values.empty()) {
        return nullptr;
    }
    auto *copy = new (std::nothrow) std::uint64_t[values.size()];
    if (copy == nullptr) {
        return nullptr;
    }
    std::copy(values.begin(), values.end(), copy);
    return copy;
}

void release_modal_buffers(FullmagFemFrequencyDomainResult &result) noexcept
{
    delete[] result.mode_lambda;
    delete[] result.mode_q_complex;
    delete[] result.mode_phi_complex;
    delete[] result.mode_delta_m_xyz_complex;
    delete[] result.mode_residuals;
    delete[] result.mode_cluster_ids;
    result.mode_lambda = nullptr;
    result.mode_q_complex = nullptr;
    result.mode_phi_complex = nullptr;
    result.mode_delta_m_xyz_complex = nullptr;
    result.mode_residuals = nullptr;
    result.mode_cluster_ids = nullptr;
}

bool fill_frequency_domain_validation_result(
    fullmag_fem_frequency_domain_solve_result *out_result,
    uint64_t total_frequency_count,
    const char *error_message) noexcept
{
    *out_result = {};
    out_result->status = FULLMAG_FEM_FREQUENCY_DOMAIN_STATUS_VALIDATION_ERROR;
    out_result->total_frequency_count = total_frequency_count;
    out_result->completed_frequency_count = 0;
    out_result->written_frequency_point_artifacts = 0;
    out_result->error_message = duplicate_c_string(error_message);
    out_result->diagnostics_json = duplicate_c_string(
        "{\"schema_version\":\"frequency_domain_response_diagnostics.v1\","
        "\"status\":\"validation_error\","
        "\"complete\":false}");
    out_result->result_json = duplicate_c_string(
        "{\"schema_version\":\"frequency_domain_driven_response_result.v1\","
        "\"status\":\"validation_error\","
        "\"complete\":false}");
    out_result->artifact_manifest_path = duplicate_c_string("");
    if (out_result->error_message == nullptr ||
        out_result->diagnostics_json == nullptr ||
        out_result->result_json == nullptr ||
        out_result->artifact_manifest_path == nullptr) {
        delete[] out_result->error_message;
        delete[] out_result->diagnostics_json;
        delete[] out_result->result_json;
        delete[] out_result->artifact_manifest_path;
        *out_result = {};
        return false;
    }
    return true;
}

void copy_frequency_domain_progress(
    const fullmag::fem::frequency_domain::FrequencyDomainSweepProgress &native_progress,
    fullmag_fem_frequency_domain_sweep_progress *out_progress
)
{
    *out_progress = {};
    out_progress->total_frequency_points = native_progress.total_frequency_points;
    out_progress->completed_frequency_points = native_progress.completed_frequency_points;
    out_progress->written_frequency_point_artifacts =
        native_progress.written_frequency_point_artifacts;
    out_progress->current_frequency_hz = native_progress.current_frequency_hz;
    out_progress->partial_artifacts_available =
        native_progress.partial_artifacts_available ? 1 : 0;
    std::snprintf(
        out_progress->latest_artifact_manifest_path,
        sizeof(out_progress->latest_artifact_manifest_path),
        "%s",
        native_progress.latest_artifact_manifest_path != nullptr
            ? native_progress.latest_artifact_manifest_path
            : "");
    std::snprintf(
        out_progress->progress_json,
        sizeof(out_progress->progress_json),
        "%s",
        native_progress.progress_json != nullptr ? native_progress.progress_json : "");
}

void copy_frequency_domain_solve_result(
    fullmag::fem::frequency_domain::DrivenFrequencyResponseSolveResult &native_result,
    fullmag_fem_frequency_domain_solve_result *out_result
)
{
    *out_result = {};
    out_result->status = to_abi_status(native_result.status);
    out_result->total_frequency_count = native_result.total_frequency_count;
    out_result->completed_frequency_count = native_result.completed_frequency_count;
    out_result->written_frequency_point_artifacts =
        native_result.written_frequency_point_artifacts;
    out_result->error_message = native_result.error_message;
    out_result->diagnostics_json = native_result.diagnostics_json;
    out_result->result_json = native_result.result_json;
    out_result->artifact_manifest_path = native_result.artifact_manifest_path;
    native_result.error_message = nullptr;
    native_result.diagnostics_json = nullptr;
    native_result.result_json = nullptr;
    native_result.artifact_manifest_path = nullptr;
}

FullmagFemFrequencyDomainResult copy_frequency_domain_contract_result(
    const fullmag::fem::frequency_domain::FrequencyDomainContractResult &native_result) noexcept
{
    FullmagFemFrequencyDomainResult result{};
    result.abi_version = FULLMAG_FEM_FREQUENCY_DOMAIN_RESULT_ABI_VERSION;
    result.status = to_frequency_domain_contract_status(native_result.status);
    result.error_message = duplicate_c_string(native_result.error_message.c_str());
    result.diagnostics_json = duplicate_c_string(native_result.diagnostics_json.c_str());
    result.result_json = duplicate_c_string(native_result.result_json.c_str());
    result.artifact_manifest_path =
        duplicate_c_string(native_result.artifact_manifest_path.c_str());
    result.struct_size = sizeof(result);
    result.q_dof_count = native_result.modal_eigen.q_dof_count;
    result.phi_dof_count = native_result.modal_eigen.phi_dof_count;
    result.mode_count = native_result.modal_eigen.mode_lambda.size();
    result.mode_lambda_count = native_result.modal_eigen.mode_lambda.size();
    result.mode_q_complex_count = native_result.modal_eigen.mode_q_complex.size();
    result.mode_phi_complex_count = native_result.modal_eigen.mode_phi_complex.size();
    result.mode_delta_m_xyz_complex_count =
        native_result.modal_eigen.mode_delta_m_xyz_complex.size();
    result.mode_residual_count = native_result.modal_eigen.mode_residuals.size();
    result.mode_cluster_id_count = native_result.modal_eigen.mode_cluster_ids.size();
    result.mode_lambda = duplicate_complex_values(native_result.modal_eigen.mode_lambda);
    result.mode_q_complex = duplicate_complex_values(native_result.modal_eigen.mode_q_complex);
    result.mode_phi_complex = duplicate_complex_values(native_result.modal_eigen.mode_phi_complex);
    result.mode_delta_m_xyz_complex = duplicate_complex_values(
        native_result.modal_eigen.mode_delta_m_xyz_complex);
    result.mode_residuals = duplicate_double_values(native_result.modal_eigen.mode_residuals);
    result.mode_cluster_ids = duplicate_u64_values(native_result.modal_eigen.mode_cluster_ids);
    result.resolved_execution_target = FULLMAG_FEM_MODAL_EXECUTION_AUTO;
    result.resolved_scalar_representation = FULLMAG_FEM_MODAL_SCALAR_COMPLEX_DOUBLE;
    result.resolved_spectral_transform_kind =
        FULLMAG_FEM_MODAL_SPECTRAL_TRANSFORM_AUTO;
    result.resolved_execution_target =
        static_cast<fullmag_fem_modal_execution_target>(
            native_result.modal_execution.execution_target);
    result.resolved_scalar_representation =
        static_cast<fullmag_fem_modal_scalar_representation>(
            native_result.modal_execution.scalar_representation);
    result.resolved_spectral_transform_kind =
        static_cast<fullmag_fem_modal_spectral_transform_kind>(
            native_result.modal_execution.spectral_transform_kind);
    result.resolved_fallback_state =
        static_cast<std::uint32_t>(native_result.modal_execution.fallback_state);
    result.resolved_engine_id =
        duplicate_c_string(native_result.modal_execution.engine_id.c_str());
    result.resolved_fallback_reason =
        duplicate_c_string(native_result.modal_execution.fallback_reason.c_str());
    result.resolved_canonical_preimage_sha256 = duplicate_c_string(
        native_result.certificate_binding.canonical_preimage_sha256.c_str());
    result.resolved_certificate_binding_status = native_result.certificate_binding.status;
    result.resolved_certificate_binding_reason = duplicate_c_string(
        native_result.certificate_binding.reason.c_str());
    if (result.error_message == nullptr ||
        result.diagnostics_json == nullptr ||
        result.result_json == nullptr ||
        result.artifact_manifest_path == nullptr ||
        result.resolved_engine_id == nullptr ||
        result.resolved_fallback_reason == nullptr ||
        result.resolved_canonical_preimage_sha256 == nullptr ||
        result.resolved_certificate_binding_reason == nullptr ||
        (result.mode_lambda_count != 0 && result.mode_lambda == nullptr) ||
        (result.mode_q_complex_count != 0 && result.mode_q_complex == nullptr) ||
        (result.mode_phi_complex_count != 0 && result.mode_phi_complex == nullptr) ||
        (result.mode_delta_m_xyz_complex_count != 0 &&
         result.mode_delta_m_xyz_complex == nullptr) ||
        (result.mode_residual_count != 0 && result.mode_residuals == nullptr) ||
        (result.mode_cluster_id_count != 0 && result.mode_cluster_ids == nullptr)) {
        delete[] result.error_message;
        delete[] result.diagnostics_json;
        delete[] result.result_json;
        delete[] result.artifact_manifest_path;
        delete[] result.resolved_engine_id;
        delete[] result.resolved_fallback_reason;
        delete[] result.resolved_canonical_preimage_sha256;
        delete[] result.resolved_certificate_binding_reason;
        release_modal_buffers(result);
        result = {};
        result.abi_version = FULLMAG_FEM_FREQUENCY_DOMAIN_RESULT_ABI_VERSION;
        result.struct_size = sizeof(result);
        result.status = FULLMAG_FEM_FD_ARTIFACT_ERROR;
        result.resolved_execution_target = FULLMAG_FEM_MODAL_EXECUTION_AUTO;
        result.resolved_scalar_representation =
            FULLMAG_FEM_MODAL_SCALAR_COMPLEX_DOUBLE;
        result.resolved_spectral_transform_kind =
            FULLMAG_FEM_MODAL_SPECTRAL_TRANSFORM_AUTO;
        result.resolved_fallback_state = 0u;
        result.error_message =
            duplicate_c_string("failed to allocate native FEM frequency-domain result strings");
        result.diagnostics_json = duplicate_c_string(
            "{\"schema_version\":\"frequency_domain_contract_diagnostics.v1\","
            "\"status\":\"artifact_error\","
            "\"complete\":false}");
        result.result_json = duplicate_c_string(
            "{\"schema_version\":\"frequency_domain_contract_result.v1\","
            "\"status\":\"artifact_error\"}");
        result.artifact_manifest_path = duplicate_c_string("");
        result.resolved_engine_id = duplicate_c_string("artifact_error");
        result.resolved_fallback_reason = duplicate_c_string("none");
        result.resolved_canonical_preimage_sha256 = duplicate_c_string("");
        result.resolved_certificate_binding_status =
            FULLMAG_FEM_MODAL_CERTIFICATE_BINDING_UNSPECIFIED;
        result.resolved_certificate_binding_reason = duplicate_c_string("none");
    }
    return result;
}

bool frequency_domain_cancel_requested_from_c_abi(void *user_data) noexcept
{
    auto *request = static_cast<const fullmag_fem_frequency_domain_driven_response_request *>(user_data);
    return request != nullptr &&
        request->cancel_requested != nullptr &&
        request->cancel_requested(request->cancel_user_data) != 0;
}

void frequency_domain_progress_from_c_abi(
    void *user_data,
    const fullmag::fem::frequency_domain::ProductionCpuDrivenResponseProgress &progress) noexcept
{
    auto *request = static_cast<const fullmag_fem_frequency_domain_driven_response_request *>(user_data);
    if (request == nullptr || request->progress_callback == nullptr) {
        return;
    }
    const fullmag_fem_frequency_domain_progress abi_progress{
        progress.frequency_index,
        progress.completed_frequency_count,
        progress.total_frequency_count,
        progress.iteration_count,
        progress.frequency_hz,
        progress.residual_l2_norm,
        progress.relative_residual_l2_norm,
        progress.converged ? 1 : 0,
    };
    request->progress_callback(request->progress_user_data, &abi_progress);
}

fullmag::fem::frequency_domain::FrequencyDomainStatus
frequency_domain_periodic_airbox_apply_stiffness_from_c_abi(
    void *user_data,
    const double *in,
    double *out,
    char error_message[128]) noexcept
{
    auto *request = static_cast<const fullmag_fem_frequency_domain_driven_response_request *>(user_data);
    if (request == nullptr || request->periodic_airbox_coupled_block_apply_stiffness == nullptr) {
        std::snprintf(error_message, 128, "missing periodic-airbox coupled-block stiffness callback");
        return fullmag::fem::frequency_domain::FrequencyDomainStatus::validation_error;
    }
    return from_abi_status(request->periodic_airbox_coupled_block_apply_stiffness(
        request->periodic_airbox_coupled_block_operator_user_data,
        in,
        out,
        error_message));
}

fullmag::fem::frequency_domain::FrequencyDomainStatus
frequency_domain_periodic_airbox_apply_mass_from_c_abi(
    void *user_data,
    const double *in,
    double *out,
    char error_message[128]) noexcept
{
    auto *request = static_cast<const fullmag_fem_frequency_domain_driven_response_request *>(user_data);
    if (request == nullptr || request->periodic_airbox_coupled_block_apply_mass == nullptr) {
        std::snprintf(error_message, 128, "missing periodic-airbox coupled-block mass callback");
        return fullmag::fem::frequency_domain::FrequencyDomainStatus::validation_error;
    }
    return from_abi_status(request->periodic_airbox_coupled_block_apply_mass(
        request->periodic_airbox_coupled_block_operator_user_data,
        in,
        out,
        error_message));
}

fullmag::fem::frequency_domain::FrequencyDomainStatus
frequency_domain_periodic_airbox_apply_complex_stiffness_from_c_abi(
    void *user_data,
    const double *in_real,
    const double *in_imag,
    double *out_real,
    double *out_imag,
    char error_message[128]) noexcept
{
    auto *request = static_cast<const fullmag_fem_frequency_domain_driven_response_request *>(user_data);
    if (request == nullptr ||
        request->periodic_airbox_coupled_block_apply_complex_stiffness == nullptr) {
        std::snprintf(error_message, 128, "missing periodic-airbox coupled-block complex stiffness callback");
        return fullmag::fem::frequency_domain::FrequencyDomainStatus::validation_error;
    }
    return from_abi_status(request->periodic_airbox_coupled_block_apply_complex_stiffness(
        request->periodic_airbox_coupled_block_operator_user_data,
        in_real,
        in_imag,
        out_real,
        out_imag,
        error_message));
}

fullmag::fem::frequency_domain::FrequencyDomainStatus
frequency_domain_periodic_airbox_apply_complex_mass_from_c_abi(
    void *user_data,
    const double *in_real,
    const double *in_imag,
    double *out_real,
    double *out_imag,
    char error_message[128]) noexcept
{
    auto *request = static_cast<const fullmag_fem_frequency_domain_driven_response_request *>(user_data);
    if (request == nullptr ||
        request->periodic_airbox_coupled_block_apply_complex_mass == nullptr) {
        std::snprintf(error_message, 128, "missing periodic-airbox coupled-block complex mass callback");
        return fullmag::fem::frequency_domain::FrequencyDomainStatus::validation_error;
    }
    return from_abi_status(request->periodic_airbox_coupled_block_apply_complex_mass(
        request->periodic_airbox_coupled_block_operator_user_data,
        in_real,
        in_imag,
        out_real,
        out_imag,
        error_message));
}

fullmag::fem::frequency_domain::FrequencyDomainStatus
frequency_domain_mfem_apply_demag_tangent_from_c_abi(
    void *user_data,
    const double *in,
    double *out,
    char error_message[128]) noexcept
{
    auto *context = static_cast<const DrivenResponseCAbiDemagTangentContext *>(user_data);
    const auto *request = context != nullptr ? context->request : nullptr;
    if (request == nullptr || request->mfem_apply_demag_tangent == nullptr) {
        std::snprintf(error_message, 128, "missing MFEM demag tangent callback");
        return fullmag::fem::frequency_domain::FrequencyDomainStatus::validation_error;
    }
    return from_abi_status(request->mfem_apply_demag_tangent(
        request->mfem_demag_tangent_user_data,
        in,
        out,
        error_message));
}

fullmag::fem::frequency_domain::FrequencyDomainStatus
frequency_domain_mfem_apply_demag_tangent_with_potential_from_c_abi(
    void *user_data,
    const double *in,
    double *out,
    double *out_phi,
    std::uint64_t out_phi_len,
    char error_message[128]) noexcept
{
    auto *context = static_cast<const DrivenResponseCAbiDemagTangentContext *>(user_data);
    const auto *request = context != nullptr ? context->request : nullptr;
    if (request == nullptr || context->apply_with_potential == nullptr) {
        std::snprintf(error_message, 128, "missing MFEM demag tangent-with-potential callback");
        return fullmag::fem::frequency_domain::FrequencyDomainStatus::validation_error;
    }
    return from_abi_status(context->apply_with_potential(
        request->mfem_demag_tangent_user_data,
        in,
        out,
        out_phi,
        out_phi_len,
        error_message));
}

constexpr fullmag_fem_mesh_abi_record make_mesh_abi_record() {
    static_assert(sizeof(fullmag_fem_mesh_abi_layout) == 392u);
    static_assert(alignof(fullmag_fem_mesh_abi_layout) == 8u);
    static_assert(offsetof(fullmag_fem_mesh_abi_layout, abi_version) == 0u);
    static_assert(offsetof(fullmag_fem_mesh_abi_layout, struct_size) == 4u);
    static_assert(offsetof(fullmag_fem_mesh_abi_layout, mesh_desc_abi_version) == 8u);
    static_assert(offsetof(fullmag_fem_mesh_abi_layout, mesh_desc_struct_size) == 12u);
    static_assert(offsetof(fullmag_fem_mesh_abi_layout, field_count) == 16u);
    static_assert(offsetof(fullmag_fem_mesh_abi_layout, reserved) == 20u);
    static_assert(offsetof(fullmag_fem_mesh_abi_layout, field_offsets) == 24u);
    static_assert(offsetof(fullmag_fem_mesh_abi_layout, layout_fingerprint) == 296u);
    static_assert(sizeof(fullmag_fem_mesh_abi_record) == 448u);
    static_assert(alignof(fullmag_fem_mesh_abi_record) == 8u);
    static_assert(offsetof(fullmag_fem_mesh_abi_record, magic) == 0u);
    static_assert(offsetof(fullmag_fem_mesh_abi_record, record_version) == 40u);
    static_assert(offsetof(fullmag_fem_mesh_abi_record, record_size) == 44u);
    static_assert(offsetof(fullmag_fem_mesh_abi_record, endian_tag) == 48u);
    static_assert(offsetof(fullmag_fem_mesh_abi_record, reserved) == 52u);
    static_assert(offsetof(fullmag_fem_mesh_abi_record, layout) == 56u);
    fullmag_fem_mesh_abi_record record{};
    constexpr char magic[] = FULLMAG_FEM_MESH_ABI_RECORD_MAGIC;
    constexpr char fingerprint[] = FULLMAG_FEM_MESH_DESC_ABI_LAYOUT_FINGERPRINT;
    for (size_t i = 0; i < sizeof(magic); ++i) record.magic[i] = magic[i];
    record.record_version = FULLMAG_FEM_MESH_ABI_RECORD_VERSION;
    record.record_size = sizeof(record);
    record.endian_tag = FULLMAG_FEM_MESH_ABI_RECORD_ENDIAN_TAG;
    record.layout.abi_version = FULLMAG_FEM_MESH_ABI_LAYOUT_VERSION;
    record.layout.struct_size = sizeof(record.layout);
    record.layout.mesh_desc_abi_version = FULLMAG_FEM_MESH_DESC_ABI_VERSION;
    record.layout.mesh_desc_struct_size = sizeof(fullmag_fem_mesh_desc);
    record.layout.field_count = FULLMAG_FEM_MESH_ABI_FIELD_COUNT;
    constexpr uint64_t offsets[] = {
        offsetof(fullmag_fem_mesh_desc, abi_version),
        offsetof(fullmag_fem_mesh_desc, struct_size),
        offsetof(fullmag_fem_mesh_desc, nodes_xyz),
        offsetof(fullmag_fem_mesh_desc, nodes_xyz_len),
        offsetof(fullmag_fem_mesh_desc, cell_types),
        offsetof(fullmag_fem_mesh_desc, cell_types_len),
        offsetof(fullmag_fem_mesh_desc, cell_offsets),
        offsetof(fullmag_fem_mesh_desc, cell_offsets_len),
        offsetof(fullmag_fem_mesh_desc, cell_nodes),
        offsetof(fullmag_fem_mesh_desc, cell_nodes_len),
        offsetof(fullmag_fem_mesh_desc, cell_global_ordinals),
        offsetof(fullmag_fem_mesh_desc, cell_global_ordinals_len),
        offsetof(fullmag_fem_mesh_desc, cell_markers),
        offsetof(fullmag_fem_mesh_desc, cell_markers_len),
        offsetof(fullmag_fem_mesh_desc, facet_types),
        offsetof(fullmag_fem_mesh_desc, facet_types_len),
        offsetof(fullmag_fem_mesh_desc, facet_roles),
        offsetof(fullmag_fem_mesh_desc, facet_roles_len),
        offsetof(fullmag_fem_mesh_desc, facet_offsets),
        offsetof(fullmag_fem_mesh_desc, facet_offsets_len),
        offsetof(fullmag_fem_mesh_desc, facet_nodes),
        offsetof(fullmag_fem_mesh_desc, facet_nodes_len),
        offsetof(fullmag_fem_mesh_desc, facet_global_ordinals),
        offsetof(fullmag_fem_mesh_desc, facet_global_ordinals_len),
        offsetof(fullmag_fem_mesh_desc, facet_markers),
        offsetof(fullmag_fem_mesh_desc, facet_markers_len),
        offsetof(fullmag_fem_mesh_desc, periodic_node_pairs),
        offsetof(fullmag_fem_mesh_desc, periodic_node_pairs_len),
        offsetof(fullmag_fem_mesh_desc, periodic_boundary_pair_markers),
        offsetof(fullmag_fem_mesh_desc, periodic_boundary_pair_markers_len),
        offsetof(fullmag_fem_mesh_desc, geometry_edges),
        offsetof(fullmag_fem_mesh_desc, geometry_edges_len),
        offsetof(fullmag_fem_mesh_desc, geometry_points_m),
        offsetof(fullmag_fem_mesh_desc, geometry_points_m_len),
    };
    static_assert(sizeof(offsets) / sizeof(offsets[0]) == FULLMAG_FEM_MESH_ABI_FIELD_COUNT);
    for (size_t i = 0; i < FULLMAG_FEM_MESH_ABI_FIELD_COUNT; ++i) {
        record.layout.field_offsets[i] = offsets[i];
    }
    for (size_t i = 0; i < sizeof(fingerprint); ++i) {
        record.layout.layout_fingerprint[i] = fingerprint[i];
    }
    return record;
}

bool validate_fem_mechanics_desc_v1(
    fullmag_fem_backend *handle,
    const fullmag_fem_mechanics_desc_v1 *desc,
    const char *entrypoint_name
) {
    if (desc == nullptr) {
        fullmag_fem_set_handle_error(
            handle,
            std::string(entrypoint_name) + " received null mechanics descriptor");
        return false;
    }
    if (desc->abi_version != FULLMAG_FEM_MECHANICS_DESC_V1_ABI_VERSION ||
        desc->struct_size != sizeof(fullmag_fem_mechanics_desc_v1)) {
        fullmag_fem_set_handle_error(
            handle,
            std::string(entrypoint_name) + " received unsupported abi_version or struct_size");
        return false;
    }
    if ((desc->region_count > 0 && desc->regions == nullptr) ||
        (desc->boundary_condition_count > 0 && desc->boundary_conditions == nullptr) ||
        (desc->acoustic_drive_count > 0 && desc->acoustic_drives == nullptr)) {
        fullmag_fem_set_handle_error(
            handle,
            std::string(entrypoint_name) + " received null array pointer with non-zero count");
        return false;
    }
    return true;
}

#if FULLMAG_HAS_CUDA_RUNTIME
// Standalone elasticity bypasses the magnetic RK and minimizer attempt owners.
template <typename Compute>
bool run_pure_gpu_mechanics_attempt(
    fullmag::fem::Context &ctx, Compute compute, std::string &error
) {
    using namespace fullmag::fem;
    auto &receipt = ctx.gpu_state.execution_receipt;
    const uint64_t required = gpu_mechanics_required_operator_mask(ctx);
    const auto previous = gpu_execution_receipt_snapshot(receipt);
    if (!previous.plan_resolved) {
        gpu_execution_receipt_resolve_plan(
            receipt, required, required, 0, 0, FemGpuExecutionClass::DeviceResident,
            ctx.mfem_context.selected_device_index,
            static_cast<uint32_t>(ctx.base_plan.precision),
            static_cast<uint32_t>(ctx.base_plan.integrator));
    }
    auto &audit = ctx.transfer_audit.audit;
    gpu_execution_receipt_begin_attempt(receipt, audit.counters);
    if (!gpu_execution_receipt_attempt_active(receipt)) {
        error = "FEM GPU mechanics could not begin device operator accounting";
        return false;
    }
    {
        TransferAuditScope hot_loop(audit, TransferAuditScopeKind::HotLoop);
        if (!compute()) {
            gpu_execution_receipt_fail_attempt(receipt);
            return false;
        }
    }
    const auto stream = reinterpret_cast<cudaStream_t>(ctx.gpu_state.cuda.compute_stream);
    if (cudaStreamSynchronize(stream) != cudaSuccess) {
        gpu_execution_receipt_fail_attempt(receipt);
        error = "FEM GPU mechanics stream synchronization failed";
        return false;
    }
    if (audit.hot_loop_violation || !gpu_execution_receipt_update_attempt_transfer(receipt, audit.counters)) {
        gpu_execution_receipt_fail_attempt(receipt);
        error = "FEM GPU mechanics violated the device transfer contract";
        return false;
    }
    const bool no_correction = ctx.gpu_mechanics->green_lagrange_active &&
        ctx.gpu_mechanics->last_newton_iterations == 0;
    if (!gpu_execution_receipt_commit_mechanics_attempt(receipt, required, no_correction)) {
        error = "FEM GPU mechanics did not execute the required device operators";
        return false;
    }
    return true;
}
#endif

} // namespace

extern "C" {

#if defined(__GNUC__)
__attribute__((used, section(".fullmag_fem_abi"), aligned(8), visibility("default")))
#endif
extern const fullmag_fem_mesh_abi_record fullmag_fem_mesh_abi_record_v1 =
    make_mesh_abi_record();

int fullmag_fem_is_available(void) {
    const auto info = fullmag::fem::query_availability();
    return (info.native_fem_cpu_available != 0 || info.native_fem_gpu_available != 0) ? 1 : 0;
}

int fullmag_fem_get_availability_info(fullmag_fem_availability_info *out_info) {
    if (out_info == nullptr) {
        fullmag_fem_set_global_error(
            "fullmag_fem_get_availability_info received null out_info");
        return FULLMAG_FEM_ERR_INVALID;
    }
    *out_info = fullmag::fem::query_availability();
    return FULLMAG_FEM_OK;
}

int fullmag_fem_get_frequency_domain_availability_info(
    const fullmag_fem_frequency_domain_availability_request *request,
    fullmag_fem_frequency_domain_availability_info *out_info
) {
    if (request == nullptr || out_info == nullptr) {
        fullmag_fem_set_global_error(
            "fullmag_fem_get_frequency_domain_availability_info requires non-null request and out_info");
        return FULLMAG_FEM_ERR_INVALID;
    }

    namespace fd = fullmag::fem::frequency_domain;
    fd::FrequencyDomainAvailabilityRequest native_request{};
    if (!from_abi_study_kind(request->study_kind, &native_request.study_kind)) {
        fullmag_fem_set_global_error(
            "invalid frequency-domain study kind in availability request");
        return FULLMAG_FEM_ERR_INVALID;
    }
    native_request.requires_driven_solver = request->requires_driven_solver != 0;
    native_request.requires_modal_solver = request->requires_modal_solver != 0;
    native_request.requires_static_periodic_boundary =
        request->requires_static_periodic_boundary != 0;
    native_request.requires_floquet_boundary = request->requires_floquet_boundary != 0;
    native_request.requires_nonzero_k_dynamic_demag =
        request->requires_nonzero_k_dynamic_demag != 0;
    native_request.requires_gpu = request->requires_gpu != 0;
    native_request.strict_device = request->strict_device != 0;
    native_request.has_floquet_k_vector = request->has_floquet_k_vector != 0;
    native_request.floquet_k_vector_rad_per_m[0] =
        request->floquet_k_vector_rad_per_m[0];
    native_request.floquet_k_vector_rad_per_m[1] =
        request->floquet_k_vector_rad_per_m[1];
    native_request.floquet_k_vector_rad_per_m[2] =
        request->floquet_k_vector_rad_per_m[2];
    if (!from_abi_frequency_domain_phase_convention(
            request->phase_convention,
            &native_request.phase_convention)) {
        fullmag_fem_set_global_error(
            "invalid frequency-domain phase convention in availability request");
        return FULLMAG_FEM_ERR_INVALID;
    }

    const fd::FrequencyDomainAvailabilityResult native_result =
        fd::frequency_domain_availability(native_request);

    *out_info = {};
    out_info->status = to_abi_status(native_result.status);
    out_info->driven_response_available =
        native_result.driven_response_available ? 1 : 0;
    out_info->modal_solver_available = native_result.modal_solver_available ? 1 : 0;
    out_info->static_periodic_response_available =
        native_result.static_periodic_response_available ? 1 : 0;
    out_info->floquet_modal_available = native_result.floquet_modal_available ? 1 : 0;
    out_info->floquet_response_available =
        native_result.floquet_response_available ? 1 : 0;
    out_info->dynamic_demag_k_available =
        native_result.dynamic_demag_k_available ? 1 : 0;
    out_info->gpu_available = native_result.gpu_available ? 1 : 0;
    std::snprintf(
        out_info->status_name,
        sizeof(out_info->status_name),
        "%s",
        fd::status_to_string(native_result.status));
    std::snprintf(
        out_info->study_kind_name,
        sizeof(out_info->study_kind_name),
        "%s",
        fd::study_kind_to_string(native_request.study_kind));
    std::snprintf(
        out_info->reason,
        sizeof(out_info->reason),
        "%s",
        native_result.error_message != nullptr ? native_result.error_message : "");
    std::snprintf(
        out_info->diagnostics_json,
        sizeof(out_info->diagnostics_json),
        "%s",
        native_result.diagnostics_json != nullptr ? native_result.diagnostics_json : "");
    fullmag_fem_clear_global_error();
    return FULLMAG_FEM_OK;
}

int fullmag_fem_get_frequency_domain_dependency_info(
    fullmag_fem_frequency_domain_dependency_info *out_info
) {
    if (out_info == nullptr) {
        fullmag_fem_set_global_error(
            "fullmag_fem_get_frequency_domain_dependency_info received null out_info");
        return FULLMAG_FEM_ERR_INVALID;
    }

    *out_info = {};
    const bool petsc_available =
        FULLMAG_FEM_WITH_SLEPC != 0 && FULLMAG_FEM_PETSC_VERSION[0] != '\0';
    const bool slepc_available =
        FULLMAG_FEM_WITH_SLEPC != 0 && FULLMAG_FEM_SLEPC_VERSION[0] != '\0';
    const bool modal_eigen_native_cpu_slepc_available =
        FULLMAG_FEM_WITH_SLEPC != 0 && petsc_available && slepc_available;
    const char *reason = modal_eigen_native_cpu_slepc_available
                             ? ""
                             : "modal_eigen production CPU path requires PETSc/SLEPc, but fullmag_fem was built without SLEPc support";

    out_info->petsc_available = petsc_available ? 1 : 0;
    out_info->slepc_available = slepc_available ? 1 : 0;
    out_info->modal_eigen_native_cpu_slepc_available =
        modal_eigen_native_cpu_slepc_available ? 1 : 0;
    std::snprintf(
        out_info->petsc_version,
        sizeof(out_info->petsc_version),
        "%s",
        FULLMAG_FEM_PETSC_VERSION);
    std::snprintf(
        out_info->slepc_version,
        sizeof(out_info->slepc_version),
        "%s",
        FULLMAG_FEM_SLEPC_VERSION);
    std::snprintf(
        out_info->petsc_pkgconfig_dir,
        sizeof(out_info->petsc_pkgconfig_dir),
        "%s",
        FULLMAG_FEM_PETSC_PKGCONFIG_DIR);
    std::snprintf(
        out_info->slepc_pkgconfig_dir,
        sizeof(out_info->slepc_pkgconfig_dir),
        "%s",
        FULLMAG_FEM_SLEPC_PKGCONFIG_DIR);
    std::snprintf(
        out_info->petsc_find_module_file,
        sizeof(out_info->petsc_find_module_file),
        "%s",
        FULLMAG_FEM_PETSC_FIND_MODULE_FILE);
    std::snprintf(
        out_info->slepc_find_module_file,
        sizeof(out_info->slepc_find_module_file),
        "%s",
        FULLMAG_FEM_SLEPC_FIND_MODULE_FILE);
    std::snprintf(
        out_info->petsc_library_path,
        sizeof(out_info->petsc_library_path),
        "%s",
        FULLMAG_FEM_PETSC_LIBRARY_PATH);
    std::snprintf(
        out_info->slepc_library_path,
        sizeof(out_info->slepc_library_path),
        "%s",
        FULLMAG_FEM_SLEPC_LIBRARY_PATH);
    if (!modal_eigen_native_cpu_slepc_available) {
        std::snprintf(
            out_info->reason,
            sizeof(out_info->reason),
            "%s",
            reason);
    }
    std::snprintf(
        out_info->diagnostics_json,
        sizeof(out_info->diagnostics_json),
        "{\"schema_version\":\"fullmag_fem_frequency_domain_dependency_info.v1\","
        "\"native_source_snapshot_sha256\":\"%s\","
        "\"petsc_available\":%s,"
        "\"slepc_available\":%s,"
        "\"modal_eigen_native_cpu_slepc_available\":%s,"
        "\"petsc_version\":\"%s\","
        "\"slepc_version\":\"%s\","
        "\"petsc_pkgconfig_dir\":\"%s\","
        "\"slepc_pkgconfig_dir\":\"%s\","
        "\"petsc_find_module_file\":\"%s\","
        "\"slepc_find_module_file\":\"%s\","
        "\"petsc_library_path\":\"%s\","
        "\"slepc_library_path\":\"%s\","
        "\"reason\":\"%s\"}",
        fullmag::fem::runtime_source_snapshot_sha256(),
        petsc_available ? "true" : "false",
        slepc_available ? "true" : "false",
        modal_eigen_native_cpu_slepc_available ? "true" : "false",
        FULLMAG_FEM_PETSC_VERSION,
        FULLMAG_FEM_SLEPC_VERSION,
        FULLMAG_FEM_PETSC_PKGCONFIG_DIR,
        FULLMAG_FEM_SLEPC_PKGCONFIG_DIR,
        FULLMAG_FEM_PETSC_FIND_MODULE_FILE,
        FULLMAG_FEM_SLEPC_FIND_MODULE_FILE,
        FULLMAG_FEM_PETSC_LIBRARY_PATH,
        FULLMAG_FEM_SLEPC_LIBRARY_PATH,
        reason);
    fullmag_fem_clear_global_error();
    return FULLMAG_FEM_OK;
}

int fullmag_fem_get_frequency_domain_abi_layout(
    fullmag_fem_frequency_domain_abi_layout *out_layout
) {
    if (out_layout == nullptr) {
        fullmag_fem_set_global_error(
            "fullmag_fem_get_frequency_domain_abi_layout received null out_layout");
        return FULLMAG_FEM_ERR_INVALID;
    }

    *out_layout = {};
    out_layout->availability_request_size =
        sizeof(fullmag_fem_frequency_domain_availability_request);
    out_layout->availability_request_phase_convention_offset =
        offsetof(fullmag_fem_frequency_domain_availability_request, phase_convention);
    out_layout->availability_info_size =
        sizeof(fullmag_fem_frequency_domain_availability_info);
    out_layout->availability_info_diagnostics_json_offset =
        offsetof(fullmag_fem_frequency_domain_availability_info, diagnostics_json);
    out_layout->dependency_info_size =
        sizeof(fullmag_fem_frequency_domain_dependency_info);
    out_layout->dependency_info_modal_eigen_native_cpu_slepc_available_offset =
        offsetof(fullmag_fem_frequency_domain_dependency_info, modal_eigen_native_cpu_slepc_available);
    out_layout->dependency_info_diagnostics_json_offset =
        offsetof(fullmag_fem_frequency_domain_dependency_info, diagnostics_json);
    out_layout->sweep_progress_size =
        sizeof(fullmag_fem_frequency_domain_sweep_progress);
    out_layout->sweep_progress_progress_json_offset =
        offsetof(fullmag_fem_frequency_domain_sweep_progress, progress_json);
    out_layout->progress_size =
        sizeof(fullmag_fem_frequency_domain_progress);
    out_layout->progress_converged_offset =
        offsetof(fullmag_fem_frequency_domain_progress, converged);
    out_layout->exchange_edge_size =
        sizeof(fullmag_fem_frequency_domain_exchange_edge);
    out_layout->exchange_edge_stiffness_offset =
        offsetof(fullmag_fem_frequency_domain_exchange_edge, stiffness);
    out_layout->periodic_node_pair_size =
        sizeof(fullmag_fem_frequency_domain_periodic_node_pair);
    out_layout->periodic_node_pair_node_b_offset =
        offsetof(fullmag_fem_frequency_domain_periodic_node_pair, node_b);
    out_layout->floquet_periodic_pair_size =
        sizeof(fullmag_fem_frequency_domain_floquet_periodic_pair);
    out_layout->floquet_periodic_pair_phase_rad_offset =
        offsetof(fullmag_fem_frequency_domain_floquet_periodic_pair, phase_rad);
    out_layout->dmi_element_size =
        sizeof(fullmag_fem_frequency_domain_dmi_element);
    out_layout->dmi_element_normal_offset =
        offsetof(fullmag_fem_frequency_domain_dmi_element, normal);
    out_layout->driven_response_request_size =
        sizeof(fullmag_fem_frequency_domain_driven_response_request);
    out_layout->driven_response_request_abi_version_offset =
        offsetof(fullmag_fem_frequency_domain_driven_response_request, abi_version);
    out_layout->driven_response_request_struct_size_offset =
        offsetof(fullmag_fem_frequency_domain_driven_response_request, struct_size);
    out_layout->driven_response_request_requested_execution_lane_offset =
        offsetof(fullmag_fem_frequency_domain_driven_response_request, requested_execution_lane);
    out_layout->driven_response_request_progress_callback_offset =
        offsetof(fullmag_fem_frequency_domain_driven_response_request, progress_callback);
    out_layout->driven_response_request_tiny_validation_drive_imag_offset =
        offsetof(fullmag_fem_frequency_domain_driven_response_request, tiny_validation_drive_imag);
    out_layout->driven_response_request_phase_convention_offset =
        offsetof(fullmag_fem_frequency_domain_driven_response_request, phase_convention);
    out_layout->driven_response_request_drive_kind_offset =
        offsetof(fullmag_fem_frequency_domain_driven_response_request, drive_kind);
    out_layout->driven_response_request_require_nonzero_rhs_offset =
        offsetof(fullmag_fem_frequency_domain_driven_response_request, require_nonzero_rhs);
    out_layout->driven_response_request_mfem_floquet_periodic_pair_count_offset =
        offsetof(fullmag_fem_frequency_domain_driven_response_request, mfem_floquet_periodic_pair_count);
    out_layout->driven_response_request_periodic_airbox_magnetostatic_periodic_node_pairs_offset =
        offsetof(fullmag_fem_frequency_domain_driven_response_request, periodic_airbox_magnetostatic_periodic_node_pairs);
    out_layout->driven_response_request_periodic_airbox_coupled_block_enabled_offset =
        offsetof(fullmag_fem_frequency_domain_driven_response_request, periodic_airbox_coupled_block_enabled);
    out_layout->driven_response_request_periodic_airbox_coupled_block_apply_stiffness_offset =
        offsetof(fullmag_fem_frequency_domain_driven_response_request, periodic_airbox_coupled_block_apply_stiffness);
    out_layout->driven_response_request_periodic_airbox_coupled_block_apply_complex_stiffness_offset =
        offsetof(fullmag_fem_frequency_domain_driven_response_request, periodic_airbox_coupled_block_apply_complex_stiffness);
    out_layout->driven_response_request_periodic_airbox_coupled_block_operator_user_data_offset =
        offsetof(fullmag_fem_frequency_domain_driven_response_request, periodic_airbox_coupled_block_operator_user_data);
    out_layout->driven_response_request_mfem_apply_demag_tangent_offset =
        offsetof(fullmag_fem_frequency_domain_driven_response_request, mfem_apply_demag_tangent);
    out_layout->driven_response_request_mfem_demag_tangent_user_data_offset =
        offsetof(fullmag_fem_frequency_domain_driven_response_request, mfem_demag_tangent_user_data);
    out_layout->driven_response_request_mfem_demag_tangent_matrix_row_major_offset =
        offsetof(fullmag_fem_frequency_domain_driven_response_request, mfem_demag_tangent_matrix_row_major);
    out_layout->driven_response_request_solver_relative_tolerance_offset =
        offsetof(fullmag_fem_frequency_domain_driven_response_request, solver_relative_tolerance);
    out_layout->driven_response_request_solver_absolute_tolerance_offset =
        offsetof(fullmag_fem_frequency_domain_driven_response_request, solver_absolute_tolerance);
    out_layout->driven_response_request_solver_max_iterations_offset =
        offsetof(fullmag_fem_frequency_domain_driven_response_request, solver_max_iterations);
    out_layout->driven_response_request_solver_restart_iterations_offset =
        offsetof(fullmag_fem_frequency_domain_driven_response_request, solver_restart_iterations);
    out_layout->driven_response_request_solver_progress_interval_iterations_offset =
        offsetof(fullmag_fem_frequency_domain_driven_response_request, solver_progress_interval_iterations);
    out_layout->driven_response_request_tiny_validation_drive_real_value_count_offset =
        offsetof(fullmag_fem_frequency_domain_driven_response_request, tiny_validation_drive_real_value_count);
    out_layout->driven_response_request_mfem_equilibrium_m_value_count_offset =
        offsetof(fullmag_fem_frequency_domain_driven_response_request, mfem_equilibrium_m_value_count);
    out_layout->driven_response_request_mfem_drive_real_value_count_offset =
        offsetof(fullmag_fem_frequency_domain_driven_response_request, mfem_drive_real_value_count);
    out_layout->driven_response_request_periodic_airbox_coupled_block_drive_real_value_count_offset =
        offsetof(fullmag_fem_frequency_domain_driven_response_request, periodic_airbox_coupled_block_drive_real_value_count);
    out_layout->solve_result_size =
        sizeof(fullmag_fem_frequency_domain_solve_result);
    out_layout->solve_result_artifact_manifest_path_offset =
        offsetof(fullmag_fem_frequency_domain_solve_result, artifact_manifest_path);
    out_layout->modal_abi_schema = 1u;
    out_layout->modal_abi_version = FULLMAG_FEM_FREQUENCY_DOMAIN_ABI_VERSION;
    out_layout->modal_eigen_request_size = sizeof(FullmagFemModalEigenRequest);
    out_layout->modal_eigen_request_struct_size_offset =
        offsetof(FullmagFemModalEigenRequest, struct_size);
    out_layout->modal_eigen_request_shared_domain_payload_offset =
        offsetof(FullmagFemModalEigenRequest, shared_domain_payload);
    /* v1 remains the legacy V17-prefix manifest.  The V18 descriptor tail is
       published only through the explicit v3 manifest below. */
    out_layout->modal_shared_domain_payload_size =
        offsetof(FullmagFemModalSharedDomainPayload, linearization_descriptor);
    out_layout->modal_shared_domain_payload_struct_size_offset =
        offsetof(FullmagFemModalSharedDomainPayload, struct_size);
    out_layout->modal_shared_domain_payload_mesh_certificate_digest_offset =
        offsetof(FullmagFemModalSharedDomainPayload, mesh_certificate_digest);
    out_layout->modal_shared_domain_payload_map_binding_digest_offset =
        offsetof(FullmagFemModalSharedDomainPayload, mesh_certificate_map_binding_digest);
    out_layout->modal_shared_domain_payload_bias_field_sample_id_offset =
        offsetof(FullmagFemModalSharedDomainPayload, bias_field_sample_id);
    out_layout->modal_frequency_domain_result_size = sizeof(FullmagFemFrequencyDomainResult);
    out_layout->modal_frequency_domain_result_struct_size_offset =
        offsetof(FullmagFemFrequencyDomainResult, struct_size);
    out_layout->modal_frequency_domain_result_resolved_engine_id_offset =
        offsetof(FullmagFemFrequencyDomainResult, resolved_engine_id);
    out_layout->modal_csr_matrix_view_size = sizeof(FullmagFemCsrMatrixView);
    out_layout->modal_csr_matrix_view_values_len_offset =
        offsetof(FullmagFemCsrMatrixView, values_len);
    out_layout->modal_eigen_request_abi_version_offset =
        offsetof(FullmagFemModalEigenRequest, abi_version);
    out_layout->modal_eigen_request_operator_request_offset =
        offsetof(FullmagFemModalEigenRequest, operator_request);
    out_layout->modal_eigen_request_spectral_transform_kind_offset =
        offsetof(FullmagFemModalEigenRequest, spectral_transform_kind);
    out_layout->modal_eigen_request_execution_target_offset =
        offsetof(FullmagFemModalEigenRequest, execution_target);
    out_layout->modal_eigen_request_scalar_representation_offset =
        offsetof(FullmagFemModalEigenRequest, scalar_representation);
    out_layout->modal_eigen_request_result_field_representation_offset =
        offsetof(FullmagFemModalEigenRequest, result_field_representation);
    out_layout->modal_shared_domain_payload_abi_version_offset =
        offsetof(FullmagFemModalSharedDomainPayload, abi_version);
    out_layout->modal_shared_domain_payload_mesh_offset =
        offsetof(FullmagFemModalSharedDomainPayload, mesh);
    out_layout->modal_shared_domain_payload_magnetic_a_qq_csr_offset =
        offsetof(FullmagFemModalSharedDomainPayload, magnetic_a_qq_csr);
    out_layout->modal_shared_domain_payload_scalar_reduced_node_offset =
        offsetof(FullmagFemModalSharedDomainPayload, scalar_reduced_node);
    out_layout->modal_shared_domain_payload_magnetic_reduced_node_offset =
        offsetof(FullmagFemModalSharedDomainPayload, magnetic_reduced_node);
    out_layout->modal_shared_domain_payload_magnetic_pair_count_offset =
        offsetof(FullmagFemModalSharedDomainPayload, magnetic_pair_count);
    out_layout->modal_shared_domain_payload_airbox_pair_count_offset =
        offsetof(FullmagFemModalSharedDomainPayload, airbox_pair_count);
    out_layout->modal_shared_domain_payload_boundary_marker_offset =
        offsetof(FullmagFemModalSharedDomainPayload, boundary_marker);
    out_layout->modal_shared_domain_payload_mesh_certificate_schema_offset =
        offsetof(FullmagFemModalSharedDomainPayload, mesh_certificate_schema);
    out_layout->modal_shared_domain_payload_equilibrium_digest_offset =
        offsetof(FullmagFemModalSharedDomainPayload, equilibrium_digest);
    out_layout->modal_shared_domain_payload_linearization_state_digest_offset =
        offsetof(FullmagFemModalSharedDomainPayload, linearization_state_digest);
    out_layout->modal_shared_domain_payload_boundary_gauge_digest_offset =
        offsetof(FullmagFemModalSharedDomainPayload, boundary_gauge_digest);
    out_layout->modal_shared_domain_payload_bias_field_sample_index_offset =
        offsetof(FullmagFemModalSharedDomainPayload, bias_field_sample_index);
    out_layout->modal_shared_domain_payload_bias_field_sample_signature_offset =
        offsetof(FullmagFemModalSharedDomainPayload, bias_field_sample_signature);
    out_layout->modal_shared_domain_payload_magnetic_part_identity_offset =
        offsetof(FullmagFemModalSharedDomainPayload, magnetic_part_identity);
    out_layout->modal_shared_domain_payload_airbox_part_identity_offset =
        offsetof(FullmagFemModalSharedDomainPayload, airbox_part_identity);
    out_layout->modal_frequency_domain_result_abi_version_offset =
        offsetof(FullmagFemFrequencyDomainResult, abi_version);
    out_layout->modal_frequency_domain_result_status_offset =
        offsetof(FullmagFemFrequencyDomainResult, status);
    out_layout->modal_frequency_domain_result_error_message_offset =
        offsetof(FullmagFemFrequencyDomainResult, error_message);
    out_layout->modal_frequency_domain_result_mode_lambda_offset =
        offsetof(FullmagFemFrequencyDomainResult, mode_lambda);
    out_layout->modal_frequency_domain_result_resolved_execution_target_offset =
        offsetof(FullmagFemFrequencyDomainResult, resolved_execution_target);
    out_layout->modal_frequency_domain_result_resolved_scalar_representation_offset =
        offsetof(FullmagFemFrequencyDomainResult, resolved_scalar_representation);
    out_layout->modal_frequency_domain_result_resolved_spectral_transform_kind_offset =
        offsetof(FullmagFemFrequencyDomainResult, resolved_spectral_transform_kind);
    out_layout->modal_frequency_domain_result_resolved_fallback_state_offset =
        offsetof(FullmagFemFrequencyDomainResult, resolved_fallback_state);
    out_layout->modal_frequency_domain_result_resolved_fallback_reason_offset =
        offsetof(FullmagFemFrequencyDomainResult, resolved_fallback_reason);
    out_layout->modal_csr_matrix_view_row_count_offset =
        offsetof(FullmagFemCsrMatrixView, row_count);
    out_layout->modal_csr_matrix_view_column_count_offset =
        offsetof(FullmagFemCsrMatrixView, column_count);
    out_layout->modal_csr_matrix_view_row_offsets_offset =
        offsetof(FullmagFemCsrMatrixView, row_offsets);
    out_layout->modal_csr_matrix_view_row_offsets_len_offset =
        offsetof(FullmagFemCsrMatrixView, row_offsets_len);
    out_layout->modal_csr_matrix_view_column_indices_offset =
        offsetof(FullmagFemCsrMatrixView, column_indices);
    out_layout->modal_csr_matrix_view_column_indices_len_offset =
        offsetof(FullmagFemCsrMatrixView, column_indices_len);
    out_layout->modal_csr_matrix_view_values_offset =
        offsetof(FullmagFemCsrMatrixView, values);
    return FULLMAG_FEM_OK;
}

int fullmag_fem_get_frequency_domain_modal_abi_layout_v2(
    fullmag_fem_frequency_domain_modal_abi_layout_v2 *out_layout
) {
    static_assert(
        FULLMAG_FEM_MODAL_EIGEN_REQUEST_FIELD_COUNT <= 128u,
        "modal request manifest capacity must cover the append-only field list");
    static_assert(
        FULLMAG_FEM_MODAL_LINEARIZED_OPERATOR_REQUEST_FIELD_COUNT <= 32u,
        "modal operator manifest capacity must cover the append-only field list");
    static_assert(
        FULLMAG_FEM_MODAL_SHARED_DOMAIN_PAYLOAD_FIELD_COUNT <= 128u,
        "modal payload manifest capacity must cover the append-only field list");
    static_assert(
        FULLMAG_FEM_MODAL_FREQUENCY_DOMAIN_RESULT_FIELD_COUNT <= 64u,
        "modal result manifest capacity must cover the append-only field list");
    static_assert(
        FULLMAG_FEM_MODAL_CSR_MATRIX_VIEW_FIELD_COUNT <= 8u,
        "modal CSR manifest capacity must cover the append-only field list");
    static_assert(
        FULLMAG_FEM_MODAL_CERTIFICATE_V6_RELATION_FIELD_COUNT <= 8u,
        "modal v6 relation manifest capacity must cover the append-only field list");
    static_assert(
        FULLMAG_FEM_MODAL_CERTIFICATE_V6_REGION_ROLE_FIELD_COUNT <= 4u,
        "modal v6 region-role manifest capacity must cover the append-only field list");
    static_assert(
        FULLMAG_FEM_MODAL_CERTIFICATE_V6_CLASS_DIGEST_FIELD_COUNT <= 8u,
        "modal v6 class-digest manifest capacity must cover the append-only field list");
    static_assert(
        FULLMAG_FEM_MODAL_CERTIFICATE_V6_VIEW_FIELD_COUNT <= 32u,
        "modal v6 view manifest capacity must cover the append-only field list");
    static_assert(
        FULLMAG_FEM_MODAL_CERTIFICATE_V6_BINDING_REQUEST_FIELD_COUNT <= 8u,
        "modal v6 binding-request manifest capacity must cover the append-only field list");
    if (out_layout == nullptr ||
        out_layout->struct_size < sizeof(fullmag_fem_frequency_domain_modal_abi_layout_v2)) {
        fullmag_fem_set_global_error(
            "fullmag_fem_get_frequency_domain_modal_abi_layout_v2 requires its full v2 struct");
        return FULLMAG_FEM_ERR_INVALID;
    }
    *out_layout = {};
    out_layout->abi_version = FULLMAG_FEM_FREQUENCY_DOMAIN_MODAL_ABI_LAYOUT_V2;
    out_layout->struct_size = sizeof(*out_layout);
    out_layout->modal_abi_schema = 2u;
    out_layout->modal_eigen_request_size = sizeof(FullmagFemModalEigenRequest);
    out_layout->modal_linearized_operator_request_size =
        sizeof(FullmagFemLinearizedOperatorRequest);
    out_layout->modal_shared_domain_payload_size =
        offsetof(FullmagFemModalSharedDomainPayload, linearization_descriptor);
    out_layout->modal_frequency_domain_result_size = sizeof(FullmagFemFrequencyDomainResult);
    out_layout->modal_csr_matrix_view_size = sizeof(FullmagFemCsrMatrixView);
#define FULLMAG_FEM_V2_REQUEST_OFFSET(member) offsetof(FullmagFemModalEigenRequest, member),
    constexpr std::uint64_t request_offsets[] = {
        FULLMAG_FEM_MODAL_EIGEN_REQUEST_FIELD_LIST(FULLMAG_FEM_V2_REQUEST_OFFSET)
    };
#undef FULLMAG_FEM_V2_REQUEST_OFFSET
#define FULLMAG_FEM_V2_OPERATOR_OFFSET(member) offsetof(FullmagFemLinearizedOperatorRequest, member),
    constexpr std::uint64_t operator_offsets[] = {
        FULLMAG_FEM_MODAL_LINEARIZED_OPERATOR_REQUEST_FIELD_LIST(FULLMAG_FEM_V2_OPERATOR_OFFSET)
    };
#undef FULLMAG_FEM_V2_OPERATOR_OFFSET
#define FULLMAG_FEM_V2_PAYLOAD_OFFSET(member) offsetof(FullmagFemModalSharedDomainPayload, member),
    constexpr std::uint64_t payload_offsets[] = {
        FULLMAG_FEM_MODAL_SHARED_DOMAIN_PAYLOAD_FIELD_LIST(FULLMAG_FEM_V2_PAYLOAD_OFFSET)
    };
#undef FULLMAG_FEM_V2_PAYLOAD_OFFSET
#define FULLMAG_FEM_V2_RESULT_OFFSET(member) offsetof(FullmagFemFrequencyDomainResult, member),
    constexpr std::uint64_t result_offsets[] = {
        FULLMAG_FEM_MODAL_FREQUENCY_DOMAIN_RESULT_FIELD_LIST(FULLMAG_FEM_V2_RESULT_OFFSET)
    };
#undef FULLMAG_FEM_V2_RESULT_OFFSET
#define FULLMAG_FEM_V2_CSR_OFFSET(member) offsetof(FullmagFemCsrMatrixView, member),
    constexpr std::uint64_t csr_offsets[] = {
        FULLMAG_FEM_MODAL_CSR_MATRIX_VIEW_FIELD_LIST(FULLMAG_FEM_V2_CSR_OFFSET)
    };
#undef FULLMAG_FEM_V2_CSR_OFFSET
#define FULLMAG_FEM_V2_V6_RELATION_OFFSET(member) \
    offsetof(FullmagFemModalCertificateV6Relation, member),
    constexpr std::uint64_t v6_relation_offsets[] = {
        FULLMAG_FEM_MODAL_CERTIFICATE_V6_RELATION_FIELD_LIST(
            FULLMAG_FEM_V2_V6_RELATION_OFFSET)
    };
#undef FULLMAG_FEM_V2_V6_RELATION_OFFSET
#define FULLMAG_FEM_V2_V6_REGION_ROLE_OFFSET(member) \
    offsetof(FullmagFemModalCertificateV6RegionRole, member),
    constexpr std::uint64_t v6_region_role_offsets[] = {
        FULLMAG_FEM_MODAL_CERTIFICATE_V6_REGION_ROLE_FIELD_LIST(
            FULLMAG_FEM_V2_V6_REGION_ROLE_OFFSET)
    };
#undef FULLMAG_FEM_V2_V6_REGION_ROLE_OFFSET
#define FULLMAG_FEM_V2_V6_CLASS_DIGEST_OFFSET(member) \
    offsetof(FullmagFemModalCertificateV6ClassDigest, member),
    constexpr std::uint64_t v6_class_digest_offsets[] = {
        FULLMAG_FEM_MODAL_CERTIFICATE_V6_CLASS_DIGEST_FIELD_LIST(
            FULLMAG_FEM_V2_V6_CLASS_DIGEST_OFFSET)
    };
#undef FULLMAG_FEM_V2_V6_CLASS_DIGEST_OFFSET
#define FULLMAG_FEM_V2_V6_VIEW_OFFSET(member) \
    offsetof(FullmagFemModalCertificateV6View, member),
    constexpr std::uint64_t v6_view_offsets[] = {
        FULLMAG_FEM_MODAL_CERTIFICATE_V6_VIEW_FIELD_LIST(FULLMAG_FEM_V2_V6_VIEW_OFFSET)
    };
#undef FULLMAG_FEM_V2_V6_VIEW_OFFSET
#define FULLMAG_FEM_V2_V6_BINDING_REQUEST_OFFSET(member) \
    offsetof(FullmagFemModalCertificateV6BindingRequest, member),
    constexpr std::uint64_t v6_binding_request_offsets[] = {
        FULLMAG_FEM_MODAL_CERTIFICATE_V6_BINDING_REQUEST_FIELD_LIST(
            FULLMAG_FEM_V2_V6_BINDING_REQUEST_OFFSET)
    };
#undef FULLMAG_FEM_V2_V6_BINDING_REQUEST_OFFSET
    out_layout->modal_eigen_request_field_count = FULLMAG_FEM_MODAL_EIGEN_REQUEST_FIELD_COUNT;
    out_layout->modal_linearized_operator_request_field_count =
        FULLMAG_FEM_MODAL_LINEARIZED_OPERATOR_REQUEST_FIELD_COUNT;
    out_layout->modal_shared_domain_payload_field_count =
        FULLMAG_FEM_MODAL_SHARED_DOMAIN_PAYLOAD_FIELD_COUNT;
    out_layout->modal_frequency_domain_result_field_count =
        FULLMAG_FEM_MODAL_FREQUENCY_DOMAIN_RESULT_FIELD_COUNT;
    out_layout->modal_csr_matrix_view_field_count = FULLMAG_FEM_MODAL_CSR_MATRIX_VIEW_FIELD_COUNT;
    std::copy(request_offsets, request_offsets + FULLMAG_FEM_MODAL_EIGEN_REQUEST_FIELD_COUNT,
              out_layout->modal_eigen_request_field_offsets);
    std::copy(operator_offsets, operator_offsets + FULLMAG_FEM_MODAL_LINEARIZED_OPERATOR_REQUEST_FIELD_COUNT,
              out_layout->modal_linearized_operator_request_field_offsets);
    std::copy(payload_offsets, payload_offsets + FULLMAG_FEM_MODAL_SHARED_DOMAIN_PAYLOAD_FIELD_COUNT,
              out_layout->modal_shared_domain_payload_field_offsets);
    std::copy(result_offsets, result_offsets + FULLMAG_FEM_MODAL_FREQUENCY_DOMAIN_RESULT_FIELD_COUNT,
              out_layout->modal_frequency_domain_result_field_offsets);
    std::copy(csr_offsets, csr_offsets + FULLMAG_FEM_MODAL_CSR_MATRIX_VIEW_FIELD_COUNT,
              out_layout->modal_csr_matrix_view_field_offsets);
    out_layout->modal_certificate_v6_relation_size =
        sizeof(FullmagFemModalCertificateV6Relation);
    out_layout->modal_certificate_v6_relation_field_count =
        FULLMAG_FEM_MODAL_CERTIFICATE_V6_RELATION_FIELD_COUNT;
    out_layout->modal_certificate_v6_region_role_size =
        sizeof(FullmagFemModalCertificateV6RegionRole);
    out_layout->modal_certificate_v6_region_role_field_count =
        FULLMAG_FEM_MODAL_CERTIFICATE_V6_REGION_ROLE_FIELD_COUNT;
    out_layout->modal_certificate_v6_class_digest_size =
        sizeof(FullmagFemModalCertificateV6ClassDigest);
    out_layout->modal_certificate_v6_class_digest_field_count =
        FULLMAG_FEM_MODAL_CERTIFICATE_V6_CLASS_DIGEST_FIELD_COUNT;
    out_layout->modal_certificate_v6_view_size = sizeof(FullmagFemModalCertificateV6View);
    out_layout->modal_certificate_v6_view_field_count =
        FULLMAG_FEM_MODAL_CERTIFICATE_V6_VIEW_FIELD_COUNT;
    out_layout->modal_certificate_v6_binding_request_size =
        sizeof(FullmagFemModalCertificateV6BindingRequest);
    out_layout->modal_certificate_v6_binding_request_field_count =
        FULLMAG_FEM_MODAL_CERTIFICATE_V6_BINDING_REQUEST_FIELD_COUNT;
    std::copy(v6_relation_offsets,
              v6_relation_offsets + FULLMAG_FEM_MODAL_CERTIFICATE_V6_RELATION_FIELD_COUNT,
              out_layout->modal_certificate_v6_relation_field_offsets);
    std::copy(v6_region_role_offsets,
              v6_region_role_offsets + FULLMAG_FEM_MODAL_CERTIFICATE_V6_REGION_ROLE_FIELD_COUNT,
              out_layout->modal_certificate_v6_region_role_field_offsets);
    std::copy(v6_class_digest_offsets,
              v6_class_digest_offsets + FULLMAG_FEM_MODAL_CERTIFICATE_V6_CLASS_DIGEST_FIELD_COUNT,
              out_layout->modal_certificate_v6_class_digest_field_offsets);
    std::copy(v6_view_offsets,
              v6_view_offsets + FULLMAG_FEM_MODAL_CERTIFICATE_V6_VIEW_FIELD_COUNT,
              out_layout->modal_certificate_v6_view_field_offsets);
    std::copy(v6_binding_request_offsets,
              v6_binding_request_offsets +
                  FULLMAG_FEM_MODAL_CERTIFICATE_V6_BINDING_REQUEST_FIELD_COUNT,
              out_layout->modal_certificate_v6_binding_request_field_offsets);
    fullmag_fem_clear_global_error();
    return FULLMAG_FEM_OK;
}

int fullmag_fem_get_frequency_domain_modal_abi_layout_v3(
    fullmag_fem_frequency_domain_modal_abi_layout_v3 *out_layout
) {
    static_assert(
        FULLMAG_FEM_MODAL_LINEARIZATION_DESCRIPTOR_FIELD_COUNT <= 128u,
        "modal linearization descriptor manifest capacity must cover the append-only field list");
    if (out_layout == nullptr ||
        out_layout->v2.struct_size < sizeof(fullmag_fem_frequency_domain_modal_abi_layout_v3)) {
        fullmag_fem_set_global_error(
            "fullmag_fem_get_frequency_domain_modal_abi_layout_v3 requires its full v3 struct");
        return FULLMAG_FEM_ERR_INVALID;
    }

    *out_layout = {};
    out_layout->v2.struct_size = sizeof(fullmag_fem_frequency_domain_modal_abi_layout_v2);
    if (fullmag_fem_get_frequency_domain_modal_abi_layout_v2(&out_layout->v2) != FULLMAG_FEM_OK) {
        return FULLMAG_FEM_ERR_INVALID;
    }
    /* v3's nested envelope is the frozen V18 view: retain the v2 field
       ordering and append only the descriptor/material pointers. */
    out_layout->v2.modal_shared_domain_payload_size =
        offsetof(FullmagFemModalSharedDomainPayload, exchange_material_view) +
        sizeof(const FullmagFemModalExchangeMaterialView *);
    out_layout->v2.modal_shared_domain_payload_field_count =
        FULLMAG_FEM_MODAL_SHARED_DOMAIN_PAYLOAD_FIELD_COUNT + 2u;
    out_layout->v2.modal_shared_domain_payload_field_offsets[
        FULLMAG_FEM_MODAL_SHARED_DOMAIN_PAYLOAD_FIELD_COUNT] =
        offsetof(FullmagFemModalSharedDomainPayload, linearization_descriptor);
    out_layout->v2.modal_shared_domain_payload_field_offsets[
        FULLMAG_FEM_MODAL_SHARED_DOMAIN_PAYLOAD_FIELD_COUNT + 1u] =
        offsetof(FullmagFemModalSharedDomainPayload, exchange_material_view);

    out_layout->v2.abi_version = FULLMAG_FEM_FREQUENCY_DOMAIN_MODAL_ABI_LAYOUT_V3;
    out_layout->modal_linearization_descriptor_size =
        sizeof(FullmagFemModalLinearizationDescriptor);
    out_layout->modal_linearization_descriptor_field_count =
        FULLMAG_FEM_MODAL_LINEARIZATION_DESCRIPTOR_FIELD_COUNT;
#define FULLMAG_FEM_V3_DESCRIPTOR_OFFSET(member) \
    offsetof(FullmagFemModalLinearizationDescriptor, member),
    constexpr std::uint64_t descriptor_offsets[] = {
        FULLMAG_FEM_MODAL_LINEARIZATION_DESCRIPTOR_FIELD_LIST(
            FULLMAG_FEM_V3_DESCRIPTOR_OFFSET)
    };
#undef FULLMAG_FEM_V3_DESCRIPTOR_OFFSET
    std::copy(
        descriptor_offsets,
        descriptor_offsets + FULLMAG_FEM_MODAL_LINEARIZATION_DESCRIPTOR_FIELD_COUNT,
        out_layout->modal_linearization_descriptor_field_offsets);
    out_layout->modal_exchange_material_view_size =
        sizeof(FullmagFemModalExchangeMaterialView);
    out_layout->modal_exchange_material_view_field_count =
        FULLMAG_FEM_MODAL_EXCHANGE_MATERIAL_VIEW_FIELD_COUNT;
#define FULLMAG_FEM_V3_MATERIAL_OFFSET(member) \
    offsetof(FullmagFemModalExchangeMaterialView, member),
    constexpr std::uint64_t material_view_offsets[] = {
        FULLMAG_FEM_MODAL_EXCHANGE_MATERIAL_VIEW_FIELD_LIST(
            FULLMAG_FEM_V3_MATERIAL_OFFSET)
    };
#undef FULLMAG_FEM_V3_MATERIAL_OFFSET
    std::copy(
        material_view_offsets,
        material_view_offsets + FULLMAG_FEM_MODAL_EXCHANGE_MATERIAL_VIEW_FIELD_COUNT,
        out_layout->modal_exchange_material_view_field_offsets);
    fullmag_fem_clear_global_error();
    return FULLMAG_FEM_OK;
}

int fullmag_fem_get_frequency_domain_modal_abi_layout_v4(
    fullmag_fem_frequency_domain_modal_abi_layout_v4 *out_layout
) {
    static_assert(
        FULLMAG_FEM_MODAL_SHARED_DOMAIN_PAYLOAD_FIELD_COUNT + 2u + 6u <= 128u,
        "modal v4 payload manifest capacity must cover the acceptance tail");
    if (out_layout == nullptr ||
        out_layout->v3.v2.struct_size <
            sizeof(fullmag_fem_frequency_domain_modal_abi_layout_v4)) {
        fullmag_fem_set_global_error(
            "fullmag_fem_get_frequency_domain_modal_abi_layout_v4 requires its full v4 struct");
        return FULLMAG_FEM_ERR_INVALID;
    }
    *out_layout = {};
    out_layout->v3.v2.struct_size =
        sizeof(fullmag_fem_frequency_domain_modal_abi_layout_v3);
    if (fullmag_fem_get_frequency_domain_modal_abi_layout_v3(&out_layout->v3) !=
        FULLMAG_FEM_OK) {
        return FULLMAG_FEM_ERR_INVALID;
    }
    constexpr std::uint64_t acceptance_offsets[] = {
        offsetof(FullmagFemModalSharedDomainPayload, acceptance_criterion),
        offsetof(FullmagFemModalSharedDomainPayload, acceptance_metric_kind),
        offsetof(FullmagFemModalSharedDomainPayload, acceptance_unit),
        offsetof(FullmagFemModalSharedDomainPayload, acceptance_metric_value),
        offsetof(FullmagFemModalSharedDomainPayload, acceptance_threshold),
        offsetof(FullmagFemModalSharedDomainPayload, acceptance_certificate_sha256),
    };
    constexpr std::size_t acceptance_field_count =
        sizeof(acceptance_offsets) / sizeof(acceptance_offsets[0]);
    out_layout->v3.v2.modal_shared_domain_payload_size =
        offsetof(FullmagFemModalSharedDomainPayload, acceptance_certificate_sha256) +
        sizeof(const char *);
    out_layout->v3.v2.modal_shared_domain_payload_field_count +=
        acceptance_field_count;
    std::copy(
        acceptance_offsets,
        acceptance_offsets + acceptance_field_count,
        out_layout->v3.v2.modal_shared_domain_payload_field_offsets +
            FULLMAG_FEM_MODAL_SHARED_DOMAIN_PAYLOAD_FIELD_COUNT + 2u);
    out_layout->v3.v2.abi_version =
        FULLMAG_FEM_FREQUENCY_DOMAIN_MODAL_ABI_LAYOUT_V4;
    out_layout->v3.v2.modal_abi_schema = 4u;
    out_layout->modal_acceptance_certificate_field_count =
        acceptance_field_count;
    std::copy(
        acceptance_offsets,
        acceptance_offsets + acceptance_field_count,
        out_layout->modal_acceptance_certificate_field_offsets);
    fullmag_fem_clear_global_error();
    return FULLMAG_FEM_OK;
}

int fullmag_fem_get_frequency_domain_modal_abi_layout_v5(
    fullmag_fem_frequency_domain_modal_abi_layout_v5 *out_layout
) {
    static_assert(
        FULLMAG_FEM_MODAL_GPU_ATTESTATION_V1_FIELD_COUNT <= 128u,
        "modal GPU attestation manifest capacity must cover V1");
    if (out_layout == nullptr ||
        out_layout->v4.v3.v2.struct_size <
            sizeof(fullmag_fem_frequency_domain_modal_abi_layout_v5)) {
        fullmag_fem_set_global_error(
            "fullmag_fem_get_frequency_domain_modal_abi_layout_v5 requires its full v5 struct");
        return FULLMAG_FEM_ERR_INVALID;
    }
    *out_layout = {};
    out_layout->v4.v3.v2.struct_size =
        sizeof(fullmag_fem_frequency_domain_modal_abi_layout_v4);
    if (fullmag_fem_get_frequency_domain_modal_abi_layout_v4(&out_layout->v4) !=
        FULLMAG_FEM_OK) {
        return FULLMAG_FEM_ERR_INVALID;
    }
    constexpr std::uint64_t result_offsets[] = {
        offsetof(FullmagFemFrequencyDomainResultV20, abi_version),
        offsetof(FullmagFemFrequencyDomainResultV20, struct_size),
        offsetof(FullmagFemFrequencyDomainResultV20, scientific_result_v18),
        offsetof(FullmagFemFrequencyDomainResultV20, gpu_attestation),
    };
#define FULLMAG_FEM_V5_ATTESTATION_OFFSET(member) \
    offsetof(FullmagFemModalGpuAttestationV1, member),
    constexpr std::uint64_t attestation_offsets[] = {
        FULLMAG_FEM_MODAL_GPU_ATTESTATION_V1_FIELD_LIST(
            FULLMAG_FEM_V5_ATTESTATION_OFFSET)
    };
#undef FULLMAG_FEM_V5_ATTESTATION_OFFSET
    out_layout->modal_frequency_domain_result_v20_size =
        sizeof(FullmagFemFrequencyDomainResultV20);
    out_layout->modal_frequency_domain_result_v20_align =
        alignof(FullmagFemFrequencyDomainResultV20);
    out_layout->modal_frequency_domain_result_v20_field_count =
        sizeof(result_offsets) / sizeof(result_offsets[0]);
    std::copy(
        result_offsets,
        result_offsets + sizeof(result_offsets) / sizeof(result_offsets[0]),
        out_layout->modal_frequency_domain_result_v20_field_offsets);
    out_layout->modal_gpu_attestation_v1_size = sizeof(FullmagFemModalGpuAttestationV1);
    out_layout->modal_gpu_attestation_v1_align = alignof(FullmagFemModalGpuAttestationV1);
    out_layout->modal_gpu_attestation_v1_field_count =
        sizeof(attestation_offsets) / sizeof(attestation_offsets[0]);
    std::copy(
        attestation_offsets,
        attestation_offsets + sizeof(attestation_offsets) / sizeof(attestation_offsets[0]),
        out_layout->modal_gpu_attestation_v1_field_offsets);
    out_layout->v4.v3.v2.abi_version =
        FULLMAG_FEM_FREQUENCY_DOMAIN_MODAL_ABI_LAYOUT_V5;
    out_layout->v4.v3.v2.modal_abi_schema = 5u;
    fullmag_fem_clear_global_error();
    return FULLMAG_FEM_OK;
}

int fullmag_fem_get_frequency_domain_modal_abi_layout_v6(
    fullmag_fem_frequency_domain_modal_abi_layout_v6 *out_layout
) {
    static_assert(
        FULLMAG_FEM_MODAL_IEC_PAIR_FIELD_COUNT <= 8u,
        "modal IEC pair manifest capacity must cover FullmagFemModalIecPair");
    static_assert(
        FULLMAG_FEM_MODAL_INTERACTIONS_EXTENSION_V1_FIELD_COUNT <= 64u,
        "modal interactions extension manifest capacity must cover V1");
    if (out_layout == nullptr ||
        out_layout->v5.v4.v3.v2.struct_size <
            sizeof(fullmag_fem_frequency_domain_modal_abi_layout_v6)) {
        fullmag_fem_set_global_error(
            "fullmag_fem_get_frequency_domain_modal_abi_layout_v6 requires its full v6 struct");
        return FULLMAG_FEM_ERR_INVALID;
    }
    *out_layout = {};
    out_layout->v5.v4.v3.v2.struct_size =
        sizeof(fullmag_fem_frequency_domain_modal_abi_layout_v5);
    if (fullmag_fem_get_frequency_domain_modal_abi_layout_v5(&out_layout->v5) !=
        FULLMAG_FEM_OK) {
        return FULLMAG_FEM_ERR_INVALID;
    }
#define FULLMAG_FEM_V6_IEC_PAIR_OFFSET(member) \
    offsetof(FullmagFemModalIecPair, member),
    constexpr std::uint64_t iec_pair_offsets[] = {
        FULLMAG_FEM_MODAL_IEC_PAIR_FIELD_LIST(FULLMAG_FEM_V6_IEC_PAIR_OFFSET)
    };
#undef FULLMAG_FEM_V6_IEC_PAIR_OFFSET
#define FULLMAG_FEM_V6_INTERACTIONS_OFFSET(member) \
    offsetof(FullmagFemModalInteractionsExtensionV1, member),
    constexpr std::uint64_t interactions_offsets[] = {
        FULLMAG_FEM_MODAL_INTERACTIONS_EXTENSION_V1_FIELD_LIST(
            FULLMAG_FEM_V6_INTERACTIONS_OFFSET)
    };
#undef FULLMAG_FEM_V6_INTERACTIONS_OFFSET
    out_layout->modal_shared_domain_payload_full_size =
        sizeof(FullmagFemModalSharedDomainPayload);
    out_layout->modal_shared_domain_payload_interactions_extension_offset =
        offsetof(FullmagFemModalSharedDomainPayload, interactions_extension);
    out_layout->modal_iec_pair_size = sizeof(FullmagFemModalIecPair);
    out_layout->modal_iec_pair_align = alignof(FullmagFemModalIecPair);
    out_layout->modal_iec_pair_field_count = FULLMAG_FEM_MODAL_IEC_PAIR_FIELD_COUNT;
    std::copy(
        iec_pair_offsets,
        iec_pair_offsets + FULLMAG_FEM_MODAL_IEC_PAIR_FIELD_COUNT,
        out_layout->modal_iec_pair_field_offsets);
    out_layout->modal_interactions_extension_v1_size =
        sizeof(FullmagFemModalInteractionsExtensionV1);
    out_layout->modal_interactions_extension_v1_align =
        alignof(FullmagFemModalInteractionsExtensionV1);
    out_layout->modal_interactions_extension_v1_field_count =
        FULLMAG_FEM_MODAL_INTERACTIONS_EXTENSION_V1_FIELD_COUNT;
    std::copy(
        interactions_offsets,
        interactions_offsets + FULLMAG_FEM_MODAL_INTERACTIONS_EXTENSION_V1_FIELD_COUNT,
        out_layout->modal_interactions_extension_v1_field_offsets);
    out_layout->v5.v4.v3.v2.abi_version =
        FULLMAG_FEM_FREQUENCY_DOMAIN_MODAL_ABI_LAYOUT_V6;
    out_layout->v5.v4.v3.v2.modal_abi_schema = 6u;
    fullmag_fem_clear_global_error();
    return FULLMAG_FEM_OK;
}

int fullmag_fem_get_mesh_abi_layout(fullmag_fem_mesh_abi_layout *out_layout)
{
    if (out_layout == nullptr) {
        fullmag_fem_set_global_error(
            "fullmag_fem_get_mesh_abi_layout received null out_layout");
        return FULLMAG_FEM_ERR_INVALID;
    }
    if (out_layout->abi_version != FULLMAG_FEM_MESH_ABI_LAYOUT_VERSION ||
        out_layout->struct_size != sizeof(*out_layout)) {
        fullmag_fem_set_global_error("FEM mesh ABI layout version or buffer size mismatch");
        return FULLMAG_FEM_ERR_INVALID;
    }
    *out_layout = fullmag_fem_mesh_abi_record_v1.layout;
    fullmag_fem_clear_global_error();
    return FULLMAG_FEM_OK;
}

int fullmag_fem_frequency_domain_validate_artifact_identity_v1(
    const FullmagFemFrequencyDomainArtifactIdentityV1 *identity)
{
    char error_message[128]{};
    if (!fullmag::fem::frequency_domain::validate_artifact_identity_v1(identity, error_message)) {
        fullmag_fem_set_global_error(error_message);
        return FULLMAG_FEM_ERR_INVALID;
    }
    fullmag_fem_clear_global_error();
    return FULLMAG_FEM_OK;
}

int fullmag_fem_frequency_domain_initial_sweep_progress(
    uint64_t total_frequency_points,
    fullmag_fem_frequency_domain_sweep_progress *out_progress
) {
    if (out_progress == nullptr) {
        fullmag_fem_set_global_error(
            "fullmag_fem_frequency_domain_initial_sweep_progress requires non-null out_progress");
        return FULLMAG_FEM_ERR_INVALID;
    }

    const auto native_progress =
        fullmag::fem::frequency_domain::initial_sweep_progress(total_frequency_points);
    copy_frequency_domain_progress(native_progress, out_progress);
    fullmag_fem_clear_global_error();
    return FULLMAG_FEM_OK;
}

int fullmag_fem_frequency_domain_interrupted_sweep_progress(
    uint64_t total_frequency_points,
    uint64_t completed_frequency_points,
    uint64_t written_frequency_point_artifacts,
    double current_frequency_hz,
    const char *latest_artifact_manifest_path,
    fullmag_fem_frequency_domain_sweep_progress *out_progress
) {
    if (out_progress == nullptr) {
        fullmag_fem_set_global_error(
            "fullmag_fem_frequency_domain_interrupted_sweep_progress requires non-null out_progress");
        return FULLMAG_FEM_ERR_INVALID;
    }

    const auto native_progress =
        fullmag::fem::frequency_domain::interrupted_sweep_progress(
            total_frequency_points,
            completed_frequency_points,
            written_frequency_point_artifacts,
            current_frequency_hz,
            latest_artifact_manifest_path);
    copy_frequency_domain_progress(native_progress, out_progress);
    fullmag_fem_clear_global_error();
    return FULLMAG_FEM_OK;
}

int fullmag_fem_frequency_domain_cancelling_sweep_progress(
    uint64_t total_frequency_points,
    uint64_t completed_frequency_points,
    uint64_t written_frequency_point_artifacts,
    double current_frequency_hz,
    const char *latest_artifact_manifest_path,
    fullmag_fem_frequency_domain_sweep_progress *out_progress
) {
    if (out_progress == nullptr) {
        fullmag_fem_set_global_error(
            "fullmag_fem_frequency_domain_cancelling_sweep_progress requires non-null out_progress");
        return FULLMAG_FEM_ERR_INVALID;
    }

    const auto native_progress =
        fullmag::fem::frequency_domain::cancelling_sweep_progress(
            total_frequency_points,
            completed_frequency_points,
            written_frequency_point_artifacts,
            current_frequency_hz,
            latest_artifact_manifest_path);
    copy_frequency_domain_progress(native_progress, out_progress);
    fullmag_fem_clear_global_error();
    return FULLMAG_FEM_OK;
}

int fullmag_fem_frequency_domain_completed_sweep_progress(
    uint64_t total_frequency_points,
    uint64_t completed_frequency_points,
    uint64_t written_frequency_point_artifacts,
    double current_frequency_hz,
    const char *latest_artifact_manifest_path,
    fullmag_fem_frequency_domain_sweep_progress *out_progress
) {
    if (out_progress == nullptr) {
        fullmag_fem_set_global_error(
            "fullmag_fem_frequency_domain_completed_sweep_progress requires non-null out_progress");
        return FULLMAG_FEM_ERR_INVALID;
    }

    const auto native_progress =
        fullmag::fem::frequency_domain::completed_sweep_progress(
            total_frequency_points,
            completed_frequency_points,
            written_frequency_point_artifacts,
            current_frequency_hz,
            latest_artifact_manifest_path);
    copy_frequency_domain_progress(native_progress, out_progress);
    fullmag_fem_clear_global_error();
    return FULLMAG_FEM_OK;
}

struct DrivenResponseP1CpuRows {
    const double *exchange_row_scale;
    const double *internal_longitudinal_a_per_m;
    std::uint64_t count;
    const fullmag::fem::frequency_domain::AppliedFieldProjection *projection = nullptr;
    const double *volumes_m3 = nullptr;
    const double *moments_am2 = nullptr;
    const uint32_t *edge_vertices = nullptr;
    uint64_t edge_vertices_len = 0;
    fullmag_fem_backend *poisson_backend = nullptr;
    const uint64_t *compact_to_full = nullptr;
    // The v5 wrapper alone may omit the budget for a coupled correction.
    std::uint64_t preconditioner_workspace_bytes = 0;
};

static std::uint32_t driven_preconditioner_code(
    const fullmag_fem_frequency_domain_driven_response_request &request)
{
    return (request.reserved_contract_flags & FULLMAG_FEM_FREQUENCY_RESPONSE_PRECONDITIONER_MASK) >>
        FULLMAG_FEM_FREQUENCY_RESPONSE_PRECONDITIONER_SHIFT;
}

static int fullmag_fem_frequency_domain_solve_driven_response_from_c_abi(
    const fullmag_fem_frequency_domain_driven_response_request *request,
    fullmag_fem_frequency_domain_apply_with_potential_callback mfem_apply_demag_tangent_with_potential,
    fullmag_fem_frequency_domain_solve_result *out_result,
    const FullmagFemFrequencyDomainArtifactIdentityV1 *artifact_identity = nullptr,
    const fullmag_fem_frequency_domain_gpu_direct_options *direct_options = nullptr,
    const fullmag_fem_frequency_domain_linearization_physics_v1 *linearization_physics = nullptr,
    const DrivenResponseP1CpuRows *p1_rows = nullptr,
    double applied_field_norm_sq_a2_m = 0.0
) {
    if (request == nullptr || out_result == nullptr) {
        if (out_result != nullptr) {
            *out_result = {};
        }
        fullmag_fem_set_global_error(
            "fullmag_fem_frequency_domain_solve_driven_response requires non-null request and out_result");
        return FULLMAG_FEM_ERR_INVALID;
    }
    *out_result = {};

    try {
    namespace fd = fullmag::fem::frequency_domain;
    const bool has_extended_abi_options =
        artifact_identity != nullptr ||
        direct_options != nullptr ||
        linearization_physics != nullptr;
    if (has_extended_abi_options &&
        (request->abi_version == 0 ||
         request->struct_size != sizeof(fullmag_fem_frequency_domain_driven_response_request))) {
        fullmag_fem_set_global_error(
            "fullmag_fem_frequency_domain_solve_driven_response extended ABI entry points require explicit request abi_version and full struct_size");
        return FULLMAG_FEM_ERR_INVALID;
    }
    const bool strict_request_contract =
        has_extended_abi_options || request->abi_version != 0 || request->struct_size != 0;
    if (request->abi_version != 0 &&
        request->abi_version != 9u &&
        request->abi_version != FULLMAG_FEM_FREQUENCY_DOMAIN_V16_ABI_VERSION &&
        request->abi_version != FULLMAG_FEM_FREQUENCY_DOMAIN_V17_ABI_VERSION &&
        request->abi_version != FULLMAG_FEM_FREQUENCY_DOMAIN_V18_ABI_VERSION &&
        request->abi_version != FULLMAG_FEM_FREQUENCY_DOMAIN_ABI_VERSION) {
        if (!fill_frequency_domain_validation_result(
                out_result,
                request->frequency_count,
                "unsupported frequency-domain driven-response request ABI version")) {
            fullmag_fem_set_global_error(
                "failed to allocate invalid frequency-domain request ABI result");
            return FULLMAG_FEM_ERR_INTERNAL;
        }
        fullmag_fem_clear_global_error();
        return FULLMAG_FEM_OK;
    }
    if (request->struct_size != 0 &&
        request->struct_size != sizeof(fullmag_fem_frequency_domain_driven_response_request)) {
        if (!fill_frequency_domain_validation_result(
                out_result,
                request->frequency_count,
                "unsupported frequency-domain driven-response request struct_size")) {
            fullmag_fem_set_global_error(
                "failed to allocate invalid frequency-domain request size result");
            return FULLMAG_FEM_ERR_INTERNAL;
        }
        fullmag_fem_clear_global_error();
        return FULLMAG_FEM_OK;
    }
    if (strict_request_contract &&
        request->mfem_operator_enabled != 0 &&
        request->mfem_equilibrium_m != nullptr &&
        request->node_count > std::numeric_limits<std::uint64_t>::max() / 3) {
        if (!fill_frequency_domain_validation_result(
                out_result,
                request->frequency_count,
                "node_count is too large for MFEM equilibrium length validation")) {
            fullmag_fem_set_global_error(
                "failed to allocate invalid MFEM equilibrium overflow result");
            return FULLMAG_FEM_ERR_INTERNAL;
        }
        fullmag_fem_clear_global_error();
        return FULLMAG_FEM_OK;
    }
    if (strict_request_contract &&
        request->mfem_operator_enabled != 0 &&
        request->mfem_equilibrium_m != nullptr &&
        request->mfem_equilibrium_m_value_count < request->node_count * 3) {
        if (!fill_frequency_domain_validation_result(
                out_result,
                request->frequency_count,
                "mfem_equilibrium_m_value_count is smaller than 3 * node_count")) {
            fullmag_fem_set_global_error(
                "failed to allocate invalid MFEM equilibrium length result");
            return FULLMAG_FEM_ERR_INTERNAL;
        }
        fullmag_fem_clear_global_error();
        return FULLMAG_FEM_OK;
    }
    const bool with_transfer = p1_rows && p1_rows->edge_vertices;
    const auto preconditioner = driven_preconditioner_code(*request);
    const bool ras = preconditioner == FULLMAG_FEM_FREQUENCY_RESPONSE_PRECONDITIONER_BERNSTEIN_POISSON_RAS;
    const bool fp32 = preconditioner == FULLMAG_FEM_FREQUENCY_RESPONSE_PRECONDITIONER_BERNSTEIN_POISSON_FP32;
    const bool coupled = ras || fp32 ||
        preconditioner == FULLMAG_FEM_FREQUENCY_RESPONSE_PRECONDITIONER_BERNSTEIN_POISSON;
    if (with_transfer != (coupled ||
            preconditioner == FULLMAG_FEM_FREQUENCY_RESPONSE_PRECONDITIONER_BERNSTEIN_TWO_LEVEL) ||
        coupled != (p1_rows && p1_rows->poisson_backend && p1_rows->compact_to_full)) {
        fullmag_fem_set_global_error(
            "bernstein_two_level requires open_cpu_v4, Poisson requires open_cpu_v5/v6 and FP32 requires v6, fallback=none");
        return FULLMAG_FEM_ERR_INVALID;
    }
    fd::DrivenFrequencyResponseSolveRequest native_request{};
    native_request.artifact_identity = artifact_identity;
    fd::DrivenFrequencyResponseLinearizationPhysics native_linearization_physics{};
    std::vector<double> open_inverse_mass, open_volumes, open_longitudinal;
    if (p1_rows != nullptr) {
        if (linearization_physics != nullptr || request->requested_execution_lane != FULLMAG_FEM_FREQUENCY_DOMAIN_EXECUTION_PRODUCTION_CPU ||
            !request->mfem_operator_enabled || request->tiny_validation_enabled ||
            request->mfem_static_periodic_node_pair_count != 0 ||
            request->has_floquet_k_vector || request->mfem_floquet_periodic_pair_count != 0 ||
            request->requires_periodic_airbox_dynamic_demag ||
            request->requires_floquet_airbox_dynamic_demag ||
            request->magnetic_periodic_constraint_set_count != 0 ||
            request->magnetostatic_periodic_constraint_set_count != 0 ||
            request->periodic_airbox_magnetostatic_periodic_node_pair_count != 0 ||
            request->periodic_airbox_delta_phi_dof_count != 0 ||
            request->periodic_airbox_coupled_block_enabled ||
            request->mfem_dmi_element_count != 0 || request->mfem_dmi_elements != nullptr) {
            fullmag_fem_set_global_error(
                "P1 rows require nonperiodic production CPU MFEM response without DMI");
            return FULLMAG_FEM_ERR_INVALID;
        }
        if (p1_rows->exchange_row_scale == nullptr ||
            p1_rows->internal_longitudinal_a_per_m == nullptr ||
            p1_rows->count == 0 || p1_rows->count != request->node_count ||
            p1_rows->count > std::numeric_limits<std::size_t>::max() / sizeof(double) ||
            (request->mfem_exchange_edge_count != 0 && request->mfem_exchange_edges == nullptr)) {
            fullmag_fem_set_global_error(
                "P1 CPU response requires two nonempty node-sized rows and all declared exchange edges");
            return FULLMAG_FEM_ERR_INVALID;
        }
        if (p1_rows->projection != nullptr &&
            request->mfem_observable_ms_field_len !=
                (request->mfem_observable_ms_field ? p1_rows->count : 0u)) {
            fullmag_fem_set_global_error("Open CPU RF requires one Ms value per magnetic coefficient");
            return FULLMAG_FEM_ERR_INVALID;
        }
        const bool explicit_measures = p1_rows->moments_am2 != nullptr;
        if (explicit_measures != (p1_rows->volumes_m3 != nullptr) ||
            (explicit_measures && (!p1_rows->projection ||
                                  (!with_transfer && !request->mfem_observable_ms_field)))) {
            fullmag_fem_set_global_error("DG0 RF requires both measures and the complete observable Ms field");
            return FULLMAG_FEM_ERR_INVALID;
        }
        for (std::uint64_t i = 0; i < p1_rows->count; ++i) {
            if (p1_rows->projection != nullptr) {
                const double ms = request->mfem_observable_ms_field
                    ? request->mfem_observable_ms_field[i] : request->mfem_observable_uniform_ms;
                if (!std::isfinite(ms) || ms <= 0.0) {
                    fullmag_fem_set_global_error("Open CPU RF requires positive finite magnetic Ms");
                    return FULLMAG_FEM_ERR_INVALID;
                }
                if (explicit_measures) {
                    const double v = p1_rows->volumes_m3[i];
                    const double w = p1_rows->moments_am2[i];
                    constexpr double tolerance = 64.0 * std::numeric_limits<double>::epsilon();
                    constexpr double mu0 = 1.2566370614359172954e-6;
                    if (!(v > 0.) || !(w > 0.) || !std::isfinite(v) || !std::isfinite(w) ||
                        !(std::abs(ms * v / w - 1.) <= tolerance) ||
                        !(std::abs(0.5 * p1_rows->exchange_row_scale[i] * (mu0 * w) - 1.) <= tolerance)) {
                        fullmag_fem_set_global_error(coupled
                            ? "Open CPU RF v5 volume, moment, observable Ms or exchange scale mismatch"
                            : with_transfer ? "Open CPU RF v4 volume, moment, observable Ms or exchange scale mismatch"
                            : "DG0 RF volume, moment, observable Ms or exchange scale mismatch");
                        return FULLMAG_FEM_ERR_INVALID;
                    }
                }
            }
            if (!std::isfinite(p1_rows->exchange_row_scale[i]) ||
                p1_rows->exchange_row_scale[i] <= 0.0 ||
                !std::isfinite(p1_rows->internal_longitudinal_a_per_m[i])) {
                fullmag_fem_set_global_error(
                    "P1 CPU response requires positive finite exchange scales and finite longitudinal fields");
                return FULLMAG_FEM_ERR_INVALID;
            }
        }
        // The open FE assemblers return K_ij and 2/(mu0 Ms V). ABI v15
        // applies -s_ij/(mu0 Ms V), so use s_ij = -2 K_ij exactly once.
        open_inverse_mass.resize(p1_rows->count);
        // Only v2 lacks explicit volumes. Never reconstruct a DG0 volume
        // from the uniform material template.
        if (p1_rows->projection != nullptr && !explicit_measures) open_volumes.resize(p1_rows->count);
        for (std::uint64_t i = 0; i < p1_rows->count; ++i) {
            open_inverse_mass[i] = 0.5 * p1_rows->exchange_row_scale[i];
            if (!open_volumes.empty()) {
                const double ms = request->mfem_observable_ms_field != nullptr
                    ? request->mfem_observable_ms_field[i] : request->mfem_observable_uniform_ms;
                open_volumes[i] = 1.0 / (1.2566370614359172954e-6 * ms * open_inverse_mass[i]);
            }
        }
        native_linearization_physics.exchange_inv_mu0_ms_volume = open_inverse_mass.data();
        native_linearization_physics.exchange_inv_mu0_ms_volume_len = p1_rows->count;
        // These rows include m0 dot H_ani0 = Hk (u dot m0)^2. The anisotropy
        // block built from the same request subtracts it too, so remove it here.
        open_longitudinal.assign(p1_rows->internal_longitudinal_a_per_m,
                                 p1_rows->internal_longitudinal_a_per_m + p1_rows->count);
        const double *axis = request->mfem_uniaxial_anisotropy_axis;
        const double anisotropy_field = request->mfem_uniaxial_anisotropy_field_a_per_m;
        if (axis != nullptr && anisotropy_field != 0.0 &&
            request->mfem_equilibrium_m != nullptr &&
            request->mfem_uniaxial_anisotropy_axis_value_count >= 3) {
            const double axis_sq = axis[0] * axis[0] + axis[1] * axis[1] + axis[2] * axis[2];
            for (std::uint64_t i = 0; i < p1_rows->count; ++i) {
                const double *m = request->mfem_equilibrium_m + 3 * i;
                const double m_sq = m[0] * m[0] + m[1] * m[1] + m[2] * m[2];
                const double u_m = axis[0] * m[0] + axis[1] * m[1] + axis[2] * m[2];
                // Zero vectors are rejected when the operator is built.
                if (axis_sq > 0.0 && m_sq > 0.0) {
                    open_longitudinal[i] -= anisotropy_field * u_m * u_m / (axis_sq * m_sq);
                }
            }
        }
        native_linearization_physics.static_h_eff_parallel_a_per_m = open_longitudinal.data();
        native_linearization_physics.static_h_eff_parallel_a_per_m_len = p1_rows->count;
        if (explicit_measures || !open_volumes.empty()) {
            native_linearization_physics.observable_node_volumes_m3 =
                explicit_measures ? p1_rows->volumes_m3 : open_volumes.data();
            native_linearization_physics.observable_node_volumes_m3_len = p1_rows->count;
        }
        native_request.linearization_physics = &native_linearization_physics;
    }
    fd::DrivenFrequencyResponseDemagSparseBlocks native_demag_sparse_blocks{};
    if (linearization_physics != nullptr) {
        if (linearization_physics->abi_version !=
                FULLMAG_FEM_FREQUENCY_DOMAIN_LINEARIZATION_PHYSICS_V1_ABI_VERSION ||
            linearization_physics->struct_size !=
                sizeof(fullmag_fem_frequency_domain_linearization_physics_v1) ||
            linearization_physics->flags != 0u ||
            linearization_physics->reserved != 0u) {
            fullmag_fem_set_global_error(
                "fullmag_fem_frequency_domain_solve_driven_response_v15 received invalid linearization_physics");
            return FULLMAG_FEM_ERR_INVALID;
        }
        native_linearization_physics.exchange_inv_mu0_ms_volume =
            linearization_physics->exchange_inv_mu0_ms_volume;
        native_linearization_physics.exchange_inv_mu0_ms_volume_len =
            linearization_physics->exchange_inv_mu0_ms_volume_len;
        native_linearization_physics.static_h_eff_parallel_a_per_m =
            linearization_physics->static_h_eff_parallel_a_per_m;
        native_linearization_physics.static_h_eff_parallel_a_per_m_len =
            linearization_physics->static_h_eff_parallel_a_per_m_len;
        native_linearization_physics.h_drive_tangent_real =
            linearization_physics->h_drive_tangent_real;
        native_linearization_physics.h_drive_tangent_real_len =
            linearization_physics->h_drive_tangent_real_len;
        native_linearization_physics.h_drive_tangent_imag =
            linearization_physics->h_drive_tangent_imag;
        native_linearization_physics.h_drive_tangent_imag_len =
            linearization_physics->h_drive_tangent_imag_len;
        native_linearization_physics.observable_node_volumes_m3 =
            linearization_physics->observable_node_volumes_m3;
        native_linearization_physics.observable_node_volumes_m3_len =
            linearization_physics->observable_node_volumes_m3_len;
        if (linearization_physics->excitation_kind != nullptr) {
            constexpr std::size_t kMaxExcitationKindBytes = 128u;
            const void *nul = std::memchr(
                linearization_physics->excitation_kind,
                '\0',
                kMaxExcitationKindBytes);
            if (nul == nullptr) {
                fullmag_fem_set_global_error(
                    "fullmag_fem_frequency_domain_solve_driven_response_v15 received unterminated or overlong excitation_kind");
                return FULLMAG_FEM_ERR_INVALID;
            }
        }
        native_linearization_physics.excitation_kind =
            linearization_physics->excitation_kind;
        native_linearization_physics.applied_field_norm_sq_a2_m = applied_field_norm_sq_a2_m;
        native_request.linearization_physics = &native_linearization_physics;
    }
    if (direct_options != nullptr) {
        if (direct_options->abi_version != FULLMAG_FEM_FREQUENCY_DOMAIN_GPU_DIRECT_OPTIONS_ABI_VERSION ||
            direct_options->struct_size != sizeof(fullmag_fem_frequency_domain_gpu_direct_options) ||
            direct_options->gpu_direct_policy > FULLMAG_FEM_FREQUENCY_DOMAIN_GPU_DIRECT_POLICY_REQUIRED) {
            fullmag_fem_set_global_error(
                "fullmag_fem_frequency_domain_solve_driven_response_v14 received invalid direct_options");
            return FULLMAG_FEM_ERR_INVALID;
        }
        if (p1_rows != nullptr &&
            (direct_options->gpu_direct_policy == FULLMAG_FEM_FREQUENCY_DOMAIN_GPU_DIRECT_POLICY_REQUIRED ||
             direct_options->demag_sparse_blocks != nullptr)) {
            fullmag_fem_set_global_error("P1 CPU response cannot use GPU direct solve or sparse blocks");
            return FULLMAG_FEM_ERR_INVALID;
        }
        native_request.gpu_direct_policy =
            static_cast<fd::DrivenFrequencyResponseGpuDirectPolicy>(
                direct_options->gpu_direct_policy);
        if (direct_options->demag_sparse_blocks != nullptr) {
            const auto &src = *direct_options->demag_sparse_blocks;
            if (src.abi_version != FULLMAG_FEM_DEMAG_POISSON_SPARSE_BLOCKS_ABI_VERSION ||
                src.struct_size != sizeof(fullmag_fem_demag_poisson_sparse_blocks)) {
                fullmag_fem_set_global_error(
                    "fullmag_fem_frequency_domain_solve_driven_response_v14 received invalid demag_sparse_blocks");
                return FULLMAG_FEM_ERR_INVALID;
            }
            const auto copy_csr = [](const fullmag_fem_sparse_csr_f64_view &v) {
                return fd::DrivenFrequencyResponseSparseCsrView{
                    v.num_rows,
                    v.num_cols,
                    v.nnz,
                    v.row_ptr,
                    v.col_indices,
                    v.values,
                };
            };
            native_demag_sparse_blocks.is_periodic_reduced = src.is_periodic_reduced;
            native_demag_sparse_blocks.reserved = src.reserved;
            native_demag_sparse_blocks.full_node_count = src.full_node_count;
            native_demag_sparse_blocks.phi_dof_count = src.phi_dof_count;
            native_demag_sparse_blocks.magnetic_node_count = src.magnetic_node_count;
            native_demag_sparse_blocks.ess_tdof_count = src.ess_tdof_count;
            native_demag_sparse_blocks.poisson_matrix = copy_csr(src.poisson_matrix);
            native_demag_sparse_blocks.rhs_x = copy_csr(src.rhs_x);
            native_demag_sparse_blocks.rhs_y = copy_csr(src.rhs_y);
            native_demag_sparse_blocks.rhs_z = copy_csr(src.rhs_z);
            native_demag_sparse_blocks.recovery_x = copy_csr(src.recovery_x);
            native_demag_sparse_blocks.recovery_y = copy_csr(src.recovery_y);
            native_demag_sparse_blocks.recovery_z = copy_csr(src.recovery_z);
            native_demag_sparse_blocks.magnetic_node_indices = src.magnetic_node_indices;
            native_demag_sparse_blocks.ess_tdofs = src.ess_tdofs;
            native_demag_sparse_blocks.periodic_reduced_node = src.periodic_reduced_node;
            native_request.demag_sparse_blocks = &native_demag_sparse_blocks;
        }
    }
    std::vector<fd::TangentFrameNode> frequency_domain_tangent_nodes;
    std::vector<fd::TangentOperatorEdgeBlock> frequency_domain_exchange_edges;
    std::vector<fd::MfemDmiElementTangentData> frequency_domain_dmi_elements;
    std::vector<std::uint64_t> frequency_domain_static_periodic_node_pairs;
    std::vector<std::uint64_t> frequency_domain_periodic_airbox_magnetostatic_periodic_node_pairs;
    std::vector<fd::FrequencyDomainFloquetPeriodicPair> frequency_domain_floquet_periodic_pairs;
    const DrivenResponseCAbiDemagTangentContext demag_tangent_context{
        request,
        mfem_apply_demag_tangent_with_potential,
    };
    native_request.abi_version = request->abi_version == 0
        ? 0
        : fd::kDrivenFrequencyResponseSolveRequestAbiVersion;
    native_request.reserved_contract_flags = request->reserved_contract_flags;
    native_request.struct_size = request->struct_size == 0
        ? 0
        : sizeof(fd::DrivenFrequencyResponseSolveRequest);
    if (artifact_identity != nullptr || direct_options != nullptr || linearization_physics != nullptr || p1_rows != nullptr) {
        native_request.abi_version = fd::kDrivenFrequencyResponseSolveRequestAbiVersion;
        native_request.struct_size = sizeof(fd::DrivenFrequencyResponseSolveRequest);
    }
    native_request.solver_options.relative_tolerance =
        request->solver_relative_tolerance;
    native_request.solver_options.absolute_tolerance =
        request->solver_absolute_tolerance;
    native_request.solver_options.max_iterations =
        request->solver_max_iterations;
    native_request.solver_options.restart_iterations =
        request->solver_restart_iterations;
    native_request.solver_options.progress_interval_iterations =
        request->solver_progress_interval_iterations;
    native_request.solve_request.operator_request.node_count = request->node_count;
    native_request.solve_request.operator_request.tangent_dof_count =
        request->tangent_dof_count;
    native_request.solve_request.operator_request.alpha = request->alpha;
    native_request.solve_request.operator_request.gamma0 = request->gamma0;
    if (!from_abi_frequency_domain_execution_lane(
            request->requested_execution_lane,
            &native_request.execution_lane)) {
        if (!fill_frequency_domain_validation_result(
                out_result,
                request->frequency_count,
                "invalid frequency-domain execution lane")) {
            fullmag_fem_set_global_error(
                "failed to allocate invalid frequency-domain execution-lane result");
            return FULLMAG_FEM_ERR_INTERNAL;
        }
        fullmag_fem_clear_global_error();
        return FULLMAG_FEM_OK;
    }
    native_request.solve_request.frequencies_hz = request->frequencies_hz;
    native_request.solve_request.frequency_count = request->frequency_count;
    native_request.solve_request.write_response_fields =
        request->write_response_fields != 0;
    native_request.output_directory = request->output_directory;
    native_request.write_partial_artifacts = request->write_partial_artifacts != 0;
    native_request.operator_diagnostics_json = request->operator_diagnostics_json;
    native_request.has_floquet_k_vector = request->has_floquet_k_vector != 0;
    native_request.floquet_k_vector_rad_per_m[0] =
        request->floquet_k_vector_rad_per_m[0];
    native_request.floquet_k_vector_rad_per_m[1] =
        request->floquet_k_vector_rad_per_m[1];
    native_request.floquet_k_vector_rad_per_m[2] =
        request->floquet_k_vector_rad_per_m[2];
    if (!from_abi_frequency_domain_phase_convention(
            request->phase_convention,
            &native_request.phase_convention)) {
        if (!fill_frequency_domain_validation_result(
                out_result,
                request->frequency_count,
                "invalid frequency-domain phase convention")) {
            fullmag_fem_set_global_error(
                "failed to allocate invalid frequency-domain phase-convention result");
            return FULLMAG_FEM_ERR_INTERNAL;
        }
        fullmag_fem_clear_global_error();
        return FULLMAG_FEM_OK;
    }
    native_request.solve_request.phase_convention = native_request.phase_convention;
    if (!from_abi_frequency_domain_drive_kind(
            request->drive_kind,
            &native_request.drive_kind)) {
        if (!fill_frequency_domain_validation_result(
                out_result,
                request->frequency_count,
                "invalid frequency-domain drive kind")) {
            fullmag_fem_set_global_error(
                "failed to allocate invalid frequency-domain drive-kind result");
            return FULLMAG_FEM_ERR_INTERNAL;
        }
        fullmag_fem_clear_global_error();
        return FULLMAG_FEM_OK;
    }
    native_request.require_nonzero_rhs = request->require_nonzero_rhs != 0;
    native_request.floquet_periodic_pair_count =
        request->mfem_floquet_periodic_pair_count;
    if (request->mfem_floquet_periodic_pair_count > 0 &&
        request->mfem_floquet_periodic_pairs != nullptr) {
        frequency_domain_floquet_periodic_pairs.reserve(
            static_cast<std::size_t>(request->mfem_floquet_periodic_pair_count));
        for (std::uint64_t pair_index = 0;
             pair_index < request->mfem_floquet_periodic_pair_count;
             ++pair_index) {
            const fullmag_fem_frequency_domain_floquet_periodic_pair &source =
                request->mfem_floquet_periodic_pairs[pair_index];
            fd::FrequencyDomainFloquetPeriodicPair target{};
            target.pair_id = source.pair_id;
            target.node_a = source.node_a;
            target.node_b = source.node_b;
            target.has_translation = source.has_translation != 0;
            target.translation_m[0] = source.translation_m[0];
            target.translation_m[1] = source.translation_m[1];
            target.translation_m[2] = source.translation_m[2];
            target.has_phase = source.has_phase != 0;
            target.phase_rad = source.phase_rad;
            frequency_domain_floquet_periodic_pairs.push_back(target);
        }
        native_request.floquet_periodic_pairs =
            frequency_domain_floquet_periodic_pairs.data();
    }
    native_request.requires_periodic_airbox_dynamic_demag =
        request->requires_periodic_airbox_dynamic_demag != 0;
    native_request.requires_floquet_airbox_dynamic_demag =
        request->requires_floquet_airbox_dynamic_demag != 0;
    native_request.magnetic_periodic_constraint_set_count =
        request->magnetic_periodic_constraint_set_count;
    native_request.magnetostatic_periodic_constraint_set_count =
        request->magnetostatic_periodic_constraint_set_count;
    native_request.periodic_airbox_delta_m_tangent_dof_count =
        request->periodic_airbox_delta_m_tangent_dof_count;
    native_request.periodic_airbox_delta_phi_dof_count =
        request->periodic_airbox_delta_phi_dof_count;
    native_request.periodic_airbox_magnetostatic_periodic_node_pair_count =
        request->periodic_airbox_magnetostatic_periodic_node_pair_count;
    if (request->periodic_airbox_magnetostatic_periodic_node_pair_count > 0 &&
        request->periodic_airbox_magnetostatic_periodic_node_pairs != nullptr) {
        if (request->periodic_airbox_magnetostatic_periodic_node_pair_count >
            std::numeric_limits<std::size_t>::max() / 2u) {
            fullmag_fem_set_global_error(
                "periodic_airbox_magnetostatic_periodic_node_pair_count overflows size_t");
            return FULLMAG_FEM_ERR_INVALID;
        }
        frequency_domain_periodic_airbox_magnetostatic_periodic_node_pairs.reserve(
            static_cast<std::size_t>(
                request->periodic_airbox_magnetostatic_periodic_node_pair_count * 2));
        for (std::uint64_t pair_index = 0;
             pair_index < request->periodic_airbox_magnetostatic_periodic_node_pair_count;
             ++pair_index) {
            const fullmag_fem_frequency_domain_periodic_node_pair &source =
                request->periodic_airbox_magnetostatic_periodic_node_pairs[pair_index];
            frequency_domain_periodic_airbox_magnetostatic_periodic_node_pairs.push_back(source.node_a);
            frequency_domain_periodic_airbox_magnetostatic_periodic_node_pairs.push_back(source.node_b);
        }
        native_request.periodic_airbox_magnetostatic_periodic_node_pairs =
            frequency_domain_periodic_airbox_magnetostatic_periodic_node_pairs.data();
    }
    native_request.periodic_airbox_coupled_block_problem.enabled =
        request->periodic_airbox_coupled_block_enabled != 0;
    native_request.periodic_airbox_coupled_block_problem.delta_m_tangent_dof_count =
        request->periodic_airbox_coupled_block_delta_m_tangent_dof_count;
    native_request.periodic_airbox_coupled_block_problem.delta_phi_dof_count =
        request->periodic_airbox_coupled_block_delta_phi_dof_count;
    native_request.periodic_airbox_coupled_block_problem.stiffness_matrix_row_major =
        request->periodic_airbox_coupled_block_stiffness_matrix_row_major;
    native_request.periodic_airbox_coupled_block_problem.stiffness_matrix_value_count =
        request->periodic_airbox_coupled_block_stiffness_matrix_value_count;
    native_request.periodic_airbox_coupled_block_problem.mass_matrix_row_major =
        request->periodic_airbox_coupled_block_mass_matrix_row_major;
    native_request.periodic_airbox_coupled_block_problem.mass_matrix_value_count =
        request->periodic_airbox_coupled_block_mass_matrix_value_count;
    if (request->periodic_airbox_coupled_block_apply_stiffness != nullptr ||
        request->periodic_airbox_coupled_block_apply_mass != nullptr) {
        native_request.periodic_airbox_coupled_block_problem.apply_stiffness =
            frequency_domain_periodic_airbox_apply_stiffness_from_c_abi;
        native_request.periodic_airbox_coupled_block_problem.apply_mass =
            frequency_domain_periodic_airbox_apply_mass_from_c_abi;
        native_request.periodic_airbox_coupled_block_problem.operator_user_data =
            const_cast<fullmag_fem_frequency_domain_driven_response_request *>(request);
    }
    if (request->periodic_airbox_coupled_block_apply_complex_stiffness != nullptr ||
        request->periodic_airbox_coupled_block_apply_complex_mass != nullptr) {
        native_request.periodic_airbox_coupled_block_problem.apply_complex_stiffness =
            frequency_domain_periodic_airbox_apply_complex_stiffness_from_c_abi;
        native_request.periodic_airbox_coupled_block_problem.apply_complex_mass =
            frequency_domain_periodic_airbox_apply_complex_mass_from_c_abi;
        native_request.periodic_airbox_coupled_block_problem.operator_user_data =
            const_cast<fullmag_fem_frequency_domain_driven_response_request *>(request);
    }
    native_request.periodic_airbox_coupled_block_problem.drive_real =
        request->periodic_airbox_coupled_block_drive_real;
    native_request.periodic_airbox_coupled_block_problem.drive_real_value_count =
        request->periodic_airbox_coupled_block_drive_real_value_count;
    native_request.periodic_airbox_coupled_block_problem.drive_imag =
        request->periodic_airbox_coupled_block_drive_imag;
    native_request.periodic_airbox_coupled_block_problem.drive_imag_value_count =
        request->periodic_airbox_coupled_block_drive_imag_value_count;
    if (request->mfem_apply_demag_tangent != nullptr) {
        native_request.mfem_validation_problem.apply_demag_tangent =
            frequency_domain_mfem_apply_demag_tangent_from_c_abi;
        native_request.mfem_validation_problem.demag_tangent_user_data =
            const_cast<DrivenResponseCAbiDemagTangentContext *>(&demag_tangent_context);
    }
    if (mfem_apply_demag_tangent_with_potential != nullptr) {
        native_request.mfem_validation_problem.apply_demag_tangent_with_potential =
            frequency_domain_mfem_apply_demag_tangent_with_potential_from_c_abi;
        native_request.mfem_validation_problem.demag_tangent_user_data =
            const_cast<DrivenResponseCAbiDemagTangentContext *>(&demag_tangent_context);
    }
    native_request.mfem_validation_problem.demag_tangent_matrix_row_major =
        request->mfem_demag_tangent_matrix_row_major;
    native_request.mfem_validation_problem.demag_tangent_matrix_value_count =
        request->mfem_demag_tangent_matrix_value_count;
    if (request->cancel_requested != nullptr) {
        native_request.cancel_requested = frequency_domain_cancel_requested_from_c_abi;
        native_request.cancel_user_data = const_cast<fullmag_fem_frequency_domain_driven_response_request *>(request);
    }
    if (request->progress_callback != nullptr) {
        native_request.progress_callback = frequency_domain_progress_from_c_abi;
        native_request.progress_user_data = const_cast<fullmag_fem_frequency_domain_driven_response_request *>(request);
    }
    native_request.tiny_validation_problem.enabled =
        request->tiny_validation_enabled != 0;
    native_request.tiny_validation_problem.tangent_dof_count =
        request->tiny_validation_tangent_dof_count;
    native_request.tiny_validation_problem.stiffness_matrix_row_major =
        request->tiny_validation_stiffness_matrix_row_major;
    native_request.tiny_validation_problem.stiffness_matrix_value_count =
        request->tiny_validation_stiffness_matrix_value_count;
    native_request.tiny_validation_problem.mass_matrix_row_major =
        request->tiny_validation_mass_matrix_row_major;
    native_request.tiny_validation_problem.mass_matrix_value_count =
        request->tiny_validation_mass_matrix_value_count;
    native_request.tiny_validation_problem.stiffness_diagonal =
        request->tiny_validation_stiffness_diagonal;
    native_request.tiny_validation_problem.stiffness_diagonal_value_count =
        request->tiny_validation_stiffness_diagonal_value_count;
    native_request.tiny_validation_problem.mass_diagonal =
        request->tiny_validation_mass_diagonal;
    native_request.tiny_validation_problem.mass_diagonal_value_count =
        request->tiny_validation_mass_diagonal_value_count;
    native_request.tiny_validation_problem.drive_real =
        request->tiny_validation_drive_real;
    native_request.tiny_validation_problem.drive_real_value_count =
        request->tiny_validation_drive_real_value_count;
    native_request.tiny_validation_problem.drive_imag =
        request->tiny_validation_drive_imag;
    native_request.tiny_validation_problem.drive_imag_value_count =
        request->tiny_validation_drive_imag_value_count;
    if (request->mfem_operator_enabled != 0) {
        native_request.solve_request.operator_request.include_zeeman =
            request->mfem_include_zeeman != 0;
        native_request.mfem_validation_problem.enabled = true;
        native_request.mfem_validation_problem.descriptor.node_count =
            request->node_count;
        native_request.mfem_validation_problem.descriptor.full_dof_count =
            request->node_count * 3;
        native_request.mfem_validation_problem.descriptor.tangent_dof_count =
            request->tangent_dof_count;
        native_request.mfem_validation_problem.descriptor.zeeman_enabled =
            request->mfem_include_zeeman != 0;
        native_request.mfem_validation_problem.descriptor.exchange_enabled =
            request->mfem_exchange_edge_count > 0 &&
            request->mfem_exchange_edges != nullptr;
        native_request.mfem_validation_problem.descriptor.dmi_enabled =
            request->mfem_dmi_element_count > 0 &&
            request->mfem_dmi_elements != nullptr;
        const bool has_mfem_demag_tangent =
            request->mfem_apply_demag_tangent != nullptr ||
            mfem_apply_demag_tangent_with_potential != nullptr ||
            request->mfem_demag_tangent_matrix_row_major != nullptr ||
            native_request.demag_sparse_blocks != nullptr;
        native_request.mfem_validation_problem.descriptor.demag_enabled =
            has_mfem_demag_tangent;
        native_request.mfem_validation_problem.descriptor.demag_kind =
            has_mfem_demag_tangent ?
                fd::FrequencyDomainDemagKind::static_k0 :
                fd::FrequencyDomainDemagKind::none;
        native_request.mfem_validation_problem.descriptor.uniaxial_anisotropy_enabled =
            request->mfem_uniaxial_anisotropy_axis != nullptr &&
            request->mfem_uniaxial_anisotropy_field_a_per_m != 0.0;
        native_request.mfem_validation_problem.descriptor.element_count =
            request->mfem_dmi_elements != nullptr ? request->mfem_dmi_element_count : 0;
        native_request.mfem_validation_problem.descriptor.element_node_count =
            (request->mfem_dmi_element_count > 0 &&
             request->mfem_dmi_elements != nullptr) ? 4 : 0;
        native_request.mfem_validation_problem.descriptor.mfem_mesh_available = true;
        native_request.mfem_validation_problem.layout.node_count =
            request->node_count;
        native_request.mfem_validation_problem.layout.full_dof_count =
            request->node_count * 3;
        native_request.mfem_validation_problem.layout.tangent_dof_count =
            request->tangent_dof_count;
        native_request.mfem_validation_problem.layout.tangent_components_per_node = 2;
        native_request.mfem_validation_problem.layout.tangent_stride = 2;
        native_request.mfem_validation_problem.h_ext_a_per_m =
            request->mfem_h_ext_a_per_m;
        native_request.mfem_validation_problem.h_ext_value_count =
            request->mfem_h_ext_value_count;
        native_request.mfem_validation_problem.uniaxial_anisotropy_axis =
            request->mfem_uniaxial_anisotropy_axis;
        native_request.mfem_validation_problem.uniaxial_anisotropy_axis_value_count =
            request->mfem_uniaxial_anisotropy_axis_value_count;
        native_request.mfem_validation_problem.uniaxial_anisotropy_field_a_per_m =
            request->mfem_uniaxial_anisotropy_field_a_per_m;
        native_request.mfem_validation_problem.alpha_per_node =
            request->mfem_alpha_per_node;
        native_request.mfem_validation_problem.alpha_value_count =
            request->mfem_alpha_value_count;
        native_request.mfem_validation_problem.drive_real =
            request->mfem_drive_real;
        native_request.mfem_validation_problem.drive_real_value_count =
            request->mfem_drive_real_value_count;
        native_request.mfem_validation_problem.drive_imag =
            request->mfem_drive_imag;
        native_request.mfem_validation_problem.drive_imag_value_count =
            request->mfem_drive_imag_value_count;
        native_request.mfem_validation_problem.static_periodic_node_pair_count =
            request->mfem_static_periodic_node_pair_count;
        if (request->mfem_static_periodic_node_pair_count > 0 &&
            request->mfem_static_periodic_node_pairs != nullptr) {
            if (request->mfem_static_periodic_node_pair_count >
                std::numeric_limits<std::size_t>::max() / 2u) {
                fullmag_fem_set_global_error(
                    "mfem_static_periodic_node_pair_count overflows size_t");
                return FULLMAG_FEM_ERR_INVALID;
            }
            frequency_domain_static_periodic_node_pairs.reserve(
                static_cast<std::size_t>(
                    request->mfem_static_periodic_node_pair_count * 2));
            for (std::uint64_t pair_index = 0;
                 pair_index < request->mfem_static_periodic_node_pair_count;
                 ++pair_index) {
                const fullmag_fem_frequency_domain_periodic_node_pair &source =
                    request->mfem_static_periodic_node_pairs[pair_index];
                frequency_domain_static_periodic_node_pairs.push_back(source.node_a);
                frequency_domain_static_periodic_node_pairs.push_back(source.node_b);
            }
            native_request.mfem_validation_problem.static_periodic_node_pairs =
                frequency_domain_static_periodic_node_pairs.data();
        }
        native_request.mfem_validation_problem.dmi_lumped_mass =
            request->mfem_dmi_lumped_mass;
        native_request.mfem_validation_problem.dmi_lumped_mass_value_count =
            request->mfem_dmi_lumped_mass_value_count;
        native_request.mfem_validation_problem.dmi_ms_field =
            request->mfem_dmi_ms_field;
        native_request.mfem_validation_problem.dmi_ms_field_value_count =
            request->mfem_dmi_ms_field_value_count;
        native_request.mfem_validation_problem.dmi_uniform_ms =
            request->mfem_dmi_uniform_ms;
        native_request.mfem_validation_problem.observable_ms_field =
            request->mfem_observable_ms_field;
        native_request.mfem_validation_problem.observable_ms_field_len =
            request->mfem_observable_ms_field_len;
        native_request.mfem_validation_problem.observable_uniform_ms =
            request->mfem_observable_uniform_ms;
        if (request->mfem_exchange_edge_count > 0 &&
            request->mfem_exchange_edges != nullptr) {
            frequency_domain_exchange_edges.reserve(
                static_cast<std::size_t>(request->mfem_exchange_edge_count));
            for (std::uint64_t edge_index = 0;
                 edge_index < request->mfem_exchange_edge_count;
                 ++edge_index) {
                const fullmag_fem_frequency_domain_exchange_edge &edge =
                    request->mfem_exchange_edges[edge_index];
                if (p1_rows != nullptr && !std::isfinite(-2.0 * edge.stiffness)) {
                    fullmag_fem_set_global_error("P1 CPU exchange entries must be finite");
                    return FULLMAG_FEM_ERR_INVALID;
                }
                frequency_domain_exchange_edges.push_back(fd::TangentOperatorEdgeBlock{
                    fd::FrequencyDomainOperatorTermKind::exchange,
                    edge.node_i,
                    edge.node_j,
                    p1_rows != nullptr ? -2.0 * edge.stiffness : edge.stiffness,
                });
            }
            native_request.mfem_validation_problem.exchange_edges =
                frequency_domain_exchange_edges.data();
            native_request.mfem_validation_problem.exchange_edge_count =
                request->mfem_exchange_edge_count;
        }
        if (request->mfem_dmi_element_count > 0 &&
            request->mfem_dmi_elements != nullptr) {
            frequency_domain_dmi_elements.reserve(
                static_cast<std::size_t>(request->mfem_dmi_element_count));
            for (std::uint64_t element_index = 0;
                 element_index < request->mfem_dmi_element_count;
                 ++element_index) {
                const fullmag_fem_frequency_domain_dmi_element &source =
                    request->mfem_dmi_elements[element_index];
                fd::MfemDmiElementTangentData target{};
                switch (source.kind) {
                case FULLMAG_FEM_FREQUENCY_DOMAIN_DMI_INTERFACIAL:
                    target.kind = fd::MfemDmiInteractionKind::interfacial;
                    break;
                case FULLMAG_FEM_FREQUENCY_DOMAIN_DMI_BULK:
                    target.kind = fd::MfemDmiInteractionKind::bulk;
                    break;
                default:
                    target.kind = static_cast<fd::MfemDmiInteractionKind>(-1);
                    break;
                }
                for (int local_node = 0; local_node < 4; ++local_node) {
                    target.node_indices[local_node] =
                        source.node_indices[local_node];
                    target.shape[local_node] = source.shape[local_node];
                    for (int axis = 0; axis < 3; ++axis) {
                        target.grad_shape[local_node][axis] =
                            source.grad_shape[local_node * 3 + axis];
                    }
                }
                target.weight = source.weight;
                target.d = source.d;
                for (int axis = 0; axis < 3; ++axis) {
                    target.normal[axis] = source.normal[axis];
                }
                frequency_domain_dmi_elements.push_back(target);
            }
            native_request.mfem_validation_problem.dmi_elements =
                frequency_domain_dmi_elements.data();
            native_request.mfem_validation_problem.dmi_element_count =
                request->mfem_dmi_element_count;
        }
        if (request->mfem_equilibrium_m != nullptr && request->node_count > 0) {
            frequency_domain_tangent_nodes.resize(
                static_cast<std::size_t>(request->node_count));
            fd::TangentFrameDiagnostics tangent_diagnostics{};
            const fd::FrequencyDomainStatus tangent_status = fd::build_tangent_frame(
                    request->mfem_equilibrium_m,
                    request->node_count,
                    frequency_domain_tangent_nodes.data(),
                    &tangent_diagnostics);
            if (tangent_status != fd::FrequencyDomainStatus::ok) {
                char error_message[192]{};
                std::snprintf(
                    error_message,
                    sizeof(error_message),
                    "invalid MFEM frequency-domain equilibrium magnetization: %s",
                    tangent_diagnostics.error_message);
                if (!fill_frequency_domain_validation_result(
                        out_result,
                        request->frequency_count,
                        error_message)) {
                    fullmag_fem_set_global_error(
                        "failed to allocate invalid MFEM equilibrium result");
                    return FULLMAG_FEM_ERR_INTERNAL;
                }
                fullmag_fem_clear_global_error();
                return FULLMAG_FEM_OK;
            }
            native_request.mfem_validation_problem.nodes =
                frequency_domain_tangent_nodes.data();
            native_request.mfem_validation_problem.node_count =
                request->node_count;
        }
    }

    fd::DrivenFrequencyResponseSolveResult native_result{};
    if (p1_rows != nullptr) {
        fd::BernsteinTangentTransfer transfer;
        fd::BernsteinPoissonBlocks blocks;
        const auto workspace_bytes = p1_rows->preconditioner_workspace_bytes;
        if (with_transfer) {
            std::uint64_t block_bytes = 0;
            if (workspace_bytes && !fd::BernsteinTangentTransfer::block_budget(
                    p1_rows->count, p1_rows->edge_vertices_len / 2, workspace_bytes, block_bytes)) {
                fullmag_fem_set_global_error("Bernstein RF transfer exceeds the workspace budget, fallback=none");
                return FULLMAG_FEM_ERR_INVALID;
            }
            std::vector<fd::BernsteinTangentTransfer::Endpoints> pairs;
            pairs.reserve(p1_rows->edge_vertices_len / 2);
            for (std::uint64_t j = 0; j < p1_rows->edge_vertices_len; j += 2) {
                pairs.push_back({p1_rows->edge_vertices[j], p1_rows->edge_vertices[j + 1]});
            }
            const auto v = p1_rows->volumes_m3;
            const auto w = p1_rows->moments_am2;
            char reason[128]{};
            if (transfer.prepare(pairs, frequency_domain_tangent_nodes,
                    std::vector<double>(v, v + p1_rows->count),
                    std::vector<double>(w, w + p1_rows->count), reason) !=
                fd::FrequencyDomainStatus::ok) {
                fullmag_fem_set_global_error(reason);
                return FULLMAG_FEM_ERR_INVALID;
            }
            if (coupled) {
#if FULLMAG_HAS_MFEM_STACK
                std::string error;
                if (!fullmag::fem::extract_demag_poisson_rf_blocks(
                        p1_rows->poisson_backend->context, p1_rows->compact_to_full, p1_rows->count,
                        frequency_domain_tangent_nodes, pairs, transfer.fine(), blocks, error,
                        workspace_bytes ? static_cast<std::size_t>(block_bytes)
                                        : fullmag::fem::default_rf_poisson_block_budget, ras)) {
                    fullmag_fem_set_global_error(error);
                    return FULLMAG_FEM_ERR_INVALID;
                }
#else
                fullmag_fem_set_global_error("bernstein_poisson requires CPU MFEM, fallback=none");
                return FULLMAG_FEM_ERR_UNAVAILABLE;
#endif
            }
        }
        const fd::AppliedFieldProjection uncalibrated{0.0, 0.0, false};
        fd::solve_driven_frequency_response_with_transfer(
            native_request, &native_result,
            p1_rows->projection != nullptr ? p1_rows->projection : &uncalibrated,
            with_transfer ? &transfer : nullptr, coupled ? &blocks : nullptr,
            coupled ? (workspace_bytes ? workspace_bytes : (std::uint64_t{5} << 30)) : 0);
    } else {
        fd::solve_driven_frequency_response(native_request, &native_result);
    }
    copy_frequency_domain_solve_result(native_result, out_result);
    fd::release_driven_frequency_response_result(&native_result);
    fullmag_fem_clear_global_error();
    return FULLMAG_FEM_OK;
    } catch (const std::bad_alloc &) {
        fullmag_fem_frequency_domain_solve_result_release(out_result);
        fullmag_fem_set_global_error(
            "out of memory in fullmag_fem_frequency_domain_solve_driven_response");
        return FULLMAG_FEM_ERR_INTERNAL;
    } catch (const std::exception &ex) {
        fullmag_fem_frequency_domain_solve_result_release(out_result);
        fullmag_fem_set_global_error(ex.what());
        return FULLMAG_FEM_ERR_INTERNAL;
    } catch (...) {
        fullmag_fem_frequency_domain_solve_result_release(out_result);
        fullmag_fem_set_global_error(
            "unhandled C++ exception in fullmag_fem_frequency_domain_solve_driven_response");
        return FULLMAG_FEM_ERR_INTERNAL;
    }
}

int fullmag_fem_frequency_domain_solve_driven_response_with_identity_v1(
    const fullmag_fem_frequency_domain_driven_response_request *request,
    const FullmagFemFrequencyDomainArtifactIdentityV1 *identity,
    fullmag_fem_frequency_domain_apply_with_potential_callback mfem_apply_demag_tangent_with_potential,
    fullmag_fem_frequency_domain_solve_result *out_result)
{
    if (out_result != nullptr) {
        *out_result = {};
    }
    if (fullmag_fem_frequency_domain_validate_artifact_identity_v1(identity) != FULLMAG_FEM_OK) {
        return FULLMAG_FEM_ERR_INVALID;
    }
    return fullmag_fem_frequency_domain_solve_driven_response_from_c_abi(
        request, mfem_apply_demag_tangent_with_potential, out_result, identity);
}

int fullmag_fem_frequency_domain_solve_driven_response_v14(
    const fullmag_fem_frequency_domain_driven_response_request *request,
    const FullmagFemFrequencyDomainArtifactIdentityV1 *identity,
    fullmag_fem_frequency_domain_apply_with_potential_callback mfem_apply_demag_tangent_with_potential,
    const fullmag_fem_frequency_domain_gpu_direct_options *direct_options,
    fullmag_fem_frequency_domain_solve_result *out_result)
{
    if (out_result != nullptr) {
        *out_result = {};
    }
    if (identity != nullptr &&
        fullmag_fem_frequency_domain_validate_artifact_identity_v1(identity) != FULLMAG_FEM_OK) {
        return FULLMAG_FEM_ERR_INVALID;
    }
    return fullmag_fem_frequency_domain_solve_driven_response_from_c_abi(
        request,
        mfem_apply_demag_tangent_with_potential,
        out_result,
        identity,
        direct_options);
}

int fullmag_fem_frequency_domain_solve_driven_response_v15(
    const fullmag_fem_frequency_domain_driven_response_request *request,
    const FullmagFemFrequencyDomainArtifactIdentityV1 *identity,
    fullmag_fem_frequency_domain_apply_with_potential_callback mfem_apply_demag_tangent_with_potential,
    const fullmag_fem_frequency_domain_gpu_direct_options *direct_options,
    const fullmag_fem_frequency_domain_linearization_physics_v1 *linearization_physics,
    fullmag_fem_frequency_domain_solve_result *out_result)
{
    if (out_result != nullptr) {
        *out_result = {};
    }
    if (identity != nullptr &&
        fullmag_fem_frequency_domain_validate_artifact_identity_v1(identity) != FULLMAG_FEM_OK) {
        return FULLMAG_FEM_ERR_INVALID;
    }
    return fullmag_fem_frequency_domain_solve_driven_response_from_c_abi(
        request,
        mfem_apply_demag_tangent_with_potential,
        out_result,
        identity,
        direct_options,
        linearization_physics);
}

int fullmag_fem_frequency_domain_solve_driven_response_v16(
    const fullmag_fem_frequency_domain_driven_response_request *request,
    const FullmagFemFrequencyDomainArtifactIdentityV1 *identity,
    fullmag_fem_frequency_domain_apply_with_potential_callback mfem_apply_demag_tangent_with_potential,
    const fullmag_fem_frequency_domain_gpu_direct_options *direct_options,
    const fullmag_fem_frequency_domain_linearization_physics_v1 *linearization_physics,
    double applied_field_norm_sq_a2_m,
    fullmag_fem_frequency_domain_solve_result *out_result)
{
    if (out_result != nullptr) {
        *out_result = {};
    }
    if (identity != nullptr &&
        fullmag_fem_frequency_domain_validate_artifact_identity_v1(identity) != FULLMAG_FEM_OK) {
        return FULLMAG_FEM_ERR_INVALID;
    }
    // The published basis fixes the phase convention, as for the open CPU rows.
    if (request == nullptr || linearization_physics == nullptr ||
        linearization_physics->abi_version !=
            FULLMAG_FEM_FREQUENCY_DOMAIN_LINEARIZATION_PHYSICS_V1_ABI_VERSION ||
        linearization_physics->struct_size !=
            sizeof(fullmag_fem_frequency_domain_linearization_physics_v1) ||
        request->phase_convention != FULLMAG_FEM_FREQUENCY_DOMAIN_PHASE_EXP_I_OMEGA_T ||
        linearization_physics->h_drive_tangent_real == nullptr ||
        linearization_physics->h_drive_tangent_real_len != request->tangent_dof_count ||
        linearization_physics->observable_node_volumes_m3 == nullptr ||
        linearization_physics->observable_node_volumes_m3_len != request->node_count ||
        !std::isfinite(applied_field_norm_sq_a2_m) || applied_field_norm_sq_a2_m <= 0.0) {
        fullmag_fem_set_global_error(
            "fullmag_fem_frequency_domain_solve_driven_response_v16 requires exp(+i omega t), the tangent drive field, "
            "one magnetic volume per node and a positive integrated field norm");
        return FULLMAG_FEM_ERR_INVALID;
    }
    return fullmag_fem_frequency_domain_solve_driven_response_from_c_abi(
        request,
        mfem_apply_demag_tangent_with_potential,
        out_result,
        identity,
        direct_options,
        linearization_physics,
        nullptr,
        applied_field_norm_sq_a2_m);
}

int fullmag_fem_frequency_domain_solve_driven_response_p1_cpu_v1(
    const fullmag_fem_frequency_domain_driven_response_request *request,
    const FullmagFemFrequencyDomainArtifactIdentityV1 *identity,
    fullmag_fem_frequency_domain_apply_with_potential_callback mfem_apply_demag_tangent_with_potential,
    const fullmag_fem_frequency_domain_gpu_direct_options *direct_options,
    const double *exchange_row_scale,
    const double *internal_longitudinal_a_per_m,
    uint64_t row_count,
    fullmag_fem_frequency_domain_solve_result *out_result)
{
    if (identity != nullptr &&
        fullmag_fem_frequency_domain_validate_artifact_identity_v1(identity) != FULLMAG_FEM_OK) {
        return FULLMAG_FEM_ERR_INVALID;
    }
    const DrivenResponseP1CpuRows rows{
        exchange_row_scale, internal_longitudinal_a_per_m, row_count};
    return fullmag_fem_frequency_domain_solve_driven_response_from_c_abi(
        request, mfem_apply_demag_tangent_with_potential, out_result, identity, direct_options, nullptr, &rows);
}

static int solve_open_cpu_response(
    const fullmag_fem_frequency_domain_driven_response_request *request,
    const FullmagFemFrequencyDomainArtifactIdentityV1 *identity,
    fullmag_fem_frequency_domain_apply_with_potential_callback mfem_apply_demag_tangent_with_potential,
    const fullmag_fem_frequency_domain_gpu_direct_options *direct_options,
    const double *exchange_row_scale,
    const double *internal_longitudinal_a_per_m,
    const double *node_volumes_m3,
    const double *node_moments_am2,
    uint64_t row_count,
    double field_norm_sq_a2_m,
    double excitation_phase_rad,
    fullmag_fem_frequency_domain_solve_result *out_result,
    const uint32_t *edge_vertices = nullptr,
    uint64_t edge_vertices_len = 0,
    fullmag_fem_backend *poisson_backend = nullptr,
    const uint64_t *compact_to_full = nullptr,
    uint64_t preconditioner_workspace_bytes = 0)
{
    if (identity != nullptr &&
        fullmag_fem_frequency_domain_validate_artifact_identity_v1(identity) != FULLMAG_FEM_OK) {
        return FULLMAG_FEM_ERR_INVALID;
    }
    if (request == nullptr ||
        request->phase_convention != FULLMAG_FEM_FREQUENCY_DOMAIN_PHASE_EXP_I_OMEGA_T ||
        !std::isfinite(request->gamma0) || request->gamma0 <= 0.0 ||
        !std::isfinite(field_norm_sq_a2_m) || field_norm_sq_a2_m <= 0.0 ||
        !std::isfinite(excitation_phase_rad)) {
        fullmag_fem_set_global_error("Open CPU RF requires exp(+i omega t), positive gamma0 and integrated field norm, and finite phase");
        return FULLMAG_FEM_ERR_INVALID;
    }
    const fullmag::fem::frequency_domain::AppliedFieldProjection projection{
        field_norm_sq_a2_m, excitation_phase_rad, true,
        node_moments_am2, node_moments_am2 ? row_count : 0u};
    const DrivenResponseP1CpuRows rows{
        exchange_row_scale, internal_longitudinal_a_per_m, row_count, &projection,
        node_volumes_m3, node_moments_am2, edge_vertices, edge_vertices_len,
        poisson_backend, compact_to_full, preconditioner_workspace_bytes};
    return fullmag_fem_frequency_domain_solve_driven_response_from_c_abi(
        request, mfem_apply_demag_tangent_with_potential, out_result, identity, direct_options, nullptr, &rows);
}

int fullmag_fem_frequency_domain_solve_driven_response_open_cpu_v2(
    const fullmag_fem_frequency_domain_driven_response_request *request,
    const FullmagFemFrequencyDomainArtifactIdentityV1 *identity,
    fullmag_fem_frequency_domain_apply_with_potential_callback mfem_apply_demag_tangent_with_potential,
    const fullmag_fem_frequency_domain_gpu_direct_options *direct_options,
    const double *exchange_row_scale,
    const double *internal_longitudinal_a_per_m,
    uint64_t row_count,
    double field_norm_sq_a2_m,
    double excitation_phase_rad,
    fullmag_fem_frequency_domain_solve_result *out_result)
{
    return solve_open_cpu_response(request, identity, mfem_apply_demag_tangent_with_potential,
        direct_options, exchange_row_scale, internal_longitudinal_a_per_m, nullptr, nullptr,
        row_count, field_norm_sq_a2_m, excitation_phase_rad, out_result);
}

int fullmag_fem_frequency_domain_solve_driven_response_open_cpu_v3(
    const fullmag_fem_frequency_domain_driven_response_request *request,
    const FullmagFemFrequencyDomainArtifactIdentityV1 *identity,
    fullmag_fem_frequency_domain_apply_with_potential_callback mfem_apply_demag_tangent_with_potential,
    const fullmag_fem_frequency_domain_gpu_direct_options *direct_options,
    const double *exchange_row_scale,
    const double *internal_longitudinal_a_per_m,
    const double *node_volumes_m3,
    const double *node_moments_am2,
    uint64_t row_count,
    double field_norm_sq_a2_m,
    double excitation_phase_rad,
    fullmag_fem_frequency_domain_solve_result *out_result)
{
    if (out_result) *out_result = {};
    if (!request || request->abi_version != FULLMAG_FEM_FREQUENCY_DOMAIN_ABI_VERSION ||
        request->struct_size != sizeof(*request) || !node_volumes_m3 || !node_moments_am2) {
        fullmag_fem_set_global_error("Open CPU RF v3 requires the current request ABI and explicit magnetic volumes and moments");
        return FULLMAG_FEM_ERR_INVALID;
    }
    return solve_open_cpu_response(request, identity, mfem_apply_demag_tangent_with_potential,
        direct_options, exchange_row_scale, internal_longitudinal_a_per_m, node_volumes_m3,
        node_moments_am2, row_count, field_norm_sq_a2_m, excitation_phase_rad, out_result);
}

static bool valid_bernstein_cpu_input(
    const fullmag_fem_frequency_domain_driven_response_request *request,
    const double *node_volumes_m3, const double *node_moments_am2,
    uint64_t row_count, uint32_t magnetic_order, uint32_t geometry_order,
    uint64_t active_vertex_count, const uint32_t *edge_vertices, uint64_t edge_vertices_len)
{
    return !(!request || request->abi_version != FULLMAG_FEM_FREQUENCY_DOMAIN_ABI_VERSION ||
        request->struct_size != sizeof(*request) || request->frequency_count != 1 ||
        !request->mfem_include_zeeman || !request->mfem_exchange_edge_count ||
        request->mfem_uniaxial_anisotropy_axis || request->mfem_uniaxial_anisotropy_axis_value_count ||
        request->mfem_uniaxial_anisotropy_field_a_per_m != 0.0 ||
        magnetic_order != 2 || geometry_order != 2 || !node_volumes_m3 || !node_moments_am2 ||
        !edge_vertices || row_count > std::numeric_limits<int>::max() ||
        active_vertex_count < 4 || active_vertex_count > row_count ||
        row_count - active_vertex_count < 6 ||
        edge_vertices_len != 2 * (row_count - active_vertex_count));
}

int fullmag_fem_frequency_domain_solve_driven_response_open_cpu_v4(
    const fullmag_fem_frequency_domain_driven_response_request *request,
    const FullmagFemFrequencyDomainArtifactIdentityV1 *identity,
    fullmag_fem_frequency_domain_apply_with_potential_callback mfem_apply_demag_tangent_with_potential,
    const fullmag_fem_frequency_domain_gpu_direct_options *direct_options,
    const double *exchange_row_scale,
    const double *internal_longitudinal_a_per_m,
    const double *node_volumes_m3,
    const double *node_moments_am2,
    uint64_t row_count,
    uint32_t magnetic_order,
    uint32_t geometry_order,
    uint64_t active_vertex_count,
    const uint32_t *edge_vertices,
    uint64_t edge_vertices_len,
    double field_norm_sq_a2_m,
    double excitation_phase_rad,
    fullmag_fem_frequency_domain_solve_result *out_result)
{
    if (out_result) *out_result = {};
    if (!valid_bernstein_cpu_input(request, node_volumes_m3, node_moments_am2,
            row_count, magnetic_order, geometry_order, active_vertex_count, edge_vertices, edge_vertices_len)) {
        fullmag_fem_set_global_error(
            "Open CPU RF v4 requires one P2/Q2 exchange and field problem, V, W and the compact MFEM map, fallback=none");
        return FULLMAG_FEM_ERR_INVALID;
    }
    return solve_open_cpu_response(request, identity, mfem_apply_demag_tangent_with_potential,
        direct_options, exchange_row_scale, internal_longitudinal_a_per_m, node_volumes_m3,
        node_moments_am2, row_count, field_norm_sq_a2_m, excitation_phase_rad, out_result,
        edge_vertices, edge_vertices_len);
}

static int solve_open_cpu_poisson_response(
    const fullmag_fem_frequency_domain_driven_response_request *request,
    const FullmagFemFrequencyDomainArtifactIdentityV1 *identity,
    fullmag_fem_frequency_domain_apply_with_potential_callback mfem_apply_demag_tangent_with_potential,
    const fullmag_fem_frequency_domain_gpu_direct_options *direct_options,
    const double *exchange_row_scale,
    const double *internal_longitudinal_a_per_m,
    const double *node_volumes_m3,
    const double *node_moments_am2,
    uint64_t row_count,
    uint32_t magnetic_order,
    uint32_t geometry_order,
    uint64_t active_vertex_count,
    const uint32_t *edge_vertices,
    uint64_t edge_vertices_len,
    fullmag_fem_backend *poisson_backend,
    const uint64_t *compact_to_full,
    uint64_t compact_to_full_len,
    double field_norm_sq_a2_m,
    double excitation_phase_rad,
    uint64_t preconditioner_workspace_bytes,
    fullmag_fem_frequency_domain_solve_result *out_result)
{
    if (out_result) *out_result = {};
    if (!valid_bernstein_cpu_input(request, node_volumes_m3, node_moments_am2,
            row_count, magnetic_order, geometry_order, active_vertex_count, edge_vertices, edge_vertices_len)) {
        fullmag_fem_set_global_error("Open CPU Poisson RF requires a single magnetic P2/Q2 point and map");
        return FULLMAG_FEM_ERR_INVALID;
    }
    constexpr auto mask = FULLMAG_FEM_FREQUENCY_RESPONSE_PRECONDITIONER_MASK |
                          FULLMAG_FEM_FREQUENCY_RESPONSE_GPU_DEMAG_MODE_MASK;
    const auto flags = request->reserved_contract_flags;
    const auto mode = (flags & FULLMAG_FEM_FREQUENCY_RESPONSE_GPU_DEMAG_MODE_MASK) >>
                      FULLMAG_FEM_FREQUENCY_RESPONSE_GPU_DEMAG_MODE_SHIFT;
    if ((flags & ~mask) || mode > FULLMAG_FEM_FREQUENCY_RESPONSE_GPU_DEMAG_MODE_HYBRID_CPU_POISSON) {
        fullmag_fem_set_global_error("Open CPU Poisson RF has invalid contract flags, fallback=none");
        return FULLMAG_FEM_ERR_INVALID;
    }
    const auto code = driven_preconditioner_code(*request);
    if (code != FULLMAG_FEM_FREQUENCY_RESPONSE_PRECONDITIONER_BERNSTEIN_POISSON &&
        code != FULLMAG_FEM_FREQUENCY_RESPONSE_PRECONDITIONER_BERNSTEIN_POISSON_RAS &&
        !(preconditioner_workspace_bytes &&
          code == FULLMAG_FEM_FREQUENCY_RESPONSE_PRECONDITIONER_BERNSTEIN_POISSON_FP32)) {
        fullmag_fem_set_global_error(preconditioner_workspace_bytes
            ? "Open CPU RF v6 accepts only codes 7, 8 and 9, fallback=none"
            : "Open CPU RF v5 accepts only codes 7 and 8, fallback=none");
        return FULLMAG_FEM_ERR_INVALID;
    }
    if (!poisson_backend || !compact_to_full || compact_to_full_len != row_count ||
        request->mfem_observable_ms_field || request->mfem_demag_tangent_matrix_row_major ||
        !request->mfem_apply_demag_tangent || !request->mfem_demag_tangent_user_data) {
        fullmag_fem_set_global_error(
            "Open CPU RF requires the matching uniform MFEM Poisson backend, callback and compact P2/Q2 map, fallback=none");
        return FULLMAG_FEM_ERR_INVALID;
    }
    try {
        return solve_open_cpu_response(request, identity, mfem_apply_demag_tangent_with_potential,
            direct_options, exchange_row_scale, internal_longitudinal_a_per_m, node_volumes_m3,
            node_moments_am2, row_count, field_norm_sq_a2_m, excitation_phase_rad, out_result,
            edge_vertices, edge_vertices_len, poisson_backend, compact_to_full, preconditioner_workspace_bytes);
    } catch (const std::exception &error) {
        fullmag_fem_set_global_error(error.what());
    } catch (...) {
        fullmag_fem_set_global_error("Open CPU RF failed during coupled matrix preparation");
    }
    return FULLMAG_FEM_ERR_UNAVAILABLE;
}

int fullmag_fem_frequency_domain_solve_driven_response_open_cpu_v5(
    const fullmag_fem_frequency_domain_driven_response_request *request,
    const FullmagFemFrequencyDomainArtifactIdentityV1 *identity,
    fullmag_fem_frequency_domain_apply_with_potential_callback mfem_apply_demag_tangent_with_potential,
    const fullmag_fem_frequency_domain_gpu_direct_options *direct_options,
    const double *exchange_row_scale,
    const double *internal_longitudinal_a_per_m,
    const double *node_volumes_m3,
    const double *node_moments_am2,
    uint64_t row_count,
    uint32_t magnetic_order,
    uint32_t geometry_order,
    uint64_t active_vertex_count,
    const uint32_t *edge_vertices,
    uint64_t edge_vertices_len,
    fullmag_fem_backend *poisson_backend,
    const uint64_t *compact_to_full,
    uint64_t compact_to_full_len,
    double field_norm_sq_a2_m,
    double excitation_phase_rad,
    fullmag_fem_frequency_domain_solve_result *out_result)
{
    return solve_open_cpu_poisson_response(
        request, identity, mfem_apply_demag_tangent_with_potential, direct_options,
        exchange_row_scale, internal_longitudinal_a_per_m, node_volumes_m3, node_moments_am2,
        row_count, magnetic_order, geometry_order, active_vertex_count, edge_vertices, edge_vertices_len,
        poisson_backend, compact_to_full, compact_to_full_len, field_norm_sq_a2_m, excitation_phase_rad,
        0, out_result);
}

int fullmag_fem_frequency_domain_solve_driven_response_open_cpu_v6(
    const fullmag_fem_frequency_domain_driven_response_request *request,
    const FullmagFemFrequencyDomainArtifactIdentityV1 *identity,
    fullmag_fem_frequency_domain_apply_with_potential_callback mfem_apply_demag_tangent_with_potential,
    const fullmag_fem_frequency_domain_gpu_direct_options *direct_options,
    const double *exchange_row_scale,
    const double *internal_longitudinal_a_per_m,
    const double *node_volumes_m3,
    const double *node_moments_am2,
    uint64_t row_count,
    uint32_t magnetic_order,
    uint32_t geometry_order,
    uint64_t active_vertex_count,
    const uint32_t *edge_vertices,
    uint64_t edge_vertices_len,
    fullmag_fem_backend *poisson_backend,
    const uint64_t *compact_to_full,
    uint64_t compact_to_full_len,
    double field_norm_sq_a2_m,
    double excitation_phase_rad,
    uint64_t preconditioner_workspace_bytes,
    fullmag_fem_frequency_domain_solve_result *out_result)
{
    if (!preconditioner_workspace_bytes ||
        preconditioner_workspace_bytes > (std::uint64_t{64} << 30) ||
        preconditioner_workspace_bytes > std::numeric_limits<std::size_t>::max()) {
        if (out_result) *out_result = {};
        fullmag_fem_set_global_error(
            "Open CPU RF v6 requires preconditioner_workspace_bytes in 1..68719476736, fallback=none");
        return FULLMAG_FEM_ERR_INVALID;
    }
    return solve_open_cpu_poisson_response(
        request, identity, mfem_apply_demag_tangent_with_potential, direct_options,
        exchange_row_scale, internal_longitudinal_a_per_m, node_volumes_m3, node_moments_am2,
        row_count, magnetic_order, geometry_order, active_vertex_count, edge_vertices, edge_vertices_len,
        poisson_backend, compact_to_full, compact_to_full_len, field_norm_sq_a2_m, excitation_phase_rad,
        preconditioner_workspace_bytes, out_result);
}

int fullmag_fem_frequency_domain_solve_driven_response(
    const fullmag_fem_frequency_domain_driven_response_request *request,
    fullmag_fem_frequency_domain_solve_result *out_result
) {
    return fullmag_fem_frequency_domain_solve_driven_response_from_c_abi(
        request,
        nullptr,
        out_result);
}

int fullmag_fem_frequency_domain_solve_driven_response_v9(
    const fullmag_fem_frequency_domain_driven_response_request *request,
    fullmag_fem_frequency_domain_apply_with_potential_callback mfem_apply_demag_tangent_with_potential,
    fullmag_fem_frequency_domain_solve_result *out_result
) {
    return fullmag_fem_frequency_domain_solve_driven_response_from_c_abi(
        request,
        mfem_apply_demag_tangent_with_potential,
        out_result);
}

int fullmag_fem_frequency_domain_solve_driven_response_v10(
    const fullmag_fem_frequency_domain_driven_response_request *request,
    fullmag_fem_frequency_domain_apply_with_potential_callback mfem_apply_demag_tangent_with_potential,
    fullmag_fem_frequency_domain_solve_result *out_result
) {
    return fullmag_fem_frequency_domain_solve_driven_response_from_c_abi(
        request,
        mfem_apply_demag_tangent_with_potential,
        out_result);
}

void fullmag_fem_frequency_domain_solve_result_release(
    fullmag_fem_frequency_domain_solve_result *result
) {
    if (result == nullptr) {
        return;
    }
    delete[] result->error_message;
    delete[] result->diagnostics_json;
    delete[] result->result_json;
    delete[] result->artifact_manifest_path;
    *result = {};
}

static FullmagFemFrequencyDomainResult fullmag_fem_modal_eigen_solve_impl(
    const FullmagFemModalEigenRequest *request,
    bool caller_supports_v20,
    fullmag::fem::frequency_domain::ModalGpuExecutionAttestation *out_gpu_attestation,
    const FullmagFemModalMtjExtensionV1 *mtj_extension = nullptr
)
{
    if (out_gpu_attestation != nullptr) {
        *out_gpu_attestation = {};
    }
    if (request == nullptr) {
        return copy_frequency_domain_contract_result(
            fullmag::fem::frequency_domain::solve_modal_eigen_contract({}));
    }

    namespace fd = fullmag::fem::frequency_domain;
    const auto validation_error = [](
                                      const char *message,
                                      const char *reason,
                                      std::uint32_t certificate_binding_status =
                                          FULLMAG_FEM_MODAL_CERTIFICATE_BINDING_UNSPECIFIED,
                                      const char *canonical_preimage_sha256 = "",
                                      const char *certificate_binding_reason = "none") {
        fd::FrequencyDomainContractResult invalid{};
        invalid.status = fd::FrequencyDomainStatus::validation_error;
        invalid.modal_execution.execution_target =
            FULLMAG_FEM_MODAL_EXECUTION_VALIDATION;
        invalid.modal_execution.scalar_representation =
            FULLMAG_FEM_MODAL_SCALAR_COMPLEX_DOUBLE;
        invalid.modal_execution.spectral_transform_kind =
            FULLMAG_FEM_MODAL_SPECTRAL_TRANSFORM_AUTO;
        invalid.modal_execution.fallback_state = fd::ModalResolvedFallbackState::none;
        invalid.modal_execution.engine_id = "validation_error";
        invalid.modal_execution.fallback_reason = "none";
        invalid.certificate_binding.status = certificate_binding_status;
        invalid.certificate_binding.canonical_preimage_sha256 =
            canonical_preimage_sha256 != nullptr ? canonical_preimage_sha256 : "";
        invalid.certificate_binding.reason =
            certificate_binding_reason != nullptr ? certificate_binding_reason : "none";
        invalid.error_message = message;
        invalid.diagnostics_json =
            std::string("{\"schema_version\":\"frequency_domain_modal_diagnostics.v1\",") +
            "\"study_product\":\"modal_eigen\",\"status\":\"validation_error\",\"reason\":\"" +
            reason + "\"}";
        invalid.result_json =
            "{\"schema_version\":\"frequency_domain_modal_result.v1\","
            "\"status\":\"validation_error\"}";
        return copy_frequency_domain_contract_result(invalid);
    };
    const auto supported_public_modal_abi = [](std::uint32_t version) noexcept {
        return version == FULLMAG_FEM_FREQUENCY_DOMAIN_V15_ABI_VERSION ||
            version == FULLMAG_FEM_FREQUENCY_DOMAIN_V16_ABI_VERSION ||
            version == FULLMAG_FEM_FREQUENCY_DOMAIN_V17_ABI_VERSION ||
            version == FULLMAG_FEM_FREQUENCY_DOMAIN_V18_ABI_VERSION ||
            version == FULLMAG_FEM_FREQUENCY_DOMAIN_ABI_VERSION;
    };
    /* Read only the mandatory ABI discriminant before this gate.  An unknown
       producer must not cause the boundary to inspect optional tail fields
       whose layout is not known to this build. */
    if (!supported_public_modal_abi(request->abi_version)) {
        return validation_error(
            "native FEM modal_eigen request uses an unknown public ABI version",
            "unknown_abi");
    }
    std::uint32_t accepted_certificate_binding_status =
        FULLMAG_FEM_MODAL_CERTIFICATE_BINDING_UNSPECIFIED;
    std::string accepted_certificate_binding_digest;
    std::string accepted_certificate_binding_reason = "none";
    constexpr std::size_t kModalV15MinimumStructSize =
        offsetof(FullmagFemModalEigenRequest, result_field_representation) +
        sizeof(fullmag_fem_modal_result_field_representation);
    constexpr std::size_t kModalV16SharedPayloadRequestSize =
        offsetof(FullmagFemModalEigenRequest, shared_domain_payload) +
        sizeof(request->shared_domain_payload);
    constexpr std::size_t kModalV17CertificateRequestSize =
        offsetof(FullmagFemModalEigenRequest, canonical_preimage_sha256) +
        sizeof(request->canonical_preimage_sha256);
    constexpr std::size_t kModalOperatorAbiPrefixSize =
        offsetof(FullmagFemModalEigenRequest, operator_request) +
        offsetof(FullmagFemLinearizedOperatorRequest, abi_version) +
        sizeof(request->operator_request.abi_version);
    const bool known_modal_abi =
        request->abi_version >= FULLMAG_FEM_FREQUENCY_DOMAIN_V15_ABI_VERSION &&
        request->abi_version <= FULLMAG_FEM_FREQUENCY_DOMAIN_ABI_VERSION;
    if (request->struct_size == 0u) {
        return validation_error(
            "native FEM modal_eigen request has no declared struct_size",
            "struct_size_too_small");
    }
    if (request->struct_size < kModalOperatorAbiPrefixSize) {
        return validation_error(
            "native FEM modal_eigen request has a struct_size shorter than the mandatory operator ABI prefix",
            "struct_size_too_small");
    }
    const bool has_modal_v15_tail =
        known_modal_abi &&
        request->abi_version >= FULLMAG_FEM_FREQUENCY_DOMAIN_V15_ABI_VERSION &&
        request->struct_size >= kModalV15MinimumStructSize;
    if (known_modal_abi &&
        request->abi_version >= FULLMAG_FEM_FREQUENCY_DOMAIN_V15_ABI_VERSION &&
        request->struct_size < kModalV15MinimumStructSize) {
        return validation_error(
            "native FEM modal_eigen request has a struct_size shorter than the v15 typed tail",
            "struct_size_too_small");
    }
    if (known_modal_abi &&
        request->abi_version >= FULLMAG_FEM_FREQUENCY_DOMAIN_V16_ABI_VERSION &&
        request->struct_size < kModalV16SharedPayloadRequestSize) {
        return validation_error(
            "native FEM modal_eigen request has a struct_size shorter than the v16 shared payload tail",
            "struct_size_too_small");
    }
    const bool has_shared_payload_tail =
        known_modal_abi &&
        request->abi_version >= FULLMAG_FEM_FREQUENCY_DOMAIN_V16_ABI_VERSION &&
        request->struct_size >= kModalV16SharedPayloadRequestSize;
    if (known_modal_abi && request->abi_version >= FULLMAG_FEM_FREQUENCY_DOMAIN_V17_ABI_VERSION &&
        request->struct_size < kModalV17CertificateRequestSize) {
        return validation_error(
            "native FEM modal_eigen request has a struct_size shorter than the v17 certificate tail",
            "struct_size_too_small");
    }
    if (!supported_public_modal_abi(request->operator_request.abi_version)) {
        return validation_error(
            "native FEM modal_eigen operator request uses an unknown public ABI version",
            "unknown_abi");
    }
    const bool has_modal_v17_certificate_tail =
        known_modal_abi &&
        request->abi_version >= FULLMAG_FEM_FREQUENCY_DOMAIN_V17_ABI_VERSION &&
        request->struct_size >= kModalV17CertificateRequestSize;
    if (has_shared_payload_tail && request->shared_domain_payload != nullptr) {
        const FullmagFemModalSharedDomainPayload *payload = request->shared_domain_payload;
        constexpr std::size_t kModalPayloadCertificateTailSize =
            offsetof(FullmagFemModalSharedDomainPayload, airbox_part_identity) +
            sizeof(payload->airbox_part_identity);
        constexpr std::size_t kModalPayloadV17CertificateTailSize =
            offsetof(FullmagFemModalSharedDomainPayload, certificate_binding_reason) +
            sizeof(payload->certificate_binding_reason);
        constexpr std::size_t kModalPayloadV6RelationViewTailSize =
            offsetof(FullmagFemModalSharedDomainPayload, certificate_binding_v6) +
            sizeof(payload->certificate_binding_v6);
        constexpr std::size_t kModalPayloadV18LinearizationDescriptorTailSize =
            offsetof(FullmagFemModalSharedDomainPayload, exchange_material_view) +
            sizeof(payload->exchange_material_view);
        constexpr std::size_t kModalPayloadV19AcceptanceCertificateTailSize =
            offsetof(FullmagFemModalSharedDomainPayload, acceptance_certificate_sha256) +
            sizeof(payload->acceptance_certificate_sha256);
        const auto nonempty = [](const char *value) {
            return value != nullptr && value[0] != '\0';
        };
        const auto sha256_digest = [](const char *value) {
            if (value == nullptr || std::strlen(value) != 71u ||
                std::strncmp(value, "sha256:", 7) != 0) {
                return false;
            }
            for (std::size_t index = 7; index < 71; ++index) {
                const unsigned char character = static_cast<unsigned char>(value[index]);
                if (!std::isxdigit(character)) {
                    return false;
                }
            }
            return true;
        };
        if (payload->abi_version < FULLMAG_FEM_FREQUENCY_DOMAIN_V16_ABI_VERSION ||
            payload->abi_version > FULLMAG_FEM_FREQUENCY_DOMAIN_ABI_VERSION ||
            payload->struct_size < kModalPayloadCertificateTailSize) {
            return validation_error(
                "native FEM shared-domain payload has an incompatible ABI prefix",
                "shared_payload_struct_size_too_small");
        }
        const bool has_payload_v17_certificate_tail =
            payload->abi_version >= FULLMAG_FEM_FREQUENCY_DOMAIN_V17_ABI_VERSION &&
            payload->struct_size >= kModalPayloadV17CertificateTailSize;
        const bool has_payload_v6_relation_view_tail =
            payload->abi_version >= FULLMAG_FEM_FREQUENCY_DOMAIN_V17_ABI_VERSION &&
            payload->struct_size >= kModalPayloadV6RelationViewTailSize;
        const bool has_payload_v18_linearization_descriptor_tail =
            payload->abi_version >= FULLMAG_FEM_FREQUENCY_DOMAIN_V18_ABI_VERSION &&
            payload->struct_size >= kModalPayloadV18LinearizationDescriptorTailSize;
        const bool has_payload_v19_acceptance_certificate_tail =
            payload->abi_version >= FULLMAG_FEM_FREQUENCY_DOMAIN_ABI_VERSION &&
            payload->struct_size >= kModalPayloadV19AcceptanceCertificateTailSize;
        if (has_modal_v17_certificate_tail && !has_payload_v17_certificate_tail) {
            return validation_error(
                "native FEM shared-domain payload has no v17 certificate binding prefix",
                "shared_payload_struct_size_too_small",
                FULLMAG_FEM_MODAL_CERTIFICATE_BINDING_INVALID,
                "",
                "canonical_certificate_binding_unverifiable");
        }
        if (payload->abi_version >= FULLMAG_FEM_FREQUENCY_DOMAIN_V18_ABI_VERSION &&
            !has_payload_v18_linearization_descriptor_tail) {
            return validation_error(
                "native FEM shared-domain payload has no v18 descriptor/material prefix",
                "shared_payload_struct_size_too_small",
                FULLMAG_FEM_MODAL_CERTIFICATE_BINDING_INVALID,
                "",
                "linearization_descriptor_missing");
        }
        if (payload->abi_version >= FULLMAG_FEM_FREQUENCY_DOMAIN_ABI_VERSION &&
            !has_payload_v19_acceptance_certificate_tail) {
            return validation_error(
                "native FEM shared-domain payload has no v19 acceptance-certificate prefix",
                "shared_payload_struct_size_too_small",
                FULLMAG_FEM_MODAL_CERTIFICATE_BINDING_INVALID,
                "",
                "equilibrium_acceptance_certificate_missing");
        }
#if FULLMAG_HAS_MFEM_STACK
        if (payload->abi_version >= FULLMAG_FEM_FREQUENCY_DOMAIN_ABI_VERSION &&
            has_payload_v19_acceptance_certificate_tail) {
            const fd::EquilibriumAcceptanceCertificateDescriptor acceptance{
                payload->acceptance_criterion,
                payload->acceptance_metric_kind,
                payload->acceptance_unit,
                payload->acceptance_metric_value,
                payload->acceptance_threshold,
                payload->acceptance_certificate_sha256};
            char acceptance_error[128]{};
            if (fd::validate_equilibrium_acceptance_certificate(
                    acceptance, acceptance_error) != fd::FrequencyDomainStatus::ok) {
                return validation_error(
                    "native FEM shared-domain payload has an invalid equilibrium acceptance certificate",
                    acceptance_error[0] != '\0'
                        ? acceptance_error
                        : "equilibrium_acceptance_certificate_invalid",
                    FULLMAG_FEM_MODAL_CERTIFICATE_BINDING_INVALID,
                    "",
                    acceptance_error[0] != '\0'
                        ? acceptance_error
                        : "equilibrium_acceptance_certificate_invalid");
            }
        }
#endif
        if (has_payload_v18_linearization_descriptor_tail &&
            payload->exchange_material_view != nullptr) {
            const FullmagFemModalExchangeMaterialView *material_view =
                payload->exchange_material_view;
            if (material_view->abi_version !=
                    FULLMAG_FEM_MODAL_EXCHANGE_MATERIAL_VIEW_V1_ABI_VERSION ||
                material_view->struct_size < sizeof(FullmagFemModalExchangeMaterialView) ||
                material_view->reserved0 != 0u || material_view->reserved1 != 0u ||
                material_view->schema_version == nullptr ||
                std::strcmp(material_view->schema_version,
                            FULLMAG_FEM_MODAL_EXCHANGE_MATERIAL_VIEW_SCHEMA) != 0 ||
                material_view->material_kind != FULLMAG_FEM_MODAL_EXCHANGE_MATERIAL_KIND_AEX ||
                !std::isfinite(material_view->exchange_stiffness_j_per_m) ||
                material_view->exchange_stiffness_j_per_m <= 0.0) {
                return validation_error(
                    "native FEM shared-domain payload has an invalid exchange material view",
                    "exchange_material_view_invalid",
                    FULLMAG_FEM_MODAL_CERTIFICATE_BINDING_INVALID,
                    "",
                    "exchange_material_view_invalid");
            }
        }
        if (payload->mesh_certificate_schema == nullptr ||
            std::strcmp(payload->mesh_certificate_schema, "periodic_mesh_certificate.v6") != 0) {
            return validation_error(
                "native FEM shared-domain payload has an unknown certificate schema",
                "unknown_mesh_certificate_schema");
        }
        if (request->poisson_airbox_periodic_mesh_certificate_schema != nullptr &&
            std::strcmp(
                request->poisson_airbox_periodic_mesh_certificate_schema,
                payload->mesh_certificate_schema) != 0) {
            return validation_error(
                "native FEM modal_eigen request and shared-domain payload disagree on certificate schema",
                "mesh_certificate_schema_mismatch");
        }
        if (!sha256_digest(payload->mesh_certificate_digest)) {
            return validation_error(
                "native FEM shared-domain payload has an invalid or stale certificate digest",
                "invalid_mesh_certificate_digest");
        }
        if (!sha256_digest(payload->mesh_certificate_map_binding_digest)) {
            return validation_error(
                "native FEM shared-domain payload has an invalid map-binding digest",
                "invalid_mesh_certificate_map_binding_digest");
        }
        if (!sha256_digest(payload->equilibrium_digest) ||
            !sha256_digest(payload->linearization_state_digest)) {
            return validation_error(
                "native FEM shared-domain payload has an invalid equilibrium identity digest",
                "invalid_equilibrium_identity_digest");
        }
        if (!sha256_digest(payload->boundary_gauge_digest)) {
            return validation_error(
                "native FEM shared-domain payload has an invalid boundary or gauge digest",
                "invalid_boundary_gauge_digest");
        }
        if (!sha256_digest(payload->bias_field_sample_signature)) {
            return validation_error(
                "native FEM shared-domain payload has an invalid bias-field sample signature",
                "invalid_bias_field_sample_signature");
        }
        if (!nonempty(payload->mesh_certificate_digest) ||
            !nonempty(payload->mesh_certificate_map_binding_digest) ||
            !nonempty(payload->equilibrium_digest) ||
            !nonempty(payload->linearization_state_digest) ||
            !nonempty(payload->boundary_gauge_digest) ||
            !nonempty(payload->bias_field_sample_id) ||
            !nonempty(payload->bias_field_sample_signature) ||
            !nonempty(payload->magnetic_part_identity) ||
            !nonempty(payload->airbox_part_identity)) {
            return validation_error(
                "native FEM shared-domain payload is missing a certificate-bound identity",
                "missing_certificate_identity");
        }
        if (payload->mesh == nullptr || payload->boundary_kind == nullptr ||
            payload->boundary_kind[0] == '\0') {
            return validation_error(
                "native FEM shared-domain payload is missing mesh or boundary identity",
                "missing_shared_domain_mesh_or_boundary_identity");
        }
        if (payload->scalar_reduced_node == nullptr ||
            payload->scalar_reduced_node_count == 0u ||
            payload->magnetic_reduced_node == nullptr ||
            payload->magnetic_reduced_node_count == 0u) {
            return validation_error(
                "native FEM shared-domain payload is missing certificate-bound reduction maps",
                "missing_certificate_map_binding_data");
        }
        // open_airbox_k0 (note 0830 + R-3): both pair counts are zero, the mesh has
        // no periodic pairs, and the outer boundary uses a coercive BC (robin,
        // robin_local, or dirichlet).
        const bool open_airbox_identity =
            payload->magnetic_pair_count == 0u && payload->airbox_pair_count == 0u &&
            payload->mesh != nullptr && payload->mesh->periodic_node_pairs_len == 0u &&
            payload->mesh->periodic_boundary_pair_markers_len == 0u &&
            payload->boundary_kind != nullptr &&
            (std::strcmp(payload->boundary_kind, "robin") == 0 ||
             std::strcmp(payload->boundary_kind, "robin_local") == 0 ||
             std::strcmp(payload->boundary_kind, "dirichlet") == 0);
        if ((!open_airbox_identity &&
             (payload->magnetic_pair_count == 0u || payload->airbox_pair_count == 0u)) ||
            (request->poisson_airbox_magnetic_pair_count != 0u &&
             request->poisson_airbox_magnetic_pair_count != payload->magnetic_pair_count) ||
            (request->poisson_airbox_airbox_pair_count != 0u &&
             request->poisson_airbox_airbox_pair_count != payload->airbox_pair_count)) {
            return validation_error(
                "native FEM shared-domain payload has a certificate pair-count mismatch",
                "certificate_pair_count_mismatch");
        }
        if (payload->boundary_marker == 0u) {
            return validation_error(
                "native FEM shared-domain payload has an unknown airbox boundary marker",
                "unknown_airbox_marker");
        }
        if (has_modal_v17_certificate_tail) {
            const bool request_mesh_identity_missing =
                request->mesh_generation_identity == nullptr ||
                request->mesh_generation_identity[0] == '\0';
            const bool payload_mesh_identity_missing =
                payload->mesh_generation_identity == nullptr ||
                payload->mesh_generation_identity[0] == '\0';
            if (request_mesh_identity_missing && payload_mesh_identity_missing) {
                return validation_error(
                    "native FEM shared-domain payload has no authoritative mesh generation identity",
                    "canonical_certificate_binding_unverifiable",
                    FULLMAG_FEM_MODAL_CERTIFICATE_BINDING_UNVERIFIABLE,
                    "",
                    "canonical_certificate_binding_unverifiable");
            }
            if (request_mesh_identity_missing || payload_mesh_identity_missing ||
                std::strcmp(request->mesh_generation_identity,
                            payload->mesh_generation_identity) != 0) {
                return validation_error(
                    "native FEM modal request and shared-domain payload disagree on mesh generation identity",
                    "certificate_binding_identity_mismatch",
                    FULLMAG_FEM_MODAL_CERTIFICATE_BINDING_INVALID,
                    "",
                    "certificate_binding_identity_mismatch");
            }
            const bool request_preimage_digest_missing =
                request->canonical_preimage_sha256 == nullptr ||
                request->canonical_preimage_sha256[0] == '\0';
            const bool payload_preimage_digest_missing =
                payload->canonical_preimage_sha256 == nullptr ||
                payload->canonical_preimage_sha256[0] == '\0';
            if (request_preimage_digest_missing && payload_preimage_digest_missing) {
                return validation_error(
                    "native FEM shared-domain payload has no canonical preimage digest",
                    "canonical_certificate_binding_unverifiable",
                    FULLMAG_FEM_MODAL_CERTIFICATE_BINDING_UNVERIFIABLE,
                    "",
                    "canonical_certificate_binding_unverifiable");
            }
            if (request_preimage_digest_missing || payload_preimage_digest_missing ||
                std::strcmp(request->canonical_preimage_sha256,
                            payload->canonical_preimage_sha256) != 0) {
                return validation_error(
                    "native FEM modal request and shared-domain payload disagree on canonical preimage digest",
                    "certificate_binding_digest_mismatch",
                    FULLMAG_FEM_MODAL_CERTIFICATE_BINDING_INVALID,
                    "",
                    "certificate_binding_digest_mismatch");
            }
            if (!sha256_digest(payload->magnetic_class_digest_sha256) ||
                !sha256_digest(payload->scalar_class_digest_sha256)) {
                return validation_error(
                    "native FEM shared-domain payload has an invalid v6 class digest",
                    "invalid_certificate_class_digest",
                    FULLMAG_FEM_MODAL_CERTIFICATE_BINDING_INVALID,
                    "",
                    "invalid_certificate_class_digest");
            }
            if (!has_payload_v6_relation_view_tail || payload->certificate_binding_v6 == nullptr) {
                return validation_error(
                    "native FEM shared-domain payload has no authoritative v6 relation views",
                    "canonical_certificate_binding_unverifiable",
                    FULLMAG_FEM_MODAL_CERTIFICATE_BINDING_UNVERIFIABLE,
                    "",
                    "canonical_certificate_binding_unverifiable");
            }

            struct OwnedV6View {
                std::vector<std::uint32_t> region_ids;
                std::vector<std::uint32_t> boundary_axis_masks;
                std::vector<fd::MeshSymmetryCertificateRegionRole> region_roles;
                std::vector<fd::MeshSymmetryCertificateV6Relation> generator_relations;
                std::vector<fd::MeshSymmetryCertificateV6Relation> closure_relations;
                std::vector<std::uint64_t> expected_class_ids;
                std::vector<std::string> expected_class_digest_strings;
                std::vector<fd::MeshSymmetryCertificateV6ClassDigest> expected_class_digests;
                fd::MeshSymmetryCertificateV6View view{};
            } owned_views[4];
            const auto copy_v6_view = [&](const FullmagFemModalCertificateV6View &source,
                                          OwnedV6View &owned) -> const char * {
                constexpr std::uint64_t kMaximumViewEntries = 64ull * 1024ull * 1024ull;
                const auto valid_count = [&](std::uint64_t count, const void *pointer) {
                    return count <= kMaximumViewEntries && (count == 0u || pointer != nullptr);
                };
                if (source.node_count == 0u || source.node_count > kMaximumViewEntries ||
                    source.region_ids == nullptr || source.boundary_axis_masks == nullptr ||
                    !valid_count(source.region_role_count, source.region_roles) ||
                    !valid_count(source.generator_relation_count, source.generator_relations) ||
                    !valid_count(source.closure_relation_count, source.closure_relations) ||
                    !valid_count(source.expected_class_id_count, source.expected_class_ids) ||
                    !valid_count(source.expected_class_digest_count, source.expected_class_digests)) {
                    return "periodic_mesh_certificate_v6_c_abi_view_missing";
                }
                owned.region_ids.assign(
                    source.region_ids,
                    source.region_ids + static_cast<std::ptrdiff_t>(source.node_count));
                owned.boundary_axis_masks.assign(
                    source.boundary_axis_masks,
                    source.boundary_axis_masks + static_cast<std::ptrdiff_t>(source.node_count));
                owned.region_roles.reserve(static_cast<std::size_t>(source.region_role_count));
                for (std::uint64_t index = 0; index < source.region_role_count; ++index) {
                    owned.region_roles.push_back({
                        source.region_roles[index].region_id,
                        static_cast<fd::MeshSymmetryCertificatePartRole>(
                            source.region_roles[index].part_role)});
                }
                owned.generator_relations.reserve(
                    static_cast<std::size_t>(source.generator_relation_count));
                for (std::uint64_t index = 0; index < source.generator_relation_count; ++index) {
                    const auto &relation = source.generator_relations[index];
                    owned.generator_relations.push_back({
                        relation.source_node,
                        relation.destination_node,
                        relation.axis_mask,
                        static_cast<fd::MeshSymmetryCertificateRelationKind>(relation.kind)});
                }
                owned.closure_relations.reserve(
                    static_cast<std::size_t>(source.closure_relation_count));
                for (std::uint64_t index = 0; index < source.closure_relation_count; ++index) {
                    const auto &relation = source.closure_relations[index];
                    owned.closure_relations.push_back({
                        relation.source_node,
                        relation.destination_node,
                        relation.axis_mask,
                        static_cast<fd::MeshSymmetryCertificateRelationKind>(relation.kind)});
                }
                if (source.expected_class_id_count > 0u) {
                    owned.expected_class_ids.assign(
                        source.expected_class_ids,
                        source.expected_class_ids +
                            static_cast<std::ptrdiff_t>(source.expected_class_id_count));
                }
                owned.expected_class_digest_strings.reserve(
                    static_cast<std::size_t>(source.expected_class_digest_count));
                for (std::uint64_t index = 0; index < source.expected_class_digest_count; ++index) {
                    if (source.expected_class_digests[index].sha256 == nullptr) {
                        return "periodic_mesh_certificate_v6_c_abi_class_digest_missing";
                    }
                    owned.expected_class_digest_strings.emplace_back(
                        source.expected_class_digests[index].sha256);
                }
                owned.expected_class_digests.reserve(owned.expected_class_digest_strings.size());
                for (std::size_t index = 0; index < owned.expected_class_digest_strings.size(); ++index) {
                    owned.expected_class_digests.push_back({
                        source.expected_class_digests[index].canonical_class_id,
                        source.expected_class_digests[index].member_count,
                        owned.expected_class_digest_strings[index].c_str()});
                }
                owned.view.schema_version = payload->mesh_certificate_schema;
                owned.view.view_kind =
                    static_cast<fd::MeshSymmetryCertificateV6ViewKind>(source.view_kind);
                owned.view.part_role =
                    static_cast<fd::MeshSymmetryCertificatePartRole>(source.part_role);
                owned.view.part_identity = source.part_identity;
                owned.view.topology_fingerprint = source.topology_fingerprint;
                owned.view.node_count = source.node_count;
                owned.view.region_ids = owned.region_ids.data();
                owned.view.boundary_axis_masks = owned.boundary_axis_masks.data();
                owned.view.region_roles = owned.region_roles.data();
                owned.view.region_role_count = owned.region_roles.size();
                owned.view.generator_relations = owned.generator_relations.data();
                owned.view.generator_relation_count = owned.generator_relations.size();
                owned.view.closure_relations = owned.closure_relations.data();
                owned.view.closure_relation_count = owned.closure_relations.size();
                owned.view.require_complete_closure = source.require_complete_closure != 0u;
                owned.view.expected_class_ids = owned.expected_class_ids.data();
                owned.view.expected_class_id_count = owned.expected_class_ids.size();
                owned.view.expected_class_digests = owned.expected_class_digests.data();
                owned.view.expected_class_digest_count = owned.expected_class_digests.size();
                return nullptr;
            };
            const FullmagFemModalCertificateV6BindingRequest *c_binding =
                payload->certificate_binding_v6;
            const char *view_error = nullptr;
            try {
                for (std::size_t index = 0; index < 4u && view_error == nullptr; ++index) {
                    const FullmagFemModalCertificateV6View *source = nullptr;
                    switch (index) {
                    case 0:
                        source = &c_binding->mesh_magnetic;
                        break;
                    case 1:
                        source = &c_binding->payload_magnetic;
                        break;
                    case 2:
                        source = &c_binding->mesh_scalar;
                        break;
                    default:
                        source = &c_binding->payload_scalar;
                        break;
                    }
                    view_error = copy_v6_view(*source, owned_views[index]);
                }
            } catch (const std::bad_alloc &) {
                view_error = "periodic_mesh_certificate_v6_c_abi_allocation_failed";
            } catch (...) {
                view_error = "periodic_mesh_certificate_v6_c_abi_view_copy_failed";
            }
            if (c_binding->schema_version == nullptr ||
                std::strcmp(c_binding->schema_version, payload->mesh_certificate_schema) != 0) {
                view_error = "periodic_mesh_certificate_v6_c_abi_schema_mismatch";
            }
            if (view_error != nullptr) {
                return validation_error(
                    "native FEM shared-domain payload has malformed v6 relation views",
                    view_error,
                    FULLMAG_FEM_MODAL_CERTIFICATE_BINDING_INVALID,
                    "",
                    view_error);
            }
            fd::MeshSymmetryCertificateV6BindingRequest v6_request{};
            v6_request.schema_version = c_binding->schema_version;
            v6_request.mesh_generation_identity = payload->mesh_generation_identity;
            v6_request.mesh_magnetic = owned_views[0].view;
            v6_request.payload_magnetic = owned_views[1].view;
            v6_request.mesh_scalar = owned_views[2].view;
            v6_request.payload_scalar = owned_views[3].view;
            v6_request.payload_binding_digest = payload->canonical_preimage_sha256;
            fd::MeshSymmetryCertificateV6Binding v6_binding{};
            if (fd::verify_mesh_symmetry_certificate_v6(v6_request, v6_binding) !=
                fd::FrequencyDomainStatus::ok) {
                const char *reason = v6_binding.rejection_reason[0] != '\0'
                    ? v6_binding.rejection_reason
                    : "periodic_mesh_certificate_v6_binding_invalid";
                return validation_error(
                    "native FEM shared-domain payload has an invalid v6 relation binding",
                    reason,
                    FULLMAG_FEM_MODAL_CERTIFICATE_BINDING_INVALID,
                    "",
                    reason);
            }
            if (std::strcmp(payload->canonical_preimage_sha256,
                            v6_binding.canonical_preimage_sha256) != 0 ||
                std::strcmp(payload->magnetic_class_digest_sha256,
                            v6_binding.magnetic_class_digest_sha256) != 0 ||
                std::strcmp(payload->scalar_class_digest_sha256,
                            v6_binding.scalar_class_digest_sha256) != 0) {
                return validation_error(
                    "native FEM shared-domain payload has stale v6 binding digests",
                    "certificate_binding_digest_mismatch",
                    FULLMAG_FEM_MODAL_CERTIFICATE_BINDING_INVALID,
                    "",
                    "certificate_binding_digest_mismatch");
            }
            char canonical_preimage_digest[96]{};
            char canonical_preimage_reason[160]{};
            if (fd::verify_mesh_symmetry_certificate_v6_preimage(
                    payload->canonical_preimage,
                    payload->canonical_preimage_len,
                    v6_binding.canonical_preimage_sha256,
                    canonical_preimage_digest,
                    sizeof(canonical_preimage_digest),
                    canonical_preimage_reason,
                    sizeof(canonical_preimage_reason)) != fd::FrequencyDomainStatus::ok ||
                std::strcmp(canonical_preimage_digest,
                            v6_binding.canonical_preimage_sha256) != 0) {
                return validation_error(
                    "native FEM shared-domain payload has an invalid canonical certificate preimage",
                    canonical_preimage_reason[0] != '\0'
                        ? canonical_preimage_reason
                        : "canonical_preimage_digest_mismatch",
                    FULLMAG_FEM_MODAL_CERTIFICATE_BINDING_INVALID,
                    "",
                    canonical_preimage_reason[0] != '\0'
                        ? canonical_preimage_reason
                        : "canonical_preimage_digest_mismatch");
            }
            accepted_certificate_binding_status =
                FULLMAG_FEM_MODAL_CERTIFICATE_BINDING_ACCEPTED;
            accepted_certificate_binding_digest = v6_binding.canonical_preimage_sha256;
            accepted_certificate_binding_reason = "none";
        }
        if (payload->abi_version == FULLMAG_FEM_FREQUENCY_DOMAIN_V18_ABI_VERSION) {
            return validation_error(
                "native FEM shared-domain payload ABI v18 has no accepted equilibrium certificate",
                "equilibrium_acceptance_certificate_missing",
                FULLMAG_FEM_MODAL_CERTIFICATE_BINDING_UNVERIFIABLE,
                "",
                "equilibrium_acceptance_certificate_missing");
        }
        if (payload->abi_version >= FULLMAG_FEM_FREQUENCY_DOMAIN_V18_ABI_VERSION) {
            const FullmagFemModalLinearizationDescriptor *descriptor =
                payload->linearization_descriptor;
            if (descriptor == nullptr) {
                return validation_error(
                    "native FEM shared-domain payload has no v18 linearization descriptor",
                    "linearization_descriptor_missing",
                    FULLMAG_FEM_MODAL_CERTIFICATE_BINDING_UNVERIFIABLE,
                    "",
                    "linearization_descriptor_missing");
            }
            if (descriptor->abi_version !=
                FULLMAG_FEM_MODAL_LINEARIZATION_DESCRIPTOR_V1_ABI_VERSION) {
                return validation_error(
                    "native FEM shared-domain payload uses an unknown linearization descriptor ABI",
                    "linearization_descriptor_unknown_abi",
                    FULLMAG_FEM_MODAL_CERTIFICATE_BINDING_INVALID,
                    "",
                    "linearization_descriptor_unknown_abi");
            }
            if (descriptor->struct_size < sizeof(FullmagFemModalLinearizationDescriptor)) {
                return validation_error(
                    "native FEM shared-domain payload has a short linearization descriptor",
                    "linearization_descriptor_struct_size_too_small",
                    FULLMAG_FEM_MODAL_CERTIFICATE_BINDING_INVALID,
                    "",
                    "linearization_descriptor_struct_size_too_small");
            }
            const auto descriptor_nonempty = [](const char *value) {
                return value != nullptr && value[0] != '\0';
            };
            const auto descriptor_sha256 = [&](const char *value) {
                return sha256_digest(value);
            };
            const auto descriptor_unit = [](const char *value, const char *expected) {
                return value != nullptr && std::strcmp(value, expected) == 0;
            };
            if (descriptor->schema_version == nullptr ||
                std::strcmp(
                    descriptor->schema_version,
                    FULLMAG_FEM_MODAL_LINEARIZATION_DESCRIPTOR_SCHEMA) != 0) {
                return validation_error(
                    "native FEM linearization descriptor has an unknown schema",
                    "linearization_descriptor_schema_invalid",
                    FULLMAG_FEM_MODAL_CERTIFICATE_BINDING_INVALID,
                    "",
                    "linearization_descriptor_schema_invalid");
            }
            if (!descriptor_unit(descriptor->coordinate_unit, "m") ||
                !descriptor_unit(descriptor->magnetisation_unit, "A/m") ||
                !descriptor_unit(descriptor->time_unit, "s") ||
                !descriptor_unit(descriptor->frequency_unit, "Hz") ||
                !descriptor_unit(descriptor->angular_frequency_unit, "rad/s")) {
                return validation_error(
                    "native FEM linearization descriptor has non-SI units",
                    "linearization_descriptor_unit_invalid",
                    FULLMAG_FEM_MODAL_CERTIFICATE_BINDING_INVALID,
                    "",
                    "linearization_descriptor_unit_invalid");
            }
            if (descriptor->reserved0 != 0u || descriptor->reserved_contract_flags != 0u) {
                return validation_error(
                    "native FEM linearization descriptor has non-zero reserved flags",
                    "linearization_descriptor_reserved_flags",
                    FULLMAG_FEM_MODAL_CERTIFICATE_BINDING_INVALID,
                    "",
                    "linearization_descriptor_reserved_flags");
            }
            constexpr std::uint32_t kKnownTermMask =
                FULLMAG_FEM_MODAL_LINEARIZATION_TERM_EXCHANGE |
                FULLMAG_FEM_MODAL_LINEARIZATION_TERM_FIELD |
                FULLMAG_FEM_MODAL_LINEARIZATION_TERM_ANISOTROPY |
                FULLMAG_FEM_MODAL_LINEARIZATION_TERM_DMI |
                FULLMAG_FEM_MODAL_LINEARIZATION_TERM_DEMAG |
                FULLMAG_FEM_MODAL_LINEARIZATION_TERM_SURFACE_ANISOTROPY |
                FULLMAG_FEM_MODAL_LINEARIZATION_TERM_IEC |
                FULLMAG_FEM_MODAL_LINEARIZATION_TERM_DAMPING;
            const std::uint32_t allowed_term_mask =
                kKnownTermMask |
                (mtj_extension != nullptr ? FULLMAG_FEM_MODAL_LINEARIZATION_MTJ_SURFACE_TERMS : 0u);
            if ((descriptor->term_presence_mask & ~allowed_term_mask) != 0u) {
                return validation_error(
                    "native FEM linearization descriptor has unknown term flags",
                    "linearization_descriptor_term_mask_invalid",
                    FULLMAG_FEM_MODAL_CERTIFICATE_BINDING_INVALID,
                    "",
                    "linearization_descriptor_term_mask_invalid");
            }
            if (descriptor->node_count == 0u || descriptor->node_count > 64ull * 1024ull * 1024ull ||
                descriptor->node_count > std::numeric_limits<std::uint64_t>::max() / 6ull ||
                descriptor->tangent_dof_count != descriptor->node_count * 2ull) {
                return validation_error(
                    "native FEM linearization descriptor has incompatible node or tangent dimensions",
                    "linearization_descriptor_dimension_mismatch",
                    FULLMAG_FEM_MODAL_CERTIFICATE_BINDING_INVALID,
                    "",
                    "linearization_descriptor_dimension_mismatch");
            }
            const std::uint64_t xyz_count = descriptor->node_count * 3ull;
            const std::uint64_t tangent_frame_count = descriptor->node_count * 6ull;
            const auto exact_array = [](const void *pointer,
                                        std::uint64_t count,
                                        std::uint64_t expected) {
                return pointer != nullptr && count == expected;
            };
            const auto optional_array = [](const void *pointer, std::uint64_t count) {
                return (count == 0u && pointer == nullptr) ||
                    (count != 0u && pointer != nullptr);
            };
            if (!exact_array(
                    descriptor->tangent_frame_xyz,
                    descriptor->tangent_frame_xyz_count,
                    tangent_frame_count) ||
                !exact_array(
                    descriptor->equilibrium_m0_xyz,
                    descriptor->equilibrium_m0_xyz_count,
                    xyz_count) ||
                !exact_array(
                    descriptor->effective_field_h_eff0_xyz,
                    descriptor->effective_field_h_eff0_xyz_count,
                    xyz_count) ||
                !exact_array(
                    descriptor->external_field_h_ext0_xyz,
                    descriptor->external_field_h_ext0_xyz_count,
                    xyz_count) ||
                !exact_array(
                    descriptor->alpha_per_node,
                    descriptor->alpha_per_node_count,
                    descriptor->node_count)) {
                return validation_error(
                    "native FEM linearization descriptor has incomplete state arrays",
                    "linearization_descriptor_state_arrays_invalid",
                    FULLMAG_FEM_MODAL_CERTIFICATE_BINDING_INVALID,
                    "",
                    "linearization_descriptor_state_arrays_invalid");
            }
            if (!optional_array(
                    descriptor->saturation_magnetisation_a_per_m,
                    descriptor->saturation_magnetisation_count) ||
                (descriptor->saturation_magnetisation_count != 0u &&
                 descriptor->saturation_magnetisation_count != descriptor->node_count) ||
                (!std::isfinite(descriptor->uniform_saturation_magnetisation_a_per_m) ||
                 (descriptor->saturation_magnetisation_count == 0u &&
                  descriptor->uniform_saturation_magnetisation_a_per_m <= 0.0))) {
                return validation_error(
                    "native FEM linearization descriptor has invalid saturation magnetisation data",
                    "linearization_descriptor_saturation_invalid",
                    FULLMAG_FEM_MODAL_CERTIFICATE_BINDING_INVALID,
                    "",
                    "linearization_descriptor_saturation_invalid");
            }

            constexpr std::size_t kV20PayloadSize =
                offsetof(FullmagFemModalSharedDomainPayload, interactions_extension) +
                sizeof(payload->interactions_extension);
            const FullmagFemModalInteractionsExtensionV1 *interactions_ext =
                (payload->struct_size >= kV20PayloadSize)
                    ? payload->interactions_extension
                    : nullptr;
            const bool has_interactions_extension = interactions_ext != nullptr;
            const bool ext_has_spatial_aex = has_interactions_extension &&
                interactions_ext->exchange_stiffness_per_node_j_per_m != nullptr &&
                interactions_ext->exchange_stiffness_per_node_count == descriptor->node_count;

            const bool has_anisotropy =
                (descriptor->term_presence_mask &
                 FULLMAG_FEM_MODAL_LINEARIZATION_TERM_ANISOTROPY) != 0u;
            if (has_anisotropy) {
                const bool has_legacy_uniaxial =
                    descriptor->uniaxial_axis_xyz != nullptr ||
                    descriptor->uniaxial_axis_xyz_count != 0u ||
                    descriptor->uniaxial_anisotropy_field_a_per_m != nullptr ||
                    descriptor->uniaxial_anisotropy_field_count != 0u;
                if ((!has_interactions_extension || has_legacy_uniaxial) &&
                    (!exact_array(
                         descriptor->uniaxial_axis_xyz,
                         descriptor->uniaxial_axis_xyz_count,
                         xyz_count) ||
                     descriptor->uniaxial_anisotropy_field_a_per_m == nullptr ||
                     (descriptor->uniaxial_anisotropy_field_count != 1u &&
                      descriptor->uniaxial_anisotropy_field_count != descriptor->node_count))) {
                    return validation_error(
                        "native FEM linearization descriptor has invalid anisotropy views",
                        "linearization_descriptor_anisotropy_invalid",
                        FULLMAG_FEM_MODAL_CERTIFICATE_BINDING_INVALID,
                        "",
                        "linearization_descriptor_anisotropy_invalid");
                }
            } else if (descriptor->uniaxial_axis_xyz != nullptr ||
                       descriptor->uniaxial_axis_xyz_count != 0u ||
                       descriptor->uniaxial_anisotropy_field_a_per_m != nullptr ||
                       descriptor->uniaxial_anisotropy_field_count != 0u) {
                return validation_error(
                    "native FEM linearization descriptor carries an unadvertised anisotropy view",
                    "linearization_descriptor_anisotropy_invalid",
                    FULLMAG_FEM_MODAL_CERTIFICATE_BINDING_INVALID,
                    "",
                    "linearization_descriptor_anisotropy_invalid");
            }

            const bool has_exchange =
                (descriptor->term_presence_mask &
                 FULLMAG_FEM_MODAL_LINEARIZATION_TERM_EXCHANGE) != 0u;
            if ((has_exchange && payload->exchange_material_view == nullptr && !ext_has_spatial_aex) ||
                (has_exchange && payload->exchange_material_view != nullptr &&
                 (descriptor->exchange_edges != nullptr || descriptor->exchange_edge_count != 0u)) ||
                (!has_exchange &&
                 (descriptor->exchange_edges != nullptr || descriptor->exchange_edge_count != 0u ||
                  payload->exchange_material_view != nullptr))) {
                return validation_error(
                    "native FEM linearization descriptor has invalid exchange views",
                    "linearization_descriptor_exchange_invalid",
                    FULLMAG_FEM_MODAL_CERTIFICATE_BINDING_INVALID,
                    "",
                    "linearization_descriptor_exchange_invalid");
            }

            const bool has_dmi =
                (descriptor->term_presence_mask & FULLMAG_FEM_MODAL_LINEARIZATION_TERM_DMI) != 0u;
            if (has_dmi) {
                const bool has_legacy_dmi =
                    descriptor->dmi_elements != nullptr || descriptor->dmi_element_count != 0u ||
                    descriptor->dmi_lumped_mass != nullptr ||
                    descriptor->dmi_lumped_mass_count != 0u;
                if (!has_interactions_extension || has_legacy_dmi) {
                    const bool dmi_ms_valid =
                        optional_array(descriptor->dmi_ms_field, descriptor->dmi_ms_field_count) &&
                        (descriptor->dmi_ms_field_count == 0u ||
                         descriptor->dmi_ms_field_count == descriptor->node_count);
                    if (descriptor->dmi_elements == nullptr || descriptor->dmi_element_count == 0u ||
                        descriptor->dmi_lumped_mass == nullptr ||
                        descriptor->dmi_lumped_mass_count == 0u || !dmi_ms_valid ||
                        (!std::isfinite(descriptor->dmi_uniform_ms) ||
                         (descriptor->dmi_ms_field_count == 0u && descriptor->dmi_uniform_ms <= 0.0))) {
                        return validation_error(
                            "native FEM linearization descriptor has invalid DMI views",
                            "linearization_descriptor_dmi_invalid",
                            FULLMAG_FEM_MODAL_CERTIFICATE_BINDING_INVALID,
                            "",
                            "linearization_descriptor_dmi_invalid");
                    }
                }
            } else if (descriptor->dmi_elements != nullptr || descriptor->dmi_element_count != 0u ||
                       descriptor->dmi_lumped_mass != nullptr ||
                       descriptor->dmi_lumped_mass_count != 0u ||
                       descriptor->dmi_ms_field != nullptr || descriptor->dmi_ms_field_count != 0u) {
                return validation_error(
                    "native FEM linearization descriptor carries an unadvertised DMI view",
                    "linearization_descriptor_dmi_invalid",
                    FULLMAG_FEM_MODAL_CERTIFICATE_BINDING_INVALID,
                    "",
                    "linearization_descriptor_dmi_invalid");
            }

            if (!descriptor_nonempty(descriptor->linearization_state_digest) ||
                !descriptor_sha256(descriptor->linearization_state_digest)) {
                return validation_error(
                    "native FEM linearization descriptor has an invalid state digest",
                    "linearization_descriptor_digest_invalid",
                    FULLMAG_FEM_MODAL_CERTIFICATE_BINDING_INVALID,
                    "",
                    "linearization_descriptor_digest_invalid");
            }
            if (!descriptor_nonempty(descriptor->equilibrium_digest) ||
                !descriptor_sha256(descriptor->equilibrium_digest) ||
                !descriptor_nonempty(descriptor->operator_input_digest) ||
                !descriptor_sha256(descriptor->operator_input_digest)) {
                return validation_error(
                    "native FEM linearization descriptor has invalid input digests",
                    "linearization_descriptor_digest_invalid",
                    FULLMAG_FEM_MODAL_CERTIFICATE_BINDING_INVALID,
                    "",
                    "linearization_descriptor_digest_invalid");
            }
            if (std::strcmp(
                    descriptor->linearization_state_digest,
                    payload->linearization_state_digest) != 0) {
                return validation_error(
                    "native FEM linearization descriptor does not match the accepted state digest",
                    "linearization_descriptor_state_digest_mismatch",
                    FULLMAG_FEM_MODAL_CERTIFICATE_BINDING_INVALID,
                    "",
                    "linearization_descriptor_state_digest_mismatch");
            }
            if (std::strcmp(descriptor->equilibrium_digest, payload->equilibrium_digest) != 0) {
                return validation_error(
                    "native FEM linearization descriptor does not match the accepted equilibrium digest",
                    "linearization_descriptor_equilibrium_digest_mismatch",
                    FULLMAG_FEM_MODAL_CERTIFICATE_BINDING_INVALID,
                    "",
                    "linearization_descriptor_equilibrium_digest_mismatch");
            }
            const auto validate_term_digest = [&](std::uint32_t term, const char *digest) {
                return (descriptor->term_presence_mask & term) == 0u ||
                    (descriptor_nonempty(digest) && descriptor_sha256(digest));
            };
            if (!validate_term_digest(
                    FULLMAG_FEM_MODAL_LINEARIZATION_TERM_EXCHANGE,
                    descriptor->exchange_term_digest) ||
                !validate_term_digest(
                    FULLMAG_FEM_MODAL_LINEARIZATION_TERM_FIELD,
                    descriptor->field_term_digest) ||
                !validate_term_digest(
                    FULLMAG_FEM_MODAL_LINEARIZATION_TERM_ANISOTROPY,
                    descriptor->anisotropy_term_digest) ||
                !validate_term_digest(
                    FULLMAG_FEM_MODAL_LINEARIZATION_TERM_DMI,
                    descriptor->dmi_term_digest) ||
                !validate_term_digest(
                    FULLMAG_FEM_MODAL_LINEARIZATION_TERM_DEMAG,
                    descriptor->demag_term_digest)) {
                return validation_error(
                    "native FEM linearization descriptor has an invalid term digest",
                    "linearization_descriptor_term_digest_invalid",
                    FULLMAG_FEM_MODAL_CERTIFICATE_BINDING_INVALID,
                    "",
                    "linearization_descriptor_term_digest_invalid");
            }
            if ((descriptor->term_presence_mask & FULLMAG_FEM_MODAL_LINEARIZATION_TERM_DEMAG) != 0u &&
                !descriptor_nonempty(descriptor->demag_provider_signature)) {
                return validation_error(
                    "native FEM linearization descriptor has no demag provider signature",
                    "linearization_descriptor_demag_provider_missing",
                    FULLMAG_FEM_MODAL_CERTIFICATE_BINDING_INVALID,
                    "",
                    "linearization_descriptor_demag_provider_missing");
            }
#if FULLMAG_HAS_MFEM_STACK
            char shared_descriptor_error[256]{};
            if (fullmag::fem::frequency_domain::validate_linearization_descriptor_contract(
                    *descriptor,
                    descriptor->node_count,
                    shared_descriptor_error,
                    has_interactions_extension) != fd::FrequencyDomainStatus::ok) {
                return validation_error(
                    "native FEM linearization descriptor failed the shared contract",
                    shared_descriptor_error[0] != '\0'
                        ? shared_descriptor_error
                        : "linearization_descriptor_contract_invalid",
                    FULLMAG_FEM_MODAL_CERTIFICATE_BINDING_INVALID,
                    "",
                    shared_descriptor_error[0] != '\0'
                        ? shared_descriptor_error
                        : "linearization_descriptor_contract_invalid");
            }
#endif
            if (mtj_extension != nullptr) {
                char mtj_err[256]{};
                const std::uint64_t mesh_node_count =
                    payload->mesh != nullptr ? (payload->mesh->nodes_xyz_len / 3u) : 0u;
                const std::uint64_t mesh_element_count =
                    payload->mesh != nullptr ? payload->mesh->cell_types_len : 0u;
                if (fullmag_fem_modal_mtj_extension_v1_validate(
                        mtj_extension,
                        descriptor->term_presence_mask,
                        mesh_node_count,
                        mesh_element_count,
                        mtj_err,
                        sizeof(mtj_err)) != FULLMAG_FEM_OK) {
                    return validation_error(
                        mtj_err[0] != '\0' ? mtj_err : "invalid MTJ modal extension",
                        "mtj_modal_extension_invalid",
                        FULLMAG_FEM_MODAL_CERTIFICATE_BINDING_INVALID,
                        "",
                        "mtj_modal_extension_invalid");
                }
            }
        }
        if (accepted_certificate_binding_status ==
            FULLMAG_FEM_MODAL_CERTIFICATE_BINDING_UNSPECIFIED) {
            return validation_error(
                "native FEM shared-domain payload has no canonical certificate binding verifier",
                "canonical_certificate_binding_unverifiable",
                FULLMAG_FEM_MODAL_CERTIFICATE_BINDING_UNVERIFIABLE,
                "",
                "canonical_certificate_binding_unverifiable");
        }
    }
    fd::ModalEigenRequest native_request{};
    /* Public v19 appends the accepted-equilibrium certificate after the frozen
       v18 descriptor/material prefix.  The boundary validates both but does
       not synthesize an A_qq matrix or solver policy from it.  Normalize both
       internal ABI discriminants explicitly; public v19 result/provenance
       remains intact at the C ABI boundary. */
    native_request.abi_version = fd::kFrequencyDomainAbiVersion;
    native_request.operator_request.abi_version = fd::kFrequencyDomainAbiVersion;
    native_request.operator_request.mesh_asset_id =
        request->operator_request.mesh_asset_id;
    native_request.operator_request.equilibrium_source_kind =
        request->operator_request.equilibrium_source_kind;
    native_request.operator_request.gamma_rad_s_T =
        request->operator_request.gamma_rad_s_T;
    native_request.operator_request.mu0_T_m_A =
        request->operator_request.mu0_T_m_A;
    native_request.operator_request.alpha = request->operator_request.alpha;
    native_request.operator_request.include_exchange =
        request->operator_request.include_exchange;
    native_request.operator_request.include_demag =
        request->operator_request.include_demag;
    native_request.operator_request.demag_realization =
        request->operator_request.demag_realization;
    native_request.operator_request.damping_policy =
        request->operator_request.damping_policy;
    native_request.operator_request.spin_wave_bc_kind =
        request->operator_request.spin_wave_bc_kind;
    native_request.operator_request.k_vector_rad_m =
        request->operator_request.k_vector_rad_m;
    native_request.operator_request.k_vector_len =
        request->operator_request.k_vector_len;
    native_request.operator_request.operator_diagnostics_json =
        request->operator_request.operator_diagnostics_json;
    native_request.requested_mode_count = request->requested_mode_count;
    native_request.target_kind = request->target_kind;
    native_request.target_frequency_hz = request->target_frequency_hz;
    native_request.frequency_min_hz = request->frequency_min_hz;
    native_request.frequency_max_hz = request->frequency_max_hz;
    native_request.residual_tolerance = request->residual_tolerance;
    native_request.max_outer_iterations = request->max_outer_iterations;
    native_request.max_linear_iterations = request->max_linear_iterations;
    native_request.output_directory = request->output_directory;
    native_request.write_partial_artifacts = request->write_partial_artifacts;
    native_request.completeness_policy = request->completeness_policy;
    native_request.eigensolver_family = request->eigensolver_family;
    native_request.cancel_user_data = request->cancel_user_data;
    native_request.cancel_requested = request->cancel_requested;
    native_request.progress_user_data = request->progress_user_data;
    native_request.progress_callback = request->progress_callback;
    native_request.tiny_validation_enabled = request->tiny_validation_enabled;
    native_request.tiny_validation_tangent_dof_count =
        request->tiny_validation_tangent_dof_count;
    native_request.tiny_validation_stiffness_matrix_row_major =
        request->tiny_validation_stiffness_matrix_row_major;
    native_request.tiny_validation_mass_matrix_row_major =
        request->tiny_validation_mass_matrix_row_major;
    native_request.tiny_validation_stiffness_diagonal =
        request->tiny_validation_stiffness_diagonal;
    native_request.tiny_validation_mass_diagonal =
        request->tiny_validation_mass_diagonal;
    native_request.mfem_operator_enabled = request->mfem_operator_enabled;
    native_request.mfem_tangent_dof_count = request->mfem_tangent_dof_count;
    native_request.mfem_stiffness_matrix_row_major =
        request->mfem_stiffness_matrix_row_major;
    native_request.mfem_gyrotropic_matrix_row_major =
        request->mfem_gyrotropic_matrix_row_major;
    native_request.mfem_mass_matrix_row_major =
        request->mfem_mass_matrix_row_major;
    native_request.mfem_linearized_pencil_dependency_digest =
        request->mfem_linearized_pencil_dependency_digest;
    native_request.mfem_linearized_pencil_gamma0_m_per_a_s =
        request->mfem_linearized_pencil_gamma0_m_per_a_s;
    native_request.mfem_sparse_operator_enabled =
        request->mfem_sparse_operator_enabled;
    native_request.mfem_sparse_stiffness_csr.row_count =
        request->mfem_sparse_stiffness_csr.row_count;
    native_request.mfem_sparse_stiffness_csr.column_count =
        request->mfem_sparse_stiffness_csr.column_count;
    native_request.mfem_sparse_stiffness_csr.row_offsets =
        request->mfem_sparse_stiffness_csr.row_offsets;
    native_request.mfem_sparse_stiffness_csr.row_offsets_len =
        request->mfem_sparse_stiffness_csr.row_offsets_len;
    native_request.mfem_sparse_stiffness_csr.column_indices =
        request->mfem_sparse_stiffness_csr.column_indices;
    native_request.mfem_sparse_stiffness_csr.column_indices_len =
        request->mfem_sparse_stiffness_csr.column_indices_len;
    native_request.mfem_sparse_stiffness_csr.values =
        request->mfem_sparse_stiffness_csr.values;
    native_request.mfem_sparse_stiffness_csr.values_len =
        request->mfem_sparse_stiffness_csr.values_len;
    native_request.mfem_sparse_gyrotropic_csr.row_count =
        request->mfem_sparse_gyrotropic_csr.row_count;
    native_request.mfem_sparse_gyrotropic_csr.column_count =
        request->mfem_sparse_gyrotropic_csr.column_count;
    native_request.mfem_sparse_gyrotropic_csr.row_offsets =
        request->mfem_sparse_gyrotropic_csr.row_offsets;
    native_request.mfem_sparse_gyrotropic_csr.row_offsets_len =
        request->mfem_sparse_gyrotropic_csr.row_offsets_len;
    native_request.mfem_sparse_gyrotropic_csr.column_indices =
        request->mfem_sparse_gyrotropic_csr.column_indices;
    native_request.mfem_sparse_gyrotropic_csr.column_indices_len =
        request->mfem_sparse_gyrotropic_csr.column_indices_len;
    native_request.mfem_sparse_gyrotropic_csr.values =
        request->mfem_sparse_gyrotropic_csr.values;
    native_request.mfem_sparse_gyrotropic_csr.values_len =
        request->mfem_sparse_gyrotropic_csr.values_len;
    native_request.mfem_sparse_mass_csr.row_count =
        request->mfem_sparse_mass_csr.row_count;
    native_request.mfem_sparse_mass_csr.column_count =
        request->mfem_sparse_mass_csr.column_count;
    native_request.mfem_sparse_mass_csr.row_offsets =
        request->mfem_sparse_mass_csr.row_offsets;
    native_request.mfem_sparse_mass_csr.row_offsets_len =
        request->mfem_sparse_mass_csr.row_offsets_len;
    native_request.mfem_sparse_mass_csr.column_indices =
        request->mfem_sparse_mass_csr.column_indices;
    native_request.mfem_sparse_mass_csr.column_indices_len =
        request->mfem_sparse_mass_csr.column_indices_len;
    native_request.mfem_sparse_mass_csr.values =
        request->mfem_sparse_mass_csr.values;
    native_request.mfem_sparse_mass_csr.values_len =
        request->mfem_sparse_mass_csr.values_len;
    std::vector<fd::FrequencyDomainFloquetPeriodicPair> modal_floquet_periodic_pairs;
    native_request.has_floquet_k_vector = request->has_floquet_k_vector != 0;
    native_request.floquet_k_vector_rad_per_m[0] =
        request->floquet_k_vector_rad_per_m[0];
    native_request.floquet_k_vector_rad_per_m[1] =
        request->floquet_k_vector_rad_per_m[1];
    native_request.floquet_k_vector_rad_per_m[2] =
        request->floquet_k_vector_rad_per_m[2];
    if (native_request.has_floquet_k_vector &&
        native_request.operator_request.k_vector_rad_m == nullptr) {
        native_request.operator_request.k_vector_rad_m =
            native_request.floquet_k_vector_rad_per_m;
        native_request.operator_request.k_vector_len = 3;
    }
    if (!from_abi_frequency_domain_phase_convention(
            request->phase_convention,
            &native_request.phase_convention)) {
        fd::FrequencyDomainContractResult invalid_phase{};
        invalid_phase.status = fd::FrequencyDomainStatus::validation_error;
        invalid_phase.error_message = "invalid frequency-domain phase convention";
        invalid_phase.diagnostics_json =
            "{\"schema_version\":\"frequency_domain_modal_diagnostics.v1\","
            "\"study_product\":\"modal_eigen\","
            "\"status\":\"validation_error\","
            "\"validation_error\":\"invalid frequency-domain phase convention\"}";
        return copy_frequency_domain_contract_result(
            invalid_phase);
    }
    native_request.floquet_periodic_pair_count =
        request->mfem_floquet_periodic_pair_count;
    if (request->mfem_floquet_periodic_pair_count > 0 &&
        request->mfem_floquet_periodic_pairs != nullptr) {
        modal_floquet_periodic_pairs.reserve(
            static_cast<std::size_t>(request->mfem_floquet_periodic_pair_count));
        for (std::uint64_t pair_index = 0;
             pair_index < request->mfem_floquet_periodic_pair_count;
             ++pair_index) {
            const fullmag_fem_frequency_domain_floquet_periodic_pair &source =
                request->mfem_floquet_periodic_pairs[pair_index];
            fd::FrequencyDomainFloquetPeriodicPair target{};
            target.pair_id = source.pair_id;
            target.node_a = source.node_a;
            target.node_b = source.node_b;
            target.has_translation = source.has_translation != 0;
            target.translation_m[0] = source.translation_m[0];
            target.translation_m[1] = source.translation_m[1];
            target.translation_m[2] = source.translation_m[2];
            target.has_phase = source.has_phase != 0;
            target.phase_rad = source.phase_rad;
            modal_floquet_periodic_pairs.push_back(target);
        }
        native_request.floquet_periodic_pairs =
            modal_floquet_periodic_pairs.data();
    }
    native_request.poisson_airbox_block_enabled =
        request->poisson_airbox_block_enabled;
    native_request.poisson_airbox_q_dof_count =
        request->poisson_airbox_q_dof_count;
    native_request.poisson_airbox_phi_dof_count =
        request->poisson_airbox_phi_dof_count;
    native_request.poisson_airbox_a_qq_csr.row_count =
        request->poisson_airbox_a_qq_csr.row_count;
    native_request.poisson_airbox_a_qq_csr.column_count =
        request->poisson_airbox_a_qq_csr.column_count;
    native_request.poisson_airbox_a_qq_csr.row_offsets =
        request->poisson_airbox_a_qq_csr.row_offsets;
    native_request.poisson_airbox_a_qq_csr.row_offsets_len =
        request->poisson_airbox_a_qq_csr.row_offsets_len;
    native_request.poisson_airbox_a_qq_csr.column_indices =
        request->poisson_airbox_a_qq_csr.column_indices;
    native_request.poisson_airbox_a_qq_csr.column_indices_len =
        request->poisson_airbox_a_qq_csr.column_indices_len;
    native_request.poisson_airbox_a_qq_csr.values =
        request->poisson_airbox_a_qq_csr.values;
    native_request.poisson_airbox_a_qq_csr.values_len =
        request->poisson_airbox_a_qq_csr.values_len;
    native_request.poisson_airbox_a_qphi_csr.row_count =
        request->poisson_airbox_a_qphi_csr.row_count;
    native_request.poisson_airbox_a_qphi_csr.column_count =
        request->poisson_airbox_a_qphi_csr.column_count;
    native_request.poisson_airbox_a_qphi_csr.row_offsets =
        request->poisson_airbox_a_qphi_csr.row_offsets;
    native_request.poisson_airbox_a_qphi_csr.row_offsets_len =
        request->poisson_airbox_a_qphi_csr.row_offsets_len;
    native_request.poisson_airbox_a_qphi_csr.column_indices =
        request->poisson_airbox_a_qphi_csr.column_indices;
    native_request.poisson_airbox_a_qphi_csr.column_indices_len =
        request->poisson_airbox_a_qphi_csr.column_indices_len;
    native_request.poisson_airbox_a_qphi_csr.values =
        request->poisson_airbox_a_qphi_csr.values;
    native_request.poisson_airbox_a_qphi_csr.values_len =
        request->poisson_airbox_a_qphi_csr.values_len;
    native_request.poisson_airbox_a_phiq_csr.row_count =
        request->poisson_airbox_a_phiq_csr.row_count;
    native_request.poisson_airbox_a_phiq_csr.column_count =
        request->poisson_airbox_a_phiq_csr.column_count;
    native_request.poisson_airbox_a_phiq_csr.row_offsets =
        request->poisson_airbox_a_phiq_csr.row_offsets;
    native_request.poisson_airbox_a_phiq_csr.row_offsets_len =
        request->poisson_airbox_a_phiq_csr.row_offsets_len;
    native_request.poisson_airbox_a_phiq_csr.column_indices =
        request->poisson_airbox_a_phiq_csr.column_indices;
    native_request.poisson_airbox_a_phiq_csr.column_indices_len =
        request->poisson_airbox_a_phiq_csr.column_indices_len;
    native_request.poisson_airbox_a_phiq_csr.values =
        request->poisson_airbox_a_phiq_csr.values;
    native_request.poisson_airbox_a_phiq_csr.values_len =
        request->poisson_airbox_a_phiq_csr.values_len;
    native_request.poisson_airbox_a_phiphi_csr.row_count =
        request->poisson_airbox_a_phiphi_csr.row_count;
    native_request.poisson_airbox_a_phiphi_csr.column_count =
        request->poisson_airbox_a_phiphi_csr.column_count;
    native_request.poisson_airbox_a_phiphi_csr.row_offsets =
        request->poisson_airbox_a_phiphi_csr.row_offsets;
    native_request.poisson_airbox_a_phiphi_csr.row_offsets_len =
        request->poisson_airbox_a_phiphi_csr.row_offsets_len;
    native_request.poisson_airbox_a_phiphi_csr.column_indices =
        request->poisson_airbox_a_phiphi_csr.column_indices;
    native_request.poisson_airbox_a_phiphi_csr.column_indices_len =
        request->poisson_airbox_a_phiphi_csr.column_indices_len;
    native_request.poisson_airbox_a_phiphi_csr.values =
        request->poisson_airbox_a_phiphi_csr.values;
    native_request.poisson_airbox_a_phiphi_csr.values_len =
        request->poisson_airbox_a_phiphi_csr.values_len;
    native_request.poisson_airbox_b_qq_csr.row_count =
        request->poisson_airbox_b_qq_csr.row_count;
    native_request.poisson_airbox_b_qq_csr.column_count =
        request->poisson_airbox_b_qq_csr.column_count;
    native_request.poisson_airbox_b_qq_csr.row_offsets =
        request->poisson_airbox_b_qq_csr.row_offsets;
    native_request.poisson_airbox_b_qq_csr.row_offsets_len =
        request->poisson_airbox_b_qq_csr.row_offsets_len;
    native_request.poisson_airbox_b_qq_csr.column_indices =
        request->poisson_airbox_b_qq_csr.column_indices;
    native_request.poisson_airbox_b_qq_csr.column_indices_len =
        request->poisson_airbox_b_qq_csr.column_indices_len;
    native_request.poisson_airbox_b_qq_csr.values =
        request->poisson_airbox_b_qq_csr.values;
    native_request.poisson_airbox_b_qq_csr.values_len =
        request->poisson_airbox_b_qq_csr.values_len;
    native_request.poisson_airbox_phi_mean_weights =
        request->poisson_airbox_phi_mean_weights;
    native_request.poisson_airbox_phi_mean_weights_count =
        request->poisson_airbox_phi_mean_weights_count;
    native_request.poisson_airbox_target_frequency_hz =
        request->poisson_airbox_target_frequency_hz;
    native_request.poisson_airbox_expected_reference_frequency_hz =
        request->poisson_airbox_expected_reference_frequency_hz;
    native_request.poisson_airbox_periodic_mesh_certificate_schema =
        request->poisson_airbox_periodic_mesh_certificate_schema;
    native_request.poisson_airbox_magnetic_pair_count =
        request->poisson_airbox_magnetic_pair_count;
    native_request.poisson_airbox_airbox_pair_count =
        request->poisson_airbox_airbox_pair_count;
    native_request.poisson_airbox_shift_invert_action_enabled =
        request->poisson_airbox_shift_invert_action_enabled;
    native_request.poisson_airbox_shift_invert_action_device =
        request->poisson_airbox_shift_invert_action_device;
    native_request.poisson_airbox_shift_sigma_real =
        request->poisson_airbox_shift_sigma_real;
    native_request.poisson_airbox_shift_sigma_imag =
        request->poisson_airbox_shift_sigma_imag;
    native_request.poisson_airbox_shift_action_vector_real =
        request->poisson_airbox_shift_action_vector_real;
    native_request.poisson_airbox_shift_action_vector_imag =
        request->poisson_airbox_shift_action_vector_imag;
    native_request.poisson_airbox_shift_action_vector_count =
        request->poisson_airbox_shift_action_vector_count;
    native_request.poisson_airbox_outer_boundary_kind =
        request->poisson_airbox_outer_boundary_kind;
    native_request.poisson_airbox_robin_beta =
        request->poisson_airbox_robin_beta;
    native_request.poisson_airbox_gauge_policy =
        request->poisson_airbox_gauge_policy;
    native_request.poisson_airbox_gauge_reason =
        request->poisson_airbox_gauge_reason;
    native_request.poisson_airbox_assembly_kind =
        request->poisson_airbox_assembly_kind;
    native_request.dynamic_demag_k_tangent_matrix_row_major =
        request->dynamic_demag_k_tangent_matrix_row_major;
    native_request.dynamic_demag_k_tangent_matrix_value_count =
        request->dynamic_demag_k_tangent_matrix_value_count;
    if (has_modal_v15_tail) {
        native_request.struct_size = request->struct_size;
        switch (request->execution_target) {
        case FULLMAG_FEM_MODAL_EXECUTION_AUTO:
            native_request.execution_target = fd::ModalExecutionTarget::auto_select;
            break;
        case FULLMAG_FEM_MODAL_EXECUTION_PRODUCTION_CPU:
            native_request.execution_target = fd::ModalExecutionTarget::production_cpu;
            break;
        case FULLMAG_FEM_MODAL_EXECUTION_PRODUCTION_GPU:
            native_request.execution_target = fd::ModalExecutionTarget::production_gpu;
            break;
        default: {
            return validation_error(
                "native FEM modal_eigen request uses an unknown execution target",
                "unknown_execution_target");
        }
        }
        switch (request->scalar_representation) {
        case FULLMAG_FEM_MODAL_SCALAR_REAL_SPLIT:
            native_request.scalar_representation =
                fd::ModalScalarRepresentation::real_split;
            break;
        case FULLMAG_FEM_MODAL_SCALAR_COMPLEX_DOUBLE:
            native_request.scalar_representation =
                fd::ModalScalarRepresentation::complex_double;
            break;
        default: {
            return validation_error(
                "native FEM modal_eigen request uses an unknown scalar representation",
                "unknown_scalar_representation");
        }
        }
        switch (request->result_field_representation) {
        case FULLMAG_FEM_MODAL_RESULT_TANGENT_Q:
            native_request.result_field_representation =
                fd::ModalResultFieldRepresentation::tangent_q;
            break;
        case FULLMAG_FEM_MODAL_RESULT_CARTESIAN_DELTA_M:
            native_request.result_field_representation =
                fd::ModalResultFieldRepresentation::cartesian_delta_m;
            break;
        case FULLMAG_FEM_MODAL_RESULT_TANGENT_Q_AND_CARTESIAN_DELTA_M:
            native_request.result_field_representation =
                fd::ModalResultFieldRepresentation::tangent_q_and_cartesian_delta_m;
            break;
        default: {
            return validation_error(
                "native FEM modal_eigen request uses an unknown result field representation",
                "unknown_result_field_representation");
        }
        }
        switch (request->spectral_transform_kind) {
        case FULLMAG_FEM_MODAL_SPECTRAL_TRANSFORM_AUTO:
            native_request.spectral_transform_kind =
                fd::ModalSpectralTransformKind::auto_select;
            break;
        case FULLMAG_FEM_MODAL_SPECTRAL_TRANSFORM_SHIFT_INVERT:
            native_request.spectral_transform_kind =
                fd::ModalSpectralTransformKind::shift_invert;
            break;
        default:
            return validation_error(
                "native FEM modal_eigen request uses an unknown spectral transform kind",
                "unknown_spectral_transform_kind");
        }
    }
    if (has_shared_payload_tail && request->shared_domain_payload != nullptr) {
        native_request.poisson_airbox_shared_domain_enabled = 1;
        native_request.poisson_airbox_shared_domain_payload =
            request->shared_domain_payload;
        native_request.mtj_extension = mtj_extension;
    } else if (mtj_extension != nullptr) {
        return validation_error(
            "MTJ modal extension requires a shared-domain payload",
            "mtj_modal_extension_requires_shared_domain_payload");
    }
    if (native_request.execution_target == fd::ModalExecutionTarget::production_gpu &&
        !caller_supports_v20) {
        return validation_error(
            "strict production GPU requires the caller-sized result v20 attestation ABI",
            "k0_poisson_airbox_gpu_attestation_abi_required");
    }

    constexpr std::size_t kModalTinyMassMatrixPointerEnd =
        offsetof(FullmagFemModalEigenRequest, tiny_validation_mass_matrix_row_major) +
        sizeof(request->tiny_validation_mass_matrix_row_major);
    const bool tiny_mass_matrix_pointer_layout_valid =
        known_modal_abi &&
        request->abi_version >= FULLMAG_FEM_FREQUENCY_DOMAIN_V15_ABI_VERSION &&
        request->struct_size >= kModalTinyMassMatrixPointerEnd;
    const bool tiny_mass_matrix_boundary_layout_valid =
        tiny_mass_matrix_pointer_layout_valid &&
        native_request.tiny_validation_enabled != 0 &&
        native_request.tiny_validation_tangent_dof_count == 2 &&
        (native_request.tiny_validation_stiffness_matrix_row_major != nullptr ||
         native_request.tiny_validation_stiffness_diagonal != nullptr) &&
        request->tiny_validation_mass_matrix_row_major != nullptr &&
        native_request.tiny_validation_mass_matrix_row_major != nullptr;
    const bool tiny_mass_matrix_pointer_matches_native =
        tiny_mass_matrix_boundary_layout_valid &&
        request->tiny_validation_mass_matrix_row_major ==
            native_request.tiny_validation_mass_matrix_row_major;

    fd::FrequencyDomainContractResult native_result =
        fd::solve_modal_eigen_contract(native_request);
    if (tiny_mass_matrix_boundary_layout_valid &&
        native_result.status == fd::FrequencyDomainStatus::solve_error &&
        native_result.error_message ==
            "modal tiny validation gyrotropic mass matrix is singular") {
        double public_tiny_mass_matrix_snapshot[4]{};
        double native_tiny_mass_matrix_snapshot[4]{};
        if (tiny_mass_matrix_pointer_matches_native) {
            for (std::size_t index = 0; index < 4; ++index) {
                public_tiny_mass_matrix_snapshot[index] =
                    request->tiny_validation_mass_matrix_row_major[index];
                native_tiny_mass_matrix_snapshot[index] =
                    native_request.tiny_validation_mass_matrix_row_major[index];
            }
        }
        const auto json_number = [](double value) {
            if (!std::isfinite(value)) {
                return std::string("null");
            }
            char buffer[64]{};
            const int written = std::snprintf(buffer, sizeof(buffer), "%.17g", value);
            if (written <= 0 || static_cast<std::size_t>(written) >= sizeof(buffer)) {
                return std::string("null");
            }
            return std::string(buffer);
        };
        std::string boundary_field =
            "\"tiny_validation_cabi_boundary\":{"
            "\"public_abi_version\":" +
            std::to_string(request->abi_version) +
            ",\"public_struct_size\":" + std::to_string(request->struct_size) +
            ",\"public_request_sizeof\":" +
            std::to_string(sizeof(FullmagFemModalEigenRequest)) +
            ",\"public_mass_pointer_offset\":" +
            std::to_string(offsetof(
                FullmagFemModalEigenRequest,
                tiny_validation_mass_matrix_row_major)) +
            ",\"public_mass_pointer_size\":" +
            std::to_string(sizeof(request->tiny_validation_mass_matrix_row_major)) +
            ",\"public_mass_pointer_matches_native\":" +
            std::string(tiny_mass_matrix_pointer_matches_native ? "true" : "false") +
            ",\"native_abi_version\":" +
            std::to_string(native_request.abi_version) +
            ",\"native_struct_size\":" + std::to_string(native_request.struct_size) +
            ",\"native_request_sizeof\":" +
            std::to_string(sizeof(fd::ModalEigenRequest));
        boundary_field += ",\"public_mass_matrix_row_major\":";
        if (tiny_mass_matrix_pointer_matches_native) {
            boundary_field += "[" +
                json_number(public_tiny_mass_matrix_snapshot[0]) + "," +
                json_number(public_tiny_mass_matrix_snapshot[1]) + "," +
                json_number(public_tiny_mass_matrix_snapshot[2]) + "," +
                json_number(public_tiny_mass_matrix_snapshot[3]) +
                "],\"native_mass_matrix_row_major\":[";
            boundary_field +=
                json_number(native_tiny_mass_matrix_snapshot[0]) + "," +
                json_number(native_tiny_mass_matrix_snapshot[1]) + "," +
                json_number(native_tiny_mass_matrix_snapshot[2]) + "," +
                json_number(native_tiny_mass_matrix_snapshot[3]) + "]}";
        } else {
            boundary_field += "null,\"native_mass_matrix_row_major\":null}";
        }
        std::string &diagnostics = native_result.diagnostics_json;
        if (!diagnostics.empty() && diagnostics.back() == '}') {
            diagnostics.pop_back();
            if (diagnostics.size() > 1) {
                diagnostics.push_back(',');
            }
            diagnostics += boundary_field;
            diagnostics.push_back('}');
        }
    }
    if (accepted_certificate_binding_status !=
        FULLMAG_FEM_MODAL_CERTIFICATE_BINDING_UNSPECIFIED) {
        native_result.certificate_binding.status = accepted_certificate_binding_status;
        native_result.certificate_binding.canonical_preimage_sha256 =
            accepted_certificate_binding_digest;
        native_result.certificate_binding.reason = accepted_certificate_binding_reason;
    }
    if (out_gpu_attestation != nullptr) {
        *out_gpu_attestation = native_result.modal_gpu_attestation;
    }
    return copy_frequency_domain_contract_result(native_result);
}

FullmagFemFrequencyDomainResult fullmag_fem_modal_eigen_solve(
    const FullmagFemModalEigenRequest *request
)
{
    return fullmag_fem_modal_eigen_solve_impl(request, false, nullptr);
}

FullmagFemFrequencyDomainResult fullmag_fem_modal_eigen_solve_with_mtj_extension(
    const FullmagFemModalEigenRequest *request,
    const FullmagFemModalMtjExtensionV1 *mtj_extension
)
{
    return fullmag_fem_modal_eigen_solve_impl(request, false, nullptr, mtj_extension);
}

int fullmag_fem_modal_gpu_path_cache_begin_v1(void)
{
#if FULLMAG_HAS_MFEM_STACK && FULLMAG_HAS_CUDA_RUNTIME && FULLMAG_FEM_WITH_SLEPC && FULLMAG_FEM_CUDSS_SHIFT_ENABLED
    return fullmag::fem::frequency_domain::begin_modal_gpu_path_cache()
        ? FULLMAG_FEM_OK : FULLMAG_FEM_ERR_INVALID;
#else
    return FULLMAG_FEM_ERR_UNAVAILABLE;
#endif
}

void fullmag_fem_modal_gpu_path_cache_end_v1(void)
{
#if FULLMAG_HAS_MFEM_STACK && FULLMAG_HAS_CUDA_RUNTIME && FULLMAG_FEM_WITH_SLEPC && FULLMAG_FEM_CUDSS_SHIFT_ENABLED
    fullmag::fem::frequency_domain::end_modal_gpu_path_cache();
#endif
}

int fullmag_fem_modal_eigen_solve_v20_with_runtime_scope(
    const FullmagFemModalEigenRequest *request,
    FullmagFemFrequencyDomainResultV20 *out_result,
    const std::uint8_t *runtime_manifest_sha256,
    const std::uint8_t *stage_session_sha256
)
{
    return fullmag_fem_modal_eigen_solve_v20_with_mtj_extension_and_scope(
        request,
        nullptr,
        out_result,
        runtime_manifest_sha256,
        stage_session_sha256);
}

int fullmag_fem_modal_eigen_solve_v20_with_mtj_extension_and_scope(
    const FullmagFemModalEigenRequest *request,
    const FullmagFemModalMtjExtensionV1 *mtj_extension,
    FullmagFemFrequencyDomainResultV20 *out_result,
    const std::uint8_t *runtime_manifest_sha256,
    const std::uint8_t *stage_session_sha256
)
{
    if (out_result == nullptr ||
        out_result->abi_version != FULLMAG_FEM_FREQUENCY_DOMAIN_RESULT_V20_ABI_VERSION ||
        out_result->struct_size < sizeof(FullmagFemFrequencyDomainResultV20)) {
        return FULLMAG_FEM_ERR_INVALID;
    }

    const std::uint32_t caller_abi_version = out_result->abi_version;
    const std::uint32_t caller_struct_size = out_result->struct_size;
    out_result->gpu_attestation = nullptr;
    fullmag::fem::frequency_domain::ModalGpuExecutionAttestation gpu_snapshot{};
    std::uint64_t native_scope_token = 0u;
    bool native_scope_started = false;
    bool native_result_initialized = false;
    const bool gpu_requested = request != nullptr &&
        request->struct_size >=
            offsetof(FullmagFemModalEigenRequest, execution_target) +
                sizeof(request->execution_target) &&
        request->execution_target == FULLMAG_FEM_MODAL_EXECUTION_PRODUCTION_GPU;
    try {
#if defined(FULLMAG_HAS_MFEM_STACK) && FULLMAG_HAS_MFEM_STACK && \
    defined(FULLMAG_HAS_CUDA_RUNTIME) && FULLMAG_HAS_CUDA_RUNTIME && \
    defined(FULLMAG_FEM_WITH_SLEPC) && FULLMAG_FEM_WITH_SLEPC
        if (gpu_requested && stage_session_sha256 != nullptr) {
            native_scope_started =
                fullmag::fem::frequency_domain::begin_modal_gpu_native_scope_v1(
                    stage_session_sha256,
                    &native_scope_token);
        }
#endif
        out_result->scientific_result_v18 =
            fullmag_fem_modal_eigen_solve_impl(request, true, &gpu_snapshot, mtj_extension);
        native_result_initialized = true;
        if (runtime_manifest_sha256 != nullptr) {
            bool any_nonzero = false;
            for (std::size_t index = 0u; index < 32u; ++index) {
                any_nonzero = any_nonzero || runtime_manifest_sha256[index] != 0u;
            }
            if (any_nonzero) {
                std::memcpy(
                    gpu_snapshot.runtime_manifest_sha256.data(),
                    runtime_manifest_sha256,
                    gpu_snapshot.runtime_manifest_sha256.size());
            }
        }
#if defined(FULLMAG_HAS_MFEM_STACK) && FULLMAG_HAS_MFEM_STACK && \
    defined(FULLMAG_HAS_CUDA_RUNTIME) && FULLMAG_HAS_CUDA_RUNTIME && \
    defined(FULLMAG_FEM_WITH_SLEPC) && FULLMAG_FEM_WITH_SLEPC
        if (gpu_requested) {
            gpu_snapshot.session_context_sha256 = {};
            gpu_snapshot.operator_key_sha256 = {};
            gpu_snapshot.target_key_sha256 = {};
            gpu_snapshot.operator_state_generation = 0u;
            gpu_snapshot.target_state_generation = 0u;
            gpu_snapshot.operator_reuse_count = 0u;
            gpu_snapshot.target_rebuild_count = 0u;
        }
        fullmag::fem::frequency_domain::ModalGpuNativeScopeReportV1 native_scope_report{};
        if (native_scope_started) {
            const bool native_scope_finished =
                fullmag::fem::frequency_domain::finish_modal_gpu_native_scope_v1(
                    native_scope_token,
                    &native_scope_report);
            native_scope_started = false;
            gpu_snapshot.native_scope_completed = native_scope_report.scope_completed;
            gpu_snapshot.native_scope_gpu_context_acquired =
                native_scope_report.gpu_context_acquired;
            gpu_snapshot.native_scope_operator_identity_consistent =
                native_scope_report.operator_identity_consistent;
            gpu_snapshot.native_scope_resources_released =
                native_scope_report.resources_released;
            gpu_snapshot.native_scope_subsolve_count =
                native_scope_report.subsolve_count;
            if (native_scope_report.gpu_context_acquired &&
                native_scope_report.resources_released) {
                gpu_snapshot.session_context_sha256 =
                    native_scope_report.session_context_sha256;
                gpu_snapshot.operator_key_sha256 =
                    native_scope_report.operator_key_sha256;
                gpu_snapshot.target_key_sha256 =
                    native_scope_report.target_key_sha256;
                gpu_snapshot.operator_state_generation =
                    native_scope_report.operator_state_generation;
                gpu_snapshot.target_state_generation =
                    native_scope_report.target_state_generation;
                gpu_snapshot.operator_reuse_count =
                    native_scope_report.operator_reuse_count;
                gpu_snapshot.target_rebuild_count =
                    native_scope_report.target_rebuild_count;
            }
            if (!native_scope_finished) {
                gpu_snapshot.measurement_unavailable_reason =
                    "native_gpu_stage_scope_cleanup_failed";
            } else if (!native_scope_report.gpu_context_acquired) {
                gpu_snapshot.measurement_unavailable_reason =
                    "native_gpu_stage_scope_context_not_acquired";
            } else if (!native_scope_report.operator_identity_consistent) {
                gpu_snapshot.measurement_unavailable_reason =
                    "native_gpu_stage_scope_operator_identity_mismatch";
            } else if (std::all_of(
                           native_scope_report.target_key_sha256.begin(),
                           native_scope_report.target_key_sha256.end(),
                           [](std::uint8_t value) { return value == 0u; })) {
                gpu_snapshot.measurement_unavailable_reason =
                    "native_gpu_stage_scope_target_schedule_unavailable";
            }
        } else if (gpu_requested && stage_session_sha256 != nullptr) {
            gpu_snapshot.measurement_unavailable_reason =
                "native_gpu_stage_scope_start_failed";
        } else if (gpu_requested) {
            gpu_snapshot.measurement_unavailable_reason =
                "native_gpu_stage_scope_binding_unavailable";
        }
#else
        if (gpu_requested) {
            gpu_snapshot.measurement_unavailable_reason =
                "native_gpu_stage_scope_unavailable_in_this_build";
        }
#endif
        if (!gpu_requested) {
            out_result->gpu_attestation = nullptr;
            out_result->abi_version = caller_abi_version;
            out_result->struct_size = caller_struct_size;
            return FULLMAG_FEM_OK;
        }
        out_result->gpu_attestation = new (std::nothrow) FullmagFemModalGpuAttestationV1{};
        if (out_result->gpu_attestation == nullptr) {
            fullmag_fem_frequency_domain_result_destroy(&out_result->scientific_result_v18);
            out_result->abi_version = caller_abi_version;
            out_result->struct_size = caller_struct_size;
            return FULLMAG_FEM_ERR_INTERNAL;
        }
        out_result->gpu_attestation->abi_version =
            FULLMAG_FEM_MODAL_GPU_ATTESTATION_V1_ABI_VERSION;
        out_result->gpu_attestation->struct_size = sizeof(FullmagFemModalGpuAttestationV1);
        const auto copy_sha256_hex = [](
            std::string_view value,
            std::uint8_t *destination) noexcept {
            if (destination == nullptr) {
                return false;
            }
            std::size_t first = 0u;
            if (value.size() == 71u && value.substr(0u, 7u) == "sha256:") {
                first = 7u;
            } else if (value.size() != 64u) {
                return false;
            }
            const auto nibble = [](char character) noexcept -> int {
                if (character >= '0' && character <= '9') return character - '0';
                if (character >= 'a' && character <= 'f') return character - 'a' + 10;
                if (character >= 'A' && character <= 'F') return character - 'A' + 10;
                return -1;
            };
            for (std::size_t index = 0u; index < 32u; ++index) {
                const int high = nibble(value[first + 2u * index]);
                const int low = nibble(value[first + 2u * index + 1u]);
                if (high < 0 || low < 0) {
                    std::memset(destination, 0, 32u);
                    return false;
                }
                destination[index] = static_cast<std::uint8_t>((high << 4) | low);
            }
            return true;
        };
        const auto digest_builder_to_bytes = [&](const auto &builder,
                                                   std::uint8_t *destination) {
            const std::string hex = builder.sha256_hex();
            return copy_sha256_hex(hex, destination);
        };
        const auto add_optional_text = [](auto &builder,
                                          const char *name,
                                          const char *value) {
            builder.add_string(name, value != nullptr ? value : "");
        };
        const char *source_snapshot =
            fullmag::fem::runtime_source_snapshot_sha256();
        if (source_snapshot != nullptr) {
            (void)copy_sha256_hex(
                source_snapshot,
                gpu_snapshot.source_snapshot_sha256.data());
        }
        if (!gpu_snapshot.boundary_gauge_digest.empty()) {
            (void)copy_sha256_hex(
                gpu_snapshot.boundary_gauge_digest,
                gpu_snapshot.boundary_sha256.data());
        }

        constexpr std::size_t kRequestSharedPayloadEnd =
            offsetof(FullmagFemModalEigenRequest, shared_domain_payload) +
            sizeof(((FullmagFemModalEigenRequest *)nullptr)->shared_domain_payload);
        constexpr std::size_t kPayloadV19AcceptanceEnd =
            offsetof(FullmagFemModalSharedDomainPayload, acceptance_certificate_sha256) +
            sizeof(((FullmagFemModalSharedDomainPayload *)nullptr)->acceptance_certificate_sha256);
        if (out_result->scientific_result_v18.status == FULLMAG_FEM_FD_OK &&
            request != nullptr && request->struct_size >= kRequestSharedPayloadEnd &&
            request->shared_domain_payload != nullptr) {
            const FullmagFemModalSharedDomainPayload &payload =
                *request->shared_domain_payload;
            if (payload.abi_version >= FULLMAG_FEM_FREQUENCY_DOMAIN_ABI_VERSION &&
                payload.struct_size >= kPayloadV19AcceptanceEnd &&
                payload.linearization_descriptor != nullptr &&
                payload.exchange_material_view != nullptr) {
                (void)copy_sha256_hex(
                    payload.mesh_certificate_map_binding_digest != nullptr
                        ? payload.mesh_certificate_map_binding_digest
                        : "",
                    gpu_snapshot.mesh_identity_sha256.data());
                (void)copy_sha256_hex(
                    payload.equilibrium_digest != nullptr ? payload.equilibrium_digest : "",
                    gpu_snapshot.equilibrium_sha256.data());
                (void)copy_sha256_hex(
                    payload.mesh_certificate_digest != nullptr
                        ? payload.mesh_certificate_digest
                        : "",
                    gpu_snapshot.certificate_sha256.data());
                (void)copy_sha256_hex(
                    payload.linearization_state_digest != nullptr
                        ? payload.linearization_state_digest
                        : "",
                    gpu_snapshot.linearization_sha256.data());
                (void)copy_sha256_hex(
                    payload.boundary_gauge_digest != nullptr
                        ? payload.boundary_gauge_digest
                        : "",
                    gpu_snapshot.boundary_sha256.data());

                const FullmagFemModalLinearizationDescriptor &linearization =
                    *payload.linearization_descriptor;
                const FullmagFemModalExchangeMaterialView &material =
                    *payload.exchange_material_view;
                fullmag::fem::frequency_domain::CanonicalDigestBuilder terms_digest(
                    "modal_gpu_operator_terms_identity.v1");
                terms_digest.add_u64("term_presence_mask", linearization.term_presence_mask);
                add_optional_text(terms_digest, "exchange_term_digest", linearization.exchange_term_digest);
                add_optional_text(terms_digest, "field_term_digest", linearization.field_term_digest);
                add_optional_text(terms_digest, "anisotropy_term_digest", linearization.anisotropy_term_digest);
                add_optional_text(terms_digest, "dmi_term_digest", linearization.dmi_term_digest);
                add_optional_text(terms_digest, "demag_term_digest", linearization.demag_term_digest);
                add_optional_text(terms_digest, "operator_input_digest", linearization.operator_input_digest);
                add_optional_text(terms_digest, "demag_provider_signature", linearization.demag_provider_signature);
                if (mtj_extension != nullptr) {
                    terms_digest.add_u64("mtj_flags", mtj_extension->mtj_flags);
                    add_optional_text(terms_digest, "mtj_extension_digest", mtj_extension->mtj_extension_digest);
                }
                (void)digest_builder_to_bytes(
                    terms_digest,
                    gpu_snapshot.operator_terms_sha256.data());

                fullmag::fem::frequency_domain::CanonicalDigestBuilder physics_digest(
                    "modal_gpu_physics_identity.v1");
                add_optional_text(physics_digest, "physics_snapshot_id", payload.physics_snapshot_id);
                add_optional_text(physics_digest, "demag_model", payload.demag_model);
                physics_digest.add_u64("term_presence_mask", linearization.term_presence_mask);
                add_optional_text(physics_digest, "operator_input_digest", linearization.operator_input_digest);
                add_optional_text(physics_digest, "demag_provider_signature", linearization.demag_provider_signature);
                if (mtj_extension != nullptr) {
                    physics_digest.add_u64("mtj_flags", mtj_extension->mtj_flags);
                    add_optional_text(physics_digest, "mtj_extension_digest", mtj_extension->mtj_extension_digest);
                }
                (void)digest_builder_to_bytes(
                    physics_digest,
                    gpu_snapshot.physics_sha256.data());

                fullmag::fem::frequency_domain::CanonicalDigestBuilder material_digest(
                    "modal_gpu_material_identity.v1");
                add_optional_text(material_digest, "material_snapshot_id", payload.material_snapshot_id);
                add_optional_text(material_digest, "material_schema", material.schema_version);
                material_digest.add_u64("material_kind", material.material_kind);
                material_digest.add_double(
                    "exchange_stiffness_j_per_m",
                    material.exchange_stiffness_j_per_m);
                material_digest.add_double(
                    "uniform_saturation_magnetisation_a_per_m",
                    payload.uniform_saturation_magnetisation_a_per_m);
                material_digest.add_u64(
                    "saturation_magnetisation_count",
                    payload.saturation_magnetisation_count);
                if (payload.saturation_magnetisation_a_per_m != nullptr) {
                    for (std::uint64_t index = 0u;
                         index < payload.saturation_magnetisation_count;
                         ++index) {
                        material_digest.add_double(
                            "saturation_magnetisation_a_per_m",
                            payload.saturation_magnetisation_a_per_m[index]);
                    }
                }
                if (mtj_extension != nullptr && mtj_extension->dg0_materials != nullptr) {
                    material_digest.add_u64("dg0_element_count", mtj_extension->dg0_materials->element_count);
                    add_optional_text(material_digest, "mtj_extension_digest", mtj_extension->mtj_extension_digest);
                }
                (void)digest_builder_to_bytes(
                    material_digest,
                    gpu_snapshot.material_sha256.data());

                fullmag::fem::frequency_domain::CanonicalDigestBuilder gauge_digest(
                    "modal_gpu_boundary_gauge_identity.v1");
                add_optional_text(gauge_digest, "boundary_kind", payload.boundary_kind);
                add_optional_text(
                    gauge_digest,
                    "outer_boundary_kind",
                    request->poisson_airbox_outer_boundary_kind);
                add_optional_text(gauge_digest, "gauge_policy", request->poisson_airbox_gauge_policy);
                add_optional_text(gauge_digest, "gauge_reason", request->poisson_airbox_gauge_reason);
                gauge_digest.add_double("robin_beta", payload.robin_beta);
                gauge_digest.add_u64("boundary_marker", payload.boundary_marker);
                (void)digest_builder_to_bytes(
                    gauge_digest,
                    gpu_snapshot.gauge_sha256.data());

                fullmag::fem::frequency_domain::CanonicalDigestBuilder solver_policy_digest(
                    "modal_gpu_requested_solver_policy.v1");
                add_optional_text(
                    solver_policy_digest,
                    "target_kind",
                    request->target_kind);
                solver_policy_digest.add_double(
                    "target_frequency_hz",
                    request->target_frequency_hz);
                solver_policy_digest.add_double(
                    "frequency_min_hz",
                    request->frequency_min_hz);
                solver_policy_digest.add_double(
                    "frequency_max_hz",
                    request->frequency_max_hz);
                solver_policy_digest.add_double(
                    "residual_tolerance",
                    request->residual_tolerance);
                solver_policy_digest.add_u64(
                    "requested_mode_count",
                    static_cast<std::uint64_t>(std::max(request->requested_mode_count, 0)));
                solver_policy_digest.add_u64(
                    "max_outer_iterations",
                    static_cast<std::uint64_t>(std::max(request->max_outer_iterations, 0)));
                solver_policy_digest.add_u64(
                    "max_linear_iterations",
                    static_cast<std::uint64_t>(std::max(request->max_linear_iterations, 0)));
                solver_policy_digest.add_u64(
                    "spectral_transform_kind",
                    static_cast<std::uint64_t>(request->spectral_transform_kind));
                solver_policy_digest.add_u64(
                    "eigensolver_family",
                    static_cast<std::uint64_t>(request->eigensolver_family));
                solver_policy_digest.add_u64(
                    "completeness_policy",
                    static_cast<std::uint64_t>(request->completeness_policy));
                add_optional_text(
                    solver_policy_digest,
                    "demag_kind",
                    payload.demag_model);
                solver_policy_digest.add_u64(
                    "magnetic_pair_count",
                    payload.magnetic_pair_count);
                solver_policy_digest.add_u64(
                    "airbox_pair_count",
                    payload.airbox_pair_count);
                (void)digest_builder_to_bytes(
                    solver_policy_digest,
                    gpu_snapshot.solver_policy_sha256.data());

                fullmag::fem::frequency_domain::CanonicalDigestBuilder certificate_digest(
                    "modal_gpu_certificate_identity.v1");
                add_optional_text(
                    certificate_digest,
                    "mesh_certificate_digest",
                    payload.mesh_certificate_digest);
                add_optional_text(
                    certificate_digest,
                    "acceptance_certificate_sha256",
                    payload.acceptance_certificate_sha256);
                add_optional_text(
                    certificate_digest,
                    "certificate_binding_v6_digest",
                    payload.canonical_preimage_sha256);
                (void)digest_builder_to_bytes(
                    certificate_digest,
                    gpu_snapshot.certificate_sha256.data());
            }
        }

        // Both augmented cuDSS adapters supply typed native measurements.
        // Only this boundary can bind them to the validated input and runtime
        // digests before making the result visible to the caller.
        bool measured = false;
        const char *augmented_robin_failure = nullptr;
        if (out_result->scientific_result_v18.status == FULLMAG_FEM_FD_OK &&
            (gpu_snapshot.operator_kind == FULLMAG_FEM_MODAL_OPERATOR_AUGMENTED_ROBIN_CUDSS_CUDA ||
             gpu_snapshot.operator_kind == FULLMAG_FEM_MODAL_OPERATOR_AUGMENTED_FLOQUET_CUDSS_CUDA)) {
            augmented_robin_failure =
                fullmag::fem::frequency_domain::augmented_robin_attestation_failure(gpu_snapshot);
            measured = augmented_robin_failure == nullptr;
            if (measured) {
                gpu_snapshot.measurement_state = FULLMAG_FEM_MODAL_GPU_MEASUREMENT_MEASURED;
                gpu_snapshot.measurement_unavailable_reason.clear();
            }
        }
        auto &attestation = *out_result->gpu_attestation;
        attestation.measurement_state = gpu_snapshot.measurement_state;
        attestation.fallback_state = FULLMAG_FEM_MODAL_GPU_FALLBACK_NONE;
        attestation.measurement_coverage_flags = gpu_snapshot.measurement_coverage_flags;
        attestation.device_residency_verified = gpu_snapshot.device_residency_verified ? 1u : 0u;
        attestation.production_shared_domain = gpu_snapshot.production_shared_domain ? 1u : 0u;
        attestation.validation_only = gpu_snapshot.validation_only ? 1u : 0u;
        attestation.operator_kind = gpu_snapshot.operator_kind;
        attestation.hypre_memory_location = gpu_snapshot.hypre_memory_location;
        attestation.hypre_execution_policy = gpu_snapshot.hypre_execution_policy;
        attestation.compute_capability_major = gpu_snapshot.compute_capability_major;
        attestation.compute_capability_minor = gpu_snapshot.compute_capability_minor;
        attestation.cuda_driver_version = gpu_snapshot.cuda_driver_version;
        attestation.cuda_runtime_version = gpu_snapshot.cuda_runtime_version;
        const auto copy_attestation_text = [](char **destination,
                                             const std::string &value) noexcept {
            if (destination == nullptr || value.empty()) return true;
            *destination = duplicate_c_string(value.c_str());
            return *destination != nullptr;
        };
        bool attestation_allocations_ok = true;
        attestation_allocations_ok = copy_attestation_text(
            &attestation.device_name, gpu_snapshot.device_name) && attestation_allocations_ok;
        attestation_allocations_ok = copy_attestation_text(
            &attestation.mfem_version, gpu_snapshot.mfem_version) && attestation_allocations_ok;
        attestation_allocations_ok = copy_attestation_text(
            &attestation.hypre_version, gpu_snapshot.hypre_version) && attestation_allocations_ok;
        attestation_allocations_ok = copy_attestation_text(
            &attestation.petsc_version, gpu_snapshot.petsc_version) && attestation_allocations_ok;
        attestation_allocations_ok = copy_attestation_text(
            &attestation.slepc_version, gpu_snapshot.slepc_version) && attestation_allocations_ok;
        attestation_allocations_ok = copy_attestation_text(
            &attestation.petsc_vec_type, gpu_snapshot.petsc_vec_type) && attestation_allocations_ok;
        attestation_allocations_ok = copy_attestation_text(
            &attestation.petsc_matrix_type, gpu_snapshot.petsc_matrix_type) && attestation_allocations_ok;
        attestation_allocations_ok = copy_attestation_text(
            &attestation.matshell_vec_type, gpu_snapshot.matshell_vec_type) && attestation_allocations_ok;
        attestation_allocations_ok = copy_attestation_text(
            &attestation.slepc_bv_type, gpu_snapshot.slepc_bv_type) && attestation_allocations_ok;
        attestation_allocations_ok = copy_attestation_text(
            &attestation.eps_type, gpu_snapshot.eps_type) && attestation_allocations_ok;
        attestation_allocations_ok = copy_attestation_text(
            &attestation.st_type, gpu_snapshot.st_type) && attestation_allocations_ok;
        attestation_allocations_ok = copy_attestation_text(
            &attestation.ksp_type, gpu_snapshot.ksp_type) && attestation_allocations_ok;
        attestation_allocations_ok = copy_attestation_text(
            &attestation.poisson_pc_type, gpu_snapshot.poisson_pc_type) && attestation_allocations_ok;
        attestation_allocations_ok = copy_attestation_text(
            &attestation.shift_pc_type, gpu_snapshot.shift_pc_type) && attestation_allocations_ok;
        attestation_allocations_ok = copy_attestation_text(
            &attestation.last_invalidation_reason,
            gpu_snapshot.last_invalidation_reason) && attestation_allocations_ok;
        if (!attestation_allocations_ok) {
            fullmag_fem_frequency_domain_result_v20_destroy(out_result);
            out_result->abi_version = caller_abi_version;
            out_result->struct_size = caller_struct_size;
            return FULLMAG_FEM_ERR_INTERNAL;
        }

    #define FULLMAG_COPY_GPU_ATTESTATION_BYTES(field) \
        std::copy(gpu_snapshot.field.begin(), gpu_snapshot.field.end(), attestation.field)
        FULLMAG_COPY_GPU_ATTESTATION_BYTES(device_uuid);
        FULLMAG_COPY_GPU_ATTESTATION_BYTES(object_graph_sha256);
        FULLMAG_COPY_GPU_ATTESTATION_BYTES(native_trace_sha256);
        FULLMAG_COPY_GPU_ATTESTATION_BYTES(source_snapshot_sha256);
        FULLMAG_COPY_GPU_ATTESTATION_BYTES(runtime_manifest_sha256);
        FULLMAG_COPY_GPU_ATTESTATION_BYTES(mesh_identity_sha256);
        FULLMAG_COPY_GPU_ATTESTATION_BYTES(equilibrium_sha256);
        FULLMAG_COPY_GPU_ATTESTATION_BYTES(certificate_sha256);
        FULLMAG_COPY_GPU_ATTESTATION_BYTES(linearization_sha256);
        FULLMAG_COPY_GPU_ATTESTATION_BYTES(material_sha256);
        FULLMAG_COPY_GPU_ATTESTATION_BYTES(physics_sha256);
        FULLMAG_COPY_GPU_ATTESTATION_BYTES(boundary_sha256);
        FULLMAG_COPY_GPU_ATTESTATION_BYTES(gauge_sha256);
        FULLMAG_COPY_GPU_ATTESTATION_BYTES(operator_terms_sha256);
        FULLMAG_COPY_GPU_ATTESTATION_BYTES(solver_policy_sha256);
        FULLMAG_COPY_GPU_ATTESTATION_BYTES(operator_key_sha256);
        FULLMAG_COPY_GPU_ATTESTATION_BYTES(target_key_sha256);
        FULLMAG_COPY_GPU_ATTESTATION_BYTES(session_context_sha256);
    #undef FULLMAG_COPY_GPU_ATTESTATION_BYTES
        attestation.setup_h2d_count = gpu_snapshot.setup_h2d_count;
        attestation.setup_h2d_bytes = gpu_snapshot.setup_h2d_bytes;
        attestation.hot_loop_computational_h2d_count =
            gpu_snapshot.hot_loop_computational_h2d_count;
        attestation.hot_loop_computational_h2d_bytes =
            gpu_snapshot.hot_loop_computational_h2d_bytes;
        attestation.hot_loop_computational_d2h_count =
            gpu_snapshot.hot_loop_computational_d2h_count;
        attestation.hot_loop_computational_d2h_bytes =
            gpu_snapshot.hot_loop_computational_d2h_bytes;
        attestation.hot_loop_scalar_telemetry_d2h_count =
            gpu_snapshot.hot_loop_scalar_telemetry_d2h_count;
        attestation.hot_loop_scalar_telemetry_d2h_bytes =
            gpu_snapshot.hot_loop_scalar_telemetry_d2h_bytes;
        attestation.hot_loop_full_vector_crossings =
            gpu_snapshot.hot_loop_full_vector_crossings;
        attestation.hot_loop_computational_host_syncs =
            gpu_snapshot.hot_loop_computational_host_syncs;
        attestation.hot_loop_scalar_telemetry_syncs =
            gpu_snapshot.hot_loop_scalar_telemetry_syncs;
        attestation.hot_loop_allocations = gpu_snapshot.hot_loop_allocations;
        attestation.export_d2h_count = gpu_snapshot.export_d2h_count;
        attestation.export_d2h_bytes = gpu_snapshot.export_d2h_bytes;
        attestation.device_memory_baseline_bytes = gpu_snapshot.device_memory_baseline_bytes;
        attestation.device_memory_peak_bytes = gpu_snapshot.device_memory_peak_bytes;
        attestation.device_memory_final_bytes = gpu_snapshot.device_memory_final_bytes;
        attestation.operator_dimension = gpu_snapshot.operator_dimension;
        attestation.operator_apply_count = gpu_snapshot.operator_apply_count;
        attestation.poisson_solve_count = gpu_snapshot.poisson_solve_count;
        attestation.poisson_iteration_count = gpu_snapshot.poisson_iteration_count;
        attestation.eps_iteration_count = gpu_snapshot.eps_iteration_count;
        attestation.eps_restart_count = gpu_snapshot.eps_restart_count;
        attestation.eps_converged_reason = gpu_snapshot.eps_converged_reason;
        attestation.operator_state_generation = gpu_snapshot.operator_state_generation;
        attestation.target_state_generation = gpu_snapshot.target_state_generation;
        attestation.operator_reuse_count = gpu_snapshot.operator_reuse_count;
        attestation.target_rebuild_count = gpu_snapshot.target_rebuild_count;
        attestation.invalidation_flags = gpu_snapshot.invalidation_flags;

        std::string unavailable_reason =
            gpu_snapshot.measurement_unavailable_reason.empty()
                ? "gpu_measurement_evidence_incomplete"
                : gpu_snapshot.measurement_unavailable_reason;
        if (std::all_of(
                gpu_snapshot.runtime_manifest_sha256.begin(),
                gpu_snapshot.runtime_manifest_sha256.end(),
                [](std::uint8_t value) { return value == 0u; })) {
            unavailable_reason = "managed_runtime_manifest_identity_missing";
        } else if (std::all_of(
                       gpu_snapshot.session_context_sha256.begin(),
                       gpu_snapshot.session_context_sha256.end(),
                       [](std::uint8_t value) { return value == 0u; })) {
            unavailable_reason = "session_scoped_gpu_context_identity_unavailable";
        } else if (!gpu_snapshot.native_scope_completed ||
                   !gpu_snapshot.native_scope_gpu_context_acquired ||
                   !gpu_snapshot.native_scope_operator_identity_consistent ||
                   !gpu_snapshot.native_scope_resources_released ||
                   gpu_snapshot.native_scope_subsolve_count == 0u) {
            unavailable_reason = gpu_snapshot.measurement_unavailable_reason.empty()
                ? "native_gpu_stage_scope_incomplete"
                : gpu_snapshot.measurement_unavailable_reason;
        } else if (std::all_of(
                       gpu_snapshot.operator_key_sha256.begin(),
                       gpu_snapshot.operator_key_sha256.end(),
                       [](std::uint8_t value) { return value == 0u; }) ||
                   std::all_of(
                       gpu_snapshot.target_key_sha256.begin(),
                       gpu_snapshot.target_key_sha256.end(),
                       [](std::uint8_t value) { return value == 0u; })) {
            unavailable_reason = "native_operator_or_target_key_unavailable";
        } else if (gpu_snapshot.target_state_generation == 0u) {
            unavailable_reason = "target_state_generation_unavailable";
        } else if ((gpu_snapshot.measurement_coverage_flags &
                    (FULLMAG_FEM_MODAL_GPU_COVERAGE_SETUP |
                     FULLMAG_FEM_MODAL_GPU_COVERAGE_FULLMAG_HOT_LOOP |
                     FULLMAG_FEM_MODAL_GPU_COVERAGE_OBJECT_GRAPH |
                     FULLMAG_FEM_MODAL_GPU_COVERAGE_SCALAR_TELEMETRY |
                     FULLMAG_FEM_MODAL_GPU_COVERAGE_EXPORT)) !=
                   (FULLMAG_FEM_MODAL_GPU_COVERAGE_SETUP |
                    FULLMAG_FEM_MODAL_GPU_COVERAGE_FULLMAG_HOT_LOOP |
                    FULLMAG_FEM_MODAL_GPU_COVERAGE_OBJECT_GRAPH |
                    FULLMAG_FEM_MODAL_GPU_COVERAGE_SCALAR_TELEMETRY |
                    FULLMAG_FEM_MODAL_GPU_COVERAGE_EXPORT)) {
            unavailable_reason = "gpu_measurement_coverage_incomplete";
        }
        if (augmented_robin_failure != nullptr && gpu_snapshot.measurement_unavailable_reason.empty()) {
            unavailable_reason = augmented_robin_failure;
        }
        if (measured) {
            unavailable_reason.clear();
        }
        const auto json_escape_string = [](std::string_view text) {
            std::string escaped;
            escaped.reserve(text.size() + 8u);
            for (const unsigned char character : text) {
                switch (character) {
                    case '"': escaped += "\\\""; break;
                    case '\\': escaped += "\\\\"; break;
                    case '\b': escaped += "\\b"; break;
                    case '\f': escaped += "\\f"; break;
                    case '\n': escaped += "\\n"; break;
                    case '\r': escaped += "\\r"; break;
                    case '\t': escaped += "\\t"; break;
                    default:
                        if (character < 0x20u) {
                            constexpr char digits[] = "0123456789abcdef";
                            escaped += "\\u00";
                            escaped += digits[(character >> 4u) & 0x0fu];
                            escaped += digits[character & 0x0fu];
                        } else {
                            escaped += static_cast<char>(character);
                        }
                }
            }
            return escaped;
        };
        const auto native_trace_sha256_hex = [&]() {
            constexpr char digits[] = "0123456789abcdef";
            std::string hash;
            hash.reserve(64u);
            for (const std::uint8_t byte : gpu_snapshot.native_trace_sha256) {
                hash += digits[(byte >> 4u) & 0x0fu];
                hash += digits[byte & 0x0fu];
            }
            return hash;
        };
        const auto sha256_bytes_hex = [](const std::uint8_t *bytes, std::size_t size) {
            constexpr char digits[] = "0123456789abcdef";
            std::string hash;
            hash.reserve(2u * size);
            if (bytes == nullptr) return hash;
            for (std::size_t index = 0u; index < size; ++index) {
                hash += digits[(bytes[index] >> 4u) & 0x0fu];
                hash += digits[bytes[index] & 0x0fu];
            }
            return hash;
        };
        const auto append_gpu_attestation_json = [&](char **json) {
            if (json == nullptr || *json == nullptr) return false;
            std::string value(*json);
            if (value.empty() || value.back() != '}') return false;
            value.pop_back();
            if (value.size() > 1u) value.push_back(',');
            value += "\"gpu_execution_attestation\":{";
            value += "\"measurement_state\":\"";
            value += measured ? "measured\"," : "unavailable\",";
            value += "\"measurement_coverage_flags\":" +
                std::to_string(gpu_snapshot.measurement_coverage_flags) +
                ",\"measurement_unavailable_reason\":\"" +
                json_escape_string(unavailable_reason) + "\",\"native_trace_window\":{";
            value += "\"status\":\"";
            value += gpu_snapshot.native_trace_complete ? "complete\"" : "unavailable\"";
            value += ",\"flags\":" + std::to_string(gpu_snapshot.native_trace_flags) +
                ",\"phase_coverage\":" +
                    std::to_string(gpu_snapshot.native_trace_phase_coverage) +
                ",\"counter_coverage\":" +
                    std::to_string(gpu_snapshot.native_trace_counter_coverage) +
                ",\"start_ns\":" + std::to_string(gpu_snapshot.native_trace_start_ns) +
                ",\"end_ns\":" + std::to_string(gpu_snapshot.native_trace_end_ns) +
                ",\"observed_activity_records\":" +
                    std::to_string(gpu_snapshot.native_trace_observed_activity_records);
            if (gpu_snapshot.native_trace_complete) {
                value += ",\"kernel_records\":" +
                        std::to_string(gpu_snapshot.native_trace_kernel_records) +
                    ",\"kernel_duration_ns\":" +
                        std::to_string(gpu_snapshot.native_trace_kernel_duration_ns) +
                    ",\"h2d_count\":" + std::to_string(gpu_snapshot.native_trace_h2d_count) +
                    ",\"h2d_bytes\":" + std::to_string(gpu_snapshot.native_trace_h2d_bytes) +
                    ",\"d2h_count\":" + std::to_string(gpu_snapshot.native_trace_d2h_count) +
                    ",\"d2h_bytes\":" + std::to_string(gpu_snapshot.native_trace_d2h_bytes) +
                    ",\"d2d_count\":" + std::to_string(gpu_snapshot.native_trace_d2d_count) +
                    ",\"d2d_bytes\":" + std::to_string(gpu_snapshot.native_trace_d2d_bytes) +
                    ",\"allocation_count\":" +
                        std::to_string(gpu_snapshot.native_trace_allocation_count) +
                    ",\"allocation_bytes\":" +
                        std::to_string(gpu_snapshot.native_trace_allocation_bytes) +
                    ",\"release_count\":" +
                        std::to_string(gpu_snapshot.native_trace_release_count) +
                    ",\"release_bytes\":" +
                        std::to_string(gpu_snapshot.native_trace_release_bytes) +
                    ",\"host_sync_count\":" +
                        std::to_string(gpu_snapshot.native_trace_host_sync_count) +
                    ",\"host_sync_duration_ns\":" +
                        std::to_string(gpu_snapshot.native_trace_host_sync_duration_ns) +
                    ",\"native_trace_sha256\":\"" + native_trace_sha256_hex() + "\"";
            } else if (!gpu_snapshot.native_trace_unavailable_reason.empty()) {
                value += ",\"unavailable_reason\":\"" +
                    json_escape_string(gpu_snapshot.native_trace_unavailable_reason) + "\"";
            }
            value += "}";
            const auto &phases = gpu_snapshot.host_phase_boundaries;
            if (phases.setup_begin_ns != 0u) {
                value += ",\"host_phase_boundaries\":{\"clock\":\"clock_monotonic\","
                    "\"setup_begin_ns\":" + std::to_string(phases.setup_begin_ns) +
                    ",\"eps_begin_ns\":" + std::to_string(phases.eps_begin_ns) +
                    ",\"eps_end_ns\":" + std::to_string(phases.eps_end_ns) +
                    ",\"first_export_begin_ns\":" +
                        std::to_string(phases.first_export_begin_ns) +
                    ",\"last_export_end_ns\":" +
                        std::to_string(phases.last_export_end_ns) + "}";
            }
            value += ",\"native_scope\":{";
            value += "\"schema\":\"modal_gpu_native_scope.v1\",\"status\":\"";
            const bool native_scope_verified =
                gpu_snapshot.native_scope_completed &&
                gpu_snapshot.native_scope_gpu_context_acquired &&
                gpu_snapshot.native_scope_operator_identity_consistent &&
                gpu_snapshot.native_scope_resources_released &&
                gpu_snapshot.native_scope_subsolve_count > 0u &&
                std::any_of(
                    gpu_snapshot.session_context_sha256.begin(),
                    gpu_snapshot.session_context_sha256.end(),
                    [](std::uint8_t value) { return value != 0u; }) &&
                std::any_of(
                    gpu_snapshot.operator_key_sha256.begin(),
                    gpu_snapshot.operator_key_sha256.end(),
                    [](std::uint8_t value) { return value != 0u; }) &&
                std::any_of(
                    gpu_snapshot.target_key_sha256.begin(),
                    gpu_snapshot.target_key_sha256.end(),
                    [](std::uint8_t value) { return value != 0u; });
            value += native_scope_verified ? "complete\"" : "unavailable\"";
            value += ",\"reason\":\"" +
                json_escape_string(gpu_snapshot.measurement_unavailable_reason) + "\"";
            value += ",\"completed\":";
            value += gpu_snapshot.native_scope_completed ? "true" : "false";
            value += ",\"gpu_context_acquired\":";
            value += gpu_snapshot.native_scope_gpu_context_acquired ? "true" : "false";
            value += ",\"operator_identity_consistent\":";
            value += gpu_snapshot.native_scope_operator_identity_consistent ? "true" : "false";
            value += ",\"resources_released\":";
            value += gpu_snapshot.native_scope_resources_released ? "true" : "false";
            value += ",\"subsolve_count\":" +
                std::to_string(gpu_snapshot.native_scope_subsolve_count);
            value += ",\"operator_state_generation\":" +
                std::to_string(gpu_snapshot.operator_state_generation);
            value += ",\"target_state_generation\":" +
                std::to_string(gpu_snapshot.target_state_generation);
            value += ",\"operator_reuse_count\":" +
                std::to_string(gpu_snapshot.operator_reuse_count);
            value += ",\"target_rebuild_count\":" +
                std::to_string(gpu_snapshot.target_rebuild_count);
            value += ",\"session_context_sha256\":\"" +
                sha256_bytes_hex(
                    gpu_snapshot.session_context_sha256.data(),
                    gpu_snapshot.session_context_sha256.size()) + "\"";
            value += ",\"operator_key_sha256\":\"" +
                sha256_bytes_hex(
                    gpu_snapshot.operator_key_sha256.data(),
                    gpu_snapshot.operator_key_sha256.size()) + "\"";
            value += ",\"target_key_sha256\":\"" +
                sha256_bytes_hex(
                    gpu_snapshot.target_key_sha256.data(),
                    gpu_snapshot.target_key_sha256.size()) + "\"}}}";
            char *replacement_json = duplicate_c_string(value.c_str());
            if (replacement_json == nullptr) return false;
            delete[] *json;
            *json = replacement_json;
            return true;
        };
        if (!measured && out_result->scientific_result_v18.status == FULLMAG_FEM_FD_OK) {
            out_result->scientific_result_v18.status = FULLMAG_FEM_FD_UNAVAILABLE;
            const std::string strict_error_message =
                std::string("strict production GPU attestation is incomplete: ") +
                unavailable_reason;
            char *strict_error_message_copy =
                duplicate_c_string(strict_error_message.c_str());
            if (strict_error_message_copy == nullptr) {
                fullmag_fem_frequency_domain_result_v20_destroy(out_result);
                out_result->abi_version = caller_abi_version;
                out_result->struct_size = caller_struct_size;
                return FULLMAG_FEM_ERR_INTERNAL;
            }
            delete[] out_result->scientific_result_v18.error_message;
            out_result->scientific_result_v18.error_message = strict_error_message_copy;
            const auto preserve_unavailable_json = [&](char **json) {
                if (json == nullptr || *json == nullptr) return false;
                std::string value(*json);
                const auto replace_once = [&](const char *needle, const char *replacement) {
                    const std::size_t position = value.find(needle);
                    if (position != std::string::npos) {
                        value.replace(position, std::strlen(needle), replacement);
                    }
                };
                replace_once("\"status\":\"ok\"", "\"status\":\"unavailable\"");
                replace_once("\"complete\":true", "\"complete\":false");
                if (value.empty() || value.back() != '}') return false;
                value.pop_back();
                value.push_back('}');
                char *replacement_json = duplicate_c_string(value.c_str());
                if (replacement_json == nullptr) return false;
                delete[] *json;
                *json = replacement_json;
                return true;
            };
            const bool json_ok = preserve_unavailable_json(
                    &out_result->scientific_result_v18.diagnostics_json) &&
                preserve_unavailable_json(&out_result->scientific_result_v18.result_json) &&
                append_gpu_attestation_json(
                    &out_result->scientific_result_v18.diagnostics_json) &&
                append_gpu_attestation_json(&out_result->scientific_result_v18.result_json);
            if (out_result->scientific_result_v18.error_message == nullptr || !json_ok) {
                fullmag_fem_frequency_domain_result_v20_destroy(out_result);
                out_result->abi_version = caller_abi_version;
                out_result->struct_size = caller_struct_size;
                return FULLMAG_FEM_ERR_INTERNAL;
            }
        } else {
            const bool json_ok =
                (out_result->scientific_result_v18.diagnostics_json == nullptr ||
                 append_gpu_attestation_json(
                     &out_result->scientific_result_v18.diagnostics_json)) &&
                (out_result->scientific_result_v18.result_json == nullptr ||
                 append_gpu_attestation_json(
                     &out_result->scientific_result_v18.result_json));
            if (!json_ok) {
                fullmag_fem_frequency_domain_result_v20_destroy(out_result);
                out_result->abi_version = caller_abi_version;
                out_result->struct_size = caller_struct_size;
                return FULLMAG_FEM_ERR_INTERNAL;
            }
        }
        out_result->abi_version = caller_abi_version;
        out_result->struct_size = caller_struct_size;
        return 0;
    } catch (...) {
#if defined(FULLMAG_HAS_MFEM_STACK) && FULLMAG_HAS_MFEM_STACK && \
    defined(FULLMAG_HAS_CUDA_RUNTIME) && FULLMAG_HAS_CUDA_RUNTIME && \
    defined(FULLMAG_FEM_WITH_SLEPC) && FULLMAG_FEM_WITH_SLEPC
        if (native_scope_started) {
            fullmag::fem::frequency_domain::ModalGpuNativeScopeReportV1 ignored{};
            (void)fullmag::fem::frequency_domain::finish_modal_gpu_native_scope_v1(
                native_scope_token,
                &ignored);
        }
#endif
        if (native_result_initialized) {
            fullmag_fem_frequency_domain_result_v20_destroy(out_result);
        }
        out_result->abi_version = caller_abi_version;
        out_result->struct_size = caller_struct_size;
        return FULLMAG_FEM_ERR_INTERNAL;
    }
}

int fullmag_fem_modal_eigen_solve_v20_with_runtime_identity(
    const FullmagFemModalEigenRequest *request,
    FullmagFemFrequencyDomainResultV20 *out_result,
    const std::uint8_t *runtime_manifest_sha256
)
{
    return fullmag_fem_modal_eigen_solve_v20_with_runtime_scope(
        request,
        out_result,
        runtime_manifest_sha256,
        nullptr);
}

int fullmag_fem_modal_eigen_solve_v20(
    const FullmagFemModalEigenRequest *request,
    FullmagFemFrequencyDomainResultV20 *out_result
)
{
    return fullmag_fem_modal_eigen_solve_v20_with_runtime_identity(
        request, out_result, nullptr);
}

void fullmag_fem_frequency_domain_result_v20_destroy(
    FullmagFemFrequencyDomainResultV20 *result
)
{
    if (result == nullptr) {
        return;
    }
    const std::uint32_t abi_version = result->abi_version;
    const std::uint32_t struct_size = result->struct_size;
    fullmag_fem_frequency_domain_result_destroy(&result->scientific_result_v18);
    if (result->gpu_attestation != nullptr) {
        auto *attestation = result->gpu_attestation;
        delete[] attestation->device_name;
        delete[] attestation->mfem_version;
        delete[] attestation->hypre_version;
        delete[] attestation->petsc_version;
        delete[] attestation->slepc_version;
        delete[] attestation->petsc_vec_type;
        delete[] attestation->petsc_matrix_type;
        delete[] attestation->matshell_vec_type;
        delete[] attestation->slepc_bv_type;
        delete[] attestation->eps_type;
        delete[] attestation->st_type;
        delete[] attestation->ksp_type;
        delete[] attestation->poisson_pc_type;
        delete[] attestation->shift_pc_type;
        delete[] attestation->last_invalidation_reason;
        delete attestation;
    }
    *result = {};
    result->abi_version = abi_version;
    result->struct_size = struct_size;
}

int fullmag_fem_process_runtime_finalize_v1(void)
{
#if FULLMAG_FEM_WITH_SLEPC
    // PETSc may own MPI. Do not touch hypre after its owner has finalized.
    const int status = fullmag_fem_modal_eigen_gpu_runtime_finalize();
    // A CPU-only build has no GPU modal runtime to release.
    return status == FULLMAG_FEM_ERR_UNAVAILABLE ? FULLMAG_FEM_OK : status;
#else
    fullmag::fem::finalize_backend_process_runtime();
    return FULLMAG_FEM_OK;
#endif
}

int fullmag_fem_modal_eigen_gpu_runtime_finalize(void)
{
#if FULLMAG_FEM_WITH_SLEPC && FULLMAG_HAS_CUDA_RUNTIME
    return fullmag::fem::frequency_domain::
                   finalize_poisson_airbox_modal_eigen_gpu_petsc_slepc_runtime() ==
               fullmag::fem::frequency_domain::FrequencyDomainStatus::ok
        ? FULLMAG_FEM_OK
        : FULLMAG_FEM_ERR_INTERNAL;
#else
    return FULLMAG_FEM_ERR_UNAVAILABLE;
#endif
}

FullmagFemFrequencyDomainResult fullmag_fem_driven_response_solve(
    const FullmagFemDrivenResponseRequest *request
)
{
    if (request == nullptr) {
        return copy_frequency_domain_contract_result(
            fullmag::fem::frequency_domain::solve_driven_response_contract({}));
    }

    namespace fd = fullmag::fem::frequency_domain;
    fd::DrivenResponseContractRequest native_request{};
    native_request.abi_version = request->abi_version;
    native_request.operator_request.abi_version =
        request->operator_request.abi_version;
    native_request.operator_request.mesh_asset_id =
        request->operator_request.mesh_asset_id;
    native_request.operator_request.equilibrium_source_kind =
        request->operator_request.equilibrium_source_kind;
    native_request.operator_request.gamma_rad_s_T =
        request->operator_request.gamma_rad_s_T;
    native_request.operator_request.mu0_T_m_A =
        request->operator_request.mu0_T_m_A;
    native_request.operator_request.alpha = request->operator_request.alpha;
    native_request.operator_request.include_exchange =
        request->operator_request.include_exchange;
    native_request.operator_request.include_demag =
        request->operator_request.include_demag;
    native_request.operator_request.demag_realization =
        request->operator_request.demag_realization;
    native_request.operator_request.damping_policy =
        request->operator_request.damping_policy;
    native_request.operator_request.spin_wave_bc_kind =
        request->operator_request.spin_wave_bc_kind;
    native_request.operator_request.k_vector_rad_m =
        request->operator_request.k_vector_rad_m;
    native_request.operator_request.k_vector_len =
        request->operator_request.k_vector_len;
    native_request.operator_request.operator_diagnostics_json =
        request->operator_request.operator_diagnostics_json;
    native_request.frequencies_hz = request->frequencies_hz;
    native_request.frequency_count = request->frequency_count;
    native_request.excitation_field_A_m = request->excitation_field_A_m;
    native_request.excitation_field_len = request->excitation_field_len;
    native_request.excitation_phase_rad = request->excitation_phase_rad;
    native_request.residual_tolerance = request->residual_tolerance;
    native_request.max_linear_iterations = request->max_linear_iterations;
    native_request.output_directory = request->output_directory;
    native_request.write_partial_artifacts = request->write_partial_artifacts;
    native_request.cancel_user_data = request->cancel_user_data;
    native_request.cancel_requested = request->cancel_requested;
    native_request.progress_user_data = request->progress_user_data;
    native_request.progress_callback = request->progress_callback;

    return copy_frequency_domain_contract_result(
        fd::solve_driven_response_contract(native_request));
}

void fullmag_fem_frequency_domain_result_destroy(
    FullmagFemFrequencyDomainResult *result
)
{
    if (result == nullptr) {
        return;
    }
    delete[] result->error_message;
    delete[] result->diagnostics_json;
    delete[] result->result_json;
    delete[] result->artifact_manifest_path;
    delete[] result->resolved_engine_id;
    delete[] result->resolved_fallback_reason;
    delete[] result->resolved_canonical_preimage_sha256;
    delete[] result->resolved_certificate_binding_reason;
    release_modal_buffers(*result);
    *result = {};
}

fullmag_fem_backend *fullmag_fem_backend_create(const fullmag_fem_plan_desc *plan) {
    if (plan == nullptr) {
        fullmag_fem_set_global_error("fullmag_fem_backend_create received null plan");
        return nullptr;
    }
    std::string geometry_error;
    if (!fullmag::fem::require_linear_solver_geometry(plan->mesh, geometry_error)) {
        fullmag_fem_set_global_error(geometry_error);
        return nullptr;
    }

    auto *handle = new (std::nothrow) fullmag_fem_backend();
    if (handle == nullptr) {
        fullmag_fem_set_global_error("failed to allocate fullmag_fem_backend");
        return nullptr;
    }

    std::string error;
    if (!fullmag::fem::initialize_backend_runtime(handle->context, *plan, error)) {
        fullmag_fem_set_global_error(error);
        fullmag_fem_set_handle_error(handle, error);
        delete handle;
        return nullptr;
    }

    handle->last_error.clear();
    fullmag_fem_clear_global_error();
    return handle;
}

fullmag_fem_backend *fullmag_fem_backend_create_v2(
    const fullmag_fem_plan_desc *plan,
    const fullmag_fem_adaptive_config_v2 *adaptive_config)
{
    if (plan == nullptr) {
        fullmag_fem_set_global_error("fullmag_fem_backend_create_v2 received null plan");
        return nullptr;
    }
    std::string geometry_error;
    if (!fullmag::fem::require_linear_solver_geometry(plan->mesh, geometry_error)) {
        fullmag_fem_set_global_error(geometry_error);
        return nullptr;
    }
    if (adaptive_config == nullptr) {
        return fullmag_fem_backend_create(plan);
    }

    auto *handle = new (std::nothrow) fullmag_fem_backend();
    if (handle == nullptr) {
        fullmag_fem_set_global_error("failed to allocate fullmag_fem_backend");
        return nullptr;
    }

    std::string error;
    if (!fullmag::fem::apply_adaptive_dt_v2_guard_fields(
            handle->context, adaptive_config, error)) {
        fullmag_fem_set_global_error(error);
        fullmag_fem_set_handle_error(handle, error);
        delete handle;
        return nullptr;
    }

    fullmag_fem_plan_desc plan_v2 = *plan;
    plan_v2.adaptive_config = &adaptive_config->base;
    if (!fullmag::fem::initialize_backend_runtime(handle->context, plan_v2, error)) {
        fullmag_fem_set_global_error(error);
        fullmag_fem_set_handle_error(handle, error);
        delete handle;
        return nullptr;
    }

    handle->last_error.clear();
    fullmag_fem_clear_global_error();
    return handle;
}

fullmag_fem_backend *fullmag_fem_backend_create_v3(
    const fullmag_fem_plan_desc_v2 *plan,
    const fullmag_fem_adaptive_config_v2 *adaptive_config)
{
    if (plan == nullptr) {
        fullmag_fem_set_global_error("fullmag_fem_backend_create_v3 received null plan");
        return nullptr;
    }
    if (plan->abi_version != FULLMAG_FEM_PLAN_DESC_V2_ABI_VERSION ||
        plan->struct_size != sizeof(fullmag_fem_plan_desc_v2)) {
        fullmag_fem_set_global_error("fullmag_fem_backend_create_v3 plan ABI version/size mismatch");
        return nullptr;
    }
    if (plan->has_rotated_interfacial_dmi != 0 &&
        plan->has_rotated_interfacial_dmi != 1) {
        fullmag_fem_set_global_error(
            "fullmag_fem_backend_create_v3 rotated-interfacial DMI flag must be 0 or 1");
        return nullptr;
    }
    if (!std::isfinite(plan->rotated_interfacial_dmi_constant)) {
        fullmag_fem_set_global_error(
            "fullmag_fem_backend_create_v3 rotated-interfacial DMI constant must be finite");
        return nullptr;
    }
    if (plan->has_rotated_interfacial_dmi != 0 &&
        (plan->base.has_interfacial_dmi != 0 || plan->base.has_bulk_dmi != 0)) {
        fullmag_fem_set_global_error(
            "fullmag_fem_backend_create_v3 rotated-interfacial DMI cannot be combined with interfacial or bulk DMI");
        return nullptr;
    }
    if (plan->has_rotated_interfacial_dmi != 0 &&
        plan->rotated_interfacial_dmi_constant != 0.0 &&
        plan->base.mesh.periodic_node_pairs_len != 0u) {
        fullmag_fem_set_global_error(
            "FEM RotatedInterfacialDmi with periodic node pairs is unsupported until the weak residual and mass projection are reduced over periodic node classes");
        return nullptr;
    }
    // Rotated interfacial DMI contributes a natural surface term.  The
    // public ABI must enforce the same fail-closed boundary contract as the
    // planner before importing the term or starting any runtime resources:
    // a nonzero term at an open magnetic boundary requires Exchange.
    const bool open_magnetic_boundary =
        plan->base.mesh.periodic_node_pairs_len == 0u;
    if (plan->has_rotated_interfacial_dmi != 0 &&
        plan->rotated_interfacial_dmi_constant != 0.0 &&
        open_magnetic_boundary && plan->base.enable_exchange == 0) {
        fullmag_fem_set_global_error(
            "RotatedInterfacialDmi with open magnetic boundaries requires Exchange "
            "for the coupled natural boundary condition");
        return nullptr;
    }

    auto *handle = new (std::nothrow) fullmag_fem_backend();
    if (handle == nullptr) {
        fullmag_fem_set_global_error("failed to allocate fullmag_fem_backend");
        return nullptr;
    }

    std::string error;
    if (adaptive_config != nullptr &&
        !fullmag::fem::apply_adaptive_dt_v2_guard_fields(
            handle->context, adaptive_config, error)) {
        fullmag_fem_set_global_error(error);
        fullmag_fem_set_handle_error(handle, error);
        delete handle;
        return nullptr;
    }

    fullmag::fem::initialize_rotated_dmi_plan_fields(
        handle->context,
        plan->has_rotated_interfacial_dmi,
        plan->rotated_interfacial_dmi_constant);
    fullmag_fem_plan_desc base = plan->base;
    if (adaptive_config != nullptr) {
        base.adaptive_config = &adaptive_config->base;
    }
    if (!fullmag::fem::initialize_backend_runtime(handle->context, base, error)) {
        fullmag_fem_set_global_error(error);
        fullmag_fem_set_handle_error(handle, error);
        delete handle;
        return nullptr;
    }

    handle->last_error.clear();
    fullmag_fem_clear_global_error();
    return handle;
}

static fullmag_fem_backend *create_versioned_plan_backend(
    const fullmag_fem_plan_desc_v3 *plan,
    const fullmag_fem_adaptive_config_v2 *adaptive_config,
    const uint32_t *canonical_boundary_marker,
    fullmag::fem::GpuDemagSolverStrategy gpu_demag_solver_strategy =
        fullmag::fem::GpuDemagSolverStrategy::Auto,
    const uint32_t *non_magnetic_solid_markers = nullptr,
    uint64_t non_magnetic_solid_marker_count = 0u,
    const uint32_t *scalar_potential_tie_pairs = nullptr,
    uint64_t scalar_potential_tie_pair_count = 0u,
    const fullmag_fem_vdw_thermo_llb_ext_v1 *vdw_thermo_llb_ext = nullptr)
{
    if (plan == nullptr) {
        fullmag_fem_set_global_error("fullmag_fem_backend_create_v4 received null plan");
        return nullptr;
    }
    if (scalar_potential_tie_pair_count > 0u && scalar_potential_tie_pairs == nullptr) {
        fullmag_fem_set_global_error(
            "fullmag_fem_backend_create_v6_with_mtj_ties_v1 received null tie pairs with non-zero count");
        return nullptr;
    }
    if (plan->abi_version != FULLMAG_FEM_PLAN_DESC_V3_ABI_VERSION ||
        plan->struct_size != sizeof(fullmag_fem_plan_desc_v3)) {
        fullmag_fem_set_global_error("fullmag_fem_backend_create_v4 plan ABI version/size mismatch");
        return nullptr;
    }
    const fullmag_fem_plan_desc_v2 &base = plan->base;
    if (base.abi_version != FULLMAG_FEM_PLAN_DESC_V2_ABI_VERSION ||
        base.struct_size != sizeof(fullmag_fem_plan_desc_v2)) {
        fullmag_fem_set_global_error("fullmag_fem_backend_create_v4 base plan ABI version/size mismatch");
        return nullptr;
    }
    const auto &mesh = base.base.mesh;
    if (mesh.abi_version == FULLMAG_FEM_MESH_DESC_ABI_VERSION &&
        mesh.struct_size == sizeof(mesh) &&
        (mesh.geometry_edges || mesh.geometry_edges_len ||
         mesh.geometry_points_m || mesh.geometry_points_m_len) &&
        (gpu_demag_solver_strategy != fullmag::fem::GpuDemagSolverStrategy::Auto ||
         base.has_rotated_interfacial_dmi || non_magnetic_solid_marker_count ||
         scalar_potential_tie_pair_count || plan->mixed_body_certificate_v2 || vdw_thermo_llb_ext)) {
        fullmag_fem_set_global_error(
            "Mapped magnetic FEM cannot use GPU policies or extended materials. fallback=none");
        return nullptr;
    }
    if (gpu_demag_solver_strategy == fullmag::fem::GpuDemagSolverStrategy::CudssFp32 &&
        (!base.base.enable_demag || base.base.precision != FULLMAG_FEM_PRECISION_DOUBLE ||
         base.base.gpu_demag_mode != FULLMAG_FEM_GPU_DEMAG_DEVICE_HYPRE_POISSON ||
         (base.base.demag_realization != FULLMAG_FEM_DEMAG_AIRBOX_ROBIN &&
          base.base.demag_realization != FULLMAG_FEM_DEMAG_AIRBOX_DIRICHLET))) {
        fullmag_fem_set_global_error(
            "cudss_fp32 requires device Poisson demag and double precision state");
        return nullptr;
    }
    if (base.has_rotated_interfacial_dmi != 0 &&
        base.has_rotated_interfacial_dmi != 1) {
        fullmag_fem_set_global_error(
            "fullmag_fem_backend_create_v4 rotated-interfacial DMI flag must be 0 or 1");
        return nullptr;
    }
    if (!std::isfinite(base.rotated_interfacial_dmi_constant)) {
        fullmag_fem_set_global_error(
            "fullmag_fem_backend_create_v4 rotated-interfacial DMI constant must be finite");
        return nullptr;
    }
    if (base.has_rotated_interfacial_dmi != 0 &&
        (base.base.has_interfacial_dmi != 0 || base.base.has_bulk_dmi != 0)) {
        fullmag_fem_set_global_error(
            "fullmag_fem_backend_create_v4 rotated-interfacial DMI cannot be combined with interfacial or bulk DMI");
        return nullptr;
    }
    if (base.has_rotated_interfacial_dmi != 0 &&
        base.rotated_interfacial_dmi_constant != 0.0 &&
        base.base.mesh.periodic_node_pairs_len != 0u) {
        fullmag_fem_set_global_error(
            "FEM RotatedInterfacialDmi with periodic node pairs is unsupported until the weak residual and mass projection are reduced over periodic node classes");
        return nullptr;
    }
    const bool open_magnetic_boundary =
        base.base.mesh.periodic_node_pairs_len == 0u;
    if (base.has_rotated_interfacial_dmi != 0 &&
        base.rotated_interfacial_dmi_constant != 0.0 &&
        open_magnetic_boundary && base.base.enable_exchange == 0) {
        fullmag_fem_set_global_error(
            "RotatedInterfacialDmi with open magnetic boundaries requires Exchange "
            "for the coupled natural boundary condition");
        return nullptr;
    }

    auto *handle = new (std::nothrow) fullmag_fem_backend();
    if (handle == nullptr) {
        fullmag_fem_set_global_error("failed to allocate fullmag_fem_backend");
        return nullptr;
    }

    if (non_magnetic_solid_markers != nullptr && non_magnetic_solid_marker_count > 0u) {
        for (uint64_t i = 0u; i < non_magnetic_solid_marker_count; ++i) {
            if (non_magnetic_solid_markers[i] != 0u) {
                handle->context.mesh.non_magnetic_solid_markers.insert(
                    non_magnetic_solid_markers[i]);
            }
        }
    }
    if (scalar_potential_tie_pairs != nullptr && scalar_potential_tie_pair_count > 0u) {
        handle->context.mesh.scalar_potential_tie_pairs.assign(
            scalar_potential_tie_pairs,
            scalar_potential_tie_pairs + (scalar_potential_tie_pair_count * 2u));
    }

    std::string error;
    if (adaptive_config != nullptr &&
        !fullmag::fem::apply_adaptive_dt_v2_guard_fields(
            handle->context, adaptive_config, error)) {
        fullmag_fem_set_global_error(error);
        fullmag_fem_set_handle_error(handle, error);
        delete handle;
        return nullptr;
    }

    fullmag::fem::initialize_rotated_dmi_plan_fields(
        handle->context,
        base.has_rotated_interfacial_dmi,
        base.rotated_interfacial_dmi_constant);
    if (!fullmag::fem::initialize_vdw_thermo_llb_ext(
            handle->context, vdw_thermo_llb_ext, error)) {
        fullmag_fem_set_global_error(error);
        fullmag_fem_set_handle_error(handle, error);
        delete handle;
        return nullptr;
    }
    // Must be recorded BEFORE initialize_backend_runtime triggers
    // gpu_demag_poisson_initialize inside create.
#if FULLMAG_HAS_MFEM_STACK
    handle->context.poisson_demag.gpu_solver_strategy = gpu_demag_solver_strategy;
#endif
    fullmag_fem_plan_desc native_plan = base.base;
    if (adaptive_config != nullptr) {
        native_plan.adaptive_config = &adaptive_config->base;
    }
    if (!fullmag::fem::initialize_backend_runtime(
            handle->context,
            native_plan,
            error,
            plan->mixed_body_certificate_v2,
            canonical_boundary_marker)) {
        fullmag_fem_set_global_error(error);
        fullmag_fem_set_handle_error(handle, error);
        delete handle;
        return nullptr;
    }

    if (gpu_demag_solver_strategy == fullmag::fem::GpuDemagSolverStrategy::CudssFp32 &&
        fullmag::fem::gpu_demag_poisson_linear_solver(handle->context) !=
            fullmag::fem::GpuDemagPoissonLinearSolver::CudssFp32Refined) {
        fullmag_fem_backend_destroy(handle);
        fullmag_fem_set_global_error("cudss_fp32 requires an initialized GPU Poisson FP32 factor");
        return nullptr;
    }

    handle->last_error.clear();
    fullmag_fem_clear_global_error();
    return handle;
}

fullmag_fem_backend *fullmag_fem_backend_create_v4(
    const fullmag_fem_plan_desc_v3 *plan,
    const fullmag_fem_adaptive_config_v2 *adaptive_config)
{
    return create_versioned_plan_backend(plan, adaptive_config, nullptr);
}

fullmag_fem_backend *fullmag_fem_backend_create_v5(
    const fullmag_fem_plan_desc_v4 *plan,
    const fullmag_fem_adaptive_config_v2 *adaptive_config)
{
    if (plan == nullptr) {
        fullmag_fem_set_global_error("fullmag_fem_backend_create_v5 received null plan");
        return nullptr;
    }
    if (plan->abi_version != FULLMAG_FEM_PLAN_DESC_V4_ABI_VERSION ||
        plan->struct_size != sizeof(fullmag_fem_plan_desc_v4) || plan->reserved != 0u) {
        fullmag_fem_set_global_error("fullmag_fem_backend_create_v5 plan ABI version/size/reserved mismatch");
        return nullptr;
    }
    return create_versioned_plan_backend(&plan->base, adaptive_config, &plan->poisson_boundary_marker);
}

fullmag_fem_backend *fullmag_fem_backend_create_with_nm_markers_v1(
    const fullmag_fem_plan_desc_v4 *plan,
    const fullmag_fem_adaptive_config_v2 *adaptive_config,
    const uint32_t *non_magnetic_solid_markers,
    uint64_t non_magnetic_solid_marker_count)
{
    if (plan == nullptr) {
        fullmag_fem_set_global_error("fullmag_fem_backend_create_with_nm_markers_v1 received null plan");
        return nullptr;
    }
    if (plan->abi_version != FULLMAG_FEM_PLAN_DESC_V4_ABI_VERSION ||
        plan->struct_size != sizeof(fullmag_fem_plan_desc_v4) || plan->reserved != 0u) {
        fullmag_fem_set_global_error("fullmag_fem_backend_create_with_nm_markers_v1 plan ABI version/size/reserved mismatch");
        return nullptr;
    }
    if (non_magnetic_solid_marker_count > 0u && non_magnetic_solid_markers == nullptr) {
        fullmag_fem_set_global_error("fullmag_fem_backend_create_with_nm_markers_v1 received null markers with non-zero count");
        return nullptr;
    }
    return create_versioned_plan_backend(
        &plan->base,
        adaptive_config,
        &plan->poisson_boundary_marker,
        fullmag::fem::GpuDemagSolverStrategy::Auto,
        non_magnetic_solid_markers,
        non_magnetic_solid_marker_count);
}

fullmag_fem_backend *fullmag_fem_backend_create_v6(
    const fullmag_fem_plan_desc_v5 *plan,
    const fullmag_fem_adaptive_config_v2 *adaptive_config)
{
    if (plan == nullptr) {
        fullmag_fem_set_global_error("fullmag_fem_backend_create_v6 received null plan");
        return nullptr;
    }
    if (plan->abi_version != FULLMAG_FEM_PLAN_DESC_V5_ABI_VERSION ||
        plan->struct_size != sizeof(fullmag_fem_plan_desc_v5) || plan->reserved != 0u) {
        fullmag_fem_set_global_error(
            "fullmag_fem_backend_create_v6 plan ABI version/size/reserved mismatch");
        return nullptr;
    }
    fullmag::fem::GpuDemagSolverStrategy strategy = fullmag::fem::GpuDemagSolverStrategy::Auto;
    switch (plan->gpu_demag_solver_strategy) {
    case FULLMAG_FEM_GPU_DEMAG_SOLVER_STRATEGY_AUTO:
        strategy = fullmag::fem::GpuDemagSolverStrategy::Auto;
        break;
    case FULLMAG_FEM_GPU_DEMAG_SOLVER_STRATEGY_CG_AMG:
        strategy = fullmag::fem::GpuDemagSolverStrategy::CgAmg;
        break;
    case FULLMAG_FEM_GPU_DEMAG_SOLVER_STRATEGY_CUDSS:
        strategy = fullmag::fem::GpuDemagSolverStrategy::Cudss;
        break;
    case FULLMAG_FEM_GPU_DEMAG_SOLVER_STRATEGY_CUDSS_FP32:
        strategy = fullmag::fem::GpuDemagSolverStrategy::CudssFp32;
        break;
    default:
        fullmag_fem_set_global_error(
            "fullmag_fem_backend_create_v6 received unsupported gpu_demag_solver_strategy");
        return nullptr;
    }
    const fullmag_fem_plan_desc_v4 &base_v4 = plan->base;
    if (base_v4.abi_version != FULLMAG_FEM_PLAN_DESC_V4_ABI_VERSION ||
        base_v4.struct_size != sizeof(fullmag_fem_plan_desc_v4) || base_v4.reserved != 0u) {
        fullmag_fem_set_global_error(
            "fullmag_fem_backend_create_v6 base v4 plan ABI version/size/reserved mismatch");
        return nullptr;
    }
    return create_versioned_plan_backend(
        &base_v4.base, adaptive_config, &base_v4.poisson_boundary_marker, strategy);
}

fullmag_fem_backend *fullmag_fem_backend_create_v6_with_nm_markers_v1(
    const fullmag_fem_plan_desc_v5 *plan,
    const fullmag_fem_adaptive_config_v2 *adaptive_config,
    const uint32_t *non_magnetic_solid_markers,
    uint64_t non_magnetic_solid_marker_count)
{
    if (plan == nullptr) {
        fullmag_fem_set_global_error(
            "fullmag_fem_backend_create_v6_with_nm_markers_v1 received null plan");
        return nullptr;
    }
    if (plan->abi_version != FULLMAG_FEM_PLAN_DESC_V5_ABI_VERSION ||
        plan->struct_size != sizeof(fullmag_fem_plan_desc_v5) || plan->reserved != 0u) {
        fullmag_fem_set_global_error(
            "fullmag_fem_backend_create_v6_with_nm_markers_v1 plan ABI version/size/reserved mismatch");
        return nullptr;
    }
    fullmag::fem::GpuDemagSolverStrategy strategy = fullmag::fem::GpuDemagSolverStrategy::Auto;
    switch (plan->gpu_demag_solver_strategy) {
    case FULLMAG_FEM_GPU_DEMAG_SOLVER_STRATEGY_AUTO:
        strategy = fullmag::fem::GpuDemagSolverStrategy::Auto;
        break;
    case FULLMAG_FEM_GPU_DEMAG_SOLVER_STRATEGY_CG_AMG:
        strategy = fullmag::fem::GpuDemagSolverStrategy::CgAmg;
        break;
    case FULLMAG_FEM_GPU_DEMAG_SOLVER_STRATEGY_CUDSS:
        strategy = fullmag::fem::GpuDemagSolverStrategy::Cudss;
        break;
    case FULLMAG_FEM_GPU_DEMAG_SOLVER_STRATEGY_CUDSS_FP32:
        strategy = fullmag::fem::GpuDemagSolverStrategy::CudssFp32;
        break;
    default:
        fullmag_fem_set_global_error(
            "fullmag_fem_backend_create_v6_with_nm_markers_v1 received unsupported gpu_demag_solver_strategy");
        return nullptr;
    }
    const fullmag_fem_plan_desc_v4 &base_v4 = plan->base;
    if (base_v4.abi_version != FULLMAG_FEM_PLAN_DESC_V4_ABI_VERSION ||
        base_v4.struct_size != sizeof(fullmag_fem_plan_desc_v4) || base_v4.reserved != 0u) {
        fullmag_fem_set_global_error(
            "fullmag_fem_backend_create_v6_with_nm_markers_v1 base v4 plan ABI version/size/reserved mismatch");
        return nullptr;
    }
    if (non_magnetic_solid_marker_count > 0u && non_magnetic_solid_markers == nullptr) {
        fullmag_fem_set_global_error(
            "fullmag_fem_backend_create_v6_with_nm_markers_v1 received null markers with non-zero count");
        return nullptr;
    }
    return create_versioned_plan_backend(
        &base_v4.base,
        adaptive_config,
        &base_v4.poisson_boundary_marker,
        strategy,
        non_magnetic_solid_markers,
        non_magnetic_solid_marker_count);
}

fullmag_fem_backend *fullmag_fem_backend_create_v6_with_mtj_ties_v1(
    const fullmag_fem_plan_desc_v5 *plan,
    const fullmag_fem_adaptive_config_v2 *adaptive_config,
    const uint32_t *non_magnetic_solid_markers,
    uint64_t non_magnetic_solid_marker_count,
    const uint32_t *scalar_potential_tie_pairs,
    uint64_t scalar_potential_tie_pair_count)
{
    if (plan == nullptr) {
        fullmag_fem_set_global_error(
            "fullmag_fem_backend_create_v6_with_mtj_ties_v1 received null plan");
        return nullptr;
    }
    if (plan->abi_version != FULLMAG_FEM_PLAN_DESC_V5_ABI_VERSION ||
        plan->struct_size != sizeof(fullmag_fem_plan_desc_v5) || plan->reserved != 0u) {
        fullmag_fem_set_global_error(
            "fullmag_fem_backend_create_v6_with_mtj_ties_v1 plan ABI version/size/reserved mismatch");
        return nullptr;
    }
    fullmag::fem::GpuDemagSolverStrategy strategy = fullmag::fem::GpuDemagSolverStrategy::Auto;
    switch (plan->gpu_demag_solver_strategy) {
    case FULLMAG_FEM_GPU_DEMAG_SOLVER_STRATEGY_AUTO:
        strategy = fullmag::fem::GpuDemagSolverStrategy::Auto;
        break;
    case FULLMAG_FEM_GPU_DEMAG_SOLVER_STRATEGY_CG_AMG:
        strategy = fullmag::fem::GpuDemagSolverStrategy::CgAmg;
        break;
    case FULLMAG_FEM_GPU_DEMAG_SOLVER_STRATEGY_CUDSS:
        strategy = fullmag::fem::GpuDemagSolverStrategy::Cudss;
        break;
    case FULLMAG_FEM_GPU_DEMAG_SOLVER_STRATEGY_CUDSS_FP32:
        strategy = fullmag::fem::GpuDemagSolverStrategy::CudssFp32;
        break;
    default:
        fullmag_fem_set_global_error(
            "fullmag_fem_backend_create_v6_with_mtj_ties_v1 received unsupported gpu_demag_solver_strategy");
        return nullptr;
    }
    const fullmag_fem_plan_desc_v4 &base_v4 = plan->base;
    if (base_v4.abi_version != FULLMAG_FEM_PLAN_DESC_V4_ABI_VERSION ||
        base_v4.struct_size != sizeof(fullmag_fem_plan_desc_v4) || base_v4.reserved != 0u) {
        fullmag_fem_set_global_error(
            "fullmag_fem_backend_create_v6_with_mtj_ties_v1 base v4 plan ABI version/size/reserved mismatch");
        return nullptr;
    }
    if (non_magnetic_solid_marker_count > 0u && non_magnetic_solid_markers == nullptr) {
        fullmag_fem_set_global_error(
            "fullmag_fem_backend_create_v6_with_mtj_ties_v1 received null markers with non-zero count");
        return nullptr;
    }
    if (scalar_potential_tie_pair_count > 0u && scalar_potential_tie_pairs == nullptr) {
        fullmag_fem_set_global_error(
            "fullmag_fem_backend_create_v6_with_mtj_ties_v1 received null tie pairs with non-zero count");
        return nullptr;
    }
    return create_versioned_plan_backend(
        &base_v4.base,
        adaptive_config,
        &base_v4.poisson_boundary_marker,
        strategy,
        non_magnetic_solid_markers,
        non_magnetic_solid_marker_count,
        scalar_potential_tie_pairs,
        scalar_potential_tie_pair_count);
}

static bool validate_plan_desc_v6_prefix(
    const fullmag_fem_plan_desc_v6 *plan,
    const char *entrypoint_name,
    fullmag::fem::GpuDemagSolverStrategy &out_strategy)
{
    if (plan == nullptr) {
        fullmag_fem_set_global_error(std::string(entrypoint_name) + " received null plan");
        return false;
    }
    if (plan->abi_version != FULLMAG_FEM_PLAN_DESC_V6_ABI_VERSION ||
        plan->struct_size != sizeof(fullmag_fem_plan_desc_v6)) {
        fullmag_fem_set_global_error(
            std::string(entrypoint_name) + " plan ABI version/size mismatch");
        return false;
    }
    const fullmag_fem_plan_desc_v5 &base_v5 = plan->base;
    if (base_v5.abi_version != FULLMAG_FEM_PLAN_DESC_V5_ABI_VERSION ||
        base_v5.struct_size != sizeof(fullmag_fem_plan_desc_v5) || base_v5.reserved != 0u) {
        fullmag_fem_set_global_error(
            std::string(entrypoint_name) + " base v5 plan ABI version/size/reserved mismatch");
        return false;
    }
    switch (base_v5.gpu_demag_solver_strategy) {
    case FULLMAG_FEM_GPU_DEMAG_SOLVER_STRATEGY_AUTO:
        out_strategy = fullmag::fem::GpuDemagSolverStrategy::Auto;
        break;
    case FULLMAG_FEM_GPU_DEMAG_SOLVER_STRATEGY_CG_AMG:
        out_strategy = fullmag::fem::GpuDemagSolverStrategy::CgAmg;
        break;
    case FULLMAG_FEM_GPU_DEMAG_SOLVER_STRATEGY_CUDSS:
        out_strategy = fullmag::fem::GpuDemagSolverStrategy::Cudss;
        break;
    case FULLMAG_FEM_GPU_DEMAG_SOLVER_STRATEGY_CUDSS_FP32:
        out_strategy = fullmag::fem::GpuDemagSolverStrategy::CudssFp32;
        break;
    default:
        fullmag_fem_set_global_error(
            std::string(entrypoint_name) + " received unsupported gpu_demag_solver_strategy");
        return false;
    }
    const fullmag_fem_plan_desc_v4 &base_v4 = base_v5.base;
    if (base_v4.abi_version != FULLMAG_FEM_PLAN_DESC_V4_ABI_VERSION ||
        base_v4.struct_size != sizeof(fullmag_fem_plan_desc_v4) || base_v4.reserved != 0u) {
        fullmag_fem_set_global_error(
            std::string(entrypoint_name) + " base v4 plan ABI version/size/reserved mismatch");
        return false;
    }
    return true;
}

fullmag_fem_backend *fullmag_fem_backend_create_v7(
    const fullmag_fem_plan_desc_v6 *plan,
    const fullmag_fem_adaptive_config_v2 *adaptive_config)
{
    fullmag::fem::GpuDemagSolverStrategy strategy = fullmag::fem::GpuDemagSolverStrategy::Auto;
    if (!validate_plan_desc_v6_prefix(plan, "fullmag_fem_backend_create_v7", strategy)) {
        return nullptr;
    }
    const fullmag_fem_plan_desc_v4 &base_v4 = plan->base.base;
    return create_versioned_plan_backend(
        &base_v4.base,
        adaptive_config,
        &base_v4.poisson_boundary_marker,
        strategy,
        nullptr,
        0u,
        nullptr,
        0u,
        plan->vdw_thermo_llb_ext);
}

fullmag_fem_backend *fullmag_fem_backend_create_v7_with_nm_markers_v1(
    const fullmag_fem_plan_desc_v6 *plan,
    const fullmag_fem_adaptive_config_v2 *adaptive_config,
    const uint32_t *non_magnetic_solid_markers,
    uint64_t non_magnetic_solid_marker_count)
{
    fullmag::fem::GpuDemagSolverStrategy strategy = fullmag::fem::GpuDemagSolverStrategy::Auto;
    if (!validate_plan_desc_v6_prefix(
            plan, "fullmag_fem_backend_create_v7_with_nm_markers_v1", strategy)) {
        return nullptr;
    }
    if (non_magnetic_solid_marker_count > 0u && non_magnetic_solid_markers == nullptr) {
        fullmag_fem_set_global_error(
            "fullmag_fem_backend_create_v7_with_nm_markers_v1 received null markers with non-zero count");
        return nullptr;
    }
    const fullmag_fem_plan_desc_v4 &base_v4 = plan->base.base;
    return create_versioned_plan_backend(
        &base_v4.base,
        adaptive_config,
        &base_v4.poisson_boundary_marker,
        strategy,
        non_magnetic_solid_markers,
        non_magnetic_solid_marker_count,
        nullptr,
        0u,
        plan->vdw_thermo_llb_ext);
}

fullmag_fem_backend *fullmag_fem_backend_create_v7_with_mtj_ties_v1(
    const fullmag_fem_plan_desc_v6 *plan,
    const fullmag_fem_adaptive_config_v2 *adaptive_config,
    const uint32_t *non_magnetic_solid_markers,
    uint64_t non_magnetic_solid_marker_count,
    const uint32_t *scalar_potential_tie_pairs,
    uint64_t scalar_potential_tie_pair_count)
{
    fullmag::fem::GpuDemagSolverStrategy strategy = fullmag::fem::GpuDemagSolverStrategy::Auto;
    if (!validate_plan_desc_v6_prefix(
            plan, "fullmag_fem_backend_create_v7_with_mtj_ties_v1", strategy)) {
        return nullptr;
    }
    if (non_magnetic_solid_marker_count > 0u && non_magnetic_solid_markers == nullptr) {
        fullmag_fem_set_global_error(
            "fullmag_fem_backend_create_v7_with_mtj_ties_v1 received null markers with non-zero count");
        return nullptr;
    }
    if (scalar_potential_tie_pair_count > 0u && scalar_potential_tie_pairs == nullptr) {
        fullmag_fem_set_global_error(
            "fullmag_fem_backend_create_v7_with_mtj_ties_v1 received null tie pairs with non-zero count");
        return nullptr;
    }
    const fullmag_fem_plan_desc_v4 &base_v4 = plan->base.base;
    return create_versioned_plan_backend(
        &base_v4.base,
        adaptive_config,
        &base_v4.poisson_boundary_marker,
        strategy,
        non_magnetic_solid_markers,
        non_magnetic_solid_marker_count,
        scalar_potential_tie_pairs,
        scalar_potential_tie_pair_count,
        plan->vdw_thermo_llb_ext);
}

int fullmag_fem_get_regional_field_drive_abi_layout(
    fullmag_fem_regional_field_drive_abi_layout *out_layout)
{
    if (out_layout == nullptr) return FULLMAG_FEM_ERR_INVALID;
    *out_layout = {};
    out_layout->abi_version = FULLMAG_FEM_REGIONAL_FIELD_DRIVE_ABI_VERSION;
    out_layout->struct_size = sizeof(*out_layout);
    out_layout->time_dependence_desc_size = sizeof(fullmag_fem_time_dependence_desc);
    out_layout->field_target_desc_size = sizeof(fullmag_fem_field_target_desc);
    out_layout->spatial_profile_desc_size = sizeof(fullmag_fem_spatial_profile_desc);
    out_layout->regional_field_drive_desc_size = sizeof(fullmag_fem_regional_field_drive_desc);
    out_layout->plan_desc_size = sizeof(fullmag_fem_plan_desc);
    out_layout->plan_regional_field_drives_offset = offsetof(fullmag_fem_plan_desc, regional_field_drives);
    out_layout->plan_regional_field_drive_count_offset = offsetof(fullmag_fem_plan_desc, regional_field_drive_count);
    out_layout->plan_stage_start_time_s_offset = offsetof(fullmag_fem_plan_desc, stage_start_time_s);
    out_layout->step_stats_size = sizeof(fullmag_fem_step_stats);
    out_layout->step_stats_drive_energy_joules_offset = offsetof(fullmag_fem_step_stats, drive_energy_joules);
    out_layout->step_stats_rk_transaction_capture_host_wall_time_ns_offset =
        offsetof(fullmag_fem_step_stats, rk_transaction_capture_host_wall_time_ns);
    out_layout->step_stats_demag_hypre_timed_solve_count_offset =
        offsetof(fullmag_fem_step_stats, demag_hypre_timed_solve_count);
    return FULLMAG_FEM_OK;
}

double fullmag_fem_time_expression_eval_v1(const double *code, uint64_t len, double t_s)
{
    return fullmag_time_expression_eval(code, len, t_s);
}

int fullmag_fem_backend_begin_stage_v2(
    fullmag_fem_backend *handle,
    double segment_start_time_s,
    double waveform_origin_time_s)
{
    if (handle == nullptr || !std::isfinite(segment_start_time_s) ||
        segment_start_time_s < 0.0 || !std::isfinite(waveform_origin_time_s) ||
        waveform_origin_time_s < 0.0 ||
        waveform_origin_time_s > segment_start_time_s) {
        fullmag_fem_set_handle_error(handle, "begin_stage_v2 requires finite non-negative times with waveform origin no later than segment start");
        return FULLMAG_FEM_ERR_INVALID;
    }
    auto &ctx = handle->context;
    const double tolerance = 64.0 * std::numeric_limits<double>::epsilon() *
        std::max({1.0, std::abs(ctx.state.current_time), std::abs(segment_start_time_s)});
    if (std::abs(ctx.state.current_time - segment_start_time_s) > tolerance) {
        fullmag_fem_set_handle_error(handle,
            "begin_stage start time must equal the backend's current absolute time");
        return FULLMAG_FEM_ERR_INVALID;
    }
    ctx.zeeman.stage_start_time_s = waveform_origin_time_s;
    ctx.zeeman.regional_drive_revision += 1;
    ctx.zeeman.h_drive_materialized = false;
    ctx.stepper.workspace.fsal_valid = false;
    ctx.gpu_state.device.rk.fsal_valid = false;
    ctx.gpu_state.device.rk.endpoint_valid = false;
    ctx.gpu_state.device.rk.endpoint_consumed = true;
    ctx.gpu_state.device.rk.endpoint_operator_signature = 0;
    ctx.adaptive_dt.prev_error_norm = 1.0;
    ctx.adaptive_dt.has_prev_error_norm = false;
#if FULLMAG_HAS_MFEM_STACK
    ctx.poisson_demag.fresh_initial_guess_required =
        ctx.demag.enabled && ctx.gpu_state.device.lifecycle.allocated;
    if (auto *fem_bem_workspace = fullmag::fem::demag_fem_bem_workspace(ctx)) {
        fem_bem_workspace->fresh_initial_guess_required = true;
    }
#endif
    std::fill(ctx.zeeman.h_drive_xyz.begin(), ctx.zeeman.h_drive_xyz.end(), 0.0);
    std::fill(ctx.effective_field.h_xyz.begin(), ctx.effective_field.h_xyz.end(), 0.0);
    handle->last_error.clear();
    return FULLMAG_FEM_OK;
}

int fullmag_fem_backend_begin_stage(
    fullmag_fem_backend *handle,
    double stage_start_time_s)
{
    return fullmag_fem_backend_begin_stage_v2(
        handle, stage_start_time_s, stage_start_time_s);
}

int fullmag_fem_backend_reconfigure_hysteresis_stage_v1(
    fullmag_fem_backend *handle,
    const fullmag_fem_hysteresis_stage_config_v1 *config)
{
    if (fullmag::fem::reject_unqualified_mapped_operation(handle, __func__)) {
        return FULLMAG_FEM_ERR_UNAVAILABLE;
    }
    if (handle == nullptr) {
        fullmag_fem_set_global_error(
            "fullmag_fem_backend_reconfigure_hysteresis_stage_v1 received null handle");
        return FULLMAG_FEM_ERR_INVALID;
    }
    if (config == nullptr) {
        fullmag_fem_set_handle_error(
            handle,
            "fullmag_fem_backend_reconfigure_hysteresis_stage_v1 received null config");
        return FULLMAG_FEM_ERR_INVALID;
    }
    if (config->abi_version != FULLMAG_FEM_HYSTERESIS_STAGE_CONFIG_V1_ABI_VERSION ||
        config->struct_size != sizeof(fullmag_fem_hysteresis_stage_config_v1)) {
        fullmag_fem_set_handle_error(
            handle,
            "fullmag_fem_backend_reconfigure_hysteresis_stage_v1 ABI version/size mismatch");
        return FULLMAG_FEM_ERR_INVALID;
    }
    if (config->reserved0 != 0) {
        fullmag_fem_set_handle_error(
            handle,
            "fullmag_fem_backend_reconfigure_hysteresis_stage_v1 reserved0 must be zero");
        return FULLMAG_FEM_ERR_INVALID;
    }
    if ((config->has_external_field != 0 && config->has_external_field != 1) ||
        (config->precession_enabled != 0 && config->precession_enabled != 1) ||
        (config->adaptive_enabled != 0 && config->adaptive_enabled != 1)) {
        fullmag_fem_set_handle_error(
            handle,
            "fullmag_fem_backend_reconfigure_hysteresis_stage_v1 boolean flags must be 0 or 1");
        return FULLMAG_FEM_ERR_INVALID;
    }
    auto &ctx = handle->context;
    if (fullmag::fem::gpu_execution_receipt_attempt_active(
            ctx.gpu_state.execution_receipt)) {
        fullmag_fem_set_handle_error(
            handle,
            "fullmag_fem_backend_reconfigure_hysteresis_stage_v1 cannot reconfigure during an active GPU step attempt");
        return FULLMAG_FEM_ERR_INVALID;
    }
    if (config->has_external_field != 0 &&
        (!std::isfinite(config->external_field_am[0]) ||
         !std::isfinite(config->external_field_am[1]) ||
         !std::isfinite(config->external_field_am[2]))) {
        fullmag_fem_set_handle_error(
            handle,
            "fullmag_fem_backend_reconfigure_hysteresis_stage_v1 external_field_am must be finite");
        return FULLMAG_FEM_ERR_INVALID;
    }
    if (!std::isfinite(config->stage_start_time_s) ||
        config->stage_start_time_s < 0.0 ||
        !std::isfinite(config->waveform_origin_time_s) ||
        config->waveform_origin_time_s < 0.0 ||
        config->waveform_origin_time_s > config->stage_start_time_s) {
        fullmag_fem_set_handle_error(
            handle,
            "fullmag_fem_backend_reconfigure_hysteresis_stage_v1 requires finite non-negative times with waveform origin no later than stage start");
        return FULLMAG_FEM_ERR_INVALID;
    }
    if (!std::isfinite(config->dt_seconds) || config->dt_seconds <= 0.0) {
        fullmag_fem_set_handle_error(
            handle,
            "fullmag_fem_backend_reconfigure_hysteresis_stage_v1 requires positive finite dt_seconds");
        return FULLMAG_FEM_ERR_INVALID;
    }
    std::string error;
    if (!fullmag::fem::validate_relax_stop_config(config->relax_stop, error)) {
        fullmag_fem_set_handle_error(handle, error);
        return FULLMAG_FEM_ERR_INVALID;
    }
    if (config->adaptive_enabled != 0 && config->adaptive_config == nullptr) {
        fullmag_fem_set_handle_error(
            handle,
            "fullmag_fem_backend_reconfigure_hysteresis_stage_v1 requires adaptive_config when adaptive_enabled != 0");
        return FULLMAG_FEM_ERR_INVALID;
    }
    if (config->adaptive_enabled != 0 &&
        ctx.base_plan.integrator != FULLMAG_FEM_INTEGRATOR_RK23_BS &&
        ctx.base_plan.integrator != FULLMAG_FEM_INTEGRATOR_RK45_DP54) {
        fullmag_fem_set_handle_error(
            handle,
            "fullmag_fem_backend_reconfigure_hysteresis_stage_v1 adaptive stepping requires RK23 or RK45 integrator");
        return FULLMAG_FEM_ERR_INVALID;
    }

    const auto saved_adaptive = ctx.adaptive_dt;
    const double saved_dt_seconds = ctx.base_plan.dt_seconds;
    if (config->adaptive_enabled != 0) {
        fullmag_fem_plan_desc tmp_plan{};
        tmp_plan.dt_seconds = config->dt_seconds;
        tmp_plan.adaptive_config = config->adaptive_config;
        ctx.adaptive_dt = {};
        if (!fullmag::fem::initialize_adaptive_dt_plan_fields(ctx, tmp_plan, error) ||
            !fullmag::fem::apply_adaptive_dt_v2_guard_fields(
                ctx, config->adaptive_config_v2, error)) {
            ctx.adaptive_dt = saved_adaptive;
            ctx.base_plan.dt_seconds = saved_dt_seconds;
            fullmag_fem_set_handle_error(handle, error);
            return FULLMAG_FEM_ERR_INVALID;
        }
    } else {
        ctx.base_plan.dt_seconds = config->dt_seconds;
        ctx.adaptive_dt.enabled = false;
        ctx.adaptive_dt.current_dt = config->dt_seconds;
        ctx.adaptive_dt.has_max_spin_rotation = false;
        ctx.adaptive_dt.max_spin_rotation = 0.0;
        ctx.adaptive_dt.has_norm_tolerance = false;
        ctx.adaptive_dt.norm_tolerance = 0.0;
    }

    const bool saved_has_external_field = ctx.zeeman.has_external_field;
    const auto saved_external_field_am = ctx.zeeman.external_field_am;
    auto saved_h_ext_xyz = ctx.zeeman.h_ext_xyz;

    ctx.zeeman.has_external_field = config->has_external_field != 0;
    if (ctx.zeeman.has_external_field) {
        ctx.zeeman.external_field_am = {
            config->external_field_am[0],
            config->external_field_am[1],
            config->external_field_am[2],
        };
    } else {
        ctx.zeeman.external_field_am = {0.0, 0.0, 0.0};
    }
    fullmag::fem::initialize_uniform_zeeman_field(ctx);

    if (ctx.gpu_state.device.lifecycle.allocated) {
        const bool gpu_ext_ok = ctx.zeeman.has_external_field
            ? fullmag::fem::gpu_component_upload_aos(
                  ctx.gpu_state.device.lifecycle,
                  ctx.gpu_state.device.fields.h_ext,
                  ctx.zeeman.h_ext_xyz.data(),
                  static_cast<uint64_t>(ctx.zeeman.h_ext_xyz.size()),
                  "h_ext",
                  ctx.transfer_audit.audit,
                  error)
            : fullmag::fem::gpu_component_zero_device(
                  ctx.gpu_state.device.lifecycle,
                  ctx.gpu_state.device.fields.h_ext,
                  "h_ext",
                  ctx.transfer_audit.audit,
                  error);
        if (!gpu_ext_ok) {
            ctx.zeeman.has_external_field = saved_has_external_field;
            ctx.zeeman.external_field_am = saved_external_field_am;
            ctx.zeeman.h_ext_xyz = std::move(saved_h_ext_xyz);
            ctx.adaptive_dt = saved_adaptive;
            ctx.base_plan.dt_seconds = saved_dt_seconds;
            fullmag_fem_set_handle_error(handle, error);
            return FULLMAG_FEM_ERR_INTERNAL;
        }
    }

    ctx.base_plan.precession_enabled = config->precession_enabled != 0;
    ctx.adaptive_dt.prev_error_norm = 1.0;
    ctx.adaptive_dt.has_prev_error_norm = false;
    ctx.adaptive_dt.rejected_steps = 0;

    ctx.state.step_count = 0;
    ctx.state.current_time = config->stage_start_time_s;
    fullmag::fem::initialize_stage_completion_state(ctx, config->relax_stop);

    // Reset per-stage CPU relaxation iteration history while retaining the
    // cached exchange-mass preconditioner matrix and MFEM operators.
    ctx.relaxation.step_size = 1.0e-6;
    ctx.relaxation.use_bb1 = true;
    ctx.relaxation.reset_consecutive = 0;
    ctx.relaxation.accepted_steps = 0;
    ctx.relaxation.accepted_energy_proof = {};
    ctx.relaxation.nonlinear_cg_direction.clear();
    ctx.relaxation.tangent_plane_prev_direction_xyz.clear();
    ctx.relaxation.cached_current_stats_valid = false;
    ctx.relaxation.cached_current_stats_step = 0;
    ctx.relaxation.cached_current_stats_time = 0.0;
    ctx.relaxation.cached_current_stats = {};
    ctx.relaxation.pgbb_accepted_guard.valid = false;

    // Reset per-stage GPU relaxation history while keeping device buffers and
    // the cached GPU exchange-mass preconditioner workspace intact.
    fullmag::fem::gpu_relax_note_external_state_change(
        ctx.gpu_state.device.relaxation);
    ctx.gpu_state.device.relaxation.nonlinear_cg_direction_valid = false;
    fullmag::fem::gpu_relax_reset_step_diagnostics(
        ctx.gpu_state.device.relaxation);

    ctx.zeeman.stage_start_time_s = config->waveform_origin_time_s;
    ctx.zeeman.regional_drive_revision += 1;
    ctx.zeeman.h_drive_materialized = false;
    ctx.zeeman.host_expression_error.clear();
    ctx.gpu_state.device.regional_drive_cache = {};
    std::fill(ctx.zeeman.h_drive_xyz.begin(), ctx.zeeman.h_drive_xyz.end(), 0.0);
    std::fill(ctx.effective_field.h_xyz.begin(), ctx.effective_field.h_xyz.end(), 0.0);

    ctx.demag.cache_valid = false;
    ctx.demag.last_refresh_time = -1.0;
    ctx.stepper.workspace.fsal_valid = false;
    ctx.stepper.workspace.endpoint_telemetry = {};
    ctx.stepper.attempt_trace.records.clear();

    ctx.gpu_state.device.fields.accepted_observables_valid = false;
    ctx.gpu_state.device.fields.accepted_observables_step = 0;
    ctx.gpu_state.device.rk.fsal_valid = false;
    ctx.gpu_state.device.rk.fsal_time_seconds = 0.0;
    ctx.gpu_state.device.rk.fsal_operator_signature = 0;
    ctx.gpu_state.device.rk.endpoint_valid = false;
    ctx.gpu_state.device.rk.endpoint_consumed = true;
    ctx.gpu_state.device.rk.endpoint_operator_signature = 0;
    fullmag::fem::gpu_demag_predictor_invalidate(
        ctx.gpu_state.device.demag_poisson.predictor);
#if FULLMAG_HAS_MFEM_STACK
    fullmag::fem::gpu_demag_fem_bem_predictor_invalidate(ctx);
    ctx.poisson_demag.fresh_initial_guess_required =
        ctx.demag.enabled && ctx.gpu_state.device.lifecycle.allocated;
    if (auto *fem_bem_workspace = fullmag::fem::demag_fem_bem_workspace(ctx)) {
        fem_bem_workspace->fresh_initial_guess_required = true;
    }
#endif

    {
        std::lock_guard<std::mutex> lock(ctx.gpu_state.execution_receipt.mutex);
        if (ctx.gpu_state.execution_receipt.accounting_valid) {
            ctx.gpu_state.execution_receipt.executed_device_operator_mask = 0;
            ctx.gpu_state.execution_receipt.executed_host_operator_mask = 0;
            ctx.gpu_state.execution_receipt.executed_unknown_operator_mask = 0;
            ctx.gpu_state.execution_receipt.fallback_count = 0;
            ctx.gpu_state.execution_receipt.accepted_step_count = 0;
            ctx.gpu_state.execution_receipt.rejected_attempt_count = 0;
            ctx.gpu_state.execution_receipt.failed_attempt_count = 0;
            ctx.gpu_state.execution_receipt.hot_loop_compute_h2d_bytes = 0;
            ctx.gpu_state.execution_receipt.hot_loop_compute_d2h_bytes = 0;
            ctx.gpu_state.execution_receipt.hot_loop_compute_host_sync_count = 0;
        }
    }

    handle->last_error.clear();
    fullmag_fem_clear_global_error();
    return FULLMAG_FEM_OK;
}

int fullmag_fem_backend_set_uniform_damping_v1(
    fullmag_fem_backend *handle,
    double alpha)
{
    if (handle == nullptr) {
        fullmag_fem_set_global_error(
            "fullmag_fem_backend_set_uniform_damping_v1 received null handle");
        return FULLMAG_FEM_ERR_INVALID;
    }
    if (!std::isfinite(alpha) || alpha < 0.0) {
        fullmag_fem_set_handle_error(
            handle,
            "fullmag_fem_backend_set_uniform_damping_v1 requires finite nonnegative alpha");
        return FULLMAG_FEM_ERR_INVALID;
    }
    auto &ctx = handle->context;
    if (fullmag::fem::gpu_execution_receipt_attempt_active(
            ctx.gpu_state.execution_receipt)) {
        fullmag_fem_set_handle_error(
            handle,
            "fullmag_fem_backend_set_uniform_damping_v1 cannot update damping during an active GPU step attempt");
        return FULLMAG_FEM_ERR_INVALID;
    }
    if (!ctx.material_fields.alpha_field.empty()) {
        fullmag_fem_set_handle_error(
            handle,
            "fullmag_fem_backend_set_uniform_damping_v1 is unsupported when per-node alpha_field is present");
        return FULLMAG_FEM_ERR_INVALID;
    }
    if (ctx.material_fields.material.damping == alpha) {
        handle->last_error.clear();
        fullmag_fem_clear_global_error();
        return FULLMAG_FEM_OK;
    }
    const double saved_damping = ctx.material_fields.material.damping;
    ctx.material_fields.material.damping = alpha;
    if (ctx.gpu_state.device.lifecycle.allocated) {
        std::string error;
        if (!fullmag::fem::gpu_state_update_uniform_alpha(
                ctx.gpu_state.device,
                alpha,
                ctx.transfer_audit.audit,
                error)) {
            ctx.material_fields.material.damping = saved_damping;
            fullmag_fem_set_handle_error(handle, error);
            return FULLMAG_FEM_ERR_INTERNAL;
        }
    }
    ctx.stepper.workspace.fsal_valid = false;
    ctx.relaxation.cached_current_stats_valid = false;
    ctx.gpu_state.device.fields.accepted_observables_valid = false;
    handle->last_error.clear();
    fullmag_fem_clear_global_error();
    return FULLMAG_FEM_OK;
}

int fullmag_fem_backend_supervisor_alloc_ring_v1(
    fullmag_fem_backend *handle,
    uint32_t slot_count)
{
    if (fullmag::fem::reject_unqualified_mapped_operation(handle, __func__)) {
        return FULLMAG_FEM_ERR_UNAVAILABLE;
    }
    if (handle == nullptr) {
        fullmag_fem_set_global_error(
            "fullmag_fem_backend_supervisor_alloc_ring_v1 received null handle");
        return FULLMAG_FEM_ERR_INVALID;
    }
    if (handle->context.base_plan.fe_order == 2u) {
        fullmag_fem_set_handle_error(handle, "P2 magnetization does not support hysteresis supervisor");
        return FULLMAG_FEM_ERR_UNAVAILABLE;
    }
    std::string error;
    const int rc = fullmag::fem::supervisor_alloc_ring(handle->context, slot_count, error);
    if (rc != FULLMAG_FEM_OK) {
        fullmag_fem_set_handle_error(handle, error);
        return rc;
    }
    handle->last_error.clear();
    fullmag_fem_clear_global_error();
    return FULLMAG_FEM_OK;
}

int fullmag_fem_backend_supervisor_save_slot_v1(
    fullmag_fem_backend *handle,
    uint32_t slot)
{
    if (handle == nullptr) {
        fullmag_fem_set_global_error(
            "fullmag_fem_backend_supervisor_save_slot_v1 received null handle");
        return FULLMAG_FEM_ERR_INVALID;
    }
    std::string error;
    const int rc = fullmag::fem::supervisor_save_slot(handle->context, slot, error);
    if (rc != FULLMAG_FEM_OK) {
        fullmag_fem_set_handle_error(handle, error);
        return rc;
    }
    handle->last_error.clear();
    fullmag_fem_clear_global_error();
    return FULLMAG_FEM_OK;
}

int fullmag_fem_backend_supervisor_restore_slot_v1(
    fullmag_fem_backend *handle,
    uint32_t slot)
{
    if (handle == nullptr) {
        fullmag_fem_set_global_error(
            "fullmag_fem_backend_supervisor_restore_slot_v1 received null handle");
        return FULLMAG_FEM_ERR_INVALID;
    }
    std::string error;
    const int rc = fullmag::fem::supervisor_restore_slot(handle->context, slot, error);
    if (rc != FULLMAG_FEM_OK) {
        fullmag_fem_set_handle_error(handle, error);
        return rc;
    }
    handle->last_error.clear();
    fullmag_fem_clear_global_error();
    return FULLMAG_FEM_OK;
}

int fullmag_fem_backend_supervisor_perturb_v1(
    fullmag_fem_backend *handle,
    double angle_rad,
    uint32_t mode_flags,
    uint64_t seed)
{
    if (fullmag::fem::reject_unqualified_mapped_operation(handle, __func__)) {
        return FULLMAG_FEM_ERR_UNAVAILABLE;
    }
    if (handle == nullptr) {
        fullmag_fem_set_global_error(
            "fullmag_fem_backend_supervisor_perturb_v1 received null handle");
        return FULLMAG_FEM_ERR_INVALID;
    }
    if (handle->context.base_plan.fe_order == 2u) {
        fullmag_fem_set_handle_error(handle, "P2 magnetization does not support hysteresis perturbations");
        return FULLMAG_FEM_ERR_UNAVAILABLE;
    }
    std::string error;
    const int rc = fullmag::fem::supervisor_perturb(
        handle->context, angle_rad, mode_flags, seed, error);
    if (rc != FULLMAG_FEM_OK) {
        fullmag_fem_set_handle_error(handle, error);
        return rc;
    }
    handle->last_error.clear();
    fullmag_fem_clear_global_error();
    return FULLMAG_FEM_OK;
}

int fullmag_fem_backend_supervisor_prepare_thermal_v1(
    fullmag_fem_backend *handle)
{
    if (fullmag::fem::reject_unqualified_mapped_operation(handle, __func__)) {
        return FULLMAG_FEM_ERR_UNAVAILABLE;
    }
    if (handle == nullptr) {
        fullmag_fem_set_global_error(
            "fullmag_fem_backend_supervisor_prepare_thermal_v1 received null handle");
        return FULLMAG_FEM_ERR_INVALID;
    }
    if (handle->context.base_plan.fe_order == 2u) {
        fullmag_fem_set_handle_error(handle, "P2 magnetization does not support thermal noise");
        return FULLMAG_FEM_ERR_UNAVAILABLE;
    }
    std::string error;
    const int rc = fullmag::fem::supervisor_prepare_thermal(handle->context, error);
    if (rc != FULLMAG_FEM_OK) {
        fullmag_fem_set_handle_error(handle, error);
        return rc;
    }
    handle->last_error.clear();
    fullmag_fem_clear_global_error();
    return FULLMAG_FEM_OK;
}

int fullmag_fem_backend_set_thermal_interval_offset_v1(
    fullmag_fem_backend *handle, uint64_t interval_offset)
{
    if (handle == nullptr) return FULLMAG_FEM_ERR_INVALID;
    auto &ctx = handle->context;
    if (ctx.state.step_count != 0u ||
        fullmag::fem::gpu_execution_receipt_attempt_active(ctx.gpu_state.execution_receipt)) {
        fullmag_fem_set_handle_error(handle, "thermal interval offset must be bound before stepping");
        return FULLMAG_FEM_ERR_INVALID;
    }
    ctx.thermal_brown.interval_offset = interval_offset;
    ctx.thermal_brown.raw_draw_valid = false;
    ctx.gpu_state.device.fields.h_therm_cache_valid = false;
    return FULLMAG_FEM_OK;
}

int fullmag_fem_backend_set_thermal_v1(
    fullmag_fem_backend *handle,
    double temperature_k,
    uint64_t thermal_seed)
{
    if ((temperature_k != 0.) &&
        fullmag::fem::reject_unqualified_mapped_operation(handle, __func__)) {
        return FULLMAG_FEM_ERR_UNAVAILABLE;
    }
    if (handle == nullptr) {
        fullmag_fem_set_global_error(
            "fullmag_fem_backend_set_thermal_v1 received null handle");
        return FULLMAG_FEM_ERR_INVALID;
    }
    if (handle->context.base_plan.fe_order == 2u && temperature_k != 0.0) {
        fullmag_fem_set_handle_error(handle, "P2 magnetization does not support thermal noise");
        return FULLMAG_FEM_ERR_UNAVAILABLE;
    }
    std::string error;
    const int rc = fullmag::fem::supervisor_set_thermal(
        handle->context, temperature_k, thermal_seed, error);
    if (rc != FULLMAG_FEM_OK) {
        fullmag_fem_set_handle_error(handle, error);
        return rc;
    }
    handle->last_error.clear();
    fullmag_fem_clear_global_error();
    return FULLMAG_FEM_OK;
}

int fullmag_fem_backend_set_integrator_v1(
    fullmag_fem_backend *handle,
    fullmag_fem_integrator integrator)
{
    if (handle == nullptr) {
        fullmag_fem_set_global_error(
            "fullmag_fem_backend_set_integrator_v1 received null handle");
        return FULLMAG_FEM_ERR_INVALID;
    }
    std::string error;
    const int rc = fullmag::fem::supervisor_set_integrator(
        handle->context, integrator, error);
    if (rc != FULLMAG_FEM_OK) {
        fullmag_fem_set_handle_error(handle, error);
        return rc;
    }
    handle->last_error.clear();
    fullmag_fem_clear_global_error();
    return FULLMAG_FEM_OK;
}

int fullmag_fem_backend_set_gpu_execution_request_v1(
    fullmag_fem_backend *handle,
    fullmag_fem_gpu_execution_request_v1 request)
{
    if ((request == FULLMAG_FEM_GPU_EXECUTION_REQUEST_STRICT_DEVICE) &&
        fullmag::fem::reject_unqualified_mapped_operation(handle, __func__)) {
        return FULLMAG_FEM_ERR_UNAVAILABLE;
    }
    if (handle == nullptr) {
        fullmag_fem_set_global_error(
            "fullmag_fem_backend_set_gpu_execution_request_v1 received null handle");
        return FULLMAG_FEM_ERR_INVALID;
    }
    if (handle->context.base_plan.fe_order == 2u && request == FULLMAG_FEM_GPU_EXECUTION_REQUEST_STRICT_DEVICE) {
        fullmag_fem_set_handle_error(handle, "P2 magnetization does not support GPU execution");
        return FULLMAG_FEM_ERR_INVALID;
    }
    if (request != FULLMAG_FEM_GPU_EXECUTION_REQUEST_COMPATIBILITY &&
        request != FULLMAG_FEM_GPU_EXECUTION_REQUEST_STRICT_DEVICE) {
        fullmag_fem_set_handle_error(
            handle,
            "fullmag_fem_backend_set_gpu_execution_request_v1 received unsupported request");
        return FULLMAG_FEM_ERR_INVALID;
    }
    if (fullmag::fem::gpu_execution_receipt_attempt_active(
            handle->context.gpu_state.execution_receipt)) {
        fullmag_fem_set_handle_error(
            handle,
            "fullmag_fem_backend_set_gpu_execution_request_v1 cannot change policy during an active attempt");
        return FULLMAG_FEM_ERR_INVALID;
    }
    handle->context.gpu_state.execution_request = request;
    handle->last_error.clear();
    fullmag_fem_clear_global_error();
    return FULLMAG_FEM_OK;
}

int fullmag_fem_backend_reconfigure_regional_field_drives(
    fullmag_fem_backend *handle,
    const fullmag_fem_regional_field_drive_desc *drives,
    uint64_t drive_count,
    double stage_start_time_s)
{
    if ((drive_count != 0) &&
        fullmag::fem::reject_unqualified_mapped_operation(handle, __func__)) {
        return FULLMAG_FEM_ERR_UNAVAILABLE;
    }
    if (handle == nullptr || !std::isfinite(stage_start_time_s) ||
        ((drive_count == 0) != (drives == nullptr))) {
        fullmag_fem_set_handle_error(handle, "regional drive reconfigure requires valid handle, time, and null/count pair");
        return FULLMAG_FEM_ERR_INVALID;
    }
    auto &ctx = handle->context;
    if (fullmag::fem::gpu_execution_receipt_attempt_active(
            ctx.gpu_state.execution_receipt)) {
        fullmag_fem_set_handle_error(
            handle,
            "fullmag_fem_backend_reconfigure_regional_field_drives cannot reconfigure during an active GPU step attempt");
        return FULLMAG_FEM_ERR_INVALID;
    }

    auto saved_drives = ctx.zeeman.regional_drives;
    const double saved_stage_start_time_s = ctx.zeeman.stage_start_time_s;
    auto saved_h_drive_xyz = ctx.zeeman.h_drive_xyz;
    const bool saved_h_drive_materialized = ctx.zeeman.h_drive_materialized;
    const double saved_last_evaluation_time_s = ctx.zeeman.last_evaluation_time_s;
    const uint64_t saved_last_materialized_revision = ctx.zeeman.last_materialized_revision;
    const double saved_last_materialized_stage_start_time_s =
        ctx.zeeman.last_materialized_stage_start_time_s;
    auto restore_zeeman_state = [&]() {
        ctx.zeeman.regional_drives = std::move(saved_drives);
        ctx.zeeman.stage_start_time_s = saved_stage_start_time_s;
        ctx.zeeman.h_drive_xyz = std::move(saved_h_drive_xyz);
        ctx.zeeman.h_drive_materialized = saved_h_drive_materialized;
        ctx.zeeman.last_evaluation_time_s = saved_last_evaluation_time_s;
        ctx.zeeman.last_materialized_revision = saved_last_materialized_revision;
        ctx.zeeman.last_materialized_stage_start_time_s =
            saved_last_materialized_stage_start_time_s;
    };

    fullmag_fem_plan_desc plan{};
    plan.regional_field_drives = drives;
    plan.regional_field_drive_count = drive_count;
    plan.stage_start_time_s = stage_start_time_s;
    std::string error;
    if (!fullmag::fem::copy_regional_field_drive_plan(ctx, plan, error) ||
        !fullmag::fem::project_regional_field_drive_bases(ctx, error)) {
        restore_zeeman_state();
        fullmag_fem_set_handle_error(handle, error);
        return FULLMAG_FEM_ERR_INVALID;
    }
#if FULLMAG_HAS_CUDA_RUNTIME
    if (ctx.gpu_state.device.lifecycle.allocated &&
        !fullmag::fem::gpu_regional_field_drive_upload(ctx, error)) {
        restore_zeeman_state();
        fullmag_fem_set_handle_error(handle, error);
        return FULLMAG_FEM_ERR_INTERNAL;
    }
#endif
    ctx.zeeman.regional_drive_revision += 1;
    ctx.zeeman.h_drive_materialized = false;
    ctx.stepper.workspace.fsal_valid = false;
    fullmag::fem::gpu_relax_note_external_state_change(
        ctx.gpu_state.device.relaxation);
    fullmag::fem::gpu_demag_predictor_invalidate(
        ctx.gpu_state.device.demag_poisson.predictor);
#if FULLMAG_HAS_MFEM_STACK
    fullmag::fem::gpu_demag_fem_bem_predictor_invalidate(ctx);
#endif
    ctx.gpu_state.device.rk.fsal_valid = false;
    ctx.gpu_state.device.rk.fsal_time_seconds = 0.0;
    ctx.gpu_state.device.rk.fsal_operator_signature = 0;
    ctx.gpu_state.device.rk.endpoint_valid = false;
    ctx.gpu_state.device.rk.endpoint_consumed = true;
    ctx.gpu_state.device.rk.endpoint_operator_signature = 0;
    ctx.adaptive_dt.prev_error_norm = 1.0;
    ctx.adaptive_dt.has_prev_error_norm = false;
    std::fill(ctx.effective_field.h_xyz.begin(), ctx.effective_field.h_xyz.end(), 0.0);
    handle->last_error.clear();
    return FULLMAG_FEM_OK;
}

int fullmag_fem_backend_invalidate_fsal(fullmag_fem_backend *handle)
{
    if (handle == nullptr) {
        return FULLMAG_FEM_ERR_INVALID;
    }
    auto &ctx = handle->context;
    ctx.stepper.workspace.fsal_valid = false;
#if FULLMAG_HAS_CUDA_RUNTIME
    fullmag::fem::gpu_relax_note_external_state_change(
        ctx.gpu_state.device.relaxation);
    ctx.gpu_state.device.rk.fsal_valid = false;
#endif
    fullmag::fem::gpu_demag_predictor_invalidate(
        ctx.gpu_state.device.demag_poisson.predictor);
#if FULLMAG_HAS_MFEM_STACK
    fullmag::fem::gpu_demag_fem_bem_predictor_invalidate(ctx);
#endif
    ctx.gpu_state.device.rk.endpoint_valid = false;
    ctx.gpu_state.device.rk.endpoint_consumed = true;
    ctx.gpu_state.device.rk.endpoint_operator_signature = 0;
    ctx.adaptive_dt.prev_error_norm = 1.0;
    ctx.adaptive_dt.has_prev_error_norm = false;
    handle->last_error.clear();
    return FULLMAG_FEM_OK;
}

int fullmag_fem_backend_set_dmi_normal_field_v1(
    fullmag_fem_backend *handle,
    const double *nx,
    const double *ny,
    const double *nz,
    uint64_t len)
{
    if (fullmag::fem::reject_unqualified_mapped_operation(handle, __func__)) {
        return FULLMAG_FEM_ERR_UNAVAILABLE;
    }
    if (handle == nullptr) {
        fullmag_fem_set_global_error(
            "fullmag_fem_backend_set_dmi_normal_field_v1 received null handle");
        return FULLMAG_FEM_ERR_INVALID;
    }
    if (handle->context.base_plan.fe_order == 2u) {
        fullmag_fem_set_handle_error(handle, "P2 magnetization does not support DMI");
        return FULLMAG_FEM_ERR_UNAVAILABLE;
    }
    handle->last_error.clear();
    fullmag_fem_clear_global_error();
    auto &ctx = handle->context;
    const auto prev_nx = ctx.dmi.interface_normal_x_field;
    const auto prev_ny = ctx.dmi.interface_normal_y_field;
    const auto prev_nz = ctx.dmi.interface_normal_z_field;
    std::string error;
    if (!fullmag::fem::set_dmi_interface_normal_field(ctx, nx, ny, nz, len, error)) {
        fullmag_fem_set_handle_error(handle, error);
        return FULLMAG_FEM_ERR_INVALID;
    }
#if FULLMAG_HAS_MFEM_STACK
    if (ctx.dmi.workspace != nullptr) {
        ctx.dmi.workspace->interfacial_csr_cache.valid = false;
    }
#endif
    if (ctx.gpu_state.device.lifecycle.allocated) {
        if (!fullmag::fem::context_upload_mfem_dmi_to_gpu_state(ctx, error)) {
            ctx.dmi.interface_normal_x_field = prev_nx;
            ctx.dmi.interface_normal_y_field = prev_ny;
            ctx.dmi.interface_normal_z_field = prev_nz;
            std::string rollback_err;
            (void)fullmag::fem::context_upload_mfem_dmi_to_gpu_state(ctx, rollback_err);
            fullmag_fem_set_handle_error(handle, error);
            return FULLMAG_FEM_ERR_INTERNAL;
        }
    }
    fullmag::fem::gpu_relax_invalidate_accepted_evaluation(ctx.gpu_state.device.relaxation);
    ctx.stepper.workspace.fsal_valid = false;
    ctx.gpu_state.device.rk.fsal_valid = false;
#if FULLMAG_HAS_MFEM_STACK
    const bool skip_eager_host_refresh =
        ctx.poisson_demag.gpu_demag_mode == FULLMAG_FEM_GPU_DEMAG_DEVICE_HYPRE_POISSON ||
        ctx.poisson_demag.gpu_demag_mode == FULLMAG_FEM_GPU_DEMAG_DEVICE_HYPRE_FEM_BEM;
    if (!skip_eager_host_refresh && ctx.mfem_context.ready) {
        if (!fullmag::fem::context_refresh_exchange_field_mfem(ctx, error)) {
            fullmag_fem_set_handle_error(handle, error);
            return FULLMAG_FEM_ERR_INTERNAL;
        }
        if (ctx.gpu_state.device.lifecycle.allocated &&
            ctx.effective_field.h_xyz.size() == static_cast<size_t>(ctx.mesh.magnetization_dof_count()) * 3u) {
            if (!fullmag::fem::gpu_state_upload_effective_fields_aos(
                    ctx.gpu_state.device,
                    ctx.exchange.h_xyz.data(),
                    ctx.demag.h_xyz.data(),
                    ctx.zeeman.h_ext_xyz.data(),
                    ctx.effective_field.h_xyz.data(),
                    static_cast<uint64_t>(ctx.effective_field.h_xyz.size()),
                    ctx.transfer_audit.audit,
                    error) ||
                !fullmag::fem::gpu_state_upload_local_vector_fields_aos(
                    ctx.gpu_state.device,
                    ctx.anisotropy.h_uniaxial_xyz.data(),
                    ctx.anisotropy.h_cubic_xyz.data(),
                    ctx.dmi.h_interfacial_xyz.data(),
                    ctx.dmi.h_bulk_xyz.data(),
                    ctx.oersted.h_basis_per_ampere_xyz.data(),
                    ctx.oersted.h_xyz.data(),
                    ctx.thermal_brown.h_xyz.data(),
                    ctx.magnetoelastic.h_xyz.data(),
                    static_cast<uint64_t>(ctx.effective_field.h_xyz.size()),
                    ctx.transfer_audit.audit,
                    error)) {
                fullmag_fem_set_handle_error(handle, error);
                return FULLMAG_FEM_ERR_INTERNAL;
            }
        }
    }
#endif
    return FULLMAG_FEM_OK;
}

int fullmag_fem_backend_set_stage_oersted_callback_v1(
    fullmag_fem_backend *handle,
    const fullmag_fem_stage_oersted_callback_v1 *callback)
{
    if ((callback != nullptr) &&
        fullmag::fem::reject_unqualified_mapped_operation(handle, __func__)) {
        return FULLMAG_FEM_ERR_UNAVAILABLE;
    }
    if (handle == nullptr) {
        fullmag_fem_set_global_error(
            "fullmag_fem_backend_set_stage_oersted_callback_v1 received null handle");
        return FULLMAG_FEM_ERR_INVALID;
    }
    if (handle->context.base_plan.fe_order == 2u && callback) {
        fullmag_fem_set_handle_error(handle, "P2 magnetization does not support Oersted callbacks");
        return FULLMAG_FEM_ERR_UNAVAILABLE;
    }
    std::string error;
    if (!fullmag::fem::configure_oersted_stage_callback(
            handle->context, callback, error)) {
        fullmag_fem_set_handle_error(handle, error);
        return FULLMAG_FEM_ERR_INVALID;
    }
    handle->last_error.clear();
    fullmag_fem_clear_global_error();
    return FULLMAG_FEM_OK;
}

int fullmag_fem_backend_set_oersted_scaled_field_v1(
    fullmag_fem_backend *handle,
    const double *basis_h_xyz,
    uint64_t basis_h_len,
    const fullmag_fem_sot_envelope_desc *envelope)
{
    if (fullmag::fem::reject_unqualified_mapped_operation(handle, __func__)) {
        return FULLMAG_FEM_ERR_UNAVAILABLE;
    }
    if (handle == nullptr) {
        fullmag_fem_set_global_error(
            "fullmag_fem_backend_set_oersted_scaled_field_v1 received null handle");
        return FULLMAG_FEM_ERR_INVALID;
    }
    if (handle->context.base_plan.fe_order == 2u) {
        fullmag_fem_set_handle_error(handle, "P2 magnetization does not support scaled Oersted fields");
        return FULLMAG_FEM_ERR_UNAVAILABLE;
    }
    std::string error;
    if (!fullmag::fem::configure_oersted_scaled_field(
            handle->context, basis_h_xyz, basis_h_len, envelope, error)) {
        fullmag_fem_set_handle_error(handle, error);
        return FULLMAG_FEM_ERR_INVALID;
    }
    handle->last_error.clear();
    fullmag_fem_clear_global_error();
    return FULLMAG_FEM_OK;
}

int fullmag_fem_backend_set_stage_transport_callback_v1(
    fullmag_fem_backend *handle,
    const fullmag_fem_stage_transport_callback_v1 *callback)
{
    if ((callback != nullptr) &&
        fullmag::fem::reject_unqualified_mapped_operation(handle, __func__)) {
        return FULLMAG_FEM_ERR_UNAVAILABLE;
    }
    if (handle == nullptr) {
        fullmag_fem_set_global_error(
            "fullmag_fem_backend_set_stage_transport_callback_v1 received null handle");
        return FULLMAG_FEM_ERR_INVALID;
    }
    if (handle->context.base_plan.fe_order == 2u && callback) {
        fullmag_fem_set_handle_error(handle, "P2 magnetization does not support transport callbacks");
        return FULLMAG_FEM_ERR_UNAVAILABLE;
    }
    std::string error;
    if (!fullmag::fem::configure_transport_stage_callback(
            handle->context, callback, error)) {
        fullmag_fem_set_handle_error(handle, error);
        return FULLMAG_FEM_ERR_INVALID;
    }
    handle->last_error.clear();
    fullmag_fem_clear_global_error();
    return FULLMAG_FEM_OK;
}

static int fullmag_fem_backend_step_impl(
    fullmag_fem_backend *handle,
    double dt_seconds,
    fullmag_fem_step_stats *out_stats,
    bool bounded_rk45_stage_end
) {
    if (handle == nullptr || out_stats == nullptr) {
        fullmag_fem_set_handle_error(
            handle,
            "fullmag_fem_backend_step requires non-null handle and out_stats");
        return FULLMAG_FEM_ERR_INVALID;
    }

    const auto &thermal = handle->context.thermal_brown;
    // The accepted interval after this step must also be representable.
    // Reject before opening a transaction or publishing a random field.
    if (thermal.temperature > 0.0 &&
        handle->context.state.step_count >=
            std::numeric_limits<uint64_t>::max() - thermal.interval_offset) {
        fullmag_fem_set_handle_error(handle, "thermal interval counter would overflow");
        return FULLMAG_FEM_ERR_INVALID;
    }

    if (bounded_rk45_stage_end &&
        (!handle->context.adaptive_dt.enabled ||
         handle->context.base_plan.integrator != FULLMAG_FEM_INTEGRATOR_RK45_DP54 ||
         !std::isfinite(dt_seconds) || dt_seconds <= 0.0 ||
         dt_seconds >= handle->context.adaptive_dt.dt_min)) {
        fullmag_fem_set_handle_error(handle, "bounded RK45 stage end requires an adaptive RK45 interval below dt_min");
        return FULLMAG_FEM_ERR_INVALID;
    }
    handle->last_error.clear();
    // A non-finite time factor met outside a step (observables) does not poison
    // the step; one met inside the step is reported even when the step also
    // failed for another reason (an adaptive controller hitting dt_min on NaN).
    handle->context.zeeman.host_expression_error.clear();
    handle->context.relaxation.accepted_energy_proof = {};
    // The classification belongs to this public attempt and never leaks into
    // subsequent ordinary steps, including after an interruption or failure.
    struct ScopedBoundedAttempt {
        fullmag::fem::AdaptiveDtRuntimeState &state;
        bool previous;
        ~ScopedBoundedAttempt() { state.bounded_rk45_stage_end = previous; }
    } bounded_guard{handle->context.adaptive_dt, handle->context.adaptive_dt.bounded_rk45_stage_end};
    handle->context.adaptive_dt.bounded_rk45_stage_end = bounded_rk45_stage_end;
    const int status =
        fullmag::fem::run_backend_step(
            handle->context,
            dt_seconds,
            *out_stats,
            handle->last_error);
    if (!handle->context.zeeman.host_expression_error.empty()) {
        // A host-expression drive (mask term) produced a non-finite time factor.
        fullmag_fem_set_handle_error(handle, handle->context.zeeman.host_expression_error);
        handle->context.zeeman.host_expression_error.clear();
        return FULLMAG_FEM_ERR_INVALID;
    }
    if (status == FULLMAG_FEM_OK) {
        apply_demag_solver_policy_to_step_stats(handle->context, *out_stats);
    }
    if (status != FULLMAG_FEM_OK && !handle->last_error.empty()) {
        fullmag_fem_set_handle_error(handle, handle->last_error);
    }
    return status;
}

int fullmag_fem_backend_step(
    fullmag_fem_backend *handle, double dt_seconds, fullmag_fem_step_stats *out_stats)
{
    return fullmag_fem_backend_step_impl(handle, dt_seconds, out_stats, false);
}

int fullmag_fem_backend_step_bounded_rk45_stage_end(
    fullmag_fem_backend *handle, double dt_seconds, fullmag_fem_step_stats *out_stats)
{
    return fullmag_fem_backend_step_impl(handle, dt_seconds, out_stats, true);
}

int fullmag_fem_backend_relax_step(
    fullmag_fem_backend *handle,
    fullmag_fem_relax_algorithm algorithm,
    fullmag_fem_step_stats *out_stats
) {
    if (handle == nullptr || out_stats == nullptr) {
        fullmag_fem_set_handle_error(
            handle,
            "fullmag_fem_backend_relax_step requires non-null handle and out_stats");
        return FULLMAG_FEM_ERR_INVALID;
    }

    handle->last_error.clear();
    handle->context.relaxation.accepted_energy_proof = {};
    const int status =
        fullmag::fem::run_backend_relaxation_step(
            handle->context,
            algorithm,
            *out_stats,
            handle->last_error);
    if (status == FULLMAG_FEM_OK) {
        apply_demag_solver_policy_to_step_stats(handle->context, *out_stats);
    }
    if (status != FULLMAG_FEM_OK && !handle->last_error.empty()) {
        fullmag_fem_set_handle_error(handle, handle->last_error);
    }
    return status;
}

int fullmag_fem_backend_copy_mapped_dg0_measures_v1(
    fullmag_fem_backend *handle,
    double *out_volumes_m3,
    double *out_moments_am2,
    uint64_t count
) {
    if (!handle || !out_volumes_m3 || !out_moments_am2 || out_volumes_m3 == out_moments_am2 ||
        count != handle->context.mesh.magnetization_dof_count()) {
        fullmag_fem_set_handle_error(handle, "Invalid full-size DG0 V/W output buffers");
        return FULLMAG_FEM_ERR_INVALID;
    }
    try {
        std::string error;
        std::vector<double> moments;
        if (!fullmag::fem::mapped_dg0_magnetic_measures(handle->context, moments, error)) {
            fullmag_fem_set_handle_error(handle, error);
            return FULLMAG_FEM_ERR_UNAVAILABLE;
        }
        const auto &volumes = handle->context.integration_weights.mfem_lumped_mass;
        std::copy(volumes.begin(), volumes.end(), out_volumes_m3);
        std::copy(moments.begin(), moments.end(), out_moments_am2);
        return FULLMAG_FEM_OK;
    } catch (const std::exception &e) {
        fullmag_fem_set_handle_error(handle, e.what());
    } catch (...) {
        fullmag_fem_set_handle_error(handle, "DG0 V/W export failed");
    }
    return FULLMAG_FEM_ERR_UNAVAILABLE;
}

int fullmag_fem_backend_mapped_dg0_stationarity_v1(
    fullmag_fem_backend *handle,
    double *out_max_torque_apm,
    double *out_upper_apm
) {
    if (!handle || !out_max_torque_apm || !out_upper_apm || out_max_torque_apm == out_upper_apm) {
        fullmag_fem_set_handle_error(handle, "Invalid DG0 torque output buffers");
        return FULLMAG_FEM_ERR_INVALID;
    }
    try {
        std::string error;
        double torque = 0., upper = 0.;
        if (!fullmag::fem::mapped_dg0_stationarity(handle->context, torque, upper, error)) {
            fullmag_fem_set_handle_error(handle, error);
            return FULLMAG_FEM_ERR_UNAVAILABLE;
        }
        *out_max_torque_apm = torque;
        *out_upper_apm = upper;
        return FULLMAG_FEM_OK;
    } catch (const std::exception &e) {
        fullmag_fem_set_handle_error(handle, e.what());
    } catch (...) {
        fullmag_fem_set_handle_error(handle, "DG0 stationarity measurement failed");
    }
    return FULLMAG_FEM_ERR_UNAVAILABLE;
}

int fullmag_fem_backend_set_interrupt_poll(
    fullmag_fem_backend *handle,
    fullmag_fem_interrupt_poll_fn poll_fn,
    void *user_data
) {
    if (handle == nullptr) {
        fullmag_fem_set_global_error("fullmag_fem_backend_set_interrupt_poll received null handle");
        return FULLMAG_FEM_ERR_INVALID;
    }
    fullmag::fem::set_interrupt_poll(handle->context, poll_fn, user_data);
    return FULLMAG_FEM_OK;
}

int fullmag_fem_backend_set_gpu_bb_preconditioner(
    fullmag_fem_backend *handle, uint32_t policy)
{
    if (handle == nullptr) {
        fullmag_fem_set_global_error("GPU BB preconditioner setter received null handle");
        return FULLMAG_FEM_ERR_INVALID;
    }
    if (policy > 2u || handle->context.state.step_count != 0u ||
        handle->context.relaxation.accepted_steps != 0u) {
        fullmag_fem_set_handle_error(handle,
            "GPU BB preconditioner requires a valid policy before the first step");
        return FULLMAG_FEM_ERR_INVALID;
    }
    if (!handle->context.gpu_state.device.lifecycle.allocated) {
        fullmag_fem_set_handle_error(handle,
            "GPU BB preconditioner requires an allocated GPU backend; no CPU fallback");
        return FULLMAG_FEM_ERR_UNAVAILABLE;
    }
    auto &state = handle->context.gpu_state.device.relaxation;
    state.bb_preconditioner_policy = policy;
    fullmag::fem::gpu_relax_invalidate_accepted_evaluation(state);
    return FULLMAG_FEM_OK;
}

int fullmag_fem_backend_get_gpu_bb_preconditioner_status(
    const fullmag_fem_backend *handle,
    fullmag_fem_gpu_bb_preconditioner_status *out_status)
{
    if (out_status == nullptr) {
        fullmag_fem_set_global_error(
            "fullmag_fem_backend_get_gpu_bb_preconditioner_status received null out_status");
        return FULLMAG_FEM_ERR_INVALID;
    }
    if (handle == nullptr) {
        fullmag_fem_set_global_error(
            "fullmag_fem_backend_get_gpu_bb_preconditioner_status received null handle");
        return FULLMAG_FEM_ERR_INVALID;
    }
    fullmag::fem::GpuBbExchangeMassStatus resolved{};
    fullmag::fem::gpu_bb_exchange_mass_resolve(handle->context, resolved);
    *out_status = {};
    out_status->abi_version = FULLMAG_FEM_GPU_BB_PRECONDITIONER_STATUS_ABI_VERSION;
    out_status->struct_size =
        static_cast<uint32_t>(sizeof(fullmag_fem_gpu_bb_preconditioner_status));
    out_status->requested_policy = resolved.requested_policy;
    out_status->resolved_enabled = resolved.resolved_enabled ? 1u : 0u;
    out_status->last_iterations = resolved.last_iterations;
    out_status->last_relative_residual = resolved.last_relative_residual;
    out_status->solver_kind = resolved.solver_kind;
    out_status->preconditioner_kind = resolved.preconditioner_kind;
    out_status->fallback_reason = resolved.fallback_reason;
    return FULLMAG_FEM_OK;
}

int fullmag_fem_backend_export_demag_poisson_sparse_blocks(
    fullmag_fem_backend *handle,
    fullmag_fem_demag_poisson_sparse_blocks *out_blocks)
{
    if (out_blocks == nullptr) {
        fullmag_fem_set_global_error(
            "fullmag_fem_backend_export_demag_poisson_sparse_blocks received null out_blocks");
        return FULLMAG_FEM_ERR_INVALID;
    }
    *out_blocks = {};
    if (fullmag::fem::reject_unqualified_mapped_operation(handle, __func__)) {
        return FULLMAG_FEM_ERR_UNAVAILABLE;
    }
    if (handle == nullptr) {
        fullmag_fem_set_global_error(
            "fullmag_fem_backend_export_demag_poisson_sparse_blocks received null handle");
        return FULLMAG_FEM_ERR_INVALID;
    }
#if FULLMAG_HAS_MFEM_STACK
    std::string error;
    if (!fullmag::fem::export_demag_poisson_sparse_blocks(
            handle->context, *out_blocks, error)) {
        fullmag_fem_set_handle_error(handle, error);
        return FULLMAG_FEM_ERR_UNAVAILABLE;
    }
    handle->last_error.clear();
    return FULLMAG_FEM_OK;
#else
    fullmag_fem_set_handle_error(handle, kUnavailableMessage);
    return FULLMAG_FEM_ERR_UNAVAILABLE;
#endif
}

void fullmag_fem_demag_poisson_sparse_blocks_destroy(
    fullmag_fem_demag_poisson_sparse_blocks *blocks)
{
    if (blocks == nullptr) {
        return;
    }
    fullmag::fem::destroy_demag_poisson_sparse_blocks(*blocks);
}

int fullmag_fem_backend_set_step_profile(
    fullmag_fem_backend *handle,
    int enabled
) {
    if (handle == nullptr) {
        fullmag_fem_set_global_error("fullmag_fem_backend_set_step_profile received null handle");
        return FULLMAG_FEM_ERR_INVALID;
    }
    fullmag::fem::set_gpu_step_profile(handle->context, enabled != 0);
    return FULLMAG_FEM_OK;
}

int fullmag_fem_backend_copy_field_f64(
    fullmag_fem_backend *handle,
    fullmag_fem_observable observable,
    double *out_xyz,
    uint64_t out_len
) {
    if (handle == nullptr) {
        fullmag_fem_set_global_error("fullmag_fem_backend_copy_field_f64 received null handle");
        return FULLMAG_FEM_ERR_INVALID;
    }
    handle->last_error.clear();
    if ((observable == FULLMAG_FEM_OBSERVABLE_M ||
         observable == FULLMAG_FEM_OBSERVABLE_TORQUE) &&
        !fullmag::fem::context_sync_gpu_magnetization_to_host(
            handle->context,
            handle->last_error)) {
        fullmag_fem_set_handle_error(handle, handle->last_error);
        return FULLMAG_FEM_ERR_INTERNAL;
    }
    return fullmag::fem::context_copy_field_f64(
        handle->context,
        observable,
        out_xyz,
        out_len,
        handle->last_error);
}

int fullmag_fem_backend_copy_linearization_field_f64(
    fullmag_fem_backend *handle,
    fullmag_fem_observable observable,
    double *out_xyz,
    uint64_t out_len
) {
    if (handle == nullptr) {
        fullmag_fem_set_global_error(
            "fullmag_fem_backend_copy_linearization_field_f64 received null handle");
        return FULLMAG_FEM_ERR_INVALID;
    }
    handle->last_error.clear();
    return fullmag::fem::context_copy_linearization_field_f64(
        handle->context,
        observable,
        out_xyz,
        out_len,
        handle->last_error);
}

int fullmag_fem_backend_average_m_for_nodes_f64(
    fullmag_fem_backend *handle,
    const uint32_t *node_indices,
    uint64_t node_count,
    double *out_xyz,
    uint64_t out_len
) {
    if (handle == nullptr) {
        fullmag_fem_set_global_error(
            "fullmag_fem_backend_average_m_for_nodes_f64 received null handle");
        return FULLMAG_FEM_ERR_INVALID;
    }
    if (out_xyz == nullptr || out_len < 3) {
        fullmag_fem_set_handle_error(
            handle,
            "fullmag_fem_backend_average_m_for_nodes_f64 requires out_xyz[3]");
        return FULLMAG_FEM_ERR_INVALID;
    }
    if (node_count > 0 && node_indices == nullptr) {
        fullmag_fem_set_handle_error(
            handle,
            "fullmag_fem_backend_average_m_for_nodes_f64 received null node_indices");
        return FULLMAG_FEM_ERR_INVALID;
    }

    handle->last_error.clear();
    if (handle->context.gpu_state.device.lifecycle.allocated ||
        fullmag::fem::mfem_device_requests_gpu(handle->context)) {
        const int status = fullmag::fem::gpu_object_average(
            handle->context, node_indices, node_count, false, out_xyz, handle->last_error);
        if (status != FULLMAG_FEM_OK) { fullmag_fem_set_handle_error(handle, handle->last_error); }
        return status;
    }
    if (!fullmag::fem::context_sync_gpu_magnetization_to_host(
            handle->context,
            handle->last_error)) {
        fullmag_fem_set_handle_error(handle, handle->last_error);
        return FULLMAG_FEM_ERR_INTERNAL;
    }

    double sum[3] = {0.0, 0.0, 0.0};
    double weight_sum = 0.0;
    const uint64_t available_nodes =
        static_cast<uint64_t>(handle->context.state.m_xyz.size() / 3u);

    // Element DG0 Ms has no nodal value. Use the same exact P1/DG0 moment
    // reduction as the global average, restricted to the active elements
    // whose four vertices all belong to the requested node set.
    const auto &material_runtime = handle->context.material_fields.runtime;
    if (material_runtime.has_value() && material_runtime->has_elementwise_ms()) {
        std::vector<std::uint8_t> node_member_mask(
            static_cast<size_t>(available_nodes), 0u);
        for (uint64_t i = 0; i < node_count; ++i) {
            const uint64_t node = static_cast<uint64_t>(node_indices[i]);
            if (node >= available_nodes) {
                fullmag_fem_set_handle_error(
                    handle,
                    "fullmag_fem_backend_average_m_for_nodes_f64 received node index out of range");
                return FULLMAG_FEM_ERR_INVALID;
            }
            node_member_mask[static_cast<size_t>(node)] = 1u;
        }
        fullmag::fem::MsWeightedAos3AverageReduction reduction;
        try {
            reduction = material_runtime->ms_weighted_aos3_average_reduction_for_node_set(
                handle->context.state.m_xyz,
                node_member_mask);
        } catch (const std::exception &exception) {
            fullmag_fem_set_handle_error(
                handle,
                std::string("fullmag_fem_backend_average_m_for_nodes_f64 element-Ms reduction failed: ") +
                    exception.what());
            return FULLMAG_FEM_ERR_INTERNAL;
        }
        if (!(std::isfinite(reduction.denominator) && reduction.denominator > 0.0)) {
            out_xyz[0] = 0.0;
            out_xyz[1] = 0.0;
            out_xyz[2] = 0.0;
        } else {
            const double inv = 1.0 / reduction.denominator;
            out_xyz[0] = reduction.weighted_component_integrals[0] * inv;
            out_xyz[1] = reduction.weighted_component_integrals[1] * inv;
            out_xyz[2] = reduction.weighted_component_integrals[2] * inv;
        }
        return FULLMAG_FEM_OK;
    }

    const auto &lumped_volume = !handle->context.integration_weights.mfem_lumped_mass.empty()
        ? handle->context.integration_weights.mfem_lumped_mass
        : handle->context.mesh.node_volumes;
    if (lumped_volume.size() != available_nodes) {
        fullmag_fem_set_handle_error(
            handle,
            "fullmag_fem_backend_average_m_for_nodes_f64 requires nodal integration weights");
        return FULLMAG_FEM_ERR_INVALID;
    }
    for (uint64_t i = 0; i < node_count; ++i) {
        const uint64_t node = static_cast<uint64_t>(node_indices[i]);
        if (node >= available_nodes) {
            fullmag_fem_set_handle_error(
                handle,
                "fullmag_fem_backend_average_m_for_nodes_f64 received node index out of range");
            return FULLMAG_FEM_ERR_INVALID;
        }
        const uint64_t base = node * 3u;
        const double mx = handle->context.state.m_xyz[static_cast<size_t>(base + 0u)];
        const double my = handle->context.state.m_xyz[static_cast<size_t>(base + 1u)];
        const double mz = handle->context.state.m_xyz[static_cast<size_t>(base + 2u)];
        const double volume = lumped_volume[static_cast<size_t>(node)];
        const double ms = handle->context.material_fields.Ms_field.empty()
            ? handle->context.material_fields.material.saturation_magnetisation
            : handle->context.material_fields.Ms_field[static_cast<size_t>(node)];
        const double weight = ms * volume;
        if (!std::isfinite(weight) || weight <= 0.0) {
            continue;
        }
        sum[0] += weight * mx;
        sum[1] += weight * my;
        sum[2] += weight * mz;
        weight_sum += weight;
    }

    if (!(weight_sum > 0.0) || !std::isfinite(weight_sum)) {
        out_xyz[0] = 0.0;
        out_xyz[1] = 0.0;
        out_xyz[2] = 0.0;
    } else {
        const double inv = 1.0 / weight_sum;
        out_xyz[0] = sum[0] * inv;
        out_xyz[1] = sum[1] * inv;
        out_xyz[2] = sum[2] * inv;
    }
    return FULLMAG_FEM_OK;
}

int fullmag_fem_backend_average_m_for_elements_f64(
    fullmag_fem_backend *handle,
    const uint32_t *element_indices,
    uint64_t element_count,
    double *out_xyz,
    uint64_t out_len
) {
    if (handle == nullptr) {
        try {
            fullmag_fem_set_global_error(
                "fullmag_fem_backend_average_m_for_elements_f64 received null handle");
        } catch (...) {
        }
        return FULLMAG_FEM_ERR_INVALID;
    }
    try {
        if (out_xyz == nullptr || out_len < 3u) {
            fullmag_fem_set_handle_error(
                handle,
                "fullmag_fem_backend_average_m_for_elements_f64 requires out_xyz[3]");
            return FULLMAG_FEM_ERR_INVALID;
        }
        if (element_count == 0u) {
            fullmag_fem_set_handle_error(
                handle,
                "fullmag_fem_backend_average_m_for_elements_f64 requires a non-empty element set");
            return FULLMAG_FEM_ERR_INVALID;
        }
        if (element_indices == nullptr) {
            fullmag_fem_set_handle_error(
                handle,
                "fullmag_fem_backend_average_m_for_elements_f64 received null element_indices");
            return FULLMAG_FEM_ERR_INVALID;
        }

        handle->last_error.clear();
        const auto &material_runtime = handle->context.material_fields.runtime;
        if (!material_runtime.has_value() || !material_runtime->has_elementwise_ms()) {
            fullmag_fem_set_handle_error(
                handle,
                "fullmag_fem_backend_average_m_for_elements_f64 requires element-DG0 Ms");
            return FULLMAG_FEM_ERR_UNAVAILABLE;
        }

        if (handle->context.gpu_state.device.lifecycle.allocated ||
            fullmag::fem::mfem_device_requests_gpu(handle->context)) {
            const int status = fullmag::fem::gpu_object_average(
                handle->context, element_indices, element_count, true, out_xyz, handle->last_error);
            if (status != FULLMAG_FEM_OK) { fullmag_fem_set_handle_error(handle, handle->last_error); }
            return status;
        }

        const std::size_t available_elements =
            material_runtime->realization().element_count();
        std::vector<std::size_t> selected_elements;
        if (element_count > selected_elements.max_size()) {
            fullmag_fem_set_handle_error(
                handle,
                "fullmag_fem_backend_average_m_for_elements_f64 element_count exceeds supported size");
            return FULLMAG_FEM_ERR_INVALID;
        }
        selected_elements.reserve(static_cast<std::size_t>(element_count));
        for (uint64_t i = 0; i < element_count; ++i) {
            const std::size_t element = static_cast<std::size_t>(element_indices[i]);
            if (element >= available_elements) {
                fullmag_fem_set_handle_error(
                    handle,
                    "fullmag_fem_backend_average_m_for_elements_f64 received element index out of range");
                return FULLMAG_FEM_ERR_INVALID;
            }
            selected_elements.push_back(element);
        }

        if (!fullmag::fem::context_sync_gpu_magnetization_to_host(
                handle->context,
                handle->last_error)) {
            fullmag_fem_set_handle_error(handle, handle->last_error);
            return FULLMAG_FEM_ERR_INTERNAL;
        }

        const fullmag::fem::MsWeightedAos3AverageReduction reduction =
            material_runtime->ms_weighted_aos3_average_reduction_for_element_set(
                handle->context.state.m_xyz,
                std::move(selected_elements));
        if (!(std::isfinite(reduction.denominator) && reduction.denominator > 0.0)) {
            out_xyz[0] = 0.0;
            out_xyz[1] = 0.0;
            out_xyz[2] = 0.0;
        } else {
            const double inv = 1.0 / reduction.denominator;
            out_xyz[0] = reduction.weighted_component_integrals[0] * inv;
            out_xyz[1] = reduction.weighted_component_integrals[1] * inv;
            out_xyz[2] = reduction.weighted_component_integrals[2] * inv;
        }
        return FULLMAG_FEM_OK;
    } catch (const std::exception &exception) {
        try {
            fullmag_fem_set_handle_error(
                handle,
                std::string("fullmag_fem_backend_average_m_for_elements_f64 failed: ") +
                    exception.what());
        } catch (...) {
        }
        return FULLMAG_FEM_ERR_INTERNAL;
    } catch (...) {
        try {
            fullmag_fem_set_handle_error(
                handle,
                "fullmag_fem_backend_average_m_for_elements_f64 failed with an unknown exception");
        } catch (...) {
        }
        return FULLMAG_FEM_ERR_INTERNAL;
    }
}

fullmag_fem_field_snapshot *fullmag_fem_backend_begin_field_snapshot(
    fullmag_fem_backend *handle,
    fullmag_fem_observable observable
) {
    return reinterpret_cast<fullmag_fem_field_snapshot *>(
        begin_snapshot_payload(handle, observable));
}

fullmag_fem_preview_snapshot *fullmag_fem_backend_begin_preview_snapshot(
    fullmag_fem_backend *handle,
    fullmag_fem_observable observable
) {
    return reinterpret_cast<fullmag_fem_preview_snapshot *>(
        begin_snapshot_payload(handle, observable));
}

int fullmag_fem_field_snapshot_wait(
    fullmag_fem_field_snapshot *snapshot,
    const void **out_data,
    uint64_t *out_len_bytes,
    fullmag_fem_snapshot_desc *out_desc
) {
    return wait_snapshot_payload(
        reinterpret_cast<FemSnapshotPayload *>(snapshot),
        out_data,
        out_len_bytes,
        out_desc);
}

int fullmag_fem_preview_snapshot_wait(
    fullmag_fem_preview_snapshot *snapshot,
    const void **out_data,
    uint64_t *out_len_bytes,
    fullmag_fem_snapshot_desc *out_desc
) {
    return wait_snapshot_payload(
        reinterpret_cast<FemSnapshotPayload *>(snapshot),
        out_data,
        out_len_bytes,
        out_desc);
}

int fullmag_fem_preview_snapshot_ready(fullmag_fem_preview_snapshot *snapshot) {
    return snapshot_payload_ready(reinterpret_cast<FemSnapshotPayload *>(snapshot));
}

int fullmag_fem_field_snapshot_ready(fullmag_fem_field_snapshot *snapshot) {
    return snapshot_payload_ready(reinterpret_cast<FemSnapshotPayload *>(snapshot));
}

void fullmag_fem_field_snapshot_destroy(fullmag_fem_field_snapshot *snapshot) {
    auto *payload = reinterpret_cast<FemSnapshotPayload *>(snapshot);
    if (payload != nullptr) {
        destroy_snapshot_payload(*payload);
        delete payload;
    }
}

void fullmag_fem_preview_snapshot_destroy(fullmag_fem_preview_snapshot *snapshot) {
    auto *payload = reinterpret_cast<FemSnapshotPayload *>(snapshot);
    if (payload != nullptr) {
        destroy_snapshot_payload(*payload);
        delete payload;
    }
}

int fullmag_fem_backend_restore_accepted_state_v1(
    fullmag_fem_backend *handle,
    const double *m_xyz,
    uint64_t len,
    uint64_t accepted_step,
    double accepted_time_s,
    double waveform_origin_time_s
) {
    if (handle == nullptr) {
        fullmag_fem_set_global_error(
            "fullmag_fem_backend_restore_accepted_state_v1 received null handle");
        return FULLMAG_FEM_ERR_INVALID;
    }
    handle->last_error.clear();
    return fullmag::fem::context_restore_accepted_state_v1(
        handle->context, m_xyz, len, accepted_step, accepted_time_s,
        waveform_origin_time_s, handle->last_error);
}

int fullmag_fem_backend_export_accepted_control_v1(
    fullmag_fem_backend *handle,
    uint64_t accepted_step,
    double accepted_time_s,
    uint8_t *out,
    uint64_t capacity,
    uint64_t *written
) {
    if (handle == nullptr) {
        if (written != nullptr) {
            *written = 0;
        }
        fullmag_fem_set_global_error("fullmag_fem_backend_export_accepted_control_v1 received null handle");
        return FULLMAG_FEM_ERR_INVALID;
    }
    handle->last_error.clear();
    return fullmag::fem::context_export_accepted_control_v1(
        handle->context, accepted_step, accepted_time_s, out, capacity, written, handle->last_error);
}

int fullmag_fem_backend_restore_accepted_state_v2(
    fullmag_fem_backend *handle,
    const double *m_xyz,
    uint64_t len,
    uint64_t accepted_step,
    double accepted_time_s,
    double waveform_origin_time_s,
    const uint8_t *control,
    uint64_t control_len
) {
    if (handle == nullptr) {
        fullmag_fem_set_global_error("fullmag_fem_backend_restore_accepted_state_v2 received null handle");
        return FULLMAG_FEM_ERR_INVALID;
    }
    handle->last_error.clear();
    return fullmag::fem::context_restore_accepted_state_v2(
        handle->context, m_xyz, len, accepted_step, accepted_time_s, waveform_origin_time_s,
        control, control_len, handle->last_error);
}

int fullmag_fem_backend_export_cpu_poisson_v1(
    fullmag_fem_backend *handle,
    uint8_t *out,
    uint64_t capacity,
    uint64_t *written
) {
    if (handle == nullptr) {
        fullmag_fem_set_global_error("fullmag_fem_backend_export_cpu_poisson_v1 received null handle");
        return FULLMAG_FEM_ERR_INVALID;
    }
    handle->last_error.clear();
    return fullmag::fem::context_export_cpu_poisson_v1(
        handle->context, out, capacity, written, handle->last_error);
}

int fullmag_fem_backend_restore_cpu_poisson_v1(
    fullmag_fem_backend *handle,
    const uint8_t *data,
    uint64_t len
) {
    if (handle == nullptr) {
        fullmag_fem_set_global_error("fullmag_fem_backend_restore_cpu_poisson_v1 received null handle");
        return FULLMAG_FEM_ERR_INVALID;
    }
    handle->last_error.clear();
    return fullmag::fem::context_restore_cpu_poisson_v1(
        handle->context, data, len, handle->last_error);
}

int fullmag_fem_backend_upload_magnetization_f64(
    fullmag_fem_backend *handle,
    const double *m_xyz,
    uint64_t len
) {
    if (handle == nullptr) {
        fullmag_fem_set_global_error(
            "fullmag_fem_backend_upload_magnetization_f64 received null handle");
        return FULLMAG_FEM_ERR_INVALID;
    }
    handle->last_error.clear();
    return fullmag::fem::context_upload_magnetization_f64(
        handle->context,
        m_xyz,
        len,
        handle->last_error);
}

int fullmag_fem_backend_apply_demag_tangent_f64(
    fullmag_fem_backend *handle,
    const double *delta_m_xyz,
    uint64_t delta_m_len,
    double *out_delta_h_demag_xyz,
    uint64_t out_len
) {
    if (handle == nullptr) {
        fullmag_fem_set_global_error(
            "fullmag_fem_backend_apply_demag_tangent_f64 received null handle");
        return FULLMAG_FEM_ERR_INVALID;
    }
    handle->last_error.clear();
    if (delta_m_xyz == nullptr || out_delta_h_demag_xyz == nullptr) {
        fullmag_fem_set_handle_error(
            handle,
            "fullmag_fem_backend_apply_demag_tangent_f64 requires non-null input and output buffers");
        return FULLMAG_FEM_ERR_INVALID;
    }
    if (!handle->context.demag.enabled) {
        fullmag_fem_set_handle_error(
            handle,
            "fullmag_fem_backend_apply_demag_tangent_f64 requires enabled native FEM demag");
        return FULLMAG_FEM_ERR_UNAVAILABLE;
    }
    if (!fullmag::fem::context_sync_gpu_magnetization_to_host(
            handle->context,
            handle->last_error)) {
        fullmag_fem_set_handle_error(handle, handle->last_error);
        return FULLMAG_FEM_ERR_INTERNAL;
    }

    const uint64_t expected_len = static_cast<uint64_t>(handle->context.state.m_xyz.size());
    if (expected_len == 0 ||
        delta_m_len != expected_len ||
        out_len < expected_len) {
        fullmag_fem_set_handle_error(
            handle,
            "fullmag_fem_backend_apply_demag_tangent_f64 buffer lengths must match the backend magnetization field");
        return FULLMAG_FEM_ERR_INVALID;
    }

#if FULLMAG_HAS_MFEM_STACK
    std::vector<double> delta_m(
        delta_m_xyz,
        delta_m_xyz + static_cast<std::size_t>(delta_m_len));
    std::vector<double> delta_h_demag;
    double delta_demag_energy = 0.0;
    fullmag::fem::demag_trace_rf_tangent = true;
    const bool tangent_solved = fullmag::fem::compute_fresh_demag_field_for_magnetization(
            handle->context,
            delta_m,
            delta_h_demag,
            delta_demag_energy,
            true,
            nullptr,
            handle->last_error);
    fullmag::fem::demag_trace_rf_tangent = false;
    if (!tangent_solved) {
        fullmag_fem_set_handle_error(handle, handle->last_error);
        return FULLMAG_FEM_ERR_INTERNAL;
    }
    if (delta_h_demag.size() != static_cast<std::size_t>(expected_len)) {
        fullmag_fem_set_handle_error(
            handle,
            "fullmag_fem_backend_apply_demag_tangent_f64 received inconsistent demag field sizes from native solver");
        return FULLMAG_FEM_ERR_INTERNAL;
    }
    for (std::size_t index = 0; index < delta_h_demag.size(); ++index) {
        out_delta_h_demag_xyz[index] = delta_h_demag[index];
    }
    return FULLMAG_FEM_OK;
#else
    fullmag_fem_set_handle_error(handle, kUnavailableMessage);
    return FULLMAG_FEM_ERR_UNAVAILABLE;
#endif
}

int fullmag_fem_backend_apply_demag_tangent_with_potential_f64(
    fullmag_fem_backend *handle,
    const double *delta_m_xyz,
    uint64_t delta_m_len,
    double *out_delta_h_demag_xyz,
    uint64_t out_len,
    double *out_delta_phi,
    uint64_t out_phi_len
) {
    if (handle == nullptr) {
        fullmag_fem_set_global_error(
            "fullmag_fem_backend_apply_demag_tangent_with_potential_f64 received null handle");
        return FULLMAG_FEM_ERR_INVALID;
    }
    handle->last_error.clear();
    if (delta_m_xyz == nullptr ||
        out_delta_h_demag_xyz == nullptr ||
        out_delta_phi == nullptr) {
        fullmag_fem_set_handle_error(
            handle,
            "fullmag_fem_backend_apply_demag_tangent_with_potential_f64 requires non-null input and output buffers");
        return FULLMAG_FEM_ERR_INVALID;
    }
    if (!handle->context.demag.enabled) {
        fullmag_fem_set_handle_error(
            handle,
            "fullmag_fem_backend_apply_demag_tangent_with_potential_f64 requires enabled native FEM demag");
        return FULLMAG_FEM_ERR_UNAVAILABLE;
    }

    const uint64_t expected_vector_len =
        static_cast<uint64_t>(handle->context.mesh.magnetization_dof_count()) * 3ull;
    const uint64_t expected_phi_len =
        static_cast<uint64_t>(handle->context.mesh.magnetization_dof_count());
    if (expected_vector_len == 0 ||
        delta_m_len != expected_vector_len ||
        out_len < expected_vector_len ||
        out_phi_len != expected_phi_len) {
        fullmag_fem_set_handle_error(
            handle,
            "fullmag_fem_backend_apply_demag_tangent_with_potential_f64 buffer lengths must match the backend mesh");
        return FULLMAG_FEM_ERR_INVALID;
    }

#if FULLMAG_HAS_MFEM_STACK
    if (handle->context.gpu_state.device.lifecycle.allocated &&
        handle->context.poisson_demag.gpu_demag_mode ==
            FULLMAG_FEM_GPU_DEMAG_DEVICE_HYPRE_POISSON) {
        if (!apply_device_demag_tangent_with_potential_f64(
                handle->context,
                delta_m_xyz,
                delta_m_len,
                out_delta_h_demag_xyz,
                out_len,
                out_delta_phi,
                out_phi_len,
                handle->last_error)) {
            fullmag_fem_set_handle_error(handle, handle->last_error);
            return FULLMAG_FEM_ERR_INTERNAL;
        }
        return FULLMAG_FEM_OK;
    }

#endif

    const int tangent_status = fullmag_fem_backend_apply_demag_tangent_f64(
        handle,
        delta_m_xyz,
        delta_m_len,
        out_delta_h_demag_xyz,
        out_len);
    if (tangent_status != FULLMAG_FEM_OK) {
        return tangent_status;
    }
    const int phi_status = fullmag::fem::context_copy_field_f64(
        handle->context,
        FULLMAG_FEM_OBSERVABLE_DEMAG_PHI,
        out_delta_phi,
        out_phi_len,
        handle->last_error);
    if (phi_status != FULLMAG_FEM_OK) {
        fullmag_fem_set_handle_error(handle, handle->last_error);
        return phi_status;
    }
    return FULLMAG_FEM_OK;
}

int fullmag_fem_configure_managed_openmpi_v1(
    const fullmag_fem_managed_openmpi_config_v1 *config
) {
    if (config == nullptr ||
        config->abi_version != FULLMAG_FEM_MANAGED_OPENMPI_CONFIG_ABI_VERSION ||
        config->struct_size != sizeof(fullmag_fem_managed_openmpi_config_v1) ||
        ((config->default_count == 0u) != (config->defaults == nullptr))) {
        fullmag_fem_set_global_error(
            "fullmag_fem_configure_managed_openmpi_v1 received invalid config descriptor");
        return FULLMAG_FEM_ERR_INVALID;
    }
    for (uint64_t i = 0; i < config->default_count; ++i) {
        const auto &entry = config->defaults[i];
        if (entry.key == nullptr || entry.key[0] == '\0' || entry.value == nullptr ||
            std::string_view(entry.key).find('=') != std::string_view::npos) {
            fullmag_fem_set_global_error(
                "fullmag_fem_configure_managed_openmpi_v1 received invalid key/value entry");
            return FULLMAG_FEM_ERR_INVALID;
        }
    }

    std::lock_guard<std::mutex> lock(fullmag::fem::mpi_lifecycle_mutex());
#if FULLMAG_HAS_MFEM_STACK && defined(MFEM_USE_MPI)
    int mpi_initialized = 0;
    MPI_Initialized(&mpi_initialized);
    if (mpi_initialized != 0) {
        fullmag_fem_clear_global_error();
        return FULLMAG_FEM_OK;
    }
#endif
    for (uint64_t i = 0; i < config->default_count; ++i) {
        const auto &entry = config->defaults[i];
        if (std::getenv(entry.key) != nullptr) {
            continue;
        }
#ifdef _WIN32
        _putenv_s(entry.key, entry.value);
#else
        setenv(entry.key, entry.value, 0);
#endif
    }
    fullmag_fem_clear_global_error();
    return FULLMAG_FEM_OK;
}

int fullmag_fem_backend_current_time(
    const fullmag_fem_backend *handle,
    double *out_time_seconds
) {
    if (out_time_seconds == nullptr) {
        fullmag_fem_set_global_error(
            "fullmag_fem_backend_current_time received null out_time_seconds");
        return FULLMAG_FEM_ERR_INVALID;
    }
    if (handle == nullptr) {
        fullmag_fem_set_global_error("fullmag_fem_backend_current_time received null handle");
        return FULLMAG_FEM_ERR_INVALID;
    }
    *out_time_seconds = handle->context.state.current_time;
    fullmag_fem_clear_global_error();
    return FULLMAG_FEM_OK;
}

int fullmag_fem_backend_snapshot_stats(
    fullmag_fem_backend *handle,
    fullmag_fem_step_stats *out_stats
) {
    if (out_stats == nullptr) {
        fullmag_fem_set_handle_error(
            handle,
            "fullmag_fem_backend_snapshot_stats received null out_stats");
        return FULLMAG_FEM_ERR_INVALID;
    }
    if (handle == nullptr) {
        fullmag_fem_set_global_error("fullmag_fem_backend_snapshot_stats received null handle");
        return FULLMAG_FEM_ERR_INVALID;
    }

#if FULLMAG_HAS_MFEM_STACK
    handle->last_error.clear();
    // The device snapshot shares the RK statistics publisher. Observing an
    // accepted field must not add another Relax energy or torque sample.
    const auto completion = handle->context.stage_completion;
    const bool available = fullmag::fem::context_snapshot_stats_mfem(
        handle->context, *out_stats, handle->last_error,
        /*accept_converged_demag_guess=*/true);
    handle->context.stage_completion = completion;
    if (!available) {
        return FULLMAG_FEM_ERR_UNAVAILABLE;
    }
    apply_demag_solver_policy_to_step_stats(handle->context, *out_stats);
    return FULLMAG_FEM_OK;
#else
    fullmag_fem_set_handle_error(handle, kUnavailableMessage);
    return FULLMAG_FEM_ERR_UNAVAILABLE;
#endif
}

int fullmag_fem_backend_snapshot_stats_with_sources_v1(
    fullmag_fem_backend *handle,
    fullmag_fem_step_stats *out_stats,
    const fullmag_fem_stage_transport_callback_v1 *transport,
    const fullmag_fem_stage_oersted_callback_v1 *oersted)
{
    if (handle == nullptr || out_stats == nullptr) {
        fullmag_fem_set_handle_error(handle, "snapshot with sources requires a handle and output");
        return FULLMAG_FEM_ERR_INVALID;
    }
#if FULLMAG_HAS_MFEM_STACK
    auto &ctx = handle->context;
    if (ctx.stage_transport.has_stage_callback != (transport != nullptr) ||
        ctx.oersted.has_stage_callback != (oersted != nullptr) ||
        ctx.stage_transport.stage_attempt_active || ctx.oersted.stage_attempt_active ||
        (transport && (transport->abi_version != FULLMAG_FEM_STAGE_TRANSPORT_CALLBACK_ABI_VERSION ||
                       transport->struct_size < sizeof(*transport) || !transport->evaluate)) ||
        (oersted && (oersted->abi_version != FULLMAG_FEM_STAGE_OERSTED_CALLBACK_ABI_VERSION ||
                     oersted->struct_size < sizeof(*oersted) || !oersted->evaluate))) {
        fullmag_fem_set_handle_error(handle, "snapshot requires independent evaluators for all active stage sources outside an attempt");
        return FULLMAG_FEM_ERR_INVALID;
    }
    struct RestoreCallbacks {
        fullmag::fem::Context &context;
        fullmag_fem_stage_transport_callback_v1 previous_transport;
        fullmag_fem_stage_oersted_callback_v1 previous_oersted;
        uint64_t stage_identity;
        uint64_t source_revision;
        ~RestoreCallbacks() {
            context.stage_transport.snapshot_callback = previous_transport;
            context.oersted.stage_callback = previous_oersted;
            // Publish the observed field without changing the RK cache key.
            context.oersted.stage_identity = stage_identity;
            context.oersted.stage_source_state_revision = source_revision;
        }
    } restore{ctx, ctx.stage_transport.snapshot_callback, ctx.oersted.stage_callback,
              ctx.oersted.stage_identity, ctx.oersted.stage_source_state_revision};
    if (transport) ctx.stage_transport.snapshot_callback = *transport;
    if (oersted) ctx.oersted.stage_callback = *oersted;
    return fullmag_fem_backend_snapshot_stats(handle, out_stats);
#else
    (void)transport;
    (void)oersted;
    fullmag_fem_set_handle_error(handle, kUnavailableMessage);
    return FULLMAG_FEM_ERR_UNAVAILABLE;
#endif
}

int fullmag_fem_backend_static_field_probe_v1(
    fullmag_fem_backend *handle,
    fullmag_fem_step_stats *out_stats)
{
    if (fullmag::fem::reject_unqualified_mapped_operation(handle, __func__)) {
        return FULLMAG_FEM_ERR_UNAVAILABLE;
    }
    if (handle == nullptr || out_stats == nullptr) {
        fullmag_fem_set_handle_error(handle, "static field probe requires handle and output");
        return FULLMAG_FEM_ERR_INVALID;
    }
#if FULLMAG_HAS_MFEM_STACK
    handle->last_error.clear();
    const auto completion = handle->context.stage_completion;
    const bool available = fullmag::fem::context_static_field_probe_mfem(
        handle->context, *out_stats, handle->last_error);
    handle->context.stage_completion = completion;
    if (!available) {
        return FULLMAG_FEM_ERR_UNAVAILABLE;
    }
    apply_demag_solver_policy_to_step_stats(handle->context, *out_stats);
    return FULLMAG_FEM_OK;
#else
    fullmag_fem_set_handle_error(handle, kUnavailableMessage);
    return FULLMAG_FEM_ERR_UNAVAILABLE;
#endif
}

int fullmag_fem_backend_snapshot_cpu_fixed_coupling_v1(
    fullmag_fem_backend *handle,
    fullmag_fem_cpu_fixed_coupling_v1 *out_telemetry)
{
    if (handle == nullptr || out_telemetry == nullptr) {
        fullmag_fem_set_handle_error(handle, "CPU fixed coupling snapshot requires handle and output");
        return FULLMAG_FEM_ERR_INVALID;
    }
    *out_telemetry = {};
    out_telemetry->abi_version = FULLMAG_FEM_CPU_FIXED_COUPLING_V1_ABI_VERSION;
    out_telemetry->struct_size = sizeof(*out_telemetry);
#if FULLMAG_HAS_MFEM_STACK
    const auto &ctx = handle->context;
    if (fullmag::fem::mfem_device_requests_gpu(ctx) ||
        ctx.gpu_state.device.lifecycle.allocated || !ctx.poisson_demag.ready) {
        return FULLMAG_FEM_OK;
    }
    auto copy = [](const fullmag::fem::CpuPoissonTransferDiagnostics &source,
                   fullmag_fem_cpu_transfer_diagnostics_v1 &target) {
        if (source.state == "not-built") target.state = 0u;
        else if (source.state == "ready") target.state = 1u;
        else if (source.state == "quadrature") target.state = 2u;
        else return false;
        if (source.reason.size() >= sizeof(target.reason) ||
            source.reason.find('\0') != std::string::npos) return false;
        std::snprintf(target.reason, sizeof(target.reason), "%s", source.reason.c_str());
        target.build_count = source.build_count;
        target.reuse_count = source.reuse_count;
        target.nnz = source.nnz;
        target.persistent_bytes = source.persistent_bytes;
        target.setup_wall_time_ns = source.setup_wall_time_ns;
        target.setup_rss_baseline_bytes = source.setup_rss_baseline_bytes;
        target.setup_observed_peak_rss_bytes = source.setup_observed_peak_rss_bytes;
        target.setup_observed_peak_delta_bytes = source.setup_observed_peak_delta_bytes;
        target.setup_estimated_peak_delta_bytes = source.setup_estimated_peak_delta_bytes;
        return true;
    };
    if (!copy(ctx.poisson_demag.rhs_transfer, out_telemetry->rhs) ||
        !copy(ctx.poisson_demag.recovery_transfer, out_telemetry->recovery)) {
        fullmag_fem_set_handle_error(handle, "CPU fixed coupling diagnostics cannot be represented by ABI v1");
        return FULLMAG_FEM_ERR_INVALID;
    }
    out_telemetry->available = 1u;
#endif
    return FULLMAG_FEM_OK;
}

int fullmag_fem_backend_snapshot_endpoint_cache_telemetry_v1(
    fullmag_fem_backend *handle,
    fullmag_fem_endpoint_cache_telemetry_v1 *out_telemetry
)
{
    if (out_telemetry == nullptr) {
        fullmag_fem_set_handle_error(
            handle,
            "fullmag_fem_backend_snapshot_endpoint_cache_telemetry_v1 received null out_telemetry");
        return FULLMAG_FEM_ERR_INVALID;
    }
    if (handle == nullptr) {
        fullmag_fem_set_global_error(
            "fullmag_fem_backend_snapshot_endpoint_cache_telemetry_v1 received null handle");
        return FULLMAG_FEM_ERR_INVALID;
    }

#if FULLMAG_HAS_MFEM_STACK
    const auto &source = handle->context.stepper.workspace.endpoint_telemetry;
    *out_telemetry = {};
    out_telemetry->abi_version = FULLMAG_FEM_ENDPOINT_CACHE_TELEMETRY_V1_ABI_VERSION;
    out_telemetry->struct_size = sizeof(*out_telemetry);
    out_telemetry->final_rhs_evaluations = source.final_rhs_evaluations;
    out_telemetry->extra_poisson_solves = source.extra_poisson_solves;
    out_telemetry->endpoint_cache_hits = source.endpoint_cache_hits;
    out_telemetry->endpoint_refreshes = source.endpoint_refreshes;
    out_telemetry->accepted_step_wall_time_ns = source.accepted_step_wall_time_ns;
    out_telemetry->available =
        source.final_refresh_reason != fullmag::fem::RkFinalRefreshReason::NotEvaluated ? 1u : 0u;
    out_telemetry->final_refresh_reason = static_cast<uint32_t>(source.final_refresh_reason);
    out_telemetry->cache_state_valid = source.cache_validity.state ? 1u : 0u;
    out_telemetry->cache_time_valid = source.cache_validity.time ? 1u : 0u;
    out_telemetry->cache_dynamic_sources_valid = source.cache_validity.dynamic_sources ? 1u : 0u;
    out_telemetry->cache_transport_valid = source.cache_validity.transport ? 1u : 0u;
    out_telemetry->cache_projection_valid = source.cache_validity.projection ? 1u : 0u;
    handle->last_error.clear();
    fullmag_fem_clear_global_error();
    return FULLMAG_FEM_OK;
#else
    fullmag_fem_set_handle_error(handle, kUnavailableMessage);
    return FULLMAG_FEM_ERR_UNAVAILABLE;
#endif
}

int fullmag_fem_backend_snapshot_representation_receipt_v1(
    fullmag_fem_backend *handle,
    fullmag_fem_representation_receipt_v1 *out_receipt)
{
    if (out_receipt == nullptr) {
        fullmag_fem_set_handle_error(
            handle,
            "fullmag_fem_backend_snapshot_representation_receipt_v1 received null out_receipt");
        return FULLMAG_FEM_ERR_INVALID;
    }
    if (handle == nullptr) {
        fullmag_fem_set_global_error(
            "fullmag_fem_backend_snapshot_representation_receipt_v1 received null handle");
        return FULLMAG_FEM_ERR_INVALID;
    }

    fullmag::fem::PeriodicNodeMapView map;
    std::string error;
    if (!fullmag::fem::bind_periodic_node_map(handle->context, map, error)) {
        fullmag_fem_set_handle_error(
            handle,
            "representation receipt rejected invalid periodic map: " + error);
        return FULLMAG_FEM_ERR_INVALID;
    }
    const auto material_location = [](
        const std::vector<double> &nodal,
        const std::vector<double> &element) -> uint32_t {
        if (!nodal.empty()) {
            return FULLMAG_FEM_MATERIAL_LOCATION_NODAL_P1;
        }
        if (!element.empty()) {
            return FULLMAG_FEM_MATERIAL_LOCATION_ELEMENT_DG0;
        }
        return FULLMAG_FEM_MATERIAL_LOCATION_SCALAR;
    };
    const auto counters = fullmag::fem::representation_audit_snapshot(handle->context);
    *out_receipt = {};
    out_receipt->abi_version = FULLMAG_FEM_REPRESENTATION_RECEIPT_V1_ABI_VERSION;
    out_receipt->struct_size = sizeof(*out_receipt);
    out_receipt->state_space = FULLMAG_FEM_REPRESENTATION_SPACE_LOCAL_NODE_AOS;
    out_receipt->ms_location = material_location(
        handle->context.material_fields.Ms_field,
        handle->context.material_fields.Ms_element_field);
    out_receipt->a_location = material_location(
        handle->context.material_fields.A_field,
        handle->context.material_fields.A_element_field);
    out_receipt->local_node_count = map.local_node_count;
    out_receipt->true_node_count = map.true_node_count;
    out_receipt->periodic_map_revision = map.revision;
    out_receipt->representation_copy_count = counters.representation_copy_count;
    out_receipt->gather_scatter_bytes = counters.gather_scatter_bytes;
    out_receipt->invalid_space_assertion_count = counters.invalid_space_assertion_count;
    out_receipt->hot_loop_representation_copy_count =
        counters.hot_loop_representation_copy_count;
    out_receipt->hot_loop_gather_scatter_bytes = counters.hot_loop_gather_scatter_bytes;
    handle->last_error.clear();
    fullmag_fem_clear_global_error();
    return FULLMAG_FEM_OK;
}

int fullmag_fem_backend_snapshot_local_node_map_v1(
    fullmag_fem_backend *handle,
    fullmag_fem_local_node_map_v1 *out_map)
{
    if (out_map == nullptr) {
        fullmag_fem_set_handle_error(
            handle,
            "fullmag_fem_backend_snapshot_local_node_map_v1 received null out_map");
        return FULLMAG_FEM_ERR_INVALID;
    }
    if (handle == nullptr) {
        fullmag_fem_set_global_error(
            "fullmag_fem_backend_snapshot_local_node_map_v1 received null handle");
        return FULLMAG_FEM_ERR_INVALID;
    }
    if (out_map->abi_version != FULLMAG_FEM_LOCAL_NODE_MAP_V1_ABI_VERSION ||
        out_map->struct_size != sizeof(fullmag_fem_local_node_map_v1)) {
        fullmag_fem_set_handle_error(
            handle,
            "fullmag_fem_backend_snapshot_local_node_map_v1 received unsupported abi_version or struct_size");
        return FULLMAG_FEM_ERR_INVALID;
    }

#if FULLMAG_HAS_MFEM_STACK
    try {
        LocalNodeMapSnapshot snapshot;
        std::string error;
        if (!collect_local_node_map(handle->context, snapshot, error)) {
            fullmag_fem_set_handle_error(
                handle,
                "local-node map rejected invalid MFEM/core map: " + error);
            return FULLMAG_FEM_ERR_INVALID;
        }
        const fullmag_fem_local_node_map_v1 metadata = local_node_map_metadata(snapshot);
        *out_map = metadata;
        handle->last_error.clear();
        fullmag_fem_clear_global_error();
        return FULLMAG_FEM_OK;
    } catch (const std::exception &ex) {
        fullmag_fem_set_handle_error(
            handle,
            std::string("fullmag_fem_backend_snapshot_local_node_map_v1 failed: ") + ex.what());
        return FULLMAG_FEM_ERR_INTERNAL;
    } catch (...) {
        fullmag_fem_set_handle_error(
            handle,
            "fullmag_fem_backend_snapshot_local_node_map_v1 failed with an unknown exception");
        return FULLMAG_FEM_ERR_INTERNAL;
    }
#else
    fullmag_fem_set_handle_error(handle, kUnavailableMessage);
    return FULLMAG_FEM_ERR_UNAVAILABLE;
#endif
}

int fullmag_fem_backend_copy_local_node_map_v1(
    fullmag_fem_backend *handle,
    uint64_t expected_revision,
    uint32_t *local_to_mfem_dof,
    uint64_t local_to_mfem_dof_len,
    uint32_t *local_to_core_class,
    uint64_t local_to_core_class_len,
    uint32_t *class_representatives,
    uint64_t class_representatives_len)
{
    if (handle == nullptr) {
        fullmag_fem_set_global_error(
            "fullmag_fem_backend_copy_local_node_map_v1 received null handle");
        return FULLMAG_FEM_ERR_INVALID;
    }

#if FULLMAG_HAS_MFEM_STACK
    try {
        if (local_to_mfem_dof == nullptr || local_to_core_class == nullptr ||
            class_representatives == nullptr || local_to_mfem_dof_len == 0u ||
            local_to_core_class_len == 0u || class_representatives_len == 0u ||
            local_to_mfem_dof_len > kMaxLocalNodeMapNodes ||
            local_to_core_class_len > kMaxLocalNodeMapNodes ||
            class_representatives_len > kMaxLocalNodeMapNodes) {
            fullmag_fem_set_handle_error(
                handle,
                "fullmag_fem_backend_copy_local_node_map_v1 received invalid output buffers");
            return FULLMAG_FEM_ERR_INVALID;
        }
        if (map_output_buffers_overlap(
                local_to_mfem_dof,
                local_to_mfem_dof_len,
                local_to_core_class,
                local_to_core_class_len) ||
            map_output_buffers_overlap(
                local_to_mfem_dof,
                local_to_mfem_dof_len,
                class_representatives,
                class_representatives_len) ||
            map_output_buffers_overlap(
                local_to_core_class,
                local_to_core_class_len,
                class_representatives,
                class_representatives_len)) {
            fullmag_fem_set_handle_error(
                handle,
                "fullmag_fem_backend_copy_local_node_map_v1 output buffers overlap");
            return FULLMAG_FEM_ERR_INVALID;
        }
        LocalNodeMapSnapshot snapshot;
        std::string error;
        if (!collect_local_node_map(handle->context, snapshot, error)) {
            fullmag_fem_set_handle_error(
                handle,
                "local-node map rejected invalid MFEM/core map: " + error);
            return FULLMAG_FEM_ERR_INVALID;
        }
        if (expected_revision != snapshot.core_periodic_map_revision) {
            fullmag_fem_set_handle_error(
                handle,
                "fullmag_fem_backend_copy_local_node_map_v1 received a stale core periodic map revision");
            return FULLMAG_FEM_ERR_INVALID;
        }
        if (local_to_mfem_dof_len != snapshot.local_node_count ||
            local_to_core_class_len != snapshot.local_node_count ||
            class_representatives_len != snapshot.core_periodic_class_count) {
            fullmag_fem_set_handle_error(
                handle,
                "fullmag_fem_backend_copy_local_node_map_v1 buffer lengths do not match the live map");
            return FULLMAG_FEM_ERR_INVALID;
        }
        std::copy(
            snapshot.local_to_mfem_dof.begin(),
            snapshot.local_to_mfem_dof.end(),
            local_to_mfem_dof);
        std::copy(
            snapshot.local_to_core_class.begin(),
            snapshot.local_to_core_class.end(),
            local_to_core_class);
        std::copy(
            snapshot.class_representatives.begin(),
            snapshot.class_representatives.end(),
            class_representatives);
        handle->last_error.clear();
        fullmag_fem_clear_global_error();
        return FULLMAG_FEM_OK;
    } catch (const std::exception &ex) {
        fullmag_fem_set_handle_error(
            handle,
            std::string("fullmag_fem_backend_copy_local_node_map_v1 failed: ") + ex.what());
        return FULLMAG_FEM_ERR_INTERNAL;
    } catch (...) {
        fullmag_fem_set_handle_error(
            handle,
            "fullmag_fem_backend_copy_local_node_map_v1 failed with an unknown exception");
        return FULLMAG_FEM_ERR_INTERNAL;
    }
#else
    (void)expected_revision;
    (void)local_to_mfem_dof;
    (void)local_to_mfem_dof_len;
    (void)local_to_core_class;
    (void)local_to_core_class_len;
    (void)class_representatives;
    (void)class_representatives_len;
    fullmag_fem_set_handle_error(handle, kUnavailableMessage);
    return FULLMAG_FEM_ERR_UNAVAILABLE;
#endif
}

int fullmag_fem_backend_copy_local_node_geometry_v1(
    fullmag_fem_backend *handle,
    uint64_t expected_total_nodes,
    uint64_t expected_total_cells,
    uint64_t first_node,
    uint64_t node_count,
    double *out_nodes_xyz,
    uint64_t out_nodes_xyz_len)
{
    if (handle == nullptr) {
        fullmag_fem_set_global_error(
            "fullmag_fem_backend_copy_local_node_geometry_v1 received null handle");
        return FULLMAG_FEM_ERR_INVALID;
    }

#if FULLMAG_HAS_MFEM_STACK
    try {
        if (node_count == 0u || node_count > kMaxLiveGeometryChunk ||
            node_count > std::numeric_limits<uint64_t>::max() / 3u ||
            out_nodes_xyz == nullptr ||
            !valid_geometry_output_span(out_nodes_xyz, out_nodes_xyz_len) ||
            out_nodes_xyz_len != node_count * 3u) {
            fullmag_fem_set_handle_error(
                handle,
                "fullmag_fem_backend_copy_local_node_geometry_v1 received invalid output range or buffer");
            return FULLMAG_FEM_ERR_INVALID;
        }
        std::vector<double> chunk;
        std::string error;
        if (!fullmag::fem::collect_live_node_geometry_chunk(
                handle->context,
                expected_total_nodes,
                expected_total_cells,
                first_node,
                node_count,
                chunk,
                error)) {
            fullmag_fem_set_handle_error(
                handle,
                "live MFEM node geometry rejected: " + error);
            return FULLMAG_FEM_ERR_INVALID;
        }
        std::copy(chunk.begin(), chunk.end(), out_nodes_xyz);
        handle->last_error.clear();
        fullmag_fem_clear_global_error();
        return FULLMAG_FEM_OK;
    } catch (const std::exception &ex) {
        fullmag_fem_set_handle_error(
            handle,
            std::string("fullmag_fem_backend_copy_local_node_geometry_v1 failed: ") + ex.what());
        return FULLMAG_FEM_ERR_INTERNAL;
    } catch (...) {
        fullmag_fem_set_handle_error(
            handle,
            "fullmag_fem_backend_copy_local_node_geometry_v1 failed with an unknown exception");
        return FULLMAG_FEM_ERR_INTERNAL;
    }
#else
    (void)expected_total_nodes;
    (void)expected_total_cells;
    (void)first_node;
    (void)node_count;
    (void)out_nodes_xyz;
    (void)out_nodes_xyz_len;
    fullmag_fem_set_handle_error(handle, kUnavailableMessage);
    return FULLMAG_FEM_ERR_UNAVAILABLE;
#endif
}

int fullmag_fem_backend_copy_local_cell_geometry_v1(
    fullmag_fem_backend *handle,
    uint64_t expected_total_nodes,
    uint64_t expected_total_cells,
    uint64_t first_cell,
    uint64_t cell_count,
    uint32_t *out_cells,
    uint64_t out_cells_len)
{
    if (handle == nullptr) {
        fullmag_fem_set_global_error(
            "fullmag_fem_backend_copy_local_cell_geometry_v1 received null handle");
        return FULLMAG_FEM_ERR_INVALID;
    }

#if FULLMAG_HAS_MFEM_STACK
    try {
        if (cell_count == 0u || cell_count > kMaxLiveGeometryChunk ||
            cell_count > std::numeric_limits<uint64_t>::max() / kLiveCellRecordWidth ||
            out_cells == nullptr ||
            !valid_geometry_output_span(out_cells, out_cells_len) ||
            out_cells_len != cell_count * kLiveCellRecordWidth) {
            fullmag_fem_set_handle_error(
                handle,
                "fullmag_fem_backend_copy_local_cell_geometry_v1 received invalid output range or buffer");
            return FULLMAG_FEM_ERR_INVALID;
        }
        std::vector<uint32_t> chunk;
        std::string error;
        if (!fullmag::fem::collect_live_cell_geometry_chunk(
                handle->context,
                expected_total_nodes,
                expected_total_cells,
                first_cell,
                cell_count,
                chunk,
                error)) {
            fullmag_fem_set_handle_error(
                handle,
                "live MFEM cell geometry rejected: " + error);
            return FULLMAG_FEM_ERR_INVALID;
        }
        std::copy(chunk.begin(), chunk.end(), out_cells);
        handle->last_error.clear();
        fullmag_fem_clear_global_error();
        return FULLMAG_FEM_OK;
    } catch (const std::exception &ex) {
        fullmag_fem_set_handle_error(
            handle,
            std::string("fullmag_fem_backend_copy_local_cell_geometry_v1 failed: ") + ex.what());
        return FULLMAG_FEM_ERR_INTERNAL;
    } catch (...) {
        fullmag_fem_set_handle_error(
            handle,
            "fullmag_fem_backend_copy_local_cell_geometry_v1 failed with an unknown exception");
        return FULLMAG_FEM_ERR_INTERNAL;
    }
#else
    (void)expected_total_nodes;
    (void)expected_total_cells;
    (void)first_cell;
    (void)cell_count;
    (void)out_cells;
    (void)out_cells_len;
    fullmag_fem_set_handle_error(handle, kUnavailableMessage);
    return FULLMAG_FEM_ERR_UNAVAILABLE;
#endif
}

int fullmag_fem_backend_solver_attempt_count_v1(
    fullmag_fem_backend *handle,
    uint64_t *out_count)
{
    if (handle == nullptr || out_count == nullptr) {
        fullmag_fem_set_handle_error(handle, "solver attempt count requires non-null handle and output");
        return FULLMAG_FEM_ERR_INVALID;
    }
    *out_count = static_cast<uint64_t>(handle->context.stepper.attempt_trace.records.size());
    return FULLMAG_FEM_OK;
}

int fullmag_fem_backend_copy_solver_attempts_v1(
    fullmag_fem_backend *handle,
    fullmag_fem_solver_attempt_record_v1 *out_records,
    uint64_t capacity,
    uint64_t *out_count)
{
    if (handle == nullptr || out_count == nullptr || (capacity > 0u && out_records == nullptr)) {
        fullmag_fem_set_handle_error(handle, "solver attempt copy requires valid handle, output count, and capacity buffer");
        return FULLMAG_FEM_ERR_INVALID;
    }
    const auto &records = handle->context.stepper.attempt_trace.records;
    *out_count = static_cast<uint64_t>(records.size());
    if (capacity < records.size()) {
        fullmag_fem_set_handle_error(handle, "solver attempt copy capacity is smaller than the current trace");
        return FULLMAG_FEM_ERR_INVALID;
    }
    for (size_t index = 0; index < records.size(); ++index) {
        const auto &source = records[index];
        auto &target = out_records[index];
        target = {};
        target.abi_version = FULLMAG_FEM_SOLVER_ATTEMPT_RECORD_V1_ABI_VERSION;
        target.struct_size = sizeof(target);
        target.attempt = source.attempt;
        target.target_step = source.target_step;
        target.time_seconds = source.time_seconds;
        target.dt_attempt_seconds = source.dt_attempt_seconds;
        target.eta = source.eta;
        target.max_norm_defect = source.max_norm_defect;
        target.max_spin_rotation = source.max_spin_rotation;
        target.decision = static_cast<uint32_t>(source.decision);
        target.reason = source.reason;
        target.dt_next_seconds = source.dt_next_seconds;
        target.demag_solve_count = source.demag_solve_count;
        target.demag_linear_iterations = source.demag_linear_iterations;
        target.demag_linear_residual = source.demag_linear_residual;
        target.rhs_evaluations = source.rhs_evaluations;
        target.estimator_order = source.estimator_order;
    }
    return FULLMAG_FEM_OK;
}

int fullmag_fem_backend_copy_solver_attempts_v2(
    fullmag_fem_backend *handle,
    fullmag_fem_solver_attempt_record_v2 *out_records,
    uint64_t capacity,
    uint64_t *out_count)
{
    if (handle == nullptr || out_count == nullptr || (capacity > 0u && out_records == nullptr)) {
        fullmag_fem_set_handle_error(handle, "solver attempt v2 copy requires valid handle, output count, and capacity buffer");
        return FULLMAG_FEM_ERR_INVALID;
    }
    const auto &records = handle->context.stepper.attempt_trace.records;
    *out_count = static_cast<uint64_t>(records.size());
    if (capacity < records.size()) {
        fullmag_fem_set_handle_error(handle, "solver attempt v2 copy capacity is smaller than the current trace");
        return FULLMAG_FEM_ERR_INVALID;
    }
    for (size_t index = 0; index < records.size(); ++index) {
        const auto &source = records[index];
        auto &target = out_records[index];
        target = {};
        target.abi_version = FULLMAG_FEM_SOLVER_ATTEMPT_RECORD_V2_ABI_VERSION;
        target.struct_size = sizeof(target);
        target.attempt = source.attempt;
        target.target_step = source.target_step;
        target.time_seconds = source.time_seconds;
        target.dt_attempt_seconds = source.dt_attempt_seconds;
        target.eta = source.eta;
        target.max_norm_defect = source.max_norm_defect;
        target.max_spin_rotation = source.max_spin_rotation;
        target.decision = static_cast<uint32_t>(source.decision);
        target.reason = source.reason;
        target.dt_next_seconds = source.dt_next_seconds;
        target.demag_solve_count = source.demag_solve_count;
        target.demag_linear_iterations = source.demag_linear_iterations;
        target.demag_linear_residual = source.demag_linear_residual;
        target.rhs_evaluations = source.rhs_evaluations;
        target.estimator_order = source.estimator_order;
        target.error_norm_type = source.error_norm_type;
        target.active_node_count = source.active_node_count;
        target.active_measure = source.active_measure;
        target.normalization_denominator = source.normalization_denominator;
        target.max_scaled_error = source.max_scaled_error;
        target.weighted_rms_error = source.weighted_rms_error;
    }
    return FULLMAG_FEM_OK;
}

int fullmag_fem_backend_take_accepted_energy_proof_v1(
    fullmag_fem_backend *handle,
    fullmag_fem_accepted_energy_proof_v1 *out_proof)
{
    if (handle == nullptr || out_proof == nullptr) {
        fullmag_fem_set_handle_error(
            handle, "accepted-energy proof query requires non-null handle and output");
        return FULLMAG_FEM_ERR_INVALID;
    }
    if (out_proof->abi_version !=
            FULLMAG_FEM_ACCEPTED_ENERGY_PROOF_V1_ABI_VERSION ||
        out_proof->struct_size != sizeof(fullmag_fem_accepted_energy_proof_v1)) {
        fullmag_fem_set_handle_error(
            handle, "accepted-energy proof query received incompatible ABI version or size");
        return FULLMAG_FEM_ERR_INVALID;
    }
    const auto source = handle->context.relaxation.accepted_energy_proof;
    fullmag_fem_accepted_energy_proof_v1 result{};
    result.abi_version = FULLMAG_FEM_ACCEPTED_ENERGY_PROOF_V1_ABI_VERSION;
    result.struct_size = sizeof(result);
    result.accepted_energy_proof_available = source.available ? 1 : 0;
    if (source.available) {
        result.accepted_energy_delta_j = source.delta_j;
        result.accepted_energy_roundoff_bound_j = source.roundoff_bound_j;
        result.accepted_energy_delta_upper_j = source.delta_upper_j;
        result.armijo_increment_rhs_j = source.armijo_rhs_j;
    }
    *out_proof = result;
    handle->context.relaxation.accepted_energy_proof = {};
    return FULLMAG_FEM_OK;
}

int fullmag_fem_backend_stage_completion(
    fullmag_fem_backend *handle,
    fullmag_fem_stage_completion *out_completion
) {
    if (out_completion == nullptr) {
        fullmag_fem_set_handle_error(
            handle,
            "fullmag_fem_backend_stage_completion received null out_completion");
        return FULLMAG_FEM_ERR_INVALID;
    }
    if (handle == nullptr) {
        fullmag_fem_set_global_error("fullmag_fem_backend_stage_completion received null handle");
        return FULLMAG_FEM_ERR_INVALID;
    }
    *out_completion = fullmag::fem::stage_completion_snapshot(handle->context);
    return FULLMAG_FEM_OK;
}

int fullmag_fem_backend_get_device_info(
    fullmag_fem_backend *handle,
    fullmag_fem_device_info *out_info
) {
    if (out_info == nullptr) {
        fullmag_fem_set_handle_error(handle, "fullmag_fem_backend_get_device_info received null out_info");
        return FULLMAG_FEM_ERR_INVALID;
    }
    if (handle == nullptr) {
        fullmag_fem_set_global_error("fullmag_fem_backend_get_device_info received null handle");
        return FULLMAG_FEM_ERR_INVALID;
    }
    handle->last_error.clear();
    *out_info = fullmag::fem::device_info_snapshot(handle->context);
    return FULLMAG_FEM_OK;
}

int fullmag_fem_get_runtime_build_info(fullmag_fem_runtime_build_info *out_info)
{
    if (out_info == nullptr) {
        fullmag_fem_set_global_error("fullmag_fem_get_runtime_build_info received null out_info");
        return FULLMAG_FEM_ERR_INVALID;
    }
    if (!fullmag::fem::runtime_build_info(*out_info)) {
        fullmag_fem_set_global_error(
            "fullmag_fem runtime build identity is unavailable without the MFEM stack");
        return FULLMAG_FEM_ERR_UNAVAILABLE;
    }
    fullmag_fem_clear_global_error();
    return FULLMAG_FEM_OK;
}

int fullmag_fem_get_runtime_build_info_v2(fullmag_fem_runtime_build_info_v2 *out_info)
{
    if (out_info == nullptr) {
        fullmag_fem_set_global_error("fullmag_fem_get_runtime_build_info_v2 received null out_info");
        return FULLMAG_FEM_ERR_INVALID;
    }
    if (!fullmag::fem::runtime_build_info_v2(*out_info)) {
        fullmag_fem_set_global_error(
            "fullmag_fem runtime build identity v2 is unavailable without the MFEM stack");
        return FULLMAG_FEM_ERR_UNAVAILABLE;
    }
    fullmag_fem_clear_global_error();
    return FULLMAG_FEM_OK;
}

int fullmag_fem_backend_get_transfer_audit(
    fullmag_fem_backend *handle,
    fullmag_fem_transfer_audit *out_audit
) {
    if (out_audit == nullptr) {
        fullmag_fem_set_handle_error(
            handle,
            "fullmag_fem_backend_get_transfer_audit received null out_audit");
        return FULLMAG_FEM_ERR_INVALID;
    }
    if (handle == nullptr) {
        fullmag_fem_set_global_error("fullmag_fem_backend_get_transfer_audit received null handle");
        return FULLMAG_FEM_ERR_INVALID;
    }
    *out_audit = fullmag::fem::transfer_audit_snapshot(handle->context);
    return FULLMAG_FEM_OK;
}

int fullmag_fem_backend_get_gpu_state_info(
    fullmag_fem_backend *handle,
    fullmag_fem_gpu_state_info *out_info
) {
    if (out_info == nullptr) {
        fullmag_fem_set_handle_error(
            handle,
            "fullmag_fem_backend_get_gpu_state_info received null out_info");
        return FULLMAG_FEM_ERR_INVALID;
    }
    if (handle == nullptr) {
        fullmag_fem_set_global_error("fullmag_fem_backend_get_gpu_state_info received null handle");
        return FULLMAG_FEM_ERR_INVALID;
    }
    *out_info = fullmag::fem::gpu_state_info(handle->context);
    return FULLMAG_FEM_OK;
}

int fullmag_fem_backend_get_gpu_demag_amg_coarse_relax_type_v1(
    fullmag_fem_backend *handle,
    int32_t *out_relax_type
) {
    if (out_relax_type == nullptr) {
        fullmag_fem_set_handle_error(
            handle,
            "fullmag_fem_backend_get_gpu_demag_amg_coarse_relax_type_v1 "
            "received null out_relax_type");
        return FULLMAG_FEM_ERR_INVALID;
    }
    if (handle == nullptr) {
        fullmag_fem_set_global_error(
            "fullmag_fem_backend_get_gpu_demag_amg_coarse_relax_type_v1 "
            "received null handle");
        return FULLMAG_FEM_ERR_INVALID;
    }
    std::int32_t relax_type = -1;
    std::string error;
    if (!fullmag::fem::read_device_demag_amg_coarse_relax_type(
            handle->context, relax_type, error)) {
        fullmag_fem_set_handle_error(handle, error);
        return FULLMAG_FEM_ERR_INTERNAL;
    }
    *out_relax_type = relax_type;
    return FULLMAG_FEM_OK;
}

int fullmag_fem_backend_get_gpu_demag_linear_solver_v1(
    fullmag_fem_backend *handle,
    uint32_t *out_linear_solver
) {
    if (out_linear_solver == nullptr) {
        fullmag_fem_set_handle_error(
            handle,
            "fullmag_fem_backend_get_gpu_demag_linear_solver_v1 "
            "received null out_linear_solver");
        return FULLMAG_FEM_ERR_INVALID;
    }
    if (handle == nullptr) {
        fullmag_fem_set_global_error(
            "fullmag_fem_backend_get_gpu_demag_linear_solver_v1 received null handle");
        return FULLMAG_FEM_ERR_INVALID;
    }
    switch (fullmag::fem::gpu_demag_poisson_linear_solver(handle->context)) {
    case fullmag::fem::GpuDemagPoissonLinearSolver::HypreKrylov:
        *out_linear_solver = FULLMAG_FEM_GPU_DEMAG_LINEAR_SOLVER_HYPRE_KRYLOV;
        break;
    case fullmag::fem::GpuDemagPoissonLinearSolver::CudssDirect:
        *out_linear_solver = FULLMAG_FEM_GPU_DEMAG_LINEAR_SOLVER_CUDSS_DIRECT;
        break;
    case fullmag::fem::GpuDemagPoissonLinearSolver::CudssFp32Refined:
        *out_linear_solver = FULLMAG_FEM_GPU_DEMAG_LINEAR_SOLVER_CUDSS_FP32_REFINED;
        break;
    case fullmag::fem::GpuDemagPoissonLinearSolver::Unavailable:
    default:
        *out_linear_solver = FULLMAG_FEM_GPU_DEMAG_LINEAR_SOLVER_UNAVAILABLE;
        break;
    }
    return FULLMAG_FEM_OK;
}

int fullmag_fem_backend_get_gpu_demag_linear_solver_provenance_v1(
    const fullmag_fem_backend *handle,
    fullmag_fem_gpu_demag_linear_solver_provenance_v1 *out_provenance
) {
    if (out_provenance == nullptr) {
        fullmag_fem_set_global_error(
            "fullmag_fem_backend_get_gpu_demag_linear_solver_provenance_v1 "
            "received null out_provenance");
        return FULLMAG_FEM_ERR_INVALID;
    }
    if (handle == nullptr) {
        fullmag_fem_set_global_error(
            "fullmag_fem_backend_get_gpu_demag_linear_solver_provenance_v1 received null handle");
        return FULLMAG_FEM_ERR_INVALID;
    }
    *out_provenance = {};
    switch (fullmag::fem::gpu_demag_poisson_linear_solver(handle->context)) {
    case fullmag::fem::GpuDemagPoissonLinearSolver::HypreKrylov:
        out_provenance->resolved_linear_solver =
            FULLMAG_FEM_GPU_DEMAG_LINEAR_SOLVER_HYPRE_KRYLOV;
        break;
    case fullmag::fem::GpuDemagPoissonLinearSolver::CudssDirect:
        out_provenance->resolved_linear_solver =
            FULLMAG_FEM_GPU_DEMAG_LINEAR_SOLVER_CUDSS_DIRECT;
        break;
    case fullmag::fem::GpuDemagPoissonLinearSolver::CudssFp32Refined:
        out_provenance->resolved_linear_solver =
            FULLMAG_FEM_GPU_DEMAG_LINEAR_SOLVER_CUDSS_FP32_REFINED;
        break;
    case fullmag::fem::GpuDemagPoissonLinearSolver::Unavailable:
    default:
        out_provenance->resolved_linear_solver =
            FULLMAG_FEM_GPU_DEMAG_LINEAR_SOLVER_UNAVAILABLE;
        break;
    }
    fullmag::fem::GpuDemagCudssResolution resolution{};
    if (fullmag::fem::gpu_demag_linear_solver_provenance(handle->context, resolution)) {
        out_provenance->requested_strategy =
            static_cast<uint32_t>(resolution.requested_strategy);
        out_provenance->fallback_reason =
            static_cast<uint32_t>(resolution.fallback_reason);
        out_provenance->estimated_device_peak_bytes =
            resolution.estimated_device_peak_bytes > 0
                ? static_cast<uint64_t>(resolution.estimated_device_peak_bytes)
                : 0u;
        out_provenance->device_budget_bytes = resolution.device_budget_bytes;
        out_provenance->factor_nnz =
            resolution.factor_nnz > 0 ? static_cast<uint64_t>(resolution.factor_nnz) : 0u;
        out_provenance->factor_device_bytes = resolution.factor_device_bytes;
    } else {
#if FULLMAG_HAS_MFEM_STACK
        out_provenance->requested_strategy =
            static_cast<uint32_t>(handle->context.poisson_demag.gpu_solver_strategy);
#else
        out_provenance->requested_strategy = FULLMAG_FEM_GPU_DEMAG_SOLVER_STRATEGY_AUTO;
#endif
        out_provenance->fallback_reason = FULLMAG_FEM_GPU_DEMAG_FALLBACK_NONE;
    }
    return FULLMAG_FEM_OK;
}

int fullmag_fem_backend_demag_fem_bem_provenance_v1(
    fullmag_fem_backend *handle,
    fullmag_fem_demag_fem_bem_provenance_v1 *out_provenance
) {
    if (out_provenance == nullptr) {
        fullmag_fem_set_handle_error(
            handle,
            "fullmag_fem_backend_demag_fem_bem_provenance_v1 received null out_provenance");
        return FULLMAG_FEM_ERR_INVALID;
    }
    if (handle == nullptr) {
        fullmag_fem_set_global_error(
            "fullmag_fem_backend_demag_fem_bem_provenance_v1 received null handle");
        return FULLMAG_FEM_ERR_INVALID;
    }
    if (out_provenance->abi_version !=
            FULLMAG_FEM_DEMAG_FEM_BEM_PROVENANCE_V1_ABI_VERSION ||
        out_provenance->struct_size !=
            sizeof(fullmag_fem_demag_fem_bem_provenance_v1)) {
        fullmag_fem_set_handle_error(
            handle,
            "fullmag_fem_backend_demag_fem_bem_provenance_v1 received unsupported abi_version or struct_size");
        return FULLMAG_FEM_ERR_INVALID;
    }

    fullmag_fem_demag_fem_bem_provenance_v1 provenance{};
    provenance.abi_version = FULLMAG_FEM_DEMAG_FEM_BEM_PROVENANCE_V1_ABI_VERSION;
    provenance.struct_size = sizeof(provenance);
#if FULLMAG_HAS_MFEM_STACK
    const auto *workspace = fullmag::fem::demag_fem_bem_workspace(handle->context);
    if (workspace != nullptr && handle->context.demag_fem_bem.ready &&
        workspace->boundary_operator.size() != 0u) {
        provenance.available = 1u;
        provenance.boundary_node_count = workspace->surface.boundary_nodes.size();
        provenance.boundary_triangle_count = workspace->surface.triangles.size();
        provenance.near_block_count = workspace->boundary_operator.near_block_count();
        provenance.far_block_count = workspace->boundary_operator.far_block_count();
        provenance.near_entry_count = workspace->boundary_operator.near_entry_count();
        provenance.far_row_count = workspace->boundary_operator.far_row_count();
        provenance.max_rank = workspace->boundary_operator.max_rank_observed();
        provenance.relative_error_estimate =
            workspace->boundary_operator.relative_error_estimate();
        provenance.resident_bytes = workspace->boundary_operator.resident_bytes();
        provenance.operator_build_count = workspace->boundary_operator_build_count;
        provenance.operator_upload_count = workspace->boundary_operator_upload_count;
        provenance.apply_count = workspace->boundary_operator_apply_count;
        std::snprintf(
            provenance.operator_mode,
            sizeof(provenance.operator_mode),
            "%s",
            workspace->boundary_operator.mode());
        std::snprintf(
            provenance.operator_fingerprint,
            sizeof(provenance.operator_fingerprint),
            "%s",
            workspace->boundary_operator.fingerprint().c_str());

        if (handle->context.poisson_demag.gpu_demag_mode ==
                FULLMAG_FEM_GPU_DEMAG_DEVICE_HYPRE_FEM_BEM &&
            workspace->gpu_workspace_ready && workspace->gpu_workspace != nullptr) {
            const auto *gpu_workspace = static_cast<const fullmag::fem::GpuDemagFemBemWorkspace *>(
                workspace->gpu_workspace);
            if (!gpu_workspace->ready) {
                fullmag_fem_set_handle_error(
                    handle,
                    "fullmag_fem_backend_demag_fem_bem_provenance_v1 found an unready GPU BEM workspace");
                return FULLMAG_FEM_ERR_INTERNAL;
            }
            provenance.near_entry_count = gpu_workspace->near_entry_count;
            provenance.far_row_count = gpu_workspace->far_row_count;
            provenance.max_rank = gpu_workspace->max_rank;
            provenance.relative_error_estimate = gpu_workspace->relative_error_estimate;
            provenance.device_bytes = gpu_workspace->device_bytes;
            provenance.operator_build_count = gpu_workspace->operator_build_count;
            provenance.operator_upload_count = gpu_workspace->operator_upload_count;
            provenance.apply_count = gpu_workspace->boundary_operator_apply_count;
            std::snprintf(
                provenance.operator_mode,
                sizeof(provenance.operator_mode),
                "%s",
                "device_hypre_fem_bem");
            std::snprintf(
                provenance.operator_fingerprint,
                sizeof(provenance.operator_fingerprint),
                "%s",
                gpu_workspace->operator_fingerprint.c_str());
        }
    }
#else
    (void)handle;
#endif
    *out_provenance = provenance;
    return FULLMAG_FEM_OK;
}

int fullmag_fem_backend_get_gpu_rk_plan_info(
    fullmag_fem_backend *handle,
    fullmag_fem_gpu_rk_plan_info *out_info
) {
    if (out_info == nullptr) {
        fullmag_fem_set_handle_error(
            handle,
            "fullmag_fem_backend_get_gpu_rk_plan_info received null out_info");
        return FULLMAG_FEM_ERR_INVALID;
    }
    if (handle == nullptr) {
        fullmag_fem_set_global_error("fullmag_fem_backend_get_gpu_rk_plan_info received null handle");
        return FULLMAG_FEM_ERR_INVALID;
    }
    std::string reason;
    const auto plan = fullmag::fem::gpu_rk_plan_device_resident(handle->context, reason);
    *out_info = {};
    out_info->exchange_only_enabled = plan.enabled ? 1 : 0;
    out_info->stage_count = plan.stage_count;
    out_info->uses_cuda_kernels = plan.uses_cuda_kernels ? 1 : 0;
    out_info->allows_exchange_host_sync = plan.allows_exchange_host_sync ? 1 : 0;
    out_info->stage_exchange_device_resident =
        plan.stage_exchange_device_resident ? 1 : 0;
    out_info->uses_gpu_poisson = plan.uses_gpu_poisson ? 1 : 0;
    std::snprintf(
        out_info->exchange_operator_mode,
        sizeof(out_info->exchange_operator_mode),
        "%s",
        plan.exchange_operator_mode != nullptr ? plan.exchange_operator_mode : "unsupported");
    std::snprintf(
        out_info->demag_operator_mode,
        sizeof(out_info->demag_operator_mode),
        "%s",
        plan.demag_operator_mode != nullptr ? plan.demag_operator_mode : "none");
    std::snprintf(
        out_info->hypre_execution_policy,
        sizeof(out_info->hypre_execution_policy),
        "%s",
        plan.hypre_execution_policy != nullptr ? plan.hypre_execution_policy : "none");
    std::snprintf(
        out_info->demag_residency,
        sizeof(out_info->demag_residency),
        "%s",
        plan.demag_residency != nullptr ? plan.demag_residency : "none");
    if (!reason.empty()) {
        std::snprintf(out_info->reason, sizeof(out_info->reason), "%s", reason.c_str());
    }
    return FULLMAG_FEM_OK;
}

int fullmag_fem_backend_validate_strict_gpu_rk_plan(fullmag_fem_backend *handle) {
    if (handle == nullptr) {
        fullmag_fem_set_global_error(
            "fullmag_fem_backend_validate_strict_gpu_rk_plan received null handle");
        return FULLMAG_FEM_ERR_INVALID;
    }
    std::string reason;
    const auto plan = fullmag::fem::gpu_rk_plan_device_resident(handle->context, reason);
    if (!fullmag::fem::gpu_rk_plan_is_strict_device_resident(plan, reason)) {
        fullmag_fem_set_handle_error(handle, reason.c_str());
        return FULLMAG_FEM_ERR_UNAVAILABLE;
    }
    return FULLMAG_FEM_OK;
}

int fullmag_fem_backend_get_cuda_wait_mode_provenance_v1(
    fullmag_fem_backend *handle,
    fullmag_cuda_wait_mode_provenance_v1 *out_provenance
) {
    if (out_provenance == nullptr) {
        fullmag_fem_set_handle_error(
            handle,
            "fullmag_fem_backend_get_cuda_wait_mode_provenance_v1 received null out_provenance");
        return FULLMAG_FEM_ERR_INVALID;
    }
    if (handle == nullptr) {
        fullmag_fem_set_global_error(
            "fullmag_fem_backend_get_cuda_wait_mode_provenance_v1 received null handle");
        return FULLMAG_FEM_ERR_INVALID;
    }
    if (out_provenance->abi_version != FULLMAG_CUDA_WAIT_MODE_PROVENANCE_ABI_V1
        || out_provenance->struct_size != sizeof(fullmag_cuda_wait_mode_provenance_v1)) {
        fullmag_fem_set_handle_error(
            handle,
            "fullmag_fem_backend_get_cuda_wait_mode_provenance_v1 received unsupported ABI layout");
        return FULLMAG_FEM_ERR_INVALID;
    }
    if (!handle->context.mfem_context.cuda_wait_mode_provenance_valid) {
        fullmag_fem_set_handle_error(
            handle,
            "native FEM CUDA wait-mode provenance is unavailable for this backend");
        return FULLMAG_FEM_ERR_UNAVAILABLE;
    }
    *out_provenance = handle->context.mfem_context.cuda_wait_mode_provenance;
    return FULLMAG_FEM_OK;
}

int fullmag_fem_backend_gpu_execution_receipt_v1(
    fullmag_fem_backend *handle,
    fullmag_fem_gpu_execution_receipt_v1 *out_receipt
) {
    if (out_receipt == nullptr) {
        fullmag_fem_set_handle_error(
            handle,
            "fullmag_fem_backend_gpu_execution_receipt_v1 received null out_receipt");
        return FULLMAG_FEM_ERR_INVALID;
    }
    if (handle == nullptr) {
        fullmag_fem_set_global_error(
            "fullmag_fem_backend_gpu_execution_receipt_v1 received null handle");
        return FULLMAG_FEM_ERR_INVALID;
    }
    if (out_receipt->abi_version != FULLMAG_FEM_GPU_EXECUTION_RECEIPT_ABI_V1) {
        fullmag_fem_set_handle_error(
            handle,
            "fullmag_fem_backend_gpu_execution_receipt_v1 received unsupported abi_version");
        return FULLMAG_FEM_ERR_INVALID;
    }
    if (out_receipt->struct_size != sizeof(fullmag_fem_gpu_execution_receipt_v1)) {
        fullmag_fem_set_handle_error(
            handle,
            "fullmag_fem_backend_gpu_execution_receipt_v1 received unsupported struct_size");
        return FULLMAG_FEM_ERR_INVALID;
    }

    const auto snapshot = fullmag::fem::gpu_execution_receipt_snapshot(
        handle->context.gpu_state.execution_receipt);
    if (!snapshot.plan_resolved) {
        fullmag_fem_set_handle_error(
            handle,
            "fullmag_fem_backend_gpu_execution_receipt_v1 has no resolved execution plan");
        return FULLMAG_FEM_ERR_INVALID;
    }
    if (!snapshot.accounting_valid) {
        fullmag_fem_set_handle_error(
            handle,
            "fullmag_fem_backend_gpu_execution_receipt_v1 accounting is invalid");
        return FULLMAG_FEM_ERR_INTERNAL;
    }
    fullmag_fem_gpu_execution_receipt_v1 receipt{};
    receipt.abi_version = FULLMAG_FEM_GPU_EXECUTION_RECEIPT_ABI_V1;
    receipt.struct_size = sizeof(receipt);
    receipt.execution_class = gpu_execution_class_to_abi(snapshot.execution_class);
    receipt.precision = snapshot.precision;
    receipt.integrator = snapshot.integrator;
    receipt.device_ordinal = snapshot.device_ordinal;
    receipt.required_operator_mask = snapshot.required_operator_mask;
    receipt.resolved_device_operator_mask = snapshot.resolved_device_operator_mask;
    receipt.resolved_host_operator_mask = snapshot.resolved_host_operator_mask;
    receipt.resolved_unknown_operator_mask = snapshot.resolved_unknown_operator_mask;
    receipt.executed_device_operator_mask = snapshot.executed_device_operator_mask;
    receipt.executed_host_operator_mask = snapshot.executed_host_operator_mask;
    receipt.executed_unknown_operator_mask = snapshot.executed_unknown_operator_mask;
    receipt.fallback_count = snapshot.fallback_count;
    receipt.accepted_step_count = snapshot.accepted_step_count;
    receipt.rejected_attempt_count = snapshot.rejected_attempt_count;
    receipt.failed_attempt_count = snapshot.failed_attempt_count;
    receipt.hot_loop_compute_h2d_bytes = snapshot.hot_loop_compute_h2d_bytes;
    receipt.hot_loop_compute_d2h_bytes = snapshot.hot_loop_compute_d2h_bytes;
    receipt.hot_loop_compute_host_sync_count = snapshot.hot_loop_compute_host_sync_count;
    *out_receipt = receipt;
    return FULLMAG_FEM_OK;
}

int fullmag_fem_backend_gpu_performance_snapshot_v1(
    fullmag_fem_backend *handle,
    fullmag_fem_gpu_performance_snapshot_v1 *out_snapshot
) {
    if (out_snapshot == nullptr) {
        fullmag_fem_set_handle_error(
            handle,
            "fullmag_fem_backend_gpu_performance_snapshot_v1 received null out_snapshot");
        return FULLMAG_FEM_ERR_INVALID;
    }
    if (handle == nullptr) {
        fullmag_fem_set_global_error(
            "fullmag_fem_backend_gpu_performance_snapshot_v1 received null handle");
        return FULLMAG_FEM_ERR_INVALID;
    }
    if (out_snapshot->abi_version !=
            FULLMAG_FEM_GPU_PERFORMANCE_SNAPSHOT_V1_ABI_VERSION ||
        out_snapshot->struct_size !=
            sizeof(fullmag_fem_gpu_performance_snapshot_v1)) {
        fullmag_fem_set_handle_error(
            handle,
            "fullmag_fem_backend_gpu_performance_snapshot_v1 received unsupported abi_version or struct_size");
        return FULLMAG_FEM_ERR_INVALID;
    }
    const auto snapshot = fullmag::fem::gpu_performance_snapshot(
        handle->context.gpu_state.performance_counters);
    *out_snapshot = snapshot;
    if (snapshot.available == 0u) {
        fullmag_fem_set_handle_error(
            handle,
            "fullmag_fem GPU performance snapshot is unavailable for CPU execution");
        return FULLMAG_FEM_ERR_UNAVAILABLE;
    }
    handle->last_error.clear();
    fullmag_fem_clear_global_error();
    return FULLMAG_FEM_OK;
}

const char *fullmag_fem_backend_last_error(fullmag_fem_backend *handle) {
    if (handle != nullptr) {
        return handle->last_error.empty() ? nullptr : handle->last_error.c_str();
    }
    return fullmag_fem_get_global_error();
}

void fullmag_fem_backend_destroy(fullmag_fem_backend *handle) {
    if (handle != nullptr) {
        fullmag::fem::destroy_backend_runtime(handle->context);
    }
    delete handle;
}

int fullmag_fem_backend_upload_strain(
    fullmag_fem_backend *handle,
    const double *strain_voigt,
    uint64_t len,
    int uniform
) {
    if (fullmag::fem::reject_unqualified_mapped_operation(handle, __func__)) {
        return FULLMAG_FEM_ERR_UNAVAILABLE;
    }
    if (handle == nullptr) {
        fullmag_fem_set_global_error("fullmag_fem_backend_upload_strain received null handle");
        return FULLMAG_FEM_ERR_INVALID;
    }
    if (strain_voigt == nullptr || len == 0) {
        fullmag_fem_set_handle_error(handle, "strain data pointer is null or length is zero");
        return FULLMAG_FEM_ERR_INVALID;
    }
    handle->last_error.clear();
    if (!fullmag::fem::upload_magnetoelastic_strain(
            handle->context,
            strain_voigt,
            len,
            uniform != 0,
            handle->last_error)) {
        fullmag_fem_set_handle_error(handle, handle->last_error);
        return FULLMAG_FEM_ERR_INTERNAL;
    }
    return FULLMAG_FEM_OK;
}

int fullmag_fem_eigen_dense(fullmag_fem_eigen_dense_desc *desc) {
    return fullmag::fem::solve_dense_generalized_eigenproblem(desc);
}

int fullmag_fem_backend_configure_mechanics_v1(
    fullmag_fem_backend *handle,
    const fullmag_fem_mechanics_desc_v1 *desc
) {
    return fullmag_fem_backend_configure_mechanics_ext_v1(handle, desc, nullptr);
}

int fullmag_fem_backend_configure_mechanics_ext_v1(
    fullmag_fem_backend *handle,
    const fullmag_fem_mechanics_desc_v1 *desc,
    const fullmag_fem_mechanics_ext_v1 *ext
) {
    return fullmag_fem_backend_configure_mechanics_v21_v1(handle, desc, ext, nullptr);
}

int fullmag_fem_backend_configure_mechanics_v21_v1(
    fullmag_fem_backend *handle,
    const fullmag_fem_mechanics_desc_v1 *desc,
    const fullmag_fem_mechanics_ext_v1 *ext,
    const fullmag_fem_mechanics_v21_ext_v1 *v21
) {
    return fullmag_fem_backend_configure_mechanics_v22_v1(handle, desc, ext, v21, nullptr);
}

int fullmag_fem_backend_get_mechanics_v21_telemetry_v1(
    fullmag_fem_backend *handle,
    fullmag_fem_mechanics_v21_telemetry_v1 *out_telemetry
) {
    if (handle == nullptr || out_telemetry == nullptr) {
        fullmag_fem_set_global_error(
            "fullmag_fem_backend_get_mechanics_v21_telemetry_v1 received null pointer");
        return FULLMAG_FEM_ERR_INVALID;
    }
    *out_telemetry = {};
    out_telemetry->abi_version = FULLMAG_FEM_MECHANICS_V21_TELEMETRY_ABI_VERSION;
    out_telemetry->struct_size = static_cast<uint32_t>(sizeof(fullmag_fem_mechanics_v21_telemetry_v1));
    std::string error;
#if FULLMAG_HAS_CUDA_RUNTIME
    if (fullmag::fem::gpu_mechanics_is_active(handle->context)) {
        if (!fullmag::fem::query_gpu_mechanics_v21_telemetry(
                handle->context, *out_telemetry, error)) {
            fullmag_fem_set_handle_error(handle, error);
            return FULLMAG_FEM_ERR_INTERNAL;
        }
        handle->last_error.clear();
        return FULLMAG_FEM_OK;
    }
#endif
    if (!fullmag::fem::query_cpu_mechanics_v21_telemetry(
            handle->context, *out_telemetry, error)) {
        fullmag_fem_set_handle_error(handle, error);
        return FULLMAG_FEM_ERR_INTERNAL;
    }
    handle->last_error.clear();
    return FULLMAG_FEM_OK;
}

int fullmag_fem_backend_get_gpu_mechanics_amg_coarse_relax_type_v1(
    fullmag_fem_backend *handle,
    int32_t *out_relax_type
) {
    if (out_relax_type == nullptr) {
        fullmag_fem_set_handle_error(
            handle,
            "fullmag_fem_backend_get_gpu_mechanics_amg_coarse_relax_type_v1 received null out_relax_type");
        return FULLMAG_FEM_ERR_INVALID;
    }
    if (handle == nullptr) {
        fullmag_fem_set_global_error(
            "fullmag_fem_backend_get_gpu_mechanics_amg_coarse_relax_type_v1 received null handle");
        return FULLMAG_FEM_ERR_INVALID;
    }
    *out_relax_type = -1;
#if FULLMAG_HAS_CUDA_RUNTIME
    if (fullmag::fem::gpu_mechanics_is_active(handle->context)) {
        std::string error;
        int32_t relax_type = 0;
        if (!fullmag::fem::query_gpu_mechanics_amg_coarse_relax_type(
                handle->context, relax_type, error)) {
            fullmag_fem_set_handle_error(handle, error);
            return FULLMAG_FEM_ERR_INTERNAL;
        }
        *out_relax_type = relax_type;
        handle->last_error.clear();
        return FULLMAG_FEM_OK;
    }
#endif
    fullmag_fem_set_handle_error(
        handle,
        "fullmag_fem_backend_get_gpu_mechanics_amg_coarse_relax_type_v1: native FEM GPU mechanics AMG solver is not yet attached");
    return FULLMAG_FEM_ERR_UNAVAILABLE;
}

int fullmag_fem_backend_get_mechanics_solver_stats_v1(
    fullmag_fem_backend *handle,
    uint32_t *out_max_pcg_iters,
    uint32_t *out_dt_refactor_count,
    double *out_max_rel_residual
) {
    if (handle == nullptr) {
        fullmag_fem_set_global_error(
            "fullmag_fem_backend_get_mechanics_solver_stats_v1 received null handle");
        return FULLMAG_FEM_ERR_INVALID;
    }
    if (out_max_pcg_iters == nullptr ||
        out_dt_refactor_count == nullptr ||
        out_max_rel_residual == nullptr) {
        fullmag_fem_set_handle_error(
            handle,
            "fullmag_fem_backend_get_mechanics_solver_stats_v1 received null output pointer");
        return FULLMAG_FEM_ERR_INVALID;
    }
    *out_max_pcg_iters = 0;
    *out_dt_refactor_count = 0;
    *out_max_rel_residual = 0.0;
#if FULLMAG_HAS_CUDA_RUNTIME
    if (fullmag::fem::gpu_mechanics_is_active(handle->context)) {
        std::string error;
        if (!fullmag::fem::query_gpu_mechanics_solver_stats(
                handle->context, *out_max_pcg_iters, *out_dt_refactor_count,
                *out_max_rel_residual, error)) {
            fullmag_fem_set_handle_error(handle, error);
            return FULLMAG_FEM_ERR_INTERNAL;
        }
        handle->last_error.clear();
        return FULLMAG_FEM_OK;
    }
#endif
    if (handle->context.cpu_mechanics != nullptr && handle->context.cpu_mechanics->active) {
        const auto &rt = *handle->context.cpu_mechanics;
        *out_max_pcg_iters = rt.max_pcg_iters;
        *out_dt_refactor_count = rt.dt_refactor_count;
        *out_max_rel_residual = rt.elastic_residual_norm;
        handle->last_error.clear();
        return FULLMAG_FEM_OK;
    }
    fullmag_fem_set_handle_error(
        handle,
        "fullmag_fem_backend_get_mechanics_solver_stats_v1: native FEM mechanics solver is not yet attached");
    return FULLMAG_FEM_ERR_UNAVAILABLE;
}

int fullmag_fem_solve_coupled_magnon_polaron_v1(
    const fullmag_fem_magnon_polaron_desc_v1 *desc,
    fullmag_fem_magnon_polaron_result_v1 *out
) {
    return fullmag_fem_solve_coupled_magnon_polaron_ext_v1(desc, nullptr, out);
}

int fullmag_fem_solve_coupled_magnon_polaron_ext_v1(
    const fullmag_fem_magnon_polaron_desc_v1 *desc,
    const fullmag_fem_magnon_polaron_ext_v1 *ext,
    fullmag_fem_magnon_polaron_result_v1 *out
) {
    return fullmag_fem_solve_coupled_magnon_polaron_diagnostics_v1(desc, ext, out, nullptr);
}

int fullmag_fem_solve_coupled_magnon_polaron_diagnostics_v1(
    const fullmag_fem_magnon_polaron_desc_v1 *desc,
    const fullmag_fem_magnon_polaron_ext_v1 *ext,
    fullmag_fem_magnon_polaron_result_v1 *out,
    int32_t *out_max_cudss_pivots
) {
    return fullmag_fem_solve_coupled_magnon_polaron_tracked_v1(desc, ext, out, out_max_cudss_pivots, nullptr, 0, nullptr);
}

int fullmag_fem_solve_coupled_magnon_polaron_tracked_v1(
    const fullmag_fem_magnon_polaron_desc_v1 *desc,
    const fullmag_fem_magnon_polaron_ext_v1 *ext,
    fullmag_fem_magnon_polaron_result_v1 *out,
    int32_t *out_max_cudss_pivots,
    uint32_t *out_branch_ids, uint64_t branch_id_capacity, double *out_tracking_omega_ref_rad_s
) {
    return fullmag_fem_solve_coupled_magnon_polaron_tensors_v1(desc, ext, out, out_max_cudss_pivots,
        out_branch_ids, branch_id_capacity, out_tracking_omega_ref_rad_s, nullptr, nullptr, 0);
}

int fullmag_fem_solve_coupled_magnon_polaron_tensors_v1(
    const fullmag_fem_magnon_polaron_desc_v1 *desc,
    const fullmag_fem_magnon_polaron_ext_v1 *ext,
    fullmag_fem_magnon_polaron_result_v1 *out,
    int32_t *out_max_cudss_pivots,
    uint32_t *out_branch_ids, uint64_t branch_id_capacity, double *out_tracking_omega_ref_rad_s,
    double *out_strain, double *out_stress, uint64_t tensor_capacity
) {
    return fullmag_fem_solve_coupled_magnon_polaron_v21_v1(
        desc, ext, nullptr, out, out_max_cudss_pivots,
        out_branch_ids, branch_id_capacity, out_tracking_omega_ref_rad_s,
        out_strain, out_stress, tensor_capacity);
}

int fullmag_fem_solve_coupled_magnon_polaron_v21_v1(
    const fullmag_fem_magnon_polaron_desc_v1 *desc,
    const fullmag_fem_magnon_polaron_ext_v1 *ext,
    const fullmag_fem_mechanics_v21_ext_v1 *v21,
    fullmag_fem_magnon_polaron_result_v1 *out,
    int32_t *out_max_cudss_pivots,
    uint32_t *out_branch_ids, uint64_t branch_id_capacity, double *out_tracking_omega_ref_rad_s,
    double *out_strain, double *out_stress, uint64_t tensor_capacity
) {
    return fullmag_fem_solve_coupled_magnon_polaron_v22_v1(
        desc, ext, v21, nullptr, out, out_max_cudss_pivots,
        out_branch_ids, branch_id_capacity, out_tracking_omega_ref_rad_s,
        out_strain, out_stress, tensor_capacity);
}

int fullmag_fem_backend_get_mechanics_energies_v1(
    fullmag_fem_backend *handle,
    fullmag_fem_mechanics_energies_v1 *out_energies
) {
    if (handle == nullptr || out_energies == nullptr) {
        fullmag_fem_set_global_error(
            "fullmag_fem_backend_get_mechanics_energies_v1 received null pointer");
        return FULLMAG_FEM_ERR_INVALID;
    }
    *out_energies = {};
    out_energies->abi_version = FULLMAG_FEM_MECHANICS_ENERGIES_V1_ABI_VERSION;
    out_energies->struct_size = static_cast<uint32_t>(sizeof(fullmag_fem_mechanics_energies_v1));
#if FULLMAG_HAS_CUDA_RUNTIME
    if (fullmag::fem::gpu_mechanics_is_active(handle->context)) {
        std::string error;
        if (!fullmag::fem::query_gpu_mechanics_energies(handle->context, *out_energies, error)) {
            fullmag_fem_set_handle_error(handle, error);
            return FULLMAG_FEM_ERR_INTERNAL;
        }
        return FULLMAG_FEM_OK;
    }
#endif
    if (handle->context.cpu_mechanics != nullptr && handle->context.cpu_mechanics->active) {
        const auto &rt = *handle->context.cpu_mechanics;
        out_energies->active = 1u;
        out_energies->mode = rt.mode;
#if FULLMAG_HAS_MFEM_STACK
        out_energies->mech_vertex_count = rt.mesh_space.n_mech_vertices;
#endif
        out_energies->e_el_j = rt.e_el_j;
        out_energies->e_kin_el_j = rt.e_kin_el_j;
        out_energies->e_mel_j = rt.e_mel_j;
        out_energies->elastic_residual_norm = rt.elastic_residual_norm;
    }
    return FULLMAG_FEM_OK;
}

int fullmag_fem_backend_copy_mechanics_field_f64_v1(
    fullmag_fem_backend *handle,
    uint32_t field_kind,
    double *out_buf,
    uint64_t out_len
) {
    if (handle == nullptr) {
        fullmag_fem_set_global_error(
            "fullmag_fem_backend_copy_mechanics_field_f64_v1 received null handle");
        return FULLMAG_FEM_ERR_INVALID;
    }
    std::string error;
#if FULLMAG_HAS_CUDA_RUNTIME
    if (fullmag::fem::gpu_mechanics_is_active(handle->context)) {
        if (!fullmag::fem::copy_gpu_mechanics_field_f64(
                handle->context, field_kind, out_buf, out_len, error)) {
            fullmag_fem_set_handle_error(handle, error);
            return FULLMAG_FEM_ERR_INVALID;
        }
        return FULLMAG_FEM_OK;
    }
#endif
    if (!fullmag::fem::copy_cpu_mechanics_field_f64(
            handle->context, field_kind, out_buf, out_len, error)) {
        fullmag_fem_set_handle_error(handle, error);
        return FULLMAG_FEM_ERR_INVALID;
    }
    return FULLMAG_FEM_OK;
}

int fullmag_fem_backend_copy_mech_vertex_to_parent_v1(
    fullmag_fem_backend *handle,
    uint32_t *out_indices,
    uint64_t out_len,
    uint64_t *out_count
) {
    if (handle == nullptr || out_count == nullptr) {
        fullmag_fem_set_global_error(
            "fullmag_fem_backend_copy_mech_vertex_to_parent_v1 received null pointer");
        return FULLMAG_FEM_ERR_INVALID;
    }
    uint64_t count = 0u;
    std::string error;
#if FULLMAG_HAS_CUDA_RUNTIME
    if (fullmag::fem::gpu_mechanics_is_active(handle->context)) {
        if (!fullmag::fem::copy_gpu_mechanics_vertex_to_parent(
                handle->context, out_indices, out_len, count, error)) {
            fullmag_fem_set_handle_error(handle, error);
            return FULLMAG_FEM_ERR_INVALID;
        }
        *out_count = count;
        return FULLMAG_FEM_OK;
    }
#endif
    if (!fullmag::fem::copy_cpu_mechanics_vertex_to_parent(
            handle->context, out_indices, out_len, count, error)) {
        fullmag_fem_set_handle_error(handle, error);
        return FULLMAG_FEM_ERR_INVALID;
    }
    *out_count = count;
    return FULLMAG_FEM_OK;
}

int fullmag_fem_cpu_mechanics_probe_v1(
    const char *case_name,
    char *out_json,
    uint64_t out_json_capacity
) {
    if (case_name == nullptr || out_json == nullptr || out_json_capacity == 0u) {
        fullmag_fem_set_global_error(
            "fullmag_fem_cpu_mechanics_probe_v1 received null or empty buffer");
        return FULLMAG_FEM_ERR_INVALID;
    }
    out_json[0] = '\0';
    std::string json;
    std::string error;
    if (!fullmag::fem::run_fem_cpu_mechanics_probe_json(case_name, json, error)) {
        const size_t copy_len = std::min<size_t>(
            error.size(), static_cast<size_t>(out_json_capacity - 1u));
        std::copy_n(error.data(), copy_len, out_json);
        out_json[copy_len] = '\0';
        fullmag_fem_set_global_error(error);
        return FULLMAG_FEM_ERR_INVALID;
    }
    if (json.size() + 1u > static_cast<size_t>(out_json_capacity)) {
        const std::string msg = "fullmag_fem_cpu_mechanics_probe_v1 output JSON exceeded buffer capacity";
        fullmag_fem_set_global_error(msg);
        return FULLMAG_FEM_ERR_INVALID;
    }
    std::copy(json.begin(), json.end(), out_json);
    out_json[json.size()] = '\0';
    return FULLMAG_FEM_OK;
}

int fullmag_fem_gpu_mechanics_probe_v1(
    const char *case_name,
    char *out_json,
    uint64_t out_json_capacity
) {
    if (case_name == nullptr || out_json == nullptr || out_json_capacity == 0u) {
        fullmag_fem_set_global_error(
            "fullmag_fem_gpu_mechanics_probe_v1 received null or empty buffer");
        return FULLMAG_FEM_ERR_INVALID;
    }
    out_json[0] = '\0';
#if FULLMAG_HAS_CUDA_RUNTIME
    std::string json;
    std::string error;
    if (!fullmag::fem::run_fem_gpu_mechanics_probe_json(case_name, json, error)) {
        const size_t copy_len = std::min<size_t>(
            error.size(), static_cast<size_t>(out_json_capacity - 1u));
        std::copy_n(error.data(), copy_len, out_json);
        out_json[copy_len] = '\0';
        fullmag_fem_set_global_error(error);
        return FULLMAG_FEM_ERR_INVALID;
    }
    if (json.size() + 1u > static_cast<size_t>(out_json_capacity)) {
        const std::string msg = "fullmag_fem_gpu_mechanics_probe_v1 output JSON exceeded buffer capacity";
        fullmag_fem_set_global_error(msg);
        return FULLMAG_FEM_ERR_INVALID;
    }
    std::copy(json.begin(), json.end(), out_json);
    out_json[json.size()] = '\0';
    return FULLMAG_FEM_OK;
#else
    fullmag_fem_set_global_error(
        "fullmag_fem_gpu_mechanics_probe_v1 requires CUDA FEM GPU build");
    return FULLMAG_FEM_ERR_UNAVAILABLE;
#endif
}

int fullmag_fem_backend_get_mechanics_resolved_solver_v1(
    fullmag_fem_backend *handle,
    char *out_buf,
    uint64_t out_capacity
) {
    if (handle == nullptr || out_buf == nullptr || out_capacity == 0u) {
        fullmag_fem_set_global_error(
            "fullmag_fem_backend_get_mechanics_resolved_solver_v1 received null or empty buffer");
        return FULLMAG_FEM_ERR_INVALID;
    }
    out_buf[0] = '\0';
    std::string solver;
    std::string error;
#if FULLMAG_HAS_CUDA_RUNTIME
    if (fullmag::fem::gpu_mechanics_is_active(handle->context)) {
        if (!fullmag::fem::query_gpu_mechanics_resolved_solver(
                handle->context, solver, error)) {
            fullmag_fem_set_handle_error(handle, error);
            return FULLMAG_FEM_ERR_INVALID;
        }
        const size_t copy_len = std::min<size_t>(
            solver.size(), static_cast<size_t>(out_capacity - 1u));
        std::copy_n(solver.data(), copy_len, out_buf);
        out_buf[copy_len] = '\0';
        return FULLMAG_FEM_OK;
    }
#endif
    if (!fullmag::fem::query_cpu_mechanics_resolved_solver(
            handle->context, solver, error)) {
        fullmag_fem_set_handle_error(handle, error);
        return FULLMAG_FEM_ERR_INVALID;
    }
    const size_t copy_len = std::min<size_t>(
        solver.size(), static_cast<size_t>(out_capacity - 1u));
    std::copy_n(solver.data(), copy_len, out_buf);
    out_buf[copy_len] = '\0';
    return FULLMAG_FEM_OK;
}

int fullmag_fem_cpu_hpc_probe_v1(
    const char *case_name,
    char *out_json,
    uint64_t out_json_capacity
) {
    if (case_name == nullptr || out_json == nullptr || out_json_capacity == 0u) {
        fullmag_fem_set_global_error(
            "fullmag_fem_cpu_hpc_probe_v1 received null or empty buffer");
        return FULLMAG_FEM_ERR_INVALID;
    }
    out_json[0] = '\0';
    std::string json;
    std::string error;
    if (!fullmag::fem::run_fem_cpu_hpc_probe_json(case_name, json, error)) {
        const size_t copy_len = std::min<size_t>(
            error.size(), static_cast<size_t>(out_json_capacity - 1u));
        std::copy_n(error.data(), copy_len, out_json);
        out_json[copy_len] = '\0';
        fullmag_fem_set_global_error(error);
        return FULLMAG_FEM_ERR_INVALID;
    }
    if (json.size() + 1u > static_cast<size_t>(out_json_capacity)) {
        const std::string msg = "fullmag_fem_cpu_hpc_probe_v1 output JSON exceeded buffer capacity";
        fullmag_fem_set_global_error(msg);
        return FULLMAG_FEM_ERR_INVALID;
    }
    std::copy(json.begin(), json.end(), out_json);
    out_json[json.size()] = '\0';
    return FULLMAG_FEM_OK;
}

int fullmag_fem_magnon_polaron_probe_v1(
    const char *case_name,
    char *out_json,
    uint64_t out_json_capacity
) {
    if (case_name == nullptr || out_json == nullptr || out_json_capacity == 0u) {
        fullmag_fem_set_global_error(
            "fullmag_fem_magnon_polaron_probe_v1 received null or empty buffer");
        return FULLMAG_FEM_ERR_INVALID;
    }
    out_json[0] = '\0';
#if FULLMAG_HAS_MFEM_STACK && defined(FULLMAG_FEM_WITH_SLEPC) && FULLMAG_FEM_WITH_SLEPC
    std::string json;
    std::string error;
    if (!fullmag::fem::magnon_polaron::run_fem_magnon_polaron_probe_json(case_name, json, error)) {
        const size_t copy_len = std::min<size_t>(
            error.size(), static_cast<size_t>(out_json_capacity - 1u));
        std::copy_n(error.data(), copy_len, out_json);
        out_json[copy_len] = '\0';
        fullmag_fem_set_global_error(error);
        return FULLMAG_FEM_ERR_INVALID;
    }
    if (json.size() + 1u > static_cast<size_t>(out_json_capacity)) {
        const std::string msg = "fullmag_fem_magnon_polaron_probe_v1 output JSON exceeded buffer capacity";
        fullmag_fem_set_global_error(msg);
        return FULLMAG_FEM_ERR_INVALID;
    }
    std::copy(json.begin(), json.end(), out_json);
    out_json[json.size()] = '\0';
    return FULLMAG_FEM_OK;
#else
    fullmag_fem_set_global_error(
        "fullmag_fem_magnon_polaron_probe_v1 requires MFEM + SLEPc build");
    return FULLMAG_FEM_ERR_UNAVAILABLE;
#endif
}

int fullmag_fem_backend_solve_mech_quasistatic_v1(
    fullmag_fem_backend *handle,
    double time_s
) {
    if (handle == nullptr || !std::isfinite(time_s)) {
        fullmag_fem_set_global_error(
            "fullmag_fem_backend_solve_mech_quasistatic_v1 received invalid arguments");
        return FULLMAG_FEM_ERR_INVALID;
    }
    std::string error;
#if FULLMAG_HAS_CUDA_RUNTIME
    if (fullmag::fem::gpu_mechanics_is_active(handle->context)) {
        if (!run_pure_gpu_mechanics_attempt(handle->context, [&]() {
                return fullmag::fem::evaluate_gpu_mechanics_h_mel(
                    handle->context,
                    handle->context.gpu_state.device.magnetization.m,
                    time_s,
                    nullptr,
                    false,
                    false,
                    error);
            }, error)) {
            fullmag_fem_set_handle_error(handle, error);
            return FULLMAG_FEM_ERR_INTERNAL;
        }
        handle->context.state.current_time = time_s;
        handle->last_error.clear();
        return FULLMAG_FEM_OK;
    }
#endif
    if (handle->context.cpu_mechanics != nullptr && handle->context.cpu_mechanics->active) {
        std::vector<double> dummy_h_eff(handle->context.state.m_xyz.size(), 0.0);
        if (!fullmag::fem::evaluate_cpu_mechanics_h_mel(
                handle->context,
                handle->context.state.m_xyz,
                time_s,
                dummy_h_eff,
                error)) {
            fullmag_fem_set_handle_error(handle, error);
            return FULLMAG_FEM_ERR_INTERNAL;
        }
        handle->context.state.current_time = time_s;
        handle->last_error.clear();
        return FULLMAG_FEM_OK;
    }
    fullmag_fem_set_handle_error(
        handle,
        "fullmag_fem_backend_solve_mech_quasistatic_v1 requires active FEM mechanics runtime");
    return FULLMAG_FEM_ERR_INVALID;
}

int fullmag_fem_backend_step_mech_only_v1(
    fullmag_fem_backend *handle,
    double start_time_s,
    double dt_s
) {
    if (handle == nullptr || !std::isfinite(start_time_s) || !std::isfinite(dt_s) || !(dt_s > 0.0)) {
        fullmag_fem_set_global_error(
            "fullmag_fem_backend_step_mech_only_v1 received invalid arguments");
        return FULLMAG_FEM_ERR_INVALID;
    }
    std::string error;
#if FULLMAG_HAS_CUDA_RUNTIME
    if (fullmag::fem::gpu_mechanics_is_active(handle->context)) {
        bool used_fpcg = false;
        handle->context.state.current_time = start_time_s;
        if (!run_pure_gpu_mechanics_attempt(handle->context, [&]() {
                return fullmag::fem::advance_gpu_mechanics_elastodynamics(
                    handle->context,
                    handle->context.gpu_state.device.magnetization.m,
                    start_time_s,
                    dt_s,
                    used_fpcg,
                    error);
            }, error)) {
            fullmag_fem_set_handle_error(handle, error);
            return FULLMAG_FEM_ERR_INTERNAL;
        }
        handle->context.state.current_time = start_time_s + dt_s;
        handle->last_error.clear();
        return FULLMAG_FEM_OK;
    }
#endif
    if (handle->context.cpu_mechanics != nullptr && handle->context.cpu_mechanics->active) {
        if (!fullmag::fem::step_cpu_mechanics_elastodynamics_only(
                handle->context, start_time_s, dt_s, error)) {
            fullmag_fem_set_handle_error(handle, error);
            return FULLMAG_FEM_ERR_INTERNAL;
        }
        handle->last_error.clear();
        return FULLMAG_FEM_OK;
    }
    fullmag_fem_set_handle_error(
        handle,
        "fullmag_fem_backend_step_mech_only_v1 requires active FEM mechanics runtime");
    return FULLMAG_FEM_ERR_INVALID;
}

/* ── Track B2 (v2.2) Append-Only FEM Mechanics C ABI Entrypoints
 *    (Taylor-Hood P2/P1 spectral, Schoenberg linear-slip interfaces,
 *     Green-Lagrange finite-strain nonlinear elasticity — CPU & GPU) ── */

static bool validate_fem_mechanics_v22_ext_v1(
    const fullmag_fem_mechanics_v22_ext_v1 *v22,
    bool is_spectral,
    std::string &error)
{
    if (v22 == nullptr) {
        return true;
    }
    if (v22->abi_version != FULLMAG_FEM_MECHANICS_V22_EXT_ABI_VERSION ||
        v22->struct_size != sizeof(fullmag_fem_mechanics_v22_ext_v1)) {
        error = "unsupported fullmag_fem_mechanics_v22_ext_v1 abi_version or struct_size";
        return false;
    }
    if (v22->kinematics > FULLMAG_FEM_KINEMATICS_GREEN_LAGRANGE ||
        v22->enable_taylor_hood_spectral > 1u) {
        error = "invalid fullmag_fem_mechanics_v22_ext_v1 kinematics or enable_taylor_hood_spectral";
        return false;
    }
    if (v22->region_kinematics_count > 0u && v22->region_kinematics == nullptr) {
        error = "fullmag_fem_mechanics_v22_ext_v1 received null region_kinematics with non-zero count";
        return false;
    }
    bool any_gl = (v22->kinematics == FULLMAG_FEM_KINEMATICS_GREEN_LAGRANGE);
    for (uint64_t i = 0; i < v22->region_kinematics_count; ++i) {
        const auto &rk = v22->region_kinematics[i];
        if (rk.kinematics > FULLMAG_FEM_KINEMATICS_GREEN_LAGRANGE ||
            rk.constitutive_model > FULLMAG_FEM_CONSTITUTIVE_NEO_HOOKEAN) {
            error = "invalid fullmag_fem_region_v22_kinematics_v1 entry";
            return false;
        }
        if (rk.kinematics == FULLMAG_FEM_KINEMATICS_GREEN_LAGRANGE) {
            any_gl = true;
        }
    }
    if (any_gl) {
        if (is_spectral) {
            error = "green_lagrange_spectral_unsupported_without_equilibrium_tangent: "
                    "coupled FEM frequency-domain spectral solver does not support Green-Lagrange finite-strain kinematics";
            return false;
        }
        if (v22->newton_max_iterations == 0u || v22->load_steps == 0u ||
            !std::isfinite(v22->newton_rtol) || !(v22->newton_rtol > 0.0) ||
            !std::isfinite(v22->newton_atol) || v22->newton_atol < 0.0) {
            error = "invalid fullmag_fem_mechanics_v22_ext_v1 Newton-Raphson parameters";
            return false;
        }
    }
    if (v22->interface_count > 0u && v22->interfaces == nullptr) {
        error = "fullmag_fem_mechanics_v22_ext_v1 received null interfaces with non-zero count";
        return false;
    }
    for (uint64_t i = 0; i < v22->interface_count; ++i) {
        const auto &iface = v22->interfaces[i];
        if (iface.cell_marker_a == 0u || iface.cell_marker_b == 0u ||
            iface.cell_marker_a == iface.cell_marker_b) {
            error = "invalid fullmag_fem_schoenberg_interface_v1 region markers";
            return false;
        }
        double max_k_upper6 = 0.0;
        for (int c = 0; c < 6; ++c) {
            if (!std::isfinite(iface.k_lab_upper6_pa_per_m[c]) ||
                !std::isfinite(iface.d_lab_upper6_pa_s_per_m[c])) {
                error = "invalid fullmag_fem_schoenberg_interface_v1 lab upper6 tensor";
                return false;
            }
            max_k_upper6 = std::max(max_k_upper6, std::abs(iface.k_lab_upper6_pa_per_m[c]));
        }
        for (int c = 0; c < 3; ++c) {
            if (!std::isfinite(iface.k_principal_pa_per_m[c]) ||
                iface.k_principal_pa_per_m[c] < 0.0 ||
                (max_k_upper6 == 0.0 && !(iface.k_principal_pa_per_m[c] > 0.0)) ||
                !std::isfinite(iface.d_principal_pa_s_per_m[c]) ||
                iface.d_principal_pa_s_per_m[c] < 0.0) {
                error = "invalid fullmag_fem_schoenberg_interface_v1 stiffness/damping";
                return false;
            }
        }
    }
    return true;
}

int fullmag_fem_backend_configure_mechanics_v22_v1(
    fullmag_fem_backend *handle,
    const fullmag_fem_mechanics_desc_v1 *desc,
    const fullmag_fem_mechanics_ext_v1 *ext,
    const fullmag_fem_mechanics_v21_ext_v1 *v21,
    const fullmag_fem_mechanics_v22_ext_v1 *v22
) {
    if (fullmag::fem::reject_unqualified_mapped_operation(handle, __func__)) {
        return FULLMAG_FEM_ERR_UNAVAILABLE;
    }
    if (handle == nullptr) {
        fullmag_fem_set_global_error(
            "fullmag_fem_backend_configure_mechanics_v22_v1 received null handle");
        return FULLMAG_FEM_ERR_INVALID;
    }
    if (handle->context.base_plan.fe_order == 2u) {
        fullmag_fem_set_handle_error(handle, "P2 magnetization does not support mechanical coupling");
        return FULLMAG_FEM_ERR_UNAVAILABLE;
    }
    if (!validate_fem_mechanics_desc_v1(
            handle, desc, "fullmag_fem_backend_configure_mechanics_v22_v1")) {
        return FULLMAG_FEM_ERR_INVALID;
    }
    if (ext != nullptr) {
        const size_t min_ext_size =
            offsetof(fullmag_fem_mechanics_ext_v1, load_count) + sizeof(uint64_t);
        const size_t legacy_ext_size =
            offsetof(fullmag_fem_mechanics_ext_v1, mech_abs_tol) + sizeof(double);
        const size_t full_ext_size = sizeof(fullmag_fem_mechanics_ext_v1);
        if (ext->abi_version != FULLMAG_FEM_MECHANICS_EXT_V1_ABI_VERSION ||
            ext->struct_size < min_ext_size || ext->struct_size > full_ext_size ||
            (ext->struct_size > legacy_ext_size && ext->struct_size < full_ext_size)) {
            fullmag_fem_set_handle_error(
                handle,
                "fullmag_fem_backend_configure_mechanics_v22_v1 received unsupported ext abi_version or struct_size");
            return FULLMAG_FEM_ERR_INVALID;
        }
        if ((ext->sponge_abl_count > 0 && ext->sponge_abls == nullptr) ||
            (ext->drive_envelope_count > 0 && ext->drive_envelopes == nullptr) ||
            (ext->load_count > 0 && ext->loads == nullptr)) {
            fullmag_fem_set_handle_error(
                handle,
                "fullmag_fem_backend_configure_mechanics_v22_v1 received null ext array pointer with non-zero count");
            return FULLMAG_FEM_ERR_INVALID;
        }
        if (ext->struct_size >= full_ext_size && ext->sponge_abl_count > 0 &&
            (ext->sponge_abl_ramp_widths_m == nullptr ||
             ext->sponge_abl_profile_kinds == nullptr ||
             ext->sponge_abl_use_global_bbox == nullptr)) {
            fullmag_fem_set_handle_error(
                handle,
                "fullmag_fem_backend_configure_mechanics_v22_v1 received null ABL metadata array with non-zero count");
            return FULLMAG_FEM_ERR_INVALID;
        }
    }
    if (v21 != nullptr) {
        if (v21->abi_version != FULLMAG_FEM_MECHANICS_V21_EXT_ABI_VERSION ||
            v21->struct_size != sizeof(fullmag_fem_mechanics_v21_ext_v1)) {
            fullmag_fem_set_handle_error(
                handle,
                "fullmag_fem_backend_configure_mechanics_v22_v1 received unsupported v21 abi_version or struct_size");
            return FULLMAG_FEM_ERR_INVALID;
        }
        if (v21->region_physics_count > 0u && v21->region_physics == nullptr) {
            fullmag_fem_set_handle_error(
                handle,
                "fullmag_fem_backend_configure_mechanics_v22_v1 received null region_physics with non-zero count");
            return FULLMAG_FEM_ERR_INVALID;
        }
    }
    std::string error;
    if (!validate_fem_mechanics_v22_ext_v1(v22, /*is_spectral=*/false, error)) {
        fullmag_fem_set_handle_error(handle, error);
        return FULLMAG_FEM_ERR_INVALID;
    }
    bool ok = false;
#if FULLMAG_HAS_CUDA_RUNTIME
    if (handle->context.gpu_state.device.lifecycle.allocated) {
        ok = fullmag::fem::configure_gpu_mechanics_from_abi(
            handle->context, *desc, ext, error, v21, v22, nullptr);
    } else
#endif
    {
        ok = fullmag::fem::configure_cpu_mechanics_from_abi(
            handle->context, *desc, ext, error, v21, v22, nullptr);
    }
    if (!ok) {
        fullmag_fem_set_handle_error(handle, error);
        if (error.find("pending_task11") != std::string::npos ||
            error.find("pending_task12") != std::string::npos ||
            error.find("MFEM stack") != std::string::npos) {
            return FULLMAG_FEM_ERR_UNAVAILABLE;
        }
        return FULLMAG_FEM_ERR_INVALID;
    }
    handle->last_error.clear();
    return FULLMAG_FEM_OK;
}

int fullmag_fem_backend_get_mechanics_v22_telemetry_v1(
    fullmag_fem_backend *handle,
    fullmag_fem_mechanics_v22_telemetry_v1 *out_telemetry
) {
    if (handle == nullptr || out_telemetry == nullptr) {
        fullmag_fem_set_global_error(
            "fullmag_fem_backend_get_mechanics_v22_telemetry_v1 received null pointer");
        return FULLMAG_FEM_ERR_INVALID;
    }
    if ((out_telemetry->abi_version != 0u &&
         out_telemetry->abi_version != FULLMAG_FEM_MECHANICS_V22_TELEMETRY_ABI_VERSION) ||
        (out_telemetry->struct_size != 0u &&
         out_telemetry->struct_size != sizeof(fullmag_fem_mechanics_v22_telemetry_v1))) {
        fullmag_fem_set_handle_error(
            handle,
            "fullmag_fem_backend_get_mechanics_v22_telemetry_v1 received unsupported abi_version or struct_size");
        return FULLMAG_FEM_ERR_INVALID;
    }
    *out_telemetry = {};
    out_telemetry->abi_version = FULLMAG_FEM_MECHANICS_V22_TELEMETRY_ABI_VERSION;
    out_telemetry->struct_size =
        static_cast<uint32_t>(sizeof(fullmag_fem_mechanics_v22_telemetry_v1));
    out_telemetry->min_deformation_jacobian = 1.0;
    std::string error;
#if FULLMAG_HAS_CUDA_RUNTIME
    if (fullmag::fem::gpu_mechanics_is_active(handle->context)) {
        if (!fullmag::fem::query_gpu_mechanics_v22_telemetry(
                handle->context, *out_telemetry, error)) {
            fullmag_fem_set_handle_error(handle, error);
            return FULLMAG_FEM_ERR_INTERNAL;
        }
        handle->last_error.clear();
        return FULLMAG_FEM_OK;
    }
#endif
    if (!fullmag::fem::query_cpu_mechanics_v22_telemetry(
            handle->context, *out_telemetry, error)) {
        fullmag_fem_set_handle_error(handle, error);
        return FULLMAG_FEM_ERR_INTERNAL;
    }
    handle->last_error.clear();
    return FULLMAG_FEM_OK;
}

int fullmag_fem_solve_coupled_magnon_polaron_v22_v1(
    const fullmag_fem_magnon_polaron_desc_v1 *desc,
    const fullmag_fem_magnon_polaron_ext_v1 *ext,
    const fullmag_fem_mechanics_v21_ext_v1 *v21,
    const fullmag_fem_mechanics_v22_ext_v1 *v22,
    fullmag_fem_magnon_polaron_result_v1 *out,
    int32_t *out_max_cudss_pivots,
    uint32_t *out_branch_ids, uint64_t branch_id_capacity,
    double *out_tracking_omega_ref_rad_s,
    double *out_strain, double *out_stress, uint64_t tensor_capacity
) {
    if (desc == nullptr || out == nullptr) {
        fullmag_fem_set_global_error(
            "fullmag_fem_solve_coupled_magnon_polaron_v22_v1 received null desc or out");
        return FULLMAG_FEM_ERR_INVALID;
    }
    if (desc->abi_version != FULLMAG_FEM_MECHANICS_DESC_V1_ABI_VERSION ||
        desc->struct_size != sizeof(fullmag_fem_magnon_polaron_desc_v1)) {
        fullmag_fem_set_global_error(
            "fullmag_fem_solve_coupled_magnon_polaron_v22_v1 received unsupported abi_version or struct_size");
        return FULLMAG_FEM_ERR_INVALID;
    }
    if (desc->backend_handle == nullptr) {
        fullmag_fem_set_global_error(
            "fullmag_fem_solve_coupled_magnon_polaron_v22_v1 received null backend_handle");
        return FULLMAG_FEM_ERR_INVALID;
    }
    if (!validate_fem_mechanics_desc_v1(
            desc->backend_handle,
            desc->mechanics,
            "fullmag_fem_solve_coupled_magnon_polaron_v22_v1")) {
        return FULLMAG_FEM_ERR_INVALID;
    }
    if ((desc->k_point_count > 0 && desc->k_vectors_rad_per_m == nullptr) ||
        (desc->freq_count > 0 && desc->frequencies_hz == nullptr)) {
        fullmag_fem_set_handle_error(
            desc->backend_handle,
            "fullmag_fem_solve_coupled_magnon_polaron_v22_v1 received null spectral array pointer with non-zero count");
        return FULLMAG_FEM_ERR_INVALID;
    }
    if (out->out_omega_re_rad_s == nullptr ||
        out->out_omega_im_rad_s == nullptr ||
        out->out_hybridization_chi_ph == nullptr ||
        out->out_max_block_residual == nullptr) {
        fullmag_fem_set_handle_error(
            desc->backend_handle,
            "fullmag_fem_solve_coupled_magnon_polaron_v22_v1 received null required output buffer");
        return FULLMAG_FEM_ERR_INVALID;
    }
    const uint64_t branch_slots =
        uint64_t{std::max(1u, desc->k_point_count)} * std::max(1u, desc->requested_mode_count);
    if ((out_branch_ids && (desc->freq_count || branch_id_capacity < branch_slots ||
            branch_slots > std::numeric_limits<size_t>::max() / sizeof(uint32_t))) ||
        (!out_branch_ids && (branch_id_capacity || out_tracking_omega_ref_rad_s))) {
        fullmag_fem_set_handle_error(
            desc->backend_handle, "invalid coupled magnon-polaron branch output buffer");
        return FULLMAG_FEM_ERR_INVALID;
    }
    double *susceptibility = nullptr;
    if (ext != nullptr) {
        if (ext->abi_version != FULLMAG_FEM_MAGNON_POLARON_EXT_V1_ABI_VERSION ||
            (ext->struct_size != sizeof(fullmag_fem_magnon_polaron_ext_v1) &&
             ext->struct_size != sizeof(fullmag_fem_magnon_polaron_ext_susceptibility_v1))) {
            fullmag_fem_set_handle_error(
                desc->backend_handle,
                "fullmag_fem_solve_coupled_magnon_polaron_v22_v1 received unsupported ext abi_version or struct_size");
            return FULLMAG_FEM_ERR_INVALID;
        }
        if (ext->struct_size == sizeof(fullmag_fem_magnon_polaron_ext_susceptibility_v1)) {
            const auto *fields =
                reinterpret_cast<const fullmag_fem_magnon_polaron_ext_susceptibility_v1 *>(ext);
            susceptibility = fields->out_susceptibility;
            if ((!susceptibility && fields->susceptibility_double_count != 0u) ||
                (susceptibility && (!desc->freq_count ||
                                    fields->susceptibility_double_count < 22ull * desc->freq_count))) {
                fullmag_fem_set_handle_error(
                    desc->backend_handle, "invalid coupled susceptibility output buffer");
                return FULLMAG_FEM_ERR_INVALID;
            }
        }
    }
    if (v21 != nullptr) {
        if (v21->abi_version != FULLMAG_FEM_MECHANICS_V21_EXT_ABI_VERSION ||
            v21->struct_size != sizeof(fullmag_fem_mechanics_v21_ext_v1)) {
            fullmag_fem_set_handle_error(
                desc->backend_handle,
                "fullmag_fem_solve_coupled_magnon_polaron_v22_v1 received unsupported v21 abi_version or struct_size");
            return FULLMAG_FEM_ERR_INVALID;
        }
        if (v21->region_physics_count > 0u && v21->region_physics == nullptr) {
            fullmag_fem_set_handle_error(
                desc->backend_handle,
                "fullmag_fem_solve_coupled_magnon_polaron_v22_v1 received null region_physics with non-zero count");
            return FULLMAG_FEM_ERR_INVALID;
        }
    }
    std::string error;
    if (!validate_fem_mechanics_v22_ext_v1(v22, /*is_spectral=*/true, error)) {
        fullmag_fem_set_handle_error(desc->backend_handle, error);
        return FULLMAG_FEM_ERR_INVALID;
    }
    if (v21 != nullptr && v21->use_taylor_hood_p2_p1 != 0u &&
        (v22 == nullptr || v22->enable_taylor_hood_spectral == 0u)) {
        fullmag_fem_set_handle_error(
            desc->backend_handle,
            "fem_coupled_spectral_taylor_hood_unsupported: mixed Taylor-Hood P2/P1 requires v22 spectral entrypoint with enable_taylor_hood_spectral=1");
        return FULLMAG_FEM_ERR_INVALID;
    }
#if FULLMAG_HAS_MFEM_STACK && defined(FULLMAG_FEM_WITH_SLEPC) && FULLMAG_FEM_WITH_SLEPC
    const bool use_gpu = (ext != nullptr)
        ? (ext->use_gpu != 0u)
        : fullmag::fem::mfem_device_requests_gpu(desc->backend_handle->context);
    const bool include_damping = (ext != nullptr)
        ? (ext->include_damping != 0u)
        : (desc->freq_count > 0u);
    const bool use_sylvester = (ext != nullptr) ? (ext->use_sylvester_inertia != 0u) : false;
    const uint32_t periodic_mask = (ext != nullptr) ? ext->periodic_axis_mask : 0u;
    const uint64_t u0_count = (ext != nullptr) ? ext->u0_value_count : 0u;
    const double omega_min = (ext != nullptr) ? ext->omega_min_rad_s : 0.0;
    const double omega_max = (ext != nullptr) ? ext->omega_max_rad_s : 0.0;
    std::array<fullmag::fem::magnon_polaron::Complex, 3> h_rf{{
        {ext != nullptr ? ext->h_rf_re_a_m[0] : 0.0, ext != nullptr ? ext->h_rf_im_a_m[0] : 0.0},
        {ext != nullptr ? ext->h_rf_re_a_m[1] : 0.0, ext != nullptr ? ext->h_rf_im_a_m[1] : 0.0},
        {ext != nullptr ? ext->h_rf_re_a_m[2] : 0.0, ext != nullptr ? ext->h_rf_im_a_m[2] : 0.0},
    }};
    if (!fullmag::fem::magnon_polaron::execute_coupled_magnon_polaron_api(
            desc->backend_handle->context,
            *desc,
            u0_count,
            h_rf,
            omega_min,
            omega_max,
            include_damping,
            use_gpu,
            use_sylvester,
            periodic_mask,
            *out,
            ext != nullptr ? ext->out_absorbed_power_w : nullptr,
            ext != nullptr ? ext->out_mean_delta_u_re_im : nullptr,
            ext != nullptr ? ext->out_disp_amplitude_m : nullptr,
            ext != nullptr ? ext->out_mode_count_found : nullptr,
            out_strain, out_stress, tensor_capacity,
            error, out_max_cudss_pivots, out_branch_ids, out_tracking_omega_ref_rad_s,
            susceptibility, v21, v22, nullptr, nullptr, 0u)) {
        fullmag_fem_set_handle_error(desc->backend_handle, error);
        return FULLMAG_FEM_ERR_INVALID;
    }
    desc->backend_handle->last_error.clear();
    return FULLMAG_FEM_OK;
#else
    (void)out_max_cudss_pivots;
    (void)out_branch_ids;
    (void)branch_id_capacity;
    (void)out_tracking_omega_ref_rad_s;
    (void)out_strain;
    (void)out_stress;
    (void)tensor_capacity;
    fullmag_fem_set_handle_error(
        desc->backend_handle,
        "fullmag_fem_solve_coupled_magnon_polaron_v22_v1 requires MFEM + SLEPc build");
    return FULLMAG_FEM_ERR_UNAVAILABLE;
#endif
}

/* ── Tier 4 FEM CPU dispersive nonlinear eigenproblem ABI ── */
int fullmag_fem_solve_dispersive_nep_v1(
    const fullmag_fem_magnon_polaron_desc_v1 *desc,
    const fullmag_fem_magnon_polaron_ext_v1 *ext,
    const fullmag_fem_mechanics_v21_ext_v1 *v21,
    const fullmag_fem_mechanics_v22_ext_v1 *v22,
    const fullmag_fem_dispersive_nep_options_v1 *options,
    fullmag_fem_magnon_polaron_result_v1 *modes,
    fullmag_fem_dispersive_nep_certificate_v1 *certificate)
{
    const char *entrypoint = "fullmag_fem_solve_dispersive_nep_v1";
    if (desc == nullptr || ext == nullptr || options == nullptr || modes == nullptr || certificate == nullptr) {
        fullmag_fem_set_global_error(std::string(entrypoint) + " requires non-null descriptor, extension, options, modes, and certificate");
        return FULLMAG_FEM_ERR_INVALID;
    }
    if (desc->abi_version != FULLMAG_FEM_MECHANICS_DESC_V1_ABI_VERSION ||
        desc->struct_size != sizeof(fullmag_fem_magnon_polaron_desc_v1) ||
        desc->backend_handle == nullptr) {
        fullmag_fem_set_global_error(std::string(entrypoint) + " received invalid descriptor ABI or backend handle");
        return FULLMAG_FEM_ERR_INVALID;
    }
    if (!validate_fem_mechanics_desc_v1(desc->backend_handle, desc->mechanics, entrypoint)) {
        return FULLMAG_FEM_ERR_INVALID;
    }
    if (options->abi_version != FULLMAG_FEM_DISPERSIVE_NEP_V1_ABI_VERSION ||
        options->struct_size != sizeof(fullmag_fem_dispersive_nep_options_v1) || options->reserved != 0u) {
        fullmag_fem_set_handle_error(desc->backend_handle, std::string(entrypoint) + " received invalid options ABI or reserved field");
        return FULLMAG_FEM_ERR_INVALID;
    }
    const auto window = fullmag::fem::magnon_polaron::dispersive_nep::AngularFrequencyWindow::from_hz(
        options->frequency_min_hz, options->frequency_max_hz);
    if (!window.valid() ||
        !std::isfinite(options->backward_error_tol) || !(options->backward_error_tol > 0.0) ||
        options->backward_error_tol > 1.0e-3 ||
        !std::isfinite(options->min_magnetic_participation) ||
        !(options->min_magnetic_participation > 0.0 && options->min_magnetic_participation <= 1.0) ||
        options->max_candidates == 0u || options->max_candidates > 256u) {
        fullmag_fem_set_handle_error(desc->backend_handle, std::string(entrypoint) + " received invalid options ABI, bounds, or reserved field");
        return FULLMAG_FEM_ERR_INVALID;
    }
    if (certificate->abi_version != FULLMAG_FEM_DISPERSIVE_NEP_V1_ABI_VERSION ||
        certificate->struct_size != sizeof(fullmag_fem_dispersive_nep_certificate_v1) ||
        certificate->modes == nullptr || certificate->mode_capacity < options->max_candidates ||
        certificate->mode_capacity > 256u ||
        certificate->mode_capacity > std::numeric_limits<size_t>::max() /
            sizeof(fullmag_fem_dispersive_nep_mode_certificate_v1)) {
        fullmag_fem_set_handle_error(desc->backend_handle, std::string(entrypoint) + " received invalid certificate ABI or insufficient mode capacity");
        return FULLMAG_FEM_ERR_INVALID;
    }
    if (ext->abi_version != FULLMAG_FEM_MAGNON_POLARON_EXT_V1_ABI_VERSION ||
        ext->struct_size != sizeof(fullmag_fem_magnon_polaron_ext_v1) ||
        ext->include_damping > 1u || ext->use_gpu != 0u || ext->use_sylvester_inertia != 0u ||
        (ext->periodic_axis_mask & ~0x7u) != 0u) {
        fullmag_fem_set_handle_error(desc->backend_handle, std::string(entrypoint) + " requires a CPU extension with a valid three-axis periodic mask and no Sylvester inertia");
        return FULLMAG_FEM_ERR_INVALID;
    }
    if (desc->freq_count != 0u || desc->waveguide_2p5d_axis_z != 0u ||
        desc->requested_mode_count != options->max_candidates || desc->k_point_count > 1u ||
        (desc->k_point_count == 1u && desc->k_vectors_rad_per_m == nullptr) ||
        desc->mechanics->mode != 3u || desc->mechanics->displacement_order != 1u ||
        desc->mechanics->acoustic_drive_count != 0u ||
        desc->m0_nodal_soa == nullptr || desc->u0_mech_nodal == nullptr ||
        modes->out_omega_re_rad_s == nullptr || modes->out_omega_im_rad_s == nullptr ||
        modes->out_hybridization_chi_ph == nullptr || modes->out_max_block_residual == nullptr ||
        modes->out_modes_q_u_re_im == nullptr) {
        fullmag_fem_set_handle_error(desc->backend_handle, std::string(entrypoint) + " requires an undriven elastodynamic modal descriptor, certified m0/u0, at most one Bloch k point, and complete mode outputs");
        return FULLMAG_FEM_ERR_INVALID;
    }

    std::array<double, 3> k_rad_per_m{{0.0, 0.0, 0.0}};
    if (desc->k_point_count == 1u) {
        for (size_t axis = 0; axis < k_rad_per_m.size(); ++axis) {
            const double component = desc->k_vectors_rad_per_m[axis];
            if (!std::isfinite(component)) {
                fullmag_fem_set_handle_error(desc->backend_handle, std::string(entrypoint) + " requires a finite real Bloch wave vector");
                return FULLMAG_FEM_ERR_INVALID;
            }
            k_rad_per_m[axis] = component;
        }
    }
    const bool nonzero_k = k_rad_per_m != std::array<double, 3>{{0.0, 0.0, 0.0}};
    const uint32_t periodic_axis_mask = ext->periodic_axis_mask;
    const auto &context = desc->backend_handle->context;
    if (nonzero_k && context.demag.enabled && periodic_axis_mask == 0u) {
        fullmag_fem_set_handle_error(
            desc->backend_handle,
            std::string(entrypoint) + " requires an explicit periodic quotient for dynamic demagnetization at nonzero Bloch k");
        return FULLMAG_FEM_ERR_INVALID;
    }
    if (context.demag.enabled && periodic_axis_mask != 0u) {
        if (periodic_axis_mask == 0x7u) {
            fullmag_fem_set_handle_error(
                desc->backend_handle,
                std::string(entrypoint) + " periodic airbox demagnetization requires at least one open, nonperiodic axis");
            return FULLMAG_FEM_ERR_INVALID;
        }
        if (context.demag.realization != FULLMAG_FEM_DEMAG_AIRBOX_DIRICHLET) {
            fullmag_fem_set_handle_error(
                desc->backend_handle,
                std::string(entrypoint) + " periodic airbox demagnetization requires explicit Dirichlet on Gamma_out; Robin is not supported by this NEP realization");
            return FULLMAG_FEM_ERR_INVALID;
        }
#if FULLMAG_HAS_MFEM_STACK
        const int64_t selector = context.poisson_demag.boundary_marker;
        const auto &mesh = context.mesh;
        if (selector <= 0 || selector > static_cast<int64_t>(std::numeric_limits<uint32_t>::max()) ||
            mesh.facet_types.empty() || mesh.facet_markers.size() != mesh.facet_types.size() ||
            std::find(mesh.facet_markers.begin(), mesh.facet_markers.end(),
                      static_cast<uint32_t>(selector)) == mesh.facet_markers.end() ||
            mesh.periodic_boundary_marker_set.count(static_cast<uint32_t>(selector)) != 0u) {
            fullmag_fem_set_handle_error(
                desc->backend_handle,
                std::string(entrypoint) + " periodic airbox Dirichlet requires an explicit marked Gamma_out disjoint from periodic seam markers");
            return FULLMAG_FEM_ERR_INVALID;
        }
#endif
        for (size_t axis = 0; axis < k_rad_per_m.size(); ++axis) {
            if (k_rad_per_m[axis] != 0.0 &&
                (periodic_axis_mask & (1u << static_cast<uint32_t>(axis))) == 0u) {
                fullmag_fem_set_handle_error(
                    desc->backend_handle,
                    std::string(entrypoint) + " requires every nonzero Bloch component to lie on a periodic axis");
                return FULLMAG_FEM_ERR_INVALID;
            }
        }
    }

    const auto &mesh = desc->backend_handle->context.mesh;
    uint32_t mesh_periodic_axis_mask = 0u;
    if ((mesh.periodic_node_pairs.size() % 2u) != 0u ||
        mesh.nodes_xyz.size() != 3u * static_cast<size_t>(mesh.n_nodes)) {
        fullmag_fem_set_handle_error(desc->backend_handle, std::string(entrypoint) + " requires well-formed explicit periodic node pairs and mesh coordinates");
        return FULLMAG_FEM_ERR_INVALID;
    }
    for (size_t pair = 0; pair + 1u < mesh.periodic_node_pairs.size(); pair += 2u) {
        const uint32_t node_a = mesh.periodic_node_pairs[pair];
        const uint32_t node_b = mesh.periodic_node_pairs[pair + 1u];
        if (node_a >= mesh.n_nodes || node_b >= mesh.n_nodes) {
            fullmag_fem_set_handle_error(desc->backend_handle, std::string(entrypoint) + " found an out-of-range explicit periodic node pair");
            return FULLMAG_FEM_ERR_INVALID;
        }
        std::array<double, 3> translation{};
        double largest_component = 0.0;
        for (size_t axis = 0; axis < translation.size(); ++axis) {
            translation[axis] = mesh.nodes_xyz[3u * static_cast<size_t>(node_b) + axis] -
                                mesh.nodes_xyz[3u * static_cast<size_t>(node_a) + axis];
            if (!std::isfinite(translation[axis])) {
                fullmag_fem_set_handle_error(desc->backend_handle, std::string(entrypoint) + " found a non-finite periodic node-pair translation");
                return FULLMAG_FEM_ERR_INVALID;
            }
            largest_component = std::max(largest_component, std::abs(translation[axis]));
        }
        if (!(largest_component > 0.0)) {
            fullmag_fem_set_handle_error(desc->backend_handle, std::string(entrypoint) + " found a zero periodic node-pair translation");
            return FULLMAG_FEM_ERR_INVALID;
        }
        const double axis_tolerance = 1.0e-6 * largest_component;
        size_t translated_axes = 0u;
        uint32_t pair_axis = 0u;
        for (size_t axis = 0; axis < translation.size(); ++axis) {
            if (std::abs(translation[axis]) > axis_tolerance) {
                ++translated_axes;
                pair_axis = 1u << axis;
            }
        }
        if (translated_axes != 1u) {
            fullmag_fem_set_handle_error(desc->backend_handle, std::string(entrypoint) + " requires axis-aligned explicit periodic node-pair translations");
            return FULLMAG_FEM_ERR_INVALID;
        }
        mesh_periodic_axis_mask |= pair_axis;
    }
    if (periodic_axis_mask != mesh_periodic_axis_mask) {
        fullmag_fem_set_handle_error(desc->backend_handle, std::string(entrypoint) + " periodic_axis_mask does not match the explicit periodic axes in the imported mesh (requested=" + std::to_string(periodic_axis_mask) + ", mesh=" + std::to_string(mesh_periodic_axis_mask) + ")");
        return FULLMAG_FEM_ERR_INVALID;
    }
    for (size_t axis = 0; axis < k_rad_per_m.size(); ++axis) {
        if (k_rad_per_m[axis] != 0.0 && (periodic_axis_mask & (1u << axis)) == 0u) {
            fullmag_fem_set_handle_error(desc->backend_handle, std::string(entrypoint) + " Bloch wave-vector components must lie on explicit periodic mesh axes");
            return FULLMAG_FEM_ERR_INVALID;
        }
    }
    for (uint64_t i = 0; i < desc->mechanics->boundary_condition_count; ++i) {
        if (desc->mechanics->boundary_conditions[i].bc_kind == 3u) {
            fullmag_fem_set_handle_error(desc->backend_handle, std::string(entrypoint) + " does not accept a harmonic traction drive in a modal solve");
            return FULLMAG_FEM_ERR_INVALID;
        }
    }
    for (double value : ext->h_rf_re_a_m) {
        if (value != 0.0) {
            fullmag_fem_set_handle_error(desc->backend_handle, std::string(entrypoint) + " does not accept a driven RF field");
            return FULLMAG_FEM_ERR_INVALID;
        }
    }
    for (double value : ext->h_rf_im_a_m) {
        if (value != 0.0) {
            fullmag_fem_set_handle_error(desc->backend_handle, std::string(entrypoint) + " does not accept a driven RF field");
            return FULLMAG_FEM_ERR_INVALID;
        }
    }
    std::string error;
    if (!validate_fem_mechanics_v22_ext_v1(v22, /*is_spectral=*/true, error)) {
        fullmag_fem_set_handle_error(desc->backend_handle, error);
        return FULLMAG_FEM_ERR_INVALID;
    }
    if (v21 != nullptr && (v21->abi_version != FULLMAG_FEM_MECHANICS_V21_EXT_ABI_VERSION ||
        v21->struct_size != sizeof(fullmag_fem_mechanics_v21_ext_v1) ||
        v21->use_taylor_hood_p2_p1 != 0u)) {
        fullmag_fem_set_handle_error(desc->backend_handle, std::string(entrypoint) + " v1 requires the public P1/P1 FEM policy");
        return FULLMAG_FEM_ERR_INVALID;
    }
    if (v22 != nullptr && v22->enable_taylor_hood_spectral != 0u) {
        fullmag_fem_set_handle_error(desc->backend_handle, std::string(entrypoint) + " v1 requires the public P1/P1 FEM policy");
        return FULLMAG_FEM_ERR_INVALID;
    }

    std::fill(certificate->modes,
              certificate->modes + certificate->mode_capacity,
              fullmag_fem_dispersive_nep_mode_certificate_v1{});
    certificate->modes_written = 0u;
    certificate->candidates_found = 0u;
    certificate->candidates_rejected = 0u;
    certificate->reserved = 0u;
    certificate->equilibrium_max_torque_apm = 0.0;
    certificate->equilibrium_rms_torque_apm = 0.0;
    certificate->equilibrium_rms_relative_torque = 0.0;
#if FULLMAG_HAS_MFEM_STACK && defined(FULLMAG_FEM_WITH_SLEPC) && FULLMAG_FEM_WITH_SLEPC
    std::array<fullmag::fem::magnon_polaron::Complex, 3> h_rf{};
    if (!fullmag::fem::magnon_polaron::execute_coupled_magnon_polaron_api(
            desc->backend_handle->context,
            *desc,
            ext->u0_value_count,
            h_rf,
            window.min_rad_s,
            window.max_rad_s,
            ext->include_damping != 0u,
            /*use_gpu=*/false,
            /*use_sylvester_inertia=*/false,
            periodic_axis_mask,
            *modes,
            nullptr,
            nullptr,
            nullptr,
            ext->out_mode_count_found,
            nullptr,
            nullptr,
            0u,
            error,
            nullptr,
            nullptr,
            nullptr,
            nullptr,
            v21,
            v22,
            nullptr,
            nullptr,
            0u,
            options,
            certificate)) {
        fullmag_fem_set_handle_error(desc->backend_handle, error);
        return FULLMAG_FEM_ERR_INVALID;
    }
    desc->backend_handle->last_error.clear();
    return FULLMAG_FEM_OK;
#else
    fullmag_fem_set_handle_error(desc->backend_handle, std::string(entrypoint) + " requires MFEM + SLEPc build");
    return FULLMAG_FEM_ERR_UNAVAILABLE;
#endif
}

/* ── Track B1 (Gate G12) Append-Only FEM Piezoelectricity & SAW-IDT C ABI Entrypoints ── */

int fullmag_fem_backend_configure_mechanics_piezo_v1(
    fullmag_fem_backend *handle,
    const fullmag_fem_mechanics_desc_v1 *desc,
    const fullmag_fem_mechanics_ext_v1 *ext,
    const fullmag_fem_mechanics_piezo_ext_v1 *piezo
) {
    if (fullmag::fem::reject_unqualified_mapped_operation(handle, __func__)) {
        return FULLMAG_FEM_ERR_UNAVAILABLE;
    }
    if (handle == nullptr) {
        fullmag_fem_set_global_error(
            "fullmag_fem_backend_configure_mechanics_piezo_v1 received null handle");
        return FULLMAG_FEM_ERR_INVALID;
    }
    if (handle->context.base_plan.fe_order == 2u) {
        fullmag_fem_set_handle_error(handle, "P2 magnetization does not support piezoelectric coupling");
        return FULLMAG_FEM_ERR_UNAVAILABLE;
    }
    if (!validate_fem_mechanics_desc_v1(
            handle, desc, "fullmag_fem_backend_configure_mechanics_piezo_v1")) {
        return FULLMAG_FEM_ERR_INVALID;
    }
    if (piezo == nullptr) {
        fullmag_fem_set_handle_error(
            handle,
            "fullmag_fem_backend_configure_mechanics_piezo_v1 received null piezo extension");
        return FULLMAG_FEM_ERR_INVALID;
    }
    if (ext != nullptr) {
        const size_t min_ext_size =
            offsetof(fullmag_fem_mechanics_ext_v1, load_count) + sizeof(uint64_t);
        const size_t legacy_ext_size =
            offsetof(fullmag_fem_mechanics_ext_v1, mech_abs_tol) + sizeof(double);
        const size_t full_ext_size = sizeof(fullmag_fem_mechanics_ext_v1);
        if (ext->abi_version != FULLMAG_FEM_MECHANICS_EXT_V1_ABI_VERSION ||
            ext->struct_size < min_ext_size || ext->struct_size > full_ext_size ||
            (ext->struct_size > legacy_ext_size && ext->struct_size < full_ext_size)) {
            fullmag_fem_set_handle_error(
                handle,
                "fullmag_fem_backend_configure_mechanics_piezo_v1 received unsupported ext abi_version or struct_size");
            return FULLMAG_FEM_ERR_INVALID;
        }
        if ((ext->sponge_abl_count > 0 && ext->sponge_abls == nullptr) ||
            (ext->drive_envelope_count > 0 && ext->drive_envelopes == nullptr) ||
            (ext->load_count > 0 && ext->loads == nullptr)) {
            fullmag_fem_set_handle_error(
                handle,
                "fullmag_fem_backend_configure_mechanics_piezo_v1 received null ext array pointer with non-zero count");
            return FULLMAG_FEM_ERR_INVALID;
        }
        if (ext->struct_size >= full_ext_size && ext->sponge_abl_count > 0 &&
            (ext->sponge_abl_ramp_widths_m == nullptr ||
             ext->sponge_abl_profile_kinds == nullptr ||
             ext->sponge_abl_use_global_bbox == nullptr)) {
            fullmag_fem_set_handle_error(
                handle,
                "fullmag_fem_backend_configure_mechanics_piezo_v1 received null ABL metadata array with non-zero count");
            return FULLMAG_FEM_ERR_INVALID;
        }
    }
    if (piezo->abi_version != FULLMAG_FEM_MECHANICS_PIEZO_EXT_ABI_VERSION ||
        piezo->struct_size != sizeof(fullmag_fem_mechanics_piezo_ext_v1)) {
        fullmag_fem_set_handle_error(
            handle,
            "fullmag_fem_backend_configure_mechanics_piezo_v1 ABI version/size mismatch");
        return FULLMAG_FEM_ERR_INVALID;
    }
    if ((piezo->region_piezo_count > 0u && piezo->region_piezo == nullptr) ||
        (piezo->electric_bc_count > 0u && piezo->electric_bcs == nullptr) ||
        (piezo->env_table_len > 0u &&
         (piezo->env_times_s == nullptr || piezo->env_values == nullptr))) {
        fullmag_fem_set_handle_error(
            handle,
            "fullmag_fem_backend_configure_mechanics_piezo_v1 null pointer with nonzero count");
        return FULLMAG_FEM_ERR_INVALID;
    }
    std::string error;
    bool ok = false;
#if FULLMAG_HAS_CUDA_RUNTIME
    if (handle->context.gpu_state.device.lifecycle.allocated) {
        ok = fullmag::fem::configure_gpu_mechanics_from_abi(
            handle->context, *desc, ext, error, nullptr, nullptr, piezo);
    } else
#endif
    {
        ok = fullmag::fem::configure_cpu_mechanics_from_abi(
            handle->context, *desc, ext, error, nullptr, nullptr, piezo);
    }
    if (!ok) {
        fullmag_fem_set_handle_error(handle, error);
        if (error.find("pending_task11") != std::string::npos ||
            error.find("pending_task12") != std::string::npos ||
            error.find("MFEM stack") != std::string::npos) {
            return FULLMAG_FEM_ERR_UNAVAILABLE;
        }
        return FULLMAG_FEM_ERR_INVALID;
    }
    handle->last_error.clear();
    return FULLMAG_FEM_OK;
}

int fullmag_fem_backend_get_mechanics_piezo_telemetry_v1(
    fullmag_fem_backend *handle,
    fullmag_fem_mechanics_piezo_telemetry_v1 *out_telemetry
) {
    if (handle == nullptr || out_telemetry == nullptr) {
        fullmag_fem_set_global_error(
            "fullmag_fem_backend_get_mechanics_piezo_telemetry_v1 received null arguments");
        return FULLMAG_FEM_ERR_INVALID;
    }
    if ((out_telemetry->abi_version != 0u &&
         out_telemetry->abi_version != FULLMAG_FEM_MECHANICS_PIEZO_TELEMETRY_ABI_VERSION) ||
        (out_telemetry->struct_size != 0u &&
         out_telemetry->struct_size != sizeof(fullmag_fem_mechanics_piezo_telemetry_v1))) {
        fullmag_fem_set_handle_error(
            handle,
            "fullmag_fem_backend_get_mechanics_piezo_telemetry_v1 ABI version/size mismatch");
        return FULLMAG_FEM_ERR_INVALID;
    }
    *out_telemetry = {};
    out_telemetry->abi_version = FULLMAG_FEM_MECHANICS_PIEZO_TELEMETRY_ABI_VERSION;
    out_telemetry->struct_size = static_cast<uint32_t>(sizeof(fullmag_fem_mechanics_piezo_telemetry_v1));
    std::string error;
#if FULLMAG_HAS_CUDA_RUNTIME
    if (fullmag::fem::gpu_mechanics_is_active(handle->context)) {
        if (!fullmag::fem::query_gpu_mechanics_piezo_telemetry(
                handle->context, *out_telemetry, error)) {
            fullmag_fem_set_handle_error(handle, error);
            return FULLMAG_FEM_ERR_INTERNAL;
        }
        handle->last_error.clear();
        return FULLMAG_FEM_OK;
    }
#endif
    if (!fullmag::fem::query_cpu_mechanics_piezo_telemetry(
            handle->context, *out_telemetry, error)) {
        fullmag_fem_set_handle_error(handle, error);
        return FULLMAG_FEM_ERR_INTERNAL;
    }
    handle->last_error.clear();
    return FULLMAG_FEM_OK;
}

int fullmag_fem_solve_coupled_magnon_polaron_piezo_v1(
    const fullmag_fem_magnon_polaron_desc_v1 *desc,
    const fullmag_fem_magnon_polaron_ext_v1 *ext,
    const fullmag_fem_mechanics_piezo_ext_v1 *piezo,
    fullmag_fem_magnon_polaron_result_v1 *out,
    int32_t *out_max_cudss_pivots,
    uint32_t *out_branch_ids,
    uint64_t branch_id_capacity,
    double *out_tracking_omega_ref_rad_s,
    double *out_phi_e_re_im,
    uint64_t phi_e_capacity,
    double *out_strain,
    double *out_stress,
    uint64_t tensor_capacity
) {
    if (desc == nullptr || piezo == nullptr || out == nullptr) {
        fullmag_fem_set_global_error(
            "fullmag_fem_solve_coupled_magnon_polaron_piezo_v1 received null arguments");
        return FULLMAG_FEM_ERR_INVALID;
    }
    if (desc->abi_version != FULLMAG_FEM_MECHANICS_DESC_V1_ABI_VERSION ||
        desc->struct_size != sizeof(fullmag_fem_magnon_polaron_desc_v1) ||
        piezo->abi_version != FULLMAG_FEM_MECHANICS_PIEZO_EXT_ABI_VERSION ||
        piezo->struct_size != sizeof(fullmag_fem_mechanics_piezo_ext_v1)) {
        fullmag_fem_set_global_error(
            "fullmag_fem_solve_coupled_magnon_polaron_piezo_v1 ABI version/size mismatch");
        return FULLMAG_FEM_ERR_INVALID;
    }
    if (desc->backend_handle == nullptr) {
        fullmag_fem_set_global_error(
            "fullmag_fem_solve_coupled_magnon_polaron_piezo_v1 missing backend handle");
        return FULLMAG_FEM_ERR_INVALID;
    }
    if (!validate_fem_mechanics_desc_v1(
            desc->backend_handle,
            desc->mechanics,
            "fullmag_fem_solve_coupled_magnon_polaron_piezo_v1")) {
        return FULLMAG_FEM_ERR_INVALID;
    }
    if ((desc->k_point_count > 0 && desc->k_vectors_rad_per_m == nullptr) ||
        (desc->freq_count > 0 && desc->frequencies_hz == nullptr)) {
        fullmag_fem_set_handle_error(
            desc->backend_handle,
            "fullmag_fem_solve_coupled_magnon_polaron_piezo_v1 received null spectral array pointer with non-zero count");
        return FULLMAG_FEM_ERR_INVALID;
    }
    if (out->out_omega_re_rad_s == nullptr ||
        out->out_omega_im_rad_s == nullptr ||
        out->out_hybridization_chi_ph == nullptr ||
        out->out_max_block_residual == nullptr) {
        fullmag_fem_set_handle_error(
            desc->backend_handle,
            "fullmag_fem_solve_coupled_magnon_polaron_piezo_v1 received null required output buffer");
        return FULLMAG_FEM_ERR_INVALID;
    }
    const uint64_t branch_slots =
        uint64_t{std::max(1u, desc->k_point_count)} * std::max(1u, desc->requested_mode_count);
    if ((out_branch_ids && (desc->freq_count || branch_id_capacity < branch_slots ||
            branch_slots > std::numeric_limits<size_t>::max() / sizeof(uint32_t))) ||
        (!out_branch_ids && (branch_id_capacity || out_tracking_omega_ref_rad_s))) {
        fullmag_fem_set_handle_error(
            desc->backend_handle,
            "invalid coupled magnon-polaron branch output buffer");
        return FULLMAG_FEM_ERR_INVALID;
    }
    if ((piezo->region_piezo_count > 0u && piezo->region_piezo == nullptr) ||
        (piezo->electric_bc_count > 0u && piezo->electric_bcs == nullptr) ||
        (piezo->env_table_len > 0u &&
         (piezo->env_times_s == nullptr || piezo->env_values == nullptr))) {
        fullmag_fem_set_handle_error(
            desc->backend_handle,
            "fullmag_fem_solve_coupled_magnon_polaron_piezo_v1 null pointer with nonzero count");
        return FULLMAG_FEM_ERR_INVALID;
    }
    double *susceptibility = nullptr;
    if (ext != nullptr) {
        if (ext->abi_version != FULLMAG_FEM_MAGNON_POLARON_EXT_V1_ABI_VERSION ||
            (ext->struct_size != sizeof(fullmag_fem_magnon_polaron_ext_v1) &&
             ext->struct_size != sizeof(fullmag_fem_magnon_polaron_ext_susceptibility_v1))) {
            fullmag_fem_set_handle_error(
                desc->backend_handle,
                "fullmag_fem_solve_coupled_magnon_polaron_piezo_v1 received unsupported ext abi_version or struct_size");
            return FULLMAG_FEM_ERR_INVALID;
        }
        if (ext->struct_size == sizeof(fullmag_fem_magnon_polaron_ext_susceptibility_v1)) {
            const auto *fields =
                reinterpret_cast<const fullmag_fem_magnon_polaron_ext_susceptibility_v1 *>(ext);
            susceptibility = fields->out_susceptibility;
            if ((!susceptibility && fields->susceptibility_double_count != 0u) ||
                (susceptibility &&
                 (!desc->freq_count ||
                  fields->susceptibility_double_count < 22ull * desc->freq_count))) {
                fullmag_fem_set_handle_error(
                    desc->backend_handle,
                    "invalid coupled susceptibility output buffer");
                return FULLMAG_FEM_ERR_INVALID;
            }
        }
    }
#if FULLMAG_HAS_MFEM_STACK && defined(FULLMAG_FEM_WITH_SLEPC) && FULLMAG_FEM_WITH_SLEPC
    const bool use_gpu = (ext != nullptr)
        ? (ext->use_gpu != 0u)
        : fullmag::fem::mfem_device_requests_gpu(desc->backend_handle->context);
    const bool include_damping = (ext != nullptr)
        ? (ext->include_damping != 0u)
        : (desc->freq_count > 0u);
    const bool use_sylvester = (ext != nullptr) ? (ext->use_sylvester_inertia != 0u) : false;
    const uint32_t periodic_mask = (ext != nullptr) ? ext->periodic_axis_mask : 0u;
    const uint64_t u0_count = (ext != nullptr) ? ext->u0_value_count : 0u;
    const double omega_min = (ext != nullptr) ? ext->omega_min_rad_s : 0.0;
    const double omega_max = (ext != nullptr) ? ext->omega_max_rad_s : 0.0;
    std::array<fullmag::fem::magnon_polaron::Complex, 3> h_rf{{
        {ext != nullptr ? ext->h_rf_re_a_m[0] : 0.0, ext != nullptr ? ext->h_rf_im_a_m[0] : 0.0},
        {ext != nullptr ? ext->h_rf_re_a_m[1] : 0.0, ext != nullptr ? ext->h_rf_im_a_m[1] : 0.0},
        {ext != nullptr ? ext->h_rf_re_a_m[2] : 0.0, ext != nullptr ? ext->h_rf_im_a_m[2] : 0.0},
    }};
    std::string error;
    if (!fullmag::fem::magnon_polaron::execute_coupled_magnon_polaron_api(
            desc->backend_handle->context,
            *desc,
            u0_count,
            h_rf,
            omega_min,
            omega_max,
            include_damping,
            use_gpu,
            use_sylvester,
            periodic_mask,
            *out,
            ext != nullptr ? ext->out_absorbed_power_w : nullptr,
            ext != nullptr ? ext->out_mean_delta_u_re_im : nullptr,
            ext != nullptr ? ext->out_disp_amplitude_m : nullptr,
            ext != nullptr ? ext->out_mode_count_found : nullptr,
            out_strain, out_stress, tensor_capacity,
            error, out_max_cudss_pivots, out_branch_ids, out_tracking_omega_ref_rad_s,
            susceptibility, nullptr, nullptr, piezo, out_phi_e_re_im, phi_e_capacity)) {
        fullmag_fem_set_handle_error(desc->backend_handle, error);
        return FULLMAG_FEM_ERR_INVALID;
    }
    desc->backend_handle->last_error.clear();
    return FULLMAG_FEM_OK;
#else
    (void)out_max_cudss_pivots;
    (void)out_branch_ids;
    (void)branch_id_capacity;
    (void)out_tracking_omega_ref_rad_s;
    (void)out_phi_e_re_im;
    (void)phi_e_capacity;
    (void)out_strain;
    (void)out_stress;
    (void)tensor_capacity;
    fullmag_fem_set_handle_error(
        desc->backend_handle,
        "fullmag_fem_solve_coupled_magnon_polaron_piezo_v1 requires MFEM + SLEPc build");
    return FULLMAG_FEM_ERR_UNAVAILABLE;
#endif
}

} // extern "C"
