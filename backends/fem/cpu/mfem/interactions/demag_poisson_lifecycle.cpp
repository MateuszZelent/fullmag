/*
 * Poisson demag lifecycle source contract.
 *
 * This source owns Poisson-demag MFEM resource construction and teardown,
 * including potential spaces, scalar operators, boundary policy setup, and
 * workspace allocation. It does not assemble per-step RHS, solve Poisson, recover fields, compute energy, or publish telemetry.
 */

#include "cpu/mfem/interactions/demag_poisson_lifecycle.hpp"
#include "cpu/mfem/interactions/curved_poisson.hpp"

#include "context.hpp"
#include "cpu/mfem/interactions/demag_poisson_boundary.hpp"
#include "cpu/mfem/interactions/demag_poisson_error_bound.hpp"
#include "cpu/mfem/interactions/demag_poisson_hypre.hpp"
#include "cpu/mfem/interactions/demag_poisson_periodic.hpp"
#include "cpu/mfem/interactions/demag_poisson_tie.hpp"
#include "cpu/mfem/interactions/demag_poisson_recovery.hpp"
#include "cpu/mfem/interactions/demag_poisson_rhs.hpp"
#include "cpu/mfem/runtime/mfem_device.hpp"
#include "fem_common.hpp"
#include "fem_memory_trace.hpp"
#include "gpu/cuda/demag_poisson/poisson.hpp"

#if FULLMAG_HAS_MFEM_STACK
#include <mfem.hpp>
#endif

#include <cstdint>
#include <cstdio>
#include <stdexcept>
#include <string>
#include <utility>

namespace fullmag::fem {

#if FULLMAG_HAS_MFEM_STACK
namespace {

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

class PoissonSetupAttempt final {
public:
    explicit PoissonSetupAttempt(Context &ctx) : ctx_(ctx) {}

    ~PoissonSetupAttempt()
    {
        if (!committed_) {
            ++ctx_.poisson_demag.operator_lifecycle.failed_setup_count;
        }
    }

