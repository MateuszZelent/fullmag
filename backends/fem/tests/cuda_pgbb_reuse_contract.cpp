/* Host policy contract for the device-resident PGBB accepted-field cache. */
#include "context.hpp"
#include "gpu/cuda/relaxation/pgbb.hpp"
#include "gpu/cuda/relaxation/relaxation_state.hpp"
#include "gpu/cuda/state/gpu_state.hpp"

#include <cstdio>
#include <cstdlib>
#include <string>

namespace {
void check(bool condition, const char *message)
{
    if (!condition) {
        std::fprintf(stderr, "FAIL: %s\n", message);
        std::exit(1);
    }
}

void exact_one_use_identity()
{
    using namespace fullmag::fem;
    FemGpuPgbbFieldKey key{};
    for (size_t i = 0; i < key.values.size(); ++i) {
        key.values[i] = i + 1;
    }
    FemGpuPgbbFieldToken token{true, key};
    check(gpu_relax_consume_pgbb_field(token, key, true), "same endpoint reuses field");
    check(!gpu_relax_consume_pgbb_field(token, key, true), "token cannot be replayed");
    for (size_t i = 0; i < key.values.size(); ++i) {
        auto different = key;
        different.values[i] ^= 1;
        token = {true, key};
        check(!gpu_relax_consume_pgbb_field(token, different, true),
              "every provenance component must match exactly");
        check(!token.valid, "mismatch consumes the stale token");
    }
    token = {true, key};
    check(!gpu_relax_consume_pgbb_field(token, key, false), "unsupported source stays fresh");
}

void upload_and_generation_invalidation()
{
    using namespace fullmag::fem;
    FemGpuState state{};
    state.relaxation.pgbb_accepted_field.valid = true;
    state.relaxation.accepted_evaluation.valid = true;
    const auto generation = state.relaxation.state_generation;
    gpu_relax_note_external_state_change(state.relaxation);
    check(state.relaxation.state_generation == generation + 1, "external mutation advances generation");
    check(!state.relaxation.pgbb_accepted_field.valid &&
          !state.relaxation.accepted_evaluation.valid, "mutation invalidates both minimizers");

    // Invalid arguments must fence reuse even if an upload fails after a
    // partial copy. No device allocation or CUDA runtime is needed here.
    state.relaxation.pgbb_accepted_field.valid = true;
    state.lifecycle.allocated = true;
    state.lifecycle.dof_len = 3;
    TransferAudit audit{};
    std::string reason;
    check(!gpu_state_upload_magnetization_aos(state, nullptr, 3, audit, reason),
          "invalid upload is rejected");
    check(!state.relaxation.pgbb_accepted_field.valid, "failed upload fences accepted field");
}

#if FULLMAG_HAS_MFEM_STACK
void physical_policy_and_source_identity()
{
    using namespace fullmag::fem;
    Context ctx{};
    ctx.demag.enabled = true;
    ctx.poisson_demag.gpu_demag_mode = FULLMAG_FEM_GPU_DEMAG_DEVICE_HYPRE_POISSON;
    ctx.demag.solver.relative_tolerance = 1e-12;
    FemGpuPgbbFieldKey baseline{}, actual{};
    check(gpu_relax_pgbb_field_reuse_key(ctx, baseline), "static Poisson operator is eligible");
    ctx.stage_completion.relax_torque_confirmation_count = 1;
    check(!gpu_relax_pgbb_field_reuse_key(ctx, actual),
          "torque convergence confirmation must obtain a fresh field evaluation");
    ctx.stage_completion.relax_torque_confirmation_count = 0;
    check(gpu_relax_pgbb_field_reuse_key(ctx, actual) && baseline == actual,
          "unchanged accepted operator has equivalent exact key");
    const auto original_stop = ctx.stage_completion.relax_stop;
    ctx.stage_completion.relax_stop.has_torque_tolerance_apm = 1;
    ctx.stage_completion.relax_stop.torque_tolerance_apm = 1.0;
    check(gpu_relax_pgbb_field_reuse_key(ctx, actual) && !(baseline == actual),
          "changing convergence policy cannot reuse an old endpoint confirmation");
    ctx.stage_completion.relax_stop = original_stop;

    ctx.demag.solver.relative_tolerance *= 0.1;
    check(gpu_relax_pgbb_field_reuse_key(ctx, actual) && !(baseline == actual),
          "refined tolerance cannot masquerade as ordinary tolerance");
    ctx.demag.solver.relative_tolerance = 1e-12;
    ctx.zeeman.external_field_am[0] = 1.0;
    check(gpu_relax_pgbb_field_reuse_key(ctx, actual) && !(baseline == actual),
          "constant field values participate in identity");
    ctx.zeeman.external_field_am[0] = 0.0;
    ctx.demag.amg_policy.relax_type += 1;
    check(gpu_relax_pgbb_field_reuse_key(ctx, actual) && !(baseline == actual),
          "AMG policy participates in identity");
    ctx.demag.amg_policy.relax_type -= 1;
    ctx.state.current_time = 1.0;
    check(!gpu_relax_pgbb_field_reuse_key(ctx, actual), "nonzero source time stays fresh");
    ctx.state.current_time = 0.0;

    // Stationary GPU-supported interactions are eligible and participate in exact key identity.
    ctx.zeeman.regional_drives.emplace_back();
    ctx.zeeman.regional_drives.back().waveform.kind = FULLMAG_FEM_TIME_CONSTANT;
    ctx.zeeman.regional_drives.back().amplitude_b_t = 0.05;
    FemGpuPgbbFieldKey dc_drive_key{};
    check(gpu_relax_pgbb_field_reuse_key(ctx, dc_drive_key) && !(baseline == dc_drive_key),
          "static DC regional drive is eligible and changes provenance key");
    ctx.zeeman.regional_drives.back().waveform.kind = FULLMAG_FEM_TIME_SINUSOIDAL;
    check(!gpu_relax_pgbb_field_reuse_key(ctx, actual),
          "time-varying sinusoidal regional drive stays fresh");
    ctx.zeeman.regional_drives.clear();

    ctx.gpu_state.device.mesh_regions.has_periodic_reduced_nodes = true;
    check(gpu_relax_pgbb_field_reuse_key(ctx, actual) && !(baseline == actual),
          "periodic reduced mesh is eligible and changes provenance key");
    ctx.gpu_state.device.mesh_regions.has_periodic_reduced_nodes = false;

    ctx.anisotropy.uniaxial_enabled = true;
    ctx.anisotropy.uniaxial_Ku = 5.0e5;
    FemGpuPgbbFieldKey uniaxial_key{};
    check(gpu_relax_pgbb_field_reuse_key(ctx, uniaxial_key) && !(baseline == uniaxial_key),
          "uniaxial anisotropy is eligible and changes provenance key");
    ctx.anisotropy.uniaxial_Ku = 6.0e5;
    check(gpu_relax_pgbb_field_reuse_key(ctx, actual) && !(uniaxial_key == actual),
          "uniaxial Ku changes provenance key");
    ctx.anisotropy.uniaxial_enabled = false;
    ctx.anisotropy.uniaxial_Ku = 0.0;

    ctx.anisotropy.cubic_enabled = true;
    ctx.anisotropy.cubic_Kc1 = 4.8e4;
    check(gpu_relax_pgbb_field_reuse_key(ctx, actual) && !(baseline == actual),
          "cubic anisotropy is eligible and changes provenance key");
    ctx.anisotropy.cubic_enabled = false;
    ctx.anisotropy.cubic_Kc1 = 0.0;

    ctx.dmi.interfacial_enabled = true;
    ctx.dmi.interfacial_D = 1.5e-3;
    check(gpu_relax_pgbb_field_reuse_key(ctx, actual) && !(baseline == actual),
          "interfacial DMI is eligible and changes provenance key");
    ctx.dmi.interfacial_enabled = false;
    ctx.dmi.interfacial_D = 0.0;

    ctx.dmi.rotated_interfacial_enabled = true;
    ctx.dmi.rotated_interfacial_D = 1.0e-3;
    check(gpu_relax_pgbb_field_reuse_key(ctx, actual) && !(baseline == actual),
          "rotated interfacial DMI is eligible and changes provenance key");
    ctx.dmi.rotated_interfacial_enabled = false;
    ctx.dmi.rotated_interfacial_D = 0.0;

    ctx.dmi.bulk_enabled = true;
    ctx.dmi.bulk_D = 2.0e-3;
    check(gpu_relax_pgbb_field_reuse_key(ctx, actual) && !(baseline == actual),
          "bulk DMI is eligible and changes provenance key");
    ctx.dmi.bulk_enabled = false;
    ctx.dmi.bulk_D = 0.0;

    ctx.magnetoelastic.enabled = true;
    ctx.magnetoelastic.b1 = -7.0e6;
    ctx.magnetoelastic.strain_revision = 1u;
    FemGpuPgbbFieldKey mel_key{};
    check(gpu_relax_pgbb_field_reuse_key(ctx, mel_key) && !(baseline == mel_key),
          "magnetoelasticity is eligible and changes provenance key");
    ctx.magnetoelastic.strain_revision = 2u;
    check(gpu_relax_pgbb_field_reuse_key(ctx, actual) && !(mel_key == actual),
          "magnetoelastic strain_revision changes provenance key");
    ctx.magnetoelastic.enabled = false;
    ctx.magnetoelastic.b1 = 0.0;
    ctx.magnetoelastic.strain_revision = 0u;

    const uint8_t frozen_mask[2] = {1u, 0u};
    const double frozen_ref[6] = {0.0, 0.0, 1.0, 0.0, 0.0, 0.0};
    std::string frozen_error;
    check(ctx.frozen_spins.import_descriptor(frozen_mask, 2u, frozen_ref, 6u, 2u, 2u, "fp", frozen_error),
          "frozen spins descriptor import");
    check(gpu_relax_pgbb_field_reuse_key(ctx, actual) && !(baseline == actual),
          "frozen spins is eligible and changes provenance key");
    ctx.frozen_spins = {};

    ctx.oersted.has_cylinder = true;
    ctx.oersted.time_dep_kind = 0u;
    ctx.oersted.current = 0.25;
    check(gpu_relax_pgbb_field_reuse_key(ctx, actual) && !(baseline == actual),
          "static DC Oersted cylinder is eligible and changes provenance key");
    ctx.oersted.time_dep_kind = 1u;
    check(!gpu_relax_pgbb_field_reuse_key(ctx, actual),
          "time-varying Oersted cylinder stays fresh");
    ctx.oersted.has_cylinder = false;
    ctx.oersted.time_dep_kind = 0u;
    ctx.oersted.current = 0.0;

    ctx.poisson_demag.gpu_demag_mode = FULLMAG_FEM_GPU_DEMAG_DEVICE_HYPRE_FEM_BEM;
    check(gpu_relax_pgbb_field_reuse_key(ctx, actual) && !(baseline == actual),
          "GPU FEM/BEM demag is eligible and changes provenance key");
    ctx.poisson_demag.gpu_demag_mode = FULLMAG_FEM_GPU_DEMAG_DEVICE_HYPRE_POISSON;

    ctx.demag.enabled = false;
    check(gpu_relax_pgbb_field_reuse_key(ctx, actual) && !(baseline == actual),
          "demag-disabled static operator is eligible and changes provenance key");
    ctx.demag.enabled = true;

    ctx.thermal_brown.temperature = 300.0;
    check(!gpu_relax_pgbb_field_reuse_key(ctx, actual),
          "stochastic thermal Brown field stays fresh");
    ctx.thermal_brown.temperature = 0.0;

    ctx.oersted.has_stage_callback = true;
    check(!gpu_relax_pgbb_field_reuse_key(ctx, actual),
          "mutable Oersted stage callback stays fresh");
    ctx.oersted.has_stage_callback = false;
}
#endif
} // namespace

int main()
{
    exact_one_use_identity();
    upload_and_generation_invalidation();
#if FULLMAG_HAS_MFEM_STACK
    physical_policy_and_source_identity();
#endif
    std::puts("PASS: CUDA PGBB accepted-field reuse policy");
    return 0;
}
