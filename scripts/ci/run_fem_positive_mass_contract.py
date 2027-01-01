#!/usr/bin/env python3
"""Run bounded CPU MFEM source-contract profiles in GitHub Actions.

The accepted-control CPU profile also tests the Rust adapter against that same
MFEM build. No Fullmag runtime is published or qualified by this source gate.
"""

from __future__ import annotations

import atexit
import hashlib
import json
import os
from pathlib import Path
import re
import shlex
import subprocess
import sys
import time
from typing import Any


REPO_ROOT = Path(__file__).resolve().parents[2]
STORAGE_CLI = REPO_ROOT / "scripts" / "fullmag_storage.py"
DOCKERFILE = REPO_ROOT / "docker" / "fem-cpu" / "Dockerfile"
DOCKERIGNORE = REPO_ROOT / ".dockerignore"
STORAGE_PROFILE = "linux-host"
# GitHub Actions uses its main checkout and disposes of the VM itself. Keep
# the registered evidence for upload; "completed" would trigger Docker
# retirement for a checkout that must never be retired by the storage tool.
HOSTED_OWNER_FINAL_STATE = "review"
DOCKER_BUILD_JOBS = 2
NATIVE_BUILD_JOBS = 2
WORKFLOW_TIMEOUT_MINUTES = 180
ORCHESTRATION_TIMEOUT_MINUTES = 160
BUILD_EXECUTION_TIMEOUT_MINUTES = 150
METADATA_TIMEOUT_SECONDS = 120
DOCKER_PULL_TIMEOUT_SECONDS = 600
DEPENDENCY_BUILD_TIMEOUT_SECONDS = 5400
NATIVE_BUILD_TEST_TIMEOUT_SECONDS = 3600
IMAGE_BASE = "ubuntu:22.04"
INSTALL_PREFIX = "/opt/fullmag-deps"
IMAGE_BUILD_INPUTS = "/opt/fullmag-deps/share/fullmag/fem-cpu-build-inputs.json"
SLEPC_IMAGE_BUILD_INPUTS = "/opt/fullmag-deps/share/fullmag/fem-cpu-slepc-build-inputs.json"
COMMON_CACHE_OPTIONS = {
    "CMAKE_BUILD_TYPE": "Release",
    "CMAKE_GENERATOR": "Unix Makefiles",
    "CMAKE_EXPORT_COMPILE_COMMANDS": "ON",
    "FULLMAG_ENABLE_CUDA": "OFF",
    "FULLMAG_ENABLE_FEM_GPU": "OFF",
    "FULLMAG_USE_MFEM_STACK": "ON",
}
CONTRACT_PROFILES: dict[str, dict[str, Any]] = {
    "positive-mass": {
        "slug": "fem-positive-mass-contract",
        "schema": "fullmag.ci.fem.positive_tangent_mass_contract.v1",
        "preflight_schema": "fullmag.ci.fem.positive_tangent_mass_preflight.v1",
        "qualification_scope": "mfem_cpu_assembly_source_contract_only",
        "route_kind": "github_hosted_cpu_mfem_container_contract",
        "tests": [
            {
                "name": "fem_poisson_airbox_shared_domain_contract",
                "source_suffix": "backends/fem/tests/frequency_domain/poisson_airbox_shared_domain_test.cpp",
                "marker": "PASS: floquet_positive_tangent_mass_matches_independent_phase_reduction",
                "compile_definitions": ["-DFULLMAG_HAS_MFEM_STACK=1"],
            },
        ],
        "uses_slepc": False,
        "timeout": {
            "workflow_minutes": WORKFLOW_TIMEOUT_MINUTES,
            "orchestration_minutes": ORCHESTRATION_TIMEOUT_MINUTES,
            "execution_minutes": BUILD_EXECUTION_TIMEOUT_MINUTES,
            "dependency_build_seconds": DEPENDENCY_BUILD_TIMEOUT_SECONDS,
            "native_build_test_seconds": NATIVE_BUILD_TEST_TIMEOUT_SECONDS,
        },
    },
    "floquet-modal-slepc": {
        "slug": "fem-floquet-modal-slepc-contract",
        "schema": "fullmag.ci.fem.floquet_modal_slepc_contract.v1",
        "preflight_schema": "fullmag.ci.fem.floquet_modal_slepc_preflight.v1",
        "qualification_scope": "mfem_cpu_slepc_modal_solver_source_contract_only",
        "route_kind": "github_hosted_cpu_mfem_slepc_container_contract",
        "tests": [
            {
                "name": "fem_modal_eigen_contract",
                "source_suffix": "backends/fem/tests/frequency_domain/modal_eigen_contract_test.cpp",
                "marker": "PASS: native_floquet_production_window_positive_mass_merge",
                "compile_definitions": [
                    "-DFULLMAG_HAS_MFEM_STACK=1",
                    "-DFULLMAG_FEM_WITH_SLEPC=1",
                    "-DFULLMAG_HAS_CUDA_RUNTIME=0",
                ],
            },
            {
                "name": "fem_modal_eigen_gamma_admission_contract",
                "source_suffix": "backends/fem/tests/frequency_domain/modal_eigen_contract_test.cpp",
                "marker": "PASS: native_floquet_gamma_admission_cabi_contract",
                "compile_definitions": [
                    "-DFULLMAG_HAS_MFEM_STACK=1",
                    "-DFULLMAG_FEM_WITH_SLEPC=1",
                    "-DFULLMAG_HAS_CUDA_RUNTIME=0",
                ],
            },
            {
                "name": "fem_modal_eigen_mixed_dense_contract",
                "source_suffix": "backends/fem/tests/frequency_domain/modal_eigen_contract_test.cpp",
                "marker": "PASS: modal_shared_domain_floquet_mixed_dense_real_split_contract",
                "compile_definitions": [
                    "-DFULLMAG_HAS_MFEM_STACK=1",
                    "-DFULLMAG_FEM_WITH_SLEPC=1",
                    "-DFULLMAG_HAS_CUDA_RUNTIME=0",
                ],
            },
            {
                "name": "fem_floquet_modal_solver_contract",
                "source_suffix": "backends/fem/tests/frequency_domain/floquet_modal_solver_test.cpp",
                "marker": "PASS: fem_floquet_modal_solver_contract",
                "compile_definitions": [
                    "-DFULLMAG_HAS_MFEM_STACK=1",
                    "-DFULLMAG_FEM_WITH_SLEPC=1",
                    "-DFULLMAG_HAS_CUDA_RUNTIME=0",
                ],
            },
            {
                "name": "fem_autonomous_orbit_contract",
                "source_suffix": "backends/fem/tests/frequency_domain/autonomous_orbit_contract.cpp",
                "marker": "PASS: fem_autonomous_llgs_orbit_and_continuation",
                "compile_definitions": [
                    "-DFULLMAG_HAS_MFEM_STACK=1",
                    "-DFULLMAG_FEM_WITH_SLEPC=1",
                    "-DFULLMAG_HAS_CUDA_RUNTIME=0",
                ],
            },
            {
                "name": "fem_autonomous_orbit_abi_contract",
                "source_suffix": "backends/fem/tests/frequency_domain/autonomous_orbit_abi_contract.cpp",
                "marker": "PASS: fem_autonomous_llgs_orbit_abi",
                "compile_definitions": [
                    "-DFULLMAG_HAS_MFEM_STACK=1",
                    "-DFULLMAG_FEM_WITH_SLEPC=1",
                    "-DFULLMAG_HAS_CUDA_RUNTIME=0",
                ],
            },
            {
                "name": "fem_driven_orbit_abi_contract",
                "source_suffix": "backends/fem/tests/frequency_domain/driven_orbit_abi_contract.cpp",
                "marker": "PASS: fem_driven_bloch_demag_orbit_abi",
                "compile_definitions": [
                    "-DFULLMAG_HAS_MFEM_STACK=1",
                    "-DFULLMAG_FEM_WITH_SLEPC=1",
                    "-DFULLMAG_HAS_CUDA_RUNTIME=0",
                ],
            },
            {
                "name": "fem_floquet_hill_contract",
                "source_suffix": "backends/fem/tests/frequency_domain/floquet_hill_contract.cpp",
                "marker": "PASS: fem_floquet_hill_phase_vector_and_multipliers",
                "compile_definitions": [
                    "-DFULLMAG_HAS_MFEM_STACK=1",
                    "-DFULLMAG_FEM_WITH_SLEPC=1",
                    "-DFULLMAG_HAS_CUDA_RUNTIME=0",
                ],
            },
            {
                "name": "fem_shifted_ksp_true_convergence_contract",
                "source_suffix": "backends/fem/tests/frequency_domain/shifted_ksp_true_convergence_test.cpp",
                "marker": "PASS: shifted KSP true-convergence regression",
                "compile_definitions": [
                    "-DFULLMAG_HAS_MFEM_STACK=1",
                    "-DFULLMAG_FEM_WITH_SLEPC=1",
                    "-DFULLMAG_HAS_CUDA_RUNTIME=0",
                ],
            },
            {
                "name": "fem_petsc_process_runtime_concurrency_contract",
                "source_suffix": "backends/fem/tests/frequency_domain/petsc_process_runtime_concurrency_test.cpp",
                "marker": "PASS: PETSc process runtime Gamma/Floquet concurrency contract",
                "compile_definitions": [
                    "-DFULLMAG_HAS_MFEM_STACK=1",
                    "-DFULLMAG_FEM_WITH_SLEPC=1",
                    "-DFULLMAG_HAS_CUDA_RUNTIME=0",
                ],
            },
            {
                "name": "fem_petsc_process_runtime_quarantine_contract",
                "source_suffix": "backends/fem/tests/frequency_domain/petsc_process_runtime_concurrency_test.cpp",
                "marker": "PASS: PETSc process runtime quarantine admission contract",
                "compile_definitions": [
                    "-DFULLMAG_HAS_MFEM_STACK=1",
                    "-DFULLMAG_FEM_WITH_SLEPC=1",
                    "-DFULLMAG_HAS_CUDA_RUNTIME=0",
                ],
            },
            {
                "name": "modal_eigen_live_pc_apply_fault_quarantine",
                "source_suffix": "backends/fem/tests/frequency_domain/modal_eigen_contract_test.cpp",
                "marker": "PASS: Floquet live PC apply fault quarantine contract",
                "compile_definitions": [
                    "-DFULLMAG_HAS_MFEM_STACK=1",
                    "-DFULLMAG_FEM_WITH_SLEPC=1",
                    "-DFULLMAG_HAS_CUDA_RUNTIME=0",
                ],
            },
            {
                "name": "modal_eigen_borrowed_pmat_row_restore_fault_quarantine",
                "source_suffix": "backends/fem/tests/frequency_domain/modal_eigen_contract_test.cpp",
                "marker": "PASS: modal_eigen_borrowed_pmat_row_restore_fault_quarantine_probe",
                "compile_definitions": [
                    "-DFULLMAG_HAS_MFEM_STACK=1",
                    "-DFULLMAG_FEM_WITH_SLEPC=1",
                    "-DFULLMAG_HAS_CUDA_RUNTIME=0",
                ],
            },
            {
                "name": "modal_eigen_borrowed_pmat_row_primary_cleanup_fault_quarantine",
                "source_suffix": "backends/fem/tests/frequency_domain/modal_eigen_contract_test.cpp",
                "marker": "PASS: modal_eigen_borrowed_pmat_row_primary_cleanup_fault_quarantine_probe",
                "compile_definitions": [
                    "-DFULLMAG_HAS_MFEM_STACK=1",
                    "-DFULLMAG_FEM_WITH_SLEPC=1",
                    "-DFULLMAG_HAS_CUDA_RUNTIME=0",
                ],
            },
            {
                "name": "modal_eigen_row_restore_production_phi_backing_bytes",
                "source_suffix": "backends/fem/tests/frequency_domain/modal_eigen_contract_test.cpp",
                "marker": "PASS: modal_eigen_row_restore_production_phi_backing_bytes_probe",
                "compile_definitions": [
                    "-DFULLMAG_HAS_MFEM_STACK=1",
                    "-DFULLMAG_FEM_WITH_SLEPC=1",
                    "-DFULLMAG_HAS_CUDA_RUNTIME=0",
                ],
            },
            {
                "name": "modal_eigen_row_primary_cleanup_production_phi_backing_bytes",
                "source_suffix": "backends/fem/tests/frequency_domain/modal_eigen_contract_test.cpp",
                "marker": "PASS: modal_eigen_row_primary_cleanup_production_phi_backing_bytes_probe",
                "compile_definitions": [
                    "-DFULLMAG_HAS_MFEM_STACK=1",
                    "-DFULLMAG_FEM_WITH_SLEPC=1",
                    "-DFULLMAG_HAS_CUDA_RUNTIME=0",
                ],
            },
            {
                "name": "modal_eigen_borrowed_pmat_pattern_mismatch_fixture",
                "source_suffix": "backends/fem/tests/frequency_domain/modal_eigen_contract_test.cpp",
                "marker": "PASS: modal_eigen_borrowed_pmat_pattern_mismatch_fixture_probe",
                "compile_definitions": [
                    "-DFULLMAG_HAS_MFEM_STACK=1",
                    "-DFULLMAG_FEM_WITH_SLEPC=1",
                    "-DFULLMAG_HAS_CUDA_RUNTIME=0",
                ],
            },
            {
                "name": "fem_floquet_forced_inner_failure_contract",
                "source_suffix": "backends/fem/tests/frequency_domain/floquet_modal_solver_test.cpp",
                "marker": "PASS: fem_floquet_forced_inner_failure_contract",
                "compile_definitions": [
                    "-DFULLMAG_HAS_MFEM_STACK=1",
                    "-DFULLMAG_FEM_WITH_SLEPC=1",
                    "-DFULLMAG_HAS_CUDA_RUNTIME=0",
                ],
            },
            {
                "name": "fem_modal_eigen_hard_ksp_opt_out_contract",
                "source_suffix": "backends/fem/tests/frequency_domain/modal_eigen_contract_test.cpp",
                "marker": "PASS: modal_eigen_hard_ksp_diagnostics_opt_out_probe",
                "compile_definitions": [
                    "-DFULLMAG_HAS_MFEM_STACK=1",
                    "-DFULLMAG_FEM_WITH_SLEPC=1",
                    "-DFULLMAG_HAS_CUDA_RUNTIME=0",
                ],
            },
            {
                "name": "fem_modal_eigen_hard_ksp_nearest_contract",
                "source_suffix": "backends/fem/tests/frequency_domain/modal_eigen_contract_test.cpp",
                "marker": "PASS: modal_eigen_hard_ksp_nearest_diagnostics_probe",
                "compile_definitions": [
                    "-DFULLMAG_HAS_MFEM_STACK=1",
                    "-DFULLMAG_FEM_WITH_SLEPC=1",
                    "-DFULLMAG_HAS_CUDA_RUNTIME=0",
                ],
            },
            {
                "name": "fem_modal_eigen_hard_ksp_fresh_setup_fault_contract",
                "source_suffix": "backends/fem/tests/frequency_domain/modal_eigen_contract_test.cpp",
                "marker": "PASS: modal_eigen_hard_ksp_fresh_setup_fault_probe",
                "compile_definitions": [
                    "-DFULLMAG_HAS_MFEM_STACK=1",
                    "-DFULLMAG_FEM_WITH_SLEPC=1",
                    "-DFULLMAG_HAS_CUDA_RUNTIME=0",
                ],
            },
            {
                "name": "fem_modal_eigen_hard_ksp_window_contract",
                "source_suffix": "backends/fem/tests/frequency_domain/modal_eigen_contract_test.cpp",
                "marker": "PASS: modal_eigen_hard_ksp_window_failure_probe",
                "compile_definitions": [
                    "-DFULLMAG_HAS_MFEM_STACK=1",
                    "-DFULLMAG_FEM_WITH_SLEPC=1",
                    "-DFULLMAG_HAS_CUDA_RUNTIME=0",
                ],
            },
            {
                "name": "fem_modal_eigen_certified_recovery_mixed_contract",
                "source_suffix": "backends/fem/tests/frequency_domain/modal_eigen_contract_test.cpp",
                "marker": "PASS: native_floquet_mixed_4x4_certified_recovery",
                "compile_definitions": [
                    "-DFULLMAG_HAS_MFEM_STACK=1",
                    "-DFULLMAG_FEM_WITH_SLEPC=1",
                    "-DFULLMAG_HAS_CUDA_RUNTIME=0",
                ],
            },
            {
                "name": "fem_modal_eigen_certified_recovery_budget_contract",
                "source_suffix": "backends/fem/tests/frequency_domain/modal_eigen_contract_test.cpp",
                "marker": "PASS: algebraic_certified_recovery_budget",
                "compile_definitions": [
                    "-DFULLMAG_HAS_MFEM_STACK=1",
                    "-DFULLMAG_FEM_WITH_SLEPC=1",
                    "-DFULLMAG_HAS_CUDA_RUNTIME=0",
                ],
            },
            {
                "name": "fem_modal_eigen_certified_recovery_exact_threshold_contract",
                "source_suffix": "backends/fem/tests/frequency_domain/modal_eigen_contract_test.cpp",
                "marker": "PASS: algebraic_certified_recovery_exact_threshold",
                "compile_definitions": [
                    "-DFULLMAG_HAS_MFEM_STACK=1",
                    "-DFULLMAG_FEM_WITH_SLEPC=1",
                    "-DFULLMAG_HAS_CUDA_RUNTIME=0",
                ],
            },
        ],
        "uses_slepc": True,
        "timeout": {
            "workflow_minutes": 240,
            "orchestration_minutes": 220,
            "execution_minutes": 210,
            "dependency_build_seconds": 7200,
            "native_build_test_seconds": 3600,
        },
    },
}

