/*
 * MFEM context runtime source contract.
 *
 * This source owns native MFEM resource lifecycle, mesh/space/operator
 * initialization, teardown, and compatibility upload wrappers for the Context
 * facade. It does not own device selection, GPU-state bootstrap, interaction physics, or step integrators.
 */

#include "cpu/mfem/runtime/mfem_context.hpp"

#include "context.hpp"

#if FULLMAG_HAS_MFEM_STACK
#include "cpu/mfem/interactions/demag_fem_bem.hpp"
#include "cpu/mfem/interactions/demag_poisson.hpp"
#include "cpu/mfem/interactions/demag_poisson_lifecycle.hpp"
#include "cpu/mfem/interactions/dmi.hpp"
#include "cpu/mfem/interactions/exchange.hpp"
#include "cpu/mfem/relaxation/relaxation_math.hpp"
#include "cpu/mfem/runtime/aos_field.hpp"
#include "cpu/mfem/runtime/cpu_threads.hpp"
#include "cpu/mfem/runtime/hypre_host_policy.hpp"
#include "cpu/mfem/runtime/mfem_device.hpp"
#include "cpu/mfem/runtime/mfem_host_access.hpp"
#include "cpu/mfem/runtime/mfem_mesh_builder.hpp"
#include "fem_common.hpp"
#include "fem_memory_trace.hpp"
#include "gpu/cuda/demag_fem_bem/fem_bem_dispatch.hpp"
#include "gpu/cuda/transfer/snapshot_pool.hpp"

#include <mfem.hpp>

#include <cstdio>
#include <cstdlib>
#include <limits>
#include <memory>
#include <optional>
#include <algorithm>
#include <stdexcept>
#include <string>
#include <vector>

#if FULLMAG_HAS_CUDA_RUNTIME
#include <cuda_runtime.h>
#endif
#endif

