/*
 * Native RK transaction fault-injection and telemetry contract.
 *
 * The larger explicit-RK contract executes the production failpoints. This
 * target keeps the transaction-owned inventory and the profile-on/off
 * rollback assertions independent, so a future refactor cannot silently
 * remove the test from the native contract recipe.
 */

#include "context.hpp"
#include "cpu/mfem/integrators/rk_step_transaction.hpp"

#include <cstdio>
#include <cstdlib>
#include <filesystem>
#include <fstream>
#include <sstream>
#include <string>
#include <vector>

namespace {

void check(bool condition, const char *message)
{
    if (!condition) {
        std::fprintf(stderr, "FAIL: %s\n", message);
        std::exit(1);
    }
}

std::string read_text_file(const std::filesystem::path &path)
{
    std::ifstream input(path);
    check(input.good(), "transaction contract source file must be readable");
    std::ostringstream contents;
    contents << input.rdbuf();
    return contents.str();
}

std::filesystem::path fem_source_root()
{
    const std::filesystem::path this_file(__FILE__);
    if (this_file.is_absolute()) {
        return this_file.parent_path().parent_path();
    }
    return std::filesystem::current_path() / this_file.parent_path().parent_path();
}

void initialize_transaction_context(
    fullmag::fem::Context &ctx,
    bool profile_enabled)
{
    ctx.mesh.n_nodes = 2;
    ctx.state.m_xyz = {1.0, 2.0, 3.0, 4.0, 5.0, 6.0};
    ctx.exchange.h_xyz = {7.0, 8.0, 9.0};
    ctx.demag.h_xyz = {10.0, 11.0, 12.0};
    ctx.demag.h_visual_xyz = {13.0, 14.0, 15.0};
    ctx.demag.cached_xyz = {16.0, 17.0, 18.0};
    ctx.effective_field.h_xyz = {19.0, 20.0, 21.0};
    ctx.effective_field.h_visual_xyz = {22.0, 23.0, 24.0};
    ctx.anisotropy.h_uniaxial_xyz = {25.0, 26.0, 27.0};
    ctx.dmi.h_interfacial_xyz = {28.0, 29.0, 30.0};
    ctx.oersted.h_xyz = {31.0, 32.0, 33.0};
    ctx.thermal_brown.h_xyz = {34.0, 35.0, 36.0};
    ctx.stepper.workspace.k[0] = {37.0, 38.0, 39.0};
    ctx.stepper.workspace.fsal_valid = true;
    ctx.gpu_state.rk_phase_timings.override_configured = true;
    ctx.gpu_state.rk_phase_timings.override_enabled = profile_enabled;
    // An unallocated GPU lane makes this contract deterministic on a host
    // without CUDA while still exercising the common transaction owner.
    ctx.gpu_state.device.lifecycle.allocated = false;
    fullmag::fem::rk_step_transaction_prepare_workspace(ctx);
    ctx.stepper.transaction_telemetry = {};
}

void source_inventory_covers_every_production_failure_boundary()
{
    const auto root = fem_source_root();
    const std::string step = read_text_file(
        root / "cpu" / "mfem" / "integrators" / "rk_explicit_step.cpp");
    const std::string backend = read_text_file(
        root / "cpu" / "mfem" / "runtime" / "backend_step.cpp");
    const std::string transaction = read_text_file(
        root / "cpu" / "mfem" / "integrators" / "rk_step_transaction.cpp");
    const std::string runtime_state = read_text_file(
        root / "cpu" / "mfem" / "integrators" / "rk_stepper_workspace.hpp");

    for (const char *field : {
             "AfterCandidateMagnetization",
             "DuringFinalFieldRefresh",
             "DuringFinalStatistics",
         }) {
        check(
            runtime_state.find(field) != std::string::npos,
            "failure-injection enum must expose every production boundary");
    }
    check(
        step.find("RkStepFailurePoint::AfterCandidateMagnetization") !=
            std::string::npos,
        "candidate-magnetization failure boundary must be executable");
    check(
        step.find("RkStepFailurePoint::DuringFinalFieldRefresh") !=
            std::string::npos,
        "final-field failure boundary must be executable");
    check(
        backend.find("RkStepFailurePoint::DuringFinalStatistics") !=
            std::string::npos,
        "final-statistics failure boundary must be executable");
    for (const char *field : {
             "step_transaction_host_snapshot_payload_bytes",
             "step_transaction_host_restore_payload_bytes",
             "step_transaction_rollback_count",
             "step_transaction_commit_count",
             "step_transaction_host_capture_wall_time_ns",
             "step_transaction_host_restore_wall_time_ns",
             "step_transaction_cpu_snapshot_allocation_count",
             "step_transaction_peak_rss_bytes",
         }) {
        check(
            runtime_state.find(field) != std::string::npos &&
                transaction.find(field) != std::string::npos,
            "transaction telemetry field must have a runtime owner and publication update");
    }
    check(
        transaction.find("add_payload_bytes") != std::string::npos &&
            transaction.find("std::numeric_limits<uint64_t>::max()") !=
                std::string::npos,
        "transaction byte accounting must use saturating addition");
    check(
        runtime_state.find("transaction_journal") != std::string::npos &&
            transaction.find("prepare_for_begin") != std::string::npos,
        "RK transaction storage must be workspace-owned and recaptured in place");
}

void rollback_restores_transaction_owned_state_without_payload_copy()
{
    fullmag::fem::Context ctx;
    initialize_transaction_context(ctx, true);
    const auto m_before = ctx.state.m_xyz;
    const auto demag_before = ctx.demag.h_xyz;
    const auto effective_before = ctx.effective_field.h_xyz;
    ctx.stepper.workspace.m_candidate.assign(ctx.state.m_xyz.size(), -1.0);
    std::string error;
    fullmag::fem::RkStepTransaction transaction(ctx);
    check(transaction.begin(error), error.c_str());

    ctx.state.m_xyz.swap(ctx.stepper.workspace.m_candidate);
    ctx.state.step_count += 1u;
    ctx.demag.h_xyz.assign(ctx.demag.h_xyz.size(), -2.0);
    ctx.effective_field.h_xyz.assign(ctx.effective_field.h_xyz.size(), -3.0);
    ctx.stepper.workspace.k[0].assign(ctx.stepper.workspace.k[0].size(), -4.0);
    check(transaction.rollback(error), error.c_str());

    check(ctx.state.m_xyz == m_before, "transaction rollback restores magnetization bitwise");
    check(ctx.demag.h_xyz == demag_before, "transaction rollback restores demag field bitwise");
    check(
        ctx.effective_field.h_xyz == effective_before,
        "transaction rollback restores effective field bitwise");
    check(!ctx.stepper.workspace.fsal_valid, "transaction rollback invalidates FSAL without copying k0");
    check(
        ctx.stepper.transaction_telemetry.step_transaction_begin_count == 1u &&
            ctx.stepper.transaction_telemetry.step_transaction_rollback_count == 1u &&
            ctx.stepper.transaction_telemetry.step_transaction_commit_count == 0u,
        "profiled rollback must publish one begin and one rollback");
    check(
        ctx.stepper.transaction_telemetry.step_transaction_host_snapshot_payload_bytes == 0u &&
            ctx.stepper.transaction_telemetry.step_transaction_host_restore_payload_bytes ==
                ctx.stepper.transaction_telemetry.step_transaction_host_snapshot_payload_bytes,
        "profiled CPU rollback must report zero copied host payload bytes");
    check(
        ctx.stepper.transaction_telemetry
                .step_transaction_cpu_snapshot_allocation_count == 0u,
        "prepared CPU transaction must allocate zero snapshot buffers per step");
    check(
        ctx.stepper.transaction_telemetry.step_transaction_peak_rss_bytes > 0u,
        "profiled CPU transaction must publish process peak RSS");
}

void profiler_off_does_not_allocate_or_count_transaction_telemetry()
{
    fullmag::fem::Context ctx;
    initialize_transaction_context(ctx, false);
    std::string error;
    fullmag::fem::RkStepTransaction transaction(ctx);
    check(transaction.begin(error), error.c_str());
    check(transaction.rollback(error), error.c_str());
    const auto &telemetry = ctx.stepper.transaction_telemetry;
    check(telemetry.step_transaction_begin_count == 0u, "profiler-off must not count captures");
    check(telemetry.step_transaction_rollback_count == 0u, "profiler-off must not count rollbacks");
    check(telemetry.step_transaction_host_snapshot_payload_bytes == 0u,
          "profiler-off must not calculate host capture bytes");
    check(telemetry.step_transaction_host_restore_payload_bytes == 0u,
          "profiler-off must not calculate host restore bytes");
}

void cpu_field_generations_keep_their_own_cache_metadata()
{
    fullmag::fem::Context ctx;
    initialize_transaction_context(ctx, true);
    ctx.zeeman.h_drive_xyz = {1.0, 2.0, 3.0};
    ctx.zeeman.h_drive_materialized = true;
    ctx.zeeman.last_materialized_revision = 7;
    ctx.zeeman.last_materialized_stage_start_time_s = 1.0e-12;
    ctx.thermal_brown.xi_xyz = {4.0, 5.0, 6.0};
    ctx.thermal_brown.raw_draw_valid = true;
    ctx.thermal_brown.accepted_interval_index = 0;
    ctx.oersted.has_explicit_field = true;
    ctx.demag.cache_valid = true;
    ctx.demag.last_refresh_time = ctx.state.current_time;
    ctx.demag.field_refresh.has_demag_interval_s = 1;
    ctx.demag.field_refresh.demag_interval_s = 1.0e-12;
    const auto *held = ctx.demag.cached_xyz.data();
    const auto *prescribed = ctx.oersted.h_xyz.data();
    std::string error;
    fullmag::fem::RkStepTransaction transaction(ctx);
    check(transaction.begin(error), error.c_str());
    check(!ctx.zeeman.h_drive_materialized && !ctx.thermal_brown.raw_draw_valid,
          "scratch fields cannot inherit validity from published buffers");
    check(ctx.oersted.h_xyz.data() == prescribed && ctx.demag.cached_xyz.data() == held,
          "read-only fields must remain available without copies");
    ctx.zeeman.h_drive_xyz.assign(3, -1.0);
    ctx.zeeman.last_materialized_revision = 8;
    ctx.zeeman.last_materialized_stage_start_time_s = 2.0e-12;
    ctx.thermal_brown.xi_xyz.assign(3, -2.0);
    fullmag::fem::RkAttemptCacheSnapshot retry(ctx);
    retry.restore_preserving_attempt_counters();
    check(ctx.demag.cache_valid && ctx.demag.cached_xyz.data() == held,
          "an adaptive retry must keep the prescribed frozen demag interval");
    check(transaction.rollback(error), error.c_str());
    check(ctx.zeeman.h_drive_materialized && ctx.zeeman.h_drive_xyz[0] == 1.0 &&
              ctx.zeeman.last_materialized_revision == 7 &&
              ctx.zeeman.last_materialized_stage_start_time_s == 1.0e-12 &&
              ctx.thermal_brown.raw_draw_valid && ctx.thermal_brown.xi_xyz[0] == 4.0,
          "rollback must recover the cache keys and their matching fields");

    ctx.oersted.has_explicit_field = false;
    ctx.oersted.has_scaled_basis_field = true;
    ctx.oersted.materialized_valid = true;
    ctx.oersted.materialized_scale = 3.0;
    ctx.oersted.materialized_time_s = 4.0e-12;
    fullmag::fem::RkStepTransaction scaled(ctx);
    check(scaled.begin(error), error.c_str());
    check(!ctx.oersted.materialized_valid, "scaled Oersted scratch starts invalid");
    ctx.oersted.materialized_scale = 1.0;
    ctx.oersted.materialized_time_s = 0.0;
    check(scaled.rollback(error), error.c_str());
    check(ctx.oersted.materialized_valid && ctx.oersted.materialized_scale == 3.0 &&
              ctx.oersted.materialized_time_s == 4.0e-12 && ctx.oersted.h_xyz[0] == 31.0,
          "rollback must recover the Oersted scale, clock and field");
}

void repeated_transactions_reuse_workspace_journal()
{
    fullmag::fem::Context ctx;
    initialize_transaction_context(ctx, true);
    std::string error;
    auto *journal = ctx.stepper.workspace.transaction_journal.get();
    check(journal != nullptr, "context setup must prepare a workspace journal");

    constexpr uint64_t repetition_count = 32u;
    for (uint64_t repetition = 0; repetition < repetition_count; ++repetition) {
        fullmag::fem::RkStepTransaction transaction(ctx);
        check(transaction.begin(error), error.c_str());
        check(
            ctx.stepper.workspace.transaction_journal.get() == journal,
            "repeated transactions must reuse the workspace journal allocation");
        check(transaction.rollback(error), error.c_str());
    }
    check(
        ctx.stepper.transaction_telemetry.step_transaction_begin_count == repetition_count &&
            ctx.stepper.transaction_telemetry.step_transaction_rollback_count == repetition_count,
        "repeated profiled transactions must preserve begin/rollback accounting");
    check(
        ctx.stepper.transaction_telemetry
                .step_transaction_cpu_snapshot_allocation_count == 0u,
        "repeated prepared transactions must allocate zero CPU snapshot buffers");
    check(
        ctx.stepper.transaction_telemetry.step_transaction_host_snapshot_payload_bytes == 0u &&
            ctx.stepper.transaction_telemetry.step_transaction_host_restore_payload_bytes == 0u,
        "repeated CPU transactions must copy zero snapshot payload bytes");
    check(
        ctx.stepper.transaction_telemetry.step_transaction_peak_rss_bytes > 0u,
        "repeated profiled transactions must publish peak RSS");
}

} // namespace

int main()
{
    source_inventory_covers_every_production_failure_boundary();
    rollback_restores_transaction_owned_state_without_payload_copy();
    profiler_off_does_not_allocate_or_count_transaction_telemetry();
    cpu_field_generations_keep_their_own_cache_metadata();
    repeated_transactions_reuse_workspace_journal();
    return 0;
}