CONTRACT_PROFILES["generic-modal-slepc"] = {
    "slug": "fem-generic-modal-slepc-contract",
    "schema": "fullmag.ci.fem.generic_modal_slepc_contract.v1",
    "preflight_schema": "fullmag.ci.fem.generic_modal_slepc_preflight.v1",
    "qualification_scope": "mfem_cpu_generic_mass_dedup_refill_source_contract_only",
    "route_kind": "github_hosted_cpu_mfem_slepc_container_contract",
    "tests": [
        {
            "name": "fem_mode_deduplication_contract",
            "source_suffix": "backends/fem/tests/frequency_domain/mode_deduplication_test.cpp",
            "marker": "PASS: generic_slepc_mass_action_finalizer_contract",
            "compile_definitions": ["-DFULLMAG_FEM_WITH_SLEPC=1"],
        },
        {
            "name": "fem_modal_eigen_generic_mass_refill_contract",
            "source_suffix": "backends/fem/tests/frequency_domain/modal_eigen_contract_test.cpp",
            "marker": "PASS: generic_modal_mass_refill_contract",
            "compile_definitions": ["-DFULLMAG_HAS_MFEM_STACK=1", "-DFULLMAG_FEM_WITH_SLEPC=1",
                                    "-DFULLMAG_HAS_CUDA_RUNTIME=0"],
        },
    ],
    "uses_slepc": True,
    "timeout": dict(CONTRACT_PROFILES["floquet-modal-slepc"]["timeout"]),
}

CONTRACT_PROFILES["modal-phase-slepc"] = {
    **CONTRACT_PROFILES["generic-modal-slepc"],
    "slug": "fem-modal-phase-slepc-contract",
    "schema": "fullmag.ci.fem.modal_phase_slepc_contract.v1",
    "preflight_schema": "fullmag.ci.fem.modal_phase_slepc_preflight.v1",
    "qualification_scope": "mfem_cpu_slepc_modal_phase_convention_source_contract_only",
    "tests": [{
        "name": "fem_modal_eigen_phase_convention_contract",
        "source_suffix": "backends/fem/tests/frequency_domain/modal_eigen_contract_test.cpp",
        "marker": "PASS: modal_slepc_phase_convention_contract",
        "compile_definitions": [
            "-DFULLMAG_HAS_MFEM_STACK=1",
            "-DFULLMAG_FEM_WITH_SLEPC=1",
            "-DFULLMAG_HAS_CUDA_RUNTIME=0",
        ],
    }, {
        "name": "fem_modal_eigen_typed_cpu_transport_contract",
        "source_suffix": "backends/fem/tests/frequency_domain/modal_eigen_contract_test.cpp",
        "marker": "PASS: typed_cpu_mode_transport_contract",
        "compile_definitions": [
            "-DFULLMAG_HAS_MFEM_STACK=1",
            "-DFULLMAG_FEM_WITH_SLEPC=1",
            "-DFULLMAG_HAS_CUDA_RUNTIME=0",
        ],
    }],
}

# Retain phase and typed transport, and add the bounded native window gate.
CONTRACT_PROFILES["modal-phase-slepc"]["tests"].append({
    "name": "fem_poisson_airbox_selected_window_contract",
    "source_suffix": "backends/fem/tests/frequency_domain/poisson_airbox_modal_eigen_slepc_test.cpp",
    "marker": "PASS: selected_window_search_stability_count_unavailable_contract",
    "compile_definitions": ["-DFULLMAG_HAS_MFEM_STACK=1", "-DFULLMAG_FEM_WITH_SLEPC=1",
                            "-DFULLMAG_HAS_CUDA_RUNTIME=0"],
})

CONTRACT_PROFILES["modal-phase-slepc"]["tests"].append({
    "name": "fem_modal_eigen_damping_admission_contract",
    "source_suffix": "backends/fem/tests/frequency_domain/modal_eigen_contract_test.cpp",
    "marker": "PASS: modal_damping_policy_admission_contract",
    "compile_definitions": ["-DFULLMAG_HAS_MFEM_STACK=1", "-DFULLMAG_FEM_WITH_SLEPC=1",
                            "-DFULLMAG_HAS_CUDA_RUNTIME=0"],
})

CONTRACT_PROFILES["floquet-count-slepc"] = {
    **CONTRACT_PROFILES["generic-modal-slepc"],
    "slug": "fem-floquet-count-slepc-contract",
    "schema": "fullmag.ci.fem.floquet_count_slepc_contract.v1",
    "preflight_schema": "fullmag.ci.fem.floquet_count_slepc_preflight.v1",
    "qualification_scope": "mfem_cpu_floquet_count_certificate_admission_source_contract_only",
    "tests": [{
        "name": "fem_modal_eigen_floquet_count_contract",
        "source_suffix": "backends/fem/tests/frequency_domain/modal_eigen_contract_test.cpp",
        "marker": "PASS: public_native_floquet_certified_count_requires_count_certificate",
        "compile_definitions": ["-DFULLMAG_HAS_MFEM_STACK=1", "-DFULLMAG_FEM_WITH_SLEPC=1",
                                "-DFULLMAG_HAS_CUDA_RUNTIME=0"],
    }],
}

# Count-only returns before the private live-PC fixture; keep an isolated
# invocation that reaches its getter assertions without earlier modal cases.
CONTRACT_PROFILES["floquet-count-slepc"]["tests"].append({
    "name": "fem_modal_eigen_live_shift_configuration_contract",
    "source_suffix": "backends/fem/tests/frequency_domain/modal_eigen_contract_test.cpp",
    "marker": "PASS: floquet_live_factor_shift_configuration_contract",
    "compile_definitions": ["-DFULLMAG_HAS_MFEM_STACK=1", "-DFULLMAG_FEM_WITH_SLEPC=1",
                            "-DFULLMAG_HAS_CUDA_RUNTIME=0"],
})
CONTRACT_PROFILES["floquet-count-slepc"]["qualification_scope"] = (
    "mfem_cpu_count_admission_and_private_live_factor_configuration_source_contract_only"
)

_ORCHESTRATION_DEADLINE: float | None = None


CONTRACT_PROFILES["floquet-source-moments"] = {
    **CONTRACT_PROFILES["positive-mass"],
    "slug": "fem-floquet-source-moments-contract",
    "schema": "fullmag.ci.fem.floquet_source_moments_contract.v1",
    "preflight_schema": "fullmag.ci.fem.floquet_source_moments_preflight.v1",
    "qualification_scope": "mfem_cpu_nodal_material_source_assembly_contract_only",
    "tests": [{
        "name": "fem_floquet_bloch_scalar_contract",
        "source_suffix": "backends/fem/tests/frequency_domain/floquet_bloch_scalar_test.cpp",
        "marker": "PASS: floquet_heterogeneous_nodal_ms_moments_and_gamma_consistency",
        "compile_definitions": ["-DFULLMAG_HAS_MFEM_STACK=1"],
    }],
}