namespace fullmag::fem {

#if FULLMAG_HAS_MFEM_STACK
namespace {

std::optional<int> selected_cuda_device_from_env()
{
    const char *specific = std::getenv("FULLMAG_FEM_GPU_INDEX");
    const char *generic = std::getenv("FULLMAG_CUDA_DEVICE_INDEX");
    const char *raw = specific != nullptr ? specific : generic;
    if (raw == nullptr || *raw == '\0') {
        return std::nullopt;
    }
    char *end = nullptr;
    const long parsed = std::strtol(raw, &end, 10);
    if (end == raw || *end != '\0' || parsed < 0) {
        return std::nullopt;
    }
    return static_cast<int>(parsed);
}

#if FULLMAG_HAS_CUDA_RUNTIME
// Capture the requested policy and the schedule flags CUDA reports after
// applying it. CUDA's auto policy is a runtime heuristic, not a fixed wait mode.
bool apply_cuda_wait_mode_if_requested(
    std::string &error,
    fullmag_cuda_wait_mode_provenance_v1 &provenance)
{
    const char *raw = std::getenv("FULLMAG_CUDA_WAIT_MODE");
    const std::string mode = raw != nullptr ? raw : "";
    uint32_t requested = FULLMAG_CUDA_WAIT_MODE_REQUEST_DEFAULT;
    uint32_t resolution = FULLMAG_CUDA_WAIT_MODE_RESOLUTION_CUDA_DEFAULT;
    unsigned int schedule = 0;
    if (mode.empty() || mode == "default") {
        // Preserve CUDA's current device policy and record it below.
    } else if (mode == "spin") {
        requested = FULLMAG_CUDA_WAIT_MODE_REQUEST_SPIN;
        resolution = FULLMAG_CUDA_WAIT_MODE_RESOLUTION_REQUESTED;
        schedule = cudaDeviceScheduleSpin;
    } else if (mode == "yield") {
        requested = FULLMAG_CUDA_WAIT_MODE_REQUEST_YIELD;
        resolution = FULLMAG_CUDA_WAIT_MODE_RESOLUTION_REQUESTED;
        schedule = cudaDeviceScheduleYield;
    } else if (mode == "blocking") {
        requested = FULLMAG_CUDA_WAIT_MODE_REQUEST_BLOCKING;
        resolution = FULLMAG_CUDA_WAIT_MODE_RESOLUTION_REQUESTED;
        schedule = cudaDeviceScheduleBlockingSync;
    } else {
        error = "FULLMAG_CUDA_WAIT_MODE must be default, spin, yield or blocking; got '" + mode + "'";
        return false;
    }
    unsigned int flags = 0;
    cudaError_t cuda_err = cudaGetDeviceFlags(&flags);
    if (cuda_err == cudaSuccess
        && resolution == FULLMAG_CUDA_WAIT_MODE_RESOLUTION_REQUESTED) {
        // Strip non-writable/read-only device flags (such as cudaDeviceMapHost)
        // before applying the requested schedule bits.
        constexpr unsigned int kWritableNonScheduleFlags =
            static_cast<unsigned int>(cudaDeviceLmemResizeToMax)
#ifdef cudaDeviceSyncMemops
            | static_cast<unsigned int>(cudaDeviceSyncMemops)
#endif
            ;
        cuda_err = cudaSetDeviceFlags(
            (flags & kWritableNonScheduleFlags) |
            (schedule & static_cast<unsigned int>(cudaDeviceScheduleMask)));
    }
    unsigned int applied = 0;
    if (cuda_err == cudaSuccess) {
        cuda_err = cudaGetDeviceFlags(&applied);
    }
    if (cuda_err != cudaSuccess) {
        error = "FULLMAG_CUDA_WAIT_MODE=" + mode + " could not be applied: " + cudaGetErrorString(cuda_err);
        return false;
    }
    const unsigned int schedule_flags = applied & cudaDeviceScheduleMask;
    if (resolution == FULLMAG_CUDA_WAIT_MODE_RESOLUTION_REQUESTED
        && schedule_flags != schedule) {
        error = "FULLMAG_CUDA_WAIT_MODE=" + mode + " was not applied by CUDA";
        return false;
    }
    uint32_t effective = FULLMAG_CUDA_WAIT_MODE_EFFECTIVE_UNKNOWN;
    switch (schedule_flags) {
        case cudaDeviceScheduleAuto:
            effective = FULLMAG_CUDA_WAIT_MODE_EFFECTIVE_AUTO;
            break;
        case cudaDeviceScheduleSpin:
            effective = FULLMAG_CUDA_WAIT_MODE_EFFECTIVE_SPIN;
            break;
        case cudaDeviceScheduleYield:
            effective = FULLMAG_CUDA_WAIT_MODE_EFFECTIVE_YIELD;
            break;
        case cudaDeviceScheduleBlockingSync:
            effective = FULLMAG_CUDA_WAIT_MODE_EFFECTIVE_BLOCKING;
            break;
        default:
            break;
    }
    provenance = {
        FULLMAG_CUDA_WAIT_MODE_PROVENANCE_ABI_V1,
        static_cast<uint32_t>(sizeof(fullmag_cuda_wait_mode_provenance_v1)),
        requested,
        resolution,
        effective,
        schedule_flags};
    const char *requested_name = mode.empty() ? "default" : mode.c_str();
    const char *resolution_name = resolution == FULLMAG_CUDA_WAIT_MODE_RESOLUTION_CUDA_DEFAULT
        ? "cuda_default" : "requested";
    const char *effective_name = effective == FULLMAG_CUDA_WAIT_MODE_EFFECTIVE_AUTO ? "auto"
        : effective == FULLMAG_CUDA_WAIT_MODE_EFFECTIVE_SPIN ? "spin"
        : effective == FULLMAG_CUDA_WAIT_MODE_EFFECTIVE_YIELD ? "yield"
        : effective == FULLMAG_CUDA_WAIT_MODE_EFFECTIVE_BLOCKING ? "blocking" : "unknown";
    std::fprintf(stderr,
                 "[fullmag] FEM CUDA wait mode: requested=%s resolution=%s effective=%s schedule_flags=0x%x\n",
                 requested_name, resolution_name, effective_name, schedule_flags);
    return true;
}
#endif

void debug_checkpoint(const char *stage)
{
    fem_memory_trace_phase(stage);
    static const bool enabled = debug_startup_env_enabled();
    if (!enabled) {
        return;
    }
    std::fprintf(stderr, "[fullmag_fem][debug] %s\n", stage);
    std::fflush(stderr);
}

enum class AdapterCoefficientKind {
    saturation_magnetisation,
    exchange_stiffness,
};

class AdapterBackedElementwiseCoefficient final : public mfem::Coefficient {
public:
    AdapterBackedElementwiseCoefficient(
        const FemMaterialRuntimeAdapter &runtime,
        AdapterCoefficientKind kind)
        : runtime_(runtime), kind_(kind)
    {
    }

