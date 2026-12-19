/*
 * supervisor_runtime_contract.cpp - Native FEM Hysteresis Supervisor C ABI v1
 * runtime contract on FEM CPU and (when CUDA is available) FEM GPU:
 * - setup-time ring-buffer pre-allocation (0 no-op, max 5, post-step rejected)
 * - bit-exact slot save & restore (memcpy on CPU, async D2D on GPU)
 * - deterministic Philox-4x32-10 + vertex-coordinate low-k periodic transverse
 *   perturbation with frozen-DOF preservation and CPU-vs-GPU parity
 * - zero-allocation thermal preparation, in-place toggle, and integrator switch
 * - zero hot-loop H2D/D2H transfers on FEM GPU
 */

#include "fullmag_fem.h"

#include <algorithm>
#include <array>
#include <cmath>
#include <cstdint>
#include <cstdio>
#include <cstdlib>
#include <limits>
#include <vector>

namespace {

constexpr size_t kNodeCount = 4u;
constexpr size_t kFieldLen = 3u * kNodeCount;
constexpr double kEdge = 12.0e-9;

const std::array<double, kFieldLen> kNodes = {
    0.0,   0.0,   0.0,
    kEdge, 0.0,   0.0,
    0.0,   kEdge, 0.0,
    0.0,   0.0,   kEdge,
};
const std::array<uint32_t, 4> kElements = {0u, 1u, 2u, 3u};
const std::array<uint32_t, 1> kCellTypes = {FULLMAG_FEM_CELL_TET4};
const std::array<uint32_t, 2> kCellOffsets = {0u, 4u};
const std::array<uint64_t, 1> kCellOrdinals = {0u};
const std::array<uint32_t, 1> kElementMarkers = {1u};
const std::array<uint32_t, 12> kBoundaryFaces = {
    0u, 2u, 1u,
    0u, 1u, 3u,
    0u, 3u, 2u,
    1u, 2u, 3u,
};
const std::array<uint32_t, 4> kBoundaryMarkers = {1u, 1u, 1u, 1u};
const std::array<uint32_t, 4> kFacetTypes = {
    FULLMAG_FEM_FACET_TRI3, FULLMAG_FEM_FACET_TRI3,
    FULLMAG_FEM_FACET_TRI3, FULLMAG_FEM_FACET_TRI3,
};
const std::array<uint32_t, 4> kFacetRoles = {
    FULLMAG_FEM_FACET_ROLE_EXTERIOR, FULLMAG_FEM_FACET_ROLE_EXTERIOR,
    FULLMAG_FEM_FACET_ROLE_EXTERIOR, FULLMAG_FEM_FACET_ROLE_EXTERIOR,
};
const std::array<uint32_t, 5> kFacetOffsets = {0u, 3u, 6u, 9u, 12u};
const std::array<uint64_t, 4> kFacetOrdinals = {0u, 1u, 2u, 3u};

void check(bool condition, const char *msg, fullmag_fem_backend *handle = nullptr) {
    if (!condition) {
        if (handle != nullptr) {
            const char *err = fullmag_fem_backend_last_error(handle);
            std::fprintf(stderr, "FAIL: %s (last_error=%s)\n", msg, err ? err : "<null>");
        } else {
            std::fprintf(stderr, "FAIL: %s\n", msg);
        }
        std::exit(1);
    }
}

void verify_null_guards() {
    check(fullmag_fem_backend_supervisor_alloc_ring_v1(nullptr, 1u) == FULLMAG_FEM_ERR_INVALID,
          "null handle alloc_ring_v1 must fail");
    check(fullmag_fem_backend_supervisor_save_slot_v1(nullptr, 0u) == FULLMAG_FEM_ERR_INVALID,
          "null handle save_slot_v1 must fail");
    check(fullmag_fem_backend_supervisor_restore_slot_v1(nullptr, 0u) == FULLMAG_FEM_ERR_INVALID,
          "null handle restore_slot_v1 must fail");
    check(fullmag_fem_backend_supervisor_perturb_v1(nullptr, 0.05, 1u, 1u) ==
              FULLMAG_FEM_ERR_INVALID,
          "null handle perturb_v1 must fail");
    check(fullmag_fem_backend_supervisor_prepare_thermal_v1(nullptr) == FULLMAG_FEM_ERR_INVALID,
          "null handle prepare_thermal_v1 must fail");
    check(fullmag_fem_backend_set_thermal_v1(nullptr, 100.0, 1u) == FULLMAG_FEM_ERR_INVALID,
          "null handle set_thermal_v1 must fail");
    check(fullmag_fem_backend_set_integrator_v1(nullptr, FULLMAG_FEM_INTEGRATOR_HEUN) ==
              FULLMAG_FEM_ERR_INVALID,
          "null handle set_integrator_v1 must fail");
}

std::vector<double> run_lane_contract(bool use_gpu, bool *out_lane_ran) {
    *out_lane_ran = false;

    std::vector<double> m0(kFieldLen, 0.0);
    std::vector<uint8_t> frozen_mask(kNodeCount, 0u);
    std::vector<double> frozen_ref(kFieldLen, 0.0);
    frozen_mask[0] = 1u;
    frozen_ref[2] = 1.0;
    m0[2] = 1.0;
    for (size_t node = 1u; node < kNodeCount; ++node) {
        m0[3u * node + 0u] = 1.0;
    }

    fullmag_fem_plan_desc plan{};
    plan.mesh.abi_version = FULLMAG_FEM_MESH_DESC_ABI_VERSION;
    plan.mesh.struct_size = sizeof(fullmag_fem_mesh_desc);
    plan.mesh.nodes_xyz = kNodes.data();
    plan.mesh.nodes_xyz_len = kNodes.size();
    plan.mesh.cell_types = kCellTypes.data();
    plan.mesh.cell_types_len = kCellTypes.size();
    plan.mesh.cell_offsets = kCellOffsets.data();
    plan.mesh.cell_offsets_len = kCellOffsets.size();
    plan.mesh.cell_nodes = kElements.data();
    plan.mesh.cell_nodes_len = kElements.size();
    plan.mesh.cell_global_ordinals = kCellOrdinals.data();
    plan.mesh.cell_global_ordinals_len = kCellOrdinals.size();
    plan.mesh.cell_markers = kElementMarkers.data();
    plan.mesh.cell_markers_len = kElementMarkers.size();
    plan.mesh.facet_types = kFacetTypes.data();
    plan.mesh.facet_types_len = kFacetTypes.size();
    plan.mesh.facet_roles = kFacetRoles.data();
    plan.mesh.facet_roles_len = kFacetRoles.size();
    plan.mesh.facet_offsets = kFacetOffsets.data();
    plan.mesh.facet_offsets_len = kFacetOffsets.size();
    plan.mesh.facet_nodes = kBoundaryFaces.data();
    plan.mesh.facet_nodes_len = kBoundaryFaces.size();
    plan.mesh.facet_global_ordinals = kFacetOrdinals.data();
    plan.mesh.facet_global_ordinals_len = kFacetOrdinals.size();
    plan.mesh.facet_markers = kBoundaryMarkers.data();
    plan.mesh.facet_markers_len = kBoundaryMarkers.size();
    plan.material.saturation_magnetisation = 8.0e5;
    plan.material.exchange_stiffness = 1.3e-11;
    plan.material.damping = 0.05;
    plan.material.gyromagnetic_ratio = 2.211e5;
    plan.fe_order = 1;
    plan.hmax = kEdge;
    plan.precision = FULLMAG_FEM_PRECISION_DOUBLE;
    plan.integrator = FULLMAG_FEM_INTEGRATOR_RK45_DP54;
    plan.enable_exchange = 1;
    plan.enable_demag = 0;
    plan.has_external_field = 1;
    plan.external_field_am[0] = 2.0e4;
    plan.initial_magnetization_xyz = m0.data();
    plan.initial_magnetization_len = m0.size();
    plan.frozen_mask = frozen_mask.data();
    plan.frozen_mask_len = frozen_mask.size();
    plan.frozen_reference_xyz = frozen_ref.data();
    plan.frozen_reference_len = frozen_ref.size();
    plan.dt_seconds = 1.0e-15;
    plan.gpu_device_index = use_gpu ? 0 : -1;
    plan.mfem_device_string = use_gpu ? "cuda" : "cpu";
    plan.eager_initial_effective_field = 1;

    fullmag_fem_backend *h = fullmag_fem_backend_create(&plan);
    if (use_gpu && h == nullptr) {
        return {};
    }
    check(h != nullptr, "FEM backend create failed");

    fullmag_fem_device_info dev{};
    check(fullmag_fem_backend_get_device_info(h, &dev) == FULLMAG_FEM_OK,
          "get_device_info failed", h);
    if (use_gpu && dev.is_gpu_enabled == 0) {
        fullmag_fem_backend_destroy(h);
        return {};
    }
    *out_lane_ran = true;

    // Bounds & clean no-op checks.
    check(fullmag_fem_backend_supervisor_alloc_ring_v1(h, 0u) == FULLMAG_FEM_OK,
          "alloc_ring_v1(0) must be a clean no-op", h);
    check(fullmag_fem_backend_supervisor_alloc_ring_v1(
              h, FULLMAG_FEM_SUPERVISOR_MAX_RING_SLOTS + 1u) == FULLMAG_FEM_ERR_INVALID,
          "alloc_ring_v1 exceeding max slots must fail", h);
    check(fullmag_fem_backend_supervisor_save_slot_v1(h, 0u) == FULLMAG_FEM_ERR_INVALID,
          "save_slot_v1 before alloc must fail", h);
    check(fullmag_fem_backend_supervisor_perturb_v1(
              h, -0.01, FULLMAG_FEM_SUPERVISOR_PERTURB_RANDOM_TRANSVERSE, 1u) ==
              FULLMAG_FEM_ERR_INVALID,
          "negative angle_rad must fail", h);
    check(fullmag_fem_backend_supervisor_perturb_v1(
              h, std::numeric_limits<double>::quiet_NaN(), 1u, 1u) == FULLMAG_FEM_ERR_INVALID,
          "NaN angle_rad must fail", h);
    check(fullmag_fem_backend_supervisor_perturb_v1(h, 0.05, 4u, 1u) == FULLMAG_FEM_ERR_INVALID,
          "unknown mode_flags bits must fail", h);

    // Setup-time pre-allocation.
    check(fullmag_fem_backend_supervisor_alloc_ring_v1(h, 3u) == FULLMAG_FEM_OK,
          "alloc_ring_v1(3) failed", h);
    check(fullmag_fem_backend_supervisor_prepare_thermal_v1(h) == FULLMAG_FEM_OK,
          "prepare_thermal_v1 failed", h);

    // Save slot 0 -> perturb (random + low-k) -> verify zero transfer delta across device ops.
    fullmag_fem_transfer_audit audit_before_ops{};
    if (use_gpu) {
        check(fullmag_fem_backend_get_transfer_audit(h, &audit_before_ops) == FULLMAG_FEM_OK,
              "FEM get_transfer_audit before supervisor ops failed", h);
    }
    check(fullmag_fem_backend_supervisor_save_slot_v1(h, 0u) == FULLMAG_FEM_OK,
          "save_slot_v1(0) failed", h);
    const uint32_t both_modes =
        FULLMAG_FEM_SUPERVISOR_PERTURB_RANDOM_TRANSVERSE |
        FULLMAG_FEM_SUPERVISOR_PERTURB_LOW_K_PERIODIC;
    check(fullmag_fem_backend_supervisor_perturb_v1(h, 0.05, both_modes, 1337ULL) ==
              FULLMAG_FEM_OK,
          "perturb_v1 failed", h);
    if (use_gpu) {
        fullmag_fem_transfer_audit audit_after_ops{};
        check(fullmag_fem_backend_get_transfer_audit(h, &audit_after_ops) == FULLMAG_FEM_OK,
              "FEM get_transfer_audit after save+perturb failed", h);
        check(audit_after_ops.h2d_bytes == audit_before_ops.h2d_bytes &&
                  audit_after_ops.d2h_bytes == audit_before_ops.d2h_bytes &&
                  audit_after_ops.hot_loop_h2d_bytes == audit_before_ops.hot_loop_h2d_bytes &&
                  audit_after_ops.hot_loop_d2h_bytes == audit_before_ops.hot_loop_d2h_bytes,
              "FEM GPU save_slot_v1 + perturb_v1 must trigger zero H2D/D2H transfers", h);
    }

    std::vector<double> m1(kFieldLen, 0.0);
    check(fullmag_fem_backend_copy_field_f64(
              h, FULLMAG_FEM_OBSERVABLE_M, m1.data(), m1.size()) == FULLMAG_FEM_OK,
          "copy perturbed FEM magnetization failed", h);
    for (size_t c = 0u; c < 3u; ++c) {
        check(m1[c] == m0[c], "frozen node 0 must remain bit-exact unchanged");
    }
    double max_delta = 0.0;
    for (size_t node = 1u; node < kNodeCount; ++node) {
        const double mx = m1[3u * node + 0u];
        const double my = m1[3u * node + 1u];
        const double mz = m1[3u * node + 2u];
        const double norm = std::sqrt(mx * mx + my * my + mz * mz);
        check(std::fabs(norm - 1.0) < 1.0e-12, "perturbed FEM spin must be unit norm");
        max_delta = std::max(max_delta, std::fabs(my) + std::fabs(mz));
    }
    check(max_delta > 1.0e-3, "FEM perturb_v1 must produce non-trivial transverse kick");

    // Restore slot 0 -> bit-exact initial state, then replay same seed -> bit-exact m1.
    check(fullmag_fem_backend_supervisor_restore_slot_v1(h, 0u) == FULLMAG_FEM_OK,
          "restore_slot_v1(0) failed", h);
    std::vector<double> m_restored(kFieldLen, 0.0);
    check(fullmag_fem_backend_copy_field_f64(
              h, FULLMAG_FEM_OBSERVABLE_M, m_restored.data(), m_restored.size()) == FULLMAG_FEM_OK,
          "copy restored FEM magnetization failed", h);
    for (size_t i = 0u; i < kFieldLen; ++i) {
        check(m_restored[i] == m0[i], "FEM restore_slot_v1 must restore bit-exact initial state");
    }

    check(fullmag_fem_backend_supervisor_perturb_v1(h, 0.05, both_modes, 1337ULL) ==
              FULLMAG_FEM_OK,
          "replay FEM perturb_v1 failed", h);
    std::vector<double> m2(kFieldLen, 0.0);
    check(fullmag_fem_backend_copy_field_f64(
              h, FULLMAG_FEM_OBSERVABLE_M, m2.data(), m2.size()) == FULLMAG_FEM_OK,
          "copy replayed FEM magnetization failed", h);
    for (size_t i = 0u; i < kFieldLen; ++i) {
        check(m2[i] == m1[i], "FEM Philox-4x32-10 perturbation must be bit-exact deterministic");
    }

    // Verify restore_slot + set_integrator + set_thermal incur zero H2D/D2H transfers.
    if (use_gpu) {
        check(fullmag_fem_backend_get_transfer_audit(h, &audit_before_ops) == FULLMAG_FEM_OK,
              "FEM get_transfer_audit before restore+toggle failed", h);
    }
    check(fullmag_fem_backend_supervisor_restore_slot_v1(h, 0u) == FULLMAG_FEM_OK,
          "restore_slot_v1(0) before thermal steps failed", h);

    // Switch RK45 -> HEUN, enable thermal bath, step 3 times, disable thermal, switch back to RK45.
    check(fullmag_fem_backend_set_integrator_v1(h, FULLMAG_FEM_INTEGRATOR_HEUN) == FULLMAG_FEM_OK,
          "FEM set_integrator_v1(HEUN) failed", h);
    check(fullmag_fem_backend_set_thermal_v1(h, 150.0, 4242ULL) == FULLMAG_FEM_OK,
          "FEM set_thermal_v1(150 K) failed", h);
    if (use_gpu) {
        fullmag_fem_transfer_audit audit_after_ops{};
        check(fullmag_fem_backend_get_transfer_audit(h, &audit_after_ops) == FULLMAG_FEM_OK,
              "FEM get_transfer_audit after restore+toggle failed", h);
        check(audit_after_ops.h2d_bytes == audit_before_ops.h2d_bytes &&
                  audit_after_ops.d2h_bytes == audit_before_ops.d2h_bytes &&
                  audit_after_ops.hot_loop_h2d_bytes == audit_before_ops.hot_loop_h2d_bytes &&
                  audit_after_ops.hot_loop_d2h_bytes == audit_before_ops.hot_loop_d2h_bytes,
              "FEM GPU restore_slot_v1 + set_integrator_v1 + set_thermal_v1 must trigger zero H2D/D2H transfers",
              h);
    }
    fullmag_fem_step_stats stats{};
    for (int s = 0; s < 3; ++s) {
        check(fullmag_fem_backend_step(h, 1.0e-15, &stats) == FULLMAG_FEM_OK,
              "FEM thermal Heun step failed", h);
    }
    if (use_gpu) {
        check(fullmag_fem_backend_get_transfer_audit(h, &audit_before_ops) == FULLMAG_FEM_OK,
              "FEM get_transfer_audit before disable+restore-integrator failed", h);
    }
    check(fullmag_fem_backend_set_thermal_v1(h, 0.0, 0u) == FULLMAG_FEM_OK,
          "FEM set_thermal_v1(0 K) failed", h);
    check(fullmag_fem_backend_set_integrator_v1(h, FULLMAG_FEM_INTEGRATOR_RK45_DP54) ==
              FULLMAG_FEM_OK,
          "FEM set_integrator_v1(RK45_DP54) failed", h);
    if (use_gpu) {
        fullmag_fem_transfer_audit audit_after_ops{};
        check(fullmag_fem_backend_get_transfer_audit(h, &audit_after_ops) == FULLMAG_FEM_OK,
              "FEM get_transfer_audit after disable+restore-integrator failed", h);
        check(audit_after_ops.h2d_bytes == audit_before_ops.h2d_bytes &&
                  audit_after_ops.d2h_bytes == audit_before_ops.d2h_bytes &&
                  audit_after_ops.hot_loop_h2d_bytes == audit_before_ops.hot_loop_h2d_bytes &&
                  audit_after_ops.hot_loop_d2h_bytes == audit_before_ops.hot_loop_d2h_bytes,
              "FEM GPU thermal-off + integrator-restore must trigger zero H2D/D2H transfers", h);
    }
    for (int s = 0; s < 2; ++s) {
        check(fullmag_fem_backend_step(h, 1.0e-15, &stats) == FULLMAG_FEM_OK,
              "FEM post-thermal RK45 step failed", h);
    }

    // Post-step ring expansion must fail closed.
    check(fullmag_fem_backend_supervisor_alloc_ring_v1(h, 4u) == FULLMAG_FEM_ERR_INVALID,
          "FEM post-step alloc_ring_v1 expansion must fail closed", h);

    if (use_gpu) {
        fullmag_fem_transfer_audit audit{};
        check(fullmag_fem_backend_get_transfer_audit(h, &audit) == FULLMAG_FEM_OK,
              "FEM get_transfer_audit failed", h);
        check(audit.hot_loop_h2d_bytes == 0u,
              "FEM GPU supervisor must have zero hot-loop H2D transfers", h);
        check(audit.hot_loop_compute_h2d_bytes == 0u,
              "FEM GPU supervisor must have zero hot-loop compute H2D transfers", h);
        check(audit.hot_loop_compute_d2h_bytes == 0u,
              "FEM GPU supervisor must have zero hot-loop compute D2H transfers", h);
        check(audit.hot_loop_d2h_bytes == audit.hot_loop_control_scalar_d2h_bytes,
              "FEM GPU supervisor hot-loop D2H must contain only control scalar step telemetry",
              h);
    }

    fullmag_fem_backend_destroy(h);
    return m1;
}

} // namespace

int main() {
    if (!fullmag_fem_is_available()) {
        std::puts("fem_supervisor_runtime_contract: SKIP (FEM unavailable)");
        return 0;
    }
    verify_null_guards();

    bool cpu_ran = false;
    const std::vector<double> m_cpu = run_lane_contract(false, &cpu_ran);
    check(cpu_ran && m_cpu.size() == kFieldLen, "FEM CPU supervisor contract must execute");

    bool gpu_ran = false;
    const std::vector<double> m_gpu = run_lane_contract(true, &gpu_ran);
    if (gpu_ran) {
        check(m_gpu.size() == kFieldLen, "FEM GPU perturbed vector size mismatch");
        for (size_t i = 0u; i < kFieldLen; ++i) {
            check(std::fabs(m_cpu[i] - m_gpu[i]) < 1.0e-13,
                  "FEM CPU and FEM GPU Philox-4x32-10 + low-k perturbation must match");
        }
        std::puts("fem_supervisor_runtime_contract: PASS (CPU + GPU + parity)");
    } else {
        std::puts("fem_supervisor_runtime_contract: PASS (CPU only; GPU unavailable)");
    }
    return 0;
}