CONTRACT_PROFILES["accepted-control-cpu"] = {
    **CONTRACT_PROFILES["positive-mass"],
    # The Rust RF adapter and CLI tests currently require the fem-gpu feature.
    # fullmag-fem-sys/build.rs links FULLMAG_FEM_LIB_DIR before considering CUDA.
    # Select only CPU tests and the CPU library from this exact CMake execution.
    "rust_targets": (
        (("fullmag-fem-sys", "--lib"), (
            "tests::typed_mesh_v3_abi_layout_and_wire_codes_are_frozen",
            "tests::frequency_domain_runtime_abi_layout_matches_rust_bindings",
            "tests::frequency_domain_driven_response_solver_option_abi_fields_and_flags_layout",
        )),
        (("fullmag-runner", "--features", "fem-gpu", "--lib"), (
            "fem::relax::llg_overdamped::tests::recovery::adaptive_checkpoint_accepts_an_extended_event_step",
            "fem::relax::llg_overdamped::tests::recovery::pausing_after_acceptance_keeps_the_last_step",
            "time_events::tests::resumed_fixed_fem_events_keep_the_original_grid",
            "schedules::tests::a_resumed_fem_segment_starts_at_the_next_tick_of_the_original_grid",
            "table_autosave::tests::fem_table_of_a_rebuilt_segment_starts_at_the_next_grid_tick",
            "artifact_pipeline::tests::a_resumed_stage_autosave_field_waits_for_the_next_tick",
            "native_fem::mesh_preparation::tests::runner_preparation_exercises_native_mesh_space_abi",
            "native_fem::mesh_preparation::tests::runner_preparation_tracks_geometry_independently_of_field_order",
            "native_fem::tests::runner_mesh_pack_borrows_complete_lagrange_geometry_in_si",
            "native_fem::p2_magnetization::tests::p2_support_positions_follow_global_geometry",
            "native_fem::p2_magnetization::tests::p2_descriptors_distinguish_the_basis_even_on_an_identical_mfem_map",
            "native_fem::lagrange_p2::snapshot_tests::p2_snapshot_uses_the_submitted_mfem_order_including_air",
            "frequency_response::lagrange_artifacts::tests::rf_projection_preserves_the_native_frame_and_imaginary_sign",
            "frequency_response::p2_tests::lagrange_handoff_rejects_bernstein_and_different_static_problem",
            "frequency_response::p2_tests::lagrange_cpu_newton_publishes_one_verified_driven_point",
            "frequency_response::p2_tests::lagrange_cpu_sweep_matches_separate_fields_and_honors_stop",
            "frequency_response::lagrange_artifacts::tests::partial_sweep_cannot_publish_or_overwrite_a_completed_point",
            "native_fem::task5_energy_density_tests::curved_dg0_projection_uses_cell_moments",
            "native_fem::tests::mapped_dg0_handoff_requires_independent_finite_upper_bound",
            "tests::curved_rf_handoff_rejects_moved_support_with_the_same_dof_map",
            "frequency_response::accepted_artifacts::output_publication_tests::pending_m0_bound_covers_finite_exponents_signed_zero_and_overflow",
            "frequency_response::accepted_artifacts::output_publication_tests::pending_m0_respects_output_and_peak_limits_before_materialization",
            "frequency_response::p2_tests::pending_m0_bounds_mapped_p1_p2_and_counts_each_materialized_plan_once",
            "frequency_response::p2_tests::curved_rf_p1_and_p2_preserve_native_weights",
            "frequency_response::p2_tests::mapped_rf_plan_feeds_exchange_poisson_observables_and_equilibrium_identity",
            "frequency_response::p2_tests::mapped_rf_v3_binds_dg0_to_cell_order_and_separates_volume_from_moment",
            "frequency_response::p2_tests::mapped_rf_v3_rejects_stale_geometry_missing_cells_and_nonpositive_moments",
            "frequency_response::p2_tests::mapped_rf_excludes_conductor_cells_from_mass_and_drive",
            "frequency_response::p2_tests::p2_rf_exchange_native_p1_and_p2_follow_the_complex_uniform_mode",
            "frequency_response::tests::mapped_poisson_counter_requires_verified_operator_and_native_measurement",
            "frequency_response::accepted_artifacts::output_publication_tests::optional_moment_residual_cannot_replace_the_l2_gate_or_claim_poisson",
            "frequency_response::p2_tests::bernstein_two_level_requires_a_single_open_mapped_cpu_p2_point",
            "frequency_response::p2_tests::bernstein_two_level_rejects_missing_or_inconsistent_execution_proof",
            "frequency_response::p2_tests::bernstein_two_level_compacts_air_holes_without_reordering_mfem_edges",
            "frequency_response::p2_tests::bernstein_two_level_carries_mfem_edges_and_real_gmres_proof",
            "native_fem::frequency_domain::tests::bernstein_gmres_preflight_accounts_for_both_bases_and_restart",
            "native_fem::frequency_domain::tests::poisson_workspace_v6_requires_explicit_coupled_policy",
            "adaptive_resources::linux::tests::available_memory_bytes_respects_host_and_cgroup_ancestors",
            "adaptive_resources::linux::tests::available_memory_bytes_checks_slurm_job_and_rejects_missing_usage",
            "script_recovery::tests::read_only_the_committed_solver_prefix_before_and_after_publication",
            "script_recovery::tests::replay_zarr_frames_across_chunks_ignore_tail_and_reject_corruption",
            "script_recovery::tests::a_vortex_tracker_is_refused_before_the_first_stage",
            "fem::relax::step_recovery_tests::rejects_incomplete_or_history_dependent_solver_lanes",
            "fem::relax::step_recovery_tests::llb_cannot_restore_an_llg_checkpoint_in_a_worker_or_script",
            "fem::relax::step_recovery_tests::script_recovers_only_supported_time_policies_and_preserves_the_worker_gate",
            "frequency_response::p2_tests::mapped_uniform_requires_matching_pg_bb_for_both_orders",
            "frequency_response::p2_tests::mapped_uniform_rejects_nonstationary_field_aligned_input",
            "frequency_response::p2_tests::mapped_dg0_rejects_stale_map_unbound_state_and_unsupported_rf",
            "frequency_response::p2_tests::mapped_dg0_pg_bb_transfers_accepted_nonuniform_state_to_native_response",
            "frequency_response::p2_tests::mapped_dg0_response_matches_dense_gilbert_fields_and_absorption",
            "frequency_response::tests::periodic_airbox_demag_provider_backend_plan_uses_default_response_demag_policy",
            "frequency_response::localized_rf_audit_tests::native_production_cpu_kittel_susceptibility_power_and_anisotropy_match_analytical_llg",
            "frequency_response::rf_observables_tests::open_p1_native_sweep_uses_physical_drive_lumped_volume_and_passive_phase",
            "frequency_response::rf_observables_tests::cpu_susceptibility_uses_the_full_field_norm_with_open_and_general_rows",
            "frequency_response::rf_observables_tests::field_normalization_integrates_the_actual_profile_including_longitudinal_field",
        )),
        (("fullmag-cli", "--features", "fem-gpu", "--bin", "fullmag"), (
            "interactive_runtime_host::tests::unrelated_command_cannot_clear_pending_stage_interrupt",
            "interactive_runtime_host::tests::fixed_fem_defers_only_pause_to_the_step_callback",
            "orchestrator::llg_pause::tests::fixed_fem_pause_keeps_the_authored_stage",
            "orchestrator::tests::fixed_fem_resume_warns_only_for_a_held_demag_field",
            "step_utils::tests::frozen_spins_replan_keeps_the_paused_fem_field_and_duration",
            "step_utils::tests::frozen_spins_edit_without_matching_nodes_is_rejected_on_a_copy",
            "script_recovery::tests::fresh_run_owns_the_lock_and_a_stale_lease_is_not_a_live_writer",
            "script_recovery::tests::corrected_inputs_start_a_new_attempt_only_when_no_state_was_saved",
            "script_recovery::tests::a_relaxation_in_the_fallback_still_requires_the_original_inputs",
            "script_recovery::tests::a_missing_index_preserves_the_prior_result_and_reports_the_path",
            "script_recovery::tests::a_completed_output_is_read_only_and_an_extension_is_refused",
            "script_recovery::tests::refuse_a_foreign_result_without_modifying_it",
            "script_recovery::tests::input_key_ignores_script_text_but_preserves_the_physical_problem",
            "script_recovery::tests::input_key_covers_the_shared_geometry_and_the_initial_state_file",
            "script_recovery::tests::stages_need_separate_targets_after_the_defaults_are_filled_in",
            "script_recovery::tests::run_time_is_counted_from_the_end_of_the_relaxation",
            "script_recovery::tests::only_a_launch_with_several_mpi_processes_is_refused",
            "script_recovery::tests::only_a_direct_sibling_from_the_same_run_can_supply_a_checkpoint",
            "script_recovery::tests::poisson_storage_counts_shared_p2_edges_only_once",
            "script_recovery::tests::checkpoint_budget_includes_the_poisson_iterate_and_reusable_derivative",
            "script_recovery::relaxation::tests::relaxation_replay_copies_only_the_selected_stage_and_target",
            "script_launch::tests::managed_stop_waits_only_for_a_live_recoverable_time_stage",
            "dev_smoke::tests::parse_fmmt_header_accepts_complete_v3_geometry",
            "dev_smoke::tests::parse_fmmt_header_rejects_malformed_v3_headers_and_lengths",
            "dev_smoke::tests::parse_fmmt_header_rejects_wrong_v3_edge_support_and_coordinates",
            "dev_smoke::tests::parse_fmmt_header_rejects_invalid_v3_surface_or_csr",
            "dev_smoke::tests::v3_topology_requires_same_generation_revision_and_hash",
            "dev_smoke::tests::resolve_smoke_object_prefers_manifest_parts_and_scene_overlap",
            "orchestrator::tests::remesh_uses_current_fem_orders_without_changing_tet4_connectivity",
            "orchestrator::tests::mapped_p1_pg_bb_binds_nonuniform_state_to_driven_rf_without_sampled_initializer",
            "orchestrator::tests::frequency_response_rejects_incoherent_converged_completion",
            "orchestrator::tests::mapped_p1_dg0_with_unavailable_modal_certificate_cannot_feed_eigenmodes",
            "orchestrator::tests::p2_continuation_binds_only_the_matching_plan_and_preserves_every_edge",
            "orchestrator::tests::p2_continuation_checks_named_state_before_restoring_the_map",
            "orchestrator::tests::lagrange_relaxation_keeps_typed_equilibrium_and_refuses_bernstein_or_lax_completion",
            "orchestrator::tests::fem_llb_endpoint_has_no_llg_modal_certificate",
        )),
        (("fullmag-api", "--features", "fem-native", "--bin", "fullmag-api"), (
            "router_v2::handlers::data::bernstein_trace::tests::bernstein_trace_reads_real_mfem_layout_and_preserves_the_restart",
            "accepted_fem_frequency_response_worker::tests::pending_lagrange_rf_checks_full_layout_without_changing_the_frozen_state",
            "accepted_fem_frequency_response_worker::tests::response_minimum_lease_covers_an_incoming_nonuniform_state",
            "accepted_fem_frequency_response_worker::tests::response_native_output_path_checks_bytes_and_largest_frequency_index",
            "accepted_fem_frequency_response_worker::tests::only_a_relaxed_request_requires_the_unmodified_step_output",
            "accepted_fem_frequency_response_worker::tests::relaxed_response_requires_magnetic_pg_bb_at_the_same_order",
            "accepted_fem_frequency_response_worker::tests::response_requires_the_exact_succeeded_state_clock_and_converged_completion",
        )),
    ),
    "slug": "fem-accepted-control-cpu-contract",
    "schema": "fullmag.ci.fem.accepted_control_checkpoint_cpu_contract.v1",
    "preflight_schema": "fullmag.ci.fem.accepted_control_checkpoint_cpu_preflight.v1",
    "qualification_scope": "mfem_cpu_llg_accepted_controller_checkpoint_relaxation_and_curved_rf_source_contract_only",
    "quadratic_fixtures": ("ball_p1", "ball_p2", "shell_p1", "shell_p2", "shell_p2_two_level", "shell_p2_poisson", "shell_p2_ras", "refined_p2_ras", "refined_p2_fp32"),
    "tests": [{
        "name": "fem_accepted_control_checkpoint_cpu",
        "source_suffix": "backends/fem/tests/llg_time_domain_qualification.cpp",
        "marker": "PASS: fem_accepted_control_checkpoint_cpu",
        "compile_definitions": ["-DFULLMAG_HAS_MFEM_STACK=1"],
    }, *(
        {
            "name": name,
            "source_suffix": f"backends/fem/tests/{source}.cpp",
            "marker": marker,
            "compile_definitions": ["-DFULLMAG_HAS_MFEM_STACK=1"],
        }
        for name, source, marker in (
            ("fem_relaxation_source_contract", "relaxation_source_contract",
             "PASS: FEM relaxation source contract"),
            ("fem_demag_fem_bem_contract", "demag_fem_bem_contract",
             "PASS: fem_demag_fem_bem_contract exact initial Dirichlet residual"),
            ("fem_relaxation_energy_derivative_contract", "relaxation_energy_derivative_contract",
             "PASS: FEM relaxation energy derivative matrix"),
            ("fem_mesh_space_preparation_contract", "mesh_space_preparation_contract",
             "PASS: fem_mesh_space_preparation_contract"),
            ("fem_ni_prism_poisson_probe", "ni_prism_pgbb_contract",
             "PASS: fem_ni_prism_poisson_probe"),
            ("fem_plan_fields_contract", "fem_plan_fields_contract",
             "PASS: fem_plan_fields_contract"),
            ("fem_contract_validation", "contract_validation",
             "PASS: fem_contract_validation"),
            ("fem_relaxation_operator_contract", "relaxation_operator_contract",
             "PASS: fem_relaxation_operator_contract"),
            ("fem_bernstein_tangent_transfer_contract", "frequency_domain/bernstein_tangent_transfer_contract",
             "PASS: fem_bernstein_tangent_transfer_contract"),
            ("fem_frequency_domain_contract", "frequency_domain/frequency_domain_contract",
             "PASS: fem_frequency_domain_contract"),
            ("fem_lagrange_p2_contract", "lagrange_p2/lagrange_p2_contract",
             "PASS: fem_lagrange_p2_contract"),
            ("fem_bernstein_poisson_fp32_contract", "frequency_domain/bernstein_poisson_fp32_contract",
             "PASS: fem_bernstein_poisson_fp32_contract"),
            ("fem_bernstein_poisson_ras_contract", "frequency_domain/bernstein_poisson_ras_contract",
             "PASS: fem_bernstein_poisson_ras_contract"),
            ("fem_bernstein_mixed_cycle_contract", "frequency_domain/bernstein_mixed_cycle_contract",
             "PASS: fem_bernstein_mixed_cycle_contract"),
            ("fem_bernstein_two_level_contract", "frequency_domain/bernstein_two_level_contract",
             "PASS: fem_bernstein_two_level_contract"),
            ("fem_pgbb_sphere_chord_contract", "pgbb_sphere_chord_contract",
             "PASS: fem_pgbb_sphere_chord_contract"),
            ("fem_ni_prism_pgbb_contract", "ni_prism_pgbb_contract",
             "PASS: fem_ni_prism_pgbb_contract"),
            ("fem_stage_completion_contract", "stage_completion_contract",
             "PASS: fem_stage_completion_contract"),
            ("fem_rk_explicit_contract", "rk_explicit_contract",
             "PASS: fem_rk_explicit_contract"),
        )
    )],
}


# Measurement branch only: one cheap native check, then the real CPU CLI and its
# linked libraries as a bundle for the parallel measurement jobs.
CONTRACT_PROFILES["demag-tolerance-bundle"] = {
    **CONTRACT_PROFILES["positive-mass"],
    "slug": "fem-demag-tolerance-bundle",
    "schema": "fullmag.ci.fem.demag_tolerance_bundle.v1",
    "preflight_schema": "fullmag.ci.fem.demag_tolerance_bundle_preflight.v1",
    "qualification_scope": "cpu_measurement_build_only",
    "measurement_bundle": True,
    "tests": [{
        "name": "fem_mesh_space_preparation_contract",
        "source_suffix": "backends/fem/tests/mesh_space_preparation_contract.cpp",
        "marker": "PASS: fem_mesh_space_preparation_contract",
        "compile_definitions": ["-DFULLMAG_HAS_MFEM_STACK=1"],
    }],
    "timeout": {**CONTRACT_PROFILES["positive-mass"]["timeout"], "native_build_test_seconds": 5400},
}


def _measurement_bundle_commands() -> list[str]:
    return [
        'export CUDA_VISIBLE_DEVICES="" FULLMAG_FEM_LIB_DIR="$FM_BUILD_DIR/backends/fem"',
        'test -s "$FULLMAG_FEM_LIB_DIR/libfullmag_fem.so"',
        'export CARGO_TARGET_DIR="$FM_BUILD_DIR/cargo-test" CARGO_HOME="$FM_TEMP_DIR/cargo-home"',
        'export PATH="/root/.cargo/bin:$PATH" RUSTUP_TOOLCHAIN=stable CARGO_INCREMENTAL=0 CARGO_TERM_COLOR=never',
        # Optimized callbacks, because they run inside every Krylov step.
        'export CARGO_PROFILE_DEV_DEBUG=0 CARGO_PROFILE_DEV_OPT_LEVEL=2',
        'cargo build --locked --no-default-features --features fem-gpu -j2 -p fullmag-cli --bin fullmag',
        'bundle="$FM_TEMP_DIR/bundle"; mkdir -p "$bundle/lib" "$bundle/bin"',
        'cp "$CARGO_TARGET_DIR/debug/fullmag" "$bundle/bin/"',
        'cp -L "$FULLMAG_FEM_LIB_DIR"/libfullmag_fem.so* "$bundle/lib/"',
        'ldd "$bundle/bin/fullmag" "$FULLMAG_FEM_LIB_DIR/libfullmag_fem.so" | tee "$FM_RUN_DIR/ldd.txt"',
        '! grep -q "not found" "$FM_RUN_DIR/ldd.txt"',
        "awk '$3 ~ \"^/opt/\" {print $3}' \"$FM_RUN_DIR/ldd.txt\" | sort -u | xargs -r cp -L -t \"$bundle/lib/\"",
        # MKL loads its kernels with dlopen, so ldd does not list them.
        'for lib in "$MKLROOT"/lib/libmkl_{core,def,avx2,avx512,gnu_thread,intel_lp64,sequential}.so*; do '
        'test ! -e "$lib" || cp -L "$lib" "$bundle/lib/"; done',
        '(cd "$bundle" && sha256sum bin/* lib/*) > "$FM_RUN_DIR/bundle-sha256.txt"',
        'tar -C "$bundle" -czf "$FM_RUN_DIR/bundle.tar.gz" .',
        'chmod 0644 "$FM_RUN_DIR"/bundle* "$FM_RUN_DIR/ldd.txt"',
    ]