    double Eval(mfem::ElementTransformation &T, const mfem::IntegrationPoint &) override
    {
        const int element = T.ElementNo;
        if (element < 0) {
            throw std::out_of_range("MFEM element ordinal is negative");
        }
        const std::size_t ordinal = static_cast<std::size_t>(element);
        const auto &realization = runtime_.realization();
        if (ordinal >= realization.element_count()) {
            throw std::out_of_range("MFEM element ordinal exceeds material realization");
        }
        const auto &active = realization.active_element_ordinals();
        if (std::find(active.begin(), active.end(), ordinal) == active.end()) {
            return 0.0;
        }
        return kind_ == AdapterCoefficientKind::exchange_stiffness
            ? realization.a_j_per_m(ordinal)
            : realization.ms_a_per_m(ordinal);
    }

private:
    const FemMaterialRuntimeAdapter &runtime_;
    AdapterCoefficientKind kind_;
};

#if FULLMAG_HAS_CUDA_RUNTIME
static const char *resolve_global_device_config(const Context &ctx)
{
    const char *device_config = configured_mfem_device_string(ctx);
    if (is_gpu_device_string(device_config)) {
        return device_config;
    }
    // If the context explicitly requested a non-GPU device (e.g. "cpu"),
    // respect that intent — do not auto-promote to CUDA.
    if (device_config != nullptr && device_config[0] != '\0') {
        return device_config;
    }
    const char *env_device = std::getenv("FULLMAG_FEM_MFEM_DEVICE");
    if (env_device != nullptr && env_device[0] != '\0' && is_gpu_device_string(env_device)) {
        return env_device;
    }
    int device_count = 0;
    if (cudaGetDeviceCount(&device_count) == cudaSuccess && device_count > 0) {
        return "cuda";
    }
    return "cpu";
}
#endif

static mfem::Device *global_device = nullptr;

class MfemInitializationRollback {
public:
    explicit MfemInitializationRollback(Context &ctx) : ctx_(ctx) {}

    ~MfemInitializationRollback()
    {
        if (active_) {
            context_destroy_mfem(ctx_);
        }
    }