    void commit() noexcept { committed_ = true; }

private:
    Context &ctx_;
    bool committed_ = false;
};

// A0 has one reader: initialize_demag_poisson_boundary_operator, which copies
// it into poisson_bc_op. Everything after that (the periodic reduction, the
// GPU operator fingerprint, Hypre, and cuDSS) reads poisson_bc_op or the
// periodic matrix built from it, so on the device-Hypre GPU lane A0 goes here,
// before the GPU operator build and the solver setup, and stays out of their
// memory peaks. Other lanes keep A0.
void release_stiffness_on_device_hypre_lane(Context &ctx)
{
    auto &poisson = ctx.poisson_demag;
    if (poisson.gpu_demag_mode != FULLMAG_FEM_GPU_DEMAG_DEVICE_HYPRE_POISSON ||
        poisson.poisson_bc_op == nullptr ||
        poisson.poisson_bilinear == nullptr) {
        return;
    }
    auto *stiffness_form = static_cast<mfem::BilinearForm *>(poisson.poisson_bilinear);
    const mfem::SparseMatrix &stiffness = stiffness_form->SpMat();
    const uint64_t released_bytes =
        (static_cast<uint64_t>(stiffness.Height()) + 1u) * sizeof(int) +
        static_cast<uint64_t>(stiffness.NumNonZeroElems()) * (sizeof(int) + sizeof(double));
    delete stiffness_form;
    poisson.poisson_bilinear = nullptr;
    fem_memory_trace_phase("poisson:stiffness_matrix_released");
    fem_memory_trace_stat("poisson:stiffness_matrix_released", "released_bytes", released_bytes);
}

bool poisson_resources_present(const Context &ctx)
{
    const auto &poisson = ctx.poisson_demag;
    return poisson.ready ||
        poisson.potential_fec != nullptr ||
        poisson.potential_fes != nullptr ||
        poisson.gf_potential != nullptr ||
        poisson.poisson_bilinear != nullptr ||
        poisson.poisson_bc_op != nullptr ||
        poisson.rhs_workspace != nullptr ||
        poisson.solution_vec != nullptr ||
        poisson.recovery_workspace != nullptr ||
        poisson.periodic_workspace != nullptr ||
        poisson.tie_matrix != nullptr ||
        poisson.tie_workspace != nullptr ||
        poisson.hypre_workspace != nullptr ||
        poisson.gpu_workspace != nullptr;
}

} // namespace

bool context_initialize_poisson(Context &ctx, std::string &error)
{
    const bool had_previous_resources = poisson_resources_present(ctx);
    const auto previous_solver_kind = ctx.demag.solver.solver;
    const auto previous_preconditioner_kind = ctx.demag.solver.preconditioner;
    PoissonDemagRuntimeState previous_poisson;
    if (had_previous_resources) {
        previous_poisson = std::move(ctx.poisson_demag);
        ctx.poisson_demag = {};
        ctx.poisson_demag.boundary_marker = previous_poisson.boundary_marker;
        ctx.poisson_demag.robin_beta_mode = previous_poisson.robin_beta_mode;
        ctx.poisson_demag.robin_beta_factor = previous_poisson.robin_beta_factor;
        ctx.poisson_demag.gpu_demag_mode = previous_poisson.gpu_demag_mode;
    }
    PoissonSetupAttempt setup_attempt(ctx);
    const auto rollback_setup = [&]() {
        context_destroy_poisson(ctx);
        if (had_previous_resources) {
            ctx.poisson_demag = std::move(previous_poisson);
        }
    };
    try {
        debug_checkpoint("context_initialize_poisson:enter");
        auto *mesh = static_cast<mfem::Mesh *>(ctx.mfem_context.mesh);
        if (mesh == nullptr) {
            error = "MFEM mesh is null — cannot initialize Poisson demag";
            rollback_setup();
            return false;
        }

        // The potential order is independent of magnetization. On meshes made only from
        // MFEM elements with quadratic H1 support, both open-boundary and
        // periodic Poisson demag use an independent quadratic scalar-potential
        // space (with periodic vertex/edge/face DOF equivalence classes) so
        // edge DOFs resolve thin-film surface charge and sharp-rim demag.
        // MFEM's H1 pyramid basis currently aborts for order > 1, and scalar
        // potential tie reduction remains node-class P1.
        bool has_pyramid = false;
        for (int element = 0; element < mesh->GetNE(); ++element) {
            if (mesh->GetElementBaseGeometry(element) == mfem::Geometry::PYRAMID) {
                has_pyramid = true;
                break;
            }
        }
        const bool tie_reduction =
            demag_scalar_potential_tie_reduction_requested(ctx);
        const int potential_order =
            tie_reduction || has_pyramid ? 1 : 2;
        auto *potential_fec = new mfem::H1_FECollection(
            potential_order,
            mesh->Dimension());
        ctx.poisson_demag.potential_fec = potential_fec;
        auto *potential_fes = new mfem::FiniteElementSpace(mesh, potential_fec);
        ctx.poisson_demag.potential_fes = potential_fes;

        auto *poisson_bilinear = new mfem::BilinearForm(potential_fes);
        ctx.poisson_demag.poisson_bilinear = poisson_bilinear;
        poisson_bilinear->AddDomainIntegrator(poisson_diffusion_integrator(*mesh));
        poisson_bilinear->Assemble();
        poisson_bilinear->Finalize();
        fem_memory_trace_phase("poisson:potential_matrix_assembled");
        fem_memory_trace_stat(
            "poisson:potential_matrix_assembled",
            "potential_order",
            static_cast<uint64_t>(potential_order));
        fem_memory_trace_stat(
            "poisson:potential_matrix_assembled",
            "potential_rows",
            static_cast<uint64_t>(potential_fes->GetTrueVSize()));
        fem_memory_trace_stat(
            "poisson:potential_matrix_assembled",
            "potential_matrix_nnz",
            static_cast<uint64_t>(poisson_bilinear->SpMat().NumNonZeroElems()));

        const bool use_device = mfem::Device::IsEnabled();
        auto *gf_potential = new mfem::GridFunction(potential_fes);
        ctx.poisson_demag.gf_potential = gf_potential;
        gf_potential->UseDevice(use_device);
        *gf_potential = 0.0;

        ctx.poisson_demag.potential_order = potential_order;
        ctx.poisson_demag.potential_true_dof_count =
            static_cast<uint64_t>(potential_fes->GetTrueVSize());

        if (!initialize_demag_periodic_potential_classes(
                ctx,
                *mesh,
                *potential_fes,
                error)) {
            rollback_setup();
            return false;
        }

        if (!ctx.mesh.geometry_edges.empty() && !mapped_airbox_boundary_is_complete(ctx)) {
            error = "Mapped Poisson requires P2 on every cell and one complete exterior marker. "
                    "fallback=none";
            rollback_setup();
            return false;
        }
        if (!initialize_demag_poisson_boundary_operator(
                ctx,
                *mesh,
                *potential_fes,
                *poisson_bilinear,
                error)) {
            rollback_setup();
            return false;
        }
        fem_memory_trace_phase("poisson:boundary_operator_ready");
        release_stiffness_on_device_hypre_lane(ctx);

        if (!initialize_demag_periodic_poisson_reduction(ctx, error)) {
            rollback_setup();
            return false;
        }
        if (!initialize_demag_tie_poisson_reduction(ctx, error)) {
            rollback_setup();
            return false;
        }

        if (!initialize_demag_poisson_rhs_workspace(ctx, *potential_fes, error)) {
            rollback_setup();
            return false;
        }
        ctx.poisson_demag.solution_vec =
            new mfem::Vector(potential_fes->GetTrueVSize());
        if (!initialize_demag_poisson_recovery_workspace(
                ctx,
                *potential_fes,
                error)) {
            rollback_setup();
            return false;
        }

        ctx.poisson_demag.operator_lifecycle.active_key =
            make_poisson_operator_dependency_key(ctx, *mesh, use_device);
        ctx.poisson_demag.operator_lifecycle.setup_count += 1u;
        ctx.poisson_demag.operator_lifecycle.setup_complete = true;
        ctx.poisson_demag.ready = true;
        setup_attempt.commit();
        if (had_previous_resources) {
            PoissonDemagRuntimeState committed_poisson =
                std::move(ctx.poisson_demag);
            const auto requested_solver_kind = ctx.demag.solver.solver;
            const auto requested_preconditioner_kind =
                ctx.demag.solver.preconditioner;
            ctx.poisson_demag = std::move(previous_poisson);
            ctx.demag.solver.solver = previous_solver_kind;
            ctx.demag.solver.preconditioner = previous_preconditioner_kind;
            context_destroy_poisson(ctx);
            ctx.demag.solver.solver = requested_solver_kind;
            ctx.demag.solver.preconditioner = requested_preconditioner_kind;
            ctx.poisson_demag = std::move(committed_poisson);
        }
        debug_checkpoint("context_initialize_poisson:done");
        return true;
    } catch (const std::exception &ex) {
        error = std::string("Poisson demag initialization failed: ") + ex.what();
    } catch (...) {
        error = "Poisson demag initialization failed with an unknown error";
    }
    rollback_setup();
    return false;
}

void context_destroy_poisson(Context &ctx)
{
    gpu_demag_poisson_destroy(ctx);
    destroy_demag_poisson_hypre_workspace(ctx);

    delete static_cast<mfem::SparseMatrix *>(ctx.poisson_demag.poisson_bc_op);
    ctx.poisson_demag.poisson_bc_op = nullptr;
    delete static_cast<mfem::BilinearForm *>(ctx.poisson_demag.robin_boundary_mass);
    ctx.poisson_demag.robin_boundary_mass = nullptr;
    destroy_demag_periodic_poisson_reduction(ctx);
    destroy_demag_tie_poisson_reduction(ctx);
    destroy_demag_poisson_rhs_workspace(ctx);
    delete static_cast<mfem::Vector *>(ctx.poisson_demag.solution_vec);
    ctx.poisson_demag.solution_vec = nullptr;
    destroy_demag_poisson_recovery_workspace(ctx);
    delete static_cast<mfem::GridFunction *>(ctx.poisson_demag.gf_potential);
    delete static_cast<mfem::BilinearForm *>(ctx.poisson_demag.poisson_bilinear);
    delete static_cast<mfem::FiniteElementSpace *>(ctx.poisson_demag.potential_fes);
    delete static_cast<mfem::FiniteElementCollection *>(ctx.poisson_demag.potential_fec);
    ctx.poisson_demag.gf_potential = nullptr;
    ctx.poisson_demag.poisson_bilinear = nullptr;
    ctx.poisson_demag.potential_fes = nullptr;
    ctx.poisson_demag.potential_fec = nullptr;
    ctx.poisson_demag.potential_order = 0;
    ctx.poisson_demag.potential_true_dof_count = 0;
    ctx.poisson_demag.last_variational_energy_joules = 0.0;
    ctx.poisson_demag.last_recovered_field_energy_joules = 0.0;
    ctx.poisson_demag.ess_tdof_list.clear();
    ctx.poisson_demag.ready = false;
    ctx.poisson_demag.operator_lifecycle = {};
    ctx.poisson_demag.rhs_transfer = {};
    ctx.poisson_demag.recovery_transfer = {};
    ctx.poisson_demag.cpu_transfer_setup_rss_baseline_bytes = 0;
    ctx.poisson_demag.cpu_transfer_test_fail_after_finalized_matrices = 0;
    ctx.poisson_demag.cpu_transfer_test_finalized_matrices = 0;
    ctx.poisson_demag.cpu_transfer_test_peak_live_matrices = 0;
}
#endif

} // namespace fullmag::fem