def _contract_profile(profile_id: str) -> dict[str, Any]:
    try:
        return CONTRACT_PROFILES[profile_id]
    except KeyError as error:
        raise ContractRunError(f"Unsupported CPU FEM source-contract profile: {profile_id}") from error


def _native_rust_checks(profile: dict[str, Any]) -> list[str]:
    if not profile.get("rust_targets"):
        return []
    # Keep CMake and Cargo under the same lock, image and read-only source bind.
    # Invoke each exact test in its own process (including MFEM/MPI lifetime).
    return [
        'test "$FULLMAG_MANAGED_FEM_DEVICE" = cpu',
        'grep -Fxq "FULLMAG_ENABLE_CUDA:BOOL=OFF" "$FM_BUILD_DIR/CMakeCache.txt"',
        'grep -Fxq "FULLMAG_ENABLE_FEM_GPU:BOOL=OFF" "$FM_BUILD_DIR/CMakeCache.txt"',
        'grep -Fxq "FULLMAG_USE_MFEM_STACK:BOOL=ON" "$FM_BUILD_DIR/CMakeCache.txt"',
        'export CUDA_VISIBLE_DEVICES="" FULLMAG_FEM_LIB_DIR="$FM_BUILD_DIR/backends/fem"',
        'test -s "$FULLMAG_FEM_LIB_DIR/libfullmag_fem.so"',
        'export CARGO_TARGET_DIR="$FM_BUILD_DIR/cargo-test" CARGO_HOME="$FM_TEMP_DIR/cargo-home"',
        'export PATH="/root/.cargo/bin:$PATH" RUSTUP_TOOLCHAIN=stable RUST_MIN_STACK=16777216',
        'export CARGO_INCREMENTAL=0 CARGO_PROFILE_TEST_DEBUG=0 CARGO_TERM_COLOR=never',
        'export OMP_NUM_THREADS=1 OPENBLAS_NUM_THREADS=1 MKL_NUM_THREADS=1',
        'rustc -Vv && cargo -V',
        *(
            shlex.join((
                "python3", "-B", "scripts/ci/run_exact_cargo_test.py", "--locked", "--profile", "test",
                "--no-default-features", "-j1", "-p", *target, case, "--", "--exact",
            ))
            for target, cases in profile["rust_targets"] for case in cases
        ),
    ]


def _post_ctest_checks(profile: dict[str, Any]) -> list[str]:
    """Keep independent CLI evidence when an exact Rust case fails."""
    if profile.get("measurement_bundle"):
        return _measurement_bundle_commands()
    checks = _native_rust_checks(profile)
    if not checks:
        return []
    # Toolchain, library and CPU admission remain fail-fast. Only isolated
    # test processes can fail independently. Preserve the first nonzero code.
    prefix = "python3 -B scripts/ci/run_exact_cargo_test.py "
    steps = ["rust_failure=0"]
    for command in checks:
        if command.startswith(prefix):
            steps.append(command + ' || { code=$?; if (( rust_failure == 0 )); then rust_failure=$code; fi; }')
        else:
            steps.append(command)
    return [*steps, *_quadratic_cpu_commands(profile), 'exit "$rust_failure"']


def _quadratic_cpu_commands(profile: dict[str, Any]) -> list[str]:
    if not profile.get("quadratic_fixtures"):
        return []
    # The test harness does not install a CLI. Reuse its target and linked CPU
    # library, with raw artifacts under the same pinned job as the CTest log.
    return [
        'test "$FULLMAG_MANAGED_FEM_DEVICE" = cpu',
        'test ! -e "$FM_RUN_DIR/curved-geometry"',
        'test ! -e "$FM_TEMP_DIR/curved-geometry"',
        'export FULLMAG_REPO_ROOT=/workspace FULLMAG_PROJECT_STORAGE_ROOT=/fullmag-storage',
        'export FULLMAG_PYTHON="$(command -v python3)" PYTHONPATH=/workspace/packages/fullmag-py/src',
        'export PYTHONDONTWRITEBYTECODE=1 FULLMAG_STATE_ROOT="$FM_TEMP_DIR/fixture-state"',
        'mkdir -p "$FULLMAG_STATE_ROOT" "$FM_TEMP_DIR/history"',
        'export FULLMAG_CPU_THREADS=2 OMP_NUM_THREADS=2 CARGO_PROFILE_DEV_DEBUG=0',
        'python3 -B scripts/ci/test_quadratic_reference.py -q',
        'cargo build --locked --no-default-features --features fem-gpu -j1 -p fullmag-cli --bin fullmag',
        'python3 -B scripts/ci/run_quadratic_response.py --cli "$CARGO_TARGET_DIR/debug/fullmag" '
        '--output "$FM_TEMP_DIR/curved-geometry" '
        '|| { code=$?; if (( rust_failure == 0 )); then rust_failure=$code; fi; }',
        # The CLI creates private 0600 files as the container user. Give the
        # runner a single readable archive including hidden Zarr metadata.
        # This tree contains only the synthetic fixtures of this CI attempt.
        'report_dir="$FM_RUN_DIR/curved-geometry"',
        'fixture_dir="$FM_TEMP_DIR/curved-geometry"',
        'mkdir "$report_dir"',
        'chmod 0755 "$report_dir"',
        'if test -f "$fixture_dir/comparison.json"; then '
        'install -m 0644 "$fixture_dir/comparison.json" "$report_dir/comparison.json"; fi',
        'if test -d "$fixture_dir"; then '
        'tar -C "$fixture_dir" -cf "$report_dir/fixtures.tar" .; '
        'chmod 0644 "$report_dir/fixtures.tar"; fi',
    ]


def _rust_passes(profile: dict[str, Any], log: str) -> list[str]:
    lines = log.splitlines()
    return [
        case for _, cases in profile.get("rust_targets", ()) for case in cases
        if lines.count(f"test {case} ... ok") == 1
    ]


def _ctest_regex(profile: dict[str, Any]) -> str:
    names = [test["name"] for test in profile["tests"]]
    if len(names) == 1:
        return f"^{names[0]}$"
    return "^(" + "|".join(names) + ")$"


def _test_targets(profile: dict[str, Any]) -> list[str]:
    return [test["name"] for test in profile["tests"]]


def _timeout_receipt(profile: dict[str, Any]) -> dict[str, int]:
    timeout = profile["timeout"]
    orchestration = timeout["orchestration_minutes"]
    execution = timeout["execution_minutes"]
    workflow = timeout["workflow_minutes"]
    return {
        "dependency_build_seconds": timeout["dependency_build_seconds"],
        "native_build_test_seconds": timeout["native_build_test_seconds"],
        "build_execution_minutes": execution,
        "finalization_reserve_minutes": orchestration - execution,
        "orchestration_minutes": orchestration,
        "receipt_reserve_minutes": workflow - orchestration,
        "workflow_minutes": workflow,
    }


class ContractRunError(RuntimeError):
    pass


class CommandTimeout(ContractRunError):
    def __init__(self, command: str, timeout_seconds: float, log_path: Path | None = None):
        self.command = command
        self.timeout_seconds = timeout_seconds
        self.log_path = log_path
        suffix = f"; see {log_path}" if log_path is not None else ""
        super().__init__(f"Command timed out after {timeout_seconds:.1f}s: {command}{suffix}")


def _bounded_timeout(command: list[str], requested_seconds: float) -> float:
    if _ORCHESTRATION_DEADLINE is None:
        return requested_seconds
    remaining = _ORCHESTRATION_DEADLINE - time.monotonic()
    if remaining <= 0:
        raise CommandTimeout(command[0], 0.0)
    return min(requested_seconds, remaining)


def _capture(
    command: list[str],
    *,
    cwd: Path,
    env: dict[str, str],
    timeout_seconds: float = METADATA_TIMEOUT_SECONDS,
) -> str:
    effective_timeout = _bounded_timeout(command, timeout_seconds)
    try:
        result = subprocess.run(
            command,
            cwd=cwd,
            env=env,
            check=False,
            capture_output=True,
            text=True,
            timeout=effective_timeout,
        )
    except subprocess.TimeoutExpired as error:
        raise CommandTimeout(command[0], effective_timeout) from error
    if result.returncode != 0:
        detail = (result.stderr or result.stdout)[-3000:]
        raise ContractRunError(
            f"Command failed with exit code {result.returncode}: {command[0]}\n{detail}"
        )
    return result.stdout.strip()


def _run_logged(
    command: list[str],
    *,
    cwd: Path,
    env: dict[str, str],
    log_path: Path,
    timeout_seconds: float,
) -> None:
    effective_timeout = _bounded_timeout(command, timeout_seconds)
    log_path.parent.mkdir(parents=True, exist_ok=True)
    try:
        with log_path.open("xb") as log:
            result = subprocess.run(
                command,
                cwd=cwd,
                env=env,
                check=False,
                stdout=log,
                stderr=subprocess.STDOUT,
                timeout=effective_timeout,
            )
    except subprocess.TimeoutExpired as error:
        raise CommandTimeout(command[0], effective_timeout, log_path) from error
    if result.returncode != 0:
        raise ContractRunError(
            f"Command failed with exit code {result.returncode}; see {log_path}"
        )


def _storage_command(
    action: str,
    arguments: list[str],
    *,
    env: dict[str, str],
    capture: bool = True,
) -> str:
    command = [
        sys.executable,
        str(STORAGE_CLI),
        action,
        "--repo-root",
        str(REPO_ROOT),
        "--profile",
        STORAGE_PROFILE,
        *arguments,
    ]
    return _capture(command, cwd=REPO_ROOT, env=env) if capture else ""


def _resolve_layout(*, env: dict[str, str], create: bool = False) -> dict[str, Any]:
    arguments = ["--format", "json"]
    if create:
        arguments.append("--create")
    raw = _storage_command("resolve", arguments, env=env)
    try:
        layout = json.loads(raw)
    except json.JSONDecodeError as error:
        raise ContractRunError("Storage resolver returned invalid JSON") from error
    if not isinstance(layout, dict):
        raise ContractRunError("Storage resolver returned a non-object layout")
    return layout


def _append_github_file(path_variable: str, line: str) -> None:
    path_text = os.environ.get(path_variable)
    if not path_text:
        raise ContractRunError(f"GitHub Actions did not provide {path_variable}")
    if "\n" in line or "\r" in line:
        raise ContractRunError("Refusing a multiline GitHub Actions environment value")
    with Path(path_text).open("a", encoding="utf-8", newline="\n") as stream:
        stream.write(line + "\n")


def _write_json(path: Path, payload: dict[str, Any]) -> None:
    path.parent.mkdir(parents=True, exist_ok=True)
    temporary = path.with_name(path.name + ".tmp")
    with temporary.open("x", encoding="utf-8", newline="\n") as stream:
        json.dump(payload, stream, indent=2, sort_keys=True)
        stream.write("\n")
    os.replace(temporary, path)


def _sha256_file(path: Path) -> str:
    digest = hashlib.sha256()
    with path.open("rb") as stream:
        for block in iter(lambda: stream.read(1024 * 1024), b""):
            digest.update(block)
    return digest.hexdigest()


def _git(*arguments: str) -> str:
    return _capture(["git", *arguments], cwd=REPO_ROOT, env=os.environ.copy())


def _assert_source_identity(
    expected_head: str, github_sha: str, *, env: dict[str, str], stage: str
) -> None:
    observed_head = _capture(
        ["git", "-C", str(REPO_ROOT), "rev-parse", "HEAD"], cwd=REPO_ROOT, env=env
    )
    dirty = _capture(
        [
            "git",
            "-C",
            str(REPO_ROOT),
            "status",
            "--porcelain",
            "--untracked-files=all",
        ],
        cwd=REPO_ROOT,
        env=env,
    )
    if observed_head != expected_head or observed_head != github_sha or dirty:
        raise ContractRunError(
            f"Source identity changed {stage}: HEAD={observed_head}, clean={not bool(dirty)}"
        )


def _dockerfile_values() -> dict[str, str]:
    text = DOCKERFILE.read_text(encoding="utf-8")
    values: dict[str, str] = {}
    for name in (
        "MFEM_REF",
        "MFEM_SOURCE_COMMIT",
        "HYPRE_REF",
        "HYPRE_SOURCE_COMMIT",
        "CMAKE_VERSION",
        "PETSC_REF",
        "PETSC_SOURCE_COMMIT",
        "SLEPC_REF",
        "SLEPC_SOURCE_COMMIT",
    ):
        match = re.search(rf"(?m)^ENV\s+{re.escape(name)}=([^\s]+)\s*$", text)
        if match is None:
            raise ContractRunError(f"CPU FEM Dockerfile no longer declares {name}")
        values[name] = match.group(1)
    if not re.fullmatch(r"[0-9a-f]{40}", values["MFEM_SOURCE_COMMIT"]):
        raise ContractRunError("MFEM_SOURCE_COMMIT is not a full lowercase Git SHA")
    if not re.fullmatch(r"[0-9a-f]{40}", values["HYPRE_SOURCE_COMMIT"]):
        raise ContractRunError("HYPRE_SOURCE_COMMIT is not a full lowercase Git SHA")
    if not values["MFEM_REF"].startswith("v"):
        raise ContractRunError("MFEM_REF must remain an explicit version tag")
    if not values["PETSC_REF"].startswith("v") or not values["SLEPC_REF"].startswith("v"):
        raise ContractRunError("PETSc and SLEPc refs must remain explicit version tags")
    for name in ("PETSC_SOURCE_COMMIT", "SLEPC_SOURCE_COMMIT"):
        if not re.fullmatch(r"[0-9a-f]{40}", values[name]):
            raise ContractRunError(f"{name} is not a full lowercase Git SHA")
    return values