    void commit() noexcept { active_ = false; }

private:
    Context &ctx_;
    bool active_ = true;
};

} // namespace

void release_owned_mfem_device() noexcept
{
    // Device::~Device finalizes hypre and drains MFEM's memory manager,
    // including the pinned reduction buffers shared by successive contexts.
    // An externally configured device is never stored in global_device.
    auto *owned = global_device;
    global_device = nullptr;
    delete owned;
}

PreparedMfemMagnetization::PreparedMfemMagnetization() = default;
PreparedMfemMagnetization::~PreparedMfemMagnetization() = default;

bool prepare_quadratic_magnetization(
    Context &ctx, PreparedMfemMagnetization &prepared, std::string &error)
try
{
    if (mfem::Device::IsConfigured() && mfem::Device::Allows(mfem::Backend::CUDA_MASK)) {
        error = "P2 magnetization requires CPU MFEM, but the process already uses CUDA";
        return false;
    }
    if (!build_mfem_mesh(ctx.mesh, prepared.mesh, error, &prepared.marker_maps)) {
        return false;
    }
    const auto &mesh = *prepared.mesh;
    if (mesh.GetNV() > std::numeric_limits<int>::max() - mesh.GetNEdges() ||
        ctx.mesh.magnetic_element_mask.size() != static_cast<size_t>(mesh.GetNE())) {
        error = "P2 magnetization requires an MFEM-addressable mesh and a complete element mask";
        return false;
    }
    // P2 is CPU-only. Its space is constructed before the common initializer,
    // so establish the same host policy here, after pure mesh validation.
    if (!configure_hypre_host_policy(error)) {
        return false;
    }
    prepared.fec = std::make_unique<mfem::H1_FECollection>(2, mesh.Dimension(), mfem::BasisType::Positive);
    prepared.fes = std::make_unique<mfem::FiniteElementSpace>(prepared.mesh.get(), prepared.fec.get());
    if (!verify_mfem_magnetization_ordering(ctx.mesh, *prepared.fes, 2u, error)) {
        return false;
    }
    // An air tetrahedron can share both vertices and edges with the magnet.
    // Incidence with at least one magnetic cell activates a control.
    std::vector<uint8_t> active(static_cast<size_t>(prepared.fes->GetNDofs()), 0u);
    mfem::Array<int> dofs;
    for (int e = 0; e < mesh.GetNE(); ++e) {
        if (!ctx.mesh.magnetic_element_mask[e]) continue;
        prepared.fes->GetElementDofs(e, dofs);
        if (dofs.Size() != 10) {
            error = "P2 magnetic element does not have ten control coefficients";
            return false;
        }
        for (const int dof : dofs) {
            if (dof < 0 || static_cast<size_t>(dof) >= active.size()) {
                error = "P2 magnetic element has an invalid control index";
                return false;
            }
            active[dof] = 1u;
        }
    }
    ctx.mesh.magnetization_edge_dofs = static_cast<uint32_t>(mesh.GetNEdges());
    ctx.mesh.magnetic_node_mask = std::move(active);
    return true;
} catch (const std::exception &exception) {
    error = std::string("MFEM P2 space preparation failed: ") + exception.what();
    return false;
} catch (...) {
    error = "MFEM P2 space preparation failed with an unknown error";
    return false;
}

bool context_initialize_mfem(
    Context &ctx, std::string &error, PreparedMfemMagnetization *prepared)
{
    try {
        debug_checkpoint("context_initialize_mfem:enter");
#ifndef MFEM_USE_MPI
        if (!ctx.mesh.geometry_edges.empty()) {
            error = "Mapped magnetic FEM requires MPI/Hypre-enabled MFEM. fallback=none";
            return false;
        }
#endif
        if (!ctx.mesh.geometry_edges.empty() && mfem::Device::IsConfigured() &&
            mfem::Device::Allows(mfem::Backend::CUDA_MASK)) {
            error = "Mapped magnetization requires CPU MFEM, but the process already uses CUDA";
            return false;
        }
        std::unique_ptr<mfem::Mesh> mesh_owner;
        FemMarkerMaps marker_maps;
        std::unique_ptr<mfem::H1_FECollection> fec;
        std::unique_ptr<mfem::FiniteElementSpace> fes;
        if (prepared) {
            mesh_owner = std::move(prepared->mesh);
            marker_maps = std::move(prepared->marker_maps);
            fec = std::move(prepared->fec);
            fes = std::move(prepared->fes);
            if (!mesh_owner || !fec || !fes || fes->GetMesh() != mesh_owner.get() ||
                ctx.base_plan.fe_order != 2u) {
                error = "invalid prepared MFEM magnetization space";
                return false;
            }
        } else if (!build_mfem_mesh(ctx.mesh, mesh_owner, error, &marker_maps)) {
            return false;
        }
        auto *mesh = mesh_owner.get();
        debug_checkpoint("context_initialize_mfem:mesh_ready");

        MfemInitializationRollback rollback(ctx);
        configure_fem_host_runtime_threads(ctx);
        // Bind HYPRE to the host before any CPU-lane HYPRE object exists;
        // the CUDA-enabled HYPRE default would otherwise allocate on a GPU.
        if (!mfem_device_requests_gpu(ctx) && !configure_hypre_host_policy(error)) {
            return false;
        }
#if FULLMAG_HAS_CUDA_RUNTIME
        const char *device_config = configured_mfem_device_string(ctx);
        const bool use_gpu_device = is_gpu_device_string(device_config);

        const char *global_config = resolve_global_device_config(ctx);
        const bool global_use_gpu = is_gpu_device_string(global_config);

        if (global_use_gpu) {
            const int selected_device = (ctx.mfem_device.gpu_device_index >= 0)
                ? ctx.mfem_device.gpu_device_index
                : selected_cuda_device_from_env().value_or(0);
            int device_count = 0;
            cudaError_t cuda_err = cudaGetDeviceCount(&device_count);
            if (cuda_err != cudaSuccess || device_count <= 0) {
                error = "MFEM CUDA backend requested but no CUDA device is available";
                return false;
            }
            if (selected_device < 0 || selected_device >= device_count) {
                error = "requested FEM GPU device index is out of range";
                return false;
            }
            cuda_err = cudaSetDevice(selected_device);
            if (cuda_err != cudaSuccess) {
                error = std::string("cudaSetDevice failed for native FEM backend: ") +
                        cudaGetErrorString(cuda_err);
                return false;
            }
            if (!apply_cuda_wait_mode_if_requested(
                    error, ctx.mfem_context.cuda_wait_mode_provenance)) {
                return false;
            }
            ctx.mfem_context.cuda_wait_mode_provenance_valid = true;

            if (mfem::Device::IsConfigured()) {
                ctx.mfem_context.device = nullptr;
            } else {
                global_device = new mfem::Device(global_config);
                ctx.mfem_context.device = global_device;
                std::atexit(release_owned_mfem_device);
            }

            if (use_gpu_device) {
                ctx.mfem_context.selected_device_index = selected_device;
                int low_priority = 0;
                int high_priority = 0;
                cuda_err = cudaDeviceGetStreamPriorityRange(&low_priority, &high_priority);
                if (cuda_err != cudaSuccess) {
                    error = std::string("cudaDeviceGetStreamPriorityRange failed for native FEM backend: ") +
                            cudaGetErrorString(cuda_err);
                    return false;
                }
                cudaStream_t cs{};
                cudaStream_t ios{};
                cuda_err = cudaStreamCreateWithPriority(&cs, cudaStreamNonBlocking, high_priority);
                if (cuda_err != cudaSuccess) {
                    error = std::string("CUDA compute-stream creation failed for native FEM backend: ") +
                            cudaGetErrorString(cuda_err);
                    return false;
                }
                ctx.gpu_state.cuda.compute_stream = reinterpret_cast<void *>(cs);
                cuda_err = cudaStreamCreateWithPriority(&ios, cudaStreamNonBlocking, low_priority);
                if (cuda_err != cudaSuccess) {
                    error = std::string("CUDA I/O-stream creation failed for native FEM backend: ") +
                            cudaGetErrorString(cuda_err);
                    return false;
                }
                ctx.gpu_state.cuda.io_stream = reinterpret_cast<void *>(ios);
                cudaEvent_t ev{};
                cuda_err = cudaEventCreateWithFlags(&ev, cudaEventDisableTiming);
                if (cuda_err != cudaSuccess) {
                    error = std::string("CUDA compute-event creation failed for native FEM backend: ") +
                            cudaGetErrorString(cuda_err);
                    return false;
                }
                ctx.gpu_state.cuda.compute_event = reinterpret_cast<void *>(ev);
            } else {
                ctx.mfem_context.selected_device_index = -1;
                log_cpu_runtime_selection(ctx);
            }
        } else {
            const char *host_device = (device_config != nullptr && *device_config != '\0')
                ? device_config : "cpu";
            if (mfem::Device::IsConfigured()) {
                ctx.mfem_context.device = nullptr;
            } else {
                global_device = new mfem::Device(host_device);
                ctx.mfem_context.device = global_device;
                std::atexit(release_owned_mfem_device);
            }
            ctx.mfem_context.selected_device_index = -1;
            log_cpu_runtime_selection(ctx);
        }
#else
        const bool use_gpu_device = false;
        if (mfem::Device::IsConfigured()) {
            ctx.mfem_context.device = nullptr;
        } else {
            global_device = new mfem::Device("cpu");
            ctx.mfem_context.device = global_device;
            std::atexit(release_owned_mfem_device);
        }
        ctx.mfem_context.selected_device_index = -1;
        log_cpu_runtime_selection(ctx);
#endif

        debug_checkpoint("context_initialize_mfem:device_ready");
        if (!prepared && ctx.base_plan.fe_order == 1u) {
            fec = std::make_unique<mfem::H1_FECollection>(1, mesh->Dimension());
            fes = std::make_unique<mfem::FiniteElementSpace>(mesh, fec.get());
            if (!verify_mfem_local_node_ordering(ctx.mesh, *fes, error)) {
                return false;
            }
        }
        if (!fes || fes->GetNDofs() != static_cast<int>(ctx.mesh.magnetization_dof_count())) {
            error = "MFEM magnetization DOF count does not match node count";
            return false;
        }
        debug_checkpoint("context_initialize_mfem:fes_ready");

        auto gf_mx = std::make_unique<mfem::GridFunction>(fes.get());
        auto gf_my = std::make_unique<mfem::GridFunction>(fes.get());
        auto gf_mz = std::make_unique<mfem::GridFunction>(fes.get());
        auto true_mx = std::make_unique<mfem::Vector>(fes->GetTrueVSize());
        auto true_my = std::make_unique<mfem::Vector>(fes->GetTrueVSize());
        auto true_mz = std::make_unique<mfem::Vector>(fes->GetTrueVSize());
        auto gf_a = std::make_unique<mfem::GridFunction>(fes.get());
        auto gf_ms = std::make_unique<mfem::GridFunction>(fes.get());
        gf_mx->UseDevice(mfem::Device::IsEnabled());
        gf_my->UseDevice(mfem::Device::IsEnabled());
        gf_mz->UseDevice(mfem::Device::IsEnabled());
        true_mx->UseDevice(mfem::Device::IsEnabled());
        true_my->UseDevice(mfem::Device::IsEnabled());
        true_mz->UseDevice(mfem::Device::IsEnabled());
        gf_a->UseDevice(mfem::Device::IsEnabled());
        gf_ms->UseDevice(mfem::Device::IsEnabled());
        double *a_host = audited_host_write(*gf_a);
        double *ms_host = audited_host_write(*gf_ms);
        for (int i = 0; i < fes->GetNDofs(); ++i) {
            a_host[i] = scalar_field_value(
                ctx.material_fields.A_field,
                static_cast<size_t>(i),
                ctx.material_fields.material.exchange_stiffness);
            ms_host[i] = scalar_field_value(
                ctx.material_fields.Ms_field,
                static_cast<size_t>(i),
                ctx.material_fields.material.saturation_magnetisation);
        }

        const auto *runtime = ctx.material_fields.runtime
            ? &*ctx.material_fields.runtime
            : nullptr;
        const bool use_dg0_a = !ctx.material_fields.A_element_field.empty();
        const bool use_dg0_ms = !ctx.material_fields.Ms_element_field.empty();
        if ((use_dg0_a || use_dg0_ms) && runtime == nullptr) {
            error = "elementwise material coefficient requires initialized material runtime";
            return false;
        }
        if ((use_dg0_a && runtime->realization().a_location() != MaterialCoefficientLocation::element_dg0) ||
            (use_dg0_ms && runtime->realization().ms_location() != MaterialCoefficientLocation::element_dg0)) {
            error = "elementwise material payload does not match DG0 material realization";
            return false;
        }

        std::unique_ptr<mfem::Coefficient> a_coeff = use_dg0_a
            ? std::unique_ptr<mfem::Coefficient>(new AdapterBackedElementwiseCoefficient(
                  *runtime, AdapterCoefficientKind::exchange_stiffness))
            : std::unique_ptr<mfem::Coefficient>(new mfem::GridFunctionCoefficient(gf_a.get()));
        std::unique_ptr<mfem::Coefficient> ms_coeff = use_dg0_ms
            ? std::unique_ptr<mfem::Coefficient>(new AdapterBackedElementwiseCoefficient(
                  *runtime, AdapterCoefficientKind::saturation_magnetisation))
            : std::unique_ptr<mfem::Coefficient>(new mfem::GridFunctionCoefficient(gf_ms.get()));

        if (!initialize_exchange_operator_mfem(
                ctx, *mesh, *fes, *a_coeff, *ms_coeff, error)) {
            return false;
        }
        debug_checkpoint("context_initialize_mfem:exchange_operator_ready");
        ctx.mfem_context.mesh = mesh_owner.release();
        ctx.mfem_context.marker_maps = std::move(marker_maps);
        ctx.mfem_context.fec = fec.release();
        ctx.mfem_context.fes = fes.release();
        ctx.mfem_context.gf_mx = gf_mx.release();
        ctx.mfem_context.gf_my = gf_my.release();
        ctx.mfem_context.gf_mz = gf_mz.release();
        ctx.mfem_context.true_mx = true_mx.release();
        ctx.mfem_context.true_my = true_my.release();
        ctx.mfem_context.true_mz = true_mz.release();
        ctx.mfem_context.gf_a = gf_a.release();
        ctx.mfem_context.gf_ms = gf_ms.release();
        ctx.mfem_context.a_coeff = a_coeff.release();
        ctx.mfem_context.ms_coeff = ms_coeff.release();
        ctx.mfem_context.ready = true;
        std::vector<double> recovered_state;
        if (!copy_local_node_aos_to_mfem_state(ctx, ctx.state.m_xyz, error) ||
            !copy_mfem_state_to_local_node_aos(ctx, recovered_state, error)) {
            error = "MFEM initial state representation round-trip failed: " + error;
            return false;
        }
        if (recovered_state != ctx.state.m_xyz) {
            error = "MFEM initial state representation round-trip changed authoritative AoS values";
            return false;
        }
        rollback.commit();
        debug_checkpoint("context_initialize_mfem:done");
        return true;
    } catch (const std::exception &ex) {
        error = std::string("MFEM mesh/space initialization failed: ") + ex.what();
    } catch (...) {
        error = "MFEM mesh/space initialization failed with an unknown error";
    }

    return false;
}

bool context_upload_mfem_exchange_to_gpu_state(Context &ctx, std::string &error)
{
    if (!ctx.mfem_context.ready) {
        error = "legacy sparse exchange GPU upload requested before MFEM context initialization";
        return false;
    }
    auto *exchange_form = static_cast<mfem::BilinearForm *>(ctx.exchange.mfem.exchange_form);
    if (exchange_form == nullptr) {
        if (!ctx.exchange.enabled) {
            // Pure-phonon (elastic_only) or zero-exchange context has no MFEM exchange form to upload.
            return true;
        }
        error = "legacy sparse exchange GPU upload requested without MFEM exchange form";
        return false;
    }
    if (!upload_legacy_sparse_exchange_to_gpu_state(
            ctx,
            exchange_form->SpMat(),
            error)) {
        error = "legacy sparse exchange GPU upload failed: " + error;
        return false;
    }
    return true;
}

void context_destroy_mfem(Context &ctx)
{
    relaxation::destroy_exchange_mass_preconditioner_cache(ctx);
    if (ctx.poisson_demag.gpu_demag_mode == FULLMAG_FEM_GPU_DEMAG_DEVICE_HYPRE_FEM_BEM) {
        gpu_demag_fem_bem_destroy(ctx);
    }
    context_destroy_demag_fem_bem(ctx);
    context_destroy_poisson(ctx);
    destroy_dmi_workspace(ctx);

    delete static_cast<mfem::Coefficient *>(ctx.mfem_context.a_coeff);
    delete static_cast<mfem::Coefficient *>(ctx.mfem_context.ms_coeff);
    delete static_cast<mfem::Vector *>(ctx.exchange.mfem.out_vec);
    delete static_cast<mfem::Vector *>(ctx.exchange.mfem.tmp_vec);
    delete static_cast<mfem::Vector *>(ctx.exchange.mfem.inv_lumped_mass);
    delete static_cast<mfem::Vector *>(ctx.exchange.mfem.mass_lumped);
    delete static_cast<mfem::Vector *>(ctx.exchange.mfem.mass_ones);
    delete static_cast<mfem::CGSolver *>(ctx.exchange.mfem.consistent_mass_solver);
    delete static_cast<mfem::GSSmoother *>(ctx.exchange.mfem.consistent_mass_preconditioner);
    delete static_cast<mfem::SparseMatrix *>(ctx.exchange.mfem.consistent_mass_matrix);
    delete static_cast<mfem::Vector *>(ctx.exchange.mfem.periodic_mass_residual);
    delete static_cast<mfem::Vector *>(ctx.exchange.mfem.periodic_mass_solution);
    delete static_cast<mfem::Vector *>(ctx.exchange.mfem.periodic_mass_rhs);
    delete static_cast<mfem::CGSolver *>(ctx.exchange.mfem.periodic_mass_solver);
    delete static_cast<mfem::GSSmoother *>(ctx.exchange.mfem.periodic_mass_preconditioner);
    delete static_cast<mfem::SparseMatrix *>(ctx.exchange.mfem.periodic_mass_matrix);
    delete static_cast<mfem::BilinearForm *>(ctx.exchange.mfem.mass_form);
    delete static_cast<mfem::BilinearForm *>(ctx.exchange.mfem.exchange_form);
    delete static_cast<mfem::GridFunction *>(ctx.mfem_context.gf_ms);
    delete static_cast<mfem::GridFunction *>(ctx.mfem_context.gf_a);
    delete static_cast<mfem::GridFunction *>(ctx.mfem_context.gf_mz);
    delete static_cast<mfem::GridFunction *>(ctx.mfem_context.gf_my);
    delete static_cast<mfem::GridFunction *>(ctx.mfem_context.gf_mx);
    delete static_cast<mfem::Vector *>(ctx.mfem_context.true_mz);
    delete static_cast<mfem::Vector *>(ctx.mfem_context.true_my);
    delete static_cast<mfem::Vector *>(ctx.mfem_context.true_mx);
    delete static_cast<mfem::FiniteElementSpace *>(ctx.mfem_context.fes);
    delete static_cast<mfem::FiniteElementCollection *>(ctx.mfem_context.fec);
    delete static_cast<mfem::Mesh *>(ctx.mfem_context.mesh);
    // Preserve the process-global Device virtual singleton and clear only this
    // context's non-owning view so subsequent contexts retain the MFEM environment.
    ctx.mfem_context.device = nullptr;
    ctx.exchange.mfem.mass_form = nullptr;
    ctx.exchange.mfem.exchange_form = nullptr;
    ctx.mfem_context.a_coeff = nullptr;
    ctx.mfem_context.ms_coeff = nullptr;
    ctx.exchange.mfem.out_vec = nullptr;
    ctx.exchange.mfem.tmp_vec = nullptr;
    ctx.exchange.mfem.inv_lumped_mass = nullptr;
    ctx.exchange.mfem.mass_lumped = nullptr;
    ctx.exchange.mfem.mass_ones = nullptr;
    ctx.exchange.mfem.consistent_mass_preconditioner = nullptr;
    ctx.exchange.mfem.consistent_mass_solver = nullptr;
    ctx.exchange.mfem.consistent_mass_matrix = nullptr;
    ctx.exchange.mfem.periodic_mass_matrix = nullptr;
    ctx.exchange.mfem.periodic_mass_preconditioner = nullptr;
    ctx.exchange.mfem.periodic_mass_solver = nullptr;
    ctx.exchange.mfem.periodic_mass_rhs = nullptr;
    ctx.exchange.mfem.periodic_mass_solution = nullptr;
    ctx.exchange.mfem.periodic_mass_residual = nullptr;
    ctx.exchange.mfem.consistent_mass_solver_applies = 0;
    ctx.exchange.mfem.periodic_mass_solver_applies = 0;
    ctx.exchange.mfem.periodic_mass_setup_count = 0;
    ctx.exchange.mfem.operator_lifecycle = {};
    ctx.mfem_context.gf_ms = nullptr;
    ctx.mfem_context.gf_a = nullptr;
    ctx.mfem_context.gf_mz = nullptr;
    ctx.mfem_context.gf_my = nullptr;
    ctx.mfem_context.gf_mx = nullptr;
    ctx.mfem_context.true_mz = nullptr;
    ctx.mfem_context.true_my = nullptr;
    ctx.mfem_context.true_mx = nullptr;
    ctx.mfem_context.fes = nullptr;
    ctx.mfem_context.fec = nullptr;
    ctx.mfem_context.mesh = nullptr;
    ctx.mfem_context.selected_device_index = -1;
    ctx.mfem_context.marker_maps = {};
    ctx.mfem_context.ready = false;
    ctx.exchange.mfem.ready = false;
    ctx.gpu_state.legacy_exchange.legacy_sparse_metadata_ready = false;
    ctx.gpu_state.legacy_exchange.legacy_sparse_rows = 0;
    ctx.gpu_state.legacy_exchange.legacy_sparse_cols = 0;
    ctx.gpu_state.legacy_exchange.legacy_sparse_nnz = 0;
    ctx.gpu_state.legacy_exchange.lumped_mass_ready = false;

#if FULLMAG_HAS_CUDA_RUNTIME
    if (ctx.gpu_state.cuda.io_stream != nullptr) {
        cudaStreamSynchronize(reinterpret_cast<cudaStream_t>(ctx.gpu_state.cuda.io_stream));
    }
    ctx.gpu_state.cuda.snapshot_pool.reset();
    if (ctx.gpu_state.cuda.compute_stream != nullptr) {
        cudaStreamDestroy(reinterpret_cast<cudaStream_t>(ctx.gpu_state.cuda.compute_stream));
        ctx.gpu_state.cuda.compute_stream = nullptr;
    }
    if (ctx.gpu_state.cuda.io_stream != nullptr) {
        cudaStreamDestroy(reinterpret_cast<cudaStream_t>(ctx.gpu_state.cuda.io_stream));
        ctx.gpu_state.cuda.io_stream = nullptr;
    }
    if (ctx.gpu_state.cuda.compute_event != nullptr) {
        cudaEventDestroy(reinterpret_cast<cudaEvent_t>(ctx.gpu_state.cuda.compute_event));
        ctx.gpu_state.cuda.compute_event = nullptr;
    }
#endif
}
#endif

} // namespace fullmag::fem
