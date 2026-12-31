#!/usr/bin/env bash
set -euo pipefail

python -B scripts/test_fullmag_docker_runtime.py -v
python -B scripts/test_fem_cpu_hypre_host_policy.py -v
python -B scripts/test_docker_backend_dev.py -v
python -B scripts/test_docker_diagnostic_source_checks.py -v
python -B scripts/test_docker_volume_preowner_probe_stop.py -v
python -B scripts/test_backend_native_contracts.py -v
python -B scripts/test_docker_native_contract_integration.py -v
python -B -m unittest scripts.test_analyze_accepted_cuda_trace -v
PYTHONPATH=scripts python -B -m unittest -v test_docker_engine_inventory
PYTHONPATH=scripts python -B -m unittest -v test_docker_storage_inventory
PYTHONPATH=scripts python -B -m unittest -v test_docker_group_close test_docker_group_preservation
PYTHONPATH=scripts python -B -m unittest -v test_backend_package_metrics
PYTHONPATH=scripts python -B -m unittest -v test_backend_package_profile
PYTHONPATH=scripts python -B -m unittest -v test_backend_package_trial
PYTHONPATH=scripts python -B -m unittest -v test_backend_package_aliases
PYTHONPATH=scripts python -B -m unittest -v test_backend_dev_inputs
PYTHONPATH=scripts python -B -m unittest -v test_docker_storage_writers test_podman_storage_readback test_podman_storage_performance
# Desktop release targets are checkout-specific and locked through export.
PYTHONPATH=scripts python -B -m unittest -v \
  test_desktop_linux_podman.PodmanDesktopScriptsTests.test_target_identity_lock_image_inputs_and_volume_ownership \
  test_desktop_linux_podman.PodmanDesktopScriptsTests.test_desktop_export_lock_covers_the_entire_container_script
PYTHONPATH=scripts python -B -m unittest -v test_docker_toolchain_catalog
PYTHONPATH=scripts python -B -m unittest -v test_docker_volume_verification_interrupted
PYTHONPATH=scripts python -B -m unittest -v test_docker_nf_common_volume test_docker_boris_host_admission
# The full GSG study uses operator-owned mesh inputs outside the git checkout.
PYTHONPATH=scripts python -B -m unittest -v \
  test_docker_gsg_reference \
  test_docker_gsg_mesh_preparation.JunctionPreparationTests.test_prepared_request_readback_rejects_replaced_compact_mesh \
  test_docker_gsg_mesh_preparation.JunctionPreparationTests.test_retained_host_receipt_does_not_claim_old_input_validation \
  test_docker_gsg_mesh_preparation.JunctionPreparationTests.test_guest_output_cannot_escape_through_an_intermediate_directory \
  test_docker_gsg_mesh_preparation.JunctionPreparationTests.test_lost_client_retains_pending_and_never_retries \
  test_docker_gsg_mesh_preparation.JunctionPreparationTests.test_absent_reap_proof_after_client_exit_retains_pending \
  test_docker_gsg_mesh_preparation.JunctionPreparationTests.test_missing_guest_completion_preserves_bootstrap_error_and_pending_lease