def _require_github_host() -> dict[str, str]:
    env = os.environ.copy()
    if env.get("GITHUB_ACTIONS") != "true":
        raise ContractRunError("This route may run only inside GitHub Actions")
    if env.get("RUNNER_OS") != "Linux" or env.get("RUNNER_ARCH") != "X64":
        raise ContractRunError("The source contract requires the ubuntu-latest x64 worker")
    workspace = Path(env.get("GITHUB_WORKSPACE", "")).resolve()
    if workspace != REPO_ROOT.resolve():
        raise ContractRunError("GitHub checkout path differs from this script's repository root")
    run_id = env.get("GITHUB_RUN_ID", "")
    attempt = env.get("GITHUB_RUN_ATTEMPT", "")
    if not run_id.isdigit() or not attempt.isdigit():
        raise ContractRunError("GitHub run id and attempt must be positive decimal values")
    if "FULLMAG_PROJECT_STORAGE_ROOT" in env and env["FULLMAG_PROJECT_STORAGE_ROOT"]:
        # The current step has not resolved the root yet; a job-level override
        # would bypass the canonical project/storage location.
        raise ContractRunError(
            "FULLMAG_PROJECT_STORAGE_ROOT must be resolved by this workflow, not pre-set"
        )
    profile = env.get("FULLMAG_STORAGE_PROFILE")
    if profile and profile != STORAGE_PROFILE:
        raise ContractRunError("The CI route requires the existing linux-host storage profile")
    env["FULLMAG_STORAGE_PROFILE"] = STORAGE_PROFILE
    return env


def _prepare_storage(env: dict[str, str]) -> tuple[dict[str, Any], dict[str, str]]:
    initial = _resolve_layout(env=env)
    if Path(str(initial.get("repo_root", ""))).resolve() != REPO_ROOT.resolve():
        raise ContractRunError("Storage resolver selected a different source checkout")
    project_root = Path(str(initial.get("project_root", ""))).resolve()
    storage_root = Path(str(initial.get("storage_root", ""))).resolve()
    expected_default = project_root / "storage"
    if storage_root != expected_default:
        raise ContractRunError(
            "The CI route accepts only the resolver-derived default project/storage root"
        )
    if initial.get("profile") != STORAGE_PROFILE:
        raise ContractRunError("Storage resolver returned a non-canonical Linux profile")
    if initial.get("managed_ext4") is not False or Path(
        str(initial.get("build_storage_root", ""))
    ).resolve() != storage_root:
        raise ContractRunError(
            "GitHub-hosted CI did not resolve to the ordinary canonical storage view"
        )

    # The root is derived by Git and the resolver above, then explicitly
    # supplied for all subsequent preflight and execution calls.
    env["FULLMAG_PROJECT_STORAGE_ROOT"] = str(storage_root)
    env["FULLMAG_STORAGE_PROFILE"] = STORAGE_PROFILE
    _append_github_file(
        "GITHUB_ENV", f"FULLMAG_PROJECT_STORAGE_ROOT={storage_root}"
    )
    _append_github_file(
        "GITHUB_ENV", f"FULLMAG_STORAGE_PROFILE={STORAGE_PROFILE}"
    )
    layout = _resolve_layout(env=env, create=True)
    if (
        Path(str(layout.get("storage_root", ""))).resolve() != storage_root
        or Path(str(layout.get("project_root", ""))).resolve() != project_root
        or Path(str(layout.get("build_storage_root", ""))).resolve() != storage_root
        or layout.get("managed_ext4") is not False
        or layout.get("profile") != STORAGE_PROFILE
    ):
        raise ContractRunError("Storage changed between resolver preflight and initialization")
    return layout, env


def _validated_path(path: Path, *, env: dict[str, str]) -> None:
    _storage_command("validate", ["--path", str(path)], env=env)


def _owner_action(
    action: str,
    *,
    env: dict[str, str],
    task_id: str,
    owner: str,
    purpose: str,
    state: str | None = None,
) -> None:
    arguments = ["--task-id", task_id, "--owner", owner, "--purpose", purpose]
    if state is not None:
        arguments.extend(["--state", state])
    _storage_command(action, arguments, env=env)


def _parse_cache(path: Path) -> dict[str, str]:
    values: dict[str, str] = {}
    for line in path.read_text(encoding="utf-8", errors="replace").splitlines():
        if not line or line.startswith(("//", "#")) or ":" not in line or "=" not in line:
            continue
        name, remainder = line.split(":", 1)
        value_type, value = remainder.split("=", 1)
        values[name] = value
    return values


def _parse_petscconf_macros(contents: str) -> dict[str, list[str]]:
    names = (
        "PETSC_USE_REAL_DOUBLE",
        "PETSC_USE_COMPLEX",
        "PETSC_HAVE_CUDA",
        "PETSC_HAVE_HIP",
        "PETSC_HAVE_SYCL",
        "PETSC_HAVE_OPENCL",
    )
    parsed: dict[str, list[str]] = {name: [] for name in names}
    for match in re.finditer(
        r"^[ \t]*#[ \t]*define[ \t]+([A-Za-z_][A-Za-z0-9_]*)\b([^\n]*)",
        contents,
        re.MULTILINE,
    ):
        name = match.group(1)
        if name not in parsed:
            continue
        value = re.sub(r"/\*.*?\*/", "", match.group(2).split("//", 1)[0]).strip()
        parsed[name].append(value)
    if parsed["PETSC_USE_REAL_DOUBLE"] != ["1"]:
        raise ContractRunError("PETSc config header does not declare real double precision")
    if parsed["PETSC_USE_COMPLEX"]:
        raise ContractRunError("PETSc config header declares complex scalar support")
    for name in ("PETSC_HAVE_CUDA", "PETSC_HAVE_HIP", "PETSC_HAVE_SYCL", "PETSC_HAVE_OPENCL"):
        if any(value != "0" for value in parsed[name]):
            raise ContractRunError(f"CPU PETSc config header advertises accelerator support: {name}")
    return parsed


def _verify_compile_gates(
    compile_commands: Path,
    *,
    tests: list[dict[str, Any]],
) -> dict[str, bool]:
    try:
        commands = json.loads(compile_commands.read_text(encoding="utf-8"))
    except (OSError, json.JSONDecodeError) as error:
        raise ContractRunError("CMake compile_commands.json is unavailable or invalid") from error
    results: dict[str, bool] = {}
    for test in tests:
        source_suffix = test["source_suffix"]
        matches = []
        for entry in commands:
            file_name = str(entry.get("file", "")).replace("\\", "/")
            if file_name.endswith(source_suffix):
                command = entry.get("command", "")
                if not command and isinstance(entry.get("arguments"), list):
                    command = " ".join(str(part) for part in entry["arguments"])
                command_text = str(command)
                matches.append(
                    all(definition in command_text for definition in test["compile_definitions"])
                )
        if not matches:
            raise ContractRunError(f"Compile database has no command for {source_suffix}")
        results[test["name"]] = all(matches)
    return results


def _parse_ctest_failure_log(test_log: str, *, tests: list[dict[str, Any]]) -> dict[str, Any]:
    expected_names = [test["name"] for test in tests]
    summary_pattern = re.compile(
        r"(?m)^[ \t]*(\d+)%[ \t]+tests passed,[ \t]+(\d+)[ \t]+tests failed out of[ \t]+(\d+)[ \t]*$"
    )
    summaries = list(summary_pattern.finditer(test_log))
    result_rows: list[dict[str, Any]] = []
    result_pattern_by_name = {
        name: re.compile(
            rf"(?m)^[ \t]*(\d+)/(\d+)[ \t]+Test[ \t]+#(\d+):[ \t]+{re.escape(name)}"
            rf"[ \t]+.*?(?:\*{{3}})?(Passed|Failed|Not Run|Skipped|Timeout|Exception)\b"
        )
        for name in expected_names
    }
    for name, pattern in result_pattern_by_name.items():
        for match in pattern.finditer(test_log):
            result_rows.append(
                {
                    "ordinal": int(match.group(1)),
                    "reported_total": int(match.group(2)),
                    "ctest_id": int(match.group(3)),
                    "name": name,
                    "status": match.group(4).lower().replace(" ", "_"),
                }
            )
    result_rows.sort(key=lambda row: (row["ordinal"], row["name"]))

    starts = [
        name
        for name in expected_names
        if re.search(
            rf"(?m)^[ \t]*Start[ \t]+\d+:[ \t]+{re.escape(name)}[ \t]*$",
            test_log,
        )
    ]
    summary = None
    if summaries:
        match = summaries[-1]
        summary = {
            "reported_pass_percent": int(match.group(1)),
            "reported_failed_count": int(match.group(2)),
            "reported_total_count": int(match.group(3)),
        }

    counts = {
        "completed_test_count": len(result_rows),
        "passed_count": sum(row["status"] == "passed" for row in result_rows),
        "failed_count": sum(row["status"] == "failed" for row in result_rows),
        "not_run_count": sum(row["status"] == "not_run" for row in result_rows),
        "skipped_count": sum(row["status"] == "skipped" for row in result_rows),
        "timeout_count": sum(row["status"] == "timeout" for row in result_rows),
        "exception_count": sum(row["status"] == "exception" for row in result_rows),
    }
    ctest_activity_observed = bool(
        summaries
        or result_rows
        or starts
        or re.search(r"(?m)^[ \t]*Test project[ \t]+", test_log)
    )
    observation_status = "unavailable"
    observation_error = None
    if ctest_activity_observed:
        observation_status = "partial"
    if summaries:
        observed_names = [row["name"] for row in result_rows]
        observed_ordinals = [row["ordinal"] for row in result_rows]
        observed_ctest_ids = [row["ctest_id"] for row in result_rows]
        reported_failed_from_rows = (
            counts["failed_count"]
            + counts["not_run_count"]
            + counts["timeout_count"]
            + counts["exception_count"]
        )
        rows_match_summary = all(
            row["reported_total"] == summary["reported_total_count"] for row in result_rows
        )
        if len(summaries) > 1:
            observation_status = "inconsistent"
            observation_error = "Multiple CTest terminal summaries were found in one log"
        elif summary["reported_total_count"] != len(expected_names):
            observation_status = "inconsistent"
            observation_error = "CTest terminal summary count differs from the selected contract profile"
        elif len(set(observed_ordinals)) != len(observed_ordinals):
            observation_status = "inconsistent"
            observation_error = "CTest per-test terminal rows contain duplicate ordinals"
        elif len(set(observed_ctest_ids)) != len(observed_ctest_ids):
            observation_status = "inconsistent"
            observation_error = "CTest per-test terminal rows contain duplicate test IDs"
        elif len(set(observed_names)) != len(observed_names):
            observation_status = "inconsistent"
            observation_error = "CTest per-test terminal rows are duplicated"
        elif len(observed_names) != len(expected_names) or set(observed_names) != set(expected_names):
            observation_status = "partial"
        elif set(observed_ordinals) != set(range(1, summary["reported_total_count"] + 1)):
            observation_status = "inconsistent"
            observation_error = "CTest per-test terminal rows do not cover each ordinal exactly once"
        elif not rows_match_summary:
            observation_status = "inconsistent"
            observation_error = "CTest per-test terminal rows disagree with the summary total"
        elif reported_failed_from_rows != summary["reported_failed_count"]:
            observation_status = "inconsistent"
            observation_error = "CTest per-test outcomes disagree with the terminal failure count"
        else:
            observation_status = "terminal_observation_complete"

    return {
        "status": observation_status,
        "activity_observed": ctest_activity_observed,
        "start_markers_observed": starts,
        "terminal_summary": summary,
        "test_results": result_rows if ctest_activity_observed else None,
        "observed_counts": counts if ctest_activity_observed else None,
        "observation_error": observation_error,
        "qualification_claimed": False,
    }


def _record_failure_observation(
    receipt: dict[str, Any],
    *,
    profile: dict[str, Any],
    compile_commands: Path,
    ctest_log: Path,
    execution_status: str,
) -> None:
    observation_errors = receipt.setdefault("observation_errors", [])
    observation: dict[str, Any] = {
        "primary_error": receipt.get("error"),
        "qualification_claimed": False,
        "execution": {
            "status": execution_status,
            "scope": "CMake configure/build plus the selected CTest command in one Docker process",
            "qualification_claimed": False,
        },
        "compile_commands": {
            "status": "unavailable",
            "path": compile_commands.name,
            "reason": "compile_commands.json is absent after the failure",
            "compile_gates": None,
            "all_required_gates_passed": None,
            "scope": "Command-line definitions only; this does not prove compilation completed",
        },
        "ctest": {
            "status": "unavailable",
            "path": ctest_log.name,
            "reason": "CTest log is absent after the failure",
            "activity_observed": False,
            "start_markers_observed": [],
            "terminal_summary": None,
            "test_results": None,
            "observed_counts": None,
            "qualification_claimed": False,
        },
    }
    if profile.get("rust_targets"):
        observation["execution"]["scope"] += ", followed by the CPU Rust contracts"
    receipt["failure_observation"] = observation

    try:
        if compile_commands.is_file():
            gates = _verify_compile_gates(compile_commands, tests=profile["tests"])
            observation["compile_commands"].update(
                status="observed",
                reason=None,
                compile_gates=gates,
                all_required_gates_passed=all(gates.values()),
            )
    except Exception as error:
        observation["compile_commands"]["status"] = "observation_error"
        observation["compile_commands"]["reason"] = "compile command gates could not be observed"
        observation_errors.append(
            f"compile_commands: {type(error).__name__}: {error}"
        )

    try:
        if ctest_log.is_file():
            test_log = ctest_log.read_text(encoding="utf-8", errors="replace")
            if profile.get("rust_targets"):
                observation["rust_exact_passes"] = _rust_passes(profile, test_log)
            parsed = _parse_ctest_failure_log(test_log, tests=profile["tests"])
            if not parsed["activity_observed"]:
                parsed["reason"] = "No CTest start, terminal test row, or summary was observed"
            elif parsed["status"] == "partial":
                parsed["reason"] = (
                    "CTest terminal summary exists, but named terminal test outcomes are incomplete"
                    if parsed["terminal_summary"] is not None
                    else "CTest activity exists, but no terminal summary was observed"
                )
            elif parsed["status"] == "inconsistent":
                parsed["reason"] = parsed["observation_error"]
            else:
                parsed["reason"] = None
            observation["ctest"].update(parsed)
            if parsed["observation_error"]:
                observation_errors.append(f"ctest_log: {parsed['observation_error']}")
    except Exception as error:
        observation["ctest"]["status"] = "observation_error"
        observation["ctest"]["reason"] = "CTest log could not be read or parsed"
        observation_errors.append(f"ctest_log: {type(error).__name__}: {error}")


def _disk_observation(
    *,
    stage: str,
    storage_root: Path,
    env: dict[str, str],
) -> dict[str, str]:
    docker_root = _capture(
        ["docker", "info", "--format", "{{.DockerRootDir}}"],
        cwd=REPO_ROOT,
        env=env,
    )
    usage = _capture(
        ["df", "-P", "-B1", str(storage_root), docker_root],
        cwd=REPO_ROOT,
        env=env,
    )
    return {
        "stage": stage,
        "storage_root": str(storage_root),
        "docker_root": docker_root,
        "df_p_b1_output": usage,
    }


def _execute_contract(args: Any) -> int:
    profile = _contract_profile(args.contract_profile)
    timeouts = profile["timeout"]
    reserve = _timeout_receipt(profile)
    run_dir = Path(args.run_dir)
    build_dir = Path(args.build_dir)
    temp_dir = Path(args.temp_dir)
    storage_root = Path(args.storage_root)
    receipt_path = run_dir / "receipt.json"
    receipt: dict[str, Any] = {
        "schema": profile["schema"],
        "contract_profile": args.contract_profile,
        "status": "running",
        "qualification_scope": profile["qualification_scope"],
        "qualification_claimed": False,
        "source": {
            "git_head": args.git_head,
            "github_sha": args.github_sha,
            "github_ref": args.github_ref,
            "repository": args.repository,
            "clean_checkout": True,
        },
        "storage": {
            "profile": STORAGE_PROFILE,
            "project_root": args.project_root,
            "storage_root": str(storage_root),
            "worktree_id": args.worktree_id,
            "build_dir": str(build_dir),
            "run_dir": str(run_dir),
            "temp_dir": str(temp_dir),
        },
        "route": {
            "kind": profile["route_kind"],
            "managed_runtime": False,
            "cpu_only": True,
            "cuda": False,
            "slepc": profile["uses_slepc"],
            "docker_dependency_build_jobs": DOCKER_BUILD_JOBS,
            "native_build_jobs": NATIVE_BUILD_JOBS,
            "metadata_timeout_seconds": METADATA_TIMEOUT_SECONDS,
            "docker_pull_timeout_seconds": DOCKER_PULL_TIMEOUT_SECONDS,
            "dependency_build_timeout_seconds": timeouts["dependency_build_seconds"],
            "native_build_test_timeout_seconds": timeouts["native_build_test_seconds"],
            "build_execution_timeout_minutes": timeouts["execution_minutes"],
            "finalization_reserve_minutes": reserve["finalization_reserve_minutes"],
            "orchestration_timeout_minutes": timeouts["orchestration_minutes"],
            "receipt_reserve_minutes": reserve["receipt_reserve_minutes"],
            "workflow_timeout_minutes": timeouts["workflow_minutes"],
        },
        "test": {
            "target": _test_targets(profile)[0]
            if len(profile["tests"]) == 1
            else _test_targets(profile),
            "ctest_regex": _ctest_regex(profile),
            "assertion_marker": profile["tests"][0]["marker"]
            if len(profile["tests"]) == 1
            else None,
            "assertion_markers": [test["marker"] for test in profile["tests"]],
            "expected_test_count": len(profile["tests"]),
            "assertion_marker_observed": False,
            "mfem_compile_gate_observed": False,
            "slepc_compile_gate_observed": False,
            "compile_gates_observed": {},
        },
        "disk_observations": [],
        "observation_errors": [],
        "failure_observation": None,
    }
    _write_json(receipt_path, receipt)

    status = "failed"
    failure: str | None = None
    native_execution_status = "not_started"
    native_build_dir = build_dir / "native"
    ctest_log_path = run_dir / "native-build-and-ctest.log"
    try:
        env = os.environ.copy()
        global _ORCHESTRATION_DEADLINE
        _ORCHESTRATION_DEADLINE = args.deadline_monotonic
        if env.get("GITHUB_ACTIONS") != "true":
            raise ContractRunError("Inner contract executor is not running in GitHub Actions")
        _storage_command("assert-lock", [], env=env)
        receipt["disk_observations"].append(
            _disk_observation(stage="before_image_build", storage_root=storage_root, env=env)
        )
        _write_json(receipt_path, receipt)
        for path in (build_dir, temp_dir):
            _validated_path(path, env=env)
        if build_dir.exists():
            raise ContractRunError(f"Refusing to reuse a CI build directory: {build_dir}")
        build_dir.mkdir(parents=True, exist_ok=False)
        temp_dir.mkdir(parents=True, exist_ok=False)
        _assert_source_identity(
            args.git_head, args.github_sha, env=env, stage="before Docker execution"
        )
        receipt["source"]["identity_verified_before_docker"] = True

        dockerfile_pins = _dockerfile_values()
        run_id = env["GITHUB_RUN_ID"]
        attempt = env["GITHUB_RUN_ATTEMPT"]
        image_tag = f"fullmag/fem-cpu-ci:{run_id}-{attempt}"
        slepc_build_arg = "ON" if profile["uses_slepc"] else "OFF"
        image_iid_path = build_dir / "image.iid"
        image_input_path = run_dir / "fem-cpu-image-build-inputs.json"
        slepc_image_input_path = run_dir / "fem-cpu-slepc-build-inputs.json"
        base_image_path = run_dir / "base-image.json"
        library_hash_path = run_dir / "dependency-library-hashes.txt"
        dockerfile_hash = _sha256_file(DOCKERFILE)
        dockerignore_hash = _sha256_file(DOCKERIGNORE)

        _run_logged(
            ["docker", "pull", "--platform", "linux/amd64", IMAGE_BASE],
            cwd=REPO_ROOT,
            env=env,
            log_path=run_dir / "base-image-pull.log",
            timeout_seconds=DOCKER_PULL_TIMEOUT_SECONDS,
        )
        base_image_text = _capture(
            ["docker", "image", "inspect", "--format", "{{json .RepoDigests}}", IMAGE_BASE],
            cwd=REPO_ROOT,
            env=env,
        )
        base_digests = json.loads(base_image_text)
        base_digest = next(
            (
                value
                for value in base_digests
                if isinstance(value, str)
                and re.search(r"(?:^|/)ubuntu@sha256:[0-9a-f]{64}$", value)
            ),
            None,
        )
        if base_digest is None:
            raise ContractRunError("Could not record the pulled Ubuntu base-image digest")
        _write_json(
            base_image_path,
            {"requested_tag": IMAGE_BASE, "observed_repo_digests": base_digests, "selected_digest": base_digest},
        )

        _run_logged(
            [
                "docker",
                "build",
                "--platform=linux/amd64",
                "--build-arg",
                f"FULLMAG_FEM_CPU_BUILD_JOBS={DOCKER_BUILD_JOBS}",
                "--build-arg",
                f"FULLMAG_FEM_CPU_WITH_SLEPC={slepc_build_arg}",
                "--iidfile",
                str(image_iid_path),
                "--file",
                str(DOCKERFILE),
                "--tag",
                image_tag,
                str(REPO_ROOT),
            ],
            cwd=REPO_ROOT,
            env=env,
            log_path=run_dir / "docker-image-build.log",
            timeout_seconds=timeouts["dependency_build_seconds"],
        )
        receipt["disk_observations"].append(
            _disk_observation(stage="after_image_build", storage_root=storage_root, env=env)
        )
        _write_json(receipt_path, receipt)
        image_id = image_iid_path.read_text(encoding="utf-8").strip()
        if not re.fullmatch(r"sha256:[0-9a-f]{64}", image_id):
            raise ContractRunError("Docker did not produce a canonical image ID")

        image_inputs_raw = _capture(
            [
                "docker",
                "run",
                "--rm",
                "--platform",
                "linux/amd64",
                "--entrypoint",
                "cat",
                image_tag,
                IMAGE_BUILD_INPUTS,
            ],
            cwd=REPO_ROOT,
            env=env,
        )
        image_inputs = json.loads(image_inputs_raw)
        _write_json(image_input_path, image_inputs)
        if (
            image_inputs.get("schema") != "fullmag.fem.cpu_image_build_inputs.v1"
            or image_inputs.get("mfem_ref") != dockerfile_pins["MFEM_REF"]
            or image_inputs.get("mfem_source_commit_expected")
            != dockerfile_pins["MFEM_SOURCE_COMMIT"]
            or image_inputs.get("mfem_source_commit_observed")
            != dockerfile_pins["MFEM_SOURCE_COMMIT"]
            or image_inputs.get("hypre_ref") != dockerfile_pins["HYPRE_REF"]
            or image_inputs.get("hypre_source_commit_expected")
            != dockerfile_pins["HYPRE_SOURCE_COMMIT"]
            or image_inputs.get("hypre_source_commit_observed")
            != dockerfile_pins["HYPRE_SOURCE_COMMIT"]
            or image_inputs.get("cmake_version") != dockerfile_pins["CMAKE_VERSION"]
            or image_inputs.get("dependency_build_jobs") != DOCKER_BUILD_JOBS
        ):
            raise ContractRunError("Built CPU image dependency receipt does not match its declared pins")

        slepc_inputs: dict[str, Any] | None = None
        if profile["uses_slepc"]:
            slepc_inputs_raw = _capture(
                [
                    "docker",
                    "run",
                    "--rm",
                    "--platform",
                    "linux/amd64",
                    "--entrypoint",
                    "cat",
                    image_tag,
                    SLEPC_IMAGE_BUILD_INPUTS,
                ],
                cwd=REPO_ROOT,
                env=env,
            )
            try:
                slepc_inputs = json.loads(slepc_inputs_raw)
            except json.JSONDecodeError as error:
                raise ContractRunError("CPU PETSc/SLEPc image receipt is invalid JSON") from error
            _write_json(slepc_image_input_path, slepc_inputs)
            expected_petsc_flags = [
                "--with-cc=mpicc",
                "--with-cxx=mpicxx",
                "--with-fc=mpifort",
                "COPTFLAGS=-O3",
                "CXXOPTFLAGS=-O3",
                "FOPTFLAGS=-O3",
                "--with-debugging=0",
                "--with-shared-libraries=1",
                "--with-scalar-type=real",
                "--with-precision=double",
                "--with-cuda=0",
                "--with-hip=0",
                "--with-sycl=0",
                "--with-opencl=0",
                "--with-blaslapack-lib=-lopenblas",
                "--download-mumps",
                "--download-scalapack",
                "--with-metis-dir=/opt/fullmag-metis",
                "--with-parmetis-dir=/opt/fullmag-metis",
                "--with-hypre=1",
                f"--with-hypre-dir={INSTALL_PREFIX}",
            ]
            expected_accelerators = {"cuda": False, "hip": False, "sycl": False, "opencl": False}
            if (
                slepc_inputs.get("schema") != "fullmag.fem.cpu_slepc_build_inputs.v1"
                or slepc_inputs.get("petsc_ref") != dockerfile_pins["PETSC_REF"]
                or slepc_inputs.get("petsc_source_commit_expected")
                != dockerfile_pins["PETSC_SOURCE_COMMIT"]
                or slepc_inputs.get("petsc_source_commit_observed")
                != dockerfile_pins["PETSC_SOURCE_COMMIT"]
                or slepc_inputs.get("petsc_version") != dockerfile_pins["PETSC_REF"][1:]
                or slepc_inputs.get("petsc_arch") != "arch-linux-cpu"
                or slepc_inputs.get("petsc_prefix") != INSTALL_PREFIX
                or slepc_inputs.get("petsc_configure_flags") != expected_petsc_flags
                or slepc_inputs.get("petsc_scalar_type") != "real"
                or slepc_inputs.get("petsc_precision") != "double"
                or slepc_inputs.get("petsc_accelerators") != expected_accelerators
                or slepc_inputs.get("petsc_use_real_double_macro") is not True
                or slepc_inputs.get("petsc_use_complex_macro") is not False
                or slepc_inputs.get("petsc_have_mumps") is not True
                or slepc_inputs.get("petsc_have_metis") is not True
                or slepc_inputs.get("petsc_have_parmetis") is not True
                or slepc_inputs.get("petsc_have_scalapack") is not True
                or not re.fullmatch(r"[0-9a-f]{64}", str(slepc_inputs.get("petscconf_sha256", "")))
                or not str(slepc_inputs.get("petsc_pkgconfig_dir", "")).startswith(INSTALL_PREFIX + "/")
                or slepc_inputs.get("slepc_ref") != dockerfile_pins["SLEPC_REF"]
                or slepc_inputs.get("slepc_source_commit_expected")
                != dockerfile_pins["SLEPC_SOURCE_COMMIT"]
                or slepc_inputs.get("slepc_source_commit_observed")
                != dockerfile_pins["SLEPC_SOURCE_COMMIT"]
                or slepc_inputs.get("slepc_version") != dockerfile_pins["SLEPC_REF"][1:]
                or slepc_inputs.get("slepc_patches") != ["slepc-3.24.3-krylov-residual-work.diff"]
                or slepc_inputs.get("slepc_prefix") != INSTALL_PREFIX
                or slepc_inputs.get("slepc_petsc_dir") != INSTALL_PREFIX
                or slepc_inputs.get("slepc_petsc_arch_environment_set") is not False
                or slepc_inputs.get("slepc_petsc_arch_environment_value") is not None
                or not re.fullmatch(
                    r"installed-arch-[a-zA-Z0-9_-]+",
                    str(slepc_inputs.get("slepc_resolved_build_arch", "")),
                )
                or slepc_inputs.get("slepc_resolved_build_arch_directory_verified") is not True
                or slepc_inputs.get("slepc_configure_flags") != [f"--prefix={INSTALL_PREFIX}"]
                or not str(slepc_inputs.get("slepc_pkgconfig_dir", "")).startswith(INSTALL_PREFIX + "/")
                or slepc_inputs.get("hypre_ref") != dockerfile_pins["HYPRE_REF"]
                or slepc_inputs.get("hypre_source_commit_expected")
                != dockerfile_pins["HYPRE_SOURCE_COMMIT"]
                or slepc_inputs.get("hypre_source_commit_observed")
                != image_inputs.get("hypre_source_commit_observed")
                or slepc_inputs.get("dependency_build_jobs") != DOCKER_BUILD_JOBS
            ):
                raise ContractRunError("CPU PETSc/SLEPc receipt differs from the pinned real-scalar profile")
            petscconf_text = _capture(
                [
                    "docker",
                    "run",
                    "--rm",
                    "--platform",
                    "linux/amd64",
                    "--entrypoint",
                    "cat",
                    image_tag,
                    f"{INSTALL_PREFIX}/include/petscconf.h",
                ],
                cwd=REPO_ROOT,
                env=env,
            )
            petscconf_macros = _parse_petscconf_macros(petscconf_text)

        library_paths = [
            "/opt/fullmag-deps/lib/libmfem.so",
            "/opt/fullmag-deps/lib/libHYPRE.so",
        ]
        if profile["uses_slepc"]:
            library_paths.extend(
                [
                    "/opt/fullmag-deps/lib/libpetsc.so",
                    "/opt/fullmag-deps/lib/libslepc.so",
                    "/opt/fullmag-deps/include/petscconf.h",
                ]
            )
        library_hashes = _capture(
            [
                "docker",
                "run",
                "--rm",
                "--platform",
                "linux/amd64",
                "--entrypoint",
                "sha256sum",
                image_tag,
                *library_paths,
            ],
            cwd=REPO_ROOT,
            env=env,
        )
        library_hash_path.write_text(library_hashes + "\n", encoding="utf-8")
        if not re.search(r"(?m)^[0-9a-f]{64}\s+.+libmfem\.so$", library_hashes):
            raise ContractRunError("MFEM library SHA-256 was not observed")
        if not re.search(r"(?m)^[0-9a-f]{64}\s+.+libHYPRE\.so$", library_hashes):
            raise ContractRunError("HYPRE library SHA-256 was not observed")
        if profile["uses_slepc"]:
            for library_name in ("libpetsc.so", "libslepc.so"):
                if not re.search(rf"(?m)^[0-9a-f]{{64}}\s+.+{re.escape(library_name)}$", library_hashes):
                    raise ContractRunError(f"{library_name} SHA-256 was not observed")
            petscconf_sha = next(
                line.split()[0]
                for line in library_hashes.splitlines()
                if line.rstrip().endswith("petscconf.h")
            )
            if petscconf_sha != slepc_inputs["petscconf_sha256"]:
                raise ContractRunError("PETSc config-header hash differs from the image build receipt")

        receipt["container"] = {
            "image_tag": image_tag,
            "image_id": image_id,
            "base_image_tag": IMAGE_BASE,
            "base_image_digest_observed": base_digest,
            "base_image_digest_mode": "observed_tag_resolution; Dockerfile base remains ubuntu:22.04",
            "dockerfile_sha256": dockerfile_hash,
            "dockerignore_sha256": dockerignore_hash,
            "mfem_ref": dockerfile_pins["MFEM_REF"],
            "mfem_source_commit_expected": dockerfile_pins["MFEM_SOURCE_COMMIT"],
            "mfem_source_commit_observed": image_inputs["mfem_source_commit_observed"],
            "mfem_library_sha256": next(
                line.split()[0]
                for line in library_hashes.splitlines()
                if line.rstrip().endswith("libmfem.so")
            ),
            "hypre_ref": dockerfile_pins["HYPRE_REF"],
            "hypre_source_commit_observed": image_inputs["hypre_source_commit_observed"],
            "hypre_library_sha256": next(
                line.split()[0]
                for line in library_hashes.splitlines()
                if line.rstrip().endswith("libHYPRE.so")
            ),
            "cmake_version": dockerfile_pins["CMAKE_VERSION"],
            "dependency_build_jobs": DOCKER_BUILD_JOBS,
            "image_build_output": "Image ID and dependency hashes are recorded in canonical Fullmag storage",
        }
        if profile["uses_slepc"]:
            if slepc_inputs is None:
                raise ContractRunError("CPU PETSc/SLEPc provider receipt was not captured")
            receipt["container"]["cpu_modal_provider"] = {
                **slepc_inputs,
                "petsc_config_macros": petscconf_macros,
                "library_sha256": {
                    library_name: next(
                        line.split()[0]
                        for line in library_hashes.splitlines()
                        if line.rstrip().endswith(library_name)
                    )
                    for library_name in ("libpetsc.so", "libslepc.so")
                },
            }
        _write_json(receipt_path, receipt)

        storage_relative_build = build_dir.relative_to(storage_root).as_posix()
        storage_relative_temp = temp_dir.relative_to(storage_root).as_posix()
        container_build_dir = f"/fullmag-storage/{storage_relative_build}/native"
        container_temp_dir = f"/fullmag-storage/{storage_relative_temp}"
        slepc_enabled = "ON" if profile["uses_slepc"] else "OFF"
        cmake_flags = [
            "-DCMAKE_BUILD_TYPE=Release",
            "-DCMAKE_EXPORT_COMPILE_COMMANDS=ON",
            "-DFULLMAG_ENABLE_CUDA=OFF",
            "-DFULLMAG_ENABLE_FEM_GPU=OFF",
            "-DFULLMAG_USE_MFEM_STACK=ON",
            f"-DFULLMAG_FEM_WITH_SLEPC={slepc_enabled}",
        ]
        if profile["uses_slepc"]:
            cmake_flags.append(f"-DCMAKE_PREFIX_PATH={INSTALL_PREFIX}")
        test_targets = _test_targets(profile)
        test_regex = _ctest_regex(profile)
        target_arguments = " ".join(shlex.quote(target) for target in test_targets)
        cmake_command = "cmake -S /workspace/native -B \"$FM_BUILD_DIR\" -G \"Unix Makefiles\" \\\n" + " \\\n".join(
            f"  {shlex.quote(flag)}" for flag in cmake_flags
        )
        provider_environment: list[str] = []
        container_environment = [
            ("FM_BUILD_DIR", container_build_dir),
            ("FM_TEMP_DIR", container_temp_dir),
            ("CMAKE_BUILD_PARALLEL_LEVEL", str(NATIVE_BUILD_JOBS)),
            ("FULLMAG_USE_MFEM_STACK", "ON"),
            ("FULLMAG_MANAGED_FEM_DEVICE", "cpu"),
            ("FULLMAG_FEM_REQUIRE_GPU", "0"),
            ("FULLMAG_FEM_REQUIRE_CEED", "0"),
            ("FULLMAG_FEM_WITH_SLEPC", slepc_enabled),
        ]
        if profile.get("quadratic_fixtures") or profile.get("measurement_bundle"):
            source_path = run_dir / "cpu-source.json"
            _capture([
                sys.executable, "-B", "scripts/capture_source_snapshot_identity.py",
                "--repo-root", str(REPO_ROOT), "--ignore-non-runtime-dirty", "--output", str(source_path),
            ], cwd=REPO_ROOT, env=env)
            source = json.loads(source_path.read_text(encoding="utf-8"))
            if source["head_commit_full"] != args.git_head or source["source_snapshot_dirty"]:
                raise ContractRunError("CPU source snapshot does not match the pinned clean checkout")
            container_environment.extend([
                ("FM_RUN_DIR", f"/fullmag-storage/{run_dir.relative_to(storage_root).as_posix()}"),
                ("FULLMAG_SOURCE_GIT_COMMIT", args.git_head),
                ("FULLMAG_SOURCE_WORKTREE_STATE", "clean"),
                ("FULLMAG_SOURCE_SNAPSHOT_SHA256", source["source_snapshot_sha256"]),
            ])
        dense_oracle_enabled = args.contract_profile == "floquet-modal-slepc"
        receipt["diagnostic_configuration"] = {
            "floquet_dense_oracle_enabled": dense_oracle_enabled,
            "floquet_factor_phase_logging_requested": dense_oracle_enabled,
            "floquet_factor_matrix_snapshot_requested": dense_oracle_enabled,
            "petsc_info_options_requested": "-info :mat:self" if dense_oracle_enabled else None,
            "scope": "bounded native fixture diagnosis; not production qualification",
        }
        if dense_oracle_enabled:
            container_environment.append(("FULLMAG_FLOQUET_DENSE_ORACLE", "1"))
            container_environment.append(("FULLMAG_FLOQUET_FACTOR_PHASE_LOG", "1"))
            container_environment.append(("FULLMAG_FLOQUET_FACTOR_MATRIX_SNAPSHOT", "1"))
            container_environment.append(("PETSC_OPTIONS", "-info :mat:self"))
        _write_json(receipt_path, receipt)
        library_dir = f"{INSTALL_PREFIX}/lib"
        if profile["uses_slepc"]:
            provider_environment = [
                f"export PETSC_DIR={INSTALL_PREFIX} SLEPC_DIR={INSTALL_PREFIX}",
                f"export PKG_CONFIG_PATH={INSTALL_PREFIX}/lib/pkgconfig:{INSTALL_PREFIX}/lib64/pkgconfig",
            ]
            container_environment.extend(
                [
                    ("PETSC_DIR", INSTALL_PREFIX),
                    ("SLEPC_DIR", INSTALL_PREFIX),
                    ("PKG_CONFIG_PATH", f"{INSTALL_PREFIX}/lib/pkgconfig:{INSTALL_PREFIX}/lib64/pkgconfig"),
                ]
            )
            library_dir += f":{INSTALL_PREFIX}/lib64"
        inner_script = "\n".join(
            [
                "set -euo pipefail",
                'mkdir -p "$FM_BUILD_DIR" "$FM_TEMP_DIR"',
                'export TMPDIR="$FM_TEMP_DIR" TEMP="$FM_TEMP_DIR" TMP="$FM_TEMP_DIR"',
                *provider_environment,
                cmake_command,
                f'cmake --build "$FM_BUILD_DIR" --target {target_arguments} --parallel {NATIVE_BUILD_JOBS}',
                f'export LD_LIBRARY_PATH="$FM_BUILD_DIR/backends/fem:{library_dir}${{LD_LIBRARY_PATH:+:$LD_LIBRARY_PATH}}"',
                f'ctest --test-dir "$FM_BUILD_DIR/backends/fem" --output-on-failure --verbose --no-tests=error -R {shlex.quote(test_regex)}',
                *_post_ctest_checks(profile),
                "",
            ]
        )
        docker_run_command = [
            "docker",
            "run",
            "--rm",
            "--platform",
            "linux/amd64",
            "--cpus=2",
            "--mount",
            f"type=bind,source={REPO_ROOT},target=/workspace,readonly",
            "--mount",
            f"type=bind,source={storage_root},target=/fullmag-storage",
            "--workdir",
            "/workspace",
        ]
        for name, value in container_environment:
            docker_run_command.extend(["--env", f"{name}={value}"])
        docker_run_command.extend([image_tag, "bash", "-lc", inner_script])
        native_execution_status = "running"
        try:
            _run_logged(
                docker_run_command,
                cwd=REPO_ROOT,
                env=env,
                log_path=ctest_log_path,
                timeout_seconds=timeouts["native_build_test_seconds"],
            )
        except CommandTimeout:
            native_execution_status = "timed_out_or_not_started"
            raise
        except ContractRunError:
            native_execution_status = "returned_nonzero"
            raise
        except Exception:
            native_execution_status = "execution_error"
            raise
        else:
            native_execution_status = "returned_zero"
        receipt["disk_observations"].append(
            _disk_observation(stage="after_native_build_and_ctest", storage_root=storage_root, env=env)
        )
        _write_json(receipt_path, receipt)

        cache = _parse_cache(native_build_dir / "CMakeCache.txt")
        expected_cache = dict(COMMON_CACHE_OPTIONS)
        expected_cache["FULLMAG_FEM_WITH_SLEPC"] = slepc_enabled
        if profile["uses_slepc"]:
            expected_cache["CMAKE_PREFIX_PATH"] = INSTALL_PREFIX
        observed_cache = {name: cache.get(name) for name in expected_cache}
        if observed_cache != expected_cache:
            raise ContractRunError(f"CMake cache differs from {args.contract_profile}: {observed_cache}")
        compile_gates = _verify_compile_gates(
            native_build_dir / "compile_commands.json",
            tests=profile["tests"],
        )
        if not all(compile_gates.values()):
            raise ContractRunError("Contract test source lacks required CPU MFEM/SLEPc compile definitions")
        test_log = ctest_log_path.read_text(encoding="utf-8", errors="replace")
        missing_markers = [
            test["marker"]
            for test in profile["tests"]
            if test["marker"] not in test_log
        ]
        if missing_markers:
            raise ContractRunError(
                "CTest passed without all post-assertion markers: " + ", ".join(missing_markers)
            )
        expected_test_count = len(profile["tests"])
        if not re.search(
            rf"(?m)100% tests passed, 0 tests failed out of {expected_test_count}",
            test_log,
        ):
            raise ContractRunError(
                f"CTest output does not report exactly {expected_test_count} passing contracts"
            )
        if profile.get("rust_targets"):
            expected = [case for _, cases in profile["rust_targets"] for case in cases]
            observed = _rust_passes(profile, test_log)
            if observed != expected:
                raise ContractRunError("Missing or repeated native Rust CPU tests: " +
                                       ", ".join(case for case in expected if case not in observed))
            receipt["test"]["rust_native_cpu"] = {
                "profile": "test",
                "targets": [target for target, _ in profile["rust_targets"]],
                "library_sha256": _sha256_file(native_build_dir / "backends/fem/libfullmag_fem.so"),
                "exact_passes": observed,
            }
        if profile.get("quadratic_fixtures"):
            report_path = run_dir / "curved-geometry" / "comparison.json"
            comparisons = json.loads(report_path.read_text(encoding="utf-8"))
            if set(comparisons) != set(profile["quadratic_fixtures"]) or any(
                "failure" in item or not item.get("checks") for item in comparisons.values()
            ):
                raise ContractRunError("Incomplete curved CPU response comparison")
            receipt["test"]["quadratic_fixtures"] = {
                "names": list(comparisons), "report_sha256": _sha256_file(report_path),
                "fixtures_sha256": _sha256_file(report_path.with_name("fixtures.tar")),
                "cli_sha256": _sha256_file(native_build_dir / "cargo-test/debug/fullmag"),
            }
        _assert_source_identity(
            args.git_head, args.github_sha, env=env, stage="after native build and CTest"
        )
        receipt["source"]["identity_verified_after_test"] = True

        _write_json(
            run_dir / "cmake-configuration.json",
            {
                "cache_options": observed_cache,
                "compile_definitions_observed": compile_gates,
                "targets": test_targets,
                "native_build_jobs": NATIVE_BUILD_JOBS,
                "ctest_regex": test_regex,
                "assertion_markers_observed": [test["marker"] for test in profile["tests"]],
                "slepc_provider_profile": profile["uses_slepc"],
            },
        )
        receipt["test"].update(
            status="passed",
            assertion_marker_observed=True,
            mfem_compile_gate_observed=True,
            slepc_compile_gate_observed=profile["uses_slepc"],
            compile_gates_observed=compile_gates,
            assertion_markers_observed=[test["marker"] for test in profile["tests"]],
            ctest_exit_code=0,
            ctest_passed_count=expected_test_count,
            cmake_options=observed_cache,
        )
        status = "passed"
    except Exception as error:  # Preserve failure receipt and original logs.
        failure = f"{type(error).__name__}: {error}"
        receipt["error"] = failure
        receipt["test"].setdefault("status", "failed")
        if isinstance(error, CommandTimeout):
            receipt["timeout"] = {
                "command": error.command,
                "timeout_seconds": error.timeout_seconds,
                "log_path": str(error.log_path) if error.log_path else None,
            }
        try:
            _record_failure_observation(
                receipt,
                profile=profile,
                compile_commands=native_build_dir / "compile_commands.json",
                ctest_log=ctest_log_path,
                execution_status=native_execution_status,
            )
        except Exception as observation_error:
            receipt.setdefault("observation_errors", []).append(
                f"failure_observation: {type(observation_error).__name__}: {observation_error}"
            )
            receipt["failure_observation"] = {
                "primary_error": failure,
                "qualification_claimed": False,
                "execution": {
                    "status": native_execution_status,
                    "qualification_claimed": False,
                },
                "compile_commands": {
                    "status": "observation_error",
                    "path": (native_build_dir / "compile_commands.json").name,
                    "reason": "failure observation could not inspect the compile database",
                    "compile_gates": None,
                    "all_required_gates_passed": None,
                },
                "ctest": {
                    "status": "observation_error",
                    "path": ctest_log_path.name,
                    "reason": "failure observation could not inspect the CTest log",
                    "activity_observed": None,
                    "start_markers_observed": None,
                    "terminal_summary": None,
                    "test_results": None,
                    "observed_counts": None,
                    "qualification_claimed": False,
                },
                "qualification_claimed": False,
            }
        print(f"[{profile['slug']}] {failure}", file=sys.stderr, flush=True)
    finally:
        receipt["status"] = status
        if failure:
            receipt["error"] = failure
        _write_json(receipt_path, receipt)
    return 0 if status == "passed" else 1