PYTHONPATH=scripts python -B -m unittest -v test_rkky_summary
PYTHONPATH=scripts python -B -m unittest -v test_verify_mtj_qualification
PYTHONPATH=scripts python -B -m unittest -v test_mtj_authoring_parameter_parity
PYTHONPATH=scripts python -B -m unittest -v test_docker_volume_cache_maintenance test_docker_worktree_images test_docker_disk_budget test_podman_admission test_podman_storage_watch
python -B scripts/test_docker_shared_build_storage.py -v
python -B scripts/test_backend_shared_store.py -v
python -B scripts/test_backend_shared_integration.py -v
python -B scripts/test_backend_shared_recovery.py -v
python -B scripts/test_backend_group_retirement.py -v
python -B scripts/test_backend_compiler_cache.py -v
python -B scripts/test_docker_backend_volume_cache.py -v
python -B scripts/test_docker_group_backend_cache.py -v
python -B scripts/test_backend_auto_maintenance.py -v
python -B scripts/test_docker_helper_source.py -v
python -B scripts/test_backend_package_backup_retirement.py -v
python -B scripts/test_docker_cache_retirement.py -v
python -B scripts/test_docker_worktree_finish.py -v
python -B scripts/test_docker_backend_live_source.py -v
python -B scripts/test_docker_candidate_retirement.py -v
python -B scripts/test_docker_operator_capability.py -v
python -B scripts/test_docker_build_control_cache_admission.py -v
python -B scripts/test_docker_activation_history_policy.py -v
python -B scripts/test_docker_activation_history_reader.py -v
python -B scripts/test_docker_activation_history_storage.py -v
python -B scripts/test_docker_activation_history_inventory.py -v
python -B scripts/test_docker_activation_history_cli.py -v
python -B scripts/test_docker_activation_history_admission.py -v
python -B scripts/test_docker_activation_history_output.py -v
python -B scripts/test_docker_activation_history_references.py -v
python -B scripts/test_docker_container_runtime_recovery.py -v
python -B scripts/test_docker_pending_admission_build.py -v
python -B scripts/test_docker_dev_recovery_build.py -v
python -B scripts/test_docker_volume_claimed_interruption.py -v
PYTHONPATH=scripts python -B -m unittest -v test_docker_observed_exit test_docker_observed_exit_settlement test_docker_volume_stop_diagnostic_relay
python -B scripts/test_docker_volume_no_spawn_cancellation.py -v
python -B scripts/test_docker_volume_container_recovery.py -v
python -B scripts/test_linux_native_device_preparation.py -v
python -B scripts/test_docker_linux_host_readmission.py -v
python -B scripts/test_docker_isolated_sqlite_snapshot.py -v
python -B scripts/test_docker_isolated_snapshot_copy.py -v
python -B scripts/test_docker_isolated_snapshot_namespace.py -v
python -B scripts/test_docker_isolated_session_recovery.py -v
python -B scripts/test_docker_isolated_stopped_predecessor.py -v
python -B scripts/test_docker_isolated_sqlite_fence.py -v
python -B scripts/test_docker_isolated_control_snapshot.py -v
python -B scripts/test_docker_isolated_control_prepare.py -v
python -B scripts/test_runtime_service_snapshot.py -v
python -B scripts/test_docker_volume_abrupt_stop_recovery.py -v
python -B scripts/test_docker_volume_bootstrap_recovery.py -v
python -B scripts/test_docker_volume_bootstrap_frontend_stop.py -v
python -B scripts/test_docker_windows_bind_isolation.py -v
python -B scripts/test_docker_prepare_container_recovery.py -v
python -B scripts/test_docker_foreign_bind_identity.py -v
python -B scripts/test_docker_stopped_network.py -v
python -B scripts/test_docker_bind_overlap_probe.py -v
python -B scripts/test_runtime_service_terminal_container_recovery.py -v
python -B scripts/test_docker_volume_empty_quarantine.py -v
python -B scripts/test_docker_volume_failed_bootstrap_quarantine.py -v
python -B scripts/test_docker_volume_retire_stopped.py -v
python -B scripts/test_docker_completed_cache_reconcile.py -v
python -B scripts/test_docker_volume_preparation_abort_archive.py -v
python -B scripts/test_docker_volume_dev_runtime_state.py -v
python -B scripts/test_docker_preaccepted_clock.py -v
python -B -m unittest discover -s scripts/benchmarks -p test_fdm_regions_interaction_abi_checks.py -v
python -B -m unittest discover -s scripts/benchmarks -p test_fdm_regions_pbc_abi_checks.py -v
python -B scripts/test_docker_volume_dev_cancelled_activation.py -v
python -B scripts/test_docker_volume_readiness_receipt.py -v
python -B scripts/test_docker_volume_stop_failed.py -v
python -B scripts/test_docker_volume_stop_bootstrap.py -v
python -B scripts/test_docker_volume_lost_state.py -v
python -B scripts/test_docker_volume_oom_snapshot_identity.py -v
python -B scripts/test_docker_volume_no_spawn_loader_reconcile.py -v
python -B scripts/test_docker_volume_linux_supervision_stop.py -v
python -B scripts/test_docker_volume_cancelled_recovery_archive.py -v
python -B scripts/test_docker_volume_cold_budget_restore.py -v
python -B scripts/test_docker_volume_drained_writer.py -v
python -B scripts/test_docker_terminal_observation_lifecycle.py -v
python -B scripts/test_docker_terminal_observation_producer.py -v
python -B scripts/test_docker_terminal_observation_exit.py -v
python -B scripts/test_docker_volume_ownerless_terminal_receipts.py -v
python -B scripts/test_docker_volume_resumed_budget_proof.py -v
python -B scripts/test_docker_volume_resumed_budget_projection.py -v
python -B scripts/test_docker_volume_activation_reconcile.py -v
python -B scripts/test_docker_volume_offline_reconcile.py -v
python -B -m unittest discover -s scripts -p test_docker_volume_idle_restart_interrupted.py -v
python -B scripts/test_docker_offline_shared_consumers.py -v
python -B scripts/test_docker_native_failed_recreate.py -v
python -B scripts/test_docker_retained_recovery_context.py -v
python -B scripts/test_runtime_service_successor.py -v
python -B scripts/test_runtime_service_recovery_busy_retry.py -v
python -B scripts/test_docker_dev_owned_control.py -v
python -B scripts/test_docker_dev_host.py -v
python -B scripts/test_docker_dev_storage.py -v
python -B scripts/test_docker_dev_up.py -v
python -B scripts/test_docker_script_output_mounts.py -v
python -B scripts/test_docker_script_output_permissions.py -v
python -B scripts/test_docker_script_output_source.py -v
python -B scripts/test_docker_volume_idle_stop.py -v
python -B scripts/test_docker_volume_native_terminal_stop.py -v
python -B scripts/test_docker_volume_prelaunch_failure_stop.py -v
python -B scripts/test_docker_volume_empty_api_abort.py -v
python -B scripts/test_docker_dev_defaults.py -v
python -B scripts/test_fullmag_results_archive.py -v
python -B scripts/test_docker_dev_run_script.py -v
python -B scripts/test_docker_dev_run_observer.py -v
python -B scripts/test_just_foreground_script_shell.py -v
python -B scripts/test_docker_dev_recreate.py -v
python -B scripts/test_docker_volume_pre_admission_recreate.py -v
python -B scripts/test_docker_volume_pre_admission_selector.py -v
python -B scripts/test_docker_volume_pre_admission_integration.py -v
python -B scripts/test_docker_volume_post_build_generation.py -v
python -B scripts/test_docker_volume_post_build_integration.py -v
python -B scripts/test_docker_volume_pending_continuation.py -v
python -B scripts/test_docker_volume_pending_resume.py -v
python -B scripts/test_docker_prestart_resume.py -v
python -B scripts/test_docker_volume_prestart_recovery.py -v
python -B scripts/test_docker_terminal_prestart_recovery.py -v
python -B scripts/test_docker_frontend_frozen_recovery.py -v
python -B scripts/test_docker_helper_source_transition.py -v
python -B scripts/test_just_development_recovery_shell.py -v
python -B scripts/test_docker_volume_reconcile.py -v
python -B scripts/test_docker_volume_resume_layout_refusal.py -v
python -B scripts/test_docker_volume_network_failure_reconcile.py -v
python -B scripts/test_docker_volume_recreated_network_history.py -v
python -B scripts/test_docker_dev_network.py -v
python -B scripts/test_docker_volume_development_interrupted.py -v
python -B scripts/test_docker_volume_resume_interrupted.py -v
python -B scripts/test_linux_native_readmission.py -v
python -B scripts/test_docker_linux_native_readmission.py -v
python -B scripts/test_docker_volume_host_device.py -v
python -B scripts/test_docker_volume_wsl.py -v
python -B scripts/test_docker_volume_recovery_build.py -v
python -B scripts/test_linux_native_host.py -v
python -B scripts/test_docker_dev_codegen.py -v
python -B scripts/test_docker_dev_browser_qa.py -v
python -B scripts/test_docker_volume_receipts.py -v
python -B scripts/test_docker_saved_authoring_history.py -v
python -B scripts/test_docker_volume_device_access.py -v
python -B scripts/test_docker_volume_retained_device_lifecycle.py -v
python -B scripts/test_docker_volume_unclaimed_cancellation_replay.py -v
python -B scripts/test_docker_volume_native_init_successor.py -v
python -B scripts/test_docker_volume_checks.py -v
python -B scripts/test_docker_accepted_reattach.py -v
python -B scripts/test_docker_volume_accepted_reattach.py -v
python -B scripts/test_docker_console_progress.py -v
python -B scripts/test_fullmag_console.py -v
python -B scripts/test_fullmag_console_runtime.py -v
python -B scripts/test_fullmag_console_control.py -v
python -B scripts/test_fullmag_console_cancellation.py -v
python -B scripts/test_just_fullmag_console_shell.py -v
python -B scripts/test_docker_volume_stop_unadmitted.py -v
python -B scripts/test_docker_startup_script.py -v
python -B scripts/test_docker_live_retirement.py -v
python -B scripts/test_docker_retirement_refusal.py -v
python -B scripts/test_docker_retirement_crash_boundary.py -v
python -B scripts/test_docker_entrypoint_device_access.py -v
python -B scripts/test_windows_folder_evidence.py -v
python -B scripts/test_windows_folder_probe.py -v
python -B scripts/test_docker_orphan_recovery.py -v
python -B scripts/test_recover_docker_orphan.py -v
python -B scripts/test_just_orphan_recovery_shell.py -v