def _orchestrate(contract_profile: str) -> int:
    global _ORCHESTRATION_DEADLINE
    profile = _contract_profile(contract_profile)
    timeouts = profile["timeout"]
    reserve = _timeout_receipt(profile)
    slug = profile["slug"]
    started_at = time.monotonic()
    _ORCHESTRATION_DEADLINE = started_at + timeouts["orchestration_minutes"] * 60
    execution_deadline = started_at + timeouts["execution_minutes"] * 60
    env = _require_github_host()
    head = _git("-C", str(REPO_ROOT), "rev-parse", "HEAD")
    github_sha = env.get("GITHUB_SHA", "")
    _assert_source_identity(head, github_sha, env=env, stage="before storage preflight")
    repository = env.get("GITHUB_REPOSITORY", "")
    run_id = env["GITHUB_RUN_ID"]
    attempt = env["GITHUB_RUN_ATTEMPT"]
    task_id = f"{slug}-{run_id}-{attempt}"
    owner = f"github-actions:{repository}:{run_id}.{attempt}"
    layout, env = _prepare_storage(env)
    storage_root = Path(layout["storage_root"])
    build_dir = Path(layout["build_root"]) / f"{slug}-{run_id}-{attempt}"
    run_dir = Path(layout["runs_root"]) / slug / f"{run_id}-{attempt}"
    temp_dir = Path(layout["temp_root"]) / f"{slug}-{run_id}-{attempt}"
    for path in (build_dir, run_dir, temp_dir):
        _validated_path(path, env=env)

    _owner_action(
        "register",
        env=env,
        task_id=task_id,
        owner=owner,
        purpose=(
            f"Run the GitHub-hosted {contract_profile} source contract; "
            "next step: upload the receipt and review the single-target result."
        ),
    )
    owner_finished = [False]

    def finish_interrupted_owner() -> None:
        if not owner_finished[0]:
            try:
                _owner_action(
                    "finish",
                    env=env,
                    task_id=task_id,
                    owner=owner,
                    purpose=(
                        "GitHub Actions contract orchestration exited before its terminal receipt; "
                        "next step: inspect the workflow logs and reconcile the receipt."
                    ),
                    state=HOSTED_OWNER_FINAL_STATE,
                )
                owner_finished[0] = True
            except Exception as error:
                print(
                    f"[{slug}] could not finish storage owner: {error}",
                    file=sys.stderr,
                    flush=True,
                )
                if isinstance(error, CommandTimeout) and run_dir is not None:
                    receipt_path = run_dir / "receipt.json"
                    if receipt_path.is_file():
                        try:
                            receipt = json.loads(receipt_path.read_text(encoding="utf-8"))
                            receipt["timeout"] = {
                                "command": error.command,
                                "timeout_seconds": error.timeout_seconds,
                                "log_path": str(error.log_path) if error.log_path else None,
                            }
                            receipt.setdefault("storage", {})["owner_finish_recorded"] = False
                            _write_json(receipt_path, receipt)
                        except Exception:
                            pass
        if run_dir is not None and run_dir.is_dir():
            receipt_path = run_dir / "receipt.json"
            if receipt_path.is_file():
                try:
                    receipt = json.loads(receipt_path.read_text(encoding="utf-8"))
                    receipt.setdefault("storage", {}).update(
                        owner_state=HOSTED_OWNER_FINAL_STATE,
                        owner_finish_recorded=owner_finished[0],
                    )
                    if receipt.get("status") == "queued":
                        receipt["status"] = "failed"
                        receipt["error"] = "Orchestration exited before the managed test command completed"
                    _write_json(receipt_path, receipt)
                except Exception as error:
                    print(
                        f"[{slug}] could not finalize receipt: {error}",
                        file=sys.stderr,
                        flush=True,
                    )

    atexit.register(finish_interrupted_owner)
    run_dir.mkdir(parents=True, exist_ok=False)
    _append_github_file("GITHUB_OUTPUT", f"evidence_dir={run_dir}")
    output = {
        "schema": profile["schema"],
        "contract_profile": contract_profile,
        "status": "queued",
        "qualification_scope": profile["qualification_scope"],
        "qualification_claimed": False,
        "source": {
            "git_head": head,
            "github_sha": github_sha,
            "github_ref": env.get("GITHUB_REF"),
            "repository": repository,
            "clean_checkout": True,
            "identity_verified_before_storage": True,
        },
        "timeouts": {
            "orchestration_started_monotonic": started_at,
            "orchestration_deadline_monotonic": _ORCHESTRATION_DEADLINE,
            "orchestration_timeout_minutes": timeouts["orchestration_minutes"],
            "execution_timeout_minutes": timeouts["execution_minutes"],
            "finalization_reserve_minutes": reserve["finalization_reserve_minutes"],
            "receipt_reserve_minutes": reserve["receipt_reserve_minutes"],
            "workflow_timeout_minutes": timeouts["workflow_minutes"],
        },
        "storage": {
            "profile": STORAGE_PROFILE,
            "project_root": layout["project_root"],
            "storage_root": str(storage_root),
            "worktree_id": layout["worktree_id"],
            "build_dir": str(build_dir),
            "run_dir": str(run_dir),
            "temp_dir": str(temp_dir),
            "task_id": task_id,
            "owner": owner,
        },
    }
    _write_json(run_dir / "receipt.json", output)
    _write_json(
        run_dir / "preflight.json",
        {
            "schema": profile["preflight_schema"],
            "contract_profile": contract_profile,
            "resolver_profile": layout["profile"],
            "project_root": layout["project_root"],
            "storage_root": layout["storage_root"],
            "build_storage_root": layout["build_storage_root"],
            "managed_ext4": layout["managed_ext4"],
            "worktree_id": layout["worktree_id"],
        },
    )
    command = [
        sys.executable,
        str(STORAGE_CLI),
        "run",
        "--repo-root",
        str(REPO_ROOT),
        "--profile",
        STORAGE_PROFILE,
        "--",
        sys.executable,
        str(Path(__file__).resolve()),
        "--execute",
        "--contract-profile",
        contract_profile,
        "--run-dir",
        str(run_dir),
        "--build-dir",
        str(build_dir),
        "--temp-dir",
        str(temp_dir),
        "--storage-root",
        str(storage_root),
        "--worktree-id",
        str(layout["worktree_id"]),
        "--project-root",
        str(layout["project_root"]),
        "--git-head",
        head,
        "--github-sha",
        github_sha,
        "--github-ref",
        env.get("GITHUB_REF", ""),
        "--repository",
        repository,
        "--deadline-monotonic",
        f"{execution_deadline:.9f}",
    ]
    run_log = run_dir / "managed-storage-run.log"
    run_status = 1
    orchestration_timeout: CommandTimeout | None = None
    try:
        outer_timeout = execution_deadline - time.monotonic()
        if outer_timeout <= 0:
            raise CommandTimeout("managed-storage-run", 0.0, run_log)
        with run_log.open("xb") as log:
            result = subprocess.run(
                command,
                cwd=REPO_ROOT,
                env=env,
                check=False,
                stdout=log,
                stderr=subprocess.STDOUT,
                timeout=outer_timeout,
            )
        run_status = result.returncode
    except CommandTimeout as error:
        orchestration_timeout = error
        output["error"] = str(error)
        output["timeout"] = {
            "command": error.command,
            "timeout_seconds": error.timeout_seconds,
            "log_path": str(error.log_path) if error.log_path else None,
        }
        run_status = 124
    except subprocess.TimeoutExpired as error:
        orchestration_timeout = CommandTimeout(
            "managed-storage-run", float(error.timeout or 0.0), run_log
        )
        output["error"] = str(orchestration_timeout)
        output["timeout"] = {
            "command": orchestration_timeout.command,
            "timeout_seconds": orchestration_timeout.timeout_seconds,
            "log_path": str(run_log),
        }
        run_status = 124
    except Exception as error:
        output["error"] = f"{type(error).__name__}: {error}"
        run_status = 1

    receipt_path = run_dir / "receipt.json"
    if receipt_path.is_file():
        try:
            receipt = json.loads(receipt_path.read_text(encoding="utf-8"))
        except (OSError, json.JSONDecodeError):
            receipt = output
            receipt["error"] = "Inner executor left an unreadable receipt"
    else:
        receipt = output
        receipt["error"] = "Managed storage runner did not produce an execution receipt"
    if orchestration_timeout is not None:
        receipt["status"] = "failed"
        receipt["timeout"] = {
            "command": orchestration_timeout.command,
            "timeout_seconds": orchestration_timeout.timeout_seconds,
            "log_path": str(orchestration_timeout.log_path) if orchestration_timeout.log_path else None,
        }
    post_run_identity_error = None
    try:
        _assert_source_identity(head, github_sha, env=env, stage="after managed test execution")
        receipt.setdefault("source", {})["identity_verified_after_managed_run"] = True
    except Exception as error:
        post_run_identity_error = f"{type(error).__name__}: {error}"
        receipt.setdefault("source", {})["identity_verified_after_managed_run"] = False
        receipt["source"]["identity_error"] = post_run_identity_error
        if isinstance(error, CommandTimeout):
            receipt["timeout"] = {
                "command": error.command,
                "timeout_seconds": error.timeout_seconds,
                "log_path": str(error.log_path) if error.log_path else None,
            }
    passed = (
        run_status == 0
        and receipt.get("status") == "passed"
        and post_run_identity_error is None
    )
    owner_finish_recorded = False
    finish_error = None
    finish_exception: Exception | None = None
    try:
        _owner_action(
            "finish",
            env=env,
            task_id=task_id,
            owner=owner,
            purpose=(
                f"GitHub Actions source-contract status={receipt.get('status', 'failed')}; "
                "next step: retain the uploaded receipt and act on its test result."
            ),
            state=HOSTED_OWNER_FINAL_STATE,
        )
        owner_finish_recorded = True
        owner_finished[0] = True
    except Exception as error:
        finish_exception = error
        finish_error = f"{type(error).__name__}: {error}"
        passed = False
    receipt.setdefault("storage", {}).update(
        owner_state=HOSTED_OWNER_FINAL_STATE,
        owner_finish_recorded=owner_finish_recorded,
    )
    if finish_error:
        receipt["storage"]["owner_finish_error"] = finish_error
    if isinstance(finish_exception, CommandTimeout):
        receipt["timeout"] = {
            "command": finish_exception.command,
            "timeout_seconds": finish_exception.timeout_seconds,
            "log_path": str(finish_exception.log_path) if finish_exception.log_path else None,
        }
    if not passed:
        receipt["status"] = "failed"
    if not passed and "error" not in receipt:
        receipt["error"] = finish_error or post_run_identity_error or "Contract execution did not pass"
    receipt.setdefault("timeouts", {}).update(
        elapsed_seconds=time.monotonic() - started_at,
        build_execution_timeout_minutes=timeouts["execution_minutes"],
        finalization_reserve_minutes=reserve["finalization_reserve_minutes"],
        orchestration_deadline_monotonic=_ORCHESTRATION_DEADLINE,
        receipt_reserve_minutes=reserve["receipt_reserve_minutes"],
    )
    _write_json(receipt_path, receipt)
    print(f"MFEM CPU {contract_profile} contract evidence: {run_dir}", flush=True)
    return 0 if passed else 1


def _parse_args(argv: list[str] | None = None) -> Any:
    import argparse

    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--execute", action="store_true", help=argparse.SUPPRESS)
    parser.add_argument(
        "--contract-profile",
        choices=tuple(CONTRACT_PROFILES),
        default="positive-mass",
    )
    parser.add_argument("--run-dir")
    parser.add_argument("--build-dir")
    parser.add_argument("--temp-dir")
    parser.add_argument("--storage-root")
    parser.add_argument("--worktree-id")
    parser.add_argument("--project-root")
    parser.add_argument("--git-head")
    parser.add_argument("--github-sha")
    parser.add_argument("--github-ref")
    parser.add_argument("--repository")
    parser.add_argument("--deadline-monotonic", type=float)
    return parser.parse_args(argv)


def main(argv: list[str] | None = None) -> int:
    args = _parse_args(argv)
    if args.execute:
        required = (
            "run_dir",
            "build_dir",
            "temp_dir",
            "storage_root",
            "worktree_id",
            "project_root",
            "git_head",
            "github_sha",
            "github_ref",
            "repository",
        )
        if any(not getattr(args, name) for name in required) or args.deadline_monotonic is None:
            print(f"[{_contract_profile(args.contract_profile)['slug']}] incomplete managed execution context", file=sys.stderr)
            return 2
        return _execute_contract(args)
    try:
        return _orchestrate(args.contract_profile)
    except Exception as error:
        print(f"[{_contract_profile(args.contract_profile)['slug']}] {type(error).__name__}: {error}", file=sys.stderr)
        return 1


if __name__ == "__main__":
    raise SystemExit(main())
